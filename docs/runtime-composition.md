# 运行时组合与能力热重组合同（设计提案）

状态：**proposed；未实现、未编译、未运行验证**。本文定义管理装配与各领域 module 之间的一个小而深的组合 interface；不是 Rust trait、产品代码或全局事务。术语遵循 [GLOSSARY](../GLOSSARY.md)、自治模型和显式组合原则。

**v0.7.0 补充（2026-12-17）**：本文的“控制面可恢复性”在无头部署下必须包含**主机之外的远程管理入口**：远程管理经 TLS 与 Bearer/会话认证，本地命令保留为逃生路径；不能把“管理员可在本机终端执行命令”当作唯一恢复手段。v0.7.0 已落地的引导/恢复/会话与远程 admin 合同见 [UI 引导](./ui/bootstrap.md) 与 [v0.7.0 验收](./product/v0.7.0-acceptance.md)。本文其余内容仍为设计提案，未按本版全部实现。

## 1. 不变量与范围

- 所有 loimi 自有实现（含 eBPF、UI、动态 adapter）使用 Rust。通用 loader/ABI 缺陷优先回流并复用修复后的 **Around** 上游；不维护私有 loader。
- 能力是具名、稳定的 `capability_id`，不是动态库名、端口号或配置布尔值。一个 module 可发布多个 capability；一个 capability 可由静态 Rust 实现或 Around 动态 generation 提供。
- loimi 默认接管 Landscape、dae、dnsmasq 的重叠网关、透明代理、DNS/DHCP 角色；发现 foreign writer/资源时不得自动抢占、detach 或 stop，必须显式失败并报告冲突，待用户处置或提交显式交接计划。外部 provider（含这些程序的外置实例）只有在配置中显式选择、声明作用域与交接计划后才可承担该 capability。
- **默认 ownership 不等于默认启用。** 它只为部署中需要且已启用的角色选择 loimi 作为默认 provider；每个 leaf 的 desired/default-off 仍由所属领域决定。DNSSEC、EDNS 客户端标识注入、TLS 终结和默认关闭的 offload 不得因 loimi 接管而自动开启，provider 可用性本身也不激活能力。
- 组合只交付具名含义，不建立共享 `GlobalContext`、全局 `Session/Client/Policy/Generation` 或跨域事实袋。各 owner 继续拥有自己的 revision、状态机、资源 writer 和失败语义。
- **热重组要求**：任意已交付 module 或具名 capability 必须在同一进程持续运行时完成 `enable → disable → enable`。`restart`、`import_on_boot`、仅保存 `enabled=false` 均不达标；若实现只能走 `restart_required`/`unsupported`，这表示尚未满足硬性热开关要求的实现缺口，不能作为可接受完成态或伪称热开关。
- 不承诺跨 runtime、协议、内核、外部 daemon、远端 provider 或业务存储的全局原子、无损回滚。每一步单独报告已做、未做、未知、补偿和恢复责任。

## 2. 四个公开入口（深 module）

以下是语义 interface；HTTP、CLI、UI 和 MCP adapter 均穿过同一管理 seam，参数必须带目标 owner 与完整语义摘要。所有入口和持久化 patch 共用 `CompositionTarget { kind: module|capability, id, scope }`；module 是一等目标，调用者不必猜测或逐项展开其子能力。

### `describe(target: CompositionTarget) -> TargetDescriptor`

返回目标类型、稳定 ID、owner/module、来源候选、schema 与支持的动作/模式、依赖及反向依赖、资源 claim、外部 provider 需求、能力作用域和热切换合同；module descriptor 另列其拥有的 capability。目标类型为 capability 时，热切换合同至少包括：

- `live`：owner 明确支持对**已运行对象**原地或局部应用兼容配置（例如 listener 参数或解析规则），对象身份/协议状态保持；新旧对象都必须由 owner 的实际观察确认。它不是任意重解释在途字节的许可。
- `new_work`：发布新计划只供之后接纳的工作单位；已存在的连接、Exchange、association 或事务继续使用其旧快照，直到自然完成、取消或按协议排空。
- `pause_drain`：先停止接纳，再排空并退休旧资源；
- `handoff`：在协议/应用定义的静默点转移状态；无 handoff 合同不得声称可迁移。

