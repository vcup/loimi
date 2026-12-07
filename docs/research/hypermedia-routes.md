# 极简前端路线研究

**研究日期**：2026-12-05（所有版本号、下载量、体积均为当日观测值）
**研究对象**：Loimi 管理 WebUI 的**极简路线**——超媒体（HTMX / Datastar）、Rust 服务端渲染、Web Components、服务端驱动 UI——是否足以承载 `docs/ui/view-inventory.md` 的 39 个视图与 `docs/ui/design-framework.md` 的 113 条标准。
**上游文档**：[`view-inventory.md`](../ui/view-inventory.md)（39 视图）、[`design-framework.md`](../ui/design-framework.md)（113 标准）、[`requirements-mined.md`](../ui/requirements-mined.md)（212 约束）、[`scope-inventory.md`](../ui/scope-inventory.md)（62 能力的 6 类管理面）、[`information-architecture.md`](../ui/information-architecture.md)、[`ui-tech-feasibility.md`](./ui-tech-feasibility.md)、[`rust-wasm-ui-landscape.md`](./rust-wasm-ui-landscape.md)、[`webui-design-standards.md`](./webui-design-standards.md)、[`ADR-0002`](../adr/0002-rust-source-and-reference-reuse.md)。

**证据等级**（沿用既有研究标记法）：`[P]` 一手已验证（本文实际抓取的官方文档/源码/registry API，或本文实际编译运行的代码）· `[S]` 二手 · `[NV]` 未能验证 · `[估]` 本文的工程量估算，非实测。

**本文自己执行过的验证**（区别于引用）：

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| Datastar Rust SDK 可用性 | 在 `/tmp` 建 axum 0.8.9 + `datastar` 0.4.3（feature `axum`）真实工程并 `cargo build` | 编译通过；缺 feature 时报 `method not found: write_as_axum_sse_event` [P] |
| Datastar SSE 线格式 | 起本地服务，`curl` 抓 `text/event-stream` | `event: datastar-patch-signals` / `data: signals {"count": 1}`；`event: datastar-patch-elements` / `data: selector #leases` / `data: mode after` / `data: elements <li>tick</li>` [P] |
| JS 产物体积 | 下载 dist 文件后 `gzip -c` / `brotli -c` 实测 | htmx 4.0.2 min 37,477B → brotli 12,042B；`hx-sse` 5,912B → 2,114B；`hx-live` 14,932B → 5,097B；`hx-csp` 3,447B → 1,401B；htmx 2.0.11 min 52,182B → gzip 16,882B / brotli 15,259B；Datastar 1.0.5 bundle 35,673B → gzip 14,135B / brotli 12,821B [P] |
| 生态规模 | npm registry + api.npmjs.org + jsDelivr stats + crates.io API + GitHub API | 见 §1.1、§1.2 的表 [P] |
| 39 视图交互特质 | 用脚本解析 `view-inventory.md` 逐视图的「数据量级 / 更新频率 / 危险等级 / 主行动」四行 | 见 §5 全表 [P] |

**本文的三处自我限制**：
1. **没有跑起来过任何 Loimi 规模的界面**。所有体积、生态、API 结论是一手实测；所有「能/不能承载某视图」是**基于标准与视图特质的判定**，不是实测。
2. **§5 的视图归类是本文的判定**，依据是 `view-inventory.md` 的 13 项特质与 `scope-inventory.md` §5 的 6 类管理面，不是任何文档原文的分类。
3. **工程量是 `[估]`**，只能由 spike 校准。

---

## 结论摘要

**结论先行：极简路线不是「够不够用」的问题，而是「边界画在哪里」的问题。对 Loimi，超媒体路线的适配面远大于既有研究假设的——39 个视图里 34 个可以纯服务端渲染，只有 5 个必须客户端化；它也是四种路线里唯一「既不违反 ADR-0002、又不用自建组件库」的那一条（Rust-WASM 不违反 ADR，但要自建 6–11k 行；SPA 不用自建但要改 ADR）。推荐「Rust 服务端渲染（axum + askama）+ htmx + 5 个客户端岛」的混合路线，而不是纯超媒体，也不是 SPA。**

五条决定性事实：

1. **框架允许分页，既有可行性研究把它误读成了必须虚拟滚动。** `design-framework.md` S-9.2 原文把**分页**列为五种合规规模策略之一（分页 / 虚拟化 / 采样 / 聚合 / 截断）[P]；`webui-design-standards.md` §2.2 更记录 Cloudscape 明确偏好分页并**禁止**分页与渐进加载并用，且「分页 vs 虚拟滚动**无共识**」[P]。而 `ui-tech-feasibility.md` T3 直接从「千行/万行」推出「行虚拟滚动 高（自建时）」[P]——那是推论，不是标准。**这一条改变整个选型：不选虚拟滚动，就不继承 ARIA grid 那组义务（T17/T18），而那是四种方案里最贵的一块。**

2. **htmx 的能力边界是「大粒度超媒体交换」，不是「任意交互」。** 其作者自己划的边界：UI 有大量跨区域动态依赖（电子表格）、需要离线、UI 状态高频更新（拖地图）、需要现成组件库（shadcn）时不适用 [P]。Loimi 的 5 个例外视图（实时流、指标图、依赖图）正好落在这条边界外，其余 34 个落在边界内。

3. **Datastar 的 Rust 支持是真的，但它把状态搬回了客户端。** 官方 starfederation crate（crates.io `datastar` 0.4.3，累计 207,382 下载，近 90 天 120,549，axum/actix/rocket/warp 四框架）[P]；我实测能编译、能出正确 SSE 线格式 [P]。但它的 signal 模型是**浏览器内响应式变量 + 每次请求全量上行**，官方原文 *"By sending all signals in every request, the backend has full access to the frontend state. This is by design."* [P]——所以「状态全在服务端」在 Datastar 上**不成立**，它是「服务端权威 + 客户端副本」。同时它的 10 个属性、3 个动作、bundler、Inspector 属 **Pro 付费**（$349 / $1,299），且明令禁止进入公开仓库 [P]。**对 Loimi，htmx 比 Datastar 更符合「状态在服务端、零客户端状态机」这一初衷。**

4. **「Rust 全栈含 UI」与「极简前端」在 ADR-0002 下是同一件事，而 SPA 才是违规选项。** ADR-0002 约束的是**自有程序源码**：*"此要求覆盖网络、各协议、应用插件、管理及 UI 的自有程序源码"* [P]。手写 TSX 是自有源码 → 违规；vendored 的 htmx 是**第三方产物**（0BSD，无署名义务）[P] → 与 crate 同性质，只需进来源/许可账本（ADR 原文亦要求「构建审计须追踪自有与生成代码、嵌入产物及其来源」）[P]。**结论：超媒体路线的非 Rust 前端产物只有一个 12 KB（brotli）的第三方文件，是四种路线里最小的一笔。**

5. **Rust 侧模板引擎已经把「编译期正确性」做掉了，这是超媒体路线被低估的优势。** askama 0.16.1（67.2M 下载）/ maud 0.27.0（9.55M）都是编译期把模板展开成 Rust 代码，模板字段拼错是 `error[E0609]`，不是运行时空白 [P]；两者默认自动转义 [P]。**R-187 要求的「17 类格式化必须由单一层承担、页面不得各自 `toFixed()`」在服务端渲染下天然成立**——格式化函数就是 Rust 函数，页面模板拿不到别的路。

---

## 1. 超媒体路线（HTMX / Datastar）

### 1.1 HTMX 能力边界

#### 1.1.1 它是什么（版本现状先说清楚）

htmx 在 2026 年处于**双线并行**状态，这一点必须先讲，否则选型会踩空：

| 线 | 最新版 | 发布时间 | npm `latest` 标记 | 说明 |
| --- | --- | --- | --- | --- |
| **2.x** | 2.0.11 | 2026-09-22 | **是** | 生产主流线 |
| **4.x** | 4.0.2 | 2026-11-18 | 否 | 官网原文：*"htmx 4.0 has been released! It is not currently marked as latest in NPM so that people using the 2.x line are not accidentally upgraded. We will mark it latest at some point in 2027."* [P] |

4.x 的文档在独立域名 `four.htmx.org`，与 2.x 的 `htmx.org` 并存 [P]。npm 上 4.x 的时间线：4.0.0-alpha7（2026-02-13）→ 4.0.0（2026-08-28）→ 4.0.1（2026-11-01）→ 4.0.2（2026-11-18）[P]。**这意味着：现在选 htmx 等于要在「锁 2.0.11 的稳定线」与「吃 4.x 的新特性但接受 2027 才转正」之间选一个。**

4.x 相对 2.x 的实质变化（都影响 Loimi）：

- **morph 内置**：idiomorph 算法并入核心，`hx-swap="innerMorph|outerMorph"` 无需扩展 [P]。官方说法是 morph 能保住 focus、文本选区、滚动位置、视频播放状态 [P]。
- **`<hx-partial>` 标签**（4.x 新增）：替代 OOB swap 的多目标更新机制，`<hx-partial hx-target="#messages" hx-swap="beforeend">` [P]。官方给的理由是 *"it addresses issues that have come up in our experience with OOB swaps over the years"* [P]。
- **`hx-live` 扩展**（4.x 新增）：官方称之为 *"DOM-oriented, reactive scripting"*，是 Alpine.js 的替代品，提供 `q()` 选择器、`:text`/`:hidden`/`:class` 等响应式绑定、`hx-live` 通用响应式属性 [P]。体积 14,932B → brotli 5,097B [P]。
- **`hx-sse` 重写**：2.x 用 `EventSource` + `sse-swap`；4.x 改用 `fetch()` + `ReadableStream`，因此 **SSE 可以用任意 HTTP 方法、请求值和请求头** [P]。属性改为 `hx-sse:connect` / `hx-sse:close`，命名事件改为派发 DOM 事件 [P]。

#### 1.1.2 能做什么（一手）

