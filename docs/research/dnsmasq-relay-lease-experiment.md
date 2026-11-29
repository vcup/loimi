# dnsmasq relay / split-relay / 租约持久化 / dhcp-script 隔离报文实验

研究日期：2026-11-25 UTC。范围：只读 checkout `/home/vcup/projects/dnsmasq`（HEAD `cf08eee`）、[`harness/dnsmasq/`](</home/vcup/projects/loimi/harness/dnsmasq>) 的树外构建与隔离 netns 用例、Loimi 网络/资源/验收合同文档。

本文只补既有研究的一处空白：**relay、split-relay、租约文件持久化与恢复、`--dhcp-script` 事件**此前只有源码阅读（S），没有 giaddr 拓扑实测。已闭合的 ProxyDHCP 4011 三前提、两 server 同 server-id 的 NAK+ACK（20/20）**没有重跑**，本文一律引用既有结论。

---

## 0. 证据分级与本节必读的限制

| 标记 | 含义 |
| --- | --- |
| **S** | 已读该 commit 源码并定位到行；只表示"读了这段代码" |
| **M** | 仅 man page / CHANGELOG 文字声明，未追到实现 |
| **W** | 在本文记录的那一份构建上**实收了报文或脚本调用**，给出构建 sha256、用例名、重跑次数 |
| **U** | 未核查 / 未运行，见 §7 |

三条必须连带引用的限制（与 [`harness/dnsmasq/README.md` §0](</home/vcup/projects/loimi/harness/dnsmasq/README.md>) 同源）：

1. **W 不是 RFC 合规判定。** 本文描述"这一份构建 + 这组合成报文 + 这个内核"的行为。观察到 split-relay 剥离 option 82，**不能**推出 dnsmasq 满足 RFC 3046；观察到 server 不丢弃 `giaddr=0` 且带 option 82 的入包，**不能**推出它违反或不违反 RFC 3046 §2.1——本文没有做任何合规评判。
2. **W 不是真实网络证据。** 拓扑是三个 netns 用 veth 连成的一条链（`client — relay — server`），没有真实交换机、没有广播域边界、没有第三方 relay 设备。真实 relay 设备（交换机 DHCP snooping / option 82 注入）行为仍是 **U**。
3. **W 不是 Loimi 功能证据。** Loimi 当前无实现；本文只描述 dnsmasq。

**构建身份（所有 W 共用）**

| 项 | 值 |
| --- | --- |
| profile | `dhcpv4pxe` |
| sha256 | `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` |
| 字节 | 497696 |
| commit | `cf08eeee12b0f76a1259736c7795bfae82e08d2c`（`v2.93test4-11-gcf08eee`，工作树 clean） |
| COPTS | `-DHAVE_DHCP -DHAVE_DHCP6 -DHAVE_TFTP -DHAVE_SCRIPT -DHAVE_LINUX_NETWORK -DNO_ID` |
| 工具链 | gcc 16.2.1、GNU Make 4.4.1、python3 3.14.8、util-linux 2.42.4 |
| 复现 | `harness/dnsmasq/build-dnsmasq.sh --profile dhcpv4pxe` |

同一 commit 换编译器或 CFLAGS 会改变哈希；`build-dnsmasq.sh` 在哈希不匹配时以 exit 2 退出而不是假装通过。

---

## 1. 环境与方法

### 1.1 为什么必须多 netns

单 netns 内的 veth 对会回环（[`README.md` §4](</home/vcup/projects/loimi/harness/dnsmasq/README.md>)），无法把"广播被同机另一端听到"与"真的经 relay 转发"区分开。本组用例因此把 client / relay / server 各放进一个 `unshare -n` 持有进程的 netns，veth 两端分属不同 netns，报文必须真的跨 netns。

```text
[client ns]  ceth0 (无 IPv4 地址)  ══veth══  rcli0 10.x.1.1/24 [relay ns]
[relay ns]   rsrv0 10.x.2.1/24     ══veth══  seth0 10.x.2.2/24 [server ns]
```

- relay：`dnsmasq -d --dhcp-relay=<client-facing>,<server>`（或 `--dhcp-split-relay`），无 `dhcp-range`。
- server：`dhcp-range` 落在客户端真实网段上，server 自己**没有**该网段的接口，地址只能靠 giaddr（或 option 82 subnet-select）选中。
- 抓包：`cases/relay-lib-frame.py sniff`（AF_PACKET，标准库）。不能用 tcpdump/scapy（镜像里没有），也不能用 UDP:68 socket（客户端拿到租约前接口无地址，见 README §4.4）。
- 客户端：同文件的 `client` 子命令，支持 `discover` / `dora` / `request-init-reboot` / `request-renew` / `release` / `leasequery`，可注入任意 option（含 82）。

### 1.2 环境硬约束（实测踩到并已处理）

| 约束 | 处理 | 出处 |
| --- | --- | --- |
| 默认 netns 无 `CAP_NET_ADMIN`/`CAP_NET_RAW` | `unshare -Urn --map-root-user` 内执行 | README §4.1 |
| userns 内 `setgroups=deny` | dnsmasq 一律 `-d` 前台 | README §4.2 |
| `--log-facility=<file>` 会多一条 chown 告警 | 用 `--log-facility=-` + shell 重定向 | README §4.3 |
| 跨 netns 的 relay 需要转发生效 | userns 内 `net.ipv4.ip_forward` 已是 1（只读继承），无需也无法 `sysctl -w`（EPERM） | 本次实测 |
| `ip route add ... via <gw>` 在链路 down 时报 `Nexthop has invalid gateway` | 先 `ip link set up` 再配路由 | 本次实测 |
| 单播续租/RELEASE 源地址必须是 ciaddr | 客户端 netns 临时把租约地址挂到 ceth0，用完 flush | 本次实测 |
| `--dhcp-lease-max` / 冲突探测会改变首包时序 | relay 观察用例统一加 `--no-ping`，只在专门用例里显式打开 | 见 §3.1、§3.5 |

### 1.3 用例与共同脚手架

| 文件 | 作用 |
| --- | --- |
| [`cases/relay-lib-case.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-lib-case.sh>) | 参数、userns 再执行、产物目录、`CASE_BEGIN/OBS/CHECK/CASE_RESULT` 机器可读行、退出码 |
| [`cases/relay-lib-topo.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-lib-topo.sh>) | 多 netns spawn、跨 netns veth、dnsmasq 起停、探针执行 |
| [`cases/relay-lib-frame.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-lib-frame.py>) | DHCPv4 构造/解析/嗅探/客户端（含 82 子选项分解、重传） |
| [`cases/lease-ttl-query.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lease-ttl-query.py>) | 最小 DNS A 查询（只为观察 `--dhcp-ttl`） |

输出约定（每用例一行，便于 grep / diff）：

```text
CASE_BEGIN  case=<名> sha256=<二进制> commit=<源码> ts=<UTC> repeat=<n>
OBS         case=<名> <k=v> ...          # 单个观察事实
CHECK       case=<名> name=<断言> expect=<值> actual=<值> verdict=PASS|FAIL|SKIP
CASE_RESULT case=<名> verdict=... passed=<n> failed=<n> skipped=<n> sha256=<...> runs=<n> artifacts=<dir>
```