同时列出取消阶段、查询/operation 保留期限、`static`/`around_dynamic`、所需真实 daemon/内核 hook/DNS 或 provider，以及 `restart_required`、`unsupported`、`temporarily_unavailable` 的区别。Descriptor 是能力声明，不是权限清单或沙箱保证。

### `plan(desired, expected_revisions) -> CompositionPlan`

无副作用地读取配置来源和实际资源，解析依赖 DAG、反向依赖、claim 冲突及 provider 交接，返回：

- `normalized_input_digest`、各 owner schema/revision、配置来源优先级及有效期；使用的秘密引用还须带秘密管理器提供的不透明版本或受保护指纹，纳入 expected revisions、完整语义摘要和授权材料，但不得泄露明文；
- 目标 `CompositionTarget` 的 `enable|disable|replace|handoff` 与模式（`live/new_work/pause_drain/handoff`）；module 目标由 owner 在计划中展开为精确 capability 清单，并保留各子项当前自身 desired；
- 有序步骤、前置条件、不可逆点（schema/远端写入/内核替换/业务副作用）、预计排空范围和补偿；
- 资源 claim 的精确身份（namespace、接口存在期、方向、hook/chain/protocol、handle/priority、map pin/schema、owner、generation），而非仅数字或名称；
- 计划有效期。外部状态或 revision 变化后必须重新 plan，不能以相同文本/hash 当作仍可执行。

`plan` 不启动业务、不创建资源、不抢占独占资源、不执行远端请求。签名/ABI/依赖的静态检查可在 plan 内完成；Around native `open/prepare` 可能创建受控资源，必须作为 `apply` 中具名、可查询且可补偿的准备步骤执行，不能称为纯 plan 的 standby 预检。

### `apply(plan, operation_key) -> OperationReceipt`

在首个副作用前建立可查询账本，并在各 owner 的串行区内再次 CAS 校验。每次读取秘密前重核其版本/受保护指纹；plan 后发生轮换必须拒绝旧计划并重新 plan，原授权绑定新版本前不得继续使用，不能因 masked 引用文本未变而绕过 CAS。相同作用域的相同 key+完整输入返回同一 operation；不同输入/目标冲突。独立 owner 可并行，但共享 claim、反向依赖和同一 admission 必须串行；watcher 事件按 `(owner,target,source_revision,event_seq)` 去重，gap 触发 snapshot 而不是补造完成。

所有 `enable/disable/replace/handoff` 都遵循同一持久化顺序：**plan → 建立 operation 账本 → CAS 并持久化选定 overlay 的 desired → 求解/发布 effective → prepare/apply → 分别确认 applied/actual**。保存失败不得产生运行侧准备或资源副作用；保存成功后任何后续失败都保留 desired 和已完成效果，不静默把配置改回旧值。重启后由 operation、desired 和实际资源对账恢复，不能因崩溃发生在 prepare 附近而把意图当作从未提交。

Receipt 至少分开记录：`accepted/persisted/effective/applied/actual`、各步骤旧/期望/观察 revision、资源身份与外部作用域、`not_started/running/completed/failed/compensated/unknown/needs_recovery/cancel_requested`、已发送内容或不可撤销副作用、warning、恢复动作及查询覆盖期。保存成功不等于计划已发布，owner 确认 applied 也不等于所有实际资源已观察一致；取消/超时不等于 native、内核或远端调用已退出。

### `inspect(query | operation) -> CompositionView`

只读返回配置来源、有效值、实际状态、能力及 operation。配置记录必须区分 `source_kind/source_revision/explicit_values/resolved_values/resolution_origin`，显式 `false/0`、继承、masked secret、读取失败分别表达。实际状态只能由所属 owner 的观察证据确认；不可观察为 `unknown`，不以配置 `disabled` 代替功能停用。

### 配置层与覆盖

来源按明确顺序组合：内置默认 → 产品/已安装 bundle 提供的配置 → 本地基础配置 → 用户显式排序的 overlay。管理写操作必须选定一个可写 overlay 并持久化，不制造重启后消失的隐式最高层；删除一项 overlay 后重新显示下层值，而不是删除能力或业务数据。每层携带来源 ID、revision 和内容摘要，`inspect` 能解释每个有效值来自哪里。

