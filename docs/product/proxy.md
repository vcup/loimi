# LAN 透明代理

命令行完整语法见[CLI 命令参考](cli.md)。在已经能工作的[网关](gateway-quickstart.md)配置顶层添加下面的 `proxy` 块。用真实节点和订阅地址替换示例值。配置文件权限设为 `0600`，保密保存订阅链接和节点凭据。

```kdl
proxy {
    node "edge" { protocol "socks5"; host "192.0.2.2"; port 1080; }
    node "web" { protocol "http"; host "192.0.2.3"; port 3128; }
    group "pool" { strategy "fallback"; member "web"; member "edge"; }
    subscription "remote" { url "https://example.com/nodes"; interval-secs 600; }
    rule { destination "10.10.0.0/16"; action "direct"; }
    rule { network "tcp"; domain-suffix "example.org"; action "group:remote"; }
    rule { network "tcp"; port "80-443"; action "group:pool"; }
    rule { network "udp"; action "node:edge"; }
    default "reject"
}
```

用 `loimi serve --start-lan` 随网关启动。需要 Linux TCX、透明套接字、双栈策略路由和 iproute2。路由清理子进程依赖 `/bin/sh`。代理捕获使用固定标记 `0x4c50` 和协议号 `196`，路由表与规则优先级在启动时从空闲值中分配：优先使用表 19536 和优先级 100，被外部规则或路由占用时改用 19635–40999 中的空闲表和不超过 100 的最大空闲优先级。排在前面的重叠规则（包括重叠的标记掩码、黑洞规则和指向含默认路由的表的规则）会把守卫规则前移到其之前；没有可用表或没有更早的空闲优先级时，保留外部规则和路由，跳过代理捕获并继续运行网关（LAN、WAN 和管理面仍可用），`/api/v1/proxy/status` 与 WebUI 报告代理不可用（`unavailable`，含 `reason` 和 `error`），不会显示为普通已停用。实际分配的守卫身份见状态的 `route_guard`。运行期间订阅双栈策略规则和路由变化，每 250 毫秒合并检查通知，发生变化时重新核对冲突与已安装的规则、路由快照。确认冲突、快照不一致或无法复核时，只停止代理并清理自有资源，不覆盖外部规则，网关继续运行；包级收发错误、监控或地址刷新失败按可重试处理，计入 `runtime_retryable_errors` 并在有界退避后重试，`last_runtime_error` 给出最近一次分类信息。子进程完成安装或接管后分别记录两族实际分配身份对应的默认路由和规则快照；退出清理时若对应查询失败或输出变化，则保留该项待人工核实，仍清理其余匹配项。读取与删除不是原子操作，完全相同的替换也不能区分。此检查不是同步拦截：仍有检测窗口，不保证发现两次检查之间已经撤回的变更，也不覆盖所有更具体的路由前缀。`proxy` 内的 `tcx-order "first"` 将捕获程序插入 LAN 入站链首位，缺省 `last` 追加到末尾。它与 WAN 的 `lan.tcx-order` 独立，修改需重启网关。状态中的 `tcx_order` 表示启动时的插入策略，不代表此后其他程序加入后的实时位置。每 250 毫秒检查 LAN 捕获程序和链接 ID。挂载丢失或查询失败时只停止代理并尝试清理双栈策略路由，不自动接管同名新设备。每 250 毫秒同步本机地址，变更到生效之间有短暂延迟。主进程退出时由子进程清理路由，同时强杀两者可能留下路由。重启时先取得 `/run` 下的排他锁，核对本次系统启动、网络命名空间、LAN 名称和接口索引，以及安装成功后保存的双栈路由与规则快照。缺少记录、资源不全或快照不符时不启用代理，网关保持运行并报告不可用。外部程序逐项重建完全相同的资源后无法仅凭快照区分，运行期间也应避免其他管理程序修改这些资源。只启动管理服务不会接管流量。删除整个代理块并重启可停用。

802.1Q 网络将 LAN 配在已经创建的 VLAN 子接口上；不能假定挂在父接口就会接管所有标签。对进入透明代理分类的普通单播流量，IPv4 TCP/UDP 分片、IPv6 分片头不会送入代理重组，也不按 `direct` 放行。较大的 UDP 报文可能因此无回复；入口丢弃不计为代理发送时的 `udp_message_too_large`。

## 选择出口

按书写顺序取第一条匹配的规则，单条规则的条件要同时满足。`source` 与 `destination` 接受 IP 或 CIDR。可重复写 `exclude-source` 和 `exclude-destination`，从相应的地址范围中排除单个 IP 或网段。源或目标命中任一排除项就继续检查下一条规则。IPv4 和 IPv6 分开匹配，`0.0.0.0/0` 不会排除 IPv6。

`port` 匹配目标端口，上例包含 80 到 443 的全部端口。`source-port` 匹配客户端发起连接时的源端口。两者都接受单个端口或闭区间，例如 `source-port "40000-40010"`。同时指定时，源端口和目标端口都要匹配。可重复写 `exclude-port "80"; exclude-port "443-445";`，从目标端口范围中排除这些端口。未指定 `port` 时从所有目标端口中排除。`exclude-source-port` 同样可重复填写，只排除客户端源端口，例如 `exclude-source-port "5000-5010"`。命中任一排除区间就继续检查下一条规则，不直接拒绝。`direct` 由网关连接目的端。`reject` 终止转发。节点失败不会隐式切换为直连。

本地 UDP 规则可按客户端原始报文的 DSCP 选路，例如 `rule { network "udp"; dscp 46; action "group:remote"; }`。`dscp` 接受 0 到 63 的整数，必须显式指定 `network "udp"`。IPv4 和 IPv6 均忽略 ECN 两位。启用此条件后，同一客户端向同一目标发送不同 DSCP 的数据报时分别选路；缺少标记时拒绝该报文。客户端可以自行设置标记，请勿将其作为身份凭据。

