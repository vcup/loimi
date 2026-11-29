# 出口模型：选择证据、实际端点与通道存活

状态：研究与设计，未实现、编译或运行。本文深入 `D-NODE-01`、`D-TRANS-01`、`D-SUB-01`、`D-GROUP-01`，并衔接 `D-PATH-01`、`D-SNIFF-01`、`D-RELOAD-01` 和 `L-ROUTE-01`，不替代[完整功能矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)。约束继承[需求](</home/vcup/projects/loimi/docs/requirements.md>)、[主设计](</home/vcup/projects/loimi/docs/design.md>)和[模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)。术语见[出站运输词汇](</home/vcup/projects/loimi/docs/models/egress/GLOSSARY.md>)，解析角色及有效期见[DNS 设计](</home/vcup/projects/loimi/docs/models/dns/design.md>)。

**F** 是固定源码已读事实；**D** 是 Loimi 合同；**U** 是保留范围内的缺口。所有向量待执行，源码存在不等于协议兼容已验证。Loimi 程序源码全部 Rust，含 eBPF；Go/C 参考不成为产品 implementation。节点代理的 TLS 验证不要求普通客户端安装流量检查 CA，业务账号/凭证映射仍归应用插件。

## 1. F：源码基线与不能压平的行为

只读核对 Landscape `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`、dae `460cec77f4365abfd9ea6fae04b66466dd4861cb`，两个 checkout short status 均空。下列证据主要来自 dae 的实际 selection/dial/UDP/subscription 路径；Landscape WAN/route/NAT 的完整实现由网络模型负责，不能把 Linux 下一跳选择重命名为出口代理节点。

### 1.1 节点、组与选择

**F1.** dae group policy parser 接受 random、min（最近一次延迟）、min_avg10、min_moving_avg、fixed(index)、select([index])；`select()` 默认索引 0。过滤按 name 的全等/keyword/regex、subscription tag 的全等/regex，函数内参数 OR、函数间 AND、过滤行之间 OR；首个命中行的 annotation 生效。没有 filter 时纳入所有 dialer。[E1] [E2] [E22]

**F2.** 运行时选择按 TCP/UDP 两槽存于同一不可变 snapshot，带本代 selection revision；`select` 与自动 policy 的 pin 不同，但两者都可按运输单独更新或一起原子更新。reload 重新从配置构建选择并清 pin，不能把运行时选择的 revision 当持久配置 revision。[E3] [E3a]

**F3.** automatic policy 使用 alive set；latency ranking 带 `add_latency` offset 与 tolerance，非最小延迟策略、无 latency 的 data-UDP 都有自己的处理。fixed、select、自动 policy 的显式 pin 可以忽略 health 和 excluded 参数；单节点组在自动选择无活节点时仍可按 fixed 回退。宽松 IP family 可换地址族，严格 family 不走这一步。**选择成功不证明健康，也不代表可违反硬网络约束。**[E3b] [E4]

**D.** `SelectionResult` 必须返回选中节点、所用 policy/override revision、请求 family、准入 family、准入健康域、选择原因以及未满足的软偏好。保留 dae 的显式 pin/单节点兼容行为，不能改成“任何 unhealthy 都拒绝”后仍宣称 parity；反过来也不允许该 availability floor 绕过目标、协议能力、出口强制选择等硬约束。

### 1.2 健康不是一个全局 bool

**F4.** dae 有六个标准健康 key：`TCP / DNS-UDP / data-UDP × IPv4 / IPv6`。普通 UDP 无显式 DNS 标志时归 data-UDP。data-UDP 无活候选时，自动 policy 可依次借同族 DNS-UDP、TCP 健康准入；最终 endpoint 仍为 data-UDP，而不是改成 TCP。组对外公布 optimistic alive 与真实健康也不总相同。[E3b] [E3c] [E5] [E6] [E12]

**F5.** `ErrNoApplicableIP` 与构造探针选项失败区分：前者影响相应 family 路径可用性，后者是探针设施问题，不惩罚全部节点。取消/退休产生的错误不作为健康证据；活 dialer 的远端 session closed 则可能是节点失败。alive-set 收到延迟通知时重新读当前状态，不相信过时的 bool；否则旧失败可覆盖新成功。[E4] [E6]

