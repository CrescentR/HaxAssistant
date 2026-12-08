import type {
  AppSettings,
  AugmentCatalogEntry,
  AugmentMechanicPairs,
  AugmentRecommendationCard,
  ChampionSummary,
  EnemyCounterAnalysis,
  EnemyCounterItemSuggestion,
  FormulaItemBuild,
  FormulaItemRef,
  HeroAugmentStatRow,
  HeroItemBuildPack,
  PlayerMarker,
} from "../types/hexbox";
import {
  getTierMeta,
  hexScoreFromDelta,
  INSUFFICIENT_TIER,
  MIN_GAMES,
  smoothedDelta,
  SMOOTHING_GAMES,
} from "../utils/hexScore";
import { isTauriRuntime, tauriReadDataFile } from "./tauriBridge";

export interface LoadedHexBoxDatabase {
  patch: string;
  reportDate: string;
  /** License-required credit for the statistics source (AramHex, CC BY-NC 4.0). */
  dataAttribution: string;
  champions: ChampionSummary[];
  augments: AugmentCatalogEntry[];
  heroAugmentStats: Record<string, HeroAugmentStatRow[]>;
  heroItemBuilds: Record<string, HeroItemBuildPack>;
  heroAugmentTrios: Record<string, any[]>;
  heroSynergiesCounters: Record<string, any>;
  formulaItemsByHero: Record<string, FormulaItemBuild>;
  skillOrdersByHeroId: Record<string, { order: string; seq: string; games: number; pick_rate: number; win_rate: number }>;
  mechanicPairs: AugmentMechanicPairs;
  stageShifts: Record<string, Record<number, number>>;
  postmatchByHeroId: Record<string, any>;
  augmentRarity: any;
  itemNames: Record<string, string>;
  itemPrices: Record<string, { total: number; base: number; from?: number[] }>;
  presets: Array<{ key: string; width: number; height: number; scale: number }>;
}

let cachedDbPromise: Promise<LoadedHexBoxDatabase> | null = null;

/** Synced copy in the app's writable data directory (desktop only). */
async function readSyncedJson<T>(fileName: string): Promise<T | undefined> {
  if (!isTauriRuntime()) return undefined;
  try {
    const text = await tauriReadDataFile(fileName);
    return text ? (JSON.parse(text) as T) : undefined;
  } catch {
    return undefined;
  }
}

/** Static copy bundled with the frontend (offline fallback, browser preview). */
async function fetchBundledJson<T>(fileName: string): Promise<T | undefined> {
  try {
    const res = await fetch(`/data/${fileName}`);
    if (!res.ok) return undefined;
    return (await res.json()) as T;
  } catch {
    return undefined;
  }
}

/**
 * `augments.json` only carries name/rarity/tier. Fill the remaining catalog
 * fields with neutral values so views built for `augments_full.json` keep working.
 */
function normalizeAugment(raw: Partial<AugmentCatalogEntry>, index: number): AugmentCatalogEntry {
  const hexScore = raw.hex_score ?? 56;
  const tierMeta = getTierMeta(hexScore);
  const name = raw.augment_name ?? "";
  return {
    ...raw,
    id: raw.id ?? raw.normalized_name ?? (name || `augment-${index}`),
    augment_id: raw.augment_id ?? 0,
    augment_name: name,
    normalized_name: raw.normalized_name ?? name,
    english_name: raw.english_name ?? "",
    description: raw.description ?? "",
    rarity: raw.rarity ?? "",
    tier: raw.tier ?? 0,
    games: raw.games ?? 0,
    win_rate: raw.win_rate ?? 0.5,
    pick_rate: raw.pick_rate ?? 0,
    hex_score: hexScore,
    hex_tier: raw.hex_tier ?? tierMeta.tier,
    hex_label: raw.hex_label ?? tierMeta.label,
    hex_tier_color: raw.hex_tier_color ?? tierMeta.color,
  };
}

/**
 * Same order as the Rust loader: `augments_full.json`, then `augments.json`,
 * trying the synced data directory before the bundled copy.
 */
async function loadAugments(hasSyncedManifest: boolean): Promise<AugmentCatalogEntry[]> {
  const readers = hasSyncedManifest ? [readSyncedJson] : [readSyncedJson, fetchBundledJson];
  for (const read of readers) {
    for (const fileName of ["augments_full.json", "augments.json"]) {
      const rows = await read<Partial<AugmentCatalogEntry>[]>(fileName);
      if (Array.isArray(rows) && rows.length > 0) return rows.map(normalizeAugment);
    }
  }
  return [];
}

