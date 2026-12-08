pub mod discovery;
pub mod sgp;
pub mod websocket;

pub use discovery::{
    candidate_lockfile_paths, client_access_issue, custom_lcu_lockfile_candidates,
    discover_lockfile, invalidate_discovery_cache, is_league_client_running, parse_ux_cmdline,
    set_lcu_install_dir_override, CLIENT_ACCESS_DENIED, CREDENTIALS_UNAVAILABLE,
    ELEVATION_MISMATCH,
};

/// The client's port was discovered but did not answer (closed, restarting, or blocked).
pub const CLIENT_UNREACHABLE: &str = "client_unreachable";

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};
use base64::Engine;
use serde_json::{json, Value};
use shared_types::{
    ChampSelectSnapshot, LcuStatus, LeagueWindowMode, LiveGameSnapshot, LivePlayerScore,
    MatchHistoryEntry, MatchParticipantSummary, RunePagePlan,
};

/// `General.WindowMode` values in League's game settings.
pub const WINDOW_MODE_FULLSCREEN: u8 = 0;
pub const WINDOW_MODE_WINDOWED: u8 = 1;
pub const WINDOW_MODE_BORDERLESS: u8 = 2;

#[derive(Debug, Clone)]
pub struct LockfileCredentials {
    pub process_name: String,
    pub pid: u32,
    pub port: u16,
    pub password: String,
    pub protocol: String,
    pub path: PathBuf,
}

impl LockfileCredentials {
    pub fn parse(content: &str, path: PathBuf) -> Result<Self> {
        let parts: Vec<&str> = content.trim().split(':').collect();
        if parts.len() < 5 {
            return Err(anyhow!("invalid LeagueClient lockfile format"));
        }
        Ok(Self {
            process_name: parts[0].to_string(),
            pid: parts[1].parse().unwrap_or(0),
            port: parts[2].parse()?,
            password: parts[3].to_string(),
            protocol: parts[4].to_string(),
            path,
        })
    }

    pub fn base_url(&self) -> String {
        format!("{}://127.0.0.1:{}", self.protocol, self.port)
    }

    pub fn auth_header(&self) -> String {
        let raw = format!("riot:{}", self.password);
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        format!("Basic {encoded}")
    }
}

#[derive(Debug, Clone)]
pub struct LcuClient {
    http: reqwest::Client,
    /// Locale rarely changes; cache per client endpoint to avoid an extra LCU
    /// request on every status poll.
    cached_locale: std::sync::Arc<std::sync::Mutex<Option<(u16, String)>>>,
}

impl Default for LcuClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LcuClient {
    pub fn new() -> Self {
        // Loopback only (LCU + liveclientdata on 127.0.0.1). Never route it
        // through HTTP(S)_PROXY or the Windows system proxy (Clash, accelerator
        // tools): a proxy cannot reach the client's loopback port and turns
        // every request into a refusal/timeout that looks like "not connected".
        let http = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_millis(2500))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            cached_locale: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// HTTP client for remote (non-loopback) requests with normal TLS verification.
    /// `self.http` trusts invalid certs, which is only acceptable for the
    /// self-signed LCU/liveclientdata endpoints on 127.0.0.1 — never for hosts
    /// like the SGP proxy that receive bearer tokens.
    pub(crate) fn secure_http_client(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    }

    pub async fn fetch_client_locale(&self, creds: &LockfileCredentials) -> Option<String> {
        if let Ok(guard) = self.cached_locale.lock() {
            if let Some((port, ref locale)) = *guard {
                if port == creds.port {
                    return Some(locale.clone());
                }
            }
        }
        let locale = self
            .get_json(creds, "/riotclient/region-locale")
            .await
            .ok()
            .and_then(|v| {
                v.get("locale")
                    .and_then(|n| n.as_str())
                    .map(ToString::to_string)
            });
        if let Some(ref l) = locale {
            if let Ok(mut guard) = self.cached_locale.lock() {
                *guard = Some((creds.port, l.clone()));
            }
        }
        locale
    }

    pub async fn probe_status(&self) -> LcuStatus {
        let Some(creds) = discover_lockfile() else {
            return LcuStatus {
                client_running: is_league_client_running(),
                connected: false,
                phase: "Disconnected".to_string(),
                port: None,
                summoner_name: None,
                lockfile_path: None,
                locale: None,
                access_issue: client_access_issue().map(str::to_string),
            };
        };

        let Ok(phase_val) = self
            .get_json(&creds, "/lol-gameflow/v1/gameflow-phase")
            .await
        else {
            // The discovered port is not reachable (client closed or restarted).
            let client_running = is_league_client_running();
            invalidate_discovery_cache();
            return LcuStatus {
                client_running,
                connected: false,
                phase: "Disconnected".to_string(),
                port: None,
                summoner_name: None,
                lockfile_path: None,
                locale: None,
                access_issue: client_running.then(|| CLIENT_UNREACHABLE.to_string()),
            };
        };

        let phase = phase_val
            .as_str()
            .map(ToString::to_string)
            .unwrap_or_else(|| "None".to_string());

        let summoner_name = self
            .get_json(&creds, "/lol-summoner/v1/current-summoner")
            .await
            .ok()
            .and_then(|v| {
                v.get("gameName")
                    .or_else(|| v.get("displayName"))
                    .and_then(|n| n.as_str())
                    .map(ToString::to_string)
            });

        let locale = self.fetch_client_locale(&creds).await;

        LcuStatus {
            client_running: true,
            connected: true,
            phase,
            port: Some(creds.port),
            summoner_name,
            lockfile_path: Some(creds.path.display().to_string()),
            locale,
            access_issue: None,
        }
    }