**D.** 健康记录至少包含 `node_revision, health_domain, family, observed_path, probe/traffic kind, result, sequence, observed_at, validity`。Unknown、Unsupported、Unavailable、Available、BorrowedAdmission、ProbeInfrastructureError 分别报告。一次 DNS probe 成功不能升级为 data-UDP 已成功，更不能证明应用计费/业务成功。

### 1.3 三种“粘住”必须分开

**F6.** dae 的 sticky IP 缓存是 **每 dialer 的代理服务器地址缓存**，不是按业务账号选出口。同地址出现多个 dialer 时共享 cache 会因 health cycle 不同互相破坏，代码因此改为独立 cache，并用 registry 协调失效；参考跨 dialer 连续失败阈值为 3。reload 清全局视图，但旧 dialer 仍持有自己的 cache。gRPC/Meek 的共享运输缓存另有 per-reload namespace 和清理。[E7] [E8] [E19]

**D.** 分别建模：

1. **节点地址稳定性**：代理服务器域名在一个运输/探测周期内解析到哪个 IP，归节点 connector。
2. **出口亲和关联**：一组调用选择相同节点的约定，归出口 module，键对它不透明。
3. **已建立通道**：TCP channel 或 UDP association 固定实际运输对象；亲和过期不使它原地换节点。

业务插件可拥有“账号应绑定哪条出口”的持久关系，再提交选择或不透明亲和键。核心不把 API key hash 当通用账号，也不把节点 sticky IP TTL 当业务绑定 TTL。

### 1.4 订阅与最后可用内容

**F7.** dae 获取 HTTP(S) 订阅检查 2xx、限制读取量为 10 MiB，解析 SIP008 或 base64/分享链接形状，拒绝零节点结果；file 分支先检查路径/权限，再把内容交同一个订阅解析函数，不建立远程缓存副本。无 tag 的 provider key 由规范化订阅 URL 哈希产生，不等于 inline provider；带 tag 则 tag 成为 provider key。HTTP 获取/解析失败可使用已缓存副本并保留 stale/fetch error 信息。新 payload 只有转换为可用 dialer 后才写缓存；全部链接不可解析时保留旧缓存。缓存写失败不抹掉已成功构建的当前节点。[E9] [E10]

**D.** Provider identity、fetch attempt、content revision、node identity 和 group membership 分开。可读的节点名称不是身份；同名不同凭据是不同运输配置。provider 更新必须报告获取成功、解析成功数/拒绝数、候选已验证、发布成功、缓存持久化成功，不能用一个 success bool 覆盖。删除 provider、刷新失败、收到空列表是不同操作；导入 dae 时空列表的失败语义保留，Loimi 新的显式清空操作另有确认合同而非把 HTML 登录页当空列表。

### 1.5 域名拨号、direct/block 与依赖范围

**F8.** dae `ChooseDialTarget` 初始使用 IP；只有非 reserved outbound 且有域名时才考虑 domain 模式。`domain` 依 DNS knowledge/real-domain cache 决定，未知时异步预热且当前仍可走 IP；`domain++` 要重新路由，`domain+` 用域名但不触发同样的 reroute。literal IP/带端口值被单独处理。后续选择持有 requested、selection、admission network type，无法连接的特定网络错误最多触发一次重新选择/强制健康更新；不是任意应用请求的重试系统。[E11] [E12]

**F9.** direct 构造区分 symmetric 与 fullcone dialer，block 委托依赖实现；这只能证明 facade 和选择角色，不能证明依赖内部所有 NAT、UDP 或错误细节。kernel direct、userspace direct、代理通道不相同；DNS/sniff/must 的接管豁免由网络规则决定，不能在出口用一个 `direct=true` 覆盖。[E13] [E20]

**F10.** 本地协议文档列 HTTP(S)/naive、SOCKS4/4a/5、VMess/VLESS、Shadowsocks/SSR、Trojan、TUIC v5、Juicity、Hysteria2、AnyTLS、proxy chain，以及相关 WS/TLS/REALITY/gRPC/Meek/HTTPUpgrade、ShadowTLS 等组合。实际 factory 调用 `outbound` 依赖；manifest 固定替换为 `olicesx/outbound` 的 `cc86ced2e683` 与 QUIC fork `62d80bbebb5b`。**已读事实是文档声明、依赖锁定、factory 包装和部分规范化路径；不是这些协议实现全部已读。**[E7] [E14] [E15]

