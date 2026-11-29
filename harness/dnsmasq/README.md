# dnsmasq 证据 harness

本目录是本仓库**唯一**的 dnsmasq 构建与探测 harness。它从只读挂载的源码树做树外构建，在一次性 user+net namespace 里跑 DHCPv4 往返，产出可复现的二进制哈希与日志。

- 证据来源：`/home/vcup/projects/dnsmasq`（只读挂载）
- 产物位置：`/tmp` 下的可丢弃目录
- 仓库内只保存：脚本、探针、本 README
- **禁止**引用 `.scratch/extra-src/dnsmasq` 之类的本地克隆作为证据来源

---

## 0. 证据边界（先读这一节）

本 harness 产出的是 **W 类证据（本地实测）**，不是规范结论。

| 能证明 | 不能证明 |
| --- | --- |
| 这一份 commit、这一组 COPTS、这台内核上的编译器产出这个哈希 | 上游 dnsmasq 的其他版本/发行版包行为相同 |
| 合成 DHCPDISCOVER 在此配置下得到 OFFER/ACK | 真实 PXE/iPXE 固件、真实网卡、真实交换机下的行为 |
| 配置文件语法通过 `--test` | RFC 2119/2131/5970 合规性 |
| 隔离 netns 内的单客户端往返 | 并发、多网段、中继、租约冲突等场景 |
| dnsmasq 的服务端行为 | Loimi 自身实现的行为（Loimi 当前无实现） |

> 上表「不能证明」列的**中继**一项已有更新：`cases/relay-*.sh` 用三 netns 拓扑（client—relay—server）取得了单跳 relay 的报文级证据（9 用例 492 CHECK，见 §5 覆盖矩阵）；**多跳级联、真实交换机 option 82 注入、并发与租约冲突现场仍是 U**。该表其余各行未变。

三条必须连带引用本节的限定：

1. **合成报文 ≠ 真实固件。** 探针是手工构造的 BOOTP/DHCP 帧，只带最小选项集。它不模拟固件特有的选项顺序、畸形字段、重传时序。
2. **仍然没有真实二层。** 多数用例（`matrix*`/`probe*`/`pxemode*`/`tftp-*`）是单 netns 内的单（或两个）客户端 veth 对；`relay-*` 与 `v6-relay.py` 用三 netns 成链（client—relay—server），`v6-*`/`ra-*`/`dns-*` 用独立客户端 netns 以分开抓包。**但都没有真实交换机、真实广播域边界、真实 NAT，也没有真实固件与并发压力**——这些仍是 U（见 §5.3）。
3. **构建哈希绑定工具链。** 哈希在 gcc 16.2.1 + make 4.4.1 下成立；换编译器或 CFLAGS 会变（脚本会明确报警并以 exit 2 退出，而不是假装通过）。

引用任何本 harness 的结论时，请连同 §3 的环境表与对应产物路径一起引用。

---

## 1. 复现步骤

前置：容器内需有 `gcc`、`make`、`git`、`python3`、`util-linux`（`unshare`）、`iproute2`（`ip`）。本 harness 实测版本见 §3。

### 1.1 构建

```bash
cd harness/dnsmasq
./build-dnsmasq.sh                      # 默认 profile=dhcpv4pxe，产物到 /tmp/dmsq-build
./build-dnsmasq.sh --profile minimal    # 对照：不含 -DNO_ID（**仍编入 DHCPv4/DHCPv6/TFTP**，不是 DHCPv6 专用构建）
./build-dnsmasq.sh --profile full       # 加 DNSSEC + conntrack
./build-dnsmasq.sh --list-profiles      # 看所有预置 profile 与期望哈希
```

脚本行为：

