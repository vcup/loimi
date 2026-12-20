# WebUI 视图设计：39 个视图的操作者问题与首屏答案

状态：**v0.8.0 重构设计基线（机器生成，与 `webui/views.json` 同源）**。
本文是每个视图的设计说明：操作者问题、判定视口 1440×900 下首屏不滚动必须回答的问题键、
必需状态、后端实际端点、能力落点与缺口。实现必须与本文逐项一致；`webui/build_views.py --check` 与
`tests/webui/test_view_contract.py` 守护一致性。

约定：`kind` 取 `implemented`（按后端实际能力完整交付）、`partial`（有真实端点但部分能力无后端）、
`gap`（无后端，按设计态显式呈现，不显示任何伪造运行数据）。`states` 是每个视图必须实现的状态：
`loading`（骨架）、`error`（具名 kind/stage + 重试 + 下一步）、`empty`（真实空/未观察）、`ready`、
`stale`（数据带 captured_at 时）、`gap`（设计未实现）。

文案预算：页面级说明 ≤1 句（`gap_note` 与安全/状态/证据/错误/无障碍文本豁免）；信息块内默认 0 句。
图形优先：结构、趋势、分布、关系、异常用图表/Canvas/WebGL 呈现；只有逐行逐列精确查值或字段对比才用表格；
精确值一步可达（数据表/抽屉/浮层）。

## 导航域与路由

| 域 key | 标题 | 根路由（重定向） | 首视图 | 图标 | 侧栏 |
| --- | --- | --- | --- | --- | --- |
| `overview` | 总览 | `/overview` | `/overview` | `overview` | 是 |
| `network` | 网络 | `/network` | `/network/interfaces` | `network` | 是 |
| `dns` | 解析 | `/dns` | `/dns/views` | `dns` | 是 |
| `routing` | 分流 | `/routing` | `/routing/policies` | `routing` | 是 |
| `egress` | 出站 | `/egress` | `/egress/nodes` | `egress` | 是 |
| `http` | HTTP 应用 | `/http` | `/http/rules` | `http` | 是 |
| `traffic` | 流量 | `/traffic` | `/traffic/sessions` | `traffic` | 是 |
| `trust` | 信任 | `/trust` | `/trust/certs` | `trust` | 是 |
| `runtime` | 运行时 | `/runtime` | `/runtime/capabilities` | `runtime` | 是 |
| `observability` | 观测 | `/observability` | `/observability/metrics` | `observability` | 是 |
| `integrations` | 集成 | `/integrations` | `/integrations/docker` | `integrations` | 是 |
| `system` | 系统 | `/system` | `/system/access` | `system` | 是 |
| `gate` | 门禁 | `/login` | `/bootstrap` | `lock` | 否 |

## 视图总表

