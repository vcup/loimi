# Loimi 管理 Web UI：信息架构

状态：**设计提案，未实现**。本文把 [`scope-inventory.md`](./scope-inventory.md) 的 62 个能力组织成两套导航树，并给出路由约定。

前置：
- 范畴与能力落点见 [`scope-inventory.md`](./scope-inventory.md)（62 个 ID，行为唯一来源是 [功能矩阵](../capability-matrix.md)）。
- 两套视图的能力关系见该文 §3.4：**功能重叠，B ⊇ A**。
- 引导流程见 [`bootstrap.md`](./bootstrap.md)。

## 0. 设计约束（先于导航）

| 约束 | 出处 | 对 IA 的影响 |
| --- | --- | --- |
| 62 个能力必须都有可达落点 | [scope-inventory §0](./scope-inventory.md) | 导航树必须能穷举，不能有"以后再补"的能力 |
| owner 是多个自治模型，不是单一 controller | [design.md §1](../design.md) | **不做**全局健康度、全局配置版本、总览"一切正常" |
| operation 是独立一级对象 | [runtime-composition §2](../runtime-composition.md) | operation 必须有独立列表与独立 URL，不是某行的日志 |
| 控制面自恢复：不能停用最后一个可写入口 | [runtime-composition §3](../runtime-composition.md) | UI 必须预留"另一个入口"的引导，且在尝试停用最后一个时明确拒绝 |
| 能力 ID + scope 是寻址单位 | [runtime-composition §2](../runtime-composition.md) | B 视图的每个页面地址必须含 id + scope |
| 普通设备无需 CA；"信赖网络"不是设备类型 | [model-map §2](../model-map.md) | 设备列表不得有 Trusted/Ordinary 分类 |
| 递归 DNS 与权威 DNS 是独立运行职能 | [矩阵 L-DNS-04](../capability-matrix.md) | A 里两者是不同页面，不能合成一个"DNS 设置" |

## 1. A 运维视图（Operator）：按任务域

### 1.1 设计原则

- 分组依据是**用户要做的事**，不是模型。用户问"这台设备为什么上不了网"，需要一次进入一个地方，而不是先判断这是 DNS 还是出口问题。
- 每组第一项是**该组的默认落地页**（点组名直接进入，不需要先展开）。
- 侧栏只显示组名（一级），组内子项在页面顶部的**域内标签栏**出现，不占侧栏。
- **禁止**出现模型名作导航项（不能有"资源协调"组）。

### 1.2 导航树（8 组）

