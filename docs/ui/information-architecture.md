# Loimi 管理 Web UI：信息架构（v0.8.0）

状态：**v0.8.0 重构设计基线，已落为路由表与视图元数据；视图实现与验收进行中**。本文定义 12 个域 + 门禁、39 个规范路由、路由约定与可视化优先规则。逐视图的问题/首屏键/状态/端点/能力落点见 [`view-design.md`](./view-design.md)（机器生成，与 [`webui/views.json`](../../webui/views.json) 同源）；本文不复制那张表。

前置：
- 范畴与 62 个能力 ID 的覆盖分母见 [`scope-inventory.md`](./scope-inventory.md)；行为唯一来源是 [功能矩阵](../capability-matrix.md)。
- 视觉语言与组件见 [`visual-spec.md`](./visual-spec.md)；设计基线与六条硬要求见 [`webui-redesign.md`](./webui-redesign.md)。
- 引导流程与认证合同见 [`bootstrap.md`](./bootstrap.md)；数据契约见 [`data-contract.md`](./data-contract.md)。

**历史注**：v0.1.0–v0.7.0 的「A 运维 8 组 / 二级 33 项」与「B 模型 20 行」两套导航树、A/B 双域模式切换（`?mode=operator|model`）与旧路由（`/network/routes`、`/wan`、`/lan`、`/dns/resolve`、`/proxy`、`/operations` 等）已随 v0.8.0 完整重构**整体废弃**，不再保留兼容层。本文只保留历史注，不再把两棵树列为现行 IA。

---

## 0. 设计约束（先于导航）

| 约束 | 出处 | 对 IA 的影响 |
| --- | --- | --- |
| 62 个能力必须都有可达落点 | [scope-inventory §0](./scope-inventory.md) | 39 个视图覆盖全部 62 个能力；缺口视图显式呈现 |
| owner 是多个自治模型，不是单一 controller | [design.md §1](../design.md) | **不做**全局健康度、全局配置版本、总览「一切正常」 |
| operation 是独立一级对象 | [runtime-composition §2](../runtime-composition.md) | `/runtime/operations` 是独立视图，`/runtime/operations/{id}` 是详情路由；不是某行的日志 |
| 控制面自恢复：不能停用最后一个可写入口 | [runtime-composition §3](../runtime-composition.md) | 系统域与运行时域保留可写入口与恢复说明；<1024 写入口具名禁用 |
| 能力 ID + scope 是寻址单位 | [runtime-composition §2](../runtime-composition.md) | 能力目录与能力详情走 `/runtime/capabilities/{id}`；scope 走 query，不进路径 |
| 普通设备无需 CA；「信赖网络」不是设备类型 | [model-map §2](../model-map.md) | 设备/租约列表不得有 Trusted/Ordinary 分类 |
| 递归 DNS 与权威 DNS 是独立运行职能 | [矩阵 L-DNS-04](../capability-matrix.md) | `/dns/views` 与 `/dns/authoritative` 是不同视图，不能合成一个「DNS 设置」 |
| 更多信息、更少解释性文字；每视图 3–5 个操作者问题，首屏可答 | 用户硬要求 4；[webui-redesign.md](./webui-redesign.md) | 每个视图有 3–5 个问题键与 `data-q` 首屏答案；文案预算见 §7 |
| 可视化优先：结构/趋势/分布/关系/异常用图表，表格仅查值/对比 | 用户硬要求 5；[webui-redesign.md](./webui-redesign.md) | 组件库与视图默认呈现以图表/拓扑/时间线/矩阵为主；表格不是默认 |

---

## 1. 现行导航：12 个域 + 门禁

### 1.1 设计原则

- 导航按**运维任务域**组织：12 个可点击域（overview、network、dns、routing、egress、http、traffic、trust、runtime、observability、integrations、system）+ 独立门禁（gate：`/login`、`/bootstrap`、`/settings`，不占 rail）。
- 顶栏（52px）+ 左侧域栏（232px，<1024 收为 64px 图标栏）+ 页内域标签栏（40px）+ 页头 + 内容。**没有模式指示器**，不区分 A/B 域。
- 域根路由重定向到该域的第一个视图；**39 个视图**是唯一的设计面（V-01–V-39）。
- **禁止**出现模型名作导航项（不能有「资源协调」组）；模型名只作行的归属/能力标签。
- 每个域内的视图由 `domain tabs` 切换；`overview`、`routing`、`traffic` 只有单视图，不显示标签栏。
- 命令面板（`Ctrl/Cmd+K`）可跳转到任意视图、能力与操作；`/` 与域根重定向由路由层处理。

