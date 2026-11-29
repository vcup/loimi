# dnsmasq TFTP 交付报文实验（RRQ / 选项协商 / 路径安全 / 错误面 / 限制）

状态：本轮实验事实记录，**W 类证据**。测量日期 2026-11-25 UTC。所有结论仅来自
[`harness/dnsmasq/cases/tftp-run.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/tftp-run.py>)
在隔离 netns 中的**实际报文**；日志与内核 socket 表为辅助证据，运行时序断言一律以抓到的帧为准。

这不是 Loimi 的实现或验收结论，只是对参考实现 dnsmasq 在**一个固定 commit、一个固定构建**上的可观察行为测量。
**不得**把本文任何结论写成 RFC 1350/2347/2348/2349 合规判定。

**本文补充的是既有研究里整块未闭合的 U。**
[`dnsmasq-capability-map.md` §2.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)
此前明确写着"本节全部为 S（静态阅读），没有任何 W……没有发起过 TFTP 请求、没有做过文件传输"。
本次对那一节逐条发包核对，并**新发现两处静态阅读不可能发现的运行期串号缺陷**（§3.1、§3.2）。

---

## 0. 环境与方法

### 0.1 构建身份（引用任何结论都必须连带此表）

| 项 | 值 |
| --- | --- |
| 源码 | `/home/vcup/projects/dnsmasq`（只读挂载），commit `cf08eeee12b0f76a1259736c7795bfae82e08d2c`，`git describe` = `v2.93test4-11-gcf08eee`，工作树 clean |
| 构建命令 | [`build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>) `--profile dhcpv4pxe --out /tmp/dmsq-build-tftp` |
| COPTS | `-DHAVE_DHCP -DHAVE_DHCP6 -DHAVE_TFTP -DHAVE_SCRIPT -DHAVE_LINUX_NETWORK -DNO_ID` |
| **sha256** | `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` |
| 字节数 | 497696 |
| `--version` | `Dnsmasq version 2.93test4-11-gcf08eee`；`Compile time options:` 含 `DHCP DHCPv6 TFTP … no-DNSSEC no-ID loop-detect inotify dumpfile` |
| 哈希校验 | `build-dnsmasq.sh` 的预置哈希校验通过（exit 0），与 [`harness/dnsmasq/README.md` §3.1](</home/vcup/projects/loimi/harness/dnsmasq/README.md>) 记录一致 |

### 0.2 运行环境

| 项 | 值 |
| --- | --- |
| 容器 | Arch Linux rolling，内核 `7.3.5-arch1-1`（host kernel，容器内 `uname -r`） |
| 默认 netns capability | `CapEff=0x800405fb`：**无** `CAP_NET_ADMIN`、`CAP_NET_RAW`；`ip link add` 报 `RTNETLINK: Operation not permitted`，`AF_PACKET` 报 `EPERM` |
| 隔离手段 | `unshare -Urn --map-user=0 --map-users=0:0:1001 --map-groups=0:0:1001`（**uid 区间映射**，不是 `--map-root-user`） |
| 为什么用区间映射 | 只有把 uid 1000 映射进 userns，才能用 `setpriv --reuid=1000` 起一个**真正的非 root** dnsmasq，从而实测 `--tftp-secure` 的属主匹配分支（§3.4）。`--map-root-user` 下该分支不可达 |
| 非 root 绑 69 | `setpriv --reuid=1000 --inh-caps +net_bind_service --ambient-caps +net_bind_service --bounding-set +net_bind_service`。实测可用；`/proc/sys/net/ipv4/ip_unprivileged_port_start` 在 userns 内只读，故不能靠改 sysctl |
| 拓扑 | `srv0`（服务端，`10.53.0.1/24`）↔ veth ↔ `cli0`（**独立子 netns**，`10.53.0.2/24`，MAC `02:00:00:53:00:02`）。跨客户端用例额外挂 `10.53.0.3/24` |
| 抓包 | 客户端 netns 内 `AF_PACKET`/`SOCK_RAW`/`ETH_P_ALL`；纯 Python 标准库，无 tcpdump/scapy |
| socket 观测 | 读 `/proc/<dnsmasq-pid>/net/udp{,6}`。**不用 `ss -lun`**：传输用 socket 不是 listening 态，`-l` 会漏掉；`-p` 在 userns 内对他进程也常取不到 |
| dnsmasq 启动 | 一律 `-d`（userns 内 `setgroups=deny`，正常降权路径失败退出 5）；日志 `--log-facility=-` 走 stderr 重定向；配置文件写产物目录的普通文件（**不能**用 `/dev/stdin`——那样 dnsmasq 读不到配置且不报错） |
| 产物 | `/tmp/tftp-final{1,2,3}/`、`/tmp/dnsmasq-tftp-*`，全部可丢弃；仓库内只有脚本与本文 |

### 0.3 判据纪律

- 每例输出 `CHECK <case> <PASS|FAIL> <name> <detail>` 与 `RESULT <case> <PASS|FAIL> repeats=N sha=<12位> k=v…`，末尾 `SUMMARY`。机器可读副本落 `<artifacts>/summary.json` 与 `cases.jsonl`。
- **用例写成"记录可观察行为"，不写成"RFC 该怎样"。** 典型：`dotdot_rejected_PERM` 断言的是"观测到 code=2"，不是"这符合 RFC"。
- 断言写错时**改用例、不改结论**。本次过程中有 7 条断言初版写错（例如把 `--tftp-lowercase` 的方向搞反、把 ERROR 源端口默认成 69、把 `--tftp-unique-root` 的回退范围想多了），均已按实测更正并在 §3 记账。
- 同一进程内**连续两次传输会互相污染**（§3.1）。因此凡是要干净的路径/权限判定，用例都改用**每请求一个新 dnsmasq 实例**；这是对被测缺陷的规避，已在用例注释与 §3.1 写明。

### 0.4 复跑方法

```bash
cd harness/dnsmasq
./build-dnsmasq.sh --profile dhcpv4pxe --out /tmp/dmsq-build-tftp     # 期望 sha256 123ea6d6…
python3 cases/tftp-run.py --bin /tmp/dmsq-build-tftp/dnsmasq --list   # 看 45 个用例
python3 cases/tftp-run.py --bin /tmp/dmsq-build-tftp/dnsmasq --all    # 不含 130s 慢例
python3 cases/tftp-run.py --bin /tmp/dmsq-build-tftp/dnsmasq --all --slow
python3 cases/tftp-run.py --bin /tmp/dmsq-build-tftp/dnsmasq --group 3 --repeat 3
python3 cases/tftp-run.py --bin /tmp/dmsq-build-tftp/dnsmasq --case tftp-g1-stale-buffer-crossclient
```

退出码：`0` 全 PASS、`1` 有 FAIL、`2` 环境不足（无法进 userns / `AF_PACKET` 不可用）、`3` 全 SKIP。

