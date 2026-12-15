# AnyTLS UDP over TCP v2

[官方协议](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/docs/protocol.md#L179)指定 sing-box UoT v2。[官方客户端](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/client/inbound.go#L60-L74)调用 RequestDestination(2)，IsConnect 取 Go 零值 false，使用 NewLazyConn。[依赖版本](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/go.mod#L7)锁定 sing v0.5.1。

## 建流顺序

1. 复用 [AnyTLS 会话](anytls.md)，新流的首个目标为域名 `sp.v2.udp-over-tcp.arpa`、端口 0。[伪目标定义](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/protocol.go#L12-L34)还列有 v1 的不同名称，官方客户端明确选择 v2。
2. 在该流中先写 UoT 请求，可与首包合并。请求为一字节 IsConnect，随后是 SOCKS 格式目标和大端 u16 端口。IPv4、IPv6、域名类型分别为 01、04、03。见[请求编解码](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/protocol.go#L36-L72)和[地址映射](https://github.com/SagerNet/sing/blob/v0.5.1/common/metadata/socksaddr.go#L3-L7)。
3. [服务端分派](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/server/inbound_tcp.go#L69-L79)后，[出站处理](https://github.com/anytls/anytls-go/blob/fd6167acd6d73b9fa3e607659951847fbc9e6c50/cmd/server/outbound_tcp.go#L32-L52)先读请求，创建 UDP 套接字，才通知握手成功并双向转发。若客户端等 SYNACK 才发 UoT 请求，双方会互等。

## 双向数据报

[逐包编解码](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/conn.go#L48-L144)中，IsConnect=false 时每包携带地址、端口、负载长度和负载。地址类型 IPv4、IPv6、域名分别为 00、01、02，见[逐包地址映射](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/protocol.go#L19-L23)。域名前置一字节长度。端口和负载长度均为大端 u16，长度只统计负载。见[地址序列化](https://github.com/SagerNet/sing/blob/v0.5.1/common/metadata/serializer.go#L65-L125)和[域名长度](https://github.com/SagerNet/sing/blob/v0.5.1/common/metadata/serializer.go#L198-L221)。

IsConnect=true 时收发双方省略逐包地址和端口，只保留长度和负载。[sing 的固定目的拨号](https://github.com/SagerNet/sing/blob/v0.5.1/common/uot/client.go#L50-L76)采用此模式。线上的回复不含来源，无法在接收侧核对实际源地址。需要核对来源时应选 false 模式。在字节流中按声明长度读满一包，处理跨 PSH 分片及多包合并，截断时终止该流。

## 合成验证

已执行以下 Python 3 断言，验证伪目标、IPv4 与 IPv6 逐包编码及固定目的模式。未运行官方服务端互通测试。

```python
from ipaddress import ip_address
from struct import pack
magic = b"sp.v2.udp-over-tcp.arpa"
target = bytes([3,len(magic)]) + magic + bytes(2)
assert target.hex() == "031773702e76322e7564702d6f7665722d7463702e617270610000"
addr = ip_address("192.0.2.1").packed + pack(">H", 53)
req = b"\x00\x01" + addr
assert req.hex() == "0001c00002010035"
body = pack(">H", 3) + b"abc"
assert (b"\x00" + addr + body).hex() == "00c000020100350003616263"
v6 = ip_address("2001:db8::1").packed + pack(">H",443)
assert (b"\x01" + v6 + body).hex() == "0120010db800000000000000000000000101bb0003616263"
assert (b"\x01\x01" + addr + body).hex() == "0101c000020100350003616263"
```
