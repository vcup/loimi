# 人工维护窗口

管理员用 `loimi maintenance`（网关主机上）或 WebUI 的 `/maintenance` 页面（远程）申请线路维护、确认影响并记录结果。**申请成功就会占用线路**，运行中的网关会在下次检查时排除绑定该编号的上联，现有会话可能断开。操作前先准备独立的管理通道：远程管理用 TLS + 登录会话，或 TLS + Bearer 管理令牌；不要在维护过程中只依赖被维护的那条线路。

## 申请和确认

以下命令在**网关主机**上运行（账本位于本机私有状态目录），或通过 WebUI `/maintenance` 完成同样操作。用 `loimi -c /etc/loimi/loimi.kdl maintenance status` 指定实际配置。`request` 的参数是 `uplink` 中的 `maintenance-line` 编号。以下假设目标线路编号为 100，预计费用为 200 分。

```sh
loimi maintenance status
loimi maintenance request 100 --cost-cents 200
```

检查返回的线路、费用和影响。后续命令都用返回的**窗口 ID**，请将示例中的 `3` 换成实际值。确认接受费用和断线风险后再执行以下命令。

```sh
loimi maintenance confirm 3 --yes
```

`--yes` 必填，只表示已明确确认。本地 CLI 的访问权限由主机文件权限控制；远程 WebUI/API 的访问权限由登录会话或 Bearer 令牌控制，且必须经 TLS。确认成功后由管理员在外部手动维护。Loimi 不重拨、不操作网卡，也不保证地址改变。

## 登记结果或取消

先核对接口地址和经该接口的实际连通性。已验证恢复且地址未变时可执行以下命令，或在 WebUI 的 `/maintenance` 中登记完成：

```sh
loimi maintenance complete 3 success --address unchanged
loimi maintenance status
```

维护失败用 `loimi maintenance complete 3 failure`。未验证连通性时不要登记成功。`--address` 独立记录观测结果，可取 `unknown`（默认）、`shared`、`changed` 或 `unchanged`。不要提交实际地址、账号或凭据。

不再维护时，用 `loimi maintenance cancel 3` 取消已申请或已确认的窗口，或在 WebUI 中取消。取消和到期都无法停止外部操作。窗口关闭后，线路仍须满足配额和链路健康条件才能恢复选用。

## 远程完成（v0.7.0）

维护的申请、确认、**完成**与取消都可通过鉴权管理 API `POST /api/v1/governance/maintenance` 完成，不再需要登录网关主机执行 CLI：

```sh
# 示例：完成一个已确认窗口（经 TLS 的远程会话或 Bearer 令牌）
# { "op": "complete", "id": 3, "success": true, "address": "unchanged" }
```

WebUI 的 `/maintenance` 页面提供同样的申请、查看、确认、完成和取消动作。`complete` 的 `success` 与 `address` 分开记录：`success` 不证明连通性，`address` 默认 `unknown`，须由管理员实际观测后填写。远程 API 与本地 CLI 共用同一账本目录与费用/时限规则；同一窗口的状态以账本为准，冲突请求返回具名错误而不是静默覆盖。CLI 仍可用于主机本地操作与脚本。

> **v0.7.0 实现状态**：WebUI `/maintenance` 的完成表单、维护模块的 `complete` 与 `POST /api/v1/governance/maintenance` 的 `complete` 分支已落地（`address` 省略时默认 `unknown`）；产品测试 `tests/product/operations.rs` 的 `maintenance_complete_records_an_omitted_address_as_unknown` 与 WebUI 表单检查通过，见 [v0.7.0 验收](v0.7.0-acceptance.md) §6。

## 时限与记录

- 每条线路只能有一个活动窗口。从申请起 900 秒内有效，确认不会延长时限。下次调用或监督器检查时结算超时。
- 每次申报 0–1000 分。滚动一小时内每条线路最多确认两次，同一状态目录内已确认的费用合计最多 1000 分。确认后取消、失败或超时仍占额度。实际费用由管理员核实。
- `loomi maintenance status -o json` 的 `history` 包含每次阶段变化及其 Unix 秒时间。最多保存 4096 个窗口，最后变更满 30 天后在检查时清理。时钟回退或历史不一致时会拒绝受理。

