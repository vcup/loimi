# HTTP 模型：从有效请求到可解释的交换结果

本研究回答：HTTP module 如何完成目标解析、处理链执行、上游尝试与响应交付，同时保留反向代理原有行为？这是设计稿，不是已实现的 SDK。**F** 是下述固定源码或规范直接支持的事实；**D** 是 Loimi 候选合同；**U** 是尚未核查或运行验证的部分。所有验收向量均待执行，数值只属于 fixture，不是用户已选的产品默认值。

本模型拥有 HTTP 连接语法、Exchange/Attempt、处理链、发送进度及连接池；凭证意义、账目和自动化归[各应用模型](</home/vcup/projects/loimi/docs/models/applications/design.md>)。沿用[术语](</home/vcup/projects/loimi/docs/models/http/GLOSSARY.md>)和[现有 HTTP streaming 合同](</home/vcup/projects/loimi/docs/plugin-design.md#L184>)，不把 Exchange 提升成其他协议的基类。

## 1. F：证据范围与实际调用路径

### 1.1 固定参考与规范

本地 Landscape 固定为 `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；读取时 `git status --short` 为空，路径检索未发现该参考树中的 AGENTS 指令文件。引用均指这一版本。只读源码、配置与测试定义，未编译、启动代理或执行测试。

| 依据 | 核查内容；能证明与不能证明的范围 |
| --- | --- |
| [gateway 依赖](</home/vcup/projects/landscape/landscape-gateway/Cargo.toml#L12>)、[workspace features](</home/vcup/projects/landscape/Cargo.toml#L215>)、[锁定版本](</home/vcup/projects/landscape/Cargo.lock#L4038>) | 使用 Pingora 0.9.0，启用 proxy/lb/rustls；不能由依赖名推出 parser、pool、重试或热更新已满足 Loimi 合同 |
| [RFC 9110](<https://www.rfc-editor.org/rfc/rfc9110.html>) §§3.7、6.5、7.6.1、7.7、9.2.2、9.3.6、10.1.1 | 中间角色、trailer、逐跳字段、转换、重试、CONNECT 和 Expect 的规范；本轮读取对应官方文本 |
| [RFC 9111](<https://www.rfc-editor.org/rfc/rfc9111.html#section-5.2.2.6>) §§5.2.1.6、5.2.2.6 | request no-transform 要求中间方避免内容转换；response no-transform 禁止中间方转换内容，不论是否缓存 |
| [RFC 9112](<https://www.rfc-editor.org/rfc/rfc9112.html>) §§3.2.2、5.1、5.2、6.3、11.2 | absolute-form 的 authority 优先、字段语法、framing 优先序和不同解析导致的 smuggling；不是某实现已通过这些场景的证据 |
| [RFC 9113](<https://www.rfc-editor.org/rfc/rfc9113.html>) §§8.1.1、8.2.1–2、8.3.1、8.5、8.7 | H2 malformed message、pseudo-header、连接专用字段、stream CONNECT 与可证明未处理的重试条件 |

官方文本经容器内 Python `urllib.request` 读取；web_fetch 的解析失败与 curl 的 TLS EOF 不是规范缺失。没有把未取得的页面或未运行的源测试当成结果。Loimi 当前未发现 Rust 实现文件；本次未展开 Pingora 0.9.0 的 parser/pool/retry implementation，故下面有关它们的保证仍是 U。

### 1.2 Landscape reverse-proxy 的正常路径

| 步骤 | F：字段、顺序与默认行为 | D：Loimi 保留的语义及必要区别 |
| --- | --- | --- |
| 读取配置 | [配置](</home/vcup/projects/landscape/landscape-common/src/sys_service/gateway/config.rs#L76>)含 targets、权重、TLS/skip_cert_verify、header、client-IP 与 path group。默认 Preserve、RoundRobin、Set、Standard；weight=1、TLS=false、skip_cert_verify=false | 保留原能力与显式默认。TLS 跳过验证是独立显式配置，不从客户端是否接受 Loimi CA 推出 |
| 兼容旧配置 | [反序列化](</home/vcup/projects/landscape/landscape-common/src/sys_service/gateway/config.rs#L183>)把旧 PathPrefix 转为 LegacyPathPrefix；顶层 domains 非空时优先，否则取旧嵌套 domains | 导入保留该含义，不能把旧字段静默丢弃；新增校验和行为差异须给出迁移结果 |
| 选择 route | [upstream_peer](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L124>)读取 rules，按 host/path 匹配，复制所选 route 到 ProxyCtx，再构造 peer | 一次 Exchange 固定入站已接纳时的处理链与配置视图，不能在重试时悄悄换为新链 |
| route 优先序 | [匹配](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L265>)先 exact Host，再 wildcard Host，再同样两类 legacy path，最后无 domains 的 legacy fallback；[path group](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L377>)选最长段前缀，`/api` 不匹配 `/apix` | 保留优先序、段匹配与 fallback；不声称 host rule 顺序具有未实现的“最长域名优先” |
| 重写/重定向 | [路径函数](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L437>)StripPrefix 保留 query；[slash redirect](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L490>)精确命中非根 prefix 时产生带原 query 的尾斜杠位置，主路径返回 308 | 这是配置明确的 reverse-gateway 映射，不等于普通 forward proxy 任意改 URI |
| 选择 upstream | [make_peer/select_target](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L566>)空 targets 报错；连接 timeout=10s；RoundRobin 使用该 proxy 对象的计数；Random 实为 host+path 的 FNV 模；Consistent 是 host hash 的 weighted bucket | 名称不等于算法性质；不能宣称真随机或增删节点时最小迁移。10s 是参考值，不自动成为 Loimi 全场景值 |
| 发送前 header | [filter](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L167>)在 peer 选择后依次改 path、client-IP header、配置 header；[header helpers](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L519>)追加 XFF/Forwarded、覆盖 X-Real-IP，随后 Set 或 Append | 保留可配置映射；用户提供的转发头不是已认证网络身份。target/authority 改写必须回到 HTTP 校验和 connector 约束，不能只改 head 而沿用不兼容 peer |
| 错误响应 | [分类](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L639>)route miss=404、空 upstream=503、rewrite=500、upstream timeout=504、TLS/无效上游响应=502；[fail_to_proxy](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L194>)仅在未写响应时尝试生成响应，禁止复用下游 | 错误须带发生腿与阶段；不能在最终 head 已发后再写第二个错误响应。保留原行为或经明确差分认可的改进 |
| reload | [manager](</home/vcup/projects/landscape/landscape-gateway/src/lib.rs#L95>)ArcSwap 替换 rules；[service](</home/vcup/projects/landscape/landscape-gateway/src/service.rs#L90>)读取 store 失败会 `unwrap_or_default` 后发布空列表 | 静态事实不是无损保证。Loimi 拟把读取失败与合法空规则区分，失败保留旧已验证计划并报告错误；通用改进归上游，不当作现有行为 |

**具体静态发现。** [extract_host](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L408>)优先 Host 并 `split(':').next()`：输入 `[2001:db8::1]:443` 的该函数结果会是 `[2001`，而 absolute-form 的 authority 只作 fallback。前层是否已规范化属于 U，不能据此宣布已复现远程漏洞；但该 helper 不可直接成为 Loimi 的目标解析合同。[现有测试定义](</home/vcup/projects/landscape/landscape-gateway/src/proxy_service.rs#L925>)覆盖 exact/wildcard、path、query、headers 与错误分类，不证明 framing 或这两个 target 反例。

## 2. D：角色与小 interface

HTTP module 是 deep module：framing、H1/H2 转换、双向调度、池复用、发送进度和重试判断在其 implementation 内，业务处理器不重新拼写 HTTP 字节。调用者学习三类合同即可：

| Interface 能力 | 输入 | 结果与顺序 |
| --- | --- | --- |
| 构造/替换处理计划 | profile、处理步骤及顺序、所需表示与预算、精确动态 handles、expected ChainRevision | 返回候选或具体不兼容项；admission 同步点发布，复核 revision/撤销；不在发布锁内调用插件 |
| 处理 HTTP 通道 | 已具备 HTTP 条件的通道、入口类型/可选来源、connector、当前 admission | 解析多个 Exchange；报告各交换终态及连接复用/关闭原因，不要求网关设备或 TLS CA 对象 |
| HTTP handler SDK | 固定交换视图、阶段事件、有界内容与 output credit | 返回具名 HTTP action、consumed/produced、Pending 或结果；HTTP 校验阶段和协议；布局仍沿用待验证的 ExchangePluginV1，不在本文另冻结 ABI |

处理计划必须声明角色，入口显式代理/透明捕获并不能代替角色定义：

- **Forward profile。** 满足普通 HTTP 转发规则，保留规范的 target 含义；Expect 走立即 final 或及时转发 head。不能配置“未知上游、等完整 body 才发 head”，却声称完全按普通 proxy 规则转发。[9110 §10.1.1](<https://www.rfc-editor.org/rfc/rfc9110.html#section-10.1.1>)的 proxy 分支有这个顺序要求。
- **具名 application-gateway profile。** 显式定义客户端请求如何对应新上游操作，例如完整正文决定服务分区。gateway 在客户端腿承担 origin 要求，可先本地 100 后有界收取内容，再构造上游请求；两腿承诺、失败与身份分别记录。必须有具体映射和结果语义，不能仅改名 gateway 就把同一透明转发变成任意新操作。[角色依据](<https://www.rfc-editor.org/rfc/rfc9110.html#section-3.7>)。未定义映射的组合在 prepare 报 role-incompatible；原完整正文选路能力保留在这个明确合同内。
- **Tunnel profile。** 成功 CONNECT 后交给相应 tunnel owner；不继续制造 HTTP body 事件，不把 tunnel bytes 当作已识别应用内容。

所有 profile 默认尊重 request/response 的 no-transform；特别是 response 指令约束**所有 intermediary**，gateway 名称不豁免。普通 proxy 不任意改 absolute-path/query。[9110 §7.7](<https://www.rfc-editor.org/rfc/rfc9110.html#section-7.7>)、[9111 §5.2.2.6](<https://www.rfc-editor.org/rfc/rfc9111.html#section-5.2.2.6>)。应用仍可定义独立资源/新表示的操作，但必须另有明确映射、来源与完整性说明，不能把违反原消息约束的转换宣传为透明合规转发。

## 3. D：HTTP 自有数据和解析不变量

| 语义对象 | 必要信息 | 不应混入 |
| --- | --- | --- |
| 请求 head | method、规范解析出的 target、版本、保序多值字段；original 与拟发送 head 分别可诊断 | 账号、认证成功、任意插件事实袋 |
| target 与上游映射 | scheme/authority（host、port，含 IPv6）、path/query；forward/reverse 映射与实际 dial target 分开 | 仅凭 Host 的字符串拆分；由 DNS/IP 代替原 authority |
| 内容视图 | request/response 方向、编码层、转换前/后观察点、offset、借用寿命/保留方法、credit | “原始 body”这样无法区分压缩前后或前序改写的名称 |
| 消息结束 | framing 已完成、实际 octets、独立 trailer section、完整/截断/因关闭结束标记 | TCP 关闭一律代表成功；末尾字段回写已发送 head |
| Attempt | 所选出口/通道、实际端点及验证依据、未发/部分已接受/请求已发完、响应进度、错误/未处理证据 | 业务是否提交、是否扣费 |
| Exchange 结果 | 本地响应/上游响应/交接/取消/协议失败，选定链 revision，各 Attempt 与已交付进度 | 单个 success 布尔值代表两腿和业务保存都成功 |

### 3.1 一次解析，按协议重新编码

1. H1 request-line、head 和 framing 由同一 parser 决定；handler 获得结构视图，不在各插件内独立寻找 `\r\n\r\n` 或选择 CL/TE。H1 absolute-form 采用 request-target authority 并重新生成 Host；origin-form 使用合法 Host/入口语境；CONNECT 使用 authority-form，`*` 只按合法方法处理。保留 bracketed IPv6、port 与原 path/query，不擅自多次 URL decode。[9112 §3.2.2](<https://www.rfc-editor.org/rfc/rfc9112.html#section-3.2.2>)。
2. H1 字段名与冒号间空白返回 400；D 对 request obs-fold 选择规范允许的拒绝路径。D 对 TE+CL 选择拒绝并关闭而非宽容转发；无 TE 的重复且相同 CL 可折为唯一值，不同/无效 CL 为不可恢复 framing error。[9112 §§5–6.3](<https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3>)。这必须在路由/发送之前执行；发现上游响应非法时，仅在最终响应未提交时可返回 502，否则中止既有响应。
3. HEAD、1xx、204、304 等无内容响应依语义结束，不能按 CL 偷读下一响应；CONNECT 2xx 后不按 CL/TE 取 body。普通请求无 TE/CL 则长度为零；chunked 到零块、合法 trailers 和结束分隔才结束。响应合法 close-delimited 是例外：EOF 可完成这种 framing，但不能证明业务内容未被中途截短，不复用该连接。[9112 §6.3](<https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3>)。
4. 先解释并去掉 Connection 列出的逐跳字段，再构造当前腿需要的逐跳信息；不是只硬编码删除一个 Connection 字段。保序多值并按字段语义合并，不能把 Set-Cookie 或任意认证字段统一逗号拼接。trailers 单独保有，不用于推翻早先路由、认证或 framing。[9110 §7.6.1](<https://www.rfc-editor.org/rfc/rfc9110.html#section-7.6.1>)、[§6.5](<https://www.rfc-editor.org/rfc/rfc9110.html#section-6.5>)。
5. H2 校验 lowercase field names、pseudo-header 的位置/数量/适用角色、必要的 method/scheme/path、authority；Host 与 authority 矛盾选择拒绝，不把 Host 当目标的另一来源。拒绝 Connection、Upgrade、Transfer-Encoding 等，TE 只允许 request 的 trailers。H2↔H1 转换重新编码，不把含 CR/LF 的值带入 H1；DATA 总长度与声明 CL 不符是 malformed stream。[9113 §§8.1–8.3](<https://www.rfc-editor.org/rfc/rfc9113.html#section-8.1.1>)。

### 3.2 变换可见性与完成条件

D：prepare 确定每个 handler 观察 transfer-decoded/content-coded 或 content-decoded 的哪一层，以及在前序变换之前或之后；不支持的编码明确不可用，不能按空正文调用依赖明文的业务。串行步骤中后一步默认看前一步明确输出，观察原始表示需额外有界 tap。handler 保留 slice 必须复制或持拥有型 buffer；Pending 不保留失效借用。

转换器只产生有界内容及必要语义变更，HTTP owner 维护 framing/长度、content-encoding、trailer、校验与 validator 处理；不能改字节后保留声称相同实体的旧完整性信息。Range、缓存 validator、签名或未知 content coding 组合未获专门合同前报告 transform-incompatible，而不是静默移除安全含义。Pass 不调用 body handler；Observe 丢样必须显式 best-effort；严格观测不得假完整。Transform 不得把已改写前缀接未处理后缀；BufferComplete 以 message end 为界且有内存/落盘上限，沿用[四模式合同](</home/vcup/projects/loimi/docs/plugin-design.md#L190>)。

## 4. D：正常执行、并发状态与连接池

### 4.1 正向流程：同一入站 H2 连接按 API key 选择两个出口

1. H2 connection owner 完成 head block 解码与语法校验；新 stream 在 HTTP admission 点创建 Exchange E1，固定已发布链 C7。stream E2 可同时进入，同连接的 HPACK/流控状态仍由该 connection owner 维护。
2. API-key handler 从请求字段取得实际输入，按其应用合同返回出口选择和可选 opaque binding；HTTP 不理解 key。另一 usage handler 打开该 Exchange 的增量观测状态，不要求两者共享业务身份。
3. HTTP 冻结拟发送 target/head，装配 connector 把应用选择与网络约束组合。E1 选择 A、E2 选择 B；从逻辑 authority 到解析候选 endpoint、proxy-hop、池内 peer 均须满足必需条件，不能因是复用连接跳过核验。
4. 池中兼容通道则创建对应 upstream stream；否则各自建连。E1、E2 可指向不同上游 H2 连接或 H1 连接。入站 stream number 不是上游 stream number，映射由 HTTP 持有。
5. 请求内容和响应内容可同时推进。对端提前响应时停止不再需要的发送，并按所用版本清理剩余请求内容；H1 要有界 drain 后才能安全读下一请求，否则关闭，H2 可按规范结束相应 stream，不误关 E2。
6. 1xx 与 final response 分别通知；body/trailers 完成或中断都通知 usage handler，其保存结果单独报告。E1 的 Attempt 错误不自动变成 E2 的错误。
7. E1 终结后退出 Pending/回调、释放 handler/buffer/lease；若 chain 更新为 C8，已接纳 E1/E2 仍用 C7，新 E3 用 C8。runtime publish 不触发这次选择。

### 4.2 状态不是单向一条枚举

request、response 与 Attempt 是并行维度，否则“等请求发完才读响应”会在早拒绝、Expect 或满窗口时死锁。

| 维度与迁移 | 触发/允许动作 | 可观察承诺及失败 |
| --- | --- | --- |
| head 收集中 → validated → admitted | 完整合法 head；admission 固定 ChainSnapshot | 非法请求不能先调用业务或拨号；排队但未接纳的 head 不算旧链工作 |
| request open → body streaming/buffering → message ended | credit、framing、trailers；BufferComplete 后才交全体视图 | 不足长度为 incomplete；EOF 不补齐；本地 final 后未收完内容也必须有清理策略 |
| route undecided → channel selected → bytes accepted | handler 结果、connector 校验、发送 | 未用通道可显式释放重选；已接受字节不可撤销，后续动作不能悄悄修改原 Attempt |
| response absent → informational* → final head → content/trailers ended | 上游或本地响应；response 可先于 request end | 100 不是 final；final head 一旦提交不能更改 status；后续仅合法 trailer/reset/关闭等 |
| Attempt active → completed / known-unprocessed / uncertain / failed-before-send | 发送/接收状态及协议证据 | 区分连接失败、REFUSED_STREAM、GOAWAY范围及已发送后失联；不靠“未见响应”推定未执行 |
| Exchange active → finishing → terminal | 双向协议状态、handoff 或取消 | 停新 step/pending，等待回调退出，再一次 finish/destroy；timeout 仅报告退出未完成 |
| HTTP → tunnel/升级 owner | 已验证成功响应，全部 head 待写与剩余字节精确交接 | handoff 失败不双 parser、不重发已交字节；成功后由新 owner 定义寿命 |

### 4.3 池与重试合同

D：池复用判定至少覆盖实际出口/链路选择、逻辑 origin 或显式 gateway mapping、实际 peer、TLS 验证名与配置版本、客户端证书/代理认证上下文、运输协议及网络约束有效性。业务账号不是运输身份，也不能只以目的 IP 为 key。H2 coalescing 只有在 authority、TLS 与所有隔离/网络条件均允许时才成立；初始 adapter 可选择不启用这一优化，但不能借此裁去普通连接复用能力。远端 DNS 使必需 IP 条件不可验证时拒绝或改用可验证路径。

重试是 HTTP owner 新建 Attempt，不重新选择 ChainSnapshot。它需同时满足：可重放 head/body、预算、动作仍合法、目的/出口约束复核，以及协议未处理证据或应用明确允许的幂等语义。普通 proxy 不自动重试非幂等请求；application-gateway 的业务重发须有自己的操作合同，不能把 header 叫作 idempotency-key 就假定源站支持。[9110 §9.2.2](<https://www.rfc-editor.org/rfc/rfc9110.html#section-9.2.2>)。H2 REFUSED_STREAM 或 GOAWAY last-stream 以上有“未处理”依据，仍需要可重放来源；普通断线或 RST 不能都当同类。[9113 §8.7](<https://www.rfc-editor.org/rfc/rfc9113.html#section-8.7>)。

### 4.4 完整正文、升级与预算

- **完整正文路由。** application-gateway 先验证 head、配额和模式；可立即 final 则不鼓励发送，否则按 origin 腿规则发送本地 100，或接收已自行发送的 body。到 framing/trailers end 后解析业务并选择上游。超限在尚未 final 时返回明确失败；本地 100 不保证上游接纳、账目提交或最终成功。不无限等待客户端或不存在的 upstream 100。
- **升级。** H1 Upgrade 只有协议成功点才移交通道、预读/待写及 leases；H2 不使用 H1 的 Upgrade 字段。CONNECT 2xx 前不是 tunnel；H1 CONNECT 关闭按 RFC 9110 §9.3.6 尝试转完关闭侧 outstanding 后关闭两侧。H2 CONNECT 只占一个 stream，END_STREAM 与对应 TCP FIN 映射，不能用 raw stream 的一般 half-close 合同覆盖该 profile。[CONNECT 语义](<https://www.rfc-editor.org/rfc/rfc9110.html#section-9.3.6>)、[H2 映射](<https://www.rfc-editor.org/rfc/rfc9113.html#section-8.5>)。扩展 CONNECT/H3 要另验专门规范，不因本节自动宣称支持。
- **预算。** 同时约束 head 字节/字段数、header 解压状态、并发 streams、单 Exchange 和总 pending、内存/临时磁盘、解压扩张、队列、重试、pool 与 drain 时间。保留控制/取消进展，不把全部 credit 交给一条 body；H1 pipelining 响应按请求顺序交付，等待队列有上限。数值要经容量测量决定，native 自行分配/阻塞不受这些合作预算强制限制。

## 5. D：接口级验收向量（全部未执行）

fixtures 通过与生产相同的 HTTP interface 注入字节/frames、connector、clock、store 与 handler adapter；记录发出的 head/body/frames、dial/reuse 调用、阶段事件及存活引用。原始 TLS 不在本表伪造明文；静态 handler 与真实签名动态 adapter 必须得到同一协议结果。

| ID / 输入 | 可观察预期输出 | 原验收关联 |
| --- | --- | --- |
| H01 reverse rules：exact `api.example`、wildcard `*.example`，组 `/api`、`/api/v1`；GET `/api/v1/u?q=1` | exact rule、最长组；StripPrefix 输出 `/u?q=1`；`/apix` 不命中 `/api`；GET `/api/v1?q=1` 的原 slash 规则返回 308、Location `/api/v1/?q=1` | L-GW-01 |
| H02 H1 absolute target `http://a.example/x`，Host `b.example`；另测 Host `[2001:db8::1]:8080` | first target/发送 Host 为 a.example；IPv6 host 不截断、port=8080；观察 connector 与记录中的规范 target 一致 | L-GW-01、M-10 |
| H03 H1 `Transfer-Encoding: chunked`+`Content-Length: 4`；或两个 CL=4/7；字段 `Host : x` | D profile 返回 400 并关闭；不拨号、不调用业务、不把尾部字节作为下一请求。相同 CL=4/4 可唯一化；H2 CL=4、DATA=3、END_STREAM 产生 stream protocol error | P5、P6 |
| H04 H1 CL=4 的 `test` 后连接保持打开；chunked 正文+trailers；HEAD response CL=99 | 前者立即 message end，不等 EOF；chunked 直到末块和 trailer 结束；HEAD 不等待 99 字节。CL=4 只收到3再断开则 incomplete | P5 |
| H05 `Connection: x-hop, keep-alive`、`X-Hop: secret` 由 H1 转 H2 | 去除列出的逐跳字段及 Connection；H2 不发送 Keep-Alive/Transfer-Encoding/Upgrade；trailer 不覆写已选 authority | P6、T-06 |
| H06 application-gateway BufferComplete，body fixture=8KiB、预算16KiB、Expect100，选路字段在末尾 | 先本地100、后message end，再一次选择并创建上游请求；Forward profile 的相同配置 prepare 拒绝。body=17KiB 时 typed limit error，不无限落盘、不假成功 | P5、P6 |
| H07 同入站H2 stream1/keyA→A、stream3/keyB→B；池只有A通道 | E1复用兼容A；E2新建B；两 Exchange/Attempt 映射独立。把池中peer约束改为不允许后不再复用；必要远端IP不可验证时明确拒绝 | M-03、M-10、P10 |
| H08 gzip JSON 跨chunk、转换长度变化；另响应带 no-transform | 处理器只在声明的表示点取得内容；输出长度/framing/校验一致，不拼接变换前后。no-transform 阻止内容转换并按声明执行观察或失败，不以gateway名称绕过 | P5、A-REQ-01 |
| H09 POST 已发送一部分后失联；另 H2 REFUSED_STREAM 且有完整重放源 | 前者 uncertain，不盲重试/假定未扣费；后者在预算与约束允许时新Attempt、同Exchange/链；没有重放源仍不得凭空重放 | P6、P7 |
| H10 local100后upstream返回最终403；另一例final200+部分body后handler失败 | first交付一个final403并清理剩余输入；second不得改成第二个500，仅按版本reset/关闭并报告已交付范围 | P6 |
| H11 H2 CONNECT stream5成功，stream7普通请求继续；split final header+首批tunnel DATA | 仅stream5交接，字节一次且按序；END_STREAM/FIN按profile，stream7不被误关。H1 CONNECT则按自己的关闭合同 | T-07、P6、N5 |
| H12 E1固定C7，发布C8；E2随后接纳，旧E1 Pending收到重复completion | E1所有Attempt仍C7、E2用C8；重复通知只清理资源、不再执行业务；真实回调退出前保留所有lease | M-06、P3、P4、P8 |
| H13 reverse配置store读取失败；另读取成功返回空规则 | first保留旧计划并报读取失败；second按显式空配置发布，route miss行为可见；不把两者当同一次成功reload | L-GW-01、管理部分失败 |
| H14 两条慢H2 body占满各自窗口，同时取消其一并发送其他stream head | 总预算不超限、取消及控制有进展，另一stream不因handler锁或无界预读永久饥饿；记录队列/RSS/延迟，不声称零开销 | P5、P9 |

## 6. U：待闭合项与决定的边界

- 以上是模型与候选 profile，不是选定全部 HTTP implementation。须核查 Pingora 0.9.0 parser/pool/retry 的真实公开 interface、默认值、H1/H2转换及升级，验证能否接入 Loimi connector 和动态 handler；通用缺陷修复上游。
- reverse-gateway 的 health_check 字段虽在配置中，本轮所读 `make_peer` 未消费它；不能把字段存在当作健康选择已完成，也不删除能力，继续追其调用链。其他 reverse-proxy leaf、缓存/Range/validator、HTTP/1.0、H3、扩展 CONNECT/WebSocket、压缩算法与异常响应矩阵仍需独立核查。
- 普通转发、应用映射及 TLS 接管的组合须逐 profile 验证。完整正文路由和任意内容转换是保留目标，但不能靠替换角色名称消除标准约束或端到端完整性。
- 新增的严格拒绝、配置失败保留旧计划和 target 校验是有意设计选择，不是与当前 Landscape 等义的重述。必须记录差分、错误契约和上游归属，不能以“修复”之名默默改变参考功能。
- 构建/执行、签名动态库、并发取消、内存存活、性能、部署冲突和端到端 TLS 均未验证。此研究不替代[完整能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)与[总验收](</home/vcup/projects/loimi/docs/acceptance.md>)。
