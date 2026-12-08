//! Riot SGP (Service Gateway Proxy) client for cross-player match history queries.
//! Uses the local LCU league-session token + region to query SGP match history,
//! with transparent fallback to LCU endpoints when SGP is unavailable.

use anyhow::{anyhow, Result};
use base64::Engine;
use serde_json::Value;
use shared_types::{MatchHistoryEntry, MatchParticipantSummary};

use crate::{
    extract_participant_augments, finalize_participants_metrics, format_time_ago,
    participant_display_name, LcuClient, LockfileCredentials,
};

/// Map Riot/Tencent platform or region identifiers to their SGP match-history host.
/// Covers all 8 active Tencent SGP hosts (including merged super-servers NJ100/GZ100/CQ100/TJ100/TJ101)
/// as well as global Riot regional SGP hosts.
pub fn sgp_host_for_region(region: &str) -> Option<&'static str> {
    let raw = region.trim().to_ascii_uppercase();
    let norm = raw.strip_prefix("TENCENT_").unwrap_or(&raw);
    match norm {
        // Active Tencent SGP endpoints
        "HN1" => Some("https://hn1-k8s-sgp.lol.qq.com:21019"),
        "HN10" => Some("https://hn10-k8s-sgp.lol.qq.com:21019"),
        "BGP2" => Some("https://bgp2-k8s-sgp.lol.qq.com:21019"),
        "NJ100" | "HN2" | "HN3" | "HN4" | "HN6" | "HN9" | "HN11" | "HN14" | "HN15"
        | "HN17" | "HN18" | "HN19" => Some("https://nj100-sgp.lol.qq.com:21019"),
        "GZ100" | "HN5" | "HN7" | "HN8" | "HN12" | "HN13" | "HN16" => {
            Some("https://gz100-sgp.lol.qq.com:21019")
        }
        "CQ100" => Some("https://cq100-sgp.lol.qq.com:21019"),
        "TJ100" | "WT1" | "WT2" | "WT3" | "WT4" | "BGP1" => {
            Some("https://tj100-sgp.lol.qq.com:21019")
        }
        "TJ101" | "WT5" | "WT6" | "WT7" | "EDU1" => Some("https://tj101-sgp.lol.qq.com:21019"),
        "TENCENT" => Some("https://hn1-k8s-sgp.lol.qq.com:21019"),
        // Global Riot SGP match-history endpoints
        "KR" | "JP" | "JP1" => Some("https://apne1-red.pp.sgp.pvp.net"),
        "NA" | "NA1" | "BR" | "BR1" | "LA1" | "LA2" | "PBE" | "PBE1" => {
            Some("https://usw2-red.pp.sgp.pvp.net")
        }
        "EUW" | "EUW1" | "EUNE" | "EUN1" | "RU" | "TR" | "TR1" => {
            Some("https://euc1-red.pp.sgp.pvp.net")
        }
        "OC1" | "OCE" | "TW2" | "SG2" | "VN2" | "PH2" | "TH2" => {
            Some("https://apse1-red.pp.sgp.pvp.net")
        }
        _ => None,
    }
}

/// Extract the exact platform ID (e.g. `TJ101`, `HN1`, `KR`) from a Riot/Tencent
/// `league-session-token` JWT payload, without requiring any network call.
pub fn extract_platform_from_session_token(token: &str) -> Option<String> {
    let payload_b64 = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .ok()?;
    let json: Value = serde_json::from_slice(&decoded).ok()?;
    for key in ["rso_platform_id", "lol_region", "affinity", "platformId", "sub_region"] {
        if let Some(s) = json.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("TENCENT") {
                return Some(trimmed.to_string());
            }
        }
    }
    if let Some(sub) = json.get("dat").and_then(|d| d.get("r")).and_then(|v| v.as_str()) {
        let trimmed = sub.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Normalize LCU locale strings (e.g. `ko_KR`, `en_US`, `zh_CN`) to OCR lang codes.
pub fn ocr_lang_from_locale(locale: &str) -> &'static str {
    let lower = locale.trim().to_ascii_lowercase();
    if lower.starts_with("ko") {
        "ko"
    } else if lower.starts_with("en") {
        "en"
    } else {
        "ch"
    }
}