### 1.2 域与路由表（现行，唯一来源）

| 域 key | 标题 | 根路由（重定向到） | 首视图 | 图标 | rail |
| --- | --- | --- | --- | --- | --- |
| `overview` | 总览 | `/overview` | `/overview` | `overview` | 是 |
| `network` | 网络 | `/network` → `/network/interfaces` | `/network/interfaces` | `network` | 是 |
| `dns` | 解析 | `/dns` → `/dns/views` | `/dns/views` | `dns` | 是 |
| `routing` | 分流 | `/routing` → `/routing/policies` | `/routing/policies` | `routing` | 是 |
| `egress` | 出站 | `/egress` → `/egress/nodes` | `/egress/nodes` | `egress` | 是 |
| `http` | HTTP 应用 | `/http` → `/http/rules` | `/http/rules` | `http` | 是 |
| `traffic` | 流量 | `/traffic` → `/traffic/sessions` | `/traffic/sessions` | `traffic` | 是 |
| `trust` | 信任 | `/trust` → `/trust/certs` | `/trust/certs` | `trust` | 是 |
| `runtime` | 运行时 | `/runtime` → `/runtime/capabilities` | `/runtime/capabilities` | `runtime` | 是 |
| `observability` | 观测 | `/observability` → `/observability/metrics` | `/observability/metrics` | `observability` | 是 |
| `integrations` | 集成 | `/integrations` → `/integrations/docker` | `/integrations/docker` | `integrations` | 是 |
| `system` | 系统 | `/system` → `/system/access` | `/system/access` | `system` | 是 |
| `gate` | 门禁 | `/login` | `/bootstrap` | `lock` | 否 |

**计数核对**：12 个 rail 域 + 1 个 gate；39 个视图；域根重定向由 `webui/src/router.rs` 与 `webui/views.json` 的 `domains[].root`/`route` 共同约束，`tests/webui/test_view_contract.py` 断言域根指向一个存在的视图路由。

**与设计基线的差异（已核对，以 `views.json` 为准）**：`.scratch/webui-redesign/design.md` §2 表中写 `/dns`→`/dns/explain`、`/egress`→`/egress/groups`；实际 `webui/views.json` 与 `router.rs` 为 `/dns`→`/dns/views`、`/egress`→`/egress/nodes`。本文按实际生成物写，并已报告 lead。

### 1.3 39 个规范路由（视图 → 路由）

| 视图 | 规范路由 | 标题 | 域 | 类型 | 首屏问题数 |
| --- | --- | --- | --- | --- | ---: |
| V-01 | `/bootstrap` | 首次引导 | gate | implemented | 3 |
| V-02 | `/login`（别名 `/settings`） | 登录与管理会话 | gate | implemented | 4 |
| V-03 | `/system/access` | 系统与接入 | system | partial | 4 |
| V-04 | `/system/config` | 配置导入导出与备份 | system | gap | 3 |
| V-05 | `/overview` | 待处置队列 | overview | implemented | 4 |
| V-06 | `/runtime/capabilities`（+`/{id}`） | 能力目录与能力详情 | runtime | partial | 4 |
| V-07 | `/network/interfaces` | 接口、区域、桥与 WiFi | network | implemented | 5 |
| V-08 | `/network/wan` | 上联与寻址 | network | implemented | 5 |
| V-09 | `/network/leases` | 地址租约与设备 | network | implemented | 4 |
| V-10 | `/network/boot` | 启动协调与交付 | network | gap | 4 |
| V-11 | `/network/ipv6` | IPv6 前缀与 RA | network | gap | 3 |
| V-12 | `/routing/policies` | 分流策略 | routing | partial | 4 |
| V-13 | `/dns/views` | 解析视图与规则 | dns | partial | 4 |
| V-14 | `/dns/local` | 本地名与来源 | dns | gap | 3 |
| V-15 | `/dns/authoritative` | 权威区与 AXFR | dns | gap | 3 |
| V-16 | `/dns/explain` | 查询解释 | dns | implemented | 4 |
| V-17 | `/dns/cache` | 答案贡献与缓存投影 | dns | gap | 3 |
| V-18 | `/egress/nodes` | 出口节点与协议链 | egress | partial | 4 |
| V-19 | `/egress/groups` | 分组、选择与健康 | egress | implemented | 4 |
| V-20 | `/egress/subscriptions` | 订阅与 provider | egress | implemented | 4 |
| V-21 | `/trust/certs` | 证书材料与签发 | trust | gap | 3 |
| V-22 | `/trust/tls` | 信任关系与终结范围 | trust | gap | 3 |
| V-23 | `/http/rules` | 反向代理规则 | http | gap | 3 |
| V-24 | `/http/exchanges` | HTTP 交换 | http | gap | 3 |
| V-25 | `/http/apps` | 应用宿主与插件视图 | http | gap | 3 |
| V-26 | `/traffic/sessions` | 承载与协议会话 | traffic | partial | 4 |
| V-27 | `/runtime/extensions` | 扩展目录与运行代 | runtime | gap | 3 |
| V-28 | `/runtime/composition` | 运行组合 | runtime | gap | 3 |
| V-29 | `/runtime/datapath` | 资源、claim 与数据面 | runtime | partial | 4 |
| V-30 | `/runtime/operations`（+`/{id}`） | operation 账本 | runtime | implemented | 4 |
| V-31 | `/runtime/config` | 配置层与覆盖 | runtime | partial | 4 |
| V-32 | `/observability/metrics` | 指标与历史 | observability | implemented | 4 |
| V-33 | `/observability/live` | 实时观测 | observability | implemented | 4 |
| V-34 | `/observability/recording` | 录制与回放 | observability | gap | 3 |
| V-35 | `/integrations/docker` | 容器 | integrations | gap | 3 |
| V-36 | `/integrations/ddns` | 动态 DNS | integrations | gap | 3 |
| V-37 | `/integrations/rule-data` | 规则数据集 | integrations | gap | 3 |
| V-38 | `/system/assistance` | 协作任务与授权 | system | gap | 3 |
| V-39 | `/system/workshop` | 制作工坊 | system | gap | 3 |

