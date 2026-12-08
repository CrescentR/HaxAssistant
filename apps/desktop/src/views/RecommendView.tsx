import React, { useMemo, useState } from "react";
import { ArrowLeft, Search } from "lucide-react";
import type { LoadedHexBoxDatabase } from "../api/dataService";
import type { FormulaItemRef } from "../types/hexbox";
import {
  compactCount,
  getItemIconUrl,
  getRowTierMeta,
  imgFallback,
  pct,
  rarityClass,
  signedPct,
  splashSources,
} from "../utils/hexScore";

interface RecommendViewProps {
  db: LoadedHexBoxDatabase;
  heroName: string;
  onSelectHero: (heroName: string) => void;
  /** Returns to the hero gallery. */
  onBack?: () => void;
}

type AugSort = "hex_score" | "win_rate" | "games";

const ItemChip: React.FC<{ item: FormulaItemRef; core?: boolean }> = ({ item, core }) => (
  <span className={`item-chip ${core ? "core" : ""}`} title={item.winRate != null ? `胜率 ${pct(item.winRate)}` : item.name}>
    <img src={getItemIconUrl(item.id)} onError={imgFallback()} alt="" loading="lazy" />
    <span>{item.name}</span>
  </span>
);

export const RecommendView: React.FC<RecommendViewProps> = ({ db, heroName, onSelectHero, onBack }) => {
  const [rarityFilter, setRarityFilter] = useState("全部");
  const [searchText, setSearchText] = useState("");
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
  const splash = heroObj ? splashSources(heroObj.id, heroObj.ddragon_key) : null;

  const filteredAugs = useMemo(() => {
    const q = searchText.trim().toLowerCase();
    return heroAugs
      .filter((row) => {
        if (rarityFilter !== "全部" && !row.rarity.includes(rarityFilter)) return false;
        return !q || row.augment_name.toLowerCase().includes(q);
      })
      .sort((a, b) => Number(b[sortBy] || 0) - Number(a[sortBy] || 0));
  }, [heroAugs, rarityFilter, searchText, sortBy]);

  const counters = formula?.counterOptions;
  const counterRows: Array<[string, FormulaItemRef | null | undefined]> = counters
    ? [
        ["重伤", counters.antiHeal],
        ["护甲", counters.armor],
        ["魔抗", counters.magicResist],
        ["穿透", counters.penetration],
        ["护甲鞋", counters.armorBoots],
        ["魔抗鞋", counters.mrBoots],
      ]
    : [];

  return (
    <>
      <div className="page-head">
        <div className="row">
          {onBack && (
            <button className="btn ghost sm" onClick={onBack}>
              <ArrowLeft size={14} /> 返回图鉴
            </button>
          )}
          <div>
            <h1 className="page-title">深度构筑</h1>
            <div className="page-sub">
              Patch {db.patch} · 海克斯梯度、公式出装、技能路线与针对装
            </div>
          </div>
        </div>
        <select className="hex-select" value={activeName} onChange={(e) => onSelectHero(e.target.value)}>
          {db.champions.map((c) => (
            <option key={c.id} value={c.hero}>
              {c.hero} · {pct(c.win_rate)}
            </option>
          ))}
        </select>
      </div>

      {heroObj && splash && tier && (
        <div className="hero-cinema-card compact">
          <img key={splash.src} className="cinema-img" src={splash.src} onError={splash.onError} alt="" />
          <div className="cinema-scrim" />
          <div className="cinema-top">
            <span className="frosted-tag prism">{tier.label}</span>
            <span className="frosted-tag">{heroObj.games.toLocaleString()} 场样本</span>
          </div>
          <div className="cinema-bottom">
            <div>
              <div className="cinema-en">
                {(heroObj.ddragon_key || "").toUpperCase()}
                {heroObj.roles?.length ? ` · ${heroObj.roles.join(" / ")}` : ""}
              </div>
              <div className="cinema-cn">{heroObj.hero}</div>
            </div>
            <div className="cinema-kpis">
              <div className="cinema-kpi-box">
                <div className="ck-lbl">全服胜率</div>
                <div className="ck-val highlight">{pct(heroObj.win_rate)}</div>
              </div>
              <div className="cinema-kpi-box">
                <div className="ck-lbl">登场率</div>
                <div className="ck-val">{pct(heroObj.pick_rate)}</div>
              </div>
              <div className="cinema-kpi-box">
                <div className="ck-lbl">综合指数</div>
                <div className="ck-val">{tier.tier === "insufficient" ? "—" : heroObj.hex_score.toFixed(1)}</div>
              </div>
            </div>
          </div>
        </div>
      )}

      <div className="detail-grid">
        <div className="glass-card">
          <div className="gc-head">
            <span className="gc-title">
              海克斯梯度 <span className="gc-sub">{filteredAugs.length} 张</span>
            </span>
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
            <label className="search-pill-box" style={{ flex: 1, minWidth: 180 }}>
              <Search size={14} />
              <input value={searchText} onChange={(e) => setSearchText(e.target.value)} placeholder="筛选海克斯名称…" />
            </label>
            <div className="chip-bar">
              {["全部", "棱彩", "黄金", "白银"].map((r) => (
                <button key={r} className={`r-chip ${rarityFilter === r ? "active" : ""}`} onClick={() => setRarityFilter(r)}>
                  {r}
                </button>
              ))}
            </div>
          </div>

          <div className="aug-table-list">
            <div className="aug-row head">
              <span>#</span>
              <span>海克斯</span>
              <span>评级</span>
              <span>胜率</span>
              <span>净胜率</span>
              <span>样本</span>
              <span>常见装备</span>
            </div>
            {filteredAugs.length === 0 && <div className="empty-state">这个英雄没有符合条件的海克斯记录</div>}
            {filteredAugs.map((row, idx) => {
              const t = getRowTierMeta(row.hex_score, row.games);
              return (
                <div key={`${row.augment_id}-${idx}`} className="aug-row">
                  <span className="num muted">{idx + 1}</span>
                  <span className="name">
                    <span className={`rarity-gem ${rarityClass(row.rarity)}`} />
                    <span>{row.augment_name}</span>
                  </span>
                  <span>
                    <span className="tier-pill" style={{ background: t.bg, color: t.color }}>
                      {t.tier === "insufficient" ? t.label : `${t.label} ${row.hex_score.toFixed(1)}`}
                    </span>
                  </span>
                  <span className="num">{pct(row.win_rate)}</span>
                  <span className={`num ${row.delta_win_rate >= 0 ? "pos-text" : "neg-text"}`}>
                    {signedPct(row.delta_win_rate)}
                  </span>
                  <span className="num muted">{compactCount(row.games)}</span>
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
              );
            })}
          </div>
        </div>

        <div className="stack" style={{ gap: 16 }}>
          <div className="glass-card">
            <div className="gc-head">
              <span className="gc-title">公式出装</span>
              <span className="gc-sub">{formula?.label || "暂无出装数据"}</span>
            </div>
            {formula ? (
              <>
                {formula.starterItems.length > 0 && (
                  <div className="stack" style={{ gap: 6 }}>
                    <span className="gc-sub">
                      出门装{formula.starterSource === "curated" ? "（人工整理）" : ""}
                    </span>
                    <div className="item-flow">
                      {formula.starterItems.map((it, i) => (
                        <ItemChip key={`st-${i}`} item={it} />
                      ))}
                    </div>
                  </div>
                )}
                <div className="stack" style={{ gap: 6 }}>
                  <span className="gc-sub">核心装备</span>
                  <div className="item-flow">
                    {formula.coreItems.map((it, i) => (
                      <React.Fragment key={`co-${i}`}>
                        {i > 0 && <span className="arrow-sep">›</span>}
                        <ItemChip item={it} core />
                      </React.Fragment>
                    ))}
                  </div>
                </div>
                {formula.boots && (
                  <div className="stack" style={{ gap: 6 }}>
                    <span className="gc-sub">最常用鞋子</span>
                    <div className="item-flow">
                      <ItemChip item={formula.boots} />
                    </div>
                  </div>
                )}
              </>
            ) : (
              <div className="empty-state">这个英雄暂无出装数据</div>
            )}
          </div>

          <div className="glass-card">
            <div className="gc-head">
              <span className="gc-title">技能路线</span>
              {skillOrder && (
                <span className="gc-sub">
                  {compactCount(skillOrder.games)}场 · 胜率 {pct(skillOrder.win_rate)}
                </span>
              )}
            </div>
            {skillOrder ? (
              <>
                <div className="skill-pill-row">
                  <span style={{ fontSize: 12, fontWeight: 600 }}>主升 / 副升</span>
                  <div className="skill-keys">
                    <span className="kcap main">{skillOrder.order[0]}</span>
                    <span>›</span>
                    <span className="kcap">{skillOrder.order[1]}</span>
                  </div>
                </div>
                <div className="skill-seq" aria-label="1-18 级加点">
                  {skillOrder.seq.split("").map((k, i) => (
                    <span
                      key={i}
                      className={`kcap sm ${k === "R" ? "r" : k === skillOrder.order[0] ? "main" : ""}`}
                      title={`${i + 1} 级`}
                    >
                      {k}
                    </span>
                  ))}
                </div>
              </>
            ) : (
              <div className="empty-state">暂无技能加点数据</div>
            )}
          </div>

          {counterRows.some(([, it]) => it) && (
            <div className="glass-card">
              <div className="gc-head">
                <span className="gc-title">针对装备备选</span>
                <span className="gc-sub">本英雄各类最常出</span>
              </div>
              <div className="build-grid-6">
                {counterRows.map(([label, it]) =>
                  it ? (
                    <div key={label} className="b-item-card" title={it.name}>
                      <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" loading="lazy" />
                      <span className="b-item-name">{it.name}</span>
                      <span className="b-item-sub">
                        {label}
                        {it.delta != null ? ` ${signedPct(it.delta)}` : ""}
                      </span>
                    </div>
                  ) : null
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </>
  );
};
