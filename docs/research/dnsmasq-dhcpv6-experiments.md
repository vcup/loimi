# dnsmasq DHCPv6 RFC 5970 option 59/60/61/62 实测记录

> **迁移说明。** 本文件由 `.scratch/dhcpv6-experiment/RECORD.md` 迁入 `docs/research/`，
> 迁移只改**证据锚定与路径**：结论、限定与两处"初版错误"更正一律保留原文。
> 被测二进制的构建方式由"把只读 checkout 复制成可变副本再编译"改为
> [`harness/dnsmasq/build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>)
> 的**树外构建**（`--profile minimal`），产物仍在 `/tmp` 下的可丢弃目录，
> 脚本迁入 [`harness/dnsmasq/cases/dhcpv6/`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6>)。
> 迁移后复跑得到的哈希与迁移前一致（`minimal` =
> `49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49`，497904 字节）。
> 证据边界见 [`harness/dnsmasq/README.md`](</home/vcup/projects/loimi/harness/dnsmasq/README.md>)。

状态：本轮实验事实记录。测量日期 2026-11-25 UTC。所有结论仅来自本目录脚本的**实际报文**；
`dnsmasq --test` 的结果一律标注为“语法检查”，不作为报文证据。

这不是 Loimi 的实现或验收结论，只是对参考实现 dnsmasq 的行为测量。

## 1. 环境与依赖

| 项 | 值 |
| --- | --- |
| 容器 | Arch Linux rolling，内核 7.3.5-arch1-1（host kernel），12 CPU，uid 0 |
| 有效 capability（默认 netns） | `cap_chown,cap_dac_override,cap_fowner,cap_fsetid,cap_kill,cap_setgid,cap_setuid,cap_setpcap,cap_net_bind_service,cap_sys_chroot,cap_setfcap` |
| **默认 netns 缺少** | `CAP_NET_ADMIN`、`CAP_NET_RAW`、`CAP_SYS_ADMIN`；`bpf()` 亦不可用 |
| 默认 netns | 无法 `ip link add`（`RTNETLINK: Operation not permitted`）；`AF_PACKET` 返回 `EPERM` |
| 隔离手段 | `unshare -Urn --map-root-user`（user+net namespace） |
| **userns 内 capability** | `CapEff=0x000001ffffffffff`，含 `CAP_NET_ADMIN`、**`CAP_NET_RAW`**、`CAP_SYS_ADMIN`、`cap_bpf`（`CapBnd` 相同） |
| 抓包 | **可用**（userns 内）：`AF_PACKET` + `SOCK_RAW` 创建成功，`ETH_P_ALL` 实际收到帧 |
| BPF map | 仍 `EPERM`（userns 内 `bpf(BPF_MAP_CREATE)` 失败），故未做 XDP/TC-BPF |

**修正（抓包）**：本记录初版写“抓包不可用、`AF_PACKET` 返回 `EPERM`”，错误。
该结论来自**默认 netns** 的测试，不能外推到 userns。userns 内 `CAP_NET_RAW` 可用，抓包可做；
初版的问题其实是脚本把协议参数写成 `0` 而非 `socket.htons(ETH_P_ALL=3)`，导致静默收不到帧。
正确写法（实测收到帧）：
```python
s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(3))  # 0 会收不到
s.bind(('v0', 0)); s.settimeout(2)
d, a = s.recvfrom(65535)
```
`tcpdump` 确实未安装，但这不影响用 Python 抓帧。

工具均已在容器内，**未安装任何软件**：`gcc`、`make`、`python3`(3.14)、`ip`、`unshare`、`nsenter`。
Python 仅用标准库（无 scapy、无 pip 包）。

### /tmp 依赖（全部可丢弃、可重建）

| 路径 | 用途 | 重建方式 |
| --- | --- | --- |
| `/home/vcup/projects/dnsmasq` | **只读**源码 checkout，`cf08eeee12b0f76a1259736c7795bfae82e08d2c` | 参考项目，不修改；树外构建的源码 |
| `/tmp/dmsq-build-min/dnsmasq` | 被测二进制（`build-dnsmasq.sh --profile minimal` 的产物，`${DMSQ_BUILD_MIN}` 可覆盖） | [`00-setup-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6/00-setup-dnsmasq.sh>) |
| `${OUT}/work/` | 运行期 conf / leases / dnsmasq 日志（`OUT` 默认 `/tmp/loimi-dnsmasq-cases/<UTC 时间戳>-v6-*`） | 各脚本自动生成 |

