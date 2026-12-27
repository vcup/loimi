# `docs/ui/`：管理 Web UI 设计文档

状态：**v0.8.0 完整重构已实现、通过集成验证并已本地提交（有意未签名，见 webui-redesign.md §10.2）**。v0.8.0 整体重写 WebUI：Leptos 0.6 CSR（[`webui/`](../../webui)，crate `loimi-webui`）+ 手写 Canvas 2D / WebGL2，零新增依赖；旧 v0.1.0–v0.7.0 WebUI 的代码、路由、样式、组件已废弃，**不做兼容层**。本目录的现行设计文档：设计基线 [`webui-redesign.md`](./webui-redesign.md)、39 视图 [`view-design.md`](./view-design.md)（生成）、62 能力 [`capability-ledger.md`](./capability-ledger.md)（生成）、视觉规范 [`visual-spec.md`](./visual-spec.md)、信息架构 [`information-architecture.md`](./information-architecture.md)。**验收证据见 [webui-redesign.md](./webui-redesign.md) §10.1**（由 lead 实际运行记录）；旧 v0.7.0 验收中的 WebUI 证据只适用于已移除的旧 UI，不得引用于新 UI（见 [v0.7.0 验收](../product/v0.7.0-acceptance.md) 顶部横幅）。

**范围边界（避免误读）**：v0.8.0 交付的是 **39 个视图（12 个域 + 门禁）**；62 个固定能力 ID 的 UI 覆盖按 [`capability-ledger.md`](./capability-ledger.md) 登记（当前：已实现 6、部分实现 19、设计未实现 37），**缺口显式**，不声称未实现的能力已交付。本目录存放设计文档与生成文档，不含实现代码与视觉资产。

## 这个目录是什么

loimi 的管理面不是一套通用 DevOps 面板，而是**多个自治模型的配置与观察入口的组合**。所以 UI 设计不能从组件库或页面模板出发，必须先回答"要覆盖哪些能力、每项能力的哪个状态必须可见"。本目录就是那层回答。

与 `docs/` 下其它目录的分工：

| 文档 | 回答什么 | 不回答什么 |
| --- | --- | --- |
| 本目录 | Web UI **必须覆盖什么**、怎么组织、哪些约束必须表达 | 页面像素、组件实现、交互时序 |
| [`docs/models/management/design.md`](../models/management/design.md) | 一次管理变更**如何完成**：plan/execute/inspect、配置来源、operation 账本、恢复 | UI 长什么样 |
| [`docs/runtime-composition.md`](../runtime-composition.md) | 能力如何组合、启停、交接；五视图与热重组协议 | 页面组织 |
| [`docs/capability-matrix.md`](../capability-matrix.md) | **62 个固定能力 ID** 的权威定义与证据状态 | UI 落点 |
| 各 `docs/models/*/design.md` | 每个模型的领域语义、状态与失败 | UI 表达 |
| [`ROADMAP.md`](../../ROADMAP.md) | UI 属于哪个阶段、退出条件是什么 | UI 具体设计 |

**一句话**：能力矩阵定义"分母"，模型设计定义"语义"，本目录定义"哪些语义必须在界面上出现"。

## 文档清单