/**
 * Returns the newest database. A forced reload starts a new generation; loads
 * it supersedes resolve to that newer generation, so callers can apply
 * whatever they get without an older read overwriting a newer one.
 */
export function loadDatabase(forceReload = false): Promise<LoadedHexBoxDatabase> {
  if (cachedDbPromise && !forceReload) return cachedDbPromise;

  const current: Promise<LoadedHexBoxDatabase> = readDatabase().then(
    (db) => (cachedDbPromise === current ? db : loadDatabase()),
    (err) => {
      if (cachedDbPromise !== current) return loadDatabase();
      cachedDbPromise = null; // let the next call retry
      throw err;
    }
  );
  cachedDbPromise = current;
  return current;
}

async function readDatabase(): Promise<LoadedHexBoxDatabase> {
  type Manifest = { version?: string; report_date?: string };
  const syncedManifest = await readSyncedJson<Manifest>("manifest.json");
  const hasSyncedManifest = syncedManifest != null;
  // A desktop snapshot can intentionally retire optional files. Keep those
  // absent so older bundled stats cannot reappear after a successful update.
  async function fetchJsonSafe<T>(fileName: string, fallback: T): Promise<T> {
    const data = await readSyncedJson<T>(fileName);
    if (data != null || hasSyncedManifest) return data ?? fallback;
    return (await fetchBundledJson<T>(fileName)) ?? fallback;
  }

  const [
    manifest,
    runtimeMeta,
    champions,
    augments,
    heroAugmentStats,
    heroItemBuilds,
    heroAugmentTrios,
    heroSynergiesCounters,
    formulaItemsDoc,
    skillOrdersDoc,
    mechanicPairs,
    stageValueDoc,
    postmatchByHeroId,
    augmentRarity,
    itemNames,
    itemPricesDoc,
    presets,
  ] = await Promise.all([
    syncedManifest ?? fetchBundledJson<Manifest>("manifest.json"),
    fetchJsonSafe<any>("runtime_meta.json", { version: "16.23", report_date: "2026-11-22" }),
    fetchJsonSafe<ChampionSummary[]>("champions.json", []),
    loadAugments(hasSyncedManifest),
    fetchJsonSafe<Record<string, HeroAugmentStatRow[]>>("hero_augment_stats.json", {}),
    fetchJsonSafe<Record<string, HeroItemBuildPack>>("hero_item_builds.json", {}),
    fetchJsonSafe<Record<string, any[]>>("hero_augment_trios.json", {}),
    fetchJsonSafe<Record<string, any>>("hero_synergies_counters.json", {}),
    fetchJsonSafe<any>("hero_formula_items.json", { items: [] }),
    fetchJsonSafe<any>("hero_skill_orders.json", { champions: {} }),
    fetchJsonSafe<AugmentMechanicPairs>("augment_mechanic_pairs_v1.json", {
      schemaVersion: "1",
      reviewedPatch: "16.23",
      note: "",
      links: [],
      conflicts: [],
    }),
    fetchJsonSafe<any>("augment_stage_value_v1.json", { rows: [] }),
    fetchJsonSafe<Record<string, any>>("postmatch.json", {}),
    fetchJsonSafe<any>("augment_rarity.json", { stages: [] }),
    fetchJsonSafe<Record<string, string>>("item_names.json", {}),
    fetchJsonSafe<any>("item_prices_v1.json", { items: {} }),
    fetchJsonSafe<any[]>("augment_presets.json", []),
  ]);

  if (!Array.isArray(champions) || champions.length === 0) {
    throw new Error("英雄数据为空或无法读取");
  }

  const formulaItemsByHero: Record<string, FormulaItemBuild> = {};
  for (const item of formulaItemsDoc?.items || []) {
    formulaItemsByHero[item.heroName] = item;
    formulaItemsByHero[String(item.heroId)] = item;
  }

  const stageShifts: Record<string, Record<number, number>> = {};
  for (const row of stageValueDoc?.rows || []) {
    if (!row?.name || !row?.stage) continue;
    stageShifts[row.name] = stageShifts[row.name] || {};
    stageShifts[row.name][Number(row.stage)] = Number(row.shift || 0);
  }

  return {
    patch: manifest?.version || runtimeMeta?.version || "16.23",
    reportDate: manifest?.report_date || runtimeMeta?.report_date || "2026-11-22",
    dataAttribution: runtimeMeta?.data_source?.attribution || "",
    champions,
    augments,
    heroAugmentStats,
    heroItemBuilds,
    heroAugmentTrios,
    heroSynergiesCounters,
    formulaItemsByHero,
    skillOrdersByHeroId: skillOrdersDoc?.champions || {},
    mechanicPairs,
    stageShifts,
    postmatchByHeroId,
    augmentRarity,
    itemNames,
    itemPrices: itemPricesDoc?.items || {},
    presets,
  };
}