    pub async fn get_json(&self, creds: &LockfileCredentials, endpoint: &str) -> Result<Value> {
        let url = format!("{}{}", creds.base_url(), endpoint);
        let res = self
            .http
            .get(&url)
            .header("Authorization", creds.auth_header())
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(anyhow!("LCU GET {endpoint} failed: {status}"));
        }
        Ok(res.json::<Value>().await?)
    }

    pub async fn patch_json(
        &self,
        creds: &LockfileCredentials,
        endpoint: &str,
        body: &Value,
    ) -> Result<Value> {
        let url = format!("{}{}", creds.base_url(), endpoint);
        let res = self
            .http
            .patch(&url)
            .header("Authorization", creds.auth_header())
            .json(body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(anyhow!("LCU PATCH {endpoint} failed: {status}"));
        }
        let text = res.text().await.unwrap_or_default();
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn post_json(
        &self,
        creds: &LockfileCredentials,
        endpoint: &str,
        body: &Value,
    ) -> Result<Value> {
        let url = format!("{}{}", creds.base_url(), endpoint);
        let res = self
            .http
            .post(&url)
            .header("Authorization", creds.auth_header())
            .json(body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(anyhow!("LCU POST {endpoint} failed: {status}"));
        }
        let text = res.text().await.unwrap_or_default();
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn put_json(
        &self,
        creds: &LockfileCredentials,
        endpoint: &str,
        body: &Value,
    ) -> Result<Value> {
        let url = format!("{}{}", creds.base_url(), endpoint);
        let res = self
            .http
            .put(&url)
            .header("Authorization", creds.auth_header())
            .json(body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            return Err(anyhow!("LCU PUT {endpoint} failed: {status}"));
        }
        let text = res.text().await.unwrap_or_default();
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub async fn delete_endpoint(&self, creds: &LockfileCredentials, endpoint: &str) -> Result<()> {
        let url = format!("{}{}", creds.base_url(), endpoint);
        let res = self
            .http
            .delete(&url)
            .header("Authorization", creds.auth_header())
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("LCU DELETE {endpoint} failed: {}", res.status()));
        }
        Ok(())
    }

    pub async fn accept_ready_check(&self, creds: &LockfileCredentials) -> Result<()> {
        let url = format!("{}/lol-matchmaking/v1/ready-check/accept", creds.base_url());
        let res = self
            .http
            .post(&url)
            .header("Authorization", creds.auth_header())
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("ready-check accept failed: {}", res.status()));
        }
        Ok(())
    }

    pub async fn bench_swap(&self, creds: &LockfileCredentials, champion_id: u32) -> Result<()> {
        let url = format!(
            "{}/lol-champ-select/v1/session/bench/swap/{champion_id}",
            creds.base_url()
        );
        let res = self
            .http
            .post(&url)
            .header("Authorization", creds.auth_header())
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("bench swap {champion_id} failed: {}", res.status()));
        }
        Ok(())
    }

    pub async fn fetch_live_client_data(&self) -> Result<Value> {
        let res = self
            .http
            .get("https://127.0.0.1:2999/liveclientdata/allgamedata")
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(anyhow!("liveclientdata failed: {}", res.status()));
        }
        Ok(res.json::<Value>().await?)
    }

    pub async fn fetch_champ_select(
        &self,
        creds: &LockfileCredentials,
    ) -> Result<ChampSelectSnapshot> {
        let session = self.get_json(creds, "/lol-champ-select/v1/session").await?;
        Ok(parse_champ_select_session(&session))
    }

    pub async fn fetch_live_game_snapshot(&self) -> Result<LiveGameSnapshot> {
        let data = self.fetch_live_client_data().await?;
        Ok(parse_live_game_data(&data))
    }

    /// `/lol-summoner/v1/current-summoner` (puuid, gameName, tagLine, ...).
    pub async fn fetch_current_summoner(&self, creds: &LockfileCredentials) -> Result<Value> {
        self.get_json(creds, "/lol-summoner/v1/current-summoner")
            .await
    }

    pub async fn fetch_match_history(
        &self,
        creds: &LockfileCredentials,
        count: usize,
    ) -> Result<Value> {
        let end_index = count.clamp(1, 50);
        let endpoint = format!(
            "/lol-match-history/v1/products/lol/current-summoner/matches?begIndex=0&endIndex={end_index}"
        );
        self.get_json(creds, &endpoint).await
    }

    pub async fn fetch_match_history_by_puuid(
        &self,
        creds: &LockfileCredentials,
        puuid: &str,
        count: usize,
    ) -> Result<Value> {
        let end_index = count.clamp(1, 50);
        let endpoint = format!(
            "/lol-match-history/v1/products/lol/{puuid}/matches?begIndex=0&endIndex={end_index}"
        );
        self.get_json(creds, &endpoint).await
    }

    /// Fetch full LCU match details (including participant augment IDs when omitted from summaries).
    pub async fn fetch_match_details(
        &self,
        creds: &LockfileCredentials,
        game_id: &str,
    ) -> Result<Value> {
        let endpoint = format!("/lol-match-history/v1/games/{game_id}");
        self.get_json(creds, &endpoint).await
    }

    /// Fetch the client's own Cherry/ARAM-Mayhem augment ID -> localized name table.
    pub async fn fetch_cherry_augments(
        &self,
        creds: &LockfileCredentials,
    ) -> Result<HashMap<u32, String>> {
        let raw = self
            .get_json(creds, "/lol-game-data/assets/v1/cherry-augments.json")
            .await?;
        let mut map = HashMap::new();
        if let Some(arr) = raw.as_array() {
            for item in arr {
                let id = item.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let name = item
                    .get("nameTRA")
                    .or_else(|| item.get("name"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if id > 0 {
                    if let Some(n) = name {
                        map.insert(id, n.to_string());
                    }
                }
            }
        }
        Ok(map)
    }

    /// Look up a summoner by Riot ID (`GameName#Tag`) or legacy display name.
    pub async fn lookup_summoner(
        &self,
        creds: &LockfileCredentials,
        query: &str,
    ) -> Result<Value> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("summoner query is empty"));
        }
        if let Some((game_name, tag_line)) = trimmed.split_once('#') {
            let encoded_name = urlencoding_component(game_name.trim());
            let encoded_tag = urlencoding_component(tag_line.trim());
            let alias_endpoint = format!(
                "/lol-summoner/v1/alias/lookup?gameName={encoded_name}&tagLine={encoded_tag}"
            );
            if let Ok(alias_res) = self.get_json(creds, &alias_endpoint).await {
                if let Some(puuid) = alias_res.get("puuid").and_then(|v| v.as_str()) {
                    if let Ok(full) = self
                        .get_json(creds, &format!("/lol-summoner/v2/summoners/puuid/{puuid}"))
                        .await
                    {
                        return Ok(full);
                    }
                }
                return Ok(alias_res);
            }
        }
        let encoded = urlencoding_component(trimmed);
        self.get_json(creds, &format!("/lol-summoner/v1/summoners?name={encoded}"))
            .await
    }

    pub async fn fetch_summoner_by_puuid(
        &self,
        creds: &LockfileCredentials,
        puuid: &str,
    ) -> Result<Value> {
        self.get_json(creds, &format!("/lol-summoner/v2/summoners/puuid/{puuid}"))
            .await
    }

    /// Return `(my_champion_id, spell1_id, spell2_id)` for the local player in champ select.
    pub async fn fetch_current_summoner_spells(
        &self,
        creds: &LockfileCredentials,
    ) -> Result<(Option<u32>, Option<u32>, Option<u32>)> {
        let session = self.get_json(creds, "/lol-champ-select/v1/session").await?;
        Ok(parse_local_summoner_spells(&session))
    }

    pub async fn apply_summoner_spells(
        &self,
        creds: &LockfileCredentials,
        spell1_id: u32,
        spell2_id: u32,
    ) -> Result<()> {
        let body = json!({
            "spell1Id": spell1_id,
            "spell2Id": spell2_id,
        });
        self.patch_json(creds, "/lol-champ-select/v1/session/my-selection", &body)
            .await?;
        Ok(())
    }

    /// Push a HexBox item set to the League client while preserving user-created sets.
    pub async fn sync_item_set(
        &self,
        creds: &LockfileCredentials,
        champion_id: u32,
        title: &str,
        blocks: Vec<Value>,
    ) -> Result<()> {
        let current = self
            .get_json(creds, "/lol-summoner/v1/current-summoner")
            .await?;
        let summoner_id = current
            .get("summonerId")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("missing summonerId from current-summoner"))?;

        let endpoint = format!("/lol-item-sets/v1/item-sets/{summoner_id}/sets");
        let mut container = self
            .get_json(creds, &endpoint)
            .await
            .unwrap_or_else(|_| json!({ "accountId": summoner_id, "itemSets": [] }));

        let uid = format!("hexbox-aram-{champion_id}");
        let new_set = json!({
            "uid": uid,
            "title": title,
            "type": "custom",
            "map": "any",
            "mode": "any",
            "associatedChampions": [champion_id],
            "associatedMaps": [12, 11],
            "blocks": blocks,
            "sortrank": 0,
            "startedFrom": "blank",
            "isGlobalForChampions": false,
            "isGlobalForMaps": true,
            "preferredItemSlots": [],
        });

        let sets_arr = container
            .as_object_mut()
            .and_then(|o| o.entry("itemSets").or_insert_with(|| json!([])).as_array_mut())
            .ok_or_else(|| anyhow!("invalid itemSets payload"))?;
        sets_arr.retain(|s| s.get("uid").and_then(|v| v.as_str()) != Some(&uid));
        sets_arr.insert(0, new_set);

        self.put_json(creds, &endpoint, &container).await?;
        Ok(())
    }

    /// Apply a rune page to the League client, replacing any previous HexBox page if full.
    pub async fn apply_rune_page(
        &self,
        creds: &LockfileCredentials,
        plan: &RunePagePlan,
    ) -> Result<()> {
        let pages = self
            .get_json(creds, "/lol-perks/v1/pages")
            .await
            .unwrap_or_else(|_| json!([]));
        if let Some(arr) = pages.as_array() {
            if let Some(existing_id) = arr
                .iter()
                .find(|p| {
                    p.get("isEditable").and_then(|v| v.as_bool()).unwrap_or(false)
                        && p.get("name")
                            .and_then(|v| v.as_str())
                            .is_some_and(|n| n.starts_with("HexBox"))
                })
                .and_then(|p| p.get("id").and_then(|v| v.as_u64()))
            {
                let _ = self
                    .delete_endpoint(creds, &format!("/lol-perks/v1/pages/{existing_id}"))
                    .await;
            }
        }

        let body = json!({
            "name": plan.name,
            "primaryStyleId": plan.primary_style_id,
            "subStyleId": plan.sub_style_id,
            "selectedPerkIds": plan.selected_perk_ids,
            "current": true,
        });
        self.post_json(creds, "/lol-perks/v1/pages", &body).await?;
        Ok(())
    }

    /// Window mode from the client's stored game settings; `None` when the
    /// client has not loaded them yet.
    pub async fn fetch_game_window_mode(&self, creds: &LockfileCredentials) -> Result<Option<u8>> {
        let settings = self
            .get_json(creds, "/lol-game-settings/v1/game-settings")
            .await?;
        Ok(parse_window_mode(&settings))
    }

    /// Change the game's window mode. Takes effect the next time the game
    /// starts; the client writes it to `game.cfg`.
    pub async fn set_game_window_mode(&self, creds: &LockfileCredentials, mode: u8) -> Result<()> {
        self.patch_json(
            creds,
            "/lol-game-settings/v1/game-settings",
            &json!({ "General": { "WindowMode": mode } }),
        )
        .await?;
        // Ask the client to persist immediately; older clients lack this
        // endpoint and save on their own, so a failure here is not fatal.
        let _ = self
            .post_json(creds, "/lol-game-settings/v1/save", &json!({}))
            .await;
        Ok(())
    }

    /// Fetch current gameflow session (used to discover PUUIDs and exact gameId).
    pub async fn fetch_gameflow_session(&self, creds: &LockfileCredentials) -> Result<Value> {
        self.get_json(creds, "/lol-gameflow/v1/session").await
    }

    /// Fetch current lobby state (used to confirm local player's premade party members).
    pub async fn fetch_lobby(&self, creds: &LockfileCredentials) -> Result<Value> {
        self.get_json(creds, "/lol-lobby/v2/lobby").await
    }
}

