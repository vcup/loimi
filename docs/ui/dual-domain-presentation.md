# 双域呈现差异研究

状态：**设计研究，未实现**。本文回答一个被前序文档混在一起的问题：**同一个应用部分，在运维域（A）与模型域（B）下的呈现方式可以且应该不同**——哪些部分必须一致，哪些部分必须不同，边界在哪，怎么判定。

上游依据：

- 用户原话（本次任务的根据）：「运维域和功能域上看，它们对同一个应用部分的呈现方式，包括布局、样式、呈现哪些元素显示哪些指标等不一定相同，因为围绕同一个东西，从不同视角出发的设计得到完全不同的外观是非常合理的。」——其中「功能域」按项目一贯说法读作**模型域（B 视图）**。
- [`design-framework.md`](./design-framework.md) — 原则 P-7、§4 跨视图一致性要求、120 条标准
- [`view-inventory.md`](./view-inventory.md) — 39 个视图、A/B 重叠分析（§五）、共享数据四组（§四.4）
- [`requirements-mined.md`](./requirements-mined.md) — 212 条需求，本文引用 R-110 – R-125、R-157 – R-163
- [`information-architecture.md`](./information-architecture.md) — 两套导航树、路由约定、切换约定
- [`visual-spec.md`](./visual-spec.md) — 两域强调色、状态色纪律
- [`design-gaps.md`](./design-gaps.md) — D5（两域未区分）的原始教训
- [`declarative-model.md`](./declarative-model.md) — 五视图与 k8s 类比的断裂点
- [`webui-design-standards.md`](../research/webui-design-standards.md) — 业界先例与「业界无先例」清单


> **整合状态（2026-12-06）**：本文 §5.1 的 P-7 修正、§5.2 的 §4 四项修正、§4 的 DD-1 – DD-15 已整合进 [`design-framework.md`](./design-framework.md)（P-7 整节改写；§4.1/4.2/4.4/4.7 加边界与形状；S-7.5 改写；新增维度 3.14 与 S-14.1 – S-14.7；新增 §7.1 F-12 与 §7.4 R-6）。逐条落点见 [`integrate-round3.md`](./integrate-round3.md)。
> 本文未改动，保留为研究原文；§3 的逐视图推演与 §2 的业界先例仍为引用源。**本文的编号体系（DD-/SW-）不进框架**——框架只用 S-14.x 与 F-12 承接。

---

## 0. 问题与前提

### 0.1 冲突的形状