稳定 `(kind: module|capability, id, scope)` 是 patch 的寻址单位；同层重复目标、未知目标或 scope 歧义在副作用前拒绝。高层可覆盖用户允许的 `desired/provider/config`，但不能改写实现包声明的 owner、依赖类型、资源身份或安全约束。masked secret 只保留引用，不作为真实值写回。配置不执行任意 JavaScript/eval；确有动态条件时使用 owner 注册、可校验且有输入上限的 typed 表达式。watcher 只让最新完整来源重新进入同一 `plan/apply`，不以“文件总是赢”绕过管理 CAS 或操作账本。

## 3. 状态与热重组协议

每个 capability 同时维护五个视图（不压成一个布尔值）：

1. **desired**：用户希望 `enabled/disabled`，附配置来源和 revision；
2. **effective**：各 owner 校验、依赖和策略解析后的组合结果；
3. **applied**：owner 已确认发布的运行计划及其 revision，尚未证明全部资源观察一致；
4. **actual**：真实 module admission、协议处理、listener/hook/map、外部资源/daemon 的观察结果；
5. **operation**：本次 apply 的步骤、承诺点、未知和恢复。

**module 与 capability 的继承**：关闭整个 module 是对其所有 capability 的祖先级 desired；子项不能以 `enabled` 覆盖祖先 `disabled`。关闭单个 capability 只改变该具名子项，保留 module 与其他子项。祖先禁用期间仍可保存子项意图，但不得激活；再启用时按各子项**当前自身 desired** 重新求解依赖、claim 和 provider，不把原先或后来明确关闭的子项偷偷打开。恢复计划列出每个子项及其意图来源。

### 控制面可恢复性

至少保留一个已启用、可修改运行配置的输入面；`plan` 必须阻止停用最后一个此类入口，即使目标是可热停用的 HTTP adapter 或 watcher。若用户要切换唯一输入面，先启用并验证另一个管理输入（例如 CLI adapter），再停用旧输入；否则明确拒绝，避免运行中留下只能重启才能重新启用的状态。配置读取/恢复入口不得依赖被切换的业务 capability。

### 启用（enable）

1. `describe` 检查目标与提供者；`plan` 读取各域 revision、依赖和 claims。
2. `apply` 建立账本，CAS 并持久化目标 overlay 的 desired，再求解 effective；该顺序适用于 enable 与 disable，不能只在一方向保存意图。
3. 执行具名 `prepare_candidate`：静态候选只做无副作用校验；Around `open/prepare(package)` 若创建受控资源，必须登记资源身份、清理责任和失败补偿，且不得接收生产工作。
4. 资源协调 `observe → prepare → reconcile`，以真实身份核验冲突；无 foreign conflict 时由默认 loimi provider 取得 Landscape/dae/dnsmasq 的已纳入重叠角色，存在冲突则按 §1 拒绝而非抢占。外部 provider 必须显式 `provider_scope`、handoff owner、可查询 token/资源身份和回收责任。
5. 在 owner admission 同步点发布配置/处理计划；新工作取得新快照。分别确认真实能力入口（DNS/DHCP/协议流量、listener/hook）已观察到工作，而非只确认配置写入。

### 停用（disable）