/** Prior strength per value mode; mirrors `smoothing_games_for_mode` in crates/reco-engine. */
export function smoothingGamesForMode(mode: string): number {
  switch (mode) {
    case "winrate":
      return 100;
    case "highroll":
      return 30;
    case "stable":
      return 1500;
    default:
      return SMOOTHING_GAMES;
  }
}

const signed = (v: number) => `${v >= 0 ? "+" : ""}${(v * 100).toFixed(1)}%`;

/**
 * Evaluates candidate Hextech Augment cards for one hero. Mirrors
 * `evaluate_augment_offer_with_mode` in crates/reco-engine/src/lib.rs:
 * the score comes only from this hero's record with the augment (win rate shrunk toward
 * the hero's own win rate). The 16.21 round shift is shown but not scored. Augments with no row or fewer than
 * MIN_GAMES games are "暂无数据" and never best. Mechanic links are notes only; a
 * conflict with an owned augment forces the lowest score.
 */
export function evaluateAugmentOffer(
  db: LoadedHexBoxDatabase,
  heroName: string,
  candidateNames: string[],
  stage: number,
  confirmedAugments: string[],
  valueMode: string = "balanced"
): AugmentRecommendationCard[] {
  const mode = valueMode.trim().toLowerCase();
  const k = smoothingGamesForMode(mode);
  const heroStats = db.heroAugmentStats[heroName] || [];
  const modeTag =
    mode === "winrate" ? " · 胜率优先" : mode === "highroll" ? " · 爽局上限" : mode === "stable" ? " · 稳健样本" : "";

  const cards: AugmentRecommendationCard[] = candidateNames.map((candName, idx) => {
    const row = heroStats.find((r) => r.augment_name === candName);
    const cat = db.augments.find((a) => a.augment_name === candName);
    const rarity = row?.rarity ?? cat?.rarity ?? "";
    const stageShift = db.stageShifts[candName]?.[stage] ?? 0;

    let synergyNote: string | null = null;
    let conflictNote: string | null = null;
    for (const chosen of confirmedAugments) {
      for (const link of db.mechanicPairs.links) {
        if (
          (link.aName === candName && link.bName === chosen) ||
          (link.bName === candName && link.aName === chosen)
        ) {
          synergyNote = `机制联动【${chosen}】(${link.family})：${link.reason}`;
        }
      }
      for (const conf of db.mechanicPairs.conflicts) {
        const chosenIsA = conf.aName === chosen;
        const candIsA = conf.aName === candName;
        const chosenInB = conf.bs.some((b) => b.name === chosen);
        const candInB = conf.bs.some((b) => b.name === candName);
        if ((chosenIsA && candInB) || (candIsA && chosenInB)) {
          conflictNote = `废卡冲突【${chosen}】(${conf.rule})：${conf.reason}`;
        }
      }
    }

    const base = {
      slot: idx + 1,
      hero_name: heroName,
      augment_id: row?.augment_id ?? cat?.augment_id ?? 0,
      augment_name: candName,
      rarity,
      stage_shift: stageShift,
      synergy_note: synergyNote,
      conflict_note: conflictNote,
      top_items: row?.top_items?.slice(0, 4) || [],
      is_best: false,
    };

    if (!row || row.games < MIN_GAMES || !(row.hero_win_rate > 0)) {
      const games = row?.games ?? 0;
      const why = games > 0 ? `该英雄只有 ${games} 场记录，样本过少` : "该英雄没有这张海克斯的记录";
      return {
        ...base,
        hex_score: 0,
        hex_tier: INSUFFICIENT_TIER.tier,
        hex_label: INSUFFICIENT_TIER.label,
        hex_tier_color: INSUFFICIENT_TIER.color,
        win_rate: row?.win_rate ?? 0,
        pick_rate: row?.pick_rate ?? 0,
        delta_win_rate: 0,
        sample_size: games,
        reason: `${rarity} · ${why}`,
      };
    }

    const shrunk = smoothedDelta(row.wins, row.games, row.hero_win_rate, k);
    const score = conflictNote ? hexScoreFromDelta(-1) : hexScoreFromDelta(shrunk);
    const tier = getTierMeta(score);
    const stageTag = Math.abs(stageShift) >= 0.005 ? ` · 第 ${stage} 轮参考 ${signed(stageShift)}（16.21 全局，未计入评分）` : "";
    const low = row.low_sample ? " · 样本偏少" : "";
    return {
      ...base,
      hex_score: score,
      hex_tier: tier.tier,
      hex_label: tier.label,
      hex_tier_color: tier.color,
      win_rate: row.win_rate,
      pick_rate: row.pick_rate,
      delta_win_rate: row.delta_win_rate,
      sample_size: row.games,
      reason:
        `${rarity} · 胜率 ${(row.win_rate * 100).toFixed(1)}%（${row.games} 场）· 比英雄平均 ${signed(row.delta_win_rate)}` +
        ` · 平滑后 ${signed(shrunk)}${stageTag}${low}${modeTag}`,
    };
  });

  let bestIdx = -1;
  cards.forEach((c, i) => {
    if (c.hex_tier === INSUFFICIENT_TIER.tier) return;
    const b = bestIdx >= 0 ? cards[bestIdx] : null;
    if (!b || c.hex_score > b.hex_score || (c.hex_score === b.hex_score && c.sample_size > b.sample_size)) {
      bestIdx = i;
    }
  });
  if (bestIdx >= 0) cards[bestIdx].is_best = true;
  return cards;
}

