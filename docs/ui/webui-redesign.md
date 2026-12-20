# Loimi WebUI v0.8.0 完整重构：设计基线

状态：**v0.8.0 重写已实现、通过集成验证并已本地提交（有意未签名，见 §10.2）**。本文是 v0.8.0 重构的公开基线：用户六条硬要求、技术决策、信息架构与路由、视觉语言、组件与可视化库、状态、文案预算、缺口政策、生成源与验证证据。验收证据见 §10.1–§10.2（由 lead 实际运行后填写）。

配套文档：
- [`visual-spec.md`](./visual-spec.md) — 令牌唯一规范来源（色板与对比度、字号、间距、组件、图表、主题、无障碍、变更记录）
- [`information-architecture.md`](./information-architecture.md) — 12 个域 + 门禁、39 个规范路由、路由约定、可视化优先规则
- [`view-design.md`](./view-design.md) — 39 个视图的问题、首屏键、状态、端点、能力落点（机器生成）
- [`capability-ledger.md`](./capability-ledger.md) — 62 个能力 ID 的覆盖与缺口（机器生成）
- [`scope-inventory.md`](./scope-inventory.md) — 62 个能力 ID 的覆盖分母与呈现分类
- [`requirements-mined.md`](./requirements-mined.md) — 212 条 UI 约束 + 文末「v0.8.0 改判（用户指令覆盖）」
- [`design-framework.md`](./design-framework.md) — 131 条可判定标准（未重写；§6 已加 v0.8.0 说明）
- [`data-contract.md`](./data-contract.md) — 实体前缀、L1 词表、证据四档、DOM 数据属性契约
- [`bootstrap.md`](./bootstrap.md) — 引导/登录/会话/恢复的认证合同（v0.8.0 视图重设计，合同不变）
- [`README.md`](./README.md) — 文档目录状态与生成命令

---

## 1. 用户六条硬要求（权威，优先于旧文档）

1. **重写而非增量**：旧 WebUI 的代码、路由、样式、组件整体废弃；不做兼容层。旧路由（`/network/routes`、`/wan`、`/lan`、`/dns/resolve`、`/proxy`、`/operations` 等）不再存在。
2. **全量重设计**：旧文档的 39 个视图（V-01–V-39）与 62 个能力全部重新设计；每个视图的每个必需状态都有设计；实现按后端实际能力交付，**缺口显式呈现**。
3. **旧标准是下限**：旧设计标准是下限；设计审查还看**信息密度、视觉表达、操作流畅度**。
4. **更多信息、更少解释性文字**：用图形/布局/视觉编码承载可决策信息；每个视图列出 **3–5 个操作者问题**，在 1440×900 判定视口**首屏不滚动可答**；页面级文案 ≤1 句、信息块默认 0 句（安全/状态/证据/错误/无障碍文本豁免）。
5. **撤销可视化限制**：撤销「不做通用图表框架 / 不值得做重型可视化」与「图形是第二编码」；**不以表格为默认呈现**；结构/趋势/分布/关系/异常用图表、Canvas 2D/3D（含 WebGL）首选；图形须比表格多给可判读洞察；精确值一步可达（数据表/抽屉/浮层）。表格只用于逐行逐列查值或字段对比。
6. **不降标准**：不以耗时、工程量或「先交一版」为由降低上述要求。

---

## 2. 技术决策

