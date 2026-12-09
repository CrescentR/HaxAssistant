import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, ArrowRight, Flame, RefreshCw, ShieldAlert, Trophy, Users, Wifi, WifiOff } from "lucide-react";
import { evaluateAugmentOffer, type LoadedHexBoxDatabase } from "../api/dataService";
import { isTauriRuntime, tauriGetMatchHistory, tauriGetPostgameReview } from "../api/tauriBridge";
import { buildDemoHistory, buildDemoReview, DEMO_HISTORY_ENABLED } from "../dev/demoHistory";
import type {
  ChampionSummary,
  MatchHistoryEntry,
  MatchParticipantSummary,
  OverlayStatePayload,
  PostgameReview,
  RoundOffer,
} from "../types/hexbox";
import {
  getItemIconUrl,
  iconSources,
  imgFallback,
  pct,
  rarityClass,
  signedPct,
  splashSources,
} from "../utils/hexScore";

interface PersonalHistoryViewProps {
  db: LoadedHexBoxDatabase;
  onSelectHero: (heroName: string) => void;
  valueMode?: string;
  /** Live state: its `roundOffers` describe the game that just ended (newest match only). */
  liveOverlayState?: OverlayStatePayload | null;
  /** How many recent matches to load. */
  matchCount?: number;
  /** Compact header for embedding in the ongoing workspace. */
  embedded?: boolean;
}

/**
 * - `unsupported`: browser preview, no desktop host to read the client from.
 * - `offline`: desktop host found no running League client.
 * - `error`: the client (or the host call) failed.
 * - `ready`: a real SGP/LCU answer, possibly with zero matches.
 */
type LoadStatus = "loading" | "unsupported" | "offline" | "error" | "ready";

const SOURCE_LABELS: Record<string, string> = { sgp: "SGP 战绩服务", lcu: "LCU 客户端" };

/** Reviews are keyed by player + game so a summoner switch never reuses one. */
const reviewKey = (puuid: string | null, gameId: string) => `${puuid ?? ""}:${gameId}`;

type ReviewState =
  | { kind: "loading" }
  | { kind: "ready"; review: PostgameReview }
  | { kind: "error"; message: string };

const findChampion = (db: LoadedHexBoxDatabase, m: { championId: number; heroName: string }): ChampionSummary | undefined =>
  db.champions.find((c) => c.id === String(m.championId) || c.hero === m.heroName);

const MODE_LABELS: Record<string, string> = {
  KIWI: "海克斯大乱斗",
  ARAM: "极地大乱斗",
  CHERRY: "斗魂竞技场",
  CLASSIC: "召唤师峡谷",
  URF: "无限火力",
  SWIFTPLAY: "快速模式",
};

const formatModeLabel = (mode: string, queueId?: number): string => {
  if (queueId === 2400) return "海克斯大乱斗";
  if (queueId === 450) return "极地大乱斗";
  if (queueId === 1700) return "斗魂竞技场";
  if (!mode) return "其他模式";
  return MODE_LABELS[mode.toUpperCase()] ?? mode;
};

const isMatchRemake = (m: MatchHistoryEntry): boolean =>
  Boolean(m.isRemake || m.earlySurrender || m.result === "REMAKE");