## 与网关共用记录

CLI 直接读写 [配额账本所在的私有目录](quota-usage.md#状态目录)，无需启动网关。默认取 KDL 中 `network` 的 `state-path` 同级目录 `governance`。显式指定 `loomi maintenance status --state-dir /var/lib/loomi/governance` 会跳过配置读取。请在整个工作流中使用同一目录。systemd 部署下使用 `StateDirectory=loomi` 内的目录（例如 `/var/lib/loomi/governance`），确保服务用户可写。

WebUI 的 `/maintenance` 页面与鉴权 `POST /api/v1/governance/maintenance` 可申请、查看、确认、完成和取消窗口。本机 CLI 仍可用于应急或脚本；远程管理员不需要登录主机。远程管理必须启用 TLS，见[配置手册](configuration.md#tls-与远程访问)与[部署指南](gateway-quickstart.md#远程管理的最小配置)。

## 管理员账号锁定与恢复

管理员登录失败会累计计数：第 5 次失败起按指数退避（30 秒起，单次最多 1 小时），退避期间正确密码也会被拒绝并返回 `rate_limited` 与 `retry_after_seconds`。累计 20 次失败后进入 15 分钟锁定，返回 `kind: "locked"`、`retry_after_seconds`（同时写入 `Retry-After` 头）以及 `loimi admin reset-password` 的本地/远程恢复命令提示。**锁定是时间窗而不是永久标志**：窗口到期后自动解除，下一次尝试重新从 1 计数；期间任何一次成功登录都会清零失败计数。状态文件 `login-state.json` 的 schema 为 v2（新增 `locked_until`），旧的 v1 文件（缺少该字段或永久 `locked`）按已过期处理，不会把唯一管理员永久锁在门外。

锁定或忘记密码时，按可用的管理通道选择一种恢复方式：

- **等待窗口结束**：15 分钟后用原密码登录。适用于仍能等待、且密码未丢失的情况。
- **本机重置密码（break-glass）**：网关主机上运行 `loimi admin reset-password --password-stdin`（交互终端会读取两遍且不回显）。该命令直接改状态目录、不经过管理 API，会清除失败计数/退避/锁定，并同时清空 TOTP、恢复码、撤销全部会话；执行前会在 stderr 打印将失效的会话数。
- **远程重置密码**：`loimi admin reset-password --remote --password-stdin`（可加 `--server https://gw.example:8787`）。远程接口只接受 Bearer 管理令牌，需 TLS，效果与本机重置相同。
- **仅解锁、不改密码**：`POST /api/v1/admin/unlock`，请求体为 `{}` 或 `{"username": "admin"}`，只接受 Bearer 管理令牌（会话 cookie 返回 403 `bearer_required`，无凭证返回 401）。成功返回 `status: "unlocked"`、`username` 与 `cleared`（本次是否真的清除了计数或锁定）；它只清除失败计数、退避与锁定，**不改变密码、TOTP 和现有会话**。用户名不匹配返回 404 `username_mismatch`，尚未创建管理员返回 404 `not_configured`。

```sh
# 仅解除锁定（管理令牌经环境变量传入，避免写入 shell 历史）
curl -fsS -X POST https://gw.example:8787/api/v1/admin/unlock \
  -H "Authorization: Bearer $LOIMI_MANAGEMENT_TOKEN" \
  -H 'Content-Type: application/json' -d '{}'
```

`login-state.json` 无法解析时，普通登录按失败关闭处理（返回 500 `auth_storage`，不会静默重置计数）；上述 `reset-password` 与 `unlock` 恢复命令会直接替换损坏的记录，因此仍可恢复，无需手工编辑状态文件。登录、会话与 admin 接口的完整行为见[命令行手册](cli.md)；状态目录与权限见[配置手册](configuration.md#tls-与远程访问)。