| 项 | 决定 |
| --- | --- |
| 技术栈 | **Leptos 0.6.15 CSR（Rust/WASM）**，crate `loimi-webui`；**零新增依赖**（沿用 leptos、gloo-net、gloo-timers、web-sys、js-sys、serde、serde_json） |
| 图表/可视化 | **手写 Canvas 2D / WebGL2**；无第三方图表库、无 three.js、无地图库 |
| 架构约束 | **ADR-0002（全部自有源码为 Rust）继续有效**；F-11 / R-120 冲突状态不变（见 [`design-framework.md`](./design-framework.md) §7.1） |
| 构建 | `webui/design-tokens.json` → `webui/build_tokens.py` → `design-tokens.css`；`webui/css/*.css` → `webui/build_css.py` → `style.css`；`webui/views.json` + `webui/capabilities.json` → `webui/build_views.py` → `webui/src/{view_meta,catalog}.rs` + `docs/ui/{view-design,capability-ledger}.md` |
| 产物 | Trunk 产出 `design-tokens-*.css` + `style-*.css`（以及 JS/Wasm）；**`webui/charts.css` 已删除**；`webui/style.css` 是 `webui/css/*.css` 的合成结果 |
| 网络 | **零第三方请求**；只同源 `/api/*`；无外部字体/图片/地图瓦片 |
| 认证 | 沿用 v0.7.0 合同：服务端会话 Cookie（`loimi_session`）+ CSRF（`loimi_csrf` → `X-Loimi-CSRF`）+ `Origin` 校验；bootstrap 一次性入口；TOTP/恢复码；本地与 `--remote` 恢复（[`bootstrap.md`](./bootstrap.md)） |
| 主题 | 深色为主设计基线 + 浅色；`html[data-theme="system|light|dark"]`；首屏前内联脚本；`localStorage["loimi.theme"]`；`light-dark()` 令牌 |
| 字体 | 系统实际安装的 `Noto Sans CJK SC` / `Noto Sans Mono CJK SC`（与 Adwaita、system-ui 回退）；不使用 Inter / JetBrains Mono |

**不保留**：旧 `charts.css`、旧 `style.css`、旧 `webui/src/*.rs` 组件/视图、旧路由与旧组件库；旧文件只在 git 历史中作为历史（`.scratch/` 是 gitignored 的中间产物，不作链接或引用来源），不进入构建。

---

## 3. 信息架构与路由

**12 个域 + 门禁，39 个视图**。顶栏（52px）+ 左侧域栏（232px，<1024 收为 64px 图标栏）+ 页内域标签栏（40px）+ 页头 + 内容。命令面板 `Ctrl/Cmd+K` 当前可跳视图与能力（能力跳 `/runtime/capabilities/{id}`）；**operation 条目尚未接入**。

| 域 | 根路由（重定向） | 视图（规范路由） |
| --- | --- | --- |
| overview 总览 | `/overview` | V-05 `/overview` |
| network 网络 | `/network` → `/network/interfaces` | V-07 `/network/interfaces`、V-08 `/network/wan`、V-09 `/network/leases`、V-10 `/network/boot`、V-11 `/network/ipv6` |
| dns 解析 | `/dns` → `/dns/views` | V-13 `/dns/views`、V-14 `/dns/local`、V-15 `/dns/authoritative`、V-16 `/dns/explain`、V-17 `/dns/cache` |
| routing 分流 | `/routing` → `/routing/policies` | V-12 `/routing/policies` |
| egress 出站 | `/egress` → `/egress/nodes` | V-18 `/egress/nodes`、V-19 `/egress/groups`、V-20 `/egress/subscriptions` |
| http HTTP 应用 | `/http` → `/http/rules` | V-23 `/http/rules`、V-24 `/http/exchanges`、V-25 `/http/apps` |
| traffic 流量 | `/traffic` → `/traffic/sessions` | V-26 `/traffic/sessions` |
| trust 信任 | `/trust` → `/trust/certs` | V-21 `/trust/certs`、V-22 `/trust/tls` |
| runtime 运行时 | `/runtime` → `/runtime/capabilities` | V-06 `/runtime/capabilities`（+`/{id}`）、V-27 `/runtime/extensions`、V-28 `/runtime/composition`、V-29 `/runtime/datapath`、V-30 `/runtime/operations`（+`/{id}`）、V-31 `/runtime/config` |
| observability 观测 | `/observability` → `/observability/metrics` | V-32 `/observability/metrics`、V-33 `/observability/live`、V-34 `/observability/recording` |
| integrations 集成 | `/integrations` → `/integrations/docker` | V-35 `/integrations/docker`、V-36 `/integrations/ddns`、V-37 `/integrations/rule-data` |
| system 系统 | `/system` → `/system/access` | V-03 `/system/access`、V-04 `/system/config`、V-38 `/system/assistance`、V-39 `/system/workshop` |
| gate 门禁（不占 rail） | `/login` | V-01 `/bootstrap`、V-02 `/login`（别名 `/settings`） |