```
总览            /overview                         待处置 · 当前状态摘要
接入            /network                          
  ├ 接口与链路    /network/interfaces              L-NET-01 · L-NET-02 · L-WAN-01 · L-WAN-02
  ├ 地址与租约    /network/leases                  L-LAN-01 · L-LAN-05
  ├ 启动交付      /network/boot                    L-LAN-02 · L-LAN-03 · L-LAN-04 · L-LAN-06
  ├ IPv6 与 RA    /network/ipv6                    L-IP6-01
  └ WiFi          /network/wifi                    L-WIFI-01
解析            /dns
  ├ 解析视图      /dns/views                       L-DNS-01 · L-DNS-02 · D-DNS-01 · D-DNS-02 · D-DNS-03
  ├ 本地名        /dns/local                       L-DNS-03
  ├ 权威区        /dns/authoritative               L-DNS-04
  └ DNSSEC 与 EDNS /dns/dnssec                     L-DNS-05 · L-DNS-06
分流            /routing
  ├ 策略流        /routing/policies                L-ROUTE-01 · D-PATH-01 · D-RULE-01
  ├ 防火墙        /routing/firewall                L-FW-01
  ├ NAT           /routing/nat                     L-NAT-01
  └ 规则数据      /routing/geo                     L-GEO-01
出站            /egress
  ├ 节点          /egress/nodes                    D-NODE-01 · D-TRANS-01
  ├ 分组与健康    /egress/groups                   D-GROUP-01
  └ 订阅          /egress/subscriptions            D-SUB-01
流量            /traffic
  ├ 连接与会话    /traffic/sessions                D-CAP-01 · A-TRAFFIC-01 · A-PROTO-01
  ├ HTTP 交换     /traffic/http                    A-REQ-01 · L-GW-01
  ├ 加密与升级    /traffic/crypto                  A-CRYPTO-01 · A-LIFE-01
  └ 应用          /traffic/apps                    A-APP-01
信任            /trust
  ├ 证书与 ACME   /trust/certs                     L-CERT-01
  └ TLS 终结      /trust/tls                       A-TLS-01 · D-SNIFF-01
运行时          /runtime
  ├ 能力目录      /runtime/capabilities            [全部 62 个能力的运维侧入口]
  ├ 扩展          /runtime/extensions              P-HOST-01 · P-LIFE-01
  ├ 数据面        /runtime/datapath                L-BPF-01 · D-HOOK-01 · D-NS-01 · D-MARK-01 · D-OFFLOAD-01 · L-TPROXY-01 · D-RELOAD-01
  └ 变更记录      /runtime/operations              [所有 operation，独立一级对象]
系统            /system
  ├ 容器          /system/docker                   L-DOCKER-01
  ├ 动态 DNS      /system/ddns                     L-DDNS-01
  ├ 配置与备份    /system/config                   L-OPS-01 · D-CFG-01 · D-CLI-01 · D-UNSUP-01
  ├ 观测          /system/observability            L-OBS-01 · D-OBS-01
  ├ 诊断录制      /system/capture                  L-LAN-06 的事件流 / 录制
  ├ 协作          /system/assistance               A-ASSIST-01（**限「待批准 / 接管 / 结果」三端**，不提供工坊写路径，见 `design-framework.md` §7.4 R-30）
  └ 访问与安全    /system/access                   L-UI-01 · D-API-01
```

**计数核对**：8 个一级组；二级共 **33** 项（脚本：`├`/`└` 计数 33）；62 个能力全部有落点（`/runtime/capabilities` 是兜底，覆盖全部 62 个）。

### 1.3 总览页必须回答的三个问题

`/overview` 是三块，顺序固定：

1. **要处理什么**（待处置队列）——`needs_recovery`、交接未完成、operation unknown、等待批准。每行 = 对象 + 哪个视图偏离 + 一个行动。
2. **哪些能力被阻断**（能力状态摘要）——**只收有 owner 且可精确枚举的两类阻断**：① 祖先压制（module `disabled` 而子项自身 `desired=enabled`）；② 依赖阻断（必需 provider 未启用致 `plan` 拒绝，附精确 activation 清单）。**不得**收全部 62 个的开关状态，**不得**出现跨模块相加的"共 N 个关着"。可判定谓词：「部署需要」≡ 自身 `desired=enabled` 且被某 owner 的 `plan` 判为可执行（见 `design-framework.md` S-7.7 第二段、§7.4 R-21）。
3. **最近发生了什么**（事件流）——带 owner 与本地 ID，只指路不结论。

**明确不做**：单一"系统健康"分数、全局"一切正常"横幅、合并所有模型的计数（如"活动会话 2431"这种跨协议相加值）。理由见 [scope-inventory §2.2](./scope-inventory.md)。

## 2. B 模型视图（Model）：按模型与能力

### 2.1 设计原则

- 组织单位是 **12 个自治模型 → 62 个能力 ID**。这是实现者与审计者的心智。
- 每一行的主键是 `CompositionTarget { kind: module|capability, id, scope }`。
- 页面默认展开，不做任务化收敛——这是它存在的理由。
- **禁止**用任务化措辞掩盖能力 ID 与 scope。

### 2.2 导航树（16 个领域行 + 3 个支撑行 + 概览 = 20 行）

