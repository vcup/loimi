# WebUI 技术可行性评估

**研究日期**：2026-12-05
**研究对象**：Loimi WebUI 的**实现技术选型**，与 `docs/ui/design-framework.md` 的 113 条标准、`docs/ui/view-inventory.md` 的 39 个视图是否相容。
**上游文档**：[`design-framework.md`](../ui/design-framework.md)（1604 行）、[`view-inventory.md`](../ui/view-inventory.md)（2343 行）、[`requirements-mined.md`](../ui/requirements-mined.md)（1684 行）、[`information-architecture.md`](../ui/information-architecture.md)、[`rust-wasm-ui-landscape.md`](./rust-wasm-ui-landscape.md)。

**证据等级**（沿用 `rust-wasm-ui-landscape.md` 的标记法）：
`[P]` 一手已验证（crates.io/GitHub API、源码、官方文档、基准结果 JSON、**本文实际执行的编译与 grep**）· `[S]` 二手 · `[NV]` 未验证（既不是猜测，也不是否定）· `[估]` 本文给出的工程量估算，非实测。

**本文的边界**：只裁决"用什么技术实现"，不裁决任何一条标准是否合理。`design-framework.md` §6 纪律 1 要求"实现不得反推修改框架"，本文遵守；凡框架标准与技术栈冲突之处，登记为冲突，不降级标准。

**本文自己执行过的验证**（区别于引用）：

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| `pwt` 的实际依赖解析 | `cargo generate-lockfile` + git 依赖 | 锁定 185 包，`yew 0.21.0`、`yew-router 0.18.0` [P] |
| `pwt` 移植到 Yew 0.23 的破坏面 | fork 后改 `Cargo.toml`（`yew = "0.23"`/`yew-router = "0.20"`）再 `cargo check` | **81 个 error，2 个根因**：`ToHtml` 缺失（70 处，含 `pwt-macros` 生成的 impl）、`ApplyAttributeAs` 缺失（6 处）；无第三个根因 [P] |
| `pwt` 的 ARIA 覆盖面 | 全仓 `grep -o 'aria-[a-z]*'` 计数 | 26 类、共 95 处；`role="grid"` + `aria-rowcount`/`colcount`/`activedescendant`/`rowindex` 齐全 [P] |
| `pwt` 的代码量 | `wc -l` | `src/` 196 文件 **53,775 行**；`data_table/` 5,395 行（`data_table.rs` 2,012 行）[P] |
| `leptos-struct-table` 的 ARIA | 下载 crate 源码后 grep | `aria-` 0 处、`role=` 0 处；`src/` **6,796 行** [P] |
| 基准数字 | 解析 `results.ts` 取 15 次运行中位数 | 见 §三.4，与既有研究一致 [P] |

**本文的三处自我限制**（先说清楚，避免被当成比它更强的证据）：
1. **没有跑起来过任何 UI。** 本机 `rustup` 不存在、`/usr/lib/rustlib` 只有 `x86_64-unknown-linux-gnu`，因此所有 Rust 侧验证止步于 host `cargo check`/`cargo generate-lockfile`。§4.4 的 spike 不可跳过。
2. **§3.1 的组件计数与 §二 的工程量是 `[估]`**，不是实测行数；其中"自建多少行"只能由 spike 校准。
3. **"113 条里约 95 条与语言无关"是按标题关键词的粗略分类**，不是逐条判据；它支持的是"语言选择不是主要矛盾"这个方向性结论，不是精确比例。

---

## 结论摘要

**结论先行：推荐方案 D——Rust 拥有全部业务逻辑与协议源码，渲染层用 TS/React；渲染层必须被机械约束为"无业务规则"。A 与 B 在技术上都能做成可运行的 UI（`pwt` 已有 Proxmox 全线出货证明），但都不足以支撑框架的 113 条标准而不自建组件库。**

四条决定性事实：

1. **113 条标准里约 95 条与实现语言无关**〔按标准标题关键词的粗略分类，非严格判据〕。只有约 **18 条**落在"控件表面"（焦点、对比度、字号、单屏上限、位置标识、主行动唯一），其余约 95 条是**数据与语义契约**——状态词表、证据分轴、五视图、量纲不相加、时点快照、保留期、实时与历史分离。这些要么在 Rust 后端产生，要么在数据契约层产生；换前端语言不改变它们，换前端语言也**不能**替你把它们做对。**语言选型几乎与框架正交**——这是本文最重要的判断，它把"能不能满足框架"从语言问题还原为**组件成熟度问题**。

2. **组件缺口按栈实测，不是"差一点"，是"差一个品类"。** `leptos-struct-table` 6,796 行实现真虚拟化，**ARIA 为零**（`aria-` 0 处、`role=` 0 处）[P]；`chorale` 功能最全但 5★/单作者，`chorale-yew` 只是 0.0.0 占位包（24 次下载）[P]；Dioxus 官方组件目录 **45 项里没有 Table**（有 `virtual_list`、`pagination`、`sheet`，无表格）[P]。Rust 侧唯一带完整 ARIA grid 的表格是 Proxmox `pwt` 的 `DataTable`（2,012 行，`role="grid"` + `aria-rowcount`/`aria-colcount`/`aria-activedescendant`/`aria-multiselectable`）[P]。

3. **`pwt` 是"成熟但被钉住"，且钉住的位置比先前研究记录的更硬。** `Cargo.toml` 写死 `yew = "0.21"` / `yew-router = "0.18"`[P]；我把它改成 0.23 后**错误面收敛到 2 个已删除的 API**（`ToHtml` 在 Yew 0.22 被移除、`ApplyAttributeAs` 被移除），共 81 处——**按错误类型判断属机械移植而非重写 [P/估]**，但改完后 53,775 行的运行时行为要自己保证。此外 `pwt` 不在 crates.io（crates.io 上的 `pwt` 0.9.0 是 protobuf token 包）[P]，配套的 `proxmox-yew-comp`、`pwt-macros` 在 crates.io 均为 **404**（Debian 包形式发布）[P]，主题 SCSS 在**另一个 git 仓库**里以 submodule 引入、需 `rust-grass` 编译[P]。采用它等于接受 Proxmox 的发布节奏与构建链。

4. **"全 Rust 含 UI"在技术上可行，代价是"成为组件库维护者"。** 不可行的是"全 Rust **且不自建组件库** 且 UI 功能不删减"——因为框架自己的 P0 组件清单（数据表、详情抽屉、状态单元、表单族、operation 时间线）在 Rust 侧只有表格与表单是现成的，其余都要写。`pwt` 用 53,775 行证明了这件事**做得成**（Proxmox PDM 全线出货），也同时证明了它的**成本量级**。

**需要用户裁定的事项只有两件**：①`ADR-0002` 是否按 §4.3 的建议改写边界（不改写则只能选 B）；②若选 B，是否接受 §4.4 的 spike 前置与 fork 维护。**其余技术结论本文已给出，不需要再决策。**

**因此对 ROADMAP 冲突的处理**：`ROADMAP.md` §22 与 `ADR-0002` 正文的"全部 Loimi 程序源码均为 Rust，包含 eBPF 及 UI"是**用户明确要求**，不是可以静默缩减的目标（`ROADMAP.md` §166 明写"既定全功能、全Rust、上游优先等要求不能自行缩减"）。但它与"UI 功能不得因全 Rust 而删减"（R-120）**组合**之后，在当前生态下达成了本文所称的**冲突 F-T1**：要么把 UI 质量的赌注押在一个被钉在 **2023 年发布的 Yew 0.21** 上的厂商内部组件库（§3.7 的 F-T1/F-T6），要么改写约束。本文建议**改写约束的措辞而非删除约束**——见 §四.3。

---

## 一、框架对技术的约束（清单）

### 1.1 提取方法

约束只从**框架层文档**提取，不看 `.scratch` 的稿（`docs/ui/README.md` 三条约定第 1 条）。判据：该要求若不被技术方案直接支持，就必须自建或降低标准。

"难度"列的口径：**低** = 现成组件/库直接满足；**中** = 需要配置、组合或一层薄封装；**高** = 需要自建组件或自建数据通道，且没有可替换的现成实现。

### 1.2 清单

