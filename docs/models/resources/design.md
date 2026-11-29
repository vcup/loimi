# 网络资源协调：身份、写入权与可恢复安装

状态：模型内部设计提案；仅文档研究，未编译、未运行内核探针、未安装程序或改变参考仓库。术语见[资源术语表](</home/vcup/projects/loimi/docs/models/resources/GLOSSARY.md>)，领域关系见[模型映射](</home/vcup/projects/loimi/docs/model-map.md>)，完整功能范围见[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)，Rust gates 见[数据面研究](</home/vcup/projects/loimi/docs/research/rust-dataplane.md#7-下一阶段-gates本轮全部未执行>)。本文细化 `observe / prepare / reconcile`，不引入全局 Policy、Generation、Client 或跨模型总事务。

**阅读约定：F = 固定源码/一手规范可确认的事实；D = Loimi 拟采用的合同；U = 尚未验证或裁决的事项。** F 不等于运行通过；D 不冒充上游能力；U 不因此从完整 Landscape + dae 目标删除。除 §1 标为 F 的证据外，§2–§8 的规范性条款均为 D，§9 逐项列 U。

## 1. 研究基线与实际安装行为（F）

### 1.1 固定来源

本轮核对本地 HEAD、origin 和工作区状态，两份参考仓库均无工作区修改：

| 来源 | 固定版本 | 证据用途 |
| --- | --- | --- |
| Landscape | `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`，origin `https://github.com/ThisSeanZhang/landscape.git` | runtime、maps、WAN dispatch、TC/XDP、NAT timer 的创建/写入/退出路径 |
| dae | `460cec77f4365abfd9ea6fae04b66466dd4861cb`，origin `https://github.com/daeuniverse/dae.git` | namespace、TCX/classic、reload/handoff/rollback、进程流状态与 offload |
| Linux | tag `v6.12` 解析为 `adc218676eef25575469234709c2d87185ca223a` | pin 引用、map-in-map、mprog revision guard、netlink dump 完整性；不是选定 Loimi 最低内核版本 |

本地源引用行号均对应上述 SHA。2026-11-17 读取 Linux 固定提交的 GitHub Contents API，内存解码，未新增源码副本。[内核 eBPF 文档入口](<https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/Documentation/userspace-api/ebpf/syscall.rst>)把命令文档生成自 UAPI；本文直接引用相应 UAPI 行。`docs.kernel.org` 三次读取均因 `ENOTFOUND ipv4only.arpa` 失败；后续补读 TCX conditional-update/timer 细节的请求遇到 TLS EOF，未取得的保证不作为 F。已读证据不推广为所有内核/backport/架构的保证。

### 1.2 从成功路径和失败分支提炼合同

| F 编号 | 源码中的实际行为 | 对 D 的约束，不是实现已完成声明 |
| --- | --- | --- |
| F-R01 | Landscape runtime 明确要求一个 map space 只有一个活 owner；先初始化 shared maps，再创建 route backbone 和 XDP 仲裁器。[runtime:1–12、79–103][L-runtime] | map space 是合作边界，不是内核隔离：两个不同 space 仍可能竞争同一真实挂点。顺序依赖必须进入计划 |
| F-R02 | 普通 pinned map 比较 type/key/value/capacity/flags；带 inner template 的 outer 不复用，因为该 MapHandle 无法核验模板。ensure 路径不匹配便尝试移除 pin 再创建，per-boot 路径使用总是重建的策略；全局 cleanup 的待 unpin 数组长度为零。[map spec/reuse][L-map-spec]、[ensure][L-map-ensure]、[cleanup][L-map-cleanup] | ABI 不只大小；无法观测不能当匹配，删 pin 不是证明原对象已释放。Loimi 不照搬“打不开便删” |
| F-R03 | WAN dispatcher 单 writer，注册立即填充表，初始 publish 失败阻止 attach；生产共享 seed arena。复用旧半区前固定等 `2ms`，注释以 packet walk 很短作理由。[dispatcher:1–30、82–109][L-dispatch] | 保留“先完整准备、后可达”的正常顺序；2ms 是参考假设，不是 kernel quiescence 证据 |
| F-R04 | Landscape TC helper 用 `handle(1)/priority/replace(true)`；Drop 查询后 detach。native XDP attach 前调用无条件 SKB detach 并忽略其结果；native detach 填 `old_prog_fd`，SKB detach 未填，成功时卸下该模式当前程序。[TC][L-tc]、[XDP][L-xdp] | 不能把名字/ifindex/priority 当释放授权；未知 foreign SKB 不可盲拆。条件化 detach 与无条件 detach 必须分报 |
| F-R05 | chain 以 direction、stage、family 组织。`relink_family_stages` 先删 next/root entries，再逐 family 重连；`link_family_chain` 先写 root，随后写 successor。[stage:14–24、114–161][L-chain] | 这些多次 map writes 不是原子 chain replacement；Loimi 要明确暂态可见性和发布点，不能仅因使用 PROG_ARRAY 就声称无半链窗口 |
| F-R06 | dae HookSet 以 scope/ifindex/direction/priority 管理；已有 classic filters 时保持 classic，否则试 TCX，只有 `ErrNotSupported` 才转 classic；TCX 排序用 head/before/after links。classic replace/ACK 错可能已生效；失败补偿再失败则保留 partial transaction。[hook key/backend][D-hook-key]、[attach/update][D-hook-attach]、[commit/rollback][D-hook-commit] | backend 顺序模型不同；error 不等于 no effect。可恢复记录不能在补偿失败时丢掉 |
| F-R07 | classic 清理 helper 按 exact handle 枚举删除，故意忽略 priority，以清旧版自动 priority。[delete helper:18–47][D-delete] | 这是上游兼容策略，不是 Loimi 获得同 handle 下所有 filter 的所有权；清理必须按已授权对象集合 |
| F-R08 | fresh datapath 重载替换 program 时复用 `conn_state_map/redirect_track/cookie_pid_map`，连接表容量变化延至 cold start。cleanup writer/UDP datapath handoff 要核验旧 owner，后续失败有逆向 adoption。[fresh state][D-fresh] | 网络规则快照与 live flow state 分开；替换 program 不自动清空 map；writer 转移不是仅换 Arc/FD |
| F-R09 | shared reload 的 routing epoch 先 prepare/stage 非活跃 slot 再更新 active selector；fresh datapath 则准备自己初始的 active slot。要求外层单 publisher。只有两槽，上一代未退休阻止第三次 staged reload。旧 slot cleanup 关闭 rollback，源码明确尚无覆盖旧 TC invocation 的已证 kernel grace period。[epoch prepare/publish][D-epoch-publish]、[retire][D-epoch-retire]、[busy][D-reload-busy] | slot 是可复用位置，不是唯一代际；一个 selector 更新不是 hooks/DNS/listener 全局提交，也不允许立即覆盖旧 slot |
| F-R10 | dae 的正常 handoff 依序 prepare HookSet、commit flip、转移 HookSet owner、必要时 adopt flow datapath、publish runtime；rollback 在 HookSet 归属恢复失败时提前返回，避免继续改错 owner 的 hooks。[handoff][D-handoff]、[rollback][D-rollback] | 物理挂接、资源归属、使用者接纳是不同动作，journal 要分别记录；恢复旧引用本身不等于恢复旧执行路径 |
| F-R11 | namespace 使用共享实例；`SetupWithOwnership` 对已经 setup 返回 false，进入 setup 的分支连失败也返回 true，因此该值不是“所有子对象创建成功”证明。执行时复制 netns handles、专用线程 setns，失败恢复不能把错误 namespace 的线程返还调度器。Netkit 尝试失败会回 veth，创建路径先删同名 link；路由表 2023、mark `0x08000000` 属该参考配置。[setup/With][D-ns]、[device choice][D-ns-dev]、[routes][D-ns-routes] | namespace 位置、设备存在期、执行线程归属是独立前提；该 mark/table 不能直接当 Loimi 全局常量 |
| F-R12 | stale netns 恢复只在两次 umount 分别 EINVAL、remove EBUSY 的签名下考虑覆盖；源码承认 tmpfs cover 整个 named-netns 目录会隐藏其他工具的名称。[recovery:699–734][D-ns-cover] | 错误签名和恢复影响范围都要入报告；Loimi 不把“恢复自己”解释为自动覆盖共享目录 |
| F-R13 | NAT4 timer 通过 CAS 状态和 generation 校验清理，回收队列项带 `generation+1`；queue push 失败重试。初次 timer init/callback/start 失败调用 CT 项删除，并向调用者返回插入失败。[timer:100–220][L-timer] | 数据面并发不被控制面 mutex 排除；不能整 value 复制含 timer 状态，或旧清理跨 generation 释放新端口 |
| F-R14 | cgroup 六 hooks 逐个 attach，失败逆序 close；optional direct observer 失败不让必需 TC transaction 失败；sockmap 默认需显式 opt-in，links 绑定共享 bpfObjects 引用，accounting 失败尝试 close verdict link，但该 close 错误被忽略。[cgroup/offload][D-cgroup-offload]、[optional/error][D-hook-optional] | 必需/可选由功能合同声明，降级可见；可选不等于功能不做。挂上 accounting 不证明实际命中，旧流不能任意切回 relay |
| F-R15 | Linux pin 成功增加对象引用，unlink 只移除该引用；创建 map-in-map outer 所用的模板 inner 与 outer 有各自的寿命，BPF 只能 lookup outer，userspace 可 update/delete；mprog detach 的非零 revision 不匹配返回 ESTALE；netlink dump 标 `NLM_F_DUMP_INTR` 时需重试。[pin][K-pin]、[map-in-map][K-mim]、[revision][K-revision]、[dump][K-netlink] | pin/对象/内容不能合成一项；kernel revision 只约束相应操作；跨 dump 不构成一致快照 |

上述源码提供设计 oracle，不作为 Loimi 差分通过记录。特别是 F-R04/R05/R07/R12 的风险改进是**有意不同的实现合同**，须在对应 leaf 记录兼容差异，不能称为等义迁移后不再测试。

## 2. 资源记录与写入权（D）

### 2.1 先区分位置、对象、存在期

资源协调管理实际可冲突的设施及位置；各网络 module 决定地址/规则/NAT/回程的业务含义。`ResourceLocator` 用于发现对象或请求一个空位置；`ResourceIdentity` 标识一次真实存在；`ClaimId` 标识获准的一份权利。三者不可相互替代。

| 记录 | 最小字段与含义 | 不成立的推断 |
| --- | --- | --- |
| `ResourceLocator` | 实际执行 scope、resource kind、kind-specific key；命名空间与父对象先解析为身份。逻辑 space/name 可作为查找输入 | 同名 = 同对象；不同 Loimi space = 不冲突 |
| `ResourceIdentity` | `host_boot_identity`、相关 namespace/mount/cgroup 身份、对象种类、观测到的 kernel identity、`incarnation_evidence`。后者保存持有引用、创建/删除事件连续性、已验证 provenance，以及 `Proven / Ambiguous / Lost` | boot ID + kernel object ID 就永不复用；随机生成 incarnation 就证明跨重启连续 |
| `ObservedResource` | identity/locator、原始与规范化属性、ABI/artifact 证据、引用关系、当前 attachment/ordering、可观测 writer、取样时点/时钟/来源、完整性和错误 | 看不到 owner = 无 owner；dump 缺项 = 对象不存在 |
| `ResourceClaim` | claim ID、owner 的资源协调身份/存在期、被占对象或位置、权利集合、内容 writer 合同、dependency claims、claim revision、释放与重启策略 | claim 能阻止不合作的 root/BPF/netlink writer；租期到期 = 内核不再执行 |
| `ResourceContract` | geometry/ABI、读写协议、state retention、publication boundary、retirement evidence kind、容量/待退役预算、必需或声明可选、兼容 backend/fallback | 仅 geometry 匹配即可 adopt；全量 snapshots 可代替 live writer 协议 |
| `ResourceChangePlan` | target revision/digest、observed basis、expected identities/revisions、claim delta、操作依赖图、逐步补偿条件、可见性/中断约束、不可逆点、预算、报告项 | 有 plan = 已保留位置；一个 plan = 一个内核事务 |

**存在期的证据上限：** namespace FD 在持有期间约束其引用对象；其别名路径另建资源。BPF FD/link/pin 可帮助保持具体对象引用，但进程退出后重新打开前必须核验；map/prog ID、tag、pin pathname 都不能单独证明原对象与归属。普通 netlink ifindex 没有本模型可假定的通用持久出生 cookie：持续观察 RTM_NEWLINK/DELLINK 可建立本轮 incarnation，通知丢失/跨进程空窗后，同 ifindex/name/MAC 仍可能是新设备。不能证明连续性时标 `Ambiguous`，旧计划、旧 detach 和旧 writer token 不可用于新观测对象；重新发现/准备，必要时请求明确接管。

### 2.2 各类位置的精确键与冲突域

| 种类 | 请求位置与身份核验 | 冲突与释放边界 |
| --- | --- | --- |
| namespace / alias / mount | namespace handle 证据；别名以 parent mount/directory identity + basename，mount 自身另记 identity | 持有 namespace 不等于拥有整个 named-netns 目录；移除本别名不等于 namespace 已销毁 |
| netdev / link pair | namespace incarnation + ifindex + birth evidence；ifname 是可变属性；pair 需两端身份和 peer 关联 | rename 不自动换实体；delete/recreate 或不明连续性使旧计划失效；不可凭同名删 foreign link |
| classic TC / qdisc | interface identity + parent/chain/protocol/priority/handle/kind，program identity 与直接动作等属性；parent qdisc 单独记录 | 在该内核匹配规则下规范化冲突 key；同 priority 不保证同对象。borrow clsact 不授予删除其全部 filters/qdisc 的权利 |
| TCX | interface identity + attach direction/type；实际 link identity、program identity、relative anchor link 和可得链 revision | TCX 的排序不是 classic priority 语义；把网络所需先后关系译成 anchor，anchor 消失需重准备，不能默默挂 head |
| XDP | interface identity + attach mode + 当前 link/program identity；native/SKB 等共享设备约束也列入冲突集合 | 不能只按 mode 分锁而忽略跨 mode 排斥；fallback 不可先拆未知程序 |
| cgroup / socket attach | cgroup mount/object incarnation + attach type/flags/order；或持有 socket/map identity + attach type | 一个 attach 成功不代表整个 attribution/offload bundle 成功；socket FD 数值不是持久身份 |
| map / pin / map entry | map object identity；pin 以 bpffs mount/parent identity + name；entry 以 map identity + 编码后的 key | pin 与 map 分开占用，多个 pin/FD 可指同一 map。配置 entries/outer slots 与 kernel-owned live entries 分开权利 |
| rule / route / address | namespace + family + 该类全部匹配属性，含 table/priority/selector/mark+mask/nexthop 等，引用接口身份 | 系统可能允许语义相似的多项；无稳定对象 ID 时保存规范化多重集合及操作匹配条件，不能只凭 table/priority 批量删 |
| marks / table numbers / port or slot ranges | 实际作用域、用途、位 mask 或区间、值约束及被引用位置 | 重叠 mask/区间先检查用途与共享合同；相同位值不证明 self-bypass、delivery 和 outbound mark 是同语义 |
| sysctl / listener 等关联设施 | 正确 namespace/进程/系统作用域 + 精确 key 或 bind tuple/transport，原值/新值/引用者 | 恢复原 sysctl 前重验仍是本操作写入的值；不覆盖他人后来修改。socket 接纳和在途数据语义归网络/运输 owner |

### 2.3 claim、借用、接管与替换

claim 是 coordinator 内的可审计写入权，不是 kernel 对所有 actor 的锁。冲突报告须列实际 overlap、两方 owner/来源、当前/请求权利及可选解法，不使用“后写者覆盖”。本地 owner 切换用 claim revision/fencing token 拒绝旧控制任务；旧 native 代码、已提交 syscall、kernel program 不会因 token 失效自动停下，须按其合同停接/排空。

| 操作模式 | 允许动作 | 先决证据与正常结果 |
| --- | --- | --- |
| `Create` | 在确认可用位置创建，由本 owner 管理新对象；创建 parent 与借用 parent 分开 | expected-absence + 无冲突 claim；内核返回 exists 后重观察，不能改为隐式 replace |
| `Borrow` | 持有和使用已存在设施；只可做明确授予的子位置/content 操作，不取得 parent destroy 权 | 属性/用途兼容及使用许可；返回借用引用、权利范围、外部变化条件；借用 foreign clsact 不 adopt 整个 qdisc |
| `Adopt` | 同一个实际对象的控制与释放责任转给新 owner，不重建对象 | verified identity/ABI/依赖、显式 handoff 授权或受控 orphan-recovery 规则、旧 owner 已停止相关写入/清理、claim CAS。进程不在/PID 不同/manifest 存在各自都不够 |
| `Replace` | 已获权利范围内，以新对象或内容取代旧项 | expected-old + 兼容/迁移合同 + publication/retirement 条件；保留旧对象的状态/references，直到不再需要回退和旧 reader；无法热迁移返回 `NeedsColdStart` 或显式中断计划 |
| `Release` | 撤销自己的 claim，按仍持有的具体权利断开引用/清理对象 | 所有权、identity、dependent claims 与静默条件逐项重验；borrow 只释放自己的引用；释放使用权不等于内核物理销毁 |

同值共享仅在双方同意的 compatible-reader / disjoint-subresource / designated-writer 合同下成立。claim 不使用 TTL 自动接管：若旧 owner 暂停、恢复或仍有 syscall，TTL 只能触发调查。单机 coordinator 的实例排他和持久 fencing 协议须阻止两个 Loimi owner 同时活跃；这不宣称能隔离任意特权外部工具。

### 2.4 DHCP 监听、角色与冲突协调合同（D）

本节把[网络设计 §4 的 DHCP 角色](</home/vcup/projects/loimi/docs/models/network/design.md#L104-L110>)和[集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md>)提出的"单一地址分配 owner"落到资源层的精确键与可并存条件。**本节全部为 D：Loimi 尚未实现任何 DHCP 角色协调器，下述结论来自参考实现与一手规范，未在 Loimi 内验证。** 既有 F 事实的引用处均指向已存在的核查文档，不新增源码断言。

#### 2.4.1 既有事实（本节依据）

| 编号 | 事实 | 出处 |
| --- | --- | --- |
| F-D01 | Landscape 的 LAN DHCPv4 server 绑定 UDP/67、绑定配置的 LAN interface、开启 broadcast，并向 255.255.255.255:68 发广播回复；其 checkout 中无 `giaddr`/relay/proxy 实现，option 82 只是可配置 raw 选项 | [集成核查 §2.2](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L47>) |
| F-D02 | dnsmasq 的 PXE/ProxyDHCP 是**独立 UDP/4011 socket**，只在 `enable_pxe` 时创建；`--dhcp-boot` 不置位该开关 | [能力版图 §3.1](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L154>) |
| F-D03 | dnsmasq 的 ProxyDHCP 是 context 模式（`--dhcp-range=...,proxy` → `CONTEXT_PROXY`）：应答清零 `yiaddr`、只发 `dhcp-option-pxe` 选项、不创建地址租约；非 PXE 客户端无应答 | [能力版图 §3.2](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L164>) |
| F-D04 | dnsmasq 的 relay 上行先于 server 应答执行，man 明确 relay 优先、**同一接口同时做 server 与 relay 不受支持**；relay 回包按 `giaddr` 匹配，split relay 按 remote-id 还原接口并删除 agent info | [能力版图 §2.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L116>) |
| F-D05 | dnsmasq 在 `bind-interfaces` 时对 DHCP socket 启用 `SO_REUSEADDR`/`SO_REUSEPORT`；**端口 bind 成功不证明角色唯一**，同一 LAN 上两个 DHCP server 可同时产生多 OFFER | [能力版图 §2.6 与 bind 说明](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L148>) |
| F-D06 | 隔离实验：两个地址分配者共用同一 server identifier 且地址池不相交时，同一 xid 上稳定出现 NAK+ACK（20/20），客户端唯一判别依据 option 54 失效；server-id 可区分 + 池不相交的对照未复现该矛盾（8/8 单 ACK）。该结果是特定配置的模拟 harness 观察，非现场诊断，不得普遍化为“双 server 必冲突” | [能力版图 §3.9](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L446>) |
| F-D07 | 协议族与端口分离：DHCPv4 用 67/68，DHCPv6 用 547/546（relay 用 relay-message 封装，HOP_COUNT_LIMIT 32），PXE 用 4011，TFTP 用 69，DNS 用 53 | [能力版图 §2.2–2.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L46>) |
| F-D08 | iPXE 第一方文档：option 176 `no-pxedhcp` 与 ProxyDHCP 互斥，同时启用会使 iPXE 忽略 proxy 应答 | [能力版图 §3.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L208>) |
| F-D09 | dae 无 DHCP/PXE/TFTP 实现；其 tproxy UDP parser 无 67/68 专用 bypass，LAN ingress 无匹配规则时可直接 `TC_ACT_SHOT`，故 DHCP 广播可能到不了 listener | [集成核查 §3](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L53>) |
| F-D10 | 需求侧既有约束：relay 存在时同一接口不得再隐式运行 server；ProxyDHCP 只提供启动信息、不拥有租约；server/relay/proxy 的同接口角色冲突必须在 prepare 阶段拒绝或显式选择 | [requirements §DHCP](</home/vcup/projects/loimi/docs/requirements.md#L20-L33>)、[总设计 §DHCP seam](</home/vcup/projects/loimi/docs/design.md#L53-L57>) |

#### 2.4.2 角色键与资源键

DHCP 角色不是单一资源，而是**协议族 × 接口存在期 × 角色**的三元定位，再叠加广播域这一协议层耦合维度：

```text
DhcpRoleKey = (namespace identity, interface incarnation, protocol family, dhcp role)
DhcpRoleKey ⊕ broadcast-domain identity   # 协议层耦合校验用
```

- `namespace identity`：按 §2.2 的 namespace/alias 规则取句柄证据；持有 namespace 不等于拥有其中所有角色。
- `interface incarnation`：按 §2.2 的 netdev/link pair 规则取 namespace incarnation + ifindex + birth evidence。**角色 claim 绑定到该存在期**：接口删除重建后旧 claim、旧 plan、旧 cleanup 不可用于新接口，须重新 observe/prepare（同 §6 的 Stale/Drift 行）。
- `protocol family`：`DHCPv4 | DHCPv6 | RA | (每个族另有 relay 变体)`。族是互斥判断的边界，因为族决定端口、报文格式与 DUID/option 编码语义。
- `dhcp role`：`AddressService | ProxyDhcp | Relay | Client | PxeMenu | ArtifactDelivery`。`PxeMenu` 与 `ArtifactDelivery` 是 listener/交付类角色，与地址角色不是同一冲突域。

#### 2.4.3 独占与可并存条件

下表是 prepare 阶段的角色组合裁决。**除"冲突"行外，其余组合都不得被简化成"同接口只允许一个 DHCP 角色"**——合法的 server+proxy 并存是必须支持的形态。

| 同接口、同族、同一存在期的角色组合 | 裁决 | 依据与必须满足的条件 |
| --- | --- | --- |
| `AddressService` + `AddressService` | **冲突**（单一地址分配 owner） | F-D06：两个地址分配者共用 server identifier 且地址池不相交时 NAK+ACK 使客户端判据失效（server-id 可区分时未复现）。prepare 返回 `Conflict`，列出双方 owner/来源；**不得**因 socket bind 成功（F-D05）就判定已协调，也不得事后静默择一 |
| `AddressService` + `ProxyDhcp` | **可并存**（有条件） | F-D03：proxy 不分配租约、不填 `yiaddr`。条件：①proxy 声明 `allocates_lease=false`；②两角色应答分别记账并可按 server-id/来源端口区分；③proxy 只发启动信息选项，不与 server 的地址应答在同一报文内混装；④若同时启用 iPXE `no-pxedhcp`（F-D08）须显式诊断，不静默忽略 proxy 应答 |
| `Relay` + `AddressService` | **冲突** | F-D04（relay 优先、同接口 server+relay 不受支持）与 F-D10。prepare 报冲突并给出双方依据（giaddr、relay metadata、reply ingress）；不自动关闭任一方 |
| `Relay` + `ProxyDhcp`（同 client-facing 接口、同族） | **冲突**（未声明合并时） | 同一实例在同一 client-facing 接口既是转发方又是应答方，回复归属无法判定。dnsmasq 作为单进程单角色实现不提供此形态（F-D04）；Loimi 若要合并须是显式的新语义并登记，不能默认放行 |
| `Relay`(client-facing) + `AddressService`(server-facing，不同接口) | 可并存 | 职责分处不同接口存在期，键不同 |
| `AddressService`(v4) + `AddressService`(v6) | 可并存 | F-D07：族与端口不同，键不同 |
| `AddressService`(v6) + `RA`/SLAAC | 可并存 | 混合模式是既有目标；RA 回收顺序与地址分配是不同状态，分别记账 |
| `PxeMenu`(4011) + 任一 67/547 角色 | 可并存 | F-D02/F-D07：独立 socket 与端口；两类 listener 与两类交互分别记账（与[网络设计 NET-V13](</home/vcup/projects/loimi/docs/models/network/design.md#L234>)一致） |
| `Client` + `AddressService`（同接口、同族） | **冲突** | 同一链路上本机取上游地址又被本机分配地址，客户端判据不可靠；点对点链路例外须显式声明 |
| `ArtifactDelivery`(TFTP/HTTP) + 任一 DHCP 角色 | 可并存 | 交付与地址应答是不同状态机（F-D07 与 §7.1 的 writer 分工）；listener/file owner 单独记账 |

#### 2.4.4 namespace 隔离的边界

namespace 是 socket 与角色的隔离维度，**不是广播域上的冲突豁免**：两个不同 namespace 内的 DHCP server，若经同一 bridge/vlan 处在同一 L2 广播段，协议层仍会互相竞争客户端（对应 F-D06 的机制，只是 owner 身份更难发现）。因此：

- 角色 claim 以 namespace + 接口存在期为键，但**冲突裁决必须额外做广播域校验**：请求方须提供或可查得该接口的广播域标识；无法判定时返回 `Conflict`/`NeedsCoordination`，不因"不在同一 namespace"就放行。
- 反之，同一 namespace 内两个不同接口若处于不同广播域，则不构成协议层冲突；键不同，prepare 不得误报。
- 该广播域维度在 Loimi 内尚无模型支撑，属 U（§9.2）。

#### 2.4.5 socket 层与角色层分离

bind tuple（transport、地址、端口、reuse flags）是**与角色并列的独立资源**，按 §2.2 的 listener 行记录：作用域（namespace/进程/系统）+ 精确 bind tuple + 原值/新值 + 引用者。三条硬约束：

1. `SO_REUSEADDR`/`SO_REUSEPORT` 允许同端口多绑定（F-D05），因此 **bind 成功不构成角色独占证据**；角色排他由 §2.4.3 的角色键裁决，二者分别记账。
2. `--dhcp-alternate-port` 一类可改端口的选项（能力版图 §2.2）说明**端口不是角色身份**；角色键不得以端口为主键，端口只作为 listener 资源属性。
3. socket 接纳与在途数据语义归网络/运输 owner（§2.2 listener 行）；资源层只记录安装/释放与归属。

#### 2.4.6 与既有资源合同的衔接

- 角色 claim 复用 §2.3 的 `Create/Borrow/Adopt/Replace/Release` 语义：Loimi 自建角色用 `Create`；与外部 daemon（如 dnsmasq）同接口分工属 `Borrow` 关系并附使用许可与外部变化条件；跨进程接管同族角色须 `Adopt`（需显式 handoff 授权或受控 orphan-recovery），不能因名字相同就认领。
- 角色的发布与退役同样受 §7 约束：地址角色的"发布"是应答已开始产生租约，启动角色的"发布"是 4011/启动资料 listener 可应答；两者分别记 `Applied`，不互相推定。
- 角色相关的 IP 依赖（relay 的 giaddr 所在接口地址、server-facing 地址、option 82 归属）按 §2.2 的 rule/route/address 行单独占位，角色 claim 变化时这些依赖随之失效。
- 角色裁决是 prepare 阶段的纯规划结果（§3.2）；实际 socket 安装与网包处理仍由 §4 journal 的逐步合同执行。

## 3. Interface 与结果类型（D）

以下为语义签名，不冻结 Rust 名称或序列化格式：

```text
observe(scope, required_classes) -> ObservationReport
prepare(target, observation, expected_claim_revisions, change_policy) -> PrepareResult
reconcile(plan, operation_key) -> OperationReport
operation_status(operation_key) -> OperationReport | UnknownOperation
```

### 3.1 observe：没有一致快照时不伪造一致快照

`ObservationReport` 包含本次 token、各来源水位/时点、已验证 scope/对象、observed dependencies、冲突候选与 `CompleteFor(required_classes) / Partial / Unavailable`。`Absent` 只用于成功查询覆盖的精确位置；权限错误、失败的 dump、`DUMP_INTR`、丢事件后的旧缓存均为 Unknown。完整性只描述相应观察范围，不承诺多个 netlink/BPF/fs dump 同时发生；reconcile 仍逐操作重验。中断 dump 可按预算重取，超过预算返回 Partial，而非补一个全空快照。

### 3.2 prepare：纯规划，不等于内核预安装

prepare 不更改内核、不把活动 map 清零、不 detach，也不提前保留 claim。资源预算和当前冲突是本次估算；reconcile 开始时原子检查本 coordinator 的 claim revision 并取得该计划所需权利，失败不执行资源动作。大批计划可分成显式独立子计划，不能假装部分 claim 已取到就是整个计划成功。

`PrepareResult` 为：

- `Ready(plan)`：列明每步身份/预期状态、effect/verifier/预算前提、依赖、readback 和补偿；候选 program/map 的 load/create 是后续 reconcile 的有副作用步骤，不藏在 prepare 中。
- `NoChange(checked_target, observation_basis)`：目标的资源层条件已经满足，不等于端到端业务已健康。
- `Conflict(details)` / `StaleBasis(expected, actual)`：指出具体 claim、对象或观察缺口；没有自动改 foreign 对象。
- `Busy(retaining_claims, unmet_retirement_conditions)`：例如两个 slots 均不可复用或 pending operation 尚有未知结果；等待条件可观察，不建议盲重试。
- `NeedsColdStart(affected_state, continuity_loss, recovery_requirements)`：容量/ABI/边界变化不能满足热更新合同；不是自动执行冷切换的许可。
- `Unsupported(requirement, evidence)` / `InvalidTarget(errors)`：必需 feature 或合同不成立。可选能力必须由调用者预先声明可降级及替代路径，不能现场把失败步骤改为 optional。

### 3.3 expected revision 到底比较什么

计划分别带 `expected_claim_revision`、资源 `expected_identity + expected_properties`、可用的 `kernel_revision/expected_old_handle`、网络目标 revision。没有统一 revision，也不能以各数值相等推导一致。

| guard 等级 | 实际能保证的事 | 不能保证的事 |
| --- | --- | --- |
| coordinator CAS | 所有参与本协调器的 claim/owner 更新按 revision 序列化；固定顺序取 claim，冲突立即返回 | 不序列化外部 root，也不排除 NAT/timer writer |
| kernel conditional operation | 只在该具体 API 确实核验 expected-old/revision 的范围阻止错对象变更；F-R15 的 mprog guard、F-R04 的 native XDP old FD 是具体依据 | 不是所有 TCX/link 更新都自动带 expected revision；更不是任意 map entry 的 compare-and-swap |
| query → mutate → query | cooperative-exclusive 环境中发现 drift、核实后态；保存 TOCTOU 窗口及 guard 强度 | 两次查询之间可被外部改，不能宣称消除 ABA 或无损回滚；classic/rule/route/sysctl 不伪造全局 CAS |
| ambiguous / guard 不足 | 返回 `NeedsCoordination`/`Conflict`，或按已授权的维护窗口执行有中断计划 | 不能以短暂锁本进程或刚做过 query 为理由强拆 foreign 资源 |

资源后端应报告它实际支持的 guard。平台没有足够身份/条件操作时，要么取得覆盖该写者集合的合作排他，要么拒绝危险热变更；未执行的保证仍是 U。检测到外部 drift 后也不能无条件“恢复 old”，否则会覆盖外部的新意图。

### 3.4 reconcile 的返回不是一个 bool

`OperationReport` 至少含 operation key、目标 digest/revision、plan digest、claim changes、每步状态/identity/guard/前后证据、可见性边界是否越过、当前服务影响、warnings、仍保留的资源、恢复/重试前提、report revision。

顶层区分 `Applied`、`AppliedWithDeclaredDegradation`、`RejectedBeforeEffects`、`FailedCompensated`、`PartialNeedsRecovery`、`PendingObservation`、`CancelledBeforeEffects` 与 `CancelledWithEffects`。`Applied` 只表示声明的资源后置条件经核验，不代替流量通过、accounting 命中或业务成功；正常发布完成但旧代待退休可报告 Applied + retained 集合，不假报全回收。可选 observer 留有未知 attachment/cleanup 时必须另有 unresolved recovery 状态，不能用“observer optional”隐藏悬挂对象。

operation key 的作用域为 coordinator 安装身份 + 调用者 namespace + 去重键；同 key 同 target/plan digest 查询已有结果，同 key 不同 payload 返回冲突。重启后可查询持久结果；超出保留期返回 `UnknownOperation`，绝不解释成未执行。管理的接收/持久化/应用 revision 与资源操作结果显式关联，但不是一个总状态。

## 4. Journal 与逐操作执行合同（D）

每一步记 `operation_id/step_id`、依赖、操作种类、目标身份/位置、expected claims/guard/前态、请求 digest、允许效果、readback predicate、补偿前提、受影响 admission、返回值/errno/ACK 信息、实测后态及未决项。**副作用前持久化 Intent，执行后持久化 Result；Result 未能落盘时保留 unknown outcome。** journal 的存储/校验/同步保证与 budget 属实施项，不能借用应用插件的业务数据库作为隐式资源日志。

状态为 `Planned → IntentDurable → Issued → EffectObserved / NoEffectProven / EffectUnknown → Compensated / Retained / Finalized`。`Compensated` 也需核验补偿后态。跨进程 crash 可能发生在任意相邻状态之间，不能声称 exactly-once syscall；本合同是按身份与前提去重、重新观察并继续的可恢复执行。

| 操作 | 执行前必须核验 | 执行/readback 与失败处理 |
| --- | --- | --- |
| Create namespace/link/alias | parent identity、精确 absent、创建/命名权、scope 无歧义 | 创建后记录新 identity/关联；alias/mount/link 是独立步骤。失败只清本次已证创建对象，不删同名旧对象；namespace 恢复错误与 callback 错误分别保存 |
| Create/load map、pin | Rust artifact provenance、type/key/value/flags/capacity/inner schema、授权 pin parent、预算 | 先建独立候选 map 再 pin/readback；pin 失败不改旧 pin。crash 在 create 与记 identity 间时，发现同名候选仍需 provenance 证据，不批量扫删“像本项目”的对象 |
| Load program | artifact/schema/target features/license、绑定的确切 map identities、helper/attach type | 保存 verifier/load 错误及 program/map 引用图；load 成功且未 attach 不叫流量已切换；候选 cleanup 只释放自己的引用 |
| Populate config/tail-call graph | 候选配置 storage 不被旧 reader 使用、writer token、每项 schema/范围 | 先填完整 successor/config，再暴露可达 root/selector；多个 updates 的失败逐步记录。无法独立 staging 的 live chain 必须声明中断或可接受暂态，不沿用 F-R05 当无缝切换 |
| Attach/update TCX/XDP/cgroup | interface/cgroup identity、claim、program/maps ready、backend order、实际可用 guard | 尽量 conditional expected-old；readback 包括具体 program/link/order，不只“有 BPF”。partial bundle 不可报告全路径 ready；回退仅在声明且未破坏 owner/语义的分支 |
| Add/replace classic/rule/route | 精确 normalized match、多重集合、parent/引用身份、写者合作或维护窗口 | ACK/read 错标 EffectUnknown；重观察并分类 expected-after / expected-before / foreign-or-ambiguous。先确认再重放或补偿，不能按 handle/table 扩大删除集合 |
| Publish selector/entry/root | 所有依赖 ready，expected publisher claim，旧位置未被复用，网络 owner 的 visibility 合同 | 记录唯一发布步骤及读回；仅对该操作实际原子范围作承诺。普通 map `BPF_ANY` 不提供跨 writer 的 expected-value CAS；控制 publisher 单写及 kernel reader 协议另验 |
| Transfer writer/cleanup owner | old owner token 当前有效，新 owner 接受，旧控制任务 stop/drain 已确认 | 先保留两方必需引用、封闭旧 writer，再 CAS ownership，最后开新 writer；crash 中间态可恢复。失去 ownership 的旧 cleanup 立即停止，不顺手回滚新资源 |
| Restore sysctl / remove pin / detach / delete | 仍是本 step 的 expected identity/value，未被 adopter 接管，无阻塞 dependent claim，所需静默证据齐全 | 精确撤销本操作持有的引用/效果；query 不可用返回 unresolved。unlink 与 FD close 仅记释放这些引用，不宣称物理对象即时消失 |

持久日志不可写、预算不足或 coordinator ownership 不确定时停止新副作用；已生效对象仍需保持并报告。journal 是意图与证据索引，不是内核事实源；manifest 可验证兼容/归属线索，但不能覆盖最新 readback。诊断记录可关联目标网络 revision，不保存账号/HTTP 请求作为资源恢复前提。

## 5. 正常流程：安装、热切换、程序更新、重启恢复（D）

### 5.1 冷启动安装

1. 网络 owner 编译目标及依赖：namespace/link、地址/route/rule、mark 分配、maps/programs、ordered hooks、listener readiness。输入包含双栈各自必需性与允许的回退；资源层不自行把 IPv6 失败改为成功。
2. observe 真实 scope、foreign attachments、残留 pins 和 journal；先完成未决操作分类。prepare 得到 Ready 后，reconcile CAS 取得本计划 claims、记 Intent。
3. 创建专属 namespace/link；借用兼容 parent qdisc 或创建自有 parent。准备 map ABI/inner template、载入 Rust programs、完整填 config 和 tail-call targets。失败仍未到入口可达点时，保留原网络；独立候选按 journal 清理。
4. 在网络 owner 指定的可见性边界激活 hooks/routes/listener。多个接口/方向没有通用“一次 attach 全部提交”：可选方案是已验证的 admission gate、预备图后切入口，或显式维护窗口；没有合法方案则 prepare 拒绝相应不中断承诺。
5. readback 确认对象身份、所有 required attach 及引用关系，返回 Applied 和具体安装结果。网络 owner 再以真实流量/监听就绪等证据发布网络可用性。cgroup/socket attribution 及 optional observer 各自有状态，不用一个 healthy 布尔遮盖缺失。

### 5.2 只换网络规则/投影的热更新

1. 输入网络目标 revision N+1、当前安装引用、要求保留的 live NAT/connstate。observe 确认旧 selector/claim；确认候选 slot 未被 active、rollback 或 retiring readers 使用，否则 Busy。
2. reconcile 在候选 storage 填完整规则与网络侧名称路由投影；DNS 贡献的有效性/视图映射归 DNS 与网络消费者，不由资源层重解业务。所有发布所需 map entries 与 writer 条件满足后才准许 selector 步骤。
3. 同一 publisher claim 下，执行并验证具体 selector/root publication；记录网络 N 与 N+1 到 storage identity 的映射。新 admission 使用 N+1，已有流保留其网络合同要求的旧引用；资源结果不替 DNS 返回“解析成功”。
4. 将旧 storage 标 RetainedForReaders/Rollback。网络停止旧 admission、停止旧 projection writers，满足 §7 的实际 kernel reader 条件后再关闭 rollback 并清理。两个 storage 均占用时拒绝第三次更新，不覆盖旧 slot，也不无界分配。

### 5.3 更换 program 但保留 live state

1. 输入新 Rust artifact、ABI兼容证据、旧 maps 与各 writer/cleanup owner。geometry 一致不弥补字段语义不兼容；ABI revision 变化须有显式兼容证据，不能仅凭号码相同或不同裁决。含 timer 的 live value 不做原始字节复制。
2. 候选 program 绑定**同一组已验证 map identities**，建立新的不活动 graph/所需 hooks，明确跨新旧 program 的 state 写协议。允许同一 live map 同时被两版本程序读写，必须是显式验证过的共享 ABI/并发合同，而非仅两边可 load。
3. 按计划 conditional hook flip / ordered attach；每步 readback。进行用户态维护 writer/cleanup ownership handoff，再公开相应网络目标结果。map capacity 改变若不能保持现有流则 NeedsColdStart，不能以 silently resize 通过。
4. program/hook 切换与用户态接纳各自可能失败。恢复时先确认合法 owner，再恢复可回退 hooks/selector，保留未知效果的必要 maps/programs；只有旧依赖仍完整且恢复已核验才报告 FailedCompensated。旧 program/map 按 kernel 引用合同退役，不按旧用户态 runtime 析构时机清表。

### 5.4 同一 boot 内进程重启后的正常恢复

1. 新 coordinator 取得本安装实例的排他执行资格；旧进程是否退出、持久 fencing/journal 与当前 boot 都核验。跨 boot 旧 kernel IDs/单调时间失效，进入重建路径；不能把“服务重启”与“机器重启”混为一类。
2. observe 与 journal 对账：已证同一对象且 ABI/归属兼容、无仍活旧 writer 的 orphan 可按明确恢复策略 Adopt；foreign 或存在期不明者保留并报 Conflict；已不存在且依赖允许重建者 Create。没有 journal 不能自动认领所有 Loimi 命名前缀对象。
3. 对 IntentDurable/Issued 但无终态的步骤重观察：后态已成立则补记 EffectObserved；前态可确认且重复安全则继续；不符或不明则 PendingObservation/PartialNeedsRecovery，不先盲重放 delete/replace。
4. 重建用户态控制 handles/leases/维护 writer，核验实际 program/map/route/hook graph，再报告目标资源层已恢复。存留 kernel map 不证明连接端到端恢复：丢失的 userspace socket、队列、协议工作或不能还原的 expiry 由其 owner 分别恢复/结束。
5. 如果只剩旧物理资源而目标已取消，先确认不被其他消费者借用/接管，按逆依赖和 retirement 合同释放。释放失败保留具体清单，下次从相应步骤继续，不用全局 clean-start 消去恢复证据。

## 6. 生命周期与失败结果（D）

资源对象、claim 与计划分别有状态；`Retained` 对象可以被活动流使用，而新计划已经 Applied。以下是操作状态转换，不建立新的全局网络代。

| 当前条件/事件 | 允许转移与结果 | 必须保留/禁止动作 |
| --- | --- | --- |
| 已观察 → prepare，无变化 | NoChange，带 basis | 不声称资源永不漂移 |
| Ready，claim/identity 已变 | RejectedBeforeEffects + Stale/Conflict | 不执行该 stale plan 的第一个副作用；若别的步骤已做则不是 BeforeEffects |
| 候选 load/填表失败，入口未公开 | 能核验释放则 FailedCompensated，否则 PartialNeedsRecovery | 不损伤旧可达 graph；保留 verifier/ABI/预算失败原因 |
| mandatory hook 第 k 步失败 | 已做步骤逐项补偿或保留，结果按实际后态 | optional observer 不替代 mandatory hook；不能用总 error 丢失前 k−1 步 |
| ACK/close/readback 失败 | EffectUnknown → PendingObservation 或 PartialNeedsRecovery | 不把失败解释成未做，不重复 close 已复用的整数 FD；只操作仍持有的类型化对象引用 |
| 发布已生效，adoption/接纳失败 | 条件成立才回退；否则保留 graph 并进入恢复 | 有旧配置快照不等于旧数据/owner仍可用 |
| 旧代仍 reader/flow/callback 可达 | Retained + retirement blockers；达到预算 Busy | 不因过固定时长、用户态 lease=0、slot 非 active 就覆盖 |
| cleanup 中已过不可逆点 | 只能继续完成或执行新恢复计划；逐资源报告 | 清掉部分旧规则后不能再发布旧 selector；取消不能重开已关闭 rollback |
| 外部改了同位置资源 | Drift/Conflict；受影响计划暂停、重新观察 | 旧 Drop/cleanup 不删除新对象，不恢复覆盖外部状态 |
| named-netns 目录恢复会影响 scope 外名字 | NeedsCoordination，输出错误签名、影响范围、可选专属目录/人工恢复方案 | 不自动执行覆盖共享目录/删除其他工具 link；此分支未完成前不报 D-NS-01 全通过 |
| 请求取消/超时 | 未生效可 CancelledBeforeEffects；否则 CancelledWithEffects + 继续观测/恢复责任 | 取消不是 syscall、native code、kernel task 已退出证明 |
| journal 损坏、权限不足、观察不全 | 保持已知资源，报告 Unavailable/Unknown 并暂停危险变更 | 空 observation/空 manifest 不等于一切不存在或可以删 |

默认不以用户态 Drop 隐藏 destructive cleanup。唯一持有的 FD 等局部引用可 RAII 释放，但会影响 link attachment 的析构必须遵守安装/retention 记录；可失败、需核验或跨 owner 的清理由显式操作驱动。进程 crash 后 OS 释放哪些引用也逐类区分，不能假定等同于正常 shutdown。

## 7. 写者协议、发布与真正的退役（D）

### 7.1 控制写入不代理每个 packet

| 内容/设施 | 指定 writer 与并发边界 | 与替换/恢复的关系 |
| --- | --- | --- |
| links、pins、qdisc、namespace、rules/routes | coordinator 执行资源操作；领域提交期望效果，外部修改视为 drift | 对象级 claim/前提核验；每操作 guard 见 §3.3，不增加全局数据面 mutex |
| immutable 规则/dispatch/outer entry/selector | 网络 compiler/投影 owner 产出内容，指定控制 publisher 持 token 执行；可由协调器授权的批量 map writer 操作 | staging 内容准备全后发布；writer 读写范围、slot identity 与 rev 明确，旧 token 不写新 slot；published immutable 内容不得原地偷偷修改 |
| 网络名称路由投影的运行期更新 | 网络消费者按已声明 slot/entry writer 协议更新；DNS producer 不直接占 kernel map | 更新、撤销、retire 锁序及 version 检查属于网络 owner，资源协调约束实际 map/entry 生命周期；非每条 DNS answer 调用全局 reconcile |
| NAT/conntrack/port queue/timer/counters | 数据面 program、timer callback 及明确的维护 writer；以 key/generation、原子操作或专用协议协调 | 控制 mutex 不排除 kernel writer。控制端不得随意清表/整 value 覆盖；控制更新 static NAT 与 live dynamic state 的相遇规则由网络合同定义 |
| socket/offload registry、psock、accounting | 网络连接 owner 与相应 BPF writer，cleanup owner 唯一；资源协调管理 map/link及其引用 | 禁新流 offload 与在途关闭分开；按已知/未知 byte progress 和引用状态决定合法 handoff、隔离或结束，不默认无损 relay |

跨 claim 的控制操作按确定顺序取得执行权；持锁期间不等待需要同一锁回调的 drain。先请求停止新工作，再在可推进的执行路径等待 writer/消费者确认，最后复验并释放。需要由 network 接口提供的 drain/progress evidence 是具名依赖，不把全部流表或应用会话搬进资源模型。

### 7.2 retirement evidence 是对象类别合同，不是一个计时器

每个待退役对象记录所有可达路径、禁止新引用的动作、仍活使用者、所需证据、证据来源/目标内核、rollback 需求、预算与下一动作。

| 对象/风险 | 退役前所需证据 | 单独不足的“证据” |
| --- | --- | --- |
| 用户态 handles / 扩展调用 | 实际使用者完成/释放，后台任务合作退出；仅对这些引用有效 | Arc=0 不能说明 kernel 程序、timer 或已提交 I/O 已静默 |
| program/link/tail-call graph | 后续入口不再取得旧 graph；仍能由旧 invocation tail-call 的依赖保持有效；按目标 kernel 对 program/link/PROG_ARRAY 引用的释放保证处理 | detach ACK/FD close 不证明所有旧 invocation 已返回；切 root 不证明旧 downstream map 可清 |
| map-in-map inner | outer slot 不再发布旧 inner；kernel 对取到旧 inner 的 reader 的生命周期保证；旧 program/FD/pin/其他 outer refs 逐项处理 | 删除 outer entry 或 unlink pin 不等于对象内容可立刻重写；模板 inner 和运行 inner 不能混算 |
| 重复使用 slot / arena half | 不再有会读取该 storage incarnation 的旧 reader，或采用经证的 immutable object 引用替换协议避免破坏内容 | 两槽轮换、2ms 等待、userspace drain；object 内存未释放也不代表改写内容安全 |
| NAT timer / live state | 旧流及 callback 的专用结束/取消协议、generation guard、kernel 对 timer/map/program 引用的真实保证 | 用户态任意清 timer bytes、raw clone、停止新 admission、持久化数值 snapshot |
| socket/offload | 新注册关闭、在途操作/排队 byte progress 明确、连接 owner 完成合法切换/终止、shared link 最后使用者退出 | accounting attach 成功、用户态连接计数归零、关闭一方 runtime |

本轮没有证明上述全部 kernel 保证。若使用 kernel 已有 RCU/refcount 来管理对象释放，也不能把它外推为任意应用层 slot 内容重用安全。采用 immutable per-install map/graph + 保留引用是可研究方案，仍需证明旧 reader 到完整依赖图的可达性及 memory ordering；不能仅说“用 map-in-map 就原子”。预算有名字而非虚构默认数值：`max_retained_installations / max_retained_kernel_bytes / max_recovery_operations / observation_retry_budget / approved_disruption_budget`。预算耗尽阻止更多发布并报告具体 blocker；受控冷切换不算已通过承诺热更新的 gate。

## 8. 可观察测试向量（D，全部未执行）

R-V* 是本文新增的资源测试提案，不替换[原能力 ID](</home/vcup/projects/loimi/docs/capability-matrix.md>)或 [G0–G6](</home/vcup/projects/loimi/docs/research/rust-dataplane.md#7-下一阶段-gates本轮全部未执行>)。每个向量同时记录 mock/fault-injection interface 结果与目标 kernel 实测结果；前者不能冒充后者。观测最少包括 before/after 身份与 graph、journal steps、claims、真实 traffic/计数（适用时）、保留引用、未决原因；测试环境须与外部工具资源隔离。

| 向量：输入 / 注入点 | 可观察预期输出 | 原 ID / gate |
| --- | --- | --- |
| R-V01 冷启动：空专属 scope，foreign clsact 已有无冲突 filter；全部 mandatory 能力可用 | 借用 parent、保留 foreign filter；map→program→内容→入口按依赖执行；readback 得 Applied；端到端双栈流另验，不因资源 Applied 跳过 | L-BPF-01、D-HOOK-01、D-NS-01；G1–G3 |
| R-V02 旧计划指向 ifindex=7/存在期 A；删除重建后 ifindex=7、同名甚至同 MAC，存在期 B 或连续性未知；旧 cleanup 到达 | StaleIdentity/Ambiguous，针对旧计划 detach/delete 次数为零，新对象不变；重新 observe/prepare 才能申请新 claim | L-BPF-01、D-CAP-01、D-HOOK-01；G4 |
| R-V03 prepare 后外部更换 XDP program/TCX anchor；或经典 TC 在 query 后被外部改 | 有有效 kernel guard 的步骤返回条件不匹配；无充分 guard 的协作外场景不声称原子安全，暂停并报告 drift/NeedsCoordination；不 blind detach、不改挂 head、不用 old rollback 覆盖新外部状态 | L-BPF-01、D-HOOK-01；G2、G4 |
| R-V04 两 slot：A 旧流/kernel reader 尚可达，B 当前 active；第三次规则更新 | Busy，返回 blocker/预算；A 内容/identity 未变；用户态 lease 清零但 kernel 静默证据缺失仍 Busy；满足真实退休条件后才可复用为新 incarnation | D-RELOAD-01、D-DNS-03；G4 |
| R-V05 pin geometry 相同，schema semantics/inner template 不同或不可观测；含 timer live map 请求 resize | 不以大小通过 ABI/adopt；Ready side-by-side 仅在迁移/流存活合同成立时，其他返回 NeedsColdStart/Unsupported；旧 pin/state 不被 prepare 删除或 raw-copy | L-BPF-01、D-MARK-01、D-RELOAD-01；G1、G4 |
| R-V06 mandatory TC bundle 第2次 replace ACK 丢失，内核已应用；恢复第1步又失败 | journal 留 EffectUnknown/已证后态及 partial 集合；readback 后重试有前提的补偿；未恢复不报 FailedCompensated，不丢 before；新/旧/foreign hooks 逐项可查 | D-HOOK-01、D-RELOAD-01；G4 |
| R-V07 最后一条发布 syscall 已生效，写 Result 前进程崩溃；同 key 重试/重启查询 | 从 Intent + live readback 认定已生效并补记，不重复不可逆动作；同 key 不同 digest Conflict；权限不足导致读不出时保持 PendingObservation，不能报未执行 | L-BPF-01、D-RELOAD-01；G4 |
| R-V08 native XDP 不支持，但 unknown SKB 程序在位；另测 TCX permission/operational error | 不拆 unknown SKB；TCX 只有允许的不支持分支才转 classic，权限/操作错误不被隐藏；报告具体需要协作/不可用能力，不将 fallback 计原 backend 通过 | L-BPF-01、D-HOOK-01；G2、G4 |
| R-V09 namespace stale signature 为 EINVAL/EINVAL/EBUSY 且目录有其他工具 namespace；反例为不匹配 errno 组合 | scope 外 cover 操作次数为零；报告真实分步 errno、影响及专属路径/人工协作选项；非签名错误不触发同恢复。其他 namespace 仍可见 | D-NS-01；G4 |
| R-V10 NAT timer 的旧 generation g 清理晚于端口复用 g+1；同时控制更新/queue 满 | 旧清理不能释放 g+1；queue 重试/预算与流失败可观测；运行 writer 不被伪装为 coordinator 锁保护；不出现端口 ABA、静默映射丢失 | L-NAT-01、D-MARK-01；G3、G4 |
| R-V11 offload 启用/accounting 不能证实命中，已有半关闭/排队 byte progress 未知的连接 | 禁止新流使用不安全 offload；在途保留必需引用并按连接合同隔离/结束或合法切换；报告未知进度，不声明无损 relay；普通转发与 optional status 分报 | D-OFFLOAD-01、D-OBS-01；G5 |
| R-V12 连续两次 observe：dump 被 DUMP_INTR 打断/权限失败，foreign pin 恰好没出现在结果；跨 boot journal 仍有旧 ID | Partial/Unknown，不把缺项当 absent，不删 foreign pin；跨 boot 不能 adopt 旧 ID；重观察完成后按身份/ABI恢复而非按旧 numeric ID 重放 | L-BPF-01、D-NS-01、D-RELOAD-01；G4 |
| R-V13 旧 owner 发起异步 cleanup，新 owner 成功 adoption 后 cleanup 才执行；另测 ownership restore 失败 | 旧 claim revision 拒绝清理；不拆新 owner hooks/maps；rollback 恢复 owner 失败时停止后续破坏性步骤，PartialNeedsRecovery 保留引用 | D-RELOAD-01、D-HOOK-01；G4 |
| R-V14 更新 tail-call chain，每次 map write 前后分别注入失败/流量；原链仍在用 | 候选图未完成时无 root publication；使用 live relink 的备选必须显式记录暂态和中断，不报全链原子；失败 readback 能定位缺哪个 family/stage；IPv4 改动不误删 IPv6 | L-BPF-01、L-NAT-01、D-HOOK-01；G3、G4 |
| R-V15 同接口同族配置 `AddressService` + `ProxyDhcp`（合法并存形态） | prepare **不报冲突**；两角色 claim 分别成立，proxy 记录 `allocates_lease=false`；proxy 应答 `yiaddr` 为零且不产生租约记录，server 应答含 `yiaddr` 与租约；两应答按 server-id/来源端口可区分并分别记账；启动资料引用与地址租约不互相回写 | L-LAN-02、L-LAN-03；G4 |
| R-V16 同接口同族两个 `AddressService`（Loimi 自身双实例，且外部 daemon 以 `SO_REUSEPORT` 同端口共存） | prepare 返回 `Conflict` 并列出双方 owner/来源/server identifier；**不以 bind 成功或"看起来只有一个 socket"判定已协调**；共用 server-id 且池不相交这一特定配置下的 NAK+ACK 矛盾风险被显式提示；不静默择一、不自动停用任一方 | L-LAN-02、L-LAN-03；G4 |
| R-V17 同接口 `Relay` + `AddressService`，以及同 client-facing 接口 `Relay` + `ProxyDhcp` | 两类组合均返回 `Conflict`，报告中给出 relay 侧的 giaddr/relay metadata/reply ingress 依据与 server 侧依据；不自动降级任一方为对方角色；split relay（client-facing 与 server-facing 不同接口）不被误报 | L-LAN-03；G4 |
| R-V18 角色键的接口存在期边界：接口删除后以同一 ifindex/同名重建，旧 `AddressService`/`Relay` claim 与旧 cleanup 到达 | 旧计划被标 `StaleIdentity`/`Ambiguous`，旧角色 claim 不套用到新接口；针对旧存在的 detach/delete/释放次数为零；重新 observe/prepare 后才可申请新角色；不同存在期上的同族角色不被判为"同一 owner 的重复配置" | L-LAN-02、L-LAN-03；G4 |
| R-V19 namespace 隔离与广播域：两个不同 netns 内的 DHCP server 处于同一 L2 段（对照：不同广播域） | 同一广播域场景返回 `Conflict`/`NeedsCoordination` 并说明"namespace 不同不构成豁免"；不同广播域场景不误报冲突；无法判定广播域时不默认放行 | L-LAN-02；G4 |
| R-V20 协议族与 listener 分离：同接口同时配置 v4 `AddressService`、v6 `AddressService`、RA/SLAAC、4011 `PxeMenu`、TFTP/HTTP 交付 | 各角色/各 listener 按族与 bind tuple 分别记 claim 与 release；回收 RA 只撤销 RA 相关项，不影响 v6 地址角色或 4011 listener；端口改动（alternate-port 类）后角色身份不变，仅 listener 属性更新 | L-LAN-02、L-LAN-04、L-IP6-01；G4 |

R-V10 的 `L-NAT-01` 对应[能力矩阵的 IPv4 NAT](</home/vcup/projects/loimi/docs/capability-matrix.md>)；不把资源向量当 NAT 语义全集。R-V09 的更安全恢复分支是待实现/验证的差异，不允许据“拒绝危险操作”就宣称 D-NS-01 的恢复能力已完成。所有向量在固定预算和拓扑下还需纳入 G6 评估配置时延、吞吐及观测开销。

R-V15–R-V20 是 §2.4 DHCP 角色合同的配套向量，**同样全部未执行**：Loimi 侧尚无角色协调器实现，也未在真实网段上验证过同接口 server+proxy 并存、双地址分配者共用 server-id 时的 NAK+ACK 表现、或跨 namespace 广播域冲突。R-V15 的预期（server+proxy 并存为合法形态）来自 F-D03/F-D06 的既有核查结论，但具体报文级行为仍需在隔离环境中实测；R-V16 引用的 NAK+ACK 现象是模拟 harness 结果（20/20），不得写成现场诊断。这些向量不替代[网络设计 NET-V11/V13/V17/V18](</home/vcup/projects/loimi/docs/models/network/design.md#L232-L240>)与[验收 §4.2 的 B-05/B-07](</home/vcup/projects/loimi/docs/acceptance.md#L133-L136>)，而是把它们要求的“角色冲突在 prepare 阶段显式裁决”落到资源层的可观察输出上。

## 9. Module 深度、上游分工与未闭合项

### 9.1 深模块边界（D）

- **Module**：资源协调隐藏身份发现、冲突裁决、backend ordering、journal、局部补偿与重启对账。**Interface** 只接受具名资源目标/合同并返回上述可检查结果；不让每个网络 module 各自维护“已 attach”布尔与 Drop 清理。
- **Implementation**：按真实操作面实现 BPF object/link/map、netlink、namespace/mount 等后端；不是为每个 syscall 建一层空 trait。**Seam** 位于可观察内核副作用和持久日志边界，故可注入“已生效但 ACK 错”“Result 未落盘”等故障；**Adapter** 把网络目标转换为资源需求，不解释 DNS、TLS、协议或账号。
- **Depth / Leverage / Locality**：三个主要操作容纳必要恢复复杂度，复用于网关与代理；身份/ABA、optional/error、foreign 保护的修复集中在资源模块。map 内容语义/packet fast path 与网络协议内聚，不因“统一协调”进入集中逐包调度。纯计算 helper 无需虚构 adapter。

### 9.2 待闭合清单（U）

| U 项 | 必须取得的证据 / 决策 | 归属与已有 gate |
| --- | --- | --- |
| 目标 kernel/driver/arch 的 identity 与条件操作 | TCX chain revision/query/attach/update、native/SKB XDP expected-old、classic/rule/route 匹配与 TOCTOU；具体 API/版本，不从版本号猜能力 | Linux/通用 Rust netlink/BPF crate；G1、G2、G4 |
| ABI 与 producer/consumer | Rust ELF/BTF/relocation producer、timer/callback/loop/map-in-map/verifier，inner template introspection；Arena 或等价普通 maps 的可行性 | 通用库缺口 upstream；rustc/LLVM/bpf-linker producer 缺口修对应工具链。现有 [Rust 路线](</home/vcup/projects/loimi/docs/research/rust-dataplane.md>)不是已选定可发布组合；G0–G3 |
| kernel quiescence | 每类 program/map/timer/tail-call/socket 的引用和执行释放保证，支持内核源码/规范与组合运行证据，不能只延时 | kernel 与通用 crate 原语，Loimi 负责语义退休依赖图；G4/G5 |
| coordinator/journal 实现 | 单机排他、旧进程 fencing、持久 Intent/Result、损坏/保留期/unknown operation、跨 boot 标识与 clock 恢复 | Loimi 资源领域；管理仅关联其操作结果；G4 |
| 网络 publication/恢复窗口 | 多 hook/family/interface 的实际可见性、无损或有中断边界、management connectivity 独立恢复路径；网络 owner 需提供可验合同 | 网络 module + 资源装配，不是全域事务；G3/G4 |
| 完整来源与性能 | Rust 原始构建 provenance、参考派生许可、全叶功能差分、内存/吞吐/更新/恢复数值预算 | G0/G3/G6；未测不称更高效，默认关 offload 不删除 G5 |
| DHCP 角色裁决的实现与广播域模型 | §2.4 的角色键/并存裁决需落地为 coordinator 逻辑；广播域标识（bridge/vlan/membership）如何在 Loimi 内表达与查询尚未建模；跨 namespace 同一 L2 段的角色冲突目前只能靠外部信息判断 | 资源领域 + 网络 module 提供接口/区域事实；L-LAN-02、L-LAN-03；G4 |

通用 crate 已有原语优先复用，缺陷形成最小上游复现/回归；不得把新资源 coordinator 写成永久私有 ELF/BTF/CO-RE loader。Loimi 保有的差异是领域 claim、写者/退休合同与可恢复安装，而不是用 Rust wrapper 装入参考 C BPF 或 Go sidecar。本文给出设计合同与测试输入，不预先宣布上述 U 已解决。

## 10. 引用索引

[L-runtime]: </home/vcup/projects/landscape/landscape-ebpf/src/runtime.rs#L1-L103>
[L-map-spec]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L205-L276>
[L-map-ensure]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L337-L383>
[L-map-cleanup]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L638-L650>
[L-dispatch]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/wan_trie/dispatcher.rs#L1-L109>
[L-tc]: </home/vcup/projects/landscape/landscape-ebpf/src/landscape.rs#L43-L85>
[L-xdp]: </home/vcup/projects/landscape/landscape-ebpf/src/xdp_attach.rs#L50-L211>
[L-chain]: </home/vcup/projects/landscape/landscape-ebpf/src/chain/stage.rs#L14-L161>
[L-timer]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/nat4_ct_timer.h#L100-L220>
[D-hook-key]: </home/vcup/projects/dae/control/tc_hook_set.go#L37-L225>
[D-hook-attach]: </home/vcup/projects/dae/control/tc_hook_set.go#L673-L794>
[D-hook-commit]: </home/vcup/projects/dae/control/tc_hook_set.go#L295-L432>
[D-hook-optional]: </home/vcup/projects/dae/control/tc_hook_set.go#L596-L670>
[D-delete]: </home/vcup/projects/dae/control/control_plane_core_routing.go#L18-L47>
[D-fresh]: </home/vcup/projects/dae/control/fresh_datapath_state.go#L17-L102>
[D-epoch-publish]: </home/vcup/projects/dae/control/routing_epoch.go#L265-L407>
[D-epoch-retire]: </home/vcup/projects/dae/control/routing_epoch.go#L423-L496>
[D-reload-busy]: </home/vcup/projects/dae/cmd/run_reload.go#L85-L120>
[D-handoff]: </home/vcup/projects/dae/cmd/run.go#L795-L839>
[D-rollback]: </home/vcup/projects/dae/cmd/run_reload.go#L178-L227>
[D-ns]: </home/vcup/projects/dae/control/netns_utils.go#L131-L316>
[D-ns-dev]: </home/vcup/projects/dae/control/netns_utils.go#L378-L451>
[D-ns-routes]: </home/vcup/projects/dae/control/netns_utils.go#L560-L665>
[D-ns-cover]: </home/vcup/projects/dae/control/netns_utils.go#L699-L734>
[D-cgroup-offload]: </home/vcup/projects/dae/control/control_plane_core_bind.go#L300-L449>
[K-pin]: <https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/include/uapi/linux/bpf.h#L265-L279>
[K-mim]: <https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/Documentation/bpf/map_of_maps.rst#L12-L30>
[K-revision]: <https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/kernel/bpf/mprog.c#L328-L342>
[K-netlink]: <https://github.com/torvalds/linux/blob/adc218676eef25575469234709c2d87185ca223a/Documentation/userspace-api/netlink/intro.rst#L394-L397>
