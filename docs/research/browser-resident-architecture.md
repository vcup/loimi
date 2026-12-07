# 浏览器端运行与存储架构研究

**研究日期**：2026-12-06
**研究对象**：一个架构可能性——让 Loimi 的 WebUI 完全运行在浏览器端、数据完全存储在浏览器端，同时不丢失 Leptos 同构设计的便利。
**上游依据**：[`ui-framework-selection.md`](./ui-framework-selection.md)（Leptos SSR + islands 已定，含 CSR-only 退路条款）、[`../ui/offline-resilience.md`](../ui/offline-resilience.md)（L0–L4 分级、壳/快照/渲染器、17 条 O 原则）、[`../ui/design-framework.md`](../ui/design-framework.md)（15 维度 128 标准、F-13 冲突）、[`../ui/view-inventory.md`](../ui/view-inventory.md)（39 视图与离线等级列）、[`../ui/data-contract.md`](../ui/data-contract.md)。

**证据等级**（沿用前序研究标记法）：`[P]` 一手已验证（本次实际抓取并读到原文：官方文档、crates.io/docs.rs API 文档、标准正文、厂商官方文档）· `[S]` 二手（专利公开页、第三方博客、检索摘要）· `[NV]` 未验证（明确说明未验证的是什么）· `[估]` 本文的工程量或数值估算，非实测。

**本文的边界**：只回答"这个架构可能性成立到什么程度、代价是什么、该怎么选"。不裁决任何既有标准是否合理；与已有标准冲突处登记为该标准的判据问题，不降级标准。不写实现代码，不设计像素。

> **整合状态（2026-12-06，第五轮）**：本文 §7.2 的六条与 §7.3 的三条已全部落地——`design-framework.md`：**F-13 拆为 F-13a / F-13b**、**S-15.1 追加渲染目标集合**、**新增 S-15.8（离线包自述五项）**、**S-15.7 加严（本地 SQLite 加密声明、导出包脱敏或加密二选一、清除逐项可验证）**、**新增 U-21（跨设备比较）**；`view-inventory.md`：总表追加**「渲染目标集合」列**（39/39 为 `I+II`）与**「离线包可见性」列**（是 27 / 部分 7 / 否 5）；`ui-framework-selection.md`：**条件 8 从"6 个岛"扩到目标 II 全部视图并追加"禁止 memory VFS 承载持久数据"硬禁令**、**条件 5(b) 追加"目标 II 不受 hydration 风险"说明**、条件 6 追加状态注记；`offline-resilience.md`：**§4.4 从"SW 缓存错配"扩到"构建期产物错配"**。**本文 §7.1 的结论被严格执行：L0–L4 分级与 39 个视图的等级值一个都未改动**（逐值核对见 `../ui/integrate-round5.md` §附 V-6）。本文正文未被改写。逐条记录见 [`../ui/integrate-round5.md`](../ui/integrate-round5.md)。

**本文自己执行过的验证**（区别于引用）：

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| `#[server]` 在客户端构建中的形态 | 读 docs.rs `leptos` 的 `#[server]` 宏页、`server_fn` crate 首页、`server_fn::mock::BrowserMockServer` 页 | 三条独立证据同向：客户端构建只有 fetch stub，且 mock server **调用即 panic** |
| Leptos 三个渲染目标是否同一份源码 | 读 `leptos` crate 首页 "About Leptos" 三句、`Feature Flags` 段 | "same Leptos code" 是官方原话；`csr`/`hydrate`/`ssr` 互斥且按目标各选一个 |
| 构建工具是否覆盖 CSR | 读 `cargo-leptos` README 的 Features 段 | **原文明确 "client-side rendering mode not supported"**——CSR 必须换 trunk，这是一条本文新发现的具体代价 |
| 浏览器存储配额 | 读 MDN `Storage quotas and eviction criteria` 正文（非摘要页） | Firefox 10%/10GiB、Chromium 60%、Safari 60%(浏览器应用)/15%(其他)、LRU 驱逐、Safari 7 天 ITP 删除 |
| 浏览器内 SQLite 的一手支持面 | 读 sqlite.org/wasm 的 `index`、`persistence`、`faq` 三页；读 docs.rs `sqlite-wasm-rs` 0.7.0 与 `rusqlite` 0.43.0 页面 | 官方列 OPFS/kvvfs/WASMFS 三种持久化与各自限制；Rust 侧 `rusqlite` 的 `ffi-sqlite-wasm-rs` 默认在 wasm32 上生效 |
| `Resource` 的 SSR 兑现机制 | 读 docs.rs `Resource::new` 方法的说明段 | 原文写明服务端跑一次并序列化、客户端直接反序列化不重跑 |
| 预渲染是否可替代 SSR | 读 docs.rs `RenderHtml` trait 说明与 `to_html()` | 官方明说该流程"can be done entirely in the browser"，且 `to_html()` 是公开方法 |
| 同构框架的静态导出先例 | 读 Next.js `static-exports.md`、SvelteKit `single-page-apps` 正文 | 两家都把静态导出/SPA 模式列为正式支持，**SvelteKit 同时给出明确负面判据**（见 §5） |

**没有做的验证（必须说清）**：本文**没有**编译过任何 Leptos CSR 产物、**没有**在浏览器里跑过 SQLite WASM、**没有**实测过 WASM 体积、**没有**实测过 OPFS 读写吞吐或快照 JSON 体积、**没有**验证过"同一份组件树在 `csr` 与 `ssr` 两个 feature 下都能编译"这件事在 Loimi 的具体代码上成立（这是本文推荐方案的**前置 spike**，见 §6.5）。所有"可以""可行"类陈述都是基于一手文档的设计推导，不是运行结果。

---

## 结论摘要

**结论先行**：用户设想中"运行在浏览器端"这一半成立且值得做；"数据完全存储在浏览器端"这一半在 Loimi 的语境下**只能做到影子/草稿/离线包三种形态**，因为管理数据的真相在网关。而"完全不丢失同构便利"是一个**混叠命题**——必须拆成两件事：拆开之后，**"一份源码可切两个目标"可以完整保留，而且代价很低**；**"服务端渲染的兑现（SSR payoff）"在"没有服务端"时物理上无法保留**。前一版研究把这两件事都叫"同构"，用户的诉求命中的是前一件。

四条决定性事实：

1. **`#[server]` 函数在浏览器构建里根本不存在函数体。** 官方宏文档：*"This means that its body will only run on the server, i.e., when the `ssr` feature on this crate is enabled. If you call a server function from the client (i.e., when the `csr` or `hydrate` features are enabled), it will instead make a network request to the server."* `[P]` 更硬的证据是 `server_fn::mock::BrowserMockServer` —— 原文 *"This always panics if its methods are called. It is used solely to stub out the server type when compiling for the client."* `[P]`。**所以"全浏览器端"与"用 `#[server]` 写数据层"互斥**；要两者兼得，数据层必须从 `#[server]` 换成**端口 trait + 两个实现**（§1.4）。
2. **"同构"在 Leptos 里的真实含义是"一份源码、按 feature 编出不同产物"，不是"一份代码同时具备两种能力"。** 官方 crate 首页：SPA / MPA / 渐进增强 SPA 三种形态 *"And you can do all three of these **using the same Leptos code**."* `[P]`。这句话兑现的是**可切换性**，不是**能力叠加**。用户想要的"不丢失便利"，可切换性这一项可以 100% 保留。
3. **"数据完全在浏览器端"对管理面是范畴错误，但对"离线包"是正确设计。** 真正能成立的"完全浏览器端"形态不是"正常运行时不需要网关"，而是**"拿着从网关导出的诊断包，在浏览器里完全离线地探查"**——这是一个真实、有用、且恰好是同构便利最值钱的产品形态（§6.2）。把这两件事混为一谈，是本文认为用户设想里唯一需要纠正的地方。
4. **SQLite WASM 在 2026-12 已经是一手支持的技术栈，Rust 侧可用。** 官方 sqlite.org/wasm 提供 OPFS/kvvfs/WASMFS 三种持久化 `[P]`；`sqlite-wasm-rs` 0.7.0 面向 `wasm32-unknown-unknown` `[P]`；**`rusqlite` 0.43.0 的 `ffi-sqlite-wasm-rs` 是默认特性，在 wasm32 上自动切到 `sqlite-wasm-rs`** `[P]`。代价是四条硬约束：单线程、OPFS 只在 Worker、并发受限、Safari <17 的 OPFS VFS 不可用（§2.2）。

