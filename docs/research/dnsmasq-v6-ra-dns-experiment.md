# dnsmasq DHCPv6 有状态 / relay / RA / DNS 角色：报文级实测

状态：W 类本地实测。对象是**只读 checkout `/home/vcup/projects/dnsmasq`，HEAD
`cf08eeee12b0f76a1259736c7795bfae82e08d2c`（`v2.93test4-11-gcf08eee`）**树外构建出的
一份二进制。本文不写 RFC 合规判定，只记录"这份二进制在这个内核 + 这份配置下发出的字节"。

证据边界沿用 [`harness/dnsmasq/README.md` §0](../harness/dnsmasq/README.md)：合成报文 ≠
真实客户端固件；隔离 netns ≠ 真实二层网络；构建哈希绑定工具链。所有报文都是本
harness 手写的 DHCPv6/ICMPv6/DNS 码流，不是真机抓包。

---

## 0. 结论速览

| 块 | 用例数 | 核心结论 |
| --- | --- | --- |
| A. DHCPv6 有状态 | 57 条断言 / 10 例 | SOLICIT→ADVERTISE→REQUEST→REPLY 全链可跑；T1/T2 严格是 `min/2` 与 `7/8·min`（唯一一次无抖动），RENEW/REBIND 才带抖动；**DUID 持久化不是"重启后不变"，而是"租约文件里有 `duid` 行才不变"**；`--dhcp-duid` 在租约文件已有 DUID 时被静默忽略 |
| B. DHCPv6 relay | 35 条断言 / 7 例 | RELAY-FORW/RELAY-REPL 封装、option 9、option 79（客户端 MAC，来自 ND 缓存）、link-address 选池、跳数上限 32 全部实测到字节级；**未封装 SOLICIT 进 relay 时 hop-count 置 0 而不是 1** |
| C. RA | 60 条断言 / 12 例 | M/O/flags/prefix/RDNSS/DNSSL/MTU/lifetime 全部可读；**RDNSS/DNSSL 寿命取接口 preferred lifetime（本例 0xffffffff），不是 RFC 8106 的 ≤2×MaxRtrAdvInterval**；零寿命撤销只对 `constructor:` 型 context 生效 |
| D. DNS 角色 | 81 条断言 / 17 例 | UDP/TCP、缓存 TTL 递减、负答（SOA 与 `--neg-ttl` 两条路）、`--no-negcache`、stale（**回复 TTL=0**）、local-ttl、localise-queries、rebind（**空答案+EDE 15，不是 REFUSED**）、权威/AXFR、0x20、EDNS 注入、TCP/forward 满槽全部实测 |

合计 **233 条断言 / 46 个用例**，`dhcpv4pxe` 构建上连跑 **3 轮全绿**（见 §7）。

---

## 1. 环境与方法

### 1.1 构建身份

| profile | sha256 | 字节 | 用途 |
| --- | --- | --- | --- |
| `dhcpv4pxe` | `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` | 497696 | **本文全部用例的默认构建**。DHCP+DHCPv6+TFTP+SCRIPT+NO_ID，无 DNSSEC |
| `full` | `b8a3032fe38f15043708fa45941614ecf68d78c5c656a60db28db4d1edf34505` | 551920 | 仅用于确认 DNSSEC/conntrack 变体可构建；**未在其上跑用例** |

`full` 本轮实测可构建（`./build-dnsmasq.sh --profile full` 3 秒完成，哈希校验通过），
但它链接宿主 `nettle`/`hogweed`/`gmp`/`libnetfilter_conntrack`，**哈希可复现性弱于前两个
profile**（README §3.1 已注明）。本文所有结论都锚定 `dhcpv4pxe` 的哈希。

工具链：gcc 16.2.1、GNU Make 4.4.1、python3 3.14.8、util-linux 2.42.4。内核版本见各次运行
产物目录（`/tmp/dnsmasq-v6-<suite>/<ts>/`）以及 `build-dnsmasq.sh` 写入的 `env.txt`。

### 1.2 隔离方式

全部用例走 `unshare -Urn --map-root-user`（脚本自己 re-exec，不需要调用方加前缀），原因
同 README §4.1：默认 netns 无 `CAP_NET_ADMIN`/`CAP_NET_RAW`，`ip link add`、`AF_PACKET`、
原始 ICMPv6 套接字都会 EPERM。

dnsmasq 一律 `-d` 前台运行，日志用 `--log-facility=-` 由 shell 重定向（README §4.2/§4.3）。

### 1.3 本轮新踩的环境坑（都写进了 `v6-lib.py` 的注释）

| 坑 | 现象 | 处理 |
| --- | --- | --- |
| `/sys/class/net/<if>` 在 userns 里查不到新建接口 | `cat /sys/class/net/cli0/ifindex` → ENOENT | 改用 `socket.if_nametoindex()` |
| 接口已 UP 且已有地址后再 `ip link set ... netns` | 返回 rc=0 但接口从两个 netns 都消失 | `v6.veth_move()`：**先移进 netns，再 up、再配地址** |
| 套接字绑在创建它的 netns 上 | 在主进程建 `AF_INET6` socket 后想跨 netns 用 → `EADDRNOTAVAIL` | 客户端收发一律用 `ns_probe()`/子进程在目标 netns 内建 socket |
| 同一 netns 内两个客户端都想绑 `::/546` | `EADDRINUSE` | 必须 `SO_REUSEADDR`，或分 netns |
| 手算 ICMPv6 校验和 | 不算是会**被内核静默丢弃**，dnsmasq 收不到 RS | `RA_SNIFFER` 里自己算 pseudo-header 校验和 |
| sysfs/procfs 与 sysctl | userns 内 `sysctl -w net.ipv6.conf.X.accept_ra=0` → EPERM | 无法关闭本机 SLAAC；见 §4.3 的应对 |
| `dhcp-range=<prefix>,64`（只给前缀） | dnsmasq 不启动 DHCPv6 服务（日志无 IP range 行），SOLICIT 无应答 | 有状态必须给地址区间 |
| `host-record=name,ip1,ip2` 单行多地址 | 只保留最后一个 | 要两条 `host-record` |
| `-d` 即 `OPT_DEBUG` | TCP 连接不 fork，`--max-tcp-connections` 满槽效果观察不到 | 见 D12：改为验证"串行服务"这一更粗的事实 |

### 1.4 用例形式

四个脚本，每个一行一条机器可读输出（`CASE_BEGIN` / `OBS` / `CHECK` / `CASE_RESULT`），
可用 `grep '^CHECK' | grep FAIL` 直接看失败项。产物落
`${V6_ARTIFACTS:-/tmp/dnsmasq-v6-<suite>}/<UTC 时间戳>/`，含每个实例的 `.conf`、`.log`、
`.leases`、抓包原文，以及汇总 `obs.json`。

```bash
cd harness/dnsmasq/cases
python3 v6-stateful.py      # A：57 断言，~60s
python3 v6-relay.py         # B：35 断言，~25s
python3 ra-flags.py         # C：60 断言，~4min（C7 需 95s 观察窗）
python3 dns-role.py         # D：81 断言，~4min（D13 需等转发表回收）
```

共用库 `v6-lib.py`（前缀 `v6-`，与其他任务的 `relay-*`/`tftp-*` 用例互不干扰）。

---

## 2. 用例矩阵

### A. DHCPv6 有状态（`v6-stateful.py`）