**本次实际执行：3 次完整跑（`--all --slow`），每次 45 个用例，45/45 PASS，无 SKIP；单例重跑 2 次（默认）或 1 次（慢例）。**
三次全跑分别落 `/tmp/tftp-final{1,2,3}`，耗时约 5m30s–8m（含 130s 慢例）。逐例 `repeats` 见 §1 表。

> 说明：抓包方向标签在 final2 之后改过一次（从"源 IP == 客户端地址"改为"源 IP == 服务端地址"），
> 目的是让跨客户端用例的帧方向也正确。该改动**不影响任何断言**——唯一读 `wire` 方向的
> `tftp-g2-windowsize` 用的客户端地址恒为 `10.53.0.2`，两种写法等价。`final3` 是最终脚本版本的
> 权威产物；`final1`/`final2` 用于确认结论可重复。

---

## 1. 用例矩阵

`W` = 实测。全部 45 例均在同一构建 `123ea6d6…c60cca` 上执行。

| 组 | 用例（`cases/tftp-run.py`） | 覆盖问题 | repeats | 三次全跑结果 |
| --- | --- | --- | --- | --- |
| G1 | `tftp-g1-basic-512` | ①完整 RRQ 时序、首包、TID、逐块大小、字节一致性 | 2 | PASS×3 |
| G1 | `tftp-g1-tid-per-transfer` | ①连续两次传输的 TID 是否不同 | 2 | PASS×3 |
| G1 | `tftp-g1-large-blocks` | ①5000B 十块传输、末块 < 块大小 | 2 | PASS×3 |
| G1 | `tftp-g1-zero-byte` | ①0 字节文件是否发一个空 DATA 块 | 2 | PASS×3 |
| **G1** | **`tftp-g1-stale-buffer-serial`** | **§3.1 串号：同进程前后两次传输，后一传输首块被前一传输内容顶替** | 2 | PASS×3 |
| **G1** | **`tftp-g1-stale-buffer-crossclient`** | **§3.2 跨客户端串号：B 收到 A 的文件内容** | 2 | PASS×3 |
| G1 | `tftp-g1-stale-buffer-boundary` | §3.1 触发边界（首块大小/0 字节/512 整块/进程重启） | 2 | PASS×3 |
| G1 | `tftp-g1-stale-buffer-trigger` | §3.1 与 `--tftp-no-blocksize`、单端口的关系 | 2 | PASS×3 |
| G2 | `tftp-g2-blksize-1024` | ②blksize 协商：OACK、实际块大小 | 2 | PASS×3 |
| G2 | `tftp-g2-blksize-edge` | ②blksize=8 / 0 / 9999 的钳制 | 2 | PASS×3 |
| G2 | `tftp-g2-noblocksize` | ②`--tftp-no-blocksize` 效果 | 2 | PASS×3 |
| G2 | `tftp-g2-tsize` | ②tsize=0 与 tsize=错值 | 2 | PASS×3 |
| G2 | `tftp-g2-timeout` | ②timeout=3 与 timeout=1000（上限） | 2 | PASS×3 |
| G2 | `tftp-g2-windowsize` | ②windowsize=4 的窗口突发、windowsize=100 的钳制 | 2 | PASS×3 |
| G2 | `tftp-g2-all-options` | ②四选项同时请求时的 OACK 字段与顺序 | 2 | PASS×3 |
| G2 | `tftp-g2-unknown-option` | ②未知选项被忽略、是否仍回 OACK | 2 | PASS×3 |
| G3 | `tftp-g3-path-basic` | ③正常文件/子目录/`../`/反斜杠/绝对路径（root 内、外） | 2 | PASS×3 |
| G3 | `tftp-g3-no-root-absolute` | ③不设 `--tftp-root` 时绝对路径暴露面 | 2 | PASS×3 |
| G3 | `tftp-g3-symlink` | ③root 内符号链接指向 root 外是否跟随 | 2 | PASS×3 |
| G3 | `tftp-g3-secure-root` | ③root 运行时 S_IROTH 规则、`--tftp-secure` 是否改变 | 2 | PASS×3 |
| G3 | `tftp-g3-secure-nonroot` | ③非 root + `--tftp-secure` 的属主匹配 | 2 | PASS×3 |
| G3 | `tftp-g3-unique-root-ip` | ③`--tftp-unique-root`（IP 子目录）与缺失时的行为 | 2 | PASS×3 |
| G3 | `tftp-g3-unique-root-mac` | ③`--tftp-unique-root=mac`（MAC 子目录） | 2 | PASS×3 |
| G3 | `tftp-g3-lowercase` | ③`--tftp-lowercase` 的实际方向 | 2 | PASS×3 |
| G4 | `tftp-g4-notfound` | ④文件不存在：opcode/code/msg/源端口 | 2 | PASS×3 |
| G4 | `tftp-g4-notreadable` | ④文件不可读（root 缺 S_IROTH） | 2 | PASS×3 |
| G4 | `tftp-g4-directory` | ④RRQ 指向目录 | 2 | PASS×3 |
| G4 | `tftp-g4-wrq` | ④WRQ / 坏 mode / 空文件名 / 1 字节包 | 2 | PASS×3 |
| G4 | `tftp-g4-tid-mismatch` | ④TID 不匹配：错误码、原传输是否继续 | 2 | PASS×3 |
| G4 | `tftp-g4-retransmit` | ④不 ACK 时的重传次数与退避 | 1 | PASS×3 |
| G4 | `tftp-g4-client-error-abort` | ④客户端中途发 ERROR：是否停止并记日志 | 2 | PASS×3 |
| G4 | `tftp-g4-abandon-130s`（SLOW） | ④120s 后的放弃日志 | 1 | PASS×3 |
| G5 | `tftp-g5-max-nonsingle` | ⑤`--tftp-max=N` 的实际并发数 | 2 | PASS×3 |
| G5 | `tftp-g5-single-port` | ⑤`--tftp-single-port` 是否真单端口 | 2 | PASS×3 |
| **G5** | **`tftp-g5-single-port-flaky`** | **§3.3 单端口模式成功率与 `Network is unreachable`** | 2 | PASS×3 |
| G5 | `tftp-g5-single-port-max1` | ⑤单端口 + max=1 超限行为 | 2 | PASS×3 |
| G5 | `tftp-g5-port-range` | ⑤`--tftp-port-range` 范围、上限收缩、耗尽 | 2 | PASS×3 |
| G5 | `tftp-g5-mtu` | ⑤`--tftp-mtu` 对 blksize 的钳制 | 2 | PASS×3 |
| G5 | `tftp-g5-no-fail` | ⑤`--tftp-no-fail` | 2 | PASS×3 |
| G6 | `tftp-g6-listen` | ⑥UDP/69 绑定、无 TCP、传输期临时 socket、只读 | 2 | PASS×3 |
| G6 | `tftp-g6-loopback-serve` | ⑥回环上的监听是否真的可服务 | 2 | PASS×3 |
| G7 | `tftp-g7-no-dhcp` | ⑦无 DHCP 配置时 TFTP 独立工作 | 2 | PASS×3 |
| G7 | `tftp-g7-dhcp-plus-tftp` | ⑦同进程 DORA 后 TFTP 交付 | 2 | PASS×3 |
| G7 | `tftp-g7-script-event` | ⑦`--dhcp-script` 的 `tftp` 完成事件字段 | 2 | PASS×3 |
| G7 | `tftp-g7-fail-no-dhcp-impact` | ⑦TFTP 失败对 DHCP 记账的影响 | 2 | PASS×3 |