impl LcuClient {
    /// Query SGP match history by PUUID using LCU's league-session token.
    pub async fn fetch_sgp_match_history(
        &self,
        creds: &LockfileCredentials,
        puuid: &str,
        count: usize,
    ) -> Result<Value> {
        let token_val = self
            .get_json(creds, "/lol-league-session/v1/league-session-token")
            .await?;
        let token = token_val
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("empty league-session-token"))?;

        let mut platform = extract_platform_from_session_token(token);

        if platform.is_none() {
            if let Ok(auth) = self.get_json(creds, "/lol-rso-auth/v1/authorization").await {
                platform = auth
                    .get("currentPlatformId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("TENCENT"))
                    .map(ToString::to_string);
            }
        }
        if platform.is_none() {
            if let Ok(login) = self.get_json(creds, "/lol-login/v1/session").await {
                platform = login
                    .get("platformId")
                    .or_else(|| login.get("rsoPlatformId"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("TENCENT"))
                    .map(ToString::to_string);
            }
        }
        if platform.is_none() {
            let region_info = self
                .get_json(creds, "/riotclient/region-locale")
                .await
                .unwrap_or(Value::Null);
            platform = region_info
                .get("webRegion")
                .or_else(|| region_info.get("region"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
        }

        let region = platform
            .as_deref()
            .ok_or_else(|| anyhow!("cannot determine client region for SGP query"))?;

        let host = sgp_host_for_region(region)
            .ok_or_else(|| anyhow!("unsupported SGP region: {region}"))?;
        let limit = count.clamp(1, 50);
        let url = format!(
            "{host}/match-history-query/v1/products/lol/player/{puuid}/SUMMARY?startIndex=0&count={limit}"
        );
        // Use a cert-verifying client: this request carries the league-session
        // bearer token to a public host.
        let resp = self
            .secure_http_client()
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("SGP query failed: {}", resp.status()));
        }
        Ok(resp.json::<Value>().await?)
    }
}

/// Parse SGP `SUMMARY` response (`{ "games": [ { "json": { ... } } ] }`) into `MatchHistoryEntry`.
pub fn parse_sgp_match_history<FChamp, FAug>(
    raw: &Value,
    target_puuid: &str,
    resolve_champion: FChamp,
    resolve_augment: FAug,
) -> Vec<MatchHistoryEntry>
where
    FChamp: Fn(u32) -> String,
    FAug: Fn(u32) -> Option<String>,
{
    let Some(games) = raw.get("games").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for g in games {
        let payload = g.get("json").unwrap_or(g);
        let game_id = payload
            .get("gameId")
            .and_then(|v| v.as_u64())
            .map(|id| id.to_string())
            .or_else(|| {
                g.get("metadata")
                    .and_then(|m| m.get("match_id"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
            .unwrap_or_default();
        if game_id.is_empty() {
            continue;
        }
        let duration_secs = payload
            .get("gameDuration")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let queue_id = payload.get("queueId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let game_mode = payload
            .get("gameMode")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let game_creation = payload
            .get("gameCreation")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let Some(participants) = payload.get("participants").and_then(|v| v.as_array()) else {
            continue;
        };
        // SUMMARY carries all ten players; only the queried PUUID's row is
        // theirs. Never fall back to another participant.
        let Some(p) = participants
            .iter()
            .find(|p| p.get("puuid").and_then(|v| v.as_str()) == Some(target_puuid))
        else {
            continue;
        };

        let champion_id = p.get("championId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if champion_id == 0 {
            continue;
        }
        let hero_name = resolve_champion(champion_id);
        let Some(win) = p.get("win").and_then(|v| v.as_bool()) else {
            continue;
        };
        let kills = p.get("kills").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let deaths = p.get("deaths").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let assists = p.get("assists").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let damage = p
            .get("totalDamageDealtToChampions")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let damage_taken = p
            .get("totalDamageTaken")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let heal = p.get("totalHeal").and_then(|v| v.as_u64()).unwrap_or(0);
        let gold_earned = p.get("goldEarned").and_then(|v| v.as_u64()).unwrap_or(0);
        let cs = p
            .get("totalMinionsKilled")
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            .saturating_add(
                p.get("neutralMinionsKilled")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            ) as u32;
        let team_id = p.get("teamId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;

        let mut items = Vec::new();
        for key in ["item0", "item1", "item2", "item3", "item4", "item5"] {
            if let Some(id) = p.get(key).and_then(|v| v.as_u64()) {
                if id > 0 {
                    items.push(id as u32);
                }
            }
        }

        let augments = extract_participant_augments(p, &resolve_augment, false);

        let mut early_surrender = p
            .get("gameEndedInEarlySurrender")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut all_participants = Vec::with_capacity(participants.len());
        for raw_p in participants {
            let p_cid = raw_p.get("championId").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if p_cid == 0 {
                continue;
            }
            let Some(p_win) = raw_p.get("win").and_then(|v| v.as_bool()) else {
                continue;
            };
            if raw_p
                .get("gameEndedInEarlySurrender")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                early_surrender = true;
            }
            let p_puuid = raw_p
                .get("puuid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let p_items: Vec<u32> = ["item0", "item1", "item2", "item3", "item4", "item5"]
                .iter()
                .filter_map(|key| raw_p.get(*key).and_then(|v| v.as_u64()))
                .filter(|id| *id > 0)
                .map(|id| id as u32)
                .collect();
            let p_cs = raw_p
                .get("totalMinionsKilled")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                .saturating_add(
                    raw_p
                        .get("neutralMinionsKilled")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                ) as u32;
            all_participants.push(MatchParticipantSummary {
                is_me: p_puuid == target_puuid,
                puuid: p_puuid,
                summoner_name: participant_display_name(raw_p),
                champion_id: p_cid,
                hero_name: resolve_champion(p_cid),
                team_id: raw_p.get("teamId").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                win: p_win,
                kills: raw_p.get("kills").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                deaths: raw_p.get("deaths").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                assists: raw_p.get("assists").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                damage: raw_p
                    .get("totalDamageDealtToChampions")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                damage_taken: raw_p
                    .get("totalDamageTaken")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                heal: raw_p.get("totalHeal").and_then(|v| v.as_u64()).unwrap_or(0),
                gold_earned: raw_p.get("goldEarned").and_then(|v| v.as_u64()).unwrap_or(0),
                cs: p_cs,
                items: p_items,
                augments: extract_participant_augments(raw_p, &resolve_augment, false),
                damage_share: None,
                taken_share: None,
                gold_share: None,
                kill_participation: None,
                match_score: None,
                hex_score: None,
            });
        }

        let is_remake = early_surrender || (duration_secs > 0 && duration_secs < 240);
        let team_totals =
            finalize_participants_metrics(&mut all_participants, duration_secs, is_remake);
        let me_summary = all_participants.iter().find(|mp| mp.is_me).cloned();
        let tid = if team_id > 0 { team_id } else if win { 100 } else { 200 };
        let t = team_totals.get(&tid).copied().unwrap_or_default();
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
            duration: format!("{:02}:{:02}", duration_secs / 60, duration_secs % 60),
            queue_id,
            game_mode,
            augments,
            // Filled in from dataset augment ratings by app-core.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_regions_and_locales() {
        assert_eq!(
            sgp_host_for_region("HN1"),
            Some("https://hn1-k8s-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("TJ101"),
            Some("https://tj101-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("TENCENT_NJ100"),
            Some("https://nj100-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("GZ100"),
            Some("https://gz100-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("CQ100"),
            Some("https://cq100-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("TJ100"),
            Some("https://tj100-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("BGP2"),
            Some("https://bgp2-k8s-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("HN10"),
            Some("https://hn10-k8s-sgp.lol.qq.com:21019")
        );
        assert_eq!(
            sgp_host_for_region("kr"),
            Some("https://apne1-red.pp.sgp.pvp.net")
        );
        assert_eq!(ocr_lang_from_locale("ko_KR"), "ko");
        assert_eq!(ocr_lang_from_locale("en_US"), "en");
        assert_eq!(ocr_lang_from_locale("zh_CN"), "ch");

        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"rso_platform_id":"TJ101","sub":"abc"}"#);
        let fake_jwt = format!("eyJhbGciOiJub25lIn0.{payload}.sig");
        assert_eq!(
            extract_platform_from_session_token(&fake_jwt).as_deref(),
            Some("TJ101")
        );
    }

    #[test]
    fn parses_sgp_summary_games() {
        let raw = serde_json::json!({
            "games": [{
                "json": {
                    "gameId": 888999,
                    "gameDuration": 1020,
                    "queueId": 450,
                    "gameMode": "ARAM",
                    "gameCreation": 0,
                    "participants": [{
                        "puuid": "p-1",
                        "championId": 22,
                        "win": true,
                        "kills": 12,
                        "deaths": 4,
                        "assists": 18,
                        "totalDamageDealtToChampions": 48000,
                        "totalDamageTaken": 19000,
                        "totalHeal": 3200,
                        "item0": 3032,
                        "item1": 3085,
                        "playerAugment1": 101
                    }]
                }
            }]
        });
        let list = parse_sgp_match_history(
            &raw,
            "p-1",
            |id| if id == 22 { "寒冰射手".into() } else { format!("#{id}") },
            |aid| if aid == 101 { Some("易损".into()) } else { None },
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].hero_name, "寒冰射手");
        assert_eq!(list[0].items, vec![3032, 3085]);
        assert_eq!(list[0].augments, vec!["易损"]);
        // No KDA/result-derived score and no invented "recent" label.
        assert_eq!(list[0].hex_score, None);
        assert_eq!(list[0].duration, "17:00");
        assert_eq!(list[0].time_ago, "");
    }

    /// SUMMARY games list all ten players; only the queried PUUID's row may be
    /// used, and a game where that PUUID is absent must be dropped instead of
    /// being attributed to `participants[0]`.
    #[test]
    fn sgp_history_scopes_to_target_puuid() {
        let raw = serde_json::json!({
            "games": [
                {
                    "metadata": { "match_id": "HN1_1" },
                    "json": {
                        "gameId": 1,
                        "gameDuration": 1200,
                        "queueId": 2400,
                        "gameMode": "KIWI",
                        "gameCreation": 1_700_000_000_000u64,
                        "participants": [
                            { "puuid": "enemy", "championId": 99, "win": false,
                              "kills": 2, "deaths": 8, "assists": 3 },
                            { "puuid": "me", "championId": 157, "win": true,
                              "kills": 9, "deaths": 2, "assists": 11 }
                        ]
                    }
                },
                {
                    "json": {
                        "gameId": 2,
                        "participants": [
                            { "puuid": "someone-else", "championId": 22, "win": true }
                        ]
                    }
                },
                {
                    // Missing outcome → skipped, not shown as a loss.
                    "json": {
                        "gameId": 3,
                        "participants": [ { "puuid": "me", "championId": 22 } ]
                    }
                }
            ]
        });
        let list = parse_sgp_match_history(&raw, "me", |id| format!("#{id}"), |_| None);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].game_id, "1");
        assert_eq!(list[0].champion_id, 157);
        assert_eq!(list[0].result, "WIN");
        assert_eq!(list[0].kda, "9 / 2 / 11");
        assert_eq!(list[0].game_mode, "KIWI");
        assert!(!list[0].time_ago.is_empty());
    }

    #[test]
    fn sgp_history_handles_empty_or_error_payloads() {
        let champ = |c: u32| c.to_string();
        let none = |_: u32| -> Option<String> { None };
        for raw in [
            serde_json::json!({}),
            serde_json::json!({ "games": [] }),
            serde_json::json!({ "httpStatus": 401, "message": "unauthorized" }),
        ] {
            assert!(parse_sgp_match_history(&raw, "me", champ, none).is_empty());
        }
    }

    #[test]
    fn parses_multi_player_shares_score_and_remake() {
        let raw = serde_json::json!({
            "games": [
                {
                    "json": {
                        "gameId": 777001,
                        "gameDuration": 1080,
                        "queueId": 2400,
                        "gameMode": "KIWI",
                        "gameCreation": 1_700_000_000_000u64,
                        "participants": [
                            {
                                "puuid": "me", "riotIdGameName": "Me", "riotIdTagline": "CN1",
                                "teamId": 100, "championId": 22, "win": true,
                                "kills": 12, "deaths": 3, "assists": 18,
                                "totalDamageDealtToChampions": 40000, "totalDamageTaken": 18000,
                                "totalHeal": 2500, "goldEarned": 15000, "playerAugment1": 101
                            },
                            {
                                "puuid": "ally2", "riotIdGameName": "Ally2", "riotIdTagline": "CN1",
                                "teamId": 100, "championId": 157, "win": true,
                                "kills": 8, "deaths": 5, "assists": 12,
                                "totalDamageDealtToChampions": 40000, "totalDamageTaken": 22000,
                                "totalHeal": 1000, "goldEarned": 15000, "playerAugment1": 101
                            },
                            {
                                "puuid": "enemy1", "riotIdGameName": "Enemy1", "riotIdTagline": "CN1",
                                "teamId": 200, "championId": 99, "win": false,
                                "kills": 5, "deaths": 10, "assists": 6,
                                "totalDamageDealtToChampions": 30000, "totalDamageTaken": 20000,
                                "totalHeal": 1000, "goldEarned": 12000
                            },
                            {
                                "puuid": "enemy2", "riotIdGameName": "Enemy2", "riotIdTagline": "CN1",
                                "teamId": 200, "championId": 4, "win": false,
                                "kills": 3, "deaths": 10, "assists": 5,
                                "totalDamageDealtToChampions": 20000, "totalDamageTaken": 20000,
                                "totalHeal": 500, "goldEarned": 10000
                            }
                        ]
                    }
                },
                {
                    "json": {
                        "gameId": 777002,
                        "gameDuration": 185,
                        "queueId": 450,
                        "gameMode": "ARAM",
                        "participants": [
                            {
                                "puuid": "me", "teamId": 100, "championId": 22, "win": false,
                                "gameEndedInEarlySurrender": true,
                                "kills": 0, "deaths": 0, "assists": 0,
                                "totalDamageDealtToChampions": 1200, "totalDamageTaken": 800,
                                "goldEarned": 2000
                            },
                            {
                                "puuid": "ally2", "teamId": 100, "championId": 157, "win": false,
                                "gameEndedInEarlySurrender": true,
                                "kills": 0, "deaths": 0, "assists": 0,
                                "totalDamageDealtToChampions": 800, "totalDamageTaken": 800,
                                "goldEarned": 2000
                            }
                        ]
                    }
                }
            ]
        });

        let list = parse_sgp_match_history(
            &raw,
            "me",
            |id| format!("Hero{id}"),
            |aid| (aid == 101).then(|| "易损".to_string()),
        );
        assert_eq!(list.len(), 2);

        let g1 = &list[0];
        assert_eq!(g1.result, "WIN");
        assert!(!g1.is_remake);
        assert_eq!(g1.participants.len(), 4);
        assert_eq!(g1.team_total_kills, 20);
        assert_eq!(g1.team_total_damage, 80000);
        assert_eq!(g1.damage_share, Some(0.5));
        assert_eq!(g1.gold_share, Some(0.5));
        assert_eq!(g1.kill_participation, Some(1.0));
        assert!(g1.match_score.unwrap() > 75.0);

        let g2 = &list[1];
        assert!(g2.is_remake);
        assert_eq!(g2.result, "REMAKE");
        assert_eq!(g2.match_score, None);
    }
}
