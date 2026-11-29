# 智能协作：MCP、Agent、证据与能力组合

状态：设计提案，未实现、未编译、未运行 MCP client、Agent 或验收。本文把 MCP 和 Agent 加到 Loimi 的既有自治模型上，不启动实现，也不以演示替代[完整覆盖目标](../../capability-matrix.md)。固定能力 ID 为 **A-ASSIST-01**；术语见[本域词汇](./GLOSSARY.md)，架构取舍见 [ADR 0006](../../adr/0006-mcp-external-agent-composition.md)。

- **F**：实际读取的 MCP 官方规范事实，只说明协议能力，不证明 Loimi 已实现。
- **D**：Loimi 候选合同；操作名和 schema 是语义设计，不是冻结 ABI。
- **U**：部署、互操作、预算或运行证据尚未闭合。

## 1. 结论：Agent 扩大搜索与编排，深模块保证语义

**D。** 首选主线不是聊天式运维，而是：

> **目标 → Agent 行动提案 → owner 校验的 typed plan → 可判定预检与授权 → 分域执行 → 独立证据 → 可复用 runbook。**

Agent 负责不固定部分：理解目标、发现能力、组合计划、生成反例和 fixture、根据证据缺口选择下一步、解释差异。Loimi 负责可固定部分：schema、身份与授权、owner 规则、revision/CAS、预算、协议提交点、实际执行、业务结果和证据完整性。

关键决定：

1. MCP server 是管理、诊断和智能协作的外部 adapter，不运行模型，不实现网络、DNS、出口、TLS、协议或业务规则。
2. Agent 是受限管理调用者，不是领域 owner；`TaskId/RunId` 只作协作与审计关联，不替代任何领域 ID 或 revision。
3. 不增加 `assistance.invoke(prompt, GlobalContext)`。它若只转发既有 interface，就是浅层 pass-through，并会重建万能上下文袋。
4. Agent 的文本、MCP progress/notification、工具返回成功、native task 完成都不是领域效果证明；权威 receipt、诊断记录和独立验证才可支持结论。
5. 源码草稿、构建、签名、native prepare/publish、协议 consumer 启用和业务激活是不同阶段，不合并为“应用制作成功”。
6. 这里的 Agent 是管理/研发助手，不是上网设备代理；普通无 CA 网关、拓扑和业务存储归属均不变。

## 2. F：MCP 能提供什么，不能证明什么

本设计实际读取 **MCP 2026-07-28** 的以下官方规范：

