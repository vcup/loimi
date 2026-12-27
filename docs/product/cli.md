# loimi 命令行

直接运行 `loimi` 查看命令，不创建文件、不开端口。`loimi --help` 看示例，`loimi proxy subscription put --help` 看某个动作的参数，`loimi --version` 看版本。loimi 通常无头运行，管理员在主机之外操作；远程命令通过 `--server` 与 TLS 访问管理服务，不需要登录主机或使用本机终端。

## 全局选项与远程访问

| 选项 | 作用 | 说明 |
| --- | --- | --- |
| `-c, --config <FILE>` | KDL 配置路径 | 优先于 `LOIMI_CONFIG`；默认工作目录的 `loimi.kdl`。用于本地命令与从配置推导连接参数 |
| `--server <URL>` | 管理服务地址 | 优先于 `LOIMI_SERVER`；例如 `https://gw.example:8787`。非回环只接受 HTTPS |
| `--ca <FILE>` | 自签/自定义证书信任锚 | 优先于 `LOIMI_CA`；PEM 或 DER。自签证书跨主机访问时必须提供，或配置 `management.tls.ca-file` |
| `-o, --output <MODE>` | `auto`、`text`、`json` | `auto` 在终端显示摘要，管道输出 JSON |

没有 `--insecure` 或跳过证书校验的选项。客户端始终校验证书与主机名：SNI/校验名取配置 `management.tls.server-name`，未设置时取 URL 主机名。`--server` 缺省时，客户端从配置的 `management.listen` 与 `management.tls` 推导 scheme 与地址；本机可自动信任 state dir 中的自签证书。非回环明文 HTTP 被拒绝。**会话 cookie 只用于浏览器**；CLI 使用配置中的管理令牌作为 Bearer 凭据。

## 初次使用

在自己的空私有目录（如临时部署或隔离测试）运行：

```sh
loimi quickstart
```

`quickstart` 生成仅回环、0600 的 `loimi.kdl` 与显式 state-dir，启动管理服务并在启动日志打印一次性 bootstrap 链接。**首次建号不自动登录**：打开链接创建管理员账号后跳到登录页，再用新凭据登录。按 Ctrl+C 停止试用。`quickstart` 只接受未编辑过的试用配置，不启动网关转发。

正式部署先生成文件，编辑、预检后再启动；`init` 不覆盖已有文件：

```sh
loimi config init -c gateway.kdl
# 编辑 gateway.kdl：management.listen / tls / state-dir 等
loimi config check -c gateway.kdl
loimi serve -c gateway.kdl
```

远程管理部署见[部署指南](gateway-quickstart.md)。`config check` 不验证 DNS 可达性或实际转发。`serve --start-lan` 会接管配置的网络服务，操作前请读[部署指南](gateway-quickstart.md)。

## 首次引导与登录

启动日志中的链接形如 `https://<主机>:<端口>/bootstrap?t=<token>`（或配置的 `management.public-url`）。用浏览器打开并填写用户名与密码；成功后跳 `/login?reason=setup-complete`。有用户后 `/bootstrap` 与 bootstrap API 不可用。bootstrap token 只用于首次建号；管理令牌仍是 CLI/Bearer 与 break-glass 凭据。

