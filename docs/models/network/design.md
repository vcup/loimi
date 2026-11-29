# 网络连通与转发：内部行为与源码依据

## 0. 证据、读法与覆盖范围

**F（已核查事实）**仅指读过的实现分支，不表示测试通过。本稿引用的本地源码固定为：

| 来源 | 本轮核对的 HEAD | 工作树与使用方式 |
| --- | --- | --- |
| Landscape | `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1` | `git status --short`为空；只读源码，不运行程序 |
| dae | `460cec77f4365abfd9ea6fae04b66466dd4861cb` | `git status --short`为空；只读源码，不运行程序 |

两棵参考树内未发现 `AGENTS.md`。以下本地源码行号均以上述 HEAD 为前提；换提交后须重新核对。历史公开研究和既有内核所有权证据见[本地基线](</home/vcup/projects/loimi/docs/research/local-network-baseline.md>)，本稿不把注释、存在的测试或 API 返回成功提升为执行证据。

**D（Loimi 设计提案）**是待评审的语义 interface，不冻结 Rust 类型、crate 划分或具体内核算法。Loimi 自有实现全部 Rust，包括数据面；C/Go 源码是行为参考，通用 Rust 库缺口在上游修复。**U（待证）**保留未知、兼容取舍和未执行项。所有验收向量均未执行。

本稿下钻接口/区域变更、WAN 寻址和健康、LAN DHCP、IPv6 前缀分配、IPv4 NAT/黑名单及透明递送的代表 leaf。完整目标仍由[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)和[验收合同](</home/vcup/projects/loimi/docs/acceptance.md>)约束，不以这些代表行为代替全量盘点。

## 1. 模型内部的对象与 interface

### F：源码已经区分的状态