| 文档 | 状态 | 内容 |
| --- | --- | --- |
| [`webui-redesign.md`](./webui-redesign.md) | **v0.8.0 现行基线** | 公开设计基线：六条用户硬要求、技术决策、IA/路由、视觉语言、组件/可视化库、状态、文案预算、缺口政策、生成源、验证计划与变更记录 |
| [`visual-spec.md`](./visual-spec.md) | **v0.8.0 现行（令牌唯一规范来源）** | 新色板与对比度表、字号/字体、间距/布局、组件规格、图表调色板与规则、主题、密度、无障碍、<1024 降级只读、文案预算、变更记录；v0.1.0/v0.7.0 表已作废 |
| [`information-architecture.md`](./information-architecture.md) | **v0.8.0 现行** | 12 个域 + 门禁、39 个规范路由、路由约定、详情路由、命令面板、可视化优先规则；A/B 双域与「不做图表框架」已撤销 |
| [`view-design.md`](./view-design.md) | **v0.8.0 现行（机器生成，勿手改）** | 39 个视图的规范路由、类型、能力、3–5 个操作者问题与首屏键、必需状态、后端端点、缺口说明；由 [`webui/build_views.py`](../../webui/build_views.py) 从 [`webui/views.json`](../../webui/views.json) 生成 |
| [`capability-ledger.md`](./capability-ledger.md) | **v0.8.0 现行（机器生成，勿手改）** | 62 个固定能力 ID 的 UI 交付覆盖（已实现/部分实现/设计未实现/尚未核查/不支持）、视图落点、后端端点与说明；由 `build_views.py` 从 [`webui/capabilities.json`](../../webui/capabilities.json) 生成 |
| [`scope-inventory.md`](./scope-inventory.md) | **v0.8.0 现行（§3/§5 已改判）** | 范畴总账：62 个能力 ID 逐条落点、声明式系统类比的边界、UI 必表达的硬约束清单；§5 的 6 类呈现映射改为图表优先；覆盖状态见 `capability-ledger.md` |
| [`spec-review.md`](./spec-review.md) | 历史（v0.1.0 设计期） | 本目录成文过程的独立核对记录：逐条结论、发现的错误、仍无法核实项 |
| [`declarative-model.md`](./declarative-model.md) | **当前有效，已与 `scope-inventory.md §2.2` 对齐** | 面向使用者的解释性文档（为什么"未知"不是失败、为什么配置与实际会分离）。§10 术语对照已标注近似度，§11 列出与 k8s 类比的四条断裂点 |
| [`bootstrap.md`](./bootstrap.md) | **当前有效（认证合同不变；v0.8.0 视图重设计）** | 首次启动引导：随机 token 附 URL → 创建管理员 → 失效。唯一判定是「是否已有用户」；含 token 规格、本地与远程恢复路径、单管理员影响、登录限速与 cookie/CSRF。v0.8.0 只重设计 `/bootstrap`、`/login`、`/settings` 的界面与路由，认证合同不变 |
| [`data-contract.md`](./data-contract.md) | **当前有效；v0.8.0 新增 §6 DOM 数据属性契约** | 实体唯一前缀（R1）、L1 12 词表（R3）、证据四档、`schema_version`、未观察；§4 旧域强调色作废；§6 列 `data-view-*`/`data-q`/`data-block`/`data-l1`/`data-evidence`/`data-gap`/`data-error-state`/`data-readonly-reason` 等 DOM 契约 |
| [`design-framework.md`](./design-framework.md) | **当前有效（131 条标准未重写；§6 已加 v0.8.0 说明）** | 10 条原则、15 个维度、131 条可判定标准；§6 实现边界：Rust/Leptos CSR + 手写 Canvas 2D/WebGL2，F-11/R-120 状态不变，呈现默认图表优先，S-9.1 上限保留 |
| [`requirements-mined.md`](./requirements-mined.md) | **当前有效 + 文末 v0.8.0 改判** | 212 条 UI 约束（R-001–R-212）；文末「v0.8.0 改判（用户指令覆盖）」列出 R-175/R-176/R-177/R-160/R-162/R-183 等的现行裁定与仍有效条款 |
| [`view-inventory.md`](./view-inventory.md) | **背景 + v0.8.0 状态横幅** | 39 个视图的 13 项特质分析与拆分判据；v0.8.0 起 39 视图已落为设计面（见 `view-design.md`）；A/B 双域与离线/离线包列不再是现行 IA |

## 本轮新增：设计框架层

2026-12-05 起，本目录增加了一层**框架层文档**。它与上文"范畴层"（`scope-inventory.md` 等）的分工是：

- **范畴层**回答"必须覆盖哪些能力、哪些语义必须可见"
- **框架层**回答"界面必须满足什么标准才能算合格"

框架层的文档分三类：**规范**（`requirements-mined.md`、`view-inventory.md`、`design-framework.md`）、**研究**（`dual-domain-presentation.md`、`offline-resilience.md`、`browser-resident-architecture.md`）、**整合与审校记录**（见下）。按阅读顺序：