```
概览            /model                            capability 总数、按模型分布、异常分布（不合并）
网络            /model/network                    L-NET-01 · L-NET-02 · L-WAN-01 · L-WAN-02 · L-LAN-01…06 · L-IP6-01 · L-WIFI-01
名称解析        /model/dns                        L-DNS-01…06 · D-DNS-01…03
出站运输        /model/egress                     D-NODE-01 · D-TRANS-01 · D-SUB-01 · D-GROUP-01
承载与协议      /model/protocols                  A-TRAFFIC-01 · A-PROTO-01 · A-CRYPTO-01 · A-LIFE-01 · D-SNIFF-01
TLS             /model/tls                        A-TLS-01 · L-CERT-01
HTTP            /model/http                       A-REQ-01 · L-GW-01
应用            /model/apps                       A-APP-01
扩展运行时      /model/extensions                 P-HOST-01 · P-LIFE-01
资源协调        /model/resources                  [claim 视图，不单列能力]
转发与数据面    /model/datapath                   L-BPF-01 · D-HOOK-01 · D-NS-01 · D-MARK-01 · D-OFFLOAD-01 · L-TPROXY-01 · D-CAP-01 · L-ROUTE-01 · L-FW-01 · L-NAT-01 · D-PATH-01
管理装配        /model/management                 L-OPS-01 · L-UI-01 · D-CFG-01 · D-API-01 · D-CLI-01 · D-UNSUP-01 · D-RELOAD-01
诊断            /model/diagnostics                L-OBS-01 · D-OBS-01 · L-LAN-06
规则            /model/rules                      D-RULE-01
集成            /model/integrations               L-DOCKER-01 · L-DDNS-01
规则数据        /model/rule-data                  L-GEO-01
智能协作        /model/assistance                 A-ASSIST-01
—— 支撑 ——
运行组合        /model/composition                全部 62 个能力的热重组入口（describe/plan/apply/inspect）
操作账本        /model/operations                 所有 operation（与 A 的 /runtime/operations 是同一对象集）
资源与 claim    /model/claims                     资源身份、claim、conflict
```

**计数核对**：概览 1 行 + 领域 16 行 + 支撑 3 行 = **20 行**（脚本：行首非空白且非 `—— 支撑 ——` 的条目）。**16 个领域行不等于 12 个自治模型的一一对应**：`转发与数据面` 属网络模型、`规则`/`集成`/`规则数据` 是跨模型的领域行（分别承载 `D-RULE-01`、`L-DOCKER-01`/`L-DDNS-01`、`L-GEO-01`）。"12 模型 + 3 支撑"这一旧口径是从 `GLOSSARY-MAP.md` 的模型数直接推的，与导航实际行数不符，已按实测改为本行计数。

### 2.3 能力详情页（B 视图的核心）

每个能力 ID 的详情页固定六段：

1. **身份**：ID、scope、owner module、provider、descriptor 支持的动作与模式
2. **五视图**：desired / effective / applied / actual / operation，各自的来源与 revision
3. **依赖**：必需依赖、可选依赖、反向依赖（consumer）、循环检测结果
4. **资源**：claim 身份、当前状态（available/claimed/foreign/conflict/drift/recovery）
5. **热切换合同**：`live` / `new_work` / `pause_drain` / `handoff`，以及取消阶段与保留期
6. **操作**：最近 operation、可用动作（enable/disable/replace/handoff）

## 3. 两套视图的关系

### 3.1 切换

- 顶栏一个显式模式开关，当前模式始终可见。
- **切换保持对象上下文**：在同一能力上从 A 切到 B，落在同一个能力详情页；若该对象在另一侧没有对应页，落在该侧默认页并说明。
- 模式进 URL：`?mode=model`，可深链、可后退。

### 3.2 能力关系（用户已裁定）

**B 是 A 的超集**：同一批状态显示、同一套写路径；A 的每个操作在 B 都有等价入口，B 额外暴露 A 收敛掉的操作。