TCP 可从 HTTP Host 或 TLS ClientHello SNI 获取域名。QUIC v1/v2 Initial 最多合并四个数据报里的 CRYPTO 片段，总等待上限 40 毫秒。检测到 ECH 扩展时忽略外层 SNI，包括无法区分的 GREASE。TCP 收齐首个 ClientHello 后即结束域名探测，即使没有可用名称也不等待下一条握手。`domain` 匹配完整名称，`domain-suffix` 匹配域及其子域。没有可识别域名时，TCP 和 UDP 均可使用当前客户端的 DNS 记录。域名由客户端提供，不宜作为访问授权依据。

HTTP CONNECT 仅用于 TCP。SOCKS5 支持 TCP 和 UDP，UDP 需要上游支持 UDP ASSOCIATE。认证时在节点内同时指定 `username` 和 `password`。两种代理握手均不提供传输加密，应使用可信网络。`fallback` 按顺序选择成员，`round-robin` 轮换起点，失败节点按传输协议暂时降级。成员全部冷却时按冷却最早到期的顺序最多尝试 2 个候选（单成员组始终尝试），全部失败才记一次 `no_alive`。

节点和订阅可用 `interface` 绑定 Linux 出口网卡。使用域名时同时指定 `resolver`，填写 DNS 服务器 IP 和端口。绑定失败会报错，节点组仍可尝试下一个成员。省略绑定时按系统路由选路。订阅内的节点继承本地订阅设置。

```kdl
subscription "remote" {
    url "https://example.com/nodes"
    interval-secs 600
    interface "wan1"
    resolver "192.0.2.53:53"
}
```

节点组按目标 IPv4、IPv6 分别记录 TCP、UDP 53 和其他 UDP 的健康与轮询位置。全部成员冷却时按冷却最早到期的顺序最多尝试 2 个候选（单成员组始终尝试），全部失败才计一次 `no_alive`。TCP 发出数据后 20 秒没有首个响应会降低后续选路优先级，原连接继续等待，迟到响应可以恢复健康。已经发送的业务数据不会自动重放。UDP 53 首个有效查询等待 20 秒后仍无匹配回复时，降低后续选路优先级并记录一次超时。原关联仍接收迟到回复，空闲 60 秒后结束。SOCKS5 UDP 关联结束后，当前进程在 60 秒内避免复用同一网关源地址端口和中继地址端口组合。最多尝试 8 个端口，无法分配时拒绝建立关联。中继握手成功后，如果本地 UDP 端口被占满或找不到安全的源端口，会继续尝试其他候选，不降低节点健康；最终因此失败时记录 `relay_port_unavailable`，不代表远端拒绝。保护记录达到 65536 条后，新增记录按源端口跨中继保护。进程重启或保护期结束后，协议本身无法区分相同地址端口组合上的迟到回复。普通 UDP 允许单向传输。IPv4 和 IPv6 共享 256 个 UDP 关联名额。满载时已有流仍可收发；释放名额后，任一地址族都能通过下一份报文申请，不会补发先前被拒绝的报文。暂停期间不接受新流，也不计为容量拒绝。状态中的 `traffic.udp_capacity_rejections` 记录满载时被拒绝的新流报文数，`traffic.udp_queue_full_drops` 记录单流 4 包队列已满时的丢包数。

UDP 传输接口接收时，如果调用方缓冲区不足，会消费当前报文并返回 `EMSGSIZE`，不会交付截断前缀。调用方可以继续读取下一包。接收缓冲不足不计入下述发送计数。

代理状态顶层的 `udp_direct_refused` 和 `udp_relay_refused` 分别统计直连 UDP 与 SOCKS5 中继关联在发送或接收时返回的 `ECONNREFUSED`。异步错误可能在后续操作才报告，计数不等于 ICMP 报文数。中继拒绝不代表原目标拒绝；当前关联结束，已发送的报文不重放。

代理状态顶层的 `udp_message_too_large` 统计 UDP 发送明确返回 `EMSGSIZE` 的次数。超限报文不计上传、不重放，当前关联结束，不据此降低节点健康。该计数包括 Hysteria2 和 TUIC 的分片容量超限、QUIC 发送时返回的 `TooLarge`、AnyTLS、VLESS 和 Trojan 的 16 位长度超限，以及 VMess 本地帧容量超限（普通与掩码模式最多 2030 字节，启用填充时最多 1966 字节），不能推断静默丢包原因，也不代表网关已向客户端发送 ICMP。VMess 的空帧表示结束，空 UDP 发送在本地拒绝，单独计入 `udp_empty_unsupported`，结束当前关联，不计上传或节点失败。

## 本地组严格亲和

`proxy { strict-affinity-secs 300 }` 为本地节点组启用固定期限的出口绑定。可选 1 到 86400 秒，默认关闭。按客户端 IP、协议、目标地址族和组名分别绑定，最多 4096 项。首选路径在拨号前确定。绑定有效期内，即使连接失败也不自动换节点。节点被移除、认证或端点变更、失去资格时，该绑定拒绝新连接直到过期。已有通道不迁移。

相同期限的在线重载继承绑定。重启或调整期限清空绑定。订阅委托规则和远端组保持自己的选择语义。

暂停或路由替换成功时取消尚未完成的拨号，即使随即恢复也不会继续旧请求，记录 `route_retired`。已建立的通道通常保留。完整配置重载前后任一策略使用 DSCP 匹配时，UDP 关联和队列一起清空。

`deny-target` 和 `deny-endpoint` 是拨号准入限制，不是即时断流开关。没有 DSCP 匹配时，重载新增限制后，已建立的 SOCKS5 UDP 关联仍可继续收发。新元组立即按新限制检查；原关联结束后，即使客户端复用原端口，也必须重新通过检查。

`last_dial_failure` 仅保留最近一次拨号失败的网络协议和原因，例如 `target_denied`、`endpoint_denied`、`account_blocked`、`no_eligible_node` 和 `deadline`。后续成功不会清除该记录。

## DNS 分类和传输计量

在本地 `dns` 块中可按顺序添加 `response { domain-suffix "example.test"; cidr "192.0.2.0/24"; action "retry"; }`。省略 `domain-suffix` 时匹配所有查询名。按原查询名和有效别名链终点的 A、AAAA 地址匹配，任一地址落入网段就采用首条命中规则。`accept` 接受答复，`reject` 返回 REFUSED，`retry` 在当前请求的候选列表中继续尝试，耗尽后返回 SERVFAIL。拒绝和丢弃的答案不写入缓存。规则只处理转发答复，本地权威记录和订阅 hosts 保持原有优先级。