/// Extract the exact Riot `gameId` string from a `/lol-gameflow/v1/session` payload.
pub fn extract_gameflow_game_id(session: &Value) -> Option<String> {
    session
        .get("gameData")
        .and_then(|g| g.get("gameId"))
        .and_then(|v| v.as_u64())
        .filter(|id| *id > 0)
        .map(|id| id.to_string())
}

/// Extract party member PUUIDs from `/lol-lobby/v2/lobby` when 2 or more players are queued together.
pub fn extract_lobby_party_puuids(lobby: &Value) -> Vec<String> {
    let Some(members) = lobby.get("members").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let puuids: Vec<String> = members
        .iter()
        .filter_map(|m| m.get("puuid").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if puuids.len() >= 2 {
        puuids
    } else {
        Vec::new()
    }
}

fn urlencoding_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push_str("%20"),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn parse_window_mode(game_settings: &Value) -> Option<u8> {
    game_settings
        .get("General")?
        .get("WindowMode")?
        .as_u64()
        .and_then(|v| u8::try_from(v).ok())
}

pub fn window_mode_label(mode: Option<u8>) -> &'static str {
    match mode {
        Some(WINDOW_MODE_FULLSCREEN) => "全屏",
        Some(WINDOW_MODE_WINDOWED) => "窗口",
        Some(WINDOW_MODE_BORDERLESS) => "无边框",
        Some(_) => "未知",
        None => "未读取到",
    }
}

pub fn window_mode_status(connected: bool, mode: Option<u8>) -> LeagueWindowMode {
    LeagueWindowMode {
        connected,
        mode,
        label: if connected {
            window_mode_label(mode).to_string()
        } else {
            "客户端未连接".to_string()
        },
        is_borderless: mode == Some(WINDOW_MODE_BORDERLESS),
    }
}

pub fn parse_local_summoner_spells(session: &Value) -> (Option<u32>, Option<u32>, Option<u32>) {
    let local_cell = session
        .get("localPlayerCellId")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    if let Some(my_team) = session.get("myTeam").and_then(|v| v.as_array()) {
        for member in my_team {
            if member.get("cellId").and_then(|v| v.as_i64()) == Some(local_cell) {
                let champ = member
                    .get("championId")
                    .and_then(|v| v.as_u64())
                    .filter(|&id| id > 0)
                    .map(|id| id as u32);
                let s1 = member
                    .get("spell1Id")
                    .and_then(|v| v.as_u64())
                    .filter(|&id| id > 0)
                    .map(|id| id as u32);
                let s2 = member
                    .get("spell2Id")
                    .and_then(|v| v.as_u64())
                    .filter(|&id| id > 0)
                    .map(|id| id as u32);
                return (champ, s1, s2);
            }
        }
    }
    (None, None, None)
}

