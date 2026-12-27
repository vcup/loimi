# TLS 信任、终结与证书材料生命周期

状态：设计研究，未实现或运行验证。TLS 是各协议可选的安全分支，不是网络、明文应用或所有高级功能的前置条件。模型关系见 [设计](<../../design.md>) 与 [模型关系合同](<../../model-map.md>)；承载交接、STARTTLS 和 CONNECT 细节见 [协议模型](<../protocols/design.md>)；本域术语见 [TLS 词汇](<GLOSSARY.md>)。

**v0.7.0 实现状态（2026-12-17）**：本文的 TLS 模型仍是通用 TLS 信任/终结/证书生命周期设计，**不等同于 v0.7.0 的管理面 TLS**。v0.7.0 仅实现 `management.tls`：自签证书自动生成/轮换（state dir，DER，0600）、外部证书 `cert-file`/`key-file`、`server-name` 作为 SNI/校验名与自签 SAN、`ca-file` 作为客户端信任锚；远程管理必须 TLS，CLI 拒绝非回环明文且无跳过校验选项。ACME、证书签发/续期/撤销、透明 TLS 终结、DTLS/QUIC 等仍属本文后续设计，未实现。验收见 [v0.7.0 验收](../../product/v0.7.0-acceptance.md) §1。

**证据标记**：F＝固定源码或已 fetch、读取的一手规范事实；D＝loimi 设计提案，包括具名候选默认；U＝尚未核实/实现/运行的假设。F 不证明 loimi 已有能力；D 不冒充参考项目默认。本文不增加客户端 agent、设备安全等级、强制沙箱、插件业务存储规则或 CA 探测。

## 1. 固定基线与事实边界

本轮只读记录两个本地参考库的 `git rev-parse HEAD`、`git status --short` 和 remote；HEAD 固定、status 为空，无 source 修改。源码行链接均基于所列版本，不代表用户生产部署版本。