| # | 框架要求 | 来源 | 技术要求 | 难度 |
| --- | --- | --- | --- | --- |
| T1 | 39 个视图，每个只有列表态与详情态两种保真度 | S-4.1；V-01–V-39 | 路由表 + 页面骨架 ×39 + 稳定的列表/详情双态模板 | 中 |
| T2 | 每个对象/能力有稳定唯一地址，作用域进 query 不进路径，可深链可后退 | S-7.5、S-7.4、S-7.3；`information-architecture.md` §4 | 路由库 + 地址约定 + 双组织方式共享地址 | 中 |
| T3 | 千行级（V-09/V-17/V-30）、万行级（V-10/V-24/V-26）表格 | `view-inventory.md` 数据量级列 | 行虚拟滚动 | **高**（自建时） |
| T4 | 百万点级历史数据可交互（V-32，分档保留 秒/分/时/天） | S-9.2；V-32 | 降采样 + 分档 + 覆盖范围/gap 可见 | 中高 |
| T5 | 无界流 + 环形保留（参考 300 秒/1024 帧），必须可暂停、可回看、可定位到某一时刻 | S-12.5、S-8.5；V-33；WCAG 2.2.2（Level A） | 流式传输（SSE/WS）+ 客户端环形缓冲 + 暂停控制 + 水位与缺口呈现 | **高** |
| T6 | 实时与历史不得合并，二者语义不同（保留/水位/缺口 vs 采样率/分档） | S-8.5；V-32/V-33 | 两条独立数据通道 + 两套 UI 状态机 | 中 |
| T7 | 取数状态四分（正在取/取到空/取不到/被截断），不得用同一加载态覆盖 | S-9.3 | 统一取数状态机（四值枚举，非 boolean） | 中 |
| T8 | 状态词表唯一、跨视图逐字一致、禁止同义 | S-1.3、S-5.1；`data-contract.md` §R3 | 单一词表来源 + 类型层约束（枚举而非字符串） | 低（设计）/ 中（治理） |
| T9 | 正交轴组合必须可区分，不得压成枚举 | S-1.1 | 状态单元组件承载 N 轴 × M 值 | 中 |
| T10 | 五视图（desired/effective/applied/actual/operation）全可查，但列表态只能单一收敛 | S-4.8、S-4.9、S-1.11 | 收敛投影 + 详情四面 + 一致性保证（收敛不改事实） | 中 |
| T11 | 两套组织方式（A 运维 / B 模型）共享数据、词表、写路径；B 是 A 的超集 | S-10.1、§4.8；`information-architecture.md` §3.2 | 单 API seam + 双路由树 + 动作映射表 | 中高 |
| T12 | 独有对象必须在共享位置留下结论级投影 | S-4.6、§4.7 | 投影字段 + 一致渲染 | 中 |
| T13 | 计划先于执行，计划含步骤/前置条件/不可逆点/影响范围/补偿/有效期；逐项确认无总开关；授权绑定精确输入 | S-3.2、S-3.3、S-3.5、S-3.7 | Plan 评审面板（专用组件）+ 逐项勾选 + 授权对象 | **高**（无现成件） |
| T14 | 17 类格式化必须由单一层承担，locale 全局，排序按区域规则且数值不退化 | S-11.1、S-11.2、S-11.4；R-187 | 格式化层（数字/日期/时长/字节/IP/MAC/复数/collation） | 中 |
| T15 | 标识符原样、标签本地化、同处不得双语并列；中英双语 | S-11.3；`data-contract.md` §3 | i18n 框架（gettext 或 ICU） | 低 |
| T16 | 状态不得仅以颜色编码、对比度达固定下限、字号有下限、焦点始终可见 | S-12.1–S-12.4 | 设计令牌 + 组件级双通道编码 | 中 |
| T17 | ARIA grid 语义：虚拟化表格必须用 `aria-rowcount`/`aria-rowindex`/`aria-colcount` 声明真实规模 | S-12.6；`webui-design-standards.md` §2.2 | 表格组件的 ARIA 实现质量 | **高**（自建时） |
| T18 | 全键盘可达、焦点顺序可预测；网格键盘导航 | S-12.3 | roving tabindex + 网格键位 | **高**（自建时） |
| T19 | 行高 44（密 36 / 双行 52）、表头 32 吸顶、卡片零描边 | R-183；`visual-spec.md` | **变高行虚拟化** 或"列表行单行、双行内容进详情" | **高** |
| T20 | 错误必须含"发生了什么/影响什么/下一步做什么"；保存失败与运行失败分报 | S-13.4、S-3.10 | 错误数据模型（结构化三要素）而非文案模板 | 中 |
| T21 | 语义差异必须由所有者生成并展示，不得用摘要替代 | S-2.8 | 差异渲染组件（结构化 diff，非文本 diff） | 中高 |
| T22 | 详情抽屉六段式骨架、operation 时间线、矩阵表（4 能力）、编辑器（2 能力）、拓扑图（5 能力） | `information-architecture.md` §5；R-176 | 五种专用组件 | 中（拓扑/编辑器可借 JS 库） |
| T23 | 必须新增 6 个组件：`Breadcrumb`、`ModeIndicator`、`TabGroup`/`TabPanel`、`HostnameCell`、`Number`、`AnchorNav` | R-186；`design-gaps.md` §3 | 6 个小组件 | 低中 |
| T24 | 深色主题优先、密度切换、表面色差建立层级 | `visual-spec.md` §0–§3；R-178 | 设计令牌 + 主题加载器 | 低中 |

### 1.3 清单的读法

- **T3/T17/T18/T19 是四条"硬"约束**，它们共同指向同一件东西：一个**带完整 ARIA 的变高虚拟化数据表格**。这是 Loimi 唯一的核心 UI 部件（39/62 能力的主面是列表-详情，`scope-inventory.md` §5），也是四个方案分出胜负的地方。
- **T5 是第二条硬约束**，但它的难点不在框架而在数据通道与状态机，四方案差异不大。
- **其余 18 条（T1/T2/T6–T16/T20–T24）在四种方案下的可行性几乎相同**——它们要么是后端契约，要么是一层薄封装，要么是设计令牌。**方案选择不应由它们决定。**

---

## 二、四方案评估

### A. Rust 全栈（Leptos 或 Dioxus）

