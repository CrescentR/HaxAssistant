import React, { useEffect, useMemo, useState } from "react";
import {
  Activity,
  AlertTriangle,
  Award,
  Crosshair,
  Eye,
  Flame,
  RefreshCw,
  Shield,
  Sparkles,
  Swords,
  Users,
  Zap,
} from "lucide-react";
import {
  analyzeEnemyCounter,
  evaluate5v5Lineup,
  evaluateAugmentOffer,
  type LoadedHexBoxDatabase,
} from "../api/dataService";
import {
  isTauriRuntime,
  tauriApplyArurfRunePage,
  tauriApplySummonerSpells,
  tauriBenchSwap,
  tauriCancelBenchGrab,
  tauriGetArurfRecommendation,
  tauriGetAugmentOfferStats,
  tauriGetBenchGrabStatus,
  tauriGetGamePlayers,
  tauriGetIntelCacheStatus,
  tauriGetSummonerSpellSnapshot,
  tauriGrabBenchChampion,
  tauriRefreshGamePlayerIntel,
  tauriRunOcrPreset,
  tauriSetAugmentStage,
  tauriSetManualAugmentOverride,
  tauriSetManualAugmentSelection,
  tauriSyncItemSetToClient,
} from "../api/tauriBridge";
import type {
  AppSettings,
  ArurfRecommendation,
  AugmentOfferStatsReport,
  BenchGrabStatus,
  ChampionSummary,
  GamePlayerIntel,
  IntelCacheStatus,
  LcuStatus,
  OverlayStatePayload,
  SummonerSpellSnapshot,
} from "../types/hexbox";
import {
  compactCount,
  formatLift,
  getItemIconUrl,
  getRowTierMeta,
  getTierMeta,
  iconSources,
  imgFallback,
  INSUFFICIENT_TIER,
  pct,
  signedPct,
} from "../utils/hexScore";
import { PersonalHistoryView } from "./PersonalHistoryView";

interface Props {
  db: LoadedHexBoxDatabase;
  settings?: AppSettings;
  lcuStatus?: LcuStatus;
  liveOverlayState?: OverlayStatePayload | null;
  onOpenHeroRecommend: (heroName: string) => void;
  onOpenOverlayPreview: (overlayKind: string) => void;
}

type Phase = "ChampSelect" | "InProgress" | "PostgameReview";

function formatOcrStatus(status: string, ocrMs?: number | null): string {
  const trimmed = status.trim();
  if (typeof ocrMs !== "number" || !Number.isFinite(ocrMs) || ocrMs <= 0) return trimmed;
  const suffix = ` · ${ocrMs.toFixed(1)}ms`;
  return trimmed.endsWith(suffix) ? trimmed : `${trimmed}${suffix}`;
}

const findChampion = (db: LoadedHexBoxDatabase, name: string): ChampionSummary | undefined =>
  db.champions.find((c) => c.hero === name || c.full_name === name || c.search_terms?.includes(name));

const HeroIcon: React.FC<{ ch?: ChampionSummary; className?: string }> = ({ ch, className = "hero-avatar-sm" }) => {
  const icon = ch ? iconSources(ch.id, ch.ddragon_key) : { src: "/app-logo.png", onError: undefined };
  return <img className={`icon-img ${className}`} src={icon.src} onError={icon.onError} alt="" loading="lazy" />;
};