1. `plan` 默认拒绝停用仍有必需 consumer 的共享 provider；只有用户显式确认 plan 给出的精确 cascade 清单才可级联，且清单必须覆盖所有仍活跃的必需 consumer，逐项列明作用域与停用顺序。只停其中一部分时不得停 provider。可选 consumer 不自动级联，分别报告 `absent/degraded`。获准计划后才按 §2 建立账本、CAS 并持久化 desired、求解 effective；随后停止新 root handle、listener 接纳和协议 admission。级联只改变 consumer 的派生 effective/actual，**不改写其自身 desired**；只有另一份独立、明确批准的 patch 才能修改 consumer 意图。provider 再启用后，当前自身 desired 仍为 enabled 的 consumer 会重新求解并可恢复，receipt 必须分别列出这些自身意图与派生状态。
2. 按协议安全单位排空：HTTP Exchange、TCP 连接、UDP association、事务/频道或独立消息由其 owner 定义；不能按 read chunk 或任意数据报换 parser。已发送字节、业务写入和不可逆操作不回滚。
3. 退休 loimi 的 hook/map/listener 与扩展 runtime lease/handle，或按显式 handoff 将实际资源交给外部 provider；资源协调确认旧代确已静默。DHCP 租约、DNS cache 和业务数据不是这里的待释放 runtime lease，分别按所属 owner 的保留、失效或迁移合同处理，不因停用被删除。只清理自己拥有且身份匹配的对象，不盲目 detach 外部对象。
4. 以三个公开 seam 观察完成：管理入口显示 operation/effective/applied/actual；真实能力入口不再产生 DNS/DHCP/协议动作且 listener/hook 已停；provider seam 显示资源已释放或交接完成。只有配置变为 disabled 而实际入口仍工作时，状态为 `needs_recovery`，不是成功。

### 再启用（re-enable）

重新 `plan`（不复用过期计划），重新核 claims、provider 外部状态、签名和各 owner revision；不得以旧 cache/旧 handle 绕过撤销。资源身份若已删除重建，按新接口存在期/namespace/generation 处理。验收必须在同一进程内完成三步，不能以重启或 boot import 替代。

## 4. 资源、依赖与 provider 交接

- **依赖**按精确 capability/module generation 固定；反向依赖决定停用顺序。循环依赖在 plan 阶段拒绝。共享 provider 只减少本候选引用，不因一个 consumer 退役而卸载其他 consumer 的 generation。
- **启用不能覆盖独立意图。** 必需 provider 未启用时，plan 默认拒绝并返回精确 activation 清单；只有用户明确批准包含这些 provider 的完整计划才可一并启用。用户显式 disabled 的 provider 绝不能因 consumer 关系被自动打开，缺实现也不得静默转成外部 fallback。可选依赖缺失只标 absent/degraded；provider 后来消失时按同一合同撤销或降级 consumer，并传播相应数据贡献失效。
- **claim** 是资源唯一写入权的声明，不是所有领域数据所有权。资源协调报告 `available/claimed/foreign/conflict/drift/recovery`；每包 NAT/map/计数由指定数据面 writer 更新，不逐包调用 `reconcile`。
- **外部 provider** 记录 `provider_id、scope、resource identities、handoff_revision、admission owner、health/last_observed`。交接是两条独立路径：loimi 停止新工作并退休自己的对象；provider 以自己的接口确认接管/释放。远端请求超时或结果不明不得换 key 盲重试、删除本地配置或宣称撤销成功，必须 `inspect` 现状；无法证明结果则 `unknown/needs_recovery`。
- 外部 provider 不能反向改变 loimi 的领域 revision，也不能读取其他模型内部状态。Landscape/dae/dnsmasq 默认角色由 loimi provider 处理；显式外部选择必须记录差异、失败传播和回退条件。provider handoff 只覆盖声明的角色与引用：例如 DHCP boot scope 不自动包含租约、TFTP listener 或 HTTP boot artifact；每项都须单独列入 `provider_scope` 并分别取得 ready/inspect 证据。DNS 角色的 scope 还须包含带 revision 的服务地址贡献及派生 RA RDNSS/DNSSL、DHCPv6 option 23/24：RA/DHCPv6 owner 负责撤销或替换旧指向，实际观察完成前 handoff 不得成功。

### provider 管理模式与交接顺序

**用户自行管理**时，用户或外部服务管理器负责配置、启动、停止和升级；loimi 只观察声明的前置条件与实际资源，不擅自向 daemon 发命令。**adapter 管理**需要用户对精确计划和材料显式授权；adapter 记录外部配置 revision、进程/operation 身份及实际 listener/健康证据，不能把进程已启动当作角色 ready。两种模式使用相同的 scoped plan/receipt。

`provider_instance`、进程和共享配置文件是跨角色 claim，不属于某一个 listener。计划必须枚举一次 reload/restart/config write 会影响的全部角色，串行化同一 provider instance 的操作并显式批准暂停范围；每个受影响角色分别记录 receipt 和实际恢复证据。例如重启同一 dnsmasq 的 DNS 配置时，DHCP/TFTP 的暂停与恢复也必须进入计划和验收，不能让 DNS 成功掩盖其他角色中断。

