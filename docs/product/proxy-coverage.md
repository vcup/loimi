# 透明代理设计验收账本

基线为 `3c87c0b`，按[设计](../design.md)、[能力矩阵](../capability-matrix.md)、[网络模型](../models/network/design.md)与[出口模型](../models/egress/design.md)静态审查。后续变更需另记提交和结果。P0 优先处理泄漏、错误归属和恢复，P1 补齐功能，P2 评估可选加速。优先级为本次审查建议。

表内模块名对应 [代理源码](../../crates/loimi-core/src/proxy/)。另见 [BPF](../../bpf/proxy/src/main.rs)、[DNS](../../crates/loimi-core/src/dns.rs)、[管理](../../crates/loimi/src/api.rs)、[VM](../../harness/product/proxy_smoke.py)、[双 WAN](../../harness/product/dual_dns_failure.py) 和[既有验收记录](v0.6.0-proxy.md)。测试入口只证明存在用例。本表未重跑这些用例，各行均有未闭合分支。

|编号|优先级|已有实现或证据入口|待实现或验证|
|---|---|---|---|
|D-CAP-01|P0|LAN 双栈 TCP/UDP → capture、VM|[网关与 LAN 对照](../../harness/product/host_scope.py)验证相同目标 TCP、UDP 仅网关自身请求到达。[WAN 入站](../../harness/product/wan_entry.py)验证同目标 TCP 与 UDP 仅 LAN 命中拒绝。补分片与 VLAN 场景，逐跳核对原目的与回包源|
|D-HOOK-01|P0|LAN TCX → capture、VM|[首末挂载客机](../../harness/product/proxy_tcx.py)验证两个外部程序执行计数及 SIGTERM/SIGKILL 后链接保留。[设备客机](../../harness/product/proxy_device.py)验证删除、同名重建停机及地址变更存活。[双杀重启](../../harness/product/guard_restart.py)验证更改 IPv6 规则时拒绝恢复，恢复原规则后双栈可用。[外部同形路由](../../harness/product/guard_foreign.py)验证无归属证据时保留外部资源。classic/cgroup 适用性待裁定|
|D-NS-01|P1|客机借 netns 隔离测试|产品 netns、Netkit/veth 创建、重入、失效及清理尚无等价证据|
|L-TPROXY-01|P0|本机透明套接字与监听态校验 → BPF、VM|[不同 MTU 双路径](../../harness/product/wan_proxy_mtu.py)验证 IPv4 SOCKS5 两条关联交替收发，其中一条在途 MTU 1500→1280→1500。双向抓包核对每路 IP 总长依次为 1500、32 个 1270、1280、1500、38、1270。38 字节为空 UDP 负载，包数增加而明文字节数不变。均无分片，中继源端口不变，客户端回包保留原目标。[端口拒绝](../../harness/product/udp_refused.py)分别抓取 IPv4 与 IPv6 直连目标、SOCKS5 中继返回的 ICMP/ICMPv6 端口不可达，逐一核对外层地址与引用四元组。中继、目标地址族和失败端口类别（DNS 与普通 UDP）交叉共八组。直连拒绝不影响代理首选；中继拒绝后，只有同目标族同类别的新流走备用，其他三种组合仍走首选。再次访问故障类别仍走备用，旧包不重放。DNS 回包逐字节核对事务 ID 和根 NS 问题。[封装超限](../../harness/product/udp_oversize.py)验证 IPv4 UDP 65500 字节首包与后续包经 SOCKS5 加头后超限，失败计数为 2，正常小包仍走首选。容器与 route-mode 交接、跨 WAN 迁移、回退元组碰撞仍需验证|
|D-PATH-01|P0|直连、代理、拒绝、指定接口 → runtime、VM|[迟到包](../../harness/product/udp_late.py)验证同源端口重开且中继端口变化时旧应答未混入。补内核直通与用户态差分、fullcone 和中继端口复用|
|D-MARK-01|P0|固定 mark、表与规则冲突检查 → capture|[掩码客机](../../harness/product/mark_overlap.py)验证 IPv4/IPv6 优先掩码、默认查表、黑洞拒绝、仅输出接口及 ICMP 共存和第三方规则保留。补动态变更、自身流量、跨版本 map ABI 和退役证据|
|D-RULE-01|P1|有序首匹配、CIDR、端口、协议、DSCP、域名通配符和获准规则集 → policy、providers|[源端口差集](../../harness/product/exclude_source_port.py)验证 TCP/UDP 源端口排除与目标端口独立匹配。[端口差集](../../harness/product/exclude_port.py)验证多区间排除、源端口和协议同时匹配及后续规则。[地址差集](../../harness/product/exclude_address.py)覆盖四源四目标的 TCP/UDP 允许、排除与后续拒绝；[配置片段](../../crates/loimi-core/tests/proxy_port_sets.rs)验证双栈地址和端口组合往返。[双栈 DSCP 客机](../../harness/product/udp_dscp.py)验证同一源端口和目标按原始 UDP DSCP/ECN 实测允许与拒绝。补进程、MAC、其他复杂组合和内核与用户态一致性|
|D-SNIFF-01|P0|HTTP Host、跨记录 TLS SNI 和跨数据报 QUIC v1/v2 Initial → sniff、quic、[分片客机](../../harness/product/quic_split.py)|最多四包、40 毫秒、16 KiB。补 ECH 降级和真实浏览器差分|
|D-DNS-01|P1|LAN 解析与指定接口解析 → DNS、egress|[加密解析客机](../../harness/product/dns_tls.py)验证 LAN 指定 IP 的 DoT、证书名称不匹配返回 SERVFAIL 和零明文回退。[证书与时限](../../harness/product/dns_tls_failures.py)覆盖错误根证书及握手超时。[验证子查询](../../harness/product/dns_tls_proof.py)核对 DNSSEC 的 DS、DNSKEY 及普通查询使用同一加密上游。补外部 DNS 截获与绕过、双栈、加密上游经代理的引导依赖和循环|
|D-DNS-02|P1|上游故障切换 → 双 WAN、[节点解析客机](../../harness/product/node_dns_retry.py)验证 SERVFAIL 回退和权威 NXDOMAIN 停止|[本机引导客机](../../harness/product/dns_bootstrap.py)验证 LAN hosts 不改变网关自身节点拨号。[撤权客机](../../harness/product/dns_revoke_retry.py)验证旧视图收到 SERVFAIL 或截断响应后不重试备用 DNS 或 TCP。[缓存隔离客机](../../harness/product/dns_scope_cache.py)验证授权前、授权期间和撤权后同域名分别访问预期上游，5 次查询仅产生 3 次上游请求。[答复 TTL](../../harness/product/dns_ttl_cap.py)覆盖缺省、7 秒和 0 秒上限，保留网关缓存。[响应策略](../../harness/product/dns_response.py)验证接受、拒绝、双上游重查和单上游耗尽，只有最终接受的答复可缓存。[在途撤权](../../harness/product/response_revoke.py)验证迟到正答不会触发下一跳。[引导隔离](../../harness/product/bootstrap_scope.py)验证未授权的订阅引导地址零请求。[限期恢复](../../harness/product/dns_stale.py)验证超时、负答替换及窗口截止。[域名期限](../../harness/product/dns_fixed.py)验证缩短、到期重新查询和零秒禁用。补 bootstrap 环|
|D-DNS-03|P0|按客户端和 DNS 服务代次记录 TTL 与同地址贡献，见后续验证|[共享地址客机](../../harness/product/shared_dns.py)覆盖单客户端歧义、TTL 到期、重载撤销与重新解析。[双客户端客机](../../harness/product/client_dns.py)验证独立租约、同一目标和重载后角色交换|
|D-NODE-01|P1|SOCKS4/4a/5、HTTP(S)、SS 三种传统 AEAD、SS2022、VMess AEAD、TUIC v5、Hysteria2、Trojan/VLESS TCP 和 UDP、WebSocket、AnyTLS 双栈 TCP 和 UDP 回环、TCP 链 → transport、any_interop|[双栈 CONNECT](../../harness/product/dual_connect.py)验证同一 HTTP 出口的 IPv4 和 IPv6 目标及回包。链式代理限 TCP。补真实网络、认证失败和各协议组合的双栈验证|
|D-TRANS-01|P1|HTTP obfs、接口绑定、TLS 与 ALPN、WebSocket、HTTPUpgrade、单流 gRPC、VMess 遮罩与填充、AnyTLS 多路复用及填充 → ss、egress、any_session、any_padding|[MPTCP 客机](../../harness/product/mptcp.py)验证协商和授权。[双路径切换](../../harness/product/mptcp_failover.py)验证同一连接继续转发，[绑定限制](../../harness/product/mptcp_bound.py)阻止跨出口。补 uTLS、分片、UDP 跳端口、QUIC 拥塞及带宽。验证长期复用与异常退出|
|D-SUB-01|P0|六格式、缓存、账户、规则和节点来源独立刷新、版本化保存 → feeds、providers、sub_store|[双订阅客机](../../harness/product/parallel_feeds.py)验证一个来源下载阻塞及返回 503 时另一来源可切换出口且不显示错误，内存和磁盘版本均增至 2；仅失败来源显示 503，保留版本 1 和旧出口。[同订阅双源客机](../../harness/product/resource_pair.py)确认规则源、节点源先后返回 503 时均保留旧出口和逐字节相同的缓存，失败分类为 `provider`，主订阅 `last_http_status` 保持 `null`。每隔 60 秒仅重试两源，两者均成功后才切换出口并更新缓存。[撤销后冷启动](../../harness/product/cache_revoked_boot.py)分别在换源、删除后确认产品清理订阅及手选两份快照，强制终止 QEMU，再恢复原配置离线启动，旧节点未复活。第四次启动重新获取相同正文后，组恢复默认成员而非撤销前的手选。目录同步失败的重试通过本地注入验证；物理掉电验证仍待补充|
|D-GROUP-01|P1|主备、轮询、测速、过滤、手选锁定、受限 DNS 样本借用和 NoAlive → policy、runtime|[并发手选](../../harness/product/group_race.py)验证同版本请求仅一个成功，另一个返回 409，实际出口与成功成员一致。亲和见 EG-05，借用与恢复见 EG-01、EG-03|
|D-OFFLOAD-01|P2|当前用户态转发 → runtime|可选 sockmap 加速需功能差分、回退与撤销测试|
|D-RELOAD-01|P0|运行中代理配置重载、失败回退、暂停恢复、TCP 旧连接保留 → runtime、reload_proxy|[UDP 旧关联跨暂停和两次重载](../../harness/product/udp_reload.py)通过，[三代客机](../../harness/product/retire_flow.py)核对两次重载后各代独立回显、逐代关闭及网关持有的上游 TCP/UDP 套接字归零。[自然超时](../../harness/product/idle_dns.py)验证无回复 DNS 关联在 60 秒关闭，健康超时仅记一次|
|D-CFG-01|P1|KDL 校验及往返 → config|[配置冲突](../../harness/product/config_conflicts.py)验证重复节点、未知组成员和未知链路跳点重载返回 409，保留原有连接和新连接出口。[本地片段](../../harness/product/include_proxy.py)检查版本、只读保护与重载回退。[路径测试](../../crates/loimi-core/tests/proxy_include.rs)覆盖顺序、链接和嵌套限制。健康借用缺省与显式关闭行为一致|
|D-API-01|P1|鉴权读取、刷新、选择、重载、暂停恢复、本地授权的订阅增删改查与版本冲突拒绝 → 管理|[控制慢盘客机](../../harness/product/control_busy.py)验证手选和重载等待目录锁时转发存活。[并发编辑客机](../../harness/product/manage_race.py)核对两个同版本写入者等待同一目录锁，仅一个成功，另一个 409。目录锁持续占用时等待上限 2 秒，返回 503 且不写入。等待中外部编辑返回 409，撤权返回 403，保留外部内容。未覆盖不协作写入者在最后检查与重命名之间的竞争|
|D-OBS-01|P1|会话、流量、健康、最近 TCP 结束原因、链路失败与订阅错误摘要 → 管理|[决策客机](../../harness/product/decision_scope.py)验证直连、拒绝、代理、失败与最近 16 条脱敏记录。[DNS 来源](../../harness/product/decision_dns.py)验证歧义、过期与重载。[脱敏导出](../../harness/product/export_scope.py)验证命令行和鉴权接口一致、匿名访问拒绝。订阅 HTTP 503 时仅状态接口显示数字码，[隐私客机](../../harness/product/secret_scope.py)检查原因短语、响应头及正文中的合成敏感标记不进入状态、导出或控制台|
|D-CLI-01|P1|状态、配置校验、版本化订阅编辑、选择与运行时控制 → 管理|[本地节点检查](../../harness/product/node_check.py)验证 TCP 出口与权限。[UDP 检查](../../harness/product/check_udp.py)验证 DNS 实际出口、SERVFAIL 退出 1、成功退出 0。[中止检查](../../harness/product/check_pause.py)验证暂停及重载关闭在途请求，恢复后可用|
|D-UNSUP-01|P1|未知方法和插件拒绝 → feeds|[七轮刷新](../../harness/product/feed_reject.py)验证未知 URI 协议、未知 SS 插件和无效端口分别返回 unsupported_protocol、unsupported_plugin、invalid_node，旧快照和出口不变。[结构化刷新](../../harness/product/feed_structured.py)验证 Clash 未知协议、SIP008 未知插件、Clash 插件参数非法时的分类和旧出口保留。无法反序列化的结构仍按格式错误处理|

