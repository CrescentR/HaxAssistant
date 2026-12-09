import React, { useEffect, useMemo, useState } from "react";
import { ArrowRight, Flame, Search, ShieldAlert } from "lucide-react";
import type { LoadedHexBoxDatabase } from "../api/dataService";
import type { AugmentCatalogEntry, ChampionSummary } from "../types/hexbox";
import {
  compactCount,
  getItemIconUrl,
  getRowTierMeta,
  iconSources,
  imgFallback,
  MIN_GAMES,
  pct,
  rarityClass,
  signedPct,
  splashSources,
} from "../utils/hexScore";
import { GaugeRing, SecTitle, SkillKeycaps, TierBadge } from "./brassParts";

interface Props {
  db: LoadedHexBoxDatabase;
  onSelectHero: (heroName: string) => void;
}

type Board = "heroes" | "augments";
type HeroSort = "win_rate" | "hex_score" | "pick_rate" | "games";
type AugSort = "win_rate" | "hex_score" | "pick_rate" | "games";

const ROLES = ["全部", "战士", "法师", "射手", "刺客", "坦克", "辅助"];
const RARITIES = ["全部", "棱彩", "黄金", "白银"];
const SORTS: Array<[HeroSort, string]> = [
  ["win_rate", "胜率"],
  ["hex_score", "指数"],
  ["pick_rate", "登场率"],
  ["games", "场次"],
];

const matchesQuery = (c: ChampionSummary, q: string) =>
  !q ||
  c.hero.toLowerCase().includes(q) ||
  (c.full_name ?? "").toLowerCase().includes(q) ||
  (c.ddragon_key ?? "").toLowerCase().includes(q) ||
  (c.search_terms ?? []).some((t) => t.toLowerCase().includes(q));

