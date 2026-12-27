# 与已有网络配置共存：宽容启动实施记录

日期：2026-12-20。目标：loimi 不因外部已有的默认路由、地址集合、探测主机路由、策略规则/路由、代理守卫资源或 `rp_filter` 全局值而拒绝整个网关启动；保留外部资源，只安装/清理可证明属于 loimi 的资源，并在状态中如实区分自有、共享、外部与降级。

## 判定原则

1. 外部已有默认路由/额外地址/同目标主机路由/同优先级规则或同表路由/代理表 19536 与优先级 100（或代理实际要用的空闲表/优先级）/`conf.all.rp_filter=2` 视为可共存配置：保留原状，loimi 安装自己的资源（代理守卫改用空闲表/更早优先级），或跳过无法安全安装的部分并在状态中报告。
2. 自有身份必须可证明：静态 WAN → journal claim（interface/index/gateway/随机高 bit metric）+ `proto 242`；DHCP → `proto dhcp`、dev、prefsrc、`metric 4243`；PPP → dev、`proto static`、prefsrc、无 gateway、`metric 0`；加权默认 → `proto static`、`metric 4242` 与完整 nexthop 集合；ownct → 进程内 registry；转发/反向路径 → lease digest + 命名空间化身；代理 → `/run` 锁 + 快照。
3. 不能证明就不认领：同形但无记录/快照的外部资源保留，不纳入清理；无法安装时报告降级或外部状态，不把外部资源说成自有成功。
4. 仍拒绝的启动前提：配置语法/语义错误，静态 WAN 接口不存在/未 UP，同名 PPP 接口，LAN lease 锁与**活着的**外部所有权（`forwarding_foreign`/`source_validation_foreign`，即同命名空间另一 slice 的记录）、ownct 归属失败、NAT/ownct 能力失败，加权配置语义错误等。
   - **不可证明的旧记录不再阻断启动（P0-5）**：另一命名空间化身、旧版本默认名、无化身记录、pre-global 文件或不可读的记录不 adopt、不删除、不还原、不写 sysctl；启动照常进行，状态以 `restore_pending` + 记录路径 + 该记录的原因词报告。
   - **端口绑定失败不再是回收债务（P0-4）**：`start` 先 reserve 套接字再写 NAT/sysctl；端口被占记为可重试的 `已停用` + `bind_failed:`，不留下任何自有内核状态。只有 cleanup 无法确认（unbind/NAT 释放失败或仍持有自有基线）才进 `需恢复`。
   - **DHCP 与 DNS 是独立失败域**：DNS 的 UDP/TCP 对绑定失败时 DHCP 与转发继续运行（`运行中`），状态带 `dns_bind_error`（角色、地址、错误），DHCP 回复省略 option 6，LAN 组件投影为 `降级`，observability 的 DNS 指标标为未观察；DNS 恢复后重新 `start` 即恢复通告。DHCP 绑定失败仍是整片可重试失败。

## 状态词（IPv4 WAN 观测：静态、DHCP、PPPoE）

已有：`interface_missing`、`not_ppp`、`interface_down`、`no_carrier`、`address_missing`、`address_conflict`、`default_missing`、`configured`。新增：

| 词 | 含义 |
| --- | --- |
| `default_external` | 没有自有/期望默认路由，但主表存在其他默认路由。 |
| `default_shared` | 自有/期望默认路由存在，同时主表还有其他默认路由。 |
| `default_missing` | 主表无任何默认路由。 |
| `configured` | 自有/期望默认路由存在且无其他默认路由。 |

`main_default_matches` 继续只表示自有/期望默认路由是否存在，不表示内核一定选中它；观测 JSON 增加 `foreign_defaults`（其他默认路由条数）。core 不再发射 `gateway_match`（WebUI 仍兼容读取旧字段作为回退）；`default_conflict` 也不再由本构建发射（仅 WebUI 保留旧标签）。