| 文档 | 内容 | 为什么需要它 |
| --- | --- | --- |
| [`requirements-mined.md`](./requirements-mined.md) | 从 53 份文档（实际引用 39 份）提取的 **212 条** UI 约束（R-001–R-212），每条带 `文件:行号` 与原文引用；390 组引用零越界、211/212 引文逐字命中 | 把散落在 15,490 行设计文档里的 UI 约束集中成可引用清单 |
| [`view-inventory.md`](./view-inventory.md) | 从 12 个模型语义推导的 **39 个视图**（V-01–V-39），每视图 **13 项特质**分析（信息 6 / 操作 4 / 用户 3）、A/B 重叠论证、15 个否决候选；总表 **9 列**（第四轮加「离线等级」L0=6/L1=18/L2=15，第五轮加「渲染目标集合」39/39 为 `I+II` 与「离线包可见性」是 27/部分 7/否 5） | 回答"到底需要多少视图"，并证明这个数量 |
| [`design-framework.md`](./design-framework.md) | **10 条原则、15 个维度、131 条可判定标准、145 项判定清单**；不含任何组件/颜色/尺寸/布局 | 回答"界面满足什么标准才算合格"，且每条可判定 |
| [`dual-domain-presentation.md`](./dual-domain-presentation.md) | **双域呈现差异研究**（1077 行）：把"呈现"拆成 5 个槽位（前 3 槽必须一致），给出 DD-1 – DD-15 呈现分域规则、P-7 与 §4 的修正方案、切换机制 SW-1 – SW-5。**已整合进框架**（第三轮）：P-7、§4.1/4.2/4.4/4.7、S-7.5、新维度 3.14、F-12 | 回答"同一对象在 A/B 两域的呈现可以且应该差多少"，并证明差异的边界 |
| [`offline-resilience.md`](./offline-resilience.md) | **离线与生存能力研究**（1330 行）：5 种失败拓扑（T1–T5）、离线能力分级 **L0–L4**、**17 条原则 O-1–O-17**（每条含标准/判定/违反/来源）、39 个视图的分级建议、生存场景（倒计时回滚、崩溃、断网、带外路径）、对技术选型的修正建议。**已整合进框架**（第四轮）：P-1 追加判定、S-9.3 四分→五分、新增 S-3.13、新增维度 3.15（S-15.1–S-15.7）、F-13/F-14、U-17–U-20；视图等级落入 `view-inventory.md`。**第五轮加严**：§4.4 从「SW 缓存错配」扩到「构建期产物错配」（预渲染 HTML / WASM / 本地数据 schema / 离线包 schema 四者互校，不匹配即降级为不水合）；框架侧 S-15.7 加严、新增 S-15.8 | 回答"网关不可达时面板还能做什么、以及为此 SSR 还能不能用" |
| [`browser-resident-architecture.md`](../research/browser-resident-architecture.md) | **浏览器端运行与存储架构研究**（662 行）：推荐**形态 D「一份源码、双目标、端口隔离」**——目标 I（SSR + islands，默认）与目标 II（构建期预渲染 + 全静态 CSR，`trunk`）由同一份组件树编出；数据层抽成 `GatewayPort` trait，`HttpPort`（服务端）/ `LocalPort`（浏览器 SQLite）两个实现；`#[server]` 只允许出现在 `HttpPort` 内（`grep` 可判定）。给出「同构便利」的拆解（可切换性 100% 保留、SSR 兑现不可保留）、**离线包（Offline Bundle）**这一诚实落点、6 个前置 spike（S1–S6）。**已整合进框架**（第五轮）：F-13→F-13a/F-13b、S-15.1 加渲染目标集合、新增 S-15.8、加严 S-15.7、U-21、`view-inventory.md` 加渲染目标集合列与离线包可见性列、`ui-framework-selection.md` 条件 5(b)/6/8 加严、`offline-resilience.md` §4.4 扩面。**L0–L4 分级未改动**（该研究 §7.1 判定其架构中立） | 回答「完全跑在浏览器端、数据在浏览器端」这一设想成立到什么程度、代价是什么、该怎么选 |

配套的独立审校与修复记录：