独立路由：`/maintenance`（维护窗口工具，不属于 39 视图）、`/`（重定向 `/overview`）。

**类型分布**：`implemented` 12 个、`partial` 8 个、`gap` 19 个。逐视图问题、首屏键、必需状态、后端端点与能力见 [`view-design.md`](./view-design.md)；完整路由表、详情路由与命令面板见 [`information-architecture.md`](./information-architecture.md)。

**SPA 路由表**：`crates/loimi/src/embedded_ui.rs` 的 `SPA_ROUTES` 覆盖 39 个规范视图路由、11 个非视图域根（`/overview` 已是视图路由）、`/settings`、`/maintenance`、2 个详情路由、`/`，共 55 条；未列入的路径由服务端返回 404（JSON 错误 envelope，不静默渲染入口）。

**A/B 双域已撤销**：没有模式指示器、没有 `?mode=`；域识别由 rail 当前项、域标签栏、面包屑与图标承担；只有一个强调色。

---

## 4. 视觉语言摘要

完整数值、对比度表与组件规格见 [`visual-spec.md`](./visual-spec.md)。

- **表面**（深 / 浅）：chrome `#06090F` / `#E6EBF2`；canvas `#0D131B` / `#F4F7FB`；card `#151D28` / `#FFFFFF`；inset `#1E2937` / `#EAF0F7`。相邻亮度差：深 9.51 / 9.79 / 11.58；浅 12.21 / 8.35 / 15.77（浅色第四层反向变暗）。
- **文本**（深 / 浅）：primary `#F2F5FA` / `#0E1218`；secondary `#B3BDCC` / `#3F4A59`；tertiary `#8E9AAA` / `#5A6676`；disabled `#626D7C` / `#8A94A2`。
- **强调**：accent 深 `#6FD3F2` / 浅 `#0E6C85`；主按钮实底 `#5BC6E8`（字 `#04151C`）/ `#0E5F76`（字 `#F4FCFE`）；焦点深 `#8FD8F5` / 浅 `#0B5C8A`。
- **状态色 fg/bg**：深 success `#5FCB93`/`#0F2D25`、warn `#E0A95C`/`#302714`、danger `#E8797F`/`#4E121B`、handoff `#B7A2F2`/`#282447`、info `#6FC0D4`/`#0E2B38`；浅 success `#0B6B3F`/`#DFF6E8`、warn `#7A4B00`/`#FFEED0`、danger `#9A1F28`/`#FFECED`、handoff `#4B2F91`/`#F3EEFF`、info `#0B5A6B`/`#DDF5F9`。
- **图表 8 色**：深 `#6EA8FE` `#3FD0B8` `#F2B45C` `#C79BF2` `#F27A8A` `#9AD86B` `#5CC8E8` `#F2915C`；浅 `#1F5FBF` `#0B7A6B` `#8A5A00` `#6B3FA8` `#A8222B` `#3F6B1A` `#0F6B7D` `#9A4A12`。对 canvas/card/inset 全部 ≥4.5:1；图表不得放在 chrome 上。
- **字体与字阶**：仅 24 / 22 / 15 / 13 / 12（12 为下限）；UI `Noto Sans CJK SC`，Mono `Noto Sans Mono CJK SC`；`font:` 简写 `weight size/line-height family`；数字/ID/时刻用 mono + `tabular-nums`。
- **间距与布局**：4 / 8 / 12 / 16 / 20 / 24 / 32 / 40 / 48 / 64；页边距 28、卡内距 20、卡间距 20、区块 20、页底 32；圆角 10 / 6 / 4；行高 44 / 36 / 52，表头 32，导航 40 / 32；顶栏 52、rail 232/64、drawer 560、tabs 40；页宽 1440，判定视口 **1440×900**，单页高度上限 1200；`<1024` 降级只读。
- **状态字形**：12 词表 + 形状 + 文字 + 色调；`运行中` 弱实心绿点、`已停用` 弱空心环、`降级` 实心菱形、`需恢复` 实心方、`未知` 中性虚线环、`交接中` 半实心圆、`等待批准` 空心菱形、`未安装` 斜杠、`不支持` 虚线方、`设计未实现` 点线方、`尚未核查` 细空心环、`暂不可用` 断环。强标记 ≤3/屏；`未知` 不占状态色。
- **证据四档**：`直接观察` / `确定性推导` / `推断` / `示意（非事实）`；徽标含文字与形状（实线 / 虚线 / 点线 / 斜线填充），不只靠颜色；未知证据显示 `尚未核查`。
- **每屏上限**：强标记 ≤3、主按钮 ≤1、KPI ≤3、视觉焦点 1、独立主体 ≤4。
- **主题**：`html[data-theme="system|light|dark"]`；首屏前脚本；`loimi.theme`；深/浅两套都满足不变量；Canvas 从 token 读色并在主题变化时重绘。
- **图表规则**：图形优先；表格仅查值/对比；精确值一步可达；证据档；缺口不插值、不补零、不画虚构对端；WebGL2 → Canvas 2D 降级；`role="img"` + `aria-label` + 键盘读数 + 数据表 + ResizeObserver。