---

## 2. 逐项实测结果与原始报文摘要

以下每条均为 **W**；构建 sha256 = `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca`。
"重跑"列指该用例在全跑中的重复次数（三次全跑 × 每跑内 repeats）。

### 2.1 ① 基本 RRQ 传输

**W。** `tftp-g1-basic-512`，重跑 2×3。1300 字节文件、无选项请求，客户端抓到的完整序列（`/tmp/tftp-final3` 同构）：

```
c2s  52445->69     RRQ                      t=0.0005
s2c  43316->52445  DATA blk=1 payload=512   t=0.0006
c2s  52445->43316  ACK  blk=1               t=0.0007
s2c  43316->52445  DATA blk=2 payload=512
c2s  52445->43316  ACK  blk=2
s2c  43316->52445  DATA blk=3 payload=276
c2s  52445->43316  ACK  blk=3
```

- **首包是 DATA，不是 OACK**（无选项请求时）。`first_op_is_DATA` PASS。
- **TID 换端口**：服务端从临时端口 `43316` 回包，不是 69。`server_tid_not_69` PASS。
- 块序列 `[1,2,3]`，载荷 `[512,512,276]`，末块小于块大小；收到的 1300 字节 sha256 与源文件逐字节一致。
- 服务端日志同步留痕：`dnsmasq-tftp: sent /…/hello.bin to 10.53.0.2`。
- `tftp-g1-tid-per-transfer`：两次连续传输的 TID 分别为 `50741` / `37286`，**每次都不同**。
- `tftp-g1-large-blocks`：5000B → 块序列 1–10，末块 392 字节。
- `tftp-g1-zero-byte`：0 字节文件 → **恰好一个** DATA blk=1、载荷 0 字节，服务端记 `sent`。

**限定。** 上述只是"此构建在此内核上这样表现"。真实 PXE ROM 的选项顺序、重传时序、`netascii` 行为未测。

### 2.2 ② 选项协商

| 请求 | OACK 实际返回 | 后续 DATA 实际块大小 | 用例 / 重跑 |
| --- | --- | --- | --- |
| `blksize=1024` | `blksize=1024` | 1024, 276 | `tftp-g2-blksize-1024` / 2×3 |
| `blksize=8` | `blksize=8` | 8,8,8,… | `tftp-g2-blksize-edge` / 2×3 |
| `blksize=0` | **`blksize=1`** | 1 字节/块 | 同上 |
| `blksize=9999` | **`blksize=1468`** | 1468 | 同上 |
| `tsize=0` | `tsize=1300` | — | `tftp-g2-tsize` / 2×3 |
| `tsize=12345`（错值） | **`tsize=1300`**（服务端以真实大小覆盖） | — | 同上 |
| `timeout=3` | `timeout=3` | — | `tftp-g2-timeout` / 2×3 |
| `timeout=1000` | **`timeout=255`** | — | 同上 |
| `windowsize=4` | `windowsize=4` | 首块 ACK 前**连发 4 个 DATA** | `tftp-g2-windowsize` / 2×3 |
| `windowsize=100` | **`windowsize=32`** | — | 同上 |
| 四选项同时 | `blksize=1024, tsize=2000, timeout=3, windowsize=2`，**顺序即此** | — | `tftp-g2-all-options` / 2×3 |
| 未知选项 `foo=bar` | **无 OACK**，直接 DATA 512 | 512 | `tftp-g2-unknown-option` / 2×3 |
| 未知 + `blksize=600` | `blksize=600`（只回已知项） | 600 | 同上 |

- **钳制值不是猜的，是源码常量落地的结果**：`blksize` 上限取 `min(packet_buff_sz-4, mtu-32)`；本构建 `packet_buff_sz = 1232+1025+10 = 2267`，减去 4 = 2263，而 `mtu(1500)-32 = 1468` 更小，故 **1468**。`windowsize` 上限 `TFTP_MAX_WINDOW`=32。`timeout` 上限 255。`blksize<1` 抬到 1。
- **`--tftp-no-blocksize`**：请求 `blksize=1024` 被完全忽略，**首包是 DATA**、无 OACK、块大小仍是 512。
- `windowsize=4` 的窗口语义用帧序列验证：第一个"块号>0 的客户端 ACK"之前，服务端连发 `[1,2,3,4]`。

**限定。** 只测了一个窗口大小与一个 ACK 节奏；未测窗口乱序、丢块、`netascii` 与 `windowsize` 的互斥（源码对 `netascii` 直接忽略 `tsize`/`windowsize`）。

### 2.3 ③ 路径安全

**W。** 全部用例每个请求用独立 dnsmasq 实例（避开 §3.1 污染）。

| 输入 | 结果 | 用例 / 重跑 |
| --- | --- | --- |
| `ok.bin`（root 内） | DATA 300 字节，内容正确 | `tftp-g3-path-basic` / 2×3 |
| `sub/deep.bin` | DATA 200 字节 | 同上 |
| `../../etc/passwd` | **ERROR code=2 (PERM)**，msg `cannot access …/root/../../etc/passwd: Permission denied` | 同上 |
| `..\..\etc\passwd`（反斜杠） | 同样 **ERROR code=2**（反斜杠先被转成 `/`，再命中 `/../`） | 同上 |
| 绝对路径、落在 root 内 | DATA 300 字节，**允许** | 同上 |
| 绝对路径 `/etc/hostname` | **ERROR code=1 (FNF)**，msg 显示它被拼成 `<root>/etc/hostname` | 同上 |
| 不设 `--tftp-root` + 绝对路径 | **DATA 220 字节：绝对路径被直接服务** | `tftp-g3-no-root-absolute` / 2×3 |
| 不设 root + 相对名 | ERROR code=1（拼成 `/abs.bin`） | 同上 |
| root 内符号链接 → root 外文件 | **跟随，DATA 260 字节** | `tftp-g3-symlink` / 2×3 |
| root 运行、文件 `0644` | DATA 300 | `tftp-g3-secure-root` / 2×3 |
| root 运行、文件 `0600` | **ERROR code=2**（要求 `S_IROTH`） | 同上 |
| root 运行 + `--tftp-secure`、`0600` | ERROR code=2（同上） | 同上 |
| root 运行 + `--tftp-secure`、`0644` | DATA 300（`--tftp-secure` 在 root 下没有额外收紧） | 同上 |
| **非 root(uid1000)** + `--tftp-secure`、文件属主 1000、`0600` | **DATA 180：允许**（非 root 分支不看 S_IROTH） | `tftp-g3-secure-nonroot` / 2×3 |
| 同上、属主 1000、`0644` | DATA 180 | 同上 |
| 同上、属主 0、`0600` | ERROR code=2 | 同上 |
| 同上、属主 0、`0644`（world-readable） | **ERROR code=2**（secure ⇒ 属主必须是运行用户，即便 world-readable） | 同上 |
| `--tftp-unique-root` + `<root>/10.53.0.2/perip.bin` | DATA 310（IP 子目录生效） | `tftp-g3-unique-root-ip` / 2×3 |
| 同上、请求 `plain.bin`（子目录里没有） | **ERROR code=1**，msg 为 `<root>/10.53.0.2/plain.bin`：**目录前缀不回落**（源码只回退"子目录不存在"这一层，文件名原样保留） | 同上 |
| `--tftp-unique-root=mac` + `<root>/02-00-00-53-00-02/bymac.bin` | DATA 320（MAC 子目录生效，目录名是 `xx-xx-xx-xx-xx-xx`） | `tftp-g3-unique-root-mac` / 2×3 |
| 同上、请求 `plain.bin` | ERROR code=1，msg 含 `02-00-00-53-00-02` | 同上 |
| 无 `--tftp-lowercase`、请求 `Mixed.BIN`（磁盘只有 `mixed.bin`） | ERROR code=1 | `tftp-g3-lowercase` / 2×3 |
| `--tftp-lowercase`、请求 `Mixed.BIN`（磁盘 `mixed.bin`） | **DATA 240** | 同上 |
| `--tftp-lowercase`、磁盘 `Mixed.BIN`、请求 `Mixed.BIN` | **ERROR code=1**（请求被转小写，不再匹配大写磁盘名） | 同上 |