export const PersonalHistoryView: React.FC<PersonalHistoryViewProps> = ({
  db,
  onSelectHero,
  valueMode = "balanced",
  liveOverlayState,
  matchCount = 30,
  embedded = false,
}) => {
  const demo = DEMO_HISTORY_ENABLED && !isTauriRuntime();
  const [status, setStatus] = useState<LoadStatus>(() => (isTauriRuntime() || demo ? "loading" : "unsupported"));
  const [matches, setMatches] = useState<MatchHistoryEntry[]>([]);
  const [source, setSource] = useState<string | null>(null);
  const [summonerName, setSummonerName] = useState<string | null>(null);
  const [puuid, setPuuid] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [reviews, setReviews] = useState<Record<string, ReviewState>>({});
  const [subTab, setSubTab] = useState<"matches" | "career">("matches");
  const [resultFilter, setResultFilter] = useState<"all" | "WIN" | "LOSS">("all");
  const [modeFilter, setModeFilter] = useState<string>("all");
  const [heroFilter, setHeroFilter] = useState<string>("all");

  // Only the latest request may write state; older in-flight responses are dropped.
  const requestSeq = useRef(0);
  const mounted = useRef(true);
  const puuidRef = useRef<string | null>(null);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const clearMatches = useCallback((next: "offline" | "error") => {
    puuidRef.current = null;
    setStatus(next);
    setSource(null);
    setMatches([]);
    setPuuid(null);
    setReviews({});
    setSelectedKey(null);
  }, []);

  const loadMatches = useCallback(async () => {
    if (!isTauriRuntime()) {
      if (demo) {
        const resp = buildDemoHistory(db);
        setSummonerName(resp.summonerName);
        setPuuid(resp.puuid ?? null);
        setSource(resp.source);
        setMatches(resp.matches);
        setSelectedKey(resp.matches[0] ? reviewKey(resp.puuid ?? null, resp.matches[0].gameId) : null);
        setStatus("ready");
        return;
      }
      setStatus("unsupported");
      return;
    }
    const seq = ++requestSeq.current;
    const isCurrent = () => mounted.current && seq === requestSeq.current;
    setRefreshing(true);
    try {
      const resp = await tauriGetMatchHistory(matchCount);
      if (!isCurrent()) return;
      if (!resp) {
        setStatus("unsupported");
        return;
      }
      const nextPuuid = resp.puuid ?? null;
      setSummonerName(resp.summonerName);
      setErrorText(resp.error ?? null);
      if (resp.source === "sgp" || resp.source === "lcu") {
        if (puuidRef.current !== nextPuuid) setReviews({});
        puuidRef.current = nextPuuid;
        setPuuid(nextPuuid);
        setStatus("ready");
        setSource(resp.source);
        setMatches(resp.matches);
        setSelectedKey((cur) =>
          cur && resp.matches.some((m) => reviewKey(nextPuuid, m.gameId) === cur)
            ? cur
            : resp.matches[0]
              ? reviewKey(nextPuuid, resp.matches[0].gameId)
              : null
        );
      } else {
        // Never keep showing a previous summoner's matches as if current.
        clearMatches(resp.source === "offline" ? "offline" : "error");
      }
    } catch (err) {
      if (!isCurrent()) return;
      setErrorText(String(err));
      clearMatches("error");
    } finally {
      if (isCurrent()) setRefreshing(false);
    }
  }, [clearMatches, matchCount, demo, db]);

  useEffect(() => {
    void loadMatches();
  }, [loadMatches]);

  const availableModes = useMemo(() => {
    const seen = new Map<string, string>();
    for (const m of matches) {
      const label = formatModeLabel(m.gameMode, m.queueId);
      seen.set(label, label);
    }
    return Array.from(seen.values());
  }, [matches]);

  const availableHeroes = useMemo(() => {
    const counts = new Map<string, number>();
    for (const m of matches) {
      counts.set(m.heroName, (counts.get(m.heroName) ?? 0) + 1);
    }
    return Array.from(counts.entries())
      .sort((a, b) => b[1] - a[1])
      .map(([hero, count]) => ({ hero, count }));
  }, [matches]);

  const filteredMatches = useMemo(() => {
    return matches.filter((m) => {
      if (resultFilter !== "all" && m.result !== resultFilter) return false;
      if (modeFilter !== "all" && formatModeLabel(m.gameMode, m.queueId) !== modeFilter) return false;
      if (heroFilter !== "all" && m.heroName !== heroFilter) return false;
      return true;
    });
  }, [matches, resultFilter, modeFilter, heroFilter]);

  const selected = useMemo(() => {
    const exact = filteredMatches.find((m) => reviewKey(puuid, m.gameId) === selectedKey);
    return exact ?? filteredMatches[0] ?? null;
  }, [filteredMatches, puuid, selectedKey]);

  const reviewsRef = useRef(reviews);
  reviewsRef.current = reviews;

  // Load the review of the selected match once; errors may be retried by reselecting.
  useEffect(() => {
    if (!selected) return;
    const key = reviewKey(puuid, selected.gameId);
    const existing = reviewsRef.current[key];
    if (existing && existing.kind !== "error") return;
    if (demo) {
      setReviews((prev) => ({ ...prev, [key]: { kind: "ready", review: buildDemoReview(db, selected.gameId, selected.heroName) } }));
      return;
    }
    setReviews((prev) => ({ ...prev, [key]: { kind: "loading" } }));
    tauriGetPostgameReview(selected)
      .then((review): ReviewState =>
        review ? { kind: "ready", review } : { kind: "error", message: "复盘需要在桌面端运行" }
      )
      .catch((err): ReviewState => ({ kind: "error", message: `复盘失败：${String(err)}` }))
      .then((next) => {
        if (!mounted.current) return;
        // Results land under their own key; a reset (summoner switch) discards them.
        setReviews((prev) => (prev[key]?.kind === "loading" ? { ...prev, [key]: next } : prev));
      });
  }, [selected, puuid, demo, db]);

  const effectiveMatches = useMemo(() => filteredMatches.filter((m) => !isMatchRemake(m)), [filteredMatches]);
  const wins = effectiveMatches.filter((m) => m.result === "WIN").length;
  const remakes = filteredMatches.length - effectiveMatches.length;
  const totals = effectiveMatches.reduce(
    (acc, m) => ({ k: acc.k + m.kills, d: acc.d + m.deaths, a: acc.a + m.assists }),
    { k: 0, d: 0, a: 0 }
  );
  const avgKda = effectiveMatches.length ? (totals.k + totals.a) / Math.max(1, totals.d) : null;
  const rated = effectiveMatches.filter((m) => typeof m.hexScore === "number");
  const avgHex = rated.length ? rated.reduce((s, m) => s + (m.hexScore as number), 0) / rated.length : null;
  const scored = effectiveMatches.filter((m) => typeof m.matchScore === "number");
  const avgPerf = scored.length ? scored.reduce((s, m) => s + (m.matchScore as number), 0) / scored.length : null;
  const sourceLabel = source ? SOURCE_LABELS[source] ?? source.toUpperCase() : null;

  const statusLine = (() => {
    switch (status) {
      case "loading":
        return "正在读取英雄联盟客户端战绩…";
      case "ready":
        return `来源 ${sourceLabel}${summonerName ? ` · ${summonerName}` : ""} · 点击对局查看决策时间线`;
      case "offline":
        return "未检测到运行中的英雄联盟客户端，启动并登录后点刷新";
      case "unsupported":
        return "浏览器预览无法读取客户端战绩，请在桌面端打开";
      case "error":
        return `战绩读取失败${summonerName ? `（${summonerName}）` : ""}`;
    }
  })();

  const emptyMessage = (() => {
    switch (status) {
      case "loading":
        return "正在加载战绩…";
      case "ready":
        return "这个账号暂无可显示的对局记录";
      case "offline":
        return errorText ?? "英雄联盟客户端未运行，暂无战绩";
      case "unsupported":
        return "个人战绩仅在桌面端可用";
      case "error":
        return errorText ?? "战绩读取失败，请稍后重试";
    }
  })();

  // Live offers match by exact Riot gameId when available, falling back to newest game + same hero.
  const liveOffers =
    selected &&
    liveOverlayState?.roundOffers?.length &&
    ((liveOverlayState.gameId && liveOverlayState.gameId === selected.gameId) ||
      (!liveOverlayState.gameId &&
        matches[0] &&
        selected.gameId === matches[0].gameId &&
        liveOverlayState.heroName === selected.heroName))
      ? liveOverlayState.roundOffers
      : undefined;

  const selectedReview = selected ? reviews[reviewKey(puuid, selected.gameId)] : undefined;

  return (
    <>
      {!embedded && (
        <div className="page-head">
          <div>
            <h1 className="page-title">复盘与战绩</h1>
            <div className="page-sub">10 人对局明细、真实团队占比、海克斯决策时间线与近期生涯统计</div>
          </div>
          {status === "ready" && matches.length > 0 && (
            <div className="seg-group">
              <button
                type="button"
                className={`seg-btn ${subTab === "matches" ? "active" : ""}`}
                onClick={() => setSubTab("matches")}
              >
                对局明细
              </button>
              <button
                type="button"
                className={`seg-btn ${subTab === "career" ? "active" : ""}`}
                onClick={() => setSubTab("career")}
              >
                生涯统计
              </button>
            </div>
          )}
        </div>
      )}

      <div className="glass-card tight">
        <div className="gc-head">
          <div className="row">
            <span className="gc-title">
              近期对局胶片 <span className="en">Match Replay</span>
            </span>
            <span className="gc-sub" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
              {status === "ready" ? <Wifi size={12} /> : status === "error" ? <AlertTriangle size={12} /> : <WifiOff size={12} />}
              {statusLine}
            </span>
          </div>
          <div className="row">
            {status === "ready" && filteredMatches.length > 0 && (
              <div className="kpi-strip">
                <span>
                  有效{effectiveMatches.length}场{" "}
                  <strong>
                    {wins}胜 {effectiveMatches.length - wins}负{remakes > 0 ? ` · ${remakes}重开` : ""}
                  </strong>
                </span>
                {effectiveMatches.length > 0 && (
                  <span>
                    胜率 <strong>{pct(wins / effectiveMatches.length)}</strong>
                  </span>
                )}
                {avgKda != null && (
                  <span>
                    均KDA <strong>{avgKda.toFixed(2)}</strong>
                  </span>
                )}
                {avgPerf != null && (
                  <span>
                    表现均分 <strong>{avgPerf.toFixed(1)}</strong>
                  </span>
                )}
                <span>
                  选卡均分 <strong className="accent">{avgHex != null ? avgHex.toFixed(1) : "—"}</strong>
                </span>
              </div>
            )}
            {status !== "unsupported" && (
              <button className="btn ghost sm" onClick={() => void loadMatches()} disabled={refreshing}>
                <RefreshCw size={13} className={refreshing ? "spin" : ""} /> {refreshing ? "同步中…" : "刷新"}
              </button>
            )}
          </div>
        </div>

        {status === "ready" && matches.length > 0 && (
          <div className="history-filter-bar">
            <div className="filter-pill-group">
              {(["all", "WIN", "LOSS"] as const).map((r) => (
                <button
                  key={r}
                  type="button"
                  className={`chip-filter ${resultFilter === r ? "active" : ""}`}
                  onClick={() => setResultFilter(r)}
                >
                  {r === "all" ? "全部结果" : r === "WIN" ? "胜利" : "失败"}
                </button>
              ))}
            </div>
            {availableModes.length > 1 && (
              <select
                className="history-select"
                value={modeFilter}
                onChange={(e) => setModeFilter(e.target.value)}
                aria-label="按模式筛选"
              >
                <option value="all">全部模式</option>
                {availableModes.map((mode) => (
                  <option key={mode} value={mode}>
                    {mode}
                  </option>
                ))}
              </select>
            )}
            {availableHeroes.length > 1 && (
              <select
                className="history-select"
                value={heroFilter}
                onChange={(e) => setHeroFilter(e.target.value)}
                aria-label="按英雄筛选"
              >
                <option value="all">全部英雄 ({availableHeroes.length})</option>
                {availableHeroes.map(({ hero, count }) => (
                  <option key={hero} value={hero}>
                    {hero} ({count}场)
                  </option>
                ))}
              </select>
            )}
            {(resultFilter !== "all" || modeFilter !== "all" || heroFilter !== "all") && (
              <button
                type="button"
                className="chip-filter"
                onClick={() => {
                  setResultFilter("all");
                  setModeFilter("all");
                  setHeroFilter("all");
                }}
              >
                重置筛选
              </button>
            )}
          </div>
        )}

        {matches.length === 0 ? (
          <div className="empty-state" role="status">
            {emptyMessage}
          </div>
        ) : subTab === "matches" ? (
          filteredMatches.length === 0 ? (
            <div className="empty-state" role="status">
              当前筛选条件下没有对局记录
            </div>
          ) : (
            <div className="match-filmstrip">
              {filteredMatches.map((m) => {
                const key = reviewKey(puuid, m.gameId);
                const ch = findChampion(db, m);
                const avatar = iconSources(ch?.id || m.championId, ch?.ddragon_key);
                const remake = isMatchRemake(m);
                const win = m.result === "WIN";
                const isSelected = selected && reviewKey(puuid, selected.gameId) === key;
                return (
                  <button
                    key={key}
                    type="button"
                    className={`m-film-tile ${isSelected ? "active" : ""}`}
                    onClick={() => setSelectedKey(key)}
                  >
                    <img className="m-film-avatar" src={avatar.src} onError={avatar.onError} alt="" loading="lazy" />
                    <div className="m-film-info">
                      <span className="m-film-hero">{m.heroName}</span>
                      <span className="m-film-kda">{m.kda}</span>
                      {typeof m.matchScore === "number" && (
                        <span className="m-film-score">评分 {m.matchScore.toFixed(1)}</span>
                      )}
                    </div>
                    <div className="m-film-side">
                      <span className={`m-res-pill ${remake ? "remake" : win ? "win" : "loss"}`}>
                        {remake ? "重开" : win ? "胜利" : "失败"}
                      </span>
                      <span className="m-film-time">{m.timeAgo || m.duration}</span>
                    </div>
                  </button>
                );
              })}
            </div>
          )
        ) : null}
      </div>

      {subTab === "career" && status === "ready" && matches.length > 0 && (
        <CareerOverview db={db} matches={filteredMatches} onSelectHero={onSelectHero} />
      )}

      {subTab === "matches" && selected && (
        <>
          <div className="review-lower">
            <Scorecard
              db={db}
              match={selected}
              review={selectedReview}
              onOpenHero={() => onSelectHero(findChampion(db, selected)?.hero || selected.heroName)}
            />
            <DecisionTimeline
              db={db}
              match={selected}
              review={selectedReview?.kind === "ready" ? selectedReview.review : null}
              liveOffers={liveOffers}
              valueMode={valueMode}
            />
          </div>

          {selected.participants && selected.participants.length > 1 && (
            <TenPlayerScoreboard db={db} match={selected} onSelectHero={onSelectHero} />
          )}
        </>
      )}
    </>
  );
};