---

## 5. 组件与可视化库

**壳与导航**：`AppBar`（脉冲条、命令面板入口、主题切换、用户/会话/退出）、`Rail`（12 域、当前项、待处置计数）、域标签栏（`PageHeader` 内渲染 `nav[data-tabs]`；无独立 `DomainTabs` 组件）、`PageHeader`（标题、视图 ID、状态/证据/freshness、≤1 句 note、至多 1 个主按钮）、`Block`（`section[data-block]`）、`CommandPalette`（视图 + 能力；未接入 operation）。

**数据与状态**：`Button`（Primary/Secondary/Ghost/Danger）、`IconButton`、`Chip`、`StatusGlyph`、`EvidenceBadge`、`Kpi`、`Notice`、`EmptyState`、`ErrorState`、`Loading`、`GapState`、`Segmented`、`Field`、`ErrorSummary`、`Drawer`、`Dialog`、`ToastHost`、`DataTable`（仅查值/对比）、`KeyValue`、`CodeBlock`、`CopyButton`、`RelativeTime`、`Freshness`。

**可视化**（[`webui/src/components/viz/`](../../webui/src/components/viz)）：`TimeSeriesChart`（Canvas 2D，gap 断开不插值，键盘读数）、`BarChart`、`Heatmap`、`Timeline`、`TopologyGraph`（分层布局、键盘选择、不画虚构对端）、`MetricRaster`（WebGL2，失败回退 Canvas 2D）、`Sparkline`、`VizDataTable`、`VizFrame`。

**每个图表的契约**：`<figure class="viz" data-viz>` + `<canvas data-chart="…" role="img" aria-label="…" tabindex="0">` + 图例（适用时）+ `[data-viz-readout][aria-live="polite"]` + `details[data-viz-table]`（`数据表`）+ ResizeObserver + 主题重绘 + 空数据 `data-empty` + 未观察 `未观察`。

**设计契约中尚未实现的组件**：`Donut`、`PathFlow`、`PoolMatrix`、`Topology3D` 不主张已存在；如后续实现须更新 [`visual-spec.md`](./visual-spec.md) §6.3 与测试。

---

## 6. 状态

| 状态 | 呈现 | 判据 |
| --- | --- | --- |
| `loading` | 骨架 + `aria-busy="true"`（`data-loading`） | 正在取数 |
| `error` | `ErrorState`：具名 kind/stage、message、下一步、重试（`data-error-state`） | 取数失败/拒绝/不可达；错误必须给下一步 |
| `empty` | `EmptyState`（`data-empty-state`）：真实空或未观察，与错误区分 | 取到了空 |
| `ready` | 正常内容；数据带 `captured_at` 时用 `Freshness` | 已就绪 |
| `stale` | 仍为 `ready`，带 `[data-stale="true"]` 与「已过期」 | 观察超过阈值 |
| `gap` | `GapState`（`data-gap="true"`、`data-gap-status`）+ 示意蓝图（`evidence="illustrative"`）；不显示伪造运行数据 | 无后端/设计未实现 |