在本地 `dns` 块中用 `tls { address "192.0.2.1:853"; server-name "dns.test"; ca-file "/ca.der"; }` 为已有上游指定 DNS over TLS。另行配置相同 IP 和端口的 `upstream` 或 `dns-upstream`。连接使用明确的 IP，证书校验使用 `server-name`。`ca-file` 须指向不超过 1 MiB 的普通文件，指定时只信任该 DER 根证书，省略时使用内置公共根证书。LAN 转发、管理查询和 DNSSEC 验证子查询在该端点使用 TLS。握手失败时该端点不会改用明文。需要全程加密时，请为每个候选上游配置 TLS。

`dns { max-reply-ttl 7; }` 将普通正答中超过 7 秒的 TTL 缩短到 7 秒。省略时保留原值。设为 0 时客户端收到零 TTL，网关仍按原记录寿命缓存。地址投影和 Fake IP 租期独立计算。DNSSEC 验证、带 DO 或 CD 的查询、负缓存和 Fake IP 合成答复不应用这一上限。

`dns { fixed-ttl { domain-suffix "example.test"; seconds 7; } }` 将该域和子域的普通 A、AAAA 正答及缓存期限缩短至最多 7 秒。最长匹配后缀优先。0 秒禁用这类正答的缓存；原始 TTL 更短时沿用原值。首次转发和缓存命中都按域名上限限制地址投影寿命，零秒不建立新的地址授权。

`dns { stale-if-timeout 60; }` 允许在缓存到期后 60 秒内恢复普通 A 或 AAAA 正答。默认关闭，最大窗口为 86400 秒。每次先查询上游，仅当所有候选都超时才返回旧答复。回复 TTL 最多 30 秒，并受 `max-reply-ttl` 和匹配的 `fixed-ttl` 限制。零上限、DNSSEC 验证、DO 或 CD 查询、订阅选定的上游和 Fake IP 均禁用恢复。过期答复不会延长地址路由授权。

LAN 规划拒绝将生效上游、条件转发或动态学习的 DNS 端点指向本机 LAN DNS 监听地址和端口。同一地址的其他端口可用于独立解析器。

网关系统解析器若指回本机 LAN DNS，来自监听地址、回环地址或捕获模块已识别的本机地址的查询仍使用本地区域和本地转发规则，不导入订阅 hosts、分流或 Fake IP。网关就绪后每 250 毫秒调度本机地址刷新。地址增删至刷新完成期间可能使用旧分类。该判断依据来源地址，不能识别经其他转发器改写来源的查询。

授权 `import-dns` 后，`nameserver-policy` 可以使用本地 `geosite` 数据（`test@cn` 选择带 `cn` 属性的记录，`test@!cn` 选择不带该属性的记录）和 `rule-set:名称` 引用的 `domain` 资源。资源必须通过本地 `provider-url` 授权。策略和默认 `nameserver`/`fallback` 只能选择本地允许的上游，未授权地址永远不会被查询。默认 `nameserver` 和 `fallback` 已配置但均不在本地允许范围内，或命中策略却没有本地允许的上游时，查询不返回 SERVFAIL，而是回退到本地已配置的上游并分别计入 `remote_policy_unauthorized`；缺少所需标签、规则集或地理数据时同样回退并计入 `remote_policy_unresolved`。完整数据未命中时继续匹配。显式本地转发规则优先。

`last_tcp_end.upload_bytes` 记录出口隧道接受的明文字节数。`flushed_upload_bytes` 记录最近一次成功刷新或写端关闭时的累计值，两者均不能证明远端应用已收到数据。UDP 首次应答计时从完整发包成功开始。

## 订阅 DNS 声明与授权

指定 `interface` 的 Hysteria2 和 TUIC 在 QUIC 套接字发送时检查源地址，包括握手重传。发现地址已撤销后，该端点停止发送；握手因此失败时记录 `source_withdrawn`，不据此降低节点健康。已认证的 UDP 会话也在进入 QUIC 发送队列前检查同一撤址状态，发现失效则不计上传、不重放，接收失败时已确认撤址也不降低节点健康。套接字因保活等发送发现撤址时，还会唤醒等待中的协议认证、TCP 建流、流读写和 UDP 接收。已建 TCP 流在读写、刷新及关闭写端时检查撤址状态，确认失效后不再接受写入；结束原因为 `source_withdrawn`，不因本地撤址降级节点。这不是收到系统地址变更事件就立即断开的保证。重新拨号使用当前地址，不会原地迁移旧连接。

指定 `interface` 的 SOCKS5 和 Shadowsocks UDP 关联监听本地地址变化，发送前如发现原源地址已不属于该接口，则结束关联，不上传或重放该报文，也不降低节点健康。客户端再次发送时重新拨号。无法订阅地址通知时逐次检查。此检查不保证撤销已经交给内核的报文，也不会把在途报文迁到另一条 WAN。

绑定接口并指定解析器时，每个节点独立缓存自己的域名地址，最多 64 个地址。有效期按地址和别名链中最短 TTL 计算，最长 30 秒。零 TTL 不缓存。每次命中仍执行地址过滤。普通 TCP 和 Shadowsocks UDP 拨号耗尽候选地址时，失效范围限于该节点本次使用的解析记录。代理状态的 `endpoint_cache` 汇总当前节点的命中、未命中、过期和失败失效次数。节点移除或重载后计数可能减少。

订阅详情分别列出 DNS 声明数量、局域网 DNS 授权和节点解析授权。声明计数不代表可用上游数量。`use-system-hosts` 仅供查看，网关不会据此读取宿主文件。刷新失败时继续展示上次成功加载的声明。

## MPTCP