| 视图 | 路由 | 标题 | 域 | 类型 | 能力 | 首屏问题键 | 必需状态 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| V-01 | `/bootstrap` | 首次引导 | gate | implemented | `L-UI-01` | `state` `irreversible` `password` | `loading` `error` `ready` |
| V-02 | `/login` | 登录与管理会话 | gate | implemented | `L-UI-01` | `identity` `sessions` `second-factor` `failure` | `loading` `error` `ready` `empty` |
| V-03 | `/system/access` | 系统与接入 | system | partial | `L-UI-01` `D-API-01` `L-OPS-01` | `entry` `sessions` `identity` `recovery` | `loading` `error` `ready` `stale` |
| V-04 | `/system/config` | 配置导入导出与备份 | system | gap | `L-OPS-01` `D-CFG-01` | `export` `boot` `backup` | `loading` `error` `empty` `gap` |
| V-05 | `/overview` | 待处置队列 | overview | implemented | `L-OBS-01` `D-OBS-01` `D-CLI-01` `L-UI-01` | `attention` `pulse` `last-change` `freshness` | `loading` `error` `empty` `ready` `stale` |
| V-06 | `/runtime/capabilities` | 能力目录与能力详情 | runtime | partial | `D-CLI-01` `D-UNSUP-01` | `catalog` `blocking` `owners` `gaps` | `loading` `error` `empty` `ready` |
| V-07 | `/network/interfaces` | 接口、区域、桥与 WiFi | network | implemented | `L-NET-01` `L-NET-02` `L-WIFI-01` | `links` `addressing` `membership` `writable` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-08 | `/network/wan` | 上联与寻址 | network | implemented | `L-WAN-01` `L-WAN-02` | `active-uplink` `drift` `acquisition` `management-risk` `tcx` | `loading` `error` `empty` `ready` `stale` |
| V-09 | `/network/leases` | 地址租约与设备 | network | implemented | `L-LAN-01` `L-LAN-05` `L-LAN-06` | `leases` `pool` `dhcp-health` `persistence` | `loading` `error` `empty` `ready` `stale` |
| V-10 | `/network/boot` | 启动协调与交付 | network | gap | `L-LAN-02` `L-LAN-03` `L-LAN-04` `L-LAN-06` | `decision` `delivery` `stages` `gaps` | `loading` `error` `empty` `gap` |
| V-11 | `/network/ipv6` | IPv6 前缀与 RA | network | gap | `L-IP6-01` | `prefix` `delegation` `lifetime` | `loading` `error` `empty` `gap` |
| V-12 | `/routing/policies` | 分流策略 | routing | partial | `L-ROUTE-01` `L-FW-01` `L-NAT-01` `D-RULE-01` `D-PATH-01` | `lookup` `rules` `fib` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-13 | `/dns/views` | 解析视图与规则 | dns | partial | `L-DNS-01` `L-DNS-02` `L-DNS-05` `L-DNS-06` `D-DNS-01` | `upstreams` `outcomes` `rules` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-14 | `/dns/local` | 本地名与来源 | dns | gap | `L-DNS-03` `L-LAN-01` | `source` `ttl` `lease-names` | `loading` `error` `empty` `gap` |
| V-15 | `/dns/authoritative` | 权威区与 AXFR | dns | gap | `L-DNS-04` `L-DNS-05` | `zones` `acl` `isolation` | `loading` `error` `empty` `gap` |
| V-16 | `/dns/explain` | 查询解释 | dns | implemented | `L-DNS-01` `D-DNS-01` | `answer` `path` `failure` `evidence` | `loading` `error` `empty` `ready` |
| V-17 | `/dns/cache` | 答案贡献与缓存投影 | dns | gap | `L-DNS-01` `L-DNS-02` `D-DNS-02` `D-DNS-03` | `projection` `watermark` `cache` | `loading` `error` `empty` `gap` |
| V-18 | `/egress/nodes` | 出口节点与协议链 | egress | partial | `D-NODE-01` `D-TRANS-01` | `nodes` `chains` `health` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-19 | `/egress/groups` | 分组、选择与健康 | egress | implemented | `D-GROUP-01` | `selection` `health` `switch` `decisions` | `loading` `error` `empty` `ready` `stale` |
| V-20 | `/egress/subscriptions` | 订阅与 provider | egress | implemented | `D-SUB-01` | `content` `fallback` `refresh` `writable` | `loading` `error` `empty` `ready` `stale` |
| V-21 | `/trust/certs` | 证书材料与签发 | trust | gap | `L-CERT-01` | `serving` `issuance` `expiry` | `loading` `error` `empty` `gap` |
| V-22 | `/trust/tls` | 信任关系与终结范围 | trust | gap | `A-TLS-01` `A-CRYPTO-01` | `trust` `termination` `unknown` | `loading` `error` `empty` `gap` |
| V-23 | `/http/rules` | 反向代理规则 | http | gap | `L-GW-01` | `rules` `order` `reload` | `loading` `error` `empty` `gap` |
| V-24 | `/http/exchanges` | HTTP 交换 | http | gap | `A-REQ-01` `L-GW-01` | `exchanges` `attempts` `capture` | `loading` `error` `empty` `gap` |
| V-25 | `/http/apps` | 应用宿主与插件视图 | http | gap | `A-REQ-01` `A-PROTO-01` `A-APP-01` | `apps` `claims` `views` | `loading` `error` `empty` `gap` |
| V-26 | `/traffic/sessions` | 承载与协议会话 | traffic | partial | `L-TPROXY-01` `D-CAP-01` `D-SNIFF-01` `A-TRAFFIC-01` `A-PROTO-01` `A-LIFE-01` | `sessions` `mix` `snapshots` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-27 | `/runtime/extensions` | 扩展目录与运行代 | runtime | gap | `P-HOST-01` `P-LIFE-01` `D-UNSUP-01` | `packages` `generations` `lifecycle` | `loading` `error` `empty` `gap` |
| V-28 | `/runtime/composition` | 运行组合 | runtime | gap | `D-RELOAD-01` `P-LIFE-01` | `impact` `irreversible` `composition` | `loading` `error` `empty` `gap` |
| V-29 | `/runtime/datapath` | 资源、claim 与数据面 | runtime | partial | `L-BPF-01` `D-HOOK-01` `D-NS-01` `D-MARK-01` `D-OFFLOAD-01` `L-NAT-01` | `datapath` `mounts` `claims` `nat` | `loading` `error` `empty` `ready` `stale` |
| V-30 | `/runtime/operations` | operation 账本 | runtime | implemented | `D-CLI-01` | `ledger` `recovery` `history` `retention` | `loading` `error` `empty` `ready` `stale` |
| V-31 | `/runtime/config` | 配置层与覆盖 | runtime | partial | `D-CFG-01` `L-OPS-01` | `layer` `winner` `drift` `gaps` | `loading` `error` `empty` `ready` `stale` |
| V-32 | `/observability/metrics` | 指标与历史 | observability | implemented | `L-OBS-01` `D-OBS-01` | `trend` `coverage` `gaps` `unobserved` | `loading` `error` `empty` `ready` `stale` |
| V-33 | `/observability/live` | 实时观测 | observability | implemented | `L-OBS-01` `D-OBS-01` | `live` `freshness` `errors` `events` | `loading` `error` `empty` `ready` `stale` |
| V-34 | `/observability/recording` | 录制与回放 | observability | gap | `L-OBS-01` | `sealing` `gaps` `replay` | `loading` `error` `empty` `gap` |
| V-35 | `/integrations/docker` | 容器 | integrations | gap | `L-DOCKER-01` `L-TPROXY-01` | `containers` `networks` `delete` | `loading` `error` `empty` `gap` |
| V-36 | `/integrations/ddns` | 动态 DNS | integrations | gap | `L-DDNS-01` | `sync` `schedule` `retry` | `loading` `error` `empty` `gap` |
| V-37 | `/integrations/rule-data` | 规则数据集 | integrations | gap | `L-GEO-01` | `version` `build` `consumers` | `loading` `error` `empty` `gap` |
| V-38 | `/system/assistance` | 协作任务与授权 | system | gap | `A-ASSIST-01` | `proposals` `grants` `evidence` | `loading` `error` `empty` `gap` |
| V-39 | `/system/workshop` | 制作工坊 | system | gap | `A-ASSIST-01` | `stages` `separation` `release` | `loading` `error` `empty` `gap` |

