# 覆盖裁决：把 ADR-005 的覆盖判据做成一个可评审的深 module

状态：**exploratory 设计提案（proposed）**。本文深化 [ADR-005](./adr/0005-references-as-requirements-not-templates.md)（该 ADR 自身 frontmatter 为 `status: accepted`，见 [ADR-005:2](./adr/0005-references-as-requirements-not-templates.md#L2)），不新增 ADR、不替换 ADR-005、也不表示产品实现路线已经定版。**本文不实现 Loimi**：没有产品代码、没有启动实现，任何“待执行设计合同”都不被写成已通过。

范围：只写本文件与 [根术语表](../GLOSSARY.md)（本轮覆盖“覆盖用语”一节：[需求库、覆盖目标、覆盖判据、覆盖声明、覆盖义务、覆盖裁决、差分事实、版本推进、有机结合、目标豁免](../GLOSSARY.md#覆盖用语)）。不修改 ADR、[需求](./requirements.md)、[模型关系](./model-map.md)、[能力矩阵](./capability-matrix.md)、[验收合同](./acceptance.md)、研究文档、`.scratch/` 原型或任何源码。引用一律按路径与行号指向既有材料。

---

## 0. 状态、证据边界与非目标

### 0.1 三种标记与两套既有标记

| 标记 | 含义 | 判定方式 |
| --- | --- | --- |
| **O 观察** | 可直接在仓库文件、行号或原型运行输出中核对的事实 | 给路径与行号，或给可重跑命令 |
| **I 推断** | 由观察推出、但未被独立证实或仍需判断的结论 | 写出依据的观察与不确定点 |
| **D 设计决定** | 本文提出的 interface、规则或流程 | 可被评审否决，不因写入本文而生效 |

仓库已有两套证据标记：[研究文档](./research/adr-005-primary-source-evidence.md#L3) 的 **F/D/U**（一手条款/设计影响/未验证）与[能力矩阵](./capability-matrix.md#L5) 的 **S/I/D/U/N/W**（源码读/入口定位/文档声明/未闭合/不支持/报文实测）。它们是不同轴，引用时必须写明用哪套（见 §11 第 8 项）。本文的 O/I/D 与二者不通用。

### 0.2 五条证据边界（本文的硬约束）

1. **过程机械检查不等于覆盖正确。** 一个 module 可以断言“每条目标都有声明、类别可准入、行为记录齐全、证据缺口不关闭条目、路径五要素齐全”，却无法判断“这条声明是真的”。原型自己把这个边界写成七条不可机械检查项（[demo README:73-95](../.scratch/adr-005-coverage-demo/README.md#L73-L95)），其结论也明确写着“它不能校验覆盖声明为真”（[RESULT:111-117](../.scratch/adr-005-coverage-demo/RESULT.md#L111-L117)）。
2. **独立审查锚点不等于审查真实。** 能核对的只有“存在一个与作者不同名字的当事方，为这份内容署名”；不能核对审查是否发生、审查者是否称职、是否读过差异（[README:78-81](../.scratch/adr-005-coverage-demo/README.md#L78-L81)）。
3. **U 不等于目标豁免。** 证据级别 U 与未决项都只影响证据轴，既不缩小分母，也不构成已验证覆盖（[需求:46](./requirements.md#L46)、[矩阵:176](./capability-matrix.md#L176)）。
4. **没有 `released`，没有 `granted`。** 报告只有四节；是否据此发布是下游政策，不是本 module 的输出（[README:11-15](../.scratch/adr-005-coverage-demo/README.md#L11-L15)、[:29-43](../.scratch/adr-005-coverage-demo/README.md#L29-L43)）。
5. **历史真实性无法由纯函数证明。** 即使 module 自己从两份快照派生差异，它也只能证明“这两份输入之间差了什么”。两份输入是否就是真实历史、是否漏掉了某个从未被写进任何快照的版本、作者是否在提交快照前就已删改过内容——都不在纯函数的证明能力内。派生只消除“调用者口径”这一个漏洞，不消除历史本身的不可核对性（§5.5）。

### 0.3 非目标

| 不做 | 理由 |
| --- | --- |
| 实现 Loimi 的任何运行时功能（DHCP/DNS/TFTP/裁决服务） | 本阶段只产出设计；[需求:3](./requirements.md#L3) 与 [ROADMAP:3](../ROADMAP.md#L3) 均为设计阶段 |
| 新建能力 ID 或重编号既有验收 | [ADR-005:15](./adr/0005-references-as-requirements-not-templates.md#L15)；能力 ID 只在新增需求时追加（[审计:195](./documentation-audit.md#L195)） |
| 判定某条覆盖声明为真、判定作者诚实、判定发布 | 见 §0.2 第 1、2、5 条 |
| 充当验收合同的替代品 | [验收:188](./acceptance.md#L188)：标注 W 的只是参考实现在该构建上的行为，不是 Loimi 已实现 |
| 引入运行时全局状态、全局 Client/Session/Policy/Generation | [ADR-005:13](./adr/0005-references-as-requirements-not-templates.md#L13)、[模型关系:114](./model-map.md#L114) |
| 用 flag/配置项数量或“参考如此”充当覆盖证据 | [需求:66](./requirements.md#L66)、[:50](./requirements.md#L50) |
| 代替用户回答范围问题 | §13.1 全部保持未决；本文只把选择写成可判定的问法 |

### 0.4 本版相对上一版的修订

非作者审查（task-14）发现三处 seam 级缺陷，本版逐项改结构而非补免责声明：

| 编号 | 缺陷 | 本版改法 | 落点 |
| --- | --- | --- | --- |
| B1 | 变更被当作调用者提供的输入：module 直接读快照自带的 `transition`（[core.py:368](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L368)），于是“删条目 + 重算摘要 + 空 diff”可躲过变更审查 | **改 seam**：输入两份真实快照（或显式 `Genesis`），module 自己派生差异并入报告；调用者没有任何 diff 槽 | §2.1、§5.3、§5.4、§6.1 |
| B2 | 行为兑现靠布尔自述：`keeps_compat_mode: bool`（[model.py:568](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L568)）能让一条声明额外兑现 `compat_mode_default_off`（[core.py:111](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L111)），无默认关闭证据 | **改证据形状**：用结构化 `BehaviorFulfillment` 记录替代布尔与“声明交付”，兼容模式必须绑定四要素 | §4 |
| H1 | `intent`、观察面、期望结果只是散文字段，缺失仍可闭合 | **改必需性**：三者（外加 scenario）成为结构必需输入，缺失产生具名义务并使条目保持 open | §4.6、§6.5 |
| M1–M4 / L1 | 迁移未先隔离修正；`requirements:58`/`acceptance:153` 的保留 option 旧口径未登记；TFTP 的 U 边界错误；option 82 诊断被写成强制 | 逐项修正 | §8.2、§8.5、§10、§11 |
| H1（task-16） | 快照没有 `author`，自审检查没有比较基准 | 快照元数据加入作者；普通推进与 `Genesis` 都用于自审检查 | §2.1、§5.4 |
| H2（task-16） | 用户确认是无范围布尔，可泛化重放到后续版本 | 决定绑定三方摘要 + 精确变更集合 + `decision_id`；新增对应义务（task-18 进一步提取为独立 `TransitionDecision`） | §5.4 |
| H3（task-16） | 派生只比 key/kind/paths，`statement`、锚点与基线变化不可见 | 派生覆盖完整目标定义并规范化；新增强制审查与保守缩分母判定 | §5.3 |
| H4（task-16） | 合并/去重规则不完整（`category`/`intent`/`compat_binding`/`scenario` 无规则） | 逐字段规则表 + 分组键扩到 scenario + `behavior_key`×`category` 交叉约束 | §4.2、§4.3 |
| H5（task-16） | 缩项无法用 `BehaviorFulfillment` 构造 | `Claims` 改为显式 sum type，缩项独立形状并豁免行为字段 | §4.7 |
| M1/M2/L1（task-16） | option 82 示例混写观察面；迁移两处重复拆分；GLOSSARY 用“类别变化” | 逐项修正 | §8.2、§10、[GLOSSARY](../GLOSSARY.md#覆盖用语) |
| H1（task-18） | 快照只有 `behavior_keys`（键名集合），无法表达“一个键需要几个场景”，负例场景可被省略 | 改为 `required_behaviors` 四元单位列表；闭合按**每个单位**检查；纳入规范化摘要与派生 | §5.1、§4.4、§5.3 |
| H2（task-18） | 用户决定挂在 `ScopeReductionClaim` 之下，导致 statement/锚点/基线/必需行为/路径等非缩项变化无法被授权 | 决定提取为独立 `TransitionDecision`；只有实际删除才另需缩项记录 | §5.4、§4.7 |
| M1（task-18） | `observable_surface` 只在冲突规则里出现，不在分组键内 | 分组键定为五元，含 `surface` | §4.2 |
| M2（task-18） | 承诺“检测 `decision_id` 在另一次变更中被重用”，纯函数做不到 | 删该承诺与对应 code；只保留当前输入内唯一性；跨历史唯一性列为外部登记册限制 | §5.4、§5.5 |

---

## 1. 问题与完整正常路径

### 1.1 问题

[需求:44](./requirements.md#L44) 把“已替代某参考”定义为：对该参考承担的每一项可观察能力与规范角色，存在具名 Loimi owner，其正常服务行为与适用规范一致，且显式策略/兼容差异已登记。这个定义可判定，但**没有说明谁来判定、依据什么输入、结论长什么样**。缺少这一层时，同一份材料会在三种读法之间漂移：当成 flag 清单、当成源码差异表、当成验收结果。三者都不是覆盖判据。

本文要补的正是这一层：一个**设计期**的深 module，输入是版本化的覆盖目标与逐项兑现记录，输出逐条覆盖义务；能否据以发布由下游政策回答。

### 1.2 完整正常路径

| 步 | 动作 | 输入 | 失败时会发生什么（不得静默） |
| --- | --- | --- | --- |
| 1 | 提交版本：给出当前快照与上一版快照，或显式声明本次为 `Genesis`；两份快照都要有 `author` | 已确认目标、能力矩阵固定 ID、验收条目、组合路径 | 既无前版又未声明 `Genesis` → `TRANSITION_PREVIOUS_MISSING`；`Genesis` 无基线审查 → `GENESIS_REVIEW_MISSING`；缺 `author` → `AUTHOR_MISSING`（§2.1、§5.3） |
| 2 | 快照自检：revision、author、参考 SHA、固定 key 条目、statement、kind、**`required_behaviors`（四元单位列表）**、必需路径、来源锚点、规范化内容摘要 | 快照内容 | 摘要缺失或不符 → `DIGEST_MISMATCH`；`required_behaviors` 内四元重复 → `REQUIRED_BEHAVIOR_DUPLICATED`（§5.1） |
| 3 | 派生变更：module 对两份快照的**规范化完整定义**逐项比较，得出全部差异类别，写入报告 | 两份快照 | 调用者无 diff 可提交；任何潜在缩分母类别都按缩分母处理，需审查与确认（§5.3、§5.4） |
| 4 | 审查绑定：独立审查署名覆盖前后两份摘要、派生差异摘要，且与 `current.author` 不同名 | `TransitionEvidence` | 缺审查 → `TRANSITION_UNREVIEWED`；自审 → `TRANSITION_SELF_REVIEWED`；覆盖不匹配 → `TRANSITION_ATTESTATION_MISMATCH` |
| 5 | 逐条声明：按 sum type 提交 `BehaviorFulfillment`（含 scenario）或 `ScopeReductionClaim` | `Claims` | 结构性字段缺失 → `INTENT_MISSING`/`OBSERVABLE_SURFACE_MISSING`/`EXPECTED_RESULT_MISSING`/`SCENARIO_MISSING`，条目保持 open（§4.6） |
| 6 | 类别准入：声明的 category（或 unchanged）必须在该条目 kind 允许的集合内 | 快照记录的 kind | 越界 → `CATEGORY_CONTRADICTS_REQUIREMENT`，不进入证据审查 |
| 7 | 分组处理：同一 `(key, behavior_key, mode, scenario, surface)` 的多条记录按 §4.2 去重/合并/判冲突；不同 scenario 或不同 surface 是互补单位 | 记录集合 | 冲突 → `CONFLICTING_BEHAVIOR_RECORDS`，不闭合；合并保留所有证据缺口（§4.2） |
| 8 | 交叉约束：`category` 与 `behavior_key` 必须相容（兼容键只能由显式兼容产出） | 两字段 | 不相容 → `BEHAVIOR_CATEGORY_MISMATCH`（§4.3） |
| 9 | 证据缺口：level=U、活动 unknowns、锚点漂移都不得关闭条目；合并后取最坏 | 记录内证据 | `EVIDENCE_GAP_NO_DISCHARGE`，证据轴记为 unverified/conflicted |
| 10 | 类别自身义务：四类差异各自的举证要求（[需求:56-61](./requirements.md#L56-L61)） | 证据内容 | 缺条款/缺参考位置/缺可观察差异/缺理由 → 对应义务 |
| 11 | 兼容绑定：`compat_mode_default_off` 记录必须同时给出适用范围、默认关闭证据、影响、恢复 | 记录的兼容字段 | 缺任一项 → `COMPAT_BINDING_INCOMPLETE`；孤立布尔不被接受（§4.5） |
| 12 | 行为覆盖：条目声明的**每个 `required_behavior` 单位**都要有四元匹配的记录（不是“每个键至少一条”）；compat 记录不能顶替 compliant 键 | `required_behaviors` 单位集合 | 任一单位无匹配记录 → `BEHAVIOR_RECORD_MISSING`（含未满足四元）；兼容顶替 → `COMPAT_CANNOT_DISCHARGE_DEVIATION` |
| 13 | 决定：保守变化（含潜在缩分母）需一条覆盖本次派生的 `TransitionDecision`；仅当条目被**实际删除**时，另需每个被删条目各一条 `ScopeReductionClaim` 且其 `decision_id` 引用覆盖该删除的决定 | `TransitionEvidence` | 无决定 → `TRANSITION_UNCONFIRMED_SHRINK`；范围不符 → `CONFIRMATION_SCOPE_MISMATCH`；引用不存在的 `decision_id` → `CONFIRMATION_DECISION_UNKNOWN`；被删条目缺缩项或范围不符 → `SCOPE_REDUCTION_UNAUTHORIZED`（§4.7、§5.4） |
| 14 | 组合：快照要求的每条组合路径都必须提交且五要素齐全 | 路径集合 | 缺路径 → `COMBINATION_PATH_MISSING`；缺要素 → `COMBINATION_PATH_INCOMPLETE`（subject=路径名） |
| 15 | 出报告：CorpusReport / Scope / Evidence / Composition 四节，义务各归其一且不重复 | 上述全部 | 空义务不是“覆盖正确”，只表示“本轮没有可机械指出的缺口” |
| 16 | 下游政策解释报告 | 人/流程 | 本 module 不回答“可否发布” |

### 1.3 生产者、消费者与返回值承诺

| 角色 | 承诺 | 不承诺 |
| --- | --- | --- |
| 生产者：快照维护者 | 提供可定位的 revision、参考基线、条目 kind 与 **`required_behaviors` 单位列表**、必需路径、来源锚点、内容摘要 | 不保证分母完整（省略的条目对报告不可见） |
| 生产者：版本提交者 | 提交两份真实快照，或显式声明 `Genesis` | **不得**提交任何 diff、变更说明或“本次未删除”的断言；这些不被接受（§2.1） |
| 生产者：兑现记录作者 | 每条记录给出类型化字段（§4.1） | 不得用布尔、散文字段或“已交付”措辞代替结构化记录 |
| 生产者：独立审查方 | 为一次版本变更署名，覆盖前后摘要与派生差异 | 报告不证明审查真实发生（§0.2 第 2 条） |
| 生产者：用户/决定方 | 为一次版本推进给出 `TransitionDecision`；为被删条目给出缩项记录 | 决定与缩项不是同一件事；决定不追认未经审查的变更，也不代替审查 |
| 消费者：设计评审 | 按 subject 定位每条未闭合条件，逐条反驳或补齐 | 报告不替评审做判断 |
| 消费者：迁移与实施计划 | 得到具名工作清单（条目 + 义务 code + subject） | 清单不构成实现顺序或工作量承诺 |
| 消费者：验收计划 | 由记录的 `observable_surface` 决定该行为的验收钩（§7.3） | 不把验收条目算作已通过 |
| 返回值 | 纯函数结果：同一组输入恒得同一报告；不读写环境、时钟、网络、持久化 | 不返回发布判定；不返回“覆盖完成”；不证明历史真实 |

“纯”不等于“无副作用地安全”：它只保证可复算。原型里增量 adapter 是唯一持有可变状态的东西（[engine_a.py:37-46](../.scratch/adr-005-coverage-demo/coverage_demo/engine_a.py#L37-L46)），本文把它降为外部编写适配器（§2.4）。

---

## 2. 深 module 设计

### 2.1 单入口 interface

**D。**

```
adjudicate(
    CorpusVersion {                       # 版本对，不是“当前 + 调用者给的变更”
        current:  CorpusSnapshot,         # 元数据含 author（版本提交者）
        previous: CorpusSnapshot | Genesis,
    },
    Claims,                               # BehaviorFulfillment | ScopeReductionClaim（§4、§4.7）
    CompositionPaths,                     # 已提交的组合路径（五要素）
    TransitionEvidence,                   # 只含审查与确认，不含 diff
) -> AdjudicationReport                   # CorpusReport / Scope / Evidence / Composition
```

四个输入各自的类型与**拒绝接受的形状**：

| 输入 | 含什么 | 明确没有 | 理由 |
| --- | --- | --- | --- |
| `CorpusVersion` | `current`：revision、**author（版本提交者）**、参考 SHA、条目（key/kind/statement/**`required_behaviors` 四元单位列表**）、必需路径、来源锚点、内容摘要；`previous`：同形的上一版（含其 author），或显式 `Genesis` | **没有 diff 槽、没有“变更说明”槽**；条目不能只给键名而不给场景/表面 | 差异必须是两份真实快照的函数（§5.3）；只给键名会让“少一个场景”不可见（§5.1） |
| `Claims` | 显式 sum type：`BehaviorFulfillment`（§4.1）**或** `ScopeReductionClaim`（§4.7）；两类不得混用一条记录；**缩项记录不承载版本决定** | 没有“是否已交付”的布尔；没有可携带兼容兑现的缩项记录 | 布尔无法承载模式、观察面与期望结果（§4.8）；缩项与兑现是不同形状（§4.7） |
| `CompositionPaths` | 每条路径的名称与五要素（生产者/消费者/交付含义/失败传播/结果合并） | 没有“是否已实现”的布尔 | 缺要素必须可定位到具体要素（§7.1） |
| `TransitionEvidence` | 独立审查署名（评审方、覆盖的前摘要、后摘要、派生差异摘要）、`TransitionDecision`（绑定三方摘要与精确变更集合，独立于缩项） | **没有差异内容**；没有可替代审查的“作者说明”；没有可泛化重放的 `granted`；没有跨历史的唯一性声明 | 审查只对“已派生的差异”作证，不能反过来定义差异（§5.4） |

**`author` 是快照元数据，不是可选说明。** 每份快照都记录其**版本提交者（author）**；普通推进里 `current.author` 与 `previous.author` 分别记录，`Genesis` 也要有 `author`。用途只有一个：`author` 是**自审检查**的比较基准——审查署名者与本次提交的 `author` 同名即 `TRANSITION_SELF_REVIEWED`，与上一版 `author` 同名不构成问题（换人推进是正常的）。**`author` 缺失 → `AUTHOR_MISSING`**：没有它就无法做自审检查，因此该版本不能进入审查判定。

**不同名字只是必要条件，不是独立性证明**：`author` 与 `reviewer` 名字不同，只说明两者被声明为不同当事方（§5.5 第 2 条）。同一人用两个署名、或审查者未实际阅读，都不在本 module 的判定能力内。

`Genesis` 是**独立构造**，不是“previous 为空”：

- `previous = Genesis` 表示“本版是第一版，没有更早快照”。它要求一条**基线审查**：某位与 `current.author` 不同名的当事方为当前摘要署名，确认“这就是起点”；缺它 → `GENESIS_REVIEW_MISSING`。
- `previous` 缺失而**未**声明 `Genesis`（例如字段为空、被省略）→ `TRANSITION_PREVIOUS_MISSING`。二者不可互相顶替：把“忘了给前版”写成 `Genesis` 会跳过差异审查。
- `Genesis` 没有可缩的分母，因此不要求用户缩项确认；但它仍要求 `author` 与基线审查。

**O。** 原型把变更放在快照内部（`CorpusSnapshot.transition`，[model.py:517](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L517)），签名只有三个输入加一个可选“设计意图”（[core.py:300-305](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L300-L305)），而 `CorpusReport` 直接取用该字段（[core.py:368](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L368)）。**O（缺陷复现）。** 由于 `CorpusTransition` 的差异字段全部有默认空值（[model.py:702-711](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L702-L711)），调用者可以构造一个只有版本名、删除全部条目、重算摘要、差异字段留空的快照：实测这条路径除既有的缩项义务外不产生任何变更义务，即“删条目 + 重算摘要 + 空 diff”可躲过审查。**I。** 原型自带 `diff_snapshots`（[model.py:749-769](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L749-L769)）并且 v2 fixture 确实用它（[fixtures.py:959-969](../.scratch/adr-005-coverage-demo/coverage_demo/fixtures.py#L959-L969)），所以缺陷不在“不会算”，而在“算不算由调用者决定”。**D。** 本文把 diff 从输入中彻底移除：调用者无法选择不派生。

### 2.2 interface 背后隐藏的复杂度

implementation 至少要吸收下列全部判断，调用者才只需要“交四样东西”：

1. 条目 kind 到可准入类别（或 `unchanged`）的映射（[model.py:454-465](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L454-L465)）；
2. 四类差异各自的举证规则，“无差异”这一非差异声明的单独规则（[rules.py](../.scratch/adr-005-coverage-demo/coverage_demo/rules.py)）；
3. 证据缺口的三类来源（U、unknowns、锚点漂移）与“任何类别都必须检查”，以及合并后“取最坏”的规则（[core.py:67-77](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L67-L77)、§4.2）；
4. 行为键的交付矩阵、兼容捷径的拒绝、**按 `(requirement_key, behavior_key, mode, scenario, observable_surface)` 的分组、去重、保守合并与冲突判定**（§4.2）；
5. `behavior_key` × `category` 的交叉约束（兼容键只能由显式兼容产出，§4.3）；
6. **结构必需字段的检查**（intent / scenario / observable_surface / expected_result）与缺失义务（§4.6）；
7. 两种 `Claims` 形状的分派与缩项对行为字段的豁免（§4.7）；
8. 兼容模式四要素绑定与其可检查性（§4.5）；
9. 缩项的唯一通道与授权非传递性（[model.py:539-548](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L539-L548)、[core.py:196-239](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L196-L239)）；
10. 组合路径五要素与必需路径集合（[model.py:396-414](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L396-L414)）；
11. **两份快照的规范化与完整字段差异派生**（含 `required_behaviors` 单位集合）、`Genesis` 与缺失前版的区分、保守缩分母判定、审查署名对三方摘要的绑定、`TransitionDecision` 的范围与版本校验，以及“只有被删条目才要求缩项记录”的分派（§5.3–§5.4）；
12. 义务的具名与去重：每个义务带 `(code, subject)`，否则报告只能计数、不能定位（[README:112-115](../.scratch/adr-005-coverage-demo/README.md#L112-L115) 的 F4）。

### 2.3 seam 放在哪里

**D。** seam 只有一处：`adjudicate` 的四个输入与其报告。理由：

- 放在**调用者**（每个模型自己判自己的差异、自己判自己是否兑现）→ 规则在 N 处复制，判定不可比；这正是“参考如此”和“已交付”能存活的原因。
- 放在**报告消费者**（先算指标、下游自己解释）→ 判断逻辑后移且不可审计；[需求:44](./requirements.md#L44) 的“具名 owner + 已登记差异”没有落点。
- 放在**运行时**（一个覆盖统计服务）→ 引入全局状态与运行期依赖，违反 §0.3 的约束，并把设计问题伪装成可观测性问题。

**为什么差异必须由 module 派生而不是“另一输入”。** 审查看起来像“另一个独立输入”，但不能让它承担定义差异的职责：审查方核对的正是“这份差异是否被正确理解”，如果差异本身由同一方提供，核对对象与核对依据就合一了。**D。** 因此 `TransitionEvidence` 只对**已派生**的差异作证（§5.4）。

**删除测试。** 删掉这个 module，复杂度不会消失：它会回到每个模型各维护一张“参考差异表 + 证据级别 + 路径闭合”清单，且**没有一个对象能回答“这份快照比上一版少了什么、谁批准了”**。所以它不是 pass-through。

**depth / leverage / locality。**

- depth：一个函数 + 一套数据词表，换掉十类判断与两类授权检查（§2.2）。
- leverage：同一份结论服务设计评审、迁移清单、验收钩选择与后续实现分工，N 个消费者共用一次判断。
- locality：规则改动集中在一处；修复一条规则不会要求改 N 份清单（对比 [模型关系:114](./model-map.md#L114) 对“只经声明 interface”的要求）。

### 2.4 增量编写只是外部 adapter

**D。** 允许存在一个“按条提交、即时返回单条结论”的编写适配器（原型的 `submit/result/coverage`，[engine_a.py:37-139](../.scratch/adr-005-coverage-demo/coverage_demo/engine_a.py#L37-L139)），但它：

1. 位于核心**之外**，是 adapter，不是第二个 interface；
2. 只服务编写体验（即时反馈、草稿校验），其结论是**建议**；
3. **不得**替调用者缓存或推断版本差异：它只能在内存里保存草稿记录，最终结果必须带上两份真实快照重交核心，否则“差异派生”“必需集合”“变更审查”都无法成立。原型自己写明增量 adapter 没有路径闭合、不等价于核心（[README:93-95](../.scratch/adr-005-coverage-demo/README.md#L93-L95)）。

**不引入运行时全局状态**：核心无单例、无缓存、无环境读取；adapter 的状态属于编辑器，不属于产品运行时。

### 2.5 返回值承诺与义务归属

**D。** 报告固定四节，每节的义务集合互不重叠：

| 节 | 含什么 | 该节的义务 |
| --- | --- | --- |
| `CorpusReport` | **快照事实**（版本、`author`、声明摘要、规范化计算摘要、来源锚点、参考 SHA）＋**派生变更**（全部差异类别与派生差异摘要）＋**义务** | `DIGEST_MISMATCH`、`AUTHOR_MISSING`、`TRANSITION_PREVIOUS_MISSING`、`GENESIS_REVIEW_MISSING`、`TRANSITION_UNREVIEWED`、`TRANSITION_SELF_REVIEWED`、`TRANSITION_ATTESTATION_MISMATCH`、`TRANSITION_UNCONFIRMED_SHRINK`、`CONFIRMATION_SCOPE_MISMATCH`、`CONFIRMATION_DECISION_UNKNOWN`、`CONFIRMATION_DECISION_DUPLICATED` |
| `Scope` | 分母、已缩项、open 条目、open 路径 | 条目级义务：结构必需字段缺失（含 scenario）、类别越界、类别×行为键不相容、证据缺口、类别举证不足、行为记录缺失/冲突、兼容绑定不全、缩项未授权或携带行为 |
| `Evidence` | 每个条目的观察状态（unverified / source_only / wire_observed / conflicted） | 只报状态，不产生闭合义务；其闭合效果体现为 `Scope` 中的 `EVIDENCE_GAP_NO_DISCHARGE` |
| `Composition` | 必需路径、已提交、open 路径、缺要素路径 | `COMBINATION_PATH_MISSING`、`COMBINATION_PATH_INCOMPLETE` |

`all_obligations()` 是四者的并集且**不重复**：每条义务只归一节（code 集合两两不交），因此“某个缺口没被任何一节报出”是可判定的结构错误。§6.5 给出完整的 code 表。

- 四节**互不推导**：组合闭合不推出 scope 闭合，scope 闭合不推出证据已验证（[README:41-43](../.scratch/adr-005-coverage-demo/README.md#L41-L43)；原型实测 `composition closed=True` 而 `evidence runtime_verified=False`，[RESULT:20-31](../.scratch/adr-005-coverage-demo/RESULT.md#L20-L31)）。
- 义务**不聚合为单一布尔**；调用者要按节读取。
- 空义务只表示“本轮没有可机械指出的缺口”，不表示覆盖正确（§0.2 第 1 条）。

---

## 3. 声明轴：category 与 intent

### 3.1 无差异与四类差异分层

**D。** 差异轴固定为五层，其中只有后四层是“差异类别”：

| 层 | 含义 | 举证要求 | 归属 |
| --- | --- | --- | --- |
| **无差异（unchanged）** | 参考行为与 Loimi 目标行为一致，不需要登记差异 | 须核对规范无冲突；仍留在分母，不得用来抵消其他条目 | 条目 kind = 合规基线 |
| 规范修正 | 参考偏离条款，Loimi 按条款 | 条款 + 参考源码位置 + 修正后的可观察差异（[需求:58](./requirements.md#L58)） | kind = 规范偏离 |
| 显式兼容选项 | 保留参考行为但默认关闭 | 适用范围、默认关闭、启用后的可观察影响与恢复（[需求:59](./requirements.md#L59)） | kind = 规范偏离或新增能力 |
| 新增语义 | 参考无结构化实现，Loimi 提供 | 证明非重复：参考只能手工拼装（[需求:60](./requirements.md#L60)） | kind = 新增能力 |
| 明确不支持 | 把可观察能力移出目标 | 理由落在可观察事实 + 用户确认（[需求:61](./requirements.md#L61)、[矩阵:159-162](./capability-matrix.md#L159-L162)） | kind = 缩项候选 |

无差异**不是**第五类差异，而是“此处没有差异需要登记”的断言。混用会直接削弱判据：一个条目只要被标成无差异，就不该同时被别的条目借去“证明参考已覆盖”。

**D。** `unchanged` 在数据上是 `category` 的替代取值（记录里二选一，不得同时给），不是第五个 category 常量；这样“是否有差异”与“差异属于哪类”不会被两个字段同时表达而互相矛盾。

### 3.2 推断没有授权

**D。** 类别与意图都由调用者声明，模块只做准入与举证检查。理由不是“更严格”，而是**可追责**：推断没有出处，事后无法区分“猜对”和“声明”。

**O。** 原型保留了一个建议器：`suggest_category` 返回 `Suggestion(category, inferred=True, authorizes=False)`，核心不读它（[inference.py:20-26](../.scratch/adr-005-coverage-demo/coverage_demo/inference.py#L20-L26)、[:29-56](../.scratch/adr-005-coverage-demo/coverage_demo/inference.py#L29-L56)）。**O。** 被否决的 B 设计则允许按证据形状推断并当作类别使用（[engine_b.py:48-63](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L48-L63)），其交付物还带 `granted` 字段（[engine_b.py:69](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L69)、[:282](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L282)）。**I。** B 的失败不是“猜得不准”，而是报告没有位置记录“调用者说 X、模块说 Y”，因此错猜与正确声明读数相同。

### 3.3 旧词表不得静默映射

仓库同时存在四套相关词表：

| 词表 | 位置 | 状态 |
| --- | --- | --- |
| 四类差异（规范修正/显式兼容选项/新增语义/明确不支持） | [需求:56-61](./requirements.md#L56-L61)、[ADR-005:9](./adr/0005-references-as-requirements-not-templates.md#L9) | 判据轴，本文沿用 |
| 五值取用判据（照搬语义/规范修正/显式兼容选项/新增语义/明确不支持） | [DHCP 总账:27-37](./research/dnsmasq-dhcp-surface.md#L27-L37) | leaf 记录轴；其中“照搬语义”须同时满足规范无冲突才可记为本文“无差异”，且**不能**当作差异类别 |
| 旧四值（照搬/需转换/有意差异/不支持） | 已被明确收紧（[DHCP 总账:37](./research/dnsmasq-dhcp-surface.md#L37)） | 退役，不得复活 |
| 导入分类（可表达/需转换/无法表达/参考默认已知但产品默认另决） | [DNS 设计:223-230](./models/dns/design.md#L223-L230) | 配置导入轴，与差异轴正交 |

**D。** 禁止静默映射：`照搬语义` 只能在其同时满足“规范无冲突”时记为“无差异”；`需转换` 是导入动作，不是差异类别；`有意差异` 必须落到四类之一才能登记。任何把“需转换/有意差异”直接塞进类别字段的材料，都按未登记差异处理（[ADR-005:15](./adr/0005-references-as-requirements-not-templates.md#L15)：未落入四类的行为差异视为覆盖缺口）。

---

## 4. 行为兑现记录（BehaviorFulfillment）

**D。** 用一条结构化记录表达“某条目在某模式下有一条可观察行为已兑现”，取代布尔字段与“声明交付”。这是 B2 的修复。

### 4.1 记录形状

| 字段 | 必填 | 作用 | 缺失时 |
| --- | --- | --- | --- |
| `requirement_key` | 是 | 指向快照中的固定条目标识；不在分母内 → `REQUIREMENT_UNCLAIMED` | 记录不可归属 |
| `behavior_key` | 是 | 该记录要兑现的必需行为：`compliant_default` / `compat_mode_default_off` / `new_capability` / `no_difference` | `BEHAVIOR_RECORD_MISSING` |
| `mode` | 是 | 观察该行为时所处的模式：`default` / `compat_default_off` / `new_capability` / `unchanged`；必须与 `behavior_key` 一致（下表） | `MODE_MISMATCH` |
| `scenario` | 是 | 这条行为在哪种输入/环境下被观察（例如“客户端带 option 61 且 chaddr 非零”）；它是**分组键的一部分**（§4.2） | `SCENARIO_MISSING` |
| `intent` | 是 | 为什么这条行为对用户有意义；空串等于缺失 | `INTENT_MISSING` |
| `category` **或** `unchanged` | 是（二选一） | 该条目的差异归属（§3.1）；两者同时给或都不给都视为无效声明 | `CATEGORY_CONTRADICTS_REQUIREMENT` |
| `observable_surface` | 是 | 在哪个表面观察：线缆字节 / 服务端状态 / 配置期拒绝 / 报告字段（§7.3） | `OBSERVABLE_SURFACE_MISSING` |
| `expected_result` | 是 | **该 scenario 在该表面上**的期望结果（字节、计数、拒绝原因、报告字段值）；须可判定 | `EXPECTED_RESULT_MISSING` |
| `evidence` | 是 | 条款、参考位置、可观察差异、理由、非重复论证、子记录（按类别取用） | 类别义务（§1.2 步 10） |
| `compat_binding` | 当且仅当 `behavior_key = compat_mode_default_off` | 四要素：适用范围、默认关闭证据、启用后的影响、恢复方式（§4.5） | `COMPAT_BINDING_INCOMPLETE` |

`behavior_key` 与 `mode` 的合法配对：

| behavior_key | 合法 mode | 说明 |
| --- | --- | --- |
| `compliant_default` | `default` | 默认运行即符合规范 |
| `compat_mode_default_off` | `compat_default_off` | 参考行为被保留，但默认关闭 |
| `new_capability` | `new_capability` | 参考无结构化实现，Loimi 新增 |
| `no_difference` | `unchanged` | 与参考一致，无差异需登记 |

**D。** 一条记录只描述**一个** `scenario` 下的**一个**模式下的**一个**可观察行为。把两种模式或两个 scenario 写进一条记录，报告就无法指出默认路径是什么、兼容模式是否真的关闭，或哪个输入组合被验证过。

**D（与快照侧的关系）。** 记录的五元分组键 `(requirement_key, behavior_key, mode, scenario, observable_surface)` 与快照的 `required_behavior` 单位**逐字段对应**：单位缺 `requirement_key`（它属于条目本身），其余四字段与键中对应项同义（单位的 `surface` 即键中的 `observable_surface`，§5.1）。记录不是“想写几条就写几条”：它必须与快照已声明的单位一一匹配才算兑现（§4.4）；快照没声明的单位，写了也不增加覆盖，只会在报告里作为额外记录列出。

### 4.2 分组、去重、合并与冲突（对所有影响裁决的字段）

**D。** 记录以 `(requirement_key, behavior_key, mode, scenario, observable_surface)` 为**分组键**——五个字段都是身份的一部分；其中后四个与快照的 `required_behavior` 单位逐字段对应（单位的 `surface` 对应 `observable_surface`，§5.1）。分组键相同即“同一件事的多份材料”，按下表逐字段处理；**只有完全相同的记录才去重**。

| 字段 | 分组键相同且此字段相同 | 分组键相同但此字段不同 | 理由 |
| --- | --- | --- | --- |
| `scenario` | —（已在键内） | **不进入同一组**：不同 scenario 是**互补测试向量**，各自独立闭合，不合并也不冲突 | 互补向量（带 61 / 不带 61 / `chaddr` 全零）必须能并列存在，否则条件 MUST 无法表达 |
| `observable_surface` | —（已在键内） | **不进入同一组**：同上，不同表面是不同单位 | 同一 scenario 在不同表面是不同命题（§7.3） |
| `expected_result` | 保留 | **冲突**：`CONFLICTING_BEHAVIOR_RECORDS`，条目 open，报告给出两个结果 | 同一 scenario 同一表面不能有两个期望 |
| `category` / `unchanged` | 保留 | **冲突**：`CONFLICTING_BEHAVIOR_RECORDS`（分类不能在同一行为上有两种说法） | 差异归属是单值 |
| `intent` | 保留 | **冲突**：`CONFLICTING_BEHAVIOR_RECORDS`（同一行为不该有两个互不相同的理由） | 意图影响评审判断，不能并列 |
| `compat_binding` | 保留 | **冲突**：`CONFLICTING_BEHAVIOR_RECORDS`（一个兼容模式只有一个适用范围与恢复路径） | 兼容绑定的四要素必须唯一 |
| `evidence` | 保留 | **保守合并**：取并集并**保留其中所有的 U、unknowns、锚点缺口**；合并结果的证据缺口取“最坏”，**不得取最高证据级别覆盖低级别** | 一条给条款、一条给参考位置是正常的分散举证；但任一条未验证，整体就未验证 |

补充规则：

1. **去重**：分组键与**全部裁决字段**（`expected_result`、`category`/`unchanged`、`intent`、`compat_binding`、`evidence`——`observable_surface` 已在键内）都完全相同的记录视为同一条，只计一次，不额外加分。
2. **合并只在 evidence 上发生**，且不把部分覆盖变成完整覆盖：合并解决“同一事分散在多条”，不解决“缺的那一块”（§4.4 第 2 条）。
3. **冲突不可由“后一条覆盖前一条”消除**：那会让修改历史变成修改结论。
4. **冲突与合并都要出现在报告里**：冲突给出两个值，合并给出参与合并的记录来源，使“为什么这条被判满足/未满足”可复核。

### 4.3 behavior_key 与 category 的交叉约束

**D。** 两个字段不是独立的：`behavior_key` 说明交付什么，`category` 说明这条差异属于哪类，两者必须相容。

| category / unchanged | 允许的 behavior_key | 说明 |
| --- | --- | --- |
| 规范修正 | `compliant_default` | 默认路径必须合规 |
| 显式兼容选项 | **仅** `compat_mode_default_off` | 兼容行为只能由**显式兼容**兑现，且必须带 `compat_binding`（§4.5） |
| 新增语义 | `new_capability` | 参考无结构化实现 |
| 明确不支持 | **无**（应改用 `ScopeReductionClaim`，§4.7） | 缩项不兑现行为 |
| `unchanged` | **仅** `no_difference` | 无差异 |

违反此表 → `BEHAVIOR_CATEGORY_MISMATCH`，条目 open。**特别是**：任何非显式兼容的 `category` 都不得产出 `compat_mode_default_off` 记录——这正是原型的布尔旁路（[model.py:568](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L568)、[core.py:111](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L111)）在类型层的封堵：走别的类别拿不到兼容键。

### 4.4 闭合条件

**D。** 闭合的单位是快照里的**每一个 `required_behavior`**（§5.1），不是“每个 `behavior_key` 至少有一条”。一个单位只有在同时满足下列五条时才记为已兑现：

1. 存在**匹配记录**（分组键五元与该单位的 `(behavior_key, mode, scenario, surface)` 逐字段相同）；
2. 该记录的**类别举证**满足（§1.2 步 9 的类别义务全部成立）；
3. 该记录**没有证据缺口**：level=U、活动 unknowns、锚点漂移任一存在即不成立（合并后的记录同样适用，§4.2）；
4. 无**冲突**（§4.2）；
5. 该记录的 `category` 与 `behavior_key` **相容**（§4.3）。

五条缺一，**该单位未满足**，条目保持 open，并给出 `(code=BEHAVIOR_RECORD_MISSING 或其它适用 code, subject=条目)` 以及未满足单位的四元。

**这正是 H1 的要点。** 若条目声明 `compliant_default` 的单位有三个 scenario（option 61 的 ①②③），只交 ① 时 ②③ 两个单位无匹配记录 → 条目仍 open；**不是**“有一个 `compliant_default` 记录就够了”。同理，若某单位声明 `surface = 服务端状态`，交一条 `surface = 线缆字节` 的记录不算匹配。**O。** 原型的证据缺口检查已对每个类别执行（[core.py:67-77](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L67-L77)）；本设计把它纳入“闭合条件”而不是事后附加。

### 4.5 兼容模式必须绑定四要素

**D。** `compat_mode_default_off` 记录必须给出 `compat_binding`：

| 要素 | 可检查的形式 | 缺它会发生什么 |
| --- | --- | --- |
| 适用范围 | 该兼容模式适用的条目/条件集合（非空，且不覆盖“全部”） | 兼容模式变成无边界默认 |
| 默认关闭证据 | 默认配置下该行为不出现的可观察断言（默认路径上的负例） | “默认关闭”只是说法 |
| 启用后的影响 | 开启后与本条默认行为的差异（逐项） | 影响不可评估 |
| 恢复方式 | 关闭后回到默认路径的步骤与可观察结果 | 不可回退 |

**O（缺陷来源）。** 原型用一个布尔 `keeps_compat_mode` 让任意类别声明额外兑现兼容键（[model.py:568](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L568)、[core.py:111](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L111)），而兼容类别本身另有 `default_off` 检查（[rules.py:516-543](../.scratch/adr-005-coverage-demo/coverage_demo/rules.py#L516-L543)）。**I。** 结果是同一个“默认关闭”有两个互不相干的门：走 category 时被检查，走布尔时被绕过。**D。** 本文用两处共同封堵：兼容绑定是记录的结构字段（本节），兼容键只能由显式兼容类别产出（§4.3）。

注意：`compat_binding` 的四要素可机械检查的是**存在性与形状**（例如“影响”非空、“默认关闭证据”含一条默认路径负例断言）；它们本身是否真实、是否覆盖了真实默认路径，仍属 §5.5 的不可证明范围。


### 4.6 结构必需字段与缺失义务（H1）

**D。** `intent`、`observable_surface`、`expected_result` 是**结构必需输入**，不是可选的说明文字：

| 缺失 | 义务 code | 后果 |
| --- | --- | --- |
| `intent` | `INTENT_MISSING` | 条目 open；该记录不计入任何行为键 |
| `observable_surface` | `OBSERVABLE_SURFACE_MISSING` | 条目 open；无法选择验收钩 |
| `expected_result` | `EXPECTED_RESULT_MISSING` | 条目 open；行为不可判定 |
| `scenario` | `SCENARIO_MISSING` | 条目 open；无法区分互补测试向量 |
| 分组键相同但结果/分类/意图/兼容绑定冲突 | `CONFLICTING_BEHAVIOR_RECORDS` | 条目 open（§4.2） |
| `category` 与 `behavior_key` 不相容 | `BEHAVIOR_CATEGORY_MISMATCH` | 条目 open（§4.3） |
| 必需键无匹配记录 | `BEHAVIOR_RECORD_MISSING` | 条目 open |

**D。** 这些义务一律以 `(code, subject=requirement_key)` 出现；**不得**用默认值悄悄补齐（例如把空 `intent` 当“无特别意图”、把空 `observable_surface` 当“服务端状态”、把空 `expected_result` 当“按参考行为”）。原型的两个相关路径正是这种降级：迁移步骤里写“无观察面的条目降为意图”，以及以空字符串默认 `intent`（[model.py:564](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L564)）。本版取消这两处降级：**缺失即 open**，只有在评审明确记录“该条目不承诺可观察行为”并把它作为缩项处理时才可能离开分母（且需用户确认）。

### 4.7 缩项声明：`ScopeReductionClaim`（H5）

**D。** 缩项不是行为兑现，因此不用 `BehaviorFulfillment` 表达。`Claims` 是显式 sum type：`BehaviorFulfillment | ScopeReductionClaim`，两类记录形状不同、互不替代。

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `requirement_key` | 是 | 指向被缩的条目；必须是快照中 kind=缩项候选的条目 |
| `intent` | 是 | 为什么这次缩减对用户可接受；空串等于缺失（`INTENT_MISSING`） |
| `category` | 是 | **固定为 `explicit_unsupported`**；给其他值 → `CATEGORY_CONTRADICTS_REQUIREMENT` |
| `reason` | 是 | 落在可观察事实上的理由；缺失 → `MISSING_REASON`（§3.1 第 5 层） |
| `evidence` | 是 | 支持该理由的证据；证据缺口规则与兑现记录一致（§4.4 第 3 条） |
| `authorization` | 是 | 引用一条覆盖该条目**被删除**的 `TransitionDecision`（`decision_id`，§5.4）；该决定是独立对象，不是缩项的一部分 |
| `decision_id` | 是 | 所引用 `TransitionDecision` 的标识；该决定的三方摘要与变更集合必须覆盖本次删除（§5.4） |

**豁免（H5 的关键）：** 缩项记录**不要求** `behavior_key`、`mode`、`observable_surface`、`expected_result`——它不兑现任何行为，因此这四项**不得**成为它的必填项，也**不**因缺失而产生 `BEHAVIOR_RECORD_MISSING` 等义务。相应地：

- 缩项记录**不得**携带 `compat_binding`、`behavior_key` 或任何行为兑现字段；携带即 → `SCOPE_REDUCTION_CARRIES_BEHAVIOR`。若同一份 `Claims` 里既有缩项记录、又有该条目的行为兑现记录 → 同样 `SCOPE_REDUCTION_CARRIES_BEHAVIOR`（缩掉的条目不该同时被兑现）。
- 缩项记录**不**参与 §4.2 的分组（它没有 behavior_key），也不进入 §4.4 的闭合条件。
- 只有**覆盖该删除的 `TransitionDecision` + 缩项理由成立**时，该条目才离开分母（§5.4）。注意顺序：先有派生结果里的 `removed`，才有对应的缩项记录；不能用缩项记录去“制造”一次删除。

**独立负例（必须失败）：** ①用一条 `BehaviorFulfillment`（category=`explicit_unsupported`）表达缩项 → 因 §4.3 中“明确不支持”不允许任何 behavior_key 而判 `BEHAVIOR_CATEGORY_MISMATCH`；②在 `ScopeReductionClaim` 上挂 `compat_binding` 或 `behavior_key` → `SCOPE_REDUCTION_CARRIES_BEHAVIOR`；③用 `ScopeReductionClaim` 去顶替某个行为键的记录 → 该键没有匹配记录，`BEHAVIOR_RECORD_MISSING`。

### 4.8 为什么不能用布尔或“声明交付”

**I。** 一个布尔只能表达“我认为它成立”，无法表达：在哪个模式下、在哪个表面观察、期望看到什么、证据是哪一条。这四项缺任何一项，报告都无法被反驳；而不可反驳的报告在评审中只能被整体信任或整体否定，这正是 §0.2 第 1 条要防的失败。

**D（边界）。** 结构化记录让“缺什么”可定位，但**不**证明记录内容为真：`expected_result` 可以写错，`evidence` 可以错引，`observable_surface` 可以选一个恰好能通过的表面。这些仍属 §5.5。

---

## 5. 分母与版本

### 5.1 分母由什么构成

**D。** 分母 = **固定能力 ID + leaf + 规范角色 + 组合路径 + 新发现行为**，五者都进分母，但不是同一类条目：

| 组成 | 例子 | 进分母的方式 |
| --- | --- | --- |
| 固定能力 ID | L-LAN-01…06、L-DNS-01…06、A-ASSIST-01 等 62 个（[审计](./documentation-audit.md#后续追加)、[ROADMAP](../ROADMAP.md#r1完善整个设计图景)） | 每条一个或多个条目 key，如 `dhcp4.option61.echo` 挂在 L-LAN-01 的 leaf 下 |
| leaf | 每个 ID 下的配置字段、分支、失败面（[矩阵:153](./capability-matrix.md#L153)） | leaf 是条目的最小粒度；代表 leaf 深入不等于整族闭合 |
| 规范角色 | 参考虽无专门实现但承担了规范职责（RFC 3046 option 82、RFC 5970 59–62、RFC 1350 TFTP…） | 单列条目，不因参考入口不同而豁免（[需求:45](./requirements.md#L45)） |
| 组合路径 | 四条已声明路径（[模型关系:81](./model-map.md#L81)、[:90](./model-map.md#L90)、[:98](./model-map.md#L98)、[:106](./model-map.md#L106)） | 必需路径集合写在快照里；未提交即 open |
| 新发现行为 | W 型实验发现的运行期缺陷，例如 TFTP 同进程内容串号、未授权 AXFR 落回转发（[ROADMAP:11](../ROADMAP.md#L11)） | 作为既有 ID 下的新 leaf + 既有序列中的新验收编号（如 B-14…B-25，[验收:150-161](./acceptance.md#L150-L161)），**不是**新能力 ID |

**D（条目的最小单位是 `required_behavior`，不是 `behavior_key`）。** 快照里每个条目带一个**必需行为列表** `required_behaviors`，每项是一个**完整单位**：

```
required_behaviors: [
  { behavior_key, mode, scenario, surface },
  ...
]
```

理由：只记 `behavior_keys`（例如 `[compliant_default]`）**无法表达“一个键需要几个场景”**。条件 MUST 就是这种情形——option 61 需要“客户端发了”“客户端没发”“`chaddr` 全零且发了”三个场景，只写一个 `compliant_default` 时，调用者可以只交正向场景就闭合，负例永远不会被要求。

因此：

1. `required_behaviors` 是**闭合检查的单位**：每个单位都必须有一条匹配的 `BehaviorFulfillment`（§4.4）。
2. 单位四元 `(behavior_key, mode, scenario, surface)` 与记录分组键中除 `requirement_key` 外的四个字段**逐字段对应**（`surface` 即键中的 `observable_surface`，§4.2），因此“该单位是否被满足”是可判定的匹配，不靠约定。
3. `scenario` 与 `surface` 属**快照侧的目标定义**，不是调用者事后补的说明；它们出现在规范化摘要里（§5.3），因此**不能通过省略负例场景来缩小义务**。
4. 条目声明的单位集合若有重复四元 → `REQUIRED_BEHAVIOR_DUPLICATED`。

### 5.2 不新建议能力 ID

**O。** 能力 ID 是“只在新增需求时追加、不复用旧 ID”（[审计:181-195](./documentation-audit.md#L181-L195)；[矩阵:27](./capability-matrix.md#L27) 记录本轮由 56 增至 61）。**D。** 覆盖裁决不产生 ID：它只能把行为挂到既有 ID 的 leaf 或既有序列的新编号上。ADR-005 已把“不新建能力 ID、不改变既有验收编号”写成硬约束（[:15](./adr/0005-references-as-requirements-not-templates.md#L15)）。

### 5.3 版本、两份快照与派生变更（B1）

**D。** 版本输入只有两种合法形态：

| 形态 | 含义 | 必需要求 | 派生结果 |
| --- | --- | --- | --- |
| `{current, previous}` | 常规版本推进 | 两份快照都完整、都带声明摘要与 `author` | module 比较二者，产出**全部**差异类别（下表）与**派生差异摘要** |
| `{current, Genesis}` | 第一版，没有更早快照 | 显式声明 `Genesis` + `author` + 基线审查署名 | 变更集合为空（起点），但报告必须记录“本版为起点”与基线审查 |

**D。** 派生比较的字段是**完整的目标定义**，不是只有增删。每份快照先按下列字段做**规范化**（字段序、空白、集合序归一），得到**规范化条目摘要**与**规范化快照摘要**；比较只在规范化后进行。

| 差异类别 | 比较的字段 | 为什么必须比 |
| --- | --- | --- |
| `added` / `removed` | 条目 key 集合 | 分母增删 |
| `kind_changed` | 条目 kind | 改 kind 可换更轻的举证口径 |
| `required_behaviors_changed` | 必需行为**单位集合**（四元 `behavior_key`+`mode`+`scenario`+`surface`，规范化） | 减掉一个键或一个场景（如 option 61 的负例场景）等于悄悄缩小义务；只看键名会漏掉“同一键少了一个 scenario” |
| `statement_changed` | 规范化后的 statement 文本摘要 | 改写 statement 可让同一 key 承载更弱的主张 |
| `anchors_changed` | 来源锚点集合（规范化） | 换掉出处等于换掉举证依据 |
| `baseline_changed` | 参考基线（reference SHA） | 换基线可让旧锚点“复活”或让旧举证失效 |
| `paths_added` / `paths_removed` | 必需路径名集合 | 删路径缩小分母 |

补充规则：

1. **规范化摘要覆盖完整目标定义**：规范化快照摘要必须对上述全部字段（含参考基线、来源锚点、必需路径、`required_behaviors` 四元集合）计算；只对 (key, kind) 计算的摘要不足以发现 statement、锚点或“少一个场景”这类变化。
2. **派生差异摘要**对派生结果整体计算，供审查署名覆盖（§5.4）。
3. 派生结果**只**来自两份快照；`TransitionEvidence`、`Claims`、`CompositionPaths` 都不得影响它。
4. **保守判定**：派生能看出“这些字段变了”，**不能**判断语义是变强还是变弱。因此规则是——任何 `statement_changed`、`anchors_changed`、`baseline_changed`、`required_behaviors_changed`，以及任何 `removed`/`kind_changed`/`paths_removed`，一律**按潜在缩分母处理**：需独立审查，**并且**需用户决定（`TransitionDecision`，§5.4）。宁可多要一次决定，也不得在语义强弱不可判时报告“无实质变化”。

**O。** 原型已有可用的差异函数（[model.py:749-769](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L749-L769)），但它的结果可以被“构造时留空”覆盖（§2.1 的复现）。**D。** 本版把该函数提升为 interface 的唯一来源：没有 diff 输入槽，就不存在“留空”这条路径。

**为什么保留“历史真实性无法证明”。** 派生只保证“给定这两份快照，差异是这一组”。它不能保证：

- 这两份快照就是真实历史（可能从未有过中间版本，或中间版本从未落成快照）；
- 作者在提交 `previous` 之前没有改过它（“改写历史再推进”）；
- 快照集合完整（漏掉的版本对派生不可见）。

**D。** 因此 `CorpusReport` 必须同时报告“派生了什么”与“派生依据是哪两个摘要”，让评审能看到它依赖的输入身份；这三条限制写入 §5.5。

### 5.4 审查证据、`TransitionDecision` 与缩项授权

**D。** `TransitionEvidence` 只承载两件事：**独立审查**与**版本决定**。

| 字段 | 绑定对象 | 检查 |
| --- | --- | --- |
| 独立审查 `{reviewer, previous_digest, current_digest, derived_diff_digest, note}` | 三方摘要 | 缺 → `TRANSITION_UNREVIEWED`；`reviewer` 与 `current.author` 同名 → `TRANSITION_SELF_REVIEWED`；`reviewer` 缺失或为空 → `AUTHOR_MISSING`（无法做自审检查）；任一摘要不匹配 → `TRANSITION_ATTESTATION_MISMATCH` |
| `TransitionDecision {decision_id, previous_digest, current_digest, derived_diff_digest, removed, kind_changed, required_behaviors_changed, statement_changed, anchors_changed, baseline_changed, paths_removed, by, note}` | 一次版本推进的决定 | 见下 |

**`TransitionDecision` 是独立对象，不是缩项的附属。** 上一版把用户决定挂成 `ScopeReductionClaim.authorization`，导致**任何非缩项变化都无法被授权**：改一句 statement、补一个锚点、删掉一个 `required_behavior`（§5.1）都不是缩项，却又都需要用户决定。**D。** 本版把决定提取为 `TransitionDecision`：

- **决定属于一次版本推进**（版本对），不属于某条条目；
- 它绑定三方摘要与**精确派生变更集合**（`removed`/`kind_changed`/`required_behaviors_changed`/`statement_changed`/`anchors_changed`/`baseline_changed`/`paths_removed`）；
- **仅当目标条目被实际删除**（`removed` 非空）时，每个被删条目还各需一条 `ScopeReductionClaim`，其 `authorization.decision_id` 必须引用**覆盖该删除的** `TransitionDecision`，且范围一致；
- `statement`/锚点/基线/`kind`/`required_behaviors`/路径等**保守变化只需匹配 `TransitionDecision`**，**不要求**也不**允许**为它们伪造缩项记录。

`TransitionDecision` 有效的四条：

1. **三方摘要一致**：`previous_digest`、`current_digest`、`derived_diff_digest` 与本次派生的结果逐一相等；
2. **精确变更集合相等**：决定单里的七个变更集合与派生结果**逐个集合相等**（多一项或少一项都不算）；
3. **`decision_id` 在当前输入内唯一**：同一份 `TransitionEvidence` 里不得出现两个同 `decision_id` 的 `TransitionDecision`；
4. **引用闭合**：若派生结果含 `removed`，每个被删条目都有 `ScopeReductionClaim`，且其 `authorization.decision_id` 等于某个存在且通过第 1–3 条的 `TransitionDecision.decision_id`。

任一条不满足即有义务：

| 情形 | 义务 code |
| --- | --- |
| 派生结果含潜在缩分母变化（§5.3 第 4 条）而没有任何 `TransitionDecision` | `TRANSITION_UNCONFIRMED_SHRINK` |
| 决定存在但三方摘要对不上、版本对不上，或变更集合不相等 | `CONFIRMATION_SCOPE_MISMATCH` |
| 被删条目的 `ScopeReductionClaim` 引用了不存在的 `decision_id` | `CONFIRMATION_DECISION_UNKNOWN` |
| 同一份输入内出现重复 `decision_id` | `CONFIRMATION_DECISION_DUPLICATED` |
| 被删条目缺少 `ScopeReductionClaim`，或其引用的决定范围与本次派生不一致 | `SCOPE_REDUCTION_UNAUTHORIZED` |

**跨历史的“重放”不在本 module 的判定能力内（M2）。** 纯函数只看得见**本次输入**：它能查“这次决定是否覆盖这次变更”，**不能**查“这个 `decision_id` 是否曾在另一次提交里用过”。上一版写的 `CONFIRMATION_REPLAYED` 承诺了做不到的事，本版删除该 code。若需要跨历史唯一性，只能由**外部决定登记册**保证（一个在 module 之外维护、可被评审核对的记录），并且该登记册的完整性本身仍是假设——本文不假装当前可验（§5.5 第 11 条）。

**为什么不能只查 `granted`。** 一个未绑定的 `granted=True` 在同一份输入里可以顶替任何一次决定：作者改完条目、把摘要重算、再沿用上次的决定单，报告就会显示“已决定”。因此决定不是布尔，而是**带范围与版本的承诺**；它的有效范围由 `(三方摘要, 精确变更集合, decision_id)` 共同界定，超出即无效。**D。** `TransitionEvidence` 不携带可被解释为“全局许可”的字段。

要点：

- **审查对“已派生的差异”署名**，因此审查方必须能看到派生差异摘要；差异不由其提供。
- **`Genesis` 用基线审查**（覆盖当前摘要）与 `current.author`；不适用“前后摘要”绑定。`Genesis` 无前版可比，因此没有 `removed`，也就**不需要** `TransitionDecision`。
- **决定与缩项不是一回事**：`TransitionDecision` 授权“这次版本推进”，`ScopeReductionClaim` 说明“这一条该不该缩”。只有**被删条目**才要求两者同时存在并由 `decision_id` 关联；其他保守变化只需前者。
- **D。** `TransitionEvidence` 里不接受“变更说明”“变更摘要”“本次未删除”等自由文本字段作为检查依据；自由文本可以随行，但不参与判定。

### 5.5 机械层不能证明什么

**O（沿用原型自述的七条，[README:73-95](../.scratch/adr-005-coverage-demo/README.md#L73-L95)）加本文补充：**

1. 摘要不证明作者：写快照的人同时写摘要，它抓意外漂移与事后编辑，不抓“编辑后重算”。
2. 审查署名是指针不是证明：只能查“不同名字 + 覆盖指定摘要与派生差异”。
3. **分母完整性是假设**：省略的条目对报告不可见。
4. 类别语义未验证：只能查“可准入”，不能查“这真是规范偏离”。
5. 条款内容被信任：只有“引了数字却没写数字”这类机械缺口会被抓，错引、错节、错文档不会。
6. 锚点是摘要比较，不是符号级验证：同一 revision 内符号移动检测不到。
7. 无取代（supersede）、无并发、无持久化、无 pin 迁移；增量编写 adapter 不等价核心。
8. **D（本文补充，B2）**：行为兑现的**内容**未被证明。结构化记录能让“缺哪个字段、缺哪条证据、结果是否自相矛盾”可定位，但不能证明 `expected_result` 写对了、`observable_surface` 选对了、`evidence` 引对了。
9. **D（本文补充，B1）**：**历史真实性未被证明**。派生差异只对两份输入成立；输入是否就是真实历史、`previous` 是否被改写过、是否漏掉了从未落成快照的版本，都不在纯函数能力内（§5.3）。
10. **D（本文补充，H1）**：`author` 是被声明的事实，不是身份验证。不同名字只说明“声明为不同当事方”，同一个人用两个署名、或审查者未实际阅读，都不在本 module 的判定能力内（§2.1）。
11. **D（本文补充，H2）**：决定的**真实性**未被证明，**跨历史的唯一性也不可验**。模块能查“本次输入内 `decision_id` 是否重复、三方摘要与变更集合是否与本次派生一致”，但不能证明签字人确实是被授权者、不能证明该决定确实讨论过这些变更，**也不能**发现“这个 `decision_id` 曾在另一次提交里用过”。后一项只能由 module 之外的**决定登记册**保证；登记册本身是否完整、是否被维护，仍是假设，不在本文的证明范围内（§5.4）。
12. **D（本文补充，H3）**：派生能发现字段变化，**不能**判断语义强弱。因此采用保守规则：任何可能减弱的字段变化都按潜在缩分母处理并强制确认；这条规则会让“纯措辞整理”也需要确认，是刻意的代价，不是缺陷。反过来，仍有**未被比较到的字段**（例如代码块内的等价改写、注释性说明）可能承载语义——它们不在规范化比较范围内。

### 5.6 U 与 unknowns 的位置

**D。** U 与活动 unknowns 属于**证据轴**，规则三条：不缩分母、不产生 verified 覆盖、不因处于某类别内而被特殊对待。

**O。** 原型早期版本只在“规范修正”分支里处理 U，导致 U 与 S 行为相同（[README:105](../.scratch/adr-005-coverage-demo/README.md#L105) 的 round-1 记录）；第二轮修复为对每个类别都计算证据缺口（[core.py:67-77](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L67-L77)）。

**D（U 的边界，修正一条常见误读）。** “存在 U”与“存在未决项”不是同一件事，必须分清三轴：

| 轴 | 问的是 | 例 |
| --- | --- | --- |
| 规范文本是否冲突 | 一手条款之间是否互斥、无法同时满足 | RFC 1350 数据报字节数解释的两条 Verified 勘误互斥 |
| 判据是否已由规范给出 | 适用条款是否足以确定判据 | RFC 2348 的块层判据（`数据长度 < 协商块大小`）已明确，**不是**待决项 |
| Loimi 是否已验证 | 该判据在 Loimi 上是否已被真实观察 | 尚无报文级验证 → 证据轴为 unverified/source_only |

因此对 TFTP 末包判据：**保留冲突的只有“旧的数据报字节数解释”**（[研究:361-365](./research/adr-005-primary-source-evidence.md#L361-L365)、[研究:394](./research/adr-005-primary-source-evidence.md#L394)）；块层判据本身是**已明确的规范事实**，不应被登记为待用户裁决的 U；Loimi 侧的验证状态另属证据轴。三轴混写会让“规范已定但 Loimi 未测”被误当成“规范未定”，从而既不推进实现也不产生义务。

---

## 6. 四节报告

### 6.1 CorpusReport：快照事实 + 派生变更 + 义务

**D。** 这一节固定三段：

1. **快照事实**：版本标识、`author`（版本提交者）、声明摘要、规范化计算摘要、是否匹配、参考 SHA、来源锚点。
2. **派生变更**：由 module 从 `CorpusVersion` 计算出的 `added`/`removed`/`kind_changed`/`required_behaviors_changed`/`statement_changed`/`anchors_changed`/`baseline_changed`/`paths_added`/`paths_removed`，以及派生差异摘要与“是否按潜在缩分母处理”的标记（§5.3）；`required_behaviors_changed` 按**四元单位集合**比较，因此“同一键少一个场景”可见；`Genesis` 时记录“起点”标记而非空变更。
3. **义务**：§2.5 表中列给本节的全部 code。

**O。** 原型的 `CorpusReport` 已经把这层结构写好（版本、声明与计算摘要、来源锚点、是否匹配、变更；[model.py:772-781](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L772-L781)），变更义务集中在 `transition_obligations`（[model.py:783-835](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L783-L835)）。差别只在**变更从哪来**：本版从两份快照派生（§5.3）。

### 6.2 Scope（分母闭合）

回答：哪些条目还在分母、哪些被授权缩掉、每条阻塞条件的具名主体是什么。字段：分母、已缩项、open 条目、open 路径、义务列表（[model.py:587-602](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L587-L602)）。

**O。** 原型在该对象上还留了一个 `released` 属性（[model.py:605-610](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L605-L610)），尽管顶层报告没有同名字段、测试只断言顶层（[test_slice9:72-80](../.scratch/adr-005-coverage-demo/tests/test_slice9_process_report.py#L72-L80)）。**D。** 本文的 interface 不携带 `released`/`granted` 任一名字；这是原型残留，不进入设计（登记于 §11 第 7 项）。

### 6.3 Evidence（证据轴）

回答：每个条目当前是“未验证 / 仅源码 / 报文观察 / 冲突”。四态不合并为布尔，也不与设计闭合混用（[model.py:571-583](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L571-L583)）。

**D。** 状态是**当前证据**，不是条目质量评级：`wire_observed` 只表示“在该构建、该合成报文上观察到”，不外推到真实固件（[验收:186](./acceptance.md#L186)、[:188](./acceptance.md#L188)）。本节只报状态；其闭合效果以 `EVIDENCE_GAP_NO_DISCHARGE` 出现在 Scope。

### 6.4 Composition（组合路径）

回答：必需路径哪些已提交、哪些缺失、哪些提交了但缺要素。与条目开闭分开报告（[model.py:838-849](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L838-L849)）。

### 6.5 义务 code 与归属（完整清单）

**D。** 下表是本设计认可的全部义务 code；每个 code 只归一节，`subject` 必须非空。列表是闭合的：出现表外 code 视为实现或文档缺陷。两个上一版 code 已退役：`SCOPE_EFFECT_WITHOUT_REDUCTION`（“独立 `scope_effect` 标志”的产物；改为 sum type 后缩项只有一种形状，不再存在“声明了缩却拿不出缩项记录”的路径）与 `CONFIRMATION_REPLAYED`（跨历史重放检测超出纯函数能力，改由 §5.4 的外部登记册说明承担，不在本表内）。

| 节 | code | subject |
| --- | --- | --- |
| CorpusReport | `DIGEST_MISMATCH` | 版本 |
| CorpusReport | `AUTHOR_MISSING` | 版本 |
| CorpusReport | `TRANSITION_PREVIOUS_MISSING` | 当前版本 |
| CorpusReport | `GENESIS_REVIEW_MISSING` | 版本 |
| CorpusReport | `TRANSITION_UNREVIEWED` | 版本对 |
| CorpusReport | `TRANSITION_SELF_REVIEWED` | 版本对 |
| CorpusReport | `TRANSITION_ATTESTATION_MISMATCH` | 版本对 |
| CorpusReport | `TRANSITION_UNCONFIRMED_SHRINK` | 版本对 |
| CorpusReport | `CONFIRMATION_SCOPE_MISMATCH` | 版本对 |
| CorpusReport | `CONFIRMATION_DECISION_UNKNOWN` | 版本对 |
| CorpusReport | `CONFIRMATION_DECISION_DUPLICATED` | 版本对 |
| Scope | `REQUIREMENT_UNCLAIMED` | 条目 |
| Scope | `CATEGORY_CONTRADICTS_REQUIREMENT` | 条目 |
| Scope | `INTENT_MISSING` | 条目 |
| Scope | `OBSERVABLE_SURFACE_MISSING` | 条目 |
| Scope | `EXPECTED_RESULT_MISSING` | 条目 |
| Scope | `MODE_MISMATCH` | 条目 |
| Scope | `SCENARIO_MISSING` | 条目 |
| Scope | `BEHAVIOR_RECORD_MISSING` | 条目（含未满足的 `required_behavior` 四元） |
| Scope | `REQUIRED_BEHAVIOR_DUPLICATED` | 条目 |
| Scope | `BEHAVIOR_CATEGORY_MISMATCH` | 条目 |
| Scope | `CONFLICTING_BEHAVIOR_RECORDS` | 条目 |
| Scope | `COMPAT_BINDING_INCOMPLETE` | 条目 |
| Scope | `COMPAT_CANNOT_DISCHARGE_DEVIATION` | 条目 |
| Scope | `BEHAVIOR_KEY_UNSATISFIED` | 条目 |
| Scope | `EVIDENCE_GAP_NO_DISCHARGE` | 条目 |
| Scope | `MISSING_NORM_CITATION` / `MISSING_REFERENCE_ANCHOR` / `MISSING_OBSERVABLE_DIFF` / `MISSING_REASON` / `SUBCLAIM_MISSING` / `CLAUSE_SCOPE_MISMATCH` | 条目或子记录 |
| Scope | `SCOPE_REDUCTION_UNAUTHORIZED` | 条目 |
| Scope | `SCOPE_REDUCTION_CARRIES_BEHAVIOR` | 条目 |
| Scope | `SCOPED_REQUIREMENT_MUST_BE_UNSUPPORTED` | 条目 |
| Composition | `COMBINATION_PATH_MISSING` | 路径 |
| Composition | `COMBINATION_PATH_INCOMPLETE` | 路径 |

### 6.6 为什么不给一个总判定

**D。** 四节可以同时出现“组合闭合、scope 未闭合、证据未验证、变更已审查”。合成一个布尔必然丢失其中一项；而只要这个布尔被命名成 `released`/`granted`，它就会被当成覆盖正确性的证明——两轮非作者验证正是这样推翻早期版本的（[README:97-127](../.scratch/adr-005-coverage-demo/README.md#L97-L127)、[RESULT:86-97](../.scratch/adr-005-coverage-demo/RESULT.md#L86-L97)）。

---

## 7. 组合路径五要素与 ObservableSurface

### 7.1 五要素

**D。** 每条组合路径必须有：**生产者、消费者、交付的含义、失败如何传播、可观察结果如何合并**。缺一项即该路径不闭合。这五要素来自 [ADR-005:13](./adr/0005-references-as-requirements-not-templates.md#L13) 与 [模型关系:77-114](./model-map.md#L77-L114)，原型把它实现为逐要素检查（[model.py:396-414](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L396-L414)）。

**O。** “只写生产者、消费者”是最容易通过评审的形态，因为它读起来像架构图；缺失败传播与结果合并时，路径无法验收。原型的丢弃实验对五个要素逐一断言（[run_demo.py:169-183](../.scratch/adr-005-coverage-demo/tools/run_demo.py#L169-L183)：五要素逐个丢弃，任一缺失即 `COMBINATION_PATH_INCOMPLETE`）。

**D。** 路径也有自己的履约问题，但**不用布尔**表达：路径的“已提交”由是否提供五要素决定；缺路径是 `COMBINATION_PATH_MISSING`。
一条路径的“某要素是否真的在实现中存在”属于证据轴，不由本设计担保。

### 7.2 四条已声明路径如何进分母

**D。** 沿用 [模型关系](./model-map.md) 的四条路径名，不新增第五条、不新增 ID：

| 路径 | 出处 | 进分母的关键判据 |
| --- | --- | --- |
| DHCP 启动协调 ← 资源协调 | [模型关系:81-88](./model-map.md#L81-L88) | 一次 DHCP 应答与一份启动资料是两个交付单位；`reconcile` 失败不得回写为“ACK 已发送” |
| DNS 答案贡献 → 网络路由投影 | [:90-96](./model-map.md#L90-L96) | 贡献带视图、来源、序号、有效期；撤销不复活 |
| 本地名 ↔ DHCP 租约与 hostname | [:98-104](./model-map.md#L98-L104) | 租约名只是本地名的一个来源，不是业务身份 |
| 出口选择 × 启动交付 | [:106-113](./model-map.md#L106-L113) | 启动资料下载默认直通；显式经出口须区分失败原因且不改 DHCP 记账 |

**D。** 必需路径集合写进快照，随版本变化；新增或删除路径本身是派生变更，需要审查（删除属保守变化，还需覆盖该变更的 `TransitionDecision`），与 §5.4 一致。

### 7.3 ObservableSurface 与 expected_result

**D。** 每条兑现记录必须声明 `observable_surface`（观察面）与 `expected_result`（该面上的期望结果），二者共同决定验收钩。本文固定四类观察面：

| 观察面 | 观察点 | 典型验收钩 |
| --- | --- | --- |
| 线缆字节 | 报文级差异（含逐字节断言） | 验收合同的 B-*/NET-V* 报文向量（[验收:137-161](./acceptance.md#L137-L161)） |
| 服务端状态 | 可查询的计数、原因、恢复来源 | M-*/状态类向量（[验收:41-59](./acceptance.md#L41-L59)） |
| 配置期拒绝 | 校验失败与迁移诊断，而非运行期静默 | B-17 类配置期条目（[验收:153](./acceptance.md#L153)） |
| 报告字段 | 裁决报告自身的字段与义务 | 本设计的契约测试（§12.1） |

理由：同一条“支持”在四种观察面上是四个不同命题。“服务端日志写了 sent”不等于“客户端收到了正确字节”——TFTP 实测已证明日志可以归属正确而内容错误（[验收:156](./acceptance.md#L156)）。

**D（与 H1 的关系）。** 观察面与期望结果是**结构必需字段**（§4.6）：没有观察面的行为不可验收，没有期望结果的行为不可判定。二者缺失时条目 open，**不得**用默认值补齐；也不得把条目“降为意图”后仍计入闭合。

---

## 8. 端到端案例

五个案例都走完整路径：版本对（派生差异）→ 兑现记录（§4.1 的九个必填字段，兼容模式另加绑定）→ 类别准入 → 证据缺口 → 类别举证 → 兼容绑定 → 报告。案例中的条款与源码位置均转引自[一手来源核查](./research/adr-005-primary-source-evidence.md)；此处附的规范 URL 只是该文档来源清单中的既有链接，**本文未重新抓取、未重新核对任何一手文本**。

### 8.1 option 61：条件 MUST 回显（规范修正）

**O。** [研究:170-180](./research/adr-005-primary-source-evidence.md#L170-L180)：[RFC 6842 §3](https://www.rfc-editor.org/rfc/rfc6842.txt) 更新 [RFC 2131](https://www.rfc-editor.org/rfc/rfc2131.txt) §4.3.1，义务以“客户端是否发过 client identifier”为条件；参考实现唯一写出点在 `case DHCPLEASEQUERY` 分支内（[`rfc2131.c:1195-1197`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1195-L1197>)），普通 OFFER/ACK 路径不写该选项。

**D（三条条件 MUST 拆成三个 `required_behavior` 单位）。** ①②③ 是三种不同输入，必须先写进**快照**的 `required_behaviors`（§5.1），再各交一条记录；这样“少交 ②③”不是调用者的自由选择，而是条目未闭合。把三条压成一条记录会让“哪条输入被验证过”不可见。

该条目在快照侧的声明：

```
required_behaviors: [
  { behavior_key: compliant_default, mode: default, scenario: "client-sent-61",        surface: wire_bytes },
  { behavior_key: compliant_default, mode: default, scenario: "client-sent-no-61",     surface: wire_bytes },
  { behavior_key: compliant_default, mode: default, scenario: "client-sent-61-chaddr-zero", surface: wire_bytes },
]
```

| # | requirement_key | behavior_key / mode | scenario | observable_surface | expected_result |
| --- | --- | --- | --- | --- | --- |
| ① | `dhcp4.option61.echo` | `compliant_default` / `default` | `client-sent-61` | `wire_bytes` | OFFER/ACK/NAK 逐字节回显该选项 |
| ② | `dhcp4.option61.echo` | `compliant_default` / `default` | `client-sent-no-61` | `wire_bytes` | 三种应答中都不得出现该选项（负例） |
| ③ | `dhcp4.option61.echo` | `compliant_default` / `default` | `client-sent-61-chaddr-zero` | `wire_bytes` | 回显仍然存在 |

- `category` 三条均为**规范修正**；`intent` 写明：客户端带 61 时必须能凭回显确认应答归属（RFC 6842 §2 指出 `chaddr` 全零时缺该选项的应答可能被丢弃——MAY 级后果，不写成必然）。
- `evidence` 三条共用条款与参考位置，但各自给对应的可观察差异。
- 条目挂在 L-LAN-01 的 leaf 下（[矩阵:39](./capability-matrix.md#L39)）。

**记录级检查（正例/反例）。** **正例**：三条记录的 `(behavior_key, mode, scenario, observable_surface)` 与三个单位逐一匹配 → 三个单位全部满足，条目可闭合。**反例 A**：只提交 ①，②③ 两个单位无匹配记录 → `BEHAVIOR_RECORD_MISSING`，条目 open。**反例 B**：提交三条记录但把 ② 的 `scenario` 写成与 ① 相同 → ② 单位仍缺匹配，且 ①② 同键同场景不同 `expected_result` → `CONFLICTING_BEHAVIOR_RECORDS`。**不能**把三条塞进一条记录的 `expected_result`：那会违反「一条记录一个单位」（§4.1），且 ② 的负例无法单独失败。

**反例（必须失败）。** 用 RFC 6842 支撑 DHCPv6 option 61 的记录 → `CLAUSE_SCOPE_MISMATCH`；把“客户端未发 61 时也回显”写进 ② 的 `expected_result` → 类别举证失败；把 ①②③ 写成同一 scenario 且结果不同 → `CONFLICTING_BEHAVIOR_RECORDS`。

**DHCPv6 option 61 另立记录与条目**：方向相反（客户端发列表，服务器按客户端是否用过来回送），回送内容 MUST 只含客户端查询过的架构并降序，IANA 标 Client-ORO=No（[RFC 5970 §3.3](https://www.rfc-editor.org/rfc/rfc5970.txt)、[IANA DHCPv6 参数](https://www.iana.org/assignments/dhcpv6-parameters/dhcpv6-parameters.xhtml)、[研究:182-200](./research/adr-005-primary-source-evidence.md#L182-L200)）。两条不能用同一条款，也不能共用一个 key。

**历史现状与后续修正。** **O（原核对时点）。** 产品文档当时未引用 RFC 6842，唯一出现处是[一手来源核查](./research/adr-005-primary-source-evidence.md)；`.scratch` 原型 fixture 虽引用它，但不是产品文档（§13.3）。因此该条目当时是“已举证但未登记”。**后续已修复**：[验收 B-26](./acceptance.md#42-dhcppxeipxe-启动链proxydhcprelaytftp-与-dhcpv6ra)已登记 v4 61 的条件回显、未发送时禁止及 `chaddr=0` 组合；v6 61 的独立 ORO/裁剪规则也已写入 B-10/B-18。关闭的是登记缺口，Loimi 侧执行证据仍待取得。

### 8.2 option 82：默认回显义务 + 具名例外表（按子选项拆）

**O。** [研究:92-105](./research/adr-005-primary-source-evidence.md#L92-L105)：[RFC 3046 §2.2](https://www.rfc-editor.org/rfc/rfc3046.txt) 要求回显整条选项；[RFC 6607 §8](https://www.rfc-editor.org/rfc/rfc6607.txt) 只允许“具体子选项定义”开例外。因此未知子选项**落入默认回显**。**O。** 参考实现在复制空间不足时静默放弃、无日志无计数，而条款要求 SHOULD 递增错误计数（[研究:107-119](./research/adr-005-primary-source-evidence.md#L107-L119)）。

**D（按观察面拆成互不混写的 `required_behavior` 单位）。** 回显与截断计数落在**两个不同观察面**上，因此是**两个不同单位**，不能写成一条记录（§4.1：一条记录一个单位；§4.2：`observable_surface` 是分组键的一部分）。这些单位同样先写进快照的 `required_behaviors`（§5.1）。

| # | requirement_key | behavior_key / mode | scenario | observable_surface | expected_result |
| --- | --- | --- | --- | --- | --- |
| ① | `dhcp4.option82.echo` | `compliant_default` / `default` | `reply-space-sufficient` | `wire_bytes` | 逐字节回显整条 82；子选项按具名例外表处理（151 仅在 VSS 分配时复制、152 不复制） |
| ② | `dhcp4.option82.unknown_suboption` | `compliant_default` / `default` | `unregistered-suboption` | `wire_bytes` | 未登记子选项**原样回显**（无定义可援引例外） |
| ③ | `dhcp4.option82.echo_truncated` | `compliant_default` / `default` | `reply-space-exhausted` | `server_state` | 产生可查询的错误计数与“回显被裁剪”记录，而非静默 |
| ④ | `dhcp4.option82.unrecognized_diagnostic` | （若提供）`new_capability` / `new_capability` | `unregistered-suboption` | `report_field` | 产生一条未识别子选项诊断——**这是可选的新增语义，不是合规义务** |

**四个条目各自的快照声明**（①②③④ 是**不同 requirement_key**，因此不在同一份 `required_behaviors` 里；彼此也不能互相顶替）：

```
# dhcp4.option82.echo
required_behaviors: [ { compliant_default, default, reply-space-sufficient, wire_bytes } ]

# dhcp4.option82.unknown_suboption
required_behaviors: [ { compliant_default, default, unregistered-suboption, wire_bytes } ]

# dhcp4.option82.echo_truncated
required_behaviors: [ { compliant_default, default, reply-space-exhausted, server_state } ]

# dhcp4.option82.unrecognized_diagnostic（可选，若提供）
required_behaviors: [ { new_capability, new_capability, unregistered-suboption, report_field } ]
```

> 注意 ② 与 ④ 的 `scenario` 取值相同但分属不同条目与不同 `surface`；这不是重复单位（§5.1 第 4 条只禁止**同一条目内**的四元重复）。

- ①②③ 的 `category` 均为**规范修正**，`intent` 各自写明（回显完整性 / 未知子选项的默认义务 / 失败可观测）。
- ④ 若提供，**单独登记为新增语义**，有自己的 requirement_key 与举证；**不得**把它并入 ①②③ 的 `expected_result`，也不得把“有诊断”当成回显正确的证据。
- 每条记录 `evidence` 分别给：①默认义务 + 具名例外表；②默认义务适用于无定义可援引者；③SHOULD 递增错误计数（[研究:107-119](./research/adr-005-primary-source-evidence.md#L107-L119)）；④非重复论证。

**修正一处（M1）。** 诊断**不是**合规义务。研究原文：“可选的是**诊断**（报告出现了未识别的子选项），不是**回显与否**”（[研究:102](./research/adr-005-primary-source-evidence.md#L102)）。上一版把“未知子选项行必须为 `echoed` 且产生诊断”并列为同一行为，既把可选项升格为义务，又与“一条记录只描述一个观察面”冲突；本版按上表拆开。

**反例（必须失败）。** ①把“未知子选项可丢弃”写成合规 → 越过 [RFC 3046 §2.2](https://www.rfc-editor.org/rfc/rfc3046.txt) 的裁剪权；②把整条 82 写成一条记录 → 子选项覆盖不完整；③把 `--dhcp-relay` 的“会剥离 82”写成通用属性 → 实测只有 split relay 剥离，普通 relay 既不注入也不剥离（[验收:143](./acceptance.md#L143)）；④用诊断条目（报告字段）的记录去顶替 ①②③ 的回显义务 → 四元不匹配，`BEHAVIOR_RECORD_MISSING`；⑤把 ③（`server_state`）与 ①②（`wire_bytes`）写进同一记录 → 违反 §4.1「一条记录一个单位」。

**giaddr 分模式。** 普通 relay 填**接收接口**地址；split relay 填 server-facing 且必须同时携带 link-selection，仅用于明确支持它的 server（[RFC 1542 §4.1.1](https://www.rfc-editor.org/rfc/rfc1542.txt)、[RFC 3527 §3](https://www.rfc-editor.org/rfc/rfc3527.txt)、[研究:132](./research/adr-005-primary-source-evidence.md#L132)）。

**O（本文核对时的历史观察）。** [需求:33](./requirements.md#L33) 与 [验收:143](./acceptance.md#L143) 当时写“client-facing 转发在 giaddr 为零时设置自己的 server-facing 地址”，与上述分模式结论相反；该句正是研究 §2.3 指出的“把 split 行为写成通用规则”。本文当时只登记（§11 第 1 项）；后续 owner 已修正为普通填接收接口、split 填 server-facing+link-selection。

### 8.3 缺用户确认的缩项：`bridge-interface`

**O。** [矩阵:168](./capability-matrix.md#L168) 把 `bridge-interface` 列在“仍待用户确认”档：缩减可观察能力，确认前不计入已覆盖、也不计入缺口豁免。**O。** 原型把它建成 kind=缩项候选、category=明确不支持、理由“forges the ingress interface identity”，授权为空（[fixtures.py:180-200](../.scratch/adr-005-coverage-demo/coverage_demo/fixtures.py#L180-L200)）。

| 步骤 | 内容 |
| --- | --- |
| 声明形状 | 一条 `ScopeReductionClaim`（§4.7）：`requirement_key=dhcp4.bridge_interface`、`intent`、`category=explicit_unsupported`、`reason`（forges the ingress interface identity）、`evidence`、`authorization=None`、`decision_id` 尚未产生 |
| **不带**的字段 | 不带 `behavior_key`/`mode`/`scenario`/`observable_surface`/`expected_result`（缩项不兑现行为，§4.7）；带这些字段反而会被判错形状 |
| 报告 | 条目**仍在分母**，`open=['dhcp4.bridge_interface']`，义务 `SCOPE_REDUCTION_UNAUTHORIZED`，证据状态与设计闭合分列（[README:145-159](../.scratch/adr-005-coverage-demo/README.md#L145-L159)） |
| 正确的“关闭”条件 | 同一 key 的缩项记录 + 落于可观察事实的理由 + **覆盖该删除的 `TransitionDecision`**（其 `decision_id` 被缩项记录引用）；证据级别的授权不能替代（[README:62-64](../.scratch/adr-005-coverage-demo/README.md#L62-L64)） |
| 与版本的关系 | 缩项一旦生效就是一次**缩分母**：派生差异会显示该条目被删除（`removed`）。此时需要**两件事**：①一条覆盖本次派生的 `TransitionDecision`；②该条目的 `ScopeReductionClaim`，其 `authorization.decision_id` 引用①。两者由同一个 `decision_id` 关联 |
| 需要缩项记录吗 | **是**——因为这是**实际删除**目标条目（`removed` 非空）。这是"只有实际删除才要求缩项"规则的那一支（§5.4） |
| 反例（必须失败） | 用一个“已审查”的署名冒充缩项授权 → 授权非传递；把缩项写成“参考没有 → 不需要” → 拒绝（[需求:61](./requirements.md#L61)）；用 `BehaviorFulfillment` 表达同一缩项 → `BEHAVIOR_CATEGORY_MISMATCH`（§4.3、§4.7） |

这条案例同时说明分母观：**未确认的缩项是覆盖缺口，不是目标豁免**。

**同一案例的对照（H2 的正例）：非缩项的保守变化不需要缩项记录。** 假设某版本的派生结果**没有** `removed`，只有：

- `statement_changed`：把 `dhcp4.option61.echo` 的 statement 从“回显 61”改成“按 RFC 6842 条件回显 61”——只是澄清；
- `baseline_changed`：参考基线前移一个 commit；
- `paths_removed`：删掉一条不再适用的组合路径。

三项都属 §5.3 第 4 条的保守范围（潜在缩分母），因此需要：**一条 `TransitionDecision`**，其七个变更集合与派生结果逐个相等。它们**不需要**任何 `ScopeReductionClaim`——没有条目被删，伪造缩项记录反而是错误形状（§4.7 禁带行为字段；不在 `removed` 里的缩项记录会被判 `SCOPE_REDUCTION_UNAUTHORIZED`，因为没有覆盖该删除的决定）。

**反例（必须失败）：** 只给 `TransitionDecision`、但在 `removed` 非空时不提供缩项记录 → `SCOPE_REDUCTION_UNAUTHORIZED`；反过来只给缩项记录、不给 `TransitionDecision` → `TRANSITION_UNCONFIRMED_SHRINK`；缩项记录引用的 `decision_id` 指向一个变更集合与派生结果不等的决定 → `CONFIRMATION_SCOPE_MISMATCH`。

### 8.4 一条组合路径：DHCP 启动协调 ← 资源协调

**O。** 五要素原文见 [模型关系:81-88](./model-map.md#L81-L88)。**D。** 裁决时逐要素检查：

| 要素 | 该路径的内容（摘自模型关系） | 缺失时的后果 |
| --- | --- | --- |
| 生产者 | 启动协调产出 `BootDecision` 与启动资料；资源协调产出单一地址分配 owner 与 listener 占用计划 | 无法判定谁负责计划、谁负责落地 |
| 消费者 | 资源协调消费 listener/租约/资料需求；启动协调消费占用结果 | 无法判定失败归谁 |
| 交付的含义 | `decide` 只产计划，`prepare/reconcile` 才产生实际 socket/listener/租约 owner | 计划被当成已交付 |
| 失败传播 | `reconcile` 失败不得回写为“ACK 已发送”或“资料已交付” | 失败被静默成成功 |
| 合并 | 同一 `(namespace, 接口存在期, 地址族, 角色)` 只有一个地址分配 owner；ProxyDHCP 可并存但不分配租约；同 xid 的 NAK+ACK 必须产生显式冲突诊断 | 冲突被静默择一 |

**报告期望**：路径未提交 → `COMBINATION_PATH_MISSING`；提交但缺任一要素 → `COMBINATION_PATH_INCOMPLETE(subject=路径名)`。**反例（必须失败）**：只写生产者与消费者、把失败传播留给“实现时再说” → 必须被判缺要素。

### 8.5 TFTP 末包判据：U 的边界

**O。** [研究:361-365](./research/adr-005-primary-source-evidence.md#L361-L365)：参考的旧解释用**数据报字节数**判末包（516/512/524），而 RFC 1350 的两条 Verified 勘误在该数值上互斥；**RFC 2348 给出的块层判据是“收到 DATA 的数据长度 < 协商块大小即为末包”**，与数据报长度无关，且在块大小 = 512 时与 RFC 1350 的意图等价。**O。** [研究:394](./research/adr-005-primary-source-evidence.md#L394) 把冲突登记为 U，范围明确是“RFC 1350 两条 Verified 勘误”。

**D。** 因此这条不能写成“TFTP 末包判据整体是待用户裁决的 U”。三轴分开：

| 轴 | 本条的状态 |
| --- | --- |
| 规范结论（应采哪个判据） | **已明确**：块层判据（RFC 2348）；数据报字节数解释**不得**单引 |
| 冲突（哪个数字对） | 仅对**旧解释**保留冲突：`eid7167` 与 `eid4971` 互斥，不得任选其一作为合规判据 |
| Loimi 验证状态 | 未做报文级验证 → 证据轴 `source_only`/`unverified`，**不是** U 型目标缺口 |

**记录写法**：`observable_surface` = 线缆字节；`expected_result` = “DATA 数据长度 < 协商块大小即为末包；数据量恰为块大小整数倍时多发一个零长度 DATA 块”；`evidence` 引 RFC 2348 的块层句，**不**引 516/512/524 中任一数值作为判据。若某条记录仍以数据报字节数为判据，则为 `CLAUSE_SCOPE_MISMATCH` 或类别举证不足，而不是“允许的 U”。

**为什么这条重要。** 把已明确的规范判据登记成“待用户 U”，会让它长期停在证据轴上不产生实现义务；反之把 Loimi 未验证写成“规范未定”，会让验证工作失去落点。两者都是 U 语义被滥用的形态（§5.6）。

---

## 9. A / B / C 方案比较与被否决方案

三份方案都针对同一问题（ADR-005 的覆盖判据如何落地），差异在 seam 位置与可信输出。

| 维度 | A：增量三输入槽 | B：全量快照 + 自动分类 + 发布判定 | C：本文（版本对 + 兑现记录 + 四节报告） |
| --- | --- | --- | --- |
| interface | `submit(key, category, evidence) -> Verdict`、`coverage(pin, expected_keys)`（[engine_a.py:37-139](../.scratch/adr-005-coverage-demo/coverage_demo/engine_a.py#L37-L139)） | `CorpusGate.adjudicate(corpus, paths) -> GateReport`，含 `granted`（[engine_b.py:103](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L103)、[:282](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L282)） | `adjudicate(CorpusVersion, Claims, CompositionPaths, TransitionEvidence) -> 四节报告`（§2.1） |
| 输入槽 | 显式：参考锚点、规范条款、授权，各占一槽 | 全量语料 + 路径；类别可缺席 | 版本对（两快照或 Genesis）+ 结构化兑现记录 + 路径 + 仅审查/确认 |
| 变更从哪来 | 无版本概念 | 语料自带，未派生 | **module 从两份快照派生**；调用者无 diff 槽（§5.3） |
| 类别权威 | 调用者声明，模块只检查该类别义务 | 模块按证据形状推断（[engine_b.py:48-63](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L48-L63)） | 调用者声明；推断仅作建议且不授权（§3.2） |
| 行为兑现 | 单条声明 + 可选布尔 | 语料内声明 | 结构化 `BehaviorFulfillment`，同键合并/冲突规则显式（§4） |
| 分母 | 无固定分母，靠调用者提交的集合与 `expected_keys` 补 | 有全量语料，但无人守“语料完整性” | 固定分母 + 摘要 + 锚点 + 派生变更审查 + 缩项确认 |
| scope 与 evidence | 混在 `coverage()` 的 gap 分桶里 | 混在一个 `granted` 里 | 两轴分离（§6.2/§6.3） |
| 组合路径闭合 | 无（round 1 撤回“两个设计都有路径闭合”，[README:106](../.scratch/adr-005-coverage-demo/README.md#L106)） | 有路径检查，但可被“不提交”绕过 | 必需路径集合 + 五要素逐项 |
| U 的处理 | 只在某分支处理（round 1 撤回“U 在 A 中分离”） | 未作为独立轴 | 每类别都算缺口、不缩分母，且区分三轴（§5.6） |
| 失败模式 | 增量状态成为隐含全局；单条通过不代表集合闭合 | 错猜与正确声明读数相同；`granted` 被当成正确性证明 | 仍不能证明分母完整、兑现内容为真、历史真实、审查真实（§5.5） |
| 可依赖的结论 | 三输入槽与“观察面”思路被吸收进 C 的记录结构 | 全量快照与组合闭合被吸收 | 采用 |

**被否决的方案（连同理由）：**

1. **自动分类**（B 的核心）：报告没有“声明 vs 推断”的位置，错误猜测不可审计；实测中未声明类别时 B 自行推断并输出 `granted=True`。
2. **`ReleaseGrant`/单一发布判定**：两轮非作者验证推翻了早期版本的发布结论；只要名字是“授予”，它就会被当作覆盖正确性证明（[RESULT:69-84](../.scratch/adr-005-coverage-demo/RESULT.md#L69-L84)）。
3. **让调用者提供 diff**（含“把 transition 内嵌快照并给默认值”）：实测可造出“删条目 + 重算摘要 + 空 diff”而不触发变更义务（§2.1）。改为派生后此路径消失。
4. **用布尔表达行为兑现**（含 `keeps_compat_mode`）：实测可让一条声明额外兑现兼容键而无默认关闭证据（[model.py:568](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L568)、[core.py:111](../.scratch/adr-005-coverage-demo/coverage_demo/core.py#L111)）。
5. **把 U 当缩项的许可证**：等同于用“还没查”缩小目标，直接违反 [需求:46](./requirements.md#L46)。
6. **把组合路径当可选装饰**：路径是 ADR-005 对“有机结合”的唯一可验收落点（[ADR-005:13](./adr/0005-references-as-requirements-not-templates.md#L13)）。
7. **把裁决做成运行时服务**：引入全局状态与运行期依赖，把设计判断伪装成可观测性。
8. **用测试数量/变异数量当完备性论证**：53/53 只说明“这 53 个变异被抓到”（[RESULT:94-96](../.scratch/adr-005-coverage-demo/RESULT.md#L94-L96)），不是攻击面完备。

---

## 10. 迁移步骤

**D。** 迁移只产出设计材料，不写产品代码。每步都以“可评审产物 + 可核对变更”为完成标志；不可逆点显式标注。

| 阶段 | 动作 | 产物 | 完成判据 | 可逆性 |
| --- | --- | --- | --- | --- |
| M0 | 冻结词表：五层差异轴（§3.1）、四节报告与 code 表（§6.5）、五要素（§7.1）、四类观察面（§7.3）、记录九字段 + 兼容绑定（§4.1） | 本文 + [GLOSSARY](../GLOSSARY.md) 新词条 | 评审确认无新增术语冲突 | 可逆（只改文档） |
| M1a | **先隔离修正**：把既有材料里“一条登记承载多种类别”的条目先按类别拆开并核对各自举证（典型：保留 option 的旧口径，§11 第 9 项），此阶段**不建分母、不推进版本** | 修正前的差异清单 | 每条登记只有一个类别，且该类别举证可独立成立 | 可逆 |
| M1b | 建快照 v1：把已逐条修正的条目按固定 ID 收进分母，写 revision、参考 SHA、来源锚点、摘要；显式声明 `Genesis`、写明 `author` 并取得基线审查 | 快照 v1 + 基线审查 | 报告无 `AUTHOR_MISSING`/`GENESIS_REVIEW_MISSING`，每条能追到矩阵行与验收条目 | **不可逆点**：v1 一经作为起点被审查，后续版本都以它为 `previous` |
| M2 | **仅用于首版之后**：后续版本推进中发现新的 bundled 条目时，按类别拆成可举证的多条，module 派生差异，取得独立审查与用户确认。首版内的拆分一律在 M1a 完成，不走本步 | 后续快照 + 派生变更记录 | 报告显示派生差异已审查、确认的变更集合与派生集合相等（对照原型 v1→v2 的做法，[fixtures.py:913-969](../.scratch/adr-005-coverage-demo/coverage_demo/fixtures.py#L913-L969)） | **不可逆点**：拆分改变分母，回退需要新的变更记录 |
| M3 | 为每个条目补齐兑现记录：scenario、behavior_key/mode、intent、category 或 unchanged、observable_surface、expected_result、evidence；互补测试向量用不同 scenario 分别提交；缺字段的条目保持 open | 记录集 | 无 `INTENT_MISSING`/`SCENARIO_MISSING`/`OBSERVABLE_SURFACE_MISSING`/`EXPECTED_RESULT_MISSING`/`MODE_MISMATCH`/`BEHAVIOR_CATEGORY_MISMATCH`/`CONFLICTING_BEHAVIOR_RECORDS`；U 条目状态为 unverified/conflicted | 可逆 |
| M4 | 声明四条组合路径的五要素；把路径集合写进快照 | 路径集 | 无 `COMBINATION_PATH_INCOMPLETE`、无 `COMBINATION_PATH_MISSING` | 可逆 |
| M5 | 对每条 `compat_mode_default_off` 记录补齐四要素绑定（适用范围/默认关闭证据/影响/恢复） | 兼容绑定 | 无 `COMPAT_BINDING_INCOMPLETE`；默认路径负例可指认 | 可逆 |
| M6 | （可选）接入编写适配器 | 外部 adapter | 适配器结论与核心重算一致，且适配器不携带差异 | 可逆 |
| M7 | 冻结：把裁决作为设计评审的输入材料 | 评审包 | 评审记录引用具体义务与 subject | — |

**贯穿约束**：不改既有能力 ID、不改既有验收编号（[ADR-005:15](./adr/0005-references-as-requirements-not-templates.md#L15)）；不删除分母条目除非带确认的缩项；每次版本推进都由 module 派生差异，实质变更需独立审查（缩分母另需确认）；U 保持 U，缺失字段不补齐。

**M1a 与 M1b 分开的理由。** 若先建分母再拆分，第一次拆分就是一次缩分母变更，需要用户确认才能继续——而这本来只是把登记口径改对，不是范围决定。先隔离修正可避免把“修口径”伪装成“缩范围”。因此**首版内的拆分只在 M1a 完成**；M2 只服务“首版之后新发现的 bundled 条目”，两者不重复执行同一次拆分。

---

## 11. 已登记的不一致（本 context 发现，不越权修改）

以下均在阅读中核对，**本文不修改**任何一条；处置由对应文件 owner 决定。行号为核对时点。

| # | 位置 | 观察 | 影响 | 建议处置 |
| --- | --- | --- | --- | --- |
| 1 | [需求:33](./requirements.md#L33)、[验收:143](./acceptance.md#L143) | 写“client-facing 转发在 giaddr 为零时设置自己的 server-facing 地址” | 与研究 §2.3 结论相反：普通 relay 应填接收接口地址，server-facing 仅用于带 link-selection 的 split relay（[研究:132](./research/adr-005-primary-source-evidence.md#L132)） | 由两份文件 owner 按分模式改写；本文案例已按分模式写。**后续已完成该修正，并加入未知子选项默认回显及 hop=16/17 验收** |
| 2 | [矩阵:183](./capability-matrix.md#L183)、[ROADMAP:11](../ROADMAP.md#L11) | “DHCP 族 77 + DNS 族 119 = 195” | 77+119=196，与 195 不符；[DHCP 总账:41](./research/dnsmasq-dhcp-surface.md#L41) 写“77+118=195”，[DNS 总账:5](./research/dnsmasq-dns-surface.md#L5) 写 119（97+22） | 以 `opts[]` 实际计数为准统一；本文不以任一方作分母。**后续复核已定位唯一重复项 `dynamic-host`：现由 DNS 总账唯一记账，DHCP 保留交叉引用；修正后为 76+119=195，源码提取验证无重复、无遗漏** |
| 3 | [审计:145](./documentation-audit.md#L145) vs [:195](./documentation-audit.md#L195) | 一处记 53 个 ID、166 个向量，一处记 61 | 审计自述“按各时点保留、不改写为累计值”，因此不算错误，但引用必须带时点 | 引用一律写“2026-11-25 复核 61” |
| 4 | [独立审计:71](./research/dnsmasq-integration-audit.md#L71) | 称 ROADMAP R1.1 ⑤ 与 design-evolution「必须保留的张力」段“仍写 P/U、未裁定” | 实测两处均已写“已裁定均纳入”（[ROADMAP:144](../ROADMAP.md#L144)、[设计演进:205](./design-evolution.md#L205)），且全仓检索无该“未裁定”措辞 | 该条注记已过期，由 owner 收回；本文不据此判断范围 |
| 5 | [需求:56-61](./requirements.md#L56-L61)、[DHCP 总账:27-37](./research/dnsmasq-dhcp-surface.md#L27-L37)、[DNS 设计:223-230](./models/dns/design.md#L223-L230) | 四类差异、五值取用判据、导入四类三套词表并存 | 同一差异可能被记到不同轴；“照搬语义/需转换/有意差异”有被当类别使用的风险 | 本文固定差异轴与导入轴的分工（§3.3）；不删除既有表 |
| 6 | [模型关系:77-114](./model-map.md#L77-L114)、[矩阵](./capability-matrix.md) | 声明四条组合路径，但没有版本化“必需路径集合”，矩阵无路径 ID | 路径可以“不提交”而不被发现 | 路径名沿用模型关系标题，随快照版本化；不新增能力 ID |
| 7 | [model.py:605-610](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L605-L610)、[engine_b.py:69](../.scratch/adr-005-coverage-demo/coverage_demo/engine_b.py#L69)、[model.py:629](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L629) 与 [:861](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L861)、[:517](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L517)、[:568](../.scratch/adr-005-coverage-demo/coverage_demo/model.py#L568) | 残留 `ScopeClosure.released`、legacy `GateReport.granted`、两个同名 `AdjudicationReport` 定义（后者遮蔽前者）、变更内嵌于快照、布尔 `keeps_compat_mode` | 与“无 released/granted”“变更由派生得出”“行为兑现结构化”不一致 | 本文 interface 不携带这些名字、内嵌槽与布尔；原型不在本次修改范围 |
| 8 | [研究:3](./research/adr-005-primary-source-evidence.md#L3) vs [矩阵:5](./capability-matrix.md#L5) | 两套证据标记（F/D/U 与 S/I/D/U/N/W），字母 D 与 U 含义不同 | 混用会误读强度 | 引用必须写明用哪套（§0.1） |
| 9 | [需求:58](./requirements.md#L58)、[验收:153](./acceptance.md#L153) | 两处把“服务端保留 option 静默跳过”作为**单条规范修正**的范例，并要求 Loimi 改为“配置期统一显式拒绝” | 与[研究:163-168](./research/adr-005-primary-source-evidence.md#L163-L168) 冲突：该项必须拆成四类——表 3 明文禁（55/57/0/255，合规）、服务器合成（58/59/81，校验属新增语义）、表 3 允许但 Loimi 选禁配（52，属设计选择，不得引条款）、配置层偶然不一致（属新增语义）；把整项当一条规范修正会反向制造偏离 | 由两份文件 owner 按四类改写；在 M1a 阶段先隔离修正，再建分母（§10） |
| 10 | [研究:102](./research/adr-005-primary-source-evidence.md#L102)、[研究:361-365](./research/adr-005-primary-source-evidence.md#L361-L365) | 研究已把“未知子选项诊断”写成**可选**、把末包判据写成**已明确的块层判据**，仅旧的数据报字节数解释保留冲突 | 上一版设计把诊断升格为义务、把块层判据写成待用户 U，与来源不符 | 已在 §8.2 与 §8.5 改正；此处保留登记以便复查 |

---

## 12. 测试与外部证据审查策略

### 12.1 机械层（可自动断言）

**D。** 每个规则至少一对正/负控制，断言精确集合与 `(code, subject)`，不接受“只断言 blocked”。

| 测试类 | 必须能失败的输入 | 依据 |
| --- | --- | --- |
| 类别准入 | 规范偏离条目被声明为新增语义；无类别声明 | [README:52-54](../.scratch/adr-005-coverage-demo/README.md#L52-L54) |
| 兼容捷径 | 只用 compat 记录关闭规范偏离 | F1（[README:112](../.scratch/adr-005-coverage-demo/README.md#L112)）；行为键定义见 [README:55-58](../.scratch/adr-005-coverage-demo/README.md#L55-L58) |
| 兼容绑定 | compat 记录缺适用范围/默认关闭证据/影响/恢复任一项 | §4.5；对照 [rules.py:516-543](../.scratch/adr-005-coverage-demo/coverage_demo/rules.py#L516-L543) |
| 证据缺口 | level=U 或带 unknowns 仍尝试闭合 | F2（[README:113](../.scratch/adr-005-coverage-demo/README.md#L113)） |
| 结构必需字段 | 空 `intent`、空 `scenario`、空 `observable_surface`、空 `expected_result` 仍尝试闭合 | §4.6 |
| 交叉约束 | 用规范修正类别产出 `compat_mode_default_off` 记录；用缩项类别产出任何行为键 | §4.3 |
| 记录冲突 | 同分组键给出互斥 `expected_result` / `category` / `intent` / `compat_binding` | §4.2 |
| 互补向量 | 把带 61 / 不带 61 / `chaddr` 全零写成同一 scenario 而互相冲突 | §4.2 |
| 证据合并 | 一条 W 级证据与一条 U 级证据合并后按 W 记 | §4.2（取最坏） |
| 缩项形状 | 用 `BehaviorFulfillment` 表达缩项；用 `ScopeReductionClaim` 兑现行为键；缩项记录携带 `behavior_key`/`compat_binding` | §4.7 |
| 必需单位 | 条目声明三个场景但只交一个（option 61 反例 A）；把两个场景写成同一 scenario；快照内声明重复四元 | §5.1、§4.4 |
| 变更派生 | 删条目 + 重算摘要 + 声明“无变更”；改 kind；改 statement；换锚点；换基线；删路径；**`required_behaviors` 少一个 scenario** | §2.1 的复现、§5.1 与 [RESULT:45-52](../.scratch/adr-005-coverage-demo/RESULT.md#L45-L52) |
| 作者与自审 | 缺 `author`；`reviewer` 与 `current.author` 同名 | §2.1、§5.4 |
| 起点与缺前版 | 无前版且未声明 Genesis；声明 Genesis 但无基线审查 | §5.3 |
| 审查绑定 | 审查只覆盖当前摘要、不覆盖派生差异或前版；伪造摘要 | F3（[README:114](../.scratch/adr-005-coverage-demo/README.md#L114)） |
| 决定绑定 | 决定单的三方摘要不符；七个变更集合少一项；同一输入内两个同 `decision_id`；`Genesis` 却要求决定 | §5.4 |
| 决定与缩项分工 | `removed` 非空但只给决定、不给缩项（反例）；非删变化却伪造缩项（反例）；缩项引用的决定变更集合与派生不等（反例）；正例：非删保守变化只给决定即可 | §5.4、§8.3 |
| 空断言 | 不提交路径却断言某类别被拒 | F4（[README:115](../.scratch/adr-005-coverage-demo/README.md#L115)） |
| 组合 | 逐要素丢弃 | §8.4 |
| 类别举证余项 | 缺条款（`MISSING_NORM_CITATION`）、缺参考位置（`MISSING_REFERENCE_ANCHOR`）、缺可观察差异（`MISSING_OBSERVABLE_DIFF`）、捆绑多类别（`SUBCLAIM_MISSING`）、行为键未满足（`BEHAVIOR_KEY_UNSATISFIED`）、缩项落在非缩项候选条目（`SCOPED_REQUIREMENT_MUST_BE_UNSUPPORTED`） | §1.2 步 10、§3.1、§4.4 |
| 义务归属 | 同一 code 出现在两节；表外 code | §6.5 |

**O。** 原型当前：142 个 unittest、精确报告校验脚本、53 个变异全部被抓（[RESULT:13-18](../.scratch/adr-005-coverage-demo/RESULT.md#L13-L18)）。**D。** 这些数字只作“这组测试能失败”的证据，不作完备性论证（§9 被否决方案 8）；本版新增的记录形状与派生变更还需各自的正负控制。

### 12.2 语义层（只能人审）

1. **条款回核**：每个规范修正记录回到一手条款，核对强度（MUST/SHOULD/MAY）、适用范围、更新关系（[研究:7](./research/adr-005-primary-source-evidence.md#L7) 记录的十一处强度修正即为此类）。
2. **类别真实性**：由非作者判断“这真是规范偏离吗”，机械层不能判（§5.5 第 4 条）。
3. **分母完整性**：对照矩阵行、验收条目、leaf 总账逐项核“有没有漏”，机械层不能判（§5.5 第 3 条）。
4. **兑现内容真实性**：`expected_result` 是否写对、观察面是否选对、证据是否引对——这是 §5.5 第 8 条，机械层只能查字段齐全与结果自洽。
5. **历史真实性**：两份快照是否就是真实历史、`previous` 是否被改写过（§5.3、§5.5 第 9 条）。
6. **审查真实性**：由流程保证（谁审、何时审、审了什么），报告只能记“有署名、覆盖了哪些摘要”。

### 12.3 外部证据（W 型）审查

**D。** 引用纪律沿用 [验收:186](./acceptance.md#L186)：每条 W 必须连带构建哈希、commit、用例名、重跑次数与证据边界；不外推到其他版本/发行版/真实固件；不引用本地克隆或临时脚本作资产。

**O。** 本轮所有 W 均指向单一构建 `dhcpv4pxe=123ea6d6…c60cca` 或 `minimal=49008f26…c0b49`，且合成报文、单 netns，不构成真实固件证据（[验收:188](./acceptance.md#L188)、[研究:387-397](./research/adr-005-primary-source-evidence.md#L387-L397)）。

### 12.4 本设计自身的审查

**D。** 本文件的可评审性判据：①每条 D 都能被一条反例否决；②每条 O 都能按行号复核；③§11 的登记项不被本文当作已修；④不把 demo 当产品证据；⑤本版对 B1/B2/H1 的修复要点是**结构改变**（无 diff 槽、无布尔、字段必需），不是新增免责声明——评审应检查这三处是否真的没有旁路。

---

## 13. 未决项

### 13.1 需要用户决定（本文不代答）

下列问题本文**只写成可判定的问法，不给答案**；它们各自影响分母或差异轴，属于范围决定，不能由设计者代答。

1. **四个待确认缩项**（[矩阵:168](./capability-matrix.md#L168)）：`bridge-interface`、`read-ethers`/宿主全局文件、`dhcp-alternate-port`、`dhcp-luascript`/`dhcp-scriptuser` 的隔离面。确认则移出分母（带派生变更审查与版本确认），拒绝则继续留在分母。
2. **差异轴收敛**：是否接受“无差异 + 四类”为唯一差异轴，并让五值表的“照搬语义”只作记录用语（§3.3）。
3. **必需路径集合**：是否就取模型关系现有四条；新增路径是否必须走版本变更流程与用户确认。
4. **审查独立性门槛**：机械层只能查“名字不同、覆盖哪些摘要”；需要流程定义“谁有资格署名、最少几人、是否要求领域资格”。
5. **下游政策归属**：报告由谁解释为可发布/不可发布；本 module 不回答。
6. **保留 option 四类的处置口径**（§11 第 9 项）：52 的禁配是 Loimi 设计选择，需确认是否接受该选择；55/57/0/255 的禁用属条款要求，不需选择。
7. **U 型冲突的收敛路径**：RFC 1350 两条 Verified 勘误在外部收敛前，是否接受“只引块层判据、不引数据报字节数”作为长期口径（§8.5）。
8. **决定的授权范围**：谁有权签发 `decision_id`、一个 `TransitionDecision` 能否覆盖同一版本内的多处被删条目、是否需要外部决定登记册、以及“纯措辞整理也需决定”这一保守代价是否接受（§5.3 第 4 条、§5.4）。

### 13.2 证据状态（未测，不得外推）

- **真实固件未测**：真实 PXE ROM/UEFI/iPXE、真实 relay 硬件与二级 relay、真实 NAT、真实客户端接受度（[矩阵:183](./capability-matrix.md#L183)、[验收:188](./acceptance.md#L188)）。
- **无报文证据**：本文未发送、未抓取任何报文；全部 W 引用为转引。
- **Loimi 侧未验证**：不存在任何 Loimi 实现或运行观察，因此全部条目的证据轴最多为 `source_only`。这与“规范是否已明确”是两件事（§5.6）。
- **发行版编译配置未知**：DNSSEC/nftset/dbus/conntrack 是否编入仍为 U。
- **尚未闭合**：VLAN/overlay 范围、全部 leaf 语义、依赖许可、纯 Rust 数据面可行性、真实内核/性能差分（[矩阵:181](./capability-matrix.md#L181)）。

### 13.3 demo 的限制

**O。** 原型位于 `.scratch/`，而 `.scratch/` 被 [.gitignore:34](../.gitignore#L34) 忽略：它是可本地复跑的过程原型，不是仓库资产。其结论只能作为“这组检查能失败”的证据；它不实现任何 DHCP/DNS/TFTP 行为（[README:3-4](../.scratch/adr-005-coverage-demo/README.md#L3-L4)），也不校验覆盖声明为真，且本版所指出的 B1/B2 缺陷仍留在原型中（§11 第 7 项）。

---

## 14. 采用条件

本文可被接受为设计输入，当且仅当：

1. 评审确认 §2.1 的四输入、无 diff 槽、`author` 元数据、`Genesis` 与缺失前版区分成立，且 §6 的四节报告与 §6.5 的 code 表不引入发布判定；
2. §3.1 的差异轴与 §3.3 的禁映射被接受，旧词表按 §11 第 5 项处置；
3. §4 的记录字段（含 scenario）、五元分组键（含 `surface`）与合并/冲突规则、`category`×`behavior_key` 交叉约束、`Claims` 的两种形状、兼容四要素绑定被接受，且不存在布尔旁路；
4. §5.1 的分母构成与 **`required_behaviors` 四元单位**被接受（含“每个单位都要匹配”的闭合口径），且不新增能力 ID；
5. §5.3–§5.4 的完整字段派生（含 `required_behaviors_changed`）、保守缩分母判定、审查三方绑定、`TransitionDecision` 的范围/版本校验与“只有实际删除才要求缩项”的分工被接受，并接受 §5.5 的十二条不可证明项（含跨历史唯一性不可验）；
6. §7 的五要素与四类观察面被接受为组合与验收钩的输入；
7. §11 的十项登记各有 owner 与处置，且本文不被视为已修；
8. §13.1 的八项用户选择有结论。

在此之前，本文件是**提案**，不构成 ADR-005 的完成、不构成覆盖正确性证明，也不授权任何实现工作。本文**不**把自身状态改为 accepted：状态变更需要评审与用户确认，不是文档修订的副产品。

---

## 附：一页速查

| 问题 | 答案 |
| --- | --- |
| 谁在什么时候调用 | 设计评审/迁移准备时，由人带两份真实快照调用；不是运行时服务 |
| 输入 | 版本对（两快照或 Genesis）、兑现记录、组合路径、仅审查与确认 |
| 调用者能提交 diff 吗 | 不能；差异由 module 按**完整目标定义**规范化后派生并写入报告（§5.3） |
| 调用者能自述“已交付”吗 | 不能；只接受结构化记录（§4.1 九字段 + 兼容模式四要素绑定）；缩项走另一形状 `ScopeReductionClaim`（§4.7） |
| 一个行为键够了吗 | 不够；快照声明的是 `required_behaviors` **四元单位**，缺任一场景/表面即 open（§5.1、§4.4） |
| 用户决定与缩项是一回事吗 | 不是；`TransitionDecision` 授权一次版本推进，缩项只在实际删除条目时才需要（§5.4） |
| 自审怎么查 | 快照带 `author`；`reviewer` 与 `current.author` 同名即自审（§2.1、§5.4） |
| 决定能复用到别的版本吗 | 不能；决定绑定三方摘要 + 精确变更集合，越界会产生义务。同一输入内重复 `decision_id` 也会被报；**跨历史**是否重用不在本 module 能力内（§5.4、§5.5 第 11 条） |
| 输出 | 四节报告：CorpusReport（快照事实+派生变更+义务）/ Scope / Evidence / Composition；无 `released`/`granted` |
| 义务怎么找 | 每条 `(code, subject)`，只归一节；完整 code 表见 §6.5 |
| 能证明什么 | 记录形状齐全、每个 `required_behavior` 单位都有匹配、类别与行为键相容、证据缺口不闭合、合并取最坏、兼容绑定存在、缩项形状正确且仅用于实际删除、差异被完整派生并需审查、决定不越界、路径被检查 |
| 不能证明什么 | 覆盖正确、分母完整、兑现内容为真、历史真实、决定真实、`decision_id` 跨历史唯一、作者身份、语义强弱、审查真实、条款引对、类别为真 |
| U 怎么办 | 留证据轴，不缩分母，不构成已验证；并把“规范已明确 / 冲突仍在 / Loimi 未测”三轴分开 |
| 新旧词表 | 无差异 + 四类；照搬/需转换/有意差异不得静默映射 |
| 缺 intent/scenario/观察面/期望结果会怎样 | 各自产生 `INTENT_MISSING`/`SCENARIO_MISSING`/`OBSERVABLE_SURFACE_MISSING`/`EXPECTED_RESULT_MISSING`，条目保持 open，不得补默认值 |
