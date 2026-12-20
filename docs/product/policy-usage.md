# 开发实验 · 离线评估网络成本与可用性

`wan_lab` 是仓库内的 Cargo 示例，供开发者和隔离脚本使用，发布包不含该工具。网关管理员请参阅[配额管理](quota-usage.md)。

从仓库根目录运行。`policy` 从标准输入读取一个 JSON 对象，最多 16 MiB。只计算一次选择，不探测网络、不更改路由、不扣减配额、不保存流绑定。不传账号、凭据或设备标识。

```sh
cargo build --locked -p loimi --example wan_lab || exit 1
state=$(mktemp -d) || exit 1
target/debug/examples/wan_lab --state-dir "$state" policy <<'JSON'
{
  "source": "192.168.1.9",
  "target": "203.0.113.7",
  "class": "backup",
  "flow": {"new":{"ticket":1}},
  "rules": [{"source":"192.168.1.0/24","target":"0.0.0.0/0","class":"backup","primary":[0,1],"fallback":[2]}],
  "links": [
    {"weight":1,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000},
    {"weight":3,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000},
    {"weight":1,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000}
  ]
}
JSON
```

输出（JSON 字段顺序无关）：

```json
{"decision":"select","fallback":false,"slot":1}
```

## 如何读结果

- `source`、`target` 是同地址族的单个 IP；规则对应字段是同族网络 CIDR，主机位须为零。`class` 是脱敏业务类别（1–32 个小写 ASCII 字母、数字或连字符）。按数组顺序取三个条件都满足的第一条规则；不匹配返回 `{"decision":"deny","reason":"no_match"}`。
- `links` 最多 4096 项，`slot` 是从 0 开始的稳定下标。每条规则的 `primary` 为非空下标组，单出口用单元素组。`fallback` 仅在主组全部不可用时参与新流选择；`[]` 禁止回退。两组内和组间均不得重复。无可用出口返回 `{"decision":"deny","reason":"unavailable"}`，不会继续匹配后续规则。
- `ipv4`、`ipv6` 表示对应族在线且健康；还须 `allowed` 且未漫游或允许漫游，并有正数 `remaining_bytes`（调用者计算的有效剩余字节，含所有适用限额）。未知健康按不可用，未知余额填 0。仅检查快照，不保证下一次传输不超额。
- `flow.new.ticket` 是调用者给出的非负整数样本。对可用组的权重和取余，依次落入宽度为 `weight`（1–65535）的区间。示例中余数 0 选槽 0，1–3 选槽 1。固定样本可复现；权重比例依赖样本分布。
- 已有流将整个 `flow` 换为 `{"existing":{"slot":0,"generation":1}}`。调用者须保存原槽位和正整数连接代际，重连或换设备时更新代际，不重排槽位。仅在原槽仍属于命中规则、代际一致且可用时保留，否则返回 `{"decision":"deny","reason":"binding_invalid"}`，不迁移。
- 除权重和下标外整数均为无符号 64 位。所有字段必填，不接受未知字段。整份快照先校验，非法输入报错而非返回选路结果。

## 从账本评估（隔离实验）

使用[隔离实验](wan-isolation.md)的私有目录。先用 `loimi quota add` 配好各维度限额，再用 `target/debug/examples/wan_lab --state-dir "$state" quota` 写入实验样本。所有步骤指定同一绝对路径 `--state-dir "$state"`，勿使用生产状态目录。该实验在网关主机的仓库工作树中运行，不依赖本机浏览器或 WebUI。

在上述输入顶层添加 `quota_at`（有符号 64 位 Unix 秒），例如实验样本时间为 100 时设置 `"quota_at":100`。将每条线路的 `remaining_bytes` 替换为 `"quota":{"sim":1,"outlet":1,"group":1}`，按各自最新样本填写正整数 32 位编号和 `generation`。出口不得重复。两种模式不能混用。

任一线路绑定不符、评估时间早于相关最新采样、当期缺样或账本异常时整次报错，调用方应拒绝放行。各维度按自己的计费周期计算，取三个硬限额剩余字节的最小值。软告警仍可用，硬限额耗尽按余额为零处理，沿用原回退和已有流规则。
