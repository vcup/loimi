# WebUI 能力总账：62 个固定能力 ID 的落点与交付边界

状态：**v0.8.0 重构设计基线（机器生成，与 `webui/capabilities.json` 同源）**。
分母是 [`docs/capability-matrix.md`](../capability-matrix.md) 的 62 个固定能力 ID（L 31 / D 21 / P 2 / A 8）。
覆盖状态只描述 **UI 按后端实际能力可交付的程度**，不声称逐能力实时运行状态——后端没有能力目录 API，
运行态证据必须来自实际端点；无证据的能力显示为「尚未核查」，不编造。

| 覆盖状态 | 含义 |
| --- | --- |
| 已实现 | 该能力对应的后端端点存在，UI 按真实数据完整交付 |
| 部分实现 | 有真实端点，但该能力的一部分无后端；缺口在视图内显式标注 |
| 设计未实现 | 无后端端点；视图以设计态呈现（不显示任何伪造运行数据） |
| 尚未核查 | 有文档承诺但当前无法从任何端点确认 |
| 不支持 | 明确不支持（登记理由） |

## 总表

| 能力 ID | 名称 | 模型 | 视图 | 覆盖 | 后端端点 |
| --- | --- | --- | --- | --- | --- |
| `L-NET-01` | 接口 / bridge / zone | network | `V-07` `V-29` | 部分实现 | `/api/v1/network/interfaces` `/api/v1/observability/overview` |
| `L-NET-02` | VLAN / overlay | network | `V-07` | 设计未实现 | — |
| `L-WAN-01` | WAN link / 地址 / health | network | `V-08` | 部分实现 | `/api/v1/wan/status` `/api/v1/wan/config` `/api/v1/wan/apply` |
| `L-WAN-02` | PPPoE / pppd | network | `V-08` | 部分实现 | `/api/v1/wan/status` `/api/v1/wan/config` |
| `L-LAN-01` | DHCPv4 / LAN devices | network | `V-09` | 已实现 | `/api/v1/lan/status` `/api/v1/lan/leases` `/api/v1/lan/config` |
| `L-LAN-02` | DHCP boot / PXE / iPXE | network | `V-10` | 设计未实现 | — |
| `L-LAN-03` | DHCP relay / ProxyDHCP | network | `V-10` | 设计未实现 | — |
| `L-LAN-04` | TFTP / network boot delivery | network | `V-10` | 设计未实现 | — |
| `L-LAN-05` | DHCP 租约持久化与恢复 | network | `V-09` | 部分实现 | `/api/v1/lan/leases` `/api/v1/lan/status` |
| `L-LAN-06` | DHCP 事件与脚本钩子 | network | `V-09` `V-10` | 设计未实现 | — |
| `L-IP6-01` | PD / RA / DHCPv6 | network | `V-11` | 设计未实现 | — |
| `L-WIFI-01` | WiFi | network | `V-07` | 设计未实现 | — |
| `L-DNS-01` | 隔离 resolver / cache / listener | dns | `V-13` `V-16` `V-17` | 部分实现 | `/api/v1/dns/resolve` `/api/v1/lan/status` |
| `L-DNS-02` | DNS rule / redirect / facts | dns | `V-13` `V-17` | 设计未实现 | — |
| `L-DNS-03` | LAN hostname / mDNS | dns | `V-14` | 设计未实现 | — |
| `L-DNS-04` | 权威服务与 AXFR | dns | `V-15` | 设计未实现 | — |
| `L-DNS-05` | DNSSEC 验证（可选运行职能） | dns | `V-15` `V-13` | 设计未实现 | — |
| `L-DNS-06` | EDNS 客户端元数据改写 | dns | `V-13` | 设计未实现 | — |
| `L-ROUTE-01` | policy-flow / route | network | `V-12` | 部分实现 | `/api/v1/observability/routes` |
| `L-FW-01` | firewall / MSS | network | `V-12` | 设计未实现 | — |
| `L-NAT-01` | NAT4 / NAT6 / static mappings | network | `V-12` `V-29` | 部分实现 | `/api/v1/lan/status` `/api/v1/observability/overview` |
| `L-BPF-01` | runtime / maps / TC / XDP | resources | `V-29` | 部分实现 | `/api/v1/lan/tcx-chains` `/api/v1/observability/routes` |
| `L-TPROXY-01` | 容器 TProxy / route-mode handoff | resources | `V-26` `V-29` | 部分实现 | `/api/v1/proxy/status` |
| `L-DOCKER-01` | Docker管理 / 注册 | applications | `V-35` | 设计未实现 | — |
| `L-GEO-01` | geo pipeline | applications | `V-37` | 设计未实现 | — |
| `L-DDNS-01` | DDNS / provider profiles | applications | `V-36` | 设计未实现 | — |
| `L-CERT-01` | ACME / certs | tls | `V-21` | 设计未实现 | — |
| `L-GW-01` | HTTP(S) reverse proxy | http | `V-23` `V-24` | 设计未实现 | — |
| `L-OBS-01` | metrics / diagnostics | diagnostics | `V-05` `V-32` `V-33` `V-34` | 部分实现 | `/api/v1/observability/series` `/api/v1/observability/overview` `/api/v1/observability/stream` |
| `L-OPS-01` | config / backup / DB / time | management | `V-04` `V-03` `V-31` | 部分实现 | `/api/v1/network/interfaces/{id}/config` |
| `L-UI-01` | auth / UI / WebSockets | management | `V-05` `V-01` `V-02` `V-03` | 已实现 | `/api/v1/auth/status` `/api/v1/auth/session` `/api/v1/auth/login` `/api/v1/auth/bootstrap` |
| `D-CAP-01` | LAN / host TCP+UDP capture | resources | `V-26` `V-29` | 部分实现 | `/api/v1/proxy/status` |
| `D-HOOK-01` | TCX / classic / cgroup | resources | `V-29` | 部分实现 | `/api/v1/lan/tcx-order` `/api/v1/lan/tcx-chains` |
| `D-NS-01` | namespace / Netkit / veth | resources | `V-29` | 设计未实现 | — |
| `D-PATH-01` | direct / proxy / return binding | network | `V-12` `V-29` | 部分实现 | `/api/v1/observability/routes` `/api/v1/lan/status` |
| `D-MARK-01` | marks / state ABI | resources | `V-29` | 设计未实现 | — |
| `D-RULE-01` | rule language / kernel-user agreement | network | `V-12` | 部分实现 | `/api/v1/observability/routes` |
| `D-SNIFF-01` | TLS/HTTP/QUIC metadata | protocols | `V-26` | 设计未实现 | — |
| `D-DNS-01` | intercept / bind / transport | dns | `V-13` `V-16` | 部分实现 | `/api/v1/dns/resolve` `/api/v1/lan/status` |
| `D-DNS-02` | DNS rules / cache / bootstrap | dns | `V-13` `V-17` | 设计未实现 | — |
| `D-DNS-03` | domain routing projection | dns | `V-17` | 设计未实现 | — |
| `D-NODE-01` | protocols / chains | egress | `V-18` | 部分实现 | `/api/v1/proxy/status` `/api/v1/proxy/groups` |
| `D-TRANS-01` | transport tuning | egress | `V-18` | 设计未实现 | — |
| `D-SUB-01` | subscription / provider | egress | `V-20` | 已实现 | `/api/v1/proxy/subscriptions` `/api/v1/proxy/subscriptions/put` `/api/v1/proxy/subscriptions/delete` `/api/v1/proxy/subscriptions/refresh` `/api/v1/proxy/status` |
| `D-GROUP-01` | filters / selection / health | egress | `V-19` | 已实现 | `/api/v1/proxy/groups` `/api/v1/proxy/groups/select` `/api/v1/proxy/check` `/api/v1/proxy/status` |
| `D-OFFLOAD-01` | optional TCP sockmap | resources | `V-29` | 设计未实现 | — |
| `D-RELOAD-01` | reload / suspend / resume | resources | `V-28` `V-30` | 设计未实现 | — |
| `D-CFG-01` | parser / includes / defaults / validation | management | `V-31` | 部分实现 | `/api/v1/network/interfaces/{id}/config` |
| `D-API-01` | native management / UI / auth | management | `V-03` | 已实现 | `/api/v1/auth/status` `/api/v1/auth/session` `/healthz` |
| `D-OBS-01` | traffic / flow / DNS / debug | diagnostics | `V-05` `V-32` `V-33` `V-26` | 部分实现 | `/api/v1/observability/series` `/api/v1/observability/overview` `/api/v1/observability/stream` |
| `D-CLI-01` | operations / tooling | management | `V-05` `V-30` `V-06` | 已实现 | `/api/v1/operations` `/api/v1/operations/{id}` |
| `D-UNSUP-01` | explicit unsupported | management | `V-06` | 设计未实现 | — |
| `P-HOST-01` | runtime/interface/签名 | extensions | `V-27` | 设计未实现 | — |
| `P-LIFE-01` | 动态替换 | extensions | `V-27` `V-28` | 设计未实现 | — |
| `A-REQ-01` | HTTP示例：请求级TLS/提取/改写/出口 | http | `V-24` `V-25` | 设计未实现 | — |
| `A-TLS-01` | CA信任逻辑子集与终结选择 | tls | `V-22` | 设计未实现 | — |
| `A-TRAFFIC-01` | 任意承载接入与有界分派 | protocols | `V-26` | 设计未实现 | — |
| `A-PROTO-01` | 协议专属识别、路由与改写 | protocols | `V-26` `V-25` | 设计未实现 | — |
| `A-CRYPTO-01` | 合法升级及可选加密处理 | protocols | `V-22` | 设计未实现 | — |
| `A-LIFE-01` | 各协议处理版本与工作单位 | protocols | `V-26` | 设计未实现 | — |
| `A-APP-01` | HTTP之外的真实应用闭环 | applications | `V-25` | 设计未实现 | — |
| `A-ASSIST-01` | MCP 与 Agent 智能协作 | assistance | `V-38` `V-39` | 设计未实现 | — |