/* ------------------------------------------------------------------------- */

const ScoreRing: React.FC<{ score: number | null; grade?: string }> = ({ score, grade }) => {
  const r = 58;
  const c = 2 * Math.PI * r;
  const frac = score == null ? 0 : Math.max(0, Math.min(1, score / 100));
  const verdict = score == null ? "暂无评分" : score >= 85 ? "卓越表现" : score >= 70 ? "稳定发挥" : score >= 55 ? "中规中矩" : "有待提升";
  return (
    <div className="score-dial" aria-label={score == null ? "暂无评分" : `综合评分 ${score.toFixed(1)}`}>
      <svg width="150" height="150" viewBox="0 0 150 150">
        {Array.from({ length: 60 }, (_, i) => (
          <line
            key={i}
            x1="75"
            y1="4"
            x2="75"
            y2={i % 5 === 0 ? 11 : 8}
            className={`dial-tick ${i / 60 < frac ? "on" : ""}`}
            transform={`rotate(${i * 6} 75 75)`}
          />
        ))}
        <circle cx="75" cy="75" r={r} className="dial-track" strokeWidth="8" fill="none" />
        <circle
          cx="75"
          cy="75"
          r={r}
          className="dial-fill"
          strokeWidth="8"
          fill="none"
          strokeLinecap="round"
          strokeDasharray={`${c * frac} ${c}`}
          transform="rotate(-90 75 75)"
        />
      </svg>
      <span className="dial-val">
        <b>{score == null ? "—" : score.toFixed(1)}</b>
        <small>{grade ? `${grade} 级 · ${verdict}` : verdict}</small>
      </span>
    </div>
  );
};

