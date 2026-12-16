# 代理协议线格式核验

核验基线 `7b8a462`。以正式 RFC、协议作者的说明和版本化参考实现为依据。客户端实现只对实际支持的组合给出结论。通过某一组回环测试不能证明协议全部符合。

## HTTP CONNECT

[RFC 9110 §9.3.6](https://www.rfc-editor.org/rfc/rfc9110.html#section-9.3.6) 规定任意 2xx 的响应头结束后立即切换到隧道。[RFC 9112 §9.2](https://www.rfc-editor.org/rfc/rfc9112.html#section-9.2) 说明同一请求可以在最终响应前收到多次信息响应。

[握手实现](../../crates/loimi-core/src/proxy/transport.rs)使用目标主机和端口构造 CONNECT，按字节读取到头部边界。基线把第一组 1xx 当拒绝。`c0ba0d8` 修正后，103、100、204 或 299 串联时保留后续隧道字节，407 与非请求的 101 不建立隧道。多组响应头合用 16 KiB 限额。新增两项 Rust 测试，其中 204 用例已先在基线复现失败。该测试使用内存双工流，不代表实际外部代理覆盖。

## SOCKS5

- [RFC 1928 §3](https://www.rfc-editor.org/rfc/rfc1928.html#section-3) 明确要求支持 GSSAPI。当前客户端只提供方法 00 或 02，未实现 GSSAPI，不宣称完整符合。
- [RFC 1929 §2](https://www.rfc-editor.org/rfc/rfc1929.html#section-2) 的用户名和密码各为 1–255 字节。节点检查按 UTF-8 字节长度约束，子协商使用 01 版本，仅接受 01 00 成功响应。
- [RFC 1928 §§4–7](https://www.rfc-editor.org/rfc/rfc1928.html#section-7) 规定 UDP ASSOCIATE、关联生命周期与可选分片。Loimi 在发起关联时尚不知道本地 UDP 地址，使用全零地址和端口，持有控制 TCP 连接，拒绝非零 FRAG。数据报按原始 IP 目标和端口完全匹配，未提供域名型 UDP 目标。

## QUIC Initial

[RFC 9001 附录 A.2](https://www.rfc-editor.org/rfc/rfc9001.html#section-a.2) 和 [RFC 9369 附录 A.2](https://www.rfc-editor.org/rfc/rfc9369.html#section-a.2) 均提供完整的受保护客户端 Initial。直接取原文的十六进制报文，每份 1200 字节，不用产品加密函数生成期望输入。

[解析测试](../../crates/loimi-core/src/proxy/quic.rs)分别从 [v1](../../crates/loimi-core/src/proxy/vectors/rfc9001-a2.hex) 和 [v2](../../crates/loimi-core/src/proxy/vectors/rfc9369-a2.hex) 提取 `example.com`。各自翻转末字节后不再返回域名。该结果只证明这两份 Initial 的解保护、解密和 ClientHello 提取路径，不涵盖 QUIC 全状态机、重传或 ECH。

## WebSocket

[RFC 6455 §§5.1–5.5](https://www.rfc-editor.org/rfc/rfc6455.html#section-5.1) 规定客户端掩码、分片与控制帧。新增[原始帧测试](../../crates/loimi-core/src/proxy/websocket.rs)在升级后绕过服务端帧编解码器。检查客户端二进制数据和 Pong 均带掩码，解除掩码后分别为 `abc` 和 `xyz`。服务端在 `he` 与 `llo` 之间插入 Ping，收到相同载荷的 Pong 后才继续发送。客户端正确交付 `hello`。未验证掩码随机源统计性质。

## Hysteria 2

[作者协议 UDP](https://github.com/apernet/hysteria/blob/master/PROTOCOL.md#udp) 规定未分片包的 Fragment Count 必须是 1，此时 “the values of Packet ID and Fragment ID are irrelevant”。基线先判断分片编号越界，且用单包的包编号删除重组状态。两项测试先复现失败，再修改[重组逻辑](../../crates/loimi-core/src/proxy/hy_udp.rs)，现在忽略单包两个编号，仍拒绝分片总数零。12 项常规测试和官方 Go 服务端 TCP/UDP 回环通过。异常编号与碰撞用例来自人工构造，并非官方服务端产生。

[认证](../../crates/loimi-core/src/proxy/hy_auth.rs)只接受 HTTP 状态 233，符合作者的认证条件。

## gRPC 与多路会话

- [gRPC HTTP/2 规范](https://github.com/grpc/grpc/blob/master/doc/PROTOCOL-HTTP2.md) 要求即使成功也发送终止状态。Loimi 的[单流实现](../../crates/loimi-core/src/proxy/grpc.rs)检查 HTTP 200、gRPC 类型和 `grpc-status: 0`，拒绝缺失及错误状态。限定无压缩 protobuf 隧道，不提供通用 RPC 客户端的错误详情合成。
- [TUIC v5](https://github.com/tuic-protocol/tuic/blob/master/SPEC.md) 要求 TOKEN 使用 TLS 导出器，UUID 为标签，原始密码为上下文。[认证实现](../../crates/loimi-core/src/proxy/tuic.rs)对应参数一致，结果 32 字节。
- [AnyTLS v2](https://github.com/anytls/anytls-go/blob/main/docs/protocol.md) 的首包认证、七字节帧头和 Settings 见[帧编码](../../crates/loimi-core/src/proxy/any_frame.rs)。[会话](../../crates/loimi-core/src/proxy/any_session.rs)收到空 SYNACK 确认流，带错误正文时移除对应流。收到 Alert 结束会话，不直接打印服务器提供的正文，属于明确的日志差异。

## Shadowsocks、Trojan、VMess

- [Shadowsocks AEAD](https://shadowsocks.org/doc/aead.html) 指定载荷长度为两字节大端，最大 `0x3fff`。Loimi 通过 shadowsocks 库执行分块，不能仅由上层封装判定该上限完整符合。
- [SIP022 §3.1](https://shadowsocks.org/doc/sip022.html) 要求无初始载荷时必须有非零随机填充。[首包封装](../../crates/loimi-core/src/proxy/ss.rs)在内存中构建并检查长度，填充范围 1–900，至多尝试八次，合并写出。回环使用同一库，尚不足以证明与其他实现的全部组合互通。
- [Trojan 官方协议](https://trojan-gfw.github.io/trojan/protocol) 定义 TLS 后的 56 字节 SHA224 十六进制认证串、CRLF、请求和 CRLF。[TCP](../../crates/loimi-core/src/proxy/vless.rs)使用 01，[UDP](../../crates/loimi-core/src/proxy/remote_datagram.rs)使用 03，数据包按地址、网络字节序端口、长度、CRLF 和载荷编码。核验范围为 IP 型目标。
- [V2Fly VMess](https://www.v2fly.org/en_US/developer/protocols/vmess.html) 限定全局填充依赖长度掩码和 AEAD。[分块实现](../../crates/loimi-core/src/proxy/vm_body.rs)先取填充长度模 64，再取长度掩码。[VMess 互通](../../crates/loimi-core/src/proxy/vm_interop.rs)使用 V2Fly v5.57.2 核心，覆盖 AES-GCM 和 ChaCha20-Poly1305 的未掩码、掩码与填充模式。每项分别从 IPv4 和 IPv6 回环节点访问两族 TCP、UDP 目标；验证监听套接字归属参考进程。VMess 和 AnyTLS 在小包及含零字节的报文之后，每个目标另校验 32 个 1232 字节 UDP 往返，AnyTLS 两族并发请求、逆序回复。这是回环数据完整性证据，不是外网路径 MTU 验收。

## WebSocket 顾问复核

[RFC 6455 §4.1](https://www.rfc-editor.org/rfc/rfc6455.html#section-4.1) 要求 `Connection` 包含 Upgrade 令牌。基线依赖按整值比较，拒绝 `keep-alive, Upgrade`。新增测试先复现失败，改为复用库的请求生成、响应解析和摘要计算，按令牌验证。错误令牌、重复 Accept、未协商扩展和子协议均有拒绝测试。

[§5.5.1](https://www.rfc-editor.org/rfc/rfc6455.html#section-5.5.1) 要求未主动关闭的一端回复 Close。只读隧道先前在关闭帧写出前报告 EOF，原始对端读到 UnexpectedEof。现等待冲刷后再报告 EOF，验证返回带掩码的 1000 关闭码。

[Xray HTTPUpgrade](https://xtls.github.io/en/config/transports/httpupgrade.html) 使用 HTTP/1.1 升级后的裸流，不适用 WebSocket 后续帧规则。gRPC 的 Trailers-Only 错误立即结束隧道是预期行为，不视为成功。未执行 h2spec 或第三方 Xray 传输矩阵。

## VMess、VLESS 和 Trojan 顾问复核

- [V2Fly KDF 官方测试](https://github.com/v2fly/v2ray-core/blob/master/proxy/vmess/aead/kdf_test.go)的三段路径已加入[本地已知答案测试](../../crates/loimi-core/src/proxy/vm_header.rs)，32 字节派生结果逐字节一致。VMess 仅检查 AEAD 子集，不声称支持旧认证、动态端口或实验认证长度。
- [VLESS 文档](https://xtls.github.io/en/development/protocols/vless.html) 与 [Xray 编码实现](https://github.com/XTLS/Xray-core/blob/ea4ba94/proxy/vless/encoding/encoding.go) 对版本号的描述存在差异。以已部署实现的版本 0 为互通目标。只接受标准 UUID，不支持短字符串映射、Vision、Mux 或 XUDP。
- 不采纳直接放宽 Trojan UDP 回复源地址的建议。[透明转发](../../crates/loimi-core/src/proxy/runtime.rs)使用固定目标地址回送，只接收长度和载荷，不能表示源地址改变。允许任意源会把其他来源错标为原目标。官方协议的地址字段并不要求这种限制，这是网关自己的兼容边界。VLESS 和 Trojan 暂无外部服务端矩阵证据。

## 多路与 QUIC 出口顾问复核

- [sing UoT v2](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/protocol.go) 为专有协议。[实现](../../crates/loimi-core/src/proxy/any_udp.rs)使用 `sp.v2.udp-over-tcp.arpa:0` 和逐包地址模式，丢弃与固定目标不符的回包。AnyTLS 只接受有界的远端填充策略，过大或非法的策略不生效。
- TUIC 仅验证 v5、`h3`、原生 UDP 和数值 IP 目标，不把这些产品限制说成协议强制要求。
- [Hysteria Go 解析器](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/internal/protocol/proxy.go)要求地址后至少一字节。实测 IPv4、IPv6 空数据报在 250 ms 内均未交付，随后同一会话的正常包和 2000 字节包双向成功。这是参考实现限制，不能据此推断所有服务端都会拒绝。
- 已显式执行 11 项默认忽略测试，包含 anytls-go、sing-quic TUIC、Hysteria Go 和 V2Fly 六组 VMess 回环，另有两项隔离网络测试。未验证其他 TUIC ALPN、固定速率或未来版本 AnyTLS。

## HTTP 与 SOCKS 顾问复核

- [RFC 7617 §2](https://www.rfc-editor.org/rfc/rfc7617.html#section-2) 禁止 Basic 用户名和密码中的 ASCII 控制字符。基线校验只检查长度和用户名冒号，测试复现后已对 HTTP 和 HTTPS 拒绝 CTL，密码中的冒号仍允许。
- [RFC 9112 §3.2.3](https://www.rfc-editor.org/rfc/rfc9112.html#section-3.2.3) 的 IPv6 authority-form 已逐字节测试。成功响应同时携带 Content-Length、Transfer-Encoding 时仍直接交付首个隧道字节。SOCKS5 UDP 测试加入非零 FRAG，确认丢弃后仍可接收下一正常包。
- [SOCKS4a 原始说明](https://www.openssh.org/txt/socks4a.protocol)旨在让代理解析目标名。Loimi 仅在 4a 名称字段发送原始 IPv4 数字字符串，不具备远端域名解析能力。不能直接用被动观察的 Host 或 SNI 替换原目标。

## QUIC 与 TLS 顾问复核

[RFC 9000 §§12.2、19.3](https://www.rfc-editor.org/rfc/rfc9000.html#section-19.3) 的合并 Initial、ACK 与 ACK_ECN 已补测试。缺失字段、区间下溢不产生提示。[RFC 6066 §3](https://www.rfc-editor.org/rfc/rfc6066.html#section-3) 的 HostName 不允许 IP 字面量或末尾点。三项测试均在修复前失败，修复后与官方向量、跨包客机一起通过。

这是有界的被动提示提取：单个数据报最多检查四个连续 Initial，不跨 DCID 拼接，不重建截断包号，不跟踪 Retry 或 HRR。无法区分真实 ECH 与 GREASE 时均不采信外层 SNI，见 [RFC 9849](https://www.rfc-editor.org/rfc/rfc9849.html)。未验证真实 ECH 浏览器。

## Shadowsocks 顾问复核

[SIP022 §§3.2.2、3.2.4](https://shadowsocks.org/doc/sip022.html) 描述从零开始的客户端包计数和头部校验后的滑动窗口。基线首包解码为 1，改为 0 后断言前两包为 0、1。固定目标关联曾先处理其他来源的报文，再检查地址，导致合法包超时。将地址检查前移后，[回环测试](../../crates/loimi-core/src/proxy/ss2022_tests.rs)在 AES-128、AES-256 和 ChaCha20 三种配置均通过。地址一致性是本地固定目标约束，不是 SIP022 对所有 UDP 实现的通用要求。

[SIP003](https://shadowsocks.org/doc/sip003.html) 只定义 TCP 插件转发。HTTP obfs 不处理 UDP，UDP 仍走 Shadowsocks 自身的加密数据报。未验证 [SIP023](https://shadowsocks.org/doc/sip023.html) 多用户扩展、超过八个服务器会话的轮换或第三方 simple-obfs 服务端。

## 核验结果与复现边界

六位顾问各自分派两位同模型复核员，均为 DeepSeek Flash。起点 `7b8a462`，协议变更截至 `11eafab`，其后 `8433246` 统一 DNS 别名判定。`cargo test --offline --locked --workspace` 与严格 Clippy 通过，核心库 404 项常规测试通过。11 项需额外环境的测试已在协议变更完成后独立运行通过。

独立服务端所需环境变量为 `LOIMI_ANYTLS_SERVER`、`LOIMI_HY_SERVER`、`LOIMI_TUIC_SERVER` 和 `LOIMI_VMESS_SERVER`，将四个变量设为各自服务端的绝对路径，运行 `cargo test --offline --locked -p loimi-core --lib -- --ignored --test-threads=1 proxy::`。必须保留 `proxy::` 过滤条件，另两项隔离网络测试不属于回环互通。自建回环、官方向量、第三方服务端与透明转发客机是不同等级的证据。未验证的组合不能从相邻协议的成功推断。

## 追加核验

[RFC 1928 §7](https://www.rfc-editor.org/rfc/rfc1928.html#section-7) 的 UDP 报头没有关联编号。强制复用相同的网关和中继端口时，旧关联迟到包曾被新关联接收。`80e78bc` 为关闭后的端点组合保留 60 秒保护期，最多尝试 8 次分配。保护期是网关策略，进程重启及超期不提供此保证。受限端口耗尽后控制连接关闭，端口恢复后新流正常收发。

`3866154` 补齐 IPv6 字面量的 HTTP authority 方括号。`7913b35` 为 TUIC TCP 增加应用心跳，为 Hysteria 2 启用 QUIC 保活。实际间隔 10 秒、对端超时 30 秒的回环测试中，空闲 33 秒后 TUIC TCP、Hysteria TCP 和 UDP 均可收发。
