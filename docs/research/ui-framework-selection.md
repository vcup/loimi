# UI 框架选型（重估）

状态：**本文是重估提案，不改变任何已接受决定**。它只回答一个问题：在"组件库成熟度不作否决理由、可以自建组件库、要前卫激进但只认简单有效"的前提下，**Loimi 的 UI 框架应该选什么**。

上游依据：`docs/ui/view-inventory.md`（39 视图）、`docs/ui/scope-inventory.md`（62 能力 ID、组件优先级）、`docs/ui/design-framework.md`（113 条标准）、`docs/ui/requirements-mined.md`（212 条约束）、`docs/adr/0002`（全 Rust）、`docs/ui/design-framework.md §7.1 F-11`（本条冲突已被登记为阻断级）。

前序研究：`docs/research/rust-wasm-ui-landscape.md`、`docs/research/ui-tech-feasibility.md`。

> **整合状态（2026-12-06，第五轮）**：本文的 §5.1 采纳条件 **5(b)** 与 **8** 已被 [`browser-resident-architecture.md`](./browser-resident-architecture.md) §7.3 加严，改动落在本文原位（条件 5(b) 追加"目标 II 不受 hydration 风险"说明、条件 6 追加"目标 II 升级为正式第二目标"的状态注记、条件 8 把 Wasm 内存纪律从 6 个岛扩到目标 II 的全部视图并追加"禁止 memory VFS 承载持久数据"硬禁令）。**本文的推荐结论（Leptos SSR + islands 为默认目标）未被改写**；加严不改变首选，只扩大纪律的适用面。逐条记录见 [`../ui/integrate-round5.md`](../ui/integrate-round5.md)。

---

## 0. 本次重估的前提

### 0.1 用户纠正了什么

原话（本次任务书）：

> 「UI库实践上，选型时受到"UI组件库流行和成熟度"的影响占比非常大，但完全可以尝试更新的，更加前卫激进的前端方案，综合从实践和效率的角度上考虑，而不是一昧追求稳定，受到已有实践的影响。要求负责调研的subagent不要受到虚头巴脑的附加值上影响，只关注简单的行之有效的方案。」

> 「此外，UI方案并不一定非要有某些组件库，完全有条件按loimi的需求，在采用的UI框架下自行搭建组件库。因此要采用什么样的UI框架就非常关键，也是非常值得研究的课题。」

这条纠正**推翻的是前序研究的论证结构，不是它的全部事实**：

| 前序结论 | 依据类型 | 在本次重估下是否仍成立 |
| --- | --- | --- |
| 推荐 TS/React + TanStack | **组件库成熟度**（TanStack/AG Grid/shadcn 现成；Rust 侧 `leptos-struct-table` 零 ARIA、Dioxus 无 Table） | **依据失效**。用户明确说可以自建组件库，所以"现成组件多"不再是否决理由 |
| Leptos 排序靠后 | 组件库成熟度 + "轻维护" | **依据失效一半**：组件库部分失效；"轻维护"**不是**否决理由（见 §2.4） |
| WASM 在 DOM 密集场景不比 JS 快；Proxmox 实测 5 千行 568ms，瓶颈在 DOM | 实测 | **仍有效**，且是本重估的核心约束之一（§3.5、§4.1） |
| Leptos 作者宣布 light maintenance | 一手（issue #4707，本次已逐字复核） | **事实仍有效**，但含义需重新解释（§2.4） |
| Dioxus 团队被 acqui-hire | 一手 | **事实仍有效**，同样不构成否决 |

### 0.2 为什么之前的结论必须重审

前序研究的结论是「方案 D：Rust 拥有业务逻辑，TS/React 只做渲染」。这个结论的**四条理由里，第 1 条（组件库）被用户否定，第 3 条（维护风险）在用户的新标准下不成立**。剩下的第 2 条（WASM 无性能优势）和第 4 条（i18n/深色主题成熟度）仍然有效，但它们**只能排除"为了性能选 WASM"这个动机，不能排除"为了类型贯通和单语言选 Rust"这个动机**。

换句话说：**前序研究证明了"WASM 不是性能银弹"，但它没有被要求回答"框架本身的心智模型/自建组件成本/状态可预测性"三个问题**——而这正是用户现在问的。本次重估补的正是这三个。

### 0.2.1 本次重估推翻了自己最初的两个预设

诚实记录，因为这正是"不受既有结论影响"的意思：

1. **"39 个表格视图必须客户端渲染"是错的。** 逐视图推演后，**33/39 视图服务端渲染严格更简单**（§3.4.2）——因为这些表格的排序/筛选/分页本来就必须在服务端做（Loimi 自己的 cursor/watermark/gap 设计）。只有 6 个视图必须客户端渲染。**这个发现改变了推荐的形态**：不是"选一个 SPA 框架"，而是"选一个能同时做服务端渲染和 6 个岛的框架"。
2. **"WASM 框架比 JS 快"是错的。** 实测（§4.1）：leptos/dioxus/sycamore/yew 在 10k 行创建上**都慢于** solid/svelte；WASM 调 DOM 约比纯 JS 慢 3.3–3.5×。**性能不能作为选 Rust 的理由**——所以推荐必须建立在类型贯通与组件原语上。

### 0.3 一个必须先处理的前置冲突

`docs/ui/design-framework.md §7.1 F-11` 已经把这件事登记为**阻断级问题**：

> 三条要求互相拉扯：① `ADR-0002` 要求**全部**自有程序源码为 Rust，明确覆盖 UI；② R-120 要求"UI 功能不得因全 Rust 要求而删减"；③ 前序研究结论是"Rust-WASM 生态不足以独立支撑数据密集型后台，推荐 TS + React 承担 UI"……**在解出之前，任何"UI 用 X 实现"的结论都不具备前提。**

本文的处理方式：

- **本文不修改 ADR-0002**。ADR 是 accepted 决定，只能走 ADR 流程修订；
- **本文给出在 ADR-0002 成立时**（全 Rust，含 UI）**的最优解**，因为这是当前约束；
- **同时给出 ADR-0002 若不成立时**的次优解，并明确两者的代价差（§5.2、§6）；
- 本文的推荐**不依赖**"放宽 ADR-0002"这个假设。

**本文对 F-11 的实质推进**：F-11 卡在"必须先证明 UI 功能在 Rust 下不删减"。§5.1 的岛屿架构给出一条新路径——**33 个视图是纯 Rust 服务端代码（不进 WASM、无 hydration），只有 6 个视图需要 WASM**。这把"证明整个 UI 能在 WASM 下成立"降级为"证明 6 个岛能在 WASM 下成立"，**大幅缩小了需要证明的范围**。这是本文最有实用价值的贡献。

---

## 1. 评估维度（不含组件库成熟度）

按用户要求，只保留"简单有效"的判断项。每条给出**判定方法**，不引用 star 数、下载量、大厂背书。

| # | 维度 | 判定方法 | 为什么它重要（Loimi 特有） |
| --- | --- | --- | --- |
| D1 | **响应式模型** | 读官方教程，数核心概念；看更新传播路径是"表达式级 / 组件级 / 编译时更新函数" | 39 视图、万行级数据；如果组件级重渲染，则每次状态更新都要回答"这次会不会卡" |
| D2 | **可预测性** | 找官方是否**承认并给出**"读错位置 / 意外重渲染"的诊断工具；看是否有专门的 `COMMON_BUGS`/diagnostics 章节 | 用户第 1 问：改 A 会不会连带 B 重渲染。**有工具报告错误 = 可预测性可被验证**；只有文档警告 = 靠人记 |
| D3 | **数据流** | 单向/双向/signal；大数据集的组织方式（整表 signal vs 每行/每字段 signal） | 用户第 2 问。千行表格 + 实时流最容易写出"状态不一致" |
| D4 | **类型安全 / 与 Rust 契约** | 是否原生共享 Rust 类型；跨语言时的生成工具链质量 | ADR-0002 下这是 Rust 侧最大优势；跨语言则是最大摩擦点 |
| D5 | **构建与运行时简洁性** | 构建步骤数；是否需要非 cargo 二进制；产物大小；调试体验（panic 栈 vs 源码断点） | Loimi 是运维台，部署在网关设备上，产物大小和构建可重现性有实际意义 |
| D6 | **性能模型** | 更新粒度；是否 O(n) 全表重算；虚拟滚动是否是框架原语 | 不是跑分，是"10k 行 + 200 行/秒"下的行为 |
| D7 | **自建组件库的便利性** | 框架原语清单：组合、状态、生命周期、ref、portal、context、ARIA 属性、样式隔离；**实现一个带 ARIA 的虚拟滚动表格需要多少框架外代码** | 用户第 6 问，也是本次选型的**主战场** |
| D8 | **与 Rust 的关系** | 是否必须 WASM；混合方案怎么写；Rust→前端类型的工具链 | ADR-0002 |

**明确不采用的评估项**（按用户指示）：star 数、GitHub 排名、下载量、"某大厂在用"、融资/赞助规模、社区活跃度热度。这些只在一处保留：**"最近是否有提交"作为维护事实**（§2.4），且不作为否决理由。

---

## 2. 候选框架全景

### 2.1 总表

响应式模型一列是**框架的传播单位**，这是 D1/D2/D6 的根源。