const Scorecard: React.FC<{
  db: LoadedHexBoxDatabase;
  match: MatchHistoryEntry;
  review: ReviewState | undefined;
  onOpenHero: () => void;
}> = ({ db, match, review, onOpenHero }) => {
  const ch = findChampion(db, match);
  const splash = splashSources(ch?.id || match.championId, ch?.ddragon_key);
  const rv = review?.kind === "ready" ? review.review : null;
  const win = match.result === "WIN";

  return (
    <div className="glass-card flush">
      <div className="sc-banner">
        <img src={splash.src} onError={splash.onError} alt="" />
        <div className="sc-banner-left">
          <span className="sec-en">Comprehensive Performance</span>
          <div className="sc-banner-hero">{match.heroName}</div>
          <div className="sc-banner-sub">
            <span className={`m-res-pill ${isMatchRemake(match) ? "remake" : win ? "win" : "loss"}`}>
              {isMatchRemake(match) ? "重开" : win ? "胜利" : "失败"}
            </span>
            {match.kda} · {match.duration} · {formatModeLabel(match.gameMode, match.queueId)}
          </div>
        </div>
        <ScoreRing
          score={typeof match.matchScore === "number" ? match.matchScore : rv ? rv.score : null}
          grade={rv?.grade}
        />
      </div>

      <div className="sc-body">
        {(match.damageShare != null || match.killParticipation != null) && (
          <div className="share-strip-grid">
            <div className="share-pill">
              <span className="share-lbl">输出占比</span>
              <strong className="mono">{match.damageShare != null ? pct(match.damageShare) : "—"}</strong>
              <small>{match.damage.toLocaleString()}</small>
            </div>
            <div className="share-pill">
              <span className="share-lbl">承伤占比</span>
              <strong className="mono">{match.takenShare != null ? pct(match.takenShare) : "—"}</strong>
              <small>{(match.damageTaken ?? 0).toLocaleString()}</small>
            </div>
            <div className="share-pill">
              <span className="share-lbl">经济占比</span>
              <strong className="mono">{match.goldShare != null ? pct(match.goldShare) : "—"}</strong>
              <small>{match.goldEarned ? match.goldEarned.toLocaleString() : "—"}</small>
            </div>
            <div className="share-pill">
              <span className="share-lbl">参团率</span>
              <strong className="mono">{match.killParticipation != null ? pct(match.killParticipation) : "—"}</strong>
              <small>团队 {match.teamTotalKills ?? "—"} 击杀</small>
            </div>
          </div>
        )}

        {review?.kind === "loading" && <div className="empty-state">正在生成复盘…</div>}
        {review?.kind === "error" && <div className="empty-state">{review.message}</div>}

        {rv && rv.summary.length > 0 && (
          <div className="diagnosis-box">
            <strong>复盘诊断：</strong>
            <ul>
              {rv.summary.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          </div>
        )}

        <div className="stack" style={{ gap: 8 }}>
          <div className="gc-head">
            <span className="gc-title sm">
              终局装备 <span className="en">Final Build</span>
            </span>
            {rv && (
              <span className="gc-sub">
                公式核心装 {rv.coreItemsBuilt}/{rv.coreItemsTotal}
              </span>
            )}
          </div>
          {match.items && match.items.length > 0 ? (
            <div className="final-items-row">
              {match.items.map((id, i) => (
                <img
                  key={`${id}-${i}`}
                  src={getItemIconUrl(id)}
                  onError={imgFallback()}
                  alt={db.itemNames[String(id)] || String(id)}
                  title={db.itemNames[String(id)] || String(id)}
                />
              ))}
            </div>
          ) : (
            <span className="muted">这局没有装备记录</span>
          )}
          {rv && rv.missingCoreItems.length > 0 && (
            <span className="card-sub">未出核心：{rv.missingCoreItems.join("、")}</span>
          )}
        </div>

        {rv && rv.metrics.length > 0 && (
          <div className="metric-pills">
            {rv.metrics.map((m) => (
              <div key={m.key} className="m-bar-card">
                <div className="m-bar-top">
                  <span>{m.label}</span>
                  <strong>
                    {Math.round(m.perMinute).toLocaleString()} <small>/ 分</small>
                  </strong>
                </div>
                <div className="m-track">
                  <div className="m-fill" style={{ width: `${Math.round((m.percentile ?? 0) * 100)}%` }} />
                </div>
                <div className="m-bar-foot">
                  <span>{m.percentile != null ? `超过同英雄 ${Math.round(m.percentile * 100)}%` : "暂无分位"}</span>
                  <span>{m.median != null ? `中位 ${Math.round(m.median).toLocaleString()}` : m.verdict}</span>
                </div>
              </div>
            ))}
            {!rv.benchmarkReliable && <span className="card-sub">对局不足 10 分钟，分位仅供参考</span>}
          </div>
        )}

        <button className="btn ghost sm" onClick={onOpenHero}>
          查看 {match.heroName} 深度构筑 <ArrowRight size={13} />
        </button>
      </div>
    </div>
  );
};

const DecisionTimeline: React.FC<{
  db: LoadedHexBoxDatabase;
  match: MatchHistoryEntry;
  review: PostgameReview | null;
  liveOffers?: RoundOffer[];
  valueMode: string;
}> = ({ db, match, review, liveOffers, valueMode }) => {
  const rounds = review?.offerRounds?.length ? review.offerRounds : liveOffers;
  const fromLive = !review?.offerRounds?.length && !!liveOffers?.length;
  const rarityOf = (name: string) =>
    db.augments.find((a) => a.augment_name === name)?.rarity ??
    (db.heroAugmentStats[match.heroName] || []).find((r) => r.augment_name === name)?.rarity;

  return (
    <div className="glass-card">
      <div className="gc-head">
        <span className="gc-title">
          四轮海克斯决策路径 <span className="en">Hextech Decision Timeline</span>
        </span>
        <span className="gc-sub">
          {rounds?.length
            ? fromLive
              ? "本局实时记录的三选一"
              : "已记录每轮三选一"
            : "这局只有已选海克斯记录，按每张卡的真实评分复盘"}
        </span>
      </div>

      {rounds?.length ? (
        <div className="timeline-list">
          {[...rounds]
            .sort((a, b) => a.stage - b.stage)
            .map((round, idx) => {
              const confirmed = rounds
                .filter((r) => r.stage < round.stage && r.picked)
                .map((r) => r.picked as string);
              const cards = evaluateAugmentOffer(db, match.heroName, round.candidates, round.stage, confirmed, valueMode);
              const best = cards.find((c) => c.is_best) ?? null;
              const picked = round.picked ? cards.find((c) => c.augment_name === round.picked) ?? null : null;
              const missed = !!(best && picked && best.augment_name !== picked.augment_name);
              const ordered = picked ? [picked, ...cards.filter((c) => c !== picked)] : cards;
              return (
                <div key={`${round.stage}-${idx}`} className="t-round-row">
                  <div className={`t-node ${missed ? "missed" : ""}`}>
                    <GearNode />
                    <span>R{round.stage}</span>
                  </div>
                  {ordered.map((c) => {
                    const isPicked = c === picked;
                    const isBetter = missed && c === best;
                    const noData = c.hex_tier === "insufficient";
                    return (
                      <div
                        key={c.slot}
                        className={`choice-box ${isPicked ? "picked" : isBetter ? "alt-best" : "alt-dim"}`}
                        title={c.reason}
                      >
                        <div className="cb-top">
                          <span className="cb-name">
                            <span className={`rarity-gem ${rarityClass(c.rarity)}`} />
                            <span>{c.augment_name}</span>
                          </span>
                          <span className="cb-wr">{noData ? "—" : pct(c.win_rate)}</span>
                        </div>
                        <div className="cb-foot">
                          <span className="muted">{noData ? c.hex_label : `${c.hex_label} ${c.hex_score.toFixed(1)}`}</span>
                          {isPicked && !missed && best === c && <span className="tag ok">本轮已选 · 命中最优</span>}
                          {isPicked && (best !== c || !best) && <span className="tag-picked">你选的</span>}
                          {isBetter && picked && (
                            <span className="tag-better corner">更优解 {signedPct(c.win_rate - picked.win_rate)}</span>
                          )}
                          {!isPicked && !isBetter && <span className="tag-skip">未选</span>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              );
            })}
        </div>
      ) : (
        <PickedOnlyTimeline db={db} match={match} review={review} rarityOf={rarityOf} />
      )}

      {review && (review.matchedTrio || review.conflicts.length > 0 || review.links.length > 0) && (
        <div className="stack" style={{ gap: 6 }}>
          {review.matchedTrio && (
            <div className="alert-box ok">
              <Flame size={13} /> 凑齐推荐组合：{review.matchedTrio}
            </div>
          )}
          {review.links.map((l) => (
            <div key={l} className="alert-box ok">
              <Flame size={13} /> 联动：{l}
            </div>
          ))}
          {review.conflicts.map((l) => (
            <div key={l} className="alert-box warn">
              <ShieldAlert size={13} /> 冲突：{l}
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

const GearNode: React.FC = () => (
  <svg className="gear-node" width="44" height="44" viewBox="0 0 40 40" aria-hidden="true">
    {Array.from({ length: 10 }, (_, i) => (
      <rect key={i} x="17.8" y="1.5" width="4.4" height="6" rx="1" transform={`rotate(${i * 36} 20 20)`} />
    ))}
    <circle cx="20" cy="20" r="14" />
  </svg>
);

const PickedOnlyTimeline: React.FC<{
  db: LoadedHexBoxDatabase;
  match: MatchHistoryEntry;
  review: PostgameReview | null;
  rarityOf: (name: string) => string | undefined;
}> = ({ match, review, rarityOf }) => {
  if (match.augments.length === 0) {
    return <div className="empty-state">这局没有海克斯记录</div>;
  }
  const better = review?.betterAugments ?? [];
  return (
    <div className="timeline-list">
      {match.augments.map((name, i) => {
        const verdict = review?.augments.find((a) => a.name === name);
        const weak = verdict ? verdict.hexScore < 48 : false;
        const related = [
          ...(review?.links ?? []).filter((l) => l.includes(name)).map((l) => ({ ok: true, text: l })),
          ...(review?.conflicts ?? []).filter((l) => l.includes(name)).map((l) => ({ ok: false, text: l })),
        ];
        const isLast = i === match.augments.length - 1;
        return (
          <div key={`${name}-${i}`} className="t-round-row single">
            <div className={`t-node ${weak ? "missed" : ""}`}>R{i + 1}</div>
            <div className="choice-box picked" title={verdict?.note}>
              <div className="cb-top">
                <span className="cb-name">
                  <span className={`rarity-gem ${rarityClass(rarityOf(name))}`} />
                  <span>{name}</span>
                </span>
                <span className="cb-wr">{verdict && verdict.games > 0 ? pct(verdict.winRate) : "—"}</span>
              </div>
              <div className="cb-foot">
                <span style={{ color: verdict?.tierColor }}>
                  {verdict ? `${verdict.tierLabel} ${verdict.hexScore.toFixed(1)}` : review ? "暂无数据" : "加载中…"}
                </span>
                <span className="tag-picked">已选</span>
              </div>
            </div>
            <div className="choice-box note">
              {verdict ? (
                <>
                  <div className="cb-note">
                    {verdict.heroSpecific ? "本英雄" : "全局"}样本 {verdict.games.toLocaleString()} 场
                    {verdict.note ? ` · ${verdict.note}` : ""}
                  </div>
                  {related.map((r) => (
                    <div key={r.text} className={`cb-note ${r.ok ? "pos-text" : "neg-text"}`}>
                      {r.ok ? "联动" : "冲突"}：{r.text}
                    </div>
                  ))}
                  {isLast && better.length > 0 && (
                    <div className="cb-foot">
                      <span className="tag-better">★ 更优备选</span>
                      <span className="cb-note">{better.slice(0, 4).join("、")}</span>
                    </div>
                  )}
                </>
              ) : (
                <div className="cb-note muted">{review ? "这张海克斯不在数据集中" : "等待复盘数据…"}</div>
              )}
            </div>
          </div>
        );
      })}
    </div>
  );
};

/* ------------------------------------------------------------------------- */
/* 10-player full match scoreboard (己方 vs 敌方)                               */
/* ------------------------------------------------------------------------- */

const TenPlayerScoreboard: React.FC<{
  db: LoadedHexBoxDatabase;
  match: MatchHistoryEntry;
  onSelectHero: (heroName: string) => void;
}> = ({ db, match, onSelectHero }) => {
  const participants = match.participants ?? [];
  const myTeamId =
    match.teamId && match.teamId > 0
      ? match.teamId
      : participants.find((p) => p.isMe)?.teamId ?? 100;

  const allies = participants.filter((p) => p.teamId === myTeamId);
  const enemies = participants.filter((p) => p.teamId !== myTeamId);
  const maxDamage = Math.max(1, ...participants.map((p) => p.damage));

  const renderTeam = (title: string, rows: MatchParticipantSummary[], isAlly: boolean) => {
    if (rows.length === 0) return null;
    const totalKills = rows.reduce((s, p) => s + p.kills, 0);
    const totalDeaths = rows.reduce((s, p) => s + p.deaths, 0);
    const totalAssists = rows.reduce((s, p) => s + p.assists, 0);
    const totalDmg = rows.reduce((s, p) => s + p.damage, 0);
    const totalGold = rows.reduce((s, p) => s + (p.goldEarned ?? 0), 0);
    const teamWin = rows[0]?.win;
    const remake = isMatchRemake(match);

    return (
      <div className={`sb-team-block ${isAlly ? "ally" : "enemy"}`}>
        <div className="sb-team-head">
          <div className="row" style={{ gap: 8 }}>
            <span className={`sb-team-tag ${isAlly ? "ally" : "enemy"}`}>{title}</span>
            <span className={`m-res-pill ${remake ? "remake" : teamWin ? "win" : "loss"}`}>
              {remake ? "重开" : teamWin ? "胜利" : "失败"}
            </span>
          </div>
          <div className="sb-team-totals mono">
            <span>
              总击杀 {totalKills} / {totalDeaths} / {totalAssists}
            </span>
            <span>总伤害 {(totalDmg / 1000).toFixed(1)}k</span>
            {totalGold > 0 && <span>总经济 {(totalGold / 1000).toFixed(1)}k</span>}
          </div>
        </div>

        <div className="sb-table">
          {rows.map((p, idx) => {
            const ch = findChampion(db, p);
            const av = iconSources(ch?.id || p.championId, ch?.ddragon_key);
            const dmgBarPct = Math.max(4, Math.round((p.damage / maxDamage) * 100));
            return (
              <div key={`${p.puuid || p.championId}-${idx}`} className={`sb-row ${p.isMe ? "me" : ""}`}>
                <button
                  type="button"
                  className="sb-hero-cell"
                  onClick={() => onSelectHero(ch?.hero || p.heroName)}
                  title={`查看 ${p.heroName} 详情`}
                >
                  <img className="sb-avatar" src={av.src} onError={av.onError} alt={p.heroName} />
                  <div className="sb-ident">
                    <div className="sb-name-line">
                      <span className="sb-player-name">{p.summonerName || p.heroName}</span>
                      {p.isMe && <span className="sb-me-badge">你</span>}
                    </div>
                    <span className="sb-hero-sub">{p.heroName}</span>
                  </div>
                </button>

                <div className="sb-kda-cell mono">
                  <strong>
                    {p.kills} / {p.deaths} / {p.assists}
                  </strong>
                  <span>{p.killParticipation != null ? `参团 ${pct(p.killParticipation)}` : "—"}</span>
                </div>

                <div className="sb-dmg-cell">
                  <div className="sb-dmg-top mono">
                    <span>{p.damage.toLocaleString()}</span>
                    <span>{p.damageShare != null ? pct(p.damageShare) : "—"}</span>
                  </div>
                  <div className="sb-dmg-track">
                    <div className={`sb-dmg-fill ${isAlly ? "ally" : "enemy"}`} style={{ width: `${dmgBarPct}%` }} />
                  </div>
                  <div className="sb-dmg-sub mono">
                    承伤 {(p.damageTaken / 1000).toFixed(1)}k
                    {p.takenShare != null ? ` (${pct(p.takenShare)})` : ""}
                    {p.goldEarned ? ` · ${(p.goldEarned / 1000).toFixed(1)}k金` : ""}
                  </div>
                </div>

                <div className="sb-items-cell">
                  <div className="sb-items-row">
                    {(p.items ?? []).slice(0, 6).map((id, i) => (
                      <img
                        key={`${id}-${i}`}
                        src={getItemIconUrl(id)}
                        onError={imgFallback()}
                        alt={db.itemNames[String(id)] || String(id)}
                        title={db.itemNames[String(id)] || String(id)}
                      />
                    ))}
                  </div>
                  {p.augments && p.augments.length > 0 && (
                    <div className="sb-augs-row">
                      {p.augments.slice(0, 4).map((a) => (
                        <span key={a} className="sb-aug-chip" title={a}>
                          {a}
                        </span>
                      ))}
                    </div>
                  )}
                </div>

                <div className="sb-score-cell mono">
                  {typeof p.matchScore === "number" ? (
                    <span className={`sb-score-pill ${p.matchScore >= 75 ? "high" : p.matchScore < 50 ? "low" : ""}`}>
                      {p.matchScore.toFixed(1)}
                    </span>
                  ) : (
                    <span className="muted">—</span>
                  )}
                  {typeof p.hexScore === "number" && (
                    <span className="sb-hex-sub" title="已选海克斯数据集均分">
                      卡 {p.hexScore.toFixed(0)}
                    </span>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  return (
    <div className="glass-card" style={{ marginTop: 14 }}>
      <div className="gc-head">
        <div className="row" style={{ gap: 8 }}>
          <Users size={15} />
          <span className="gc-title">10 人对局明细</span>
        </div>
        <span className="gc-sub">
          局号 #{match.gameId} · {formatModeLabel(match.gameMode, match.queueId)} · 时长 {match.duration}
        </span>
      </div>
      <div className="sb-teams-stack">
        {renderTeam("己方阵营", allies, true)}
        {renderTeam("敌方阵营", enemies, false)}
      </div>
    </div>
  );
};

/* ------------------------------------------------------------------------- */
/* Career summary computed strictly from real fetched matches                 */
/* ------------------------------------------------------------------------- */

const CareerOverview: React.FC<{
  db: LoadedHexBoxDatabase;
  matches: MatchHistoryEntry[];
  onSelectHero: (heroName: string) => void;
}> = ({ db, matches, onSelectHero }) => {
  const effective = useMemo(() => matches.filter((m) => !isMatchRemake(m)), [matches]);

  const stats = useMemo(() => {
    const n = effective.length;
    if (n === 0) return null;
    const wins = effective.filter((m) => m.result === "WIN").length;
    const k = effective.reduce((s, m) => s + m.kills, 0);
    const d = effective.reduce((s, m) => s + m.deaths, 0);
    const a = effective.reduce((s, m) => s + m.assists, 0);
    const dmgShares = effective.map((m) => m.damageShare).filter((v): v is number => typeof v === "number");
    const kps = effective.map((m) => m.killParticipation).filter((v): v is number => typeof v === "number");
    const scores = effective.map((m) => m.matchScore).filter((v): v is number => typeof v === "number");
    const hexes = effective.map((m) => m.hexScore).filter((v): v is number => typeof v === "number");

    // Recent vs previous window trend
    const half = Math.min(10, Math.floor(n / 2));
    const recentSlice = half >= 3 ? effective.slice(0, half) : [];
    const prevSlice = half >= 3 ? effective.slice(half, half * 2) : [];
    const sliceWr = (arr: MatchHistoryEntry[]) =>
      arr.length ? arr.filter((m) => m.result === "WIN").length / arr.length : 0;
    const sliceKda = (arr: MatchHistoryEntry[]) => {
      const sk = arr.reduce((s, m) => s + m.kills, 0);
      const sd = arr.reduce((s, m) => s + m.deaths, 0);
      const sa = arr.reduce((s, m) => s + m.assists, 0);
      return (sk + sa) / Math.max(1, sd);
    };

    // Hero pool aggregation
    const heroMap = new Map<
      string,
      {
        championId: number;
        heroName: string;
        games: number;
        wins: number;
        k: number;
        d: number;
        a: number;
        dmgShares: number[];
        scores: number[];
      }
    >();
    for (const m of effective) {
      const cur = heroMap.get(m.heroName) ?? {
        championId: m.championId,
        heroName: m.heroName,
        games: 0,
        wins: 0,
        k: 0,
        d: 0,
        a: 0,
        dmgShares: [],
        scores: [],
      };
      cur.games += 1;
      if (m.result === "WIN") cur.wins += 1;
      cur.k += m.kills;
      cur.d += m.deaths;
      cur.a += m.assists;
      if (typeof m.damageShare === "number") cur.dmgShares.push(m.damageShare);
      if (typeof m.matchScore === "number") cur.scores.push(m.matchScore);
      heroMap.set(m.heroName, cur);
    }
    const heroPool = Array.from(heroMap.values()).sort((x, y) => y.games - x.games || y.wins - x.wins);

    // Personal records from real matches
    const bestDamage = [...effective].sort((x, y) => y.damage - x.damage)[0];
    const bestKda = [...effective].sort(
      (x, y) => (y.kills + y.assists) / Math.max(1, y.deaths) - (x.kills + x.assists) / Math.max(1, x.deaths)
    )[0];
    const bestScore = [...effective]
      .filter((m) => typeof m.matchScore === "number")
      .sort((x, y) => (y.matchScore ?? 0) - (x.matchScore ?? 0))[0];
    const bestHex = [...effective]
      .filter((m) => typeof m.hexScore === "number")
      .sort((x, y) => (y.hexScore ?? 0) - (x.hexScore ?? 0))[0];

    return {
      n,
      wins,
      winRate: wins / n,
      avgKda: (k + a) / Math.max(1, d),
      avgDmgShare: dmgShares.length ? dmgShares.reduce((s, v) => s + v, 0) / dmgShares.length : null,
      avgKp: kps.length ? kps.reduce((s, v) => s + v, 0) / kps.length : null,
      avgScore: scores.length ? scores.reduce((s, v) => s + v, 0) / scores.length : null,
      avgHex: hexes.length ? hexes.reduce((s, v) => s + v, 0) / hexes.length : null,
      trendWindow: half,
      wrDelta: recentSlice.length && prevSlice.length ? sliceWr(recentSlice) - sliceWr(prevSlice) : null,
      kdaDelta: recentSlice.length && prevSlice.length ? sliceKda(recentSlice) - sliceKda(prevSlice) : null,
      heroPool,
      records: { bestDamage, bestKda, bestScore, bestHex },
    };
  }, [effective]);

  if (!stats) {
    return <div className="empty-state">暂无有效对局可供统计</div>;
  }

  return (
    <div className="career-stack">
      <div className="stat-grid-4">
        <div className="glass-card tight">
          <span className="gc-sub">有效对局胜率</span>
          <div className="career-big-val mono">{pct(stats.winRate)}</div>
          <span className="gc-sub">
            {stats.wins}胜 {stats.n - stats.wins}负
            {stats.wrDelta != null && (
              <strong className={stats.wrDelta >= 0 ? "pos-text" : "neg-text"} style={{ marginLeft: 6 }}>
                近{stats.trendWindow}场 {signedPct(stats.wrDelta)}
              </strong>
            )}
          </span>
        </div>
        <div className="glass-card tight">
          <span className="gc-sub">平均 KDA</span>
          <div className="career-big-val mono">{stats.avgKda.toFixed(2)}</div>
          <span className="gc-sub">
            {stats.avgKp != null ? `场均参团 ${pct(stats.avgKp)}` : `统计 ${stats.n} 场`}
            {stats.kdaDelta != null && (
              <strong className={stats.kdaDelta >= 0 ? "pos-text" : "neg-text"} style={{ marginLeft: 6 }}>
                {stats.kdaDelta >= 0 ? "+" : ""}
                {stats.kdaDelta.toFixed(2)}
              </strong>
            )}
          </span>
        </div>
        <div className="glass-card tight">
          <span className="gc-sub">场均输出占比</span>
          <div className="career-big-val mono">{stats.avgDmgShare != null ? pct(stats.avgDmgShare) : "—"}</div>
          <span className="gc-sub">
            表现均分 {stats.avgScore != null ? stats.avgScore.toFixed(1) : "—"}
          </span>
        </div>
        <div className="glass-card tight">
          <span className="gc-sub">海克斯选卡均分</span>
          <div className="career-big-val mono accent">{stats.avgHex != null ? stats.avgHex.toFixed(1) : "—"}</div>
          <span className="gc-sub">基于已读取真实对局强化</span>
        </div>
      </div>

      <div className="grid-2col">
        <div className="glass-card">
          <div className="gc-head">
            <span className="gc-title">近期英雄池</span>
            <span className="gc-sub">共使用 {stats.heroPool.length} 位英雄</span>
          </div>
          <div className="career-hero-list">
            {stats.heroPool.slice(0, 12).map((h) => {
              const ch = findChampion(db, h);
              const av = iconSources(ch?.id || h.championId, ch?.ddragon_key);
              const wr = h.wins / h.games;
              const kda = (h.k + h.a) / Math.max(1, h.d);
              const dmgSh = h.dmgShares.length
                ? h.dmgShares.reduce((s, v) => s + v, 0) / h.dmgShares.length
                : null;
              return (
                <button
                  key={h.heroName}
                  type="button"
                  className="career-hero-row"
                  onClick={() => onSelectHero(ch?.hero || h.heroName)}
                >
                  <img className="sb-avatar" src={av.src} onError={av.onError} alt={h.heroName} />
                  <div className="career-hero-name">
                    <strong>{h.heroName}</strong>
                    <span className="mono">
                      {h.games}场 · {h.wins}胜{h.games - h.wins}负
                    </span>
                  </div>
                  <div className="career-hero-metrics mono">
                    <span className={wr >= 0.55 ? "pos-text" : wr < 0.45 ? "neg-text" : ""}>{pct(wr)}</span>
                    <span>KDA {kda.toFixed(2)}</span>
                    {dmgSh != null && <span>输出 {pct(dmgSh)}</span>}
                  </div>
                </button>
              );
            })}
          </div>
        </div>

        <div className="glass-card">
          <div className="gc-head">
            <div className="row" style={{ gap: 6 }}>
              <Trophy size={15} />
              <span className="gc-title">近期高光记录</span>
            </div>
            <span className="gc-sub">来自已拉取真实战绩</span>
          </div>
          <div className="career-records-list">
            {stats.records.bestDamage && (
              <div className="career-rec-item">
                <span className="career-rec-lbl">最高对英雄伤害</span>
                <strong className="mono">{stats.records.bestDamage.damage.toLocaleString()}</strong>
                <span className="gc-sub">
                  {stats.records.bestDamage.heroName} · {stats.records.bestDamage.kda}
                </span>
              </div>
            )}
            {stats.records.bestKda && (
              <div className="career-rec-item">
                <span className="career-rec-lbl">最高 KDA 单场</span>
                <strong className="mono">{stats.records.bestKda.kda}</strong>
                <span className="gc-sub">
                  {stats.records.bestKda.heroName} · {stats.records.bestKda.duration}
                </span>
              </div>
            )}
            {stats.records.bestScore && (
              <div className="career-rec-item">
                <span className="career-rec-lbl">最高对局表现分</span>
                <strong className="mono">{stats.records.bestScore.matchScore?.toFixed(1)}</strong>
                <span className="gc-sub">
                  {stats.records.bestScore.heroName} · 输出{" "}
                  {stats.records.bestScore.damageShare != null ? pct(stats.records.bestScore.damageShare) : "—"}
                </span>
              </div>
            )}
            {stats.records.bestHex && (
              <div className="career-rec-item">
                <span className="career-rec-lbl">最高海克斯选卡均分</span>
                <strong className="mono accent">{stats.records.bestHex.hexScore?.toFixed(1)}</strong>
                <span className="gc-sub">
                  {stats.records.bestHex.heroName} · {stats.records.bestHex.augments.slice(0, 3).join(" / ")}
                </span>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