独立路由：`/login`（V-02）、`/settings`（V-02 会话管理别名）、`/bootstrap`（V-01）、`/maintenance`（维护窗口工具，不属于 39 视图）、`/`（重定向 `/overview`）。

**类型**：`implemented`（按后端实际能力完整交付）12 个、`partial`（有真实端点但部分能力无后端）8 个、`gap`（无后端，按设计态呈现、不显示伪造运行数据）19 个。逐视图问题、状态、端点与能力见 [`view-design.md`](./view-design.md)。

**能力落点**：39 个视图覆盖全部 62 个能力 ID；覆盖状态（已实现 6 / 部分实现 19 / 设计未实现 37）见 [`capability-ledger.md`](./capability-ledger.md)。

---

## 2. 路由约定

| 规则 | 形式 | 例 |
| --- | --- | --- |
| 视图 | `/<domain>/<view>` | `/network/interfaces`、`/dns/explain` |
| 域根 | `/<domain>` → 该域首视图 | `/network` → `/network/interfaces` |
| 能力详情 | `/runtime/capabilities/{capability_id}` | `/runtime/capabilities/L-DNS-01` |
| operation 详情 | `/runtime/operations/{operation_id}` | `/runtime/operations/op-4c19` |
| 门禁 | `/bootstrap?t=<token>`、`/login`、`/settings` | 见 [`bootstrap.md`](./bootstrap.md) |
| 独立页 | `/maintenance` | 维护窗口工具 |
| 查询参数 | `?if=`、`?destination=`、`?source=`、`?window=` 等走 query，不进路径 | `/network/interfaces?if=lan0` |
| 根 | `/` → `/overview` | — |

**重定向**：`/` 与 12 个域根由客户端路由 `replaceState` 到规范路径；不保留旧路由的别名或重定向（旧 `/network/routes`、`/wan`、`/lan`、`/dns/resolve`、`/proxy`、`/operations` 均为未知路径 → 具名未找到页）。`/settings` 是 V-02 的别名（会话管理面），不是旧设置页的兼容层。

**未知路由**：渲染具名「未找到」页并列出 12 个域入口；不静默回落到总览。

**SPA 路由表**：[`crates/loimi/src/embedded_ui.rs`](../../crates/loimi/src/embedded_ui.rs) 的 `SPA_ROUTES` 必须包含 39 个规范视图路由、11 个非视图域根（`/overview` 已是视图路由）、`/settings`、`/maintenance`、2 个详情路由、`/`，共 **55 条**；`tests/webui/test_view_contract.py` 断言其与 `webui/views.json` 一致；未列入的路径由服务端返回 404（JSON 错误 envelope）。

