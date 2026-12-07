# 自托管管理面板的离线与生存能力研究

状态：**设计研究，未实现、未跑过任何 SW 或 Leptos 应用**。本文回答一个问题：**当 Loimi 管理面板所管理的东西本身不可用（或网络断了）时，这个面板如何最大限度保持可用；在这个前提下，SSR 还能不能用、怎么用。**

上游依据：[`design-framework.md`](./design-framework.md)（**本文写作时**为 10 原则 / 14 维度 / 120 标准；第四轮整合后为 **10 / 15 / 128**，见文末整合状态注记）、[`view-inventory.md`](./view-inventory.md)（39 视图）、[`data-contract.md`](./data-contract.md)（唯一标识与状态词表）、[`../research/ui-framework-selection.md`](../research/ui-framework-selection.md)（Leptos SSR + islands 已定）、[`../research/hypermedia-routes.md`](../research/hypermedia-routes.md)、[`../models/management/design.md`](../models/management/design.md)（operation 账本、plan/apply/inspect）、[`../runtime-composition.md`](../runtime-composition.md)（多可写入口、控制面自恢复）。

**证据等级**（沿用前序研究标记法）：`[P]` 一手已验证（我实际读到的官方文档/规范/源码原文）· `[S]` 二手 · `[NV]` 未验证（明确说明未验证的是什么）· `[估]` 本文的工程量或数值估算，非实测。

**本文的边界**：只裁决"离线能力与生存能力应当做成什么样"，不裁决任何一条既有标准是否合理（`design-framework.md` §6 纪律 1）；与已有标准冲突之处登记为冲突，不降级标准。不设计像素，不写实现代码。

**本文自己执行过的验证**（区别于引用）：

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| 39 视图分级计数 | 对 §2.5 表逐行统计 | L0=6 / L1=18 / L2=15，合计 39（脚本核对，无二义） |
| 交叉引用一致性 | 正则抽取全部 `O-*` 与 `S-*` 引用，与定义处比对 | 17 条 O 原则全部有定义、无悬空引用；`S-3.13` 在本文写作时**尚不存在**（§7.3 标明为"建议新增"）——**第四轮整合后已新增，见文末整合状态注记** |
| 本地链接可达性 | 对 7 条相对路径逐一 `test -f` | 全部存在 |
| 正文 URL 与参考文献对账 | 抽取正文全部 URL，与参考文献节比对 | 0 条正文 URL 缺席（早期版本有 2 条，已修） |
| rpcd 计时器主张 | 直接抓取 rpcd 源码 `include/rpcd/uci.h` | 确认 `#define RPC_APPLY_TIMEOUT 60`、`RPC_SNAPSHOT_FILES`/`RPC_SNAPSHOT_DELTA` |
| OPNsense 删除主张 | 直接抓取被删代码的 `.patch` | 确认 `rollback_timer.php` 的 `sleep(1)` 循环、PR #10411 的删除理由引文 |
| 503 语义 | 抓取 RFC 9110 正文 | **503 小节正文在抓取中被截断，只取到节号**；已在正文与参考文献如实标注，未冒充逐字引用 |

**没有做的验证（必须说清）**：本文**没有**实现任何 Service Worker、**没有**跑过任何 Leptos 应用、**没有**实测快照 JSON 的体积与提取复杂度、**没有**在任何浏览器里验证过离线回退。所有"应当"类陈述都是设计推导，不是运行结果。

> **整合状态（2026-12-06，第四轮）**：本文的可判定部分已进入 [`design-framework.md`](./design-framework.md) 与 [`view-inventory.md`](./view-inventory.md)——`P-1` 追加判定、`S-9.3` 五分、新增 `S-3.13`、新增维度 **3.15 证据通道失效**（`S-15.1`–`S-15.7`）、`F-13`/`F-14`、`U-17`–`U-20`、视图总表**离线等级列**（39 行全部填充）。**实现路径部分（§4、§8）没有被搬运**，仍留在本文。逐条映射与判断依据见 [`integrate-round4.md`](./integrate-round4.md)。本文结论未被改写。
>
> **第五轮的加严（2026-12-06）**：`browser-resident-architecture.md` §7.3 行 3 要求把本文 **§4.4 从"SW 缓存错配"扩到"构建期产物错配"**，改动已落在 §4.4 原位（标题、加严段、要求 1/3/5）。**§2.2–§2.6 的 L0–L4 分级与 39 个视图的等级值一个都未改动**（该研究 §7.1 判定分级架构中立）。**S-15.7 已在框架侧加严**（本地 SQLite 加密声明、导出包脱敏/加密二选一、清除可验证），框架侧新增 `S-15.8`（离线包自述）；本文的 O 原则清单未动（O-1–O-17 仍是 17 条）。逐条记录见 [`integrate-round5.md`](./integrate-round5.md)。

---

## 0. 问题的特殊性（自指）

### 0.1 一句话

**这个面板的证据通道与被管理的对象共享命运，而"管理动作恰好是切断该通道的最常见原因"。**

这不是"离线 Web 应用"的一般问题。一般离线应用的失败原因是"用户离开了网络"；Loimi 的失败原因是**用户刚刚做了一件正确的事**（重启网关、改网络配置、切换管理入口），导致自己失去了继续管理的通道。前者是环境问题，后者是**产品自己制造的、可预期的、由成功操作触发的中断**。

### 0.2 五个失败拓扑（必须分开，因为可恢复性完全不同）

| 代号 | 拓扑 | 触发者 | 面板是否活着 | 可预测性 | 恢复路径 |
| --- | --- | --- | --- | --- | --- |
| **T1 计划内中断** | 用户主动重启网关 / 停用当前 HTTP 入口 / 切换 listener | 用户 | 否（随进程一起停） | **完全可预测**（是操作的一部分） | 时间：等它起来 |
| **T2 配置致失联** | 防火墙、路由、上联地址、DNS 改错，切断管理与被管理之间的路径 | 用户（间接） | 可能是（进程活着，路径死了） | 可预测（计划里应已标注） | 倒计时回滚（§3.2） |
| **T3 崩溃** | 进程 panic、内核问题、硬件、断电 | 无 | 否 | 不可预测 | 只能物理接触或看门狗 |
| **T4 本地网络断** | 管理员自己的网络/WiFi/VPN 掉了 | 环境 | 是（网关可能完好） | 不可预测 | 等本地网络恢复 |
| **T5 数据面故障** | 网关进程活着但某项能力坏了（eBPF 卡死、dnsmasq 崩溃、map 满） | 系统 | **是，且面板完全正常** | 不可预测 | 正常管理路径（这条不是离线问题，但要与 T3 区分） |

**这张表的用途**：后面每一条设计要求都必须指名它服务哪个拓扑。凡不能指名者，是空话。

**关键观察**：T1/T2 是**唯一可以由产品设计大幅改善的两类**，而它们恰好是自托管网络设备最常见的事故形态。T3/T4 有物理上限，本文会明确说清上限在哪。T5 不是离线问题但必须与 T3 在界面上区分——**否则用户会在"面板正常但网关功能坏了"时误以为一切正常**。

### 0.3 为什么"自指"让常规解法失效

三条常规解法在这里全部失效，失效原因不同：

1. **"把面板做成 PWA，Service Worker 缓存就离线了"** —— 部分成立，但只解决 T1/T3 的**外壳**。它无法解决：SSR 页面每页 HTML 都不同因此难以预缓存（§1.2）；写操作在服务端不存在时物理上无法执行（§2.1）；T2 的回滚定时器如果放在被切断的进程里就永远不触发（§3.2.3）。
2. **"把面板拆成独立进程，网关重启不影响面板"** —— 这是正确的**方向**，但它改变了失败拓扑而不是消除它：独立进程仍然要读网关的状态（读不到时怎么办），仍然要与网关在同一台机器上（同机断电时一起死），并且**独立进程能不能替用户把网关救回来**是一个必须单独设计的能力，不是拆进程就自动获得。
3. **"离线时降级为只读"** —— 方向正确，但"只读"这个词太粗。本研究的核心结论之一（§2.2）是：**只读不是一个等级，而是至少三个等级**，三者能提供的价值相差一个数量级，而它们的实现成本几乎相同——差别在于**是否在设计阶段就决定把快照存下来**。

### 0.4 与前序文档的关系：一个被漏掉的评估维度

`../research/ui-framework-selection.md` 的评估维度 D1–D8 **没有"离线可缓存性"这一项**。它的结论"33/39 视图服务端渲染严格更简单"是按**首屏成本与客户端状态量**排序得出的[P：该文 §3.4.2]。这个结论本身成立，但它在离线议题上有**结构性代价**，而该文未计入：

> 服务端渲染 = 把业务数据烧进 HTML 返回 = 每页 HTML 都不同 = **HTML 不可预缓存**。

也就是说：**"服务端渲染更简单"与"离线可缓存"是同一个架构决定的正面与反面**。本文 §8 给出把两者同时拿到的具体形态。

同样，`../research/hypermedia-routes.md` 记录了 htmx 官方负面清单里的原话"要求完全离线功能时，超媒体不是可接受方案"[P：该文 §二 引 htmx `when-to-use-hypermedia`]。该文当时的处理是把这条当作"Loimi 不属于这类"，因为 Loimi 只有 5 个客户端岛。**按本研究，这个处理需要修正**：Loimi 不是"不需要离线"，而是"离线需求集中在最关键时刻"。这条对 htmx 的否决理由**确实命中 Loimi**，只是命中的不是"日常交互"，是"事故时刻"。

---

## 1. SSR 与离线的矛盾

### 1.1 先拆开"SSR 不可用"到底是哪一步不可用

SSR 应用在服务端不可用时，失败发生在**三个互相独立的环节**，各有不同的解法：

| 环节 | 在线时的机制 | 服务端不可用时 | 能否被 Service Worker 救 |
| --- | --- | --- | --- |
| **E1 首屏文档** | GET `/path` → 服务端渲染完整 HTML | 连接失败 / 超时 / 5xx → **白屏或浏览器错误页** | **能**（HTML 就是一个 HTTP 响应，可被 SW 缓存） |
| **E2 导航** | islands 模式下默认无客户端路由，每次导航是**新文档请求** | 同 E1，且**只有被缓存过的 URL 能开** | **部分能**（未缓存 URL 仍失败） |
| **E3 数据** | 数据在 SSR 时已烧进 HTML；6 个岛另走 SSE/WS 拉流 | 数据停在最后一次渲染时刻，岛断流 | **不能**（需要另立存储，见 §4.2） |
| **E4 水合与交互** | WASM + JS glue + islands 的 props JSON | 若资源已缓存，可水合；但水合完也没有新数据 | **能**（但如果 HTML 与 WASM 版本错配则**有害**，见 §1.3） |

**这张表本身就是一个结论**：说"SSR 应用离线不可用"是含糊的。**E1/E2/E4 是缓存问题，可解；E3 是数据问题，必须用另一套机制（IndexedDB 快照），而它与 SSR 无关——CSR 应用一样要解决。** 所以真正的矛盾只在 E1/E2 上，而 E1/E2 恰恰是 SW 最擅长的地方。

### 1.2 真正的矛盾：SSR 让 HTML 成为动态产物

一般 SPA 的离线缓存策略是"预缓存 app shell"——因为 shell 是静态的，数据走 API。SSR 把这个分界打破了：

```
SPA:   HTML(静态壳) + JSON(动态数据)   →  壳可预缓存，数据可另存
SSR:   HTML(壳 + 数据融在一起)          →  整页都是动态的，不可预缓存
```

