# 本地配额账本

当期风险估算示例：`{"op":"exposure","scope":"sim","id":1,"rate_bps":8000000,"reaction_seconds":2}`。双向合计峰值须覆盖所有相关线路。上界按采样延迟和反应时间计算，依赖实际速率不超过输入值、且在指定时间内停止全部流量。若只禁止新流，持续的已有流量不受该上界保证。缺测或跨期时按未知处理。共享组若有最新样本仍归属该组、但本账期尚未采样的已知出口，也按缺测处理。

查看当期总览时，CLI 输入 `{"op":"overview"}`。同一次读取按各自账期列出 SIM、出口和共享组，依次显示达到硬限、预警、未采样和正常。三种范围可能统计同一笔流量，不可相加。未采样的条目不返回上下行字节数。刷新只读取账本，不触发流量采集。

用已安装的 `loimi` 和 Bash 运行以下离线示例。每次调用从标准输入读一个对象。使用新的私有目录，实际运行时保留该目录并备份。

```bash
state=$(mktemp -d "${TMPDIR:-/tmp}/loimi-quota.XXXXXXXX") || exit 1
quota_request() { loimi local quota --state-dir "$state" <<< "$1"; }
for scope in sim outlet group; do
  quota_request '{"op":"configure","scope":"'"$scope"'","id":1,"day":1,"offset_minutes":480,"soft":80,"hard":100}'
done
quota_request '{"op":"sample","sim":1,"outlet":1,"group":1,"generation":1,"at":1704038400,"bits":32,"up":60,"down":20}'
quota_request '{"op":"sample","sim":1,"outlet":1,"group":1,"generation":1,"at":1704038410,"bits":32,"up":70,"down":30}'
quota_request '{"op":"report","scope":"group","id":1,"at":1704038410}'
```

预期输出按调用顺序排列，JSON 键顺序不限。

```jsonl
{"changed":true}
{"changed":true}
{"changed":true}
{"changed":true,"group":"warn","outlet":"warn","sim":"warn"}
{"changed":true,"group":"exclude_new_flows","outlet":"exclude_new_flows","sim":"exclude_new_flows"}
{"action":"exclude_new_flows","coverage_gap":false,"crossed_period":false,"down":30,"hard":100,"last_sample":1704038410,"oldest_sample":1704038410,"local_estimate":true,"offset_minutes":480,"overshoot_bound":null,"period_start":1704038400,"soft":80,"up":70}
```

## 单卡账单对账

向 `loimi local quota` 提交已脱敏的周期累计字节数。以下为合成示例，沿用上面的账本。

```json
{"op":"reconcile","sim":1,"period_start":1704038400,"at":1704038405,"billed_bytes":105}
```

`at` 是运营商统计截止的 Unix 秒（含），不能晚于当前时间。账期起点必须与 SIM 的本地策略一致。示例本机合计 80 字节，运营商高出 25 字节，最近一次采样距截止时间 5 秒。`higher` 标记较高方，`difference_bytes` 为绝对差值。`local_at_limit` 和 `carrier_at_limit` 均按本机硬限判断。对账不保存账单、不修改策略。采样空档、跨期及统计延迟会影响差值，不能据此认定账单错误。

## 采集有线 WAN 接口

先配置三个维度，再将下面的请求发送到 `loimi local quota --state-dir /absolute/private/path`。接口名由 `ip -brief link` 获取。

```json
{"op":"collect","interface":"enp1s0","sim":1,"outlet":1,"group":1}
```

每次调用只读一次 Linux 网卡累计计数。首次采集、主机重启、网卡重新枚举或计数下降时建立基线，之前已计入的流量继续保留。`coverage_gap` 表示周期内出现基线，无法确认基线之前的用量。采样间隔应超过一秒。接口流量包含管理流量。普通网卡无需 USB 设备信息。采集器在读取收发字节数前后核对启动代次和接口索引；USB 网卡另核对设备编号。两次身份不一致时拒绝采样。有线线路用 `sim` 作为本地线路编号，无需实体卡。


批量采集时，逐条列出已配置的线路。以下示例共用组 1。

```json
{"op":"collect_batch","lines":[{"interface":"enp1s0","sim":1,"outlet":1,"group":1},{"interface":"enp2s0","sim":2,"outlet":2,"group":1}]}
```

`lines` 不能为空，接口、SIM 和出口各自不得重复。采集器逐个读取接口，整批使用同一个本机 Unix 秒。接口身份与已有绑定冲突、读取失败、缺策略、时间倒退或同秒数据冲突都会拒绝整批。完全相同的最新样本跳过。仅在有变更时一次原子替换账本。返回 `changed`、`at` 和按输入顺序排列的 `lines`，每项包含 `outlet_id` 和单次采集结果，组动作按整批入账后的总量计算。

整批按采集前的绑定校验，不允许通过调整行顺序复用刚释放的设备，也不允许不同接口名指向同一计数器。线路迁移到新设备后，先单独采集并核对新绑定，再将原设备交给另一条线路。历史用量和硬限状态分别保留在原 SIM、出口和共享组；建立新基线不补计设备原有的累计值。


## 计费约定

- `configure` 分别为 SIM、逻辑出口和组登记策略。ID 是各范围内的正 u32 本地编号，禁止使用真实卡号或设备序列号。策略固定，重复配置同值返回 `changed:false`，冲突或未知字段报错。周期从每月 `day`（1–28）当地零点开始，UTC 偏移固定为 `offset_minutes`（−840 至 840），不跟随夏令时。
- `sample` 由可信采集者指定三个已配置的编号。多条线路共享同一个 `group` 即可汇总。`at` 为 Unix 秒，同一 SIM 或出口必须严格递增。完全重复最新样本不重复计费，迟到或同秒冲突拒绝。
- `generation` 为正 u64。重连、换卡、迁移、换组、计数器复位时使用大于相关 SIM 和出口历史代际的新编号，建议全局递增。每代从零开始计数，首样本全额入账。之后按 `bits`（32 或 64）对上下行累计字节分别取模求差。两次采样之间每方向增量须小于一个计数空间。未标记复位可能被当作回绕，跨多圈或断线前缺样可能漏计。
- 增量归入采样结束所在周期，已知同代跨界时 `crossed_period` 为真。需要准确分月时应在边界前补采。`report` 按 `at` 选择整个周期，包含该周期已入账的后续样本，无观测时报错。
- 暂按上下行合计字节比较正整数阈值 `soft < hard`。低于软线返回 `allow`，达到软线返回 `warn`，达到硬线返回 `exclude_new_flows`。任一维度到达硬线即建议排除该出口的新流。仅返回建议，不改路由或断开连接。
- `local_estimate` 提醒本机估算会因计费口径、漏采及跨周期归属与运营商账单不同。当前时间减 `last_sample` 是最近观测距今秒数，共享组的 `oldest_sample` 是该账期已上报出口各自最新样本中最早的时间，不代表未上报出口。单个 SIM 或出口的两个字段相同。采样和执行延迟、速率、已有流持续时间均无保证，`overshoot_bound:null` 表示超量没有已知上界。

账本使用 `quota.json` 保存策略和样本，每次重放并在变更时原子替换。适用于小规模离线验证，上限 16 MiB，无自动清理。损坏、溢出或写入失败报错，调用方应暂停放行并核查账本。崩溃后若遗留 `.quota.tmp`，先停用写入并备份核查，移走临时文件再重试最近请求。

`local policy` 可用 `quota_at` 只读重放同一账本，详见[策略用法](policy-usage.md)。它只评估当前绑定，不重建历史连接，也不预留额度。同周期内没有采样时效上限，评估前请核对最后采样时间。
