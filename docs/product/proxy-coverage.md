# 透明代理设计验收账本

基线为 `3c87c0b`，按[设计](../design.md)、[能力矩阵](../capability-matrix.md)、[网络模型](../models/network/design.md)与[出口模型](../models/egress/design.md)静态审查。后续变更需另记提交和结果。P0 优先处理泄漏、错误归属和恢复，P1 补齐功能，P2 评估可选加速。优先级为本次审查建议。

表内模块名对应 [代理源码](../../crates/loimi-core/src/proxy/)。另见 [BPF](../../bpf/proxy/src/main.rs)、[DNS](../../crates/loimi-core/src/dns.rs)、[管理](../../crates/loimi/src/api.rs)、[VM](../../harness/product/proxy_smoke.py)、[双 WAN](../../harness/product/dual_dns_failure.py) 和[既有验收记录](v0.6.0-proxy.md)。测试入口只证明存在用例。本表未重跑这些用例，各行均有未闭合分支。

|编号|优先级|已有实现或证据入口|待实现或验证|
|---|---|---|---|
|D-CAP-01|P0|LAN 双栈 TCP/UDP → capture、VM|补 host/WAN、自发流量防回环、分片与 VLAN 场景，逐跳核对原目的与回包源|
|D-HOOK-01|P0|LAN TCX → capture、VM|核查挂载顺序、第三方冲突、设备重建和整组进程被杀后的归属恢复。classic/cgroup 适用性待裁定|
|D-NS-01|P1|客机借 netns 隔离测试|产品 netns、Netkit/veth 创建、重入、失效及清理尚无等价证据|
|L-TPROXY-01|P0|本机透明套接字与监听态校验 → BPF、VM|容器与 route-mode 交接、跨 WAN MTU 变化、回退元组碰撞需单测和抓包|
|D-PATH-01|P0|直连、代理、拒绝、指定接口 → runtime、VM|补内核直通与用户态差分、fullcone、UDP 五元组重用和跨代迟到包归属|
|D-MARK-01|P0|固定 mark、表与规则冲突检查 → capture|补冲突 mark 掩码、自身流量、跨版本 map ABI 和退役证据|
|D-RULE-01|P1|有序首匹配、CIDR、端口、协议和域名 → policy|补逻辑组合、进程、MAC、Geo、规则集、内核与用户态一致性|
|D-SNIFF-01|P0|HTTP Host、跨记录 TLS SNI 和单报文 QUIC v1/v2 Initial → sniff、quic|补跨报文、ECH 降级和真实浏览器差分|
|D-DNS-01|P1|LAN 解析与指定接口解析 → DNS、egress|补外部 DNS 截获与绕过、双栈、加密上游经代理的引导依赖和循环|
|D-DNS-02|P1|上游故障切换 → 双 WAN|补请求和响应双向分流、固定 TTL、缓存隔离、bootstrap 环与过期恢复|
|D-DNS-03|P0|域名规则消费首包嗅探 → policy|需实现或证明按视图维护 DNS 答案贡献，撤销同 IP 的贡献 A 时保留 B，见 NET-V10|
|D-NODE-01|P1|SOCKS4/4a/5、HTTP(S)、SS 三种 AEAD、Trojan/VLESS TCP 和 UDP、WebSocket、TCP 链 → transport、ss、remote_datagram、websocket|逐协议扩展 URI、认证、加密、插件、节点链，分别验证 TCP/UDP × IPv4/IPv6 与失败分支|
|D-TRANS-01|P1|HTTP obfs 和接口绑定 → ss、egress|补 TLS/uTLS、分片、MPTCP、UDP 跳端口、QUIC 拥塞及带宽，分开验证身份和复用|
|D-SUB-01|P0|六格式、缓存、账户、规则资源定时更新 → feeds、providers|本地 CLI 支持带版本编辑并重载，已验证撤销与离线恢复。管理 API 和 WebUI 编辑需本地显式授权和可写配置|
|D-GROUP-01|P1|主备、轮询、测速、过滤、手选锁定、超时与 NoAlive → policy、runtime|补亲和、证据借用、并发选择与恢复|
|D-OFFLOAD-01|P2|当前用户态转发 → runtime|可选 sockmap 加速需功能差分、回退与撤销测试|
|D-RELOAD-01|P0|运行中代理配置重载、失败回退、暂停恢复、TCP 旧连接保留 → runtime、reload_proxy|补多代并发、UDP 会话退休及内核资源回收差分|
|D-CFG-01|P1|KDL 校验及往返 → config|补默认值差分、引用与 include 范围、安全路径和冲突诊断|
|D-API-01|P1|鉴权读取、刷新、选择、重载、暂停恢复 → 管理|补增删改和并发版本|
|D-OBS-01|P1|会话、流量、节点和订阅错误摘要 → 管理|补逐次决策、DNS、结束原因及脱敏导出|
|D-CLI-01|P1|状态、配置校验、选择与运行时控制 → 管理|补单节点检查与脚本化错误码|
|D-UNSUP-01|P1|未知方法和插件拒绝 → feeds|逐个前缀验收，区分未支持、参数无效和运行失败，不静默忽略|