| 能力 | 机制 | 来源 |
| --- | --- | --- |
| 任意元素发任意 HTTP 动词的请求 | `hx-get/post/put/patch/delete` | [docs](https://htmx.org/docs/) [P] |
| 任意事件触发（含 `load`/`revealed`/`intersect`/`every 2s` 轮询） | `hx-trigger`，支持 `changed`/`delay:`/`throttle:`/`from:` 修饰符与 `[expr]` 过滤 | 同上 [P] |
| 局部替换 8 种策略 + 延迟/滚动/过渡 | `hx-swap`（innerHTML/outerHTML/afterbegin/beforebegin/beforeend/afterend/delete/none）+ `transition`/`swap`/`settle`/`scroll`/`show` | 同上 [P] |
| 一次响应更新多个不相邻区域 | `hx-swap-oob`（2.x）、`<hx-partial>`（4.x） | [4.x docs](https://four.htmx.org/docs) [P] |
| 请求串行化 / 竞态消除 | `hx-sync="closest form:abort"` | [docs](https://htmx.org/docs/) [P] |
| 文件上传与进度 | `hx-encoding="multipart/form-data"` + `htmx:xhr:progress` | 同上 [P] |
| 浏览器历史与深链 | `hx-push-url` + `hx-history-elt`；**push 的 URL 必须能整页返回** | 同上 [P] |
| SSE 长连接（含重连、退避、抖动、`Last-Event-ID` 重放、后台暂停） | `hx-sse:connect` + `sse.reconnect*` / `sse.pauseOnBackground` 配置 | [hx-sse](https://four.htmx.org/extensions/hx-sse) [P] |
| WebSocket | `hx-ws` 扩展 | [extensions](https://four.htmx.org/extensions) [P] |
| 严格 CSP | `hx-csp` 扩展：nonce 门控 + Trusted Types 策略 + 用 nonce 脚本注入替换 `new Function()` | [4.x docs](https://four.htmx.org/docs) [P] |
| 渐进增强 | `hx-boost` 让普通 `<a>`/`<form>` 在无 JS 时仍可用 | [docs](https://htmx.org/docs/) [P] |

**CSP 这一项值得单独说**：htmx 的 `new Function()` 只用于三个可选特性（事件过滤器、`hx-on`、`js:` 前缀值），官方原文 *"All of these are optional. If you don't use them you can omit unsafe-eval from your CSP entirely."* [P]。这与 Datastar「默认必须 `unsafe-eval`」形成实质差异（见 §1.2.6）。

#### 1.1.3 不能做什么（作者自己划的边界）

`when-to-use-hypermedia` 一文是 htmx 官方自己的负面清单 [P]：

| 不适用场景 | 原文要点 |
| --- | --- |
| 大量**动态**跨区域依赖 | 「电子表格：用户在格子里输入任意函数，即时引入各种屏幕依赖」 |
| 需要离线 | 「要求完全离线功能时，超媒体不是可接受方案」 |
| UI 状态**高频**更新 | 「在线游戏捕捉鼠标移动；把网络请求插在鼠标移动与 UI 更新之间不会工作」 |
| 想要现成的复制粘贴组件库（shadcn 类） | 「选 htmx 就用不了这些」 |

`does-hypermedia-scale` 又补了三条自认的软肋 [P]：

- **深度客户端特性**：「需要快速响应大量事件（拖动地图）或存在无法用一次批量超媒体交换更新的界面依赖（电子表格）时，超媒体不会工作好」。
- **团队规模**：「HDA 能扩展到 10 人级；能否扩展到 100 人以上我们答不了，因为没见过」——作者自述这是**推测**。
- **非技术阻力**：「超媒体目前不受青睐……招聘经理只熟悉 React」——作者建议先在内部工具上试点。

#### 1.1.4 真实生产案例（不是 demo）

| 案例 | 规模与结果 | 性质 | 来源 |
| --- | --- | --- | --- |
| **Contexte**（法国政治媒体 SaaS） | 21,500 行 JS → 7,200 行（**-67%**）；Python 500→1,200 行（+140%）；JS 依赖 255→9（-96%）；构建 40s→5s（-88%）；首屏 TTI 2–6s→1–2s；内存 75MB→45MB；迁移耗时约 2 个月 | 已上线，DjangoCon 2022 演讲 | [essay](https://htmx.org/essays/a-real-world-react-to-htmx-port/) [P] |
| **巴黎 2024 奥运会网络自动化**（Orange/Cisco） | 为奥运网络（数千台 Cisco 交换机）做 L2VPN / DIA / PVLAN 三类连通服务的配置 GUI；8 周交付（其中首个服务 5 周）；作者称「若做 SPA 至少要两倍时间」；同一应用后续用于环法 2025 | 已上线，作者是 Cisco 出身、6 年网络运维工具经验 | [essay](https://htmx.org/essays/paris-2024-olympics-htmx-network-automation/) [P] |
| **Gumroad Helper**（**反面**） | 试点后放弃，转 React/Next.js | CEO 自述理由：拖拽工作流编辑器难做、动态表单与条件字段要写绕的服务端逻辑、实时协作难、生态缺绑定 | [essay](https://htmx.org/essays/why-gumroad-didnt-choose-htmx/) [P] |

**这三个案例的分布本身就是结论**：成功案例都是「服务端逻辑重、界面是表单与表格」的**运维/业务后台**；失败案例是「工作流编辑器 + 实时协作 + 拖拽」。Loimi 的形状接近前者，但 V-28（依赖图）与 V-12（规则排序）接近后者。

**规模指标**（本文实测，2026-12-05）：GitHub 49,671★ / 1,903 fork / 336 open issues [P]；npm `htmx.org` 近一周 697,330 次下载 [P]；jsDelivr 上 `htmx.org@2.0.11` 近 30 天 2,569,774 次命中 [P]。

#### 1.1.5 批评性意见（不看官方宣传）

- **`htmx sucks`**：这是 htmx 官网自己收录的讽刺文（Carson Gross 写的反串），但它把常见批评集中列了出来：代码风格老（全 `var`、无模块化）、无构建步骤、无 TypeScript、**没有组件库**、消灭前后端分工、**XSS 面**（把行为写进 markup）、没有岗位/没人可招、要维护两套 API、不会 scale、作者风格 [P]。
  其中**只有一条是实质技术批评**：把行为写进 HTML 属性确实扩大注入面。htmx 的应对是 `allowEval=false`、`allowScriptTags=false`、`selfRequestsOnly=true`、`hx-csp` 扩展 [P]。对 Loimi 这种「渲染层不得含业务规则」的约束，这条批评反而是**支持**——属性里只允许出现固定动词与 URL，不出现表达式。
- **Gumroad 的失败清单**（上表）是**最可信的负面证据**：它来自真实放弃者，且逐条给出了技术理由。
- **官方 essay 自认的「不相邻区域更新」问题**：GitHub 的 Issues 计数在关闭 issue 后不更新，htmx 官方把它当作超媒体的固有难点，给的缓解是「把有依赖的元素在屏幕上就近放置」[P]。**这条对 Loimi 直接命中 S-4.9「收敛不得改变事实」**——列表态与详情态若分处两个区域，必须用 OOB/partial 同步，否则会出现详情改了列表没改。
- **`does-hypermedia-scale` 的团队结论是作者自述推测**，不是证据 [P]。

#### 1.1.6 与服务端（Rust/axum）的集成

- **零构建**：`<script src=".../htmx.min.js">` 或 vendored 单文件即可，不需要 node、不需要打包器 [P]。
- **Rust 辅助 crate**：`axum-htmx` 0.8.1（306k 下载，10 个请求头 extractor + 12 个响应头 responder + 自动 `Vary`）[P]、`actix-htmx` 0.4.1（627k 下载）[P]。**没有 `htmx-rs`、没有 `askama-htmx`**（crates.io 返回不存在）[P]。
- **htmx 4 的 `hx-sse` 用 fetch 而非 `EventSource`**，所以 axum 侧只要一个普通 `Sse` 响应（`axum::response::sse::Sse`，feature `tokio`）即可，无需特殊适配 [P]。
- **实际形态**：axum handler 返回 `Html<String>`（maud/askama 渲染），htmx 换片段。整条链路**没有 JSON 层、没有类型复制、没有第二套构建**。

### 1.2 Datastar（含 Rust 集成）

#### 1.2.1 它是什么，和 htmx 的区别

Datastar 自我定位：*"backend reactivity like htmx and frontend reactivity like Alpine.js in a lightweight frontend framework"* [P]。三处实质差异：

| 维度 | htmx | Datastar |
| --- | --- | --- |
| 客户端状态 | **无**（要响应式就上 Alpine 或 4.x 的 `hx-live`） | **内建 signals**（`$foo`） |
| 传输 | 默认整页/片段 HTML；SSE 靠扩展 | **SSE 一等公民**：`text/html` 与 `text/event-stream` 同等对待 |
| DOM 更新 | 8 种 swap + OOB/partial | **按 id morph 为默认**，可指定 `selector` + `mode`（outer/inner/replace/prepend/append/before/after/remove） |
| 生态规模 | 49,671★ / npm 周下载 697,330 / jsDelivr 月 2.57M | 5,283★ / npm 周下载 **700** / jsDelivr 月 174,066 |

（数字均为本文实测 [P]；Datastar 的 npm 包 `@starfederation/datastar` 最新只到 `1.0.0-beta.11` 且已标记 deprecated，实际分发走 GitHub tag + jsDelivr [P]。）

#### 1.2.2 signal 模型：这是「服务端驱动」还是「混合」？

**官方文档自相矛盾，必须读原文才不会被误导**：

- 定位句：「Datastar uses signals to manage **frontend state**」；*"You can think of signals as reactive variables"* [P]。
- 原则句（The Tao of Datastar）：「Most state should live in the backend… the backend should be the source of truth」；「Use Signals Sparingly… 过度使用 signals 通常意味着你在前端管状态」[P]。
- 传输句：*"By default, all signals (except for local signals whose keys begin with an underscore) are sent in an object with **every backend request**… By sending all signals in every request, the backend has full access to the frontend state. **This is by design.**"* [P]

**判定：Datastar 的状态是「服务端权威 + 客户端副本」，且每次请求全量序列化上行。** 它比 htmx 多了一层客户端状态机——这正是用户要求「只关注简单有效」时最该警惕的那一层。

#### 1.2.3 Rust 生态的官方支持（实测）

| 项 | 事实 | 来源 |
| --- | --- | --- |
| crate | `datastar` **0.4.3**（2026-11-27），累计 207,382 下载、近 90 天 120,549，MIT | [crates.io](https://crates.io/api/v1/crates/datastar) [P] |
| 是否官方 | 是，`starfederation` 组织，列在官方 SDK 页 | [SDK 页](https://data-star.dev/reference/sdks) [P] |
| 框架 | axum / actix-web / rocket 0.5 / warp，另有 Rama 自带模块 | [repo](https://github.com/starfederation/datastar-rust) [P] |
| API | `PatchElements`（elements/id/selector/mode/namespace/retry/view_transition）、`PatchSignals`（含 `only_if_missing`）、`ExecuteScript`、`ReadSignals<T>` extractor | 本文读源码 [P] |
| 设计取舍 | 故意**不提供** `ServerSentEventGenerator`，理由原文：*"Rust web frameworks own SSE stream lifecycle and backpressure"* | 同上 [P] |
| 成熟度短板 | 仍是 **0.x**（JS 侧已 1.0.5）；93★ / 16 fork；crates.io 反向依赖仅 6 个；**官方指南 "Reading Signals" 一节写着 "No example found for Rust"** | [backend_requests](https://data-star.dev/guide/backend_requests) [P] |

**我的实测**：axum 0.8.9 + `datastar = { version = "0.4", features = ["axum"] }` 编译通过；缺 `axum` feature 时 `PatchElements::write_as_axum_sse_event` 不存在（E0599）[P]。抓到的实际线格式：

```
event: datastar-patch-signals
data: signals {"count": 1}

event: datastar-patch-elements
data: selector #leases
data: mode after
data: elements <li>tick</li>
```

**结论：Rust SDK 真实可用、能写生产代码，但它处在「早期采用者」位置**——0.x、无生产案例、官方文档里 Rust 是唯一缺示例的语言。

#### 1.2.4 对 SSE / 实时流的支持

Datastar 的 SSE 只有两个事件类型：`datastar-patch-elements` 与 `datastar-patch-signals` [P]。v1 **移除了** `datastar-execute-script`（RC.1 release notes 原文 *"Removed the RemoveFragments, RemoveSignals, and ExecuteScript watchers"*），执行脚本改为在 patch 的元素里内嵌 `<script>` [P]。

对 Loimi 的意义：**它能做「服务端推片段」，但不能做「客户端环形缓冲 + 暂停 + 回看」**——后者是 S-12.5 的硬要求（实时内容必须可暂停、可回看、可定位到某一时刻），无论用哪个框架都得自己写客户端逻辑。

#### 1.2.5 许可与商业模式（这条决定能不能用）

- **核心 MIT**（`LICENSE.md`，Copyright © Star Federation）[P]。
- **Pro 是商业闭源层**：Solo $349 / Team $1,299 / >25 人询价；含 **10 个属性**（`data-animate`、`data-persist`、`data-query-string`、`data-scroll-into-view`、`data-view-transition`、`data-on-raf`、`data-on-resize`、`data-match-media`、`data-custom-validity`、`data-replace-url`）+ **3 个动作** + bundler + Inspector devtools + Stellar CSS [P]。
- **限制很硬**：*"Making the software available in a public repo is a form of redistribution, and is strictly prohibited"*；*"Adding the software to an open-source project is a violation of the license"* [P]。
- **治理**：2–3 名核心维护者，**私有仓开发**（CONTRIBUTING 原文：*"maintained by a small team of core contributors in a private repo"*）[P]；501(c)(3) 属实但很小（ProPublica：年收入 $80,704、资产 $75,644）[P]。

**对 Loimi**：MIT 核心满足 permissive 策略；但一旦未来开源，Pro 一律不可用；闭源产品可用 Pro，但那是一个**闭源、无源码、按实体授权**的运行时依赖，与 ADR-0002 要求的「第三方运行依赖须审计、来源与许可逐构件登记」冲突 [P]。好消息：基础后台不依赖 Pro 的任何一项。

#### 1.2.6 批评与风险

- **XSS 面更大**：默认用 `Function()` 求值，官方要求 CSP 含 `unsafe-eval`；虽有 CSP nonce 模式（`data-nonce`），但官方原文同时说 *"CSP mode does not make Datastar expressions safe to use with untrusted content. Datastar does not examine or sanitize expressions"* [P]。且官方明说 *"signal values are visible in the source code in plain text, and can be modified by the user before being sent in requests"* [P]。
- **SSE 重连会丢状态**：社区《Datastar Production Considerations》记录 issue #900——SSE 重连时发送的是**建连时的初始 signal 值**而非当前值，长连接中用户的所有交互在重连后丢失 [S]。该 issue 页面现已 CLOSED [P]。
- **发布产物不可复现**：官方未文档化 bundle 的构建方式，社区只能自己猜 esbuild 命令 [S]——对要求「来源可追溯、构建可审计」的 Loimi 是实质摩擦。
- **HTTP/1.1 六连接上限**：SSE 长连接会永久占用 6 个连接之一；官方建议强制 HTTP/2 [S]。对局域网管理面通常不是问题（同域连接少），但要写进部署要求。
- **无具名 Rust 生产部署**：可验证的具名站点都是中小型 PHP/Craft 站点（含一个 Pro 付费用户 `thfcdb.com`）[P]；官方没有 who-uses 页（`/showcase`、`/built_with`、`/users` 全 404）[P]。

### 1.3 对 Loimi 的适配度

#### 1.3.1 适配的部分（比既有研究预期的大得多）

| Loimi 约束 | 超媒体为什么天然满足 |
| --- | --- |
| **S-7.5 地址稳定且同一对象地址唯一** / **S-7.4 组织方式切换保持对象上下文** | 超媒体里「页面状态」就是 URL。筛选、排序、展开、分页全在 query 里，深链与后退是浏览器原生行为，不需要在客户端建映射表。**这是 SPA 要专门建一层、超媒体免费拿到的东西。** |
| **S-9.4 提交后就地显示阶段推进但不得表示为已完成** | 服务端渲染下「推进」= 服务端继续返回片段；没有乐观更新这个可选项，所以不会误报完成。Datastar 的 Tao 明确反对 optimistic UI：*"Rather than deceive the user, use loading indicators… only confirm success from the backend"* [P]。 |
| **R-187 17 类格式化由单一层承担、页面不得各自 `toFixed()`** | 格式化发生在 Rust。模板只能调用那个函数，**结构上不可能绕过**。这比在 TS 里加 CI 禁用词强得多。 |
| **S-1.3 / R-3 状态词表唯一、跨视图逐字一致** | 状态词是 Rust 枚举，渲染进 HTML。没有「前端另有一份词表」的可能。 |
| **S-4.8 五视图全可查但列表态不得并列** | 列表态渲染收敛投影、详情态渲染四面，是两次模板调用；收敛逻辑在 Rust 里，不可能被前端改掉。 |
| **R-182 示例数据不得写成产品事实** | 服务端渲染时「示例数据」与「真实数据」是两条代码路径，模板里可以强制带 banner。 |
| **ADR-0002 自有源码全 Rust** | 前端自有源码 = maud/askama 模板（Rust 宏）+ handler（Rust）。**唯一的非 Rust 产物是一个 vendored 的 12 KB JS 文件**（htmx 4.0.2 brotli 12,042B + hx-sse 2,114B）[P]，属第三方依赖、0BSD 许可 [P]。 |

#### 1.3.2 不适配的部分（必须诚实列）

| 问题 | 具体表现 | Loimi 里命中的视图 |
| --- | --- | --- |
| **虚拟滚动做不到** | 只渲染可见行必须由客户端算 scroll offset。纯服务端只能：①分页 ②`hx-trigger="revealed"` 无限滚动 ③全量下发 + CSS `content-visibility:auto` | V-09、V-17、V-30（千行）；V-10、V-24、V-26（万行） |
| **内滚容器的 `revealed` 陷阱** | 官方警告：容器是 `overflow-y: scroll` 时必须用 `intersect once` 而不是 `revealed` [P]。密集表格几乎一定是内滚容器——这个坑必踩 | 所有大表格 |
| **高码率实时流** | 每行一次 patch 会打爆连接与 DOM。需要客户端环形缓冲 + 背压 | V-24、V-26、V-33 |
| **图形/画布** | 依赖图、拓扑、指标曲线需要 canvas/SVG 布局计算 | V-28、V-32、5 个拓扑能力 |
| **拖拽排序** | htmx 自身只有 SortableJS 集成示例（`htmx.onLoad` 初始化）[P]；Gumroad 明确因此放弃 | V-12（规则顺序）、V-23（匹配顺序）、V-07 |
| **不相邻区域一致性** | 官方自认的 GitHub issue-count 问题；对 S-4.9 是直接风险 | 所有「列表 + 详情」同屏的视图 |
| **断线丢在途状态** | Datastar #900；htmx 侧需自己做 `Last-Event-ID` 重放 | V-17、V-24、V-26、V-33 |

#### 1.3.3 htmx 还是 Datastar？

| 判据 | 选 htmx | 选 Datastar |
| --- | --- | --- |
| 状态在哪（用户的第一评分维度） | **客户端零状态**，最接近「状态全在服务端」 | signals 是客户端状态 + 每次全量上行 |
| 生产验证 | 49.7k★、百万级周下载、两个具名生产案例 | 5.3k★、周下载 700、无具名 Rust 生产 |
| Rust 支持 | `axum-htmx` 0.8.1（306k 下载），纯头处理 | 官方 SDK 但 0.x、无 Rust 示例 |
| 许可 | **0BSD**（比 MIT 更宽松，无署名义务） | MIT 核心 + Pro 商业闭源层 |
| SSE | 扩展，但 4.x 已用 fetch/ReadableStream，支持 `Last-Event-ID` 重放、重连退避/抖动、后台暂停 | 一等公民，但重连语义有已知坑 |
| 体积 | 12,042B（核心）+ 2,114B（SSE）brotli | 12,821B brotli（全部） |
| 版本风险 | 2.x→4.x 有破坏性变更，4.0 未转正 | 1.0 已发但 RC 期仍有破坏性变更 |

**判定：选 htmx。** 理由不是「更成熟」这种笼统说法，而是三条具体的：①它不引入客户端状态机，与用户「状态在服务端更简单」的判据一致；②0BSD + 单一 vendored 文件，对 ADR-0002 的合规面最小；③Datastar 唯一明显更强的地方（SSE 一等公民）在 htmx 4.x 已经被补齐到可用程度（`Last-Event-ID` 重放 + 重连策略配置）。

---

## 2. Rust 服务端渲染路线

### 2.1 Leptos islands

**islands 是真的、已发布、有文档**：`leptos` 的 `Cargo.toml` 里有 `islands = ["leptos_macro/islands"]`、`islands-router = ["tachys/mark_branches"]`；`#[island]` 是独立宏；官方 book 第 18 章完整讲开启方式（`features=["islands"]`、`hydrate_islands()`、`<HydrationScripts islands=true/>`）[P]。

**机制**：island 渲染成 `<leptos-island data-component="HomePage_7432..." data-props='{"labels":["a.txt"]}'>`，props 序列化成 JSON 属性以便水合 [P]。只有 island 内的代码进 WASM。

**官方给的体积数字（uncompressed）**：全静态 24 KB / 单 island 166 KB / 全量 hydrate 355 KB [P]。

**官方明说的限制（"Present Limitations"）**：

- island 的 children 是**不透明的**，不能迭代，被包成 `<leptos-children>`；
- 需要条件显示时只能用 `display:none`，不能用 `<Show>`；
- 失去客户端路由（除非上 `islands-router`，它本身还要一点 JS）；
- `redirect()` 要自己 `set_redirect_hook` [P]。

**维护状态（作者原话，一手）**：issue #4707「Status Update - May 2026」，2026-05-08 开、**至今 Open 且 pinned**：*"Leptos is not abandoned but will be **lightly maintained** going forward. I consider it **feature-complete** and do not expect to do significant new development"* [P]。

**对 Loimi 的判定：不推荐作为底座。** 三条理由：①它要求 `wasm32-unknown-unknown` + `cargo-leptos`，这与「纯 cargo 主构建」有摩擦，而收益只是「不用写少量 JS」；②体积换来的能力（166 KB WASM 换一个计数器）对 39 视图的后台不划算；③上游明确进入低维护期，而 Loimi 是要长期维护的产品。**但如果只需要 1–2 个复杂岛（如 V-28 依赖图），Leptos island 也不是不能考虑——只是那时它已经退化成一个库，而不是架构。**

### 2.2 Askama/Maud + 少量 WASM

#### 2.2.1 模板引擎对比（一手）

| crate | 最新稳定版 | 发布 | 下载 / 近 90 天 | 许可 | 类型检查 |
| --- | --- | --- | --- | --- | --- |
| **askama** | 0.16.1 | 2026-09-04 | 67.2M / 20.1M | MIT OR Apache-2.0 | **编译期** |
| **maud** | 0.27.0 | 2025-02-02 | 9.55M / 3.09M | MIT OR Apache-2.0 | **编译期** |
| minijinja | 3.1.0 | 2026-11-07 | 51.1M / 18.5M | Apache-2.0 | 运行期 |
| tera | 2.4.0 | 2026-09-11 | 45.7M / 8.38M | MIT | 运行期 |

（数据为子代理实际查询 crates.io API [P]）

**关键差别不在语法，在错误何时出现**：askama/maud 由 proc-macro 在编译期把模板展开成 Rust 代码，模板里写错字段名是 `error[E0609]: no field ...`；minijinja 默认对未定义变量**静默**，`{{ nmae }}` 渲染成空，只有显式设 `UndefinedBehavior::Strict` 才在运行期报错 [P]。**对一个「界面不得比系统知道得多」的产品，编译期把拼写错误拦掉是实质收益。**

**XSS**：maud 默认自动转义 HTML 特殊字符（实测 `<script>` → `&lt;script&gt;`，属性位置同样转义）；askama 的 `{{ }}` 按扩展名（`.html`/`.htm`/`.xml`）默认转义 `< > & " '`，`|safe` 是唯一逃逸口，doc 原文 *"You, the developer, can easily disable... but a malicious user cannot"* [P]。

**编译成本**（子代理本机实测）：clean build maud 3.3s vs askama 7.0s；增量 0.07–0.16s，可忽略 [P]。Askama 官方 book 有专节建议 `[profile.dev.package.askama_derive] opt-level = 3` [P]。

**选 maud 还是 askama**：maud 是 Rust 宏 DSL（`html! { h1 { "x" } }`），模板即代码，无外部文件；askama 是独立模板文件（`{% %}` / `{{ }}`），设计师可读。Loimi 的模板量（39 视图 × 列表/详情两态）大，**askama 的文件分离更利于按视图拆 PR**；但 maud 少一层文件跳转。**建议 askama 为主**（20.1M 近期下载、活跃发版 2026-09、编译期检查），**不要选 maud 0.27**——它 0.27.0 发布已 22 个月（2025-02-02）[P]。

#### 2.2.2 少量 WASM 是否比纯 SPA 更简单？

**是，但要限定「少量」到底是多少。**

- **纯 SPA**：node + 打包器 + 类型生成 + 两个部署单元 + 客户端状态机 + API 契约。Loimi 的 39 视图里 34 个是列表/详情/表单，这些在 SPA 里要写 API 层 + 客户端缓存 + 失效逻辑，而它们**在服务端渲染下就是一次 handler 调用**。
- **Rust SSR + 少量 WASM**：主构建仍是 `cargo build`；WASM 只出现在真正需要客户端状态的地方。代价是**多一条工具链**（`wasm32-unknown-unknown` + wasm-bindgen + 打包），这条链的复杂度与 SPA 的构建链**同量级**——所以「少量 WASM」只有在「WASM 部分真的很小」时才划算。
- **Rust SSR + 零 WASM（只用少量原生 JS 或 Web Components）**：主构建 `cargo build`，客户端岛是几十到几百行手写 JS，**不引入任何构建链**。这是本文认为对 Loimi 最优的形态（见 §6）。

**结论：Rust SSR 比纯 SPA 简单是确定的；但「Rust SSR + WASM」不一定比「Rust SSR + 少量原生 JS」简单。** WASM 的门槛是工具链，不是语言。

#### 2.2.3 十万行表格在服务端渲染下怎么办

三条合法路径（按 Loimi 的 S-9.2 五选一）：

1. **服务端分页**（最简单，S-9.2 明确允许）：`hx-get="/leases?page=2&filter=..."` → 换 `<tbody>`。
2. **无限滚动**：官方示例 `hx-get="/contacts/?page=2" hx-trigger="revealed" hx-swap="afterend"`，最后一行自带下一页 listener [P]；**内滚容器必须改用 `intersect once`** [P]。
3. **伪虚拟滚动**：一次下发全部 10k 行 + CSS `content-visibility:auto` + `contain-intrinsic-size`，浏览器跳过离屏行的 layout/paint（Baseline 2024）[P]。子代理实测 10k 行 × 8 列 = 2.05 MB 原始 HTML / 0.21 MB gzip [P]——传输可接受，**但 DOM 里仍有 10k 行，首次 layout 与内存不可接受**。

**判定：Loimi 的大表格用「服务端分页 + 服务端筛选/排序 + 可选 load more」，并把该策略按 S-9.2 显式声明给用户看。** 代价是不再能连续扫读 10k 行；收益是不必自建虚拟化 + ARIA grid（那是 `ui-tech-feasibility.md` §3.1 里唯一「最贵」的一块）。

---

## 3. Web Components

**标准已成熟，生态没跟上。**

**标准面**：声明式 shadow DOM（`<template shadowrootmode>`）已进 WHATWG HTML 规范且支持流式解析；`Element.getHTML()` 负责把 shadow tree 序列化回 HTML [P]。caniuse 全球 96.27%，Chrome 111+ / Safari 16.4+ / Firefox 123+ [P]；web.dev 标注 Baseline Newly available 2024-08-05 [P]。

**但有三个结构性代价**（都影响 Loimi 的 S-12.3 焦点、S-12.6 可读性）：

1. **跨 root 的 ARIA 失效**：shadow root 是独立 node tree，IDREF 不能跨入（`<label for>`、`aria-labelledby` 指向 shadow 内部无效）。WICG 的 Reference Target 提案截至 2026-12 仅在 Chrome Origin Trial [P]。**结果：每个组件都要手写 `ElementInternals.aria*` 镜像** [P]。对 Loimi 这种「状态不得仅以颜色编码 + 错误必须可被辅助技术读出」的要求，这是持续的、逐组件的成本。
2. **表单参与要手工**：form-associated custom element 需要 `static formAssociated` + `attachInternals()` + `setFormValue`/`setValidity` [P]。Web Awesome 官方直言 shadow root 里的 form control「没有浏览器 API 可以 hoist 出来」，因此**渐进增强不是目标** [P]。
3. **样式边界**：`::part()` 只对直接父级可见、不可叠加结构伪类；文档侧 `:has()` 看不到组件内部 [P]。对 Loimi 的「卡片零描边、层级靠表面色差」这类令牌化设计，穿透能力受限意味着设计令牌要在每个组件内重复实现。

**生产采用（真实）**：GitHub `github-elements`（17 个开源 custom elements），github.com 线上 HTML 实测含 `<relative-time data-component="RelativeTime">` [P]；Home Assistant 前端用 lit 3.3.3 + `@lit-labs/virtualizer`，其 `ha-data-table` 是真实产品级虚拟滚动表格（`role="table"`/`aria-rowcount`/`aria-sort`）[P]；Adobe Spectrum WC、Salesforce LWC、YouTube 的 light-DOM custom elements [P]。

**组件库**：Web Awesome 3.15.0 MIT、872k/月——但 **Data Grid 属 Pro 付费**，Combobox/DatePicker/Rich Text 同样 Pro [P]；Shoelace 已官方 sunset，仅维护 MIT 存量 [P]；FAST `@microsoft/fast-components` 停在 2022-05 [P]。**开源且虚拟滚动 + ARIA 的 Web Components 表格现实上只有 Vaadin Grid**（`@vaadin/grid` 25.3.8 Apache-2.0、1.76M/月），而 Vaadin 自己的文档承认该模式「屏幕阅读器可能无法把焦点单元格与正确表头关联」[P]。

**与 Rust/WASM 的结合主要是「wrap JS」**：Leptos 没有「编写 custom element」的一等 API——宏对任何含 `-` 的 tag 走 `tachys::html::element::custom`；Sycamore 的 `custom_element(tag)` 源码标 `// TODO: deprecate`；Yew 只允许带连字符的 tag，无生命周期封装 [P]。根因是 wasm-bindgen 不能继承 JS class，社区只能靠 `custom-element` 0.1.5（67k 下载）这类 shim [P]。

**对 Loimi 的判定**：**不是底座，是配料。**
- ✅ **适合**：几十个**叶子增强件**——`<relative-time>`（相对时间，R-187 的「相对时间」类）、`<copy-button>`、`<multi-mac-cell>`（R-186 的 `HostnameCell` 多 MAC 展开）、`<sparkline>`。这些每个 20–80 行，无状态、无数据获取、不参与表单提交。**它们与 htmx 组合良好**（htmx 官方有专文《Web Components Work Great with htmx》）。
- ❌ **不适合**：数据表格、表单族、详情抽屉——这些要的是「列模型 + 行模型 + 虚拟化 + 与数据获取耦合」的**框架层**（TanStack 那一层），Web Components 只给你元素生命周期，不给这层。自己用 WC 写等于同时重写 TanStack Table + Virtual，且 ARIA 要逐组件手写。

---

## 4. 服务端驱动 UI

**先把三分法分清，这三个常被混为一谈：**

| 形态 | 服务端发什么 | 谁渲染 | 代表 |
| --- | --- | --- | --- |
| **(a) JSON/DSL 树 + 瘦客户端** | UI **描述**（组件树） | 客户端渲染器按白名单实例化 | Shopify remote-dom、Hyperview HXML、JSON Forms、Flutter rfw |
| **(b) 服务端 HTML 片段（超媒体）** | **HTML 本身就是 UI 描述语言** | 浏览器 | htmx / Datastar |
| **(c) 服务端持状态 + 客户端 diff** | 渲染结果 + diff | 客户端按 diff 打补丁 | Phoenix LiveView、Leptos islands |

**严格意义的「服务端驱动 UI」只有 (a)**；(b)(c) 的产物都是 HTML/DOM，保留原生语义。**对 Loimi，把 (a) 与 (b) 混为一谈是最容易犯的选型错误。**

**(a) 的成熟实现**：

| 系统 | 服务端发什么 | 许可 / 规模 |
| --- | --- | --- |
| Shopify remote-dom | 远程 custom element 树，属性/事件经 postMessage 同步 | MIT，`@remote-dom/core` 1.12.1，2.90M/月 [P] |
| Instawork Hyperview | HXML（XML DSL） | MIT，npm 0.115.1 [P] |
| JSON Forms | JSON Schema + UI Schema + data | MIT 3.8.0，2.19M/月 [P] |
| Flutter rfw | `.rfw` 二进制 widget 描述 | BSD-3，2.0.0 [P] |

**(a) 相对 HTML 丢掉什么**（每项都有代价，不是风格问题）：

- **a11y 语义转移进渲染器**：每个渲染出的控件要自己保证 label/role/focus order，渲染器错一次所有屏幕同时错。
- **原生表单行为与校验**：约束校验 API 挂在原生 form-associated 元素上，自定义控件要手写 `setCustomValidity` [P]。
- **渐进增强**：HTML 片段无 JS 也能呈现；JSON 树没有渲染器就是空白。
- **可调试性**：错误发生在 schema、渲染器、客户端版本三处；HTML 有 view-source，JSON 没有。
- **安全**：remote-dom 的 README 自己说 elements 白名单「**不是**面向不可信代码的隔离策略」[P]。

**可信批评（一手，非黑文）**：Flutter 团队对 rfw 的自述——*"best suited for interfaces made out of prebuilt components"*，明确列出 page transitions、drag&drop、custom painters 不适合，并警告把整个应用搬到这个模型 **"won't work"** [P]。

**Rust 侧是空档**：crates.io 检索 `remote-dom`/`json-forms`/`ui-schema` 均为 0 或无关结果；现存 `applin` 0.3.0（近 30 天仅 61 次下载，事实停更）、`schemaui` 0.18.0（130k 累计）、`ferro-json-ui` 0.3.14（4.5k）[P]。**真正成熟的是 schema 生成/校验而非渲染**：`schemars` 1.2.3（733M）从 Rust 类型生成 JSON Schema、`jsonschema` 0.64.1（139M）做校验 [P]。含义：**在 Rust 里做 (a)，渲染器仍需自己写。**

**对 Loimi 的判定：不作为全局架构，但有一个真实利基。**

- ❌ **不做全局 SDUI**：39 视图的布局是工程决策不是运行时数据；表格/拓扑/编辑器一旦要表达虚拟化、列模型、拖拽连线，组件目录就变成第二门编程语言。
- ✅ **有一个利基，而且 Loimi 结构上就需要它：V-25「插件贡献的业务视图」**。`view-inventory.md` 明写「每个插件的业务视图由它自己定义」[P]，`framework-cross-review.md` 也把「宿主如何约束插件自绘区域」列为**完全未定** [P]。插件是**原生 Rust 共享库**（`docs/plugin-design.md` §2）[P]——所以最自然的接口不是「插件提供 JS 组件」，而是**插件返回 HTML 片段**（用同一套 maud/askama），宿主嵌入。这恰好是形态 (b) 而不是 (a)。
  - 若坚持 (a)（插件返回 JSON UI 描述），宿主就必须维护一个组件白名单 + 渲染器，且每次宿主升级都可能破坏插件。
  - 若走 SPA，插件必须提供 JS/WASM 组件或 iframe，两者都与「插件是 Rust .so」冲突。
  - **这是超媒体路线在 Loimi 里唯一「别处拿不到」的结构性优势。**

---

## 5. Loimi 交互类型适配矩阵

### 5.1 用户要求的六类交互

判据：**H** = 服务端渲染 HTML 即可（含服务端分页/筛选/排序）；**H+V** = 服务端渲染为主 + 一个可枚举的客户端增强件；**S** = 必须客户端组件。

| 交互类型 | Loimi 例子 | 超媒体 | SPA | 混合（推荐） | 判据 |
| --- | --- | --- | --- | --- | --- |
| 只读大表格 | V-09 租约（千行）、V-17 贡献（千行增量）、V-30 账本（千行） | **✅ 够用**（服务端分页 + 筛选；不能连续扫读 10k 行） | ✅ 最舒服（虚拟滚动） | ✅ 分页 + 可选 load more | 分页是 S-9.2 明列策略；虚拟滚动会继承 ARIA grid 义务 |
| 实时流 | V-24 HTTP 交换（万行/实时）、V-26 承载会话、V-33 实时观测 | ❌ **不够**（每行 patch 打爆 DOM；暂停/回看/环形缓冲无解） | ✅ | ✅ **客户端岛**（SSE 收 + 环形缓冲 + 暂停/回看） | S-12.5 要求可暂停/可回看/可定位到某一时刻；S-8.5 要求实时与历史分离 |
| 多步表单 | V-03 系统接入、V-04 导入导出、V-28 运行组合、V-38 授权、V-39 工坊 | ✅ **很适合**（每步一个 handler 返回片段；校验错误就地渲染） | ✅ 但更重（要客户端状态机） | ✅ 纯服务端 | 表单是 htmx 的原生场景；`hx-post` + `hx-target` 换片段 |
| 复杂编辑器 | D-RULE-01 规则语言、D-CFG-01 配置文本（`scope-inventory.md` §5 记 2 个） | ❌ 不够（CodeMirror/Monaco 类组件） | ✅ | ✅ **客户端岛包一层编辑器**，诊断结果仍由服务端返回片段 | 编辑器是第三方组件，与框架无关；关键是「诊断面板」用服务端渲染 |
| 拓扑图 | 5 个能力（L-NET-01、L-BPF-01、D-HOOK-01、D-NS-01、A-CRYPTO-01）；V-28 依赖图 | ❌ 不够 | ✅ | ✅ **客户端岛**（SVG/canvas） | 关系是主要信息 → 需要布局计算 |
| 双视图切换 | A 运维树（8 组 34 项）/ B 模型树（12+3），共享数据与写路径 | ✅ **天然优势** | ✅ 但要建映射层 | ✅ 纯服务端 | S-7.4 要求切换保持对象上下文 → 超媒体里这就是同一个 URL 的两个视图 |

### 5.2 39 视图逐个判定

**方法**：读 `view-inventory.md` 每视图的「数据量级 / 更新频率 / 主行动」三行（脚本抽取，[P]），按 §5.1 判据归类。**这是本文的判定，不是文档原文分类。**

| 归类 | 数量 | 视图 |
| --- | --- | --- |
| **H — 纯服务端渲染** | **18** | V-01 引导、V-02 登录、V-03 系统接入、V-04 导入导出、V-05 待处置、V-08 上联寻址、V-13 解析视图、V-14 本地名、V-15 权威区、V-16 查询解释、V-18 出口节点、V-20 订阅、V-21 证书、V-25 插件宿主、V-27 扩展目录、V-35 容器、V-36 动态 DNS、V-37 规则数据集 |
| **H+V — 服务端渲染 + 一个增强件** | **16** | V-06 能力目录（可展开行）、V-07 接口桥（拖拽/表单）、V-09 租约表（分页）、V-10 启动协调（十级证据树）、V-11 前缀 RA（矩阵）、V-12 分流策略（规则排序）、V-17 贡献投影（增量行）、V-19 分组健康（矩阵）、V-22 信任关系（矩阵）、V-23 反代规则（顺序）、V-29 资源 claim、V-30 账本（分页）、V-31 配置层（树）、V-34 录制回放（进度条）、V-38 协作授权（计划面板）、V-39 工坊（文件树 + 日志流） |
| **S — 必须客户端组件** | **5** | V-24 HTTP 交换、V-26 承载会话、V-28 运行组合（依赖图）、V-32 指标历史（图表）、V-33 实时观测 |

**读法（三条，按重要性排序）**：

1. **34/39（87%）可以服务端渲染，5/39（13%）必须客户端化。** 这与「数据密集就必须 SPA」的直觉相反。
2. **5 个 S 视图里有 3 个是纯只读观察器**（V-24、V-26、V-33），2 个是图形（V-28、V-32）。**没有一个 S 视图是写路径**——所有产生副作用的主行动（`view-inventory.md` 的「主行动」列）都落在 H 或 H+V 里。这对「危险操作必须逐项确认、计划先于执行」是好事：写路径全部在服务端渲染下，客户端岛无法绕过。
3. **但按工作量加权，比例会翻转。** 39 视图不平均：R-176 说 39/62 能力的主面是「列表-详情」，组件预算的重心是「高密度可筛选表格 + 统一详情抽屉 + 统一状态列」[P]。**表格这一个组件就占了大半工程量**，而它恰好是超媒体唯一必须让步的地方（分页而非虚拟滚动）。

### 5.3 评分维度逐项对比

用户给的七个维度，按 Loimi 的具体情况打分：

| 维度 | 超媒体（Rust SSR + htmx） | SPA（TS/React） | Rust-WASM（Leptos/Yew） | 混合（推荐） |
| --- | --- | --- | --- | --- |
| **1. 状态在哪** | **服务端**（URL 承载界面状态，零客户端状态机） | 客户端（+ 缓存失效策略） | 客户端（+ WASM 内存） | 服务端为主，5 个岛自带局部状态 |
| **2. 代码量** | **最少**：39 视图 = 39 个 handler + 模板；无 API 层、无类型复制、无客户端缓存。参照 Contexte −67%、奥运 8 周 [P] | 最多：API 层 + 客户端状态 + 组件 | 中多：同 SPA，外加自建组件库 6–11k 行 [`ui-tech-feasibility` §二.A] | 中：服务端 34 视图 + 5 个岛（约 1.5–3k 行 JS）[估] |
| **3. bug 面** | 消灭「前后端状态不一致」这一类；新增「不相邻区域不同步」（OOB/partial 可解）与「断线丢在途」（需 Last-Event-ID 重放） | 「状态同步」是首要 bug 源；另有缓存失效、乐观更新回滚 | 同 SPA，外加 WASM 边界与内存只增不减 | 两类 bug 各留一点，但各自范围小且可测 |
| **4. 构建复杂度** | **最低**：`cargo build` + 一个 12 KB vendored JS。无 node、无打包器、无 wasm target | 高：node + 打包器 + 类型生成 + 两套部署 | 最高：wasm32 + wasm-bindgen + trunk/cargo-leptos + SCSS 子模块（若用 `pwt`） | 中低：`cargo build` + 手写 JS（**不引构建链**） |
| **5. 与 Rust 融合度** | **最高**：格式化、状态词表、收敛投影、危险分级全在 Rust 且模板无法绕过（R-187/S-1.3 结构性成立） | 低：需 `ts-rs` 生成类型 + CI 禁令，仍可绕过 | 高但代价大：需自建组件库 | 高：同超媒体；岛只做像素 |
| **6. 实时能力** | SSE 可用（htmx 4 支持 `Last-Event-ID` 重放、重连退避/抖动、后台暂停）[P]；但高码率流必须客户端化 | ✅ 原生 | ✅ `gloo-net` 有 eventsource/websocket | ✅ SSE 收 → 岛内环形缓冲 |
| **7. 可测试性** | **最高**：服务端渲染的 HTML 可以用纯 HTTP 测试断言片段，不需要浏览器；与 Loimi 的「证据可复跑」文化一致 | 需要浏览器/E2E 或组件测试框架 | 需要 wasm 环境 | 34 视图纯 HTTP 测；5 个岛单独测 |

**加权结论**：在用户明确要求「只关注简单有效」的前提下，**维度 1/2/4/5/7 全部指向超媒体，只有维度 3 的一部分和维度 6 的高码率场景指向客户端**。而这两处恰好可以被 5 个岛隔离。

---

## 6. 推荐与理由

### 6.1 推荐：Rust 服务端渲染 + htmx + 5 个客户端岛

**具体形态**：

| 层 | 选择 | 依据 |
| --- | --- | --- |
| HTTP | `axum` 0.8 | 既有研究已选定；`Sse` 一等支持 |
| 模板 | **askama 0.16.1**（唯一选择；不引 maud） | 编译期检查 + 自动转义；67.2M 下载、2026-09 仍发版；maud 0.27 已 22 个月未发版（2025-02-02）[P] |
| 超媒体 | **htmx 4.0.2**（或锁 2.0.11） | 0BSD；12,042B brotli；morph 内置；`hx-partial`；`hx-sse` 支持重放 |
| 表格 | **服务端分页 + 服务端筛选/排序**，按 S-9.2 显式声明策略；可选 `intersect once` 加载更多 | 避免虚拟化 → 避免 ARIA grid 那组义务（T17/T18） |
| 客户端岛（5 个） | **原生 JS + 少量 Web Components**，不引构建链 | 岛只做像素，不做业务规则；Web Components 适合 `<relative-time>`、`<multi-mac-cell>` 这类叶子件 |
| 样式 | 设计令牌（CSS 变量）+ 自建组件层 | 用户明确「不必有组件库，可自建」 |
| 非 Rust 产物 | `htmx.min.js`（0BSD）+ `hx-sse.min.js`，vendored + `include_bytes!`，进来源/许可账本 | ADR-0002 只约束**自有源码**；第三方产物须登记 |

**5 个岛的具体清单**：

| 岛 | 服务视图 | 内容 | 估行数 |
| --- | --- | --- | --- |
| `live-stream` | V-24、V-26、V-33 | SSE 收 → 环形缓冲（参考 300 秒/1024 帧）→ 暂停/回看/定位；慢订阅者断开 | 400–700 [估] |
| `chart` | V-32 | 分档降采样 + 覆盖范围/gap 可视化 | 300–500 [估] |
| `graph` | V-28 + 5 个拓扑能力 | 节点-连线布局 + 状态叠加 | 400–800 [估] |
| `editor` | D-RULE-01、D-CFG-01 | CodeMirror 包装 + 诊断由服务端片段回填 | 200–300 [估] |
| `table-enhance` | 所有 H+V 大表格 | 列宽拖拽、行展开、多选 shift-click（**不含虚拟化**） | 300–500 [估] |

**合计约 1.6–2.8k 行 JS/WC**，对照 `ui-tech-feasibility.md` 对 Rust-WASM 路线的「6–11k 行自研组件库」估算 [P/估]。

### 6.2 为什么不是纯超媒体

因为 5 个 S 视图不能硬塞。V-24/V-26/V-33 的「暂停、回看、定位到某一时刻」（S-12.5）与 V-32 的分档降采样、V-28 的图布局，都是**客户端状态机**，服务端渲染无法表达。把它们硬做成超媒体只有两条路：轮询（打爆带宽且违反「可定位到某一时刻」）或全量重渲染（打爆 DOM）。**承认边界比假装没有边界简单。**

### 6.3 为什么不是 SPA

三条，按权重：

1. **违反 ADR-0002 的字面要求**。R-120 原文「**UI 的自有程序源码同样必须使用 Rust**」[P]。手写 `.tsx` 是自有源码。这不是「解释一下」能绕过的——`ui-tech-feasibility.md` §4.3 已经诚实地说过这一点。
2. **R-187 在 SPA 下只能靠 CI 禁令，在 SSR 下是结构性的**。前者是「检查有没有违规」，后者是「没有违规的途径」。
3. **39 视图里 34 个在 SPA 下要多写一层（API + 客户端缓存 + 失效）而没有收益**。SPA 的收益在「富交互」，Loimi 的富交互只有 5 个视图。

### 6.4 为什么不是 Datastar

- 它把状态搬回客户端（signals + 每次全量上行），与「状态在服务端更简单」的判据相反；
- 生态量是 htmx 的 1–2%（周下载 700 vs 697,330）[P]；
- 无具名 Rust 生产部署 [P]；
- Pro 层是闭源、禁入公开仓库的商业依赖 [P]；
- 它唯一明显更强的地方（SSE 一等公民）在 htmx 4.x 已被补齐。

**若日后 htmx 的 SSE 扩展在 Loimi 的实测中不够用，Datastar 是合理的第二选择**——它的 Rust SDK 我已经实测可用，迁移面是「换前端属性语法 + 换 SSE 事件格式」，后端 handler 结构不变。

### 6.5 为什么不是 Leptos islands / Dioxus

- **Leptos**：islands 是真功能，但①要 `wasm32` + `cargo-leptos`，与「纯 cargo 主构建」摩擦；②166 KB WASM 换一个计数器，对后台不划算；③作者 2026-05 声明**轻维护、功能冻结** [P]。
- **Dioxus**：官方自述**不是 islands 架构**（"Dioxus employs the second approach"），且必须用 `dx` CLI 双 build [P]；团队 2026-09 被 Cognition acqui-hire，重心转向 Native [P]。
- **两者的共同问题**：它们解决的是「用 Rust 写响应式 UI」，而 Loimi 的问题不是「用什么语言写组件」，是「34 个视图不该有组件状态机」。

### 6.6 这个推荐要用户裁定的一件事

**ADR-0002 是否覆盖 vendored 第三方 JS？**

事实摆清楚（供裁定，本文不代替决定）：

- 约束原文：*"此要求覆盖网络、各协议、应用插件、管理及 UI 的**自有程序源码**"* [P]——限定词是「自有」。
- 推荐方案里**没有一行 Loimi 自有的 JS 业务代码**（5 个岛是少量手写 JS，如果这也算自有源码，则需另行裁定；可以把它们压到最小，或改写成 Rust→WASM，但那会重新引入 wasm 构建链）。
- vendored 的 `htmx.min.js` 是 **0BSD**（无署名义务）[P]，属第三方产物，与 crate 同性质。
- ADR 同时要求「构建审计须追踪自有与生成代码、嵌入产物及其来源，并单列外部库…的依赖关系」[P]——vendored JS 完全可以按这条登记。

**三个可选裁定，按对推荐方案的友好度排序**：

1. **（推荐）「自有源码」= Loimi 作者编写的代码；vendored 第三方产物按依赖登记**。→ 超媒体路线完全合规，5 个岛的手写 JS 需另议（可限制为「无业务规则的渲染增强」）。
2. **「自有源码」含手写 JS，但不含 vendored**。→ 5 个岛必须改写成 WASM 或降到零（例如实时流改为服务端预渲染 + 客户端仅做滚动，牺牲 S-12.5）。
3. **完全禁止 JS 文件**。→ 超媒体路线出局；但 Leptos islands 同样出局（水合脚本 + wasm-bindgen glue 都是 JS），只剩纯 SPA/WASM，而那违反 R-120。**这个选项自相矛盾，不建议。**

### 6.7 迁移路径与触发条件

**若结论不变**：无需迁移。
**若日后要换渲染层**：数据契约（`data-contract.md`）、地址约定（S-7.5）、状态词表都在 Rust 侧；渲染层是唯一可整体替换的层——这是推荐方案的隐性期权。
**若日后要换掉 htmx**（例如转向 Datastar 或自研）：只换模板里的属性与 SSE 事件格式，handler 结构不变。

**触发重新评估的条件**（任一满足）：
1. htmx 4.x 在 2027 年转正后仍出现破坏性变更；
2. 实测发现服务端分页在 V-09/V-30 的实际使用中不可接受（需先做可用性测试，不是先做虚拟化）；
3. 5 个岛的手写 JS 超过 3,500 行仍未覆盖；
4. Datastar 出现具名 Rust 生产部署且 Pro 条款放宽。

### 6.8 必须先做的 spike（3–5 天，不可跳过）

本文**没有跑起来过任何 Loimi 规模的界面**，以下四项是判定成立与否的前置条件：

1. **服务端分页表格**：V-09 形态（1,000 行租约 + 4 个筛选 + 排序 + 分页），测 P95 响应时间与「翻页/筛选」体感。**若分页不可接受，整个 §6.1 的表格策略要改回虚拟化，成本回到 `ui-tech-feasibility.md` 的估算。**
2. **htmx SSE 重放**：V-17 形态（千行 + watermark/cursor + 增量），断网 30 秒后重连，验证 `Last-Event-ID` 重放不重复不丢。
3. **OOB/partial 一致性**：V-06 形态（列表态收敛 + 详情态四面同屏），改详情后验证列表态同步（S-4.9）。
4. **岛与宿主的边界**：V-24 形态（实时流 + 暂停 + 回看），验证「岛内环形缓冲 + 宿主服务端渲染」的接口不泄漏业务规则。

**任一失败，回到 `ui-tech-feasibility.md` 的方案 D（Rust 逻辑 + TS 渲染 + 改 ADR）重新评估。**

---

## 参考文献

### 项目内文档（一手）

1. 视图清单（39 视图、13 项特质、数据量级） — [`docs/ui/view-inventory.md`](../ui/view-inventory.md)
2. 设计框架（113 标准；S-9.2 五策略、S-12.5 实时可暂停、S-4.9 收敛不改事实、S-7.4/S-7.5 地址） — [`docs/ui/design-framework.md`](../ui/design-framework.md)
3. 需求全集（R-120 全 Rust UI、R-176 组件重心、R-183 行高、R-186 六组件、R-187 十七类格式化） — [`docs/ui/requirements-mined.md`](../ui/requirements-mined.md)
4. 管理面六分类（列表-详情 39 / 单例 6 / 拓扑 5 / 矩阵 4 / 流 6 / 编辑器 2） — [`docs/ui/scope-inventory.md`](../ui/scope-inventory.md) §5
5. 信息架构（A 8 组 34 项 / B 12+3、路由约定） — [`docs/ui/information-architecture.md`](../ui/information-architecture.md)
6. 全 Rust 决定（覆盖「UI 的自有程序源码」） — [`docs/adr/0002-rust-source-and-reference-reuse.md`](../adr/0002-rust-source-and-reference-reuse.md)
7. 既有可行性研究（T3 虚拟滚动推论、§4.3 改 ADR 建议） — [`docs/research/ui-tech-feasibility.md`](./ui-tech-feasibility.md)
8. Rust-WASM 生态研究 — [`docs/research/rust-wasm-ui-landscape.md`](./rust-wasm-ui-landscape.md)
9. 业界设计标准（§2.2 分页 vs 虚拟滚动无共识、ARIA grid 义务、WCAG 2.2.2） — [`docs/research/webui-design-standards.md`](./webui-design-standards.md)
10. 插件合同（插件是原生 Rust 共享库、各有自己的业务视图） — [`docs/plugin-design.md`](../plugin-design.md) §2

### htmx（一手，本文实际抓取）

11. 主文档（属性、swap、OOB、同步、历史、安全、CSP、验证） — https://htmx.org/docs/
12. **htmx 4.0 文档站（morph、`<hx-partial>`、`hx-live`、CSP）** — https://four.htmx.org/docs
13. **htmx 4 扩展清单（`hx-sse`/`hx-ws`/`hx-live`/`hx-csp`/`hx-partial`/`hx-ptag`/`hx-targets`）** — https://four.htmx.org/extensions
14. **`hx-sse`（`Last-Event-ID` 重放、重连退避/抖动、`pauseOnBackground`、fetch+ReadableStream）** — https://four.htmx.org/extensions/hx-sse
15. htmx 4 morphing 指南（idiomorph 内置、`innerMorph`/`outerMorph`） — https://four.htmx.org/docs/morphing-swaps-guide
16. htmx 4 hx-live 指南 — https://four.htmx.org/docs/hx-live-guide
17. **官网 NEWS（4.0 已发布但未标 latest，2027 才转正）** — https://htmx.org/
18. 2.x SSE 扩展（`sse-connect`/`sse-swap`） — https://htmx.org/extensions/sse/
19. 2.x WebSocket 扩展 — https://htmx.org/extensions/ws/
20. **《When Should You Use Hypermedia?》（官方负面清单）** — https://htmx.org/essays/when-to-use-hypermedia/
21. **《Does Hypermedia Scale?》（作者自认团队规模未验证、深度客户端特性不适配）** — https://htmx.org/essays/does-hypermedia-scale/
22. **《Building Critical Infrastructure with htmx: Paris 2024 Olympics》（生产案例）** — https://htmx.org/essays/paris-2024-olympics-htmx-network-automation/
23. **《A Real World React → htmx Port》（Contexte，−67% 代码）** — https://htmx.org/essays/a-real-world-react-to-htmx-port/
24. **《Why Gumroad Didn't Choose htmx》（反面生产证据）** — https://htmx.org/essays/why-gumroad-didnt-choose-htmx/
25. **《htmx sucks》（官方收录的批评合集）** — https://htmx.org/essays/htmx-sucks/
26. 《10 Tips For Building SSR/HDA applications》（Tip 6 避免 modal、Tip 8 islands of interactivity、Tip 9 该脚本就脚本） — https://htmx.org/essays/10-tips-for-ssr-hda-apps/
27. 《Locality of Behaviour》 — https://htmx.org/essays/locality-of-behaviour/
28. 《Complexity Budget》 — https://htmx.org/essays/complexity-budget/
29. 《Web Components Work Great with htmx》 — https://htmx.org/essays/webcomponents-work-great/
30. Infinite Scroll 示例（`revealed`） — https://htmx.org/examples/infinite-scroll/
31. `hx-trigger` 文档（`revealed` vs `intersect once` 警告） — https://htmx.org/attributes/hx-trigger/
32. Inline Validation 示例（表单校验返回片段） — https://htmx.org/examples/inline-validation/
33. 安全基础 — https://htmx.org/essays/web-security-basics-with-htmx/
34. GitHub 仓库（49,671★ / 1,903 fork / 336 open issues） — https://github.com/bigskysoftware/htmx
35. npm `htmx.org`（2.0.11 latest、4.0.2 next；近一周 697,330 次下载） — https://registry.npmjs.org/htmx.org · https://api.npmjs.org/downloads/point/last-week/htmx.org
36. jsDelivr stats（`htmx.org@2.0.11` 近 30 天 2,569,774 命中） — https://data.jsdelivr.com/v1/stats/packages/npm/htmx.org@2.0.11?period=month

### Datastar（一手，本文实际抓取并编译验证）

37. 首页（"single 12.52 KiB file"、"backend-driven frontends"） — https://data-star.dev/
38. Getting Started（`data-*`、patch elements/signals、SSE 事件格式） — https://data-star.dev/guide/getting_started
39. **Reactive Signals（signals 是「frontend state」）** — https://data-star.dev/guide/reactive_signals
40. **Backend Requests（"all signals … in every request … This is by design"；Rust 无示例）** — https://data-star.dev/guide/backend_requests
41. **The Tao of Datastar（"Most state should live in the backend"、"Use Signals Sparingly"、反对 optimistic UI、Accessibility 自负）** — https://data-star.dev/guide/the_tao_of_datastar
42. Reference（属性/动作/SSE 事件；Pro 属性 10 项） — https://data-star.dev/reference/
43. **Security（默认 `Function()` + `unsafe-eval`；CSP nonce 模式；不 sanitize 表达式）** — https://data-star.dev/reference/security
44. SDK 清单（Rust 在列） — https://data-star.dev/reference/sdks
45. **Pro 定价与限制（$349/$1,299；禁入公开仓库）** — https://data-star.dev/pro
46. Star Federation（2–3 名核心维护者） — https://data-star.dev/star_federation
47. GitHub 仓库（5,283★ / 220 fork / 13 open issues / MIT / 默认分支 develop） — https://github.com/starfederation/datastar
48. **Rust SDK 仓库（axum/actix/rocket/warp；93★）** — https://github.com/starfederation/datastar-rust
49. crates.io `datastar` 0.4.3（207,382 累计 / 120,549 近 90 天） — https://crates.io/api/v1/crates/datastar
50. docs.rs `datastar`（PatchElements/PatchSignals/ExecuteScript/ReadSignals） — https://docs.rs/datastar/latest/datastar/
51. bundle 1.0.5（本文实测 35,673B → brotli 12,821B） — https://cdn.jsdelivr.net/gh/starfederation/datastar@1.0.5/bundles/datastar.js
52. LICENSE.md（MIT，Copyright © Star Federation） — https://raw.githubusercontent.com/starfederation/datastar/main/LICENSE.md
53. **社区《Production Considerations》（RC 期破坏性变更、bundle 不可复现、SSE 重连丢状态、HTTP/1.1 六连接、XSS 自负）** — https://alvarolm.github.io/datastar-resources/docs/considerations.html
54. npm `@starfederation/datastar`（最新 1.0.0-beta.11 且 deprecated；近一周 700 次下载） — https://registry.npmjs.org/@starfederation/datastar
55. jsDelivr stats（`datastar@1.0.5` 近 30 天 174,066 命中） — https://data.jsdelivr.com/v1/stats/packages/gh/starfederation/datastar@1.0.5?period=month
56. ProPublica 非营利记录（Star Federation，年收入 $80,704） — https://projects.propublica.org/nonprofits/api/v2/organizations/334427223.json

### Rust 模板与 SSR（一手）

57. askama 0.16.1（67.2M 下载；编译期检查；默认转义） — https://crates.io/crates/askama · https://github.com/askama-rs/askama
58. maud 0.27.0（9.55M 下载；默认转义） — https://crates.io/crates/maud · https://maud.lambda.xyz/text-escaping.html
59. askama 性能建议（`askama_derive` opt-level） — https://github.com/askama-rs/askama/blob/main/book/src/performance.md
60. minijinja 3.1.0（运行期；默认静默未定义变量） — https://crates.io/crates/minijinja
61. `axum-htmx` 0.8.1（306k 下载；请求头 extractor + 响应头 responder） — https://crates.io/crates/axum-htmx
62. `actix-htmx` 0.4.1（627k 下载） — https://crates.io/crates/actix-htmx
63. axum `Sse` API — https://docs.rs/axum/latest/axum/response/sse/struct.Sse.html
64. **Leptos islands 指南（`#[island]`、`<leptos-island data-component data-props>`、24/166/355 KB、Present Limitations）** — https://book.leptos.dev/islands.html
65. `#[island]` 宏文档 — https://docs.rs/leptos/0.8.23/leptos/attr.island.html
66. **Leptos 维护状态（作者 2026-05-08 声明轻维护，issue Open 且 pinned）** — https://github.com/leptos-rs/leptos/issues/4707
67. Dioxus SSR（官方自述**不是** islands 架构） — https://dioxuslabs.com/learn/0.7/essentials/fullstack/ssr
68. Dioxus 项目设置（需 `dx` CLI + `wasm32-unknown-unknown`） — https://dioxuslabs.com/learn/0.7/essentials/fullstack/project_setup
69. Dioxus server functions — https://dioxuslabs.com/learn/0.7/essentials/fullstack/server_functions
70. Dioxus 加入 Cognition — https://dioxuslabs.com/blog/joining-cognition/
71. MDN `content-visibility`（伪虚拟滚动） — https://developer.mozilla.org/en-US/docs/Web/CSS/content-visibility

### Web Components（一手）

72. MDN Web Components — https://developer.mozilla.org/en-US/docs/Web/API/Web_components
73. WHATWG HTML scripting（声明式 shadow DOM、`shadowrootmode` 流式解析） — https://html.spec.whatwg.org/multipage/scripting.html
74. caniuse 声明式 shadow DOM（96.27%） — https://caniuse.com/declarative-shadow-dom
75. web.dev 声明式 shadow DOM（Baseline 2024-08-05） — https://web.dev/articles/declarative-shadow-dom
76. MDN `ElementInternals`（手写 aria 镜像） — https://developer.mozilla.org/en-US/docs/Web/API/ElementInternals
77. MDN `attachInternals`（form-associated custom element） — https://developer.mozilla.org/en-US/docs/Web/API/HTMLElement/attachInternals
78. WICG Reference Target 提案（跨 shadow 的 ARIA，未发布） — https://github.com/WICG/webcomponents/blob/gh-pages/proposals/reference-target-explainer.md
79. CSS Shadow Parts 1（`::part()` 限制） — https://drafts.csswg.org/css-shadow-1/
80. WCAG 4.1.2 Name, Role, Value — https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html
81. GitHub Elements（17 个开源 custom elements） — https://github.com/github/github-elements
82. Home Assistant `ha-data-table`（产品级虚拟滚动 WC 表格） — https://github.com/home-assistant/frontend/blob/master/src/components/data-table/ha-data-table.ts
83. Web Awesome 组件与 Pro 划分（Data Grid 属 Pro） — https://webawesome.com/docs/components/
84. Web Awesome SSR（"progressive enhancement 不是目标"、dir 继承问题） — https://webawesome.com/docs/ssr
85. Shoelace 仓库（已 sunset） — https://github.com/shoelace-style/shoelace
86. Adobe Spectrum Web Components — https://opensource.adobe.com/spectrum-web-components/
87. Vaadin Grid（唯一成熟 WC 数据网格；自带 a11y 限制说明） — https://vaadin.com/docs/latest/components/grid
88. `tachys::html::element::custom`（Leptos 对带连字符 tag 的处理） — https://docs.rs/tachys/latest/tachys/html/element/fn.custom.html

### 服务端驱动 UI（一手）

89. Shopify remote-dom（MIT，2.90M/月；白名单「不是隔离策略」） — https://github.com/Shopify/remote-dom
90. `@remote-dom/core` README — https://raw.githubusercontent.com/Shopify/remote-dom/main/packages/core/README.md
91. Shopify Checkout UI extensions（remote-dom + Web Worker 沙箱，生产证据） — https://shopify.dev/docs/api/checkout-ui-extensions
92. Hyperview（HXML） — https://hyperview.org/
93. JSON Forms（JSON Schema 驱动表单，MIT 3.8.0） — https://jsonforms.io/
94. **Flutter rfw（官方自述「整个应用搬到这个模型 won't work」）** — https://pub.dev/packages/rfw
95. htmx《Hypermedia-Driven Applications》 — https://htmx.org/essays/hypermedia-driven-applications/
96. Phoenix LiveView（形态 (c)：服务端持状态 + 客户端 diff） — https://hexdocs.pm/phoenix_live_view/welcome.html
97. `schemars` 1.2.3（733M，Rust 类型 → JSON Schema） — https://crates.io/crates/schemars
98. `jsonschema` 0.64.1（139M，校验） — https://crates.io/crates/jsonschema
99. MDN 约束校验 API（自定义控件须手写 `setCustomValidity`） — https://developer.mozilla.org/en-US/docs/Web/HTML/Guides/Constraint_validation

### 规范（一手）

100. WCAG 2.2.2 Pause, Stop, Hide（Level A） — https://www.w3.org/WAI/WCAG22/#pause-stop-hide
101. WAI-ARIA APG：grid 与 table 属性（`aria-rowcount`/`aria-rowindex`/`aria-colcount`） — https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/
102. WAI-ARIA APG：table 模式（"authors are strongly encouraged to use a native HTML table element whenever possible"） — https://www.w3.org/WAI/ARIA/apg/patterns/table/

### 二手（仅作旁证，未作承重证据）

103. [S] Datastar Pro 付费墙争议（HN 45536618） — https://news.ycombinator.com/item?id=45536618
104. [S] Datastar 首次使用印象 — https://chrismalek.me/posts/data-star-first-impressions/
105. [S] Aalto 2026 论文：Datastar / Hotwire / htmx / SPA 对比 — https://aaltodoc.aalto.fi/items/f9a9ee39-b043-40da-87c1-d04950035bda
106. [S] SDUI 权衡（渲染器集中化风险） — https://miniwall.app/blog/server-driven-ui-trade-offs

---

### 附：未能验证的事项

- **Loimi 规模下的分页表格实测**：未执行。§6.8 的 spike 1 不可跳过。
- **htmx 4.x 在 2027 年转正前的实际生产采用**：`[NV]`——4.0.0 发布于 2026-08-28，至今 3 个月，尚无第三方生产报告。
- **htmx 4 的 `hx-sse` 在高码率（>1000 事件/秒）下的表现**：`[NV]`，官方未给基准，本文未测。
- **Datastar issue #900（SSE 重连发送初始 signals）的当前状态**：GitHub API 在本文研究期间触发限流，只能确认页面已 CLOSED [P]，但未读到修复说明。
- **`axum-htmx` 0.8.1 与 htmx 4.x 的兼容性**：`[NV]`——它是头处理工具，理论上与 htmx 版本无关，但未实测 htmx 4 的新响应头（如 `<hx-partial>` 相关）。
- **Web Awesome Data Grid（Pro）的实际质量**：`[NV]`——付费闭源，无法评估。
- **§5.2 的 39 视图归类**：本文判定，非文档原文分类；若某视图的实际交互与 `view-inventory.md` 的「主行动」行描述不符，归类需重做。
- **§6.1 的岛行数估算**：`[估]`，非实测。