pub fn parse_champ_select_session(session: &Value) -> ChampSelectSnapshot {
    let local_cell = session
        .get("localPlayerCellId")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);

    let mut my_champion_id = None;
    let mut ally_champion_ids = Vec::new();
    if let Some(my_team) = session.get("myTeam").and_then(|v| v.as_array()) {
        for member in my_team {
            let champ_id = member
                .get("championId")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            if champ_id > 0 {
                ally_champion_ids.push(champ_id);
            }
            if member.get("cellId").and_then(|v| v.as_i64()) == Some(local_cell) && champ_id > 0 {
                my_champion_id = Some(champ_id);
            }
        }
    }

    let mut enemy_champion_ids = Vec::new();
    if let Some(their_team) = session.get("theirTeam").and_then(|v| v.as_array()) {
        for member in their_team {
            let champ_id = member
                .get("championId")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            if champ_id > 0 {
                enemy_champion_ids.push(champ_id);
            }
        }
    }

    let mut bench_champion_ids = Vec::new();
    if let Some(bench) = session.get("benchChampions").and_then(|v| v.as_array()) {
        for entry in bench {
            if let Some(cid) = entry.get("championId").and_then(|v| v.as_u64()) {
                if cid > 0 {
                    bench_champion_ids.push(cid as u32);
                }
            }
        }
    }

    let timer_phase = session
        .get("timer")
        .and_then(|t| t.get("phase"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    ChampSelectSnapshot {
        my_champion_id,
        ally_champion_ids,
        enemy_champion_ids,
        bench_champion_ids,
        timer_phase,
    }
}

fn riot_identity(player: &Value) -> String {
    let read = |key: &str| player.get(key).and_then(Value::as_str).filter(|value| !value.is_empty());
    if let Some(id) = read("riotId") {
        return id.to_string();
    }
    if let (Some(name), Some(tag)) = (read("riotIdGameName"), read("riotIdTagLine")) {
        return format!("{name}#{tag}");
    }
    read("summonerName").or_else(|| read("riotIdGameName")).unwrap_or_default().to_string()
}

fn find_active_player(active: &str, players: &[String]) -> Option<usize> {
    if active.is_empty() {
        return None;
    }
    let mut exact = players.iter().enumerate().filter(|(_, name)| name.eq_ignore_ascii_case(active));
    if let Some((index, _)) = exact.next() {
        return exact.next().is_none().then_some(index);
    }
    let (active_name, active_tag) = active.split_once('#').unwrap_or((active, ""));
    let mut fallback = players.iter().enumerate().filter(|(_, id)| {
        let (name, tag) = id.split_once('#').unwrap_or((id, ""));
        (active_tag.is_empty() || tag.is_empty()) && name.eq_ignore_ascii_case(active_name)
    });
    let (index, _) = fallback.next()?;
    fallback.next().is_none().then_some(index)
}

pub fn parse_live_game_data(data: &Value) -> LiveGameSnapshot {
    let active_name = data.get("activePlayer").map(riot_identity).unwrap_or_default();

    let current_gold = data
        .get("activePlayer")
        .and_then(|ap| ap.get("currentGold"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let champion_level = data
        .get("activePlayer")
        .and_then(|ap| ap.get("level"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
        .min(18) as u8;

    let abilities = data.get("activePlayer").and_then(|ap| ap.get("abilities"));
    let ability_lvl = |key: &str| -> u8 {
        abilities
            .and_then(|ab| ab.get(key))
            .and_then(|slot| slot.get("abilityLevel"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            .min(6) as u8
    };
    let skill_levels = [
        ability_lvl("Q"),
        ability_lvl("W"),
        ability_lvl("E"),
        ability_lvl("R"),
    ];

    let game_time = data
        .get("gameData")
        .and_then(|g| g.get("gameTime"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);

    let mut active_champion = None;
    let mut active_team = String::new();
    let mut is_dead = false;
    let mut owned_item_ids: Vec<u32> = Vec::new();
    let mut players = Vec::new();

    if let Some(all_players) = data.get("allPlayers").and_then(|v| v.as_array()) {
        let identities: Vec<_> = all_players.iter().map(riot_identity).collect();
        let active_index = find_active_player(&active_name, &identities);
        for (index, p) in all_players.iter().enumerate() {
            let summoner = identities[index].clone();
            let champion = p
                .get("championName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let team = p
                .get("team")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let dead = p.get("isDead").and_then(|v| v.as_bool()).unwrap_or(false);
            let scores = p.get("scores");
            let kills = scores
                .and_then(|s| s.get("kills"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let deaths = scores
                .and_then(|s| s.get("deaths"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let assists = scores
                .and_then(|s| s.get("assists"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            if active_index == Some(index) {
                active_champion = (!champion.trim().is_empty()).then(|| champion.clone());
                active_team = team.clone();
                is_dead = dead;
                owned_item_ids = p
                    .get("items")
                    .and_then(|v| v.as_array())
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|it| it.get("itemID").and_then(|v| v.as_u64()))
                            .map(|id| id as u32)
                            .collect()
                    })
                    .unwrap_or_default();
            }

            players.push(LivePlayerScore {
                summoner_name: summoner,
                champion_name: champion,
                team,
                kills,
                deaths,
                assists,
                is_dead: dead,
            });
        }
    }

    let mut allies = Vec::new();
    let mut enemies = Vec::new();
    if !active_team.is_empty() {
        for p in &players {
            if p.champion_name.is_empty() || p.team.is_empty() {
                continue;
            }
            if p.team == active_team {
                allies.push(p.champion_name.clone());
            } else {
                enemies.push(p.champion_name.clone());
            }
        }
    }

    LiveGameSnapshot {
        in_game: data.get("gameData").is_some_and(Value::is_object) && !players.is_empty(),
        active_champion,
        current_gold,
        is_dead,
        game_time,
        owned_item_ids,
        allies,
        enemies,
        players,
        active_team,
        active_summoner_name: active_name,
        champion_level,
        skill_levels,
    }
}

pub fn format_time_ago(game_creation_ms: u64) -> String {
    if game_creation_ms == 0 {
        return String::new();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(game_creation_ms);
    let diff_secs = now_ms.saturating_sub(game_creation_ms) / 1000;
    if diff_secs < 120 {
        "刚刚".to_string()
    } else if diff_secs < 3600 {
        format!("{} 分钟前", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{} 小时前", diff_secs / 3600)
    } else {
        format!("{} 天前", diff_secs / 86_400)
    }
}

/// Pick the participant that belongs to `target_puuid`.
///
/// LCU match-history games pair `participants[].participantId` with
/// `participantIdentities[].player.puuid`. Without a matching identity the
/// game is only accepted when it carries a single participant (the scoped
/// current-summoner payload); otherwise it would be another player's row.
fn select_lcu_participant<'a>(game: &'a Value, target_puuid: Option<&str>) -> Option<&'a Value> {
    let participants = game.get("participants").and_then(|v| v.as_array())?;
    if let Some(puuid) = target_puuid.filter(|p| !p.is_empty()) {
        let by_inline = participants
            .iter()
            .find(|p| p.get("puuid").and_then(|v| v.as_str()) == Some(puuid));
        if by_inline.is_some() {
            return by_inline;
        }
        let participant_id = game
            .get("participantIdentities")
            .and_then(|v| v.as_array())
            .and_then(|ids| {
                ids.iter().find(|id| {
                    id.get("player")
                        .and_then(|p| p.get("puuid"))
                        .and_then(|v| v.as_str())
                        == Some(puuid)
                })
            })
            .and_then(|id| id.get("participantId"))
            .and_then(|v| v.as_u64());
        if let Some(pid) = participant_id {
            return participants
                .iter()
                .find(|p| p.get("participantId").and_then(|v| v.as_u64()) == Some(pid));
        }
    }
    if participants.len() == 1 {
        participants.first()
    } else {
        None
    }
}

/// Augment IDs that are mode-internal placeholders or skill-card slots rather than real augments.
pub fn is_ignored_augment_id(aid: u32) -> bool {
    aid == 0 || aid == 3176 || (3170..=3173).contains(&aid)
}

/// Extract ordered, deduplicated augment names from an LCU/SGP participant or stats JSON object.
/// Supports both `playerAugment1..6` and `playerAugment1Id..6Id`.
pub fn extract_participant_augments<FAug>(
    obj: &Value,
    resolve_augment: &FAug,
    keep_unknown_placeholder: bool,
) -> Vec<String>
where
    FAug: Fn(u32) -> Option<String>,
{
    const KEYS: [&str; 12] = [
        "playerAugment1",
        "playerAugment1Id",
        "playerAugment2",
        "playerAugment2Id",
        "playerAugment3",
        "playerAugment3Id",
        "playerAugment4",
        "playerAugment4Id",
        "playerAugment5",
        "playerAugment5Id",
        "playerAugment6",
        "playerAugment6Id",
    ];
    let mut seen_ids = Vec::new();
    let mut augments = Vec::new();
    for key in KEYS {
        if let Some(aid) = obj.get(key).and_then(|v| v.as_u64()).map(|n| n as u32) {
            if is_ignored_augment_id(aid) || seen_ids.contains(&aid) {
                continue;
            }
            seen_ids.push(aid);
            if let Some(name) = resolve_augment(aid) {
                if !name.is_empty() && !augments.contains(&name) {
                    augments.push(name);
                }
            } else if keep_unknown_placeholder {
                augments.push(format!("强化 #{aid}"));
            }
        }
    }
    augments
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TeamTotals {
    pub kills: u32,
    pub damage: u64,
    pub damage_taken: u64,
    pub gold: u64,
}

pub(crate) fn participant_display_name(obj: &Value) -> String {
    let read = |key: &str| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let name = read("riotIdGameName")
        .or_else(|| read("gameName"))
        .or_else(|| read("summonerName"));
    let tag = read("riotIdTagline")
        .or_else(|| read("riotIdTagLine"))
        .or_else(|| read("tagLine"));
    match (name, tag) {
        (Some(n), Some(t)) => format!("{n}#{t}"),
        (Some(n), None) => n.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn round_ratio(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Deterministic local match performance score (0..100) computed strictly from
/// real match statistics and team shares. Returns `None` for remakes or games
/// lacking full-team context.
pub fn compute_local_match_score(
    win: bool,
    kills: u32,
    deaths: u32,
    assists: u32,
    damage_share: Option<f64>,
    taken_share: Option<f64>,
    gold_share: Option<f64>,
    kill_participation: Option<f64>,
    heal: u64,
    duration_secs: u64,
    is_remake: bool,
) -> Option<f64> {
    if is_remake || (duration_secs > 0 && duration_secs < 240) {
        return None;
    }
    let dmg_share = damage_share?;
    let kp = kill_participation.unwrap_or(0.0);
    let tk_share = taken_share.unwrap_or(0.0);
    let g_share = gold_share.unwrap_or(0.20);
    let minutes = (duration_secs as f64 / 60.0).max(1.0);
    let heal_per_min = heal as f64 / minutes;

    let kda = (kills as f64 + assists as f64) / (deaths.max(1) as f64);
    let kda_pts = (kda.min(8.0) / 8.0) * 24.0;
    let kp_pts = kp.clamp(0.0, 1.0) * 22.0;
    let dmg_pts = (dmg_share.clamp(0.0, 0.42) / 0.42) * 22.0;
    let utility_pts = ((tk_share.clamp(0.0, 0.40) / 0.40) * 14.0)
        .max((heal_per_min.clamp(0.0, 1800.0) / 1800.0) * 14.0);
    let gold_pts = (g_share.clamp(0.0, 0.28) / 0.28) * 8.0;
    let win_pts = if win { 4.0 } else { 0.0 };

    let raw = 10.0 + kda_pts + kp_pts + dmg_pts + utility_pts + gold_pts + win_pts;
    let clamped = raw.clamp(15.0, 99.0);
    Some((clamped * 10.0).round() / 10.0)
}

/// Populate per-team totals, real shares, and local `match_score` across a
/// match's participants. Only computes shares when at least 2 players are
/// present (skipping single-player summary payloads so shares aren't 100%).
pub(crate) fn finalize_participants_metrics(
    participants: &mut [MatchParticipantSummary],
    duration_secs: u64,
    is_remake: bool,
) -> HashMap<u32, TeamTotals> {
    let mut totals: HashMap<u32, TeamTotals> = HashMap::new();
    let mut team_sizes: HashMap<u32, usize> = HashMap::new();
    for p in participants.iter() {
        let tid = if p.team_id > 0 { p.team_id } else if p.win { 100 } else { 200 };
        let entry = totals.entry(tid).or_default();
        entry.kills = entry.kills.saturating_add(p.kills);
        entry.damage = entry.damage.saturating_add(p.damage);
        entry.damage_taken = entry.damage_taken.saturating_add(p.damage_taken);
        entry.gold = entry.gold.saturating_add(p.gold_earned);
        *team_sizes.entry(tid).or_insert(0) += 1;
    }

    let total_participants = participants.len();
    let has_full_context = total_participants >= 2;
    if !has_full_context {
        return totals;
    }

    for p in participants.iter_mut() {
        let tid = if p.team_id > 0 { p.team_id } else if p.win { 100 } else { 200 };
        let Some(t) = totals.get(&tid) else {
            continue;
        };
        let team_len = team_sizes.get(&tid).copied().unwrap_or(1);
        // Only compute percentage shares when a team has >= 2 players or full 10-player lobby
        if team_len >= 2 || total_participants >= 6 {
            p.damage_share = (t.damage > 0).then(|| round_ratio(p.damage as f64 / t.damage as f64));
            p.taken_share = (t.damage_taken > 0)
                .then(|| round_ratio(p.damage_taken as f64 / t.damage_taken as f64));
            p.gold_share =
                (t.gold > 0).then(|| round_ratio(p.gold_earned as f64 / t.gold as f64));
            p.kill_participation = (t.kills > 0).then(|| {
                round_ratio(((p.kills + p.assists) as f64 / t.kills as f64).min(1.0))
            });
            p.match_score = compute_local_match_score(
                p.win,
                p.kills,
                p.deaths,
                p.assists,
                p.damage_share,
                p.taken_share,
                p.gold_share,
                p.kill_participation,
                p.heal,
                duration_secs,
                is_remake,
            );
        }
    }

    totals
}

/// Extract all participants from an LCU game payload (full detail or summary).
fn parse_lcu_participants<FChamp, FAug>(
    game: &Value,
    target_puuid: Option<&str>,
    resolve_hero: &FChamp,
    resolve_augment: &FAug,
) -> (Vec<MatchParticipantSummary>, bool)
where
    FChamp: Fn(u32) -> String,
    FAug: Fn(u32) -> Option<String>,
{
    let Some(raw_participants) = game.get("participants").and_then(|v| v.as_array()) else {
        return (Vec::new(), false);
    };

    let mut id_to_player: HashMap<u64, (String, String)> = HashMap::new();
    if let Some(identities) = game.get("participantIdentities").and_then(|v| v.as_array()) {
        for id_obj in identities {
            if let Some(pid) = id_obj.get("participantId").and_then(|v| v.as_u64()) {
                if let Some(player) = id_obj.get("player") {
                    let p_puuid = player
                        .get("puuid")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let p_name = participant_display_name(player);
                    id_to_player.insert(pid, (p_puuid, p_name));
                }
            }
        }
    }

    let mut early_surrender = false;
    let mut out = Vec::with_capacity(raw_participants.len());
    for p in raw_participants {
        let champion_id = p.get("championId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if champion_id == 0 {
            continue;
        }
        let stats = p.get("stats").unwrap_or(&Value::Null);
        let Some(win) = stats
            .get("win")
            .or_else(|| p.get("win"))
            .and_then(|v| v.as_bool())
        else {
            continue;
        };
        if stats
            .get("gameEndedInEarlySurrender")
            .or_else(|| p.get("gameEndedInEarlySurrender"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            early_surrender = true;
        }
        let pid = p.get("participantId").and_then(|v| v.as_u64()).unwrap_or(0);
        let (id_puuid, id_name) = id_to_player.get(&pid).cloned().unwrap_or_default();
        let puuid = p
            .get("puuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or(id_puuid);
        let inline_name = participant_display_name(p);
        let summoner_name = if !inline_name.is_empty() {
            inline_name
        } else {
            id_name
        };

        let team_id = p.get("teamId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let kills = stats.get("kills").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let deaths = stats.get("deaths").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let assists = stats.get("assists").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let damage = stats
            .get("totalDamageDealtToChampions")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let damage_taken = stats
            .get("totalDamageTaken")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let heal = stats.get("totalHeal").and_then(|v| v.as_u64()).unwrap_or(0);
        let gold_earned = stats.get("goldEarned").and_then(|v| v.as_u64()).unwrap_or(0);
        let cs = stats
            .get("totalMinionsKilled")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            .saturating_add(
                stats
                    .get("neutralMinionsKilled")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            ) as u32;
        let items: Vec<u32> = ["item0", "item1", "item2", "item3", "item4", "item5"]
            .iter()
            .filter_map(|key| stats.get(*key).and_then(|v| v.as_u64()))
            .filter(|id| *id > 0)
            .map(|id| id as u32)
            .collect();
        let mut augments = extract_participant_augments(stats, resolve_augment, true);
        if augments.is_empty() {
            augments = extract_participant_augments(p, resolve_augment, true);
        }
        let is_me = target_puuid
            .filter(|tp| !tp.is_empty())
            .map(|tp| !puuid.is_empty() && puuid == tp)
            .unwrap_or(raw_participants.len() == 1);

        out.push(MatchParticipantSummary {
            puuid,
            summoner_name,
            champion_id,
            hero_name: resolve_hero(champion_id),
            team_id,
            win,
            kills,
            deaths,
            assists,
            damage,
            damage_taken,
            heal,
            gold_earned,
            cs,
            items,
            augments,
            damage_share: None,
            taken_share: None,
            gold_share: None,
            kill_participation: None,
            match_score: None,
            hex_score: None,
            is_me,
        });
    }

    (out, early_surrender)
}

/// Enrich a `MatchHistoryEntry` in-place using a full `/lol-match-history/v1/games/{gameId}`
/// payload: populates all 10 participants, team totals, real shares, remake status,
/// local match score, and backfills missing augments/gold/cs.
pub fn enrich_match_from_lcu_detail<FChamp, FAug>(
    entry: &mut MatchHistoryEntry,
    detail: &Value,
    target_puuid: Option<&str>,
    resolve_hero: FChamp,
    resolve_augment: FAug,
) -> bool
where
    FChamp: Fn(u32) -> String,
    FAug: Fn(u32) -> Option<String>,
{
    let (mut participants, early_surrender) =
        parse_lcu_participants(detail, target_puuid, &resolve_hero, &resolve_augment);
    if participants.is_empty() {
        return false;
    }
    let duration_secs = detail
        .get("gameDuration")
        .and_then(|v| v.as_u64())
        .unwrap_or(entry.duration_secs);
    let is_remake = early_surrender || (duration_secs > 0 && duration_secs < 240);
    let totals = finalize_participants_metrics(&mut participants, duration_secs, is_remake);

    let me = participants
        .iter()
        .find(|p| p.is_me)
        .or_else(|| {
            participants
                .iter()
                .find(|p| p.champion_id == entry.champion_id && p.kills == entry.kills && p.deaths == entry.deaths)
        })
        .cloned();

    let mut changed = false;
    if let Some(me) = me {
        if entry.augments.is_empty() && !me.augments.is_empty() {
            entry.augments = me.augments.clone();
        }
        if entry.items.is_empty() && !me.items.is_empty() {
            entry.items = me.items.clone();
        }
        entry.team_id = me.team_id;
        entry.gold_earned = me.gold_earned;
        entry.cs = me.cs;
        entry.early_surrender = early_surrender;
        entry.is_remake = is_remake;
        if is_remake {
            entry.result = "REMAKE".to_string();
        }
        let tid = if me.team_id > 0 { me.team_id } else if me.win { 100 } else { 200 };
        if let Some(t) = totals.get(&tid) {
            entry.team_total_kills = t.kills;
            entry.team_total_damage = t.damage;
            entry.team_total_damage_taken = t.damage_taken;
            entry.team_total_gold = t.gold;
        }
        entry.damage_share = me.damage_share;
        entry.taken_share = me.taken_share;
        entry.gold_share = me.gold_share;
        entry.kill_participation = me.kill_participation;
        entry.match_score = me.match_score;
        changed = true;
    }

    if participants.len() > entry.participants.len() {
        entry.participants = participants;
        changed = true;
    }
    changed
}

/// Extract augments for `target_puuid` from a single `/lol-match-history/v1/games/{gameId}` payload.
pub fn extract_augments_from_match_detail<FAug>(
    game: &Value,
    target_puuid: Option<&str>,
    resolve_augment: FAug,
) -> Vec<String>
where
    FAug: Fn(u32) -> Option<String>,
{
    let Some(participant) = select_lcu_participant(game, target_puuid) else {
        return Vec::new();
    };
    let stats = participant.get("stats").unwrap_or(&Value::Null);
    let mut out = extract_participant_augments(stats, &resolve_augment, true);
    if out.is_empty() {
        out = extract_participant_augments(participant, &resolve_augment, true);
    }
    out
}

pub fn parse_match_history(
    raw: &Value,
    target_puuid: Option<&str>,
    resolve_hero: impl Fn(u32) -> String,
    resolve_augment: impl Fn(u32) -> Option<String>,
) -> Vec<MatchHistoryEntry> {
    let games = raw
        .get("games")
        .and_then(|g| g.get("games").or(Some(g)))
        .and_then(|v| v.as_array());

    let Some(games) = games else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for game in games {
        let Some(game_id) = game
            .get("gameId")
            .and_then(|v| v.as_u64())
            .filter(|id| *id > 0)
            .map(|id| id.to_string())
        else {
            continue;
        };
        let queue_id = game.get("queueId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let game_mode = game
            .get("gameMode")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let duration_secs = game
            .get("gameDuration")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let game_creation = game
            .get("gameCreation")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let Some(participant) = select_lcu_participant(game, target_puuid) else {
            continue;
        };

        let champion_id = participant
            .get("championId")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        if champion_id == 0 {
            continue;
        }
        let hero_name = resolve_hero(champion_id);

        let stats = participant.get("stats").unwrap_or(&Value::Null);
        // A game without an outcome (remake in progress, truncated payload) is
        // skipped rather than shown as an invented loss.
        let Some(win) = stats.get("win").and_then(|v| v.as_bool()) else {
            continue;
        };
        let kills = stats.get("kills").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let deaths = stats.get("deaths").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let assists = stats.get("assists").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let damage = stats
            .get("totalDamageDealtToChampions")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let damage_taken = stats
            .get("totalDamageTaken")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let heal = stats.get("totalHeal").and_then(|v| v.as_u64()).unwrap_or(0);
        let gold_earned = stats.get("goldEarned").and_then(|v| v.as_u64()).unwrap_or(0);
        let cs = stats
            .get("totalMinionsKilled")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            .saturating_add(
                stats
                    .get("neutralMinionsKilled")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            ) as u32;
        let items: Vec<u32> = ["item0", "item1", "item2", "item3", "item4", "item5"]
            .iter()
            .filter_map(|key| stats.get(*key).and_then(|v| v.as_u64()))
            .filter(|id| *id > 0)
            .map(|id| id as u32)
            .collect();

        let mut augments = extract_participant_augments(stats, &resolve_augment, true);
        if augments.is_empty() {
            augments = extract_participant_augments(participant, &resolve_augment, true);
        }

        let (mut all_participants, any_early_surrender) =
            parse_lcu_participants(game, target_puuid, &resolve_hero, &resolve_augment);
        let early_surrender = any_early_surrender
            || stats
                .get("gameEndedInEarlySurrender")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        let is_remake = early_surrender || (duration_secs > 0 && duration_secs < 240);
        let team_totals =
            finalize_participants_metrics(&mut all_participants, duration_secs, is_remake);
        let team_id = participant
            .get("teamId")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let me_summary = all_participants.iter().find(|p| p.is_me).cloned();
        let tid = if team_id > 0 { team_id } else if win { 100 } else { 200 };
        let t = team_totals.get(&tid).copied().unwrap_or_default();

        // HexScore comes from dataset augment ratings (filled in by app-core),
        // never from a KDA/result heuristic.

        let duration = format!("{:02}:{:02}", duration_secs / 60, duration_secs % 60);
        let result = if is_remake {
            "REMAKE"
        } else if win {
            "WIN"
        } else {
            "LOSS"
        }
        .to_string();
        out.push(MatchHistoryEntry {
            game_id,
            champion_id,
            hero_name,
            result,
            kills,
            deaths,
            assists,
            kda: format!("{kills} / {deaths} / {assists}"),
            damage,
            damage_taken,
            heal,
            gold_earned,
            cs,
            items,
            duration_secs,
            duration,
            queue_id,
            game_mode,
            augments,
            hex_score: None,
            game_creation,
            time_ago: format_time_ago(game_creation),
            team_id,
            early_surrender,
            is_remake,
            team_total_kills: if all_participants.len() >= 2 { t.kills } else { 0 },
            team_total_damage: if all_participants.len() >= 2 { t.damage } else { 0 },
            team_total_damage_taken: if all_participants.len() >= 2 { t.damage_taken } else { 0 },
            team_total_gold: if all_participants.len() >= 2 { t.gold } else { 0 },
            damage_share: me_summary.as_ref().and_then(|m| m.damage_share),
            taken_share: me_summary.as_ref().and_then(|m| m.taken_share),
            gold_share: me_summary.as_ref().and_then(|m| m.gold_share),
            kill_participation: me_summary.as_ref().and_then(|m| m.kill_participation),
            match_score: me_summary.as_ref().and_then(|m| m.match_score),
            participants: if all_participants.len() >= 2 {
                all_participants
            } else {
                Vec::new()
            },
        });
    }

    out
}

pub fn parse_lockfile_at(path: &Path) -> Result<LockfileCredentials> {
    let content = fs::read_to_string(path)?;
    LockfileCredentials::parse(&content, path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_lockfile_credentials() {
        let creds = LockfileCredentials::parse(
            "LeagueClient:12345:54321:secret_pw:https",
            PathBuf::from("/tmp/lockfile"),
        )
        .expect("parse lockfile");
        assert_eq!(creds.pid, 12345);
        assert_eq!(creds.port, 54321);
        assert_eq!(creds.base_url(), "https://127.0.0.1:54321");
        assert!(creds.auth_header().starts_with("Basic "));
    }

    #[test]
    fn parses_champ_select_and_bench() {
        let session = json!({
            "localPlayerCellId": 2,
            "myTeam": [
                { "cellId": 1, "championId": 99 },
                { "cellId": 2, "championId": 22 }
            ],
            "theirTeam": [
                { "cellId": 6, "championId": 157 }
            ],
            "benchChampions": [
                { "championId": 4 },
                { "championId": 114 }
            ],
            "timer": { "phase": "FINALIZATION" }
        });
        let snap = parse_champ_select_session(&session);
        assert_eq!(snap.my_champion_id, Some(22));
        assert_eq!(snap.ally_champion_ids, vec![99, 22]);
        assert_eq!(snap.enemy_champion_ids, vec![157]);
        assert_eq!(snap.bench_champion_ids, vec![4, 114]);
        assert_eq!(snap.timer_phase, "FINALIZATION");
    }

    #[test]
    fn live_game_rejects_ambiguous_riot_names_and_uses_exact_tag() {
        let mut data = serde_json::json!({
            "activePlayer": { "riotIdGameName": "SameName", "riotIdTagLine": "CN2" },
            "gameData": { "gameTime": 5.0 },
            "allPlayers": [
                { "riotId": "SameName#CN1", "championName": "杰斯", "team": "CHAOS" },
                { "riotId": "SameName#CN2", "championName": "寒冰射手", "team": "ORDER" }
            ]
        });
        let exact = parse_live_game_data(&data);
        assert!(exact.in_game);
        assert_eq!(exact.active_champion.as_deref(), Some("寒冰射手"));
        assert_eq!(exact.allies, ["寒冰射手"]);

        data["activePlayer"] = serde_json::json!({ "summonerName": "SameName" });
        let ambiguous = parse_live_game_data(&data);
        assert!(ambiguous.in_game);
        assert!(ambiguous.active_champion.is_none());
        assert!(ambiguous.allies.is_empty());
    }

    #[test]
    fn parses_live_game_snapshot() {
        let data = json!({
            "activePlayer": { "summonerName": "PlayerA", "currentGold": 3150.5 },
            "gameData": { "gameTime": 612.0 },
            "allPlayers": [
                {
                    "summonerName": "PlayerA",
                    "championName": "寒冰射手",
                    "team": "ORDER",
                    "isDead": true,
                    "scores": { "kills": 8, "deaths": 3, "assists": 12 }
                },
                {
                    "summonerName": "EnemyB",
                    "championName": "疾风剑豪",
                    "team": "CHAOS",
                    "isDead": false,
                    "scores": { "kills": 5, "deaths": 6, "assists": 4 }
                }
            ]
        });
        let snap = parse_live_game_data(&data);
        assert!(snap.in_game);
        assert_eq!(snap.active_champion.as_deref(), Some("寒冰射手"));
        assert!(snap.is_dead);
        assert_eq!(snap.current_gold, 3150.5);
        assert_eq!(snap.allies, vec!["寒冰射手"]);
        assert_eq!(snap.enemies, vec!["疾风剑豪"]);
        assert_eq!(snap.players.len(), 2);
    }

    #[test]
    fn parses_lcu_match_history() {
        let raw = json!({
            "games": {
                "games": [
                    {
                        "gameId": 987654321,
                        "queueId": 450,
                        "gameMode": "ARAM",
                        "gameDuration": 1062,
                        "gameCreation": 0,
                        "participants": [
                            {
                                "championId": 22,
                                "stats": {
                                    "win": true,
                                    "kills": 12,
                                    "deaths": 4,
                                    "assists": 22,
                                    "totalDamageDealtToChampions": 51200,
                                    "playerAugment1": 101,
                                    "playerAugment2": 102
                                }
                            }
                        ]
                    }
                ]
            }
        });

        let entries = parse_match_history(
            &raw,
            None,
            |cid| if cid == 22 { "寒冰射手".to_string() } else { cid.to_string() },
            |aid| match aid {
                101 => Some("亮出你的剑".to_string()),
                102 => Some("易损".to_string()),
                _ => None,
            },
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].game_id, "987654321");
        assert_eq!(entries[0].hero_name, "寒冰射手");
        assert_eq!(entries[0].result, "WIN");
        assert_eq!(entries[0].kda, "12 / 4 / 22");
        assert_eq!(entries[0].duration, "17:42");
        assert_eq!(entries[0].augments, vec!["亮出你的剑", "易损"]);
        // HexScore is not invented from KDA/result; app-core fills it from data.
        assert_eq!(entries[0].hex_score, None);
        // No creation time reported → no fabricated "recent" label.
        assert_eq!(entries[0].time_ago, "");
    }

    /// Shape of `/lol-match-history/v1/products/lol/{puuid}/matches` when the
    /// client returns full participant lists: the row must be the target's.
    #[test]
    fn lcu_history_scopes_to_target_puuid_via_identities() {
        let raw = json!({
            "accountId": 1,
            "games": {
                "gameCount": 2,
                "games": [
                    {
                        "gameId": 1001,
                        "queueId": 2400,
                        "gameMode": "KIWI",
                        "gameDuration": 1100,
                        "gameCreation": 1_700_000_000_000u64,
                        "participantIdentities": [
                            { "participantId": 1, "player": { "puuid": "other", "gameName": "Other" } },
                            { "participantId": 7, "player": { "puuid": "me", "gameName": "Me" } }
                        ],
                        "participants": [
                            { "participantId": 1, "championId": 99,
                              "stats": { "win": false, "kills": 1, "deaths": 9, "assists": 2 } },
                            { "participantId": 7, "championId": 157,
                              "stats": { "win": true, "kills": 15, "deaths": 3, "assists": 9,
                                         "item0": 3031, "item1": 0, "item6": 3340 } }
                        ]
                    },
                    {
                        // Target absent from a multi-participant game → skipped,
                        // never attributed to participants[0].
                        "gameId": 1002,
                        "gameDuration": 900,
                        "participantIdentities": [
                            { "participantId": 1, "player": { "puuid": "a" } },
                            { "participantId": 2, "player": { "puuid": "b" } }
                        ],
                        "participants": [
                            { "participantId": 1, "championId": 22, "stats": { "win": true } },
                            { "participantId": 2, "championId": 99, "stats": { "win": false } }
                        ]
                    }
                ]
            }
        });
        let entries = parse_match_history(&raw, Some("me"), |cid| format!("#{cid}"), |_| None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].game_id, "1001");
        assert_eq!(entries[0].champion_id, 157);
        assert_eq!(entries[0].result, "WIN");
        assert_eq!(entries[0].kda, "15 / 3 / 9");
        assert_eq!(entries[0].items, vec![3031]);
        assert_eq!(entries[0].game_mode, "KIWI");
        assert!(!entries[0].time_ago.is_empty());
    }

    #[test]
    fn lcu_history_skips_rows_without_real_identity_or_outcome() {
        let raw = json!({
            "games": { "games": [
                // No gameId → cannot be a real, reviewable match.
                { "participants": [ { "championId": 22, "stats": { "win": true } } ] },
                // No outcome → not shown as an invented loss.
                { "gameId": 5, "participants": [ { "championId": 22, "stats": { "kills": 3 } } ] },
                // No champion.
                { "gameId": 6, "participants": [ { "championId": 0, "stats": { "win": true } } ] },
                // Unknown augment ids keep a visible placeholder, not a guessed name.
                { "gameId": 7, "gameMode": "ARAM", "participants": [
                    { "championId": 22, "stats": { "win": false, "playerAugment1": 999 } }
                ] }
            ] }
        });
        let entries = parse_match_history(&raw, None, |cid| format!("#{cid}"), |_| None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].game_id, "7");
        assert_eq!(entries[0].result, "LOSS");
        assert_eq!(entries[0].augments, vec!["强化 #999"]);
    }

    #[test]
    fn lcu_history_handles_empty_or_malformed_payloads() {
        let none = |_: u32| -> Option<String> { None };
        assert!(parse_match_history(&json!({}), None, |c| c.to_string(), none).is_empty());
        assert!(parse_match_history(
            &json!({ "games": { "games": [] } }),
            None,
            |c| c.to_string(),
            none
        )
        .is_empty());
        assert!(parse_match_history(
            &json!({ "errorCode": "RPC_ERROR" }),
            Some("me"),
            |c| c.to_string(),
            none
        )
        .is_empty());
    }

    #[test]
    fn extract_augments_reads_slots_1_to_6_and_filters_special_ids() {
        let obj = json!({
            "playerAugment1": 101,
            "playerAugment2Id": 3176,
            "playerAugment3": 3171,
            "playerAugment4": 102,
            "playerAugment5": 103,
            "playerAugment6Id": 102
        });
        let augs = extract_participant_augments(
            &obj,
            &|aid| match aid {
                101 => Some("牙仙子".into()),
                102 => Some("屹立不倒".into()),
                103 => Some("更万用的瞄准镜".into()),
                _ => None,
            },
            false,
        );
        assert_eq!(augs, vec!["牙仙子", "屹立不倒", "更万用的瞄准镜"]);
    }
}
