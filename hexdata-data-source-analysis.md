# Hexdata 数据源逆向分析：为什么复刻版“只能算能用”，以及怎么换掉数据层

分析对象：HexBox 1.1.3 / 1.1.4 客户端、hexdata.com.cn 公开数据面、`D:\MyCode\Hex\HaxAssistant` 复刻版。
分析时间：2026-12-08。线上快照：`union-1623-web-60159ff20a34a69e`（16.23，2026-12-07 生成）。

---

## 0. 结论

**瓶颈确实在数据，而且不是“数据少”，是“数据是合成的”。**

1. 复刻版 `data/hero_augment_stats.json` 共 7432 行、173 个英雄（每英雄 40–49 行）。其中 **5774 行 `games=6600`、1031 行 `games=5480`**，合计 91.6%；全部 7432 行只有 618 个不同的 `games` 取值。真实 16.23 分片里，单个英雄就有 115–137 条 augment 记录，`games` 从 30 连续分布到 1,978,441。
2. 复刻版全库只出现 **154 个 augment id**（16.23 实际 234 个）。寒冰射手 49 条记录里只有 25 个能和真实分片对上；真实前 6 大热门 augment 里有 5 个根本不在你的数据里：

   | augment | id | 真实场次 | 真实胜率 | 在你的数据里 |
   |---|---:|---:|---:|---|
   | 缩小引擎 | 1373 | 1,978,441 | 45.24% | 否 |
   | 循环往复 | 1068 | 1,696,607 | 44.21% | 否 |
   | 奥术公理 | 3118 | 1,483,355 | 41.83% | 否 |
   | 大法师 | 2087 | 1,355,013 | 61.13% | 是 |
   | 终极循环往复 | 3055 | 1,326,939 | 43.07% | 否 |
   | 质变：棱彩阶 | 1238 | 1,220,401 | 43.75% | 否 |

3. `hex_score` 是 `delta_win_rate` 的线性映射：寒冰射手 **hex = 27.2 + 426 × delta**；逐英雄相关系数 0.99–1.00。它完全不看样本量，所以 30 场 56.7% 的样本会被当成“强卡”。
4. 同一英雄所有 augment 的 `top_items` **完全相同**（寒冰射手 49/49 行共用同一份 4 件装备和同一组胜率），没有按 augment 条件化。
5. 其他文件同样是模板数据：`augments_full.json` 的 `games` 只有 5 个取值（53k/81k/109k/137k/165k）；`hero_augment_trios.json` 865 行里 848 行 `games=1650`，851 行 `reason` 是同一句“高分海克斯组合，兼顾伤害曲线与容错”。
6. **更新链路已死**：`/api/hexdata/runtime-bundle` 现在返回 `410 Gone`，`/api/hexdata/meta` 里已经没有 `bundle` 字段（只有 `corePayloadHash` / `snapshotId` / 策略文档）。复刻版 `sync_runtime_bundle` 永远拉不到新数据，只能一直用仓库里这套合成文件。
7. **真实数据是公开的**：16.23 改成按英雄分片，`/data/hero-augment-items/index.json` + `/{heroId}.json` 匿名可取，带 ETag/304 和 600 秒缓存。单个英雄 0.6–1.0 MB，包含 hero×augment 胜率、augment 条件装备、条件适配效应、终局三件套。
8. **排行口径不是“按胜率”**：官方策略是 `sample_tier_then_wilson_lower_bound_v1`（样本分层 → Wilson 95% 下界 → 选取率），最小 1696 场、强推荐 6781 场。你的线性映射会把 30 场 56.7% 的卡排到第 2；真实 Wilson 下界只有 39.2%，会掉到中游。
9. **五档阈值也旧了**：真实是 85 / 73 / 63 / 48（夯 / 顶级 / 人上人 / NPC / 拉完了），复刻版用了 80 / 68 / 55 / 42，颜色也不同（`#b4520c`、`#7d6020`）。真实实现还有“<20 场 = 样本过少”。

一句话：复刻版的推荐算法本身没有大问题，问题在于喂给它的每个数字都是编的；把数据层换成下面的真实分片，同一套算法立刻能用。

---

## 1. 复刻版数据与真实数据逐项对比

| 指标 | 复刻版 `data/` | 16.23 真实分片 |
|---|---|---|
| 英雄数 | 173 | 173 |
| 每英雄 augment 行数 | 40–49 | 115–137 |
| 全库 augment id | 154 | 234（`augmentCount`），普通目录 236 |
| `games` 取值 | 618 个，91.6% 集中在 6600/5480 | 连续，30 – 1,978,441（寒冰射手） |
| `delta_win_rate` 基准 | 16.22 `champions.json` 英雄胜率（寒冰 43.125%） | 分片 `heroWins/heroGames`（寒冰 44.48%，12,551,935 场） |
| `hex_score` | 线性：27.2 + 426×delta | 对数刻度 + 样本收缩 + 84.9 封顶 |
| `top_items` | 每英雄一份，所有 augment 共用 | 每个 augment 独立 71–72 件，附 `averageIndex` |
| 终局三件套 | 865 行，848 行 `games=1650` | 每英雄 536–952 组，寒冰最小 6880、中位 19,952 场 |
| 条件适配 | 无 | 每英雄 4097 条 `adaptation`（含 SE/覆盖度/置信度） |
| 更新 | `/api/hexdata/runtime-bundle` → 410 | `/data/hero-augment-items/{id}.json` → 200 |

