# Loimi：从设计图景到完整交付

状态：路线提案，**R1 设计收束与 R2 技术探针并行推进，R2 尚未完成；v0.3.0 已交付首个 LAN 服务与控制切片（DHCPv4 / 透明 DNS 转发 / IPv4 forwarding，默认无 NAT；出网不在本版主张内），但未完成 R3**。按[已确认要求](./docs/requirements.md)，设计确认后进入技术探针与正式实施；首批探针与生产切片用于提前解除关键技术不确定性，不代表 R1 收束或完整产品已经完成。阶段状态以证据更新，不以文档篇幅、任务数量或预计日期推算进度。v0.3.0 的准确范围见[发布记录](./docs/product/v0.3.0-release-record.md)。

## 1. 目前处于什么阶段

**已经形成高细度的架构与行为合同，部分模型进入详细设计；整体设计收束尚未完成，完整产品功能仍未实现。** 工程/验证基座、三条 R2 primitive 探针、v0.1.0 只读生产切片、v0.2.0 网络写入切片与 v0.3.0 LAN 服务与控制切片已产出真实证据。局部证据不等于产品完成，见下文 R3。

| 维度 | 当前已有证据 | 尚缺什么，意味着什么 |
| --- | --- | --- |
| 产品范围 | 完整Landscape网关与dae代理、作为已确认覆盖目标的dnsmasq相关网络功能（DHCP启动/PXE/iPXE/TFTP/relay/ProxyDHCP、DNS角色）、全Rust、应用插件化、上游优先及新增 MCP/Agent 智能协作等要求已记录。**v0.3.0 已交付首个 LAN 服务与控制切片（默认无 NAT）**：在 v0.2.0 网络写入之上，新增 `loimi-core::lan` 的 DHCPv4 最小客户端接入、UDP+TCP 透明 DNS 转发、IPv4 forwarding 与持久基线、`NatBackend` 后端 seam（默认 `nat-none`，`nat-netfilter` 只是**对照实现 + 受控实验**）、只读 LAN 管理 API/CLI 与 Leptos `/lan` 视图，并以双 profile 三 VM 真实 KVM 场景证明“无地址客户端取址→经租约 resolver 解析→经网关转发（对照档改写源地址）→进程重启恢复→stop 后失效”。**主张边界按两句并列读：** ① 交付取址/解析/转发，且默认档 `nat-none`+`masquerade=false` 开箱可 `start`；② **不交付“出网”**——网关不产生 WAN 口、不向上游通告 LAN 前缀，默认档回程由**部署方**铺好（场景由 `upstream.sh` 装静态回程路由，不是产品行为），LAN 侧网关地址也由场景脚本静态安装、不归切片所有，因此**不主张“基本网络可用性”**。**默认路径仍缺源地址校验（标准审计 v2 的 P0-A，当时未实现、**已由 task-220 以条件性 `rp_filter` 实现**）**，对照面的 P0-3 两项缺口逐条登记。范围与证据见[发布记录](./docs/product/v0.3.0-release-record.md)。**仍未实现：透明代理（L-TPROXY-01）、出口选择、PPPoE/WAN 接入（L-WAN-01/02）、DHCPv6/RA、PXE/iPXE/TFTP、relay/ProxyDHCP、权威区/DNSSEC/EDNS/缓存**，因此不表示 dnsmasq 替代完成或完整参考功能已实现。dnsmasq 侧已从“部分静态核查”推进到**完整 leaf 总账（DHCP 族 76 选项/14 族、DNS 与全局/平台族 119 选项，合计 195 个具名长选项无遗漏无重复）+ 隔离 harness 合成报文实测 + 三类静态阅读发现不了的运行期缺陷**（TFTP 同进程内容串号与跨客户端泄漏、`--tftp-single-port` 成功率约 50%、未授权 AXFR 落回转发而泄漏给上游），并完成 Landscape×dae×dnsmasq 三方对账；**dnsmasq 替代功能本身仍未实现** | “全部功能”尚未穷举到配置字段、管理操作、协议分支及组合；不能按当前62个能力标题宣布覆盖完毕。实测只覆盖合成报文与合成拓扑：真实固件、真实 relay 硬件、真实二层交换、真实 NAT 规模、发行版编译配置仍为 U，不能由“已实测”外推为“参考行为已被替代” |
| 模型与责任 | 十二份内部设计及词汇，区分网络、DNS、出口、承载/协议、TLS、HTTP、应用、扩展、智能协作与支撑职责 | 局部合同深度不均；完整用例的装配、配置来源、持久化、管理体验及失效传播需合起来复核 |
| 行为合同 | 正常路径、状态、恢复、身份/版本作用域；十二份模型设计各自的“向量/预期可观察结果”小节已累计局部验收向量。v0.2.0 已为配置、接口观察、DNS、状态 API、CLI 错误及网络写入的 CAS/operation/readback 建立实现和测试；v0.3.0 为 `[lan]` 配置、租约状态机、DHCP wire 与**请求三分**（RFC 2131 §4.3.2 / Table 4，含 option 61 身份与 INIT-REBOOT 静默）、DNS 转发校验（含 `FORMERR`/`NOTIMP`/OPT 回显/TCP 流水线）、`NatBackend` 后端 seam（默认 `nat-none`，netfilter 为对照实现 + 受控实验）与 start/stop 顺序建立实现、合同测试（默认构建 **143** 项 / `nat-netfilter` 构建 **250** 项）与**六半**形式化模型（159 项契约测试、88 个 mutant、11,127,346 状态×事件对、133 条打印不变式；第五半 `config_gate` 是 B6 的绝对租约路径门禁、B7 又给它加了 plan 命名空间维度，第六半 `forwarding_owner` 是命名空间转发记录自身的认领/写入/释放协议，B9 新增 `superseded` 旧记录形态），源地址校验（审计 P0-A）另以 `source_validation`/`wan_interface` 与每命名空间一份反向路径记录落进 `[lan]` 配置与状态面 | 完整模型向量仍是待执行合同；生产切片只有具名路径的单元/合同/真实 VM 证据，没有完整 adapter 差分或生产验收。代表场景不代替所有 leaf；向量条数随展开持续变化，需按日期重数，不引用旧数字 |
| 事实与理由 | 固定源码、一手规范、F/D/U区分及交叉复核。dnsmasq 侧新增 S/W 分层：两份 leaf 总账给出每项的可追溯源码行号与「取用判据」五值（照搬语义／规范修正／显式兼容选项／新增语义／明确不支持），三方对账给出 12 行对账矩阵、冲突三档（源码证实 6／仅假说 4／需现场证据 5）、归属判定 12 项与差异登记 16 项，四份实验记录给出构建哈希、用例名与重跑次数 | 部分规范、resolved依赖和历史理由未核实；ipv4only案例已说明源码与其测试可能共享盲点。dnsmasq 的 W 只锚定单一构建（`dhcpv4pxe=123ea6d6…c60cca`）与单一内核，换编译器或 CFLAGS 即改变哈希；`full` 构建依赖宿主库、哈希可复现性弱，其 DNSSEC/conntrack 面**未在其上跑过用例**。发行版是否编译 DNSSEC/nftset/dbus/conntrack 仍未知，源码存在不等于部署可用 |
| 技术可行性 | Rust数据面、Around及协议组合的候选方案、探针和失败路线 | Rust产物/内核、ABI与卸载、协议依赖、Rust UI方案及构件许可尚未全部实证 |
| 交付与运行 | 已定义迁移、恢复、性能和诊断的原则 | 支持矩阵、量化预算、完整安装升级方案和实际部署复现仍待建立 |

