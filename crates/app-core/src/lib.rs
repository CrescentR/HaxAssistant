pub mod ocr_worker;
pub mod player_store;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};
use data_runtime::Dataset;
use data_updater::{inspect_asset_status, verify_manifest, ManifestReport};
use lcu_client::sgp::{ocr_lang_from_locale, parse_sgp_match_history};
use lcu_client::{
    discover_lockfile, enrich_match_from_lcu_detail, extract_gameflow_game_id,
    extract_lobby_party_puuids, parse_match_history, LcuClient,
};
use ocr_worker::{cleanup_ocr_cache as cleanup_ocr_cache_files, OcrLauncher, PersistentOcrWorker};
use player_store::PlayerStore;
use serde_json::{json, Value};
use shared_types::{
    AppSettings, ArurfRecommendation, AssetSyncResult, AssetSyncStatus, AugmentOfferRound,
    AugmentOfferStatsReport, AugmentRecommendationCard, BenchGrabStatus, DataUpdateOutcome,
    EnemyCounterAnalysis, GamePlayerIntel, IntelCacheStatus, ItemPlan, ItemSetSyncResult,
    LcuStatus, LeagueWindowMode, LineupEvaluation, LiveGameSnapshot, MatchHistoryEntry,
    MatchHistoryResponse, OcrCacheCleanupReport, OverlayStatePayload, PlayerEncounterRecord,
    PlayerEncounterSummary, PlayerLibraryBundle, PlayerMarker, PlayerProfile, PlayerSearchResult,
    PostgameReview, RunePagePlan, RuntimeSummary, ScreenRect, SummonerSpellSnapshot,
};

const INTEL_CACHE_TTL_SECS: u64 = 300;

#[derive(Debug, Clone)]
struct CachedIntelEntry {
    intel: GamePlayerIntel,
    /// Historical `game_id -> same-team participant PUUIDs` for real premade detection.
    same_team_peers_by_game: HashMap<String, Vec<String>>,
    fetched_at_epoch: u64,
}

#[derive(Debug, Clone)]
pub struct LcuPollOutcome {
    pub status: LcuStatus,
    pub overlay_state: OverlayStatePayload,
    pub changed: bool,
    pub auto_accepted: bool,
    pub auto_grabbed_champion_id: Option<u32>,
}

pub struct HexBoxCore {
    pub root: PathBuf,
    dataset: RwLock<Arc<Dataset>>,
    model_dir: PathBuf,
    pub lcu: LcuClient,
    pub player_store: PlayerStore,
    settings: RwLock<AppSettings>,
    overlay_state: RwLock<OverlayStatePayload>,
    ocr_worker: Mutex<PersistentOcrWorker>,
    ready_check_seen_at: Mutex<Option<Instant>>,
    pending_bench_grab: Mutex<Option<u32>>,
    bench_autograb_cancelled: Mutex<bool>,
    last_auto_spell_champ_id: Mutex<Option<u32>>,
    /// Whether the current champ-select lobby is an ARAM(-family) queue; None
    /// until the gameflow session has been checked this phase.
    champ_select_is_aram: Mutex<Option<bool>>,
    last_recorded_live_key: Mutex<Option<String>>,
    /// Timestamp when the current active match began (used to key persisted offer logs).
    active_match_started_epoch: Mutex<Option<u64>>,
    /// Exact Riot `gameId` of the active match from `/lol-gameflow/v1/session` (MatchReceipt).
    active_game_id: Mutex<Option<String>>,
    /// Client-native augment ID -> localized name table from `/lol-game-data/assets/v1/cherry-augments.json`.
    lcu_cherry_augments: RwLock<HashMap<u32, String>>,
    intel_cache: RwLock<HashMap<String, CachedIntelEntry>>,
    last_intel_refresh_epoch: RwLock<Option<u64>>,
    data_sync_in_flight: AtomicBool,
}

struct SyncInFlightGuard<'a>(&'a AtomicBool);

impl Drop for SyncInFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Normalize a summoner/riot-id name for equality checks: strip any `#tag`,
/// trim, and case-fold. LCU `current-summoner` and liveclientdata report names
/// in different formats (`GameName` vs `GameName#Tag`), so raw comparison
/// fails to recognize the same player.
fn normalize_summoner_name(name: &str) -> String {
    name.split('#')
        .next()
        .unwrap_or(name)
        .trim()
        .to_lowercase()
}

/// Actionable copy for a running League client the assistant cannot authenticate to.
fn lcu_access_issue_message(issue: Option<&str>) -> &'static str {
    match issue {
        Some(lcu_client::ELEVATION_MISMATCH) => {
            "已检测到英雄联盟客户端，但客户端以管理员权限运行（WeGame 默认），助手以普通权限运行，系统不允许读取其连接信息。请以普通权限启动 WeGame/英雄联盟，或以管理员身份运行助手后刷新。"
        }
        Some(lcu_client::CLIENT_ACCESS_DENIED) => {
            "已检测到英雄联盟客户端，但系统拒绝读取其进程信息，且未找到可用的 lockfile。请重启英雄联盟客户端后刷新。"
        }
        Some(lcu_client::CREDENTIALS_UNAVAILABLE) => {
            "已检测到英雄联盟客户端，但客户端尚未提供连接信息（lockfile 为空）。请登录到大厅后刷新。"
        }
        _ => "已检测到英雄联盟客户端，但无法读取客户端连接信息。请登录后刷新，并确认客户端与助手以相同权限启动。",
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `gameName#tagLine` from a current-summoner payload (falls back to the
/// legacy `displayName`).
fn summoner_display_name(summoner: &Value) -> Option<String> {
    let name = summoner
        .get("gameName")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            summoner
                .get("displayName")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
        })?;
    match summoner
        .get("tagLine")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        Some(tag) => Some(format!("{name}#{tag}")),
        None => Some(name.to_string()),
    }
}

/// Mean dataset HexScore of the given augments for `hero_name`. Only rows
/// backed by real samples (`games > 0`) count, so default/placeholder scores
/// never leak in. `None` when nothing could be rated.
fn augment_hex_score(ds: &Dataset, hero_name: &str, augments: &[String]) -> Option<f64> {
    let hero_rows = ds
        .hero_augment_stats
        .get(hero_name)
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let scores: Vec<f64> = augments
        .iter()
        .filter_map(|name| {
            hero_rows
                .iter()
                .find(|r| r.augment_name == *name && r.games > 0)
                .map(|r| r.hex_score)
                .or_else(|| {
                    ds.augments_full
                        .iter()
                        .find(|a| a.augment_name == *name && a.games > 0)
                        .map(|a| a.hex_score)
                })
        })
        .filter(|s| s.is_finite())
        .collect();
    if scores.is_empty() {
        return None;
    }
    let mean = scores.iter().sum::<f64>() / scores.len() as f64;
    Some((mean * 10.0).round() / 10.0)
}

/// Mean of the rated matches' HexScores; unrated matches are skipped.
fn mean_match_hex_score(matches: &[MatchHistoryEntry]) -> Option<f64> {
    let rated: Vec<f64> = matches.iter().filter_map(|m| m.hex_score).collect();
    if rated.is_empty() {
        return None;
    }
    let mean = rated.iter().sum::<f64>() / rated.len() as f64;
    Some((mean * 10.0).round() / 10.0)
}

impl HexBoxCore {
    pub fn initialize(root: &Path) -> Result<Self> {
        Self::initialize_with_resources(root, root)
    }

    pub fn initialize_with_resources(root: &Path, resource_root: &Path) -> Result<Self> {
        data_updater::recover_runtime_update(&data_runtime::resolve_data_dir(root))?;
        let dataset = Dataset::load_from_root(root)?;
        let data_dir = dataset.data_dir.clone();
        let settings = load_settings_file(&data_dir);
        lcu_client::set_lcu_install_dir_override(
            (!settings.lcu_install_dir.trim().is_empty())
                .then(|| PathBuf::from(settings.lcu_install_dir.trim())),
        );
        let launcher = resolve_ocr_launcher(resource_root);
        let bundled_models = resolve_model_dir(resource_root);
        let model_dir = if root != resource_root && env_path("ARAM_ASSISTANT_OCR_MODEL_DIR").is_none() {
            let writable_models = root.join("models");
            match seed_writable_models(&bundled_models, &writable_models) {
                Ok(()) => writable_models,
                Err(err) => {
                    eprintln!("[ocr] 初始化本地模型目录失败: {err:#}");
                    bundled_models
                }
            }
        } else {
            bundled_models
        };
        let ocr_worker =
            PersistentOcrWorker::new(launcher, data_dir.clone(), model_dir.clone());
        let player_store = PlayerStore::load(&data_dir);

        Ok(Self {
            root: root.to_path_buf(),
            dataset: RwLock::new(Arc::new(dataset)),
            model_dir,
            lcu: LcuClient::new(),
            player_store,
            settings: RwLock::new(settings),
            overlay_state: RwLock::new(OverlayStatePayload::default()),
            ocr_worker: Mutex::new(ocr_worker),
            ready_check_seen_at: Mutex::new(None),
            pending_bench_grab: Mutex::new(None),
            bench_autograb_cancelled: Mutex::new(false),
            last_auto_spell_champ_id: Mutex::new(None),
            champ_select_is_aram: Mutex::new(None),
            last_recorded_live_key: Mutex::new(None),
            active_match_started_epoch: Mutex::new(None),
            active_game_id: Mutex::new(None),
            lcu_cherry_augments: RwLock::new(HashMap::new()),
            intel_cache: RwLock::new(HashMap::new()),
            last_intel_refresh_epoch: RwLock::new(None),
            data_sync_in_flight: AtomicBool::new(false),
        })
    }

    pub fn dataset(&self) -> Arc<Dataset> {
        self.dataset.read().unwrap().clone()
    }

    pub fn data_dir(&self) -> PathBuf {
        self.dataset().data_dir.clone()
    }

    pub fn model_dir(&self) -> PathBuf {
        self.model_dir.clone()
    }

    pub fn reload_dataset(&self) -> Result<RuntimeSummary> {
        let fresh = Dataset::load_from_root(&self.root)?;
        if let Ok(mut guard) = self.dataset.write() {
            *guard = Arc::new(fresh);
        }
        Ok(self.runtime_summary())
    }

    pub fn runtime_summary(&self) -> RuntimeSummary {
        let ds = self.dataset();
        RuntimeSummary {
            patch: ds.patch().to_string(),
            report_date: ds.report_date().to_string(),
            hero_count: ds.champions.len(),
            augment_count: ds.augments_full.len(),
            mechanic_link_count: ds.mechanic_pairs.links.len(),
            mechanic_conflict_count: ds.mechanic_pairs.conflicts.len(),
            data_root: ds.data_dir.display().to_string(),
        }
    }