**推荐**：**形态 D ——「一份源码、双目标、端口隔离」**（§6.1）。SSR + islands 继续保持为**默认目标**，同时把全静态 CSR 产物做成**一等交付物**，由同一份组件树编出。它满足用户的"完全运行在浏览器端"，把"数据在浏览器"限定在影子/草稿/**离线包**三种诚实形态，并且**顺带消解了 `design-framework.md` 里仍挂着的阻断级冲突 F-13**。不推荐把 SSR 整体废掉换成纯 CSR——理由不是保守，是 §3.4 那 33 个视图在纯 CSR 下会**变复杂而不是变简单**。

---

## 0. 先厘清："完全浏览器端"在 Loimi 语境下意味着什么

### 0.1 三种解读，以及每一种的成立性

用户原话里的"完全存储在浏览器端，且运行在浏览器端"可以被合法地读成三件不同的事。先把它们分开，因为它们的可行性相差一个数量级。

| 解读 | 内容 | 在 Loimi 下成立吗 | 关键约束 |
| --- | --- | --- | --- |
| **解读 1：本地优先（local-first）应用** | PWA；数据存 IndexedDB/OPFS；与后端同步；离线时完全可用。Linear / Notion 的离线模式 | **部分成立**。读写都能做，但"本地是权威"不成立——冲突的裁决权必须在网关 | 不存在多写者的协作语义（见 §0.2 第 2 条） |
| **解读 2：浏览器是客户端，后端只是存储/计算代理** | 前端持有全部应用状态与逻辑；后端只做持久化与跨设备同步 | **成立，且这是真正有价值的那一读** | 需要把数据层从 `#[server]` 改成端口 trait（§1.4） |
| **解读 3：完全无后端（纯本地工具）** | 应用就是浏览器里的一个工具，数据不离开浏览器 | **对"管理面"不成立；对"离线包/诊断包"成立** | 管理动作的真相必须在网关产生（§0.2） |

**判断**：解读 3 是用户的字面表述，解读 2 是用户真正想要的东西。这两者之间的差距不是实现工作量，而是**产品事实**：Loimi 管的是一台网关，网关的配置、租约、会话、证书到期时间，都不是浏览器能算出来的。因此本文的推荐建立在解读 2 上，并把解读 3 落成一个**具体的、诚实的产品形态**（离线包，§6.2），而不是含糊地"尽量本地化"。

### 0.2 Loimi 的三条硬约束（数据源头在网关）

**约束一：管理数据的真相不在浏览器，且不能搬到浏览器。**
39 个视图的数据全部来自网关侧模型（`view-inventory.md` §一）。`applied` revision、租约剩余时长、证书是否已装进数据面——这些量只有网关知道。任何"数据完全在浏览器"的表述，在管理面上只能指"最后一次从网关取到的副本"。

**约束二：Loimi 没有 local-first 所需要的"多写者合并"问题，但它有更糟的一个问题。**
local-first 的核心复杂度来自 CRC／OT 的冲突合并。Loimi 通常只有一个管理员写入，所以合并成本低——**但**：管理动作的语义是"服务端状态机接受了一个意图并落账"（`offline-resilience.md` §2.3 限制二），离线时这件事物理上不发生。**所以"本地优先"在 Loimi 的写路径上不是"先本地后同步"，而是"先存意图、恢复后重新计划"**——这正是既有 `L3` 的定义，已经设计完了。把 L3 说成"离线也能改配置"是既有文档明确反对的表述 `[P]`。

**约束三：证据通道与被管理对象共享命运。**
这是 `offline-resilience.md` §0 的核心发现，也是"完全浏览器端"在这里显得诱人的原因：网关重启时，**SSR 服务端和网关一起死**，于是面板也打不开。**用户想解决的痛点是真的，而且它恰好是"服务端渲染把 UI 交付和管理 API 合并到了同一个进程"这个架构选择造成的。** 这一点在 §6 里是推荐方案的第二个理由。

### 0.3 可达的边界（诚实版）

把上面三条合起来，"完全浏览器端"在 Loimi 下能走到的是：

| 能力 | 能否做到"完全在浏览器" | 边界 |
| --- | --- | --- |
| 应用代码运行 | **能**。全静态 CSR 产物，无运行时服务端 | 需要构建期预渲染补首屏（§1.5） |
| 外壳与静态资源 | **能**。SW 预缓存，已是既有设计 | 无 |
| 只读快照 | **能**。L1/L2 已设计 | 副本，非真相 |
| 写意图草稿 | **能**。L3 已设计 | 恢复后必须重新 plan（既有约束） |
| 历史与时间推算 | **能**。L2 已设计 | 受快照份数限制 |
| 权威数据 | **不能** | 真相在网关 |
| 认证与授权 | **不能** | `V-02` 是 L0，且原因是"认证必须服务端裁决" |
| 实时流（V-24/V-26/V-33） | **不能** | 是 L0，语义就是"现在" |
| 离线探查已导出状态 | **能，且应作为正式形态** | 这就是 §6.2 的离线包 |

**一句话**：**"运行在浏览器端"可以做到 100%，"存储"只能做到"用户可见状态的 100% 副本 + 一部分派生物"，"真相"是 0%。** 承认这个边界不等于否定设想——恰恰相反，把边界画清楚之后，可做的那 100% 会变成一个明确的、值得投入的架构目标。

---

## 1. Leptos 同构能力的实际边界

### 1.1 三种编译模式，以及它们各自编出什么

Leptos 用 **Cargo feature 做条件编译**，不是运行时开关。官方 Feature Flags 段原文：*"You must enable one of `csr`, `hydrate`, or `ssr` to tell Leptos which mode your app is operating in. You should only enable one of these per build target, i.e., you should not have both `hydrate` and `ssr` enabled for your server binary, only `ssr`."* `[P]`

| 目标 | feature | 编出什么 | 入口函数 | 是否需要服务端 |
| --- | --- | --- | --- | --- |
| **CSR** | `csr` | 一个 `wasm32-unknown-unknown` 二进制 + `index.html`，DOM 在浏览器里从零创建 | `mount_to_body(App)` `[P]` | 否（但数据层若用 `#[server]` 则**是**） |
| **Hydrate** | `hydrate` | 同上二进制，但走既存 DOM、只挂监听与响应式 | `hydrate_body(App)` 或 `hydrate_islands()` `[P]` | 是（要拿 SSR 产出的 HTML） |
| **SSR** | `ssr` | 一个原生二进制，把组件树渲染成 HTML 字符串/流 | 服务端集成（axum/actix） | 是（它就是服务端） |

**三条从这张表直接读出的事实：**

1. **`#[server]` 的体只在 `ssr` 构建里存在。** 官方宏文档：*"This means that its body will only run on the server, i.e., when the `ssr` feature on this crate is enabled. If you call a server function from the client (i.e., when the `csr` or `hydrate` features are enabled), it will instead make a network request to the server."* `[P]` 并且 `server_fn::mock::BrowserMockServer` 的文档写着 *"This always panics if its methods are called. It is used solely to stub out the server type when compiling for the client."* `[P]` —— **浏览器构建里连一个能执行的 server 类型都没有，只有一个 panic 桩。** 这排除了"在浏览器里把 `#[server]` 就地执行"这条看似聪明的捷径。
2. **`Resource` 的 SSR 价值是"序列化，客户端不重跑"。** 原文：*"On creation, if you are on the server, this will run the `fetcher` once to generate a `Future` whose value will be serialized from the server to the client. If you are on the client, the initial value will be deserialized without re-running that async task."* `[P]` 在纯 CSR 下这段描述整条失效——`Resource` 退化为"客户端发一次请求"。
3. **CSR 模式下的数据原语是 `LocalResource`，不是 `Resource`。** 书里原文：*"If you are using client-side rendering with a `!Send` API (like many of the browser APIs), or if you are using SSR but have some async task that can only be done on the browser (for example, accessing an async browser API) then you should use `LocalResource`."* `[P]` 这一条**对"本地存储"路线是决定性的**：OPFS 与 IndexedDB 的句柄都是 `!Send`，因此在浏览器里读本地库必须走 `LocalResource`，而 `LocalResource` 不参与服务端序列化。这是"本地存储"与"SSR payoff"天然互斥的技术根因，比任何架构偏好都更硬。

### 1.2 什么代码能同构，什么不能

"同构"经常被当作一个整体形容词，实际上它是**逐项**的。下面这张表把 Loimi 会用到的原语逐条过一遍。

| 原语 | CSR | Hydrate | SSR | 同构？ | 依据 |
| --- | --- | --- | --- | --- | --- |
| `#[component]` + `view!` | ✅ | ✅ | ✅ | **✅ 完全** | 官方 "same Leptos code" `[P]` |
| `signal` / `Memo` / `Effect` | ✅ | ✅ | ✅（SSR 时跑一次） | **✅ 完全** | 同上 |
| `provide_context` / `expect_context` | ✅ | ✅ | ✅ | **✅** | 同上 |
| `leptos_router`（`<Routes/>`、`<A/>`） | ✅ | ✅ | ✅ | **✅** | 同上 |
| `Portal` / `NodeRef` / `on_cleanup` | ✅ | ✅ | 部分（无 DOM） | ⚠️ 需 `cfg` | 原语依赖 DOM |
| `AriaAttributes` builder | ✅ | ✅ | ✅（只编属性） | **✅** | 纯属性生成 |
| `#[island]` | **不适用** | ✅ | ✅ | **❌** | islands 仅在 hydrate 模式下有意义 |
| `#[server]` | **体被移除** | **体被移除** | ✅ | **❌ 单向** | §1.1 证据 1 |
| `Resource::new` | ⚠️ 行为退化 | ✅ | ✅ | ⚠️ 能编，语义不同 | §1.1 证据 2 |
| `LocalResource::new` | ✅ | ✅ | ⚠️ 只在浏览器侧跑 | ⚠️ 能编，语义不同 | §1.1 证据 3 |
| `<Title>` / `<Meta>` | ⚠️ 客户端设置 | ⚠️ | ✅ | ❌ | SSR 才能进 `<head>` |
| `<ActionForm/>` 渐进增强 | ❌ 无服务端 | ✅ | ✅ | ❌ | 依赖服务端表单接收 |
| `SsrMode::Async/PartiallyBlocked` | ❌ | ❌ | ✅ | ❌ | SSR 专属 |
| `std::fs` 等仅服务端 API | ❌ | ❌ | ✅（islands 下 `#[component]` 可直用） | ❌ | islands 指南明确演示此用法 `[P]` |

**这张表的读法**：能同构的是"渲染与响应式"这一层，不能同构的是"**渲染发生在哪里**"这一层。**后者恰好是 SSR 的全部价值所在。** 这不是巧合——SSR 的收益本来就是"在浏览器开始运行之前，先在别处把界面算出来"。要求"没有别处"同时"保留别处带来的收益"，是逻辑上的互斥，不是工程难度问题。

> **一个必须澄清的误解**：`#[island]` 在纯 CSR 下**不是"降级"，而是"无意义"**。islands 模式的机制是"服务端渲染出 `<leptos-island data-component=... data-props=...>` 元素，客户端只水合这些元素"（官方指南给出该元素形态原文 `[P]`）。没有服务端产出这些元素，就没有东西可水合。所以在 CSR 目标下，所有 `#[island]` 必须退回 `#[component]`——这本身是零成本的（两者 API 相同，官方原文 *"the `#[island]` macro works exactly like the `#[component]` macro"* `[P]`），但**意味着 islands 的体积收益在 CSR 目标下归零**。

### 1.3 纯 CSR 下"同构"还剩什么

把 §1.2 的损失列清之后，剩下的东西正好是一份清单。这份清单就是"用户想要的便利"的真实内容：

| 剩下的东西 | 价值 | 在纯 CSR 下是否成立 |
| --- | --- | --- |
| **一份组件源码，两个目标只换 feature** | 极高：换目标不需要改代码 | ✅ |
| **同一套 Rust 类型贯穿 UI 与数据层** | 极高：无跨语言契约、无 drift（ADR-0002 的原始动机） | ✅ **而且是加强的**——因为数据层也在 Rust 里（§1.4） |
| **同一套响应式心智模型**（D1/D2/D6，`ui-framework-selection.md` 的核心论据） | 高 | ✅ |
| **同一套自建组件库与 ARIA builder** | 高 | ✅ |
| 首屏零 JS 可见 / SEO / 无 JS 可用 | 中（运维台价值低，见 §3.5） | ❌ |
| 服务端预取数据、客户端不重跑 | 中 | ❌ |
| `ActionForm` 的"WASM 坏了也能提交"逃生路径 | **中，且是既有文档点名的降级路径** `[P]` | ❌ |
| islands 的体积收益（33 视图零 WASM） | 高（`355KB` vs `166KB` vs `24KB`，官方实测未压缩 `[P]`） | ❌ |

**结论**：**"同构便利"里真正值钱的部分（单语言、单心智模型、可切换目标）在纯 CSR 下 100% 保留；失去的是"SSR 兑现"那一组。** 而用户说的"完全不丢失便利"，如果指前者，是可以满足的；如果指后者，是要求物理上不成立。**这是本文最重要的一次拆解**：把这个命题拆开后，用户的诉求从"不可能"变成"成立，且实现路径清楚"。

### 1.4 关键发现：保住 `#[server]` 的同构性，用端口 trait 而不是 `#[server]`

既然 `#[server]` 在客户端构建里没有体，那么"全浏览器端运行 + 数据层仍在 Rust 里"的正确形态是**端口（port）trait + 两个实现**，而不是 `#[server]`。这不是本文发明的模式，Leptos 生态里 `#[server]` 的 `Client` 抽象正是同一思路的局部版本：`server_fn::client::Client` trait 的文档说 *"A client defines a pair of request/response types and the logic to send and receive them. ... It should almost never be necessary to implement it yourself, unless you're trying to use an alternative HTTP crate on the client side."* `[P]`，且 `#[server(client = ...)]` 支持传入自定义 Client `[P]`。

**但这个 seam 不足以解决问题**：自定义 `Client` 只改变**传输**，不改变"体不在客户端"这一事实。所以真正的做法是在 `#[server]` **之上**再抽一层：

```rust
// 契约：只有签名，两份实现，编进两个目标
#[trait_variant::make(Send)]           // 原生侧 Send；wasm 侧单线程
pub trait GatewayPort {
    async fn list_leases(&self, q: LeaseQuery) -> Result<LeasePage, PortError>;
    async fn plan(&self, intent: Intent) -> Result<Plan, PortError>;
    // ...
}

pub struct HttpPort { /* 内部用 #[server] 或直接 reqwest */ }   // cfg(not(target_arch = "wasm32"))
pub struct LocalPort { /* 内部读 SQLite WASM + 意图队列 */ }      // cfg(target_arch = "wasm32")
```

**收益（相对现在的 `#[server]` 直连）**：