## 逐视图设计

### V-01 首次引导

- 路由：`/bootstrap`
- 域：`gate`；类型：`implemented`
- 能力：`L-UI-01`
- 必需状态：`loading`、`error`、`ready`
- 后端端点：`/api/v1/auth/status`、`/api/v1/auth/bootstrap`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `state` | 当前是否还需要创建管理员？ |
| `irreversible` | 账号建成后引导入口会怎样？ |
| `password` | 密码要满足什么条件？ |

缺口与实现边界：引导链接由启动日志给出，一次性；创建后 /bootstrap 永久关闭。

### V-02 登录与管理会话

- 路由：`/login`（别名：`/settings`）
- 域：`gate`；类型：`implemented`
- 能力：`L-UI-01`
- 必需状态：`loading`、`error`、`ready`、`empty`
- 后端端点：`/api/v1/auth/status`、`/api/v1/auth/login`、`/api/v1/auth/session`、`/api/v1/auth/sessions`、`/api/v1/auth/sessions/revoke`、`/api/v1/auth/totp/setup`、`/api/v1/auth/totp/confirm`、`/api/v1/auth/totp/disable`、`/api/v1/auth/password`、`/api/v1/auth/logout`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `identity` | 当前是否已登录、身份是谁？ |
| `sessions` | 我名下有哪几个会话、哪个是当前？ |
| `second-factor` | 双因素与恢复码处于什么状态？ |
| `failure` | 登录失败的原因与下一步是什么？ |

