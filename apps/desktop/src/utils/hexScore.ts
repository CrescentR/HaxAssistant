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

const CDRAGON_BASE =
  "https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default";
const DDRAGON_VERSION = "15.1.1";
const DDRAGON_BASE = `https://ddragon.leagueoflegends.com/cdn/${DDRAGON_VERSION}`;

export function getChampionIconUrl(heroId: string | number): string {
  const idStr = String(heroId || "").trim();
  if (!idStr || !/^\d+$/.test(idStr)) {
    return "/app-logo.png";
  }
  return `${CDRAGON_BASE}/v1/champion-icons/${idStr}.png`;
}

export function getItemIconUrl(itemId: string | number): string {
  const idStr = String(itemId || "").trim();
  if (!idStr || !/^\d+$/.test(idStr)) {
    return "/app-logo.png";
  }
  return `${DDRAGON_BASE}/img/item/${idStr}.png`;
}