补充：复刻版的 `augments_full.json` 里 222 个 `augment_id` 与 16.23 `meta.augmentSemantics.ordinaryCatalog` 的 id→name **完全对齐**（0 个错位、0 个缺失）。这是好消息：分片里的 `augmentId` 可以直接 join 到你现有的名字/稀有度表，不需要重建 id 体系。

---

## 2. 当前公开数据面（2026-12-08 实测）

### 2.1 可直接匿名访问

| 路径 | 大小 | 缓存 | 内容 |
|---|---:|---|---|
| `https://hexdata.com.cn/api/hexdata/meta` | 38 KB | — | 数据契约、样本口径、全部统计策略 |
| `https://hexdata.com.cn/data/hero-augment-items/index.json` | 2,115 B | `max-age=600, swr=3600`，ETag | 173 个 heroId、快照 id、覆盖审计、融合策略 |
| `https://hexdata.com.cn/data/hero-augment-items/{heroId}.json` | 637 KB–1.05 MB | 同上，ETag | 单英雄完整统计（见 §3） |
| `https://hexdata.com.cn/data/item-rules/item_rules_v1.json` | 1,298 B | 同上 | “升级：XX”类 augment 与装备 id 的映射 |
| `https://box.hexdata.com.cn/v1/web/hexdata/bands.json` | 23 KB | — | 173 英雄 × 3 个分层（pentakill / kda / other）的场次与胜场 |
| `https://box.hexdata.com.cn/v1/web/hexdata/destiny.json` | 189 KB | — | augment 3081 的 “destiny” 模型：lobby 1800+，2,548,289 场，172 英雄 × 114 装备 |
| `https://box.hexdata.com.cn/v1/web/hexdata/standard/arurf/heroes/arurf-hero-{id}.json?view=summary` | ~6 KB | — | 无限乱斗单英雄 summary（场次、胜率、装备、符文、三件套） |

ETag 重验证实测有效：

```
GET /data/hero-augment-items/index.json
If-None-Match: "dnezpffx17k11mr"
→ 304，0 字节
```

`index.json` 的 `Last-Modified` 是 `2026-12-08 02:19:25 GMT`，说明数据仍在持续更新。

### 2.2 登录/验证后才给

| 路径 | 返回 |
|---|---|
| `GET /data/hero-augment-items`（目录，不带文件名） | `403 {"error":"data_not_public","message":"此入口不提供批量数据。请停止未经许可的自动化访问。"}` |
| `GET /data/heroes/{id}.json` | `403 {"error":"data_closed","message":"完整数据请登录 hexdata.com.cn 后在页面中查看。"}` |
| `GET /data/augments/{id}.json` | 同上 |
| `GET /data/standard-trend-reference.json` | 同上 |
| `GET /api/hexdata/heroes/{id}`、`/api/hexdata/augments/{id}`、`/api/hexdata/postmatch`、`/api/hexdata/hextech-insights` | 同上 |
| `GET /v1/web/hexdata/standard/arurf/index.json` | `401 {"error":{"code":"session_invalid"}}` |

站点自己的白名单（从 `site_main.js` 提取，`Tr()` 函数）只把这几个前缀当作“公开”：

```js
/data/hero-augment-items/{数字}.json
/data/augment-context/
/data/item-rules/
```

其余 `/data/*` 和 `/api/hexdata/{heroes,augments,postmatch,hextech-insights}` 都要登录。这解释了为什么桌面客户端只拿分片、`item-rules`、`meta` 和 `box` 上的 destiny/ARURF，而英雄详情页的 stage 数据、召唤师技能对、决策类 augment 只在网页端登录后出现。

### 2.3 已退役

| 路径 | 状态 |
|---|---|
| `/api/hexdata/runtime-bundle` | `410 Gone` |
| `/api/hexdata/meta` 里的 `bundle{sha256,bytes}` | 字段已移除 |
| `box.hexdata.com.cn/api/hexdata/meta` | `301` → `https://hexdata.com.cn/hexbox` |
| `/data/augment-context/augment_context_v1.json` | `404`（客户端代码里仍有这个 URL，失败后静默降级） |

16.23 的 meta 明确列出了被移除的聚合包：

```json
"removedAggregatePayloads": ["hero_augments.json", "augment_heroes.json", "hero_items.json"]
```