Landscape 的上联以 UUID 引用，名称只是备注，承载接口与 pppd 产生的 PPP 接口可以不同；固定 chain slot 是数据面引用，不是业务身份。`LinkState` 分 carrier、session anchor、IPv4 lease 和 IPv6 prefix；`session_up` 仅在 anchor 改变时增加自己的 epoch，租约或 PD 更新不据此增加全局版本。[上联配置](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L31-L102>)、[状态与更新](</home/vcup/projects/landscape/landscape-common/src/wan_link/state.rs#L61-L200>)。这是网络内部的 PPP/寻址状态，不应原名推广为所有协议共享的 Session。

### D：少量深 module，而不是逐字段转发包装

| 语义对象 | 本模型持有的数据与不变量 | 对外结果 |
| --- | --- | --- |
| 接入与区域 | 接口职责、桥关系、启停意图、当前观测的接口存在期；名字是查找线索 | 当前接入状态、变更影响、资源变更意图 |
| 上联 | 稳定上联 ID、承载接口关联、寻址方式；分别记录连接建立、地址获得、安装结果、健康证据 | 可用地址/路由候选及来源，不输出一个掩盖失败的 `healthy` 布尔值 |
| 地址租约与前缀分配 | 地址/前缀、获取来源、有效性时钟、上游期限、续期状态、LAN 分配计划 | 新增/续期/撤销事件；登记设备与租约不是同一对象 |
| 网络规则与转发决定 | 网络来源、地址族、方向、元组、显式可得元数据、规则顺序及版本 | 内核转发、接管、拒绝，或对出口的约束；原因和证据一并返回 |
| 地址转换与回程 | 原始/观察/转换端点、适用流量、转换映射或回程关联、各自存在期 | 可返送路径或具体失败，不假设代理回程与 NAT 共用一份 conntrack |
| 名称路由投影 | DNS 贡献集合、视图到网络规则的关联、合并结果、已安装状态 | 投影结果/错误；不拥有 DNS cache，也不宣称已实际访问贡献中的地址 |

接入寻址 module 的 interface 接受 `变更意图 + 预期网络配置版本 + 观测依据`，输出 `校验结果/影响计划/各项实际结果`；协议驱动向其提交 `地址获得/续期/撤销`。转发 module 接受网络配置与已知事实，编制转发计划、消费名称贡献，并按承载交付捕获流量。内部可以更换 DHCP、PPPoE、路由编译和数据面 adapter；调用方不必重写地址安装、依赖启动或回程维护逻辑。

共享内核对象的身份、claim、创建/替换/销毁和 readback 属于[资源 interface](</home/vcup/projects/loimi/docs/models/resources/design.md>)。本模型提交期望效果并解释网络意义；NAT、连接状态和投影 map 的运行期 writer 按该合同写入，不逐包进入中央 reconcile。捕获输出使用[承载合同](</home/vcup/projects/loimi/docs/models/protocols/design.md>)，用户态拨号使用[出口合同](</home/vcup/projects/loimi/docs/models/egress/design.md>)。

**U：**对象的最终编码、事件持久化、编译缓存和线程分配未选定；并行 mutation 的序列化粒度须由具体 owner 定义，不新增全产品 revision、Client 或 Session。

## 2. 接口、区域与上联配置

### F：字段及实际操作

| 代表 leaf | 已核查行为 | 来源 |
| --- | --- | --- |
| bridge 创建/删除 | netlink 成功后才更新相应配置；创建返回 bool，删除按名称重新查索引 | [interface service](</home/vcup/projects/landscape/landscape/src/config_service/iface_service.rs#L99-L110>)、[netlink](</home/vcup/projects/landscape/landscape/src/netlink/link.rs#L42-L78>) |
| 修改 controller | 根据 link 名称查接口；请求中的 `link_ifindex`未使用，以传入 master 索引做变更，成功才保存 controller 名称 | [调用链](</home/vcup/projects/landscape/landscape/src/config_service/iface_service.rs#L112-L131>)、[底层操作](</home/vcup/projects/landscape/landscape/src/netlink/link.rs#L83-L99>) |
| change zone | 先移除该接口旧服务；切 Undefined 时额外清理原 DHCP 地址；再修改区域。切 WAN 时尝试解除 controller，并在无 link-local 时尝试添加 | [handler 顺序](</home/vcup/projects/landscape/landscape-webserver/src/interfaces.rs#L192-L218>)、[配置更新](</home/vcup/projects/landscape/landscape/src/config_service/iface_service.rs#L134-L149>) |
| 原实现错误可见性 | WAN 解除 controller 的返回值未向上传播，仍把配置中的 controller 清空；handler 最终返回 success。接口 up/down helper 仅检查进程启动是否返回 `Ok`，不检查其退出状态 | [zone 更新](</home/vcup/projects/landscape/landscape/src/config_service/iface_service.rs#L142-L149>)、[up/down](</home/vcup/projects/landscape/landscape/src/netlink/link.rs#L102-L108>) |
| WAN 默认/启用 | kind 默认 Ethernet；v4 默认 disabled + Nothing；PD/NAT/firewall/MSS/health 的 enable 默认 false。Ethernet 的 active=`v4.enable OR pd.enable`；PPPoE/pppd 只由 `v4.enable`启动连接，单开 PD 不会拨号 | [字段/active](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L48-L92>)、[kind/v4/PD](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L105-L201>)、[其他开关](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L203-L278>) |
| WAN 身份和冲突 | slot 分配范围 1–1023，0 表示未分配；同 attach 接口最多一个 Ethernet-class（Ethernet/native PPPoE），pppd 可与 Ethernet 并存但不能与 native PPPoE 并存；PPP 接口名必须唯一且不与已有接口冲突 | [slot](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L21-L28>)、[跨行校验](</home/vcup/projects/landscape/landscape-database/src/wan_link/repository.rs#L149-L239>) |

`Static`允许可选 IPv4/mask/IPv6，`DhcpClient`有 hostname、default_router、custom options，`Ipcp`有 default_router；这些 default_router 都默认 false，不能从“获得地址”推导“成为默认出口”。native PPPoE 的 requested_mru 字段必须提供，但 **0 在 runtime 被转换为 1492**；pppd 的 per-link sections 使用 PPP 接口，而 Ethernet/native 使用 attach 接口。[寻址字段](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L135-L188>)、[runtime 转换](</home/vcup/projects/landscape/landscape-common/src/wan_link/runtime.rs#L57-L135>)。

### D：正常变更流程

1. 接收具体接口/上联的配置与预期版本；解析接口观测、桥成员关系、旧服务和恢复管理连通性的依赖。
2. 校验区域适用性、上联/PPP 名称冲突和地址计划；产出会停哪些服务、撤哪些地址、修改哪些对象的计划。
3. 通过资源 interface 核验对象仍是计划观察的存在期，按依赖顺序执行；先解除与新区域不相容的网络设施，再改变区域和启动新设施。
4. 新寻址驱动获得地址后，安装地址/路由及所需数据面，再分别公布 `address-acquired`、`network-applied` 与各设施状态。默认路由仅在显式启用且下一跳证据可用时参与选择。
5. 回报每步和最终观测。部分失败允许配置已保存、运行状态不一致；显示 drift/恢复项，不能沿用原 handler 的 success 作为新模型 applied 证据。

**U：**桥全量 flag/VLAN filtering、接口重建、WiFi/overlay 外部依赖及所有导入路径尚未逐 leaf 闭合。对原错误传播不足的修正是 D 的显式行为差异，不是已验证的原版 rollback。

## 3. WAN 寻址与 LAN 地址分配

### F：DHCPv4 客户端状态及执行分离

Landscape 的 FSM 把输入事件转换为 `Send / ScheduleTimer / BindLease / ReleaseLease`，由 driver 执行这些动作。[FSM 定义](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/fsm.rs#L38-L102>)。

| 当前状态/输入 | 源码产生的状态或动作 |
| --- | --- |
| Discovering + 当前 xid 的 OFFER | 保存 offered address/options，转 Requesting，立即触发发送 REQUEST |
| Requesting 的定时器 | REQUEST 使用 `ciaddr=0`、offered address 的 requested-IP option，广播发送 |
| Requesting/Renewing/Rebind 等 + ACK | 检查 yiaddr 与当前期望、租期和 subnet mask；通过后设 Bound，发 BindLease 和 T1 timer |
| Bound 到 T1 | 生成新 xid，原地址放入 ciaddr，转 Renewing；优先单播到 option54 server identifier，siaddr 仅 fallback |
| Renewing 到 T2、租约到期 | 进入 Rebind 广播；检测到超过 lease deadline 后先 ReleaseLease，再重新 Discover |
| 持有租约时 NAK | ReleaseLease 后重新 Discover；Requesting 时没有已应用租约可释放 |
| 非 BootReply、错误 xid、缺 message-type 或状态不接收该类型 | 返回空动作，不把无关报文当续租 |

对应分支：[发送/续租/到期](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/fsm.rs#L195-L303>)、[收包和 ACK](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/fsm.rs#L306-L437>)。`get_renew_times`要求 lease option，将 lease 至少取 2 秒；缺省 T1=lease/2、T2=7/8 lease，再 clamp 到 `1 ≤ T1 < T2 ≤ lease`。这是该实现的具体归一化行为，不是本稿另定 DHCP 标准。[租期计算](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/fsm.rs#L489-L510>)。

执行端把地址 replace 后更新 LAN reachability、WAN bind 和首个 router option 对应的 link route；释放时撤这些状态。**其 apply 返回 `()`，执行地址命令后即记录 applied；driver 依据 FSM 的 leased_ip 发布 session_up**，所以 FSM Bound 不证明地址实际安装成功。[system 命令错误/apply/release](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/system.rs#L34-L133>)、[driver](</home/vcup/projects/landscape/landscape/src/wan_service/dhcpv4_client/driver.rs#L130-L165>)。

### F：LAN DHCP 的一个完整请求结果

LAN 配置校验 mask 为 1–30、server/start 是可用主机地址、start 不等于 server、显式租期非零；运行分配范围是 `[start,end)`，缺 end 时到所在 subnet 的 last address 之前。[配置校验](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L433-L535>)、[运行范围](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/status.rs#L77-L99>)、[范围判断](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/status.rs#L427-L431>)。

DISCOVER 生成 OFFER；池满返回无回复。REQUEST 的 requested-IP option 优先于 ciaddr；没有两者则不回复。匹配已 offer 的地址会更新租期；无 offer 时只要地址未被占用、在范围内且不冲突静态登记，也可 ACK。拒绝时 NAK 的 ciaddr/yiaddr 都为零，并清掉配置 options，仅放 message type/server identifier；只有 ACK 才调用 MAC/IP 学习。[地址分配](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/status.rs#L267-L355>)、[OFFER/ACK 构造](</home/vcup/projects/landscape/landscape/src/lan_service/lan_dhcp4_server/server.rs#L729-L875>)。

### F：dnsmasq 启动服务的能力范围

官方 dnsmasq 文档把 DHCP、TFTP、PXE、ProxyDHCP 和 DHCP relay 作为同一网络程序中的协作能力；其 DHCP 配置可按 client architecture、vendor/user class、relay 信息和 tag 发送自定义 options，并可用 `dhcp-boot`、`pxe-service`、`dhcp-option-pxe` 提供 PXE/iPXE 启动信息。dnsmasq checkout 现已挂载于 `/home/vcup/projects/dnsmasq`（origin `https://github.com/imp/dnsmasq.git`，HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`，2026-03-15，工作树干净；`VERSION` 为 git archive 占位符，不可作版本引用）；本段能力范围的一手 man page 对照已由 [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>) 的源码核查逐项核实，下述「F」事实以该版图为证据，不再重复引 man page 原文。[dnsmasq man page](https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html)

这组能力不能折叠进普通 LAN DHCP 的“options 字典”。Loimi 需要保留以下独立状态：

| 能力 | 网络 owner | 必须分开的结果 |
| --- | --- | --- |
| 地址租约 | DHCP lease module | OFFER/ACK/NAK、租约存储、地址实际安装、发送结果 |
| PXE/iPXE 决策 | DHCP boot coordination module | client architecture/vendor/user class 匹配、bootfile/menu/script 决定、响应构造/发送 |
| ProxyDHCP | 启动协调 module + 资源协调 | 仅启动信息应答；不创建地址租约；与另一 DHCP server 的关联和冲突 |
| DHCP relay | DHCP relay adapter | client-facing/server-facing 接口、giaddr/relay metadata、转交和回包过滤 |
| TFTP/HTTP 启动交付 | 各自协议 adapter | listener/file artifact 安装、读取/发送、超时/取消、客户端取得未知 |

### F：dnsmasq DHCP 族的完整能力面（76 项，14 族）

dnsmasq DHCP 面由 76 个长选项构成，按[总账 §1](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-surface.md#L59-L231>)分为 14 族。Loimi 的 deep module 合同是：调用者只接触 `BootDecision`/租约/relay/交付接口，**不接触 option 编码细节**；option 的编码、门控、报文预算与保留项一律在 DHCP Boot Coordination 的 typed option compiler 内部完成。下表按族列“参考事实（F）→ Loimi 归属与接口合同（D）”，并标注哪些已有 W 实测修正了静态断言。

| 族 | 参考能力面（F） | Loimi 归属与合同（D） |
| --- | --- | --- |
| F1 地址池与分配（10） | `dhcp-range` 同时决定“可发网段 + 租期”；v4 默认租期 3600s，显式 <120s 被静默抬到 120；`dhcp-sequential-ip` 关（默认 MAC 哈希分散）；`dhcp-authoritative` 改变的是“无租约时是否应答”，非 DNS 权威；`no-ping` 默认 3s 冲突探测且高负载下可跳过探测；`shared-network` 手工声明跨网段归属；`bridge-interface` 伪造入接口身份 | 地址租约 module 拥有池/身份/租约持久化；`dhcp-authoritative` 语义改写为“唯一地址分配者”owner 声明；`no-ping` 探测结果独立记账（探测未执行 ≠ 地址可用）；`shared-network` 转为资源层“广播域”一等概念，不照搬手工别名；`bridge-interface` **明确不支持**（丢真实入接口身份，待用户确认）。租期 <120s 的钳制须**报告生效值**而非静默改写；容量上限耗尽的表现（OFFER 后 NAK）见 NET-V28 |
| F2 监听面与接口选择（3） | `no-dhcp-interface`/`no-dhcpv4-interface`/`no-dhcpv6-interface` 四套不同的按位比对；TFTP 只被 `no-dhcp-interface` 同时排除 | 接口范围是**每个角色 claim 的属性**，非全局开关；资源层按 `(namespace, interface incarnation, family, role)` 建模（[资源设计 §2.4.2](</home/vcup/projects/loimi/docs/models/resources/design.md#L108-L120>)） |
| F3 静态登记与 hosts 导入（4） | `dhcp-host` 支持 MAC/client-id/主机名/通配；同一 IP 出现两次直接拒配置；`dhcp-hostsfile`（SIGHUP）、`dhcp-hostsdir`（inotify，只增不减）、`read-ethers`（宿主全局文件） | 地址租约 module 的“登记设备 + 每设备覆盖”；三条更新通道（重启/SIGHUP/inotify）逐项声明生效语义，**目录通道删除不生效是规范修正候选**；`read-ethers` **明确不支持**（宿主全局文件冲突） |
| F4 option 发送三档与选项源（6） | 普通（tag 命中且 option 55 含该号；**无 option 55 全发**）、force（不看 55）、pxe-only（`DHOPT_PXE_OPT`，仅 `encap:` 能绕过 55）；保留 option 硬跳过 81/57/52/0/255/58/59；报文空间不足静默放弃 option；overload 腾出 `file`/`sname` | typed option compiler 拥有三档发布条件与报文预算；“无 55 全发”是反直觉行为，须显式表达；保留 option 与非法编码在**配置阶段显式拒绝**（不照搬运行期 `continue`）；`response_build` 结果携带每项 `included/omitted(reason)` |
| F5 匹配与 tag 体系（10） | 接口名即 tag；`dhcp-mac`/`dhcp-match`/`dhcp-vendorclass`/`dhcp-userclass`/`dhcp-circuitid`/`dhcp-remoteid`/`dhcp-subscrid`/`dhcp-name-match`/`tag-if`/`dhcp-ignore`；`option_filter` 是同一号多条配置的唯一裁决点；iPXE 判据（175/77/60）在 dnsmasq 里 100% 靠配置者拼出 | DHCP Boot Coordination 拥有结构化匹配器 + 命中原因 + 规则编译；`matched_predicate` 与 `predicate_input_digest` 进输出；`tag-if` 表达式求值顺序/通配转 Loimi 规则语义；`dhcp-ignore` 映射为 `Reject` 结果 |
| F6 客户端名字与主机名策略（7） | 名字优先级：`dhcp-host` 名 > DNS 已有名 > option 81 FQDN > option 12 hostname > `dhcp-generate-names`；`dhcp-client-update` 改写 option 81 的 S/O/N 位图；`dhcp-fqdn`/`dhcp-ttl`/`dynamic-host` 落点在 DNS 侧 | 地址租约 module 拥有名字来源策略；`dhcp-fqdn`/`dhcp-ttl`/`dynamic-host` 是**跨模型项**（DNS 视图语义），走显式合同而非共享 cache（见 DNS 设计 §4.4 消费关系） |
| F7 启动协调（4） | `dhcp-boot` 写 `file`/`sname`/`siaddr` 三字段，依 55 与 `no-override` 决定写字段还是 option 66/67；`pxe-prompt`/`pxe-service` 置 `enable_pxe` 才 bind 4011；`pxe-service` 自动编号 32768 起；`dhcp-pxe-vendor` 默认 `PXEClient`；参考以 `pxearch>=6` 触发 4011 redirect，但这只是私有启发式，IANA 中另有 PowerPC/Open Firmware、U-Boot 等更高编号 | `DhcpBoot`/`PxeMenu` 角色拥有 bootfile/menu/redirect；Loimi 按每架构显式策略决定两阶段流程，unknown 不做数值比较；`PxeMenu` 项**必须显式编号**（不照搬自动编号坑）；PXE 识别改为可诊断前缀集合；`boot_channel`/`capability_scope` 进 `BootDecision` 输入 |
| F8 纯 BOOTP（1） | 无 option 53、无 cookie、vend 64 字节；独立分支；`bootp` tag；入站 `file` 字段作 netid；`bootp-dynamic` 才动态分配，否则无限租期/`no address configured` | **明确不支持**（已确认）：`Reject(UnsupportedExchangeForm{Bootp})` + 诊断事件，不静默丢弃；`exchange_form` 维度进 `BootDecision`（见 §3 D 段） |
| F9 租约存储、事件与脚本（8） | 租约文件文本格式 + `duid` 行；`leasefile-ro` 是“所有权交给外部脚本”而非只读；`dhcp-script` fork 外部进程 + `DNSMASQ_*` 环境变量；`script-on-renewal` 只在到期时间变更时触发；`script-arp` 观察本地 ARP 表 | 地址租约 module 自有持久化（不沿袭文本格式）；事件 module 用内部订阅 + Rust 插件（**明确不支持**外部 shell/`dhcp-scriptuser`/Lua）；事件字段清单沿用参考（MAC/IAID/clid/interface/expires/…）；DUID 持久化载体是租约文件的 `duid` 行（W，见下） |
| F10 LEASEQUERY（1） | 依赖 `giaddr=255.255.255.255` 非标准约定；开启后租约文件多两列 | 显式兼容选项；若实现须按参考约定或明确不支持；查询能力**不得**改变持久化格式 |
| F11 relay 与代理（3） | `relay_upstream4` 先于 server；hops>20 丢弃；防环按 giaddr==relay->local；split 写入 4 个子选项（subnet-select/serverid-override/flags/remote-id=ifindex）；`dhcp-proxy` 改 server-id 为 relay 地址；v6 relay 注入 option 79（来自 ND 缓存） | DHCP relay adapter 拥有双向会话、giaddr/option 82 每跳处理、回包 ingress 过滤；普通 relay 填接收接口地址，split 才填 server-facing 并携带 link-selection；option 82 默认整体回显，未知子选项不得任意丢弃，例外须来自具体定义；hop>16 必须丢弃，低阈值/默认 4 仅按 SHOULD 或设计选择登记。relay 不是透明转发器；server 回包 UDP 目的 67（W）；split 才剥离 option 82、普通 relay 不剥（W）；`remote-id=ifindex` 是私有用法，Loimi 按 RFC 3046 语义对账 |
| F12 DHCPv6 与 RA（5） | `ra-stateless`/`ra-names`/`ra-only` 使同一 range 产生两个协议面；RA 复用 DHCPv6 `dhcp_opts6` 发 RDNSS/DNSSL；`ra-param` 四参数独立 clamp；DUID 持久化于租约库 | DHCPv6 地址服务 + RA module 分 owner；“一处配置两处生效”的一致性必须保留或显式声明放弃；RDNSS/DNSSL 寿命取接口 preferred lifetime（与 RFC 8106 不同，须单独登记，W） |
| F13 TFTP 交付（12） | 只读 RRQ；`/../` 字符串匹配拒；root 运行无条件 `S_IROTH`；`tftp-max` 会被 fd 预算静默下调；`tftp-no-fail` 目录不可读时退出进程 | TFTP adapter + 只读 artifact store；权限判据改为**显式 artifact store 策略**（不随运行身份变化）；容量钳制须报告实际生效值；目录不可读只降级 `artifact_delivery`，不带走 DHCP/DNS |
| F14 日志、端口与运维（3） | `quiet-dhcp` 被 `log-dhcp` 覆盖且错误永不被静默；`log-dhcp` 打开报文/option/tag 明细；`dhcp-alternate-port` 只改端口不改角色 | 运维/观测 module 用结构化事件替代文本日志；端口不是角色身份（资源设计已以此为例） |

**W 实测对既有断言的修正与加强（构建 sha256 `dhcpv4pxe`=123ea6d6…c60cca，各见[relay/lease 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)、[v6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)、[TFTP 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)）：**

- **租约恢复语义（W-12/W-13）**：写入租约文件后重启，同一客户端拿回同一地址；人工预写租约在 INIT-REBOOT 被认可；已过期条目启动时被 prune。`--leasefile-ro` 不带 `--dhcp-script` 时**完全不持久化**（不读也不写）仍正常发租约；带脚本时用脚本 `init` 输出当初始库——即 `leasefile-ro` 是“把租约库所有权交给外部脚本”，不是“只读文件”。Loimi 合同须把“发租约”与“落盘”分开记账（对应 §3 交付分账）。
- **`--dhcp-lease-max` 耗尽时先 OFFER 后 NAK（W-14）**：达到上限时 OFFER 照发，到 REQUEST 才 NAK（`no leases left`）。这不是“拒绝 DISCOVER”，Loimi 若对齐须显式声明“上限的可观察表现是 OFFER 后 NAK”；若要避免“先给希望再拒绝”就不能照抄。
- **relay option 82 不对称（W-3/W-4/W-5）**：普通 relay 只透传（不注入、不改写、不剥离），server 原样回显，客户端仍收到 82；**只有 split-relay 在回客户端前剥离**（`*opt=OPTION_END`，</home/vcup/projects/dnsmasq/src/rfc2131.c#L3246-L3252>）。引用“relay 剥离 82”必须带模式限定，Loimi 的 B-07 要求是**有意严于参考**的偏差。
- **server 回包 UDP 目的 67（W-1）**：relay↔server 方向两端都是 UDP 67，server 回包定向到 giaddr:67，relay 再广播回客户端 68。抓包判据不能要求“relay 侧端口是 68”。
- **relay+server 同接口实测双 OFFER（W-10）**：man page 说“relay 优先”，实测两者都生效、客户端收到两个 OFFER 后自选本地那条。这是“同接口 `Relay`+`AddressService` 必须报 `Conflict`”的**实证**——参考实现把歧义推给客户端，Loimi 必须在 prepare 阶段显式裁决（与 NET-V17 同族）。
- **DUID 持久化载体是租约文件的 `duid` 行（A8，W）**：租约文件已有 `duid` 行时 `--dhcp-duid` 被**静默忽略**。**在无持久 DUID 载体且 RTC 不稳定/不可用时**，默认 DUID-LLT 以当前时间生成，**可能**每次启动都变；实际稳定性取决于启动配置、租约存储与 RTC 条件（`dhcp6.c:631-642`：正常构建下 `!OPT_LEASE_RO` 才取 `now` 作时间字段，`OPT_LEASE_RO` 无脚本或为不稳定 RTC 构建时 `newnow` 保持 0，改走 DUID-LL）。A8 的实测条件是「每次全新租约文件、间隔 >1s」，且只在该构建取 `now` 的前提下成立，不是无条件结论。Loimi 的 DUID 存在期必须落到可持久载体并可独立查询，不能写“DUID 在配置里”。
- **T1/T2 抖动差异（A3/A4）**：SOLICIT/REQUEST 路径 `do_fuzz=0`，T1=min/2、T2=7/8·min 精确无抖动；RENEW/REBIND 才 `do_fuzz=1`，抖动上界 min/16。这是一条必须单独登记的时序语义，不能写成“T1/T2 总带抖动”。
- **RDNSS/DNSSL 寿命取接口 preferred lifetime（C1）**：非 constructed context 上 `min_pref_time` 来自接口地址 preferred lifetime（实测 0xffffffff），**与 RFC 8106 建议 ≤2×MaxRtrAdvInterval 不一致**，Loimi 须单独登记为参考行为差异，不写成合规。
- **TFTP 运行期串号（TFTP 实验 §3.1/§3.2）**：同进程连续两次交付、且前一次首块是短块（<块大小，含 0 字节）时，后一次（含**跨客户端**）首块被前一次内容顶替，服务端日志仍写 `sent <正确文件>`。这直接把 `delivery_attempt` 的“服务器日志即成功”判据升级为**必须由端到端内容校验支撑**；Loimi 自实现不得沿用“共享预取缓冲 + 跨请求脏偏移”。

**D（合同基线，已裁定）：参考更正确处 Loimi 跟上。** 下面七项**不是**可改进项，而是 Loimi 的合同基线；把它们实现成「参考这样更好于是改掉」必须另立有意差异并写明代价。每项都有 W 参考臂（构建 `dhcpv4pxe`=`123ea6d6…c60cca`）：

| 合同基线 | W 参考臂 | Loimi 必须可观察到的结果 |
| --- | --- | --- |
| 租约恢复语义 | W-12：写入租约文件后重启，同一客户端拿回同一地址；人工预写租约在 INIT-REBOOT 被认可；已过期条目**启动即 prune** | 恢复按其有效性重新建立；被 prune 的条目不得复活；恢复与「新分配」在结果里可区分（验收面 B-13 的租约持久化段；`leasefile-ro` 所有权另见 NET-V24，恢复语义本身的专属向量为 NET-V34） |
| 容量上限的可观察表现 | W-14：`--dhcp-lease-max` 耗尽时 **OFFER 照发**、REQUEST 才 NAK（`no leases left`） | 上限的语义是「先 OFFER 后 NAK」或显式声明不照抄；**不得**实现成「拒绝 DISCOVER」（NET-V28） |
| relay 与 option 82 的模式限定 | W-3/W-4/W-5：普通 relay **既不注入也不剥离** 82，server 原样回显；**只有 split relay** 在回客户端前剥离 | 按「普通／split」两种模式分别声明与断言；「relay 会剥离 82」**不得**写成通用属性（NET-V29、B-07） |
| server→relay 回包端口 | W-1：IP 目的 = giaddr，**UDP 目的端口 67**（不是 68、不是广播）；relay→client 才是广播 + 68 | 抓包判据按四段分别记录 (IP 源, IP 目的, UDP 端口, giaddr)；不得要求 relay 侧端口是 68（NET-V29） |
| DUID 持久化载体 | A8：载体是租约文件的 `duid` 行；有该行时 `--dhcp-duid` **被静默忽略**；**无持久 DUID 载体且 RTC 不稳定/不可用时**，DUID-LLT 以当前时间生成、**可能**每次启动都变（稳定性取决于启动配置、租约存储与 RTC 条件） | DUID 落到显式可持久载体、可独立查询；配置值与已持久值冲突时**报告并给显式选择**，不静默让位（NET-V26） |
| T1/T2 抖动的位置 | A1/A3/A4：SOLICIT/REQUEST `do_fuzz=0`（T1=min/2、T2=7/8·min 精确值）；只有 RENEW/REBIND 抖动，上界 min/16 | 抖动作为**按消息类型分档**的显式语义，可分别断言无抖动与有抖动（NET-V32） |
| RDNSS/DNSSL 寿命 | C1：取**接口 preferred lifetime**（本例 `0xffffffff`），**与 RFC 8106 的 ≤2×MaxRtrAdvInterval 不同** | 该值必须与「地址有效期」这一概念显式绑定；**单独登记为与 RFC 8106 的差异**，不写成合规、也不当默认目标（NET-V25、B-11） |

**D（交付成功判据，已裁定）：启动资料交付不得以服务端 `sent` 为成功依据。** 串号与跨客户端两例见上段；此处补第三例：`--tftp-single-port` + `bind-interfaces` 在本 harness 拓扑下连续请求成功率约 **50%**（9/18），失败表现为客户端**零应答**而服务端只留 `failed to send packet: Network is unreachable`（`bind-dynamic` 组合实测 0/4）。三例的共同点是**服务端日志的归属正确、内容或到达却有错**——这正是「`sent` 不是交付证据」的机制来源，而不是三次孤立的偶发。因此合同写死：(a) `delivery_attempt.success` 只由端到端内容校验支撑，否则显式标注**未知**；(b) 自实现不得沿用「共享预取缓冲 + 跨请求脏偏移」这类把跨请求状态放进共享缓冲的优化（参考侧残留点见 `get_block()` 的函数内 `static saved_offset/saved_len`，</home/vcup/projects/dnsmasq/src/tftp.c#L907-L908>）；(c) 复用外部 daemon 时合同须写明「服务器日志不证明内容正确」，校验放客户端或端到端；(d) 「我丢弃了／我没发出去」（并发超限、单端口失败）必须是**服务端侧显式状态**，因为 RFC 1350 的错误包不被重传、不被确认，客户端无法区分「无应答」与「网络丢了」。对应向量 NET-V30（串号回归，已由前序收束登记）与 NET-V31（无应答的服务端显式状态）。

**D：** DHCP server、relay 和 ProxyDHCP 的接口角色在 prepare 阶段按接口存在期和 network zone 做冲突检查。启动策略以不可变 revision 发布，`BootDecision` 的输入在既有 `MAC/client-id、requested options、option 60/77/93、relay agent 信息、接口和租约关联` 之外，**必须显式携带交换形态与启动通道两个正交维度**，且输出必须能表达“构建失败”这一独立结果：

- `exchange_form ∈ {Dhcp, Bootp}`：由“是否收到 option 53”决定，而不是由接口/端口推导。纯 BOOTP 报文无 option 53、无 magic cookie、vend 区仅 64 字节，且其 header `file`/`sname` 字段是启动协调的**唯一合法输入来源**（DHCP 侧对应的 option 55/60/77/93 通道在 BOOTP 中不存在）。这一维度必须同时进入地址角色与启动角色的输入，因为同一接口上两种形态的报文预算、身份来源与应答条件都不同（证据：dnsmasq 独立 BOOTP 分支 </home/vcup/projects/dnsmasq/src/rfc2131.c#L564-L693>；`mess_type` 来自 option 53，缺省为 0，</home/vcup/projects/dnsmasq/src/rfc2131.c#L98>、</home/vcup/projects/dnsmasq/src/rfc2131.c#L125>；vend 区 64 字节上限 </home/vcup/projects/dnsmasq/src/rfc2131.c#L577>）。
- `boot_channel ∈ {HeaderFields, Options, VendorEncap, Both}`：`dhcp-boot` 究竟写 header `file`/`sname`/`siaddr` 还是 option 66/67，取决于 option 55 是否含 66/67 与 `no-override`，两者可同时存在（</home/vcup/projects/dnsmasq/src/rfc2131.c#L2678-L2701>）。
- `capability_scope ∈ {All, PxeOnly, ProxyOnly}`：`pxe_ok()` 三档 + `enable_pxe` 开关 + `CONTEXT_PROXY` 是三个独立门，任一组合改变可见报文（</home/vcup/projects/dnsmasq/src/dhcp-common.c#L131-L148>）。
- 输出增加 `response_build` 结果维度：报文空间不足导致 option 被静默放弃（</home/vcup/projects/dnsmasq/src/rfc2131.c#L2178-L2179>）既不是 `ServeLeaseAndBoot` 成功也不是 `Reject`；`BootPlan.response_options` 的每项须携带 `included / omitted(reason=no_space|reserved|not_requested|overridden)`，使“DHCP ACK 已发但 bootfile 未进包”可诊断。

缺少 architecture 不得静默当成某个固件类型；未知字段只能匹配显式允许的 unknown 分支。

**D（BOOTP 裁定，已确认）：** Loimi **明确不支持**纯 BOOTP 的地址服务与启动资料交付——理由：无 option 53、无 DHCP options 通道、vend 区仅 64 字节，与 typed option/`BootDecision` 模型不兼容；需求库无此场景。但**不得静默丢弃或误当 DHCP**：收到无 option 53 的报文必须产出 `Reject(UnsupportedExchangeForm{Bootp})` 并记诊断事件。即使不承担 BOOTP 服务，`BootDecision` 输入契约仍须显式声明 `exchange_form` 维度，并把 BOOTP 特有的 header `file`/`sname` 写为唯一合法输入来源——这既是拒绝判定的依据，也收口了 GLOSSARY 中“启动客户端”定义（DHCP/BOOTP）宽于 interface 现状的不一致（见[词汇 §启动客户端](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L52>)与 </home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-surface.md#L397-L454>）。该拒绝路径的可观察判据见 NET-V21。

DHCP 应答构造、UDP 本地发送、启动资料 listener 安装、TFTP/HTTP 读取和客户端实际启动分别记账。ACK 或 PXE response 成功不证明地址已安装、文件已读取、脚本已执行或设备已启动；取消/重载不能撤回已发出的 DHCP 应答。TFTP 和 HTTP 交付不自动进入 HTTP 业务插件链，iPXE script 的解析/执行结果也不由网关推断。

**F：** 源码核查已确认 dnsmasq 的 PXE 由 `enable_pxe` 开关、独立 4011 socket、`CONTEXT_PROXY` 上下文标志和封装在 option 43 的 PXE 子选项共同构成；仅配 `--dhcp-boot` 得到的是普通 DHCP 应答 + BOOTP `file`/`sname`/`siaddr` 字段，不产生 4011 监听或 PXE menu（[dnsmasq 能力版图 §3.1](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)）。`--dhcp-option-pxe` 的封装形式经报文实验确认：tag 命中且客户端请求外层号或不发 option 55 时会外泄给非 PXE 客户端，且 arch 1（PC98）漏发（该构建上的行为观察，不写成上游 bug，§3.6）；DHCPv6 启动选项（RFC 5970 59–62）有真实 Reply 报文证据（W），但参考实现无专门逻辑，仅可用通用 `option6:` 手工拼出，缺 RFC 5970 的动态架构裁剪/回显/排序与长度校验（§3.4）。`enable_pxe` 三处耦合（`pxe-service`/`pxe-prompt`/`dhcp-option-pxe`）的完整组合矩阵、TFTP 权限与运行身份的关系、relay 全链等静态阅读未闭合项已由本轮 surface 总账与三个实验文档逐项闭合或具名，见 §9；管理入口与编译 feature 逐项见 [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>) §6 与 [DHCP 面总账](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-surface.md>)。

### F：PPPoE 不是“再一种静态地址”

native 路径先执行 LCP module，随后选 PAP/CHAP、协商 IPCP 和 IPv6CP；不支持的认证协议返回专用错误。IPCP protocol-reject 是失败，IPv6CP reject/重试耗尽则可标记 IPv6 不可用而保留已成功的 IPCP。已建立连接丢失的第一次 redial 可立即进行，拨号/协商失败保留 backoff；缺省 base=300 秒、线性增长到最多 1800 秒。[runtime](</home/vcup/projects/landscape/landscape/src/wan_service/pppoe_client/runtime.rs#L63-L120>)、[认证选择](</home/vcup/projects/landscape/landscape/src/wan_service/pppoe_client/negotiation.rs#L88-L129>)、[NCP/错误](</home/vcup/projects/landscape/landscape/src/wan_service/pppoe_client/negotiation.rs#L203-L274>)。

### D：一个普通网关的成功路径

1. LAN bridge 就绪，服务安装 LAN 地址并按配置开始 DHCP；WAN 接口存在后，按上联寻址方式启动 acquisition。
2. WAN DHCP 得到可接受 ACK，生成带 T1/T2/expiry 的地址租约；地址/连通路由安装通过 readback 后，使此地址可供 NAT 和链路健康使用。pppd/native 则以对应 PPP 建立结果为地址来源。
3. LAN 客户端获得 OFFER 并收到 ACK；登记本次租约及可证实的设备关联。hostname 可供名称模型消费，但不是业务主体认证。
4. 客户端发包时网络规则选择转发路径；具有可用下一跳、所需 NAT 和有效限制的流才能继续。WAN 健康与代理节点健康分别解释。
5. T1/T2 更新同一上联的租约状态；NAK/expiry 先撤无效地址的后续使用资格，再有序清理依赖并重新 acquisition。已有转换映射依其实际地址有效性处置，而非“所有版本更新都清空连接”。

**D 状态合同：**寻址状态 `disabled / waiting-interface / acquiring / leased / renewing / rebinding / expired` 与安装状态 `not-installed / applying / applied / degraded / withdrawing`正交。获得合法地址但安装失败时保留证据并报 degraded，不能发布可用默认路由或假称自动回滚；是否继续续租由驱动合同决定。状态事件附上联/接口存在期和本次 acquisition 身份，旧驱动晚到的 ACK 不覆盖新驱动。

**U：**尚未穷尽 DHCP relay、全部 custom options/身份过滤、租约持久化、地址冲突探测，以及 PPP 全部认证/协商/MTU/MSS/SKB fallback。[LAN 配置 helper](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_dhcpv4/config.rs#L538-L546>)的缺省 end 为 broadcast−1，运行分配端则以 last address 为排除上界；两者语义需另作对账。零容量/端点仍待核查，不能仅靠 `Range` 或字段注释决定等价。

## 4. IPv6：实际 PD、规划容量与 LAN 发布

### F：两道容量门和实际分配

`actual_prefix_len ≤ WAN expected_pd_len`才满足 WAN 期望；`WAN expected_pd_len ≤ LAN expected_pd_len_snapshot`才与 LAN 规划兼容。PD map 仍可报告实际所得，即使它不能用于 LAN；期望/snapshot 不匹配被视为可用性状态，不一概拒绝保存配置。[比较函数](</home/vcup/projects/landscape/landscape-common/src/wan_service/ipv6_pd/prefix.rs#L3-L40>)、[actual 与 LAN load](</home/vcup/projects/landscape/landscape-core/src/pd_prefix/map.rs#L26-L51>)、[配置校验](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_ipv6/prefix_group.rs#L138-L168>)。

LAN prefix group 可含 RA、IA_NA 和 IA_PD。RA/NA 分配 /64，index 0 保留给 WAN；静态 parent 当前校验 /56–/63，IA_PD pool_len 必须大于 parent_len 且不大于 64，范围不超过规划容量。`compute_subnets`先通过以上门，再按 LAN snapshot 归一化 parent 并分配；实际拿到更大地址块不会自动扩张原 LAN 规划。[分配校验](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_ipv6/prefix_group.rs#L172-L261>)、[运行计算](</home/vcup/projects/landscape/landscape/src/lan_service/lan_ipv6_server/mod.rs#L1528-L1629>)。

LAN `mode`默认 Slaac；全局 lifetime 默认 300 秒，preferred=lifetime、valid=2×lifetime、广告间隔 clamp 到 60–600 秒；旧 per-prefix lifetime/ad_interval 字段仍兼容反序列化但不是这些 runtime 值的来源。[配置](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_ipv6/config.rs#L12-L20>)、[寿命字段](</home/vcup/projects/landscape/landscape-common/src/lan_service/lan_ipv6/config.rs#L90-L179>)。prefix 变化先计算 diff，发送旧 prefix 的零 preferred/valid RA，再撤旧地址/路由、装新状态、清理 downstream PD 路由并触发立即 RA；发送失败被忽略，不能据此声称客户端已经收到撤销。[变更顺序](</home/vcup/projects/landscape/landscape/src/lan_service/lan_ipv6_server/server.rs#L755-L849>)、[撤销 RA](</home/vcup/projects/landscape/landscape/src/lan_service/lan_ipv6_server/ra.rs#L11-L53>)。

### D：正常前缀发布与状态迁移

WAN 获得有剩余期限的前缀 → 校验实际容量/规划兼容 → 算出各 LAN/下游分配 → 经资源协调装地址/路由 → 发布 RA/服务相应 DHCPv6 请求 → 记录本地安装结果与发送结果。外部客户端是否采用，必须另由可观察证据判断。

| 状态 | 进入条件 | 后续动作 |
| --- | --- | --- |
| 等待前缀 | PD 启用但无有效实际 prefix | 保留 LAN 配置，不伪造期望前缀 |
| 容量不满足 | 实际 prefix 太小或 WAN/LAN snapshot 不兼容 | 报告三者及原因，不从其他上联偷偷借前缀 |
| 已规划/待安装 | 前缀和各分配合法 | 申请资源变更；失败保留部分效果与恢复项 |
| 已发布 | 所需本地状态已应用，RA/DHCPv6 发送结果可观察 | 续期只更新相关有效性；不生成全局 session 换代 |
| 撤销/换号 | 上游失效、前缀变化或停用 | 先停新分配，按选定换号合同发撤销/降寿命信息，再清相应路由和租约；发送不保证到达 |

D 要求 LAN 对外宣告的授权期限与上游有效性有明确关系，不让一个固定 LAN lifetime 无条件续活失效的 PD；是否及如何保留旧前缀排空是需要评审的行为差异，不能用原版立即发零寿命证明无损换号。

**U：**上述代码未闭合上游 expiry 到所有 LAN 状态撤销的全链时序、RA-only 上游、DAD、全部 DHCPv6 IA_NA/IA_PD 分配与恢复、NAT66、ND/MTU 和多前缀重叠组合。prefix 容量检查通过不等于 IPv6 已连通。

## 5. 转发、NAT、黑名单与透明回程

### F：可区分的原始路径

1. **Landscape IPv4 NAT。**普通 TCP/UDP/ICMP 进入 NAT stage，HostDirect、广播/组播等分支绕过；WAN ingress 只对目标等于本 NAT 外部地址的包查映射。TCP 新状态只允许 SYN，非首片/ICMP error 不新建映射；LAN 查 internal endpoint，WAN 查 protocol+external port，再检查 mapping generation/ACTIVE/ref 和 remote 条件。queue、map 或 CT 建立失败会 drop，并对本次新映射做有条件回收。[stage](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tc_nat4_v4.bpf.c#L60-L147>)、[状态处理](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/tc_nat4_packet.h#L24-L179>)。
2. **映射与对端约束。**动态 TCP/UDP 映射在 allow_reuse 为 false 时只允许原 trigger address+port；ICMP/静态映射不走这个限制。原数据结构是 Rust `Range`，但端口队列实际按 `start..=end`初始化，缺省 32768–65535；DB 的静态 port overlap 校验也包含 end。不能按 Rust 类型名擅自改成半开区间。[remote/回收](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/tc_nat4.h#L51-L86>)、[runtime 默认](</home/vcup/projects/landscape/landscape-common/src/wan_link/runtime.rs#L14-L34>)、[队列初始化](</home/vcup/projects/landscape/landscape-ebpf/src/stages/nat4.rs#L53-L98>)、[重叠校验](</home/vcup/projects/landscape/landscape-database/src/wan_link/repository.rs#L241-L273>)。
3. **黑名单。**已读 TC WAN stage 在 egress 查目的 IP、ingress 查源 IP 的 v4/v6 LPM blacklist，命中 drop；HostDirect 绕过这些 stage 检查。这个事实不证明所有 firewall rule 或有状态防火墙已实现。[TC firewall](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tc_firewall.bpf.c#L18-L115>)。
4. **dae LAN direct。**正常已建状态的 LAN direct（包括非零 mark）可走 kernel pass-through；TCP map 满时只有 direct+mark0 的分支继续 direct，其余 drop。因而 `direct`既不能统一等于用户态拨号，也不能不分捕获方向地解释 mark。[具体决策](</home/vcup/projects/dae/control/kern/tproxy.c#L3189-L3260>)。
5. **两种接管交接不同。**Landscape 识别自己的 VLAN tag，取 flow ID、pop tag，默认 port=12000+flow ID，再解析 TCP/UDP；ICMP 有单独开关。dae 的内部入口要求 `skb->cb[0]=TPROXY_MARK`，设 mark/PACKET_HOST，并仅在 cb[1]要求时做 listener assignment；建立后的 TCP 可直接交栈。这些不是可直接串接的同一个包合同。[Landscape 入口](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/tproxy.bpf.c#L112-L154>)、[dae 入口](</home/vcup/projects/dae/control/kern/tproxy.c#L3971-L3994>)。
6. **dae 回程不是五元组 NAT。**redirect key 仅正向 IP pair，value 有 ifindex/MAC/from_wan/last_seen。已有 publisher 可刷新；不同 publisher 在 fresh 窗口保留旧绑定并计数，stale 后才可替换。回包反查 IP pair，改 L2/type，再按 from_wan 选择 ingress/egress redirect；不存在绑定时交栈。[结构](</home/vcup/projects/dae/control/kern/tproxy.c#L133-L154>)、[发布分支](</home/vcup/projects/dae/control/kern/tproxy.c#L2258-L2310>)、[回程](</home/vcup/projects/dae/control/kern/tproxy.c#L4131-L4169>)。该源码的 lookup→判断→BPF_ANY 并非已经证明所有 CPU 上的竞争互斥；fresh 竞争分支返回 0 也不表示竞争流获得自己的回程。

### D：三条正向路径及一次结果

| 网络决定 | 正常流程 | 网络模型仍负责的结果 |
| --- | --- | --- |
| 内核转发 | 来源归类 → 有序网络规则 → 选择可用下一跳/上联 → 所需过滤与地址转换 → 发出；回包按转换状态返回 | 规则与转换前后端点、真实方向/路径；不进入 HTTP/TLS 检查 |
| 用户态直连 | 网络接管 → 入口承载交付 → 带网络约束请求 direct 通道 → 转发 → 按原回程返送 | 原始目标和返送上下文，不把 socket 建立当业务成功 |
| 代理/协议处理 | 网络接管 → 选择 relay 或协议处理 → 出口 module 按目标/运输条件选择节点通道 → 回程 | 网络硬约束的来源、有效性及适用对象；业务选择不反向修改 NAT/设备身份 |

规则顺序、must/mark 与 DNS 特例按原能力保留；编译后的决定必须说清使用的是原始端点还是哪个观察阶段的端点。NAT 的映射不自动迁移到另一个 WAN 地址；回程关联不得因同名接口或相同 IP pair 出现就被另一来源覆盖。exact helper、map 布局和锁策略不在这里定版。

Capture 结果至少含承载类型、方向、原目标/实际观察元组、必要返送上下文、来源证据和网络安装依赖；缺失信息显式不可得。TCP/UDP/packet 的工作单位交由相应 adapter；是否可安全降级、丢弃还是结束连接按所在路径合同返回，不用一个空 socket 隐藏交接失败。

**U：**全量规则 parser/optimizer 等价、NAT TCP timeout/端口回收全部并发、hairpin/NAT66、XDP 与 TC 差分、所有分片/ICMP error、桥/虚拟接口回程及 offload 均需展开。C datapath 的这几个可读分支不证明 Rust verifier/内核功能已通过。

## 6. DNS 贡献与网络投影

**F：**原实现的隔离/贡献键及不兼容点已在[基线 DNS 行](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L32>)、[dae 投影行](</home/vcup/projects/loimi/docs/research/local-network-baseline.md#L46>)核查；答案类型、HTTPS hints、过滤前后记录和 fresh/stale 的最新证据归[DNS 设计](</home/vcup/projects/loimi/docs/models/dns/design.md>)。网络消费者不能把它们都解读成“客户端已访问该地址”。

**D：**以 `producer/incarnation + contribution_id`标识视图内贡献，以该 producer 存在期内递增的事件 seq 续接；贡献携带解析角色、名称/qtype、DNS rule revision、RR 来源/kind、fresh/stale、时效依据及 `answer_disposition`（解析后过滤/拟回复状态，不证明客户端实收），而不是最终网络 mark。网络规则单独决定 eligible role/kind/disposition、视图关联、stale 可否参与及上限；HTTPS hint 不自动升级成 A/AAAA 答案，任何贡献都不冒充客户端实收或访问证据。每次本地发送的成功/失败/取消另记并可关联贡献；UDP send 成功仍不证明实收，不为此增加 ACK 或按 waiter 重绑 cache owner。

正常过程是：快照给 incarnation+watermark+完整贡献集合 → 保留集合并合并到网络规则范围 → 经运行 writer 安装 projection → 分报接受水位与安装结果 → 从 watermark 后消费增量。Upsert 完整替换该贡献，Withdraw 仅移除该贡献并记 tombstone；同 IP 其他有效贡献仍保留。旧/重复更新不覆盖新状态；gap 时暂停后续增量并续传/resync，producer 存在期改变时以新快照替换该 producer 的完整集合，包括删除新集合缺席的旧 owner，而非累加合并。map 满/安装失败不冒充成功。DNS reply 成功与网络 projection 成功独立。

有效性按可比较的时钟存在期计算；重启不复用旧 monotonic deadline，不能从一次 stale reply 再授予无限网络有效期。投影到期不自动删除既有 NAT/网络流；网络规则声明是建立时快照约束还是持续有效/可撤销约束，出口在拨号、池复用、重试及回退时执行相应核验。

**U：**最终 projection key、并发数据结构、批量更新成本、强撤销对各 fast path 的覆盖以及 producer 重启后恢复剩余有效性的证据仍待实施验证。网络侧不承担 negative cache 或回复过滤的生产语义。

## 7. 更新、状态、预算与恢复

### F：局部更新与健康并不相同

Landscape section scope 分 `Session`和`SessionAndLease`；NAT4/health 与 lease 变化有关，其他 section 可仅依赖 anchor。静态 NAT 更新使 NAT section drop 当前 handle、重读 repository 并重新 attach；读失败会保留 last_static_configs，首次读失败时该集合为空，attach 失败报 Failed。不能因此承诺原静态 NAT 修改无损保留旧连接。[section scope](</home/vcup/projects/landscape/landscape/src/wan_link_service/mod.rs#L81-L109>)、[NAT4 运行](</home/vcup/projects/landscape/landscape/src/wan_link_service/nat4.rs#L12-L85>)。

链路健康默认关闭；默认间隔 10s、单探针 timeout 1000ms、失败/恢复阈值 3、reliability 1。当前配置只支持 IPv4 ICMP，最多四个显式 targets。evaluator 空轮不更新、第一轮失败不计失败数、Unknown 首个成功可直接 Healthy；Unhealthy 要连续 recovery_threshold 成功才恢复，reliability 按本轮实际 targets 数封顶。它不是 DHCP lease、IPv6 或节点通道全能力的证明。[配置](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L247-L304>)、[校验](</home/vcup/projects/landscape/landscape-common/src/wan_link/config.rs#L407-L456>)、[默认](</home/vcup/projects/landscape/landscape-common/src/wan_link/runtime.rs#L21-L30>)、[计算](</home/vcup/projects/landscape/landscape-common/src/wan_link/health.rs#L143-L220>)。

### D：变化只作用于真正依赖它的对象

| 变更/故障 | 保留和失效规则 | 可观察结果 |
| --- | --- | --- |
| 同接口续租、地址不变 | 更新期限；不重新创建无关的桥、协议计划或 DNS cache | 租约版本/有效性改变，安装仅做必要更新 |
| WAN 地址或实际 anchor 改变 | 使依赖旧源地址/接口存在期的 NAT、探针、路由重新准备；旧状态不能被新状态误继承 | 新旧依赖及每项处置，而非“link up”掩盖全部 |
| 网络规则/DNS 投影更新 | 按本规则的快照/持续限制处理新旧流；无关上联 acquisition 继续 | 规则/投影接受与安装版本、旧流保留/撤销情况 |
| NAT 静态配置更改 | 保留原参考重建差异；D 可研究增量更新，但须证明已有映射/端口 ownership 不冲突 | 未完成证明前不承诺无损 |
| 进程重启 | 从持久意图和实际资源重观察；旧 lease/deadline 的有效性须重新建立 | 恢复、重新获取或撤销的原因；不把上次 Running 当当前事实 |
| map/队列满、安装半失败 | 明确本次仍可服务的路径和需要恢复的效果；限制路径失败不默认 unrestricted | 原始错误、预算、部分状态和重试/人工恢复入口 |

本模型配置版本、上联 acquisition 身份、NAT 映射存在期、网络安装依赖、DNS seq 各有 owner。资源协调保证控制对象的操作次序和 claim，不能替网络模型决定一个包应否匹配；内核静默也不能由用户态引用为零推导。

预算由 owner 明示：上联/租约/前缀数量、NAT port/CT/fragment 容量、投影贡献和待重同步队列、探针并发/超时、事件积压与重试上限。除上列参考默认外不自造产品数值。容量不足必须报告在哪一层拒绝/丢弃/背压；观测成本和默认关闭模式仍按完整能力保留。

**U：**dae 双 routing slot、staged/fresh handoff、restart-only/cold-start 的资源级步骤由[资源设计](</home/vcup/projects/loimi/docs/models/resources/design.md>)展开；本稿不替代这些证据，也未验证跨进程 crash 一致性或并发安全。

## 8. 具体输入 → 预期可观察结果

以下是待执行的语义向量，不是运行日志。F 行为据上文引用推导，D 是应新增/修正的合同；各向量映射原能力 ID，不新增已实现能力声明。

| 向量 / 原 ID | 输入及前置条件 | 预期输出与证据性质 |
| --- | --- | --- |
| NET-V01 / L-NET-01 | 某 LAN 接口有旧服务和桥 controller；提交切 WAN；分别注入 controller detach 成功/失败 | F：旧服务先撤，尝试解除 controller，再写新 zone，原 handler 可仍返回 success。D：成功路径显式确认新职责；detach 失败报告实际/持久不一致及恢复项，不报告全部 applied；不扩大删除桥的权限 |
| NET-V02 / L-WAN-01、L-WAN-02 | Ethernet 上联 v4=false、pd=true；另一个 native PPPoE 配置同开关；同 attach 再加第二个 Ethernet-class | F：前者 active，PPP 不会仅靠 PD 启动；第二个 Ethernet-class 校验冲突。D：管理输出分别是 V6-only acquisition、未启动 PPP 和冲突，而不是同一个“接口 up” |
| NET-V03 / L-WAN-01 | 当前 xid=X，OFFER `198.51.100.20`，随后 ACK `/24`、lease=3600、无 T1/T2、router=`198.51.100.1`；另送错误 xid 和 NAK；default_router=false | F：合法 ACK 得 T1=1800、T2=3150，产生 BindLease；错误 xid 无动作，持租约时 NAK 先 ReleaseLease；有 link route 不自动启用默认路由。D：注入地址安装失败时 `leased+degraded`，不可发布可用 NAT/路由；不伪称已释放或已应用 |
| NET-V04 / L-LAN-01 | server=`192.0.2.1/24`，动态池 `[192.0.2.10,192.0.2.20)`；客户端请求空闲 `.12`，另请求 `.30`；请求带 option55 | F：无 offer 但 `.12`合法且未占用也可 ACK；`.30`产生 NAK，ciaddr/yiaddr=0，配置 options 清空，仅 type/server-id，不做 MAC 学习。D：记录租约结果而非业务身份；存储/数据面学习结果与 ACK 发送结果不混报 |
| NET-V05 / L-WAN-02 | native requested_mru=0；LCP 选择 PAP，IPCP 已完成而 IPv6CP 被拒；另一场景 auth type=`0x9999` | F：runtime MRU=1492；前者可保留 IPv4、IPv6 不可用，后者 UnsupportedAuthType。D：分别显示建立/地址族结果；认证失败不得被当作链路健康成功；redial 遵守其配置预算 |
| NET-V06 / L-IP6-01 | 实际 `2001:db8:100::/56`，WAN expected=/60，LAN snapshot=/60，RA index=1；随后实际仅 /64或前缀撤销 | F：初次通过两门，分配 `2001:db8:100:1::/64`；/64 不满足 WAN /60，不生成该 LAN subnet。移除旧 subnet 时发送零寿命 RA 后撤路由。D：区分已发送与已到达，报告等待/容量不满足及每项安装结果；不得继续用期望前缀伪造有效授权 |
| NET-V07 / L-WAN-01 | 默认 health 阈值，初始 Unknown；一目标首轮失败，再连续三轮失败，再三轮成功；中间插入空轮 | F：首轮 warmup 不记失败；随后到 Unhealthy，第三个连续成功恢复 Healthy；空轮不改变判定。D：此结论只适用于该上联/源地址/探针，不覆盖 IPv6、代理组或业务可用性 |
| NET-V08 / L-NAT-01、L-FW-01 | NAT external=`198.51.100.2`；TCP 无映射非 SYN / SYN、UDP新流、非首片三组；allow_reuse=false；动态范围缺省且静态 TCP wan_port=65535；普通 WAN 流命中 blacklist | F：非 SYN/非首片不能凭空新建映射；SYN/UDP 在资源充足时创建，后续不同 remote 不满足 trigger 则拒绝；65535 在动态范围内，静态重叠被拒；非 HostDirect 黑名单在相应源/目的方向 drop。D：失败带原因与容量，不能换成 unrestricted；完整 TCP/fragment 演进另验 |
| NET-V09 / D-CAP-01、D-PATH-01、D-MARK-01、L-TPROXY-01 | dae 内部入口 UDP 包 cb[0]错误/正确两组；正确组 cb[1]=UDP且 listener 存在；同 IP pair 两 publisher 在 fresh 窗口竞争，随后原流回包 | F：错误标记 drop；正确标记设置交栈条件并请求 listener assign；竞争保留原绑定，原回包按原 MAC/ifindex/from_wan 返送。D：交接结果验证实际绑定，冲突不宣称新来源回程成功；Landscape VLAN tag 需专属 adapter，不能以同端口替代交接合同 |
| NET-V10 / L-DNS-02、D-DNS-03；M-04/M-05 | 同一视图贡献 A、B 指向同 IP；A 是 fresh A-record，B 是 stale HTTPSHint；规则只接受 fresh A/AAAA；随后 Withdraw A(seq=8)、迟到 Upsert A(seq=7)、producer 重启或 map满 | D：初次仅 A 投影；撤 A 后 B 不维持授权，迟到更新不复活 A；重启先重同步/重建时效，map满分报 accepted≠installed。若另有合格贡献 C 则保留 C；DNS 回复仍按 DNS 合同，既有 NAT 依网络规则而非 TTL 自动销毁 |
| NET-V11 / L-LAN-02、L-LAN-03 | 同一 LAN 有地址分配 server 和 ProxyDHCP；PXE client DISCOVER | D：server 的 OFFER/ACK 含 yiaddr/租约且不含菜单服务声明；ProxyDHCP 只回启动信息、不创建租约，两角色应答可按 server-id/来源端口区分并分别记账；prepare 阶段对同接口角色冲突显式报告。均为设计合同，未运行 |
| NET-V12 / L-LAN-02 | option93=0（legacy BIOS x86）与 option93=7（x64 UEFI）两组客户端 | D：前者获 BIOS chainload artifact（如 `undionly.kpxe` 类），后者获 EFI artifact（如 `ipxe.efi` 类）；同一客户端 chainload 后不收到错误二次 chainload；缺 option93 不默认固件类型，走显式 unknown 或拒绝 |
| NET-V13 / L-LAN-02、L-LAN-03 | ProxyDHCP 角色在 4011 提供 PXE menu/boot server 列表；客户端按菜单选择 | D：menu 应答（4011）与 DHCP 启动应答（67）是分开的交互与 listener，均经资源协调安装并单独记账；无 4011 能力时不得仅发 67 bootfile 冒充 PXE menu |
| NET-V14 / L-LAN-02 | 客户端 option55 未含 66/67；配置来源分别为 DHCP 头 `file`/`siaddr` 字段、option 66/67、force 类配置 | D：force 不依赖 option55 仍发送；非 force 且未请求时按 RFC 2132 §9.4/§9.5 语义（当 DHCP 头 `sname`/`file` 字段被 option overload 占用时的替代）显式记录策略；字段与 option 同时配置须冲突检测并报告来源，不静默二选一 |
| NET-V15 / L-LAN-02 | 客户端 option93 单报文携带多架构值（如 0 与 7） | D：按 RFC 4578 允许的多值列表逐项匹配并产出单一 boot 决策，记录所选架构及理由；不静默取首个值，不混合两类 artifact；未知架构值进入显式 unknown 分支 |
| NET-V16 / L-LAN-02 | 传统 PXE client 无 option175 → chainload artifact；chainload 后 client 携带封装 option175/ iPXE user class → HTTP boot script | D：option175 为封装 option，不得当顶层 option 编码或匹配；iPXE 判定依据（175/60/77 组合）显式记录，误判会二次 chainload 或给错 artifact；每步 artifact 引用、revision、下载状态分开记账 |
| NET-V17 / L-LAN-01、L-LAN-03 | 同网段两个地址分配 server 共用同一 server identifier 且地址池不相交（特定配置）；客户端先后收到 A 的 NAK 与 B 的 ACK；另观察双 OFFER | D：NAK（清 options 仅 type/server-id）与完整 ACK 可按 server-id/入接口归属区分；多 OFFER 时地址分配 owner 单一、client 选择结果可诊断；Loimi 不得在同一接口隐式成为第二 server；冲突报告保留原始报文证据。该 NAK+ACK 是上述特定配置的观察（不同 server-id + 池不相交未复现），不普遍化为“双 server 必冲突” |
| NET-V18 / L-LAN-03 | relay 注入 giaddr 与 option82（circuit-id/remote-id）；server 回包 | D：应答目的为 giaddr 对应 relay 而非广播，按 relay 会话过滤回包 ingress；boot 策略可按 option82 子选项选择；缺 giaddr 的 relay 交互按非法输入拒绝；reply 过滤与 client 续租路径可达分开验收 |
| NET-V19 / L-LAN-04 | DHCP ACK 已发出；随后 TFTP 文件缺失、读取超时、发送中断、HTTP 404/超时各一例 | D：每例单独报 `delivery_attempt` 失败及原因，不把 DHCP 成功回写为交付成功；文件 revision 切换后新读取得新版本并记录；客户端是否取得/执行脚本保持未知 |
| NET-V20 / L-IP6-01、L-LAN-02 | DHCPv6 启动选项（RFC 5970 及 option 59/60/61/62 的编码、请求条件与适用客户端） | U：独立于 DHCPv4 66/67 建模；dnsmasq 侧已有真实 Reply 报文证据（W：59–62 按配置原样承载、61 不裁剪/不回显/不排序、61/62 无长度校验），但无专门实现，可用通用 `option6:` 手工拼出，缺 RFC 5970 的动态架构裁剪/回显/排序与长度校验（[dnsmasq 能力版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)）；Landscape/dae 侧、有状态 DHCPv6 与真实 UEFI HTTP Boot 客户端接受度仍待核查，向量未运行 |
| NET-V21 / L-LAN-01 | 67 端口收到无 option 53、无 magic cookie、vend 区 ≤64 字节的 BOOTP 报文；对照一组正常 DHCP DISCOVER | D（设计合同，未运行）：产出 `Reject(UnsupportedExchangeForm{Bootp})` + 诊断事件，不静默丢弃、不误当 DHCP、不影响后续 DHCP 服务；`BootDecision` 输入显式带 `exchange_form=Bootp`，header `file`/`sname` 作为唯一合法输入来源进入拒绝判定。参考臂：**F（源码）；报文级 W 未执行**，转引 dhcp-surface §2.8——dnsmasq 独立分支 `mess_type==0 && !pxe`、vend 64 字节、`bootp` tag、`bootp-dynamic` 才动态分配（`harness/dnsmasq/cases/` 下无 bootp 用例，BOOTP 只有 S 证据，不得写成「参考已实测」） |
| NET-V22 / L-LAN-03 | `dhcp-reply-delay=5s` 时并发 N 个 DISCOVER，另测延迟窗口内 SIGTERM | U（未运行）：统计应答率与信号响应时延；D 要求延迟窗口内“对后续 DHCP 报文失聪”的可达性窗口显式报告，不把它当“只是慢一点”（源码注释 </home/vcup/projects/dnsmasq/src/dnsmasq.c#L2438-L2440>；relay 拓扑下首条延后应答丢失 W-11，机制未闭合） |
| NET-V23 / L-LAN-01 | 高负载使 30s 窗口内探测率 >60%（触发 `no-ping` 限流），再分配一个实际已占用的地址 | U（未运行）：观察是否分配了实际冲突地址；D 要求“地址可用”在探测被限流跳过时不得谎报，`address-available` 结果带 `probe_performed: bool`（源码限流 </home/vcup/projects/dnsmasq/src/dhcp.c#L775-L795>） |
| NET-V24 / L-LAN-01 | `leasefile-ro` + `dhcp-script`，脚本 `init` 输出畸形/部分租约行；另测脚本失败退出码传播 | U（未运行）：D 要求租约库所有权转移显式化、init 解析失败可诊断、失败退出码不静默吞；参考 `leasefile-ro` 是“所有权交给外部脚本”而非“只读”（W-13） |
| NET-V25 / L-IP6-01 | RA 三态 `ra-only`/`ra-stateless`/`ra-names` + `ra-param` 四参数（interval/lifetime/prio/mtu） | U（未运行）：M/O/A 位与 prefix autonomous 位按五模式矩阵断言；RDNSS/DNSSL 寿命取接口 preferred lifetime（与 RFC 8106 不一致，W-C1，须单独登记）；interval clamp 4–1800、稳定期 3/4×interval；`ra-names` 的 DNS 侧效果未测 |
| NET-V26 / L-IP6-01 | 重启前后 DUID：同一租约文件（有 `duid` 行）/ 每次全新租约文件 / `--dhcp-duid` 但文件已有 DUID | U（未运行，W 参考臂 A8）：D 要求 DUID 存在期落到可持久载体、可独立查询、配置值被文件值静默覆盖时须报告；参考“改 `--dhcp-duid` 重启 server-id 不变”是 W 证实的反直觉行为，Loimi 不得复刻静默让位 |
| NET-V27 / L-LAN-02 | `dhcp-match` 对同一 option 值分别用 hex / 通配 / 带引号字符串三种写法 | U（未运行）：D 要求结构化匹配器输出 `matched_predicate` 与命中原因；参考 `match_bytes` 的 hex 走一次性前缀 `memcmp`、字符串走滑动匹配，两种语义不可混用（dhcp-surface §2.5） |
| NET-V28 / L-LAN-01 | `dhcp-lease-max=1`，第二个客户端完整 DORA | F+D（W 参考臂 W-14）：参考先 OFFER 后 NAK（`no leases left`），非“拒绝 DISCOVER”；D 显式声明上限的可观察语义是“OFFER 后 NAK”，或选择不照抄并登记差异 |
| NET-V29 / L-LAN-03 | relay：普通 relay 透传 option82、split-relay 注入 4 子选项并回客户端前剥离；server 原样回显；`giaddr=0`+82 入包 | F+D（W 参考臂 W-1/W-3/W-4/W-5/W-7）：D 按跳记录添加/回显/剥离，split 才剥离、普通不剥；server 回包 UDP 目的 67；`giaddr=0`+82 的入包按 Loimi 合同拒绝（有意严于参考）；split 的 remote-id=ifindex 是私有用法须对账；普通 giaddr 填接收接口、split 填 server-facing+link-selection；未知子选项默认回显，例外仅来自具体定义；hop=16/17 分别验证可转发与 MUST 丢弃 |
| NET-V30 / L-LAN-04 | 同一 TFTP 进程先后两次交付不同文件，前一次首块为短块（<块大小，含 0 字节），后一次请求另一个文件；另测跨客户端 | F+D（W 参考臂 tftp §3.1/§3.2）：参考后一次（含跨客户端）首块被前一次内容顶替且日志仍写 `sent`；D 要求 `delivery_attempt` 成功必须由端到端内容校验支撑，不得以服务端日志为成功依据，自实现不沿用共享预取缓冲 + 跨请求脏偏移 |
| NET-V31 / L-LAN-04 | `--tftp-single-port` + `bind-interfaces` 连续 N 次交付；`--tftp-max=1` 下 4 个并发 RRQ；`--tftp-port-range=20000,20001` 下 3 个并发 | U（未运行，W 参考臂 tftp §3.3/§2.5：单端口成功率 9/18、失败为客户端零应答 + 服务端 `Network is unreachable`；`tftp-max=N` 实际服务 **N+1** 且超限**静默丢弃**；`port-range` 启动即把并发上限静默收缩到端口数）。D 要求：单端口**不默认开启**、设为显式兼容项；参考成功率只进参考画像，Loimi actual 由自身验收观察产生；每一次「丢弃／没发出去」都记成**服务端侧可查询状态**（含原因与计数），不得只留日志文本，也不得记为已交付；`configured`/`effective` 容量分列且带原因。判据：客户端未收到时必有一条服务端状态可对应 |
| NET-V32 / L-LAN-01、L-IP6-01 | DHCPv6 有状态：SOLICIT→REQUEST（`do_fuzz=0`）与 RENEW/REBIND（`do_fuzz=1`）各一轮，同一租期 86400 秒；另加客户端请求更短寿命、与客户端 `preferred > valid` 两组 | F+D（W 参考臂 A1/A3/A4/A2）：SOLICIT/REQUEST 的 T1/T2 精确等于 `min/2` 与 `7/8·min`（43200/75600），**无抖动**；RENEW/REBIND 才抖动，实测 t1 落 `[40243,43200)`、t2 落 `[72589,75600)`，与上界 `min/16=5400` 一致。两条反例须一并纳入：客户端 `preferred > valid` 时**两个寿命值都被忽略**并回落配置值；客户端请求更短时采纳更短值（实测 2000/1000 → T1=500、T2=875，T2 可大于 valid 的一半）。D 要求：抖动是**按消息类型分档**的显式语义并可分别断言，不得写成「T1/T2 总带抖动」，也不得把「无抖动」当偶然 |
| NET-V33 / L-LAN-01、L-LAN-03 | 同一接口（同接口存在期、同地址族）同时配地址服务角色与 relay 角色；一次 DISCOVER；另做「仅 relay」「仅 server」两个对照 | F+D（W 参考臂 W-10）：参考**两者都生效**——relay 照常转发给上游（日志 `DHCP relay at`），本地 server 也用自己的池回 OFFER，客户端 ACK 本地那条（`server-id` = 本地、`giaddr=0`），即**客户端收到两个 OFFER 后自选**（3/3 一致）；man page 的「relay 优先」**强于实测**。D 要求：prepare 阶段返回精确 `Conflict`（两侧角色、接口存在期、地址族、来源配置行），**不安装 listener、不发任何 OFFER**；判据含「抓包 OFFER 帧数为 0」，仅凭日志不足以判定；解除其中一个角色后 reconcile 成功并报告「曾存在冲突、已解除」。与 NET-V17 同族但不同成员：V17 是两个地址分配者，本条是**同一进程内的角色叠加**，不得互相替代 |
| NET-V34 / L-LAN-05 | 租约恢复语义：①同一客户端 DORA 落盘后**杀进程重启**，再发 DISCOVER/REQUEST；②启动前在租约文件里预写一条有效租约（含 hostname、可含 client-id），客户端 INIT-REBOOT 请求该地址；③租约文件里同时有一条**已过期**与一条有效条目，冷启动 | F+D（W 参考臂 W-12，用例 `lease-persist` 的 P2/P3/P7 共 72 CHECK × 3 次重跑，构建 `dhcpv4pxe`=`123ea6d6…c60cca`）：参考**重启后拿回同一地址**、预写租约在 INIT-REBOOT 被**读取并认可**、已过期条目**启动即被 prune**（有效条目保留且可 ACK）。D 要求：①「重启后同址」是**语义承诺而非巧合**——恢复必须来自持久载体并可查询（`lease_recovered` 带载体标识与恢复时刻），不得靠「重新分配恰好同址」蒙对；②INIT-REBOOT 请求的地址若存在于持久租约库，须以该记录为权威并记「来自恢复」而非「新建」；③过期判定以**启动时刻的时钟**为准，prune 必须**可观察**（被 prune 的条目数 + 每条的 expiry 与判定依据），不得静默丢弃；④时钟回拨/租约文件损坏时的行为须显式（拒绝启动或按声明的降级策略），不得静默当作空库。判据：重启前后同一客户端得到同一地址**且**该结果带恢复来源字段；过期条目在启动日志/状态里逐条可查；把 `lease_recovered` 与 `lease_new` 混为一谈即 FAIL。本条与 NET-V24 分工：V24 是 `leasefile-ro` + script 的**所有权转移**，本条是**恢复语义本身**；与 NET-V28（容量上限）互不替代 |

验收需同时给配置/输入、状态转移、可观察包或操作结果及资源快照；只证明无崩溃、读取源码中的单元测试、或得到一次管理 success 都不构成这些向量通过。

**归属提示：** 本轮验收裁定 4-8（未授权 AXFR 不得泄漏给上游）的合同与向量由 DNS 模型持有（[DNS 设计](</home/vcup/projects/loimi/docs/models/dns/design.md>) DNS-39、能力 ID L-DNS-04），本条目不新增 NET-V 编号，只要求在权威职能内终结拒绝、不得落回转发路径。

## 9. 未闭合清单与跨模型归属

| 完整目标的相关 ID | 本稿已深入部分 | 仍须展开；不删除目标 |
| --- | --- | --- |
| L-NET-01/02、L-WIFI-01 | bridge/controller/zone 的调用链 | VLAN/overlay、WiFi 模式和外部程序、所有 netlink 字段/默认/失败 |
| L-WAN-01/02、L-LAN-01 | active/defaults、DHCP 代表 FSM/回复、PPP NCP 失败、health evaluator | static 路径、全部 DHCP/PPPoE options/状态及 pppd 集成、长期租约恢复、MTU/MSS |
| L-IP6-01 | 两道 PD 容量门、RA 分配/撤销次序 | WAN PD FSM、IA_NA/IA_PD 全部响应、DAD/ND/RA-only、多前缀冲突、有效期全链 |
| L-ROUTE-01、L-FW-01、L-NAT-01 | TC blacklist、IPv4 NAT 建立/remote、端口区间 | 完整路由/规则编译、禁用入口、timeouts/hairpin/NAT66/XDP/ICMP/分片差分 |
| L-BPF-01、D-HOOK-01、D-NS-01、D-RELOAD-01、D-OFFLOAD-01 | 与网络语义相关的状态寿命/失败输出 | 资源身份、加载/切换/恢复、内核能力由[资源模型](</home/vcup/projects/loimi/docs/models/resources/design.md>)验证，不能把源码内引用计数当静默证明 |
| L-TPROXY-01、D-CAP-01、D-PATH-01、D-MARK-01、D-RULE-01、D-SNIFF-01 | 两套交接、direct 分支、回程 publisher | 全规则/捕获方向/协议、进程归因、metadata/probe、跨 CPU/tuple 竞争及 UDP pins；承载语义接[协议模型](</home/vcup/projects/loimi/docs/models/protocols/design.md>) |
| L-DNS-01/02/03、D-DNS-01/02/03 | 网络消费者的贡献/投影合同 | DNS cache/transport/过滤/本地名由[DNS 模型](</home/vcup/projects/loimi/docs/models/dns/design.md>)负责；本稿不接管答案有效性的生产 |
| D-NODE/TRANS/SUB/GROUP、L-DOCKER/GEO/DDNS/CERT/GW/OBS/OPS/UI 等既有系列 | 明确网络调用/数据来源 seam | 分别保留[出口](</home/vcup/projects/loimi/docs/models/egress/design.md>)、[管理](</home/vcup/projects/loimi/docs/models/management/design.md>)及其他模型的完整能力；列名不是已经闭合 leaf |

**dnsmasq DHCP 面（F1–F14，76 项）未闭合清单收口。** F6 为 6 个本账 leaf + 1 个由 DNS 总账唯一记账的 `dynamic-host` 交叉引用。 已被 [DHCP 面总账](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-surface.md>) 与三个实验文档闭合为“已由源码总账闭合，仍缺运行验证”的项：

- 纯 BOOTP 的交换形态、`BootDecision` 的 `exchange_form`/`boot_channel`/`capability_scope`、保留 option 与非法编码的显式失败判据、`option_filter` 同号多条裁决、iPXE 多判据不等价、`pxe-service` 自动编号坑、报文空间不足的 `response_build` 结果——**已由源码总账闭合**（dhcp-surface §2.4/§2.5/§2.7/§3.1/§4），运行验证见 NET-V21/V27。
- 租约恢复、`--dhcp-lease-max` 耗尽、`leasefile-ro` 所有权、DUID 持久化载体、relay option 82 三处不对称、server 回包 UDP 67、relay+server 双 OFFER、split 才剥离、T1/T2 抖动、RDNSS/DNSSL 寿命——**已由 W 实测闭合**（relay-lease 实验 §3、v6/RA 实验 §3/§4/§5），运行验证见 NET-V24/V26/V28/V29/V34（V34 为**租约恢复语义的专属向量**，恢复本身不再只挂在 B-13 段落上）。
- TFTP 交付全链、权限与运行身份、单端口**成功率未达 100%（机制未闭合，仅「最可能原因」）**、`tftp-max` 静默下调、运行期串号——**已由 W 实测闭合**（tftp 实验 §2/§3），运行验证见 NET-V30；单端口那一条的合同只要求「无应答必须由服务端显式记录」（NET-V31），**不依赖机制结论**，且不得写成「单端口模式不可用」。

仍**未闭合且具名**（不因 surface 已列就转名“已覆盖”）：

| 未闭合项 | 缺什么 | 归属 |
| --- | --- | --- |
| `enable_pxe` 三处耦合完整组合矩阵（`pxe-service`/`pxe-prompt`/`dhcp-option-pxe` × 55 三态 × arch 多值 × 封装/非封装） | 需实验：转引 W 只覆盖 16 用例与 4 用例，未覆盖三者同配与 `dhcp-pxe-vendor` 覆写 | 网络（NET-V12/V13/V16 扩展） |
| `dhcp-reply-delay` 窗口内失聪的真实影响 | 需实验：延迟窗口内并发 DISCOVER 丢弃率与信号响应时延；relay 拓扑首条丢失机制（W-11）未定位 | 网络（NET-V22） |
| `no-ping` 高负载限流下的地址冲突率 | 需实验：60% 限流触发时是否分配实际冲突地址 | 网络（NET-V23） |
| `leasefile-ro`+script 的 `init` 协议容错 | 需实验：脚本输出格式契约、失败退出码传播 | 网络（NET-V24） |
| relay 全链（含 v6 relay、多级嵌套、`dhcp-proxy` 对已存在 lease） | 需实验：v4 仅一级 relay、v6 relay 完全未测 | 网络（NET-V29 扩展） |
| DHCPv6 IA_NA/IA_PD 有状态、`ra-names` DNS 侧、`router_lifetime` 仅剩旧前缀归零、`--dhcp-rapid-commit` | 需实验：v6/RA 实验只测 IA_NA 与 RA 报文形状 | 网络（NET-V25/V26 扩展） |
| 真实固件/客户端接受度（PXE ROM/UEFI/iPXE/UEFI HTTP Boot） | 需实验：所有报文形态结论只到合成帧或 S/W，无真实固件 | 网络（NET-V12~V16、V20） |

以上未闭合项仍是覆盖目标的一部分，不因“参考如此”或“尚未核查”缩小；闭合前不得写入验收通过记录。

**F/D/U 收口：**已闭合的是上述代表分支的静态证据链。D 对“acquired≠applied”、回程冲突可见性、资源协调和有效性关系作显式改进；并未证明参考实现所有行为正确或 Rust 替代可行。下一步应按这些向量补固定版本的差分/失败执行证据，并逐字段扩 leaf；无需为继续研究先实施一个全局网络对象模型。