## 出口模型 §6 的逐项判据

|向量|优先级|基线判断及下次验收要求|
|---|---|---|
|EG-01|P1|六类状态分离。`borrow-dns-health` 显式开启后可借用同族主动 DNS 样本，`borrowed_dns_routes` 记录次数。待补逐关联来源查询和客机验证|
|EG-02|P0|显式节点可尝试，缺硬约束禁止及理由|
|EG-03|P1|多节点全部不可用时拒绝并计数，需核验跨协议和恢复窗口|
|EG-04|P0|订阅持久恢复和失败分类已有客机证据，需补资源跨代并发|
|EG-05|P1|缺签发方隔离、并发首绑、TTL 与老通道测试|
|EG-06|P0|HTTP CONNECT 凭据变化保留原通道且新连接改用新凭据，缺其他协议差分|
|EG-07|P0|缺改写后禁止 IP 与远端解析不可证明时的拒绝|
|EG-08|P0|缺每次回退前重校地址族、约束有效期和重新规划|
|EG-09|P0|[迟到 DNS 客机](../../harness/product/late_dns.py)验证错配和 22 秒后的回复均交付，超时计数一次，下一查询沿用原关联。仍需验证关闭后端口复用|
|EG-10|P1|已有半关闭测试，需逐适配器覆盖迟到回复与能力拒绝|
|EG-11|P1|缺同地址不同拨号器各自的缓存周期与失效证明|
|EG-12|P0|已按开始顺序过滤迟到观察，路由替换时取消旧探测。待补跨拨号器的依赖失效场景|
|EG-13|P1|跳过不支持 UDP 的节点，缺按链路逐跳拒绝及失败位置|
|EG-14|P0|同订阅串行刷新，缺跨配置代次乱序发布及退役验证|
|EG-15|P0|拒绝和断线防直连已有 VM，补拒绝不计节点失败与无探测断言|
|EG-16|P0|已发送后不自动重放，缺传输关闭和已发送字节证据|

## 后续验证

- [节点来源客机](../../harness/product/source_proxy.py)验证精确地址授权、离线重启、撤销和重新授权。离线重新授权时旧节点不会恢复。
- [探测撤销客机](../../harness/product/probe_revoke.py)在 8 个连接等待握手、4 个排队时替换订阅节点。旧连接关闭，旧端点未收到排队请求。
- [代理链客机](../../harness/product/chain_proxy.py)核对两跳各自的 407、失败跳数和阶段，以及管理响应的凭据隔离。

- D-SUB-01、D-API-01 已在隔离客机验证有效订阅、错误刷新、离线重启、选择成员、刷新后沿用名称和撤销。见[订阅恢复测试](../../harness/product/proxy_smoke.py)和[授权测试](../../harness/product/delegated_proxy.py)。仍需验证磁盘耗尽、缓存损坏和实际断电。
- D-DNS-03 已按客户地址和 DNS 服务代次记录 TTL 与同 IP 多个贡献。单元测试覆盖撤销和迟到应答。还需跨视图的客机端到端验证。
- EG-12 已按拨号开始顺序分配健康观察序号。HTTP 和 DNS 探测通过回环测试。仍需核对[上游曾出现的风险](../research/proxy-health-risks.md)。
- D-RULE-01 已支持本地授权的规则源和地理数据。Geo 数据仅验证合成样本，未覆盖属性过滤。已支持本地授权的 Fake IP 子网和订阅域名例外。[客机测试](../../harness/product/fake_proxy.py)覆盖 IPv4 合成、例外、TCP 和 UDP。重建隔离用模拟时钟验证，仍需真实重启验证。字段来源见[六格式统计](../research/subscription-fields.md)。

## 订阅专项

|优先级|场景|关闭要求|
|---|---|---|
|P0|缓存与撤销|在有效订阅后注入登录页、空组、超限、磁盘满、断电和重启。保持最后有效代，切换来源或删除订阅后禁止旧缓存复活。|
|P0|秘密与附带配置|URL、凭据、原文和节点秘密不得流入日志、状态或错误。远端规则、DNS 与脚本不得自行覆盖本地策略。|
|P1|账户信息|核对响应头与正文中流量、到期、缺失、冲突、无上限和过期状态。未知值与零分开。|
|P1|格式与身份|逐格式核对名称、标签、重复、排序、凭据版本、插件参数及未知字段。逐出站协议分开验证实际收发。|
|P1|资源与运营|覆盖文件路径安全、并发刷新、预算隔离、手动刷新和退避。确认健康样本与选择状态只由相同身份继承。|

保留[能力矩阵](../capability-matrix.md)中的全部细分组合、规范和差分要求。本表按能力 ID 及出口向量索引，未穷举协议参数的笛卡尔积。