这正好对应 1.1.3 时代 `hero_augment_stats.json` 那类整包文件——现在不会再有了。

---

## 3. 分片 schema（逐字段）

### 3.1 `index.json`

```json
{
  "schemaVersion": "hexdata-hero-augment-items-index-v2",
  "sourceSnapshotId": "union-1623-web-60159ff20a34a69e",
  "heroIds": ["1", "2", "3", "..."],
  "coverage": { "augmentLimit": 256, "minimumItemGames": 20, "itemLimitPerAugment": 80 },
  "method": { "duration-item-count-overlap-v1": "...", "priorStrength": 40.0, "...": "..." },
  "coverageAudit": {
    "heroFiles": 173, "augmentGroups": 23083,
    "rawItemRows": 1335401, "adaptationRows": 398971,
    "displayAdaptationRows": 633025, "itemStatRows": 19262,
    "terminalTrioRows": 137678, "missingTerminalTrioHeroIds": []
  },
  "fusion": {
    "id": "terminal-trio-single-item-fusion-v1",
    "terminalTrioMinimumGames": 1696,
    "terminalTrioLimitPerHero": 1000,
    "significanceZ": 1.96,
    "bootsAndTaskItemsExcluded": true
  }
}
```

用途：
- `heroIds` 决定要渲染哪些英雄；
- `sourceSnapshotId` 是**版本一致性校验键**：分片里的同名字段必须与它相等；
- `coverage` 决定每个 augment 保留多少件装备、装备最低场次；
- `fusion` 决定终局三件套的最低样本与每英雄上限。

### 3.2 `{heroId}.json`

实测寒冰射手（22）637,147 B，奥术公理等 137 条 augment；黑暗之女（1）115 条。

```json
{
  "schemaVersion": "hexdata-hero-augment-items-v2",
  "heroId": "22",
  "sourceSnapshotId": "union-1623-web-60159ff20a34a69e",
  "coverage": { "augmentLimit": 256, "minimumItemGames": 20, "itemLimitPerAugment": 80 },
  "heroGames": 12551935,
  "heroWins": 5583618,
  "itemGamesFloor": 340,
  "augments": [
    {
      "augmentId": 2087,
      "games": 1355013,
      "wins": 828348,
      "items": [
        { "itemId": "3031", "games": 898396, "wins": 530000, "averageIndex": 3.2 }
      ],
      "adaptations": [
        { "itemId": "2503", "adaptation": -0.006235, "standardError": 0.001327,
          "coverage": 0.996829, "confidence": "high" }
      ],
      "displayAdaptations": "Lz4ACEKRAA8xgwAIP63/DT3t/w07df8LNXQACkZX/..."
    }
  ],
  "overallItems": [
    { "itemId": "2065", "adaptation": -0.00349, "standardError": 0.007669,
      "coverage": 0.953196, "confidence": "medium" }
  ],
  "itemStats": [ { "itemId": "3118", "games": 8588696, "wins": 3790264 } ],
  "terminalItemTrios": [
    { "itemIds": ["3118", "4005", "4628"], "games": 5503053, "wins": 2439295 }
  ],
  "method": { "...": "..." }
}
```

字段语义：

| 字段 | 含义 | 用法 |
|---|---|---|
| `heroGames` / `heroWins` | 该英雄在 16.23 样本内的对局数与胜场 | 算 `heroWinRate = heroWins/heroGames`，作为 delta 基准 |
| `augments[].games/wins` | 该英雄选到该 augment 的对局数与胜场 | `winRate = wins/games`，`delta = winRate - heroWinRate` |
| `items[]` | 该 augment + 该装备同时出现的对局 | `win_rate = wins/games`；`averageIndex` 是平均格位/购买序 |
| `adaptations[]` | 条件适配效应（带标准误、覆盖度、置信档） | 装备推荐的主信号；`high`/`medium` 才用 |
| `overallItems` | 英雄级装备适配（不分 augment） | 没有 augment 条件时的兜底 |
| `itemStats[]` | 英雄级装备出场/胜场（不分 augment） | 计算“带与不带”的基础量 |
| `terminalItemTrios[]` | 终局同时持有的三件非鞋成装 | 出装三件套推荐 |
| `displayAdaptations` | base64 压缩的展示用 id 序列 | 可忽略，不影响计算 |

两个 id 命名空间会撞车：`3118` 既是 augment“奥术公理”，也是装备“残疫”。解析时必须把 `augmentId` 当 augment、把 `itemId` 当装备，不能共用一张表。

寒冰射手分片的实测覆盖：

- 137 条 augment，全部能 join 到 `meta.ordinaryCatalog` 的名字（137/137）；
- 95 个不同装备 id，全部能 join 到 1.1.3 自带的 `item_names.json`（95/95）；
- `terminalItemTrios` 952 组（上限 1000），最小 6,880 场，中位 19,952 场；
- `adaptations` 4,097 条（每 augment 中位 31 条）：`high` 2,009 / `medium` 1,294 / `low` 794；`adaptation` 中位 -1.07pp，标准误中位 0.52pp，覆盖度中位 0.975。

