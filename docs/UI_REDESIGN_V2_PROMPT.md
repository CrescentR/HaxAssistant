# HaxAssistant 原创设计系统 v2 — 前端样式与界面重构提示词

> 本提示词用于指导前端 UI Agent 对 `apps/desktop/src/**` 进行视觉与交互重构，与 Rust 后端 / OCR / 数据修复并行推进。

## 1. 设计目标与审美红线

请基于已评审通过的 **HaxAssistant 原创设计系统 v2（Spatial Prism）** 全面升级 `HaxAssistant` 桌面端主界面与局内悬浮窗。

- **参考原型源码（请先完整阅读）**：
  `/Users/crescent/.gemini/antigravity/brain/4530709c-1ed3-4967-b179-0260614d67ef/scratch/haxassistant_design_concepts.html`
- **审美红线（必须严格遵守）**：
  1. **严禁做成深色 B2B 后台管理系统**：不要 `#0D1117` GitHub 蓝灰风、不要笨重左侧黑色 ERP 菜单栏、不要 `数据中心 > xxx` 面包屑、不要满屏彩色药丸汤。
  2. **严禁雷同 HexBox**：不要米黄纸面 + 朱红印刷风、不要 `01 / 02 / 03` 编号侧栏、不要素白 4×3 表格平铺。
  3. **保留并升级 HaxAssistant 独有基因**：空间毛玻璃 + 柔光极光底 + 中置悬浮胶囊导航 Dock + 电影感英雄立绘 Bento 舞台 + 顶部对局胶片 + 四轮海克斯决策时间线 + 独有的「棱镜悬浮球（带下件装备金币进度外环）」。

## 2. 严格文件所有权边界（与 Rust / 数据 Agent 并行，禁止越界）

- **你独占修改范围**：
  - `apps/desktop/src/**`（`styles/replica.css`, `main.tsx`, `overlay.tsx`, `overlays/OverlayApp.tsx`, `views/*.tsx`, `utils/hexScore.ts`, `types/hexbox.ts`, `api/dataService.ts`）
  - `apps/desktop/index.html`, `apps/desktop/overlay.html`
- **禁止修改范围**（由后端 Agent 独占）：
  - `crates/**`, `apps/desktop/src-tauri/**`, `ocr-sidecar/**`, `scripts/**`, `data/**`
- **Tauri IPC 兼容要求**：
  - 保留 `apps/desktop/src/api/tauriBridge.ts` 中所有现有命令名与调用签名，禁止破坏已有调用。

## 3. 核心视觉 Token 与 3 套主题（兼容 `appearance_mode`）

在 `apps/desktop/src/styles/replica.css` 中建立完整 CSS 变量系统，支持 3 套原创主题并在主界面提供一键切换（同时兼容旧配置值：`light` 映射到 `frost`，`dark` 映射到 `prism-dark`，并新增 `jade`）：

1. **`frost`（霜境棱镜 · 默认浅色）**：冰川雾白底 `#EEF2F8` + 极光微光（靛蓝/青绿/柔紫径向柔光）+ 高透白色毛玻璃卡片 `rgba(255,255,255,0.78)` + 靛蓝主色 `#434CE6` / 冰青 `#0D9488`。
2. **`prism-dark`（极夜棱镜 · 深色）**：深靛夜空 `#0B0E17` + 棱镜青 `#38E1D6` / 秘术紫 `#8B7CFF` 流光微光 + 烟熏玻璃卡片 `rgba(20,25,40,0.74)` + 液态银白文字 `#F2F6FC`。
3. **`jade`（青瓷曜金 · 东方现代）**：青瓷雾白 `#ECF2EF` + 翡翠绿 `#0D8A6A` + 柿橘点缀 `#DF6A38`。

## 4. 前后端共享增量契约（Additive Contract）

后端 Agent 会同步补齐以下可选字段，请在 `types/hexbox.ts` 中以可选字段声明，并在 UI 中优雅兼容（存在则展示、缺省则平滑降级）：

- `ChampionSummary`: 新增可选 `ddragon_key?: string`（如 `"Yasuo"`, `"Kindred"`）。
- `OverlayStatePayload`: 新增可选 `cardRects?: Array<{ x: number; y: number; width: number; height: number }>`、`roundOffers?: Array<{ stage: number; candidates: string[]; picked?: string | null }>`。
- `PostgameReview`: 新增可选 `offerRounds?: Array<{ stage: number; candidates: string[]; picked?: string | null }>`。
- `utils/hexScore.ts`:
  - 将 `DDRAGON_VERSION` 从 `"15.1.1"` 升级至 `"16.23.1"`。
  - 新增 `getChampionSplashUrl(heroId, ddragonKey?)`：优先用 `https://ddragon.leagueoflegends.com/cdn/img/champion/splash/${ddragonKey}_0.jpg`，无 `ddragonKey` 时回退到 CommunityDragon `https://raw.communitydragon.org/latest/plugins/rcp-be-lol-game-data/global/default/v1/champion-splashes/${heroId}/${heroId}000.jpg`。
  - 英雄头像优先用 `ddragonKey` 走 DDragon `16.23.1`，失败自动回退到 CommunityDragon 与 `/app-logo.png`。

## 5. 各视图与组件改造清单