/** Mirrors the constants in crates/reco-engine/src/conditional_items.rs. */
export const LEAN_SHARE = 0.64;
export const MIN_HEALERS = 2;
export const MIN_TANKS = 2;

function counterSuggestion(
  item: FormulaItemRef | null | undefined,
  condition: string
): EnemyCounterItemSuggestion | null {
  if (!item) return null;
  const itemId = Number(item.id);
  if (!Number.isInteger(itemId)) return null;
  const record =
    item.games != null && item.winRate != null && item.delta != null
      ? `；本英雄出这件 ${item.games} 场，胜率 ${(item.winRate * 100).toFixed(1)}%（比该英雄平均 ${
          item.delta >= 0 ? "+" : ""
        }${(item.delta * 100).toFixed(1)}%）`
      : "";
  return { itemId, itemName: item.name, reason: `${condition}${record}`, lift: item.delta ?? 0 };
}

/**
 * Recommends counter items for `allyHeroName`. Mirrors `analyze_enemy_counter` in
 * crates/reco-engine/src/conditional_items.rs: enemy damage split and healer / tank flags
 * come from postmatch.json; each suggested item is the ally hero's own most-held item in
 * that category (hero_formula_items.json counterOptions). `lift` is that item's smoothed
 * win-rate difference for the ally hero over all games, not a matchup effect.
 */