| 框架 | 响应式模型（传播单位） | 心智模型核心概念数 | 自建组件成本（ARIA 表格视角） | Rust 衔接 |
| --- | --- | --- | --- | --- |
| **Leptos 0.8/0.9** | signal 图，推-拉；**表达式级**更新 | 4 条规则 + 12 概念（书中 Part 1 共 30 章） | **最低的一档**：`NodeRef`/`on_cleanup`/`Portal`/`context`/typed events/**原生 `aria_*` builder 方法**全有；虚拟滚动需自建（~150 行） | **原生**。`reactive_stores` 支持字段级 |
| **Sycamore 0.9/0.10** | signal 图，**eager** 推；表达式级 | 9 个命名概念（书不完整，reactive-graph 章节是 stub） | 低-中：原语齐（`Portal`/context/`NodeRef`/属性透传/SSR）；**缺诊断工具链**，且 `Keyed` diff 会 clone 整个 Vec | 原生 |
| **Dominator** | 底层 DOM 构建器，几乎无响应式抽象 | 少，但需要自己搭所有东西 | 高：它是"原语的原语"，等于自己写框架层 | 原生 |
| **Kobold** | **无 signal**：`stateful` 全子树重跑 + 逐表达式 by-value diff | 11 概念，一半是 diff 控制宏 | **最高**：无 context、无 portal、无 router、无 keyed list（未合并分支）；MPL-2.0 文件级 copyleft | 原生 |
| **Silkenweb** | `futures-signals` 真 signal 图；**动画帧批处理** | ~6–7 框架概念 + 一个外部教程 | 中：slot-based signal 挂载很精确；无 portal、无 context；虚拟滚动需自建 | 原生 |
| **MoonZoon** | `futures-signals`（经 `zoon` 包装）；signal-slot | 11 概念，但真实成本是 Rust 编码的 CSS 词汇表 + 能力 trait 矩阵 | 高：**从未在 crates.io 发布**；无 HTML/CSS（用 `.s(Width::exact(45))`）；全局 CSS 注入、类名易冲突；无 ARIA 层 | 原生 |
| **Yew 0.23** | 类 React VDOM；组件重渲染 + diff | 中等 | 中（生态里 `pwt` 已证明能做，但那是 5,395 行的外部库） | 原生 |
| **Dioxus 0.7/0.8** | signal over VDOM；组件重渲染 | 中等 | 中；官方组件无 Table | 原生 |
| **Solid 2.0** | signal 图，**表达式级**，组件只跑一次 | 少（2.0 删了 `createResource`/`batch`/`startTransition`/`on`/`produce`/`createComputed`/`createMutable`） | **最低的一档**：`createStore`+`createProjection`+`Repeat`（官方明确"用于表格/网格/日志"）、`Portal`、`createContext`、refs、诊断工具链；虚拟滚动需自建 | **跨语言**：`ts-rs`/`specta`/`schemars` 生成 TS 类型 |
| **Svelte 5** | rune（`$state` 代理）+ 编译器，**渲染副作用级** | 少 | 低-中：编译器自带 ~90 条 `a11y_*` 警告（**唯一有编译期 a11y 强制**的）；无内置 portal | 跨语言 |
| **Vue 3.5** | 代理 + **VDOM**，组件级重渲染 | 中 | 中；Vapor 模式**未稳定**（3.6.0-rc） | 跨语言 |
| **React 19.3** | 组件重渲染 + VDOM diff，**必须**靠编译器/记忆化 | 中-高（编译器 + memo 规则） | 低（生态最厚）但"意外重渲染"是**框架固有 bug 类** | 跨语言（`ts-rs` 最直接就位） |
| **Angular 22** | signal + zoneless 变更检测，**视图级** | 高（DI/RxJS/模板语法） | 中-高；`@angular/aria` 已发布 | 跨语言 |
| **Qwik 2** | 可恢复性；组件级失效 | 高（`$` 边界、序列化纪律） | 中；2.0 **未稳定**（rc.5） | 跨语言 |
| **HTMX 2.0.11** | 无客户端响应式；服务端返回 HTML 片段 | **最低** | **不适用**：没有组件概念，只有 HTML 片段；交互复杂度是上限 | 服务端任意语言，含 Rust |
| **Datastar 1.0.5** | 超媒体 + 全局 signal；服务端 patch 元素/signal | 低（`data-*` 属性） | 中：需要服务端拼 HTML；ARIA 需手写（官方明说"留给你"） | **有官方 Rust SDK**（`datastar` 0.4.3） |

### 2.2 坐标：这张表读完应该记住什么

1. **"表达式级更新"只有两族**：Rust 侧的 Leptos/Sycamore/Silkenweb，JS 侧的 Solid/Svelte。它们**不需要**回答"这次更新会不会重渲染整张表"——因为不存在"重渲染"这个动作。
2. **"组件级更新"是 React/Yew/Dioxus/Vue/Angular/Qwik 的共同点**，差异只在有没有编译器帮忙记忆化。这类框架下，"改 A 会不会连带 B"**永远**是真实问题。
3. **超媒体不是同一维度的东西**：它把状态放到服务端，用"重新渲染 HTML 片段"取代"客户端状态更新"。它的上限由交互复杂度决定，不是由性能决定（§3.4）。
4. **2025–2026 没有出现能取代上述任何一档的新 Rust 框架**（见 §3.6）。这是"不要因为没人用就排除"这条的**诚实回答**：候选不是被流行度排除的，是被**自身状态**排除的——要么从未发布，要么缺关键原语，要么 15 个月无提交。

### 2.3 关于"前卫激进"的诚实说明

用户要求"要前卫激进，不要一味求稳"。本次调研对**每个候选都做了同样的前卫性审查**，结论是：

- **真正前卫且可用的只有一档：细粒度响应式的两家（Leptos / Solid）**。它们的"前卫"不是营销词，是**架构上比 VDOM 年轻一代**：组件只跑一次、无 diff、更新粒度到表达式。这是 2026 年已经稳定落地的新范式，不是实验。
- **最前卫的候选恰好不能选**：Vue Vapor（3.6-rc，未稳定）、Qwik 2（rc.5，未稳定）、MoonZoon（从未发布、15 个月无提交）、`euv`（0.56.0，两天发四个版本，且是原生渲染不是 Web）、Ripple（0.6.1，pre-1.0）。**"前卫"与"能交付"在这几个上是互斥的**，这不是保守，是事实。
- **本文没有把"稳定"当作否决理由**：Leptos 被官方宣布"轻维护"，本文仍推荐它——因为**轻维护 ≠ 不能用**（§5.1 条件 4 给出了具体应对）。相反，Svelte/React/Vue 都"稳定"，但它们在 Loimi 的核心维度上并不更优。
- **本文唯一真正"求稳"的地方是 pin 版本与 spike 前置**，那是工程纪律，不是选型保守。

---

## 3. 深度对比

### 3.1 细粒度响应式系（Solid / Leptos / Sycamore / Dominator / Silkenweb / Kobold）

#### 3.1.1 共同点（这一族真正的价值）

**组件函数只运行一次**。Leptos 官方书：

> "Your component function is a setup function, not a render function: it only runs once." — https://book.leptos.dev/reactivity/interlude_functions.html

> "in fine-grained reactive frameworks like SolidJS, Sycamore, or Leptos, *you* define the functions that rerun" — 同上

Solid 官方文档：

> "Solid does not re-run components. It runs each component once, records which reactive values each expression reads, and re-runs only those expressions when the values they read change." — https://docs.solidjs.com/concepts/reactivity

**这意味着 D2（可预测性）在这一族里是"结构性的"而非"纪律性的"**：一棵视图树里没有一个可以被重新执行的"组件"，所以"整块意外重渲染"在物理上不可能发生。

#### 3.1.2 但"可预测"不等于"不会写错"——这是本节的要害

三族的实际风险**不同**，必须分开说：

| 框架 | 结构性风险 | 官方是否提供检测 |
| --- | --- | --- |
| **Leptos** | ① 值 vs 闭包：传值进去就冻结（不会更新），传闭包才响应；② 依赖是**读时隐式追踪**，读在错误的作用域里就是静默不订阅；③ signal 永远通知（即使值没变），`Memo` 才做相等性去重；④ 从 effect 写 signal 会"ping-pong" | **部分**。debug 模式对"不在追踪上下文中 Track"发警告，并提供 `untrack`/`diagnostics` 模块抑制误报；仓库里有 `docs/COMMON_BUGS.md` |
| **Solid 2.0** | ① **不能解构 props**：解构会把 getter 变成静态值，静默失效；② 大数组必须走 `createProjection`，否则每个行消费者订阅整个数组；③ 读后立即写读回会拿到旧值（微任务批量） | **强**。dev build 有稳定的诊断码 + 源码位置 + 修复建议：`STRICT_READ_UNTRACKED`、`HUGE_FAN_OUT`、`UNSTABLE_LIST_IDENTITY`、`UNTRACKED_ASYNC_HANDLER` 等，并附带 `skills/reactivity-diagnostics/SKILL.md` 修复指南 — https://docs.solidjs.com/guides/debugging-reactivity |
| **Sycamore** | ① eager 传播，写即通知；② 列表嵌套 signal 会泄漏（scope 不释放）；③ 传播语义的官方章节是 **stub** | **中**。0.10 加了"在组件根 reactively 读 signal 就警告"（PR #852）和 strict mode |
| **Kobold** | **没有 signal**。`stateful` 全子树重跑，靠逐表达式 by-value diff 收敛。开发者**看不到依赖图**，因为不存在 | **无**。作者本人 2024-04-07 放弃 signal 尝试："no matter how much I try using signals or tracking collections it is always either less ergonomic and/or more opinionated and intrusive than I'd like." — https://github.com/maciejhirsz/kobold/pull/70 |

**结论（D2）**：细粒度这一族里，**Solid 2.0 的可预测性工具链最强，Leptos 次之，Sycamore 再次，Kobold 不适用**。但三者的"结构性风险"性质相同：**错误是"该更新却没更新"（静默），不是"过度更新"**。这正好是运维台的致命方向——表格里一个单元格显示旧值，比整表闪一下严重得多。

#### 3.1.3 Leptos 的具体能力（对应 D7，这是它最强的一项）

Leptos 0.8.23 的 prelude 里，自建带 ARIA 的表格需要的原语**全部是一等公民**（均来自 https://docs.rs/leptos/latest/leptos/prelude/index.html 的实际条目）：

| 需要 | Leptos API |
| --- | --- |
| 生命周期/清理 | `on_cleanup`、`Owner` |
| DOM ref | `NodeRef<T>`、`node_ref` attribute |
| 类型化事件 | `leptos::ev`（`ev::click`、`ev::keydown`，零尺寸 descriptor） |
| 动态属性/类 | `class:name=bool`、`style:prop`、`prop:value`、`{..spread}` |
| **ARIA** | **`AriaAttributes` trait + `aria_label`/`aria_rowcount`/`aria_colcount`/`aria_activedescendant` 等 builder 方法**；`aria.rs` 在 `tachys` 里是独立模块 |
| portal | `<Portal mount use_shadow>` |
| context | `provide_context`/`use_context`/`<Provider>` |
| 属性透传 | `AttributeInterceptor`（把 `<MyComp class="x"/>` 的 attrs 转到内部元素——组件库必需） |
| 插槽 | `#[slot] struct Then { children: ChildrenFn }` |
| 嵌套状态 | `reactive_stores`（`#[derive(Store)]`，字段级通知；0.4.4/0.5.0-rc2, 2026-12-04） |

**这是"自建组件库"这个要求下最完整的原语集**，且没有任何一项要依赖第三方组件库。ARIA 是**框架自带**的，不是"自己拼 attribute 字符串"。

#### 3.1.4 Solid 2.0 的具体能力

Solid 2.0.4（2026-11-25）是本次重估发现的**最大变量**：前序研究（2026-12-05 早于 2.0 发布两周）完全没有覆盖它。

- 组件只跑一次，无 VDOM；2.0 **删除**了 `createResource`/`batch`/`startTransition`/`on`/`produce`/`createComputed`/`createMutable`——官方说法是"Everything Solid 2.0 removes is something you had to learn"（https://www.solidjs.com/blog/solid-2-0-the-long-hold）。
- **`createStore` + `Repeat` + `createProjection` 恰好是万行表格的正确工具**，且官方直接点名了这个场景：
  > "A `Repeat` row shows whatever is at its index, so it fits **logs, tables, and grids** over store data."
  > "When the derived list is large and read by several consumers, `createProjection` produces a store-shaped result instead of an array, so readers of individual rows do not subscribe to the whole list" — https://docs.solidjs.com/guides/lists
- **编译器换成了 Rust/OXC**（官方 RC 博文，2026-08-13）：fixture 语料 440ms→19ms（23×）、129KB 模块 545ms→9.4ms（58×）、1MB 模块 24,975ms→70ms（355×）。

**但 Solid 是跨语言的**：它不解决 D4/D8（与 Rust 的类型贯通），只解决 D1/D2/D3/D6/D7。

#### 3.1.5 Sycamore / Dominator / Silkenweb / Kobold

- **Sycamore**：模型干净（signal 图 + `Keyed`/`Indexed`），维护正常（0.9.4 于 2026-10-06，0.10.0-beta.1 于 2026-11-09）。**原语其实是齐的**：`Portal`、`provide_context`、`create_node_ref`、`#[component(extend_element!(...))]` 属性透传、SSR + `hydrate` 都有。它的短板在别处：① **传播语义的官方章节是 stub**（"Note: This page is currently a stub. Help us write it!"）；② 无 Leptos `COMMON_BUGS` / Solid diagnostics 那样的诊断工具链；③ `Keyed`/`Indexed` 每次 diff 会 `get_clone()` 整个 `Vec`（O(n)/次更新）。**它比 Leptos/Solid 少的是"可预测性的可验证性"，不是原语。**
- **Dominator**：极简 DOM 构建器。**它不提供响应式**，选它等于自己设计响应式层——与用户"简单有效"的要求直接冲突（简单的是它自身，复杂的是你要补的东西）。
- **Silkenweb**：`futures-signals` 真 signal 图 + 动画帧批处理，设计上很干净；但它的响应式来自外部 crate（`futures-signals`），框架本身要求你"先去看那个 crate 的教程"。最后人工提交 2026-04-23，无 release 自 2025-05-24。
- **Kobold**：**决策相关事实是"它没有 signal"**——2026 年一个 Rust UI 框架显式拒绝 signal，且作者已放弃该方向。无 context、无 portal、无 router（`kobold_router` 不在 crates.io）、无 keyed list（只在未合并分支）。**不适合 39 视图的运维台**，理由不是"没人用"，是**它缺 4 项第一周就要用的原语**。

### 3.2 虚拟 DOM 系（React / Yew / Dioxus / Vue）

#### 3.2.1 这一族的根本问题：重渲染是真实类别

React 19.3 的组件级重渲染意味着：**"改 A 导致 B 重渲染"是框架语义的一部分，不是 bug**。缓解手段是 `memo`/`useMemo`/`useCallback` 或 React Compiler——也就是说，**性能正确性依赖开发者正确使用一组记忆化 API**。

这与用户第 1 问直接冲突：「状态更新时，用户能否在脑中预测哪些部分会重渲染？」——在 VDOM 系里答案是"**不能，除非你同时推理记忆化边界**"。

**但必须公平**：React Compiler 1.0.0 自 2025-10-07 稳定，19.3 已包含它；Vue 3.5 的依赖追踪比 React 细（组件级 + 响应式依赖），实际"意外重渲染"比 React 少。所以这一族不是"不可用"，而是**它的可预测性是"靠纪律换来的"，而细粒度系的可预测性是"结构给的"**。

#### 3.2.2 Yew / Dioxus（Rust 侧 VDOM）

- **Yew 0.23.0**（2026-03-10）：唯一有**同形态生产验证**的 Rust 栈——Proxmox PDM 用 Yew + `pwt` 全线出货。`pwt` 的 `DataTable` 是 **5,395 行 / 15 文件**，虚拟化在 >30 行时自动开启，`role="grid"` + `aria-rowcount`（全量过滤后长度）+ `aria-rowindex`（绝对索引）——见 §4.3。
- **Dioxus 0.7.10**（stable）/ 0.8.0-alpha.4（2026-11-27）：signal over VDOM；官方组件目录无 Table。

**结论**：Yew/Dioxus 不是"差"，是它们在**同一份工作**（自建 ARIA 表格）上，既没有 Rust 侧最优的原语（不如 Leptos），又没有跨语言侧的生态（不如 Solid/React）。**它们同时失去两边的优势**。

### 3.3 编译时系（Svelte 5 / Vue Vapor）

- **Svelte 5.60.2**（2026-12-04）：runes（`$state` 代理）+ 编译器。**唯一的编译期 a11y 强制**（~90 条 `a11y_*` 警告）——在"必须自建 ARIA 组件库"这个前提下，这是**被低估的优点**：编译器会在你写错 ARIA 时报警，而不是等审计。
- **但 Svelte 有两个 Loimi 相关的硬伤**：① 无 TS `enum`（生成类型要用 union）；② 无内置 portal；③ 大列表要用 `$state.raw` + 整体重赋值，没有"每行独立订阅"的原语（Solid 有 `createProjection`）。
- **Vue Vapor 未稳定**（3.6.0-rc.18，2026-12-04；RC since 2026-07-18）。**按"前卫激进"这条，Vapor 是唯一一个"想激进但不该选"的**——因为它在 2026-12 仍是 RC，而 Loimi 要的是"简单有效"，不是"赌 RC 按时稳定"。

### 3.4 超媒体系（HTMX / Datastar）

#### 3.4.1 这一族的模型

**HTMX**：npm 上有**两条线**——`latest` 是 **2.0.11**（2026-09-22），`next` 是 **4.0.2**（2026-11-18）。**v4 已发布但不在 `latest` 标签下**，所以"HTMX 是哪个版本"取决于问哪个 tag。v2 是 0BSD、零依赖；服务端返回 HTML 片段，`hx-*` 属性指定往哪贴。**无客户端响应式、无构建步骤、无 npm**。

**Datastar**：GitHub release **v1.0.5**（2026-11-24）；前端 bundle 12.52 KiB；**有官方 Rust SDK** `datastar` 0.4.3（2026-11-27）。**注意一个分发陷阱**：npm 上的 `datastar` 包（5.0.0, 2026-01-26）是 **GoDaddy 的另一个无关项目**；本框架的 npm 包是 `@starfederation/datastar`，且其 `latest` 停在 **1.0.0-beta.11（2025-03-30）**。也就是说**用 npm 判断这个框架的成熟度会得到完全错误的结论**——它成熟度应看 GitHub release 和 Rust SDK，不是 npm。这一点直接印证了"不要被流行度和分发指标带偏"。

Datastar 比 HTMX 多一层——**服务端可以 patch 元素，也可以 patch 全局 signal**，通过 SSE 推送。它的官方"道"（Tao）非常明确：

> "Most state should live in the backend."
> "Use Signals Sparingly — Overusing signals typically indicates trying to manage state on the frontend."
> "In Morph We Trust — ... This allows you to send down large chunks of the DOM tree ... rather than trying to manage fine-grained updates yourself."
> "Accessibility — Datastar stays out of your way and leaves accessibility to you."
> — 全部来自 https://data-star.dev/guide/the_tao_of_datastar

#### 3.4.2 对 Loimi 的裁决：**33/39 视图超媒体更简单——这是本文最重要的发现之一**

本重估把 39 个视图逐个做了超媒体可行性判定（完整表见 `.scratch/ui-frame/hyper.md §9`，含每行的数据量级与理由）。**结论出乎前序研究的意料**：

| 判定 | 数量 | 视图 |
| --- | ---: | --- |
| **H — 超媒体优先，无需客户端框架** | **29** | V-01…V-09、V-11、V-13…V-22、V-27、V-29…V-31、V-35…V-38 |
| **H+ — 超媒体 + 一个小型命名 island** | **4** | V-04（上传进度）、V-12（拖拽排序；WCAG 2.5.7 本来就要求非拖拽替代）、V-23（同 V-12）、V-34（回放播放器） |
| **C — 客户端渲染 island（超媒体外壳 + 岛）** | **6** | V-24、V-26（万行实时）、V-28（依赖图）、V-32（百万点图表）、V-33（无界流）、V-39（编辑器） |
| **X — 不可行** | **0** | — |

**为什么"高密度表格"没有否决超媒体**：因为**这些表格的数据量级和服务端排序/分页本来就必须在服务端做**。V-09 是千行租约，V-10 是万行但按交互累积，V-17 是"当前投影 + gap 横幅"而不是逐行追加。服务端分页 + 游标（cursor）本来就是 Loimi 自己的设计（`diagnostics design §3` 的 `query/watch(selection, cursor)`、watermark、gap），**不是超媒体强加的**。

**六个 C 视图的共性极其干净**：它们恰好是（a）无界/高速率数据、（b）图/画布渲染、（c）编辑器。这正是超媒体作者自己列出的"不适合"清单：

> "If your UI has many, dynamic interdependencies … Particularly difficult for hypermedia to handle is when these dependencies are dynamic. A good example of this is something like a spreadsheet"
> "If your UI state is updated extremely frequently … Putting a hypermedia network request in-between a mouse move and a UI update will not work well"
> — https://htmx.org/essays/when-to-use-hypermedia/

**一个必须记录的计数分歧**：另一份并行研究 `docs/research/hypermedia-routes.md` 给出 **34/5**（34 个可纯服务端渲染，5 个必须客户端化），与本表的 **33/6** 差一个视图。差异**恰好落在 V-39（制作工坊）**：它含代码/差异编辑器，本文判为必须客户端化（CodeMirror 级），对方判为可服务端渲染。**这个分歧不影响结论**——无论 33/6 还是 34/5，都是"绝大多数视图服务端渲染 + 少数命名清晰的岛"，而那正是岛屿架构的定义。**两个独立研究的收敛本身就是证据**：两条路径各自推导，得到同一个数量级。

**所以正确的结论是"超媒体外壳 + 六个岛"，而不是"超媒体不行"**。前序研究和我最初的判断都把"39 个表格视图"当成一个整体，这是错的——**33 个视图的服务端渲染严格更简单，因为它们本来就没有客户端状态需要同步**。

#### 3.4.5 一个对"WASM 长会话"的警告（证据较硬，但影响所有 WASM 方案）

这一条独立于超媒体，但对**任何** WASM 前端（Leptos/Sycamore/Dioxus/Yew）都成立，所以必须写在对比里：

- **W3C 规范事实**：WASM 线性内存"**can grow but never shrink**"，且"there are no APIs for releasing memory to the host"。
- **分配器层面**：Rust 的 `dlmalloc` 在 wasm 后端里 `can_release_part()` 返回 **`false`**（已核源码 `dlmalloc-rs/src/wasm.rs`）——即 `free()` 不把内存还给浏览器。
- **实测报告**：Leptos issue #4965 记录 50 行列表在约 1,000 次 re-key 后，**wasm 内存从 17 MB 涨到 51 MB**，一次 `set` 从 0.1 ms 涨到 **16.1 ms**。另有 #2514 报告到 2 GB。
- **后果**：OOM 会**abort 整个 tab**，不是抛个可捕获的异常。

**对 Loimi 的意义**：运维台是**长期开着**的页面（数小时到数天），且 V-17/V-24/V-26/V-33 是持续增量流。**这是 WASM 方案最实在的运维风险**，也是"33 个视图不进 WASM"这个岛屿收益的第二个理由（第一个是首屏体积）。缓解手段只有三条：① 尽量少让长生命周期数据留在 WASM；② 岛内对增量数据做**有界环形缓冲**；③ 提供"重载"入口。**这三条必须写进实现纪律，不能等出问题再说。**

**反过来说**：这也是为什么本文不把"WASM"当作卖点——它在这个场景里是**成本项**，需要主动管理。

#### 3.4.3 但超媒体有四个**明确的、有据可查的**代价

1. **"盲流"问题**（blind stream）：长连 SSE 视图通道不知道当前 tab 的筛选/排序/页码，盲目追加行会产生**静默错误的 UI**。有明确记录的实务结论："A stream process opens once, at page load. The SSE stream is one-way, so it can **never learn what the tab is looking at now** … Nothing errors. The UI is just quietly wrong."（https://repo.hex.pm/preview/dstar/0.3.2/usage-rules/live-collections.md）规则："if the view has a filter, a sort, or pages — nudge [reload]. Otherwise mutate rows." **这对 Loimi 是硬约束**，因为 V-17/V-33 正是"有 watermark 与 cursor 的增量"。
2. **焦点管理必须自己做**。实测：htmx 4 在 `innerHTML`/`outerHTML` swap 前保存焦点、**按 id 恢复**（无 id 则丢失）；**Datastar v1.0.5 的 bundle 里 `focus`/`activeElement`/`selectionStart` 出现 0 次——它没有任何焦点恢复机制**。这意味着 Datastar 路线下**焦点管理器是必须自己写的、非可选的**基础设施（`.scratch/ui-frame/hyper.md §7.2` 有逐行源码证据）。
3. **live region 也要自己建**。WCAG 2.2 4.1.3（AA）要求状态消息可被程序化确定；htmx 4 源码里 `aria-live`/`role="status"` 同样 0 次。**两种超媒体方案都不提供**。
4. **插件视图的注入面**。V-25 若让插件 HTML 进入宿主页面，则每个超媒体属性都变成注入面，`hx-ignore`/`data-ignore` 成为强制策略；若插件走 iframe，宿主干净但插件自带一切（含自己的 a11y）。**这是架构分叉，不是渲染问题**。

#### 3.4.4 一个必须澄清的误解

"超媒体不能做复杂 UI"是错的，"超媒体做 39 个视图都更简单"也是错的。准确说法是：**33 个视图服务端渲染更简单；6 个视图必须客户端渲染；4 个需要一个小岛**。这个分布本身就是 standard islands 架构，而它的**代价集中在六个视图**——恰好是排障时最关键的六个（V-24/V-26/V-33）。

### 3.5 可恢复性系（Qwik）

- **Qwik 2.0.0-rc.5**（2026-11-09），**2.0 未稳定**（官方 roadmap 仍写"2.0 stable — Next"）。
- 模型：`$` 边界 + 可序列化状态，从服务端序列化的图恢复，不重建组件树。首屏 benefit 真实存在。
- **对 Loimi 不适用**：① 未稳定；② 它的收益在"首屏 + 大量静态内容"，而 Loimi 是**登录后的运维台**——用户会长时间停留，首屏只发生一次。可恢复性解决的是"每次导航到新页面时重建成本"，但 39 个视图里**大部分是同一 shell 内的列表/详情切换**。
- **Rust 生态没有等价物**。这不是"需要追赶"的差距，而是**这个思路与 Loimi 的形态不匹配**。

### 3.6 2025–2026 新出现的框架（用户特别要求的方向）

用户要求"不要因为没人用就排除"，所以这一节**不看流行度**，只看三件事：**是否发布过**、**关键原语是否齐全**、**最近是否有提交**。检索方法：crates.io API 按 `q=wasm+ui` / `wasm+signals` / `reactive+wasm` / `rsx` / `sort=new` 检索，再逐个核对版本、repo、提交历史（不信任描述）。

| 候选 | 最新版本 / 日期 | 最近人工提交 | 裁决 |
| --- | --- | --- | --- |
| **Silex** | `0.1.0-beta.9`，2026-05-24 | 2026-08-28（docker 配置，在 `dev`；`main` 停 2026-05-25） | **实验性**。SolidJS 风格 signal + router + store + CSS。有中文优先文档（对 zh/en 是小加分）。**从未有稳定版，无生产证据** |
| **Hirola** | `0.4.0`，2023-12-28 | 2026-02-20（文档站样式；2026-11 的 `pushed_at` 全是 renovate 分支） | **事实停滞**。3 年无 release，2026 只有 1 次人工提交 |
| **euv** | `0.56.0`，2026-12-05（研究当天） | 活跃 | **不是 Web UI 框架**。原生渲染（"Zero WebView · Direct OS APIs · 13 targets"），WASM 只是其一。**方向不同，不在 Loimi 范围内**（且两天发 4 个版本 = 重度 pre-1.0 churn） |
| **threadloom** | `0.1.7`，2026-09-21 | — | **无法核实**。crates.io 元数据无 `repository`/`homepage`/`documentation`，找不到源码可审 |
| **castra-reactive / fusor-core / yawn-web / veloasm / halyard_router / aeon-web** | 0.1.x，2026-09 ~ 2026-12 | — | **过于早期**。单日或 alpha 发布，无可读文档 |
| **Ripple**（JS 侧新进者） | 0.6.1，2026-10-29 | 活跃 | **pre-1.0**。编译时 + `track()`，机制上确实新；但 0.6 不具备支撑 39 视图的可信度 |
| **Marko 6**（JS 侧） | 6.5.5，2026-12-04 | 活跃 | 机制上是编译时细粒度，**但 a11y 故事的证据很薄**，且非主流路线（用户前提允许，但无优势） |

**这一节最重要的结论是一句否定**：**2025–2026 没有出现能取代 Leptos/Solid/Sycamore 任何一档的新 Rust 框架**。而"没有出现"的原因是**可见的**：euv 走向原生渲染、Silex/Hirola 停在 pre-1.0 或停滞、其余连源码都难以核实。这不是"流行度低所以不选"，而是**这些候选本身不满足 D1/D2/D7**。

**同时也要说明另一面**：这条结论**不排除**未来出现更好的框架。Leptos 作者本人放弃 signal 尝试（Kobold PR #70）说明这个领域仍在试错。ADR 应保留"重新评估"的触发条件（见 §6.3 第 3 条建议）。

---

## 4. 针对 Loimi 场景的推演

### 4.1 千行表格 + 实时更新

**场景参数**（来自 `docs/ui/view-inventory.md`）：V-09 千行级、V-10 万行级、V-17 千行级/持续增量（有 watermark 与 cursor）、V-24 万行级/实时、V-26 万行级/实时、V-32 百万点级、V-33 无界流。

**第一步必须承认一个事实**：**这些数字的瓶颈不在框架**。本重估拿到了 `js-framework-benchmark` 的 **script/paint 分解**（官方 Chrome 158，逐 cell 中位数），它把这个判断量化了：

| 10k 行创建 | total | script | **paint** | script 占比 |
| --- | ---: | ---: | ---: | ---: |
| vanillajs（下限） | 205.4 | 14.8 | **184.3** | 7.2% |
| solid 1.9.3 | 220.8 | 22.1 | **191.9** | 10.0% |
| svelte 5.42 | 223.3 | 24.1 | **192.6** | 10.8% |
| leptos 0.7.0 | 261.9 | 58.5 | **197.0** | 22.3% |
| react 19.2 | 341.6 | 140.7 | **194.4** | 41.2% |
| blazor-wasm（参考） | 655.2 | 376.0 | **236.4** | 57.4% |

跨全部 213 个实现：**paint 最小 178.6 / 中位 193.8 / 最大 244.7 ms**。也就是说 **10k 行表格要付约 180–245ms 的浏览器绘制成本，与框架无关**；框架只控制 script 那一列。这坐实了"虚拟滚动是硬需求，与框架无关"——**不是框架快慢问题，是 10k 个 DOM 节点本身的问题**。

**第二步才是框架差异**。关键数字是**每行 script 成本**（因为虚拟表格只渲染 30–60 行）：

| 实现 | create1k script | create10k 摊到每 1k 行 | 比值 |
| --- | ---: | ---: | ---: |
| solid | 2.6 | 2.21 | 0.85× |
| leptos | 6.3 | 5.85 | 0.93× |
| sycamore | 5.9 | 5.47 | 0.93× |
| **react** | 6.3 | **14.07** | **2.23×** |

**只有 React 的每行成本随规模劣化 2.23×；细粒度系保持平坦（0.73–0.93×）**。这是"更新粒度"唯一有实测支撑的真实效应。

**必须同时承认的反向事实**（否则就是选择性引用）：
- 在小而频繁的更新上（partial update / select row），**所有现代框架的差距只有 2–5 ms，且 paint 占 80–90%**。细粒度 vs VDOM 的差别是**个位数毫秒**。
- 在 10k 行批量创建上，**Rust 框架不是最快的**：leptos 261.9 / dioxus 259.3 / sycamore 255.5 / yew 324.6，而 solid 220.8、svelte 223.3；`wasm-bindgen` 裸 DOM（223.9）几乎等于 JS 最好成绩。**WASM 的框架开销大于 JS 框架**，这与"WASM 更快"的直觉相反。
- 有实测（2021，Chrome 95/FF 94）显示 **WASM 调 DOM 比纯 JS 慢约 3.3–3.5×**（1,000,000 次 `append_and_remove`：Chrome JS 1039ms vs WASM 3432ms）。年代较早、比率可能改善，但方向明确：**WASM 的 DOM 操作要跨 JS 边界**。
- **CSP 是一个真实的运维台约束**：WASM 需要 CSP 里的 `'wasm-unsafe-eval'`（MDN 明确："If a page has a CSP header and 'wasm-unsafe-eval' isn't specified in the script-src directive, WebAssembly is blocked"）。`js-framework-benchmark` 给**所有** Rust/WASM 实现都挂了"doesn't pass strict CSP"注记（issue #1139）。这不是缺陷，是**需要在 ADR/部署文档里显式登记的一条策略决定**——对安全敏感的网关管理面尤其要写清楚。

**所以正确的结论不是"WASM 更快所以选 Rust"，也不是"WASM 更慢所以不选 Rust"**，而是：**性能不构成任何一方对另一方的否决理由**；选 Rust 的理由必须是 D4/D7（类型贯通 + 原语齐全），选 JS 的理由必须是生态与工具链。这与前序研究"性能需求是伪需求"的结论一致，本次只是把它量化了。

**第三步是架构差异**。真实差异在"一次增量更新要碰多少代码"：

| 框架族 | 200 行/秒追加时的更新路径 | 是否 O(n) |
| --- | --- | --- |
| **Solid 2.0** | store push → 每个 `Repeat` 行只读自己索引处的值 → 只更新变化的行；`createProjection` 保证行消费者不订阅整表 | 文档给出的就是 O(变化行) |
| **Leptos** | 写入 signal → 标 Dirty → `<For/>` 的 keyed diff（前后缀跳过 + `apply_diff`）→ 只 patch 变化的行 | **diff 本身 O(n)**；每行 signal 可做到 O(1) |
| **Sycamore** | `Keyed` 会 `get_clone()` 整个 `Vec` 再 diff | **O(n)**（子代理明确指出）；需 per-row signal 缓解 |
| **React** | 组件重渲染 → VDOM diff；虚拟化列表内必须 `useSyncExternalStore`（官方文档警告可能转为阻塞更新） | O(重渲染范围) |
| **Datastar/HTMX** | 服务端渲染变化的 HTML → 传输 → morph | O(变化行的 HTML) + 网络 |
| **Kobold** | 全子树重跑 + 逐表达式 diff | **O(全表)**；无 keyed |

**结论**：
- **只有 Solid 和 Leptos 有官方文档化的"每行/每字段独立订阅"路径**（Solid `createProjection`+`Repeat`；Leptos per-row `RwSignal` + `reactive_stores`）。这不是跑分差异，是**是否要自己在应用层发明这个机制**的差异。
- 虚拟滚动**所有候选都要自建**（除 Yew 生态的 `pwt` 例外，但那是外部库，且见 §4.3）。这一点不构成区分度，但必须计入工作量。

### 4.2 39 个视图的路由与组织

需求：两套导航树（A 运维 8 组 / B 模型 12+3），同一个 operation 地址在两套里相同，39 视图含列表态/详情态/编辑态/空态（`information-architecture.md`、`view-inventory.md`）。

| 框架 | 路由形态 | 39 视图的组织成本 |
| --- | --- | --- |
| Leptos | `leptos_router`（嵌套路由 + `<Routes/>` + `<A/>`） | 低。0.9 是独立 crate，API 稳定 |
| Solid | `@solidjs/router` 2.0.1（完全类型化 route/params/navigation）或 TanStack Router | 低。**类型化路由**对 39 个视图是实际收益 |
| React | React Router / TanStack Router | 低 |
| Sycamore | 有路由，但生态薄 | 中 |
| Kobold | **无已发布 router** | 高（要手写 `match` on pathname） |
| HTMX/Datastar | **用 `<a href>` 就行**（官方明确："Page navigation hasn't changed in 30 years"）。这是它**最简单**的一面 | 低——但这是"服务端路由"，不是"客户端路由" |
| Qwik | 有 | 中 |

**结论**：路由不是区分点，**除了 Kobold**。超媒体在路由上最简单，但代价见 §3.4。

### 4.3 自建组件库的可行性（含最贵组件的工作量）

#### 4.3.1 最贵组件是"带 ARIA 的虚拟滚动数据表格"——先量化它的真实成本

这是整个选型的**主战场**，也是唯一能区分"简单有效"与"看起来简单"的地方。

**W3C APG 对该组件的硬要求**（https://www.w3.org/WAI/ARIA/apg/patterns/grid/）：

- 角色：`grid` / `row` / `rowheader|columnheader|gridcell`，DOM 后代关系严格；
- **`aria-rowcount` 必须是总行数**（含表头），`aria-rowindex` **必须出现在每一行上、1-based、严格递增**：
  > "Missing or inconsistent values of `aria-rowindex` could have devastating effects on assistive technology behavior."
- 键盘：10 个导航键 + 6 个选择键 + `Ctrl+Space` 等；`Enter`/`F2`/`Escape` 的进入/退出网格导航；
- **规范自己承认虚拟化冲突**：APG 警告 `Ctrl+End` "may move focus to the last row in the **DOM** rather than the last available row in the back-end data"；
- **`aria-rownumber` 不存在**（ARIA 1.2 与 1.3 均 0 处）——这是一个常见误用，本文反而确认了"不存在"。

**真实实现的规模**（全部经本地 `wc -l` 实测，方法见 `topic2-aria-grid.md §3.0`）：

| 实现 | 行数 | 虚拟化 | 自带 ARIA |
| --- | ---: | --- | --- |
| AG Grid Community | **128,998** | 是（默认开） | 是 |
| MUI X Data Grid | **73,438** | 是 | 是 |
| **Proxmox `pwt` DataTable（Rust/Yew）** | **5,395** | 是（>30 行自动） | **是** |
| TanStack Table core | 24,748 | 否 | **0 处 ARIA** |
| TanStack Virtual core | 3,885 | 是 | **0 处 ARIA** |
| shadcn/ui table | **115** | 否 | 否 |

**三条必须读出来的结论**：

1. **"现成的 TanStack"不等于"现成的 ARIA 表格"**。TanStack 只给 `cell_getTabIndex` 一个 roving-tabindex helper，**24,748 行里 0 个 `aria-` 属性**。前序研究推荐 TanStack 时，ARIA 成本是被明确留给 Loimi 的。
2. **最成熟的 AG Grid 自己劝你关掉虚拟化**来让屏幕阅读器工作：
   > "screen readers assume all elements of the grid are loaded when the page is loaded"
   > 并建议 disable row+column virtualization 或改用分页。
   这意味着"虚拟化 + 完整 ARIA"是**业界公认未完全解决的问题**，不是某个框架的短板。
3. **5,395 行是"Rust + Yew 手写"的实测下限参考**。`pwt` 的 DataTable 有 `role="grid"` + `aria-rowcount`（全量过滤后长度）+ `aria-rowindex`（绝对索引），作者还在注释里怀疑 `aria-rowindex` 的浏览器支持。

#### 4.3.2 框架原语对比：实现这个组件需要什么

| 原语 | Leptos | Solid 2.0 | Sycamore | React | Svelte 5 | Datastar |
| --- | --- | --- | --- | --- | --- | --- |
| 组合 / children | `Children`/`ChildrenFn`/`#[slot]` | `children()`/`ParentProps` | `Children` | ✅ | ✅ | 无组件概念 |
| 状态 | `signal`/`RwSignal`/`reactive_stores` | `createSignal`/`createStore` | `MutSignal`/`Memo` | `useState` | `$state` | 全局 signal |
| 生命周期/清理 | `on_cleanup` | `onSettled`/`onCleanup` | `on_cleanup` | `useEffect` | `$effect` | 无 |
| DOM ref | `NodeRef` | `ref`/`applyRef` | `NodeHandle` | `useRef` | `bind:this` | 无（无 JS 层） |
| portal | `<Portal>` | `Portal`（`@solidjs/web`） | **`Portal`（真实组件）** | `createPortal` | **无** | 无 |
| context | `provide_context` | `createContext` | `provide_context` | `createContext` | `getContext` | 全局 signal 即全局 |
| **ARIA 属性** | **`AriaAttributes` trait（原生）** | `aria-*` attribute（原生） | 连字符属性一等公民（`aria-label="x"`） | `aria-*`（原生） | `aria-*`（原生）+ **编译期 a11y 警告** | `data-attr:aria-*` |
| 属性透传 | `AttributeInterceptor` | spread | `#[component(extend_element!(...))]` + `..attributes` | spread | `$props()` + spread | 无 |
| 每行独立订阅 | per-row `RwSignal` / `reactive_stores` | **`createProjection` + `Repeat`（官方点名表格）** | per-row `MutSignal` | 无（需外部 store） | 无原语 | 无 |
| 虚拟滚动 | 无（自建 ~150 行） | 无（自建；`Repeat` 就是为其设计的基础） | 无（自建） | 无（生态有） | 无（生态有） | 不适用 |
| IR 支持（表格语义） | ✅（`<table>` + hydration 有 `<tbody>` 坑，见 §4.3.3） | ✅ | ✅（有 SSR/hydrate） | ✅ | ✅ | ✅（纯 HTML 反而是优势） |

**读法**：Leptos 与 Solid 在这一栏**都满足全部原语需求**。Sycamore 也**满足全部原语**（含 `Portal`、context、属性透传、SSR），它的短板在别处（传播语义文档是 stub、无诊断工具链、diff 会 clone 整个 Vec）。Svelte 缺 portal 与每行订阅原语；React 缺"每行独立订阅"（要靠外部 store 库）；Datastar 根本没有组件层。

#### 4.3.3 Leptos 特有的一个坑（诚实记录）

Leptos 的 hydration 对 `<table>` 有已知问题：浏览器会自动插入 `<tbody>`，而视图树不知道。官方书专门把 `<table>` 列为例子：

> "A hydration error occurred while trying to hydrate an element ... The framework expected a text node, but found this instead: `<p></p>`" — https://book.leptos.dev/ssr/24_hydration_bugs.html

**这是推荐方案（§5.1）里最具体的风险**，必须两条路都写清：

- **CSR 模式下这个问题完全消失**（`trunk` + `--features csr`，无 hydration）。`cargo-leptos` 明确"client-side rendering mode not supported"，所以 CSR 是一个**需要主动选择**的、更简单的路径。
- **SSR + islands 模式下它真实存在**，而且 Loimi 恰恰是表格密集应用。缓解手段：① 让表格本身成为 island（island 边界内不做 hydration 对齐）；② 显式渲染 `<tbody>` 让视图树与浏览器解析一致；③ 若仍不稳，退回 CSR。

**本文的裁定**：先按 §5.1 的 spike (b) 验证；**一天内不稳定就退回 CSR-only**。这不是"看情况"，是有明确时限和退路的决策。

#### 4.3.4 工作量裁决

| 框架 | 带 ARIA 的虚拟滚动表格 | 依据 |
| --- | --- | --- |
| **Leptos** | 参考 `pwt` 的 5,395 行（含完整 ARIA grid）。**但其中 ARIA 部分是框架原生的**（`AriaAttributes` trait），虚拟化约 150 行，列管理/排序/筛选是被框架无关的业务代码 | 原语齐全度最高 |
| **Solid 2.0** | 结构上与 Leptos 同级；`Repeat`+`createProjection` 明确为表格/网格设计；**诊断工具会在写错时报警** | 原语齐全 + 诊断最强 |
| Sycamore | + portal 需自建（或用 `web-sys`）；诊断弱于上两者 | 中 |
| React | 组件层最省事（生态多），但**ARIA 仍需自己写**（TanStack 零 ARIA），且"每行独立订阅"要引外部 store | 中 |
| Yew | `pwt` 已证明可做，但依赖一个钉死 Yew 0.21 的外部库，或自己写 | 中高 |
| Datastar/HTMX | 虚拟滚动与"状态在服务端"直接冲突 | 高 |
| Kobold | 无 keyed list、无 context、无 portal | **不可行** |

### 4.4 与 Rust 后端的契约贯通

这是 ADR-0002 下 Rust 侧**最大且最直接**的优势，必须说清"优势有多大"而不是笼统说"类型安全"。

#### 4.4.1 Rust 全栈：类型在编译期共享，没有生成步骤

如果 UI 是 Rust WASM，则 UI 与后端**引用同一组 Rust 类型**（serde 的 wire 类型），跨语言边界不存在。代价：UI 与后端耦合到同一个 crate 图，UI 构建需要 `wasm32-unknown-unknown`。

#### 4.4.2 跨语言：`ts-rs` / `specta` / `schemars`（2026-12 版本已核实）

| crate | 稳定版 | 最近更新 | 说明 |
| --- | --- | --- | --- |
| `ts-rs` | **12.0.1** | 2026-01-31 | 每类型 derive，导出 `.ts`；**支持 serde 的 `rename`/`tag`/`content`/`untagged`/`flatten`/`skip`**。**唯一可用的跨语言路线**（见下） |
| `typeshare` | 1.0.5 | 2026-01-02（11 个月无提交） | **对 Loimi 不可用**：源码 `core/src/language/typescript.rs:130` 对 `u64`/`i64` **直接 panic**；`#[serde(flatten)]` 是硬错误 |
| `schemars` | 1.2.3 | 2026-10-12 | JSON Schema（多一步） |
| `utoipa` | 6.0.0 | 2026-09-22 | OpenAPI derive（多一步） |
| `specta` | 1.0.5（2.0 仍 rc.28） | 2026-11-05 | 最好的 TS 管线在 **pre-release**（`specta-typescript` 0.0.15） |

**`u64` 问题在每一条跨语言路线上都没解决到位**——这不是"选一个工具"的问题，是"选怎么承认它"的问题：

| 路线 | `u64` 行为 |
| --- | --- |
| `ts-rs` | 默认映射成 `bigint`（类型是对的，但 `JSON.parse` 产生 `number` → **运行时类型撒谎**）；只发 warning，不报错 |
| `typeshare` | **panic**（根本跑不过去） |
| `specta` | **拒绝导出** |
| 手写 JSON Schema | 声明 `number`，**超过 2^53 静默丢精度** |
| **Rust 全栈（islands/CSR）** | **精确**——同一个 `u64`，没有序列化边界 |

**这张表是 §5.1 推荐的最强单条证据**：网络网关的字节计数器、包计数、时间戳全是 `u64`，而**跨语言路线上"精确"这一档是空的**。`ts-rs` 的 `TS_RS_LARGE_INT=number` 只是把"撒谎"变成"有损"，不是修好。

**另一条**：Rust enum → TS discriminated union 是所有框架都能处理的；真正的摩擦是**禁止 `#[serde(untagged)]` 用在 wire 类型上**——untagged 生成的 union 没有判别字段，每个框架的类型收窄都退化为手写运行时守卫。

**另一条**：Rust enum → TS discriminated union 是所有框架都能处理的；真正的摩擦是**禁止 `#[serde(untagged)]` 用在 wire 类型上**——untagged 生成的 union 没有判别字段，每个框架的类型收窄都退化为手写运行时守卫。

#### 4.4.3 裁决（D4/D8）

- **Rust 全栈在"类型贯通"上是严格更优的**：零生成步骤、零撒谎风险、零 drift。这是 ADR-0002 下**唯一**的、可量化的、不可替代的优势。
- **跨语言方案的代价是可控的**（`ts-rs` 12.0.1 支持 serde 属性），但**需要两条明确的工程纪律**（`TS_RS_LARGE_INT`、禁 untagged），且这两条纪律不写就会出错。
- **因此 D4 强烈支持 Rust 侧候选**，但这只是"一条强证据"，不是"决定性证据"——因为用户的核心关切是心智模型与自建组件成本（D1/D2/D7），而 D4 只居其一。

---

## 5. 推荐

### 5.1 首选：**Leptos，SSR + islands 架构**（在 ADR-0002 有效时）

**推荐的不是"Leptos 做一个 SPA"，而是"用 Leptos 的 islands 模式实现 §3.4.2 那个 33/6 的分布"**。这是本文的核心判断，也是它与前序研究、与"通用 React SPA"最大的区别。

#### 为什么这个组合是"最简单"的

§3.4.2 的证据说：**33 个视图服务端渲染更简单，6 个视图必须客户端渲染**。问题于是变成：**用什么实现这 6 个岛？**

| 方案 | 33 个视图 | 6 个岛 | 系统数 | ADR-0002 |
| --- | --- | --- | ---: | --- |
| 纯超媒体（htmx/Datastar） | ✅ 最简单 | ❌ 必须另写 JS/TS 岛 | 2（Rust 模板 + JS 岛） | **岛违反** |
| 通用 SPA（React/Solid/Leptos-CSR） | ⚠️ 被迫把服务端状态搬到客户端 | ✅ | 1 | Solid/React 违反 |
| **Leptos SSR + islands** | ✅ 服务端渲染，**不进 WASM** | ✅ **同一框架的 `#[island]`** | **1** | **✅ 全 Rust** |
| 超媒体外壳 + Leptos 岛 | ✅ | ✅ | **2**（Askama/Maud + Leptos） | ✅ |

**Leptos islands 是唯一一个"一份框架、一种语言、同时拿到服务端渲染与客户端交互"的选项**，而且它对这个分布有官方设计说明：

> "Rather than being interactive by default and hydrating everything, the app is now plain HTML by default, and we need to opt into interactivity."
> "In regular hydration mode, your WASM binary size grows as a function of the size/complexity of your app. In islands mode, your WASM binary grows as a function of the **amount of interactivity** in your app. You can add as much non-interactive content as you want, outside islands, and it will not increase that binary size."
> — https://book.leptos.dev/islands.html

官方实测（同一页）：纯静态 **24 KB** WASM / 加一个岛 **166 KB** / 全量 hydration **355 KB**（未压缩）。**33 个视图不进 WASM，这正是岛屿架构的收益。**

#### 为什么是它，而不是"React+TanStack"或 Solid

**按"它比其他简单在什么地方"排序**：

1. **它让"全 Rust"从"合规妥协"变成"技术优势"**。这是唯一一个**同时**拿到"细粒度响应式（D1/D2/D6）"和"与 Rust 类型零成本贯通（D4/D8）"的选项。前序研究把 ADR-0002 当作要"改写"的负担；在用户的新前提下，**ADR-0002 反而是省掉一整层跨语言契约的资产**。
2. **自建组件库的原语最全（D7）**，且**ARIA 是框架自带的一等公民**。`AriaAttributes` trait 意味着写 `<div role="grid" aria-rowcount=...>` 不需要拼字符串；`AttributeInterceptor` 让组件库的属性透传不用手写；`#[slot]` 支持组合；`Portal`/`NodeRef`/`on_cleanup`/`provide_context` 全有。**这是"可以自建组件库"这个前提能被兑现的技术基础**——不是"理论上能写"，而是"每一项都有命名好的 API"。
3. **可预测性是结构性的，且框架承认并诊断错误（D2）**。组件只跑一次 → 不存在"整块意外重渲染"；官方 `COMMON_BUGS.md` + `diagnostics` 模块承认"读错位置会静默失效"并给出检测。**它没有假装自己没有坑**，这比声称"我们不会有问题"可信。
4. **每行独立订阅是原生能力**（per-row `RwSignal`、`reactive_stores` 字段级通知），正好对上 V-17/V-24/V-26/V-33 的实时增量需求。**不需要在应用层发明状态分发机制**。
5. **它同时支持两种渲染模式，且能在同一次构建里混用**：33 个视图走服务端渲染（零 WASM），6 个岛走客户端（`#[island]`）。这让我们**不必在"全 SPA"和"全超媒体"之间二选一**——而那正是本文发现的最有价值的事实。

#### 为什么不是 Solid 2.0（尽管它在纯框架维度最强）

Solid 2.0 在 **D1/D2/D3/D6/D7 上每一项都与 Leptos 同级或更强**，尤其是诊断工具链（稳定诊断码 + 源码位置 + 修复指南）和 `Repeat`/`createProjection` 的表格专向设计。**如果 ADR-0002 不成立且不需要岛屿架构，Solid 2.0 是最强的纯客户端框架**（见 §5.2）。

它落选**只有一个理由**：它不在 ADR-0002 之内——而岛屿架构"33 个视图零客户端代码"这个最大收益，Solid 拿不到（Solid 有 SSR，但需要 JS 运行时做 hydration，不是"零客户端代码"）。

#### 为什么不是 React+TanStack（即前序推荐）

前序推荐的四条理由，在本次标准下剩两条：**i18n 生态成熟**、**"意外重渲染"有成熟缓解**。但这两条**都不是用户的核心关切**，而 React 在两个核心关切上是最差的一档：
- **D2**："改 A 会不会连带 B 重渲染" 在 React 里是**框架固有 bug 类**，缓解手段是记忆化 API + 编译器，即"靠纪律"；
- **D7**：TanStack 提供 24,748 行、**0 个 ARIA 属性**的 headless 表格。所谓"现成"只是"现成的计算逻辑"，ARIA 仍要自己写。

**用用户的话说：前序推荐是"受已有实践影响"的典型**——它选的是生态最厚的，不是心智模型最简的。

#### 采纳条件（必须写进实施前置）

1. **ADR-0002 维持不变**。若被修订，则 §5.2 的 Solid 2.0 成为候选（但仍需与岛屿架构比较）。
2. **架构 = SSR + islands**，把 §3.4.2 的 33/6 分布当作**代码组织的第一原则**：33 个视图用普通 `#[component]`（只在服务端跑，零 WASM 成本），6 个用 `#[island]`。
3. **pin `leptos 0.8.23`**，不追 0.9-rc。0.9 有 signal trait 重命名（"you may need to dereference it (`foo=*signal`)"），在组件库自建阶段引入迁移成本不合理。
4. **接受 "轻维护" 的真实含义**：不是"死掉"，是**功能冻结 + 单人主导 + 仍在修 bug**（0.9.0-rc2 于 2026-12-04 发布，90 天内 100 次提交、16 位作者）。暴露面只在 reactive 核心 + `tachys` + router 三个 crate。姿态：**vendor 3–4 个实际用的 crate，预算 ~0.25 FTE 跟踪上游**。
5. **首次 spike 必须验证两件事（3–5 天）**：
   - (a) **带 ARIA 的虚拟滚动表格**：5,000 行 + `role="grid"` + `aria-rowcount`/`aria-rowindex` + roving tabindex，200 行/秒追加下测更新耗时与焦点保持；
   - (b) **`<table>` 的 hydration 路径**：Leptos 书明确把 `<table>`/`<tbody>` 列为 hydration 失配的典型例子。**如果 (b) 无法在一天内稳定，就退回 CSR-only**，不要在这里耗。
   - **第五轮追加说明（`browser-resident-architecture.md` §6.3 行 4）**：**目标 II（构建期预渲染 + 全静态 CSR）不受 hydration 风险影响**——CSR 目标下根本不存在水合，`<tbody>` 失配整类 bug 在目标 II 上不存在。因此 (b) 失败**不再等于"退回纯 CSR"这一定性**，而等于 **"目标 I 不可用、目标 II 可用"**：(b) 失败时默认目标从 SSR+islands 切到目标 II，而**不是**把整个形态 D 降级为退路。(a) 仍必须在两个目标下各验证一次（目标 II 下虚拟滚动跑在 WASM 里，内存纪律更严，见条件 8）。**注意这不降低 (b) 的必要性**：目标 I 是默认目标，(b) 失败意味着默认目标交付受阻，仍必须优先修；只是失败的后果从"方案降级"变成"目标切换"。
6. **CSR-only 是被明确允许的退路**：若 (b) 失败，改用 `trunk` + `--features csr` 做全客户端 SPA。代价是 33 个视图也进 WASM、失去岛屿的零客户端收益；收益是 **hydration 整类 bug 直接消失**（包括 `<tbody>` 坑）。**这是有界的备选，不是模糊的"看情况"。第五轮状态变更**：`browser-resident-architecture.md` §6.3 行 3 建议把本条从"退路"**升级为"正式第二目标"**（目标 II：构建期预渲染 + 全静态 CSR，由同一份组件树编出，`LocalPort` 生效）。**本轮按该建议落地了声明槽位**（`design-framework.md` `S-15.1` ② 的渲染目标集合、`view-inventory.md` 总表「渲染目标集合」列 39/39 为 `I+II`），但**"是否真的交付两个目标"仍是待人裁定项**（见 `docs/ui/integrate-round5.md` §9 人决策项第 1 条）。在本条被正式修订前，目标 II 的交付**按"已声明的目标"对待，不按"已承诺的交付"对待**。
7. **把 CSP 策略写进部署契约**。WASM 需要 `script-src 'wasm-unsafe-eval'`（MDN；不带这条时浏览器直接拒绝加载 WASM）。对网关管理面这是**必须显式登记**的一条：要么接受 `'wasm-unsafe-eval'`（比 `'unsafe-eval'` 窄，不允许 JS 的 `eval`），要么把管理面隔离在单独 origin。
8. **把 WASM 内存纪律写进实现规范**（§3.4.5）。WASM 线性内存只增不减、`dlmalloc` 的 wasm 后端 `can_release_part()` 返回 `false`、OOM 直接 abort tab。**三条硬性要求**：
   - 长生命周期数据尽量留在服务端（这正是岛屿架构的另一个收益）；
   - 岛内对流式数据使用**有界环形缓冲**，禁止无界 `Vec` 累积；
   - 提供显式的"重载界面"入口，并在 spike 里测**长时间运行的内存曲线**（建议：30 分钟、200 行/秒，记录 `performance.memory` 与 `WebAssembly.Memory.buffer.byteLength`）。
   - **第五轮加严（`browser-resident-architecture.md` §2.4、§7.3 行 1）**：纪律的**适用面从"6 个岛"扩到"目标 II 的全部 39 个视图"**——目标 II 下没有服务端，33 个原本不进 WASM 的视图全部进 WASM，内存暴露面按视图数放大。因此：
     1. **"长生命周期数据尽量留在服务端"在目标 II 下不成立**，必须替换为"**长生命周期数据尽量留在 WASM 线性内存之外**"（OPFS / IndexedDB / 文件），WASM 只持有当前视图所需的窗口；
     2. 上述三条纪律在目标 II 下**逐视图适用**，不是只适用 6 个岛；离线包读入（`LocalPort`）也必须按"只过页缓存"设计，不得把整包读进 WASM 堆；
     3. **硬禁令（新增，不可协商）：禁止用 memory VFS 承载持久数据**。理由是 `sqlite-wasm-rs` 的**默认 VFS 恰好是 memory**（docs.rs 页面原文 `[P]`），而 memory VFS 把数据库整个放在不可回收的 WASM 线性内存里——OOM 会 abort 整个运维台 tab。**必须用 OPFS-backed VFS（`opfs-sahpool` 优先，无需 COOP/COEP 且性能最高）**；VFS 选型必须在构建配置里显式写出，并作为**配置审计项**检查（判据：构建配置中不得出现 memory VFS 作为持久库的默认；运行时必须以 `sqlite3_vfs_find(<vfs 名>)` 校验 VFS 存在，空则退回 IndexedDB 快照而不是退回 memory）。这一条同时是 `design-framework.md` `S-15.7`⑤ 与 `offline-resilience.md` §4.2 的输入。

#### 必须承认的四个风险（不掩饰）

1. **islands 模式引入了 hydration 整类 bug**，而 Loimi 是表格密集的应用——`<tbody>` 正是官方点名的坑。这是推荐方案里**最具体的风险**，所以它被写成 spike 的 (b) 项和 CSR 退路。
2. **"33 个视图超媒体更简单"这个分类是推理，不是实测**。它锚定在数据量级和 htmx 自己的判据上（§3.4.2），但没有一个视图被真正实现过。**实现第一个月应重估这个分布**。
3. **WASM 内存不可回收是真实的长期运维风险**（§3.4.5）：Leptos #4965 实测 50 行列表在 ~1,000 次 re-key 后 17 MB → 51 MB，单次 `set` 0.1 ms → 16.1 ms；OOM abort 整个 tab。**这是推荐方案里"过一段时间才显现"的那种风险**，所以它被写成条件 8 的三条实现纪律。
4. **性能不能作为选 Rust 的正面理由**（§4.1）。推荐**完全建立在 D4/D7 上**。如果决策者认为"全 Rust"可放弃且不在乎零成本类型贯通，则**没有实测数字支持 Leptos 优于 Solid**——两者在 D1/D2/D6/D7 上同级。**这是一个架构偏好判断，不是实测结论。**

### 5.2 次选（两条，按适用条件分）

#### 5.2.A **Askama/Maud + Datastar 外壳 + Leptos 岛**——若不接受 Leptos islands 的 hydration 风险

这是 §3.4.2 那个 33/6 分布最"字面"的实现：**Rust 服务端模板渲染 33 个视图（Askama 适合 39 视图 × 2 locale 的继承），htmx/Datastar 负责局部替换，6 个视图各写一个 Leptos island**。

- **优点**：服务端模板是 Rust（满足 ADR-0002），无 WASM 主包，首屏只付 12–16 KB 的 htmx/Datastar；Askama 0.16.1 / Maud 0.27.0 都是编译期检查的；**没有 hydration 整类 bug**（这是它相对首选方案的最大优势）。
- **缺点**：**两套系统**（模板 + 岛屿框架），两套心智模型；Datastar 没有任何焦点管理（bundle 里 `focus` 出现 0 次），live region 也没有；"盲流"问题要自己解决；`datastar` 的 Pro 功能（`@intl`/`data-persist`）是付费且禁止 OSS 再分发。
- **为什么排在首选之后**：它多一个系统，而**岛屿架构的收益 Leptos 一个框架就能拿到**。只有在 spike (b) 证明 Leptos hydration 不可控、而又不想退回全 SPA 时，这条才优于首选。

#### 5.2.B **Solid 2.0 + Vite（TS 渲染层，Rust 后端）**——ADR-0002 若被修订

如果 Loimi 决定修订 ADR-0002（接受"渲染层可以不是 Rust"），**Solid 2.0 是首选**：

1. **它是"心智模型最简单"这一项的严格冠军**：组件只跑一次、无 VDOM、2.0 大幅削减 API 面（删掉 7 个原语）、`Repeat`/`createProjection` 直接为表格/网格设计；
2. **诊断工具链是全行业最强**（D2 的**可验证实现**）：稳定诊断码、源码位置、修复建议、agent 修复指南；`HUGE_FAN_OUT`（一次写波及 250+ 订阅者）、`UNSTABLE_LIST_IDENTITY` 直接对应 Loimi 的表格风险；
3. **运行时 12,255 B gzip**，比 Vue（43,819 B）/ Angular（31,829 B）小一个量级；编译器是 Rust/OXC，构建快；
4. **Rust→TS 契约成熟**（`ts-rs` 12.0.1，支持 serde 属性），代价是两条工程纪律（§4.4.2）。

**为什么 Solid 排在这里而不是更前**：它跨语言——要维护一层**会 drift 的类型契约**、一套前端工具链、以及 `TS_RS_LARGE_INT` / untagged enum 这类靠纪律守住的坑。且它拿不到"33 个视图零客户端代码"这个收益（Solid 有 SSR，但需要 JS 运行时）。

**JS 侧内部排序**：Solid 2.0 ≫ Svelte 5 > React 19.3 ≫ Vue 3.5 > Angular 22 > Qwik 2。
- **Svelte 5** 第二：编译期 a11y 警告（唯一一个）在大规模自建 ARIA 组件库时是真优势；但无 TS enum、无内置 portal、无每行订阅原语。
- **React 19.3** 第三：生态最厚，但在 D2 上是最差的一档。
- **Vue/Angular** 之后：前者 Vapor 未稳定，后者心智负担最大。
- **Qwik** 最后：2.0 未稳定，且可恢复性对登录后长期停留的运维台收益很低。

### 5.3 不推荐及其理由

| 候选 | 不推荐的理由（**不是**"没人用"） |
| --- | --- |
| **Kobold** | **缺 4 项第一周就要用的原语**：无 context、无 portal、无已发布 router、无 keyed list（只在未合并分支）。这不是生态问题，是**功能缺口**。另有 MPL-2.0 文件级 copyleft。 |
| **Dominator** | 它是 DOM 构建器，**不提供响应式**。选它=自己设计响应式层，与"简单有效"直接冲突。 |
| **Qwik 2** | 2.0 未稳定（rc.5）；可恢复性对登录后长期停留的运维台收益低；Rust 生态无等价物。 |
| **Vue 3.5 / Vapor** | Vapor **未稳定**（3.6.0-rc.18）；"前卫激进"不等于"赌 RC"。 |
| **HTMX / Datastar 作为*唯一*方案** | **不是"差"，恰恰相反**：33/39 视图超媒体更简单（§3.4.2）。但它**不足够**：6 个视图（V-24/V-26/V-28/V-32/V-33/V-39）必须客户端渲染，而这 6 个恰好是排障时最关键的。另有三项必须自建的基础设施：焦点管理（Datastar bundle 里 `focus` 出现 0 次）、live region（htmx 4 里 `aria-live` 出现 0 次）、"盲流"修正。**所以它是架构的一半，不是全部。** |
| **Dioxus** | 团队外移 + 官方组件无 Table + 体积/首屏是表里最差的一档。且它同时失去两边的优势：Rust 侧原语不如 Leptos，跨语言侧生态不如 Solid。 |
| **Yew** | 唯一优势是 `pwt` 的生产验证，但 `pwt` 钉死 Yew 0.21（落后两代）、不在 crates.io、主题在另一个仓库、面向 Proxmox 自己的 roadmap。**用 `pwt` = 接受 Proxmox 的发布节奏**；不用 `pwt` = 在 VDOM 上自建表格，比 Leptos 更费力。 |

**特别说明：不推荐 React+TanStack 不是因为 React 差**，而是因为：在"可以自建组件库"这个前提下，React 的两个核心短板（重渲染可预测性、ARIA 需自理）不再被"生态现成"抵消，而它的优势（生态厚、i18n 成熟）**不在用户的评估维度里**。

---

## 6. 与"全 Rust"要求的兼容性

### 6.1 首选方案（Leptos）如何满足 ADR-0002

**完全满足**，且不需要任何 reinterpretation：

| ADR-0002 要求 | Leptos 方案 |
| --- | --- |
| 全部自有源码 Rust（含 eBPF 和 UI） | UI 是 Rust。**服务端渲染的 33 个视图是纯 Rust 服务端代码（不进 WASM），6 个岛是 `wasm32-unknown-unknown`** |
| 不以 C/Go 或删功能作为退出方案 | 无 C/Go；不删功能。**岛屿架构反而保住了功能完整性**——六个必须客户端渲染的视图用 `#[island]` 实现，不是降级 |
| 追踪自有与生成代码、嵌入产物及其来源 | 产物是 WASM + 自动生成的 JS glue（`wasm-bindgen`）；**glue 是框架生成的，不是 Loimi 手写**——这一点需在 ADR 的构建审计里登记（见 6.3） |

### 6.2 与 `design-framework.md §7.1 F-11` 的关系

F-11 说"任何选型结论都不具备前提，直到解出 ①ADR-0002 是否可谈判 和 ②若不可谈判，须先证明 UI 功能不删减（含 collation、虚拟滚动 + ARIA 两项未验证点）"。

**本文对 F-11 的贡献**：

1. **虚拟滚动 + ARIA 这一项，本文给出了证据边界**：`pwt` 用 5,395 行在 Rust/Yew 上证明了**做得成**；AG Grid（128,998 行）用"建议关掉虚拟化"证明了**业界公认未完全解决**。所以这不是"Rust 不行"，是**"虚拟化 + 完整 ARIA 是普遍难题，Rust 侧有 5,395 行的存在性证明"**。
2. **但仍未解**：5,395 行是**行数**，不是**工时**；且 `pwt` 的作者自己怀疑 `aria-rowindex` 的浏览器支持。**本文明确不宣称 F-11 已闭合**，只把它从"未知是否有路径"推进到"有路径、有存在性证明、有可执行的最小 spike（§5.1 条件 5）"。
3. **collation / i18n** 不在本文范围（见 `docs/research/rust-i18n-collation.md`）。

### 6.3 必须由 ADR 流程单独裁决的四件事（本文不裁决）

1. **`wasm-bindgen` 生成的 JS glue 是否算"Loimi 自有源码"**。它不是 Loimi 手写，但它是构建产物的一部分，且必须在构建审计里登记。类比：C 编译器生成的汇编不算自有源码；但 `wasm-bindgen` 的 glue 更接近"运行时依赖"。**这需要 ADR 明确，不能由选型文档默认。**
2. **`cargo-leptos`/`trunk` 从网络下载的 `wasm-opt`（Binaryen）与 `sass` 二进制**是否可接受。这是构建工具依赖，不是产品依赖，但 ADR-0002 要求"单列外部库、系统和构建工具的依赖关系"。
3. **若最终选择 CSR-only 退路，是否需要 ADR 记录"不做岛屿/服务端渲染"这个决定**。本文认为需要（它影响首屏策略、WASM 体积与后续演进），但这属于 ADR 的权限。
4. **插件视图（V-25）的隔离方式**。ADR-0001 明确"不以强制沙箱为前提"，所以隔离必须是**结构性的**，不是承诺的。两条路：插件 HTML 进宿主页（每个超媒体/属性都成注入面）vs 插件走 iframe/独立文档（宿主干净，插件自带 a11y）。**这是 ADR 级别的架构分叉，选型文档不能默认。**

### 6.4 若 ADR-0002 被修订

则 §5.2 的 Solid 2.0 方案成立，代价是：
- 需要一层**会 drift** 的 Rust→TS 类型契约（`ts-rs` + 两条纪律）；
- 需要前端工具链（Vite/Node），以及"Loimi 程序源码全 Rust"这句话不再成立；
- **收益**：不再受 Leptos 单人维护影响；Solid 诊断工具更强；`Repeat` 更表格专向。
- **但它拿不到岛屿架构的最大收益**（33 个视图零客户端代码），而那个收益是本文 §3.4.2 的证据直接指向的。

**所以收益是"边际"的**：Leptos 与 Solid 在 D1/D2/D6/D7 上**同级**，差距远小于"单语言岛屿架构 vs 跨语言 SPA"的差距。修订 ADR 换来的边际收益，**不足以抵消失去"零成本类型贯通 + 33 视图零客户端代码"的损失**——这是本文推荐 Leptos 的核心判断。

---

## 参考文献

**W3C / 规范**
1. WAI-ARIA APG Grid Pattern — https://www.w3.org/WAI/ARIA/apg/patterns/grid/
2. APG Grid and Table Properties Practice — https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/

**Leptos**
3. Leptos Book — Reactivity and Functions — https://book.leptos.dev/reactivity/interlude_functions.html
4. Leptos Book — Working with Signals — https://book.leptos.dev/reactivity/working_with_signals.html
5. Leptos Book — A Basic Component — https://book.leptos.dev/view/01_basic_component.html
6. Leptos Book — Appendix: Reactive Graph — https://book.leptos.dev/appendix_reactive_graph.html
7. Leptos Book — Hydration Bugs — https://book.leptos.dev/ssr/24_hydration_bugs.html
8. Leptos Book — Islands — https://book.leptos.dev/islands.html
9. Leptos Book — Deploying CSR Apps — https://book.leptos.dev/deployment/csr.html
10. Leptos Book — No Macros: Builder Syntax — https://book.leptos.dev/view/builder.html
11. Leptos prelude API（`AriaAttributes`/`NodeRef`/`Portal`/`on_cleanup`/…） — https://docs.rs/leptos/latest/leptos/prelude/index.html
12. Leptos maintenance status（issue #4707, 2026-05-08） — https://github.com/leptos-rs/leptos/issues/4707
13. Leptos `COMMON_BUGS.md` — https://github.com/leptos-rs/leptos/blob/main/docs/COMMON_BUGS.md
14. Leptos compile-time issue #3489 — https://github.com/leptos-rs/leptos/issues/3489
15. Leptos 0.9.0-rc2 release — https://github.com/leptos-rs/leptos/releases/tag/v0.9.0-rc2
16. `reactive_stores` README — https://github.com/leptos-rs/leptos/blob/main/reactive_stores/README.md
17. `cargo-leptos` (CSR not supported) — https://github.com/leptos-rs/cargo-leptos

**Solid**
18. Solid 2.0 — The Long Hold（2026-11-16） — https://www.solidjs.com/blog/solid-2-0-the-long-hold
19. Solid 2.0 RC — The Big Reveal（2026-08-13，Rust/OXC 编译器） — https://www.solidjs.com/blog/solid-2-0-rc-the-big-reveal
20. Solid Reactivity — https://docs.solidjs.com/concepts/reactivity
21. Solid Stores — https://docs.solidjs.com/concepts/stores
22. Solid Lists（`Repeat`/表格/网格） — https://docs.solidjs.com/guides/lists
23. Solid Performance / Attribution — https://docs.solidjs.com/guides/performance
24. Solid Debugging Reactivity（诊断码） — https://docs.solidjs.com/guides/debugging-reactivity
25. Solid Custom Primitives — https://docs.solidjs.com/guides/custom-primitives
26. Solid Components and JSX — https://docs.solidjs.com/concepts/components-and-jsx
27. Solid Router — https://docs.solidjs.com/routing/solid-router
28. npm registry: `solid-js` dist-tags（2.0.4, 2026-11-25） — https://registry.npmjs.org/solid-js

**Sycamore / 其他 Rust 框架**
29. Sycamore contributing（eager 传播） — https://raw.githubusercontent.com/sycamore-rs/sycamore/main/docs/next/contributing.md
30. Sycamore reactive-graph（stub） — https://sycamore.dev/book/reference/reactive-graph
31. Sycamore rendering-lists（泄漏警告） — https://raw.githubusercontent.com/sycamore-rs/sycamore/main/docs/next/introduction/rendering-lists.md
32. Kobold README — https://raw.githubusercontent.com/maciejhirsz/kobold/master/README.md
33. Kobold PR #70（作者放弃 signal） — https://github.com/maciejhirsz/kobold/pull/70
34. Silkenweb signals — https://raw.githubusercontent.com/silkenweb/silkenweb/main/packages/book/src/signals.rs
35. crates.io API（leptos/sycamore/dominator/kobold/silkenweb/dioxus/yew/reactive_stores/datastar/maud/askama/axum） — https://crates.io/api/v1/crates/<name>

**超媒体 / 可恢复性**
36. Datastar Getting Started — https://data-star.dev/guide/getting_started
37. Datastar Reactive Signals — https://data-star.dev/guide/reactive_signals
38. Datastar Backend Requests — https://data-star.dev/guide/backend_requests
39. Datastar The Tao of Datastar — https://data-star.dev/guide/the_tao_of_datastar
40. Datastar SDKs（Rust SDK） — https://data-star.dev/reference/sdks
41. Datastar releases（v1.0.5, 2026-11-24） — https://github.com/starfederation/datastar/releases
42. htmx 官方文档 — https://htmx.org/docs/
43. htmx「何时用超媒体」 — https://htmx.org/essays/when-to-use-hypermedia/
44. htmx 10 tips for SSR/HDA apps（Tip 6 避免 modal / Tip 8 岛） — https://htmx.org/essays/10-tips-for-ssr-hda-apps/
45. htmx「does hypermedia scale」 — https://htmx.org/essays/does-hypermedia-scale/
46. htmx 4.0.0 release（v4 不在 `latest` 标签） — https://four.htmx.org/announcements/2026-08-28-htmx-4.0.0-is-released
47. htmx 焦点恢复源码（v4.0.2 `src/htmx.js`） — https://raw.githubusercontent.com/bigskysoftware/htmx/v4.0.2/src/htmx.js
48. htmx `hx-preserve` 的焦点限制 — https://htmx.org/attributes/hx-preserve/
49. htmx sortable 示例（拖拽需 island） — https://htmx.org/examples/sortable/
50. Qwik（2.0-rc.5） — https://qwik.dev/
51. Qwik/Leptos/Dioxus resumability 状态 — https://github.com/leptos-rs/leptos/issues/12、https://github.com/DioxusLabs/dioxus/issues/3062
52. Datastar「盲流」实务记录 — https://repo.hex.pm/preview/dstar/0.3.2/usage-rules/live-collections.md
53. Datastar 大规模表格实测（land-and-stream） — https://deufel.github.io/system-css/skills/land-and-stream.html
54. Phoenix LiveView streams（参考设计） — https://phoenix-live-view.hexdocs.pm/Phoenix.LiveView.html
55. Maud — https://maud.lambda.xyz/
56. Askama — https://docs.rs/askama/latest/askama/

**WCAG / 状态消息**
57. WCAG 2.2 4.1.3 Status Messages — https://www.w3.org/TR/WCAG22/#status-messages
58. ARIA22: role=status — https://www.w3.org/WAI/WCAG22/Techniques/aria/ARIA22
59. MDN `script-src`（`'wasm-unsafe-eval'`） — https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/script-src
60. js-framework-benchmark CSP 注记（issue #1139） — https://github.com/krausest/js-framework-benchmark/issues/1139

**类型契约**
61. `ts-rs` — https://docs.rs/ts-rs/latest/ts_rs/
62. `specta` — https://docs.rs/specta/latest/specta/
63. `schemars` — https://docs.rs/schemars/latest/schemars/
64. `utoipa` — https://docs.rs/utoipa/latest/utoipa/
65. `typeshare` — https://docs.rs/typeshare/latest/typeshare/

**无障碍实现规模（实测）**
66. AG Grid accessibility（建议关闭虚拟化） — https://www.ag-grid.com/javascript-data-grid/accessibility/
67. MUI X Data Grid accessibility — https://mui.com/x/react-data-grid/accessibility/
68. TanStack Table virtualization — https://tanstack.com/table/latest/docs/framework/react/guide/virtualization
69. Proxmox `proxmox-yew-widget-toolkit` DataTable（5,395 行实测） — https://github.com/proxmox/proxmox-yew-widget-toolkit

**Loimi 内部**
70. `docs/ui/view-inventory.md`（39 视图、数据量级）
71. `docs/ui/scope-inventory.md`（62 能力 ID、组件优先级 P0/P1/P2）
72. `docs/ui/design-framework.md`（113 条标准；§7.1 F-11 阻断问题）
73. `docs/ui/requirements-mined.md`（212 条约束）
74. `docs/ui/data-contract.md`（实体前缀、状态词表）
75. `docs/adr/0002-rust-source-and-reference-reuse.md`
76. `docs/adr/0001-trusted-plugin-model.md`（插件不以沙箱为前提）
77. `docs/research/rust-wasm-ui-landscape.md`、`docs/research/ui-tech-feasibility.md`（前序结论与实测）
78. `docs/research/rust-i18n-collation.md`（collation，本文未覆盖）

**证据留存**：本次研究的原始证据（逐字引用、行数实测、版本时间戳）保存在 `.scratch/ui-frame/`：

| 文件 | 内容 |
| --- | --- |
| `fg-rust.md`（134 KB） | 6 个 Rust 框架 × 8 问题，169 个 URL |
| `sycamore-dominator.md`、`small-frameworks.md`、`parts/leptos.md` | 分框架深挖 |
| `js-avant.md`（81 KB） | Solid/Svelte/Vue/React/Angular/Qwik/Ripple，63 个 URL |
| `hyper.md`（86 KB） | htmx/Datastar/Rust SSR/islands/resumability + **39 视图逐行可行性表（§9）** |
| `evidence.md`（50 KB） | 基准 script/paint 分解、ARIA 行数实测、维护事实、WASM 内存 |
| `topic2-aria-grid.md`（72 KB） | **58 条"已验证 vs 未验证"对照表** |
| `lead-notes.md` | 本文作者自己一手核实的版本与引文 |