**U1.** 这些 resolved 依赖的逐协议、cipher、UDP/v6、half-close、mux、早期数据、取消、拥塞控制、transport layering 与 license 仍需源码和差分。不得退回只做 SOCKS/HTTP，也不得保留 Go/C daemon 称为全 Rust。通用 Rust 协议/运输能力缺口先修上游；Loimi 专有选择规则、网络约束装配、领域 SDK 和业务插件留本项目。

## 2. D：深 module 的 interface 与数据合同

```text
configure(EgressChange, expected_egress_revision) -> EgressChangeReport
connect(DialIntent) -> OutboundChannel | DialFailure
watch(EgressCursor) -> Selection/Health/Provider events | ResyncRequired
```

`connect` 对 TCP 返回 stream，对 UDP 返回受约束 association handle，不用 byte-stream 抹掉 datagram 边界。caller 不执行节点协议握手、健康排序、订阅刷新、family fallback 或 proxy IP cache。`configure` 包含 provider/node/group 配置和带 revision 的手动 selection/pin 命令；管理 module 负责认证、配置操作编排、调用相应持久化 adapter 与操作追踪；出口拥有本域配置 schema、版本校验及状态恢复合同，并分别报告持久化与运行应用结果。管理不拥有节点健康、亲和或通道状态的 schema，应用业务数据库仍归插件。

内部真正变化的 seam 是协议 adapter、resolver、network constraint verifier、clock/probe transport；相同 interface 上用确定性 adapter 验证失败与竞争。不能以所有 protocol 都被包装成一个 `dial` 名称为理由，隐藏不支持 UDP、远端端点不可见或无 half-close 这些调用者必须知道的条件。

### 2.1 DialIntent

| 字段 | 精确含义与缺失处理 |
| --- | --- |
| `target` | `SocketAddress` 或 `Name{canonical_name, port, resolution_mode}`；原目标/改写目标及来源是诊断事实，不把 sniffed name 伪装为已授权目标 |
| `transport` | Stream、Datagram；所需 family、源地址/接口语义、DNS/data用途、能力要求（如半关闭、目标变动范围）明确列出 |
| `selection` | Direct、Block、NodeRef、GroupRef；NodeRef使用稳定ID+配置revision，不能按列表位置或显示名复用旧凭据 |
| `constraints` | 网络 owner 给出的受约束候选集合/验证句柄及 revision、有效期、快照绑定或持续约束、失效行为。connector组合协议/应用选择，出口逐候选执行；“无约束”和“所需约束不可得”是不同值 |
| `affinity` | 可选 `(issuer_namespace, opaque_key, scope, expiry, on_unavailable, expected_binding_revision?)`；scope说明跨哪些调用/target/transport共享选择。caller已做业务解释，出口不解码账号；修改/重绑需比较本关联revision |
| `deadline/cancel` | 覆盖选择、节点解析、链式握手及fallback的总预算；不得每换节点无上限重置 |
| `reuse_scope` | caller允许的运输隔离域与协议要求；不是“同域名就可复用”的布尔值 |

**D.** 结果 `ChannelDescriptor` 包括 channel/association local ID、选中 node/path revision、实际尝试、最终目标可见性、各跳 observed endpoints、解析来源/有效期、约束验证结果、准入健康证据、affinity状态、可用承载能力和存活引用。敏感 node credential 只通过 handle 使用，诊断输出不含 URI userinfo/订阅令牌；这不是对 native plugin 的沙箱承诺。

### 2.2 失败不是空通道

