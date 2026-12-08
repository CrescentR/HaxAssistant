import type React from "react";

// Scoring shared with `scripts/import_aramhex.py` and `crates/shared-types/src/hex_score.rs`.
// The three implementations are checked against the same test vectors.

export interface TierMeta {
  tier: "hang" | "top" | "elite" | "npc" | "trap" | "insufficient";
  label: string;
  color: string;
  bg: string;
}

/** Prior strength (games) used to shrink a win rate toward its baseline. */
export const SMOOTHING_GAMES = 300;
/** Rows with fewer games are shown as "暂无数据" and never picked as best. */
export const MIN_GAMES = 20;

/** Win-rate difference from `baseline` after shrinking toward `baseline` with prior strength `k`. */
export function smoothedDelta(wins: number, games: number, baseline: number, k: number): number {
  if (games <= 0) return 0;
  return (wins + baseline * k) / (games + k) - baseline;
}

/** Maps a win-rate difference (0.01 = 1 pp) to HexScore; 60 is neutral. */
export function hexScoreFromDelta(delta: number): number {
  const dpp = delta * 100;
  const x = Math.abs(dpp) - 0.35;
  let score = 60;
  if (x > 0) {
    const mag = 28 * Math.log10(1 + x / 0.8);
    score = dpp > 0 ? 60 + mag : 60 - mag;
  }
  return Math.round(Math.min(99, Math.max(30, score)) * 10) / 10;
}

export function getTierMeta(score: number): TierMeta {
  if (score >= 85) return { tier: "hang", label: "夯", color: "#c41e3a", bg: "rgba(196, 30, 58, 0.18)" };
  if (score >= 73) return { tier: "top", label: "顶级", color: "#b4520c", bg: "rgba(180, 82, 12, 0.18)" };
  if (score >= 63) return { tier: "elite", label: "人上人", color: "#7d6020", bg: "rgba(125, 96, 32, 0.18)" };
  if (score >= 48) return { tier: "npc", label: "NPC", color: "#5a7a8a", bg: "rgba(90, 122, 138, 0.18)" };
  return { tier: "trap", label: "拉完了", color: "#7a3aa8", bg: "rgba(122, 58, 168, 0.18)" };
}

/** Tier shown when there is no row or fewer than `MIN_GAMES` games. */
export const INSUFFICIENT_TIER: TierMeta = {
  tier: "insufficient",
  label: "暂无数据",
  color: "#8a8a8a",
  bg: "rgba(138, 138, 138, 0.18)",
};

/** Tier for a stored row: `INSUFFICIENT_TIER` when the sample is too small to score. */
export function getRowTierMeta(score: number, games: number): TierMeta {
  return games < MIN_GAMES ? INSUFFICIENT_TIER : getTierMeta(score);
}

/** Counter-item lift: the hero's smoothed win-rate difference with the item, over all games. */
export function formatLift(lift: number): string {
  return `本英雄出此装 ${lift >= 0 ? "+" : ""}${(lift * 100).toFixed(1)}%`;
}

export const FALLBACK_IMG = "/app-logo.png";
const CDRAGON_BASE =
  "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default";
export const DDRAGON_VERSION = "16.23.1";
const DDRAGON_BASE = `https://ddragon.leagueoflegends.com/cdn/${DDRAGON_VERSION}`;

const isNumericId = (v: string) => /^\d+$/.test(v);

/** Square champion icon: DDragon by key when known, else CommunityDragon by numeric id. */
export function getChampionIconUrl(heroId: string | number, ddragonKey?: string): string {
  const key = (ddragonKey || "").trim();
  if (key) return `${DDRAGON_BASE}/img/champion/${key}.png`;
  const idStr = String(heroId || "").trim();
  if (!idStr || !isNumericId(idStr)) return FALLBACK_IMG;
  return `${CDRAGON_BASE}/v1/champion-icons/${idStr}.png`;
}

/** Full splash art: DDragon by key when known, else CommunityDragon by numeric id. */
export function getChampionSplashUrl(heroId: string | number, ddragonKey?: string): string {
  const key = (ddragonKey || "").trim();
  if (key) return `https://ddragon.leagueoflegends.com/cdn/img/champion/splash/${key}_0.jpg`;
  const idStr = String(heroId || "").trim();
  if (!idStr || !isNumericId(idStr)) return FALLBACK_IMG;
  return `${CDRAGON_BASE}/v1/champion-splashes/${idStr}/${idStr}000.jpg`;
}

/**
 * `onError` handler that walks through `fallbacks` in order, ending on the app logo.
 * Each image keeps its own position in the chain, so a broken fallback never loops.
 */
export function imgFallback(...fallbacks: string[]) {
  return (e: React.SyntheticEvent<HTMLImageElement>) => {
    const img = e.currentTarget;
    const chain = [...fallbacks, FALLBACK_IMG];
    const step = Number(img.dataset.fallbackStep || "0");
    if (step >= chain.length) return;
    img.dataset.fallbackStep = String(step + 1);
    img.src = chain[step];
  };
}

/** Champion splash with CommunityDragon then logo as fallbacks. */
export function splashSources(heroId: string | number, ddragonKey?: string) {
  const primary = getChampionSplashUrl(heroId, ddragonKey);
  const cdragon = getChampionSplashUrl(heroId);
  return { src: primary, onError: imgFallback(...(primary === cdragon ? [] : [cdragon])) };
}

/** Champion icon with CommunityDragon then logo as fallbacks. */
export function iconSources(heroId: string | number, ddragonKey?: string) {
  const primary = getChampionIconUrl(heroId, ddragonKey);
  const cdragon = getChampionIconUrl(heroId);
  return { src: primary, onError: imgFallback(...(primary === cdragon ? [] : [cdragon])) };
}

/** Rarity label (棱彩/黄金/白银) → CSS modifier. */
export function rarityClass(rarity: string | undefined): "prism" | "gold" | "silver" {
  const r = rarity || "";
  if (r.includes("棱彩") || /prism/i.test(r)) return "prism";
  if (r.includes("黄金") || /gold/i.test(r)) return "gold";
  return "silver";
}

export const pct = (v: number, digits = 1) => `${(v * 100).toFixed(digits)}%`;
export const signedPct = (v: number, digits = 1) => `${v >= 0 ? "+" : ""}${(v * 100).toFixed(digits)}%`;

/** Compact Chinese count: 9,866,110 → 986.6万; 817,533,350 → 8.18亿. */
export function compactCount(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n >= 1e8) return `${(n / 1e8).toFixed(2)}亿`;
  if (n >= 1e4) return `${(n / 1e4).toFixed(1)}万`;
  return n.toLocaleString();
}

export function getItemIconUrl(itemId: string | number): string {
  const idStr = String(itemId || "").trim();
  if (!idStr || !isNumericId(idStr)) return FALLBACK_IMG;
  return `${DDRAGON_BASE}/img/item/${idStr}.png`;
}
