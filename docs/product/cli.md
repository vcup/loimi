# Loimi CLI 命令参考

本文以当前 `loimi` 命令行实现为准。所有命令都支持全局 `--config <path>`，可放在子命令前或后；默认读取当前目录的 `loimi.kdl`。直接运行 `loimi` 不是查看帮助：它会尝试启动管理服务。首次运行须在本人拥有、组和其他用户不可写的目录中进行；若配置不存在，会创建权限为 `0600` 的默认配置，监听 `127.0.0.1:8787`。指定其他配置启动时用 `loimi --config <path> serve`。

使用 `loimi --help` 查看命令树，`loimi <命令> --help` 查看参数，`loimi --version` 查看版本。帮助和版本退出码为 `0`。参数错误写入 stderr，退出码为 `2`；运行错误的 JSON 诊断写入 stderr。自动化调用应检查退出码，不能仅凭 stdout 有内容判断成功。

## 日常操作

```sh
loimi --config ./loimi.kdl check-config
loimi serve --config ./loimi.kdl
loimi status --config ./loimi.kdl
loimi wan-status --config ./loimi.kdl
loimi lan status --config ./loimi.kdl
```

`serve` 常驻提供管理 API；`check-config` 只在本地验证；状态和配置读取命令输出 JSON。`lan start`、`lan stop`、`serve --start-lan` 会改变运行状态。

## 配置计划和写操作

先用 `interface-config <id> get` 读取 revision，再以 `plan <id> <action> --expected-revision <revision>` 生成计划，最后通过 `apply <id> --plan-id <plan> --idempotency-key <key> --expected-revision <revision>` 提交。涉及不可逆操作时须给出 `--confirm-irreversible`。可用 `operation-status --id <id>` 或 `--idempotency-key <key>` 查询。`reconcile` 同样需要 `--confirm-irreversible` 才确认不可逆步骤。

## 代理命令

**本地文件操作**不需要运行管理服务。先读取 `proxy-subscriptions` 返回的 `revision`，把它原样传给写命令。下面的 `rev` 代表刚读到的值，`feed.kdl` 只含一个同名 `subscription` 节点。

```sh
loimi --config gateway.kdl proxy-subscriptions
loimi proxy-subscription-put "test feed" --file feed.kdl --expected-revision "$rev" --config gateway.kdl
```

写入后版本会变化。删除时用 `loimi proxy-subscription-delete "test feed" --expected-revision "$rev" --config gateway.kdl`，其中 `rev` 须更新为写入结果中的版本。遇到版本冲突，先重新读取并核对他人的改动，不要盲目重试。

**运行中的代理**使用管理 API。`proxy-status` 查看状态（订阅失败时可对照 [last_error 与 last_http_status](proxy.md)），`proxy-diagnostics` 导出脱敏诊断，`proxy-reload` 重载配置，`proxy-pause` 和 `proxy-resume` 暂停和恢复转发。`proxy-refresh` 请求刷新指定订阅，不负责编辑文件。

```sh
loimi proxy-refresh "test feed"
loimi proxy-check "node A" --network tcp
loimi proxy-groups
loimi proxy-select "test feed" "group A" "node A"
loimi proxy-select "test feed" "group A" --reset
```

以上运行时示例使用默认配置。`proxy-check` 的 `--network` 必须是 `tcp` 或 `udp`。`proxy-select` 的成员名与 `--reset` 二选一；可选的 `--expected-revision` 是 `proxy-groups` 中对应组的数字版本，**不是本地文件版本**。省略时 CLI 先查询当前组版本再提交。详见[代理指南](proxy.md)。

`local <quota|policy|wan-lab|wan-route|maintenance> --state-dir <path>` 从 stdin 读取单个 JSON 请求，不访问管理 API；`watch-route --state-dir <path> --seconds <1..3600>` 执行周期观察。

## 相关文档

- [配置手册](configuration.md)
- [网关快速开始](gateway-quickstart.md)
- [代理配置与订阅](proxy.md)