1. **组件层完全无感**：`#[component]` 里只写 `port.list_leases(...)`，两个目标编同一份组件代码。**这正是用户要的同构便利，而且是加强版**——`#[server]` 方案里组件必须间接依赖一个 HTTP 端点，端口方案里组件只依赖一个 Rust trait，类型在编进 WASM 时零序列化。
2. **`LocalPort` 可以在浏览器里真执行**：读本地 SQLite、返回快照、把写降级为草稿。这是 `#[server]` 做不到的（§1.1）。
3. **测试变简单**：端口是天然的 seam，可以注入内存实现做组件测试，不需要起 HTTP 服务。

**代价**：一个 trait、两个实现、以及一条**必须写进纪律的约束**——`#[server]` 只能出现在 `HttpPort` 内部，任何 `#[component]`/`#[island]` 不得直接调用 `#[server]`。这条约束是可判定的（`grep -r '#\[server\]' src/components/` 必须为空），应进验收项。

### 1.5 预渲染能不能替代 SSR？能，而且这是"浏览器端"路线补首屏的正解

SSR 的两个不可替代收益是"首屏 HTML"和"无 JS 也能看"。如果服务端不存在，这两条能不能用**构建期**补回来？

**能。** 证据是 `RenderHtml` trait 的公开面：

- `to_html()` 是 `RenderHtml` 的**公开方法**：*"Renders a view to an HTML string."* `[P]`
- trait 文档明说这个过程不绑定服务端：*"This process is traditionally called 'server rendering' and 'hydration.' ... However, the same process can be done entirely in the browser: for example, a view can be transformed into some HTML that is used to create a `<template>` node, which can be cloned many times and 'hydrated,' which is more efficient than creating the whole view piece by piece."* `[P]`

也就是说：**用 `ssr` feature 编一个原生小二进制（构建期工具），把 39 个视图逐个渲染成静态 HTML 文件；再用 `csr` feature 编 WASM，对这批静态 HTML 做 `hydrate_from`。** 产物是一堆静态文件，不需要运行时服务端。这就是业界标准的"预渲染/SSG"。

**业界先例（同为同构框架的正式能力，不是奇技淫巧）**：
- Next.js：*"Next.js enables starting as a static site or Single-Page Application (SPA), then later optionally upgrading to use features that require a server."* / *"Since Next.js supports this static export, it can be deployed and hosted on any web server that can serve HTML/CSS/JS static assets."* `[P]`
- SvelteKit：`adapter-static` + `fallback` 页，且官方给出**逐页预渲染**的混合模式（*"If you want certain pages to be prerendered, you can re-enable `ssr` alongside `prerender` for just those parts of your app"*）`[P]`。

**预渲染能给什么、不能给什么**：

| SSR 的收益 | 构建期预渲染能否替代 |
| --- | --- |
| 首屏有 HTML（不用等 WASM） | **能**（对静态部分） |
| 无 JS/WASM 时可读 | **能**（对静态部分） |
| per-request 数据烧进 HTML | **不能**（构建期没有当前网关状态） |
| `<Title>`/`<Meta>` 进 `<head>` | **能**（构建期已知） |
| 认证后的个性化内容 | **不能** |
| 流式 SSR / `SsrMode` | **不能** |

**对 Loimi 的判定**：预渲染能覆盖"应用外壳 + 静态说明页 + 无数据态骨架"，**不能覆盖"带当前网关状态的业务页"**。所以它是"浏览器端模式"的**首屏补丁**，不是 SSR 的完整替代。这条边界必须写清，否则会得到一个"打开很快但全是空表"的界面，比纯 CSR 更糟。

---

## 2. 浏览器端数据存储

### 2.1 IndexedDB：够用，但不是这个问题的正确答案

| 维度 | 事实 | 依据 |
| --- | --- | --- |
| 容量 | 由浏览器配额管理，不是固定值 | MDN 配额正文：Firefox 最宽松一档为 `min(磁盘 10%, 10 GiB)`；Chromium 系为磁盘 60%；Safari 17+ 浏览器应用 60%、非浏览器应用 15% | `[P]`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria)） |
| 驱逐 | 默认 **best-effort**，LRU 驱逐；`persist()` 可申请持久化 | 同上；且 Safari 与多数 Chromium *"automatically approve or deny the request ... and do not show any prompts to the user"* `[P]` |
| Safari 特有 | ITP：**7 天无交互即删除所有 script-writeable storage**（含 IndexedDB 与 SW 注册） | 既有文档已取证 `[P]`：`offline-resilience.md` §4.1 引 WebKit Tracking Prevention |
| Rust 访问 | `idb` 0.6.5 / `rexie` 0.6.2，均为 futures 封装，成熟可用 | docs.rs 页面 `[P]` |
| 查询能力 | 有索引与游标，**但没有 SQL、没有聚合、没有 join** | 规范 |

**判定**：IndexedDB **足够承担既有的"视图快照"存储**（`offline-resilience.md` §4.2 的方案）。它**不足以**承担"本地数据库"的野心——因为 Loimi 的视图是"千行级表格 + 服务端排序/筛选/分页"（`view-inventory.md`：V-09 千行、V-17 千行、V-30 千行、V-10 万行），而 IndexedDB 上要重建这些查询语义等于**自己写一个查询引擎**。

**这就是"要不要上 SQLite"这个问题的真实形状**：它不是一个存储容量问题（容量从来不是约束，`offline-resilience.md` §4.2 已经算过快照总量在 MB 级），**而是"离线时要不要能查询"的问题**。如果离线只需要"读最后一份快照"，IndexedDB 就够，不需要 SQLite。如果离线要"按条件筛、排序、聚合、跨视图 join"，才需要 SQLite。**这是一个产品决定，不是技术决定**——本文建议按 §0.3 的边界表选前者，理由见 §6.4。

### 2.2 SQLite WASM：技术上成立，约束很硬

**一手支持面**（全部来自 sqlite.org/wasm 官方文档与 docs.rs）：

| 事实 | 依据 |
| --- | --- |
| 官方子项目，文档站独立维护 | *"This site is home to the documentation for the SQLite project's WebAssembly- and JavaScript-related APIs"* `[P]` |
| 三种持久化 VFS：`kvvfs`（localStorage/sessionStorage）、`opfs`、`opfs-sahpool`（另有非官方支持的 WASMFS） | persistence.md 目录 `[P]` |
| `kvvfs` 上限约 **5 MB**，且*"Storage limits are small: typically 5MB ... When the storage is full, database operations which modify the db will fail."* | `[P]` |
| **OPFS 只在 Worker 线程可用**：*"OPFS is only available in Worker-thread contexts, not the main UI thread."* | `[P]` |
| `opfs` VFS 需要 COOP/COEP 头（因为要 `SharedArrayBuffer`） | `[P]` |
| `opfs-sahpool` VFS **不需要** COOP/COEP，且是*"Easily the highest OPFS performance of the options"*，但**不支持多连接** | `[P]` |
| Safari <17 与 `opfs` VFS 不兼容（上游 bug，无 workaround）；`opfs-sahpool` 与 WASMFS 在 16.4+ 可用 | `[P]` |
| WAL 模式需要 `pragma locking_mode=exclusive`，且*"eliminates all concurrency support"* | `[P]` |
| 并发：*"desktop-grade concurrency is not a real thing in browser environments"*；且**读取也加锁**（*"reading locks OPFS files, so there's no such thing as 'N concurrent readers' in OPFS-via-VFS"*） | `[P]` |
| 库**没有**能力枚举/删除 OPFS 里的数据库文件（OPFS API 是异步的，C API 用不了） | `[P]` |
| 数据库可能"神秘消失"（杀毒软件、"清理软件"、浏览器策略），上游列为一类已知现象 | `[P]` |
| 隐身/访客模式下持久化可能*"more limited than the documentation suggests, or may even be completely unavailable"* | `[P]` |

**Rust 侧可用性**（这是 2026 年才真正成立的一条）：