- `set -eu`；任一步失败即中止。
- 构建前清空产物目录顶层的旧对象与旧二进制，只保留 `env.txt` / `recipe.txt` / `result.txt`。
- 拒绝把 `--out` 指向源码树（含软链接解析后落在源码树内的情形），直接 exit 1。
- 打印 `sha256`、字节数、`--version` 与 `Compile time options`。
- 预置 profile 会校验期望哈希：不一致时打印双方值并以 **exit 2** 退出（这是"环境不同"，不是"脚本坏了"）。
- 每次运行把环境快照写入 `<out>/env.txt`，配方写入 `<out>/recipe.txt`，结果写入 `<out>/result.txt`。

自定义编译选项（不校验哈希）：

```bash
./build-dnsmasq.sh --copts '-DHAVE_DHCP -DHAVE_TFTP -DHAVE_LINUX_NETWORK'
```

### 1.2 冒烟测试

```bash
cd harness/dnsmasq
./smoke-dhcp.sh --bin /tmp/dmsq-build/dnsmasq
```

成功时输出：

```
SMOKE_RESULT PASS_DORA（DISCOVER→OFFER→REQUEST→ACK，租约已落盘）
SMOKE_ARTIFACTS=/tmp/loimi-dnsmasq-artifacts/<UTC 时间戳>-smoke
```

退出码：

| 码 | 含义 |
| --- | --- |
| 0 | 通过（默认要求完整 DORA） |
| 1 | 断言失败（探针与服务端日志矛盾、未达 `--expect` 级别） |
| 2 | 环境不足，已退化为 `--test`（**弱证据，无报文**） |

`--expect offer` 只要求拿到 DHCPOFFER。

### 1.3 一次跑完（推荐）

```bash
cd harness/dnsmasq
./build-dnsmasq.sh --profile dhcpv4pxe && ./smoke-dhcp.sh --bin /tmp/dmsq-build/dnsmasq
```

---

## 2. 文件说明

| 文件 | 作用 |
| --- | --- |
| `build-dnsmasq.sh` | 树外构建 + 哈希校验 + 环境/配方落盘 |
| `smoke-dhcp.sh` | 隔离 netns 内的 DHCPv4 冒烟测试入口 |
| `lib/common.sh` | 隔离环境通用函数：userns 再执行、veth 拓扑、dnsmasq 启停、超时、日志约定、源码树写保护 |
| `lib/dhcp_probe.py` | 标准库 DHCPv4 客户端探针（AF_PACKET），不依赖 scapy/dhclient/udhcpc |

产物（全部可丢弃，不在仓库内）：

| 路径 | 内容 |
| --- | --- |
| `/tmp/dmsq-build/dnsmasq` | 默认产物二进制 |
| `<out>/env.txt` | 构建时的工具链/内核/能力快照 |
| `<out>/recipe.txt` | profile、COPTS、commit、describe、工作树状态 |
| `<out>/result.txt` | sha256、字节数、耗时、`--version`、编译选项 |
| `<out>/build.log` | 完整编译日志 |
| `/tmp/loimi-dnsmasq-artifacts/<ts>-smoke/` | `dnsmasq.conf`、`dnsmasq.log`、`dnsmasq.leases`、`probe.log` |

### 2.1 `cases/` 场景用例（历史实验记录的可复跑形态）

`.scratch` 时期的场景脚本与实验记录已迁入仓库：脚本在 `cases/`，记录在
`docs/research/dnsmasq-dhcp-experiments.md` 与 `docs/research/dnsmasq-dhcpv6-experiments.md`。
迁移只改**证据锚定与路径**（`DM` 参数化到本 harness 的树外构建产物、结果落 `${OUT}`、
不写源码树），结论与限定未改。这些用例**不依赖任何本地克隆，也不依赖 `/tmp` 下的一次性脚本**。