export const HexdataDataView: React.FC<Props> = ({ db, onSelectHero }) => {
  const [board, setBoard] = useState<Board>("heroes");
  const [query, setQuery] = useState("");
  const [role, setRole] = useState("全部");
  const [rarity, setRarity] = useState("全部");
  const [heroSort, setHeroSort] = useState<HeroSort>("win_rate");
  const [augSort, setAugSort] = useState<AugSort>("win_rate");
  const [activeHeroId, setActiveHeroId] = useState<string>("");
  const [activeAugId, setActiveAugId] = useState<string>("");

  const totalGames = useMemo(() => db.champions.reduce((s, c) => s + (c.games || 0), 0), [db.champions]);

  const heroes = useMemo(() => {
    const q = query.trim().toLowerCase();
    return db.champions
      .filter((c) => (role === "全部" || c.roles?.includes(role)) && matchesQuery(c, q))
      .sort((a, b) => Number(b[heroSort] || 0) - Number(a[heroSort] || 0));
  }, [db.champions, query, role, heroSort]);

  const augments = useMemo(() => {
    const q = query.trim().toLowerCase();
    return db.augments
      .filter((a) => {
        if (rarity !== "全部" && !a.rarity?.includes(rarity)) return false;
        if (!q) return true;
        return (
          a.augment_name.toLowerCase().includes(q) ||
          a.english_name?.toLowerCase().includes(q) ||
          a.description?.toLowerCase().includes(q)
        );
      })
      .sort((a, b) => Number(b[augSort] || 0) - Number(a[augSort] || 0));
  }, [db.augments, query, rarity, augSort]);

  // Keep a selection that is visible; fall back to the top row of the current list.
  useEffect(() => {
    if (heroes.length > 0 && !heroes.some((h) => h.id === activeHeroId)) setActiveHeroId(heroes[0].id);
  }, [heroes, activeHeroId]);
  useEffect(() => {
    if (augments.length > 0 && !augments.some((a) => a.id === activeAugId)) setActiveAugId(augments[0].id);
  }, [augments, activeAugId]);

  const activeHero = heroes.find((h) => h.id === activeHeroId) ?? heroes[0];
  const activeHeroRank = activeHero ? heroes.indexOf(activeHero) + 1 : 0;
  const activeAug = augments.find((a) => a.id === activeAugId) ?? augments[0];

  return (
    <div className="heroes-bento">
      <aside className="glass-card roster-card">
        <div className="gc-head">
          <h1 className="roster-title">{board === "heroes" ? "版本强度榜" : "海克斯价值榜"}</h1>
          <span className="roster-meta">
            {board === "heroes"
              ? `${compactCount(totalGames)}场 · ${heroes.length}/${db.champions.length}`
              : `${augments.length}/${db.augments.length} 张`}
          </span>
        </div>

        <div className="segmented board-switch" role="tablist" aria-label="榜单">
          <button
            role="tab"
            aria-selected={board === "heroes"}
            className={`seg-btn ${board === "heroes" ? "active" : ""}`}
            onClick={() => setBoard("heroes")}
          >
            英雄榜
          </button>
          <button
            role="tab"
            aria-selected={board === "augments"}
            className={`seg-btn ${board === "augments" ? "active" : ""}`}
            onClick={() => setBoard("augments")}
          >
            海克斯榜
          </button>
        </div>

        <label className="search-pill-box">
          <Search size={14} />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={board === "heroes" ? "搜索英雄、称号或英文名…" : "搜索海克斯名称或效果…"}
          />
        </label>

        <div className="roster-controls">
          <div className="chip-bar">
            {(board === "heroes" ? ROLES : RARITIES).map((r) => {
              const on = board === "heroes" ? role === r : rarity === r;
              return (
                <button
                  key={r}
                  className={`r-chip ${on ? "active" : ""}`}
                  onClick={() => (board === "heroes" ? setRole(r) : setRarity(r))}
                >
                  {r}
                </button>
              );
            })}
          </div>
        </div>
        <div className="sort-links" aria-label="排序">
          <span className="sort-lbl">排序</span>
          {SORTS.map(([k, lbl]) => {
            const on = board === "heroes" ? heroSort === k : augSort === k;
            return (
              <button
                key={k}
                className={`sort-link ${on ? "active" : ""}`}
                onClick={() => (board === "heroes" ? setHeroSort(k) : setAugSort(k))}
              >
                {lbl}
              </button>
            );
          })}
        </div>

        <div className="roster-head" aria-hidden="true">
          <span>#</span>
          <span />
          <span>名称</span>
          <span>胜率</span>
          <span>{board === "heroes" ? "登场" : "选取"}</span>
          <span>TIER</span>
        </div>
        <div className="roster-list">
          {board === "heroes" &&
            heroes.map((h, idx) => {
              const tier = getRowTierMeta(h.hex_score, h.games);
              const icon = iconSources(h.id, h.ddragon_key);
              return (
                <button
                  key={h.id}
                  type="button"
                  className={`h-tile ${idx < 3 ? "top3" : ""} ${activeHero?.id === h.id ? "active" : ""}`}
                  onClick={() => setActiveHeroId(h.id)}
                  onDoubleClick={() => onSelectHero(h.hero)}
                >
                  <span className="h-rank">{String(idx + 1).padStart(2, "0")}</span>
                  <span className="h-pic-wrap">
                    <img className="h-pic" src={icon.src} onError={icon.onError} alt="" loading="lazy" />
                  </span>
                  <span className="h-info">
                    <span className="h-name-row">
                      <span className="h-cn">{h.hero}</span>
                    </span>
                    <span className="h-en">{(h.ddragon_key || "").toUpperCase() || h.roles?.join("/")}</span>
                    <span className="h-score-bar" title={`HexScore ${h.hex_score.toFixed(1)}`}>
                      <span style={{ width: `${tier.tier === "insufficient" ? 0 : Math.max(4, ((h.hex_score - 30) / 69) * 100)}%` }} />
                    </span>
                  </span>
                  <span className="h-wr-block">
                    <div className="h-wr-num">{pct(h.win_rate)}</div>
                    <div className="h-pick-mini">胜率</div>
                  </span>
                  <span className="h-wr-block">
                    <div className="h-pk-num">{pct(h.pick_rate)}</div>
                    <div className="h-pick-mini">登场</div>
                  </span>
                  <TierBadge tier={tier} />
                </button>
              );
            })}

          {board === "augments" &&
            augments.map((a, idx) => {
              const tier = getRowTierMeta(a.hex_score, a.games);
              return (
                <button
                  key={a.id}
                  type="button"
                  className={`h-tile ${idx < 3 ? "top3" : ""} ${activeAug?.id === a.id ? "active" : ""}`}
                  onClick={() => setActiveAugId(a.id)}
                >
                  <span className="h-rank">{String(idx + 1).padStart(2, "0")}</span>
                  <span className={`h-pic-wrap aug-gem-cell ${rarityClass(a.rarity)}`}>
                    <span className={`rarity-gem ${rarityClass(a.rarity)}`} style={{ width: 16, height: 16 }} />
                  </span>
                  <span className="h-info">
                    <span className="h-name-row">
                      <span className="h-cn">{a.augment_name}</span>
                    </span>
                    <span className="h-en">
                      {a.rarity} · {compactCount(a.games)}场
                    </span>
                  </span>
                  <span className="h-wr-block">
                    <div className="h-wr-num">{a.games > 0 ? pct(a.win_rate) : "—"}</div>
                    <div className="h-pick-mini">胜率</div>
                  </span>
                  <span className="h-wr-block">
                    <div className="h-pk-num">{pct(a.pick_rate, 2)}</div>
                    <div className="h-pick-mini">选取</div>
                  </span>
                  <TierBadge tier={tier} />
                </button>
              );
            })}

          {(board === "heroes" ? heroes.length : augments.length) === 0 && (
            <div className="empty-state">没有符合条件的{board === "heroes" ? "英雄" : "海克斯"}</div>
          )}
        </div>
      </aside>

      <div className="bento-right">
        {board === "heroes" && activeHero && (
          <HeroSpotlight db={db} hero={activeHero} rank={activeHeroRank} onOpenDetail={onSelectHero} />
        )}
        {board === "augments" && activeAug && <AugmentSpotlight db={db} augment={activeAug} />}
        <DataSourceCard db={db} totalGames={totalGames} />
      </div>
    </div>
  );
};

