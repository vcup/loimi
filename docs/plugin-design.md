# Loimi 插件接入合同草案

状态：**proposed；本地指定版本源码已审阅，正式实现与集成探针尚未开始**。依据是本地 around `8b6b79b054bb8a09ff97f2296085246be2ff9a27`，证据与实现差异详见 [around 研究](</home/vcup/projects/loimi/docs/research/around.md>)。产品目标见 [requirements](</home/vcup/projects/loimi/docs/requirements.md>)，领域及术语分区见本轮并行修订的 [模型关系图](</home/vcup/projects/loimi/docs/model-map.md>)、[术语地图](</home/vcup/projects/loimi/GLOSSARY-MAP.md>)，签名信任决定见 [ADR 0001](</home/vcup/projects/loimi/docs/adr/0001-trusted-plugin-model.md>)。

本次有意纠正HTTP中心模型：应用处理面向任意可捕获流量，TCP stream、UDP datagram和其他packet各有合同，任意协议可由专门module/插件解释；HTTP SDK只是一个分支，TLS是可选组合。详细承载、协议升级、快照单位与非HTTP验收见 [协议处理合同](</home/vcup/projects/loimi/docs/protocol-processing.md>)。同时纠正旧稿“TLS模式只在连接建立时固定”的绝对限定：合法STARTTLS由协议owner显式交接，不等于配置更新可任意翻转在途模式。

此前的自治原则继续成立：runtime publication与各协议处理计划分别发布；来源关联可选，无全局身份/revision/facts；业务身份、保存与结果归各应用。下文先说明通用扩展合同，再保留HTTP专门SDK、streaming与P1–11；UP1–4和原有签名、ABI、lease、失败要求不因扩展范围而删除。

## 1. 建议结论与约束