缺口与实现边界：单管理员、无角色；admin 路由只接受 Bearer，浏览器端不持有。

### V-03 系统与接入

- 路由：`/system/access`
- 域：`system`；类型：`partial`
- 能力：`L-UI-01`、`D-API-01`、`L-OPS-01`
- 必需状态：`loading`、`error`、`ready`、`stale`
- 后端端点：`/api/v1/auth/status`、`/api/v1/auth/session`、`/api/v1/status`、`/healthz`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `entry` | 管理入口监听在哪、是否 TLS？ |
| `sessions` | 当前登录身份与会话数？ |
| `identity` | 实例版本与源修订是什么？ |
| `recovery` | 控制面是否保留可写入口？ |

缺口与实现边界：系统时间、NTP、控制面自恢复探针与实例身份除版本外均无后端；不显示推测值。

### V-04 配置导入导出与备份

- 路由：`/system/config`
- 域：`system`；类型：`gap`
- 能力：`L-OPS-01`、`D-CFG-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `export` | 可导出的配置是哪一版、包含什么？ |
| `boot` | 导入后是否会在下次启动生效？ |
| `backup` | 备份是否包含凭据与状态？ |

缺口与实现边界：配置导入导出、备份与 schema 迁移均无 API；本视图为设计态，不提供假导出。

### V-05 待处置队列

- 路由：`/overview`
- 域：`overview`；类型：`implemented`
- 能力：`L-OBS-01`、`D-OBS-01`、`D-CLI-01`、`L-UI-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/status`、`/api/v1/observability/overview`、`/api/v1/operations?limit=8`、`/api/v1/lan/status`、`/api/v1/proxy/status`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `attention` | 现在有什么必须由我决定？ |
| `pulse` | 网关、采样与代理此刻是否在运行？ |
| `last-change` | 最近一次变更的结果是什么？ |
| `freshness` | 哪些证据已过期或未观察？ |

### V-06 能力目录与能力详情

- 路由：`/runtime/capabilities`
- 域：`runtime`；类型：`partial`
- 能力：`D-CLI-01`、`D-UNSUP-01`
- 必需状态：`loading`、`error`、`empty`、`ready`
- 后端端点：`/api/v1/status`、`/api/v1/observability/overview`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `catalog` | 62 个能力在本部署中各自是什么状态？ |
| `blocking` | 哪些能力被阻断、卡在哪一段？ |
| `owners` | 每个能力由哪个模型拥有、落在哪个视图？ |
| `gaps` | 哪些能力是设计未实现？ |

缺口与实现边界：后端无能力目录 API：能力状态取自静态总账 + 已实现端点的观察证据；无证据项标为尚未核查，不编造运行态。

### V-07 接口、区域、桥与 WiFi

- 路由：`/network/interfaces`
- 域：`network`；类型：`implemented`
- 能力：`L-NET-01`、`L-NET-02`、`L-WIFI-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/network/interfaces`、`/api/v1/network/interfaces/{id}/config`、`/api/v1/network/interfaces/{id}/plan`、`/api/v1/network/interfaces/{id}/apply`、`/api/v1/network/reconcile`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `links` | 哪些链路存在、各自什么状态？ |
| `addressing` | 地址、MTU 与 MAC 是什么？ |
| `membership` | 桥成员、netns 与上层设备关系如何？ |
| `writable` | 能否直接改这个接口的上/下线或 IPv4？ |
| `gaps` | VLAN、区域与 WiFi 哪些没有后端？ |

缺口与实现边界：区域（zone）与 VLAN/overlay 无 API；WiFi 无 API。只呈现接口清单与 iflink/master/bridge_members/netns 真实字段。

### V-08 上联与寻址

- 路由：`/network/wan`
- 域：`network`；类型：`implemented`
- 能力：`L-WAN-01`、`L-WAN-02`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/wan/status`、`/api/v1/wan/config`、`/api/v1/wan/apply`、`/api/v1/lan/tcx-order`、`/api/v1/lan/tcx-chains`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `active-uplink` | 当前选中哪条上联、为什么？ |
| `drift` | WAN 配置与实际是否一致、是否需要重启？ |
| `acquisition` | PPPoE/DHCP/静态各自拿到地址没有？ |
| `management-risk` | 改配置会不会断管理连通？ |
| `tcx` | TCX 挂载顺序与链是什么？ |

