# DHCP / PXE / iPXE 启动链集成核查

研究日期：2026-11-25 UTC。范围：当前 Loimi checkout，以及只读挂载的 Landscape、dae。本文是源码与一手规范的静态研究；**未编译、未启动、未抓包、未执行单元/集成测试、未验证真实部署冲突，也未修改三个参考源码树**。标记含义：**F**=已读取源码或一手规范的事实，**D**=Loimi 设计建议，**U**=尚未核实。

**后续更新（同日）：** dnsmasq checkout 现已挂载于 `/home/vcup/projects/dnsmasq`（origin `https://github.com/imp/dnsmasq.git`，HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`，2026-03-15，工作树干净；`VERSION` 文件为 git archive 占位符，不可作版本引用）。本文第 4 节的 dnsmasq 语义仍来自一手 man page 对照；dnsmasq checkout 的源码逐项核查见 [dnsmasq 能力版图](./dnsmasq-capability-map.md)，本文不再重复其证据，引用 dnsmasq 源码的 F 事实以该版图为准。

固定参考版本是 Landscape `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`、dae `460cec77f4365abfd9ea6fae04b66466dd4861cb`。本地 checkout 与干净状态见[网络基线](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L7-L18>)。源码版本不等于生产部署版本。

## 1. Loimi 当前文档遗漏

**F。**`docs/requirements.md` 已把 dnsmasq 的 DHCP 启动、PXE/iPXE、TFTP、relay 和 ProxyDHCP 列为网络基础要求（[requirements](</home/vcup/projects/loimi/docs/requirements.md#L5-L10>)），网络词汇也定义了 Boot Client、Boot Artifact、DHCP Boot Coordination、ProxyDHCP 和 Boot Delivery（[network glossary](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L52-L64>)）。但是现有网络设计只把 LAN DHCPv4、DHCPv6/RA、WAN DHCP client 作为地址分配与寻址问题；其明确未闭合清单仍写着“全部 DHCP options”与 relay（[network design](</home/vcup/projects/loimi/docs/models/network/design.md#L66-L106>)、[L215-L225](</home/vcup/projects/loimi/docs/models/network/design.md#L215-L228>)）。当前文档没有把以下语义落实到能力矩阵、启动链状态或验收向量：

- DHCPv4 option 66/67、`filename`/`siaddr` 与 option-overload 的互操作；
- PXE option 93/94/97、vendor class option 60、user class option 77，以及 iPXE encapsulated option 175；
- 传统 PXE → `undionly.kpxe`/`ipxe.efi` → HTTP iPXE script 的 chainload 分支；
- TFTP 文件交付、HTTP boot URL 交付、文件/脚本的版本和失败状态；
- DHCP relay 与 ProxyDHCP 的双角色、地址分配 owner 与启动资料 owner 的独立结果；
- 按架构、接口、MAC、vendor/user class、relay circuit-id/remote-id 选择启动资料；
- DHCP 应答成功、启动资料可达、客户端实际下载/执行三者的可观察区分。

**D。**新增文档和能力矩阵时，应将“地址服务”“启动协调”“启动交付”作为不同 module；不要把 `DHCPACK` 或 option 67 的出现写成 PXE 已启动。每个结果至少记录 `address_reply`、`boot_decision`、`delivery_attempt` 和 `client_execution` 的独立状态。

## 2. Landscape 已有能力

### 2.1 DHCP option 与按设备覆盖

**F。**Landscape 的 LAN DHCPv4 配置明确提供一个白名单式 `CustomDhcpOption`：

- option 66 `TFTPServerName(String)` 与 option 67 `BootfileName(String)`，文档注释直接说明用于 iPXE；
- option 43 `VendorExtensions`、option 82 `RelayAgentInformation`、option 162 DNR；
- 字符串要求非空、ASCII、最多 255 字节；自定义 option 不可重复；option 1/3/6/51/53/54 等 server-managed option 不可覆盖或过滤。

证据：[配置 enum 与编码](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L18-L109>)、[66/67 raw encoding 与校验](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L130-L238>)、[custom/filter validator](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L319-L370>)。

**F。**全局 `custom_options` 会在 DHCPv4 server 构造时编码；每个已登记设备可以按 MAC 配置 `dhcp_custom_options` 与 `dhcp_filter_options`，按 option code 覆盖全局值。证据：[server 状态的 per-MAC 数据](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/status.rs#L30-L74>)、[enrolled device 字段](</home/vcup/projects/landscape/landscape-common/src/config_service/enrolled_device/config.rs#L61-L70>)、[全局与 per-MAC 合并](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L587-L643>)。已有源码测试定义了全局 66/67、按设备覆盖 67、按设备过滤 15/28 的行为：[tests](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L921-L1023>)。

**F。**OFFER/ACK 仅把客户端 option 55 请求的已知选项放入回复，随后应用自定义 option；NAK 清除配置 options，只保留 message type/server identifier，且不学习 MAC/IP：[OFFER](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L730-L783>)、[ACK/NAK](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L785-L875>)。这对 PXE 很关键：仅把 option 67 放入通用“requested options”路径可能漏发，必须确认自定义 option 的强制发送语义；现有源码的 `apply_custom_and_filter` 路径虽会追加自定义值，但本轮未运行验证具体报文。

**F。**DHCPv4 管理入口是按接口的 GET/PUT/DELETE 与 status 路径：[router](</home/vcup/projects/landscape/landscape-webserver/src/services/dhcp_v4.rs#L17-L92>)。配置注释写明 `custom_options` 修改需重启 DHCP service；已登记设备字段也写明修改需重启服务，尽管服务内部有部分动态 option（如 DNR/domain）热读路径：[配置](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L452-L457>)、[设备字段](</home/vcup/projects/landscape/landscape-common/src/config_service/enrolled_device/config.rs#L61-L70>)、[动态 options](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L417-L437>)。因此不能把所有 option 更新都当作 live reload。

### 2.2 尚未发现的交付/代理能力

**F/U。**在 Landscape checkout 中检索 `pxe|ipxe|tftp|bootfile|proxy.?dhcp|http boot|dhcp-relay` 时，命中主要是上述 option 66/67、DHCP 测试和通用 DHCP 代码；未读取到 TFTP listener/file server、HTTP boot artifact server、ProxyDHCP 独立 responder 或 DHCP relay implementation。README 的网络描述也只提到 DHCP/容器 TProxy 等更宽能力，没有启动文件服务承诺。该结论是“本次静态检索未发现”，不是全库形式化证明；完整 feature/endpoint leaf 仍为 **U**。

现有 Landscape 能力应准确描述为：**DHCP server 可以发送一部分启动提示（尤其 66/67），但不能据此宣称 Landscape 已提供 TFTP/HTTP boot delivery 或 ProxyDHCP。** LAN DHCP 的地址池、静态登记、租约和 hostname 语义见[配置与分配](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/status.rs#L77-L149>)、[网络设计](</home/vcup/projects/loimi/docs/models/network/design.md#L86-L106>)。

**F。**服务实际绑定 UDP/67、绑定配置的 LAN interface、开启 broadcast，并向 255.255.255.255:68 发送广播回复：[socket/start](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L82-L127>)、[broadcast destination](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L257-L265>)、[reply destination](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L390-L415>)。源码检索没有 `giaddr`、relay handler、`proxyDHCP` 或 `next-server` 语义；option 82 只是可配置的 raw `RelayAgentInformation`，不是 relay 实现：[option 82 wrapper](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L72-L80>)、[option encoding](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L142-L154>)。这些负面结果仍标 **U**，因为没有运行时全量探针。

## 3. dae 能力与潜在冲突

**F/U。**dae checkout 中没有 DHCP/PXE/TFTP/ProxyDHCP/bootfile/next-server 实现或配置入口；唯一 `dhcp` 源码命中是 sysdump 对 Linux `RTPROT_DHCP` 的字符串显示：[sysdump](</home/vcup/projects/dae/cmd/sysdump.go#L76-L89>)。dae 的 native HTTP 是控制 API，默认配置为 loopback:9527，并非 HTTP boot 文件服务器：[API 文档](</home/vcup/projects/dae/docs/en/configuration/api.md#L1-L38>)、[listener](</home/vcup/projects/dae/component/nativeapi/server.go#L294-L311>)；DNS listener 只创建 UDP/TCP DNS socket：[DNS listener](</home/vcup/projects/dae/control/dns_listener.go#L35-L67>)。因此 dae 与启动资料功能没有 feature-level overlap，但会影响承载 DHCP/PXE 流量的 datapath。

**F。**dae 的 LAN 模式安装 TC ingress/egress hooks：[绑定](</home/vcup/projects/dae/control/control_plane_core_bind.go#L169-L295>)；tproxy parser 解析 IPv4/IPv6 UDP 端口，但没有 DHCP 67/68 专用 bypass 或广播特例：[UDP parser](</home/vcup/projects/dae/control/kern/tproxy.c#L1165-L1229>)、[LAN route](</home/vcup/projects/dae/control/kern/tproxy.c#L3033-L3083>)。无匹配规则时 LAN ingress 可直接 `TC_ACT_SHOT`：[route error](</home/vcup/projects/dae/control/kern/tproxy.c#L2080-L2093>)、[drop path](</home/vcup/projects/dae/control/kern/tproxy.c#L3148-L3159>)；因此 DHCPDISCOVER/OFFER/REQUEST/ACK 和 PXE 广播可能被丢弃或送入代理，除非规则明确让 UDP 67/68 direct。dae README 也要求 UDP server port 用 `l4proto(udp) && sport(...) -> must_direct` 保护：[README](</home/vcup/projects/dae/README.md#L36-L39>)。这些是源码路径与配置语义证据，尚未执行验证。

**F。**Landscape checkout 还带有本地协同脚本，记录 LAN 期望顺序为 `dae ingress -> landscape ingress`、WAN 期望顺序为 `landscape ingress -> dae ingress`；脚本同时说明 dae v2.1.x 使用 TCX 时不能靠 classic tc priority 重排，dual-role hook 会被拒绝：[reorder script](</home/vcup/projects/landscape/reorder-landscape-dae-tc.sh#L4-L21>)、[dual-role/TCX handling](</home/vcup/projects/landscape/reorder-landscape-dae-tc.sh#L202-L229>)。这是集成约束文档，不是当前部署证明；对 DHCP/PXE 来说，仍须单独确认广播是否到达 Landscape UDP/67，以及 dae 是否在 LAN hook 先丢弃/重定向。

**F。**dae 的 TC/TCX、namespace、mark、DNS routing map 和 reload 资源与 Landscape 各自有 owner；本地基线已记录两套接管合同不兼容、共享 hook/mark/return path 只能按真实 namespace/interface/direction/identity 比对：[资源与 hook](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L35-L49>)、[两套 TProxy 交接](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L53-L61>)。Landscape 的 `DnsResultSink` 与 dae 的 `{routing epoch slot, destination IP}` projection 也不是同一合同：[基线](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L31-L33>)、[dae DNS projection](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L45-L47>)。

**F。**dae 的 UDP 53 intercept 会影响本机 dnsmasq/Loimi DNS 的查询；只有 `must_direct` 可把发往本机 port 53 的 LAN 查询交给本地 socket，loopback 除外：[dae DNS 文档](</home/vcup/projects/dae/docs/en/configuration/dns.md#L1-L3>)、[中文文档](</home/vcup/projects/dae/docs/zh/configuration/dns.md#L1-L3>)。若启动资料通过被 dae 绑定路径的 TCP/80/443 提供，下载也可能被代理；dae API 默认 loopback:9527 本身不冲突，除非重新配置到相同地址/端口。

**D。**与 DHCP/PXE 相关的实际冲突候选应分开核对：

1. **DHCP listener/接口 owner：**Loimi、dnsmasq、Landscape 若同时在同一 LAN 接口提供 DHCP，可能出现多个 OFFER；必须有单一地址分配 owner，ProxyDHCP 则只允许第二个 owner 发送启动资料。
2. **DNS port 53：**dae 的默认 DNS interception 可能使 LAN 客户端到本机 dnsmasq/Loimi DNS 的查询先进入 dae；需要按 `must_direct`/网络规则显式决定，不能仅看 socket 是否成功 bind。
3. **TC/XDP/mark/route：**PXE 的后续 TFTP/HTTP 流量可能经过 Landscape/dae 的接管链；启动资料服务器、客户端原目标和回程 binding 必须可追踪。不能因 DHCP 广播成功就断言后续单播下载不受透明代理影响。
4. **relay 与网段：**若 DHCP relay 已存在，Loimi 不能再在同一接口隐式做 server；应记录 giaddr、option 82 和 reply ingress。当前没有现场 attach、route、mark、配置或失败日志，故这些仍是冲突假说，不是诊断结论。

## 4. dnsmasq 语义应纳入的最小范围

**F。**dnsmasq 一手 man page 将其描述为可同时提供 DHCP、TFTP、PXE、router advertisement 和 DNS，并明确支持 DHCP 地址分配、任意 DHCP options、只读 TFTP、完整 PXE 和 ProxyDHCP；[官方 man page](https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html)。与本任务直接相关的语义包括：

| dnsmasq 语义 | Loimi 需要保留的可观察含义 |
| --- | --- |
| `--dhcp-option` / `--dhcp-option-force` | 按 tag/vendor class/封装 option 发送；force 不依赖 option 55；数据类型和 option 编码错误须显式失败 |
| `--dhcp-vendorclass` / `--dhcp-userclass` / `--dhcp-match` | 用 option 60、user class、option 93 等输入生成匹配 tag；支持 iPXE/PXE 分流与架构选择 |
| `--dhcp-boot` | 返回 filename、server name/address 或 TFTP server；应区分 DHCP 字段与 options 66/67 的表现 |
| `--pxe-service` / `--pxe-prompt` | 按 client system architecture 选择菜单/filename/boot service；可让 PXE client 搜索 boot service |
| `--enable-tftp` | 只读 TFTP 交付与文件完成事件；文件发送失败不能伪报 DHCP 成功 |
| `--dhcp-relay` / split relay | client-facing 与 server-facing 地址、server port、reply ingress 过滤；relay 不等于 server |
| `--dhcp-proxy` | 代理完整 DHCP 交互或 server-id 行为；与只发 PXE 信息的 ProxyDHCP 角色分开建模 |
| `--dhcp-option-pxe` / option 175 | 只对 PXE client 或 proxy reply 发送；iPXE 的 `no-pxedhcp` 等封装 option 不能变成普通 DHCP option |

**F。**规范和一手实现说明补充了以下约束：

- RFC 2132 定义 option 66 TFTP server name（§9.4）、option 67 bootfile name（§9.5）、option 60 vendor class、option 55 parameter request list（§9.8），并说明 option 66/67 的用途是当 DHCP 头 `sname`/`file` 字段被 option overload（§9.3）占用时的替代：[RFC 2132 §§9.3–9.8](https://www.rfc-editor.org/rfc/rfc2132.txt)。
- RFC 4578 定义 PXE option 93 client system architecture、94 UNDI interface、97 machine identifier，并要求 PXE-compliant client/server 在 PXE DHCP packets 中携带这些 option；[RFC 4578 §§2.1–2.4](https://www.rfc-editor.org/rfc/rfc4578.txt)。该 RFC 是 Informational，不能把所有厂商 PXE 行为简化成单一架构值。
- iPXE 官方 DHCP 指南要求传统 PXE client 与已进入 iPXE 的 client 分流：legacy x86 可给 `undionly.kpxe`，EFI 可给 `ipxe.efi`，iPXE user class 可直接给 HTTP boot script；也说明 option 175 的 iPXE feature/`no-pxedhcp` 语义。[iPXE DHCP guide](https://ipxe.org/howto/dhcpd)。

## 5. 最小 deep module/interface 建议

**D。**建议新增一个 `DhcpBootCoordinator` deep module，外部只暴露“输入一次 DHCP/PXE 交互，得到地址与启动计划及其 owner/失败”的小 interface；把 dnsmasq 的 tag、option 编码、PXE menu、iPXE 分流和 relay/proxy 细节藏在 implementation 中。建议的抽象结果（概念级，不冻结 Rust 类型）如下：

```text
plan = coordinator.decide(request, network_context, policy_revision)
result = coordinator.apply(plan, resource_observer)
```

`request` 至少包含 DHCP message type、MAC/chaddr、client-id、option 55、60、77、93/94/97、175、82、giaddr、入接口及接口存在期；`network_context` 包含 LAN/zone、地址分配 owner、是否已有 DHCP server、是否允许 ProxyDHCP、启动资料 revision；`policy` 选择普通 DHCP、PXE、iPXE、ProxyDHCP 或 relay。输出应是 typed `BootPlan`，包含：

- `address_role`: `Server | Relay | None`，以及地址租约结果 owner；
- `boot_role`: `None | DhcpBoot | ProxyDhcp`，避免 ProxyDHCP 分配地址；
- `boot_artifact`: `Tftp(path, server) | Http(url) | PxeMenu(...) | None`；
- `response_options`: 已编码且带来源/强制发送原因的 options；
- `delivery_dependencies`: TFTP/HTTP listener、文件 revision、可达接口；
- `failure`: no-match、ambiguous-owner、invalid-option、delivery-unavailable、relay-reply-rejected 等可诊断原因。

`apply` 只负责按资源 interface 声明/安装 listener、发送应答或 relay/proxy packet，并返回 `address_reply_sent`、`boot_reply_sent`、`artifact_delivery_started/completed` 分开的结果。客户端是否真正执行脚本保持 `U`，不得由服务器端成功返回推断。

这个 seam 比把 `dhcp-option`、`pxe-service`、TFTP socket 和地址租约字段逐一暴露给调用者更深：调用者只需声明启动意图与网络 owner，module 内部负责 option 93/60/77/175 匹配、legacy→iPXE chainload、防止重复 DHCP owner、relay/proxy 分流、TFTP/HTTP 交付依赖和失败分类。Landscape 的现有 66/67 enum 可作为 adapter 输入/兼容导入；其全局 option 与 per-MAC override 需转换为带优先级的 boot policy，而不能直接复制成最终接口。

**D。**最小资源所有权规则：同一 `(network namespace, interface incarnation, address family, DHCP role)` 只能有一个地址分配 owner；ProxyDHCP 可并存，但必须声明它不分配 lease。TFTP/HTTP boot delivery 另有 listener/file owner。资源协调与 hook/mark/namespace 约束应接入现有资源模型，而不让每个 DHCP/PXE adapter 独自创建 socket 或删外部 listener。[资源模型](</home/vcup/projects/loimi/docs/models/resources/design.md>)、[网络资源协调建议](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L104-L110>)。

## 6. F/D/U 验收缺口

**D。**后续应增加但本轮未执行的向量：

1. legacy BIOS option 93=0 → `undionly.kpxe`；UEFI x86-64 → `ipxe.efi`；iPXE user class → HTTP script；确认同一客户端不会收到错误的二次 chainload。
2. option 55 不请求 66/67 时，分别验证普通 DHCP、`force` 和 PXE-only option 的发送差异。
3. DHCP server 与 ProxyDHCP 并存时，确认只有 server 提供 yiaddr/lease，proxy 只提供 boot metadata；多 server OFFER 的 owner/诊断清晰。
4. relay 注入 giaddr/option 82、split relay reply ingress 与 server-id；确认 client 续租路径仍可达。
5. TFTP 文件缺失、HTTP 404/超时、文件 revision 切换、listener 重启；每一步分别报告 DHCP 成功、delivery 失败和客户端未执行。
6. Landscape + dae + Loimi 组合中，检查 UDP 67/68 广播、TFTP/HTTP 单播、DNS 53、TC/TCX/XDP/mark/route、namespace 和回程 binding；需使用实际配置和内核 dump 才能把候选冲突变为诊断。

**U。**本轮没有执行任何上述向量，没有确认参考程序是否能在当前内核运行，也没有验证 iPXE、PXE 固件、TFTP client、HTTP boot client 的具体兼容性。不要将 Landscape 源码测试、dnsmasq man page 或 iPXE 示例写成 Loimi 已实现/已通过。
