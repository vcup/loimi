# LAN 合同行为回归

仓库根执行 `TMPDIR=$PWD/target python3 -B -m unittest discover -s tests/lan_contract`。仅用标准库，在进程内运行，无 CLI、旧 JSON 证据或宿主网络依赖。

| 原行为 | unittest 对应检查 | 失败判据 |
| --- | --- | --- |
| lease_book | LeaseBookTests | 恢复、过期、续租、隔离、冲突或写失败后的内存与持久化不符 |
| lifecycle | LifecycleTests | 绑定与回滚顺序错误，锁、外来资源、基线或重启债务处理错误，未清理却报已停用 |
| dhcp_wire | DhcpFrameTests | 隔离客户端收到 OFFER、NAK 原因或计数器错误、泄露同伴状态 |
| dhcp_request | DhcpRequestTests | 36 组分类、续租、静默、标识或计数器与契约不符；对照 Rust DhcpCounters 字段 |
| config_gate | ConfigGateTests | 相对路径获准、身份或命名空间记录冲突 |
| forwarding_owner | ForwardingOwnershipTests | 接管外部、过期或不同命名空间记录，丢失首次基线 |
| 独立性和反例 | AnsweringTheTestReviewTests、DifferentialTests | 同源偏差未被不变量发现、关闭差分未失败、88 个缺陷注入缺项、遗漏事件种类、反例无法重放或正常执行器也出错 |
| 跨层 | ContractIntegrationTests | 同一持久租约在拒绝、隔离、过期、重新分配和确认时与帧层矛盾；六域任一可达状态最短路径树边或初始事件偏离独立预期或违反不变量 |

Python 快速回归保留完整可达集和每个变异的可重放首个反例，不把声明的 71,693,569 个变异对当作已执行数。默认 Rust 合同门禁独立运行六域 88 个变异的两种遍历：快速遍历在有反例且访问了该变异的所有事件种类后退出；完整遍历走到触发范围末尾。逐一比较两种遍历的裁决与完整首个反例，并检查完整访问数。网络操作另按 `dec2b8f` 审计快照及 P1-8(d) 重基线核对 26 个变异的裁决、访问数、差异数和完整首个反例；原始 dec2b8f 快照保留在同一 fixture 的 `previous_dec2b8f_audit` 与 `rebaseline` 字段，仅 3 个变异因按接口确认语义改变计数，其余 23 个逐字一致。

不恢复旧 CLI/Make 入口、产物缓存或旧后端注释字符串；外来资源拒绝和租约身份仍独立检查。

这是契约集成，不是内核或产品验收。真实产品接口另见 `crates/loimi-core/tests/lan.rs` 的租约、DHCP 帧、配置与命名空间记录测试；真实 NAT 仍须独立隔离 VM 证据。

**已知模型滞后（P0-4/P0-5）**：本 Python 模型仍描述放宽前的 LAN 失败域语义（`bind_failed` 与坏租约 → `需恢复`；命名空间/旧版/无化身/不可读记录仍被当作启动拒绝；租约重复记录整书拒绝）。Rust 实现与 `crates/loimi-core/tests/lan.rs` 已改为：先绑定后 NAT；确认清理的失败回到 `已停用` 且可重试、只有未确认清理才 `需恢复`；不可证明记录不 adopt/不删除/不还原但不再阻断启动，状态报告 `restore_pending`，活着的 foreign 记录仍拒绝；租约重复/无效记录逐条隔离。该模型待独立重基线（需要同步 lifecycle、forwarding_owner 并重钉 pairs/mutant 数），当前 146 项通过只证明旧模型自洽，不构成新语义的合同验证；新语义由 Rust 测试与 `docs/research/coexistence-tolerance.md` 记录。
