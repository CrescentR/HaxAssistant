import React, { useMemo, useState } from "react";
import { ArrowLeft, ArrowRight, Search } from "lucide-react";
import type { LoadedHexBoxDatabase } from "../api/dataService";
import type { FormulaItemRef } from "../types/hexbox";
import {
  compactCount,
  getItemIconUrl,
  getRowTierMeta,
  getTierMeta,
  iconSources,
  imgFallback,
  pct,
  rarityClass,
  signedPct,
  type TierMeta,
} from "../utils/hexScore";
import { SecTitle, SkillKeycaps, TierBadge } from "./brassParts";

interface RecommendViewProps {
  db: LoadedHexBoxDatabase;
  heroName: string;
  onSelectHero: (heroName: string) => void;
  /** Returns to the hero gallery. */
  onBack?: () => void;
}

type AugSort = "hex_score" | "win_rate" | "games";

const TIER_ORDER: Array<TierMeta["tier"]> = ["hang", "top", "elite", "npc", "trap", "insufficient"];
const SKILL_NAMES: Record<string, string> = { Q: "Q 技能", W: "W 技能", E: "E 技能", R: "R 终极技能" };

const ItemStack: React.FC<{ items: FormulaItemRef[] }> = ({ items }) => (
  <div className="route-items">
    {items.map((it, i) => (
      <div key={`${it.id}-${i}`} className="route-item" title={it.winRate != null ? `胜率 ${pct(it.winRate)}` : it.name}>
        <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" loading="lazy" />
        <span>{it.name}</span>
      </div>
    ))}
  </div>
);