官方的缓存指导确实以"静态资源 vs 动态响应"为分界：workbox/web.dev 的 "on install as a dependency" 策略明确适用于 *"CSS, images, fonts, JS, templates… basically anything you'd consider static to that version of your site"*[P：[The Offline Cookbook](https://web.dev/articles/offline-cookbook)]。**SSR 的业务页面不在这个分类里的任何一格**：它既不是静态资源，也不是可以 stale-while-revalidate 的"数据"（它是 HTML，缓存了会连状态词、时间戳、判断结论一起冻住）。

**而且官方对"缓存导航 HTML"这件事是有明确态度的，且是"不要"**：

> *"As a general rule, do not use long-lived Cache-Control headers to cache the HTML response for a navigation request. They should normally be satisfied via the network, with `Cache-Control: no-cache`, to ensure that the HTML, along with the chain of subsequent network requests, is (reasonably) fresh."*
> — [web.dev: Handling navigation requests](https://web.dev/articles/handling-navigation-requests) `[P]`

而 app shell 模式——即"离线缓存 HTML"的标准答案——有**明确的前提条件**：

> *"This HTML should be bare-bones, consisting of, perhaps, a generic loading indicator or skeleton content."* `[P]` 同上

**这两句合起来构成对本方案的直接否决**：Leptos SSR 返回的 HTML 已把设备当前状态、表单值、nonce、资源版本号渲染进去——**它不是骨架，它是内容**。缓存它得到"陈旧状态 + 陈旧表单结构"，不是"等待水合的壳"。

**这是本文认定的一号技术障碍**，且它不是"SSR 不够好"，而是**SSR 的产物格式（HTML）不适合做快照载体**。解法见 §4.3（"壳 + 自描述快照 + 通用离线渲染器"）——本质是：**把 SSR 的 HTML 拆成"可缓存的壳"与"可独立存储的快照"两份产物，让官方策略的适用条件重新成立。**

### 1.3 已有页面能保留多少功能——按完整性分级（不是按百分比）

对"服务端不可用时，一个**已经打开并已水合**的页面还能做什么"这个问题，本文给出一个可判定的分解。设页面 P 持有：

| 能力 | 依赖 | 服务端不可用时 | 条件 |
| --- | --- | --- | --- |
| **C1 已渲染内容的阅读** | 无（DOM 已在内存） | **保留** | 页面未被刷新；刷新后回落到 §1.1 的 E1 |
| **C2 本地交互**（排序、筛选、展开详情、切换 tab、复制字段） | 仅 DOM + 已在内存的数据 | **保留** | 排序/筛选是**客户端对已有集合**做的。若原本就是"服务端排序/筛选"（33 个 SSR 视图的做法），则**只有当前已渲染的这一页数据可交互**，翻页即失败 |
| **C3 本地导航**（点击列表行看详情） | islands 模式默认**无客户端路由** | **丢失** | 除非上 `islands-router`；见 [Leptos 官方 islands 指南](https://book.leptos.dev/islands.html)：islands 模式"you lose access to the conveniences of client-side routing"，`islands_router` 需要额外 JS[P] |
| **C4 实时流**（V-24/V-26/V-33） | SSE/WS 到服务端 | **丢失** | 断流；最后一次环形缓冲内容可回看 |
| **C5 水合新岛屿**（首次进入某区域时懒水合） | 需 WASM 资源；已缓存则不需网络 | **保留** | 前提：WASM/JS 与当前 HTML **版本一致** |
| **C6 写操作** | 需服务端 | **丢失（物理）** | 只能暂存为草稿（§2.2 L3），恢复后经原 plan/apply 路径重放 |
| **C7 重新查询**（`unknown` 的"重新查询"入口） | 需服务端 | **丢失** | 这正是 `S-2.1` 要求的入口，离线时它必然失效——**必须在界面上明说，而不是留一个点了没反应的按钮** |

**三条由此得到的硬结论**：

1. **C2 决定了"服务端分页/排序"在离线时的损失比预期大**。33 个视图采用服务端分页，在线时省事，离线时"只能看当前页"。**这不是致命缺陷，但必须如实表达**：离线快照必须标注"这是第 N 页 / 共 M 行中的哪一页"，不能让用户以为看到的是全集。
2. **C3 是一个被低估的损失**。`information-architecture.md` 与 `view-inventory.md` 的整套设计建立在"对象有稳定地址、可深链、可后退"之上[P：`S-7.5`、`information-architecture.md` §4]。islands 模式默认**丢掉客户端路由**，意味着离线时"点进详情"这条路是断的。**若把"离线可导航"列为需求，`islands-router` 就不是可选优化而是必选**——代价是每个页面多一份 JS，且它本身仍是"fetch 新 SSR 页面再 diff"，在服务端不可用时**依然失败**[P]。
3. **C6 物理无解**。任何"离线写"都不是写，是"暂存意图"。本文 §2.2 把 L3 严格定义为"暂存 + 恢复后经同一路径重放 + 重放前重新校验"，**不是"离线执行"**。把 L3 说成"离线也能改配置"是本文明确反对的表述。

### 1.4 "享受 SSR 首屏性能"与"保留离线能力"如何同时成立

先削弱一个默认假设：**SSR 的首屏性能收益，在 Loimi 这类产品上价值有限**。

`../research/ui-framework-selection.md` 已记录运维台是"长期开着的页面（数小时到数天）"[P：该文 §3.5]。首屏只发生一次，离线发生在最需要的时刻。把这两件事放在同一个天平上：

| 事件 | 发生频次 | 发生时机 | 代价 |
| --- | --- | --- | --- |
| 首屏渲染 | 每次打开一次 | 一切正常时 | 数百毫秒 |
| 需要离线能力 | 每次事故 | **系统坏了，管理员最需要信息时** | 完全失去管理能力 |

**所以正确的排序不是"SSR 性能 vs 离线"，而是"离线是约束，SSR 是满足该约束下的优化"。** 本文的立场与用户原话一致：**保障离线能力的前提下使用 SSR**。

在这个前提下，两者能同时拿到的具体形态是：

> **SSR 负责"在线时的最优呈现"，Service Worker + 结构化快照负责"离线时的次优但不虚假的呈现"，两者共用同一份数据契约。**

这要求一个本文反复引用的前提：**每个视图必须能输出一份自描述的结构化快照**（§4.3）。有了它：
- 在线：SSR 用快照渲染最佳布局（性能收益全额拿到）
- 离线：SW 返回缓存的壳，通用渲染器用 IndexedDB 里的快照渲染"快照态"（诚实、可用）
- 两者数据来自同一处 → 天然满足 `P-7`（同一对象一种叫法）与 `S-14.6`（呈现元数据随呈现可见）

**没有这份快照，SSR 与离线就是零和的**——因为 HTML 里那点数据取不出来，只能整页缓存，而整页缓存就是"冻结的谎言"（§1.3 的 C1 陷阱：界面显示"运行中"，实际网关已经死了两小时）。

---

## 2. 离线能力分级（L0–L4）

### 2.1 为什么需要一个"可判定的"分级

业界的 PWA 离线讨论通常用二分（在线/离线）或连续性描述（"渐进降级"）。这两种都不可判定：**"降级"到什么程度算合格？谁来判断？** Loimi 的框架要求每条标准可判定（`design-framework.md` §3.0），所以本节给出的分级必须满足：**给一个视图，能用三个可观测属性唯一算出它的等级**。

### 2.2 五个等级的定义

先明确分级的**对象**：等级描述的是"**网关不可达时，该视图还能给出什么**"。不是"页面能不能打开"，而是"打开之后那份东西值不值得信"。

| 级别 | 名称 | 能做什么 | 不能做什么 | 判定式 |
| --- | --- | --- | --- | --- |
| **L0** | 完全不可用 | 无任何有用输出；或只有"网关不可达"这一条事实 | 一切 | 无外壳缓存 **或** 视图的全部语义都要求服务端即时计算 |
| **L1** | 只读最后快照 | 显示**最后一次成功获取的完整数据**，并自述获取时刻与 revision | 翻页、排序（若原本服务端排序）、详情跳转、重新查询、任何写 | 外壳可缓存 ∧ 快照可序列化 ∧ 快照泄露风险可接受 |
| **L2** | 只读 + 历史 | 在 L1 之上，可看**多份快照**或**可由快照本地推演的时间量**（剩余到期、已过去时长、倒计时、变更前后对比） | 一切写 | L1 ∧ 存在 ≥2 份有时序意义的快照 **或** 存在可从单份快照 + 当前时钟推出的时间量 |
| **L3** | 本地暂存写 | 在 L2 之上，可把**写意图**存为草稿；恢复后草稿进入**同一 plan/apply 路径**，且必须重新校验 revision 与授权 | 离线执行、离线确认、离线授权、跳过 plan | L2 ∧ 该写可被表达为无副作用的意图 ∧ 意图可被幂等地重放或安全丢弃 |
| **L4** | 完全可用 | 离线时能力与在线等价 | — | **存在第二条不共享失败面的路径**（§2.4） |

### 2.3 三条必须写进定义的限制（否则分级会变成吹牛）

**限制一：L4 不是缓存等级，是架构等级。**
缓存做到底也只能到 L2/L3。**L4 的唯一来源是"另一条路径"**——不同进程、不同端口、不同网络路径、不同认证后端，至少有一项不同。这一条把 L4 从"努力目标"变成"是否做了工程设计"的判据，从而可判定。

**限制二：L3 不是"离线写"。**
写操作的实质是"服务端状态机接受了一个意图并落账"。网关不在时这件事**物理上不发生**。L3 的全部内容是：把意图安全地保存下来，**并在恢复后走完全相同的 `plan → apply` 路径**。任何"恢复后直接 apply 不用重新 plan"的实现都是错的，理由在 `../models/management/design.md`：计划有有效期，外部状态或 revision 变化后必须重新 plan[P：该文「候选计划」段 "计划有效期。外部状态或 revision 变化后必须重新 plan，不能以相同文本/hash 当作仍可执行"]。

**限制三：等级由"最低那一项"决定，不是平均值。**
一个视图的等级 = min(外壳可缓存性, 快照可缓存性, 写可排队性, 历史可得性)。**不允许"大部分功能都在"就声称高等级**——这是 `P-1`（界面不得比系统知道得更多）在离线议题上的直接应用。

### 2.4 L4 的物理基础：多可写入口（架构里已有，但未被当作离线能力）

`../runtime-composition.md` 与 `view-inventory.md` V-03 已经建立了"管理入口"这个模型：

- V-03 明确"入口必须表达：当前有几个可写入口、哪一个被选为'最后一个'、以及**为什么不能停用最后一个**"[P：`view-inventory.md:V-03`]
- `../models/management/design.md` 的"控制面自恢复"段写明："HTTP adapter 是唯一可写配置入口时，停用它的 plan 被拒绝；先启用并确认 CLI adapter，再切换 HTTP，保证进程内仍可 re-enable"[P]
- `../runtime-composition.md` §1：「任何停用组合都必须保留至少一个可热恢复配置输入，或明确拒绝关闭最后一个入口」[P]

**本文的判断：这条既有约束不是"安全约束"，它是 Loimi 离线生存能力的物理基础。** 只要"≥2 个可写入口"成立，并且这些入口**不共享失败面**，那么 T1/T2 中的一部分就可以从 L2 提到 L4：

| 入口组合 | 是否共享失败面 | 能救的拓扑 | 说明 |
| --- | --- | --- | --- |
| 同一进程的两个 HTTP listener（不同端口） | **共享**（同进程） | 无 | 进程死则全死；只能救"某端口被防火墙挡了" |
| 同机两个进程（HTTP adapter + CLI/PTY 进程） | **部分共享**（同机、同内核） | T1、T2 | 进程死一个另一个活；内核死则全死 |
| + 独立静态应急页（极小、无 SSR、无认证或独立认证） | 部分共享 | 只能"看见状态"，**不能完成 T2 的写恢复** | 只要那一个进程活着就能开。**U-19 已裁定不做**（`design-framework.md` §7.4 R-13）：只读形态不满足 L4 的「与在线等价」，因此**不得作为 L4 的物理基础**；可写形态等于第二个管理面，代价另行评估 |
| + 串口 / 物理 console | **不共享** | 全部，含 T3 | 唯一能救 T3 的路径 |

**这张表给出一个可判定的设计要求**：**声称支持 L4 的视图，必须指名它依赖哪一条带外路径，且该路径与主路径的失败面差异必须可列举。** 列不出来就是 L2。

**一个必须防的伪 L4（本文从云先例提炼的判据）**：**"不需要开放入站端口"不等于"带外"。** AWS SSM Session Manager 的卖点正是 *"secure node management without the need to open inbound ports, maintain bastion hosts, or manage SSH keys"*，但它 *"sends a message to SSM Agent to open the two-way connection"* —— **依赖实例内的 agent 活着且能出网**，因此它是**另一条同命的 in-band 通道**，不是 OOB[P：[AWS Session Manager](https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager.html)]。

判据：**一条路径若其成立需要"被管理的那个进程/agent 仍然能执行代码"，它就不是带外路径。** 用这条判据筛 Loimi 的候选路径：

| 候选 | 需要被管理进程活着？ | 判定 |
| --- | --- | --- |
| 同进程第二个 listener | **是** | 伪 L4 |
| 同机另一个进程（不依赖被管进程） | 否（只依赖内核与 init） | 可算带外（限 T1/T2） |
| SSM 式"无需入站端口"的 agent 通道 | **是** | 伪 L4 |
| 串口 / 物理 console | 否 | 真带外 |

**第二个判据：旁路必须在部署时就已启用，不能在事故中才想起。** 云厂商的先例全部印证这一点：Azure Serial Console 要求 *"Boot diagnostics must be enabled for the VM; A user account that uses password authentication must exist within the VM"*[P：[Azure serial console](https://learn.microsoft.com/en-us/troubleshoot/azure/virtual-machines/serial-console-overview)]；AWS *"Access to the serial console is not available by default. Your organization must grant account access … and configure IAM policies"*[P：[AWS EC2 serial console](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/ec2-serial-console.html)]；GCP *"By default, interactive serial port access is disabled."*[P：[GCP serial console](https://cloud.google.com/compute/docs/troubleshooting/troubleshooting-using-serial-console)]；systemd 的 `RuntimeWatchdogSec=` *"defaults to 0 (off)"*[P]。

**三家云 + 一个 init 系统，四处独立地默认关闭旁路。** 这不是巧合，是"安全默认"与"生存能力"的结构性冲突。**对 Loimi 的要求**：若提供串口/物理旁路，必须在**部署文档与首次引导（V-01）里就要求启用并验证**，而不是写成一个可选的进阶配置。否则它在事故时的可用率等于零。

### 2.5 39 个视图的分级建议

**分级方法**（可复跑）：对每个视图问四个问题，任一为否即降级：

1. **外壳可缓存？** —— 该视图是否有一个版本无关的骨架（标题、分区、状态列定义），且该骨架不含会过期的业务数据？→ 否 ⇒ L0
2. **快照可序列化？** —— 该视图的数据能否在"不含秘密明文、不含未授权证据"的前提下表达为自包含结构？→ 否 ⇒ L0/L1（取决于能否脱敏）
3. **快照有时序价值？** —— 是否有 ≥2 份有意义的历史，或单份快照 + 时钟能推出用户关心的量（到期、剩余、已过去多久）？→ 否 ⇒ 上限 L1
4. **写可排队？** —— 该视图的写是否能表达为"无副作用的意图"？→ 否 ⇒ 上限 L2

**外加两类硬上限**（不论上面四问结果）：

- **实时流视图上限 L0**：数据在离线时没有意义的瞬间（V-24/V-26/V-33）。
- **服务端即时计算视图上限 L0**：语义就是"现在算给你看"（V-16 判定链）。

| 视图 | 名称 | 建议等级 | 降级/升级的决定性理由 |
| --- | --- | --- | --- |
| V-01 | 首次引导 | **L0** | 引导只存在于"系统中没有管理员"这一状态，而该状态**只能从服务端得知**。离线时无法知道该不该显示它。且 token 只在启动日志里[P：`view-inventory.md:V-01`]。**任何缓存都会造成"向已建成的系统展示引导页"这一严重误导** |
| V-02 | 登录与管理会话 | **L0**（但其"会话快照"是全部 L1+ 的前提） | 认证必须服务端裁决，物理不可离线。**但必须保留"最后一次已知的权限与身份"**，否则其余视图无法判断"我现在还有没有资格看这份快照" |
| V-03 | 系统与接入 | **L1**（配 L4 带外路径） | 十行级快照可缓存；但"改时区/切换入口"必须在线（自锁拒绝必须服务端裁决，`S-3.4`）。**这是最应该做 L4 的视图**——它本身就是"入口"的管理者 |
| V-04 | 配置导入导出与备份 | **L2** | 导入必须在线；但**导出的备份文件与 manifest 是天然的离线资产**，应在本地保留最近 N 份 + revision 集。这是 T3 崩溃后唯一能重建的依据 |
| V-05 | 待处置队列 | **L1** | 事件驱动，快照可缓存；行内动作跳转到有副作用的视图，需在线 |
| V-06 | 能力目录与能力详情 | **L2** | 62 行 × 四个状态面（desired/effective/applied/actual）的快照**恰好是"最后一个已知状态"的最佳载体**；保留近 N 次即可支持"昨天还是好的"这类对比 |
| V-07 | 接口/区域/桥/WiFi | **L1** | 十行级；切 zone 有中断，写必须在线 |
| V-08 | 上联与寻址 | **L1** | 十行级 + acquisition 身份；写可能断管理连通，必须在线且必须走倒计时回滚 |
| V-09 | 地址租约与设备 | **L2** | 千行级；**"租约还剩多久"可从快照时刻 + 到期时刻本地推出**（这是 L2 的典型形态，价值高、成本极低）。写（静态登记/预留）可做 L3 草稿 |
| V-10 | 启动协调与交付 | **L1**（不升级） | 万行级、十级证据树。离线只应保留**最近 N 次交互的摘要**，不是全量。声称 L2 会诱导实现去缓存万行 |
| V-11 | IPv6 前缀与 RA | **L1** | 十行级；换号不可逆，写必须在线 |
| V-12 | 分流策略 | **L2** | 百行规则 + 千行 NAT 映射；规则本身是"意图"，离线评审价值高。**写必须在线且必须走倒计时回滚**（一条规则可以切断全部流量） |
| V-13 | 解析视图与规则 | **L2** | 同上；DNSSEC/EDNS 开启需确认，写在线 |
| V-14 | 本地名与来源 | **L1** | 百行级，静态 |
| V-15 | 权威区与 AXFR | **L1** | ACL 写错等于放行区传输，写必须在线 |
| V-16 | 查询解释 | **L0** | 它的语义就是"服务端现在算一遍判定链给你看"。离线时**没有"现在"可言**。历史查询结果可留，但价值近零，不值得为它设计存储 |
| V-17 | 答案贡献与缓存投影 | **L1** | 千行级 + 持续增量；watermark/gap 语义在离线时失去指称对象（没有"当前水位"） |
| V-18 | 出口节点与协议链 | **L2** | 百行级；**凭据必须脱敏后才能进快照**（`不缓存秘密材料`，§6 O-12）。节点配置的历史对比有排障价值 |
| V-19 | 分组/选择/健康 | **L2** | 30 秒探测 → 多份快照天然构成"六健康域"的历史，是判断"是一直不健康还是刚坏"的关键 |
| V-20 | 订阅与 provider | **L1** | 十行级；"失败了在服务哪份旧内容"这个状态本身就是离线的近亲 |
| V-21 | 证书材料与签发 | **L2** | **到期倒计时可从快照本地推算**——这是离线时最该给的信息（"证书明天到期，但你现在连不上它"）。签发必须在线 |
| V-22 | 信任关系与终结范围 | **L1** | 百行级静态 |
| V-23 | 反向代理规则 | **L2** | 百行规则 + 最近 reload 结果；reload 失败保留旧计划这条语义需要历史 |
| V-24 | HTTP 交换 | **L0** | 实时流 + 万行级。离线时"此刻这条连接"不存在 |
| V-25 | 应用宿主与插件视图 | **L1**（宿主部分）/ **L0**（插件自定义部分） | 宿主列表可缓存；**插件业务视图由插件定义，宿主无权承诺其离线性**。必须分列，不得整体声称 L1 |
| V-26 | 承载与协议会话 | **L0** | 同 V-24 |
| V-27 | 扩展目录与运行代 | **L2** | 生命周期时序（装载→发布→退役）本身就是历史，离线时"为什么这代还没退掉"的答案在快照里 |
| V-28 | 运行组合 | **L2 + L3（草稿级）** | **最重要的一个**：`plan` 是无副作用的纯计算但**需要服务端读实际资源**，所以 plan 不能离线算；但"我想启停这组能力"是可以在离线时存成草稿的。必须明确：**草稿不是计划，恢复后要重新 plan**（`S-3.2`：计划不得被呈现为已完成） |
| V-29 | 资源/claim/数据面 | **L1** | 百行级；claim 的即时性决定离线价值有限。但"这个位置谁在写"的历史对 T3 排障有用 → 可提到 L2（保留近 N 次 claim 变化） |
| V-30 | operation 账本 | **L2（应做到最高优先级）** | 千行级 + 保留期。**这是离线时信息密度最高的视图**：它回答"我最后让你做了什么、做到哪一步、有没有未知"。T1/T2/T3 三个拓扑都靠它。**应优先保证它的离线快照完整** |
| V-31 | 配置层与覆盖 | **L1** | 百行层栈；离线价值是"这个值当时来自第几层" |
| V-32 | 指标与历史 | **L2（受限于有界窗口）** | 百万点级。离线只能保留降采样后的天档。**必须标注"这里是降采样后的有界窗口，不是全量"**（`S-8.5` 的分离要求延续到离线） |
| V-33 | 实时观测 | **L0** | 无界流 |
| V-34 | 录制与回放 | **L2** | 录制封口后是静态资产，可下载/缓存；**在线回放必须在线**（文档明确"在线回放是另一个明确操作"[P：`view-inventory.md:V-34`]） |
| V-35 | 容器 | **L1** | 百行级；删除容器不可逆，写在线 |
| V-36 | 动态 DNS | **L1** | 十行级 + 最近 sync 时序；触发 sync 必须在线 |
| V-37 | 规则数据集 | **L1** | 版本号与构建结果可缓存；替换数据集写在线 |
| V-38 | 协作任务与授权 | **L2（读）/ L0（写）** | 任务与证据引用可缓存；**授权绝不能离线**——`S-3.7` 要求授权绑定计划摘要、目标、作用域、有效期、预算，任一输入变化即失效。离线保存的"已批准"是这一条最危险的违反形态 |
| V-39 | 制作工坊 | **L1** | 工作区快照可缓存；构建/验证必须在线 |

### 2.6 分布的结论

按上表的主等级统计（V-25 取宿主部分、V-38 取读部分；分列部分另注）：

| 等级 | 视图数 | 视图 |
| --- | ---: | --- |
| **L0** | **6** | V-01、V-02、V-16、V-24、V-26、V-33 |
| **L1** | **18** | V-03、V-05、V-07、V-08、V-10、V-11、V-14、V-15、V-17、V-20、V-22、V-25、V-29、V-31、V-35、V-36、V-37、V-39 |
| **L2** | **15** | V-04、V-06、V-09、V-12、V-13、V-18、V-19、V-21、V-23、V-27、V-28、V-30、V-32、V-34、V-38 |
| 合计 | **39** | — |

**叠加层**（不改变主等级，是主等级之上的增量能力）：

| 叠加 | 视图数 | 视图 |
| --- | ---: | --- |
| **L3 草稿** | 2 | V-09（静态登记/预留）、V-28（启停意图） |
| **L4 条件性** | 1 | V-03（**仅当**存在带外路径，见 §2.4） |

**三条从分布读出的结论**：

1. **L0 只有 6 个，且全部有共同的形态**：门禁（V-01、V-02）、实时（V-24、V-26、V-33）、即时计算（V-16）。**这个共性说明 L0 不是失败，是这一类语义的正确分级。** 注意 V-25 的插件部分与 V-38 的写部分也落在 L0，但它们是**同一视图的分列部分**，不占整视图等级——这正是"等级由最低项决定"（O-2）必须与"分列声明"并存的原因。
2. **L2 的 15 个里，有 5 个（V-09、V-19、V-21、V-27、V-30）的 L2 是"零额外成本"的**——它们的数据本来就带时序语义，存多份是自然结果。**这意味着把 39 个视图从"全 L0"提到"平均 L1.4"的边际成本远低于直觉**，因为最大的一块（快照存储与通用渲染器）是共享基础设施，只需做一次。反过来说：**真正昂贵的是 18 个 L1**，因为它们各自需要定义"哪些字段进快照、哪些必须脱敏、哪些是 truncated"。
3. **L4 只有 1 个，而且是有条件的。** 这是本文最诚实的一条结论：**对大多数视图，"完全可用的离线"在物理上不存在**，因为它们的证据只能来自网关。不要为它设计虚假的机制。**U-19 已裁定（2026-12-06）：不新增独立应急页**——理由是 L4 的物理基础本来就是「第二条不共享失败面的**可写**入口」（§2.4），而只读应急页无法完成写动作、可写应急页等于第二个管理面。**因此 V-03 的 L4 条件是「部署提供了第二条不共享全部失败面的可写管理入口，且该入口与主路径的失败面差异可列举」**（最低要求：不依赖被管进程仍能执行代码 → 可救 T1/T2，例如同机 CLI/PTY 进程或物理 console），**不是"新增页面"**：满足则 V-03 为 L4，不满足则降 L2。**注意本条同时收紧了 §3.2.5 逃生清单里"独立应急页"那一行的定位**：它可以是带外路径（若独立于被管进程），但**只读形态无法完成 T2 的恢复动作（写）**，因此它不构成 L4 的依据；逃生清单仍可保留它作为"能看见状态"的一条路径，但它不得被当作 L4 的物理基础。**纯软件单进程的最小部署里全表无 L4，这是诚实的等级结论，不是遗漏。** 依据：`design-framework.md` §7.4 R-13。

---

## 3. 生存能力场景

先给一张"用户看到什么 → 界面应当结论什么"的总表，后面四小节分别展开。

| 可观测信号 | 可能原因 | 界面可以断言 | 界面**不得**断言 |
| --- | --- | --- | --- |
| `ERR_CONNECTION_REFUSED` | 进程没了但主机在（T1/T3） | "网关的 HTTP 服务没有在监听" | "网关已崩溃"（可能是你连着旧端口） |
| 请求超时（无响应） | 包被丢、主机挂、路径断（T2/T3/T4） | "请求 T 秒无响应" | "网关挂了" |
| `502/503` | 前面还有代理，其后端没了（T1） | "还有一层代理在，但它的后端不可用" | "面板服务不可用"（是一层，不是全部） |
| `503 + Retry-After` | 服务端自述重启中 | "网关**自己声明**正在重启，建议 T 秒后重试" | —（这是唯一能"知道"而非"猜"的场景，见 §3.1） |
| TLS 证书错误 | 证书轮换 / 中间人 | "证书与上次记录的不一致" | "网关换了证书" |
| 其余请求都失败，但一个已知外部参照点可达 | **网关问题**（T1/T2/T3） | "本地网络正常，网关不可达" | — |
| 全部失败，含外部参照点 | **本地网络问题或全隔离环境**（T4） | "无法到达任何目标（包括参照点）" | "网关挂了" |
| 页面已打开但从未刷新 | 只能靠内存里的 DOM | "这是 T 时刻的页面，之后未再确认" | "当前状态" |

### 3.1 场景一：网关重启中

**这是唯一可以做到"确定性告知"的场景**，条件是重启由面板自己发起。要利用这个条件，必须在**提交重启之前**做三件事：

1. **服务端先持久化一条"即将重启"的记录**（在 operation 账本里，状态 `pending`），并写明重启类型（进程 / 服务 / 整机）、预计时长上限、发起者、发起时刻。
2. **在响应里返回一个 `Retry-After`**，并且**重启期间的服务端必须能返回 `503 + Retry-After`**——这是 HTTP 规范为"暂时不可用"准备的语义（RFC 9110 §15.6.4 定义 503 Service Unavailable，§10.2.3 定义 `Retry-After`）`[P：结构与节号取自 RFC 9110 目录；503 小节正文在抓取时被截断，未逐字取到，故本节未引用其原文]`。**但这条有个物理前提：重启期间必须还有一个 HTTP 端点活着才能返回 503。** 如果重启的是整个面板进程，503 也发不出来。所以：
   - **重启面板进程**：503 不可用 → 只能靠客户端缓存 + 浏览器连接错误
   - **重启网关其余部分**：面板进程活着 → 必须返回 `503 + Retry-After`，**这是本文要求的一项实现责任**
3. **客户端在提交时先写一条本地 intent**（不是权威账本，是浏览器侧的"我刚请求了什么"）。这是离线时唯一能说"你最后一次操作是 X，在 T"的依据——**因为权威账本在服务端，服务端恰好不可用**。

**"显示什么"的可判定要求**：

- 必须显示**最后已知的四件事**：最后一次成功联系网关的时刻；最后一条 operation 的 id 与阶段；最后一次成功操作的对象与动作；本地的 intent 记录。
- 必须显示**当前探测状态**："第 N 次重试，下次在 T 秒后"。
- **不得**显示进度条，因为进度不可知。用"已等待 T / 上限 U"是诚实的；用"重启中 60%"是虚构（`P-1`）。
- 恢复后必须显示**"重启前后对比"**：`applied` 与 `actual` 是否一致、是否有新的 `needs_recovery`、账本里是否出现 `unknown`。**刷新回正常界面而什么都不说，等于丢掉了最有价值的排障信息。**

**自动重连的策略**（可判定）：

- 指数退避，倍数固定，必须有**上限间隔**与**总时长上限**。有上限是硬要求：无限重试等于无限转圈，违反 `P-6`（非正常状态必须有唯一主行动）。
- 退避期间必须响应 `Retry-After`（如果有）。这是唯一一条"服务端告诉你等多久"的通道。
- 到达总时长上限后进入**终止态**：显示"网关在 U 内未恢复"，并把主行动切换为**逃生路径清单**（§3.2.5 同表）。**不得继续自动重试**。

**失败如何告知**：见上。核心是**必须有终止态**。无限重试是最常见也最糟的实现选择，因为它把"我不知道"伪装成"正在处理"。

### 3.2 场景二：配置改错失联（倒计时回滚）

这是整个研究的核心场景，也是业界先例最丰富的地方。

#### 3.2.1 业界的六种形态（均已取证，含两个失败案例）

| 机制 | 归属 | 触发条件 | 超时 | 回滚依据 | 计时器在哪 | 关键限制 |
| --- | --- | --- | --- | --- | --- | --- |
| **Safe Mode** | MikroTik RouterOS | 会话结束而未"释放" | 立即（正常关闭）/ **最多约 15 分钟**（连接被切断） | memory 中的变更全部撤销 | 路由器进程 | 只保护一个会话；**>100 处变更会自动退出 safe mode 且不回滚** |
| **`commit confirmed`** | Juniper Junos | 超时未再执行 `commit` | **默认 10 分钟**，1–65535 分钟 | 自动加载先前 committed 配置 | RE（设备） | 需要第二条管理通道才能"稍后确认" |
| **`:confirmed-commit`** | NETCONF（RFC 6241） | 超时未发确认 `<commit>` | **默认 600 秒** | 回退到先前配置 | 服务器 | **依赖 `:candidate` 能力**；candidate 可被多会话共享 |
| **`netplan try`** | Linux netplan | 超时未确认 | **默认 120 秒**（`--timeout`） | 回滚到先前配置 | netplan 进程 | 需终端交互确认 |
| **`iptables-apply`** | Linux iptables | 超时未回答 y/n | **默认 10 秒**（`-t`） | 先前规则；`-w` 实现 last-good | 脚本（设备） | 确认通道**就是**被改的通道 |
| **LuCI checked apply** | OpenWrt | 客户端未轮询到 `uci confirm` | **rpcd 硬编码 60 秒**（当前 LuCI 配置 90 秒） | **rpcd 预先快照的 `/etc/config/*`** | **rpcd（设备端 uloop_timeout）** | `confirm` 要求**同一 ubus 会话** |
| ~~**OPNsense savepoint**~~ | OPNsense ≤ 26.6 | 60 秒内未 `cancelRollback` | 60 秒 | 配置 revision 备份 | PHP `sleep(1)` 循环 | **已于 2026-06 删除**（见下） |
| **pfSense** | Netgate pfSense | — | **无倒计时回滚** | 每次变更自动备份 | — | 只有"事后人工回退" |

**取证要点（逐条原文/出处）**：

- **RouterOS Safe Mode**：*"if the session that holds safe mode ends without releasing it, the router undoes every change made while safe mode was on, including changes made from other sessions."*；断连情形 *"Undone when the router detects that the session is gone, which can take about a quarter of an hour."*；上限 *"safe mode remembers at most 100 changes. With more, the session leaves safe mode and no changes are undone."*；历史 *"Every configuration change, made from the CLI, WinBox, WebFig or the API, is recorded in /system/history. … The history keeps the last 100 changes and is cleared when the router reboots."* — [MikroTik RouterOS Manual: Configuration Management](https://manual.mikrotik.com/docs/getting-started/configuration-management/) `[P]`
- **Junos `commit confirmed`**：*"If the commit is not confirmed within the time limit, the configuration rolls back automatically to the precommit configuration and a broadcast message is sent to all logged-in users. … The allowed range is 1 through 65,535 minutes, and the default is 10 minutes."*；确认动作 *"To confirm a commit, enter either a `commit` or `commit check` command."*；**时钟依赖** *"The timeout for the `commit confirmed` command is calculated based on the system time … In case the system time is modified while a `commit confirmed` is pending, the remaining time until commit execution might get shortened … or prolonged"* — [Juniper CLI reference: commit](https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html) `[P]`（Juniper 文档 302 到 HPE 域名，同文见 [networkingdocs.hpe.com](https://networkingdocs.hpe.com/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html)）
- **NETCONF**：*"A confirmed `<commit>` operation MUST be reverted if a confirming commit is not issued within the timeout period (by default 600 seconds = 10 minutes)."*；*"The `:confirmed-commit:1.1` capability is only relevant if the `:candidate` capability is also supported."* — [RFC 6241](https://www.rfc-editor.org/rfc/rfc6241.txt) `[P]`
- **`netplan try`**：*"netplan try takes a netplan(5) configuration, applies it, and automatically rolls it back if the user does not confirm the configuration within a time limit."*；*"--timeout TIMEOUT — Wait for TIMEOUT seconds before reverting. Defaults to 120 seconds."* — [netplan documentation](https://netplan.readthedocs.io/en/stable/netplan-try/) `[P]`
- **`iptables-apply(8)`**：*"If the new iptables rules cut the existing connection, the user will not be able to answer affirmatively. In this case, the script rolls back to the previous working iptables rules after the timeout expires."*；`-t` *"default: 10"*；`-w` *"This can be used to implement a store last good configuration mechanism"* — [Debian manpages](https://manpages.debian.org/unstable/iptables/iptables-apply.8.en.html) `[P]`
- **LuCI**：前端语义 *"In case of a checked apply, the configuration changes must be confirmed within a specific time interval, otherwise the device will begin to roll back the changes in order to restore the previous settings."* — [LuCI JS API: changes](https://openwrt.github.io/luci/jsapi/luci/ui/changes/) `[P]`。**计时器在设备端**：rpcd 暴露 `apply`/`confirm`/`rollback` 三个 ubus 方法，超时值 `#define RPC_APPLY_TIMEOUT 60`，快照目录 `RPC_SNAPSHOT_FILES` / `RPC_SNAPSHOT_DELTA` — [rpcd `include/rpcd/uci.h`](https://raw.githubusercontent.com/openwrt/rpcd/master/include/rpcd/uci.h) `[P]`。`confirm` 要求同一会话：`if (strcmp(apply_sid, sid)) return UBUS_STATUS_PERMISSION_DENIED;` — [rpcd `uci.c`](https://raw.githubusercontent.com/openwrt/rpcd/master/uci.c) `[P]`。设计动机（2018 提交）：*"Switch to rpcd based uci apply/rollback workflow which helps to avoid soft-bricking devices by requiring an explicit confirmation call after config apply. … If the configuration change leads to a loss of connectivity … the rollback mechanism will kick in after the timeout and revert configuration files and pending changes to the pre-apply state."* — [luci@8deb949](https://github.com/openwrt/luci/commit/8deb9495515b97898514e8ffb8f002c8afe3bfa7) `[P]`。**超时默认值变过**：2018 版 `max(config or 30, 30)`；当前 `/etc/config/luci` 为 `option rollback '90'`。
- **OPNsense（失败案例，必须记录）**：曾有一个 60 秒 savepoint 回滚，实现是 **60 次 `sleep(1)` 的 PHP 循环 + `/tmp/filter_<rev>.lock` 文件存亡判定**，被删除于 commit `17b8461`（2026-06-18，PR #10411）：删除的 `rollback_timer.php` 原文含 *"// give the api 60 seconds to callback / for ($i = 0; $i < 60; ++$i) { if (!file_exists($lckfile)) { // got feedback exit(0); } sleep(1); }"*；PR 标题 *"Firewall: Rules: Remove safepoint actions, no consumers in GUI are left, and we don't know of any external API consumers"*；被删代码里三处注释写着 *"// XXX: Not directly used by GUI, should be removed at some point"* — [opnsense/core@17b8461](https://github.com/opnsense/core/commit/17b8461.patch) `[P]`
- **pfSense**：*"pfSense software makes an internal backup upon each change … useful for reverting to prior configurations after changes have proven detrimental, but are not good for disaster recovery as they are on the system itself and not kept externally."* — [Netgate docs](https://docs.netgate.com/pfsense/en/latest/config/index.html) `[P]`。**"after changes have proven detrimental" 是事后人工回退，不是事前自动回滚。** 在 `backup/`、`config/`、`firewall/` 三组页面中未发现 apply-with-timeout 的描述——这是"已查阅范围内未发现"，不等于证明不存在。

#### 3.2.2 从这六种形态提炼的五条结构

形态各异，可归约成一个五元组：

```
ARM(deadline, backup_ref, confirm_credential)  →  等待  →  到期  →  ROLLBACK(backup_ref)
                                                  ↓ confirm
                                              DISARM
```

**五条共同的设计选择，每一条都是必要的**：

1. **超时从"应用那一刻"开始算，不是从"确认那一刻"**。否则断连后永远不超时。
2. **回滚的依据是"应用之前的备份"，不是"推理出怎么退"**。六种机制里没有一个是"执行逆操作"——全部是整份恢复（rpcd 快照 `/etc/config/*`、Junos 加载先前 committed 配置、`iptables-apply` 恢复先前规则集）。**这一条对 Loimi 极其重要**：回滚能力只需要**存一份旧状态**，不需要为每个变更写补偿逻辑。Loimi 的 `plan` 已经要求"补偿"字段（`S-3.2`），两者不冲突——但**回滚的正确实现是"恢复快照"，不是"运行补偿"**。
3. **计时器必须在设备上，且必须独立于"发起 apply 的那个连接"**。LuCI 是这一条的最纯粹实现：rpcd 用 `uloop_timeout` 在设备端计时，浏览器只是轮询者。**这正是 Loimi 要抄的形状。**
4. **确认是否需要"第二条通道"，是机制强弱的真正分界线**（这是本文从先例提炼的最重要判断，见下表）。
5. **回滚是"无人值守也会发生"的**。这是全部机制的要害：**机制的正确性不依赖于任何一方还活着。**

#### 3.2.2a 一条决定性的分类：确认通道与被改通道的关系

先例显示三种关系，强弱完全不同：

| 关系 | 例子 | 为什么能工作 | Loimi 可用吗 |
| --- | --- | --- | --- |
| **A. 确认通道 = 被改通道** | `iptables-apply`（同一终端 y/n） | 断则无终端，无终端则永远等不到 y → **必然回滚**。可靠性来自"确认不了就回滚" | **可用**，这正是 Loimi 的形态 |
| **B. 确认通道 ≠ 被改通道** | Junos（另开 SSH/console 确认）；NETCONF（另一会话） | 改动杀掉一条通道后，还能从另一条确认 | **仅当有带外路径时可用**（§2.4） |
| **C. 同通道 + 设备端计时器** | LuCI（浏览器轮询，rpcd 计时） | 浏览器断了也照样回滚；**不要求第二条硬件通道** | **应当采用** |

**结论**：LuCI 是唯一**不需要额外硬件**又能做到"断连必然回滚"的形态，因此它是 Loimi 的直接样板。Junos 形态更强，但它的强度来自硬件（第二条通道），不是来自软件设计。

#### 3.2.3 Loimi 的实现要求（可判定）

把上面的结构翻译成 Loimi 的既有模型，得到五条要求。

**O-6-a 回滚定时器必须由"apply 杀不掉的实体"持有，且必须与它分开判定。**
反例不是假设：在面板进程里起一个 `tokio::time::sleep`——**当 apply 把面板进程自己杀了（改 listener、切换 HTTP 入口、拉 eBPF 崩内核），这个定时器也死了，回滚永不发生**。合格持有者按"能救哪些拓扑"分档：

| 持有者 | 面板进程死（T1） | 整机重启（T3） | 内核死（T3） | 是否足够 |
| --- | --- | --- | --- | --- |
| 面板进程内的 timer | ❌ | ❌ | ❌ | **不合格** |
| **同机独立进程/systemd timer**（rpcd 形状） | ✅ | 重启后由 boot 时执行 | ❌ | **最低合格线** |
| 内核态策略（eBPF map 存活 + 看门狗） | ✅ | ❌ | 部分 | 补充 |
| 外部（另一台机、串口终端、硬件看门狗） | ✅ | ✅ | ✅ | 最强 |

**注意这条要求的边界，不要写成无法实现的口号**：先例里**没有一个**把计时器放在设备之外的（Junos 是 RE、LuCI 是 rpcd、`netplan try` 是 netplan 进程）。所以本文要求的**不是"计时器必须在不共享任何失败面的地方"**（那只有整机之外的硬件才满足），而是：

- **必要条件**：计时器必须在**不被本次 apply 修改的那个组件**里。判据：问"如果这次 apply 完全成功但把发起它的进程杀了，回滚还会发生吗？"
- **充分条件**：该组件必须在同机进程崩溃后仍能存活（独立进程或 systemd timer 即满足）。
- **整机级失败（断电、内核死）本机制不覆盖**，必须交给 §3.2.5 的带外路径，且必须在计划里明说"不覆盖"。

**可判定判据**：对每个支持倒计时回滚的变更，回答两个问题：①"apply 杀了发起进程，回滚还发生吗？"②"计划里有没有写明它不覆盖整机失败？"任一为否即违反。

**O-6-b 回滚必须基于"应用前的完整快照"，而不是补偿列表。**
与六种机制全部一致（rpcd 快照 `/etc/config/*`、Junos 加载先前 committed 配置、`iptables-apply` 恢复先前规则集）。且这条与 Loimi 的既有语义**天然吻合**：`operation` 账本已经在首个副作用前建立记录并保存输入摘要、目标、预期版本[P：`../models/management/design.md`]。**缺的是"应用前的实际状态快照"，而不是"补偿计划"**。要求：能够触发倒计时回滚的变更，必须在 apply 前持久化一份可恢复的旧状态，且该快照的完整性必须自述（`S-2.3` 证据边界、`S-2.6` 缺失不得补齐）。

**O-6-c 确认必须能在"新会话"完成，不得绑定原会话。**
这一条**直接来自一个已被证实的失败模式**：LuCI 的 `confirm` 要求同一 ubus 会话（`if (strcmp(apply_sid, sid)) return UBUS_STATUS_PERMISSION_DENIED;`[P]）。这意味着**如果用户在 60 秒内重连不上，确认必然失败，配置必然回滚**——对"改错了想保住正确配置"的用户，这是不可用的。Junos 的 `commit confirmed` 没有这个限制（确认就是一个普通 `commit`）。

要求：

- 确认凭据**不得绑定发起 apply 的传输会话**。它可以是短期 token，但必须能在**新的浏览器会话/新 TCP 连接**上使用。
- 确认凭据必须**绑定到具体 operation id**（不是全局的"已批准"字段，`S-3.7`）。
- 确认动作本身必须是一条新的 operation（有账本记录）。
- **确认必须有且只有一个主行动**（`P-6`），且该行动**不得是"重试"**（`S-3.9`）。
- **必须提供"unchecked apply"逃生门**：LuCI 在超时后给用户一个"我确信这个配置是对的，直接提交"的选项[P：2018 版 `apply_widget.htm` 原文 *"the user is offered an "unchecked" apply option after timing out, which allows committing and applying the changes anyway, without the extra safety checks"*]。理由：**回滚保护会误伤**——当用户确实想改管理 IP 或防火墙时，"自动回滚"是错的。没有逃生门的安全机制会被用户绕过（例如一直用 unchecked），从而失去保护。

**O-6-d 倒计时必须在"提交前"就可见，且必须说明"到时会自动发生什么"。**
`S-3.3` 要求不可逆点必须在确认前标注、"现在还能退"必须说明。倒计时回滚是这条的另一个面，但方向相反：它保护的不是"退不回去"，而是"**退回去本身可能是错的**"。因此用户必须在按下"应用"之前就知道两件事：①"如果我在 N 秒内没有确认，系统会自动回到现在的状态"；②"如果这次改动本来就会切断我的连通（例如改管理 IP），那么自动回滚会误伤，我需要用 unchecked 通道"。

**这必须写在计划里，不能只在应用之后弹一个提示**——因为应用之后面板可能已经不在了。

**O-6-e 回滚发生与回滚失败都必须成为一等公民状态。**
- 回滚发生：必须是一条新的 operation，状态明确为"因超时自动回滚"，**不得呈现为"你取消的"**。
- 回滚失败：必须进入 `needs_recovery`（`../models/management/design.md` 的独立终态），且必须能从带外路径看到。**"回滚失败了但没人知道"是本文认定最严重的单一失败模式**，因为它把"可恢复"变成了"静默不可恢复"。

#### 3.2.4 与 Loimi 既有状态机的对接

倒计时回滚不是新模型，它是 `needs_recovery` 与 `unknown` 之外的**第四个过程状态**，可以直接落在 operation 账本上：

| 阶段 | 对应状态 | 界面必须显示 |
| --- | --- | --- |
| 已武装、未到期 | `applied` + `rollback_armed(deadline)` | 倒计时、确认入口（唯一主行动）、会回滚到什么 |
| 已确认 | `applied` + `rollback_disarmed` | 确认时刻、确认者 |
| 到期回滚中 | `rollback_running` | 正在恢复，来源是哪份快照 |
| 回滚完成 | 新 operation：`compensated` | 回到什么状态、期间有没有别的变更 |
| 回滚失败 | `needs_recovery` | 已知效果、恢复项、**带外路径** |

**这条映射说明：不需要新增模型，只需要在 operation 账本上增加 `rollback_armed(deadline)` 这一组字段，并让它在 `plan` 里作为不可逆点的一部分可见。** 这是把业界机制接入 Loimi 成本最低的路径。

#### 3.2.5 逃生路径清单（必须在事故前可见）

`P-5` 要求危险必须前置可见。本文建议把这条推广为：**任何可能切断管理连通的变更，其计划里必须包含一张"切断后怎么回来"的清单**，且该清单必须在提交前可见。清单内容按失败面列举：

| 逃生路径 | 依赖什么活着 | 能救的拓扑 | 前提 |
| --- | --- | --- | --- |
| 等待倒计时回滚 | 持有定时器的实体 | T2 | §3.2.3 O-6-a 成立 |
| 另一个管理入口（不同端口/进程） | 该进程与网络路径 | T1、T2 | V-03 已要求 ≥2 个可写入口 |
| ~~独立应急页（极小、无 SSR、独立认证）~~ **（U-19 已裁定不做，见 §2.4 与 `design-framework.md` §7.4 R-13）** | 一个极小的静态服务 | 只能"看见状态"，不能完成 T2 的写恢复 | 不做。只读形态给不出 L4；可写形态等于第二个管理面 |
| 设备本地控制台 / 串口 | 物理可达 | T1–T4 | 需要硬件 |
| 物理复位 / 按钮 | 物理可达 | T3、配置锁死 | 需要硬件，且通常丢失配置 |
| 重启整机（保留配置） | 物理或带外 | T3（软件死锁） | 需要物理 |

**可判定判据**：对每个"可能切断管理连通"的变更，检查其计划里是否有这张清单、清单里的每条路径是否指名了"依赖什么活着"、以及**这些路径与本次变更的失败面是否可列举地不同**。缺任一项即违反。

### 3.3 场景三：网关崩溃

**物理上限先说清**：如果崩溃涉及整机断电或内核死锁，**面板和面板的一切都在同一台机器上，随它一起死**。此时唯一可能的信息来源是**浏览器侧在此之前的缓存**。这不是设计缺陷，是自托管的物理事实。

**能做到的（按价值排序）**：

1. **最后快照**：L1/L2 等级的视图提供"最后已知状态"，必须自述时点与 revision。这是 `P-1` 的直接要求——**它是旧事实，不是当前状态**。
2. **operation 账本的最后 N 条**：回答"我最后让它做什么"。这是排障的第一问。
3. **配置导出（如果之前导过）**：V-04 的 L2 价值在此兑现——**用户在上次正常时点过"导出"这件事，可能是崩溃后唯一的依据**。因此建议：**导出/备份成功后，客户端保留一份 manifest 与该次导出的 revision 集**（不必保留完整文件，但必须能告诉用户"你在 T 时刻导出过一份，包含这些 revision"）。
4. **故障线索**：能提供的只有**时间维度的线索**，且必须诚实标注为线索：
   - 最后一次成功请求的时刻 → "它至少活到 T"
   - 最后一次成功请求的**耗时分布**（若客户端记录了）→ 突然正常然后消失（OOM/panic）vs 逐渐变慢然后消失（资源耗尽）vs 一开始就慢（过载）
   - 最后一次请求的类型 → 如果是"重启"或"高危变更"，则崩溃与变更的时间相关性是**最重要的线索**
   - **不得**从这些线索推出原因。只能呈现线索本身（`P-1`）。

**做不到的（必须明确说）**：
- 无法知道崩溃原因（没有日志）
- 无法知道是进程崩溃还是整机崩溃
- 无法知道网关此刻是否已经自己恢复了（除非探测到）

**一个必须避免的表述**：界面**不得**显示"网关已离线"这种确定语气的整机判断，只能显示"自 T 起无法联系到网关"。因为"无法联系"是观测，"已离线"是推断，而推断可能错（可能是你的网络断了，见 §3.4）。

### 3.4 场景四：用户本地网络断（物理无解，必须明说）

**物理事实**：浏览器无法向网关发送任何东西。**没有任何 Web 技术能改变这一点。** 本文拒绝为这个场景设计"解决方案"，只设计"如何不误导"。

**能做什么（只有一件事）**：**区分"本地断"与"网关挂"到可观测的极限，并把不可判定的部分明确标为不可判定。**

浏览器侧能观测到的信号：

| 信号 | 能证明什么 | 不能证明什么 |
| --- | --- | --- |
| `navigator.onLine === false` | 设备自述没有网络连接 | **`true` 不能证明能到达网关** |
| `online`/`offline` 事件 | 状态变化 | 原因 |
| 对网关的请求失败 | 网关不可达（或路径断） | 是本地断还是网关挂 |
| 对**已知外部参照点**的请求成功 | 本地网络可达，故问题在网关侧 | — |
| 全部请求失败（含参照点） | 本地网络断 **或** 环境完全隔离 | 无法区分这两种 |

**关于 `navigator.onLine` 的取证**：MDN 原文明确其不可靠性 —— *"Browsers and operating systems leverage different heuristics to determine whether the device is online. In general, connection to LAN is considered online, even though the LAN may not have Internet access. … Therefore, this property is inherently unreliable, and you should not disable features based on the online status, only provide hints when the user may seem offline."* — [MDN: Navigator.onLine](https://developer.mozilla.org/en-US/docs/Web/API/Navigator/onLine) [P]

这段话对 Loimi 有**双重含义**，且第二重是反直觉的：
- **第一重**：`onLine === true` 在"连着 LAN 但网关死了"时仍然为 true → 不能用它判断网关可达性。
- **第二重**：`onLine === true` 在 Loimi 的典型部署里**几乎总是 true**，因为管理面板通常通过 LAN 访问，而 LAN 连着就是 "online"。**即：在 Loimi 最需要判断的场景里，这个 API 恒定返回无信息的值。** 这使它在 Loimi 上比在一般 Web 应用上更无用。

**因此得到一条硬要求**：诊断必须用**主动探测**，且必须至少两个探测点（网关 + 一个参照点），否则"网关挂"与"本地断"不可区分。`[NV]` 参照点的选择是一个未验证问题：在完全隔离的网络里没有可用参照点，此时**必须直接承认不可区分**，不得编造一个"参照点"（例如用 DNS 服务器，它可能就在网关本机上）。

**界面的正确表述**（这是本节的全部产出）：

| 情况 | 应该说 | 不可以说 |
| --- | --- | --- |
| 网关失败 + 参照点成功 | "本地网络可达；**网关侧不可达**" | "网关已崩溃" |
| 网关失败 + 参照点失败 | "**无法判断**是本地网络问题还是网关问题。两者都会导致这个现象。" | "网络已断开" |
| `onLine === false` | "浏览器报告设备未联网" | "网关不可达"（这时连判断都没有依据） |

**这条的不确定性不是缺陷，是正确的表达**（`P-1`：证据不足时必须显示为不足）。

### 3.5 场景五：网关可管理但功能坏了（T5，必须与 T3 区分）

**这不是离线问题，但会被离线问题的解法掩盖。** 如果面板进程独立于数据面（这是 T1/T2 的解法方向），那么会出现一个新的危险状态：**面板完全正常、数据面完全死了**。此时用户看到的界面是"一切照常"，因为面板读的是配置与账本，不是数据面的实际表现。

**要求**：面板必须能表达"我能管理，但被管理的东西不工作"，且这必须与"一切正常"和"我联系不上它"三者可分。这正好落在既有的 `applied ≠ actual` 语义上（`S-1.10`、`S-1.11`）：**面板的"能连上"只证明控制面活着，不证明数据面活着**。

**可判定判据**：构造"控制面活着、数据面死了"的场景，检查界面是否有独立通道表达数据面健康状况，且该表达不依赖"配置是否成功应用"。

---

## 4. 技术实现路径

### 4.1 Service Worker：能做什么、不能做什么

**能**（均已取证，见 `[P]` 引用）：
- 拦截导航请求并返回缓存响应（`fetch` 事件 + `FetchEvent.respondWith()`）[P：[MDN Service Worker API](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API)]
- 在 `install` 阶段预缓存静态资源（`cache.addAll`）[P：[web.dev Offline Cookbook](https://web.dev/articles/offline-cookbook)]
- 缓存任意 HTTP 响应，包括 SSR 产出的 HTML（`Cache` 接口对"Request/Response 对"做持久化，且**不理会 HTTP 缓存头**——原文 *"The caching API doesn't honor HTTP caching headers."*）[P：[MDN Cache](https://developer.mozilla.org/en-US/docs/Web/API/Cache)]
- 按 URL 精确匹配返回缓存（`Cache.match`），**"Items in a Cache do not get updated unless explicitly requested; they don't expire unless deleted."**[P：同上]
- 后台同步（`SyncManager`）—— **但见下方"不能"第 4 条：设计不能依赖它**

**不能**：
- 不能在没有缓存匹配时凭空造出数据
- 不能替代服务端做认证或授权
- 不能在 HTTPS 之外工作（secure context 要求）[P：MDN]
- **不能依赖 Background Sync 做写队列**：`SyncManager` 在 **Firefox 与 Safari 都不支持**，且 Firefox 的立场是 **negative**——*"Limited availability — This feature has received a negative standards position from at least one browser vendor — It's very unlikely to ever become Baseline in this current form."*[P：[web-platform-dx: Background sync](https://web-platform-dx.github.io/web-features-explorer/features/background-sync/)]。Safari 的 WebKit bug 182565 *"Feature: Add support for the `ServiceWorkerRegistration`'s `SyncManager` interface"* 至今状态为 `NEW`、无 resolution[P：[WebKit Bug 182565](https://bugs.webkit.org/show_bug.cgi?id=182565)]。`PeriodicSyncManager` 更差（Firefox/Safari 全 false，且 Chrome 要求"已安装为 PWA + engagement score > 0"才触发）[P：[MDN PeriodicSyncManager](https://developer.mozilla.org/en-US/docs/Web/API/PeriodicSyncManager)、[Chrome 文档](https://developer.chrome.com/docs/capabilities/periodic-background-sync)]。**结论：离线队列的重试必须在所有浏览器上都能靠"页面存活时的定时器 + `online` 事件"驱动，Background Sync 只能作为锦上添花。**
- **不能在页面关闭后自动重放队列**：SW 是事件驱动的短生命周期执行上下文，无事件即终止[P：[Chrome: Application shell](https://developer.chrome.com/blog/app-shell) 原文 *"It wakes up when it gets an event and runs only as long as it needs to process it"*]。**因此"离线写队列"只能是 best-effort，不能承诺最终一致。**
- 不能保证缓存不被浏览器清除（`Cache` 是 best-effort，除非申请持久化）[P：MDN Cache 原文 *"The browser does its best to manage disk space, but it may delete the Cache storage for an origin."*]
- **不能假设缓存会长期存在（Safari 特有）**：ITP 的 *"7-Day Cap on All Script-Writeable Storage"* —— *"ITP deletes all cookies created in JavaScript and all other script-writeable storage after 7 days of no user interaction with the website. The latter storage forms are: IndexedDB / LocalStorage / Media keys / SessionStorage / **Service Worker registrations and cache**"*[P：[WebKit: Tracking Prevention](https://webkit.org/tracking-prevention/)]。**这对"装好就不管"的自托管设备是真实场景**：用户可能几周不打开面板，回来时离线快照与 SW 注册已被一起清掉。**要求：SW 注册的存在不得被当作任何功能的前提，页面在没有 SW 时也必须完整可用（只是失去离线能力）。**

**三条对 Loimi 的具体影响**：

1. **`Cache` 不理会 HTTP 缓存头，这一条既是机会也是陷阱**。机会：即使服务端给 SSR HTML 发了 `Cache-Control: no-store`（认证页面**应该**发），SW 仍可把它存进 `Cache`。陷阱：**SW 可以把本该永不缓存的认证页面缓存下来**——这必须靠 SW 自己遵守策略，不能靠 HTTP 头兜底。要求：SW 必须维护一份"可缓存路径白名单"，白名单之外的响应**不得**进 `Cache`（正列而非反列，因为反列会漏）。
2. **`Cache` 不自动过期**。原文 *"Items in a Cache do not get updated unless explicitly requested; they don't expire unless deleted."* → 快照必须**自带时间戳字段**，不能依赖缓存过期来表达"这是旧的"。这与 `S-2.1`（`unknown` 不得以"加载中"呈现）同源：**新鲜度必须是数据的一部分，不是缓存机制的副作用**。
3. **认证页面的缓存是安全决定，不是性能决定**。RFC 9111 §3.5 规定共享缓存不得用带 `Authorization` 的响应满足后续请求，除非响应显式允许[P：[RFC 9111](https://www.rfc-editor.org/rfc/rfc9111.html)]。SW 的 `Cache` 属于**私有缓存**（单用户），规范上不受此限，但**"规范允许"不等于"安全"**：单管理员的产品，本地缓存里存着完整的配置快照，等价于把管理凭据的一部分存在浏览器里。这必须是一个**显式的策略决定**（§6 O-12），并在 `Clear-Site-Data` 上做对应处理——该响应头可清除 `"cache"`/`"storage"`，其中 `"storage"` 明确包含 **Service worker registrations** 与 **IndexedDB**[P：[MDN Clear-Site-Data](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Clear-Site-Data) 原文列出 *"Service worker registrations (for each service worker registration, execute ServiceWorkerRegistration.unregister)"*]。**退出登录时必须发 `Clear-Site-Data: "cache", "storage"`，否则"登出"是假的。**

### 4.2 本地存储：分层与配额

三种存储的角色不同，不能混用：

| 存储 | 容量 | 同步性 | 适用 | 不适用 |
| --- | --- | --- | --- | --- |
| `localStorage` | **5 MiB / origin**（规范上限 10 MiB，浏览器实际各 5 MiB）[P：[MDN Storage quotas](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria) 原文 *"Web Storage … is limited to 10 MiB of data maximum on all browsers. Browsers can store up to 5 MiB of local storage, and 5 MiB of session storage per origin."*] | **同步**（阻塞主线程） | 轻量 UI 状态：主题、密度、最后打开的视图、探测配置 | 任何快照数据 |
| `IndexedDB` | 由浏览器配额管理，通常远大于 5 MiB | 异步 | 视图快照、operation 账本副本、历史 | 需要同步读的启动时状态 |
| `Cache API` | 同上 | 异步 | 外壳 HTML/CSS/JS/WASM | 数据（应进 IndexedDB，便于按结构查询与逐字段更新） |

**配额取证**：Safari 17+ 起 origin quota 为**磁盘的 60%**（浏览器应用）/ **15%**（其他应用）；overall quota 分别为 80% / 20%[P：[WebKit: Updates to Storage Policy](https://webkit.org/blog/14403/updates-to-storage-policy/) 原文 *"For a browser app, the origin quota is up to 60% of the total disk space. For other apps, the origin quota is up to 15% of the total disk space."*]。**这个数字对 Loimi 的意义是：配额不是约束**——网关快照总量在 MB 级，远低于任何配额。**真正的约束是"用户会不会清浏览器数据"，而这一点不可控。**

**因此有一条必须接受的限制**：本地快照**永远不能是唯一副本**。它是"事故时的一线希望"，不是"备份方案"。真正的备份是 V-04 的导出文件。**把这两者混为一谈是本文明确反对的**：一个在浏览器里的快照，在用户换浏览器、清缓存、开隐私模式后就不存在了。

**可判定要求**：
- 快照存储必须能回答"用了多少 / 上限多少"（`navigator.storage.estimate()`），并在接近上限时**降级为只保留最高等级视图**（而不是静默丢弃随机一部分）。
- 必须申请持久化（`navigator.storage.persist()`），且必须**如实告知结果**：Safari 与多数 Chromium 浏览器"自动批准或拒绝，不弹提示"[P：MDN Storage quotas 原文 *"Safari and most Chromium-based browsers, such as Chrome or Edge, automatically approve or deny the request based on the user's history of interaction with the site and do not show any prompts to the user."*]。**即：持久化可能被静默拒绝，界面不得声称"已保存"**——这直接是 `P-1` 的一个实例。

#### 4.2.1 快照保留策略（U-17 裁定，2026-12-06 → `design-framework.md` §7.4 R-37）

**先纠正一个推导前提**：U-17 原本把保留策略挂在 `S-15.1` 的三项属性上（外壳可缓存性 / 快照可序列化性 / 写意图可排队性）——**这条链是断的**。三项属性决定的是**有没有东西可留**（→ L 等级），而**份数由 L 等级的定义直接决定**，不是策略选择：

| 等级 | 份数 | 依据（该等级判定式的含义） |
| --- | ---: | --- |
| **L0** | **0** | 无外壳缓存或语义要求服务端即时计算 → 无快照对象 |
| **L1** | **1** | 只读**最后**一份快照 → 份数恰为 1 |
| **L2** | **3** | "多份快照 **或** 可由单份快照 + 时钟推出的时间量" → 取 3 份以同时满足"多点历史"与"变更前后对比" |
| L3（叠加层） | 不改变份数 | 草稿与快照是**两套生命周期**（草稿无 `captured_at` 语义），不占快照配额 |
| L4（叠加层） | 继承主等级 | L4 是"另一条路径"，不是缓存等级 |

**TTL 统一 7 天**（不按视图分级）。理由：快照的价值随时间衰减，而"按视图分级 TTL"需要逐视图声明衰减曲线——那是 39 个新的取值决定，收益不足以抵成本；统一 TTL 可判定且与 #S-15.2 的时点自述互补（过期快照仍可读，但必须显示"已超过保留期"）。

**配额降级顺序（固定，不得随机丢弃）**：① 先弃 L1 中最旧的；② 再弃 L2 中最旧的；③ 再弃离线包残留；④ 最后**只保留 L2 中离线信息密度最高的视图**（V-30 operation 账本优先，其离线价值最高）。

**可判定判据**：① 快照存储必须能回答"用了多少 / 上限多少"（`navigator.storage.estimate()`）；② 接近上限时按上述**固定顺序**降级，不得静默丢弃随机一部分；③ 超过 TTL 的快照仍可读但必须显示过期标记；④ 降级发生后必须能在界面上看到"哪些快照已被丢弃"。

### 4.3 核心技术方案：壳 + 自描述快照 + 通用离线渲染器

这是本文对 §1.2 那个矛盾的正面回答。三个组件：

#### 4.3.1 组件一：壳（shell）

**定义**：一个版本内的、不含业务数据的页面骨架。包含：文档结构、导航、主题/令牌、分区标题、状态列定义、岛屿挂载点、以及**快照槽的占位符**。

**可判定要求**：
- 壳必须**不含任何会过期的业务数据**。判定：把壳缓存 30 天后打开，界面上不能出现任何"当前/最新/现在"的断言，也不能出现具体数值。
- 壳必须随静态资源一起被预缓存（`install` 阶段），且**壳与 WASM/JS 必须同版本**——这是 §1.3 C5 的前提，也是 §4.4 的版本错配陷阱。
- 壳的版本标识必须可见（例如页脚一个构建号）。理由：用户报告问题时，"我看到的是哪一版"是第一个问题。

#### 4.3.2 组件二：自描述快照（self-describing snapshot）

**定义**：每个视图在 SSR 时**额外**输出一份结构化 JSON，描述"这个视图现在显示的是什么"，且该 JSON 足以在没有服务端的情况下重建一个**诚实的、降级的**呈现。

**最小结构**（字段名待数据契约确定，此处给语义）：

| 字段 | 语义 | 为什么必需 |
| --- | --- | --- |
| `view_id` | V-xx | 与 39 视图对齐 |
| `captured_at` | 快照时刻（服务端时钟） | `P-1`：任何呈现必须自述时点 |
| `source_revision` | 各 owner 的 revision 集 | 与 `data-contract.md` 的最小字段集对齐；也是恢复后对比的依据 |
| `complete` / `truncated` | 是否为全集 | **服务端分页的视图必须标 `truncated` 并给出 `page_of`**（§1.3 结论 1） |
| `columns` | 列定义（含状态词表引用） | 通用渲染器靠它画表；状态词必须引用唯一词表（`S-1.3`） |
| `rows` | 行数据 | — |
| `state_axes` | 本视图使用的状态轴及其取值 | 与 `S-1.1` 正交轴要求对齐 |
| `missing` | 本次未能取得的部分（`unknown` 的具名原因） | `S-2.1`：`unknown` 必须有具名原因 |
| `redacted` | 已脱敏的字段清单 | O-12：秘密不得进快照 |

**关键判断：这份快照不是"API 响应"，而是"呈现的最小充分描述"。** 区别在于：API 响应描述数据，快照描述**用户将在界面上看到什么**——包括哪些是空的、哪些是未知的、哪些因为分页而缺失。**这个区别决定了离线呈现能否满足 `P-1`**。

#### 4.3.3 组件三：通用离线只读渲染器（一个 island）

**定义**：一个 island（因此只在需要时进 WASM），输入是上面那份快照，输出是一个**只读、统一样式、明确标注为"快照态"**的呈现：表格 + 状态列 + 时点横幅 + 缺失项清单 + 无法提供的功能（灰化并说明原因）。

**为什么这比"给 39 个视图各写一套离线渲染"好**：

| 维度 | 39 套专属离线渲染 | 1 个通用渲染器 |
| --- | --- | --- |
| 代码量 | 39 × 视图复杂度 | 1 个 island（`[估]` 300–600 行） |
| WASM 体积 | 大（所有视图的渲染逻辑进 WASM） | 小（只有通用渲染逻辑） |
| 一致性 | 39 处可能漂移 | 天然一致 |
| 表达力 | 高（可以完美复现） | **低（表格态，不能复现拓扑图/时间线/图表）** |
| 诚实性 | 可能伪装成完整视图 | **天然诚实：它长得就不像正常界面** |

**最后一列是最重要的**。通用渲染器**看起来不一样**，这本身就是 `P-1` 想要的：用户一眼就知道"这是降级态"。而"完美复现的离线界面"反而危险，因为它让用户以为功能都在。

**这条取舍是本文的核心设计建议**：**离线时不要追求"看起来和在线一样"，要追求"一眼看出这是快照，且快照里的每个断言都可信"。**

#### 4.3.4 三个组件如何组合

```
在线：
  浏览器 → SW（network-first for navigations）
        → 服务端：SSR HTML（含完整数据）+ 内联快照 JSON（<script type="application/json">）
        → 页面渲染完成，数据已 SSR，无 JS 也能看
        → SW 后台：把快照 JSON 抽出来存 IndexedDB（按 view_id + captured_at）
        → SW 缓存壳（版本化）

离线：
  浏览器 → SW（导航请求）
        → 命中壳缓存 → 返回壳
        → 壳里的引导脚本读 IndexedDB 取最新快照 → 挂载通用渲染器
        → 若该视图无快照 → 显示"本视图无离线快照，因为它属于 L0"（具名原因）
```

**注意在线路径的一个关键设计**：快照 JSON 内联在 HTML 里，而非单独 API。理由：**如果单独走 API，离线时服务端不在，那个 API 也取不到；而内联在 HTML 里，SW 在拿到 HTML 的那一刻就同时拿到了数据。** 这是"一次请求同时解决壳与数据"的唯一方式，也是 SSR 在这个问题上的**真正优势**（SPA 需要两次往返才能同时拿到壳与数据）。

**这条反过来说明 §1.2 的矛盾是可以转化为优势的**：SSR 把数据烧进 HTML 是"不可预缓存"的原因，但也是"一次请求拿到全部"的原因。**只要把数据同时抽出一份结构化副本，坏处就消失，好处留下。**

### 4.4 版本错配陷阱：从 SW 缓存错配扩到构建期产物错配

**兼容性结论**：SW 与 Leptos islands 在机制上无冲突，因为：
- islands 产出的 `<leptos-island data-component="..." data-props='...'>` 是一个普通 HTML 元素 + 一个 JSON 属性[P：[Leptos Book: Islands](https://book.leptos.dev/islands.html) 给出该元素形态原文]；SW 缓存 HTML 就是缓存它。
- 水合所需的 WASM + JS glue 是普通静态资源，可预缓存。
- **没有 API 规定水合需要服务端往返**——官方文档中水合的机制是"读取 `data-props` 并运行岛屿代码"[P：同上]，不是"回服务端取 props"。这是重要的正面事实。

**但有一个真实的陷阱，必须显式防御，而且它在 Leptos 上有一个比"HTML 陈旧"更隐蔽的具体形态**：

> **HTML 与 WASM 版本错配会导致水合失败或水合出错误状态；在 Leptos 上还会导致"页面能渲染，但每个动作都 404"。**

机制（这是本文从 Leptos server function 的实现直接推出来的，不是假设）：浏览器端调用 server function = **一次 fetch 到一个带构建哈希的 URL**；默认方法是 **POST**。因此：
- 旧 WASM 会请求**旧** server function URL；
- 后端已升级、旧端点不存在 → **404/405**；
- **页面本身看起来正常**（SSR 的 HTML 与岛都能渲染），只是每个交互动作失败。

后果：这是 `P-1` 最严重的一类违反——"看起来能用，实际每个动作都没发生"。而它还容易被误诊为"后端 bug"而不是"浏览器里跑着旧版本"。

**第五轮加严（覆盖面的扩大）：错配来源从"SW 缓存"扩到"任何构建期产物"**
`browser-resident-architecture.md` §4.1、§7.3 行 3 指出：目标 II（构建期预渲染 + 全静态 CSR）引入了一类**与 SW 无关**的错配来源——**预渲染的 HTML 与 WASM 是两次独立构建/两次独立下载的产物**。SW 缓存错配只是错配的一种成因；预渲染让"HTML 与 WASM 不同源"变成构建流程本身就可能产生的结果，且离线包（`S-15.8`）又在这条链上加了第三个独立版本（包内数据的 schema 版本）。因此本节的要求**不再只针对 SW**：
- **覆盖面**：本节第 1–6 条的要求适用于**任何**产生壳 HTML 的路径，包括运行时 SSR、SW 缓存返回、构建期预渲染、离线包附带的 HTML。凡"HTML 与 WASM 来自不同版本"即命中。
- **新增第三个版本维度**：目标 II 下除"壳构建号 / WASM 构建号"外，还有"**本地数据 schema 版本**"（`LocalPort` 读的库 / bundle 的 schema）。三者必须同源或可校验兼容；不匹配时的降级方向与第 3 条相同：**降级为不水合**，并显示具名原因。
- **判据的表述不变，判定对象扩大**：第 3 条"版本不匹配时，宁可禁用交互也不要尝试水合"的判据从"壳里的构建号 vs WASM 文件名里的 hash"扩为"**任一产物的版本标识 vs 其余产物的版本标识**"；不匹配即降级。
- **离线包特例**：包的 schema 版本与当前 WASM 的 schema 版本不兼容时，**不得尝试呈现业务数据**（`S-15.8` 的五项自述仍须给出，并额外说明"包 schema 与本应用版本不兼容"）——这比"水合失配"更严重，因为包不会被重新下载。

另外两条从实现推出的硬约束：
- **POST 型 server function 无法被 Cache API 缓存**（Cache API 只接受 GET）[P：[Service Workers 规范, Cache.put](https://w3c.github.io/ServiceWorker/) 原文 *"…or `innerRequest`'s method is not `GET`, return a promise rejected with a `TypeError`."*]。所以"离线调用 server function"物理上不存在。
- 网络失败被转成 `ServerFnError` 的一个变体[P：[Leptos Book: Server Functions](https://book.leptos.dev/server/25_server_functions.html) 原文 *"`ServerFnError`'s variants include the various things that can be wrong during the process of making a network request."*]，因此 Rust 侧可以把"未送达"与"服务端拒绝"分开处理——**这正好是 `S-9.3` 五态所需的可分类性**。

证据链的另一半：Leptos 有专门的 "Hydration Bugs" 章节[P：Book 目录 `ssr/24_hydration_bugs.html`]，说明水合不一致是该框架承认的一类问题。SW 缓存天然引入"HTML 是旧的、WASM 是新的"或反之的可能（缓存是**按 URL 分别更新**的，没有跨资源的原子性）。MDN 也明确警告缓存应按名版本化 —— *"Make sure to version caches by name and use the caches only from the version of the script that they can safely operate on."*[P：[MDN Cache](https://developer.mozilla.org/en-US/docs/Web/API/Cache)]

**一条被低估的正面事实（可以直接用）**：Leptos 的 `<ActionForm/>` 提供**不依赖 WASM 也能提交**的路径 —— *"This allows you to call a server function directly from a `<form>`, even without JS/WASM."* / *"The power of HTML, HTTP, and isomorphic rendering mean that your `<ActionForm/>` simply works, even with no JS/WASM."*[P：[Leptos Book: ActionForm](https://book.leptos.dev/progressive_enhancement/action_form.html)]。

**这条对离线议题的价值是精确的**：当 WASM 因版本错配或缓存损坏而加载失败时，`<ActionForm/>` 仍能提交（前提是 HTML 本身是新的）。**它不是离线能力**（仍需要后端），但它是"WASM 坏了也能用"的降级路径——**而 WASM 坏掉恰恰是 SW 最可能造成的故障**（§4.4 的陷阱）。限制：`<ActionForm/>` *"only works with the default URL-encoded POST encoding for server functions"*[P：同上]，因此**若想让这条降级路径存在，server function 必须保持默认编码**，不能改成 JSON/CBOR。这是一条会影响 API 设计的约束。

**要求（可判定）**：
1. 壳 HTML 与 WASM/JS 必须**同版本**，且版本号的唯一来源是构建号（同一个构建产物内自洽）。**第五轮扩大**：目标 II 下此条同样适用，且版本一致性还要覆盖"本地数据 schema"与"离线包 schema"（见上方加严段）。
2. 缓存必须是**按构建号命名的 cache**（`loimi-shell-v{build}`），新 SW 激活时删除旧 cache。
3. **版本不匹配时，宁可禁用交互也不要尝试水合**。判据（**第五轮扩大**）：**任一产物的版本标识 vs 其余产物的版本标识不一致** → 降级为纯静态只读（不水合）。产物至少包括：壳 HTML、WASM/JS、本地数据 schema、离线包 schema。理由：`P-1`——错误的水合会产生"看起来对但值是错的"界面，比"看起来旧的"严重得多。**目标 II 下这条判据同样适用**：预渲染 HTML 与 WASM 是两次独立产物，错配不经过 SW 也会发生。
4. **`skipWaiting()` + `clients.claim()` 是版本错配的直接来源，不得默认启用。** web.dev 的生命周期文档警告：新 SW 很可能接管一个"用旧版本加载的页面"，于是**旧 SW 处理了一部分 fetch、新 SW 处理后续 fetch**——同一个页面里混用两个版本[P：[web.dev: Service worker lifecycle](https://web.dev/articles/service-worker-lifecycle)]。**这在本设计里是致命的**，因为 §4.3 的壳/快照版本一致性假设就此破裂。
   默认行为是新 SW 等待所有旧页面关闭才激活[P：[MDN Using Service Workers](https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API/Using_Service_Workers)]。对运维台"长期开着"这一点（`../research/ui-framework-selection.md` 已记录），**可能几天都不关闭页面** → 新 SW 永远不激活。
   两条要求合起来：**必须提供显式的"更新已就绪，点此重载"入口，且重载必须是整页重载**（不是局部刷新，否则仍是半旧半新）。这就是 `O-13` 的实操含义。
5. **`cargo-leptos` 的 `hash-files` 开关必须打开**（默认是 `false`）。原文：*"# Enables additional file hashes on outputted css, js, and wasm files / # Optional: Defaults to false."*[P：[cargo-leptos README](https://raw.githubusercontent.com/leptos-rs/cargo-leptos/main/README.md)]。理由：没有内容哈希，`O-13` 要求的"壳与 WASM 同版本"就**无法在 URL 层表达**，只能额外维护一份清单；有了哈希，"版本错配"变成"文件根本对不上"，更容易被检测和拒绝。**第五轮补充**：目标 II 用 `trunk` 构建，`cargo-leptos` 的 `hash-files` 不适用；`trunk` 侧必须提供等价的内容哈希能力（`trunk` 默认对产物加 hash），**且预渲染二进制写出的 HTML 必须携带同一构建号**——这是"构建期 HTML 与 WASM 同源可校验"的落点，也是 `design-framework.md` `F-13b` 的判据来源。
6. **导航请求必须走 Network-First + 超时回退，不得 Cache-First、不得默认 SWR。**
   - Network-First 是唯一"新鲜优先、失败才退"的语义[P：[Workbox strategies](https://developer.chrome.com/docs/workbox/modules/workbox-strategies)]。
   - **SWR 用在管理面板 HTML 上会产生"两页数据版本不一致"**：web.dev 原文说明 SWR 用于 HTML 的适用前提是 *"a small number of URLs that are revisited **frequently** by the same set of users, and if you feel comfortable about those URLs being revalidated **independently of each other**"*[P：[web.dev: Handling navigation requests](https://web.dev/articles/handling-navigation-requests)]。管理面板恰好不满足这两个前提。
   - 纯 Network-First 的已知缺陷是慢连接下要"等网络失败"才回落，所以必须配 `networkTimeoutSeconds`（Workbox 的 `NetworkFirst` 选项）[P：同上 workbox-strategies]。**Home Assistant 用的是 3 秒**（§5.5 已取证）。

### 4.5 连接感知：主动心跳，而非 `navigator.onLine`

**结论**：`navigator.onLine` 在 Loimi 上无效（§3.4 的第二重含义）。必须用主动探测。

**探测设计（可判定参数）**：

| 参数 | 要求 | 理由 |
| --- | --- | --- |
| 探测目标 | **至少两个**：网关 + 一个参照点 | 单点无法区分 T3 与 T4 |
| 探测方法 | 轻量 `GET`（有独立端点则用独立端点，避免污染业务请求）| `HEAD` 在某些中间层被特殊处理 |
| 超时 | 必须显式设超时（fetch 默认可能等很久） | 否则"无响应"与"很慢"不可分 |
| 间隔 | 在线时低频率；失败后指数退避 | 避免事故时打爆恢复中的网关 |
| 退避上限 | 必须有 | `P-6`：必须有终止态 |
| 探测结果的呈现 | 必须是**三态**：可达 / 不可达 / 未探测 | `S-2.1`：`unknown` 不得以"加载中"呈现 |

**一个必须承认的边界**：心跳只能证明"某个 HTTP 端点回答了"，**不能证明数据面在工作**（§3.5）。心跳的成功不得被渲染成"系统健康"——这直接违反 `P-3`（禁止无主聚合/全局健康）。

**第二个边界（规范级，必须写进实现）**：`fetch` 的结果只有两类——
- **拿到 `Response`**：包括 4xx、5xx、503。**这些不是异常**，是成功的 resolve。
- **抛 `TypeError`**：网络层失败，**不带 status、不带 header**。

因此"本地网络断"与"网关进程挂了"在 `fetch` 层面产生**完全相同的信号**。这不是实现偷懒，是平台的可观测性上限。这正是 `O-11` 要求"显示无法判断"的规范依据，也是 `O-17` 的全部内容。

### 4.6 离线队列：能排队什么、不能排队什么

**能排队**（L3 的唯一合法内容）：

| 能排队 | 为什么安全 | 恢复后必须做什么 |
| --- | --- | --- |
| **"我想做 X"的草稿**（如"把 if-lan0 划进 zone-trust"） | 无副作用 | 重新 `plan`；展示计划差异；重新确认；`S-3.2`、`S-3.7` |
| **只读查询请求**（如"查这个域名为什么解析成这样"） | 幂等、无副作用 | 直接重放，但结果必须标注"这是 T 时刻排的队" |
| **表单输入的草稿** | 无副作用 | 恢复后回到表单，不自动提交 |

**不能排队**（必须明确拒绝）：

| 不能排队 | 为什么 | 界面必须说什么 |
| --- | --- | --- |
| 任何带**不可逆点**的动作 | 离线时无法展示不可逆点的影响范围（需要读实际资源） | "此操作需要在线，因为它会改变 X 且不可逆" |
| 任何需要**自锁检查**的动作（停用最后一个管理入口） | 自锁判定必须有服务端的当前入口列表 | "此操作需要在线，因为它需要确认不会锁死" |
| 任何**授权** | `S-3.7`：授权绑定精确输入，输入变化即失效；离线时无法知道输入是否变化 | "授权必须在线完成" |
| 任何**签发/撤销**（证书） | 依赖外部 CA 交互，离线时结果不可知 | "签发需要在线" |
| 任何**实时性动作**（触发 sync、重启） | 语义就是"现在做" | "此操作必须在线" |

**冲突处理（恢复后）**：

1. **草稿先与当前状态对比**，不直接进 plan。差异必须逐项展示（`S-3.5`：范围逐项确认）。
2. **revision 冲突**：草稿基于的 revision 与当前不同 → 必须展示"你离线时，这些对象变了"，并让用户选择（放弃草稿 / 基于新状态重新编辑）。**不得自动合并**（`S-4.6`：冲突必须显示为冲突，不得择一）。
3. **重放必须是用户的显式动作**，不得自动。理由：离线期间系统可能发生了用户不知道的变化（别人改的、自动恢复的），自动重放等于替用户做了决定（`P-5`）。
4. **草稿必须有时效声明**：一个放了三天的草稿，其正确性依赖的外部状态几乎必然变了。建议：草稿显示"创建于 T，已放置 D"，且超过某阈值时**默认行动变为"丢弃"而非"恢复"**（`P-6`：非正常状态必须有唯一主行动）。

### 4.7 一个被忽略的机制：`Clear-Site-Data` 与"登出必须真的登出"

如果做了 SW + IndexedDB 快照，**"登出"这个动作的行为发生了质变**：登出之后，浏览器里仍然躺着完整的配置快照。在多管理员场景（`view-inventory.md` 的 V-02 有"会话列表"与"撤销会话"）下这是安全问题。

**要求**：登出响应必须带 `Clear-Site-Data: "cache", "storage"`，且必须清除 SW 注册与 IndexedDB[P：MDN 明确 `"storage"` 包含这两者；W3C 规范亦确认 `"storage"` 会注销 service worker 并删 IndexedDB——[Clear Site Data 规范](https://w3c.github.io/webappsec-clear-site-data/)]。**并且必须验证清除成功**——如果 SW 仍然控制着页面，下一次导航仍可能从旧 cache 返回内容。这是一个必须实测的验收项，不是"加一个响应头"。

**兼容性**：Chrome 61 / Firefox 63 / **Safari 17**[P：tech.md §7.3 取证]。**旧版 Safari 没有这个头**，因此必须有一个 JS 侧降级路径（显式 `registration.unregister()` + 清 IndexedDB），且该降级路径必须在登出流程里被执行、而不是"如果有就顺手调一下"。

**这条还有一个本文未预料到的正面用途（来自规范作者的一句注释）**：W3C 的 Clear Site Data 规范里写着 —— *"Installing a Service Worker guarantees that a request will go out to a server every ~24 hours."*[P：同上] 配合 SW 规范对"stale"的 86400 秒定义，**这意味着"发一个带 `Clear-Site-Data` 的响应"是一条有保证能送达客户端的通道**（因为浏览器约每 24 小时会为更新 SW 发起请求）。**对 Loimi 的用法**：这是"远程让一个跑着旧版本的浏览器丢弃它的离线状态"的唯一有保证手段——`O-13` 需要一个"卸载 SW 的远程开关"，这就是它的实现基础。

**相关的反向要求**：**不得**在非登出路径上发这个头（例如普通的重启），否则一次重启会清掉所有离线能力——**恰好在你最需要它之前。**

---

## 5. 业界先例

### 5.1 网络设备的配置回滚（最直接可移植的一类）

**完整取证见 §3.2.1 的六机制表**。这里只写从先例学到、而 Loimi 自己推不出来的判断：

1. **LuCI 是结构上最接近 Loimi 的先例，而且它的计时器在设备端。** rpcd 在 `apply` 时把 `/etc/config/*` 快照到 `/var/run/rpcd/snapshot-files/` 与 `snapshot-delta/`，然后挂一个 `uloop_timeout`；超时回调直接 `rpc_uci_do_rollback()`[P：rpcd `uci.c`]。**"面板失联"是这个机制预期会发生的事**，2018 版 `apply_widget.htm` 里就有专门的字符串 *"The device could not be reached within %d seconds after applying the pending changes, which caused the configuration to be rolled back for safety reasons."*[P] —— **这就是 Loimi 需要的那句文案的范本。**
2. **回滚保护会误伤，所以必须有 unchecked 逃生门。** LuCI 在超时后给"我确信配置是对的，直接提交"的选项[P]。本文把这列为 `O-6-c` 的必备项。
3. **`commit confirmed` 的确认不绑会话，LuCI 的绑——后者是缺陷。** Junos 确认就是一条普通 `commit`[P]；LuCI 的 `confirm` 要求同一 ubus 会话[P]。**Loimi 必须选 Junos 的形态。**
4. **默认窗口的跨度很大，且随场景变化**：`iptables-apply` 10 秒、LuCI 60（rpcd 常量）/ 90（当前配置）、`netplan try` 120 秒、Junos 600 秒。跨度来源是**需要人工验证的量**：`iptables-apply` 只需回答 y/n；Junos 需要真的 ping 通、看流量。**Loimi 应按变更类型分档**（本文建议值见 §10 U-18）。
5. **RouterOS 的 100 条变更上限是一个必须反向设计的失败模式。** 原文：超过 100 条后 *"the session leaves safe mode and no changes are undone"*[P] —— **机制在最需要它的时候（大规模变更）静默失效。** Loimi 必须反过来：变更数量超过阈值时**拒绝进入倒计时回滚模式并明确告知**，而不是静默退出保护。
6. **Junos 的超时依赖系统时钟。** 原文：*"In case the system time is modified while a `commit confirmed` is pending, the remaining time until commit execution might get shortened … or prolonged"*[P]。**这个坑对 Loimi 特别相关**，因为 Loimi 自己管理时间同步（V-03），而"改时区/触发同步"是一个正常的运维动作。**倒计时必须用单调时钟（monotonic），不能用系统时间。**
7. **回滚历史必须可查询。** Junos 有 `show system commit` 显示 pending commit[P]；RouterOS 有 `/system/history`[P]。**用户必须看得见"有个回滚正在倒计时"**，否则它会变成一个惊喜。

### 5.2 一个必须记录的反向案例：OPNsense 删掉了自己的倒计时回滚

这是本研究里**最有信息量的单个先例**，因为它是一次"做了、坏了、删了"的完整循环。

- **它存在过**：60 秒 savepoint 回滚，`savepoint()` 返回 revision，`cancelRollback(sp)` 取消。
- **它的实现是**：`rollback_timer.php` 里 `for ($i = 0; $i < 60; ++$i) { if (!file_exists($lckfile)) exit(0); sleep(1); }`，靠 `/tmp/filter_<rev>.lock` 文件存亡判断确认[P：[opnsense/core@17b8461](https://github.com/opnsense/core/commit/17b8461.patch) 的被删代码]。
- **它被删了**：2026-06-18，PR #10411，删除 202 行。PR 理由：*"no consumers in GUI are left, and we don't know of any external API consumers"*；被删的 API controller 里三处注释写着 *"// XXX: Not directly used by GUI, should be removed at some point"*[P]。
- **它有 bug**：同 PR 关联的 bug 是 *"Firewall filter rollback never fires: savepoint returns a rounded revision that cannot match a backup filename"*[S：搜索摘要，未取到 issue 正文]。

**从这一个案例能读出三条**：

1. **"倒计时回滚"在真实产品里会被删掉，原因通常不是机制错，而是"没人用"。** 为什么没人用？因为这个机制**只在 API 上暴露、GUI 没有消费者**。**这对 Loimi 的教训是**：如果倒计时回滚做成了后台能力而界面上没有真实的一等流程（倒计时可见、确认入口、unchecked 逃生门、回滚历史），它就等于没做。
2. **它的实现形态（PHP sleep 循环 + `/tmp` 锁文件）是最脆弱的可能实现。** `/tmp` 在重启后清空；锁文件的存在与否不足以表达"确认"这个语义；revision 取整导致匹配不上备份文件名。**这正好说明 O-6-a 的要求（独立进程/systemd timer）不是过度设计**——用轮询循环做计时器，一旦进程被重启或 `/tmp` 被清理，回滚就丢了。
3. **它是"回滚保护会误伤且没有逃生门"的受害者**：图形界面上没有消费者，很可能正是因为"每次改防火墙都怕被莫名其妙回滚"。

### 5.3 云控制台：`EC2` 在实例不可达时给什么

AWS 的做法**不是**显示"最后已知状态"，而是提供**四条带外证据 + 一个带外动作**：

| AWS 提供 | 内容 | 对 Loimi 的对应 |
| --- | --- | --- |
| **Console output** | 控制台输出，最多最近 64 KB | 网关的内核/服务日志缓存 |
| **Screenshot** | 屏幕截图，JPG ≤ 100 KB | 无（Loimi 无显示） |
| **Serial console** | 交互式串口 | 物理 console |
| **Reboot** | 带外重启，不需要实例可用 | 带外重启 |
| **Status checks** | 每分钟一次 system/instance 检查 | 心跳探测（但只覆盖监控面，见 §4.5） |

取证：*"Console output is a valuable tool for problem diagnosis. It is especially useful for troubleshooting kernel problems and service configuration issues that could cause an instance to terminate or become unreachable before its SSH daemon can be started."*；*"Only the most recent 64 KB of console output is available."*；*"The ability to reboot instances that are otherwise unreachable is valuable … Just as you can reset a computer by pressing the reset button, you can reset EC2 instances using the Amazon EC2 console, CLI, or API."* — [AWS EC2: Troubleshoot an unreachable instance](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/troubleshoot-unreachable-instance.html) `[P]`

**可移植的核心教训**：

> **AWS 从不试图让控制台"在实例里"。** EC2 控制台能工作，正是因为**它不在那台 EC2 实例里跑**。

AWS 把这件事写成了设计原则，不是个案：*"A control plane is the machinery involved in making changes to a system … A data plane, in contrast, is the daily business of those resources … An impairment of the Amazon EC2 control plane means that during the event the physical server might not see updates like a new EC2 instance added to a VPC, or a new Security Group rule. However, the traffic it had been able to send and receive before the event will continue to work."*；*"our best practice is to separate systems along the control and data plane boundary."* — [AWS Builders' Library: Static stability using Availability Zones](https://aws.amazon.com/builders-library/static-stability-using-availability-zones/) `[P]`

### 5.4 Kubernetes：控制面分离的教科书，以及一个反面教材

**正面**：K8s 把 etcd / apiserver / scheduler / controller-manager / kubelet 拆成独立组件，因此**节点故障不杀死 API**，API 故障不杀死工作负载。

**反面**：**Kubernetes Dashboard 是一个跑在集群里的 Pod**，因此它随集群一起死。该仓库已被归档（`kubernetes-retired/dashboard`）[P：仓库页显示归档]。社区记录：*"The Kubernetes Dashboard project is now archived and no longer being maintained. Users are encouraged to switch to Headlamp, which has been moved to the Kubernetes SIG-UI."* [S：[Last Week in Kubernetes Development, 2026-01-04](https://lwkd.info/2026/20260108)]

**但必须诚实地限制这个案例的解释力**：归档原因按记录是 **"lack of active maintainers and contributors"**（维护者不足），**不是**"与被管理物共命运"。因此这个案例**不能**证明"同生共死的面板必然失败"。它只能证明：**这类面板容易被替代，而替代者同时提供 in-cluster 与 desktop 两种形态**[P：[Headlamp in-cluster 文档](https://headlamp.dev/docs/latest/installation/in-cluster/)] —— **desktop 形态正是"跑在被管理物外面"的那条带外路径。**

### 5.5 PWA 离线后台：官方指导是"不要"，以及一条有据可查的事故链

**诚实结论**：`[NV]` 本文**未找到任何公开的、具名的、自托管管理面板 PWA 离线成功案例**。能找到的全是内容消费类应用与通用策略文章；`[NV]` 也**未找到**"缓存陈旧管理后台 HTML 导致生产事故"的正式 post-mortem——找到的是**开源修复提交**。**这不构成否决，但它意味着 Loimi 在这个方向上是首创者，不能引用先例背书。**

**官方指导对 SSR 面板是明确不友好的**：

> *"As a general rule, do not use long-lived Cache-Control headers to cache the HTML response for a navigation request."* — [web.dev: Handling navigation requests](https://web.dev/articles/handling-navigation-requests) `[P]`

app shell 模式的**前提条件**是外壳必须是空壳：

> *"This HTML should be bare-bones, consisting of, perhaps, a generic loading indicator or skeleton content."* `[P]` 同上

**这两句合起来构成对 SSR 的直接否决**：Leptos SSR 返回的 HTML 已把设备当前状态、表单值、nonce、资源版本号渲染进去——**它不是骨架，它是内容**。缓存它得到"陈旧状态 + 陈旧表单结构"，不是"等待水合的壳"。这正是 §1.2 的矛盾，现在有了官方出处。

**一条有据可查的事故链**（Next.js 后台，与 Loimi 同构：**面板自己的缓存让它连不上面板的修复版本**）：

> *"After every deploy the dashboard goes blank in Chrome and a reload spins until the tab is reported unresponsive. The service worker registered by the previous build stays installed: a deploy that ships `sw.js` with the same bytes does not install a new worker generation, so the old worker keeps answering `/_next/static/<old-build>/` from its cache after those files are gone."* — [OmniRoute PR #15017](https://github.com/diegosouzapw/OmniRoute/pull/15017) `[P]`

根因两条，第二条对 Loimi 尤其重要：

> *"1. `navigationFallback` replayed cached navigation responses when the network failed. The cached shell references `/_next/static/<old build>/` chunks that are gone after a deploy, so the page booted and died on chunk 404s … 2. The worker URL never changed, so an old worker only updated after a successful navigation to the new build -- exactly the thing the old worker was breaking."* — [OmniRoute commit 6e038ef](https://github.com/cheaper-inference/OmniRoute/commit/6e038ef1a65d485d7d855e3a63dead47c1bb9235) `[P]`

**框架层的正解（Angular）**——HTML 与它引用的资源必须绑成同一版本：

> *"To preserve application integrity, the Angular service worker groups all files into a version together."* / *"it is not valid to serve the old `index.html`, which calls `startApp()`, along with the new bundle, which defines `runApp()`."* / *"If a particular file fails validation, the Angular service worker attempts to re-fetch the content using a "cache-busting" URL parameter … If that content also fails validation, the service worker considers the entire version of the application to not be valid and stops serving the application."* — [Angular service worker devops](https://angular.dev/ecosystem/service-workers/devops) `[P]`

**一个有据可查的成功样板（Home Assistant 前端）**，其边界恰好是 Loimi 应当抄的：

- 导航（HTML）`NetworkFirst`，`NAVIGATION_TIMEOUT_SECONDS = 3`（3 秒拿不到网络就回落缓存）
- `/api`、`/auth` **一律 `NetworkOnly`** —— **写路径永不离线**
- 回落的触发条件严格：只对 404/5xx 生效，且**只允许状态 200 覆盖缓存**（*"Only a 200 may replace the cached shell: a proxy redirect is status 0 and would be replayed"*）
- 源码注释直接说明陈旧的后果：*"A stale index imports deleted bundles, so the cache is only a fallback"*

— [Home Assistant `service-worker.ts`](https://raw.githubusercontent.com/home-assistant/frontend/dev/src/entrypoints/service-worker.ts)、[`service-worker-navigation.ts`](https://raw.githubusercontent.com/home-assistant/frontend/dev/src/util/service-worker-navigation.ts) `[P]`

**本文对这条先例的判断**：HA 的"离线成功"是**只读外壳离线、写路径永远在线**，且它**不是 SSR**（前端是客户端渲染的 SPA，外壳天然是空壳）。**Loimi 若做 PWA，必须抄它的边界（写路径绝不离线、只允许 200 覆盖、导航 3 秒超时回落），但不能抄它的外壳假设**——因为 SSR 的 HTML 不是空壳，这就是本文 §4.3 要引入"自描述快照"的原因。

### 5.6 Terraform / Ansible：dry-run 的边界

| 机制 | 能保证什么 | 不能保证什么（官方原文） |
| --- | --- | --- |
| `terraform plan` | 预览变更；`-out=FILE` 可保存为可执行计划 | *"The plan command alone does not actually carry out the proposed changes"*；且 *"other changes made to the target system in the meantime might cause the final effect … to be different than what an earlier speculative plan indicated"* `[P]` |
| `terraform apply` 部分失败 | 已发生的资源写入 state | **★ 官方明说**：*"Terraform does not automatically roll back a partially-completed apply. After you resolve the error, you must apply your configuration again"* `[P]` |
| state 锁 | 防两个写入者 | 不防"坏的写入者"；`force-unlock` 的文档警告 *"If you unlock the state when someone else is holding the lock it could cause multiple writers"* `[P]` |
| Ansible `--check` | 报告将变更什么 | **★ 关键盲区**：*"Modules that do not support check mode report nothing and do nothing."* `[P]` 且 *"Errors caused by … unreachable hosts do not trigger the `rescue` or `always` sections of a block"* `[P]` |

— [Terraform plan](https://developer.hashicorp.com/terraform/cli/commands/plan)、[Terraform apply](https://developer.hashicorp.com/terraform/cli/commands/apply)、[Terraform state locking](https://developer.hashicorp.com/terraform/language/state/locking)、[Ansible check mode](https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_checkmode.html)、[Ansible blocks](https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_blocks.html) `[P]`

**三条可移植的教训**：

1. **"没有自动回滚"可以是一个正当的产品决定，前提是明说。** HashiCorp 直接在文档里写这句话。**Loimi 的对照要求**：要么用 §3.2 兑现回滚承诺，要么像 Terraform 一样明确不做——**但不可两者都不做**（那会让用户以为有保护）。
2. **Ansible 的 `rescue` 盲区命中 Loimi 的最坏场景**：*"unreachable hosts do not trigger rescue"* —— **补偿逻辑挂在"能连上"的前提上，而"连不上"恰恰是最需要补偿的时候。** 这直接支持 `O-7`：回滚不能依赖"能连上"。
3. **plan 会过期且要重算**：*"you should always re-check the final non-speculative plan before applying"*。这与 Loimi `../models/management/design.md` 的"计划有效期"要求完全一致，是独立佐证。

### 5.7 带外管理路径：唯一能救 T3 的东西，且有官方依据

**这一节的重要性在于：它把"管理面必须独立"从 Loimi 的偏好升级为有出处的行业原则。**

| 机制 | 依赖 | 能否救 T3 | 取证 |
| --- | --- | --- | --- |
| BMC / IPMI / Redfish | 独立管理芯片与网络 | ✅ | [DMTF：IPMI 规范已停止演进](https://www.dmtf.org/standards/ipmi) `[P]`（*"No further updates to the IPMI specification are planned or should be expected."*）；后继 Redfish `[P]` |
| 串口 console | 物理线缆 | ✅ | — |
| 硬件看门狗 | 独立计时器 | ✅（自动重启） | **默认关**：systemd 文档 *"By default, `RuntimeWatchdogSec=` defaults to 0 (off)"*，且 *"This feature requires a hardware watchdog device to be present"* — [systemd-system.conf(5)](https://www.freedesktop.org/software/systemd/man/latest/systemd-system.conf.html) `[P]` |
| 软件看门狗 | 同机 systemd | 部分（systemd 自己死则无效） | 同上 |
| `systemd-boot` boot counting | 同机 UEFI | ✅（自动回退到上一个能启动的内核） | *"The boot manager implements boot counting and automatic fallback to older, working boot entries on failure."* — [systemd-boot(7)](https://www.freedesktop.org/software/systemd/man/latest/systemd-boot.html) `[P]` |
| RAUC A/B 槽 | bootloader + 可切换介质 | ✅ | *"RAUC provides explicit commands and a D-Bus Method to mark the booted slot group as either good … or bad"* — [RAUC](https://rauc.readthedocs.io/en/latest/using.html) `[P]` |

**官方依据（这是本节最值得记住的部分）**：

CISA 有独立一节讲带外管理：*"OoB management uses alternate communications paths to remotely manage network infrastructure devices. … it is the most secure option for network managers to adopt."*；建议项原文 *"Ensure that management traffic on devices comes only from OoB."* — [CISA: Securing Network Infrastructure Devices](https://www.cisa.gov/news-events/news/securing-network-infrastructure-devices) `[P]`

IETF 的术语 RFC 把管理面单独定义，并指出其状态是**持久的**：*"`Management Plane (MP)` - The collection of functions responsible for monitoring, configuring, and maintaining one or more network devices or parts of network devices."* / *"Persistent state is usually associated with the management plane."* — [RFC 7426](https://www.rfc-editor.org/rfc/rfc7426.txt) `[P]`

**这条对 Loimi 的启示是具体的**：**配置是持久状态，转发是瞬时状态**（RFC 7426 的分类 + AWS 的 control/data plane 划分）。**持久状态必须在数据面崩溃时仍可读写**——这已是学界与业界的共识词汇，不是 Loimi 的特殊需求。

**boot counting 对 Loimi 的启发（最容易被忽略、也最容易移植的一条）**：

`systemd-boot` 的机制是"**计数器在文件名里**"——`foo+3.conf` → `foo+2-1.conf` → …… → `foo+0-3.conf` 视为 bad[P]。它的三个性质值得抄：

1. **状态存在于一个即使系统起不来也能被读取的地方**（ESP 分区，由 bootloader 而非 OS 读）。
2. **递减是自动的、无条件的**（每次尝试都减，不依赖任何服务成功）。
3. **"成功"必须由一个显式的、独立的信号标记**（`systemd-bless-boot.service` 在 `boot-complete.target` 达成后改名去掉计数）[P]。

`RAUC` 把同一条原则说得更直白：*"Since the definition and detection of a successful boot is system-dependent, RAUC provides explicit commands … to mark the booted slot group as either good (confirmed working) or bad (non-working)."*[P]

**映射到 Loimi**：**"这次启动是否成功"应当由一个独立的、可在下次启动被检查的标记表达**，而不是由"进程起来了"推断。这直接对应 `../models/management/design.md` 的"重启后由 operation、desired 和实际资源对账恢复"——**对账需要一个"上次启动是否完成"的标记作为输入**，否则无法区分"正常重启"与"启动到一半就崩了又重启"。

这是本文认为**最值得新增的一条设计**：**启动成功标记**（一个持久化的、由启动流程最后一步写入、由下次启动第一步读取并清除的小文件/记录）。它恰好是 `../models/management/design.md` 已列失败模式所缺的那一项输入。**注意 systemd 的默认关状态是一个警告**：具备能力与启用能力是两件事，事故往往发生在后者没做的时候。

## 6. 设计原则（可判定）

格式沿用 `design-framework.md`：**标准 / 判定 / 违反 / 来源**。编号 `O-1` – `O-17`，前缀 O 表示 offline。每条只写可判定的内容；凡本文推导而非既有文档要求的，在来源里标〔推导〕。

### O-1 离线等级必须由三个可观测属性推出，且必须逐视图声明

- **标准**：每个视图必须声明其离线等级（L0–L4），且该等级必须能由「外壳可缓存性 / 快照可序列化性 / 写意图可排队性」三个属性复算得出。同一视图在任意入口的等级必须相同。等级必须写入设计文档（本表 §2.5 为初始值），不得由实现自行决定。
- **判定**：对每个视图，检查其等级声明是否存在；用三个属性独立复算并与声明比对；检查同一视图在不同导航入口下是否声明一致。
- **违反**：某视图未声明等级而其实现"碰巧能离线打开"；两个入口对同一视图给出不同等级；某视图声明 L2 但其数据含秘密明文（快照可序列化性为否）。
- **来源**：§2.2、§2.5；〔推导〕类比 `S-3.1`（危险等级由三属性推出而非名称）

### O-2 等级由最低的那一项决定，不得以平均值或"大部分功能还在"声称更高

- **标准**：L 等级 = min(四项能力)。任何"主要功能可用"的措辞不得用于替代逐项声明。L0 视图不得被呈现为"暂时不可用"（`暂不可用` 是 `data-contract.md` 词表里的独立词，语义是"服务端暂时拒绝"，不是"离线时不可用"）。
- **判定**：对每个 L1+ 声明，逐项检查四项能力；检查是否存在一项为否而等级仍为高的情形；检查 L0 视图的措辞是否与 `暂不可用` 混淆。
- **违反**：某视图离线后"能看不能翻页"被声明为 L2；把 L0 的实时流视图标注为"降级可用"。
- **来源**：`P-1`、`P-2`；`data-contract.md` §R3

### O-3 任何离线呈现必须自述"这是快照"，且必须给出时点与来源 revision

- **标准**：离线呈现的每一个界面必须包含三项且不可折叠隐藏：①快照获取时刻（服务端时钟，不是客户端时钟）；②来源 revision 集；③本次未取得的部分及具名原因。缺任一项即该呈现不得显示任何业务数据。
- **判定**：断网后打开每个 L1+ 视图，检查三项是否同时可见；检查时点是否为服务端时钟（构造客户端时钟错误的场景，验证显示不变）。
- **违反**：离线界面只显示"离线模式"横幅而无时点；用客户端时间戳当快照时刻；把 `unknown` 的字段留空而不给原因。
- **来源**：`P-1`、`S-2.1`、`S-2.3`、`S-2.6`、`S-8.5`；〔推导〕"快照时刻必须用服务端时钟"是因为网关时钟本身可能不准（V-03 专门处理这件事）

### O-4 离线时不得使用任何"当前/最新/现在"措辞，也不得显示不可知的进度

- **标准**：离线态下，界面上不得出现"当前""最新""实时""现在"等断言当下的措辞；不得显示任何进度百分比（重启进度、应用进度）。只能显示"最后已知于 T"与"已等待 X / 上限 Y"。
- **判定**：断网后全文搜索上述词；构造"正在重启"场景，检查是否有百分比。
- **违反**："网关正在重启（60%）"；"当前连接的设备：3 台"（实际是两小时前的 3 台）。
- **来源**：`P-1`、`S-2.1`；§3.1、§3.3

### O-5 离线不得产生任何"看起来像已执行"的写

- **标准**：离线时排队为草稿的写，必须全程显示为草稿，且必须满足：①不得出现在 operation 账本中（它不是 operation）；②不得显示任何"已提交/已受理/已应用"状态；③必须显示"未提交"与"恢复后需重新计划"。L3 的实质是"意图保存"，不是"离线执行"。
- **判定**：离线执行每个 L3 允许的写，检查账本是否有条目；检查状态词是否落在 `accepted/persisted/effective/applied/actual` 任一段上（落上即违反）。
- **违反**：离线点了"保存"显示"已保存，将在恢复后应用"（"已保存"是这个违反的典型形态——它保存的是草稿，不是配置）。
- **来源**：`P-4`、`S-3.2`、`S-3.8`；§2.3 限制二

### O-6 倒计时回滚的定时器必须由"apply 杀不掉的实体"持有

- **标准**：任何支持倒计时回滚的变更，其定时器必须满足：①位于**不被本次 apply 修改**的组件内；②该组件在**同机进程崩溃**后仍能存活（独立进程或 systemd timer 即满足）；③计划中必须写明它**不覆盖**哪些失败面（至少：整机断电、内核死）。若任一条不满足，该变更不得提供倒计时回滚，且计划必须明确说明"本次变更无自动回滚"。
- **判定**：对每个支持倒计时回滚的变更，执行"apply 即杀发起进程"实验，检查回滚是否在有界时间内发生；检查计划是否声明持有者与"不覆盖"范围。
- **违反**：在发起请求的 `async` 任务里 `sleep` 后回滚；用轮询循环 + `/tmp` 锁文件做计时器（OPNsense 删掉的那个实现）；计划说"支持自动回滚"但未说明它救不了整机失败。
- **来源**：§3.2.3 O-6-a；先例：rpcd 用 `uloop_timeout` 在设备端计时[P]、OPNsense 的 PHP sleep 循环实现被删除[P]；〔推导〕"必须在不共享任何失败面之处"不可实现，故降为"不被本次 apply 修改 + 能扛同机进程崩溃"

### O-7 倒计时回滚必须基于应用前的完整快照，且回滚失败必须成为一等公民状态

- **标准**：①回滚的输入必须是 apply 前持久化的、自述完整性的旧状态快照，不得是"补偿步骤列表"；②回滚超时触发必须记录为一条新 operation，状态为"因超时自动回滚"，不得呈现为用户取消；③回滚失败必须进入 `needs_recovery`，且该状态必须能从带外路径看到（否则回滚机制在最坏情况下静默失效）。
- **判定**：检查每次触发倒计时回滚的变更是否有 apply 前快照；构造"回滚也失败"场景，检查是否进入 `needs_recovery` 且带外路径可达。
- **违反**：回滚靠"执行逆操作"；超时回滚显示为"已取消"；回滚失败只写日志。
- **来源**：§3.2.3 O-6-b/O-6-e；`S-1.17`（`needs_recovery` 是独立终态）、`../models/management/design.md`；先例：六机制皆为整份恢复而非逆操作[P]

### O-8 确认必须能在"新会话"完成，且必须提供 unchecked 逃生门

- **标准**：倒计时回滚的"确认"必须满足：①是一次新的显式动作（产生一条 operation）；②凭据**不绑定发起 apply 的传输会话**，能在新浏览器会话/新连接上使用，且绑定到具体 operation id；③是此时界面上**唯一**的主行动，且不得是"重试"或"重新应用"；④超时后必须提供**unchecked apply**（"我确信配置是对的，直接提交，不要自动回滚"）作为显式逃生门，且该逃生门的后果必须前置说明。
- **判定**：断开并重建会话后尝试确认，检查是否可行；检查是否存在 unchecked 通路及其前置说明；检查主行动唯一性。
- **违反**：确认按钮绑原会话，导致"改对了也保不住"；只有自动回滚而没有逃生门（用户会改用 unchecked 绕过，或干脆不敢改）；确认入口与"重试"并列。
- **来源**：`P-6`、`S-3.7`、`S-3.9`；先例：LuCI `confirm` 要求同一 ubus 会话（该缺陷的实证）[P]、LuCI 的 "unchecked apply" 逃生门[P]、Junos 确认就是普通 `commit`[P]

### O-9 逃生路径必须在变更提交前可见，且必须逐条指名"依赖什么活着"

- **标准**：任何可能切断管理连通的变更，其计划必须包含逃生路径清单；清单每条必须写明：路径名称、依赖的实体、能救哪些失败拓扑、以及该路径与本次变更的失败面**为何不同**。列不出差异的路径不得列入。
- **判定**：对每个高危变更检查计划是否含清单；逐条检查是否有"依赖什么"与"失败面差异"两栏；检查清单是否在确认之前可见。
- **违反**：计划只说"注意可能断连"而不给回来的路；清单里列两个同进程的端口当两条路径。
- **来源**：`P-5`、`S-3.4`；§3.2.5；`../models/management/design.md`（自锁拒绝须给替代路径）

### O-10 重连必须终止，且终止态必须切换到唯一主行动

- **标准**：任何自动重连策略必须有：①间隔上限；②总时长上限；③到达上限后的具名终止态；④终止态下的唯一主行动（通常是"查看逃生路径"或"查看最后快照"），且该行动不得是"继续等待"的变体。重连期间必须显示已尝试次数与下次尝试时刻。
- **判定**：制造永久不可达场景，检查是否在声明的上限内进入终止态；检查终止态的主行动是否唯一且非"重试"。
- **违反**：无限指数退避；终止态显示"请稍候"（死胡同，`P-6`）；终止态给"重试"和"重新连接"两个平级按钮。
- **来源**：`P-6`、`S-3.9`；§3.1

### O-11 不得猜测不可区分的原因；证据不足必须显示为不足

- **标准**：当"网关不可达"与"本地网络断"在可观测信号上不可区分时，界面必须显示"无法判断"并列出两种可能，不得择一断言。仅当存在可达的独立参照点时，才可断言"本地网络可达，问题在网关侧"。参照点本身不可达时不得推断为本地网络问题。
- **判定**：构造三种场景（网关断/本地断/两者都断），检查界面结论；检查是否存在"网关已离线"这类整机断言；检查参照点不可达时的措辞。
- **违反**：显示"网关已崩溃"；显示"网络已断开"（当参照点也不可达时）；用 `navigator.onLine` 作为判断依据。
- **来源**：`P-1`、`S-2.1`；§3.4；HTML 规范原文 *"This attribute is inherently unreliable"*[P：[HTML Standard §system-state](https://html.spec.whatwg.org/multipage/system-state.html)]、MDN *"only provide hints when the user may seem offline"*[P]

### O-17 网络失败的分类必须建立在正确的原语上：`fetch` 只有"拿到响应"与"抛 TypeError"两类结果

- **标准**：任何"区分网络断/网关挂/服务端拒绝"的实现，必须建立在以下规范事实之上，不得假定 `fetch` 会因 5xx 而 reject：
  - **HTTP 5xx / 503 / 4xx 都是成功 resolve 的 `Response`**，不是异常。因此"服务端拒绝"与"服务端不在"必须由**两种不同的代码路径**判断（先看有没有拿到 `Response`，再看 status）。
  - **网络层失败统一抛 `TypeError`**，不带 status、不带 header。因此"本地网络断"与"网关挂"在 `fetch` 层面**产生完全相同的信号**——这正是 `O-11` 要求"显示无法判断"的规范依据。
  - **`navigator.onLine` 只说明"可能有网"**，不能说"你的服务器活着"。
- **判定**：检查错误处理是否对 `Response`（含 5xx）与 `TypeError` 分别处理；检查是否存在"catch 到异常就显示'网关不可达'"的写法；检查是否有任何地方用 `onLine` 推断服务器可达性。
- **违反**：把 503 当"网络错误"处理（会触发不必要的重连退避）；把 `TypeError` 当"服务端拒绝"处理（会显示错误的具名原因）；用 `onLine === true` 推出"网关应该能连上"。
- **来源**：`P-1`、`S-9.3`、`O-11`；规范依据：[Fetch 规范](https://fetch.spec.whatwg.org/)（网络错误 → `TypeError`）、[MDN `Window.fetch`](https://developer.mozilla.org/en-US/docs/Web/API/Window/fetch)、[HTML Standard](https://html.spec.whatwg.org/multipage/system-state.html)

### O-12 本地缓存的内容边界必须显式声明，且必须实现真正的登出

- **标准**：①SW 与 IndexedDB 的缓存范围必须维护为**可缓存路径白名单**（正列），白名单外不得进缓存；②秘密材料（凭据、私钥、密码、masked secret 的真实值）**永不**进快照；③登出必须发 `Clear-Site-Data: "cache", "storage"` 并验证 SW 注册与 IndexedDB 确实被清除；④非登出路径（如普通重启）不得发该头；⑤持久化存储申请（`storage.persist()`）的结果必须如实显示，被静默拒绝时不得声称"已保存"。
- **判定**：检查缓存白名单机制；对快照做秘密扫描；登出后检查 SW 与 IDB 是否清空（并用离线访问验证）；检查持久化申请失败时的措辞。
- **违反**：登出后离线仍能看到配置快照；把 `masked secret` 的引用连同可推断的上下文一起缓存；持久化被拒仍显示"数据已安全保存"。
- **来源**：`P-1`、`S-2.1`；§4.1、§4.2、§4.7；MDN `Clear-Site-Data`[P]、MDN Storage quotas[P]

### O-13 版本错配时宁可降级为纯静态，不得尝试水合

- **标准**：离线返回的壳必须带构建号；壳与 WASM/JS 版本不一致时必须禁用全部交互，退化为纯静态呈现，并显示具名原因。缓存必须按构建号命名，激活时删除旧 cache。新 SW 就绪时必须提供显式重载入口（不得依赖 `skipWaiting` 自动切换）。
- **判定**：构造"旧壳 + 新 WASM"场景，检查是否发生水合及其结果；检查 cache 命名是否按构建号；检查长开页面下是否出现更新入口。
- **违反**：旧壳水合新 WASM 产生"值对不上"的界面（`P-1` 最严重的一类）；页面开三天一直跑旧版本而无任何提示。
- **来源**：`P-1`；§4.4；Leptos 有专门的 Hydration Bugs 章节[P]、MDN 缓存版本化要求[P]

### O-14 壳不得包含会过期的业务数据

- **标准**：壳（预缓存的那一层）中不得出现任何随快照变化的业务数值、状态词、时间戳；壳只能包含分区标题、列定义、导航、快照槽占位。判定方法：把壳缓存 30 天后打开，界面上不得出现任何可被证伪的当下断言。
- **判定**：抽取缓存中的壳 HTML 全文，检查是否含业务数值/状态/时间；做 30 天时钟推进实验。
- **违反**：把"当前 62 个能力中 3 个异常"这类汇总烧进壳；把某次渲染的具体数据行留在壳里。
- **来源**：`P-1`、`S-2.1`；§4.3.1；与 `S-14.6`（呈现元数据随呈现可见）同源

### O-15 倒计时必须用单调时钟，且必须能容忍系统时间被修改

- **标准**：倒计时回滚的剩余时间必须基于**单调时钟**计算，不得基于系统墙钟。若实现只能读到墙钟，则必须在每次读取时检测墙钟跳变并据此修正（而不是被动接受）。理由：Loimi 自己管理时间同步（V-03），"改时区/触发 NTP 同步"是正常运维动作；而 Junos 已记录该缺陷——*"In case the system time is modified while a `commit confirmed` is pending, the remaining time … might get shortened … or prolonged"*。
- **判定**：在倒计时进行中修改系统时间（前跳与后跳各一次），检查剩余时间是保持不变还是被错误地拉长/缩短。
- **违反**：用 `SystemTime` 计算 deadline；改时间后回滚提前触发或永不触发。
- **来源**：先例：Junos `commit confirmed` 的时钟依赖（官方原文）[P]；〔推导〕Loimi 的时间管理是自身能力，故该缺陷在本产品上概率更高

### O-16 倒计时回滚本身必须可见、可查，且变更规模超阈值时必须拒绝而非静默降级

- **标准**：①存在"回滚在倒计时"这一状态时，它必须在一个全局可见的位置出现（不是只在发起它的那条 operation 详情里）；②回滚历史必须可查询，至少覆盖待确认与已回滚两类；③当单次变更规模超过预设阈值时，系统必须**拒绝**进入倒计时回滚模式并明确告知，不得像 RouterOS 那样"超过 100 条变更就静默退出 safe mode 且不回滚"。
- **判定**：制造"有回滚待确认"状态，检查全局可见性；查询回滚历史；构造超阈值变更，检查是拒绝还是静默降级。
- **违反**：回滚倒计时只在某个深层详情页可见；超阈值变更静默失去保护；回滚历史只在日志里。
- **来源**：先例：RouterOS Safe Mode 的 100 条上限且静默失效[P]、Junos `show system commit` 可查 pending[P]、RouterOS `/system/history`[P]；`P-1`、`P-6`

---

## 7. 对设计框架的补丁建议

本节给出**具体改动**，格式与 `integrate-round3.md` 一致：改哪、改成什么、为什么。**不改已有标准的意图，只补缺失的判定槽位。**

### 7.1 `design-framework.md` §2 `P-1` 需要扩展"证据不足"的边界

**现状**：`P-1` 的判定是"对界面上每一个状态断言，问'如果这条断言是错的，界面上有没有任何东西能暴露它？'"[P]

**缺陷**：`P-1` 只处理了"**证据存在但不足**"，没有处理"**证据通道不存在**"。这两个是不同的失败：前者是"查了，答案是未知"；后者是"根本没查成"。

**建议**：在 `P-1` 的判定行后**追加一条判定**（不改命题）：

> **判定（追加）**：对界面上每一个状态断言，再问"如果此刻无法再获取这条证据，界面会不会仍然显示它，并且不标注它的时点？"答"会"即违反。

**为什么这是扩展而不是新原则**：`P-1` 的命题已经覆盖（"证据不足时必须显示为不足"），只是判定方法漏了通道失效这一支。补判定比加原则更符合 `README.md` 的"框架不膨胀"约定。

### 7.2 `design-framework.md` §3.9「规模与性能感知」的 `S-9.3` 需要从四分改为五分

**现状**：`S-9.3` 原文为 *"正在取"、"取到了空"、"取不到"、"被截断"必须是四种不同呈现；不得用同一加载态覆盖。*[P：`design-framework.md` §3.9]。该条位于 **§3.9 规模与性能感知**，不在 §3.2。

**缺陷**："取不到"这一格混装了三件语义完全不同的事：

| 实际发生 | 语义 | 应显示的下一行动 |
| --- | --- | --- |
| 服务端回答了"没有这个数据" | **取到空** | 无需行动 |
| 服务端回答了"我不让你看" | **拒绝** | 申请权限 |
| 服务端**没有回答**（超时/断连/无监听） | **不可达** | 检查连接 / 查看最后快照 / 走带外路径 |
| 服务端回答了但不完整 | **被截断** | 缩小范围 |

**建议**：**改写** `S-9.3` 为五态（不新增编号，因为它是同一条判据的扩写）：

> **S-9.3（修订）取数状态必须五分**
>
> - **标准**："正在取"、"取到了空"、"拒绝"、"不可达"、"被截断"必须是五种不同呈现，不得用同一加载态覆盖。`不可达` 必须与 "取到了空" 共用零个视觉编码，且不得与 `unknown` 共用词。`不可达` 必须配且仅配两个入口：`重新查询` 与 `查看最后快照`；当该视图的离线等级为 L0 时，后者必须替换为具名说明"本视图无离线快照，因为 <原因>"。
> - **判定**：构造五种场景（含"网络层直接失败，服务端未产生任何响应"），检查呈现是否两两可分；检查 `不可达` 的措辞是否暗示了"服务端说没有"；检查 L0 视图的说明是否具名。
> - **违反**：取数失败显示为空列表；把 `不可达` 与 `unknown` 用同一个灰色块；`不可达` 时只给一个点了没反应的"刷新"；L0 视图在离线时显示"暂无数据"。
> - **来源**：原 `S-9.3` 的 R-085、V-05；追加 `S-2.1`、`P-6`；〔推导〕本节

**为什么不新增 `S-9.x`**：`S-9.3` 已经占住了这个位置。新增一条会让两条标准对同一件事给出不同基数（4 vs 5），而 `design-framework.md` §3.0 的纪律是同一语义只应有一条标准。**修订优于叠加。**

**这一条的意义**：它把"离线"从"一个特殊模式"变成"取数状态的一个正常取值"。**这是本文认为最重要的框架补丁**——一旦 `不可达` 是一等状态，全部 39 个视图的离线行为都有了统一的强制槽位，而不需要到处加 if。

### 7.3 `design-framework.md` §3.3「操作安全」需要新增"回滚承诺"标准

**建议**：新增 `S-3.13`（§3.3 现有到 `S-3.12`）：

> **S-3.13 回滚承诺必须可判定：谁持有、何时到期、失败怎么办**
>
> - **标准**：任何声明"可自动回滚"的变更，其计划必须逐项写明：回滚的持有者（进程/服务/外部）、触发条件、到期时刻、回滚依据（快照 id）、回滚的结果状态、以及回滚失败时的状态与出口。声明"可回滚"而无法指名持有者，等同于声明"不可回滚"，必须按不可逆处理并前置可见。
> - **判定**：检查每个含自动回滚的计划的六项；检查"持有者"是否与 apply 影响面重叠；检查回滚失败后的出口是否存在。
> - **违反**：计划写"失败会自动回滚"而实现靠进程内定时器；回滚失败后界面显示"已回滚"。
> - **来源**：`S-3.2`、`S-3.3`、`S-1.17`；§3.2.3；〔推导〕

### 7.4 `view-inventory.md` 需要给每个视图增加一列"离线等级"

**建议**：在 §一 总表的九个字段后增加第十二列 **离线等级（L0–L4）**，取值依本文件 §2.5。并在 §二 每个视图的"信息特质"表后增加一段"**离线行为**"，写明：①等级与依据；②离线时哪些能力必须灰化及具名原因；③是否有带外路径。

**理由**：39 个视图的特质分析里目前有"数据量级 / 更新频率 / 状态复杂度 / 不可压平的字段 / 时间维度 / 关联实体"六项信息特质，**缺"证据通道失效时怎么办"**。而这一项对自托管产品的权重，不低于"数据量级"。

### 7.5 `data-contract.md` 需要定义"快照"这个实体

**建议**：新增一节定义 `Snapshot`（或 `snap-` 前缀，避免与 `op-` 混淆），给出：主键、最小字段（§4.3.2 的九项）、与 `op-`/`revision` 的关系、以及**"快照不是 operation、不是备份"**的边界说明。

**理由**：`data-contract.md` §R1 要求"所有跨页实体使用固定前缀，同一前缀只表达一种东西"[P]。离线快照是一个新实体，若不定义前缀，实现时必然与 `op-` 或备份文件混淆。

### 7.6 `design-framework.md` §7 需要新增两条冲突

**F-13 SSR 首屏数据通达性与离线可缓存性冲突**

- **形状**：`../research/ui-framework-selection.md` 的结论要求 33/39 视图服务端渲染（数据烧进 HTML）；而离线要保留信息就必须能独立于 HTML 取到数据。同一份数据被要求"必须内联"与"必须可分离"。
- **卡在哪**：满足前者 → HTML 动态、不可预缓存；满足后者 → 需要额外的结构化输出，SSR 首屏若改为靠它渲染则丧失 SSR 收益。
- **涉及标准**：`S-4.1`、`S-9.2`、`S-14.6`、`O-3`、`O-14`
- **本文不裁决**：给出 §4.3 的化解方案（内联快照 JSON 作为 HTML 的附加产物，两条路各取所需），但**该方案需要一次 spike 验证**：内联一份 62 行 / 千行视图的快照 JSON 会使 SSR 响应增大多大？未实测，标 `[NV]`。

**F-14 长期打开的页面与"快速下发修复"冲突**

- **形状**：运维台长期不关页面（`../research/ui-framework-selection.md` 已记录"数小时到数天"），而 SW 默认等所有页面关闭才激活新版本[P]。若某版本修了安全漏洞，在长开页面下可能几天不生效。
- **卡在哪**：自动 `skipWaiting` → 长开页面可能"半新半旧"（O-13 的违反）；不自动 → 修复下发不可靠。
- **涉及标准**：`O-13`、`S-7.x`（地址稳定）
- **本文不裁决（现已由框架裁定，2026-12-06）**：`O-13` 给了一个方向（显式重载入口），本文原写"多久算太久"需要产品决定。**框架侧的裁定是"不定时长"**（`design-framework.md` §7.4 R-14）：改为三条可判定要求——构建号可见、发现更新后给出持续可见的整页重载入口、禁止自动切换；"多久内必须生效"降为部署 SLO 观测项。

### 7.7 §7.3 待定表需要新增三项

| # | 事项 | 影响 | 来源 |
| --- | --- | --- | --- |
| U-17 | ~~离线快照的保留策略（保留几份、多久、按视图分级还是一条策略）~~ **已裁定 → 本文 §4.2.1 + `design-framework.md` §7.4 R-37**：份数由 L 等级唯一确定（L0=0 / L1=1 / L2=3）；TTL 统一 7 天；降级顺序固定（先弃 L1 最旧 → L2 最旧 → 离线包残留 → 只留 V-30） | `O-3`、`O-12`、§2.5 全部 L1+ | 本文 §4.2.1 |
| U-18 | 倒计时回滚的默认超时与分档（防火墙/地址类 vs 服务重启类） | `O-6`、`S-3.13` | §5.1，本文给 60–120s / ≤300s 的**建议值**，需实测 |
| U-19 | ~~是否新增"独立应急页"（极小、无 SSR、独立认证）作为带外路径~~ **已裁定：不做 → `design-framework.md` §7.4 R-13**。L4 的物理基础是「第二条不共享失败面的可写入口」；只读页救不了写动作，可写页等于第二个管理面。V-03 的 L4 条件改为「部署提供了第二条可写管理入口」，不依赖新增页面 | `O-9`、V-03 的 L4 声明 | §3.2.5、§2.4；裁定见 §7.4 R-13 |

---

## 8. 对技术选型的修正建议

**总立场：保留 Leptos SSR + islands，但必须补三件东西；不补则本文建议的离线能力无法成立。**

### 8.1 保留的部分与理由

| 已定结论 | 本文是否维持 | 理由 |
| --- | --- | --- |
| Rust 全栈（ADR-0002） | **维持** | SW 是一份 JS 文件，但它与 vendored 库同性质（`../research/hypermedia-routes.md` §6.6 已把"vendored 第三方 JS 是否算自有源码"列为待裁定）。**若裁定为"自有源码"，则 SW 必须改写为 Rust→WASM——但 SW **本身必须是 JS 文件**（浏览器要求注册的 SW 是 JS），因此这条裁定必须允许"SW 作为唯一的必须 JS 产物"** |
| Leptos SSR + islands（33/6） | **维持** | islands 的机制与 SW 无冲突（§4.4）；6 个岛在离线时不可用是可接受的，因为它们恰好是 L0 的实时视图 |
| 33 视图零 WASM | **维持，但有代价** | 这个收益在离线时反转为成本：33 个视图没有客户端渲染能力，因此离线时**必须**靠 §4.3.3 的通用渲染器。**一个 island 换取 33 个视图的离线能力，这个交换是划算的** |
| 5 个客户端岛 | **维持** | 它们服务 V-24/V-26/V-33/V-32/V-28/V-39，其中 4 个是 L0/L1，岛的存在不增加离线负担 |

**关于 ADR-0002 的一条具体建议**：`../research/hypermedia-routes.md` §6.6 给了三个裁定选项。**本文建议采纳其中的第 1 项并增加一句**：

> 「自有源码」= Loimi 作者编写的代码；vendored 第三方产物按依赖登记。**另：Service Worker 脚本因平台要求必须为 JavaScript，属于"平台强制的非 Rust 产物"，须单独登记并限制为"无业务规则的缓存与生命周期管理"，不得包含任何业务判断逻辑。**

理由：这条限制与 `../research/hypermedia-routes.md` 对 5 个岛的同样限制（"无业务规则的渲染增强"）一致，且 SW 里写业务逻辑是**特别危险**的（它会在所有页面之前运行，且更新困难）。

### 8.2 必须新增的三件事

#### 8.2.1 快照作为一等产物（最高优先级）

每个视图的 SSR 输出必须**额外**包含一份结构化快照（§4.3.2）。这是本文全部建议的**前置条件**：没有它，L1 以上全部不可实现。

**需要 spike 验证的三件事**（本文均未实测，标 `[NV]`）：
1. 内联快照 JSON 对 SSR 响应体积的影响（62 行视图 vs 千行视图）。
2. 从 HTML 中抽取内联 JSON 进 IndexedDB 的可行性与在 SW 中的实现复杂度（SW 里没有 DOM，解析 HTML 需要正则或独立解析器 → **这是本方案最脏的一处**）。
3. 通用渲染器的实际表达能力：能否在不作弊的前提下表达 V-06 的四面状态、V-30 的账本时序。

**若第 2 项被证明不可接受**，替代方案是：**服务端额外提供一个 `/__snapshot/{view}` 端点**，返回纯 JSON。代价：在线时需要两次请求（但可以做 `<link rel=preload>` 或让 SW 在拿到 HTML 后再发一次）；**离线时这个端点不可用，但它的响应已经在 SW 的后台缓存里**。这个替代方案的逻辑更干净，只是多一次请求。**本文倾向替代方案**，因为它避免在 SW 里解析 HTML。

#### 8.2.2 通用离线只读渲染器（一个 island）

见 §4.3.3。WASM 增量估 **30–60 KB**（`[估]`：对照 Leptos 官方"全静态 24 KB / 单 island 166 KB"[P]，通用表格渲染器属于"单 island"量级的下限）。**这是 islands 架构为离线付出的唯一增量。**

#### 8.2.3 SW 作为架构组件而非优化

必须纳入版本管理、发布流程、回滚方案。具体要求见 `O-12`、`O-13`。**需要一个"卸载 SW"的远程开关**（`Clear-Site-Data` 是最直接的手段），否则一次 bug 会永久留在用户浏览器里。

**这条有一个刚发生的实证**：OPNsense 的 60 秒回滚机制在 2026-06 被整个删除，PR 理由是"GUI 里没有消费者"[P]。**机制做得对，但界面上没有一等流程，就等于没做。** 同一条风险适用于 Service Worker：如果"离线能力"只是后端加了个 SW 文件，而没有对应的界面（快照横幅、不可达态、L0 视图的具名说明），它同样会被当成死代码删掉。

### 8.3 必须修正的两处前序研究结论

| 位置 | 原结论 | 修正 |
| --- | --- | --- |
| `../research/ui-framework-selection.md` §1 评估维度 D1–D8 | 无"离线可缓存性"维度 | **新增 D9：离线可缓存性**。判定方法：该方案能否同时输出"可预缓存的外壳"与"可独立存储的数据快照"。这一项会改变 33/6 的排序逻辑（不会推翻结论，但会要求 SSR 侧增加快照输出） |
| `../research/hypermedia-routes.md` §二 引 htmx 负面清单"需要离线时不适用" | 该文将 Loimi 判为"不属于这类" | **修正为：Loimi 属于这一类，但只有 5 个岛命中，且命中场景是"事故时刻"而非"日常交互"**。这条不构成对 htmx 的否决（因为 Loimi 选了 Leptos islands，同样面临此问题），但它意味着**任何前端路线的离线能力都必须显式设计，不能靠框架自动获得** |

### 8.4 一条不改变选型但改变部署形态的建议

`../runtime-composition.md` 已允许"模块可以同进程，但不能共享 GlobalContext"[P]。本文建议进一步：**管理 HTTP adapter 与数据面之间应存在一个"可独立存活"的边界**，且该边界必须能回答：

1. 数据面进程死了，管理面还能不能回答"它什么时候死的"？
2. 管理面进程死了，数据面还能不能继续转发（这是 T1 的核心：重启管理面不应该中断转发）？
3. 整机重启时，"上次启动是否成功完成"这个标记存在哪里？

第 3 条对应 §5.6 的启动成功标记建议。**这三问构成一个可判定的部署验收项**，建议写入 `../models/management/design.md` 或 `../runtime-composition.md` 的验收段。

---

## 参考文献

（本节只列本文**实际读到内容**的来源。未取到的在正文中标 `[NV]`。）

### 网络设备配置回滚

1. MikroTik RouterOS Manual, *Configuration Management*（Safe Mode、`/system/history`、undo/redo、export/import、reset） — https://manual.mikrotik.com/docs/getting-started/configuration-management/ `[P]`
2. Juniper CLI Reference, *commit*（`commit confirmed` 默认 10 分钟、范围 1–65535、时钟依赖、确认方式） — https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html `[P]`（Juniper 文档 302 到 HPE 域名的镜像：https://networkingdocs.hpe.com/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html —— 该镜像 URL 由检索结果给出，正文经 juniper.net 原始 URL 取得）
3. Juniper CLI Reference, *show system commit*（pending commit 可查询） — https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/show-system-commit.html `[P]`
4. RFC 6241, *NETCONF Configuration Protocol*（`:confirmed-commit` 默认 600 秒、依赖 `:candidate`、candidate 可共享） — https://www.rfc-editor.org/rfc/rfc6241.txt `[P]`
5. `iptables-apply(8)`, iptables 1.8.13, Debian manpages（超时默认 10 秒、`-w` last-good） — https://manpages.debian.org/unstable/iptables/iptables-apply.8.en.html `[P]`
6. netplan, *netplan try*（默认 120 秒、超时自动回滚） — https://netplan.readthedocs.io/en/stable/netplan-try/ `[P]`
7. LuCI JS API, *changes*（checked apply 语义、`ui.changes` 封装） — https://openwrt.github.io/luci/jsapi/luci/ui/changes/ `[P]`
8. rpcd 源码 `include/rpcd/uci.h`（`RPC_APPLY_TIMEOUT 60`、`RPC_SNAPSHOT_FILES`/`RPC_SNAPSHOT_DELTA`） — https://raw.githubusercontent.com/openwrt/rpcd/master/include/rpcd/uci.h `[P]`
9. rpcd 源码 `uci.c`（`apply`/`confirm`/`rollback` ubus 方法、`uloop_timeout`、`confirm` 要求同一会话） — https://raw.githubusercontent.com/openwrt/rpcd/master/uci.c `[P]`
10. LuCI 2018 提交 `8deb9495515b97898514e8ffb8f002c8afe3bfa7`, *treewide: rework uci apply workflow*（设计动机、rpcd 回滚工作流） — https://github.com/openwrt/luci/commit/8deb9495515b97898514e8ffb8f002c8afe3bfa7 `[P]`
11. LuCI 2018 版 `apply_widget.htm`（"device could not be reached … rolled back for safety reasons"、"unchecked apply" 逃生门） — https://raw.githubusercontent.com/openwrt/luci/8deb9495515b97898514e8ffb8f002c8afe3bfa7/modules/luci-base/luasrc/view/cbi/apply_widget.htm `[P]`
12. OPNsense 提交 `17b8461`, *Firewall: Rules: Remove safepoint actions (#10411)*（60 秒 savepoint 回滚的删除、被删的 `rollback_timer.php` 全文） — https://github.com/opnsense/core/commit/17b8461.patch `[P]`
13. OPNsense PR #10411（删除理由："no consumers in GUI are left"） — https://github.com/opnsense/core/pull/10411 `[P]`
14. pfSense 文档, *Configuration Backup*（每次变更自动备份、事后人工回退） — https://docs.netgate.com/pfsense/en/latest/config/index.html `[P]`
15. pfSense 文档, *ZFS Boot Environments*（需重启、仅 Plus） — https://docs.netgate.com/pfsense/en/latest/backup/zfsbe/index.html `[P]`
16. OpenWrt `30_failsafe_wait` / `99_10_failsafe_login`（failsafe 是"绕过配置启动"，不是回滚） — https://raw.githubusercontent.com/openwrt/openwrt/main/package/base-files/files/lib/preinit/30_failsafe_wait `[P]`
17. U-Boot, *Boot Count*（`bootcount`/`bootlimit`/`altbootcmd`、需用户态 mark-good） — https://docs.u-boot.org/en/latest/api/bootcount.html `[P]`

### 云控制台与集群管理面

18. AWS EC2, *Troubleshoot an unreachable Amazon EC2 instance*（console output、screenshot、serial console、reboot） — https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/troubleshoot-unreachable-instance.html `[P]`
19. AWS EC2, *Instance console*（带外重启的价值） — https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/instance-console.html `[P]`
20. AWS EC2, *Status checks for your instances*（每分钟一次、五类检查） — https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/monitoring-system-instance-status-check.html `[P]`
21. AWS Builders' Library, *Static stability using Availability Zones*（control plane / data plane 定义与"分离"原则） — https://aws.amazon.com/builders-library/static-stability-using-availability-zones/ `[P]`
22. AWS Builders' Library, *Ensuring rollback safety during deployments*（回滚最常见的失败原因是协议变更） — https://aws.amazon.com/builders-library/ensuring-rollback-safety-during-deployments/ `[P]`
23. Kubernetes, *Cluster Architecture* — https://kubernetes.io/docs/concepts/architecture/ `[P]`
24. `kubernetes-retired/dashboard`（归档状态、归档日期 2026-01-21） — https://github.com/kubernetes-retired/dashboard `[P]`
25. *Last Week in Kubernetes Development, Week Ending January 4, 2026*（Dashboard 归档、推荐 Headlamp、移入 SIG-UI） — https://lwkd.info/2026/20260108 `[S]`
26. kubernetes/website issue #54042, *Kubernetes Dashboard is Archived and unmaintained* — https://github.com/kubernetes/website/issues/54042 `[S]`
27. Headlamp, *In-cluster* 安装文档（in-cluster 与 desktop 两种形态） — https://headlamp.dev/docs/latest/installation/in-cluster/ `[P]`
27a. AWS, *AWS Systems Manager Session Manager*（"without the need to open inbound ports"、依赖 agent 建立连接） — https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager.html `[P]`
27b. AWS EC2, *EC2 Serial Console*（"does not require your instance to have any networking capabilities"；但"not available by default"，需 IAM） — https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/ec2-serial-console.html `[P]`
27c. Azure, *Serial console overview*（"access independent of the network or operating system state"；前置：boot diagnostics + 密码账户） — https://learn.microsoft.com/en-us/troubleshoot/azure/virtual-machines/serial-console-overview `[P]`
27d. GCP, *Troubleshooting using the serial console*（"By default, interactive serial port access is disabled"；无 IP 限制） — https://cloud.google.com/compute/docs/troubleshooting/troubleshooting-using-serial-console `[P]`

### PWA 离线与 SW 风险

28. web.dev / Jeff Posnick, *Handling navigation requests*（**"do not use long-lived Cache-Control headers to cache the HTML response for a navigation request"**、app shell 必须是 bare-bones） — https://web.dev/articles/handling-navigation-requests `[P]`
29. web.dev / Jake Archibald, *The Offline Cookbook*（缓存时机与响应策略全谱、`waitUntil` 语义） — https://web.dev/articles/offline-cookbook `[P]`
30. Chrome for Developers / Workbox, *Service worker lifecycle*（install/activate/waiting、`skipWaiting`、scope） — https://developer.chrome.com/docs/workbox/service-worker-lifecycle `[P]`
31. Chrome for Developers / Workbox, *Navigation preload*（app shell 场景下 preload 会被浪费） — https://developer.chrome.com/docs/workbox/navigation-preload `[P]`
32. Angular, *Service worker devops*（版本一致性、`ngsw.json` 哈希、安全模式、`UnrecoverableStateEvent`） — https://angular.dev/ecosystem/service-workers/devops `[P]`
33. Angular, *UnrecoverableStateEvent* — https://angular.dev/api/service-worker/UnrecoverableStateEvent `[P]`
34. OmniRoute PR #15017（陈旧 SW 缓存导致 dashboard 空白的事故描述） — https://github.com/diegosouzapw/OmniRoute/pull/15017 `[P]`
35. OmniRoute commit `6e038ef`（根因：`navigationFallback` 重放陈旧外壳 + worker URL 不变） — https://github.com/cheaper-inference/OmniRoute/commit/6e038ef1a65d485d7d855e3a63dead47c1bb9235 `[P]`
36. Home Assistant 前端 `service-worker.ts`（导航 NetworkFirst 3 秒、`/api`+`/auth` NetworkOnly） — https://raw.githubusercontent.com/home-assistant/frontend/dev/src/entrypoints/service-worker.ts `[P]`
37. Home Assistant 前端 `service-worker-navigation.ts`（只允许 200 覆盖缓存、回落正则） — https://raw.githubusercontent.com/home-assistant/frontend/dev/src/util/service-worker-navigation.ts `[P]`

### 配置管理

38. Terraform, *plan*（`-out=FILE`、speculative plan、plan 会过期） — https://developer.hashicorp.com/terraform/cli/commands/plan `[P]`
39. Terraform, *apply*（**"Terraform does not automatically roll back a partially-completed apply."**） — https://developer.hashicorp.com/terraform/cli/commands/apply `[P]`
40. Terraform, *State locking*（锁语义与 `force-unlock` 警告） — https://developer.hashicorp.com/terraform/language/state/locking `[P]`
41. Terraform, *Purpose of Terraform state* — https://developer.hashicorp.com/terraform/language/state/purpose `[P]`
42. Ansible, *Validating tasks: check mode and diff mode*（**"Modules that do not support check mode report nothing and do nothing."**） — https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_checkmode.html `[P]`
43. Ansible, *Blocks*（**"unreachable hosts do not trigger the rescue or always sections"**） — https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_blocks.html `[P]`

### 带外管理与启动回退

44. CISA, *Securing Network Infrastructure Devices*（OoB 管理、"management traffic … only from OoB"） — https://www.cisa.gov/news-events/news/securing-network-infrastructure-devices `[P]`
45. RFC 7426, *Software-Defined Networking (SDN): Layers and Architecture Terminology*（Management Plane 定义、"Persistent state is usually associated with the management plane"） — https://www.rfc-editor.org/rfc/rfc7426.txt `[P]`
46. DMTF, *IPMI*（规范停止演进） — https://www.dmtf.org/standards/ipmi `[P]`
47. DMTF, *Redfish* — https://www.dmtf.org/standards/redfish `[P]`
48. systemd, *systemd-system.conf(5)*（`RuntimeWatchdogSec=` 默认 0 = 关、需硬件看门狗） — https://www.freedesktop.org/software/systemd/man/latest/systemd-system.conf.html `[P]`
49. systemd-boot(7)（boot counting、`+N` 计数、自动回退） — https://www.freedesktop.org/software/systemd/man/latest/systemd-boot.html `[P]`
50. systemd-bless-boot.service(8)（mark good/bad） — https://www.freedesktop.org/software/systemd/man/latest/systemd-bless-boot.service.html `[P]`
51. systemd, *Automatic Boot Assessment*（`boot-complete.target`、`/etc/kernel/tries`、check-no-failures） — https://systemd.io/AUTOMATIC_BOOT_ASSESSMENT/ `[P]`
52. RAUC, *Using RAUC*（`mark-good`/`mark-bad`、"definition and detection of a successful boot is system-dependent"） — https://rauc.readthedocs.io/en/latest/using.html `[P]`

### Web 平台机制

53. MDN, *Service Worker API*（生命周期、`skipWaiting`、`clients.claim`、secure context） — https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API `[P]`
54. MDN, *Using Service Workers*（install/activate、替换、waiting 行为） — https://developer.mozilla.org/en-US/docs/Web/API/Service_Worker_API/Using_Service_Workers `[P]`
55. MDN, *Cache*（**"The caching API doesn't honor HTTP caching headers."**、不自动过期、按名版本化） — https://developer.mozilla.org/en-US/docs/Web/API/Cache `[P]`
56. MDN, *Navigator.onLine*（**"this property is inherently unreliable, and you should not disable features based on the online status, only provide hints"**） — https://developer.mozilla.org/en-US/docs/Web/API/Navigator/onLine `[P]`
57. MDN, *Storage quotas and eviction criteria*（localStorage 5 MiB、persist 的自动批准） — https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria `[P]`
58. MDN, *Clear-Site-Data*（`"cache"`、`"storage"` 含 SW 注册与 IndexedDB） — https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Clear-Site-Data `[P]`
59. MDN, *SyncManager*（Background Sync，**"Limited availability … not Baseline"**） — https://developer.mozilla.org/en-US/docs/Web/API/SyncManager `[P]`
59a. web-platform-dx, *Background sync*（**"negative standards position from at least one browser vendor"**、Firefox negative、Safari 未支持） — https://web-platform-dx.github.io/web-features-explorer/features/background-sync/ `[P]`
59b. WebKit Bug 182565, *Add support for the ServiceWorkerRegistration's SyncManager interface*（状态仍为 `NEW`，最后变更 2026-07-13） — https://bugs.webkit.org/show_bug.cgi?id=182565 `[P]`
59c. MDN, *PeriodicSyncManager*（Firefox/Safari 全 false；MDN 标 "Limited availability" + "Experimental"） — https://developer.mozilla.org/en-US/docs/Web/API/PeriodicSyncManager `[P]`
59d. Chrome for Developers, *Richer offline experiences with the Periodic Background Sync API*（需已安装 + engagement score > 0） — https://developer.chrome.com/docs/capabilities/periodic-background-sync `[P]`
59e. web.dev, *Learn PWA — Serving*（SW 拦截同源与跨源全部请求） — https://web.dev/learn/pwa/serving `[P]`
59f. web.dev, *Speed up Service Worker with Navigation Preloads*（bootup 50/250/500ms、preload 语义） — https://web.dev/blog/navigation-preload `[P]`
59g. Workbox, *workbox-strategies*（Network First / SWR / Cache First 定义、`networkTimeoutSeconds`） — https://developer.chrome.com/docs/workbox/modules/workbox-strategies `[P]`
59h. web.dev, *Service worker caching and HTTP caching*（策略 ↔ 适用场景表） — https://web.dev/articles/service-worker-caching-and-http-caching `[P]`
59i. Workbox, *Service worker deployment*（未版本化资源用 cache-first 的反模式） — https://developer.chrome.com/docs/workbox/service-worker-deployment `[P]`
59j. Workbox, *workbox-precaching*（revision 缓存键、"Never hardcode revision info"） — https://developer.chrome.com/docs/workbox/modules/workbox-precaching `[P]`
59k. Workbox, *workbox-routing*（`NavigationRoute` 按 `mode === 'navigate'` 匹配） — https://developer.chrome.com/docs/workbox/modules/workbox-routing `[P]`
59l. WebKit, *Tracking Prevention*（**"7-Day Cap on All Script-Writeable Storage"**，含 SW registrations and cache） — https://webkit.org/tracking-prevention/ `[P]`
59m. WebKit, *Full Third-Party Cookie Blocking and More*（7 天规则的原始公告、Home Screen Web App 例外） — https://webkit.org/blog/10218/full-third-party-cookie-blocking-and-more/ `[P]`
59n. MDN, *StorageManager.estimate()*（`quota` 是保守近似、数值不精确） — https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/estimate `[P]`
59o. MDN, *StorageManager.persist()*（"The browser may or may not honor the request"） — https://developer.mozilla.org/en-US/docs/Web/API/StorageManager/persist `[P]`
59p. MDN, *Web Storage API*（**同步阻塞主线程**、IndexedDB 是异步替代） — https://developer.mozilla.org/en-US/docs/Web/API/Web_Storage_API `[P]`
59q. W3C, *Clear Site Data*（`"storage"` 注销 SW + 删 IndexedDB；**"Installing a Service Worker guarantees that a request will go out to a server every ~24 hours."**） — https://w3c.github.io/webappsec-clear-site-data/ `[P]`
59r. Service Workers 规范（`Cache.put` 只接受 GET；`innerRequest`'s method 非 GET → `TypeError`） — https://w3c.github.io/ServiceWorker/ `[P]`
59s. Fetch Standard（**网络错误 → `TypeError`**；`mode: navigate` 不可由 `new Request()` 构造） — https://fetch.spec.whatwg.org/ `[P]`
59t. HTML Standard, *system-state*（**"This attribute is inherently unreliable"**） — https://html.spec.whatwg.org/multipage/system-state.html `[P]`
59u. MDN, *Window.fetch* — https://developer.mozilla.org/en-US/docs/Web/API/Window/fetch `[P]`
59v. MDN, *Request.mode*（`navigate` 只由 HTML 导航创建） — https://developer.mozilla.org/en-US/docs/Web/API/Request/mode `[P]`
59w. Chrome for Developers, *Application shell architecture*（SW "wakes up when it gets an event and runs only as long as it needs to process it"） — https://developer.chrome.com/blog/app-shell `[P]`
59x. web.dev, *Service worker lifecycle*（`skipWaiting()` 会让新 SW 接管用旧版本加载的页面） — https://web.dev/articles/service-worker-lifecycle `[P]`
60. WebKit, *Updates to Storage Policy*（Safari 17 origin quota 60%/15%、overall 80%/20%、eviction） — https://webkit.org/blog/14403/updates-to-storage-policy/ `[P]`
61. RFC 9110, *HTTP Semantics*（503 Service Unavailable §15.6.4、`Retry-After` §10.2.3；**小节标题与结构已取到，正文因抓取截断未逐字取到**） — https://www.rfc-editor.org/rfc/rfc9110.txt `[P：仅结构与节号]`
62. RFC 9111, *HTTP Caching*（§3.5 认证响应存储、`private`/`no-store`） — https://www.rfc-editor.org/rfc/rfc9111.html `[P]`

### Leptos

63. Leptos Book, *Guide: Islands*（`#[island]`、`<leptos-island data-component data-props>`、24/166/355 KB、失去客户端路由、`islands_router`、Present Limitations） — https://book.leptos.dev/islands.html `[P]`
63a. Leptos Book, *Server Functions*（默认 POST、`ServerFnError` 变体覆盖网络问题、endpoint 挂在带哈希的 URL） — https://book.leptos.dev/server/25_server_functions.html `[P]`
63b. Leptos Book, *`<ActionForm/>`*（无 JS/WASM 也能提交；**仅默认 URL-encoded POST 编码**） — https://book.leptos.dev/progressive_enhancement/action_form.html `[P]`
63c. Leptos Book, *The Life of a Page Load*（"the page will appear interactive but won't actually respond to interactions"） — https://book.leptos.dev/ssr/22_life_cycle.html `[P]`
63d. `cargo-leptos` README（`hash-files`，**默认 false**） — https://raw.githubusercontent.com/leptos-rs/cargo-leptos/main/README.md `[P]`

### Loimi 内部文档

64. `docs/ui/design-framework.md`（P-1、P-4、P-5、P-6、S-1.1、S-1.3、S-1.10、S-1.17、S-2.1、S-2.3、S-2.6、S-3.2–S-3.9、S-4.1、S-9.2、S-9.3、S-14.6、§6 边界与三条纪律、§7 冲突）
65. `docs/ui/view-inventory.md`（V-01–V-39 的 13 项特质、§三 视图数量论证、§六 被否决候选）
66. `docs/ui/data-contract.md`（§R1 前缀、§R2 最小字段集、§R3 状态词表）
67. `docs/models/management/design.md`（plan/apply/inspect、operation 账本、控制面自恢复、重启对账）
68. `docs/runtime-composition.md`（四个入口、热切换合同、多可写入口的拒绝规则）
69. `docs/research/ui-framework-selection.md`（Leptos SSR + islands、33/6 分布、运维台长期打开、D1–D8 维度）
70. `docs/research/hypermedia-routes.md`（htmx 负面清单"需要离线不适用"、Leptos islands 限制、§6.6 ADR 裁定选项）
71. `docs/ui/integrate-round3.md`（整合记录格式与统计口径）

---

## 附：本文提出的设计抽象

按 `README.md` 的贡献约定，以下概念文档中没有对应术语，是实现时的设计抽象，不得反向写成产品术语：

1. **「离线等级 L0–L4」**——本文把"离线时能做什么"操作化为五个可判定等级，并明确 L4 是架构等级而非缓存等级。文档中不存在此分级。
2. **「证据通道」**——把"面板获得事实的路径"作为一个整体对象（含网络路径、认证、被依赖的进程）。文档只有"可写入口"的概念，没有把"只读证据通道"也当作一条需要单独存活的东西。
3. **「快照（Snapshot）」作为一等产物**——文档有"时点快照"的说法（R-118）与"备份"的概念，但没有"每个视图必须输出一份自描述、可离线重建的结构化快照"这一要求。
4. **「通用离线只读渲染器」**——本文的建议：一个 island 承载全部 33 个 SSR 视图的降级呈现。文档无此概念。
5. **「倒计时回滚」及其持有者判据**——文档的 plan 有"补偿"字段（`S-3.2`），但没有"自动回滚由谁持有、失败怎么办"的要求。
6. **「逃生路径清单」**——`P-5` 要求代价与不可逆点前置可见，但没有要求"切断后怎么回来"的清单必须前置可见。
7. **「启动成功标记」**——`../models/management/design.md` 有"重启后对账"，但缺一个"上次启动是否完成"的持久标记（`systemd-boot` boot counting 与 RAUC `mark-good` 的对应物）。
8. **「取数五态」**——把 `S-9.3` 的四分扩展为五分，新增 `不可达`。文档无此第五态。
9. **「unchecked apply 逃生门」**——回滚保护的对偶：一个显式的"我知道会失去自动保护，仍然提交"通路。文档无此概念；先例见 LuCI[P]。
10. **「回滚可见性」**——"有个回滚在倒计时"作为全局状态，而不是某条 operation 的字段。文档的 operation 状态机里没有这个位置。