## 出口模型 §6 的逐项判据

|向量|优先级|基线判断及下次验收要求|
|---|---|---|
|EG-01|P1|[六类状态单测](../../crates/loimi-core/src/proxy/policy.rs)逐类检查迟到结果与刷新继承。[双栈 TCP](../../harness/product/dual_tcp_health.py)验证 HTTP 502 仅切换故障族；[双栈 UDP](../../harness/product/dual_udp_health.py)分别拒绝四类 SOCKS5 关联，验证仅故障族的相应端口类别切换。UDP/53 使用合成载荷，验证被动选路而非主动 DNS 探测。`borrow-dns-health` 显式开启后可借用同族主动 DNS 样本，`borrowed_dns_routes` 记录次数。[授权对照客机](../../harness/product/borrow_health.py)验证网关就绪后首次探测，关闭借用时拒绝，开启后仅经主动 DNS 成功节点回显。另验证两节点均完成握手后各遇一次 UDP 中继端口拒绝，关闭借用时第三条流拒绝，开启时仅第三条流经有主动样本的节点回显。核对拒绝次数、上传下载包数、状态与脱敏导出的逐条借用标记，失败及未授权决策均为 false。[样本更新对照](../../harness/product/borrow_invalidate.py)在同一配置代、普通 UDP 仍处于冷却时比较第二轮主动探测：匹配的 SERVFAIL 使原样本失效，下一流被拒绝且两端零新连接；续期成功则再次借用并收到回包。完整重载仅移除主动探测、保留节点和借用授权后，两节点再次冷却时旧代样本不再可借用。[策略单测](../../crates/loimi-core/src/proxy/policy.rs)核对 120 秒到期前一纳秒与到期时刻，双栈被动成功不延长样本，过期后本地组与导入组均拒绝。[订阅目录单测](../../crates/loimi-core/src/proxy/runtime.rs)核对重排与用量变更保留借用，换端口或密码后旧样本及旧探测迟到成功均不生效。|
|EG-02|P0|[显式节点回环](../../crates/loimi-core/src/proxy/runtime.rs)验证冷却期仍尝试 SOCKS5 握手，禁止端点后返回 `endpoint_denied` 且监听端零连接。[同身份断电恢复](../../harness/product/cache_selected_boot.py)验证主订阅离线时只有手选备用端收到 LAN 客户端的 CONNECT 并回包。订阅手选记录从磁盘恢复后，在冷却期间保留选择，禁止端点后返回相同错误，未向其他成员回退|
|EG-03|P1|[双节点客机](../../harness/product/pool_recovery.py)验证两节点全部失败后，TCP 和 UDP 在 30 秒冷却期内拒绝并累计四次 `no_alive`，无额外拨号，期满恢复回显|
|EG-04|P0|[四代客机](../../harness/product/stale_refresh.py)在第二至四代保持主订阅 URL 和正文不变，依次仅授权节点源、仅授权规则源、全部撤权。两源仅在各自获授权时请求一次。[拒绝客机](../../harness/product/feed_reject.py)验证 HTTP 200 登录页及全部节点无效保留原快照和出口。另一组依次返回 403、429、503、302、401，逐轮核对 `download` 分类、数字状态码、快照不变和旧出口实际回包。恢复 200 后清空错误并切换到新出口。[重名刷新](../../harness/product/name_collision.py)验证五次标签冲突均保留快照及旧出口，同端点异名可恢复发布。|
|EG-05|P1|[亲和状态机](../../crates/loimi-core/src/proxy/affinity.rs)验证签发方隔离与并发首绑。[客机](../../harness/product/strict_affinity.py)验证本地组固定期限、重载、节点删除及旧通道保留。跨进程绑定和远端组不在当前范围|
|EG-06|P0|[轮换客机](../../harness/product/credential_proxy.py)验证原生 JSON 刷新为带内外 UTF-8 标记、分行且无填充的 URL 安全 Base64 后，HTTP CONNECT 和 SOCKS5 同节点换密码时新连接逐字节使用新凭据、旧连接继续双向收发。两种协议分别覆盖旧目标和新目标的 IPv4/IPv6 四种组合，校验 CONNECT 请求行或 SOCKS5 地址类型与目标字节。IPv6 节点另测 IPv4 到 IPv6 及反向的目标切换，订阅源使用 IPv4。两种节点共 12 组，均在同一 WAN 上验证。[迟到空响应](../../harness/product/rotation_health.py)在 IPv4 上分别轮换 HTTP、SOCKS5 的首选或备用凭据，订阅发布后原首选才返回空响应。换首选时新首选不被冷却，仅换备用时原首选失败仍生效，下一流走新备用；旧流上传和刷新各 3 字节、零下载，结束为 `unexpected_eof`；新流上传和刷新各 5 字节、下载 3 字节，结束为 `completed`，累计上传 8、下载 3 字节。[AnyTLS 回环](../../crates/loimi-core/src/proxy/mux_revision.rs)验证同凭据复用、换密后新握手及旧流存活。[VLESS 换代](../../harness/product/vless_swap.py)验证同名同地址替换 UUID，新旧流交替收发。其他协议仍待验证|
|EG-07|P0|[客机对照](../../harness/product/deny_fake.py)验证 Fake IP 还原后禁止目标的 TCP 和 UDP 零外发。[HTTP CONNECT](../../harness/product/target_proof.py) 验证允许时使用本地还原的数字地址，禁止时代理和目标均无连接。[URI 订阅客机](../../harness/product/feed_matrix.py)验证 SOCKS4、SOCKS4a、SOCKS5、HTTP 数字目标握手与回显，其余协议待核对|
|EG-08|P0|[双栈回退](../../harness/product/deny_fallback.py)验证 IPv4 主节点返回 502 后切到 IPv4 或 IPv6 备用节点，以及 IPv6 主节点返回 502 后切到 IPv4 备用节点。允许时均回显，禁止时备用 IP 零包。[暂停与重载](../../harness/product/revoke_pending.py)取消待握手请求。绑定接口的本地解析器分别仅返回 A 或仅返回 AAAA，两种地址族均验证允许与禁止。同一域名第二次解析换到禁止地址时，目标零包，客户端从恢复的主节点取得不同回显。暂停时钟验证 Fake IP 租期限制 TCP 与 UDP 待拨号及回退，续租只延长新计划，缩短租期及时取消待连接。[短租期客机](../../harness/product/fake_lease.py)验证过期后备用端零拨号|
|EG-09|P0|[迟到 DNS 客机](../../harness/product/late_dns.py)验证错配和 22 秒后的回复均交付，超时计数一次，下一查询沿用原关联。[端口复用客机](../../harness/product/udp_reload.py)验证控制连接关闭后复用客户端五元组，旧中继迟到包不交付。已分别验证不同中继端口、复用同一中继套接字。强制网关侧端口复用已复现旧包串流。修复后，唯一可用端口受保护时关闭控制流，不向中继发送新包。端口范围恢复后新关联正常收发|
|EG-10|P1|[半关闭客机](../../harness/product/late_stream.py)验证 HTTP CONNECT 和 SOCKS5 在上游收到 EOF 后延迟回复。[反向半关闭](../../harness/product/late_reverse.py)验证相同两种协议上游先发 EOF 后仍能上传，包括零字节响应。空响应即时反馈节点健康，待上传结束才报告 `unexpected_eof`；真实 I/O 错误仍立即结束转发。[停机客机](../../harness/product/late_stop.py)保持客户端写端打开，验证网关退出、TCX 清理及保留的 IPv6 观察链路收到 EOF；不承诺已撤销地址的链路能送达 FIN。[SOCKS4 与 SOCKS4a](../../harness/product/late_socks.py)验证 IPv4 目标双向半关闭；[明文 VLESS TCP](../../harness/product/late_vless.py)通过 IPv4 节点验证双栈目标在 LAN 先关闭写端后迟到回复、上游先关闭写端后延迟上传。[双跳 CONNECT 客机](../../harness/product/late_chain.py)验证终点收到 EOF 后回包及客户端收到 EOF 后延迟上传，两种方向均核对双跳路径。[HTTPS CONNECT 回环](../../crates/loimi-core/src/proxy/tls.rs)使用测试信任根，验证 IPv6 目标双向半关闭。服务端发送部分数据后直接关闭 TCP 写端、不发 TLS 关闭通知时，客户端保留已读字节并报告 `UnexpectedEof`；未覆盖正式二进制的公共根握手。其他适配器需逐项验证|
|EG-11|P1|[同址拨号器](../../harness/product/dial_cycle.py)验证一方 TTL 到期换址，另一方连续两次复用原地址。[零 TTL](../../harness/product/dial_zero.py)逐次重查。[失败驱逐](../../harness/product/dial_failure.py)验证单节点失败后独立重查，另一节点继续命中。状态计数区分过期与失败。[主动探测](../../harness/product/dial_health.py)间隔 30 秒，TTL 15 秒，两轮均由探测解析、用户复用，第二轮切换出口|
|EG-12|P0|已按开始顺序过滤迟到观察，路由替换时取消旧探测。[同代取消客机](../../harness/product/probe_cancel.py)确认订阅发布前尚在等待的探测连接在发布后关闭，成功计数仍为 1，失败计数仍为 0。拒绝空订阅的对照保留在途探测，原连接完成后成功计数增至 2。[逆序 TCP 客机](../../harness/product/late_health.py)让同一首选节点两条流逆序完成：新成功后旧失败仍走首选，新失败后旧成功仍走备用，均核对第三条流到达的实际端口。双 SOCKS5 回环及[隔离客机](../../harness/product/borrow_health.py)验证共享目标返回 SERVFAIL 后客户端仍能查询另一 DNS 目标。匹配查询的 SERVFAIL 计入探测失败并清除旧延迟样本，保留既有冷却状态。[静默客机](../../harness/product/dns_silence.py)验证不同端点的双 SOCKS5 查询同目标超时后其他 DNS 仍可用，回环验证同端点别名及另有成功时保留故障判定。[探测轮转](../../harness/product/probe_fairness.py)验证两次重载中断后覆盖 24 个节点。[跨协议客机](../../harness/product/cross_health.py)验证 SOCKS5 和 VLESS 共享 DNS 目标静默后，两种首选顺序均可访问独立 DNS 目标|
|EG-13|P1|[UDP 链客机](../../harness/product/chain_udp.py)验证第二跳不支持时拒绝并记录位置，首跳零连接。[三跳客机](../../harness/product/chain_refusal.py)验证首跳、中间跳和组合拒绝，各跳与目标 TCP、UDP 零流量。各跳都支持时仍拒绝链式 UDP，记录首跳组合限制|
|EG-14|P0|退役会中止尚在等待域名的 TCP 与 UDP 探测。[运行时测试](../../crates/loimi-core/src/proxy/runtime.rs)验证相同内容及编译失败的候选释放独占账户引用，旧路由未退役。双 SOCKS5 回环验证切换后旧路由对象释放，新连接走 B、原连接经 A 双向收发，A 收到 EOF 后 B 仍可用。同订阅串行刷新。[同名资源隔离](../../harness/product/identity_binding.py)验证两订阅同名节点和资源的刷新、独立快照和离线出口。[迟到下载客机](../../harness/product/stale_refresh.py)逆序释放第三代规则源、第二代节点源和第一代主订阅响应，确认第四代出口不变、唯一快照逐字节不变且不含旧资源正文，离线重启仍使用第四代出口|
|EG-15|P0|拒绝和断线防直连已有 VM，双栈 TCP/UDP 拒绝路径已断言不拨号、不生成节点健康观察。同一 DNS 目标的独立 SOCKS5 探测成功后，被拒客户端请求未改变观察次数、延迟样本或探测计数。SOCKS5 握手静默 5 秒后返回 `transport_failed`，可达的目标监听端零连接|
|EG-16|P0|已发送后不自动重放。[重载客机](../../harness/product/reload_proxy.py)验证关闭原因和隧道刷新字节。上游空响应半关闭后重载为拒绝策略，新连接被拒绝，旧连接仍可上传，最终累计写入和刷新各 30 字节。[复位客机](../../harness/product/partial_close.py)验证首跳读到 7 字节后复位，未关闭写端时记录写入 7、刷新 0；客户端半关闭且首跳确认 EOF 后复位时记录写入 7、刷新 7。两种情况均记录 reset，只有一次拨号，备用、重拨和直连均无连接。明文 VLESS 响应头缺少一个声明的附加字节时记录 `unexpected_eof`，已刷新 7 字节，下载 0 字节，也不重放。远端应用收件没有通用回执|