**视图根**：`data-view-id`、`data-view-route`、`data-view-state`（`ready|loading|error|empty|gap`）。**首屏答案**：`data-q="<key>"`（键来自 `views.json` 的 `first_screen`，每视图 3–5 个）。**区块**：`section[data-block]` + `h2`。

**必需状态**：`implemented`/`partial` 至少 `loading`、`error`、`ready`；`gap` 至少 `loading`、`error`、`gap`；`empty`、`stale` 按视图声明。

**写操作**：主按钮 ≤1；破坏性/不可逆操作先给计划与不可逆点并确认；`<1024` 只读；错误按统一 envelope 呈现；写后显示阶段推进，不要求手动刷新。

---

## 7. 文案预算

- 页面级 `PageHeader.note` **≤1 句**；缺口 `gap_note`、安全说明、状态、证据、错误、无障碍文本豁免。
- 信息块内**默认 0 句**解释性文字；禁止在 `section[data-block]` 内放解释性 `<p>`。允许：`[data-status-text]`、`[data-gap-note]`、`[data-evidence-note]`、`[data-error]`、`[data-a11y]`、`.viz-caption`、`.viz-legend`。
- 每个视图 3–5 个操作者问题，以问号结尾，首屏由 `data-q` 元素回答（值/状态/图）。
- 错误文案必须给下一步；禁止「本机浏览器」「本机终端」「本机 CLI」「本地改配置重启」等旧假设。
- 不得写「v0.x 未实现」之类用户可见版本字样；缺口用 L1 词 `设计未实现` 与 `data-gap-note`。

---

## 8. 缺口政策

1. **缺口显式**：无后端的能力/视图标 `gap`（19 个视图），呈现 `GapState` + 示意蓝图（`evidence="illustrative"`），**绝不显示假运行数据**；`gap_note` 说明缺什么、为什么、下一步。
2. **不伪造**：缺失字段显示 `未观察`（或 `尚未核查`），不补零、不插值、不编造对端/互联网/流量动画/能力运行态；示例或布局位置不得标为 observed。
3. **能力覆盖按后端实际**：`capabilities.json` 的 `coverage` ∈ `已实现 | 部分实现 | 设计未实现 | 尚未核查 | 不支持`；当前 62 条为 已实现 6、部分实现 19、设计未实现 37。逐条见 [`capability-ledger.md`](./capability-ledger.md)。
4. **部分实现**：有真实端点但部分能力无后端；视图内对无后端部分显式标注，不把部分实现写成完整实现。
5. **恢复路径**：`<1024` 写入口禁用并具名 `[data-readonly-reason]`；错误态给重试与下一步；引导/恢复仍保留本地与 `--remote` 两条路径。
6. **能力矩阵 `S/I/D/U/N/W` 与 UI 证据四档是两套轴**，不换算、不共用图例（R-119、R-212）。

---

## 9. 生成源与构建

| 生成物 | 来源 | 命令 |
| --- | --- | --- |
| `webui/design-tokens.css` | `webui/design-tokens.json` | `python3 webui/build_tokens.py`（`--check` 校验） |
| `webui/style.css` | `webui/css/*.css` | `python3 webui/build_css.py`（`--check` 校验） |
| `webui/src/view_meta.rs`、`webui/src/catalog.rs` | `webui/views.json`、`webui/capabilities.json` | `python3 webui/build_views.py`（`--check` 校验） |
| `docs/ui/view-design.md`、`docs/ui/capability-ledger.md` | 同上 | 同上（**勿手改**，由 `build_views.py` 拥有） |

`make webui-build` 先跑三个 `--check`，再 `cargo build --locked -p loimi-webui --target wasm32-unknown-unknown` 与 `trunk build --release`（见 [`mk/product/webui.mk`](../../mk/product/webui.mk)）。`webui/dist/` 只含入口 HTML、`design-tokens-*.css`、`style-*.css`、JS、Wasm。

