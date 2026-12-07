# Rust WASM WebUI 技术选型研究

**研究日期**：2026-12-05（所有 star / 版本 / 下载量均为当日观测值）
**研究对象**：Loimi WebUI —— 数据密集型运维控制台（62 项能力矩阵、租约表、会话表、规则表、生效链可视化、双视图、深色优先、中英双语、长列表实时更新）
**方法**：一手来源优先 —— crates.io API、GitHub REST API、`git.proxmox.com` 源码、官方文档、`krausest/js-framework-benchmark` 结果 JSON。二手来源（博客/Reddit/HN）单独标注。
**可信度标记**：`[P]` 一手已验证 · `[S]` 二手 · `[NV]` 未能验证（不是猜测，也不是否定）

---

## 结论摘要

**结论先行：Rust-WASM 生态目前不足以独立支撑 Loimi 这种数据密集型后台。推荐方案 B 的一个具体变体 ——「TS + React + TanStack/shadcn 承担 UI 与表格，Rust 留在后端，不引入 WASM 前端」。如果必须用 Rust 写前端，唯一有生产验证的路径是 Yew + Proxmox `pwt` 工具包，但它把 Loimi 绑死在 Yew 0.21 与一个 Proxmox 内部组件库上。**

三条决定性事实：

1. **组件生态是硬缺口，不是软缺口。** Rust-WASM 生态里**「功能最全」与「最可托付」不是同一个库**：功能上 [`chorale`](https://crates.io/crates/chorale-core) 几乎逐条命中 Loimi 的表格需求（变高虚拟化、冻结列、分组聚合、实时行变更、i18n、dark theme），但它只有 **5★、6 个月、105 次提交、单作者**，且 ARIA 覆盖仅 3 处；成熟度最高的是 Proxmox 的 `pwt` DataTable（真实 ARIA + 商业出货），却把 **`yew = "0.21"` 写死**。**没有「两者兼得」的选项**，而 Loimi 的表格正是产品核心。

2. **「WASM 更快」在 Loimi 的场景里基本不成立。** 在 [`js-framework-benchmark`](https://krausest.github.io/js-framework-benchmark/current.html) 218 个实现里，Rust 框架并不领先：`01_run1k`（创建 1000 行）中 leptos 24.8ms / dioxus 23.4ms / yew 30.8ms，对照 svelte 21.7ms / vue 23.7ms / solid 21.1ms —— **Leptos 与 Vue 打平（仅差 4.6%），Yew 比 Svelte 慢 42%**。WASM 的真实优势出现在纯计算与内存上（`03_update10th1k` 里 `wasm-bindgen` 基准 10.1ms 排第 39/218；内存 `22_run` 为 1.75MB，**排第 4/218**），而这些优势**不落在 DOM 密集的表格渲染上**。

3. **两个主力框架的维护状态在 2026 年同时恶化。** Leptos 作者 gbj 于 2026-05-08 公开声明 *"Leptos is not abandoned but will be lightly maintained going forward. I consider it feature-complete and do not expect to do significant new development in the future."*（[issue #4707](https://github.com/leptos-rs/leptos/issues/4707)）[P]。Dioxus 团队于 2026-09-10 被 Cognition acqui-hire，创始人自述 *"we will naturally have less time to devote entirely to Dioxus"*，重心转向 Blitz/Dioxus-Native（[官方博客](https://dioxuslabs.com/blog/joining-cognition/)）[P]。

**如果用户坚持「WASM 优先」**：唯一有真实生产验证的组合是 **Yew + `proxmox-yew-widget-toolkit`（crate 名 `pwt`）**——Proxmox Datacenter Manager 的整个管理界面就是这套，且 `pwt` 的 `DataTable` 有源码级虚拟滚动、`aria-rowcount`/`aria-colcount`/`aria-multiselectable`/`aria-activedescendant`、内建 dark/light/system 主题、gettext i18n，许可证 **MIT OR Apache-2.0**（可商用）。代价见 §5。

---

## 一、方案总览

| 方案 | 形态 | 成熟度（star / 最新版 / 52 周提交） | 数据表格 | 组件库 | 首屏体积（KB，压缩） | 生产验证 | 对 Loimi 的适配 |
|---|---|---|---|---|---|---|---|
| **Leptos** | Rust 全栈，细粒度响应式 | 21,602★ / 0.8.23 稳定 + 0.9.0-rc2 / 744 提交 | `leptos-struct-table`（虚拟化真实，无 ARIA） | 碎片化，无完整套件 | 48.8 | 少量（exodata.space 等） | ⚠️ 作者已降级为轻维护 |
| **Dioxus** | Rust，类 React VDOM，跨端 | 40,023★ / 0.7.10 稳定，0.8 仅 alpha / 302 提交 | 无成熟方案 | 官方 44 组件但**无 Table** | **114.9**（全场最大之一） | 中等（Cognition Devin CLI） | ⚠️ 团队被收购，重心转向 Native |
| **Yew** | Rust WASM，最老牌 | 32,877★ / 0.23.0 / 159 提交（近 4 周仅 6） | **`pwt` DataTable（虚拟滚动 + 完整 ARIA）** | **`pwt` 最完整**；patternfly-yew 次之 | 56.8 | **强：Proxmox PDM 全线** | ✅ 若坚持 Rust，首选 |
| **chorale**（表格库，跨框架） | headless 表格 | 0.2.3 / **5★ / 105 提交 / 6 个月** | **✅ 功能最全**（变高虚拟化、冻结列、分组聚合、实时行） | 仅表格 | — | 无 | ⚠️ 功能对症但太新 |
| **Sycamore** | 细粒度响应式 | 3,372★ / 0.9.4 / 57 提交 | 无 | **无** | 47.2 | 几乎无 | ❌ |
| **Sauron** | 轻量 | 2,065★ / 0.70.0（2025-01）/ 已停滞 | 无 | 无 | 81.0 | 无 | ❌ 停止维护 |
| **MoonZoon** | 全栈 | 1,834★ / **不在 crates.io** / 最后推送 2025-09 | 无 | 无 | — | 无 | ❌ 事实停摆 |
| **B：Rust WASM 逻辑 + JS UI** | 混合 | wasm-bindgen 0.2.130 / 7.18 亿下载 | 用 JS 的 | 用 JS 的 | 14.5（裸 bindgen） | 常见模式 | ⚠️ 边界开销需实测 |
| **C：纯 TS + React** | 常规 | TanStack / AG Grid / shadcn 生态 | **完整** | **完整** | 4.5–51 | 极强 | ✅ **推荐** |

> 体积数据全部来自 `js-framework-benchmark` 的 `42_size-compressed`（brotli 压缩后的全部实现文件，排除 CSS 与 HTTP 头）[P]。这是**同一份 1k 行 CRUD 应用**的横向对比，不是 hello-world，可比性较好。

---

## 二、逐方案详评

### Leptos

**成熟度**：21,602★、930 fork、118 open issues、52 周 744 次提交（近 4 周 37 次），是 Rust 前端里提交最活跃的 [P]。crates.io 上 `leptos` 累计 6,829,937 次下载，近 90 天下载 2,268,607，反向依赖 **738** 个，生态广度第一 [P]。当前稳定线 **0.8.23（2026-10-31）**，同时 0.9.0-rc2（2026-12-04）在 RC 中，官方称 0.9 与 0.8 基本兼容 [P]。

**组件生态**：**这是最大短板**。没有一个 Leptos 版的 Ant Design / MUI。现状：
- [`leptos-use`](https://crates.io/crates/leptos-use) 0.20.0（1,844,767 下载）—— hooks 集合，但**已标记 deprecated**，拆成微 crate 仅做 re-export [P]。
- [`leptos-shadcn-ui`](https://crates.io/crates/leptos-shadcn-ui) 0.9.0（2025-09-20，仅 6,905 下载，近 90 天 712）—— README 声称 46 组件，但仓库 `cloud-shuttle/leptos-shadcn-ui` 仅 **74★**，且 README 标注 "Last Updated: December 2024" 与 2025-09 的发版时间矛盾 [P]。
- `RustForWeb/shadcn-ui`（Rust 版 shadcn，同时支持 Leptos 与 Yew）**218★** [P]。
- `thaw` 0.4.8（Fluent 风格，618★）组件面最宽（约 110 个 `*Props`），但 **52 周仅 3 次提交、近 4 周 0 次**，且最新版停在 2025-08-03 [P] —— **事实停滞**。
- `leptonic` 0.5.0 停在 2024-02-01，近 90 天 273 下载 [P] —— **已死**。

**数据密集场景**：见 §四。`leptos-struct-table` 可用但有明确缺陷；更新的 `chorale` 功能更全但仅 5★/单作者，且 `chorale-leptos` 适配器近 90 天仅 11 次下载 [P]。

**生产案例**：`exodata.space`（NASA 系外行星目录，Leptos + Axum + Polars）[S]；Agro Security 的 Resysto 平台（Leptos SSR + WASM hydration，[UniPD 论文](https://thesis.unipd.it/handle/20.500.12608/111056)）[S]。**规模都不大，没有 Proxmox 量级的验证。**

**风险（决定性）**：作者 gbj 的 2026-05 声明 [P] 明确了「轻维护、功能冻结、欢迎新维护者」。社区有 `LeoniePhiline`、`maruschin` 等 CONTRIBUTOR 表态接手，但截至 2026-12 仍无正式的多维护者治理结构 [P]。

### Dioxus

**成熟度**：**40,023★**（Rust 前端最高）、2,007 fork，但 **971 个 open issues**（三者最高，约为 Leptos 的 8 倍）[P]。52 周 302 次提交，近 4 周 36 次 [P]。稳定版 **0.7.10（2026-07-30）**，0.8 仍只有 alpha（0.8.0-alpha.4，2026-11-27）[P]。crates.io 近 90 天 1,600,359 下载，是 Yew 的 3.3 倍 [P]。

**组件生态**：官方 `dioxus-components` 文档站列出 **44 个组件**，但**没有 Table / DataGrid**——有表单、日期选择、combobox、toast、modal、pagination、virtual list，唯独缺表格 [P]。且分发模式是 `dx components add` 的**复制源码**（shadcn 模式），crate `dioxus-primitives` 在 crates.io 上仍是 **0.0.0（2025-04-13）** 的空壳 [P]。这意味着：组件修了 bug 你**不会自动拿到**，且 crates.io 下载量对这个包无参考意义。

**数据密集场景**：无成熟方案。`dioxus-table` 停在 **2022-05-05**（近 90 天 9 次下载）[P] —— 已死。

**体积**：`42_size-compressed` = **114.9 KB**，是 React（51.4）的 2.2 倍、Svelte（9.7）的 11.8 倍，全场最差之一 [P]。官方自己的优化指南给出 TodoMVC 从 2.36MB → 310KB → 234KB 的阶梯，但社区有真实数据密集应用实测 **19.5MB 原始 / 6.0MB gzip**，`opt-level="z"` 后仍有 12.0MB / 3.9MB [S]。

**生产案例**：**Cognition 的 Devin CLI 终端渲染器用 Dioxus 构建**（双方确认，[Dioxus 官方博客](https://dioxuslabs.com/blog/joining-cognition/)）[P]。Airbus / ESA / Huawei 仅出现在 YC 页面与 logo 墙，**无具名产品** [P/NV]。

**风险（决定性）**：2026-09-10 团队加入 Cognition，创始人明言「投入 Dioxus 的时间会自然减少」，仅 Blitz 负责人 Nico Burns 全职维护 [P]。**一人全职 + 重心外移**，对长期项目是显著风险。

### Yew

**成熟度**：32,877★、1,451 fork、**111 open issues**（三者最低）[P]。但版本节奏暴露问题：**0.21.0（2023-09-29）→ 0.22.0（2025-12-08）间隔约 26 个月**，0.23.0 于 2026-03-10 发布后再无新版 [P]。52 周 159 次提交，**近 4 周仅 6 次**，且近期提交以 `chore(deps)` / CI 修复为主 [P]。crates.io 近 90 天 482,593 下载，**低于 Dioxus 与 Leptos** [P]。

**组件生态 —— 这是全研究的转折点**：Yew 拥有 Rust-WASM 世界里**唯一一套真正面向数据密集型管理后台的组件库**：`proxmox-yew-widget-toolkit`（crate 名 **`pwt`**，版本 **0.8.28**，HEAD 提交 2026-12-01）[P]。

从 `src/lib.rs` 文档注释与源码直接读出 [P]：
- **DataTable**：*"It is able to display tables and trees, and has virtual scroll support"*；源码 `src/widget/data_table/data_table.rs` 共 **2,012 行**，含 `VIRTUAL_SCROLL_TRIGGER = 30`、`scroll_top / row_height` 计算首可见行、`aria-rowcount` / `aria-colcount` / `aria-multiselectable` / `aria-activedescendant`、`role="table"`。
- 表单（`Checkbox` / `Combobox` / `Field` / `Selector` + `FormContext`）、`Dialog`（用原生 `<dialog>` 拿焦点管理）、`Menu` / `MenuBar` / `NavigationDrawer`（带路由）、`TabPanel`、`SplitPane`、`Toolbar`、`GridPicker`、`CatalogLoader`、`SvgCanvas`。
- **主题**：`ThemeMode::{System, Dark, Light}` + `ThemeModeSelector` / `ThemeDensitySelector` / `ThemeNameSelector` —— **深色主题是一等公民** [P]。
- **i18n**：内建 gettext（`init_i18n` / `gettext` / `ngettext` / `pgettext` / `use_catalog`）[P]。
- **许可证**：`license = "MIT OR Apache-2.0"`（`Cargo.toml`）[P] —— **可商用，无 copyleft 污染**。

**生产验证（强）**：Proxmox Datacenter Manager 官方文档明写 *"The web interface is a Single Page Application (SPA) written in Rust using the Yew framework. It is compiled to WebAssembly (Wasm)... The UI components are built upon the proxmox-yew-widget-toolkit"*（[pdm.proxmox.com](https://pdm.proxmox.com/docs/introduction.html)）[P]。这是**商业支持、面向企业运维、AGPL 开源、真实出货**的产品，和 Loimi 的形态几乎同构。

**风险（决定性）**：`pwt` 的 `Cargo.toml` 把 **`yew = "0.21"` 与 `yew-router = "0.18"` 写死** [P]，而 Yew 稳定版已是 0.23.0。也就是说 Proxmox 自己都没跟到 Yew 最新版；Loimi 若用 `pwt`，等于把框架版本钉在 2023 年的 Yew 0.21 上，且依赖一个 **Proxmox 内部的只读镜像仓库**（`git.proxmox.com`，GitHub 上 `proxmox/proxmox-yew-widget-toolkit` 仅为 read-only mirror），发版节奏跟着 Proxmox 产品走，**不受你控制**。`pwt` 也未发布到 crates.io（crates.io 上的 `pwt` 是另一个不相关的 protobuf 包 [P]），只能 git 依赖。

### Sycamore

3,372★，0.9.4（2026-10-06）+ 0.10.0-beta.1，52 周 57 次提交 [P]。crates.io 近 90 天仅 **23,914** 下载，反向依赖 **19** 个 [P]。**组件库为零**——搜索 crates.io 找不到任何 Sycamore 的 UI 套件。对 Loimi 不可行。

### Sauron

2,065★，最新 **0.70.0 发布于 2025-01-27**，此后无发版 [P]；52 周提交极少，crates.io 近 90 天 32,320 下载、反向依赖 9 [P]。**已停止维护**，明确排除。

### MoonZoon

1,834★，最后推送 **2025-09-24** [P]，**在 crates.io 上不存在 `moonzoon` crate**（API 返回 `crate does not exist`）[P]。生态搜索仅 5 个模糊匹配且全是无关包。**事实上停摆，明确排除。**

### 其他值得注意的 Rust GUI（非 DOM）

`iced`（32,209★）与 `egui`（32,655★）都是**原生 GUI / 立即模式渲染**，通过 canvas 或 wgpu 绘制。`egui_extras::TableBuilder` 的虚拟化是真实的（`rows()` 只渲染可见行，支持 sticky header），但**产出的是 canvas，没有 DOM、没有 ARIA、没有 SEO、没有浏览器原生文本选择** [P]。对需要 a11y 与中英混排文本的运维后台，**不适合**。

---

## 三、关键问题回答

### Q1. Rust WASM 框架的组件生态成熟度：有没有 Ant Design / MUI / shadcn 级别的完整组件库？

**没有。差距不是「差一点」，是「差一个品类」。**

| | Ant Design / MUI / shadcn | Leptos | Dioxus | Yew |
|---|---|---|---|---|
| 组件总数 | 60–100+ | 碎片化（最大 `thaw` ~110 props，已停滞） | 44（官方，**无 Table**） | **`pwt` 最全**（含 DataTable） |
| 数据表格 | ✅ 完整 | ⚠️ 单 crate | ❌ | ✅ `pwt` |
| 图表 | ✅ | ⚠️ 薄 | ⚠️ 薄 | ✅ `pwt` charts |
| 分发方式 | npm 语义化版本 | crates.io | **复制源码** | git（未上 crates.io） |
| 维护主体 | 公司 | 社区/个人 | 公司（已被收购） | **Proxmox 公司** |

关键判断：**「需要自己造多少轮子」的答案是——除了 Yew + `pwt` 这一条路，其余全部需要造大量轮子。** Leptos 侧即便用 `leptos-struct-table`，仍要自建 ARIA grid、列隐藏、sticky header、行展开、过滤器 UI、命令面板。Dioxus 侧连表格都要从零写。

### Q2. 数据表格：Rust WASM 生态有没有成熟的虚拟化数据表格？

**功能上有一个，成熟度上有一个。两者不是同一个。** 详见 §四。

**功能最全：`chorale`（"Rust 版的 TanStack Table"）。** 这是一个 headless 表格库，`chorale-core` 与框架适配器分离，0.2.3 版（2026-06-19）[P]。README 声明的能力几乎覆盖了 Loimi 表格需求的全部：**定高 + 变高虚拟滚动**、单列/多列排序、5 种过滤器（文本/多选/数值区间/日期区间/三态布尔）、分页 + 无限滚动、行选择 + 全选、**列隐藏工具栏**、列宽拖拽、**列重排**、**冻结列**（`FrozenSide::Left/Right`）、分组 + 折叠 + 聚合（sum/avg/min/max/count）、主从详情子表、Excel 式区域选择与 TSV 剪贴板、**实时行变更**（`set_rows`/`insert_row`/`append_rows`/`remove_row`）、**全键盘导航**、单元格内编辑、CSV/XLSX 导出、**可覆盖的 `Labels`（i18n）**、**内建 light/dark 主题 + `Theme::Custom` 设计 token** [P]。

> 但成熟度是硬伤：**5★、创建于 2026-05-31、仅 105 次提交、单一作者（Cantus Works）**；`chorale-core` 累计下载 2,405 次、近 90 天 1,815 次 [P]。适配器方面 **`chorale-dioxus` 可用（1,954 累计 / 1,476 近 90 天），`chorale-leptos` 极冷（120 累计 / 11 近 90 天），`chorale-yew` 只是 0.0.0 占位包（24 次下载）** [P]。且 ARIA 覆盖很浅：Dioxus 适配器源码 5,029 行中仅 3 处 ARIA 相关（`aria-expanded`×1、`aria-label`×2、`role="button"`×1），**没有 `role="grid"`/`gridcell`/`aria-rowcount`** [P]。

**成熟度最高：`pwt` DataTable。** 2,012 行，真虚拟滚动 + 树形 + **完整 ARIA**（`role="table"`、`aria-rowcount`、`aria-colcount`、`aria-multiselectable`、`aria-activedescendant`）+ 多选 [P]。**唯一经过大规模商业生产验证的**（Proxmox PDM 全线出货）。但绑定 Yew 0.21。

**其余候选：**
- **`leptos-struct-table` v0.20.0**：虚拟化源码级真实（`table_content.rs` 962 行，`use_scroll_with_options`、按已加载行测平均行高、5× overscan、`MAX_DISPLAY_ROW_COUNT = 500`；三种 `DisplayStrategy`：Virtualization / InfiniteScroll / Pagination），支持多列排序、行选择、列拖拽重排 [P]。**但零 ARIA、无列隐藏、无 sticky header、无行展开、过滤需自实现 `TableDataProvider`、实时更新靠手动 `ReloadController::reload()`**；且 Leptos 已进入轻维护。
- **`tabled`（54,072,024 下载）是终端 ASCII 表格打印器，不是 Web 表格** —— 别被下载量误导 [P]。
- **`rata` 是 CLI 服务监控器，与 UI 无关** [P]。
- `dioxus-table`（2022 停更）、`leptos_datatable`（2024 alpha 停更）、`yew-datatable`（0.2.1，近 90 天 18 下载）均不可用 [P]。

**一句话回答：** Rust-WASM 侧「有没有」的答案是**有，而且功能清单看起来很完整（chorale）**；「能不能放心用」的答案是**不能**——功能最全的只有 6 个月/5★/单作者，ARIA 最全的绑死在 Yew 0.21 + Proxmox 内部库。**没有一个是「装上去就能支撑 Loimi 生产表格」的。**

### Q3. 性能实测：WASM 相比原生 JS 在数据密集场景的实际优势有多大？

**结论：在「表格 DOM 操作」这个 Loimi 最核心的场景里，Rust-WASM 没有优势，部分框架明显更慢；优势只在纯计算与内存。**

来自 `krausest/js-framework-benchmark` 官方结果（218 个实现，15 个 Rust/WASM，当前发布标签 Chrome 158）[P]：

| 基准（ms，越低越好） | vanillajs | solid | svelte | **wasm-bindgen** | **dioxus** | vue | **sycamore** | react | **leptos** | **yew** |
|---|---|---|---|---|---|---|---|---|---|---|
| 01 创建 1k 行 | 20.0 | 21.1 | 21.7 | 21.8 | 23.4 | 23.7 | 24.5 | 24.6 | 24.8 | **30.8** |
| 03 局部更新 10k | 9.3 | 10.1 | 10.6 | 10.1 | 11.6 | 12.4 | 11.7 | 14.1 | 11.3 | 13.0 |
| 04 选中行 | 2.4 | 3.1 | 4.8 | **2.4** | 3.0 | 3.6 | 5.5 | 5.5 | 3.0 | 4.7 |
| 07 创建 10k 行 | 203.8 | 220.8 | 223.3 | 223.9 | 259.3 | 241.7 | 255.5 | 341.6 | 261.9 | 324.6 |
| 22 运行内存（MB） | 1.86 | — | 2.86 | **1.75** | 2.08 | 3.91 | 2.09 | 4.39 | 2.63 | 2.26 |
| 42 体积（KB 压缩） | 2.5 | 4.5 | 9.7 | 14.5 | **114.9** | 23.3 | 47.2 | 51.4 | 48.8 | 56.8 |

**怎么读这张表：**
- **Leptos（细粒度响应式、无 VDOM）与 Vue 几乎打平**（24.8 vs 23.7），**没有体现 WASM 的性能优势**。这符合理论预期：瓶颈在 DOM 与布局，不在计算。
- **Yew（VDOM）比 Svelte 慢 42%、比 vanillajs 慢 54%**，且在 218 个实现里排 **189 名**。
- **Dioxus 的体积是 React 的 2.2 倍**，首屏 535.5ms，是 React（228.9ms）的 2.3 倍 —— **对「首屏性能」是负贡献**。
- WASM 真正赢的地方：`04_select1k` 中 `wasm-bindgen` 2.4ms 与 vanillajs 并列第一（排 26/218）；`22_run` 内存 1.75MB 排 **4/218**（前三为 1.68–1.73MB，都是 JS 实现）。即**「大量小对象 + 频繁局部更新」时 WASM 有优势**，但一旦涉及大规模 DOM 重建（07 创建 10k 行，wasm-bindgen 223.9ms 排 51/218），优势缩小甚至被 JS 追平。

**补充实证（Proxmox 官方，2026-07-08 邮件列表）** [P]：PDM 团队对 Yew+WASM UI 做了真实基准（20,000 条 guest 资源）：
- json parse 21.1ms / json serialize 15.8ms / **sort+filter 5.6ms** / vdom build 14.0ms
- **dom render（5,000 行渲染进非缓冲表格 + 改内容 + 移动元素）：567.9ms**
- 换成 `trunk-debug` 构建：dom render **1210.6ms（+113%）**，json parse 155.3ms（+636%）

这组数字的价值在于：**它证明「纯计算很快（5.6ms 排序 2 万条）」与「DOM 渲染很慢（568ms 渲染 5 千行）」可以同时成立**。Loimi 的表格场景属于后者。

### Q4. 混合方案的可行性：Rust WASM 提供数据处理，JS 提供 UI，边界怎么划？

**可行，而且是本报告认为「如果一定要有 Rust 前端代码」时最合理的形式。** 但要注意它并不解决 Loimi 的核心问题。

**边界划法（推荐形态）：**
- Rust 编译成 WASM，**只做纯函数式数据层**：解析、排序、过滤、diff、索引（如 trigram）。输入输出走 `Uint8Array` / `Float64Array` 等**类型化数组共享内存**，而不是 `serde-wasm-bindgen` 的 JSON 字符串来回序列化。
- UI 层用 React + TanStack Table/Virtual，**虚拟滚动只渲染可见行**，所以每次跨界只需传可见窗口的数据（几十行），边界开销可忽略。
- 实时更新用 Web Worker 跑 WASM，主线程只收增量。

**通信开销的量化依据：**
- `wasm-bindgen` 官方微基准明确指出这些是 *"microbenchmarks aren't really representative of WebAssembly performance, but can be useful data points about how expensive it is to cross boundaries"*（[wasm-bindgen benchmarks](https://wasm-bindgen.github.io/wasm-bindgen/benchmarks/)）[P]。
- 有实测显示，把 DOM 对象作为 `externref` 传入 WASM 反而**比通过 JS 值表更慢**：100 万次调用下，纯 JS 637ms，而 wasm-bindgen（未启用 reference types）2167ms、启用后 2687ms（Firefox 94）[S/实测，[StackOverflow](https://stackoverflow.com/questions/69943544/)]。**这说明「从 JS 频繁回调进 WASM 操作 DOM」是明确的性能反模式。**
- WASM 线性内存**只能增长、不能收缩**（[WebAssembly memory-control 提案](https://raw.githubusercontent.com/WebAssembly/memory-control/refs/heads/main/proposals/memory-control/Overview.md)）[P]，长时间运行的控制台要警惕内存只增不减。

**对 Loimi 的判断**：混合方案的收益是「Rust 数据逻辑与后端类型共享」，**不是性能**。而 Loimi 的数据量级（62 项能力、数百到数千租约/会话）远未到需要 WASM 加速的规模——`pwt` 的基准显示排序 2 万条只要 5.6ms。**用 WASM 处理数据属于过度设计。**

### Q5. 长期维护风险：这些框架的 bus factor 如何？

| 项目 | 维护结构 | 风险 | 证据 |
|---|---|---|---|
| **Leptos** | 单人主导（gbj），2026-05 宣布轻维护 | **高** | [issue #4707](https://github.com/leptos-rs/leptos/issues/4707) [P] |
| **Dioxus** | 3 人团队，2026-09 被 Cognition 收购，1 人全职 | **中高** | [博客](https://dioxuslabs.com/blog/joining-cognition/) [P] |
| **Yew** | 社区，无公司背书；26 个月发版空窗，近 4 周 6 次提交 | **中**（但稳定、issue 最少） | releases + 提交统计 [P] |
| **Sycamore** | 小社区，19 个反向依赖 | 高 | crates.io [P] |
| **Sauron / MoonZoon** | 已停 | **已死** | 发版/推送时间 [P] |
| **`pwt`** | **Proxmox 公司**，随产品出货 | **低**（但有 vendor 锁定风险） | 提交节奏 2026-12-01 [P] |
| **`thaw`** | 个人，近 4 周 0 提交 | **已停滞** | GitHub stats [P] |

**最反直觉的结论：bus factor 最好的 Rust 前端组件库是 `pwt`——因为它是 Proxmox 的商业产品依赖，不会随便死；但它也因此不为外部用户的需求服务。**

---

## 四、组件库对比（数据表格专项）

### 4.1 Rust-WASM 侧

| 能力 | `pwt` DataTable (Yew) | `chorale` (Dioxus/Leptos) | `leptos-struct-table` (Leptos) | `thaw` Table (Leptos) | `egui_extras` (canvas) |
|---|---|---|---|---|---|
| 虚拟滚动 | **✅**（`VIRTUAL_SCROLL_TRIGGER=30`，2,012 行） | **✅** 定高 + **变高** | **✅**（962 行，5× overscan） | ❌ | ✅ |
| 排序 | ✅ | ✅ 单列/多列 | ✅（多列） | ❌ | 自实现 |
| 过滤 | ✅ | **✅ 5 种**（文本/多选/数值区间/日期区间/三态） | ⚠️ 仅 provider | ❌ | ❌ |
| 列宽拖拽 | ✅ | ✅ | ❌ | ✅ | ✅ |
| 列重排 | ✅ | ✅（拖放） | ✅（`DragHandler`） | ❌ | ❌ |
| 列隐藏 | ? | **✅ 工具栏** | ❌ | ❌ | ❌ |
| 行选择 | ✅ 多选 | ✅ + 全选 | ✅ | ❌ | ❌ |
| 行展开/主从 | ✅ 树形 | **✅ `detail_renderer`** | ❌ | ❌ | ⚠️ |
| 冻结列 | ? | **✅ `FrozenSide`** | ❌ | ❌ | ❌ |
| 分组 + 聚合 | ❌ | **✅** sum/avg/min/max/count | ❌ | ❌ | ❌ |
| sticky header | ✅ | ✅ | ❌ | ❌ | ✅ |
| 实时行变更 | ✅ | **✅ `set_rows`/`append_rows` 等** | ⚠️ 手动 reload | ❌ | ❌ |
| 全键盘导航 | ✅ | **✅**（含主从子表） | ❌ | ❌ | ❌ |
| **ARIA grid** | **✅** `role="table"`+`aria-rowcount`/`colcount`/`multiselectable`/`activedescendant` | ⚠️ **仅 3 处**（无 grid 语义） | **❌ 零** | ❌（裸 `<table>`） | ❌（canvas） |
| 深色主题 | ✅ `ThemeMode::{System,Dark,Light}` | ✅ `Theme::Dark`/`Custom` | ❌ | ✅ | ✅ |
| i18n | ✅ gettext 内建 | ✅ `Labels` 可覆盖 | ✅ `leptos-i18n` | ⚠️ | ❌ |
| 图表 | ✅（含世界地图） | ❌ | ⚠️ `leptos-chartistry`（仅 line/bar/stack） | ❌ | ❌ |
| 生效链/图可视化 | ❌ | ❌ | ❌ | ❌ | ⚠️ 手绘 |
| **成熟度** | Proxmox 公司，生产验证 | **5★，6 个月，单作者** | 单人，活跃 | **停滞** | 活跃（非 DOM） |
| 许可证 | MIT OR Apache-2.0 | MIT OR Apache-2.0 | MIT OR Apache-2.0 | MIT | MIT OR Apache-2.0 |

**读表要点：`chorale` 的功能清单几乎逐条命中 Loimi 的表格需求（变高虚拟化、冻结列、分组聚合、实时行变更、i18n labels、dark theme），但它的成熟度不足以承担生产核心；`pwt` 反过来 —— 成熟但绑定 Yew 0.21。Rust 侧目前不存在「两者兼得」的选项。**

**Rust 侧完全没有「生效链」这类节点-连线图可视化的 crate。** 只能走 JS（Cytoscape.js / React Flow / ECharts `graph`）或 `egui` 自绘 [P/NV]。

### 4.2 JS 侧基准（作为成熟度标尺）

| | TanStack Table + Virtual | AG Grid Community | MUI X Data Grid (Community) | shadcn/ui + TanStack | Ant Design |
|---|---|---|---|---|---|
| 虚拟滚动 | ✅（Table 本身不含，需配 Virtual） | ✅ 行+列 | ⚠️ **社区版限 100 行** | ✅（经 TanStack Virtual） | ✅ `virtual` prop |
| 排序/过滤 | ✅ | ✅ | ✅ | ✅ | ✅ |
| 列缩放/固定 | ✅ | ✅ | ⚠️ **Pro 版** | ✅ | ✅ |
| 行选择/展开 | ✅ | ✅ | ✅ | ✅ | ✅ |
| 树形 | — | ⚠️ | ✅ 独立包 | ❌ | ✅ |
| 图表 | — | ✅ | ✅ 独立包 | ❌ | ✅ |
| 命令面板 | — | ❌ | ❌ | **✅ `command`** | ⚠️ 组合 |
| a11y | ⚠️ headless，ARIA 自理 | ✅ 有专门文档 | ✅ 有专门文档 | **✅ Radix：aria/role/焦点管理/键盘导航** | [NV] |
| 许可证 | MIT | MIT（Community 可商用） | MIT（Community） | MIT | MIT |

关键事实引用：
- TanStack 官方明说 *"The TanStack Table packages do not come with any virtualization APIs or features built in. Virtualization is a rendering strategy, not a table feature."*（[文档](https://tanstack.com/table/latest/docs/framework/react/guide/virtualization)）[P]。
- MUI X 官方明说社区版 *"Row virtualization is limited to 100 rows"*，列缩放/固定属 Pro（[虚拟化文档](https://mui.com/x/react-data-grid/virtualization/)、[许可](https://mui.com/x/introduction/licensing/)）[P]。
- Radix 明确承诺 *"aria and role attributes, focus management, and keyboard navigation"*（[无障碍文档](https://www.radix-ui.com/primitives/docs/overview/accessibility)）[P]。

### 4.3 图表专项

Rust 侧**唯一严肃的选项是包装 JS**：
- **`charming`** 0.6.0（MIT/Apache，1,819,834 下载，近 90 天 433,994）—— ECharts 的 Rust 封装，有 `WasmRenderer`，官方声明支持 Leptos/Dioxus/Sycamore/Yew [P]。**这是 Rust 侧图表的最优解。**
- `plotly` 0.14.1 —— 有 WASM 模式与时间序列降采样 [P]。
- `leptos-chartistry` 0.2.3 —— 原生 SVG，但**只有 line/bar/stack**，无饼图/散点/热力图 [P]。
- `dioxus-charts` 0.4.0 —— 仅 pie/bar/line，社区小 [P]。

即：**即便全 Rust，图表也要引入 JS 运行时**——这本身就说明纯 Rust 前端是个不彻底的方案。

---

## 五、推荐方案与理由

### 推荐：方案 C —— TypeScript + React + TanStack Table/Virtual + shadcn/ui（Radix + Tailwind），Rust 只做后端

**理由（按权重排序）：**

1. **核心需求被直接满足。** Loimi 最核心的 UI 元素是数据表格，而 JS 侧有 4 个成熟选项（TanStack / AG Grid / MUI X / AntD），且 a11y、虚拟滚动、列管理、行展开、树形全部现成。Rust 侧：功能最全的 `chorale` 是 5★/单作者，ARIA 最全的 `pwt` 锁 Yew 0.21，`leptos-struct-table` 连 ARIA 都没有。
2. **性能需求是伪需求。** 用户提出「WASM 提供最好的前端性能」，但 benchmark 显示 Leptos ≈ Vue、Yew 比 Svelte 慢 42%，且 Proxmox 实测排序 2 万条仅 5.6ms。**Loimi 的数据量级根本不在 WASM 的优势区间。** 真正的性能杠杆是虚拟滚动（JS 侧成熟）+ 增量更新（SSE/WebSocket），不是 WASM。
3. **维护风险最低。** React 生态的 bus factor 与 Rust 前端不在一个量级；而 Leptos 已宣布轻维护、Dioxus 团队被收购。
4. **双语与深色是一等需求，JS 侧方案最成熟。** `i18next` / `next-intl` + Tailwind/Radix 的 dark mode 是行业标准做法；Rust 侧 `leptos_i18n`（253,051 下载）虽可用，但生态配套（日期/数字/复数）远不如 ICU 系。
5. **Rust 后端可共享类型。** 用 `ts-rs` / `typeshare` 从 Rust 生成 TS 类型，即可获得「类型安全贯通」，**不需要 WASM**。

**具体建议**：React 19 + Vite + TanStack Table v9 + TanStack Virtual + shadcn/ui（Radix）+ Tailwind + `i18next` + ECharts（`echarts-for-react`）+ Cytoscape.js 或 React Flow（生效链）。

### 备选：方案 B' —— Yew 0.23 + `pwt`（仅当「必须用 Rust 写前端」是不可谈判的约束）

**唯一有生产验证的 Rust 路径**，因为 Proxmox PDM 就是这套，且形态与 Loimi 高度同构（运维控制台、表格密集、深浅主题、多语言、Rust 后端）。

**但必须接受三个代价：**
- `pwt` 的 `Cargo.toml` 钉死 **`yew = "0.21"`**，落后当前稳定版两个大版本；只能 git 依赖（未上 crates.io），且是 Proxmox 只读镜像，**升级节奏不受你控制**。
- `pwt` 面向 Proxmox 自身产品，**不为外部需求做 roadmap**；缺「生效链」图可视化，图表能力也偏地图/基础图表。
- Yew 本身 26 个月发版空窗、近 4 周 6 次提交，长期看是「稳定但停滞」。

**采用前提**：先花 3–5 天用 `pwt` 的 examples 仓库做一次 spike，验证 DataTable 在 5,000 行 + 实时增量下的表现，并确认 `yew 0.21` 的依赖树与 Loimi 的其他约束不冲突。

### 不推荐

- **Leptos 全栈**：框架本身优秀（738 反向依赖、活跃提交），但 ①作者已宣布轻维护；②表格方案要么是零 ARIA 的 `leptos-struct-table`，要么是 5★ 单作者的 `chorale`（其 Leptos 适配器近 90 天 11 次下载）；③对 Loimi 没有性能收益（≈ Vue）。
- **Dioxus**：体积 114.9KB（React 的 2.2 倍）、首屏 535ms（React 的 2.3 倍）、官方组件无 Table、团队被收购重心外移。**对「首屏性能」是净负贡献。**
- **Sycamore / Sauron / MoonZoon**：无组件生态；后两者已停更/停摆。
- **iced / egui**：canvas 渲染，无 DOM/ARIA/文本选择，不适合 Web 运维后台。
- **纯 Rust + 自建表格**：等于自己重写 AG Grid 的一个子集，且 ARIA 是公认的高成本项（WAI-ARIA Grid 模式 + 键盘导航 + `aria-rowcount` 与虚拟化的正确配合）。`leptos-struct-table` 962 行仍未做 ARIA 就是成本证据。

---

## 六、风险与迁移成本

### 6.1 如果选推荐方案（C）

| 风险 | 说明 | 缓解 |
|---|---|---|
| 与「Rust 全栈」愿景不符 | 用户偏好 Rust 写前端 | 用 `ts-rs` 生成 TS 类型，保证类型贯通；Rust 仍是唯一后端 |
| 前端技术栈与后端语言分裂 | 两套语言、两套工具链 | 这是行业常态；Loimi 的团队若能写 Rust，写 TS 门槛低 |
| 未来想换 WASM | 需要重写 UI 层 | UI 层与数据层解耦（REST/SSE 契约稳定），可局部替换 |

**迁移成本**：若未来 Rust-WASM 生态成熟（例如 `pwt` 独立发版并跟上 Yew 最新版，或 Leptos 出现带 ARIA 的表格），UI 层可整体替换，**后端 API 契约不变**。这是推荐方案的一个隐性优势：**它保留了选择权**。

### 6.2 如果选备选方案（Yew + pwt）

| 风险 | 说明 | 缓解 |
|---|---|---|
| **框架版本锁定** | `pwt` 钉死 yew 0.21 | fork `pwt` 自行升 0.23；或接受 0.21 |
| **上游不受控** | Proxmox 只读镜像，发版跟产品走 | fork + vendor，自己做 patch 管理 |
| **生效链缺失** | 无 Rust 图可视化 crate | 用 `web-sys` 嵌 Cytoscape.js/React Flow |
| **Yew 停滞** | 26 个月发版空窗 | 框架稳定，风险可控但无新特性 |
| **调试体验差** | PDM 实测 debug 构建 dom render 慢 113%、json parse 慢 636% | release 构建调试；`wasm-logger` + `console` |
| **WASM 体积** | PDM 全量约 14.4MB 原始 / 4.1MB 压缩 | `opt-level="z"`、fat LTO、`wasm-opt`、wasm-split |
| **内存只增不减** | WASM 线性内存无法收缩 | 长会话定期重载；监控 `performance.memory` |

**迁移成本（若日后放弃 Rust 前端）**：这是**最高的一档**——UI 层、组件、状态管理、路由、i18n 全部重写。相比之下方案 C 的迁移是单向低成本的。

### 6.3 关于「WASM 提供最好的前端性能」这一需求的处理建议

建议向需求方澄清：**这条要求与 Loimi 的实际瓶颈不匹配**。可量化的反驳依据：
- 表格渲染瓶颈在 DOM/布局，不在计算（Proxmox：排序 2 万条 5.6ms vs 渲染 5 千行 568ms）。
- Leptos 与 Vue 在官方 benchmark 上打平（24.8 vs 23.7ms）。
- Dioxus 首屏 535ms，是 React 的 2.3 倍。
- 真正的性能杠杆是**虚拟滚动 + 增量更新 + 避免整表重渲染**，这三项在 JS 侧更成熟。

若需求方仍要 WASM，**建议把目标从「性能」改为「类型安全与单一语言」**——那是 WASM 路径能真实兑现的价值，而不是性能。

---

## 参考文献

**框架与仓库（一手）**
1. Leptos 仓库 — https://github.com/leptos-rs/leptos
2. **Leptos 维护状态声明（决定性）** — https://github.com/leptos-rs/leptos/issues/4707
3. Leptos crates.io — https://crates.io/api/v1/crates/leptos
4. Dioxus 仓库 — https://github.com/DioxusLabs/dioxus
5. **Dioxus 加入 Cognition（决定性）** — https://dioxuslabs.com/blog/joining-cognition/
6. Dioxus 0.7 发布说明 — https://dioxuslabs.com/blog/release-070/
7. Dioxus crates.io — https://crates.io/api/v1/crates/dioxus
8. Yew 仓库 — https://github.com/yewstack/yew
9. Yew CHANGELOG（发版空窗证据） — https://github.com/yewstack/yew/blob/master/CHANGELOG.md
10. Yew crates.io — https://crates.io/api/v1/crates/yew
11. Sycamore 仓库 — https://github.com/sycamore-rs/sycamore
12. Sauron 仓库 — https://github.com/ivanceras/sauron
13. MoonZoon 仓库 — https://github.com/MoonZoon/MoonZoon

**组件库（一手）**
14. **Proxmox Yew Widget Toolkit 源码 `lib.rs`（DataTable 虚拟滚动声明）** — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob;f=src/lib.rs;hb=HEAD
15. **`pwt` `Cargo.toml`（MIT OR Apache-2.0；yew = "0.21" 锁定）** — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=Cargo.toml;hb=HEAD
16. **`pwt` `data_table.rs`（ARIA + 虚拟化实现，2,012 行）** — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=blob_plain;f=src/widget/data_table/data_table.rs;hb=HEAD
17. `pwt` 提交历史 — https://git.proxmox.com/?p=ui/proxmox-yew-widget-toolkit.git;a=shortlog;h=refs/heads/master
18. `pwt` GitHub 只读镜像 — https://github.com/proxmox/proxmox-yew-widget-toolkit
19. leptos-struct-table — https://crates.io/crates/leptos-struct-table
20. leptos-struct-table README — https://raw.githubusercontent.com/Synphonyte/leptos-struct-table/master/README.md
20a. **chorale table（核心 crate）** — https://crates.io/crates/chorale-core
20b. **chorale README（完整功能表 / 变高虚拟化 / 冻结列 / 键盘导航）** — https://raw.githubusercontent.com/zernst3/rust-chorale/main/README.md
20c. chorale 仓库（5★，2026-05 创建，105 commits） — https://github.com/zernst3/rust-chorale
20d. chorale Dioxus 适配器源码（ARIA 仅 3 处） — https://raw.githubusercontent.com/zernst3/rust-chorale/main/chorale-dioxus/src/components.rs
21. leptos-use（deprecated 声明） — https://crates.io/crates/leptos-use
22. thaw — https://crates.io/crates/thaw
23. leptos-shadcn-ui — https://crates.io/crates/leptos-shadcn-ui
24. RustForWeb shadcn-ui（Leptos + Yew 移植） — https://github.com/RustForWeb/shadcn-ui
25. patternfly-yew — https://crates.io/crates/patternfly-yew
26. charming（ECharts Rust 封装） — https://crates.io/crates/charming
27. leptos-chartistry — https://crates.io/crates/leptos-chartistry
28. dioxus-charts — https://crates.io/crates/dioxus-charts
29. egui_extras TableBuilder（canvas 虚拟化） — https://docs.rs/egui_extras/0.38.0/egui_extras/struct.TableBuilder.html
30. tabled（终端表格，非 Web） — https://raw.githubusercontent.com/zhiburt/tabled/master/README.md

**性能基准（一手）**
31. **js-framework-benchmark 结果源码 JSON（本报告所有 benchmark 数字来源）** — https://raw.githubusercontent.com/krausest/js-framework-benchmark/master/webdriver-ts-results/src/results.ts
32. js-framework-benchmark 结果页 — https://krausest.github.io/js-framework-benchmark/current.html
33. js-framework-benchmark README（基准定义） — https://raw.githubusercontent.com/krausest/js-framework-benchmark/master/README.md
34. **Proxmox PDM UI 真实基准 + 体积数据** — https://lore.proxmox.com/pdm-devel/9650d59b-ba22-4636-8103-92894fe306c6@proxmox.com/
35. Proxmox PDM UI 构建体积讨论（+2.3MiB/+16%、+420KiB/+10%） — https://lore.proxmox.com/pdm-devel/20260706114822.2751086-3-d.csapak@proxmox.com/t.atom
36. wasm-bindgen 微基准（边界开销） — https://wasm-bindgen.github.io/wasm-bindgen/benchmarks/
37. WASM 线性内存不可收缩 — https://raw.githubusercontent.com/WebAssembly/memory-control/refs/heads/main/proposals/memory-control/Overview.md
38. externref 传 DOM 反而更慢（实测） — https://stackoverflow.com/questions/69943544/why-is-passing-dom-objects-as-exnternrefs-slower-than-passing-through-the-js

**生产验证（一手）**
39. **Proxmox Datacenter Manager 技术栈（Yew + WASM + pwt）** — https://pdm.proxmox.com/docs/introduction.html
40. PDM 文档 PDF — https://www.proxmox.com/images/download/pdm/docs/proxmox-datacenter-manager-1-0.pdf

**JS 生态基准（一手）**
41. TanStack Table 虚拟化说明 — https://tanstack.com/table/latest/docs/framework/react/guide/virtualization
42. MUI X 虚拟化限制（社区版 100 行） — https://mui.com/x/react-data-grid/virtualization/
43. MUI X 许可（Pro/Premium 划分） — https://mui.com/x/introduction/licensing/
44. AG Grid Community vs Enterprise — https://www.ag-grid.com/react-data-grid/community-vs-enterprise/
45. AG Grid DOM 虚拟化 — https://www.ag-grid.com/react-data-grid/dom-virtualisation/
46. Radix 无障碍承诺 — https://www.radix-ui.com/primitives/docs/overview/accessibility
47. shadcn/ui Data Table — https://ui.shadcn.com/docs/components/data-table
48. Ant Design Table（virtual / sticky） — https://ant.design/components/table

**二手（仅作旁证）**
49. Leptos 生产案例（exodata.space） — https://imscraping.ninja/posts/building-full-stack-rust-web-app-with-leptos/
50. Resysto 平台（Leptos SSR + WASM，UniPD 论文） — https://thesis.unipd.it/handle/20.500.12608/111056
51. Dioxus Labs YC 页面（Airbus/ESA/Huawei 说法） — https://www.ycombinator.com/launches/JBK-dioxus-labs-web-desktop-and-mobile-apps-with-one-codebase

---

### 附：未能验证的事项

- `patternfly-yew` 的 Table 是否支持虚拟滚动 —— **[NV]**（README 未提及，未读组件源码）。
- `leptos-shadcn-ui` 声称的 46 个组件是否全部真实、其 ARIA 实现质量 —— **[NV]**（README 标注 "Last Updated: December 2024" 与 2025-09 发版时间矛盾）。
- `dioxus-primitives` 各组件的 ARIA 实现 —— **[NV]**（只有贡献者政策层面的承诺）。
- `leptos-struct-table` 在 10k+ 行的独立性能基准 —— **[NV]**，无第三方测量。
- Rust-WASM 生态是否存在「生效链」这类节点-连线图可视化 crate —— **未找到**，但这是搜索覆盖的局限，不等于证明不存在。
- AG Grid Community 与 Enterprise 在列重排/行分组/树形数据上的精确划分 —— **[NV]**。
- `pwt` 在 crates.io 的发布计划 —— **[NV]**，当前只能 git 依赖。
- 中国网络环境下 crates.io / GitHub 的可用性 —— 未评估（本研究会话可正常访问）。