## 协议回环与互通证据

以下增量核对至 `7456ab6`。六份真实订阅均为传统 SS 节点，另见[新增协议的导入字段](../research/subscription-fields.md)。

- [VMess AEAD](../../crates/loimi-core/src/proxy/vm_interop.rs) 的 V2Fly 互通测试使用 IPv4 回环入口，目标覆盖 IPv4、IPv6 的 TCP 和 UDP。设置 `LOIMI_VMESS_SERVER` 后运行 `cargo test -p loimi-core --lib vm_interop -- --ignored`。该用例未覆盖 TLS 与 WebSocket 组合。
- [SS2022 回环](../../crates/loimi-core/src/proxy/ss2022_tests.rs)覆盖 TCP 收发、UDP 重放和会话错配，尚需独立服务端互通及长时密钥变更验证。
- [TUIC v5](../../crates/loimi-core/src/proxy/tuic_tests.rs) 和 [Hysteria2](../../crates/loimi-core/src/proxy/hy_tests.rs) 使用本地模拟服务端验证 QUIC 上的 TCP 半关闭和 UDP 收发。前者检查错误关联和来源，后者检查 HTTP/3 认证状态 233、UDP 授权及乱序回复。每次拨号独占连接，暂不支持代理链。另以 sing-quic v0.5.3 [验证 TUIC](../../crates/loimi-core/src/proxy/tuic_interop.rs) 的 IPv4、IPv6 [回环入口](../../harness/product/tuic-loopback/main.go)及双栈目标的 TCP 与原生 UDP 收发（每个地址族目标连续往返 32 个 1232 字节报文），以[官方 Go 核心](../../crates/loimi-core/src/proxy/hy_interop.rs)分别监听 IPv4 和 IPv6 回环地址，每个 Hysteria2 节点验证双栈目标、2000 字节 UDP 和错误凭据。旧测试服务端若限定 `udp4`，需按测试源码中的 `udp` 监听方式重新构建。仍需双栈外网、丢包与跨 WAN 验证。