| 文档 | 内容 |
| --- | --- |
| [`framework-cross-review.md`](./framework-cross-review.md) | 独立交叉审校：212 条需求逐条回源、390 组引用零越界、113 条标准与 125 项判定清单双向对射、11 条阻断级问题、11 个可复跑校核脚本 |
| [`fixes-round2.md`](./fixes-round2.md) | 11 条阻断级问题的修复记录（标准 111→113，判定 122→125，冲突 F-7→F-11） |
| [`vsfix-report.md`](./vsfix-report.md) | `visual-spec.md` 对比度数据重算：发现 4 个标称值来自已废弃的旧 card `#181A1D`；`line-strong` 与 `text-tertiary` 的 WCAG 违规已修 |
| [`integrate-round3.md`](./integrate-round3.md) | 第三轮整合记录：两份研究（双域呈现、样式层）如何进入框架与视觉规范，逐条给出位置、统计变化、待人决策项 |
| [`integrate-round4.md`](./integrate-round4.md) | 第四轮整合记录：两份新研究（离线与生存能力、浅色主题业界实践）如何进入框架与视觉规范；**D-1 裁定**、3.15 新维度、S-9.3 五分、S-3.13、视图离线等级列、统计变化与剩余待人决策项 |
| [`integrate-round5.md`](./integrate-round5.md) | 第五轮整合记录：`browser-resident-architecture.md` 如何进入框架与视图清单；**F-13 拆为 F-13a/F-13b**、S-15.1 加渲染目标集合、新增 S-15.8（离线包自述）、S-15.7 加严（本地库加密 / 导出包脱敏或加密 / 清除可验证）、U-21、视图总表两列（渲染目标集合 39/39 为 `I+II`、离线包可见性 是 27 / 部分 7 / 否 5）、条件 5(b)/6/8 与 §4.4 加严、统计变化与仍需人决策项（含「**未改动 L0–L4 等级**」的逐值核对） |

### 框架层的三条硬约定

1. **框架不写实现**。`design-framework.md` 全文零组件名、零色值、零尺寸、零布局位置。任何"用 X 组件""放在左边"的表述都属于越界。
2. **框架不裁决文档冲突**。文档之间或文档内部的冲突原样保留在 `design-framework.md §7`（**15 个条目 / 14 个冲突编号 F-1–F-11、F-13a、F-13b、F-14**（F-12 已解决留档）、3 处结构性张力、**21 项待定编号 U-1–U-21**、**37 项已解决 R-1–R-38**（R-15 留空防错位））。**当前仍待裁定的只剩 F-11 一条**（collation 分支已由研究闭合，剩余待证缩为"虚拟滚动 + ARIA"），以及 **U-18** 一项与 **U-14 的两个残项**（四个待确认缩项的处置、`decision_id` 签发人——这两项按 `requirements.md:26,61` 必须用户确认）。**已关闭**：F-1 – F-5 → R-16 – R-20；F-6 – F-10 → R-21 – R-25；F-12 → R-6；F-13a → R-26；F-13b → R-27；F-14 的"未决时长" → R-14、其"最低支持构建"补丁 → R-28；U-1 → R-29、U-2 → R-30、U-3 → R-31、U-4 → R-32、U-5 → R-33、U-6 → R-4、U-7 → R-7、U-10 → R-8、U-11 → R-9、U-12 → R-10、U-13 → R-11、U-14（部分）→ R-12、U-16 → R-25、U-19 → R-13、U-20 → R-14；**U-8 → R-34、U-9 → R-35、U-15 → R-36、U-17 → R-37、U-21 → R-38**。**2026-12-06 的自主裁定**只覆盖可由既有文档推导的事项（见 `design-framework.md §7` 首段与 §0.4 第 4 条），涉及缩分母与组织授权的仍留用户。
3. **框架不依赖任何已画的稿**。上一轮的 Penpot 稿只作为**负面教训**来源（见 `design-gaps.md`），不作为设计依据，也不作为验收基准。

### 技术选型

框架选型经过两轮，第二轮修正了方法论：