HTTP、HTTPS、SOCKS4、SOCKS4a 和 SOCKS5 订阅 URI 可带 `udp`、`tfo` 和 `mptcp` 查询参数，值仅接受小写 `true` 和 `false`，重复参数会导致拒绝。上述协议中只有 SOCKS5 支持 UDP，也只有 SOCKS5 实际启用请求的 TCP Fast Open。HTTP(S) 和 SOCKS4/4a 不会把握手内容作为可重放的早期数据发送。URI 中的 `mptcp=true` 仍需本地授权。

本地节点设置 `mptcp #true` 后，网关用 Linux MPTCP 套接字连接代理服务器。订阅的 `mptcp: true` 还需要本地 `allow-mptcp #true`。订阅同时配置该授权和 `interface` 时，本地配置检查直接拒绝，不等待订阅下载。内核可以用其他接口或对端通告的地址建立子流，因此指定接口或启用 TCP Fast Open 时拒绝同时开启 MPTCP。配置 `deny-endpoint` 时拒绝 MPTCP 拨号，QUIC 节点不接受此选项。内核不支持时建连失败。对端未协商 MPTCP 时，内核可以使用普通 TCP。多路径管理由 Linux 负责。

## TLS 协商

TLS 节点可重复填写 `alpn`，按配置顺序提供最多 16 个不重复的协议名。显式配置后，服务端必须选中其中一项。HTTPS、WebSocket 和 HTTPUpgrade 仅允许 `http/1.1`，gRPC 仅允许 `h2`。TUIC 和 Hysteria 2 固定协商 `h3`，可省略或仅写一次 `alpn "h3"`。TUIC 仅支持 v5 和原生 UDP 数据报。AnyTLS 的 UoT v2 仅交付与原目标地址、端口匹配的回包。Hysteria 2 官方 Go 服务端会丢弃空 UDP 载荷，不能依赖空包探测连通性。

## gRPC 单流传输

VLESS、VMess 和 Trojan 节点可以设置 `grpc-service "edge"` 使用 `/edge/Tun`。服务名使用字母、数字、点、下划线和短横线，最多 255 字节。与 WebSocket 和 HTTPUpgrade 互斥。启用 TLS 时必须协商 `h2`。接收单条消息上限 1 MiB，发送按 16 KiB 分块。独立模拟对端已验证 VLESS 明文和 Trojan TLS。

## HTTPUpgrade

VLESS、VMess 和 Trojan 节点可设置 `http-upgrade #true`，通过 `ws-host` 和 `ws-path` 指定 Host 与路径。启用 TLS 时先完成证书校验，收到合法的 HTTP 101 后再发送节点握手。响应头上限为 8 KiB，暂不支持提前数据。已使用独立模拟端验证三种协议。

## QUIC 代理和 Shadowsocks 2022

`protocol "tuic"` 使用 v5，`username` 填 UUID，`password` 填密码。UDP 使用 native 模式。`protocol "hysteria2"` 使用 `password`，HTTP/3 认证要求状态码 233，UDP 还需要服务端明确启用。两者使用 TLS 1.3、`h3` 和证书主机名校验，每次拨号独占 QUIC 连接。TUIC 使用协议心跳，Hysteria 2 使用 QUIC PING，保活间隔为 10 秒。服务端空闲超时短于该间隔时仍可能断开。暂不支持代理链和端口跳跃。已验证本地模拟端的 QUIC 回环。

`protocol "shadowsocks"` 支持 `2022-blake3-aes-128-gcm`、`2022-blake3-aes-256-gcm` 和 `2022-blake3-chacha20-poly1305`。密钥分别为 16、32、32 字节的 Base64 表示。2022 节点禁用 HTTP obfs。每条 UDP 关联跟踪最多 8 个服务端会话，每个使用 128 包滑动窗口拒绝重放。

## VMess AEAD

本地节点使用 `protocol "vmess"`、`cipher "aes-128-gcm"` 或 `cipher "chacha20-poly1305"`，以及 UUID 格式的 `password`。节点支持 TCP、UDP、TLS 和 WebSocket。Clash 和 Base64 JSON 链接要求 `alterId` 为零或省略。订阅中缺省加密方式和 `auto` 选用 AES-128-GCM；本地节点必须显式指定上述两种算法之一。请保持网关时钟准确。

基础 ChunkStream 每方向最多 65536 块，达到计数上限后关闭，避免重复使用加密随机数。`vmess-masking #true` 启用长度遮罩，`vmess-padding #true` 要求同时启用遮罩。Clash 的 `global-padding: true` 同时开启两者。单个出站 UDP 数据报支持 1 至 2030 字节，启用填充后上限为 1966 字节。两种加密算法在基础、仅遮罩和遮罩加填充模式下均已通过 V2Fly 双栈回环。响应头仅接受无附加命令的基础格式。

## AnyTLS TCP 和 UDP

`protocol "anytls"` 使用 `password`，默认校验服务器证书与主机名，可指定 `sni`。支持 Clash 和 URI 导入。独立节点最多保留 64 个会话池条目，每条会话最多并发 64 条流，空闲 60 秒回收。成功重载后新请求重新建连。代理链内单独建连。

已验证协议向量、独立模拟对端和官方 Go 服务端的双栈 TCP 和 UDP 回环。测试服务端仅修改证书加载方式。UDP 使用 UoT v2，逐包核对来源地址和端口，链式代理仍限 TCP。服务端策略更新上限 4 KiB，最多作用于后续会话的前 64 次写入，错误策略保留原值。

## 合成 IPv4 地址

在 `proxy` 中设置 `fake-ip-range "198.18.0.0/24"` 启用。选择与本地网络无冲突的 `198.18.0.0/15` 子网，前缀长度 15 到 30。使用可重复的 `fake-ip-filter "bypass.example"` 排除域名。使用 `fake-ip-filter-mode "whitelist"` 时只为匹配项签发。启用 `import-dns` 的订阅可增加域名例外。多个远端白名单取并集，再与本地白名单取交集，黑名单优先。授权 `import-dns` 后，非法过滤模式、非列表或无效域名模式会拒绝本次更新，保留上次有效配置。只有 `node-resolver` 授权时不导入这些设置，也不解析 LAN 的 `hosts`。只有本地配置能启用或指定地址池。