公共装配层：[`cases/lib/case-net.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/lib/case-net.sh>)。
它做四件事：解析/校验被测二进制（缺则按 `CASE_PROFILE` 现场树外构建）、建统一 `OUT`、
未在隔离内时 `unshare -Urn --map-root-user` 重新执行自身、登记所有后台进程并统一清理。
因此用例不再需要调用方手写 `unshare` 前缀。

| 用例 | 原 `.scratch` 路径 | 测什么 | 对应记录 |
| --- | --- | --- | --- |
| `cases/matrix.sh` | `matrix.sh` | PXE 启动载荷到达客户端的字段（A–F） | DHCPv4 记录 §5.1 |
| `cases/matrix2.sh` | `matrix2.sh` | iPXE chainload 分流键 = option 175；proxy 共存 | §5.2 |
| `cases/matrix3.sh` | `matrix3.sh` | 纯 proxy 实例对 PXE / 非 PXE / UEFI 三类客户端 | §5.3 |
| `cases/matrix8.sh` | `matrix8.sh` | 一块网卡上两个竞争服务器（**已知无效对照**，见下） | §5.4 |
| `cases/matrix9.sh` + `probe-matrix9-client.py` | `matrix9.sh`（含内嵌 heredoc） | 共用 server-id 时 REQUEST 收到 NAK+ACK 的单次过程 | §5.4 |
| `cases/matrix10.sh` + `probe-matrix10-loop.py` | `matrix10.sh`（含内嵌 heredoc） | 20 轮确定性循环；`--distinct-id` 为可区分 server-id 的对照 | §5.4 |
| `cases/probe-timing.sh` + `probe-discover-latency.py` | `probe-timing.sh` | `no-ping` 的 A/B 时延 | §5.5 |
| `cases/probe4011.sh` | `probe4011.sh` + 记录期只在 `/tmp` 跑过的同目的探针 | 4011 只在 `enable_pxe` 时 bind（两臂对照） | 能力版图 §3.1 |
| `cases/probe4011b.sh` | `probe4011b.sh` | **保留原前提与原失败形态**：`ciaddr=0.0.0.0` + boot item `0,0` ⇒ 无应答 | 能力版图 §3.8 |
| `cases/pxemode-encap-experiment.py` | `pxemode-encap-experiment.py` | `--dhcp-option-pxe` 的 pxemode 16 用例 | DHCPv4 记录 §8 |
| `cases/dhcp-probe.py` | `dhcp-probe.py` | 线级 DHCPv4/PXE 探针（可执行，也可 import） | 全部 v4 用例 |
| `cases/dhcpv6/00-setup-dnsmasq.sh` | `dhcpv6-experiment/00-setup-dnsmasq.sh` | 构建 `profile=minimal` 并打印/校验哈希 | DHCPv6 记录 §1–2 |
| `cases/dhcpv6/10-oro-matrix.sh` + `11-oro-matrix.py` | 同路径 | ORO 判别矩阵（A–E） | §4.1 |
| `cases/dhcpv6/20-encoding.sh` | 同路径 | 59/60/61/62 的字节级编码 | §4.2–4.3 |
| `cases/dhcpv6/30-length-pass-through.sh` | 同路径 | 无长度校验（负面结果） | §4.5 |

复现命令（全部可一条命令跑通；`DM` 覆盖二进制，`OUT` 覆盖结果目录）：

```bash
cd harness/dnsmasq/cases

# DHCPv4 / PXE（默认 profile=dhcpv4pxe，产物 /tmp/dmsq-build/dnsmasq）
./matrix.sh                 # A–F，约 15 s
./matrix2.sh                # G1–G3 + proxy，约 15 s
./matrix3.sh                # H1–H3，约 10 s
./matrix10.sh               # 20 轮共用 server-id，约 30 s
./matrix10.sh --distinct-id --runs 8   # 对照臂：可区分 server-id
./probe-timing.sh           # 两臂各 3 次，约 45 s（含每轮 3 s ping 等待）
./probe4011.sh              # 67 与 67+4011 两臂
./pxemode-encap-experiment.py          # 16 用例，约 40 s

# DHCPv6（默认 profile=minimal，产物 /tmp/dmsq-build-min/dnsmasq）
./dhcpv6/00-setup-dnsmasq.sh
./dhcpv6/10-oro-matrix.sh
./dhcpv6/20-encoding.sh
./dhcpv6/30-length-pass-through.sh
```

`probe4011b.sh` 与 `matrix8.sh` 是**故意保留失败/无效形态**的用例：前者记录"4011 无应答"
其实是探针前提不成立（能力版图 §3.8 拆出三条真实前提），后者看似"不同 server-id"
但两个 OFFER 的 option 54 相同（实测）。两者都在脚本头注明，不要当成能力边界证据。

> 目录共享：`cases/` 下其他任务的 `tftp-*`、`relay-*`、`lease-*`、`script-*`、`v6-*`、
> `ra-*`、`dns-*` 用例由各自任务负责；本节只列本批（`matrix*`/`probe*`/`pxemode*`/`dhcpv6/`）。

本批用例的实测身份（迁移后复跑，三个 profile 均哈希校验通过）：

| profile | 用例 | sha256 | 字节 | 可复现性 |
| --- | --- | --- | --- | --- |
| `dhcpv4pxe` | `matrix*`、`probe*`、`pxemode*` | `123ea6d6…c60cca` | 497696 | 强：只用 gcc + 源码树 |
| `minimal` | `dhcpv6/*` | `49008f26…c0b49` | 497904 | 强：同上，且与 `dhcpv4pxe` 只差 `-DNO_ID`。**仍编入 DHCPv4/DHCPv6/TFTP，不是 DHCPv6 专用构建**，见 §3.1 |
| `full` | （本批未用） | `b8a3032f…f34505` | 551920 | **弱**：链接宿主 `nettle`/`hogweed`/`gmp`/`libnetfilter_conntrack`，库版本变化即改哈希 |

`full` 不得用于可复现性论证；引用它需连宿主库版本一起写。本 README §3.1 的哈希表与本表一致。

---

## 3. 实测记录

环境（`build-dnsmasq.sh` 自动写入 `env.txt`）：

| 项 | 值 |
| --- | --- |
| 源码 | `/home/vcup/projects/dnsmasq`（只读挂载） |
| commit | `cf08eeee12b0f76a1259736c7795bfae82e08d2c` |
| `git describe` | `v2.93test4-11-gcf08eee` |
| 工作树 | clean（构建前后 `git status --porcelain` 均为空） |
| gcc | 16.2.1 20260810 |
| make | GNU Make 4.4.1 |
| python3 | 3.14.8 |
| unshare | util-linux 2.42.4 |
| 内核 | 见 `env.txt` |

### 3.1 构建哈希

| profile | COPTS 要点 | sha256 | 字节 | `--version` |
| --- | --- | --- | --- | --- |
| `dhcpv4pxe` | DHCP/DHCP6/TFTP/SCRIPT/LINUX_NETWORK/**NO_ID** | `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` | 497696 | `2.93test4-11-gcf08eee`，含 `no-ID`、`no-DNSSEC` |
| `minimal` | **DHCP/DHCP6/TFTP**/LINUX_NETWORK（**不含 NO_ID**） | `49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49` | 497904 | `2.93test4-11-gcf08eee`，`--version` 实收 `DHCP DHCPv6 TFTP`，无 `no-ID` |
| `full` | 上 + `HAVE_DNSSEC` + `HAVE_CONNTRACK` | `b8a3032fe38f15043708fa45941614ecf68d78c5c656a60db28db4d1edf34505` | 551920 | 含 `DNSSEC`、`conntrack`、`no-ID` |

**`minimal` 的名字不等于隔离（必读）：** `minimal` **仍编入 DHCPv4、DHCPv6 与 TFTP**（COPTS `-DHAVE_DHCP -DHAVE_TFTP -DHAVE_DHCP6`，`--version` 与 `dhcpv4pxe` 一样打印 `DHCP DHCPv6 TFTP`），与 `dhcpv4pxe` 的**唯一实质差异是无 `-DNO_ID`**。它**不是**「DHCPv6 专用构建」、也不是「功能隔离的最小 DHCPv6 子集」。本仓库把它用于 `dhcpv6/*`（启动选项 59–62 的 ORO/编码/长度直通）只是因为那批用例签名在该哈希上，**不构成「v6 行为与 v4 无关」的证明**。任何 v6 相关结论必须**绑定具体用例名与具体可观察行为**（配置、报文、断言），**不得把 profile 名当作隔离依据**，也不得由「该用例跑在 minimal 上」推出「所有 v6 分支已隔离验证」。

**已验证的关键差异：** `dhcpv4pxe` 与 `minimal` 的唯一实质差异是 `-DNO_ID`。单独去掉 `-DNO_ID`（其余 COPTS 保持 `dhcpv4pxe`）复现出的正是 `minimal` 的哈希 `49008f26…`。`NO_ID` 取消 CHAOS TXT 统计记录（`src/cache.c`、`src/rfc1035.c`、`src/option.c` 中 `#ifndef NO_ID` 段），因此影响二进制内容。

**已验证的稳定性：**

- 同一 `--out` 目录反复切换 profile，四个连续构建均得到上表对应哈希（清理逻辑有效，`.copts_<md5>` 缓存不串味）。
- 全新目录重建 `dhcpv4pxe` 两次，哈希一致。
- `full` profile 依赖宿主 `nettle`/`hogweed`/`gmp`/`libnetfilter_conntrack`；这些库版本变化会改变其哈希，故 `full` 的哈希可复现性弱于前两个。

### 3.2 冒烟测试结果

`./smoke-dhcp.sh --bin /tmp/dmsq-build/dnsmasq` 实测：

```
probe: iface=cli0 smac=02:00:00:53:00:01
probe: sent DHCPDISCOVER
probe: DHCPOFFER yiaddr=10.53.0.78 server-id=10.53.0.1 lease-time=43200s
probe: sent DHCPREQUEST 10.53.0.78
probe: DHCPACK yiaddr=10.53.0.78
PROBE_RESULT DORA_COMPLETE
```

服务端日志同步留痕：

```
dnsmasq-dhcp: DHCPDISCOVER(srv0) 02:00:00:53:00:01
dnsmasq-dhcp: DHCPOFFER(srv0) 10.53.0.78 02:00:00:53:00:01
dnsmasq-dhcp: DHCPREQUEST(srv0) 10.53.0.78 02:00:00:53:00:01
dnsmasq-dhcp: DHCPACK(srv0) 10.53.0.78 02:00:00:53:00:01
```

租约落盘（`dnsmasq.leases`）：

```
1795633532 02:00:00:53:00:01 10.53.0.78 * 01:02:00:00:53:00:01
```

`dhcpv4pxe`、`minimal`、`full` 三个 profile 的二进制均通过同一冒烟测试。

---

## 4. 隔离环境的硬约束（踩过的坑）

这些不是 dnsmasq 的缺陷，是容器 + user namespace 的限制。`lib/common.sh` 已全部处理。

1. **默认 netns 无 `CAP_NET_ADMIN`/`CAP_NET_RAW`。** `ip link add` 与 `AF_PACKET` 都报 EPERM。必须在 `unshare -Urn --map-root-user` 内工作。
2. **userns 内必须 `-d` 前台运行。** `/proc/self/setgroups` 为 `deny`，`setgroups()` 返回 EPERM，dnsmasq 正常降权路径失败并退出（exit=5）。harness 一律 `-d`。
3. **日志不要用 `--log-facility=<file>`。** userns 内 dnsmasq 无法 `chown` 该文件，会多打一条 `warning: failed to change owner ... Invalid argument`。改用 `--log-facility=-` 写 stderr，由 shell 重定向到文件。
4. **客户端不能用 UDP:68 收报文。** 拿到租约前接口无 IPv4 地址，UDP socket 收不到广播应答。探针用 `AF_PACKET` 在链路层收发，这也是真实 DHCP 客户端的做法。
5. **必须 `--dhcp-leasefile` 显式指定到可写目录。** 默认 `/var/lib/misc/dnsmasq.leases` 只读，dnsmasq 会直接启动失败。
6. **`--port=0` 关掉 DNS 监听面（默认配置）。** 早期本 harness 只考察 DHCP，因此默认关 DNS；**这不等于 DNS 没有报文证据**：需要 DNS 面时显式不关 `port`，由 `cases/dns-role.py`（17 用例 81 断言，DHCPv4/缓存/负答/stale/local-ttl/localise-queries/rebind/权威与 AXFR/0x20/EDNS/负载）覆盖，见 `docs/research/dnsmasq-v6-ra-dns-experiment.md` §5。仍无报文证据的只有 **DNSSEC 全部路径**（`dhcpv4pxe` 构建不含 DNSSEC，`full` 未在其上跑用例）。

---

## 5. 覆盖矩阵与已知未覆盖（仍是 U）

### 5.1 cases 覆盖矩阵（用例文件 → 覆盖章节 → 证据级别）

产出证据的行一律是 **W（本地实测）**，且**每个 W 绑定自己的构建**：「`dhcpv4pxe`」= sha256 `123ea6d6…c60cca`，
「`minimal`」= sha256 `49008f26…c0b49`。同一事实不在两个构建之间互相顶替（不同构建要各自署名，不为了统一而重跑）。**`minimal` 不是隔离构建**（仍编入 DHCPv4/DHCPv6/TFTP，见 §3.1）：该列出现 `minimal` 只说明「这条用例跑在这个哈希上」，**任何 v6 结论必须绑定具体用例名与具体可观察行为，不得把 profile 名当隔离依据**。

| 用例文件（真实文件名） | 覆盖章节 | 证据级别 |
| --- | --- | --- |
| `cases/matrix.sh`、`matrix2.sh`、`matrix3.sh`、`matrix9.sh`、`matrix10.sh`（+ `probe-matrix*.py`） | DHCPv4 启动载荷字段 A–F、iPXE chainload 分流键（option 175）、纯 proxy 三客户端、共用 server-id 的 NAK+ACK、20 轮确定性 | W：`dhcpv4pxe`；§2.1 表与 `docs/research/dnsmasq-dhcp-experiments.md` §5 |
| `cases/matrix8.sh`、`probe4011b.sh` | **故意保留的失败/无效形态**（竞争 server 的 option 54 相同；4011 探针前提不成立） | 不算能力边界证据，仅作反例留存 |
| `cases/probe-timing.sh`（+ `probe-discover-latency.py`）、`probe4011.sh` | `no-ping` 的 A/B 时延；4011 只在 `enable_pxe` 时 bind（两臂） | W：`dhcpv4pxe` |
| `cases/pxemode-encap-experiment.py` | `--dhcp-option-pxe` 的 pxemode/encap 16 用例（非 PXE 客户端外泄、arch 1 漏发） | W：`dhcpv4pxe`（16 用例 ×3 次，`mismatches=0`） |
| `cases/dhcpv6/00-setup-dnsmasq.sh`、`10-oro-matrix.sh`+`11-oro-matrix.py`、`20-encoding.sh`、`30-length-pass-through.sh` | DHCPv6 启动选项 59–62 的 ORO 判别、字节级编码、无长度校验（负面结果） | W：**`minimal`**（该组不在 `dhcpv4pxe` 上跑） |
| `cases/tftp-run.py` | **TFTP 交付全链**：RRQ 时序与逐块字节、OACK 四选项协商与钳制、超时/重传/120s 放弃、`ERR_TID` 与各错误码、路径与权限三身份、并发上限与单端口、监听面、与 DHCP 解耦；**含三处运行期缺陷**（同进程串号、跨客户端泄漏、单端口约 50% 失败） | W：`dhcpv4pxe`，45 用例 × 3 轮 `--all --slow` 全跑 45/45 PASS（`docs/research/dnsmasq-tftp-experiment.md`） |
| `cases/relay-giaddr.sh`、`relay-split.sh`、`relay-option82.sh`、`relay-renew.sh`、`relay-delayed-reply.sh` | **DHCPv4 relay / split-relay**：giaddr 注入与回包定向、option 82 注入/透传/回显/剥离（普通 vs split）、回包 ingress 过滤、relay 后单播续租、同接口 relay+server 双 OFFER、延后应答首条丢失 | W：`dhcpv4pxe`，9 用例 492 CHECK × 3 次重跑（`docs/research/dnsmasq-relay-lease-experiment.md`）；仅**单跳** |
| `cases/lease-persist.sh`（+ `lease-ttl-query.py`） | **租约持久化与恢复**：落盘/重启同址恢复、预写租约在 INIT-REBOOT 被认可、过期条目启动即 prune、`--leasefile-ro` 两形态、`--dhcp-lease-max` 耗尽（OFFER 后 NAK）、`--dhcp-ttl` | W：`dhcpv4pxe`，72 CHECK × 3 次重跑 |
| `cases/lease-query.sh` | RFC 4388 leasequery 分支（含 `giaddr=255.255.255.255` 非标准约定、`--leasequery` 改变租约文件格式） | W：`dhcpv4pxe`，51 CHECK × 3 次重跑 |
| `cases/script-events.sh` | `--dhcp-script` 事件类型/argv/环境变量/触发时机/`script-arp`/`script-on-renewal` | W：`dhcpv4pxe`，90 CHECK × 3 次重跑 |
| `cases/alloc-policy.sh` | 分配策略：`--dhcp-sequential-ip`/`--dhcp-authoritative`/`--dhcp-broadcast`/`--dhcp-reply-delay`/`--dhcp-no-override`/`--dhcp-host` 三匹配/`--dhcp-ignore*`/shared-network | W：`dhcpv4pxe`，90 CHECK × 3 次重跑 |
| `cases/v6-stateful.py` | **DHCPv6 有状态**：SOLICIT→REPLY、寿命钳制、RENEW/REBIND、RELEASE/CONFIRM/DECLINE、池耗尽、DUID 持久化、分配确定性 | W：`dhcpv4pxe`，57 断言 / 10 例 × 3 轮 |
| `cases/v6-relay.py` | **DHCPv6 relay**：RELAY-FORW/RELAY-REPL 字节、option 9/79、link-address 选池、跳数上限 32 | W：`dhcpv4pxe`，35 断言 / 7 例 × 3 轮；仅**一级** relay |
| `cases/ra-flags.py` | **RA**：M/O/flags/prefix/RDNSS/DNSSL/MTU/router lifetime、`ra-param`、五种模式、零寿命撤销、RDNSS 占位替换 | W：`dhcpv4pxe`，60 断言 / 12 例 × 3 轮 |
| `cases/dns-role.py` | **DNS 角色**：UDP/TCP、缓存 TTL 递减、负答（SOA 与 `--neg-ttl`）、`--no-negcache`、stale（回复 TTL=0）、local-ttl、localise-queries、rebind、权威与 AXFR、0x20、EDNS 注入、`dns-forward-max` 满槽 | W：`dhcpv4pxe`，81 断言 / 17 例 × 3 轮（`docs/research/dnsmasq-v6-ra-dns-experiment.md` §5） |
| `cases/lib/case-net.sh`、`dhcp-probe.py`、`relay-lib-case.sh`、`relay-lib-topo.sh`、`relay-lib-frame.py`、`v6-lib.py` | 公共装配层与探针库（userns 再执行、拓扑、报文构造/抓包），不单独产出证据 | — |

复跑单个文件即 `cd harness/dnsmasq/cases && <文件>`；构建与哈希校验见 §1.1／§3.1，各文件的用例数与断言数写在对应实验文档里。

### 5.2 已移出「未覆盖」（已由用例覆盖）

以下各项过去列在本节，现已移出，**不再写作 U**（每项都指向真实用例文件与实验记录）：

- **TFTP 传输** → 由 [`cases/tftp-run.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/tftp-run.py>) 覆盖（45 用例 ×3 轮，`dhcpv4pxe`=`123ea6d6…c60cca`），记录见 `docs/research/dnsmasq-tftp-experiment.md`。
- **DHCPv6 / RA** → 由 [`cases/v6-stateful.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/v6-stateful.py>)、[`v6-relay.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/v6-relay.py>)、[`ra-flags.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/ra-flags.py>) 覆盖（57+35+60 断言 ×3 轮），记录见 `docs/research/dnsmasq-v6-ra-dns-experiment.md` §3/§4；启动选项 59–62 另由 `cases/dhcpv6/*` 在 `minimal` 构建上覆盖。
- **中继** → 由 [`cases/relay-giaddr.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-giaddr.sh>) 等 5 个 `relay-*.sh` 覆盖（9 用例 492 CHECK ×3 次重跑），记录见 `docs/research/dnsmasq-relay-lease-experiment.md`；DHCPv6 relay 另见 `v6-relay.py`。
- **DNS 侧行为**（原「harness 固定 `port=0`」）→ 由 [`cases/dns-role.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dns-role.py>) 覆盖（17 用例 81 断言 ×3 轮）；只有 **DNSSEC** 仍未覆盖（见下）。
- **ProxyDHCP 的 4011 二次交换** → 由 [`cases/probe4011.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/probe4011.sh>) 两臂对照覆盖（真实固件是否这样敲门仍 U，见下）。

### 5.3 仍未覆盖（仍是 U，不得以相邻实验外推）

- **真实固件**：iPXE、网卡 PXE ROM、UEFI（含 UEFI HTTP Boot）——所有报文形态结论只到合成帧或源码（S），没有真实固件参与。
- **多客户端并发**：全部用例是串行单（或两个）客户端，没有并发压力与竞态观察。
- **租约冲突现场**：DECLINE/冲突检测在真实网段的表现、`--dhcp-authoritative` 下 RENEWING 丢失恢复——未做。
- **DNSSEC 全部路径**：`dhcpv4pxe` 构建不含 DNSSEC；`full` 可构建但未在其上跑用例，且其哈希可复现性弱（§3.1）。
- **网络面残余**：多跳 relay 级联（hops>1）、真实交换机 option 82 注入、跨 NAT、IPv6 上的 TFTP、`netascii`、大文件块号回绕、服务端磁盘读失败注入。
- **DNS 面残余**：`--auth-zone` 子网/排除与反向区自动生成、`--hostsdir`/inotify 原子性、`--max-tcp-connections` 真满槽（`-d` 下 TCP 不 fork，路径不可达）。

补这些需要在现有用例之外新增探测能力，并同步更新 §5.1 矩阵。

---

## 6. 与文档的关系

本 harness 是其他文档引用 dnsmasq 实测证据时的**唯一可复现路径**。`docs/research/dnsmasq-capability-map.md` 等文档中的"实测补充"结论，其二进制应能由本 harness 重现同名哈希。

引用规则：

- 引用 W 类结论时，连带给出：profile 名、二进制 sha256、commit `cf08eee`、以及本节 §0 的证据边界。
- **不得**把 `.scratch/extra-src/dnsmasq` 或任何本地克隆当作证据来源；历史记录中若出现该路径，应改为引用本 harness 的复现命令与哈希。
- **不得**把 `/tmp` 下的临时脚本当作可引用资产；需要保留的探测逻辑请提交到本目录。