缺口与实现边界：WAN apply 需要服务以 --start-lan 启动；不可用时返回 503 wan_apply，界面照实显示。

### V-09 地址租约与设备

- 路由：`/network/leases`
- 域：`network`；类型：`implemented`
- 能力：`L-LAN-01`、`L-LAN-05`、`L-LAN-06`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/lan/status`、`/api/v1/lan/leases`、`/api/v1/lan/config`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `leases` | 谁在用哪个地址、租约还剩多久？ |
| `pool` | 地址池容量与占用如何？ |
| `dhcp-health` | DHCP 事务失败在哪一类？ |
| `persistence` | 租约文件是否打开、重启后是否恢复？ |

缺口与实现边界：租约行来自真实租约文件；DHCP 事件钩子未实现。

### V-10 启动协调与交付

- 路由：`/network/boot`
- 域：`network`；类型：`gap`
- 能力：`L-LAN-02`、`L-LAN-03`、`L-LAN-04`、`L-LAN-06`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `decision` | 一台要启动的机器为什么拿到这个启动决策？ |
| `delivery` | 启动资料送到哪一步？ |
| `stages` | 五类启动结果分别是什么？ |
| `gaps` | PXE/iPXE、relay 与 TFTP 哪些尚未实现？ |

缺口与实现边界：启动决策、relay/ProxyDHCP 与 TFTP 交付均无 API；本视图为设计态，不显示任何启动交互。

### V-11 IPv6 前缀与 RA

- 路由：`/network/ipv6`
- 域：`network`；类型：`gap`
- 能力：`L-IP6-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `prefix` | 上游给了多大的前缀？ |
| `delegation` | 前缀分给了谁、寿命多少？ |
| `lifetime` | 撤销做到哪一步？ |

缺口与实现边界：IPv6 前缀、RA、DHCPv6 均无 API；本视图为设计态。

### V-12 分流策略

- 路由：`/routing/policies`
- 域：`routing`；类型：`partial`
- 能力：`L-ROUTE-01`、`L-FW-01`、`L-NAT-01`、`D-RULE-01`、`D-PATH-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/observability/routes`、`/api/v1/lan/status`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `lookup` | 一个目的地址或来源会被怎么路由？ |
| `rules` | 规则谁先谁后、命中哪张表？ |
| `fib` | 实际 FIB 与 RPDB 是否一致？ |
| `gaps` | 策略流、防火墙与 NAT 规则现状？ |

缺口与实现边界：RPDB 规则/表、派生 FIB 与 lookup 已实现；策略流（flow rules）、防火墙与静态 NAT 映射无 API。

### V-13 解析视图与规则

- 路由：`/dns/views`
- 域：`dns`；类型：`partial`
- 能力：`L-DNS-01`、`L-DNS-02`、`L-DNS-05`、`L-DNS-06`、`D-DNS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/lan/status`、`/api/v1/dns/resolve`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `upstreams` | 哪些查询走哪个视图、走哪个上游？ |
| `outcomes` | 解析成功率与失败类型如何？ |
| `rules` | 规则与缓存命中分布是什么？ |
| `gaps` | DNSSEC、EDNS 与隔离视图哪些未实现？ |

缺口与实现边界：解析规则、隔离视图与 DNSSEC/EDNS 策略无 API；只呈现真实 DNS 计数器与计划上游。

### V-14 本地名与来源