外部 A 记录按客户端分配，TTL 最长 60 秒。AAAA、权威应答及 DNSSEC 相关查询保留原结果。使用 TCP 或 UDP 时按原客户端和合成地址查询目标。每个组合占用一个地址直到服务重启，池满返回 SERVFAIL。私有目录保留已用地址位图，重启后这些地址隔离 65 秒。位图目录锁被占用时，需要持久化的新分配返回 SERVFAIL，已有映射继续可用。

在 `proxy` 内添加 `chain "path" { hop "first"; hop "last"; }` 后，用 `node:path` 选择代理链。各跳按声明顺序连接，只能引用不同的本地节点，长度为 2 至 8 跳。链当前只接受 TCP。

## 订阅存储与远程管理

Loimi 通常无头运行，订阅管理应能通过 WebUI、管理 API 与远程 CLI 完成，不依赖编辑主配置或写只读的 systemd 凭据副本。配置中须已有 `proxy` 块；推荐设置可写片段 `proxy.subscription-store`（绝对路径，例如 `/var/lib/loomi/subscriptions.kdl`）：

```kdl
proxy {
    manage-subscriptions #true
    subscription-store "/var/lib/loomi/subscriptions.kdl"
    default "reject"
}
```

设置 store 后，`proxy subscription list/put/delete`、WebUI `/proxy` 与鉴权管理 API 操作该 store；它与主配置及 include 片段中的订阅合并，重名是配置错误而不是静默覆盖。**未配置 store 时**，三个命令仍直接读写 `--config` 指定的本地 KDL 文件（本地开发与既有 harness）；此时不要在 systemd 只读凭据副本上编辑。主配置与 `include` 片段始终只读。

> **v0.7.0 实现状态**：`subscription-store` 配置字段、合并、重名拒绝、CLI/管理 API 的 list/put/delete 与 revision 已落地；`loimi-core` 的 16 项 `sub_store` 单元测试与 `tests/product/subscriptions.rs` 7 项产品测试通过（含 store 首次写入、合并/重名、include 只读、CAS 与权限拒绝）；CLI 手工冒烟与重名报错亦通过。WebUI `/proxy` 的订阅编辑由浏览器门禁覆盖；store 的后端行为与远程 API 已由产品测试验证，见 [v0.7.0 验收](v0.7.0-acceptance.md) §7。

以下示例在配置了 store 时操作 store。先列出订阅名和文件版本：

```sh
loimi proxy subscription list -o json --config loimi.kdl
```

将输出中的 `revision` 赋给变量 `rev`。它是 store（未配置 store 时为主配置）原始内容的 SHA-256 十六进制摘要，修改注释也会使它变化。`proxy group list` 返回的组版本和运行时 `generation` 各自独立。

新增或完整替换 `extra` 时，将以下内容保存为权限 `0600` 的 `extra.kdl`，换成自有地址。片段只能包含一个同名 `subscription` 节点。

```kdl
subscription "extra" {
    url "https://example.com/nodes"
    interval-secs 600
}
```

```sh
loimi proxy subscription put -o json extra --file extra.kdl --expected-revision "$rev" --config loimi.kdl
```

删除前先解除对该订阅的引用，并从最新的查询或保存结果更新 `rev`。远程执行时给命令加 `--server https://<主机>:<端口> --ca <证书>`（或配置中的 TLS 地址）；管理 API 使用同一套版本与冲突规则。

```sh
loimi proxy subscription delete -o json extra --expected-revision "$rev" --config loimi.kdl
```

store、主配置和输入片段均须是运行用户拥有的 UTF-8 普通文件，每份最多 8 MiB。文件只能有一个硬链接，路径各级均不能使用符号链接。目标文件所在目录须归当前用户所有，目录和文件都不能允许组或其他用户写入。保存后文件权限为 `0600`。目录锁协调 Loimi 编辑命令，使用其他编辑器时请避免并发保存。写入前校验整份配置，通过后在同目录原子替换目标文件。遇到版本冲突时重新读取并核对变更。若提示文件已保存但目录同步失败，先检查磁盘内容再决定是否重试。

保存只更新磁盘。要让运行中的代理应用变更，执行 `loimi proxy reload`（或在 WebUI 中重载），再核对 `generation` 和订阅状态。远程执行时加 `--server`/`--ca`。重载失败时原运行配置继续生效，磁盘变更仍保留。

## 在线操作与出口限制

`loimi proxy pause` 保持已有连接，拒绝新连接。`loimi proxy resume` 恢复接收新连接。`loimi proxy reload` 读取启动时的配置文件，在后台加载代理配置。校验失败时继续使用原配置。成功时 `generation` 递增，原有会话可以继续使用各自的通道。更换 LAN 或网络状态路径需要重启。

`proxy` 块内的 `deny-target "192.0.2.0/24"` 限制实际目的地址，`deny-endpoint "127.0.0.0/8"` 限制代理节点与 UDP 中继。两个字段均可重复。`no_alive` 记录自动组成员全部降级且冷却期有限尝试全部失败的次数；显式 `REJECT` 与策略拒绝不计入。`last_error` 提供最近一次订阅失败分类。主订阅下载收到非 200 的标准 HTTP 状态码时，`last_error` 仍为 `download`，`last_http_status` 显示数字（例如 403 表示拒绝访问，429 表示请求过多）。首次刷新前、成功刷新后或最近一次失败未取得该状态码时，`last_http_status` 为 `null`。该字段不包含 URL、响应头或正文，也不反映代理节点访问目标网站的状态。启动时先恢复可用快照，网关就绪后再开始在线刷新和主动探测。`refresh_attempts` 统计当前配置代已完成的在线刷新批次，包含失败和独立资源刷新。`content_revision` 从 0 开始，首次发布或离线恢复后为 1，主订阅或授权资源正文变化并发布后递增。仅抓取时间或响应头变化不会递增。`persisted_revision` 是当前配置代最近一次成功恢复或写入的内容版本，尚无记录时为 `null`。写入失败保留上次确认值，`cached` 表示当前快照是否确认已保存。`last_refresh` 在首次在线刷新完成前为 `null`。其中 `parsed_nodes` 和 `rejected_nodes` 分别记录解析通过的节点数与无效或重复节点数，无法可靠统计时为 `null`。混合无效节点的批次整体拒绝，保留旧出口。`candidate_nodes` 是准备成功的候选节点数，无法形成完整候选时为 `null`。`published` 表示本批是否发布，`persisted` 表示本批写入结果，未写入或仍在写入时为 `null`。代理状态还包含 `unresolved_rules`（当前规则中无法评估的条件数）、`unresolved_fallbacks`（因此回退本地 `default` 的次数）、`geo`（`error` 与 `available`）、`route_guard`（`table`、`priority`、`mark`、`protocol`、`assigned`、`recovered`）、`runtime_retryable_errors`、`last_runtime_error` 与 `runtime_issues`（不阻断启动的配置形态提示）。

