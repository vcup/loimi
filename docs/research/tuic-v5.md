# TUIC v5 认证、建流与互通边界

[固定规范](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md) 使用版本字节 `05` 和大端整数。[维护者说明](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/README.md) 当前仓库只发布协议。此处核对了规范、独立实现和本地 Quinn 源码，并执行下方 Python 向量。没有运行 TUIC 服务端，未取得官方互通或官方测试向量。

## QUIC 上的命令

- [认证](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md#authentication) 在客户端单向流写 `05 00 || UUID[16] || TOKEN[32]`。当前 TLS 会话的 exporter 以 UUID 原始 16 字节为 label、密码原始字节为 context，输出 32 字节。[Mihomo GenToken](https://github.com/MetaCubeX/mihomo/blob/8800161758a6203680a83c4ed96c96b17e48576a/transport/tuic/v5/protocol.go) 也这样传参。每条新连接重新导出。客户端可并发发命令，服务端在认证前只接收头并暂停转发。建议首版完成 TLS 1.3 握手并验证服务端证书后再导出，关闭 TLS 早期数据。

- [TCP](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md#tcp-relaying) 每个目标打开双向流，写 `05 01 || ADDR` 后即可写载荷，反向流直接读业务字节。[命令没有标准回执](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md#error-handling)，写头成功不能证明认证或目标连接成功。发送端半关闭后应继续接收。

- [地址](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md#address) 用 `01` 加四字节 IPv4、`02` 加十六字节 IPv6 或 `00` 加一字节域名长度和域名字节，随后是两字节端口。UDP 非首片用单字节 `ff` 省略地址与端口。

- [UDP](https://github.com/tuic-protocol/tuic/blob/8e118f242f24a17a9f487dc344cc50d7e63e557e/SPEC.md#udp-relaying) 首个 Packet 建立关联。命令为 `05 02 || ASSOC_ID:u16 || PKT_ID:u16 || FRAG_TOTAL:u8 || FRAG_ID:u8 || SIZE:u16 || ADDR || DATA`。客户端在每条连接内分配关联号，同一关联复用服务端 UDP socket。发送方向地址为目标，接收方向为来源。native 模式用 QUIC DATAGRAM，quic 模式用单向流，服务端沿用关联首包的模式。单向流 `05 03 || ASSOC_ID` 释放关联。活动期间周期性发 DATAGRAM `05 04` 保活。

- [独立实现的分片](https://github.com/MetaCubeX/mihomo/blob/8800161758a6203680a83c4ed96c96b17e48576a/transport/tuic/v5/frag.go) 从 0 编号，SIZE 为本片载荷长度。建议按连接、关联号和包号隔离重组，检查首片地址、重复片、长度和分片总数，限制总字节数和等待时间。固定目的地接口应检查回包来源，避免将 full-cone 的其他来源交给当前流。

## Loimi 接入建议

[锁文件](../../Cargo.lock) 已有 Quinn 0.11.12 和 quinn-proto 0.11.19。审查时 `cargo tree --offline -p loimi-core -i quinn --locked` 没有活动依赖路径。[核心清单](../../crates/loimi-core/Cargo.toml) 使用 Tokio 和 rustls ring。建议显式依赖 Quinn 并选择 [runtime-tokio、rustls-ring](https://docs.rs/crate/quinn/0.11.12/features)，先验证离线构建。用 [Endpoint::new](https://docs.rs/quinn/0.11.12/quinn/struct.Endpoint.html#method.new) 接受本地策略已绑定的 UDP socket，按出口、节点凭据和 TLS 配置隔离连接。ALPN 按服务端配置，规范未固定具体值。

[Connection](https://docs.rs/quinn/0.11.12/quinn/struct.Connection.html) 提供 `export_keying_material(&mut token, &uuid, password)`、`open_uni`、`open_bi`、`accept_uni` 和 `read_datagram`。native 模式先查 `max_datagram_size()` 并扣除每片头长，缺失时显式报不支持。每条连接统一分派接收数据，避免并发关联争抢回包。

## 可复算向量

按 [RFC 8446 §7.5](https://www.rfc-editor.org/rfc/rfc8446#section-7.5) 和 [§7.1](https://www.rfc-editor.org/rfc/rfc8446#section-7.1) 固定 SHA-256 和合成 exporter master secret `00..1f`。每次只扩展一个 32 字节块。实际握手由 TLS 库选择哈希并导出。脚本依次打印认证、TCP 和未分片 UDP，目标 `192.0.2.1:443`。

```python
from hashlib import sha256
import hmac, struct
def expand(key, label, ctx):
    label = b"tls13 " + label
    info = struct.pack("!HB", 32, len(label)) + label + bytes([len(ctx)]) + ctx
    return hmac.digest(key, info + b"\x01", "sha256")
uid = bytes(range(16))
key = expand(bytes(range(32)), uid, sha256(b"").digest())
tok = expand(key, b"exporter", sha256(b"test").digest())
addr = bytes([1,192,0,2,1]) + struct.pack("!H",443)
print((bytes([5,0])+uid+tok).hex())
print((bytes([5,1])+addr).hex())
print((struct.pack("!BBHHBBH",5,2,0x1234,7,1,0,3)+addr+b"abc").hex())
```

```text
0500000102030405060708090a0b0c0d0e0fe8e6cf58769fc49d99549199a3ce46c4d2ae9a59b592c42f35959edc9900be28
050101c000020101bb
0502123400070100000301c000020101bb616263
```

## 待验证

独立服务端回环应记录版本、证书信任和 ALPN，验证错误密码不能到达目标、双栈 TCP 双向传输与半关闭、两种 UDP 模式并发关联、分片乱序和撤销。记录目标实际收到的载荷，分别报告本地写入和目标送达。