## 逐能力说明

### L-NET-01 接口 / bridge / zone

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-07`、`V-29`
- 后端：`/api/v1/network/interfaces`、`/api/v1/observability/overview`
- 说明：接口清单与 iflink/master/bridge_members/netns 已观察；zone 归属无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-NET-02 VLAN / overlay

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-07`
- 后端：无
- 说明：无 VLAN/overlay 管理 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-WAN-01 WAN link / 地址 / health

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-08`
- 后端：`/api/v1/wan/status`、`/api/v1/wan/config`、`/api/v1/wan/apply`
- 说明：WAN 配置与状态、多上联与 apply 已实现；逐上联 health 证据有限。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-WAN-02 PPPoE / pppd

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-08`
- 后端：`/api/v1/wan/status`、`/api/v1/wan/config`
- 说明：mode=pppoe 可配置；pppd 进程与协商细节无独立 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-01 DHCPv4 / LAN devices

- 模型：network（`network`）；覆盖：**已实现**
- 视图：`V-09`
- 后端：`/api/v1/lan/status`、`/api/v1/lan/leases`、`/api/v1/lan/config`
- 说明：LAN 状态、租约与配置已实现。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-02 DHCP boot / PXE / iPXE

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-10`
- 后端：无
- 说明：启动决策与 PXE/iPXE 服务无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-03 DHCP relay / ProxyDHCP

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-10`
- 后端：无
- 说明：relay 与 ProxyDHCP 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-04 TFTP / network boot delivery

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-10`
- 后端：无
- 说明：TFTP 交付无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-05 DHCP 租约持久化与恢复

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-09`
- 后端：`/api/v1/lan/leases`、`/api/v1/lan/status`
- 说明：租约文件 opened/enabled 与租约行已观察；DUID/损坏恢复无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-LAN-06 DHCP 事件与脚本钩子

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-09`、`V-10`
- 后端：无
- 说明：事件订阅与脚本钩子无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-IP6-01 PD / RA / DHCPv6

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-11`
- 后端：无
- 说明：IPv6 前缀、RA、DHCPv6 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-WIFI-01 WiFi

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-07`
- 后端：无
- 说明：WiFi 配置与状态无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-01 隔离 resolver / cache / listener

- 模型：dns（`dns`）；覆盖：**部分实现**
- 视图：`V-13`、`V-16`、`V-17`
- 后端：`/api/v1/dns/resolve`、`/api/v1/lan/status`
- 说明：解析查询与聚合计数器已实现；隔离视图、缓存逐项与监听面清单无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-02 DNS rule / redirect / facts

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-13`、`V-17`
- 后端：无
- 说明：规则、重定向与贡献投影无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-03 LAN hostname / mDNS

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-14`
- 后端：无
- 说明：本地名来源、租约主机名与 mDNS 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-04 权威服务与 AXFR

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-15`
- 后端：无
- 说明：权威区与 AXFR ACL 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-05 DNSSEC 验证（可选运行职能）

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-15`、`V-13`
- 后端：无
- 说明：DNSSEC 四态与信任锚无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DNS-06 EDNS 客户端元数据改写

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-13`
- 后端：无
- 说明：EDNS 注入策略与影响无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-ROUTE-01 policy-flow / route

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-12`
- 后端：`/api/v1/observability/routes`
- 说明：RPDB 规则、表、派生 FIB 与 lookup 已实现；策略流组无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-FW-01 firewall / MSS

- 模型：network（`network`）；覆盖：**设计未实现**
- 视图：`V-12`
- 后端：无
- 说明：防火墙规则与 MSS 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-NAT-01 NAT4 / NAT6 / static mappings

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-12`、`V-29`
- 后端：`/api/v1/lan/status`、`/api/v1/observability/overview`
- 说明：LAN 状态含 NAT 摘要；静态映射、会话表与 conntrack 无 API（未观察）。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-BPF-01 runtime / maps / TC / XDP

