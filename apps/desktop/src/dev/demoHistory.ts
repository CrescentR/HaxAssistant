// Sample match history for `vite dev` in a plain browser, where the LoL client is
// unreachable. Never used inside Tauri or in production builds.
import type { LoadedHexBoxDatabase } from "../api/dataService";
import type { MatchHistoryResponse, OverlayStatePayload, PostgameReview } from "../types/hexbox";

export const DEMO_HISTORY_ENABLED = import.meta.env.DEV;

const SEED_HEROES = 8;

/** Pick augments that exist for the hero so the timeline evaluates real dataset rows. */
function heroAugs(db: LoadedHexBoxDatabase, hero: string): string[] {
  return [...(db.heroAugmentStats[hero] || [])]
    .filter((r) => r.games >= 20)
    .sort((a, b) => b.games - a.games)
    .slice(0, 12)
    .map((r) => r.augment_name);
}

export function buildDemoHistory(db: LoadedHexBoxDatabase): MatchHistoryResponse {
  const heroes = [...db.champions].sort((a, b) => b.games - a.games).slice(0, SEED_HEROES);
  const now = Date.now();
  const matches = heroes.map((h, i) => {
    const win = i % 3 !== 1;
    const k = 6 + ((i * 7) % 11);
    const d = 3 + ((i * 5) % 6);
    const a = 12 + ((i * 9) % 15);
    const augs = heroAugs(db, h.hero);
    const formula = db.formulaItemsByHero[h.hero];
    const items = (formula?.coreItems || []).slice(0, 6).map((it) => Number(it.id));
    const durationSecs = 1080 + i * 97;
    return {
      gameId: `demo-${i + 1}`,
      championId: Number(h.id),
      heroName: h.hero,
      result: win ? "WIN" : "LOSS",
      kills: k,
      deaths: d,
      assists: a,
      kda: `${k} / ${d} / ${a}`,
      damage: 38000 + i * 4100,
      damageTaken: 26000 + i * 2300,
      goldEarned: 14200 + i * 640,
      items,
      durationSecs,
      duration: `${Math.floor(durationSecs / 60)}:${String(durationSecs % 60).padStart(2, "0")}`,
      queueId: 2400,
      gameMode: "KIWI",
      augments: [augs[0], augs[3], augs[6], augs[9]].filter(Boolean),
      hexScore: 66 + (i % 4) * 3.2,
      gameCreation: now - i * 3_600_000 * 5,
      timeAgo: i === 0 ? "今天 15:40" : i < 3 ? `今天 ${14 - i * 2}:1${i}` : `${i - 1} 天前`,
      teamTotalKills: k + a + 6,
      damageShare: 0.24 + (i % 4) * 0.03,
      takenShare: 0.18 + (i % 3) * 0.04,
      goldShare: 0.21 + (i % 3) * 0.02,
      killParticipation: 0.62 + (i % 4) * 0.06,
      matchScore: 91.6 - i * 4.3,
    };
  });
  return { source: "sgp", summonerName: "预览召唤师", puuid: "demo", matches };
}

export function buildDemoReview(db: LoadedHexBoxDatabase, gameId: string, heroName: string): PostgameReview {
  const augs = heroAugs(db, heroName);
  const rounds = [0, 1, 2, 3]
    .map((r) => ({ stage: r + 1, candidates: augs.slice(r * 3, r * 3 + 3) }))
    .filter((r) => r.candidates.length === 3)
    .map((r, i) => ({ ...r, picked: r.candidates[i % 2 === 0 ? 0 : 1] }));
  return {
    gameId,
    heroName,
    result: "WIN",
    grade: "S",
    score: 91.6,
    metrics: [
      { key: "damage", label: "分均输出", perMinute: 2640, percentile: 0.78, median: 2173, verdict: "高于中位" },
      { key: "taken", label: "分均承伤", perMinute: 1460, percentile: 0.52, median: 1410, verdict: "接近中位" },
    ],
    benchmarkReliable: true,
    augments: [],
    links: [],
    conflicts: [],
    matchedTrio: null,
    betterAugments: [],
    coreItemsBuilt: 3,
    coreItemsTotal: 3,
    missingCoreItems: [],
    summary: ["输出占比全队第一，团战切入时机准确；第二轮可考虑更高胜率的备选海克斯。"],
    offerRounds: rounds,
  };
}

/** Sample in-game state for the overlay preview modal in a plain browser. */
export function buildDemoOverlayState(db: LoadedHexBoxDatabase): OverlayStatePayload {
  const hero = [...db.champions].sort((a, b) => b.games - a.games)[0];
  const augs = heroAugs(db, hero.hero);
  const others = db.champions.filter((c) => c.hero !== hero.hero).slice(0, 9).map((c) => c.hero);
  const formula = db.formulaItemsByHero[hero.hero];
  return {
    heroName: hero.hero,
    phase: "InProgress",
    gameId: "demo-live",
    liveGameReady: true,
    stage: 2,
    candidateAugments: [augs[0], augs[4], augs[8]].filter(Boolean),
    confirmedAugments: [augs[1]].filter(Boolean),
    allyTeam: [hero.hero, ...others.slice(0, 4)],
    enemyTeam: others.slice(4, 9),
    benchPool: [],
    currentGold: 2650,
    ownedItemIds: (formula?.coreItems || []).slice(0, 1).map((it) => Number(it.id)),
    championLevel: 11,
    nextSkillPoint: "Q",
    unspentSkillPoints: 0,
    isDead: true,
    lcu: { client_running: true, connected: true, phase: "InProgress", port: null, summoner_name: "预览召唤师", lockfile_path: null },
    livePlayers: [],
    ocrStatus: "ok",
    ocrMs: 120,
  };
}