## 探测和传输设置

`loimi proxy check edge --network tcp --config loimi.kdl` 检查本地节点 `edge`，TCP 使用首个 `probe-http`，UDP 使用首个 `probe-dns`。鉴权 `POST /api/v1/proxy/check` 只接受 `name` 和 `network`。缺少目标、暂停或节点不可用时返回 `check_unavailable`，并发达到四项时返回 `check_busy`，探测失败返回 `check_failed`。SOCKS5 握手成功但无法分配安全的本地 UDP 源端口时，即时检查返回 `check_unavailable`。周期 DNS 探测跳过该节点本次结果，不增加成功或失败次数，也不清除或续期原样本。同轮其他节点的真实失败仍单独计数。

被动 DNS 健康检查记录最多 16 个待匹配问题，按事务 ID、操作码和问题核对回复。首个有效查询等待 20 秒后仍无匹配回复时，`dns_health_timeouts` 加一。关联仍可接收迟到回复。

`borrow-dns-health #true` 允许多节点自动组在全部节点冷却时，借用同地址族 120 秒内的主动 DNS 成功样本尝试普通 UDP；没有可用样本时按冷却最早到期的顺序最多尝试 2 个候选。默认关闭。`borrowed_dns_routes` 统计借用选路次数。最近决策和脱敏导出中的 `borrowed_dns_health` 标明本次选路是否借用 DNS 健康样本。借用不代表普通 UDP 已收到回复。探测使用自定义端口时仍计入 DNS 样本。

在 `proxy` 中添加 `probe-http "192.0.2.8:80"` 或 `probe-dns "192.0.2.53:53"`，用可访问的测试目标替换文档地址。每类可分别指定一个 IPv4 和 IPv6 目标。未配置时不发起主动探测。HTTP 探测通过节点访问 `/`，跳过除 101 外的中间响应并要求最终状态为 2xx，所有响应头合计最多 16 KiB。不会跟随重定向或验证正文；门户登录页返回 200 也算成功，不表示已抵达预期网站。DNS 探测查询根域 IN NS，要求应答标识与问题匹配、未截断、状态为 NOERROR，且回答区至少含一条根域 IN NS。该检查不认证 NS 指向的服务器。匹配查询的 SERVFAIL 计入探测失败并清除该通道的旧延迟样本，保留原有节点冷却状态。同批至多 8 个节点中，若至少两个不同主机或端口的节点向同一 DNS 目标发出查询后超时，且没有成功应答，则只清除相应延迟样本并计失败，不因此新增节点冷却。该判定无法证明底层网络路径独立。握手超时仍算节点故障。每 30 秒调度一轮，最多同时执行 8 个请求。代理状态的 `probe_success` 和 `probe_failure` 为本次运行的累计值。

本地组可设 `strategy "min-latency"`。订阅的 url-test 组使用本地测量。延迟样本有效期 120 秒。TCP 和 UDP 独立计量。Clash 的 `udp`、`tfo` 和 Quantumult X 的 `udp-relay`、`fast-open` 控制节点传输选项。本地节点使用 `udp #false` 禁止 UDP。HTTP CONNECT 不启用 TCP 快速打开。

## WebUI 订阅管理与只读配置

本地配置的 `proxy` 块内可写 `include "nodes.kdl"`。片段直接写节点、组、规则等块内条目，按引用位置展开后统一校验。只接受同目录的 `.kdl` 普通文件，禁止重复、嵌套、目录跳转和链接。多文件配置要求主文件及片段归运行用户所有，组和其他用户不可写。最多 32 个片段，每个不超过 1 MiB，含主文件合计不超过 4 MiB。

订阅列表版本覆盖主文件、按顺序读取的片段名称与内容，以及配置的 store。主配置多文件（include）只读，在线写入主配置返回 403；设置 `subscription-store` 后写入落在可写 store，不需要编辑只读主配置或 `%d/loomi.kdl`。重载失败时仍使用上次成功的配置。

在 `proxy` 块中显式设置 `manage-subscriptions #true` 并重启后，已认证的管理员（WebUI 会话或 Bearer 管理令牌）可新增、完整替换和删除订阅。这项权限允许指定下载 URL、解析器、接口和委托策略，只授予可信管理员；远程管理必须使用 TLS。默认关闭，在线重载不能开启权限。移除磁盘授权或更换磁盘令牌会阻止旧令牌继续编辑订阅，其他管理接口仍需重启才能切换令牌。

页面仅显示名称和版本。保存时提交一个完整的 KDL 订阅节点，JSON 请求不得超过 64 KiB。冲突时重新打开并核对版本。保存后单独重载。systemd 部署下请配置 `proxy.subscription-store` 指向可写状态目录（例如 `/var/lib/loomi/subscriptions.kdl`）；`/etc/loimi/loomi.kdl` 与 `%d/loomi.kdl` 是部署方/只读凭据副本，不要作为订阅写入目标。

## 订阅和诊断

账户头中的 `total=0` 和 `expire=0` 表示未提供有效上限和到期时间。用量为零与用量未知分开显示。单方向已达到总量，或上传下载之和超过可表示范围且已知总量时，剩余为零，停止新拨号。缺失另一方向时不推算精确用量。

`loimi proxy diagnostics -o json --config loimi.kdl` 与鉴权 `GET /api/v1/proxy/diagnostics` 返回相同的脱敏 JSON。包含格式版本、脱敏标志、配置代次、运行状态、最近决策、淘汰数和节点地址缓存计数。导出仅保留已知分类，跳过含未知分类的决策。