**标题与位置**：每个视图有 `page_title`；面包屑为 `总览 / <域> / <视图>`；当前域在 rail 上 `aria-current="page"`，当前视图在域标签栏上 `aria-current="page"`；浏览器标签标题 `<视图标题> · Loimi`。

**命令面板**：`Ctrl/Cmd+K` 打开；空查询列出全部视图，非空查询过滤视图与能力（能力跳 `/runtime/capabilities/{id}`）；`↑↓` 选择、`Enter` 打开、`Esc` 关闭；`[data-palette]`、`#palette-input`、`[data-palette-result]`。**当前实现未接入 operation 条目**（设计基线中的「操作」项待补）。

---

## 3. 详情路由

| 对象 | 路由 | 说明 |
| --- | --- | --- |
| 能力 | `/runtime/capabilities/{id}` | 能力目录 V-06 的详情态；`id` 为 62 个固定能力 ID 之一；`router::capability_id()` 解析 |
| operation | `/runtime/operations/{id}` | operation 账本 V-30 的详情态；`router::operation_id()` 解析；`?idempotency_key=` 由后端支持，用于重查 |

**详情路由行为**：详情路由是同一视图的深度态（不是新视图）；对象不存在时显示具名未找到/错误态与返回入口；不得静默落回列表。`/runtime/operations` 的 `?id=` / `?idempotency_key=` 查询参数用于查值，不改变路径。

---

## 4. 与旧 IA 的撤销说明（A/B 双域模式不再适用）

**A/B 双域模式（A 运维 / B 模型）已从现行设计中撤销**，理由：
1. 用户指令撤销了「表格优先 / 图形是第二编码」的框架，39 个视图成为唯一设计面；两棵树是同一批视图的两种导航组织，保留它们只会复制路由与组件。
2. 现行 39 个视图按 12 个任务域组织，`/runtime/capabilities` 与 `/runtime/capabilities/{id}` 已承担能力目录与能力详情；B 树的 `/model/*` 路由与 `?mode=` 参数不再存在。
3. 双域强调色（A `#7FA8F0` / B `#4FD1C5`）与 `accent-model` 令牌已删除；现行只有一个强调色（深 `#6FD3F2` / 浅 `#0E6C85`），域识别由 rail 当前项、域标签栏、面包屑与图标承担，**不靠按域换色**。

**`data-contract.md` §4 的域强调色条款（A 蓝 / B 青）随之作废**；该文件 §4 现为「已知违反项（历史）」，v0.8.0 的新 DOM 数据属性契约见该文 §6。

**仍保留的约束**：同一对象的状态词逐字一致（同一数据源、同一词表）；写路径唯一（`plan → apply` + operation 账本）；稳定 URL 与深链；`operation` 只有一个身份地址（`/runtime/operations/{id}`）。

---

## 5. 可视化优先规则（撤销旧 §5 的「不做图表框架 / 图形是第二编码」）

### 5.1 撤销声明

以下旧条款**整体撤销**，不再作为设计或评审依据：
1. 「**不做**：通用图表框架、仪表盘画布、自由布局面板。数据面不需要。」（旧 §5）
2. 「39/62 是列表-详情，图形/矩阵类合计仅 9 条，不值得为它们做重型可视化框架」与「组件库重心在表格」（旧 §5、旧 `scope-inventory.md` §5）。
3. 「每个图形都是**同一响应的第二编码**，不是新数据源；**表格是等价文本呈现**」（旧 §5 的 v0.7.0 细化与可视化研究 §4）。
4. 「**不以表格为默认呈现**」的反面表述：旧组件库以 `DataTable` 为 P0 重心、图形为 P2 的优先级表。

### 5.2 现行规则

1. **图形优先**：结构、趋势、分布、关系、异常使用图表/拓扑/时间线/矩阵/栅格；**不以表格为默认呈现**。
2. **表格仅用于逐行逐列精确查值或字段对比**；表格不是图形的默认替代。
3. **图形必须比表格多给可判读洞察**：趋势、形状、分布、排序、关联、异常；只换皮不增加洞察的图不算交付。
4. **精确值一步可达**：图表自带 `数据表` 披露（`data-viz-table`）、抽屉或浮层；不能要求用户从像素反推。
5. **每个图形标注证据档**：直接观察 / 确定性推导 / 推断 / 示意（非事实）；缺口视图的蓝图必须标 `示意（非事实）`。
6. **降级链**：WebGL2 → Canvas 2D → DOM 表/文本；`MetricRaster` 在 WebGL2 不可用时回退 Canvas 2D；空数据 `data-empty`；未观察显示 `未观察`；**不插值、不补零、不画虚构对端/互联网/流量动画**。
7. **无障碍**：`role="img"` + `aria-label`、键盘读数（`data-viz-readout` + `aria-live`）、图例、数据表、`prefers-reduced-motion`；颜色不作唯一通道。
8. **不得在图形上直接放写按钮**；写入口在表单/抽屉/对话框。