**要点。**

- `../` 拦截是**字符串匹配**（`strstr(namebuff, "/../")`），不做路径规范化；报错消息里带的是未规范化的原始拼接路径。
- **绝对路径在 root 内被允许、在 root 外被拒**，但"root 外"被拒的原因不是策略拒绝，而是它被拼到 root 下自然不存在（code=1 而非 code=2）。**不设 `--tftp-root` 时绝对路径被直接服务**——这是最该盯的暴露面。
- **符号链接被跟随**（`open(O_RDONLY)` 无 `O_NOFOLLOW`），因此 tftp-root 之外的文件可通过 root 内的链接取到。root 与 secure 模式都不阻止这件事。
- root 运行 ⇒ 只看 `S_IROTH`（`0644` 可读、`0600` 被拒）；非 root + secure ⇒ 只看属主（属主是自己时 `0600` 可读、属主不是自己时 `0644` 也被拒）。**两个分支的判据完全不同**，静态阅读容易读成"secure 是额外收紧"，实测是"按 euid 二选一"。
- `--tftp-unique-root` 的目录前缀在子目录缺失时会回退，但**文件名不变**，所以不会回退到 base 目录同名文件。

**限定。** 未测 `--tftp-root=<dir>,<iface>` 的按接口形式；未测并发下的 TOCTOU（源码已用 `fstat` 而非 `stat` 规避 stat→open 竞态，但本次没有构造竞态）。

### 2.4 ④ 失败面

**W。** 均 2×3（`tftp-g4-retransmit`、`tftp-g4-abandon-130s` 为 1×3）。

| 场景 | 实测 ERROR / 行为 | 用例 |
| --- | --- | --- |
| 文件不存在 | opcode **5**，code **1 (FNF)**，msg `file <abs> not found for 10.53.0.2` | `tftp-g4-notfound` |
| 文件不可读（root + `0600`） | opcode 5，code **2 (PERM)**，msg `cannot access <abs>: Permission denied`，**不发任何 DATA** | `tftp-g4-notreadable` |
| RRQ 指向目录 | opcode 5，code **0 (NOTDEF)**，msg `cannot read <abs>: Is a directory` | `tftp-g4-directory` |
| **WRQ** | opcode 5，code **4 (ILL)**，msg `unsupported write request from 10.53.0.2`；**root 内没有创建任何文件** | `tftp-g4-wrq` |
| 坏 mode（`mail`） | code **4**，msg `unsupported request from 10.53.0.2` | 同上 |
| 空文件名 | code **4**，msg `empty filename in request from 10.53.0.2` | 同上 |
| 1 字节包 | **完全无应答**（源码 `recvmsg < 2` 直接 return） | 同上 |
| TID 不匹配（第二个源端口发 ACK） | 冒名端口收到 **code 5 (TID)**，msg `ignoring packet from 10.53.0.2 (TID mismatch)`；**原 TID 传输继续**（随后收到 blk=2、blk=3）；服务端日志留痕 | `tftp-g4-tid-mismatch` |
| 客户端中途发 ERROR code=0 | 服务端停止发送，日志 `error 0 probe abort received from 10.53.0.2`；**不记 `sent`** | `tftp-g4-client-error-abort` |
| 客户端始终不 ACK（观察 20s） | 同一 DATA blk=1 重传 5 次，到达时刻 `0.0, 1.75, 4.76, 8.76, 12.77, 18.77`（间隔 1.75/3.0/4.0/4.01/6.01 s）；此时**无 `sent` 日志** | `tftp-g4-retransmit` |
| 客户端始终不 ACK（观察 132s） | 共 12 个同块报文；约 120s 后日志 `timeout sending <abs> to 10.53.0.2`（`TFTP_TRANSFER_TIME`=120s），**前 20s 才有 `Network is unreachable` 噪声**（见 §3.3） | `tftp-g4-abandon-130s` |

**要点。**

- **错误包不从 69 发出。** `tftp-g4-notfound` 的 ERROR 源端口是临时端口（如 `55625`）。原因在源码顺序：transfer socket 先 `bind` 再解析 RRQ/查文件，所以错误也从该临时 socket 发。这一点静态阅读很容易读反（容易以为"RRQ 都从 69 回"）。**本用例初版就写错成"应来自 69"，已更正。**
- 重传退避**不是严格单调增长**：源码是 `retransmit += timeout + (1<<(backoff/2))`，`backoff` 每轮 +1，于是序列是 3,4,4,6,6,…，再叠上 1s 的 alarm 粒度，实测出 `1.75/3/4/4.01/6.01`。用例断言改为"记录间隔 + 末间隔不小于首间隔"，不再要求严格递增。
- 放弃判定是 `difftime(now, start) > 120`，且**只在"还有块没发完"时才记 `timeout`**；若只是等最后一个 ACK 则不报错（源码注释明说某些客户端从不发末 ACK）。本次观测到的是前者。

### 2.5 ⑤ 并发与限制

