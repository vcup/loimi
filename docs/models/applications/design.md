# 各应用模型：身份选择、业务保存与主动操作

本研究回答：应用插件怎样从可见协议输入完成自己的业务闭环，而不是仅返回一个“账号”或记录一次“成功”？本文件集中研究这一问题；它不是所有插件共用的 Account、Session、账目或自动化 schema。每个应用分别拥有模型、命名空间、持久化与恢复合同。

**F** 表示已核查来源；**D** 表示 Loimi 候选设计或具名 fixture 应用合同；**U** 表示未核查或待运行验证。示例业务字段、阈值和存储策略均是 D，不冒充真实供应商接口、用户已选参数或已有实现。所有向量待执行。沿用[应用术语](</home/vcup/projects/loimi/docs/models/applications/GLOSSARY.md>)、[业务归属要求](</home/vcup/projects/loimi/docs/requirements.md#L44>)和[状态交接合同](</home/vcup/projects/loimi/docs/plugin-design.md#L209>)。

## 1. F：依据与研究限度

| 来源 | 本研究使用的事实 |
| --- | --- |
| [已确认应用用例](</home/vcup/projects/loimi/docs/requirements.md#L14>)、[双插件要求](</home/vcup/projects/loimi/docs/design.md#L159>) | 第一个插件提取实际 API key 并选择出口；第二个独立插件验证流式用量提取或内容转换。业务保存归插件，不要求二者共享主体/会话 |
| [Landscape gateway callback](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L124>)，固定 SHA `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1` | 可核查的本地参考是 HTTP host/path route、peer 与 request-header 变换；本次所读代码没有实现下述 API-key 主体映射、用量账目或主动业务操作。HTTP 的完整静态发现见[HTTP 研究](</home/vcup/projects/loimi/docs/models/http/design.md#1-f证据范围与实际调用路径>)，不把通用代理当作应用实现证据 |
| [RFC 9110 §9.2.2](<https://www.rfc-editor.org/rfc/rfc9110.html#section-9.2.2>)、[RFC 9113 §8.7](<https://www.rfc-editor.org/rfc/rfc9113.html#section-8.7>) | 请求可能已执行却未收到响应；非幂等操作不能由普通断线推导自动重试。H2 REFUSED_STREAM/GOAWAY范围可提供协议“未处理”依据，不等于代理确认供应商最终账单 |
| [OASIS MQTT Version 5.0](<https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html>) §§3.1.3.1、3.3.1.1、4.3.2、4.4 | ClientID 标识 client/server 的 MQTT session state；DUP 标识可能的包重发而非业务事件身份。QoS1/PUBACK 转移消息所有权，不要求先完成 onward delivery；PUBACK 后 Packet Identifier 可复用，接收方须把再次使用它的 PUBLISH 当新消息 |
| 同一 [MQTT 5 §4.4](<https://docs.oasis-open.org/mqtt/mqtt/v5.0/os/mqtt-v5.0-os.html>) | 保留 session 的重连（Clean Start=0、session 存在）用原 Packet Identifier 重发未确认 QoS>0 PUBLISH/PUBREL；规范禁止在其他时刻重发这些消息。PUBACK/PUBREC reason≥0x80 仍视为已确认，不再重传该 PUBLISH |
| [RFC 7252 §4.4](<https://www.rfc-editor.org/rfc/rfc7252#section-4.4>)、[§5.2.2](<https://www.rfc-editor.org/rfc/rfc7252#section-5.2.2>)、[§5.3](<https://www.rfc-editor.org/rfc/rfc7252#section-5.3>) | CoAP Message ID+端点关联 ACK/RST；同端点在 EXCHANGE_LIFETIME 内不复用 MID。Token+端点关联请求/响应；空 ACK 后另发 separate response，空 ACK 本身没有业务结果码 |
| [RFC 7252 §5.4.6](<https://www.rfc-editor.org/rfc/rfc7252#section-5.4.6>) | option 的 critical、unsafe-to-forward、cache-key 属性由 option number 决定；不能把未知选项当任意可删除的业务字段 |

本地参考读取时 HEAD 已固定、工作树干净；未改动、编译或执行参考项目。当前 Loimi 未发现 Rust 实现文件，也没有可执行的这四个应用 adapter。规范均实际读取官方内容；MQTT 官方 HTML 按其页面字符编码处理。引用证明协议语义，不证明 Loimi 已实现 SDK、数据库、MQTT/CoAP stack 或供应商认证。后文的候选应用数据不是从这些规范“推导出的统一业务格式”。

## 2. D：两个独立 HTTP 插件及专用合作合同

### 2.1 RouteKey：某中转应用的 key→出口模型

这是首个应用用例的候选 adapter，不是全局身份设施。它只解释配置选中的应用 origin/profile 与 credential 位置；同名字段在其他应用无含义。

| RouteKey 自有概念 | 内容与有效性 |
| --- | --- |
| Credential observation | 实际可见 key、取值位置及解析结果；缺失、格式非法、输入不可用分别报告。key 可用于该应用允许的路由提示，但不是自动认证通过 |
| Credential record | 该应用自己的 credential reference→主体/路由规则；来源可为管理员映射或应用认证证据，包含映射 revision、适用 origin/audience 和有效期。记录“已配置映射”不伪称源站认证 |
| Route subject | 可选、该应用限定的主体；多个 key 可关联同一主体，一个 key 的解释也可依租户/来源而不同。没有映射则保持未知，不借 IP 或同名账号补齐 |
| Binding reference | namespace、opaque_key、binding revision、选择要求和失效条件；出口只解释自己的选择状态，不读取原 key、主体或供应商字段 |
| Route decision | selected / no-app-match / credential-unavailable / expired-or-revoked / malformed / store-unavailable，以及可执行的失败或回退合同。它不是网络允许的最终证明 |

正常流程：

1. HTTP 已接纳 Exchange，并交出合法 RequestHead；RouteKey 按应用 origin/profile 判定是否适用。未适用只返回 no-app-match，不消费别的应用凭证。未解密流量根本没有这个明文输入，不伪造空 key。
2. 从配置指定位置提取 key，校验该应用语法。HTTP head 中重复 credential 字段如何处理由该应用明确；此 fixture 选择拒绝歧义，不任取第一个。敏感原值、可观测 fingerprint 和日志展示分别配置；是否保存原值仍归插件，不建立核心权限白名单。
3. 对照该应用 mapping revision，产生带证据来源的 subject association（可未知）和路由要求。fixture 配置 `kA→subject-A→egress-A`、`kB→subject-B→egress-B`；这些是测试数据，不是有效生产凭证。
4. 需要持续绑定时，以应用定义的稳定 opaque key 和 expected binding revision 请求出口的绑定操作。首次并发建立必须由绑定 owner 明确胜者，冲突者读取已确定选择或返回 conflict，不能产生两个被宣称同一持续绑定的出口。出口的具体持久化/原子操作 interface 仍由出口模型确定。
5. 返回 typed selection/binding，HTTP connector 重新核验 target、实际端点、池复用与网络硬约束。被拒绝时返回具体冲突，不由插件绕过约束；这是合作合同，不是 native 沙箱。
6. mapping/binding 到期影响后续合法选择；已发出的 Attempt 不追溯改路。强制撤销需显式协调 admission/后续操作，已接纳工作按该应用声明继续或取消，不把 TTL 自动解释为关闭同设备所有连接。

**版本与时钟。** mapping revision、binding revision、凭证/主体证据有效期分别存在，不等于 HTTP ChainRevision。有效期注明权威来源与时钟；运行期倒计时可用单调时钟，重启必须重新核验或用可证明的剩余有效期，不能恢复另一进程的绝对单调 expiry。缓存不覆盖撤销来源的更新，查不到必要记录时按已声明策略报 unavailable/fail closed/显式降级，不默认“无限制”。

### 2.2 UsageLedger：另一个插件的业务观测与保存

UsageLedger 解释**一个明确 fixture 应用**的响应记录；它可单独运行，不要求 RouteKey 成功识别主体。这里选择“流式用量+保存”作为第二个原 HTTP 插件；内容转换能力另由 §4 的应用完成，不把二者混成核心记账。

fixture 应用通过 HTTP 返回 UTF-8、逐行 JSON 记录，合同示例为：

```text
{"kind":"piece","result":"r7","seq":1,"text":"hello"}
{"kind":"usage-final","result":"r7","units":12,"unit":"demo-unit"}
```

这不是任何真实供应商的 billing schema。应用 adapter 明确 media type、记录终止、字段类型/范围、重复记录语义与 `usage-final` 的含义；未来真实供应商 adapter 必须另有一手依据。HTTP chunk 可拆在 UTF-8 或 JSON 任意位置；该插件在有界状态中恢复记录，不把 chunk 当业务事件。

| UsageLedger 自有记录 | 业务意义 |
| --- | --- |
| Observation source | 应用 origin、表示观察点、parser/schema 版本、result/record sequence、关联 Exchange/Attempt，仅保留实际存在的关联 |
| Usage evidence | observed-final / partial / absent / malformed / conflicting，原单位与来源；缺字段、断流、源站失败不填零，不将代理字节数当 usage |
| Local save result | pending / committed / rejected / outcome-unknown，连同本应用 store 的 operation key 与可查询范围；提交到本地不等于源站已计费 |
| Reconciliation record | 供应商或 fixture 后续提供的权威结算/查询证据；观察账与最终结算分别保存，可修正而不抹掉先前不确定性 |

**三种完成分别报告：** HTTP framing 完成；应用记录/usage 语义完成；本地存储提交。完整的 usage-final 可以在 HTTP 截断前已经出现，仍需保留 transport incomplete 标志，不能把整个响应改称完整；反之正常 HTTP end 也可能无 usage。业务提交证据只在应用合同认可时成立，HTTP 200、AttemptFinished、PUBACK 或本地 store commit 均不是统一替代物。

### 2.3 两插件组合的完整正向流程

1. C7 中 RouteKey 只输出选择，UsageLedger 只打开观测状态。动态版本可不同；两个插件可禁用其中之一，HTTP 仍执行同一协议合同。
2. RouteKey 选择 A，HTTP 发起 Attempt A1。UsageLedger 为 A1 创建本应用 observation；不会把 RouteKey 的 subject-A 自动当成自己的 payer。
3. 响应开始后 HTTP 把已声明表示点的字节连续交给 UsageLedger。其 record parser 在 `usage-final(result=r7, units=12)` 到达时产生具名观测；缺失或失败保留具体状态。
4. 插件把观测按自己的去重键保存。若只有传输关联，最多去重同一次已识别回调，不能跨独立请求证明同一业务；需要跨 Attempt 合并时，必须有该应用稳定 result id/业务操作键及映射依据。
5. 本地 durable-observation 合同在规定承诺点等待 store 确认；若 final 已发给客户端，保存失败只能报告 degraded/补偿或合法终止，不能写第二个 HTTP 错误响应。是否为此预留缓冲由插件配置和 HTTP 模式共同决定，不默认全文缓存。
6. 双方确有共享业务需求时，定义专用、版本化的 `RouteKey↔UsageLedger` 关联，例如“本应用请求操作号→账目所属实体及证据”。接收方验证 namespace/schema/有效性，不交换任意上下文袋；无该合同则保存匿名/未归属观测。
7. Exchange 结束不意味着异步保存或主动动作完成。合法继续的工作在原 owner 释放前取得该插件任务的存活登记与 lease，拥有限额、结果查询与 stop 合同；不能借失效 HTTP buffer 存活。保活不是接纳新业务的授权，新的自动化操作仍须经过 §5 的应用 admission。

## 3. D：保存、重试与不确定结果的状态机

以下只是 UsageLedger fixture 的状态，不是要求每个应用实现同一全局 enum：

| 迁移 | 前提/动作 | 失败和恢复 |
| --- | --- | --- |
| unseen → collecting | 所需表示实际可见，创建有界解析状态 | 不可见为 unavailable，不创建“零用量”记录 |
| collecting → evidence-ready | 合法记录及必要去重依据齐备 | 不完整/缺字段留 partial/absent；矛盾结果留 conflicting，禁止 last-write-wins 掩盖 |
| evidence-ready → save-pending | 应用生成自己的 operation key、payload digest 与 schema version | 同 key 异 payload 报 conflict；不能仅靠 ExchangeId 或 AttemptId 当账目主键 |
| save-pending → committed | store 给出符合该合同的 durable acknowledgment | 超时或确认丢失先 outcome-unknown，查询同 operation；不是“未写入”，不盲目追加第二条 |
| committed → reconciled/corrected | 后续权威证据及此应用修正规则 | 保存修正关系与来源，不覆盖原观测造成历史证据丢失 |
| collecting/save-pending → stopping | 取消或版本退场停止新推进，收集回调/保存操作结果 | 取消不是事务撤销；已提交写入不回滚，未退出调用保留代码和状态 |

应用重试与协议重传分层：HTTP 新 Attempt、MQTT 同一 session 恢复、CoAP CON 重传都可以对应一个或多个真实业务动作，不能天然合并。业务键的作用域、有效期、生成者与重用规则必须写在应用合同里；不同 payload 使用相同 key 返回冲突。没有幂等依据或查询接口时，发送后结果未知就保持 unknown，允许人工/应用补偿，不自动声称 exactly-once。

并发 store adapter 接受插件自己的版本/去重合同，不负责其他应用身份。若一个应用选择“写入 observation 与待执行动作在同一事务”，必须由它的 store 真正支持；若不支持，两步中间失败要有可枚举恢复记录，不能由宿主声称全局事务。多个插件共用物理数据库也不自动共享 schema、锁顺序或生命周期。

## 4. D：真实非 HTTP 协议上的不同应用

### 4.1 MeterBridge / MQTT 5 over TCP

这是独立于 RouteKey/UsageLedger 的候选计量应用。fixture 子集：CONNECT/CONNACK、PUBLISH QoS0/1、PUBACK、正常关闭及保留 session 的重连恢复；不据此宣称完整 broker、订阅、QoS2、Will、共享订阅、增强认证、跨 broker 会话迁移或所有安全模式已完成。

**正常路径。** MQTT owner 有界解析 CONNECT；MeterBridge 只把所见 client id/username/credential 当声明，与该应用的 `broker-realm + sensor registration` 规则关联。CONNECT 发往上游前可按这些声明选 broker/出口；认证完成前不称为已验证传感器。后续 CONNACK 的成功与认证结果按实际实现记录；“broker 接受连接”也不能推导一个未经专用映射的全球主体。

获得合法连接后，客户端 PUBLISH `sensors/s17/raw`，fixture payload 是 `{"event":"e42","reading":21}`。应用配置明确将 topic 映射为 `sites/west/s17/reading`，并转换为自己的目标 schema `{"event":"e42","value":21,"unit":"demo-C"}`。协议 owner 负责 Remaining Length、属性、QoS、Packet Identifier、Topic Alias 状态及双向确认；应用不在原 TCP 字节上任意插入 JSON。所选 broker/运输不因下一 PUBLISH 改变，账户映射更新也不能偷偷重建连接并重放。

**去重/确认。** MeterBridge 用自身 `registration-epoch + sensor-id + event-id` 保存业务观测；这只是该 fixture 合同，缺少 event-id 时只能报告可能重复或按明示策略拒绝记账，不能拿 Packet Identifier 替代。PUBACK 仅反映该协议腿的消息所有权/结果；reason≥0x80 是已确认的失败，不能记为业务成功或不断重传。发送后未确认时记录 uncertain，只有合法保留 session 的重连按 MQTT 5 §4.4 恢复；不设置“同连接超时即重发 PUBLISH”的 MQTT 3.x 风格计时器。

若 adapter 是终止两条 MQTT 腿的应用 gateway，Packet Identifier、session 与确认状态每腿分别拥有；接收所有权与保存策略须显式定义，不能先对客户端承诺接管却不保存必要恢复状态。若是语义转发 adapter，则保留确认对应，不伪造 broker 的 PUBACK。两种模式的差异不能由“中间插件”名称遮掉。协议重复包与合法复用 Packet Identifier 都交协议 owner；业务 event-id 去重不会改变 MQTT 必需回应。

### 4.2 DeviceCommand / CoAP over UDP

DeviceCommand 拥有设备注册和资源操作，不使用 MQTT sensor identity，也不继承 HTTP Exchange。fixture 子集：单播 CON/NON、GET/PUT、Token/MID、piggybacked/empty ACK、separate response 和重复重传；Observe、Blockwise、组播、DTLS/OSCORE 等另验，不默认把密文当 JSON。

**正常路径。** 收到 endpoint E 的 CON PUT，MID=`0x1234`，Token=`a1b2`，Uri-Path=`devices/d7/level`，Content-Format 指定 JSON，payload 为 `{"operation":"o9","level":3}`。Uri-Path 只是应用目标，不证明请求方是 d7。插件按自己的 registration realm、实际来源证据/应用认证和资源规则决定是否适用；fixture 显式配置网关映射到 `/actuators/7/level`，并把 level 转成目标 schema。普通 CoAP forward-proxy 的改写必须另有对应合同，不能把应用 gateway 映射当成所有代理的自由。

CoAP owner 校验 options/长度/Content-Format；不识别且不可安全转发的选项不能静默删除后继续。它为每条协议腿维护 Token/MID/端点与回应映射，应用只获得“资源结果待定/响应已到/传输失败”等 typed 结果。

上游先给 empty ACK MID=`0x1234`：运输重传停止但资源结果仍 pending。之后 separate CON response 使用新 MID=`0x2345`、原 Token=`a1b2`、2.04 Changed 与 fixture 的确认 payload；协议 owner ACK 这个新 MID，应用按 `realm + resource + operation=o9` 记录结果。错误 token/端点不推进该操作。响应丢失则保持 unknown；新源端口/同账号不自动恢复旧 association。操作键是否足以安全重发由该应用设备合同决定，Token/MID 只在协议范围相关。

## 5. D：主动自动化必须有 owner 和结果

不是所有自动化都依附当前报文。以下两个具名例子保留主动能力，而不制造全局 Workflow/Job schema：

- UsageLedger 在已经保存且满足规则版本 R3 的完整观测上生成“查询该 result 的结算状态”操作；它拥有目标应用、凭证来源、operation key、重试预算和结果含义。查询结果是其 reconciliation 输入，不会回头篡改已结束 HTTP response。
- DeviceCommand 在自己的已验证触发条件成立时主动发送 level 设置操作；使用该应用明确允许的接口和身份，不冒用被观察客户端的连接或凭证。协议 module 创建新的合法 CoAP 请求，connector 核验实际目标与网络约束。MQTT 应用也可拥有主动 PUBLISH，但须作为其声明的合法客户端/会话动作，不是在任意捕获 TCP 字节间插包。

### 5.1 一个应用自己的主动流程

1. **触发认领。** 应用以自己的 `(cause-id, rule-revision, action-kind)` 或其他定义键认领一次候选；检查证据有效期、是否完整、规则启用及预算。未知/不完整观测默认不触发“成功后动作”，除非规则明确以异常为触发。
2. **准备操作。** 冻结业务 payload、target、身份来源、预期结果、deadline/去重有效期；用该应用 store 保存操作意图。与 observation 的原子性仅在同一 store 真实支持时声明。
3. **单 owner 推进。** 插件的 automation owner 在本应用 admission 点认领工作，复核规则与撤销；排队项和缓存旧版本不能绕过停止接纳。执行权记录本应用 epoch/fencing 或等效防双执行依据；不是各 HTTP completion 回调各自启动一次。租约到期只取消授权，不证明旧 worker 停止；不能由本地 store fencing 推导远端副作用也受 fence 保护。替换版本须确认旧 owner 已停发送，或由远端认可的去重/fencing 合同控制重叠；无法证明时保持暂停/unknown，不并发重发。
4. **交付协议。** 经具体 HTTP/MQTT/CoAP interface 发起新工作；HTTP 使用明确 client/gateway 角色，不把被动 handler 的 Action 硬塞成无关外呼。connector 重新检查网络条件；返回本地接受/发送进度、协议确认、业务结果分别保存。
5. **认定结果。** 按应用证据分为 confirmed-success、confirmed-failure、not-sent 或 outcome-unknown。lost response 不等于 not-sent；无查询/去重支持时停在 unknown，不自动重放有副作用命令。
6. **重启恢复。** 先查询持久意图和结果，再按业务合同重新取得执行权。`sending` 但无结果的记录需要查远端操作或使用其认可的同一幂等键恢复；仅更换本地 task-id 会导致重复，不能作为修复。
7. **控制再入。** 主动请求及其响应携带应用内部 cause/parent 关联；规则明确是否可再次触发，并有去重、最大深度/次数、冷却与队列上限。标记缺失或重启不能让同一动作无限自触发。该标记不是对 trusted native 的权限封锁，也不自动注入远端未定义的 header/option。

### 5.2 生命周期、存储和预算

应用分别限制 credential cache、record parser、业务去重窗口、pending store、自动化队列/并发、请求重试、保留期限与后台任务。fixture 可用队列上限2、并发1检验拥塞，但产品参数须测量后选定。满载返回具体拒绝/背压/degraded，不能无界接任务；后台与在途流量的调度需保留关闭和确认进展。

新旧版本可并存只有在 schema 和 writer 合同兼容时成立。独占迁移必须停止**该应用全部写入者**，包括自动化、其他 consumer 和外部 writer；复制准备成功不授予双写权。先 stop 生产者，再等待任务/回调/保存退出，最后 deinit；不可逆迁移后发布失败保持暂停、按应用恢复合同处理。进程崩溃后的 store、远端操作及协议会话分别恢复，不把 library lease 当业务事务。

fixture connector/clock/store 可使正常/异常结果可控；原生插件仍能自行访问环境。离线回放或暂停某条链不强制阻断插件自建连接/线程，签名与社区审查没有变成 capability sandbox。

## 6. D：接口级应用验收向量（全部未执行）

每个应用用自己的输入 schema、store adapter 和协议 fixture；不需要为了共享 harness 引入全局 Subject/Observation/Action 类型。静态与真实签名动态 adapter 都经对应协议 SDK。预期包括业务结果、实际发送、存储写入及残留任务，不只看 HTTP status/PUBACK。

| ID / 具名输入 | 可观察预期结果 | 原验收关联 |
| --- | --- | --- |
| A01 RouteKey：入站同H2连接，key=kA/kB，两条合法请求 | 返回A/B选择，HTTP使用不同兼容上游通道；插件输出中有映射证据/版本，connector不接收原key。未知TLS明文路径为unavailable，不产生空key规则命中 | M-03、M-08、P10 |
| A02 同RouteKey subject-A的两个不同key/设备；另应用也叫subject-A | 前两者仅按该应用明确配置共享opaque绑定；另应用不同namespace不合并。无主体映射仍可按允许的key提示选路，但认证状态未知 | M-03、T-11 |
| A03 RouteKey mapping v4到期/撤销，同时旧Attempt已发送；两个请求并发首次建binding | 后续选择拒绝/按声明重规划，旧Attempt不追溯换出口；binding只有一个成功revision或明确冲突。重启不沿用旧单调expiry | M-10、P7 |
| A04 UsageLedger：两行fixture在UTF-8/JSON中间拆成7个HTTP chunks，result=r7、units=12，正常message end | 得到一条12 demo-unit观测、正确表示点、独立store提交结果；不按chunk计7条，也不称已获供应商结算 | P5、P7、T-09 |
| A05 正常HTTP end但无usage-final；或usage-final后HTTP截断 | first=absent非0；second保留该记录与transport-incomplete，不宣称响应完整。未知/异常不会命中“完整成功后触发”规则 | P6、T-11 |
| A06 HTTP A1发送后断线，A2在合法合同下重试；两次都报告result=r7同payload | Attempt分别保留，只有应用稳定result键及范围支持时归并观测；同key异units=13报conflict不覆盖；缺业务键时保留不确定重复而非强行合并 | P6、P7 |
| A07 store已提交但确认丢失，插件重启；另store明确拒绝写入 | first=outcome-unknown后查询同operation，得到已提交则不追加；second=失败或声明degraded。final响应已发时不补写第二个500 | P7、T-15 |
| A08 MeterBridge：CONNECT声明sensor17；PUBLISH QoS1 id=7、event=e42；PUBACK成功后同id=7、event=e43 | 凭证声明不自动认证；两条业务事件分别保存，id复用不误去重，topic/payload转换仍合法。PUBACK不是远端消费/账目完成 | T-01、T-11、T-16 |
| A09 MeterBridge：未确认e42后断线，CleanStart=0且session存在的重连恢复；另在原连接仅超时 | first依MQTT5恢复原id/DUP并按event键防重复保存；second不自造timer重发。PUBACK reason≥0x80终止该重传且记录失败，DUP=1首次见也不能丢弃 | T-05、T-16 |
| A10 DeviceCommand：CON PUT MID1234/Token a1b2→empty ACK→separate CON MID2345/同Token/2.04 | empty ACK后仍pending；协议owner回应新MID，匹配业务operation o9后才记录该fixture的资源结果；wrong endpoint/token不推进 | T-04、T-05、T-16 |
| A11 CoAP重复CON/响应丢失，随后NAT端点改变；操作键仍o9 | 协议owner按本地去重/关联回应，业务不重复提交；不能仅凭同operation或账号合并网络association。无法查询远端时结果unknown，不把ACK或超时写成成功/失败定论 | T-05、T-13 |
| A12 UsageLedger已保存r7触发R3一次主动查询，重复completion和观察到查询自身响应 | store中只有该规则同一候选意图；实际协议调用按认领推进；parent/cause规则不自循环。R4是否形成新动作由该应用规则明确，不用全局generation去重 | A-APP-01、T-11 |
| A13 主动DeviceCommand已发送o9但结果丢失；新版本接管，旧worker仍未退出 | 新owner不并发重发；先停止/确认旧推进并核验远端或幂等合同。无依据保持unknown；任务/lease不提前释放 | P8、T-13、T-15 |
| A14 主动队列上限2、并发1，输入3个不同合格触发，store持续变慢 | 只按明确策略接纳两个，其余背压/拒绝可见；控制stop能推进。没有未登记无限spawn，队列失败不冒充“自动化已执行” | P9、N10 |
| A15 应用迁移需独占，HTTP已静默但后台查询与外部writer仍活；随后不可逆迁移后发布失败 | 不因HTTP drain完成就启动独占；全部writer确认后方可迁移，失败保持暂停并应用恢复，不换回不兼容旧schema | P7、T-15 |

## 7. U：未闭合范围与后续证据

- RouteKey/UsageLedger 是具名候选 fixture，不是冻结供应商字段或选定 store。真实中转应用的 credential 位置、认证/轮换来源、subject映射、usage/计费证据、幂等支持和调账规则需逐应用核查，不以本 fixture schema 扩散到核心。
- MQTT 5 与 CoAP 只核查上述关键规范。协议 adapter、认证方式、两腿映射、session恢复持久化、options/Topic Alias/属性矩阵及未选特性未实现；这些是待验的能力，不因列了消息名就算完成。
- 主动客户端 interface、绑定争用的出口原子操作、应用持久任务的防双执行与远端查询，均需对应 owner 的实际 adapter 和失败注入证据。配置了 operation key 不代表远端愿意去重，也不代表 crash-safe exactly-once。
- 并存迁移、真实动态 lease、未退出 native callback、store 崩溃、性能与容量仍未执行。本研究新增的是正常业务闭环及可观察失败合同，没有新增强制权限沙箱、统一数据库或全局业务 schema。
- 四个应用范例只证明未来验收的代表性，不替代[全部网络功能](</home/vcup/projects/loimi/docs/capability-matrix.md>)、原[双 HTTP 插件与非 HTTP 门槛](</home/vcup/projects/loimi/docs/acceptance.md#52-h-阶段的真实应用门槛>)或任意协议的扩展目标。