**机器源**：[`webui/views.json`](../../webui/views.json)（39 视图、3–5 个问题、`first_screen`、状态、端点、能力、`gap_note`）；[`webui/capabilities.json`](../../webui/capabilities.json)（62 能力、覆盖、端点）；[`webui/design-tokens.json`](../../webui/design-tokens.json)（三层令牌与 `loimi.constraints`）。**不要手改生成物**。

---

## 10. 验证计划

**计划中的判定项（均已实际执行，结果见 §10.1）**：

| 判定 | 入口 | 说明 |
| --- | --- | --- |
| 令牌不变量 | `python3 webui/build_tokens.py --check`；`tests/webui/test_style.py` | 表面 Δ≥8、文本对比、状态色 ΔL、图表色对比、字号集、字体栈、无裸色 |
| 样式合成 | `python3 webui/build_css.py --check`；`tests/webui/test_style.py` | `style.css` = `webui/css/*.css` 拼接；无裸 hex/写死字号/第三方 URL；reduced-motion；断点；`@layer` 顺序；`charts.css` 不存在 |
| 视图与能力契约 | `python3 webui/build_views.py --check`；`tests/webui/test_view_contract.py` | 39 视图 / 62 能力 / 路由 / 问题 3–5 / 状态 / 生成物最新 / `SPA_ROUTES` 一致 |
| 图表契约 | `tests/webui/test_charts.py` | 图表 CSS 与调色板对比度（从 token 计算）、`data-viz-table`、`role="img"`、`data-viz-readout`、`aria-label`、ResizeObserver |
| 浏览器门禁 | `tests/webui/browser_test.py` | 39 视图 ready/error/empty 状态、首屏 `data-q` 在 900px 内、无横向溢出、标题/导航/面包屑/可访问名、主题、键盘/焦点、reduced-motion、320–1440 响应式、截图 |
| 真实二进制与打包 | `tests/webui/{gateway_login,single_binary,package_browser,wan_browser,multi_browser}.py`；`make webui-package` | 真实启动/引导/登录/会话/CSRF/SSE/独立打包 |
| 构建与静态门禁 | `make webui-build`、`make webui-test`、`make webui-verify`、`make verify-static`、`make verify-integration`、`make verify-build`、`make verify-vm`、`make product-test`、`make product-vm-test` | 以 lead 实际运行记录为准 |

**验收证据的填写规则**：只记录 lead 在指定提交/二进制上实际运行并保留原始输出的命令与结果；不得以设计合同、构建成功、单个单测或文档陈述代替；不得把旧 v0.7.0 WebUI 的检查数/截图/运行 ID/dist 哈希用于新 UI。

### 10.1 验收证据（2026-12-19，lead 实际运行）

基于基线 `7c880db` 的改动已本地提交（有意未签名，见 §10.2）。所有命令均在本机真实执行并保留原始输出；无可伪造项。

