# LAN 合同行为回归

仓库根执行 `TMPDIR=$PWD/target python3 -B -m unittest discover -s tests/lan_contract`。仅用标准库，在进程内运行，无 CLI、旧 JSON 证据或宿主网络依赖。

| 原行为 | unittest 对应检查 | 失败判据 |
| --- | --- | --- |
| lease_book | LeaseBookTests | 恢复、过期、续租、隔离、冲突或写失败后的内存与持久化不符 |
| lifecycle | LifecycleTests | 先绑定后 NAT、绑定/坏租约/能力缺口/确认与未确认清理、DNS 独立失败域、七种记录形态（外来/不可证明）、基线或重启债务处理错误，未清理却报已停用 |
| dhcp_wire | DhcpFrameTests | 隔离客户端收到 OFFER、NAK 原因或计数器错误、泄露同伴状态 |
| dhcp_request | DhcpRequestTests | 36 组分类、续租、静默、标识或计数器与契约不符；对照 Rust DhcpCounters 字段 |
| config_gate | ConfigGateTests | 相对路径获准、身份或命名空间记录冲突 |
| forwarding_owner | ForwardingOwnershipTests | 接管活着的 foreign 记录，或对不可证明记录（命名空间/旧版/无化身/不可读）做 adopt/删除/还原；丢失首次基线 |
| 独立性和反例 | AnsweringTheTestReviewTests、DifferentialTests | 同源偏差未被不变量发现、关闭差分未失败、90 个缺陷注入缺项、遗漏事件种类、反例无法重放或正常执行器也出错 |
| 跨层 | ContractIntegrationTests | 同一持久租约在拒绝、隔离、过期、重新分配和确认时与帧层矛盾；六域任一可达状态最短路径树边或初始事件偏离独立预期或违反不变量 |

Python 快速回归保留完整可达集和每个变异的可重放首个反例，不把声明的 78,419,642 个变异对当作已执行数。六半各自的变异接缝为 15/38/5/20/4/10（合计 92 条接缝；`unprovable-record-adopted` 与 `foreign-record-adopted` 同时由 lifecycle 与 forwarding_owner 声明，注册表去重后 90），每个变异只在其声明它的半上被检查。Rust 合同门禁（`tests/contracts`，`make test-contract-matrix`）独立运行它自己的模型与变异：快速遍历在有反例且访问了该变异的所有事件种类后退出；完整遍历走到触发范围末尾。逐一比较两种遍历的裁决与完整首个反例，并检查完整访问数。网络操作另按 `dec2b8f` 审计快照及 P1-8(d) 重基线核对 26 个变异的裁决、访问数、差异数和完整首个反例；原始 dec2b8f 快照保留在同一 fixture 的 `previous_dec2b8f_audit` 与 `rebaseline` 字段，仅 3 个变异因按接口确认语义改变计数，其余 23 个逐字一致。

不恢复旧 CLI/Make 入口、产物缓存或旧后端注释字符串；外来资源拒绝和租约身份仍独立检查。

这是契约集成，不是内核或产品验收。真实产品接口另见 `crates/loimi-core/tests/lan.rs` 的租约、DHCP 帧、配置与命名空间记录测试；真实 NAT 仍须独立隔离 VM 证据。

## 当前模型（P0-4/P0-5 重基线后）

本 Python 模型已与 `crates/loimi-core/src/lan` 的放宽后语义对齐：

- **先绑定后 NAT**：`start` 顺序为 阶段守卫 → 租约锁 → 能力缺口探测 → 读租约书 → 绑定套接字 → NAT/记录 apply → activate → 发布。绑定失败不拥有任何内核状态，回到 `已停用` 且释放锁；坏租约文件在绑定前停止；能力缺口在阶段离开 `Stopped` 前拒绝。
- **失败域分开**：只有绑定后失败且清理无法确认才 `需恢复` 并保留锁与基线；确认清理的失败回到 `已停用` 且可重试。DNS 绑定失败是独立失败域：DHCP 继续服务、状态仍为 `运行中`、`dns_bind_error` 记录角色/地址/消息、DHCP option 6 省略，`stop` 清除它。
- **七种记录形态**：`absent`/`ours` 可写，`foreign` 是唯一仍拒绝的活所有者（零写入，`forwarding_foreign`），`foreign_namespace`/`legacy`/`superseded`/`unreadable` 不可证明——不 adopt、不还原、不删除、不阻断启动，观测报 `restore_pending`/`nat_forwarding_pending`，`Stopped` 下仍可为 `已停用`。
- **状态字**：`Running` 下的观测不是 `运行中` 即 drift（不可证明记录且无自有资源除外）；`Stopped` 只在自有资源、观测本身为 `需恢复`（活 foreign、不可读 sysctl、drift）或仍欠基线时才是 `需恢复`。

### 尚未进入 Python 模型的域

以下事实由 Rust 合同测试（`tests/contracts/src/*.rs`）与 `crates/loimi-core/tests/lan.rs` 覆盖，本 Python 模型**不**声称验证：

- **租约逐条隔离**：`LeaseBook::load` 对无效（空/超长 client、未知 state、坏地址）与重复（client 或地址冲突）记录逐条丢弃并计入 `RestoreReport`；本模型只区分「文件级损坏 → 整书拒绝」与「过期/池外丢弃」。
- **源地址校验（rp_filter）**：`source_validation.rs` 的策略（`off`/`rp_filter`）、strict 判定、`conf.all` override、第三方 namespace 与 restore_pending 第三观察不在本模型中；lifecycle 的 NAT 观测只区分自有/干净/不可读/活 foreign/不可证明。
- **ownct eBPF 后端**：`backend/ebpf.rs` 的 attachments 注册、`ownct_missing`/`ownct_readback`/`ownct_present` 词投影与 capability 探测细节；本模型把数据面资源压缩为一个 `owned` 布尔。
- **文件系统/内核/并发真实语义**：不证明 Rust、内核、NAT、崩溃一致性或 fsync。
