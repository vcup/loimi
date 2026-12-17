# 人工维护窗口

本机管理员用 `loimi maintenance` 申请线路维护、确认影响并记录结果。操作前先准备独立的管理通道。**申请成功就会占用线路**，运行中的网关会在下次检查时排除绑定该编号的上联，现有会话可能断开。

## 申请和确认

在网关的工作目录运行以下命令，或用 `loimi -c /etc/loimi/loimi.kdl maintenance status` 指定实际配置。`request` 的参数是 `uplink` 中的 `maintenance-line` 编号。以下假设目标线路编号为 100，预计费用为 200 分。

```sh
loimi maintenance status
loimi maintenance request 100 --cost-cents 200
```

检查返回的线路、费用和影响。后续命令都用返回的**窗口 ID**，请将示例中的 `3` 换成实际值。确认接受费用和断线风险后再执行以下命令。

```sh
loimi maintenance confirm 3 --yes
```

`--yes` 必填，只表示已明确确认。CLI 的访问权限由本机文件权限控制。确认成功后由管理员在外部手动维护。Loimi 不重拨、不操作网卡，也不保证地址改变。

## 登记结果或取消

先核对接口地址和经该接口的实际连通性。已验证恢复且地址未变时可执行以下命令。

```sh
loimi maintenance complete 3 success --address unchanged
loimi maintenance status
```

维护失败用 `loimi maintenance complete 3 failure`。未验证连通性时不要登记成功。`--address` 独立记录观测结果，可取 `unknown`（默认）、`shared`、`changed` 或 `unchanged`。不要提交实际地址、账号或凭据。

不再维护时，用 `loimi maintenance cancel 3` 取消已申请或已确认的窗口。取消和到期都无法停止外部操作。窗口关闭后，线路仍须满足配额和链路健康条件才能恢复选用。

## 时限与记录

- 每条线路只能有一个活动窗口。从申请起 900 秒内有效，确认不会延长时限。下次调用或监督器检查时结算超时。
- 每次申报 0–1000 分。滚动一小时内每条线路最多确认两次，同一状态目录内已确认的费用合计最多 1000 分。确认后取消、失败或超时仍占额度。实际费用由管理员核实。
- `loimi maintenance status -o json` 的 `history` 包含每次阶段变化及其 Unix 秒时间。最多保存 4096 个窗口，最后变更满 30 天后在检查时清理。时钟回退或历史不一致时会拒绝受理。

## 与网关共用记录

CLI 直接读写 [配额账本所在的私有目录](quota-usage.md#状态目录)，无需启动网关。默认取 KDL 中 `network` 的 `state-path` 同级目录 `governance`。显式指定 `loimi maintenance status --state-dir /var/lib/loimi/governance` 会跳过配置读取。请在整个工作流中使用同一目录。

WebUI 的 `/wan` 页面和需管理令牌的 `POST /api/v1/governance/maintenance` 可申请、查看、确认和取消窗口。完成结果只通过本机 CLI 登记。