WebUI 中文：`default_external` → 「仅检测到外部默认路由；loimi 尚未发布自有路由。」；`default_shared` → 「自有默认路由与外部默认路由并存；请核对内核实际选路。」。

## 模块合同

### 静态 WAN（`loimi-core/src/wan.rs`、`wan/journal.rs`）
- `addressed_as` 只要求配置地址以正确属性存在；额外 IPv4 地址容忍；同一 IP 以错误前缀/peer/dynamic 属性占用仍报 `address_conflict`。
- 自有默认 = journal `Claim` 匹配当前路由（`proto 242` + 随机高 bit metric）。启动与周期核对不再因 routes 非空/多条拒绝；自有缺失时用新 claim 添加，保留全部外部默认。
- `apply` 回读只验证自有 claim 路由存在且地址存在。`undo` 只删除 claim 匹配项。
- `status`：自有存在=可证明的 claim 路由；其他默认均为外部；按上表输出。

### DHCP（`wan_dhcp.rs`、`dhcp_client.rs`）
- 观察器容忍额外 IPv4 地址与额外默认路由：取第一个合规的动态全局租约地址，再找与它匹配的 DHCP 默认路由；无合法动态租约但接口有 IPv4 → `address_conflict`；无 IPv4 → `address_missing`。
- 单 WAN 托管客户端只在自有 DHCP 默认（`proto dhcp`、`metric 4243`、匹配 gateway/dev）缺失时补建；不因外部默认存在而跳过，也不删除/覆盖外部默认。

### PPPoE（`pppoe.rs`、`api.rs`、`active_ppp.rs`）
- `start_session` 不再检查主表默认路由；同名 PPP 接口仍拒绝。
- 观测容忍额外 IPv4 地址与额外默认路由，按上表输出状态。
- 托管发布：自有身份 = dev、`proto static`、prefsrc、无 gateway、`metric 0`；只在自有缺失时添加（含外部默认已存在），严格回读自有身份；添加失败时不覆盖外部。`withdraw_route` 只删除自有身份路由。
- `can_publish` 接受 `default_missing | default_external`；发布后读回接受 `configured | default_shared`；`ppp_ready`/`same_ppp_link`/`dns`/`active_ppp::observe` 同步。
- 多个 /32 候选无法由自有路由 `prefsrc` 或唯一 point-to-point peer 区分时按 `address_conflict` 报告；至少一个合法全局 /32 且无歧义时取该地址。

### 加权多 WAN（`active.rs`、`wan/preference.rs`）
- `prepare_projected` 不再因已有主表 IPv4 默认拒绝启动。
- `reconcile_enabled` 只处理自有默认：若 `metric 4242` 被非自有路由占用，保留外部路由并报告该线路不可用（不报启动失败）；外部默认使用其他 metric 时正常安装自有默认并与其并存。撤下时只删自有路由，不因外部默认仍在而报错。
- 进程内状态：被 metric 4242 外部路由阻塞的线路 `uplink_status.reason = "unavailable"`；仅偏好冲突且线路仍可选的 `reason = "preference_conflict"`（`selected` 保持真实选线）；多线上行状态附加 `foreign_defaults`。
- 探测主机路由：已存在同目标路由时跳过安装并保留外部路由，不再报 `existing probe route`；只清理自有身份匹配项。
- 客户端偏好：发现该线路分配的表（`41000+slot`）、优先级（`21000+slot`）或守卫（`20999-slot`）被外部规则或路由占用时，整条该线路偏好跳过且不写任何条目，其他线路偏好仍可生效。
- 多路径哈希策略（`fib_multipath_hash_policy`）不再让 generation 失败：外部值不覆盖、不写（`Active` 状态词 `external`）；外部改动后放弃自身恢复义务（`conflict`）；写/读回失败各自有降级词，`Active::multipath_hash_policy()` 可读，运行日志只在状态变化时记录（进入 `conflict`/`readback_mismatch`/`write_failed`/`unavailable` 为 WARN，附触发错误；`applied`/`external`/`not_applied` 转换为 INFO；同一状态不逐 tick 重复），加权默认路由照常安装。当前状态词由 `/api/v1/status` 的 `supervision.weighted.multipath_hash_policy` 与 `multipath_hash_policy_degraded` 发布。只有 `0`（内核默认）才会被临时写为 `1` 并在停止时还原。