对**当前由外部 provider 承担的角色**执行 disable 时，loimi 可以先停自身引用和派生行为，但用户自行管理的 daemon 只能由用户按 plan 给出的精确步骤停启；loimi 持续观察实际 listener/流量，在外部尚未合作时保持 running/needs_recovery，绝不伪报角色已停。只有已授权的 adapter-managed 计划才能向外部发出对应停启命令。再启用同样须实际 ready；完整 `enable → disable → enable` 因此覆盖外部真实资源，而非只翻转 loimi 的 provider 字段。

非独占角色先准备并观察外部候选 ready，再停 loimi 新工作、撤销对应引用并退休 loimi 资源。独占 listener、内核对象或业务所有权无法并存时，先完成所有无竞争校验和准备，再停接并按合同排空；只释放 loimi 拥有且身份匹配的旧资源，随后启动/观察外部角色，最后恢复该角色的新工作。暂停范围、不可逆点和每步证据都进入 receipt，不能把两种顺序合成一个“无损切换”按钮。

外部未就绪、loimi 释放失败或任一侧结果 unknown 时，保留双方已知状态、实际中断范围和 `needs_recovery`。只有旧 loimi 实例、配置、存储与资源经 owner 复核仍可合法复用时才尝试恢复；外部 adapter 的停止/重启也进入同一 provider instance 串行区，并按全部受影响角色分别留 receipt。切回 loimi 使用同样的重新 `plan/observe/CAS`，不假定外部配置或状态兼容。

## 5. 四类实现的不同合同

| 类型 | 可热切换范围 | 必须保留/不可承诺 |
| --- | --- | --- |
| 静态 Rust module | `new_work` 或 owner 定义的 `live`；同进程停止/再启用 | 无假造 Around generation；状态、业务存储和连接按自身合同保留；配置失败可保留旧计划 |
| Around 动态 module | `prepare → publish(CAS) → acquire(lease) → retire/drain`；旧 generation 直到所有 consumer/回调/任务退出才 deinit | runtime 不认识协议/业务；签名、ABI、依赖或清理失败可 `quarantined`；原生阻塞/abort/崩溃无强制抢占或同进程隔离 |
| 协议在途工作 | 新连接/Exchange/association/事务取得新快照；旧单位保持旧 parser/handler/lease；仅在协议定义的静默点 handoff | 不按 chunk/packet 任意换代；已发送数据、重试、副作用不回滚；无 `StateHandoff` 不承诺无损迁移 |
| 内核与外部资源 | 资源协调 observe/prepare/reconcile；停接、静默、确认后销毁或交接 | 用户态 lease 排空不证明 eBPF/NAT/map/listener 已静默；跨 hook/地址/外部 daemon 无全局原子；漂移和部分完成必须可见 |

## 6. 候选失败、恢复与竞争

- 非破坏准备、CAS 失败或新计划发布失败：保留旧实际计划，单独回收候选；已发布 Around generation 的状态单列，不能假装全未发生。
- 独占 claim、不可逆 schema/业务迁移或 provider handoff 已改变旧状态后失败：停止受影响 admission，状态为 `needs_recovery`/`quarantined`，保留全部资源身份和恢复步骤；只有 owner 证明旧状态仍有效才可恢复旧计划。
- watcher 断线、revision gap、进程退出或远端结果不明：查询 owner/资源/provider，不能以 operation 404、记录过期或客户端超时推断“从未执行”；非幂等动作在 unknown 下不得自动重发。
- 回调、后台线程、内核程序或外部请求未退出：先合作停止新工作，保留可访问代码和状态，报告 `quarantined` 或需受控重启；不提前 `drop` library、map、listener 或外部 claim。受控重启只是失败后的恢复选项，不是一次成功的热开关；若正常路径只能如此，仍判为实现缺口。

## 7. 示例（语义配置，不是实现格式）

