# 与已有网络配置共存：宽容启动实施记录

日期：2026-12-20。目标：Loimi 不因外部已有的默认路由、地址集合、探测主机路由、策略规则/路由、代理守卫资源或 `rp_filter` 全局值而拒绝整个网关启动；保留外部资源，只安装/清理可证明属于 Loimi 的资源，并在状态中如实区分自有、共享、外部与降级。

## 判定原则

1. 外部已有默认路由/额外地址/同目标主机路由/同优先级规则或同表路由/代理表 19536 与优先级 100/`conf.all.rp_filter=2` 视为可共存配置：保留原状，Loimi 安装自己的资源，或跳过无法安全安装的部分并在状态中报告。
2. 自有身份必须可证明：静态 WAN → journal claim（interface/index/gateway/随机高 bit metric）+ `proto 242`；DHCP → `proto dhcp`、dev、prefsrc、`metric 4243`；PPP → dev、`proto static`、prefsrc、无 gateway、`metric 0`；加权默认 → `proto static`、`metric 4242` 与完整 nexthop 集合；ownct → 进程内 registry；转发/反向路径 → lease digest + 命名空间化身；代理 → `/run` 锁 + 快照。
3. 不能证明就不认领：同形但无记录/快照的外部资源保留，不纳入清理；无法安装时报告降级或外部状态，不把外部资源说成自有成功。
4. 仍拒绝的启动前提：配置语法/语义错误，静态 WAN 接口不存在/未 UP，同名 PPP 接口，LAN lease 锁与 `forwarding_foreign`/`source_validation_foreign*` 记录冲突，NAT/ownct 能力或归属失败，LAN 端口 `bind_failed`，加权配置语义错误等。

## 状态词（IPv4 WAN 观测：静态、DHCP、PPPoE）

已有：`interface_missing`、`not_ppp`、`interface_down`、`no_carrier`、`address_missing`、`address_conflict`、`default_missing`、`configured`。新增：

| 词 | 含义 |
| --- | --- |
| `default_external` | 没有自有/期望默认路由，但主表存在其他默认路由。 |
| `default_shared` | 自有/期望默认路由存在，同时主表还有其他默认路由。 |
| `default_missing` | 主表无任何默认路由。 |
| `configured` | 自有/期望默认路由存在且无其他默认路由。 |

`main_default_matches`/`gateway_match` 继续只表示自有/期望默认路由是否存在，不表示内核一定选中它。观测 JSON 增加 `foreign_defaults`（其他默认路由条数）。`default_conflict` 不作为普通外部默认路由的拒绝理由；仅保留给读取/身份异常且无法归类的旧分支。

WebUI 中文：`default_external` → 「仅检测到外部默认路由；Loimi 尚未发布自有路由。」；`default_shared` → 「自有默认路由与外部默认路由并存；请核对内核实际选路。」。

## 模块合同

### 静态 WAN（`loimi-core/src/wan.rs`、`wan/journal.rs`）
- `addressed_as` 只要求配置地址以正确属性存在；额外 IPv4 地址容忍；同一 IP 以错误前缀/peer/dynamic 属性占用仍报 `address_conflict`。
- 自有默认 = journal `Claim` 匹配当前路由（`proto 242` + 随机高 bit metric）。启动与周期核对不再因 routes 非空/多条拒绝；自有缺失时用新 claim 添加，保留全部外部默认。
- `apply` 回读只验证自有 claim 路由存在且地址存在。`undo` 只删除 claim 匹配项。
- `status`：自有存在=可证明的 claim 路由；其他默认均为外部；按上表输出。

### DHCP（`wan_dhcp.rs`、`dhcp_client.rs`）
- 观察器容忍额外 IPv4 地址与额外默认路由：从动态全局租约候选中找与 DHCP 默认匹配的一项；无合法动态租约但接口有 IPv4 → `address_conflict`；无 IPv4 → `address_missing`。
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
- 客户端偏好：发现优先级/守卫/表 41000+ 被外部规则或路由占用时，整条该线路偏好跳过且不写任何条目，其他线路偏好仍可生效。
- 多路径哈希策略外部变更仍保持原拒绝语义。

### IPv6（`ipv6.rs`）
- `WeightedDefault::sync` 遇到外部 `metric 42` 默认路由时保留外部路由并跳过自有加权 IPv6 默认安装，不报 `conflicting IPv6 default metric 42`；外部移除后下一次同步再安装。`SourceRoute` 与上游网关缺失逻辑不变。

### 透明代理（`proxy/runtime.rs`、`api.rs`、WebUI、KVM 脚本）
- 代理捕获/守卫冲突不再结束网关进程：`serve_with_lan` 捕获 `Runtime::start` 错误，记录代理不可用并继续运行网关（LAN/WAN/管理面）；运行中 `proxy.run()` 失败同样只停止代理并清理自有守卫/路由，网关继续。
- `/api/v1/proxy/status` 在失败时含 `unavailable: {reason, error}`（`reason` 为 `start_failed` 或 `runtime_failed`），`running=false`；WebUI 显示为代理不可用，不显示为普通停用。
- 外部表 19536、优先级 100 规则与重叠标记规则保留；Loimi 自有资源按原快照与锁规则清理。启动期失败或运行期失败均记录 `start_failed`/`runtime_failed`，成功后清除；运行期失败先清除会话与当前代理状态，再等待下一次成功启动（或重启）自动清除记录。
- 外部同形路由/规则保留且不被认领；`/api/v1/proxy/status` 的 `unavailable` 字段在不失败时为 `null`。

### 源校验（`lan/backend.rs`、`lan/source_validation.rs`）
- `conf.all.rp_filter=2` 覆盖 per-interface strict 时，不拒绝启动：不写 `conf.all`、不写该接口 `rp_filter`，转发照常启用，状态 `strict=false` 并保留 `source_validation_override` 原因。其他源校验拒绝（`unconfigured`、未知接口、foreign 记录）不变。

## 验证

- 核心单测：静态 WAN 外部/多默认、额外地址；DHCP 多默认/额外地址；PPP 外部默认；加权外部默认/同 metric/探测主机路由/偏好冲突；IPv6 外部 metric 42；代理不可用继续；源校验 override 不阻塞。
- 集成：`tests/static_wan.py` 增加启动前外部默认、运行中外部默认、停止后外部保留；加权/代理/源校验 KVM 脚本按新合同更新。
- 命令：`cargo test --locked -p loimi-core --lib --offline`、`cargo test --locked -p loimi --offline`、WebUI 测试、`python3 tools/check_docs.py`、`python3 tools/check_policy.py`、`git diff --check`。
