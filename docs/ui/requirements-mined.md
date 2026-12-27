# WebUI 需求全集（从全库文档提取）

状态：**提取产物，不是设计稿，也不是设计决定**。本文只做一件事：把 loimi 全部设计文档中**对 WebUI 构成约束**的条款穷尽地找出来、编好号、标好出处，供后续设计 WebUI 框架时逐条兑现。本文**不设计任何界面**，**不新增任何需求**，**不替文档决定标注为 U/未定的事项**。

> **v0.8.0 改判（用户指令覆盖）**：本文成文于 v0.1.0–v0.7.0 设计期；v0.8.0 完整重构的用户指令**覆盖了部分旧条款**（表格优先 / 不做通用图表框架 / 图形是第二编码 / A-B 双域导航与模式指示器 / 旧间距与页面取值等）。**改判清单与每条的现行裁定见文末「[v0.8.0 改判（用户指令覆盖）](#v080-改判用户指令覆盖)」**；其余条款继续有效，尤其是对比度、12px 字号下限、表面 Δ≥8、强标记 ≤3、主按钮 ≤1、KPI ≤3、1440×900 判定视口、单页 ≤1200、证据四档、L1 词表、不伪造数据、<1024 降级只读。

关于 Penpot：本文不引用任何 Penpot 设计稿作为依据。`docs/ui/design-gaps.md` 记录的是上一轮设计稿的**负面教训**，本文只在"这条教训来自实测发现"的意义上引用该文档的结论，不引用设计稿本身。

---

## 方法

**读的文档（53 份，含 2 份根术语表）**

| 组 | 文档 | 行数 |
| --- | --- | ---: |
| 核心 12 份 | `README.md`、`docs/requirements.md`、`docs/design.md`、`docs/runtime-composition.md`、`docs/model-map.md`、`docs/capability-matrix.md`、`docs/acceptance.md`、`docs/coverage-adjudication.md`、`docs/design-evolution.md`、`docs/protocol-processing.md`、`docs/plugin-design.md`、`docs/documentation-audit.md` | 52 + 179 + 236 + 179 + 172 + 186 + 308 + **991** + 233 + 108 + 280 + 209 |
| 模型（12 个） | `docs/models/{network,dns,egress,tls,http,applications,extensions,resources,management,protocols,diagnostics,assistance}/design.md` | 350/470/250/302/147/172/229/396/173/232/159/293 |
| 模型术语 | 同 12 个目录的 `GLOSSARY.md` | 23–65 |
| UI | `docs/ui/scope-inventory.md`（540）、`information-architecture.md`（195）、`declarative-model.md`（154）、`bootstrap.md`（143）、`data-contract.md`（139）、`design-gaps.md`（205）、`spec-review.md`（315）、`visual-spec.md`（154）、`README.md`（74） | |
| ADR | `docs/adr/0001`–`0006` | 11–15 |
| 术语 | `GLOSSARY.md`、`GLOSSARY-MAP.md` | |

`coverage-adjudication.md` 的 991 行按 §0–§14 + 附录分段完整读完，不是摘要。

**怎么提取的**

1. 六个独立提取通道并行：核心文档组、模型组 A（6 模型）、模型组 B（6 模型）、覆盖裁定、验收+能力矩阵、UI 文档组。每个通道按同一口径记录：来源行号 / 约束 / 类别 / 违反后果 / 原文引用。六组合计 329 条原始条目。
2. UI 相关文档由主提取者自读，因为它们是二手材料，需要逐条判断"这是文档规定，还是上一轮设计者自己的选择"——只有前者算约束；后者若必须保留，标注为〔设计抽象，非文档要求〕。
3. **机器校验**：对六组提取结果里的 264 个 `文件:行号` 引用做越界检查（0 处越界、0 处文件缺失）。归并成稿后对本文**全部 337 个引用与 212 条原文引用**重跑一次：引用 100% 落在文件行数范围内；212 条引文逐条比对，**100% 能在该条「来源」所列文件的原文中逐字命中**（比对时忽略 Markdown 记号、标点与空白）。
4. 归并去重后按八类重排并统一编号 `R-001`–`R-202`。**同一约束若在多个文档重复出现，只保留一条并合并出处**；若两个来源对同一件事的强度不同（如"文档要求"vs"能力矩阵证据状态"），分别保留并在条目里点明。
5. 类别口径：一条约束若同时涉及两类，归入其**主要**约束面；在"违反后果"里点出交叉影响。

**提取口径（什么算"对 UI 构成约束"）**

- 算：限定 UI 必须如何呈现状态、如何组织信息、允许/禁止哪些操作、如何表达未知与证据、如何分栏分期、如何寻址导航。
- 不算：纯内部实现（Rust crate 选择、纯函数 seam、摘要算法、depth/leverage/locality、原型 fixture、测试清单本身）。若实现细节产生**用户可见状态或操作限制**，按后者提取。
- 文档标注 `U`/未定/待决的，**原样标注**，不替它决定，也不替它补默认值。

**第二轮查漏**：归并后逐条对照验收文档通道（33 条 `A-*`）与能力矩阵通道（11 条 `CAP-*`），把正文未覆盖的 10 条补入 §九（R-203–R-212），不做静默丢弃。

**编号约定与可追溯性**：`R-NNN` 为最终编号，连续无缺口（R-001–R-212）。归并时丢弃了六条通道自己的临时编号（`C-*` / `M-*` / `CA-*` / `U-*` / `A-*` / `CAP-*`）——回溯以每条 `来源` 里的**文件:行号**为准，它同时是校验用的锚点；仅凭临时编号无法复核，故不保留。重复约束已合并出处，未保留"同一条在几处出现过"的计数，因为那会暗示一个不存在的强度分级。

---

## 一、状态表达约束

> 这一节回答"UI 上能出现哪些状态、每个状态必须表达什么"。多数条目来自 `runtime-composition.md §3` 的五视图、各模型的状态机、以及 `data-contract.md` 的词表。

### R-001
- **来源**：docs/runtime-composition.md:62-68；docs/runtime-composition.md:52
- **约束**：每个 capability 必须同时呈现五个视图，不得压成一个布尔值或一个"健康"标签：`desired`（用户意图＋配置来源与 revision）、`effective`（owner 校验/依赖/策略解析后的组合结果）、`applied`（owner 已确认发布的运行计划及其 revision，**尚未证明全部资源观察一致**）、`actual`（真实 admission/协议处理/listener/hook/map/外部资源的观察结果）、`operation`（本次 apply 的步骤、承诺点、未知与恢复）。
- **类别**：状态表达
- **违反后果**：单一开关必然压平五视图，`applied ≠ actual` 这一最关键差异无法显示；用户把"计划已发布"读成"资源已一致"。
- **原文引用**：`每个 capability 同时维护五个视图（不压成一个布尔值）`

### R-002
- **来源**：docs/models/management/design.md:88；docs/runtime-composition.md:52
- **约束**：执行结果必须三值可分——无法观察 `unknown`、尚未执行 `not_started`、明确无需执行 `not_applicable`；`applied_revision` 只在 owner 确认后才赋值。三者不得互相替代，也不得用空值/0/灰色表示 unknown。
- **类别**：状态表达
- **违反后果**：把 unknown 显示成 not_started（或反之），造成误重试，或让用户以为功能没动而实际已在途。
- **原文引用**：`无法观察为unknown，尚未执行为not_started，明确无需执行为not_applicable`

### R-003
- **来源**：docs/runtime-composition.md:66；docs/ui/declarative-model.md:136
- **约束**：`applied` 有一个其他系统没有的**第三形态**：计划已发布、但 owner 声明该资源不可观察。此时 applied 有值而 actual 是 `unknown`，**两者都不是错误**，不得渲染成失败或告警。
- **类别**：状态表达
- **违反后果**：把正常的"不可观察"标成异常，用户会去修一个不存在的问题；或反过来把 applied 当 actual 用。
- **原文引用**：`计划已发布、但 owner 声明该资源不可观察，此时 applied 有值而 actual 是 unknown，两者都不是错误`

### R-004
- **来源**：docs/runtime-composition.md:70
- **约束**：module 与 capability 有祖先/子项关系。关闭整个 module 是全部 capability 的祖先级 desired，**子项不得以 `enabled` 覆盖祖先 `disabled`**；祖先禁用期间可以保存子项意图但不得激活；再启用时按各子项**当前自身 desired** 重新求解，不得把用户明确关闭过的子项偷偷打开。UI 需要第五种表达——"已保存但被祖先压制"，它既不是 disabled 也不是 enabled。
- **类别**：状态表达
- **违反后果**：界面显示子项"已启用"而祖先已禁用；再启用时静默点亮用户已明确关闭的子项，等于篡改意图。
- **原文引用**：`子项不能以 enabled 覆盖祖先 disabled`

### R-005
- **来源**：docs/models/management/design.md:89；docs/runtime-composition.md:28；docs/ui/data-contract.md:64-82
- **约束**：以下五种"不可用"必须分列，**不得合并计数、不得共用一个灰色态**：`disabled`（用户关的）、`默认关闭`（出厂/领域默认）、`unsupported`（明确不做）、`temporarily_unavailable`（暂时不可用）、`尚未核查`（证据未闭合）。`restart_required` 另算，且必须标为**实现缺口**而非"已启用但有延迟"。
- **类别**：状态表达
- **违反后果**：把"默认关闭"显示成"未实现"（用户以为能力缺失），把"明确不支持"显示成"暂时不可用"（用户一直等），把"尚未核查"显示成"不支持"（静默缩小承诺范围）。
- **原文引用**：`unsupported、配置disabled、暂时unavailable分别表示`

### R-006
- **来源**：docs/models/management/design.md:88；docs/ui/declarative-model.md:58
- **约束**：`needs_recovery` 必须作为独立终态显示，且与 `failed` 区分：它是"部分效果已经发生、重试或回滚都不对、需要人看着当前真实状态做决定"。界面必须给出**恰好一个主行动**（重新计划 / 交回 / 人工接管并记录），而不是只标红。
- **类别**：状态表达
- **违反后果**：把部分完成显示成完全失败，用户重放已补偿步骤；或只标红不给下一步，用户卡死。
- **原文引用**：`它和 failed 的区别是：部分效果已经发生，简单地重试或回滚都不对`

### R-007
- **来源**：docs/runtime-composition.md:128；docs/ui/declarative-model.md:52-54
- **约束**：`unknown` 是**证据缺失的正常终态**，既不是成功也不是失败，且**不能靠等待自动收敛**。正确出路是先查询（inspect），**不是换一个 request key 重发**；非幂等动作在 unknown 下自动重发是危险的。
- **类别**：状态表达
- **违反后果**：UI 用"加载中/稍后自动刷新"掩盖 unknown；或提供"重试"作为默认出口，对可能已执行的远端动作做第二次执行。
- **原文引用**：`它既不是成功也不是失败，而是"现在无法判断"。正确的应对是先查询（inspect）`

### R-008
- **来源**：docs/runtime-composition.md:99；docs/models/resources/design.md:77
- **约束**：资源协调报告的六态是 `available / claimed / foreign / conflict / drift / recovery`。UI 必须能区分至少三组：`claimed`（我有写入权）与 `foreign`（他人在写）、`conflict`（两个 claim 互斥）与 `drift`（与声明不符）、`recovery`（部分完成/结果不明待恢复）。**不得压成"空闲/占用"二态**。
- **类别**：状态表达
- **违反后果**：foreign 显示成"空闲可用"，用户去删别人的 filter/qdisc；drift 显示成冲突，用户放弃协调。
- **原文引用**：`资源协调报告 available/claimed/foreign/conflict/drift/recovery`

### R-009
- **来源**：docs/models/resources/design.md:47；docs/models/resources/design.md:77
- **约束**：resource 六态**不是互斥枚举**，而是位置/对象/权利、观察完整性、操作结果三组正交轴的投影。UI 不能做成六选一的下拉字段——同一对象可以同时"已被我 claim + 外部 drift + retired 但保留"。
- **类别**：状态表达
- **违反后果**：压成一个字段后，任一组合同时状态丢失，用户无法判断"该协调还是该放弃"。
- **原文引用**：`三者不可相互替代`（locator / identity / claim）

### R-010
- **来源**：docs/models/network/design.md:180
- **约束**：上联的**寻址状态**（`disabled / waiting-interface / acquiring / leased / renewing / rebinding / expired`）与**安装状态**（`not-installed / applying / applied / degraded / withdrawing`）是两个正交维度，必须能同时显示；`leased` 与 `applied` 必须能并存。
- **类别**：状态表达
- **违反后果**：把"拿到地址"显示成"已可用"，用户在 NAT/默认路由尚未安装时误判网络已就绪。
- **原文引用**：`寻址状态 …与安装状态 …正交`

### R-011
- **来源**：docs/models/network/design.md:180
- **约束**：获得合法地址但安装失败时，必须显示"保留证据 + degraded"，并**明确不发布可用默认路由、不自动回滚**。UI 不得提供乐观成功提示或暗示系统会自己恢复。
- **类别**：状态表达
- **违反后果**：界面暗示已恢复，实际半失败，用户不会去处理恢复项。
- **原文引用**：`保留证据并报 degraded，不能发布可用默认路由或假称自动回滚`

### R-012
- **来源**：docs/models/network/design.md:29；docs/models/network/design.md:253
- **约束**：链路健康必须限定口径：参考配置只支持 IPv4 ICMP、最多 4 个显式 targets、默认关闭；`Unknown` 是合法初始态，首轮失败不计失败数，reliability 按本轮实际 targets 封顶。**不得**把它展示为 DHCP 租约 / IPv6 / 节点通道的整体健康。
- **类别**：状态表达
- **违反后果**：用户把 ICMP 探针结果当成"整条上联/整个出口可用"，误判代理节点或 IPv6 故障。
- **原文引用**：`当前配置只支持 IPv4 ICMP，最多四个显式 targets`

### R-013
- **来源**：docs/models/egress/design.md:27
- **约束**：出口健康必须按**六个 health domain** 分别展示（`TCP / DNS-UDP / data-UDP × IPv4 / IPv6`），状态至少分 `Unknown / Unsupported / Unavailable / Available / BorrowedAdmission / ProbeInfrastructureError`；每条记录带 `node_revision, health_domain, family, observed_path, probe/traffic kind, result, sequence, observed_at, validity`。一次 DNS probe 成功不得升级为 data-UDP 已成功。
- **类别**：状态表达
- **违反后果**：六域压成一个"节点健康"布尔，用户以 UDP 业务为前提排障时查错方向。
- **原文引用**：`Unknown、Unsupported、Unavailable、Available、BorrowedAdmission、ProbeInfrastructureError 分别报告`

### R-014
- **来源**：docs/models/egress/design.md:23
- **约束**：data-UDP 借用同族 DNS-UDP 或 TCP 健康准入时，必须标 `BorrowedAdmission`，且**不得**标记 data-UDP 已成功；组对外公布的 optimistic alive 与真实健康不同时，两者都要显示。
- **类别**：状态表达
- **违反后果**：借用准入被显示为"UDP 可用"，用户按错误前提配置策略。
- **原文引用**：`返回UDP4channel+Borrowed DNS-UDP evidence，不标data-UDP已成功`

### R-015
- **来源**：docs/design.md:61；docs/acceptance.md:160；docs/models/network/design.md:151
- **约束**：一次启动交互必须分报**五个独立结果**：`response_build`、`address_reply`、`boot_decision`、`delivery_attempt`、`client_execution`。DHCP ACK、PXE 应答或 TFTP `sent` 都不得回写为文件已取得、脚本已执行或设备已启动；任一阶段失败必须保留其输入、作用域、配置 revision、发送/本地交付结果和恢复动作。
- **类别**：状态表达
- **违反后果**：一个阶段的对勾掩盖另一阶段的省略，用户得到"设备已启动"的错觉。
- **原文引用**：`地址应答和启动决策成功不能掩盖 bootfile 因报文空间不足而被省略`

### R-016
- **来源**：docs/acceptance.md:160；docs/models/network/design.md:158
- **约束**：`response_build` 内部必须逐项显示每个 option 的 `included` 或 `omitted(reason)`，reason 取值 `no_space / reserved / not_requested / overridden`，并单独保留 overload 决策与最终字节布局。否则"DHCP ACK 已发但 bootfile 未进包"这种状态不可诊断。
- **类别**：状态表达
- **违反后果**：ACK 成功被显示为启动成功，客户端实际拿不到 bootfile，用户无从定位。
- **原文引用**：`每项须携带 included / omitted(reason=no_space|reserved|not_requested|overridden)`

### R-017
- **来源**：docs/models/network/design.md:153-158；docs/acceptance.md:163
- **约束**：`BootDecision` 的输入必须显式携带三个正交维度并在 UI/诊断上可见：`exchange_form ∈ {Dhcp, Bootp}`、`boot_channel ∈ {HeaderFields, Options, VendorEncap, Both}`、`capability_scope ∈ {All, PxeOnly, ProxyOnly}`。缺 architecture 不得静默当成某个固件类型；未知字段只能匹配显式允许的 unknown 分支。
- **类别**：状态表达
- **违反后果**：UI 用默认值补全未知字段，用户误判启动决策依据；PXE-only 选项外泄给非 PXE 客户端而界面无显示。
- **原文引用**：`缺少 architecture 不得静默当成某个固件类型；未知字段只能匹配显式允许的 unknown 分支`

### R-018
- **来源**：docs/acceptance.md:170-171；docs/models/network/design.md:147
- **约束**：DUID 的"配置值"与"已持久化的值"冲突时**不得静默让位**：必须报告冲突、标出实际来源（租约文件 `duid` 行 vs 配置项），并给显式选择（覆盖／沿用）。无持久载体时必须报告身份不稳定。
- **类别**：状态表达
- **违反后果**：`--dhcp-duid` 被静默忽略，界面还显示配置值，用户以为设置已生效，客户端把服务器当新服务器。
- **原文引用**：`配置值与已持久值冲突时**报告并给显式选择**，不静默让位`

### R-019
- **来源**：docs/acceptance.md:179；docs/models/network/design.md:151
- **约束**：`delivery_attempt.success` **只能**由端到端内容校验支撑，否则必须显式标注为**未知**；服务端 `sent` 日志、写 socket 成功、200 都不得作为"客户端已取得"的证据。失败原因须按阶段细分（名字/路径、打开/权限、帧非法、读取、放弃、并发丢弃、TID 错）。
- **类别**：状态表达
- **违反后果**：日志归属正确、内容错误的情形被显示为交付成功（TFTP 实测已证明该缺陷真实存在）。
- **原文引用**：`delivery_attempt.success 只能由端到端内容校验支撑，否则显式标注为未知`

### R-020
- **来源**：docs/acceptance.md:180-181；docs/models/network/design.md:151
- **约束**："无应答"必须是**服务端侧可查询的显式状态**（计数＋原因），不能等客户端反馈。RFC 1350 的错误包不被重传不被确认，客户端无法区分"丢弃"与"网络丢了"。
- **类别**：状态表达
- **违反后果**：界面只有"客户端超时"，无法区分是容量丢弃、单端口失败还是真的丢包。
- **原文引用**：`「我丢弃了／我没发出去」必须是服务端侧的显式状态`

### R-021
- **来源**：docs/models/tls/design.md:74
- **约束**：CA 信任必须显示为三态 `AcceptsConfiguredCA / DoesNotAccept / Unknown`，配 `TrustConfiguration{role, trust_store_id, revision, policy}`；**禁止压成设备级 boolean**。未知关系既不是拒绝也不是信任。
- **类别**：状态表达
- **违反后果**：Unknown 显示成"不受信"，用户去修一个不存在的信任问题；或显示成"已信任"，误判可解密。
- **原文引用**：`其结果为 AcceptsConfiguredCA / DoesNotAccept / Unknown；只在配置或可信本机控制面可证明时给前两项`

### R-022
- **来源**：docs/models/tls/design.md:66-72；docs/models/tls/GLOSSARY.md:31；docs/model-map.md:41
- **约束**：TLS 验证方向必须分开显示且互不代用：客户端→loimi、loimi→源站、loimi→出口节点、服务端→TLS 客户端；加上"插件发布者→loimi runtime"这一**非 TLS** 关系，共五类。信任关系维度是"方向 × 应用 × CA"，一维或二维都是错的。
- **类别**：状态表达
- **违反后果**：四类信任混排成一个"可信"徽标，用户按错误方向判断谁验证了谁。
- **原文引用**：`这些方向不共享同一信任含义`

### R-023
- **来源**：docs/models/tls/design.md:122-124
- **约束**：必须把 `IssuanceOperation`（签发操作）、`CertificateMaterial`（candidate/validated/active-for-purpose/retiring/revoked-expired）、`ResolverSnapshot`（listener 的 host→key 快照）显示为**三个独立对象**。操作失败不表示材料失效；publish 失败不等于删除旧快照。
- **类别**：状态表达
- **违反后果**：用户看到"续期失败"就以为服务证书已失效；或看到新快照就以为旧连接已切换。
- **原文引用**：`只说明这个操作；不直接表示 active key/chain 已变或已无效`

### R-024
- **来源**：docs/models/tls/design.md:147
- **约束**：多个 TLS listener 的发布**不承诺全局原子**：必须显示部分应用与每个 listener 各自的 revision，不得出现"证书已全局生效"的单一状态。
- **类别**：状态表达
- **违反后果**：API 发布成功、gateway 失败时用户以为全站已换证，实际 gateway 仍用旧材料。
- **原文引用**：`多个 TLS listener 不承诺全局原子；一个 listener 失败可报告部分应用`

### R-025
- **来源**：docs/models/tls/design.md:179-190
- **约束**：三个容易被合并的状态必须独立：`EarlyDataOffered`（0-RTT 独立结果，默认 reject，拒绝 0-RTT ≠ 拒绝连接）；`CancelRequested → Cancelled / OutcomeUnknown`（视远端是否已处理）；`Truncated(known_bytes)`（未收到 peer close_notify）。
- **类别**：状态表达
- **违反后果**：用户以为连接被拒而换证书；或以为已取消而远端实际已签发，产生孤儿证书与重复订单。
- **原文引用**：`拒绝0-RTT不等于拒绝所有正常连接`

### R-026
- **来源**：docs/models/tls/design.md:203-208
- **约束**：SNI 只能标为 `VisibleSni(name, source=ClientHello)` 的**提示**，不是认证；ECH 下内名不可见须标 `unavailable`；证书链不可得、未请求 client cert 须显示 `unavailable` / `NotRequested`，不得以缓存或邻接流量臆造。
- **类别**：状态表达
- **违反后果**：outer SNI 被当 origin identity；"没有证书证据"被显示为"已验证"。
- **原文引用**：`没有/畸形/outer name 不能转为 origin identity`

### R-027
- **来源**：docs/models/http/design.md:66；docs/models/http/design.md:104
- **约束**：`Exchange` 结果必须显示本地响应/上游响应/交接/取消/协议失败 + 选定链 revision + 各 Attempt 与已交付进度；**禁止**用单个 success 布尔代表两腿和业务保存都成功。`Attempt` 终态必须区分 `completed / known-unprocessed / uncertain / failed-before-send`。
- **类别**：状态表达
- **违反后果**：200 被显示为"业务完成"，掩盖交付截断或存储失败；已发送但失联被显示为"未执行"并触发重试。
- **原文引用**：`单个 success 布尔值代表两腿和业务保存都成功`（列为"不应混入"）

### R-028
- **来源**：docs/models/applications/design.md:66；docs/protocol-processing.md:63
- **约束**：三种"完成"必须分别报告：HTTP framing 完成、应用记录/usage 语义完成、本地存储提交。HTTP 200、AttemptFinished、PUBACK、本地 store commit 都不是统一替代物。写入本地发送队列、对端传输接收、协议确认、业务提交是**四个不同承诺点**。
- **类别**：状态表达
- **违反后果**：一个"成功"徽标同时代表三件不同的事，排障与对账都失去依据。
- **原文引用**：`HTTP body end、TCP EOF及业务完成不是同一事件`

### R-029
- **来源**：docs/models/applications/design.md:62
- **约束**：usage 证据必须分五类显示 `observed-final / partial / absent / malformed / conflicting`，带原单位与来源；缺字段、断流、源站失败**不填零**，不得把代理字节数当 usage。
- **类别**：状态表达
- **违反后果**：缺失用量显示为 0，账单与统计被静默低估。
- **原文引用**：`缺字段、断流、源站失败不填零`

### R-030
- **来源**：docs/models/applications/design.md:132；docs/models/management/design.md:76
- **约束**：主动操作/管理变更的结果必须按证据分 `confirmed-success / confirmed-failure / not-sent / outcome-unknown`；**lost response 不等于 not-sent**，无查询/去重支持时停在 unknown，不自动重放有副作用命令。
- **类别**：状态表达
- **违反后果**：响应丢失被显示为未执行并触发重放，造成重复副作用（如重复下发设备指令、重复扣费）。
- **原文引用**：`lost response 不等于 not-sent`

### R-031
- **来源**：docs/models/tls/design.md:166
- **约束**：吊销请求成功、CA 通知、本地 resolver 移除**不是一个原子事件**，必须分别报告；对已建立连接是否立即 abort 属 purpose 策略，须显式说明，且不承诺已发 bytes 回滚。
- **类别**：状态表达
- **违反后果**：用户按"已吊销"立即停止全部服务，实际本地仍在服务；或反之以为已断开而连接仍在。
- **原文引用**：`吊销请求成功的时间、CA 通知与本地 resolver 移除不是一个原子事件`

### R-032
- **来源**：docs/models/management/design.md:63；docs/design.md:116
- **约束**：证书签发/续期操作状态与"当前可服务的证书材料"必须分开显示；不得因操作处于 Processing 就显示为材料已替换；不得无条件回退已过期/撤销证书；更换证书不得显示为重新认证了全部在途连接。
- **类别**：状态表达
- **违反后果**：把"续期中"显示成证书可用性变化，用户误判握手可用性或在途连接的认证状态。
- **原文引用**：`不能因操作进入Processing就替换为不可服务材料`

### R-033
- **来源**：docs/models/extensions/design.md:123-128；docs/plugin-design.md:126-133（状态图）
- **约束**：扩展候选必须按 `Received → Verified → Mapped → InitReady → Prepared → Published` 逐阶段显示；`Rejecting/Disposing` 与 `Rejected/Disposed` 分开，后者只在清理确认后成立；`Quarantined` 是一等状态且默认动作**不能是"重试"**。
- **类别**：状态表达
- **违反后果**：把"清理中"渲染成"已拒绝/已消失"，操作者会在原生资源仍在时重试装载，对同一映射重复 init。
- **原文引用**：`只有清理确认结束才为 Rejected/Disposed`

### R-034
- **来源**：docs/models/extensions/design.md:124,159；docs/runtime-composition.md:120
- **约束**：三件事必须分开显示："目录已关闭/停止可发现"、"consumer 停止新工作"、"在途工作排空/资源回收"。普通 retire 后只能显示"停新获取，consumer 协调中"，不能显示"已卸载"。
- **类别**：状态表达
- **违反后果**：用户以为旧扩展已停用，实际旧计划仍可派生新业务；提前 drop library 会击穿仍在运行的代码。
- **原文引用**：`普通 retire 关目录不等于 consumer 已静默`

### R-035
- **来源**：docs/models/extensions/design.md:127
- **约束**：禁止把寿命压成一个计数：至少分开显示根/计划持有者、派生工作/回调、后台任务、内部回收保留、依赖引用；不得用一个引用计数解释全部寿命。
- **类别**：状态表达
- **违反后果**：一个"引用数 0"被误读为可回收，实际后台任务或回调仍在。
- **原文引用**：`不用一个 Arc::strong_count 解释全部寿命`

### R-036
- **来源**：docs/models/protocols/design.md:70-79
- **约束**：承载每方向状态必须独立显示 `Open / InputEnded / WriteClosing / WriteClosed / Failed(WriteZero)`；零容量 read 不得显示 EOF；非空 write 返回 0 不得显示成功或"可立即再试的 Pending"；输入 EOF 后另一方向仍可收响应。
- **类别**：状态表达
- **违反后果**：把"调用者未给 credit"显示成连接结束，或把零写当成功，用户据此误判双向状态。
- **原文引用**：`把返回零误报 EOF`；`把零写当成功或可立即再试的 Pending`

### R-037
- **来源**：docs/models/protocols/design.md:47,142,147
- **约束**：解释方式/处理所有者转换时必须显示**交接账本**：各方向"已接收/已消费/已转送/尚待交付"分开；没有 ledger 完整性不得显示"无损"；读取与发送进度不是业务 ACK。
- **类别**：状态表达
- **违反后果**：把"已读入"当"已转送/已交付"，回退时重发前缀，上游收到重复内容。
- **原文引用**：`没有 ledger 完整性就不称无损`

### R-038
- **来源**：docs/models/protocols/design.md:138-142,172
- **约束**：入口选择必须显示 `Unselected / Probing / ServerPathChosen / Selected / Relay / EffectsCommitted`；Probing 的子结果 `Match(evidence)/NeedMore/NoMatch/Ambiguous/BudgetExceeded` 分别返回；**端口只是配置条件不是协议事实**；自动 probe 默认关闭。
- **类别**：状态表达
- **违反后果**：UI 以端口推断协议，或把 Ambiguous 显示为识别成功。
- **原文引用**：`端口只是配置条件，不是协议事实`

### R-039
- **来源**：docs/models/http/design.md:103,34
- **约束**：final head 一旦提交即不可更改 status；错误必须带「发生腿与阶段」，且不得在最终 head 已发后再写第二个错误响应。
- **类别**：状态表达
- **违反后果**：UI 提供"改为错误页"类操作导致协议违规；错误定位不到腿/阶段。
- **原文引用**：`final head 一旦提交不能更改 status`

---

## 二、操作安全约束

> 这一节回答"哪些动作不能一键完成、必须有确认、必须先出证据、必须拒绝"。loimi 的安全模型是**声明式 + 显式授权 + 不抢占**：危险不来自"点错按钮"，而来自"把意图当事实""把未知当成功""替用户做范围决定"。

### R-040
- **来源**：docs/runtime-composition.md:74；docs/ui/scope-inventory.md:411,418；docs/ui/spec-review.md:263
- **约束**：**不能停用最后一个可写配置入口**。`plan` 必须阻止停用最后一个此类入口（即使目标是可热停用的 HTTP adapter 或 watcher）；UI 上该能力行必须有"停用会导致自锁"的显式状态；拒绝时须给出替代入口的启用路径，**不能只报错**；切换唯一入口前必须先启用并验证另一个管理输入。
- **类别**：操作安全
- **违反后果**：进程还在跑但没有任何界面能改回来，只能重启——这是 UI 自己把自己锁死，且该约束不属于任何单个能力，按能力逐条设计必然漏掉。
- **原文引用**：`plan 必须阻止停用最后一个此类入口…否则明确拒绝`

### R-041
- **来源**：docs/runtime-composition.md:100-101；docs/ui/scope-inventory.md:426；docs/acceptance.md:73
- **约束**：provider 交接是**两条独立路径**（loimi 停止新工作并退休自己的对象；provider 以自己的接口确认接管/释放），且 **scope 逐角色枚举**——`roles: [pxe_boot]` 不隐含 lease / TFTP listener / HTTP boot artifact。UI 必须是逐角色勾选 + 双向确认 + 每角色自己的 ready/inspect 证据，**不是一个"移交"按钮**。
- **类别**：操作安全
- **违反后果**：一个总开关会让用户以为整条启动链已移交，实际只有启动决策移交、租约仍在 loimi 手里；两套职责同时写同一角色。
- **原文引用**：`交接界面必须是逐角色勾选 + 双向确认，不是一个"移交"按钮`

### R-042
- **来源**：docs/runtime-composition.md:9；docs/ui/design-gaps.md 语境见 docs/ui/scope-inventory.md:424
- **约束**：发现 foreign writer 或资源占用时，**不得自动抢占、detach 或 stop**，必须显式失败并报告冲突，等用户处置或提交显式交接计划；冲突状态的唯一出路是"提交显式交接计划"，**没有"强制接管"按钮，也没有"重试即可"这个出路**。
- **类别**：操作安全
- **违反后果**：自动抢占会破坏别人正在服务的实例（如停掉正在服务的 dnsmasq），而且是比报错更糟的行为。
- **原文引用**：`发现 foreign writer/资源时不得自动抢占、detach 或 stop，必须显式失败并报告冲突`

### R-043
- **来源**：docs/runtime-composition.md:105
- **约束**：外部 provider 有两种管理模式，**可执行动作集合不同**，UI 必须按模式变灰而非统一禁用：① 用户自行管理——loimi 只观察声明的前置条件与实际资源，**不擅自向 daemon 发命令**；② adapter 管理——需用户对精确计划和材料显式授权，且记录外部配置 revision、进程/operation 身份及实际 listener/健康证据。**"进程已启动"不等于"角色 ready"**。
- **类别**：操作安全
- **违反后果**：把两种模式做成同一组按钮，用户点击后 loimi 会去停一个它无权停的外部 daemon；或反过来能停却不给停。
- **原文引用**：`不能把进程已启动当作角色 ready`

### R-044
- **来源**：docs/runtime-composition.md:86；docs/requirements.md:131；docs/acceptance.md:69
- **约束**：停用共享 provider 时 `plan` **默认拒绝**；只有用户显式确认 plan 给出的**精确 cascade 清单**才可级联，且清单必须覆盖所有仍活跃的必需 consumer、逐项列明作用域与停用顺序；只停其中一部分时不得停 provider；可选 consumer **不自动级联**，分别报告 `absent/degraded`。级联只改变 consumer 的派生状态，**不改写其自身 desired**。
- **类别**：操作安全
- **违反后果**：一次关闭连带停掉其他能力且界面看不出影响面；或把用户的显式意图改写成"被级联关闭"，再启用时无法恢复原意图。
- **原文引用**：`必须列出仍在使用它的 consumer，并由用户选择拒绝或显式级联`

### R-045
- **来源**：docs/runtime-composition.md:107；docs/acceptance.md:73
- **约束**：`provider_instance`、进程和共享配置文件是**跨角色 claim**。计划必须枚举一次 reload/restart/config write 会影响的**全部角色**，串行化同一 provider instance 的操作，显式批准暂停范围，并逐角色记录 receipt 与实际恢复证据——**不能让一个角色的成功掩盖其他角色中断**。
- **类别**：操作安全
- **违反后果**：重启同一 dnsmasq 的 DNS 配置时，DHCP/TFTP 的暂停被静默吞掉，界面只报 DNS 成功。
- **原文引用**：`不能让 DNS 成功掩盖其他角色中断`

### R-046
- **来源**：docs/requirements.md:101；docs/adr/0006-mcp-external-agent-composition.md:9,13；docs/models/assistance/design.md:138
- **约束**：以下动作**不得**做成一键/一次点击完成：生产配置变更、native 生命周期（prepare/publish/retire）、TLS 范围变更、在线重放、主动业务命令、不可逆迁移。它们必须绑定**精确计划 + 授权材料 + 证据入口**，即使动作可逆、幂等、无外部副作用也不行（"即使可逆、幂等且无外部副作用，生产配置变更仍只接受精确授权"）。
- **类别**：操作安全
- **违反后果**：高危动作绕过计划与授权展示，UI 成为无审查的提权通道；自然语言"批准"被当成授权。
- **原文引用**：`生产变更、native 生命周期、TLS 范围、在线重放、主动业务命令和不可逆迁移仍须精确计划与授权`

### R-047
- **来源**：docs/models/assistance/design.md:138,158；docs/acceptance.md:298；docs/requirements.md:101
- **约束**：envelope（持续/低风险）授权只能覆盖**有界**的低风险可判定操作：有界只读查询、非生产隔离工作区离线 fixture、限定诊断计划。它**不得**扩大到网络 apply、native 生命周期、TLS 范围、schema 迁移、在线 replay、主动业务命令；扩大动作、目标、数据或预算即必须拒绝。
- **类别**：操作安全
- **违反后果**：UI 提供"一直允许"开关，高危动作被持续授权，绕开逐次计划与证据。
- **原文引用**：`即使可逆、幂等且无外部副作用，生产配置变更仍只接受精确授权`

### R-048
- **来源**：docs/runtime-composition.md:36-40；docs/ui/scope-inventory.md:164；docs/models/management/design.md:76
- **约束**：`plan` 带**有效期与前置条件**；外部状态或 revision 变化后必须重新 `plan`，**不能以相同文本/hash 当作仍可执行**。计划必须有"过期"状态，且**过期不是失败**。
- **类别**：操作安全
- **违反后果**：UI 允许执行过期计划；或把过期当失败导致重复提交。
- **原文引用**：`计划有效期。外部状态或 revision 变化后必须重新 plan`

### R-049
- **来源**：docs/runtime-composition.md:40
- **约束**：`plan` **不启动业务、不创建资源、不抢占独占资源、不执行远端请求**；不能在 UI 上把 plan 呈现为"预安装完成"。Around native `open/prepare` 若创建受控资源，必须作为 `apply` 中具名、可查询且可补偿的准备步骤执行，**不能称为纯 plan 的 standby 预检**。
- **类别**：操作安全
- **违反后果**：用户以为 plan 是试运行，实际已经积累了资源与副作用；反复 plan 即反复准备。
- **原文引用**：`plan 不启动业务、不创建资源、不抢占独占资源、不执行远端请求`

### R-050
- **来源**：docs/models/extensions/design.md:76
- **约束**：`prepare` 不是无副作用预览：UI 必须把 prepare 与 publish 作为**两个动作**，prepare 结果不得显示为"已安装/已启用"；`discard` 是"请求清理"而非立即 drop。
- **类别**：操作安全
- **违反后果**：把 prepare 当试运行，用户反复准备即在累积受控 native/内存资源。
- **原文引用**：`prepare 可产生受控 native/内存资源，不是无副作用函数`

### R-051
- **来源**：docs/models/management/design.md:142；docs/runtime-composition.md:46；docs/models/resources/design.md:57
- **约束**：**保存失败不得产生任何运行侧准备或资源副作用**；保存成功后任何后续失败都保留 desired 和已完成效果，**不静默把配置改回旧值**。反过来，运行已改变而保存失败时必须报告**实际生效状态和漂移**，不得声称"未修改"。
- **类别**：操作安全
- **违反后果**：失败后自动回滚与"声明式系统不回滚 spec"相反，用户以为意图没保存；或把"实际已生效但没存下"显示成"什么都没发生"。
- **原文引用**：`保存失败不得产生运行侧准备或资源副作用`

### R-052
- **来源**：docs/runtime-composition.md:44；docs/models/management/design.md:142；docs/ui/spec-review.md（经 docs/ui/scope-inventory.md:417）
- **约束**：所有写操作必须带 `expected_revision` 做 CAS：旧 revision 提交必须被**无副作用拒绝**；同层重复目标、未知目标、scope 歧义必须在副作用前拒绝；`hash` 相同不证明外部资源身份相同。UI 必须把旧版本冲突显示为冲突，不得用"后写覆盖先写"消除。
- **类别**：操作安全
- **违反后果**：并发编辑静默丢失；用相同文本绕过 CAS 会把并发覆盖伪装成成功。
- **原文引用**：`旧 revision 必须无副作用拒绝`

### R-053
- **来源**：docs/runtime-composition.md:128；docs/models/management/design.md:140；docs/models/assistance/design.md:251
- **约束**：watcher 断线、revision gap、进程退出或远端结果不明时，**不能以 operation 404、记录过期或客户端超时推断"从未执行"**；非幂等动作在 unknown 下**不得自动重发**，也不得换 key 盲重试；必须先 `inspect` 现状，无法证明则保持 `unknown/needs_recovery`。UI **不得把"重发"作为默认行动**。
- **类别**：操作安全
- **违反后果**：对可能已执行的远端动作做第二次执行（重复发证、重复下单、重复迁移），且无处追溯。
- **原文引用**：`不能以 operation 404、记录过期或客户端超时推断"从未执行"`

### R-054
- **来源**：docs/runtime-composition.md:48；docs/models/resources/design.md:279
- **约束**：**取消/超时不等于 native、内核或远端调用已退出**。取消只改变请求状态，不证明已停止；未退出对象必须继续保活并报告，不能提前 drop library/map/listener/claim。UI 必须显示"仍未退出"，不得显示为"已取消/已释放"。
- **类别**：操作安全
- **违反后果**：界面显示已关闭而实际代码仍在执行，用户重开新实例造成双写。
- **原文引用**：`取消/超时不等于 native、内核或远端调用已退出`

### R-055
- **来源**：docs/runtime-composition.md:127；docs/models/extensions/design.md:127
- **约束**：`quarantined` / `needs_recovery` 的默认动作**不是"重试"**：不得自动恢复 admission，不得重跑"未知是否已执行"的 init/deinit，必须保留所有可达代码与状态。恢复旧引用本身不等于恢复旧执行路径。
- **类别**：操作安全
- **违反后果**：提供"重试=清理"按钮，对未知部分初始化状态盲调 deinit，造成不可恢复破坏。
- **原文引用**：`不自动恢复 admission、不重跑未知是否已执行的 init/deinit`

### R-056
- **来源**：docs/runtime-composition.md:36；docs/coverage-adjudication.md:841
- **约束**：计划必须列出**不可逆点**（schema/远端写入/内核替换/业务副作用）并在 UI 上显式标注；建快照首版、拆分改变分母等不可逆动作，操作前必须说明"后续版本都以它为 previous"。
- **类别**：操作安全
- **违反后果**：把改变分母的不可逆动作当普通编辑，回退需要新的变更记录；用户在不知道不可逆的情况下确认。
- **原文引用**：`**不可逆点**：v1 一经作为起点被审查，后续版本都以它为 previous`

### R-057
- **来源**：docs/requirements.md:61；docs/capability-matrix.md:170；docs/coverage-adjudication.md:935
- **约束**：把某项可观察能力移出覆盖目标（缩项）**必须写理由并取得用户确认**；未确认的缩减一律按**覆盖缺口**处理，不转名为"参考不支持/不需要/尚未核查"。理由必须落在可观察事实上，不能只写"用不到/没人用"。
- **类别**：操作安全
- **违反后果**：UI 把"还没查"或"参考没有"显示成豁免，静默缩小承诺范围——这是本文档体系里最被反复强调的一条禁止。
- **原文引用**：`未确认的缩减视为覆盖缺口，不转名为"参考不支持"`

### R-058
- **来源**：docs/coverage-adjudication.md:474-505；docs/ui/scope-inventory.md:417
- **约束**：`TransitionDecision`（授权一次版本推进）**不是布尔，也不是全局许可**：它绑定三方摘要（previous/current/derived_diff）与**精确变更集合**（七个集合逐个相等，多一项少一项都不算），且只能在本次输入内唯一。UI 不得出现"已授权/已批准"这类可泛化重放的字段。
- **类别**：操作安全
- **违反后果**：未绑定的 `granted=True` 可顶替任意一次决定：作者改完条目、重算摘要、沿用上次决定单，报告就显示"已决定"。
- **原文引用**：`决定不是布尔，而是**带范围与版本的承诺**`

### R-059
- **来源**：docs/coverage-adjudication.md:26,616；docs/scope-inventory 引文见 docs/ui/scope-inventory.md:423
- **约束**：UI **不得出现** `released` / `granted` 字段、发布按钮、单一"授予覆盖"操作，也不得有同义命名（"通过""批准覆盖""发布就绪""覆盖率达标"）。
- **类别**：操作安全
- **违反后果**：只要名字是"授予"，它就会被当成覆盖正确性证明；这与"四节报告不合成一个布尔"是同一条约束的两面。
- **原文引用**：`没有 released，没有 granted。`

### R-060
- **来源**：docs/design.md:112；docs/models/tls/design.md:54,64；docs/acceptance.md:137
- **约束**：**未知/未配置 CA 信任不得触发试探**：不得先向所有设备出示本地签发证书以探测信任，不得对既有端到端流量做信任探测。对被透明捕获的应用流，未知关系只能选 `Relay`，UI 须表达"未出证、未解密"，且**没有"立即探测"动作**。
- **类别**：操作安全
- **违反后果**：产品行为变成对客户端做信任探测，破坏端到端机密性并误导用户；或被读成"已检测到客户端信任"。
- **原文引用**：`不得先向所有设备出示本地签发证书以探测信任`

### R-061
- **来源**：docs/runtime-composition.md:9；docs/requirements.md:132
- **约束**：发现 foreign writer 或资源冲突时不得自动启动外部 daemon 作为 fallback，也不得擅停擅删外部对象；**默认 ownership 不等于默认开启所有可选 leaf**（DNSSEC、EDNS 改写、TLS 终结、offload 等仍遵守各自 default-off/安全条件），provider 可用性本身也不激活能力。
- **类别**：操作安全
- **违反后果**：UI 把"默认由 loimi 接管"渲染成"这些能力已开着"，用户在不知情下启用了解密/改写等敏感能力。
- **原文引用**：`默认 ownership 不等于默认启用`

### R-062
- **来源**：docs/models/protocols/design.md:143,145
- **约束**：主动握手、改写输出、输入损失后进入 `EffectsCommitted`，UI **不能提供"切回透明 relay"或"撤销介入"**；已转发部分不补发、上游路线不重选。
- **类别**：操作安全
- **违反后果**：给出"退回原始转发"选项导致重复发送或协议状态错乱；已泄露/已改写的字节无法撤销。
- **原文引用**：`不能自动切回透明 relay…不退回"从未介入"`

### R-063
- **来源**：docs/design.md:201；docs/models/diagnostics/design.md:49,97
- **约束**：**离线回放是默认，在线重放是另一个明确操作**：回放默认接入受控 transport/clock/store 替身，不向真实源站发送、不提交业务写入；缺关键前态时报 `unsupported/partial` 并给可支持入口，**不得静默改成在线重发**。同时必须标注这是 fixture 合作合同**不是 sandbox 保证**。
- **类别**：操作安全
- **违反后果**：UI 提供"在线回放"快捷入口，导致真实付款/DDNS/容器操作等副作用；或把"回放成功"当"业务执行成功"。
- **原文引用**：`缺关键前态明确unsupported或partial，而非静默改成在线重发`

### R-064
- **来源**：docs/models/applications/design.md:140
- **约束**：独占迁移必须显示前置条件"已停止该应用**全部写入者**（含自动化、其他 consumer、外部 writer）"；复制准备成功不得显示为获得双写权；不可逆迁移发布失败必须显示"暂停"并按应用恢复合同处理，**不因 HTTP drain 完成就启动独占**。
- **类别**：操作安全
- **违反后果**：HTTP 排空即启动迁移，后台查询/外部 writer 仍在写，数据损坏且不可逆。
- **原文引用**：`不因HTTP drain完成就启动独占；全部writer确认后方可迁移`

### R-065
- **来源**：docs/models/resources/design.md:77,87
- **约束**：claim 冲突报告必须列出**实际 overlap、两方 owner/来源、当前/请求权利及可选解法**，禁止"后写者覆盖"；`bind` 成功或"看起来只有一个 socket"**不构成角色独占证据**；claim 不使用 TTL 自动接管。
- **类别**：操作安全
- **违反后果**：UI 只显示"冲突"两字或给"强制覆盖"按钮，用户静默择一，DHCP 场景产生 NAK+ACK 类矛盾。
- **原文引用**：`冲突报告须列实际 overlap、两方 owner/来源`

### R-066
- **来源**：docs/models/network/design.md:310；docs/acceptance.md:182
- **约束**：同一接口同时配置地址服务角色与 relay 角色时，UI 必须显示精确 `Conflict`（两侧角色、接口存在期、地址族、来源配置行），并显示**未安装 listener、未发任何 OFFER**；仅"日志无报错"不足以判定无冲突，`man page` 措辞也不足以作为依据。
- **类别**：操作安全
- **违反后果**：参考实现把歧义推给客户端（客户端收到两个 OFFER 后自选），UI 若不报冲突，用户会以为服务已按预期配置。
- **原文引用**：`prepare 阶段返回精确 Conflict…不安装 listener、不发任何 OFFER`

### R-067
- **来源**：docs/acceptance.md:164；docs/models/network/design.md:310；docs/capability-matrix.md:41
- **约束**：`--dhcp-proxy` 会改写 server-id（实测），因此**"用 server-id 区分谁应答"这个判据在 proxy 场景失效**：应答归属必须用来源地址/端口展示，不能只显示 server-id。
- **类别**：操作安全
- **违反后果**：用户按 server-id 判断应答来源，得到错误归属，冲突诊断失效。
- **原文引用**：`一旦 server-id 被覆盖，「用 server-id 区分谁应答」这个判据在 proxy 场景下失效`

### R-068
- **来源**：docs/models/network/design.md:112；docs/acceptance.md:163,174
- **约束**：PYE 相关两个"配了但没生效"的状态必须显式告警：①`enable_pxe` 只由 `pxe-prompt`/`pxe-service` 置位，`--dhcp-option-pxe` **不置位**——"配了 PxeOnly 选项却没有 PXE 角色"必须是配置错误或状态视图显式告警，不得静默降级；②`PxeMenu` 项**必须显式编号**，未指定即配置错误（不照搬自动编号从 32768 起、插一条全变的坑）。
- **类别**：操作安全
- **违反后果**：用户认为 PXE 已配置，实际 4011 listener 从未创建；或插入一条菜单项后所有编号漂移，客户端拿到错启动项。
- **原文引用**：`「配了 PxeOnly 选项但 PXE 角色未启用」是配置错误或状态视图显式告警，不得静默降级`

### R-069
- **来源**：docs/acceptance.md:176；docs/models/network/design.md:115
- **约束**：非法 option 与服务端保留 option 必须在**配置期显式拒绝**，不能照搬"配置接受但运行期静默跳过"：55/57 及 0/255 属 RFC 明文禁止或控制标记；58/59/81 由服务器合成；52 若统一禁配是 loimi 设计选择（须标注是选择而非条款）；字节不合规的 option 值（含 v6 61/62）在配置期失败；`raw` 逃生口必须显式声明。一次校验须列出**全部**将被拒的条目，不是遇到第一条就停，并配迁移诊断。
- **类别**：操作安全
- **违反后果**："配置 OK 但报文里没有"的静默路径让用户永远查不出问题；现存依赖"写了被忽略"的配置会从静默通过变成拒绝启动，没有迁移诊断就是事故。
- **原文引用**：`不存在「配置 OK 但报文里没有」的静默路径`

### R-070
- **来源**：docs/models/tls/design.md:220-221；docs/acceptance.md:132
- **约束**：导入配置时**不得静默改变安全语义**：`skip_cert_verify=true` 必须保留并显示迁移警告（不默改、不新增审批角色）；ACME `challenge=HTTP` 导入不得暗改 DNS-01，须保留**可解释的 `unsupported`**；`key_type` 必须读回产物验证后才显示 effective。
- **类别**：操作安全
- **违反后果**：导入静默关闭或放开证书验证；或把 schema 选项显示为已生效的签发参数。
- **原文引用**：`导入的显式跳过值保留并显示迁移警告，不默改`

### R-071
- **来源**：docs/models/http/design.md:112；docs/acceptance.md:285
- **约束**：**不得对非幂等请求提供"自动重试"开关**。重试必须是新建 Attempt 且同时满足：可重放 head/body、预算、动作仍合法、目的/出口约束复核、协议未处理证据或应用明确允许的幂等语义。不能把 header 叫作 `idempotency-key` 就假定源站支持。
- **类别**：操作安全
- **违反后果**：对 POST 类请求自动重试造成重复扣费/重复下单，且无重放源证据。
- **原文引用**：`普通 proxy 不自动重试非幂等请求`

### R-072
- **来源**：docs/models/management/design.md:101,138
- **约束**：幂等 key 绑定**完整语义输入**：同 key 同输入返回同一 operation（不是"又一次变更"），同 key 异输入/异目标**冲突**；不同调用者不能借相同 key 读到对方结果。
- **类别**：操作安全
- **违反后果**：用户重复提交被当成两次变更，产生两条账本与两次副作用；或跨调用者串读。
- **原文引用**：`同 key 同输入返回原 receipt，不能重新 apply；异输入冲突`

### R-073

> **v0.7.0 修订（2026-12-17）**：本条⑤“恢复命令只能在服务器本地执行”已过时——loimi 通常无头运行，管理员在主机之外操作，恢复同时有本地 `loimi admin` 与经 TLS + Bearer 的远程 admin 路径（`--remote`）。其余约束保持有效。证据与验收见 [bootstrap.md](./bootstrap.md) §6 与 [v0.7.0 验收](../product/v0.7.0-acceptance.md) §5。
- **来源**：docs/ui/bootstrap.md:11,14,21,52,90,100,115,121-125,136
- **约束**：首次引导（bootstrap）是一组与常规操作不同的硬约束：① 判定条件只有 `token 有效 ⟺ token 匹配 且 系统中不存在任何用户`，**无消耗标记、无一次性语义**，token 无期限、不限次数、进程重启仍有效；② 文件只存 `sha256(token)`（0o600），明文只在启动日志出现一次；③ 完成后的**终点是登录页**（强制用新凭据登录一次），不是控制台首页；④ 引导页**不可跳过**、无"稍后设置"、禁止默认凭据与开放地址；⑤ 恢复命令只能在服务器本地执行，**UI 不能是唯一入口**；⑥ 任何"链接无效"页面都必须同时显示该去服务器执行哪条命令；⑦ 成功后清 URL、不发 Referer、有用户后 `/bootstrap` 返回 404、HTTP 下显示"连接未加密"；⑧ 单管理员，**无用户管理页**。
- **类别**：操作安全
- **违反后果**：引入"一次性/过期 token"会带来不需要的状态机并可能在首次填错时锁死；直接跳控制台会留下"设置成功却登录不了"的孤立状态；UI 成为唯一入口即重演控制面自锁。
- **原文引用**：`token 有效  ⟺  (token 匹配) 且 (系统中不存在任何用户)`

### R-074
- **来源**：docs/models/protocols/design.md:51,53；docs/models/applications/design.md:132
- **约束**：`CarrierError` 至少分 `WouldBlock/ReadEof/Reset/WriteZero/TruncatedPayload/MissingMetadata/TooLarge/Cancelled/OutcomeUnknown`，且保留 `NotAccepted / Accepted / Unknown` 三值；unknown **不得**重发成"无副作用重试"；`NotAccepted` 与 `Accepted` 不得共用"失败"。
- **类别**：操作安全
- **违反后果**：UI 把所有错误归并为"重试"，对可能已被接受的请求重复发送。
- **原文引用**：`不把 unknown 重新发送成一次"无副作用重试"`

### R-075
- **来源**：docs/models/protocols/design.md:87,202
- **约束**：取消必须显示 `StopAdmission → CancelRequested → AwaitExit → Finished` 四段；晚到完成只补足真实进度，**不重入业务、不双 release**；原 callback 未退出前必须显示"未退出"，超时不提供抢占。
- **类别**：操作安全
- **违反后果**：UI 显示"已取消"后实际仍在处理，用户重开新实例导致双写。
- **原文引用**：`晚完成不重入业务，重复通知不双release`

---

## 三、信息层次约束

> 这一节回答"同一份信息必须分成几层、每层显示什么、哪些证据必须可追"。

### R-076
- **来源**：docs/runtime-composition.md:46-48；docs/ui/declarative-model.md:138；docs/ui/scope-inventory.md:163
- **约束**：`operation` 必须是**独立一级对象**：在首个副作用前建立的独立账本，有独立 URL、独立保留期、独立查询入口，**不能做成某一行下面的日志**。理由：它不能被客户端超时或 404 推断"未执行"，且它不是 spec 的派生物。
- **类别**：信息层次
- **违反后果**：账本降级成行内日志后，行被删除/过滤即丢失执行证据；用户无法按 key 复查不可逆副作用、未知与恢复项。
- **原文引用**：`operation 必须是**独立一级对象**，有独立 URL、独立保留期、独立查询入口`

### R-077
- **来源**：docs/runtime-composition.md:42-48；docs/models/management/design.md:87
- **约束**：`Receipt` 必须分记：`accepted / persisted / effective / applied / actual` 五段各自结果、各步骤旧/期望/观察 revision、资源身份与外部作用域、阶段枚举（含 `unknown`/`needs_recovery`）、已发送内容或不可撤销副作用、warning、恢复动作及查询覆盖期。**终态不是唯一一个 success bool**。
- **类别**：信息层次
- **违反后果**：UI 只显示"完成/失败"，恢复事项与保留策略不可见；保存成功被读成计划已发布，owner 确认 applied 被读成资源已一致。
- **原文引用**：`终态不是唯一一个success bool`

### R-078
- **来源**：docs/runtime-composition.md:56；docs/models/management/design.md:84
- **约束**：配置来源必须按显式四层呈现：内置默认 → 产品/已安装 bundle → 本地基础配置 → 用户显式排序 overlay；每层携带来源 ID、revision 和内容摘要，`inspect` 必须能解释**每个有效值来自哪里**。删除 overlay 一项后**重新显示下层值**，而不是删除能力或业务数据。
- **类别**：信息层次
- **违反后果**：UI 的隐式最高层导致重启丢配置；删除一项连带删能力/业务数据；用户无法追溯有效值来源。
- **原文引用**：`inspect 能解释每个有效值来自哪里`

### R-079
- **来源**：docs/runtime-composition.md:52；docs/models/management/design.md:84
- **约束**：配置记录必须区分 `source_kind / source_revision / explicit_values / resolved_values / resolution_origin`，并把**显式 `false/0`、继承、masked secret、读取失败**分别表达。masked secret 只保留引用，**不得显示或写回真实值**。
- **类别**：信息层次
- **违反后果**：把"显式 false"与"继承默认"、"读取失败"与"空值"混在一起；回写 masked 文本会把占位符当真实密钥保存。
- **原文引用**：`UI不能将masked值保存回去当真实凭证`

### R-080
- **来源**：docs/models/tls/design.md:45-56；docs/models/tls/design.md:6.1 表；docs/models/resources/design.md:47
- **约束**：证书相关的三个对象必须分三处显示：`IssuanceOperation`（申请/challenge/验证/签发/读回/完成/失败/取消）、`CertificateMaterial`（candidate/validated/active-for-purpose/retiring/revoked-expired，含 leaf/chain、匹配 key、用途、身份集合、有效期、私钥 handle）、`ResolverSnapshot`（listener 的 host→key 快照）。资源三层同理：`ResourceLocator`（找位置）、`ResourceIdentity`（一次真实存在）、`ClaimId`（一份获准权利）**不可互相替代**。
- **类别**：信息层次
- **违反后果**：同名位置被当同一对象（对他人重建后的同名设备执行删除）；证书操作失败被读成材料失效。
- **原文引用**：`三者不可相互替代`

### R-081
- **来源**：docs/models/resources/design.md:52-58；docs/runtime-composition.md:37
- **约束**：资源身份必须精确到可冲突的粒度，**不能用数字或名称代替**：namespace、接口存在期（incarnation）、方向、hook/chain/protocol、handle/priority、map pin/schema、owner、generation。UI 显示"占用"时必须能展开到这些字段。
- **类别**：信息层次
- **违反后果**：同名/同 priority/同数字被当成同一资源，对别人的对象执行删除或借用。
- **原文引用**：`资源 claim 的精确身份（namespace、接口存在期、方向、hook/chain/protocol、handle/priority、map pin/schema、owner、generation），而非仅数字或名称`

### R-082
- **来源**：docs/runtime-composition.md:21；docs/ui/information-architecture.md:127-134
- **约束**：能力描述（descriptor）必须包含且在 UI 可见：schema、稳定能力 ID/作用域、支持的 method/动作/模式、依赖与**反向依赖**、资源 claim、四模式热切换路径、可查询期限、可取消阶段、所需外部 daemon/数据源/内核 hook/DNS/provider；module descriptor 另列其拥有的 capability。
- **类别**：信息层次
- **违反后果**：缺反向依赖就无法判断"停掉它会影响谁"；缺热切换路径就无法判断"在途工作怎么处理"；用户只能看到一枚开关。
- **原文引用**：`返回目标类型、稳定 ID、owner/module、来源候选、schema 与支持的动作/模式、依赖及反向依赖、资源 claim`

### R-083
- **来源**：docs/design.md:106；docs/ui/scope-inventory.md:412
- **约束**：三种"顺序"是不同结构，**不得互相推断**：数据交接链（运行时数据流）、激活依赖图（启停依赖）、配置书写顺序（列表顺序）。UI 不得按配置行顺序渲染依赖，也不得把数据流当作强制加载链；列表书写顺序不代替依赖图。
- **类别**：信息层次
- **违反后果**：按列表顺序渲染依赖会导致错误停用顺序，以及"看起来能停其实不能停"的误导。
- **原文引用**：`数据交接不是强制加载链，配置行顺序也不是依赖顺序`

### R-084
- **来源**：docs/models/diagnostics/design.md:53-69；docs/design.md:199
- **约束**：诊断记录必须分层显示：**观察点**（hook/namespace/接口实际身份、协议处理阶段、方向与腿、pre/post NAT、pre/post transform）、**表示层**（packet 及实际观察层 / reassembled stream / datagram / TLS plaintext / decoded protocol / 插件具名事件）、**时间**（原始值＋单位＋clock identity＋producer/boot 存在期＋wall-time 映射及不确定度）、**完整性**（selected/observed/retained 范围、sampling、截断、每阶段 drop 单位、gap 区间/unknown 范围、停止原因）。不得把高层表示当原始抓包。
- **类别**：信息层次
- **违反后果**：把"解密后的正文"显示成"线上原包"，精确 wire 重放结论不可复现；不同时钟数字被排成一个时间轴，产生负持续时间。
- **原文引用**：`不能默认一条skb/一次recv就是wire上的一包`

### R-085
- **来源**：docs/models/diagnostics/design.md:64,105；docs/design.md:199；docs/acceptance.md:288
- **约束**：**录制 ≠ 完整重放**：必须显示预算、截断、丢失、gap 与"不完整收尾"；不得把部分捕获显示为可完整重放；`off` 是"未观察，不是观测到 0"；`unknown 不是 0，未选择不是丢失`。
- **类别**：信息层次
- **违反后果**：用户按"完整证据"复现得出错误结论；空图/0 值被解释为"没有流量/没有错误"。
- **原文引用**：`不得把不完整录制标为可精确复现`

### R-086
- **来源**：docs/models/diagnostics/design.md:117；docs/design.md:199
- **约束**：**计数不是业务账目**：每个计数必须声明观察点、单位、方向、重置/累计范围、重复计数可能性和覆盖；`packet / link / payload / application-token` **不可直接相加为同质总量**；不同 hook 看见同一包不能按 row 数算多次业务。
- **类别**：信息层次
- **违反后果**：UI 显示"总用量 = kernel link bytes + userspace payload"，用户当账单依据；观测开销被隐藏。
- **原文引用**：`packet/link/payload/application-token不可直接相加为同质总量`

### R-087
- **来源**：docs/coverage-adjudication.md:197-204,579
- **约束**：覆盖裁决报告固定四节并分别呈现：`CorpusReport`（快照事实＋派生变更＋义务）、`Scope`（分母/已缩项/open 条目/open 路径）、`Evidence`（逐条目四态 `unverified/source_only/wire_observed/conflicted`）、`Composition`（必需路径/已提交/open/缺要素）。四节**互不推导**，且义务**不聚合为单一布尔**。
- **类别**：信息层次
- **违反后果**：四类结论被合并后，"组合闭合但 scope 未闭合"这类真实形态无法表达；任一合成必然丢弃四项之一。
- **原文引用**：`四节**互不推导**：组合闭合不推出 scope 闭合`

### R-088
- **来源**：docs/coverage-adjudication.md:165,356,579;docs/ui/scope-inventory.md:417
- **约束**：每条义务必须是可定位的 `(code, subject)` 对：只显示条数、不显示 subject 的清单不合格；义务行必须能点击定位到条目/路径/版本。义务 code 是闭合枚举，每个 code 只归一节（两两不交），表外 code 视为缺陷并显式报错。
- **类别**：信息层次
- **违反后果**：报告只能计数不能定位，评审无法逐条反驳或补齐；同一缺口被数两次或漏报。
- **原文引用**：`每个义务带 (code, subject)，否则报告只能计数、不能定位`

### R-089
- **来源**：docs/coverage-adjudication.md:443-451,556；docs/model-map.md:81-116
- **约束**：组合路径必须逐要素显示**五要素**：生产者、消费者、交付的含义、失败如何传播、可观察结果如何合并；缺一项即该路径不闭合（`COMBINATION_PATH_INCOMPLETE`）。路径"已提交"不得用布尔表达。
- **类别**：信息层次
- **违反后果**：只写生产者与消费者的路径读起来像架构图，缺失败传播时无法验收。
- **原文引用**：`缺一项即该路径不闭合`

### R-090
- **来源**：docs/coverage-adjudication.md:646-657；docs/acceptance.md:160
- **约束**：**观察面固定四类**且必须分列：线缆字节 / 服务端状态 / 配置期拒绝 / 报告字段。同一条"支持"在四个观察面上是**四个不同命题**，不得跨观察面合并成一个"已覆盖"标记。
- **类别**：信息层次
- **违反后果**："服务端日志写了 sent"被显示成"客户端收到了正确字节"——TFTP 实测已证明日志归属正确而内容错误。
- **原文引用**：`同一条"支持"在四种观察面上是四个不同命题`

### R-091
- **来源**：docs/coverage-adjudication.md:259-270,352-364
- **约束**：行为兑现记录必须展示全部必填字段：`requirement_key`、`behavior_key`、`mode`、`scenario`、`intent`（空串等于缺失）、`category` 或 `unchanged`（二选一）、`observable_surface`、`expected_result`、`evidence`；`compat_binding` 当且仅当行为键为 `compat_mode_default_off`。字段缺失时显示缺失并保持条目 open，**不得用默认值悄悄补齐**，也不得提供"降为意图"这类降级操作。
- **类别**：信息层次
- **违反后果**：缺任一字段的"记录"在界面上读起来像一条完整证据，无法被反驳；缺失即 open 的规则被默认值旁路。
- **原文引用**：`不得**用默认值悄悄补齐`

### R-092
- **来源**：docs/models/management/design.md:86
- **约束**：三种标识必须分列显示、可关联但**不可互相替代**：`installation_id / operation_owner / opaque_operation_id`（记录身份）、`request_id`（一次传输请求）、幂等 key（某个作用域中的重复意图）。
- **类别**：信息层次
- **违反后果**：用 `request_id` 查操作、或把幂等 key 当操作 ID，导致查错对象/误判重放。
- **原文引用**：`可关联，不能代用`

### R-093
- **来源**：docs/models/management/design.md:76,85
- **约束**：计划详情必须分别返回并显示"**语法有效**"与"**领域可执行**"；摘要覆盖会改变含义的输入与前置 revision，**不是 hash 一段展示文本**；秘密引用须绑定不透明版本/受保护指纹并纳入 CAS 与授权，plan 后轮换必须重新 plan，而 `inspect` 仍只显示 masked 引用。
- **类别**：信息层次
- **违反后果**：安全校验通过被读成可以执行；展示文本不变被当成计划仍有效。
- **原文引用**：`"syntax有效"与"领域可执行"分别返回`

### R-094
- **来源**：docs/models/http/design.md:78,80,144
- **约束**：每个 handler 的**表示观察点**必须可显示（transfer-decoded / content-coded / content-decoded，以及在前序变换之前还是之后）；不支持的编码须"明确不可用"，未获合同的组合报 `transform-incompatible`；配置里存在但未被消费的字段（如 `health_check`）**不得显示为已生效**，须标未实现/待核查且不删除能力。
- **类别**：信息层次
- **违反后果**：用户看到"内容已处理"，实际 handler 从未收到明文；配置了健康检查以为已生效，实际仍按轮询哈希分发。
- **原文引用**：`不支持的编码明确不可用，不能按空正文调用依赖明文的业务`

### R-095
- **来源**：docs/models/applications/design.md:33；docs/models/applications/GLOSSARY.md:19-25
- **约束**：应用侧路由决定必须显示六个具名结果之一：`selected / no-app-match / credential-unavailable / expired-or-revoked / malformed / store-unavailable`，并明确它**不是网络允许的最终证明**；"凭证已取得"不得显示为"认证通过"，"已配置映射"不得显示为"源站认证"。
- **类别**：信息层次
- **违反后果**：把"应用没匹配上"显示为"网络拒绝"或"认证失败"，用户改错层；把声明式输入展示成已认证身份。
- **原文引用**：`key 可用于该应用允许的路由提示，但不是自动认证通过`

### R-096
- **来源**：docs/models/egress/design.md:19
- **约束**：出口选择结果必须显示：选中节点、所用 policy/override revision、请求 family、准入 family、准入健康域、选择原因，以及**未满足的软偏好**；显式 pin 与自动策略必须视觉可分。
- **类别**：信息层次
- **违反后果**：用户看到"已选 A"，不知道是手工 pin 还是自动策略、用了哪个健康域、忽略了什么偏好。
- **原文引用**：`必须返回…所用 policy/override revision、请求 family、准入 family、准入健康域、选择原因以及未满足的软偏好`

### R-097
- **来源**：docs/models/dns/design.md:143-145
- **约束**：解析结果必须能表达 `Answer / Rejected / Failure`，Answer 再分 `Positive/NXDOMAIN/NODATA/Referral/Local/PolicyEmpty`，并附 matched rule、actual upstream、transport attempts、cache fresh/stale、剩余有效性；`ResolutionFailure` 必须按 9 个具名原因显示（InvalidQuery、UnknownView、BootstrapUnavailable、UpstreamTimeout、ProtocolFailure、ResponseMismatch、RequeryLimit、BudgetExceeded、Canceled）。
- **类别**：信息层次
- **违反后果**：点一条解析记录只能看到"有结果/无结果"，看不到命中规则与实际上游；笼统"解析失败"无法区分 bootstrap 环与上游超时。
- **原文引用**：`Answer / Rejected / Failure；Answer 再分 Positive/NXDOMAIN/NODATA/Referral/Local/PolicyEmpty`

### R-098
- **来源**：docs/models/dns/design.md:171
- **约束**：每条有效规则决定必须可追到 `view/rule id + revision、intent/reason、config source、matched name/type、effective action、baseline difference`，并说明启停与有效期；**理由缺失时标 `unknown`，不得把推测动机写成理由**。
- **类别**：信息层次
- **违反后果**：无法解释"为什么这条查询被这样回答"，也无法区分用户编辑与导入配置。
- **原文引用**：`每条有效决定附 view/rule id + revision、intent/reason、config source、matched name/type、effective action、baseline difference`

### R-099
- **来源**：docs/models/assistance/design.md:22,34,86-94
- **约束**：协作任务的 `phase`（`active/waiting_for_approval/waiting_for_evidence/takeover/closing/closed`）**只作导航**，结果必须另分轴：回答覆盖与 unknown、各操作 `accepted/persisted/applied/compensated/needs_recovery`、录制 coverage/水位/封口、制作物各层状态、残留副作用与恢复项。`closed` 不掩盖部分失败，`Agent run returned` 也不等于验证通过。
- **类别**：信息层次
- **违反后果**：任务"closed"被读成全部成功，实际仍有 needs_recovery 与未验证项。
- **原文引用**：`"协作任务 closed"不掩盖部分失败`

### R-100
- **来源**：docs/models/assistance/design.md:23,199；docs/acceptance.md:299
- **约束**：源码草稿、构建、签名、native prepare/publish、consumer 启用、业务激活是**不同阶段**，必须分报；任一层不得代称全部完成；应用工坊只交源码/fixture/构建与包候选，生产签名、native 生命周期、协议 consumer 和业务激活分别验收。
- **类别**：信息层次
- **违反后果**：一个"应用制作成功"标签掩盖未签名/未发布/未启用。
- **原文引用**：`不合并为"应用制作成功"`

### R-101
- **来源**：docs/models/assistance/design.md:168,171,172
- **约束**：流量/日志/网页/源码/模型文本都是**带来源的数据**，不得用它们填充 approver、grant、plan digest、目标权限或验证结论；确认界面必须展示 owner 生成的语义差异，**不得用 Agent 摘要代替**，也不得自动展开 active 内容或抓取其中 URL。
- **类别**：信息层次
- **违反后果**：录制内容里的"审批通过"被 UI 当批准来源；Agent 摘要替代真实 diff，用户批准了没看过的东西。
- **原文引用**：`不能直接填写 approver、grant、plan digest、目标权限或验证结论`

### R-102
- **来源**：docs/models/assistance/design.md:162-166
- **约束**：必须显示敏感分级 S0–S3；含 S1–S3 的 tool/resource 响应**本身就是一次向该 host 的交付**，授权必须绑定接收 host、用途、字段/范围、保留与是否允许再导出；未获授权响应不得含 S2/S3 字节；后续外发未验证时只能报"已交付，后续未由 loimi 验证"。
- **类别**：信息层次
- **违反后果**：UI 声称"已阻断外发"而实际数据已离开控制点。
- **原文引用**：`未获相应授权时，响应不得含 S2/S3 字节`

### R-103
- **来源**：docs/ui/information-architecture.md:82-86,127-134；docs/ui/declarative-model.md:105
- **约束**：信息分层固定：列表里**一个状态单元格**（正常态不抢眼，异常态才标记），详情面板展开完整五视图、revision、依赖、evidence；`operation` 用时间线可追溯每一步；提交后**就地显示阶段推进，不要求用户手动刷新**；危险操作前先给计划评审并标不可逆点。默认收敛（结论 + 一个行动），完整证据收在详情。
- **类别**：信息层次
- **违反后果**：把五视图平铺进列表行会让表格不可扫读（上一轮 `FiveViewStrip` 的教训）；收敛到只有一个结论而无处追证据则无法排查。
- **原文引用**：`默认收敛（结论 + 一个行动），完整证据收在详情里`

### R-104
- **来源**：docs/design-evolution.md:131；docs/models/dns/design.md:159；docs/protocol-processing.md:63
- **约束**：交付类结论必须拆成三层并分别显示：**拟回复 / 本地发送成功 / 客户端实收**。UDP send 成功不证明客户端实收，实收状态必须保持 `unknown`；不得预写 `Delivered`。
- **类别**：信息层次
- **违反后果**：用一个"已交付"状态掩盖客户端实收缺失，排障与验收同时失真。
- **原文引用**：`解析后拟回复、本地发送成功和客户端实收必须分开`

### R-105
- **来源**：docs/requirements.md:78；docs/design.md:14
- **约束**：**正常服务、管理员策略效果、参考兼容差异**三者必须分别记录与展示：策略回答不能冒充源数据事实，也不能计为相应正常服务的规范验收通过；配置开关不使规范冲突自动消失。
- **类别**：信息层次
- **违反后果**：把"策略空答"显示成"权威 NODATA"，把兼容开关打开显示成"已符合规范"。
- **原文引用**：`偏离正常解析的策略回答不能冒充源数据事实，也不能计为相应正常服务的规范验收通过`

### R-106
- **来源**：docs/models/management/design.md:109；docs/acceptance.md:109
- **约束**：导出/备份 manifest 必须列产品版本、每 owner schema/revision、包含/排除对象、秘密材料是否完整及**一致性级别**；不能取跨 owner 一致快照时，必须标"revision 集合/区间快照"，**不得宣称"一时刻全机备份"**；导入 receipt 必须明确 `persisted_for_boot` 且当前 active revision 不变。
- **类别**：信息层次
- **违反后果**：把区间快照当原子备份恢复，恢复后跨 owner 状态自相矛盾。
- **原文引用**：`不能宣称"一时刻全机备份"`

### R-107
- **来源**：docs/design-evolution.md:217；docs/ui/scope-inventory.md:413；docs/requirements.md:135
- **约束**：变更的四段必须**分栏**呈现：`意图`（desired＋来源 revision）、`有效配置`（effective）、`已应用计划`（applied）、`实际效果`（actual）。已持久化但未停用、在途未排空、资源未退休、结果 unknown 或 needs_recovery，**一律不得显示为统一"成功"**。
- **类别**：信息层次
- **违反后果**：一个绿色"成功"徽标掩盖中间态与 unknown，用户误以为变更已完全落地。
- **原文引用**：`已持久化但尚未停用、在途尚未排空、资源尚未退休、结果 unknown 或 needs_recovery 均不得显示为统一成功`

### R-108
- **来源**：docs/models/management/design.md:133-136
- **约束**：以下状态必须分别可见且都有出路：`failed + compensated`（列最终保存/运行 revision）、`needs_recovery`（保留已知效果与 owner 恢复项）、`cancel_requested / deadline_exceeded`（执行结果可仍 running/unknown）、`unknown / record_expired`（列可查询覆盖）。不覆写成总失败，不冻结无关模型。
- **类别**：信息层次
- **违反后果**：部分成功被显示为全失败，用户重放已补偿步骤；或冻结无关模型阻断其他运维。
- **原文引用**：`不覆写成总失败；仅串行化受影响目标，不冻结无关模型`

---

## 四、一致性与唯一性约束

> 这一节回答"同一个东西只能有一种叫法、一个出处、一条写路径"。这类约束最容易被"每页各自设计"破坏，而且破坏后无法靠单个页面修正。

### R-109
- **来源**：docs/model-map.md:13-22
- **约束**：UI **不得从一个模型的状态推导另一个模型的结论**：同 IP 不一定同设备；设备不等于 TLS 客户端或账号；DNS 答案不证明应用访问/账号/CA 信任；端口不证明协议或身份；资源唯一写入权不等于领域数据全局所有权；扩展运行时不认识 HTTP/CA/业务；智能协作不拥有领域规则。
- **类别**：一致性
- **违反后果**：UI 用一张"实体"页合并设备/客户端/账号/会话，展示出文档明确禁止的推导关系，用户会按虚假关联处置。
- **原文引用**：`同 IP 不一定同设备；设备不等于 TLS 客户端或账号`；`端口不证明协议或身份`

### R-110
- **来源**：GLOSSARY-MAP.md:56
- **约束**：单独出现的 `client / session / policy / scope / generation / trust / identity` **不是跨模型公共类型**；任何 UI 标签、筛选器、搜索框使用这些词时必须注明所属模型。
- **类别**：一致性
- **违反后果**：做全局"session/trust"搜索或统一筛选，会把不同模型的对象误并成一类，并诱导出跨模型的错误结论。
- **原文引用**：`单独出现的 client / session / policy / scope / generation / trust / identity 不作跨模型公共类型，必须注明所属模型`

### R-111
- **来源**：docs/ui/scope-inventory.md:146,149,151,253-276；docs/ui/information-architecture.md:146-151
- **约束**：两套视图（A 运维 / B 模型）**功能重叠**：同一批状态显示、同一套写路径。A 的每个操作在 B 都有等价入口，B 额外暴露 A 收敛掉的操作；**同一对象在两边的状态词必须一字不差**（同一数据源、同一词表、同一时间戳）；实施时须能回答"A 的这个按钮在 B 走哪条路径"，答不上来即 B 有缺口。
- **类别**：一致性
- **违反后果**：两侧对同一件事显示不同结论；A 独有的写路径意味着第二条写入通道，绕过同一账本。
- **原文引用**：`同一对象在两边的状态词必须一字不差`

### R-112
- **来源**：docs/ui/scope-inventory.md:233-238；docs/runtime-composition.md:17；docs/design.md:48
- **约束**：两套视图必须读**同一个管理 seam**（HTTP/CLI/UI/MCP adapter 穿过同一 `describe/plan/apply/inspect`），**不允许一侧自己拼接状态**；A 的"向导"只是预先填好 plan 的表单外壳，不产生第二条写路径。
- **类别**：一致性
- **违反后果**：一侧自己拼接状态会与 CLI/MCP 行为分叉，且无法用同一账本审计。
- **原文引用**：`两边读同一个 seam…HTTP/CLI/UI/MCP adapter 穿过同一管理 seam…不允许一侧自己拼接状态`

### R-113
- **来源**：docs/ui/data-contract.md:22-43
- **约束**：所有跨页实体必须有**唯一类型前缀**，同一前缀只表达一种东西（`L-/D-/P-/A-` 固定能力 ID、`loimi.*.vN` 运行组合能力 ID、`v-` DNS 解析视图、`node-` 出口节点、`grp-` 出口分组、`if-` 网络接口、`op-` operation、`xchg-` HTTP 交换、`sess-` 协议会话、`rec-` 录制、`mat-` 证书材料、`g-` 扩展运行代……）。`v-lan-default` **不得出现在非 DNS 视图语境**；`lan0:8443` 是 `if-lan0` 的监听，不是视图。
- **类别**：一致性
- **违反后果**：实测 `v-lan-default` 在 5 页有 4 种含义，前端无法从设计稿推导数据结构——这正是"无法指导实现"的根因。
- **原文引用**：`所有跨页实体使用固定前缀，**同一前缀只表达一种东西**`

### R-114
- **来源**：docs/ui/data-contract.md:47,58
- **约束**：每个实体类型有固定的**最小展示字段集**：任一页面出现该实体，至少显示**主键 + 状态**，详情页给全集。同一实体在另一页缺字段必须补齐（可更紧凑，但必须能显示），不能只在某一页有属性。
- **类别**：一致性
- **违反后果**：同一实体两页不可对照（实测 `node-hk-01` 在 A16 有协议/延迟/状态/revision，在 A17 只有矩阵格）。
- **原文引用**：`A16 有的字段（协议、延迟、revision），A17 的同一节点行**必须也能显示**——哪怕以更紧凑的形式`

### R-115
- **来源**：docs/ui/data-contract.md:60-82
- **约束**：状态词表唯一，全库只用一套、**不允许同义词**。12 个唯一词与禁止写法：`运行中`（禁：正常/已就绪/OK/active）、`已停用`（禁：关闭/inactive）、`降级`（禁：异常/warn/警告）、`需恢复`（禁：待修复/error）、`未知`（禁：不确定/`?`单词）、`未安装`（禁：缺失/missing）、`不支持`（禁：不可用/N/A）、`暂不可用`、`设计未实现`（禁：未实现/待实现/TODO）、`尚未核查`（禁：U/未验证/待核查）、`交接中`、`等待批准`。
- **类别**：一致性
- **违反后果**：实测出现 18 种状态写法；同义混用会让状态列无法筛选与计数，也让两套视图"状态词一字不差"无法满足。
- **原文引用**：`全库只用这一套。**不允许同义词**。`

### R-116
- **来源**：docs/ui/data-contract.md:107-109；docs/ui/data-contract.md:113
- **约束**：术语层分工：**能力 ID、字段名、状态值英文原样**（`desired` / `running` / `capability_id`），**界面标签中文**（`期望` / `运行中` / `能力 ID`）；**同一位置不得既写 `running` 又写 `运行中` 当两个词用**。页面标题统一格式 `中文 / English`。
- **类别**：一致性
- **违反后果**：中英混排（英文单位＋中文相对时间）让界面夹生；同一位置双语并列会被读成两个不同状态。
- **原文引用**：`不要在同一位置既写 running 又写 运行中 当两个词用`

### R-117
- **来源**：docs/ui/data-contract.md:135-137；docs/capability-matrix.md:27
- **约束**：必须建 `ID-REGISTRY` 页作为**单一可查阅源**（列出所有跨页实体及其字段全集），并有跨页校验脚本（同一实体属性值不一致即报错）。能力 ID 的唯一权威来源是 `capability-matrix.md`（62 个，一字不改），冲突时以矩阵为准。
- **类别**：一致性
- **违反后果**：没有单一可查阅源，一致性只能靠人肉核对；两个权威源会让 ID 与名称漂移（`spec-review` 已实测 16 处名称不一致）。
- **原文引用**：`它把"散落在数页之间的一致性"变成**单一可查阅源**`

### R-118
- **来源**：docs/documentation-audit.md:183,195；docs/ui/spec-review.md:11-18
- **约束**：能力 ID 等计数都是**各自时点的快照**，必须保留原值并标注统计时点，**不得改写为累计值、不得把不同时点的数字相加或回填**；引用时一律写明"某日复核 · 某数"。
- **类别**：一致性
- **违反后果**：UI 把不同快照相加成"当前总数"，制造虚假的覆盖进度（审计已记录 53/166 与 61 两处不同时点数值并存）。
- **原文引用**：`本节及§5–§9中的能力ID计数都是各自时点的快照…不表示今天的规模。`

### R-119
- **来源**：docs/capability-matrix.md:5；docs/ui/scope-inventory.md:7；docs/coverage-adjudication.md:13-19
- **约束**：仓库并存两套以上证据标记，**字母相同含义不同**，界面上出现任何证据徽标必须标注它属于哪套轴：矩阵 `S/I/D/U/N/W`（源码读/入口定位/文档声明/未闭合/本地不支持/报文实测）、研究文档 `F/D/U`（一手来源/设计影响/未验证）、覆盖裁定 `O/I/D`（观察/推断/设计决定）。不得共用一个图例或互相换算。
- **类别**：一致性
- **违反后果**：同一字母在不同面板含义不同，读者把"文档声明 D"读成"设计决定 D"，把"未验证 U"读成"不支持"。
- **原文引用**：`它们是不同轴，引用时必须写明用哪套`

### R-120
- **来源**：docs/adr/0002-rust-source-and-reference-reuse.md:7；docs/design.md:232
- **约束**：**UI 的自有程序源码同样必须使用 Rust**，不得直接复制 TypeScript 产品源码；参考项目的 C/Go 只能用于行为分析与差分验证。UI 功能不得因全 Rust 要求而删减。
- **类别**：一致性
- **违反后果**：以 TS/JS 直接实现 WebUI，违反全 Rust 源码约束，且无法声称与参考产物同源。
- **原文引用**：`此要求覆盖网络、各协议、应用插件、管理及 UI 的自有程序源码`

### R-121
- **来源**：docs/adr/0001-trusted-plugin-model.md:7,9；docs/design.md:15
- **约束**：UI **不得把"能力声明"渲染为安全隔离/沙箱保证**，也不得渲染为业务字段权限系统；签名信任只表示发布者被认可，不表示插件不会出错。核心调试录制是**独立设施**，不得与插件权限或业务记账混为一体。
- **类别**：一致性
- **违反后果**：以"已声明能力/已验证签名"塑造安全假象，用户误以为插件行为受限或录制受权限系统保护。
- **原文引用**：`不能把能力声明宣传为安全隔离`

### R-122
- **来源**：docs/requirements.md:110-114；docs/model-map.md:35-43
- **约束**：**"信赖网络"不是设备类型**：设备列表不得有 Trusted/Ordinary 分类；它是在讨论范围内接受指定 CA 的**客户端集合**，属于 TLS 信任讨论的逻辑视图；同设备不同应用可使用不同信任库；普通设备无需安装 CA 也能获得地址服务、DNS、路由、NAT、防火墙、透明代理与出口选择。
- **类别**：一致性
- **违反后果**：设备分类会误导用户以为需要给设备装 CA 或要拓扑分离；把"已装 CA"当设备属性会让"同设备不同应用"不可表达。
- **原文引用**：`网络设备模型无需持有 Trusted | Ordinary 类型`

### R-123
- **来源**：docs/models/tls/design.md:66-72；docs/requirements.md:114；docs/ui/visual-spec.md:84
- **约束**：**四类信任各不相干，不得共用一个"可信"徽标**：TLS CA 信任、插件发布者签名、管理认证、应用凭证；再加上"客户端验证 loimi / loimi 验证源站 / loimi 验证节点 / 服务端验证客户端"四个 TLS 验证方向互不代用。管理身份也不得推导网络设备或应用主体。
- **类别**：一致性
- **违反后果**：四类信任混排会造成权限越界误读（把"插件签名有效"读成"该插件的 TLS 解密可信"）。
- **原文引用**：`四类信任（TLS CA / 插件签名 / 管理认证 / 应用凭证）不得共用一个"可信"徽标`

### R-124
- **来源**：docs/ui/scope-inventory.md:270-276；docs/ui/information-architecture.md:138-143,159-170
- **约束**：两套视图的关系是**隔离导航路径与默认视角**，不是隔离能力集：稳定 URL + 双向深链（跨模式落点**保持对象上下文**，不是跳回列表）、共享设计令牌与组件、共享数据合同。模式进 URL（`?mode=operator|model`，可深链、可后退）；**operation 的地址在两套视图里相同**（`/operations/<operation_id>`）。
- **类别**：一致性
- **违反后果**：operation 在两套视图下有两个地址会出现同一账本两条链接、状态分叉；跨模式跳转丢上下文等于丢失操作现场。
- **原文引用**：`operation 的地址在两套视图里相同`

### R-125
- **来源**：docs/ui/design-gaps.md:197-205；docs/ui/scope-inventory.md:186；docs/ui/data-contract.md:117-129
- **约束**：**已知数据矛盾必须修，不能带着矛盾交付**：同一 LAN 两套网段、同一 MAC 既是网关网卡又是 DHCP 客户端、KPI「未知关系 3」与矩阵 6 个不可观察不符、「查看握手记录」无落点、「应用链路变更」「计划权威区」有动作无对象。
- **类别**：一致性
- **违反后果**：两套网段并存会让接口页与租约页指向不同 LAN；"有动作无对象"的按钮点下去无处可去。
- **原文引用**：`「查看握手记录」无落点 | A24 | 待修（需补抽屉或删按钮）`

---

## 五、数据分期与不可压平

> 这一节回答"哪些数字不能相加、哪些时间点不能混、哪些量必须各自记 revision"。这是本文档体系里密度最高的一类约束，也是 WebUI 最容易犯的错（一个漂亮的仪表盘就能违反十条）。

### R-126
- **来源**：docs/model-map.md:144；docs/design.md:126；docs/ui/scope-inventory.md:170
- **约束**：**没有全局 generation，也没有统一 SessionManager**；owner 是多个自治模型，不是单一 controller。因此 UI **禁止**提供：跨协议统一的"会话数/交换数/请求数"总量、单一健康分、全局配置版本、"整体收敛"指标、跨模型总事务视图。
- **类别**：不可压平
- **违反后果**：跨协议汇总的总量对每个协议都无意义，用户会把它当可比指标或健康度；任何单一数字背后没有对应事实。
- **原文引用**：`没有全局 generation 或统一 SessionManager`；`**禁止**设计一个"全局配置版本"或"整体健康度"指标`

### R-127
- **来源**：docs/model-map.md:68；docs/models/http/GLOSSARY.md:14-16
- **约束**：**尝试次数 ≠ 业务操作次数**：一个交换可以有零次或多次上游尝试；上游连接可复用，不能把 Attempt 数当业务操作数；也不能把"入站请求数"当业务完成数。UI 必须分列 Exchange 数与 Attempt 数。
- **类别**：不可压平
- **违反后果**：把 3 次重试显示成 3 次业务操作，账目与计费口径错 3 倍。
- **原文引用**：`一个交换可以有零次或多次上游尝试；上游连接可复用，不能把尝试次数当业务操作次数`

### R-128
- **来源**：docs/model-map.md:18；docs/models/http/design.md:66；docs/protocol-processing.md:29-31
- **约束**：**不得把包、数据报、read chunk 都当业务消息**；一次 read 可含多条消息，一条消息也可跨多次 read，一个数据报不必等于一条消息；HTTP 的 Exchange/Attempt 不作为其他协议的基类。UI 不得提供"跨协议统一的消息数/请求数"。
- **类别**：不可压平
- **违反后果**：把 read chunk 数与消息数混同，会让"消息统计"在任意协议上都错；用 HTTP 语义解释非 HTTP 流量。
- **原文引用**：`不把包、数据报、read chunk 都当业务消息；不继承统一Exchange`

### R-129
- **来源**：docs/models/diagnostics/design.md:117
- **约束**：`packet / link / payload / application-token` **不可直接相加为同质总量**；每个计数必须声明观察点、单位、方向、重置/累计范围、重复计数可能性与覆盖；不同 hook 看见同一包不能按 row 数重复计业务。
- **类别**：不可压平
- **违反后果**：显示"总用量 = kernel link bytes + userspace payload"，用户当账单依据。
- **原文引用**：`packet/link/payload/application-token不可直接相加为同质总量`

### R-130
- **来源**：docs/models/dns/design.md:219
- **约束**：`ReplyTTL`（出回复）、`CacheTTL`（入缓存）、`ContributionValidity`（网络投影授权）是**三个独立量**，允许配置成同值但**不得共享同一可变字段**；报告须分别显示 `reply_ttl / cache_ttl / validity`。参考的"一个 TTL 上限"不得合并呈现。
- **类别**：不可压平
- **违反后果**：用户改一个 TTL 以为只影响回复，实际连带缓存与贡献有效期；三个量无法各自审计。
- **原文引用**：`ReplyTTL（出回复）、CacheTTL（入缓存）、ContributionValidity（§5.1）是三个独立量`

### R-131
- **来源**：docs/models/dns/design.md:32,84,206；docs/ui/scope-inventory.md:436
- **约束**：`FreshDeadline`、`StaleServeUntil`、`ReplyTTL`、`ContributionValidity` 四个量必须独立可显示；**陈旧可回答不自动延长路由授权**，UI 不得把 stale 标成"新鲜"。stale 回复的 `ReplyTTL` **必须 > 0**（RFC 8767 §4 MUST），且必须标 `stale=true` 并给出该 TTL 的来源。
- **类别**：不可压平
- **违反后果**：复刻参考的 TTL=0 属规范冲突（下游缓存会立即过期，把单点上游故障放大成全链路抖动）；用户看到"命中缓存/有效"却不知已过期。
- **原文引用**：`loimi 的 ReplyTTL 必须 >0 并在验收断言 TTL≠0`

### R-132
- **来源**：docs/models/dns/design.md:143-144；docs/ui/scope-inventory.md:437
- **约束**：**否定答案的五种形状必须分开**：NXDOMAIN（名称不存在）、NODATA（所问类型不存在）、Referral、无规则空答、`PolicyEmpty`（本地显式策略产生的空答）；再加 `ResolutionFailure`（超时/拒绝/运输失败）与"没有缓存"。**策略空答不得冒充上游 NODATA**，不得伪造权威 SOA/NSEC/签名/AA，候选策略响应 `AD=0` 且默认不缓存。
- **类别**：不可压平
- **违反后果**：五种语义压成"查询失败/无结果"，用户无法区分域名不存在、类型不存在、策略抑制还是上游故障。
- **原文引用**：`NODATA、referral、无规则空答、策略空答分开记录，即使 wire rcode 相同`

### R-133
- **来源**：docs/ui/scope-inventory.md:438-441；docs/models/dns/design.md:177；docs/capability-matrix.md:50-52
- **约束**：DNS 的四条"不可合并"：① **DNSSEC 四态可查**（compiled / configured / available / last_result）——"编译未含"与"配置未启"与"验证失败"是三件不同的事；② **AD 位不是验证证据**，只能作为原始字段展示，不得作为"已验证"徽标，权威侧 AD 无条件清零；③ **未授权 AXFR 必须在本职能内显式 REFUSED**，不得落回转发，且必须显示"上游查询计数保持为 0"；④ **EDNS 注入导致不缓存**：`add-mac`/按源地址生成的 ECS/`umbrella` 注入后该查询不进缓存，`add-cpe-id` 与固定地址 ECS 不影响——策略页必须显示"本策略使哪些查询不可缓存"及其性能代价。
- **类别**：不可压平
- **违反后果**：四态压成"DNSSEC 已开"；AD 徽标被当验证通过；AXFR 拒绝只显示 REFUSED 而不显示零上游查询（等于没排除泄漏）；EDNS 的性能代价隐形。
- **原文引用**：`AD 只能作为原始字段展示，不能作为"已验证"徽标`

### R-134
- **来源**：docs/models/network/design.md:112,124,129,137；docs/ui/scope-inventory.md:451-455
- **约束**：启动交付的五条"配置值 ≠ 实际值"：① **选项协商记协商后实际值**（OACK 里那个），不是请求值；② `--tftp-max=N` 实际服务 **N+1** 且超限静默丢弃，容量**不得按配置值显示**；③ 容量字段必须 `configured` 与 `effective` 分列并带原因（含被静默下调/收缩的情形）；④ **租约与落盘分账**：`leasefile-ro` 是把租约库所有权交给外部脚本，不是"只读文件"，"发租约"与"落盘"分开记账；⑤ `--lease-max` 耗尽的表现是 **OFFER 照发、REQUEST 才 NAK**，容量告警**不得**描述为"新客户端无法获得应答"。
- **类别**：不可压平
- **违反后果**：用户按 configured 值估算并发，实际 effective 更低且无提示；把耗尽描述成"没有应答"会让排障方向完全错。
- **原文引用**：`configured/effective 容量分列且带原因`

### R-135
- **来源**：docs/acceptance.md:174；docs/models/network/design.md:147
- **约束**：`--dhcp-lease-max` 耗尽的可观察形态必须显式声明为"**先 OFFER 后 NAK**"或显式声明不照抄；**不得**实现成"拒绝 DISCOVER"。UI 不得把"先给希望再拒绝"显示成"容量满，拒绝服务"。
- **类别**：不可压平
- **违反后果**：同一容量事件的客户端体验被描述错，用户按错误形态调整容量。
- **原文引用**：`上限的语义是「先 OFFER 后 NAK」或显式声明不照抄；**不得**实现成「拒绝 DISCOVER」`

### R-136
- **来源**：docs/models/network/design.md:143,311；docs/acceptance.md:184
- **约束**：三类"来历不同"的启动数据必须标来源：① **租约恢复**（`lease_recovered` 带载体标识与恢复时刻）与**新分配**（`lease_new`）必须可区分——"重启后拿回同一地址"是**语义承诺而非巧合**，不得靠"重新分配恰好同址"蒙对；② 被 prune 的过期条目必须**逐条可查**（expiry 与判定依据），不得静默丢弃；③ 过期判定以**启动时刻的时钟**为准，时钟回拨/租约文件损坏时的行为必须显式（拒绝启动或按声明的降级策略），不得静默当空库。
- **类别**：不可压平
- **违反后果**：把巧合当承诺、把 prune 当"从来没存在过"、把损坏文件当空库——三种都会造成不可审计的租约账。
- **原文引用**：`把 lease_recovered 与 lease_new 混为一谈即 FAIL`

### R-137
- **来源**：docs/models/egress/design.md:116-122；docs/acceptance.md:125
- **约束**：节点/组健康**不得简化成一个全局布尔**：`TCP / DNS-UDP / data-UDP × v4 / v6` 六域独立；节点生命周期必须显示 `Fetching / ServingStale / Prepared / Superseded / Active / Retiring / Closed`；`ServingStale` 须同时显示失败原因与内容 revision；`Prepared` 不得显示为已改变 group live membership。**"被选中"不等于"已验证可用"。**
- **类别**：不可压平
- **违反后果**：把"还在用旧缓存"显示为刷新成功；把"准备完成"显示为已上线；把选中显示为健康。
- **原文引用**：`不把健康简化成一个全局布尔值`

### R-138
- **来源**：docs/models/egress/design.md:29-39
- **约束**：三种"粘住"必须分开显示：① **节点地址稳定性**（代理服务器域名在一个运输/探测周期内解析到哪个 IP，归节点 connector）；② **出口亲和关联**（一组调用选择相同节点的约定，键不透明）；③ **已建立通道**（TCP channel / UDP association 固定实际运输对象，亲和过期不使它原地换节点）。
- **类别**：不可压平
- **违反后果**：把节点 sticky IP 的 TTL 当业务绑定 TTL；或把"亲和过期"显示成"通道已换节点"。
- **原文引用**：`不把 API key hash 当通用账号，也不把节点 sticky IP TTL 当业务绑定 TTL`

### R-139
- **来源**：docs/models/egress/design.md:43-45
- **约束**：订阅/Provider 更新必须**分步报告**：获取成功 / 解析成功数 / 拒绝数 / 候选已验证 / 发布成功 / 缓存持久化成功——**不得用一个 success bool 覆盖**。且"删除 provider""刷新失败""收到空列表"是**三个不同操作**；显式清空须独立确认（HTML 登录页 ≠ 空列表）。
- **类别**：不可压平
- **违反后果**：单点成功掩盖部分拒绝与缓存写失败；一次抓取失败把用户节点组清空，删除与刷新混淆造成不可逆丢失。
- **原文引用**：`不能用一个 success bool 覆盖…删除 provider、刷新失败、收到空列表是不同操作`

### R-140
- **来源**：docs/models/egress/design.md:168；docs/models/http/design.md:88
- **约束**：**不存在一把通用 pool key**：池复用判定必须覆盖实际出口/链路选择、逻辑 origin 或显式 gateway mapping、实际 peer、TLS 验证名与配置 revision、客户端证书/代理认证上下文、运输协议与网络约束有效性。UI 显示"复用"时须同时显示这些约束**当前仍有效**。
- **类别**：不可压平
- **违反后果**：命中旧连接绕过已撤销的约束，违规流量被显示为"已校验"。
- **原文引用**：`不能因是复用连接跳过核验`

### R-141
- **来源**：docs/models/http/design.md:110；docs/models/tls/design.md:197
- **约束**：各模型的 revision **不得互换**：DNS 更新序号、网络安装 epoch、出口配置版本、证书配置版本（`GatewayCertRevision`/`ApiCertRevision` 按用途限定）、各协议处理快照、扩展运行代、HTTP ChainRevision 各自独立；**不能据数值相等推断兼容**，也不能让任一版本变化重建全部状态。
- **类别**：不可压平
- **违反后果**：把两个 revision 数字相等当"同一版本"，或用同一个整数承载两种语义，排查时无法判断哪个变了。
- **原文引用**：`不得同 NetworkInstallationEpoch、TLS client trust revision、TLS session state、plugin generation 互换`

### R-142
- **来源**：docs/models/applications/design.md:44
- **约束**：`mapping revision`、`binding revision`、凭证/主体证据有效期是**三个独立版本**，不得与 HTTP ChainRevision 等值显示；重启后**不得恢复另一进程的绝对单调 expiry**，须重新核验或用可证明的剩余有效期。
- **类别**：不可压平
- **违反后果**：跨进程继承不可比的时间戳，把已失效映射显示为仍有效。
- **原文引用**：`mapping revision、binding revision、凭证/主体证据有效期分别存在，不等于 HTTP ChainRevision`

### R-143
- **来源**：docs/models/management/design.md:85；docs/runtime-composition.md:52
- **约束**：`restart_required` 与 `import_on_boot` 可描述**参考行为或迁移导入**，但**任一已交付 module/能力的启停若只有这两种路径，必须判为未满足热开关要求**；UI 不得把它们显示为"已启用但有延迟"或"下次重启生效即可"。
- **类别**：不可压平
- **违反后果**：把实现缺口渲染成已通过的开关，验收与用户预期同时失真。
- **原文引用**：`任一已交付 module/能力的启停若只有这两种路径，必须判为未满足热开关要求`

### R-144
- **来源**：docs/plugin-design.md:143；docs/runtime-composition.md:120-122；docs/design.md:165
- **约束**：**扩展运行代退役 ≠ consumer 停止新业务 ≠ 在途排空 ≠ 库/对象回收**，四段必须分别确认；`Applied` 只表示声明的资源后置条件经核验，**不代替流量通过、accounting 命中或业务成功**；正常发布完成但旧代待退休可报 `Applied + retained 集合`，不假报全回收。
- **类别**：不可压平
- **违反后果**：把"retire 已发出"显示成"已停止新业务"，用户以为可以安全删除材料。
- **原文引用**：`runtime 退役不是停止新业务的证明`

### R-145
- **来源**：docs/models/resources/design.md:207,279
- **约束**：操作报告的顶层结果**不是 bool**，必须区分 `Applied / AppliedWithDeclaredDegradation / RejectedBeforeEffects / FailedCompensated / PartialNeedsRecovery / PendingObservation / CancelledBeforeEffects / CancelledWithEffects`；可选 observer 留有未知 attachment/cleanup 时必须另有 unresolved recovery 状态，**不能用"observer optional"隐藏悬挂对象**。
- **类别**：不可压平
- **违反后果**：八态压成"成功/失败"，"失效前已拒"与"失效后已取消"混为一谈；可选组件的悬挂资源永久隐形。
- **原文引用**：`顶层区分 Applied、AppliedWithDeclaredDegradation…`

### R-146
- **来源**：docs/models/management/design.md:88；docs/ui/scope-inventory.md:494-497
- **约束**：四组"看起来像状态、其实不是"的词，**每组内部不得互相折叠**：① `disabled` / `default_off` / `unsupported` / `temporarily_unavailable` / `尚未核查`；② `unknown` / `not_started` / `not_applicable`；③ `foreign` / `conflict` / `drift`；④ "已发送（本地状态机）" / "已交付（端到端证据）" / "已执行（客户端回执）"。
- **类别**：不可压平
- **违反后果**：折叠任一组都会把"用户的选择""产品的缺口""观察的缺失"三类完全不同的事实混成一个词，运维据此做出错误处置。
- **原文引用**：`每一组内部都是不同的事实，不得互相折叠`

### R-147
- **来源**：docs/ui/data-contract.md:80-82
- **约束**：三组必须分开、**不得合并计数**：`设计未实现`（产品没做）≠ `尚未核查`（文档没查清）；`已停用`（用户关的）≠ `默认关闭`（出厂设定）；`不支持`（明确不做）≠ `需恢复`（实现缺口）。
- **类别**：不可压平
- **违反后果**：合并后"用户关掉的 20 个"与"产品没做的 20 个"变成同一个数字，运维会去排查不存在的能力。
- **原文引用**：`已停用（用户关的）与默认关闭（出厂设定）不同，**不得合并计数**`

### R-148
- **来源**：docs/coverage-adjudication.md:287-304
- **约束**：行为记录的分组键是**五元** `(requirement_key, behavior_key, mode, scenario, observable_surface)`：不同 `scenario`、不同 `surface` 的记录必须**并列存在**（互补测试向量），不得折叠为一个"已覆盖"标记；同一分组键下 `expected_result`/`category`/`intent`/`compat_binding` 不一致时必须显示**冲突并给出两个值**，**不得由"后一条覆盖前一条"消除**。
- **类别**：不可压平
- **违反后果**：负例场景（不带 option 61、chaddr 全零）被折叠后消失，条件 MUST 无法表达；修改历史变成修改结论。
- **原文引用**：`不同 scenario 是**互补测试向量**，各自独立闭合，不合并也不冲突`

### R-149
- **来源**：docs/coverage-adjudication.md:322-332,426；docs/coverage-adjudication.md:6.5 义务表
- **约束**：闭合的单位是快照里的**每一个** `required_behaviors` 四元单位，不是"每个 behavior_key 至少一条"。UI 必须能列出未满足单位的四元（`behavior_key/mode/scenario/surface`）；条目声明三场景只交一个时仍显示 open。
- **类别**：不可压平
- **违反后果**：只交正向场景即可闭合，负例永远不会被要求——这正是把"一个键够了"当覆盖的原因。
- **原文引用**：`闭合的单位是快照里的**每一个 required_behavior**`

### R-150
- **来源**：docs/coverage-adjudication.md:289-304,514-529
- **约束**：证据合并**只在 `evidence` 上发生**，且必须**取最坏**：任一记录含 `level=U`、活动 unknowns 或锚点漂移，合并结果整体显示为未验证。**不得取最高证据级别覆盖低级别**，去重记录不额外加分。
- **类别**：不可压平
- **违反后果**：一条 W 级证据与一条 U 级证据合并后显示为已验证，缺口被叠加抹平。
- **原文引用**：`合并结果的证据缺口取"最坏"，不得取最高证据级别覆盖低级别`

### R-151
- **来源**：docs/coverage-adjudication.md:537-545,788-798
- **约束**：`U` 必须按**三轴分列**，不得合并为一个 U 徽标：① 规范文本是否冲突 ② 判据是否已由规范给出 ③ loimi 是否已验证。UI 需能对同一 U 条目回答"是规范没定，还是规范定了但我们没测"。
- **类别**：不可压平
- **违反后果**：把"规范已明确但 loimi 未测"显示成"规范未定"，该条永远停在证据轴、不产生实现义务；反之把已明确判据标 U 会让验证工作失去落点。
- **原文引用**：`三轴混写会让"规范已定但 loimi 未测"被误当成"规范未定"`

### R-152
- **来源**：docs/coverage-adjudication.md:533,569；docs/acceptance.md:213
- **约束**：证据状态是**当前证据**而非条目质量评级：`wire_observed`（W）的 UI 文案必须带限定（该构建、该合成报文），并且必须可展开到五元组——**构建 sha256、commit、用例名、重跑次数、证据边界**；不得只显示"W"或"已实测"，不得外推到其他版本/发行版/真实固件/真实拓扑。
- **类别**：不可压平
- **违反后果**：一个 W 徽标被读成"loimi 已验证该能力"，把参考实现观察冒充产品实现证据。
- **原文引用**：`每条 W 必须连带构建哈希、commit、用例名、重跑次数与证据边界`

### R-153
- **来源**：docs/documentation-audit.md:192；docs/acceptance.md:9,213；docs/coverage-adjudication.md:5.6；docs/capability-matrix.md:5
- **约束**：**"源码存在 / 编译默认关闭 / 无运行验证"是三层不同状态，不得压成单一宿主行状态**。DNSSEC 就是实例：源码 2410 行实现（S）、`HAVE_DNSSEC` 编译默认关（N）、无任何运行验证（U），三者必须分开陈述。
- **类别**：不可压平
- **违反后果**：源码存在被读成"部署可用"；发行版是否编入未核实时用户按"已支持"配置。
- **原文引用**：`「源码存在 / 编译默认关闭 / 无运行验证」三层状态无法在宿主行内表达`

### R-154
- **来源**：docs/documentation-audit.md:122；docs/models/network/design.md:180
- **约束**：**已有状态名不能代替效果证据**：DHCP `Bound`、接口命令启动成功、NAT Range 建立、出口健康各有不同实际含义，必须分别显示"获得 / 安装 / 发布 / 返送"；Bound 不证明地址实际安装成功。
- **类别**：不可压平
- **违反后果**：把 Bound 显示为"已可用"，用户在网络尚未安装路由时排障。
- **原文引用**：`已有状态和名称不能代替效果证据`

---

## 六、可发现性与导航

> 这一节回答"用户怎么找到该做的事、怎么确认自己在哪、漏了的东西能不能被发现"。

### R-155
- **来源**：docs/ui/scope-inventory.md:15,35；docs/ui/information-architecture.md:14,78；docs/capability-matrix.md:27
- **约束**：UI 的**覆盖分母是 62 个固定能力 ID**（`L-*` 31 / `D-*` 21 / `P-*` 2 / `A-*` 8），不是页数、不是屏幕数；62 个能力必须**全部有可达落点**，导航树必须能穷举，**不能有"以后再补"的能力**。
- **类别**：可发现性
- **违反后果**：以"页"为分母会漏掉整块能力域——上一轮 12 屏只逐字命中 12/62，缺口不是细节而是路由/防火墙/NAT/WiFi/IPv6-RA/Docker/Geo/DDNS/反向代理/规则语言/A-* 协议族/MCP-Agent 整片缺失。
- **原文引用**：`导航树必须能穷举，不能有"以后再补"的能力`

### R-156
- **来源**：docs/ui/scope-inventory.md:284-291；docs/ui/spec-review.md:139
- **约束**：62 个能力必须逐条给出**落点判定**，四值且判据可复现：直接面（有可写对象：至少一个表单/编辑器 + 一个 plan 结果）、只读证据面（不可编辑但必须看到观察结果与失败）、引用面（作为列/标签/选项，无独立 URL 可接受）、缺口（显式"无此能力 + 原因"）。**关键词命中数不是覆盖率**。
- **类别**：可发现性
- **违反后果**：不逐条判定就无法回答"某能力在 UI 上有没有位置"；用关键词命中数当覆盖率会高估完成度（换词表即浮动 2–37 个点）。
- **原文引用**：`**缺口** … 必须是显式状态，不许隐藏`

### R-157
- **来源**：docs/ui/information-architecture.md:26-31；docs/ui/scope-inventory.md:246
- **约束**：A 运维视图的分组依据是**用户要做的事**，不是模型；每组第一项是该组默认落地页（点组名直接进入）；侧栏只显示一级组名，组内子项在页面顶部的**域内标签栏**；**禁止**出现模型名作导航项（不能有"资源协调"组）。
- **类别**：可发现性
- **违反后果**：把模型名做成侧栏组，等于把 B 的心智塞进 A，用户仍要先把问题翻译成模型术语才能找到入口。
- **原文引用**：`**禁止**出现模型名作导航项`

### R-158
- **来源**：docs/ui/information-architecture.md:94-97,103；docs/ui/scope-inventory.md:247
- **约束**：B 模型视图组织单位是"模型 → 能力 ID"，行主键是 `CompositionTarget { kind: module|capability, id, scope }`；页面**默认展开**、不做任务化收敛；**禁止**用任务化措辞掩盖能力 ID 与 scope（不能把 `L-DNS-05` 显示成"开启域名安全"而不给 ID）。
- **类别**：可发现性
- **违反后果**：B 失去"完整可寻址性与可审计性"这一存在理由；任务化措辞让能力 ID 不可检索。
- **原文引用**：`**禁止**用任务化措辞掩盖能力 ID 与 scope`

### R-159
- **来源**：docs/ui/information-architecture.md:82-86,140-142,163-170；docs/ui/scope-inventory.md:235-242
- **约束**：`/overview` 固定三块且顺序不可变：① **要处理什么**（待处置队列：`needs_recovery`、交接未完成、operation unknown、等待批准；每行 = 对象 + 哪个视图偏离 + 一个行动）② **哪些能力关着**（按模块分组，只显示"部署需要但未启用"的偏离，不是全部 62 个）③ **最近发生了什么**（事件流，带 owner 与本地 ID，**只指路不结论**）。
- **类别**：可发现性
- **违反后果**：顺序变化会让"待处置"下沉，用户第一眼看到统计而不是行动项；把 62 个开关全列出等于把总览变成第二个能力目录。
- **原文引用**：`每行 = 对象 + 哪个视图偏离 + 一个行动`

### R-160
- **来源**：docs/ui/information-architecture.md:138-143,159-170
- **约束**：路由与模式约定：A 对象 `/<domain>/<collection>/<id>`；B 能力 `/model/<model>/<capability_id>?scope=<scope>`；operation `/operations/<operation_id>`（两视图共用）；模式 `?mode=operator|model`；**scope 走 query 参数不进路径**；引导 `/bootstrap?t=<token>`。模式开关在顶栏、当前模式始终可见、切换**保持对象上下文**（若该对象在另一侧不存在，落在该侧默认页**并说明**）。
- **类别**：可发现性
- **违反后果**：scope 进路径会让同一能力在不同 scope 下变成不同地址，深链与书签失效；切换丢上下文等于丢失操作现场。
- **原文引用**：`scope：query 参数，不进路径`

### R-161
- **来源**：docs/ui/design-gaps.md:120-128
- **约束**：导航四件必须齐备：侧栏当前项高亮、多层级页面有**面包屑**（形如 `总览 › 接入 › 接口与链路 › lan0`）、页面标题层级 H1 页面名 + H2 区块名、浏览器标签页标题。
- **类别**：可发现性
- **违反后果**：实测 40 页里只有 18 页有当前位置标记，**面包屑 0 处**（此前 37 处是把路径分隔符 `/` 误判成面包屑），用户不知自己在哪一层。
- **原文引用**：`面包屑：多层级页面必须有`

### R-162
- **来源**：docs/ui/design-gaps.md:135-143；docs/ui/visual-spec.md:86-101
- **约束**：运维域与模型域必须在**视觉上可区分**：最低要求是两侧都有顶部模式指示器；A 强调色 `#7FA8F0`、B 强调色 `#4FD1C5`；**禁止**按域更换状态色、禁止两域共用一套侧栏只改标题、禁止只有一侧有模式指示器。
- **类别**：可发现性
- **违反后果**：实测 A 视图 0 页有模式标识、B 视图 10 页有，说明 B 只是"A 的骨架加个标签"；用户切过去后无法确认自己在哪一侧。
- **原文引用**：`两域必须**视觉上可区分**：至少顶部模式指示器在两边都存在`

### R-163
- **来源**：docs/ui/scope-inventory.md:130,157-159；docs/ui/information-architecture.md:19
- **约束**：**递归 DNS 与权威 DNS 是独立运行职能**，在 A 里必须是不同页面，不能合成一个"DNS 设置"；权威侧不与转发共享 `CacheIdentity`，权威数据不经缓存、也不参与答案贡献。设备列表**不得有 Trusted/Ordinary 分类**。
- **类别**：可发现性
- **违反后果**：合并 DNS 页会让"权威区"与"转发解析"的操作面互相污染；设备分类会误导用户以为需要给设备装 CA。
- **原文引用**：`A 里两者是不同页面，不能合成一个"DNS 设置"`

### R-164
- **来源**：docs/runtime-composition.md:52；docs/ui/declarative-model.md:102；docs/ui/scope-inventory.md:416
- **约束**：`unknown` 必须配一个明确的"**重新查询**"入口（inspect），且该入口不得是"重发"；inspection 必须能显示可查询覆盖期与现有资源证据。
- **类别**：可发现性
- **违反后果**：unknown 变成死胡同，用户只能靠"重试"这一条已被禁止的路径。
- **原文引用**：`明确的"结果未知"状态 + 一个"重新查询"入口`

### R-165
- **来源**：docs/ui/scope-inventory.md:179；docs/ui/declarative-model.md:60
- **约束**：**每个非正常状态有且只有一个主行动**；`foreign`/`conflict` 与 `unknown` 的出路是"**查证 + 人工决定**"，**不是"重试"**。
- **类别**：可发现性
- **违反后果**：给两个以上行动等于没给；把"重试"当万能出路会让用户对不可解决的冲突反复尝试。
- **原文引用**：`让失败有出路——每个非正常状态有且只有一个主行动`

### R-166
- **来源**：docs/ui/information-architecture.md:111,122；docs/ui/scope-inventory.md:291,300,519
- **约束**：**"缺口"必须是显式状态，不许隐藏**：`L-NET-02`（VLAN/overlay）整体是 `U`，不存在"部分已确定"的部分，落点判定只能是"缺口"并给出出处；`D-UNSUP-01`（明确不支持清单）**必须可见、不得隐藏**，以表格化展示。
- **类别**：可发现性
- **违反后果**：把 `U` 写成"部分为 U"会让实现者以为有一半可做，直接开工做出无依据的页面；隐藏"明确不支持"等于让用户永远找不到为什么某项功能不存在。
- **原文引用**：`**L-NET-02（VLAN/overlay）本身是 `U`**`

### R-167
- **来源**：docs/design.md:102；docs/runtime-composition.md:161；docs/requirements.md:130
- **约束**：关闭可选应用处理时，UI 仍须保留并展示完整网关能力及**管理 HTTP、DoH、反向代理**；不得把"关闭插件"显示为"网关关闭"或"管理入口不可用"；关闭一项**不隐式删除其配置、租约、缓存或业务数据**，也不借同名校验关闭无关能力。
- **类别**：可发现性
- **违反后果**：用户以为关闭 HTTP 应用处理即关闭网关，或反之以为网关仍完整时管理面已被切断；配置/数据被静默删除。
- **原文引用**：`关闭可选应用处理仍须保留完整网关能力及管理 HTTP、DoH、反向代理`

### R-168
- **来源**：docs/runtime-composition.md:58；docs/models/management/design.md:84
- **约束**：稳定 `(kind: module|capability, id, scope)` 是 patch 的**唯一寻址单位**；同层重复目标、未知目标或 scope 歧义必须在**副作用前拒绝**，且错误必须指向**具体行**；高层可覆盖 `desired/provider/config`，但**不得改写实现包声明的 owner、依赖类型、资源身份或安全约束**。
- **类别**：可发现性
- **违反后果**：UI 允许覆盖安全约束或泄露 masked secret 产生不可审计的越权变更；作用域歧义错误没有行号则无法修。
- **原文引用**：`高层可覆盖用户允许的 desired/provider/config，但不能改写实现包声明的 owner、依赖类型、资源身份或安全约束`

### R-169
- **来源**：docs/models/management/design.md:144；docs/runtime-composition.md:58
- **约束**：文件 watcher 刷新、UI/CLI/API 写入、外部 adapter 交接必须进入**同一串行/CAS 路径**；watcher 只让最新完整来源重入同一 `plan/apply`，**"文件总是赢"不得绕过管理 CAS 与操作账本**；关闭 watcher 后必须仍保留至少一个可热恢复配置输入，或明确拒绝关闭最后一个入口。
- **类别**：可发现性
- **违反后果**：文件与 UI 双写竞争；用户找不到"撤销刚成功的开关"的非重启路径。
- **原文引用**：`不得让用户只有重启进程才能撤销一次已成功的开关操作`

### R-170
- **来源**：docs/runtime-composition.md:161；docs/acceptance.md:76
- **约束**：控制面自恢复的**正例路径必须被 UI 引导**：要切换唯一输入面，必须先启用并验证另一个管理输入（例如 CLI adapter），再停用旧输入；否则明确拒绝。配置读取/恢复入口**不得依赖被切换的业务 capability**。
- **类别**：可发现性
- **违反后果**：用户不知道"必须先开另一个入口"，尝试切换被拒绝后无从继续。
- **原文引用**：`先启用并确认 CLI adapter，再切换 HTTP，保证进程内仍可 re-enable`

### R-171
- **来源**：docs/ui/scope-inventory.md:520；docs/models/assistance/design.md:282-291
- **约束**：A-ASSIST-01 的 UI 面最大且产品未实现，必须明确"**这是开发者/运维助手工具**"而非日常运维面；其证据边界（Agent 文本不是完成证据、授权不自签、URI/句柄不是 capability）必须可见。
- **类别**：可发现性
- **违反后果**：把协作面当日常运维入口，用户按 Agent 结论做生产决定。
- **原文引用**：`Agent 的文本…都不是领域效果证明`

### R-172
- **来源**：docs/models/assistance/design.md:110；docs/acceptance.md:297
- **约束**：**每次访问必须重核**管理身份、委托和资源权限；URI、TaskId、plan digest、工具 annotation 与模型确认**都不是独立授权**；任务创建、grant 签发、人工接管由用户侧 interface 完成，Agent 不得借 model-controlled tool 给自己创建权限；作者与验证者身份不可互换。
- **类别**：可发现性
- **违反后果**：把"拿到链接"当成已授权，越权读取敏感内容或签发 grant。
- **原文引用**：`URI/句柄不是 capability`

### R-173
- **来源**：docs/ui/information-architecture.md:192-195
- **约束**：以下四项**仍未决**（原样标注，不得替文档决定）：① A 的二级项目前 33/34 项是否进一步收敛；② `/runtime/capabilities`（A）与 `/model/composition`（B）是"同一页两种呈现"还是"两个页面共享数据"；③ 总览"哪些能力关着"的判定依据"部署需要但未启用"——**文档无此概念，属设计推导**；④ 移动/窄屏：B 视图是否只提供只读。
- **类别**：可发现性（未决）
- **违反后果**：把推导当文档要求实现，会在后续与 owner 的口径冲突；把窄屏决定默认成"只读"会锁定一个未确认的产品选择。
- **原文引用**：`总览的"哪些能力关着" 需要定义"部署需要但未启用"的判定依据——文档没有这个概念，属设计推导`

### R-174
- **来源**：docs/ui/scope-inventory.md:519,531
- **约束**：**"尚未核查"（`U`）在设计系统里没有对应状态词**：文档已有 `unsupported` / 配置 `disabled` / 暂时 `unavailable` 的区分，但"尚未核查"没有词，需决定是加词还是合并；且整个词表只有 12 个词的现存空间。
- **类别**：可发现性（未决）
- **违反后果**：加词会打破"12 个唯一词"的词表约束；合并会把"文档没查清"与"产品没做"混为一谈（见 R-147）。
- **原文引用**：`但 **"尚未核查"没有对应词**，需定义`

> 〔注，2026-12-05 交叉审校后补〕本条前提**已被 `data-contract.md` §R3 词表推翻**：`尚未核查` 是该词表第 10 行（[`data-contract.md:75`](./data-contract.md#L75)），并非无词。原文出处 `scope-inventory.md:519,531` 是旧稿。因此本条不再成立；真正缺词的是 **`默认关闭`**（R-147 要求它与 `已停用` 分列，而词表无此词），见 `design-framework.md` §7.1 F-2 与 §7.4 R-1。本条保留原文不改写，以保持提取产物的可追溯性。

---

## 七、性能与规模

> 这一节回答"界面与数据量之间的关系"。loimi 是数据密集的运维台：62 个能力、多 owner revision、长生命周期账本、实时事件流。这里的约束多数有**具体数字**，但多数数字来自"参考实现默认"或"待测起点"，**不是用户已确认的产品默认**——引用时必须区分。

### R-175
- **来源**：docs/ui/design-gaps.md:110-113,176；docs/ui/design-gaps.md:147-163
- **约束**：单页高度目标 **≤ 1200px**；超出必须分层（同一实体的不同视图进 Tab、独立子视图拆子页面、长页面给 `AnchorNav` 段内锚点导航），同时**首屏必须给完整信息概览**。修复顺序固定：数字格式 → 导航/面包屑 → 域区分 → 设备模型 → Tab 分层（D3 工作量最大，需逐页重构结构）。
- **类别**：性能与规模
- **违反后果**：实测 19/40 页超过 1700px（占 48%），平均 1597px，最高 2691px，一页塞 5–8 个独立视图，"根本无从看起"；若把概览也切进 Tab，则用分层掩盖了信息缺失。
- **原文引用**：`目标：**单页高度 ≤ 1200px**，超出即必须分层`

### R-176
- **来源**：docs/ui/scope-inventory.md:399；docs/ui/information-architecture.md:174-188
- **约束**：组件库重心在**高密度可筛选表格 + 统一详情抽屉 + 统一状态列**（39/62 是列表-详情，图形/矩阵类合计仅 9 条）；**不做**通用图表框架、仪表盘画布、自由布局面板。P0 组件：数据表（列配置/筛选/排序/行选择/虚拟滚动）、详情抽屉六段式骨架、状态单元（点 + 词 + 生效链 4 点）、表单控件族、operation 时间线。
- **类别**：性能与规模
- **违反后果**：按"仪表盘产品"建组件库会把预算花在只有 9 条能力用得到的图上，而 39 条能力依赖的表格能力反而缺失。
- **原文引用**：`62 条里 39 条是列表-详情，说明组件库的重心不在花式可视化`

### R-177
- **来源**：docs/ui/visual-spec.md:81-83,98,144,148,153-155
- **约束**：**每屏非正常色点 ≤ 3**（按"一个状态单元的主状态点"计）；**每屏恰一个 primary 按钮**；**每屏 KPI ≤ 3 个**；**每屏只有一个视觉焦点**（主行动按钮是最亮交互元素，正文不得更抢眼）；留白是结构，页面底部留白 28–40px、卡片间距 32px **不得压缩**。
- **类别**：性能与规模
- **违反后果**：多 primary 按钮让用户不知该点哪个；KPI 泛滥会把密集工作台变成报表墙；压缩留白会牺牲可扫读性。
- **原文引用**：`每屏非正常色点 ≤ 3`；`每屏恰一个 primary`

### R-178
- **来源**：docs/ui/visual-spec.md:12,18,113,163-166
- **约束**：深色主题相邻层级表面色**亮度差必须 ≥ 8**（亮度 = `0.2126R + 0.7152G + 0.0722B`），实现时若重新推导色阶必须验证；正文 `#EDEFF2` 对 `card` 对比度 ≥ **12:1**；字号仅 5 档且 **12px 是绝对下限**（不允许 11/11.5/12.5）。**未决**：`text-tertiary #858E9A` 在 `raised #282C31` 上仅 **4.24:1**（AA 正文需 4.5，约 67 处使用），两种修法待定。
- **类别**：性能与规模
- **违反后果**：实测曾用相邻差 4.0–6.7 的色阶，导出图后 80% 像素挤在三个看不出边界的深色里；对比度 4.24 属 AA 不达标，元信息不可读。
- **原文引用**：`**深色主题的表面色，相邻层级亮度差必须 ≥ 8。**`

> 〔注，2026-12-05 对比度专项修复后补〕本条"未决"部分**已解决**：`text-tertiary` 改为 `#8A93A0`，对 `card` 5.26:1、对 `raised #282C31` 4.52:1（≥4.5 AA）；"降 raised"方案经计算不可行——受本条自身的"相邻差 ≥8"约束，`raised` 亮度须 ≥39.7，而该亮度下原 `#858E9A` 的对比度上限只有 4.46:1。原文未改，以保持提取产物的可追溯性；现状见 `visual-spec.md` §2 与 `vsfix-report.md`。

### R-179
- **来源**：docs/models/diagnostics/design.md:115-116
- **约束**：预算必须**按阶段分别声明**并对 UI 可见：source 率/采样、内存字节/记录、单 record/正文截断、writer 队列、磁盘及索引/WAL、查询窗口/客户端、profile 时长、停止等待。**容量淘汰、时间过期、记录未选中、真正丢失分别计数**；大 query 与导出有上限；**慢客户端断开可恢复但不阻塞 producer**。
- **类别**：性能与规模
- **违反后果**：把"抽样/淘汰"与"丢失"混计会让人误判数据可信度；慢客户端阻塞 producer 会拖停转发。
- **原文引用**：`不能将抽样按倍率还原成精确原文`

### R-180
- **来源**：docs/models/diagnostics/design.md:115；docs/models/tls/design.md:230；docs/models/network/design.md:268
- **约束**：**不得自造产品数值并当作既定值展示**：参考默认与"待测起点"必须区分标注（如 TLS 每腿 10s deadline / 256KiB 握手缓冲 / 每 purpose 256 并发 / 64MiB 总预算被明确标为"待测起点，不是规范消息上限"）；容量不足必须报告**在哪一层**拒绝/丢弃/背压。
- **类别**：性能与规模
- **违反后果**：把候选预算当承诺容量，用户按不可达的并发做规划。
- **原文引用**：`值为待测起点，不是规范消息上限或 native 强制 sandbox`

### R-181
- **来源**：docs/plugin-design.md:199；docs/models/http/design.md:118；docs/protocol-processing.md:34
- **约束**：HTTP 侧预算必须**同时**约束 head 字节/字段数、header 解压状态、并发 streams、单 Exchange 与总 pending、内存/临时磁盘、解压扩张、队列、重试、pool 与 drain 时间；只限制单流不能约束大量并发；**过载必须明确拒绝/drop 并计数**，不得显示为无限扩容或静默排队。
- **类别**：性能与规模
- **违反后果**：H2 DATA 窗口不覆盖 head/控制帧，只限流会把 head 洪泛变成内存耗尽；静默排队让用户以为服务正常。
- **原文引用**：`只限制单流不能约束大量并发`

### R-182
- **来源**：docs/ui/data-contract.md:90-93
- **约束**：示例数据必须标注：页面级说明**不得写成产品事实**（不能写"系统当前 57/62 运行中"），表格行可放具体值但页面必须有一处声明"以下为示例数据"；**不得引用参考实现的常量**（如 dae 的 4096、3600s）充当 loimi 的决定。
- **类别**：性能与规模
- **违反后果**：示例值被当成规格抄进实现；参考默认被当成产品默认。
- **原文引用**：`**不得引用参考实现的常量**（如 dae 的 4096、3600s）充当 loimi 的决定`

### R-183
- **来源**：docs/ui/visual-spec.md:119-131；docs/ui/information-architecture.md:188
- **约束**：布局与密度基线：间距阶 `4/8/12/16/20/24/32/40`，页边距 24、卡内距 24、卡间距 32、区块间 24；表格行高 44（密 36 / 双行 52）、表头行高 32（吸顶）、导航行高 L1 40 / L2 32；页面宽度 1440（响应式 1024）；**卡片零描边**，层级靠 `canvas → card → raised` 表面色差建立，不靠线/阴影。
- **类别**：性能与规模
- **违反后果**：行高与字号不成比例会让密集表格不可扫读；用描边建层级会让表格出现几十条线，视觉噪声压过内容。
- **原文引用**：`卡片 **零描边**——层级靠表面色差建立，不靠线`

### R-184
- **来源**：docs/models/network/design.md:268；docs/models/egress/design.md:185
- **约束**：预算按 owner 分别声明并可见：上联/租约/前缀数量、NAT port/CT/fragment 容量、投影贡献与待重同步队列、探针并发/超时、事件积压与重试上限；出口侧另含 provider 抓取字节/解析节点数、候选构建 worker、health probes、并发 connect、链深、尝试数/总 deadline、亲和项数、TCP/UDP 句柄与每关联队列。**不得只设置总内存上限而允许一个失败 provider 占满全部工作。**
- **类别**：性能与规模
- **违反后果**：单个失败 provider 拖垮全部工作；用户看不到哪一层在丢。
- **原文引用**：`不得只设置总内存上限而允许一个失败 provider 占满全部工作`

### R-185
- **来源**：docs/models/resources/design.md:311；docs/models/resources/design.md:311（预算名）
- **约束**：资源侧预算必须有**名字而非虚构默认数值**并在 UI 可见：`max_retained_installations / max_retained_kernel_bytes / max_recovery_operations / observation_retry_budget / approved_disruption_budget`。预算耗尽时**阻止更多发布并报告具体 blocker**。
- **类别**：性能与规模
- **违反后果**：预算耗尽只报"失败"，用户不知被哪一类预算挡住。
- **原文引用**：`预算有名字而非虚构默认数值`

### R-186
- **来源**：docs/ui/design-gaps.md:167-176
- **约束**：必须新增 6 个组件（当前组件库没有）：`Breadcrumb`、`ModeIndicator`、`TabGroup`/`TabPanel`（现有 TabBar 只有标签、无内容面板）、`HostnameCell`（主机名 + 展开看多 MAC）、`Number`（统一数字格式化渲染）、`AnchorNav`（长页面段内导航）。
- **类别**：性能与规模
- **违反后果**：缺 `TabPanel` 时"Tab 分层"退化成加一排标签、内容仍平铺；缺 `Number` 时格式层无处落地。
- **原文引用**：`| TabGroup / TabPanel | D3（现有 TabBar 只是标签，无内容面板） |`

### R-187
- **来源**：docs/ui/design-gaps.md:43-69,84-96
- **约束**：本地化与格式化必须是**一层基础设施**（前端一个 `format` 层），页面**不得直接拼接数字字符串**，不得各自调用 `toFixed()` / `toLocaleString()`。契约必须覆盖 **17 类**且每类给出默认值与可配置范围：数字分组（groupSize 0/3/4 + 分隔符）、小数、百分比、单位、大数缩写、日期、时间、相对时间、时长、字节、IP、MAC、端口范围、复数、列表连接、排序（collation）、大小写。默认值**保守**：不分组、ISO 日期、24 小时制、中文单位；locale 是**全局设置**，不是每页可改。
- **类别**：性能与规模
- **违反后果**：实测同库已出现三种空格分组（`8 412` / `500 000` / `1 284 902`）、时间三套写法、大数未缩写、中英混排；逐页可改会让同屏两块数据格式不同，截图与对账无法复现。
- **原文引用**：`前端实现时必须有一个 format 层，页面不直接拼接数字字符串`

---

## 八、文档自身的不确定性（原样标注 U，不替文档决定）

> 这一节是**独立成节**的：它记录的所有事项都是文档自己标为未定/未决/待核查的。本文**不替它们决定**，也不把它们写成约束。设计 WebUI 时必须原样呈现为"未定"，不得填默认值。

### R-188
- **来源**：docs/models/management/design.md:91；docs/ui/spec-review.md:269
- **约束**：**具体引导方案是 `U` 决策**。原始文档未锁定"loimi 原生新安装如何引导"，UI 不得按"首次访问设置管理员"直接开工——那是一个未经确认的产品决定（注：`docs/ui/bootstrap.md` 记录的是用户已裁定的机制方向，其 §10 仍有 3 项未决，见 R-073）。
- **类别**：文档不确定性（U）
- **违反后果**：把 U 当定稿会让实现建立在未经确认的产品决定上。
- **原文引用**：`具体引导方案作为 U 决策`

### R-189
- **来源**：docs/coverage-adjudication.md:927-940；docs/acceptance.md:215
- **约束**：覆盖裁定的 **§13.1 八项需用户决定**，本文（文档）只写成可判定的问法、不给答案：① 四个待确认缩项（`bridge-interface`、`read-ethers`/宿主全局文件、`dhcp-alternate-port`、`dhcp-luascript`/`dhcp-scriptuser` 的隔离面）；② 差异轴是否收敛为"无差异 + 四类"；③ 必需路径是否就取现有四条；④ 审查独立性门槛（谁有资格署名、最少几人）；⑤ 下游政策归属（报告由谁解释为可发布）；⑥ 保留 option 四类的处置口径（52 的禁配是否接受）；⑦ U 型冲突收敛路径（RFC 1350 勘误）；⑧ 决定的授权范围（谁能签发 `decision_id`、能否覆盖同版本多处删除、是否需要外部登记册、"纯措辞整理也需决定"这一保守代价是否接受）。
- **类别**：文档不确定性（U）
- **违反后果**：设计者替用户回答范围问题，把未决项伪装成已定口径。
- **原文引用**：`下列问题本文只写成可判定的问法，不给答案`

### R-190
- **来源**：docs/coverage-adjudication.md:942-952；docs/acceptance.md:213；docs/capability-matrix.md:184-186
- **约束**：以下**证据状态**必须原样标为"未测，不得外推"：真实 PXE ROM/UEFI/iPXE 固件与真实客户端接受度、真实 relay 硬件与二级 relay 嵌套、真实 NAT、发行版编译配置（DNSSEC/nftset/dbus/conntrack 是否编入）、`--max-tcp-connections` 真满槽、DNSSEC 全部路径、`netascii`、大文件块号回绕、服务端磁盘读失败、IA_PD、SIGHUP/inotify 三档更新通道本身、VLAN/overlay 范围、依赖许可、纯 Rust 数据面可行性、真实内核/性能差分。
- **类别**：文档不确定性（U）
- **违反后果**：未测项被相邻实验外推，UI 显示"已验证"而实际从未跑过。
- **原文引用**：`全部条目的证据轴最多为 source_only`

### R-191
- **来源**：docs/coverage-adjudication.md:950-952；docs/coverage-adjudication.md:36；docs/acceptance.md:188
- **约束**：**demo/原型的限制必须可见**：`.scratch` 被 `.gitignore` 忽略，是**可本地复跑的过程原型，不是仓库资产**；其结论只能作为"这组检查能失败"的证据，不校验覆盖声明为真，不实现任何 DHCP/DNS/TFTP 行为。UI 不得把 demo 当产品证据。
- **类别**：文档不确定性（U）
- **违反后果**：把 demo 当产品实现证据，用户据此判断能力已具备。
- **原文引用**：`它是可本地复跑的过程原型，不是仓库资产`

### R-192
- **来源**：docs/models/resources/design.md:145,362；docs/models/resources/design.md:354-362
- **约束**：**广播域标识在 loimi 内尚无模型支撑，属 U**：角色 claim 以 namespace + 接口存在期为键，但冲突裁决必须额外做广播域校验；"无法判定时返回 `Conflict`/`NeedsCoordination`，不因'不在同一 namespace'就放行"。DHCP 角色并存 / NAK+ACK 仅在隔离 harness 观察（20/20），R-V15–R-V20 **"同样全部未执行"**。
- **类别**：文档不确定性（U）
- **违反后果**：把"设计预期"展示成已验证能力，用户据此排生产变更。
- **原文引用**：`该广播域维度在 loimi 内尚无模型支撑，属 U`

### R-193
- **来源**：docs/models/tls/design.md:205,272-273,221-223
- **约束**：TLS 侧的 U 必须原样标注：ECH 支持状态 **U**；具体 Rust DTLS/QUIC adapters 及扩展支持 **U**；ACME 依赖本身、证书数据库序列化秘密保护/静态备份、真实平台根证书来源、rustls session ticket 实施 **U**；源码 `challenge` 默认 HTTP:80 但唯一实际路径是 DNS-01、`key_type` 是否传入 signing library **未闭合**。
- **类别**：文档不确定性（U）
- **违反后果**：把"schema 里有的选项"当"已支持的能力"，签发流程用错 challenge。
- **原文引用**：`loimi 支持状态 U`

### R-194
- **来源**：docs/models/dns/design.md:36,122,205,214,230
- **约束**：DNS 侧的 U 必须原样标注：`U1` 缓存保真/兼容策略未定（须 fixture 后决定，**不复制某个数字**）；`U6` RFC 6761/7686 判定只针对"未加配置的默认行为"；`U7` stale 与 NXDOMAIN/NODATA 的交互未逐路径确认；`neg_ttl` 不得设默认；`cache-size`/`local-ttl` 等"参考默认 vs 产品默认"未决；"不因参考有开关就宣称 loimi 默认校验 DNSSEC"。
- **类别**：文档不确定性（U）
- **违反后果**：把参考默认当 loimi 默认；把"规范未定"与"我们没测"混写。
- **原文引用**：`loimi 默认采用何种缓存保真/兼容策略，须在这些 fixture 后确定`

### R-195
- **来源**：docs/models/http/design.md:3,143-146；docs/models/applications/design.md:5,171
- **约束**：HTTP/应用侧的 U 必须原样标注：全部验收向量**待执行**，数值只属 fixture、不是用户已选的产品默认；Pingora 0.9.0 的 parser/pool/retry 真实 interface 与默认值未核查；`health_check` 字段未被 `make_peer` 消费；应用示例的业务字段/阈值/存储策略是 `D`（提案），不冒充真实供应商接口或用户已选参数；`RouteKey`/`UsageLedger` 是具名候选 fixture，不是冻结字段。
- **类别**：文档不确定性（U）
- **违反后果**：把 fixture 数值当产品规格；把字段存在当行为已实现。
- **原文引用**：`数值只属于 fixture，不是用户已选的产品默认值`

### R-196
- **来源**：docs/models/protocols/design.md:168,178,207
- **约束**：协议侧**§8 全部数值是"可复现实验起点，不是用户确认的生产参数，也不是 source 默认"**；checksum/GSO/GRO/VLAN 元数据完整度、Rust `recvmsg`/回注/背压真实调度均未验证，属 U；PR-05～14 须实际 Linux adapter 验收。
- **类别**：文档不确定性（U）
- **违反后果**：把候选预算当承诺容量，按未验证元数据能力做产品承诺。
- **原文引用**：`不是用户确认的生产参数，也不是 source 默认`

### R-197
- **来源**：docs/models/extensions/design.md:127,195-203；docs/plugin-design.md:112
- **约束**：扩展侧的 U 必须原样标注：签名算法与 key-store 实现**尚未定型**；Around 没有可直接提取的 verifier，不伪造已选依赖；`DT_NEEDED`/`SONAME`、同路径重开、跨 `cdylib` singleton 解析仍需真实并存探针；`quarantined` 之后的恢复路径未闭合。
- **类别**：文档不确定性（U）
- **违反后果**：把"签名信任"显示为"已实现验签"，用户误信未验证的加载路径。
- **原文引用**：`算法与 key-store 实现尚未定型`

### R-198
- **来源**：docs/models/assistance/design.md:282-291；docs/acceptance.md:297
- **约束**：智能协作侧的 U 必须原样标注：委托/RBAC、双人批准、验证者隔离、host 出口保证、envelope 可判定规则均为 **U**；"host 收到后的模型/URL 外发只有在具名出口控制及独立证据存在时才作阻断结论，否则标为**超出 loimi 已验证范围**"。
- **类别**：文档不确定性（U）
- **违反后果**：UI 声称"已阻断外发"而实际数据已离开控制点。
- **原文引用**：`否则标为超出 loimi 已验证范围`

### R-199
- **来源**：docs/models/diagnostics/design.md:155-157
- **约束**：诊断侧的 U 必须原样标注：metric SQLite 容量/WAL/清理细节、所有 query 的分页/默认、source drop 可观测性的完整补齐位置、所有 direct/offload 计数的重复/重置范围、TAI→展示时间的完整链路、trace 构建与缺失 headers、sysdump 每项失败/秘密字段覆盖、profile Rust 实现、**全部 UI 视图**均未核实。
- **类别**：文档不确定性（U）
- **违反后果**：把"UI 视图已设计"当"已核实"，观测数字的实际含义不明。
- **原文引用**：`这些仍属于完整功能目标`

### R-200
- **来源**：docs/ui/bootstrap.md:141-143
- **约束**：引导侧 3 项未决：密码强度规则最终值（§7 是**建议值**）、是否在设置页提供 TOTP、`reset-bootstrap`/`reset-password` 的具体命令形态与是否需要二次确认。
- **类别**：文档不确定性（U）
- **违反后果**：把建议值当定稿实现，后续改规则要动前后端两处校验与文案。
- **原文引用**：`1. 密码强度规则的最终值（§7 是建议）。`

### R-201
- **来源**：docs/ui/visual-spec.md:163-166
- **约束**：视觉侧 3 项未决：`text-tertiary #858E9A` 在 `raised` 上 4.24:1 的修法（降 raised 还是提文字色）；状态底色对 card 仅 +0.8 分离度不足，建议统一下压到亮度 20–26；浅色主题只做过**单页**验证、未系统化。
- **类别**：文档不确定性（U）
- **违反后果**：未达标对比度进入实现即需返工；浅色主题按单页验证外推会在其他页崩。
- **原文引用**：`**text-tertiary #858E9A 在 raised #282C31 上只有 4.24:1**`

> 〔注，2026-12-05 对比度专项修复后补〕三项未决中**第一项已解决**（`text-tertiary` → `#8A93A0`，对 `raised` 4.52:1）；同一轮另修了本条未列的 `line-strong` 未达 WCAG 1.4.11（`#454B52` → `#71777E`）。剩余两项（状态底色分离度、浅色主题）仍开放。原文未改，见 `visual-spec.md` §9 与 `vsfix-report.md`。

### R-202
- **来源**：docs/adr/0004-separate-models-explicit-composition.md:2；docs/adr/0006-mcp-external-agent-composition.md:2；docs/ui/scope-inventory.md:186,519；docs/design.md:234
- **约束**：以下事项文档明确标为未定/提案，**不得当作已确认**：ADR-0004（自治模型与显式用例组合）与 ADR-0006（MCP 外部 seam）状态为 **`proposed`**，不是 accepted；`foreign` 与 `conflict` 是否合并显示**待定**（现按"合并显示、详情区分"处理，属设计推导）；VLAN/overlay 完整管理范围**待证实**；`capability-matrix` 自身完备性未闭合。（注：原列于此的"尚未核查缺状态词"已由 `data-contract.md` §R3 词表解决，见 R-174 注。）
- **类别**：文档不确定性（U）
- **违反后果**：把 proposed 的 ADR 当已接受的设计前提；把推导当文档要求。
- **原文引用**：`status: proposed`

---

## 九、补录（第二轮核对后补入的遗漏项）

> 本节是完成初版 202 条后，用验收文档提取通道（`A-*` 33 条 + `CAP-*` 11 条）逐条对照正文查漏补入的条目。**编号接续**，类别字段各自独立，统计表已并入。

### R-203
- **来源**：docs/acceptance.md:173,215；docs/models/network/design.md:162
- **约束**：纯 BOOTP（无 option 53）必须产出**单一终态** `Reject(UnsupportedExchangeForm{Bootp})` 与一条诊断事件（含接口存在期、来源 MAC、`exchange_form=Bootp`、判定依据"缺少 option 53"），诊断可按 `exchange_form` 过滤并保留最近 N 条；**67 与 4011 两条 listener 上的"无 option 53"报文必须分别记账**，不得因同名而合并；"有 option 53 但无 magic cookie"的**畸形 DHCP** 与纯 BOOTP 必须是两类不同结论，不得共用同一条。界面不得把它显示为地址应答/启动成功，**也不得静默隐藏**。
- **类别**：状态表达
- **违反后果**：静默丢弃后现场无法判断"为什么这台机器没拿到地址"；或按 DHCP 分支处理发出错误应答；把畸形 DHCP 误报成"纯 BOOTP"，诊断计数与角色判定同时出错。
- **原文引用**：`不得静默丢弃，不得按 DHCP 分支处理`

### R-204
- **来源**：docs/acceptance.md:7-11,209,213
- **约束**：任何"完成"声明必须落在**五个互不替代的阶段**之一并标明是哪个：设计确认 / 技术探针通过 / 功能对等与规范符合 / 迁移验收 / 效率目标通过。技术探针只能标"一条困难路径在某环境可运行"，**禁止**渲染成"该协议族已覆盖"；效率结论必须并列固定的硬件/内核/MTU/offload/拓扑/负载条件。凡无隔离内核/多 netns/真实固件条件的项目必须显示 `未执行`，**不得以编译、单元测试、`--test` 语法校验或模拟替代**。
- **类别**：状态表达
- **违反后果**：单路径探针被当族覆盖、语言或进程数被当性能证据、mock 被当运行验证，验收结论整体伪造。
- **原文引用**：`一条困难路径在隔离环境中编译、通过 verifier 并按预期运行。不代表全产品或某一协议族已经覆盖。`

### R-205
- **来源**：docs/acceptance.md:104；docs/models/resources/design.md:58
- **约束**：链路/接口删除后同名重建必须显示为**新的资源身份/代际**（新 incarnation），**禁止把旧采集数据、旧规则、旧 failover 状态接到新接口上**；`ifindex`/名称/MAC 相同不证明同一对象。无法证明连续性时必须标 `Ambiguous`，旧计划/旧 detach/旧 writer token 不得用于新观测对象。
- **类别**：数据分期
- **违反后果**：旧 ifindex 的指标与规则被显示为对新接口有效，运维对不存在的连续性做判断。
- **原文引用**：`不把旧 ifindex/名称视为同一资源`

### R-206
- **来源**：docs/capability-matrix.md:155
- **约束**：每个固定能力 ID 的覆盖闭合必须能逐 leaf 显示：reference SHA/source、observable behavior、输入/默认/验证错误、规范版本/条款/强度与允许选项、设计目的及其证据、正常协议与显式策略各自预期、参考冲突/替代/上游归属、运行依赖与逐构件许可、loimi owner 与共享资源唯一写入者、模型间翻译条件、各自版本/寿命、实现方式、正常/边界/失败/reload/restart/crash 验收、实际差异与状态。状态只能取四档 `待核查 → 已定义合同 → Rust已实现 → 规范与差分验收通过`，且**规范测试证据与参考差分证据必须并列显示**。
- **类别**：信息层次
- **违反后果**：覆盖退化成"按行打勾"，无法回答某 leaf 究竟缺哪一项证据；源码存在/编译通过/单测通过被当成行为验证。
- **原文引用**：`状态依次为 待核查 → 已定义合同 → Rust已实现 → 规范与差分验收通过`

### R-207
- **来源**：docs/capability-matrix.md:166,168-173
- **约束**：「明确不支持」必须分**三档**显示且不得合并：①**仍待用户确认**（缩减的是可观察能力：`bridge-interface`、`read-ethers`/宿主全局文件、`dhcp-alternate-port`、`dhcp-luascript`/`dhcp-scriptuser` 的脚本隔离面）——"**确认前不计入已覆盖，也不计入缺口豁免**"；②**已登记理由且不减少可观察能力**（`umbrella`、`ipset`/`nftset`/`conntrack`）——理由必须随行显示，并显示"可观察能力未丢失、由 X 承担"；③**覆盖缺口/待归属**`connmark-allowlist` 等——不得显示为豁免。`pid-file`/`log-malloc`/`enable-dbus`/`enable-ubus` 按"不照搬"登记，**不进产品级确认队列**，不得渲染成用户可感知的能力缺口。
- **类别**：状态表达
- **违反后果**：三档合并后待确认项被当已完成、缺口被当豁免；实现载体细节被误当功能缺口，排查方向跑偏。
- **原文引用**：`确认前**不计入已覆盖，也不计入缺口豁免**`

### R-208
- **来源**：docs/capability-matrix.md:171,184；docs/design.md:234
- **约束**：以下"开放项"必须保持**开放显示**，不得静默关闭、不得显示为已解决：VLAN/overlay 范围、全部字段与 endpoint 的 leaf 语义、DHCP/PPPoE/IPv6/NAT 边界、resolved outbound/QUIC 源码及缺失 headers、完整依赖 license、纯 Rust 数据面可行性、真实内核/性能差分、现有生产故障证据、新增各协议处理合同与 fixture 的实现/运行验证。
- **类别**：文档不确定性（U）
- **违反后果**：把开放项当已闭合，用户按不存在的结论规划部署。
- **原文引用**：`本轮仍开放：VLAN/overlay范围、全部字段与endpoint的leaf语义…`

### R-209
- **来源**：docs/capability-matrix.md:149；docs/requirements.md:120
- **约束**：同一操作在 Landscape / dae / dnsmasq 有不同可观察行为时，界面必须**保留各自条件并显示所选模式/改进**，**禁止用同一字段名抹平差异**；参考默认值、兼容模式、loimi 拟选合同三类必须分开显示。与默认行为冲突的必须显示为"须修正"，并同时显示旧行为的过滤/发现控制/迁移用途调查结果；显式策略/兼容选项必须另列意图、作用范围、影响与恢复。
- **类别**：一致性
- **违反后果**：用户按同一命名假设三家参考行为一致，迁移后行为漂移不可解释；"参考如此"被当成"loimi 应如此"。
- **原文引用**：`不能靠统一命名抹掉差异`

### R-210
- **来源**：docs/acceptance.md:296-299；docs/models/assistance/design.md:33
- **约束**：MCP 调用结果必须把四者分开显示：**协议错误 / tool execution error / operation 效果 / 证据 coverage**；**禁止用 Agent 文本或 MCP 通知替代权威状态**。`URI`、`TaskId`、`plan digest`、工具 annotation 与模型确认**都不是独立授权**；授权必须显示为精确 grant（Agent/任务/计划摘要或低风险 envelope/目标/预算/有效期）。应用制作的验证报告必须可定位**同一 candidate digest**，批准后 bytes/dependency 变化必须显示授权**已失效**。
- **类别**：操作安全
- **违反后果**：Agent 自签或模型确认被当授权，高危动作绕过精确批准；验证报告无法定位实际候选。
- **原文引用**：`URI、TaskId、plan digest、工具 annotation 与模型确认都不是独立授权`

### R-211
- **来源**：docs/capability-matrix.md:9,11,13,95
- **约束**：能力适用范围必须可见：L/D 系列与新增 L-LAN 行的网关/透明代理/DNS/网络信息规则**无需 CA**、不依赖流量检查用的终结/协议处理链/动态宿主；但 **DoH、管理入口、HTTP 反向代理仍按原矩阵验收**，不得因独立装配而删除。任意协议扩展**不得显示为"所有协议或密文已支持"**；STARTTLS、DTLS、QUIC 必须分别按各自协议合同显示，不得套一个 HTTP/TLS 总入口。
- **类别**：可发现性
- **违反后果**：无 CA 被显示为故障；协议扩展能力被夸大；四类升级/加密被塞进一个总开关。
- **原文引用**：`DoH、管理入口、HTTP 反向代理等功能仍按原矩阵验收`

### R-212
- **来源**：docs/capability-matrix.md:5；docs/acceptance.md:152,213
- **约束**：UI 上的 `S/I/D/U/N/W` 必须显式标注为**证据等级**，与"是否已实现/是否已验收"分列。`U` 表示**整个能力尚未验证**——某行内已有源码核查或若干合成报文用例，**不得据此降级该行 U 或显示为部分完成**。`W` 只能显示为"该构建、该组合成报文、该内核上观察到"，须带构建标识，**不得显示为 RFC 合规或真实固件/拓扑证据**。
- **类别**：状态表达
- **违反后果**：源码阅读被升级成运行验证；U 被"部分证据"稀释；W 被外推到其他版本/发行版/真实拓扑。
- **原文引用**：`不是 RFC 合规判定，也不是真实固件/真实拓扑证据`

---

## 统计

### 按类别

| 类别 | 条数 | 编号范围 |
| --- | ---: | --- |
| 一、状态表达 | 39 | R-001 – R-039 |
| 二、操作安全 | 36 | R-040 – R-075 |
| 三、信息层次 | 33 | R-076 – R-108 |
| 四、一致性与唯一性 | 17 | R-109 – R-125 |
| 五、数据分期与不可压平 | 29 | R-126 – R-154 |
| 六、可发现性与导航 | 20 | R-155 – R-174 |
| 七、性能与规模 | 13 | R-175 – R-187 |
| 八、文档自身的不确定性（U） | 15 | R-188 – R-202 |
| **正文八类合计** | **202** | |
| 九、补录（第二轮查漏） | 10 | R-203 – R-212 |
| └ 状态表达 | 4 | R-203、R-204、R-207、R-212 |
| └ 操作安全 | 1 | R-210 |
| └ 信息层次 | 1 | R-206 |
| └ 一致性 | 1 | R-209 |
| └ 数据分期 | 1 | R-205 |
| └ 可发现性 | 1 | R-211 |
| └ 文档不确定性（U） | 1 | R-208 |
| **全文合计** | **212** | R-001 – R-212 |

### 按来源文档覆盖（实测：按条目的「来源」行统计，一条可引多份）

| 文档 | 被引条目数 |
| --- | ---: |
| docs/runtime-composition.md | 37 |
| docs/acceptance.md | 37 |
| docs/ui/scope-inventory.md | 35 |
| docs/models/management/design.md | 22 |
| docs/models/network/design.md | 20 |
| docs/coverage-adjudication.md | 19 |
| docs/design.md | 17 |
| docs/models/tls/design.md | 14 |
| docs/capability-matrix.md | 14 |
| docs/ui/information-architecture.md | 14 |
| docs/models/resources/design.md | 11 |
| docs/requirements.md | 11 |
| docs/models/assistance/design.md | 11 |
| docs/ui/data-contract.md | 9 |
| docs/models/http/design.md | 9 |
| docs/models/egress/design.md | 8 |
| docs/models/applications/design.md | 8 |
| docs/models/diagnostics/design.md | 8 |
| docs/models/dns/design.md | 8 |
| docs/ui/declarative-model.md | 7 |
| docs/model-map.md | 7 |
| docs/models/protocols/design.md | 7 |
| docs/models/extensions/design.md | 6 |
| docs/ui/visual-spec.md | 6 |
| docs/ui/design-gaps.md | 6 |
| docs/protocol-processing.md | 4 |
| docs/plugin-design.md | 4 |
| docs/ui/spec-review.md | 4 |
| docs/documentation-audit.md | 3 |
| docs/adr/0006 | 2 |
| docs/ui/bootstrap.md | 2 |
| docs/design-evolution.md | 2 |
| docs/models/tls/GLOSSARY.md、docs/models/applications/GLOSSARY.md、docs/models/http/GLOSSARY.md、GLOSSARY-MAP.md、docs/adr/0001、docs/adr/0002、docs/adr/0004 | 各 1 |
| **去重后引用文件数** | **39** |

**读过的文档与覆盖口径**（三种计数不可混用）：

| 计数 | 数值 | 口径 |
| --- | ---: | --- |
| 纳入提取范围的文档 | **53** | `docs/` 顶层 11 + 模型 `design.md` 12 + 模型 `GLOSSARY.md` 12 + `docs/ui/*.md` 9（不含本文）+ ADR 6 + 根 `README.md`/`GLOSSARY.md`/`GLOSSARY-MAP.md` 3 |
| 被引用的文档 | **39** | 本文 `来源` 行里实际出现过的文件（见上表）；其余 14 份为"读过但无独立 UI 约束"或仅作交叉理解 |
| 被引用条目数 | **212** | 每条至少 1 个 `文件:行号`；共 337 个引用 |

其中主提取者逐字通读约 25 份（含 991 行的 `coverage-adjudication.md` 与 8 份模型设计），其余由六条提取通道分读，引文与行号经机器核验。

**没读的**：`docs/ui/view-inventory.md`（本文成文期间由并行的其他 agent 新建，不是本文的上游依据，也未被引用）；`docs/research/` 下 20 份（源码核查与实验记录，属证据层而非需求层；本文只在引用「W 实测」结论时透过 `acceptance.md` / `capability-matrix.md` 的转引间接使用，未直接引其行号）；`ROADMAP.md`（阶段计划，未含对 UI 的新约束）。

### 特别关注项的落地位置

| 题目要求的关注点 | 对应条目 |
| --- | --- |
| 不可压平的信息（`applied` vs `actual`、`disabled` vs 默认关闭 vs `unsupported`） | R-001、R-003、R-005、R-010、R-146、R-147；`applied` 第三形态 R-003 |
| 禁止的聚合（跨协议会话数、单一健康分） | R-012、R-126、R-127、R-128、R-129、R-130、R-137、R-149、R-150 |
| 操作安全边界（不能一键、必须确认/证据入口） | R-040 – R-058、R-060、R-063、R-069、R-071、R-073 |
| `unknown` 的地位 | R-002、R-007、R-053、R-104、R-164、R-053；不得等同未执行 R-002、R-148 |
| 热切换合同四模式 | R-082（descriptor 必须列四模式）、R-143、R-144、R-145；IA 六段式 R-089 同族（docs/ui/information-architecture.md:133） |
| operation 的独立性 | R-076、R-077、R-092、R-124 |
| bootstrap 的特殊性 | R-073、R-200 |
| 资源六态 | R-008、R-009、R-065、R-081、R-192 |
| 完成状态五阶段（不得一个"已通过"概括） | R-204 |
| 接口/链路同名重建 = 新身份 | R-205 |
| leaf 级覆盖闭合与四档状态 | R-206 |
| 「明确不支持」三档 + 开放项保持开放 | R-207、R-208 |
| 参考差异不得用同名抹平 | R-209 |
| MCP/Agent 结果四分、授权非 URI | R-210、R-172 |
| 证据等级 S/I/D/U/N/W 与 W 的限定 | R-212、R-119、R-152 |

---

## 附：本文的三条自我限制

1. **不设计 UI。** 全文没有一条给出布局、控件、页面或交互方案；凡涉及呈现方式的表述都停在"必须能区分/必须可追到/必须可查询"这一层。
2. **不引用设计稿。** 所有出处都是设计文档的行号；`docs/ui/design-gaps.md` 只以其"实测…"作为违反后果的证据被引用。
3. **不替文档做决定。** 第八节 15 条与正文中标注"未决/待定/推导"的条目一律原样保留。凡本文出现"〔设计推导〕"字样，均表示该结论由原文推出而非原文断言，设计时须另行确认。

---

## v0.8.0 改判（用户指令覆盖）

**本节是 2026-12-18 追加的改判记录，不改写上文 1692 行的原文与引文**（保持提取产物的可追溯性）。v0.8.0 完整重构的用户指令优先于旧文档条款；下列条款的旧裁定**已被覆盖**，以本节为准。其余条款继续有效（见本节末「仍有效的旧条款」）。

### 1. 被覆盖的条款与现行裁定

| 条款 | 旧约束（原文摘要） | 覆盖理由 | v0.8.0 现行裁定 |
| --- | --- | --- | --- |
| **R-175** | 单页高度 ≤1200；超出必须分层；同时首屏必须给完整信息概览；修复顺序固定（数字格式 → 导航/面包屑 → 域区分 → 设备模型 → Tab 分层） | 用户硬要求 2/3/6：每个视图 3–5 个操作者问题在 1440×900 首屏可答；不以耗时/工程量降标准 | **单页高度上限 ≤1200 保留**；「首屏完整概览」改为**每视图 3–5 个操作者问题在 1440×900 判定视口首屏不滚动可答**（`data-q` 键，见 [`view-design.md`](./view-design.md)）；修复顺序旧清单作废，按 39 视图逐项重设计 |
| **R-176** | 组件库重心在高密度可筛选表格 + 统一详情抽屉 + 统一状态列（39/62 列表-详情，图形/矩阵仅 9 条）；**不做**通用图表框架、仪表盘画布、自由布局面板；P0 = 数据表/抽屉/状态单元/表单/operation 时间线 | 用户硬要求 5：撤销「不做通用图表框架 / 不值得重型可视化」；撤销「图形是第二编码」；不以表格为默认呈现 | **整体撤销**。现行：图表/拓扑/时间线/矩阵/栅格（Canvas 2D / WebGL2 手写）为结构、趋势、分布、关系、异常的首选；**表格只用于逐行逐列精确查值或字段对比**；精确值一步可达（数据表/抽屉/浮层）；图形须比表格多给可判读洞察；证据档、缺口与降级显式（[`visual-spec.md`](./visual-spec.md) §6–§7、[`information-architecture.md`](./information-architecture.md) §5） |
| **R-177** | 每屏非正常色点 ≤3；**每屏恰一个 primary**；每屏 KPI ≤3；每屏一个视觉焦点；页面底部留白 28–40、卡片间距 32 不得压缩 | 用户硬要求 3/4：旧标准是下限，审查还看信息密度、视觉表达、操作流畅度；更多信息、更少解释性文字 | **上限保留**：强标记 ≤3、**主按钮 ≤1**（由「恰一个」改为「至多一个；有阶段转换时恰一个，纯只读屏为 0」）、KPI ≤3、视觉焦点 1、独立主体 ≤4；留白改为页底 32、卡间距 20、区块 20（令牌见 [`visual-spec.md`](./visual-spec.md) §5）；新增每屏 3–5 个操作者问题首屏可答、图表优先与文案预算 |
| **R-160** | 路由与模式：A 对象 `/<domain>/<collection>/<id>`；B 能力 `/model/<model>/<capability_id>?scope=`；operation `/operations/<id>`；模式 `?mode=operator|model`；模式开关在顶栏 | 用户硬要求 1/5：重写不保留旧路由与兼容层；39 视图为唯一设计面 | **撤销 A/B 双域与 `?mode=`**。现行：12 个域 + 门禁、39 个规范路由（[`information-architecture.md`](./information-architecture.md) §1–§3）；能力详情 `/runtime/capabilities/{id}`、operation 详情 `/runtime/operations/{id}`；`/` 与域根重定向；旧路由不再存在 |
| **R-161** | 导航四件：侧栏当前项高亮、多层级面包屑、H1/H2 层级、浏览器标签标题 | 未被撤销；v0.8.0 重新落位 | **保留并沿用**：rail 当前域 `aria-current`、域标签栏当前视图 `aria-current`、`nav[data-breadcrumb]`、`h1[data-page-title]` + `h2`、`<视图标题> · loimi` 标题 |
| **R-162** | 运维域与模型域视觉可区分；两侧都有顶部模式指示器；A `#7FA8F0` / B `#4FD1C5`；禁止按域更换状态色 | 用户硬要求 5 + 重写：双域撤销；旧强调色整体作废 | **撤销模式指示器与双域强调色**。现行只有一个强调色（深 `#6FD3F2` / 浅 `#0E6C85`）；域识别靠 rail 当前项、域标签栏、面包屑、图标；**禁止按域更换状态色**仍有效 |
| **R-163** | 递归 DNS 与权威 DNS 是独立页面；设备列表不得有 Trusted/Ordinary 分类 | 未被撤销 | **保留**：`/dns/views` 与 `/dns/authoritative` 是两个视图；租约/设备列表不设 Trusted/Ordinary |
| **R-173** | 四项未决：A 二级项收敛；`/runtime/capabilities` 与 `/model/composition` 关系；总览「哪些能力关着」；移动/窄屏只读 | A/B 撤销；v0.8.0 设计面确定 | ①随 A/B 撤销关闭；②`/model/composition` 不存在，运行组合为 `/runtime/composition`（gap 视图），能力详情为 `/runtime/capabilities/{id}`；③总览回答 4 个问题（`attention`/`pulse`/`last-change`/`freshness`），不设全局健康分；④<1024 降级只读沿用（`design-framework.md` R-29） |
| **R-183** | 间距 4–40；页边距 24、卡内距 24、卡间距 32、区块 24；表头 32、导航 40/32；页面宽 1440（响应式 1024）；卡片零描边 | 旧值被 v0.8.0 令牌整体替换 | **部分覆盖**：间距改为 4–64；页边距 28、卡内距 20、卡间距 20、区块 20、页底 32；行高 44/36/52、表头 32、导航 40/32、页面宽 1440/1024、判定视口 1440×900 **保留**；「卡片零描边」改为「层级靠表面色差；浅色 `canvas→card` 8.35 需 1px `line` 补强」（[`visual-spec.md`](./visual-spec.md) §1.2、§5） |
| **R-186** | 必须新增 6 个组件：`Breadcrumb`、`ModeIndicator`、`TabGroup`/`TabPanel`、`HostnameCell`、`Number`、`AnchorNav` | 组件库整体重写；`ModeIndicator` 随双域撤销 | **`ModeIndicator` 撤销**；其余以 v0.8.0 组件等价实现：`nav[data-breadcrumb]`、`DomainTabs` + 视图路由（不靠 `TabPanel`）、紧凑 `list-row`/`KeyValue`、`fmt.rs` 统一格式化（`Number`）、无独立 `AnchorNav`（页内区块 + 单页 ≤1200） |
| **R-124** | 两套视图隔离导航路径与默认视角；稳定 URL + 双向深链；模式进 URL（`?mode=`）；operation 地址两侧相同 | A/B 撤销 | **部分保留**：稳定 URL、深链、`operation` 唯一身份地址 `/runtime/operations/{id}` 保留；`?mode=` 与「两侧各有入口」撤销 |
| **R-111 / R-112** | 两套视图功能重叠、同一写路径、读同一管理 seam；A 的按钮在 B 有等价入口 | A/B 撤销 | **保留实质**：同一管理 seam、同一写路径（`plan → apply` + operation 账本）、同一状态词表；「A 的按钮在 B 走哪条路径」的验收问题随 B 树撤销改为「同一能力在能力详情与所属域视图显示同一状态」 |
| **R-157 / R-158** | A 树按任务域、侧栏只显示组名、组内子项在域内标签栏；B 树按模型→能力、默认展开、禁止任务化措辞掩盖能力 ID 与 scope | 现行 12 域 + 39 视图 | **保留任务域导航与域内标签栏**；**能力 ID 与 scope 仍须可见**（能力目录 `/runtime/capabilities` 与详情 `/runtime/capabilities/{id}`）；B 树撤销 |
| **R-159** | `/overview` 固定三块且顺序不可变：要处理什么 / 哪些能力关着 / 最近发生了什么 | 用户硬要求 4：更多信息、更少解释性文字；每视图 3–5 个操作者问题 | **改为 4 个操作者问题**：`attention`（现在有什么必须由我决定）、`pulse`（网关、采样与代理此刻是否在运行）、`last-change`（最近一次变更的结果）、`freshness`（哪些证据已过期或未观察）；不设「哪些能力关着」聚合，不设全局健康分 |
| **R-201** | 视觉侧 3 项未决（`text-tertiary` 对比度、状态底色分离度、浅色主题） | 已在旧轮关闭；v0.8.0 重算 | **全部关闭**：v0.8.0 新色板按同一公式重算（[`visual-spec.md`](./visual-spec.md) §2–§3）；浅色与深色同为基线 |
| **R-205 / 离线** | 渲染目标 I/II、离线等级 L0–L4、离线包可见性（`view-inventory.md`） | 用户硬要求 2/6；离线/离线包未实现 | **不是 v0.8.0 的现行 IA**：离线与离线包能力未实现，不主张；`<1024` 降级只读保留；渲染目标声明不适用（单一 CSR 形态） |

### 2. 仍有效的旧条款（下限，不得降低）

- **对比度**：正文与元信息 ≥4.5:1、主文本 ≥12:1、非文本 ≥3:1、主按钮文字 ≥4.5:1；图表色对 canvas/card/inset ≥4.5:1（R-178、R-201 的已关闭结论继续以 [`visual-spec.md`](./visual-spec.md) §0 为准）。
- **12px 字号下限**与 5 档字号（24/22/15/13/12）。
- **相邻表面 Δ≥8**（方向由主题定义；v0.8.0 新色板为深 9.51/9.79/11.58、浅 12.21/8.35/15.77）。
- **强标记 ≤3 / 屏**、**主按钮 ≤1**、**KPI ≤3**、**视觉焦点 1**、**独立主体 ≤4**。
- **判定视口 1440×900**；**单页高度 ≤1200**。
- **证据四档**（直接观察 / 确定性推导 / 推断 / 示意（非事实））与**证据不得仅靠颜色**。
- **L1 12 词表**（`data-contract.md` §R3）与**状态不得仅以颜色编码**。
- **不伪造数据**：未观察显示 `未观察`，不补零、不插值、不编造对端/能力运行态。
- **<1024 降级只读**：写入口禁用并具名 `[data-readonly-reason]`；不新增视图、不声明 <1024 布局基线。
- **不压平 / 不虚构所有者 / 变更有账本 / 未知有出路 / 缺口显式 / 恢复双路径**（P-1–P-10、R-001–R-154 的实质约束）。
- **无第三方请求**、同源 `/api/*`、Cookie 会话 + CSRF、引导 token 一次性语义（见 [`bootstrap.md`](./bootstrap.md)）。

### 3. 说明

- 本节不改变 62 个能力 ID 的分母，也不改写能力矩阵；它只记录**旧 UI 条款被用户指令覆盖**的部分。
- 逐视图的现行设计（问题、首屏键、状态、端点、能力）见 [`view-design.md`](./view-design.md)；逐能力覆盖见 [`capability-ledger.md`](./capability-ledger.md)。
- 旧条款中涉及旧颜色、旧布局、旧路由、旧组件、双域与表格优先的具体取值，均以 [`visual-spec.md`](./visual-spec.md) 与 [`information-architecture.md`](./information-architecture.md) 为现行唯一来源。
- **验收证据待集成验证后填写（由 lead 记录真实命令与结果）**；本节不预填任何测试结果。