产物目录是 **tmpfs**：容器重建会清空，因此每次运行前需重跑 `00-setup-dnsmasq.sh`。
已验证：删除上述产物目录后，四个脚本按序完整复现下列结果。

### 本实验二进制与 DHCPv4 实验二进制不同

| 二进制 | sha256 | 说明 |
| --- | --- | --- |
| 本实验（DHCPv6） | `49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49` | `COPTS='-DHAVE_DHCP -DHAVE_TFTP -DHAVE_DHCP6'` |
| DHCPv4 实验 | `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` | 同一份源码，额外 `-DNO_ID` |

**两者是不同构建，哈希不同，不能互相替代。** 已实测确认差异来源仅为一个编译宏：
用本实验的 `COPTS` 再加 `-DNO_ID` 重新编译，得到 `123ea6d6…`，与 DHCPv4 实验二进制**逐字节相同**；
去掉 `-DNO_ID` 即为本实验的 `49008f26…`。差异体现在 `--version` 的 feature 串：
DHCPv4 实验含 `no-ID`，本实验不含。

因此引用任何实测结论时必须同时注明所用二进制哈希；本记录 §4 的全部报文结论来自
`49008f26…`。两个构建的 DHCPv6 相关代码路径相同（`-DNO_ID` 只影响 DNS 的 `*.bind`/CHAOS 处理），
但本实验**没有**对 `123ea6d6…` 单独复跑 DHCPv6 用例，故不声称两构建行为一致。

> **迁移注记（措辞校准）。** 两者不是"两套功能配置"，而是**同一套 COPTS 去掉
> `-DNO_ID`**：`-DNO_ID` 取消 CHAOS TXT 记录与 `*.bind` 统计相关的 `#ifndef NO_ID` 段
> （`src/cache.c`、`src/rfc1035.c`、`src/option.c`），因此二进制内容与 `--version`
> 的 feature 串（`no-ID`）都变，但 DHCP/DHCPv6 代码路径不变。说"不同构建、哈希不同、
> 不能互相替代引用"是正确的；把它读成"另一套 DHCPv6 功能配置"则是错的。
> 迁移后两者分别由 `build-dnsmasq.sh --profile dhcpv4pxe` 与 `--profile minimal`
> 一键复现，哈希与迁移前一致。
>
> `build-dnsmasq.sh` 另有 `--profile full`（`dhcpv4pxe` 的 COPTS 再加 `HAVE_DNSSEC` +
> `HAVE_CONNTRACK`），实测 `b8a3032fe38f15043708fa45941614ecf68d78c5c656a60db28db4d1edf34505`，
> 551920 字节。**它的可复现性弱于前两者**：产物链接宿主 `nettle`/`hogweed`/`gmp`/
> `libnetfilter_conntrack`，这些库的版本变化会改变哈希。本记录与 DHCPv4 记录的全部报文
> 结论都不来自该 profile，引用它时必须连宿主库版本一起写。

构建可复现性：同一条 `make` 命令在干净源码上重复执行两次，产物哈希相同（`49008f26…`），
即本实验内部构建是确定性的。

## 2. 完整命令

```sh
cd harness/dnsmasq/cases/dhcpv6

# 1) 从只读挂载树外构建 dnsmasq 到 /tmp（约 2-3 秒），打印并校验 sha256
sh ./00-setup-dnsmasq.sh

# 2) ORO 判别矩阵（脚本自己进 userns，无需手写 unshare 前缀）
sh ./10-oro-matrix.sh

# 3) 选项字节级编码
sh ./20-encoding.sh

# 4) 长度校验缺失（负面结果）
sh ./30-length-pass-through.sh
```

四个脚本都接受 `DM=/path/to/dnsmasq` 与 `OUT=/path/to/out` 覆盖默认值；
`10/20/30` 的默认被测二进制是 `build-dnsmasq.sh --profile minimal` 的产物。

编译产物版本串（实测）：
```
Dnsmasq version 2.93test4-11-gcf08eee
Compile time options: IPv6 GNU-getopt no-DBus no-UBus no-i18n no-IDN DHCP
  DHCPv6 no-Lua TFTP no-conntrack ipset no-nftset auth no-DNSSEC
  loop-detect inotify dumpfile
```