### IPv6（`ipv6.rs`）
- `WeightedDefault::sync` 遇到外部 `metric 42` 默认路由时保留外部路由并跳过自有加权 IPv6 默认安装，不报 `conflicting IPv6 default metric 42`；外部移除后下一次同步再安装。`SourceRoute` 与上游网关缺失逻辑不变。

### 透明代理（`proxy/runtime.rs`、`api.rs`、WebUI、KVM 脚本）
- 代理捕获/守卫冲突不再结束网关进程：`serve_with_lan` 捕获 `Runtime::start` 错误，记录代理不可用并继续运行网关（LAN/WAN/管理面）；运行中 `proxy.run()` 失败同样只停止代理并清理自有守卫/路由，网关继续。
- `/api/v1/proxy/status` 在失败时含 `unavailable: {reason, error}`（`reason` 为 `start_failed` 或 `runtime_failed`），`running=false`；WebUI 显示为代理不可用，不显示为普通停用。
- 守卫身份改为启动时分配：优先表 19536/优先级 100，被外部占用时改用 19635–40999 空闲表；优先级先在 1–99 取最大空闲，没有时再在 101..limit 取，且始终排在最早的截断规则之前。`route_guard` 报告实际分配身份。没有空闲表或更早优先级时不安装代理捕获并报告不可用，外部表和规则原样保留。
- 外部同形表/优先级规则与重叠标记规则保留，不被认领；loimi 自有资源按实际分配身份与安装快照清理。启动期失败或运行期失败均记录 `start_failed`/`runtime_failed`，成功后清除；运行期失败先清除会话与当前代理状态，supervisor 随后按有界退避重试下一次启动（`supervise_proxy`），成功启动即清除记录。
- 运行期包级收发/监控/地址刷新错误分为可重试与致命：可重试错误丢弃该包或事件、计数并在有界退避后重试，不停止代理；守卫归属丢失、快照不一致、冲突等致命错误只停止代理并清理自有资源。状态新增 `runtime_retryable_errors`、`last_runtime_error`、`runtime_issues`、`unresolved_rules`、`unresolved_fallbacks`、`geo`、`refreshing`。
- 订阅规则无法评估的条件跳过并计入 `unresolved_rules`，全部未命中时回退本地 `default` 并计入 `unresolved_fallbacks`；显式 `REJECT` 仍拒绝。成员全冷却的组按冷却到期顺序最多尝试两个候选，全部失败才计 `no_alive`。订阅下载最多跟随 3 跳重定向并逐跳校验。
- 外部同形路由/规则保留且不被认领；`/api/v1/proxy/status` 的 `unavailable` 字段在不失败时为 `null`。

### 源校验（`lan/backend.rs`、`lan/source_validation.rs`）
- `conf.all.rp_filter=2` 覆盖 per-interface strict 时，不拒绝启动：不写 `conf.all`、不写该接口 `rp_filter`，转发照常启用，状态 `strict=false` 并保留 `source_validation_override` 原因。该分支先于记录处理，因此不可证明的旧记录不会把它变成写入路径。
- 不可证明的反向路径记录（另一命名空间化身、旧版本默认名、无化身记录、`policy="auto"`、不可读）不 adopt、不还原、不删除、不写 `rp_filter`；启动照常，状态 `strict=false`，原因头词 `source_validation_unreadable`，含 `restore_pending`、记录路径及其原因词。**活着的** foreign 记录（同命名空间另一 slice）仍拒绝写入且先于 override 判断。
- 显式 `rp_filter` 下部分目标接口不存在时局部降级：其余目标照常 strict 并记录，缺失接口在状态中报告（`strict=false`、`source_validation_unreadable: missing …`）；**全部**目标缺失仍 fail-closed 拒绝（`source_validation_unknown_interface`，`已停用`、零写入）。`unconfigured`（policy on 无目标）不变。