## 后续验证

- [V2Fly 互通](../../crates/loimi-core/src/proxy/vm_interop.rs)在 `09e9120` 验证两种加密和三种分块组合，覆盖双栈 TCP 和 UDP。HTTPUpgrade、gRPC 单流仅验证独立模拟端。
- D-NODE-01、D-TRANS-01 的[官方 Go 服务端回环](../../crates/loimi-core/src/proxy/any_interop.rs)分别以 IPv4 和 IPv6 回环地址连接 AnyTLS 节点，核对入口和服务端连接的实际地址。每个节点在同一 TLS 会话内访问 IPv4 和 IPv6 TCP、UDP 目标。两条 UoT v2 流并行，反序返回以核对隔离。测试服务端只调整证书加载，需设置 `LOIMI_ANYTLS_SERVER` 后运行 `cargo test -p loimi-core --lib any_interop -- --ignored`。普通测试默认跳过。回环结果不覆盖公网链路、跨 WAN 重连或长期负载。详见[产品指南](proxy.md)。
- [Fake IP 冷启动客机](../../harness/product/fake_reboot.py)在同一 ext4 磁盘上分配 `198.18.0.1–3`，强制停止 QEMU 后重启分配 `198.18.0.4–6`，启动 ID 不同。两次均无外网，使用客机内合成 DNS 上游。
- D-SUB-01 的 `node-provider-url` 只授权精确 URL。节点来源默认随主订阅刷新，设置非零 `interval` 后独立调度，最短 60 秒。[独立刷新客机](../../harness/product/node_interval.py)核对主订阅未到期时仅拉取节点来源并切换实际出口。[启动解析客机](../../harness/product/node_resolver_wan0.py)覆盖 WAN 启动期间的指定接口解析。
- D-API-01 的订阅管理默认关闭。`fa15c51` 加入[管理授权客机](../../harness/product/manage_subscriptions.py)和 WebUI 编辑。启动时本地 `manage-subscriptions #true` 与有效令牌缺一不可。在线重载不能开启权限。磁盘撤销授权或更改令牌后，旧令牌无法继续编辑。客机检查 401、403 和文件版本冲突 409。CLI 本地编辑依赖文件权限。保存后需显式重载，整份配置的摘要与运行代次、组选择版本分开。