    pub fn get_settings(&self) -> AppSettings {
        self.settings
            .read()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn update_settings(&self, mut next: AppSettings) -> Result<AppSettings> {
        // A write without the schema version comes from settings loaded before
        // the migration (e.g. a stale frontend copy); its auto-grab `true` is
        // the old default, not a choice, so it must not re-enable auto-grab.
        next.migrate_legacy();
        lcu_client::set_lcu_install_dir_override(
            (!next.lcu_install_dir.trim().is_empty())
                .then(|| PathBuf::from(next.lcu_install_dir.trim())),
        );
        if let Ok(mut guard) = self.settings.write() {
            *guard = next.clone();
        }
        save_settings_file(&self.data_dir(), &next)?;
        Ok(next)
    }

    pub fn get_overlay_state(&self) -> OverlayStatePayload {
        self.overlay_state
            .read()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    pub fn set_overlay_state(&self, next: OverlayStatePayload) -> OverlayStatePayload {
        self.set_overlay_state_if_changed(next).0
    }

    pub fn set_overlay_state_if_changed(
        &self,
        next: OverlayStatePayload,
    ) -> (OverlayStatePayload, bool) {
        if let Ok(mut guard) = self.overlay_state.write() {
            if *guard == next {
                return (guard.clone(), false);
            }
            *guard = next.clone();
            return (next, true);
        }
        (next, false)
    }

    pub fn champion_name_by_id(&self, id: u32) -> Option<String> {
        let id_str = id.to_string();
        let ds = self.dataset();
        ds.champions
            .iter()
            .find(|c| c.id == id_str)
            .map(|c| c.hero.clone())
    }

    pub fn champion_id_by_name(&self, name: &str) -> Option<u32> {
        let ds = self.dataset();
        ds.find_champion(name)
            .and_then(|c| c.id.parse::<u32>().ok())
    }

    pub fn augment_name_by_id(&self, id: u32) -> Option<String> {
        let ds = self.dataset();
        if let Some(found) = ds.augments_full.iter().find(|a| a.augment_id == id) {
            return Some(found.augment_name.clone());
        }
        if let Ok(guard) = self.lcu_cherry_augments.read() {
            if let Some(lcu_name) = guard.get(&id) {
                return Some(ds.resolve_augment_alias(lcu_name));
            }
        }
        None
    }

    async fn ensure_lcu_cherry_augments(&self, creds: &lcu_client::LockfileCredentials) {
        let already_loaded = self
            .lcu_cherry_augments
            .read()
            .map(|g| !g.is_empty())
            .unwrap_or(false);
        if already_loaded {
            return;
        }
        if let Ok(map) = self.lcu.fetch_cherry_augments(creds).await {
            if !map.is_empty() {
                if let Ok(mut guard) = self.lcu_cherry_augments.write() {
                    *guard = map;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // P0: Data/Model sync, OCR cache cleanup, client locale
    // -----------------------------------------------------------------------

    pub fn get_asset_sync_status(&self) -> AssetSyncStatus {
        inspect_asset_status(&self.data_dir(), &self.model_dir)
    }

    pub fn resolve_data_sync_url(&self, source_url: Option<&str>) -> String {
        source_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                let s = self.get_settings().data_sync_url;
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            })
            .or_else(|| {
                std::env::var("HAXASSISTANT_DATA_SYNC_URL")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                option_env!("HAXASSISTANT_DATA_SYNC_URL")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| {
                if cfg!(debug_assertions) {
                    "http://127.0.0.1:8787".to_string()
                } else {
                    String::new()
                }
            })
    }

    /// True when the League client is not in champ select or an active match,
    /// so swapping the local runtime dataset will not disrupt live decisions.
    pub fn is_safe_to_swap_data(&self) -> bool {
        let state = self.get_overlay_state();
        if state.live_game_ready {
            return false;
        }
        let lcu = state.lcu;
        if !lcu.connected {
            return true;
        }
        !matches!(
            lcu.phase.as_str(),
            "ReadyCheck" | "ChampSelect" | "GameStart" | "InProgress" | "Reconnect"
        )
    }

    fn acquire_sync_guard(&self) -> Result<SyncInFlightGuard<'_>> {
        if self
            .data_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(anyhow!("已有数据更新任务正在进行，请稍候"));
        }
        Ok(SyncInFlightGuard(&self.data_sync_in_flight))
    }

    /// Check or apply an atomic whole-bundle update via `/api/hexdata/meta` +
    /// `/api/hexdata/runtime-bundle`. Reloads the in-memory dataset on success.
    pub async fn sync_runtime_bundle(
        &self,
        source_url: Option<&str>,
        apply: bool,
    ) -> Result<DataUpdateOutcome> {
        let _guard = self.acquire_sync_guard()?;
        let url = self.resolve_data_sync_url(source_url);
        if url.is_empty() {
            return Err(anyhow!("暂未配置数据更新服务，请稍后重试"));
        }
        let mut out = data_updater::run_runtime_update_if(
            &url,
            &self.data_dir(),
            apply && self.is_safe_to_swap_data(),
            || self.is_safe_to_swap_data(),
        )
        .await?;
        if out.status == "updated" {
            self.reload_dataset()?;
        }
        // Keep the compiled backend URL private from the UI layer.
        out.source_url.clear();
        Ok(out)
    }

    pub async fn sync_remote_assets(
        &self,
        source_url: Option<&str>,
        include_models: bool,
    ) -> Result<AssetSyncResult> {
        let _guard = self.acquire_sync_guard()?;
        let url = self.resolve_data_sync_url(source_url);
        if url.is_empty() {
            return Err(anyhow!("暂未配置数据更新服务，请稍后重试"));
        }

        // Prefer atomic whole-bundle updates (`/api/hexdata/meta` + `/api/hexdata/runtime-bundle`).
        // Fall back to legacy file-by-file `/data/manifest.json` sync only when the server
        // does not expose the bundle meta endpoint (HTTP 404).
        match data_updater::run_runtime_update_if(
            &url,
            &self.data_dir(),
            self.is_safe_to_swap_data(),
            || self.is_safe_to_swap_data(),
        )
        .await
        {
            Ok(bundle_out) => {
                if matches!(bundle_out.status.as_str(), "disabled" | "available") {
                    return Err(anyhow!("{}", bundle_out.message));
                }
                if bundle_out.status == "updated" {
                    self.reload_dataset()?;
                }
                let (downloaded_model_files, failed_files, skipped_models) = if include_models {
                    data_updater::sync_missing_models(&url, &self.data_dir(), &self.model_dir)
                        .await
                        .unwrap_or_else(|err| (Vec::new(), vec![err.to_string()], 0))
                } else {
                    (Vec::new(), Vec::new(), 0)
                };
                let status = inspect_asset_status(&self.data_dir(), &self.model_dir);
                let skipped_data = if bundle_out.status == "already_latest" {
                    status.present_data_files
                } else {
                    0
                };
                let patch = if bundle_out.patch.is_empty() {
                    status.patch.clone()
                } else {
                    bundle_out.patch
                };
                let report_date = if bundle_out.report_date.is_empty() {
                    status.report_date.clone()
                } else {
                    bundle_out.report_date
                };
                Ok(AssetSyncResult {
                    source_url: String::new(),
                    patch,
                    report_date,
                    downloaded_data_files: bundle_out.updated_files,
                    downloaded_model_files,
                    skipped_files: skipped_data + skipped_models,
                    failed_files,
                    status,
                })
            }
            Err(bundle_err) if bundle_err.is::<data_updater::MetaEndpointNotFound>() => {
                if !self.is_safe_to_swap_data() {
                    return Err(anyhow!("对局进行中，请在对局结束后更新数据"));
                }
                let mut result = data_updater::sync_remote_assets_if(
                    &url,
                    &self.data_dir(),
                    &self.model_dir,
                    include_models,
                    || self.is_safe_to_swap_data(),
                )
                .await?;
                if !result.downloaded_data_files.is_empty() {
                    self.reload_dataset()?;
                }
                result.source_url.clear();
                Ok(result)
            }
            Err(err) => Err(err),
        }
    }

    pub fn cleanup_ocr_cache(&self) -> OcrCacheCleanupReport {
        cleanup_ocr_cache_files(&self.data_dir())
    }

    pub async fn get_client_locale(&self) -> String {
        if let Some(creds) = discover_lockfile() {
            if let Some(locale) = self.lcu.fetch_client_locale(&creds).await {
                return locale;
            }
        }
        self.get_overlay_state()
            .lcu
            .locale
            .unwrap_or_else(|| "zh_CN".to_string())
    }

    fn current_ocr_lang(&self) -> &'static str {
        let locale = self
            .get_overlay_state()
            .lcu
            .locale
            .unwrap_or_else(|| "zh_CN".to_string());
        ocr_lang_from_locale(&locale)
    }

    pub fn verify_data_manifest(&self) -> Result<ManifestReport> {
        verify_manifest(&self.data_dir())
    }

    // -----------------------------------------------------------------------
    // Recommendations, Manual Augment Overrides & Offer Stats
    // -----------------------------------------------------------------------

    pub fn evaluate_augment_offer(
        &self,
        hero_name: &str,
        candidate_names: &[String],
        stage: u8,
        confirmed_augments: &[String],
    ) -> Vec<AugmentRecommendationCard> {
        let mode = self.get_settings().augment_value_mode;
        let ds = self.dataset();
        reco_engine::evaluate_augment_offer_with_mode(
            &ds,
            hero_name,
            candidate_names,
            stage,
            confirmed_augments,
            &mode,
        )
    }

    pub fn set_manual_augment_selection(&self, confirmed_augments: Vec<String>) -> OverlayStatePayload {
        let mut state = self.overlay_state.write().unwrap();
        let mut confirmed = Vec::new();
        for name in confirmed_augments {
            let name = name.trim();
            if !name.is_empty() && !confirmed.iter().any(|existing| existing == name) {
                confirmed.push(name.to_string());
            }
        }
        confirmed.truncate(4);
        let new_picks: Vec<_> = if state.live_game_ready {
            confirmed.iter().filter(|name| !state.confirmed_augments.contains(name)).cloned().collect()
        } else {
            Vec::new()
        };
        for round in &mut state.round_offers {
            if let Some(ref p) = round.picked {
                if !confirmed.contains(p) {
                    round.picked = None;
                }
            }
            if round.picked.is_none() {
                if let Some(matched) = round
                    .candidates
                    .iter()
                    .find(|c| confirmed.iter().any(|x| x == *c))
                {
                    round.picked = Some(matched.clone());
                }
            }
        }
        state.confirmed_augments = confirmed;
        state.stage = (state.confirmed_augments.len() as u8 + 1).min(4);
        let saved = state.clone();
        drop(state);
        for name in new_picks {
            self.player_store.record_augment_pick(&name);
        }
        if !saved.round_offers.is_empty() {
            self.persist_active_round_offers(&saved.hero_name, &saved.round_offers);
        }
        saved
    }

    /// Manually override a single candidate slot (1..=4) when OCR misreads or user rerolls.
    pub fn set_manual_augment_override(
        &self,
        slot: usize,
        augment_name: String,
    ) -> Result<OverlayStatePayload> {
        if !(1..=4).contains(&slot) {
            return Err(anyhow!("slot must be 1, 2, 3, or 4"));
        }
        let trimmed = augment_name.trim().to_string();
        if trimmed.is_empty() {
            return Err(anyhow!("augment name cannot be empty"));
        }
        let mut state = self.overlay_state.write().unwrap();
        let target_len = slot.max(3);
        while state.candidate_augments.len() < target_len {
            state.candidate_augments.push(String::new());
        }
        state.candidate_augments[slot - 1] = trimmed.clone();
        state.ocr_status = Some(format!("已手动修正槽位 #{slot} → {trimmed}"));
        Ok(state.clone())
    }

    pub fn confirm_ocr_augment(&self, name: &str) -> Result<OverlayStatePayload> {
        let trimmed = name.trim();
        let state = {
            let mut state = self.overlay_state.write().unwrap();
            if !state.live_game_ready {
                return Err(anyhow!("当前不在进行中的对局"));
            }
            let in_live_candidates = (3..=4).contains(&state.candidate_augments.len())
                && state.candidate_augments.iter().any(|candidate| candidate == trimmed);
            let in_unpicked_round = state
                .round_offers
                .iter()
                .rev()
                .find(|r| r.picked.is_none() && !r.candidates.is_empty())
                .is_some_and(|r| r.candidates.iter().any(|c| c == trimmed));
            if !in_live_candidates && !in_unpicked_round {
                return Err(anyhow!("该强化已不在当前或上一轮待确认候选中"));
            }
            if trimmed.is_empty()
                || state.confirmed_augments.iter().any(|x| x == trimmed)
                || state.confirmed_augments.len() >= 4
            {
                return Err(anyhow!("该强化已记录，或本局已记录四轮强化"));
            }
            let current_stage = state.stage;
            if let Some(round) = state
                .round_offers
                .iter_mut()
                .rev()
                .find(|r| r.picked.is_none() && r.candidates.iter().any(|c| c == trimmed))
            {
                round.picked = Some(trimmed.to_string());
            } else if let Some(round) = state
                .round_offers
                .iter_mut()
                .rev()
                .find(|r| r.candidates.iter().any(|c| c == trimmed))
            {
                round.picked = Some(trimmed.to_string());
            } else {
                let cands = state.candidate_augments.clone();
                state.round_offers.push(AugmentOfferRound {
                    stage: current_stage,
                    candidates: cands,
                    picked: Some(trimmed.to_string()),
                });
            }
            state.confirmed_augments.push(trimmed.to_string());
            state.candidate_augments.clear();
            state.card_rects.clear();
            state.stage = (state.confirmed_augments.len() as u8 + 1).min(4);
            state.ocr_status = Some(format!("已标记本局选择：{trimmed}"));
            state.clone()
        };
        self.player_store.record_augment_pick(trimmed);
        self.persist_active_round_offers(&state.hero_name, &state.round_offers);
        Ok(state)
    }

    pub fn set_augment_stage(&self, stage: u8) -> Result<OverlayStatePayload> {
        let mut state = self.overlay_state.write().unwrap();
        if !state.live_game_ready || !(1..=4).contains(&stage) {
            return Err(anyhow!("无法设置当前强化轮次"));
        }
        state.stage = stage;
        Ok(state.clone())
    }

    pub fn get_augment_offer_stats(&self, top_n: usize) -> AugmentOfferStatsReport {
        self.player_store.get_offer_stats(top_n)
    }

    pub fn analyze_enemy_counter(
        &self,
        ally_hero_name: &str,
        enemy_hero_names: &[String],
    ) -> EnemyCounterAnalysis {
        reco_engine::analyze_enemy_counter(&self.dataset(), ally_hero_name, enemy_hero_names)
    }

    pub fn evaluate_5v5_lineup(
        &self,
        ally_names: &[String],
        enemy_names: &[String],
        bench_names: &[String],
        local_hero_name: &str,
    ) -> LineupEvaluation {
        reco_engine::evaluate_5v5_lineup(
            &self.dataset(),
            ally_names,
            enemy_names,
            bench_names,
            local_hero_name,
        )
    }

    /// Purchase order for the hero currently in the overlay state (live game),
    /// or for the explicitly given hero / gold / inventory.
    pub fn item_plan(
        &self,
        hero_name: Option<&str>,
        current_gold: Option<f64>,
        owned_item_ids: Option<&[u32]>,
        enemy_names: Option<&[String]>,
    ) -> ItemPlan {
        let state = self.get_overlay_state();
        let target_hero = hero_name.unwrap_or(&state.hero_name);
        let confirmed: &[String] = if hero_name.is_none() || hero_name == Some(state.hero_name.as_str()) {
            &state.confirmed_augments
        } else {
            &[]
        };
        reco_engine::plan_item_order_with_augments(
            &self.dataset(),
            target_hero,
            current_gold.unwrap_or(state.current_gold),
            owned_item_ids.unwrap_or(&state.owned_item_ids),
            enemy_names.unwrap_or(&state.enemy_team),
            confirmed,
        )
    }

    pub fn postgame_review(&self, entry: &MatchHistoryEntry) -> PostgameReview {
        let mut review = reco_engine::review_match(&self.dataset(), entry);
        review.offer_rounds = self.player_store.find_offer_rounds_for_match(
            &entry.game_id,
            &review.hero_name,
            entry.game_creation,
            &entry.augments,
        );
        review
    }

    fn persist_active_round_offers(&self, hero_name: &str, rounds: &[AugmentOfferRound]) {
        if hero_name.trim().is_empty() || rounds.is_empty() {
            return;
        }
        let started = {
            let mut guard = self.active_match_started_epoch.lock().unwrap();
            *guard.get_or_insert_with(now_epoch_secs)
        };
        let game_id = self.active_game_id.lock().ok().and_then(|g| g.clone());
        self.player_store
            .upsert_match_offer_log(game_id, hero_name, started, rounds.to_vec());
    }

    // -----------------------------------------------------------------------
    // P1: Summoner Spells, Item Set Sync, ARURF & Runes
    // -----------------------------------------------------------------------

    pub async fn get_summoner_spell_snapshot(&self) -> SummonerSpellSnapshot {
        let settings = self.get_settings();
        let state = self.get_overlay_state();
        let ds = self.dataset();

        let mut in_champ_select = false;
        let mut champion_id = self.champion_id_by_name(&state.hero_name);
        let mut hero_name = Some(state.hero_name.clone());
        let mut spell1_id = None;
        let mut spell2_id = None;

        if let Some(creds) = discover_lockfile() {
            if let Ok((cid, s1, s2)) = self.lcu.fetch_current_summoner_spells(&creds).await {
                in_champ_select = true;
                if let Some(id) = cid {
                    champion_id = Some(id);
                    hero_name = self.champion_name_by_id(id).or(hero_name);
                }
                spell1_id = s1;
                spell2_id = s2;
            }
        }

        let target_hero = hero_name.as_deref().unwrap_or(&state.hero_name);
        let (rec1, rec2) =
            reco_engine::recommend_aram_spells(&ds, target_hero, &settings.summoner_flash_slot);

        SummonerSpellSnapshot {
            in_champ_select,
            champion_id,
            hero_name,
            spell1_id,
            spell2_id,
            spell1_name: spell1_id
                .map(|id| reco_engine::summoner_spell_name(id).to_string())
                .unwrap_or_else(|| "未读取".to_string()),
            spell2_name: spell2_id
                .map(|id| reco_engine::summoner_spell_name(id).to_string())
                .unwrap_or_else(|| "未读取".to_string()),
            recommended_spell1_id: rec1,
            recommended_spell2_id: rec2,
            recommended_spell1_name: reco_engine::summoner_spell_name(rec1).to_string(),
            recommended_spell2_name: reco_engine::summoner_spell_name(rec2).to_string(),
            flash_slot: settings.summoner_flash_slot,
        }
    }

    pub async fn apply_summoner_spells(
        &self,
        spell1_id: Option<u32>,
        spell2_id: Option<u32>,
    ) -> Result<SummonerSpellSnapshot> {
        let creds = discover_lockfile().ok_or_else(|| anyhow!("未检测到运行中的英雄联盟客户端"))?;
        let snap = self.get_summoner_spell_snapshot().await;
        let s1 = spell1_id.unwrap_or(snap.recommended_spell1_id);
        let s2 = spell2_id.unwrap_or(snap.recommended_spell2_id);
        self.lcu.apply_summoner_spells(&creds, s1, s2).await?;
        Ok(self.get_summoner_spell_snapshot().await)
    }

    // -----------------------------------------------------------------------
    // Game window mode (borderless fix)
    // -----------------------------------------------------------------------

    /// League's stored window mode. Overlays can only be drawn over the game
    /// in windowed or borderless mode, not exclusive fullscreen.
    pub async fn get_game_window_mode(&self) -> LeagueWindowMode {
        let Some(creds) = discover_lockfile() else {
            return lcu_client::window_mode_status(false, None);
        };
        let mode = self
            .lcu
            .fetch_game_window_mode(&creds)
            .await
            .ok()
            .flatten();
        lcu_client::window_mode_status(true, mode)
    }

    /// Switch the game to borderless. Applies from the next game launch.
    pub async fn fix_game_borderless(&self) -> Result<LeagueWindowMode> {
        let creds = discover_lockfile().ok_or_else(|| anyhow!("未检测到运行中的英雄联盟客户端"))?;
        self.lcu
            .set_game_window_mode(&creds, lcu_client::WINDOW_MODE_BORDERLESS)
            .await?;
        Ok(self.get_game_window_mode().await)
    }

    pub async fn sync_item_set_to_client(
        &self,
        hero_name: Option<&str>,
    ) -> Result<ItemSetSyncResult> {
        let state = self.get_overlay_state();
        let target_hero = hero_name.unwrap_or(&state.hero_name);
        let ds = self.dataset();
        let champion_id = self
            .champion_id_by_name(target_hero)
            .ok_or_else(|| anyhow!("未找到英雄 {target_hero} 的 ID"))?;

        let build = ds
            .formula_build_for(target_hero)
            .or_else(|| ds.formula_build_for(&champion_id.to_string()))
            .cloned()
            .ok_or_else(|| anyhow!("暂无英雄 {target_hero} 的公式出装数据"))?;

        let counter = reco_engine::analyze_enemy_counter(&ds, target_hero, &state.enemy_team);

        let mut blocks = Vec::new();
        let mut total_items = 0usize;

        if !build.starter_items.is_empty() {
            let items: Vec<Value> = build
                .starter_items
                .iter()
                .map(|it| json!({ "id": it.id, "count": 1 }))
                .collect();
            total_items += items.len();
            blocks.push(json!({ "type": "出门装 · HaxAssistant", "items": items }));
        }
        if !build.core_items.is_empty() {
            let items: Vec<Value> = build
                .core_items
                .iter()
                .map(|it| json!({ "id": it.id, "count": 1 }))
                .collect();
            total_items += items.len();
            blocks.push(json!({ "type": format!("核心公式装 · {}", build.label), "items": items }));
        }
        let mut situational = Vec::new();
        if let Some(boots) = counter.boots {
            situational.push(json!({ "id": boots.item_id.to_string(), "count": 1 }));
        }
        if let Some(ah) = counter.anti_heal {
            situational.push(json!({ "id": ah.item_id.to_string(), "count": 1 }));
        }
        for def in counter.defensive_items.into_iter().take(2) {
            situational.push(json!({ "id": def.item_id.to_string(), "count": 1 }));
        }
        if !situational.is_empty() {
            total_items += situational.len();
            blocks.push(json!({ "type": "针对/防装推荐", "items": situational }));
        }

        let title = format!("HaxAssistant · {target_hero} 大乱斗出装");
        let Some(creds) = discover_lockfile() else {
            return Ok(ItemSetSyncResult {
                hero_name: target_hero.to_string(),
                champion_id,
                title,
                item_count: total_items,
                synced_to_client: false,
                message: "未检测到英雄联盟客户端，已生成出装方案但未写入客户端".to_string(),
            });
        };

        self.lcu
            .sync_item_set(&creds, champion_id, &title, blocks)
            .await?;
        Ok(ItemSetSyncResult {
            hero_name: target_hero.to_string(),
            champion_id,
            title,
            item_count: total_items,
            synced_to_client: true,
            message: format!("已同步【{target_hero}】装备方案到英雄联盟客户端（共 {total_items} 件装备）"),
        })
    }

    pub fn get_arurf_recommendation(&self, hero_name: Option<&str>) -> ArurfRecommendation {
        let state = self.get_overlay_state();
        let settings = self.get_settings();
        let target = hero_name.unwrap_or(&state.hero_name);
        reco_engine::build_arurf_recommendation(&self.dataset(), target, &settings.summoner_flash_slot)
    }

    pub async fn apply_arurf_rune_page(&self, hero_name: Option<&str>) -> Result<RunePagePlan> {
        let creds = discover_lockfile().ok_or_else(|| anyhow!("未检测到运行中的英雄联盟客户端"))?;
        let rec = self.get_arurf_recommendation(hero_name);
        self.lcu.apply_rune_page(&creds, &rec.rune_page).await?;
        Ok(rec.rune_page)
    }

    // -----------------------------------------------------------------------
    // P1: Player Markers, Encounters & Library
    // -----------------------------------------------------------------------

    pub fn list_player_markers(&self) -> Vec<PlayerMarker> {
        self.player_store.list_markers()
    }

    pub fn save_player_marker(&self, marker: PlayerMarker) -> Result<PlayerMarker> {
        self.player_store.save_marker(marker)
    }

    pub fn delete_player_marker(&self, puuid_or_name: &str) -> Result<bool> {
        self.player_store.delete_marker(puuid_or_name)
    }

    pub fn list_player_encounters(&self, limit: usize) -> Vec<PlayerEncounterRecord> {
        self.player_store.list_encounters(limit)
    }

    pub fn get_encounter_summary(&self, query: &str) -> PlayerEncounterSummary {
        self.player_store.encounter_summary(query)
    }

    pub fn delete_player_encounters(&self, puuid_or_name: &str) -> Result<usize> {
        self.player_store.delete_encounters(puuid_or_name)
    }

    pub fn prune_player_encounters(&self, max_age_days: u64) -> Result<usize> {
        self.player_store.prune_encounters(max_age_days)
    }

    pub fn export_player_library(&self) -> PlayerLibraryBundle {
        self.player_store.export_library()
    }

    pub fn import_player_library(
        &self,
        bundle: PlayerLibraryBundle,
        replace: bool,
    ) -> Result<(usize, usize)> {
        self.player_store.import_library(bundle, replace)
    }

    // -----------------------------------------------------------------------
    // P1: SGP / LCU Player Search, Profile & 10-Player Game Intel
    // -----------------------------------------------------------------------

    /// Personal match history of the logged-in summoner, real sources only.
    ///
    /// SGP (when enabled) is tried first, then the LCU current-summoner
    /// endpoint; both are scoped to the current summoner's PUUID. No client →
    /// `offline`; a running client that fails to answer → `error`. Rows are
    /// never synthesised.
    pub async fn fetch_personal_match_history(&self, count: usize) -> MatchHistoryResponse {
        let response = |source: &str,
                        summoner_name: Option<String>,
                        puuid: Option<String>,
                        matches: Vec<MatchHistoryEntry>,
                        error: Option<String>| MatchHistoryResponse {
            source: source.to_string(),
            summoner_name,
            puuid,
            matches,
            error,
        };

        let Some(creds) = discover_lockfile() else {
            if lcu_client::is_league_client_running() {
                return response(
                    "error",
                    None,
                    None,
                    Vec::new(),
                    Some(lcu_access_issue_message(lcu_client::client_access_issue()).to_string()),
                );
            }
            return response("offline", None, None, Vec::new(), None);
        };

        self.ensure_lcu_cherry_augments(&creds).await;

        let summoner = match self.lcu.fetch_current_summoner(&creds).await {
            Ok(v) => v,
            Err(e) => {
                // A lockfile without a reachable client usually means it just
                // closed; report it as offline with the reason.
                return response(
                    "offline",
                    None,
                    None,
                    Vec::new(),
                    Some(format!("无法连接英雄联盟客户端：{e}")),
                );
            }
        };
        let puuid = summoner
            .get("puuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let summoner_name = summoner_display_name(&summoner);

        if self.get_settings().sgp_enabled {
            if let Some(ref p) = puuid {
                if let Ok(raw) = self.lcu.fetch_sgp_match_history(&creds, p, count).await {
                    let list = self.parse_sgp_history(&raw, p);
                    if !list.is_empty() {
                        return response("sgp", summoner_name, puuid, list, None);
                    }
                }
            }
        }

        match self.lcu.fetch_match_history(&creds, count).await {
            Ok(raw) => {
                let mut matches = self.parse_lcu_history(&raw, puuid.as_deref());
                // LCU summary endpoints frequently return only the current summoner
                // and omit playerAugment fields on KIWI/ARAM-Mayhem games; enrich
                // recent matches via `/lol-match-history/v1/games/{gameId}` to obtain
                // all 10 participants, real team shares, remake flag, and augments.
                let mut enriched = 0usize;
                for entry in matches.iter_mut().take(15) {
                    if !entry.participants.is_empty() && !entry.augments.is_empty() {
                        continue;
                    }
                    if let Ok(detail) = self.lcu.fetch_match_details(&creds, &entry.game_id).await {
                        if enrich_match_from_lcu_detail(
                            entry,
                            &detail,
                            puuid.as_deref(),
                            |cid| {
                                self.champion_name_by_id(cid)
                                    .unwrap_or_else(|| format!("英雄 #{cid}"))
                            },
                            |aid| self.augment_name_by_id(aid),
                        ) {
                            enriched += 1;
                        }
                    }
                }
                if enriched > 0 {
                    self.fill_match_hex_scores(&mut matches);
                }
                response("lcu", summoner_name, puuid, matches, None)
            }
            Err(e) => response(
                "error",
                summoner_name,
                puuid,
                Vec::new(),
                Some(format!("读取 LCU 战绩失败：{e}")),
            ),
        }
    }

    fn parse_lcu_history(&self, raw: &Value, puuid: Option<&str>) -> Vec<MatchHistoryEntry> {
        let mut list = parse_match_history(
            raw,
            puuid,
            |cid| {
                self.champion_name_by_id(cid)
                    .unwrap_or_else(|| format!("英雄 #{cid}"))
            },
            |aid| self.augment_name_by_id(aid),
        );
        self.fill_match_hex_scores(&mut list);
        list
    }

    fn parse_sgp_history(&self, raw: &Value, puuid: &str) -> Vec<MatchHistoryEntry> {
        let mut list = parse_sgp_match_history(
            raw,
            puuid,
            |cid| {
                self.champion_name_by_id(cid)
                    .unwrap_or_else(|| format!("英雄 #{cid}"))
            },
            |aid| self.augment_name_by_id(aid),
        );
        self.fill_match_hex_scores(&mut list);
        list
    }

    /// Set each match's HexScore to the mean dataset rating of its augments
    /// (hero-specific row first, then the all-hero catalog). Augments missing
    /// from the dataset are ignored; with none rated the score stays `None`.
    fn fill_match_hex_scores(&self, matches: &mut [MatchHistoryEntry]) {
        let ds = self.dataset();
        for m in matches.iter_mut() {
            m.hex_score = augment_hex_score(&ds, &m.hero_name, &m.augments);
            for p in &mut m.participants {
                p.hex_score = augment_hex_score(&ds, &p.hero_name, &p.augments);
            }
        }
    }

    pub async fn search_player(&self, query: &str) -> Result<PlayerSearchResult> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("请输入召唤师名称（支持 名称#Tag）"));
        }

        if let Some(creds) = discover_lockfile() {
            if let Ok(raw) = self.lcu.lookup_summoner(&creds, trimmed).await {
                let puuid = raw
                    .get("puuid")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let summoner_id = raw.get("summonerId").and_then(|v| v.as_u64());
                let game_name = raw
                    .get("gameName")
                    .or_else(|| raw.get("displayName"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(trimmed);
                let tag_line = raw
                    .get("tagLine")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let full_name = if tag_line.is_empty() {
                    game_name.to_string()
                } else {
                    format!("{game_name}#{tag_line}")
                };
                let marker = self.player_store.find_marker(&puuid, &full_name);
                let encounter_count = self
                    .player_store
                    .encounter_summary(&full_name)
                    .total_encounters;
                return Ok(PlayerSearchResult {
                    puuid,
                    summoner_id,
                    summoner_name: full_name,
                    tag_line,
                    summoner_level: raw
                        .get("summonerLevel")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    profile_icon_id: raw
                        .get("profileIconId")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32,
                    source: "lcu".to_string(),
                    marker,
                    encounter_count,
                });
            }
        }

        // Offline / fallback search against local markers & encounters.
        let marker = self.player_store.find_marker(trimmed, trimmed);
        let summary = self.player_store.encounter_summary(trimmed);
        if let Some(m) = marker {
            return Ok(PlayerSearchResult {
                puuid: m.puuid.clone(),
                summoner_id: None,
                summoner_name: m.summoner_name.clone(),
                tag_line: String::new(),
                summoner_level: 0,
                profile_icon_id: 0,
                source: "local".to_string(),
                marker: Some(m),
                encounter_count: summary.total_encounters,
            });
        }
        if summary.total_encounters > 0 {
            let first = &summary.recent[0];
            return Ok(PlayerSearchResult {
                puuid: first.puuid.clone(),
                summoner_id: None,
                summoner_name: first.summoner_name.clone(),
                tag_line: String::new(),
                summoner_level: 0,
                profile_icon_id: 0,
                source: "local".to_string(),
                marker: None,
                encounter_count: summary.total_encounters,
            });
        }

        Err(anyhow!("未找到玩家「{trimmed}」（请确认英雄联盟客户端已运行，或名称/Tag 拼写正确）"))
    }

    async fn fetch_matches_for_puuid(
        &self,
        creds: &lcu_client::LockfileCredentials,
        puuid: &str,
        count: usize,
    ) -> (String, Vec<MatchHistoryEntry>) {
        let sgp_enabled = self.get_settings().sgp_enabled;
        if sgp_enabled {
            if let Ok(raw) = self.lcu.fetch_sgp_match_history(creds, puuid, count).await {
                let list = self.parse_sgp_history(&raw, puuid);
                if !list.is_empty() {
                    return ("sgp".to_string(), list);
                }
            }
        }
        if let Ok(raw) = self
            .lcu
            .fetch_match_history_by_puuid(creds, puuid, count)
            .await
        {
            let list = self.parse_lcu_history(&raw, Some(puuid));
            return ("lcu".to_string(), list);
        }
        ("offline".to_string(), Vec::new())
    }

    pub async fn get_player_profile(
        &self,
        query_or_puuid: &str,
        count: usize,
    ) -> Result<PlayerProfile> {
        let summoner = self.search_player(query_or_puuid).await?;
        let encounter_summary = self
            .player_store
            .encounter_summary(&summoner.summoner_name);

        let (source, recent_matches) = if !summoner.puuid.is_empty()
            && !summoner.puuid.starts_with("local-")
        {
            if let Some(creds) = discover_lockfile() {
                self.fetch_matches_for_puuid(&creds, &summoner.puuid, count)
                    .await
            } else {
                ("offline".to_string(), Vec::new())
            }
        } else {
            ("local".to_string(), Vec::new())
        };

        let effective: Vec<&MatchHistoryEntry> =
            recent_matches.iter().filter(|m| !m.is_remake).collect();
        let games = effective.len();
        let wins = effective.iter().filter(|m| m.result == "WIN").count();
        let win_rate = if games > 0 {
            wins as f64 / games as f64
        } else {
            0.0
        };
        let total_k: u32 = effective.iter().map(|m| m.kills).sum();
        let total_d: u32 = effective.iter().map(|m| m.deaths).sum();
        let total_a: u32 = effective.iter().map(|m| m.assists).sum();
        let avg_kda = if games > 0 {
            format!(
                "{:.1} / {:.1} / {:.1}",
                total_k as f64 / games as f64,
                total_d as f64 / games as f64,
                total_a as f64 / games as f64
            )
        } else {
            "-".to_string()
        };
        let avg_damage = if games > 0 {
            effective.iter().map(|m| m.damage).sum::<u64>() / games as u64
        } else {
            0
        };
        let avg_hex_score = mean_match_hex_score(&recent_matches).unwrap_or(0.0);

        let mut champ_counts: HashMap<String, usize> = HashMap::new();
        for m in &recent_matches {
            *champ_counts.entry(m.hero_name.clone()).or_insert(0) += 1;
        }
        let mut top_champs: Vec<(String, usize)> = champ_counts.into_iter().collect();
        top_champs.sort_by(|a, b| b.1.cmp(&a.1));
        let top_champions = top_champs.into_iter().take(4).map(|(n, _)| n).collect();

        Ok(PlayerProfile {
            summoner,
            source,
            games_analyzed: games,
            win_rate,
            avg_kda,
            avg_damage,
            avg_hex_score,
            top_champions,
            recent_matches,
            encounter_summary,
        })
    }

    pub fn get_intel_cache_status(&self) -> IntelCacheStatus {
        let count = self.intel_cache.read().map(|g| g.len()).unwrap_or(0);
        let last_refresh = self.last_intel_refresh_epoch.read().ok().and_then(|g| *g);
        IntelCacheStatus {
            cached_players: count,
            sgp_enabled: self.get_settings().sgp_enabled,
            last_refresh_epoch: last_refresh,
            ttl_secs: INTEL_CACHE_TTL_SECS,
        }
    }

    pub async fn get_game_players(&self, force_refresh: bool) -> Vec<GamePlayerIntel> {
        let state = self.get_overlay_state();
        let now = now_epoch_secs();
        let creds = discover_lockfile();

        // Collect roster: prefer live_players, else gameflow session roster.
        let mut roster: Vec<(String, String, String, String)> = Vec::new();
        if !state.live_players.is_empty() {
            for p in &state.live_players {
                roster.push((
                    String::new(),
                    p.summoner_name.clone(),
                    p.champion_name.clone(),
                    p.team.clone(),
                ));
            }
        } else if let Some(ref c) = creds {
            if let Ok(session) = self.lcu.fetch_gameflow_session(c).await {
                if let Some(gd) = session.get("gameData") {
                    for (team_key, team_label) in [("teamOne", "ORDER"), ("teamTwo", "CHAOS")] {
                        if let Some(arr) = gd.get(team_key).and_then(|v| v.as_array()) {
                            for p in arr {
                                let puuid = p
                                    .get("puuid")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let name = p
                                    .get("summonerName")
                                    .or_else(|| p.get("gameName"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let cid = p
                                    .get("championId")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32;
                                let hero = self
                                    .champion_name_by_id(cid)
                                    .unwrap_or_else(|| format!("英雄 #{cid}"));
                                if !name.is_empty() {
                                    roster.push((puuid, name, hero, team_label.to_string()));
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut results = Vec::new();
        let mut peer_history: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
        let mut lobby_party_puuids: Vec<String> = Vec::new();
        if let Some(ref c) = creds {
            if let Ok(lobby) = self.lcu.fetch_lobby(c).await {
                lobby_party_puuids = extract_lobby_party_puuids(&lobby);
            }
        }
        let current_game_id = self.active_game_id.lock().ok().and_then(|g| g.clone());

        for (mut puuid, summoner_name, champion_name, team) in roster {
            let cache_key = summoner_name.to_lowercase();
            if !force_refresh {
                if let Ok(guard) = self.intel_cache.read() {
                    if let Some(entry) = guard.get(&cache_key) {
                        if now.saturating_sub(entry.fetched_at_epoch) <= INTEL_CACHE_TTL_SECS {
                            let mut item = entry.intel.clone();
                            item.champion_name = champion_name;
                            item.team = team;
                            item.premade_group_id = None;
                            item.premade_label = None;
                            item.premade_source = None;
                            item.marker = self.player_store.find_marker(&item.puuid, &summoner_name);
                            item.encounter_count = self
                                .player_store
                                .encounter_summary(&summoner_name)
                                .total_encounters;
                            if !item.puuid.is_empty() {
                                peer_history.insert(
                                    item.puuid.clone(),
                                    entry.same_team_peers_by_game.clone(),
                                );
                            }
                            results.push(item);
                            continue;
                        }
                    }
                }
            }

            let mut source = "local".to_string();
            let mut matches = Vec::new();
            if let Some(ref c) = creds {
                if puuid.is_empty() {
                    if let Ok(sum) = self.lcu.lookup_summoner(c, &summoner_name).await {
                        puuid = sum
                            .get("puuid")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                }
                if !puuid.is_empty() {
                    let (src, list) = self.fetch_matches_for_puuid(c, &puuid, 10).await;
                    source = src;
                    matches = list;
                }
            }

            let same_team_peers_by_game = extract_same_team_peers_map(&matches, &puuid);
            if !puuid.is_empty() {
                peer_history.insert(puuid.clone(), same_team_peers_by_game.clone());
            }

            let marker = self.player_store.find_marker(&puuid, &summoner_name);
            let encounter_count = self
                .player_store
                .encounter_summary(&summoner_name)
                .total_encounters;
            let effective_matches: Vec<&MatchHistoryEntry> =
                matches.iter().filter(|m| !m.is_remake).collect();
            let recent_games = effective_matches.len();
            let recent_win_rate = if recent_games > 0 {
                let w = effective_matches.iter().filter(|m| m.result == "WIN").count();
                Some((w as f64 / recent_games as f64 * 1000.0).round() / 1000.0)
            } else {
                None
            };
            let avg_kda = if recent_games > 0 {
                let k: u32 = effective_matches.iter().map(|m| m.kills).sum();
                let d: u32 = effective_matches.iter().map(|m| m.deaths).sum();
                let a: u32 = effective_matches.iter().map(|m| m.assists).sum();
                Some(format!(
                    "{:.1}/{:.1}/{:.1}",
                    k as f64 / recent_games as f64,
                    d as f64 / recent_games as f64,
                    a as f64 / recent_games as f64
                ))
            } else {
                None
            };
            let avg_hex_score = mean_match_hex_score(&matches);

            let mut tags = Vec::new();
            if let Some(wr) = recent_win_rate {
                if wr >= 0.65 && recent_games >= 4 {
                    tags.push("连胜大腿".to_string());
                } else if wr <= 0.35 && recent_games >= 4 {
                    tags.push("近期连败".to_string());
                }
            }
            if let Some(ref m) = marker {
                tags.push(m.tag_label.clone());
            }
            if encounter_count > 0 {
                tags.push(format!("偶遇 {encounter_count} 局"));
            }

            let intel = GamePlayerIntel {
                puuid,
                summoner_name,
                champion_name,
                team,
                recent_games,
                recent_win_rate,
                avg_kda,
                avg_hex_score,
                tags,
                marker,
                encounter_count,
                source,
                premade_group_id: None,
                premade_label: None,
                premade_source: None,
            };

            if let Ok(mut guard) = self.intel_cache.write() {
                guard.insert(
                    cache_key,
                    CachedIntelEntry {
                        intel: intel.clone(),
                        same_team_peers_by_game,
                        fetched_at_epoch: now,
                    },
                );
            }
            results.push(intel);
        }

        annotate_real_premade_groups(
            &mut results,
            &peer_history,
            &lobby_party_puuids,
            current_game_id.as_deref(),
        );

        if force_refresh {
            if let Ok(mut ts) = self.last_intel_refresh_epoch.write() {
                *ts = Some(now);
            }
        }
        results
    }

    // -----------------------------------------------------------------------
    // LCU control, Ready Check Delay, Bench Grab & Cancel
    // -----------------------------------------------------------------------

    pub async fn probe_lcu(&self) -> LcuStatus {
        self.lcu.probe_status().await
    }

    pub async fn accept_ready_check(&self) -> Result<()> {
        let creds = discover_lockfile().ok_or_else(|| anyhow!("LeagueClient lockfile not found"))?;
        self.lcu.accept_ready_check(&creds).await
    }

    /// Manual bench click: the player's own choice, so preferred auto-grab and
    /// any armed grab target stand down for the rest of this champ select.
    pub async fn bench_swap(&self, champion_id: u32) -> Result<()> {
        self.note_manual_bench_choice();
        if let Ok(mut target) = self.pending_bench_grab.lock() {
            *target = None;
        }
        let creds = discover_lockfile().ok_or_else(|| anyhow!("LeagueClient lockfile not found"))?;
        self.lcu.bench_swap(&creds, champion_id).await
    }

    /// Record that the player chose a bench champion themselves. Preferred
    /// auto-grab stays off until champ select ends, so a background tick can
    /// never swap them off the champion they picked.
    fn note_manual_bench_choice(&self) {
        if let Ok(mut c) = self.bench_autograb_cancelled.lock() {
            *c = true;
        }
    }

    fn bench_autograb_paused(&self) -> bool {
        self.bench_autograb_cancelled
            .lock()
            .ok()
            .map(|g| *g)
            .unwrap_or(false)
    }

    /// Arm a one-shot bench grab for `champion_id` (swaps immediately if already on bench).
    /// An explicit grab wins over preferred auto-grab for this champ select.
    pub async fn grab_bench_champion(&self, champion_id: u32) -> BenchGrabStatus {
        let hero_name = self.champion_name_by_id(champion_id);
        self.note_manual_bench_choice();
        if let Some(creds) = discover_lockfile() {
            if self.lcu.bench_swap(&creds, champion_id).await.is_ok() {
                if let Ok(mut target) = self.pending_bench_grab.lock() {
                    *target = None;
                }
                return BenchGrabStatus {
                    active: false,
                    target_champion_id: Some(champion_id),
                    target_hero_name: hero_name.clone(),
                    status_text: format!(
                        "已直接抢下【{}】",
                        hero_name.as_deref().unwrap_or("目标英雄")
                    ),
                };
            }
        }
        if let Ok(mut target) = self.pending_bench_grab.lock() {
            *target = Some(champion_id);
        }
        BenchGrabStatus {
            active: true,
            target_champion_id: Some(champion_id),
            target_hero_name: hero_name.clone(),
            status_text: format!(
                "等待替补席出现【{}】，出现后将自动秒抢",
                hero_name.as_deref().unwrap_or("目标英雄")
            ),
        }
    }

    /// Cancel any armed bench grab and pause auto-grab for the current champ select session.
    pub fn cancel_bench_grab(&self) -> BenchGrabStatus {
        if let Ok(mut target) = self.pending_bench_grab.lock() {
            *target = None;
        }
        if let Ok(mut cancelled) = self.bench_autograb_cancelled.lock() {
            *cancelled = true;
        }
        BenchGrabStatus {
            active: false,
            target_champion_id: None,
            target_hero_name: None,
            status_text: "已取消本局自动抢英雄".to_string(),
        }
    }

    pub fn get_bench_grab_status(&self) -> BenchGrabStatus {
        let target = self.pending_bench_grab.lock().ok().and_then(|g| *g);
        let cancelled = self
            .bench_autograb_cancelled
            .lock()
            .ok()
            .map(|g| *g)
            .unwrap_or(false);
        if let Some(cid) = target {
            let name = self.champion_name_by_id(cid);
            BenchGrabStatus {
                active: true,
                target_champion_id: Some(cid),
                target_hero_name: name.clone(),
                status_text: format!("正在监听秒抢【{}】", name.as_deref().unwrap_or("目标英雄")),
            }
        } else if cancelled {
            BenchGrabStatus {
                active: false,
                target_champion_id: None,
                target_hero_name: None,
                status_text: "本局自动抢已暂停".to_string(),
            }
        } else {
            BenchGrabStatus {
                active: false,
                target_champion_id: None,
                target_hero_name: None,
                status_text: "未指定单独抢英雄目标".to_string(),
            }
        }
    }

    pub async fn poll_lcu_tick(&self) -> LcuPollOutcome {
        let status = self.lcu.probe_status().await;
        let settings = self.get_settings();
        let mut next_state = self.get_overlay_state();
        let prev_phase = next_state.lcu.phase.clone();

        next_state.lcu = status.clone();
        next_state.phase = status.phase.clone();
        next_state.live_game_ready = false;
        next_state.current_gold = 0.0;
        next_state.owned_item_ids.clear();
        next_state.champion_level = 0;
        next_state.skill_levels = [0; 4];
        next_state.next_skill_point = None;
        next_state.unspent_skill_points = 0;
        next_state.is_dead = false;
        next_state.live_players.clear();
        next_state.ally_team.clear();
        next_state.enemy_team.clear();
        next_state.bench_pool.clear();
        next_state.hero_name.clear();

        let mut auto_accepted = false;
        let mut auto_grabbed_champion_id = None;

        // Reset session-scoped flags when leaving their respective phases.
        if status.phase != "ReadyCheck" {
            if let Ok(mut seen) = self.ready_check_seen_at.lock() {
                *seen = None;
            }
        }
        if status.phase != "ChampSelect" {
            if let Ok(mut cancelled) = self.bench_autograb_cancelled.lock() {
                *cancelled = false;
            }
            if let Ok(mut last_spell) = self.last_auto_spell_champ_id.lock() {
                *last_spell = None;
            }
            // An armed grab target must not survive into a later game's lobby.
            if let Ok(mut target) = self.pending_bench_grab.lock() {
                *target = None;
            }
            if let Ok(mut is_aram) = self.champ_select_is_aram.lock() {
                *is_aram = None;
            }
        }

        if status.connected {
            if let Some(creds) = discover_lockfile() {
                self.ensure_lcu_cherry_augments(&creds).await;
                if status.phase == "ReadyCheck" && settings.ready_check_auto_accept {
                    let ready_to_accept = {
                        let mut seen = self.ready_check_seen_at.lock().unwrap();
                        let started = seen.get_or_insert_with(Instant::now);
                        started.elapsed().as_millis() as u64 >= settings.ready_check_accept_delay_ms
                    };
                    if ready_to_accept && self.lcu.accept_ready_check(&creds).await.is_ok() {
                        auto_accepted = true;
                        if let Ok(mut seen) = self.ready_check_seen_at.lock() {
                            *seen = None;
                        }
                    }
                } else if status.phase == "ChampSelect" {
                    // Entering champ select: make sure the coming game starts
                    // borderless so overlays stay visible over it.
                    if settings.auto_fix_borderless && prev_phase != "ChampSelect" {
                        if let Ok(Some(mode)) = self.lcu.fetch_game_window_mode(&creds).await {
                            if mode != lcu_client::WINDOW_MODE_BORDERLESS {
                                let _ = self
                                    .lcu
                                    .set_game_window_mode(&creds, lcu_client::WINDOW_MODE_BORDERLESS)
                                    .await;
                            }
                        }
                    }
                    // Determine the queue once per champ-select so mode-specific
                    // automation (ARAM spell set) doesn't fire in other queues.
                    let cached_is_aram = self
                        .champ_select_is_aram
                        .lock()
                        .ok()
                        .and_then(|guard| *guard);
                    let is_aram_queue = match cached_is_aram {
                        Some(v) => v,
                        None => {
                            let detected = self.detect_aram_queue(&creds).await;
                            if let Ok(mut g) = self.champ_select_is_aram.lock() {
                                *g = Some(detected);
                            }
                            detected
                        }
                    };
                    if let Ok(cs) = self.lcu.fetch_champ_select(&creds).await {
                        if let Some(my_id) = cs.my_champion_id {
                            if let Some(name) = self.champion_name_by_id(my_id) {
                                next_state.hero_name = name.clone();
                                // Optional auto-apply ARAM summoner spells on
                                // champion change — ARAM queues only, so the
                                // snowball Mark set never lands in ranked.
                                if settings.auto_apply_summoner_spells && is_aram_queue {
                                    let should_apply = {
                                        let mut guard = self.last_auto_spell_champ_id.lock().unwrap();
                                        if *guard != Some(my_id) {
                                            *guard = Some(my_id);
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if should_apply {
                                        let (s1, s2) = reco_engine::recommend_aram_spells(
                                            &self.dataset(),
                                            &name,
                                            &settings.summoner_flash_slot,
                                        );
                                        let _ = self.lcu.apply_summoner_spells(&creds, s1, s2).await;
                                    }
                                }
                            }
                        }
                        let allies: Vec<String> = cs
                            .ally_champion_ids
                            .iter()
                            .filter_map(|id| self.champion_name_by_id(*id))
                            .collect();
                        next_state.ally_team = allies;
                        let enemies: Vec<String> = cs
                            .enemy_champion_ids
                            .iter()
                            .filter_map(|id| self.champion_name_by_id(*id))
                            .collect();
                        next_state.enemy_team = enemies;
                        let bench: Vec<String> = cs
                            .bench_champion_ids
                            .iter()
                            .filter_map(|id| self.champion_name_by_id(*id))
                            .collect();
                        next_state.bench_pool = bench;

                        // Priority 1: explicit armed target from `grab_bench_champion`
                        let armed_target = self.pending_bench_grab.lock().ok().and_then(|g| *g);
                        if let Some(target_id) = armed_target {
                            if cs.bench_champion_ids.contains(&target_id)
                                && cs.my_champion_id != Some(target_id)
                                && self.lcu.bench_swap(&creds, target_id).await.is_ok()
                            {
                                auto_grabbed_champion_id = Some(target_id);
                                if let Ok(mut t) = self.pending_bench_grab.lock() {
                                    *t = None;
                                }
                            }
                        }

                        // Priority 2: preferred bench auto-grab list (unless
                        // cancelled or the player chose manually this session).
                        // Settings are re-read so a toggle-off made during this
                        // tick's LCU requests is honoured.
                        if auto_grabbed_champion_id.is_none()
                            && self.get_settings().bench_autograb_enabled
                            && !self.bench_autograb_paused()
                        {
                            if let Some(preferred_id) = autograb_target(
                                &cs.bench_champion_ids,
                                cs.my_champion_id,
                                &settings.bench_preferred_champion_ids,
                            ) {
                                // Last check right before the swap: a manual
                                // click or cancel may have landed meanwhile.
                                if !self.bench_autograb_paused()
                                    && self.lcu.bench_swap(&creds, preferred_id).await.is_ok()
                                {
                                    auto_grabbed_champion_id = Some(preferred_id);
                                }
                            }
                        }
                        // Auto-grab fires at most once per champ select, so a
                        // champion the user picks afterwards is never swapped back.
                        if auto_grabbed_champion_id.is_some() {
                            if let Ok(mut c) = self.bench_autograb_cancelled.lock() {
                                *c = true;
                            }
                        }
                    }
                }
            }
        }

        // During GameStart / InProgress / Reconnect, bind the exact Riot gameId once
        // from `/lol-gameflow/v1/session` so postgame MatchReceipt & offer logs match 100%.
        if status.connected
            && matches!(
                status.phase.as_str(),
                "GameStart" | "InProgress" | "Reconnect"
            )
        {
            let needs_gid = self
                .active_game_id
                .lock()
                .ok()
                .map(|g| g.is_none())
                .unwrap_or(false);
            if needs_gid {
                if let Some(creds) = discover_lockfile() {
                    if let Ok(session) = self.lcu.fetch_gameflow_session(&creds).await {
                        if let Some(gid) = extract_gameflow_game_id(&session) {
                            if let Ok(mut guard) = self.active_game_id.lock() {
                                *guard = Some(gid);
                            }
                        }
                    }
                }
            }
        }

        // During a match the local Live Client Data API works independently of
        // the launcher API, including when WeGame withholds its LCU credentials.
        let reports_in_game = matches!(status.phase.as_str(), "InProgress" | "Reconnect");
        if reports_in_game || (status.client_running && !status.connected) {
            if let Ok(live) = self.lcu.fetch_live_game_snapshot().await {
                if live.in_game {
                    let ds = self.dataset();
                    if let Some(ref champion) = live.active_champion {
                        next_state.hero_name = ds.canonical_hero_name(champion).to_string();
                        next_state.live_game_ready = true;
                        if !reports_in_game {
                            next_state.phase = "InProgress".into();
                        }
                    }
                    next_state.current_gold = live.current_gold;
                    next_state.owned_item_ids = live.owned_item_ids.clone();
                    next_state.champion_level = live.champion_level;
                    next_state.skill_levels = live.skill_levels;
                    let (next_sp, unspent_sp) = ds.next_skill_point_for(
                        &next_state.hero_name,
                        live.champion_level,
                        live.skill_levels,
                    );
                    next_state.next_skill_point = next_sp;
                    next_state.unspent_skill_points = unspent_sp;
                    next_state.is_dead = live.is_dead;
                    next_state.ally_team = live
                        .allies
                        .iter()
                        .map(|n| ds.canonical_hero_name(n).to_string())
                        .collect();
                    next_state.enemy_team = live
                        .enemies
                        .iter()
                        .map(|n| ds.canonical_hero_name(n).to_string())
                        .collect();
                    next_state.live_players = live.players.clone();
                    self.record_live_game_encounters(&live);
                }
            }
        }

        let (saved, changed) = {
            let mut current = self.overlay_state.write().unwrap();
            let match_phase = |phase: &str| matches!(phase, "InProgress" | "Reconnect");
            let same_match = match_phase(&current.phase)
                && match_phase(&next_state.phase)
                && (current.hero_name.is_empty()
                    || next_state.hero_name.is_empty()
                    || current.hero_name == next_state.hero_name);
            if same_match {
                next_state.stage = current.stage;
                next_state.confirmed_augments = current.confirmed_augments.clone();
                next_state.round_offers = current.round_offers.clone();
                next_state.game_id = self
                    .active_game_id
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .or_else(|| current.game_id.clone());
            } else {
                if !current.round_offers.is_empty() && !current.hero_name.is_empty() {
                    self.persist_active_round_offers(&current.hero_name, &current.round_offers);
                }
                if !next_state.live_game_ready
                    && !matches!(
                        next_state.phase.as_str(),
                        "GameStart" | "InProgress" | "Reconnect"
                    )
                {
                    if let Ok(mut gid) = self.active_game_id.lock() {
                        *gid = None;
                    }
                }
                next_state.game_id = self.active_game_id.lock().ok().and_then(|g| g.clone());
                if let Ok(mut started) = self.active_match_started_epoch.lock() {
                    *started = if next_state.live_game_ready {
                        Some(now_epoch_secs())
                    } else {
                        None
                    };
                }
                next_state.stage = 1;
                next_state.confirmed_augments.clear();
                next_state.round_offers.clear();
            }
            if same_match && current.live_game_ready && next_state.live_game_ready {
                next_state.candidate_augments = current.candidate_augments.clone();
                next_state.card_rects = current.card_rects.clone();
                next_state.ocr_status = current.ocr_status.clone();
                next_state.ocr_ms = current.ocr_ms;
            } else {
                next_state.candidate_augments.clear();
                next_state.card_rects.clear();
                next_state.ocr_status = None;
                next_state.ocr_ms = None;
            }
            let changed = *current != next_state || auto_accepted || auto_grabbed_champion_id.is_some();
            *current = next_state.clone();
            (next_state, changed)
        };
        LcuPollOutcome {
            status,
            overlay_state: saved,
            changed,
            auto_accepted,
            auto_grabbed_champion_id,
        }
    }

    /// True when the current lobby is an ARAM(-family) queue. Reads
    /// `/lol-gameflow/v1/session` `gameData.queue` (id, name or gameMode);
    /// conservative: returns false when the information is unavailable.
    async fn detect_aram_queue(&self, creds: &lcu_client::LockfileCredentials) -> bool {
        let Ok(session) = self.lcu.fetch_gameflow_session(creds).await else {
            return false;
        };
        let Some(queue) = session.get("gameData").and_then(|g| g.get("queue")) else {
            return false;
        };
        let name = queue
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let game_mode = queue
            .get("gameMode")
            .and_then(|v| v.as_str())
            .or_else(|| {
                session
                    .get("gameData")
                    .and_then(|g| g.get("gameMode"))
                    .and_then(|v| v.as_str())
            })
            .unwrap_or("")
            .to_ascii_lowercase();
        let queue_id = queue.get("id").and_then(|v| v.as_i64()).unwrap_or(-1);
        // 450 ARAM, 900 ARURF, 1900 ARURF snowdown, 2400 ARURF variant.
        matches!(queue_id, 450 | 900 | 1900 | 2400)
            || name.contains("aram")
            || name.contains("arurf")
            || game_mode.contains("aram")
            || game_mode.contains("urfsnow")
            || game_mode.contains("urf")
    }

    fn record_live_game_encounters(&self, live: &LiveGameSnapshot) {
        let players = &live.players;
        if players.is_empty() {
            return;
        }
        let mut sig_parts: Vec<String> = players
            .iter()
            .map(|p| format!("{}:{}", p.summoner_name, p.champion_name))
            .collect();
        sig_parts.sort();
        let game_sig = sig_parts.join("|");
        {
            let mut last = self.last_recorded_live_key.lock().unwrap();
            if last.as_deref() == Some(game_sig.as_str()) {
                return;
            }
            *last = Some(game_sig.clone());
        }

        // Identify ourselves from liveclientdata's activePlayer — the LCU
        // `current-summoner` name format (with/without #tag) differs from the
        // in-game name, so comparing against it can fail to skip ourselves.
        let my_name_lower = normalize_summoner_name(&live.active_summoner_name);
        // Fall back to the parsed team field rather than assuming ORDER; if we
        // can't determine our team at all, skip recording rather than invert
        // ally/enemy for everyone.
        let my_team = players
            .iter()
            .find(|p| !my_name_lower.is_empty() && normalize_summoner_name(&p.summoner_name) == my_name_lower)
            .map(|p| p.team.as_str())
            .or(if live.active_team.is_empty() {
                None
            } else {
                Some(live.active_team.as_str())
            });
        let Some(my_team) = my_team else {
            return;
        };

        let ts = now_epoch_secs();
        let records: Vec<PlayerEncounterRecord> = players
            .iter()
            .filter(|p| {
                !p.summoner_name.is_empty()
                    && (my_name_lower.is_empty()
                        || normalize_summoner_name(&p.summoner_name) != my_name_lower)
            })
            .map(|p| PlayerEncounterRecord {
                id: format!("live-{ts}-{}", normalize_summoner_name(&p.summoner_name)),
                puuid: String::new(),
                summoner_name: p.summoner_name.clone(),
                champion_name: p.champion_name.clone(),
                relation: if p.team == my_team { "ally" } else { "enemy" }.to_string(),
                result: "UNKNOWN".to_string(),
                kda: format!("{}/{}/{}", p.kills, p.deaths, p.assists),
                timestamp: ts,
                time_label: "本局遭遇".to_string(),
            })
            .collect();

        let _ = self.player_store.record_encounters(records);
    }

    // -----------------------------------------------------------------------
    // OCR Execution
    // -----------------------------------------------------------------------

    pub fn resolve_ocr_python(&self) -> PathBuf {
        resolve_ocr_python_from_root(&self.root)
    }

    pub fn ocr_runtime_summary(&self) -> String {
        let launcher = self
            .ocr_worker
            .lock()
            .map(|w| format!("{:?}", w.launcher()))
            .unwrap_or_else(|_| "unknown".to_string());
        format!("{launcher} | model_dir={}", self.model_dir.display())
    }

    fn resolve_image_path(&self, image_path: Option<&str>) -> Result<Option<PathBuf>> {
        let Some(path) = image_path.filter(|path| !path.trim().is_empty()) else {
            return Ok(None);
        };
        let path = Path::new(path);
        let path = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        if !path.is_file() {
            return Err(anyhow!("找不到指定的 OCR 图片：{}", path.display()));
        }
        Ok(Some(path))
    }

    pub fn run_ocr_preset(&self, preset_key: &str, image_path: Option<&str>) -> Result<Value> {
        self.scan_ocr(preset_key, image_path, false)
    }

    pub fn ocr_watch_tick(&self, preset_key: &str, image_path: Option<&str>) -> Result<Value> {
        self.scan_ocr(preset_key, image_path, true)
    }

    fn scan_ocr(&self, preset_key: &str, image_path: Option<&str>, watch: bool) -> Result<Value> {
        let settings = self.get_settings();
        let path = self.resolve_image_path(image_path)?;
        let image = path.as_ref().map(|path| path.to_string_lossy());
        let game = self.get_overlay_state();
        if image.is_none() && !game.live_game_ready {
            return Ok(json!({
                "status": "skipped",
                "reason": "league_match_not_ready",
                "ocr_matches": [],
            }));
        }
        let response = {
            let mut worker = self.ocr_worker.lock().map_err(|_| anyhow!("ocr worker lock poisoned"))?;
            let scan = if watch { PersistentOcrWorker::watch_tick } else { PersistentOcrWorker::run_pipeline };
            scan(
                &mut worker,
                preset_key,
                image.as_deref(),
                &settings.ocr_performance_mode,
                self.current_ocr_lang(),
                settings.allow_non_lol_foreground,
            )?
        };
        let stable = !watch || response.pointer("/watcher/stable").and_then(Value::as_bool) == Some(true);
        if image.is_none() && stable {
            self.apply_live_ocr_response(&response, &game.hero_name);
        }
        Ok(response)
    }

    pub fn clear_ocr_offer(&self) -> bool {
        let mut state = self.overlay_state.write().unwrap();
        if state.candidate_augments.is_empty() && state.card_rects.is_empty() {
            return false;
        }
        state.candidate_augments.clear();
        state.card_rects.clear();
        state.ocr_status = None;
        state.ocr_ms = None;
        true
    }

    pub fn set_ocr_status_message(&self, message: String) -> bool {
        let mut state = self.overlay_state.write().unwrap();
        if state.ocr_status.as_deref() == Some(message.as_str()) {
            return false;
        }
        state.ocr_status = Some(message);
        true
    }

    pub fn reset_ocr_watcher(&self) -> Result<Value> {
        let mut worker = self
            .ocr_worker
            .lock()
            .map_err(|_| anyhow!("ocr worker lock poisoned"))?;
        worker.reset_watcher()
    }

    fn apply_live_ocr_response(&self, resp: &Value, hero: &str) {
        if resp.get("status").and_then(|v| v.as_str()) != Some("ok") {
            return;
        }
        let matches: Vec<String> = resp
            .get("ocr_matches")
            .or_else(|| resp.get("result"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.get("match_name")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let ocr_ms = resp
            .get("timings")
            .and_then(|t| t.get("ocr_ms"))
            .and_then(|v| v.as_f64());

        let card_rects: Vec<ScreenRect> = resp
            .get("card_rects")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        Some(ScreenRect {
                            x: r.get("x")?.as_i64()? as i32,
                            y: r.get("y")?.as_i64()? as i32,
                            width: r.get("width")?.as_i64()? as i32,
                            height: r.get("height")?.as_i64()? as i32,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut offer_changed = false;
        let mut persist_rounds: Option<(String, Vec<AugmentOfferRound>)> = None;
        if let Ok(mut guard) = self.overlay_state.write() {
            if !guard.live_game_ready || guard.hero_name != hero {
                return;
            }
            if (3..=4).contains(&matches.len())
                && !matches.iter().any(|name| guard.confirmed_augments.contains(name))
            {
                if guard.candidate_augments != matches {
                    offer_changed = true;
                    let stage = guard.stage;
                    if let Some(existing) = guard
                        .round_offers
                        .iter_mut()
                        .find(|r| r.stage == stage && r.picked.is_none())
                    {
                        existing.candidates = matches.clone();
                    } else {
                        guard.round_offers.push(AugmentOfferRound {
                            stage,
                            candidates: matches.clone(),
                            picked: None,
                        });
                    }
                    persist_rounds = Some((guard.hero_name.clone(), guard.round_offers.clone()));
                }
                guard.candidate_augments = matches.clone();
                guard.card_rects = card_rects;
                guard.ocr_status = Some(format!("常驻 OCR 识别成功：{}", matches.join(" / ")));
            }
            guard.ocr_ms = ocr_ms;
        }
        if offer_changed {
            self.player_store.record_augment_offer(&matches);
        }
        if let Some((h, rounds)) = persist_rounds {
            self.persist_active_round_offers(&h, &rounds);
        }
    }
}

/// Roots that may hold `ocr-sidecar/` and `models/`: the app root, the folder
/// next to the executable (portable / installed layouts), and the source
/// checkout this binary was built from (dev runs).
fn search_roots(root: &Path) -> Vec<PathBuf> {
    let mut roots = vec![root.to_path_buf(), root.join("resources")];
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        roots.push(exe_dir.clone());
        roots.push(exe_dir.join("resources"));
        // macOS .app bundle: executable lives in Contents/MacOS, bundled resources in Contents/Resources.
        if let Some(parent) = exe_dir.parent() {
            roots.push(parent.join("Resources"));
        }
    }
    if let Some(workspace) = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
    {
        roots.push(workspace.to_path_buf());
    }
    roots
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Directory containing `worker.py`. Falls back to `<root>/ocr-sidecar` so the
/// "not found" error names the place the user is expected to put it.
pub fn resolve_ocr_sidecar_dir(root: &Path) -> PathBuf {
    if let Some(dir) = env_path("HEXBOX_OCR_SIDECAR_DIR") {
        if dir.join("worker.py").exists() {
            return dir;
        }
    }
    search_roots(root)
        .into_iter()
        .map(|r| r.join("ocr-sidecar"))
        .find(|dir| dir.join("worker.py").exists())
        .unwrap_or_else(|| root.join("ocr-sidecar"))
}

pub fn resolve_model_dir(root: &Path) -> PathBuf {
    if let Some(dir) = env_path("ARAM_ASSISTANT_OCR_MODEL_DIR") {
        if dir.is_dir() {
            return dir;
        }
    }
    let dirs: Vec<PathBuf> = search_roots(root)
        .into_iter()
        .map(|r| r.join("models"))
        .collect();
    // Prefer a folder that really has model weights over one with only dictionaries.
    dirs.iter()
        .find(|dir| has_onnx_model(dir))
        .or_else(|| dirs.iter().find(|dir| dir.is_dir()))
        .cloned()
        .unwrap_or_else(|| root.join("models"))
}

/// Compiled runner shipped with the installer, if present.
pub fn resolve_compiled_ocr_runner(root: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "hexbox-ocr.exe" } else { "hexbox-ocr" };
    if let Some(exe) = env_path("HEXBOX_OCR_RUNNER") {
        if exe.is_file() {
            return Some(exe);
        }
    }
    search_roots(root)
        .into_iter()
        .map(|r| r.join("ocr").join(exe_name))
        .find(|exe| exe.is_file())
}

/// The compiled runner wins when it exists; otherwise fall back to the Python
/// sources. `HEXBOX_OCR_USE_PYTHON=1` forces the Python path (handy in dev).
pub fn resolve_ocr_launcher(root: &Path) -> OcrLauncher {
    let force_python = env_path("HEXBOX_OCR_USE_PYTHON").is_some();
    if !force_python {
        if let Some(exe) = resolve_compiled_ocr_runner(root) {
            return OcrLauncher::Compiled(exe);
        }
    }
    OcrLauncher::Python {
        python: resolve_ocr_python_from_root(root),
        script: resolve_ocr_sidecar_dir(root).join("worker.py"),
    }
}

fn has_onnx_model(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().extension().is_some_and(|ext| ext == "onnx"))
        })
        .unwrap_or(false)
}

fn resolve_ocr_python_from_root(root: &Path) -> PathBuf {
    if let Some(python) = env_path("ARAM_ASSISTANT_OCR_PYTHON") {
        return python;
    }
    for base in search_roots(root) {
        let candidates = [
            base.join("ocr-sidecar/.venv/Scripts/python.exe"),
            base.join("ocr-sidecar/.venv/bin/python"),
            base.join(".venv/Scripts/python.exe"),
            base.join(".venv/bin/python"),
            base.join("runtime/python.exe"),
        ];
        for cand in candidates {
            if cand.exists() {
                return cand;
            }
        }
    }
    // `python3` on Windows is usually the Microsoft Store stub, not a real interpreter.
    PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
}

fn is_dir_writable(dir: &Path) -> bool {
    if cfg!(target_os = "macos") && dir.to_string_lossy().contains(".app/Contents/") {
        return false;
    }
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".haxassistant-write-probe-{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn seed_writable_models(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    if !source.is_dir() || source == destination {
        return Ok(());
    }
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_file() && !target.is_file() {
            let tmp = target.with_extension(format!("{}.seed.tmp", std::process::id()));
            fs::copy(entry.path(), &tmp)?;
            fs::rename(tmp, target)?;
        }
    }
    Ok(())
}

/// Use per-user storage for datasets installed under a read-only resource root.
pub fn prepare_writable_data_root(bundled_root: &Path, local_data_dir: Option<&Path>) -> PathBuf {
    let bundled_data = data_runtime::resolve_data_dir(bundled_root);
    if is_dir_writable(&bundled_data) {
        return bundled_root.to_path_buf();
    }
    let Some(writable_root) = local_data_dir else {
        return bundled_root.to_path_buf();
    };
    let dest_data = writable_root.join("data");
    match data_updater::seed_bundled_data(&bundled_data, &dest_data) {
        Ok(()) => writable_root.to_path_buf(),
        Err(err) => {
            eprintln!("[data-updater] 初始化本地数据失败: {err:#}");
            bundled_root.to_path_buf()
        }
    }
}

/// The preferred bench champion to auto-grab, if any. Never trades away a
/// champion that is already on the preferred list, so it cannot bounce the
/// player between preferred champions.
fn autograb_target(bench: &[u32], mine: Option<u32>, preferred: &[u32]) -> Option<u32> {
    if mine.is_some_and(|id| preferred.contains(&id)) {
        return None;
    }
    preferred.iter().copied().find(|id| bench.contains(id))
}

fn load_settings_file(data_dir: &Path) -> AppSettings {
    let path = data_dir.join("user_settings.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&raw) {
            // Persist the one-time migration so a later explicit opt-in is
            // not reset again on the next start.
            if parsed.migrate_legacy() {
                let _ = save_settings_file(data_dir, &parsed);
            }
            return parsed;
        }
    }
    AppSettings::default()
}

fn save_settings_file(data_dir: &Path, settings: &AppSettings) -> Result<()> {
    let _ = fs::create_dir_all(data_dir);
    let path = data_dir.join("user_settings.json");
    let serialized = serde_json::to_string_pretty(settings)?;
    fs::write(path, serialized)?;
    Ok(())
}

/// Extract `game_id -> same-team participant PUUIDs` from a player's fetched recent matches.
fn extract_same_team_peers_map(
    matches: &[MatchHistoryEntry],
    self_puuid: &str,
) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for m in matches {
        if m.game_id.is_empty() || m.participants.len() < 2 {
            continue;
        }
        let my_team_id = if m.team_id > 0 {
            m.team_id
        } else {
            m.participants
                .iter()
                .find(|p| p.is_me || (!self_puuid.is_empty() && p.puuid == self_puuid))
                .map(|p| p.team_id)
                .unwrap_or(0)
        };
        if my_team_id == 0 {
            continue;
        }
        let peers: Vec<String> = m
            .participants
            .iter()
            .filter(|p| p.team_id == my_team_id && !p.puuid.is_empty())
            .map(|p| p.puuid.clone())
            .collect();
        if peers.len() >= 2 {
            out.insert(m.game_id.clone(), peers);
        }
    }
    out
}

/// Annotate real premade groups on `results` from strictly verifiable evidence:
/// 1. Direct LCU `/lol-lobby/v2/lobby` party members (`source = "lobby"`).
/// 2. Historical same-team co-occurrence across >= 2 distinct matches (`source = "co_occurrence"`).
/// Single-game coincidences or players without PUUIDs are never guessed as premades.
fn annotate_real_premade_groups(
    results: &mut [GamePlayerIntel],
    peer_history: &HashMap<String, HashMap<String, Vec<String>>>,
    lobby_party_puuids: &[String],
    current_game_id: Option<&str>,
) {
    let n = results.len();
    if n < 2 {
        return;
    }
    let lobby_set: HashSet<&str> = lobby_party_puuids.iter().map(|s| s.as_str()).collect();
    let mut adj: Vec<Vec<(usize, bool, usize)>> = vec![Vec::new(); n];

    for i in 0..n {
        if results[i].puuid.is_empty() || results[i].team.is_empty() {
            continue;
        }
        for j in (i + 1)..n {
            if results[j].puuid.is_empty() || results[i].team != results[j].team {
                continue;
            }
            let pi = results[i].puuid.as_str();
            let pj = results[j].puuid.as_str();
            let in_lobby = lobby_set.len() >= 2 && lobby_set.contains(pi) && lobby_set.contains(pj);

            // Collect distinct historical game IDs where both pi and pj were on the same team.
            let mut shared_games: HashSet<&str> = HashSet::new();
            for owner in [pi, pj] {
                if let Some(games) = peer_history.get(owner) {
                    for (gid, peers) in games {
                        if current_game_id == Some(gid.as_str()) {
                            continue;
                        }
                        if peers.iter().any(|p| p == pi) && peers.iter().any(|p| p == pj) {
                            shared_games.insert(gid.as_str());
                        }
                    }
                }
            }
            let co_count = shared_games.len();
            if in_lobby || co_count >= 2 {
                adj[i].push((j, in_lobby, co_count));
                adj[j].push((i, in_lobby, co_count));
            }
        }
    }

    let mut visited = vec![false; n];
    let mut next_group_id = 1u32;
    for start in 0..n {
        if visited[start] || adj[start].is_empty() {
            continue;
        }
        let mut comp = Vec::new();
        let mut stack = vec![start];
        visited[start] = true;
        let mut any_lobby = false;
        let mut all_lobby = true;
        let mut max_co = 0usize;

        while let Some(u) = stack.pop() {
            comp.push(u);
            if !lobby_set.contains(results[u].puuid.as_str()) {
                all_lobby = false;
            }
            for &(v, is_lobby, co) in &adj[u] {
                if is_lobby {
                    any_lobby = true;
                }
                if co > max_co {
                    max_co = co;
                }
                if !visited[v] {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }

        if comp.len() < 2 {
            continue;
        }
        let gid = next_group_id;
        next_group_id += 1;
        let (source, label) = if any_lobby && all_lobby {
            ("lobby".to_string(), format!("确认{}排", comp.len()))
        } else {
            (
                "co_occurrence".to_string(),
                format!("{}排 · 同队{}场", comp.len(), max_co.max(2)),
            )
        };
        for idx in comp {
            results[idx].premade_group_id = Some(gid);
            results[idx].premade_label = Some(label.clone());
            results[idx].premade_source = Some(source.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn initializes_core_from_workspace() {
        let root = workspace_root();
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        let summary = core.runtime_summary();
        if root.join("data/champions.json").exists() {
            assert!(summary.hero_count >= 170);
            assert!(summary.augment_count >= 200);
            assert_eq!(summary.mechanic_link_count, 33);
            assert_eq!(summary.mechanic_conflict_count, 4);
        }
    }

    #[test]
    fn live_ocr_requires_a_real_match_and_starts_without_sample_data() {
        let core = HexBoxCore::initialize(&workspace_root()).unwrap();
        let state = core.get_overlay_state();
        assert!(state.hero_name.is_empty());
        assert!(state.candidate_augments.is_empty());
        assert!(state.ally_team.is_empty());
        let scan = core.run_ocr_preset("1920x1080@100", None).unwrap();
        assert_eq!(scan["status"], "skipped");
        assert_eq!(scan["reason"], "league_match_not_ready");
        assert!(core.confirm_ocr_augment("亮出你的剑").is_err());
    }

    #[test]
    fn persistent_ocr_worker_recognizes_sample_image() {
        let root = workspace_root();
        let sample = root.join("ocr-sidecar/sample_augment_1080p.png");
        let venv_py = root.join("ocr-sidecar/.venv/bin/python");
        // Skip unless a runnable OCR engine *and* its inputs exist; CI builds
        // the runner but `models/*.onnx` and `data/` are gitignored.
        let model_dir = resolve_model_dir(&root);
        let has_models = model_dir.join("ch_PP-OCRv4_rec_int8.onnx").exists()
            && model_dir.join("ppocr_keys_v1.txt").exists();
        let has_dict = root.join("data/augments_full.json").exists()
            || root.join("data/augments.json").exists();
        let can_run = venv_py.exists() || resolve_compiled_ocr_runner(&root).is_some();
        if !sample.exists() || !can_run || !has_models || !has_dict {
            return;
        }
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        let res = core
            .run_ocr_preset("1920x1080@100", Some(sample.to_str().unwrap()))
            .expect("run persistent ocr worker");
        assert_eq!(
            res.get("status").and_then(|v| v.as_str()),
            Some("ok"),
            "OCR sample failed: {}",
            res.get("error").and_then(|v| v.as_str()).unwrap_or("no error returned")
        );
        let matches = res["ocr_matches"].as_array().unwrap();
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0]["match_name"], "亮出你的剑");
        assert!(core.get_overlay_state().candidate_augments.is_empty());
    }

    #[test]
    fn sidecar_is_found_when_app_root_has_no_ocr_sidecar_folder() {
        // An installed app whose root holds only data/ must still find worker.py.
        let empty_root = std::env::temp_dir().join("hexbox-root-without-sidecar");
        let _ = fs::create_dir_all(&empty_root);
        let dir = resolve_ocr_sidecar_dir(&empty_root);
        assert!(dir.join("worker.py").exists(), "resolved {}", dir.display());
    }

    #[test]
    fn autograb_never_trades_away_a_preferred_champion() {
        let preferred = [157, 4, 114, 51, 22];
        // Holding Ashe (22): Yasuo (157) on the bench must not be grabbed.
        assert_eq!(autograb_target(&[157, 99], Some(22), &preferred), None);
        // Holding a non-preferred champion: take the highest-priority one.
        assert_eq!(autograb_target(&[22, 157], Some(99), &preferred), Some(157));
        // Nothing preferred on the bench.
        assert_eq!(autograb_target(&[1, 2], Some(99), &preferred), None);
        assert_eq!(autograb_target(&[22], None, &preferred), Some(22));
    }

    #[test]
    fn champion_select_writes_are_off_by_default() {
        let s = AppSettings::default();
        assert!(!s.bench_autograb_enabled);
        assert!(!s.auto_apply_summoner_spells);
    }

    fn legacy_settings_json(autograb: bool) -> String {
        // A settings file saved before versioning: no settings_schema_version.
        let mut v = serde_json::to_value(AppSettings::default()).unwrap();
        let obj = v.as_object_mut().unwrap();
        obj.remove("settings_schema_version");
        obj.insert("bench_autograb_enabled".into(), json!(autograb));
        obj.insert("ready_check_auto_accept".into(), json!(false));
        obj.insert("overlay_zoom".into(), json!(125));
        obj.insert("bench_preferred_champion_ids".into(), json!([22, 4]));
        serde_json::to_string(&v).unwrap()
    }

    #[test]
    fn legacy_autograb_true_is_migrated_off_once_and_opt_in_survives_restart() {
        let dir = std::env::temp_dir().join(format!(
            "hexbox-settings-migration-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("user_settings.json"), legacy_settings_json(true)).unwrap();

        // Upgrade: the old default `true` is switched off, nothing else changes.
        let migrated = load_settings_file(&dir);
        assert!(!migrated.bench_autograb_enabled);
        assert_eq!(migrated.settings_schema_version, shared_types::SETTINGS_SCHEMA_VERSION);
        assert!(!migrated.ready_check_auto_accept);
        assert_eq!(migrated.overlay_zoom, 125);
        assert_eq!(migrated.bench_preferred_champion_ids, vec![22, 4]);

        // The migration is persisted on disk.
        let on_disk: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("user_settings.json")).unwrap())
                .unwrap();
        assert_eq!(on_disk["bench_autograb_enabled"], json!(false));
        assert_eq!(
            on_disk["settings_schema_version"],
            json!(shared_types::SETTINGS_SCHEMA_VERSION)
        );

        // A new explicit opt-in is kept across a restart.
        let mut opted_in = migrated.clone();
        opted_in.bench_autograb_enabled = true;
        save_settings_file(&dir, &opted_in).unwrap();
        assert!(load_settings_file(&dir).bench_autograb_enabled);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_unversioned_write_cannot_re_enable_autograb() {
        // A frontend holding pre-migration settings sends the whole object back.
        let mut stale: AppSettings = serde_json::from_str(&legacy_settings_json(true)).unwrap();
        assert_eq!(stale.settings_schema_version, 0);
        assert!(stale.migrate_legacy());
        assert!(!stale.bench_autograb_enabled);
        assert_eq!(stale.overlay_zoom, 125);

        // A current-version opt-in is an explicit choice and is untouched.
        let mut current = AppSettings::default();
        current.bench_autograb_enabled = true;
        assert!(!current.migrate_legacy());
        assert!(current.bench_autograb_enabled);
    }

    #[tokio::test]
    async fn manual_bench_choice_suppresses_autograb_for_this_champ_select() {
        let root = workspace_root();
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        assert!(!core.bench_autograb_paused());

        // A manual bench click pauses auto-grab, even if the LCU call fails.
        let _ = core.bench_swap(22).await;
        assert!(core.bench_autograb_paused());

        // An explicit grab no longer clears the pause, so a later background
        // tick cannot override the player's choice.
        core.cancel_bench_grab();
        *core.bench_autograb_cancelled.lock().unwrap() = false;
        let _ = core.grab_bench_champion(22).await;
        assert!(core.bench_autograb_paused());

        // Cancel also pauses and clears any armed target.
        *core.bench_autograb_cancelled.lock().unwrap() = false;
        core.cancel_bench_grab();
        assert!(core.bench_autograb_paused());
        assert!(core.pending_bench_grab.lock().unwrap().is_none());
    }

    #[test]
    fn manual_override_and_bench_cancel_work() {
        let root = workspace_root();
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        let updated = core
            .set_manual_augment_override(2, "尤里卡".to_string())
            .expect("override slot 2");
        assert_eq!(updated.candidate_augments[1], "尤里卡");

        let selected = core.set_manual_augment_selection(vec!["易损".into(), "尤里卡".into()]);
        assert_eq!(selected.confirmed_augments.len(), 2);
        assert_eq!(selected.stage, 3);

        let cancelled = core.cancel_bench_grab();
        assert!(!cancelled.active);
        assert!(core.get_bench_grab_status().status_text.contains("暂停"));
    }

    #[test]
    fn set_overlay_state_if_changed_ignores_identical_echo() {
        let root = workspace_root();
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        let mut payload = core.get_overlay_state();
        payload.ocr_status = Some("常驻 OCR 识别成功：亮出你的剑 / 风语者的祝福 / 男爵之手".into());
        payload.ocr_ms = Some(72.3);

        let (saved, changed) = core.set_overlay_state_if_changed(payload.clone());
        assert!(changed);
        assert_eq!(saved.ocr_status, payload.ocr_status);

        let (_, changed_again) = core.set_overlay_state_if_changed(payload);
        assert!(!changed_again);
    }

    #[test]
    fn is_safe_to_swap_data_defers_during_champ_select_and_match() {
        let root = workspace_root();
        let core = HexBoxCore::initialize(&root).expect("initialize HexBoxCore");
        assert!(core.is_safe_to_swap_data());

        let mut st = core.get_overlay_state();
        st.lcu.connected = true;
        st.lcu.phase = "ChampSelect".to_string();
        core.set_overlay_state(st.clone());
        assert!(!core.is_safe_to_swap_data());

        st.lcu.phase = "InProgress".to_string();
        core.set_overlay_state(st.clone());
        assert!(!core.is_safe_to_swap_data());

        st.lcu.phase = "Lobby".to_string();
        core.set_overlay_state(st);
        assert!(core.is_safe_to_swap_data());
    }

    #[test]
    fn premade_detection_uses_lobby_and_verified_co_occurrence_only() {
        let mk = |puuid: &str, name: &str, team: &str| GamePlayerIntel {
            puuid: puuid.to_string(),
            summoner_name: name.to_string(),
            champion_name: "Hero".to_string(),
            team: team.to_string(),
            ..Default::default()
        };
        let mut players = vec![
            mk("p1", "Me", "ORDER"),
            mk("p2", "Friend", "ORDER"),
            mk("p3", "RandomAlly", "ORDER"),
            mk("e1", "EnemyDuoA", "CHAOS"),
            mk("e2", "EnemyDuoB", "CHAOS"),
            mk("e3", "EnemySolo", "CHAOS"),
        ];

        let mut history: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
        // e1 & e2 shared 3 prior matches on the same team -> real co-occurrence premade
        history.insert(
            "e1".to_string(),
            HashMap::from([
                ("g100".to_string(), vec!["e1".into(), "e2".into()]),
                ("g101".to_string(), vec!["e1".into(), "e2".into()]),
                ("g102".to_string(), vec!["e1".into(), "e2".into()]),
                // Only 1 game with e3 -> must NOT be grouped
                ("g103".to_string(), vec!["e1".into(), "e3".into()]),
            ]),
        );

        let lobby = vec!["p1".to_string(), "p2".to_string()];
        annotate_real_premade_groups(&mut players, &history, &lobby, Some("g999"));

        assert_eq!(players[0].premade_source.as_deref(), Some("lobby"));
        assert_eq!(players[0].premade_label.as_deref(), Some("确认2排"));
        assert_eq!(players[0].premade_group_id, players[1].premade_group_id);
        assert!(players[2].premade_group_id.is_none());

        assert_eq!(players[3].premade_source.as_deref(), Some("co_occurrence"));
        assert_eq!(players[3].premade_label.as_deref(), Some("2排 · 同队3场"));
        assert_eq!(players[3].premade_group_id, players[4].premade_group_id);
        assert!(players[5].premade_group_id.is_none());
    }
}