- `sqlite-wasm-rs` **0.7.0**，面向 `wasm32-unknown-unknown`；默认 VFS 是 **memory**，另有移植自 sqlite-wasm 的 **sahpool** VFS；**多线程不支持**（`-DSQLITE_THREADSAFE=0`）；加密支持经 SQLite3MultipleCiphers 或 SQLCipher `[P]`（[docs.rs](https://docs.rs/sqlite-wasm-rs/latest/sqlite_wasm_rs/)）。
- `rusqlite` **0.43.0** 的 `ffi-sqlite-wasm-rs` 是**默认特性**：*"switches to using the `sqlite-wasm-rs` crate (instead of `libsqlite3-sys`) on `wasm32-unknown-unknown` builds. This is enabled by default and can be opted out by setting `default-features = false`."* `[P]`（[docs.rs/crate/rusqlite](https://docs.rs/crate/rusqlite/latest)）。**这意味着 Loimi 后端的 `rusqlite` 代码可以原样编到 WASM 里**，这是"数据层同构"的最强论据。
- 加密那一条对 Loimi **直接相关**：既有 `S-15.7` 要求"秘密材料永不进快照"，但本地库里躺着配置快照本身就是凭据邻接物。`sqlite-wasm-rs` 提供 SQLCipher/SQLite3MultipleCiphers feature，是**唯一能让"本地数据库"满足可接受的静态保密性的路径**——但**本文未验证其在 wasm32 上的实际可用性与密钥管理方式**，标 `[NV]`。

**软件体积**：SQLite amalgamation 编到 wasm 后约 1 MB 量级（可压缩），叠加 Leptos 运行时。本文**未实测**，标 `[NV]`。这一条足以单独构成一个 spike 项（§6.5）。

### 2.3 OPFS：不是"另一个存储"，而是 SQLite 的落地方式

OPFS 本身（`FileSystemDirectoryHandle` 系列）可以不经 SQLite 直接用，但对 Loimi 不划算：它给的是**字节/文件**抽象，用来存快照就得自己设计序列化、索引、并发、迁移。**OPFS 的价值在本地是"给 SQLite 提供持久化后端"**，这也是上游文档的定位（persistence.md 整页都在讲 VFS）。

对 Loimi 唯一独立有价值的 OPFS 用途是：**离线包的本体存储**（一个导出的 `diagnostic-bundle.sqlite`，或若干 JSON/NDJSON 文件）。但即便这样，也建议用 SQLite 封装，理由同上。

### 2.4 WASM 内存限制：本地优先路线的第一号风险

既有文档已经取证过这一组事实（`ui-framework-selection.md` §3.4.5，全部 `[P]`）：

- WASM 线性内存**只增不减**；`dlmalloc` 的 wasm 后端 `can_release_part()` 返回 `false`。（两句均转引自有文档的 `[P]` 取证：`ui-framework-selection.md` §3.4.5 引 W3C 规范原文 *"can grow but never shrink"* 与 dlmalloc-rs 源码；**本文未独立复核这两条**。）
- Leptos issue #4965 实测：50 行列表约 1,000 次 re-key 后，wasm 内存 **17 MB → 51 MB**，单次 `set` 从 0.1 ms 涨到 **16.1 ms**。
- OOM **abort 整个 tab**，不是可捕获异常。

**这条对本文的结论是决定性的，且方向上不利于"把数据搬进浏览器"**：

| 方案 | 数据实际住在哪 | WASM 堆压力 |
| --- | --- | --- |
| 数据在服务端（现方案） | 服务端 | **低**（只有当前页） |
| 数据在 IndexedDB | 浏览器磁盘（WASM 外） | **中**（反序列化峰值） |
| 数据在 SQLite + **memory** VFS | **WASM 线性内存** | **高且不可回收** ← 最差 |
| 数据在 SQLite + **OPFS** VFS | 浏览器磁盘（WASM 外） | **中低**（只过页缓存） |

**必须写进纪律的一条**：如果上 SQLite，**必须用 OPFS-backed VFS，禁止用 memory VFS 承载持久数据**。否则就是把"数据完全在浏览器"变成"数据完全在 WASM 堆里"，直接踩中已知的不可回收内存坑，而且 OOM 会 abort 整个运维台。这一条在 `sqlite-wasm-rs` 的默认配置里**恰好是反的**（默认 VFS 是 memory）`[P]`，容易踩。

### 2.5 容量与性能：先说清哪些是实测、哪些不是

| 项 | 状态 | 说明 |
| --- | --- | --- |
| 浏览器存储配额 | `[P]` | 见 §2.1，配额远大于 Loimi 需求（MB 级快照 vs GiB 级配额） |
| 快照 JSON 体积 | `[NV]` | `offline-resilience.md` 与 `design-framework.md` F-13 均标未实测；**本文也未测**。这是 F-13 至今未闭合的直接原因 |
| SQLite WASM 读写吞吐 | `[NV]` | 上游有 OPFS 基准页，但本文未跑；且上游明确说"human-level"才无感，批量才见差异 |
| WASM 二进制体积（含 SQLite） | `[NV]` | 可参考官方 Leptos 数字做下界：全量 hydrate **355 KB 未压缩** `[P]`；Loimi 39 视图远超 demo，`[估]` 全 CSR + SQLite 落在 **0.8–2 MB 未压缩**区间 |
| 长期运行内存曲线 | `[NV]` | 现方案要求 spike 测（30 分钟 / 200 行每秒）；**本地存储方案下这项风险变大，不是变小** |

**诚实说明**：本节的"可行"结论全部是**能力层面**的（文档说能做），不是**性能层面**的（跑过）。§6.5 列出了把这几项 `[NV]` 变成实测的最小 spike 集。

---

## 3. 架构形态对比

### 3.1 四种形态

| 形态 | 渲染 | 数据 | 离线 | 是否需要运行时服务端 |
| --- | --- | --- | --- | --- |
| **A. SSR + islands**（当前推荐） | 服务端为主，6 个岛进 WASM | 服务端 | 弱（SW + 快照补） | **是** |
| **B. 纯 CSR + 后端 API** | 全客户端 | 服务端（API） | 弱（+SW 后可中） | **是**（API 与资产服务） |
| **C. 本地优先（local-first）** | 全客户端 | 浏览器为主 + 同步 | 强 | 是（同步端点）+ 权威性不可得 |
| **D. 一份源码、双目标、端口隔离**（本文推荐） | 双产物：SSR+islands **或** 预渲染静态 CSR | 端口 trait：`HttpPort`（在线真相）/ `LocalPort`（浏览器侧影子+草稿+离线包） | **中到强** | **否**（CSR 产物可完全静态） |

### 3.2 逐维度对比表

维度取自 D1–D8（`ui-framework-selection.md` §1）并补两个本次必需的：D9 离线上限、D10 WASM 内存暴露面。

| # | 维度 | A SSR+islands | B 纯 CSR+API | C local-first | **D 双目标** |
| --- | --- | --- | --- | --- | --- |
| D1 | 响应式模型 | ✅ 细粒度 | ✅ 细粒度 | ✅ 细粒度 | ✅ 细粒度（同 A） |
| D2 | 可预测性 | ✅ | ✅ | ✅ | ✅ |
| D4 | 与 Rust 契约贯通 | ✅（服务端同进程） | ✅（HTTP 边界） | ✅（HTTP 边界） | ✅ **加强**：端口 trait 全程 Rust |
| D5 | 构建与运行时简洁性 | ⚠️ cargo-leptos 一个工具 | ⚠️ **必须换 trunk**（cargo-leptos 不支持 CSR）`[P]` | ⚠️ trunk + 实体层 | ⚠️ **两个工具**（见下方说明） |
| D6 | 性能模型 | ✅ | ✅ | ✅ | ✅ |
| D7 | 自建组件库便利性 | ✅ | ✅ | ✅ | ✅ |
| D8 | 与 Rust 的关系 | ✅ | ✅ | ✅ | ✅ |
| D9 | **离线上限** | L2/L3 + L4（带外路径） | L1/L2（+本地存储后 L3） | L2/L3（宣称更高不可信） | **L2/L3 + 离线包（等效 L4 只读）** |
| D10 | **WASM 内存暴露面** | **低**（33 视图不进 WASM） | 高（全部视图进 WASM） | **高**（视图 + 数据） | 中（SSR 目标低，CSR 目标高） |
| D11 | 首屏（无服务端时） | ❌ 打不开 | ❌ 白屏等 WASM | ❌ 同 B | **✅ 预渲染** |
| D12 | 无 JS 降级 | ✅ SSR HTML | ❌ | ❌ | ✅（SSR 目标）/ 部分（预渲染目标） |
| D13 | islands 体积收益 | ✅ 33 视图零 WASM | ❌ | ❌ | ✅（SSR 目标） |
| D14 | 消解 F-13 | ❌ F-13 仍挂着 | 部分 | 部分 | **✅**（§6.3） |

**关于 D5 的一条新发现（本文实证，前序研究未记录）**：`cargo-leptos` README 的 Features 段原文写着 *"Build server and client for hydration (client-side rendering mode not supported)."* `[P]`。也就是说 **cargo-leptos 只能编 SSR+hydrate，编 CSR 必须换成 `trunk`**。所以形态 D 若真要同时产出两个目标，就**必须维护两套构建工具链**（`cargo-leptos` + `trunk`），而不是"加一个 feature 就行"。这条代价是实在的，且直接落在 D5 上，也落进 ADR-0002 的"构建工具依赖"审计范围（`ui-framework-selection.md` §6.3 第 2 条已登记同类问题）。

**"加一个 feature" 与 "加一个构建工具" 的区别，是本文愿意记录的最具体的一条成本**：如果目标只是"同一份源码能编出 CSR"，那么 CI 里两个命令就在；如果目标是"用户能下载一个静态产物自己跑"，那还要解决 CSP、资源路径、SW 注册、版本号一系列发布问题。前者是 1 天的事，后者是一周的事。

---

## 4. 关键技术问题回答

### 4.1 如果全 CSR，还需要 SSR 吗？

**运行时 SSR 不需要；构建期预渲染需要。** 三者是不同的东西：

| 机制 | 何时发生 | 用于 |
| --- | --- | --- |
| 运行时 SSR | 每次请求 | 带当前网关状态的业务页 |
| **构建期预渲染（SSG）** | 构建一次 | 外壳、静态页、无数据态骨架、`<head>` 元数据 |
| 纯 CSR | 浏览器 | 一切动态部分 |

**首屏性能怎么办**：预渲染补回 HTML，WASM 到货后水合。代价是"HTML 与 WASM 必须同版本"——这条既有文档已经作为硬要求写进 `offline-resilience.md` §4.4，并且给出了版本错配的具体失败形态（*"页面能渲染，但每个动作都 404"*）`[P]`。**预渲染把这个风险从"SW 缓存导致"扩大到"任何构建"，因此版本一致性要求要同步加严。**

**WASM 体积怎么办**：官方三档实测（未压缩）：纯静态 **24 KB** / 单岛 **166 KB** / 全量 hydrate **355 KB** `[P]`。这组数字的含义很精确——**它是"hello world 级 demo"的量级**，但比例关系可用：全量 hydrate 是单岛的约 2.1 倍，是纯静态的约 14.8 倍。Loimi 的 39 视图若是全 CSR，`[估]` 落在 **400 KB – 1 MB 未压缩**；加 SQLite 再叠加。**这不是一个可以忽略的数字**，但也不是不可接受——`offline-resilience` 的既有方案里，SW 预缓存本来就要存 WASM，差别是"能不能离线"变成"离线是默认"。

**能用预渲染替代 SSR 吗**：**能，但只对静态部分**（§1.5 表）。**对业务页不能**，因为构建期没有网关状态。这一条是形态 D 的明确边界。

### 4.2 "同构便利"值不值得保留？

**值得，但要精确地说保留的是哪一半。** §1.3 已经拆开。这里补一个判断依据：

- **保留成本**：极低。端口 trait 一层 + 一条 `grep` 纪律。**"一份源码两个目标"本身不需要额外设计——它已经成立**，因为 Leptos 的 `#[component]` 本来就两个目标都能编（官方 "same Leptos code" `[P]`）。
- **不保留的代价**：如果为了"纯浏览器端"而**放弃同构**（例如把 UI 换成 TS），那就丢掉了 ADR-0002 最核心的收益——**零成本类型贯通**，并且要把 39 视图的自建组件库重写一遍。`ui-framework-selection.md` 已判定这个交换不划算（§6.4：*"修订 ADR 换来的边际收益，不足以抵消失去'零成本类型贯通 + 33 视图零客户端代码'的损失"*）。
- **所以结论是**：**"同构"是资产，必须保留；"SSR 运行时"是实现选择，可以按部署形态取舍。** 用户说的"不丢失同构便利"是对的一半——他把资产和实现绑在了一起。

### 4.3 数据在浏览器端的具体方案

如果要做（形态 D 的 `LocalPort`），最小可行组合是：

| 层 | 选型 | 理由 |
| --- | --- | --- |
| 持久库 | **SQLite WASM + `opfs-sahpool` VFS**（Worker 内） | §2.2：无需 COOP/COEP；性能最高；Safari 16.4+ 可用 |
| Rust 接口 | **`rusqlite` 0.43**（`ffi-sqlite-wasm-rs` 默认开） | §2.2：后端 `rusqlite` 代码可原样编到 WASM |
| 线程模型 | 单线程；DB 操作串行 | `sqlite-wasm-rs` 不支持多线程 `[P]` |
| 主线程 | 只做 UI；DB 在 Worker；`LocalResource` 经 `postMessage` 桥接 | OPFS 只在 Worker `[P]`；且句柄 `!Send` |
| 禁止项 | **memory VFS 承载持久数据** | §2.4：WASM 堆不可回收 |
| 加密 | SQLCipher / SQLite3MultipleCiphers feature | §2.2，但 `[NV]` 未验证 |
| 降级 | 用 `sqlite3_vfs_find(<vfs 名>)` 检测 VFS 是否装上（空则不可用）→ 退回 IndexedDB 快照 | 上游即以该函数作为 VFS 存在性检测手段 `[P]`；且上游把"数据库神秘消失"列为已知现象 `[P]` |

**与网关的同步协议（关键判断：不是 CRDT）**：
Loimi 不需要 CRDT。理由：单管理员写入、写路径本来就是"意图 → plan → apply"、且既有设计已经规定**恢复后必须重新 plan、不得自动重放**（`offline-resilience.md` §4.6）。所以同步协议应当是：

1. **读方向**：按 revision 门控的**快照拉取**（不是增量日志、不是操作合并）。每个视图的快照带 `source_revision` 集（既有 `S-15.2` 已要求），本地按 `view_id + captured_at` 存多份。
2. **写方向**：**意图队列**，不是操作变换。恢复后逐条丢弃/重新计划。
3. **冲突**：**不合并**。既有 `S-4.6` 已要求"冲突必须显示为冲突，不得择一"。这条在本地存储下更容易满足，因为本地只存了意图，没有"本地已应用状态"需要合并。

**这个判断的意义**：它把"本地优先"里最贵的那一半（一致性算法）整个拿掉。**代价从"实现一个 CRDT"降为"实现一个快照表 + 一个队列"**，量级差一个数量级。

### 4.4 PWA 的完整能力：哪些能用，哪些不能用

| 能力 | 状态 | 对 Loimi 的判定 |
| --- | --- | --- |
| 安装（manifest + installability） | ✅ 全面支持 | 可用；不是核心价值 |
| SW 缓存（`Cache` API） | ✅ 全面支持 | **已有方案的核心**（`offline-resilience.md` §4.1） |
| `Cache` 不理会 HTTP 缓存头 | ✅ 规范行为 `[P]` | 陷阱：必须自建白名单（既有 `S-15.7` 已要求） |
| **Background Sync** | ❌ **Firefox 与 Safari 都不支持**；Firefox 立场为 negative `[P]` | **不得依赖**。既有文档已判定 |
| Periodic Background Sync | ❌ 更差；Chrome 还要求已安装 + engagement `[P]` | 不得依赖 |
| 页面关闭后自动重放队列 | ❌ SW 事件驱动、无事即终止 `[P]` | 只能 best-effort |
| **File System Access API**（读写真实用户文件） | ⚠️ Chromium 系完整；Safari/Firefox 有限 | **对"离线包"是关键**：导出/导入走这条路，是"完全浏览器端"的入口（§6.2） |
| `navigator.storage.persist()` | ⚠️ 可能被**静默拒绝** `[P]` | 必须如实告知（既有 `P-1` 的应用） |
| `Clear-Site-Data` | ✅ Chrome 61 / FF 63 / **Safari 17** `[P]` | 登出必须发；旧 Safari 需 JS 降级路径（既有 §4.7） |

**一条实用观察**：PWA 能力里真正决定"能不能完全浏览器端"的是**文件系统访问**，不是 SW。因为 SW 只能缓存"你访问过的"；而"把一个网关状态导出成包、事后在浏览器里离线探查"需要的是**把包读进来**，那是 File System Access / `<input type=file>` 的能力。**所以离线包方案在 Safari/Firefox 上会退化**——只能用 `<input type=file>` 读，不能写回。这一点必须写进设计，不能假设全浏览器一致。

---

## 5. 业界先例

### 5.1 本地优先标杆：Linear 自己把离线模式定义为"failsafe"

这是本文找到的**最有说服力的一条先例**，因为它来自产品官方文档，而且结论是**降调**的：

> *"Linear automatically syncs all changes in realtime as they happen. ... If for some reason changes cannot be sent to the backend, the app will store changes locally and re-try whenever connectivity is restored"*
> **"Offline mode is designed as a failsafe and not a full-fledged feature. We do not check the creation date of each change before updating data. This means that if you make a lot of edits while in offline mode, you could overwrite changes from someone on your team."**
> — [Linear docs: Download Linear](https://linear.app/docs/get-the-app.md) `[P]`

**为什么这条对 Loimi 特别重要**：
1. **Linear 是被业界当作 local-first 标杆的产品，它自己说离线是 failsafe。** 这直接反驳了"local-first 是先进架构、应该追"的默认假设。
2. **它明确承认了"会造成覆盖"** —— 即它选择了"简单但不保证"的同步策略，没有实现 CRDT。**这和本文 §4.3 的"不做 CRDT"判断完全一致**，而且来自一个真正做了这件事的团队。
3. **它的框架与 Loimi 的 L0–L4 恰好同构**：Linear 有"local storage + retry"，对应 L3 的草稿队列；没有声称"离线等价"，对应 L4 的物理条件（第二条不共享失败面的路径）没有满足。**既有分级设计比标杆产品更严格，这是好事，不需要为了"追标杆"而放低。**

### 5.2 浏览器应用离线模式：Figma 的专利显示，连它也把浏览器离线做成"预加载 + 重连同步"

Figma 有一项美国专利 **US 12,809,933 B2**《Offline mode for a browser application service》，公开摘要描述：*"preloading UI design files to local storage based on recency and machine learning predictions, enabling offline editing and synchronizing changes upon reconnection, with memory management features to prevent out-of-memory errors"* `[S]`（来源：美国专利公报 2026-W47 条目）。

**这条先例的价值有两面**：
- **正面**：即使是最强的浏览器内设计工具，其"离线"也是"**预测性预加载 + 重连同步**"，而不是"浏览器自己就是数据库"。**权威仍然在服务端。**
- **更值得注意的是**：摘要里明确提到 **"memory management features to prevent out-of-memory errors"** —— 这与 §2.4 的 WASM 内存风险是同一个问题，而且连 Figma（C++/WASM 引擎）都必须专门处理。**这加强了"别把大堆数据放在 WASM 里"这条纪律。**

`[S]` 的限定：本文只读到专利公报摘要，**没有读专利全文的权利要求**，因此不能据此断言其架构细节。这里只用它做"存在这类设计"的证据，不做技术细节引用。

### 5.3 浏览器内 SQLite：官方"In the Wild"清单是最好的一手证据

sqlite.org/wasm 官方文档有一节 **In the Wild**，列出第三方使用者 `[P]`：

| 项目 | 说明 | 与 Loimi 的相关性 |
| --- | --- | --- |
| **SQLime** | 数据库浏览器界面 | 证明"浏览器里跑 SQL 控制台"是可行的 |
| **Evolu** | *"a local-first platform designed for privacy, ease of use, and no vendor lock-in"* | **唯一的原生 local-first 案例**，但它是"新建应用"，不是"给已有服务端应用加本地副本" |
| **SQLiteNext** | Next.js 集成 demo | 同构框架 + SQLite WASM 的组合有先例 |
| **sqlite-wasm-esm** | Vite 工具链 | 构建集成可行 |
| **sqlite-wasm-http** | *"an SQLite VFS with read-only access to databases which are served directly over HTTP"* | **这一条对 Loimi 直接有用**：只读库走 HTTP 拉取，正好是"离线包从网关下载"的形态 |

同一页的 Related Works 还列了 `sql.js`（2012 起）、`wa-sqlite`（首个 OPFS 实现）、`absurd-js`（SQLite 存进 IndexedDB）、`postgres-wasm`、**`sqlite-wasm-rs`（本文 §2.2 的 Rust 绑定，被官方列为相关项目）** `[P]`。

**判定**：**"浏览器里跑真 SQLite"在 2026 年不是实验，是有 14 年历史、被官方收录、有多个生产项目的技术。** 这一条上，用户的直觉是对的，前序研究的沉默是不完整的。

### 5.4 Rust 全客户端应用：有生态，但**缺 Loimi 这种规模的生产案例**

本文检索到的 Rust 侧"浏览器里持久化"的项目（`[S]`，均为 crates.io / GitHub 页面摘要，未逐个 clone 审计）：

| 项目 | 形态 | 成熟度判断 |
| --- | --- | --- |
| `ankurah` | "Define your data model once in Rust, and use it everywhere—native servers, browser clients, mobile apps—with automatic synchronization"；客户端用 **IndexedDB** | 0.7.x，2025-12 起有版本；**Created 距今约一年**，无独立生产案例证据 |
| `sqlite-wasm-rs` | wasm32 SQLite 绑定 | 0.7.0，被 SQLite 官方列为相关项目 `[P]`；**这是最靠谱的一块** |
| `rusqlite` + `ffi-sqlite-wasm-rs` | 把 rusqlite 编到 wasm32 | 默认特性，随 rusqlite 正常发版 `[P]` |

**诚实结论**：**"Rust + WASM + 浏览器本地数据库"这条链上的每一环都有可用件，但没有一个 Loimi 量级（39 视图、数据密集、长期开着）的生产案例。** 这是 SPIKE 的必要性来源，不是否决理由——因为每一环本身都有第一手支持。

### 5.5 同构框架的纯 CSR 模式：两家都正式支持，但一家的官方文档明确警告

| 框架 | 机制 | 官方态度 |
| --- | --- | --- |
| **Next.js** | `output: 'export'` 静态导出 | 正式支持，*"can be deployed and hosted on any web server that can serve HTML/CSS/JS static assets"* `[P]`。代价：Server Actions、Cookies、Headers、Redirects、ISR、Image Optimization 等**一长串能力不可用** `[P]` |
| **SvelteKit** | SPA mode（`fallback` 页）/ `adapter-static` | 正式支持，但**有明确负面判据**（见下）`[P]` |

SvelteKit 官方那句警告值得逐字记录，因为它是本文能找到的、对"纯 CSR 架构"最直白的成本清单：

> *"SPA mode has a large negative performance impact by forcing multiple network round trips (for the blank HTML document, then for the JavaScript, and then for any data needed for the page) before content can be shown. **Unless you are serving the app from a local network** (e.g. a mobile app that wraps a locally-served SPA) this will delay startup ... It also harms SEO ... And finally, it makes your app inaccessible to users if JavaScript fails or is disabled"*
> — [SvelteKit docs: Single-page apps](https://svelte.dev/docs/kit/single-page-apps) `[P]`

**这条引文对 Loimi 有两层意义，且方向相反**：

1. **它是反对纯 CSR 的最强单条证据**：三条代价（多轮往返、SEO、无 JS 不可用）在通用 Web 上都成立。
2. **但它的豁免条款恰好命中 Loimi**：*"unless you are serving the app from a local network"* —— **Loimi 的 WebUI 就是部署在本地网络上、对一个固定设备的管理面。** 首条代价（往返延迟）在局域网里被大幅削弱；第二条（SEO）对登录后的运维台完全无关；只有第三条（无 JS 不可用）仍然成立，而这恰好可以被 §1.5 的**预渲染**补回来。

**这是本文认为"用户的设想有道理"的最硬的外部依据**：通用 Web 社区反对纯 CSR 的三条理由里，两条对 Loimi 不适用，第三条有解。前序研究没有讨论这一层，是一个缺口。

### 5.6 一个必须记录的反面先例：`#[server]` + SW 缓存的组合会产生"看起来能用但每个动作都失败"

既有 `offline-resilience.md` §4.4 已经从 Leptos 实现推出这条：浏览器端 server function 调用 = 一次 fetch 到带构建哈希的 URL（默认 POST）；旧 WASM 请求旧 URL，后端已升级 → 404/405；**页面看起来正常，只是每个交互都失败**。`[P]`（该文标 P，本文复核了 `#[server]` 默认编码为 URL-encoded POST 这一点，见 docs.rs `attr.server.html` "input: the encoding for the arguments (defaults to `PostUrl`)" `[P]`）。

**本文补充的是一条推论，不是新事实**：既有文档已取证 Cache API 只接受 GET（`Cache.put` 对非 GET 方法拒绝，标 `[P]`，见 `offline-resilience.md` §4.4 引 Service Workers 规范）；本文据此推出的是它与 `#[server]` 默认编码（`PostUrl`）**组合起来**的后果——**POST 型 server function 在物理上不可能被缓存**，"离线调用 server function"不是没实现，是不存在。**这条直接排除了"用 SW 把 `#[server]` 调用缓存起来假装离线"的取巧路线**，也加强了 §1.4 的结论：要离线，必须换掉 `#[server]`，不是给它加缓存。

---

## 6. 推荐形态与理由

### 6.1 推荐：形态 D ——「一份源码、双目标、端口隔离」

**具体是什么**：

1. **组件树只有一份。** 所有 `#[component]` / `view!` / signal / router / ARIA 代码不分目标。
2. **数据层抽成端口 trait `GatewayPort`**（§1.4）。`#[server]` 只允许出现在 `HttpPort` 内部；此约束可判定（`grep` 为空）。
3. **两个构建目标，同一份源码**：
   - **目标 I（默认）`ssr` + `hydrate`/`islands`**：用 `cargo-leptos`，部署在网关侧，保留 33 视图零 WASM、运行时 SSR、`ActionForm` 降级路径。**这是日常形态。**
   - **目标 II（新增，一等交付物）`csr`**：用 `trunk` + §1.5 的**构建期预渲染**产出全静态产物；`LocalPort` 生效，数据来自本地 SQLite 影子 + 离线包。**这是"完全浏览器端"形态。**
4. **本地存储只承担三件事**：视图快照（L1/L2）、写意图草稿（L3）、离线包字节。**不承担权威数据，不承担实时流，不承担认证。**

**为什么这是"最简单"的方案**：

| 备选 | 为什么不如它 |
| --- | --- |
| 维持现状（只做 A） | 无法满足"应用完全运行在浏览器端"；且 F-13 仍挂着；网关重启时面板随 SSR 一起死（§0.2 约束三） |
| 全面换成 B（纯 CSR） | 33 个视图在纯 CSR 下**变复杂而不是变简单**（服务端排序/分页要搬到客户端 + 全部进 WASM + 内存风险）；丢掉 islands 体积收益与 no-JS 降级 |
| 全面换成 C（local-first） | 权威性不可得（§0.2）；要引入一致性算法（虽然可去掉，见 §4.3）；且标杆产品自己把它定义为 failsafe（§5.1） |
| 换掉 Leptos 做纯 TS SPA | 违反 ADR-0002 且丢失类型贯通；`ui-framework-selection.md` §6.4 已判定不划算 |

**推荐方案的独有收益（不是"折中"，是"额外拿到"）**：

- **消解 F-13**：一旦 HTML 是构建期产物、数据来自可独立存储的本地源，F-13 的两个前提不再互斥（§6.3）。
- **网关重启时面板仍可用**：静态 CSR 产物可以在网关进程死的时候继续打开（缓存/本地文件），这是目标 I 做不到的。
- **离线包**：一个新的一等产品能力（§6.2）。
- **把"同构"从口号变成可验证属性**：CI 里两个构建命令都绿 = 同构成立。**这是本文认为最值得写进设计框架的一条**——它把一个抽象的架构承诺变成一个可判定的验收项。

### 6.2 推荐方案里真正"完全浏览器端"的那个形态：离线包（Offline Bundle）

这是本文对用户设想最实质的回应。**"完全浏览器端运行 + 数据完全在浏览器"在 Loimi 下有一个真实成立的形态，但它不是日常管理模式，而是"离线探查模式"：**

```
网关侧：导出 diagnostic-bundle（SQLite 文件 + 元数据清单）
        ↓  用户下载（File System Access API / <input type=file>）
浏览器：打开 Loimi 的静态 CSR 产物 → LocalPort 读 bundle → 完全离线探查
```

**为什么这个形态值得单独设计**：

1. **它满足用户设想的每一条字面要求**：应用在浏览器端运行（是）、数据在浏览器端（是）、不需要任何后端进程（是）。**而且它没有说谎**——因为 bundle 明确是"某一时刻的导出物"，标注时点后不冒充实时。
2. **它命中了真实场景**：`offline-resilience.md` §0.2 的五个拓扑里，**T3（崩溃/断电）是唯一物理无解的**，而离线包是 T3 之后**唯一能在浏览器侧做的事**——事故后拿到导出的状态，在任意一台机器上离线复盘。这不是"降级"，是一个新能力。
3. **它是同构便利最值钱的地方**：**同一份 39 视图的组件代码**，在线时对 `HttpPort` 渲染实时数据，离线时对 `LocalPort` 渲染 bundle 数据。**没有第二套代码，没有第二个 UI。** 这正是用户说的"不丢失同构便利"的具体兑现方式。
4. **它把成本压在已有的东西上**：`S-15.2` 已经要求每个视图输出自描述快照（含 `captured_at`、`source_revision`、`missing`、`redacted`）；离线包就是**把这些快照落成一个可查询的库**。既有工作不浪费，只是换了载体（IndexedDB → SQLite）。
5. **它在既有分级里有确切位置**：离线包对**只读**而言等效 L4（*"离线时能力与在线等价"*——对只读视图成立），对写仍然是 L0/L3。**所以它不违反 L4 的定义**（L4 的定义要求"存在第二条不共享失败面的路径"，离线包的文件本身就是第二条路径），但**必须在界面上把"这是导出包，不是网关"说清楚**——这正好是 `S-15.2` 的判据。

**必须写清的边界**：离线包**不能**替代 `V-04` 的导出备份（既有文档已强调"本地快照永远不能是唯一副本"），二者是不同东西；离线包**不能**用于写；离线包**会**含秘密邻接材料，必须（a）导出时脱敏或（b）用 SQLCipher 加密，二者至少其一，且要在设计里定为硬要求而不是选项。

### 6.3 与当前 SSR+islands 推荐的关系：不是替代，是补一条目标

**关系可以精确陈述**：

| 既有决定 | 形态 D 下的状态 |
| --- | --- |
| `ui-framework-selection.md` §5.1 首选 Leptos SSR + islands | **不变，仍是默认目标** |
| 同文 条件 6「CSR-only 是被明确允许的退路」`[P]` | **升级为"正式第二目标"**。这正是本文推荐的东西，只是从"退路"提到"一等交付物"。**用户设想与已接受决定不矛盾** |
| 同文 条件 8「WASM 内存纪律」 | **必须加严**：CSR 目标下全部视图进 WASM，暴露面从"6 个岛"扩到"39 视图" |
| 同文 条件 5 spike (b) `<tbody>` hydration | 仍要做；但**目标 II 不受此风险影响**（CSR 无 hydration），这是目标 II 的一个额外优点 |
| 条件 7「CSP 需 `wasm-unsafe-eval`」 | **不变，两个目标都需要** |
| `design-framework.md` **F-13**（SSR 首屏 vs 离线可缓存，阻断级） | **被形态 D 消解**：见下 |

**F-13 为什么被消解（这是本次研究最有实用价值的产出）**：
F-13 的形状是"同一份数据被要求'必须内联'与'必须可分离'"（`design-framework.md`:1608-1614）。它的两个前提是：
- 前提 a：33 视图**必须**运行时 SSR（因此 HTML 动态、不可预缓存）；
- 前提 b：离线**必须**能独立于 HTML 取到数据。

形态 D 把前提 a 从"必须"降为"默认选择之一"：**目标 II 的 HTML 是构建期产物，因此是静态、可预缓存的**；数据来自本地库，**天然可分离**。于是 F-13 在目标 II 上**不再是冲突**，而是同一件事的两面。在目标 I 上 F-13 仍然存在，但**它从"阻断级"降为"目标 I 的已知代价"**——因为已经有一条不冲突的路径存在。

**注意边界**：这**不**意味着 F-13 可以关闭。它意味着 F-13 的解法从"待 spike 的未知"变成"已知的、有条件的架构选择"。**建议**：把 F-13 改写为两条——"目标 I 下 F-13 仍成立，需 spike 内联快照体积"；"目标 II 下 F-13 不适用，但新增'构建期 HTML 与本地数据版本一致性'要求"。这是本文对 `design-framework.md` 的具体修改建议，需 Lead 裁决。

### 6.4 不推荐的五条，附理由

| 不推荐 | 理由（不是"太激进"，是具体代价） |
| --- | --- |
| **① 把 SSR 整体废掉、只留纯 CSR** | 33 个视图在纯 CSR 下变复杂：服务端排序/分页/筛选要搬到客户端（`view-inventory.md` 里这些视图的数据量级是千行到万行），全部逻辑进 WASM，命中 §2.4 的内存风险；同时丢掉 islands 的 355KB→166KB 级收益和 no-JS 降级。**这不是保守，是 `ui-framework-selection.md` §3.4.2 的 33/6 分布直接指向的结论。** |
| **② 把"数据完全在浏览器"理解为"浏览器是权威"** | 范畴错误（§0.2）。会导出一整类错误设计：离线写显示"已保存"、冲突自动择一、界面在拿不到证据时仍然声称——每一条都直撞既有标准（`S-15.2`、`S-15.3`、`P-1`）。**而且业界标杆自己都不这么做（§5.1）。** |
| **③ 用 `#[server]` + SW 缓存做离线** | 物理不可能：`#[server]` 客户端构建无函数体（§1.1），且默认 POST 不可被 Cache API 缓存（§5.6）。这条路看起来最省事，实际是死路，且失败形态是"看起来能用但每个动作都 404"——最坏的一类。 |
| **④ 为 local-first 引入 CRDT** | 不需要（§4.3）：单管理员、写路径是"意图→plan→apply"、既有设计已规定不自动重放。引入 CRDT 是把最贵的一致性算法背在身上，换取一个 Loimi 不需要的能力。**去掉它，方案从"研究项目"降为"工程任务"。** |
| **⑤ 用 memory VFS 承载持久数据** | §2.4：把数据搬进不可回收的 WASM 堆，OOM abort 整个 tab。这是"完全浏览器端"路线里最容易踩的坑，且 `sqlite-wasm-rs` 的默认配置就是 memory `[P]`。 |

### 6.5 前置 spike（必须做，否则本推荐不成立）

按"能杀死方案的程度"排序。每条给出**判据**，不是"试试看"。

| # | spike | 判据（通过/不通过） | 估时 |
| --- | --- | --- | --- |
| **S1** | **双目标可编**：同一份含 `#[component]`+`Routes`+端口 trait 的 crate，分别以 `--features ssr` 和 `--features csr` 构建 | 两个都绿；组件层零 `#[server]` 引用（`grep` 为空）。**这一条不过，整个形态 D 不成立** | 1–2 天 |
| **S2** | **构建期预渲染**：用 `ssr` 编一个渲染二进制，对 ≥3 个视图调 `to_html()` 产出静态文件；`csr` 产物对其 `hydrate_from` | 产出 HTML 结构正确；水合无失配（含 `<table>`/`<tbody>` 这一类）；构建期 HTML 与 WASM 构建号同源可校验 | 2–3 天 |
| **S3** | **SQLite WASM + OPFS**：Worker 内用 `sqlite-wasm-rs`/`rusqlite` 开 `opfs-sahpool`，写千行、按条件查询、重开页面后数据仍在 | 持久化成立；Safari 16.4+/Firefox 111+ 至少两浏览器通过；**测出 wasm 二进制体积与首次打开耗时**；内存曲线不单调上涨 | 3–5 天 |
| **S4** | **内联/独立快照体积**（F-13 的既有缺口）：对最大视图（V-10 万行、V-30 千行）产出快照 JSON，量体积 | 给出体积数字与压缩后数字；确定"多少行进快照"的截断阈值。**这是闭合 F-13 的唯一数据** | 1–2 天 |
| **S5** | **长期运行内存**（既有条件 8 的延伸，CSR 目标下更严）：30 分钟、200 行/秒，记录 `WebAssembly.Memory.buffer.byteLength` | 无单调上涨或涨幅有界；给出"必须重载"的阈值 | 1–2 天 |
| **S6** | **离线包端到端**：导出 bundle → 用静态 CSR 产物 + `LocalPort` 打开 → 39 视图里 ≥10 个可渲染快照态 | 每个视图都自述时点/revision/缺失（`S-15.2`）；无"当前/最新"措辞 | 3–5 天 |

**建议顺序**：S1 → S2 → S3 → S4 → S6 → S5。S1/S2 是形态 D 的存亡判据，S3/S4 决定"本地存储"能做到多深，S6 决定离线包值不值得做成产品能力。

---

## 7. 对设计框架的影响

本节只列**需要改的**，不重述不变的。

### 7.1 好消息：L0–L4 分级**不需要改**

这是本文最想让 Lead 看到的一条。`S-15.1` 的判定式是三项可观测属性（**外壳可缓存性 / 快照可序列化性 / 写意图可排队性**，L4 另需"存在不共享失败面的第二条路径"）。**这三项描述的是数据属性，不是渲染方式。** 所以：

- 39 个视图的离线等级（L0=6 / L1=18 / L2=15 / +L3=2 / +L4=1）**在目标 I 与目标 II 下完全一致**。
- 理由自检：V-24/V-26/V-33 是 L0，因为它们的**语义是"现在"**，不是因为外壳不可缓存。换成静态 CSR 后外壳确实可缓存了，但"现在"仍然不可序列化 → 仍然是 L0。**分级成立。**
- V-02 是 L0，因为认证必须服务端裁决 → 换成 CSR 也不变。**分级成立。**

**结论**：既有离线分级是**架构中立**的，这是既有设计质量的一个证明，也是一笔省下来的工作。**不要因为换架构去动 L0–L4。**

### 7.2 需要新增或修改的六条

| # | 落点 | 变更 | 理由 |
| --- | --- | --- | --- |
| **1** | `design-framework.md` **F-13** | 拆成两条：F-13a（目标 I 下仍成立，待 S4 体积数据）；F-13b（目标 II 下不适用，但新增"构建期 HTML 与本地数据版本一致性"要求） | §6.3 |
| **2** | `design-framework.md` **§3.15 / S-15.1** | 追加：每个视图必须声明**它所属的渲染目标集合**（I / II / 两者），且"离线等级"在该目标下的复算必须一致 | 形态 D 引入了两个目标，分级若不绑目标会产生"同一视图两个等级"的歧义 |
| **3** | `design-framework.md` **新增 S-15.8（建议）** | **离线包的呈现必须自述"这是导出包，不是网关"**，且必须给出导出时刻、导出范围、导出时网关的 revision、以及"本包不含哪些视图/字段"。判据：打开 bundle 时禁用词表（当前/最新/实时）必须命中 0 次；包内每个视图必须能回答"这份数据是何时从哪台网关导出的" | 离线包是本文新增的能力，既有 7 条 S-15.x 覆盖的是"网关不可达"，没覆盖"数据源是文件" |
| **4** | `design-framework.md` **S-15.7（缓存边界）** | 追加：本地 SQLite 若启用，**必须**（a）声明是否加密、用什么算法；（b）导出包必须脱敏或用 SQLCipher 加密，二者至少其一；（c）"清除本地数据"必须可验证，且必须覆盖 SQLite 文件与 bundle 残留 | §2.2 / §6.2：秘密邻接面从"浏览器缓存"扩到"本地数据库文件" |
| **5** | `view-inventory.md` | 追加一列 **"离线包可见性"**（是/否/部分 + 原因）。预期：L1+ 的多数视图为"是"，V-01/V-02/V-24/V-26/V-33 为"否"（L0 视图无快照可导） | 离线包的产品边界必须逐视图声明，不能由实现自定 |
| **6** | `design-framework.md` **§7.4 待定项** | 新增 **U-21**：离线包是否需要"跨设备比较"能力（比较两台网关的导出包）——这决定 bundle 是否要带机器身份与 schema 版本 | 这是形态 D 独有的产品问题，既有文档没有位置 |

### 7.3 需要加严的三条既有条件

| 既有条件 | 加严方式 |
| --- | --- |
| `ui-framework-selection.md` 条件 8（WASM 内存纪律） | 三条纪律从"6 个岛"扩到"目标 II 的全部视图"；**追加一条硬禁令：禁止用 memory VFS 承载持久数据**（§2.4），并把它写成 `grep`/配置审计项 |
| 条件 5 spike (b) `<tbody>` hydration | 保留；**追加说明**：目标 II 不受此风险，因此 (b) 失败不再等于"退回纯 CSR"，而是"目标 I 不可用、目标 II 可用" |
| `offline-resilience.md` §4.4（壳与 WASM 同版本） | 从"SW 缓存导致错配"扩到"构建期产物导致错配"：预渲染 HTML 的构建号必须与 WASM 构建号同源，且必须能被页面脚本校验；不匹配时**降级为不水合**（既有要求不变，覆盖面变大） |

### 7.4 一条不需要动但需要记录的结论

**`docs/research/ui-framework-selection.md` 的推荐不需要推翻。** 形态 D 与它不矛盾——本文做的三件事是：①把同文"条件 6 的 CSR 退路"从退路提到一等交付物；②指出 `#[server]` 是这条路线的真实障碍并给出端口 trait 解法；③给出"完全浏览器端"唯一诚实的落点（离线包）。**如果 Lead 只能采纳一条，采纳"端口 trait + 双目标可编"（§6.1 第 2、3 条），因为它是花最少成本买最多选项的一步。**

---

## 参考文献

**Leptos 一手文档（全部本次抓取）**

1. `leptos` crate 首页（"same Leptos code"、Feature Flags、`csr`/`hydrate`/`ssr` 互斥）— https://docs.rs/leptos/latest/leptos/
2. `#[server]` 宏（"body will only run on the server"、客户端改为网络请求、默认 `PostUrl`/`Json` 编码、`client` 命名参数）— https://docs.rs/leptos/latest/leptos/attr.server.html
3. `Resource::new`（服务端跑一次并序列化、客户端反序列化不重跑）— https://docs.rs/leptos/latest/leptos/prelude/struct.Resource.html
4. `RenderHtml` trait（"the same process can be done entirely in the browser"、`to_html()` 公开方法）— https://docs.rs/leptos/latest/leptos/prelude/trait.RenderHtml.html
5. `leptos::mount`（`mount_to_body` / `hydrate_body` / `hydrate_islands` / `hydrate_from`）— https://docs.rs/leptos/latest/leptos/mount/index.html
6. `server_fn::client::Client` trait（"almost never be necessary to implement it yourself"）— https://docs.rs/server_fn/latest/server_fn/client/trait.Client.html
7. `server_fn::mock::BrowserMockServer`（**"This always panics if its methods are called"** —— 客户端构建的 server 桩）— https://docs.rs/server_fn/latest/server_fn/mock/struct.BrowserMockServer.html
8. `server_fn` crate 首页（`Protocol` 的 7 步序列化流程）— https://docs.rs/server_fn/latest/server_fn/
9. Leptos Book · Guide: Islands（24/166/355 KB 实测、`<leptos-island data-component data-props>` 形态、**"Code inside `#[component]` functions now only runs on the server, unless you use it in an island"** 及其脚注、失去客户端路由）— https://book.leptos.dev/islands.html
10. Leptos Book · Deploying CSR Apps（`trunk build --release` → `dist/` 静态托管）— https://book.leptos.dev/deployment/csr.html
11. Leptos Book · Server Functions（`#[server]` 的条件编译机制、"isomorphic" 的官方用法、`ServerFnError` 含网络失败变体）— https://book.leptos.dev/server/25_server_functions.html
12. Leptos Book · Loading Data with Resources（`Resource` vs `LocalResource`，"`!Send` browser API 用 `LocalResource`"）— https://book.leptos.dev/async/10_resources.html
13. Leptos Book · SSR Modes（四种渲染模式的代价）— https://book.leptos.dev/ssr/23_ssr_modes.html
14. Leptos Book · Life of a Page Load（两种目标两次编译、水合机制）— https://book.leptos.dev/ssr/22_life_cycle.html
15. `cargo-leptos` README（**"Build server and client for hydration (client-side rendering mode not supported)"**、`hash-files` 默认 false、`bin-features=["ssr"]`/`lib-features=["hydrate"]`）— https://raw.githubusercontent.com/leptos-rs/cargo-leptos/main/README.md

**浏览器存储（一手标准与厂商文档）**

16. MDN · Storage quotas and eviction criteria（Web Storage 5 MiB/10 MiB；Firefox 10%/10 GiB；Chromium 60%；Safari 60%/15%；LRU 驱逐；Safari ITP 7 天；`persist()` 可能静默拒绝）— https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria
17. SQLite · WebAssembly & JavaScript 文档索引（**In the Wild**：SQLime / Evolu / SQLiteNext / sqlite-wasm-esm / sqlite-wasm-http；Related Works 含 `sqlite-wasm-rs`）— https://sqlite.org/wasm/doc/trunk/index.md
18. SQLite · Persistent Storage Options（kvvfs 5 MB 上限、**OPFS 只在 Worker**、`opfs` VFS 需 COOP/COEP、`opfs-sahpool` 无需且性能最高但不支持多连接、Safari <17 不兼容、WAL 需 exclusive 锁、**"reading locks OPFS files"**、**"desktop-grade concurrency is not a real thing"**、无法枚举/删除 OPFS 文件、**"Mysterious Disappearance of Databases"**、隐身模式限制）— https://sqlite.org/wasm/doc/trunk/persistence.md
19. SQLite · WebAssembly FAQ — https://sqlite.org/wasm/doc/trunk/faq.md
20. `sqlite-wasm-rs` 0.7.0（`wasm32-unknown-unknown`、默认 memory VFS、sahpool VFS、**多线程不支持 `-DSQLITE_THREADSAFE=0`**、SQLite3MultipleCiphers / SQLCipher 加密）— https://docs.rs/sqlite-wasm-rs/latest/sqlite_wasm_rs/
21. `rusqlite` 0.43.0（**`ffi-sqlite-wasm-rs` 为默认特性，wasm32 上切到 `sqlite-wasm-rs`**；bundled 版本 SQLite 3.54.1）— https://docs.rs/crate/rusqlite/latest
22. `idb` 0.6.5（IndexedDB futures 封装）— https://docs.rs/idb/latest/idb/
23. `rexie` 0.6.2（IndexedDB futures 封装）— https://docs.rs/rexie/latest/rexie/
24. WebAssembly 规范 · Runtime Structure（memory instance 是 `bytes` 序列，长度是 page 的倍数）— https://webassembly.github.io/spec/core/exec/runtime.html
25. WebAssembly 规范 · Index of Instructions（内存指令只有 `memory.grow`/`memory.size`/`memory.fill`/`memory.copy`/`memory.init`/`data.drop`，**无收缩指令**）— https://webassembly.github.io/spec/core/appendix/index-instructions.html
26. MDN · WebAssembly concepts（module / memory / table / instance；WASM 与 JS 双向调用）— https://developer.mozilla.org/en-US/docs/WebAssembly/Guides/Concepts

**同构框架的静态导出（一手官方文档）**

27. Next.js · Static Exports（`output: 'export'`、"deployed and hosted on any web server that can serve HTML/CSS/JS static assets"、不支持能力清单含 Server Actions/Cookies/Headers/Redirects/ISR）— https://nextjs.org/docs/app/guides/static-exports
28. SvelteKit · Single-page apps（**SPA mode 的三条代价原文，含 "Unless you are serving the app from a local network" 豁免条款**；`prerender` 与 `ssr` 可逐页混合）— https://svelte.dev/docs/kit/single-page-apps

**业界先例**

29. Linear · Download Linear（**"Offline mode is designed as a failsafe and not a full-fledged feature"**；本地存储 + 重连重试；**明确承认可能覆盖他人修改**）— https://linear.app/docs/get-the-app.md
30. US 12,809,933 B2《Offline mode for a browser application service》（Figma；按最近使用与 ML 预测预加载到本地存储；含防 OOM 的内存管理）`[S]` — https://patentsgazette.uspto.gov/week47/OG/html/1552-4/US12809933-20261124.html
31. Chrome for Developers · From Web SQL to SQLite Wasm（SQLite WASM 性能与 Web SQL 相当的上游基准页）— https://developer.chrome.com/blog/from-web-sql-to-sqlite-wasm
32. `sqlite-wasm-rs` 上游说明（`wasm32-unknown-unknown` 的两条实现路径：`SQLITE_OS_OTHER` + 外部符号、或包官方 sqlite-wasm）`[S]` — https://sqlite.org/forum/forumpost/f0506a336a8709fd

**Loimi 既有文档（本文的约束与对照源）**

33. [`docs/research/ui-framework-selection.md`](./ui-framework-selection.md) — §1 D1–D8 评估维度；§3.4.5 WASM 内存（17→51 MB）；§5.1 首选与条件 1–8（**条件 6 CSR 退路**）；§6.4 ADR-0002 修订的边界
34. [`docs/ui/offline-resilience.md`](../ui/offline-resilience.md) — §0.2 五个失败拓扑；§1.1 E1–E4；§1.2 SSR 的 HTML 不可预缓存；§2.2 L0–L4；§2.3 三条限制；§4.1 SW 能与不能；§4.2 存储分层与配额；§4.3 壳+快照+渲染器；§4.4 版本错配；§4.6 离线队列；§4.7 `Clear-Site-Data`
35. [`docs/ui/design-framework.md`](../ui/design-framework.md) — `S-15.1`–`S-15.7`（§3.15）；**F-13**（[:1608](../ui/design-framework.md#L1608)）与 F-14（[:1616](../ui/design-framework.md#L1616)）；§7.4 待定项（U-17–U-20 的编号已占用，本文新增 U-21）
36. [`docs/ui/view-inventory.md`](../ui/view-inventory.md) — 39 视图、数据量级列、离线等级列（L0=6 / L1=18 / L2=15 + L3=2 + L4=1）
37. [`docs/ui/data-contract.md`](../ui/data-contract.md) — R1 实体前缀、R2 最小展示字段集、R3 状态词表
38. [`docs/adr/0002-rust-source-and-reference-reuse.md`](../adr/0002-rust-source-and-reference-reuse.md) — 全 Rust 源码要求
39. [`docs/research/hypermedia-routes.md`](./hypermedia-routes.md) — §2.1 Leptos islands 的体积数字与限制、§6.5 对 Leptos/Dioxus 的否决理由
