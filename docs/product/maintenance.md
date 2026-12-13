# 人工维护窗口

WebUI 的 `/wan` 页面和需管理令牌的 `POST /api/v1/governance/maintenance` 支持申请、查看、确认和取消。完成结果仅通过本机 CLI 登记。状态和阶段历史存放在 `network.state_path` 同级的私有 `governance` 目录。

`loimi local maintenance --state-dir /absolute/private/path` 每次从标准输入处理一个 JSON 对象；要与 WebUI 共用记录，请传入上述 `governance` 目录。CLI 仅供有权访问该目录的管理员使用。Loimi 锁定目录；`authorized` 表示已看过影响并明确确认，不承担身份认证。

```json
{"op":"request","line":1,"cost_cents":200}
{"op":"confirm","id":1,"authorized":true}
{"op":"complete","id":1,"success":true,"address":"unchanged"}
```

使用申请返回的实际窗口编号。申请立即占用该线路，预览提示会话可能断开。确认成功后由管理员在外部手动维护，Loimi 只记录结果（`external_manual`），不操作网卡、不重拨、不保证换址。独立记录成功与否及地址观测 `unknown`、`shared`、`unchanged` 或 `changed`，不要提交原始地址、账号或凭据。

恢复网络后，核对目标接口地址及通过该接口的实际可达性。未验证数据面的恢复不要登记为成功；`address` 在未观测时填 `unknown`。

从申请起 900 秒内有效，下次调用结算超时。`{"op":"cancel","id":1}` 可取消申请或已确认窗口，无法停止外部操作。滚动一小时每线最多确认两次，同一滚动小时内全目录已确认申报费用合计最多 1000 分。已确认后取消、失败或超时仍占额度。实际费用由管理员核实。

`{"op":"status"}` 查看窗口及 `history`（每次状态变化及其 Unix 秒时间）。最多保存 4096 个窗口，最后变更满 30 天后在调用时清理。时钟回退或历史不一致时拒绝受理。