这里的**62**项固定能力ID是**2026-11-27 复核**的索引快照（统计范围为[覆盖矩阵](./docs/capability-matrix.md)的固定能力ID行：L-* 31、D-* 21、A-* 8、P-* 2，合计 62；本表实施归属一节的 ID 与之一一对应），不是完成百分比。2026-11-25 曾由 56 项增至 61 项，新增 L-LAN-05（DHCP 租约持久化与恢复）、L-LAN-06（DHCP 事件与脚本钩子）、L-DNS-04（权威服务与 AXFR）、L-DNS-05（DNSSEC 验证）、L-DNS-06（EDNS 客户端元数据改写）；这 5 项此前只在既有行内以括注提及或完全无落点，与其宿主能力的验收、失败面与 owner 判据不同，故拆为固定 ID。本次按用户确认的 MCP/Agent 新目标追加 **A-ASSIST-01**；既有 61 个 ID 与其编号、含义一律未改。能力ID只在新增需求时追加，追加后须同时更新此处与本表，且不复用旧ID。模型局部验收向量的条数同样不是进度指标，且随各模型展开频繁变化：本路线图不写死该数字，需要时按十二份[模型设计索引](./GLOSSARY-MAP.md#模型内部设计)各自的“向量/预期可观察结果”小节表格数据行重新统计并注明统计日期与范围。依据见[覆盖矩阵](./docs/capability-matrix.md)、[模型设计索引](./GLOSSARY-MAP.md#模型内部设计)、[验收合同](./docs/acceptance.md)和[审计记录](./docs/documentation-audit.md)。后续leaf与向量增加属于展开工作，不能通过减少分母提高完成度。

## 2. 交付范围与推进规则

**当前交付目标是 v0.4.0 基础网关。** 以[发布验收清单](docs/product/v0.4.0-acceptance.md)为准。恢复非 modem WAN，落实 eBPF NAT 与 ownct、内建 DHCP 和动态 DNS、路由自愈、PPPoE、IPv6 与 PD、WebUI 配置诊断。旧功能分配撤销，v0.5.0 和 v0.6.0 留空。 透明转发只作过渡，交付完整 DNS 服务器。原生多 WAN 是所有接入方式共用的线路管理层，不以外部脚本重启替代。静态、DHCP、PPPoE 和将来的接入驱动复用该模型，本版不接入 modem。

默认交付单个 `loimi` 可执行文件，嵌入 WebUI 和 ownct eBPF 对象，同时保留 WebUI 独立打包。尽量减少运行时依赖，包括内核模块。彻底移除旧 netfilter 实现、构建选项、部署和测试路径，不保留回退后端。旧版对照档仅作历史记录。v0.4.0 不恢复 modem 功能。不得依赖或调用 `mmcli`、ModemManager。USB 模式切换仅由 udev 规则触发 `usb_modeswitch`。

基础验收：在干净 Linux 环境可重复安装；配置错误在启动前能定位；服务可启动并实际完成客户端取址、DNS、双向转发；重启后恢复，失败或停用时不残留本次写入，也不破坏原有网络。管理 API 在线本身不算网关可用。

v0.4.0 发布后、启动 v0.5.0 前，单独将现有 formal 代码迁移为单元测试或集成测试，采用常见术语和标准测试报告；完成覆盖核对后再开始下一版本。

最终交付包含固定参考版本的完整功能、默认关闭与可选模式、配置/CLI/UI/管理/诊断，以及新增的动态协议与应用能力。所有Loimi程序源码均为Rust，包含eBPF及UI；C/Go参考只能作为研究与隔离差分基准。第三方运行依赖、构建工具与派生代码分别审核，不用Rust包装器冒充全Rust实现。

普通设备无需CA、VLAN分离或额外agent；明文与可见元数据处理不依赖TLS终结。应用身份、账号绑定、业务记账、保存和自动化归具名插件。可信native插件不等于沙箱；各模型不共享全局Client、Session、Policy或Generation。

每条能力同时记录三种预期：正常协议服务的规范要求、显式策略的意图/效果、与参考实现的兼容差异。发现差异先查目的与假设，再选择修正、替代或有边界的配置选项；不能盲从旧测试，也不能仅加开关就消除规范冲突。通用缺口修到所属上游crate或工具链，Loimi保留领域装配与规则。

阶段通过指**交付物和退出条件均有证据**。用户要求的平台或特性若仍未验证，就保留未完成；参考本来禁用/不支持的入口则须保留准确的能力发现和错误合同。样例、局部集成版与测试安装包均为途中交付物，不能代替全部功能终点。

### 2.1 工程版本与发布合同

工程版本以 [`VERSION`](./VERSION) 为单一事实源，按 [Semantic Versioning](https://semver.org/lang/zh-CN/) 管理；变更加 [`CHANGELOG.md`](./CHANGELOG.md) 按 Keep a Changelog 记录。`tools/version.py check` 必须同时核对 VERSION、生产与 probes Cargo workspace 及其成员/lock 版本、CHANGELOG 当前发布标题，任一漂移都阻止发布。`bump` 默认同步更新 VERSION、CHANGELOG、Cargo workspace 成员与 lock 版本元数据，并在写入前校验旧版本、写入后确认新版本一致；`--no-cargo` 才仅更新 VERSION 与 CHANGELOG，但该结果不通过发布版本检查。

**`v0.x` 是工程迭代线，不是完整产品承诺线。** 0.1.0 标识首个只读生产切片；0.2.0 增加接口 desired CAS、plan/apply、operation 账本、readback/补偿/reconcile、Leptos 写界面与双 NIC 三 VM 场景；**0.3.0 增加首个 LAN 服务与控制切片（默认无 NAT）**（DHCPv4 最小客户端接入、透明 DNS 转发、IPv4 forwarding 与持久基线、`NatBackend` seam 下默认 `nat-none` 与可编入的 nftables 对照后端、只读 LAN 管理面与双 profile 三 VM 场景；**出网不在本版主张内**），同时保留工程/验证基座、三条 R2 primitive 探针与 v0.2.0 写路径。当前配置 `version=1`、API/观测 `schema_version=1` 与健康检查 `version`/`source_revision` 是这一快照的公开合同。后续 0.x 版本可以按实际工程交付调整 API、配置、数据格式与内部工具，但每次仍须准确记录变化和证据边界。探针通过、构建成功、单一切片或局部演示都不能被解释为 v1.0.0 的产品完整性；**DHCP/DNS/NAT 的最小闭环尤其不能被外推为 dnsmasq 替代、WAN 接入或透明代理已交付**。

**`v1.0.0` 是完整设计兑现版本。** 只有 R1–R6 全部退出条件及第 6 节八项最终判据同时满足，所有固定参考功能、可选/默认关闭分支、新增协议与应用承诺、管理/迁移/恢复能力都有适用真实验证，并完成发布材料与独立审查后，才能创建 `v1.0.0` annotated tag。不得用范围豁免、未实现项改名 `unsupported`、降低验证门槛或只选取代表性场景来满足主版本条件。

发布前须由 `deepseek-official/deepseek-flash` 在三个独立上下文分别复审集成与证据、WebUI 与无障碍、Rust/API 与形式化。三方对同一候选全部批准且无 blocker，方可提交批准清单，依次运行 `make review-candidate`、`make verify`、`make verify-all`、`make version-check`。在干净提交上重跑当前版本验收清单要求的 KVM 和浏览器验证、绑定产物哈希后，才可创建 `vX.Y.Z` annotated tag。见[复审记录](docs/research/v0.3.0-review-record.md)。

## 3. 阶段总览与依赖

```mermaid
flowchart TD
    R1["R1 完善整个设计图景"] --> R2["R2 技术探针与可复现工程基础（进行中，未完成）"]
    R2 --> R3["R3 网络底座与首条完整运行闭环"]
    R3 --> R4["R4 完整参考功能与管理产品"]
    R4 --> R5["R5 动态协议与应用能力完整交付"]
    R5 --> R6["R6 迁移、性能、恢复与发布验收"]
    R2 -. "探针推翻假设" .-> R1
    R3 -. "组合暴露缺口" .-> R1
    R4 -. "leaf与迁移差异" .-> R1
    R5 -. "协议与业务反例" .-> R1
    R6 -. "运行证据不足" .-> R1
```

这是**里程碑完成依赖**，不是所有工作的串行锁。R1完成全景设计并形成确认基线后，R2内核、扩展、协议依赖、Rust UI和验证环境可以并行；各分支通过自己的前置gate后可展开依赖它的实现。管理和诊断从R2/R3开始随能力建设，不留到最后补界面。协议与插件的研究和困难路径探针早做，完整高级能力的产品验收仍在完整网络基础之后。

| 路线阶段 | 对应既有设计阶段 | 主要负责人 | 交付定位 |
| --- | --- | --- | --- |
| R1 | D | Lead、各模型作者、独立评审 | 可确认、可分工、可验证的整体设计基线 |
| R2 | P | Rust数据面、扩展、协议、UI与验证角色 | 解除关键技术不确定性，建立工程和测试基础 |
| R3 | N | 网络、资源、DNS、出口、管理与验证角色 | 可独立于应用处理运行的网关/透明代理闭环 |
| R4 | F | 各参考能力实现者、Rust UI、独立验证 | 所有L/D能力leaf与管理路径闭合 |
| R5 | H | 扩展、协议、应用插件与诊断工具作者 | 所有P/A承诺及真实跨协议业务闭环 |
| R6 | R | 迁移/运维、性能、独立审查 | 可安装、升级、恢复、测量和交付的完整产品 |

### R1：完善整个设计图景

**目标。** 先回答“全部要做什么、为什么、由谁负责、如何组合、怎样证明”，再决定具体实现安排。完善不等于先写死所有内部函数，也不要求靠文档假装解决必须实验的技术问题。

| 工作包 | 必须形成的设计交付物 | 闭合方式 |
| --- | --- | --- |
| R1.1 范围和leaf总账 | 从固定源码的配置字段、CLI/env、实际router、UI调用、内核程序/maps、依赖协议枚举逐项展开；记录未启用、外部集成及新增能力；新增 dnsmasq DHCP/PXE/iPXE/TFTP/relay/ProxyDHCP leaf。**dnsmasq 侧本轮已交两份 leaf 总账**：[DHCP 族配置面 leaf 总账](./docs/research/dnsmasq-dhcp-surface.md)（76 个长选项/14 族，含地址池、监听面、静态登记、option 三档、tag 体系、启动协调、纯 BOOTP、租约与事件、LEASEQUERY、relay/代理、DHCPv6/RA、TFTP、日志运维，每项带源码行号、源码默认、生效期、证据级别与五值取用判据）与[DNS 族与全局/平台配置面 leaf 总账](./docs/research/dnsmasq-dns-surface.md)（119 个长选项：DNS 97 + 全局/平台 22，含监听器与准入、上游与视图规则、本地名与配置 RR、缓存与 TTL、过滤/反投毒/环检测、权威、DNSSEC、EDNS 改写、内核联动、进程模型与诊断面）；两者合计覆盖 `opts[]` 全部 195 个具名长选项，无遗漏无重复归属 | 每个入口/分支映射稳定能力ID，明确默认、验证错误、适用模式和未决项。**闭合方式（dnsmasq 部分）**：①三方交叉对账见[Landscape × dae × dnsmasq 对账](./docs/research/three-way-reconciliation.md)——12 行对账矩阵（同一可观察行为由谁生产/消费/占资源）、冲突候选三档（源码证实 6／仅假说 4／需现场证据 5，每条写清升级所需证据）、归属判定 12 项（含“为什么不能简单相加”）、差异登记 16 项（兼容差异／有意修正分列），而非只整理现有61行；②**证据入口是仓库内 [harness/dnsmasq](./harness/dnsmasq)**：`build-dnsmasq.sh` 对只读挂载源码树做树外构建（`dhcpv4pxe=123ea6d6…c60cca`，换编译器即变哈希、脚本以 exit 2 拒绝假装通过），`cases/` 下为可复跑用例，README §0 写死证据边界（合成报文≠真实固件、单 netns≠真实二层、哈希绑定工具链），**不依赖任何本地克隆、不把 `/tmp` 脚本当资产**；③四份实验记录把已跑分支从 U 推进到 W：[TFTP 交付](./docs/research/dnsmasq-tftp-experiment.md)（45 用例×3 轮）、[relay/租约/脚本](./docs/research/dnsmasq-relay-lease-experiment.md)（9 用例 492 CHECK×3 轮）、[DHCPv6/RA/DNS 角色](./docs/research/dnsmasq-v6-ra-dns-experiment.md)（46 用例 233 断言×3 轮），另有两份迁移后的 DHCPv4/PXE 与 DHCPv6 实验记录；④**仍为 U 的必须具名**：真实 PXE/UEFI/iPXE 固件、真实 relay 硬件与二级 relay、真实 NAT、真实客户端接受度、发行版编译配置（DNSSEC/nftset/dbus/conntrack）、`--max-tcp-connections` 真满槽、DNSSEC 全部路径、`netascii`、大文件块号回绕、服务端磁盘读失败、IA_PD、多级 relay 嵌套。四条差异判定中「明确不支持」须写理由并获用户确认（纯 BOOTP 已按此裁定），不得以“参考没有”代替。⑤**交付结论的范围限定（S1 已裁定）**：L-DNS-04（权威服务与 AXFR）与 L-DNS-05（DNSSEC 验证）已由用户裁定**均纳入**替代范围（L-DNS-04 独立运行职能、L-DNS-05 可选运行职能），**范围不确定性已消除**。但两项仍**不计入已覆盖**直到取得运行证据（L-DNS-04 为 S + 部分 W；L-DNS-05 为 S/N/U，无任何运行验证），且**交付结论仍不得写成替代完成**——理由是 dnsmasq 替代功能尚无对应实现与运行验证，而非范围未定；v0.1.0 的其他具名切片不能替代这些 leaf。裁定见[覆盖矩阵 §全功能完成判据与开放项](./docs/capability-matrix.md#全功能完成判据与开放项)与[独立审计 §6](./docs/research/dnsmasq-integration-audit.md) |
| R1.2 理由和产品选择 | 各重要行为的目的、规范/更新、作者证据或假说、备选方案、默认及可配置策略 | 对ipv4only等案例分别说明标准服务、策略效果、迁移兼容；未知动机不杜撰，有争议的公开行为不得交实现者临时决定 |
| R1.3 完整用例与装配 | 普通无CA网关、DNS视图/策略、透明回程、订阅选出口、反向TLS服务、可选检查、HTTP账号路由、非HTTP处理、自动化和诊断的端到端图 | 跟踪输入→领域转换→副作用→可见结果；每条正常流程配取消/失败/重启/恢复，说明不可逆点及其owner |
| R1.4 模型与interface收束 | 更新模型关系、词汇、各module输入输出/所有权/错误/预算/版本；配置与数据的生产者、消费者、存储位置及唯一写入者；按[热重组合同](./docs/runtime-composition.md)为每个已交付module/能力补齐稳定ID、依赖/反向依赖、资源claim及同进程启停路径；补齐 MCP adapter、Agent 委托/grant、应用工坊、runbook、受控实验与证据失效合同 | 网络flow组、DNS视图、接口前缀、应用身份分别成立；核对缓存/复用、跨模型重试、在途换代、资源退休和foreign资源恢复；TaskId/RunId 不成为全局身份，MCP 通知不替代领域 receipt；restart/import_on_boot 不是能力热开关的退出路径 |
| R1.5 产品操作与持久化 | 管理认证、CLI/UI操作旅程、保存/应用/回滚、导入/导出、备份恢复、插件分发和业务存储职责；文件 watcher 与管理 API 穿过同一 CAS/operation 路径；外部 provider 按角色/作用域交接 | 一个功能从配置、观察、诊断到撤销都可用；默认 Loimi 接管三个参考的重叠角色，显式外部接管须观察真实就绪且不擅删 foreign 资源；证书操作/材料、账目/诊断记录等不得混合；定义schema迁移与unknown恢复 |
| R1.6 技术与平台决策 | 目标Linux/内核/BTF/架构/网卡/挂点/特权矩阵；Rust UI、打包与部署候选；依赖/许可/来源账本和上游修复队列 | 补齐缺失gitlink及resolved fork取证；VLAN/overlay、全部代理协议组合等U有明确关闭任务。每个高风险假设对应R2探针和替代路线 |
| R1.7 验证与实施拆分 | 规范预期、参考差分、fixture、失败注入及性能预算方案；模型向量与M/T/UP/P/N/G映射；为每项可开关能力登记管理配置、真实能力行为、外部 provider 交接三个公开 seam 的启用→停用→再启用向量；有依赖和写入范围的团队任务 | 确定目标负载、指标和数值阈值的取得方式，在实现选型/性能比较前锁定预算；不能等看到结果再降低门槛；配置显示 disabled、链接检查或代表性示例均不代替逐能力真实行为验收 |

**设计图景最少应能走通这些组合**：配置保存成功但运行失败；DHCP地址获得但尚未安装；DNS回答成功而路由投影失败；出口健康借用后实际拨号失败；插件发布成功但协议计划失败；证书续签失败而旧材料仍有效；业务提交结果未知；录制停止超时但writer尚未退出。另验两个DNS视图分别标准解析/显式过滤，证明策略、缓存、贡献及管理显示一致。

**退出条件。** 全部能力有owner、leaf清单、阶段、合同或具名未决任务；所有跨模型公开含义、正常/失败组合和管理操作有一致设计。影响范围、身份/所有权或可观察行为的设计阻塞项已解决；必须靠运行才能解决的U可进入R2，但每项有输入、实验、成功标准、失败路线和受阻依赖。实现者无需自行发明产品行为即可领取第一批任务。独立评审通过并完成既有流程要求的设计确认后进入R2。不得只用新增文件数作为退出证据。

**立即可做的第一批工作。** 先按R1.1建立可追踪leaf总账并列出缺口；各模型并行补R1.2–R1.6，每位作者先交一条闭合正常路径及反例，再扩展剩余leaf；Lead将双方交接拼成整体图景，独立评审按R1.7反驳假设。此路线图只是安排这项工作，不把R1自动标为完成。

### R2：技术探针与可复现工程基础

**前置。** R1设计基线及明确的实施范围；保持参考仓库只读，在隔离副本和验证拓扑中工作。

**当前进展：三条 primitive 探针的真实 KVM 路径已通过，bpf_timer 四模型最终批准；R2 未完成。** 第一条 Rust/Aya TCX ingress 探针已在真实 KVM（`qemu:///session`、direct boot、客户机内核 `7.3.6-arch1-2`）中完成加载、attach、隔离 netns 跨 veth 计数和 detach 验证，四阶段退出码均为 0；negative control 无流量时按阈值失败，detach 后增量均为 0 且数据面仍通。详见[工具链研究](./docs/research/r2-aya-toolchain.md)与[真实 KVM 实测报告](./docs/research/r2-aya-tc-probe-run.md)。

第二条 Rust/Aya map-in-map 双槽 primitive 探针也已在真实 KVM 中通过：`ArrayOfMaps` 的两个 distinct inner map 装槽、TCX ingress 计数、slot0→slot1 切换后旧槽在静默观测窗口内冻结/新槽增长、detach 后双槽冻结，negative control 无流量时失败；证据与修复/批准见[真实 KVM 实测报告](./docs/research/r2-map-in-map-run.md)及[四模型独立复审记录](./docs/research/r2-map-in-map-review-record.md)。该结果不证明生产配置 reload 原子性、并发旧 reader 的可见性或旧槽回收安全。

第三条 Rust/Aya `bpf_timer` callback/cancel primitive 探针已在真实 KVM 中通过：未初始化零增量、arm 边沿、callback 自续期周期增长、cancel 冻结及 detach 后计数不变；当前证据为 run-id `timer-step5-final-kvm-1`，见[真实 KVM 实测报告](./docs/research/r2-bpf-timer-run.md)与[四模型独立复审记录](./docs/research/r2-bpf-timer-review-record.md)。**四模型已最终批准 `timer-step5-final-kvm-1` 候选；R2 仍未完成。** 该 primitive 结果不证明生产周期刷新一致性、配置 reload 交互、多 timer 调度抖动或其他生命周期语义。

三条探针的结果**不等于 G0–G2 全量 gate 通过，更不等于 R2 整体完成**：当前对象没有 CO-RE relocation，未证明跨内核版本可移植性；其他 TC 挂载点、并发、loop/tailcall、至少两种 BTF 布局，以及 R2 其他并行分支仍在后续范围内。固定复跑入口为 `make probe-verify`、`make map-probe-verify` 与 `make timer-probe-verify`；`make verify` 仅覆盖通用基座四类检查，`make verify-all` 或 `scripts/verify-all.sh` 聚合八个必需前置：`verify`、`version-check`、`probe-verify`、`product-test`、`webui-verify`、`product-vm-verify`、`map-probe-verify` 与 `timer-probe-verify`。生产切片入口为 `make product-test`、`make webui-verify`、`make product-vm-verify`，详见[验证编排 §4](./docs/verification-orchestration.md#4-一键入口与退出语义)。

| 并行分支 | 交付物与关键证据 |
| --- | --- |
| Rust内核数据面 | 按[G0–G6](./docs/research/rust-dataplane.md#7-下一阶段-gates本轮全部未执行)逐项建立执行记录；先过G0来源、G1真实需求primitive和G2目标verifier，再展开大规模移植。验证ELF/BTF/实际CO-RE生成或明确替代、timer/loop/callback、maps/ABI、TCX/classic/XDP/cgroup、TCP/UDP原目标及回程、引用退休、可选sockmap；普通map替代arena须同时保功能与性能 |
| Around上游 | 按[UP/P验收](./docs/plugin-design.md)验证装载前签名/摘要/真实依赖、ABI、拥有注册项、consumer停接、旧实例和任务排空、撤销竞态、共享依赖与无法退出时的保活；无协议fixture先验证通用生命周期 |
| 协议与依赖 | 对DNS运输、出口协议/QUIC依赖、TLS/HTTP及非HTTP候选adapter核固定版本、许可和关键能力；GPL-2.0-only、GPLv3等涉及的派生/链接/分发兼容性须逐构件判定，接受GPL/AGPL不自动解决组合问题。真实握手/报文fixture证明可用，不能以crate名称支持代替测试 |
| 工程、Rust UI与管理 | Rust workspace和构建来源检查、可复现锁定、静态检查/CI、支持环境实验室；Rust UI贯通一条认证→查询→变更→错误展示，约定生成资源与第三方运行依赖的来源边界；MCP/Agent 仅做真实 client 协商、typed schema、委托/grant、operation/resource 与断线恢复探针，不启动生产自治 |
| 验证与诊断基础 | 可重建拓扑、参考程序差分harness、受控时钟/运输/存储adapter、wire与副作用采证、故障注入、基线性能测量；初版配置操作记录与诊断随探针交付 |

**退出条件。** R2必须通过G0–G2及各分支的必需primitive、代表组合验证，所选生产路线有真实产物和可复现证据；未跑、缺权限、缺依赖均非通过。G3–G6在此建立harness并验证高风险代表路径，完整差分、故障回收、offload和全产品性能随R3–R6闭合；代表结果不得提前标为完整gate通过，也不要求先完成整个网络产品才能进入R3。上游通用补丁同时通过自身回归与Loimi集成；临时pin有来源、上游跟踪和替换条件。

**失败处理。** 定位crate、loader、编译器或算法层；回R1修改对应合同/方案，再复验。允许范围内的纯Rust等价算法及明确部署artifact选择；不回退C/Go产品源码，不减小规则容量或删除默认关闭功能来“通过”。某分支受阻时推进不依赖它的工作，但不得提前宣布整个R2完成。

### R3：网络底座与首条完整运行闭环

**前置。** 相关R2技术gate通过，resource/network/DNS/egress的interface已有可测试adapter。

**当前边界。** v0.2.0 用双 NIC 三 VM 合成拓扑贯通“网关运行 loimi → 管理 API 配置无地址 LAN 接口 → LAN 连通 → CAS 冲突拒绝 → operation → 进程重启后 reconcile 恢复 → 证据与清理”的写入切片；v0.3.0 进一步在该拓扑上贯通“无地址 client → 网关 DHCPv4 发放租约 → 经租约 resolver 透明转发解析 → 经**可选** `nat-netfilter` masquerade（默认档只转发）访问上游 → 进程重启后租约恢复 → `POST /lan/stop` 后同一路径失效”。B9 修改了 9 个 gateway 源文件，`v030-release16` 仅作历史记录。`v030-release18`（默认）和 `v030-release18-escape`（对照）各通过 23/23 个标记与 98 项源码校验，虚拟机和收据均清理完毕。上游分别看到 `10.14.0.100`（保留租约地址）与 `10.13.0.1`（改写为网关地址）。指定 WAN 入口时，两档均为 strict，异常源 0/6 到达、控制包 2/2 到达、LAN HTTP 200。两档只绑定 `1bd4c0a` 上的未提交工作树，不能签署发布提交。

表级 CIDR owner comment（B4）使同一接口上另一子网的切片看到 `nat_foreign_table` 而非可接管，B5（task-198）又把**租约路径摘要**并进表级 owner comment（`loimi-lan:<lan_cidr>:<16 位十六进制>`），于是**同一 CIDR、不同 `lease_path`** 的第二个切片也不再被误判为“己方”；但**表名与端口仍未参数化**，两个不同池的切片依然只能互相拒绝而不能共存；B4 的跨 CIDR 与 B5 的跨租约拒绝路径都只有合同测试（`tests/lan.rs` 8 项新增）与 formal 不变式覆盖，场景里从未同时跑两个切片。但两者仍都使用共享 mcast L2 与合成 fixture，**且 v0.3.0 的 LAN 地址 `10.14.0.1/24` 本身是启动期静态前置，不由 LAN 切片安装**。R3 明确**尚未覆盖**：**透明代理与双栈 TCP/UDP 交接及回程（L-TPROXY-01）、出口选择与节点/订阅/健康（D-NODE/D-TRANS/D-SUB/D-GROUP）、WAN 接入（含 PPPoE 与 pppd、L-WAN-01/02）、完整资源 observe/prepare 生命周期、DNS 视图策略/缓存/权威（L-DNS-01–06）、冷启动持久化（当前仅 loimi 进程级重启，租约账本在 tmpfs）、并发多写者与多客户端压力、真实二层交换域、`LanService` 的 `serve` 启动/退出接线与 systemd 单元**，因此 R3 仍未完成。

交付资源observe/prepare/reconcile和身份/归属恢复；链路、地址与基础路由；双栈TCP/UDP透明交接、直接/代理路径和回程；独立DNS解析、视图策略/缓存/贡献及网络投影；节点、组、健康、订阅与出口选择。管理配置、认证、状态查询、预算和必要诊断同时贯通，不用固定写死配置代替产品流程。

先在一组明确拓扑上实现“配置→获得并安装地址→解析→选路/拨号→双向通信→可观测关闭/恢复”的真实闭环，再扩展目标拓扑。注入安装部分失败、DNS投影失败、进程重启、接口重建和reload竞态；验证无CA普通设备独立运行，无需用于流量检查的HTTP/其他协议应用处理链或Around；管理HTTP、DoH和节点协议自用的TLS/HTTP按各自依赖保留。

智能协作在同一 vertical slice 上先验证只读 discovery、行动提案→owner typed plan→精确 grant→execute→权威 receipt→首条 runbook；Agent 不直接写领域 store。该路径失败不阻断无 Agent 的基础网关独立验收，但会保留 A-ASSIST-01 对应阶段缺口。

**退出条件。** 首组垂直切片跨真实内核、resolver与出口adapter通过标准/策略/差分及故障恢复，资源只有明确owner，回程、配置持久化和恢复可解释。交付可复现实验版与已覆盖leaf记录，明确尚缺的R4功能。R3通过只证明底座可组合，不意味着完整网关迁移已完成。

### R4：完整参考功能与管理产品

**前置。** R3真实闭环；每个扩展工作包所需R2 gate已通过。以第4节全量映射逐包交付，R3已有部分也重新纳入完整覆盖核对。

完成网络所有拓扑/协议分支、DNS运输与策略、完整节点和transport组合、规则语言、reload/offload等；同时完成证书/ACME、HTTP反向代理、Docker管理/注册、Geo、DDNS/provider、时间、数据库、备份恢复、认证、CLI、Rust UI、WebSocket/PTY/dump、各观测模式。反向代理自用的TLS/HTTP在本阶段完成，不等高级透明检查阶段才做。

每个leaf按“领域实现→真实adapter→CLI/API/UI操作→持久化/恢复→独立规范/策略/差分”闭环交付。逐字段默认/alias/枚举、排序/优先级、无效值、版本导入、取消、分页/事件缺口、禁用与unsupported均有证据。节点协议覆盖URI、认证/cipher/plugin、运输、TCP/UDP、v4/v6及链式组合中所有承诺适用项，不能只列协议名称。

**退出条件。** 全部L/D能力展开的leaf在支持矩阵中闭合；参考与Loimi差异有目的、证据和迁移说明，未完成项不转名为unsupported。独立验证能用管理入口配置、观察、维护并恢复完整网络产品。UI功能不因全Rust而删减，外部依赖不被混称为Loimi实现。高级应用交付不能抵消任何R4缺口。智能协作另须在此阶段闭合迁移/升级预检、精确证据失效与最小重验、配置 canary 及 runbook 恢复向量；这些新增证据不替代任何参考 leaf。

### R5：动态协议与应用能力完整交付

**前置。** R4完整网络基础交付；R2的扩展/ABI路线已验证。允许此前并行实现独立协议与SDK，但本阶段退出必须满足全部产品依赖。

1. 完成Around上游集成与Rust SDK/打包签名工具，真实动态处理器进入协议计划；更新、撤销、半消息、长期任务、共享依赖和不可逆数据迁移分别有合同，不把library存活当业务状态安全。
2. 完成packet/stream/datagram入口及有界识别，静态与动态adapter跨相同interface验证；真实非TCP/UDP包路径也覆盖，未知协议保留合法relay/失败处理，不伪造HTTP对象。
3. 完成HTTP角色、framing、正文流式观察/转换/全文模式、连接池与请求级出口；可选TLS检查与显式TLS服务区别明确，覆盖证书/信任、合法升级、适用DTLS/QUIC组合及不兼容处理。
4. 交付原两个独立HTTP插件用例，当前候选为RouteKey与UsageLedger：前者按API key/自身业务身份选择并维持出口绑定，后者完成流式用量提取与插件持久化，内容转换另由具名应用插件验证；具体provider、业务格式与存储方案在R1明确，不因候选名而视为已冻结。另交真实非HTTP TCP与UDP应用闭环，拟选MQTT 5与CoAP的明确子集；需要的提取、标记、合法改写、业务保存、记账及自动化均有具名插件与验收。
5. 完成主动自动化的触发、预算、凭证、重试/幂等、外部结果unknown及恢复；录制查询、离线回放、开发模板和动作追踪贯通，业务存储不由诊断数据库替代。
6. 完成 A-ASSIST-01 高级路径：应用制作工坊交付源码/fixture/构建与包候选，外部签名与 runtime/consumer 分阶段验收；协议接入工厂、动态协议 canary、应用 runbook、多 Agent 独立复核及敏感内容/提示注入向量通过。Agent 生成代码或返回任务均不算完成证据。

**退出条件。** 全部P/A能力及[UP/P/N、M/T和应用合同](./docs/acceptance.md)通过适用真实验证；同一入站HTTP/2连接内不同请求可按业务选择出口，非HTTP动态处理与静态合同一致。程序不含供应商业务特例的核心逻辑。示例子集用于证明开放扩展能力，不宣称内置所有协议或解密所有内容；同时不能把开放能力缩成只有这些示例。录制缺失、native阻塞/崩溃与业务unknown均如实呈现。

### R6：迁移、性能、恢复与发布验收

**前置。** R4和R5完成，所有必需leaf已有运行证据；性能采样、打包和恢复演练应此前持续进行。

交付固定版本的安装/升级/卸载产物、依赖与许可清单、配置/数据迁移说明、备份恢复与故障手册、SDK和示例、发布校验及完整证据索引。取得实际部署版本、拓扑、配置和故障条件后，在隔离环境复现；先验证导入差异与恢复，再按明确迁移计划受控切换，不能用源码冲突假说代替现场结论。

在固定硬件/内核/网卡offload/MTU/规则规模/协议比例/观测模式下，比较吞吐、尾延迟、CPU、内存、更新停顿、冷启动及长期资源增长；按R1/R2已锁定的数值预算验收。覆盖持续负载、链路抖动、map/队列满、磁盘失败、进程重启、插件卡住、证书轮换、订阅失效和升级回退。无损、热更新或性能提升仅对真实通过的条件作声明。A-ASSIST-01 在相同条件下补充 Agent 与固定 UI/脚本基线对照、runbook 重启续接、envelope 穿透和实际 canary 影响证据；是否允许 P3 低风险持续自治须独立评估，生产高危动作仍逐次精确授权。

**退出条件。** 第6节最终判据全部满足，独立审查签出可追踪的发布候选；发布版本按 §2.1 的模型批准、manifest 提交、候选 receipt、`make verify`、八层 `make verify-all`、`make version-check` 与证据索引顺序，从干净提交创建 `vX.Y.Z` annotated tag，并绑定目标环境证据。生产部署及发布按届时明确的授权执行。无法取得目标环境或现场材料时，保留对应迁移/平台验收未完成，不用实验室结果替代，也不阻止其他已授权工作继续。

## 4. 全部能力的实施归属

下表给出当前**62**个固定ID（2026-11-27 复核，统计范围为覆盖矩阵的固定能力ID行）的主要交付阶段和工作包，每项还必须展开其全部leaf。R1负责全量设计，R2负责相关技术证据，R6负责组合迁移/效率；表中R3/R4表示先建闭环、再完成该组全量。ID的规范定义以[覆盖矩阵](./docs/capability-matrix.md)为准，新增需求追加记录而不复用旧ID。

| 工作包 | 当前固定能力ID | 主要交付阶段 |
| --- | --- | --- |
| 接口、地址与接入 | L-NET-01、L-NET-02、L-WAN-01、L-WAN-02、L-LAN-01、L-LAN-02、L-LAN-03、L-LAN-04、L-LAN-05、L-LAN-06、L-IP6-01、L-WIFI-01 | R3/R4；DHCP 启动、PXE/iPXE、TFTP、relay/ProxyDHCP 与 VLAN/overlay 外部集成范围在 R1 先核定 |
| 路由、防火墙、NAT与接管 | L-ROUTE-01、L-FW-01、L-NAT-01、L-TPROXY-01、D-CAP-01、D-PATH-01、D-MARK-01、D-RULE-01、D-SNIFF-01 | R3/R4；含内核/用户态一致性、回程及异常包 |
| 内核资源与更新 | L-BPF-01、D-HOOK-01、D-NS-01、D-OFFLOAD-01、D-RELOAD-01 | R2证据→R3/R4；含默认关闭offload、退休和恢复 |
| DNS与名称投影 | L-DNS-01、L-DNS-02、L-DNS-03、L-DNS-04、L-DNS-05、L-DNS-06、D-DNS-01、D-DNS-02、D-DNS-03 | R3/R4；含本地名/mDNS、全部运输、标准与显式策略。L-DNS-04（权威/AXFR）与 L-DNS-05（DNSSEC）的**承诺状态已裁定为「纳入」**（2026-11-25，用户确认）：L-DNS-04 为**独立运行职能**，L-DNS-05 为**可选运行职能**（参考实现编译默认关闭，故承诺是「能力可交付」）；两项均为**有承诺待实现的覆盖目标**，但仍**不计入已覆盖**直到取得运行证据（L-DNS-04 目前 S + 部分 W，L-DNS-05 为 S/N/U），且**交付结论不得写成替代完成**——理由是 dnsmasq 替代功能尚无对应实现与运行验证，而不是范围未定；v0.1.0 的其他具名切片不能替代这些 leaf。裁定见[覆盖矩阵 §全功能完成判据与开放项](./docs/capability-matrix.md#全功能完成判据与开放项)与[独立审计 §6](./docs/research/dnsmasq-integration-audit.md)。L-DNS-06（EDNS 改写）默认全关且属隐私/信任边界，验收须含“默认不发”与四项审计问题 |
| 出口协议与选择 | D-NODE-01、D-TRANS-01、D-SUB-01、D-GROUP-01 | R3/R4；全部协议/transport适用组合与健康、订阅 |
| 容器、规则数据与动态地址 | L-DOCKER-01、L-GEO-01、L-DDNS-01 | R4；管理操作、任务/取消、数据更新与网络装配 |
| 证书与反向网关 | L-CERT-01、L-GW-01 | R4；签发/续期/撤销、listener、backend及WebSocket等完整leaf |
| 管理、配置与工具 | L-OPS-01、L-UI-01、D-CFG-01、D-API-01、D-CLI-01、D-UNSUP-01 | R2/R3铺底→R4闭合；Rust UI、认证、备份、时间、PTY等 |
| 参考观测能力 | L-OBS-01、D-OBS-01 | R3随能力实现→R4闭合；R5另交录制/回放工具，R6测开销 |
| 动态扩展平台 | P-HOST-01、P-LIFE-01 | R2困难探针→R5完整消费者/工具链与替换验收 |
| HTTP业务与可选TLS检查 | A-REQ-01、A-TLS-01 | R5；保持普通无CA通信，两个HTTP插件与业务存储 |
| 任意协议处理与应用 | A-TRAFFIC-01、A-PROTO-01、A-CRYPTO-01、A-LIFE-01、A-APP-01 | R5；真实承载/升级/动态处理及非HTTP业务闭环 |
| MCP 与 Agent 智能协作 | A-ASSIST-01 | R2 只读 discovery/离线预检→R3 typed plan/grant/runbook 首闭环→R4 迁移预检/证据失效/配置 canary→R5 应用工坊/协议工厂/动态 canary→R6 效率与持续授权评估 |

完整node/provider/transport、证书provider、管理字段等集合必须从固定源码和resolved依赖取得；其细表放在领域leaf账本，避免路线图复制一份会漂移的协议清单。尚未盘清的集合阻止对应阶段退出，不因表中已有owner就算完成。

## 5. 发现文档不足时如何回流

任何阶段都可以推翻早期假设。发现者在共享任务记录触发输入、实际证据、受影响合同/能力ID与反例，明确是事实更正、未定义行为、规范/策略差异、实现缺陷还是技术方案失败。

- **局部实现问题**：合同仍成立，由所属实现者修复并跑相关回归；不为迎合代码悄悄改预期。
- **公开行为或模型缺口**：先补目的/替代方案和最小反例，由owner更新词汇、interface、正常/失败流程、管理显示与向量，交消费者及独立角色复核。只暂停依赖该未决合同的工作。
- **跨模型或范围变化**：Lead更新关系、leaf、阶段依赖及迁移影响；已通过证据若前提失效则重新打开。既定全功能、全Rust、上游优先等要求不能自行缩减。
- **技术/上游阻塞**：保留复现、定位、上游issue/patch/回归及临时pin；可评估合乎原目标的替代，但不得把待合入、编译成功或mock通过记为产品验证通过。

每次闭合同时留下“为什么改变”和“如何验证”；[无时间演进日志](./docs/design-evolution.md)记录学习过程，[审计记录](./docs/documentation-audit.md)保留各次证据范围。旧错误记录不抹成从一开始就正确；当前规范文档则必须消除已知矛盾。

## 6. 证据、任务与最终完成判据

leaf的推进状态至少区分：`待核查 → 合同可评审 → 合同确认 → Rust实现 → 独立规范/策略/差分通过 → 集成/恢复通过 → 目标环境验收`。字段可分列，不用一个总百分比隐藏技术风险；skipped、unknown和blocked都有原因及owner。局部模型向量、M/T、插件UP/P/N与内核G编号保留，映射关系不等于替代关系。

每份验收证据固定实现/参考提交、artifact来源、依赖/许可、配置、内核/BTF/架构和拓扑，给出预期、实际结果、资源/副作用、日志与复现入口。正常协议、显式策略与兼容实验分开报告。性能阈值和支持平台须在比较前定下；mock用于逻辑和失败注入，真实内核、动态库、网络协议及实际迁移分别验证。

Agent Team共享任务记录owner、写入范围、依赖、输入合同和完成证据；Lead负责设计协调、拆分、整合与验收，不承担一线实现。作者完成后由非作者复核；“已通知”“PR已合入”“链接检查通过”均不代替行为验收。

只有以下各项同时满足，才能宣布全部承诺功能交付：

1. 所有固定参考功能、可选/默认关闭分支、配置/CLI/API/UI操作及新增应用承诺都有leaf，无未认领缺口；新增或改变范围有明确决定。
2. 支持矩阵内的全部必需leaf通过对应真实验证；参考既有unsupported语义正确保留，但未实现的新缺口不能伪装成参考限制。
3. 产品自有程序、eBPF及UI均满足Rust来源要求，许可证和依赖可追溯，通用补丁有上游归属与维护/替换路径。
4. 资源唯一写入、网络回程、各自状态生命周期、动态替换、策略隔离及崩溃恢复有证据；没有全局身份/版本混用或业务语义侵入核心。
5. 普通无CA网络可独立工作；两个HTTP插件、真实非HTTP TCP/UDP及包级路径、业务保存/记账/自动化、SDK和录制/回放均达到各自合同。
6. 完整管理产品可完成安装、配置、观察、诊断、导入/升级、备份恢复与卸载；真实迁移及恢复演练闭合，未完成的目标环境项明确阻止相应完成声明。
7. 全产品在已定条件下达到功能、资源和效率预算，发布材料与已知限制准确，独立审查没有遗留的必修项。
8. A-ASSIST-01 的 MCP 互操作、委托/授权、敏感内容、三条核心路径、机会地图承诺与 AS-01–AS-21 均在支持环境取得证据；效率有固定基线对照，作者不自签验证，低风险 envelope 未覆盖生产高危动作，人工接管与 unknown 恢复闭合。

R3 尚未完成。B9：`start` 和 `stop` 对五类记录冲突统一返回 409、具名原因和对应的 `operator_action`。升级时检查旧共享路径和仅含 inode 的旧路径，遇到旧记录先拒绝并提示核对原基线，不静默接管或覆盖。LAN 六部分模型共 11,127,346 个状态×事件对，133 条打印不变式全真，88 个 mutant 全部检出，159 项契约测试通过。场景显式设置 `lan.forwarding_state_path`，没有验证默认派生路径、旧记录迁移、跨命名空间或跨化身拒绝及跨启动恢复。详见[发布记录](docs/product/v0.3.0-release-record.md)。