export const OngoingWorkspace: React.FC<Props> = ({
  db,
  settings,
  lcuStatus,
  liveOverlayState,
  onOpenHeroRecommend,
  onOpenOverlayPreview,
}) => {
  const [phase, setPhase] = useState<Phase>("ChampSelect");
  const [selectedHero, setSelectedHero] = useState("");
  const [stage, setStage] = useState(1);
  const [confirmedAugments, setConfirmedAugments] = useState<string[]>([]);
  const [candidateOffer, setCandidateOffer] = useState<string[]>([]);
  const [allyTeam, setAllyTeam] = useState<string[]>([]);
  const [enemyTeam, setEnemyTeam] = useState<string[]>([]);
  const [benchPool, setBenchPool] = useState<string[]>([]);
  const [autoGrabIds, setAutoGrabIds] = useState<string[]>([]);
  const [benchGrabStatus, setBenchGrabStatus] = useState<BenchGrabStatus | null>(null);
  const [spellSnapshot, setSpellSnapshot] = useState<SummonerSpellSnapshot | null>(null);
  const [arurfRec, setArurfRec] = useState<ArurfRecommendation | null>(null);
  const [clientActionMsg, setClientActionMsg] = useState("");
  const [liveIntel, setLiveIntel] = useState<GamePlayerIntel[]>([]);
  const [intelCache, setIntelCache] = useState<IntelCacheStatus | null>(null);
  const [intelLoading, setIntelLoading] = useState(false);
  const [offerStats, setOfferStats] = useState<AugmentOfferStatsReport | null>(null);
  const [ocrStatus, setOcrStatus] = useState("等待英雄联盟客户端");
  const [ocrRunning, setOcrRunning] = useState(false);

  const heroObj = useMemo(() => db.champions.find((c) => c.hero === selectedHero), [db.champions, selectedHero]);
  const formulaBuild = useMemo(
    () => db.formulaItemsByHero[selectedHero] || db.formulaItemsByHero[heroObj?.id || ""],
    [db.formulaItemsByHero, selectedHero, heroObj]
  );
  const skillOrder = useMemo(() => db.skillOrdersByHeroId[heroObj?.id || ""], [db.skillOrdersByHeroId, heroObj]);

  const evaluatedCards = useMemo(
    () =>
      evaluateAugmentOffer(
        db,
        selectedHero,
        candidateOffer,
        stage,
        confirmedAugments,
        settings?.augment_value_mode || "balanced"
      ),
    [db, selectedHero, candidateOffer, stage, confirmedAugments, settings?.augment_value_mode]
  );
  const enemyCounter = useMemo(() => analyzeEnemyCounter(db, selectedHero, enemyTeam), [db, selectedHero, enemyTeam]);
  const lineupPrediction = useMemo(
    () => evaluate5v5Lineup(db, allyTeam, enemyTeam, benchPool, selectedHero),
    [db, allyTeam, enemyTeam, benchPool, selectedHero]
  );

  const connected = Boolean(lcuStatus?.connected || liveOverlayState?.lcu.connected);
  const liveGameReady = liveOverlayState?.liveGameReady === true;
  const gameflow = liveOverlayState?.phase || lcuStatus?.phase;
  useEffect(() => {
    if (gameflow === "ChampSelect") setPhase("ChampSelect");
    else if (gameflow === "InProgress" || gameflow === "Reconnect") setPhase("InProgress");
    else if (gameflow === "EndOfGame" || gameflow === "PreEndOfGame") setPhase("PostgameReview");
  }, [gameflow]);

  useEffect(() => {
    if (!liveOverlayState) return;
    setSelectedHero(liveOverlayState.heroName);
    setStage(liveOverlayState.stage);
    setConfirmedAugments(liveOverlayState.confirmedAugments);
    setCandidateOffer(liveOverlayState.candidateAugments);
    setAllyTeam(liveOverlayState.allyTeam);
    setEnemyTeam(liveOverlayState.enemyTeam);
    setBenchPool(liveOverlayState.benchPool);
    if (liveOverlayState.ocrStatus) {
      setOcrStatus(formatOcrStatus(liveOverlayState.ocrStatus, liveOverlayState.ocrMs));
    } else {
      setOcrStatus(
        liveOverlayState.liveGameReady
          ? "实时 OCR 等待三选一界面"
          : liveOverlayState.lcu.connected
            ? "客户端已连接 · 等待进入对局"
            : liveOverlayState.lcu.client_running
              ? "已检测到英雄联盟 · 等待客户端连接"
              : "等待英雄联盟客户端"
      );
    }
  }, [liveOverlayState]);

  const handleTriggerLiveOcr = async () => {
    setOcrRunning(true);
    setOcrStatus("正在识别 3 张海克斯卡片…");
    try {
      const presetKey = settings?.selected_preset_key || "1920x1080@100";
      const data = await tauriRunOcrPreset(presetKey);
      if (!data) {
        setOcrStatus("浏览器预览模式无法调用 OCR，请在桌面端使用");
        return;
      }
      const list = (data.ocr_matches ?? data.result) as Array<{ match_name?: string }> | undefined;
      if (data.status === "ok" && Array.isArray(list)) {
        const names = list
          .map((r) => r.match_name)
          .filter((n): n is string => typeof n === "string" && n.length > 0);
        if (names.length === 3 || names.length === 4) {
          setPhase("InProgress");
          onOpenOverlayPreview("augment");
        }
        const timings = data.timings as { ocr_ms?: number; total_ms?: number } | undefined;
        const ocrMsText = typeof timings?.ocr_ms === "number" ? timings.ocr_ms.toFixed(1) : "0.0";
        const totalMsText = typeof timings?.total_ms === "number" ? timings.total_ms.toFixed(1) : "0.0";
        setOcrStatus(
          names.length === 3 || names.length === 4
            ? `实时识别：${names.join(" / ")} · 推理 ${ocrMsText}ms，合计 ${totalMsText}ms`
            : "未识别到完整的海克斯选卡界面，请让游戏保持前台"
        );
      } else {
        setOcrStatus(
          data.status === "skipped" ? "等待真实对局和可见的游戏窗口" : `OCR 返回异常：${String(data.error ?? "未知错误")}`
        );
      }
    } catch (err) {
      setOcrStatus(`OCR 调用失败：${String(err)}`);
    } finally {
      setOcrRunning(false);
    }
  };

  const handleSwapBench = (benchHero: string) => {
    setBenchPool((prev) => prev.map((h) => (h === benchHero ? selectedHero : h)));
    setAllyTeam((prev) => prev.map((h) => (h === selectedHero ? benchHero : h)));
    setSelectedHero(benchHero);
    if (isTauriRuntime() && lcuStatus?.connected && lcuStatus.phase === "ChampSelect") {
      const champId = Number(db.champions.find((c) => c.hero === benchHero)?.id);
      if (Number.isFinite(champId) && champId > 0) tauriBenchSwap(champId).catch(() => {});
    }
  };

  const toggleAutoGrab = async (heroName: string) => {
    const exists = autoGrabIds.includes(heroName);
    setAutoGrabIds((prev) => (prev.includes(heroName) ? prev.filter((x) => x !== heroName) : [...prev, heroName]));
    if (!isTauriRuntime()) return;
    if (exists) {
      const st = await tauriCancelBenchGrab().catch(() => null);
      if (st) setBenchGrabStatus(st);
    } else {
      const champId = Number(db.champions.find((c) => c.hero === heroName)?.id);
      if (Number.isFinite(champId) && champId > 0) {
        const st = await tauriGrabBenchChampion(champId).catch(() => null);
        if (st) setBenchGrabStatus(st);
      }
    }
  };

  const handleCancelBenchGrab = async () => {
    setAutoGrabIds([]);
    if (!isTauriRuntime()) {
      setBenchGrabStatus({ active: false, targetChampionId: null, targetHeroName: null, statusText: "已取消本局自动秒抢" });
      return;
    }
    const st = await tauriCancelBenchGrab().catch(() => null);
    if (st) setBenchGrabStatus(st);
  };

  useEffect(() => {
    if (!isTauriRuntime()) return;
    tauriGetBenchGrabStatus().then((st) => st && setBenchGrabStatus(st)).catch(() => {});
    tauriGetSummonerSpellSnapshot().then((sp) => sp && setSpellSnapshot(sp)).catch(() => {});
    tauriGetAugmentOfferStats(8).then((r) => r && setOfferStats(r)).catch(() => {});
    tauriGetIntelCacheStatus().then((c) => c && setIntelCache(c)).catch(() => {});
  }, [selectedHero, phase]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    tauriGetArurfRecommendation(selectedHero)
      .then((recommendation) => {
        if (active && recommendation) setArurfRec(recommendation);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [db, selectedHero, phase]);

  const handleApplySpells = async () => {
    if (!isTauriRuntime()) {
      setClientActionMsg("浏览器预览模式：在桌面端选人阶段可一键应用推荐召唤师技能。");
      return;
    }
    try {
      const updated = await tauriApplySummonerSpells();
      if (updated) {
        setSpellSnapshot(updated);
        setClientActionMsg(
          `已应用召唤师技能：${updated.recommendedSpell1Name} + ${updated.recommendedSpell2Name}（闪现 ${updated.flashSlot} 键）`
        );
      }
    } catch (err) {
      setClientActionMsg(`应用召唤师技能失败：${String(err)}`);
    }
  };

  const handleSyncItemSet = async () => {
    if (!isTauriRuntime()) {
      setClientActionMsg("浏览器预览模式：在桌面端连接客户端后可一键同步装备方案。");
      return;
    }
    try {
      const res = await tauriSyncItemSetToClient(selectedHero);
      if (res) setClientActionMsg(res.message);
    } catch (err) {
      setClientActionMsg(`同步装备方案失败：${String(err)}`);
    }
  };

  const handleApplyArurfRunes = async () => {
    if (!isTauriRuntime()) {
      setClientActionMsg("浏览器预览模式：在桌面端连接客户端后可一键写入无限火力符文页。");
      return;
    }
    try {
      const page = await tauriApplyArurfRunePage(selectedHero);
      if (page) setClientActionMsg(`已写入客户端符文页：${page.name}（基石：${page.keystoneName}）`);
    } catch (err) {
      setClientActionMsg(`写入符文页失败：${String(err)}`);
    }
  };

  const handleRefreshIntel = async (force = true) => {
    if (!isTauriRuntime()) {
      setClientActionMsg("浏览器预览模式：进入对局后可拉取 10 人 SGP/LCU 战绩情报。");
      return;
    }
    setIntelLoading(true);
    try {
      const players = force ? await tauriRefreshGamePlayerIntel() : await tauriGetGamePlayers();
      if (players) setLiveIntel(players);
      const cache = await tauriGetIntelCacheStatus();
      if (cache) setIntelCache(cache);
    } catch {
      // keep the previous roster
    } finally {
      setIntelLoading(false);
    }
  };

  const heroTier = heroObj ? getRowTierMeta(heroObj.hex_score, heroObj.games) : null;

  return (
    <>
      {/* Status hero */}
      <div className="glass-card status-hero">
        <div className="status-left">
          <div className="status-orb">
            <Activity size={20} />
          </div>
          <div style={{ minWidth: 0 }}>
            <div className="status-title row" style={{ gap: 10 }}>
              对局工作台
              <span className="tag mono">
                <span className={`pulse-dot ${connected ? "on" : ""}`} /> {connected ? "客户端已连接" : "未连接"}
              </span>
            </div>
            <div className="status-sub">
              Patch {db.patch}（{db.reportDate}）· {ocrStatus}
            </div>
          </div>
        </div>
        <div className="status-actions">
          <select
            className="hex-select"
            value={selectedHero}
            disabled={isTauriRuntime()}
            onChange={(e) => {
              const next = e.target.value;
              setAllyTeam((prev) => prev.map((h) => (h === selectedHero ? next : h)));
              setSelectedHero(next);
            }}
          >
            <option value="">{connected ? "等待客户端提供本局英雄" : "英雄联盟未连接"}</option>
            {selectedHero && !heroObj && <option value={selectedHero}>{selectedHero}</option>}
            {db.champions.map((c) => (
              <option key={c.id} value={c.hero}>
                {c.hero} · {pct(c.win_rate)}
              </option>
            ))}
          </select>
          <button className="btn primary" onClick={handleTriggerLiveOcr} disabled={ocrRunning || !liveGameReady}>
            <RefreshCw size={14} className={ocrRunning ? "spin" : ""} /> 识别三选一 ({settings?.augment_hotkey || "F8"})
          </button>
        </div>
      </div>

      <div className="row" style={{ justifyContent: "space-between" }}>
        <div className="segmented" role="tablist" aria-label="对局阶段">
          {(
            [
              ["ChampSelect", "选人阶段", <Users size={13} key="u" />],
              ["InProgress", "局内进行中", <Sparkles size={13} key="s" />],
              ["PostgameReview", "赛后复盘", <Award size={13} key="a" />],
            ] as const
          ).map(([key, label, icon]) => (
            <button
              key={key}
              role="tab"
              aria-selected={phase === key}
              className={`seg-btn ${phase === key ? "active" : ""}`}
              onClick={() => setPhase(key)}
              style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
            >
              {icon}
              {label}
            </button>
          ))}
        </div>
        {clientActionMsg && <span className="tag warn">{clientActionMsg}</span>}
      </div>

      {/* Lineup win estimate */}
      {phase !== "PostgameReview" && allyTeam.length > 0 && enemyTeam.length > 0 && (
        <div className="glass-card tight">
          <div className="gc-head">
            <span className="gc-title">
              <Swords size={15} className="gold-text" /> 5v5 阵容胜率估算
            </span>
            <button className="btn ghost sm" onClick={() => onOpenOverlayPreview("champ-select")}>
              <Eye size={13} /> 选人悬浮窗
            </button>
          </div>
          <div className="win-bar">
            <div className="ally" style={{ width: `${(lineupPrediction.adjustedWin * 100).toFixed(1)}%` }}>
              我方 {pct(lineupPrediction.adjustedWin)}
            </div>
            <div className="enemy">敌方 {pct(1 - lineupPrediction.adjustedWin)}</div>
          </div>
          <div className="row">
            {lineupPrediction.notes.map((n, i) => (
              <span key={i} className="tag">
                {n}
              </span>
            ))}
          </div>
        </div>
      )}

      {/* PHASE 1: CHAMP SELECT */}
      {phase === "ChampSelect" && (
        <div className="grid-2col">
          <div className="glass-card">
            <div className="gc-head">
              <span className="gc-title">
                <Zap size={15} className="gold-text" /> 替补席换人与秒抢
              </span>
              <div className="row">
                <span className={`tag ${benchGrabStatus?.active ? "warn" : ""}`}>
                  {benchGrabStatus?.active
                    ? `秒抢待命：${benchGrabStatus.targetHeroName || benchGrabStatus.targetChampionId}`
                    : "未预订秒抢"}
                </span>
                <button className="btn ghost sm" onClick={handleCancelBenchGrab}>
                  取消本局自动抢
                </button>
              </div>
            </div>
            {benchGrabStatus?.statusText && <div className="card-sub">{benchGrabStatus.statusText}</div>}
            <p className="card-desc">
              「立即换入」从替补席换英雄；「预订秒抢」会在队友放下该英雄时自动抢入。换入增益按英雄胜率估算。
            </p>
            {lineupPrediction.benchSuggestions.length === 0 ? (
              <div className="empty-state">选人阶段替补席出现英雄后显示</div>
            ) : (
              <div className="bench-grid">
                {lineupPrediction.benchSuggestions.map((b) => {
                  const isBooked = autoGrabIds.includes(b.heroName);
                  const ch = db.champions.find((c) => c.id === b.heroId);
                  return (
                    <div key={b.heroName} className={`bench-item-card ${isBooked ? "booked" : ""}`}>
                      <HeroIcon ch={ch} className="hero-avatar-md" />
                      <div style={{ minWidth: 0 }}>
                        <div className="bench-name-row">
                          <strong>{b.heroName}</strong>
                          <span className="tier-pill" style={{ background: `${b.hexColor}22`, color: b.hexColor }}>
                            {b.hexLabel}
                            {b.hexScore ? ` ${b.hexScore.toFixed(0)}` : ""}
                          </span>
                        </div>
                        <div className="bench-sub">
                          胜率 {b.heroWinRate ? pct(b.heroWinRate) : "—"} ·{" "}
                          <span className={b.gain >= 0 ? "pos-text" : "neg-text"}>换入 {signedPct(b.gain)}</span>
                        </div>
                      </div>
                      <div className="bench-btns">
                        <button className="btn primary sm" onClick={() => handleSwapBench(b.heroName)}>
                          立即换入
                        </button>
                        <button className={`btn sm ${isBooked ? "gold" : "ghost"}`} onClick={() => toggleAutoGrab(b.heroName)}>
                          {isBooked ? "已预订" : "预订秒抢"}
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          <div className="glass-card">
            <div className="gc-head">
              <span className="gc-title">
                <Shield size={15} className="gold-text" /> 当前英雄与一键配置
              </span>
              {selectedHero && (
                <button className="btn ghost sm" onClick={() => onOpenHeroRecommend(selectedHero)}>
                  深度构筑 →
                </button>
              )}
            </div>
            {heroObj && heroTier ? (
              <>
                <div className="mini-hero">
                  <HeroIcon ch={heroObj} className="hero-avatar-lg" />
                  <div style={{ minWidth: 0 }}>
                    <h4>
                      {heroObj.hero}
                      <span className="tier-pill" style={{ background: heroTier.bg, color: heroTier.color }}>
                        {heroTier.label}
                        {heroTier.tier !== "insufficient" ? ` ${heroObj.hex_score.toFixed(1)}` : ""}
                      </span>
                    </h4>
                    <div className="kpi-strip" style={{ marginTop: 4 }}>
                      <span>
                        胜率 <strong>{pct(heroObj.win_rate)}</strong>
                      </span>
                      <span>
                        登场 <strong>{pct(heroObj.pick_rate)}</strong>
                      </span>
                      <span>
                        <strong>{compactCount(heroObj.games)}</strong>场
                      </span>
                    </div>
                  </div>
                </div>
                {skillOrder && (
                  <div className="skill-pill-row">
                    <span style={{ fontSize: 12, fontWeight: 600 }}>技能加点</span>
                    <div className="skill-keys">
                      <span className="kcap main">{skillOrder.order[0]}</span>›<span className="kcap">{skillOrder.order[1]}</span>
                      <span>胜率 {pct(skillOrder.win_rate)}</span>
                    </div>
                  </div>
                )}
                {formulaBuild && (
                  <div className="item-flow">
                    {formulaBuild.coreItems.map((it, i) => (
                      <span key={`co-${i}`} className="item-chip core" title={it.name}>
                        <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" />
                        <span>{it.name}</span>
                      </span>
                    ))}
                  </div>
                )}
              </>
            ) : (
              <div className="empty-state">{connected ? "等待客户端提供本局英雄" : "连接英雄联盟客户端后显示"}</div>
            )}
            <div className="row">
              <button className="btn primary sm" onClick={handleApplySpells}>
                应用召唤师技能
                {spellSnapshot ? `（${spellSnapshot.recommendedSpell1Name}+${spellSnapshot.recommendedSpell2Name}）` : ""}
              </button>
              <button className="btn ghost sm" onClick={handleSyncItemSet} disabled={!selectedHero}>
                同步装备方案到客户端
              </button>
              <button className="btn ghost sm" onClick={handleApplyArurfRunes} disabled={!selectedHero}>
                写入无限火力符文{arurfRec ? `（${arurfRec.runePage.keystoneName}）` : ""}
              </button>
            </div>
            {arurfRec && (
              <div className="card-sub">
                无限火力：{arurfRec.roleTag} · {arurfRec.runePage.primaryName} / {arurfRec.runePage.subName} · 召唤师技能{" "}
                {arurfRec.spellNames.join(" + ")}
              </div>
            )}
          </div>
        </div>
      )}

      {/* PHASE 2: IN GAME */}
      {phase === "InProgress" && (
        <>
          <div className="glass-card">
            <div className="gc-head">
              <span className="gc-title">
                <Sparkles size={15} className="gold-text" /> 海克斯三选一评分
              </span>
              <div className="row">
                <div className="stage-selector">
                  {[1, 2, 3, 4].map((s) => (
                    <button
                      key={s}
                      className={`stage-btn ${stage === s ? "active" : ""}`}
                      disabled={!liveGameReady}
                      onClick={() => tauriSetAugmentStage(s).catch((err) => setOcrStatus(String(err)))}
                    >
                      R{s}
                    </button>
                  ))}
                </div>
                <button
                  className="btn ghost sm"
                  onClick={() => onOpenOverlayPreview("augment")}
                  disabled={!liveGameReady || (candidateOffer.length !== 3 && candidateOffer.length !== 4)}
                >
                  <Eye size={13} /> 强化悬浮窗
                </button>
              </div>
            </div>

            <div className="row">
              <span className="sim-label">本局已选：</span>
              {confirmedAugments.length === 0 && <span className="muted">还没有记录</span>}
              {confirmedAugments.map((ca) => (
                <span key={ca} className="chip-x">
                  {ca}
                  <button
                    aria-label={`移除 ${ca}`}
                    onClick={() => {
                      const next = confirmedAugments.filter((x) => x !== ca);
                      setConfirmedAugments(next);
                      tauriSetManualAugmentSelection(next).catch(() => {});
                    }}
                  >
                    ×
                  </button>
                </span>
              ))}
              <select
                className="hex-select sm"
                value=""
                disabled={!liveGameReady}
                onChange={(e) => {
                  const name = e.target.value;
                  if (name && !confirmedAugments.includes(name)) {
                    const next = [...confirmedAugments, name];
                    setConfirmedAugments(next);
                    tauriSetManualAugmentSelection(next)
                      .then(() => tauriGetAugmentOfferStats(8).then((r) => r && setOfferStats(r)))
                      .catch(() => {});
                  }
                }}
              >
                <option value="">+ 记录已选海克斯…</option>
                {db.augments.map((a) => (
                  <option key={a.id} value={a.augment_name}>
                    {a.augment_name}（{a.rarity}）
                  </option>
                ))}
              </select>
            </div>

            {evaluatedCards.length === 0 ? (
              <div className="empty-state">
                {liveGameReady ? "游戏出现三选一时自动识别，也可以按快捷键手动识别" : "进入对局后显示三选一评分"}
              </div>
            ) : (
              <div className="augment-3cards-grid">
                {evaluatedCards.map((card, idx) => {
                  const noData = card.hex_tier === "insufficient";
                  return (
                    <div
                      key={card.slot}
                      className={`augment-eval-card ${card.is_best ? "best-choice" : ""} ${card.conflict_note ? "conflict-choice" : ""}`}
                    >
                      <div className="aug-card-top">
                        <select
                          className="hex-select xs"
                          value={card.augment_name}
                          title="识别错了？改成正确的海克斯"
                          onChange={(e) => {
                            const next = [...candidateOffer];
                            next[idx] = e.target.value;
                            setCandidateOffer(next);
                            tauriSetManualAugmentOverride(idx + 1, e.target.value).catch(() => {});
                          }}
                        >
                          {!db.augments.some((a) => a.augment_name === card.augment_name) && (
                            <option value={card.augment_name}>{card.augment_name}</option>
                          )}
                          {db.augments.map((a) => (
                            <option key={a.id} value={a.augment_name}>
                              {a.augment_name}
                            </option>
                          ))}
                        </select>
                        {card.is_best && <span className="best-badge">✦ 首选推荐</span>}
                      </div>
                      <div className="aug-verdict-row">
                        <div style={{ minWidth: 0 }}>
                          <div className="aug-title">{card.augment_name}</div>
                          <span className="tag">{card.rarity || "未知品阶"}</span>
                        </div>
                        <div style={{ textAlign: "right" }}>
                          <div className="big-score" style={{ color: card.hex_tier_color }}>
                            {noData ? "—" : card.hex_score.toFixed(1)}
                          </div>
                          <div className="gc-sub">{card.hex_label}</div>
                        </div>
                      </div>
                      <div className="stat-grid-3">
                        <div className="stat-cell">
                          <span className="stat-lbl">搭配胜率</span>
                          <span className="stat-val" style={{ fontSize: 15 }}>
                            {card.sample_size > 0 ? pct(card.win_rate) : "—"}
                          </span>
                        </div>
                        <div className="stat-cell">
                          <span className="stat-lbl">比英雄平均</span>
                          <span
                            className={`stat-val ${card.delta_win_rate >= 0 ? "pos-text" : "neg-text"}`}
                            style={{ fontSize: 15 }}
                          >
                            {noData ? "—" : signedPct(card.delta_win_rate)}
                          </span>
                        </div>
                        <div className="stat-cell">
                          <span className="stat-lbl">样本</span>
                          <span className="stat-val" style={{ fontSize: 15 }}>
                            {compactCount(card.sample_size)}
                          </span>
                        </div>
                      </div>
                      <div className="reason-line">{card.reason}</div>
                      {card.synergy_note && (
                        <div className="alert-box ok">
                          <Flame size={13} /> {card.synergy_note}
                        </div>
                      )}
                      {card.conflict_note && (
                        <div className="alert-box warn">
                          <AlertTriangle size={13} /> {card.conflict_note}
                        </div>
                      )}
                      {card.top_items.length > 0 && (
                        <div className="row" style={{ gap: 6 }}>
                          <span className="gc-sub">常见装备</span>
                          <span className="mini-items">
                            {card.top_items.map((it) => (
                              <img
                                key={String(it.item_id)}
                                src={getItemIconUrl(it.item_id)}
                                onError={imgFallback()}
                                alt={it.item_name}
                                title={`${it.item_name} · ${pct(it.win_rate)} · 平均第 ${it.average_index.toFixed(1)} 件`}
                              />
                            ))}
                          </span>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}

            {offerStats && offerStats.totalOffers > 0 && (
              <div className="kpi-strip">
                <span>
                  本机识别 <strong>{offerStats.totalOffers}</strong> 次 · 已选 <strong>{offerStats.totalPicks}</strong> 次
                </span>
                {offerStats.topOffered.slice(0, 5).map((entry) => (
                  <span key={entry.augmentName}>
                    {entry.augmentName} {entry.offered}/{entry.picked}
                  </span>
                ))}
              </div>
            )}
          </div>

          <div className="grid-2col">
            <div className="glass-card">
              <div className="gc-head">
                <span className="gc-title">
                  <Crosshair size={15} className="gold-text" /> 针对敌方阵容出装
                </span>
                <button className="btn ghost sm" onClick={() => onOpenOverlayPreview("item")}>
                  <Eye size={13} /> 出装悬浮窗 ({settings?.item_overlay_hotkey || "F7"})
                </button>
              </div>
              {enemyCounter.state === "waiting" ? (
                <div className="empty-state">识别到敌方阵容后给出针对装</div>
              ) : (
                <>
                  <div className="stack" style={{ gap: 6 }}>
                    <div className="kpi-strip">
                      <span>
                        物理 <strong>{pct(enemyCounter.physicalShare, 0)}</strong>
                      </span>
                      <span>
                        魔法 <strong>{pct(enemyCounter.magicShare, 0)}</strong>
                      </span>
                      <span>
                        真实 <strong>{pct(enemyCounter.trueShare, 0)}</strong>
                      </span>
                      <span className="accent">
                        {enemyCounter.lean === "physical" ? "偏物理" : enemyCounter.lean === "magic" ? "偏魔法" : "均衡"}
                      </span>
                    </div>
                    <div className="dmg-track">
                      <div className="dmg-seg phys" style={{ width: `${enemyCounter.physicalShare * 100}%` }} />
                      <div className="dmg-seg magic" style={{ width: `${enemyCounter.magicShare * 100}%` }} />
                      <div className="dmg-seg true-dmg" style={{ width: `${enemyCounter.trueShare * 100}%` }} />
                    </div>
                  </div>
                  {[
                    enemyCounter.antiHeal && { tag: "重伤", s: enemyCounter.antiHeal, cls: "antiheal" },
                    enemyCounter.boots && { tag: "鞋子", s: enemyCounter.boots, cls: "" },
                    ...enemyCounter.defensiveItems.map((d) => ({ tag: "针对", s: d, cls: "" })),
                  ]
                    .filter((x): x is { tag: string; s: (typeof enemyCounter.defensiveItems)[number]; cls: string } => !!x)
                    .map(({ tag, s, cls }) => (
                      <div key={`${tag}-${s.itemId}`} className={`counter-row ${cls}`}>
                        <img src={getItemIconUrl(s.itemId)} onError={imgFallback()} alt="" />
                        <div style={{ minWidth: 0 }}>
                          <div className="counter-title">
                            【{tag}】{s.itemName}{" "}
                            <span className={s.lift >= 0 ? "pos-text" : "neg-text"}>{formatLift(s.lift)}</span>
                          </div>
                          <div className="counter-reason">{s.reason}</div>
                        </div>
                      </div>
                    ))}
                  {!enemyCounter.antiHeal && !enemyCounter.boots && enemyCounter.defensiveItems.length === 0 && (
                    <div className="empty-state">敌方阵容没有明显偏向，按常规出装即可</div>
                  )}
                </>
              )}
            </div>

            <div className="glass-card">
              <div className="gc-head">
                <span className="gc-title">
                  <Activity size={15} className="gold-text" /> 本局十人情报
                </span>
                <div className="row">
                  {intelCache && (
                    <span className="tag">
                      缓存 {intelCache.cachedPlayers} 人 · {intelCache.sgpEnabled ? "SGP" : "LCU"}
                    </span>
                  )}
                  <button className="btn ghost sm" onClick={() => handleRefreshIntel(true)} disabled={intelLoading}>
                    <RefreshCw size={13} className={intelLoading ? "spin" : ""} /> {intelLoading ? "拉取中…" : "刷新"}
                  </button>
                  <button className="btn ghost sm" onClick={() => onOpenOverlayPreview("player-scores")}>
                    <Eye size={13} />
                  </button>
                </div>
              </div>

              {liveIntel.length > 0 ? (
                <div className="roster-dual">
                  {(["ORDER", "CHAOS"] as const).map((side) => {
                    const list = liveIntel.filter((p) => p.team === side);
                    return (
                      <div key={side}>
                        <div className={`roster-col-title ${side === "ORDER" ? "ally" : "enemy"}`}>
                          {side === "ORDER" ? "蓝方" : "红方"} · {list.length} 人
                        </div>
                        {list.map((p, idx) => {
                          const ch = findChampion(db, p.championName);
                          const tier = p.avgHexScore != null ? getTierMeta(p.avgHexScore) : INSUFFICIENT_TIER;
                          return (
                            <div key={`${p.summonerName}-${idx}`} className="player-row">
                              <HeroIcon ch={ch} />
                              <div style={{ minWidth: 0 }}>
                                <div className="player-name">
                                  {p.summonerName}
                                  {p.premadeLabel && (
                                    <span
                                      className="premade-pill"
                                      title={
                                        p.premadeSource === "lobby"
                                          ? "来源：LCU 大厅房间成员确认"
                                          : "来源：近期历史同队记录统计"
                                      }
                                    >
                                      车队{p.premadeGroupId ?? ""} · {p.premadeLabel}
                                    </span>
                                  )}
                                  {p.marker && <span className="tag warn">{p.marker.tagLabel}</span>}
                                  {p.encounterCount > 0 && <span className="tag accent">遇到 {p.encounterCount} 次</span>}
                                </div>
                                <div className="player-sub">
                                  {p.championName} ·{" "}
                                  {p.recentGames > 0
                                    ? `近 ${p.recentGames} 场 ${pct(p.recentWinRate ?? 0, 0)} · KDA ${p.avgKda ?? "—"}`
                                    : p.tags.join(" · ") || "暂无近期战绩"}
                                </div>
                              </div>
                              <span className="tier-pill" style={{ background: tier.bg, color: tier.color }}>
                                {p.avgHexScore != null ? `${tier.label} ${p.avgHexScore.toFixed(1)}` : tier.label}
                              </span>
                            </div>
                          );
                        })}
                      </div>
                    );
                  })}
                </div>
              ) : allyTeam.length + enemyTeam.length > 0 ? (
                <div className="roster-dual">
                  {(
                    [
                      ["ally", "我方 · 英雄强度", allyTeam],
                      ["enemy", "敌方 · 英雄强度", enemyTeam],
                    ] as const
                  ).map(([side, title, team]) => (
                    <div key={side}>
                      <div className={`roster-col-title ${side}`}>{title}</div>
                      {team.map((hname, idx) => {
                        const ch = findChampion(db, hname);
                        const tier = ch ? getRowTierMeta(ch.hex_score, ch.games) : INSUFFICIENT_TIER;
                        return (
                          <div key={`${hname}-${idx}`} className="player-row">
                            <HeroIcon ch={ch} />
                            <div style={{ minWidth: 0 }}>
                              <div className="player-name">{hname}</div>
                              <div className="player-sub">
                                {ch ? `英雄胜率 ${pct(ch.win_rate)} · ${compactCount(ch.games)}场` : "暂无数据"}
                              </div>
                            </div>
                            <span className="tier-pill" style={{ background: tier.bg, color: tier.color }}>
                              {ch && tier.tier !== "insufficient" ? `${tier.label} ${ch.hex_score.toFixed(1)}` : tier.label}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  ))}
                </div>
              ) : (
                <div className="empty-state">进入对局后显示双方玩家；点「刷新」拉取玩家战绩</div>
              )}
              {liveIntel.length === 0 && allyTeam.length + enemyTeam.length > 0 && (
                <div className="card-sub">还没拉取到玩家战绩，暂按英雄版本强度显示</div>
              )}
            </div>
          </div>
        </>
      )}

      {/* PHASE 3: POSTGAME — real match history + review + this game's recorded offers */}
      {phase === "PostgameReview" && (
        <PersonalHistoryView
          db={db}
          onSelectHero={onOpenHeroRecommend}
          valueMode={settings?.augment_value_mode}
          liveOverlayState={liveOverlayState}
          matchCount={10}
          embedded
        />
      )}
    </>
  );
};