| 文档 | 内容 | 状态 |
| --- | --- | --- |
| [`ui-framework-selection.md`](../research/ui-framework-selection.md) | **重估后的框架选型**：按「心智模型简洁性 / 自建组件成本 / 状态可预测性 / Rust 类型贯通」评估，**不含组件库成熟度**。推荐 **Leptos SSR + islands**（33 视图零 WASM，6 个客户端岛） | **研究结论（未变）**；**v0.1.0 实际交付形态与之不同**，见下方「v0.1.0 的实际交付形态」 |
| [`hypermedia-routes.md`](../research/hypermedia-routes.md) | 超媒体与极简路线研究：34/39 视图可纯服务端渲染；5 个必须客户端化的视图**均无写路径**；Datastar 的「状态在服务端」不成立 | **条件性备选**（不是并列的当前结论）：仅当 `ui-framework-selection.md` §5.1 采纳条件 5(b) hydration spike 失败、且不选全 SPA 时，按该文 §5.2.A 的第一顺位替代。它**不被**列为独立推荐，见下方「两条路线的次序」 |
| [`ui-tech-feasibility.md`](../research/ui-tech-feasibility.md) | 四方案技术可行性（A 全 Rust / B Yew+pwt / C TS+React / D 混合），含框架约束反推 | 参考，推荐结论已被 `ui-framework-selection.md` 取代；其一手实测（`pwt` 移植 81 error / `leptos-struct-table` 6,796 行 0 ARIA）仍是 `F-11` 的证据来源 |
| [`rust-wasm-ui-landscape.md`](../research/rust-wasm-ui-landscape.md) | Rust WASM 生态初查 | **方法论已修正**：其主依据是组件库成熟度，而组件库可自建 |
| [`webui-design-standards.md`](../research/webui-design-standards.md) | 业界设计标准（WCAG / Carbon / K8s / SNMP），153 个来源 URL，区分「强制 / 惯例 / 无共识」 | 参考 |
| [`rust-i18n-collation.md`](../research/rust-i18n-collation.md) | Rust 中文排序：ICU4X 实测支持拼音序；**collation 放服务端 → WASM 增量为 0**；给出 X12a/X12b/X12c 三条判定项 | **当前结论（collation 项）**：已并入 `design-framework.md` S-11.4 判定段并闭合 `F-11` 的 collation 分支（2026-12-06） |
| [`styling-layer.md`](../research/styling-layer.md) | **样式层方案**（1173 行）：推荐 Lightning CSS + CSS Modules + `@layer` + `data-*` 变体 + `@property` 令牌 + `light-dark()`，构建在 `build.rs`；发现 `visual-spec.md` 浅色主题两个缺陷（FINDING-1 已修、FINDING-2 已由 **D-1 裁定**为「C 的形式 + A 的内容」） | **当前结论**（样式层）；FINDING 见 `visual-spec.md` §10 |
| [`light-theme-practices.md`](../research/light-theme-practices.md) | **浅色主题业界实践**（940 行）：8 个设计系统的浅色层级/阴影/描边取色对比、WCAG 与 APCA 的适用边界、双主题令牌架构；回答 D-1，推荐「**C 的形式 + A 的内容**」，并给出浅色令牌建议值（§6.3） | **当前结论**：D-1 已据此裁定，值落入 `visual-spec.md` §10.4 |

**两条路线的次序（不是两个并列的当前结论）**：默认目标是 [`ui-framework-selection.md`](../research/ui-framework-selection.md) 的 **Leptos SSR + islands**；[`hypermedia-routes.md`](../research/hypermedia-routes.md) 的 **Askama/Maud + htmx + 5 个岛**是同一条路线的另一份推导，地位是**条件性备选**——触发条件是 `ui-framework-selection.md` §5.1 采纳条件 5(b)（`<table>`/`<tbody>` 的 hydration spike）失败，且不采用全 SPA（其条件 6）。触发时优先改的是**渲染目标**（切到目标 II），备选路线只在"目标 I 不可修"时启用；理由见该文 §5.2.A 的排列顺序。两份文档的视图分布计数不同（33/6 vs 34/5，差在 V-39），该差异已被判定为**不影响结论**（`ui-framework-selection.md` §3.4.2），不得据它二选一。**结论：任何时刻只有一条"当前结论"（Leptos SSR + islands），另一条是它的有条件替代。**