| 配置 | 实测 | 用例 / 重跑 |
| --- | --- | --- |
| `--tftp-max=1`，4 个并发 RRQ | **被服务 2 个**（不是 1 个） | `tftp-g5-max-nonsingle` / 2×3 |
| `--tftp-max=2` | 被服务 **3** 个 | 同上 |
| `--tftp-max=3` | 被服务 **4** 个 | 同上 |
| 超限请求 | **静默丢弃，不回任何 ERROR**，只是无应答 | 同上 |
| 每个被接受传输 | **一个临时 UDP socket** | 同上 |
| `--tftp-single-port` | 数据传输源端口 **= 69**；传输期间**没有额外 socket**；并发客户端看到的 TID 也是 69 | `tftp-g5-single-port` / 2×3 |
| `--tftp-single-port --tftp-max=1` | 第 1 个被服务，第 2 个**无应答、无 ERROR** | `tftp-g5-single-port-max1` / 2×3 |
| `--tftp-port-range=20000,20001` | TID 落在 `{20000,20001}`；**启动即收缩上限**，日志 `restricting maximum simultaneous TFTP transfers to 2` | `tftp-g5-port-range` / 2×3 |
| 同上、3 个并发 | 只有 2 个拿到 TID | 同上 |
| `--tftp-mtu=600` + `blksize=1024` | OACK `blksize=568`（= 600−32） | `tftp-g5-mtu` / 2×3 |
| `--tftp-root` 不存在、无 `--tftp-no-fail` | **启动失败，exit 3**，日志 `TFTP directory … inaccessible` + `FAILED to start up` | `tftp-g5-no-fail` / 2×3 |
| 同上 + `--tftp-no-fail` | **正常启动**，记 `warning: <dir> inaccessible`；RRQ 仍返回 code=1 | 同上 |

**要点。**

- **`--tftp-max=N` 实际允许 N+1 个并发传输。** 三次全跑 × 三个 N 值稳定复现（`max=1→2, max=2→3, max=3→4`）。这是可观察行为，本文不判定它是不是 bug；但任何"按 `tftp-max` 做容量规划"的假设都要按 N+1 甚至更保守来算。
- 单端口模式**确实**是单端口（UDP/69 承数据），`ss`/proc 表与报文源端口两路证据一致。
- `--tftp-port-range` 会**在启动时把 `tftp_max` 收缩到端口数量**，这是配置需知：设了 2 个端口就等于把并发上限设成 2。

### 2.6 ⑥ 监听面

**W。** `tftp-g6-listen`、`tftp-g6-loopback-serve`，各 2×3。

- `--enable-tftp` 后，`/proc/<pid>/net/udp{,6}` 在空闲期出现 **4 个 UDP/69**：`127.0.0.1:69`、`10.53.0.1:69`、`::1:69`、`fe80::…:69`。即 **enable-tftp 会绑定 UDP/69，且不只绑配置里 `interface=` 指定的地址**（`bind-interfaces` 下仍见回环与链路本地）。
- **没有 TCP listener**（本配置 `port=0`，`ss -ltn` 为空）。
- 传输期间额外出现 **1 个临时 UDP socket**（`10.53.0.1:<临时端口>`），传输结束后消失。`--tftp-port-range` 下这些临时端口受范围约束。
- **只读**：WRQ 得 code=4，且 `tftp-root` 目录内容在 WRQ 前后一致（`['f.bin'] → ['f.bin']`）。
- 回环监听是**真的可服务**：同 netns 内对 `127.0.0.1:69` 发 RRQ 得到 `DATA`（源端口是临时 TID，不是 69）。

**限定。** 未测 IPv6 上的实际传输（只观察到 `::1`/`fe80::` 有监听）；未测 `--tftp-root=<dir>,<iface>` 的按接口隔离。

### 2.7 ⑦ 与 DHCP 解耦

**W。** 各 2×3。

- `tftp-g7-no-dhcp`：只配 `enable-tftp` + `tftp-root`、**完全不配 DHCP**，TFTP 传 400 字节成功；日志无任何 DHCP 绑定行；启动日志 `TFTP root is …`；`DNS disabled`。
- `tftp-g7-dhcp-plus-tftp`：同一进程既跑 DHCP 又跑 TFTP。链路层 DHCP DORA 完成（`offer=10.53.0.79 ack=10.53.0.79`），随后 TFTP 传 900 字节成功；两类日志各自独立（`DHCPACK` 与 `sent`）。
- `tftp-g7-fail-no-dhcp-impact`：DHCP ACK 之后请求不存在的文件 → TFTP 侧 `file … not found`，**DHCP 侧日志无任何 error/failed 行**。
- **TFTP 没有任何 metrics 计数。** `src/metrics.c` 的 `metric_names[]` 29 项里没有任何 TFTP 项（有 `bootp`/`pxe`/`dhcp_*`/`leases_*`/`dns_*`）。且本构建 `-DNO_ID`，CHAOS TXT 统计记录（`*.bind`）整体不可用，连 DHCP 计数都取不到。**"TFTP 失败是否影响 DHCP 记账"的答案是：两者没有共享计数面，谈不上影响。**
- `tftp-g7-script-event`：`--dhcp-script` 的 `tftp` 完成事件实测为 **4 个字段**：`tftp 1100 10.53.0.2 /…/root/f.bin`（action / size / client-ip / file）。**没有 MAC 字段**——与 DHCP 事件的 5 字段格式不同，做脚本对账时不能套用同一套参数解析。

---

## 3. 与静态阅读不一致之处

### 3.1 【重要】同进程串行传输的内容串号（静态阅读发现不了）

**W。** `tftp-g1-stale-buffer-serial`、`-boundary`、`-trigger`，各 2×3，三次全跑稳定复现。

复现：起一个 dnsmasq，**同一客户端**先后请求两个文件，第一个是**单块短文件**（< 块大小）：

```
请求 a.bin（300 字节）→ 收到 DATA blk=1 payload=300        ✅ 正确
请求 b.bin（200 字节）→ 收到 DATA blk=1 payload=300        ❌ 收到的是 a.bin 的内容
```

抓帧逐字节确认第二个响应的 300 字节与 `a.bin` 完全一致（sha256 相同），而 `b.bin` 只有 200 字节。
服务端日志两行都写 `sent …/b.bin to 10.53.0.2`——**日志声称发对了，实际发的是上一个文件**。

触发边界（`-boundary`）：

| 前一传输 | 后一文件 | 后一传输实际收到 |
| --- | --- | --- |
| 300B 单块短文件 | 200B | **300B（前一文件内容）** |
| **0 字节**（空块） | 200B | **0 字节（空块）** |
| 512B 整块 | 200B | 200B（正常） |
| 2000B 多块 | 200B | 200B（正常） |
| 300B 单块后**重启进程** | 200B | 200B（正常） |

因此触发条件是：**前一次传输的首个 DATA 块是一个短块（< 512，含 0 字节），且进程未重启**。多块传输不触发，整块（512）不触发。

