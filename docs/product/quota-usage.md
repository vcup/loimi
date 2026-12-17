# 本机配额账本

网关管理员用 `loimi quota` 登记限额、查看用量、估算超额风险并对账。命令直接读写本机账本，无需正在运行的网关。绑定配额的网关会使用同一账本选线。

## 状态目录

默认读取当前工作目录中的 `loimi.kdl`。用 `-c` 或 `LOIMI_CONFIG` 指定其他配置。CLI 和网关都使用 `network` 的 `state-path` 同级目录 `governance`。例如，`/var/lib/loimi/network.toml` 对应 `/var/lib/loimi/governance`。相对状态路径以进程工作目录为准，部署时建议用绝对路径。

```sh
loimi -c /etc/loimi/loimi.kdl quota list
loimi quota list --state-dir /var/lib/loimi/governance
```

显式 `--state-dir` 直接指定私有目录的绝对路径，跳过配置读取。参数可放在动作前或后。目录须归当前用户所有，只有该用户能访问（建议权限 `0700`）。父目录须已存在。请使用与网关相同的系统用户和目录。练习时用独立的空目录，每条命令都指定该目录。

## 为线路登记限额

以下命令使用默认配置。先核对 [上联配置](gateway-quickstart.md) 中 `quota` 的 `sim`、`outlet`、`group` 编号，再为三者分别建账。编号在各自范围内为正整数。有线线路也用 `sim` 作为本地线路编号。不要使用真实卡号或设备序列号。多条线路可共用同一 `group`。

```sh
loimi quota add sim 1 --soft 800000000 --hard 1000000000 --offset-minutes 480
loimi quota add outlet 1 --soft 800000000 --hard 1000000000 --offset-minutes 480
loimi quota add group 1 --soft 1600000000 --hard 2000000000 --offset-minutes 480
loimi quota list
```

- 阈值按上下行合计字节设置，必须满足 `0 < soft < hard`。`add` 只新建策略，重复相同值不会重复登记，已有编号的设置冲突时拒绝覆盖。
- 每月从 `--day` 指定日期的零点起算，可选 1–28，默认 1。`--offset-minutes` 指定 UTC 固定偏移，范围为 −840 到 840，默认 0。示例为 UTC+8，不随夏令时变化。
- `list` 仅读账本，依次列出达到硬限（`exclude_new_flows`）、预警（`warn`）、当期未采样（`unobserved`）和正常（`allow`）的条目。未采样不代表零用量。三种范围可能包含同一笔流量，不能相加。

## 采集并检查用量

配置了配额的上联由网关监督器约每两秒采样。任一范围达到硬限或配额不可用时，监督器会排除绑定线路。用 `loimi wan status` 查看实际选线。配额检查有延迟，无法保证逐包限速。

若未启用自动采样，可用 `ip -brief link` 确认 Linux 接口名，再手动采集一次。把 `enp1s0` 换成实际接口。

```sh
loimi quota collect enp1s0 --sim 1 --outlet 1 --group 1
loimi quota show sim 1
loimi quota show group 1
```

- 首次采集、系统重启、设备身份变化或计数下降时重新建立基线。已入账的用量保留，设备此前的累计值不补计。`coverage_gap` 表示当期出现过基线，之前的用量可能缺失。接口计数包含管理流量。
- 采集器在读取收发字节数前后核对系统启动标识、接口索引和适用的 USB 设备编号。两次身份不同会拒绝采样。可附加 `--expected-generation 1`，将 `1` 换成上次采集返回的代次，代次变化时拒绝入账。
- 两次手动采样应间隔超过一秒。完全相同的最新样本不会再次计费，迟到或同秒冲突的样本会被拒绝。增量计入采样结束时所在账期，`crossed_period` 表示已知同代采样跨期。需要准确分月时应在边界前补采。
- `show` 默认查看当期。`--at` 接受 Unix 秒，用于选择整个账期，报告包括该期内时间晚于 `--at` 的已入账样本。无观测时报错，可先用 `list` 确认策略。共享组的 `oldest_sample` 是本期已上报出口各自最新样本中最早的时间。

## 估算超额风险和对账

```sh
loimi quota exposure group 1 --rate-bps 8000000 --reaction-seconds 2
```

输入所有相关线路双向合计峰值（比特/秒）和停止全部流量所需的秒数。估算包含采样延迟，依赖实际速率和反应时间不超过输入值。只禁止新流时，现有流量可能继续增长。缺测、跨期或反应时间跨账期时上界未知。已知仍属该组的出口当期未上报也算缺测。

单卡对账时，从 `quota show sim 1` 获取账期起点。下例假定 UTC+8 的 2024 年 1 月账期已有样本，请替换为实际账期起点、运营商统计截止时间和该期截至此时的累计字节数。

```sh
loimi quota reconcile 1 --period-start 1704038400 --at 1704124800 --billed-bytes 12000000
```

两项时间均为 Unix 秒。截止时间含该秒，不能晚于当前时间。命令只比较截至该秒的账本记录和申报值，显示差额、较高方及双方是否达到本机硬限，不保存账单或修改策略。采样空档、跨期和统计延迟都可能造成差异。

## 保存与恢复

定期备份私有目录中的 `quota.json`。账本上限为 16 MiB，无自动清理。Loimi 在持有目录锁时重放账本，变更通过原子替换保存。损坏、溢出或写入失败时应先核查账本和线路是否已被排除，勿删除账本来恢复放行。