| 来源 | 固定版本 | 本文核查 |
| --- | --- | --- |
| Landscape | `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；`ThisSeanZhang/landscape` | 证书配置、ACME、SNI resolver、server TLS 与上游校验例外 |
| dae | `460cec77f4365abfd9ea6fae04b66466dd4861cb`；`daeuniverse/dae` | 被动 TLS/QUIC 元数据解析及限制 |

| F：固定源码 | 事实与边界 |
| --- | --- |
| Landscape 有 Manual、Generated、ACME 三种 cert type；配置含 domains、private key、certificate、chain、expiry、issued time、status、`for_api/for_gateway`、ACME account、challenge、`key_type`、`auto_renew`、`renew_before_days`。[LC1] | 这是其可见对象结构。ACME account 是签发身份，不是应用账号、插件发布者或 TLS 客户端信任关系 |
| schema 默认 ACME challenge 为 HTTP port 80、`key_type=EcdsaP256`、`auto_renew=false`、renew-before 30 天；Generated 默认 validity 365 天；cert type 默认 Manual。[LC1] | 是字段反序列化/默认事实，不等于运行时都能执行。尤其 challenge 的不一致见下一行 |
| 同一固定版本的签发路径对 HTTP challenge 返回 `only DNS-01 challenge is supported`，随后仅寻找 DNS-01；wildcard 前缀被去掉后写 DNS challenge。`do_issue` 调用 `order.finalize()` 无 key-type 参数。[LC3] | 故配置 schema 允许 HTTP 不代表此路径支持它；`key_type` 字段存在不证明 finalize 使用了该值。instant-acme 依赖实现未查，不能判定库的默认值或其它构建路径是否生效 |
| Landscape ACME 状态路径验证 registered account，创建订单、建立 DNS record、等待传播、通知 challenge、poll Ready、finalize、poll certificate；成功持久化链与 private key 后设 Valid。renew loop 每小时检查启用的 ACME Valid 证书，阈值为 expiry 减 `renew_before_days`；启任务前把同一配置状态改为 Processing。[LC3] [LC4] [LC11] | 一小时、45 秒 DNS wait 等是此固定实现事实，不当作 loimi 候选默认或规范要求；取消/错误分别留下状态与消息 |
| 证书变更通知分别 reload API 和 gateway resolver。reload 只收 usage flag 匹配、status=Valid、证书和 key 存在的项；gateway 无 fallback，API 配置 fallback；解析器用 SNI exact/wildcard/fallback immutable snapshot 并 swap。[LC2] [LC5] [LC6] [LC9] | gateway 和 API 是不同证书用途与 resolver；证书数据提交及 TLS快照 swap 并非一个跨存储/运行时事务 |
| Landscape gateway `build_tls_server_config...` 使用无 client auth，ALPN 列表仅 `h2`,`http/1.1`。[LC2] | 这是 server config 边界；不能据此声称其实现透明全协议 MITM、TLS client-certificate 验证或任意 ALPN |
| 上游 HTTP target 存在 `skip_cert_verify`；只有显式为 true 时，代码同时关闭 cert 与 hostname verification。[LC7] | 这是上游 adapter 可选危险行为，不是应沿用的安全默认；loimi 的一般 connector 提案默认验证目标和参考身份 |
| dae TLS SNI sniffer 有 ClientHello 最大假设 4096 bytes，解析记录首 record 内可见 SNI；QUIC 有专门 helper 引用。[DP1] | 被动识别只返回元数据；限制到首 record/长度假设不是通用 TLS parser，也不能证明正确支持多 record ClientHello、ECH 内名、握手或解密 |

## 2. F：规范能支持什么，不能推出什么

所有 URL 指向已 fetch 的官方原文对应 HTML 锚点；官方 `.txt` 正文已由 HTTP 客户端取得并读章节。规范的关键词只在各自适用条件下成立。

| 一手来源与 F | 设计后果 |
| --- | --- |
| TLS 1.3 §2.2：PSK 恢复会使新握手密码学关联到先前连接；§2.3/§8：0-RTT 不具备一般的跨连接 replay 保证。[S1] | 恢复不能随意跨 endpoint、SNI、验证方向、ALPN 或 policy context 共享；early-data 有单独接纳/重放语义，不等普通新握手完成 |
| TLS 1.3 §4.3.1：ServerHello 后是受握手密钥保护的 EncryptedExtensions；§2.2/§4.4.2：PSK 恢复可以不发送 Certificate。[S1] | 旁路不能沿用早期 TLS 版本关于明文 ServerHello ALPN/证书的可见性；endpoint 的协商结果和被动 sniff 输入分开 |
| TLS 1.3 §4.4.3：CertificateVerify 是对当前握手 transcript 的私钥持有证明。[S1] | mTLS 终结形成不同 transcript；直接复制下游 Certificate/CertificateVerify 不能证明 loimi 在上游握手拥有客户端私钥 |
| RFC 6066 §3：SNI 的 DNS hostname 是 ASCII/A-label 表示，区分大小写不敏感，不能填 IP literal；服务端可用它引导证书选择。RFC 7301 §3：服务端选择已注册的 ALPN 名称，双方本次握手选值决定当前协议。[S2] [S3] | SNI 是对端提供/加密保护之外可能可见的名称提示，不是 DNS 答案、目标真实性、CA 信任或应用身份。ALPN 不用任意 prefix match；没有共同协议时可能失败 |
| RFC 9525 §§4、6.1、6.3–6.6：验证方先独立构造 reference identifiers，再匹配 presented cert；DNS-ID 按标签 ASCII case-insensitive；受支持 wildcard 只能完整左侧标签且只匹配一个 label；IP-ID 逐 octet 比对。[S4] | 不能从对端提供的 SAN/证书反向挑一个名字来“证明它自己”；DNS CNAME 中间名不自动成为 reference identity |
| TLS 1.3 §4.3.2：服务端可要求 client Certificate；§4.4.2.4：收到空客户端证书时服务端可选择继续按未认证客户端处理或拒绝。[S1] | mTLS 是独立验证关系/产品配置，不是 TLS 默认为已验证；TLS 建连成功不等应用认证 |
| TLS 1.3 §6.1：TLS `close_notify` 说明发送者不再发送；底层运输先关闭时接收者不能知道TLS数据是否全到。发送方向关闭不自动关闭反向。[S1] | Endpoint报告TLS truncation/unknown；协议仍独立判断其framing，应用保留已有提交证据。不能将未知尾部当完整，也不能倒推抹掉此前已完成消息 |
| RFC 9849 §1/§3：ECH 加密内层 ClientHello，可隐藏真实 SNI 与 ALPN 列表；观察者可能只见 outer/public name。[S5] | 旁路 sniff 不得把 outer SNI 冒充 inner origin；无法取得内名时按 unavailable 保留 relay/基础规则 |
| DTLS 1.3 RFC 9147 §§3–5：保持数据报丢失/乱序语义；record/handshake 各有序号/fragment/retransmit/replay rules，application data 不因此变成可靠 TCP stream。[S6] | DTLS 是独立 datagram TLS model，不拼包成 TLS byte stream |
| QUIC RFC 9001 §4：QUIC 以 CRYPTO frame 承载 TLS handshake，可靠交付握手数据；QUIC transport 拥有 packet number、流控等。RFC 9000 §§8–9：路径验证/连接迁移需协议证据，地址变化本身不证明身份。[S7] [S8] | TLS handshake engine 与 QUIC transport 有明晰协作 seam，不能重写 UDP payload 取得“TLS 改写”能力；路径迁移由 QUIC owner 验证 |
| ACME RFC 8555 §7.1.6：challenge、authorization、order 有不同状态；order 从 pending→ready→processing→valid/invalid，签发失败可终止 order。[S9] | 签发操作状态与已激活 serving material 是两个状态机；一个 operation 失败不意味着旧密钥/证书天然失效 |

## 3. 模型及最小 interface（D）

TLS module 隐藏握手、证书解析/协商、key handle、警报、shutdown 与验证过程。协议 module 只提交适配本端点的 stream/datagram channel 和计划；TLS 不拥有 NetworkDevice、DNS view、HTTP Exchange、业务账号或扩展运行代。是否一 TLS module/多个内部 Rust module 由实现 seam 决定，不要求每个状态都单独 crate。

| Module / owner | 语义 interface 提案 | 返回值与责任 |
| --- | --- | --- |
| TLS server endpoint | `accept(channel, ServerTerminationPlan)` | `Established{clear_io, peer_evidence, negotiated}` 或带 stage 的 `HandshakeFailed`；展示对端验证结果，不杜撰客户端 CA 状态 |
| TLS client endpoint | `connect(channel, ClientAuthenticationPlan)` | `Established{clear_io, peer_evidence, negotiated}` 或失败；应用先给 origin/node 的 reference identity 与 trust profile，不让握手代码按响应证书自选名称 |
| TLS 服务 endpoint | `accept(channel, ListenerCertificatePlan)` | 显式 API/管理/反向服务 listener 按用途接收 TLS；不需要客户端本地 CA 信任库信息 |
| 可选透明检查用例 | `select_interception(captured_flow, evidence, config_revision, protocol_capabilities)` | `Relay / Intercept(plan) / NoUsablePlan`；只对捕获的应用流执行 CA关系与范围检查；未知时不出探测证书 |
| 证书管理 | `prepare_material(intent)`、`publish_candidate(candidate, expected_revision)`、`watch_active(purpose)` | `Prepared(candidate, report)`、CAS/validation 错误、具体 purpose 的 active snapshot；签发操作、材料、resolver publish 单独可见 |
| TLS 回收 | `retire(material_id, precondition)` | `Retired / StillReferenced / InvalidPrecondition`；握手和 resumption 引用退出前不能销毁 key/provider state |

`ClientAuthenticationPlan` 包含真实目标 `ReferenceIdentity`、源站或代理节点的独立 trust profile、协议要求与适用版本；`ServerTerminationPlan` 则包含实际要出示的本地 leaf 选择规则、签发目的、ALPN/版本能力与来源配置。双方 profile 不能因函数都执行“verify”就共用一个 trust store。TLS 连接是一条client/server关系、一次握手；终结代理用例的下游TLS连接和上游TLS连接各自有独立endpoint、一次握手、crypto state、验证证据和生命周期。用例协调两条连接，不把它们合成一个TLS connection。

Rust 暂选候选：固定 Landscape Cargo manifest 声明 rustls 0.23.45 并启用 `ring`，gateway 用 Tokio rustls；cert 代码基于 rustls `CertifiedKey`。[LC8] [LC12] [LC2] 这只证明参考 repo 的声明依赖，不证明 loimi 接口/证书存储、Rust 端点对所有 TLS/DTLS/QUIC 的可行性或全部构件许可；Rust 源码/外部依赖仍按 [ADR-0002](<../../adr/0002-rust-source-and-reference-reuse.md>) 分列审计。未运行 loimi 编译、探针或性能测试。

## 4. D：验证方向和证据模型

“CA 信任”主体是 TLS 客户端应用/信任库/验证规则，客体是某 CA 证书链。它不是“设备安装标记”，也不代表所有应用同一 trust store。普通设备无需 CA 正常运行网关。在可选的透明应用流检查用例中，显式已知关系可作为是否检查/终结的配置前提；未知不等于拒绝或信任，未知关系不作信任探测并保持客户端到源站的TLS。一次观测不能自动读出客户端本地 trust store。显式配置的API/管理/反向gateway TLS server listener是不同的endpoint服务合同：按listener及所选server certificate执行正常server handshake，无需先知道每个客户端是否接受某CA，也不因未知关系拒绝接入。若某次应用流终结握手完成且收到peer Finished，可说该次握手完成，不能由此推断该app永久接受所有loimi CA。

| 验证关系（F：方向） | D：数据归属、验证内容 | 与其它方向严格独立 |
| --- | --- | --- |
| 客户端 → loimi | 下游应用验证 loimi 出示 leaf；由该应用信任库对其签发 CA 的接受决定；loimi 按可配置范围挑选其可签名 leaf | 不证实 loimi 将信任源站；配置/安装未知不准试探式出证 |
| loimi → Origin | 上游 TLS client 按应用目标输入独立构造 reference identity，并使用 origin trust profile 验证链、用途和名称 | 不能仅取 SNI 或对端 SAN 替代预期 identity；一个 target 下不同 endpoint 共享此逻辑目标但须重核实际地址约束 |
| loimi → Egress Node | 代理/出口协议由其 owner 指定节点身份与证书验证规则 | 不借用 origin CA profile；直连不自动存在 node identity |
| 服务端 → TLS client | 只有配置此 TLS leg 要求 client auth 时，loimi 才验证对端客户端证书并报告是否存在、验证结果、profile revision | 没请求 Certificate 时没有此类证据；未提供/空证书不等于成功认证 |
| 插件 publisher → loimi runtime | 签名/digest/ABI 信任由扩展模型验证 | 不属于 TLS 关系，更不作为 CA 安装推断 |

**D：状态不压成 boolean。** 保留 `TrustConfiguration{role, trust_store_id, revision, policy}`，其结果为 `AcceptsConfiguredCA / DoesNotAccept / Unknown`；只在配置或可信本机控制面可证明时给前两项。握手另产 `PeerEvidence{role, expected_identity, chain_fingerprint, validation_result, negotiated, session_kind, observed_at}`。client trust relation 不能被网络层主动扫描或由一次外部探针臆测。对无/未知CA信任关系的**被透明捕获应用流**，`select_interception` 返回 Relay；对明文应用、普通 HTTP、可见metadata插件没有此条件。显式TLS server listener走其自身`accept(ListenerCertificatePlan)`合同，不调用`select_interception`。

## 5. D：TLS client hello、证书匹配与正常成功流程

### 5.1 普通端到端 TLS（不终结）

1. 网络入口按网络规则选内核转发或声明的 TLS relay；可选被动 parser 只读有限明文字段，保留原始 prefix/分段与预算。
2. SNI 若可见，仅是 client hello 提供的 hostname 提示；若 ECH/无 SNI/跨首 record/超预算，则 `unavailable`，不查证书、不插入本地 CA 中间人证书探测信任。
3. TLS 字节向源站端原样中继，网络拒绝规则继续生效；不能把这个连接表示成解密 HTTP Exchange 或空正文。
4. Relay 只报告自己实际观察到的运输 FIN/reset/timeout 与字节进度。TLS 1.3 的加密 alert 在此通常不可辨认，不能声称收到或缺少 close_notify；只有真实 TLS endpoint 才能作 §5.2/§7 的 TLS 关闭判断。

### 5.2 被透明捕获的应用流：可选终结

本小节只讲客户端原本要连接源站、被网络规则捕获后由loimi评估是否做可选检查的流量；不覆盖显式API/管理或反向gateway listener。

1. 由已有配置和正向范围证据决定 `Intercept(plan)`；客户端CA接受关系、该捕获流是否在显式终结范围内、协议适配器是否支持是三件不同的事实。未知或不支持在发出本地证书前选 Relay/按独立网络规则拒绝。
2. 根据预期服务选择证书。收到的 SNI 只能在配置授权的名称集合内引导选择；不匹配、ECH outer name、不含SNI且无明确 fallback、无可签发 key 均返回无可用计划，不能从收到的 certificate SAN 找一个适配名字。
3. loimi 以 TLS server 身份与下游握手，输出 `DownstreamHandshakeResult`，含使用的本地 material ID、协议版本/密码组/ALPN、客户端证书 evidence（仅若请求）、关闭/早期数据状态。握手仅证明该 leg 完成。
4. 内层协议 owner 在明文上按自身 framing/状态解析。若直到明文 key 才可选出口，只在该协议允许的发送承诺前执行；它不会 retroactively 改变已建立上游通道。插件决定业务身份、是否存储与业务结果。
5. connector 以原始目标/协议明确的 logical origin name 建立上游 TLS；用 origin 验证配置核对实际目标服务器证书，不复用下游签发 CA 接受关系。出口代理节点另经 node profile 验证。服务端 mTLS 要求若无相应显式客户端凭证/策略，必须在不可逆发送前报告 `Incompatible`，不能把原 client 私钥当代理凭证。
6. 两条 TLS leg 的握手状态及数据分别背压。协议 handler 只接收到已经完成其所需验证阶段、且实际可解密的内容。TLS 成功不等于内部业务字段存在、业务身份认证、对端收到、账目提交或业务保存。
7. 完整协议终态后各 leg 发出适用 close_notify，再按 carrier shutdown profile 关闭；TCP EOF 早于 close_notify 则保留 truncated 结果。排空所有引用后回收握手材料。

认证、协议选择/协商和提交点语义见 [RFC 8446 §§4.4.2、6.1、8][S1]、[RFC 7301 §3][S3]、[RFC 9525 §6][S4]。此成功路径是 loimi 提案，不声称固定 Landscape `ServerConfig` 已执行上述全链。

### 5.3 显式 TLS 服务 endpoint：正常成功流程

配置管理/API或反向gateway listener `L`、hostname匹配及用途证书 → 准备并发布可用server material → 接受客户端TCP及ClientHello → 按该listener的SNI/默认材料与ALPN配置完成server handshake → 将clear_io交给该listener声明的协议owner → 按该协议与TLS关闭合同收尾。客户是否信任这份公开CA或私有CA证书由客户端自己的验证决定；loimi不先要求客户端安装记录或CA状态登记。客户端可能握手拒绝，服务端就报告这次失败，不把它转换为网络设备分类。反向gateway需要上游TLS时再按origin profile建立独立连接；管理listener可以没有上游TLS连接。

TLS server角色被复用，**接纳用途不同**：显式服务按listener证书计划接入，透明检查按已知客户端关系/范围选择是否介入原本的端到端会话。两者最终都需合法证书/密钥和真实握手结果，但不能共享一条“CA未知必relay”的准入规则。

### 5.4 DTLS / QUIC 独立组合（F/D）

F：DTLS保护的application data保留丢失/乱序属性；DTLS握手另有重传与fragment reassembly。QUIC把TLS握手承载在CRYPTO frame，TLS负责握手密码状态，QUIC负责可靠交付、packet protection集成、stream与路径；QUIC client的handshake complete与confirmed不是同一时点。[S6] [S7] [S8]

| D：实际owner与正常流程 | 输出/状态合同 | 失败及工作范围 |
| --- | --- | --- |
| DTLS module接收完整datagram → handshake epoch/fragment状态机 → 按需重传握手 → 对端验证完成 → 交付认证通过的application datagram | DTLS record序号/epoch/replay窗口由DTLS实例拥有，不交给普通UDP association；关联可持有多份record或fragment，不拼成byte stream | 丢失握手由DTLS恢复，丢失application data不由UDP/TLS层假装可靠；默认启用支持的replay保护，失败只作用此安全关联 |
| QUIC module接收UDP datagram → Initial/Handshake packets与CRYPTO → TLS验证/协商 → QUIC确认相应阶段 → 向内层交付独立stream或受支持的datagram能力 | 每条stream具有自身读/写终止与流控；connection同时管理packet编号、密钥阶段、连接级流控及CID。HTTP/3只是内层候选，不是QUIC别名 | 迁移需受保护packet认证和path validation等协议证据；仅相同CID/五元组变化不足以建立业务身份。单stream失败与connection失败分别报告 |

D：两个安全协议可复用证书材料和方向明确的验证设施，但不能套用`accept(raw_tls_stream)`；各自状态/引用保持到自己的安全退出点。没有支持/密钥时保持可用原始datagram relay，不能改写认证保护内容。普通客户端CA检查规则仍只用于主动介入它原本端到端安全通信的场景，显式DTLS/QUIC endpoint按自己的listener/profile正常接入。具体Rust DTLS/QUIC adapters及所支持扩展是U，不因上述组合模型而声称已经可用。

## 6. D：证书签发、准备、发布与轮换

### 6.1 区分三个对象

| 对象 | 所有者及状态 | 失败影响 |
| --- | --- | --- |
| `IssuanceOperation` | management/TLS cert owner；申请、challenge、验证、签发、读回、完成/失败/取消 | 只说明这个操作；不直接表示 active key/chain 已变或已无效 |
| `CertificateMaterial` | TLS cert owner；candidate、validated、active-for-purpose、retiring、revoked/expired | 有 leaf/chain、匹配 key、用途、身份集合、有效期与 private key handle；按 material 自身状态决定能否新握手 |
| `ResolverSnapshot` | API 或 gateway TLS listener 自己持有、对该 purpose 的 host→key 快照 | publish 新快照只影响其后握手；已有 TLS connection 继续引用其 handshake state。publish fail 不等于删除旧快照 |

### 6.2 证书用途、签发者与 key handle

F：Landscape Generated路径给参数设置ServerAuth并对生成的key调用`self_signed`。[LC10] 它是自签服务证书的证据，不是本地检查CA、CA分发或按需签发任意源站leaf已经实现的证据。ACME HTTP-01/DNS-01验证所请求名称的控制，不替用户客户端安装CA，也不授予签发其它站点证书的CA权限。[S9]

| D：用途 | 材料来源与owner | 轮换与隔离 |
| --- | --- | --- |
| 管理/API或反向服务server证书 | TLS证书管理导入或ACME取得用户控制名称的leaf/chain；也可显式配置自签server证书 | 按listener purpose发布；不修改普通设备CA关系或透明检查范围 |
| 本地检查CA及其签发leaf | 专门`LocalIssuer`使用明确配置的CA signer，验证CA用途/签发限制并为允许的目标身份签leaf；不把Generated server证书当CA | issuer ID/revision独立。默认不自动创建新CA或跨用途复用CA私钥；CA替换不能被解释为客户端已信任新CA |
| upstream mTLS客户端凭证 | origin/node owner显式提供该目标可使用的client-key handle与client证书链 | 不借下游peer证书/私钥，不跨两个目标默认共享；对端identity验证与本端client credential分别配置 |
| ACME account key | ACME账号owner持有用于协议授权的key；与server key/本地CA signer分开 | account key轮换不自动换server certificate或客户端CA信任 |

D：`KeyHandle`包含key身份/用途/版本、支持的签名操作和存活引用，不把PEM字符串放进每次协议事件。签发/导入完成后先验证证书与key的对应，再发布不可变material；普通协议handler只拿clear_io/必要证据，不顺带取得CA signer。这里约束正规interface和设施自身秘密处理，不承诺native插件无法绕过接口读环境，不规定业务插件应保存哪些业务数据。

本地检查leaf候选默认有效期为24小时且不超过issuer有效期，cache键含issuer revision、规范化允许身份、签名算法与用途；cache未命中可在握手预算内签发，失败不使用名称不符的fallback。CA轮换先准备新signer与按配置声明的新接受范围，新检查连接分别选对应issuer；旧连接不重新握手、不自动信任新CA。root交叉签名、自动trust-store部署及硬件key存储未研究，不自动启用。

### 6.3 成功签发并激活

1. 管理请求校验 purpose、服务身份、签发方式、ACME account、挑战类型、key policy 与 CA/profile revision；为用户可查询操作分配 ID。验证确认 name 在用户有权管理范围内；ACME account credential 仅属于签发 client。
2. 在 active store 外创建 candidate key handle 及受限权限的私钥；建立 issuance operation。对 ACME，按 RFC8555 创建 pending order；逐 challenge 完成授权。只做已实现 challenge method；明确 unsupported 返回可定位错误，不按 DNS 成功冒充 HTTP challenge。
3. polling 到 order Ready 后 finalize 并取回完整链；验证证书/密钥 pair 相符、身份覆盖已请求 reference identities、链/有效期/算法/签发用途满足当前 endpoint policy。任何失败只清理 candidate 能拥有的临时资源，保留 operation error；不覆盖 active material。
4. 以 `expected_material_revision` CAS 再检查 purpose、证书状态和撤销/删除请求。成功则写入 candidate 与不可变 material ID，并单独组装 API/gateway 或指定 TLS endpoint 快照；绝不把签发过程中“Processing”配置对象直接塞作新握手材料。
5. 原子发布只针对单一 listener/purpose revision。发布结果中保存 operation ID、material ID、snapshot revision。多个 TLS listener 不承诺全局原子；一个 listener 失败可报告部分应用。重复相同操作返回同一操作状态或按明确 retry key 合同处理，不偷偷重复发证。
6. 成功握手以其取得的 material/revision 持有既有 crypto state。下一 handshake 取得新 snapshot。旧 material 先停止新选择，仅在仍未到期、未撤销且该 purpose policy 允许时作为明确的 temporary fallback；超过该条件绝不回退到它。所有旧握手、ticket/key 引用离开后才退役 secret material。

上述 dual-state 是关键设计纠正：固定 Landscape renew loop 先把唯一配置状态改 Processing，再按 `Valid` reload；因此静态代码路径会让旧的仍未到期 material 离开新建快照。不能称它已在生产复现。候选 loimi 应用分离 `RenewalOperation` 与 `ActiveMaterial`，candidate 验证发布前服务旧 material；过期或 revoked 的旧材料不可为减少中断而盲用。仅旧 snapshot 仍引用旧对象，不能绕过证书有效期或撤销状态。

### 6.4 失败、撤销与启动恢复

| 状态/错误 | D：外部结果 | Active snapshot 规则 |
| --- | --- | --- |
| `Requested → ChallengePending → Validating → Finalizing` | 查询 operation 展示阶段、最近远端错误、deadline、取消状态 | 不变 |
| 授权失败/不支持 challenge/ACME account 不可用 | operation `Failed(code, evidence)`，candidate 清理完成后才确认无残留；owner 可修 config 后另起操作 | 旧 material 仅按有效期/撤销/policy使用 |
| candidate 不匹配用途或 identity、key不匹配 | `CandidateRejected(field, reason)`；不发布 | 不变 |
| CAS revision 过期、已并发 revoke/delete | `StaleCandidate`，不得覆盖新决定 | 新决定优先；不恢复旧操作覆盖 |
| 存储成功、resolver publish 失败 | 分报已持久化、运行未应用/漂移和重试操作 | 对该 resolver 保持旧 snapshot，但只允许旧材料在仍有效且策略允许时服务；否则选择 relay/拒绝 |
| renew operation 失败 | failure 可重试，仍可查；不覆盖当前合法 active | 旧有效证书继续，直到阈值政策/到期 |
| material 过期/撤销/私钥不可读 | 新握手不得用该材料；记录可查询错误 | 不回退至 expired/revoked。可选 endpoint 按授权选择 relay；强制TLS接口显式失败 |
| restart 期间 operation pending | 先读持久状态并恢复/查询 operation；未知远端结果视作 uncertain，不盲重复 finalize | 先只发布重新验证过的当前 active materials；无有效材料不猜测恢复旧 pointer |
| 删除某个 material | CAS标记不再准入；等待/按策略终止 in-flight 对应握手与 resumption refs 后清除 key | 只删除该 material 自己的 mappings，不删其他证书覆盖的同名域 mapping |

吊销请求成功的时间、CA 通知与本地 resolver 移除不是一个原子事件；应以 TLS policy 选择和 listener snapshot 分别报告。撤销可能要求立即拒绝新握手，不可因缓存 fallback 而绕过。对已建立的 connection 是否立即 abort 属于 purpose 策略，必须明确其影响，不承诺已发 bytes 回滚。

## 7. D：材料与 handshake state 表

### 7.1 Per-leg TLS

| 当前状态 | 事件 | 后继/可见结果 |
| --- | --- | --- |
| `UnselectedInterception` | 被捕获流满足检查范围/关系配置且材料可用 | `ServerHandshaking`；本次下游TLS连接计划固定 |
| `UnselectedInterception` | 客户端CA关系未知或检查配置/协议不支持 | `Relay` 或独立网络拒绝；不出探测证书 |
| `ListenerAccepted` | 显式TLS服务listener已有合法certificate/protocol plan | `ServerHandshaking`，无需客户端CA关系登记；无可用server材料则endpoint失败，不变成未配置的透明relay |
| `ServerHandshaking`/`ClientHandshaking` | 握手完成且需验证的对端符合 profile | `Established(role, material-or-peer-evidence, negotiated)` |
| 握手中 | 版本/证书/身份/ALPN/key/alert 错误 | `Failed(stage, alert-or-validation-error, progress)`；不得假装未读写握手 bytes |
| `Handshaking` | TLS 1.3 early-data offer | `EarlyDataOffered` 独立结果；默认reject，绝不提前交业务handler。完成握手后的1-RTT数据另处理；拒绝0-RTT不等于拒绝所有正常连接 |
| `Established` | key update / app record | 原 endpoint owner 更新 record epoch/state；协议只见解密后的完整 TLS plaintext bytes，不拥有 TLS record 序号 |
| `Established` | 收到peer `close_notify` | 结束本地TLS read方向（peer write结束）；不因此自动关闭本地write，是否继续输出由所属协议决定 |
| `Established` | 本地批准的输出排空并发送本地 `close_notify` | 结束本地TLS write方向；本地read仍可按协议继续，不能假设peer已关闭 |
| `Established` | TCP EOF/reset而未收到peer `close_notify` | `Truncated(known_bytes)`，TLS层非完整close；已完成协议消息/业务提交证据不撤销，待定尾部仍不完整 |
| 任意 | cancel/revoke或配置发布 | 普通配置发布只影响后续准入；cancel/revoke按该操作明确的作用范围停止新工作或请求关闭现存连接，保留真实进度。TLS mode不随resolver publish原地翻转 |

### 7.2 Certificate material 与证书操作

| 维度 | D：state / transition |
| --- | --- |
| 签发操作 | `Created → PendingChallenge → ChallengeProcessing → Ready → Finalizing → CandidateAvailable → Completed`；任一步发生远端/本地失败进入 `Failed`，用户 cancel 为 `CancelRequested → Cancelled/OutcomeUnknown`，视远端是否已处理而定 |
| 材料 | `Candidate → Parsed → KeyPairValidated → IdentityAndPurposeValidated → Eligible → Active(purpose)`；renew candidate 可同旧 material 同时存在 |
| 轮换 | new snapshot publish CAS 成功后 candidate 成为新准入材料；旧 material `Retiring`，只允许对仍有效/未撤销/policy允许的新握手做显式 fallback |
| 不可逆状态 | expired/revoked/key destroyed => 不可回到 Active；renew 失败不能伪造续期 |
| listener snapshot | `Prepared(revision n+1) → Published(n+1)`；CAS失败保留已发布snapshot；过期旧snapshot仍需在每次新选择前复核 material eligibility |
| material references | 正在进行的 handshake/session ticket/异步 crypto callback 都能持有引用；停止新引用与旧引用排空分开确认，timeout 不是 private-key可销毁证明 |

`Revision` 由用途限定，如 `GatewayCertRevision` 与 `ApiCertRevision`；不得同 NetworkInstallationEpoch、TLS client trust revision、TLS session state、plugin generation 互换。证书配置可同时服务多个 listener，聚合显示可关联 material ID，但各 listener publish 成功独立报告。

## 8. D：TLS 版本、协商 metadata 与隐藏信息

| 信息/能力 | 可报告条件 | D：缺失与安全语义 |
| --- | --- | --- |
| SNI | 收到并成功解析未被 ECH 隐藏的 server_name | `VisibleSni(name, source=ClientHello)` 是提示，不是认证；没有/畸形/outer name 不能转为 origin identity |
| ALPN | 本 TLS endpoint 实际完成 ALPN 选择 | 报告双方协商所得 protocol ID；不基于未协商候选当实际协议，不等业务账号 |
| ECH | endpoint 明确支持并判定该版本 ECH accepted/rejected | 被动旁路通常不可见 inner hello；outer public_name 不冒充 inner SNI。loimi 支持状态 U |
| 证书链 | endpoint 在本 leg 收到并处理了链 | 普通 TLS1.3 full handshake可能加密 server certificate；PSK resume可不发送证书。不可获得时报告 unavailable，不从缓存/邻接流量臆造本次事实 |
| 源站 identity validation | client endpoint 按已在连接前确定的 logical origin reference identity 验证 leaf | 原始 DNS 名和 resolved IP 各自角色明确；不可因目标地址/证书SAN相等后临时更换预期身份 |
| mTLS | 配置请求且对端实际发送 Certificate，certificate verify / chain validation通过 | 请求、无证书、有效证书、应用 auth 是独立状态。通过 TLS client cert 不是跨业务通用账号 |
| session resumption | 同一 endpoint role/来源上下文允许 PSK、实际握手 accepted | 缓存按 SNI/reference identity、ALPN、server/client role、trust/auth config revision 等分区；不跨 origin/node 或 client/server-leg共享。上下文过期/撤销、依赖已失效时 decline resume，重新完整验证 |
| TLS 1.3 early data | 当前 ticket允许且双方协商，协议 owner选择接收 | F：TLS不提供普遍跨连接防重放保证；D：默认不把0-RTT交给可产生不可逆业务动作的handler。仅应用声明可安全重放并负责去重后显式启用 |
| TLS key material / decryptability | 作为真实TLS endpoint持有并正确使用本次流量密钥 | 被动SNI parser、服务器证书、session ticket本身都不等于握手密钥/traffic secret；E2EE/嵌套加密仍可能令业务正文不可见 |

不声称支持所有 TLS version、ECH、mTLS profile、0-RTT 或恢复。支持清单由真实 provider、产品配置及验证组合得到。强制全流量终结不允许；未选终结走正常 relay。

## 9. D：明确默认与来源默认分开

| 项目 | Landscape 固定源码默认/事实（F） | loimi 候选默认（D；需实现验证，不是用户拍板） |
| --- | --- | --- |
| 使用 CA | 无对应已核查source默认；普通无CA是loimi已确认需求 | 被捕获应用流CA关系Unknown→Relay；显式TLS listener不需要该关系登记。明文高级功能不依赖CA |
| upstream验证 | adapter显式`skip_cert_verify=true`同时关链和名称验证 | 新配置默认链/参考身份验证均开启；导入的显式跳过值保留并显示迁移警告，不默改，也不新增审批角色。node与origin各自配置 |
| ACME challenge | schema默认HTTP:80，但固定签发路径只执行DNS-01 | 新建提案默认DNS-01并要求可用provider；导入HTTP配置不得暗改DNS，保留可解释unsupported。新增HTTP-01须有自己的实现与验收，不能按enum算覆盖 |
| ACME key type | schema默认P256，是否用于finalize未证 | 新建提案P256；必须进入实际key/CSR且读回产物验证；库不能执行则plan明确unsupported，不假报effective type |
| Auto renewal | false；requested lead 30天；每小时扫描 | 默认false，启用后每小时扫描，默认requested lead30天；候选effective lead=min(requested lead,证书寿命/3)，同material最多一个运行操作。此短寿命修正显式显示为迁移差异，不冒充source行为 |
| Generated server证书 / 本地检查leaf | Generated schema365天；该路径不是CA issuer | 自签server兼容默认365天；本地检查leaf另按§6.2默认24h且不超过issuer有效期，绝不自动分发CA |
| ALPN / client auth | gateway提供h2/http1.1且no client auth | HTTP profile提供h2/http1.1；无ALPN时仅在该profile明确允许时按HTTP/1.1。非HTTP profile显式定义ALPN/无ALPN行为；mTLS默认不要求，配置要求时不得把无证书当验证成功 |
| 证书purpose/fallback | API有fallback，gateway无fallback | 仅匹配purpose且eligible材料可用；显式listener无材料则失败。透明检查仅在尚未接手握手且ledger完整时可relay |
| TLS版本 | manifest启用rustls tls12；产品完整协商行为未跑 | 候选启用TLS1.3并允许TLS1.2，禁用更旧版本；密码组按固定adapter的已验证profile登记，不仅凭Rust库名认定可用。导入差异显式报告 |
| 1-RTT恢复 | 本地TLS cache默认/实现未核查 | 候选启用；每purpose最多4096条、最长1h且不越当前资格期限；按方向/身份/ALPN/认证及material revision隔离。重启清空，新material或验证配置发布使旧恢复上下文不再接纳 |
| 0-RTT / ECH | 规范能力不等本地支持 | 下游默认reject early data，上游默认不发送；正常1-RTT仍可继续。ECH终结默认不启用；透明relay保持原始加密通信，不声称可以禁掉端到端0-RTT/ECH |
| 握手预算 | 此预算不是已查source默认 | 每腿默认10s单调deadline、256KiB受管握手缓冲；每purpose最多256个并发握手且受64MiB总预算。超限明确Busy/HandshakeBudgetExceeded，不无限缓存；值为待测起点，不是规范消息上限或native强制sandbox |

候选证书 fallback 的优先级：当前经过验证且 eligible 的配置匹配材料→配置允许的 eligible wildcard→显式受限的 eligible fallback→Relay/NoUsablePlan。没有材料时不能颁发来测“客户端是否信任”；unknown CA 不意味着证书不匹配。如果匹配材料安装后下游握手失败，报告握手错误；该连接已不可无损切回端到端，不能自动重放应用数据。

## 10. D：具体向量（全部待执行）

向量使用真实 TLS Rust endpoint/interface；静态/动态业务 handler、transparent/explicit入口都不能替代 TLS 实验。此为本域编号，映射原 [T/A/M/L IDs](<../../acceptance.md#41-ca-信任逻辑子集与混合设备>)；不是实现或通过报告。

| 向量 | 输入 / 状态 | 预期可观察结果 | 原 ID |
| --- | --- | --- | --- |
| TLS-01 无 CA 普通客户端 | client CA state Unknown，访问 HTTPS，无 termination config | 正常端到端 relay，网络规则照常；无本地证书、无明文 handler event | A-TLS-01/T-01 |
| TLS-02 同网同域名差异信任 | app A 配置接受 CA-C 且终结已开；app B Unknown；共用设备/IP/网关 | A可在握手成功后取得明文；B只 relay。设备/IP不传播 trust state | A-TLS-01/T-01 |
| TLS-03 CA已配置但关闭 | CA-C configured accepted，connection termination disabled | Relay；不因客户端能信任 CA 就自动出证 | A-TLS-01 |
| TLS-04 外部源站证书错误 | origin `api.example`，目标解析 IP 不同，叶证书名字不匹配或链失败 | 上游验证失败，按connector报告；SNI/HTTP Host不能覆盖 `ReferenceIdentity=api.example` | A-TLS-01/T-10 |
| TLS-05 resolved alias | 参考身份为用户请求的 `api.example`，DNS链中出现 `edge.example`，certificate仅有 edge SAN | 除非应用合同独立把 reference identity映射为 edge，否则 mismatch；CNAME不改 expected name | A-TLS-01 |
| TLS-06 mTLS仅上游需要 | 源站发 CertificateRequest；loimi没有授权的 source-client credential | `Incompatible/CertificateRequired` 在发送业务请求前返回；不转用下游 client private key、不把链验证通过当应用授权 | T-08/A-TLS-01 |
| TLS-07 下游client cert缺席 | 终结计划不请求 client cert；对端无 client Certificate | 连接按该 profile可成功，但 `client_certificate_evidence=NotRequested`，业务身份未知 | A-TLS-01 |
| TLS-08 TLS1.3 resumed | 旧PSK被offer；trust revision已变。对照组profile未变且恢复accepted、无新证书 | 变更组在接纳前decline resume，full handshake重新验证或失败；对照组报告resumed及继承证据，不记“本次收到certificate” | A-TLS-01/T-13 |
| TLS-09 0-RTT非幂等请求 | 同一旧ticket early POST/业务写被重复送到两个TLS endpoint，尚未交handler | 默认EarlyDataRejected，两次均不交业务handler；后续1-RTT按正常协议处理，不声称TLS已经消除replay | T-11/T-15 |
| TLS-10 同一leg无ALPN交集 | 本条TLS连接client仅offer h2、server启用ALPN但仅支持http/1.1；另设对照组下游h2/上游h1且HTTP转换受支持 | 前组按ALPN失败合同处理，不伪造协商结果；对照组两腿可分别成功，不要求两个独立TLS连接ALPN相等 | T-08/A-CRYPTO-01 |
| TLS-11 SNI hidden/absent | ECH ClientHello outer public name 与真实内名不同，或无 SNI | 被动 parser标 `unavailable`；不以outer名选内层证书、不试探 CA；可安全 relay或按配置退出 | T-08/T-09/A-CRYPTO-01 |
| TLS-12 wildcard matcher | cert有 `*.example.com`；候选名 `a.example.com`、`example.com`、`a.b.example.com` | 按来源支持的匹配规则仅一层匹配；验证结果以reference ID与leaf SAN合同为准，不把DNS wildcard规则偷换 | A-TLS-01 |
| TLS-13 截断与已完成消息 | 两个HTTP fixture均声明Content-Length:4；甲已收`ABCD`且消息framing完成，乙仅收`ABC`；随后TCP EOF且无peer close_notify | 两者TLS均报truncated；甲保留完整消息证据、业务结果按插件已有证据；乙报body incomplete，不能补成4字节或宣称完成。TLS错误不抹掉既成业务提交 | T-03/T-15 |
| TLS-14 信任方向独立 | loimi下游本地CA client信任已配置，origin trust失败；另一个 node profile成功 | 仅下游方向状态为configured/handshake outcome；origin连接失败；node成功不替代origin | A-TLS-01/M-02 |
| TLS-15 DNS-01签发candidate成功 | ACME account有效；challenge/authorization验证为valid；order pending→ready→processing→valid；链/key/name符合申请 | candidate先验证再写入并发布仅指定 purpose snapshot；operation与material ID/revision独立可查，正常请求命中新材料 | L-CERT-01/M-07 |
| TLS-16 ACME失败保留活动证书 | material A在expiry前且未撤销；renew candidate DNS validation失败 | issuance operation失败可重试；A仍用于允许的握手；不因为刷新阈值把A改成operation state或清空snapshot | L-CERT-01/M-07 |
| TLS-17 publish CAS冲突 | candidate B已验证；发布前 material revision变更或 revoke A与B竞争 | B拒绝 stale publish；重读当前撤销/配置事实后另决；不由旧候选恢复A | M-07/M-12 |
| TLS-18 listener publish局部失败 | cert存储更新成功；API snapshot publish成功、gateway publish失败 | 管理呈现部分应用与两个listener revision；不可宣称全局原子；失败listener按现有有效材料/无材料策略选响应 | M-07 |
| TLS-19 旧材料越过到期 | A expired或revoked，B issuance仍失败 | 新握手不得回退A；relay或显式拒绝；日志记录无可用TLS材料。不能仅因A仍被旧Arc引用继续发证 | L-CERT-01/M-07 |
| TLS-20 HTTP challenge与key_type | requested challenge=HTTP:80、key_type=P256；参考固定实现路径 | 以源码差异为测试事实：loimi指定支持HTTP时才成功，unsupported明确失败；生成key实际类型必须读back验证，不能照schema选项作通过条件 | L-CERT-01 |
| TLS-21 restart后不确定远端状态 | ACME finalize提交后客户端进程中断，未记录远端响应；已有有效A | operation进入 `OutcomeUnknown`，查询同一订单/远端状态；不盲新建同效订单或覆盖A | L-CERT-01/M-07 |
| TLS-22 DTLS/QUIC分支 | DTLS乱序/重复、或QUIC路径地址改变而五元组变化 | DTLS保持record/replay window和datagram语义；QUIC按受保护packet认证与path validation等证据决定迁移，单独CID/tuple不足以合并状态 | T-08/N6 |
| TLS-23 显式listener正常接入 | 管理HTTPS listener持有`gw.example`有效server证书；loimi无该客户端trust-store登记；客户端实际正常信任此证书 | 按listener plan正常握手并交管理HTTP，不经select_interception、不要求安装记录、不转成relay。客户端若拒绝则报该次握手失败 | L-CERT-01/M-02/M-11 |
| TLS-24 关闭方向 | 本地尚有合法响应可发，先收到peer close_notify；随后输出排空并发送本地close_notify | 收到peer通知仅结束本地read，不立即杀本地write；发送自己的通知才结束本地write。协议profile允许的响应可完成，结束方向分别可观察 | T-03/N2 |
| TLS-25 发行者轮换 | 本地检查issuer A换B，只有客户端应用X声明接受B，Y仍仅接受A；旧A仍合法、旧连接存活 | 新检查连接按各自范围/issuer匹配；不把B信任传播到Y，不重新解释旧连接。A撤销后不能继续为Y签新leaf；普通端到端路径仍可用 | A-TLS-01/A-CRYPTO-01/M-07 |

## 11. U：可验证 gate 与剩余未知

1. **Candidate gate**：实现 key material store test adapter；正确/错误配对、 SAN/reference mismatch、chain用途、revocation/expiry、purpose separation、并发 CAS。然后才用真实 provider 接 listener；不得声称签发外部密钥安全仅靠类型。
2. **Handshake gate**：在无 CA、有效受信 CA、未知/错误 CA、错误 origin SAN、显式 node profile、mTLS source、缺 ALPN、close_notify/truncation 条件下两腿分别抓取 endpoint events；核对 TLS wire 与正文无误分发。取消 TLS 不恢复已读/写 handshake prefix。
3. **Resumption/0-RTT gate**：确认库是否暴露 per-connection SNI/ALPN/resume/early-data outcome与ticket cache control；按 trust/material revision轮换 ticket keys；跨不同 origin/node 禁止共享；确认默认拒绝 early data。若 provider不支持需要的隔离，开上游 issue 而非 loimi私有crypto实现。
4. **更新 gate**：RenewalOperation concurrent with active handshakes、expiry/revoke 与 resolver更新；每一步可观察active material ID/operation state/各purpose revision及失败后恢复项。旧证书只在仍有效、未撤销、policy允许时提供新握手；已建立TLS的后续读写按独立abort策略。
5. **完整度 U**：固定研究没有看 ACME dependency 本身、证书数据库序列化秘密保护/静态备份、所有 Landscape management API handler、真实平台根证书来源、Rustls session ticket实施及 DTLS/QUIC provider配置。不要从局部源码声称完整TLS栈、算法支持、保护密钥存储或生命周期安全。
6. **本地 challenge mismatch**：源码 default HTTP80 vs唯一实际 DNS-01 path、`key_type` 是否传入 signing library 未闭合；task-31 管理与诊断 owner 已收到确切源行和默认。loimi 仍须覆盖完整产品证书功能，不把这项上游差异当永久缩减理由。

通用 TLS crypto/provider 缺陷应在所用上游 crate 修复并上游提交；loimi只拥有组合策略、TLS方向的配置和证书操作合同，不复制 TLS library、ACME client 或自成 loader。所有 Rust 自有源码要求继续由 ADR-0002 约束；这里只做设计，无程序实施、编译、测试或参考代码修改。

## 来源索引

本地所有路径锚点对应 §1 固定 HEAD；外部规范/官方文档均为本次实际取得的原文及所读章节。

[LC1]: </home/vcup/projects/landscape/landscape-common/src/cert/order.rs#L8-L171>
[LC2]: </home/vcup/projects/landscape/landscape-core/src/cert/reload.rs#L10-L105>
[LC3]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L709-L982>
[LC4]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L319-L360>
[LC5]: </home/vcup/projects/landscape/landscape-core/src/cert/resolver.rs#L10-L176>
[LC6]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L265-L301>
[LC7]: </home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L566-L585>
[LC8]: </home/vcup/projects/landscape/Cargo.toml#L142-L153>
[LC9]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L1164-L1179>
[LC10]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L1216-L1271>
[LC11]: </home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L53-L54>
[LC12]: </home/vcup/projects/landscape/landscape-gateway/src/lib.rs#L26-L33>
[DP1]: </home/vcup/projects/dae/component/sniffing/tls.go#L15-L43>
[S1]: <https://www.rfc-editor.org/rfc/rfc8446.html>
[S2]: <https://www.rfc-editor.org/rfc/rfc6066.html#section-3>
[S3]: <https://www.rfc-editor.org/rfc/rfc7301.html#section-3>
[S4]: <https://www.rfc-editor.org/rfc/rfc9525.html#section-6>
[S5]: <https://www.rfc-editor.org/rfc/rfc9849.html#section-3>
[S6]: <https://www.rfc-editor.org/rfc/rfc9147.html#section-3>
[S7]: <https://www.rfc-editor.org/rfc/rfc9001.html#section-4>
[S8]: <https://www.rfc-editor.org/rfc/rfc9000.html#section-9>
[S9]: <https://www.rfc-editor.org/rfc/rfc8555.html#section-7.1.6>