**v0.1.0 的实际交付形态（2026-12-08）**：v0.1.0 WebUI 以 **Leptos CSR**（静态壳 + 客户端渲染 + `HttpPort`）交付，**不是**上面的 SSR + islands 结论。该形态在 [`docs/product/v0.1.0-webui-design.md`](../product/v0.1.0-webui-design.md) §1.3(b) 被声明为 **v0.1.0 已接受的显式渲染目标 `I-（CSR 子集）`**（离线等级 L0，界面元信息行可见）。本目录的**选型研究结论本身未被修改**——两者是"研究推荐"与"v0.1.0 交付"的关系，**不得互相覆盖**：既不得把 v0.1.0 的 CSR 交付改写成研究结论已变更，也不得用研究结论否定 v0.1.0 已接受的形态。`design-framework.md` S-15.1 的渲染目标枚举（`I` / `II` / `I+II`）尚未增补 CSR 形态，属框架文档滞后。

**v0.8.0 的技术形态（2026-12-18）**：**Leptos 0.6.15 CSR + 手写 Canvas 2D / WebGL2，零新增依赖**；ADR-0002（自有源码全 Rust）继续有效；Trunk 构建产出 `design-tokens-*.css` + `style-*.css`（`style.css` 由 `webui/css/*.css` 合成，`charts.css` 已删除）。**不交付 SSR/islands、离线/离线包、A/B 双域**；上述选型研究与离线研究保留为背景，不是 v0.8.0 的交付承诺。详见 [`webui-redesign.md`](./webui-redesign.md) §2。

**旧文档处置**：`visual-spec.md` 已按 v0.8.0 重写（旧表作废）；`information-architecture.md` 已按 12 域重写（A/B 双域与旧路由撤销）；`scope-inventory.md` §3/§5 已改判；`requirements-mined.md` 文末追加「v0.8.0 改判（用户指令覆盖）」；`design-framework.md` 只改 §6 实现边界（131 条标准未重写）；`view-inventory.md` 加状态横幅（逐视图特质分析保留为背景）；`data-contract.md` 新增 §6 DOM 数据属性契约并作废 §4 旧域强调色；`bootstrap.md` 加 v0.8.0 视图重设计说明（认证合同不变）；`docs/product/{v0.1.0-webui-design,v0.2.0-webui-design,v0.7.0-acceptance,webui-advanced-visualization-research}.md` 加状态横幅/改判；`webui-package.md` 更新构建产物与路由表。

**选型的关键约束**：框架选型服务于 `design-framework.md` 的 131 条标准，**不因技术便利而降低标准**。若某标准被证明无框架可满足，应记为冲突（`design-framework.md §7`），而非删除标准。

### v0.8.0 生成文档与构建命令

| 生成物 | 源 | 命令 |
| --- | --- | --- |
| [`view-design.md`](./view-design.md)、[`capability-ledger.md`](./capability-ledger.md)、`webui/src/{view_meta,catalog}.rs` | [`webui/views.json`](../../webui/views.json)、[`webui/capabilities.json`](../../webui/capabilities.json) | `python3 webui/build_views.py`（`--check` 校验；**勿手改生成物**） |
| `webui/design-tokens.css` | [`webui/design-tokens.json`](../../webui/design-tokens.json) | `python3 webui/build_tokens.py`（`--check` 校验） |
| `webui/style.css` | `webui/css/*.css` | `python3 webui/build_css.py`（`--check` 校验） |

`make webui-build` 先运行三个 `--check`，再 `cargo build --locked -p loimi-webui --target wasm32-unknown-unknown` 与 `trunk build --release`（见 [`mk/product/webui.mk`](../../mk/product/webui.mk)）。`docs/ui/view-design.md` 与 `docs/ui/capability-ledger.md` 是生成文档，改动源 JSON 后必须重新生成，不要直接编辑。

**样式层的归属**：样式实现方案（CSS 处理、令牌生成、主题切换、现代 CSS 特性）**不在 `visual-spec.md` 内**——该文是视觉规范，只保留"令牌以本文表格为唯一来源"与"主题必须在首屏前确定"两条可判定的硬要求（其 §11），其余归 [`styling-layer.md`](../research/styling-layer.md)。**v0.8.0 的实际样式链路**：`webui/design-tokens.json` → `webui/build_tokens.py` → `design-tokens.css`（`light-dark()` 双主题）；`webui/css/*.css`（`00-base`…`99-responsive` + 视图 CSS）→ `webui/build_css.py` → `style.css`；`webui/views.json` + `webui/capabilities.json` → `webui/build_views.py` → `webui/src/{view_meta,catalog}.rs` + `docs/ui/{view-design,capability-ledger}.md`。三个生成器均支持 `--check`，`make webui-build` 先跑三个 `--check`。