WebUI 登录使用服务端会话 cookie 与 CSRF 令牌，不把令牌存入浏览器存储。登录失败会限速（5 次后指数退避；20 次后锁定 15 分钟，到期自动解除，`locked` 响应带 `retry_after_seconds`/`Retry-After`）。锁定或忘记密码时用下一节的恢复命令，或用 Bearer-only `POST /api/v1/admin/unlock` 只解除锁定（见[维护窗口](maintenance.md#管理员账号锁定与恢复)）。

## 远程恢复与本地逃生

恢复动作同时有本地与远程两条路径。远程路径要求管理服务启用 TLS 并使用 Bearer 管理令牌；本地路径不经过网络，在管理面不可用或配置错误时仍可用。

```sh
# 链接丢失或尚未建号：轮换 bootstrap token（仅无用户时有效）
loimi admin reset-bootstrap
loimi admin reset-bootstrap --remote

# 忘记密码 / 账号锁定 / TOTP 与恢复码都丢失
loimi admin reset-password
loimi admin reset-password --remote
loimi admin reset-password --remote --username admin --password-stdin < password-file

# 只撤销全部会话
loimi admin revoke-sessions
loimi admin revoke-sessions --remote
```

`loimi admin` 的动词位置固定为 `loimi admin <verb>`；`--remote` 是全局选项，也可与 `--server`、`--ca`、`-c` 组合。

`reset-password` **不接收命令行密码参数**；在终端交互读取两遍（不回显），或在脚本中用 `--password-stdin`（只读第一行）。`--username` 可选，默认唯一管理员；用户名不匹配返回 404 `username_mismatch`，无账号返回 404 `not_configured`。执行前把将失效的会话数打印到 stderr（本地）或由响应返回 `revoked_sessions`（远程）；重置会清空 TOTP、恢复码与失败计数并撤销全部会话。密码不会写入日志或输出。`reset-bootstrap` 不需要二次确认，只在无用户时有效（已有用户返回 409 `already_configured`，并指向 `reset-password`），成功时只返回一次新链接/令牌。远程命令使用 `--server`、`--ca` 或配置中的 TLS 地址；远程 admin 接口只接受 Bearer 管理令牌，拒绝会话 cookie。退出码：成功 0，执行错误 1（stderr 为具名错误信封，管道输出 JSON），用法错误 2。

账号、会话、引导与失败计数保存在 state dir（目录 0700、文件 0600）：`bootstrap.json`（仅 token 的 sha256 哈希）、`account.json`（PBKDF2-HMAC-SHA256 210000 次迭代的版本化密码记录、TOTP 密钥与恢复码哈希）、`sessions.json`（会话哈希、公开 ID 与 CSRF）、`login-state.json`（失败/退避/锁定）以及 `auth.lock` 串行锁。

## Shell 补全

通过[安装脚本](../../packaging/install.sh)部署时，二进制同时生成并安装六种原生补全。重开终端后试 `loimi proxy sub<Tab>`、`loimi proxy check edge --network <Tab>`、`loimi quota show <Tab>`。候选来自命令定义，包含子命令、选项、固定值和路径，不连接管理 API，也不读取配置来猜测节点名。

只复制了二进制？先将 `loimi` 放在 `PATH`，再选自己的 shell 执行一条命令。`--install` 写入当前用户的补全文件并打印启用步骤，不修改启动文件。更换单文件版本后重新执行即可。

| Shell | 仅单文件用户执行 | 如何加载 |
| --- | --- | --- |
| Bash | `loimi completion bash --install` | 启用 bash-completion 后自动发现；没有它也可 `source <(loimi completion bash)`。 |
| Zsh | `loimi completion zsh --install` | 系统安装由 `compinit` 发现。用户安装按提示在 `compinit` 后 `source`，或把文件所在目录提前加入 `fpath`。 |
| Fish | `loimi completion fish --install` | 新会话自动发现；当前会话可用 `loimi completion fish | source`。 |
| Nushell | `loimi completion nushell --install` | 新版 Nu 启动时读取用户或系统 autoload 目录。 |
| PowerShell | `loimi completion powershell --install` | 用户安装按提示点加载；系统安装在 `$PROFILE` 加 `. /usr/local/share/loimi/completions/loimi.ps1`。 |
| Elvish | `loimi completion elvish --install` | 在交互会话或 `rc.elv` 中执行 `use loimi`。 |

`loimi completion <shell>` 不写文件，stdout 只有脚本，适合自行管理。补全不要求守护进程、网络或有效的 KDL。

## 日常排查

以下在线命令访问管理服务；从管理员所在机器执行时加 `--server`/`--ca`，或先配置好 `-c`：

```sh
loimi --server https://gw.example:8787 --ca ca.pem status   # 服务器健康、运行时间、接口与 DNS
loimi interface list          # 接口 ID、地址和链路
loimi wan status              # 在线：网关正在用什么
loimi wan config              # 在线：期望配置与运行版本
loimi wan inspect             # 离线：本机观测与配置是否相符
loimi lan status
loimi lan config
loimi lan leases
loimi dns resolve example.org AAAA
```

除 `wan inspect` 与本地 admin/quota/maintenance 命令外，上述命令都需要管理服务。`dns resolve` 默认查 A。`lan start`、`lan stop` 会改变运行状态。`status` 可用不代表客户端能上网。运维操作列表与详情在 WebUI 的 `/operations` 与 `GET /api/v1/operations` 查看（`interface operation --id/--idempotency-key` 查询单个操作）；本版 CLI 未提供独立的 `operations list` 子命令。

## 配额与人工维护

配额账本与维护窗口在**网关主机**上执行，不需要运行管理服务；它们通过主机上的私有状态目录工作。默认与网关共用 `network.state-path` 所在目录下的 `governance`；建议部署时使用绝对状态路径。指定 `--state-dir <绝对路径>` 时不读配置，直接使用指定的私有目录。以下示例用独立账本，不改网关策略：

```sh
state=$(mktemp -d) || exit 1
loimi quota add sim 1 --soft 800000000 --hard 1000000000 --state-dir "$state"
loimi quota list --state-dir "$state"
loimi maintenance status --state-dir "$state"
```

`quota` 还可采集接口、按周期查看、估算风险和对账，见[配额账本](quota-usage.md)。维护窗口的申请、确认、完成与取消也可在 WebUI 的 `/maintenance` 或经认证的 `POST /api/v1/governance/maintenance` 完成（**包含 `complete`**）；维护完成不再只能靠本机 CLI。人工执行完再登记结果，见[维护窗口](maintenance.md)。

## 接口变更

先 `loimi interface list` 选 ID，再 `loimi interface get if-eth0` 读取版本。将示例中的 ID、版本换成实值：

```sh
loimi interface plan if-eth0 admin-up --expected-revision net-1
# 核对计划后才执行，plan_id 来自上一步，幂等键每次新操作须唯一
loimi interface apply if-eth0 --plan-id "$plan_id" --idempotency-key change-42
loimi interface operation --idempotency-key change-42
```

也可用 `interface operation --id <ID>` 查询。结果不确定时先查，不要直接重复执行。`interface set` 只保存期望，`interface reconcile` 可能更改多个接口。不可逆步骤须显式 `--confirm-irreversible`；`interface reconcile` 也可用可重复的 `--confirm-interface <ID>` 只确认某个接口的不可逆步骤，未确认的不可逆或不可观察接口会以具名 failed operation 出现在报告里且零写入，其余接口照常收敛。计划的 `expires_at` 是建议有效期而非硬拒绝：超过后 apply 仍会重新观察接口、校验 revision/身份/自锁并按最新状态重算步骤，并在计划/操作上带过期提示；`plan_id` 在内存保留窗口外或接口身份变化时需重新 plan。注意 `ipv4-replace` 不提供新地址时表示删除目标地址。操作列表见 WebUI `/operations` 或 `GET /api/v1/operations`。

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

`proxy subscription list`、`put`、`delete` 直接操作本地 KDL 或 `proxy.subscription-store`（配置了 store 时）。写入使用 `list` 中的**文件版本**，不是组版本。发生冲突先核对他人修改。片段及删除示例见[代理指南](proxy.md#订阅存储与远程管理)。WebUI 的 `/proxy` 页面与远程管理 API 是推荐方式，不需要在主机上编辑只读配置。

## 输出和退出码

查询和操作默认 `-o auto`：stdout 为终端时显示摘要，为管道或文件时输出 JSON。`-o text`、`-o json` 或长选项 `--output` 可固定格式。脚本用 `loimi status -o json`，检查退出码后再读取结果。帮助、版本、补全及常驻服务日志不套用结果格式。

成功退出 `0`。参数错误退出 `2`，用法写入 stderr。执行错误退出 `1`，stderr 含具名阶段和错误；使用 JSON 时可读 `stage`、`kind` 等字段。部分接口操作即使失败也会在 stdout 输出报告。证书错误、明文拒绝与未认证均以具名错误和非零退出报告，不打印令牌。

常驻 `serve` 的退出码按清理是否确认区分：普通 SIGINT/SIGTERM 正常收尾仍退出 `0`；SIGTERM 收尾有界，若清理未能确认（LAN lifecycle worker 仍占用 gate/事务、data-plane driver 未在宽限内完成，或最终 LAN 释放失败/超时），进程仍在界内退出但退出码为 `1`，stderr 输出 `status=failed`、`stage=serve`、`kind=stop_incomplete` 的失败信封并记录 WARN 日志。这是进程退出路径的汇报，不是新的 HTTP kind：`stop_incomplete` 与 `serve` 已分别在本节的 kind 表与阶段表中；它不谎报为 `outcome_unknown`/`lifecycle_busy`，也不加 `operator_action=restart_process`（那是 HTTP 未答复调用的出口）。

### 错误分类与结构化事实

CLI 不把网关的具名 `kind` 压成泛泛的 `request_failed`：网关发送的 `kind`（或没有 `kind` 时的 `outcome`）经一张数据表映射，表外的词才回退为 `request_failed`；未知 `stage` 回退为 `client_status`。当前保留的类别包括：

- 生命周期与租约：`lan_already_running`、`lan_lock`、`lease_lock`、`already_started`、`already_starting`、`already_stopping`、`stop_incomplete`、`lan_disabled`、`outcome_unknown`、`lifecycle_busy`；
- NAT 与转发：`nat_ebpf`、`nat_unavailable`、`nat_foreign_table`、`nat_readback`、`forwarding_state`、`forwarding_write`、`forwarding_readback`、`forwarding_foreign`、`forwarding_unavailable`、`forwarding_foreign_namespace`、`forwarding_legacy_baseline`、`forwarding_state_no_namespace`；
- 源校验：`source_validation_unconfigured`、`source_validation_unknown_interface`、`source_validation_override`、`source_validation_foreign`、`source_validation_foreign_namespace`、`source_validation_state_no_namespace`、`source_validation_readback`、`source_validation_unreadable`、`source_validation_write`、`source_validation_state`；
- 加权与路由：`preference_conflict`、`unavailable`、`bind_failed`、`route_unavailable`、`address_unavailable`；以及网络变更的 `irreversible_unconfirmed`、`self_lock`、`plan_not_found`、`plan_mismatch`、`revision_conflict`、`idempotency_conflict`、`precondition_failed`、`observe_unknown`；
- 认证与引导：`invalid_credentials`、`totp_required`、`rate_limited`、`locked`、`csrf_failed` 等；以及代理、DNS、PPP 和系统阶段的具名类别。

`stage=serve` 是 `serve` 常驻服务的阶段，`kind=stop_incomplete` 在 SIGTERM 收尾未确认时出现在该阶段的失败信封中（见上节）；其他生命周期 kind 仍按上表保留。`kind` 之外，网关错误信封中的 `details` 标量（如 `status_path`、`retry`、`operator_action`、冲突版本）会以有界（400 字符）的 `key=value` 摘要附在 CLI 错误消息末尾；凭证形键名（`token`、`password`、`secret`、`credential`、`authorization`、`cookie`）、URL 与 `bearer` 内容被省略，嵌套对象/数组不展开，以免凭据藏在无名嵌套值里绕过键名检查。`stage`、`kind`、`status`、`operator_action` 等顶层字段单独输出。`kind` 与 `outcome` 都不在表内时仍是 `request_failed`，表示未分类失败而非已确认拒绝。