### LAN 生命周期与 SIGTERM 退出（2026-12-25 补充）

- 原记录成文时“卡死只有重启/无信号处理”的边界已过时：HTTP `start`/`stop` 仍不可取消，`503 lan_outcome_unknown` 与 `409 lifecycle_busy` 的 `operator_action=restart_process` 仍是未答复 HTTP 调用的唯一出口；仍没有线程级取消、needs_recovery 隔离、in-process 自愈或新 recover 端点，持有 gate 的 worker 不会被请求侧强行释放。
- 进程 SIGTERM 收尾现在有界：正常 SIGINT/SIGTERM 快速清理并 exit 0；`serve --start-lan` 与 `serve` + `POST /api/v1/lan/start` 的 LAN 切片在 SIGTERM 时会被释放。管理 HTTP drain 自身 2s；等待 data-plane driver 约 12s（覆盖 pppd 自身 8s 停止界）；generation 清理中等待 LAN lifecycle gate/事务释放及最终 `LanSurface::shutdown()` 每步约 2s；Tokio runtime 以 `shutdown_timeout`（约 2s）兜底。
- 清理未确认（worker 仍占用 gate/事务、driver 未在宽限内完成或最终 LAN 释放失败/超时）时，进程在界内退出但退出码为 1，stderr 输出 `status=failed`、`stage=serve`、`kind=stop_incomplete` 的失败信封并记录 WARN 日志（含 shutdown requested 与未确认项）；不误报为 `outcome_unknown`/`lifecycle_busy`，不加 `restart_process`。超时后由 OS 关闭 fd 释放租约 flock；超时不表示 worker 已被取消或清理已确认。
- 普通 `serve` 仍不自动启动 LAN；`packaging/loimi.service` 与 `packaging/loimi-gateway.service` 均存在（`Type=exec`、`Restart=on-failure`、`RestartSec=5s`、无 `TimeoutStopSec`）。显式停止不触发 on-failure 重启；外部 SIGTERM 导致退出码 1 时 unit 按 5s 重启。
- 当前 WebUI 没有 `/lan` 只读视图或路由（v0.8.0 重构后旧 `/lan` 卡片与 shell 通知已移除）；管理 API/CLI 公布同一运维动作常量。
- 新增真机/进程回归（`tests/product/backend.rs`，名称以最终实现为准）：生产二进制以无 writer 的 FIFO 作为 `lan.lease-path`，场景 A `serve` + `POST /api/v1/lan/start` 得 `503 lan_outcome_unknown` 后发 SIGTERM；场景 B `serve --start-lan` 启动阶段卡在租约加载时直接 SIGTERM；断言有界退出、未确认清理时非零退出并输出 `stage=serve`/`kind=stop_incomplete`、日志含警告、`<lease_path>.lock` 在进程退出后可被获取。正常 SIGTERM 用例仍 exit 0。未实测“杀掉卡死线程”。

## 验证

- 核心单测：静态 WAN 外部/多默认、额外地址；DHCP 多默认/额外地址；PPP 外部默认；加权外部默认/同 metric/探测主机路由/偏好冲突；IPv6 外部 metric 42；代理不可用继续；源校验 override 不阻塞。
- 集成：`tests/static_wan.py` 增加启动前外部默认、运行中外部默认、停止后外部保留；加权/代理/源校验 KVM 脚本按新合同更新。
- 命令：`cargo test --locked -p loimi-core --lib --offline`、`cargo test --locked -p loimi --offline`、WebUI 测试、`python3 tools/check_docs.py`、`python3 tools/check_policy.py`、`git diff --check`。