export function analyzeEnemyCounter(
  db: LoadedHexBoxDatabase,
  allyHeroName: string,
  enemyHeroNames: string[]
): EnemyCounterAnalysis {
  const profiles = enemyHeroNames.flatMap((name) => {
    const ch = db.champions.find(
      (c) => c.hero === name || c.id === name || c.full_name === name || c.search_terms?.includes(name)
    );
    const p = ch ? db.postmatchByHeroId[ch.id] : null;
    if (!ch || !p || p.damagePerMinute == null || p.physicalShare == null || p.magicShare == null) return [];
    return [
      {
        name: ch.hero,
        dpm: Number(p.damagePerMinute),
        physical: Number(p.physicalShare),
        magic: Number(p.magicShare),
        healer: Boolean(p.isHealer),
        tank: Boolean(p.isTank),
      },
    ];
  });
  const total = profiles.reduce((s, p) => s + p.dpm, 0);
  if (profiles.length === 0 || total <= 0) {
    return {
      state: "waiting",
      lean: "balanced",
      physicalShare: 0,
      magicShare: 0,
      trueShare: 0,
      boots: null,
      antiHeal: null,
      defensiveItems: [],
      healers: [],
    };
  }

  const physicalShare = profiles.reduce((s, p) => s + p.dpm * p.physical, 0) / total;
  const magicShare = profiles.reduce((s, p) => s + p.dpm * p.magic, 0) / total;
  const trueShare = Math.max(0, 1 - physicalShare - magicShare);
  const lean = physicalShare >= LEAN_SHARE ? "physical" : magicShare >= LEAN_SHARE ? "magic" : "balanced";
  const healers = profiles.filter((p) => p.healer).map((p) => p.name);
  const tanks = profiles.filter((p) => p.tank).map((p) => p.name);
  const options = db.formulaItemsByHero[allyHeroName]?.counterOptions ?? {};
  const pct = (v: number) => (v * 100).toFixed(0);

  const boots =
    lean === "physical"
      ? counterSuggestion(options.armorBoots, `敌方物理伤害占 ${pct(physicalShare)}%`)
      : lean === "magic"
        ? counterSuggestion(options.mrBoots, `敌方魔法伤害占 ${pct(magicShare)}%`)
        : null;
  const antiHeal =
    healers.length >= MIN_HEALERS
      ? counterSuggestion(options.antiHeal, `敌方高治疗英雄：${healers.join(" / ")}`)
      : null;

  const defensiveItems: EnemyCounterItemSuggestion[] = [];
  const push = (s: EnemyCounterItemSuggestion | null) => s && defensiveItems.push(s);
  if (tanks.length >= MIN_TANKS) push(counterSuggestion(options.penetration, `敌方高承伤英雄：${tanks.join(" / ")}`));
  if (lean === "physical") push(counterSuggestion(options.armor, `敌方物理伤害占 ${pct(physicalShare)}%`));
  else if (lean === "magic") push(counterSuggestion(options.magicResist, `敌方魔法伤害占 ${pct(magicShare)}%`));

  return { state: "ready", lean, physicalShare, magicShare, trueShare, boots, antiHeal, defensiveItems, healers };
}

/**
 * Estimates the ally team's win probability from each hero's own win rate. Mirrors
 * `evaluate_5v5_lineup` in crates/reco-engine/src/lineup.rs: each hero adds the log-odds
 * of its win rate shrunk toward 50%; the estimate is sigmoid(sum(ally) - sum(enemy)).
 * Synergy, counters and composition are not modelled (no hero-pair data), so
 * `correction` is always 0. Bench `gain` is the change when the local hero is swapped out.
 */
export function evaluate5v5Lineup(
  db: LoadedHexBoxDatabase,
  allyNames: string[],
  enemyNames: string[],
  benchNames: string[],
  localHeroName: string
) {
  const find = (name: string) =>
    db.champions.find(
      (c) => c.hero === name || c.id === name || c.full_name === name || c.search_terms?.includes(name)
    );
  const strength = (ch: ChampionSummary | undefined): number | null => {
    if (!ch || ch.wins == null || !ch.games) return null;
    const p = (ch.wins + 0.5 * SMOOTHING_GAMES) / (ch.games + SMOOTHING_GAMES);
    return Math.log(p / (1 - p));
  };
  const sigmoid = (x: number) => 1 / (1 + Math.exp(-x));
  const missing: string[] = [];
  const teamStrength = (team: string[]) =>
    team.reduce((sum, name) => {
      const s = strength(find(name));
      if (s == null) missing.push(name);
      return sum + (s ?? 0);
    }, 0);

  const ally = teamStrength(allyNames);
  const enemy = teamStrength(enemyNames);
  const win = sigmoid(ally - enemy);

  const notes = [`按 ${db.patch} 版本各英雄胜率估算，未计入英雄之间的配合与克制`];
  if (enemyNames.length === 0) notes.push("敌方未知，按平均水平的对手估算");
  if (missing.length > 0) notes.push(`没有数据、按平均计算：${missing.join(" / ")}`);

  const local = strength(find(localHeroName));
  const benchSuggestions = benchNames
    .map((name) => {
      const ch = find(name);
      const s = strength(ch);
      const known = ch && s != null;
      const tier = known ? getTierMeta(ch.hex_score) : INSUFFICIENT_TIER;
      return {
        heroName: name,
        heroId: ch?.id ?? "",
        heroWinRate: known ? ch.win_rate : 0,
        hexScore: known ? ch.hex_score : 0,
        hexLabel: tier.label,
        hexColor: tier.color,
        gain: local != null && s != null ? sigmoid(ally - local + s - enemy) - win : 0,
      };
    })
    .sort((a, b) => b.gain - a.gain);

  return { baseWin: win, adjustedWin: win, correction: 0, notes, benchSuggestions };
}