## 三条约定

### 1. UI 设计从原始设计文档出发，不引用 `.scratch` 快照

`.scratch/web-ui/` 下有上一轮 Web UI 工作的中间产物（`DESIGN-SPEC.md`、`content-spec.md`、`ux-checklist.md`、`discussion/`、`backup/screens/*.svg`）。它们是**对原始文档的部分抽取**，不是原始文档本身。

**规则**：

- 范畴、语义、状态词、约束的**唯一来源**是 `docs/` 与仓库根的设计文档；
- `.scratch/web-ui/` 只能用于两类用途：① 核对上一轮**实际交付了哪些屏幕**；② 参考视觉产物（配色、字号、密度、对比度）作为草稿；
- **不得**把 `.scratch` 里的结论当作设计依据，也不得把它写进新的设计文档作为出处。

理由很直接：上一轮的设计范围是被摘要的覆盖范围决定的。摘要没覆盖的能力域，在设计里就不存在——12 个屏幕 vs 62 个能力 ID 的差距就是这么来的。

### 2. 能力 ID 只有一个权威来源

62 个固定能力 ID 的定义、计数、证据状态一律以 [`docs/capability-matrix.md`](../capability-matrix.md) 为准，[`ROADMAP.md`](../../ROADMAP.md) 的映射表与之保持一一对应。本目录引用这些 ID 时不重新定义，也不发明新 ID。

若本目录与能力矩阵冲突，以能力矩阵为准。

### 3. 本文档不声称任何能力已实现（v0.8.0 更新）

v0.8.0 已把 39 个视图与 62 个能力的设计落为 `webui/views.json` / `webui/capabilities.json` 与生成文档；**实现覆盖按能力逐条登记**，不按页数、不按文档篇幅：当前 **已实现 6 / 部分实现 19 / 设计未实现 37**（见 [`capability-ledger.md`](./capability-ledger.md)）。该覆盖只描述「UI 按后端实际能力可交付的程度」，**不声称逐能力实时运行状态**；运行态证据必须来自实际端点，无证据的能力不编造。设计文档中「UI 应显示 X」不意味着 X 现在有真实数据；缺口视图只呈现设计态蓝图（标 `示意（非事实）`）。旧「62 个能力与 39 个视图均未实现」的说法已过时，不再沿用；v0.8.0 的验收证据见 [webui-redesign.md](./webui-redesign.md) §10.1。

## 与其它设计文档的阅读顺序

第一次接触这个项目，建议：

1. [`README.md`](../../README.md) — 产品定位与已确认约束
2. [`GLOSSARY-MAP.md`](../../GLOSSARY-MAP.md) — 12 个模型与术语入口
3. [`docs/requirements.md`](../requirements.md) — 已确认目标
4. [`docs/capability-matrix.md`](../capability-matrix.md) — 62 个能力 ID
5. [`docs/runtime-composition.md`](../runtime-composition.md) — 五视图、热重组、provider 交接
6. [`docs/models/management/design.md`](../models/management/design.md) — 管理装配（UI 的直接契约）
7. 本目录 — UI 范畴

若要实现 UI，另需读 [`ROADMAP.md`](../../ROADMAP.md) 的 R1.5（产品操作与持久化）与 R4（完整参考功能与管理产品）两段。

## 贡献约定

- 改本目录文档前，先确认改动是否**改变了范畴分母**（62 这个数字，或某条能力的落点判定）。改变分母的改动必须同步核对 `capability-matrix.md` 与 `ROADMAP.md §4`，并在 `spec-review.md` 追加一条记录。
- 新增的设计抽象（文档里没有、本文提出的概念）必须显式标注为"本文提出的设计抽象"，不得反向写成产品术语。
- 引用文档时给**文件路径 + 章节或行号**；只给文件名不够，因为设计文档在持续修订。