### A. 全局壳层 (`apps/desktop/src/main.tsx`)
- 移除笨重左侧大边栏，重构为**顶部三段式浮岛导航栏**：
  - 左：几何棱镜 Logo + `HaxAssistant` + `Patch {db.patch}` 微标签。
  - 中：居中悬浮毛玻璃胶囊 Dock（`对局工作台` · `英雄图鉴` · `复盘与战绩` · `开黑标记` · `设置`；将原「全量数据库」与「英雄详情库」自然联动，点击英雄直接展示完整画册详情）。
  - 右：主题切换小胶囊（霜境 / 极夜 / 青瓷）+ LCU/OCR 实时呼吸灯状态胶囊 + 召唤师快捷胶囊（显示已连接召唤师名，点击直达战绩复盘）。
- 保留现有的关闭弹窗、更新横幅、错误提示和悬浮窗预览弹层逻辑。

### B. 英雄图鉴与全量数据 (`views/HexdataDataView.tsx` & `views/RecommendView.tsx`)
- 彻底修复截图中的惨烈表格问题：
  - **绝对禁止英雄名称竖排换行**（`white-space: nowrap`）。
  - **移除硬编码假数据**：删掉 `HexdataDataView.tsx` 中硬编码的 `4,600` 治疗护盾假值，缺失字段统一优雅隐藏或显示 `—`。
  - **改为 Bento 双栏画布架构**：左侧为清爽触感英雄列表卡（支持搜索 + 定位胶囊筛选 + 胜率/热度/HexScore 排序 + 英雄图鉴/海克斯全量榜切换）；右侧为**实时联动的电影感英雄立绘卡**（内嵌毛玻璃 KPI 浮块：胜率 / 登场率 / 综合指数）+ 下方 2 列 Bento 卡片（核心海克斯晶体卡 + 主流公式出装 6 格图标与技能加点键帽），点击左侧任意英雄立即切换右侧舞台，并可一键进入深度详情。

### C. 个人战绩与赛后复盘 (`views/PersonalHistoryView.tsx` & `views/OngoingWorkspace.tsx`)
- **彻底删除所有硬编码假数据**：
  - 删除 `OngoingWorkspace.tsx` 中写死的 3 轮假赛后海克斯数据（`易损/科学狂人/不动如山` 等）和硬编码 `三排车队` 假标签！赛后复盘必须调用真实的 `tauriGetMatchHistory` + `tauriGetPostgameReview` + `liveOverlayState?.roundOffers`。
- **升级为「顶部横向对局胶片 + 左侧环形评分卡 + 右侧四轮海克斯决策时间线」**：
  - 顶部用带英雄原画暗底的对局电影胶片横向展示近期对局（含胜负胶囊、KDA、时间），点击任意对局卡片切换下方详情。
  - 左侧为英雄原画横幅 + SVG 环形综合评分 + 赛后诊断结论 + 终局 6 件装备图标 + 分均输出/承伤对比进度条。
  - 右侧为纵向四轮海克斯决策时间线（`R1 → R4`）：若有 `offerRounds` 则按真实三选一对比展示（左侧高亮实际所选，右侧展示未选备选及更优差值）；若为历史老对局仅含已选海克斯，则以时间线节点展示每轮海克斯真实评分、胜率、联动/冲突提示与更优推荐建议。

### D. 局内悬浮窗套装 (`overlays/OverlayApp.tsx` & `overlay.tsx`)
- 全面升级为 **Prismatic Crystal HUD（深邃烟熏毛玻璃 + 棱镜青紫流光高光）**：
  - **`augment`（海克斯三选一）**：3 张精致浮卡，首选卡顶部带棱镜流光细条与 `✦ 首选推荐` 胶囊，清晰展示 HexScore、胜率/净胜率、联动与冲突提醒，以及一键 `标记已选` 按钮。
  - **`item`（出装 & 技能 & 海克斯面板）**：顶部显示英雄头像 + **实时技能加点**（从 `db.skillOrdersByHeroId` 读取，`主 Q 副 W` 键帽高亮）；中间显示**可点击的「记录已选海克斯」胶囊**（支持从候选/已选快速标记）；下方 2 列核心出装卡片，**已拥有装备右上角带鲜明翡翠绿勾选圆点 (`✓`)**，下一件目标带青色流光边框与差价提示，并整合敌方针对出装标签切换。
  - **`death-hint`（顶部极简购装胶囊）**：单行通透圆角胶囊，展示下一件装备图标、差价金币与可先买散件。
  - **`item-launcher`（HaxAssistant 独有棱镜悬浮球）**：升级为 `48×48` 圆形棱镜玻璃球，外圈 SVG 圆环实时显示当前金币距离下一件目标装备的进度，保留单击展开/收折、拖动移位全部交互！
  - **`champ-select` / `player-scores`**：同步升级至统一棱镜毛玻璃风格。

### E. 开黑标记与设置中心 (`views/KaiheiView.tsx` & `views/SettingsHubView.tsx`)
- 统一采用新设计系统的毛玻璃卡片、圆角层级、清晰分组与表单控件样式，保持全部现有功能完整可用。

## 6. 验收标准

1. 在 `apps/desktop` 目录运行 `npm run build` 零 TypeScript / Vite 编译错误。
2. 所有页面均无硬编码假海克斯、无硬编码 `4,600`、无英雄名竖排换行。
3. 三套主题（霜境棱镜 / 极夜棱镜 / 青瓷曜金）与全部局内悬浮窗类型视觉风格高度一致、对比度清晰、交互流畅。
