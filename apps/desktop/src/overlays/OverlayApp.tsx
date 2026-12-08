import React, { useEffect, useMemo, useRef, useState } from "react";
import { Crosshair, Search, ShoppingBag, Sparkles, Swords, Users, X } from "lucide-react";
import {
  analyzeEnemyCounter,
  evaluate5v5Lineup,
  evaluateAugmentOffer,
  type LoadedHexBoxDatabase,
} from "../api/dataService";
import {
  getItemIconUrl,
  getRowTierMeta,
  iconSources,
  imgFallback,
  INSUFFICIENT_TIER,
  pct,
  rarityClass,
  signedPct,
} from "../utils/hexScore";
import {
  tauriConfirmOcrAugment,
  tauriFitOverlayContentHeight,
  tauriGetItemPlan,
  tauriSetFormulaItemOverlayKeyboardFocus,
  tauriSetManualAugmentSelection,
  tauriToggleOverlay,
} from "../api/tauriBridge";
import type { ChampionSummary, ItemPlan, OverlayStatePayload, ScreenRect } from "../types/hexbox";

export type OverlayKind = "augment" | "item" | "champ-select" | "player-scores" | "death-hint" | "item-launcher";

interface OverlayAppProps {
  kind: OverlayKind;
  db: LoadedHexBoxDatabase;
  heroName?: string;
  valueMode?: string;
  liveState?: OverlayStatePayload;
}

const findChampion = (db: LoadedHexBoxDatabase, name: string): ChampionSummary | undefined =>
  db.champions.find((c) => c.hero === name || c.full_name === name || c.search_terms?.includes(name));

const ChampIcon: React.FC<{ ch?: ChampionSummary }> = ({ ch }) => {
  const icon = ch ? iconSources(ch.id, ch.ddragon_key) : { src: "/app-logo.png", onError: undefined };
  return <img src={icon.src} onError={icon.onError} alt="" />;
};

/**
 * Positions 3 or 4 cards uniformly above the game's own cards using a single
 * median card width centered over each detected card's horizontal midpoint,
 * so all badges share the exact same width, height, and top/bottom baseline.
 */
function rectLayout(rects: ScreenRect[] | undefined): React.CSSProperties[] | null {
  if (!rects || (rects.length !== 3 && rects.length !== 4) || rects.some((r) => !(r.width > 0))) return null;
  const left = Math.min(...rects.map((r) => r.x));
  const right = Math.max(...rects.map((r) => r.x + r.width));
  const span = right - left;
  if (!(span > 0)) return null;

  const centers = rects.map((r) => r.x + r.width * 0.5);
  const sortedWidths = [...rects.map((r) => r.width)].sort((a, b) => a - b);
  const medianW = sortedWidths[Math.floor(sortedWidths.length / 2)];
  let minCenterGap = span;
  for (let i = 1; i < centers.length; i++) {
    minCenterGap = Math.min(minCenterGap, Math.abs(centers[i] - centers[i - 1]));
  }
  const uniformW = Math.min(medianW, minCenterGap * 0.92);
  const widthPct = Math.min(100 / rects.length - 1, (uniformW / span) * 100);

  return centers.map((cx) => {
    const rawLeftPct = ((cx - uniformW * 0.5 - left) / span) * 100;
    const clampedLeft = Math.max(0, Math.min(100 - widthPct, rawLeftPct));
    return {
      left: `${clampedLeft.toFixed(2)}%`,
      width: `${widthPct.toFixed(2)}%`,
    };
  });
}

