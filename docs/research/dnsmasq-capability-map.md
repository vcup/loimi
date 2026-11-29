# dnsmasq 能力版图核查（含 DHCP / PXE / iPXE 与 TFTP 启动）

研究日期：2026-11-25 UTC；**报文实测补充修订于同日 03:00–03:50 UTC**，同日更晚批次（约 09:00–11:00 UTC）另补 TFTP 交付、DNS 角色、DHCPv4 relay/split-relay、RA 与有状态 DHCPv6 五组报文实验，各自成篇（[TFTP](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)、[DHCPv6/RA/DNS](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)、[relay/租约/脚本](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)），本篇 §2.1/§2.5/§2.6 的"本节无 W"旧说法已按那三篇改写。范围：只读 checkout `/home/vcup/projects/dnsmasq`、Loimi 既有设计/需求文档、仓库内 [`harness/dnsmasq/`](</home/vcup/projects/loimi/harness/dnsmasq>) 的隔离实验资产（`cases/` 下的场景脚本与 `build-dnsmasq.sh` 的树外构建产物）；外部规范只取一手 RFC/IANA 原文与第一方项目文档（iPXE）。

**本文现在有两层证据。** 第一层仍是**源码与规范的静态研究**（S/M）。第二层是**隔离 user+net namespace 中的真实报文实测**（W，定义见 §0）：作者**实际运行**了记录中的脚本（脚本现已全部迁入 [`harness/dnsmasq/cases/`](</home/vcup/projects/loimi/harness/dnsmasq/cases>)，被测二进制由 [`build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>) 从只读挂载的源码树做树外构建），并补跑了若干针对性探针，报文结论都给出构建哈希、脚本路径与实测次数。两层都不能越界使用：

- **实测（W）不是 RFC 合规结论。** 它只说明"这一份构建、这一组合成报文、这台内核上观察到了什么"。示例：观察到 59–62 被原样承载，**不能**推出 dnsmasq 满足 RFC 5970；观察到畸形长度被透传，**不能**推出它对所有客户端都安全或危险。§3.4 与 §3.6 各有"限定/仍为 U"小节，§3.7 是本次运行的完整账，§6 是仍未做的项——**引用任何 W 结论时请连带 §0 的环境表和对应限定一起引用**。
- **实测（W）也不是 Loimi 功能证据。** Loimi 当前无程序实现（无源码、无提交），本文任何报文都只描述 dnsmasq。
- **未做的仍然是 U。** 就**本篇 §3 记录的那一批运行**而言，TFTP 传输、DNS 查询路径、DNSSEC、租约文件格式、relay、RA/SLAAC、真实 PXE/EFI 固件行为、arch 0/1/2/6/7 之外的其他架构与厂商串拼写，**都没有**运行。同日后续批次另行补跑了其中五项（TFTP 交付、DNS 角色、DHCPv4 relay/split-relay、RA、DHCPv6 有状态与租约持久化），结论分别记在 [TFTP 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)、[DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)、[relay/租约/脚本实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)；本节 W 的口径以那三篇各自的 §0/§1 为准，且**只到合成报文**。DNSSEC 与真实固件仍为 U。不要从邻近实验外推。

与[DHCP / PXE / iPXE 集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md>)互补：那篇给 Landscape/dae 的对照与冲突候选，本文给 dnsmasq 自身的可追溯能力索引，网络启动部分最深。

## 0. 固定参考版本与本文证据分级

**S。**dnsmasq checkout 元数据来自容器内 `git rev-parse HEAD`、`git log -1 --format='%cI %s'`、`git status --short`：

| 项 | 值 |
| --- | --- |
| HEAD | `cf08eeee12b0f76a1259736c7795bfae82e08d2c` |
| 提交时间 | `2026-03-15T16:03:29Z` |
| 提交标题 | `Complete 32a54fc8a5b7fee715b963f6e5b28f41289e6a4f` |
| origin | `https://github.com/imp/dnsmasq.git` |
| 工作树 | `git status --short` 空（0 行） |
| `git describe` | `v2.93test4-11-gcf08eee` |
| `VERSION` | 内容为 `$Format:%d$` 占位符，**不能当版本号引用**；`man/dnsmasq.8` 头部日期为 `2025-02-05`（[man](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1>)） |

因此本文一律用 commit 引用，不写"dnsmasq 2.9x 支持…"。默认编译开关见 `src/config.h`：默认打开 `HAVE_DHCP`、`HAVE_DHCP6`、`HAVE_TFTP`、`HAVE_SCRIPT`、`HAVE_AUTH`、`HAVE_IPSET`、`HAVE_LOOP`、`HAVE_DUMPFILE`；默认**关闭** `HAVE_DBUS`、`HAVE_IDN`、`HAVE_LIBIDN2`、`HAVE_CONNTRACK`、`HAVE_DNSSEC`、`HAVE_NFTSET`（[config.h:185-207](</home/vcup/projects/dnsmasq/src/config.h#L185-L207>)）。**这是源码默认值，不等于用户发行版包的实际编译配置**；发行版是否开 DNSSEC/nftset/dbus 仍未知。

标记含义：**S**=已读该 commit 源码并逐条定位；**M**=仅 man page/CHANGELOG 文字声明，未追到实现；**P**=Loimi [已确认要求](</home/vcup/projects/loimi/docs/requirements.md#L24-L40>)列出的计划需求，尚无对应源码核查；**U**=未核查，明确待办（见 §6）；**W**=在本 commit 的隔离构建上**实收了报文**（wire）。S 只表示"我读了这段代码"，**不表示已在真实内核/客户端上跑通**；W 只表示"在这一份构建与这套合成报文上观察到了"，**不表示规范合规、也不表示任何真实固件会如此行为**。

**W 的构建与运行环境（引用任何报文结论时须一并给出）：**

| 项 | 值 |
| --- | --- |
| 源码 | 同一 checkout `cf08eee`（`/home/vcup/projects/dnsmasq`，`git status --short` 为空，本轮复核仍未改动） |
| DHCPv4/PXE 构建 | `build-dnsmasq.sh --profile dhcpv4pxe`（树外构建，源码只读），产物 `/tmp/dmsq-build/dnsmasq`，sha256 `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca`，497696 字节，`2.93test4-11-gcf08eee`，含 `no-ID` |
| DHCPv6 构建 | `build-dnsmasq.sh --profile minimal`（同一只读源码、树外构建），产物 `/tmp/dmsq-build-min/dnsmasq`，sha256 `49008f26e0e169f9e483347303fab635cbfc220d903cf6ae4e29c777327c0b49`，497904 字节，**不含** `no-ID`。**名字不表示隔离**：COPTS `-DHAVE_DHCP -DHAVE_TFTP -DHAVE_DHCP6`，`--version` 实收仍是 `DHCP DHCPv6 TFTP`——**`minimal` 仍编入 DHCPv4、DHCPv6 与 TFTP**，不是「DHCPv6 专用构建」，也不是功能隔离子集 |
| 两个构建的关系 | 已复核：二者**不是两套功能配置**，而是同一套 COPTS 上 `-DNO_ID` 的有无（`minimal` 因此仍编入 v4/TFTP，只用于「无 `NO_ID` 的差分」）——用 `dhcpv4pxe` 的 COPTS 去掉 `-DNO_ID` 即得 `49008f26…`，加上即得 `123ea6d6…`。`-DNO_ID` 只取消 CHAOS TXT 与 `*.bind` 统计相关的 `#ifndef NO_ID` 段（`src/cache.c`、`src/rfc1035.c`、`src/option.c`），DHCP/DHCPv6 代码路径相同；但二进制哈希与 `--version` 的 feature 串（`no-ID`）不同，**仍不能互相替代引用**（详见 [DHCPv6 实验记录 §1](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcpv6-experiments.md#L56-L76>)） |
| 构建来源变更 | 本表的构建来源已改为**只读挂载的树外构建**（`build-dnsmasq.sh`），不再是本地克隆副本；两处哈希与迁移前逐字节一致，记录见 [DHCPv4/PXE 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md>) 与 [DHCPv6 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcpv6-experiments.md>) |
| 两个构建都**没有** | `HAVE_DNSSEC`、`HAVE_NFTSET`、`HAVE_DBUS`、`HAVE_CONNTRACK`、`HAVE_IDN`（`--version` 实测）。因此任何以它们为据的结果都不涉及 DNSSEC/nftset/dbus/conntrack |
| profile 名的使用纪律 | `minimal` 仅用于「无 `NO_ID` 的差分」；**任何 v6 相关结论必须绑定具体用例与具体可观察行为**（哪个用例文件和用例名、什么配置、什么报文、哪条断言），**不得把 profile 名当隔离依据**，也不得由「某 v6 用例跑在 `minimal` 上」推出「v6 分支已与 v4 隔离验证」 |
| 运行环境 | 容器内默认 netns **无** `CAP_NET_ADMIN`/`CAP_NET_RAW`（`AF_PACKET` 返回 `EPERM`、`ip link add` 被拒）；实验一律在 `unshare -Urn --map-root-user` 内跑，userns 内实测 `CapEff=0x000001ffffffffff`、`CapBnd` 相同（含 `CAP_NET_ADMIN`/`CAP_NET_RAW`/`CAP_SYS_ADMIN`）。`bpf()` map-create 仍 `EPERM`，故未做任何 XDP/TC-BPF |
| 抓包 | userns 内 `AF_PACKET`+`SOCK_RAW`+`htons(ETH_P_ALL)` 可用（实测收到帧）；`tcpdump` **未安装**。协议参数写成 `0` 会静默收不到帧（RECORD §1 已更正该坑） |
| 守护进程模式 | 必须以 `-d` 运行：userns 的 `/proc/self/setgroups` 为 `deny`，`setgroups()` → `EPERM`，正常降权路径报 `failed to change group-id to nobody` 并退出（本轮复现，exit=5）。**这是 harness 约束，不是 dnsmasq 缺陷** |
| 多 netns | `ip netns add` 失败（`mount --make-shared /var/run/netns: Operation not permitted`），但普通 `unshare -n` 子 ns 可用（本轮实测建立了子 ns + veth + 子 ns 内地址）。**§3.8 的 4011 交换就用了子 ns** |

**运行了哪些、没运行哪些（本篇 §3 这一批）：** 运行并复现了 [DHCPv4/PXE 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md>) §5.1/§5.2/§5.3/§5.4/§5.5/§8 对应的脚本（`harness/dnsmasq/cases/matrix*.sh`、`probe-timing.sh`、`pxemode-encap-experiment.py`）与 [DHCPv6 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcpv6-experiments.md>) 的四个脚本（`harness/dnsmasq/cases/dhcpv6/`），另补跑了 option 61 列表语义、option 93 多值、4011 二次交换、ORO 缺席/空/有值三态、`no-ping` 时延对照等探针。**这一批没有**运行：TFTP 传输、DNS/DNSSEC、relay、RA/SLAAC、有状态 `IA_NA`、真实固件启动、443/53 之外的任何监听面。TFTP、DNS、DHCPv4 relay、RA、有状态 DHCPv6 五项由同日后续批次另行补跑并各自成篇（[TFTP 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)、[DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)、[relay/租约/脚本实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)），本篇 §2.1/§2.5/§2.6 的三处状态说明已据此改写，引用时按那三篇的边界。不要把 §3 之外的表格当成实测。

## 1. 一句话结论

**S + W。**dnsmasq 是一个多角色单进程程序：DNS 转发器/缓存/（可选）DNSSEC 校验器/（可选）权威服务器，DHCPv4 服务器，DHCPv6 服务器，IPv6 RA 发送者，PXE 与 ProxyDHCP（**独立 UDP/4011 监听**），只读 TFTP 服务器，DHCPv4/v6 relay，外加事件脚本、指标与几套宿主总线。核心网络启动结论：**PXE 不是"再多一个 option 字段"，它由 `enable_pxe` 开关、独立的 4011 socket、`CONTEXT_PROXY` 上下文标志和一组封装在 option 43 里的 PXE 子选项共同构成**；只配 `--dhcp-boot` 远不足以宣称 PXE 覆盖（见 §3.1）。

**本轮实测对这一句的增补与限定：** 4011 socket 确实只在 `enable_pxe` 置位时创建（实测：仅配 `dhcp-option-pxe` 时 `ss -ulnp` 只有 67；加 `pxe-service` 后出现 67+4011）；4011 上的 PXE Boot Item 交换在本 harness 里**可以完成**（实测收到 DHCPACK + `file=undionly.kpxe` + option 43 子选项 71），但前提比"客户端会发到 4011"更多，见 §3.8。这不改变"只配 `dhcp-boot` ≠ PXE"的结论，只是把 4011 从"静态可推断"变成"合成报文可完成、真实固件仍未知"。

## 2. 能力索引总表（逐域，可追溯）

### 2.1 DNS 服务

**本节以 S/M（静态阅读）为主；同日后续批次已补跑 DNS 角色，取得 W。**先说标记口径：下表"状态"列的 S/M 仍只表示源码或 man 页的阅读级别，**不因本节实测升级**；报文结论记在[DHCPv6/RA/DNS 角色实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §5 与其 §1.1 构建表，构建 sha256 `123ea6d6…c60cca`（`dhcpv4pxe`），用例 [`harness/dnsmasq/cases/dns-role.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/dns-role.py>)：**17 用例 81 断言，同一构建连跑 3 轮全绿**。**W 覆盖的范围（只到这些）：** UDP 与 TCP 查询、TCP 转发走上游 TCP、缓存命中与 TTL 递减量、负答四条路（带 SOA 默认缓存且寿命取 SOA MINIMUM、无 SOA 不缓存、`--neg-ttl`、`--no-negcache`）、stale（命中回原数据但 **TTL=0** + EDE 3）、`--local-ttl` 三档、`--localise-queries` 按目的地址子网裁剪、`--stop-dns-rebind`（**空答案 + EDE 15，不是 REFUSED**）与 `rebind-domain-ok` 例外、权威正向区应答（AA=1）与 AXFR 准入（未配 `auth-peer` 时拒绝，但拒绝后**落回普通转发、请求被泄漏给上游**）、0x20 编码、EDNS `add-mac`(65001)/`add-subnet`(ECS 8) 的上游可见改写、`--dns-forward-max` 满表 REFUSED。这些覆盖的是**一条合成查询链加一个文件内可插桩的 fixture 上游**，不是真实客户端，也不是真实上游网络；原"DHCP 实验一律 `port=0`"只对那批 DHCP 用例成立，本节 W 另起了 DNS 监听面。**仍为 U（本轮没测，不要从邻近条目外推）：** DNSSEC 全部路径（实验构建不含 `HAVE_DNSSEC`，`full` 构建可构建但未在其上跑用例）、`--max-tcp-connections` 真满槽（harness 必须 `-d`，该路径不可达）、`--auth-zone` 的子网与反向区自动生成、`ra-names` 的 DNS 侧效果、EDNS Cookie/NSID/Padding 与 `--add-cpe-id`/`--umbrella`、IPv6 listener 上的 `--localise-queries`、DNS over TCP 的大答与分帧、`--dns-forward-max` 的确定性恢复时刻。§2.7 提到的 `--test` 仍只到配置语法层，不因本节 W 变成运行证据。

| 能力 | 源码入口 | 状态 | Loimi 归属与要点 |
| --- | --- | --- | --- |
| 查询接收（UDP/TCP 53 同一 listener） | `receive_query()` [forward.c:1568](</home/vcup/projects/dnsmasq/src/forward.c#L1568>)；socket 建立 [network.c:1096-1097](</home/vcup/projects/dnsmasq/src/network.c#L1096-L1097>) | S | DNS module。UDP 与 TCP 是两个 socket、同一配置面；不能只实现 UDP |
| TCP 查询 | `tcp_request()` [forward.c:2351](</home/vcup/projects/dnsmasq/src/forward.c#L2351>)，每连接 fork 子进程（`max_procs`/`tcp_pids`）[dnsmasq.c:433-436](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L433-L436>) | S | 进程模型是参考实现细节；Loimi 需要保留"并发上限 + 单连接失败不影响其他连接"的可观察语义 |
| 正向转发与上游选择 | `forward_query()` [forward.c:166](</home/vcup/projects/dnsmasq/src/forward.c#L166>)；`--server=/domain/…`、`--rev-server`、`--local`、`--address` 的 man 说明在 [man:497-606](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L497-L606>) | S | DNS 视图/规则。按域选择上游是**视图语义**，不能直接搬成 Loimi 配置面（requirements 已要求转换，见 [requirements:26](</home/vcup/projects/loimi/docs/requirements.md#L26>)） |
| 应答处理/重绑定与过滤 | `process_reply()` [forward.c:696](</home/vcup/projects/dnsmasq/src/forward.c#L696>)；`OPT_NO_REBIND` 判定 [forward.c:1415](</home/vcup/projects/dnsmasq/src/forward.c#L1415>) | S | 网络拒绝与 DNS 拒绝是不同层；`--stop-dns-rebind`/`--rebind-domain-ok` 属 DNS 策略面 |
| 缓存插入/回收/持久化视图 | `cache_insert()` [cache.c:661](</home/vcup/projects/dnsmasq/src/cache.c#L661>)、`cache_start_insert()` [cache.c:646](</home/vcup/projects/dnsmasq/src/cache.c#L646>)、`cache_reload()` [cache.c:1538](</home/vcup/projects/dnsmasq/src/cache.c#L1538>) | S | 归 DNS module；缓存与路由投影分离（见[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>) D-DNS-03 行） |
| 权威应答 / AXFR | `answer_auth()` [auth.c:99](</home/vcup/projects/dnsmasq/src/auth.c#L99>)；AXFR 分支 [auth.c:439](</home/vcup/projects/dnsmasq/src/auth.c#L439>)，"未配 sec-servers/peers 则拒绝 AXFR" [auth.c:455](</home/vcup/projects/dnsmasq/src/auth.c#L455>) | S | 这是**权威服务器**角色，与网关的转发角色是两件事；`--auth-zone`/`--auth-server`/`--auth-soa` 见 man [2554-2728](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2554-L2728>)。Loimi 是否承诺权威角色 **P/U**：requirements 只写"与 Landscape、dae 的 DNS 能力逐项对账"，未点名权威服务 |
| DNSSEC 校验 | `dnssec_validate_reply()` [dnssec.c:1974](</home/vcup/projects/dnsmasq/src/dnssec.c#L1974>)、`dnssec_validate_by_ds()` [dnssec.c:716](</home/vcup/projects/dnsmasq/src/dnssec.c#L716>)、NSEC3 [dnssec.c:1554](</home/vcup/projects/dnsmasq/src/dnssec.c#L1554>) | S（代码存在）/ 编译默认**关闭** | man 说明需 `HAVE_DNSSEC` 且上游须支持 DNSSEC（[man:885-900](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L885-L900>)）。Loimi：**P**（需与 dae/landscape 对账），当前无验收向量 |
| 本地名 / hosts / ethers 导入 | `--addn-hosts`、`--hostsdir`、`--host-record`、`cache_add_dhcp_entry()` [cache.c:1748](</home/vcup/projects/dnsmasq/src/cache.c#L1748>) | S | 与 L-DNS-03（LAN hostname/mDNS）重叠，须显式取舍 |
| 特殊查询处理 | `--bogus-priv`、`--bogus-nxdomain`、`--filter-A/--filter-AAAA/--filter-rr`、`--localise-queries` | M（man 声明） | `ipv4only.arpa.` 一类规范回归另有[专项研究](</home/vcup/projects/loimi/docs/research/ipv4only-arpa.md>)；不得用 dnsmasq 的特殊用例替代规范核对 |
| 客户端侧 EDNS 注入/剥离 | `edns0.c`：MAC 添加/替换/剥离 [edns0.c:273-330](</home/vcup/projects/dnsmasq/src/edns0.c#L273-L330>)，ECS 添加/替换/剥离 [edns0.c:410-430](</home/vcup/projects/dnsmasq/src/edns0.c#L410-L430>)，`--umbrella` [edns0.c:536-570](</home/vcup/projects/dnsmasq/src/edns0.c#L536-L570>) | S | **这一族会改写上游可见的客户端元数据**（MAC、子网），属于隐私/信任边界决策，不是普通 option；Loimi 需单独策略与审计 |
| 0x20 编码 / 环检测 | `--do-0x20-encode` [forward.c:391](</home/vcup/projects/dnsmasq/src/forward.c#L391>)；`loop_send_probes()` [loop.c:22](</home/vcup/projects/dnsmasq/src/loop.c#L22>) | S | 可作为反投毒/环检测参考；**U**：是否需 Loimi 承诺 |
| DoH/DoT/HTTP 服务端 | 全树检索 `dns-over-https`、`DoH`、`libcurl`、80/443 监听：**无命中**；监听面只有 UDP/TCP 53 与 TFTP fd（[network.c:1096-1115](</home/vcup/projects/dnsmasq/src/network.c#L1096-L1115>)） | S（阴性结果） | dnsmasq **不提供**加密 DNS 监听。加密传输是 dae 侧能力（见[基线](</home/vcup/projects/loimi/docs/research/local-network-baseline.md>)），不得混算 |

### 2.2 DHCPv4（地址服务）

| 能力 | 源码入口 | 状态 | 要点 |
| --- | --- | --- | --- |
| 报文入口/接口与广播处理 | `dhcp_packet()` [dhcp.c:130](</home/vcup/projects/dnsmasq/src/dhcp.c#L130>)；回复目标选择（relay / ciaddr / 广播 / 注入 ARP 后单播）[dhcp.c:390-470](</home/vcup/projects/dnsmasq/src/dhcp.c#L390-L470>) | S（+ **W** 仅覆盖广播/单播二选一的一个侧面：4011 分支的 `dest` 端口规则见 §3.8） | 未配置客户端用"填 ARP 表后单播 yiaddr"的策略，属于可观察差异 |
| 主应答状态机 | `dhcp_reply()` [rfc2131.c:75](</home/vcup/projects/dnsmasq/src/rfc2131.c#L75>) | S | DISCOVER/REQUEST/INFORM/DECLINE/RELEASE/LEASEQUERY 分支都在此 |
| 地址可用性与冲突探测 | `address_available()` [dhcp.c:687](</home/vcup/projects/dnsmasq/src/dhcp.c#L687>)、ICMP ping `do_icmp_ping()` [dhcp.c:769](</home/vcup/projects/dnsmasq/src/dhcp.c#L769>)、`--no-ping` | S + **W**（A/B：`no-ping` 时 DISCOVER→OFFER 0.000 s，默认 3.004 s；但未仪器化到具体分支，见 §3.10） | 冲突检测默认开（ping），"分配成功"与"地址确实空闲"是两个结果 |
| 租约存储与失效 | `lease_init()` [lease.c:166](</home/vcup/projects/dnsmasq/src/lease.c#L166>)、`lease_update_file()` [lease.c:278](</home/vcup/projects/dnsmasq/src/lease.c#L278>)、`lease_prune()` [lease.c:613](</home/vcup/projects/dnsmasq/src/lease.c#L613>)、`struct dhcp_lease` [dnsmasq.h:864-896](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L864-L896>) | S | 默认 lease 文件 `/var/lib/misc/dnsmasq.leases`（[config.h:211-219](</home/vcup/projects/dnsmasq/src/config.h#L211-L219>)）、默认租期 3600s `DEFLEASE`（[config.h:51](</home/vcup/projects/dnsmasq/src/config.h#L51>)） |
| 静态登记 / 按 host 覆盖 | `--dhcp-host`、`--dhcp-hostsfile`、`--dhcp-hostsdir`（inotify 自动重读）[option.c:5906-5940](</home/vcup/projects/dnsmasq/src/option.c#L5906-L5940>)、`--read-ethers` [dhcp.c:924](</home/vcup/projects/dnsmasq/src/dhcp.c#L924>) | S | 与 Landscape 的 `enrolled_devices` 语义需对账：Landscape 是"登记设备 + per-MAC option 覆盖"（见[集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L33>)） |
| option 发送：请求列表/强制/封装/仅PXE | `in_list()` [rfc2131.c:2245](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2245>)（**无 option 55 时发送全部**）、`do_options()` [rfc2131.c:2605](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2605>)、`handle_encap()` [rfc2131.c:2960](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2960>)、`do_encap_opts()` [rfc2131.c:2310](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2310>) | S + **W**（§3.6：16 用例分离了"55 请求外层"/"无 55"/"tag 命中"/"封装 vs 非封装"四种组合） | 三档语义必须分开：`--dhcp-option`（受 55 约束）、`--dhcp-option-force`（`DHOPT_FORCE`，无视 55）、`--dhcp-option-pxe`（`DHOPT_PXE_OPT`）；封装支持 `encap:<opt>` 与 `vi-encap:<enterprise>`（RFC 3925） |
| tag 体系（vendor/user/mac/relay/arch） | `--dhcp-vendorclass`/`--dhcp-userclass`/`--dhcp-mac`/`--dhcp-circuitid`/`--dhcp-remoteid`/`--dhcp-subscrid`/`--dhcp-match`/`--tag-if`；匹配实现 `match_netid()` [dhcp-common.c:224](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L224>)、`option_filter()` [dhcp-common.c:150](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L150>)、`run_tag_if()` [dhcp-common.c:112](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L112>) | S | user-class 的 RFC 3004 计数串会**就地清零计数位**再匹配（[rfc2131.c:490-505](</home/vcup/projects/dnsmasq/src/rfc2131.c#L490-L505>)），非 RFC 3004 客户端退化为子串匹配；这是兼容处理，不能当成新合同的匹配规则 |
| Rapid Commit（RFC 4039） | `--dhcp-rapid-commit`；实现分支 [rfc2131.c:1363](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1363>)、回写 [rfc2131.c:1746](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1746>) | S | man 明确只在"唯一 server 或各 server 都提交绑定"时启用（[man:1773-1777](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1773-L1777>)）——这是**跨 server 一致性前提**，不是性能开关 |
| Leasequery（RFC 4388） | `--leasequery`；LEASEQUERY 分支 [rfc2131.c:1070-1080](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1070-L1080>) | S | man 说明仅 DHCPv4、且会往租约文件写额外字段（agent-info/vendorclass）（[man:1443-1453](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1443-L1453>)）。**P/U**：Loimi 未列该项 |
| 端口可改 | `--dhcp-alternate-port` [option.c:4642-4656](</home/vcup/projects/dnsmasq/src/option.c#L4642-L4656>) | S | 测试/共存用途；Loimi 若做资源独占检查，端口不是唯一身份 |
| 服务端保留 option 禁止覆写 | [rfc2131.c:2878-2894](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2878-L2894>) | S | 53/54/52/0/255/58/59/81/57 被内部占用，配置不生效；**P**：requirements 要求"option 编码错误显式失败"，这里有一部分是**静默忽略**，需要 Loimi 明确定成拒绝还是告警 |

### 2.3 DHCPv6 与 RA/SLAAC

| 能力 | 源码入口 | 状态 | 要点 |
| --- | --- | --- | --- |
| DHCPv6 入口与 relay 封装 | `dhcp6_init()` [dhcp6.c:35](</home/vcup/projects/dnsmasq/src/dhcp6.c#L35>)、`dhcp6_packet()` [dhcp6.c:89](</home/vcup/projects/dnsmasq/src/dhcp6.c#L89>)、`dhcp6_maybe_relay()` [rfc3315.c:111](</home/vcup/projects/dnsmasq/src/rfc3315.c#L111>) | S | 端口 547/546（[dhcp6-protocol.h:17-18](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L17-L18>)） |
| 主应答 | `dhcp6_reply()` [rfc3315.c:72](</home/vcup/projects/dnsmasq/src/rfc3315.c#L72>)、`dhcp6_no_relay()` [rfc3315.c:272](</home/vcup/projects/dnsmasq/src/rfc3315.c#L272>) | S | SOLICIT/ADVERTISE/REQUEST/RENEW/REBIND/CONFIRM/RELEASE/DECLINE/INFORMATION-REQUEST |
| 地址分配与寿命计算 | `address6_allocate()` [dhcp6.c:492](</home/vcup/projects/dnsmasq/src/dhcp6.c#L492>)、`calculate_times()` [rfc3315.c:1828](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1828>)、`update_leases()` [rfc3315.c:1875](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1875>) | S | preferred/valid 与客户端请求值、subnet 剩余寿命联动；默认租期 `DEFLEASE6`=86400s |
| 前缀委派（PD） | `OPTION6_IA_PD`/`OPTION6_IAPREFIX` 常量 [dhcp6-protocol.h:58-59](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L58-L59>)、`--dhcp-range` 的 `constructor:` 模式 [man:1065-1085](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1065-L1085>) | S/M | **U**：`OPTION6_PD_EXCLUDE`（RFC 6603）在 `dhcp6-protocol.h` 中**无定义**，未见排除前缀实现；待确认 |
| Rapid Commit（v6） | [rfc3315.c:641-646](</home/vcup/projects/dnsmasq/src/rfc3315.c#L641-L646>) | S | 与 v4 的开关语义不同（v6 由报文触发，无独立 man 开关段落） |
| RA/SLAAC | `ra_init()` [radv.c:71](</home/vcup/projects/dnsmasq/src/radv.c#L71>)、`icmp6_packet()` [radv.c:141](</home/vcup/projects/dnsmasq/src/radv.c#L141>)、`send_ra()` [radv.c:579](</home/vcup/projects/dnsmasq/src/radv.c#L579>)、`periodic_ra()` [radv.c:789](</home/vcup/projects/dnsmasq/src/radv.c#L789>)、`slaac_add_addrs()` [slaac.c:25](</home/vcup/projects/dnsmasq/src/slaac.c#L25>) | S | 模式关键字 `ra-only`/`slaac`/`ra-names`/`ra-stateless`/`ra-advrouter`/`off-link` [man:1115-1157](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1115-L1157>) |
| RDNSS/DNSSL（RFC 6106） | [radv.c:454-530](</home/vcup/projects/dnsmasq/src/radv.c#L454-L530>)，选项号 [radv-protocol.h:54-55](</home/vcup/projects/dnsmasq/src/radv-protocol.h#L54-L55>) | S | **RA 里会复用 DHCPv6 的 dns-server/domain-search 配置**（[radv.c:465](</home/vcup/projects/dnsmasq/src/radv.c#L465>)）；Loimi 若拆 model，需保留这种"一份配置两个协议面"的可观察一致性，或显式声明为差异 |
| RA 参数（MTU/优先级/间隔/寿命） | `--ra-param` [man:2177-2193](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2177-L2193>)，实现 `calc_mtu` `calc_interval` `calc_prio` `calc_lifetime` [radv.c:64-67](</home/vcup/projects/dnsmasq/src/radv.c#L64-L67>) | S/M | MTU 可指向**另一个接口**（用于把 WAN MTU 通告到 LAN），属于跨接口耦合 |
| DUID | `make_duid()` [dhcp6.c:617](</home/vcup/projects/dnsmasq/src/dhcp6.c#L617>)、`--dhcp-duid` [man:1816](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1816>) | S | 服务器 DUID 持久化；重启后必须不变，否则客户端视为新服务器 |
| **DHCPv6 启动选项（RFC 5970）** | 名称表有 `bootfile-url`/`bootfile-param` [dhcp-common.c:753-754](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L753-L754>)；无 59–62 专用宏、无 61/62 专用分支；但 `option6:<num>` 通用写法可发（W：真实 Reply 中实收到 59/60/61/62），`dhcp-match` 亦可匹配 [rfc3315.c:420-453](</home/vcup/projects/dnsmasq/src/rfc3315.c#L420-L453>) | S（无专门逻辑）+ **W（实收报文）** | **不能写成"完全缺失"**：可手工配置发送；缺的是 RFC 5970 §3.3 的架构裁剪/排序/回显与 §3.4 的长度校验。**也不能写成"已合规"**：§3.4 的 W 显示 61/62 被当不透明静态值原样发出。见 §3.4 |
| DHCPv6 AUTH / 4o6 / TLS / leasequery | `OPTION6_AUTH` 仅常量 [dhcp6-protocol.h:46](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L46>)；全树检索 `RFC7341`/`DHCPV4_QUERY`/leasequery-in-v6：**无命中** | S（阴性） | 这些是没有的，不要写成"参考实现已有" |

### 2.4 PXE / ProxyDHCP（本文重点，见 §3 展开）

| 能力 | 源码入口 | 状态 |
| --- | --- | --- |
| PXE 开关与 4011 监听 | `PXE_PORT 4011` [dhcp-protocol.h:20](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L20>)；`dhcp_init()` [dhcp.c:102-112](</home/vcup/projects/dnsmasq/src/dhcp.c#L102-L112>)；poll [dnsmasq.c:1158-1159](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1158-L1159>) 与投递 [dnsmasq.c:1328-1330](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1328-L1330>) | S + **W**（`ss -ulnp`：仅 `dhcp-option-pxe` 时无 4011，含 `pxe-service` 时有 4011；§3.1） |
| 客户端识别（option 60 前缀） | `is_pxe_client()` [rfc2131.c:2582](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2582>)；默认 `"PXEClient"` [dnsmasq.h:1010](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L1010>)、唯一一处补默认 [option.c:6207-6212](</home/vcup/projects/dnsmasq/src/option.c#L6207-L6212>)；`--dhcp-pxe-vendor` [option.c:4716-4729](</home/vcup/projects/dnsmasq/src/option.c#L4716-L4729>) | S |
| ProxyDHCP 应答 | `CONTEXT_PROXY` 定义 [dnsmasq.h:1093](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L1093>)、解析 [option.c:3808-3809](</home/vcup/projects/dnsmasq/src/option.c#L3808-L3809>)、应答分支 [rfc2131.c:964-1051](</home/vcup/projects/dnsmasq/src/rfc2131.c#L964-L1051>) | S |
| PXE 菜单与 boot service | `--pxe-service` 解析 [option.c:4461-4535](</home/vcup/projects/dnsmasq/src/option.c#L4461-L4535>)；菜单构造 `pxe_opts()` [rfc2131.c:2437-2555](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2437-L2555>) | S |
| PXE prompt | `--pxe-prompt` 解析 [option.c:4423-4459](</home/vcup/projects/dnsmasq/src/option.c#L4423-L4459>)；默认 255=无限等待 [rfc2131.c:2516-2520](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2516-L2520>) | S |
| 4011 二次请求（Boot Item） | [rfc2131.c:888-958](</home/vcup/projects/dnsmasq/src/rfc2131.c#L888-L958>)；子选项号 [dhcp-protocol.h:79-83](</home/vcup/projects/dnsmasq/src/dhcp-protocol.h#L79-L83>) | S + **W**（合成报文可完成：DHCPACK + `file` + option 43 回显子选项 71；有三个硬前提，见 §3.8。**真实固件仍为 U**） |
| UEFI 4011 重定向 | `pxearch >= 6` [rfc2131.c:993-997](</home/vcup/projects/dnsmasq/src/rfc2131.c#L993-L997>) | S |
| UEFI 菜单 workaround | `pxe_uefi_workaround()` [rfc2131.c:2392-2435](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2392-L2435>) | S |
| `--dhcp-boot`（file/sname/siaddr） | 解析 [option.c:4347-4394](</home/vcup/projects/dnsmasq/src/option.c#L4347-L4394>)；选择 `find_boot()` [rfc2131.c:2565](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2565>)；写入 reply [rfc2131.c:2659-2704](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2659-L2704>) | S + **W**（4 用例：55 含/不含 67 与无 55 时走 option 67 还是 header `file`；§3.1 表） |
| option overload 抑制 | `--dhcp-no-override` [man:1435-1442](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1435-L1442>)，实现 [rfc2131.c:2735-2752](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2735-L2752>) 与末尾还原 | S |
| iPXE option 175 | **无内置逻辑**；只能由用户 `--dhcp-option=encap:175,…` 或 `--dhcp-option-pxe=encap:175,…` 自行配置（man 示例 [1408-1411](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1408-L1411>)、[1431-1434](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1431-L1434>)） | S（阴性） |
| legacy→iPXE chainload 决策 | 全树检索 `undionly`/`ipxe.efi`/`chainload`/`no-pxedhcp`/`http boot`：**无命中** | S（阴性） |
| PXE BIS（Boot Integrity Services） | [rfc2131.c:900-905](</home/vcup/projects/dnsmasq/src/rfc2131.c#L900-L905>) 记录并拒绝 `layer & 0x8000` | S（明确不支持）；**W**：本轮只发 layer=0，未触发该分支（§3.8 限定） |
| `--dhcp-option-pxe`（"只给 PXE"的选项） | 解析 [option.c:4319](</home/vcup/projects/dnsmasq/src/option.c#L4319>)（只置 `DHOPT_PXE_OPT`，**不置** `enable_pxe`）；`pxe_ok()` [dhcp-common.c:134-147](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L134-L147>)；两处调用 [rfc2131.c:981](</home/vcup/projects/dnsmasq/src/rfc2131.c#L981>)、[rfc2131.c:2933](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2933>) | S + **W**（16 用例实收 OFFER：封装形式会发给非 PXE 客户端；非封装形式不会；arch 1 漏发）——见 §3.6 |

### 2.5 TFTP 启动交付

**本节以 S（静态阅读）为主；同日后续批次已补跑 TFTP 交付，取得 W。**下表"状态"列的 S 仍只表示源码阅读级别，**不因本节实测升级**；报文结论记在[TFTP 交付报文实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>) §2 与其 §0.1 构建表，构建 sha256 `123ea6d6…c60cca`（`dhcpv4pxe`），用例 [`harness/dnsmasq/cases/tftp-run.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/tftp-run.py>)：**45 用例，三次 `--all --slow` 全跑 45/45 PASS**。**W 覆盖的范围（只到这些）：** 完整 RRQ 时序与首包、逐块大小与字节一致性、每传输独立 TID、0 字节文件与大块文件；四选项协商（blksize 钳制、tsize、timeout 上限、windowsize 突发）与未知选项；路径与权限（`../`、绝对路径、符号链接、root 下 `S_IROTH`、非 root + `--tftp-secure` 属主匹配、`--tftp-unique-root` 两种子目录、`--tftp-lowercase`）；失败面（文件不存在、不可读、指目录、WRQ、坏 mode、TID 不匹配、不 ACK 的重传与退避、客户端 ERROR 中止、120 s 放弃日志）；并发与限制（`--tftp-max`、`--tftp-single-port` 及其成功率、`--tftp-port-range`、`--tftp-mtu`、`--tftp-no-fail`）；监听面（只有 UDP/69、无 TCP）；与 DHCP 解耦（无 DHCP 配置时独立传输、同进程 DORA 后交付、TFTP 失败不影响 DHCP 记账、`tftp` 完成脚本事件为 4 字段且无 MAC）。**W 纠正了三处静态阅读看不到的地方（已在实验 §3 详述）：**①同进程连续两次传输、且前一次首块为短块时，后一次（含跨客户端）首块被前一次内容顶替，而服务端日志仍写 `sent <正确文件>`；②`--tftp-single-port` 在 `bind-interfaces` 下成功率约 50%，失败表现为服务端 `Network is unreachable`、客户端零应答；③`--tftp-max=N` 实际服务 N+1 个并发，超限静默丢弃、不回 ERROR。因此本节下面"传输进度/超时/失败记账"一行的 `sent`/`failed`/`timeout` **不能当作"客户端已取得文件"的证据**，这与 §2.5 末尾的规范侧推论方向一致，但现在是报文证据而非推理。**仍为 U（本轮没测，不要从邻近条目外推）：** 真实 PXE ROM / iPXE / UEFI 固件读盘、跨 NAT 的 TFTP（含 conntrack）、大文件块号回绕、服务端磁盘读失败、非 root 且不加 `--tftp-secure` 的否定分支、`netascii` 模式、`--tftp-root=<dir>,<iface>` 的按接口前缀、IPv6 上的实际传输、blksize 与窗口组合下的丢包乱序、`--tftp-single-port` 与串号的机制归因，以及在 `minimal`/`full` 两个构建上的复现（**不得**据此哈希外推其他构建）。

| 能力 | 源码入口 | 状态 |
| --- | --- | --- |
| 只读服务与 WRQ 拒绝 | `tftp_request()` [tftp.c:44](</home/vcup/projects/dnsmasq/src/tftp.c#L44>)；WRQ→错误 [tftp.c:366-367](</home/vcup/projects/dnsmasq/src/tftp.c#L366-L367>) | S |
| 文件权限判定 | `check_tftp_fileperm()` [tftp.c:538](</home/vcup/projects/dnsmasq/src/tftp.c#L538>)：root 时要求 `S_IROTH`（[tftp.c:568-572](</home/vcup/projects/dnsmasq/src/tftp.c#L568-L572>)），非 root + `--tftp-secure` 时要求属主匹配；`/../` 直接拒（[tftp.c:552-554](</home/vcup/projects/dnsmasq/src/tftp.c#L552-L554>)） | S |
| 传输进度/超时/失败记账 | `check_tftp_listeners()` [tftp.c:621](</home/vcup/projects/dnsmasq/src/tftp.c#L621>)；超时 `TFTP_TRANSFER_TIME`=120s [config.h:55,57](</home/vcup/projects/dnsmasq/src/config.h#L55-L57>)；结论日志 `sent`/`failed`/`timeout` [tftp.c:729-736](</home/vcup/projects/dnsmasq/src/tftp.c#L729-L736>) | S |
| 选项协商 tsize/blksize/timeout/windowsize | [tftp.c:385-421](</home/vcup/projects/dnsmasq/src/tftp.c#L385-L421>)、OACK [tftp.c:912](</home/vcup/projects/dnsmasq/src/tftp.c#L912>) | S |
| 并发上限 | `--tftp-max`，默认 `TFTP_MAX_CONNECTIONS`=50 [config.h:55,57](</home/vcup/projects/dnsmasq/src/config.h#L55-L57>)；超限拒绝 [tftp.c:276](</home/vcup/projects/dnsmasq/src/tftp.c#L276>) | S |
| TID 校验与错误包 | [tftp.c:648-660](</home/vcup/projects/dnsmasq/src/tftp.c#L648-L660>)；RFC 1350 §4 要求源 TID 不匹配时**丢弃该包并回错误包、但不破坏原有传输**（[RFC 1350 §4](https://www.rfc-editor.org/rfc/rfc1350.txt)），dnsmasq 的 `ERR_TID` 路径与此一致 | S |
| 单端口模式（NAT 场景） | `--tftp-single-port`，`OPT_SINGLE_PORT` [tftp.c:631-633](</home/vcup/projects/dnsmasq/src/tftp.c#L631-L633>)、man [man:2277-2281](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2277-L2281>)；man 明确说明**不严格符合 RFC** | S |

**S + W。**关键可观察性质：TFTP 交付与 DHCP 应答**没有任何因果耦合**——DHCP 应答发出后 TFTP 是独立状态机、独立日志、独立失败原因。这直接支撑 requirements 中"DHCP 应答成功不等于文件已取得"（[requirements:20](</home/vcup/projects/loimi/docs/requirements.md#L20>)）。**W 为此提供的不只是"解耦"，而是更强的反例：**同进程连续两次交付时后一次可能收到前一次的文件内容、而服务端日志仍写 `sent <正确文件>`（[TFTP 实验 §3.1/§3.2](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)），因此"服务器说 sent"与"客户端收到什么"必须由端到端内容校验分开。

**规范侧对照（F）。**RFC 1350 把 TFTP 的失败面定义得很窄：错误包**不被确认、不被重传**，因此"错误消息可能永远不到达对端"，恢复必须依赖超时（[RFC 1350 §2、§7](https://www.rfc-editor.org/rfc/rfc1350.txt)）。这意味着**服务器侧无法从协议本身得知客户端是否收到最后一个数据块**——§2.5 的 `sent`/`failed`/`timeout` 三类日志只反映本地状态机，不能当作"客户端已取得文件"的证据。同 RFC 的 Security Considerations 也直接说明 TFTP 无认证、通常只暴露 public-read 文件并禁止写入（[RFC 1350 Security Considerations](https://www.rfc-editor.org/rfc/rfc1350.txt)），这正是 `--tftp-secure`/root 下要求 `S_IROTH` 的设计背景。

### 2.6 relay / 代理

**本节以 S/S+M（静态阅读）为主；同日后续批次已补跑 DHCPv4 relay / split-relay 并取得 W。**下表"状态"列的 S/S+M 仍只表示源码或 man 页阅读级别，**不因本节实测升级**；报文结论记在[relay/租约/脚本实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>) §3.1–§3.5，构建 sha256 `123ea6d6…c60cca`（`dhcpv4pxe`），用例 [`harness/dnsmasq/cases/relay-giaddr.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-giaddr.sh>)、[`relay-split.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-split.sh>)、[`relay-option82.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-option82.sh>)、[`relay-renew.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-renew.sh>)、[`relay-delayed-reply.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/relay-delayed-reply.sh>)：**relay 组 5 用例、全组 9 用例共 492 条 CHECK，每例 `--repeat 3`，0 FAIL 0 SKIP**。**W 覆盖的范围（只到这些）：** giaddr 注入（值 = relay 的 client-facing 地址）、hops 递增、relay→server 帧的 IP 源地址、server 回包目的端口是 **UDP 67** 而非 68、回包转回客户端；split-relay 的双向地址与回包路径；option 82 的注入/透传/回显/剥离（**普通 relay 不剥离、只有 split relay 剥离**）、circuit-id/remote-id tag、`--dhcp-proxy` 的 server-id 覆盖、回包 ingress 过滤；relay 之后直接单播续租；relay + server 同接口**实测双 OFFER**（man 说"relay 优先"，实测两者都生效）；server 应答延后时经 relay 的首条应答稳定丢失。**这一节最需要带着模式限定的两条（静态阅读看不出来）：**①「relay 会改写/删除 option 82」不成立为通用属性——本构建里普通 relay 只透传、split relay 才剥离；②「首条延后应答在 relay 拓扑下丢失」有明确的配置前提（server 侧应答延后 ≥2 s，且机制未定位，见该篇 §7 U-03），不能当普遍结论。另外 W 只说这一份构建的三个 netns 用 veth 连成的一跳链，**没有真实交换机、没有广播域边界、没有第三方 relay 设备**。**仍为 U（本轮没测，不要从邻近条目外推）：** 真实 relay 设备（交换机 DHCP snooping / option 82 注入 / 二级 relay）、多 relay 级联（hops > 1）、跨网段多跳路由、首条延后应答丢失的**机制**、`old` 事件在 MAC/hostname 变更时的行为、`--dhcp-scriptuser` 是否真的降权、`arp-del` 事件、leasequery 的 `giaddr=0.0.0.0/0` 边界、**DHCPv6 relay / split-relay6**（本节下面的 v6 relay 行仍只有源码阅读——v6 relay 的报文证据在[DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §4.1–§4.4，不在本篇的 relay 组里）、relay 与 TFTP/PXE 的组合、多客户端并发与租约冲突、`--dhcp-proxy` 对已存在 lease 的改写。

| 能力 | 源码入口 | 状态 |
| --- | --- | --- |
| DHCPv4 relay 上行 | `relay_upstream4()` [rfc2131.c:3058](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3058>)：hops 上限 20、giaddr 防环、按接口投递 | S |
| DHCPv4 relay 回包 | `relay_reply4()` [rfc2131.c:3227](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3227>)：giaddr 匹配 + split 模式按 remote-id 还原接口并**删除 agent info** | S |
| split relay | `--dhcp-split-relay` [man:1494-1517](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1494-L1517>)、解析 [option.c:4729-4795](</home/vcup/projects/dnsmasq/src/option.c#L4729-L4795>) | S/M |
| `--dhcp-proxy`（server-id 覆写替代 RFC 5107） | man [1564-1580](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1564-L1580>)；`OVERRIDE_RELAYS` 分支 [rfc2131.c:855-871](</home/vcup/projects/dnsmasq/src/rfc2131.c#L855-L871>) | S/M |
| server 与 relay 同接口不支持 | 代码路径：`relay_upstream4()` 先执行，随后 `dhcp_reply()`；man 明确"relay 优先、同接口不受支持" [man:1483-1485](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1483-L1485>) | S/M |
| DHCPv6 relay | `relay_upstream6()` [rfc3315.c:2163](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2163>)（HOP_COUNT_LIMIT 32、注入 RFC 6939 CLIENT_MAC）、`relay_reply6()` [rfc3315.c:2265](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2265>) | S |
| relay + PD snoop 脚本 | [rfc3315.c:2306-2345](</home/vcup/projects/dnsmasq/src/rfc3315.c#L2306-L2345>) | S |

**S + W。**`relay_reply4()` 会**改写/删除 option 82**（split 模式），`relay_upstream6()` 会**新增** option 79。relay 不是透明转发器；Loimi 若要"relay metadata 保留"，必须声明哪些字段被改写，不能默认等价。**W 把这句话收窄成带模式限定的版本：**v4 普通 relay 只**透传** 82（不注入、不改写、不剥离），client 仍收到 82；**只有 split relay** 在回客户端前剥离；server 原样回显（[relay/租约/脚本实验 §5.2](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)）。因此"relay 会删 82"不能作为通用属性引用。option 79 的新增行为同篇未测（该篇只做 v4），其报文证据见 [DHCPv6/RA/DNS 实验 §4.1](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)：**RELAY-REPL 里没有 option 79**，且 79 的 MAC 来自 relay 自己的 ND 缓存而非报文透传。

### 2.7 配置、加载与运维

| 能力 | 源码入口 | 状态 | 要点 |
| --- | --- | --- | --- |
| 选项表与帮助文本 | `opts[]` [option.c:208-407](</home/vcup/projects/dnsmasq/src/option.c#L208-L407>)（195 个具名项 + 1 个 NULL 结尾）、`usage[]` [option.c:421-842](</home/vcup/projects/dnsmasq/src/option.c#L421-L842>)（194 条帮助文本） | S | 计数是本次静态统计，用于说明"配置面规模"，不等于逐项语义已核查 |
| 配置解析 | `read_opts()` [option.c:5946](</home/vcup/projects/dnsmasq/src/option.c#L5946>)、`one_file()` [option.c:5624](</home/vcup/projects/dnsmasq/src/option.c#L5624>) | S | 支持 `--conf-file`、`--conf-dir`、`--conf-script`（脚本 stdout 当配置，非零退出为致命错误，[man:2306-2321](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2306-L2321>)） |
| 语法检查模式 | `--test`，`testmode` [option.c:6039](</home/vcup/projects/dnsmasq/src/option.c#L6039>)、[option.c:6317](</home/vcup/projects/dnsmasq/src/option.c#L6317>)；退出码表 [man:2729-2750](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2729-L2750>) | S | 退出码 1=配置、2=网络、3=文件系统、11+=脚本错误+10；Loimi 可直接沿用这套分类作为"显式失败"参照 |
| SIGHUP 重载**范围** | `clear_cache_and_reload()` [dnsmasq.c:1845](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1845>)；man 明确 | S | 重载的是 hosts/ethers/dhcp-hostsfile/dhcp-optsfile/addn-hosts/hostsdir + 缓存；**"SIGHUP does NOT re-read the configuration file"**（[man:2358-2372](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2358-L2372>)）。这条直接反驳"改配置发 SIGHUP 即可"的常见假设 |
| 动态目录（inotify） | `inotify_check()` [inotify.c:280](</home/vcup/projects/dnsmasq/src/inotify.c#L280>)、`set_dynamic_inotify()` [inotify.c:193](</home/vcup/projects/dnsmasq/src/inotify.c#L193>) | S | `--dhcp-hostsdir`/`--dhcp-optsdir`/`--hostsdir` 变更**不用 SIGHUP**（[man:1311-1315](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1311-L1315>)），与上一行是两套更新通道 |
| 租约文件只读模式 | `OPT_LEASE_RO` [lease.c:172](</home/vcup/projects/dnsmasq/src/lease.c#L172>)、man [1950-1960](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1950-L1960>) | S | 由外部脚本接管租约持久化时使用；Loimi 若接管租约存储会与此模式冲突 |
| 事件脚本 | `create_helper()` [helper.c:79](</home/vcup/projects/dnsmasq/src/helper.c#L79>)；动作与环境变量 [man:1826-1900](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1826-L1900>)；`DNSMASQ_*` 注入 [helper.c:587-667](</home/vcup/projects/dnsmasq/src/helper.c#L587-L667>) | S | helper 在**降权前 fork**以保留 root 执行脚本，且"脚本路径不可经管道被改"（[helper.c:19-31](</home/vcup/projects/dnsmasq/src/helper.c#L19-L31>)）——这是有意的安全设计，Loimi 若改用插件回调需给出等价论证 |
| 脚本事件类型 | `add`/`old`/`del` + TFTP 完成 + arp + relay snoop [man:1826-1850](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1826-L1850>)；`do_tftp_script_run()` [tftp.c:1024](</home/vcup/projects/dnsmasq/src/tftp.c#L1024>) | S | TFTP 完成是**独立事件**，可作为"交付状态"观测点参考 |
| 日志与诊断 | `--log-queries`、`--log-dhcp`、`--dumpfile`/`--dumpmask`、`SIGUSR1` 统计 [man:2385-2400](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2385-L2400>) | S/M | 日志设施 `MS_DHCP=LOG_DAEMON`、`MS_TFTP=LOG_USER`（[dnsmasq.h:310-311](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L310-L311>)） |
| 指标 | `src/metrics.c` 30 项名称、`src/metrics.h` 30 个 `METRIC_*` 枚举；暴露于 DBus [dbus.c:713-714](</home/vcup/projects/dnsmasq/src/dbus.c#L713-L714>)、ubus [ubus.c:197](</home/vcup/projects/dnsmasq/src/ubus.c#L197>)、CHAOS TXT `cachesize.bind` 等 [cache.c:1921-1950](</home/vcup/projects/dnsmasq/src/cache.c#L1921-L1950>) | S | **已有 `pxe` 与 `bootp` 独立计数器**（[metrics.h:29-30](</home/vcup/projects/dnsmasq/src/metrics.h#L29-L30>)），可作为"启动协调"与"地址应答"分账的现成参照；但计数器是进程内累计、重启清零 |
| 宿主总线 | DBus [dbus.c](</home/vcup/projects/dnsmasq/src/dbus.c>)、ubus [ubus.c](</home/vcup/projects/dnsmasq/src/ubus.c>) | S（存在）/ 默认**未编译** | Loimi 的管理面是自有 API（见[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)），不承诺这两条总线 |
| 防火墙/集合联动 | `--ipset`（默认编译开）、`--nftset`（默认**关**）、`--connmark-allowlist`（需 `HAVE_CONNTRACK`，默认关） | S（代码存在）/ 编译相关 | 与[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>) L-FW-01 相关；**注意**这些是"DNS 答案→内核集合"的旁路，属网络侧写入，不是纯 DNS 功能 |

### 2.8 权限、安全与资源模型

| 能力 | 源码入口 | 状态 | 要点 |
| --- | --- | --- | --- |
| capability 计算与降权 | [dnsmasq.c:511-586](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L511-L586>)、`setgid`/`setuid` [dnsmasq.c:747-800](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L747-L800>) | S | 按需申请 `CAP_NET_ADMIN`/`CAP_NET_RAW`/`CAP_NET_BIND_SERVICE`，缺能力即 die；Loimi 需给出等价的能力最小化论证 |
| bind 与多实例共存 | `SO_REUSEADDR` / `SO_REUSEPORT` 在 `bind-interfaces` 时启用 [dhcp.c:66-86](</home/vcup/projects/dnsmasq/src/dhcp.c#L66-L86>) | S | 这条与"同一 LAN 多 DHCP server 产生多 OFFER"直接相关（见[集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md#L61>)） |
| 启动参数/资源上限 | man LIMITS 段 [man:2751-2791](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2751-L2791>)：默认缓存 150、硬上限 10000、`dns-forward-max`、`tftp-max` | S/M | 参考默认值不自动成为 Loimi 产品默认值 |
| 未鉴权的 DHCP/PXE 暴露面 | 无 DHCP 报文认证（v4）；`OPTION6_AUTH` 未实现 | S（阴性） | 规范层见 RFC 5970 §7：rogue server 与明文 URL 风险，建议 HTTPS 或镜像签名（[RFC 5970 §7](https://www.rfc-editor.org/rfc/rfc5970.txt)） |

## 3. 网络启动：关键结论（本文重点）

### 3.1 `--dhcp-boot` ≠ PXE 支持

**S + W。**三点相互独立的事实：

1. `enable_pxe` 只在 `--pxe-prompt`（[option.c:4455](</home/vcup/projects/dnsmasq/src/option.c#L4455>)）与 `--pxe-service`（[option.c:4530](</home/vcup/projects/dnsmasq/src/option.c#L4530>)）处置 1；`--dhcp-boot`（[option.c:4347-4394](</home/vcup/projects/dnsmasq/src/option.c#L4347-L4394>)）**不置位**。`--dhcp-option-pxe` 也**不置位**——它只把 `DHOPT_PXE_OPT` 标志传给 `parse_dhcp_opt`（[option.c:4319](</home/vcup/projects/dnsmasq/src/option.c#L4319>)）。全树 `daemon->enable_pxe = 1` 仅两处（`grep` 复核）。
2. 4011 socket 只在 `enable_pxe` 时创建（[dhcp.c:107-112](</home/vcup/projects/dnsmasq/src/dhcp.c#L107-L112>)）。**W：**`ss -ulnp` 实测，仅配 `dhcp-option-pxe=encap:175,…` 时只有 `<iface>:67`；把同一份配置改成含 `pxe-service=x86PC,…` 后出现 `<iface>:67` **和** `<iface>:4011` 两个 socket。这是 W 对第 2 点的直接确认（仓库用例 [`harness/dnsmasq/cases/probe4011.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/probe4011.sh)，一条命令跑两臂：`--arm pxe-opt-only` 只得 `<iface>:67`，`--arm pxe-service` 得 67+4011；迁移后分别实测 `0.0.0.0%veth-s:67` 与 `:67`+`:4011`）。
3. PXE 相关分支整段被 `daemon->enable_pxe && is_pxe_client(...)` 包裹（[rfc2131.c:877-882](</home/vcup/projects/dnsmasq/src/rfc2131.c#L877-L882>)）；`pxearch` 声明为 `-1`（[rfc2131.c:84](</home/vcup/projects/dnsmasq/src/rfc2131.c#L84>)），唯一赋值 `pxearch = option_uint(opt,0,2)`（[rfc2131.c:961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L961>)）位于该块**内部**，所以"客户端发了 option 93"本身不足以让 `pxearch` 离开 `-1`；还需要 option 60 匹配 PXE 厂商类且 `enable_pxe` 为真。

因此"只配 `dhcp-boot`"得到的是**普通 DHCP 应答 + BOOTP file/sname/siaddr 字段**，没有 option 43 PXE 子选项、没有菜单、没有 4011 二次握手。**Loimi 若把启动支持压缩成一个 bootfile 配置项，就会静默丢掉 UEFI 客户端在 4011 上的第二阶段请求。**建议在能力矩阵 L-LAN-02 下显式拆成"bootfile 字段应答"与"PXE/ProxyDHCP 协调"两个可独立验收的子能力。

**W 对 bootfile 字段本身的确认（复跑 `matrix.sh`，实收 OFFER；构建来源改为只读挂载的树外构建，哈希与迁移前一致）：**

| case | 客户端 | header `file` | option 67 | siaddr |
| --- | --- | --- | --- | --- |
| A | arch 0，option 55 含 67 | 空 | `undionly.kpxe\0`（**带 NUL**） | 192.168.50.1 |
| B | arch 0，option 55 不含 67 | `undionly.kpxe` | 缺席 | 192.168.50.1 |
| C | arch 0，**不发** option 55 | `undionly.kpxe` | 缺席 | 192.168.50.1 |
| D | UEFI arch 6，55 含 67 | 空 | `ipxe.efi\0` | 192.168.50.1 |

这四种只覆盖 arch 0/6 与"55 含/不含/缺失"三种 55 状态，**不是**全架构矩阵，也不能据此说任何固件会接受该字段。NUL 结尾是源码有意为之（[rfc2131.c:2693-2695](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2693-L2695>) 的 `null_term` 参数 + "Some PXE ROMs have bugs…" 注释），实测与之相符。

### 3.2 ProxyDHCP 是 context 模式，且不碰地址分配

**S + W。**`--dhcp-range=...,proxy` → `CONTEXT_PROXY`（[option.c:3808-3809](</home/vcup/projects/dnsmasq/src/option.c#L3808-L3809>)）。proxy 分支（[rfc2131.c:964-1051](</home/vcup/projects/dnsmasq/src/rfc2131.c#L964-L1051>)）：

- 把 `yiaddr` 清零（[rfc2131.c:985](</home/vcup/projects/dnsmasq/src/rfc2131.c#L985>)）；对 DISCOVER 或 `ciaddr==0` 的请求强制置广播位 `0x8000`；
- tag 过滤用 `option_filter(..., pxemode=2)`（[rfc2131.c:981](</home/vcup/projects/dnsmasq/src/rfc2131.c#L981>)），即**只保留 `dhcp-option-pxe` 选项**；
- 只发 message type / server identifier / PXE 封装选项，不做租约；
- 末尾 `(context->flags & CONTEXT_PROXY) || pxe` 直接 `return 0`（[rfc2131.c:1053-1056](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1053-L1056>)）。

这正是 [requirements:20](</home/vcup/projects/loimi/docs/requirements.md#L20>) "ProxyDHCP 只提供启动信息，不拥有地址租约"的源码依据，可直接做成验收向量。

**W（复跑 `matrix3.sh`，`dhcp-range=192.168.50.0,proxy` + `pxe-service=x86PC,…`；构建来源改为只读挂载的树外构建，哈希与迁移前一致）：**

| 客户端 | 实收结果 |
| --- | --- |
| option 60 `PXEClient:Arch:00000:UNDI:002001`、arch 0 | OFFER，`yiaddr=0.0.0.0`，含 option 60 `PXEClient` 与 option 43（36 字节菜单：子选项 6 discovery-control、8 boot-servers、9 menu、10 prompt），无 option 67 |
| **无** option 60 的普通客户端 | **完全无应答**（2.5 s 窗口内无帧） |
| arch 6 + `PXEClient:Arch:00006:UNDI:003000` | OFFER，`yiaddr=0.0.0.0`、`siaddr=192.168.50.1`、**无 option 43**，日志 `next server: 192.168.50.1` |

限定：这是合成帧，不是固件；"非 PXE 无应答"是设计而非缺陷；`yiaddr=0` 只说明这一分支不写地址，不等于"不会与外部地址服务器争用"（租约路径根本没进入，源码 `return 0` 已说明）。

### 3.3 UEFI 与 legacy 走不同报文形态

**S + W。**`pxearch >= 6` 时（[rfc2131.c:993-997](</home/vcup/projects/dnsmasq/src/rfc2131.c#L993-L997>)）置 `redirect4011=1` 且 `siaddr=tmp->local`，把启动文件推迟到 4011 应答；`pxe_uefi_workaround()`（[rfc2131.c:2392-2435](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2392-L2435>)）在"恰好一个匹配菜单项"时**放弃菜单**，直接写 `file`/`siaddr`/`sname`（并按需补 `.0`）。legacy（arch<6）则走 43 子选项菜单 + 显式 layer。

**含义：**同一份配置在 arch<6 与 arch>=6 上产生不同的报文结构；验收向量必须按架构分组，不能只测一种。RFC 4578 §2.1 也说明 option 93 是**列表**（客户端可报多个架构，按优先级排列，[RFC 4578 §2.1](https://www.rfc-editor.org/rfc/rfc4578.txt)），而 dnsmasq 取的是 `option_uint(opt,0,2)`，即**只取第一个**（[rfc2131.c:959-961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L959-L961>)）。多架构客户端因此只按首选架构应答——这是行为差异，Loimi 要显式选择沿用还是改进。

**W（补跑，proxy 配置 + 两个 `pxe-service` 菜单项，同一客户端 MAC 只改 option 93 的值）：**

| option 93 实际字节 | dnsmasq 的行为（实收 OFFER，proxy 配置 + 两个 `pxe-service` 菜单项） |
| --- | --- |
| `00 00 00 06`（列表 [0, 6]，首选 0） | 走 **arch 0** 的 legacy 路径：`siaddr=0.0.0.0`、**有** option 43 菜单 |
| `00 06 00 00`（列表 [6, 0]，首选 6） | 走 **arch 6** 的 UEFI 路径：`siaddr=192.168.50.1`、**无** option 43 |
| `00 07 00 00`（列表 [7, 0]，首选 7） | 同 UEFI 路径（`pxearch=7 >= 6`），`siaddr` 置位、无 option 43 |

这直接支持"只取首个值"的静态结论：**同一个客户端只要把列表顺序调换，dnsmasq 就换一条分支**，后续架构值被完全忽略。限定：只测了 3 个值组合、单一构建、合成帧；`pxe_uefi_workaround` 的"恰好一个菜单项才生效"这一条**未**单独做 A/B（本用例故意配了两个菜单项）。

### 3.4 DHCPv6 启动选项：**无专门逻辑，但可经通用选项配置发送**

**S + W（真实 DHCPv6 报文）。**RFC 5970 定义 59 `OPT_BOOTFILE_URL`、60 `OPT_BOOTFILE_PARAM`、61 `OPTION_CLIENT_ARCH_TYPE`、62 `OPTION_NII`，并规定这些选项只出现在 Solicit/Advertise/Request/Renew/Rebind/Information-Request/Reply 中（[RFC 5970 §4](https://www.rfc-editor.org/rfc/rfc5970.txt)）；IANA 注册表给出编号与引用（[IANA DHCPv6 参数](https://www.iana.org/assignments/dhcpv6-parameters/dhcpv6-parameters.xhtml)）。

**源码层面的准确表述：**

| 观察 | 证据 | 强度 |
| --- | --- | --- |
| `dhcp6-protocol.h` 未定义 59/60/61/62 的宏 | [dhcp6-protocol.h:59-66](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L59-L66>)（编号到 `OPTION6_MUD_URL 112` 为止，其间无 59–62） | S（阴性） |
| `opttab6[]` 只有 59/60 的名称别名，61/62 **无**别名 | [dhcp-common.c:750-754](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L750-L754>)；`--help dhcp6` 实测只列到 59/60/103，**没有** 61/62 | S + W |
| `rfc3315.c` / `dhcp6.c` 无按 option 61/62 选择启动分支 | 全树 `grep` 无 `OPTION6_CLIENT_ARCH`/arch 选择逻辑（对照：v4 有 [rfc2131.c:959-961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L959-L961>)） | S（阴性） |
| 通用 `option6:<num>` 可配置 59–62 | `--test` 接受 `option6:61,00:07`、`option6:62,00:01:01`、`option6:59,"…"`、`option6:60,"a=1,b=2"` | W（语法层，exit=0） |
| 发送仍受 ORO 与 tag 门控 | [rfc3315.c:1315-1332](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1315-L1332>)：非 `DHOPT_FORCE` 且**存在** ORO 时须 ORO 含该 option 号；ORO **缺席**时不筛选 | S + W |

**W：ORO 三态（复跑 `10-oro-matrix.sh`，另补"空 ORO"探针；构建来源改为只读挂载的树外构建，哈希与迁移前一致）。**stateless 配置（`ra-stateless`，因此只发选项不发地址）：

| 客户端 ORO | 实收 Reply 中的 59/60/61/62 |
| --- | --- |
| 缺席（完全没有 option 6） | **59、60、61、62 全部出现** |
| 存在但 `option-len=0` | **全部缺席**（只有 1、2、32） |
| `[23]` | 全部缺席；回 23、32 |
| `[61,62]` | 61、62 出现；59、60 缺席 |
| `[59,60,61,62]` | 全部出现（另有 1、2、32；**无 23**，因为没请求 23） |
| SOLICIT `[59]` | ADVERTISE，含 status 13 `no addresses available` 与 59；60/61/62 缺席 |

**这纠正了"无 ORO ≠ 未请求"的直觉。** 源码侧对应 [rfc3315.c:1323](</home/vcup/projects/dnsmasq/src/rfc3315.c#L1323>) 的 `if (!(opt_cfg->flags & DHOPT_FORCE) && oro)`：`opt6_find(..., OPTION6_ORO, 0)` 找不到 option 6 时返回 `NULL`，整个筛选被跳过。**差分测试必须把"缺席 / 空 / 有值"三态分开**，否则会把"全部发送"误记成"按 ORO 过滤正确"。

**W：字节级编码（复跑 `20-encoding.sh`，配置为示例值，报文实测）：**

```
opt 59 hex=68 74 74 70 3a 2f 2f 5b … （ASCII URI，无内层长度前缀）        option-len=28
opt 60 hex=00 05 "alpha" 00 08 "beta two"                                option-len=17
opt 61 hex=00 07 00 00                                                   option-len=4
opt 62 hex=00 01 01 08 …                                                 option-len=22
```

- 59 是**裸字符串**（`OT_NAME`），`option-len` 就是 URI 字节数；实测填 `"not a url at all"` 也原样发出（16 字节），**不做 URL 校验**。
- 60 由 `OT_CSTRING` 生成：每个参数前一个 16-bit `param-len`、参数不以 NUL 结尾、`option-len` 覆盖所有前缀与内容（RFC 5970 §3.2 的形状）。实测 `00 05 alpha` + `00 08 beta two` = (2+5)+(2+8)=17，与 `option-len=17` 一致。**但这是 dnsmasq 对一个配置值的编码，不是"符合 RFC 的证明"**：见下面"无长度校验"。
- **62 的 22 字节是配置者自己写的值**（`20-encoding.sh` 里写死了 22 个字节），不是 dnsmasq 补出来的。脚本里的配置就是示例值，结论只到"dnsmasq 原样承载它配置的字节"。

**W：option 61 是列表，且 dnsmasq 不解释它。**RFC 5970 §3.3 明文：`option-len` "MUST be an even number greater than zero"，`architecture-types` 是 "a list of one or more architecture types"，按优先级降序。因此**不能**说 option 61 就是 2 字节。实测：

| 配置写法 | `--test` | 实收报文 |
| --- | --- | --- |
| `option6:61,00:07` | OK | `00 07`，len=2 |
| `option6:61,00:07:00:00` | OK | `00 07 00 00`，len=4（**两个架构值**） |
| `option6:61,00:07:00` | OK | `00 07 00`，len=3（**奇数，违反 §3.3**，仍被发出） |
| `option6:61,00` | OK | `00`，len=1（**违反 §3.3**，仍被发出） |
| `option6:61,00:07,00:00`（逗号再加） | **被拒** `bad IPv6 address` | 未发出 |
| `option6:61,0x0007` | OK（但按**字符串**处理） | `30 78 30 30 30 37`，len=6——**六个 ASCII 字符**，不是两字节架构值 |

**这是本节最容易误读的地方：**"`0x0007` 语法检查通过"**不等于**"发出 2 字节架构"。它走了 `is_addr6`/字符串分支，把字面量当文本发出去。同理 `0007` 实测发出的是 `07`（1 字节）而不是 `00 07`。**引用 option 61 的编码时必须看报文字节，不能只看 `--test` 是否 OK。**

**W：61/62 无长度校验（复跑 `30-length-pass-through.sh`）。**配置 `option6:61,00` 与 `option6:62,01`，配置接受、回包原样发出：`opt 62 option-len=1 hex=01`（RFC 5970 §3.4 要求恰为 3）、`opt 61 option-len=1 hex=00`（§3.3 要求偶数且 >0）。**说明畸形 boot option 会直达客户端，服务器侧不拦截。**这是负面观察，不是"安全性结论"：本文没有测试任何客户端收到畸形 62 会怎样。

**W：61 不会被裁剪成"客户端请求的子集"。**RFC 5970 §3.3 要求"若客户端用了本选项，服务器 SHOULD 回该选项……列表 MUST 只含客户端查询过的架构类型，且按优先级降序"。两次独立实测：

| 配置 | 客户端 | 回包中的 61 |
| --- | --- | --- |
| `option6:61,00:07:00:02` | 发 `61 = 00 02`（只要架构 2），ORO `[61]` | `00 07 00 02`——**配置值原样**，既没裁剪到客户端请求的集合，也没重排 |
| `option6:61,00:07` | **完全不发** 61，只在 ORO 里请求 61 | `00 07`——照发配置值 |

因此：**dnsmasq 把 61 当不透明静态值发，§3.3 的"子集 + 降序"语义要配置者手工保证；静态配置本身无法随客户端动态裁剪。**

**W：`dhcp-match` 对 option 61 的匹配是"按配置长度的前缀比较"，不是"列表元素扫描"。**实测 `dhcp-match=set:arch7,option6:61,00:07`：

| 客户端 option 61 字节 | 命中？ | 原因 |
| --- | --- | --- |
| `00 07` | **是** | 前缀就是 `00 07` |
| `00 07 00 00` | **是** | 前缀相同，尾部不参与比较 |
| `00 00 00 07` | **否** | 前缀是 `00 00`；**不会**跳过 2 字节去找后面的 `00 07` |
| 缺席 | 否 | 但 `dhcp-match=set:has61,option6:61`（只判存在、不带值）会命中（实测：发 61 即命中，不发即不命中） |

源码侧对应 `match_bytes()`（[dhcp-common.c:290-323](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L290-L323>)）：配置值含 `:` 时置 `DHOPT_HEX`，走 `memcmp_masked` **一次性比"冒号段数"那么多字节的前缀**（[dhcp-common.c:302](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L302>)）；只有**非 hex** 值才进入按元素滑动的循环（[dhcp-common.c:306](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L306>)）。带 `*` 通配时比较长度仍是冒号段数：实测 `00:07:*`（3 段）命中 4 字节的 `00 07 00 00`，但**不**命中仅 2 字节的 `00 07`（`o->len > len` 直接返回 0）；`*:07`（2 段）命中 `00 07` 与 `00 07 00 00`，不命中 `00 00 00 07`。另测引号字符串形式 `dhcp-match=set:arch7,option6:61,"\000\007"`，三种报文**全部未命中**——**原因未定位，记为 U**（可能是 `OT_CSTRING`/转义在此路径上的处理差异）。

**结论：想按"列表里含某个架构"匹配，配置者只能依赖"该架构排在首位"这一偶然条件，或用 `has61` 只判存在；这不是 RFC 5970 的多值语义，且列表顺序一变，匹配结果就变。**

**因此正确说法是：**dnsmasq **没有 RFC 5970 的专门实现**（没有"按客户端架构 61 自动选启动文件"的语义、没有内置 61/62 回显/裁剪逻辑），但**可以**通过 `--dhcp-option=option6:59/60/61/62,…` 与 `--dhcp-match=set:…,option6:61/62` 由配置者手工拼出等效行为——这正是它与 RFC 5970 §3.3 之间的差距所在：**排序、裁剪、回显、长度校验都要人工/外部承担，通用 option 配置无法动态表达这类结构性约束。**

**证据覆盖范围（限定）：**本节 W 覆盖 ①stateless（`ra-stateless`）下的 INFORMATION-REQUEST 与单个 SOLICIT；②Information-Request 的 ORO 三态；③59/60/61/62 的字节编码与畸形长度；④61 的列表/通配匹配行为。**未**覆盖：有状态 `IA_NA` 地址分配与 boot option 的交互、`RENEW`/`REBIND`/`REQUEST`、relay（`RELAY-FORW`/`RELAY-REPL`、option 18/37）、Rapid Commit、多服务器竞争、任何真实 DHCPv6 客户端（`dhcp6c`/NetworkManager/UEFI HTTP Boot）是否接受这些值。**"能否实际供网启动"仍为 U**；§3.4 的全部结论都**不是** RFC 5970 合规判定，只是"这一构建把这些字节发出去了"。

**对能力矩阵的含义：**这类项应记为"**无专门实现，可用通用配置拼出（需人工正确性）**"，而不是简单的"缺失/新增"。Loimi 若要提供，需自行实现 61 的裁剪/排序/回显与 62 的长度校验；但**不能**声称"参考实现完全没有该能力"，也**不能**声称"参考实现已满足 RFC 5970"。

### 3.5 iPXE 没有内置支持

**S（阴性）。**全树检索 `undionly`/`ipxe.efi`/`chainload`/`no-pxedhcp`/`http boot` 均无命中。iPXE 相关的只有：

- option 175 可由用户自行 `encap:175` 封装（man 示例 [man:1408-1411](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1408-L1411>)）；
- `--dhcp-option-pxe` 的 man 说明"典型用途是给 iPXE 发 option 175"（[man:1431-1434](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1431-L1434>)），CHANGELOG `2.92` 有对应条目（`CHANGELOG:173-181`）。

**第一方旁证（iPXE 官方文档）。**iPXE 把 chainload 分流写成**客户端侧条件**，不是服务器特性：[iPXE `howto/dhcpd`](https://ipxe.org/howto/dhcpd) 的示例用 `if exists user-class and option user-class = "iPXE"` → 真启动脚本、`elsif option client-architecture = 00:00` → `undionly.kpxe`、`else` → `ipxe.efi`；同一页列出 option 175 的 iPXE 子选项空间，其中 `ipxe.no-pxedhcp` code **176**，并明确警告"若确实在用 ProxyDHCP 服务器则不要设 `no-pxedhcp`，否则 iPXE 会忽略 ProxyDHCP 发来的内容"。

三点由此可确证（**F，第一方文档 + 本地源码阴性检索**）：

1. 这套分流靠**通用 DHCP 匹配能力**表达（`filename` 字段 + option 93 + 一个"是不是 iPXE"的判据），dnsmasq 侧用 `--dhcp-match`/`--dhcp-userclass` + `--dhcp-boot` 手工拼出——这解释了为什么上游不需要"iPXE 模块"。
2. `no-pxedhcp` 的存在意味着 **ProxyDHCP 与 iPXE 之间有真实互操作陷阱**：同时启用 ProxyDHCP 与 `no-pxedhcp` 会让 iPXE 忽略 proxy 应答。这是 Loimi 必须做成显式冲突诊断的一条（现有[网络词汇](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md#L61>)已把 ProxyDHCP 单列，但未提这条互斥）。
3. 该页**通篇讲 ISC dhcpd，不是 dnsmasq**；`https://ipxe.org/howto/dnsmasq` 经实测返回「This topic does not exist yet」（HTTP 200 但正文为不存在提示），**不能作为引用**。

**⚠ 不可把 option 175 当成唯一的 iPXE 识别法。**"是不是 iPXE 客户端"至少有三种互不等价的判据，且它们在真实客户端上**并不一致**：

| 判据 | 表达方式 | 已知限制 |
| --- | --- | --- |
| option 77 user class 含 `iPXE` | `--dhcp-userclass=set:ipxe,iPXE` | iPXE **不保证**在每条 DISCOVER 里都发 user class；取决于构建与链路阶段 |
| option 175 存在 | `--dhcp-match=set:ipxe,175` | 只有 iPXE 会发，但同样取决于是否配置了 175 封装与阶段 |
| option 60 前缀 `PXEClient` | `is_pxe_client()`（[rfc2131.c:2582](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2582>)） | 这是 **PXE 固件**标志，iPXE 通常**也**发它，无法区分"还在固件"与"已进入 iPXE" |

分离式实测（[记录 §5.2](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md#L180-L192>)，本轮作者复跑一致）给出的具体反例：**client 只发 user class `iPXE`、不发 option 175 时，dnsmasq 仍返回 `undionly.kpxe`（legacy chainload 文件），而不是真启动脚本**——即 user class 判据在该路径下**失效**，会造成无限的"再次 chainload"循环。因此 Loimi 的启动协调必须以**多个可选判据 + 显式优先级 + 冲突诊断**建模，而不是把某一个 option 号固化成"iPXE 标志"。

**结论不变：**dnsmasq 不提供架构→文件映射，也不区分"是否已经进入 iPXE"，这些必须由配置者在 option 层自行拼出。Loimi 若承诺该分流，是**新实现**（可参照上述第一方拓扑），但不要把 dnsmasq 当实现证据。

### 3.6 `--dhcp-option-pxe` 的 `pxemode`：机制已实测确认，**规范意图仍为 U**

**S + W。原记为 U 的问题已由报文回答，但"是否上游 bug/是否违背 man page"仍是 U。**`pxe_ok()` 的三档语义写在注释里：`0`=不发、`1`=发、`2`=只发 pxe 选项（[dhcp-common.c:132-147](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L132-L147>)）。两处调用传的第三参数不同：

| 调用点 | 传值 | 非 PXE 客户端（`pxe_arch == -1`）的结果 |
| --- | --- | --- |
| proxy 分支 [rfc2131.c:981](</home/vcup/projects/dnsmasq/src/rfc2131.c#L981>) | 常量 `2` | 不影响（该分支只对 PXE 客户端可达） |
| 普通应答 [rfc2131.c:2933](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2933>) | `pxe_arch != 1` | `-1 != 1` 为真 → 传 `1` → **允许** pxe 选项 |
| 对照：同一函数内的 tag 过滤 [rfc2131.c:2636](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2636>) | `pxe_arch != -1` | `-1 != -1` 为假 → 传 `0` → **禁止** |

**W：机制已用报文验证（`harness/dnsmasq/cases/pxemode-encap-experiment.py`，16 用例，作者本轮运行 3 次，每次 `cases=16 mismatches=0 errors=0`；迁移后复跑 1 次，同样 16/16）。** 构建来源改为只读挂载的树外构建，哈希与迁移前一致。该实验相对本文上一版的静态模型补了两个上游事实，二者都已**独立复核**：

1. `--dhcp-option-pxe` **不**置 `enable_pxe`：全树 `daemon->enable_pxe = 1` 仅 [option.c:4455](</home/vcup/projects/dnsmasq/src/option.c#L4455>)、[option.c:4530](</home/vcup/projects/dnsmasq/src/option.c#L4530>) 两处（`--pxe-prompt`、`--pxe-service`）。只配 `dhcp-option-pxe` 时 `enable_pxe == 0`，`pxearch` 因此恒为 `-1`（声明 [rfc2131.c:84](</home/vcup/projects/dnsmasq/src/rfc2131.c#L84>)，唯一赋值 [rfc2131.c:961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L961>) 在 `enable_pxe && is_pxe_client()` 块内）。
2. 于是两处调用在 `enable_pxe == 0` 时退化成常量：`handle_encap(..., -1 != 1)` = 真 → 允许；`option_filter(..., -1 != -1)` = 假 → 禁止。**封装路径与非封装路径因此结论相反。**

**W：实测结果（送 16 个用例各一条 DISCOVER，判定依据是 OFFER 里 option 175 子选项 190 / option 193 的有无）：**

| 分组 | 用例 | 客户端 | 观察 |
| --- | --- | --- | --- |
| `enable_pxe=0`（只配 `dhcp-option-pxe`） | B1 | **非 PXE**，option 55 含外层 175 | 子选项 **出现** |
| | B2 | **非 PXE**，**完全不发** option 55 | 子选项 **出现** |
| | B3 | 非 PXE，55 不含 175 | 缺席 |
| | B4 / B5 | PXE arch 0 / arch 1 + opt60 | 出现 |
| | B6 / B7 | 非封装 `193`，非 PXE / PXE arch 0 | 缺席（**非封装路径正确**） |
| | B8 / B9 | tag 未命中 / 命中（发 175） | 缺席 / 出现 |
| | B10 | 对照：普通 `dhcp-option=encap:…` | 出现 |
| `enable_pxe=1`（追加 `pxe-service`） | C1 | **非 PXE**，55 含 175 | **出现** |
| | C2 / C4 | PXE arch 0 / arch 2 | 出现 |
| | **C3** | **PXE arch 1（PC98）+ 正确 opt60** | **缺席** |
| | C5 / C6 | 非封装 `193`，PXE arch 0 / 非 PXE | 出现 / 缺席 |

**最窄结论（已从"可能"升级为"实收"）：**在**这一个构建**上，只要 tag 命中、且客户端 option 55 请求外层号**或**完全不发 option 55，`--dhcp-option-pxe=encap:<外层>,…` 的**封装子选项会发给非 PXE 客户端**；而 man page 写的是 "only sent in reply to PXE clients"（[man:1431-1434](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1431-L1434>)）。非封装形式（B6/C6）符合文档。

**W 的第二个独立发现：arch 1（PC98）是真实的漏发。** C3 是一个 `PXEClient:Arch:00001` 的客户端、`enable_pxe=1`、tag 也满足，却拿不到 pxe-only 选项——因为 `pxe_arch != 1` 在 `pxe_arch == 1` 时恰为假。**这只能说明"arch 1 在该路径上被当作非 PXE"；不能说明上游为什么用字面量 `1`、也不能说明真实 PC98 固件会遇到什么。**

**仍然是 U 的三件事（不要越界）：**

- **不写成"上游 bug"。** 观察到的是行为与 man page 措辞不一致；措辞是否有意涵盖封装形式、`1` 的历史含义都未考证，也未提 issue、未提 patch、参考树未改。
- **不外推到其他版本/构建。** 只测 `123ea6d6…`（`no-ID`、`no-DNSSEC`、`no-nftset`）；`enable_pxe` 的两处赋值与 `!= 1`/`!= -1` 这一对只在这一个 checkout 里读过。
- **不说明任何真实固件后果。** 客户端是合成帧生成器；option 93 只用了 0–9，option 60 只用了 `PXEClient:Arch:0000N:UNDI:003000` 形式；`dhcp-pxe-vendor` 覆写未测。

**方法学价值（比结论更重要）：**这个案例说明"两处调用传参不一致"的静态疑点**必须**连同"外层开关是否被置位"一起看——若只读 `pxe_ok` 的两个实参，会得出"非 PXE 客户端一定拿不到"或"一定拿得到"两种都会错的结论。同理，任何"按名字判断属性"的结论（如"这是 PXE-only 选项"）都必须落到"哪一个 socket / 哪一条函数路径 / 哪个开关状态"。

### 3.7 本轮实测：范围、环境与可复现性

**W。本节是"我跑了什么"的账，供审计核对，不引入新结论。**

| 项 | 内容 |
| --- | --- |
| 执行者 | 本文作者（本轮）。与上一版"仅有限引用他人记录"不同，**这一版的报文结论都由作者本人在本机容器内运行得到** |
| 环境 | Arch Linux rolling，内核 `7.3.5-arch1-1`（容器共享宿主内核），uid 0，默认 netns 无 `CAP_NET_ADMIN`/`CAP_NET_RAW`；实验一律 `unshare -Urn --map-root-user`（详见 §0 表） |
| dnsmasq 运行方式 | 一律 `-d`/`--no-daemon`：正常降权路径因 `setgroups()` `EPERM` 退出（复现 exit=5，日志 `failed to change group-id to nobody`）。**harness 约束，非缺陷** |
| 已复跑并逐项核对的脚本 | [`harness/dnsmasq/cases/`](</home/vcup/projects/loimi/harness/dnsmasq/cases>)：`matrix.sh`、`matrix2.sh`、`matrix3.sh`、`matrix8.sh`、`matrix9.sh`、`matrix10.sh`、`probe-timing.sh`、`probe4011.sh`、`probe4011b.sh`、`pxemode-encap-experiment.py`、`dhcpv6/{00,10,20,30}-*`。**构建来源改为只读挂载的树外构建，哈希与迁移前一致。****复跑不等于结论照抄**：`probe4011b.sh` 仍失败，但查明原因是探针前提不成立（§3.8），因此没有沿用记录里"4011 二次交换未完成 = 能力边界未知"的表述，而是把失败拆成三条可验证前提 |
| 另补的针对性探针 | option 61 列表/通配匹配、option 93 多值顺序、4011 二次交换（含 UDP 端口实验）、ORO 缺席/空/有值三态、`no-ping` 时延 A/B、两服务器**不同** server-id 对照（§3.9）。其中 4011 二次交换与"不同 server-id"对照现已进入仓库用例（[`cases/probe4011.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/probe4011.sh>)、[`cases/matrix10.sh --distinct-id`](</home/vcup/projects/loimi/harness/dnsmasq/cases/matrix10.sh>)）；option 61 列表/通配匹配与 option 93 多值顺序两项仍只有正文描述的做法、**没有**可复跑脚本，引用时按"方法可照做、非仓库资产"处理 |
| 两份实验记录 | [DHCPv4/PXE 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md>) 与 [DHCPv6 实验记录](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcpv6-experiments.md>)。两份记录在本轮都已带修订说明（RECORD §1 明写"初版写抓包不可用…错误"；EXPERIMENTS §4 明写 `ip netns add` 失败不等于多 netns 不可用），并已把 `§5.4` 收窄为"特定配置的观察、因果变量未隔离"。**本文一律引用这两份的当前版本**；它们的旧结论（无 CAP_NET_RAW、抓包不可用、两服务器必然冲突）**不再引用** |
| 构建可复现性 | 在干净副本上重跑 `00-setup-dnsmasq.sh` 得到 `49008f26…`；在其 `COPTS` 上补 `-DNO_ID` 重编得到 `123ea6d6…`（与 DHCPv4 实验构建逐字节相同）。两个哈希可在本机重现 |
| 未跑（仍为 U） | 本篇这一批未跑：TFTP 传输与超时、DNS 转发/缓存/DNSSEC/权威、DHCPv4 relay、DHCPv6 relay、RA/SLAAC 的实际报文、有状态 `IA_NA`、租约文件格式、`--leasequery`、ipset/nftset、dbus/ubus、真实 PXE ROM / UEFI 固件、`dhcp-pxe-vendor` 覆写、arch 0/1/2/6/7 以外的架构。其中 TFTP、DNS 角色、DHCPv4 relay、RA 与有状态 DHCPv6 已由同日后续批次补跑（见上面三篇实验记录）；**DNSSEC、DHCPv6 relay、真实固件、`--leasequery` 之外的租约文件细节**仍为 U |

**为什么强调"复跑"而不是"引用"：**上一版把实验记录当作他人产物只做核对。本轮作者本人执行，因此可以：
①对同一现象给出多次运行计数（例如 §3.6 的 3/3 次、§3.9 的 20/20 与 8/8）；
②用新探针回答记录里标注为"未完成"的项（4011，§3.8）；
③发现并修正记录中的过强表述（多 netns、抓包、CAP 可用性）。
但**这不等于**该实验已覆盖全部能力：见上表"未跑"一栏。

### 3.8 4011 二次交换：合成报文可以完成，但有三个硬前提

**W。**这是上一版标为 U 的项，本轮补测。配置：`dhcp-range=192.168.50.0,proxy` + `pxe-service=x86PC,"Boot",undionly.kpxe`；服务端在宿主 ns 的 veth 上，客户端在子 ns（`unshare -n`）里，`ciaddr` 设为同网段的 `192.168.50.77`。

**流程与实测：**

| 阶段 | 报文 | 结果 |
| --- | --- | --- |
| 1 | 客户端 DHCPREQUEST（msgtype 3）发往 **UDP/4011**，option 60 `PXEClient:…`、option 97 client-machine-id、option 43 内嵌子选项 71（boot item `type=32768, layer=0`） | 日志 `PXE(veth-s) 192.168.50.77 … undionly.kpxe`、`bootfile name: undionly.kpxe`、`next server: 192.168.50.1` |
| 2 | 服务端回应 | **DHCPACK**，`file=undionly.kpxe`、`siaddr=192.168.50.1`、option 43 = `47 04 80 00 00 00 ff`（把客户端 boot item 原样回显），**无 option 67** |
| 3 | 送达地址 | 请求由客户端自己的 **UDP/4011 socket** `sendto(192.168.50.1:4011)` 发出，回包到达同一 socket（`from ('192.168.50.1', 4011)`）；连续 2 次运行结果一致 |

**三个硬前提（前两个缺一个就没有应答，且日志通常只到 `vendor class:` 一行）：**

1. **`ciaddr` 必须落在 proxy 网段内。**判定是 `is_same_net(mess->ciaddr, context->start, context->netmask)`（[rfc2131.c:916](</home/vcup/projects/dnsmasq/src/rfc2131.c#L916>)）；`ciaddr=0.0.0.0` 时直接 `return 0`（[rfc2131.c:919](</home/vcup/projects/dnsmasq/src/rfc2131.c#L919>)）。实测：ciaddr 为 `0.0.0.0` → 无任何应答。
2. **boot item 的 `type` 必须等于某个 `pxe-service` 的编号。**`service->type == type`（[rfc2131.c:911](</home/vcup/projects/dnsmasq/src/rfc2131.c#L911>)）。`pxe-service` 未写显式编号时，编号从 `boottype = 32768` 起按配置顺序自增（[option.c:4467](</home/vcup/projects/dnsmasq/src/option.c#L4467>)、[option.c:4504](</home/vcup/projects/dnsmasq/src/option.c#L4504>)）。实测：`type=0` → 无应答；`type=32768` → ACK。**这是配置者最容易踩的坑：客户端的 boot item 编号必须与服务器菜单项的自动编号对上。**
3. **接收侧端口必须等于请求的源端口。**`pxe_fd` 分支只改 `dest.sin_addr = ciaddr`，**不改端口**（[dhcp.c:397-402](</home/vcup/projects/dnsmasq/src/dhcp.c#L397-L402>)）；`dest` 的端口来自内核填回的请求源端口。实测：用同一 UDP/4011 socket 向服务端 `192.168.50.1:4011` `sendto` → 回包到达同一 socket（源端口 4011）。把接收 socket 绑到 **68**、而请求源端口是 4011 时收不到——这与 §3.8 前提 1/2 是**两个独立**的失败点。

**上一版为什么记录成"4011 完全无应答"：**上一版的探针（`probe4011b.sh`）同时踩了前提 1 与前提 2——`ciaddr` 默认 `0.0.0.0`（直接 `return 0`），boot item 用的是 `type=0`（无匹配 `pxe-service`，也 `return 0`）。日志里只留下 `vendor class:` 一行，看起来像"服务器没反应"。**所以那条记录反映的是探针前提不成立，不是 4011 的能力边界**；但它也**不能**反过来证明"真实固件一定能走通"，因为真实固件的 ciaddr/boot item 取值本文没有任何观测。

**必须随附的限定：**

- **这不是 RFC 4578 §2 / PXE 规范的合规检验。**它只证明 dnsmasq 在这条分支上按上述条件应答；不证明 option 43 子选项 71 的语义、不证明 layer 编号规则、不证明真实固件会走这条路径。
- **BIS 分支未测**：`layer & 0x8000` 会直接记录 `PXE BIS not supported` 并返回（[rfc2131.c:902-905](</home/vcup/projects/dnsmasq/src/rfc2131.c#L902-L905>)）。本轮发送的 layer 恒为 0。
- **真实 UEFI 客户端的行为仍为 U**：真实固件是否在 phase 1 之后、以什么源端口、带不带 option 97、用什么 boot item 编号来敲 4011，本文没有任何观测。
- 4011 在 `enable_pxe == 0` 时**根本不 bind**（§3.1 实测 `ss` 输出），所以"配了 `dhcp-option-pxe` 就期待 4011 可用"是错的。

### 3.9 两个地址分配者在同一段：NAK+ACK 只出现在共用 server-id 的配置里

**W。**记录里 §5.4 的"NAK + ACK 矛盾"复现稳定（20/20；构建来源改为只读挂载的树外构建，哈希与迁移前一致），但该记录自述缺少**对照**（不同 server-id 会怎样，见其 §6/§7）。本轮补了对照，因此可以把结论收窄到一个具体配置条件。

**实验 A：两个 dnsmasq 绑同一接口、同一接口地址（⇒ 同一 server-id）、地址池不相交。**复跑 `matrix10.sh`：

```
runs=20
  offer1             0    0.0%
  offer2            20  100.0%
  ack               20  100.0%
  nak               20  100.0%
  contradiction     20  100.0%
```

单次过程（`matrix9.sh` 输出）：一个 DISCOVER 收到 **2 个 OFFER**（`192.168.50.109`、`192.168.50.177`），**两个 OFFER 的 option 54 都是 `192.168.50.1`**；客户端按 RFC 2131 §4.3.2 只能靠 server identifier 选择，两个相同 ⇒ REQUEST 无法表达选的是谁；两个服务器都处理该 REQUEST，一个回 `DHCPNAK … "address not available"`（option 56），另一个回 `DHCPACK`。**同一 xid 上 NAK 与 ACK 并存。**

**实验 B（本轮新增的对照）：两个 dnsmasq 在同一 L2 段、server-id 不同、地址池不相交。** 拓扑用 Linux bridge + 三对 veth（两个服务器各接一个 IP：`192.168.50.1`、`192.168.50.2`；客户端在第三口）。8 轮：

```
runs 8
  offer1 0 | offer2 8 | ack 8 | nak 0 | both 0 | none 0
server ids seen: {'192.168.50.1', '192.168.50.2'}
```

即：**仍然收到 2 个 OFFER（两个 server-id 都出现：`192.168.50.1` 与 `192.168.50.2`），REQUEST 之后只观测到 1 个 ACK，NAK 计数为 0。**（本轮只统计了客户端收到的报文，**没有**去核对"未被选中的服务器是否记录了该 REQUEST"——那需要读它的日志，未做。）

**一个容易做错的对照：**仓库里的 `matrix8.sh` 看似是"不同 server-id"的实验——它给同一接口加了 `192.168.50.1` 和 `192.168.50.2` 两个地址——但实测两个 OFFER 的 option 54 **都是 `192.168.50.1`**，所以它**不是**有效对照。要在同一段上得到可区分的 server-id，必须让两个实例各绑**不同接口/不同地址**（本轮用 bridge + 两对 veth 才做到）。这条也说明：光看脚本里"配了两个服务器"不能推断它测到了什么。

**这张对照的效力边界：**它只比较了两种配置（共用 vs 可区分 server-id，其余不变），因此只能断言"这两种配置的行为不同，且变化的变量是 server-id 是否可区分"；**不足以**证明 server-id 是"必要条件"——池重叠、两服务器持同一地址、多 relay 等变量都未动。

**结论（收窄后）：**

> 在这套 harness 里，**共用 server identifier + 地址池不相交**足以稳定产生"同一 xid 上 NAK 与 ACK 并存"（20/20）；把 server identifier 改成不同**并**保持地址池不相交时，该矛盾未出现（8/8 单 ACK）。因此"单一地址 owner"仍是硬约束，但**"两个地址服务器 ⇒ 必然冲突"是过强的说法**——冲突的可观察形式取决于 server identifier 是否可区分。

**仍然不是结论的部分（U）：**

- **不是用户现场诊断。**用户部署的版本、配置、拓扑、日志始终未知；这是隔离环境里构造的类比。
- **地址池重叠的变体未测。**"池重叠 + 不同 server-id"会怎样，本文没有数据。
- **真实固件遇 NAK+ACK 的行为是推断**（依 RFC 2131 客户端逻辑），没有在硬件上观察。
- 实验 B 现已作为仓库用例提供：[`cases/matrix10.sh --distinct-id`](</home/vcup/projects/loimi/harness/dnsmasq/cases/matrix10.sh>)（`bridge + 两对 veth + 每服务器一个接口地址`，8 轮）。它仍是**同一脚本的另一条臂**，与"共用 server-id"臂共用同一个循环客户端与同一套统计，因此不能与 `matrix8.sh`（无效对照）混为一谈。**构建来源改为只读挂载的树外构建，哈希与迁移前一致。**
- 20/20 与 8/8 都是**配置决定**的结果，不是统计意义上的概率；不要读成"100% 会发生"的现场预测。

### 3.10 时延：`no-ping` 的 A/B 差约 3 s，但归因到具体分支仍为 U

**W。**同一客户端、同一空池，只切换配置里的 `no-ping` 一行，实测 DISCOVER→OFFER：`no-ping` 臂 **0.000 s**，默认臂 **3.004 s**（[`cases/probe-timing.sh`](</home/vcup/projects/loimi/harness/dnsmasq/cases/probe-timing.sh>) 的 A/B 两臂；迁移后复跑：`default` 臂 3003.3/3007.2/3003.8 ms、`no-ping` 臂 0.2/0.3/0.3 ms，与记录量级一致）。**构建来源改为只读挂载的树外构建，哈希与迁移前一致。**

源码侧只能说到：地址分配时会走 `do_icmp_ping()`（[dhcp.c:769](</home/vcup/projects/dnsmasq/src/dhcp.c#L769>)），等待常量 `PING_WAIT 3`（[config.h:42](</home/vcup/projects/dnsmasq/src/config.h#L42>)）。**未做的归因**：没有仪器化去确认走了哪条分配分支、`PING_CACHE_TIME` 缓存命中时是否仍等、ARP 已热时的真实延迟。因此"3 s 是 ping 路径造成"只是 A/B 一致 + 常量吻合，**不是**逐分支证明。真实拓扑下的量级仍为 U。

## 4. 最小兼容路径（D）

**D。**按"能继续给现有 PXE/iPXE 客户端供网"排序，最小兼容集的顺序应是：

1. **地址服务不退化 + 单一地址 owner**：DHCPv4 租约/静态登记/option 55 与 force 差异/NAK 语义（§2.2）。这是 PXE 客户端**第一步**就要的能力，缺它后面全无意义。**这不是可选项**：§3.9 显示，两个地址分配者共用同一 server identifier 且地址池不相交时，同一 xid 上稳定出现 NAK+ACK（20/20），客户端的唯一判别依据（option 54）失效；把 server identifier 改成可区分后该矛盾未出现（8/8 单 ACK）。因此"单一地址分配 owner"是资源协调层的硬约束，但**不要把它写成"两个服务器必然冲突"**——可观察形式取决于 identifier 是否可区分，池重叠变体未测。
2. **bootfile 字段应答**：`--dhcp-boot` 等价物——`file`/`sname`/`siaddr` 三个字段 + option overload 开关（§2.4）。可覆盖"传统 PXE 直接下 NBP"和"iPXE 已进入后二次取 script"两类最常见场景。
3. **TFTP 只读交付**：与 DHCP 完全解耦的独立状态机 + 权限/路径限制 + 独立成功/失败/超时记账（§2.5）。没有它，第 2 步只是给了个拿不到的路径。
4. **PXE/ProxyDHCP 协调**：4011 监听、`PXEClient` vendor 识别、菜单、`--dhcp-option-pxe` 的"只给 PXE"语义、UEFI 重定向（§3.1–3.3）。这是"完整 PXE"与"能启动"的分界。**§3.8 的实测给了三条必须写进合同的硬前提**：① 4011 只在 PXE 角色启用时 bind；② boot item 的 `type` 必须与 `pxe-service` 的编号对上（自动编号从 32768 起）；③ 回包发往 `ciaddr:请求源端口`，接收方端口必须与源端口一致。**同时必须给出 ProxyDHCP 与 iPXE `no-pxedhcp`(176) 的互斥诊断**——iPXE 第一方文档明确二者不能同时用（§3.5）。注意"只给 PXE"在参考实现上**并不成立**（§3.6 的 W），Loimi 若承诺该语义，是修正而非照搬。
5. **relay 角色**：只有在现场确实存在外部 DHCP server 时才必需；且必须与"本机 server"做接口级互斥（§2.6、§3.2）。
6. **DHCPv6 启动（RFC 5970）与 iPXE 分流**：参考实现无专门逻辑（但可手工配置拼出，§3.4）；若 Loimi 要做成"按架构自动选 + 有序回显"，属**新增语义**，需在矩阵里标明是"参考可手工配置、Loimi 提供结构化能力"，避免审计时误判为漏项或误判为纯新增（§3.4、§3.5）。

跨步骤的**硬约束**（D）：

- 每个结果分账：`address_reply`、`boot_decision`、`artifact_delivery`、`client_execution`。dnsmasq 的 `metrics.c` 已有 `bootp`/`pxe`/`dhcp_*` 分离计数可作参照，但它是进程内累计，不满足"按请求追溯"；Loimi 需按 revision + 输入快照记账。
- **iPXE 判据必须多值且带优先级**，不能固化为单一 option 号（§3.5 表 + [记录 §5.2](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md#L180-L192>) 的 iPXE 反例）；"只发 user class 无 175"这类客户端会拿到 legacy chainload 文件，属静默错误，必须能在决策输出里说明"命中了哪条判据"。
- 配置更新通道要区分三档（§2.7）：**重启才生效**的全部配置、**SIGHUP 重载**的 hosts/ethers/dhcp-hosts(opts)file、**inotify 自动**的 `*dir`。把三者合并成"热重载"会同时错报能力和错报失败。
- 显式失败优先于静默忽略：dnsmasq 对服务端保留 option 是**静默跳过**（[rfc2131.c:2878-2894](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2878-L2894>)），而 requirements 要求"option 编码错误显式失败"（[requirements:29](</home/vcup/projects/loimi/docs/requirements.md#L29>)）。Loimi 应选择后者，并记录这是**有意的行为差异**。§3.4 的 W 给了这条要求的具体靶子：`option6:61,0x0007`、`option6:61,00`、`option6:62,01` 三种"语法通过但字节不合规"的输入在参考实现里都能直达客户端。

## 5. 尚未覆盖 / 明确不支持（本 commit）

**S（阴性或缺失）。**下列各项在本 commit 中未发现**专门**实现，或只有常量而无逻辑。注意："没有专门实现"**不等于**"无法通过通用配置拼出"——如 DHCPv6 59–62 所示（§3.4），通用 `option`/`dhcp-match` 机制常常能覆盖一部分行为。**未标注 W 的行均为静态检索的阴性结果，不是运行时证明**；标注 W 的行也只到"这一构建的合成报文"，不等于规范判定。

| 项 | 证据 |
| --- | --- |
| DHCPv6 启动选项 61/62 的**专用**处理（自动按架构选文件、按客户端请求裁剪、列表排序、要求回显、长度校验） | 无专门宏/分支；但可经 `option6:61/62` 手工发送、`dhcp-match` 可匹配（§3.4）。**缺的是结构性语义，不是发送能力**。W 实测：61 按配置原样发（含奇数长度）、不回显客户端子集、`0x0007` 会变成 6 个 ASCII 字节 |
| DHCPv6 AUTH（option 11）处理 | 仅常量 [dhcp6-protocol.h:46](</home/vcup/projects/dnsmasq/src/dhcp6-protocol.h#L46>)，无使用 |
| DHCPv6 TLS / STARTTLS（RFC 7653）、4o6（RFC 7341）、DHCPv6 leasequery（RFC 5007） | 全树检索无命中 |
| PD 排除前缀（RFC 6603 `OPTION6_PD_EXCLUDE`） | 无定义，**U** 待确认是否有其他表达 |
| PXE BIS | 记录错误并拒绝 [rfc2131.c:900-905](</home/vcup/projects/dnsmasq/src/rfc2131.c#L900-L905>) |
| iPXE chainload/架构→文件映射/`no-pxedhcp` | 无命中（§3.5） |
| HTTP 启动资料服务端 | 无 HTTP server（§2.1 末行）。RFC 5970 §5 明确推荐 HTTP；该"交付"角色 dnsmasq 不提供 |
| 加密 DNS 监听（DoH/DoT） | 无命中 |
| TFTP 写入 | 明确拒绝 [tftp.c:366-367](</home/vcup/projects/dnsmasq/src/tftp.c#L366-L367>) |
| RADIUS / 802.1X / NAC | 无命中（**按检索推断，非全库形式化证明**） |
| 多架构 option 93 列表的完整处理 | 只取首个值 [rfc2131.c:959-961](</home/vcup/projects/dnsmasq/src/rfc2131.c#L959-L961>)（§3.3）；W 实测：`93=[0,6]` 与 `93=[6,0]` 走不同分支 |

## 6. 待查清单（明确未做，后续可补）

**U。**以下都是**本轮仍未**核查的，不要当成已有结论。**注意本节与上一版的区别**：运行验证、`--dhcp-option-pxe` 报文、DHCPv6 59–62 的实际 Reply、4011 二次交换这四项**已在本轮完成**（见 §3.4、§3.6、§3.8、§3.7 的账）；TFTP 交付、DNS 角色、DHCPv4 relay 三项由同日后续批次完成并各有专篇（逐项见下面第 2–4 条）。因此它们已从"未做"移出；剩下的是真正没做的。

1. **编译配置**：§0 的默认开关是 `src/config.h` 的源码默认，而两个实验构建都是手工 `COPTS`。用户实际发行的 dnsmasq 是否开 `HAVE_DNSSEC`/`HAVE_NFTSET`/`HAVE_DBUS`/`HAVE_CONNTRACK` 仍未知；**实验构建明确关了 DNSSEC/nftset/dbus/conntrack**，所以任何实测都不能说明这些特性。
2. **TFTP 交付**：**已由 [TFTP 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>) 闭合主体**（45 用例，`tftp_request()` 之后的实际传输、OACK 协商 blksize/tsize/timeout/windowsize、超时与 `ERR_TID` 路径均有报文）。仍为 U：真实固件读盘、跨 NAT、大文件块号回绕、服务端磁盘读失败、`netascii`、IPv6 传输、串号与单端口不可靠的**机制**（见该文 §5）。§2.5 表格的 S 仍指源码阅读级别。
3. **DNS 侧**：**已由 [DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §5 闭合主体**（转发、缓存 TTL 递减、负答四条路、stale、localise-queries、rebind、权威与 AXFR 准入、0x20、EDNS add-mac/add-subnet、forward 满槽均有报文）。仍为 U：DNSSEC 全部路径（实验构建不含 `HAVE_DNSSEC`）、`--max-tcp-connections` 真满槽、`auth-zone` 子网与反向区自动生成、`ra-names` 的 DNS 侧、EDNS Cookie/NSID/Padding、NSEC3 覆盖与 `CNAME_CHAIN`=10 的实际效果。
4. **relay**：**DHCPv4 已由 [relay/租约/脚本实验](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>) §3.1–§3.5 闭合主体**（giaddr、hops、回包端口 67、option 82 三态、split 剥离、`--dhcp-proxy`、同接口双 OFFER、首条延后丢失）。仍为 U：真实 relay 硬件与二级 relay、多跳、首条丢失的机制、**DHCPv6 relay 的 giaddr 类拓扑**（v6 relay 报文证据见 [DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §4.1–§4.4，但只有一跳）。
5. **RA/SLAAC**：**已由 [DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §4.5–§4.10 闭合主体**（C1–C8 共 12 例 60 断言：M/O/A 位与五种模式、prefix、RDNSS/DNSSL、`ra-param` 四参数、零寿命撤销）。仍为 U：`router_lifetime` 在"只剩旧前缀"时归零、`ra-names` 的 DNS 侧效果、RA 与 SLAAC 在真实 `accept_ra=0`/`forwarding=1` 拓扑下的撤销行为（userns 内改不了 sysctl）。
6. **有状态 DHCPv6**：**已由 [DHCPv6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) §3 闭合主体**（A1–A10 共 10 例 57 断言：SOLICIT→ADVERTISE→REQUEST→REPLY 全链、寿命钳制、RENEW/REBIND、RELEASE/CONFIRM/DECLINE、池耗尽、DUID 持久化、分配确定性）。仍为 U：`IA_TA`/`IA_PD`（只测了 `IA_NA`）、`--dhcp-rapid-commit`、`--dhcp-authoritative` 对 REBIND 建租约的影响，以及"地址分配 + boot option 同包"的组合（实验全用 `ra-stateless`）。
7. **租约文件**：`lease_update_file()` 的恢复语义、`--leasequery` 附加字段、跨版本兼容（man 警告 2.92 前后互读可能出问题，[man:1443-1453](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1443-L1453>)）未逐字段读，也未做"杀进程再启"的恢复实验。
8. **配置解析的完整错误面**：195 类选项只抽样读了 boot/tftp/relay/pxe 段落；DHCPv6 range/RDNSS/ipset/nftset/auth-zone 未逐项展开。已知的一个**静默通过**例子：`option6:61,0x0007` 语法 OK 但发出的是 6 个 ASCII 字节（§3.4）。
9. **真实客户端**：全部 DHCPv4/v6 报文都是 Python 合成帧/手工报文。**没有任何真实 PXE ROM、UEFI 固件、iPXE 二进制、`dhcp6c`/NetworkManager 参与过**。"客户端会接受这些字节"一律是推断。
10. **未执行的验收向量**：不建议把本文任何一条当作"已通过"。§3.1–3.3、§3.6、§3.9 有本轮 W 支持（但限于合成帧 + 单一构建 + arch 0/1/2/6/7）；§3.4 的 W 只到 stateless Information-Request/SOLICIT；全部结论仍需真实报文与真实客户端向量后才能进 `docs/acceptance.md`。
11. **与 Landscape/dae 的三方交叉对账**：本文只做 dnsmasq 侧；三方重叠（DNS 上游选择、DHCP options、TFTP/DNS listener 端口独占、TC 旁路）仍需按[集成核查](</home/vcup/projects/loimi/docs/research/ipxe-dhcp-integration.md>)的冲突候选逐条落实。**dae 的 TC/TCX/BPF 丢弃路径本轮仍未验证**（userns 内 `bpf()` map-create 为 `EPERM`，未加载任何 BPF 程序）。
12. **Landscape 的 DHCP 行为**：无 Rust 工具链（`cargo`/`rustc` 都不在 PATH；实验期临时目录里的一份 rustup 安装树只有不可用的代理，且该目录是 tmpfs、已不可引用），`landscape` 的 DHCP 单测**未执行**，仍是静态阅读。
13. **两服务器冲突的剩余变体**：已测"同 server-id + 池不相交"（20/20 NAK+ACK）与"不同 server-id + 池不相交"（8/8 单 ACK）；**池重叠的组合、多网段/多 relay 组合未测**，且真实固件遇 NAK+ACK 的行为是推断。

## 7. 对 Loimi 文档的具体建议（D）

**D。**均为文档层面建议，不涉及代码：

1. `docs/capability-matrix.md` 的 L-LAN-02/L-LAN-03/L-LAN-04 三行，可把"U；未挂载 checkout"更新为"checkout 已读，见[本文](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)"，并把 L-LAN-02 拆成"bootfile 字段应答"与"PXE/ProxyDHCP 协调"两个子能力（依据 §3.1）。
2. DHCPv6 启动选项（RFC 5970 59–62）建议记为"**参考无专门实现、可用通用 `option6:` 手工拼出**"，而非"N/缺失"。若 Loimi 提供按架构自动选择、列表排序与要求回显，这部分属新增语义（依据 §3.4）；不要写成参考实现完全没有该能力。
3. [network design](</home/vcup/projects/loimi/docs/models/network/design.md#L110>) 的 U 段落里"尚未核对其实现语义"可收窄为具体的待查项（本文 §6），并把"HTTP 启动交付"标注为**参考实现没有、需外部/新增**。
4. "配置更新范围"值得单列一条合同：重启/SIGHUP/inotify 三档（§2.7），这是运维侧最容易误报"已热加载"的地方。
5. 新增三条**静默错误类**验收向量（依据 §3.5 表、§3.6、§3.9）：(a) 客户端只发 user class `iPXE` 而不发 option 175 时，系统必须报告"命中判据=user class"且不得回退成 legacy chainload；(b) 同一 xid 出现两个 OFFER 或 NAK+ACK 时必须产生显式冲突诊断，而非静默择一；(c) 配了"仅 PXE"作用域的选项但未启用 PXE 角色时，必须报配置错误或在状态视图里可观察（§3.6 的 `enable_pxe` 耦合），不能静默变成"对所有客户端都发"。
6. **DHCPv6 启动选项的编码要按报文字节验收，不按 `--test` 为 OK 验收。**§3.4 的 W 显示 `option6:61,0x0007` 语法通过却发出 6 个 ASCII 字节，`option6:61,00` 发出的 1 字节也违反 RFC 5970 §3.3。若 Loimi 承诺"option 编码错误显式失败"，这类输入必须拒；这是与参考实现的**有意差异**，应记录理由。

---

参考规范：[RFC 2132](https://www.rfc-editor.org/rfc/rfc2132.txt)、[RFC 4578](https://www.rfc-editor.org/rfc/rfc4578.txt)、[RFC 5970](https://www.rfc-editor.org/rfc/rfc5970.txt)、[RFC 1350](https://www.rfc-editor.org/rfc/rfc1350.txt)、[IANA DHCPv6 参数注册表](https://www.iana.org/assignments/dhcpv6-parameters/dhcpv6-parameters.xhtml)、[dnsmasq 官方 man page（在线版，可能与本地 commit 有差异）](https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html)、[iPXE `howto/dhcpd`（第一方，示例针对 ISC dhcpd）](https://ipxe.org/howto/dhcpd)。注：`https://ipxe.org/howto/dnsmasq` 经实测为不存在页面（HTTP 200 / 「This topic does not exist yet」），本文不引用它。

**本地证据索引（实测资产）：**

| 资产 | 路径 | 本轮用法 |
| --- | --- | --- |
| DHCPv4/PXE 实验记录 | [docs/research/dnsmasq-dhcp-experiments.md](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-experiments.md>) | §3.1/§3.2/§3.5/§3.9/§3.10 的对照与限定；其 §5.4、§8 已收窄为"特定配置的观察" |
| DHCPv4/PXE 场景脚本 | [harness/dnsmasq/cases/](</home/vcup/projects/loimi/harness/dnsmasq/cases>)：`matrix.sh`、`matrix2.sh`、`matrix3.sh`、`matrix8.sh`、`matrix9.sh`、`matrix10.sh`、`probe-timing.sh`、`probe4011.sh`、`probe4011b.sh`、`dhcp-probe.py` | 全部由作者本轮复跑；结果落 `${OUT}`（默认 `/tmp/loimi-dnsmasq-cases/<时间戳>-<case>`，tmpfs，可重建） |
| pxemode 实验 | [harness/dnsmasq/cases/pxemode-encap-experiment.py](</home/vcup/projects/loimi/harness/dnsmasq/cases/pxemode-encap-experiment.py>) | §3.6：16 用例 × 3 次，`mismatches=0 errors=0` |
| DHCPv6 实验记录 | [docs/research/dnsmasq-dhcpv6-experiments.md](</home/vcup/projects/loimi/docs/research/dnsmasq-dhcpv6-experiments.md>) | §3.4：ORO 矩阵、字节编码、61 列表、无长度校验；**引用修订后版本** |
| DHCPv6 脚本 | [00-setup](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6/00-setup-dnsmasq.sh>)、[10-oro-matrix.sh](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6/10-oro-matrix.sh>)、[20-encoding.sh](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6/20-encoding.sh>)、[30-length-pass-through.sh](</home/vcup/projects/loimi/harness/dnsmasq/cases/dhcpv6/30-length-pass-through.sh>) | 作者本轮按序复跑，结果与 DHCPv6 实验记录 §4 一致 |
| 构建产物（树外构建） | `build-dnsmasq.sh --profile dhcpv4pxe` → `/tmp/dmsq-build/dnsmasq`（`123ea6d6…c60cca`）；`--profile minimal` → `/tmp/dmsq-build-min/dnsmasq`（`49008f26…`） | 两者均由只读挂载的树外构建得到，`--version` 与哈希均已复核；`-DNO_ID` 差异已实测确认。**`minimal` 仍编入 DHCPv4/DHCPv6/TFTP，仅用于「无 `NO_ID` 的差分」；v6 结论必须绑定具体用例与行为，不得把 profile 名当隔离依据**。**构建来源改为只读挂载的树外构建，哈希与迁移前一致** |
| TFTP 交付实验记录 | [docs/research/dnsmasq-tftp-experiment.md](</home/vcup/projects/loimi/docs/research/dnsmasq-tftp-experiment.md>)；用例 [cases/tftp-run.py](</home/vcup/projects/loimi/harness/dnsmasq/cases/tftp-run.py>) | §2.5 的 W：45 用例、三次全跑 45/45 PASS，`sha256=123ea6d6…c60cca`；串号/跨客户端泄漏/单端口不可靠见其 §3 |
| DHCPv6 / RA / DNS 角色实验记录 | [docs/research/dnsmasq-v6-ra-dns-experiment.md](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)；用例 `cases/dns-role.py`、`v6-stateful.py`、`v6-relay.py`、`ra-flags.py` | §2.1 的 W（DNS 角色 17 用例 81 断言）与 §2.6 的 v6 relay 报文；同一构建 3 轮全绿 |
| relay / 租约 / 脚本实验记录 | [docs/research/dnsmasq-relay-lease-experiment.md](</home/vcup/projects/loimi/docs/research/dnsmasq-relay-lease-experiment.md>)；用例 `cases/relay-*.sh`、`lease-*.sh`、`script-events.sh`、`alloc-policy.sh` | §2.6 的 W：9 用例 492 CHECK × `--repeat 3`，`sha256=123ea6d6…c60cca`；option 82 三态与双 OFFER 见其 §3/§5 |

**引用这些链接时的边界：**记录是**实验事实**，不是验收结论；脚本能复现的只是"这些字节会被这样发出/接收"，不含任何真实客户端、真实拓扑或规范合规判定。本文所有 W 结论都应连带 §0 的环境表一起引用。
