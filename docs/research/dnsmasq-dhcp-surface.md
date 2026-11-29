# dnsmasq DHCP 族配置面 leaf 总账

研究日期：2026-11-25 UTC。事实基线：只读 checkout `/home/vcup/projects/dnsmasq`，HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`（工作树干净）。本文**只读源码**，不运行 dnsmasq、不抓包、不改参考树。

## 0. 范围、证据规则与本文定位

### 0.1 本文的定位

**这些源码事实是需求与反例的来源，不是实现模板。**

Loimi 的目标是用 Rust 完全替代 Landscape、dae、dnsmasq 三者并做得更好；三个参考实现提供的是**需求库**与**反例库**，不是待搬运的实现方案。由此产生三条硬约束，本文全篇遵守：

1. **「参考如此」不构成「Loimi 应如此」的理由。** 每个 leaf 都必须回答"这一行为是照搬、按规范修正、作为显式兼容选项保留、还是新增"，而不是"上游这样写所以照抄"。
2. **覆盖判据是可观察能力与规范职责的完整承担，不是逐 flag parity。** 本文按选项族展开，是因为选项是**可追溯的证据单位**（"这条行为在哪行代码里"）；验收单位仍是[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)与[验收合同](</home/vcup/projects/loimi/docs/acceptance.md>)里的可观察行为。某个 flag 不必实现，但它承担的可观察能力必须被某处完整承担；反之，实现了 flag 的语法也不等于承担了能力。
3. **发现参考实现有缺陷时，不删除该能力，只改变实现判据。** 见 §4「做得更好」候选清单：静默错误与规范偏离逐条列出 Loimi 应采用的行为、可观察判据，以及这样做的兼容/迁移代价。

### 0.2 证据级别

| 标记 | 含义 | 使用限制 |
| --- | --- | --- |
| **S** | 本文作者已读该 commit 的这段源码，并核对了行号 | 只表示"代码这样写"，**不表示已运行、不表示符合规范** |
| **W** | 已有他人/前轮实测报文，本文**转引** | 一律连带[能力版图 §0 环境表](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L31-L45>)引用；本文**不新跑任何报文** |
| **U** | 未闭合 | 必须写清缺什么（§5） |

**本文没有任何新的 W。** 凡标 W 处均为转引，且写明转引自哪一节。**绝无把 S 写成"已验证"的条目。**

### 0.3 取用判据（五值，全文统一）

| 取值 | 含义 | 判定门槛 |
| --- | --- | --- |
| **照搬语义** | 参考行为与规范一致且无明显缺陷，Loimi 采用同一可观察语义 | 需 S 证据 + 规范无冲突 |
| **规范修正** | 参考行为偏离规范或协议常识，Loimi 按规范实现 | 须写明偏离的规范条款与可观察判据；兼容风险记入 §4 |
| **显式兼容选项** | 保留参考行为，但**默认关闭**、作为可诊断的可选模式 | 须写明默认值、作用范围、观测方式、迁移路径 |
| **新增语义** | 参考实现无此能力，Loimi 新增 | 不得声称"参考已支持" |
| **明确不支持** | Loimi 不提供该能力 | **必须写理由，且需用户确认**；不得静默省略（对应 [requirements](</home/vcup/projects/loimi/docs/requirements.md#L26>) 的"缩减覆盖须显式记录理由并获得用户确认"） |

旧文档中的「照搬 / 需转换 / 有意差异 / 不支持」四值已收紧为以上五值；本文出现的每个 leaf 都落在其中一值。

### 0.4 范围

**本任务负责 76 个长选项**，分 14 族（§1）。长选项清单由 `opts[]` 表提取：**条目行**位于 </home/vcup/projects/dnsmasq/src/option.c#L211-L405>，共 **195** 个具名条目（数组起始 `{` 在 [option.c:210](</home/vcup/projects/dnsmasq/src/option.c#L210>)，`NULL` 终止符在 [option.c:406](</home/vcup/projects/dnsmasq/src/option.c#L406>)）。76 + 119 = 195，**119 个属 DNS 与全局平台族，归 task-3，本文不展开**（边界见 §1.0）。复核发现 `dynamic-host` 曾被两账重复计数；现由 DNS 总账唯一记账，本文只保留跨模型引用。

本文不覆盖：DNS 转发/缓存/权威/DNSSEC/EDNS0（task-3）、eBPF/ipset/nftset 联动（task-3）、DBus/ubus 管理面（task-3）。

### 0.5 被本文更正或收紧的旧表述

沿用 [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)与 [DHCP/PXE/iPXE 集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md>)的结论，不重复其证据。以下几处本文**新增或收紧**：

| 编号 | 旧表述 | 本文结论 | 证据 |
| --- | --- | --- | --- |
| C-01 | 「服务端保留 option 被静默跳过：53/54/52/0/255/58/59/81/57」 | **不准确。** 该守卫列表实际是 81/57/52/0/255/58/59 —— **不含 53 与 54**。53/54 在配置解析层就没通过：数字形式被 `len==0` 触发的"取值推测"判为 `dhcp-option too long` 或 `bad IP address`，具名形式 `option:message-type` 被 `OT_INTERNAL` 拒绝 | 守卫 [rfc2131.c:2881-2889](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2881-L2889>)；解析 [option.c:1476-1497](</home/vcup/projects/dnsmasq/src/option.c#L1476-L1497>)；`OT_INTERNAL` 表项 [dhcp-common.c:682-691](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L682-L691>) |
| C-02 | 「`pxe_arch != 1` 是 arch 1 漏发的原因」 | **机制正确，但需补一个同源事实**：`dhcp_reply()` 的第 9 个形参名叫 `pxe`，实际传入的是 **`pxe_fd`**（报文是否来自 4011 socket），不是"是否 PXE 客户端"。同一函数里 `pxe` 参与 4 处判断，全部是"这个包来自 4011 吗" | 形参 [rfc2131.c:77](</home/vcup/projects/dnsmasq/src/rfc2131.c#L77>)；调用 [dhcp.c:373-375](</home/vcup/projects/dnsmasq/src/dhcp.c#L373-L375>)；`pxe_fd` 来源 [dhcp.c:130-132](</home/vcup/projects/dnsmasq/src/dhcp.c#L130-L132>)；4 处使用 [rfc2131.c:564](</home/vcup/projects/dnsmasq/src/rfc2131.c#L564>)、[964](</home/vcup/projects/dnsmasq/src/rfc2131.c#L964>)、[1002](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1002>)、[1022](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1022>) |
| C-03 | 纯 BOOTP 未被任何 Loimi 文档覆盖 | **确认缺口。** Loimi 全仓只有 [network/GLOSSARY.md:52](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L52>) 的"启动客户端"定义提到 "DHCP/BOOTP" 字样；[requirements](</home/vcup/projects/loimi/docs/requirements.md#L16-L34>)、[capability-matrix](</home/vcup/projects/loimi/docs/capability-matrix.md>) L-LAN 行、[network design](</home/vcup/projects/loimi/docs/models/network/design.md>)、acceptance **均无 BOOTP 条目**。dnsmasq 有独立的 BOOTP 处理路径 | §2.8、§3.1、§5-1 |
| C-04 | 「`dhcp-range` 默认租期来自 `DEFLEASE`」 | 正确，但需补全**取值范围**：显式租期 < 120s 会被**静默抬到 120**（注释点名 Apple 客户端）；v6 默认是 `DEFLEASE6`=86400 | [option.c:3992-3997](</home/vcup/projects/dnsmasq/src/option.c#L3992-L3997>)、[option.c:3803](</home/vcup/projects/dnsmasq/src/option.c#L3803>)、[option.c:3851](</home/vcup/projects/dnsmasq/src/option.c#L3851>)、[config.h:51-52](</home/vcup/projects/dnsmasq/src/config.h#L51-L52>) |
| C-05 | 「`--dhcp-option-pxe` 只置 `DHOPT_PXE_OPT`」 | 正确，且**解析层就已限制它不能带 `vendor:`**（`No vendor-encap options allowed in dhcp-option-pxe`），所以"外泄"只发生在 `encap:` 形式 | [option.c:1966-1967](</home/vcup/projects/dnsmasq/src/option.c#L1966-L1967>)、[option.c:4312-4319](</home/vcup/projects/dnsmasq/src/option.c#L4312-L4319>) |

---

## 1. 选项族总表

### 1.0 分族与边界

| 族 | 主题 | 选项数 | 主源码面 |
| --- | --- | --- | --- |
| F1 | 地址池与分配行为 | 10 | option.c / dhcp.c / rfc2131.c |
| F2 | DHCP 监听面与接口选择 | 3 | option.c / dhcp.c / dhcp6.c / radv.c / tftp.c |
| F3 | 静态登记与按主机覆盖 | 4 | option.c / dhcp.c / lease.c |
| F4 | option 发送三档与选项源 | 6 | option.c / rfc2131.c / rfc3315.c / dhcp-common.c |
| F5 | 匹配与 tag 体系 | 10 | option.c / rfc2131.c / rfc3315.c / dhcp-common.c |
| F6 | 客户端名字与主机名策略 | 6 | option.c / rfc2131.c / rfc3315.c / auth.c / cache.c |
| F7 | 启动协调：bootfile 与 PXE/ProxyDHCP | 4 | option.c / rfc2131.c / dhcp.c |
| F8 | 纯 BOOTP | 1 | rfc2131.c / dhcp.c |
| F9 | 租约存储、事件与脚本 | 8 | lease.c / helper.c / arp.c / option.c |
| F10 | LEASEQUERY（RFC 4388） | 1 | option.c / rfc2131.c |
| F11 | relay 与代理 | 3 | option.c / rfc2131.c / rfc3315.c |
| F12 | DHCPv6 与 RA | 5 | option.c / dhcp6.c / rfc3315.c / radv.c / slaac.c |
| F13 | TFTP 交付 | 12 | option.c / tftp.c / dnsmasq.c / network.c |
| F14 | 日志、端口与运维开关 | 3 | option.c / rfc2131.c / dnsmasq.c |
| **合计** | | **76** | |

**task-3 边界（119 个，本文不展开）**：DNS 语义（`server`/`address`/`local`/`domain`/`cache-*`/`dnssec*`/`auth-*`/`filter-*`/`host-record`/`ptr-record`/`cname`/`synth-domain`/`dns-rr` 等）、上游与端口（`resolv-file`/`servers-file`/`min-port`/`max-port`/`port`/`query-port`）、EDNS 客户端元数据（`add-mac`/`strip-mac`/`add-subnet`/`strip-subnet`/`add-cpe-id`/`umbrella`）、集合联动（`ipset`/`nftset`/`conntrack`/`connmark-allowlist*`）、总线（`enable-dbus`/`enable-ubus`）、配置源与进程模型（`conf-file`/`conf-dir`/`conf-script`/`user`/`group`/`pid-file`/`no-daemon`/`keep-in-foreground`/`log-facility`/`log-async`/`log-debug`/`log-malloc`/`max-tcp-connections`/`dumpfile`/`dumpmask`/`no-ident`/`test` 等）、`hostsdir`/`addn-hosts`（DNS 侧 hosts 目录；注意 **`dhcp-hostsdir` 与它共用 inotify 机制但归属不同**，见 §2.3）。

**唯一跨族共用项 `dynamic-host`** 的语义 owner 是 DNS：可观察效果是"DNS 名字跟随本机接口地址"，虽其配置形态出现在 DHCP 族写法中（见 §2.6），也只由 DNS 总账作为 leaf 记账；本文保留交叉引用但不再重复计数。

### 1.1 F1 地址池与分配行为（10）

| 选项 | 源码入口 | 默认（源码，非发行版包） | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-range` | 表 [option.c:228](</home/vcup/projects/dnsmasq/src/option.c#L228>)；解析 [option.c:3747-4003](</home/vcup/projects/dnsmasq/src/option.c#L3747-L4003>) | 无（必须显式）；v4 租期 `DEFLEASE`=3600s [config.h:51](</home/vcup/projects/dnsmasq/src/config.h#L51>)、v6 `DEFLEASE6`=86400s [config.h:52](</home/vcup/projects/dnsmasq/src/config.h#L52>)；v6 前缀默认 64 [option.c:3849](</home/vcup/projects/dnsmasq/src/option.c#L3849>) | 启动 | S | 照搬语义（模式关键字语义）+ 新增语义（结构化地址计划） | 地址租约 module（LAN 分配计划） |
| `dhcp-lease-max` | 表 [option.c:269](</home/vcup/projects/dnsmasq/src/option.c#L269>)；解析 [option.c:3617-3620](</home/vcup/projects/dnsmasq/src/option.c#L3617-L3620>) | `MAXLEASES`=1000 [config.h:41](</home/vcup/projects/dnsmasq/src/config.h#L41>)，赋值 [option.c:5978](</home/vcup/projects/dnsmasq/src/option.c#L5978>) | 启动 | S | 照搬语义 | 地址租约 module（容量预算） |
| `dhcp-sequential-ip` | 表 [option.c:355](</home/vcup/projects/dnsmasq/src/option.c#L355>)；`OPT_CONSEC_ADDR` 标志 [dnsmasq.h:253](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L253>) | 关（默认按 MAC 哈希分散，[dhcp.c:838-842](</home/vcup/projects/dnsmasq/src/dhcp.c#L838-L842>)） | 启动 | S | 显式兼容选项 | 地址租约 module（分配策略） |
| `dhcp-authoritative` | 表 [option.c:278](</home/vcup/projects/dnsmasq/src/option.c#L278>)；`OPT_AUTHORITATIVE` | 关 | 启动 | S | 照搬语义（改名"唯一地址分配者"） | 地址租约 module（owner 声明） |
| `no-ping` | 表 [option.c:288](</home/vcup/projects/dnsmasq/src/option.c#L288>)；`OPT_NO_PING` | 关（默认 ICMP 探测，`PING_WAIT`=3s [config.h:42](</home/vcup/projects/dnsmasq/src/config.h#L42>)） | 启动 | S + **W**（转引[版图 §3.10](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L490-L495>)：A/B 差约 3.004s，归因未闭合） | 照搬语义 + 新增语义（探测结果独立记账） | 地址租约 module（冲突探测） |
| `dhcp-reply-delay` | 表 [option.c:390](</home/vcup/projects/dnsmasq/src/option.c#L390>)；解析 [option.c:4398-4421](</home/vcup/projects/dnsmasq/src/option.c#L4398-L4421>)；运行 [rfc2131.c:3035-3056](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3035-L3056>) | 无（0，不延迟）；运行期只在 `apply_delay()` 命中时生效 | 启动 | S | 显式兼容选项 | 地址租约 module（应答节流） |
| `dhcp-rapid-commit` | 表 [option.c:391](</home/vcup/projects/dnsmasq/src/option.c#L391>)；`OPT_RAPID_COMMIT` | 关 | 启动 | S | 照搬语义（含 man 的跨 server 前提） | 地址租约 module |
| `dhcp-broadcast` | 表 [option.c:331](</home/vcup/projects/dnsmasq/src/option.c#L331>)；运行 [rfc2131.c:2661-2665](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2661-L2665>) | 无（按收包方式选广播/单播） | 启动 | S | 显式兼容选项 | 地址租约 module（回程选择） |
| `shared-network` | 表 [option.c:309](</home/vcup/projects/dnsmasq/src/option.c#L309>)；解析 [option.c:3707-3745](</home/vcup/projects/dnsmasq/src/option.c#L3707-L3745>)；运行 v4 [dhcp.c:601-620](</home/vcup/projects/dnsmasq/src/dhcp.c#L601-L620>)、v6 [dhcp6.c:426-440](</home/vcup/projects/dnsmasq/src/dhcp6.c#L426-L440>) | 无 | 启动 | S | 需转换（转成"广播域"一等概念，见 §3.1） | 地址租约 + 资源协调 |
| `bridge-interface` | 表 [option.c:308](</home/vcup/projects/dnsmasq/src/option.c#L308>)；解析 [option.c:3673-3704](</home/vcup/projects/dnsmasq/src/option.c#L3673-L3704>)；运行 [dhcp.c:272-292](</home/vcup/projects/dnsmasq/src/dhcp.c#L272-L292>) | 无 | 启动 | S | 明确不支持（Loimi 用资源层的接口存在期与广播域归属表达，不用别名表）；**待用户确认** | 资源协调（接口身份） |

### 1.2 F2 DHCP 监听面与接口选择（3）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `no-dhcp-interface` | 表 [option.c:265](</home/vcup/projects/dnsmasq/src/option.c#L265>)；解析 [option.c:2896-2926](</home/vcup/projects/dnsmasq/src/option.c#L2896-L2926>) | 无（所有接口都服务） | 启动 | S | 照搬语义 | 资源协调（角色 claim 的接口范围） |
| `no-dhcpv4-interface` | 表 [option.c:266](</home/vcup/projects/dnsmasq/src/option.c#L266>)；同上 | 无 | 启动 | S | 照搬语义 | 同上 |
| `no-dhcpv6-interface` | 表 [option.c:267](</home/vcup/projects/dnsmasq/src/option.c#L267>)；同上 | 无 | 启动 | S | 照搬语义 | 同上 |

### 1.3 F3 静态登记与按主机覆盖（4）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-host` | 表 [option.c:227](</home/vcup/projects/dnsmasq/src/option.c#L227>)；解析 [option.c:4006-4240](</home/vcup/projects/dnsmasq/src/option.c#L4006-L4240>) | 无 | 启动 | S | 需转换（转为"登记设备 + 每设备覆盖"，与 Landscape `enrolled_devices` 对账） | 地址租约 module（静态登记） |
| `dhcp-hostsfile` | 表 [option.c:320](</home/vcup/projects/dnsmasq/src/option.c#L320>)；解析 [option.c:2405-2430](</home/vcup/projects/dnsmasq/src/option.c#L2405-L2430>) | 无 | **启动 + SIGHUP** | S | 显式兼容选项（Loimi 以配置 revision 表达，文件通道作为迁移适配器） | 地址租约 module |
| `dhcp-hostsdir` | 表 [option.c:322](</home/vcup/projects/dnsmasq/src/option.c#L322>) | 无 | **启动 + SIGHUP + inotify 自动** | S | 显式兼容选项 | 地址租约 module |
| `read-ethers` | 表 [option.c:271](</home/vcup/projects/dnsmasq/src/option.c#L271>)；`OPT_ETHERS`；运行 [dhcp.c:924-960](</home/vcup/projects/dnsmasq/src/dhcp.c#L924-L960>) | 关（`ETHERSFILE`=`/etc/ethers` [config.h:50](</home/vcup/projects/dnsmasq/src/config.h#L50>) 仅在此开关打开时读取） | **启动 + SIGHUP** | S | 明确不支持（`/etc/ethers` 是宿主全局文件，与 Loimi 配置所有权冲突）；**待用户确认** | — |

### 1.4 F4 option 发送三档与选项源（6）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-option` | 表 [option.c:229](</home/vcup/projects/dnsmasq/src/option.c#L229>)；`flags=0` [option.c:4315-4319](</home/vcup/projects/dnsmasq/src/option.c#L4315-L4319>)；解析 [option.c:1456-2000](</home/vcup/projects/dnsmasq/src/option.c#L1456-L2000>) | 无（仅库内默认：router=context->router、dns-server=本机 [rfc2131.c:2800-2814](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2800-L2814>)） | 启动 | S + **W**（转引[版图 §2.2 与 §3.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L83>)） | 照搬语义 + **规范修正**（编码错误显式失败，见 §4-B1） | DHCP Boot Coordination（typed option compiler） |
| `dhcp-option-force` | 表 [option.c:310](</home/vcup/projects/dnsmasq/src/option.c#L310>)；`DHOPT_FORCE` [dnsmasq.h:975](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L975>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-option-pxe` | 表 [option.c:311](</home/vcup/projects/dnsmasq/src/option.c#L311>)；`DHOPT_PXE_OPT` [dnsmasq.h:986](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L986>) | 无 | 启动 | S + **W**（转引[版图 §3.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L356-L398>)：封装形式外泄给非 PXE、arch 1 漏发） | **规范修正**（见 §4-B2） | DHCP Boot Coordination |
| `dhcp-optsfile` | 表 [option.c:321](</home/vcup/projects/dnsmasq/src/option.c#L321>)，同 [option.c:2405-2430](</home/vcup/projects/dnsmasq/src/option.c#L2405-L2430>) | 无 | **启动 + SIGHUP** | S | 显式兼容选项 | 同上 |
| `dhcp-optsdir` | 表 [option.c:323](</home/vcup/projects/dnsmasq/src/option.c#L323>) | 无 | **启动 + SIGHUP + inotify 自动** | S | 显式兼容选项 | 同上 |
| `dhcp-no-override` | 表 [option.c:324](</home/vcup/projects/dnsmasq/src/option.c#L324>)；`OPT_NO_OVERRIDE` [dnsmasq.h:249](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L249>) | 关（默认**会**把 bootfile/sname 搬进 option 67/66 以腾出 `file`/`sname` 字段做 option overload） | 启动 | S | 需转换（overload 是报文预算策略，不是布尔偏好，见 §2.4） | DHCP Boot Coordination（报文预算） |

### 1.5 F5 匹配与 tag 体系（10）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-match` | 表 [option.c:329](</home/vcup/projects/dnsmasq/src/option.c#L329>)；`DHOPT_MATCH`；校验 [option.c:1969-1974](</home/vcup/projects/dnsmasq/src/option.c#L1969-L1974>)；运行 [rfc2131.c:437-480](</home/vcup/projects/dnsmasq/src/rfc2131.c#L437-L480>) | 无 | 启动 | S + **W**（转引[版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L310-L321>)：option 61 前缀匹配而非列表扫描） | 照搬语义 + 新增语义（结构化匹配器 + 命中原因） | DHCP Boot Coordination（判据） |
| `dhcp-mac` | 表 [option.c:287](</home/vcup/projects/dnsmasq/src/option.c#L287>)；运行 [rfc2131.c:269-278](</home/vcup/projects/dnsmasq/src/rfc2131.c#L269-L278>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-vendorclass` | 表 [option.c:273](</home/vcup/projects/dnsmasq/src/option.c#L273>)；运行 [rfc2131.c:503-525](</home/vcup/projects/dnsmasq/src/rfc2131.c#L503-L525>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-userclass` | 表 [option.c:274](</home/vcup/projects/dnsmasq/src/option.c#L274>)；RFC 3004 计数位清零 [rfc2131.c:490-505](</home/vcup/projects/dnsmasq/src/rfc2131.c#L490-L505>) | 无 | 启动 | S | 照搬语义 + 新增语义（非 RFC 3004 退回子串匹配须可观测） | 同上 |
| `dhcp-circuitid` | 表 [option.c:315](</home/vcup/projects/dnsmasq/src/option.c#L315>)；运行 [rfc2131.c:925-940](</home/vcup/projects/dnsmasq/src/rfc2131.c#L925-L940>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-remoteid` | 表 [option.c:316](</home/vcup/projects/dnsmasq/src/option.c#L316>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-subscrid` | 表 [option.c:317](</home/vcup/projects/dnsmasq/src/option.c#L317>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `dhcp-name-match` | 表 [option.c:330](</home/vcup/projects/dnsmasq/src/option.c#L330>)；解析 [option.c:4321-4345](</home/vcup/projects/dnsmasq/src/option.c#L4321-L4345>)；运行 [rfc2131.c:775-798](</home/vcup/projects/dnsmasq/src/rfc2131.c#L775-L798>) | 无 | 启动 | S | 照搬语义 | 同上 |
| `tag-if` | 表 [option.c:345](</home/vcup/projects/dnsmasq/src/option.c#L345>)；解析 [option.c:4242-4308](</home/vcup/projects/dnsmasq/src/option.c#L4242-L4308>)；运行 [dhcp-common.c:112-129](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L112-L129>) | 无 | 启动 | S | 需转换（表达式求值顺序+通配进 Loimi 规则语义） | DHCP Boot Coordination（规则编译） |
| `dhcp-ignore` | 表 [option.c:275](</home/vcup/projects/dnsmasq/src/option.c#L275>)；运行 [rfc2131.c:850-853](</home/vcup/projects/dnsmasq/src/rfc2131.c#L850-L853>) | 无（不忽略任何） | 启动 | S | 照搬语义 | DHCP Boot Coordination（`Reject` 结果） |

### 1.6 F6 客户端名字与主机名策略（6 个本账 leaf + 1 个 DNS 交叉引用）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-ignore-names` | 表 [option.c:296](</home/vcup/projects/dnsmasq/src/option.c#L296>)；运行 v4 [rfc2131.c:1686-1693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1686-L1693>)、v6 [rfc3315.c:1575](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1575>) | 无（接受客户端给的名字） | 启动 | S | 照搬语义 | 地址租约 module（名字来源策略） |
| `dhcp-ignore-clid` | 表 [option.c:394](</home/vcup/projects/dnsmasq/src/option.c#L394>)；运行 [rfc2131.c:248](</home/vcup/projects/dnsmasq/src/rfc2131.c#L248>) | 关（默认用 option 61 作身份） | 启动 | S | 显式兼容选项 | 地址租约 module（设备身份选择） |
| `dhcp-generate-names` | 表 [option.c:347](</home/vcup/projects/dnsmasq/src/option.c#L347>)；运行 [rfc2131.c:1695-1711](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1695-L1711>) | 关 | 启动 | S | 照搬语义 | 地址租约 module |
| `dhcp-fqdn` | 表 [option.c:340](</home/vcup/projects/dnsmasq/src/option.c#L340>)；`OPT_DHCP_FQDN`；运行 [auth.c:227](</home/vcup/projects/dnsmasq/src/auth.c#L227>)、[483](</home/vcup/projects/dnsmasq/src/auth.c#L483>)、[512](</home/vcup/projects/dnsmasq/src/auth.c#L512>)、[809](</home/vcup/projects/dnsmasq/src/auth.c#L809>)、[820](</home/vcup/projects/dnsmasq/src/auth.c#L820>) | 关 | 启动 | S | 需转换（DNS 视图语义，跨模型） | DNS 视图（task-3 交叉） |
| `dhcp-client-update` | 表 [option.c:357](</home/vcup/projects/dnsmasq/src/option.c#L357>)；`OPT_FQDN_UPDATE`；运行 [rfc2131.c:713-726](</home/vcup/projects/dnsmasq/src/rfc2131.c#L713-L726>)、[rfc3315.c:485](</home/vcup/projects/dnsmasq/src/rfc3315.c#L485>) | 关 | 启动 | S | 照搬语义 + 新增语义（FQDN 位图变化须可观测） | 地址租约 + DNS |
| `dhcp-ttl` | 表 [option.c:389](</home/vcup/projects/dnsmasq/src/option.c#L389>)；解析 [option.c:3523-3547](</home/vcup/projects/dnsmasq/src/option.c#L3523-L3547>)；运行 [rfc1035.c:1582-1590](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1582-L1590>) | 无（回退 `local-ttl`） | 启动 | S | 需转换（DNS 应答 TTL，跨模型） | DNS 视图（task-3 交叉） |
| dynamic-host（跨模型引用；唯一 leaf 由 DNS 总账记账） | 表 [option.c:395](</home/vcup/projects/dnsmasq/src/option.c#L395>)；解析 [option.c:4904-4966](</home/vcup/projects/dnsmasq/src/option.c#L4904-L4966>)；运行 [network.c:778-788](</home/vcup/projects/dnsmasq/src/network.c#L778-L788>)、[cache.c:1696-1700](</home/vcup/projects/dnsmasq/src/cache.c#L1696-L1700>) | 无 | 启动（地址变化时重算） | S | 需转换（DNS 名字跟随接口地址，跨模型） | DNS 视图 + 接口 |

### 1.7 F7 启动协调：bootfile 与 PXE/ProxyDHCP（4）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-boot` | 表 [option.c:230](</home/vcup/projects/dnsmasq/src/option.c#L230>)；解析 [option.c:4347-4394](</home/vcup/projects/dnsmasq/src/option.c#L4347-L4394>)；选择 `find_boot()` [rfc2131.c:2565-2580](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2565-L2580>)；写入 [rfc2131.c:2676-2725](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2676-L2725>) | 无（不写 `file`/`sname`/`siaddr`） | 启动 | S + **W**（转引[版图 §3.1 表](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L198-L208>)：55 含/不含 67 与无 55 四种组合） | 照搬语义 + 新增语义（artifact 引用与来源） | DHCP Boot Coordination（`DhcpBoot` 角色） |
| `pxe-prompt` | 表 [option.c:342](</home/vcup/projects/dnsmasq/src/option.c#L342>)；解析 [option.c:4423-4459](</home/vcup/projects/dnsmasq/src/option.c#L4423-L4459>) | 无（内部默认 255=无限等待，[rfc2131.c:2516-2520](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2516-L2520>)） | 启动 | S | 照搬语义 | DHCP Boot Coordination（PXE menu） |
| `pxe-service` | 表 [option.c:343](</home/vcup/projects/dnsmasq/src/option.c#L343>)；解析 [option.c:4461-4535](</home/vcup/projects/dnsmasq/src/option.c#L4461-L4535>)；菜单构造 [rfc2131.c:2437-2555](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2437-L2555>) | 无（自动编号从 32768 起，[option.c:4467](</home/vcup/projects/dnsmasq/src/option.c#L4467>)、[option.c:4504](</home/vcup/projects/dnsmasq/src/option.c#L4504>)） | 启动 | S + **W**（转引[版图 §3.8](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L420-L446>)：三个硬前提） | 照搬语义 + 新增语义（显式编号，不吃自动编号坑） | DHCP Boot Coordination（`PxeMenu` 角色） |
| `dhcp-pxe-vendor` | 表 [option.c:318](</home/vcup/projects/dnsmasq/src/option.c#L318>)；解析 [option.c:4716-4727](</home/vcup/projects/dnsmasq/src/option.c#L4716-L4727>)；匹配 [rfc2131.c:2582-2602](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2582-L2602>)；默认值 [option.c:6207-6212](</home/vcup/projects/dnsmasq/src/option.c#L6207-L6212>) | `PXEClient`（[dnsmasq.h:1010](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L1010>)） | 启动 | S | 照搬语义（但改为可诊断的前缀集合） | DHCP Boot Coordination（PXE 识别） |

### 1.8 F8 纯 BOOTP（1）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `bootp-dynamic` | 表 [option.c:286](</home/vcup/projects/dnsmasq/src/option.c#L286>)；解析 [option.c:4659-4700](</home/vcup/projects/dnsmasq/src/option.c#L4659-L4700>)；运行 [rfc2131.c:661-668](</home/vcup/projects/dnsmasq/src/rfc2131.c#L661-L668>) | 无（**关**：BOOTP 未配 `bootp-dynamic` 时只服务 `dhcp-host` 里钉死的地址，否则报 `no address configured`） | 启动 | S | **明确不支持**（纯 BOOTP 交换形态）——须理由 + 用户确认，见 §2.8 | 需裁定：地址租约 或 不承担 |

### 1.9 F9 租约存储、事件与脚本（8）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-leasefile` | 表 [option.c:225](</home/vcup/projects/dnsmasq/src/option.c#L225>)；解析 [option.c:2383-2385](</home/vcup/projects/dnsmasq/src/option.c#L2383-L2385>) | `LEASEFILE`=`/var/lib/misc/dnsmasq.leases`（Linux，[config.h:211-221](</home/vcup/projects/dnsmasq/src/config.h#L211-L221>)），仅在有 DHCP/DHCPv6 时填默认 [dnsmasq.c:152-156](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L152-L156>) | 启动 | S | 需转换（Loimi 自有持久化，不沿用文本格式） | 地址租约 module（持久化） |
| `dhcp-lease` | 表 [option.c:226](</home/vcup/projects/dnsmasq/src/option.c#L226>)——**与 `dhcp-leasefile` 同为字符 `'l'` 的别名**，无独立语义 | 同上 | 启动 | S | 明确不支持（别名不单独建模） | — |
| `leasefile-ro` | 表 [option.c:292](</home/vcup/projects/dnsmasq/src/option.c#L292>)；`OPT_LEASE_RO`；运行 [lease.c:172-196](</home/vcup/projects/dnsmasq/src/lease.c#L172-L196>) | 关（正常读写租约文件） | 启动 | S | 显式兼容选项 | 地址租约 module（外部持久化接管） |
| `dhcp-script` | 表 [option.c:289](</home/vcup/projects/dnsmasq/src/option.c#L289>)；解析 [option.c:2388-2402](</home/vcup/projects/dnsmasq/src/option.c#L2388-L2402>)；fork [dnsmasq.c:727-737](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L727-L737>)；执行 [helper.c:678-683](</home/vcup/projects/dnsmasq/src/helper.c#L678-L683>) | 无（不执行脚本） | 启动 | S | 需转换（Loimi 用内部事件订阅，不用外部 shell） | 事件 module |
| `dhcp-scriptuser` | 表 [option.c:337](</home/vcup/projects/dnsmasq/src/option.c#L337>)；解析 [option.c:2877-2879](</home/vcup/projects/dnsmasq/src/option.c#L2877-L2879>)；运行 [dnsmasq.c:474-490](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L474-L490>) | 无（继承 dnsmasq 自身 uid） | 启动 | S | 明确不支持（Loimi 无外部脚本，无此隔离面） | — |
| `dhcp-luascript` | 表 [option.c:358](</home/vcup/projects/dnsmasq/src/option.c#L358>)；需 `HAVE_LUASCRIPT`（默认**未编译**，[config.h:201](</home/vcup/projects/dnsmasq/src/config.h#L201>)） | 无 | 启动 | S（含编译默认关） | 明确不支持（理由：Lua 脚本面与 Rust 插件模型冲突） | — |
| `script-on-renewal` | 表 [option.c:293](</home/vcup/projects/dnsmasq/src/option.c#L293>)；`OPT_LEASE_RENEW`；运行 [lease.c:1285-1289](</home/vcup/projects/dnsmasq/src/lease.c#L1285-L1289>) | 关（仅在租约新增/变更/删除时触发） | 启动 | S | 照搬语义（作为事件过滤条件） | 事件 module |
| `script-arp` | 表 [option.c:388](</home/vcup/projects/dnsmasq/src/option.c#L388>)；`OPT_SCRIPT_ARP`；运行 [arp.c:218-219](</home/vcup/projects/dnsmasq/src/arp.c#L218-L219>)、[232-233](</home/vcup/projects/dnsmasq/src/arp.c#L232-L233>) | 关 | 启动 | S | 新增语义（ARP 变化作为独立事件源，不由参考实现的存在与否决定） | 网络观察（本地 ARP 表） |

### 1.10 F10 LEASEQUERY（1）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `leasequery` | 表 [option.c:404](</home/vcup/projects/dnsmasq/src/option.c#L404>)；解析 [option.c:2933-2941](</home/vcup/projects/dnsmasq/src/option.c#L2933-L2941>) + [2977-2981](</home/vcup/projects/dnsmasq/src/option.c#L2977-L2981>)；运行 [rfc2131.c:1068-1085](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1068-L1085>) | 关（不答 LEASEQUERY） | 启动 | S | 显式兼容选项 | 地址租约 module（查询面） |

### 1.11 F11 relay 与代理（3）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-relay` | 表 [option.c:381](</home/vcup/projects/dnsmasq/src/option.c#L381>)；解析 [option.c:4729-4807](</home/vcup/projects/dnsmasq/src/option.c#L4729-L4807>)；v4 上行 [rfc2131.c:3058-3200](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3058-L3200>)、v4 回包 [rfc2131.c:3227](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3227>)；v6 上行 [rfc3315.c:2163](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2163>)、v6 回包 [rfc3315.c:2265](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2265>) | 无 | 启动 | S | 照搬语义 + 规范修正（option 82 回显/剥离按 [requirements:33](</home/vcup/projects/loimi/docs/requirements.md#L33>)） | DHCP relay adapter |
| `dhcp-split-relay` | 表 [option.c:382](</home/vcup/projects/dnsmasq/src/option.c#L382>)；同解析；split 分支 [rfc2131.c:3102-3135](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3102-L3135>) | 无 | 启动 | S | 照搬语义 | DHCP relay adapter |
| `dhcp-proxy` | 表 [option.c:346](</home/vcup/projects/dnsmasq/src/option.c#L346>)；解析 [option.c:4703-4714](</home/vcup/projects/dnsmasq/src/option.c#L4703-L4714>)；运行 [rfc2131.c:855-871](</home/vcup/projects/dnsmasq/src/rfc2131.c#L855-L871>) | 关（server-id 用本机地址） | 启动 | S | 显式兼容选项（RFC 5107 的替代品，不是标准机制） | DHCP relay adapter（server-id 策略） |

### 1.12 F12 DHCPv6 与 RA（5）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `dhcp-duid` | 表 [option.c:360](</home/vcup/projects/dnsmasq/src/option.c#L360>)；解析 [option.c:4857-4867](</home/vcup/projects/dnsmasq/src/option.c#L4857-L4867>)；生成 [dhcp6.c:617-647](</home/vcup/projects/dnsmasq/src/dhcp6.c#L617-L647>)；持久化 [lease.c:332-337](</home/vcup/projects/dnsmasq/src/lease.c#L332-L337>)、读回 [lease.c:48-54](</home/vcup/projects/dnsmasq/src/lease.c#L48-L54>) | 无（`DUID-EN` 需显式；否则自动生成并存入租约库） | 启动 | S | 照搬语义 + 新增语义（DUID 存在期必须可查） | DHCPv6 地址服务 |
| `enable-ra` | 表 [option.c:359](</home/vcup/projects/dnsmasq/src/option.c#L359>)；`OPT_RA`；运行 [dnsmasq.c:290-303](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L290-L303>) | 关（但 `dhcp-range` 的 `ra-only`/`slaac`/`ra-names`/`ra-stateless` 会**独立**置 `CONTEXT_RA` 使 `doing_ra=1`） | 启动 | S | 照搬语义 | DHCPv6/RA module |
| `ra-param` | 表 [option.c:383](</home/vcup/projects/dnsmasq/src/option.c#L383>)；解析 [option.c:4814-4854](</home/vcup/projects/dnsmasq/src/option.c#L4814-L4854>)；计算 [radv.c:997-1035](</home/vcup/projects/dnsmasq/src/radv.c#L997-L1035>)；匹配 [radv.c:986-995](</home/vcup/projects/dnsmasq/src/radv.c#L986-L995>) | interval 600s（clamp 4–1800）、lifetime=3×interval（clamp ≤9000）、prio=0、mtu=0 [radv.c:997-1035](</home/vcup/projects/dnsmasq/src/radv.c#L997-L1035>) | 启动 | S | 照搬语义 + 新增语义（MTU 指向另一接口须显式声明为跨接口依赖） | DHCPv6/RA module |
| `quiet-dhcp6` | 表 [option.c:385](</home/vcup/projects/dnsmasq/src/option.c#L385>)；`OPT_QUIET_DHCP6` [dnsmasq.h:262](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L262>) | 关（常规 DHCPv6 日志开） | 启动 | S | 照搬语义 | 运维/观测 |
| `quiet-ra` | 表 [option.c:386](</home/vcup/projects/dnsmasq/src/option.c#L386>)；`OPT_QUIET_RA` [dnsmasq.h:263](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L263>) | 关 | 启动 | S | 照搬语义 | 运维/观测 |

### 1.13 F13 TFTP 交付（12）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `enable-tftp` | 表 [option.c:297](</home/vcup/projects/dnsmasq/src/option.c#L297>)；解析 [option.c:2890-2926](</home/vcup/projects/dnsmasq/src/option.c#L2890-L2926>)；socket [network.c:246](</home/vcup/projects/dnsmasq/src/network.c#L246>)、[1108-1127](</home/vcup/projects/dnsmasq/src/network.c#L1108-L1127>) | 关 | 启动 | S + **W**（报文级：`cases/tftp-run.py` 45 用例 × 3 轮 `--all --slow` 全跑 45/45 PASS，构建 `dhcpv4pxe`=`123ea6d6…c60cca`；RRQ 时序/逐块字节、OACK 四选项协商与钳制、超时重传、`ERR_TID`、路径与权限三身份均已发过包，见[TFTP 交付实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)。原转引的[版图 §2.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L126-L143>)「本轮没有发起过 TFTP 请求」只描述版图写作时点，已被本轮实验取代；真实固件读盘、跨 NAT、`netascii`、块号回绕、服务端 I/O 错误注入仍 U） | 照搬语义 | TFTP artifact adapter |
| `tftp-root` | 表 [option.c:301](</home/vcup/projects/dnsmasq/src/option.c#L301>)；解析 [option.c:3634-3645](</home/vcup/projects/dnsmasq/src/option.c#L3634-L3645>)；启动检查 [dnsmasq.c:826-853](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L826-L853>) | 无（不限制子树） | 启动 | S | 照搬语义 | TFTP adapter |
| `tftp-secure` | 表 [option.c:298](</home/vcup/projects/dnsmasq/src/option.c#L298>)；`OPT_TFTP_SECURE`；运行 [tftp.c:569-576](</home/vcup/projects/dnsmasq/src/tftp.c#L569-L576>) | 关（但 root 运行时**无条件**要求 `S_IROTH`，[tftp.c:568-573](</home/vcup/projects/dnsmasq/src/tftp.c#L568-L573>)） | 启动 | S | 规范修正（权限判据改为显式 artifact store 策略，见 §4-B5） | TFTP adapter |
| `tftp-unique-root` | 表 [option.c:300](</home/vcup/projects/dnsmasq/src/option.c#L300>)；解析 [option.c:3663-3671](</home/vcup/projects/dnsmasq/src/option.c#L3663-L3671>)；运行 [tftp.c:441-470](</home/vcup/projects/dnsmasq/src/tftp.c#L441-L470>) | 无 | 启动 | S | 显式兼容选项 | TFTP adapter |
| `tftp-max` | 表 [option.c:302](</home/vcup/projects/dnsmasq/src/option.c#L302>)；运行 [tftp.c:276](</home/vcup/projects/dnsmasq/src/tftp.c#L276>)；上限钳制 [dnsmasq.c:1082-1092](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1082-L1092>) | `TFTP_MAX_CONNECTIONS`=50 [config.h:55](</home/vcup/projects/dnsmasq/src/config.h#L55>)，赋值 [option.c:5979](</home/vcup/projects/dnsmasq/src/option.c#L5979>)，**会被 fd 预算静默下调** | 启动 | S | 照搬语义 + 规范修正（钳制须可观测，见 §4-B6） | TFTP adapter（容量预算） |
| `tftp-mtu` | 表 [option.c:303](</home/vcup/projects/dnsmasq/src/option.c#L303>)；运行 [tftp.c:108-109](</home/vcup/projects/dnsmasq/src/tftp.c#L108-L109>)、[238-245](</home/vcup/projects/dnsmasq/src/tftp.c#L238-L245>) | 0=按接口 MTU | 启动 | S | 照搬语义 | TFTP adapter |
| `tftp-no-blocksize` | 表 [option.c:312](</home/vcup/projects/dnsmasq/src/option.c#L312>)；运行 [tftp.c:385](</home/vcup/projects/dnsmasq/src/tftp.c#L385>) | 关（协商 blksize） | 启动 | S | 显式兼容选项 | TFTP adapter |
| `tftp-no-fail` | 表 [option.c:299](</home/vcup/projects/dnsmasq/src/option.c#L299>)；运行 [dnsmasq.c:831](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L831>)、[847](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L847>) | 关（root 不可访问即退出） | 启动 | S | 规范修正（见 §4-B7） | TFTP adapter（启动失败策略） |
| `tftp-port-range` | 表 [option.c:325](</home/vcup/projects/dnsmasq/src/option.c#L325>)；解析 [option.c:3648-3661](</home/vcup/projects/dnsmasq/src/option.c#L3648-L3661>)；运行 [tftp.c:55](</home/vcup/projects/dnsmasq/src/tftp.c#L55>)、[342-345](</home/vcup/projects/dnsmasq/src/tftp.c#L342-L345>) | 0（临时端口） | 启动 | S | 显式兼容选项 | 资源协调（端口区间占用） |
| `tftp-single-port` | 表 [option.c:305](</home/vcup/projects/dnsmasq/src/option.c#L305>)；运行 [tftp.c:248](</home/vcup/projects/dnsmasq/src/tftp.c#L248>)、[311](</home/vcup/projects/dnsmasq/src/tftp.c#L311>)、[334](</home/vcup/projects/dnsmasq/src/tftp.c#L334>) | 关 | 启动 | S | 显式兼容选项（man 自认**不严格符合 RFC**，[man:2277-2281](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2277-L2281>)） | TFTP adapter |
| `tftp-lowercase` | 表 [option.c:304](</home/vcup/projects/dnsmasq/src/option.c#L304>)；运行 [tftp.c:429-430](</home/vcup/projects/dnsmasq/src/tftp.c#L429-L430>) | 关 | 启动 | S | 显式兼容选项 | TFTP adapter |
| `quiet-tftp` | 表 [option.c:398](</home/vcup/projects/dnsmasq/src/option.c#L398>)；运行 [tftp.c:890](</home/vcup/projects/dnsmasq/src/tftp.c#L890>) | 关（仅抑制 `ERR_FNF`） | 启动 | S | 照搬语义 | 运维/观测 |

### 1.14 F14 日志、端口与运维开关（3）

| 选项 | 源码入口 | 默认 | 生效期 | 证据 | 取用判据 | Loimi 归属 |
| --- | --- | --- | --- | --- | --- | --- |
| `quiet-dhcp` | 表 [option.c:384](</home/vcup/projects/dnsmasq/src/option.c#L384>)；`OPT_QUIET_DHCP` [dnsmasq.h:261](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L261>)；运行 [rfc2131.c:1921](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1921>) | 关 | 启动 | S | 照搬语义（`log-dhcp` 覆盖它，见 §2.14） | 运维/观测 |
| `log-dhcp` | 表 [option.c:313](</home/vcup/projects/dnsmasq/src/option.c#L313>)；`OPT_LOG_OPTS` [dnsmasq.h:247](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L247>)；运行 `log_tags()` [dhcp-common.c:265-288](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L265-L288>) | 关 | 启动 | S | 照搬语义 + 新增语义（结构化事件替代文本日志） | 运维/观测 |
| `dhcp-alternate-port` | 表 [option.c:336](</home/vcup/projects/dnsmasq/src/option.c#L336>)；解析 [option.c:4642-4657](</home/vcup/projects/dnsmasq/src/option.c#L4642-L4657>) | 67/68（[dhcp-protocol.h:16-17](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L16-L17>)）、无参时 1067/1068（[dhcp-protocol.h:18-19](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L18-L19>)） | 启动 | S | 明确不支持（测试用旁路；Loimi 的 listener 身份按 bind tuple + 角色，不由端口定义，见[资源设计 §2.4.5](</home/vcup/projects/loimi/docs/models/resources/design.md#L147-L153>)）；**待用户确认** | — |

---

## 2. 逐族语义说明

### 2.1 F1 地址分配

**S。**`dhcp-range` 是唯一同时决定"哪个地址段可发"和"租期多长"的选项，解析器在 [option.c:3747-4003](</home/vcup/projects/dnsmasq/src/option.c#L3747-L4003>) 内一次性识别 v4/v6 并写入 `struct dhcp_context`。要点：

- v4 有 4 个模式位：`static` → `CONTEXT_STATIC`、`proxy` → `CONTEXT_PROXY`（[option.c:3806-3809](</home/vcup/projects/dnsmasq/src/option.c#L3806-L3809>)）。**`proxy` 是上下文标志，不是"代理整个 DHCP"**，语义见 §2.7。
- v6 有 6 个模式关键字：`static`/`ra-only`/`slaac`/`ra-names`/`ra-advrouter`/`ra-stateless`/`off-link`（[option.c:3855-3871](</home/vcup/projects/dnsmasq/src/option.c#L3855-L3871>)），加 `constructor:<if>` 模板（[option.c:3872-3876](</home/vcup/projects/dnsmasq/src/option.c#L3872-L3876>)）。`ra-stateless` 同时置 `CONTEXT_RA_STATELESS | CONTEXT_DHCP | CONTEXT_RA`——**这是"一个 range 同时产生两个协议面"的典型**。
- 租期后缀 `s/m/h/d/w` 与 `infinite`/`deprecated`（[option.c:3950-3997](</home/vcup/projects/dnsmasq/src/option.c#L3950-L3997>)）。`< 120` 被**静默抬到 120**（[option.c:3994-3997](</home/vcup/projects/dnsmasq/src/option.c#L3994-L3997>)），注释点名 Apple 客户端；这是**静默改写管理员输入**，登记为 §4-B8。
- `dhcp-authoritative`（`OPT_AUTHORITATIVE`）改变的是**无租约时是否应答**，不是"是否是权威 DNS"：INIT-REBOOT 无租约时默认 `return 0`，置位后继续（[rfc2131.c:1456-1474](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1456-L1474>)）；v6 REBIND 无租约时置位后可现分配（[rfc3315.c:967-975](</home/vcup/projects/dnsmasq/src/rfc3315.c#L967-L975>)），并影响 PREFERENCE 值（255 vs 0，[rfc3315.c:786-791](</home/vcup/projects/dnsmasq/src/rfc3315.c#L786-L791>)）。
- `no-ping` 关掉 `do_icmp_ping()`（[dhcp.c:769-818](</home/vcup/projects/dnsmasq/src/dhcp.c#L769-L818>)），该函数还有**缓存与限流**：缓存 `PING_CACHE_TIME`=30s，且最近 30s 内已做满 60% 探测就进入"高负载模式"直接返回"未占用"（[dhcp.c:775-795](</home/vcup/projects/dnsmasq/src/dhcp.c#L775-L795>)）。**这意味着"地址可用"在负载下可能根本没探测过。**

`dhcp-reply-delay` 走 `delay_dhcp()`（[dnsmasq.c:2431-2511](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2431-L2511>)），期间**只服务 DNS/TFTP 事件，对信号与后续 DHCP 报文失聪**（源码注释明写）。这不只是"慢一点"，是**可达性窗口**，见 §5-4。

`shared-network` 的语义是"再给这个 context 认一个共享广播域地址"，v4 在 [dhcp.c:601-620](</home/vcup/projects/dnsmasq/src/dhcp.c#L601-L620>)、v6 在 [dhcp6.c:426-440](</home/vcup/projects/dnsmasq/src/dhcp6.c#L426-L440>)。**这是 Loimi 资源模型里"广播域"维度的现成需求来源**：资源设计已指出广播域校验是 U（[资源设计 §2.4.4](</home/vcup/projects/loimi/docs/models/resources/design.md#L139-L145>)），dnsmasq 用一条配置项手工声明它，说明"存在这种拓扑、需要被表达"，但**不能**把"手工声明"照搬成 Loimi 的接口。

`bridge-interface` 是同一问题的另一种（更差的）表达：把别名接口的报文**伪造成**来自主接口（[dhcp.c:272-292](</home/vcup/projects/dnsmasq/src/dhcp.c#L272-L292>) 会改写 `ifr.ifr_name` 与 `iface_index`）。它**丢失了真实入接口身份**。Loimi 有接口存在期与广播域概念，不需要这种伪造；列为"明确不支持"。

### 2.2 F2 监听面与接口选择

**S。**三个 `no-*-interface` 共用一个解析分支，但标志位的写法**反直觉**：

```c
new->flags = INAME_4 | INAME_6;              // 先置两族
if (option == LOPT_NO_DHCP6) new->flags &= ~INAME_4;   // 清另一族
if (option == LOPT_NO_DHCP4) new->flags &= ~INAME_6;
```

（[option.c:2904](</home/vcup/projects/dnsmasq/src/option.c#L2904>)、[2917-2920](</home/vcup/projects/dnsmasq/src/option.c#L2917-L2920>)）即 `--no-dhcpv6-interface` 保留的是 `INAME_6` 位。运行期按位比对：v4 [dhcp.c:329-331](</home/vcup/projects/dnsmasq/src/dhcp.c#L329-L331>)、v6 [dhcp6.c:186-189](</home/vcup/projects/dnsmasq/src/dhcp6.c#L186-L189>)、RA [radv.c:188-191](</home/vcup/projects/dnsmasq/src/radv.c#L188-L191>)、TFTP 要求两位**都在**（[tftp.c:227-230](</home/vcup/projects/dnsmasq/src/tftp.c#L227-L230>)，即只有 `no-dhcp-interface` 才同时排除 TFTP）。这四处是**四套不同的比对条件**，读代码时必须逐个确认，不能按名字推断。

**对 Loimi 的含义**：接口范围是**每个角色 claim 的属性**，不是全局开关。资源设计已按 `(namespace, interface incarnation, family, role)` 建模（[资源设计 §2.4.2](</home/vcup/projects/loimi/docs/models/resources/design.md#L108-L120>)）；dnsmasq 的四套比对正好说明"同一接口名在不同角色下结论不同"是真实需求。

### 2.3 F3 静态登记与三种更新通道

**S。**`dhcp-host` 的字段集（MAC / client-id / IP / 租期 / hostname / `set:` / `tag:` / `id:*` / v6 地址与 IAID）在 [option.c:4006-4240](</home/vcup/projects/dnsmasq/src/option.c#L4006-L4240>)。两处值得单独记：

- **同一 IP 出现在两条 `dhcp-host` 里直接拒绝配置**，注释写明原因："DISCOVER 会给其中一个地址，REQUEST 会被另一个 NAK → 协议环"（[option.c:4143-4154](</home/vcup/projects/dnsmasq/src/option.c#L4143-L4154>)）。这是**显式失败**的好例子，可直接作为 Loimi 配置校验的判据来源。
- `read-ethers` 读的是**编译期固定路径** `/etc/ethers`（[dhcp.c:926](</home/vcup/projects/dnsmasq/src/dhcp.c#L926>)），SIGHUP 时会先删掉上一轮 `CONFIG_FROM_ETHERS` 条目再重读（[dhcp.c:944-959](</home/vcup/projects/dnsmasq/src/dhcp.c#L944-L959>)）。这是**宿主全局文件**，与 Loimi 的配置所有权模型冲突。

**三条更新通道必须分开（这是既有研究 §2.7 的结论，这里补源码证据）：**

| 通道 | 覆盖对象 | 源码证据 | 语义限制 |
| --- | --- | --- | --- |
| 重启才生效 | `opts[]` 表里的一切（含 `dhcp-range`、`pxe-service`、`enable-tftp`、`dhcp-alternate-port`…） | man 明写 "SIGHUP does NOT re-read the configuration file"（[man:2373-2374](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2373-L2374>)） | 改这些**必须重启进程** |
| SIGHUP 重读 | `dhcp-hostsfile`、`dhcp-optsfile`、`/etc/ethers`、`/etc/hosts`、`*dir` | `clear_cache_and_reload()` [dnsmasq.c:1845-1870](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1845-L1870>) → `reread_dhcp()` [option.c:5906-5943](</home/vcup/projects/dnsmasq/src/option.c#L5906-L5943>) + `dhcp_read_ethers()` | 只清 `DHOPT_BANK`/`CONFIG_BANK` 标记的条目（[option.c:5862-5895](</home/vcup/projects/dnsmasq/src/option.c#L5862-L5895>)），命令行/主配置来的条目**不受影响** |
| inotify 自动 | `dhcp-hostsdir`、`dhcp-optsdir`、`hostsdir` | `set_dynamic_inotify()` [inotify.c:193-278](</home/vcup/projects/dnsmasq/src/inotify.c#L193-L278>)、`inotify_check()` [inotify.c:280-385](</home/vcup/projects/dnsmasq/src/inotify.c#L280-L385>)；man [1308-1318](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1308-L1318>) | **只增不减**：man 明写文件删除后条目仍留到 SIGHUP 或重启（[man:1312-1314](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1312-L1314>)）；inotify 侧 `IN_DELETE` 只在 hosts 分支处理（[inotify.c:319-346](</home/vcup/projects/dnsmasq/src/inotify.c#L319-L346>)），DHCP 分支显式 `!(in->mask & IN_DELETE)`（[inotify.c:349](</home/vcup/projects/dnsmasq/src/inotify.c#L349>)） |

**陷阱：**把三者合并成"热重载"会**同时错报能力与错报失败**。Loimi 的合同必须逐项声明某配置的生效通道；`dhcp-hostsdir` 的"删除不生效"是**规范修正**候选（§4-B9）。

### 2.4 F4 option 发送三档、option 55 与报文预算

**S。**三个选项走同一个解析函数，只在 flags 上分叉（[option.c:4310-4319](</home/vcup/projects/dnsmasq/src/option.c#L4310-L4319>)）：

| 选项 | flag | 发送条件 |
| --- | --- | --- |
| `dhcp-option` | 0 | tag 命中 **且** 客户端 option 55 里含该号；**option 55 缺席时全部发送** |
| `dhcp-option-force` | `DHOPT_FORCE` | tag 命中即发，**不看 option 55** |
| `dhcp-option-pxe` | `DHOPT_PXE_OPT` | tag 命中 且 `pxe_ok()` 允许 **且** 仍受 option 55 约束（**只有 `encap:` 形式能绕过**，见 §2.7） |

**"无 option 55 就全发"在 `in_list()` 里：**

```c
   /* If no requested options, send everything, not nothing. */
  if (!list) return 1;
```

（[rfc2131.c:2245-2258](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2245-L2258>)）这是**与直觉相反且常被配错**的一条：省略 option 55 的客户端（老 BOOTP 风格、部分路由器）会收到**全部**已配置 option，而不是"什么都不发"。

**发送顺序与门控（`do_options()` 主体，[rfc2131.c:2869-2930](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2869-L2930>)）**依次是：tag 命中 → option 55 约束 → **保留 option 跳过** → `sname`/`file` 已写则不重复 → 零长度默认项的"删除"语义 → PXE 时跳过 option 60 → 发送 → `handle_encap()`。

**保留 option 的精确名单（更正 C-01）**：

- 硬跳过：81 `CLIENT_FQDN`、57 `MAXMESSAGE`、52 `OVERLOAD`、0 `PAD`、255 `END`、58 `T1`、59 `T2`（[rfc2131.c:2881-2889](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2881-L2889>)）
- 条件跳过：66 `SNAME`（若已由 `dhcp-boot` 写入）、67 `FILENAME`（同上）——[rfc2131.c:2891-2895](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2891-L2895>)
- 零长度特殊语义：1/28/3/6/15/12 配 `len==0` 表示"**不要发这个 option**"，不是"发零长度"（[rfc2131.c:2897-2907](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2897-L2907>)）
- PXE 客户端跳过 option 60（[rfc2131.c:2909-2911](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2909-L2911>)）

**53/54 不在名单里**，因为它们在配置层就被挡住了：数字形式 `dhcp-option=53,1` 因 `opt_len==0` 走"按值猜长度"分支被判 `dhcp-option too long`；具名形式 `option:message-type` 因 `opttab` 标 `OT_INTERNAL` 被 `lookup_dhcp_opt` 路径拒绝（[option.c:1488-1497](</home/vcup/projects/dnsmasq/src/option.c#L1488-L1497>)、[dhcp-common.c:683-684](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L683-L684>)）。**但这不是统一校验**：54 用 `1.2.3.4` 写法可通过、51/58/59 数字形式可通过（`len` 从表里推断出来）。**"哪些保留 option 何时被拒"取决于该号在 `opttab` 里有没有类型**，是一张**偶然的**矩阵，不是设计过的校验。

**报文预算与 overload**（`free_space()`，[rfc2131.c:2129-2190](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2129-L2190>)）：
- 空间不足时尝试把 option 溢出到 `file`/`sname` 字段，写 option 52 `OVERLOAD`（[rfc2131.c:2133-2155](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2133-L2155>)）；
- 两处都满了就打日志 `cannot send DHCP/BOOTP option N: no space left in packet` 并**静默放弃该 option**（[rfc2131.c:2178-2179](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2178-L2179>)）；
- `dhcp-no-override` 通过"假装 `file`/`sname` 已占用"来**禁止** overload（[rfc2131.c:2732-2743](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2732-L2743>)），函数末尾再还原（[rfc2131.c:2952-2957](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2952-L2957>)）。

**这是"启动失败最常见却最难查"的一类**：配置合法、日志有一行 warning、客户端拿不到 bootfile。Loimi 必须把它做成**可查询的构建结果**（§4-B3）。

### 2.5 F5 tag 体系

**S。**tag 是 dnsmasq 配置面的事实中心：几乎所有"条件化"都通过 tag 表达。构造顺序（[rfc2131.c:78-562](</home/vcup/projects/dnsmasq/src/rfc2131.c#L78-L562>)）：

1. 接口名本身就是一个 tag（`iface_id.net = iface_name`，[rfc2131.c:110-112](</home/vcup/projects/dnsmasq/src/rfc2131.c#L110-L112>)）；
2. `dhcp-mac` 逐条匹配 MAC（含通配，[rfc2131.c:269-278](</home/vcup/projects/dnsmasq/src/rfc2131.c#L269-L278>)）；
3. `dhcp-match` 按 option 内容匹配（[rfc2131.c:437-480](</home/vcup/projects/dnsmasq/src/rfc2131.c#L437-L480>)），RFC 3925 的 `vi-encap` 有单独展开路径（[rfc2131.c:441-467](</home/vcup/projects/dnsmasq/src/rfc2131.c#L441-L467>)）；
4. `dhcp-userclass` **先把 RFC 3004 计数位清零再匹配**，非 RFC 3004 客户端退化为子串匹配（[rfc2131.c:490-505](</home/vcup/projects/dnsmasq/src/rfc2131.c#L490-L505>)）；
5. `dhcp-vendorclass`/`dhcp-userclass` 对 option 60/77 做**滑动子串**匹配（[rfc2131.c:507-525](</home/vcup/projects/dnsmasq/src/rfc2131.c#L507-L525>)）；
6. `known`/`known-othernet` 自动 tag（[rfc2131.c:546-562](</home/vcup/projects/dnsmasq/src/rfc2131.c#L546-L562>)）；
7. `dhcp-circuitid`/`remoteid`/`subscrid` 只在**有 option 82 时**匹配（[rfc2131.c:925-940](</home/vcup/projects/dnsmasq/src/rfc2131.c#L925-L940>)）；
8. `tag-if` 最后做表达式求值并追加 tag（`run_tag_if()`，[dhcp-common.c:112-129](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L112-L129>)）。

**两处匹配语义不可混用：**

| 函数 | 用于 | 语义 |
| --- | --- | --- |
| `match_netid()` [dhcp-common.c:224-248](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L224-L248>) | tag 集合包含判定 | 支持 `!tag`/`#tag` 取反；`tagnotneeded` 参数决定"无 tag 是否算命中" |
| `match_bytes()` [dhcp-common.c:290-318](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L290-L318>) | option 值匹配 | **含 `:` 的 hex 值走一次性前缀 `memcmp`；不含 `:` 的值才按元素滑动**。这解释[版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L310-L321>) 的实测定论："不跳过 2 字节去找后面的值" |

`option_filter()`（[dhcp-common.c:150-220](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L150-L220>)）是 tri-state 优先级仲裁器：先按无 context tag 标 `DHOPT_TAGOK`，再按带 context tag 的更高优先级覆盖，再补未打 tag 的项，最后去重（后者胜前者，[dhcp-common.c:212-217](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L212-L217>)），并有 `Ignoring duplicate dhcp-option %d` 警告（[dhcp-common.c:209](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L209>)）。**这是"同一 option 号多条配置"的唯一裁决点**，Loimi 必须给出等价的、可解释的优先级合同。

**iPXE 判据问题沿用 [版图 §3.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L329-L355>) 的结论**（175 封装 / 77 user class / 60 vendor 前缀是三个**不等价**判据，且实测存在"只发 user class 就拿到 legacy chainload 文件"的反例）。本文补充源码侧事实：`is_pxe_client()` 只认 option 60 前缀（[rfc2131.c:2582-2602](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2582-L2602>)），对 175/77 **完全没有**内置判断——iPXE 分流在 dnsmasq 里 100% 由配置者用 `--dhcp-match` 拼出。

### 2.6 F6 客户端名字

**S。**名字来源有明确优先级（[rfc2131.c:800-1712](</home/vcup/projects/dnsmasq/src/rfc2131.c#L800-L1712>)）：`dhcp-host` 的 `CONFIG_NAME` > DNS 里已有名字（`host_from_dns()`）> 客户端 option 81 FQDN > 客户端 option 12 hostname > `dhcp-generate-names` 生成。

- `dhcp-ignore-names` 只清除**客户端提供**的名字（`!hostname_auth` 时，[rfc2131.c:1686-1693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1686-L1693>)），配置里的名字不受影响。
- `dhcp-generate-names` 生成 `xx-xx-xx-xx-xx-xx` 形式，最多 80 字节（[rfc2131.c:1695-1711](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1695-L1711>)）。
- `dhcp-fqdn` 影响的是**权威区/正向区里是否只发布 FQDN**（[auth.c:227](</home/vcup/projects/dnsmasq/src/auth.c#L227>)、[512](</home/vcup/projects/dnsmasq/src/auth.c#L512>)、[809](</home/vcup/projects/dnsmasq/src/auth.c#L809>)、[820](</home/vcup/projects/dnsmasq/src/auth.c#L820>)）与租约库里的名字形态（[lease.c:585](</home/vcup/projects/dnsmasq/src/lease.c#L585>)）——**它不是 DHCP 报文选项**，是 DNS 视图语义。
- `dhcp-client-update`（`OPT_FQDN_UPDATE`）改写客户端 option 81 的 S/O/N 位图：置位时设 O+N、清 S；不置位时补 S+O、清 N（[rfc2131.c:713-726](</home/vcup/projects/dnsmasq/src/rfc2131.c#L713-L726>)）。这是**对客户端报文的位级改写**，必须可观测。
- `dhcp-ttl` 与 `dynamic-host` 的落点都在 DNS 侧（[rfc1035.c:1582-1590](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1582-L1590>)、[cache.c:1696-1700](</home/vcup/projects/dnsmasq/src/cache.c#L1696-L1700>)），**属跨模型项**：本文登记"存在于 DHCP 族配置面"，语义归 DNS 视图（task-3 交叉确认）。

`dynamic-host` 的机制值得单独记：它不写静态记录，而是每次接口地址变化时把地址重新绑到名字上（`int_names` 在 [network.c:778-788](</home/vcup/projects/dnsmasq/src/network.c#L778-L788>) 被清空重算）。这是"名字跟随接口地址"的正确需求形态，Loimi 应作为 DNS 视图的一种贡献源，而不是一条静态记录。

### 2.7 F7 启动协调：bootfile、PXE 与 ProxyDHCP

**S。本族的耦合最多，逐条写清。**

#### 2.7.1 `dhcp-boot` 写的是三个字段，不是"一个 bootfile 配置"

`find_boot()` 按 tag 选出一条 `dhcp_boot`（[rfc2131.c:2565-2580](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2565-L2580>)），随后：

- 若客户端 option 55 **含** 67 且未设 `dhcp-no-override` → 写 **option 67**，否则写 **`file` 字段**（[rfc2131.c:2688-2696](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2688-L2696>)）；
- 同理 option 55 含 66 → **option 66**，否则 **`sname` 字段**（[rfc2131.c:2678-2686](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2678-L2686>)）；
- `siaddr` 一律写字段（[rfc2131.c:2698-2701](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2698-L2701>)），来源可以是显式 `next_server`、`tftp_sname` 的 A 记录、或 `context->local`；
- 没有 `dhcp-boot` 时另有回退：若配了 option 67/66 **且** 未请求 **且** 非 force，则把 option 值搬进 `file`/`sname` 字段（[rfc2131.c:2703-2717](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2703-L2717>)）；`option:255`（`server-ip-address`）被用作"只设 siaddr 不用 dhcp-boot"的内部写法（[rfc2131.c:2719-2720](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2719-L2720>)）。

这些已被 W 覆盖 arch 0/6 × 55 含/不含/缺失四例（转引[版图 §3.1 表](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L198-L208>)）。**四例不等于全架构矩阵**，仍不足以支撑"任何固件接受该形态"。

#### 2.7.2 `pxe-service` 与 `pxe-prompt` 置 `enable_pxe`；`dhcp-option-pxe` 不置

全树 `daemon->enable_pxe = 1` **仅两处**：`--pxe-prompt`（[option.c:4455](</home/vcup/projects/dnsmasq/src/option.c#L4455>)）与 `--pxe-service`（[option.c:4530](</home/vcup/projects/dnsmasq/src/option.c#L4530>)）。`--dhcp-option-pxe` 只把 `DHOPT_PXE_OPT` 传给解析器（[option.c:4319](</home/vcup/projects/dnsmasq/src/option.c#L4319>)）。

后果链（S + W，转引[版图 §3.1/§3.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L188-L208>)）：

1. `enable_pxe == 0` → `pxefd = -1`，**不 bind 4011**（[dhcp.c:108-112](</home/vcup/projects/dnsmasq/src/dhcp.c#L108-L112>)）；
2. `enable_pxe == 0` → PXE 分支整段跳过（[rfc2131.c:877-882](</home/vcup/projects/dnsmasq/src/rfc2131.c#L877-L882>)）→ `pxearch` 恒为 `-1`（声明 [rfc2131.c:84](</home/vcup/projects/dnsmasq/src/rfc2131.c#L84>)，唯一赋值 [rfc2131.c:961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L961>) 在该块内）；
3. 于是两处 `pxe_ok()` 调用退化成常量：`handle_encap(..., pxe_arch != 1)` → `-1 != 1` 为**真** → 允许 PXE-only 选项（[rfc2131.c:2933](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2933>)）；`option_filter(..., pxe_arch != -1)` → `-1 != -1` 为**假** → 仅在 tag 过滤时禁止（[rfc2131.c:2636](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2636>)）。

**再叠加"无 option 55 全发"（§2.4），就得到 W 观察到的外泄：只配 `dhcp-option-pxe=encap:175,…` 时，非 PXE 客户端只要 tag 命中且请求了外层号或不发 option 55，就会收到该封装子选项。** `pxemode` 三档语义写在 [dhcp-common.c:131-148](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L131-L148>) 注释里；proxy 分支传常量 `2`（只发 PXE 选项，[rfc2131.c:981](</home/vcup/projects/dnsmasq/src/rfc2131.c#L981>)），普通应答传 `pxe_arch != 1`。

**`!= 1` 的历史原因未考证**（[版图 §3.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L391-L398>) 明确"不写成上游 bug"）。本文同样不改写这个判断，只登记为规范偏离（§4-B2）。

#### 2.7.3 ProxyDHCP 是 context 模式

`--dhcp-range=...,proxy` → `CONTEXT_PROXY`（[option.c:3808-3809](</home/vcup/projects/dnsmasq/src/option.c#L3808-L3809>)）。分支 [rfc2131.c:964-1051](</home/vcup/projects/dnsmasq/src/rfc2131.c#L964-L1051>)：清 `yiaddr`、DISCOVER 或 `ciaddr==0` 时置广播位、只发 message type / server id / PXE 封装选项；`(context->flags & CONTEXT_PROXY) || pxe` 时直接 `return 0`（[rfc2131.c:1053-1056](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1053-L1056>)）。**不创建租约**这一点有源码与 W 双重支持（转引[版图 §3.2](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L209-L229>)），可直接做成矢量 NET-V11 的参考臂。

#### 2.7.4 4011 二次交换的三个硬前提

沿用[版图 §3.8](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L420-L446>)（W），补源码行：`ciaddr` 必须落在 proxy 网段（[rfc2131.c:916](</home/vcup/projects/dnsmasq/src/rfc2131.c#L916>)、`return 0` 于 [919](</home/vcup/projects/dnsmasq/src/rfc2131.c#L919>)）；boot item `type` 必须等于某 `pxe-service` 编号（[rfc2131.c:911](</home/vcup/projects/dnsmasq/src/rfc2131.c#L911>)），自动编号从 32768 起（[option.c:4467](</home/vcup/projects/dnsmasq/src/option.c#L4467>)、[4504](</home/vcup/projects/dnsmasq/src/option.c#L4504>)）；回包只改目的地址不改端口（[dhcp.c:397-402](</home/vcup/projects/dnsmasq/src/dhcp.c#L397-L402>)）。**自动编号是配置者最易踩的坑**，Loimi 应要求显式编号（§4-B4）。

#### 2.7.5 UEFI 分流

`pxearch >= 6` 时置 `redirect4011=1` 并把 `siaddr` 设为 proxy 地址，启动文件推迟到 4011（[rfc2131.c:993-997](</home/vcup/projects/dnsmasq/src/rfc2131.c#L993-L997>)）；`pxe_uefi_workaround()` 在"恰好一个匹配菜单项"时**放弃菜单**直接写 `file`/`sname`/`siaddr`（[rfc2131.c:2392-2435](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2392-L2435>)）。option 93 只取**首个**值（[rfc2131.c:959-961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L959-L961>)）；RFC 4578 允许列表，W 已实测"顺序调换即换分支"（转引[版图 §3.3](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L230-L245>)）。登记为 §4-B10。

### 2.8 F8 纯 BOOTP（Lead 点名的覆盖缺口）

**S。这是与 DHCP 并列的第二条交换形态，不是同一路径的顺带分支。**

#### 2.8.1 事实

| 事实 | 证据 |
| --- | --- |
| `mess_type` 来自 option 53；**无 option 53 时为 0** | [rfc2131.c:124-133](</home/vcup/projects/dnsmasq/src/rfc2131.c#L124-L133>)（`if ((opt = option_find(..., OPTION_MESSAGE_TYPE, 1)))` 包裹全部 DHCP 逻辑）；初值 [rfc2131.c:93](</home/vcup/projects/dnsmasq/src/rfc2131.c#L93>) |
| **只有 DHCP 才强制 magic cookie** | [rfc2131.c:129-131](</home/vcup/projects/dnsmasq/src/rfc2131.c#L129-L131>)，注释 "only insist on a cookie for DHCP" |
| 独立分支 `if (mess_type == 0 && !pxe)` | [rfc2131.c:564-693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L564-L693>)，注释 "BOOTP request" |
| BOOTP 的 vend 区**只有 64 字节** | [rfc2131.c:577](</home/vcup/projects/dnsmasq/src/rfc2131.c#L577>)，注释 "BOOTP vend area is only 64 bytes"；DHCP 侧上限是 `DHCP_PACKET_MAX`=16384（[config.h:45](</home/vcup/projects/dnsmasq/src/config.h#L45>)） |
| 无 MAC 或无 ProxyDHCP 上下文时直接不应答 | [rfc2131.c:571-572](</home/vcup/projects/dnsmasq/src/rfc2131.c#L571-L572>) |
| 追加 `"bootp"` tag | [rfc2131.c:606-610](</home/vcup/projects/dnsmasq/src/rfc2131.c#L606-L610>) |
| 入站 `file` 字段被当作 **netid** 参与匹配 | [rfc2131.c:596-604](</home/vcup/projects/dnsmasq/src/rfc2131.c#L596-L604>) |
| 动态分配**需** `--bootp-dynamic` 匹配，否则 `no address configured` | [rfc2131.c:661-668](</home/vcup/projects/dnsmasq/src/rfc2131.c#L661-L668>) |
| 无 `dhcp-host` 钉死时 `lease_set_expires(..., 0xffffffff, ...)` → **无限租期** | [rfc2131.c:684-687](</home/vcup/projects/dnsmasq/src/rfc2131.c#L684-L687>) |
| 独立计数器 `bootp` 与 `pxe` 分列 | [metrics.h:29-30](</home/vcup/projects/dnsmasq/src/metrics.h#L29-L30>)、[metrics.c:30-31](</home/vcup/projects/dnsmasq/src/metrics.c#L30-L31>) |

#### 2.8.2 命名陷阱：`pxe` 形参其实是 `pxe_fd`

`dhcp_reply()` 第 9 形参名为 `pxe`（[rfc2131.c:77](</home/vcup/projects/dnsmasq/src/rfc2131.c#L77>)），实参是 `pxe_fd`（[dhcp.c:373-375](</home/vcup/projects/dnsmasq/src/dhcp.c#L373-L375>)），而 `pxe_fd` 来自 `dhcp_packet(time_t now, int pxe_fd)` 的入参（[dhcp.c:130-132](</home/vcup/projects/dnsmasq/src/dhcp.c#L130-L132>)）——**它是"这个报文来自 4011 socket 吗"**，不是"这是 PXE 客户端吗"。同一函数里 `pxe` 的四处使用（[564](</home/vcup/projects/dnsmasq/src/rfc2131.c#L564>)、[964](</home/vcup/projects/dnsmasq/src/rfc2131.c#L964>)、[1002](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1002>)、[1022](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1022>)）全部是这个含义。

因此 `mess_type == 0 && !pxe` 的准确读法是：**"67 端口收到的、没有 option 53 的报文"**。4011 上收到的无 option 53 报文**不进** BOOTP 分支。"是不是 PXE 客户端"由 `is_pxe_client()`（option 60 前缀）判定，是另一个维度。

#### 2.8.3 回答 Lead 的三个问题

**问题一：属于「地址分配」还是「启动协调」？**

**两者都涉及，且不能只归一边。**证据是同一分支里两类行为并列：

- 地址分配侧：地址来源（`dhcp-host` 钉死 / `bootp-dynamic` 动态）、`yiaddr` 赋值、租约创建（[rfc2131.c:672-693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L672-L693>)）、`lease_set_expires(0xffffffff)`；
- 启动协调侧：`bootp` tag 参与 option/range 匹配、入站 `file` 字段作 netid（即**客户端可影响启动决策**）、`file`/`sname`/`siaddr` 回写、64 字节 vend 区预算。

**因此正确的建模是「交换形态（exchange form）」为地址角色与启动角色共用的输入维度**，而不是"BOOTP 是 DHCP 的一个子情况"或"BOOTP 只影响地址"。这与[资源设计 §2.4.2](</home/vcup/projects/loimi/docs/models/resources/design.md#L108-L120>) 的角色键正交：`DhcpRoleKey` 需增加 `exchange_form ∈ {Dhcp, Bootp}` 一维，因为**同一接口上两种形态的报文预算、身份来源与应答条件都不同**。

**问题二：`BootDecision` 是否需要区分两种交换形态？现有措辞是否默认了 DHCP？**

**需要区分。**现状检查：

| 文档 | 现有措辞 | 是否默认 DHCP |
| --- | --- | --- |
| [network design §3 D](</home/vcup/projects/loimi/docs/models/network/design.md#L106>) | "`BootDecision` 的输入至少含 MAC/client-id、requested options、option 60/77/93、relay agent 信息、接口和租约关联" | **是**：`client-id`（option 61）、`requested options`（option 55）、`option 60/77/93` **全部是 DHCP 选项**。纯 BOOTP 报文里这些都可以不存在，而 `file` 字段（BOOTP 特有输入）**完全没被列出** |
| [requirements:22](</home/vcup/projects/loimi/docs/requirements.md#L22>) | "输入包括接口/网络区域、客户端硬件地址与 relay 关联、请求的 architecture/vendor/user class、已存在的租约状态和启动策略 revision" | **是**：architecture/vendor/user class 均为 DHCP option 派生 |
| [ipxe-dhcp-integration §5](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L98>) | `request` 字段表同上，`address_role: Server \| Relay \| None` | **是**：`address_role` 无"BOOTP 静态/无限租期"分支 |
| [GLOSSARY 启动客户端](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L52>) | "通过 DHCP/BOOTP 获取网络参数" | **否**（唯一提到 BOOTP 的定义，但它只描述客户端，未进入任何 interface） |

**结论**：`BootDecision` 的输入模型**事实上默认了 option 53 必在**，而 GLOSSARY 的措辞承诺了更宽的范围。这是一个**术语比 interface 更宽**的不一致，必须在设计中收口（§5-1）。

建议的最小修正（D，非冻结类型）：`BootDecision` 输入增加两个正交维度——`exchange_form`（`Dhcp | Bootp`，由 option 53 是否存在决定）与 `boot_request_inputs`（DHCP 侧为 option 55/60/77/93，BOOTP 侧为 header `file` 字段 + `sname` 字段）；输出的 `boot_artifact` 增加"仅字段回写、无 option 通道"的形态，因为 BOOTP 的 64 字节 vend 区使 option 通道基本不可用。

**问题三：若不支持纯 BOOTP，属四类差异里的哪一类？**

**属「明确不支持」**，且必须写理由并取得用户确认。不能选"显式兼容选项"（那意味着要实现）也不能静默省略。理由候选（供裁定，本文不代替用户决定）：

- 纯 BOOTP 无 option 53、无 cookie、vend 区 64 字节，与现代 PXE/iPXE/UEFI HTTP Boot 的报文形态不兼容；UEFI 规范已不要求 BOOTP。
- 但**不能因此说"没人用"**：`bootp` tag 与 `bootp-dynamic` 的存在说明 dnsmasq 作者认为有真实用户；`metrics.c` 单列 `bootp` 计数器进一步说明这是需要被观测的流量类别（若完全无流量，计数器无意义）。
- **可观察的替代**：只做"BOOTP 形态的**探测与拒绝**"——收到无 option 53 的报文时，产生一条显式事件（`Reject(unsupported_exchange_form=Bootp)`）而不是静默丢弃。这既满足了"显式失败优先于静默忽略"，又不承诺实现 BOOTP 地址服务。**这个折中方案需用户确认。**

### 2.9 F9 租约、事件与脚本

**S。**租约库是**文本文件**，默认路径由编译目标决定（Linux `/var/lib/misc/dnsmasq.leases`，[config.h:211-221](</home/vcup/projects/dnsmasq/src/config.h#L211-L221>)），只在有 DHCP/DHCPv6 时填默认（[dnsmasq.c:152-156](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L152-L156>)）。格式要点：

- v4 行：`<expires> <mac> <ip> <hostname|*> <clid|*>`（[lease.c:296-325](</home/vcup/projects/dnsmasq/src/lease.c#L296-L325>)）；
- DUID 存成单独 `duid <hex>` 行（[lease.c:332-337](</home/vcup/projects/dnsmasq/src/lease.c#L332-L337>)），读回在 [lease.c:48-54](</home/vcup/projects/dnsmasq/src/lease.c#L48-L54>)；
- `leasequery` 打开时**额外写** `agent-info` / `vendorclass` 行（[lease.c:369-397](</home/vcup/projects/dnsmasq/src/lease.c#L369-L397>)），注释明写"dump at the end for least confusion with older parsing code"——即**格式是向后兼容妥协的产物**；
- `LEASE_RETRY`=60s 写失败重试（[config.h:38](</home/vcup/projects/dnsmasq/src/config.h#L38>)）。

**`leasefile-ro` 与 `dhcp-script` 的关系（必须写清）：**

| 配置 | 行为 | 证据 |
| --- | --- | --- |
| 都不配 | 正常读写租约文件 | [lease.c:198-216](</home/vcup/projects/dnsmasq/src/lease.c#L198-L216>) |
| `leasefile-ro` 单独 | **完全不持久化**：`file_dirty = dns_dirty = 0; return;` | [lease.c:191-196](</home/vcup/projects/dnsmasq/src/lease.c#L191-L196>) |
| `leasefile-ro` + `dhcp-script` | 启动时执行 `<script> init` 并 **popen 读其 stdout 当租约库** | [lease.c:172-190](</home/vcup/projects/dnsmasq/src/lease.c#L172-L190>) |
| `leasefile-ro` + script，init 失败 | `die`，退出码 `WEXITSTATUS(rc) + EC_INIT_OFFSET` | [lease.c:219-238](</home/vcup/projects/dnsmasq/src/lease.c#L219-L238>) |

即：**`leasefile-ro` 不是"只读文件"，而是"把租约库的所有权交给外部脚本"**。名字与行为不符，Loimi 若提供等价能力必须换名并写清所有权转移。

**事件面（`ACTION_*`，[dnsmasq.h:839-846](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L839-L846>))：** `del`/`old`/`add`/`tftp`/`arp`/`arp-del`/`relay-snoop`。触发点：`ACTION_DEL` [lease.c:1255](</home/vcup/projects/dnsmasq/src/lease.c#L1255>)、`ACTION_OLD_HOSTNAME` [lease.c:1237](</home/vcup/projects/dnsmasq/src/lease.c#L1237>)/[1278](</home/vcup/projects/dnsmasq/src/lease.c#L1278>)、`ACTION_ADD` [lease.c:1291](</home/vcup/projects/dnsmasq/src/lease.c#L1291>)、`ACTION_TFTP` [tftp.c:1024](</home/vcup/projects/dnsmasq/src/tftp.c#L1024>)、`ACTION_ARP` [arp.c:232-233](</home/vcup/projects/dnsmasq/src/arp.c#L232-L233>)。

**helper 的三条安全设计（沿用[版图 §2.7](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L170>)）：** 降权前 fork（[dnsmasq.c:727-737](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L727-L737>)）、脚本路径不可经管道被改、`execl` 绝对路径无 PATH 搜索（[helper.c:678-683](</home/vcup/projects/dnsmasq/src/helper.c#L678-L683>)）。环境变量注入 `DNSMASQ_*`（[helper.c:587-667](</home/vcup/projects/dnsmasq/src/helper.c#L587-L667>)）里包含**逐租约的完整上下文**：MAC/IAID/clid/interface/expires/vendor class/supplied hostname/circuit-id/subscriber-id/remote-id/requested options/tags/user class… **这是"事件必须携带哪些字段"的现成需求清单**。

`script-arp` 依赖 `HAVE_SCRIPT`，且 ARP 表观察走 `arp.c`（Linux netlink / BSD route socket）。它对 Loimi 的价值不是"照做 shell 回调"，而是**证明"本地 ARP 表变化"是一个需要被观察并可作为事件源的网络事实**。

### 2.10 F10 LEASEQUERY

**S。**`--leasequery` 置 `OPT_LEASEQUERY`（[option.c:2934](</home/vcup/projects/dnsmasq/src/option.c#L2934>)），可带地址/前缀白名单（[option.c:2977-2981](</home/vcup/projects/dnsmasq/src/option.c#L2977-L2981>)）。分支要求：选项已开（[rfc2131.c:1070-1071](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1070-L1071>)）、来源地址非零且通过白名单（[rfc2131.c:1076-1085](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1076-L1085>)）。三种结果 `LEASEACTIVE`/`LEASEUNASSIGNED`/`LEASEUNKNOWN` 各有独立计数器（[metrics.h:27-29ish](</home/vcup/projects/dnsmasq/src/metrics.h#L26-L29>)）。

**副作用见 §2.9**：开启后租约文件多两列内容。这是**"查询能力改变持久化格式"**的耦合，Loimi 不应复制。

### 2.11 F11 relay 与代理

**S。relay 不是透明转发器**，这一点沿用[版图 §2.6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L144-L159>)，本文补精确行：

- v4 上行 `relay_upstream4()`（[rfc2131.c:3058-3200](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3058-L3200>)）：`hops > 20` 直接返回（[rfc2131.c:3066](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3066>)）；防环是按 `giaddr == relay->local` 判断（[rfc2131.c:3090-3094](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3090-L3094>)）。
- **split 模式会写入 option 82**，内容固定为 4 个子选项：`SUBOPT_SUBNET_SELECT`(5) + `SUBOPT_SERVER_OR`(11) + `SUBOPT_FLAGS`(10) + `SUBOPT_REMOTE_ID`(2，**值为接口索引**)，总长 21（[rfc2131.c:3137-3169](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3137-L3169>)）。
  - **这是 `remote-id` 语义的偏离**：RFC 3046 的 remote-id 是运营商侧标识，这里塞的是**本机接口 ifindex**。Loimi 若按 RFC 3046 做对账，必须知道参考实现的这一处是**私有用法**。
- `--dhcp-proxy` 不实现 RFC 5107，而是"把 server-id 改成 relay 地址"（[rfc2131.c:855-871](</home/vcup/projects/dnsmasq/src/rfc2131.c#L855-L871>)），并可只对特定 relay 地址生效。
- v6 relay 注入 RFC 6939 `CLIENT_MAC`（[rfc3315.c:2163-2184](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2163-L2184>)），回包 `relay_reply6()`（[rfc3315.c:2265](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2265>)）。
- **relay 优先级高于 server**：`relay_upstream4()` 在 `dhcp_reply()` 之前执行（[dhcp.c:354-370](</home/vcup/projects/dnsmasq/src/dhcp.c#L354-L370>)），man 明确同接口不支持两者并存（[man:1483-1485](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1483-L1485>)）。这与[requirements:33](</home/vcup/projects/loimi/docs/requirements.md#L33>) 与[资源设计 §2.4.3](</home/vcup/projects/loimi/docs/models/resources/design.md#L122-L137>) 的裁决一致。

**option 82 处理的三处不对称**（Loimi 必须逐处对齐，不能笼统"支持 option 82"）：入站**读取**子选项做 tag 匹配（[rfc2131.c:925-940](</home/vcup/projects/dnsmasq/src/rfc2131.c#L925-L940>)）；出站 relay **添加**固定子选项集（上面）；server 侧**原样回显**入站 option 82 到应答末尾（[rfc2131.c:1236-1246](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1236-L1246>)）。

### 2.12 F12 DHCPv6 与 RA

**S。**要点（细节沿用[版图 §2.3](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L91-L105>)）：

- **一份配置两个协议面**：`ra-stateless`/`ra-names`/`ra-only` 使同一 `dhcp-range` 同时产生 RA 与 DHCPv6 行为（[option.c:3857-3871](</home/vcup/projects/dnsmasq/src/option.c#L3857-L3871>)）；`OPT_RA` 又能让**所有** DHCPv6 context 都发 RA（[dhcp-common.c:1036-1040](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L1036-L1040>)、[dhcp6.c:835](</home/vcup/projects/dnsmasq/src/dhcp6.c#L835>)）。
- **RA 复用 DHCPv6 的 DNS 选项**：`radv.c` 里 RDNSS/DNSSL 直接从 `daemon->dhcp_opts6` 取 `OPTION6_DNS_SERVER`/`OPTION6_DOMAIN_SEARCH` 的值（[radv.c:454-470](</home/vcup/projects/dnsmasq/src/radv.c#L454-L470>)）。**Loimi 若拆成两个 module，必须保留或显式声明放弃这种"一处配置、两处生效"的一致性。**
- `ra-param` 的四个参数有独立默认与 clamp：interval 600s（4–1800）、lifetime `3×interval`（≤9000）、prio 0、mtu 0（[radv.c:997-1035](</home/vcup/projects/dnsmasq/src/radv.c#L997-L1035>)）；`mtu:<iface>` 可指向**另一个接口**（[option.c:4824-4833](</home/vcup/projects/dnsmasq/src/option.c#L4824-L4833>)）——跨接口耦合。
- DUID 持久化在租约库（§2.9）。**生成的类型取决于启动配置**：`make_duid()` 在 `daemon->duid_config` 为空时才走自动生成（[dhcp6.c:617-647](</home/vcup/projects/dnsmasq/src/dhcp6.c#L617-L647>)），此时 `newnow` 的取值决定 **DUID-LLT（带时间字段）还是 DUID-LL（无时间字段）**：只有在 `!OPT_LEASE_RO`（或有 `lease_change_command`）且非 `HAVE_BROKEN_RTC` 构建时 `newnow = now - 946684800`，否则保持 0，于是走 DUID-LL（[dhcp6.c:631-642](</home/vcup/projects/dnsmasq/src/dhcp6.c#L631-L642>)、[dhcp6.c:664-678](</home/vcup/projects/dnsmasq/src/dhcp6.c#L664-L678>)）。注意：**`DUID-EN` 只来自显式 `--dhcp-duid`**，不是这条分支的产物——把该分支说成「DUID-LL 而非 DUID-EN」是错的。因此「DUID-LLT 每次启动都变」**不是无条件结论**：在无持久 DUID 载体且 RTC 不稳定/不可用时，DUID-LLT 以当前时间生成、**可能**每次启动都变，实际稳定性取决于启动配置、租约存储与 RTC 条件。**"有没有持久化"会改变对外身份**，这是必须可观测的耦合。
- DHCPv6 启动选项 59–62 的完整结论沿用[版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L246-L328>)：**无专门语义，可用通用 `option6:` 手工拼出**；`opttab6[]` 只有 59/60 的名称别名（[dhcp-common.c:750-754](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L750-L754>)），`dhcp6-protocol.h` 无 59–62 宏（[dhcp6-protocol.h:35-66](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L35-L66>)）。ORO 门控在 [rfc3315.c:1316-1332](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1316-L1332>)：**ORO 缺席时整个筛选被跳过**（`opt6_find` 返回 `NULL` → `if (!(...) && oro)` 为假 → 不 continue）。

### 2.13 F13 TFTP 交付

**S + W。**报文级实测见[TFTP 交付实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)：`cases/tftp-run.py` 45 用例、三次 `--all --slow` 全跑 45/45 PASS，构建 `dhcpv4pxe`=`123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca`；[版图 §2.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L126-L143>) 的「本轮没有发起过 TFTP 请求」只描述该版图写作时点，已被取代。下文为**源码级（S）补充**，与上列 W 并列、不互相替代；仍未取得 W 的子项：真实固件读盘、跨 NAT、`netascii`、大文件块号回绕、服务端磁盘读失败注入、按接口 `tftp-root` 前缀、IPv6 传输、可控丢包下的乱序/并发。

- 只读：WRQ 直接回错误（[tftp.c:366-367](</home/vcup/projects/dnsmasq/src/tftp.c#L366-L367>)）。
- 路径与权限：`/../` 在设了 prefix 时直接拒（[tftp.c:547-549](</home/vcup/projects/dnsmasq/src/tftp.c#L547-L549>)）；**root 运行时无条件要求 `S_IROTH`**（[tftp.c:568-573](</home/vcup/projects/dnsmasq/src/tftp.c#L568-L573>)）；非 root + `tftp-secure` 要求属主匹配（[tftp.c:575-576](</home/vcup/projects/dnsmasq/src/tftp.c#L575-L576>)）。**"以 root 运行"与"以 nobody 运行"产生完全不同的可读文件集**——这是运行身份改变可观察行为的例子。
- 选项协商：blksize 受 MTU 与包缓冲双重钳制（[tftp.c:385-398](</home/vcup/projects/dnsmasq/src/tftp.c#L385-L398>)）、timeout ≤255（[404-411](</home/vcup/projects/dnsmasq/src/tftp.c#L404-L411>)）、windowsize ≤ `TFTP_MAX_WINDOW`=32（[412-422](</home/vcup/projects/dnsmasq/src/tftp.c#L412-L422>)）。
- 超时 `TFTP_TRANSFER_TIME`=120s（[tftp.c:673](</home/vcup/projects/dnsmasq/src/tftp.c#L673>)、[config.h:57](</home/vcup/projects/dnsmasq/src/config.h#L57>)）。
- 容量：`tftp_max`（默认 50）**会被 fd 预算与端口区间静默下调**（[dnsmasq.c:1082-1092](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1082-L1092>)）。
- 启动期目录检查：root 不可读时**默认退出进程**，`tftp-no-fail` 可改为继续（[dnsmasq.c:826-853](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L826-L853>)）。
- 接口过滤：优先用 `enable-tftp=<iface>` 专用列表，否则回退到"与 DHCP 相同的排除规则"（[tftp.c:203-231](</home/vcup/projects/dnsmasq/src/tftp.c#L203-L231>)、[network.c:552-559](</home/vcup/projects/dnsmasq/src/network.c#L552-L559>)）。
- 交付与 DHCP **无因果耦合**：独立状态机、独立日志（`sent`/`failed`/`timeout`）、TFTP 完成是**独立事件**（[tftp.c:1024](</home/vcup/projects/dnsmasq/src/tftp.c#L1024>)）。

### 2.14 F14 日志与端口

**S。**`quiet-dhcp` 只在**没有错误**且 `log-dhcp` 未开时抑制（[rfc2131.c:1921](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1921>)：`if (!err && !option_bool(OPT_LOG_OPTS) && option_bool(OPT_QUIET_DHCP)) return;`）。**即 `log-dhcp` 覆盖 `quiet-dhcp`**，且错误永不被静默。这是一条正确且值得照搬的优先级。

`log-dhcp` 同时打开：报文日志、option 明细（`log_options()`）、tag 集合（`log_tags()`，去重，[dhcp-common.c:265-288](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L265-L288>)），并把 `DNSMASQ_LOG_DHCP=1` 传给脚本（[helper.c:667](</home/vcup/projects/dnsmasq/src/helper.c#L667>)）。

`dhcp-alternate-port` 只改端口号，不改任何角色语义（[option.c:4642-4657](</home/vcup/projects/dnsmasq/src/option.c#L4642-L4657>)）。**它恰好证明了"端口不是角色身份"**——[资源设计 §2.4.5](</home/vcup/projects/loimi/docs/models/resources/design.md#L147-L153>) 的第 2 条硬约束以此为例。

---

## 3. 与 Loimi 网络模型的映射

### 3.1 BootDecision 的输入与输出

**沿用** [network design §3 D](</home/vcup/projects/loimi/docs/models/network/design.md#L106>) 与 [ipxe-dhcp-integration §5](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L91-L107>) 的 seam，**新增三项**（皆由本文 §2 的源码事实驱动）：

| 新增维度 | 为何必需 | 证据来源 |
| --- | --- | --- |
| `exchange_form ∈ {Dhcp, Bootp}` | 纯 BOOTP 是独立分支，vend 区 64 字节、无 cookie、身份来源不同 | §2.8；[rfc2131.c:564-693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L564-L693>) |
| `boot_channel ∈ {HeaderFields, Options, VendorEncap, Both}` | `dhcp-boot` 究竟写 `file`/`sname` 还是 option 66/67 取决于 option 55 **与** `no-override`，两者可同时存在 | §2.7.1；[rfc2131.c:2678-2696](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2678-L2696>) |
| `capability_scope ∈ {All, PxeOnly, ProxyOnly}` | `pxe_ok()` 三档 + `enable_pxe` 开关 + `CONTEXT_PROXY` 是**三个独立门**，任一组合都会改变可见报文 | §2.7.2；[dhcp-common.c:131-148](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L131-L148>) |

**输出侧必须新增"构建失败"这一结果类型**（现在只有 `ServeLeaseAndBoot / ServeBootOnly / Relay / Ignore / Reject`）：报文空间不足导致 option 被丢弃（[rfc2131.c:2178-2179](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2178-L2179>)）既不是 `ServeLeaseAndBoot` 的成功，也不是 `Reject`。建议 `BootPlan.response_options` 携带每项的 `included / omitted(reason=no_space|reserved|not_requested|overridden)`。

**"命中了哪条判据"必须进输出**：iPXE 三判据不等价（§2.5），`match_bytes` 的语义又受配置写法（hex/字符串）影响。Loimi 应输出 `matched_predicate: <id>` + `predicate_input_digest`。

### 3.2 租约 owner

| 参考事实 | Loimi 归属 | 差异 |
| --- | --- | --- |
| 租约库是文本文件，路径编译期定 | 地址租约 module 自有持久化 | 照搬"谁拥有租约"的边界，**不沿袭格式** |
| `leasefile-ro` + script = 所有权移交外部 | 显式兼容选项（若实现） | 必须换名，写明所有权转移与 init 语义（§2.9） |
| DUID 存在租约库里，`LEASE_RO` 会改变 DUID 类型 | 地址租约 module（DHCPv6） | 规范修正：DUID 存在期必须可独立查询，不受持久化开关影响 |
| 租约上限 `MAXLEASES`=1000，`leases_left` 全局计数 | 地址租约 module（容量预算） | 照搬语义 |

**单一地址 owner 的硬约束沿用** [版图 §3.9](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L447-L489>)（W：共用 server-id + 池不相交 → 20/20 NAK+ACK；可区分 server-id → 8/8 单 ACK）与 [资源设计 §2.4.3](</home/vcup/projects/loimi/docs/models/resources/design.md#L122-L137>)。

**本文补充一条**：`dhcp-authoritative` 的默认**关**意味着 dnsmasq 默认在"无租约 + INIT-REBOOT"时**静默不应答**（[rfc2131.c:1456-1458](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1456-L1458>)）。这是"地址 owner 不自证"的安全默认，但它与"重启后租约库丢失 → 客户端长期拿不到地址"直接相关。Loimi 的 `address_role` 输出需能区分 `NoLease(quiet)` 与 `NoLease(authoritative_takeover)`。

### 3.3 交付分账

沿用 [requirements:20](</home/vcup/projects/loimi/docs/requirements.md#L20>) 的四分账。本文补**第五个必须分开的结果**：

| 结果 | 参考实现的观测点 | 证据 |
| --- | --- | --- |
| `address_reply` | `metrics.dhcp_*`、`log_packet("DHCPACK"…)` | [metrics.h:32-38](</home/vcup/projects/dnsmasq/src/metrics.h#L32-L38>) |
| `boot_decision` | `metrics.pxe` / `metrics.bootp` **分列** | [metrics.h:29-30](</home/vcup/projects/dnsmasq/src/metrics.h#L29-L30>) |
| `artifact_delivery` | TFTP `sent`/`failed`/`timeout` + `ACTION_TFTP` 事件 | [tftp.c:729-736](</home/vcup/projects/dnsmasq/src/tftp.c#L729-L736>)、[tftp.c:1024](</home/vcup/projects/dnsmasq/src/tftp.c#L1024>) |
| `client_execution` | **无任何观测点**（保持 U） | — |
| **`response_build`（新增）** | 只有一条 warning 日志 | [rfc2131.c:2178-2179](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2178-L2179>) |

`response_build` 单独成项的理由：报文空间不足时，**地址应答与启动决策都"成功"了，但 bootfile 没进包**。只有把它做成独立结果才能与 NET-V19（交付失败分阶段上报）对齐。

### 3.4 事件语义

参考实现的事件面是**外部进程 + 环境变量**（§2.9）。Loimi 的映射原则：

- **照搬**：事件类型集合（add/old/del/tftp/arp/arp-del/relay-snoop）、事件必须携带的字段清单（[helper.c:587-667](</home/vcup/projects/dnsmasq/src/helper.c#L587-L667>) 是现成需求清单）、"TFTP 完成是独立事件"。
- **明确不支持**：外部 shell 进程与 `dhcp-scriptuser` 的降权隔离面（Loimi 用内部订阅 + Rust 插件模型）。
- **规范修正**：事件必须带**配置 revision 与输入快照**。参考实现的 `DNSMASQ_*` 里没有 revision，导致"这次 add 用的是哪版配置"不可考。
- **新增**：`response_build` 事件（§3.3）、`exchange_form` 字段（§3.1）、BOOTP 形态的显式拒绝事件（§2.8.3）。

**注意 `script-on-renewal` 的语义**：只在 `LEASE_EXP_CHANGED` 且开关打开时追加事件（[lease.c:1285-1289](</home/vcup/projects/dnsmasq/src/lease.c#L1285-L1289>)）；默认**不**为每次续租触发事件。Loimi 若承诺"每次续租可观测"，这是**新增语义**而非照搬。

### 3.5 配置热更新三档

**必须三档分开建模（本文 §2.3 的源码证据 + man）：**

| 档 | 参考实现覆盖 | Loimi 合同要求 |
| --- | --- | --- |
| **重启生效** | 全部 `opts[]` 配置（man 明写 SIGHUP 不重读配置） | 必须报告 `requires_restart: true` 与受影响角色；不允许假装已热加载 |
| **显式重载生效** | `dhcp-hostsfile`、`dhcp-optsfile`、`/etc/ethers`、`/etc/hosts` | 必须由**显式操作**触发并有 revision；失败保留旧 revision 并报告 |
| **自动重载** | `dhcp-hostsdir`、`dhcp-optsdir`、`hostsdir`（inotify） | 必须声明"增/改/删"三态各自的效果；**参考实现只增不减**（§2.3），Loimi 应按三态齐备实现（§4-B9） |

`D-RELOAD-01` 在[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)已存在；本文提供其 DHCP 侧的具体靶子。

---

## 4. 「做得更好」候选清单

**本节是本文对产品决策的主要贡献。**每条包含：参考行为 → 问题定性 → Loimi 应采用的行为 → 可观察判据 → 代价。

### B1 保留 option 被静默跳过 / 校验矩阵是偶然的

- **参考行为**：`do_options()` 硬跳过 81/57/52/0/255/58/59（[rfc2131.c:2881-2889](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2881-L2889>)），条件跳过 66/67（[2891-2895](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2891-L2895>)），零长度默认项被当"删除"（[2897-2907](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2897-L2907>)）。53/54 则因 `opttab` 类型标注在**解析层**被拒（[option.c:1488-1497](</home/vcup/projects/dnsmasq/src/option.c#L1488-L1497>)）。**能否配置成功取决于该 option 号在 `opttab` 里有没有类型**，这是偶然的，不是设计过的校验。
- **定性**：**静默错误**（配置被接受但永不生效）。与 [requirements:29](</home/vcup/projects/loimi/docs/requirements.md#L29>) "option 编码错误显式失败" 直接冲突。
- **Loimi 应采用**：配置阶段就把"服务端保留 option 集合"做成**显式拒绝**，而非运行期跳过；对"零长度 = 删除"这类**隐式语义**改为显式表达（如 `omit-option: 3`）。
- **可观察判据**：`dhcp-option=53,…` / `=52,…` / `=81,…` → **配置校验失败**，错误码与消息指明保留原因；不允许出现"配置 OK 但报文里没有"。
- **代价**：**兼容性**——现存的、依赖"配置写了但被忽略"的配置会从"静默通过"变成"拒绝启动"。需提供一次性迁移诊断（列出将被拒的条目），并在 `--test` 等价模式下可用。

### B2 `--dhcp-option-pxe` 的封装形式外泄给非 PXE 客户端

- **参考行为**：`enable_pxe == 0` 时 `handle_encap(..., pxe_arch != 1)` 传 `-1 != 1` = 真 → 允许（[rfc2131.c:2933](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2933>)）；叠加"无 option 55 全发"（[rfc2131.c:2249-2250](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2249-L2250>)）即外泄。非封装形式反而正确（`option_filter` 传 `pxe_arch != -1` = 假）。arch 1 漏发（[版图 §3.6 C3](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L382-L389>)，W）。
- **定性**：**规范偏离 + 静默错误**。man 写 "only sent in reply to PXE clients"（[man:1431-1434](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1431-L1434>)），实现不成立。**注意：本文不改写为"上游 bug"**，因为 `!= 1` 的历史意图未考证。
- **Loimi 应采用**：`capability_scope=PxeOnly` 作为**发布条件**的一等属性，与"是否请求"正交；判定 PXE 客户端用**显式判据集**（不固化 arch 值），并把"未启用 PXE 角色却配了 PxeOnly 选项"做成**配置错误**（沿用[版图 §7 建议 5c](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L558>)）。
- **可观察判据**：非 PXE 客户端的应答中**不含** `PxeOnly` 作用域的选项（封装与非封装**结论必须一致**）；arch 1 与 arch 0/2/6/7 走同一判据路径；配了 PxeOnly 但 PXE 角色未启用 → 配置拒绝或状态视图显式告警。
- **代价**：**迁移**——现存的、依赖"仅 PXE 选项实际发给所有客户端"的配置行为会变。需给出一条 `explicit_compat: pxe_scope_leaks_to_all` 的过渡开关（默认关），并在观测里标注。

### B3 报文空间不足导致 option 被丢弃

- **参考行为**：`free_space()` 打一条 warning 后**静默放弃**该 option（[rfc2131.c:2178-2179](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2178-L2179>)）。
- **定性**：**静默错误**（"DHCP 成功但 bootfile 没进包"），是网络启动最难查的故障类。
- **Loimi 应采用**：`response_build` 成为独立结果（§3.3）；每个 option 的 `included/omitted(reason)` 可查询；overload 决策与最终字节布局可复现。
- **可观察判据**：配置使应答超出预算时，DHCP ACK 仍发出但**结果里必须含 `omitted` 列表**；管理面能回答"为什么这台客户端没拿到 option 67"。
- **代价**：实现成本（需要保留构建期中间状态）；性能（每请求一次结构记录，需按预算采样）。

### B4 `pxe-service` 自动编号从 32768 起

- **参考行为**：未写显式编号时 `boottype` 从 32768 递增（[option.c:4467](</home/vcup/projects/dnsmasq/src/option.c#L4467>)、[4504](</home/vcup/projects/dnsmasq/src/option.c#L4504>)）；客户端 boot item 的 `type` 必须匹配（[rfc2131.c:911](</home/vcup/projects/dnsmasq/src/rfc2131.c#L911>)）。W 已实测 type=0 无应答、type=32768 有 ACK（[版图 §3.8](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L436>)）。
- **定性**：**隐式状态**（编号依赖配置书写顺序，插一条就全变）。
- **Loimi 应采用**：`PxeMenu` 项**必须显式编号**；未指定则配置错误。
- **可观察判据**：两条 `pxe-service` 之间插入第三条不改变前两条的编号；4011 上的 boot item 匹配可诊断。
- **代价**：**迁移**——现存的隐式编号配置需补编号；需提供"从现有配置推导编号"的一次性迁移工具。

### B5 TFTP 权限判据依赖运行身份

- **参考行为**：root 运行时**无条件**要求 `S_IROTH`（[tftp.c:568-573](</home/vcup/projects/dnsmasq/src/tftp.c#L568-L573>)）；非 root + `tftp-secure` 才比属主（[575-576](</home/vcup/projects/dnsmasq/src/tftp.c#L575-L576>)）。
- **定性**：**隐式依赖**（同一配置文件，换个运行身份就是另一套可读文件集），且"世界可读"作为安全门槛与最小权限原则相反。
- **Loimi 应采用**：artifact store 的**显式可读策略**（白名单/属主/模式三者声明其一），不随进程 uid 变化。
- **可观察判据**：同一配置在任意运行身份下可读文件集相同；拒绝时返回明确原因（`not_in_store` / `policy_denied`）而非笼统 perm 错误。
- **代价**：**兼容性**——依赖"chmod o+r 就能放行"的部署需改成显式策略。

### B6 `tftp-max` 被静默下调

- **参考行为**：fd 预算或 `tftp-port-range` 区间不足时**静默改小** `daemon->tftp_max` 并打一条 warning（[dnsmasq.c:1082-1092](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1082-L1092>)）。
- **定性**：**隐式降级**（配置值 ≠ 生效值）。
- **Loimi 应采用**：容量不足时**报告实际生效值与原因**，不做静默替换；`tftp-max` 是意图，生效值是观测结果，两者分列。
- **可观察判据**：管理面能同时读到 `configured=50` 与 `effective=43 (reason=fd_budget)`。
- **代价**：低（仅报告面变化）。可作为通用模式推广到所有"容量被环境钳制"的配置。

### B7 TFTP 目录不可访问时默认退出进程

- **参考行为**：`tftp-root`（含 per-iface）不可 `opendir` 时，除非 `tftp-no-fail`，**整个进程 `_exit(0)`**（[dnsmasq.c:826-853](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L826-L853>)）。
- **定性**：**过强耦合**（一个 artifact 目录不可读会带走 DHCP 与 DNS）。
- **Loimi 应采用**：按角色隔离失败——artifact 交付降级为 `degraded`，地址服务继续；显式报告哪个 root 不可用。
- **可观察判据**：`tftp-root` 不可读时 DHCP 仍应答，`artifact_delivery` 报 `unavailable(root=…)`。
- **代价**：**行为差异**——依赖"配置错就整体不起"的运维流程（健康检查靠进程退出码）需改造。属**有意差异**，须在验收文档登记。

### B8 租期 < 120s 被静默抬到 120

- **参考行为**：`if (new->lease_time < 120) new->lease_time = 120;`（[option.c:3992-3997](</home/vcup/projects/dnsmasq/src/option.c#L3992-L3997>)），注释点名 Apple 客户端。
- **定性**：**静默改写管理员输入**（虽有好理由）。
- **Loimi 应采用**：**接受短租期但报告钳制**；或提供显式 `min-lease-time` 策略项。理由（客户端兼容）保留，但效果必须可见。
- **可观察判据**：配 `dhcp-range=…,30s` 时，生效租期与"被钳制"事实同时可查；报文里的 option 51 值与配置意图的差异可解释。
- **代价**：低。若选择"不钳制"，则需真实客户端兼容性验证（U，见 §5）。

### B9 `dhcp-hostsdir` 删除不生效

- **参考行为**：inotify 的 DHCP 分支显式排除 `IN_DELETE`（[inotify.c:349](</home/vcup/projects/dnsmasq/src/inotify.c#L349>)）；man 明写删除的条目留到 SIGHUP 或重启（[man:1312-1314](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1312-L1314>)）。
- **定性**：**规范偏离**（目录即真相的直觉被破坏；`hostsdir` 分支反而处理了删除，见 [inotify.c:319-346](</home/vcup/projects/dnsmasq/src/inotify.c#L319-L346>)，**同一机制两种语义**）。
- **Loimi 应采用**：目录通道的增/改/删三态齐备且语义一致。
- **可观察判据**：删除目录内文件后，对应 `dhcp-host` 立即不再生效（或按配置的 grace 期），并可查询来源文件。
- **代价**：**迁移**——依赖"误删文件仍能服务"的部署会受影响；需 grace 期选项。

### B10 option 93 只取首个值

- **参考行为**：`pxearch = option_uint(opt, 0, 2)`（[rfc2131.c:959-961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L959-L961>)）。RFC 4578 允许列表，W 已实测顺序调换即换分支（[版图 §3.3](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L236-L245>)）。
- **定性**：**规范偏离**（列表被当标量）。
- **Loimi 应采用**：按 RFC 4578 逐项匹配并产出**单一 boot 决策**，记录所选架构与理由（与 NET-V15 一致）。
- **可观察判据**：option 93 = `[0,6]` 与 `[6,0]` 均能匹配到架构 6 的 artifact（若策略允许），且决策里记 `matched_arch=6, position=1`。
- **代价**：**行为差异**——同一客户端可能拿到与参考实现不同的 artifact；须作为**有意差异**登记，并提供"取首个值"兼容模式。

### B11 DHCPv6 通用 option 无结构校验

- **参考行为**：`option6:61,00`（1 字节，违反 RFC 5970 §3.3 偶数要求）与 `option6:62,01`（违反 §3.4 恰为 3 字节）**配置接受、原样发出**（W，转引[版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L299>)）。`option6:61,0x0007` 语法通过但发出 6 个 ASCII 字节（同节 W）。
- **定性**：**静默错误**（与 B1 同源：配置接受 ≠ 字节合规）。
- **Loimi 应采用**：为实现 RFC 5970 定义**带长度的类型**（59 名字/URI、60 参数列表、61 偶数字节列表、62 固定 3 字节），编码错误显式失败；同时保留通用 `option6:<num>,<hex>` 逃生口，但**要求显式声明为 raw**。
- **可观察判据**：`option6:61` 的奇数长度 → 配置拒绝；`option6:61,0x0007` → 拒绝并提示"hex 需用 `:` 分隔"；raw 逃生口发出的字节可在构建结果里逐字节核验。
- **代价**：**迁移**——现存的 raw 手写配置需要加 `raw:` 标记或改类型。

### B12 option 82 的 remote-id 塞的是本机 ifindex

- **参考行为**：split relay 写入的 option 82 中 `SUBOPT_REMOTE_ID` 值为接口索引（[rfc2131.c:3158-3168](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3158-L3168>)）。
- **定性**：**私有用法**（RFC 3046 remote-id 的语义是运营商侧标识，不是本机接口号）。
- **Loimi 应采用**：relay metadata 的每个子选项**显式声明语义**；若需回程接口关联，用 Loimi 自己的会话键，不占用 `remote-id`。
- **可观察判据**：对外发出的 option 82 子选项集合与语义可逐项审计；server 侧回显（[rfc2131.c:1236-1246](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1236-L1246>)）与客户端侧剥离（[requirements:33](</home/vcup/projects/loimi/docs/requirements.md#L33>)）分别记账。
- **代价**：**互操作**——若需与外部 server 的"ifindex in remote-id"约定共存，需显式兼容模式。

---

## 5. 未闭合清单

每条标注**需实验**或**需规范核对**，并给建议向量编号（沿用 [network design §8](</home/vcup/projects/loimi/docs/models/network/design.md#L216-L243>) 的 NET-V* 体系，新增项用 NET-V21 起）。

| 编号 | 待办 | 类型 | 缺什么 | 建议向量 |
| --- | --- | --- | --- | --- |
| U-1 | **纯 BOOTP 的取舍与建模**：`exchange_form` 是否进 `BootDecision`；是否实现；若不实现，"探测 + 显式拒绝"是否可接受 | **需用户裁定** + 需实验 | 需用户确认"明确不支持"；需实验确认现场是否存在 BOOTP 客户端（`metrics.bootp` 可观测） | **NET-V21**（新）：BOOTP DISCOVER（无 option 53、无 cookie、64 字节 vend）→ 期望 `Reject(unsupported_exchange_form)` 显式事件，且不影响 DHCP 服务 |
| U-2 | BOOTP 的 `file` 字段作 netid 的可观察影响（客户端可通过填 `file` 影响启动决策） | 需实验 | 需构造 `file` 非空/空的 BOOTP 请求对比；本文只有 S | NET-V21 变体 |
| U-3 | `enable_pxe` 三处耦合的**完整**组合矩阵（`pxe-service` / `pxe-prompt` / `dhcp-option-pxe` × 55 三态 × arch 多值 × 非封装/封装） | 需实验 | 转引的 W 覆盖 16 用例（§3.6）与 4 用例（§3.1），**未覆盖三者同配**与 `dhcp-pxe-vendor` 覆写 | 扩展 NET-V12/V13/V16 |
| U-4 | `dhcp-reply-delay` 期间"对信号与后续 DHCP 报文失聪"的真实影响（[dnsmasq.c:2438-2446](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2438-L2446>) 注释） | 需实验 | 需测延迟窗口内并发 DISCOVER 的丢弃率与信号响应 | **NET-V22**（新）：delay=5s 时并发 N 个 DISCOVER，统计应答率与 SIGTERM 响应时延 |
| U-5 | `no-ping` 的 3s 归因（是否全由 ping 路径造成） | 需实验 | 沿用[版图 §3.10](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L490-L495>)：A/B 一致但未逐分支仪器化；`PING_CACHE_TIME` 命中时是否仍等待未知 | 扩展 NET-V04 |
| U-6 | 高负载下"地址可用"可能未经探测（[dhcp.c:775-795](</home/vcup/projects/dnsmasq/src/dhcp.c#L775-L795>) 的 60% 限流） | 需实验 | 需构造 >60% 探测率的负载，观察是否分配了实际冲突地址 | **NET-V23**（新）：限流触发时的地址冲突率 |
| U-7 | TFTP 交付全链（主链**已由 W 闭合**；仍未 U：真实固件读盘、跨 NAT、`netascii`、大文件块号回绕、服务端磁盘读失败注入） | 需实验（仅剩子项） | **已闭合（W）**：RRQ 时序与逐块字节、OACK 四选项协商与钳制、超时/重传/120s 放弃、`ERR_TID` 与各错误码、路径与权限三身份、并发与容量、监听面、与 DHCP 解耦——[TFTP 交付实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>) `cases/tftp-run.py` 45 用例 × 3 轮 45/45 PASS（构建 `dhcpv4pxe`=`123ea6d6…c60cca`），该文 §5 逐条列出仍未执行的子项（含未在版图 §6-2 中列过的 `netascii`、块号回绕、`read()` 失败注入） | NET-V19（已有，未运行） |
| U-8 | TFTP 权限与运行身份的关系（root vs nobody 的可读集差异） | 需实验（部分已闭合） | **已闭合（W）**：root 只看 `S_IROTH`、非 root + `--tftp-secure` 只看属主，**同一文件两种身份结论相反**（[TFTP 交付实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>) `tftp-g3-secure-root`/`tftp-g3-secure-nonroot`，构建 `dhcpv4pxe`=`123ea6d6…c60cca`）；**仍未 U**：非 root **且不加** `--tftp-secure` 的权限否定分支（该文 §5），以及 daemon 化 + 真实降权（`--user=nobody`）后的形态——本轮一律 `-d`，未测该部署形态 | NET-V19 变体 |
| U-9 | `leasefile-ro` + script 的 `init` 协议（stdout 当租约库的解析容错、失败退出码传播） | 需实验 | 只用 S 读了 [lease.c:172-231](</home/vcup/projects/dnsmasq/src/lease.c#L172-L231>)，未验证脚本输出格式契约 | **NET-V24**（新）：脚本 init 返回畸形/部分输出时的恢复行为 |
| U-10 | 租约文件格式的跨版本/跨实现兼容（man 自承 2.92 前后互读可能出问题） | 需规范核对 | 需读 CHANGELOG 与历史格式；Loimi 不沿袭格式，但迁移工具需要 | 迁移工具专项 |
| U-11 | relay 全链（v4 relay 与 split **已由 W 闭合**；v6 relay **部分闭合**；仍未 U：多跳级联 hops>1、真实交换机 option 82 注入、`--dhcp-proxy` 对已存在 lease 的改写、跨网段多跳路由） | 需实验（仅剩子项） | **已闭合（W）**：giaddr 注入与回包定向、普通 vs split 的 option 82 注入/透传/回显/剥离、回包 ingress 过滤、relay 后单播续租、同接口 relay+server 双 OFFER——[relay/租约/脚本实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>) `relay-*.sh` 9 用例 492 CHECK × 3 次重跑（构建 `dhcpv4pxe`=`123ea6d6…c60cca`）；**v6 relay 部分闭合（W）**：RELAY-FORW/RELAY-REPL 字节、option 9/79、link-address 选池、跳数上限 32——[DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) `v6-relay.py` B 块 7 例 35 断言，仅一级 relay，级联与嵌套仍 U（版图 §6-4 的「无 giaddr 拓扑实测」缺口已闭合，见该实验 §3.1/§3.2） | NET-V18（已有，未运行） |
| U-12 | **option 82 三处不对称**（入站读 / 出站加 / server 回显）的端到端可观察行为 | 需实验 + 需规范核对 | RFC 3046 §2.1/§2.2 要求与参考实现的"remote-id=ifindex"私有用法冲突（§4-B12） | NET-V18 扩展 |
| U-13 | RA/SLAAC 实际报文（RDNSS/DNSSL、`ra-param` 四参数、`ra-names` 与 privacy 地址的边界） | 需实验 | 沿用[版图 §6-5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L541>)：RA 报文未抓 | **NET-V25**（新）：RA 三态（`ra-only`/`ra-stateless`/`ra-names`）+ `ra-param` 覆盖 |
| U-14 | 有状态 DHCPv6（`IA_NA`）与 boot option 同包 | 需实验 | 沿用[版图 §6-6](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L541>)：实验全用 `ra-stateless` | 扩展 NET-V20 |
| U-15 | DUID 类型随 `leasefile-ro` 变化（`DUID-LLT` vs `DUID-LL`；`DUID-EN` 只来自显式 `--dhcp-duid`）的可观察后果 | 需实验 + 需规范核对 | [dhcp6.c:631-642](</home/vcup/projects/dnsmasq/src/dhcp6.c#L631-L642>) 只有 S；客户端把 DUID 变化视为新服务器的后果未测 | **NET-V26**（新）：重启前后 DUID 变化时客户端的重新 SOLICIT 行为 |
| U-16 | `match_bytes` 的 `DHOPT_HEX` vs 字符串分支差异（含[版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L319>) 记录的"引号字符串三态全未命中，原因未定位"） | 需实验 | 该 U 从能力版图继承，本文未能闭合 | **NET-V27**（新）：`dhcp-match` 三种写法（hex/通配/带引号）对同一 option 值的命中矩阵 |
| U-17 | BOOTP tag 与 DHCP tag 的命名空间是否共用一个池（`bootp` 是保留 tag 名吗？配置里能用 `tag:bootp` 吗？） | 需实验 | 本文只读到 tag 被追加（[rfc2131.c:606-610](</home/vcup/projects/dnsmasq/src/rfc2131.c#L606-L610>)），未验证与用户 tag 的冲突处理 | NET-V21 变体 |
| U-18 | `dhcp-alternate-port` 与 4011、TFTP 69 的端口共存冲突 | 需实验 | 只读到端口赋值（[option.c:4642-4657](</home/vcup/projects/dnsmasq/src/option.c#L4642-L4657>)），`PXE_PORT` 是常量 4011 不可配（[dhcp-protocol.h:20](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L20>)） | 资源协调专项 |
| U-19 | 编译开关对本文结论的作用域（`HAVE_LUASCRIPT`/`HAVE_SCRIPT` 默认关，影响 F9 一半选项） | 需规范核对 | 本文默认值取 `src/config.h` 源码默认，**不等于发行版包**（沿用[版图 §6-1](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L537>)） | — |
| U-20 | 真实固件/客户端的接受度（本文所有报文形态结论都只到合成帧或 S） | 需实验 | 沿用[版图 §6-9](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L544>)：无真实 PXE ROM/UEFI/iPXE 参与 | NET-V12~V16 全部 |

**U-1 是本清单唯一的"需用户裁定"项**，其余为技术待办。按 [requirements:26](</home/vcup/projects/loimi/docs/requirements.md#L26>)，缩减覆盖必须显式记录理由并获用户确认，不得以"尚未核查"静默收缩。

---

## 6. 索引与相关文档

### 6.1 本文新增/收紧的上游文档落点

| 文档 | 建议改动 | 依据 |
| --- | --- | --- |
| [capability-matrix](</home/vcup/projects/loimi/docs/capability-matrix.md>) L-LAN-01 | 补 BOOTP 交换形态的缺口说明（当前完全无条目） | §2.8、C-03 |
| [capability-matrix](</home/vcup/projects/loimi/docs/capability-matrix.md>) L-LAN-02 | 引用本文 §2.7 作为 leaf 级证据；把「取用判据」五值纳入该行 | §1.7、§4 |
| [network design §3](</home/vcup/projects/loimi/docs/models/network/design.md#L106>) | `BootDecision` 输入补 `exchange_form` / `boot_channel` / `capability_scope` | §3.1 |
| [network design §8](</home/vcup/projects/loimi/docs/models/network/design.md#L216-L243>) | 新增 NET-V21~V27 | §5 |
| [network GLOSSARY](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L52>) | 「启动客户端」的 "DHCP/BOOTP" 与 `BootDecision` 现状不一致，需收口 | §2.8.3 |
| [requirements:29](</home/vcup/projects/loimi/docs/requirements.md#L29>) | "option 编码错误显式失败" 的具体靶子见 §4-B1 / B11 | §4 |
| [资源设计 §2.4](</home/vcup/projects/loimi/docs/models/resources/design.md#L89-L160>) | 角色键增加 `exchange_form` 维度 | §2.8.3 |

### 6.2 相关文档

- [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)：W 证据的来源；本文**不在其外新增任何实测**。
- [DHCP / PXE / iPXE 集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md>)：`BootDecision` seam 与三方冲突候选。
- [三方对账](</home/vcup/projects/loimi/docs/research/three-way-reconciliation.md>)：Landscape / dae / dnsmasq 能力对照表（R02 启动提示三档、R05 TFTP 交付与本文 §2.4/§2.13 互为补充）。
- [网络设计](</home/vcup/projects/loimi/docs/models/network/design.md>) §3、§8；[网络词汇](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md>)。
- [资源设计](</home/vcup/projects/loimi/docs/models/resources/design.md>) §2.4（DHCP 角色键与独占条件）、§2.2（冲突域）。
- [requirements](</home/vcup/projects/loimi/docs/requirements.md>)「DHCP、PXE/iPXE 与启动交付」「dnsmasq 功能覆盖范围」。

### 6.3 源码入口速查

| 主题 | 文件 | 关键行 |
| --- | --- | --- |
| 长选项表（195 条目） | `src/option.c` | 条目 [211-405](</home/vcup/projects/dnsmasq/src/option.c#L211-L405>)，数组 [208](</home/vcup/projects/dnsmasq/src/option.c#L208>)-[407](</home/vcup/projects/dnsmasq/src/option.c#L407>) |
| 帮助表与 rept 类型 | `src/option.c` | [415-842](</home/vcup/projects/dnsmasq/src/option.c#L415-L842>) |
| 源码默认值 | `src/config.h` | [38-57](</home/vcup/projects/dnsmasq/src/config.h#L38-L57>)、[185-207](</home/vcup/projects/dnsmasq/src/config.h#L185-L207>)、[211-243](</home/vcup/projects/dnsmasq/src/config.h#L211-L243>) |
| 运行期默认赋值 | `src/option.c` | [5967-5988](</home/vcup/projects/dnsmasq/src/option.c#L5967-L5988>) |
| option 解析主函数 | `src/option.c` | `parse_dhcp_opt()` [1456-2000](</home/vcup/projects/dnsmasq/src/option.c#L1456-L2000>) |
| DHCPv4 应答主体 | `src/rfc2131.c` | `dhcp_reply()` [75](</home/vcup/projects/dnsmasq/src/rfc2131.c#L75>)、`do_options()` [2605](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2605>)、`handle_encap()` [2960](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2960>) |
| 纯 BOOTP | `src/rfc2131.c` | [564-693](</home/vcup/projects/dnsmasq/src/rfc2131.c#L564-L693>) |
| PXE / ProxyDHCP / 4011 | `src/rfc2131.c` | [877-1056](</home/vcup/projects/dnsmasq/src/rfc2131.c#L877-L1056>)、`pxe_opts()` [2437](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2437>)、`pxe_uefi_workaround()` [2392](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2392>) |
| tag 与 option 过滤 | `src/dhcp-common.c` | `run_tag_if()` [112](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L112>)、`pxe_ok()` [134](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L134>)、`option_filter()` [150](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L150>)、`match_netid()` [224](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L224>)、`match_bytes()` [290](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L290>) |
| DHCPv6 应答 | `src/rfc3315.c` | `dhcp6_no_relay()` [272](</home/vcup/projects/dnsmasq/src/rfc3315.c#L272>)、ORO 门控 [1316-1332](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1316-L1332>) |
| RA | `src/radv.c` | `ra_init()` [71](</home/vcup/projects/dnsmasq/src/radv.c#L71>)、`send_ra()` [579](</home/vcup/projects/dnsmasq/src/radv.c#L579>)、`periodic_ra()` [789](</home/vcup/projects/dnsmasq/src/radv.c#L789>)、`calc_*()` [997-1035](</home/vcup/projects/dnsmasq/src/radv.c#L997-L1035>) |
| 租约 | `src/lease.c` | `lease_init()` [166](</home/vcup/projects/dnsmasq/src/lease.c#L166>)、`lease_update_file()` [278](</home/vcup/projects/dnsmasq/src/lease.c#L278>)、`lease_prune()` [613](</home/vcup/projects/dnsmasq/src/lease.c#L613>) |
| 事件/脚本 | `src/helper.c` | `create_helper()` [79](</home/vcup/projects/dnsmasq/src/helper.c#L79>)、`queue_script()` [777](</home/vcup/projects/dnsmasq/src/helper.c#L777>)、env 注入 [587-667](</home/vcup/projects/dnsmasq/src/helper.c#L587-L667>) |
| TFTP | `src/tftp.c` | `tftp_request()` [44](</home/vcup/projects/dnsmasq/src/tftp.c#L44>)、`check_tftp_fileperm()` [538](</home/vcup/projects/dnsmasq/src/tftp.c#L538>)、`check_tftp_listeners()` [621](</home/vcup/projects/dnsmasq/src/tftp.c#L621>)、`do_tftp_script_run()` [1024](</home/vcup/projects/dnsmasq/src/tftp.c#L1024>) |
| 指标 | `src/metrics.h` / `src/metrics.c` | [26-38](</home/vcup/projects/dnsmasq/src/metrics.h#L26-L38>) / [30-31](</home/vcup/projects/dnsmasq/src/metrics.c#L30-L31>) |
| 端口常量 | `src/dhcp-protocol.h` | [16-20](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L16-L20>) |
| inotify 与动态目录 | `src/inotify.c` | [193-278](</home/vcup/projects/dnsmasq/src/inotify.c#L193-L278>)、[280-390](</home/vcup/projects/dnsmasq/src/inotify.c#L280-L385>) |
| SIGHUP 重载范围 | `src/dnsmasq.c` | [1845-1870](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1845-L1870>) |

---

**证据边界声明：**本文全部结论为 S（已读源码）。凡标 W 处均为**从他文转引**，且已注明出处章节；本文**没有**运行 dnsmasq、没有抓包、没有编译、没有修改参考树。S 只说明"这一版代码这样写"，不说明行为正确、不说明已在任何内核或客户端上验证。所有 §5 未闭合项在闭合前不得写入验收通过记录。