黑暗之女（1）对照：`heroGames=1,814,453`，115 条 augment，536 组三件套，112 条 `itemStats`，没有 `itemGamesFloor` 字段（可选）。

---

## 4. 16.23 的统计口径（meta 原文）

### 4.1 样本

```json
"reportPatch": "16.23",
"sampleScope": {
  "queueId": 2400,
  "platform": "CQ100+GZ100+HN1+HN10+NJ100+TJ100+TJ101",
  "windowStartUtc": "2026-11-19 07:05:34.492+08",
  "windowEndUtc": "2026-12-07 11:52:00.416+08",
  "eligibleMatches": 81753335,
  "participantRows": 817533350,
  "snapshotMatches": 84312630,
  "minimumGameDurationSeconds": 240,
  "excludedMatchesAtOrBelowMinimumDuration": 2554440,
  "allowPublish": false,
  "candidateStatus": "sealed_candidate_collection_unchanged",
  "rankCertification": "not_available"
}
```

要点：
- 只有 **queue 2400（海克斯大乱斗）**，七个腾讯大区，不是全量国服；
- `allowPublish=false`：这是“封存候选集”，不是官方发布口径；
- 对局时长 ≤240 秒被排除；不完整对局排除；
- `uniquePlayers=0`（没有去重玩家数）；
- 英雄/装备/强化符文的 delta 是**观测关联**，不是因果（meta 也这么写）。

### 4.2 样本分层

```json
"samplePolicy": {
  "low":    { "min": 1,    "maxExclusive": 1696 },
  "medium": { "min": 1696, "maxExclusive": 6781 },
  "high":   { "min": 6781 }
}
```

### 4.3 推荐排序

```json
"recommendationPolicy": {
  "ranking": "sample_tier_then_wilson_lower_bound_v1",
  "wilsonZ": 1.96,
  "confidenceInterval": "wilson_95",
  "rankingSignals": ["sample_tier", "wilson_lower_bound", "pick_rate"],
  "minRecommendationGames": 1696,
  "strongRecommendationMinGames": 6781
}
```

Wilson 实现（从站点 bundle 原样提取，`Ul(wins, games)`）：

```js
function wilson(wins, games, z = 1.96) {
  if (games <= 0) return { low: 0, high: 0 };
  const n = games, p = wins / n, i = z * z;
  const a = 1 + i / n;
  const o = p + i / (2 * n);
  const s = z * Math.sqrt((p * (1 - p) + i / (4 * n)) / n);
  return { low: Math.max(0, (o - s) / a), high: Math.min(1, (o + s) / a) };
}
```

排序规则（严格照做）：

1. 先按 `sample_tier` 降序（high > medium > low）；
2. 同层按 `wilson_lower` 降序；
3. 再按 `pick_rate` 降序；
4. 再按 `games` 降序。

### 4.4 HexScore 的形状

站点原文：

> HexScore 与主站同一个公式：60 分为中性，胜率差先扣掉 0.35 个百分点再取对数，样本越少扣分越多，不足 250 场最高 84.9 分；按分数分为五档。

分片不直接给 `hexScore`（它在登录后的 `/data/heroes/{id}.json` 里），所以要自己复算。用 1.1.3 自带 `skill_cards.json` 的 692 行真实打分做拟合，得到（**近似**，高样本子集 MAE≈0.75 分）：

```
Δpp  = (winRate - heroWinRate) * 100
x    = max(|Δpp| - 0.35, 0)
score = 60 + 28 * log10(1 + x / 0.8) * sign(Δpp)
if games < 250: score = min(score, 84.9)
if games < 20:  insufficient（样本过少，不显示分数）
score = clamp(score, 30, 99)
```

ARURF 页面用同一公式套“英雄胜率 − 50%”验证过：黑暗之女 52.63%、122,191 场 → 预测 77 左右，页面是 77.9，形状对得上。常数 28/0.8 是拟合值，和官方服务端可能差 1–2 分；**排序不要用 HexScore，用 Wilson 下界**。HexScore 只做展示。

### 4.5 五档（精确，来自站点 bundle）

```js
const TIERS = [
  { tier: 'hang',  label: '夯',     threshold: 85, color: '#c41e3a' },
  { tier: 'top',   label: '顶级',   threshold: 73, color: '#b4520c' },
  { tier: 'elite', label: '人上人', threshold: 63, color: '#7d6020' },
  { tier: 'npc',   label: 'NPC',    threshold: 48, color: '#5a7a8a' },
  { tier: 'trap',  label: '拉完了', threshold: 0,  color: '#7a3aa8' },
];
// games < 20 → { tier: 'insufficient', label: '样本过少', color: '#aaa' }
```

复刻版 `crates/shared-types/src/hex_score.rs` 用的是 80/68/55/42 和旧颜色，需要改成上表。