const HeroSpotlight: React.FC<{
  db: LoadedHexBoxDatabase;
  hero: ChampionSummary;
  rank: number;
  onOpenDetail: (heroName: string) => void;
}> = ({ db, hero, rank, onOpenDetail }) => {
  const tier = getRowTierMeta(hero.hex_score, hero.games);
  const splash = splashSources(hero.id, hero.ddragon_key);
  const formula = db.formulaItemsByHero[hero.hero] || db.formulaItemsByHero[hero.id];
  const skill = db.skillOrdersByHeroId[hero.id];

  const coreAugs = useMemo(
    () =>
      [...(db.heroAugmentStats[hero.hero] || [])]
        .filter((r) => r.games >= MIN_GAMES)
        .sort((a, b) => b.hex_score - a.hex_score)
        .slice(0, 5),
    [db.heroAugmentStats, hero.hero]
  );

  const buildItems = useMemo(() => {
    if (!formula) return [];
    const list = [...formula.coreItems];
    if (formula.boots && !list.some((i) => i.id === formula.boots!.id)) list.splice(1, 0, formula.boots);
    return list.slice(0, 6);
  }, [formula]);

  return (
    <>
      <div className="hero-cinema-card framed">
        <img key={splash.src} className="cinema-img" src={splash.src} onError={splash.onError} alt="" />
        <div className="cinema-scrim" />
        <span className="frame-corner tl" />
        <span className="frame-corner tr" />
        <span className="frame-corner bl" />
        <span className="frame-corner br" />
        <div className="cinema-top">
          <span className="frosted-tag prism">
            NO.{String(rank).padStart(2, "0")} · {tier.label}
          </span>
          <span className="frosted-tag">{hero.games.toLocaleString()} 场样本</span>
        </div>
        <div className="cinema-bottom">
          <div style={{ minWidth: 0 }}>
            <div className="cinema-en">
              {(hero.ddragon_key || hero.full_name || "").toUpperCase()}
              {hero.roles?.length ? ` · ${hero.roles.join(" / ")}` : ""}
            </div>
            <div className="cinema-cn">{hero.hero}</div>
          </div>
          <div className="cinema-kpis">
            <div className="cinema-kpi-box">
              <GaugeRing value={Math.min(1, Math.max(0, (hero.win_rate - 0.4) / 0.2))} size={40} />
              <div>
                <div className="ck-lbl">全服胜率</div>
                <div className="ck-val highlight">{pct(hero.win_rate)}</div>
              </div>
            </div>
            <div className="cinema-kpi-box">
              <GaugeRing value={Math.min(1, hero.pick_rate / 0.15)} size={40} />
              <div>
                <div className="ck-lbl">登场率</div>
                <div className="ck-val">{pct(hero.pick_rate)}</div>
              </div>
            </div>
            <div className="cinema-kpi-box">
              <GaugeRing value={tier.tier === "insufficient" ? 0 : (hero.hex_score - 30) / 69} size={40} />
              <div>
                <div className="ck-lbl">综合指数</div>
                <div className="ck-val">{tier.tier === "insufficient" ? "—" : hero.hex_score.toFixed(1)}</div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div className="bento-sub-grid">
        <div className="glass-card">
          <div className="gc-head">
            <SecTitle cn="核心推荐海克斯" en="Top 5 Augments" />
            <span className="gc-sub">按本英雄评分排序</span>
          </div>
          <div className="aug-stack">
            {coreAugs.length === 0 && <div className="empty-state">这个英雄还没有足够样本的海克斯记录</div>}
            {coreAugs.map((row, i) => {
              const t = getRowTierMeta(row.hex_score, row.games);
              return (
                <div key={row.augment_id} className={`aug-tile ${rarityClass(row.rarity)}`}>
                  <TierBadge tier={t} className="sm" />
                  <div className="aug-t-main">
                    <div className="aug-t-name">{row.augment_name}</div>
                    <div className="aug-t-note">
                      #{i + 1} · {row.rarity} · 胜率 {pct(row.win_rate)} · {compactCount(row.games)}场
                    </div>
                  </div>
                  <div className="aug-t-right">
                    <div className={`aug-t-delta ${row.delta_win_rate >= 0 ? "pos-text" : "neg-text"}`}>
                      {signedPct(row.delta_win_rate)}
                    </div>
                    <div className="aug-t-rank">
                      HexScore {row.hex_score.toFixed(1)}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        <div className="glass-card">
          <div className="gc-head">
            <SecTitle cn="主流公式出装 & 技能加点" en="Build · Skills" />
            <span className="gc-sub">{formula?.label || "暂无出装数据"}</span>
          </div>
          <div className="skill-pill-row">
            {skill?.order ? (
              <>
                <SkillKeycaps order={skill.order} />
                <div className="skill-cap-note">
                  <span className="sec-en">Skills</span>
                  <span>技能加点 · 胜率 {pct(skill.win_rate)}</span>
                </div>
              </>
            ) : (
              <span className="muted">暂无技能加点数据</span>
            )}
          </div>
          {buildItems.length > 0 ? (
            <div className="build-grid-6">
              {buildItems.map((it) => (
                <div key={it.id} className="b-item-card" title={it.name}>
                  <img src={getItemIconUrl(it.id)} onError={imgFallback()} alt="" loading="lazy" />
                  <span className="b-item-name">{it.name}</span>
                  {it.winRate != null && <span className="b-item-sub">{pct(it.winRate)}</span>}
                </div>
              ))}
            </div>
          ) : (
            <div className="empty-state">暂无出装数据</div>
          )}
          <button className="btn primary" onClick={() => onOpenDetail(hero.hero)}>
            查看完整深度构筑 <ArrowRight size={14} />
          </button>
        </div>
      </div>
    </>
  );
};

const AugmentSpotlight: React.FC<{ db: LoadedHexBoxDatabase; augment: AugmentCatalogEntry }> = ({ db, augment }) => {
  const tier = getRowTierMeta(augment.hex_score, augment.games);
  const shifts = db.stageShifts[augment.augment_name] || {};
  const links = db.mechanicPairs.links.filter(
    (l) => l.aName === augment.augment_name || l.bName === augment.augment_name
  );
  const conflicts = db.mechanicPairs.conflicts.filter(
    (c) => c.aName === augment.augment_name || c.bs.some((b) => b.name === augment.augment_name)
  );
  const bestHeroes = useMemo(() => {
    const rows: Array<{ hero: string; id: string; key?: string; score: number; wr: number; games: number }> = [];
    for (const c of db.champions) {
      const row = (db.heroAugmentStats[c.hero] || []).find((r) => r.augment_name === augment.augment_name);
      if (row && row.games >= MIN_GAMES) {
        rows.push({ hero: c.hero, id: c.id, key: c.ddragon_key, score: row.hex_score, wr: row.win_rate, games: row.games });
      }
    }
    return rows.sort((a, b) => b.score - a.score).slice(0, 6);
  }, [db.champions, db.heroAugmentStats, augment.augment_name]);

  return (
    <>
      <div className="glass-card">
        <div className="gc-head">
          <div className="row">
            <span className={`rarity-gem ${rarityClass(augment.rarity)}`} />
            <span className="page-title" style={{ fontSize: 22 }}>
              {augment.augment_name}
            </span>
            <span className="tag">{augment.rarity}</span>
            <span className="tier-pill" style={{ background: tier.bg, color: tier.color }}>
              {tier.tier === "insufficient" ? tier.label : `${tier.label} · ${augment.hex_score.toFixed(1)}`}
            </span>
          </div>
          <span className="gc-sub">{augment.english_name}</span>
        </div>
        {augment.description && <div className="spot-desc">{augment.description}</div>}
        <div className="stat-grid-4">
          <div className="stat-cell">
            <span className="stat-lbl">全局胜率</span>
            <span className="stat-val">{augment.games > 0 ? pct(augment.win_rate) : "—"}</span>
          </div>
          <div className="stat-cell">
            <span className="stat-lbl">选取率</span>
            <span className="stat-val">{pct(augment.pick_rate, 2)}</span>
          </div>
          <div className="stat-cell">
            <span className="stat-lbl">样本场次</span>
            <span className="stat-val">{compactCount(augment.games)}</span>
          </div>
          <div className="stat-cell">
            <span className="stat-lbl">各轮参考（16.21 全局）</span>
            <span className="stat-val" style={{ fontSize: 12, fontFamily: "var(--font-mono)" }}>
              {[1, 2, 3, 4]
                .filter((s) => shifts[s] !== undefined)
                .map((s) => `R${s} ${signedPct(shifts[s])}`)
                .join(" · ") || "—"}
            </span>
          </div>
        </div>
      </div>

      <div className="bento-sub-grid">
        <div className="glass-card">
          <div className="gc-head">
            <span className="gc-title">最适配英雄</span>
            <span className="gc-sub">按英雄专属评分</span>
          </div>
          <div className="aug-stack">
            {bestHeroes.length === 0 && <div className="empty-state">没有英雄达到样本门槛</div>}
            {bestHeroes.map((h) => {
              const icon = iconSources(h.id, h.key);
              return (
                <div key={h.id} className="aug-tile">
                  <div className="row" style={{ flexWrap: "nowrap", minWidth: 0 }}>
                    <img className="icon-img hero-avatar-sm" src={icon.src} onError={icon.onError} alt="" />
                    <div className="aug-t-main">
                      <div className="aug-t-name">{h.hero}</div>
                      <div className="aug-t-note">{compactCount(h.games)}场</div>
                    </div>
                  </div>
                  <div className="aug-t-right">
                    <div className="aug-t-delta">{pct(h.wr)}</div>
                    <div className="aug-t-rank">评分 {h.score.toFixed(1)}</div>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
        <div className="glass-card">
          <div className="gc-head">
            <span className="gc-title">机制联动与冲突</span>
            <span className="gc-sub">
              {links.length} 联动 · {conflicts.length} 冲突
            </span>
          </div>
          {links.length + conflicts.length === 0 && <div className="empty-state">暂无已整理的联动或冲突</div>}
          {links.slice(0, 5).map((l, i) => (
            <div key={`l-${i}`} className="alert-box ok">
              <Flame size={13} />
              <span>
                【{l.aName === augment.augment_name ? l.bName : l.aName}】{l.family} · {l.reason}
              </span>
            </div>
          ))}
          {conflicts.slice(0, 4).map((c, i) => (
            <div key={`c-${i}`} className="alert-box warn">
              <ShieldAlert size={13} />
              <span>
                {c.rule} · {c.reason}
              </span>
            </div>
          ))}
        </div>
      </div>
    </>
  );
};

const DataSourceCard: React.FC<{ db: LoadedHexBoxDatabase; totalGames: number }> = ({ db, totalGames }) => {
  const stages = (db.augmentRarity?.stages || []) as Array<{
    stage: number;
    rarities?: Array<{ rarity: string; probability?: number }>;
  }>;
  return (
    <div className="glass-card tight">
      <div className="gc-head">
        <span className="gc-title">数据口径</span>
        <span className="gc-sub">
          Patch {db.patch} · 更新 {db.reportDate}
        </span>
      </div>
      <div className="kpi-strip">
        <span>
          英雄 <strong>{db.champions.length}</strong>
        </span>
        <span>
          海克斯 <strong>{db.augments.length}</strong>
        </span>
        <span>
          英雄场次合计 <strong>{compactCount(totalGames)}</strong>
        </span>
        {db.dataAttribution && <span>{db.dataAttribution}</span>}
      </div>
      {stages.length > 0 && (
        <div className="kpi-strip">
          {stages.map((st) => (
            <span key={st.stage}>
              R{st.stage}{" "}
              {(st.rarities || [])
                .map((r) => `${r.rarity} ${pct(Number(r.probability || 0), 0)}`)
                .join(" / ")}
            </span>
          ))}
        </div>
      )}
    </div>
  );
};