退出码：0 = 全部断言通过（允许 SKIP）；1 = 有 FAIL；2 = 环境不足（无 userns，自动降级为 SKIP 而非假装通过）。

复跑单例：

```bash
cd harness/dnsmasq/cases
./relay-giaddr.sh --repeat 3            # 产物落到 /tmp/dnsmasq-relay-<case>-<ts>
./lease-persist.sh --bin /tmp/dmsq-build/dnsmasq
```

---

## 2. 用例矩阵与总账

**本文全部 W 的构建 sha256 = `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca`，每例重跑 3 次（`--repeat 3`），共 492 条 CHECK，0 FAIL 0 SKIP。**

| # | 用例 | 覆盖的缺口 | 重跑 | CHECK | 结果 |
| --- | --- | --- | --- | --- | --- |
| 1 | [`relay-giaddr.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-giaddr.sh>) | 问题 1：giaddr 注入、回包目的地址、转发回客户端 | 3 | 39 | PASS |
| 2 | [`relay-split.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-split.sh>) | 问题 2：split-relay 双向地址、option 82 注入/剥离、server-id 覆盖 | 3 | 45 | PASS |
| 3 | [`relay-option82.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-option82.sh>) | 问题 1 补充：82 透传/回显/剥离、circuit-id/remote-id tag、`--dhcp-proxy`、回包 ingress 过滤 | 3 | 48 | PASS |
| 4 | [`relay-renew.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-renew.sh>) | 问题 1 补充：relay 后直接单播续租、proxy 续租、relay+server 同接口 | 3 | 33 | PASS |
| 5 | [`relay-delayed-reply.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-delayed-reply.sh>) | 本次意外发现：应答被延后时首条转发的时序行为 | 3 | 24 | PASS |
| 6 | [`lease-persist.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lease-persist.sh>) | 问题 3：落盘/恢复/`--leasefile-ro`/`--dhcp-lease-max`/过期 prune/DEFLEASE/`--dhcp-ttl` | 3 | 72 | PASS |
| 7 | [`lease-query.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lease-query.sh>) | 问题 3 补充：RFC 4388 leasequery 分支 | 3 | 51 | PASS |
| 8 | [`script-events.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/script-events.sh>) | 问题 4：事件类型/argv/环境变量/触发时机/`--dhcp-scriptuser`/`script-arp`/`script-on-renewal` | 3 | 90 | PASS |
| 9 | [`alloc-policy.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/alloc-policy.sh>) | 问题 5+6：`--dhcp-sequential-ip`/`--dhcp-authoritative`/`--dhcp-broadcast`/`--dhcp-reply-delay`/`--dhcp-no-override`/`--dhcp-host` 三匹配/`--dhcp-ignore*`/shared-network | 3 | 90 | PASS |

产物目录（可丢弃，不在仓库内）：`/tmp/dnsmasq-relay-final/<case>/{run1,run2,run3}/`，每次运行含 `*.conf`、`dnsmasq` 日志、`*.leases`、`sniff-*.jsonl`（逐帧 JSON）、`client.jsonl`（收发逐帧）。

---

## 3. 逐项结果

### 3.1 问题 1：DHCPv4 relay（giaddr 注入与回包路径）

用例 [`relay-giaddr.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-giaddr.sh>)，W，3 次，39 CHECK 全 PASS，三次取值一致。

配置：relay `--dhcp-relay=10.10.1.1,10.20.1.2`；server `dhcp-range=10.10.1.50-99`，server 上无 10.10.1.0/24 接口。

| 观察 | 三次实测值 |
| --- | --- |
| relay→server 帧的 BOOTP `giaddr` | `10.10.1.1`（= relay 的 **client-facing** 地址） |
| `hops` | `1`（客户端发出时 0，relay 递增 1） |
| relay→server 帧的 IP 源地址 | `10.10.1.1`（client-facing，不是 server-facing `10.20.1.1`） |
| relay→server 帧的 IP 目的 | `10.20.1.2`，UDP 67 |
| server→relay 帧的 IP 目的 | `10.10.1.1`（= giaddr），UDP 目的端口 **67**（不是 68、不是广播） |
| relay→client 帧的 IP 目的 | `255.255.255.255`，UDP 68 |
| 客户端 ACK 里的 `giaddr` | `10.10.1.1`（relay 不改写回程 giaddr） |
| 客户端 ACK 里的 `server-id` | `10.20.1.2`（server 自身地址，未配 proxy） |
| 客户端看到的 `option 82` | 无（纯 relay 不注入） |
| server 日志 | `DHCPACK(seth0) 10.10.1.63 ...` |
| 租约文件 | `1795595779 02:00:00:0a:00:01 10.10.1.63 relaycli 01:02:00:00:0a:00:01` |