- 模型：resources（`resources`）；覆盖：**部分实现**
- 视图：`V-29`
- 后端：`/api/v1/lan/tcx-chains`、`/api/v1/observability/routes`
- 说明：TCX 链与路由表可观察；map 清单、XDP 与资源 claim 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-TPROXY-01 容器 TProxy / route-mode handoff

- 模型：resources（`resources`）；覆盖：**部分实现**
- 视图：`V-26`、`V-29`
- 后端：`/api/v1/proxy/status`
- 说明：接管与代理会话计数已观察；逐容器/逐流交接无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DOCKER-01 Docker管理 / 注册

- 模型：applications（`applications`）；覆盖：**设计未实现**
- 视图：`V-35`
- 后端：无
- 说明：Docker 管理、镜像、网络与注册无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-GEO-01 geo pipeline

- 模型：applications（`applications`）；覆盖：**设计未实现**
- 视图：`V-37`
- 后端：无
- 说明：geo/规则数据集无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-DDNS-01 DDNS / provider profiles

- 模型：applications（`applications`）；覆盖：**设计未实现**
- 视图：`V-36`
- 后端：无
- 说明：DDNS 任务与 provider 配置无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-CERT-01 ACME / certs

- 模型：tls（`tls`）；覆盖：**设计未实现**
- 视图：`V-21`
- 后端：无
- 说明：ACME 账户与证书材料、签发/续期/撤销无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-GW-01 HTTP(S) reverse proxy

