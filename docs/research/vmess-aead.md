# VMess AEAD 请求与响应头

依据 [V2Fly 协议](https://www.v2fly.org/developer/protocols/vmess.html) 和 [v2ray-core 固定版本](https://github.com/v2fly/v2ray-core/tree/1d5839f89560ae1fab46679f029f092511660d24)。以下向量由独立 Python 脚本计算，已核对官方 KDF 断言并逐段解密。后续使用 v5.57.2 官方核心的 VMess 入站与 freedom 出站进行回环互通，IPv4 和 IPv6 目标均完成 64 KiB TCP 双向传输和连续 UDP 数据报往返。完整 CLI 下载可选依赖时超时，测试入口直接装配官方模块。使用相同版本的标准服务端可设置 `LOIMI_VMESS_SERVER` 后运行 `cargo test --locked -p loimi-core --lib vm_interop -- --ignored`。

## 适用范围

[配置文档](https://www.v2fly.org/config/protocols/vmess.html) 指出 v4.28.1 之后客户端 alterId=0 开启 AEAD，旧版客户端或显式禁用 AEAD 的配置另需检查。v4.35.0 起服务端可关闭旧 MD5 认证兼容。文档建议时差不超过 90 秒。固定版本的[AuthID 校验](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/authid.go#L97-L115)检查 CRC32、时间与重放，时间差超过 120 秒即拒绝。本例时间和随机数固定，只能离线复算。

## 线格式

- [命令密钥](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/common/protocol/id.go#L45-L66)取 UUID 的 16 原始字节和固定 ASCII 串拼接后计算 MD5。[KDF](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/kdf.go#L1-L45)以 SHA-256 为底层，按根盐和路径逐层嵌套 HMAC。下方脚本只处理本例短路径，先核对[官方测试值](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/kdf_test.go#L10-L16)。所有标签见[常量表](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/consts.go#L4-L13)。
- [AuthID](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/authid.go#L24-L45)由大端 Unix 秒、4 字节随机数和前 12 字节的 IEEE CRC32 组成，用派生的 AES-128 密钥加密一个块。[请求头](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/aead/encrypt.go#L16-L78)依次写入 16 字节 AuthID、18 字节密文长度块、8 字节连接随机数及头密文。长度与头使用独立 AES-GCM 密钥及 12 字节 nonce，附加认证数据均为 AuthID。
- [请求明文](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/encoding/client.go#L80-L133)示例选择 v1、响应标识 0x42、分块选项 1、零填充、安全类型 3、TCP、端口 443、IPv4 192.0.2.1，末尾为 FNV-1a 32 位大端校验。
- [响应密钥与 IV](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/encoding/client.go#L65-L75)分别取请求体密钥与 IV 的 SHA-256 前 16 字节。[响应头](https://github.com/v2fly/v2ray-core/blob/1d5839f89560ae1fab46679f029f092511660d24/proxy/vmess/encoding/client.go#L228-L298)分开认证长度和正文，均无附加数据。示例正文 42 00 00 00 表示回显标识、零选项和无命令。解密后仍应核对标识。

## 离线复算

使用 Python 3 和 cryptography。合成 UUID 为 00010203-0405-0607-0809-0a0b0c0d0e0f。期望输出依次是请求头和响应头。

```text
8313afe544ca794a6ab2b91835f1b57734d09671b11e7d941b454cca301581ce519f000102030405060743ba9112738f8be1e0d9d654d0b544b4a4d6f80ab8a23a5cd67e5dadd8e23ae887dacce29d28f3d98e3cedc113100396e1484f3af55b44c347b1d6f515184e208a
9bdfb1639712b6a6348d0087b8d1af379ecf70afb5ebb377066e79586918c758b5afc6888061
```

```python
from hashlib import md5, sha256
from struct import pack
from zlib import crc32
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

def kdf(data, *path):
    h = lambda x: sha256(x).digest()
    for key in (b"VMess AEAD KDF", *path):
        k = key.ljust(64, b"\0")
        h = lambda x, prev=h, k=k: prev(bytes(v^92 for v in k) + prev(bytes(v^54 for v in k) + x))
    return h(data)

p = b"Demo Path for KDF Value Test"
assert kdf(b"Demo Key for KDF Value Test", p, p+b"2", p+b"3").hex() == "53e9d7e1bd7bd25022b71ead07d8a596efc8a845c7888652fd684b4903dc8892"
cmd = md5(bytes(range(16)) + b"c48619fe-8f02-49e0-b9e9-edf763e17e21").digest()
a = pack(">QI", 1700000000, 0x01020304)
cipher = Cipher(algorithms.AES(kdf(cmd,b"AES Auth ID Encryption")[:16]), modes.ECB())
aid = cipher.encryptor().update(a + pack(">I",crc32(a)))
nonce = bytes(range(8))
iv, key = bytes(range(16)), bytes(range(16,32))
header = b"\x01" + iv + key + bytes.fromhex("420103000101bb01c0000201")
v = 2166136261
for x in header:
    v = ((v ^ x)*16777619) & 0xffffffff
header += pack(">I",v)

def seal(k, n, data, aad=None):
    g = AESGCM(k[:16])
    out = g.encrypt(n[:12],data,aad)
    assert g.decrypt(n[:12],out,aad) == data
    return out

def req(suffix, data):
    def d(label):
        return kdf(cmd,b"VMess Header AEAD "+label+suffix,aid,nonce)
    return seal(d(b"Key"),d(b"Nonce"),data,aid)

def resp(prefix, data):
    def d(seed, label):
        return kdf(sha256(seed).digest()[:16], b"AEAD Resp Header "+prefix+label)
    return seal(d(key,b"Key"),d(iv,b"IV"),data)

print((aid + req(b"_Length",pack(">H",len(header))) + nonce + req(b"",header)).hex())
print((resp(b"Len ",b"\x00\x04") + resp(b"",bytes.fromhex("42000000"))).hex())
```
