# 本地 Landscape / dae 网络基线核查

研究日期：2026-11-16 UTC。阶段：源码与设计核查，**未编译、未执行参考程序或测试、未改变网络或挂载**。最初核查产出本文与[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)；后续文档审计只修正设计建议及证据边界，不改写已读源码事实。当前设计依[模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)与[协议处理合同](</home/vcup/projects/loimi/docs/protocol-processing.md>)解释。本地 checkout 的行为证据不等于生产部署事实，也不构成现有冲突诊断。

依据[已确认需求](</home/vcup/projects/loimi/docs/requirements.md>)，最终范围是完整 Landscape + dae 网络基础，再叠加应用功能；所有 Loimi 自有程序源码包含 eBPF 均为 Rust。C/Go 代码仅作源码参考与未来隔离差分基准，不是最终产品实现。GPL/AGPL 可接受，仍需逐文件、构件及依赖审核。应用身份、提取、记账、应用改写及业务持久化归插件，不应混入网络内核。

## 1. 精确本地输入与候选比较

在容器中对两个只读目录执行 `git rev-parse --show-toplevel HEAD`、`git status --short`、`git remote -v`、`git log -1 --format='%cI %s'`、`git submodule status`。未读取生产配置或运行内核资源。

| 项目 | 本地 HEAD / 最近提交 | remote 与工作树 | 与早期研究关系 |
| --- | --- | --- | --- |
| Landscape | `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；`2026-11-15T06:55:35-08:00`；Upgrade version to 0.28.3 | origin fetch/push 均为 `https://github.com/ThisSeanZhang/landscape.git`；short status 空；无 submodule 输出 | 与[Landscape 候选研究](</home/vcup/projects/loimi/docs/research/landscape.md>)的 SHA 相同；主树未发现本地补丁 |
| dae | `460cec77f4365abfd9ea6fae04b66466dd4861cb`；`2026-11-09T20:28:21+08:00`；docs(config): fix the include example, the run flag and config permissions (#1157) | origin fetch/push 均为 `https://github.com/daeuniverse/dae.git`；short status 空 | 与[dae 候选研究](</home/vcup/projects/loimi/docs/research/dae.md>)的 SHA 相同；主树未发现本地补丁 |

**可用源码限制：** dae 的 [control headers](</home/vcup/projects/dae/.gitmodules>) 与 trace headers 均报告 `-56937c66784879fe5e2ff89db5bc05aa061d594c`，即已锁 gitlink、未初始化；本轮没有补齐。主树干净不代表这两个依赖已可审核。依赖 manifest 锁定的 outbound/QUIC fork 也不能凭锁定值视为已读实现。上述限制已通知 lead。

旧候选研究中的“本地不可见”仅描述先前时点，现已解除；它们推荐保留 C 数据面或 Go 过渡的部分不再适用于已确认的全 Rust要求。其未固定版本的线上文档仍不是本地实现证据。本文补充的 TCX、Netkit、sockmap、双 routing slot 等是**同一版本此前调查遗漏**，不是 checkout 版本差异。

## 2. 资源归属与生命周期的源码事实

### Landscape

| 资源 / seam | 已读实现 | Loimi 设计影响 |
| --- | --- | --- |
| map space 与 runtime | [EbpfRuntime](</home/vcup/projects/landscape/landscape-ebpf/src/runtime.rs#L1>)明确一个 live runtime 独占 `/sys/fs/bpf/landscape/<space>`；初始化创建 maps、RouteBackbone、XdpAttach；NAT4 更新广播要求调用者重读 repository 后重启 NAT | 保留唯一 owner 的不变量，但不是把依赖 C skeleton 的 runtime 原封不动当全 Rust backend |
| map ABI 与重启 | [maps](</home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L240>)检查 type/key/value/max_entries/flags；map-in-map outer 无法核实 inner template，**即使走 ensure 也不复用**。每次启动重建 LAN prefixes、route slots/caches、fragment caches；[启动列表](</home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L530>)列出持久与 per-boot 初始化 | 对 map 逐项声明 cold-start/reload/restart 的保留、重建、迁移；大小兼容不等于语义兼容，不可在普通策略 reload 重跑 boot initializer |
| shutdown | [app shutdown](</home/vcup/projects/landscape/landscape-webserver/src/app.rs#L172>)先后处理网关、DDNS、证书、geo、链路与 LAN managers、metrics/eBPF/DNS，且前后重施关键 IP；[cleanup_pinned_maps](</home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L638>)虽然注释说 unpin，实际数组长度为 0 | 不能声称 shutdown 会清空共享 pins；进程退出、网络停止、保留管理连通性须分开验收 |
| classic TC | [TcHookProxy](</home/vcup/projects/landscape/landscape-ebpf/src/landscape.rs#L43>)使用 replace=true、handle=1、调用者 priority；Drop 在 query 成功后 detach，无自身 program-ID 比较 | 释放操作须核对自己持有的 identity/generation；不能按位置删“当前程序” |
| XDP | [XdpAttach](</home/vcup/projects/landscape/landscape-ebpf/src/xdp_attach.rs#L1>)协调 native 路由与 SKB PPPoE fallback；native 尝试前无条件 detach SKB。native detach 带 old_prog_fd，SKB detach 默认 0，可能移除其 bookkeeping 之外的程序 | 外部占用检查及 adopted/owned 身份要进入同一资源计划；完整覆盖 native、TC fallback、PPPoE SKB 模式及切换失败 |
| mark ABI | [mark.h](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/base/mark.h#L6>)：normal 的 bits 0–7=policy-flow、8–14=action、15=reuse、16–23=trace、24–31=type；HostDirect type=1 时低16位为 chain ID | 不能把低位当任意 bypass bit；HostDirect 会影响 NAT 等后续阶段 |
| DNS publication | [DnsResultSink](</home/vcup/projects/landscape/landscape-common/src/flow/dns_result_sink.rs#L3>)只有 record/refresh(flow_id, marks) 与 rebuild cache；[实现](</home/vcup/projects/landscape/landscape-ebpf/src/dns_result_sink.rs#L19>)更新 per-flow inner map；[value](</home/vcup/projects/landscape/landscape-ebpf/src/maps/flow_dns/types.rs#L18>)为 mark+priority | 这是候选 seam，不是完备的答案贡献合同：缺 domain、TTL、来源、贡献更新身份及显式失败返回。Loimi由DNS发布答案贡献，网络侧持有路由投影与安装版本，不要求DNS生产者理解全局policy generation |
| zone / WAN link | [change_zone](</home/vcup/projects/landscape/landscape-webserver/src/interfaces.rs#L192>)先移除接口服务、必要时清残留 DHCP 地址，再变 zone；[WanLinkConfig](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L31>)以 UUID 和 immutable chain slot 管理 v4、PD、NAT、firewall、MSS、health | WAN 应以 link 实体建模，不能退回只有 interface 名的单 WAN 模型；删除、zone 变更、桥成员变化均需依赖排序 |

### dae

| 资源 / seam | 已读实现 | Loimi 设计影响 |
| --- | --- | --- |
| TC/TCX owner | [tcHookSet](</home/vcup/projects/dae/control/tc_hook_set.go#L271>)封装 namespace、排序、事务/rollback；[选择](</home/vcup/projects/dae/control/tc_hook_set.go#L673>)先检查 classic filters，已有则保留 classic 排序，否则尝试 TCX，仅 ErrNotSupported fallback；TCX 用 link Update/Close | 不能仅按 classic priority 分析全部路径；需记录 attach backend 与排序锚点。源码内部 transaction 不证明整个网络变更全局原子 |
| classic 清理 | [backend](</home/vcup/projects/dae/control/tc_hook_set.go#L213>)FilterReplace；[deleteTCFiltersByHandle](</home/vcup/projects/dae/control/control_plane_core_routing.go#L18>)删除该 link/parent 上 exact handle 的所有 priority，未比较 program ID | 新 owner 不可照抄这一宽度为普遍清理合同；须覆盖 stale/foreign replacement 场景 |
| LAN/WAN hooks | [LAN](</home/vcup/projects/dae/control/control_plane_core_bind.go#L256>)通常 ingress=2、egress=1；[WAN](</home/vcup/projects/dae/control/control_plane_core_bind.go#L591>)反向。host handle=MakeHandle(0x2023, priority*2)；内部 dae 链接 major=0x2022、priority=1。direct_stats 与 dual-role 会调整 priority；L2/L3 分程序 | 所有权 key 不能只有 priority；包含 namespace incarnation、ifindex、direction、backend、protocol/chain、handle/anchor 和 program identity |
| namespace / link | [DaeNetns](</home/vcup/projects/dae/control/netns_utils.go#L27>)进程共享 `daens` / `dae0` / `dae0peer`，SetupWithOwnership 区分本次创建；[link setup](</home/vcup/projects/dae/control/netns_utils.go#L378>)支持内核时先试 Netkit，失败回 veth。Close 按名字清 namespace/link | 保留 namespace 的跨 reload lifetime，ifindex/name 不足以证明可安全复用或销毁；本轮只是阅读其 mount 操作源码，未执行 |
| route 与递送 mark | [setupRoutingPolicy](</home/vcup/projects/dae/control/netns_utils.go#L560>)先进入 daens，再配置双栈 local default table=2023、mark/mask=0x08000000；不是 host 全局 table | 数字相同不是冲突证据；先比 namespace、selector 与路径 |
| cgroup | [setupSkPidMonitor](</home/vcup/projects/dae/control/control_plane_core_bind.go#L300>)使用第一个检测到的 cgroup v2 mount，attach sock_create/release、connect4/6、sendmsg4/6，失败逆序 close 已获 links | 这是本机 socket/process attribution；不是远端进程识别或插件 sandbox |
| 自发流量保护 | [tproxy.c](</home/vcup/projects/dae/control/kern/tproxy.c#L3346>)的未命中 socket-cookie 路径按已注入的有效 socket mark 作相等判断（不只自定义值）；仅未注入时才 fallback 检查 `0x100` 位并计数；[global config](</home/vcup/projects/dae/config/config.go#L19>)区分 mark 值与显式设置 | 与 delivery mark、用户 outbound mark、Landscape tag 均不同；最终 ABI 必须保持防自捕获与用户路由意图 |
| DNS routing map | [domainRoutingTracker](</home/vcup/projects/dae/control/domain_routing_tracker.go#L169>)按 cache owner 合并位图，用 `{Slot, Addr}` 写 kernel map；[调用端](</home/vcup/projects/dae/control/control_plane_core_routing.go#L67>)关联 routing epoch slot、缓存 RouteOwnerKey | 旧研究“IP keyed”需精化为 epoch-slot+IP；仍没有 client IP/MAC/policy-flow 维度，不能直接覆盖 Landscape 的隔离模型 |
| 可选 TCP relay offload | [setupTCPRelayOffload](</home/vcup/projects/dae/control/control_plane_core_bind.go#L359>)默认关闭；`DAE_ALLOW_TCP_SOCKMAP=1` opt-in，`DAE_DISABLE_TCP_RELAY_OFFLOAD=1` 强制停用；sk_skb verdict 附着 fast_sock，fentry/kprobe 做 backlog accounting；links 以 bpfObjects 共享/refcount | 纳入全功能目标，保留启停和默认关闭语义。原代码的内核安全/内存风险说明是此模式的条件，不能当成默认 fast path；Rust 可行性须专门 gate |

未在已核查 dae datapath attachment 中发现 XDP attach；本报告不据此宣称全库永远不含 XDP。也不能把仅在测试/bench 中的 BPF 程序算成默认生产功能。

## 3. NAT、透明递送与返回路径

Landscape 的[IPv4 NAT stage](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tc_nat4_v4.bpf.c#L60>)处理 LAN→WAN 与 WAN→LAN，跳过 HostDirect，调用 NAPT state 后分别修改普通包、非首片与 ICMP error，再 tail-call chain。WAN 侧还检查目标等于 external address。由此可证实它不是仅修改端口的一层包装；完整 timeout/filtering/hairpin/NAT66 行为仍待逐状态核查和真实包测试。

Landscape 的[现有 TProxy ingress](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tproxy.bpf.c#L112>)仅接收其 VLAN tag，提取 policy-flow，默认 listener port=`12000 + flow_id`（可覆盖），pop tag 后 TCP/UDP lookup+assign，置 mark=1；ICMP 有独立 passthrough 开关/mark；另有 route-mode ingress。这是自己的容器交接合同，**并不兼容 dae 的交接合同而无需适配**。

dae 的[dae0peer ingress](</home/vcup/projects/dae/control/kern/tproxy.c#L3971>)拒绝没有 `skb->cb[0]=TPROXY_MARK` 的包，设置 delivery mark 与 PACKET_HOST；`cb[1]` 表达需 listener assign 的 L4 协议（UDP/TCP SYN，包括仍有头的首片），已建立 TCP 可交给 local route。其[返回入口](</home/vcup/projects/dae/control/kern/tproxy.c#L4131>)查询 reverse IP-pair 的 redirect_track，依据保存的 MAC、ifindex、from_wan 重写 L2/type，再选择 ingress/egress redirect；查不到则交栈。回程不是“listener 写 socket 后自然相同”这么简单。

**设计建议：**转发与接管 module 的 interface 应按承载交付有类型的流、数据报或包及返送上下文，明确 original tuple、observed/pre/post-NAT tuple、可选来源关联、namespace/interface incarnation、网络安装版本、gateway link、return binding 和失败动作；不把 `client scope` 或全局 policy generation 作为必需公共字段。策略流组、DNS视图及协议工作单位由各自 owner 通过显式合同关联。内部保留 kernel-direct、userspace-direct、proxy、host-local、fallback 路径；是否需要 SNAT、哪个 owner 维护状态及回程必须逐路径定义。dae 的[包路径说明](</home/vcup/projects/dae/docs/en/how-it-works.md>)不承诺提供 direct SNAT；Loimi 网关必须明确承担该职责。不能把两个 TProxy listener 串起来就称为完整整合。

mark、TC order、DNS 拦截和 NAT/回程都是有源码根据的交互检查点；**没有生产 program/link/rule/map/config 或受影响流的证据，无法给现有部署冲突定因**。

## 4. Reload 状态不能简化为 restart

[dae reload worker](</home/vcup/projects/dae/cmd/run_reload_worker.go#L98>)读取/验证新配置；API 启用状态涉及的配置发生变化会拒绝 reload、要求 restart；接口删除或 role 改变可能延迟到 cold start。port 或 kernel datapath inputs（interfaces/somark/map-size）变化使用 fresh datapath handoff，其他有 listener 的情况使用 staged hot handoff。后者共享 BPF、clone listener、link routing epochs、按 DNS 配置决定 clone/stream cache、继承 dialer health，并接入进程所有的 SessionManager。

[run_reload](</home/vcup/projects/dae/cmd/run_reload.go#L85>)明确只有两个 routing epoch slots，retiring generation 未停止/关闭前阻止第三次 staged reload；[rollback](</home/vcup/projects/dae/cmd/run_reload.go#L178>)需要分别恢复 process-flow datapath、TC HookSet owner、BPF hook flip、listener 和 DNS。可能返回恢复失败，不能把“有 rollback 函数”升级为不间断或原子保证。[UDP pins](</home/vcup/projects/dae/control/conn_state_pinning.go#L44>)持有连接 tuple 及 redirect refs，最后一个进程 endpoint 释放时才删除相应状态；DNS cache 更新与 routing projection 也跨代协作。

| 状态类 | Loimi 必须明确的合同 | 优先验收 |
| --- | --- | --- |
| 网络配置 / 安装版本 | 校验→准备→安装/发布→退役；记录本领域revision与兼容性，不定义全产品generation | 无效配置、准备超时/失败、并发stale、双slot退役未完成时拒绝继续staging |
| listener / captured TCP / UDP | 各运输设施owner与网络安装版本分离；retain/drain/abort显式选择；不统一为应用SessionManager | 长连接、双向half-close、UDP活跃endpoint跨变更；取消不代表内核/异步工作已退出 |
| gateway NAT / redirect binding / fragment state | 不依赖普通策略对象drop；按内核可达性、活跃状态及expiry退役，不能只看用户态引用计数 | 端口改动、WAN重连、地址变化、旧路由回包、内核quiescence和超时失败 |
| DNS cache / projection | DNS持有视图/TTL/stale与贡献；网络消费者持有规则映射、安装版本和合并/撤销状态。发布成功不等于投影安装成功 | 同IP多域、flush/到期、map满、乱序/丢事件、重启后时效与resync；失败不默认为无限制路由 |
| hook/map/link | 实际identity+owner+本领域安装版本；可借用外部资源但不擅删；创建/替换/销毁经资源协调 | stale pins、foreign replace、ifindex reuse、partial ACK/rollback failure；运行期map写者遵守约定并发协议 |

以上是验收设计，均未执行。Landscape 的 boot map 重建策略与 dae 的 session 保留不能统一成“一键重建所有状态”。

## 5. 全功能盘点的可闭合入口

固定能力 ID 和入口索引见[矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)；每行是待展开清单的锚点，不是全功能已经验收。建议按以下集合做交叉对账，任何入口无归属行都阻止宣称盘点闭合。

1. **Landscape 配置集合。**[InitConfig](</home/vcup/projects/landscape/landscape-common/src/config/init.rs#L29>)完整顶层集合：version、config、ifaces、marks、wan_links、flow_rules、dns_rules、dst_ip_mark、lan_ipv6s、firewall_rules、firewall_blacklists、wifi_configs、dhcpv4_services、geo_ips、geo_sites、route_lans、route_wans、static_nat_mappings_v4/v6、dns_redirects、dns_upstream_configs、enrolled_devices、cert_accounts、certs、gateway_rules、ddns_jobs、dns_provider_profiles。逐一展开 serde 字段/default/alias/enum 和 validate；其中字段存在不能代替暴露/启用证据。
2. **Landscape runtime/CLI。**[LandscapeConfig](</home/vcup/projects/landscape/landscape-common/src/config/settings.rs#L252>)含 auth/web/log/store/metric/dns/lan_hostname/ui/time/gateway；[WebCommArgs](</home/vcup/projects/landscape/landscape-common/src/args.rs#L56>)含 env、map-space、XDP 等启动参数及 db/config/geo commands；[config generator](</home/vcup/projects/landscape/landscape-common/src/config/cli/args.rs#L38>)声明稳定 CLI，生成的 init 只同版导入；[geo CLI](</home/vcup/projects/landscape/landscape-common/src/geo_cli.rs#L30>)含 fetch/build ip|site/inspect，不提供 out-of-process apply。运行时配置、初始化快照、CLI 三者不能合成一个未注明默认值的 schema。
3. **Landscape 管理入口。**[OpenAPI builders](</home/vcup/projects/landscape/landscape-webserver/src/openapi.rs#L149>)与[实际 router](</home/vcup/projects/landscape/landscape-webserver/src/main.rs#L589>)交叉检查 method/path/handler/schema/auth；补齐 WebSocket、dump、PTY、system info 等非普通 CRUD。`firewall_rules` 在 init 中存在，但 OpenAPI builder 明确 rules 暂停、只注册 blacklist。未来可在隔离副本使用 [export_openapi_json](</home/vcup/projects/landscape/landscape-webserver/src/openapi.rs#L439>)导出，再与已提交 types/UI 使用路径对账；**本轮没有运行，该 test 会写文件，不可在只读参考原库执行**。
4. **dae 配置与 CLI。**[Config](</home/vcup/projects/dae/config/config.go#L156>)顶层 global/subscription/node/group/routing/dns/api；include 由 parser/merger 处理，缺省 optional section 也要应用 defaults。[outline exporter](</home/vcup/projects/dae/config/outline.go#L32>)反射字段 mapping/default/required/description，[export outline command](</home/vcup/projects/dae/cmd/export.go#L15>)是未来机器盘点入口。本轮静态读取，未调用 binary。必须另对 parser/patch/validator/optimizer 语义、环境变量和 CLI flags 盘点，outline 不能覆盖所有这些事实。
5. **dae 管理入口。**[server dispatch](</home/vcup/projects/dae/component/nativeapi/server.go#L445>)→handler→backend interface→cmd implementation 做闭环，记录每个 endpoint 的方法、鉴权、写开关、revision/idempotency、pagination、error、operation 状态、restart/reload 限制。`/geodata/update`、`/runtime/settings`、`/auth` 的[显式 unsupported 前缀](</home/vcup/projects/dae/component/nativeapi/server.go#L553>)也必须进入兼容清单，不能按合同或测试出现名称就算实现。
6. **协议/内核/外部工具。**[dae protocol 清单](</home/vcup/projects/dae/docs/en/proxy-protocols.md>)分协议×URI×transport×cipher/plugin×TCP/UDP×v4/v6×错误/取消/half-close，追到实际 [outbound replacement](</home/vcup/projects/dae/go.mod#L121>)。所有 BPF SEC、map definition、loader reference、attach call、build feature、env gate 交叉对账，区分生产、disabled、experimental、test/bench。外部 pppd、Docker、WiFi 与 overlay 依赖要分别标注“集成能力”及 Loimi Rust 自有实现的归属，不能把第三方程序算成 Loimi 源码覆盖。

VLAN 的证据目前是[接口类型转换](</home/vcup/projects/landscape/landscape/src/netlink/convert.rs#L179>)与包路径支持线索；已查接口管理 router 未见 VLAN 创建入口。不能由此断言没有任何 VLAN 功能，也不能凭历史文档的 Temporary 标题承诺完整持久 trunk/filtering 管理。overlay 也仍须逐指南辨别外部集成与本体能力。

## 6. Rust 复用与逐构件许可

| 来源 | 本轮证据 | 使用约束 |
| --- | --- | --- |
| Landscape workspace Rust | [manifest](</home/vcup/projects/landscape/Cargo.toml#L1>)：0.28.3、edition 2024、Rust 1.98、GPL-3.0-only | 高层 Rust 配置、DHCP/DNS、业务无关网关实现可候选抽取；审查 globals、外部进程及接口耦合，不凭 crate 名称承诺直接复用 |
| Landscape eBPF crate | [manifest](</home/vcup/projects/landscape/landscape-ebpf/Cargo.toml#L1>)：GPL-2.0-only，libbpf-rs/sys/cargo，固定 vmlinux revision；[NAT C file](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tc_nat4_v4.bpf.c#L1>)却标 GPL-2.0-or-later | package 与文件声明不同，必须逐文件核清；Rust loader 不会使 C datapath 成为全 Rust。翻译源码仍有派生许可义务 |
| Landscape types / UI | [types manifest](</home/vcup/projects/landscape/landscape-types/package.json#L1>)：MIT，TypeScript interface | 可作合同参考；不能原样搬 TS 自有代码满足全 Rust 要求，UI功能范围不能因实现语言改变被删去 |
| dae 主树 | [config 源码](</home/vcup/projects/dae/config/config.go#L1>)及上述 control 源码标 AGPL-3.0-only；Go + C | 行为移植或翻译需保留来源/义务；不得把 Go 包或外部 Go daemon 包装称为最终 Rust 实现 |
| dae 依赖 | [go.mod](</home/vcup/projects/dae/go.mod#L1>) Go 1.27.0；outbound fork `cc86ced2e683`；QUIC fork `62d80bbebb5b`；headers gitlink 未初始化 | 锁 revision 不等于源码、许可和组合行为审核完成；后续单列 resolved dependency/file/link/distribution ledger |

用户接受 GPL/AGPL 已移除闭源方向的取舍，但没有自动解决 GPL-2.0-only / GPL-3.0-only / AGPL 之间的组合问题；本报告不作许可兼容性结论。全 Rust 数据面可行性另由 Rust 研究评审，不以有 Rust toolchain 或 Aya 名称直接承诺。

## 7. 给主设计的具体收敛建议

- 网络资源协调是 deep module：`observe → prepare → reconcile`隐藏TCX/classic、XDP arbitration、namespace/link、map ABI、route/mark资源的占用、执行和恢复。计划带本领域revision、owner与resource incarnation；reconcile报告部分成功和recovery-needed，不伪造全局原子性。协调对象创建/替换/销毁及写者协议；正常转发、NAT状态和DNS投影更新由指定writer执行，不让每包更新绕行通用reconcile。
- DNS发布合同表达视图、qname/qtype、answer、有效性/stale、producer存在期、贡献身份和更新/撤销顺序；网络消费者按自身规则合并并报告投影安装结果。重启不能沿用另一单调时钟的绝对expiry，丢事件需快照恢复。Landscape sink与dae slot+IP tracker作参考合同，通用缺口优先修上游；保留per-flow隔离和多域OR语义，不建立统一事实库。
- listener、运输关联、gateway NAT、proxy return binding、DNS缓存/投影分别有owner及存活合同；网络安装、协议处理计划和扩展运行代不共用generation。兼容性、内核静默、排空与恢复失败须有证据，同端口不代表任意配置变化都可复用。
- 把 TCX、Netkit、sockmap opt-in、DNS TCP/DoH listener、WAN health、geo CLI、DDNS/cert tasks、metrics/PTY 等纳入固定矩阵。支持默认关闭也属于全功能覆盖，既不自动启用，也不因可选就排除。
- 以矩阵每个固定 ID 的 leaf ledger 为完成判据：配置/管理/CLI入口全部有行为、默认、错误、生命周期与 Loimi owner；实现使用 Rust；正常/边界/故障/更新差分通过；差异明确经认可。任一待核查行不能悄悄变成“不需要”，应用层演示不能替代网络全覆盖。

尚未闭合：逐字段/endpoint 语义、resolved protocol forks 与缺失 headers、完整 NAT/fragment/IPv6 state、所有依赖许可、真实内核与性能验证、现有生产冲突证据。本文将关键来源和盘点集合固定下来，不把这些缺口伪报成测试通过。