### 4.6 装备与三件套

```json
"itemHexScorePolicy": {
  "version": "item_hexscore_v7_core_delta",
  "coreDelta": "with_item_win_rate - without_item_win_rate",
  "effectiveGames": "item_games * without_item_games / hero_games",
  "coreDeltaWeight": 0.35,
  "poolDeltaWeight": 0.65,
  "coreDeltaShrinkage": "effective_games / (effective_games + 700)"
}
```

即：装备分 = 65% × “在英雄出装池内的相对表现（经验贝叶斯收缩）” + 35% × “带与不带的胜率差（按有效样本收缩）”。分片没有直接给 `without_item_*`，但给了 `itemStats` 与 `heroGames`，可以反推：

```
item_games   = itemStats[item].games
item_wins    = itemStats[item].wins
without_games = heroGames - item_games
without_wins  = heroWins  - item_wins
```

三件套：`terminalItemTrios`，融合策略要求 `terminalTrioMinimumGames=1696`、每英雄最多 1000 组、显著性或 1.96、排除鞋与任务装。

### 4.7 全局 augment 聚合（浏览页才需要）

```json
"augmentAverageDeltaPolicy": {
  "version": "hero_baseline_games_weighted_v1",
  "formula": "sum((pair_win_rate - hero_win_rate) * pair_games) / sum(pair_games)"
},
"globalHexScorePolicy": {
  "weight": "sqrt(pair_games)",
  "minPairHexScoreExclusive": 30
}
```

这两条要跨 173 个英雄才能算。**不要为了它去批量拉全部分片**——目录入口已经明确 403 要求停止自动化访问。浏览页可以按需、限速、逐英雄累积。

### 4.8 阶段（stage）

```json
"heroAugmentStageHexScorePolicy": {
  "version": "hero_augment_stage_hexscore_v1",
  "pool": "same_stage_same_rarity",
  "effect": "stage_win_rate - same_hero_same_stage_baseline",
  "sample": "stage_games"
}
```

16.23 有 139,967 行 stage 数据，但**只在登录后的英雄详情里**。公开分片没有 stage 字段。复刻版现有 `augment_stage_value_v1.json`（16.21，902 行，全局 augment×stage shift）可以继续用，但要标成“全局近似”，不要假装是英雄级 stage。

---

## 5. 复刻版要改什么（按文件）

### 5.1 `crates/data-updater/src/runtime_bundle.rs`

现状：`META_PATH="/api/hexdata/meta"`、`BUNDLE_PATH="/api/hexdata/runtime-bundle"`，`RemoteMeta` 期待 `bundle{sha256,bytes}`。

问题：
- `runtime-bundle` 已 410；
- 新 meta 没有 `bundle` 字段 → `RemoteBundle::default()` 是空值，更新流程必然失败或跳过。

改法（两条路，二选一）：

**A. 保留整包，但换源**：如果你自己有镜像，改 base URL 即可；否则不成立。

**B. 改成分片按需同步（推荐）**：
- 保留 `meta` 只用于读 `reportPatch`、`snapshotId`、`corePayloadHash`、`samplePolicy`、`recommendationPolicy`；
- 新增 `hero_shard` 模块：
  1. 启动/定时拉 `index.json`（2 KB，ETag）；
  2. 选英雄时拉 `/{heroId}.json`（0.6–1 MB，ETag）；
  3. 校验 `schemaVersion == "hexdata-hero-augment-items-v2"`、`heroId` 匹配、`sourceSnapshotId == index.sourceSnapshotId`；
  4. 写入 `data/shards/{heroId}.json` + `.meta.json`（ETag、Last-Modified、snapshotId、抓取时间）；
  5. 失败时回退到旧分片，并在 UI 标注“数据日期”。
- 不要遍历 173 个 id 批量下载；只取当前/最近使用的英雄。

### 5.2 `crates/data-runtime/src/lib.rs`

现状：`hero_augment_stats` 直接从 `data/hero_augment_stats.json` 读；`champions.json` 没有 id。

改法：
- 增加 `hero_ids: HashMap<String, String>`（heroId ↔ heroName），来源：
  - 线上：`https://ddragon.leagueoflegends.com/cdn/16.23.1/data/zh_CN/champion.json`（173 个，key 就是 heroId；实测与 index 的 173 个 id 完全一致）；
  - 离线：`hero_formula_items.json` 的 `byHeroId`（172 个，缺 1 个新英雄）。
- `hero_augment_stats` 改成“优先读分片，缺失时读旧 JSON”，并在 `Dataset` 上带 `data_source: Bundled | Shard { snapshot_id }`。
- `augments_full` 现在有 222 条；16.23 是 234 条。新增 12 个的 id→name 从 `meta.augmentSemantics.ordinaryCatalog` 补齐；稀有度可从站点 `augment_rarity.json`（登录后可取）或 ddragon/CommunityDragon 的 `cherry-augments.json` 补。

