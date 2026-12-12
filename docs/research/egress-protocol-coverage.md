# 代理协议出口：dae 协议×传输×UDP 能力盘点与 Loimi 设计覆盖度

研究日期：2026-12-11（Asia/Tokyo）。本文回答一个问题：**dae 支持哪些代理协议与传输组合，Loimi 的设计文档覆盖到什么程度，哪些是真实缺口。**

固定只读源码：dae `/home/vcup/projects/dae`，HEAD `460cec77f4365abfd9ea6fae04b66466dd4861cb`（提交时间 2026-11-09，`git status --porcelain` 空）；Landscape 只作旁证；Loimi 侧读当前工作树文档与 `crates/`。**未编译、未启动 dae、未拨号、未抓包**——本文全部协议结论都是静态源码结论。

**证据等级**（沿用本目录惯例）：`[P]` = 本文实际读到原文并核对行号（dae/outbound 固定版本源码行、Loimi 本仓文档行）；`[S]` = 需跨文件推断，或依赖注释/测试/README 的间接证据；`[U]` = 未验证，文中写明未验证的是什么。`[P]` 只证明"该文件这几行这样写"，**不证明运行通过，也不证明 Loimi 已实现任何协议**。

**对外部依赖的处理**：dae 的协议实现几乎全在 `github.com/olicesx/outbound` 里，本地 Go module cache 中没有这个模块（`$GOMODCACHE/github.com` 下无 `daeuniv`/`olices` 目录）[P]。本文按 `go.mod` 固定的 commit 抓取该树到 `/tmp/obsrc/outbound-cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/`（tarball sha256 `0af41c04c8004bd478ab5063bee573c6f6de16ec234d50353d4d9d724ab87b66`，719933 字节）[P]，下文对它的引用一律给 GitHub 固定 commit 链接，可复现。

---

## 0. 你的前提：四条全对，但有三处要修