按用户最新要求，先更新上游 `around-extensions` 及相关宏 crate：把签名准入、代际所有权与延迟回收作为通用缺陷修复/能力补充回流上游，Loimi 再依赖修复后的 crate。Loimi保留各协议SDK、处理计划调度及用例装配，不复制维护私有loader。**不把当前 `commit_reload` 原样包装后称为安全热替换。** 它会删除旧注册项、执行旧 deinit，再安装新版；当前音频 SDK 的实际前置条件是先 drain/shutdown，不能证明在途 HTTP 安全。证据：[commit 实现](</home/vcup/projects/around/crates/around-extensions/src/lib.rs#L1229>)、[SDK 存活合同](</home/vcup/projects/around/crates/around-audio-sdk/src/codec.rs#L210>)。

本合同遵守以下已确认范围：

- 所有 Loimi 自有程序源码均为 Rust，包含 eBPF、SDK、原生插件和生命周期适配。Rust `extern "C"` 是调用约定，不是引入 C 实现。
- 签名认可与社群源码审计构成插件信任；能力声明用于匹配、调度和诊断，不要求强制 capability sandbox。签名不证明插件无错误，声明也不构成隔离保证。
- 任何协议的提取、标记、路由/出口选择、改写、记账、保存和自动化均可由协议module及应用插件实现；动作受实际可见信息和协议承诺约束，不以HTTP/TLS为门槛。具体凭证、主体映射、业务规则和持久化归各应用插件；核心不替它选择应保存的Cookie、凭证、消息或正文，调试录制独立配置。
- 网关和透明代理全部能力覆盖仍是整体目标，使用这些基础能力无需安装 CA。“信赖网络”只在 TLS 讨论中表示接受指定 CA 的逻辑范围，不是网络设备的全局类型、独立拓扑或安全等级。TLS 信任是客户端应用信任库与 CA 的关系，与插件签名信任无关。
- 应用需要网络设施时经过现有资源、DNS 和出口 interface；各网络 owner 协调同一资源的写入，不共享应用账号模型。受信任原生插件有环境访问能力，这项归属是协作合同，不宣称宿主能强制阻止其绕过。
- 用户接受 GPL/AGPL。around 实际许可文件是 GPLv3，不能沿用旧 constitution 的 MIT 描述；继承源码的归属、修改和分发义务照实登记。见 [许可核查](</home/vcup/projects/loimi/docs/research/around.md#license-and-rust-reuse-inventory>)。

## 2. Module、interface 与 seam

各领域隐藏自己的复杂度，用例装配层连接明确interface，不持有跨网络、加密、协议和业务的统一上下文。下列是语义签名，尚非定版Rust trait或共享库ABI；不会把所有协议消息命名为Exchange。

| Module | Interface | 状态、规则与错误的 owner |
| --- | --- | --- |
| Around 扩展 runtime | `prepare(package) -> PreparedGeneration`；`publish(prepared, expected_runtime_revision) -> PublishedGeneration`；`acquire(entry_id) -> OpaqueLease`；`retire(generation) -> RetirementReport` | artifact、签名准入、ABI、Slot/entry、依赖与库 generation；只报告自身 revision、兼容/加载错误和存活情况，不认识 Exchange、设备、CA 或业务账号 |
| 承载设施 | 分别交付stream/datagram/packet读写、进度、关闭与错误 | stream有序双向、half-close/partial writes/背压；datagram边界/地址/截断/丢失/乱序/有界drop；packet保留捕获层/校验/offload和回程合同，不把三者统一成HTTP body |
| 协议module | 本协议的`open/advance/finish`及处理计划interface | framing、状态/消息/事务身份、认证可见点、commit、重试、升级与快照单位；可静态Rust库或签名动态adapter，不依赖HTTP |
| TLS及其他加密协议 | TLS `accept(io, plan)`或合法升级交接；DTLS/QUIC使用其专门interface | 各自握手、认证、运输/密钥状态；TLS输出明文及协商结果，DTLS/QUIC不强套stream；不定义网络设备类型 |
| HTTP（协议分支） | `serve(io, handler_provider, connector)` | 自有connection、Exchange/Attempt、链快照、连接池、body背压与发送承诺；无网关/Around类型依赖，不是其他协议基类 |
| 应用插件 | 本协议SDK及专用业务合同；可选状态交接 | 自己的身份、会话、提取/标记/改写/自动化、存储与schema；不要求共同Account/Subject/Session |

各协议装配adapter取得精确Around handles后，构造本协议处理计划及lease，再按本协议revision发布；静态adapter直接持有Rust对象。计划可以引用多个库generation，runtime不认识计划的连接/association/事务单位。签名/ABI错误归runtime，协议顺序和兼容错误归该协议owner；不存在跨域原子事务或全局处理链版本。HTTP的专门实现仍用 `replace_chain(candidate, expected_chain_revision)` 发布 `ChainSnapshot`，但UDP/TCP协议无需实现此HTTP interface。

TLS是可选分支，位于应用协议处理之外或在其明确升级点插入。入口直接交付明文stream/datagram/packet给适用module；加密组合由TLS/DTLS/QUIC及相应协议owner协作，HTTP只接收实际受支持的HTTP表示。STARTTLS、HTTP Upgrade等在合法交接点转移通道、预读剩余及状态，详见 [协议组合](</home/vcup/projects/loimi/docs/protocol-processing.md#3-可选加密与合法升级>)。未知协议/加密仅有原始表示或relay能力，不伪造解析/明文。显式入口与透明捕获是实际adapter，前者不必有网关/网络身份；基础网关独立运行，原有管理HTTP、DoH及反向代理功能仍保留。

各协议的connector seam按运输类型接受 `DialIntent(target, transport, selection, constraints, optional_binding)` 或数据报/包发送意图，返回通道、实际发送进度或明确错误。connector adapter将应用选择与适用网络硬约束组合，再交出口形成自己的建连计划；实际目标改写、重试或回退均须重新核验约束，缺少必需约束时拒绝或重新规划，不能默认为无限制。它不读API key或推断账号，也不实现另一套节点选择/NAT；这是interface合同，不宣称native插件受沙箱强制约束。HTTP连接池按实际通道及所需TLS/认证/隔离条件分区，不以业务账号替代运输身份。一条入站HTTP/2连接可承载多个不同出口的Exchange；上游通道仍按所选出口及兼容上下文分别建立或复用。

业务插件需要按账号保持出口时，自行把凭证映射为本应用身份，再给出出口选择或 `BindingRef(namespace, opaque_key)`。命名空间、键的等价关系、有效期、解除与失效后的选择语义由该应用合同定义，出口只维护键对应的通道选择状态。共享账号可以跨多设备/连接，同设备也可以使用多个账号；不得从 IP、设备或 ExchangeId 反推出账号。跨插件若要共享身份，须另有双方明确的业务合同。

删除测试衡量depth：删除某协议module，其framing、承诺点、合法重试和升级复杂度会散回入口；删除runtime，签名/装载/延迟回收会散回动态adapter。静态协议处理不承担动态装载成本，非HTTP模块无需伪造Exchange。验证跨同一interface，可替换时钟、存储、peer和connector；动态存活须真实共享库验证。

候选Stream/Datagram/Packet Slots只是各类运输/协议处理的独立扩展seam，不冻结统一ABI。其输入输出必须保留各自顺序、half-close、报文/包边界、地址、截断和drop信息；由协议SDK再表达typed消息/事务与动作。所有业务功能可沿适用seam实现，而不是只给非HTTP流量提供被动relay。

## 3. 最小 HTTP SDK 与有界结果合同

本节仅定义HTTP协议族：`ExchangePluginV1`不是通用扩展基类，其他协议按各自语义定义SDK，运输/packet插件也不实现HTTP Slot。真实迁移需要时可用可选`StateHandoffV1`承载应用定义的schema，不能据此要求所有协议共享会话模型。Around loader只依赖opaque `RegisterVTable`，协议类型均由adapter解释。[Register interface](</home/vcup/projects/around/crates/around-extensions/src/lib.rs#L320>)。

| Slot | Interface | 必须说明的合同 |
| --- | --- | --- |
| `loimi_http_sdk::ExchangePluginV1` | `describe() -> ProcessingRequirements`；`open(ExchangeStart) -> ExchangeSession` | 描述HTTP适用范围、输入阶段、body模式和可产生的HTTP决策；session经`step(event, input, output_capacity)`推进、`close(outcome)`结束。装配adapter固定handler配置；动态adapter保留对应entry lease，SDK无需runtime类型 |
| `loimi_state_sdk::StateHandoffV1`（可选） | `prepare_handoff(request) -> HandoffReport/opaque snapshot`；`accept_handoff(snapshot, schema) -> Ready/Rejected` | 应用声明schema、兼容性、大小、独占/并发及失败清理；无此Slot时由应用采用持久层兼容或明确drain后重启，不假设自动迁移 |

`ExchangeSession` 是 HTTP 处理实例，不是业务会话或新的全局 Slot。动态 ABI 用不透明实例及版本化调用表；同一实例始终调用原实现，adapter 负责 lease。静态实现没有伪造的库 generation。不向普通调用者公开符号查找、raw metadata pointer 或 Register 锁。

`ProcessingRequirements` 表达HTTP角色profile、适用协议/authority、需要的head/body阶段、body模式、Attempt事件、失败策略和资源预算提示。匹配范围用于HTTP调度，不是权限；HTTP配置可覆盖预算和错误处置。需要完整请求正文才决定出口的处理器必须事先声明，不能发出请求后再要求回看全部正文。

角色profile区分标准forward proxy、具名application gateway和tunnel。标准转发遵守原target与`Expect: 100-continue`的代理规则；需要先收完整body再选上游时，应用gateway须显式终止客户端请求、承担该腿的100/final回复并按已定义映射生成独立上游请求，不能宣传为普通透明转发。准备阶段拒绝未定义角色/映射的组合。各intermediary都遵守适用的`no-transform`，不能仅改名gateway就绕过；真正产生另一资源/新表示须有独立应用操作合同及来源记录。规范依据与具体向量见[HTTP内部设计](./models/http/design.md)。

`ExchangeStart` 只必需本次HTTP事实：ExchangeId、协议、已解析目标/head和输入阶段。它不必含NetworkFlow、设备、CA/client type、网络策略revision或插件generation。入口可以附带 `SourceCorrelation { namespace, opaque_ref, provenance, valid_until }`；缺失是正常情况，过期后不可据它作新决策。它是可选关联证据，不是身份等价、权限或跨域对象所有权；使用其含义必须有专门adapter合同。诊断可关联各域自己的版本，但没有全局revision。

`StepResult` 包含 consumed/produced、推进状态和该阶段允许的HTTP结果。head阶段可选择继续、局部头/目标改写、本地响应、出口意图；body阶段返回有界字节处理与终态。HTTP module校验动作时机及协议约束。旧稿的`facts/actions`只可指这些HTTP类型和插件命名空间内的结果，不能扩展成任意领域事实/命令总线。插件业务结果只交给约定消费者；跨插件交换须声明schema、版本、来源、时效、缺失和冲突规则，核心不导入Account/Subject等统一业务类型。

错误区分不适用、输入不支持、资源不足、取消、业务依赖失败、动作过晚和内部错误；不能折叠为空动作。HTTP链配置固定顺序和冲突规则，后续处理器只见已确认的HTTP变更及合同允许的结果。未取得的输入保持unavailable，不能变成空凭证、字段不存在或否定匹配；端到端TLS relay不会伪造HTTP Exchange。

有界typed合同增加少量显式adapter，却能把顺序、错误和承诺点留在owner。全局事实总线表面便于加字段，实际会隐藏消费者依赖并让版本、缺失语义跨域传播，因此不采用。

### 3.1 CA 信任子集与流量处理资格

本节仅说明对既有端到端HTTP/HTTPS流量作可选检查时的CA条件；显式管理HTTPS、反向代理或其他配置TLS服务端按自己的listener/证书计划accept，无需事先获知每个客户端的信任库。表中TLS relay与终结指被检查流量的该HTTP用例，不限制其他协议的明文/加密组合；不是loader或HTTP的输入类型。TLS信任关系、终结配置、应用/协议兼容性分别由TLS领域表达；入口adapter据此在接手握手前选择relay或调用TLS `accept`，成功后再交付HTTP。网络inventory不拥有“普通/信任客户端”二元类型，HTTP也不检查CA。

同一设备的浏览器信任库可能接受Loimi CA，另一个应用的独立信任库可能拒绝；不能由设备或IP推出两者相同。“信赖网络”保留为TLS用例中接受指定CA的逻辑投影，不分VLAN、不强制agent，也不承诺自动侦测信任库。来源关联不足时保持未知，采用普通relay路径。

| 流量条件 | 请求处理与插件可用输入 |
| --- | --- |
| 普通设备、CA 状态未知或不在 CA 信任范围内 | 按现有网络策略直接转发或透明代理 relay，TLS 保持端到端；已有地址、端口及实际可取得的域名等网络事实仍可用于基础规则，不调用依赖 HTTPS 明文的 `ExchangePluginV1` |
| 在 CA 信任范围内，但未对该流量启用 TLS 终结 | 同样保留端到端 TLS；安装 CA 不会使全部流量自动或强制解密 |
| CA关系适用、终结已启用、TLS成功且明文协议受HTTP支持 | 入口交付HTTP通道，HTTP按阶段把实际head/body交给`ExchangePluginV1`；只在此时才有相应提取/改写/请求级出口输入。TLS成功但不是HTTP时不创建Exchange；内部E2EE内容也不会自动可读 |
| 已知证书固定、未支持的 mTLS/QUIC 等终结不兼容情况 | 在接手 TLS 握手前选择端到端 relay；普通网络规则仍可独立拒绝。若已接手握手后才发现失败，应报告该次终结失败，不能把同一连接原地改成无损 relay |
| 普通明文 HTTP，或只需要已有网络事实的处理 | 不需要 CA；明文 HTTP 按解析能力和处理范围进入 Exchange seam，网络事实按已有网络/策略 seam 交付，不为它们增加解密前提 |

缺少解密能力属于正常能力差异，不是插件故障或网络拒绝理由。依赖明文的规则在该路径上记录为“输入不可用/未执行”，不得按空凭证或否定匹配触发动作；基础路由、出口和安全规则继续按各自已有事实执行，包括它们独立作出的拒绝。规则不能为寻找不存在的解密事实无限等待或缓存加密正文。

对已进入TLS的HTTPS连接，CA范围/终结配置热更新不任意翻转在途模式，默认影响新连接；旧连接保持既定处理或按明确策略结束，不把端到端加密中途接管，也不把已终结TLS原地还原。此规则不禁止其他协议在合法STARTTLS点升级：协议owner确认协商并显式交接通道、预读剩余和状态，再由TLS接手；不是配置更新或runtime发布直接换parser。升级失败不隐式明文降级或重放。HTTP新Exchange选择ChainSnapshot与这些协议转换分别由自己的owner控制。

## 4. ABI 与 Rust 所有权

Around 当前 `ExtensionMeta` 是 raw C-string pointers；生成 Register 用裸指针和手工 vtable 偏移，删除时立即析构。因此“使用 stabby”不足以证明整个 export surface 的 ABI 和存活安全。[实际 metadata](</home/vcup/projects/around/crates/around-extensions/src/lib.rs#L63>)、[Register 生成器](</home/vcup/projects/around/crates/around-extensions-macros/src/lib.rs#L161>)。

各协议SDK候选原生ABI遵守以下可验收约束；head/body/Exchange用语在本节仅指HTTP例子，stream/datagram/packet和协议消息须保留自身运输语义。最终布局分别由探针确认，不冻结万能ABI：

1. 在`AROUND_META`约定之外，版本化descriptor明确SDK major/minor、layout/feature identity、target/字宽、插件身份/构建标识及Slot版本。实际镜像摘要由宿主计算并与外置签名manifest核对，不要求二进制嵌入自身完整摘要而形成自引用。包签名/目标/依赖声明在native open前检查，导出descriptor在open后、调用其init/factory/Slot前核对；装载器初始化可能已随open执行，不能称为“ABI错误必然零插件执行”。只靠`api_version == 1`或包semver不足以校验具体协议interface。
2. Rust 的 `String`、`Vec`、trait object、`Future`、`Waker`、`Arc` 和 Tokio 对象不直接跨未定义 ABI。传输用受检查的 ABI-safe 类型或 `repr(C)` 的长度/指针视图、整数 handle 和稳定函数表。内部可使用 Rust async，但必须有明确适配。
3. 借用的head/body视图只在当前调用有效，不可留到下一次`step`。异步保留需HTTP拥有的ref-counted buffer handle或显式复制；动态adapter把插件保留的context、完成回调和release函数计入opaque lease，runtime不解释HTTP buffer。
4. 每个成功factory/open对应一次析构；谁分配由谁的release函数释放。候选准备失败、取消、部分注册失败和正常终止都覆盖相同规则。不得通过猜测stabby内部偏移重建另一个拥有者。
5. runtime generation拥有library、metadata、Slot entries、依赖及opaque存活记录；协议状态归module/adapter，业务资源归插件。停止consumer接纳和后台生产者、请求合作退出之后，才等待实例/回调/任务/缓冲排空，再析构entries、deinit、unmap。停止钩子与最终deinit分开，不能要求任务先退出却只在deinit通知它退出。consumer和异步资源持lease；runtime自身登记引用不误算为永远无法清零的外部工作，避免强引用环。清理不合作则保留其可访问状态与全部依赖代码。
6. 每个协议状态实例按其合同推进，默认串行；协议明确独立的单位才并发。HTTP可并发不同Exchange，不意味着TCP有状态parser或UDP association可以每chunk/报文并发换代。共享实例声明线程安全；runtime注册锁、协议计划发布锁内不执行插件代码，回调重入不得直接执行装卸事务。
7. 插件导出函数不得跨非 unwind ABI 传播 panic。若使用 unwind profile，应在导出函数内部转成错误；abort、越界/UB、原生崩溃和永久阻塞不能依靠 `catch_unwind` 恢复。当前 Around release 配置为 abort，不能继承“核心永不被插件拖垮”的宣传。[profile](</home/vcup/projects/around/Cargo.toml#L59>)、[guard](</home/vcup/projects/around/crates/around-extensions/src/crash_guard.rs#L37>)。

不要求每个 body chunk 都复制一个 library Arc；可在 session 创建时持有 generation lease，内部借用由该 owner 保证。正确性不以“每次调用绝对零开销”为前提，性能需实际测量。

## 5. 签名准入与 package identity

签名信任保留为强要求。Around 本地 `scan`、`fresh_scan`、path/bytes load、dependency load 和 prepare 都没有签名门槛；其 `TrustCounter` 是成功调用计数。[研究证据](</home/vcup/projects/loimi/docs/research/around.md#trust-design-intent-versus-executable-admission>)。

建议在上游 Around 引入 Rust `VerifiedArtifact` 内部类型作为所有 native open 的输入，接受宿主注入的 signer/trust policy，其构造过程包含：读取包与外置签名材料、校验摘要/签名、将signer映射到已认可发布者、核对可预检的包/目标/SDK声明和依赖闭包，再保存到按摘要区分的不可变内容路径；实际导出ABI须open后另行核验。包身份至少包含 plugin id、版本、artifact digest、签名 key id、目标、SDK identity、依赖 artifact digests；业务能力声明一起签入包元数据，但不变成权限清单。

必须在第一次`dlopen`前验证，**包括discovery**。用纯数据索引展示候选，不能先开库读`AROUND_META`再询问信任。校验绑定实际映射的稳定artifact，不是可被随后覆写的路径；载入后再比对导出声明。所有插件依赖同样准入，且须约束OS装载器实际解析的DT_NEEDED/SONAME及搜索路径：插件依赖使用已认可的确切artifact，平台动态库另有显式provenance/兼容基线，不能只验证manifest而默认间接载入任意代码。`VerifiedArtifact`记录校验依据，native open、runtime publish及新consumer获取须按当前签名政策复核；撤销不能撤回已经执行的初始化。

unsigned、错误签名、未认可 key、已撤销 key 均不能进入正式动态加载路径；源码审查结果与 key 信任记录是不同信息，显示出来但不虚构自动审核。开发调试可用静态内置测试 adapter，任何未来 unsigned 开发模式都需独立显式设计，不能默认为“签名可选”。算法与 key-store 实现尚未定型；Around 没有可直接提取的 verifier，不在本轮伪造已选依赖。

签名撤销时，runtime拒绝相关artifact的新发布/新根handle，并按确切依赖关系报告受影响的consumer；已有consumer不因根handle禁用而自动停止派生新业务。每个根handle关联不透明consumer登记，所有派生计划继承其归属；登记须保留至相关handles退出，runtime不解释它代表HTTP还是其他协议。

各consumer用自己的admission/计划发布同步点应用撤销：使含该generation或被撤销依赖的候选计划失效，禁止再次发布/选用，并确认停止接纳新工作。候选若在撤销前开始准备、确认后才尝试发布，也必须失败；只在prepare时查签名不够。已在确认前接纳的工作按明确策略排空或合作取消，报告其范围。只有runtime拒绝新获取且所有受影响consumer确认后，才报告“停止新业务完成”；协调中/未确认必须可见，不宣称跨域瞬时撤销。lease只保证存活，不是继续接新工作的授权；已发送内容和业务写入不可撤销，卡住时quarantined或受控重启。

## 6. 独立发布与生命周期

### 6.1 Around：prepare、publish、retire

```mermaid
stateDiagram-v2
    [*] --> Candidate
    Candidate --> Prepared: 签名 / ABI / 依赖 / 初始化通过
    Candidate --> Rejected: 校验失败且清理完成
    Candidate --> Quarantined: 初始化或失败清理无法安全结束
    Prepared --> Published: RuntimeRevision 与当前准入校验 / 注册发布
    Prepared --> Disposed: 取消或过期且清理完成
    Prepared --> Quarantined: 停止或清理无法安全结束
    Published --> Draining: 退役 / 停止新根 handle 获取
    Draining --> Retired: 全部 lease 释放 / deinit 完成
    Draining --> Quarantined: 未退出调用或后台工作
    Quarantined --> Retired: 后续确认安全退出
```

`prepare`建立私有候选，不修改live Register；init成功后构造entries。候选初始化须处于standby：可分配/校验可撤销资源，但不接生产流量、启动定时业务副作用、抢占旧代独占资源或执行不可逆schema迁移。激活业务工作由相应consumer在计划就绪后负责，不让runtime publish暗中开始业务。库自身的装载期初始化也须遵守standby；若ABI拒绝后无法确认其副作用/后台执行已安全退出，只能保留映射并报告quarantined，不能盲目dlclose。此约束是受信任插件合作合同，loader不能自动撤回任意外部写入。

准备过程记录每一步已取得资源及依赖。init部分失败、factory失败、取消均请求停止候选工作，按明确的初始化阶段清理；未成功初始化不能盲调只适用于完整实例的deinit。共享依赖只释放本候选持有的引用，不卸载别的consumer正在用的版本；清理卡住报告quarantined，不报告disposed。当前Around先factory后init的prepare需修正。[现状](</home/vcup/projects/around/crates/around-extensions/src/lib.rs#L1148>)。

`publish`以`RuntimeRevision`做CAS，只发布已就绪entries供获取；不构造HTTP链、不通知每个Exchange换代。过期返回runtime-stale，需重新核对该域前置条件。调用者按精确entry/artifact身份获取拥有型handle，不在使用中按插件名追踪“最新版本”。

`retire`移除可发现性、停止新根handle获取；**已有计划仍可能通过有效handle派生工作**，因此runtime退役不是停止新业务的证明。常规更新先由各计划owner替换/停止旧计划的admission，再确认相应consumer已停新工作；提前请求runtime退役也只能报告此协调仍未完成。计划撤下后，在途工作及其必要子操作继续持lease直到终态。缓存旧快照不能绕过admission继续接新单位。

共享generation的退役由其管理owner汇总consumer请求：一个HTTP链退出不能替另一个协议停用共享版本。已登记但仍服务的consumer和残留后台任务分别报告；不能靠无限派生新工作把“draining”伪装成已静默。runtime只记录opaque归属/存活，具体工作范围由consumer解释。

依赖按精确generation固定，并在消费者的析构/deinit完成前保留；按反向依赖顺序退场，拒绝未定义生命周期的循环依赖。候选清理只减自己的引用，不级联卸载共享提供者。后台生产者先获stop通知；consumer、任务和回调确认退出后才最终deinit/unmap，超时保留整段可达状态。DT_NEEDED/SONAME、同路径重开及跨cdylib singleton解析仍需真实并存探针。

### 6.2 各协议计划的发布和固定单位

动态adapter取得runtime精确handles，构造协议计划，再用该协议自己的revision发布；runtime成功而非破坏性计划准备/发布失败时，旧计划可继续运行；独占handoff或不可逆迁移后的失败保持暂停并按§8恢复，不能保证旧状态可用。已发布runtime条目单独报告/清理，不伪装全局回滚。一计划可引用多库，一库也可服务多个协议。原始stream及有连接状态的协议默认按连接固定parser/handlers/leases；有状态UDP按协议association固定；无状态完整消息/packet仅在协议证明独立时按消息/包选计划。禁止仅因read chunk或UDP报文边界重新选有状态parser；独立消息恰好占一个报文时，仍须先证明没有跨报文状态。

UDP owner定义idle、结束、迟到包和存在期：五元组复用不复活旧state，NAT迁移需协议验证的关联；无法区分时明确歧义策略，不从地址推导同一会话。内核NAT寿命与协议association寿命各自管理。长期工作持旧lease直到结束或合法state handoff；handoff须到协议静默点，转移未消费/待写、重组、计时器及回调状态并校验schema，不能仅换vtable。详见 [快照与长寿命状态](</home/vcup/projects/loimi/docs/protocol-processing.md#5-处理快照与长寿命状态>)。

### 6.3 HTTP专门分支：构造并发布 ChainSnapshot

HTTP链的装配adapter拥有独立`ChainRevision`。完整更新过程：

1. 按目标artifact准备并发布所需runtime版本，取得精确handles；静态handler跳过此步骤。
2. 在发布锁外解析HTTP SDK、构造standby handlers及配置，校验顺序/兼容、预算和当前准入依据。状态准备只能是保留旧实现可用的非破坏操作；独占/不可逆迁移另走§8的暂停流程。候选`ChainSnapshot`持handlers和动态leases，可涉及多库generation。
3. `replace_chain(candidate, expected_chain_revision)`在HTTP admission同步点复核候选未失效及revision，再一次交换完整链；锁内不调用插件。非破坏准备的CAS失败保留旧链，按候选清理合同stop/drain后释放handles；runtime可能已发布，不能伪装回滚。共享新版本仅释放本consumer引用，其管理owner另决定是否退役，不能影响其他consumer。
4. Exchange在其admission线性化点固定快照，包含已排队但已接纳的单位；仅解析/预读但尚未接纳的内容不算旧Exchange。新接纳者取得新链，旧Exchange及必要Attempt保留旧链至终态。旧链停止接新单位后可请求对应runtime owner退役；其他consumer、回调、任务和buffer未退出前不能回收。

这是两个各有线性化点的操作，不是跨runtime、HTTP、TLS、网络或业务存储的原子事务。runtime发布本身不改变HTTP admission；HTTP链也可仅因顺序/配置变化而更新，不加载新库。旧链含有的handle仍有完整存活保证。

每个Exchange及其全部Attempt、body、trailers、取消与终态处理固定同一链快照；链内不同handler不必共享库generation。同一入站HTTP/2连接的新stream可取得新链，连接级parser/压缩状态不因此换代。SSE持续持有原链。WebSocket Upgrade/CONNECT成功后由HTTP owner在合法点把通道、剩余字节和相关leases显式交给新协议/隧道owner，后续使用它的寿命单位，不能继续伪装HTTP body或按chunk换parser；不支持的升级明确透传或拒绝。

不在在途Exchange内自动迁移处理实例：缓冲、压缩、解析偏移、响应承诺和外部副作用不能靠换vtable转移。可选handoff只在应用定义的quiescent point、无运行callback和未释放buffer引用时进行，并由新旧实现确认schema；不是安全退场的必要前提。

### 6.4 失败与退场合同

下表保留HTTP分支的具体错误；其他协议由对应计划owner报告构造/发布错误和在途单位，runtime接口及不得提前释放的约束完全相同，不要求它们提供Exchange。

| 失败阶段 | owner与结果 |
| --- | --- |
| 签名、ABI、依赖、init或factory失败 | 候选不发布，旧runtime条目/HTTP链不变；候选可能尚有装载期副作用/部分资源，按初始化阶段stop/cleanup。清理完才报告rejected/disposed，否则quarantined |
| RuntimeRevision过期 | runtime不发布，返回该域stale；不消费HTTP revision |
| 非破坏链构造/状态准备或ChainRevision失败 | 旧链仍可用；adapter停止并清理候选。已发布runtime状态单独报告，不能假装全部未发生 |
| 独占handoff、不可逆迁移或其后发布失败 | 保持该应用暂停；仅在业务合同证明旧状态仍有效/可恢复时恢复旧链，否则执行应用恢复/补偿，不静默恢复不兼容旧代码 |
| 新链业务调用失败 | HTTP按当前阶段的失败合同处理；可停止选用新链，或重新验证后发布仍合法的旧handlers/旧包。不得回滚已发送请求、存储副作用或在途Exchange |
| 退场超时 | runtime报告残留opaque lease/任务；HTTP adapter另列对应Exchange/buffer。请求合作取消，禁止提前drop entry/library |
| callback永久阻塞、后台线程不退出 | 保留可被访问的代码和状态，停止新增工作并报告需要受控重启；不能安全杀任意native线程 |

runtime与HTTP各自的deadline用于检测和停止新增工作，不提供抢占。工作线程中的同步FFI也不能被`timeout`安全中断。若未来需要硬性故障隔离，可在同一领域interface研究独立Rust worker adapter；本轮未选该runtime，也不以capability sandbox为前提。

## 7. HTTP streaming 合同

本节只处理入口交付的HTTP明文通道，不消费CA或网络身份。透明HTTPS终结用例由外部装配层满足§3.1条件；明文listener或其他已完成TLS的入口无需让HTTP重复校验客户端信任库。`Pass`仅表示不将可见HTTP body交给处理器，不是加密TLS relay；relay不创建HTTP Exchange。

事件按协议状态推进，可包括 RequestHead、RequestBody、RequestTrailers、AttemptStarted/Finished、ResponseHead、ResponseBody、ResponseTrailers、Cancelled 和 ExchangeFinished。head 不把 HTTP/2 pseudo headers 当成可任意重复的普通字段；动作必须经请求处理 module 验证。body chunk 是字节片段，不保证 JSON token、UTF-8 字符或 SSE event 完整。

| 模式 | 调度与成本 | 失败行为 |
| --- | --- | --- |
| `Pass` | 不将 body 交给插件；正常转发 | 仍遵循既有网络/HTTP 错误处理 |
| `ObserveIncremental` | 有界 chunk，明确观测哪一层表示（解码前/后）；若异步落后，只能背压、按显式 best-effort 策略丢观测或失败 | 严格记账/提取不能静默丢 chunk；丢失必须带诊断 |
| `TransformIncremental` | 返回 consumed/produced；HTTP执行器在output credit不足时停止送input；允许保留有界内部解析状态 | 超预算或错误按承诺点结束，不把已改写前半段与未改写后半段静默拼接 |
| `BufferComplete` | 选中方向在预算内缓冲/临时落盘，到HTTP framing定义的message end及trailers后再决策；不是等TCP EOF。HEAD/无body、Content-Length、chunked及HTTP/2 END_STREAM分别处理 | 截断/超限是typed error；声明降级也只能在尚未破坏语义、保留必要原始数据且承诺点允许时执行，不无限缓存或静默放行 |

HTTP执行器对单Exchange、连接和实例总量分别限制chunk/队列、pending、并发、内存/临时磁盘及处理时间；只限制单流不能约束大量并发。HTTP/2 DATA窗口不覆盖所有head/控制帧，header大小/流数量/解压扩张也须有限额，控制与取消须能继续推进。credit不足传播至读写调度，不无界预读。runtime另限制候选数、并存代和加载资源；预算不混成全局业务模型，也不是阻止native自行分配的沙箱。

`Pending(operation_id)`通过有界、版本化completion queue恢复同一session；等待期间不保留借用slice，动态adapter为operation保留lease。取消先关闭该实例的新step/pending入口，再请求取消并收集完成确认；超时只表示仍在退出，不能立即close/drop。晚到/重复通知只能释放对应资源，不能再次执行业务动作或访问已释放实例；所有在途回调退出后才运行一次终结/析构。通知不得从未知线程直接重入状态机。同步FFI卡住不能被预算抢占，此异步ABI仍须真实动态探针，不能跨未定义ABI传Rust Waker。

协议承诺点必须出现在 interface 中：

1. 按凭证选出口须在本次上游通道选择/建立及发head前取得所需输入。完整请求body路由预先声明`BufferComplete`及具名application-gateway映射；遇`Expect: 100-continue`，该profile在客户端腿按origin规则及时回复本地临时许可或最终拒绝，不能互等body/尚不存在的源站回复。标准forward按proxy规则处理，不由此取得任意缓冲后选路的许可。1xx不是源站业务成功；本地许可后若最终失败仍须明确响应/终止。
2. 出口意图在通道选择后即不能作为同一通道的原地修改；如需重选，先按HTTP重试合同关闭/释放未使用通道并重核约束。上游已发送字节不可撤销，保留Attempt发送进度。重试须有可用body重放来源、重试预算和幂等/业务授权依据；仅方法名或插件更新不构成允许重放。已流走且未保存的body不能凭空重放。
3. 最终响应head发出后，status和已发head不可更改；1xx与最终head分别记录，101/CONNECT成功的协议交接另按对应合同。后续错误只能用协议允许的trailers/reset/关闭，不伪造另一个完整响应。
4. 改写body须符合角色及适用的`no-transform`等转换约束；HTTP module负责content-length、transfer framing、content-encoding、校验相关字段和协议约束。处理器声明表示层，HTTP不把压缩字节误当明文；移除/重算哪些字段由HTTP规则确定。
5. HTTP只按重试策略与请求可重放条件发起新Attempt。ExchangeId固定，AttemptId每次不同；插件可观察尝试、已发送进度和响应不确定性，但这些HTTP身份不是业务账号/账目id，代理观察也不等于源站最终账单。

## 8. 状态、关联与业务保存

| 状态 | Owner | 生命周期与跨域关联 |
| --- | --- | --- |
| 设备、网络flow、DNS缓存/TTL、网络策略epoch | 各网络module | 不作为HTTP输入的必需对象；来源证据失效不销毁已建立HTTP Exchange，新的网络决策仍检查自己的有效条件 |
| CA关系、终结配置、TLS连接/密钥 | TLS module | 在TLS用例内使用；不写入network inventory或runtime签名信任类型；连接结束才释放其运输状态 |
| HTTP解析、已发送进度、连接池、Exchange/Attempt | HTTP module | 保持协议有效，不作为插件迁移包；一个connection可承载多个Exchange，一个Exchange可有多个Attempt |
| 各协议处理计划、parser/handler配置与诊断关联 | 各协议计划owner | 各自revision和固定单位；HTTP专用ChainSnapshot按Exchange保持，stream/UDP按协议连接或association保持；动态adapter持有leases，配置更新不要求库换代 |
| artifact、entry、库generation与opaque工作lease | Around runtime | RuntimeRevision独立；最后consumer释放后才deinit/unmap；不解释HTTP或业务对象 |
| 应用身份、业务会话、提取/记账状态、数据库与保存策略 | 各应用插件 | 身份和关联基数由本应用定义；新旧实例并发写入、去重、schema及retention由插件负责，不提供全局Account/Subject模型 |
| 业务绑定含义 / opaque键到出口选择的映射 | 应用插件 / 出口module | 应用定义namespace、opaque_key及使用合同；出口保存自己的选择状态，不把键解释成账号或设备；解除/失效行为必须明确 |

诊断关联runtime generation、协议计划revision及工作ID，不把它们合成统一身份。录制须标明观察点/表示层、方向、顺序、截断/drop及版本，避免把改写后内容当原输入。离线回放默认组合fixture connector/clock/store；这是合作合同，受信任native仍能自行访问网络/存储，不构成沙箱保证。缺协议前态、依赖替身或完整输入时只声明可复现子集，不能宣称完整复现；录制开关不替应用决定业务保存。

应用并发版本使用兼容schema或独立versioned store，并定义读写、去重/合并。非破坏准备失败才可保证旧链继续；若迁移独占，应用迁移owner先取得其所有写入者的静默确认（含后台任务、其他consumer和外部写入者），停止新工作、排空后再迁移。只drain一个HTTP链不证明数据库独占。

不可逆步骤前，协议计划owner保留该应用的单写入更新权并校验候选；期间保持admission暂停，普通并发更新返回busy/stale，签名撤销仍能使候选失效。迁移/最终发布失败后保持暂停，按应用恢复/补偿合同处理；仅证明旧schema和状态可用时才恢复旧实现。不存在涵盖存储与计划的总事务，不称为无损并存，不能只换旧库回退。

`StateHandoff`带应用schema、源目标实现版本、长度/摘要及不透明内容。应用明确是复制还是独占转移，并区分prepare/accept-ready与所有权commit：新实现准备成功不授权双写，提交前旧owner是否可恢复须有合同。取消发生在所有权提交前后有不同恢复路径；每份状态及待完成业务只能有明确owner。装配adapter保持实例/leases，runtime不解释schema；静态handler也可交接。不得序列化Rust地址/锁/连接，未完成回调不能靠复制快照转移。

业务保存失败由插件返回明确结果，按其合同选择fail closed、显式degraded或补偿队列；所属协议module只把声明后果映射为尚可执行的typed动作。durable observation由插件在自己的业务承诺点取得写入确认；协议module保证自身实例终结合同，不承诺跨崩溃exactly-once。业务幂等键由插件定义，不默认以HTTP AttemptId、stream read次数或UDP报文序号代替业务事件。

## 9. typed management IPC

Around 的 typed IPC 是播放控制，不是插件运行时 RPC；源码只提供播放类命令和engine-coupled response。[类型](</home/vcup/projects/around/crates/around-engine/src/ipc/types.rs#L42>)、[处理器](</home/vcup/projects/around/crates/around-engine/src/ipc/handlers.rs#L290>)。

Loimi管理IPC分别报告runtime发布和每个协议计划更新：runtime操作携带`runtime_operation_id`、package digest和`expected_runtime_revision`；协议操作携带其namespace内operation id、候选描述和expected revision，不创造全局计划revision。HTTP专门命令仍用`chain_operation_id`/`expected_chain_revision`。组装操作可引用两者，但返回runtime prepared/published与chain prepared/active/draining的独立结果；不宣称跨系统事务。长操作进度可查询，取消runtime操作不等于HTTP回调已停止，取消链操作也不等于动态库已卸载。错误指出发生域：signature-rejected、runtime-incompatible、chain-incompatible、stale-runtime、stale-chain、prepare-failed、drain-timeout、quarantined。

控制协议可借鉴Rust enum + serde/protobuf组织，数据处理仍通过对应协议SDK，不把任意数据正文塞入管理IPC。管理入口有自己的访问认证，与插件签名、TLS客户端信任和业务身份不是同一信任域。实施时要解决有界framing、并发客户端和request correlation，不能复制Around common accept helper的串行长连接行为当作已完成管理实现。[现有连接循环](</home/vcup/projects/around/crates/around-engine/src/ipc/connection.rs#L13>)。

## 10. Around 上游修复与 Loimi 适配范围

修复通用缺陷的目标仓库是 Around，不是 Loimi 私有 fork。上游继续只处理 artifact、Slot、entry、generation 和 lease；HTTP、音频、账号和记账不进入 generic framework。runtime manifest 无音频依赖是应当保留的性质；宏生成的 header/filename `probe` 假设也应在上游消除，具体 probe 留给音频 SDK。[framework manifest](</home/vcup/projects/around/crates/around-extensions/Cargo.toml#L13>)、[宏中的 probe](</home/vcup/projects/around/crates/around-extensions-macros/src/lib.rs#L212>)。

| 上游项 | 最小 change contract | 通用回归测试（待执行） |
| --- | --- | --- |
| UP1 签名与所有入口一致准入 | scan/fresh-scan/path/bytes/dependency/reload统一VerifiedArtifact；签名/包约束拒绝在native open前，绑定实际bytes/metadata/target及插件依赖解析，平台库另有基线 | unsigned/坏签名/未知或已撤销key、校验后换包/改依赖搜索路径的open前拒绝项初始化计数为零；prepare后撤销阻止后续发布/新获取，不抹去此前初始化。导出ABI在open后另验 |
| UP2 owning Register 与 generation | framework + macros 提供持有 entry/metadata/library/dependencies 的拥有型 lease；detach-from-discovery 不析构仍借用的 entry；typed release/allocator 明确；移除手工猜测 layout 和音频专用 probe | 同一无业务测试 Slot 的两个真实动态版本；持有旧对象跨 replacement 后继续调用/析构；验证析构与 deinit 顺序、释放次数、依赖存活、不同 target/profile 的 ABI 拒绝 |
| UP3 prepare/publish/retire | standby候选、init-before-factory、分阶段cleanup；runtime独立CAS，consumer登记/admission确认与pre-deinit stop；依赖保活至消费者清理完成 | 非HTTP fixtures覆盖部分init/factory失败/取消、重复完成、并发publish/stale/name/API/依赖冲突；共享依赖不误卸载、候选不产生生产副作用、任务能在deinit前退出、retire后存量consumer仍可见，无提前deinit |
| UP4 可用生命周期与兼容迁移 | 报告新获取/consumer admission/任务退出/回收各阶段，回调不在注册锁内；旧reload/unload要求quiescent或busy，音频消费者改用lease，更新ABI/package版本 | 撤销与延迟候选发布竞态、consumer未确认、重入/超时均可见；旧interface安全拒绝或drain。保留scan/load等有效行为，修订“有活引用仍立即deinit”的不安全测试期望；音频功能回归 |

UP1/UP2 是阻断式前置项；UP3/UP4 完成后才验收 Loimi 无损在途替换。测试应越过真实公开 interface，使用独立构建的 native fixtures；仅计数 `push_raw/remove_by_meta` 不足以证明 typed allocation 安全。上游不能用裸 `Arc<Library>` 替代 generation 的完整资源所有权，也不能把 release abort 构建宣传为可捕获任意插件崩溃。

Loimi专属范围是各协议SDK与解释module、静态/动态adapter、按协议单位固定的处理计划、typed connector翻译、可选加密/升级用例装配和各域管理命令；HTTP SDK/ChainSnapshot是其中专门分支。StateHandoff的schema与状态含义仍归应用，runtime只保有opaque存活关系。签名认可政策由宿主注入，CA关系由TLS解释；不把两者放进统一trust模型。播放IPC/音频trait不复制到Loimi；跨进程adapter与远程registry不在本次最小修复范围内。

原库持续只读。本轮不复制、不编译、不执行插件。正式实现经阶段授权后，在 `.scratch/extra-src/around/` 建立独立可写上游副本，固定起始 SHA、许可/provenance 与差异补丁，完成上游 generic regression 和音频消费者回归后回流 Around。Loimi 以审查过的 patched upstream commit 为依赖，待包含修复的版本发布再升级到 release；scratch 是贡献工作区，不是长期产品依赖或私有 loader 分叉。若上游尚未合并，也保留同一上游补丁序列与暂时 commit pin，不把通用缺陷修复迁回 Loimi 核心。

## 11. 集成探针与验收表（全部待执行）

本表保留通用runtime与HTTP P1–11，非HTTP承载/协议另按 [N1–N10](</home/vcup/projects/loimi/docs/protocol-processing.md#6-非http验收n系列全部待执行>) 验收，包括stream/datagram/packet、协议身份与动作、STARTTLS、DTLS/QUIC和UDP存在期。HTTP探针不能代替任意协议处理完成；新协议也不能删掉HTTP原有合同。

先通过签名与生命周期 gate，再承诺生产 SDK 稳定。测试和生产越过同一 host/interface，动态场景必须是真实 Rust `cdylib`；本轮只有研究，没有通过以下任何一项的声明。

| Gate | 场景 | 通过条件与证据 |
| --- | --- | --- |
| P1 准入 | 有效签名、改包、unknown/revoked key、无签名；scan/path/bytes/依赖/reload 各入口 | 拒绝发生在原生初始化前；记录 artifact digest、key 与拒绝原因；替换路径内容不能绕过已验证 artifact identity |
| P2 ABI 与所有权 | SDK/target/name/dependency不兼容，分别记录装载期初始化与显式init/factory计数；静态/动态adapter及重复创建/销毁 | 包约束open前、导出ABI open后且显式init/factory/发布前拒绝；不声称ABI错误无装载期执行。session/buffer/meta/entry分配/析构匹配，跨allocator及仍活回调经真实库验证 |
| P3 两域发布与部分失败 | 部分init/factory失败、prepared放弃、双域CAS/stale、共享依赖、runtime成功后链失败；撤销与延迟候选竞争 | 非破坏失败保留旧链；候选standby不启动生产副作用，cleanup不卸共享提供者；分别报告双域状态。consumer确认撤销后旧候选不得再发布/接纳，无半链、早deinit或伪装原子性 |
| P4 真正并存 | 独立v1/v2路径与符号/SONAME，SSE/大响应，HTTP/2继续开stream；同链多个库generation，仅改链配置不换库 | 旧Exchange固定旧ChainSnapshot，新Exchange仅在链发布后选新版；runtime发布不自动换HTTP链；字节/head/trailers正确，最后consumer lease释放后才deinit/unmap |
| P5 背压与表示层 | 慢端/小credit、跨chunk UTF-8/JSON/SSE、压缩/空体/trailers/超大body；keepalive完整正文、截断与并发洪峰 | 消息结束不等TCP EOF；consumed/produced正确、无busy-loop；单流与总量/解压预算均有限，控制消息有进展；无变换前后静默拼接，增量延迟可测 |
| P6 协议承诺 | head前后失败、100-continue/1xx、body中断、取消、无重放来源/重复Attempt、HTTP/2多出口及CONNECT | 无100-continue互等；区分临时/最终head；只在合法点改出口/重试，不盲重放；CONNECT只移交对应流，不误关其他stream |
| P7 业务状态 | 保存正文/凭证/用量、存储失败、重复Attempt；复制/独占handoff、外部writer、不可逆迁移后发布失败 | 业务保存/幂等归插件；独占前全部writer确认，迁移后失败保持暂停/应用恢复，不错误恢复旧schema或双写。fixture回放注明依赖替身/缺前态的覆盖范围 |
| P8 退场与故障 | retire时存量计划仍派生工作、多个consumer、stop后退出的任务、取消/晚到或重复completion、卡住/deinit失败/反复更新 | 区分停新获取、consumer停新业务、退出及卸载；先stop后drain，晚通知不重入业务。超时保留代码/依赖，残留/多代预算与重启条件可见 |
| P9 性能与资源 | 内置直调、动态有界调用、增量观察/转换、完整缓冲分别对照 | 同硬件/协议/负载报告吞吐、p50/p99 延迟、CPU、RSS、并发与队列；不以“单间接跳转”推导端到端零开销 |
| P10 TLS逻辑范围与独立组合 | 同网段同域名混用；同设备两个信任库一接受一拒绝CA；未知关系、终结关闭、不兼容；明文HTTP | 入口adapter选择relay/TLS，不向网络/runtime/HTTP强加ClientType；未知走relay，成功终结才交付明文；无CA不触发拒绝，独立网络规则仍生效；普通明文HTTP/网络事实无需CA，显式HTTP可无网关/Around运行 |
| P11 TLS范围与HTTP链分别更新 | 既有HTTPS relay/已终结HTTP/2并存，改TLS计划并建新连接；独立更新HTTP ChainSnapshot | 策略更新不任意翻转这些在途TLS连接；新Exchange可选新链，runtime发布不改变链或TLS。协议合法STARTTLS/Upgrade按协议owner交接另验N5，不被此HTTPS热更新约束禁止；失败不自动降级/重放 |

P10/P11的用例见 [分阶段验收合同](</home/vcup/projects/loimi/docs/acceptance.md>)。fixtures至少包含按API key选出口与用量/保存两个插件：HTTP/2同连接不同凭证分别选择出口，同应用共享账号跨设备保持其声明的绑定，不同应用同名账号不被自动合并。connector只见opaque binding，runtime只见lease；来源关联缺失/过期时不补造网络身份。静态handler与真实动态adapter通过同一HTTP合同；显式入口与透明入口均可交付通道，禁用流量HTTP应用处理链/Around时仍保留完整网络能力，包括管理HTTP、DoH及原有反向代理。这些是待执行验收，不因module独立即宣称native崩溃隔离。

若 P1–P4 中任一项失败，保留设计提案与具体失败证据，停止声称 SDK 已稳定或无损动态替换已可用；优先修正上游 Around 通用 implementation 或 Loimi 的领域 adapter，按缺陷归属提交。若 native 同进程无法满足所需可靠性，再对同一领域 interface 比较进程 adapter，不能悄悄用关闭全部连接、禁用动态替换或缩小网络功能目标来宣布完成。
