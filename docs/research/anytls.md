# AnyTLS TCP 协议核查

核查 [anytls-go 固定版本](https://github.com/anytls/anytls-go/tree/fd6167acd6d73b9fa3e607659951847fbc9e6c50) 的协议文档和七个 Go 文件。八个 Git blob 的 SHA-1 均匹配提交树。已执行合成向量，未运行官方服务器或访问订阅。

## 建立会话

TLS 验证成功后，立即一次写入密码的 SHA-256 原始 32 字节、填充长度 u16 大端和填充字节。默认填充 30 个零。服务端只读一次认证块，失败可能断开或转给 HTTP 服务。认证没有单独成功响应。见[规范](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L5-L23)、[客户端写入](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/client/myclient.go#L51-L61)、[服务端读取](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/server/inbound_tcp.go#L33-L55)。

帧头包含命令 u8、流 ID u32 大端、正文长度 u16 大端，共 7 字节。首个会话写入应包含 Settings(4, ID 0)、SYN(1, ID 1)、PSH(2, ID 1, 目标地址)。流 ID 在会话内单调递增。地址采用 [SOCKS 地址格式](https://www.rfc-editor.org/rfc/rfc1928#section-5)，地址类型后跟地址与大端端口。后续 PSH 携带业务数据。见[帧定义](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/frame.go#L7-L46)、[首写与目标地址](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L148-L177)、[服务端解析](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/server/inbound_tcp.go#L69-L74)。

Settings 为 UTF-8 的 key=value 行，以 LF 分隔，发送 v=2、client=真实软件名称及版本、padding-md5=当前策略原始字节的 MD5 小写十六进制。[默认策略](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/padding/padding.go#L17-L25)摘要为 75cff2ad89aadf5e257059ee571ebe11。收到 UpdatePaddingScheme(6) 后后续会话使用新策略。Waste(0) 正文读完丢弃。分包和填充见[策略规则](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L111-L155)和[设置写入](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/session.go#L87-L96)。

## 状态转换

- [服务端](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L193-L199)要求先收到 Settings。v2 返回 ServerSettings(10, ID 0, v=2)。没有收到版本通告时按 v1 处理，不能在发送目标地址前等待确认。见[版本兼容](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L226-L245)。
- [SYNACK](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L60-L66) 命令 7 与流 ID 对应，空正文表示建流成功，有正文表示错误并关闭该流。服务端可以提前确认，实际业务健康仍需回包。[官方服务端](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/server/outbound_tcp.go#L18-L26)在出站拨号后上报。[官方客户端](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/session.go#L137-L159)只对已知 v2 且 ID 至少为 2 的流设置 3 秒确认期限。
- HeartRequest(8) 以同一 ID 回 HeartResponse(9)。Alert(5) 读完并关闭会话，建议日志限制长度和清除控制字符。见[控制帧处理](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/session.go#L307-L355)。
- 本地流结束发送 FIN(3)。收到 FIN 后仅关闭对应流，无须回送 FIN。会话结束时无须逐流发 FIN。见[关闭语义](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L72-L77)、[本地关闭](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/stream.go#L62-L92)、[远端关闭](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/proxy/session/session.go#L251-L260)。
- [规范要求复用](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L157-L173)。优先取序号最大的空闲会话，健康流结束后归池，定时清理超龄空闲项。[服务器可拒绝不完整实现](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L193-L197)。建议按节点、认证身份和出口隔离池。单流独立连接只适合编码验证。

## 可复验向量

Python 3 使用合成密码 abc、目标 192.0.2.1 的 443 端口。下列值验证明文字段编码，实际网络传输由 TLS 保护。

```python
from hashlib import sha256
from struct import pack
def frame(cmd, sid, data=b""):
    return pack(">BIH", cmd, sid, len(data)) + data
auth = sha256(b"abc").digest() + pack(">H", 30) + bytes(30)
assert len(auth) == 64 and auth[:4].hex() == "ba7816bf"
assert frame(1, 1).hex() == "01000000010000"
assert frame(2, 1, bytes.fromhex("01c000020101bb")).hex() == "0200000001000701c000020101bb"
assert frame(10, 0, b"v=2").hex() == "0a000000000003763d32"
assert frame(7, 1).hex() == "07000000010000"
assert frame(7, 1, b"no").hex() == "070000000100026e6f"
assert frame(3, 1).hex() == "03000000010000"
```

建议另用独立服务端验证流 ID 递增、第二次复用、错误 SYNACK、跨读分片、服务端主动 FIN、v1 无确认、策略更新和认证失败。上述场景尚未实测。