**框架现状（一手）**：Leptos 21,602★、0.9.0-rc2（2026-12-04）、52 周 744 提交 [P]；作者 2026-05-08 在 [issue #4707](https://github.com/leptos-rs/leptos/issues/4707) 声明 *"Leptos is not abandoned but will be lightly maintained going forward … I consider it feature-complete"* [P]。Dioxus 40,023★、0.8 仍只有 alpha、**971 个 open issue** [P]；团队 2026-09-10 加入 Cognition，官方博客原文 *"we will naturally have less time to devote entirely to Dioxus"*、只有 Blitz 负责人全职 [P]。

**能满足框架要求吗？分三类回答：**

| 类别 | 结论 |
| --- | --- |
| 约 95 条数据/语义标准 | **能**。语言无关，只要后端契约与类型建模做到位 |
| T3/T17/T18/T19（表格四条硬约束） | **不能，除非自建** |
| T13（Plan 面板）、T21（语义 diff）、T22（时间线/矩阵/拓扑）、T23（6 组件） | **不能，除非自建** |

**卡住的具体位置（可指名的）：**

1. **表格没有 ARIA。** `leptos-struct-table` 0.20.0（2026-11-19，221k 下载）功能面其实不差：虚拟化、分页、无限滚动、多列排序、行选择、列重排、可编辑单元格都在 README 里写明 [P]；但下载源码后 grep：`aria-` **0 处**、`role=` **0 处**，`src/` 共 6,796 行 [P]。而 `webui-design-standards.md` §2.2 已明确虚拟化表格**继承一组 ARIA 义务**（`aria-rowcount`/`aria-rowindex`/`aria-colcount`），并有 `aria-sort` 与多列排序的冲突需要处理 [P]。
2. **`chorale` 功能对症但不可托付。** `chorale-core` 0.2.3（2026-06-19）、**5★**、105 提交、累计 2,425 次下载 [P]；适配器里 `chorale-leptos` 近 90 天 **11 次**下载，`chorale-yew` 是 **0.0.0 占位包**（24 次下载，描述 *"Name reservation"*）[P]。
3. **Dioxus 连表格都没有。** 官方组件库是 shadcn 风格，`preview/src/components` 除 `mod.rs` 外共 **45 项**（`dioxus-components` 仓库 360★ [P]），列出 `virtual_list`、`pagination`、`tabs`、`sidebar`、`sheet`……**没有 table** [P]；`dioxus-table` 停在 2022-05 [P]。分发方式是 `dx components add` 复制源码，`dioxus-primitives` 在 crates.io 仍是 **0.0.0**（2025-04-13）[P]。
4. **组件库整体状态**：`thaw` 0.4.8（2025-08-03）之后无发版、仓库最后推送 2026-05-07、618★，其 `table` 模块 **176 行**、无虚拟化 [P]；`leptos-shadcn-ui` 仓库 **archived=true**（0.9.0，6,917 下载，74★）[P]；`RustForWeb/shadcn-ui` **archived=true**（218★）[P]；`leptonic` 停更于 2024-02 [P]。

**组件缺口工作量 [估]**：表格硬化（ARIA grid 语义 + roving focus + 列隐藏菜单 + 吸顶 + 行展开 + 筛选 UI）约 **1.5–2.5k 行**（对照：`leptos-struct-table` 用 6,796 行做到虚拟化+排序+分页而没有 ARIA，可作为成本下界）；T13/T21/T22/T23 十余个组件约 **4–8k 行**。合计 **6–11k 行自研 + 长期维护**，且维护对象是两个正在降级/停滞的框架。

**结论**：可行但**最贵**，且买不到任何差异化的东西——你花 6–11k 行得到的表格，功能上仍不如 JS 侧现成的 TanStack/AG Grid。

---

### B. Yew + `pwt`

**这是 Rust 侧唯一有生产验证的路径。** Proxmox Datacenter Manager 官方文档原文：*"The web interface is a Single Page Application (SPA) written in Rust using the Yew framework. It is compiled to WebAssembly (Wasm) … The UI components are built upon the proxmox-yew-widget-toolkit"*（[pdm.proxmox.com/docs/introduction.html](https://pdm.proxmox.com/docs/introduction.html)）[P]。形态与 Loimi 同构：运维控制台、表格密集、深浅主题、多语言、Rust 后端。

**能满足框架要求吗？**

`pwt` 0.8.28（HEAD 2026-12-01，MIT OR Apache-2.0）[P] 提供：

- **`DataTable` 2,012 行**：`role="grid"` + `aria-activedescendant` + `aria-rowcount` + `aria-colcount` + `aria-multiselectable`（我逐条在源码中定位到）[P]；`VIRTUAL_SCROLL_TRIGGER = 30`、真虚拟滚动、树形行、列宽拖拽（`resizable_header.rs`）、列隐藏（`header_state.rs` 的 `set_hidden`/`toggle_cell_hidden`）、多列排序（`create_combined_sorter_fn`）、列头分组（`DataTableHeaderGroup` + colspan）、键盘网格导航（源码 doc comment 逐键列出）[P]。
- 表单族（`Checkbox`/`Combobox`/`Field`/`Selector`/`Number`/`TristateBoolean` + `FormContext`，6,907 行）、`Dialog`（用原生 `<dialog>` 拿焦点管理）、`Menu`（2,503 行）、`TabPanel`、`SplitPane`、`Toolbar`、`List`（虚拟滚动）、`CatalogLoader`、`Canvas`[P]。
- **主题是一等公民**：`ThemeMode::{System, Dark, Light}` + `ThemeDensitySelector` + `ThemeNameSelector` + `ThemeLoader`（换主题时先加载新 CSS 再移除旧的以避免 FOUC）[P]。
- **内建 gettext**（`init_i18n`/`gettext`/`ngettext`/`pgettext`）[P]。
- 数字格式化走 `js_sys::Intl.NumberFormat`（`src/dom/number_format.rs`）[P]——T14 的落点已有雏形。

**卡住的具体位置：**

1. **`yew = "0.21"` 硬钉。** `Cargo.toml` 原文 `yew = { version = "0.21", features = ["csr"] }`、`yew-router = "0.18"`[P]；`cargo generate-lockfile` 实测锁定 `yew 0.21.0`[P]。Yew 稳定版已是 **0.23.0（2026-03-10）**，落后两个大版本 [P]。
   - **我实测了升级成本**：把依赖改成 yew 0.23 / yew-router 0.20 后 `cargo check` 得到 **81 个 error，只有 2 个根因**——`yew::ToHtml` 在 0.22.0 被删除（[CHANGELOG 原文](https://github.com/yewstack/yew/blob/master/CHANGELOG.md)：*"Remove ToHtml trait"*）[P]，波及 `pwt-macros` 生成的 `impl ToHtml` 与 `impl_to_html!` 宏（70 处）；`yew::virtual_dom::ApplyAttributeAs` 被删除（6 处）[P]。**这是机械移植，不是重写**——但改完之后 53,775 行行为需要你自己保证，因为上游不会接受。
2. **分发方式不受控。** `pwt` **未在 crates.io 发布**（crates.io 的 `pwt` 0.9.0 是 *"Create, verify and decode protobuf web tokens"*，另一包）[P]；`proxmox-yew-comp`、`pwt-macros` 在 crates.io 均 **404**（Debian 包发布，PDM 的 `ui/Cargo.toml` 用 `pwt = "0.8.26"` 从 Debian cargo registry 解析）[P]；主题 SCSS 在**独立仓库** `proxmox-yew-widget-toolkit-assets`，PDM 以 submodule + `rust-grass` 编译（`ui/Trunk.toml` 三个 hook）[P]。如果 Loimi 只想要 `pwt` 本体，git 依赖可用（我实测解析成功）；但一旦要用 Proxmox 生态里的其它 widget，就进入 Debian 世界。
3. **变高行不支持。** `DataTable` 用**单一** `row_height` 计算（`offset = start * row_height`、`(viewport_height / row_height).floor()`）[P]，且 `min_row_height` 只作为下限。R-183 要求行高 44（密 36 / **双行 52**）——同一表内混排 44 与 52 会破坏行偏移。
   - **缓解**：框架自己的 S-4.1（只有列表态/详情态两种保真度）恰好允许列表行单行、双行内容进详情。这不是降级标准，是按标准做设计。
4. **缺的组件**：`Breadcrumb`（全仓 grep 无）、详情抽屉（`NavigationDrawer` 是导航；`touch::SideDialog` 虽是滑入 Dialog，但 `lib.rs` 自己写明 touch 系列 *"badly accessible with keyboard"*——与 S-12.3 直接冲突）、operation 时间线、矩阵表、列重排（`data_table/` 全目录 grep `reorder|drag` 只命中一条注释）、冻结列、筛选 UI（只有 store 层 `set_filter`，没有筛选控件；`search_dropdown` 是异步搜索下拉）、`AnchorNav`、`ModeIndicator`、`HostnameCell`、语义 diff 视图、拓扑图。图表只有 `PieChart` + `WorldMap` + 点地图（`charts/mod.rs` 15 行 export）[P]——T22 的拓扑与趋势图仍需 JS（ECharts 经 `charming`，但那是**包装 JS**，见下）。

**组件缺口工作量 [估]**：**16 项、3–6k 行**（其中表格硬化只剩列重排/冻结列/筛选 UI/变高行四小块）。比方案 A 少一半以上，因为最贵的整表虚拟化 + ARIA grid 已经现成。

**另外两个被考察后排除的 Yew 选项（前者是 B 的一个变体）**：
- **`patternfly-yew` 0.10.0**（167★，2026-11-30，Apache-2.0，`yew = "0.23"`——**跟得上当前稳定版**）[P]：组件面比 `pwt` 更接近通用组件库，含 `breadcrumb`、`jump_links`、`expandable_section`、`table`（`role="grid"`/`role="row"`/`role="cell"`）[P]。但它的 `table` 模块约 2k 行里 grep 不到 `scroll`/`virtual`，**没有虚拟滚动**，`ExpandableSection` 也不等于 master-detail。对 Loimi 的千行/万行表格是硬伤。
- **`thaw` 0.4.8**：`table` 模块 **176 行**、无虚拟化、仓库最后推送 2026-05-07 [P]，已判定停滞。
- 即：**Yew 侧出现了一个"版本新但表格弱"（patternfly-yew）与"表格强但版本旧"（pwt）的对立**，这是方案 B 的核心两难，且没有第三个选项。

**结论**：**唯一能满足 ADR-0002 字面要求、且有同等形态生产验证的方案**。代价是把 UI 层的上游交给一家不为你做 roadmap 的厂商，并额外接受"版本落后两代 + 不在 crates.io + SCSS 独立仓库"三件事。

---

### C. TS/React

**能满足全部技术要求吗？能，且是唯一"装上就能用"的。**

- 表格：TanStack Table 9.3.1（MIT）+ TanStack Virtual 3.14.32（MIT）；官方明说 *"The TanStack Table packages do not come with any virtualization APIs or features built in. Virtualization is a rendering strategy, not a table feature."*（[文档](https://tanstack.com/table/latest/docs/framework/react/guide/virtualization)）[P]——所以必须配 Virtual，但两者组合是官方示例。
- AG Grid Community 36.3.0 **MIT 可商用**，DOM 虚拟化"只渲染屏幕上看到的"；MUI X 社区版原文 *"Row virtualization is limited to 100 rows"*（[文档](https://mui.com/x/react-data-grid/virtualization/)）[P]——**MUI X 社区版因此直接出局**（Loimi 需要千行级以上）。AG Grid Community vs Enterprise 的精确功能切分我**未能解析**（页面是动态渲染，静态抓取无表格），保留 `[NV]`。
- a11y：Radix 明确承诺 *"aria and role attributes, focus management, and keyboard navigation"*（[文档](https://www.radix-ui.com/primitives/docs/overview/accessibility)）[P]。
- 格式化：`Intl` + `Intl.Collator` 原生满足 T14 的 17 类；i18next/next-intl 满足 T15。
- 拓扑/图表：Cytoscape.js / React Flow / ECharts 成熟。

**违反的是 `ADR-0002` 的字面要求。** 该 ADR 原文：*"此要求覆盖网络、各协议、应用插件、管理及 UI 的自有程序源码"*[P]；`requirements-mined.md` R-120 进一步写明 *"以 TS/JS 直接实现 WebUI，违反全 Rust 源码约束，且无法声称与参考产物同源"*[P]。**注意 R-120 的措辞是"以 TS/JS 直接实现"——它禁止的是"直接实现"，这句措辞为方案 D 留了口子**（详见 §二.D 与 §四.3）。

**结论**：技术上无风险，合规上有硬违约。它**不能**靠"解释"变成合规，只能靠**修改 ADR**。

---

### D. 混合（Rust 逻辑 + JS 渲染）

**这是本文推荐的方案。它的可行性不是推测，有同量级的先例。**

**先例（一手）**：Graphite 编辑器 28,126★、仓库当天仍在推送、MIT OR Apache-2.0 [P]。其 `frontend/README.md` 原文：
> *"The Graphite frontend is a web app that provides the presentation for the editor. It displays the GUI based on state from the backend and provides users with interactive widgets that send updates to the backend, **which is the source of truth for state information**. The frontend is built out of reactive components using the **Svelte** framework. **The backend is written in Rust and compiled to WebAssembly (Wasm)** to be run in the browser alongside the JS code."*
> *"`wrapper/` … provides a **JS-centric API** for the web app to use as an entry point, **unburdened by Rust's complex data types that are incompatible with JS data types**."* [P]

即：**一个工业级产品，UI 用 JS 框架，业务状态在 Rust/WASM，"谁是真相"写进了文档。** 这与方案 D 的形状完全一致。

#### D.1 边界怎么划（可判定的划法，不是口号）

划界判据只有一条：**看这段代码是否改变系统结论。** 改变结论的进 Rust；只改变像素的留 TS。

| 层 | 归属 | 内容 | 判据 |
| --- | --- | --- | --- |
| 领域与协议 | **Rust（服务端）** | 12 个模型、plan/apply/inspect、operation 账本、证据等级、保留期、预算 | 产生权威事实 |
| 状态派生 | **Rust（服务端或 WASM）** | 状态词表映射、正交轴求解、五视图收敛、聚合六属性校验、量纲禁相加、时点快照 | **改变"界面能声称什么"** |
| 格式化与排序 | **Rust（WASM）** | 17 类格式化、collation、截断保护（主键/状态词不截断） | 改变"两个值是否可区分"（S-11.5） |
| 校验与授权绑定 | **Rust（WASM + 服务端双份）** | 计划摘要、输入失效判定、危险分级三属性推导 | 危险分级必须跨入口一致（S-3.1） |
| 会话与订阅 | Rust（服务端） | SSE/WS 通道、cursor、水位、gap | 产生权威时序 |
| **渲染** | **TS/React** | 表格、抽屉、表单、时间线、主题、路由、焦点 | 只改变像素 |

**这条线的检验方式**：把 `frontend/`（或 `web/`）目录的 PR 逐条问"这段代码是否可能让界面声称一个后端没有的事实？"答"可能"就是越界——这正是框架 §1.3 的总判据"界面不得比系统知道得多"在工程上的落地。

#### D.2 通信开销：有数字，且都在可忽略区间

| 项 | 数字 | 来源 |
| --- | --- | --- |
| 数值切片跨界**不复制**（`&[f64]`/`&[u8]` → `Float64Array`/`Uint8Array` 视图） | 零拷贝 | [wasm-bindgen docs](https://wasm-bindgen.github.io/wasm-bindgen/reference/types/number-slices.html) [P] |
| 字符串跨界 | 一次 `TextEncoder`/`TextDecoder` 拷贝 | 同上 [P] |
| 1 MB 数组拷贝 | 1–3 ms（严重瓶颈） | LNU 论文 [S] |
| `sum` 100k f64 | 71 µs | 同上 [S] |
| 原始调用开销 | wasm noop 2.08 ns、`str_len` 5 字符 61 ns | 同上 [S] |
| 把 DOM 对象当 `externref` 传进 WASM | **比纯 JS 慢 2.9–3.4×**（100 万次 append/remove：Firefox 94 JS 637ms vs wasm 2167ms） | [SO 实测](https://stackoverflow.com/questions/69943544) [S] |

**读法**：粗粒度调用（一次用户动作一次跨界）的成本可忽略；**细粒度回调（JS 每帧回调 WASM 操作 DOM）是明确的性能反模式**。所以 D 的边界必须落在"**动作级**"而不是"帧级"——这同时决定了 D 的实现形态：**WASM 不碰 DOM，只返回数据。**

#### D.3 为什么"数据处理放 WASM"在 Loimi 是过度设计（必须承认）

Proxmox 自己的实测（2026-07-08 邮件列表，[原文](https://lore.proxmox.com/pdm-devel/9650d59b-ba22-4636-8103-92894fe306c6@proxmox.com/)）[P]：2 万条 guest 资源下，json parse 21.1 ms、json serialize 15.8 ms、**sort+filter 5.6 ms**、vdom build 14.0 ms，而 **dom render（5000 行）567.9 ms**。

**比值接近 100:1。** 计算侧无论用谁都只要个位数毫秒，DOM 侧要半秒。**因此 D 里 WASM 的正当理由不是性能，而是三件事**：①Rust 成为唯一业务真相（合规与审计）；②前端无法绕过规则（状态词表、量纲、格式化在 Rust 里，TS 改不出来）；③渲染层可整体替换（见 §五）。

**同时要承认**：如果只要"界面正确"，C 完全够用；D 多出来的成本（wasm 构建链、跨界 API 设计、两套工具链）**买的是合规与可替换性，不是速度**。这一点必须写进决策记录，否则三年后会有人问"当初为什么上 WASM"而答不上来。

#### D.4 D 能不能满足"Rust 精神"

**能，但有条件。** 条件是：TS 目录里**零业务规则**，且这一点可被机械检查。可行的检查手段：
- TS 侧只允许出现 `interface`（由 `ts-rs`/`typeshare` 从 Rust 生成，`ts-rs` 12.0.1、2,686 万下载 [P]；`schemars` 1.2.3、2.89 亿下载 [P]），不允许出现枚举字面量、阈值、状态词；
- 状态词表、17 类格式、危险分级、许可判定全部通过 WASM 导出函数；
- **有一个现成但极新的先例可参考**：`nanostores` 1.1.1（2026-07-11，crates.io 描述 *"Thread-safe Rust stores modeled after the JavaScript nanostores API"*，累计 142 次下载）[P]；其宣称的形态是"Rust 持有状态 + wasm-bindgen 投影成 JS store + TS 读写都经 Rust 校验"[S]。它证明这条边界**说得通**，但**没有被验证过**（142 次下载、发布不到半年），只能作模式参考，不能作依赖。
- CI 对 `web/` 目录做"禁用词 + 禁止本地 `toFixed`/`toLocaleString`"扫描（对应 R-187 的"页面不得直接拼接数字字符串"）。

**它不能满足的是 ADR-0002 与 R-120 的字面约束**：`web/` 里的 `.tsx` 是"UI 的自有程序源码"，它不是 Rust。**必须改 ADR，不能靠解释蒙混。**（可援引的只是 R-120 违反后果里的"直接实现"措辞，见 §4.3 第 2 条——那是辩护材料，不是豁免。）

---

## 三、技术风险逐项

### 3.1 组件缺口：需要多少自研组件

以框架自己的 P0/P1 清单（`information-architecture.md` §5、R-176）加 R-186 的 6 项为分母，共 **26 项**：

| 组件 | 服务能力 | `pwt`(Yew) | Leptos 生态 | Dioxus 生态 | React 生态 |
| --- | --- | --- | --- | --- | --- |
| 虚拟化数据表（含 ARIA grid） | 39 | **✅** `DataTable` 2,012 行 | ⚠️ struct-table 无 ARIA | ❌ 无 Table | ✅ TanStack+Virtual |
| 列隐藏 / 列宽 / 多列排序 | 39 | ✅ | ⚠️ 无隐藏 | ❌ | ✅ |
| 列重排 | 39 | ❌ | ✅ struct-table | ❌ | ✅ |
| 冻结列 | 39 | ❌ | ⚠️ chorale(5★) | ❌ | ✅ |
| 变高行虚拟化 | T19 | ❌（单一行高） | ⚠️ 平均行高 | ❌ | ✅ |
| 筛选 UI（非 store 层） | 39 | ❌ | ❌ | ❌ | ✅ |
| 吸顶表头 | 39 | ⚠️ 头部与视口分离实现，需验证 | ❌ | ❌ | ✅ |
| 行展开 / 主从 | 39 | ⚠️ 树形，无 master-detail | ❌ | ❌ | ✅ |
| 详情抽屉（六段骨架） | 39 | ⚠️ Dialog 有，抽屉靠 touch（键盘不友好） | ⚠️ thaw drawer | ✅ sheet | ✅ |
| 状态单元（点+词+生效链 4 点） | 62 | ❌ 自建 | ❌ | ❌ | ❌ 自建（薄） |
| 表单控件族 | 62 | **✅** 6,907 行 | ⚠️ thaw | ✅ | ✅ |
| operation 时间线 | 62 | ❌ | ❌ | ❌ | ❌ 自建（薄） |
| Plan 评审面板 | 全部变更 | ❌ | ❌ | ❌ | ❌ 自建（重） |
| 语义差异视图 | S-2.8 | ❌ | ❌ | ❌ | ❌ 自建 |
| 矩阵表 | 4 | ❌ | ❌ | ❌ | ❌ 自建（薄） |
| 编辑器 + 诊断 | 2 | ❌ | ❌ | ⚠️ | ✅ Monaco/CodeMirror |
| 拓扑图 | 5 | ❌ | ❌ | ❌ | ✅ React Flow/Cytoscape |
| 趋势图（分档+gap） | V-32 | ⚠️ 仅 Pie/Map | ⚠️ chartistry 3 种 | ⚠️ 3 种 | ✅ ECharts |
| 实时视图（暂停/回看/水位/缺口） | V-33 | ❌ | ❌ | ❌ | ❌ 自建（重，逻辑不在组件） |
| Breadcrumb | T23 | ❌ | ⚠️ thaw 有 | ✅ | ✅ |
| ModeIndicator | T23 | ❌ | ❌ | ❌ | ❌ 自建（薄） |
| TabGroup/TabPanel | T23 | **✅** `TabPanel` | ⚠️ | ✅ | ✅ |
| HostnameCell（多 MAC 展开） | T23 | ❌ | ❌ | ❌ | ❌ 自建（薄） |
| Number（统一格式化渲染） | T23/R-187 | ⚠️ `js_sys::Intl` 起手 | ⚠️ | ⚠️ | ✅ |
| AnchorNav | T23 | ❌ | ❌ | ❌ | ⚠️ |
| 主题 + 密度 + 深色 | T24 | **✅** 一等公民 | ⚠️ | ⚠️ | ✅ |
| **现成 ✅ / 部分 ⚠️ / 自建 ❌ 计数（26 项）** | | **5 / 5 / 16** | **1 / 11 / 14** | **4 / 4 / 18** | **17 / 1 / 8** |

**读表**：`pwt` 只有 **5 项**算现成，但**其中最贵的三项（虚拟化表格、表单族、主题）都在里面**——这是它相对 Leptos/Dioxus 的决定性优势；React 有 **17 项**现成，并且包含**表格的深度**（冻结列、列重排、变高行、筛选 UI、吸顶、行展开），这是它相对 `pwt` 的决定性优势。**两边的差集互不重叠**——这就是"没有两全选项"的精确形状。

注：计数是本文按源码/grep 判定后的汇总，不是任何上游文档的声明。⚠️ 的判定含"存在组件但不满足框架某一条标准"（例：`pwt` 的 `DataTable` 是树形而非 master-detail；`charming` 是 JS 包装）。

**计数必须配一个警告：❌ 的数量不等于工作量。** Leptos 列是 14 个 ❌ + 11 个 ⚠️，❌ 看起来比 `pwt` 的 16 个少，但 Leptos 的 ⚠️ 里包含**整个数据表格**（`leptos-struct-table` 有虚拟化、无 ARIA），而 `pwt` 的 ⚠️ 只是"吸顶待验证""树形代替 master-detail"这类小项。**把表格从 ⚠️ 修到 ✅ 的工作量（ARIA grid 语义 + roving focus + 网格键位 + `aria-rowcount` 与虚拟化的正确配合）大于 `pwt` 剩余 16 个 ❌ 中任何三项之和**——这也是 `webui-design-standards.md` §2.2 判定的"选虚拟滚动会同时继承一组 ARIA 义务"。

### 3.2 数据表格专项（Loimi 最核心的 UI）

| 能力 | `pwt`/Yew | Leptos | React |
| --- | --- | --- | --- |
| 虚拟滚动 | ✅ 真实（`VIRTUAL_SCROLL_TRIGGER=30`，按 `row_height` 精确偏移）[P] | ✅（5× overscan，按已加载行测平均行高）[P] | ✅ TanStack Virtual |
| 冻结列 | ❌ 需自建（`position: sticky` + 列宽同步，`dt.scss` 只有 `position: relative/absolute`）[P] | 仅 chorale | ✅ AG Grid / TanStack |
| 行编辑 | ⚠️ 靠 `row_render_callback` 塞输入控件 + `FormContext` | ✅ struct-table 有 editable 示例 | ✅ |
| 列重排 | ❌ | ✅ | ✅ |
| 变高行 | ❌（单一行高）[P] | ⚠️ | ✅ |
| ARIA grid | **✅ 完整**[P] | ❌ 零 | ⚠️ headless，自理（AG Grid 有专门文档） |
| 键盘网格 | ✅ 逐键文档化 [P] | ❌ | ⚠️ AG Grid 有 |
| 性能（5000 行渲染） | 567.9 ms（Proxmox 实测）[P] | `[NV]` 无第三方 10k+ 基准 | `[NV]` |

**结论**：**表格不是一个"能显示行"的组件，而是"虚拟化 + ARIA + 键盘 + 列管理 + 变高行"五件事的组合。** `pwt` 交付了虚拟化 + ARIA + 键盘三件与列管理的一半（缺冻结、重排），React 交付了虚拟化 + 键盘 + 列管理 + 变高行四件但 ARIA 需自理（AG Grid 有专门文档、TanStack 是 headless），Leptos 只交付虚拟化（ARIA 为零），Dioxus 一件都没有。

### 3.3 实时更新

| 栈 | 传输 | 状态 |
| --- | --- | --- |
| Rust/WASM | `gloo-net` 0.8.0（2,895 万下载 [P]），feature 列表含 **`eventsource`（SSE）与 `websocket`，且默认启用**（[docs.rs feature 页](https://docs.rs/crate/gloo-net/latest/features)）[P] | ✅ 两种都有 |
| TS/React | 原生 `EventSource` / `WebSocket` | ✅ |
| **共同难点** | 不在传输，在**四个语义**：cursor 绑定 producer 存在期、`cursor_expired`、gap、慢订阅者被断开（V-33 错误状态）；外加 S-12.5 的暂停/回看、S-8.5 的实时与历史分离 | 四方案同责 |

**结论**：**实时不是选型差异点。** 任何栈都能连上，差别只在"暂停/回看"这个 UI 逻辑——它落在 T5，与语言无关。**不要把"支持 WebSocket"当作技术优势来论证。**

### 3.4 构建产物体积与首屏

| 栈 | 1k 行 CRUD 应用 brotli 后 | 首屏（ms） | 内存（MB） |
| --- | --- | --- | --- |
| vanillajs | 2.5 KB | 49.5 | 1.9 |
| svelte 5.42.1 | 9.7 KB | 61.8 | 2.9 |
| **wasm-bindgen 裸** | 14.5 KB | 73.8 | 1.8 |
| vue 3.5.39 | 23.3 KB | 94.8 | 3.9 |
| sycamore | 47.2 KB | 219.3 | 2.1 |
| **leptos 0.7.0** | 48.8 KB | 232.6 | 2.6 |
| **react 19.2** | 51.4 KB | 228.9 | 4.4 |
| **yew 0.23.0** | 56.8 KB | 259.8 | 2.3 |
| **dioxus 0.7.2** | **114.9 KB** | **535.5** | 2.1 |

数据全部由我解析 [`results.ts`](https://raw.githubusercontent.com/krausest/js-framework-benchmark/master/webdriver-ts-results/src/results.ts) 的 15 次运行取中位数得到 [P]，benchmark 官方标注最新发布标签为 Chrome 158。

**但**：上表是 1k 行演示应用，**不是** Loimi 的真实体积。真实参照是 PDM：其补丁讨论给出"三个补丁让体积 **+2.3 MiB（+16%）未压缩、+420 KiB（+10%）压缩**"（[原文](https://lore.proxmox.com/pdm-devel/20260706114822.2751086-3-d.csapak@proxmox.com/t.atom)）[P]，**反推基线约 14.4 MiB 未压缩 / 4.2 MiB 压缩**〔推导，非直接引用〕。Dioxus 的 114.9 KB 与 535.5 ms 首屏是这张表里唯一明确落后的一档（React 的 2.2 倍体积 / 2.3 倍首屏），对"运维台上点一下就要出结果"的体感是负贡献。

**结论**：**构建体积不足以否决任何方案**（真实体积由业务代码决定，不由框架决定），但**首屏排序是真实的**：React ≈ Leptos < Yew ≈ Sycamore ≪ Dioxus。

### 3.5 团队能力要求

| 方案 | 必需能力 | 稀缺度 |
| --- | --- | --- |
| A（Leptos/Dioxus） | Rust + WASM + 手写 a11y（ARIA grid、roving focus）+ 自研组件库设计 | **最高**。Rust 前端人才池小，且"会 Rust"与"会做无障碍数据网格"是两个不常重叠的技能 |
| B（Yew+pwt） | Rust + WASM + 读 Proxmox 源码/维护 fork + SCSS 主题构建（`rust-grass`） | **高**。但组件层不用设计，只要会"用别人的库" |
| C（TS/React） | TS + React + 表格库 + a11y 常识 | **最低**，行业主流 |
| D（Rust+TS） | 上述两者各一半 + 跨界 API 设计 + 双构建链 | 中高。**但可拆分为两个角色**（Rust 侧一人、渲染侧一人），这是 D 相对 A/B 的实际组织优势 |

### 3.6 长期维护风险（一手数据）

| 依赖 | 维护结构 | 本文判定 |
| --- | --- | --- |
| Leptos | 单人主导，2026-05 宣布轻维护 [P] | **高**——它同时是方案 A 唯一可用表格的宿主 |
| Dioxus | 3 人 → Cognition，1 人全职（Blitz 方向）[P]，971 open issues [P] | **中高** |
| Yew | 社区，无公司；发版空窗 2023-09→2025-12 约 26 个月 [P]；近 4 周提交以 `chore(deps)`/CI 为主 [P] | **中**（稳定但停滞） |
| `pwt` | **Proxmox 公司**，随 PDM 出货，HEAD 2026-12-01 [P] | **低**（bus factor 最好），但**不为外部需求做 roadmap** |
| `leptos-struct-table` | 260★、6 open issue、最后推送 2026-11-19 [P] | 中（活跃但单人） |
| `thaw` | 618★，最后推送 2026-05-07，最新发版 2025-08 [P] | **停滞** |
| TanStack Table / Virtual | 28,711★ / 7,230★，周下载 3,776 万 / 4,664 万 [P] | **低** |
| Radix | 公司维护，公开 a11y 承诺 [P] | **低** |

### 3.7 一张必须承认的冲突表：框架 × 技术

| 编号 | 冲突 | 涉及 | 状态 |
| --- | --- | --- | --- |
| **F-T1** | "全 Rust 含 UI"（ADR-0002）与"UI 功能不得删减"（R-120）**组合**后，在"不自建组件库"的前提下不可同时满足 | ROADMAP §22、§113；ADR-0002；R-120 | **本文判定：真冲突，必须由人裁定** |
| F-T2 | R-183 的"双行 52"与 `pwt` 的单一 `row_height` | S-9.2、R-183 | 可缓解：按 S-4.1 把双行内容移入详情 |
| F-T3 | 多列排序与 `aria-sort` 的规范限制（*"ARIA does not provide a way to indicate levels of sort"*） | `webui-design-standards.md` §2.3 [P] | 登记为待定，与语言无关 |
| F-T4 | `pwt` 的 touch 系列（可当抽屉用）**文档自述键盘不友好** | S-12.3 | 用 `Dialog`，不自建抽屉即缓解 |
| F-T5 | MUI X 社区版虚拟化限 100 行 | T3 | 直接排除该库，非冲突 |
| **F-T6** | **方案 B 的两难**：`pwt`（表格强、版本旧、非 crates.io）vs `patternfly-yew`（版本新、无虚拟滚动）——**Yew 侧不存在"既跟版本又有虚拟表格"的组件库** | 方案 B 本身 | 本文判定：选 `pwt` 并接受供应链债，或放弃 B |

---

## 四、建议与理由

### 4.1 推荐：方案 D（Rust 拥有业务真相，TS/React 只做渲染）

**具体栈：**
- 后端：Rust（既有架构不变）、`axum` 类 HTTP 服务、SSE + WebSocket 双通道。
- 逻辑层：**Rust 编译为 WASM**，承载状态词表求解、正交轴组合、五视图收敛、17 类格式化、collation、危险分级三属性推导、计划摘要/授权绑定校验。**不碰 DOM**（§三.2 的边界规则）。
- 渲染层：React 19 + Vite + TanStack Table + TanStack Virtual + Radix/shadcn + Tailwind + `i18next` + ECharts（趋势）+ React Flow 或 Cytoscape.js（拓扑）。
- 类型贯通：`ts-rs`（或 `schemars` + `json-schema-to-typescript`）从 Rust 生成 TS 声明，`web/` 不许手写领域类型。

### 4.2 为什么不选 A/B——按权重排序的四条理由

1. **缺口无可回避，且四个方案的缺口落在不同的"最贵位置"。** D 的缺口是 8 个，且绝大多数中低复杂度（状态单元、Timeline、Plan 面板这类业务专属件，可增量补）；C 的缺口是 8 个，其中只有 Plan 面板与语义 diff 算厚件；**A 的缺口恰好落在 Loimi 唯一的核心 UI 上**——数据表格必须从"有虚拟化、零 ARIA"补到"ARIA grid + roving focus + 网格键位"，而这是公认的高成本项；**B 的缺口落在"版本与供应链"上**——表格本体已达标，但被钉在 Yew 0.21 + 非 crates.io 的 git 依赖 + 独立 SCSS 仓库。换句话说：**A 的债在代码里，B 的债在依赖里，D 的债在语言合规上**——三笔债里只有 D 的那笔可以靠修改 ADR 措辞清掉，另两笔要靠工程时间偿还。
2. **性能论证对四个方案都成立，因此不构成选择依据。** Proxmox 实测 sort 2 万条 5.6 ms、渲染 5 千行 567.9 ms [P]——瓶颈在 DOM。选 Rust 前端买不到速度，只买到"用 Rust 写"这件事本身。
3. **维护风险的方向不一致。** A/B 把 UI 层押在两个降级/停滞的框架上（Leptos 轻维护、Dioxus 团队外移、Yew 26 个月空窗、`pwt` 钉 Yew 0.21）；D 押在 TanStack/Radix 上，而它把"Rust 主导"押在**自己的后端**上——那是可控的。
4. **D 保留了低成本撤退。** 见 §五：D 的渲染层是**唯一可被整体替换**的层，因为地址契约（S-7.5）、数据契约（`data-contract.md`）、API seam（S-10.1）都在 Rust 侧稳定存在。

### 4.3 怎么向"要求全 Rust"的一方解释（这是本文的核心交付）

**不要说"Rust 前端不行"——那是错的，`pwt` 已经跑在 Proxmox 生产环境里。要说的是这三句话：**

1. **"全 Rust"的真实成本不是语言，是组件库。** 满足框架的 113 条标准需要一个带 ARIA grid 的变高虚拟化表格；Rust 侧唯一成熟的那个（`pwt`）钉在 Yew 0.21、不在 crates.io、主题在另一个仓库、且缺 16 个部件。选择"全 Rust"= 接受"我们要维护一个组件库"这个**新工程职责**，它不是 UI 选型，是**新增一条产品线**。
2. **`ADR-0002` 与 R-120 的措辞留有一个可援引的边界，但它不足以免除改 ADR。** 必须诚实地说：R-120 的**约束**字段写的是 *"UI 的自有程序源码同样必须使用 Rust"*，按字面，方案 D 的 `.tsx` 违约 [P]；可援引的是同一 R-120 的**违反后果**字段——*"以 TS/JS **直接实现** WebUI，违反全 Rust 源码约束"*[P]——它把违规行为限定为"直接实现"。方案 D 里 TS 不做实现：状态词、阈值、格式、危险分级、授权判定全部由 Rust 导出，TS 只按契约渲染。这是**可辩护的边界**，但不是**已成立的合规**——字面约束仍需用户裁定。**因此建议改的是 ADR 的边界定义，不是删掉要求**：

   > **建议的 ADR 修正措辞**（需用户裁定，本文不自行生效）：
   > "全部 Loimi 程序源码均为 Rust，包含 eBPF、数据面、协议、管理逻辑、UI 业务逻辑与数据契约。浏览器渲染层为实现细节，其源码语言不受限，但**不得含任何领域规则**：状态词表、格式化、量纲、危险分级、授权判定、聚合与收敛均由 Rust 产生；渲染层只消费 Rust 导出的类型与函数。该边界由 CI 检查（禁止领域字面量、禁止本地 `toFixed`/`toLocaleString`）与代码评审共同保证。"

3. **这个修正比"全 Rust 前端"更容易通过审计，不是更容易通过。** 因为可判定的对象从"文件扩展名"变成了"这段代码能不能让界面声称后端没有的事实"——后者正是框架 §1.3 的总判据，也是 `ROADMAP.md` 自身的验收语言。

### 4.4 如果用户裁定"全 Rust 不可谈判"——那就选 B，并按这个清单执行

不接受 D 时，**只有 B 是负责任的选择**：它是 Rust 侧唯一有**同形态生产验证**的整栈（Proxmox PDM 全线出货），而 A 把 UI 押在"轻维护的 Leptos + 零 ARIA 的表格"或"团队外移的 Dioxus + 无表格"上，风险更高且没有先例可抄。执行要点：

1. **spike 前置（3–5 天）**：用 `pwt` 的 examples 跑一次 5,000 行 + 实时增量的 DataTable，验证：`aria-rowcount` 在过滤后是否更新、列隐藏与 `aria-colindex` 是否一致、键盘导航与 `aria-activedescendant` 是否同步。**这三项任一不过，B 的 ARIA 优势就不成立，应立即退回 D。**
2. **vendor 而非依赖**：`pwt` + `pwt-assets` 双仓库 fork 进 Loimi 的 workspace，pin commit（当前 `e4af828`）；同时把 `yew` 升到 0.23（实测 81 个 error / 2 个根因，机械修复）[P]，并在 fork 内建立自己的回归测试。
3. **自建 16 项 ❌**（严格对应 §3.1 表 `pwt` 列，按"薄→厚"排序）：`Breadcrumb` → `ModeIndicator` → `HostnameCell` → `AnchorNav`（R-186 薄件）→ `状态单元` → `矩阵表` → `筛选 UI` → `operation 时间线` → `列重排` → `冻结列` → `语义 diff` → `Plan 评审面板` → `编辑器`（Monaco/CodeMirror 包装）→ `拓扑图`（ECharts/`charming` 包装）→ `实时视图的暂停/回看`（逻辑，不是组件）→ **`变高行`**（最后；应按 S-4.1 用"双行进详情"规避，而不是实现变高虚拟化）。
   另有 5 项 ⚠️ 是"可用但需改造"而非自建：`详情抽屉`（用 `Dialog`，不用 touch 系列的 `SideDialog`）、`吸顶表头`（需验证头部与视口分离在长列表下的对齐）、`行展开/主从`（现为树形，够用则不改）、`Number`（`js_sys::Intl` 起步，需补 17 类并加 CI 禁令）、`趋势图`（只有 Pie/Map，趋势要走 ECharts 包装）。
4. **可借用 `patternfly-yew` 的少数薄件，但不要混用两套组件库。** `patternfly-yew` 跟得上 Yew 0.23 且有 `Breadcrumb`/`JumpLinks`/`ExpandableSection`[P]，**作为源码参考**（它 Apache-2.0、`pwt` 是 MIT/Apache-2.0，许可相容）比自己从头写出错概率低；但两套库的全局 CSS 命名空间与主题变量互相冲突，**不要在同一棵树里同时实例化**。建议：`pwt` 负责 DataTable/表单/主题/框架，`patternfly-yew` 只作为 4 个薄件的实现参考。
5. **接受两条硬限制**：表格行高单行（双行内容进详情，S-4.1 兼容）；图表与拓扑走 JS 包装——**这已经意味着"全 Rust"是不彻底的**（`charming` 是 ECharts 的 Rust 封装，运行时仍是 JS）。

---

## 五、迁移路径

### 5.1 两条路径的成本对比

| | 先 D（Rust 逻辑 + TS 渲染） | 先 B（Yew + `pwt`，全 Rust） |
| --- | --- | --- |
| 首次可交付 | 快（26 项里 **17 ✅ / 1 ⚠️**） | 慢（**16 ❌ + 5 ⚠️ 改造** + fork `pwt` + 建 SCSS 构建链）[估] 3–6k 行 |
| 若结论不变 | 无迁移 | 无迁移 |
| 若日后要"全 Rust" | **只换渲染层**：39 个视图的页面骨架重写，数据契约/地址/API 不动；按 26 项组件清单估算 **≈1 个渲染层的重写**，可控 | — |
| 若日后要放弃 Rust 前端 | — | **最高一档**：UI、组件、状态、路由、i18n、主题全重写；且 fork 的 `pwt` 变成无人接手的资产 |
| 期权价值 | **高**（保留选择权） | **低**（烧掉选择权） |

**关键不对称**：D 的错误是"多写了一个 TS 层"（可删）；B 的错误是"自建了一个组件库并绑死在一个框架版本上"（不可逆）。**在同一份数据契约下，渲染层是唯一可以整体替换的层——这正是 `information-architecture.md` §3.3 已经把"稳定 URL + 双向深链 + 共享数据合同"写死的原因。它本来就是为可替换设计的。**

### 5.2 D 的迁移触发器（写进 ADR，避免无限期拖延）

**触发从 D 迁往 B/A 的条件**（任一满足，重新评估）：
1. 出现一个 **crates.io 发布、带完整 ARIA grid、支持变高行**、且 bus factor 不是单人的 Rust 表格；
2. `pwt` 发布到 crates.io 并跟上 Yew 当前稳定版；
3. Leptos/Dioxus 任一恢复活跃维护（≥2 名全职、季度发版）。

**触发从 B 退回 D 的条件**：§4.4 的三项 spike 任一失败；或自研组件量在第 6 周超过 2,500 行仍未覆盖表格硬化。

### 5.3 不建议的路径

- **先 C 后 A/B**：这是最贵的组合（两次渲染层重写），因为 C 与 A/B 之间没有共享层——除非 C 已经按 D 的形状做（Rust 逻辑在 WASM），那它其实就是 D。
- **A 与 B 之间来回换**：Leptos 与 Yew 的组件生态不互通，等于两次自研。

---

## 参考文献

**项目内文档（一手）**
1. 设计框架（113 条标准、125 项判定、§6 实现边界、§7 冲突） — `docs/ui/design-framework.md`
2. 视图清单（39 视图、数据量级、A/B 重叠） — `docs/ui/view-inventory.md`
3. 需求全集（R-120 全 Rust UI、R-183 行高、R-186 组件缺口、R-187 格式化 17 类） — `docs/ui/requirements-mined.md`
4. 信息架构（路由约定 §4、组件库优先级 §5） — `docs/ui/information-architecture.md`
5. 组件缺口与负面教训 — `docs/ui/design-gaps.md`
6. 数据契约（前缀、最小字段集、状态词表 12 词） — `docs/ui/data-contract.md`
7. 视觉规范（表面色阶、对比度、字号下限） — `docs/ui/visual-spec.md`
8. 全 Rust 决定（覆盖 UI 自有源码） — `docs/adr/0002-rust-source-and-reference-reuse.md`
9. ROADMAP「全部 Loimi 程序源码均为 Rust，包含 eBPF 及 UI」 — `ROADMAP.md` §22、§113、§166
10. 既有生态研究（本文的前置研究） — `docs/research/rust-wasm-ui-landscape.md`
11. 业界设计标准研究（ARIA grid 义务 §2.2、WCAG 2.2.2 §5.1、多列排序与 aria-sort §2.3） — `docs/research/webui-design-standards.md`

**框架与生态（一手，本文实际抓取）**
12. Leptos 维护状态声明 — https://github.com/leptos-rs/leptos/issues/4707
13. Leptos 仓库 — https://api.github.com/repos/leptos-rs/leptos
14. Leptos crates.io — https://crates.io/api/v1/crates/leptos
15. Dioxus 加入 Cognition（"less time to devote entirely to Dioxus"） — https://dioxuslabs.com/blog/joining-cognition/
16. Dioxus crates.io — https://crates.io/api/v1/crates/dioxus
17. Dioxus 组件清单（45 项，含 `virtual_list`、无 table） — https://api.github.com/repos/DioxusLabs/dioxus-components/contents/preview/src/components
18. `dioxus-primitives` 0.0.0 空壳 — https://crates.io/api/v1/crates/dioxus-primitives
19. Yew CHANGELOG（0.22 删除 `ToHtml`、0.23 发布） — https://github.com/yewstack/yew/blob/master/CHANGELOG.md
20. Yew releases（0.21.0 2023-09-29 → 0.22.0 2025-12-08 → 0.23.0 2026-03-10） — https://api.github.com/repos/yewstack/yew/releases
21. `leptos-shadcn-ui` 已归档 — https://api.github.com/repos/cloud-shuttle/leptos-shadcn-ui
22. `RustForWeb/shadcn-ui` 已归档 — https://api.github.com/repos/RustForWeb/shadcn-ui
23. `thaw` 仓库状态 — https://api.github.com/repos/thaw-ui/thaw
24. `leptos-struct-table`（0.20.0，260★） — https://crates.io/api/v1/crates/leptos-struct-table
25. `leptos-struct-table` README（虚拟化/分页/多列排序/可编辑/列重排） — https://raw.githubusercontent.com/Synphonyte/leptos-struct-table/master/README.md
26. `chorale-core` 0.2.3 — https://crates.io/api/v1/crates/chorale-core
27. `chorale-yew` 0.0.0 占位包 — https://crates.io/api/v1/crates/chorale-yew
28. `chorale-leptos` 下载量 — https://crates.io/api/v1/crates/chorale-leptos
29. `patternfly-yew`（167★，`yew = "0.23"`，table 无虚拟化） — https://raw.githubusercontent.com/patternfly-yew/patternfly-yew/main/Cargo.toml
30. `nanostores`（Rust 状态→JS 投影的现成先例，142 次下载） — https://crates.io/api/v1/crates/nanostores

**`pwt` / Proxmox（一手，源码级）**
31. `pwt` Cargo.toml（`yew = "0.21"`、`yew-router = "0.18"`、MIT OR Apache-2.0） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=Cargo.toml;hb=HEAD
32. `pwt` `lib.rs`（组件总览、主题、gettext、touch 系列键盘不友好） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=src/lib.rs;hb=HEAD
33. `pwt` `data_table.rs`（2,012 行、`role="grid"`、`aria-rowcount`、`VIRTUAL_SCROLL_TRIGGER`、单一 `row_height`） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=src/widget/data_table/data_table.rs;hb=HEAD
34. `pwt` `header_state.rs`（列隐藏、多列 sorter、列宽） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=tree;f=src/widget/data_table;hb=HEAD
35. `pwt` `charts/mod.rs`（仅 Pie/Map/WorldMap） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=src/widget/charts/mod.rs;hb=HEAD
36. `pwt` assets（SCSS 主题，独立仓库，MIT/Apache LICENSE 文件） — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit-assets.git
37. `pwt` 提交历史（HEAD `e4af828`，2026-12-01） — https://git.proxmox.com/git/ui/proxmox-yew-widget-toolkit.git
38. Proxmox Datacenter Manager 技术栈（Yew + WASM + pwt） — https://pdm.proxmox.com/docs/introduction.html
39. PDM `ui/Cargo.toml`（`pwt = "0.8.26"`、`yew = "0.21"`、`proxmox-yew-comp`） — https://git.proxmox.com/git/proxmox-datacenter-manager.git（`ui/Cargo.toml`）
40. PDM `ui/Trunk.toml`（`rust-grass` 编译三套 SCSS、pwt-assets 子模块） — 同上（`ui/Trunk.toml`）
41. **PDM UI 运行时基准（sort+filter 5.6ms vs dom render 567.9ms）** — https://lore.proxmox.com/pdm-devel/9650d59b-ba22-4636-8103-92894fe306c6@proxmox.com/
42. **PDM UI 体积讨论（+2.3MiB/+16%、+420KiB/+10%）** — https://lore.proxmox.com/pdm-devel/20260706114822.2751086-3-d.csapak@proxmox.com/t.atom

**基准（一手）**
43. js-framework-benchmark 结果源码（本文所有 ms/KB/MB 数字来源，218 实现） — https://raw.githubusercontent.com/krausest/js-framework-benchmark/master/webdriver-ts-results/src/results.ts
44. 基准结果页 — https://krausest.github.io/js-framework-benchmark/current.html

**混合架构先例与跨界成本（一手/二手）**
45. **Graphite `frontend/README.md`（Svelte UI + Rust/WASM 为状态真相）** — https://raw.githubusercontent.com/GraphiteEditor/Graphite/master/frontend/README.md
46. Graphite 仓库（28,126★，2026-12-05 仍推送） — https://api.github.com/repos/GraphiteEditor/Graphite
47. Graphite `frontend/package.json`（Svelte 5 + TS6 + Vite 8） — https://raw.githubusercontent.com/GraphiteEditor/Graphite/master/frontend/package.json
48. wasm-bindgen 数值切片零拷贝 — https://wasm-bindgen.github.io/wasm-bindgen/reference/types/number-slices.html
49. wasm-bindgen `str` 跨界复制 — https://wasm-bindgen.github.io/wasm-bindgen/reference/types/str.html
50. wasm-bindgen 边界微基准 — https://wasm-bindgen.github.io/wasm-bindgen/benchmarks/
51. externref 传 DOM 反而更慢（100 万次 append/remove 实测） — https://stackoverflow.com/questions/69943544
52. MDN：WASM 不能直接访问 DOM — https://developer.mozilla.org/en-US/docs/WebAssembly/Guides/Concepts
53. MDN：`WebAssembly.Memory` 只能增长、不能收缩 — https://developer.mozilla.org/en-US/docs/WebAssembly/Reference/JavaScript_interface/Memory
54. `gloo-net` feature flags（`eventsource`/`websocket` 默认启用） — https://docs.rs/crate/gloo-net/latest/features
55. LNU 论文（1MB 数组拷贝 1–3ms、SharedArrayBuffer ~15ns） — https://publications.lnu.edu.ua/collections/index.php/electronics/article/view/5101

**JS 侧基准（一手）**
56. TanStack Table：不自带虚拟化 — https://tanstack.com/table/latest/docs/framework/react/guide/virtualization
57. MUI X：社区版行虚拟化限 100 行 — https://mui.com/x/react-data-grid/virtualization/
58. MUI X 许可（Pro/Premium 划分） — https://mui.com/x/introduction/licensing/
59. AG Grid Community vs Enterprise — https://www.ag-grid.com/react-data-grid/community-vs-enterprise/
60. AG Grid DOM 虚拟化 — https://www.ag-grid.com/javascript-data-grid/dom-virtualisation/
61. Radix 无障碍承诺 — https://www.radix-ui.com/primitives/docs/overview/accessibility
62. `charming`（ECharts 的 Rust 封装，`WasmRenderer`，运行时仍是 JS） — https://docs.rs/charming/latest/charming/
63. `ts-rs` — https://crates.io/api/v1/crates/ts-rs
64. `schemars` — https://crates.io/api/v1/crates/schemars

**规范（一手）**
65. WCAG 2.2.2 Pause, Stop, Hide（Level A） — https://www.w3.org/WAI/WCAG22/#pause-stop-hide
66. WAI-ARIA APG：grid 与 table 属性（`aria-rowcount`/`aria-rowindex`/`aria-colcount`） — https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/

---

### 附：未能验证的事项

- **AG Grid Community 与 Enterprise 在列重排/行分组/树形数据上的精确切分** — `[NV]`：`community-vs-enterprise` 页为动态渲染，静态抓取无表格内容。
- **`leptos-struct-table` 在 10k+ 行的独立性能基准** — `[NV]`，无第三方测量。
- **`pwt` 在 5,000 行 + 实时增量下的实测表现** — `[NV]`：需要 wasm 目标与 examples 仓库（本次环境中 `rustup` 不存在，`/usr/lib/rustlib` 只有 `x86_64-unknown-linux-gnu`），因此本文只做了 host 端 `cargo check` 级别的验证，**没有跑起来过任何 UI**。§4.4 的 spike 因此是不可跳过的前置条件。
- **`leptos-shadcn-ui` 声称的 46 个组件的真实性与 ARIA 质量** — `[NV]`（仓库已归档，架构判断已足够）。
- **Rust-WASM 是否存在"生效链"节点-连线图可视化 crate** — 未找到，但这是搜索覆盖的局限，不等于证明不存在。
- **§3.4 中 PDM 基线体积（14.4 MiB / 4.2 MiB）为反推值**，非论文级测量。
- **本文 §3.1 的组件计数与 §二 的工程量估算为 `[估]`**，不是实测行数；真实成本需 §4.4 的 spike 校准。
- **中国网络环境对 crates.io / git.proxmox.com 的可用性** — 未评估。