| 用例 | 配置要点 | 观察点 |
| --- | --- | --- |
| A1 | `dhcp-range=2001:db8:1::100,::1ff,64` | IA_NA 分配、T1/T2、preferred/valid、server-id、租约落盘 |
| A2-short / A2-pref_gt_valid | 同上，客户端 IAADDR 带 preferred/valid | `calculate_times` 的钳制与"preferred>valid 时忽略客户端值" |
| A3 / A4 | 同一实例连续 RENEW（带 server-id）/ REBIND（不带） | 同址续期、T1/T2 抖动 |
| A5 | RELEASE 两次 | 首次 Success + 租约删除；二次 IA 内 NoBinding |
| A6 | CONFIRM 在链路 / 不在链路 | Success / NotOnLink 文本 |
| A7 | 池只有 1 个地址，先 REQUEST 提交再换客户端 SOLICIT | NoAddrsAvail |
| A8 | 默认 DUID / `--dhcp-duid` × 租约文件有无 | DUID 类型与跨重启稳定性 |
| A9 | 全新租约文件，同 IAID vs 换 IAID | `address6_allocate` 的确定性 |
| A10 | DECLINE 后重新 SOLICIT | 地址被排除、全局仍 Success |

### B. DHCPv6 relay（`v6-relay.py`）

三 netns 拓扑：`cli(c0) ── rel(r0/r1) ── srv(s0)`，两条链路 `2001:db8:10::/64` 与
`2001:db8:20::/64`。relay 配 `dhcp-relay=2001:db8:10::1,2001:db8:20::2`。

| 用例 | 观察点 |
| --- | --- |
| B1 | 端到端 SOLICIT→ADVERTISE 经 relay；relay/server 双方日志 |
| B2 | server 侧日志出现 relay 送来的客户端 MAC |
| B2b | 在 server 的 `s0` 上被动抓 RELAY-FORW/RELAY-REPL 原文：option 9/79、hop、link/peer address、UDP 端口、内层类型 |
| B3 | hop=1 进入 → 上游看到 2；hop=32 进入 → 丢弃（33 > 32） |
| B4 | server 池不含 link-address → 无应答 + "no address range available ... from relay at"；对照组换池后正常 |
| B5 | 客户端收到的是**未封装**的 ADVERTISE，源地址是 relay 的 link-local |
| B6 | 与 DHCPv4 relay 的载体差异（link-address 16B vs giaddr 4B、option 79 vs 82、无 broadcast 位） |

### C. RA（`ra-flags.py`）

服务端 `srv0` 在根 netns，客户端 `cli0` 在独立 netns（抓包不混淆），RA 用原始 ICMPv6 抓。

| 用例 | 观察点 |
| --- | --- |
| C1 | 有状态模式的 RA：M/O、hop limit、prefix（on-link/autonomous/寿命）、RDNSS、DNSSL、MTU、router lifetime、源地址种类 |
| C2 / C2b | `ra-param=mtu:1400,high,4,900` 与 `low` 的效果 |
| C3-{stateful,ra-stateless,ra-only,slaac,ra-names} | 五种模式的 M/O 与 prefix autonomous 位 |
| C4 | `constructor:` context 的前缀消失 → preferred=0 的旧前缀通告 |
| C5 | `option6:dns-server` 用 `::`/`fd00::` 占位时的替换/丢弃 |
| C6 / C6b | 未配 RDNSS 且 DNS 端口开着 → 默认用本机 link-local；`port=0` 时无默认 RDNSS |
| C7 / C7b | `ra-param=<if>,2` 的实际发送节奏（95 秒观察窗） |
| C8 | ra-stateless vs 有状态对 DHCPv6 的影响；INFORMATION-REQUEST |

### D. DNS 角色（`dns-role.py`）

上游是文件内的可插桩 fixture（`v6.Upstream`），记录收到的原始字节，可配置回包/不回包。

| 用例 | 观察点 |
| --- | --- |
| D1 | UDP 与 TCP 查询；TCP 转发走上游 TCP；同名 TCP 命中 UDP 建立的缓存 |
| D2 | 缓存命中、TTL 递减量与经过时间一致、不同名不共享 |
| D3-NEGCACHE-WITH-SOA | 带 SOA 的 NXDOMAIN 默认缓存；寿命取 SOA MINIMUM 而非 SOA TTL |
| D3-NEGCACHE-WITHOUT-SOA | 无 SOA 默认**不**缓存 |
| D3-NEGCACHE-NEG-TTL | `neg-ttl=45` 后无 SOA 也缓存 |
| D4 | `no-negcache` 后每次都问上游 |
| D5 / D5b | stale 命中返回原数据但 **TTL=0** + EDE 3；不开 stale 则过期后失败 |
| D6 ×3 | `local-ttl` 缺省 / `=77` / `=0` 对 host-record 的影响，且都不上游 |
| D7 / D7b | `localise-queries` 按查询目的地址子网裁剪；去掉选项后两个地址都回 |
| D8 | `stop-dns-rebind` 对私网答复的形态（空答案、保留 NOERROR、EDE 15）与 `rebind-domain-ok` 例外；无 OPT 客户端不收 EDE |
| D9 / D9b | 权威 SOA/A/NXDOMAIN 带 AA；未配 peer 时 AXFR 的处理；配 `auth-peer` 后 AXFR 成功 |
| D10 / D10b | `do-0x20-encode` 后上游看到的大小写；上游回不同大小写 → 丢弃 + 告警 |
| D11 / D11b | `add-mac`（option 65001）与 `add-subnet`（ECS option 8）的上游可见字节 |
| D12 | `-d` 模式下 TCP 串行服务行为 |
| D13 | `dns-forward-max=1` 满表的 REFUSED 与恢复时间 |

---

## 3. A：DHCPv6 有状态

### 3.1 SOLICIT→ADVERTISE→REQUEST→REPLY（A1）

配置 `dhcp-range=2001:db8:1::100,2001:db8:1::1ff,64`，客户端 DUID-LL
`00:03:00:01:02:00:00:53:00:01`。

ADVERTISE 原文（选项序列）：

```
opt 1 client-id   00 03 00 01 02 00 00 00 00 53
opt 2 server-id   00 01 00 01 32 99 4f 6e 4e c2 f4 7d 79 3b
opt 3 ia-na       IAID=1 T1=43200 T2=75600
        opt 5 iaaddr  2001:db8:1::1d6  PL=86400 VL=86400
opt 13 status     0000 "success"
opt 7 preference  00
```

| 断言 | 期望 | 实测 |
| --- | --- | --- |
| adv/rep 消息类型 | ADVERTISE / REPLY | ADVERTISE / REPLY |
| ADVERTISE 与 REPLY 地址一致 | 同址 | `2001:db8:1::157` |
| valid / preferred | = lease time | 86400 / 86400 |
| T1 | `86400/2` | 43200 |
| T2 | `86400*7/8` | 75600 |
| server-id 前 2 字节（DUID 类型） | `0001`（DUID-LLT） | `0001` |
| client-id 回显 | 原样 | 原样 |
| 租约文件 | 1 条 DHCPv6 租约 | 1 条 |

`calculate_times` [rfc3315.c:1828](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1828>) 的
输出与 `end_ia` [rfc3315.c:1633](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1633>)
一致：`do_fuzz=0` 时 T1 精确等于 `min_time/2`，T2 精确等于 `(min_time/8)*7`。