| 结果类别 | caller 可作的决定 | module 不可暗做 |
| --- | --- | --- |
| `PolicyBlocked` | 协议按其规则拒绝/关闭；不计节点故障 | 将block回退为direct |
| `UnknownSelection / RevisionConflict` | 刷新配置/重新规划 | 把重排列表同索引当旧节点 |
| `NoEligibleNode / CapabilityUnsupported` | 选择被允许的其他策略或显式报告不支持 | 把UDP包送入TCP relay假装等价 |
| `ConstraintExpired / ConstraintUnverifiable / EndpointDenied` | 回到规则owner重新规划或拒绝 | 将未知remote endpoint当授权成功 |
| `AffinityUnavailable / AffinityExpired` | 按caller声明迁移或保持错误 | 静默把业务持久绑定换成新node |
| `ResolutionFailed / ChainLoop / HandshakeFailed` | 使用明示fallback候选；结果带失败跳与已做副作用 | 无限绕回需要自身的bootstrap，或无条件降低TLS验证 |
| `BudgetExceeded / Canceled / Retired` | 当前调用结束；必要时明确申请新尝试 | 把reload取消当节点不健康，或声称已经排空后台任务 |
| `TransportClosed / PartialDatagram / DeliveryUnknown` | 协议owner根据发送承诺决定是否重发 | 通用出口猜测业务幂等性并重放 |

## 3. D：正常主路径与候选回退

1. **读取并固定选择快照。** 校验目标、运输要求、硬约束和 caller 预算；取得可被新调用使用的 node/group revision。Block 在建连前明确拒绝，不发 DNS/探测性连接。
2. **展开候选。** NodeRef 固定节点；GroupRef 按 filter结果、manual select/pin、affinity、policy和健康选候选。节点链先验证无配置环，记录每跳协议能力；链中某跳不支持数据报即不满足该 intent。
3. **验证逻辑目标。** 检查名字/port/运输和允许出口路径，拒绝已过期约束。此处通过只是对逻辑目标的许可，不是对稍后解析端点的许可。
4. **取得解析与路径。** 代理节点名走 Node 角色，订阅获取走 Subscription 角色，最终目标按 local/original-IP/remote-resolution模式；bootstrap不递归依赖尚未建立的同一链。记录每跳实际 endpoint，不把第一跳节点IP当最终目标IP。
5. **约束验证后建立。** local解析的每个候选 IP 在连接前验证；选中后以socket观察/adapter报告核对。remote解析若必须满足最终IP硬约束，需要在联系最终目标前强制远端使用已验证IP，或由受信任且可验证的执行机制约束实际终点；仅在连接后报告IP不能阻止此前的违规联系。不能满足时该候选返回 `ConstraintUnverifiable`。单纯校验域名、代理服务器IP或未经验证的remote自报地址不够。
6. **fallback。** 按配置允许的节点/family/transport组合重新选择，每个候选重做实际端点及新约束有效性检查。不把TCP健康借给UDP准入理解成运输降级；不因代理失败静默直连。记录 `reason, excluded_candidate, admission_evidence`；固定/手选兼容模式忽略软健康但仍须满足硬约束。
7. **发布通道。** 完成node握手且目标约束通过后把handle交给caller，固定node/path/credentials/constraint引用。只有caller协议的合法提交点前才能开始另一次建连；出口对已经交付给caller的字节不自动重试。
8. **观察与结束。** 运输实际成功/失败回报限定健康域；正常EOF、half-close、取消、deadline、node retirement分别处理。release最后引用才能清协议库和复用运输；结束一个channel不关闭同组其他channel。

**D：深度检验。** 删除出口 module 后，订阅生命周期、六类健康、选择例外、代理链、endpoint验证与失败重规划将散落 DNS、HTTP、非HTTP代理各caller；因此它应集中这些复杂度。协议语义上的重试/消息重发仍不归它，HTTP pool也不是它统一管理的全部连接池。

## 4. D：主要状态与更新作用期

### 4.1 Provider / Node / Group

| 状态 + 事件 | 结果与可观察变化 | 对在途工作的影响 |
| --- | --- | --- |
| Provider Empty + fetch开始 | Fetching；固定来源配置revision与fetch ID | 现有其他来源不动 |
| Fetching + 下载/解析失败，有最后可用内容 | ServingStale；报告失败和内容revision | 旧节点继续可供按配置准入，不伪报刷新成功 |
| Fetching + 候选解析/能力校验完成 | Prepared；记录成功/拒绝链接及依赖 | 准备尚不改变group live membership |
| Prepared + publish被新revision抢先 | Superseded；释放未发布对象 | 不覆盖更新的provider内容 |
| Prepared + publish成功 | Active新内容；新node revision原子可见；持久化结果另报 | 老node进入Retiring，既有channel继续持有其配置 |
| Node Active + health变化 | 更新对应health key/序号；触发新选择 | 不直接把活TCP连接换节点；UDP见下节 |
| Group Active + select/pin | 原子更新指定TCP/UDP槽与runtime revision | 新准入用新槽；旧channel固定原选择 |
| Node Retiring + 最后channel/worker退出 | Closed；关闭其私有或租用的运输资源 | 不能因另一个同名node仍活着共享其旧凭据 |