export const OverlayApp: React.FC<OverlayAppProps> = ({ kind, db, heroName = "", valueMode = "balanced", liveState }) => {
  const effectiveHero = liveState ? liveState.heroName : heroName;
  const effectiveStage = liveState?.stage ?? 1;
  const candidateAugments = liveState?.candidateAugments ?? [];
  const confirmedAugments = liveState?.confirmedAugments ?? [];
  const allyTeam = liveState?.allyTeam ?? [];
  const enemyTeam = liveState?.enemyTeam ?? [];
  const benchPool = liveState?.benchPool ?? [];
  const currentGold = liveState?.currentGold ?? 0;
  const ownedIds = liveState?.ownedItemIds ?? [];
  const [selectionError, setSelectionError] = useState("");
  const [itemTab, setItemTab] = useState<"formula" | "counter">("formula");
  const [augQuery, setAugQuery] = useState("");
  const [dismissedRoundSig, setDismissedRoundSig] = useState("");
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const lastFitHeightRef = useRef<number>(0);

  const lastUnpickedRound = useMemo(() => {
    const rounds = liveState?.roundOffers ?? [];
    for (let i = rounds.length - 1; i >= 0; i--) {
      const r = rounds[i];
      if (
        !r.picked &&
        r.candidates.length > 0 &&
        !r.candidates.some((c) => confirmedAugments.includes(c))
      ) {
        return r;
      }
    }
    return null;
  }, [liveState?.roundOffers, confirmedAugments]);

  const unpickedRoundSig = lastUnpickedRound
    ? `${lastUnpickedRound.stage}:${lastUnpickedRound.candidates.join("|")}`
    : "";

  // Smoothly auto-fit `formula-item-overlay` height to its rendered DOM content
  useEffect(() => {
    if (kind !== "item") return;
    const node = drawerRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const fit = () => {
      const h = Math.ceil(node.getBoundingClientRect().height) + 12;
      if (h >= 140 && Math.abs(h - lastFitHeightRef.current) >= 6) {
        lastFitHeightRef.current = h;
        tauriFitOverlayContentHeight(h).catch(() => {});
      }
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(node);
    return () => ro.disconnect();
  }, [kind, itemTab, augQuery, confirmedAugments.length, candidateAugments.length, unpickedRoundSig, dismissedRoundSig]);

  // Ensure Windows non-activating mode is always restored if the item drawer unmounts
  useEffect(() => {
    if (kind !== "item") return;
    return () => {
      tauriSetFormulaItemOverlayKeyboardFocus(false).catch(() => {});
    };
  }, [kind]);

  const augmentCards = useMemo(
    () => evaluateAugmentOffer(db, effectiveHero, candidateAugments, effectiveStage, confirmedAugments, valueMode),
    [db, effectiveHero, candidateAugments, effectiveStage, confirmedAugments, valueMode]
  );
  const champ = findChampion(db, effectiveHero);
  const formula = db.formulaItemsByHero[effectiveHero] || db.formulaItemsByHero[champ?.id || ""];
  const skill = db.skillOrdersByHeroId[champ?.id || ""];
  const counter = useMemo(() => analyzeEnemyCounter(db, effectiveHero, enemyTeam), [db, effectiveHero, enemyTeam]);
  const lineup = useMemo(
    () => evaluate5v5Lineup(db, allyTeam, enemyTeam, benchPool, effectiveHero),
    [db, allyTeam, enemyTeam, benchPool, effectiveHero]
  );

  // Shopping plan from the host; stays null in a plain browser preview.
  const [itemPlan, setItemPlan] = useState<ItemPlan | null>(null);
  const wantsPlan = kind === "item" || kind === "death-hint";
  const ownedKey = ownedIds.join(",");
  const enemyKey = enemyTeam.join(",");
  const confirmedKey = confirmedAugments.join(",");
  const goldKey = Math.floor(currentGold / 50);
  useEffect(() => {
    if (!wantsPlan) return;
    let active = true;
    tauriGetItemPlan(liveState ? {} : { heroName: effectiveHero, currentGold, enemyNames: enemyTeam })
      .then((plan) => {
        if (active) setItemPlan(plan);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wantsPlan, db, effectiveHero, goldKey, ownedKey, enemyKey, confirmedKey]);
  // Only a plan for the hero on screen: never last game's, or another hero's.
  const plan = itemPlan && itemPlan.heroName === effectiveHero ? itemPlan : null;

  const confirm = (name: string) => {
    setSelectionError("");
    // Try `confirm_ocr_augment` first (hides the card overlay and binds the round);
    // fall back to `set_manual_augment_selection` so post-pick clicks never fail.
    tauriConfirmOcrAugment(name).catch(() =>
      tauriSetManualAugmentSelection([...confirmedAugments, name]).catch((err) =>
        setSelectionError(String(err))
      )
    );
  };
  const setConfirmed = (next: string[]) => {
    setSelectionError("");
    tauriSetManualAugmentSelection(next).catch((err) => setSelectionError(String(err)));
  };

  /* ---------------- augment 3/4-choice ---------------- */
  if (kind === "augment") {
    if (!liveState?.liveGameReady || (candidateAugments.length !== 3 && candidateAugments.length !== 4)) {
      return (
        <div className="hud">
          <div className="hud-empty hud-drag">
            <Sparkles size={14} /> 等待游戏中的海克斯选卡界面
          </div>
        </div>
      );
    }
    const layout = rectLayout(liveState.cardRects);
    const fourUp = augmentCards.length === 4;
    return (
      <div className="hud">
        <div className={`prism-rec-row ${layout ? "rects" : ""} ${fourUp ? "four-up" : ""}`}>
          {augmentCards.map((c, i) => {
            const noData = c.hex_tier === "insufficient";
            const rank = c.is_best ? "✦ 首选推荐" : noData ? "暂无数据" : "可选";
            const note = c.conflict_note || c.synergy_note;
            return (
              <div
                key={c.slot}
                className={`prism-badge-card ${c.is_best ? "top-pick" : ""} ${c.conflict_note ? "conflict" : ""}`}
                style={layout?.[i]}
                title={c.reason}
              >
                <div className="pr-head">
                  <span className="pr-pill">{rank}</span>
                  <span className="pr-rank">
                    {c.rarity || "—"} · {c.hex_label}
                  </span>
                </div>
                <div className="pr-name">
                  <span className={`rarity-gem ${rarityClass(c.rarity)}`} />
                  <span>{c.augment_name}</span>
                </div>
                <div className="pr-main">
                  <span className="pr-score">{noData ? "—" : c.hex_score.toFixed(1)}</span>
                  <span className={`pr-wr ${noData ? "dim" : c.delta_win_rate < 0 ? "neg" : ""}`}>
                    {c.sample_size > 0 ? (
                      <>
                        胜率 {pct(c.win_rate)}
                        <br />
                        净 {signedPct(c.delta_win_rate)}
                      </>
                    ) : (
                      "无样本"
                    )}
                  </span>
                </div>
                {note && <div className={`pr-combo ${c.conflict_note ? "warn" : ""}`}>{note}</div>}
                <button type="button" className="pr-mark" onClick={() => confirm(c.augment_name)}>
                  标记已选
                </button>
              </div>
            );
          })}
        </div>
        {selectionError && (
          <div role="alert" className="hud-note warn" style={{ padding: "0 8px" }}>
            {selectionError}
          </div>
        )}
      </div>
    );
  }

  /* ---------------- item drawer ---------------- */
  if (kind === "item") {
    const q = augQuery.trim().toLowerCase();
    const searchHits = q
      ? db.augments
          .filter((a) => a.augment_name.toLowerCase().includes(q) && !confirmedAugments.includes(a.augment_name))
          .slice(0, 6)
      : [];
    const pendingFromLive = candidateAugments.filter((n) => !confirmedAugments.includes(n));
    const pendingFromLastRound =
      pendingFromLive.length === 0 && lastUnpickedRound && unpickedRoundSig !== dismissedRoundSig
        ? lastUnpickedRound.candidates.filter((n) => !confirmedAugments.includes(n))
        : [];
    const pendingCands = pendingFromLive.length > 0 ? pendingFromLive : pendingFromLastRound;
    const showingLastRound = pendingFromLive.length === 0 && pendingFromLastRound.length > 0;
    const steps = plan?.steps.filter((st) => st.kind !== "starter" || !st.owned) ?? [];
    const nextId = plan?.nextItem?.itemId;
    const formulaItems = formula?.coreItems ?? [];
    const counterItems = [
      counter.antiHeal && { tag: "重伤", s: counter.antiHeal },
      counter.boots && { tag: "鞋子", s: counter.boots },
      ...counter.defensiveItems.map((d) => ({ tag: "针对", s: d })),
    ].filter((x): x is { tag: string; s: (typeof counter.defensiveItems)[number] } => !!x);

    return (
      <div className="hud">
        <div ref={drawerRef} className="hud-panel hud-drawer">
          <div className="hud-head hud-drag">
            <div className="hd-champ">
              <ChampIcon ch={champ} />
              <div style={{ minWidth: 0 }}>
                <div className="hd-name">
                  {effectiveHero || "等待对局"}
                  {(liveState?.championLevel ?? 0) > 0 && (
                    <span className="mono" style={{ fontSize: 11, opacity: 0.72, marginLeft: 6 }}>
                      Lv.{liveState?.championLevel}
                    </span>
                  )}
                </div>
                <div className="hd-skills">
                  {liveState?.nextSkillPoint && (
                    <span
                      className="hud-skill-pill"
                      title={
                        (liveState.unspentSkillPoints ?? 0) > 0
                          ? `当前有 ${liveState.unspentSkillPoints} 个技能点可加`
                          : "下次升级推荐加点"
                      }
                    >
                      {(liveState.unspentSkillPoints ?? 0) > 0 ? "下一点" : "下级"} {liveState.nextSkillPoint}
                    </span>
                  )}
                  {skill?.order ? (
                    <>
                      <span>主</span>
                      <span className="hk next">{skill.order[0]}</span>副<span className="hk">{skill.order[1]}</span>
                      <span>· {pct(skill.win_rate, 0)}</span>
                    </>
                  ) : (
                    !liveState?.nextSkillPoint && <span>暂无加点数据</span>
                  )}
                </div>
              </div>
            </div>
            <div className="row" style={{ gap: 6 }}>
              <span className="hud-badge">{Math.round(currentGold).toLocaleString()}g</span>
              <button
                type="button"
                className="hud-icon-btn"
                title="收起"
                aria-label="收起出装面板"
                onClick={() => tauriToggleOverlay("item").catch(() => {})}
              >
                <X size={12} />
              </button>
            </div>
          </div>

          <div className="hud-sec">
            <div className="hud-lbl">
              <span>{showingLastRound ? "上一轮选了哪个？点一下联动出装" : "刚才选了哪个？点一下记录"}</span>
              <span className="row" style={{ gap: 6 }}>
                <span>已选 {confirmedAugments.length}</span>
                {showingLastRound && (
                  <button
                    type="button"
                    className="hud-mini-link"
                    onClick={() => setDismissedRoundSig(unpickedRoundSig)}
                  >
                    忽略
                  </button>
                )}
              </span>
            </div>
            <div className="chip-wrap">
              {confirmedAugments.map((n) => (
                <button
                  key={`c-${n}`}
                  type="button"
                  className="h-aug-chip on"
                  title="点击取消记录"
                  onClick={() => setConfirmed(confirmedAugments.filter((x) => x !== n))}
                >
                  ✓ {n}
                </button>
              ))}
              {pendingCands.map((n) => (
                <button key={`p-${n}`} type="button" className="h-aug-chip cand" onClick={() => confirm(n)}>
                  + {n}
                </button>
              ))}
              {confirmedAugments.length === 0 && pendingCands.length === 0 && (
                <span className="hud-note">
                  {liveState?.ocrStatus || "三选一出现后，这里会列出候选"}
                </span>
              )}
            </div>
            <label className="hud-search">
              <Search size={12} />
              <input
                value={augQuery}
                onChange={(e) => setAugQuery(e.target.value)}
                onFocus={() => void tauriSetFormulaItemOverlayKeyboardFocus(true).catch(() => {})}
                onBlur={() => void tauriSetFormulaItemOverlayKeyboardFocus(false).catch(() => {})}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    setAugQuery("");
                    e.currentTarget.blur();
                  }
                }}
                placeholder="没识别到？搜索海克斯名称"
              />
            </label>
            {searchHits.length > 0 && (
              <div className="chip-wrap" style={{ marginTop: 6 }}>
                {searchHits.map((a) => (
                  <button
                    key={a.id}
                    type="button"
                    className="h-aug-chip"
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => {
                      setConfirmed([...confirmedAugments, a.augment_name]);
                      setAugQuery("");
                      tauriSetFormulaItemOverlayKeyboardFocus(false).catch(() => {});
                    }}
                  >
                    {a.augment_name}
                  </button>
                ))}
              </div>
            )}
            {selectionError && (
              <div role="alert" className="hud-note warn" style={{ marginTop: 6 }}>
                {selectionError}
              </div>
            )}
          </div>

          <div className="hud-sec">
            {itemTab === "formula" ? (
              <>
                <div className="hud-lbl">
                  <span>
                    {plan?.nextItem
                      ? `下一件 ${plan.nextItem.itemName} · 还差 ${plan.goldShort.toLocaleString()} 金`
                      : formula?.label || "公式出装"}
                  </span>
                  <span>{plan ? `${plan.steps.filter((s) => s.owned).length}/${plan.steps.length}` : ""}</span>
                </div>
                {steps.length > 0 ? (
                  <div className="hd-items">
                    {steps.map((st, i) => {
                      const isNext = !st.owned && st.itemId === nextId;
                      return (
                        <div
                          key={`${st.itemId}-${i}`}
                          className={`hd-item ${st.owned ? "owned" : ""} ${isNext ? "next-t" : ""}`}
                          title={st.reason}
                        >
                          <div className="hd-iwrap">
                            <img src={getItemIconUrl(st.itemId)} onError={imgFallback()} alt="" />
                            {st.owned && <span className="g-dot">✓</span>}
                          </div>
                          <div className="hd-itext">
                            <div className="hd-iname">{st.itemName}</div>
                            <div className="hd-isub">
                              {st.owned
                                ? "已拥有"
                                : st.kind === "augment"
                                  ? `✦ 强化 · ${st.remainingCost}g`
                                  : isNext
                                    ? `还差 ${st.remainingCost}g`
                                    : `${st.remainingCost}g`}
                            </div>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                ) : formulaItems.length > 0 ? (
                  <div className="hd-items">
                    {formulaItems.map((it) => {
                      const owned = ownedIds.includes(Number(it.id));
                      return (
                        <div key={it.id} className={`hd-item ${owned ? "owned" : ""}`}>
                          <div className="hd-iwrap">
                            <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" />
                            {owned && <span className="g-dot">✓</span>}
                          </div>
                          <div className="hd-itext">
                            <div className="hd-iname">{it.name}</div>
                            <div className="hd-isub">{owned ? "已拥有" : it.winRate != null ? `胜率 ${pct(it.winRate)}` : ""}</div>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                ) : (
                  <div className="hud-note">{effectiveHero ? "这个英雄暂无出装数据" : "等待对局数据…"}</div>
                )}
                {plan?.buyNow && plan.buyNow.length > 0 && (
                  <div className="hud-note cyan" style={{ marginTop: 8 }}>
                    现在可买：{plan.buyNow.map((b) => `${b.itemName}(${b.cost}g)`).join(" → ")}
                  </div>
                )}
                {plan?.note && (
                  <div className="hud-note" style={{ marginTop: 6 }}>
                    {plan.note}
                  </div>
                )}
              </>
            ) : (
              <>
                <div className="hud-lbl">
                  <span>敌方伤害构成</span>
                  <span>
                    {counter.lean === "physical" ? "偏物理" : counter.lean === "magic" ? "偏魔法" : "均衡"}
                  </span>
                </div>
                {counter.state === "waiting" ? (
                  <div className="hud-note">识别到敌方阵容后给出针对装</div>
                ) : (
                  <>
                    <div className="hud-dmg">
                      <div style={{ width: `${counter.physicalShare * 100}%`, background: "#f97316" }} />
                      <div style={{ width: `${counter.magicShare * 100}%`, background: "#8b7cff" }} />
                      <div style={{ width: `${counter.trueShare * 100}%`, background: "#94a3b8" }} />
                    </div>
                    {counterItems.length > 0 ? (
                      <div className="hd-items">
                        {counterItems.map(({ tag, s }) => {
                          const owned = ownedIds.includes(s.itemId);
                          return (
                            <div key={`${tag}-${s.itemId}`} className={`hd-item ${owned ? "owned" : ""}`} title={s.reason}>
                              <div className="hd-iwrap">
                                <img src={getItemIconUrl(s.itemId)} onError={imgFallback()} alt="" />
                                {owned && <span className="g-dot">✓</span>}
                              </div>
                              <div className="hd-itext">
                                <div className="hd-iname">{s.itemName}</div>
                                <div className="hd-isub">
                                  {tag} · {signedPct(s.lift)}
                                </div>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    ) : (
                      <div className="hud-note">敌方阵容没有明显偏向，按公式出装即可</div>
                    )}
                  </>
                )}
              </>
            )}
          </div>

          <div className="hd-tabs">
            <button
              type="button"
              className={`hd-tab ${itemTab === "formula" ? "active" : ""}`}
              onClick={() => setItemTab("formula")}
            >
              主流公式
            </button>
            <button
              type="button"
              className={`hd-tab ${itemTab === "counter" ? "active" : ""}`}
              onClick={() => setItemTab("counter")}
            >
              敌方针对
            </button>
          </div>
        </div>
      </div>
    );
  }

  /* ---------------- champ select ---------------- */
  if (kind === "champ-select") {
    return (
      <div className="hud">
        <div className="hud-panel">
          <div className="hud-head hud-drag">
            <span className="hud-title">
              <Users size={14} /> 选人阵容 · 替补席增益
            </span>
            <span className="hud-badge cyan">我方 {pct(lineup.adjustedWin)}</span>
          </div>
          <div className="hud-sec">
            <div className="hud-win-track">
              <div style={{ width: `${lineup.adjustedWin * 100}%` }} />
            </div>
            <div className="hud-note" style={{ marginTop: 6 }}>
              {lineup.notes[0]}
            </div>
          </div>
          <div className="hud-sec">
            <div className="hud-lbl">
              <span>替补席</span>
              <span>换入后胜率变化</span>
            </div>
            {lineup.benchSuggestions.length === 0 && <div className="hud-note">替补席暂无英雄</div>}
            {lineup.benchSuggestions.map((b) => {
              const ch = db.champions.find((c) => c.id === b.heroId);
              return (
                <div key={b.heroName} className="hud-row">
                  <ChampIcon ch={ch} />
                  <div style={{ minWidth: 0 }}>
                    <div className="name">{b.heroName}</div>
                    <div className="sub">
                      {b.hexLabel} · 胜率 {b.heroWinRate ? pct(b.heroWinRate) : "—"}
                    </div>
                  </div>
                  <span className={`pr-wr ${b.gain < 0 ? "neg" : ""}`}>{signedPct(b.gain)}</span>
                </div>
              );
            })}
          </div>
        </div>
      </div>
    );
  }

  /* ---------------- player scores ---------------- */
  if (kind === "player-scores") {
    const col = (team: string[], side: "ally" | "enemy") => (
      <div>
        <div className={`hud-col-title ${side}`}>{side === "ally" ? "我方" : "敌方"}</div>
        {team.length === 0 && <div className="hud-note" style={{ padding: "0 6px" }}>等待对局数据</div>}
        {team.map((h, i) => {
          const ch = findChampion(db, h);
          const tier = ch ? getRowTierMeta(ch.hex_score, ch.games) : INSUFFICIENT_TIER;
          return (
            <div key={`${h}-${i}`} className="hud-row">
              <ChampIcon ch={ch} />
              <div style={{ minWidth: 0 }}>
                <div className="name">{h}</div>
                <div className="sub">{ch ? `英雄胜率 ${pct(ch.win_rate)}` : "暂无数据"}</div>
              </div>
              <span className="tier-pill" style={{ background: tier.bg, color: tier.color }}>
                {ch && tier.tier !== "insufficient" ? `${tier.label} ${ch.hex_score.toFixed(0)}` : tier.label}
              </span>
            </div>
          );
        })}
      </div>
    );
    return (
      <div className="hud">
        <div className="hud-panel">
          <div className="hud-head hud-drag">
            <span className="hud-title">
              <Swords size={14} /> 本局十人 · 英雄强度
            </span>
            <span className="hud-badge">阵容估算 {pct(lineup.adjustedWin)}</span>
          </div>
          <div className="hud-sec hud-2col">
            {col(allyTeam, "ally")}
            {col(enemyTeam, "enemy")}
          </div>
        </div>
      </div>
    );
  }

  /* ---------------- death hint capsule ---------------- */
  const next = plan?.nextItem ?? null;
  const fallbackName = counter.antiHeal?.itemName || formula?.coreItems?.[0]?.name;
  const nextIndex = plan && next ? plan.steps.findIndex((s) => s.itemId === next.itemId) + 1 : 0;
  return (
    <div className="hud">
      <div className="hud-capsule hud-drag">
        {next ? (
          <img src={getItemIconUrl(next.itemId)} onError={imgFallback()} alt="" />
        ) : (
          <ShoppingBag size={18} color="#38e1d6" />
        )}
        {!effectiveHero ? (
          <span>等待对局数据…</span>
        ) : next && plan ? (
          <>
            <span>
              下一件 <strong>{next.itemName}</strong> · 还差 <span className="gold-diff">{plan.goldShort.toLocaleString()} 金</span>
            </span>
            {plan.buyNow.length > 0 && (
              <>
                <span className="sep">|</span>
                <span className="sub">
                  先买 {plan.buyNow.map((b) => `${b.itemName} (${b.cost.toLocaleString()}g)`).join(" + ")}
                  {nextIndex > 0 ? ` · 第 ${nextIndex}/${plan.steps.length} 件` : ""}
                </span>
              </>
            )}
          </>
        ) : (
          <span>
            <Crosshair size={12} style={{ verticalAlign: "-2px" }} /> 优先合成 {fallbackName || "核心装备"} · 当前{" "}
            <span className="gold-diff">{Math.round(currentGold).toLocaleString()} 金</span>
          </span>
        )}
        <button
          type="button"
          className="hud-icon-btn"
          title="收起"
          aria-label="收起出装推荐"
          onClick={() => tauriToggleOverlay("death-hint").catch(() => {})}
        >
          <X size={12} />
        </button>
      </div>
    </div>
  );
};
