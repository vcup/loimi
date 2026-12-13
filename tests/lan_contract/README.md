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

Python 快速回归保留完整可达集和每个变异的可重放首个反例，不把声明的 71,693,569 个变异对当作已执行数。默认 Rust 合同门禁独立运行六域 88 个变异的两种遍历：快速遍历在有反例且访问了该变异的所有事件种类后退出；完整遍历走到触发范围末尾。逐一比较两种遍历的裁决与完整首个反例，并检查完整访问数。网络操作另按 `dec2b8f` 审计快照核对 26 个变异的裁决、访问数、差异数和完整首个反例。

不恢复旧 CLI/Make 入口、产物缓存或旧后端注释字符串；外来资源拒绝和租约身份仍独立检查。

这是契约集成，不是内核或产品验收。真实产品接口另见 `crates/loimi-core/tests/lan.rs` 的租约、DHCP 帧、配置与命名空间记录测试；真实 NAT 仍须独立隔离 VM 证据。