### 3.2 寿命钳制（A2）

客户端在 IAADDR 里请求更短的寿命：

| 客户端请求 (preferred, valid) | 返回 preferred | 返回 valid | T1 | T2 |
| --- | --- | --- | --- | --- |
| (1000, 2000) | 1000 | 2000 | 500 | 875 |
| (5000, 1000)（preferred > valid） | 86400 | 86400 | 43200 | 75600 |

- 第一行复现 `calculate_times` 的"客户端更短则采纳"分支，`min_time` 取 valid=2000，
  于是 T1=500、T2=875（**注意 T2 > valid 的一半但仍 < valid**）。
- 第二行复现源码注释"客户端 preferred > valid 时服务器忽略客户端的寿命设置"：
  两个值都被丢弃，回落到配置的 lease time。这是实测到的、容易误判为"服务器总是从宽"
  的反例。

### 3.3 RENEW / REBIND（A3/A4）

| 消息 | 类型 | 地址 | T1 | T2 |
| --- | --- | --- | --- | --- |
| RENEW（带 server-id） | REPLY | 同址 `::157` | 40243 | 72643 |
| REBIND（不带 server-id） | REPLY | 同址 `::157` | 38924（该轮） | — |

两者 T1/T2 都**不是** `43200`/`75600`，而是略小且每次不同：`end_ia(..., do_fuzz=1)`
用 `rand16()` 产生抖动，条件 `fuzz > min_time/16` 时不断折半。实测 t1 落在
`[40243, 43200)`、t2 落在 `[72589, 75600)`，与"抖动上界 min_time/16 = 5400"一致。

**与静态阅读的对照**：静态只写了 `do_fuzz` 参数存在；实测给出两个可观察事实——
(a) 抖动只在 RENEW/REBIND 出现，SOLICIT/REQUEST 从不为 0；(b) 抖动幅度实测 ≤ 5400s。

### 3.4 RELEASE / CONFIRM / DECLINE（A5/A6/A10）

| 动作 | 报文结果 | 副作用 |
| --- | --- | --- |
| RELEASE（有绑定） | REPLY，顶层 `status 0 "release received"` | 租约文件从 1 条变 0 条 |
| RELEASE（无绑定） | REPLY，顶层仍 `0 "release received"`，**IA 内** `status 3 "no binding found"` | 无 |
| CONFIRM（在链路） | REPLY，`status 0 "all addresses still on link"` | 不带 IA |
| CONFIRM（不在链路） | REPLY，`status 4 "confirm failed"` | 不带 IA |
| DECLINE | REPLY，顶层 `status 0 "success"` | 租约被 prune；后续 SOLICIT 拿到 `::158` 而非 `::157` |

两条容易踩的判据：

1. **CONFIRM 的成功文本不是 `"success"`**，而是 `"all addresses still on link"`；
   失败文本是 `"confirm failed"` 而不是 `"not on link"`（后者是 REQUEST 里地址不在
   链路上时的文本）。两者都是 `rfc3315.c:1107` 的同一个 `put_opt6_string`。
2. **DECLINE 的全局状态是 Success**：地址确实从池里排除了（`addr_epoch++`），但客户端
   从顶层状态码看不出这件事，必须比对前后的 OFFER 地址。

### 3.5 地址池耗尽（A7）

池只有 `2001:db8:1::100` 一个地址。第一个客户端 REQUEST 提交租约后再来个新客户端：

```
opt 3 ia-na    IAID=1 T1=0 T2=0
       opt 13 status  0002 "address unavailable"     ← IA 内
opt 13 status  0002 "no addresses available"           ← 顶层
```

两个不同层级的 status 都在，且**没有** IAADDR。ADVERTISE 也没有地址。

**踩坑记录**：第一次实现时只做了 SOLICIT 没做 REQUEST，第二个客户端仍拿到了同一个
`::100` —— 因为 `address6_allocate` 只排除"已有租约"的地址，SOLICIT 阶段的预留不是租约。
必须走完 REQUEST→REPLY 才能观察到耗尽。

### 3.6 DUID 持久性（A8）—— 本节最意外的发现