- 路由：`/dns/local`
- 域：`dns`；类型：`gap`
- 能力：`L-DNS-03`、`L-LAN-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `source` | 这个名字的本地答案来自哪一类来源？ |
| `ttl` | 本地答案的 TTL 是什么含义？ |
| `lease-names` | 租约主机名是否进入解析？ |

缺口与实现边界：本地名来源（hosts、租约主机名、mDNS）无 API；本视图为设计态。

### V-15 权威区与 AXFR

- 路由：`/dns/authoritative`
- 域：`dns`；类型：`gap`
- 能力：`L-DNS-04`、`L-DNS-05`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `zones` | 哪些区由本机权威回答？ |
| `acl` | 谁被允许拉区传输？ |
| `isolation` | 权威答案是否进了转发缓存？ |

缺口与实现边界：权威区、AXFR ACL 与 DNSSEC 均无 API；本视图为设计态。

### V-16 查询解释

- 路由：`/dns/explain`
- 域：`dns`；类型：`implemented`
- 能力：`L-DNS-01`、`D-DNS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`
- 后端端点：`/api/v1/dns/resolve`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `answer` | 这条查询为什么得到这个答案？ |
| `path` | 走了哪个上游、每跳耗时多少？ |
| `failure` | 失败了是哪一类、下一步是什么？ |
| `evidence` | 各跳的证据是什么？ |

缺口与实现边界：失败时统一错误 envelope 不携带 attempts，界面不补画上游跳。

### V-17 答案贡献与缓存投影

- 路由：`/dns/cache`
- 域：`dns`；类型：`gap`
- 能力：`L-DNS-01`、`L-DNS-02`、`D-DNS-02`、`D-DNS-03`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `projection` | DNS 产出的地址有没有装进转发侧？ |
| `watermark` | 水位到哪、有没有缺口？ |
| `cache` | 缓存命中按哪一类分布？ |

缺口与实现边界：答案贡献、安装 epoch 与逐项缓存命中均未观察；只存在聚合计数器。

### V-18 出口节点与协议链

- 路由：`/egress/nodes`
- 域：`egress`；类型：`partial`
- 能力：`D-NODE-01`、`D-TRANS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/proxy/status`、`/api/v1/proxy/groups`、`/api/v1/proxy/subscriptions`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `nodes` | 有哪些节点、属于哪个订阅或组？ |
| `chains` | 每跳用什么协议、凭据是什么引用？ |
| `health` | 节点健康与探测结果如何？ |
| `gaps` | 哪些协议与传输调优不可见？ |

缺口与实现边界：节点协议/传输/凭据引用与链详情无 API；只呈现节点数、组成员名与探测计数。

### V-19 分组、选择与健康

- 路由：`/egress/groups`
- 域：`egress`；类型：`implemented`
- 能力：`D-GROUP-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/proxy/groups`、`/api/v1/proxy/groups/select`、`/api/v1/proxy/status`、`/api/v1/proxy/check`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `selection` | 这个组现在选谁、为什么？ |
| `health` | 健康探测的证据是什么？ |
| `switch` | 手动切换会怎样、能切到谁？ |
| `decisions` | 探测失败与最近决策是什么？ |

### V-20 订阅与 provider

- 路由：`/egress/subscriptions`
- 域：`egress`；类型：`implemented`
- 能力：`D-SUB-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/proxy/subscriptions`、`/api/v1/proxy/subscriptions/put`、`/api/v1/proxy/subscriptions/delete`、`/api/v1/proxy/subscriptions/refresh`、`/api/v1/proxy/status`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `content` | 这次订阅抓到了什么、解析出几个节点？ |
| `fallback` | 失败了在服务哪份旧内容？ |
| `refresh` | 刷新与账号限制状态如何？ |
| `writable` | 订阅是否可写、revision 是多少？ |

### V-21 证书材料与签发

- 路由：`/trust/certs`
- 域：`trust`；类型：`gap`
- 能力：`L-CERT-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `serving` | 现在能服务的是哪份材料？ |
| `issuance` | 在签的那份走到哪一步？ |
| `expiry` | 到期与续期还有多久？ |

缺口与实现边界：ACME 账户、证书材料与签发/续期/撤销均无 API；本视图为设计态。

### V-22 信任关系与终结范围

- 路由：`/trust/tls`
- 域：`trust`；类型：`gap`
- 能力：`A-TLS-01`、`A-CRYPTO-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `trust` | 哪个客户端应用接受哪个 CA？ |
| `termination` | 终结在哪一步生效？ |
| `unknown` | 未知是什么？ |

缺口与实现边界：信任库、验证方向与终结配置无 API；本视图为设计态。

### V-23 反向代理规则

- 路由：`/http/rules`
- 域：`http`；类型：`gap`
- 能力：`L-GW-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `rules` | 哪个 host/path 转到哪个后端？ |
| `order` | 按什么顺序匹配？ |
| `reload` | reload 结果如何？ |