export const RecommendView: React.FC<RecommendViewProps> = ({ db, heroName, onSelectHero, onBack }) => {
  const [rarityFilter, setRarityFilter] = useState("全部");
  const [searchText, setSearchText] = useState("");
  const [heroQuery, setHeroQuery] = useState("");
  const [sortBy, setSortBy] = useState<AugSort>("hex_score");

  const heroObj = useMemo(
    () => db.champions.find((c) => c.hero === heroName) || db.champions[0],
    [db.champions, heroName]
  );
  const activeName = heroObj?.hero || heroName;
  const formula = db.formulaItemsByHero[activeName] || db.formulaItemsByHero[heroObj?.id || ""];
  const skillOrder = db.skillOrdersByHeroId[heroObj?.id || ""];
  const heroAugs = db.heroAugmentStats[activeName] || [];
  const tier = heroObj ? getRowTierMeta(heroObj.hex_score, heroObj.games) : null;
  const icon = heroObj ? iconSources(heroObj.id, heroObj.ddragon_key) : null;

  const rankedHeroes = useMemo(
    () => [...db.champions].sort((a, b) => b.hex_score - a.hex_score),
    [db.champions]
  );
  const sidebarHeroes = useMemo(() => {
    const q = heroQuery.trim().toLowerCase();
    return rankedHeroes
      .map((c, i) => ({ c, rank: i + 1 }))
      .filter(
        ({ c }) =>
          !q ||
          c.hero.toLowerCase().includes(q) ||
          (c.ddragon_key ?? "").toLowerCase().includes(q) ||
          (c.search_terms ?? []).some((t) => t.toLowerCase().includes(q))
      );
  }, [rankedHeroes, heroQuery]);

  const filteredAugs = useMemo(() => {
    const q = searchText.trim().toLowerCase();
    return heroAugs
      .filter((row) => {
        if (rarityFilter !== "全部" && !row.rarity.includes(rarityFilter)) return false;
        return !q || row.augment_name.toLowerCase().includes(q);
      })
      .sort((a, b) => Number(b[sortBy] || 0) - Number(a[sortBy] || 0));
  }, [heroAugs, rarityFilter, searchText, sortBy]);

  const augGroups = useMemo(() => {
    const groups = new Map<TierMeta["tier"], { meta: TierMeta; rows: typeof filteredAugs }>();
    for (const row of filteredAugs) {
      const meta = getRowTierMeta(row.hex_score, row.games);
      const g = groups.get(meta.tier) ?? { meta, rows: [] };
      g.rows.push(row);
      groups.set(meta.tier, g);
    }
    return TIER_ORDER.filter((t) => groups.has(t)).map((t) => groups.get(t)!);
  }, [filteredAugs]);

  const counters = formula?.counterOptions;
  const counterRows: Array<[string, string, FormulaItemRef | null | undefined]> = counters
    ? [
        ["重伤", "敌方回复 / 吸血多", counters.antiHeal],
        ["护甲", "敌方物理爆发", counters.armor],
        ["魔抗", "敌方法术爆发", counters.magicResist],
        ["穿透", "敌方坦度高", counters.penetration],
        ["护甲鞋", "敌方普攻核心", counters.armorBoots],
        ["魔抗鞋", "敌方控制 / 法伤", counters.mrBoots],
      ]
    : [];

  const coreTrio = formula ? formula.coreItems.slice(0, 3) : [];
  const lateItems = formula ? formula.coreItems.slice(3) : [];
  const starters = formula
    ? [...formula.starterItems, ...(formula.boots ? [formula.boots] : [])]
    : [];

  const seq = skillOrder?.seq?.toUpperCase().split("").slice(0, 18) ?? [];
  const scoreMax = Math.max(...heroAugs.map((r) => r.hex_score), 60);

  return (
    <div className="deep-layout">
      <aside className="glass-card deep-sidebar">
        <div className="gc-head">
          <SecTitle cn="英雄档案" en="Roster" />
          {onBack && (
            <button className="btn ghost sm" onClick={onBack} title="返回图鉴">
              <ArrowLeft size={13} /> 图鉴
            </button>
          )}
        </div>
        <label className="search-pill-box">
          <Search size={14} />
          <input value={heroQuery} onChange={(e) => setHeroQuery(e.target.value)} placeholder="搜索英雄…" />
        </label>
        <div className="deep-hero-list">
          {sidebarHeroes.map(({ c, rank }) => {
            const t = getRowTierMeta(c.hex_score, c.games);
            const ic = iconSources(c.id, c.ddragon_key);
            const on = c.hero === activeName;
            return (
              <button key={c.id} type="button" className={`deep-hero ${on ? "active" : ""}`} onClick={() => onSelectHero(c.hero)}>
                <span className="h-rank">{String(rank).padStart(2, "0")}</span>
                <img className="deep-hero-pic" src={ic.src} onError={ic.onError} alt="" loading="lazy" />
                <span className="deep-hero-txt">
                  <span className="h-cn">{c.hero}</span>
                  <span className="h-en">{(c.ddragon_key || "").toUpperCase()}</span>
                </span>
                <TierBadge tier={t} className="sm" />
              </button>
            );
          })}
        </div>
      </aside>

      <div className="deep-main">
        {heroObj && tier && icon && (
          <div className="glass-card deep-profile">
            <img className="deep-profile-pic" src={icon.src} onError={icon.onError} alt="" />
            <div className="deep-profile-txt">
              <h1 className="page-title">
                {heroObj.hero} · 深度构筑档案
                <span className="deep-en">({(heroObj.ddragon_key || "").toUpperCase()})</span>
              </h1>
              <div className="row">
                <span className="brass-chip">
                  <TierBadge tier={tier} className="sm" /> {heroObj.roles?.join(" / ")} · Patch {db.patch}
                </span>
                <span className="brass-chip">
                  综合指数 <b>{tier.tier === "insufficient" ? "—" : heroObj.hex_score.toFixed(1)}</b>
                </span>
                <span className="brass-chip">
                  胜率 <b className="pos-text">{pct(heroObj.win_rate)}</b>
                </span>
                <span className="brass-chip">{heroObj.games.toLocaleString()} 场样本</span>
              </div>
            </div>
            <nav className="deep-anchors">
              <a href="#deep-augs">海克斯图谱</a>
              <a href="#deep-route">出装路线</a>
              <a href="#deep-counter">针对出装</a>
              <a href="#deep-skill">技能加点</a>
            </nav>
          </div>
        )}

        <div className="deep-grid">
          <div className="glass-card" id="deep-augs">
            <div className="gc-head">
              <SecTitle cn="全量海克斯梯度图谱" en="Augment Atlas">
                <span className="gc-sub">{filteredAugs.length} 张</span>
              </SecTitle>
              <div className="segmented">
                {(
                  [
                    ["hex_score", "评分"],
                    ["win_rate", "胜率"],
                    ["games", "样本"],
                  ] as const
                ).map(([k, lbl]) => (
                  <button key={k} className={`seg-btn ${sortBy === k ? "active" : ""}`} onClick={() => setSortBy(k)}>
                    {lbl}
                  </button>
                ))}
              </div>
            </div>
            <div className="row">
              <label className="search-pill-box" style={{ flex: 1, minWidth: 160 }}>
                <Search size={14} />
                <input value={searchText} onChange={(e) => setSearchText(e.target.value)} placeholder="筛选海克斯名称…" />
              </label>
              <div className="segmented">
                {["全部", "棱彩", "黄金", "白银"].map((r) => (
                  <button key={r} className={`seg-btn ${rarityFilter === r ? "active" : ""}`} onClick={() => setRarityFilter(r)}>
                    {r}
                  </button>
                ))}
              </div>
            </div>

            <div className="atlas">
              {augGroups.length === 0 && <div className="empty-state">这个英雄没有符合条件的海克斯记录</div>}
              {augGroups.map(({ meta, rows }) => (
                <div key={meta.tier} className={`atlas-group g-${meta.tier}`}>
                  <div className="atlas-tier">
                    <TierBadge tier={meta.tier === "insufficient" ? meta : getTierMeta(rows[0].hex_score)} />
                    <span className="atlas-count">{rows.length} 张</span>
                  </div>
                  <div className="atlas-rows">
                    {rows.map((row, idx) => (
                      <div key={`${row.augment_id}-${idx}`} className={`atlas-row ${rarityClass(row.rarity)}`}>
                        <span className={`rarity-gem ${rarityClass(row.rarity)}`} />
                        <span className="atlas-name">
                          <b>{row.augment_name}</b>
                          <small>
                            {row.rarity} · {compactCount(row.games)} 场
                          </small>
                        </span>
                        <span className="atlas-meter" title={`HexScore ${row.hex_score.toFixed(1)}`}>
                          <span style={{ width: `${Math.max(3, ((row.hex_score - 30) / (scoreMax - 30 || 1)) * 100)}%` }} />
                        </span>
                        <span className="atlas-score mono">{row.hex_score.toFixed(1)}</span>
                        <span className="atlas-wr">
                          <b className="mono">{pct(row.win_rate)}</b>
                          <small className={`mono ${row.delta_win_rate >= 0 ? "pos-text" : "neg-text"}`}>
                            {signedPct(row.delta_win_rate)}
                          </small>
                        </span>
                        <span className="mini-items">
                          {(row.top_items || []).slice(0, 3).map((it) => (
                            <img
                              key={String(it.item_id)}
                              src={getItemIconUrl(it.item_id)}
                              onError={imgFallback()}
                              alt={it.item_name}
                              title={`${it.item_name} · ${pct(it.win_rate)}`}
                              loading="lazy"
                            />
                          ))}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          </div>

          <div className="stack" style={{ gap: 16 }}>
            <div className="glass-card" id="deep-route">
              <div className="gc-head">
                <SecTitle cn="完整出装路线" en="Build Route" />
                <span className="gc-sub">{formula?.label || "暂无出装数据"}</span>
              </div>
              {formula ? (
                <div className="route-flow">
                  {starters.length > 0 && (
                    <>
                      <div className="route-stage">
                        <span className="route-lbl">出门装</span>
                        <ItemStack items={starters} />
                      </div>
                      <ArrowRight className="route-arrow" size={16} />
                    </>
                  )}
                  <div className="route-stage core">
                    <span className="route-lbl">核心三件套</span>
                    <ItemStack items={coreTrio} />
                  </div>
                  {lateItems.length > 0 && (
                    <>
                      <ArrowRight className="route-arrow" size={16} />
                      <div className="route-stage">
                        <span className="route-lbl">后期可选</span>
                        <ItemStack items={lateItems} />
                      </div>
                    </>
                  )}
                </div>
              ) : (
                <div className="empty-state">这个英雄暂无出装数据</div>
              )}
            </div>

            {counterRows.some(([, , it]) => it) && (
              <div className="glass-card" id="deep-counter">
                <div className="gc-head">
                  <SecTitle cn="六类敌方针对装矩阵" en="Counter Matrix" />
                  <span className="gc-sub">本英雄各类最常出</span>
                </div>
                <div className="counter-grid">
                  {counterRows.map(([label, threat, it]) => (
                    <div key={label} className={`counter-tile ${it ? "" : "empty"}`}>
                      <div className="counter-head">
                        <b>{label}</b>
                        <small>{threat}</small>
                      </div>
                      {it ? (
                        <div className="counter-item" title={it.name}>
                          <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" loading="lazy" />
                          <span>
                            {it.name}
                            {it.delta != null && (
                              <small className={it.delta >= 0 ? "pos-text" : "neg-text"}> {signedPct(it.delta)}</small>
                            )}
                          </span>
                        </div>
                      ) : (
                        <span className="muted">—</span>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            )}

            <div className="glass-card" id="deep-skill">
              <div className="gc-head">
                <SecTitle cn="1-18 级技能加点矩阵" en="Skill Matrix" />
                {skillOrder && (
                  <span className="gc-sub">
                    {compactCount(skillOrder.games)} 场 · 胜率 {pct(skillOrder.win_rate)}
                  </span>
                )}
              </div>
              {skillOrder && seq.length > 0 ? (
                <>
                  <SkillKeycaps order={skillOrder.order} size="md" />
                  <div className="skill-matrix" role="table" aria-label="1-18 级加点">
                    <div className="sm-row head" role="row">
                      <span />
                      {Array.from({ length: 18 }, (_, i) => (
                        <span key={i}>{i + 1}</span>
                      ))}
                    </div>
                    {["Q", "W", "E", "R"].map((k) => (
                      <div key={k} className={`sm-row k-${k}`} role="row">
                        <span className="sm-key">{SKILL_NAMES[k]}</span>
                        {Array.from({ length: 18 }, (_, i) => (
                          <span key={i} className={`sm-cell ${seq[i] === k ? "on" : ""}`}>
                            {seq[i] === k ? i + 1 : ""}
                          </span>
                        ))}
                      </div>
                    ))}
                  </div>
                </>
              ) : (
                <div className="empty-state">暂无技能加点数据</div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