| 项 | 实际命令与结果 |
| --- | --- |
| 构建 | `make webui-build` 通过（`build_views.py --check`、`build_tokens.py --check`、`build_css.py --check`、wasm cargo、trunk 均通过）；`webui/dist` 5 成员：`index.html`、`design-tokens-cea7486a715e0a8b.css`、`style-c4657eda38660462.css`、`loimi-webui-a2987dabfd1772f3.js`、`loimi-webui-62690b3fce477c3c_bg.wasm`；dist 绑定 sha256 `e0615ba5f0c6a738c141d107a623af502c8d3bd8b33600668ce9a726ae707bf9` |
| 静态与主机测试 | `make webui-test` 通过：`tests/webui` 5 模块 **107** 项（`test_view_contract` 20、`test_style` 23、`test_entry_contract` 11、`test_webui` 39、`test_charts` 14）；`cargo test --locked -p loimi-webui --offline` **76** passed |
| 格式与 Lint | `make webui-fmt`（`cargo fmt --all -- --check` + ownct/proxy）通过；`make webui-clippy`（host workspace 全部 targets + wasm32 `-D warnings`）通过 |
| 浏览器门禁 | `tests/webui/browser_test.py`（`make webui-browser-test` 与 `make webui-verify`）通过：**1195** 项检查、**46** 张截图；run_id `20261219T040419Z-9a9a1701`；`2026-12-19T04:04:19Z` 至 `04:06:06Z`；Firefox `164.0a1`（`/opt/firefox-nightly/firefox`，geckodriver 0.37.1）；Selenium `4.54.0`；`report.validate_report` 对当前 dist 返回 `[]` |
| 浏览器门禁覆盖 | 39 视图（V-01/V-02 门禁单独验证；V-03–V-39 ready/gap 状态、首屏全部 `data-q` 完整位于 1440×900 内、无横向溢出、标题/面包屑/rail/标签页、可访问名与 aria 引用、无解释性段落）；V-16 初始 empty 与查询成功/失败；错误模式 17 个已实现/部分实现视图（具名 kind/stage/下一步/重试并可清除）；空模式 V-07/V-09/V-18/V-19/V-20/V-30；主题 `system/light/dark`、命令面板、V-12 查询、V-16 DNS 查询、V-07 计划→应用/不可逆确认/版本冲突/只读带、V-19 切换与冲突、维护请求→确认→完成与错误模式、320/375/414（fixture 内嵌框）/768/1024/1440 响应式、reduced-motion、未找到路由 |
| 真实二进制（单文件） | `tests/webui/single_binary.py` 通过：引导→登录→`/network/wan` 读取与刷新→总览 proxy 感知、`application/wasm`、API 401、session cookie HttpOnly、退出登录并刷新；`target/release/loimi` 38,886,352 字节（由 `cargo build --locked -p loimi --release --offline` 构建） |
| 独立打包 | `make webui-package` 通过：`target/loimi-webui.tar.gz` sha256 `b7552b90e105809ee7a1cb75186400690d41ca3068484518be8a350cd0fa6c37`（5 成员）；`tests/webui/package_browser.py` 通过（独立 tarball + 反向代理，引导/登录/刷新/API 读） |
| WAN 真实场景 | `tests/webui/wan_browser.py` 通过（单线路配置保存/在线应用/回滚、TCX 链读写与故障、诊断 address_missing 等）；`tests/webui/multi_browser.py` 通过（多 WAN 配置、权重/客户端校验、在线应用回切、`--start-lan`、1280/390 宽度） |
| 静态门禁 | `make verify-static` 通过（exit 0，35 tests OK）；`python3 tools/check_docs.py` 通过（186 文档、2343 链接、0 broken）；`python3 tools/check_policy.py` 通过（errors 空） |
| 集成与产品门禁 | `make verify-integration` 通过（contract 21、product/network contract 等全部 OK）；`make product-test` 通过；`make verify-build` `status: passed`；`make verify-vm` `status: passed`（含 cleanup collect/down passed）；`make product-vm-test` 通过（28 tests OK 等）；`make changelog-check` 通过；`packaging/test-install.sh target/release/loimi` 通过；`python3 tests/single_boot.py target/release/loimi` 通过 |
| 已知边界 | Chrome 未运行（本机无 Chrome 可驱动，门禁只驱动 Firefox）；systemd smoke 的 initramfs 访客环境限制同 `v0.7.0-acceptance.md` 既有记录；`git diff --check` 干净 |

### 10.2 提交状态

全部改动已在本地 `master` 提交（`feat: deliver remote management and rewrite the WebUI`，181 文件，+58074/−24853）。按用户指示**不签名提交**，后续由用户签名或重提交。`make verify` 的独立评审门禁未走；未改仓库 `commit.gpgsign` 配置、未伪造签名或评审。该提交尚未标记发布，`VERSION` 仍为 `0.6.3`。

---

## 11. 变更记录（v0.8.0 撤销清单）