源码 `make_duid` [dhcp6.c:617](</home/vcup/projects/dnsmasq/src/dhcp6.c#L617>) 的静态阅读
结论是"默认 DUID-LLT（时间字段参与），`--dhcp-duid` 生成 DUID-EN"。实测把**租约文件**这一
变量加进来后，行为不是"重启后不变"，而是三段式：

| 场景 | 启动 1 的 server-id | 启动 2 的 server-id | 判定 |
| --- | --- | --- | --- |
| 默认 DUID + 同一租约文件（首轮已提交租约，文件里有 `duid` 行） | `0001000132997339020000530001` | `0001000132997339020000530001` | **不变** |
| 默认 DUID + 每次全新租约文件（间隔 >1s） | `…3299733a020000530001` | `…3299733c020000530001` | **变**（DUID-LLT 的时间字段变了） |
| `--dhcp-duid=1234,00:11:22:33:44:55:66:77` + 租约文件里已有默认 DUID | `000100013299733c020000530001`（= 默认） | 同 | **配置被忽略** |
| `--dhcp-duid=…` + 全新租约文件 | `0002000004d20011223344556677` | `0002000004d20011223344556677` | DUID-EN，且靠租约文件跨重启保留 |

机制在 `lease.c:48`：读租约文件时先看第一列是不是 `duid`，是就直接 `parse_hex` 成
`daemon->duid` 并 `continue`；随后的 `lease_make_duid()` 见 `daemon->duid` 已非空就什么也
不做。所以：

- **DUID 的实际持久化载体是租约文件，不是 `--dhcp-duid` 配置**。配置只在租约文件没有
  `duid` 行的**首次**启动时生效。
- 首次启动后 dnsmasq 会把 DUID 写进租约文件（`file_dirty=1`），所以第二次启动起就以文件
  为准。这解释了一个反直觉现象：**改了 `--dhcp-duid` 重启，server-id 不变**。
- **没有持久租约文件时**，DUID-LLT 的时间字段取自启动时刻，因而**可能**每次启动都变；本用例的条件是「每次全新租约文件 + 间隔 >1s」，且该构建正常取 `now`。更准确的边界：**在无持久 DUID 载体且 RTC 不稳定/不可用时**，DUID-LLT 以当前时间生成、可能每次启动都变，实际稳定性取决于启动配置、租约存储与 RTC 条件（`dhcp6.c:631-642`：`!OPT_LEASE_RO` 才取 `now`；`OPT_LEASE_RO` 且无脚本、或 `HAVE_BROKEN_RTC` 构建时 `newnow` 保持 0 → DUID-LL，逐次启动不再携带时间）。本用例**未测** `leasefile-ro`/不稳定 RTC 两种条件。这正对上
  [B-11 验收行](</home/vcup/projects/loimi/docs/acceptance.md#L139>) 里"服务器 DUID 持久化、
  重启后不变须验收，否则客户端视为新服务器"的要求，但**载体是租约文件**这一点必须在
  Loimi 的合同里说清楚，否则照抄"DUID 在配置里"会得到一个会变的身份。

DUID-LLT 的结构也逐字节确认：`0001`(类型) `0001`(hw type) `32 99 73 3a`(时间，从
2000-01-01 起的秒数) `02 00 00 53 00 01`(接口 MAC)。**MAC 取的是"第一个非 loopback、
非 P-to-P、类型 <256 的接口"**，实测就是本用例的 veth 客户端 MAC。

### 3.7 地址分配的确定性（A9）

`address6_allocate` [dhcp6.c:492](</home/vcup/projects/dnsmasq/src/dhcp6.c#L492>) 用
SDBM 哈希 `(iaid, client-id)` 算起始偏移。实测（每次全新租约文件）：

| IAID | 第 1 次 | 第 2 次 |
| --- | --- | --- |
| 7 | `2001:db8:1::15d` | `2001:db8:1::15d` |
| 9 | `2001:db8:1::15f` | — |

同一 `(clid, iaid)` 在全新租约文件下得到同一地址，换 IAID 就换地址。这条对 Loimi 的意义：
"删除租约文件"不等于"客户端会拿到同一个地址"——只要 clid/iaid 不变，地址是算出来的，
不是记下来的。

---

## 4. B/C：relay 与 RA

### 4.1 RELAY-FORW / RELAY-REPL 的字节（B2b）

在 server 的 `s0` 上被动抓到的 RELAY-FORW（客户端发的是**未封装** SOLICIT）：

```
type=12  hop=0  link=2001:db8:10::1  peer=fe80::c1
opt 79 (CLIENT_MAC) len=16: 0001 020000aa0001      ← hwtype=1(ether), MAC
opt  9 (RELAY_MSG)  len=...: 01 12 00 01 ...        ← 内层是 SOLICIT(1)
UDP 547 → 547   IP 2001:db8:20::1 → 2001:db8:20::2（单播到 server）
```

RELAY-REPL：

```
type=13  hop=0  link=2001:db8:10::1  peer=fe80::c1
opt 9: 02 12 00 01 ...        ← 内层是 ADVERTISE(2)
UDP 547 → 547   IP 2001:db8:20::2 → 2001:db8:20::1
```

三条实测要点：

1. **RELAY-REPL 里没有 option 79。** 源码 `dhcp6_maybe_relay` 的注释 "Don't copy MAC
   address into reply" 得到字节级确认。
2. **option 79 的 MAC 来自 relay 自己的 ND 缓存**，不是报文里带的。同一配置下不先让
   relay 能解析到客户端 link-local（即 ND 缓存为空）时，RELAY-FORW 里**没有** 79。这是
   `get_client_mac()` 的行为，对 Loimi 的意义：relay 的 option 79 是"本机邻居表快照"，
   不是协议字段透传。
3. **未封装 SOLICIT 进入 relay 时 hop-count 置 0，不是 1。**
   `relay_upstream6` [rfc3315.c:2163](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2163>)：
   `if (msg_type == DHCP6RELAYFORW) hopcount = inbuff[1] + 1; else hopcount = 0;`。
   这里最初的断言写的是 1，实测为 0，属于**静态阅读时容易漏掉的分支**。

### 4.2 跳数上限（B3）

| 输入 RELAY-FORW 的 hop | 上游是否看到 | 上游看到的 hop |
| --- | --- | --- |
| 1 | 是 | 2 |
| 32 | **否** | —（33 > `HOP_COUNT_LIMIT`=32，`relay_upstream6` 直接 return 1） |

### 4.3 link-address 选池（B4）

server 的池在 `2001:db8:20::/64`（即 server 自己所在链路），而 relay 报的 link-address 是
`2001:db8:10::1`：

- 客户端**收不到**任何应答；
- server 日志：`no address range available for DHCPv6 request from relay at 2001:db8:10::1`。

对照组把池改成 `2001:db8:10::/64` 后立刻正常应答。这是 v6 relay 与 v4 的关键差异：
v6 的链路身份在 RELAY-FORW 头里，v4 在 BOOTP 的 giaddr。

### 4.4 与 DHCPv4 relay 的差异（B6）

| 维度 | DHCPv6 relay | DHCPv4 relay |
| --- | --- | --- |
| 链路标识 | RELAY-FORW 头 16 字节 link-address | BOOTP 头 4 字节 giaddr |
| relay 报文载体 | option 9，**可递归嵌套** | 整包就是 UDP 负载 |
| 客户端链路层地址 | option 79，由 relay 从 ND 缓存补 | option 82，由 relay 显式构造 |
| 广播位 | 无 | BOOTP flags 0x8000 |
| hop 上限 | 32（hop-count 字段 1 字节） | 8 位 hops 字段 |

实测支撑：同一轮抓包里 RELAY-FORW 有 79、无 82 类载体；hop=32 被丢弃。

### 4.5 RA 内容（C1）

有状态 `dhcp-range=2001:db8:1::,64` + `enable-ra` 的 RA：

```
ICMPv6 RA: cur_hop_limit=64  flags=0xC0 (M=1,O=1)  router_lifetime=1800
  opt 3  prefix-info: 2001:db8:1::/64  L=1 A=0  valid=0xffffffff preferred=0xffffffff
  opt 5  mtu: 1500
  opt 1  source-link-layer
  opt 31 dnssl: lifetime=0xffffffff  "example.lan"（补零到 8 字节边界）
  opt 25 rdnss: lifetime=0xffffffff  2001:db8:1::53
```

两条实测要点：

1. **RDNSS/DNSSL 的 lifetime 是接口地址的 preferred lifetime，本例 0xffffffff。**
   `radv.c:316` 起 `min_pref_time` 取 `glob_pref_time`/`ula_pref_time`/`link_pref_time`
   的最小非零值，而 `add_prefixes` 里对非 constructed context 直接
   `preferred = valid = 0xffffffff`。所以 DHCPv6 的 dns-server 配出来的 RDNSS 会带"永久"。
   这与 RFC 8106 建议的 ≤ `2 × MaxRtrAdvInterval` 不一致；**这是参考实现的行为，不是合同**。
2. **prefix option 的 A 位在有状态模式是 0**（`do_slaac` 只在 context 有 `CONTEXT_RA` 时
   置 1）。L 位恒为 1（未配 `off-link`）。
3. RA 会从**两类源地址**各发一份：接口的全局地址和 link-local（实测 `srcs` 里两者都有）。

### 4.6 ra-param（C2）

`ra-param=srv0,mtu:1400,high,4,900` 的实测效果：

| 项 | 默认 | 配了之后 |
| --- | --- | --- |
| MTU option | 1500 | **1400** |
| router lifetime | 1800 | **900** |
| flags 的 Prf 位（0x18 掩码） | 0x00（medium） | **0x08（high）** |
| `low` 对照 | — | **0x18** |

`ra-param=<if>,2`（间隔 2 秒）的实际节奏见 C7：前 60 秒用 5–20 秒的"启动期"间隔，
之后变成 3 秒 —— 因为 `calc_interval` 把 2 夹到下限 **4**，稳定期用 `3/4 × 4 = 3`。

```
实测 rel 时间: 0, 19, 33, 49, 59, 62, 65, 68, 71, ... 92
实测 gap:     19, 14, 16, 10,  3,  3,  3,  3,  3, ... 3
```

### 4.7 五种模式的 M/O 与 A 位（C3）

| `dhcp-range` 模式 | M | O | prefix A |
| --- | --- | --- | --- |
| `<prefix>,64`（有状态） | 1 | 1 | 0 |
| `<prefix>,ra-stateless,64` | 0 | 1 | 1 |
| `<prefix>,ra-only,64` | 0 | 0 | 1 |
| `<prefix>,slaac,64` | 0 | 0 | 1 |
| `<prefix>,ra-names,64` | 0 | 0 | 1 |

`ra-only` 与 `slaac` 在**报文层面完全一致**（源码里是同一个 `strcmp` 分支的两个字符串）。
`ra-names` 的差异不在 RA 报文里，而在 dnsmasq 是否去猜 SLAAC 地址并生成 DNS 记录
（本轮未测该 DNS 侧效果，见 §8）。

### 4.8 零寿命撤销（C4）

这是本轮**最难复现**的一条。三轮尝试后才得到可信结果：

1. 第一轮用普通 `dhcp-range=<prefix>,64`：前缀消失后**没有**任何 preferred=0 的通告。
   源码原因：`radv.c:332` 的旧前缀循环只遍历 `CONTEXT_OLD`，而 `CONTEXT_OLD` 只由
   `dhcp_construct_contexts` [dhcp6.c:814](</home/vcup/projects/dnsmasq/src/dhcp6.c#L814>)
   给 **`CONTEXT_CONSTRUCTED`** 的 context 打上。普通 range 不是 constructed，所以永远
   不会有撤销通告。
2. 第二轮换成 `dhcp-range=::1,constructor:srv0,…` 并重启 dnsmasq：仍然没有 —— 因为重启
   会丢掉 OLD 状态，撤销必须由**同一个进程**在 netlink `RTM_DELADDR` → `EVENT_NEWADDR`
   → `dhcp_construct_contexts()` 的路径上产生。
3. 第三轮保持进程存活并删地址：出现了 `RTR-ADVERT(srv0) 2001:db8:1:: old prefix`。
   但**抓包**里前缀还是 preferred=0xffffffff —— 因为本机内核会从 dnsmasq 自己发的 RA 里
   做 SLAAC，把该前缀的地址又装回来（`proto kernel_ra`），context 于是不消失。

最终可用的观测（同一进程、循环删除内核重新加回的地址）：

| 项 | 结果 |
| --- | --- |
| 撤销通告里的 preferred | **0** |
| 撤销通告里的 valid | 7199 → 7187 → …（从 7200 递减） |
| 撤销通告的 L 位 | 1（on-link 保持） |
| 旧前缀在新池通告里出现吗 | 出现，作为"old prefix"单独一项 |

`valid` 的初值 7200 来自 `dhcp6.c:842` 的硬顶 `if (context->saved_valid > 7200)
context->saved_valid = 7200;`（源码注释 "maximum time is 2 hours, from RFC"）。

**未闭合**：`router_lifetime` 在只发旧前缀时是否被置零（`radv.c:404` 的
`if (old_prefix && !parm.found_context) ra->lifetime = htons(0);`）。本例同时还有新前缀，
该分支不触发，所以**未测**。

### 4.9 RDNSS 占位替换与默认值（C5/C6）

`dhcp-option=option6:dns-server,[::],[fd00::],[2001:db8:1::53]` 的实测：

- `::`（未指定）→ 被替换成**接口的全局地址** `2001:db8:1::1`；
- `fd00::`（ULA 占位）→ 无 ULA 地址时**整条丢弃**（不出现在 RDNSS 里）；
- 显式地址 `2001:db8:1::53` → 原样保留。

未配 `option6:dns-server` 时：

| `port` | RDNSS |
| --- | --- |
| 53（DNS 开） | 默认带一条本机**接口 link-local**（`fe80::…`，内核生成的那个，不是手工配的） |
| 0（DNS 关） | 无 RDNSS |

判断条件是 `daemon->port == NAMESERVER_PORT`（radv.c:530 附近），**只认 53**：本用例一度
用 `port=5353` 试，结果没有默认 RDNSS，改成 53 才出现。

### 4.10 RA 模式对 DHCPv6 的影响（C8）

| 配置 | SOLICIT 结果 | INFORMATION-REQUEST |
| --- | --- | --- |
| `ra-stateless` | ADVERTISE，IA 内 `status 2 "address unavailable"`，**无 IAADDR**，带 DNS option | REPLY，带 DNS option，无 IA |
| 有状态（显式池） | ADVERTISE，**有** IAADDR `2001:db8:1::12f`，带 DNS option | — |

机制是 `address6_allocate` 跳过带 `CONTEXT_RA_STATELESS` 的 context
（[dhcp6.c:519](</home/vcup/projects/dnsmasq/src/dhcp6.c#L519>)），所以"stateless 模式照样
应答 SOLICIT，只是不给地址"。

**踩坑**：有状态模式必须给**显式地址区间**。只写 `dhcp-range=2001:db8:1::,64` 时 dnsmasq
根本不启动 DHCPv6 服务（日志里没有 `IP range` 行），SOLICIT 无应答 —— 这与 A 节的有状态
配置 `::100,::1ff,64` 是两回事。

---

## 5. D：DNS 角色

### 5.1 UDP/TCP 与缓存（D1/D2）

| 项 | 实测 |
| --- | --- |
| UDP 查询 | NOERROR，A `192.0.2.10`，TTL 300 |
| TCP 查询 | 同上；上游收到的是 **TCP** 连接 |
| 同名 TCP（UDP 已建立缓存） | 命中缓存，上游调用数不变（仍 1） |
| 3.2 秒后再查 | TTL 300 → **297**，上游调用数仍 1 |
| 不同名 | 上游调用数 +1 |

TTL 递减量与实际经过时间一致（3.2s → 减 3），不是固定步长。

### 5.2 负答（D3/D4）

| 变体 | 首答 | 第 2 次上游调用 | SOA 在 authority |
| --- | --- | --- | --- |
| NXDOMAIN + SOA(TTL=300, MINIMUM=2) | NXDOMAIN | **不增加**（命中缓存） | 有，回放 TTL ≤300 |
| NXDOMAIN **无** SOA | NXDOMAIN | **增加**（不缓存） | 无 |
| 无 SOA + `neg-ttl=45` | NXDOMAIN | **不增加** | 无 |
| 无 SOA + `no-negcache` | NXDOMAIN | 每次都增加 | 无 |

**负缓存寿命取 SOA MINIMUM，不是 SOA TTL**：本用例刻意为两者设了不同值（300 vs 2），
3 秒后再问，上游调用数从 1 变成 2 —— 证明缓存 2 秒就失效，而不是 300 秒。回放里 SOA 的
RR TTL 仍是 300（SOA 本身作为 RR 缓存），不能靠这个字段判断负缓存寿命。

NXDOMAIN 对**任意** qtype 复用：带 SOA 的 NXDOMAIN 缓存后问 `AAAA` 仍无上游调用。

### 5.3 stale（D5）

`use-stale-cache=3600`，上游首答 TTL=2，等 3.5 秒后上游开始不回包：

| 项 | 实测 |
| --- | --- |
| 是否返回旧数据 | 是，`192.0.2.10` |
| rcode | NOERROR |
| **回复 TTL** | **0** |
| EDE | code 3（Stale Answer） |
| 是否触发刷新 | 是（上游调用数增加） |

不开 `use-stale-cache` 时，同样场景客户端拿不到应答（超时），不是返回 0 字节答案。

这条与 [DNS 设计 §1.6 F19](</home/vcup/projects/loimi/docs/models/dns/design.md>) 记录的
"参考实现 TTL=0，Loimi 必须 >0"完全对上，本轮给出报文证据。

### 5.4 本地名 TTL（D6）

`host-record=local.example,192.0.2.50`：

| 配置 | 回复 TTL | 是否上游 |
| --- | --- | --- |
| 缺省 | **0** | 否 |
| `local-ttl=77` | **77** | 否 |
| `local-ttl=0` | **0** | 否 |

三个变体都不产生上游请求，确认本地名不冒充上游数据。

### 5.5 localise-queries（D7）

同一名字两条 `host-record`（`10.10.0.5` 与 `10.20.0.5`），查询发往不同监听地址：

| 查询目的地址 | 配 `localise-queries` | 不配 |
| --- | --- | --- |
| `10.10.0.1` | 只回 `10.10.0.5` | 两个都回 |
| `10.20.0.1` | 只回 `10.20.0.5` | 两个都回 |

裁剪依据是**查询的目的地址所在子网**（`forward.c:1787` 用 `dst_addr_4` 反查接口 netmask），
不是客户端源地址。对 Loimi 的意义：这是"按 listener 装配视图"的一个可用输入，但它用的
是**目的地址**而不是来源，与按客户端来源分视图不是同一件事。

**踩坑**：`host-record=multi.example,10.10.0.5,10.20.0.5` 单行写两个地址时只保留最后一个，
必须写成两行。

### 5.6 rebind（D8）

| 名字 | 上游给的地址 | 客户端得到 |
| --- | --- | --- |
| `public.example` | `93.184.216.34` | 正常答案 |
| `private.example` | `10.0.0.5` | **NOERROR，0 条 answer**，EDE 15 |
| `rebind-ok.example`（在 `rebind-domain-ok` 里） | `192.168.1.5` | 正常答案 |

三条要点：

1. **拒绝形态是"空答案 + 保留原 rcode"，不是 REFUSED**。客户端无法从 rcode 区分"名字
   不存在"与"被策略拦截"，只能靠 EDE。
2. **EDE 15 只在客户端带 OPT 时出现**。不带 OPT 的客户端拿到同样的空答案 NOERROR，但
   没有 EDE。
3. **`192.0.2.0/24` 在 dnsmasq 的 `private_net()` 名单里**（`rfc1035.c:422`），所以不能用它
   当"公网地址"做对照 —— 最初把公网样例写成 `192.0.2.10`，结果公网名也被拦了。

### 5.7 权威与 AXFR（D9）

`auth-server=ns1.auth.example,127.0.0.1` + `auth-zone=auth.example,127.0.0.0/8`：

| 查询 | 结果 |
| --- | --- |
| `auth.example SOA` | NOERROR，AA=1，1 answer + 1 authority |
| `www.auth.example A` | `127.0.0.9`，AA=1 |
| `nope.auth.example A` | NXDOMAIN，AA=1 |
| `auth.example AXFR`（未配 peer） | **客户端收到上游对 AXFR 的回答**，日志 `ignoring zone transfer request from 127.0.0.1` |
| `auth.example AXFR`（配 `auth-peer=127.0.0.1`） | TCP 上返回 4 条 RR |

**与静态阅读的差异**：源码
[auth.c:455](</home/vcup/projects/dnsmasq/src/auth.c#L455>) 的注释是 "Refuse all AXFR unless
--auth-sec-servers or auth-peers is set"，`return 0` 看起来像"不应答"。实测不是"无应答"：
`answer_auth` 返回 0 后，`forward.c` 的控制流**落回普通转发路径**，把 AXFR 当普通查询发给
上游，客户端于是收到上游的答复（本例上游回落 NODATA）。也就是说，**未授权的 AXFR 会被
泄漏给上游**。这对 Loimi 是一条明确要求：AXFR 拒绝必须在本职能内终结，不能"return 不处理"
就把报文交给下一跳。

补一条观察：AXFR 走 UDP 时 dnsmasq 不回（客户端超时）；走 TCP 才进入上面的路径。

### 5.8 0x20 编码（D10）

`do-0x20-encode` 下，同一客户端名字 `caseN.0x20.example` 在上游的四种大小写形态：

```
CASE0.0x20.exAmplE
CaSE1.0x20.EXAmPlE
cASE2.0X20.exaMple
cAse3.0X20.exaMPLe
```

- 每条的大小写位图不同（`rand32()` 每查询一次）；
- 上游原样回显 → 接受；
- 上游回**全小写** → dnsmasq 丢弃该答复并记
  `Case mismatch in DNS reply - check bit 0x20 encoding.`，客户端**收不到任何答复**（超时）。

默认（不加 `do-0x20-encode`）不编码 —— 该选项是显式开启的。

### 5.9 EDNS 注入（D11）

**`add-mac`**：客户端在独立 netns、经 veth 访问，且先 ping 一次让 ARP 表有条目：

```
上游 OPT rdata: fd e9 00 06 <6 字节 MAC>      ← option 65001 (0xfd e9), len 6
```

注入的 MAC 与 `ip neigh` 里看到的完全一致。三条附带事实：

1. **loopback 上没有 65001**：`find_mac` 只能查 ARP/ND 缓存，loopback 无链路层地址。最初
   在 `127.0.0.1` 上测，OPT 里什么都没有。
2. **客户端本来没带 OPT 时，回包的伪头被剥掉**（`process_reply` 的 `RRFILTER_EDNS0`）。
3. **注入的查询不进缓存**（`FREC_NO_CACHE` → `no_cache_dnssec=1`）：同名再查仍走上游。

**`add-subnet=24,64`**：上游 OPT 里 option 8（ECS）：

```
00 01 18 00 7f 00 00       family=1(IPv4)  source=24  scope=0  addr=127.0.0.0/24 截断
```

同样不缓存（第二次查询仍走上游）。

对 Loimi 的意义见 [DNS 设计 §2.4](</home/vcup/projects/loimi/docs/models/dns/design.md>)：
参考用"不缓存"回避了"缓存键缺 ECS/MAC 维度"的问题；Loimi 要么把这些字段纳入
`CacheIdentity`，要么显式拒绝缓存，不能因为参考不缓存就当作已解决。

### 5.10 TCP 与转发满槽（D12/D13）

**D12：`--max-tcp-connections` 在本 harness 里观察不到满槽效果。**
原因是 harness 一律 `dnsmasq -d`（README §4.2），而 `-d` 就是 `OPT_DEBUG`
（`option.c:428`）。`OPT_DEBUG` 下 TCP 连接**不 fork**（`dnsmasq.c:2115`、`:2243` 的
fork 分支被跳过），所有连接在主进程里串行处理。实测（`max-tcp-connections=20`）：

| 场景 | 结果 |
| --- | --- |
| 连接 A 查询后保持打开 | 拿到答复 |
| 连接 B 并发发起 | 3 秒内**无答复**（在内核 backlog 排队） |
| 关闭 A 后 B | **被服务**（证明是排队而非拒绝） |
| 日志 | 两条 query 顺序出现，串行 |

`-k`（`OPT_NO_FORK`，非 debug）理论上能测真满槽，但 userns 内 dnsmasq 无法 `setgroups`
降权，`-k` 启动即 `failed to change group-id to nobody` 退出（README §4.2 的另一面）。
**所以"满槽时不 accept、新连接排队"这条静态结论本轮未取得报文级证据，标为未执行。**

**D13：`dns-forward-max=1` 满表**：

| 时刻 | 结果 |
| --- | --- |
| 第一条查询挂起（上游不回），第二条并发 | **REFUSED** |
| 释放第一条后立刻再查 | 仍 REFUSED |
| 之后每 5 秒重试 | 第 10 秒恢复 NOERROR |

REFUSED 不带 EDE（`ede: []`）。恢复时间取决于
`get_new_frec` 回收"超过 `4*TIMEOUT`（=40 秒）"的陈旧记录（`forward.c:3145`），实测在
10 秒那次重试就恢复了 —— 因为第一条记录在 `s1.close()` 后由内核 ICMP 不可达/超时提前
清理，早于 40 秒硬上限。**这条只能说"恢复不是立即的"，具体恢复时刻本轮未做成确定性测量**。

---

## 6. 与静态阅读不一致处

本节只列**实测推翻了静态结论**或**静态没写清**的项。每条都给出用例名。

| # | 静态阅读 | 实测 | 用例 |
| --- | --- | --- | --- |
| 1 | `make_duid` 生成 DUID-LLT/EN；`--dhcp-duid` 指定 DUID | DUID 的真实持久化载体是**租约文件的 `duid` 行**；租约文件已有该行时 `--dhcp-duid` **被静默忽略**；**无持久载体且 RTC 不稳定/不可用时**默认 DUID-LLT 以当前时间生成、**可能**每次启动都变（稳定性取决于启动配置、租约存储与 RTC 条件） | A8 |
| 2 | `relay_upstream6` 把 hop-count +1 | 只对**输入已是 RELAY-FORW** 时 +1；未封装报文进入 relay 时置 **0** | B2b |
| 3 | `radv.c:316` 起 RDNSS 寿命取 `min_pref_time` | 该值在非 constructed context 上是接口地址的 preferred lifetime（本案 `0xffffffff`），不是 RFC 8106 的 `≤2×MaxRtrAdvInterval` | C1 |
| 4 | `radv.c:332` 循环旧前缀发 preferred=0 | 前提是 context 为 `CONTEXT_CONSTRUCTED` 且有 `CONTEXT_OLD`；普通 `dhcp-range` 永远不撤销；重启也会丢 OLD 状态 | C4 |
| 5 | `auth.c:455` "Refuse all AXFR" | 是"本职能不答"，控制流落回**普通转发**，未授权 AXFR 被泄漏给上游 | D9 |
| 6 | `calculate_times` 采纳客户端更短寿命 | 客户端 `preferred > valid` 时**两个值都被忽略**，回落配置值 | A2 |
| 7 | `--max-tcp-connections` 满槽不 accept | 在 `-d`（=OPT_DEBUG）下根本不 fork，满槽机制不生效；观察到的只是串行服务 | D12 |
| 8 | `--stop-dns-rebind` 清空 section 保留 rcode | 与静态一致，但补两条：EDE 15 只在客户端带 OPT 时附加；`192.0.2.0/24` 也在 private 名单里 | D8 |
| 9 | `--use-stale-cache` 回复 TTL=0 | 与静态一致；补：同时附 EDE 3，且每次都触发上游刷新 | D5 |
| 10 | `--localise-queries` 按子网裁剪 | 裁剪依据是**查询目的地址**所在子网（不是客户端源地址） | D7 |

---

## 7. 可复现性与运行记录

构建：`harness/dnsmasq/build-dnsmasq.sh --profile dhcpv4pxe`，
sha256 `123ea6d6…c60cca`（全串见 §1.1），`--version` 报
`2.93test4-11-gcf08eee`，`Compile time options` 含 `no-DNSSEC`。

连跑 3 轮的 `CASE_RESULT`（每次运行都是全新 userns + 全新产物目录）：

| 轮 | v6-stateful | v6-relay | ra-flags | dns-role |
| --- | --- | --- | --- | --- |
| 1 | PASS 57/0 | PASS 35/0 | PASS 60/0 | PASS 81/0 |
| 2 | PASS 57/0 | PASS 35/0 | PASS 60/0 | PASS 81/0 |
| 3 | PASS 57/0 | PASS 35/0 | PASS 60/0 | PASS 81/0 |

合计 233 条断言，0 失败，0 跳过。

每轮产物目录（示例，`/tmp` 下可丢弃）：

```
/tmp/dnsmasq-v6-stateful/20261125T103126Z/
/tmp/dnsmasq-v6-relay/20261125T103134Z/
/tmp/dnsmasq-v6-ra/20261125T103158Z/
/tmp/dnsmasq-v6-dns/20261125T103522Z/
```

每个目录里有该轮全部 `.conf` / `.log` / `.leases` / 抓包原文 / `obs.json`。

重跑：

```bash
cd harness/dnsmasq
./build-dnsmasq.sh --profile dhcpv4pxe
cd cases
python3 v6-stateful.py && python3 v6-relay.py && python3 ra-flags.py && python3 dns-role.py
```

---

## 8. 未执行项与原因

| 项 | 状态 | 原因 |
| --- | --- | --- |
| `--max-tcp-connections` 的真满槽（不 accept、backlog 排队） | **未执行** | harness 必须 `-d`（userns 无法降权），`-d`=OPT_DEBUG 下 TCP 不 fork，满槽路径不可达；`-k` 因 `setgroups` EPERM 无法启动 |
| DNSSEC 相关（验证、信任锚、AD 位、NSEC3 负答） | **未执行** | `dhcpv4pxe` 不含 DNSSEC；`full` profile 可构建（哈希校验通过）但本文未在其上跑用例。`full` 的哈希依赖宿主库版本，可复现性弱 |
| RA `router_lifetime` 在"只剩旧前缀"时归零 | **未执行** | 触发条件是 `old_prefix && !parm.found_context`；C4 场景同时有新前缀，该分支不进 |
| `ra-names` 的 DNS 侧效果（猜测 SLAAC 地址 → AAAA/PTR） | **未执行** | 只验证了 RA 报文形状（C3）；DNS 侧需要另一套用例 |
| `--dhcp-authoritative` 对 REBIND 建租约的影响 | **未执行** | 源码 `rfc3315.c:970` 有该分支，本轮 REBIND 只测了"有租约"路径 |
| DHCPv6 前缀委派（IA_PD / `--dhcp-range=::,constructor:...,ra-stateless` 之外的 PD） | **未执行** | 属 NET-V06/L-IP6-01 的 WAN PD 部分，不在本任务范围 |
| DHCPv6 `--dhcp-rapid-commit` | **未执行** | 未在配置面出现，未测 |
| 真实客户端（Windows/macOS/Linux 网络管理器、UEFI HTTP Boot）接受度 | **未执行** | 合成报文无法替代真实固件（README §0） |
| `--add-cpe-id`（65074）、`--umbrella`（20292）、EDNS Cookie/NSID/Padding | **未执行** | 同族但不在任务清单；只测了 add-mac/add-subnet |
| 多客户端并发、租约冲突、跨 relay 多级嵌套 | **未执行** | 合成拓扑只到一级 relay |
| `--hostsdir` / inotify 原子性、`--servers-file` 热重载、SIGHUP 语义 | **未执行** | 属 DNS 模型 U8 的其它条目 |
| DNS over TCP 的大答/分帧/超长帧 | **未执行** | 只测了一条正常 TCP 查询与并发串行 |
| `--dns-forward-max` 的精确恢复时刻 | **部分** | 只测到"不是立即恢复"，10 秒那次重试成功；未做确定性测量 |
| IPv6 listener / `--localise-queries` 在 IPv6 上的行为 | **未执行** | 源码明示只对 IPv4 的 A 记录生效（`rfc1035.c:1959`），未做报文验证 |
| `--auth-zone` 的子网/排除、反向区自动生成 | **未执行** | 只测了正向区与 AXFR 条件；属 U8 |

---

## 9. 对 Loimi 合同的约束

以下都是**实测支持的差分输入**，不是"应当照抄"。

### 9.1 L-IP6-01 / NET-V06（IPv6 地址面与 RA/撤销次序）

| 约束 | 依据 |
| --- | --- |
| "移除旧 subnet 时发送零寿命 RA 后撤路由"需要一个**显式的旧前缀状态机**：既不是普通 `dhcp-range` 的自然结果，也不能靠重启重建 | C4：只有 `CONTEXT_CONSTRUCTED` + 同进程 netlink 事件才产生 preferred=0 通告 |
| 撤销通告的 valid 寿命有 **7200 秒上限**，且从删除时刻起递减；不能复用原地址的无限寿命 | C4：valid 7200→7199→7187…；`dhcp6.c:842` |
| RA 里 RDNSS/DNSSL 的 lifetime 必须与"地址有效期"这一概念显式绑定，不能默认"永久" | C1：参考取接口 preferred lifetime，本案 0xffffffff，与 RFC 8106 建议不一致 |
| DUID 持久化要落到**明确的可持久载体**（文件/数据库），并且"配置里的 DUID"不能静默让位于旧文件值而不报告 | A8：租约文件优先于 `--dhcp-duid`，无日志提示 |
| RA 模式的 M/O/A 三个位是**独立可观察量**，五种模式的取值组合见 §4.7；`ra-only` 与 `slaac` 在报文上不可区分 | C3 |
| RA 周期有"启动期（5–20s）"与"稳定期（3/4–1 × interval）"两档，interval 下限被夹在 4 秒 | C7：`--ra-param=<if>,2` 实测稳定间隔 3 秒 |

### 9.2 NET-V20（DHCPv6 启动选项）

| 约束 | 依据 |
| --- | --- |
| 有状态 DHCPv6 的 SOLICIT/REQUEST 路径可用通用 dhcp-range 表达，但**必须给显式地址区间**；只给前缀不启动服务 | C8 |
| `ra-stateless` 模式下 SOLICIT 仍会被应答（ADVERTISE），只是 IA 内 `NoAddrsAvail`、无 IAADDR；不能用"无应答"判断 stateless | C8 |
| REBIND 可以在无租约时由 `--dhcp-authoritative` 建租约（静态读到的分支，本轮未测该路径） | rfc3315.c:970，**未执行** |

### 9.3 L-DNS-01/02/03（DNS 角色）

| 约束 | 依据 |
| --- | --- |
| 负缓存寿命取 `min(SOA TTL, SOA MINIMUM)`，且**不能用回放里 SOA 的 RR TTL 判断**后者 | D3a：TTL 300/MINIMUM 2，缓存 2 秒失效但回放 SOA TTL 仍是 300 |
| 无 SOA 的否定答案默认不缓存；`neg_ttl` 必须是显式配置项，不能成为产品默认 | D3b/D3c |
| stale 回复必须带 **TTL > 0**（RFC 8767 §4），参考实现的 TTL=0 是差异项；参考同时附 EDE 3 | D5 |
| `--stop-dns-rebind` 的形态是"空答案 + 保留 NOERROR + EDE 15"，不是 REFUSED；EDE 只在客户端带 OPT 时出现。Loimi 需要显式选定拒绝语义并在验收中记录 | D8 |
| 本地名默认 TTL=0 表示"下游不应缓存"，不等于永久有效；`local_ttl=0` 与缺省不可区分 | D6 |
| `--localise-queries` 的输入是**查询目的地址所在子网**，不是客户端源地址。若 Loimi 要用它做视图选择，必须显式说明这一输入 | D7 |
| ECS/MAC 注入使答案不可缓存是参考的**回避**手段，不是 Loimi 的 key 合同 | D11/D11b：注入后同名再查仍走上游 |
| 0x20 编码下上游大小写不匹配时参考**丢弃答复**（客户端超时），不是返回错误码 | D10b |
| 权威角色的 AXFR 拒绝必须在本职能内终结；"不处理并返回"会让请求落到转发路径 | D9 |

### 9.4 DNS 设计 §1.6 / §2.4 的 U8 待办

| U8 条目 | 本轮进展 |
| --- | --- |
| "每种参考默认在 §6 有对应向量" | 补了 17 个 DNS 用例，覆盖缓存/负答/stale/local-ttl/localise/rebind/权威/0x20/EDNS/TCP/forward-max |
| "TCP 满槽在 Loimi 侧选定的策略及其客户端可观察结果" | **参考侧满槽未取得证据**（`-d` 限制）；只拿到"`-d` 下串行、排队、关闭后服务"这一更粗的可观察行为。Loimi 仍需自选策略 |
| "`--auth-zone` 的子网/排除与反向区生成完整语义" | 未闭合，本轮只测正向区与 AXFR 条件 |
| "DNSSEC 打开后负答案与 NSEC3 覆盖" | 未执行（见 §8） |
| "ECS/MAC 注入下的 key 方案" | 取得上游可见字节（option 65001、ECS option 8）与"注入即不缓存"的事实；key 方案仍待设计 |
| "参考丢弃 vs Loimi 显式分类的逐条差异表" | 新增三条可入表：rebind 空答案+EDE、0x20 不匹配丢弃、AXFR 未授权落回转发 |

---

## 10. 未闭合清单

1. **`--max-tcp-connections` 真满槽**：需要能在 userns 内以非 debug 模式运行 dnsmasq 的
   办法（例如给容器加 `CAP_SETGID`，或用真实 root 的 netns）。当前 harness 结构下不可达。
2. **`router_lifetime` 归零**：需要一个"只剩旧前缀"的 RA 场景，即删除唯一的旧前缀且不
   引入新前缀。本轮 C4 为对照新前缀而保留了它，因此该分支未触发。
3. **`--dns-forward-max` 的确定性恢复时刻**：需要对上游 socket 做更可控的处理（避免
   内核 ICMP 不可达提前清理 frec），才能测到 `4*TIMEOUT` 的硬上限。
4. **RA 与 SLAAC 的交互**：本机内核会从 dnsmasq 的 RA 里做 SLAAC 并把地址装回来
   （`proto kernel_ra`），导致 C4 需要循环删除。若在真实路由场景（`accept_ra=0` 或
   `forwarding=1`）下，撤销行为可能更直接。userns 内无法改 sysctl，未验证。
5. **`--dhcp-duid` 与 `--dhcp-leasefile-ro` / `--leasefile-ro` 的组合**：源码里
   `make_duid` 对 `OPT_LEASE_RO` 有分支（`newnow=0` 时用 DUID-LL 而非 DUID-LLT），本轮未测。
6. **多级 relay 嵌套**（RELAY-FORW 套 RELAY-FORW）：源码支持递归，本轮只测单级。
7. **IA_TA / IA_PD**：本轮只测 IA_NA；`address6_allocate` 的 `temp_addr` 分支未验证。
8. **`--dhcp-rapid-commit`**：未配置、未测。