| 你的陈述 | 核实 | 补充 |
| --- | --- | --- |
| `crates/loimi-core/src/` 只有 `config.rs / dns.rs / error.rs / lan/ / network_config/ / network_config.rs / network.rs / observation.rs / status.rs` | **成立** [P] | 你漏了 `lib.rs`（该目录实在 9 项，不是 8 项）。其余完全一致 |
| `crates/loimi/src/` 只有 `api.rs / client.rs / cli.rs / lan_api.rs / lib.rs / main.rs` | **成立** [P] | 一字不差 |
| `crates/` 里 grep `proxy｜egress｜outbound｜…` 只命中无关英文注释 | **成立，但命中机制你说错了** [P] | 命中的不是 "gres"，是 **"regression" 里的 "egress"**（`re`+`gress`ion → 从索引 1 起正好是 `egress`）[P]。逐词核对：`proxy` 在 `crates/**/*.rs` **0 命中**；`vless/vmess/trojan/shadowsocks/hysteria/tuic/wireguard/socks5` 全部 **0 命中**；`outbound` 仅 1 条，在 [tests/dns.rs:64](/home/vcup/projects/loimi/crates/loimi-core/tests/dns.rs#L64) 的注释里 |
| `docs/models/egress/design.md` 存在、250 行、自述"研究与设计，未实现、编译或运行" | **成立** [P] | 恰好 250 行；自述在 [design.md:3](<../models/egress/design.md#L3>) |

**需要修的一点框架。** 你说 B 类是"设计只有一句话，如'支持 dae 全部协议'"。实际措辞比"一句话"多，但仍然不可验收：真正的一句话在 [design.md:214](<../models/egress/design.md#L214>)，它是**一列维度**而不是**一份取值清单**——"文档列出的全部协议、URI/认证/cipher/插件×transport×TCP/UDP×v4/v6"。判断"做完没有"需要每个单元格的取值和验收，这行只给了笛卡尔积的形状。**更关键的是：这行把验收基准指向了 dae 的协议文档，而那份文档本身有三处与源码矛盾（见 §2）。** 基准错了，维度再细也验收不出来。

**另外一处比"缺失"更值得记的发现**：Loimi 在"数据报能力"上**要求比 dae 更严**。dae 全仓没有任何"这个协议支持 UDP 吗"的能力声明（grep `SupportUDP`/`supportsUdp`/`UdpSupport` 全部 0 命中）[P]；UDP 能不能用只能靠**拨号失败**才发现（各协议返回 `netproxy.UnsupportedTunnelTypeError`）。而 Loimi 明确禁止这种做法：[design.md:67](<../models/egress/design.md#L67>) "不能以所有 protocol 都被包装成一个 `dial` 名称为理由，隐藏不支持 UDP…这些调用者必须知道的条件"，[design.md:99](<../models/egress/design.md#L99>) "链中某跳不支持数据报即不满足该 intent"。所以这里不是"照 dae 补"，而是 **Loimi 必须新增 dae 没有的能力声明层**——这条差异在现有文档里没有被登记为差异，也没人给出取值表。

---

## 1. 协议清单表

判据分三栏，不要混：**"文档声明"** = dae 自己的 `docs/` 写了什么；**"factory 注册"** = `component/outbound/outbound.go` 空导入 + 该包 `init()` 里的 `FromLinkRegister` 是否真的登记了这个 scheme；**"代码路径"** = 是否真有可执行的 Dial 分支。三者不等价，差异单列在 §2。

图例：`✅ 注册+实现` / `⚠️ 注册但某变体被拒` / `❌ 未注册（文档误称）` / `— 未出现`。UDP/IPv6 均为**静态代码结论**，运行未验证。

| 协议 | dae 文档声明 | factory 注册的 scheme | 代码路径 | 依赖（模块 → 包） | UDP | IPv6 | Loimi 设计覆盖 | 缺口 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| HTTP 代理 | 有（"HTTP(S)"） | `http`、`https` | ✅ | `outbound/dialer/http` → `protocol/http` | **❌ TCP only** | 目标地址支持 | 仅 F10 名单出现 "HTTP(S)" | **C**（`https` 语义、CONNECT、无 UDP 后果未写） |
| naiveproxy | 有 | `naive+https`、`naive+quic` | ⚠️ `naive+quic` 直接报错；**裸 `naive` 未注册** | `outbound/dialer/naive` | **❌ TCP only** | 目标地址支持 | 仅 F10 名单出现 "naive" | **C** |
| SOCKS5 | 有 | `socks`、`socks5` | ✅（UDP ASSOCIATE 有实现） | `outbound/dialer/socks` → `protocol/socks5` | ✅ TCP+UDP | ✅ | 名单出现 "SOCKS4/4a/5" | **C**（SOCKS4 见下；UDP ASSOCIATE 细节无） |
| SOCKS4 / 4a | **有（文档表格 + URI 示例）** | **❌ 注册被注释掉** | ❌ | — | — | — | 名单照抄了 "SOCKS4/4a" | **C + 基准污染** |
| VMess | 有（AEAD、alterID=0） | `vmess` | ✅ | `dialer/v2ray` → `protocol/vmess` | ✅（但 packetaddr 从未启用） | ✅（编码） | 名单出现 "VMess" | **C** |
| VLESS | 有 | `vless` | ✅ | 同上 → `protocol/vless` | ✅（原生 + vision/xudp） | ✅（编码） | 名单出现 "VLESS" | **C** |
| Shadowsocks（AEAD） | 有 | `ss`、`shadowsocks` | ✅ | `dialer/shadowsocks` → `protocol/shadowsocks` | ✅ | ✅ | 名单出现 "SS" | **C**（cipher 族、SIP003 插件、UDP 后果全无） |
| Shadowsocks 2022 | 文档只是"AEAD ciphers"一句 | 同 `ss`，按 cipher 分流 | ✅ | → `protocol/shadowsocks_2022` | ✅ | ✅ | 完全没有这个词 | **C** |
| Shadowsocks（stream cipher） | 文档写 "stream ciphers" | 同 `ss`，按 cipher 分流 | ✅ | → `protocol/shadowsocks_stream` | ✅ | ✅ | **完全没有这个词** | **C** |
| ShadowsocksR | 有（表格空行） | `ssr`、`shadowsocksr` | ✅ | `dialer/shadowsocksr` → `transport/shadowsocksr/{obfs,proto}` + `shadowsocks_stream` | ✅ | ✅ | 名单出现 "SSR" | **C**（obfs/proto 族一个都没写） |
| Trojan / trojan-go | 有 | `trojan`、`trojan-go` | ✅（同一构造函数） | `dialer/trojan` → `protocol/trojanc` | ✅（UDP 走 TCP 隧道） | ✅ | 名单出现 "Trojan" | **C** |
| TUIC v5 | 有 | `tuic` | ✅ | `dialer/tuic` → `protocol/tuic`（quic fork） | ✅ | ✅ | 名单出现 "TUIC v5" | **C**（拥塞控制参数集无） |
| Juicity | 有 | `juicity` | ✅ | `dialer/juicity` → `protocol/juicity` | ✅ | ✅ | 名单出现 "Juicity" | **C**（同上） |
| Hysteria2 | 有 | `hysteria2`、`hy2` | ✅ | `dialer/hysteria2` → `protocol/hysteria2`（含 udphop） | ✅ | ✅ | 名单出现 "Hysteria2" | **C**（端口跳跃、带宽、obfs 全无） |
| AnyTLS | 有 | `anytls` | ✅ | `dialer/anytls` → `protocol/anytls` | ✅（udp-over-tcp.arpa） | ✅ | 名单出现 "AnyTLS" | **C** |
| 代理链 | 有 | 无独立 scheme：靠 `->` 切分 | ✅ | `outbound/dialer/register.go` | 逐跳决定 | — | **有真合同**：§3 步 2 + EG-13 | **A**（唯一接近可验收的） |
| WireGuard | 无 | — | — | — | — | — | **一份 Loimi 文档都没提** | — |

传输侧（不是节点协议，但同样是可出现在 `node` 里的 scheme）另有 7 个注册项：`shadowtls`、`shadow-tls`、`simpleobfs`、`tls`、`utls`、`ws`、`wss`。另有 5 个**不可从 link 直接注册**、只能由上层拼装的包：`grpc`、`meek`、`httpupgrade`、`httpheader`、`mux` [P]。

**注册总数**：非测试代码里生效的 `FromLinkRegister` 共 **26 行 = 26 个唯一 scheme**（无别名重复）：`anytls http https hy2 hysteria2 juicity naive+https naive+quic shadowsocks shadowsocksr shadow-tls shadowtls simpleobfs socks socks5 ss ssr tls trojan trojan-go tuic utls vless vmess ws wss`；另有 2 行 `socks4`/`socks4a` 是注释 [P]。

---

## 2. 文档声明 ≠ 源码能跑：五处硬矛盾

这一节是你要求的"关键区分"。**五处都能用一行链接判定，不需要运行。**

### 2.1 SOCKS4 / SOCKS4a：文档写两遍，代码里是注释

- dae 英文文档表格：`| Socks | Socks4, Socks4a, Socks5 |` [proxy-protocols.md:8](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L8)；中文版同样 [proxy-protocols.md:8](/home/vcup/projects/dae/docs/zh/proxy-protocols.md#L8)。
- URI 示例给出 `socks4://[[user:]pass@]hostname:port/` [proxy-protocols.md:30](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L30)。
- 中文文档结尾还加了一句总述：**"表中协议均已支持。"** [proxy-protocols.md:19](/home/vcup/projects/dae/docs/zh/proxy-protocols.md#L19)。
- 实际注册：[socks.go:16-19](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/socks/socks.go#L16-L19) —— `socks4` / `socks4a` 两行**是注释**；`Dialer()` 里 `case "socks4", "socks4a"` 整段注释 [socks.go:54-59](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/socks/socks.go#L54-L59) [P]。

**后果**：`socks4://` 链接在 `NewNetproxyDialerFromLink` 就返回 `unexpected link type: socks4`（[register.go:63-72](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/register.go#L63-L72) [P]），配置里这条节点被静默丢弃并计入 parse failure。

**旁证 dae 自己也没维护这条**：`control/udp_endpoint_lifecycle.go` 里有个永远不可能命中的分支 `case "shadowsocks", "shadowsocksr", "socks4", "socks5"` [udp_endpoint_lifecycle.go:196-208](/home/vcup/projects/dae/control/udp_endpoint_lifecycle.go#L196-L208)；`socks4` 之所以永不出现，是因为 `Property.Protocol` 来自 `u.Scheme`，而 `socks` 会被归一成 `socks5` [socks.go:76-79](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/socks/socks.go#L76-L79) [P]。

### 2.2 naiveproxy：文档说一项，代码只认两个带后缀的 scheme，且 QUIC 变体直接拒绝

- `naive+quic` 被显式拒绝：`return nil, nil, fmt.Errorf("naive+quic is not supported yet")` [naive.go:105-108](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L105-L108) [P]。
- 裸 `naive` scheme **从未注册**（注册表只有 `naive+https`/`naive+quic`）[naive.go:24-27](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L24-L27) [P]，但 dae 的管理 API 文档把 `naive` 写进"必须能解析 host 和 port"的 scheme 白名单 [api.md:273-275](/home/vcup/projects/dae/docs/en/configuration/api.md#L273-L275) [P]。即面板按文档粘贴 `naive://…` 会被 422 拒。
- UDP：`case "udp": return nil, netproxy.UnsupportedTunnelTypeError` [naive.go:176-184](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L176-L184) [P]。

### 2.3 VMess/VLESS 传输：文档列的 kcp 不在实现里，实现里的 http/h2 文档没写

文档列的传输是 TCP / WS / TLS(含 Reality) / gRPC / Meek / HTTPUpgrade [proxy-protocols.md:9](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L9)。实现侧 `switch strings.ToLower(s.Net)` 只有六个分支：[v2ray.go:146-298](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L146-L298) [P]

| `type=` | 实现 | 备注 |
| --- | --- | --- |
| `ws` | ws/wss | TLS 或 reality 时自动升 wss |
| `tcp` | 裸 TCP，可选 `headerType=http` 伪装 | `mkcp`/`kcp` 只在 **URL 解析**时读走 seed（[v2ray.go:456-462](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L456-L462)），**Dialer 里没有分支**，落到 `default: network: mkcp` 报错 |
| `grpc` | gRPC | 无 UDP 分支 |
| `http`/`http2`/`h2` | 走 `protocol/http` 的 CONNECT，**文档未列** | |
| `meek` | meek | 要求 TLS |
| `httpupgrade` | httpupgrade | |
| 其它 | `UnexpectedFieldErr: network: …` | |

另外两条取值约束：Reality **只有 VLESS 能用**（`only VLESS supports reality`，[v2ray.go:140-144](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L140-L144)）；VMess **只支持 AEAD**（`s.Aid != "0"` 直接拒，[v2ray.go:118-119](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L118-L119)）[P]。

### 2.4 Shadowsocks 插件：文档的 checkbox 掩盖了"插件即失去 UDP"和 cipher 三分

- 文档：`- [ ] v2ray-plugin` / `- [x] Websocket (+TLS)` [proxy-protocols.md:36-37](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L36-L37)。
- 实现：`simple-obfs`（http/tls）、`v2ray-plugin`（**只有 obfs 为空 + tls 这一条**，其余 mode 报 `unsupported mode`）、`shadow-tls` 三支 [shadowsocks.go:49-140](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L49-L140) [P]。
- **`Shadowsocks.UDP` 字段算出来了却没人读**：`UDP: sip003.Name == ""` [shadowsocks.go:213-214](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L213-L214) [P]，全仓 `.UDP` 只有测试读它 [P]。所以"挂了插件就没有 UDP"这条语义**既不在代码里当门禁，也不在任何文档里**——能不能 UDP 取决于插件链最底层 transport 的 UDP 分支（见 §3）。
- cipher 分三个协议实现：[shadowsocks.go:141-151](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L141-L151) —— AEAD（4 种）→ `shadowsocks`；`2022-blake3-*`（3 种）→ `shadowsocks_2022`；**26 种 stream/`none`/`plain`** → `shadowsocks_stream`；其余报 `unsupported shadowsocks encryption method`。文档一句 "AEAD ciphers, stream ciphers" 覆盖了三个实现族 [P]。

### 2.5 文档自己承认"这不是一致性结果"

dae 文档把 caveat 写在两处：外部 naiveproxy 段落说 "HTTP proxies cannot proxy UDP traffic, so prefer a Socks5 port" [proxy-protocols.md:53](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L53)；VLESS/XTLS Vision 段落自陈实现只做局部边界检查、不校验 24 位握手长度、且"dae itself never parses the handshake" [proxy-protocols.md:75-108](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L75-L108)。README 对 full-cone 的表述是 **"(no test)"** [README.md:29](/home/vcup/projects/dae/README.md#L29)，并把"协议导向的节点特性探测/过滤（尤其 VMess/VLESS 的 full-cone）"列为未完成 [README.md:50](/home/vcup/projects/dae/README.md#L50) [P]。这与 §0 的发现一致：**dae 没有能力声明层**。

---

## 3. 传输层 × UDP 矩阵（Loimi 完全空白的一块）

这是本文认为最被低估的缺口：**"支持某协议"和"该协议经某传输还能不能发数据报"是两件事，而 dae 的组合结果由 `transport/` 下 10 个包（`grpc httpheader httpupgrade meek mux shadowsocksr shadowtls simpleobfs tls ws`）各自的 UDP 分支决定，另加 `protocol/` 各协议自己的 UDP 分支。** 下表全是 `[P]`，逐行可点。

| 运输 | UDP | 机制 |
| --- | --- | --- |
| `ws`/`wss` | 仅 `passthroughUdp=1` 时透传，否则报 `ws+udp` | [ws.go:163-168](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/ws/ws.go#L163-L168) |
| `tls`/`utls` | 仅 `passthroughUdp=1` 时透传，否则 `tls+udp` | [tls.go:180-185](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/tls/tls.go#L180-L185) |
| `reality` | **恒不支持**，`Reality+udp` | [reality.go:593](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/tls/reality.go#L593) |
| `shadowtls` | **恒 TCP**，`magicNetwork.Network != "tcp"` 即拒 | [shadowtls.go:158-165](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/shadowtls/shadowtls.go#L158-L165) |
| `simpleobfs` | UDP 直接透传给下一层（不做 obfs） | [simpleobfs.go:96-97](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/simpleobfs/simpleobfs.go#L96-L97) |
| `httpheader`(TCP `type=http` 伪装) | 恒 TCP | [httpheader.go:64-74](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/httpheader/httpheader.go#L64-L74) |
| `mux` | 仅 `PassthroughUdp` 透传，否则 `mux+udp`（源码留 `// TODO:`） | [mux.go:38-44](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/mux/mux.go#L38-L44) |
| `meek` | 恒不支持，`meek+udp` | [meek.go:127](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/meek/dialer.go#L127) |
| `httpupgrade` | 恒不支持，`httpupgrade+udp` | [httpupgrade.go:155-156](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/httpupgrade/httpupgrade.go#L155-L156) |
| `grpc` | **没有 network 分支**：`DialContext` 只读 mark/mptcp，直接返回一条双向流 | [grpc_client.go:452-491](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/grpc/grpc_client.go#L452-L491) |
| `shadowsocksr/obfs` | UDP 透传 | [obfs/dialer.go:71-72](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/shadowsocksr/obfs/dialer.go#L71-L72) |

由此可推的组合结论（`[S]`，未运行）：**任何 VLESS/VMess 走 `type=grpc` 或 `type=http` 的节点，数据报都无法通过**；**任何 `shadowtls` 节点必然丢 UDP**；**Reality 节点必然丢 UDP**——而这三种恰好是当前最常用的抗审查组合。dae 的六健康域按 dialer 记，不按"协议×传输"记，所以这些组合在健康视图里和真能发包的节点长得一样 [P]，只能靠拨号失败暴露 [S]。

---

## 4. 依赖与 fork 事实

| 项 | 事实 | 证据 |
| --- | --- | --- |
| 直接依赖版本 | `github.com/daeuniverse/outbound v0.0.0-sticky-ip.0.20260911162531-896954f65c52` | [go.mod:10](/home/vcup/projects/dae/go.mod#L10) |
| replace | `github.com/daeuniverse/outbound => github.com/olicesx/outbound v0.0.0-sticky-ip.0.20260918090140-cc86ced2e683` | [go.mod:136](/home/vcup/projects/dae/go.mod#L136) |
| replace 理由（注释） | 生命周期/分帧加固、可取消拨号队列、UDP cmsg 保真、拥塞控制修复；点名 realessy AES-GCM 认证、fingerprint 重建 ClientHello ≤16 次、vmess IPv6 addr-type、SS2022 request-salt 校验等 | [go.mod:121-135](/home/vcup/projects/dae/go.mod#L121-L135) |
| QUIC | `github.com/olicesx/quic-go v0.0.0-20260910141758-62d80bbebb5b` 并 self-replace | [go.mod:17](/home/vcup/projects/dae/go.mod#L17)、[go.mod:116](/home/vcup/projects/dae/go.mod#L116) |
| qpack | `olicesx/qpack` 为 indirect（随 quic fork） | go.sum |
| 该 commit 的树内容 | `stickyip/` 包存在（sticky IP 缓存属 fork 特性）；`protocol/header.go` 有 `CongestionOverride` 字段；14 个 `e2e_test.go` 覆盖 naive/anytls/http/hysteria2/juicity/ss2022/ss/ss_stream/socks5/trojanc/tuic/vless/vmess/ssr | 抓取树 `/tmp/obsrc/…/`；[header.go:18-21](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/header.go#L18-L21) |
| **一个反直觉观察** | 该 commit 在 `daeuniverse/outbound` 与 `olicesx/outbound` 两个 URL 下抓取的 tarball **sha256 完全相同**（`0af41c04…87b66`） | 本文实测两路 `curl` [P] |
| 该观察的边界 | 归因未查：可能是 fork network 共享对象，也可能是 GitHub archive 的正常行为。**不能据此断言"fork 与上游同树"**，只能说：仅凭该 archive 无法证明"这份代码不是上游那份"，虽然树里确实含有注释描述的特性 | `[U]` |

**对 Loimi 的意义**：`ADR-0002` 要求全 Rust，`ADR-0003` 要求通用缺口先修上游 crate。但**目前没有任何 Loimi 文档点名"用哪个 Rust crate 实现哪一个协议"**：全 docs/ 搜 `shadowsocks-rust`、`sing-box`、`quinn`、`hysteria`、`v2ray` 的 Rust 实现，命中数均为 0；只有 TLS 侧有候选（rustls 0.23.45，[tls/design.md:60](<../models/tls/design.md#L60>)）[P]。dae 侧的 AGPL-3.0 许可 [LICENSE](/home/vcup/projects/dae/LICENSE) 与 fork 的"自定义行为"共同构成一个未登记的选型问题（`ADR-0005` 的"参考即需求"视角下，这些自定义行为既是要复现的行为，又是不能照抄的代码）。

---

## 5. Loimi 设计覆盖到什么程度

### 5.1 清单有没有？有——是**名单**，不是**规格**

| 位置 | 内容 | 性质 |
| --- | --- | --- |
| [design.md:53](<../models/egress/design.md#L53>) | **F10**：逐名列出 HTTP(S)/naive、SOCKS4/4a/5、VMess/VLESS、SS/SSR、Trojan、TUIC v5、Juicity、Hysteria2、AnyTLS、proxy chain，以及 WS/TLS/REALITY/gRPC/Meek/HTTPUpgrade、ShadowTLS 组合 | 参考事实转述，末尾自陈"**不是这些协议实现全部已读**" |
| [design.md:214](<../models/egress/design.md#L214>) | **§7 D-NODE-01 leaf**：`文档列出的全部协议、URI/认证/cipher/插件×transport×TCP/UDP×v4/v6；不是"主协议名字可识别"即完成` | 维度乘积 + 一句反例式否定 |
| [capability-matrix.md:83](<../capability-matrix.md#L83>) | 同名单，加"URI×transport×UDP×v6×cipher/plugin×错误组合待核查，不凭库支持名字闭合" | 同上 |
| [design.md:55](<../models/egress/design.md#L55>) | **U1**：逐协议、cipher、UDP/v6、half-close、mux、早期数据、取消、拥塞控制、transport layering 与 license 仍需源码和差分 | 缺口声明，非规格 |

**一个结构问题：协议清单没有自己的章节。** 你点名的 §1.1「节点、组与选择」（[design.md:11](<../models/egress/design.md#L11>)）里 **F1–F3 全是组策略/选择/健康**，没有一个字讲协议；协议清单 F10 以及紧随其后的 U1 缺口声明，被放在 **§1.5「域名拨号、direct/block 与依赖范围」**（[design.md:47](<../models/egress/design.md#L47>)）的末尾。也就是说：出口模型里**"有哪些节点协议"这一层没有独立小节、没有独立合同段**，它只是"域名拨号与 direct/block"这个题目的附带一段。这与 §7 把 D-NODE-01 整行留给"文档列出的全部协议"是同一个空缺的两面——**协议这层既没有正文，也没有 leaf 展开**。

**定量还是定性？** 定性——而且是**双重定性**：既没有"支持 N 个协议"的计数（全 docs/ 没有这种句子 [P]），也没有任一协议的取值表。唯一的"量化"是六个维度的笛卡尔积，而 §2 已证明**这份乘积的因数来自一份本身有错的文档**：SOCKS4/4a 算进去是错的（未注册）、`naive` 裸 scheme 算进去是错的、kcp 传输算进去是错的，`http`/`h2` 传输漏了。

### 5.2 有没有逐协议验收标准？没有

- **EG 向量 16 条（EG-01…EG-16）里没有一条点名任何协议** [design.md:191-208](<../models/egress/design.md#L191-L208>) [P]。最接近的是 EG-13（"UDP 只支持节点链中某一跳"）和 EG-10（half-close），都是**协议无关的能力声明**，正好对应 §0 发现的"Loimi 要求能力声明、dae 没有"。
- 协议名在其余四份主文档里的出现次数：**requirements.md 0 次；acceptance.md 只 1 次**（M-01 的"节点协议"字样，[acceptance.md:47](<../acceptance.md#L47>)）；`docs/models/egress/GLOSSARY.md` **0 次**（9 条术语全是出站目标/节点/组/选择/通道/亲和/健康证据/实际端点/订阅来源，[GLOSSARY.md:1-32](<../models/egress/GLOSSARY.md#L1-L32>)）[P]。
- 唯一提到"节点失效及不同协议/地址族健康"的验收行仍是行为级，不落到协议 [acceptance.md:125](<../acceptance.md#L125>)。
- 管理面反而比协议面细：`docs/ui/view-inventory.md` 的 V-18 明确要求"每跳协议与能力（是否支持 UDP、half-close、多目标）"进不可压平的字段 [view-inventory.md:894](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L894) [P]——**UI 规格要求逐协议能力，后端设计没有它的取值来源**。这是一处真实的文档冲突。

### 5.3 覆盖度按主题打分

| 主题 | 覆盖 | 理由 |
| --- | --- | --- |
| 通道/选择/健康/亲和/UDP 关联的生命周期合同 | **强** | §2/§3/§4/§5 有具名值、状态机、16 条向量 |
| 代理链 (chain) | **中** | §3 步 2 有真规则（无环、逐跳能力、某跳不支持即不满足 intent）；但链深/尝试数/回退顺序只在 §6 预算里一句 |
| 单协议行为（握手、URI 字段、认证、cipher、早期数据） | **无** | 全靠"文档列出的全部协议"外包给 dae 文档 |
| 协议×传输组合 | **无** | 全仓零处出现 `passthroughUdp`/`mux+udp`/`grpc 无数据报`这类组合事实 |
| 传输调优取值（uTLS 指纹、fragment、MPTCP、udphop、带宽、QUIC CC） | **点名但无值** | [design.md:215](<../models/egress/design.md#L215>) 列了 7 项参数名，无默认、无适用性、无无效值行为 |
| SOCKS4/4a、naive+quic、SIP003 插件、SS 三个 cipher 族 | **无** | 名单里照抄了 dae，没有一枚取值 |
| 失败分类 | **强** | §2.2 的 8 行失败表（19 个具名结果）带"caller 可作的决定 / module 不可暗做" |

---

## 6. 缺口分类

### A 类：设计已覆盖、待实现（可验收）

1. **能力声明与准入**：`CapabilityUnsupported` + 标出失败跳，[design.md:89](<../models/egress/design.md#L89>)、EG-13 [design.md:205](<../models/egress/design.md#L205>)、§3 步 2/步 6。**注意这是新增语义，不是 dae 移植**（dae 无此层，见 §0）。
2. **half-close / 双向关闭的能力声明**：EG-10 [design.md:202](<../models/egress/design.md#L202>)、§4.3 末段 [design.md:153](<../models/egress/design.md#L153>)。
3. **代理链无环与逐跳能力**：§3 步 2 [design.md:99](<../models/egress/design.md#L99>)、`ChainLoop` 失败类 [design.md:92](<../models/egress/design.md#L92>)。
4. **凭据 revision 与 mux/session 复用隔离**：EG-06 [design.md:198](<../models/egress/design.md#L198>)、§5.2 复用身份表 [design.md:168-179](<../models/egress/design.md#L168-L179>)。
5. **代理 IP sticky 缓存的 per-dialer 一致性**：EG-11 [design.md:203](<../models/egress/design.md#L203>)、F6 [design.md:31](<../models/egress/design.md#L31>)。
6. **UDP association 作为运输对象的状态机**：§4.3 表 [design.md:138-149](<../models/egress/design.md#L138-L149>)。

以上 6 条**与协议名字无关**，换任何协议库都能开工。这是本文认为唯一"设计好了没写代码"的部分。

### B 类：设计只有一句/只有维度，不可验收

1. **协议清单本体**：§7 leaf"文档列出的全部协议…×…"，[design.md:214](<../models/egress/design.md#L214>)。**判据问题不只是"没写清"，而是"基准错了"**——按 §2，照这份名单闭合会漏掉 `http`/`h2` 传输、错收 SOCKS4/4a 与 kcp、错收裸 `naive`。
2. **传输调优 7 参数**：[design.md:215](<../models/egress/design.md#L215>)。uTLS 指纹、fragment、MPTCP、UDP hop、带宽、QUIC 拥塞控制的默认值/无效值/适用性全无；dae 侧的真实默认值是可读的（`tls_implementation=tls`、`utls_imitate=chrome_auto`、`tls_fragment=false`、`mptcp=false`、`udphop_interval=30s`、`bandwidth_max_tx/rx=0`，[config.go:34-61](/home/vcup/projects/dae/config/config.go#L34-L61)），Loimi 明确说"不在此指定 Loimi 新默认"[design.md:187](<../models/egress/design.md#L187>)——那么"不指定默认"就没人能验收。
3. **"Rust 库补缺回上游"**：[design.md:55](<../models/egress/design.md#L55>)、[design.md:215](<../models/egress/design.md#L215>)。没有一个候选 crate 名，没有"哪个协议走哪个 crate"的映射（§4 已验证全仓 0 命中）。
4. **许可与 fork 行为**：[design.md:215](<../models/egress/design.md#L215>) 只说"resolved fork 及许可证"待查。AGPL-3.0 与"必须复现自定义行为但不得照抄代码"这对约束，目前没有一处写成可判定规则。
5. **订阅侧 scheme 白名单**：`D-SUB-01` 与 `D-NODE-01` 之间没有"可解析 scheme 集合"这一层的归属（同批研究的 [egress-subscription-coverage.md](<egress-subscription-coverage.md>) 已把这条列为 C；本文从协议侧独立观察到同一空洞，见 §2.2 的 422 案例）。

### C 类：设计完全没提

1. **传输×UDP 矩阵**（§3 全表）。**这是最大的单块缺口**：10 个 `transport/` 包 + 各协议自己的 UDP 分支，一共 12 种组合行为的取值一个都没写，而它直接决定"这个节点能不能跑 QUIC/游戏"。
2. **SOCKS4 / 4a**：名单里有，实现里没有。既没写"支持"，也没写"明确不支持"（[requirements.md:44-60](<../requirements.md#L44-L60>) 要求任何缩减必须显式登记并获用户确认）。
3. **naiveproxy 的变体边界**：`naive+https` 与 `naive+quic` 的差别、quic 明确不支持、裸 `naive` 不认。
4. **Shadowsocks 三个 cipher 实现族与 SIP003 插件**：AEAD / 2022 / stream 的切分、`simple-obfs` / `v2ray-plugin`（仅 ws+tls）/ `shadow-tls` 三条支路、以及"插件即失去 UDP"这条**代码里都没实现**的语义。
5. **VMess/VLESS 传输取值集**：`ws/tcp/grpc/http|h2/meek/httpupgrade` 与"kcp 解析但不支持"、Reality 仅 VLESS、VMess 仅 AEAD+alterID=0、VLESS vision 的 xudp 与 padding 行为。
6. **QUIC 系协议的拥塞控制取值面**：`cc_override` 的可接受值（tuic/juicity: `bbr,cubic,new_reno,brutal,bbr3`；hysteria2: `bbr,brutal,bbr3`）、Brutal 需要正速率前提、无速率时静默退 BBR（dae 文档写得很细，[proxy-protocols.md:108-146](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L108-L146)）——Loimi 侧一个字都没有。
7. **Hysteria2 端口跳跃**：端口串含 `-`/`,` 即进入 udphop，间隔来自 `udphop_interval` [protocol/hysteria2/dialer.go:83-96](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/hysteria2/dialer.go#L83-L96)、[dialer/hysteria2/hysteria2.go:85](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/hysteria2/hysteria2.go#L85)。
8. **每协议失败面**：dae 侧每次拨号可能以 `unsupported tunnel type`、`unexpected link type`、`aid`、`unsupported encryption method`、`network: mkcp` 等**不同错误**结束，映射到 Loimi 的 8 行/19 个具名失败结果需要一张表，目前没有。
9. **管理面写入校验**：`node` 段可写、`validateNodeLink` 用"构造 dialer + 检查 host/port"判定（[config_nodes.go:63-104](/home/vcup/projects/dae/cmd/config_nodes.go#L63-L104)）[P]；Loimi 的无 `D-NODE-01` 配置 schema（[config.rs:7-17](/home/vcup/projects/loimi/crates/loimi-core/src/config.rs#L7-L17) 只有 `version/management/dns/network/lan`）意味着连"节点写进哪个 section"都没定。

---

## 7. 结论摘要

**一句话：这些功能目前全是缺失的，而且缺的比"待实现"更靠前——协议清单是照抄一份有错的外部文档，逐协议规格与传输×UDP 矩阵根本没有，唯有通道/选择/健康/UDP 关联这些与协议库无关的合同才算"设计好了没写代码"。**

拆成四句：

1. **代码侧 100% 缺失，已核实**：`crates/` 对 `proxy/vless/vmess/trojan/shadowsocks/hysteria/tuic/socks5` 全部 0 命中，`egress` 的唯一"命中"是 "regression" 里的子串 [P]。
2. **dae 侧的真实能力比文档小**：SOCKS4/4a 未注册（注释掉）、`naive+quic` 明确不支持、裸 `naive` 不认、`kcp` 解析但无实现、`http|h2` 实现但文档没写、`Shadowsocks.UDP` 字段算而不用 [P]。**照 dae 文档做清单，会做出一份既多又少的清单。**
3. **dae 侧最被忽略的是"协议×传输×UDP"**：`shadowtls`/`reality`/`meek`/`httpupgrade`/`httpheader` 恒无数据报，`ws`/`tls`/`mux` 只在 `passthroughUdp` 下透传，`grpc` 连 network 分支都没有 [P]。而 dae 没有能力声明层，这些组合只能靠拨号失败暴露——**Loimi 在设计上明确拒绝这种做法（§0），所以这里必须新建取值表，而不是无脑移植。**
4. **Loimi 的 A 类只有 6 条且都与协议名无关**；B 类 5 条的核心是"清单基准错 + 维度无取值"；C 类 9 条里第 1 条（传输×UDP）与第 4 条（SS cipher 族/插件）是量最大的两块。

**给规划的两条建议（不改变任何结论）**：

- `D-NODE-01` 若要可验收，需要一份**独立取值表**（协议 × {URI 字段, 认证, cipher/插件族, transport 选项, UDP 支持, IPv6 支持, half-close, 每协议失败面}，每格带值 + 一条可失败向量），并且**不能以 dae 文档为基准**——必须以 resolved outbound 源码为准，同时把"我们跟 dae 文档不同"的地方显式登记为差异（这正好是 `requirements.md` 四类差异表要的东西）。
- 该取值表必须单独列 **transport×UDP** 一行维度，否则 UI 的 V-18（"是否支持 UDP"是节点视图的不可压平字段）永远没有数据源。

---

## 8. 一手索引

### 8.1 dae（`/home/vcup/projects/dae` @ `460cec77f4365abfd9ea6fae04b66466dd4861cb`）

- [component/outbound/outbound.go:9-32](/home/vcup/projects/dae/component/outbound/outbound.go#L9-L32) — 11 个 `dialer/` 包 + 9 个 `protocol/` 包 + 4 个 `transport/` 包的空导入（factory 全集）
- [go.mod:10](/home/vcup/projects/dae/go.mod#L10)、[:17](/home/vcup/projects/dae/go.mod#L17)、[:116](/home/vcup/projects/dae/go.mod#L116)、[:121-136](/home/vcup/projects/dae/go.mod#L121-L136) — outbound/quic fork 与 replace 理由
- [docs/en/proxy-protocols.md:7-17](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L7-L17)（表格）、[:30](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L30)（socks4 URI）、[:34-36](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L34-L36)（插件 checkbox）、[:75-146](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L75-L146)（兼容说明、cc_override）
- [docs/zh/proxy-protocols.md:19](/home/vcup/projects/dae/docs/zh/proxy-protocols.md#L19) — "表中协议均已支持"
- [docs/en/configuration/api.md:273-275](/home/vcup/projects/dae/docs/en/configuration/api.md#L273-L275) — API 写入的 scheme 白名单（含 `naive`）
- [README.md:29](/home/vcup/projects/dae/README.md#L29)、[:50](/home/vcup/projects/dae/README.md#L50) — full-cone "(no test)"、协议导向特性未完成
- [component/outbound/dialer/register.go:23-137](/home/vcup/projects/dae/component/outbound/dialer/register.go#L23-L137) — link → dialer 的包装顺序（DNS 包装、sticky IP 包装）
- [component/outbound/filter.go:159-197](/home/vcup/projects/dae/component/outbound/filter.go#L159-L197) — 每个 node link 构造一个 dialer；失败计入 parse failure
- [control/udp_endpoint_lifecycle.go:196-208](/home/vcup/projects/dae/control/udp_endpoint_lifecycle.go#L196-L208) — 永不命中的 `socks4` 分支
- [config/config.go:19-63](/home/vcup/projects/dae/config/config.go#L19-L63) — `Global` 的传输调优默认值
- [control/dial.go:160-235](/home/vcup/projects/dae/control/dial.go#L160-L235) — 地址族选择与 `MagicNetworkWithIPVersion` 注入
- [component/outbound/dialer/dialer.go:900-916](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L900-L916) — 代理失败同时打掉六健康域（含 UDP），与"是否支持 UDP"无关
- [cmd/config_nodes.go:63-104](/home/vcup/projects/dae/cmd/config_nodes.go#L63-L104) — 节点 link 的写入校验方式

### 8.2 outbound（`github.com/olicesx/outbound` @ `cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3`，tarball sha256 `0af41c04c8004bd478ab5063bee573c6f6de16ec234d50353d4d9d724ab87b66`）

- [dialer/register.go:40-107](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/register.go#L40-L107) — `NewNetproxyDialerFromLink`，`->` 链式切分、未知 scheme 报错
- [dialer/socks/socks.go:15-20](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/socks/socks.go#L15-L20)、[:54-59](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/socks/socks.go#L54-L59) — socks4/4a 注释
- [dialer/naive/naive.go:24-27](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L24-L27)、[:105-108](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L105-L108)、[:176-184](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/naive/naive.go#L176-L184)
- [dialer/v2ray/v2ray.go:118-119](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L118-L119)（alterID）、[:140-144](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L140-L144)（Reality 仅 VLESS）、[:146-298](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L146-L298)（传输 switch）、[:301-308](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L301-L308)（packetaddr Flags 被注释）、[:456-462](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/v2ray/v2ray.go#L456-L462)（kcp 只读 seed）
- [dialer/shadowsocks/shadowsocks.go:49-140](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L49-L140)（SIP003 三支）、[:141-151](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L141-L151)（cipher 三分）、[:213-214](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L213-L214)（`UDP` 字段）、[:413-425](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocks/shadowsocks.go#L413-L425)（`ParseSip003`）
- [dialer/trojan/trojan.go:20-24](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/trojan/trojan.go#L20-L24)、[dialer/hysteria2/hysteria2.go:23-26](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/hysteria2/hysteria2.go#L23-L26)、[dialer/tuic/tuic.go:18](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/tuic/tuic.go#L18)、[dialer/juicity/juicity.go:22](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/juicity/juicity.go#L22)、[dialer/anytls/anytls.go:13-15](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/anytls/anytls.go#L13-L15)、[dialer/shadowsocksr/shadowsocksr.go:19-22](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/shadowsocksr/shadowsocksr.go#L19-L22) — 各 scheme 注册点
- [protocol/vless/dialer.go:64-105](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/vless/dialer.go#L64-L105)、[protocol/vmess/dialer.go:80-124](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/vmess/dialer.go#L80-L124)、[protocol/trojanc/dialer.go:39-79](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/trojanc/dialer.go#L39-L79)（UDP 走 PacketConn）、[protocol/shadowsocks/dialer.go:41-97](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/shadowsocks/dialer.go#L41-L97)、[protocol/shadowsocks_2022/dialer.go:95-157](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/shadowsocks_2022/dialer.go#L95-L157)、[protocol/socks5/client.go:26-86](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/socks5/client.go#L26-L86)、[protocol/http/http.go:94-100](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/http/http.go#L94-L100)、[protocol/anytls/dialer.go:114-157](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/anytls/dialer.go#L114-L157)、[protocol/hysteria2/dialer.go:184-198](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/hysteria2/dialer.go#L184-L198) — 每协议 UDP 分支
- [transport/ws/ws.go:163-168](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/ws/ws.go#L163-L168)、[transport/tls/tls.go:180-185](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/tls/tls.go#L180-L185)、[transport/tls/reality.go:593](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/tls/reality.go#L593)、[transport/shadowtls/shadowtls.go:158-165](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/shadowtls/shadowtls.go#L158-L165)、[transport/mux/mux.go:38-44](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/mux/mux.go#L38-L44)、[transport/grpc/grpc_client.go:452-491](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/transport/grpc/grpc_client.go#L452-L491) — 传输层 UDP 行为（§3 表的依据）
- [protocol/header.go:5-28](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/header.go#L5-L28)、[protocol/protocol.go:27-41](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/protocol/protocol.go#L27-L41)、[dialer/dialer.go:13-23](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/dialer/dialer.go#L13-L23) — `Feature1` 的类型契约、协议枚举、`ExtraOption`
- [netproxy/magic_network.go:17-83](https://github.com/olicesx/outbound/blob/cc86ced2e683b91387f2cde7cfcadcb5ac2adbc3/netproxy/magic_network.go#L17-L83) — mark/mptcp/IPVersion 的编码；`IPVersion` 只被 direct 与 stickyip 消费

### 8.3 Loimi

- [docs/models/egress/design.md:53](<../models/egress/design.md#L53>)（F10 名单）、[:55](<../models/egress/design.md#L55>)（U1）、[:67](<../models/egress/design.md#L67>)（禁止隐藏 UDP 能力）、[:99](<../models/egress/design.md#L99>)/[:205](<../models/egress/design.md#L205>)（链能力/EG-13）、[:191-208](<../models/egress/design.md#L191-L208>)（16 条向量）、[:214-215](<../models/egress/design.md#L214-L215>)（§7 两行 leaf）
- [docs/models/egress/GLOSSARY.md:1-32](<../models/egress/GLOSSARY.md#L1-L32>) — 9 条术语，无协议名
- [docs/capability-matrix.md:83-84](<../capability-matrix.md#L83-L84>) — D-NODE-01 / D-TRANS-01 两行
- [docs/requirements.md:44-60](<../requirements.md#L44-L60>) — 覆盖判据与四类允许差异（本节用来判"明确不支持"是否已登记）
- [docs/acceptance.md:47](<../acceptance.md#L47>)、[:125](<../acceptance.md#L125>) — 全文唯一两处"节点协议"字样
- [docs/ui/view-inventory.md:881-894](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L881-L894) — V-18 要求"每跳是否支持 UDP/half-close/多目标"进不可压平字段
- [crates/loimi-core/src/config.rs:7-17](/home/vcup/projects/loimi/crates/loimi-core/src/config.rs#L7-L17) — 配置只有五个域，无 node/egress
- 同批研究：[egress-group-rule-coverage.md](<egress-group-rule-coverage.md>)、[egress-subscription-coverage.md](<egress-subscription-coverage.md>)