| 旧设计（v0.1.0–v0.7.0） | v0.8.0 现行 |
| --- | --- |
| 旧 WebUI 源码/路由/样式/组件 | **整体废弃**；新 IA 12 域 + 39 视图；旧路由不存在（不做兼容层） |
| A 运维 8 组 / 33 项 + B 模型 20 行；`?mode=operator|model`；模式指示器 | **撤销**；12 个域 + 门禁；无模式指示器 |
| 双域强调色（A `#7FA8F0` / B `#4FD1C5`）、`accent-model` | **撤销**；单一强调色（深 `#6FD3F2` / 浅 `#0E6C85`） |
| 「不做通用图表框架 / 仪表盘画布 / 自由布局」；「图形是同一响应的第二编码」；「等价表格」 | **撤销**；通用可视化组件库（Canvas 2D/WebGL2 手写）；图形优先；表格仅查值/对比；精确值一步可达 |
| 39/62 列表-详情 → 表格优先的组件库结论 | **撤销**；图表/拓扑/时间线/矩阵优先；`DataTable` 仅查值/对比 |
| 旧深色 `#0A0B0D`/`#141619`/`#1D2024`/`#282C31`、浅色 `#E7EBF0`/`#F5F7FA`/`#FFFFFF`/`#EFF3F8`、旧强调 `#7FA8F0`/`#1D5FBF`/`#2A5FB8` | 新表面/文本/强调/状态/图表色板（[`visual-spec.md`](./visual-spec.md) §1–§3、§7） |
| 旧间距 4–40、页边距 24、卡内距 24、卡间距 32、区块 24 | 4–64；28 / 20 / 20 / 20 / 页底 32；判定视口 1440×900 与单页 ≤1200 保留 |
| 「正常态无点 / success 不得用于当前正常」 | `运行中` 弱实心绿点、`已停用` 弱空心环、`未知` 中性虚线环；强标记 ≤3；弱/强与三子通道（[`visual-spec.md`](./visual-spec.md) §3.2） |
| 每屏「恰一个 primary」 | **主按钮 ≤1**（有阶段转换时恰一个；纯只读屏为 0） |
| `webui/charts.css`；`index.html` 链接 `style.css` + `charts.css` | `charts.css` 删除；Trunk 产出 `design-tokens-*.css` + `style-*.css`；`style.css` 由 `webui/css/*.css` 合成 |
| 旧 `webui/src/ui.rs`、`lan_ui.rs`、`write.rs`、旧组件与旧视图 | 新代码布局：`webui/src/{views,components,viz,models}`；旧文件不保留 |
| 旧 `webui/design-tokens.json`（v0.1.0/v0.2.0/v0.7.0 令牌） | 新令牌（v0.8.0，`meta.version` 0.8.0）；`meta.owner = docs/ui/visual-spec.md` |
| v0.7.0 验收中的 WebUI 检查（15 条 SPA 路由、旧路由、`charts.css`、旧截图/检查数/run ID） | 仅作历史；**不得引用于新 UI**（见 [v0.7.0 验收](../product/v0.7.0-acceptance.md) 顶部横幅） |
| 离线等级 L0–L4、离线包可见性、渲染目标 I/II（`view-inventory.md`） | **不是 v0.8.0 现行 IA/交付**；离线与离线包未实现；<1024 降级只读保留 |

**保留的旧标准（下限）**：对比度、12px 字号下限、相邻表面 Δ≥8、强标记 ≤3、主按钮 ≤1、KPI ≤3、视觉焦点 1、独立主体 ≤4、1440×900 判定视口、单页 ≤1200、证据四档、L1 12 词、不伪造数据、<1024 降级只读、无第三方请求。

**旧文档处置**：`visual-spec.md` 已按 v0.8.0 重写；`information-architecture.md` 已按 12 域重写；`scope-inventory.md` §3/§5 已改判；`requirements-mined.md` 文末追加改判；`design-framework.md` 只改 §6 实现边界（131 条标准未重写）；`view-inventory.md` 加状态横幅；`data-contract.md` 加 §6 DOM 契约并作废 §4 域强调色；`v0.1.0`/`v0.2.0`/`v0.7.0` 产品文档加状态横幅；`webui-advanced-visualization-research.md` 标注第二编码/等价表格建议被取代并补 v0.8.0 落地。