P-7 原文（[`design-framework.md:134`](./design-framework.md#L134)）：

> 同一对象在任意两个位置的主键、状态词、状态值、时间戳必须逐字相同；同一对象只能有一个稳定地址；任何修改只能进入同一条校验与账本路径。

这条原则的**初衷**是对的，且必须保留：上一轮 40 页里出现 18 种状态写法、同一标识符在 5 页有 4 种含义（[`design-framework.md:135`](./design-framework.md#L135)、[`requirements-mined.md:854`](./requirements-mined.md#L854)）。这不是措辞失误，是"前端无法从设计稿推导数据结构"的根因。

但它把两件事写在了一条里：

1. **取值必须一致**（`applied = r42` 在哪都是 r42）——不可让；
2. **外观必须一致**（布局、样式、显示哪些元素/指标）——用户明确说可以不同。

用户这句话不是对第 1 条的松绑，是对第 2 条的松绑。两者**不矛盾**，因为它们是同一个对象的两组正交属性：取值是对象的属性，外观是**某次呈现**的属性。

### 0.2 本文的三个前提

| 前提 | 依据 | 若前提不成立会怎样 |
| --- | --- | --- |
| **A 与 B 是同一个系统的两种组织，不是两个产品**。同一批视图、同一数据 seam、同一写路径 | R-111、R-112（[`requirements-mined.md:838`](./requirements-mined.md#L838)、[:845](./requirements-mined.md#L845)）；[`view-inventory.md:2037`](./view-inventory.md#L2037) 的"B ⊇ A"是**能力**超集，不是视图超集 | 若变成两个产品，本文全部规则失效——那时需要的是两个系统的边界契约，不是呈现规则 |
| **呈现差异的收益来自视角差异，不是来自审美偏好** | 用户原话；[`view-inventory.md:2056`](./view-inventory.md#L2056) 的"默认深度/默认时间观" | 若差异只为好看，则任何差异都是维护成本，应一律统一 |
| **差异必须有下界**：两域必须能被一眼分辨 | R-162（[`requirements-mined.md:1207`](./requirements-mined.md#L1207)）、[`design-gaps.md:138`](./design-gaps.md#L138) 的实测（A 侧 0 页有模式标识、B 侧 10 页有） | 若差异无下界，B 只是"A 的骨架加个标签"——这正是上一轮的缺陷 |

### 0.3 本文不做什么

- 不裁定任何**领域语义**（某个状态的确切定义归 `docs/models/*/design.md`）。
- 不给出具体色值、字阶、行高（归 `visual-spec.md`），也不给出组件（归 `information-architecture.md` §5）。
- 不消解 §7 的既有冲突，但**为其中一条（F-10 / U-16）提供可裁定的方向**——见 §5.3，并标明这仍需人裁定。
- 不新增能力、不新增视图、不改 62 这个分母。

### 0.4 本文的立场一句话

> **同一个对象，只有一套取值、一套词、一个身份；可以有两套呈现。**
> 一致性管的是「它是什么」，分域管的是「从哪个角度看它」。把前者放松是事故，把后者锁死是浪费。

---

## 1. 分层模型（什么必须一致、什么可以不同）

### 1.1 先把"呈现"拆成五个可分别裁定的槽位

"呈现方式"是一个笼统词。任何一次呈现都可以分解为五个槽位，每个槽位独立裁定：

| 槽位 | 回答的问题 | 例 |
| --- | --- | --- |
| **取值槽** | 这里写的是哪个值？ | `applied = r42` |
| **词槽** | 用词表里的哪个词？ | `运行中` |
| **身份槽** | 这是哪个对象、怎么寻址？ | `L-LAN-02`、`/operations/op-4c19` |
| **集合槽** | 出现了哪些字段、哪些分面、哪些指标？ | A 显示"影响谁"，B 显示"owner" |
| **形式槽** | 这些单元怎么排、怎么编码、主行动是什么？ | 布局、顺序、密度、颜色、主行动 |

**核心命题**：前三槽属**数据层**，跨域必须一致；后两槽属**呈现层**，跨域可以且应该不同。

这个切分不是任意的：前三槽的违反后果是"同一事实两个结论"（错误决策），后两槽的违反后果是"看不到想看的"（效率损失）。两者的代价量级不同，因此约束强度必须不同。

### 1.2 逐层裁定

| # | 层次 | 必须一致？ | 强度 | 判据（怎么判负） | 理由 |
| ---: | --- | --- | --- | --- | --- |
| 1 | **数据值**（`applied = r42`） | **必须，逐字** | 硬 | 跨域抽取同一实体同一字段，比对字符串；不等即违规 | 同一 revision 是同一个事实。两侧不同值 = 事实分叉，用户会按错的那一侧处置 |
| 2 | **状态词**（`运行中` vs `running`） | **必须，词表唯一** | 硬 | 抽取两域全部状态词，与 `data-contract.md` §R3 的 12 词比对；出现同义词即违规 | 词是**取值域的成员**，不是外观。18 种写法的教训直接落在这里（R-115，[`requirements-mined.md:866`](./requirements-mined.md#L866)） |
| 3 | **主键 / 身份**（`L-LAN-02`、`op-4c19`） | **必须** | 硬 | 同一对象在两域的 key 必须字面相同；前缀必须符合 R1 表 | 身份是**寻址**，不是命名。改了 key 就无法证明"这是同一个东西"（P-8） |
| 4 | **对象的稳定地址** | **必须唯一，但"唯一"指身份地址，不是入口地址** | 硬（修正后） | 每个对象必须有一个 canonical 地址；**可以有多个域内入口地址，但必须解析到同一对象、携带同一状态** | 见 §5.1 的修正：原文"只能有一个稳定地址"与 [`information-architecture.md:155`](./information-architecture.md#L155) 的"两侧各有稳定地址"直接矛盾 |
| 5 | **时间戳的值与语义** | **必须同源、必须标注观察时刻**（框架 §4.2） | 硬 | 比对时间戳值；检查每处是否标注观察时刻 | 两侧观察时刻不同是合法的，但**不得共用一个时间戳**（`design-framework.md:1079`） |
| 6 | **语义分面**（五视图、六健康域、三组扩展状态） | **必须同构：一域可收敛，不可拆分重组** | 硬 | 检查两域的"面"是否为同一集合的同一划分；若 A 把六域并成三域即违规 | 分面是数据契约。A 可以只显示一列"生效链"，但不能把 `desired/effective/applied/actual` 重新切成"配置/运行"两组（P-2、S-4.8） |
| 7 | **顺序**（字段顺序 / 行顺序） | **看情况：语义顺序必须一致，阅读顺序可以不同** | 分情况 | 问"这个顺序是不是数据？"——规则优先级、计划步骤、层栈、依赖 DAG 是数据；列顺序、卡片块顺序不是 | 见 §1.3 陷阱 ① |
| 8 | **显示哪些字段 / 哪些指标** | **可以不同**（受最小字段集下界约束） | 软（有下界） | 每个出现位置必须至少显示主键 + 状态（R-114、S-5.3，[`requirements-mined.md:859`](./requirements-mined.md#L859)）；同一字段若两域都出现，值必须相同 | 字段子集是**选择**。A 显示"影响谁"、B 显示"owner"完全合法，因为两者都在全集内 |
| 9 | **布局**（卡片 vs 密集表格） | **可以不同，且应该不同** | 软 | 无判负条件；但受 P-10/S-9.1 单屏上限约束 | 布局服务于任务结构。A 按流程排、B 按结构排，同一数据两种骨架 |
| 10 | **视觉编码**（颜色、图标、形状） | **语义编码必须一致；语境编码可以不同** | 分情况 | 状态色、危险色、四类信任徽标跨域必须同值；强调色、模式指示器按域分裂且必须分裂 | 见 §1.3 陷阱 ②。这条已在 `visual-spec.md` §3.1 定了方向，本文只是把它升为通则 |
| 11 | **密度**（宽松 vs 紧凑） | **可以在已声明档位内不同，不得逐页自定** | 软（有档位） | 行高只能取 `visual-spec.md:128` 声明的 44/36/52；出现第四档即违规 | 密度差异是合法的视角差异，但"逐页自定"是 P-10 明令禁止的（`design-framework.md:160`） |
| 12 | **主行动** | **可以不同，且应该不同；各自必须唯一** | 软（各自硬约束） | 每域每状态检查主行动唯一（P-6/S-4.4）；再检查 A 的每个动作在 B 有等价入口（框架 §4.8） | A "修复"、B "查证据"是两个视角的自然结果。唯一性约束作用于**每一域内部**，不作用于跨域 |
| 13 | **标签措辞**（对象的人类可读名） | **可以不同；标识符不得被措辞替代** | 软（有禁令） | 抽取两域标签，检查能力 ID 与 scope 是否原样可见（S-10.2，`design-framework.md:881`） | A 可以叫"启动交付"，B 必须仍写着 `L-LAN-02`；这正是 R-157/R-158 的双向禁止 |

**与任务书 9 行表的对照**（便于逐行核对，不遗漏任何一行）：

| 任务书的层次 | 本文表里的行 | 结论 |
| --- | --- | --- |
| 数据值 `applied = r42` | 1 | 必须一致 |
| 状态词 `运行中` vs `running` | 2 | 必须一致 |
| 主键/地址 `/capability/L-LAN-02` | 3、4 | 必须一致（地址按 §5.1 拆成身份地址与入口地址） |
| 显示哪些字段 | 8 | 可以不同，受最小字段集下界约束 |
| 字段顺序 | 7 | **分情况**：语义顺序必须一致，阅读顺序可以不同 |
| 布局 | 9 | 可以不同，且应该不同 |
| 视觉编码 | 10 | **分情况**：语义编码锁定，语境编码分裂 |
| 密度 | 11 | 可以在已声明档位内不同，不得逐页自定 |
| 主行动 | 12 | 可以不同，各域内必须唯一 |

任务书未列、但本文补充的三行：**5 时间戳**（必须同源、必须标注观察时刻）、**6 语义分面**（必须同构，可收敛不可重组）、**13 标签措辞**（可以不同，标识符不得被替代）。这三行不是凑数——每一行都对应 §3 的一处真实分歧。

### 1.3 三类"看起来是呈现、实际是数据"的陷阱

分歧最容易出错的地方不是"哪些层不同"，而是**把数据误分类成呈现**。三条判据：

**① 顺序陷阱：顺序是数据还是阅读顺序？**

同一张表在 A 按"最近变化"排、在 B 按"能力 ID"排——合法。但：

- 分流规则的**匹配顺序**、计划的**步骤序**、配置层的**栈序**、依赖的**拓扑序**，都是领域语义。若 A 用另一种顺序呈现，用户会按错误的顺序理解因果（`design-framework.md:589` 已把"把配置书写顺序渲染成依赖顺序"列为违反）。
- 判据：问"交换这两项的顺序，会不会改变领域结论？"会 → 是数据。

**② 编码陷阱：这个颜色在说"什么状态"还是"哪个域"？**

- 状态色（success/warn/danger/handoff/info）承载**语义**，跨域必须同值。`visual-spec.md:98` 的禁令"禁止按域更换状态色"必须保留，且应升为通则。
- 强调色承载**语境**（我在哪个域），跨域必须不同。`visual-spec.md:88-95` 已定 A `#7FA8F0` / B `#4FD1C5`。
- 判据：问"遮住域标识后，用户还能不能凭这个颜色判断状态？"能 → 它是状态编码，不能变；不能 → 它可以是语境编码。

目前唯一被明确裁定的**语境编码**是强调色。这意味着：**"视觉编码可以不同"的实际空间比想象的小**——只开放了强调色与模式指示这一类，状态语义仍全锁定。

**③ 措辞陷阱：这是"叫法"还是"标签"？**

- "同一个状态换个说法"是**叫法**，属数据层，禁止（`交接中` 不能写成 `handing off`，R-115/R-116）。
- "同一个对象的人类可读名"是**标签**，属呈现层，允许不同，但标识符必须在场。

判据：问"这个词是词表成员吗？"是 → 叫法，必须一致；不是 → 标签，可以不同。

### 1.4 正交性：四个象限，只有两个合法

把"取值是否一致"与"外观是否一致"交叉，得到四个象限。这是本文全部规则的来源：

| | 外观一致 | 外观不同 |
| --- | --- | --- |
| **取值一致** | 合法，但浪费（B 失去存在理由；`view-inventory.md:2020` 的"只做一套，用一个开关换措辞"就是这个象限） | **合法且目标**（用户要的就是这个象限） |
| **取值不同** | 不合法（无论外观是否一致，事实已分叉） | 最坏：既分叉又难比对，用户无法判断哪个是真的 |

结论：**外观差异不能成为取值分叉的借口，取值一致也不能成为外观雷同的借口。** 上一轮落在左上和右下，这一次要落在右上。

### 1.5 一条派生不变量：差异预算只能花在组合层

这是全文最可操作的一条结论：

> **两域共用取值层、词表层、格式化层、状态单元组件；差异只允许出现在"选哪些单元、怎么排"这一层。**

理由：一旦差异下沉到取值层或格式化层，就有了两份渲染逻辑，回归成本翻倍，且分叉无法被自动检测。而差异停在组合层时，分叉**结构上不可能发生**——因为两侧读的是同一个单元。

由此得到三条工程约束（编号见 §4）：

- 状态单元（`visual-spec.md:147` 的 `StatusCell`：点 + 词 + 4 点生效链）两域共用，不得一域另造一个；
- 格式化必须走单一层（S-11.1，`design-framework.md:915`），不得一域自拼；
- 同一实体在同一域内的两个位置也必须同值（S-5.1 管的是"任意两个位置"，不分同域跨域）。

### 1.6 两张表：跨域必须同值 / 可以不同

| 必须同值（数据层） | 可以不同（呈现层） |
| --- | --- |
| 主键与类型前缀 | 布局骨架（卡片 / 密集表 / 矩阵 / 时间线） |
| 状态词（12 词表内） | 字段子集（受主键+状态下界） |
| 每个状态面的 revision 与来源 | 呈现哪些分面、哪些指标 |
| 时间戳数值与语义 | 显示哪个时间点（生效时刻 / 观察时刻 / 截止时刻） |
| 语义顺序（规则序、步骤序、层序） | 阅读顺序（列序、块序、卡片序） |
| 状态色 / 危险色 / 信任类别徽标 | 强调色 / 模式指示 / 侧栏结构 |
| 计数范围（谁的、覆盖谁） | 是否显示某个计数 |
| 最小字段集（下界） | 字段集在上界内的取舍 |
| 身份的 canonical 地址 | 域内入口地址、面包屑路径 |
| 写路径（plan → apply → 账本） | 主行动及其措辞 |

---

## 2. 业界先例

每个先例回答三问：**它们区分了什么？保留了什么一致？有没有失败案例？** 结论先行：

> 业界**普遍存在**"同一对象、不同呈现"，且形态高度一致——**差异全部落在呈现层，取值、身份、词表恒定**。没有反例，只有失败案例；失败案例的成因绝大多数是**同一取值被两处各自计算**（其余是有损表示转换，如 Visual/JSON 丢失注释），**没有一个是"外观不同"**。

### 2.1 Kubernetes

**区分了什么。** 同一个 API 对象至少有四套呈现：

| 呈现 | 形态 | 面向 |
| --- | --- | --- |
| `kubectl get` | 一行、固定列、可 `-o wide` 加列 | 扫读 |
| `kubectl describe` | 分段散文 + 事件 | 排障 |
| `kubectl get -o json/yaml` | 完整原始对象 | 机器/审计 |
| k9s / Lens / Dashboard | 图形与表格 | 图形化操作 |

`kubectl get` 的官方定义本身就把它当"摘要呈现"：「Prints a table of the most important information about the specified resources」（[kubectl get](https://kubernetes.io/docs/reference/kubectl/generated/kubectl_get/)）；`describe` 则是同一对象的散文式详述（[kubectl describe](https://kubernetes.io/docs/reference/kubectl/generated/kubectl_describe/)）。同一命令可通过 `-o wide` 增加列、`-o custom-columns` 自定义列——**列的选择是呈现决定，数据仍是同一个对象**。

**最有力的证据：Kubernetes 把"同一实体多种呈现"写进了 API 约定本身。**

> An API may represent a single entity in different ways for different clients

（[Kubernetes API Conventions](https://raw.githubusercontent.com/kubernetes/community/master/contributors/devel/sig-architecture/api-conventions.md)）

而且约定进一步明确了**呈现权的归属**——列可以由服务端声明一次、客户端只渲染：

> When you run `kubectl get`, the default output format is a simple tabular representation … clients may request the Table representation of objects, delegating specific details of printing to the server.

（[Kubernetes API concepts](https://kubernetes.io/docs/reference/using-api/api-concepts/)）

这个折中值得抄：**"显示哪些字段"不是数据，但应当集中声明一次**，而不是两套前端各写一份。对 Loimi 的直接含义：A/B 两域的字段集必须来自同一处声明（DD-4）。

**保留了什么一致。** API 约定把"摘要呈现"与"详述呈现"写进**同一字段对的分工**：

> `Reason` is intended to be used in concise output, such as one-line `kubectl get` output … whereas `Message` is intended to be presented to users in detailed status explanations, such as `kubectl describe` output.

（同上 API Conventions，condition 的 Reason/Message 一节）

这条约定做了两件事，正好对应本文的核心命题：

1. **承认两种呈现必须共存**（一个给 `get`，一个给 `describe`），不是"二选一"；
2. **把一致性锚在数据层**：两个呈现共享同一 condition 类型、同一 `status` 三值枚举（`True/False/Unknown`）、同一 `Reason` 取值。差异只在**用哪个字段、给谁看**。

同一份约定还给出一个**否定性结论**：

> Without further knowledge of the conditions, it is not possible to compute a generic summary of the conditions on a resource.

——"不能算全局摘要"是**数据层**的结论，与呈现无关。它说明"汇总"被禁止的原因是**没有指称对象**，而不是"两侧不一致"。这与 Loimi P-3（不虚构所有者）完全同构。

**同一客户端内的多视图样本：k9s。** 它用 `y` 看 YAML、`d` 看 describe，列表本身是表格；自定义列语法官方明说「Similar to `kubectl -o custom-columns` command」（[k9s](https://github.com/derailed/k9s)）。**锚点始终是当前资源，切换只换渲染**——这是本文 DD-10/SW-1 想要的形态。

**失败案例一：条件词表本身不一致。** Gateway API 的 GEP-1364 自述：

> status is inconsistent (#1111), that names are hard to understand (#1110), and that Reasons aren't explained properly (#1362).

并给出极性混乱的原例：`Accepted` 与 `Scheduled` 是"true 为好"，而 `Detached` 是"false 为好"，`Ready` 在 Gateway 有、在 Route 没有（[GEP-1364](https://gateway-api.sigs.k8s.io/geps/gep-1364/)）。**这是词表层的失败（P-7 的领域），不是呈现层的失败**——同一状态词在不同资源上含义相反，用户无法跨资源比较。修法是规范化**词**，不是统一**外观**。

**失败案例二：多维护一个客户端不是免费的。** Kubernetes Dashboard 已被官方标注「Kubernetes Dashboard is deprecated and unmaintained.」（[Web UI Dashboard](https://kubernetes.io/docs/tasks/access-application-cluster/web-ui-dashboard/)）。Loimi 的 A/B 是**同一客户端内的两种组织**，比"再维护一个客户端"便宜，但仍要按 DD-5 证明差异值得。

**切换机制。** CLI 内靠 flag（`-o`）；客户端之间靠换工具（k9s / Lens 是**独立客户端**）。**这一点很关键**：K8s 生态的"多呈现"是"多客户端"，不是"一个客户端里两套导航树"。

**对 Loimi 的直接含义**：`kubectl get`/`describe` 的关系，与 [`declarative-model.md:97-98`](./declarative-model.md#L97) 已建立的"列表态 / 详情态"映射完全一致。但 Loimi 的 A/B 比它多一层——不是同一页面的两种深度，而是**两种组织原则**。这层是 K8s 没有的，见 §2.8 与 [`webui-design-standards.md:456`](../research/webui-design-standards.md) 的"明确没有先例的部分"。

### 2.2 数据库工具

**区分了什么。** 同一张表至少有五种呈现：

| 呈现 | 例 | 面向 |
| --- | --- | --- |
| 表结构 / DDL | pgAdmin 属性页；DataGrip 的 `Go to DDL` | 定义 |
| 数据网格 | pgAdmin 数据页；DataGrip data editor | 阅读/编辑行 |
| ER 图 | pgAdmin ERD tool | 关系 |
| 查询结果 | DataGrip 结果集 | 单次查询 |
| 树/依赖（Database Explorer） | DataGrip | 定位 |

DataGrip 的 data editor 文档明确，同一个网格支持 **Table / Tree / Text / Transpose 四种视图模式**（[DataGrip data editor](https://www.jetbrains.com/help/datagrip/table-editor.html)），并且提供 `Go to DDL`（「Open DDL of the object in the editor」）与 `Record View`（侧栏看单记录）。**同一批行，四种布局**；同一对象，网格与 DDL 两个面。

**保留了什么一致。** 库名、schema、表名、列名与类型——即**对象身份与它的结构**。四种视图模式共享同一份结果集；`Go to DDL` 打开的是**同一个对象的定义**，不是另一个对象。

**切换机制。** 页签/侧栏/工具窗口切换，对象身份恒定（Database Explorer 里的选中项不因切视图而改变）。

**一个干净的"能力分歧"样本（不是数据分歧）。** pgAdmin 的 Edit Data 网格有一条硬规则：

> To modify the content of a table, each row in the table must be uniquely identifiable. If the table definition does not include an OID or a primary key, the displayed data is read only.

（[pgAdmin Edit grid](https://www.pgadmin.org/docs/pgadmin4/latest/editgrid.html)）

**结构视图对"无主键"毫无异样，数据视图却只读**。这是"同一对象在两个呈现里能力不同"的合法案例，且它不违反一致性——因为**被限制的能力写在受限的那个视图里**。对应 Loimi：A 可以只读、B 可写，但"A 为什么不能写"必须在 A 里说清（DD-10 ③）。

**失败案例（重要，且是"共享 vs 派生"的经典分歧）。** pgAdmin 的 ERD 工具支持两种来源：**从现有数据库生成图**，以及**保存/重开一份 .pgerd 图文件**：

> Save the diagram and open it later to continue working on it. … Generate the database diagram for an existing database.

（[pgAdmin ERD Tool](https://www.pgadmin.org/docs/pgadmin4/latest/erd_tool.html)）

于是存在两种"图"：**从 catalog 现算的图**（反映数据库此刻的真实结构）与**保存的图文件**（反映上次编辑的设计）。二者可以合法地不同——这正是"同一对象、两个呈现、两个真相"的教科书案例。工具没有靠"统一外观"解决它，而是靠**让两种来源各自可辨**（打开的是文件还是生成的图）。这对 Loimi 的直接启示：`V-31`（配置层）与 `V-06`（desired）之间也是"文件 vs catalog"的关系，**必须让用户看得出自己在看哪一种**，见 DD-14。

**术语补充：pgAdmin 自己在源里把这份保存稿叫 `.pgerd` 项目文件**（开发版偏好项原文 "the `.pgerd` project file of the ERD tool"），与 catalog 是两回事。

**更彻底的解法：用"类型"区分权威性，而不是用外观。** DataGrip 把"由 SQL 文件定义的结构"做成一个**独立数据源类型**，与真实连接并列在同一棵树里：

> DDL data source is a virtual view of a database structure based on SQL files that contain DDL statements.

（[DataGrip DDL data sources](https://www.jetbrains.com/help/idea/ddl-data-sources.html)）

注意用词：**virtual view**。它不假装自己是活库，而是**声明自己是一种呈现**。这是本文 DD-14 想要的性质：**同一对象的不同来源，必须在类型层可辨，而不是靠用户记住路径。**

### 2.3 网络设备

**区分了什么。** 同一份配置至少有四个"面"：

| 面 | 例 | 面向 |
| --- | --- | --- |
| 运行配置 `running-config` | 设备内存里的当前配置 | 排障 |
| 启动配置 `startup-config` | 重启后会加载的配置 | 变更 |
| 命令行 / Web UI / 图形客户端 | RouterOS 的 terminal / WebFig / WinBox | 操作 |
| 结构化数据模型 | SNMP MIB / NETCONF-YANG | 集成 |

**保留了什么一致。** 配置树的路径与取值（`/ip/firewall/filter` 与对应 Web 面板是同一棵树的两种渲染）、接口名、配置项的语义。

**RouterOS 是最干净的"多客户端、同配置树"先例。** 其配置管理文档写明：

> Every configuration change, made from the CLI, WinBox, WebFig or the API, is recorded in `/system/history`.

（[RouterOS Configuration Management](https://manual.mikrotik.com/docs/getting-started/configuration-management)）

官方还明确三个客户端是**同一套功能的镜像**，而不是三套实现：WinBox「All WinBox interface functions mirror the console functions as closely as possible」，WebFig「an alternative to WinBox, offering a similar layout」（[WinBox](https://manual.mikrotik.com/docs/management-tools/winbox/)、[WebFig](https://manual.mikrotik.com/docs/management-tools/webfig/)）。

一句话同时证明两件事：**四个客户端操作的是同一份配置与同一本历史账**（所以能统一 undo/redo），而它们的**外观完全不同**（终端 / 嵌入 Web / 桌面 GUI）。这正是 Loimi 想要的形态：**写路径与账本唯一，呈现自由**。

**失败案例：`running-config` 与 `startup-config` 分叉。** Cisco 文档直白承认：

> Startup configuration files (startup-config) are used during system startup … Running configuration files (running-config) contain the current configuration of the software. **The two configuration files can be different.**

（[Cisco managing configuration files](https://www.cisco.com/c/en/us/td/docs/IIOT/switches/ie35xx/sw-config-guide/26-1-1/ie3500-262x-cg/managing_configuration_files.html)）

这是运维域最经典的事故源：设备**看起来**配置好了（running），重启后**回到**旧世界（startup）。业界的缓解不是把两者显示成一样，而是**始终并列显示两者、并要求显式保存**。对应到 Loimi 就是 `applied` 与 `actual` 必须并列（S-1.11），以及 §3 例 1 里"计划已发布 ≠ 已生效"的呈现纪律。

**Cisco 还给了"同一配置文件、两个视图内容确实不同"的第二例**——注释被投影规则剥掉了：

> Because comments are not stored in NVRAM or in the active copy of the configuration file, comments do not appear when you list the active configuration with the `show running-config` … EXEC command.

（同上 Cisco 文档。该页对自动抓取返回 403，引文来自官方文档的可检索正文；引用前请人工复核。）

这是最干净的证据：差异不是缓存、不是延迟，而是**视图的定义决定了投影**。文件里有注释，运行配置里没有。对应 Loimi：`desired`（配置里写了什么）与 `effective`（生效的是什么）之间的差异，同样是**投影规则**，必须在界面上可解释（S-4.10 的"这个值来自哪一层"）。

**模型层给了"意图 / 生效 / 运行观测"三分。** NETCONF 的 NMDA 架构（RFC 8342）把数据存储拆成：

> intended configuration: Configuration that is intended to be used by the device … the configuration that the system attempts to apply

> The operational state datastore (`<operational>`) is a read-only datastore … `<operational>` contains system state and all configuration actually used by the system.

（[RFC 8342](https://www.rfc-editor.org/rfc/rfc8342.html)）

**这与 Loimi 的 `desired / effective / applied / actual` 四段几乎同构**，且它把"实际被使用的值"定义为一个**独立的、只读的观测面**——不是从配置推导出来的。这是 `declarative-model.md:130` 所说"不能照着 k8s 设计"之外的一个**更强的正面先例**：网络设备行业早就承认"意图"与"运行"是两个必须并列的真相。

**附带一条：同一个 `down` 有两种含义。** RFC 2863 §3.1.13 规定：

> The down state of ifOperStatus now has two meanings, depending on the value of ifAdminStatus. … if ifAdminStatus is not down and ifOperStatus is down then a fault condition is presumed to exist … if ifAdminStatus is down, then ifOperStatus will normally also be down … there is not (necessarily) a fault condition.

（[RFC 2863](https://www.rfc-editor.org/rfc/rfc2863.txt)）

同一个词 `down`，**必须带 context 才能读**。这不是呈现差异，是**词在语境中才有意义**——直接支撑本文 §1.3 的"词槽属数据层，但可以带必需的限定"。

### 2.4 云控制台

**区分了什么。** 同一资源至少四个抽象层：资源列表 → 资源详情 → IaC 模板（CFN/Terraform）→ 变更集/预览。AWS IAM 策略还额外提供**同内容两种表示的显式同步切换**：

> You can also use the JSON option to toggle between the visual editor and JSON to compare the views.

（[AWS IAM 创建策略](https://docs.aws.amazon.com/IAM/latest/UserGuide/access_policies_create-console.html)）

这句话里有两个关键词：**toggle**（可切换）与 **compare**（可对照）。**双视图被设计成可用于互相校验**，而不是"二选一"——这正是本文 DD-10/DD-11 想要的性质。

**保留了什么一致。** ARN / 资源标识、region、tags、策略语义。视觉编辑器与 JSON 视图改的是**同一份策略**，不是两份。AWS 把这件事写成了硬规则：

> Amazon Resource Names (ARNs) uniquely identify AWS resources.

（[AWS ARNs](https://docs.aws.amazon.com/IAM/latest/UserGuide/reference-arns.html)）

而**显示名明确不是身份**：

> The console might organize resources according to the `Name` tag, but this tag doesn't have any semantic meaning to the Amazon EC2 service.

（[AWS EC2 tags](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/Using_Tags.html)）

这一对引文直接支撑本文 DD-14：**云控制台之所以能做"多视图"，是因为有一个不可变的机器身份（ARN）始终在场**；名称可以重复、可以被组织方式改变，身份不能。Loimi 的对应物是 `L-*`/`op-*`/`if-*` 这类前缀 ID（[`data-contract.md`](./data-contract.md) §R1），而显示名（"启动交付"）只是标签。

**注意 IAM 的双视图会"重排内容"——这是有损表示转换的官方自述。** AWS 明确说：

> When the policy is retrieved, AWS transforms it back to a human-readable format without changing permissions. This can result in differences in what you see in the policy visual editor or JSON tab. … Because of these possible changes, you should not compare JSON policy documents as strings.

（[IAM 策略排障 · Policy restructuring](https://docs.aws.amazon.com/IAM/latest/UserGuide/troubleshoot_policies.html)）

这段话同时给了三件可用的东西：

1. **"权限不变、文本可变"**——**语义量**必须一致，**表示**可以不同（本文 §1.1 的五槽切分在这里得到工业验证）；
2. **"不要按字符串比对"**——跨视图一致性检查必须比**语义值**，不是比文本。Loimi 的对应判据是 DD-1 的"比对字段值"而不是"比对渲染产物"；
3. **"损耗必须被告知"**——用户不能以为两份文本逐字对应。Loimi 的对应场景是 `V-28` 的计划与 `V-30` 的账本：账本是权威、计划是预览，两者内容不必逐字相同，但必须能互相解释（框架 §4.8）。

**失败案例：CloudFormation drift——模板与真实资源分叉。** CFN 的 drift 检测给出的正是"两视图冲突"的标准解法：并排列出 `Expected` 与 `Current`，标出增/删/改三类差异：

> This page lists the resource's expected and current property values, and any differences between the two. … Added properties are highlighted in green in the **Current** column … Deleted properties are highlighted in red in the **Expected** column … Properties whose value have been changed are highlighted in yellow in the both **Expected** and **Current** columns.

（[CloudFormation drift detection](https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/detect-drift-stack.html)）

这是 P-7 的**正解**：冲突**不靠统一呈现掩盖**，而是**保留两个值并标为差异**（对应 Loimi §4.6"冲突必须显示为冲突"）。注意它的 CSS 语义也值得抄：**"多了"标在"现况"侧，"少了"标在"期望"侧，"变了"两侧都标**——差异被归因到**哪一侧造成了它**。

CFN 的 change set 则示范了"预览视图与执行视图分离"：预览阶段**不产生副作用**，且诚实声明预览不保证成功：

> Change sets don't guarantee that CloudFormation will successfully update a stack. … Failures that occur because of runtime conditions … might still occur during execution.

（[CFN change sets](https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/using-cfn-updating-stacks-changesets.html)）

**设计系统的对应先例：Cloudscape 的 `View as`（表格 / 卡片）与内容密度。** 它给了两条可直接用的边界：

1. **只在数据适合该形态时才提供选项**：「Don't show the *View as* section in the preferences if the data set does not display properly as a card collection」，且内容密度、粘性列、列重排**只在表格视图**下可用。对 Loimi 的意义：**"可以不同"不等于"处处都能不同"**——不合适的容器不给该选项（见 DD-5）。
2. **偏好必须由应用持有**：该组件是受控的，「Set the `preferences` property and the `onConfirm` listener to store its value in the state of your application」——**呈现选择是可保存的用户状态，不是视图自己藏起来的**。这正好支撑 SW-3：切换呈现可以写"偏好"，但不得写业务状态。

来源：[Cloudscape collection preferences](https://cloudscape.design/components/collection-preferences/index.html.md)。

### 2.5 IDE

**区分了什么。** 同一个程序：源码 / 结构树 / 类层次 / 字节码 / 调试器。IntelliJ 的 `Project` 工具窗口与 `Structure` 工具窗口是最贴切的"同一批对象、两种组织"：

- **Project 工具窗口**：提供多个视图（Project / Packages / Scope views），并明确「To switch between views, press Alt+Right/Alt+Left or select a view from the list on the header」——同一窗口内多视图切换（[Project tool window](https://www.jetbrains.com/help/idea/project-tool-window.html)）。
- **Structure 工具窗口**：同一文件的**符号组织**（方法、字段、继承成员；可按字母序或可见性排序）；点击条目**导航到编辑器中的对应位置**（[File structure](https://www.jetbrains.com/help/idea/structure-tool-window-file-structure-popup.html)）。

**保留了什么一致。** 文件路径、符号名、**位置（行/偏移）**。两种组织给出不同的**浏览顺序**，但任何一个条目都指向**同一个位置**——这是"可指认性"的完美实现（本文 DD-13）。

**关键细节**：Structure 支持**排序方式切换**（字母序 / 可见性）——**顺序是呈现，身份与位置是数据**。这与本文 §1.3 陷阱①的判据完全一致。

**最值得抄的一条：呈现层必须在界面上自证身份。** IntelliJ 的反编译视图明确标注"你正在读的不是源码"：

> The notification panel above the editor informs you that you are reading a decompiled file.

（[IntelliJ Decompiler](https://www.jetbrains.com/help/idea/decompiler.html)）

这是全部先例里**唯一把"呈现 ≠ 本体"写进 UI 文案**的做法，也正是本文 DD-10 ① 的直接依据：用户必须随时知道自己在看哪一种呈现。Loimi 的对应物是**两域各自的模式指示器**（R-162）与"这个值来自第几层"（S-4.10）——前者回答"我在哪个呈现"，后者回答"这个值经了哪层投影"。

**失败案例**：调试器视图与源码视图的"当前行"若不同步，用户会对着错误的行下判断。IDE 的解法是**双向导航 + 位置守恒**，不是把两个视图做成一样。

**Jaeger 的 `traceIdDisplayLength` 是"身份被呈现裁剪"的正面样本**：UI 可以只显示 trace ID 的前 7 个字符，但存储里的 ID 不变、可配。**呈现可以截断，身份不能改**（DD-13、`data-contract.md` S-11.6 的"截断不得命中主键"）。

### 2.6 可观测性

**区分了什么。**

- **Grafana**：`Explore`（临时查询，不建面板）vs `Dashboard`（保存的面板）；面板 Inspector 再给 **Data / Stats / JSON** 等页签。官方对 Explore 的定义：「Explore is your starting point for querying, analyzing, and aggregating data … without having to create a dashboard or customize a visualization.」（[Grafana Explore](https://grafana.com/docs/grafana/latest/explore/)）Inspector 则说明「Data: Shows the raw data returned by the query with transformations applied.」并提供 Formatted data 切换（[Panel inspector](https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/panel-inspector/)）。
- **Jaeger**：同一 trace 的**时间线/瀑布** vs **span 列表** vs **JSON**；同一 span ID，不同布局。

**保留了什么一致。** 指标名与 label、trace ID / span ID、时间戳、数据源。Grafana 的 Inspector 之所以能把"图"与"原始数据"对上，正因为二者读的是**同一份 query 结果**。

**Jaeger 的三种呈现**是同一 trace 的三种排布，且有两条直接可用的设计事实：

- trace 页内置 **JSON view 开关**（`disableJsonView` 可关掉它），说明"原始结构"与"时间轴"被当作同一对象的两种表示；
- **`traceIdDisplayLength` 决定 UI 显示多少个字符**（默认 7），用于对齐日志与看板——**呈现可以截断身份，身份本身不变**。

（[Jaeger frontend/UI configuration](https://www.jaegertracing.io/docs/2.23/frontend-ui/)）

**失败案例（本节最重要，因为它正是 Loimi 要避免的那一类）。** 同一数据源、**两个视图数字不同**，成因不是"呈现不同"，而是：

1. 两个视图用了**不同的查询**（Dashboard 变量替换 vs Explore 手写查询）；
2. 两个视图用了**不同的时间范围**——包括**面板级时间范围覆盖**：「Overrides the relative time range for individual panels, which causes them to be different than what is selected in the dashboard time picker」（[Grafana query/transform](https://grafana.com/docs/grafana/latest/panels-visualizations/query-transform-data/)）；
3. 两个视图用了**不同的聚合/单位/override**；
4. 两个视图用了**不同的时区**（用户/团队/组织 → 浏览器 → 面板覆盖，继承链见 [Grafana dashboard settings](https://grafana.com/docs/grafana/latest/visualizations/dashboards/build-dashboards/modify-dashboard-settings/)）；
5. 两个视图用了**不同的步长/采样**（「If you set a higher value than your Prometheus configuration, Grafana evaluates data at this interval, resulting in less data points」——[Grafana Prometheus 数据源](https://grafana.com/docs/grafana/latest/datasources/prometheus/configure/)）。

Grafana 的对应防线是**显式元信息**：NoData 与 Error 分开（「No data occurs when the alert rule query runs successfully but returns no data points. Error state occurs when the alert rule fails to evaluate its query」——[Grafana NoData/Error](https://grafana.com/docs/grafana/latest/alerting/fundamentals/alert-rule-evaluation/nodata-and-error-states/)），Inspector 的 Data 页签说明「Shows the raw data returned by the query with transformations applied. Field options such as overrides and value mappings are not applied by default.」，并可 **toggle 回 Formatted data**。

**结论**：这些差异**全是合法的、且全是呈现层的元数据**（查询、时间窗、时区、步长、override）。风险不在"两个视图不同"，而在**元数据没随视图一起暴露**。**让用户能追到"这个数字是怎么算出来的"**，是唯一可靠的解法——对应 Loimi 的 S-4.10（每个有效值可归因）与 DD-11（收敛可逆）。

### 2.7 失败案例

跨领域归纳，12 类。每类给：两视图分歧在哪、为什么、业界怎么缓解。**注意：没有一类是靠"把外观做成一样"解决的。**

| # | 失败模式 | 分歧点 | 根因 | 业界缓解 |
| ---: | --- | --- | --- | --- |
| 1 | **Dashboard vs 原始查询**（Grafana） | 同一指标两个数值 | 查询、时间窗、聚合不同 | 显式时间范围 + Inspector 可查原始数据与查询 |
| 2 | **running vs startup**（Cisco） | 设备现在生效什么 / 重启后生效什么 | 两个真实存在的配置面 | 始终并列、要求显式保存 |
| 3 | **模板 vs 实际资源**（CFN drift） | 期望属性 vs 当前属性 | 外部改动/漂移 | 检测漂移，`Expected`/`Current` 并列 + 差异着色 |
| 4 | **条件极性不一致**（Gateway API） | 同一 `true` 在不同资源含义相反 | 词表未规范化 | 规范化 condition 名与极性（GEP-1364） |
| 5 | **保存的图 vs 生成的图**（pgAdmin ERD） | 设计态 vs catalog 现态 | 两个合法来源 | 让来源可辨（文件 / 从数据库生成） |
| 6 | **同名对象误操作**（通用） | 两个对象看起来一样 | 显示名不是身份 | 用不可变的 ID/ARN 做主键，显示名只作辅助 |
| 7 | **Visual/JSON 编辑器互相覆盖**（IAM 类） | 注释/格式被规范化掉 | 一种表示无法表达另一种的全部信息 | 显式 toggle + 对比；保留不可表达侧的告警 |
| 8 | **时区/取整/单位不同** | 同一时刻显示成两个时间 | 格式化层不唯一 | 单一格式化层 + 全局区域设置（S-11.1/S-11.2） |
| 9 | **结构可编辑、数据只读**（pgAdmin 无主键表） | 能不能改 | 行不可唯一标识 | 把限制写在**受限的那个视图里**，并说明原因 |
| 10 | **文件结构 vs 活库结构**（DataGrip DDL data source） | 结构来自哪 | 两个合法来源 | 用**数据源类型**标记权威性，不用外观 |
| 11 | **注释在运行配置里消失**（Cisco） | 文件 vs 生效配置 | 投影规则剥离了注释 | 声明投影规则；把"精确还原"指向显式动作 |
| 12 | **反编译/字节码被当成源码**（IDE） | 呈现 vs 本体 | 渲染层不可自证 | 界面内横幅**自证身份**（"你正在读反编译结果"） |

**失败 1、9、12 是 Loimi 最该抄的三条**，它们各自对应一类"伪一致"：

- 失败 1（Grafana）：**两个数字不同，因为两处各自算** → 对应 DD-1、SW-2、DD-15；
- 失败 9（pgAdmin）：**同一对象两个视图能力不同** → 合法，但必须在受限视图里说清 → 对应 DD-10 ③；
- 失败 12（IDE）：**呈现必须自证身份** → 对应 DD-10 ①、DD-13。

这三条共同说明：**危险不是"两个呈现不同"，而是"两个不同来源看起来像一个"或"用户不知道自己看的是哪一种呈现"**。这与本文 §3 的统计（13 例中 4 例的真实风险是"跨域合并"，0 例是"外观不同"）完全吻合。

**跨 12 条失败模式的共同结构**：分歧**几乎从不发生在"对象身份"上，而发生在"呈现层的元数据"上**——时间点、时区、单位、可编辑性、显示名、条件极性。凡把元数据显式化（ARN、trace ID、`Expected`/`Current` 并排、反编译横幅），用户就能自行对齐；凡把元数据藏起来（保存的 `.pgerd`、未标注的虚拟结构、隐式 override），用户就把渲染当事实。

### 2.8 从先例得到的五条结论

1. **"同一对象、不同呈现"是普遍且成熟的形态**，不是 Loimi 的发明。K8s（get/describe/raw/GUI）、RouterOS（CLI/WinBox/WebFig）、DataGrip（Table/Tree/Text/Transpose）、Grafana（Explore/Dashboard/Inspector）、Jaeger（timeline/JSON）都在做。Kubernetes 甚至把这句话写进了 API 约定：「An API may represent a single entity in different ways for different clients」。
2. **一致性的锚点永远在数据层**：同一个不可变身份（UID / ARN / traceID / YANG 路径）、同一词表、同一取值来源。没有一个先例靠"把布局做成一样"来保证一致。
3. **偏差一律用"显式并列 + 可追溯"处理，而不是靠统一**：drift 并列 `Expected`/`Current`；running/startup 并列；NoData/Error 分开；`Reason`/`Message` 分给两个深度；反编译要挂横幅。这是本文 DD-10/DD-11 的来源。
4. **呈现可以裁剪，身份不能改**：Jaeger 的 `traceIdDisplayLength`（默认 7 字符）、IDE 的 Structure 折叠、Cloudscape 的列可见性——**裁的是呈现，不是主键**。
5. **多视图不是免费的**：Kubernetes Dashboard 已被官方弃用。Loimi 的 A/B 比"再维护一个客户端"便宜（同一客户端、同一批视图、唯一写路径），但差异仍必须按 DD-5 证明值得。

**必须先说清的边界（否则会被误读为"业界都这么做，所以随便分"）**：据本次调研范围（六类共 40 余个可引来源，见参考文献），**未见任何产品在同一客户端内提供两套完整的信息架构树**〔调研结论，非某个文档的原文断言〕。我核到的全部形态可归四类：**(a) 不同客户端**（kubectl vs k9s vs Lens；RouterOS 三客户端）；**(b) 同一对象的呈现开关**（IAM Visual/JSON、Jaeger JSON view、Inspector 的 Formatted data、反编译/字节码）；**(c) 集合的视图偏好**（Cloudscape `View as`、DataGrip 四种模式、Project/Packages view）；**(d) 同一数据的另一种遍历**（Project vs Structure、Caller vs Callee、ERD vs 数据网格）。

四类的共同点：**总有一个"当前对象"作锚点**，切换只改变呈现或遍历方向，**不改变"我在看哪个对象"**。

Loimi 的 A/B 是"两套 IA + 同一批视图 + 唯一写路径"，比上述四类都多一层，没有直接先例（[`webui-design-standards.md:456`](../research/webui-design-standards.md)、[`:782`](../research/webui-design-standards.md)）。因此 §4 的规则**不能从先例直接抄，只能从先例的失败模式倒推**。其中最要紧的一条是：**别让"切换呈现"变成"换一棵树重新找一遍"**——这正是 (a)(b)(c)(d) 全都用"当前对象锚点"避免的事，也正是本文 SW-1（深度映射表）要防的事。

---

## 3. Loimi 的具体推演

以下 13 例全部来自本仓文档。每例给出：A 侧呈现、B 侧呈现、必须一致的部分、可以不同的部分，以及**该例特有的分域失败模式**。

读法约定：A 侧视图编号与行号引自 [`view-inventory.md`](./view-inventory.md)；"必须一致"一栏只列**该例实际会同时出现在两域**的字段，不重复 §1.2 的通则。

---

#### 例 1：能力 `L-LAN-02`（DHCP 启动交付）

- **A 视图**：V-10 启动协调与交付（[`view-inventory.md:515`](./view-inventory.md#L515)）
  - 显示什么：这台机器**为什么**拿到这个启动决策、资料送到哪一步。五段必须分报且互不掩盖：`response_build`（逐项 option 的 `included/omitted(reason)` + overload 决策 + 字节布局）、`address_reply`、`boot_decision`、`delivery_attempt`、`client_execution`（**默认未知**）
  - 布局倾向：按**启动流程的时间顺序**排，一个十级深的证据树
  - 主行动：某台机器起不来时看它卡在哪一段；或改启动策略（影响所有启动客户端，需确认）
  - 用户：懂 PXE 的网络管理员
- **B 视图**：V-06 能力目录 → 详情（[`view-inventory.md:337`](./view-inventory.md#L337)）+ V-28 运行组合（[`:1313`](./view-inventory.md#L1313)）
  - 显示什么：这个能力的 owner/module、scope、四个状态面各自的 revision 与来源、依赖与反向依赖、claim、热切换合同（`live/new_work/pause_drain/handoff`）、最近 operation
  - 布局倾向：按**能力结构**排（IA §2.3 的六段：身份 / 五视图 / 依赖 / 资源 / 热切换合同 / 操作）
  - 主行动：查证据（这个能力卡在哪一段）、启停、看级联
  - 用户：开发者 / 审计者
- **必须一致**：能力 ID `L-LAN-02`；`desired/effective/applied/actual` 四个 revision 值；状态词（`运行中`/`已停用`/`未知`/`暂不可用`）；`actual` 为 `unknown` 这一事实本身
- **可以不同**：五段的分组与命名、是否按时间轴呈现、是否显示 option 级字节布局、密度（A 是十级证据树，B 是六段摘要）、主行动
- **分域失败模式**：A 侧把五段合成一个"启动成功/失败"（[`view-inventory.md:555`](./view-inventory.md#L555) 明列此为最大风险）。注意这是**A 自己**的失败，不是分域带来的；分域反而把"压缩"限制在一个域内，B 侧仍是四面齐全。
- **一条容易做错的差异**：`client_execution` 在 A 是"默认未知的一行"，在 B 是 `actual = 未知` 的一个面。两处**必须同词**（`未知`），但**可以不同形状**（A 是流程中的一格，B 是四面之一）。若 A 写"未回执"、B 写"未知"，即违反 R-115。

---

#### 例 2：`op-4c19`（一次变更的 operation 记录）

- **A 视图**：V-05 待处置队列（[`view-inventory.md:293`](./view-inventory.md#L293)）的一行 + 从写操作视图跳入
  - 显示什么：**要不要我现在决定**。每行 = 对象 + 哪个 owner 的哪个视图偏离 + **一个**行动（[`view-inventory.md:305`](./view-inventory.md#L305) 的不可压平字段）
  - 布局倾向：按"要处理的紧急性"排，零行时明确写"没有待处置项"且不渲染成"一切正常"
  - 主行动：处理最上面那一件
  - 用户：网络管理员，每天看
- **B 视图**：V-30 operation 账本（[`view-inventory.md:1401`](./view-inventory.md#L1401)）
  - 显示什么：**这次到底做到了哪一步**。五段 `accepted/persisted/effective/applied/actual`、阶段枚举、不可逆点、补偿、`unknown` 的处置、查询覆盖期
  - 布局倾向：完整时序，独立 URL、独立保留期、独立查询入口
  - 主行动：查证（不是重试）
  - 用户：管理员 + 审计者
- **必须一致**：`op-` 地址（两域共用 `/operations/<op>`，[`information-architecture.md:165`](./information-architecture.md#L165)、R-124）；五段的值；阶段词；`unknown` 与 `needs_recovery` 的区分
- **可以不同**：A 只给三个字段（对象 / 偏离的视图 / 一个行动），B 给十余段；A 把它当**队列项**，B 把它当**账本记录**；A 的排序是"最该先做的"，B 的排序是时间
- **分域失败模式**：把 V-05 做成通知中心（与 V-30 混淆，[`view-inventory.md:333`](./view-inventory.md#L333)）。分域的正确读法是"V-05 是**指向** V-30 的一行，不是 V-30 的摘要副本"——A 不得复制五段内容，只能引用其身份与阶段（T-2 缓解规则，[`design-framework.md:1426`](./design-framework.md#L1426)）。
- **这是"同一对象、两种呈现"的最纯例子**：同一 `op-`，一域是"待决定的事"，另一域是"发生过的事"。

---

#### 例 3：出口节点 `node-hk-01`

- **A 视图**：V-18 出口节点与协议链（[`view-inventory.md:873`](./view-inventory.md#L873)）
  - 显示什么：有哪些节点、**每跳用什么协议**、凭据是什么引用、链的顺序
  - 布局倾向：链式（有序跳）
  - 主行动：加一个节点 / 配一条链
  - 用户：换节点时的网络管理员
- **B 视图**：V-19 分组、选择与健康（[`view-inventory.md:917`](./view-inventory.md#L917)）
  - 显示什么：**这个组现在选谁、为什么选它**、六个健康域各自什么证据（{TCP, DNS-UDP, data-UDP} × {IPv4, IPv6}）
  - 布局倾向：矩阵（节点 × 6 域），30 秒级刷新
  - 主行动：看"为什么走这个节点"，或手动 pin
  - 用户：每天看健康的管理员
- **必须一致**：`node-` 身份；**配置 revision**（V-18 的"状态复杂度"明写"名称不是身份，同名不同凭据是不同运输"，[`:885`](./view-inventory.md#L885)）；两域都会显示的延迟值
- **可以不同**：字段集（A 是协议/端点/凭据引用；B 是六域证据/选择原因/是否 pin）；布局（链 vs 矩阵）；密度；刷新节奏
- **分域失败模式**：**跨域合并成"一个节点"**。V-18 与 V-19 已经声明"一个是配置身份，一个是运行证据；同名不同 revision 是不同运输"（[`view-inventory.md:2006`](./view-inventory.md#L2006)）。若为了"看起来一致"而让两域共用一个不带 revision 的节点行，就违反 P-8（关联不是同一性）。**这里"看起来一样"恰好是错的**。
- **另一条**：V-19 的六域**不得**在 A 收敛成"一个红绿灯"（[`:957`](./view-inventory.md#L957)）。收敛只能收敛成"结论 + 一个入口"，不能收敛成"一个假的单一健康值"（P-3、P-9）。

---

#### 例 4：DNS 解析视图 `v-lan-default`

- **A 视图**：V-13 解析视图与规则（[`view-inventory.md:647`](./view-inventory.md#L647)）
  - 显示什么：哪些查询走哪个视图、命中哪条规则、走哪个上游。视图 = (解析角色, 运行职能, 上游作用域, 缓存身份) 四元组，四者不能互代
  - 布局倾向：规则有序列表（最长后缀优先）
  - 主行动：建一个视图、加一条规则，或查"这个域名为什么解析成这样"
- **B 视图**：V-06 能力详情（`L-DNS-01/02/05/06`）+ V-31 配置层（[`view-inventory.md:1445`](./view-inventory.md#L1445)）
  - 显示什么：这四个能力各自的四面 revision、owner、依赖、以及**这个有效值来自第几层**（内置默认 → bundle → 本地基础 → 用户 overlay）
  - 布局倾向：层栈 + 四面
  - 主行动：查"为什么它是这个值"
- **必须一致**：`v-` 前缀与视图 ID；规则序（**语义顺序**）；DNSSEC 四态（`compiled/configured/available/last_result`）**必须仍是四态**；TTL 三量（`ReplyTTL`/`CacheTTL`/`ContributionValidity`）必须仍是三量且各自值相同
- **可以不同**：A 显示"规则 → 上游"的走向，B 显示"层 → 有效值"的归因；A 可给编辑器，B 只读；A 的默认深度是规则行，B 的默认深度是能力行
- **分域失败模式**：**合并量**。A 若为了紧凑把 TTL 三量显示成一个"TTL"，B 保持三个——这不是"两种呈现"，是 A 压平了数据（P-2）。判据：B 能恢复出的信息量，A 的收敛态不得少于 S-4.9 的要求（收敛不得改变事实，[`design-framework.md:544`](./design-framework.md#L544)）。
- **又一例**：A 可以把 DNSSEC 显示成一个"有风险"标记，但**不得**把它显示成开关（[`view-inventory.md:687`](./view-inventory.md#L687) 把"DNSSEC 做成开关"列为明列风险）。

---

#### 例 5：`V-13` 与 `V-16` 的"答案"

- **A 视图**：V-13 的规则行（**应该是什么**）
- **B 视图**：V-16 查询解释（[`view-inventory.md:781`](./view-inventory.md#L781)，**这一次为什么得到这个答案**）
- **必须一致**：命中的规则 ID、视图 ID、上游 ID；判定链上的每个结论词
- **可以不同**：V-13 是静态配置的**全量**，V-16 是单次查询的**一条路径**；V-16 可以画时序，V-13 不能；V-16 的密度远低于 V-13
- **分域失败模式**：把 V-16 做成 V-13 的"筛选视图"（即"同一条规则列表，只是高亮命中项"）。这会让"没有命中任何规则"这一类结论无处安放——而它恰恰是最常见的排障结论。文档已把两者列为"共享数据但不同视角"（[`view-inventory.md:2005`](./view-inventory.md#L2005)、[`:684`](./view-inventory.md#L684)）。
- **结论**：这一对说明**"呈现不同"不只是同一字段集的两种排版**，还包括"一个是全集、一个是单次实例"。§1.2 第 8 行（字段子集可不同）不足以覆盖它——需要补一句：**实例与全集的关系本身可以是视角差异**（见 DD-6）。

---

#### 例 6：claim（资源权利声明）

- **A 视图**：**没有独立位置**。只在 V-12 规则详情里看到"这条规则在哪个 hook/chain 上"、在 V-05 看到 `foreign/conflict` 的一行
- **B 视图**：V-29 资源、claim 与数据面（[`view-inventory.md:1357`](./view-inventory.md#L1357)，B 独有）
  - 显示什么：资源身份（namespace/接口存在期/方向/hook/chain/protocol/handle/priority/program identity/map pin）、存在期证据三档 `Proven/Ambiguous/Lost`、claim 六态 `available/claimed/foreign/conflict/drift/recovery`、writer 合同、retirement blockers、journal 每步状态
  - 布局倾向：资源对象表 + 每对象步骤日志
  - 主行动：看"这个位置到底是谁在写"
- **必须一致**：claim 状态词（六态**词形**必须一致，即使 A 只显示其中两态）；资源身份字段；`foreign` 与 `conflict` 的区分（F-7 待定项：可合并显示，但详情必须可分，[`design-framework.md:1374`](./design-framework.md#L1374)）
- **可以不同**：**元素集合差异极大**——B 有整个视图，A 只有一个结论字段；A 不出现"存在期证据档位"，只出现"这个位置被别人占了"
- **分域失败模式**：把"结论级投影"做成"缩小的 V-29"。[`view-inventory.md:2068`](./view-inventory.md#L2068) 的原话是"这不是两个视图，是一个视图里的一个字段"。若 A 侧长出一个小 claim 面板，就违反了 A 的导航纪律（不得出现模型术语作导航项，R-157）。
- **这一例是双边界的样本**：既要"B 独有"（否则 B 不是超集），又要"在 A 留下结论"（否则 A 的用户被无法解释的冲突卡住）。两个要求同时成立，靠的正是**呈现层差异**：A 只要结论，B 要证据。

---

#### 例 7：配置层（`V-31`）

- **A 视图**：V-03 的入口配置 + V-06 的 desired 一段，只显示"这个值来自第几层"
- **B 视图**：V-31（B 独有，[`view-inventory.md:1445`](./view-inventory.md#L1445)）：四层栈 + 每层 revision 与摘要 + 每值四态（未给值 / 显式 false·0 / 继承 / 读取失败）+ masked secret
- **必须一致**：有效值本身；层数与层序；四态的词与判定（`design-framework.md:553` 的 S-4.10）
- **可以不同**：A 显示"来自第 3 层"，B 显示完整层栈与每层内容摘要；A 只读结论，B 可逐层展开
- **分域失败模式**：A 侧把"继承默认"显示成"未设置"，或把"读取失败"显示成"未设置"——这两种压平在两域都会发生，但分域后**更容易**：因为 A 只有一格，压平的诱惑更大。判据在 S-4.10，与分域无关，但分域**提高了它的违反概率**，因此 A 侧必须显式检查。
- **一条推论**：分域会放大"收敛即压平"的风险。所以 DD-11（见 §4）要求：**收敛必须可逆**——从 A 的结论一格必须能一步到达 B 的完整归因。

---

#### 例 8：运行组合计划（`V-28`）

- **A 视图**：V-05 的一行（"停用会被级联拒绝"）+ V-06 的能力详情里的"依赖与级联对象"
- **B 视图**：V-28（B 独有，[`view-inventory.md:1313`](./view-inventory.md#L1313)）：规范化输入摘要、各 owner schema/revision、依赖 DAG、反向依赖、claim 冲突、provider 交接、有序步骤、**不可逆点**、排空范围、补偿、**计划有效期**
- **必须一致**：计划身份与有效期；不可逆点**是否存在**及其序号；级联清单的成员与顺序；每个子项的"自身 desired"与"派生状态"必须分列（级联**不改写** consumer 的 desired）
- **可以不同**：A 不给 DAG，只给"拒绝原因 + 一个替代路径"；B 给完整图与有序步骤；主行动（A 是"先做另一件事"，B 是"提交计划并看清代价"）
- **分域失败模式**：A 把"计划已生成"显示成"已执行"（P-1 的经典违反）。分域提供的正当性是：**A 只显示计划的结论，B 显示计划的论证**。但结论必须是同一个结论——若 A 说"可停用"而 B 的 DAG 说"有反向依赖"，就是数据分叉，不是呈现差异。
- **这是 F-10 的实际形态**：`/runtime/capabilities`（A）与 `/model/composition`（B）的关系，见 §5.3。

---

#### 例 9：租约名（`V-09` ↔ `V-14`）

- **A 视图**：V-09 地址租约与设备（[`view-inventory.md:471`](./view-inventory.md#L471)）：**地址所有权**——谁在用哪个地址、租约还剩多久、重启后还在不在
- **B 视图**：V-14 本地名与来源（[`view-inventory.md:691`](./view-inventory.md#L691)）：**名称来源**——这个名字的本地答案来自哪一类来源、TTL 是什么含义
- **必须一致**：租约名这个字符串本身；它关联的设备身份（主机名主 + MAC 集合次）
- **可以不同**：V-09 显示倒计时与"是否来自恢复"，V-14 显示来源类别与 TTL 语义；两者的行集合不同（一台设备多 MAC 多租约 vs 一名多来源）
- **分域失败模式**：**误合并**。文档的原话：「一个是地址所有权，一个是名称来源；租约撤销 → 名称贡献撤销，但两者生命周期不同」（[`view-inventory.md:2004`](./view-inventory.md#L2004)）。若两域共用一张"名字表"，就会把生命周期差异抹掉——这不是呈现差异，是把两个对象当一个（P-8）。

---

#### 例 10：证书材料（`V-21` ↔ `V-22`）

- **A 视图**：V-21 证书材料与签发（[`view-inventory.md:1005`](./view-inventory.md#L1005)）：现在能服务的是哪份材料、在签的那份走到哪一步
- **B 视图**：V-22 信任关系与终结范围（[`view-inventory.md:1049`](./view-inventory.md#L1049)）：哪个**客户端应用**接受哪个 **CA**、终结在哪一步生效
- **必须一致**：`mat-` 身份与指纹；CA 的 subject；"四类信任"各自的类别标签（TLS CA / 插件签名 / 管理认证 / 应用凭证——**不得共用一个"可信"徽标**，R-123）
- **可以不同**：V-21 是**材料清单 + 签发进度**（时间轴），V-22 是**三元关系矩阵**（应用 × CA × 方向）；两者布局完全不同，这是最容易被接受的分域差异
- **分域失败模式**：把"信任"变成跨域的统一徽标。R-123 的禁令与分域无关，但分域后会**更容易**：因为两域都需要一个"信任"标记，而最省事的做法是共用同一个。必须禁止。

---

#### 例 11：扩展运行代（`V-27` ↔ `V-25`）

- **A 视图**：V-25 应用宿主与插件视图（[`view-inventory.md:1181`](./view-inventory.md#L1181)）：有哪些插件在跑、它们各自声称什么、它们自己的业务视图长什么样
- **B 视图**：V-27 扩展目录与运行代（[`view-inventory.md:1269`](./view-inventory.md#L1269)）：哪些包被认可、装成了几代、每一代还有谁在引用
- **必须一致**：包身份（规范化 manifest digest + image digest，**路径与文件名不是身份**）；三组状态的词形（运行代状态 / consumer 准入 / 目录根句柄）
- **可以不同**：V-27 按**生命周期时序**呈现，V-25 按**业务面**呈现；V-27 显示引用计数分类（根/派生/后台/回收保留），V-25 显示插件贡献的 UI 面
- **分域失败模式**：用一个"已卸载"表示退役完成（[`view-inventory.md:1311`](./view-inventory.md#L1311) 明列）。分域的正解是：A 只显示"这个应用还能不能用"，B 显示"三代状态各自到哪"。A 的收敛必须保留"未完成"的可见性——否则用户以为已经清理干净。

---

#### 例 12：观测（`V-32` ↔ `V-33`）

- **A 视图**：V-32 指标与历史（[`view-inventory.md:1491`](./view-inventory.md#L1491)）：过去一段时间发生了什么、采样与保留覆盖到哪
- **B 视图**：V-33 实时观测（[`view-inventory.md:1535`](./view-inventory.md#L1535)）：现在正在发生什么（事件、日志、追踪）
- **必须一致**：观察点、**计数单位**（packet/link/payload/application-token **不可相加**）、覆盖范围与 gap 区间、时间戳与时钟身份
- **可以不同**：一个是时间窗聚合，一个是无界流 + 环形保留；一个是"画趋势"，一个是"跟着看或按条件筛"；密度与刷新机制完全不同
- **分域失败模式**：把实时流当权威状态（[`view-inventory.md:1575`](./view-inventory.md#L1575)）。这条恰好是 T-3（[`design-framework.md:1430`](./design-framework.md#L1430)）的实例。分域的正当性：**实时面只指路，历史面与账本才是结论**。若 A 用实时流的数字，B 用历史的数字，而两者数值不同却都标成"当前"，就是分域造成的假象——必须显式标注时间窗（这正是 DD-15）。
- **一条硬约束**：A 侧不得出现"活动会话 2431"这类跨协议相加值（P-3，[`design-framework.md:105`](./design-framework.md#L105)）。这不是呈现差异，是无主聚合。

---

#### 例 13：同一个计数，A 与 B 各有一个时间窗

- **A 视图**：V-32 指标与历史（[`view-inventory.md:1491`](./view-inventory.md#L1491)）里的"最近 1 小时"趋势
- **B 视图**：V-06 能力详情里同一指标的"当前值"
- **必须一致**：指标名、单位、**计数单位的不可相加性**（packet/link/payload/application-token）、观察点；同一时间窗下取值必须相同
- **可以不同**：时间窗、聚合粒度、呈现形态（趋势 vs 单值）；**但两者标的时间窗必须各自可见**
- **分域失败模式**：A 的"1 小时平均"与 B 的"当前值"都写"当前"，用户以为是同一数（§2.7 失败 1 的同构）。这不是数据分叉——数据没错，**错在元数据没跟着呈现走**。
- **规则**：这条不在"必须一致"里，而在 DD-15；它说明**分层模型需要一个补充：同一个量在两域可以是不同统计量的呈现**，只要各自的统计口径可见。

---

#### 13 例的共同结构

| 观测量 | 出现次数 | 说明 |
| --- | ---: | --- |
| 差异落在**字段子集 / 布局 / 密度 / 主行动 / 统计口径**（合法） | 13 | 全部例子 |
| 差异落在**取值 / 词 / 身份**（不合法） | 0 | 无一例合法 |
| 存在"跨域合并会把两个对象当一个"的风险（P-8） | 4（例 3、6、9、11） | 分域的真正危险不在"看起来不同"，而在"为了看起来一样而合并" |
| 存在"压平语义"或"口径不可见"的风险（P-2、S-4.9、DD-15） | 5（例 4、7、10、11、13） | A 侧那一格与共用徽标，是压平的高发地 |
| 存在"B 独有视图 + A 结论投影"的双边界 | 3（例 6、7、8） | 靠框架 §4.7 的结论级投影调和 |

**最重要的结论**：「看起来不一样」在 13 例里没有一次构成违规；真正的违规全部是**数据层的合并、压平或拼接**。这就是为什么本文反复强调"不要削弱数据一致性"——因为风险根本不在呈现侧。

---

## 4. 呈现分域的设计规则

15 条。`DD-` 前缀（dual-domain）与既有 `P-/S-/R-/F-/T-/U-/D-/E-/L-/X-/C-` 编号不冲突。每条写成可判负形式。规则分五组：必须一致（DD-1–3）、应该不同（DD-4–7）、可以不同但需谨慎（DD-8–9）、切换时保持方位感（DD-10–12）、可识别性（DD-13–14）、可解释性（DD-15）。

### 4.1 必须一致（数据层）

**DD-1 取值、词、身份三槽跨域逐字一致。**
- **要求**：同一对象在两域的主键、状态词、每个状态面的 revision 与值、时间戳数值必须逐字相同；不得由任一侧自行拼接或推导。
- **判定**：跨域抽取同一实体的字段做 diff；扫描两侧是否存在独立的推导代码路径。
- **来源**：P-7、框架 §4.2、S-5.1、R-111、R-112。

**DD-2 语义顺序是数据，阅读顺序是呈现。**
- **要求**：凡"交换顺序会改变领域结论"的序列（规则匹配序、计划步骤序、配置层栈序、依赖拓扑序、启动流程的五段序），两域必须同序；纯阅读顺序（列序、块序、卡片序）可不同。
- **判定**：对每个有序集合问"交换是否改变结论"；若会，比对两域顺序。
- **来源**：§1.3 陷阱①；[`design-framework.md:589`](./design-framework.md#L589) 的违反示例。

**DD-3 分面同构：可收敛，不可重组。**
- **要求**：一域可以只呈现部分分面（如 A 只给一列"生效链"），但不得把分面重新切分或合并（如把四状态面并成"配置/运行"两组）。收敛后的信息量不得低于 S-4.9 的下界。
- **判定**：把两域的分面画成树，检查是否为同一集合的同一划分；检查收敛态能否恢复出被收起的分面。
- **来源**：P-2、S-4.8、S-4.9；F-1（词表容量）不在此列，它是词层问题。

### 4.2 应该不同（呈现层）

**DD-4 呈现哪些字段由该域的默认任务决定，且必须声明选择依据。**
- **要求**：每域对每类实体必须声明"本域默认显示哪些字段、为什么"，并满足最小字段集（主键 + 状态）。未声明而逐页自定即违规。
- **判定**：抽取该域的字段清单与其声明比对；检查是否存在同域内同一实体字段集不一致。
- **来源**：S-5.3、S-10.1、P-10 的"不得逐页自定"。
- **注**：这一条把"字段子集自由"从"随便选"收紧为"有依据地选"。

**DD-5 布局与密度必须随该域的任务结构变化，不得做成同一骨架换皮。**
- **要求**：A 的布局依据是"要做什么"（流程、队列、处置），B 的布局依据是"它是什么"（结构、分面、依赖）。若两域对同一实体使用同一骨架、只更换措辞与强调色，即判定为"没做分域"。
- **判定**：把两域的同一对象页面并排，遮住强调色与文字，仅看骨架；若无法分辨，违规（这是 `design-gaps.md:138` 的原始缺陷，实测 A 0 页 / B 10 页有模式标识）。
- **来源**：R-162、[`design-gaps.md:138`](./design-gaps.md#L138)、[`view-inventory.md:2056`](./view-inventory.md#L2056)。

**DD-6 全集与实例、证据与结论、时序与快照，都是合法的呈现维度。**
- **要求**：以下四组都属"同一对象的两种呈现"，不得因"看起来是不同粒度"而判为两个视图：① 全集 vs 单次实例（例 5）；② 证据 vs 结论（例 6、7）；③ 完整时序 vs 当前快照；④ 归因链 vs 有效值。
- **判定**：若两个位置共享同一主键、同一 seam、同一词表，且差异只在上述四组之一，判为同一对象的两种呈现，按 DD-1/DD-3 检查，不按"拆视图"检查。
- **来源**：框架 §4.4、S-4.7（拆分依据只能是主体/危险度/时间尺度/角色/量级，**"粒度"不是拆分理由**）、[`view-inventory.md:2004`](./view-inventory.md#L2004)。

**DD-7 主行动按域设定，各域内必须唯一，跨域必须可互相解释。**
- **要求**：A 的主行动回答"下一步做什么"，B 的主行动回答"去哪查证/怎么改"；每域每状态恰好一个主行动（P-6）；A 的每个动作必须在 B 找到等价入口（框架 §4.8）。
- **判定**：逐状态枚举两域主行动；查唯一性；做动作映射表。
- **来源**：P-6、S-4.4、框架 §4.8、R-165、R-177。
- **与 F-8 的关系**：F-8（[`design-framework.md:1384`](./design-framework.md#L1384)）指出 27 个视图声明了 2–3 个平级主行动，与 P-6 冲突。分域为它提供**第五条修法**（原文给了两条互斥修法）：不是拆状态、也不是撤销强化，而是**把"配置路径"与"排障路径"分到两域**，各域各有一个主行动。这在 A 内部不能完全解决（A 自己也要同时服务两者），但能把冲突面从 27 个视图压到 A 域内的少数视图。**这是〔推导〕，不是文档要求**，且不能替代对 F-8 的裁定。

### 4.3 可以不同但需谨慎（语境层）

**DD-8 视觉编码分两类：语义编码跨域锁定，语境编码按域分裂。**
- **要求**：状态色、危险色、四类信任徽标属语义编码，跨域必须同值（禁止按域更换状态色）；强调色、模式指示器、侧栏当前项属语境编码，跨域必须不同且两域都必须有。
- **判定**：抽取两域的状态色令牌，比对；遮住域标识后检查"能否仅凭颜色判断状态"；检查两侧模式指示器是否都存在（缺一侧即违规）。
- **来源**：[`visual-spec.md:88`](./visual-spec.md#L88)、[`:98`](./visual-spec.md#L98)、R-162、R-123。

**DD-9 新增语境编码需要理由，且不得与语义编码争夺通道。**
- **要求**：任何"按域不同"的视觉通道必须在 `visual-spec.md` 登记，并证明它与全部状态色、全部危险级的 ΔE 可分；不得复用状态色令牌充当域色。
- **判定**：查登记表；重算 ΔE；检查是否有域色与状态色同值。
- **来源**：[`visual-spec.md:98`](./visual-spec.md#L98) 的"`accent` 绝不作状态色"；本文 §1.3 陷阱②。

### 4.4 切换时保持方位感

**DD-10 切换必须同时回答三个定位问题。**
- **要求**：任一位置，用户必须能答：① 我在哪个域（模式指示器，两域都有）；② 我在看哪个对象（主键原样可见，可展开但不可被措辞替代）；③ 这个对象在另一域对应哪里（双向深链，或在目标域不存在时的显式说明）。
- **判定**：在每类页面上遮住内容只留导航组件，检查三问是否可答。
- **来源**：框架 §4.3、R-160、R-162、S-10.2、[`information-architecture.md:138`](./information-architecture.md#L138)。

**DD-11 收敛必须可逆：从 A 的结论一格必须一步到达 B 的完整归因。**
- **要求**：A 侧任何被收敛的结论（"这个位置被别人占了""这个值来自第三层""停用会被级联拒绝"）必须一步可达其所有者视图的对应位置；不得要求用户先知道路径。
- **判定**：从 A 的结论字段数跳转次数到 B 的对应证据。
- **来源**：S-4.3（证据一步可达）、框架 §4.7（结论级投影）、[`view-inventory.md:2068`](./view-inventory.md#L2068)。
- **理由**：分域提高了"收敛即压平"的概率（§3 例 4/7/10/11），这一条是它的对冲。

**DD-12 切换不得丢失未提交状态，也不得改变已提交状态。**
- **要求**：切换域时，A 侧未提交的编辑内容必须保留或显式请求放弃（不得静默丢弃）；切换不得触发任何写操作，也不得因切换而重算状态（两侧读同一 seam）。
- **判定**：在 A 的表单中输入后切换，检查草稿；抓包检查切换是否产生写请求；比对切换前后的状态值。
- **来源**：R-112（同一 seam）、P-4（变更是有账本的过程，不得因导航产生副作用）、[`design-framework.md:1085`](./design-framework.md#L1085)（跳转必须保持对象上下文）。
- **注**：这是本文新增的一条——前序文档只要求"保持对象上下文"，没有覆盖"草稿跨域"这个分域特有的失败面。

### 4.5 避免"看起来像两个不同的东西"

**DD-13 可识别性由三样东西承担：同一主键、同一词、同一组件。**
- **要求**：同一对象在两域必须共用：① 字面相同的主键；② 同一套状态词与同一状态单元组件；③ 同一格式化层。任何一样被换掉，用户就会开始怀疑"这是不是两个系统"。
- **判定**：抽取主键字面、状态词集合、格式化调用点，比对。
- **来源**：§1.5、S-11.1、[`visual-spec.md:147`](./visual-spec.md#L147) 的 `StatusCell`、R-115。

**DD-14 差异必须有上界：不得改变对象的"可指认性"。**
- **要求**：两域差异不得导致"同一对象在两域看起来像两个不同对象"或"两个不同对象在两域看起来像同一个"。具体禁止：一域改名而另一域不改（同一对象两个名字）；两域共用同一显示名而隐藏 revision（两个对象一个名字，例 3）。
- **判定**：构造"同名不同 revision"与"同对象不同名"两组样本，检查两域是否能被判为同一/不同。
- **来源**：P-8、R-114、[`view-inventory.md:2006`](./view-inventory.md#L2006)、[`data-contract.md:59`](./data-contract.md#L59)（"若无法保证一致，就不要在多页重复该值"）。

---

### 4.6 可解释性：两个数字为什么不同

**DD-15 任何可能让两域数值不同的"呈现元数据"，必须与呈现一起暴露。**
- **要求**：当两域对同一量的呈现可能因**查询/筛选条件、时间窗、时区、聚合或单位、采样步长、数据来源层**而不同时，这些元数据必须在该呈现上可见（或一步可达），不得只存在于用户记忆或账号设置里。若一处使用了与另一处不同的时间窗或来源，必须**显式标注差异**，不得让两个数字都标成"当前"。
- **判定**：对每类跨域共用的数字，列出其计算依赖（§2.6 的成因链）；逐一检查是否随呈现可见。构造"同一指标、不同时间窗"样本，检查界面是否会让用户误以为两者可直接比较。
- **来源**：§2.6（Grafana 的成因链：查询 / 时间窗 / 时区 / 聚合与单位 / 步长）、§2.7 失败 1、S-4.10（每个有效值可归因）、S-11.2（区域设置全局）、S-11.5（单位与精度不得改变可判定性）。
- **理由**：这是先例里**唯一**能同时解释"两视图数字不同"且不归咎于"呈现差异"的机制——差异合法，**隐藏元数据才不合法**。它也是 DD-1 的补充：DD-1 管"同一个值必须相同"，DD-15 管"看起来是同一个值、其实是两个量时必须有标注"。
- **与 §3 例 12 的关系**：V-32（历史）与 V-33（实时）的数字天然不同；DD-15 要求两侧各自标注时间窗，而不是禁止它们不同。

---

## 5. 对方针文档的修正建议

以下修正的目标是**把"取值一致"与"外观一致"解耦**，且**不给数据一致性留任何口子**。每条给出：问题、修正措辞、以及"为什么不构成削弱"。

### 5.1 P-7 的修正

**问题一：把两件事写在一条里，且「常见违反」里有一条措辞会被读成"呈现必须一样"。** 原文（[`design-framework.md:134`](./design-framework.md#L134)）前半句是取值一致（对），后半句"任何修改只能进入同一条校验与账本路径"是写路径（对），但整条被读成"同一对象在两侧必须长得一样"。

**特别需要指出的那条**：P-7 的"常见违反"第一条写作

> 两种组织方式各自拼接状态

（[`design-framework.md:137`](./design-framework.md#L137)）

这条的本意（据来源 R-112）是**禁止两侧各自推导状态**，完全正确。但它与同一列表里的"同一对象在两侧用不同词"并列，且用词是"拼接"——**"拼接"在中文里既可指"推导计算"，也可指"组装/排版"**。于是最自然的误读是：**"两种组织方式不得有不同的拼接方式"≈"两侧的组装（呈现）必须一致"**。这正是本次问题的种子。

**建议改写成不可误读的形式**（已包含在下文修正稿的"常见违反"里）：

> 两种组织方式各自**从原始证据推导**状态，而不是引用同一所有者视图的结论

理由：把"拼接"换成"从原始证据推导"，把隐含的主语（状态）写出来，并把正确做法（引用所有者视图）写进同一条。改后**无法**再被读成关于外观的要求。

**问题二：「同一对象只能有一个稳定地址」与 IA 直接矛盾。** [`information-architecture.md:155`](./information-architecture.md#L155) 写的是"每个对象、每条能力在**两侧各有稳定地址**，跨过去的落点保持对象上下文"；[`requirements-mined.md:929`](./requirements-mined.md#L929)（R-124）也要求"稳定 URL + 双向深链"。P-7 的字面"只能有一个稳定地址"会让 IA 的两侧地址变成违规。这是**现有文档之间的一处真实矛盾**，此前未被登记在 §7.1（该节列 F-1 – F-11，无此项）。

**修正措辞（建议替换 `design-framework.md:132-138` 整节）：**

> ### P-7 同一对象只有一种身份、一种叫法、一条写路径（呈现可以有两种）
>
> - **命题**：同一对象在任意两个位置的主键、状态词、状态值、时间戳必须逐字相同；同一对象只有一个**身份地址**（canonical），可以有多个**域内入口地址**，但每个入口必须解析到同一对象并携带同一状态；任何修改只能进入同一条校验与账本路径。
> - **适用范围**：本条约束**取值与寻址**，不约束**外观**。字段子集、字段顺序、布局、密度、视觉编码中的语境部分、主行动，在不同视角下**可以且应该不同**（判据见 `dual-domain-presentation.md` §4 的 DD-1 – DD-15）。本条不要求同一对象在两处长得一样。
> - **理由**：一致性若靠人工核对必然崩溃——上一轮 40 页里出现 18 种状态写法、同一标识符 5 页 4 种含义。而"多一条写路径"意味着绕过账本的审计缺口，比"少一个功能"严重得多。**反之，把外观也锁死，会让另一视角失去存在理由**：`view-inventory.md:2020` 已把"只做一套，用一个开关换措辞"列为错误答案。
> - **判定**：跨位置比对同一实体的**字段值**（不比对字段集）；检查是否存在只有某一侧才有的写入入口；检查同一对象的两个入口是否指向同一身份。
> - **常见违反**：两种组织方式各自从原始证据**推导**状态，而不是引用同一所有者视图的结论；同一对象在两侧用不同词；同一前缀表达多种实体；同一对象在两域各有一个不相通的 canonical 地址。
> - **来源**：R-110、R-111、R-112、R-113、R-114、R-124

**为什么不构成削弱**：

| 修正点 | 是否放松 | 说明 |
| --- | --- | --- |
| 加"适用范围"一句 | 否 | 只是把原文未言明的管辖范围写明；原文从未打算管布局（§0.2 已把布局划给实现层） |
| "一个稳定地址"→"一个身份地址 + 多个域内入口" | 否，**更严** | 原文与 IA 矛盾，实际执行会二选一；修正后两者都成立，且新增"每个入口必须携带同一状态"这一条**新的**约束 |
| "各自拼接状态"→"各自从原始证据推导状态" | 否，**更准** | 原措辞的歧义是本次任务的直接由来；改后精确指向 R-112，不再可被读成"外观必须一致" |

**逐句核对 P-7 是否削弱数据一致性**（正面回答，不留余地）：

| P-7 原文的硬约束 | 本文修正后 | 结论 |
| --- | --- | --- |
| 主键逐字相同 | 保留原文，未改一字 | **未削弱** |
| 状态词逐字相同 | 保留原文，未改一字 | **未削弱** |
| 状态值逐字相同 | 保留原文，未改一字 | **未削弱** |
| 时间戳逐字相同 | 保留原文，未改一字 | **未削弱** |
| 同一对象只能有一个稳定地址 | 收紧为"一个身份地址 + 多个必须携带同一状态的入口" | **加强**（原文字面与 IA 冲突，无法执行） |
| 任何修改只能进入同一条校验与账本路径 | 保留原文，未改一字 | **未削弱** |
| 新增：两域不得各自推导状态 | 原"常见违反"已有此意，改写为可判定措辞 | **明确化** |

### 5.2 框架 §4 的修正

框架 §4 共 9 条。需要动的有四条，**其余五条不动**（§4.1 的所有者原则、§4.5 汇总不跨视图相加、§4.6 冲突显示为冲突、§4.8 动作可互相解释、§4.9 过程记录共用一个地址，都与呈现差异无冲突，且 §4.9 恰是 DD-1 的支撑）。

**① §4.2（[`design-framework.md:1077`](./design-framework.md#L1077)）—— 补适用边界。**

原文只说"主键、状态词、状态值必须逐字相同"，未说"不要求其余相同"。建议在该条后加一句：

> 本条只约束**取值**，不约束**呈现**：字段子集、字段顺序、布局、密度、视觉编码的语境部分、主行动可以不逐字相同。两侧观察时刻不同时必须分别标注（原文已要求），但**选用哪个时间点呈现**（生效时刻 / 观察时刻 / 截止时刻）可以不同——时间点的**值和语义**必须一致。

**② §4.4（[`design-framework.md:1089`](./design-framework.md#L1089)）—— 把"声明"变成三段式。**

原文要求"必须能回答'共享的是哪个字段'与'为什么不能合并'，答不出即应合并"。这条方向正确，但太松，容易被一句"角度不同"糊过去。建议改为：

> 两个视图共享同一数据但呈现不同时，必须逐项声明三段：① **共享什么**——具体到字段名与取值来源（同一 seam 的同一字段）；② **差异落在哪一层**——只能落在呈现层（字段子集 / 顺序 / 布局 / 密度 / 语境编码 / 主行动）；若差异落在取值层、词层或分面结构层，则**不是两个视角，是数据分叉**，按 P-7 处理；③ **为什么不能合并**——合并会丢掉哪个可判定信息。三项答不全即应合并。

这一改使 §4.4 从"声明检查"升级为"分层检查"，并直接接上本文 §1 的分层模型。它**加强**而非放松：原文允许"说不清就合并"，改后是"必须证明差异在允许的层"。

**③ §4.7（[`design-framework.md:1107`](./design-framework.md#L1107)）—— 明确投影的形状可以与所有者视图不同。**

原文"独有对象必须在共享位置留下结论级投影"没有说投影长什么样。风险：实现者会做成"缩小的所有者视图"（§3 例 6 的失败模式）。建议加一句：

> 投影**只承载结论**（一个判断 + 一个入口），不承载证据结构；其形状可以与所有者视图完全不同（一格文字 vs 一个矩阵），但结论取值必须相同。投影不得复制所有者视图的状态面、步骤或正文。

**④ §4.1（[`design-framework.md:1071`](./design-framework.md#L1071)）—— 澄清"所有者"管的是推导权，不是呈现的唯一性。**

原文"每个事实必须指定一个所有者视图，由它回答'它现在是什么'；其他视图只能引用该结论，不得重算"——"只能引用该结论"极易被读成"只能出现一次"。建议加一句：

> "所有者"约束的是**推导权**，不是**呈现次数**。同一事实可以在多个位置呈现，只要每处都引用同一所有者视图的结论。因此"同一对象在两域各有一处呈现"本身不构成对本条的违反；构成违反的是"两处各自计算"。

**并附一条待裁定说明**：这一澄清会直接给出 F-10 / U-16 的裁定方向（见 §5.3），但仍需人确认——本文按 [`design-framework.md`](./design-framework.md) §0.4 的自我限制（[:41](./design-framework.md#L41)），不替框架裁决。

### 5.3 顺带解除的一项未决：F-10 / U-16

`design-framework.md` §7.1 F-10（[`:1398`](./design-framework.md#L1398)）与 §7.3 U-16（[`:1456`](./design-framework.md#L1456)）登记：A 的 `/runtime/capabilities` 与 B 的 `/model/composition` 是"同一页两种呈现"还是"两个页面共享数据"，文档原样未定（源自 R-173②、[`information-architecture.md:192`](./information-architecture.md#L192)）。

本文的立场是：**这是同一对象的两种呈现**，理由有三：

1. 两者服务同一批能力状态、读同一 seam（R-112），差异只在默认深度与默认时间观（[`view-inventory.md:2056`](./view-inventory.md#L2056)）——按 DD-6 属合法呈现差异；
2. 若判为"两个页面共享数据"，则同一事实有两个所有者视图，违反 §4.1——但那需要证明两侧各自推导，而 R-112 明令禁止；
3. 用户本次的原话正是对这一类关系的直接裁定："围绕同一个东西，从不同视角出发的设计得到完全不同的外观是非常合理的。"

**但本文不替框架裁决**：U-16 的关闭应走 `design-framework.md` §7.4 的流程（记一条"已解决"并给依据），由框架维护者执行。建议的落点是 §7.4 增一行：`R-6 | 「A/B 是同一页两种呈现还是两个页面」 | 同一页两种呈现；差异限定在呈现层 | R-173②、dual-domain-presentation.md §5.3`。

---

## 6. 切换机制的设计要求

本文 §4.4 已给出"方位感三问"。本节给出机制层要求（不涉及组件与像素，那些归 `visual-spec.md` 与 `information-architecture.md`）。

### 6.1 已由前序文档确定的（不重复设计，只标注）

| 要求 | 出处 | 本文补充 |
| --- | --- | --- |
| 模式进 URL（`?mode=operator\|model`），可深链、可后退 | R-160、[`information-architecture.md:159`](./information-architecture.md#L159) | 切换必须走 URL，不得只改本地 state——否则"我在哪个域"无法被分享、被书签、被截图复现 |
| 切换保持对象上下文，目标域无该对象时落默认页**并说明** | 框架 §4.3、R-160 | "说明"必须指名**为什么**不存在（该对象是 B 独有 / 已过保留期 / 从未在此域出现），不能只说"未找到" |
| operation 地址两域相同 | 框架 §4.9、R-124 | 地址相同指**路径**相同；`?mode=` 是模式参数，不构成第二个地址 |
| 模式指示器两域都有 | R-162、[`visual-spec.md:91`](./visual-spec.md#L91) | — |
| 切换器层级低于 tabs | [`webui-design-standards.md:451`](../research/webui-design-standards.md)（Carbon content switcher） | 域切换是**全局模式**，不是页内 content switcher；语义上应用 `aria-pressed` 的 toggle 或 `role="group"`（同文 :453） |

### 6.2 本文新增的硬要求

**SW-1 深度映射必须显式声明，不得靠"猜"。**
切换必须有一张**深度映射表**：A 的列表态 → B 的哪个态；A 的详情态 → B 的哪个态；A 的队列行 → B 的账本行 + 指向的对象。任一映射缺失即视为"跨域丢上下文"（违反框架 §4.3）。理由：两域的默认深度不同（A 收敛、B 展开，[`view-inventory.md:2056`](./view-inventory.md#L2056)），"保持上下文"在深度不同的两域之间没有唯一解释，必须显式定义。

**SW-2 切换不得成为"重新查询"的替代品。**
切换只改变呈现，不得触发新的数据获取路径。若切换后数值变化，唯一合法解释是"数据本身在这段时间变了"，且必须显示两侧各自的观察时刻（框架 §4.2）。**违反此条 = 事实上存在两个 seam**，直接违反 R-112。[`webui-design-standards.md:479`](../research/webui-design-standards.md) 记的 Grafana 行为（手动刷新会取消在途请求）是正面参考：刷新与切换的语义必须分开。

**SW-3 切换必须是无副作用的。**
切换不得写入偏好以外的任何状态；不得因切换而提交、取消或重排任何 operation。见 DD-12。

**SW-4 允许"从 A 的对象进入 B 的独有视图"，且这不产生新视图。**
[`view-inventory.md:2080`](./view-inventory.md#L2080) 的"第三条路"：V-28/V-29/V-31 在 A 里可以是**从具体对象进入的查看入口**，但不在 A 的导航树里占位。本文确认这条路与本文 §4.4（DD-10 的方位感三问）相容，并补一条判据：该入口进入后必须仍显示 A 的模式标识与面包屑（即"从 A 进入"这件事本身必须可见），否则用户会以为自己被切到了 B。

**SW-5 切换的性能预算必须与"首屏"一致。**
切换不是新页面加载，不得出现"两域各自一套加载态"——`design-framework.md` S-1.10 禁止把 `unknown` 显示成"加载中"（[`:269`](./design-framework.md#L269)）。若切换需要等待，必须显示为等待**同一数据源的响应**，不得显示为"正在切换到模型视图"。

### 6.3 切换失败的三种形态与判据

| 形态 | 表现 | 判据 | 对应规则 |
| --- | --- | --- | --- |
| **丢对象** | 切过去落在列表或首页 | 从任一详情页切换，落点仍是同一主键 | 框架 §4.3、SW-1 |
| **丢方位** | 切过去后用户不知在哪个域 | 遮住内容只留导航，能否答"我在哪个域" | DD-10、R-162 |
| **丢真相** | 切换后同一字段值变了 | 切换前后比对同一字段 | DD-1、SW-2 |

### 6.4 SW-1 要求的深度映射表（本文给出的初稿）

这张表本身是 SW-1 要求的产物，**必须由设计文档显式给出**；下表只覆盖本文 §3 的 13 例，其余由实现阶段补齐。读法：A 列的"位置"→ B 列的"落点"，逐行检查是否保持主键。

| # | A 侧位置 | B 侧落点 | 锚点（必须携带） | 跨域缺失时怎么说明 |
| ---: | --- | --- | --- | --- |
| 1 | V-10 启动交互的某台机器 | V-06 `L-LAN-02` 详情 + V-30 对应 operation | 客户端标识 + 时间点 | A 侧该次交互无 operation 时，说明"本次交互未产生变更记录" |
| 2 | V-05 待处置项 | V-30 `/operations/<op>` | `op-` | 若该待处置项不是 operation（如 `foreign/conflict`），落 V-29 |
| 3 | V-18 节点行 | V-19 该节点在组内的 6 域证据 | `node-` + revision | 节点未被任何组选中时，说明"未参与选择"而不是"无健康数据" |
| 4 | V-13 规则行 | V-06 该 DNS 能力详情 + V-31 生效层 | `v-` + 规则 ID | — |
| 5 | V-13 某条命中路径 | V-16 单次查询解释 | 查询三元组（名/类型/时间） | 静态全量与单次实例无法对应时，说明"该规则未被任何已观察查询命中" |
| 6 | V-12 规则详情里的 hook/chain 结论 | V-29 该 claim 的资源身份 | 资源身份（namespace/方向/hook/chain/handle） | A 侧只显示结论时，链接到 V-29 的具体资源 |
| 7 | V-06 desired 一段 | V-31 该值的层栈 | 目标 + 字段名 | 读取失败时落 V-31 并标注失败，不得回退到"未设置" |
| 8 | V-05 "停用会被级联拒绝" | V-28 该计划 + 级联清单 | `CompositionTarget` + 计划有效期 | 计划过期时必须重新 plan，不得复用旧结论 |
| 9 | V-09 租约行 | V-14 该租约名及其来源 | 租约名 + 设备身份（主机名主 + MAC 集合次） | 名称无来源时说明"该名不来自任何本地来源" |
| 10 | V-21 材料行 | V-22 该材料作为 CA/终结方的三元关系 | `mat-` + 指纹 | 材料尚未参与任何信任关系时说明"当前未被引用" |
| 11 | V-25 应用行 | V-27 该应用的运行代与引用计数 | 包身份（manifest digest + image digest） | 插件未由扩展包提供时说明"非扩展来源" |
| 12 | V-32 时间窗内的指标 | V-33 实时流的当前样本 | 观察点 + 计数单位 + 时间窗 | 两侧必须各自标注时间窗（DD-15）；跨域时必须**保留各自时间窗**，不得替换成对方的时间窗 |
| 13 | V-06 的"当前值" | V-32 同一指标的趋势 | 指标名 + 单位 + 统计口径 | 口径不同的两域必须并列标注，不得让两者都写"当前" |

**三条硬性要求**（否则这张表就是装饰）：

1. **锚点必须包含"足以唯一指认"的最小集合**——不是显示名，而是 §1.2 第 3 行的主键（含 revision 或指纹，若身份由它承担）。
2. **落点不得是列表或首页**（框架 §4.3）；确实无对应对象时，必须说明**是哪一类缺失**（B 独有 / 已过保留期 / 从未出现）。
3. **映射表必须可执行验证**：对表中每一行构造一个真实样本，双向切换，检查落点主键是否相等。仅声明不算通过。

---

## 参考文献

### 仓库内文档

| 文档 | 本文引用处 |
| --- | --- |
| [`design-framework.md`](./design-framework.md) | P-7（:132-138）、§4（:1067-1123）、F-8（:1384）、F-10（:1398）、T-2（:1423）、U-16（:1456）、S-4.3/4.4/4.9/4.10、S-5.1/5.3、S-9.1、S-10.1/10.2、S-11.1 |
| [`view-inventory.md`](./view-inventory.md) | V-05（:293）、V-06（:337）、V-09（:471）、V-10（:515）、V-13（:647）、V-14（:691）、V-16（:781）、V-18（:873）、V-19（:917）、V-21（:1005）、V-22（:1049）、V-25、V-27（:1269）、V-28（:1313）、V-29（:1357）、V-30（:1401）、V-31（:1445）、V-32（:1491）、V-33（:1535）；§四.4 共享数据四组（:1998）；§五 A/B 重叠（:2011-2080） |
| [`requirements-mined.md`](./requirements-mined.md) | R-110 – R-124（:829-932）、R-157/158（:1170-1177）、R-160（:1191）、R-162（:1205）、R-173（:1282）、R-175/R-177（:1304-1318） |
| [`information-architecture.md`](./information-architecture.md) | §2.3 六段（:125）、§3.1 切换（:138）、§3.2 能力关系（:144）、§3.3 两侧地址（:153-157）、§4 路由（:159-170）、§6 未决（:190） |
| [`visual-spec.md`](./visual-spec.md) | §3 状态色纪律（:78-84）、§3.1 两域强调色（:86-98）、§5 密度档（:119-131）、§6 组件（:133） |
| [`data-contract.md`](./data-contract.md) | R1 前缀（:20）、R2 最小字段集（:45）、R3 词表（:60）、跨页一致（:95） |
| [`design-gaps.md`](./design-gaps.md) | D5 两域未区分（:130-143）、域区分规格（:180-195） |
| [`declarative-model.md`](./declarative-model.md) | §9 对 UI 的影响（:91-105）、§11 类比断裂（:130） |
| [`webui-design-standards.md`](../research/webui-design-standards.md) | §4.2 双视图切换（:438-456）、§9.4 业界无先例（:778-785） |

### 业界来源（§2 逐条）

**Kubernetes**

- Kubernetes API Conventions（Condition 的 `Reason` / `Message` 分工、`True/False/Unknown`、不可计算通用摘要、"An API may represent a single entity in different ways for different clients"）— https://raw.githubusercontent.com/kubernetes/community/master/contributors/devel/sig-architecture/api-conventions.md
- Kubernetes API concepts（`kubectl get` 的默认表格输出；客户端可请求服务端 `Table` 以"delegating specific details of printing to the server"）— https://kubernetes.io/docs/reference/using-api/api-concepts/
- kubectl get（"Prints a table of the most important information"；`-o wide` / `custom-columns` 等呈现选项）— https://kubernetes.io/docs/reference/kubectl/generated/kubectl_get/
- kubectl describe（同一对象的散文式详述）— https://kubernetes.io/docs/reference/kubectl/generated/kubectl_describe/
- Gateway API GEP-1364（status 不一致、命名难懂、Reason 未解释；正/负极性问题）— https://gateway-api.sigs.k8s.io/geps/gep-1364/
- Kubernetes Objects（spec / status 分工）— https://kubernetes.io/docs/concepts/overview/working-with-objects/
- k9s（表格列表 + 单键切 YAML/describe；自定义列"Similar to `kubectl -o custom-columns`"）— https://github.com/derailed/k9s
- Kubernetes Dashboard 弃用声明（"deprecated and unmaintained"）— https://kubernetes.io/docs/tasks/access-application-cluster/web-ui-dashboard/

**数据库工具**

- pgAdmin ERD Tool（从数据库生成图 / 保存并重开图文件；可开多个副本页签）— https://www.pgadmin.org/docs/pgadmin4/latest/erd_tool.html
- pgAdmin Edit grid（无 OID/主键时"the displayed data is read only"：同一对象两视图能力不同）— https://www.pgadmin.org/docs/pgadmin4/latest/editgrid.html
- pgAdmin menu bar（`ERD For Database` / `ERD For Table`、View Data）— https://www.pgadmin.org/docs/pgadmin4/latest/menu_bar.html
- JetBrains DataGrip data editor（Table / Tree / Text / Transpose 四种视图模式；`Go to DDL`；`Record View`）— https://www.jetbrains.com/help/datagrip/table-editor.html
- JetBrains DataGrip DDL data source（"a virtual view of a database structure based on SQL files"：用类型标记权威性）— https://www.jetbrains.com/help/idea/ddl-data-sources.html
- JetBrains Database diagrams（表结构的关系图，从 Database 工具窗口生成）— https://www.jetbrains.com/help/idea/creating-diagrams.html

**网络设备**

- MikroTik RouterOS Configuration Management（CLI/WinBox/WebFig/API 的每次变更都记入 `/system/history`；`/undo` `/redo`）— https://manual.mikrotik.com/docs/getting-started/configuration-management
- RouterOS WinBox（"All WinBox interface functions mirror the console functions"）— https://manual.mikrotik.com/docs/management-tools/winbox/
- RouterOS WebFig（"an alternative to WinBox, offering a similar layout"）— https://manual.mikrotik.com/docs/management-tools/webfig/
- Cisco 配置文件管理（running-config vs startup-config 可以不同；注释不入 NVRAM，故 `show running-config` 里看不到注释）— https://www.cisco.com/c/en/us/td/docs/IIOT/switches/ie35xx/sw-config-guide/26-1-1/ie3500-262x-cg/managing_configuration_files.html （该页对自动抓取返回 403，引文取自可检索正文，引用前需人工复核）
- RFC 2863 §3.1.13（`down` 因 `ifAdminStatus` 不同而含义不同）— https://www.rfc-editor.org/rfc/rfc2863.txt
- RFC 8342 NMDA（`<intended>` / `<operational>`：意图与运行观测是两个并列的数据存储）— https://www.rfc-editor.org/rfc/rfc8342.html
- Junos commit / `commit confirmed`（候选配置与提交模型）— https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html

**云控制台**

- AWS IAM 控制台策略编辑（Visual / JSON 双向 toggle，"compare the views"）— https://docs.aws.amazon.com/IAM/latest/UserGuide/access_policies_create-console.html
- AWS IAM 策略排障 · Policy restructuring（"transforms it back to a human-readable format without changing permissions"；"you should not compare JSON policy documents as strings"）— https://docs.aws.amazon.com/IAM/latest/UserGuide/troubleshoot_policies.html
- AWS CloudFormation change sets（影响预览；"doesn't guarantee…"的诚实边界）— https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/using-cfn-updating-stacks-changesets.html
- AWS CloudFormation drift 检测（`Expected` / `Current` 并列，增/删/改三色）— https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/detect-drift-stack.html
- AWS Cloudscape collection preferences（`View as` 表格/卡片；不适用时不得出现该选项；偏好由应用持有）— https://cloudscape.design/components/collection-preferences/index.html.md
- AWS ARN（"uniquely identify AWS resources"：不可变身份贯穿所有视图）— https://docs.aws.amazon.com/IAM/latest/UserGuide/reference-arns.html
- AWS EC2 标签（`Name` 标签"doesn't have any semantic meaning"：显示名不是身份）— https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/Using_Tags.html
- AWS Resource Explorer（"Every search uses a view"：可见子集按 view 授权）— https://docs.aws.amazon.com/resource-explorer/latest/userguide/using-search.html

**IDE**

- IntelliJ IDEA Project tool window（Project / Packages / Scope 多视图，Alt+←/→ 切换）— https://www.jetbrains.com/help/idea/project-tool-window.html
- IntelliJ IDEA File structure（Structure 工具窗口：符号组织、可切换排序、点击导航到编辑器位置）— https://www.jetbrains.com/help/idea/structure-tool-window-file-structure-popup.html
- IntelliJ IDEA Decompiler（"The notification panel above the editor informs you that you are reading a decompiled file."）— https://www.jetbrains.com/help/idea/decompiler.html
- IntelliJ IDEA 源码结构与层级（Caller/Callee 两个 tab；单选跳转到源）— https://www.jetbrains.com/help/idea/viewing-structure-and-hierarchy-of-the-source-code.html

**可观测性**

- Grafana Explore（临时查询，不建面板）— https://grafana.com/docs/grafana/latest/explore/
- Grafana panel inspector（Data / Stats / JSON 多页签；可切 Formatted data）— https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/panel-inspector/
- Grafana NoData vs Error（两种失效模式分开）— https://grafana.com/docs/grafana/latest/alerting/fundamentals/alert-rule-evaluation/nodata-and-error-states/
- Jaeger frontend/UI configuration（`disableJsonView`；`traceIdDisplayLength` 默认 7 字符；timeline/summary/minimap 可折叠）— https://www.jaegertracing.io/docs/2.23/frontend-ui/
- Grafana 面板级时间范围覆盖（"Overrides the relative time range for individual panels"）— https://grafana.com/docs/grafana/latest/panels-visualizations/query-transform-data/
- Grafana 仪表板时区（用户/团队/组织 → 浏览器 → 面板覆盖）— https://grafana.com/docs/grafana/latest/visualizations/dashboards/build-dashboards/modify-dashboard-settings/
- Grafana Prometheus 数据源（步长/采样影响点数）— https://grafana.com/docs/grafana/latest/datasources/prometheus/configure/
- Prometheus expression browser（同一表达式"either in a table or graphed over time"）— https://prometheus.io/docs/visualization/browser/
- Prometheus 查询基础（陈旧序列不返回值）— https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md

**设计系统的切换器语义**

- Carbon content switcher（"alternate views of similar or related content"；层级低于 tabs）— https://carbondesignsystem.com/components/content-switcher/guidelines
- Carbon tabs（何时不该用 tabs：过滤同一内容、表示进度、需要对照）— https://carbondesignsystem.com/components/tabs/guidelines
- W3C WAI-ARIA APG Tabs pattern（`tablist`/`tab`/`tabpanel` 与 `aria-controls`）— https://www.w3.org/WAI/ARIA/apg/patterns/tabs/
- W3C WAI-ARIA APG Breadcrumb pattern（`nav` + `aria-label` + `aria-current="page"`）— https://www.w3.org/WAI/ARIA/apg/patterns/breadcrumb/

> **核实状态标注**：上列各条均有逐字引文并在正文括注。两条需保留保留意见：
>
> 1. **Jaeger**：已核实到 `disableJsonView`、`traceIdDisplayLength`、timeline/summary/minimap 折叠参数（[frontend-ui](https://www.jaegertracing.io/docs/2.23/frontend-ui/)），即"时间轴 vs JSON"两种呈现与"身份可截断"两件事有据。**未**核实到"span 列表视图"与"瀑布图"的逐字描述，故正文未就这两者使用引号。
> 2. **"用户因两视图不一致而误判"的一手事故复盘**：未找到厂商或权威机构文档；只核实到**机制链**（§2.6 的成因链）。因此 §2.7 的失败模式按"机制可复现"而非"事故已统计"陈述，不给出发生率。


### 已标注保留意见的两条

| 事项 | 状态 | 处理 |
| --- | --- | --- |
| Huawei VRP 的 `display current-configuration` / `display saved-configuration` 命令语义 | `[未验证]`（官方页面对抓取返回 403，仅从可检索摘录核对） | 本文**完全未引用**华为（正文与参考文献均无此条），故不影响任何论断；如需引用请人工复核官方文档。Cisco 与 RFC 8342 已独立支撑同一结论 |
| "用户因两视图不一致而误判"的一手事故复盘 | 未找到厂商/权威机构文档 | 本文只陈述**可复现的机制链**（§2.6 五类成因），不给出发生率，不引用个案 |
| Cisco 两处引文（`startup-config` 与 `running-config` 可不同；注释不入 NVRAM） | 页面可访问但**对自动抓取返回 403**，引文取自官方文档的可检索正文 | 正文已加注，引用前需人工复核。**不影响论断**：RFC 8342 的 `<intended>` / `<operational>` 独立支撑同一结论 |
| iOS "业界没有两套 IA" | `[调研结论]`，非文档断言 | §2.8 已写明"据本次调研范围"，不作为行业事实引用 |

### 本文提出的设计抽象

按 [`README.md`](./README.md) 的贡献约定，以下概念是本文提出、文档中没有对应术语的，不得反向写成产品术语：

1. **「五个槽位」**（取值 / 词 / 身份 / 集合 / 形式）——本文用来把"一致性"与"呈现"解耦的操作化切分。文档只有"同一数据源""状态词表"的说法，没有这个分解。
2. **「身份地址 vs 域内入口地址」**——本文为解决 P-7 与 IA §3.3 的矛盾而引入的区分。文档两处各说一半，没有这个术语。
3. **「语义编码 vs 语境编码」**——本文把 `visual-spec.md` §3.1 的既有区分（状态色不分域 / 强调色分域）升为通则所用的名字。
4. **「差异预算只能花在组合层」**（§1.5）——本文的推导，理由见该节。
5. **DD-1 – DD-15 与 SW-1 – SW-5**——本文提出的规则编号，不在框架的 S-/P- 体系内。
6. **「深度映射表」**（SW-1）——推导；文档只要求"保持对象上下文"，没有为深度不同的两域定义映射。
7. **分域对 F-8 的第五条修法**（本文 §4.2 的 DD-7 注）——推导，不替代对 F-8 的裁定。
8. **「呈现元数据」必须随呈现暴露**（DD-15）——本文把 §2.6 的成因链（查询、时间窗、时区、聚合/单位、步长）统一命名为"呈现元数据"，并要求它与呈现同处可见。文档没有这个概念；S-4.10 只管"有效值可归因到层与修订"，不覆盖"统计口径"。
9. **「当前对象锚点」作为跨域切换的必要条件**（§2.8 末段、SW-1）——本文从先例四类形态归纳出的判据；文档只要求"保持对象上下文"，没有把它作为**呈现分域的准入条件**。
10. **「呈现层自证身份」**（§2.5 的反编译横幅、DD-10 ①）——本文从 IDE 先例归纳：用户必须随时知道自己在看哪一种呈现。文档有"模式指示器"（R-162），但没有把"每种呈现都要自证"作为通则。