缺口与实现边界：反向代理规则、listener 与 reload 均无 API；本视图为设计态。

### V-24 HTTP 交换

- 路由：`/http/exchanges`
- 域：`http`；类型：`gap`
- 能力：`A-REQ-01`、`L-GW-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `exchanges` | 此刻有哪些交换？ |
| `attempts` | 各自的重试与提交到哪一步？ |
| `capture` | 哪些流被接管？ |

缺口与实现边界：HTTP 交换、尝试与连接池无 API；本视图为设计态。

### V-25 应用宿主与插件视图

- 路由：`/http/apps`
- 域：`http`；类型：`gap`
- 能力：`A-REQ-01`、`A-PROTO-01`、`A-APP-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `apps` | 有哪些应用插件在跑？ |
| `claims` | 它们各自声称什么？ |
| `views` | 插件业务视图长什么样？ |

缺口与实现边界：应用宿主与插件运行无 API；本视图为设计态。

### V-26 承载与协议会话

- 路由：`/traffic/sessions`
- 域：`traffic`；类型：`partial`
- 能力：`L-TPROXY-01`、`D-CAP-01`、`D-SNIFF-01`、`A-TRAFFIC-01`、`A-PROTO-01`、`A-LIFE-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/proxy/status`、`/api/v1/observability/series`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `sessions` | 此刻有多少 TCP/UDP 会话被接管？ |
| `mix` | 会话类型与流量分布是什么？ |
| `snapshots` | 各自固定了哪版处理快照？ |
| `gaps` | 哪些逐会话字段未观察？ |

缺口与实现边界：逐会话列表、处理快照与协议识别结果无 API；只呈现聚合会话计数与流量序列。

### V-27 扩展目录与运行代

- 路由：`/runtime/extensions`
- 域：`runtime`；类型：`gap`
- 能力：`P-HOST-01`、`P-LIFE-01`、`D-UNSUP-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `packages` | 哪些扩展包被认可？ |
| `generations` | 装成了几代、每代还有谁引用？ |
| `lifecycle` | 发布与退役的确认点在哪？ |

缺口与实现边界：扩展包、运行代与引用计数均无 API；本视图为设计态。

### V-28 运行组合

- 路由：`/runtime/composition`
- 域：`runtime`；类型：`gap`
- 能力：`D-RELOAD-01`、`P-LIFE-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `impact` | 启停一组能力会连带影响谁？ |
| `irreversible` | 在哪一步不可逆？ |
| `composition` | 当前组合与激活依赖是什么？ |

缺口与实现边界：运行组合、激活依赖与级联停用计划无 API；本视图为设计态。

### V-29 资源、claim 与数据面

- 路由：`/runtime/datapath`
- 域：`runtime`；类型：`partial`
- 能力：`L-BPF-01`、`D-HOOK-01`、`D-NS-01`、`D-MARK-01`、`D-OFFLOAD-01`、`L-NAT-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/observability/routes`、`/api/v1/network/interfaces`、`/api/v1/lan/tcx-chains`、`/api/v1/observability/overview`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `datapath` | 内核里实际装了什么？ |
| `mounts` | 接口挂载与 TCX 链是什么？ |
| `claims` | 这个位置谁在写、有没有外部写者？ |
| `nat` | NAT 会话与 bindings 是否可观察？ |

缺口与实现边界：资源 claim/owner/六态与 map 清单无 API；NAT 会话与 bindings 明确未观察。

### V-30 operation 账本

- 路由：`/runtime/operations`
- 域：`runtime`；类型：`implemented`
- 能力：`D-CLI-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/operations`、`/api/v1/operations/{id}`、`/api/v1/operations?idempotency_key={key}`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `ledger` | 这次变更做了什么、每步什么状态？ |
| `recovery` | 哪一步未知、怎么恢复？ |
| `history` | 保留期内还有哪些操作？ |
| `retention` | 记录是否已过期或不存在？ |

### V-31 配置层与覆盖

- 路由：`/runtime/config`
- 域：`runtime`；类型：`partial`
- 能力：`D-CFG-01`、`L-OPS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/network/interfaces/{id}/config`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `layer` | 这个有效值是从哪一层来的？ |
| `winner` | 哪一层赢了？ |
| `drift` | desired/effective/applied/actual 是否一致？ |
| `gaps` | 默认值、include 与覆盖栈哪些不可见？ |