### 5.3 `crates/reco-engine/src/lib.rs`

现状的问题（按严重度）：

1. `base_hex = row.hex_score or cat.hex_score or 56.0`。真实数据不应该用 56 兜底；没有样本就是 `insufficient`，不要给分数。
2. `win_rate` 兜底 0.5、`sample_size` 兜底 1200、`delta_wr` 兜底 `win_rate-0.5`——这三条会把“没有数据”伪装成“中性数据”。
3. `final_hex = base_hex + stage_shift*180 + synergy_bonus + mode_adjust`：stage_shift 是概率单位（0.01 = 1pp），乘 180 等于把 1pp 放大成 1.8 分；真实 stage 影响远小于这个量级，且 16.21 的全局 shift 不能当英雄级用。
4. 没有样本分层，也没有 Wilson 下界；`stable` 模式用 `sample_size >= 3000` 的硬阈值，和官方 1696/6781 不一致。
5. `top_items` 直接取 `row.top_items`，而你的 `top_items` 是英雄级共用列表。

改法：

```rust
// 1) 从分片构建 HeroAugmentStatRow
let hero_wr = shard.hero_wins as f64 / shard.hero_games as f64;
let total_augment_games: u64 = shard.augments.iter().map(|a| a.games).sum();

for a in &shard.augments {
    let wr = a.wins as f64 / a.games as f64;
    let delta_pp = (wr - hero_wr) * 100.0;
    let row = HeroAugmentStatRow {
        augment_id: a.augment_id,
        augment_name: catalog_name(a.augment_id),
        rarity: catalog_rarity(a.augment_id),
        hex_score: hex_score(delta_pp, a.games),
        win_rate: wr,
        pick_rate: a.games as f64 / total_augment_games as f64, // 份额，见下
        delta_win_rate: wr - hero_wr,
        games: a.games,
        top_items: a.items.iter()
            .sorted_by(|x, y| y.games.cmp(&x.games))
            .take(4)
            .map(|i| AugmentTopItem {
                item_id: json!(i.item_id),
                item_name: item_name(&i.item_id),
                win_rate: i.wins as f64 / i.games as f64,
                average_index: i.average_index,
            })
            .collect(),
    };
}
```

`pick_rate` 的口径：分片只给“选到次数”，不给“出现次数”。两个可用近似：

- 份额：`games / sum(all augment games)`（寒冰射手合计 49,114,044，`heroGames` 12,551,935，比值 3.91 ≈ 每局约 4 个 augment 位）；
- 近似选取率：`games / (heroGames * 3.91)`。

官方 `pick_rate` 是“该 augment 出现时被选中的比例”，公开分片拿不到分母，所以**不要把近似值当官方值展示**，可以在 UI 写“热度份额”。

排序：

```rust
fn rank_key(row: &HeroAugmentStatRow) -> (u8, f64, f64) {
    let tier = if row.games >= 6781 { 2 }
               else if row.games >= 1696 { 1 }
               else { 0 };
    (tier, wilson_lower(row.wins, row.games), row.pick_rate)
}
```

注意 `HeroAugmentStatRow` 目前没有 `wins` 字段；要么加 `wins`，要么在构建时把 `wilson_lower` 预算好放进一个新字段（推荐后者，避免改公共结构太多）。

### 5.4 `crates/shared-types/src/hex_score.rs`

- 阈值改 85/73/63/48；
- 颜色改 `#c41e3a` / `#b4520c` / `#7d6020` / `#5a7a8a` / `#7a3aa8`；
- 增加 `games < 20 → insufficient`；现在函数签名只有 `score`，需要加 `games` 参数（或新增 `get_tier_meta_with_games`，保留旧函数给旧调用点）。

### 5.5 数据文件

建议直接删掉/改名这套合成数据，避免再被误用：

```
data/hero_augment_stats.json      → data/legacy/synthetic_hero_augment_stats.json
data/hero_augment_trios.json      → data/legacy/synthetic_hero_augment_trios.json
data/hero_item_builds.json        → data/legacy/synthetic_hero_item_builds.json
data/hero_recommended_builds.json → data/legacy/synthetic_hero_recommended_builds.json
data/augments_full.json           → 保留 id/name/rarity，但删掉 games/win_rate/hex_score（这些是编的）
```

保留可用的：`augment_stage_value_v1.json`（16.21 全局）、`augment_mechanic_pairs_v1.json`、`augment_matchup_v1.json`（16.19，129 英雄/625 对，样本真实但覆盖小）、`hero_formula_items.json`、`hero_postgame_benchmarks_v1.json`、`item_names.json`、`item_prices_v1.json`、`champions.json`（只当 16.22 旧基准，别和 16.23 混用）。

---

## 6. 参考实现（Rust，可直接放进 `data-updater` 或新 crate）