因此：
- **同一对象在两边的状态词必须一字不差**（同一数据源、同一词表）；
- 实施时须能回答"A 的这个按钮在 B 走哪条路径"，答不上来即 B 有缺口；
- 反向不成立：B 的更多能力不是特权，是 A 主动收敛的省事。

### 3.3 重叠的实现机制

1. **稳定 URL + 双向深链**：每个对象、每条能力在两侧各有稳定地址，跨过去的落点保持对象上下文。
2. **共享设计令牌与组件**：同一套色板、字阶、状态词表。
3. **共享数据合同**：两侧读同一管理 seam，不允许一侧自己拼接状态。

## 4. 路由约定

| 规则 | 形式 | 例 |
| --- | --- | --- |
| A 视图对象 | `/<domain>/<collection>/<id>` | `/network/leases/l-8f3a` |
| B 视图能力 | `/model/<model>/<capability_id>?scope=<scope>` | `/model/dns/loimi.dns.resolve.v1?scope=lan0` |
| operation（独立对象，两视图共用） | `/operations/<operation_id>` | `/operations/op-4c19` |
| 模式 | `?mode=operator\|model` | `/operations/op-4c19?mode=model` |
| scope | query 参数，不进路径 | 同上 |
| 引导 | `/bootstrap?t=<token>` | 见 bootstrap.md |

**operation 的地址在两套视图里相同**——它是同一对象，只是从不同入口到达。这是 §3.3 机制 1 的具体体现。

## 5. 组件库的含义

据 [scope-inventory §5](./scope-inventory.md)，62 个能力里 39 个的主面是**列表-详情**，只有 9 个需要图形/矩阵。因此组件库的重心：

| 优先级 | 组件 | 服务的能力数 |
| --- | --- | --- |
| P0 | 数据表（列配置、筛选、排序、行选择、虚拟滚动） | 39 |
| P0 | 详情抽屉 / 详情页骨架（六段式） | 39 |
| P0 | 状态单元（点 + 词 + 生效链 4 点） | 全部 62 |
| P0 | 表单控件族（文本、数字、选择、开关、多值、密钥引用） | 全部 |
| P0 | operation 时间线 | 全部 |
| P1 | Plan 评审面板（步骤、不可逆点、有效期） | 全部变更 |
| P1 | 矩阵表（二维状态网格） | 4 |
| P1 | 编辑器（结构化文本 + 诊断） | 2 |
| P2 | 拓扑图 | 5 |

**不做**：通用图表框架、仪表盘画布、自由布局面板。数据面不需要。

## 6. 未决

1. **A 的二级项目前 33 项**，是否需要进一步收敛（部分组合可能可以合并成单页多标签）。当前保留细粒度以确保 62 个能力都有明确落点。
2. ~~**`/runtime/capabilities` 作为兜底**：两者的关系需确认是"同一页两种呈现"还是"两个页面共享数据"。~~ **已裁定（2026-12-06）→ `design-framework.md` §7.4 R-25：同一页两种呈现**。同一 seam、同一词表、同一 revision 集；canonical 身份地址在 B 侧路由，`/runtime/capabilities` 是 A 的集合级域内入口，对象级落点须解析到同一 canonical 并携带同一状态（S-7.5）。
3. ~~**总览的"哪些能力关着"** 需要定义"部署需要但未启用"的判定依据。~~ **已裁定 → §7.4 R-21**：改判为"哪些能力被阻断"，谓词与两类阻断见 §1.3 第 2 条与 `design-framework.md` S-7.7。
4. ~~**移动/窄屏**：B 视图本质是密集工作台，窄屏下是否只提供只读？~~ **已裁定 → §7.4 R-29**：只读，但性质是"未声明视口（<1024px）下的降级"，不是"移动形态"；写入口必须显式禁用并给具名原因；不新增视图、不声明 <1024 布局基线。