const SETTINGS_KEY = "hexbox:replica:settings:v1";
/** Keep in sync with `SETTINGS_SCHEMA_VERSION` in crates/shared-types. */
export const SETTINGS_SCHEMA_VERSION = 1;
const MARKERS_KEY = "hexbox:replica:markers:v1";

export const DEFAULT_SETTINGS: AppSettings = {
  appearance_mode: "dark",
  augment_hotkey: "F8",
  item_overlay_hotkey: "F7",
  auto_show_overlay: true,
  auto_show_formula_item_overlay: true,
  player_scores_overlay_enabled: true,
  death_shop_hint_enabled: true,
  bench_quick_grab_enabled: true,
  bench_autograb_enabled: false,
  bench_preferred_champion_ids: [157, 4, 114, 51, 22],
  auto_ocr_enabled: true,
  ocr_performance_mode: "balanced",
  selected_preset_key: "1920x1080@100",
  show_augment_stats: true,
  sgp_enabled: true,
  ready_check_auto_accept: true,
  ready_check_accept_delay_ms: 0,
  summoner_flash_slot: "F",
  auto_apply_summoner_spells: false,
  augment_value_mode: "balanced",
  data_sync_url: "",
  allow_non_lol_foreground: false,
  overlay_opacity: 95,
  overlay_zoom: 100,
  close_button_action: "ask",
  auto_check_update: true,
  auto_fix_borderless: false,
  settings_schema_version: SETTINGS_SCHEMA_VERSION,
};

/**
 * One-time upgrade of settings saved before versioning. Bench auto-grab used
 * to be saved as `true` by default, so a stored `true` is not a real choice:
 * turn it off (the user must opt in again) and keep everything else. Mirrors
 * `AppSettings::migrate_legacy` in Rust.
 */
export function migrateLegacySettings(stored: Partial<AppSettings>): AppSettings {
  const merged: AppSettings = { ...DEFAULT_SETTINGS, ...stored };
  if ((stored.settings_schema_version ?? 0) < SETTINGS_SCHEMA_VERSION) {
    merged.bench_autograb_enabled = false;
    merged.settings_schema_version = SETTINGS_SCHEMA_VERSION;
  }
  return merged;
}

export function loadSettings(): AppSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (!raw) return DEFAULT_SETTINGS;
    const stored = JSON.parse(raw) as Partial<AppSettings>;
    const migrated = migrateLegacySettings(stored);
    if (stored.settings_schema_version !== migrated.settings_schema_version) {
      // Persist so a later explicit opt-in is not reset again.
      try {
        localStorage.setItem(SETTINGS_KEY, JSON.stringify(migrated));
      } catch {}
    }
    return migrated;
  } catch {
    return DEFAULT_SETTINGS;
  }
}

export function saveSettings(patch: Partial<AppSettings>): AppSettings {
  const next = { ...loadSettings(), ...patch };
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(next));
  } catch {}
  return next;
}

const DEFAULT_MARKERS: PlayerMarker[] = [
  {
    puuid: "cn-hn1-carry-001",
    summonerName: "晚风皆是意#HN1",
    tag: "carry",
    tagLabel: "大腿 · Carry",
    note: "艾欧尼亚高胜率亚索/永恩，团战切入果断，偶遇 3 局全胜",
    encounters: 3,
    updatedAt: "2026-11-22 14:20",
  },
  {
    puuid: "cn-hn1-friend-002",
    summonerName: "海克斯科技局长#6688",
    tag: "friend",
    tagLabel: "熟人 · 固定车队",
    note: "擅长前排泰坦/奥恩，主动让经济给核心",
    encounters: 12,
    updatedAt: "2026-11-21 22:15",
  },
  {
    puuid: "cn-hn1-toxic-003",
    summonerName: "压力怪别排我#9912",
    tag: "toxic",
    tagLabel: "避雷 · 压力怪",
    note: "选人阶段不给脆皮就秒退或挂机，遇到注意保重分",
    encounters: 2,
    updatedAt: "2026-11-20 19:40",
  },
];

export function loadPlayerMarkers(): PlayerMarker[] {
  try {
    const raw = localStorage.getItem(MARKERS_KEY);
    if (!raw) return DEFAULT_MARKERS;
    return JSON.parse(raw);
  } catch {
    return DEFAULT_MARKERS;
  }
}

export function savePlayerMarkers(markers: PlayerMarker[]): void {
  try {
    localStorage.setItem(MARKERS_KEY, JSON.stringify(markers));
  } catch {}
}