```rust
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardIndex {
    pub schema_version: String,
    pub source_snapshot_id: String,
    pub hero_ids: Vec<String>,
    #[serde(default)] pub coverage: Coverage,
    #[serde(default)] pub method: serde_json::Value,
    #[serde(default)] pub fusion: serde_json::Value,
    #[serde(default)] pub coverage_audit: serde_json::Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    #[serde(default)] pub augment_limit: u32,
    #[serde(default)] pub minimum_item_games: u64,
    #[serde(default)] pub item_limit_per_augment: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeroShard {
    pub schema_version: String,
    pub hero_id: String,
    pub source_snapshot_id: String,
    pub hero_games: u64,
    pub hero_wins: u64,
    #[serde(default)] pub item_games_floor: Option<u64>,
    #[serde(default)] pub augments: Vec<ShardAugment>,
    #[serde(default)] pub overall_items: Vec<Adaptation>,
    #[serde(default)] pub item_stats: Vec<ItemStat>,
    #[serde(default)] pub terminal_item_trios: Vec<Trio>,
    #[serde(default)] pub method: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShardAugment {
    pub augment_id: u32,
    pub games: u64,
    pub wins: u64,
    #[serde(default)] pub items: Vec<AugmentItem>,
    #[serde(default)] pub adaptations: Vec<Adaptation>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AugmentItem {
    pub item_id: String,
    pub games: u64,
    pub wins: u64,
    #[serde(default)] pub average_index: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Adaptation {
    pub item_id: String,
    pub adaptation: f64,
    pub standard_error: f64,
    pub coverage: f64,
    pub confidence: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemStat { pub item_id: String, pub games: u64, pub wins: u64 }

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trio { pub item_ids: Vec<String>, pub games: u64, pub wins: u64 }

/// Wilson 95% lower bound; identical to the site's `Ul()`.
pub fn wilson_lower(wins: u64, games: u64, z: f64) -> f64 {
    if games == 0 { return 0.0; }
    let n = games as f64;
    let p = wins as f64 / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let center = p + z2 / (2.0 * n);
    let margin = z * ((p * (1.0 - p) + z2 / (4.0 * n)) / n).sqrt();
    ((center - margin) / denom).clamp(0.0, 1.0)
}

/// Reverse-engineered from 692 real 16.21 score rows; MAE ~0.75 pt on high-sample rows.
/// Returns None for `games < 20` (insufficient).
pub fn hex_score(delta_pp: f64, games: u64) -> Option<f64> {
    if games < 20 { return None; }
    let x = delta_pp.abs() - 0.35;
    let mut score = if x <= 0.0 {
        60.0
    } else {
        let mag = 28.0 * (1.0 + x / 0.8).log10();
        60.0 + if delta_pp >= 0.0 { mag } else { -mag }
    };
    if games < 250 { score = score.min(84.9); }
    Some(score.clamp(30.0, 99.0))
}

pub fn sample_tier(games: u64) -> u8 {
    if games >= 6781 { 2 } else if games >= 1696 { 1 } else { 0 }
}
```

使用：

```rust
let shard: HeroShard = serde_json::from_slice(&bytes)?;
assert_eq!(shard.schema_version, "hexdata-hero-augment-items-v2");
assert_eq!(shard.hero_id, hero_id);
assert_eq!(shard.source_snapshot_id, index.source_snapshot_id);

let hero_wr = shard.hero_wins as f64 / shard.hero_games as f64;
let mut rows: Vec<_> = shard.augments.iter().map(|a| {
    let wr = a.wins as f64 / a.games as f64;
    (a, wr, wilson_lower(a.wins, a.games, 1.96), sample_tier(a.games))
}).collect();
rows.sort_by(|x, y| y.3.cmp(&x.3)
    .then(y.2.total_cmp(&x.2))
    .then(y.0.games.cmp(&x.0.games)));
```

### 6.1 抓取与缓存（伪代码）

```text
index = GET /data/hero-augment-items/index.json
        If-None-Match: <cached etag>
if 304: index = cached_index
if index.schemaVersion != "hexdata-hero-augment-items-index-v2": reject
snapshot = index.sourceSnapshotId

on champion_select(heroId):
    meta = read data/shards/{heroId}.meta.json
    if meta.snapshotId == snapshot and now - meta.fetchedAt < 600s: return cached
    shard = GET /data/hero-augment-items/{heroId}.json
            If-None-Match: meta.etag
    validate schemaVersion / heroId / sourceSnapshotId == snapshot
    write shard + meta atomically
    return shard
```

硬性约束：

- 只拉当前英雄；不要 `for id in 1..=173`。
- 看到 `403 data_not_public` 就停止，不要换 UA/IP 重试。
- 分片校验失败（版本、heroId、snapshot 不一致）就丢弃，不要“凑合用”。

---

## 7. 数据缺口与风险