持久化失败与发布失败不是一回事；rollback仅在旧node未破坏、依赖仍可用时承诺保留旧版本。配置编辑、订阅刷新、手动selector三种写入都需各自expected revision，不能用先完成的HTTP响应顺序决定最后赢家。

### 4.2 亲和合同

- `Unbound → Bound(node/path revision, expiry, binding_revision)` 采用同键原子准入，由出口确定胜者；并发首次调用返回同一获胜选择与revision，意图不兼容则明确 `AffinityConflict`，不分别绑定两个节点。修改/重绑比较 `expected_binding_revision`；迟到写不能覆盖新绑定。作用域含issuer，防两个插件同opaque key相互覆盖。
- `Bound + compatible request` 保持选择；兼容性含scope约定的transport/family/目标范围及当前硬约束。绑定到GroupID不能代表最终node已经固定。
- `Bound + node移除/能力不足/约束不再允许` 进入 Invalid；按 `on_unavailable=Fail | RebindAllowed` 返回错误或新绑定结果。strict affinity不因“组还有健康节点”自行漂移。
- `Bound + expiry` 只影响后续选择，既有channel不变。fixed TTL与idle TTL是两种显式配置；不能在每次cache hit偷偷续期。无限亲和只在显式声明且有容量/撤销策略时允许，没有未来源的默认分钟数。
- publisher重启后持久绑定须验证当前node identity、revision与剩余有效性；无法验证报告Unknown/Expired，不依据同名恢复。业务持久关系由应用插件决定，不随出口运行代更新自动迁移。

### 4.3 TCP 与 UDP 的不同存活单位

**F11.** dae `UdpFlowBinding` 明确分 immutable route result 与 concrete egress choice；endpoint key含 Src/Dst/RouteScope。endpoint区分已发送、已收到回复、NAT空闲寿命、双向最近活动；其实际实现对某些静默后重用、远端session等另有重建逻辑。`FlowBinding` 的完整结构部分是verification surface，不能误写成全部生产查询都依赖它；回包mark实际读取的是固定route binding。[E16] [E17] [E21]

**D.** Loimi 的 UDP association 是运输对象，不是业务会话。其状态独立于TCP：

| 状态 + 输入 | 预期合同 |
| --- | --- |
| Absent + 首个数据报 | 验证关联key/RouteScope与target，原子创建；并发相同key只有一个owner |
| Opening + 拨号失败 | 返回创建失败；有界失败退避只屏蔽这个scope，不污染同IP所有应用 |
| OpenUnconfirmed + send成功 | 只说明交给运输；不能宣称远端收到。按未确认预算等待，保持datagram边界 |
| OpenUnconfirmed + 有效peer回复 | Active；更新data-UDP证据及相关peer集合 |
| Active + 连续发送/接收 | 按声明的idle规则续期，固定node/route/reply ownership；支持的多peer范围需显式 |
| Active + 健康变化/selection更新 | 默认不原地迁移；需要重建时先关闭旧关联并报告caller，不能把任意数据报当新业务事务 |
| Idle/Retiring + 迟到数据报或reply | 能归属旧socket/task/tunnel ID的回包按旧association incarnation处理，不转交新owner；wire有可验证协议标识/nonce时按其证据区分。仅peer/五元组相同不证明属于当前关联 |
| Closed + 同五元组重开 | 分配新association ID，不由晚到包恢复旧state；裸UDP无法区分新旧reply时报告歧义并执行声明策略，不能声称本地ID解决wire归属；应用级迁移由协议module证明 |