### 5.3 组件库重心（现行）

| 类别 | 组件 | 说明 |
| --- | --- | --- |
| 图表 | `TimeSeriesChart`、`BarChart`、`Heatmap`、`Timeline`、`TopologyGraph`、`MetricRaster`（WebGL2）、`Sparkline`、`VizDataTable`、`VizFrame` | 手写 Canvas 2D / WebGL2；无第三方图表库；均带数据表、读数、ResizeObserver、主题重绘 |
| 结构 | `AppBar`、`Rail`、`DomainTabs`、`PageHeader`、`Block` | 壳与页头；`data-block` 区块 |
| 状态 | `StatusGlyph`、`EvidenceBadge`、`Chip`、`Notice`、`Kpi`、`Freshness` | 12 词表 + 形状；证据四档；KPI ≤3 |
| 数据 | `DataTable`、`KeyValue`、`CodeBlock`、`CopyButton`、`RelativeTime` | 仅查值/对比；精确值 |
| 交互 | `Button`、`IconButton`、`Segmented`、`Field`、`ErrorSummary`、`Drawer`、`Dialog`、`Toast`、`CommandPalette` | 主按钮 ≤1；抽屉/对话框/命令面板焦点与 Esc |
| 状态呈现 | `Loading`、`EmptyState`、`ErrorState`、`GapState` | loading/empty/error/gap；stale 由 `Freshness` |

**设计契约中尚未实现的组件**：`Donut`、`PathFlow`、`PoolMatrix`、`Topology3D` 不主张已存在；不得在文档或界面中声称已交付。

---

## 6. 状态与首屏

- 根元素 `main` 内的视图根带 `data-view-id`、`data-view-route`、`data-view-state`（`ready|loading|error|empty|gap`）。
- 每个视图声明 3–5 个操作者问题；首屏 `data-q` 键与 `views.json` 的 `first_screen` 一致，必须在 1440×900 判定视口内不滚动可见。
- 必需状态：`implemented`/`partial` 至少 `loading`、`error`、`ready`；`gap` 至少 `loading`、`error`、`gap`；`empty` 与 `stale` 按视图声明。
- `stale` 仍为 `ready`，但带 `Freshness stale=true`；`gap` 视图显示 `GapState` + 示意蓝图，**绝不显示假运行数据**。
- 写入口在 `<1024` 禁用并具名 `[data-readonly-reason]`；主按钮每屏 ≤1。

---

## 7. 文案预算

- 页面级 `PageHeader.note` ≤ 1 句（缺口/安全/状态/证据/错误/无障碍文本豁免）。
- 信息块内默认 0 句解释性文字；禁止在 `section[data-block]` 内放解释性 `<p>`；允许 `[data-status-text]`、`[data-gap-note]`、`[data-evidence-note]`、`[data-error]`、`[data-a11y]`、`.viz-caption`、`.viz-legend`。
- 错误文案必须给下一步；不得出现「本机浏览器」「本机终端」「本机 CLI」「本地改配置重启」等旧假设。

---

## 8. 未决与历史

1. **旧 A 树二级项是否收敛**（R-173①）：随 A/B 双域撤销而关闭；39 个视图即现行设计面。
2. **`/runtime/capabilities` 与 `/model/composition` 的关系**（R-173②）：B 树撤销，`/model/composition` 不存在；能力详情走 `/runtime/capabilities/{id}`，运行组合在 `/runtime/composition`（V-28，gap 视图）。
3. **总览「哪些能力被阻断」**（R-173③）：现行 `/overview` 回答 `attention`、`pulse`、`last-change`、`freshness` 四个问题；不设计全局健康分。
4. **窄屏**：已裁定 <1024 降级只读（`design-framework.md` R-29）；v0.8.0 沿用。
5. **离线与离线包**：`offline-resilience.md` 的 L0–L4 与离线包可见性**不是 v0.8.0 的现行 IA**；离线/离线包能力未实现，不在主张内（见 [`view-inventory.md`](./view-inventory.md) 状态横幅）。