1. **模式单一**：只有 queue 2400（海克斯大乱斗）。ARURF 是另一套（`arurf-900-20261010-final`，黑暗之女 122,191 场，`pickRate` 4.75%），不能和 ARAM 数据混算。复刻版里 `crates/reco-engine/src/arurf.rs` 要单独挂 ARURF summary，不要复用 ARAM 的 `hero_augment_stats`。
2. **每英雄 115–137 条，不是 234**：剩下的是低样本对，被 `minimumItemGames`/覆盖门槛过滤。不要为了“凑满 234”去编数据。
3. **`allowPublish=false`**：这是封存候选集，站点有权随时改口径或下线。你的客户端要能优雅降级，并把 `reportDate`/`snapshotId` 显示出来。
4. **没有 rank 认证**：`rankCertification=not_available`，`uniquePlayers=0`。不要把它当“高分段数据”；destiny 的 lobby 1800+ 是另一套口径。
5. **234 vs 222**：16.23 新增 12 个 augment（meta 的 `referenceCoverage.unknown_observed_augment_ids` 列了 2032/2043/2083 等）。复刻版的图标/别名表要补；否则这 12 个会显示空名。
6. **stage 数据在登录后**：公开面拿不到英雄级 stage。复刻版继续用 16.21 的全局 `augment_stage_value_v1` 可以，但要标注“全局近似”，并降低权重（现在 `*180` 太重）。
7. **`displayAdaptations` 是 base64**：不要试图当 JSON 解析；计算用 `adaptations` 就够。
8. **`itemStats` 与 `items[]` 不是一回事**：前者是英雄级“出过这件装备”，后者是“这个 augment 下出过这件装备”。算 core delta 要用前者，算 augment 条件推荐要用后者 + `adaptations`。

---

## 8. 验证数据（便于你自己复核）

命令（匿名、无特殊头）：

```bash
curl -sS https://hexdata.com.cn/data/hero-augment-items/index.json | jq '.sourceSnapshotId, (.heroIds|length)'
curl -sS https://hexdata.com.cn/data/hero-augment-items/22.json | jq '.heroGames, (.augments|length), (.terminalItemTrios|length)'
curl -sS -H 'If-None-Match: "dnezpffx17k11mr"' -o /dev/null -w '%{http_code}\n' \
  https://hexdata.com.cn/data/hero-augment-items/index.json
```

关键数字：

| 项 | 值 |
|---|---|
| index 大小 / 快照 | 2,115 B / `union-1623-web-60159ff20a34a69e` |
| 寒冰射手分片 | 637,147 B；`heroGames=12,551,935`；`heroWins=5,583,618`；137 augments；952 trios |
| 黑暗之女分片 | 115 augments；`heroGames=1,814,453`；536 trios；112 itemStats |
| 寒冰射手基线胜率 | 44.48% |
| 寒冰射手最高胜率 augment | 2087 大法师，61.13%，1,355,013 场 |
| 30 场样本示例 | 1045，56.67%，按胜率排第 2；Wilson 下界 39.20%，按官方口径掉到中游 |
| adaptations（寒冰） | 4,097 条；high/medium/low = 2,009/1,294/794；SE 中位 0.52pp |
| 三件套（寒冰） | 952 组；最小 6,880 场；中位 19,952 场 |
| meta 样本 | 81,753,335 场；817,533,350 条玩家记录；84,312,630 快照场次 |

---

## 9. 最短改造路径（按收益排序）

1. **先停止使用合成分数**：把 `hero_augment_stats.json` 里 `games` 只有 6600/5480 的行标成 `synthetic`，推荐时直接忽略；否则你调任何权重都是在拟合噪声。
2. **接分片**：`index.json` + 当前英雄 `{id}.json`，按 §6 构建 rows。
3. **换排序**：sample_tier → Wilson 下界 → pick_rate；`insufficient` 不显示。
4. **换档位**：85/73/63/48 + `<20` 不足。
5. **换装备推荐**：`items[]` 按 `games` 取前 4；`adaptations` 用 high/medium 且 coverage ≥0.45/0.7；三件套用 `terminalItemTrios`。
6. **改更新器**：删掉 `runtime-bundle` 依赖，改成 ETag 分片缓存；UI 显示 `reportDate` 与 `snapshotId`。
7. **补目录**：用 `meta.ordinaryCatalog` 补 12 个新 augment 的 id→name，用 ddragon 16.23.1 补 173 个 heroId→name。
8. **再谈权重**：等真实数据跑通后，再决定 stage/synergy 的权重；现在的 `*180` 和 `+8.5` 是拍脑袋值。

---

## 10. 一句话给复刻版

你的推荐引擎不是不会算，是它拿到的每个数都是假的。把 `data/hero_augment_stats.json` 换成 `https://hexdata.com.cn/data/hero-augment-items/{heroId}.json`，按 `sample_tier → Wilson 下界` 排序，把五档阈值改成 85/73/63/48，同一套 UI 立刻从“能用一点点”变成“和原版对得上”。