- 模型：http（`http`）；覆盖：**设计未实现**
- 视图：`V-23`、`V-24`
- 后端：无
- 说明：反向代理规则、listener 与 reload 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-OBS-01 metrics / diagnostics

- 模型：diagnostics（`diagnostics`）；覆盖：**部分实现**
- 视图：`V-05`、`V-32`、`V-33`、`V-34`
- 后端：`/api/v1/observability/series`、`/api/v1/observability/overview`、`/api/v1/observability/stream`
- 说明：采样、历史、实时流与总览已实现；录制/回放无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-OPS-01 config / backup / DB / time

- 模型：management（`management`）；覆盖：**部分实现**
- 视图：`V-04`、`V-03`、`V-31`
- 后端：`/api/v1/network/interfaces/{id}/config`
- 说明：接口配置四视图已实现；备份导入、DB 迁移与系统时间无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### L-UI-01 auth / UI / WebSockets

- 模型：management（`management`）；覆盖：**已实现**
- 视图：`V-05`、`V-01`、`V-02`、`V-03`
- 后端：`/api/v1/auth/status`、`/api/v1/auth/session`、`/api/v1/auth/login`、`/api/v1/auth/bootstrap`
- 说明：会话认证、CSRF、TOTP、引导与远程恢复已实现；WebSocket/PTY 无 API。
- 来源：`docs/capability-matrix.md#Landscape 固定能力 ID`