代理状态的 `recent_decisions` 按完成时间倒序保留当前路由最近 16 次拨号决策。每条给出序号、TCP 或 UDP、最终动作、结果、原因码和尝试次数。`domain_source` 区分协议探测、Fake IP、唯一 DNS 记录、共享地址歧义和无记录。`decisions_evicted` 记录已淘汰条数。路由替换后重新计数。记录不含地址、域名、节点名和原始错误。连接成功只表示拨号完成。

每次刷新整体替换同名组。推荐使用 HTTPS。Loimi 根据响应内容识别原生 JSON 数组、SIP008 v1 的 `servers`、Clash 系列 YAML 的 `proxies`、SIP002 节点列表和 Quantumult X Shadowsocks 节点行，支持一层 Base64 包装（含原生 JSON 数组）、标准或 URL 安全字母表、有无填充及换行。外层与解码后的 UTF-8 起始标记均可识别。支持 Shadowrocket 的首行 `STATUS=`。默认使用节点池。配置快照保留附带信息，订阅不能写回 KDL。

本地规则用 `group:remote` 选择上例的订阅后，可在该订阅块中启用以下选项。

- 订阅规则支持 `AND`、`OR`、`NOT` 与 `DOMAIN-REGEX`。例如 `AND,((DST-PORT,443),(DOMAIN-REGEX,^edge[0-9]{1,3}[.]test$)),edge`。逻辑组合中缺失域名、进程或规则数据时，取反仍为未知。无法评估的条件跳过该规则并计入 `unresolved_rules`；后续规则可继续匹配，但不再允许 `DIRECT` 直通。所有规则均未命中而存在无法评估条件时，回退到本地 `default` 并计入 `unresolved_fallbacks`；显式 `REJECT` 仍拒绝连接。每条表达式最多 128 个条件节点，嵌套深度上限为 8。
- `load-balance` 默认轮询。`strategy: consistent-hashing` 根据组名、客户端 IP、目标 IP 和成员名选择首选出口，健康检查和连接失败仍可触发切换。`url-test` 的 `tolerance` 接受 0–65535 毫秒。已有选择与最快样本的差距在设定容差内时保留选择。仅使用本地已有探测和连接样本。
- `disable-udp: true` 限制已授权的订阅组。UDP 选到该组时拒绝连接，嵌套组和手选成员同样受限。TCP 继续使用组内策略。
- `policy "group:香港"` 只使用该订阅内指定的组。`policy "rules"` 按订阅规则顺序选路。两者任选其一。缺少所选组或规则时拒绝本次更新。
- `allow-direct #true` 允许上述策略返回直连。默认拒绝远端直连。无匹配规则时回退本地 `default`。LAN 客户端没有进程信息，遇到进程名规则后仍可匹配后续代理，但不再允许后续规则或组直连。普通域名规则在没有域名时不匹配，仍可继续到后续规则；逻辑表达式中无法确定的条件按上文处理。遇到依赖尚未加载的地理数据或规则集时跳过该规则；若后续规则均未命中，则按上述 `unresolved` 语义回退本地 `default`。
- `provider-url` 和 `node-provider-url` 必须是 HTTP(S) 地址，不得带用户凭据、片段、控制字符或零端口。配置检查不会访问这些地址。每类资源只对 URL 获得授权的声明校验字段和统计 32 项上限，订阅整体仍受原文大小和结构限制。
- `provider-url "https://example.org/domain.yaml"` 按完整地址授权下载一个规则源，可重复。支持 domain、ipcidr、classical 的 YAML 和文本格式。最多 32 个源，每源最多 1 MiB、5 万项，合计最多 3 MiB。独立刷新时先为保留的规则预留空间，再按剩余额度检查响应头和实际接收字节。忽略远端文件路径。授权规则资源按 `interval` 独立刷新，最短 60 秒。同订阅的规则源与节点源同时到期时，两类并发下载，整批校验并一次发布。任一失败保留上次有效快照，60 秒后重试到期资源。主订阅更早到期或手动刷新时执行完整更新。缺省或零值随订阅更新。
- `node-resolver "192.0.2.53:53"` 允许订阅的 `proxy-server-nameserver` 从本地指定的地址中选择 UDP 解析器，最多 16 个，需绑定 `interface`。按订阅顺序去重，发生超时、SERVFAIL 等错误时尝试下一获准地址。单个上游最多 2 秒，整次解析最多 4 秒。获得地址、可信 NXDOMAIN 或两族均确认无记录时停止。只有列表无匹配时才使用本地 `resolver`。此授权不改变订阅下载和 LAN 解析。
- `node-provider-url` 按完整 URL 授权 `proxy-providers` 中的 HTTP(S) 节点来源。每份最多 1 MiB，最多 32 个来源，合计 3 MiB。组内 `use` 按名称选择已授权来源。`include-all-providers` 包含所有获准来源，`include-all-proxies` 包含主订阅的显式节点。合并后最多 1024 个节点。主订阅节点在前，获准来源按来源名称字典序追加，各自保留输入顺序。单份订阅及其来源内按解码后的节点名精确比较，重名拒绝整次更新；同端点异名保留，不同订阅可有同名节点。节点来源默认随主订阅刷新。设置非零 `interval` 后独立调度，最短 60 秒。
- `enforce-account #true` 在明确过期或额度耗尽时停止使用该订阅节点建立新连接和主动探测。等待握手期间过期会取消拨号和探测，已建立的通道保留。账户信息缺失时仍可使用。响应头仅声明总额度且已用量未知时，可用 SIP008 的 `bytes_remaining` 补全剩余额度，超过总额度的值会忽略。完整响应头计算出的剩余额度优先。响应头有上传量和下载量但没有总额时，可将已用量与 SIP008 剩余额度相加得到总额。若正文另报的已用量与响应头冲突，不采用正文剩余额度。相加溢出时总额保持未知。订阅更新继续运行。
- `use-update-interval #true` 允许响应头建议缩短本地刷新周期。远端建议的下限为 60 秒。两个选项默认关闭。
- `import-dns #true` 独立授权 LAN DNS 使用订阅 hosts 和 nameserver-policy。所有已授权订阅的域名策略优先于 nameserver 和 fallback。后两者按顺序参与失败重试。本地权威区和条件转发优先，策略只能选择本地已有的默认上游；策略无法评估或只列出未授权上游时，查询回退到本地默认上游并计入 `remote_policy_unresolved`/`remote_policy_unauthorized`，不会发往未授权地址。这个选项作用于 LAN DNS 查询，范围不限于 `group:remote` 的流量。

