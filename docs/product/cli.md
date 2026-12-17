# Loimi 命令行

直接运行 `loimi` 查看命令，不创建文件、不开端口。`loimi --help` 看示例，`loimi proxy subscription put --help` 看某个动作的参数，`loimi --version` 看版本。

## 初次使用

在自己拥有、组和其他用户不可写的空目录下运行：

```sh
loimi quickstart
```

浏览器打开 `http://127.0.0.1:8787/`，从新建的 `0600` 配置 `loimi.kdl` 读取管理令牌，不要分享该文件。另开终端，在同一目录运行 `loimi status`。按 Ctrl+C 停止试用。`quickstart` 只接受未编辑过的试用配置，不启动网关转发。

若要部署，先生成文件，编辑、预检后再启动。`init` 不覆盖已有文件。

```sh
loimi config init -c gateway.kdl
# 编辑 gateway.kdl，核对管理地址、接口和上游
loimi config check -c gateway.kdl
loimi serve -c gateway.kdl
```

`-c/--config` 在各层都可用，优先于 `LOIMI_CONFIG`，默认使用工作目录的 `loimi.kdl`。安装为系统服务后，管理员可在当前 shell 设 `export LOIMI_CONFIG=/etc/loimi/loimi.kdl`。`config check` 不验证 DNS 可达性或实际转发。`serve --start-lan` 会接管配置的网络服务，操作前请读[部署指南](gateway-quickstart.md)。

## Shell 补全

通过[安装脚本](../../packaging/install.sh)部署时，二进制同时生成并安装六种原生补全。重开终端后试 `loimi proxy sub<Tab>`、`loimi proxy check edge --network <Tab>`、`loimi quota show <Tab>`。候选来自命令定义，包含子命令、选项、固定值和路径，不连接管理 API，也不读取配置来猜测节点名。

只复制了二进制？先将 `loimi` 放在 `PATH`，再选自己的 shell 执行一条命令。`--install` 写入当前用户的补全文件并打印启用步骤，不修改启动文件。更换单文件版本后重新执行即可。

| Shell | 仅单文件用户执行 | 如何加载 |
| --- | --- | --- |
| Bash | `loimi completion bash --install` | 启用 bash-completion 后自动发现；没有它也可 `source <(loimi completion bash)`。 |
| Zsh | `loimi completion zsh --install` | 系统安装由 `compinit` 发现。用户安装按提示在 `compinit` 后 `source`，或把文件所在目录提前加入 `fpath`。 |
| Fish | `loimi completion fish --install` | 新会话自动发现；当前会话可用 `loimi completion fish \| source`。 |
| Nushell | `loimi completion nushell --install` | 新版 Nu 启动时读取用户或系统 autoload 目录。 |
| PowerShell | `loimi completion powershell --install` | 用户安装按提示点加载；系统安装在 `$PROFILE` 加 `. /usr/local/share/loimi/completions/loimi.ps1`。 |
| Elvish | `loimi completion elvish --install` | 在交互会话或 `rc.elv` 中执行 `use loimi`。 |

`loimi completion <shell>` 不写文件，stdout 只有脚本，适合自行管理。补全不要求守护进程、网络或有效的 KDL。

## 日常排查

```sh
loimi status                  # 服务器健康、运行时间、接口与 DNS
loimi interface list          # 接口 ID、地址和链路
loimi wan status              # 在线：网关正在用什么
loimi wan config              # 在线：期望配置与运行版本
loimi wan inspect             # 离线：本机观测与配置是否相符
loimi lan status
loimi lan config
loimi lan leases
loimi dns resolve example.org AAAA
```

除 `wan inspect` 外，上述命令都需要管理服务。`dns resolve` 默认查 A。`lan start`、`lan stop` 会改变运行状态。`status` 可用不代表客户端能上网。

## 配额与人工维护

在网关本机执行，不需要运行管理服务。默认与网关共用 `network.state-path` 所在目录下的 `governance`；建议部署时使用绝对状态路径。指定 `--state-dir <绝对路径>` 时不读配置，直接使用指定的私有目录。以下示例用独立账本，不改网关策略：

```sh
state=$(mktemp -d) || exit 1
loimi quota add sim 1 --soft 800000000 --hard 1000000000 --state-dir "$state"
loimi quota list --state-dir "$state"
loimi maintenance status --state-dir "$state"
```

`quota` 还可采集接口、按周期查看、估算风险和对账，见[配额账本](quota-usage.md)。维护申请会立即占用窗口并可能影响线路；确认费用和影响后用 `maintenance confirm <ID> --yes`。人工执行完再登记结果，见[维护窗口](maintenance.md)。

## 接口变更

先 `loimi interface list` 选 ID，再 `loimi interface get if-eth0` 读取版本。将示例中的 ID、版本换成实值：

```sh
loimi interface plan if-eth0 admin-up --expected-revision net-1
# 核对计划后才执行，plan_id 来自上一步，幂等键每次新操作须唯一
loimi interface apply if-eth0 --plan-id "$plan_id" --idempotency-key change-42
loimi interface operation --idempotency-key change-42
```

也可用 `interface operation --id <ID>` 查询。结果不确定时先查，不要直接重复执行。`interface set` 只保存期望，`interface reconcile` 可能更改多个接口。不可逆步骤须显式 `--confirm-irreversible`。注意 `ipv4-replace` 不提供新地址时表示删除目标地址。

## 代理

```sh
loimi proxy status
loimi proxy diagnostics -o json > diagnostics.json
loimi proxy check "node A" --network tcp
loimi proxy group list
loimi proxy group select "test feed" "group A" "node A"
loimi proxy group select "test feed" "group A" --reset
loimi proxy subscription refresh "test feed"
```

这些操作以及 `proxy reload`、`proxy pause`、`proxy resume` 都访问运行中的代理。`group select` 默认查询当前组的数字版本，也可用 `--expected-revision` 指定。

`proxy subscription list`、`put`、`delete` 直接操作本地 KDL。写入使用 `list` 中的**文件版本**，不是组版本。发生冲突先核对他人修改。片段及删除示例见[代理指南](proxy.md#在本机管理订阅)。

## 输出和退出码

查询和操作默认 `-o auto`：stdout 为终端时显示摘要，为管道或文件时输出 JSON。`-o text`、`-o json` 或长选项 `--output` 可固定格式。脚本用 `loimi status -o json`，检查退出码后再读取结果。帮助、版本、补全及常驻服务日志不套用结果格式。

成功退出 `0`。参数错误退出 `2`，用法写入 stderr。执行错误退出 `1`，stderr 含具名阶段和错误；使用 JSON 时可读 `stage`、`kind` 等字段。部分接口操作即使失败也会在 stdout 输出报告。