机制（S，配合实测定位）：`get_block()` 用 `daemon->packet` 做"预取缓冲"，并以**函数内 `static off_t saved_offset` / `static ssize_t saved_len`** 记录该缓冲对应哪个偏移（[`src/tftp.c:907-908`](</home/vcup/projects/dnsmasq/src/tftp.c#L907-L908>)、[`965-966`](</home/vcup/projects/dnsmasq/src/tftp.c#L965-L966>)、[`1015-1019`](</home/vcup/projects/dnsmasq/src/tftp.c#L1015-L1019>)）。下一次 RRQ 到来时 `transfer->block=1`、`transfer->offset=0`，若 `daemon->srv_save == transfer` 且 `saved_offset == 0` 就**直接复用缓冲**。多块传输结束时最后一次预取发生在中间偏移（≠0），整块传输的末块长度等于块大小会走别的路径，所以只有"首块即短块"才留下 `saved_offset==0` 的残留。该预取逻辑来自 `ee09f06 "Optimise tftp."`（[`git show ee09f06 -- src/tftp.c`](</home/vcup/projects/dnsmasq>)）。

**证据边界：** 这是"该构建在该配置下的可观察行为"，**不写成上游 bug 判定**。但它是**会串文件内容**的行为，任何依赖"服务器日志 `sent <file>` ⇒ 客户端拿到该文件"的推断在此条件下不成立。

### 3.2 【重要】跨客户端内容泄漏

**W。** `tftp-g1-stale-buffer-crossclient`，2×3，三次全跑稳定复现。

给客户端 netns 加第二个源地址 `10.53.0.3`，模拟两个不同客户端：

```
客户端 A（10.53.0.2）RRQ a-secret.bin (299B, 单块短文件) → 收到自己的内容        ✅
客户端 B（10.53.0.3）RRQ b-public.bin (250B)            → 收到 299B，内容 = A 的 a-secret.bin  ❌
```

- B 拿到的**不是**自己的 250 字节文件，而是 A 的 299 字节内容（sha256 与 `a-secret.bin` 一致）。
- 服务端日志写的是 `sent …/b-public.bin to 10.53.0.3`，**归属记录正确、内容错误**。
- 所以这不仅是"同客户端连续传输错乱"，而是**一个客户端可以收到另一个客户端刚读过的文件的首块**。泄漏量受"前一次传输的结果"约束：本次实测泄漏了 299 字节（前一次传输的单块长度）。`blksize` 协商更大时理论上单块更长，但本次**没有**测得更大的泄漏量（`blksize=256` 变体未复现串号，见 §5），故不外推。

这条把 §3.1 的影响面从"同一客户端的第二次请求"扩大到"**任意后来的客户端**"。对任何把 TFTP 当"多租户/多设备批量交付"用的场景，这是必须知道的运行期性质。

**限定。** 只证明"前一客户端首块是短块时，后一客户端的首块被顶替"。未测：泄漏长度上限随 `blksize` 的变化、并发（非串行）时是否发生（本次并发测试未复现，见 `-trigger` 的 single-port 结果）、以及泄漏内容是否可能跨 `tftp-root` 的不同 `--tftp-unique-root` 子目录（未构造该组合）。

### 3.3 单端口模式不可靠（静态阅读只看到"单端口"，看不到成功率）

**W。** `tftp-g5-single-port-flaky`，2×3；三次全跑稳定复现。

`--tftp-single-port` + `bind-interfaces` 下连续请求**成功率约 50%**：

| 轮次 | 成功 | 日志中的 `Network is unreachable` |
| --- | --- | --- |
| 1 | 3/6 | 12 行 |
| 2 | 3/6 | 12 行 |
| 3 | 3/6 | 4 行 |
| 合计 | **9/18** | 28 行 |

失败请求的客户端抓包显示：**RRQ 发出去了，服务端一个报文都没回**。服务端日志是 `dnsmasq: failed to send packet: Network is unreachable`（来自 `send_from()` 的通用错误分支，不是 TFTP 自己的 `tftp_err`）。

- 对照：**默认多端口模式本 harness 全部用例 100% 成功**，也**不产生** `Network is unreachable`。
- `--tftp-single-port` + `bind-dynamic`：**0/4 成功**（该组合下单端口模式完全不可用）。
- 不配 `bind-interfaces`（即 `OPT_NOWILD` 路径）时成功率较高但仍非 100%（8 次里 5 次成功）。

机制线索（S，**未完全证实**）：`tftp_request()` 的 `union all_addr addra` 是**未初始化的栈变量**（[`src/tftp.c:63`](</home/vcup/projects/dnsmasq/src/tftp.c#L63>)），只在 `check_dest` 为真的分支（[`199-201`](</home/vcup/projects/dnsmasq/src/tftp.c#L199-L201>)）被赋值；而 `check_dest = !option_bool(OPT_NOWILD) || family == AF_INET6`。单端口模式下 `send_from(transfer->sockfd, !option_bool(OPT_SINGLE_PORT), …)` 的第二个参数是 `0`，即**要求内核用指定源地址发**，取的就是这个可能未赋值的 `addra`，于是 `sendmsg` 报 `ENETUNREACH`。**这是源码线索 + 现象吻合，但本次没有做插桩/反汇编验证，故只登记为"最可能的原因"，不作为结论。**

**证据边界：** 这是本构建在本 harness 拓扑（veth、userns、`bind-interfaces`）下的可观察行为。真实 NAT 场景是否同样失败未测。**用途上**：任何"用 `--tftp-single-port` 穿越 NAT" 的交付方案，必须先在自己的环境里跑一遍成功率，不能假定它工作。

### 3.4 其余与既有静态结论的差异/补充

| 既有静态说法（[capability-map §2.5](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)） | 实测（W） |
| --- | --- |
| "`/../` 直接拒 [tftp.c:552-554]" | 确认拒，**code=2 (PERM)**，但拦截是**字符串匹配**而非规范化；且消息里带未规范化的原始路径 |
| "root 时要求 `S_IROTH` [tftp.c:568-572]" | 确认。**补充**：`--tftp-secure` 在 root 下**不改变**判定；非 root 时判据换成"属主 == euid"且**不再看** `S_IROTH`（属主自己的 `0600` 可读、别人的 `0644` 被拒） |
| "非 root + `--tftp-secure` 要求属主匹配" | 确认。**补充**：非 root 且**不加** `--tftp-secure` 时，判据退化为内核 `open()` 权限（本次未单独测该组合的否定分支，见 §5） |
| "WRQ→错误 [tftp.c:366-367]" | 确认 **code=4 (ILL)**，msg `unsupported write request from <ip>`，且不落任何文件 |
| "超限拒绝 [tftp.c:276]" | 确认"拒绝"，但**是静默丢弃**（无 ERROR、无日志），且 **`--tftp-max=N` 实际服务 N+1 个** |
| "`ERR_TID` 路径与 RFC 1350 §4 一致"（S） | 实测 code=5、msg `ignoring packet from <ip> (TID mismatch)`、**原传输继续**。不加合规判定，只记可观察行为 |
| "`--tftp-single-port` … man 明确说明不严格符合 RFC" | 实测**确实**单端口（69 承数据、无额外 socket）；**但成功率约 50% 且日志 `Network is unreachable`**，这是静态阅读完全没有的信息 |
| "结论日志 `sent`/`failed`/`timeout`" | 三类都观察到。**补充**：`sent` 在 §3.1 条件下**会与客户端实际收到的内容不符** |
| "TFTP 交付与 DHCP 应答没有任何因果耦合" | 确认。**补充**：`src/metrics.c` 的 29 个 metric 里**没有 TFTP 项**；本构建 `-DNO_ID` 连 CHAOS TXT 统计都没有，因此不存在"TFTP 影响 DHCP 记账"的代码路径 |
| （静态未提） | **`--tftp-unique-root` 的回退只回退目录前缀、不回退文件名**；`--tftp-lowercase` 是**把请求转小写**（磁盘名必须小写才命中）；`--dhcp-script` 的 `tftp` 事件只有 **4 字段、无 MAC**；`tftp-mtu` 钳制是 `mtu-32`（IPv4）而不是 `mtu-52` |

---

## 4. 对 Loimi 交付合同的约束（NET-V19 / B-08）

以下每条都是**从实测出发**对 Loimi 的约束，不是对 dnsmasq 的评价。编号对应
[`docs/models/network/design.md` 的 NET-V19](</home/vcup/projects/loimi/docs/models/network/design.md>)
与 [`docs/acceptance.md` 的 B-08](</home/vcup/projects/loimi/docs/acceptance.md>)。

### 4.1 `delivery_attempt` 不能以"服务器日志"作为成功依据（强化既有要求）

NET-V19 已经写了"不把 DHCP 成功回写为交付成功"。**实测把这条从"设计谨慎"升级为"必须"**：

- §3.1/§3.2 证明了**服务器侧 `sent <file> to <ip>` 日志可以与客户端实际收到的内容不一致**（跨文件、跨客户端）。因此：
  - `delivery_attempt` 的 `success` **必须**由"服务端发出了正确文件的全部字节"以外的证据支撑，或**显式标注为未知**；
  - 若 Loimi 自实现交付，**不得**沿用"预取缓冲 + 偏移脏标记"这类把跨请求状态放进共享缓冲的优化；
  - 若复用外部 daemon（如 dnsmasq），必须在合同里写明"服务器日志不证明内容正确"，并把**内容校验**放在客户端侧或端到端校验（如 iPXE 的脚本 sha 校验、HTTP 侧 ETag/sha）上。
- 建议在 NET-V19 的验收向量里**新增一例**：连续两次交付不同文件，断言第二次客户端收到的字节等于第二个文件。这是本次发现的直接回归测试。

### 4.2 `delivery_attempt` 的失败原因必须按**阶段**细分，且能区分"无应答"

实测给出的可区分失败面（Loimi 需要能表达这些，而不是一个 `failed`）：

| 阶段 | dnsmasq 侧可观察信号 | Loimi 应对应到 |
| --- | --- | --- |
| 名字/路径解析 | ERROR code 1 (FNF) / 2 (PERM) | `delivery_attempt` 失败，原因=策略/路径 |
| 打开/权限 | ERROR code 2 + msg `cannot access …` | 同上，原因=权限 |
| 帧/参数非法 | ERROR code 4 (ILL)（WRQ、坏 mode、空名） | 拒绝，原因=请求非法 |
| 服务端读取失败 | ERROR code 0 (NOTDEF)（如目录） | 失败，原因=读取 |
| 传输中放弃 | 120s 后 `timeout sending …`；无 ERROR 发给客户端 | 失败，原因=超时（**客户端可能永远不知道**） |
| 并发超限 | **无任何报文**，静默丢弃 | 必须记"被丢弃"，且**不能**记成"已交付" |
| TID 错 | ERROR 5 给冒名方，原传输不受影响 | 安全事件，不算交付失败 |

**关键约束：**`--tftp-max` 超限与单端口失败都是**无应答**（§2.5、§3.3）。RFC 1350 的错误包不被重传、不被确认，所以"无应答"在客户端看来与"网络丢了"无法区分。**Loimi 必须自己在服务端侧把"我丢弃了/我没发出去"记成显式状态**，不能等客户端反馈。

### 4.3 选项协商要显式登记，不能透传客户端的请求值

实测的钳制表（§2.2）说明：**客户端请求的 `blksize`/`windowsize`/`timeout` 与服务器实际使用的值可以不同**，且 `tsize` 会被服务端**用真实文件大小覆盖**。因此：

- `delivery_attempt` 里若要记块大小/窗口，必须记**协商后实际使用值**（OACK 里那个），不是请求值；
- `blksize=9999 → 1468` 这类钳制依赖**服务端内部缓冲与 MTU**，属于实现参数，Loimi 要给出自己的上限并登记；
- `windowsize>1` 时服务端会**连发多个块再等一个 ACK**（实测 `[1,2,3,4]`），这会让"发送中断"的检测粒度变成"一个窗口"，验收向量要按窗口而不是按单块设计。

### 4.4 路径与权限合同必须写死，不能继承 dnsmasq 的"按 euid 二选一"

实测两套完全不同的判据（§2.3）：

- euid==0 ⇒ 只看 `S_IROTH`；
- euid!=0 ⇒ 只看属主（且仅在 secure 模式；非 secure 时退回内核 `open()` 权限）。

这导致**同一份文件在 root 和非 root 下结论相反**（`0600` 属主自己：root 下拒、非 root 下允许；`0644` 别人所有：root 下允许、非 root+secure 下拒）。Loimi 若用 `--user` 或容器 uid 不同，行为会跟着变。**合同必须写明"以哪个身份运行"以及"判据是哪一个"**，不能写"像 dnsmasq 那样安全"。

另外三条必须显式登记的暴露面：

1. **不设 `--tftp-root` 时绝对路径被直接服务**（§2.3）——Loimi 必须默认设根，且把"未设根"当成配置错误而不是默认行为。
2. **符号链接被跟随**（§2.3）——`tftp-root` 内的链接可读取根外文件。若 Loimi 要保证"不把 TFTP listener 当通用文件服务"（B-08 原话），必须**显式**决定是否 `O_NOFOLLOW`，不能默认跟随。
3. **`--tftp-unique-root` 只回退目录前缀、不回退文件名**——按客户端隔离时，"目录不存在"会静默回落到共享根目录，形成隔离破口。Loimi 若做按客户端/按设备隔离，必须**不允许**这种回落，或在 `delivery_attempt` 里记录"回落到共享根"。

### 4.5 `sent` / `failed` / `timeout` 三类日志的语义边界要写进合同

三类日志都只反映**本地状态机**（这与既有 `capability-map` 的 F 类结论一致），实测补强了两点：

- `sent` 可以**内容错误**（§3.1/§3.2）；
- `timeout` 有一条源码级例外：**若只是在等最后一个 ACK，则不记 error**（源码注释明说"某些客户端从不发末 ACK"）。因此"没有 timeout 日志"不等于"交付成功"。

### 4.6 B-08 现有条目的实测支持情况

| B-08 要求 | 实测状态 |
| --- | --- |
| DHCP ACK 后注入文件缺失 | ✅ 已实测（`tftp-g4-notfound` + `tftp-g7-fail-no-dhcp-impact`） |
| 读取超时 | ✅ 已实测端到端（`tftp-g4-abandon-130s`：120s 后 `timeout sending`）；"读取超时"作为**服务端磁盘读失败**未实测（§5） |
| 发送中断 | ✅ 已实测（`tftp-g4-client-error-abort`、`tftp-g4-tid-mismatch`） |
| 并发超限 | ✅ 已实测（`tftp-g5-max-nonsingle`；注意 N+1 与静默丢弃） |
| 错误包不被确认、不被重传，恢复靠超时 | ✅ 与实测一致（`tftp-g4-*`）；不写成合规判定 |
| TID 不匹配丢弃并回错误包但不破坏既有传输 | ✅ 已实测（`tftp-g4-tid-mismatch`） |
| WRQ/写入明确拒绝 | ✅ 已实测 code=4 且不落文件 |
| 路径访问限制按显式合同执行 | ✅ 已实测四类路径 + 三种权限模式；**但合同本身须 Loimi 自己写**（§4.4） |
| 选项协商与单端口模式分别显式标记 | ✅ 已实测；**单端口模式实测不可靠**（§3.3），必须标注 |
| 文件 revision 切换后新读取得新版本并记录 | ⚠️ **未执行**（§5）。且**§3.1 直接影响这条**：revison 切换后同一进程内的下一次交付有串号风险 |
| 交付状态与 DHCP 应答状态分开 | ✅ 已实测无共享计数面（§2.7） |

---

## 5. 未闭合项

明确**未执行**，附原因。**不得**从相邻实验外推。

| 项 | 状态 | 原因 |
| --- | --- | --- |
| 真实 PXE ROM / iPXE / UEFI 固件读 TFTP | **未执行** | 本 harness 只有合成报文；接真实固件需要真实网卡 + 物理机或完整虚拟化固件，本容器内没有 |
| 跨 NAT 的 TFTP（`--tftp-single-port` 的**目标场景**） | **未执行** | 需要真实 NAT/防火墙与 conntrack 表；且 §3.3 已显示该模式在本拓扑下不可靠，即使做了 NAT 测试也要先解释这个基线 |
| 大文件（>65535 块、块号回绕） | **未执行** | 需要 >32MB（512B 块）文件与长时间传输；本次最大 5000B。源码有 `block_hi` 回绕处理（[tftp.c:763-790](</home/vcup/projects/dnsmasq/src/tftp.c#L763-L790>)）但未触发 |
| 服务端**磁盘读失败**（`read()` 返回错误 ⇒ `ERR_NOTDEF` "cannot read"） | **未执行** | 需要可控的 I/O 错误注入（如 `dm-error`、FUSE 返回 EIO）。userns 内无法建 device-mapper；`/proc/self/fd` 技巧也拿不到可控 EIO。目录那条路径（`g4-directory`）只是巧合走了同一个 `tftp_err_oops` 分支 |
| 非 root **且不加** `--tftp-secure` 的权限否定分支 | **未执行** | 该组合的判据退化为内核 `open()`（无 `S_IROTH` 检查），本次只测了非 root + secure。要测需再起一套 uid1000 实例 |
| `netascii` 模式 | **未执行** | 本次全部 `octet`。源码对 `netascii` 禁用 `tsize`/`windowsize`，且 `windowsize` 必须为 1，属独立状态机 |
| `--tftp-root=<dir>,<iface>` 的按接口前缀 | **未执行** | 需要多接口 + 多前缀配置；本次单接口 |
| IPv6 上的实际 TFTP 传输 | **未执行** | 只观察到 `::1`/`fe80::` 有 UDP/69 监听，未发 IPv6 RRQ |
| `blksize` 与窗口组合下的并发/乱序/丢块 | **未执行** | 需要可控丢包（`tc netem`，userns 内不可用） |
| §3.1 泄漏长度的**上限**随 `blksize` 的变化 | **未执行** | 构造过 `blksize=256` 变体，该变体**未**复现串号（`-trigger` 记为 `second_correct=true`）。说明触发条件还包含"前一传输首块 < 协商块大小"这一层，未系统扫参；因此本文只声称"观察到泄漏了前一传输的首块内容"，不声称泄漏上限 |
| §3.3 的**机制**（`addra` 未初始化） | **部分证实** | 源码线索 + 现象吻合，但无插桩/反汇编验证。登记为"最可能原因" |
| 真实 NAT 下 `--tftp-port-range` 与 conntrack | **未执行** | 同上，无 NAT |
| 本次测量在**其他构建**（`minimal` / `full`）上的复现 | **未执行** | 只跑了 `dhcpv4pxe`（`123ea6d6…`）。TFTP 代码路径与 `NO_ID` 无关，但**不得**据此推断另外两个哈希行为相同 |

### 5.1 对本轮 harness 自身的限制说明

- 单 veth 对、单（或两个）客户端、无交换机、无广播域边界。
- 服务端与客户端都在 userns 内，`setgroups=deny` 强制 `-d`，**因此没有测过 daemon 化 + 降权后的真实部署形态**；§2.3 的 root 行为对应 `-d` 下的 euid==0，与生产上 dnsmasq 默认 `--user=nobody` 的形态**不同**。
- `--tftp-secure` 的非 root 分支用 `setpriv` 直接把 euid 设成 1000，**不是** dnsmasq 自己的降权路径；结论只对"euid==1000 时 `check_tftp_fileperm` 如何判定"有效。
- 抓包在客户端 netns 内做，**服务端的回包如果没到客户端网卡就丢了**（§3.3 的失败正是这种：客户端什么都没看到，只能靠服务端日志确认）。因此"客户端无应答"与"服务端没发"必须两路证据一起看。

---

## 6. 复现与产物索引

- 用例脚本：[`harness/dnsmasq/cases/tftp-run.py`](</home/vcup/projects/loimi/harness/dnsmasq/cases/tftp-run.py>)（45 例，纯标准库，自带 userns 再执行）
- 构建：[`harness/dnsmasq/build-dnsmasq.sh`](</home/vcup/projects/loimi/harness/dnsmasq/build-dnsmasq.sh>) `--profile dhcpv4pxe`
- 证据边界总纲：[`harness/dnsmasq/README.md` §0](</home/vcup/projects/loimi/harness/dnsmasq/README.md>)
- 本轮产物（可丢弃）：
  - `/tmp/tftp-final1/`、`/tmp/tftp-final2/`、`/tmp/tftp-final3/` —— 三次完整 `--all --slow` 跑，各含 `summary.json`、`cases.jsonl`、每例 `dnsmasq-*.log`、`conf-*.conf`、`client-*.json`（含逐帧抓包）
  - `/tmp/dmsq-build-tftp/` —— 构建产物、`env.txt`、`recipe.txt`、`result.txt`

引用本文结论时的最小信息集：**profile `dhcpv4pxe` + sha256 `123ea6d652495e1a1ebc3f083c2f9ddfa4dedc02dd03af9b418b0e7444c60cca` + commit `cf08eee` + 用例名 + 本文 §0.2 的环境表 + `harness/dnsmasq/README.md` §0 的证据边界。**