### D-CAP-01 LAN / host TCP+UDP capture

- 模型：resources（`resources`）；覆盖：**部分实现**
- 视图：`V-26`、`V-29`
- 后端：`/api/v1/proxy/status`
- 说明：捕获计数（TCP/UDP 会话）已观察；捕获规则与逐流无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-HOOK-01 TCX / classic / cgroup

- 模型：resources（`resources`）；覆盖：**部分实现**
- 视图：`V-29`
- 后端：`/api/v1/lan/tcx-order`、`/api/v1/lan/tcx-chains`
- 说明：TCX 顺序与链可读写；classic/cgroup 与挂载失败细节无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-NS-01 namespace / Netkit / veth

- 模型：resources（`resources`）；覆盖：**设计未实现**
- 视图：`V-29`
- 后端：无
- 说明：namespace/Netkit/veth 管理无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-PATH-01 direct / proxy / return binding

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-12`、`V-29`
- 后端：`/api/v1/observability/routes`、`/api/v1/lan/status`
- 说明：路由投影与 LAN NAT 摘要可观察；逐路径绑定无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-MARK-01 marks / state ABI

- 模型：resources（`resources`）；覆盖：**设计未实现**
- 视图：`V-29`
- 后端：无
- 说明：mark 与连接状态 ABI 无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-RULE-01 rule language / kernel-user agreement

- 模型：network（`network`）；覆盖：**部分实现**
- 视图：`V-12`
- 后端：`/api/v1/observability/routes`
- 说明：内核 RPDB 规则可观察；规则语言、trace 与优化等价性无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-SNIFF-01 TLS/HTTP/QUIC metadata

- 模型：protocols（`protocols`）；覆盖：**设计未实现**
- 视图：`V-26`
- 后端：无
- 说明：嗅探与元数据提取无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-DNS-01 intercept / bind / transport

- 模型：dns（`dns`）；覆盖：**部分实现**
- 视图：`V-13`、`V-16`
- 后端：`/api/v1/dns/resolve`、`/api/v1/lan/status`
- 说明：查询路径与尝试已观察；监听面与 transport 配置无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-DNS-02 DNS rules / cache / bootstrap

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-13`、`V-17`
- 后端：无
- 说明：DNS 规则、缓存策略与 bootstrap resolver 无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-DNS-03 domain routing projection

- 模型：dns（`dns`）；覆盖：**设计未实现**
- 视图：`V-17`
- 后端：无
- 说明：域名路由投影与安装 epoch 无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-NODE-01 protocols / chains

- 模型：egress（`egress`）；覆盖：**部分实现**
- 视图：`V-18`
- 后端：`/api/v1/proxy/status`、`/api/v1/proxy/groups`
- 说明：节点数与组成员已观察；协议、链与凭据引用无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-TRANS-01 transport tuning

- 模型：egress（`egress`）；覆盖：**设计未实现**
- 视图：`V-18`
- 后端：无
- 说明：传输调优项与每协议适用性无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-SUB-01 subscription / provider

- 模型：egress（`egress`）；覆盖：**已实现**
- 视图：`V-20`
- 后端：`/api/v1/proxy/subscriptions`、`/api/v1/proxy/subscriptions/put`、`/api/v1/proxy/subscriptions/delete`、`/api/v1/proxy/subscriptions/refresh`、`/api/v1/proxy/status`
- 说明：订阅列表、读写、删除、刷新与 feed 状态已实现。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-GROUP-01 filters / selection / health

- 模型：egress（`egress`）；覆盖：**已实现**
- 视图：`V-19`
- 后端：`/api/v1/proxy/groups`、`/api/v1/proxy/groups/select`、`/api/v1/proxy/check`、`/api/v1/proxy/status`
- 说明：组、成员、选择、探测与健康计数已实现。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-OFFLOAD-01 optional TCP sockmap

- 模型：resources（`resources`）；覆盖：**设计未实现**
- 视图：`V-29`
- 后端：无
- 说明：sockmap offload 状态无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-RELOAD-01 reload / suspend / resume

- 模型：resources（`resources`）；覆盖：**设计未实现**
- 视图：`V-28`、`V-30`
- 后端：无
- 说明：reload/suspend/resume 生命周期无 API；operation 账本已存在。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-CFG-01 parser / includes / defaults / validation