**W-1（relay 基本路径）**：在这份构建上，单播 relay 的 giaddr 注入、hops 递增、server 回包定向到 giaddr:67、relay 再以广播送回客户端 68，全部按 `src/dhcp.c` 的 relay 分支（[dhcp.c:305-330](</home/vcup/projects/dnsmasq/src/dhcp.c#L305-L330)、[dhcp.c:395-415](</home/vcup/projects/dnsmasq/src/dhcp.c#L395-L415)、[rfc2131.c:3058](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3058>)）如源码所示实现。构建 sha256 见 §0，用例 `relay-giaddr`，重跑 3 次。

**与静态阅读一致**：源码注释里 `dest.sin_port = htons(daemon->dhcp_server_port)`（[dhcp.c:410](</home/vcup/projects/dnsmasq/src/dhcp.c#L410>)）——server 回包确实发到 relay 的 **67** 而不是 68。这一点在静态阅读时容易被误读为"回给 relay 的 68"，实测确认是 67。这也意味着抓包判据不能要求"两端端口都在 {67,68} 之外还各是什么"，`relay↔server` 方向两端都是 67。

`option 82` 与 relay 的组合、以及回包 ingress 过滤，见 §3.3。

### 3.2 问题 2：split-relay

用例 [`relay-split.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-split.sh>)，W，3 次，45 CHECK 全 PASS。

配置：`--dhcp-split-relay=10.10.1.1,10.20.1.2,rsrv0`（第 1 项 = client-facing 地址，第 2 项 = server 地址，第 3 项 = server-facing 接口）。server 上同时配了 `10.10.1.50-99` 与 `10.30.1.50-99` 两个 range，且 server 两个网段都没有接口——地址只能靠 option 82 的 subnet-select 选中。

| 观察 | 实测值（3 次一致，仅 ifindex 随拓扑变化） |
| --- | --- |
| relay→server `giaddr` | `10.20.1.1` = **server-facing** 地址（对比 §3.1 的 client-facing） |
| relay→server IP 源 | `10.20.1.1` |
| relay→server `option 82` | `05:04:0a0a0101 0b:04:0a0a0101 0a:01:00 02:04:0000000X` |
|  └ 子选项 5（subnet-select） | `10.10.1.1` = client-facing 地址 |
|  └ 子选项 11（serverid-override） | `10.10.1.1` = client-facing 地址 |
|  └ 子选项 10（flags） | `00`（客户端广播入包 → unicast 位不置） |
|  └ 子选项 2（remote-id） | client-facing 接口的 ifindex，大端 4 字节（三次分别 `2`/`6`/`10`，与当次 `rcli0` 的 ifindex 一致） |
| server→relay IP 目的 | `10.20.1.1`（= giaddr） |
| server 回包 `server-id` | `10.10.1.1`（被子选项 11 **覆盖**为 client-facing 地址） |
| 分配的地址 | `10.10.1.64`（落在 subnet-select 指定的网段，**不是** 10.30.1.x） |
| relay→client `option 82` | **无**（已剥离） |
| relay→client `giaddr` | `10.20.1.1`（回程不改写） |
| relay 日志 | `DHCP split-relay from 10.10.1.1 to 10.20.1.2 via rsrv0` |

**W-2（split-relay 语义）**：这份构建上，split-relay 把"决定客户端子网的地址"与"server 回话的地址"真正拆开了——giaddr 用 server-facing 地址，client-facing 地址进 option 82 的 subnet-select(5) 与 serverid-override(11)，remote-id(2) 承载 client-facing 接口的 ifindex 用于回程选路；server 的 `server-id` 被 11 覆盖成 client-facing 地址，使客户端后续单播仍然回到 relay。用例 `relay-split`，重跑 3 次。

**W-3（split-relay 剥离 option 82）**：relay→client 的报文里 option 82 **整段消失**，与 [rfc2131.c:3246-3252](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3246-L3252>) 的 `*opt = OPTION_END; memset(...)` 一致。注意这是 split 分支专有行为；普通 relay 不剥（见 §3.3 的 W-5）。

**与静态阅读的一致/差异**：
- 一致：`relay_upstream4` 里 split 分支写 `endopt[1] = 21`（长度 21）、子选项顺序 5/11/10/2，实测 option 82 总长 23 字节（2 头 + 21）= `05:04..0b:04..0a:01..02:04..`，完全对得上。
- **需要注意的实现细节（S，不是 W 结论的越界）**：`relay_upstream4` 只在 `relay->local.addr4.s_addr == iface_addr.s_addr` 时进 split 分支（[rfc2131.c:3102](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3102>)），也就是**收到请求的接口地址必须等于配置的第一项**。这解释了为什么本实验必须把 10.10.1.1 配在 `rcli0` 上，而不能只配在别的接口。

### 3.3 问题 1 补充：option 82 的注入/透传/回显，与回包 ingress 过滤

用例 [`relay-option82.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-option82.sh>)，W，3 次，48 CHECK 全 PASS。

| 编号 | 场景 | 实测结果 |
| --- | --- | --- |
| O1 | 普通 relay，客户端不带 82 | relay→server **无** 82；客户端拿 ACK（不注入） |
| O2 | 普通 relay，客户端自带 `01:04:aa:bb:cc:dd` | relay→server **原样透传**同一字节串（不改写、不追加） |
| O3 | server 对 O2 的应答 | server→relay 的 OFFER 原样回显同一 82 |
| O4 | relay 回传给客户端 | 82 **仍在**（普通 relay 不剥离，与 split 相反） |
| O5 | `--dhcp-circuitid=set:circ,aa:bb:cc:dd` + 82 子选项 1 = `aa:bb:cc:dd` | tag `circ` 生效：`tags: circ, seth0`，该 tag 的 `domain-name` 下发为 `from-circuit` |
| O6 | `--dhcp-remoteid=set:rem,00:00:00:2a` + 子选项 2 = `00:00:00:2a` | tag `rem` 生效，下发 `from-remote` |
| O7 | circuit-id = `de:ad:be:ef`（不匹配） | **不打** tag，无 `domain-name` |
| O8 | server 收到 `giaddr=0` 且带 82 的 DISCOVER | **仍然应答**（OFFER + 原样回显 82） |
| O9 | `--dhcp-proxy` | `server-id` 从 server 自身 `10.71.2.2` 改写为 relay 地址 `10.71.1.1` |
| O10 | `--dhcp-relay=...,rsrv1`（指定**错误**的 server-facing 接口） | server 两次都发了 OFFER（两个不同 xid），relay 只转发从 `rsrv0` 到达的那一个；错误接口来的被丢弃 |

**W-4（option 82 的四种角色）**：这份构建上，普通 relay 对 82 只做**透传**（不注入、不改写、不剥离），server 对收到的 82 **原样回显**，`--dhcp-circuitid` / `--dhcp-remoteid` 按**精确字节**匹配打 tag（不匹配则不打）。用例 `relay-option82`，重跑 3 次。

**W-5（普通 relay 不剥离 82；split relay 剥离）**：O2/O4 与 W-3 构成一对反向事实。这是同一份二进制里 `relay_reply4` 的 split 分支专有逻辑（[rfc2131.c:3240-3252](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3240-L3252>)）与普通分支（只有 `else if (giaddr == local) return_iface = ...`，[rfc2131.c:3254](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3254>)）的直接差别。**引用时必须区分这两种 relay 模式**，不能说"dnsmasq relay 会剥离 option 82"。

**W-6（回包 ingress 过滤可用）**：`--dhcp-relay=<local>,<server>,<iface>` 的第三参数确实按到达接口过滤 server 回包：从错误接口到达的应答被丢弃，server 侧日志显示它确实发了两份 OFFER。这对应 man page "controls on which interface DHCP replies from the server will be accepted"，也与 [rfc2131.c:3257](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3257>) 的 `wildcard_match(relay->interface, arrival_interface)` 一致。

**W-7（`giaddr=0` + option 82 的入包不被丢弃）**：O8 实测 server 照样应答并回显 82。**这是负面观察，不是合规判定**：本文没有据此判断 dnsmasq 是否违反 RFC 3046 §2.1，也没有测试这种报文在真实交换机/真实 relay 拓扑下的后果。对 Loimi 的意义见 §6（B-07 要求的"缺 giaddr 的 relay 交互按非法输入拒绝"在 dnsmasq 上**没有**对应行为，不能照抄）。

### 3.4 问题 1 补充：relay 之后的续租路径

用例 [`relay-renew.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-renew.sh>)，W，3 次，33 CHECK 全 PASS。

| 编号 | 场景 | 实测结果 |
| --- | --- | --- |
| R1 | 经 relay 完成 DORA | ACK，`giaddr=10.73.1.1`，`server-id=10.73.2.2`，租约 `10.73.1.88` |
| R2 | 客户端把租约地址挂上接口后，**直接单播** RENEWING 到 server（不经 relay） | **ACK**，同址 `10.73.1.88`（server 接受） |
| R3 | relay 侧是否看到这次续租 | 只看到 DORA 那 4 帧，续租的两帧没有经过 relay |
| R4 | server 加 `--dhcp-proxy`：`server-id` 变成 relay 地址，客户端单播续租到 **relay** | ACK；relay 把续租补上 giaddr 转发给 server（server 侧抓包看到 REQUEST） |
| R5 | **同一个 dnsmasq** 在 client-facing 接口同时配 `dhcp-range` 与 `dhcp-relay` | relay 转发了 DISCOVER（日志 `DHCP relay at`），**同时**本地 server 也用本地池回了 OFFER；客户端最终选了本地那条（`10.73.1.105`，落在本地池 `100-120`） |

**W-8（续租路径可达）**：经 relay 拿到租约后，客户端直接单播给 server 续租可以成功——relay 不是续租的必经路径（与 man page "A normal DHCP relay agent is only used to forward the initial parts of a DHCP interaction" 一致）。用例 `relay-renew`，重跑 3 次。

**W-9（`--dhcp-proxy` 让续租仍走 relay）**：加 `--dhcp-proxy` 后 server-id 被改写为 relay 地址，客户端的单播续租打到 relay，relay 补 giaddr 再转发，续租成功。这是"要保证所有交互都经过 relay"时的实际做法。同一用例，重跑 3 次。

**W-10（同接口 relay+server 时两者都生效）**：这一条**与 man page 的字面表述不一致**，见 §5。

### 3.5 问题 5 相关：应答被延后时 relay 的首条转发（本次意外发现）

用例 [`relay-delayed-reply.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-delayed-reply.sh>)，W，3 次，24 CHECK 全 PASS。

三个 netns 拓扑不变，只调整 server 的应答时机：

| 编号 | server 配置 | 第 1 个客户端（单发 DISCOVER，不重传） | relay 转发次数 | server 发出 OFFER |
| --- | --- | --- | --- | --- |
| D0 | `no-ping`，无延迟 | **ACK** | 2 | 1 |
| D1 | `no-ping` + `dhcp-reply-delay=1` | **边界，跨运行不稳定**：本轮全部观察（含脚本内 3 次与手工探针 2 次）里 ACK 与 NONE 都出现过（约各半） | 1 或 2 | 1 |
| D2 | `no-ping` + `dhcp-reply-delay=2` | **NONE**（3/3） | 1 | 1 |
| D3 | `no-ping`，无延迟，连续 3 个客户端 | ACK / ACK / ACK | — | 3 |
| D4 | `no-ping` + `dhcp-reply-delay=2`，连续 3 个客户端 | **NONE** / ACK / ACK | 5 | 3 |

补充（不在脚本里，手工探针，`/tmp` 不引用为资产）：把 `--no-ping` 去掉（即启用默认冲突探测，PING_WAIT ≈3s）后，单发 DISCOVER 在 3 次全新拓扑里 **3/3** 都拿不到 OFFER；而 `--dhcp-reply-delay` 取 1s 时是部分失败、取 2s 时稳定失败。

**W-11（首条延后应答的转发失败是可复现的）**：server 确实发出了 OFFER（server 日志与 server 侧抓包都能看到），但 relay 没有把它送到客户端；且后续客户端恢复正常。这与默认的冲突探测等待（`--no-ping` 的 0.000s vs 3.004s，既有 W 结论，本文不重跑）叠加后，会让**第一次**完整 DORA 在 relay 拓扑下失败。

**机制是 U，不写成结论。** 本文只确认：现象可复现、server 侧确实发了、只影响第一条、去掉延后即消失。可能的解释（冲突探测/`delay_dhcp` 期间"对后续 DHCP 报文失聪"与 relay 侧状态、或内核邻居/`ip_forward` 路径的时序）**都没有被证实**，见 §7 的 U-03。放在这里的意义是操作性的：**用 relay 拓扑做实验时，server 必须加 `--no-ping`（或显式固定 `--dhcp-reply-delay`），否则会得到看似随机的失败**。本组其余 relay 用例已统一 `--no-ping`，这是刻意的实验设计而不是隐藏失败。

### 3.6 问题 3：租约持久化与恢复

用例 [`lease-persist.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lease-persist.sh>)，W，3 次，72 CHECK 全 PASS，三次取值一致（epoch 值随运行时间变化，结构不变）。

| 编号 | 场景 | 实测结果 |
| --- | --- | --- |
| P1 | 正常 DORA 后租约落盘 | `1795603187 02:00:00:44:00:01 10.44.0.53 persist-cli 01:02:00:00:44:00:01`（5 字段：expiry-epoch MAC IP hostname client-id） |
| P2 | 杀进程重启后同一客户端 | OFFER 仍是 `10.44.0.53`（同址恢复），重启日志无 `failed to parse lease database` |
| P3 | 预写一条租约（`10.44.0.77 handed`）后启动，客户端 INIT-REBOOT 请求 .77 | **ACK**，`yiaddr=10.44.0.77`（被读取并认可） |
| P4 | `--leasefile-ro`（不带 script） | 仍正常发租约（ACK），租约文件**内容一字未动**（预置的 `SENTINEL_SHOULD_NOT_CHANGE` 原样保留） |
| P5 | `--leasefile-ro` + `--dhcp-script`，脚本 `init` 输出一行租约 | 脚本 `init` 被调用（其 stderr 进 dnsmasq 日志），客户端 INIT-REBOOT 该地址得 **ACK**；文件仍是 `SENTINEL2` 未被写 |
| P6 | `--dhcp-lease-max=1`，第 2 个客户端 | 第 1 个 ACK；第 2 个**先收到 OFFER**，REQUEST 阶段得 **NAK**，日志 `no leases left`；租约文件只有 1 行 |
| P7 | 租约文件里一条已过期 + 一条有效，重启 | 过期那条被 prune 移除，有效那条保留并可 ACK |
| P8 | `dhcp-range` 不写 lease time | OFFER 的 option 51 = `3600`（DEFLEASE） |
| P9 | `--dhcp-ttl=42` + `domain=lab`，查询 `ttlcli.lab` 的 A 记录 | `TTL=42 ADDR=10.44.0.67`（租约派生名字的 DNS TTL 被 `--dhcp-ttl` 覆盖） |

**W-12（租约恢复）**：写入租约文件后重启，同一客户端拿回**同一地址**；人工预写的租约（含 hostname、可含 client-id）会被读取并在 INIT-REBOOT 时被认可；已过期条目在启动时被 prune。用例 `lease-persist`，重跑 3 次。

**W-13（`--leasefile-ro` 的两种形态）**：不带 `--dhcp-script` 时完全不用租约文件（既不读也不写，文件原样不动）但仍正常服务；带 `--dhcp-script` 时用脚本的 `init` 输出作为初始数据库，文件依然不被写。用例 `lease-persist`，重跑 3 次。

**W-14（`--dhcp-lease-max` 耗尽的表现）**：达到上限时 **OFFER 照发**，到 REQUEST 才 NAK（`no leases left`）。这一点与"直接拒绝 DISCOVER"的直觉不同：地址在 OFFER 阶段只是候选，真正的 `lease4_allocate` 在 REQUEST 阶段（[rfc2131.c:1550-1560](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1550-L1560>)）。对客户端的可观察后果是"先看到 OFFER 再被拒绝"，而不是"没有应答"。用例 `lease-persist`，重跑 3 次。

**W-15（`--dhcp-ttl` 的落点）**：`--dhcp-ttl` 影响的不是 DHCP 报文（option 51 仍是 3600），而是**租约派生名字在 DNS 应答里的 TTL**（实测 42）。区分这两者对被测实现的记账很重要。

### 3.7 问题 3 补充：leasequery（RFC 4388）

用例 [`lease-query.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lease-query.sh>)，W，3 次，51 CHECK 全 PASS。

| 编号 | 场景 | 实测结果 |
| --- | --- | --- |
| L1 | `--leasequery`，`giaddr=255.255.255.255`，按 ciaddr 查已分配地址 | **LEASEACTIVE**：`ciaddr=10.72.0.60`（租约地址）、`chaddr=02:00:00:72:00:09`、client-id、lease-time 3600/3599 回填 |
| L2 | 查池内未分配地址 | **LEASEUNASSIGNED** |
| L3 | 查池外地址 | **LEASEUNKNOWN** |
| L4 | 未配 `--leasequery` | **无应答**，日志也无 `DHCPLEASEQUERY` |
| L5 | 配了 `--leasequery` 但 `giaddr` 是普通地址 | **无应答**（日志有 `DHCPLEASEQUERY` 但没有回包） |
| L6 | `--leasequery=10.99.0.0/16`，来源 `10.72.0.2` | 无应答 + 日志 `leasequery from 10.72.0.2 not permitted`；把允许网段改成 `10.72.0.0/24` 后 **LEASEACTIVE** |
| L8 | `--leasequery` 下正常 DORA（带 82 与 vendor class） | 租约文件追加两行 extras：`agent-info 10.72.0.99 01:04:ca:fe:ba:be`、`vendorclass 10.72.0.99 50:58:45:43:...` |

**W-16（leasequery 可用且依赖非标准约定）**：`giaddr=255.255.255.255` 是 dnsmasq 的**非标准扩展**，表示"回给请求的源地址"（[dhcp.c:251-260](</home/vcup/projects/dnsmasq/src/dhcp.c#L251-L260>)）；用普通 giaddr 发 leasequery 完全不回。允许来源用 `--leasequery=<addr>/<prefix>` 限定。用例 `lease-query`，重跑 3 次。

**W-17（`--leasequery` 会改变租约文件格式）**：启用后会额外持久化 `agent-info` 与 `vendorclass` 两行（man page 说的"backwards compatible manner"），实测追加在文件末尾。这对"租约文件格式"这类消费者是破坏性差异，必须单独算一条约束。

### 3.8 问题 4：`--dhcp-script` 事件

用例 [`script-events.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/script-events.sh>)，W，3 次，90 CHECK 全 PASS。记录脚本把每次调用写成一行 JSON（含 argv 与环境变量白名单）。

| 编号 | 场景 | 实测结果 |
| --- | --- | --- |
| S1 | 只发 DISCOVER | **不触发脚本**（0 次调用） |
| S2 | 完整 DORA | 1 次 `add`；argv = `add` `02:00:00:55:00:01` `10.55.0.88` `evt-cli` `""`（4 个参数，第 5 个空） |
| S3 | 同一次 `add` 的环境变量 | `DNSMASQ_CLIENT_ID=01:02:00:00:55:00:01`、`DNSMASQ_INTERFACE=seth0`、`DNSMASQ_LEASE_EXPIRES=<epoch>`、`DNSMASQ_TIME_REMAINING=3600`、`DNSMASQ_SUPPLIED_HOSTNAME=evt-cli`、`DNSMASQ_VENDOR_CLASS=MSFT 5.0`、`DNSMASQ_REQUESTED_OPTIONS=1,3,6,51`、`DNSMASQ_TAGS=seth0` |
| S4 | 客户端 DHCPRELEASE | **`del`**，同一 MAC/IP/hostname；租约文件条目消失 |
| S5 | 租约自然过期 | **`del`**，租约被 prune |
| S6 | 重启（租约文件里已有该租约） | **`old`**（不是 `add`）；`add` 计数 0 |
| S7 | `--script-on-renewal` + 单播 RENEWING | 续租 ACK，事件数 +1，类型 **`old`** |
| S8 | `--leasefile-ro` | 启动时脚本被调用一次，argv[0] = **`init`** 且 4 个 argv 全空；租约文件不动；之后 DORA 仍产生 `add` |
| S9 | `--dhcp-scriptuser=nobody`（userns 内） | dnsmasq **存活**（未因 setgroups EPERM 退出） |
| S10 | `--script-arp` | DORA 产生 `arp-add` 事件；`arp-del` 未观察到 |

**W-18（事件集合与触发点）**：这份构建上实收到的事件是 `add`（新租约）/`old`（已有租约的启动通知、以及 `--script-on-renewal` 下到期时间变更）/`del`（RELEASE 或过期）/`init`（仅 `--leasefile-ro` 启动）/`arp-add`（仅 `--script-arp`）。**DISCOVER 不触发**；拿到租约的那一刻才 `add`。`arp-del` 与"MAC/hostname 变更时的 `old`"本次**没有观察到**（见 §7 U-04/U-06），源码里存在这两种 action（[helper.c:214-236](</home/vcup/projects/dnsmasq/src/helper.c#L214-L236>)），但本文不把它们写成 W。用例 `script-events`，重跑 3 次。

**W-19（argv 与环境变量的具体形状）**：argv 是 `action MAC IP hostname`（4 个），hostname 未知时为空串；lease 时长以**绝对到期 epoch**（`DNSMASQ_LEASE_EXPIRES`）给出而不是"剩余秒数"，剩余秒数另有 `DNSMASQ_TIME_REMAINING`（`del` 时为空）。MAC 为以太网时不带类型前缀。

**W-20（`--leasefile-ro` 与脚本的关系）**：`--leasefile-ro` 把租约数据库的责任交给脚本（`init` 输出初始库），文件既不读也不写；与 S8 的"文件不动 + `init` 被调用"一致。

**W-21（`--dhcp-scriptuser` 在 userns 内没有导致进程退出）**：这条与 [`README.md` §4.2](</home/vcup/projects/loimi/harness/dnsmasq/README.md>) 的"userns 内 setgroups EPERM"**不冲突但也不能外推**：README 说的是 dnsmasq 主进程降权路径；这里 dnsmasq 本身已在 userns 内以 uid 0 运行，实测进程存活、脚本被调用，记录的脚本侧 `uid=0`，`--dhcp-scriptuser=nobody` 没有让进程退出也没有报错。**本次没有验证脚本是否真的以 nobody 身份运行**（userns 内没有该用户的映射），这一项仍是 **U**（§7 U-05）。

### 3.9 问题 5：分配策略的可观察差异

用例 [`alloc-policy.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/alloc-policy.sh>)，W，3 次，90 CHECK 全 PASS。

| 编号 | 配置 | 可观察差异（3 次一致） |
| --- | --- | --- |
| A1 | `--dhcp-sequential-ip` vs 默认 | 顺序模式：三个连续 MAC 得 `10.66.0.50/.51/.52`（从池最低地址起）；默认模式：`10.66.0.72/.73/.74`（散列分布） |
| A2 | `--dhcp-authoritative` + INIT-REBOOT 一个无租约地址 | 非 authoritative：**完全无应答**；authoritative：**ACK** 并给出请求的 `10.66.0.77` |
| A3 | `--dhcp-broadcast` + 客户端不置 broadcast flag | 默认：IP 目的 = **yiaddr**（单播，eth 目的 = 客户端 MAC）；强制广播：IP 目的 = `255.255.255.255`，回包 broadcast flag 置位 |
| A4 | `--dhcp-reply-delay=2` | DISCOVER→OFFER 的间隔从 `0.000s` 变为 `2.003s` / `2.002s` |
| A5 | `--dhcp-no-override` + `--dhcp-boot=pxelinux.0,boothost,10.66.0.1`，PRL 含 66/67 | 默认：`option 67=pxelinux.0`、`option 66=boothost`，BOOTP `file`/`sname` 字段**为空**；`no-override`：`option 66/67` **不出现**，`file=pxelinux.0`、`sname=boothost`；两者 `siaddr` 都是 `10.66.0.1` |
| — | `--no-ping` 0.000s vs 3.004s | **不重跑**，引用既有 W 结论 |

**W-22（策略项各自的报文落点）**：A1–A5 的差异都落在可观察报文上：sequential 影响"分配哪个地址"，authoritative 影响"要不要应答"，broadcast 影响"IP 目的与 flag"，reply-delay 影响"何时发"，no-override 决定 boot 信息放**专用字段**还是**选项**。用例 `alloc-policy`，重跑 3 次。

**A5 的细节值得单独记**：默认模式下 dnsmasq 会把 boot 信息"搬到 option 66/67"以腾出专用字段的空间（[rfc2131.c:2680-2698](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2680-L2698>)），前提是客户端 PRL 请求了这两个选项；`--dhcp-no-override` 强制它留在字段里。两种形态对只认专用字段的老客户端与只认选项的新客户端影响相反。

### 3.10 问题 6：静态登记与过滤

同一用例 [`alloc-policy.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/alloc-policy.sh>)，W。

| 编号 | 配置 | 实测结果 |
| --- | --- | --- |
| A6a | `dhcp-host=<MAC>,10.66.0.111` | 该 MAC 得 `10.66.0.111`（池外静态地址可分配） |
| A6b | `dhcp-host=id:01:02:00:00:66:06:02,10.66.0.112` | client-id 匹配的客户端得 `10.66.0.112` |
| A6c | `dhcp-host=host-by-name,10.66.0.113` | 客户端提供该 hostname 时得 `10.66.0.113` |
| A7 | `dhcp-mac=set:blocked,...` + `dhcp-ignore=tag:blocked` | **无 OFFER**，日志 `DHCPDISCOVER ... ignored`，无租约 |
| A8 | `--dhcp-ignore-names` | 客户端提供的 hostname 被丢弃：租约 hostname 变 `*`，脚本 argv 的 hostname 变空串 |
| A9 | `--dhcp-ignore-clid` | 默认：同 MAC 不同 client-id → **2 条租约**；加该选项 → **1 条**（同 MAC 视为同一主机） |
| A10 | 两个 range 分属 10.66.0.0/24 与 10.66.1.0/24，第一个池只有 1 个地址 | 不加 `shared-network`：第 1 个客户端 `.50`，第 2 个**无 OFFER**（日志 `no address available`）；加 `shared-network=seth0,10.66.1.0`：第 2 个得 `10.66.1.58` |

**W-23（`--dhcp-host` 三种匹配都可用）**：MAC、`id:<client-id>`、hostname 三种写法都能钉住地址，且静态地址不受动态池范围限制（只需与某个 range 同子网）。用例 `alloc-policy`，重跑 3 次。

**W-24（过滤项的可观察后果不同）**：`--dhcp-ignore` 是"完全不应答"，`--dhcp-ignore-names` 是"应答但丢弃客户端名字"，`--dhcp-ignore-clid` 是"改变主机身份判定（同 MAC 合并）"。三者不能混为一类"过滤"。用例 `alloc-policy`，重跑 3 次。

**W-25（shared-network 的实际作用）**：`--shared-network=<iface>,<addr>` 让"另一个不在本接口上的子网"的 range 参与分配；不加时第二个池完全不可达（不是"分配失败"而是"该子网不属于到达接口"）。用例 `alloc-policy`，重跑 3 次。

---

## 4. 报文与脚本输入摘要

为便于复核，摘录几处最能说明问题的原始字节。

**split-relay 的 option 82（W-2）**，relay→server 的 DISCOVER：

```text
opt 82 len=21  05 04 0a0a0101  0b 04 0a0a0101  0a 01 00  02 04 00000002
               ^sub5 subnet-select=10.10.1.1
                             ^sub11 serverid-override=10.10.1.1
                                          ^sub10 flags=0x00 (broadcast 入包)
                                                     ^sub2 remote-id=ifindex 2
```

**同一配置下 relay→client 的 ACK**：`opt_nums` 里**没有** 82，`giaddr=10.20.1.1`，`server-id=10.10.1.1`。

**普通 relay 的 82 透传（W-4）**，客户端自带的 `01:04:aa:bb:cc:dd` 在两端逐字节相同：

```text
server 侧看到的 DISCOVER/OFFER/REQUEST/ACK: opt82 = 01:04:aa:bb:cc:dd
客户端最终收到的 ACK:                        opt82 = 01:04:aa:bb:cc:dd
```

**`--dhcp-script` 的一次 `add`（W-19）**：

```json
{"action":"add","argv":["02:00:00:55:00:01","10.55.0.88","evt-cli",""],
 "DNSMASQ_CLIENT_ID":"01:02:00:00:55:00:01","DNSMASQ_INTERFACE":"seth0",
 "DNSMASQ_LEASE_EXPIRES":"1795597154","DNSMASQ_TIME_REMAINING":"3600",
 "DNSMASQ_SUPPLIED_HOSTNAME":"evt-cli","DNSMASQ_VENDOR_CLASS":"MSFT 5.0",
 "DNSMASQ_REQUESTED_OPTIONS":"1,3,6,51","DNSMASQ_TAGS":"seth0",
 "DNSMASQ_RELAY_ADDRESS":"","DNSMASQ_DOMAIN":"","DNSMASQ_DATA_MISSING":""}
```

`--leasefile-ro` 启动时的 `init`：argv 为 `["init","","","",""]` 形状（4 个空参数），且环境变量全空。

**租约文件（W-12）**：

```text
1795603187 02:00:00:44:00:01 10.44.0.53 persist-cli 01:02:00:00:44:00:01
```

启用 `--leasequery` 后追加（W-17）：

```text
agent-info 10.72.0.99 01:04:ca:fe:ba:be
vendorclass 10.72.0.99 50:58:45:43:6c:69:65:6e:74:3a:41:72:63:68:3a:30:30:30:30:30
```

---

## 5. 与静态阅读不一致 / 需要修正的地方

按对后续工作的影响排序。

### 5.1 relay+server 同接口：man page 说"relay 优先"，实测两者都生效

man page（`--dhcp-relay` 段）：

> Note that whilst it is quite possible to write configurations which appear to act as a server and a relay on the same interface, this is not supported: **the relay function will take precedence**.

**W-10 实测**：同一 dnsmasq 在 `rcli0` 上同时配了 `dhcp-range=10.73.1.100-120` 与 `dhcp-relay=10.73.1.1,10.73.2.2`，一次 DISCOVER 的结果是：

- relay 转发给了上游 server（relay 日志 `DHCP relay at`，3/3 次重跑都有）；
- 本地 server 也用它自己的池回了 OFFER（`10.73.1.105`，落在本地池）；
- 客户端最终 **ACK 的是本地那条**（`server-id=10.73.1.1`，giaddr=0）。

也就是说"take precedence"在本场景下不是"抑制本地 server"，而是"relay 逻辑照常执行、本地 server 逻辑也照常执行"，客户端收到两个 OFFER 后自选。**这是 man page 措辞强于实测的地方**，不能把 man page 这句当作"配了 relay 就不会本地应答"的依据。这一条对 Loimi 的 R-V17（同接口 `Relay` + `AddressService` 必须报 `Conflict`）是**支持性证据**：dnsmasq 自己在这个组合下产生了双 OFFER，正是需要显式裁决的场景。

### 5.2 普通 relay 不剥离 option 82，split relay 才剥离

常见的概括是"relay 会在转发给客户端前移除 option 82"（RFC 3046 §2.1 的要求）。**W-3 与 W-5 实测显示同一份二进制里两种模式相反**：

- split-relay：`*opt = OPTION_END` 后回传，客户端**收不到** 82；
- 普通 `--dhcp-relay`：只有 `else if (giaddr == local) return_iface = ...`，没有删除动作，客户端**收到** 82。

引用时必须带模式限定。对 Loimi 的直接含义：不能把"剥离 82"写成 relay 的通用属性（B-07 的措辞需要区分这两种模式，或明确 Loimi 只实现其中一种）。

### 5.3 `--dhcp-lease-max` 不是"拒绝 DISCOVER"

直觉上"达到租约上限"应当是"不再给 OFFER"。**W-14 实测**：第 2 个客户端**先收到 OFFER**，到 REQUEST 才 NAK（`no leases left`）。原因是地址在 OFFER 阶段只是候选，`lease4_allocate` 发生在 REQUEST 阶段。对被测实现的含义：如果要与 dnsmasq 行为对齐，"上限"的可观察表现是"OFFER 后 NAK"而不是"无应答"；如果要避免这种"先给希望再拒绝"的体验，就不能照抄。

### 5.4 首条延后应答在 relay 拓扑下丢失（新发现）

静态阅读不会暴露这一点：`relay_reply4` 的回包路径与 server 的应答时机是两个独立模块，源码上看不出耦合。**W-11 实测**：server 有 ≥2s 应答延后时，第一条经 relay 的应答**稳定**到不了客户端（3/3 次重跑），而 server 侧确实发了 OFFER。机制未定（§7 U-03），但操作后果确定：**用 relay 拓扑做实验必须关掉冲突探测**。

这也是为什么本组用例统一加 `--no-ping`：不是为了让结论好看，而是为了让 relay 用例只观察 relay。第一次在 `relay-giaddr.sh` 里没加时，`--repeat 3` 的三次里有两次（run1、run3）首条应答丢失、一次（run2）成功——看起来像"随机失败"，追下去才发现是这个机制，而不是 relay 本身不稳定。

### 5.5 leasequery 依赖 `giaddr=255.255.255.255` 这个非标准约定

源码注释（[dhcp.c:251-257](</home/vcup/projects/dnsmasq/src/dhcp.c#L251-L257>)）说了这是 "Non-standard extension"，但只有实测才看得出它有多硬：**用普通 giaddr 发 leasequery 完全不回**（W-16，L5）。如果 Loimi 要实现 leasequery 互操作，必须按 dnsmasq 的这个约定来，或者明确不支持。

### 5.6 `reload_scripts`/事件类型的细节与 man page 表述的差异

man page 说 `old` 是 "a notification of an existing lease when dnsmasq starts **or a change to MAC address or hostname** of an existing lease"。实测（W-18/S6）确认"启动时 old"；"MAC/hostname 变更时 old"本次**没有单独构造**（需要同一 IP 被两个 MAC 先后占用），仍是 **U**（§7 U-04）。

---

## 6. 对 Loimi 合同的约束

以下每条都只写"这份 W 支持的约束"，不把 dnsmasq 行为当作 Loimi 应当模仿的目标。

### 6.1 NET-V18 / L-LAN-03（relay 与 option 82）

| 合同要求 | 本文支持的证据 | 约束落点 |
| --- | --- | --- |
| 注入 giaddr；应答目的为 giaddr 对应 relay 而非广播 | W-1：`giaddr=10.10.1.1`，server 回包 IP 目的 = giaddr、UDP 67；relay 再广播回客户端 68 | 验收时必须分别记录**四段**：client→relay、relay→server、server→relay、relay→client 的 (IP 源, IP 目的, UDP 端口, giaddr)。只记录"客户端最终拿到 ACK"不足以证明 giaddr 语义 |
| 按 relay 会话过滤回包 ingress | W-6：第三参数指定的接口外的回包被丢弃，server 侧确有应答 | 过滤必须**可观察**：需要同时留存"server 发了"与"relay 丢了"两侧证据，否则无法区分"没过滤"与"没收到" |
| boot 策略可按 option82 子选项选择 | W-4：circuit-id/remote-id 精确字节匹配打 tag，tag 决定下发内容 | 子选项匹配语义（精确 / 前缀 / 任意）必须在合同里写死；dnsmasq 是**精确字节** |
| 缺 giaddr 的 relay 交互按非法输入拒绝 | **W-7 反向**：dnsmasq 照样应答 `giaddr=0`+82 的入包 | **不能**把"拒绝"实现成"跟 dnsmasq 一样"；Loimi 的 B-07 要求比 dnsmasq 严格，这是**有意的偏离**，需要在验收里显式写"与参考实现不同" |
| reply 过滤与 client 续租路径可达分开验收 | W-8 + W-6 是两次独立实验 | 两条验收项不能合并：回包过滤用错误 ingress 构造；续租可达用"拿到租约后直接单播给 server"构造 |

**B-07 的措辞需要修正一处**：它写"转发给客户端前由添加它的 relay 移除该 option（§2.1），不透传给客户端"。按 W-5，dnsmasq 的**普通** relay 并**不**移除；只有 split-relay 移除。如果 B-07 描述的是 Loimi 要实现的行为（而不是描述 dnsmasq），那没问题；但如果引用 dnsmasq 作为对照，必须注明"仅 split 模式如此"。

### 6.2 NET-V17 / L-LAN-03（双地址分配者）

W-10（relay+server 同接口产生双 OFFER、客户端自选）是 NET-V17 所描述冲突族的一个**新成员**：不只是"两个 server 共用 server-id"，还有"同一进程同时扮演 relay 与 server"。R-V17 已经要求同接口 `Relay` + `AddressService` 返回 `Conflict`，本文的 W-10 是这条要求的现实依据——参考实现在这个组合下确实会产出两个 OFFER，`prepare` 阶段不裁决就会把歧义推给客户端。

**但不能外推**：W-10 只测了一次 DISCOVER、两个池不相交、无 option 82 注入。B-05 里"共用 server-id 时 NAK+ACK"的既有结论（20/20）本文**没有重跑**，两者的关系（是否同一机制）仍是 **U**。

### 6.3 L-LAN-03 中"租约"与"启动应答"的分账

W-12/W-13 直接支持 B-01 的分账要求：

- 租约的**存在**（`address_reply`）与租约的**持久化**（文件/脚本）是两件事：`--leasefile-ro` 完全不用文件也能发租约（W-13），说明"发租约"不蕴含"落盘"。
- `--dhcp-script` 的 `add`/`del` 是**另一个**可观察面，且与租约落盘不同步（`--leasefile-ro` 下事件照发、文件不动）。
- **B-01 的五态分账**在这里可以这样落：`response_build`（逐项 option 与字节布局）、`address_reply`（ACK 发出）、`boot_decision`（boot 字段/选项的选择）、`delivery_attempt`（TFTP/HTTP）、`client_execution`（未知）。dnsmasq 的 `add` 事件发生在 `address_reply` 之后、与 `boot_decision` 无关，`arp-add` 更是纯本地副作用——**都不构成"客户端已取得"的证据**（与 B-01 "DHCP ACK、PXE 应答或 TFTP sent 都不得回写为文件已取得"一致）。

### 6.4 B-05（ProxyDHCP 与地址 owner 分离）

本文**没有**重跑 ProxyDHCP 场景（任务明确排除）。但有两处间接约束：

- W-9（`--dhcp-proxy` 改写 server-id 为 relay 地址）与 B-05 的"按 server-id 区分角色"有交互：一旦 server-id 被覆盖，"用 server-id 区分谁应答"这个判据在 proxy 场景下失效，必须改用来源地址/端口。
- W-10（同接口双角色双 OFFER）说明"角色冲突的现场表现"就是客户端收到多个 OFFER，与 B-05 要求"`prepare` 阶段显式报告冲突"对应。

### 6.5 对 `--dhcp-script` 形态的记账约束

如果 Loimi 要提供类 dnsmasq 的租约事件钩子（W-18/W-19）：

- 事件必须是**四类**（add/old/del + 可选 init），且 `old` 承担"重启通知"与"属性变更"两种语义——这两者混在一个事件里会让消费者难以区分，Loimi 若要更清晰应拆开并记录这是**与参考实现的有意差异**。
- lease 时长用**绝对 epoch** 而不是"剩余秒"，两个都给（`DNSMASQ_LEASE_EXPIRES` + `DNSMASQ_TIME_REMAINING`）比只给一个更可审计。
- `del` 事件的 `DNSMASQ_TIME_REMAINING` 为空（实测），消费者不能假定该字段恒存在。

---

## 7. 未闭合项

| 编号 | 内容 | 为什么没闭合 |
| --- | --- | --- |
| U-01 | 真实 relay 设备（交换机 DHCP snooping / option 82 注入 / 二级 relay）行为 | 环境只有 veth；无真实二层与 relay 硬件 |
| U-02 | 多 relay 级联（hops > 1）、跨网段多跳路由 | 三 netns 只有一跳；`hops` 只观察到 0→1 |
| U-03 | §3.5 首条延后应答丢失的**机制** | 已确认可复现、server 侧确实发了、去掉延后即消失；未定位到具体代码路径。可能需要 gdb/strace 或 `--dumpfile` 支持（本 profile 有 dumpfile 但未使用） |
| U-04 | `old` 事件在"MAC 或 hostname 变更"时的行为 | 需构造"同一 IP 被两个 MAC 先后占用"，本次未做 |
| U-05 | `--dhcp-scriptuser` 是否真的切换了脚本的运行身份 | userns 内没有该用户的映射；实测只能证明"进程没退出"，无法证明降权生效 |
| U-06 | `arp-del` 事件 | 只观察到 `arp-add`；需要邻居表条目过期或被替换 |
| U-07 | leasequery 的 `giaddr=0.0.0.0/0` 边界 | `is_same_net_prefix` 在 prefix=0 时 `(1 << 32)` 是未定义行为；实测该配置下 leasequery 不回，但**不能**据此说"0.0.0.0/0 不支持"——这是 UB 边界，本文回避了它 |
| U-08 | DHCPv6 relay / split-relay6 | 完全未测（本文只做 v4） |
| U-09 | relay 与 TFTP/PXE 的组合（经 relay 拿到租约后再 chainload） | 需要 TFTP 服务端与真实引导流程；不在本任务范围 |
| U-10 | 并发（多客户端同时 DISCOVER）、租约冲突（DECLINE）、`--dhcp-authoritative` 下的 RENEWING 丢失恢复 | 本次全部串行单客户端 |
| U-11 | `--dhcp-ttl` 在 `--leasefile-ro` / 无租约文件时是否仍生效 | 只在普通租约文件配置下测过 |
| U-12 | `--dhcp-proxy` 对**已存在的** lease（非首次 DORA）的 server-id 改写 | 只在首次 DORA 观察过 |

---

## 8. 复现清单

```bash
# 1) 构建（哈希必须等于 §0 的值；不等则脚本 exit 2）
cd harness/dnsmasq
./build-dnsmasq.sh --profile dhcpv4pxe

# 2) 九个用例，每个 3 次
cd cases
for c in relay-giaddr relay-split relay-option82 relay-renew relay-delayed-reply \
         lease-persist lease-query script-events alloc-policy; do
  ./$c.sh --repeat 3 --artifacts /tmp/dnsmasq-relay-final/$c | tee /tmp/dnsmasq-relay-final/$c.out
done

# 3) 只看结论行
grep -h CASE_RESULT /tmp/dnsmasq-relay-final/*.out
```

预期：9 行 `CASE_RESULT`，全部 `verdict=PASS` 且 `failed=0 skipped=0`，`sha256=123ea6d6…c60cca`。

本次运行的实际结果（2026-11-25 08:38–09:55 UTC，每例 `--repeat 3`）：

| 用例 | passed | failed | skipped |
| --- | --- | --- | --- |
| relay-giaddr | 39 | 0 | 0 |
| relay-split | 45 | 0 | 0 |
| relay-option82 | 48 | 0 | 0 |
| relay-renew | 33 | 0 | 0 |
| relay-delayed-reply | 24 | 0 | 0 |
| lease-persist | 72 | 0 | 0 |
| lease-query | 51 | 0 | 0 |
| script-events | 90 | 0 | 0 |
| alloc-policy | 90 | 0 | 0 |
| **合计** | **492** | **0** | **0** |

另做了一次**独立复核**（同日 10:00–10:10 UTC，`--repeat 1`、产物落到全新目录 `/tmp/dnsmasq-relay-verify`，与上面的运行不共享任何产物）：9 个用例全部 `rc=0`、`verdict=PASS`、`failed=0 skipped=0`，哈希一致。这说明上面 3 次重跑的结论可从头复现，而不是那一批产物的残留状态。

---

## 9. 与既有文档的关系

- 本文**不重复** [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)的静态能力索引，只补它标记为未做的 relay / 租约 / 脚本三块。
- 已闭合的 ProxyDHCP 4011 三前提与两 server 同 server-id 的 NAK+ACK（20/20）**本文未重跑**，结论仍以既有记录为准。
- 引用本文任何 W 结论时，请连带 §0 的构建哈希与三条限制一起引用；不要写成 RFC 合规判定，也不要外推到真实 relay 硬件或真实 PXE 固件。