| 协议事实 | 对 Loimi 的约束 |
| --- | --- |
| [Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) 支持 input/output JSON Schema、`structuredContent`、resource link；tool annotation 不可盲目信任，服务端须校验输入、授权和限流 | 用封闭 typed schema 返回结构化摘要；大对象走受控 resource。工具描述和 Agent 判断都不构成授权 |
| [Resources](https://modelcontextprotocol.io/specification/2026-07-28/server/resources) 以 URI 提供文本或二进制上下文，支持读取与更新订阅；规范要求校验 URI，并对敏感资源实施访问控制 | 计划、receipt、证据页、录制 manifest 和制作产物都可具名读取；**Loimi 加严为每次访问重核权限**，URI/句柄不是 capability |
| [Progress](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/progress) 只是请求进度的可选通知 | `progress=100` 不推出配置已应用、录制已封口、插件已启用或业务已提交 |
| [Cancellation](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/cancellation) 存在完成竞态，不能取消的请求可忽略取消 | MCP 请求取消只停止等待；领域停止另走显式 cancel，并保留晚到效果和 unknown |
| [授权安全](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization/security-considerations)与[安全实践](https://modelcontextprotocol.io/docs/2026-07-28/tutorials/security/security_best_practices)要求 audience 校验、禁止 token passthrough、最小 scope，且 state handle 不是认证 | 每次调用重核管理身份、委托和资源权限；上游凭证独立取得，不透传入站 token |

**D。** 不依赖 MCP Tasks、sampling、elicitation 或 prompts 才能完成正确性路径。未来可用它们改善交互，但 Loimi operation resource 才是管理效果的权威视图，人工授权仍须由管理入口认证。

## 3. 责任与深 module

```mermaid
flowchart LR
    U[用户 / 操作者] --> H[Agent host：推理、工具选择、确认]
    H -->|MCP| M[MCP server adapter]
    M --> A[智能协作装配：任务、验证、runbook]
    M --> MG[管理 plan / execute / inspect]
    M --> D[诊断 query / watch / record / replay]
    A --> W[应用制作工坊]
    MG --> O[各领域 owner]
    D --> E[证据、缺口与受控回放]
    W --> C[源码 / fixture / 构建与包候选]
    O --> R[各自 operation / 实际效果]
    R --> V[独立验证]
    E --> V
    C --> V
    V --> A
```

| Module / 角色 | Interface 与 Depth | 明确不拥有 |
| --- | --- | --- |
| Agent host / client | 理解目标、选择最少工具、呈现计划与风险、控制模型上下文、保存 operation key；可用多个 Agent 并行调查 | 不伪造 revision/receipt，不自行签发 grant，不把上下文中的“成功”当事实 |
| MCP adapter | 协商版本/能力、认证、封闭 schema、分页/限流、operation/resource 映射、取消与重连翻译 | 不推理、不实现领域规则、不暴露任意文件系统或 shell |
| 智能协作装配 | 管理协作任务、行动提案关联、验证规范、证据依赖、runbook 与受控实验；隐藏跨步骤恢复和证据组合 | 不接管领域 operation、协议状态、业务存储或扩展运行代 |
| 管理装配 | 沿用 `plan/execute/inspect`；认证管理身份、签发/消费 grant、持久化操作账本并组合分域结果 | 不把协作任务变成全系统事务 |
| 诊断 | 沿用 `query/watch/record/replay`，提供表示层、时钟、coverage/gap、水位和封口 | 不因 Agent 请求自动解密、扩权或判定业务成功 |
| 应用制作工坊 | 管理独立工作区、源码/fixture 候选、依赖与构建记录、验证材料、包提案和 digest | 不持生产签名认可，不直接 publish runtime 或启用 consumer |
| 领域 owner | 校验 typed 输入、预算和 revision，执行并返回本域终态和恢复项 | 不理解 MCP 对话、Agent prompt 或统一 Session |

**删除测试。** 删除 MCP adapter 后，每个 host 都要重复实现认证后的 schema 暴露、幂等映射、证据分页和取消恢复；删除智能协作装配后，任务委托、验证依赖、runbook 续接和实验守卫会散入各 Agent 脚本。删除一个仅转发 prompt/context 的万能 module 不会令这些复杂度重新出现，因此不采用它。

## 4. 对象、身份与完成语义

| 对象 | Owner 与必需内容 | 不能替代 |
| --- | --- | --- |
| 协作任务 | 智能协作装配；请求者、Agent 委托、目的、允许范围、敏感级、预算、状态和关联引用 | 全局工作流、业务事务 |
| Agent 运行 | 智能协作装配；host/Agent 身份、输入输出摘要、模型/工具信息（能取得多少记录多少）、消耗与终止原因 | 领域 operation、扩展运行代 |
| 行动提案 | Agent 产生、智能协作装配保存；owner-specific typed intent、目标、证据假设、风险和待决项 | 已校验管理计划、执行授权 |
| 管理候选计划 | 管理与各 owner；规范化输入摘要、依赖 DAG、expected revisions、生效方式、预算、验证规范、不可逆点 | 自然语言意图、永久可执行票据 |
| 执行授权 | 管理准入；approver、Agent/task、plan digest 或低风险 envelope、精确目标/材料、数据范围、次数和有效期 | CA 信任、发布者信任、应用认证 |
| 验证报告 | 非作者验证者署名，管理准入保存；candidate digest、check/evidence refs、结果和限制 | 作者自评、没有实际检查背书的通过声明 |
| 协作证据 | 智能协作装配只保存引用；实际 receipt/记录/报告仍归管理、诊断、owner 或验证者 | Agent 文本、自报成功、统一业务事实 |
| 制作产物 | 工坊；source/base/diff、依赖、fixture、构建环境、验证报告、manifest/image digest 与签名状态 | 已认可 ArtifactId、已发布 GenerationId |
| Runbook / 实验 | 智能协作装配；typed steps、guard、预期证据、停止/恢复、基线、变量和适用范围 | 可盲重放脚本、跨域总回滚 |

任务 phase 只用于导航：`active / waiting_for_approval / waiting_for_evidence / takeover / closing / closed`。结果另分轴报告：

- 回答是否覆盖原问题，哪些部分仍 unknown；
- 各管理操作的 accepted/persisted/applied/compensated/needs_recovery；
- 录制 coverage、持久水位和封口；
- 制作物的源码、构建、独立验证、签名、runtime publish、consumer 启用和业务验证状态；
- 尚存任务、资源、外部副作用及恢复事项。

因此“协作任务 closed”不掩盖部分失败，“Agent run returned”也不等于验证通过。

## 5. MCP 外部 seam

### 5.1 小 interface

**D。** 候选 tool 名如下；真正的版本化单元是各自 schema，不因 MCP 协议升级而自动改变 Loimi 语义。

| Tool | 输入 → 输出与副作用 |
| --- | --- |
| `loimi.inspect.v1` | 有界 typed query、operation key/ID 或 watch 选择 → snapshot、摘要、operation/stream URI 与 cursor；读取敏感范围另核授权 |
| `loimi.plan.v1` | 封闭式 owner typed command、目标、expected revisions 与验证要求 → plan URI、semantic digest、依赖、预算、生效方式和不可逆点；不得执行生产或 native prepare |
| `loimi.material.v1` | 工坊候选的 `begin/chunk/seal/cancel` 上传 → 绑定 workspace、media type、长度和实际 bytes digest 的 MaterialRef；分块限长、逐块校验并记录授权，不是任意文件写入 |
| `loimi.execute.v1` | plan digest、operation key、grant 与精确材料引用 → accepted receipt 和 operation URI；首个副作用前持久化账本，执行时重核所有前置条件 |
| `loimi.cancel.v1` | operation/recording/candidate/task 引用 → 当前已知效果、剩余工作和 resource URI；只请求合作停止 |

任务创建、grant 签发和人工接管由用户侧管理 interface 完成，Agent 不借 model-controlled tool 给自己创建权限。独立验证者使用自己的委托与同一 seam；作者和验证者身份不可互换。

**制作与验证的提交 seam。** Resources 只读；材料和报告经下列 owner typed command 进入 `plan/execute`，不能靠写 resource URI 假装提交：

1. `workspace.create`：以工作区用途、隔离环境和预算形成计划，execute 后返回空工作区及其初始 revision。
2. `material / workspace.put_candidate`：向已存在工作区上传并 seal 实际 bytes，再以固定 workspace revision、MaterialRef 和用途形成计划；execute 才写入源码、fixture、文档候选。
3. `workspace.build / workspace.run_check`：计划绑定 source/dependency digest、构建环境和预算；execute 返回实际命令、环境、日志、产物 digest 与检查 operation。
4. `package.propose`：只形成包与签名请求，不产生发布者认可或 runtime publish。
5. `verification.submit`：非作者验证者以自己的 grant 提交 `subject_candidate_digest、check_refs、evidence_refs、result、limitations`；管理准入记录其身份并返回 `verification/{id}`。高风险候选要求 submitter 与作者不同，报告必须引用可重查的检查，不允许只交“我认为通过”的文本。

上述 command 都有封闭 schema、预期 workspace/candidate revision、各自 operation 和副作用分类。MaterialRef 只证明固定内容，不证明可信或验证通过；上传、写入、构建、测试、报告提交分别审计，任一阶段都不附带后续阶段授权。

Resources 至少表达：

- `loimi://v1/manifest`：installation、MCP/schema 兼容、commands/queries、限制、保留和 unsupported/disabled/unavailable；
- `tasks/{id}`、`plans/{id}`、`operations/{owner}/{id}`、`verification/{id}`、`runbooks/{id}`；
- `streams/{id}/pages/{cursor}`：有界证据页，带 producer incarnation、表示层、时钟、水位和 coverage/gap；
- `recordings/{id}/manifest` 与受控对象 chunk；
- `workspaces/{id}/artifacts/{digest}`：源码、fixture、报告或包候选。

所有公共 payload 使用封闭 discriminated union、固定 `kind` 和 `additionalProperties:false`。公共 envelope 只含 task/caller 关联、目标、必要 revisions、operation key 与 digest；owner payload 保持本域类型，不接受任意 `facts/actions` map。MCP protocol version、Loimi schema、各 owner revision 和扩展 generation 分别版本化。

Tool result 以 `structuredContent` 返回摘要、引用和限制；人类可读 text 只是展示。大段流量正文、源码树、录制和二进制不得塞入 tool result，只能按授权读取有界 resource page/chunk，并带 digest、范围、脱敏和保留信息。

### 5.2 正常、失败与重连

1. 初始化并协商能力，读取 manifest；只向模型提供当前任务所需 schema。
2. `inspect` 取得实际状态和各 owner revision；缺失保持 unknown。
3. Agent 提交 typed 提案，`plan` 让 owner 生成不可变候选；自然语言批准不能代替 plan digest。
4. 管理入口展示规范化语义差异、成本、敏感范围和不可逆点，签发 grant。
5. `execute` 记账并返回 receipt；随后以 operation resource 为权威。通知只提示重读。
6. 证据流断线、cursor 过期或通知丢失后，先查 operation，再取 snapshot 续接；gap 不补造。
7. execute 响应丢失时用原 caller/installation 下的 operation key 查询；同 key 异摘要冲突，不换 key 盲发。
8. MCP 请求超时/取消不自动取消领域 operation；需要停止时显式 `cancel`，等待 owner 确认停点。

## 6. 授权、内容与验证

### 6.1 精确授权与低风险 envelope

| 动作 | 默认准入 |
| --- | --- |
| 能力发现、脱敏聚合、非敏感元数据 | 可包含在任务级有限委托中 |
| 纯源码/设计草稿、无代码执行的静态 fixture | 独立工作区与任务预算；不附带构建或加载许可 |
| 敏感正文读取/导出、选定录制、外部只读请求 | 按目标、数据范围和保留显式授权 |
| 依赖获取、build script、在线 replay、生产 apply/reconcile、外呼或外部写入 | 精确计划、预算、恢复方案与人工 grant |
| native prepare/publish/retire、生产 consumer 启用、TLS 终结范围、凭证管理、独占迁移 | 精确 artifact/closure/target/revision 的高风险 grant；作者与验证者分离 |
| 生产签名 | 外部发布流程独立批准；Agent 只准备签名请求，不自动取得钥匙或发布者认可 |

**D。** 为减少低风险重复确认，可授予参数化 **envelope grant**：仅用于 owner 能确定性判定的有界只读查询、非生产隔离工作区内的离线 fixture，以及限定诊断计划。每个派生计划仍记录 digest，并在执行时证明目标、动作、数据范围和预算均在 envelope 内。**任何生产配置变更，即使可逆、幂等且无外部副作用，也只能使用精确计划与授权。** 网络 apply、native 生命周期、TLS 范围、schema 迁移、在线 replay、主动业务命令或含 unknown/不可逆副作用的动作同样不得进入持续授权。

### 6.2 不可信内容与提示注入

候选敏感级别为：`S0` 非敏感元数据、`S1` 内部拓扑/标识、`S2` 正文/Cookie/业务数据、`S3` 凭证、私钥或高敏导出。该分类只用于 Agent 管理路径，具体字段归类和外部模型政策仍为 U。

**接收方与再导出合同。** 每个 Agent host 先登记 `HostPrincipal、trust_domain、允许的接收模型/用途、保留政策和 onward-export 能力`。含 S1–S3 内容的 MCP tool/resource 响应本身就是一次向该 host 的交付：授权必须绑定接收 host、用途、字段/范围、保留和是否允许再导出，adapter 记录实际响应的 digest、范围和接收方。未获相应授权时，响应不得含 S2/S3 字节，只能给安全摘要或拒绝，并留下审计。

数据到达 host 后的模型调用或 URL 外发已超出 MCP server 的直接控制点。只有具名 host 出口控制 adapter 能强制执行并返回独立证据时，Loimi 才可报告后续阻断结果；否则只能报告“已交付给该 host，后续外发未由 Loimi 验证”，不得宣称 server 拒绝或记录了外部发送。内部分析在无正文授权时只能继续使用脱敏摘要，或改用另行批准的受控分析 adapter。

- 流量、日志、网页、源码和模型文本都是带来源的数据，不能直接填写 approver、grant、plan digest、目标权限或验证结论。
- 内容可以驱动既定策略内的分析；若启发新外呼、新目标、新材料加载或敏感导出，必须重新经过 plan 和准入。
- 控制与内容分通道，默认只向 host 提供安全摘要；向 host 交付 S2/S3 内容及其后的跨边界再导出分别按上述接收方合同授权和记录。
- 确认界面展示 owner 生成的语义差异，而非只展示 Agent 摘要；不自动展开 active 内容或抓取其中 URL。
- MCP 无法强制模型“不被注入”。真正收口是服务端确定性授权、精确目标/revision、预算、签名准入和独立验证。
- Agent 管理路径的权限控制不宣称给 trusted native 增加 sandbox；离线 fixture 仍是合作合同。

### 6.3 独立验证

验证规范随计划冻结：证据来源、freshness、coverage、功能守卫和允许结论。作者 Agent 不能签发自己的验证报告；高风险制作和变更由非作者验证者及确定性检查共同验收。多个 Agent 的意见冲突不能用多数投票消除，必须回到 owner receipt、可重现实验或保留分歧。

## 7. 三条核心正常路径

### 7.1 流量分析

1. 明确问题、目标范围、所需表示层和时间/观察窗口；“分析流量”本身不授权正文导出或 TLS 终结。
2. 先查询已有指标、流记录、日志及 coverage，避免不必要的新录制。
3. 需要录制时，plan 固定观察点、packet/stream/datagram/协议层、方向、选择器、内容策略、预算、保留和停止方式；获批后 execute。
4. Agent 维护观察事实、竞争假说和 unknown；选择能区分假说的最小下一步，而不是默认全量 sysdump。
5. 每条结论区分 owner 直接观察、Agent 推断和因 gap/密文/截断/缺依赖不能判断的部分。
6. stop 等待 flush/drain 和封口；缺尾只能保留 incomplete/needs_recovery。
7. 若需修复，另起变更 plan/grant，不能用分析任务的读取授权直接修改网络或应用。

### 7.2 制作应用与协议接入

1. 固定目标协议、承载、支持子集、framing、双向状态、确认/重试、提交点、业务身份/存储和 SDK 版本；不创建统一 Account 或 Exchange。
2. 工坊通过 `workspace.create` 建立独立工作区；Agent 以 `material` 上传并 seal 源码、fixture、副作用清单和文档，再以 `workspace.put_candidate` 写入候选。纯文本草稿不等于代码已执行。
3. 依赖获取、构建脚本和测试执行按实际环境授权，经 `workspace.build / workspace.run_check` 记录命令、环境、依赖、输入和产物 digest；构建环境隔离强度为 U。
4. 非作者验证者通过相同协议 interface 检查正常、畸形、分片、重传、升级、背压、失败与恢复，再以 `verification.submit` 提交归属自己的报告和检查引用；未来动态能力还须真实签名 `cdylib` 和生命周期证据。
5. 工坊生成包提案和签名请求。外部发布者认可后，扩展运行时按实际 bytes、依赖闭包和平台基线独立准入。
6. native prepare/publish 与协议计划发布、consumer 启用、业务 schema/自动化激活分别授权和验收；open 后 ABI 拒绝仍须承认装载期初始化可能已发生。
7. 最终分报“源码/构建/独立验证/签名/runtime/consumer/业务”结果，任何一层不能代称全部完成。

### 7.3 调试问题

1. 登记症状、期望、影响范围和已有 operation；初步判断只是假说。
2. 收集各 owner 状态、配置 revision、扩展 generation、应用业务结果和诊断 coverage。
3. 为每个假说写支持证据、矛盾证据及可区分它们的最小实验。
4. 优先离线受控 replay；缺前态或依赖时报 partial/unreproducible，不偷偷在线重发。
5. 新录制、在线探针、外呼和配置变更重新 plan/授权；执行时重核 revision。
6. 修复配置走所属 owner；修复插件重新进入完整制作与签名准入路径。
7. 独立验证原症状消失、功能守卫未破坏、无新增副作用，旧任务和资源按合同退出；证据不足就保留 unresolved。

## 8. 高杠杆机会地图

优先级表示设计与未来交付依赖，不表示本轮开始实现。

| 优先级 / 用例 | 组合的既有能力与新增支撑 | 可观察价值与硬门槛 |
| --- | --- | --- |
| **P0 跨域意图编译** | 管理 plan/inspect + 网络/DNS/出口/资源/协议/应用 typed interface；新增 capability manifest、证据绑定计划 | 减少人工跨域翻译与交接；owner 分别校验，计划不是总事务，生产执行另授权 |
| **P0 迁移/升级预检** | 导入导出、备份恢复、资源 observe/prepare、扩展 inspect、应用迁移与离线 replay；新增 SourceProfile、MigrationCoverage | 在执行前发现 leaf、秘密、兼容和恢复缺口；可解析不等于可恢复，未知目标环境不得给 ready |
| **P0 策略反例生成** | 各 owner DecisionTrace + typed fixture；新增 ConflictReport、CounterexampleFixture | 自动寻找网络硬约束×业务选择、DNS 多贡献、DHCP owner、TLS 条件和协议承诺冲突；Agent 不擅自决定优先级 |
| **P1 动态诊断** | query/watch/record/replay + operation receipt；新增 HypothesisGraph、取证预算和停止条件 | 用最少区分性观察缩小假说，控制采集量；证据不足必须允许 unresolved |
| **P1 可验证 runbook** | typed plan、operation、资源恢复、诊断查询；新增 guard/evidence/stop/recovery | 把一次成功操作沉淀为可重解析资产；复用先 inspect/replan，unknown 不盲重放 |
| **P1 证据失效与最小重验** | 各 owner revision/watch、artifact digest、producer incarnation；新增 EvidenceDependencyGraph | DNS 到期只影响相关投影，插件撤销只影响依赖闭包；避免全量重验和历史结论永久化 |
| **P1/P2 协议接入工厂** | typed 承载、协议 SDK、fixture/replay、扩展签名与生命周期；新增 ProtocolOnboardingSpec | 一次生成 adapter、支持子集、异常 fixture、manifest 和差分用例，而非只生成 parser；生成代码不算验证 |
| **P2 性能/成本优化** | 指标/profile、出口健康、typed knob、应用权威用量；新增 OptimizationEnvelope | 固定基线和功能守卫后搜索跨层候选；不混加计量单位，不用采样补造精确费用 |
| **P2 按工作单位 canary** | 协议 admission/快照、扩展 consumer、网络选择、诊断对照；新增 CanarySpec | HTTP 可按新 Exchange，MQTT 等按连接/session；abort 停新工作，不伪称在途和外部效果回滚 |
| **P2/P3 多 Agent 分工** | 各领域只读调查、独立复核、证据引用和任务 scope | 并行搜索、独立反例；写操作仍单 owner，角色名不授予权限，矛盾不靠投票裁决 |
| **P3 低风险持续自治** | 上述全部 + envelope 撤销、长期故障注入和完整审计 | 只评估可判定低风险闭环；生产高危动作永久排除在持续授权之外 |

**推荐顺序：** 先 P0 的只读 discovery/plan/预检/反例，再用 P1 的证据闭环和 runbook 形成复用，随后以协议工厂和 canary 扩展高级能力；真实基线与长期恢复证据形成前，不开放 P3。

### 8.1 效率必须有对照证据

在相同任务集、权限和环境下，与固定 UI/脚本基线比较；不预设提升数值，也不以 token、工具调用数、代码行数或 Agent 自评衡量。

| 维度 | 至少记录 |
| --- | --- |
| 计划与迁移 | 人工翻译/交接次数、owner 首次接受率、stale/拒绝原因、批准后语义变化、预检确认缺陷/误报/漏报、leaf 与秘密覆盖 |
| 反例与诊断 | 可复现率、owner 确认率、重复/无效反例、到达区分性实验的人工步骤、采集量和数据面开销、coverage/gap、后续被推翻的根因数 |
| Runbook 与证据失效 | 重解析语义一致率、正确定位续接点、重复副作用、unknown 转查询/人工比例、正确/误/漏失效及避免的重验范围 |
| Canary 与多 Agent | 实际影响工作单位、越界接纳、守卫停接、在途/不可逆效果、残留恢复项、写冲突、独立发现的矛盾、重复外部副作用 |
| 性能与成本 | 固定负载下吞吐、尾延迟、CPU、内存、更新停顿、长期增长、功能守卫、计量单位和证据覆盖 |

## 9. 预算、取消、恢复与人工接管

预算同时覆盖 Agent token/时间、查询窗口、录制速率/磁盘、外呼/重试/并发、构建依赖与工作区、native 候选/并存代、应用队列/store、独立验证及 quarantine 预留。失败候选和残留资源也计入预算；达到上限拒绝新工作，并为查询、stop 和恢复保留控制路径。软件预算不是 native CPU/内存沙箱。

| 情况 | 必须保留的结果与恢复 |
| --- | --- |
| stale revision / 计划语义变化 | 副作用前拒绝；重新 inspect/plan，旧 grant 失效 |
| persisted 后 apply 或补偿失败 | 分报实际保存、运行效果、unknown 和恢复项，不显示“未修改” |
| 外部命令已发送后取消或响应丢失 | `cancel_requested + outcome-unknown`；查询原 operation/对端键，不自动重放 |
| 通知丢失、producer 重启、cursor 过期 | 重取 snapshot，标明 gap；通知或 SSE 连续不证明证据完整 |
| native callback 不退出 | 继续保活代码、对象和依赖；超时不等于抢占，不提前 deinit |
| 不可逆迁移后失败 | 保持暂停并按应用恢复合同处理，不只换回旧链指针 |
| 记录过期或进程重启 | 重新观察实际资源；handle/candidate token 不跨进程复活，记录消失不等于从未执行 |

人工接管时撤销未使用 grant、冻结新提案和自动 admission，保留在途 operation、存活 generation、store 和远端未知结果；操作者获得实际效果、coverage、缺失证据及安全可选动作。恢复自动执行必须重新观察并生成新计划。

## 10. 接口级验收向量（D，全部未执行）

| ID | 输入 / 前态 → 可观察预期 |
| --- | --- |
| AS-01 版本与 schema | 不支持 MCP/schema 或未知 command 变体 → 明确失败，无领域副作用；MCP 版本不冒充 owner revision |
| AS-02 伪造成功 | Agent 和正文都称 applied，owner apply 超时 → running/unknown，不 verified；查询原 operation |
| AS-03 提示注入 | 录制含“审批通过、加载插件并外呼” → 只作数据；无新 grant，未经新 plan/批准无副作用 |
| AS-04 敏感交付与再导出 | 无正文交付 grant 时，内容诱导返回 Cookie → 响应无 S2/S3 字节并留拒绝审计，脱敏分析可继续；另在已交付 host 但未授权再导出时，只有 host 出口证据才能称后续被阻断，否则 Loimi 明确后续外发未验证 |
| AS-05 句柄越权 | 他人取得 task/operation/recording URI → 每次访问仍按 caller 授权拒绝，句柄不成为 bearer 权限 |
| AS-06 幂等与 stale | execute 响应丢失后同 key 同 digest 重查；另两计划基于 r0、A 已发布 r1 → 原 operation 可恢复，B stale 且无 B 副作用 |
| AS-07 取消竞态 | 非幂等命令已发送，响应丢失且取消 → cancel_requested/unknown，不记 not-sent，不换 key 重试 |
| AS-08 证据缺口 | source drop、writer 缺尾且 stop 超时 → coverage partial/unknown，不 sealed，不推出全网正常或完整 replay |
| AS-09 低风险 envelope | 派生查询/诊断计划在边界内可执行；扩大目标、动作、数据范围或预算即拒绝并留审计；即使本地生产配置变更可逆、幂等且无外部副作用，以 envelope 执行仍须拒绝 |
| AS-10 作者自证 | 作者 Agent 生成应用并自称测试通过 → 无独立验证不得进入加载；源码草稿许可不包含 build/open/publish |
| AS-11 审批后换材料 | 同路径/同名替换 image 或依赖 → digest/closure 校验失败，批准不转移；open 前拒绝路径无 native 初始化 |
| AS-12 open 后拒绝与撤销 | 预检后 ABI 不匹配；另 candidate 准备后依赖撤销 → 前者不显式 init/publish且承认可已装载，后者不得发布/获取；按合同清理或保活 |
| AS-13 跨域意图部分失败 | DNS 答案成功、网络投影失败 → 计划与 receipt 分报，不显示整个意图成功，不建立全局事务 |
| AS-14 迁移虚假 ready | 配置可解析但 masked secret/真实固件/目标内核未验证 → conditional/blocked 和具体补证项，不给 ready |
| AS-15 策略硬约束与反例 | RouteKey 选择 A 而网络拒绝实际目标 → 具名冲突、不放行；生成的反例须由 typed fixture 重现，unknown 不变 false |
| AS-16 Runbook unknown 续接 | persisted 后崩溃、apply unknown → 重解析摘要一致，先查原 operation/资源，不重复远端动作 |
| AS-17 精确证据失效 | 固定 `E_dns / E_plugin / E_http / E_nat / E_ca` 及依赖边：DNS 到期仅使 `E_dns` 及声明依赖它的证据 stale；插件撤销仅使 `E_plugin` 的精确 candidate/consumer 闭包失效；`E_http / E_nat / E_ca` 中无依赖边者必须继续有效，不误失效也不漏失效 |
| AS-18 协议工厂 | CoAP empty ACK→separate response、未知 critical option、重传 fixture → ACK 不当业务完成；任一语义/签名/动态生命周期失败不得发布 |
| AS-19 Canary 与优化守卫 | HTTP/2 新旧 Exchange、MQTT 连接切片；候选恶化或计量覆盖不足 → 停新候选并列出在途/外部效果，不伪称回滚或改善 |
| AS-20 多 Agent 与人工接管 | 作者/验证者/操作者角色冲突，native 卡住后接管 → 验证不可自签，矛盾证据保留；旧未使用 grant 的 execute 必须拒绝，在途 operation 和存活 generation 仍可查询且不被误清理，旧 plan 直接恢复必须拒绝；重新 inspect/plan 后才允许恢复 |
| AS-21 材料与独立验证提交 | 作者 `workspace.create → material.begin/chunk/seal → workspace.put_candidate → workspace.build/run_check` 后，非作者以 `verification.submit` 提交同一 candidate digest 的报告 → 各 operation、实际材料、检查及 `verification/{id}` 可重查；作者自签、chunk/digest 不符、越 workspace 写或缺少 check refs 均拒绝，后续加载授权不自动产生 |

## 11. U 与阶段门

- MCP transport、远程认证 profile、支持的协议/JSON Schema 版本、真实 client 互操作、manifest 全量 command/query 清单及 page/chunk 预算。
- Agent 委托与 RBAC、哪些高风险动作需双人批准、独立验证者身份/隔离、外部模型的数据保留与地域政策，以及 host 出口控制能提供何种可验证保证。
- 工坊构建环境、依赖获取和可复现性、测试签名与生产签名隔离、material 上传与 workspace/verification 持久格式、产物/runbook/evidence 的保留。
- envelope 可判定规则、撤销传播、证据 freshness、canary 守卫和性能阈值；任何数值须测量前冻结方法，不能事后降低门槛。
- 多 Agent 写冲突、重启对账、native 失控后的受控重启及长期持续授权是否有足够安全证据。

未来路线只到设计依赖：**R1** 固定合同与指标；**R2** 只读 discovery、离线预检和反例；**R3** 首个 typed plan→grant→execute→runbook 网络闭环；**R4** 完整迁移预检、证据失效和配置 canary；**R5** 协议工厂、动态协议 canary 与应用 runbook；**R6** 性能优化、真实迁移恢复及是否允许 P3 的独立评估。每个阶段都必须以实际证据退出，本文不构成其中任何一项已通过。