- 模型：management（`management`）；覆盖：**部分实现**
- 视图：`V-31`
- 后端：`/api/v1/network/interfaces/{id}/config`
- 说明：接口配置层与 revision_scope 已实现；全局配置层、include 与默认值来源无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-API-01 native management / UI / auth

- 模型：management（`management`）；覆盖：**已实现**
- 视图：`V-03`
- 后端：`/api/v1/auth/status`、`/api/v1/auth/session`、`/healthz`
- 说明：管理 API、会话认证与 CSRF 已实现。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-OBS-01 traffic / flow / DNS / debug

- 模型：diagnostics（`diagnostics`）；覆盖：**部分实现**
- 视图：`V-05`、`V-32`、`V-33`、`V-26`
- 后端：`/api/v1/observability/series`、`/api/v1/observability/overview`、`/api/v1/observability/stream`
- 说明：流量、会话与 DNS 聚合计数已采样；逐流/规则/DNS cache 明细无 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-CLI-01 operations / tooling

- 模型：management（`management`）；覆盖：**已实现**
- 视图：`V-05`、`V-30`、`V-06`
- 后端：`/api/v1/operations`、`/api/v1/operations/{id}`
- 说明：operation 账本与 cli_equivalent 已实现。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### D-UNSUP-01 explicit unsupported

- 模型：management（`management`）；覆盖：**设计未实现**
- 视图：`V-06`
- 后端：无
- 说明：能力总账以静态清单显式标注不支持与设计未实现；后端无运行时能力目录 API。
- 来源：`docs/capability-matrix.md#dae 固定能力 ID`

### P-HOST-01 runtime/interface/签名

- 模型：extensions（`extensions`）；覆盖：**设计未实现**
- 视图：`V-27`
- 后端：无
- 说明：扩展宿主、签名与发布者信任无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### P-LIFE-01 动态替换

- 模型：extensions（`extensions`）；覆盖：**设计未实现**
- 视图：`V-27`、`V-28`
- 后端：无
- 说明：扩展运行代、引用与退役无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-REQ-01 HTTP示例：请求级TLS/提取/改写/出口

- 模型：http（`http`）；覆盖：**设计未实现**
- 视图：`V-24`、`V-25`
- 后端：无
- 说明：HTTP 交换与请求级处理链无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-TLS-01 CA信任逻辑子集与终结选择

- 模型：tls（`tls`）；覆盖：**设计未实现**
- 视图：`V-22`
- 后端：无
- 说明：CA 信任关系与终结配置无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-TRAFFIC-01 任意承载接入与有界分派

- 模型：protocols（`protocols`）；覆盖：**设计未实现**
- 视图：`V-26`
- 后端：无
- 说明：承载接入与分派无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-PROTO-01 协议专属识别、路由与改写

- 模型：protocols（`protocols`）；覆盖：**设计未实现**
- 视图：`V-26`、`V-25`
- 后端：无
- 说明：协议处理与改写无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-CRYPTO-01 合法升级及可选加密处理

- 模型：protocols（`protocols`）；覆盖：**设计未实现**
- 视图：`V-22`
- 后端：无
- 说明：协议升级与加密处理无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-LIFE-01 各协议处理版本与工作单位

- 模型：protocols（`protocols`）；覆盖：**设计未实现**
- 视图：`V-26`
- 后端：无
- 说明：工作单位与处理版本无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-APP-01 HTTP之外的真实应用闭环

- 模型：applications（`applications`）；覆盖：**设计未实现**
- 视图：`V-25`
- 后端：无
- 说明：应用宿主与业务视图无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

### A-ASSIST-01 MCP 与 Agent 智能协作

- 模型：assistance（`assistance`）；覆盖：**设计未实现**
- 视图：`V-38`、`V-39`
- 后端：无
- 说明：协作任务、授权与制作工坊无 API。
- 来源：`docs/capability-matrix.md#around 与新增应用能力`

## 统计

| 覆盖状态 | 数量 |
| --- | ---: |
| 已实现 | 6 |
| 部分实现 | 19 |
| 设计未实现 | 37 |
| 尚未核查 | 0 |
| 不支持 | 0 |

合计 62 条。
