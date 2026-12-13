# v0.4.0 候选验收记录

候选构建不等于正式发布。以[验收清单](v0.4.0-acceptance.md)和[联合验收合同](dns-wan-contract.md)为准，不沿用 v0.3.0 的测试结果或批准。源代码审计以 `dec2b8f` 为基线，原始暂存树保存在本地 `refs/backup/pre-review-v040`。

## 代码审查确认的发布限制

- 加权模式允许相同网关和相同前缀，但拒绝重复本机 IPv4 与加权 IPv6。主备、多线 ECMP 和单线 PD 不能代替同址隔离及双栈多线重编号验收。
- DNSSEC 验证仅接受安全证明；未签名委派尚不能凭经验证的否定证明区分于无效链。不能直接放行所有 `Insecure`。
- 配额采样、策略应用和维护窗口有独立入口，尚不能证明 `serve` 对实际转发按账期、预算和维护状态自动排除或恢复线路。
- WebUI 保存并读回配置不等于重启后实际转发成功。断电后旧 TC 挂载的处置也需独立验证。

## 取证方式

`make version-check` 校验版本。`make product-single-test` 覆盖单文件安装、隔离来宾与 Chrome；`make product-vm-verify` 单独核验三机现场。静态路由和无转换失败对照分开报告。`make review-candidate` 只绑定提交，不代表复审批准。发布要求指定模型独立复审并通过 `make verify` 与 `make verify-all`。