首包没有可识别域名时，Loimi 会查询当前 DNS 服务为该客户端保留的应答。仅使用目标 IP 唯一有效的域名，按 TTL 到期。

Clash 和 URI 可导入 `http`、`https`、`socks4`、`socks4a`、`socks5`、`vless`、`trojan`。SOCKS4 和 SOCKS4a 仅支持 IPv4 TCP。SOCKS4a 的名称字段发送原目标 IPv4 的数字文本，不把嗅探到的 Host 或 SNI 交给远端重新解析，因此不提供代理侧域名解析。在代理链中，它们会从通过本地地址过滤的下一跳候选中选择第一个 IPv4 地址。HTTPS 和 Trojan 强制校验 TLS 证书。VLESS 以 `password` 配置 UUID，使用 `tls #true` 启用 TLS。可用 `sni` 指定证书名称。VLESS 使用版本 0 和标准 UUID（32 位十六进制或带连字符的 36 字符格式），不将自定义短字符串映射为 UUID。VLESS 和 Trojan 支持 TCP 和按目标分帧的 UDP。Trojan UDP 仅接收地址类型、IP 和端口与请求目标相同的回复，不把其他来源的报文作为原目标的回复交付。设置 `ws-path` 和可选的 `ws-host` 启用 WebSocket。Clash 使用 `network: ws` 和 `ws-opts`，URI 使用 `type=ws`、`host` 和 `path`。Shadowsocks 的 `cipher` 可选 `aes-128-gcm`、`aes-256-gcm`、`chacha20-ietf-poly1305`，可带 HTTP obfs。手动设置时使用 `protocol "shadowsocks"`、`password` 和可选的 `obfs-host`。HTTP obfs 仅作用于 TCP。Shadowsocks UDP 在源地址选择或套接字建立失败时按序尝试其他获准地址。关联建立后固定地址，即使收不到回复也不会向其他地址重发。订阅更新成功表示节点信息通过校验，实际连通性需另行验证。

在 `proxy` 块中使用 `geoip "/etc/loimi/geoip.dat"` 和 `geosite "/etc/loimi/geosite.dat"` 指定 V2Ray 格式的本地数据。单文件上限 64 MiB。更新文件后重启网关。

使用 `loimi proxy group list -o json --config loimi.kdl` 查看已授权订阅的 select 组。`loimi proxy group select remote 香港 节点名 --config loimi.kdl` 固定成员，`loimi proxy group select remote 香港 --reset --config loimi.kdl` 恢复默认。选择和恢复时可加 `--expected-revision`，值取自 `proxy group list` 返回的 `revision`。命令行省略时先读取当前组版本。直接调用 API 必须提供 `expected_revision`，缺少版本返回 400，过期版本返回 409。手选、刷新和控制命令的 409 错误保留操作阶段 `stage`。按 `kind` 处理，`revision_conflict` 表示版本冲突，需重新读取组状态。`proxy_busy` 表示稍后重试，`proxy_offline` 表示代理未运行，`proxy_storage` 表示缓存写入或清理失败，其他拒绝为 `proxy_rejected`。选择按订阅身份、组名和成员名写入私有缓存。成员缺失时按当前订阅的默认值选路，界面标出原选择失效。订阅刷新失败后从 1 秒开始加倍重试，间隔最多为 256 秒且不超过配置周期。

原生 JSON 示例

```json
[{"name":"remote-a","protocol":"socks5","host":"192.0.2.4","port":1080}]
```

绑定网卡时，下载前的域名解析另限 2 秒。单次 HTTP 请求共享 15 秒期限、最多 1 MiB、1024 个节点，最多跟随 3 跳重定向；接受 301/302/303/307/308，逐跳校验只允许 HTTP(S)、无用户凭据、片段、控制字符或零端口，且禁止 HTTPS 降级到 HTTP。缺失 Location 按 HTTP 状态处理，第 4 跳报 `subscription redirect limit exceeded`，非法目标报 `invalid subscription redirect`。空数组、重复名称和非法节点会使整次刷新失败。首次成功前组内无可用节点。刷新失败时沿用上次有效结果。私有快照目录在本地网络状态文件名后追加 `.subscriptions`，权限为 `0700`。快照含原文和凭据，文件权限为 `0600`，未加密。重启时按订阅配置身份重新校验，缓存中的规则源和节点源必须与主订阅声明且本地已授权的来源集合一致，缺失或多余均拒绝恢复。有效快照以 `stale` 状态恢复，随后联网刷新。`cached` 指示当前结果是否已落盘。新版本发布后，`persisting` 表示正在后台写入快照。此时仍可转发、暂停和恢复，重载与手选需等写入结束后重试。订阅写入等待目录锁最多 3 秒，超时后保留已有快照，当前结果显示 `ready` 和 `cached: false`。该时限不覆盖磁盘同步本身。

用 `loimi proxy status -o json --config loimi.kdl` 或带管理令牌的 `GET /api/v1/proxy/status` 查看运行状态、节点数、TCP 和 UDP 会话数。订阅状态 `pending` 表示等待首次结果，`ready` 表示已更新，`failed` 表示尚无有效数据，`stale` 表示沿用上次结果；`refreshing` 表示正在下载或刷新该订阅及其授权资源，完成或失败后清除。

使用 `loimi proxy refresh remote --config loimi.kdl` 或向 `POST /api/v1/proxy/subscriptions/refresh` 发送 `{"name":"remote"}` 请求刷新。`queued` 表示请求已排队。请查看获取时间和状态确认结果。用量和到期摘要来自订阅，未知值保留为空。