```yaml
modules:
  - target: { kind: module, id: loimi.http-application, scope: gateway }
    desired: disabled                 # 祖先意图；子项不能绕过
    source: { kind: overlay, revision: r9 }
capabilities:
  - target: { kind: capability, id: loimi.dns.resolve.v1, scope: lan0 }
    desired: enabled
    provider: loimi.dns-resolver
    source: { kind: file, revision: r42 }
    mode: new_work
  - target: { kind: capability, id: loimi.dhcp.boot.v1, scope: lan0 }
    desired: enabled                 # 逻辑角色仍启用
    provider: external.dnsmasq-a     # 实现者显式外置
    provider_scope:
      namespace: lan0
      interface_epoch: 19
      roles: [pxe_boot]              # 不隐含 lease/tftp/http_artifact
    source: { kind: api, revision: r8 }
```

`loimi.dns.resolve.v1` 的停用必须显示 DNS 查询入口停止新答案贡献、网络路由投影撤销/保留规则和实际 listener/hook 状态；仅显示 `desired=disabled` 不合格。上例中 `loimi.dhcp.boot.v1` 的逻辑角色仍是 enabled，但计划必须先停 loimi 在 `lan0` 的 PXE boot listener/writer，再由外部 provider 仅返回 `roles: [pxe_boot]` 的实际 ready/inspect；租约、TFTP listener、HTTP boot artifact 仍是未交接角色，除非另列入 scope 并分别证明。任何超时均保留 unknown 并允许恢复。

具体语义校验场景：

- **live vs new_work**：DNS owner 支持修改现有 listener 的超时并保持 listener/查询对象身份，这是 `live`；HTTP chain 新版本只给新 Exchange，已有 Exchange 继续旧快照，这是 `new_work`。若只能 restart，验收判定为实现缺口。
- **共享 provider**：DHCP provider 仍有必需 PXE consumer 时，停用 plan 默认拒绝；用户必须提交精确 cascade。可选 TFTP consumer 不会被静默停止，而显示 `absent/degraded`。
- **foreign claim**：发现外部 dnsmasq 已持有 `lan0:53` 时，loimi 计划返回 `foreign/conflict`，不得自动 detach 或 stop；只有显式 handoff 才能继续。
- **控制面自恢复**：HTTP adapter 是唯一可写配置入口时，停用它的 plan 被拒绝；先启用并确认 CLI adapter，再切换 HTTP，保证进程内仍可 re-enable。

## 8. 热开关验收（设计向量，均未执行）

测试只穿过三个公开 seam，不读取内部变量，也不把配置 disabled 当作停用证据：

1. **管理配置入口**：提交 capability 变更与 `expected_revision`，查询 receipt/`inspect`；验证 CAS、来源/版本、幂等 key、operation 阶段和 `actual`/`needs_recovery` 可见。旧 revision 必须无副作用拒绝。
2. **真实能力行为入口**：在同一进程中对 DNS 查询、DHCP/PXE 交互、协议 TCP/UDP 流量以及 listener/hook 观测执行 `enable → disable → enable`。启用期间实际答案/租约/协议动作出现；停用期间新工作不再出现，旧工作按合同排空；再次启用产生新 owner revision/资源代并恢复行为。配置查询本身不能替代流量或 hook 证据。
3. **外部 provider 交接入口**：使用实际资源和 provider-ready/inspect 接口验证默认 loimi 接管、显式外部接管、停用释放和再启用；冲突、远端超时、部分交接分别得到 `conflict/unknown/needs_recovery`，不以本地 receipt 成功冒充远端 ready。

附加必须覆盖：

- 静态 module：无 loader 也可重复 `enable → disable → enable`；
- Around 动态 module：新旧 generation 并存，旧 lease/回调退出前不卸载；撤销期间不能再次 acquire；
- 协议在途：连接/association/Exchange 固定快照，重组不改变已发送语义；
- 内核/外部资源：资源身份、旧代静默、foreign claim、部分失败和恢复证据分别可查；不承诺全局原子或无损切回。
- 控制面自恢复：最后一个配置输入不能被停用；验证“先启用另一个可写入口、再切换”的成功路径以及未准备替代入口时的无副作用拒绝。

上述均为设计验收向量，本文没有运行产品、内核、真实 provider 或协议测试；实现完成前不得把它们写成已通过。