**D：UDP归属的可知范围。** 本地incarnation可以拒绝旧task回调或旧socket队列中的交付，却不随裸UDP报文传输。旧socket关闭、端口及同五元组复用后，网络迟到的旧数据报可能进入新socket；相同peer、route scope与本地新ID不足以判定它的新旧。无可验证协议关联时必须登记ambiguity，并按预先声明的策略避开端点复用、隔离可疑交付、丢弃无法归属的报文，或明确接受误归属风险；有限隔离时长本身不证明所有旧包已消失。诊断与验收记录实际策略和证据，不把接受风险写成已验证新会话。此合同与[协议处理中的关联歧义](</home/vcup/projects/loimi/docs/protocol-processing.md#L81>)一致。

datagram截断、PMTU/EMSGSIZE、ICMP错误、zero-length datagram、取消中的批量发送均保留类型化结果。发送队列不能把前一报文已发送和后一报文失败合并为“全部失败可重发”。TCP支持能力声明中的half-close与双向关闭；代理adapter不提供half-close时明确报告，不声称等同直接TCP。QUIC封装中的一个逻辑UDP association与底层共享QUIC session也不同；底层session退休须照顾所有持有者。

## 5. D：约束与复用 identity 的闭合

### 5.1 实际端点约束贯穿所有入口

网络 owner 声明约束作用期：

- **快照绑定**：已准入channel按固定有效规则存活；后续新channel、retry、pool取得新工作均重新验证。
- **持续约束**：owner提供撤销/更新信号，规定对在途channel的关闭或排空语义。出口收到失效必须阻止新使用；已发出的字节不可撤销。无法维持持续有效性时不假装仍满足。

connector把应用选择与网络允许集合相交，再交出口；协议改写目标、DNS刷新、group fallback、proxy chain变化、从pool复用、UDP换peer都不能绕过重新核验。地址授权是对真正被联系的相应跳/终点，而非仅对域名字符串。remote resolve在可见性不足时保持 `Unknown`，不写入伪造IP，也不让源站TLS验证等同IP约束。

### 5.2 不存在一把通用 pool key

**D.** 出口隐藏节点代理的共享运输；HTTP module拥有HTTP origin pool；其他协议拥有自己的复用条件。双方交付有限 `ReuseIdentity` 与约束验证能力，至少可区分：

| 身份因素 | 为什么影响复用 |
| --- | --- |
| NodeID/path与各跳配置revision | 同名/同地址可能更换协议或代理凭据；链顺序也影响真实路径 |
| 目标身份与解析模式/允许peer集合 | remote hostname与local固定IP不可默认混用；UDP多目标能力不是所有proxy都有 |
| credentials/TLS验证配置revision | 不能在旧认证session上执行要求新身份/新验证规则的调用；节点TLS与源站TLS分开 |
| 运输、family、接口/源地址/namespace约束 | 显示相同node不代表同一可用网络路径 |
| 约束owner、revision、有效性及reuse scope | 旧连接存在不证明新请求仍获准使用；pool hit也走授权检查 |
| 协议特性与扩展存活引用 | mux/half-close/datagram framing、早期数据和所用adapter须匹配；不能使用已退休实现的悬挂对象 |

实际key可分层，不强求每次用全对象哈希。复用后重新观察得到的endpoint若不满足必须条件，返回拒绝/重新规划，不把通道放回可用池。不同业务主体是否可共用无状态运输由对应协议/业务合同决定；出口只按声明的隔离scope执行，不扫描凭证推导隔离规则。

**F / U2.** dae per-reload gRPC/Meek namespace证明存在防跨运行代混用的需要，但不证明所有协议、所有credential变更都已隔离。后续应固定 resolved outbound源码，对每层wrapper的cache身份、Close/half-close及multiplex连接引用逐一验证，通用修复回上游。[E8] [E15]

## 6. D：预算、诊断与具体向量

预算包括provider抓取字节/解析节点数、候选构建worker、health probes与过期样本、并发connect、链深、尝试数/总deadline、亲和项数/有效期、TCP/UDP句柄和每关联发送/回包队列。不得只设置总内存上限而允许一个失败provider占满全部工作。新准入拒绝、丢datagram、取消、排空均有区分；签名native插件信任不是进程崩溃隔离或无资源成本。

**F12. 参考默认。** dae全局 `check_interval=30s`、`check_tolerance=0`、TCP检查方法HEAD、`allow_insecure=false`、`dial_mode=domain`、`mptcp=false`、`udphop_interval=30s`；health timeout常量10秒。参考默认和group override的具体组合按源配置导入，**不在此指定Loimi新默认**。[E6] [E18]

诊断记录 `intent/attempt/channel` 本地关联、选择理由、health domain、各跳endpoint可见性、约束来源、首次/末次发送与结束原因。connect成功只表示运输合同达到就绪；不会产生业务记账。敏感URI、provider token和opaque affinity key不以明文默认日志化；诊断录制是否捕获实际数据由其配置决定，不是插件权限系统。

| 向量 / 能力 | 输入 | 预期可观察输出 |
| --- | --- | --- |
| EG-01 / D-GROUP-01 | node A TCP4可用、DNS-UDP4可用、data-UDP4不可用；自动组选UDP4 | 若兼容fallback准入，返回UDP4channel+Borrowed DNS-UDP evidence，不标data-UDP已成功；收到有效UDP回复才更新该域 |
| EG-02 / D-GROUP-01 | fixed A或select A，A unhealthy且在excluded；另硬约束禁止A | 前者保留显式选择尝试及理由；硬约束存在则EndpointDenied/NoEligibleNode，不以fixed绕过 |
| EG-03 / D-GROUP-01 | 两节点均无活候选；另一个单节点组无活候选 | 双节点自动组返回NoAlive；dae兼容单节点availability floor允许尝试但标未证实健康；不默认为direct |
| EG-04 / D-SUB-01 | provider新HTTP200登录页/全部链接无法构造，旧缓存有效 | 不发布空组、不覆盖旧缓存；分别报告parse失败/节点构建拒绝、ServingStale；缓存写失败不抹掉当前可用节点 |
| EG-05 / D-GROUP-01、应用亲和 | issuer P/Q同opaque key；P两请求并发首绑A，TTL到期后选B | P只有一个首绑结果，Q独立；到期只影响新选择，既有A通道继续；不把TTL视为账号登出 |
| EG-06 / D-NODE-01 | 同节点名称、不同凭据revision；旧mux连接仍活 | 新connect不能复用旧credential session；旧channel按其寿命结束；名称不是identity |
| EG-07 / D-SNIFF-01、D-PATH-01 | 改写域名获准，但local DNS返回禁止IP；另proxy remote resolve不公开终点 | 本地候选EndpointDenied；remote候选ConstraintUnverifiable或改用可验证模式；不以域名/第一跳允许绕过 |
| EG-08 / D-GROUP-01 | fallback从A/v4到B/v6，旧约束只允许v4，或者已过期 | 每个候选重新验证；不因为健康更好即使用v6，过期先向owner重规划 |
| EG-09 / D-PATH-01、D-RELOAD-01 | 活UDP关联用A，select变B；关联结束后同五元组重用。case①旧socket/task/tunnel或已验证nonce可归属；case②旧裸UDP在网络延迟后进入同五元组新socket，wire无关联证据 | 活关联不无声换B，新关联有新ID。①拒绝已归属旧关联的跨代交付，回包mark按其route scope；②报告ambiguity并执行声明的避复用/隔离/丢弃或接受风险策略，不承诺识别全部旧包；两case均不恢复已关闭旧state |
| EG-10 / D-NODE-01、D-TRANS-01 | stream half-close后对端仍返回数据；或adapter声明不支持half-close | 支持者保留读方向直到终态；不支持者明确能力错误/经协议允许的关闭，不提前丢回包并假称TCP等价 |
| EG-11 / D-TRANS-01 | 两个相同server地址的dialer处于不同health cycle | proxy-IP cache各自一致；一方cycle变化不持续打掉另一方cache；registry失效范围有观测 |
| EG-12 / D-GROUP-01 | 新成功health seq=12先到，旧失败seq=11后到；reload取消探针 | 旧失败不覆盖成功；取消不记node失败；probe基础DNS故障不让全部node立刻unavailable |
| EG-13 / D-NODE-01、D-TRANS-01 | UDP只支持节点链中某一跳；caller要求Datagram | 配置/准入CapabilityUnsupported并标失败跳，不能将datagram串为byte-stream；协议能力leaf保持未完成 |
| EG-14 / D-RELOAD-01 | provider候选r8构建慢，r9先发布；r8完成；老TCP仍活 | r8标Superseded并释放候选；不回滚r9；老channel存活引用到结束才释放旧adapter |
| EG-15 / D-PATH-01 | 明示Block；另proxy建连超时且未允许direct fallback | Block不发出探测/目标连接且不计节点错误；超时返回失败，不绕路直连 |
| EG-16 / 跨协议提交 | node握手成功后caller发部分应用字节，对端断开 | 返回TransportClosed及可得发送证据，不自动重发应用数据或迁移到新node；重试归协议owner |

## 7. U：保留功能、责任与关闭门槛

| 原能力 | 本次深入内容 | 未闭合而保留的leaf |
| --- | --- | --- |
| D-NODE-01 | factory、node/provider identity、chain与channel合同 | 文档列出的全部协议、URI/认证/cipher/插件×transport×TCP/UDP×v4/v6；不是“主协议名字可识别”即完成 |
| D-TRANS-01 | per-generation cache、sticky IP、失败/取消/half-close要求 | TLS/uTLS指纹、fragment、MPTCP、UDP hop、带宽、各QUIC拥塞控制的参数默认/无效值/协商、resolved fork及许可证；Rust库补缺回上游 |
| D-SUB-01 | 获取、空结果/不可解析候选、缓存保留、provider归属 | 每种编码和tag冲突/排序/去重、文件路径安全、管理刷新/持久化/restart全部错误；管理装配调用出口合同 |
| D-GROUP-01 | 过滤、select/pin、六域health、borrowed准入、fixed例外 | 全恢复状态、probe基础依赖、手动override与reload inheritance组合、原UI/管理契约 |
| D-PATH-01、D-SNIFF-01 | domain/IP目标选择、实际endpoint验证、UDP生命周期 | kernel/userspace direct、fullcone、fragment/ICMP/回程、抓包与sniff证据完整性由网络/协议联合验证；出口不拥有NAT |
| D-RELOAD-01 | 本域node退役、selection作用期、旧channel引用 | 原框架多slot/SessionManager及内核退休由resources/network解释，不能把它移成Loimi全局SessionManager |
| L-ROUTE-01 | 运输选择接受网络允许集合/源地址与接口约束 | WAN/link健康、路由和NAT按网络模型完整盘点；普通WAN下一跳不假造代理节点 |

关闭门槛：每个leaf固定源版本与默认，先明确语义输入/输出、错误、生命周期及适用规范，再做Rust实现、独立规范验收与参考差分；当前没有一项因本文写成合同就升格为已实现或已验证。标准允许的差异可有显式兼容档；其他参考行为先查设计目的与适用假设，可论证为具名策略或受限迁移模式，明确代价、作用范围与恢复。默认规范缺陷仍按上游优先修正；显式偏离不能冒充对应正常服务的规范通过，不能仅加开关就宣称合理。修正与迁移差异须可见，仍保留完整功能范围；统一判据见[规范与策略要求](../../requirements.md#协议规范符合性)。

## 8. 一手源码索引

[E1]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer_selection_policy.go#L21-L80
[E2]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/filter.go#L229-L359
[E3]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer_group.go#L35-L54
[E3a]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer_group.go#L339-L487
[E3b]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer_group.go#L667-L822
[E3c]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer_group.go#L973-L989
[E4]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/alive_dialer_set.go#L312-L644
[E5]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/health_domain.go#L10-L143
[E6]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/connectivity_check.go#L38-L156
[E7]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/register.go#L23-L151
[E8]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/transport_cache_scope.go#L19-L68
[E9]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/common/subscription/subscription.go#L48-L384
[E10]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/cmd/run_controlplane.go#L116-L177
[E11]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/control_plane_dialtarget.go#L46-L107
[E12]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dial.go#L22-L296
[E13]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/direct.go#L13-L29
[E14]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/docs/en/proxy-protocols.md#L3-L17
[E15]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/go.mod#L114-L136
[E16]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/udp_flow_binding.go#L15-L65
[E17]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/udp_endpoint_pool.go#L49-L210
[E18]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/config/config.go#L19-L62
[E19]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/sticky_cache.go#L22-L202
[E20]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/outbound/dialer/block.go#L13-L18
[E21]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/udp_endpoint_lifecycle.go#L41-L76
[E22]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/common/consts/dialer.go#L23-L36
