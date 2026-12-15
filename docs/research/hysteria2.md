# Hysteria 2 协议与 Rust 接入评估

[官方协议](https://v2.hysteria.network/docs/developers/Protocol/) 从 2.0.0 起适用，内部称 v4。对照 [Go 客户端](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/client/client.go) 与 [服务端](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/server/server.go) 固定提交 503144aae7d52c82f4ae5e765b9c9a36bfdc9523。本次核查覆盖源码、注册表约束与两组离线编码，尚未编译候选库或运行服务端。

## 认证和转发

1. 先建立支持 [DATAGRAM](https://www.rfc-editor.org/rfc/rfc9221) 的 QUIC 连接，协商 HTTP/3。向固定 authority hysteria 发 POST /auth，Hysteria-Auth 携带凭据，Hysteria-CC-RX 表示接收字节率，客户端填 0 表示未知。Hysteria-Padding 可选。仅状态码 233 表示通过，其他状态必须断开，包括 200 和重定向。Hysteria-UDP 决定 UDP 能力。服务端接收率为 auto 时必须用拥塞控制，为 0 表示不限速。见[认证字段](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/internal/protocol/http.go)和[官方协议](https://v2.hysteria.network/docs/developers/Protocol/)。
2. TCP 每个目标独占双向 QUIC 流。按 [QUIC varint](https://www.rfc-editor.org/rfc/rfc9000#section-16) 发送 0x401、地址长度、host:port 字节、填充长度、填充。响应为单字节状态、消息长度、消息、填充长度、填充。完整读取后仅状态 0 允许转发，错误时关闭流。官方 [Go 编解码器](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/internal/protocol/proxy.go) 限制非空地址至 2048 字节、消息至 2048、填充至 4096。
3. UDP 使用原生 QUIC DATAGRAM。字段依次为大端会话号 u32、包号 u16、片号 u8、片数 u8、地址长度 varint、地址和剩余负载。每个 UDP 会话独立编号，无显式关闭帧。未分片时片数为 1。超限可丢弃或分片，分片从 0 开始，同包共享包号，必须收齐再投递。见[官方分片规则](https://v2.hysteria.network/docs/developers/Protocol/)和[实现](https://github.com/apernet/hysteria/blob/503144aae7d52c82f4ae5e765b9c9a36bfdc9523/core/internal/protocol/proxy.go)。

## Loimi 接入建议

- 以真实代理节点的 TLS 身份验证证书链和主机名，认证 authority 单独设置。禁用认证的 0-RTT，避免重放。认证头和服务端回显都不进入日志。拒绝未实现的跳端口、混淆和证书策略。参见 [QUIC TLS](https://www.rfc-editor.org/rfc/rfc9001#section-9.2)。
- 复用前核验网卡、源地址、节点身份和凭据。UDP 同时检查协商能力、会话号和目标地址。限制并发重组数、总字节和存活时间。丢弃越界及冲突片，禁止将残片作为完整回复。
- 首个互通测试应覆盖证书错误、错误凭据返回 200、服务端禁用 UDP、多流共享连接、IPv6 地址、反序分片和丢片，以及设备失去地址时禁止回退。

## Rust 库选择

工作区 [Cargo.lock](../../Cargo.lock) 锁定 Quinn 0.11.12、rustls 0.23.49、Tokio 1.54.1、HTTP 1.6.0 和 bytes 1.12.2。[核心清单](../../crates/loimi-core/Cargo.toml) 使用 ring。下表仅判断依赖版本范围，尚未确认客户端能否接受外部 UDP 套接字。

| 候选与注册表依据 | 兼容性与待验证点 |
|---|---|
| [rsteria2 0.1.1](https://index.crates.io/rs/te/rsteria2) | Quinn 0.11 与 rustls 0.23 显式关闭默认特性并选 ring，Tokio 1。优先验证出口绑定、证书接口与 DATAGRAM 分片。 |
| [hysteria2 0.1.6](https://index.crates.io/hy/st/hysteria2) | Quinn ^0.11.9、rustls ^0.23.32 和 Tokio 1 均落在可兼容范围。启用默认特性，需核对合并后的密码提供方。 |
| [wind-hysteria2 0.3.1](https://index.crates.io/wi/nd/wind-hysteria2) | 依赖 wind-core、wind-quic 和 quinn-congestions，接入还需评估额外框架。 |
| [Quinn Endpoint](https://docs.rs/quinn/0.11.12/quinn/struct.Endpoint.html#method.new) 配合 [h3-quinn](https://index.crates.io/h3/-q/h3-quinn) | Endpoint::new 可传已绑定的标准 UDP 套接字。若封装库缺少该能力，可自行管理认证和协议帧。h3-quinn 0.0.12 要求 h3 ^0.0.9，前两款库采用 0.0.10 和 h3 ^0.0.8，不宜混用两组接口。 |

## 离线检查

已执行以下 Python 3 断言，覆盖单个 TCP 请求与未分片 UDP 数据报。

```python
from struct import pack, unpack
a = b"192.0.2.1:53"
req = pack(">HB", 0x4000 | 0x401, len(a)) + a + bytes(1)
assert req.hex() == "44010c3139322e302e322e313a353300"
msg = pack(">IHBBB", 1, 2, 0, 1, len(a)) + a + b"hi"
assert msg.hex() == "00000001000200010c3139322e302e322e313a35336869"
assert unpack(">IHBBB", msg[:9]) == (1, 2, 0, 1, 12)
print("ok")
```