- [节点来源客机](../../harness/product/source_proxy.py)验证精确地址授权、离线重启、撤销和重新授权。离线重新授权时旧节点不会恢复。
- [探测撤销客机](../../harness/product/probe_revoke.py)在 8 个连接等待握手、4 个排队时替换订阅节点。旧连接关闭，旧端点未收到排队请求。
- [代理链客机](../../harness/product/chain_proxy.py)核对两跳各自的 407、失败跳数和阶段，以及管理响应的凭据隔离。

- D-SUB-01、D-API-01 已在隔离客机验证有效订阅、错误刷新、离线重启、选择成员、刷新后沿用名称和撤销。见[订阅恢复测试](../../harness/product/proxy_smoke.py)和[授权测试](../../harness/product/delegated_proxy.py)。[目录锁客机](../../harness/product/cache_busy.py)验证快照写入等待时新旧连接转发、超时保留和下次恢复。[空间不足客机](../../harness/product/cache_enospc.py)仅留一个可用页，确认 ENOSPC 后旧快照逐字节不变、临时文件回收、释放空间后更新成功。[损坏快照客机](../../harness/product/cache_corrupt.py)验证正文仍可解析但校验不符时，离线重启不发布节点，联网后恢复。[客机异常停机](../../harness/product/cache_cold_boot.py)分别在落盘成功及后续刷新返回 429 时强制终止 QEMU；离线重启后快照摘要、抓取时间与版本不变，旧 HTTP 状态码不跨启动保留。独立测试进程在临时快照同步后、重命名前退出，重启后仍读取旧版，下次写入回收校验通过的同身份暂存文件。截断文件、链接及其他不可验证文件保留。仍需验证写入过程中物理掉电。
- D-DNS-03 已按客户地址和 DNS 服务代次记录 TTL 与同 IP 多个贡献。单元测试覆盖撤销、迟到应答、冲突 CNAME 和跨客户端满表回收。额外保留最多 4096 个键的摘要和序号，超出时保守抑制不确定提示。
- EG-12 已按拨号开始顺序分配健康观察序号。HTTP 和 DNS 探测通过回环测试。仍需核对[上游曾出现的风险](../research/proxy-health-risks.md)。
- D-RULE-01 已支持本地授权的规则源和地理数据。Geo 数据仅验证合成样本。[属性客机](../../harness/product/geo_attr.py)验证获准直连和其他属性拒绝，DNS 单测覆盖正反属性与上游授权交集。已支持本地授权的 Fake IP 子网和订阅域名例外。[客机测试](../../harness/product/fake_proxy.py)覆盖 IPv4 合成、例外、TCP 和 UDP。[真实断电重启客机](../../harness/product/fake_reboot.py)验证新分配地址与上一轮不重叠、重启后重复查询结果稳定，且 `bypass.test` 仍返回真实地址。重启后客户端通过新分配的 `origin.test` 合成地址完成 TCP 和 UDP 回显，独立上游无 LAN 回程，两个协议均观察到 WAN 源地址 `192.0.2.2`，客户端核对 UDP 回包源为合成地址。两轮均解析 `origin.test`，第二轮先向首轮实际地址发起 TCP、UDP 请求，旧地址不能回显，再验证新地址正常收发。该测试不证明旧连接跨重启存活。字段来源见[六格式统计](../research/subscription-fields.md)。

## 订阅专项

|优先级|场景|关闭要求|
|---|---|---|
|P0|缓存与撤销|在有效订阅后注入登录页、空组、超限、磁盘满、断电和重启。保持最后有效代，切换来源或删除订阅后禁止旧缓存复活。|
|P0|秘密与附带配置|URL、凭据、原文和节点秘密不得流入日志、状态或错误。远端规则、DNS 与脚本不得自行覆盖本地策略。|
|P1|账户信息|[账户客机](../../harness/product/account_fields.py)逐步核对未知、缺失、部分用量、零用量、单向耗尽、溢出、正常耗尽和补充后的 API 与出口。正文与头部冲突由 metadata 单测覆盖。|
|P1|格式与身份|逐格式核对名称、标签、重复、排序、凭据版本、插件参数及未知字段。逐出站协议分开验证实际收发。|
|P1|资源与运营|覆盖文件路径安全、并发刷新、预算隔离、手动刷新和退避。确认健康样本与选择状态只由相同身份继承。|

保留[能力矩阵](../capability-matrix.md)中的全部细分组合、规范和差分要求。本表按能力 ID 及出口向量索引，未穷举协议参数的笛卡尔积。