## 3. 拓扑与前提（实测必需）

两个 network namespace 用 veth 对接。客户端在子 namespace，服务端在外层：

```
ip link add v0 type veth peer name v1
unshare -n sleep 240 &            # 子 namespace
ip link set v1 netns $!
ip -6 addr add 2001:db8:1::1/64 dev v0 nodad
nsenter -t $! -n ip -6 addr add 2001:db8:1::2/64 dev v1 nodad
nsenter -t $! -n ip -6 route add ff02::/16 dev v1     # 必需
```

**两个坑（均实测）**：
1. 不加 `ff02::/16` 路由，客户端组播发送直接 `ENETUNREACH`，表现为“服务器无响应”而非配置错误。
2. 目标必须是组播 `ff02::1:2:547`。早先向单播 `2001:db8:1::1` 发送 4 种报文全部超时，dnsmasq 日志无任何记录，
   说明 `bind-dynamic` 绑定接口的 socket 只接收组播/正确接口入向包。单播不通**不代表**服务未运行。

服务器配置（stateless，因此不发地址、只发 options）见 `10-oro-matrix.sh` 内 `m.conf`。
其中 `ra-stateless` 让 DHCPv6 只提供选项；`IA_NA` 地址分配未测。

## 4. 实测结果

### 4.1 ORO 判别矩阵

| 用例 | 客户端入参 | 服务器实际回包 |
| --- | --- | --- |
| A | `INFO-REQUEST` ORO=[59,60,61,62] | 59,60,61,62 **全部出现**；另仅 32。**无 opt 23** |
| B | ORO=[23] | 23,32；**59/60/61/62 全部缺席** |
| C | ORO **缺席** | 59,60,61,62 **全部出现**（另 23,32） |
| D | ORO=[61,62] | 61,62 出现；59/60 缺席 |
| E | `SOLICIT` ORO=[59] | msgtype 2 (ADVERTISE)；opt 13 `no addresses available`；**59 出现**，60/61/62 缺席 |

结论：59–62 是按 ORO 逐项筛选的（B/D 证明）。**但 ORO 完全缺席时 dnsmasq 视为“无筛选”，发全部已配置选项**（C）——
所以“无 ORO” ≠ “未请求任何选项”，差分测试必须把 缺席/空/有值 三种状态分开。

**修正（A 案）**：本记录初版把 A 写成“另 23,32”，错误。独立重跑并在链路层抓帧复核，
A 案回包选项序列为 `[1, 2, 62, 61, 60, 59, 32]`，**不含 opt 23**；只有 B/C 才带 23。
即 23 也是按 ORO 筛选的，A 案未请求 23，故不发。初版可能是把 B/C 的观察混入 A 案。

帧级证据（`AF_PACKET`/`ETH_P_ALL`，见 §1 修正）：
```
=== CAPTURED REPLY (frame level) sport=547 dport=546 len=108 ===
  option codes in wire order: [1, 2, 62, 61, 60, 59, 32]
  23 in codes: False
```
socket 级 `recvfrom` 同一次交互给出相同序列 `[1, 2, 62, 61, 60, 59, 32]`，两者一致。

### 4.2 字节级编码

```
opt 59 bootfile-url   hex=68 74 74 70 ...          option-len=28, 纯 ASCII URI，无内层长度前缀
opt 60 bootfile-param hex=00 05 "alpha" 00 08 "beta two"   option-len=17
opt 61 client-arch    hex=00 07 00 00              option-len=4  （2 个 16-bit 架构值）
opt 62 NII            hex=00 01 01 08 ...          option-len=22
```

选项 60 的**内层**结构由 dnsmasq 依据 `OT_CSTRING` 生成，符合 RFC 5970 §3.2：
每个字符串前加 **16-bit（2 字节）** `param-len`，字符串本身不以 NUL 结尾；
`option-len` 计全部 `param-len` + 参数字节，不含自身的 option-code/option-len 4 字节头。

实测字节 `00 05 "alpha" 00 08 "beta two"` = (2+5) + (2+8) = 17，与 `option-len=17` 吻合。
因此是结构化编码，不是把 hex 原样透传。

### 4.3 选项 61 是架构类型**列表**（RFC 5970 §3.3）

