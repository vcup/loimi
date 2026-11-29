# 承载与协议组合：进度、所有权和合法交接

状态：设计研究，未实现、编译或运行测试。本文下钻 [协议处理合同](</home/vcup/projects/loimi/docs/protocol-processing.md>) 中的承载与转换，不另造所有协议共用的消息、会话或 Exchange。术语见 [本域词汇](</home/vcup/projects/loimi/docs/models/protocols/GLOSSARY.md>)；TLS 密码与信任合同见 [TLS 研究](</home/vcup/projects/loimi/docs/models/tls/design.md>)。完整 Landscape/dae、任意协议、全 Rust（含 eBPF）、签名非 sandbox、应用语义与保存归插件、通用缺陷修上游的要求均不变。

**证据标记**：F＝读到的一手规范或固定源码事实；D＝Loimi 设计提案，含候选默认；U＝尚未验证。F 不表示执行成功；D 不冒充参考项目默认。下文有明确标记的整节沿用该标记。

## 1. 固定基线与已有行为

本轮只读检查 `git rev-parse HEAD`、`git status --short`、remote；两个参考库均无工作区改动。路径发现未找到这两个库的 AGENTS 文件。所有本地行号基于以下 HEAD，不代表生产部署版本。

| 来源 | 固定版本 | 本文用途 |
| --- | --- | --- |
| Landscape | `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；origin `ThisSeanZhang/landscape` | SNI 透明 relay、首包解释、双向结束 |
| dae | `460cec77f4365abfd9ea6fae04b66466dd4861cb`；origin `daeuniverse/dae` | 预读交接、UDP 截断/元数据、关联与回程 |

外部资料均实际 fetch 正文并读取所引章节。`web_fetch` 的 DNS 失败后，用容器内 HTTP 客户端取得同一官方 URL；不把 HTTP 200 本身当语义证据，不在参考库写缓存。源码与规范索引见文末。

| F：实际核查 | 可取的含义与不可外推之处 |
| --- | --- |
| Landscape relay 将两个方向各交给 `io::copy`；任一方向完成或取消后，两个 task 都 `abort`。[LP1] | 正常双向复制路径存在；这段控制逻辑不是“单向 EOF 后继续等待反向响应”的证明。不能原封不动复用为 Loimi raw-stream 关闭合同，也未在本轮复现丢响应 |
| dae 的预读包装保留 offset，取 relay prefix 时标记已消费；另一个 sniffer 包装明确警告绕过其 read 会丢 buffered bytes/dataError。[DP1] [DP2] | “取到了底层 socket”不足以交接；预读内容与待报告错误都属于当前 owner |
| dae sniff 配置路径排除 SMTP/SSH 等端口，负缓存阈值 3、TTL 10 分钟，快速预读 16 字节。[DP1] | 这些是该路径的优化/默认事实，不是“端口可以证明协议”，也不能变成 Loimi 任意协议扩展的排除清单 |
| dae UDP 接收拒绝 `MSG_TRUNC` 与 `MSG_CTRUNC`，接收容量 65535、batch 默认 32、OOB 120；异步 payload 拥有独立 buffer，OOB 在下次接收前借用。[DP3] | 已有显式完整性检查；65535 是此 adapter 容量，不是所有 UDP/IP 模式或所有 packet 的统一上限 |
| dae endpoint 保存创建时路由/出口 binding；tuple pair 变化释放不再使用的 pin，最后共享引用才允许删除内核项。[DP4] | 运输关联具有状态和退场责任，不能逐报文重选后假装同一协议会话；用户态 tuple 引用也不等于内核静默证据 |
| dae raw UDP fallback 校验地址族与长度，构造 UDP 长度/校验和并设置 transparent/mark；两族共用 65507 的该路径限制。[DP5] | 保留原地址发送不是简单 `send(payload)`；路径限制必须单列，不能把该数值当 IPv6 的规范总上限 |
| TCP 双向可独立关闭；Tokio 的非零接收容量才可把零进度当 EOF，`Pending` 表示等可读/可写事件；非空写入返回 0 不等于 `Pending`。[S1] [S2] | raw-stream 必须区分 EOF、阻塞、空操作与失败；Rust interface 的语义已有一手依据，不代表所选组合已验证 |
| Linux UDP 零长报文有效；`MSG_TRUNC` 是内容缺失，`MSG_CTRUNC` 是控制信息缺失；开启 UDP_GRO 可一次接收多报文及分段大小。[S3] [S4] | OS receive unit 与交给协议的 Datagram 不是永远一对一 |

## 2. D：deep modules 与语义 interface

承载 module 隐藏 Linux/Tokio 等 adapter 的进度与所有权差异；选择 module 隐藏有界预读和转交账本；各协议 module 隐藏自己的分帧/状态/动作。它们各有小 interface，但不强求共用 trait、ABI 或部署形式。

| Module / seam | 调用者需要知道的 interface | 输出与职责 |
| --- | --- | --- |
| 双向 stream | `read(direction, nonempty_capacity)`、`write(direction, bytes)`、`finish(direction, close_profile)` | 有序字节、实际接受前缀、EOF/等待/错误；两个方向独立推进 |
| datagram 承载 | `receive()`、`send(envelope)`、`close(association)` | 整报文、元数据完整度、整报文发送结果；不提供流式后缀续写 |
| packet 入口 | `next(observation_or_diversion)`、`resolve(packet_token, disposition)` | 标明观察层与是否拥有原包处置权；动作可为继续、替换、drop、转交 |
| 流量选择 | `select(typed_ingress, SelectionPlan)` | `Selected(handler, ledger)` / `Relay(ledger)` / `Rejected(reason)`；探测不执行业务 |
| 各协议处理器 | 本协议的 `open/advance/finish`，及其合法转换请求 | 各自消息、提交、认证声明、业务插件动作及终态；不继承统一 Exchange |

显式入口和透明入口是同一承载 interface 的实际 adapters；受控 fixture 与实际 socket 也是两个 adapters。静态处理器与 Around 动态处理器在协议 SDK seam 相交；后者持扩展 lease，承载 module 不认识运行代。删除承载 module 时，短写、EOF、OOB、回注规则会扩散到每个协议，故它有 depth；逐 read 转发一个万能事件袋没有这种 leverage。

### 2.1 数据与错误合同

| D：对象 | 必需语义字段 | 不变量 |
| --- | --- | --- |
| `StreamHandoff` | 两个方向的通道、未交付字节序列、每方向读/消费/接受进度、待报告 EOF/error、关闭状态、预算、可选来源关联 | 同一字节只有一个读取/发送 owner；读取与发送进度不是业务 ACK；转换后输入/输出 offset 分属两空间 |
| `DatagramEnvelope` | payload、captured length、original length=`Known(n)`或`Unknown`、完整度、源/目的/原目标的可用性、方向、所需接口/回程 token、可得时间与表示层 | 零长也是一个事件；原长未知不填 captured length；透明入口缺原目标或必需回程元数据不能猜测补齐 |
| `AssociationRef` | 本地关联 ID＋存在期、demux 依据、固定出口 binding、idle deadline、所属处理实例、所持回程引用 | 五元组是 demux 线索，不是认证；同一 tuple 再使用分配新存在期 |
| `PacketEnvelope` | L2/L3 等观察层、hook/方向、接口存在期、captured/original length、分片信息、checksum 状态、GSO/GRO/分段元数据、观察或接管类型 | 聚合对象不称 wire packet；未知 checksum/offload 不称有效或无效；缺少必需元数据时拒绝对应改写，不伪造 |
| `CarrierError` | 所属通道/方向/操作、阶段、已知进度、原因、可重试条件、是否存在未确认操作 | 至少分 `WouldBlock`、`ReadEof`、`Reset`、`WriteZero`、`TruncatedPayload`、`MissingMetadata`、`TooLarge`、`Cancelled`、`OutcomeUnknown`；不升格为全局 client fault |

错误不是一个“是否重试”的布尔值。例如 `send` 返回本次 `EMSGSIZE` 时该报文未发送；其他网络错误可能对应更早报文，异步取消也未必证明当前操作未被接受。（F：[S4] [S5]） D：保留 `NotAccepted / Accepted / Unknown`，不把 unknown 重新发送成一次“无副作用重试”。

## 3. D：stream 正常路径、进度与关闭

### 3.1 成功流程

1. 入口交付两个方向及必需原目标/回程 token；选择已配置的协议或透明 relay。server-first 目标可立即由 connector 按网络约束建连，无需等待客户端首字节。
2. 处理计划在本协议 admission 点固定。原始 stream 默认固定整条连接；协议可另证安全的消息工作范围，不因本次 read 恰好结束就换 parser。
3. 每方向从非空空闲 buffer 接收。先交付有效字节，再按序交付附随的 EOF/error；包装器有预读字节时先耗尽预读，待报告错误不被 bypass。
4. parser 按协议消息边界推进；业务插件只接收真正可见的字段。输出模块维持输出队列与 offset，`write(ABCDEF) -> 2` 只确认 `AB` 被当前承载接受，下一次从 `CDEF` 继续。
5. 输入 EOF 后让 parser 判断最后一帧是否完整；完整时排空该方向已批准输出，再关闭该方向写侧。raw-stream 的另一方向仍可收到响应，直至它自己的 EOF/失败/期限。
6. 两方向达到声明的终态、pending/callback 退出后，释放 buffer、协议状态与 lease，报告各方向字节数、截断/失败原因。协议成功另由协议 owner 判定，业务提交另由插件判定。

无需 HTTP、CA 或动态 loader 即可完成以上路径；MQTT/TCP 等真实应用的字段、改写与 ACK 合同由其专门处理器承担，验收范围见 [非 HTTP 应用门槛](</home/vcup/projects/loimi/docs/acceptance.md#52-h-阶段的真实应用门槛>)。

### 3.2 每方向状态表

| 状态＋输入 | 迁移/动作 | 不允许的行为 |
| --- | --- | --- |
| `Open`＋正容量 read 有数据 | 更新 input offset，交 parser 或透明输出队列 | 把 read chunk 认作消息 |
| `Open`＋`Pending` | 记录唤醒条件；让另一方向继续 | 无事件重试、轮询忙循环 |
| `Open`＋零容量 read | 调用者恢复 credit；不发起底层读 | 把返回零误报 EOF |
| `Open`＋输入 EOF | `InputEnded`；调用协议 end-of-input，保留该方向已排队输出 | 立即 abort 反向任务；把半帧当完整消息 |
| `InputEnded`＋输出排空 | `WriteClosing`；执行当前 close profile | 在未完成的明文回复后插入 TLS 字节 |
| `WriteClosing`＋关闭确认 | `WriteClosed`；raw-stream 的反向仍独立 | 再接纳该方向新输出 |
| 任意＋非空 write 返回 0 | `Failed(WriteZero)`，记录未写后缀 | 把零写当成功或可立即再试的 Pending |
| 任意＋reset/取消/超时 | 停接此工作，按协议记录丢弃/可排空范围，等待实际操作退出 | 声称已接受字节被撤回；取消即析构 |

**关闭 profile 由协议拥有。** raw TCP 采用独立 half-close；TLS 还区分 `close_notify` 与截断；HTTP/1 CONNECT 按其隧道关闭规则，不能拿 raw 默认替代。F：[RFC 9110 §9.3.6][S8] 要求一侧关闭时尝试发送来自关闭侧的 outstanding data，再关闭两侧并丢弃剩余；[RFC 9113 §8.5][S9] 将单个 CONNECT stream 的 END_STREAM 映射 TCP FIN。D：HTTP adapter 给出 profile 与范围，承载只执行；H2 sibling streams 不被一次隧道结束关闭。

### 3.3 背压与取消

D：每方向独立 credit，原始 relay 满队列停止该方向 read，另一方向及关闭控制消息仍有运行机会。转换器报告 `consumed/produced/NeedInput/NeedOutput/Pending`；只在输入、credit 或完成事件变化后再次推进。长度变换不再用“输入 offset 等于已发 offset”核对，而以输入消费范围和输出写入范围分别记账。

取消分 `StopAdmission → CancelRequested → AwaitExit → Finished`。每个异步操作有实例内唯一编号，单次归并结果；晚到完成释放其持有资源并补足真实进度，不重新调用已终结的业务处理器。一个 native callback 卡住时保留它能访问的对象与代码，诊断显示未退出；超时不提供强制抢占或同进程故障隔离。

## 4. D：datagram 正常路径与关联

### 4.1 成功流程

1. 接收 adapter 解析完整 ancillary data；若 UDP_GRO 开启，按已核实 segment-size 将 aggregate 还原为独立 Datagram，再交协议。可共享 aggregate 存储，但借用期限和各报文范围明确；一个聚合时间戳不伪造多份 wire 时间。
2. 校验内容/必需元数据完整度。`captured=0, original=0, complete=true` 正常创建零长事件；truncated 内容不得作为完整协议消息，更不能重新发送残片并称透明 relay。
3. 关联 owner 根据入口、端点、存在期和协议允许的 demux 线索找到或新建运输关联；固定出口与回程。协议实例另持其重组/事务/去重状态，二者不是同一实体。
4. 例如已配置 CoAP/UDP 处理器接收完整报文，插件解释路径/业务键并提出合法改写或出口选择。协议 owner 重编码完整消息，connector 在发送前核验实际目标约束；不由通用 UDP 层虚构 ACK、去重或可靠重传。
5. 一次 send 接受整报文或报告未接受/未知，不执行 stream 式“后半段续写”。响应使用关联的回程 token；本地接受、协议确认、业务结果分开记录。
6. 显式协议结束、idle 或错误使本地关联停止接纳；待发/待完成操作按其合同处理后释放自己持有的回程引用，不删除仍由其他关联拥有的网络状态。

### 4.2 关联与错误状态

| 状态＋事件 | D：结果 |
| --- | --- |
| `Absent`＋首完整报文 | 网络约束与容量通过才建 `Active(id, incarnation, route)`；失败只影响该报文/新关联 |
| `Active`＋正常后续报文 | 沿同一 route，刷新本地 idle；协议若有合法独立事务路由，使用其显式合同 |
| `Active`＋queue full | 默认 drop 新到报文并计数；不能控制远端停止发包，也不凭空给应用发成功回复 |
| `Active`＋payload truncation | 丢弃不完整协议输入，报告已知 original/captured；原数据已不可重建，不能承诺无损回退 |
| `Active`＋`MSG_CTRUNC` | 若缺必需原目标/回程字段则 drop＋`MissingMetadata`；只有完全非必需字段缺失才可带缺失标记继续 |
| `Active`＋MTU/长度错误 | 返回 `TooLarge` 和已知 path limit；变小、分片、重传由理解协议的 owner 决定 |
| `Active`＋idle 到期 | `Closing`，停止新工作；新同 tuple 进入新存在期，不复活旧 parser |
| 旧操作完成到达新存在期 | 只归并旧操作；不能删除新关联或向它交付旧结果 |
| peer 地址改变 | 无协议验证时不合并；有 QUIC/DTLS 等证据时由对应 owner 申请合法路径变更，再核验网络约束 |

**模糊迟到包的可判定限度**：无协议 nonce/事务号/安全关联证据时，入口不能区分旧报文与新会话首报文。D 默认原始 UDP 新建运输关联但不恢复旧业务状态；已知协议依据自己的 admission 规则接纳或丢弃，并标记无法证明的关联。不得仅靠 IP、账号或旧五元组承诺完美隔离。idle 是本地资源决定，不宣称远端业务会话已经结束。

## 5. D：packet 的观察、变换与回注

F：Linux packet socket 的 RAW 包含链路头、DGRAM 是 cooked 表示；`PACKET_AUXDATA` 含原长/捕获长与 VLAN 信息，`PACKET_OUTGOING` 可表示本地发送的回送观察；GSO/GRO 聚合/分段改变内核对象粒度。[S6] [S7]

| D：阶段 | 输入→成功输出 | 失败与所有者 |
| --- | --- | --- |
| 捕获 | 网络 adapter 给出观察点、表示层、接口存在期及 `ObservationCopy` 或 `Diverted(token)` | 前者只拥有副本；drop 副本不丢线上原包，也不得默认回注副本形成重复 |
| 解析 | 只解析当前层实际齐备字段；无跨片状态的观测可按包固定处理快照 | 后续分片无首片端口时字段为 unavailable，不填 0；缺重组能力则不宣称应用解析 |
| 可选重组 | 协议/网络 owner 以明确 fragment key、存在期、预算和重叠策略形成完整表示 | 重叠/超时/超限结果明确；“旁路观察用重组”与“接管后负责再分片”是不同责任 |
| 合法变换 | 拥有处置权者产生新的完整长度、适用 checksum/offload 描述及目标约束 | 不支持该 checksum/GSO 格式则拒绝动作，原包继续或结束由原计划决定，不能改 payload 后谎称完整 |
| 回注 | 消耗一次 diversion token，经网络 owner 的 resume point/mark/hook 合同继续 | token 绑定接口存在期与安装上下文；重复使用拒绝。防循环按实际 adapter 验证，不假定一个 mark 在所有路径有效 |

正常例：网络 owner 接管一份完整 ICMP 包，用户态专用处理器读取类型/标识并产生声明支持的改写，输出带更新 checksum 的完整包；网络 adapter 复核长度/出口约束后消耗 token 回注一次。纯观察路径只记录可见字段，不回注。此例覆盖非 TCP/UDP 入口，协议/应用高级功能仍可以继续增加，不将 ICMP 变成通用消息基类。

TCP payload 长度变化还涉及序号、ACK、重传与双向状态；没有专门有状态代理合同就返回 `UnsupportedTransform`，不能靠修 IP 长度/校验和冒充合法转换。Around native 包处理器在用户态；Rust eBPF 捕获/回注属于网络模型，动态库不是内核插件。

## 6. D：选择、预读账本与服务器先发

`SelectionPlan` 给出承载类型、显式 handler 或候选探测器、允许方向、预算、未知结果动作及可用 connector；不能为了识别而访问全局业务状态。

| 状态 | 触发与输出 | 承诺 |
| --- | --- | --- |
| `Unselected` | 显式配置且能力兼容→`Selected`；否则按配置进入 `Probing` 或直接 relay | 端口只是配置条件，不是协议事实 |
| `Probing` | `Match(evidence)`、`NeedMore`、`NoMatch`、`Ambiguous`、`BudgetExceeded` 分别返回 | 只有当前证据可支持的结论；不合成业务请求“试一下” |
| `ServerPathChosen` | 按已有网络/配置证据 dial，读取 greeting 并记录双向进度 | 已选通道是既成承诺；随后取得身份不追溯改路 |
| `Selected` | 把未交付内容、元数据、待终态与所有权一次转给 parser | 每份输入只交一次，旧探测器退出 |
| `Relay` | 把尚未转发的 prefix 加回正常 relay 输入，再继续底层 read | 已转发部分不补发；没有 ledger 完整性就不称无损 |
| `EffectsCommitted` | 主动握手、改写输出、输入损失或其它状态变化已使当前透明 relay 不兼容 | 不能自动切回透明 relay；当前协议可继续则继续，否则按其失败/终止合同处理，不退回“从未介入” |

同通道已原样转送 prefix 并不禁止继续 relay，但禁止抹去发送承诺、重选上游路线或重发已转送部分；这正是下面 PR-04 的前态。

server-first 正常例：配置 SMTP 入口→connector 选定上游→上游 `220` greeting→预读日志记录已接收/未转送→一次转交 SMTP parser→转送客户端→客户端 EHLO。若只做未知探测而未识别，保留现有上游并继续 relay；不能把尚未出现的账号拿来证明此前的路线正确。

## 7. F/D：STARTTLS 与 CONNECT 的双腿交接

F：SMTP 收到 STARTTLS 后，`220` 才开始 TLS，`454` 表示暂不可用；STARTTLS 必须是 pipeline group 的最后命令。完成 TLS 后清除握手前 EHLO/扩展知识，客户端应重新 EHLO；不得在已有 TLS 中再次 STARTTLS。[S10] 这是一套 SMTP 规则，不是所有 upgrade 的统一规则。

**D：终结型 SMTP fixture 的正常次序**（透明 STARTTLS relay 则原样转送，不拆握手）：

1. 明文 greeting/EHLO 由 SMTP owner 完成，冻结这次升级的双腿 TLS 计划、认证配置和处理引用；确认客户端 CA 关系证据与支持条件，不用证书试探未知客户端。
2. 消费完整客户端 STARTTLS，记录准确末尾；非法提前 SMTP 命令不塞入 TLS。向已选上游发送完整 STARTTLS，部分写仅推进已接受前缀。
3. 收到上游完整 `220`，停止该腿明文 parser，交出任何合法预读余部。默认提案先完成上游 TLS 与目标验证，再向客户端承诺本地升级；若该腿失败，报告失败进度并结束，不降级发送后续明文业务。
4. 对客户端发送完整明文 `220 Ready\r\n`。若只写了 4/11 字节，余下 7 字节仍是明文待写；未排清前不能让 TLS writer 接手这一方向。
5. 客户端腿清晰进入握手后，把 ClientHello 所在未消费片段交 TLS，两个旧 parser 都不再消费；双腿握手状态独立。客户端腿失败不撤销上游已握手事实，也不自动重放命令。
6. 双腿都 Ready 后，SMTP owner 清除两腿各自的握手前协商知识，以 TLS 后 EHLO 重建能力；此后明文通道只属于新的 SMTP 阶段。业务认证/保存继续由应用插件决定。

上述顺序是可验证默认，不是规范要求所有代理必须先完成哪一腿；等待上游期间受升级期限约束。直通 SMTP 客户端收到 `454` 后的选择仍按其协议与配置；Loimi 不静默剥离 STARTTLS、伪造 `220` 或自动降级。

**D：CONNECT/Upgrade 转换**由 HTTP owner 先确认成功条件、实际目标约束及响应边界。H1 CONNECT 只在成功响应 head 之后进入隧道；非 2xx 不交接。必要明文/HTTP 控制输出尚未排清时不由新 parser 写隧道数据。H2 CONNECT 交付单个 stream 与其流控/END_STREAM 能力，不交整条连接；不能发送 101 代替其协议。两腿若串接下一跳 CONNECT，分别确认下一跳成功与对客户端的响应进度。（F：[S8] [S9]） 隧道不自动代表 TLS，更不代表已授权终结；成功后的 TLS 选择仍满足 [TLS 合同](</home/vcup/projects/loimi/docs/models/tls/design.md>)。

## 8. D：默认提案、更新与资源成本

这些数值只是一套可复现实验起点，**不是用户确认的生产参数，也不是 source 默认**。配置能按协议扩大限额，但必须同时通过全局容量准入；超预算不表示协议不属于产品目标。

| 项目 | D：候选默认 | F：已核查 source 对照 / 理由 |
| --- | --- | --- |
| 选择 | 显式配置优先；自动 probe 默认关闭 | dae sniff 路径按 dial mode/timeout/端口决定，不等于全协议识别 [DP1] |
| 显式启用 probe | 双向累计 16 KiB、8 个数据报、500 ms，任一先到即结束；保存实际方向/边界 | 是延迟/内存起点，不是 TLS ClientHello 或协议消息的规范最大值；大消息可配置直达专门 parser |
| raw stream buffer | 每方向 64 KiB；每方向保留独立关闭/控制推进机会；全入口受 256 MiB 总预算 | 不是 dae 的 32 KiB relay buffer 或 Tokio 默认；计入预读、队列、pending 所持存储，不重复计算共享 buffer |
| UDP 待发队列 | 每关联最多 64 报文且 256 KiB，超限 drop 新到；全入口最多 4096 活跃关联且受总预算 | 两种限额取先到；接收 buffer/批量存储也占预算，不按最大关联数预分配全部队列 |
| UDP idle | 原始 relay 候选 120 s；专门协议明确覆盖，使用单调时钟 | 不从 idle 推断业务结束；不冒充 dae 的 NAT timeout |
| fragment 重组 | 仅配置支持的 owner 开启；每组 256 KiB、30 s 且受总预算 | 超限/重叠按该协议预定策略报告；原始包观察不强制重组 |
| 更新/重启 | 新工作用新快照；在途保留旧状态；重启重新分配本地存在期 | 不恢复未证明完整的 timer/去重/预读状态，不用新 handler 接半帧 |

原始 stream 不设一个静默关闭所有长连接的固定总时长；空闲/应用 deadline 由具体 profile 给出。控制更新不任意翻转现存解释，合法 STARTTLS/CONNECT 转换则在各自准入点固定下一阶段计划。完整 state handoff 必须覆盖预读、未写后缀、重组、定时器、去重窗口、回程与 pending 所有权；缺任一项只能保留旧实例或合作结束。

## 9. D：具体向量（全部待执行）

向量通过同一 interface 运行静态与动态 adapter；编号仅为本域细化，映射原 [T 系列](</home/vcup/projects/loimi/docs/acceptance.md#51-任意协议的处理合同验收>)、[N 系列](</home/vcup/projects/loimi/docs/protocol-processing.md#6-非http验收n系列全部待执行>) 与 [A 能力](</home/vcup/projects/loimi/docs/capability-matrix.md>)，不替代原验收。

| 向量 | 输入 / 前态 | 可观察预期 | 原 ID |
| --- | --- | --- | --- |
| PR-01 server-first | SMTP 配置；客户端未发字节；上游在建连后给完整 `220` | greeting 一次到达客户端，首字节延迟不含等客户端 probe；route 在 greeting 前已固定 | T-03/T-09；N1/N2；A-TRAFFIC-01 |
| PR-02 短写＋半关闭 | raw stream 输入 `ABCDEF`；写返回 2、Pending、4；客户端 FIN；上游随后回 `42\r\n` 再 FIN | 上游恰收 6 字节一次；下游仍收 4 字节响应；两个方向分别结束。对照 LP1 需验证当前/修复行为，不能宣称已复现 | T-03；N2；A-PROTO-01 |
| PR-03 零进度 | read 容量 0；随后容量 8＋Pending；非空 write 返回 0 | 第一个不发底层 read且不报EOF；第二个等待wake；第三个 `WriteZero` 一次，无忙循环 | T-03/T-15；N2/N10 |
| PR-04 probe 回退 | 已预读 `01 02 03 04`，前 2 字节已原样转送；预算耗尽未识别 | ledger保留进度；relay只补 `03 04`，不再发 `01 02`；目标不重选 | T-09/T-10；N1 |
| PR-05 空/截断报文 | 完整零长报文；另原长2000、captured1200、MSG_TRUNC | 前者交一次零长事件；后者报告2000/1200并drop，不交完整消息、不relay残片 | T-04；N3；A-TRAFFIC-01 |
| PR-06 控制截断 | payload100字节完整但MSG_CTRUNC且原目标缺失 | 透明adapter报MissingMetadata/drop；不猜目标。普通显式入口无此必需字段时按其合同另判 | T-04/T-06；N3 |
| PR-07 UDP_GRO | 接收3000字节，合法segment-size1200，元数据完整 | 交1200/1200/600三报文，共享来源标aggregate；不交单个3000字节CoAP消息，不伪造三个精确wire时间 | T-04/T-14；N3/N9 |
| PR-08 MTU | 待发完整报文1500字节，adapter返回本次EMSGSIZE与已知路径限制 | 报NotAccepted/TooLarge；不发“余下部分”，不擅自生成应用分片/ACK；协议可另规划新消息 | T-04/T-12；N3 |
| PR-09 存在期 | association a/7 idle退场，同tuple建立a/8；a/7 late完成；协议包含旧nonce | late只结束a/7操作，不删a/8；旧nonce不复活旧parser；无nonce则显式记录不可判定性 | T-06/T-13；N7/N8；A-LIFE-01 |
| PR-10 STARTTLS 成功 | 上游220＋TLS Ready；下游`220 Ready\r\n`只写4字节后Pending，随后7；合法ClientHello | 11字节全部明文按序发完再TLS；两腿各一owner；双Ready后重新EHLO，不沿用旧扩展集 | T-07；N5；A-CRYPTO-01 |
| PR-11 STARTTLS 失败 | 上游TLS已Ready，下游握手证书拒绝或非法提前SMTP命令 | 记录哪腿与哪个进度失败；不把下游成功/上游ready混同，不降级或重放 | T-07/T-15；N5 |
| PR-12 CONNECT 范围 | H1成功head后进入隧道再一侧关闭；另H2 stream3 CONNECT reset而stream5普通请求活跃 | H1按其profile尝试排出closed-side outstanding后close both；H2仅结束stream3关联，stream5继续 | T-07/T-15；N5 |
| PR-13 packet 表示 | 64 KiB GRO对象且分段信息未知；ObservationCopy handler请求drop/reinject | 不声称64KiB线速原包；副本drop不影响原包；无diversion token拒绝回注，缺metadata拒绝相应改写 | T-14；N9；A-TRAFFIC-01 |
| PR-14 packet 成功 | 完整ICMP diverted token q，已支持checksum变换，网络约束允许；重复提交q | 第一次有效包回注一次，checksum按声明正确；第二次拒绝token已消费，不产生循环 | T-12/T-14；N9 |
| PR-15 取消/晚完成 | op17取消后先迟到完成再重复完成，handler持旧运行代 | 一个协议终态，真实进度不丢；晚完成不重入业务，重复通知不双release；实际退出前旧lease存活 | T-13/T-15；N7/N10 |

## 10. U：闭合方式与上游归属

- LP1 是静态行为差异，不是已复现故障。先以 PR-02 做固定版本差分，再决定兼容 profile 或经评审的改进；通用双向 relay 修复归相应上游 Rust module，Loimi 不复制一套私有 loop 长期维护。
- 还未证实目标内核/hook 下的 checksum/GSO/GRO/VLAN 元数据完整度、Rust recvmsg/回注 adapter、背压与取消的真实调度行为。PR-05～14 须实际 Linux adapter 验收；不能以 fixture 或可编译代替。
- 本文不声称内置所有协议。MQTT/CoAP 的具体子集由专门模型继续核查；STARTTLS仅SMTP fixture，不推出任意带内升级的规则。DTLS/QUIC 的加密、重传/路径验证见 TLS 研究，各自 module 保持独立。
- 当前数值是候选预算；需要以合法大握手、服务器先发、长idle、多实例洪峰验证误判/资源成本。失败调整预算和adapter，不缩减完整网络、任意协议或全Rust目标。

## 来源索引

本地文件均为 §1 固定 HEAD；仅所引路径/段落作为事实，不借测试文件名冒充运行结果。

[LP1]: </home/vcup/projects/landscape/landscape-gateway/src/sni_proxy.rs#L89-L138>
[DP1]: </home/vcup/projects/dae/control/tcp_sniff_policy.go#L21-L151>
[DP2]: </home/vcup/projects/dae/component/sniffing/conn_sniffer.go#L54-L109>
[DP3]: </home/vcup/projects/dae/control/udp_ingress_batch.go#L19-L60>
[DP4]: </home/vcup/projects/dae/control/udp_endpoint_lifecycle.go#L41-L185>
[DP5]: </home/vcup/projects/dae/control/raw_udp_linux.go#L18-L138>
[S1]: <https://www.rfc-editor.org/rfc/rfc9293.html#section-3.6>
[S2]: <https://docs.rs/tokio/1.48.0/tokio/io/trait.AsyncRead.html>
[S3]: <https://man7.org/linux/man-pages/man2/recvmsg.2.html>
[S4]: <https://man7.org/linux/man-pages/man7/udp.7.html>
[S5]: <https://man7.org/linux/man-pages/man2/send.2.html>
[S6]: <https://man7.org/linux/man-pages/man7/packet.7.html>
[S7]: <https://docs.kernel.org/networking/segmentation-offloads.html>
[S8]: <https://www.rfc-editor.org/rfc/rfc9110.html#section-9.3.6>
[S9]: <https://www.rfc-editor.org/rfc/rfc9113.html#section-8.5>
[S10]: <https://www.rfc-editor.org/rfc/rfc3207.html#section-4>

S2 的写入部分另读 [Tokio 1.48.0 AsyncWrite](<https://docs.rs/tokio/1.48.0/tokio/io/trait.AsyncWrite.html>)；这是固定版本 interface 证据，不是给 Loimi 或 Landscape 锁依赖版本。RFC 实际获取的是同编号 `.txt` 正文；链接 HTML 锚点只为便于定位同一章节。DP1 的预读 read/错误处理另见 [tcp_sniff_policy:274–310](</home/vcup/projects/dae/control/tcp_sniff_policy.go#L274-L310>)；DP3 batch 所有权另见 [udp_ingress_batch:149–182](</home/vcup/projects/dae/control/udp_ingress_batch.go#L149-L182>)。