缺口与实现边界：只对接口配置提供 desired/effective/applied/actual 四视图与 revision_scope；全局配置层栈、include 合并与默认值来源无 API。

### V-32 指标与历史

- 路由：`/observability/metrics`
- 域：`observability`；类型：`implemented`
- 能力：`L-OBS-01`、`D-OBS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/observability/series`、`/api/v1/observability/overview`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `trend` | 过去一段时间发生了什么？ |
| `coverage` | 采样与保留覆盖到哪？ |
| `gaps` | 缺口在哪、为什么？ |
| `unobserved` | 哪些指标未观察？ |

### V-33 实时观测

- 路由：`/observability/live`
- 域：`observability`；类型：`implemented`
- 能力：`L-OBS-01`、`D-OBS-01`
- 必需状态：`loading`、`error`、`empty`、`ready`、`stale`
- 后端端点：`/api/v1/observability/stream`、`/api/v1/observability/series`、`/api/v1/observability/overview`

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `live` | 现在正在发生什么？ |
| `freshness` | 流是否新鲜、有没有丢事件？ |
| `errors` | 哪些值未观察或出错？ |
| `events` | 事件按时间怎么分布？ |

### V-34 录制与回放

- 路由：`/observability/recording`
- 域：`observability`；类型：`gap`
- 能力：`L-OBS-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `sealing` | 这次录制封口了没有？ |
| `gaps` | 缺了什么？ |
| `replay` | 能不能复现？ |

缺口与实现边界：录制、封口与回放无 API；本视图为设计态。

### V-35 容器

- 路由：`/integrations/docker`
- 域：`integrations`；类型：`gap`
- 能力：`L-DOCKER-01`、`L-TPROXY-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `containers` | 这台机器上有哪些容器与镜像？ |
| `networks` | 容器接在哪个网络上？ |
| `delete` | 删除是否不可逆？ |

缺口与实现边界：Docker 管理、网络注册与流量交接均无 API；本视图为设计态。

### V-36 动态 DNS

- 路由：`/integrations/ddns`
- 域：`integrations`；类型：`gap`
- 能力：`L-DDNS-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `sync` | 地址变了之后远端记录更新了没有？ |
| `schedule` | 下次同步是什么时候？ |
| `retry` | 失败重试到哪一步？ |

缺口与实现边界：DDNS 任务与 provider 配置均无 API；本视图为设计态。

### V-37 规则数据集

- 路由：`/integrations/rule-data`
- 域：`integrations`；类型：`gap`
- 能力：`L-GEO-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `version` | 这份数据现在是哪一版？ |
| `build` | 构建成功了吗？ |
| `consumers` | 消费方装上了吗？ |

缺口与实现边界：geo/规则数据集的版本、构建与消费安装均无 API；本视图为设计态。

### V-38 协作任务与授权

- 路由：`/system/assistance`
- 域：`system`；类型：`gap`
- 能力：`A-ASSIST-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `proposals` | Agent 提了什么？ |
| `grants` | 批了什么？ |
| `evidence` | 证据是什么、还剩什么没验证？ |

缺口与实现边界：协作任务、行动提案与授权均无 API；本视图为设计态。

### V-39 制作工坊

- 路由：`/system/workshop`
- 域：`system`；类型：`gap`
- 能力：`A-ASSIST-01`
- 必需状态：`loading`、`error`、`empty`、`gap`
- 后端端点：无（设计态）

操作者问题（判定视口 1440×900 首屏不滚动可答；`data-q` 键与 `first_screen` 一致）：

| 问题键 | 操作者问题 |
| --- | --- |
| `stages` | 候选源码、fixture、构建与验证各自到哪一步？ |
| `separation` | 打包与发布是否分离？ |
| `release` | 打包与发布是否分离、发布需要什么确认？ |

缺口与实现边界：制作工坊工作区无 API；本视图为设计态。

## 能力落点

62 个固定能力 ID 的完整落点、覆盖状态与后端证据见 [`capability-ledger.md`](./capability-ledger.md)。