RFC 5970 §3.3 原文：`option-len` "MUST be an even number greater than zero"，
`architecture-types` 是"a list of one or more architecture types"，每个为 16-bit 值，按优先级降序。

因此**不能**声称选项 61 必须恰好 2 字节。实测配置 `option6:61,00:07:00:00` 被接受，
回包 `hex=00 07 00 00, option-len=4`——即合法的双架构列表。
dnsmasq 不对该列表做任何语义处理（不排序、不按架构选 bootfile），只是原样承载。

> 更正：本轮早先的中间结论“选项 61 需要恰好 2 字节”是错的，已按 RFC 5970 §3.3 原文修正。
> 当时的负面结果实际反映的是**配置值语法**限制（见 4.4），不是长度限制。

### 4.4 配置值语法的实际限制

`option6:61,<value>` 的 `<value>` 用冒号分隔的十六进制，dnsmasq 会尝试按 IPv6 地址解析：

| 写法 | 语法检查结果 |
| --- | --- |
| `option6:61,00` / `00:07` / `00:07:00:00` / `0007` / `0x0007` | `syntax check OK` |
| `option6:61,00:07,00:00`（逗号再分隔） | `bad IPv6 address`，**被拒** |

即多架构列表必须写成连续冒号形式（`00:07:00:00`），不能用逗号追加。
这是配置语法约束，与 RFC 的 option-len 规则是两件事。

### 4.5 无长度校验（负面结果）

RFC 5970 §3.4 规定选项 62 的 `option-len` 恰为 3；§3.3 规定选项 61 为偶数且 > 0。
实测配置 `option6:61,00`（1 字节）与 `option6:62,01`（1 字节），dnsmasq **配置接受、回包原样发出**：

```
opt 62: option-len=1 hex=01   (RFC5970 3.4: 应为 3)
opt 61: option-len=1 hex=00   (RFC5970 3.3: 应为偶数且 >0)
```

说明畸形 boot option 会直达客户端，服务器侧不拦截。

### 4.6 静态核对（源码，非报文）

- `src/dhcp-common.c` 的 `opttab6[]`（DHCPv6 表）只有 59 `bootfile-url`、60 `bootfile-param` 的**名称别名**；
  61/62 没有别名，只能用数字 `option6:61` / `option6:62`。
- `src/dhcp6-protocol.h` 无 `OPTION6_CLIENT_ARCH` / NII 常量。
  与“可用通用 `option6:` 拼出、但无专门实现”一致。

## 5. 限制（本实验未证明的事）

1. **不是规范符合性验收。** 只证明字节被承载；dnsmasq 不解释架构值、不按架构选择 bootfile、
   不做 RFC 5970 的排序/回显要求。59/60/61/62 均为不透明透传。
2. **仅 stateless。** 用 `ra-stateless`；有状态 `IA_NA` 地址分配与 boot option 的交互未测。
3. **无真实客户端。** 所有报文由 Python 手工构造，未由 `dhcp6c`/`NetworkManager`/UEFI 固件消费，
   客户端侧接受度未知。
4. **无 relay。** `RELAY-FORW`/`RELAY-REPL`、option 18/37 未测。
5. **链路层抓包已可用但仅用于核对 A 案。** userns 内 `CAP_NET_RAW` 可用（见 §1 修正），
   已用 `AF_PACKET`/`ETH_P_ALL` 对 A 案回复抓帧并与 socket 结果交叉验证；
   其余用例（B/C/D/E）仍只有 socket 级与 dnsmasq 日志证据。`tcpdump` 未安装。
6. **未测竞态/时序。** 未验证重传、`Rapid Commit`(14)、多服务器竞争、租约续期。
7. `--test` 只做语法检查，本文所有报文结论均来自实收应答，不用 `--test` 替代。

## 6. 复现性验证

> 迁移后复跑（`./10-oro-matrix.sh`）：A–E 五个用例的回包与 §4.1 逐项一致
> （A 案选项序列 `[1, 2, 62, 61, 60, 59, 32]`、**无 opt 23**；B 案仅 23/32；
> C 案四个选项全出；D 案仅 61/62；E 案 ADVERTISE + opt 13 + 59）。

清空被测二进制与各用例的 `${OUT}` 目录后按第 2 节顺序执行，四步全部成功，
输出与本文第 4 节逐项一致（server-id 随机，其余字节一致）。
