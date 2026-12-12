# 代理组、选择策略、健康检查与自定义路由规则：dae 能力盘点与 Loimi 覆盖度

研究日期：2026-12-11 UTC。本文回答一个问题：**dae 的组/选择/健康/规则到底有多丰富，Loimi 设计覆盖到什么程度，哪些是真实缺口。**

固定只读源码为 dae `460cec77f4365abfd9ea6fae04b66466dd4861cb`（`git status --short` 空，与[能力矩阵](../capability-matrix.md#L22)固定 SHA 一致）；Loimi 侧读 `1bd4c0a6e7409fc5040a7113b99bef2597dc2437` 的文档与 `crates/loimi-core/src/config.rs`。本文**只做静态源码与文档阅读**：未编译、未启动 dae、未抓包、未执行任何探针或选择；`dae` 的两个 headers submodule 仍未初始化，不影响本文引用的 Go 路径。

**证据等级**（沿用本仓惯例）：`[P]` 一手已验证——本文实际打开并读到原文（dae 固定 checkout 的源码行、Loimi 本仓文档行）；`[S]` 需跨文件推断或依赖他人转述；`[U]` 未验证（明确说明未验证的是什么）。`[P]` 只证明"该行代码/该段文字如此写"，**不证明运行通过，也不证明 Loimi 已实现**。

**本文未验证的内容（[U]）**：①没有运行 dae，因此"探针每 cycle 跑 4 个""阈值 1/3/10/50""tolerance 判定式"全部是**读代码得出的静态结论**，它们的实际触发条件（例如 `check()` 的 2 次重试与 `markUnavailable` 的计数器如何相互作用）没有实测；②没有做 dae 与 Loimi 的差分测试——Loimi 侧连产品代码都没有（`crates/loimi-core/src/config.rs` 无出口字段），差分无从谈起；③Loimi 侧被本文当作"设计"引用的 `DnsRule`（[dns/design.md:163](<../models/dns/design.md#L163>)）本身也只是"D 候选语义"，不是已定稿合同；④`docs/models/egress/design.md` 的 16 条 `EG-*` 向量无一执行，本文只核对了它们"是否给出具名可观察输出"这一形式属性。

---

## 0. 你的前提：三条全对，但第三条要往下再挖一层

| 你的陈述 | 核实结果 | 补充 |
| --- | --- | --- |
| `crates/loimi-core/src/` 无 egress/proxy/outbound/group 模块 | **成立** [P] | 该目录只有 `config.rs`、`dns.rs`、`error.rs`、`lan/`、`lib.rs`、`network.rs`、`network_config.rs`、`observation.rs`、`status.rs` |
| `config.rs` grep `egress｜proxy｜node｜subscription｜outbound｜group` 无命中 | **成立，且比你说的更彻底** [P] | 逐词单独 grep 全部为 0；大小写不敏感也全为 0；连 `routing`/`rule` 也是 0。`Config` 只有五个字段 `version/management/dns/network/lan`（[config.rs:9-17](/home/vcup/projects/loimi/crates/loimi-core/src/config.rs#L9-L17)） |
| `docs/models/egress/design.md` 存在 250 行，含 §1.1/§1.2/§1.3/§4.1/§5.2 与"不存在一把通用 pool key" | **成立** [P] | §1.1 在 L11、§1.2 在 L21、§1.3 在 L29、§4.1 在 L111、§5.2 在 L166（[design.md:166](<../models/egress/design.md#L166>)）；文件恰好 250 行 |

**需要修正的一处框架**：不能说"设计文档已覆盖 §1.1，所以组能力属 A 类待实现"。`design.md` 的 §1 几乎全是 **F（参考事实）**——`F1`–`F12` 一共 12 条在描述 dae 怎么做的；真正承接成 Loimi 合同的 **D** 段落一共 9 段（L19/L27/L33/L45/L81/L107/L138/L151/L168），分别落在 `SelectionResult`、健康记录字段、三种「粘住」、Provider/Node/Group 状态、`ChannelDescriptor`、模块深度检验、UDP association 状态机、UDP 归属可知范围与 `ReuseIdentity` 上；另有 §2.2 的失败分类表与 §3 的 8 步主路径属同类承接。**没有一段 D 承接"组策略枚举""过滤表达式""探针配置""规则语言"**。所以真实缺口比"待实现"更靠前：**部分是"没设计"，不是"设计好了没写代码"**。

三条需要更正的技术细节（不影响你的结论，但影响对照表的准确性）：

1. `dip`/`dport` **不是匹配器名字**，而是别名：优化器在 lowering 之前把它们改写成 `ip`/`port`（[optimizer.go:48-56](/home/vcup/projects/dae/component/routing/optimizer.go#L48-L56)），注册表里只有 `ip`/`port`（[routing.go:16-29](/home/vcup/projects/dae/common/consts/routing.go#L16-L29)）。
2. `regex` 不是匹配器，是 `domain()` 的**参数 key**（同 `suffix`/`keyword`/`full`），默认无 key 即 `suffix`（[routing.go:10-14](/home/vcup/projects/dae/common/consts/routing.go#L10-L14)、[optimizer.go:57-62](/home/vcup/projects/dae/component/routing/optimizer.go#L57-L62)）。
3. `qname`/`qtype`/`upstream` 只存在于 **DNS 请求/响应路由**，不参与流量路由（[request_routing.go:39-40](/home/vcup/projects/dae/component/dns/request_routing.go#L39-L40)、[response_routing.go:43-46](/home/vcup/projects/dae/component/dns/response_routing.go#L43-L46)）。

---

## 1. 能力对照表

| 能力 | dae 实现位置 | dae 语义摘要 | Loimi 设计覆盖 | 缺口分类 |
| --- | --- | --- | --- | --- |
| 组策略枚举 | [dialer_selection_policy.go:21-82](/home/vcup/projects/dae/component/outbound/dialer_selection_policy.go#L21-L82)、[dialer.go:24-39](/home/vcup/projects/dae/common/consts/dialer.go#L24-L39) | 六种：`random`/`min`/`min_avg10`/`min_moving_avg` 无参；`fixed(n)` 必须恰一个裸整数；`select([n])` 可省参默认 0；`policy` 字段 `required`，无默认值 | 仅以 F1 罗列 dae 支持哪些（[design.md:13](<../models/egress/design.md#L13>)）；D 段只要求"保留显式 pin/单节点兼容行为"（L19），未规定 Loimi 支持哪几种、默认值、越界错误 | **B** |
| 策略运行时分支与边界 | [dialer_group.go:710-781](/home/vcup/projects/dae/component/outbound/dialer_group.go#L710-L781) | random → 均匀随机；fixed → 忽略 health 与 excluded，越界报错；select → 按 TCP/UDP 槽取运行时索引；min\* → 取排序延迟最小 | 无对应合同；EG-02 只覆盖"fixed/select 遇 unhealthy 与硬约束"，未覆盖越界、两槽、空组 | **B** |
| 单节点可用性下限 | [dialer_group.go:697-706](/home/vcup/projects/dae/component/outbound/dialer_group.go#L697-L706)、[dialer_group.go:330-335](/home/vcup/projects/dae/component/outbound/dialer_group.go#L330-L335) | 自动策略在全无健康候选且组只有 1 个成员时，强制按 `fixed(0)` 选它，上报延迟固定 `Timeout`(=10s) | EG-03 明确要求该兼容行为且要求标"未证实健康"（[design.md:195](<../models/egress/design.md#L195>)） | **A** |
| 跨地址族回退 | [dialer_group.go:685-693](/home/vcup/projects/dae/component/outbound/dialer_group.go#L685-L693) | `strictIpVersion=false` 时翻转到另一 family 再选一次；注释明确不得因此绕过单节点下限 | F3 一句"宽松 family 可换、严格不走"（L17）+ EG-08 要求逐候选重验约束（L200） | **A** |
| 过滤表达式 | [filter.go:229-327](/home/vcup/projects/dae/component/outbound/filter.go#L229-L327) | 输入域只有 `name`/`subtag`；`name` 支持 `regex`/`keyword`/无 key 全等，`subtag` 支持 `regex`/全等；**函数内参数 OR**（L246/284 注释）、**函数间 AND**（L240）、**过滤行之间 OR**（L342 `// Hit any`）；无 filter 纳入全部（L230-233） | 仅 F1 一句话描述（L13）；D 段完全没有承接，无配置面、无输入域定义、无组合优先级 | **B**（描述）/ 配置面 **C** |
| 首个命中行 annotation | [filter.go:329-360](/home/vcup/projects/dae/component/outbound/filter.go#L329-L360) | 逐行顺序试，命中行即带上该行的 annotation 并 `continue nextDialerLoop`（L348-356），后续行不再参与 | 仅 F1 半句"首个命中行的 annotation 生效"（L13），无 Loimi 合同 | **B** |
| `add_latency` 注入 | [annotation.go:15-41](/home/vcup/projects/dae/component/outbound/dialer/annotation.go#L15-L41)、[alive_dialer_set.go:76-80](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L76-L80) | 唯一 annotation key；**只有第一个 `add_latency` 生效**（L33-35，且 0 视为未设）；未知 key 报错 | F3 一句"ranking 带 `add_latency` offset"（L17）；未规定"首次生效"、未规定它也是 data-UDP 唯一排序权重 | **B** |
| 六健康域 | [health_domain.go:10-143](/home/vcup/projects/dae/component/outbound/dialer/health_domain.go#L10-L143)、[connectivity_check.go:161-183](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L161-L183) | `TCP / DNS-UDP / data-UDP × IPv4/IPv6`；TCP DNS 与普通 TCP 共用 collection（[dialer.go:301-302](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L301-L302)）；UDP 拆成 DNS 与 data 两个独立域 | F4 完整覆盖六域与借用次序（L23），D 段给出健康记录字段与状态枚举（L27），EG-01/EG-12 给出可观察输出 | **A** |
| 探针配置与默认 | [config.go:27-31](/home/vcup/projects/dae/config/config.go#L27-L31)、[config.go:109-113](/home/vcup/projects/dae/config/config.go#L109-L113) | 全局 5 项：`tcp_check_url`（URL + 字面 IP 列表）、`tcp_check_http_method`（HEAD）、`udp_check_dns`（host:port + IP 列表）、`check_interval`（30s）、`check_tolerance`（0）；组可覆盖同名 5 项 | F12 只列默认值并声明"不在此指定 Loimi 新默认"（[design.md:187](<../models/egress/design.md#L187>)）；egress 文档 `tcp_check_url`/`udp_check_dns` 出现 **0 次** | **C**（配置面） |
| 组级探针覆盖语义 | [control_plane_parse.go:36-64](/home/vcup/projects/dae/control/control_plane_parse.go#L36-L64) | 逐字段覆盖；`CheckInterval`/`CheckTolerance` 仅当 `!= 0` 时覆盖（L51-58）——**因此 `check_tolerance: 0` 无法覆盖非零全局值**，且覆盖会克隆每个 dialer（[control_plane.go:704-717](/home/vcup/projects/dae/control/control_plane.go#L704-L717)） | 无任何承接，`check_tolerance` 在 egress 文档仅作为 F12 默认值出现 | **C** |
| 探针调度与失败阈值 | [connectivity_check.go:663-774](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L663-L774)、[connectivity_check.go:1159-1180](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L1159-L1180) | 每 cycle 跑 4 个探针（TCP4/TCP6/DNS-UDP4/DNS-UDP6）；data-UDP 无探针，只由真实流量驱动；连续失败阈值：默认 1、UDP 探针 3、TCP 流量 10、UDP 流量 50；每次探针最多重试 2 次；组最小检查间隔 = min(dialer interval)，下限 2s，空组 30s（[dialer_group.go:508-522](/home/vcup/projects/dae/component/outbound/dialer_group.go#L508-L522)） | F5 只覆盖"探针设施失败不惩罚节点"与"过期通知不吃掉新成功"；阈值、调度、2s 下限、空组默认均无 | **B/C** |
| alive set 更新语义 | [alive_dialer_set.go:313-644](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L313-L644) | 收到通知先回读 dialer 当前状态，过时 bool 被忽略（L348-360）；alive 追加 / dead 交换删除；最佳变化与 tolerance 判定（L461-476）；`calcMinLatency` 复算（L579-597） | F5 一句"重新读当前状态"（L25） + D 段字段（L27）+ EG-12 可观察输出（L204） | **A**（语义）/ **B**（tolerance 算术） |
| data-UDP 借用与惩罚 | [connectivity_check.go:264-310](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L264-L310) | data-UDP 无自身延迟，借用同族 DNS-UDP 的延迟并叠加大者惩罚；alive 仍只由真实 UDP 流量驱动 | F4 覆盖借用次序（L23）、EG-01 要求标 `BorrowedAdmission` 且不声称 data-UDP 成功（L193） | **A** |
| 延迟排序算术 | [alive_dialer_set.go:398](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L398)（另见 L456/L550/L629）、[connectivity_check.go:1234](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L1234)、[latencies_n.go:67-75](/home/vcup/projects/dae/component/outbound/dialer/latencies_n.go#L67-L75) | `sorting = 策略指标 + add_latency`；`min`=最近一次；`min_avg10`=最近≤10 次均值（**除以实际样本数**）；`min_moving_avg`=`(旧均值+新值)/2` 指数平滑 | F3 一句"带 offset 与 tolerance"（L17）；无公式、无 tie-break、无 "avg 除以实际样本数" | **B** |
| tolerance 判定 | [alive_dialer_set.go:461-463](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L461-L463)、[alive_dialer_set.go:591-596](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L591-L596) | 仅当 `新 <= 旧 && (旧 < tolerance 或 新 <= 旧 - tolerance)` 才换最佳；即"旧值本身低于容差"时容差失效、任何更优都换 | 只有 F12 的默认值 0；无判定式 | **B** |
| 运行时 select/pin | [dialer_group.go:339-506](/home/vcup/projects/dae/component/outbound/dialer_group.go#L339-L506)、[handlers_groups.go:187-235](/home/vcup/projects/dae/component/nativeapi/handlers_groups.go#L187-L235) | TCP/UDP 两槽同一不可变快照 + revision；可单槽或双槽原子切换；pin 只对 random/min\* 生效（`SupportsOverride`，[dialer.go:50-60](/home/vcup/projects/dae/common/consts/dialer.go#L50-L60)）；reload 清回配置索引 | F2（L15）+ §4.1 Group 行（L121）+ EG-02/EG-05 可观察输出（L194/L197） | **A** |
| **路由规则语法** | [routing.go:10-29](/home/vcup/projects/dae/common/consts/routing.go#L10-L29)、[routing_matcher_builder.go:201-225](/home/vcup/projects/dae/control/routing_matcher_builder.go#L201-L225) | 匹配器：`domain`(suffix/keyword/regex/full)、`ip`、`sip`、`port`、`sport`、`l4proto`、`ipversion`、`mac`、`pname`、`dscp`；DNS 另有 `qname`/`qtype`/`upstream`；`!` 取反；`&&` 合取；裸值函数拒绝具名参数（[function_parser.go:52-65](/home/vcup/projects/dae/component/routing/function_parser.go#L52-L65)） | **零落点**：网络模型只有术语"网络规则"一句（[GLOSSARY.md:40](<../models/network/GLOSSARY.md#L40>)）；`docs/models/` 下 `qname`/`pname`/`l4proto`/`dscp` 零命中；无任何匹配器清单 | **C** |
| 规则求值顺序与 must 三态 | [tproxy.c:1885-1955](/home/vcup/projects/dae/control/kern/tproxy.c#L1885-L1955)、[patch.go:71-95](/home/vcup/projects/dae/config/patch.go#L71-L95)、[routing_matcher_userspace.go:311-322](/home/vcup/projects/dae/control/routing_matcher_userspace.go#L311-L322) | 首个命中行即出结果；`must_rules` **只置位 must 并继续匹配**（tproxy.c L1918-1919；userspace L311-313）；`X(must)`/`must_X` = 命中即停但豁免 DNS 接管；DNS 查询在非 must 时被改投控制面（L1924-1936） | 一句"规则顺序、must/mark 与 DNS 特例按原能力保留"（[network/design.md:229](<../models/network/design.md#L229>)）——无定义、无向量 | **B** |
| outbound `mark` | [matcher_builder.go:104-130](/home/vcup/projects/dae/component/routing/matcher_builder.go#L104-L130)、[routing.md:161-181](/home/vcup/projects/dae/docs/en/configuration/routing.md#L161-L181) | 出口可带 `mark: 0x800` 写 fwmark，供 ip rule 分流；与 must 参数并列解析，其它参数报错 | 同上，仅"保留"一句；D-MARK-01 讲的是内部 mark 布局，不是用户可写 mark | **B/C** |
| fallback 与规则数上限 | [routing_matcher_builder.go:702-725](/home/vcup/projects/dae/control/routing_matcher_builder.go#L702-L725)、[routing_matcher_builder.go:1013-1016](/home/vcup/projects/dae/control/routing_matcher_builder.go#L1013-L1016)、[ebpf.go:57](/home/vcup/projects/dae/common/consts/ebpf.go#L57) | fallback 必须最后一条（否则构建失败）；规则数上限 `MaxMatchSetLen = 32×32 = 1024`；自定义出口上限 `0xFB = 251`（[control_plane.go:737-748](/home/vcup/projects/dae/control/control_plane.go#L737-L748)） | 无 | **C** |
| 负号规则不可合并 | [optimizer.go:84-113](/home/vcup/projects/dae/component/routing/optimizer.go#L84-L113)、[routing.md:249-261](/home/vcup/projects/dae/docs/en/configuration/routing.md#L249-L261) | 只有单函数且非取反的同出口规则才合并；`!f(a)->X OR !f(b)->X ≠ !f(a,b)->X` | 无（Loimi 没有优化器概念，也没有"合并改变语义"的合同） | **C** |
| 内外一致（run/validate 同源） | [routing_matcher_builder.go:197-200](/home/vcup/projects/dae/control/routing_matcher_builder.go#L197-L200)、[routing_matcher_builder.go:290-295](/home/vcup/projects/dae/control/routing_matcher_builder.go#L290-L295) | 一份 `registerRoutingProgramParsers` 同时装到运行与校验两条路径，注释写明"任何新函数必须加在这里，否则 validate 会接受 run 拒绝的配置" | 无；能力矩阵把"parser/optimizer 等价逐条验"列为义务（[capability-matrix.md:78](<../capability-matrix.md#L78>)），无设计 | **B**（义务）/ **C**（设计） |
| 组内成员索引稳定性 | [filter.go:159-197](/home/vcup/projects/dae/component/outbound/filter.go#L159-L197) | 按 provider tag 排序后顺序建 dialer，使 `fixed(n)`/`select(n)` 的 n 在多次启动/reload 间指向同一节点（L166-176 注释说明这是为修 bug 而加的） | **Loimi 明确反向**：`DialIntent.selection` 要求"不能按列表位置或显示名复用旧凭据"（[design.md:75](<../models/egress/design.md#L75>) 表格 `selection` 行） | **冲突，需裁决** |
| geo/geosite/geoip/ext 展开 | [optimizer.go:266-360](/home/vcup/projects/dae/component/routing/optimizer.go#L266-L360) | `geosite:`/`geoip:`/`ext:"file.dat:tag"` 在 lowering 前展开成裸值参数，展开后规则数量可暴涨 | 只有"规则数据源 module 拥有 source/snapshot/cache"（[management/design.md:61](<../models/management/design.md#L61>)）；**不说展开结果如何进入规则编译**，也不说展开后的规则上限 | **B/C** |

---

## 2. dae 组策略：六种、无默认、三个易踩的边界

**枚举与参数形态** [P]：`random`/`min`/`min_avg10`/`min_moving_avg` 走同一个 case 分支，**不接受任何参数、也不接受 `!`**（[dialer_selection_policy.go:30-37](/home/vcup/projects/dae/component/outbound/dialer_selection_policy.go#L30-L37)）；`fixed(n)` 要求恰好一个参数、key 必须为空、必须能 `Atoi`，且显式拒绝 `!fixed()`（L38-54）；`select` 允许 0 参（默认索引 0）或 1 个裸整数（L56-77）；`policy` 必须是**恰好一个函数**（L26-28），未知名字报 `unexpected policy`（L79-81）。

**没有默认策略** [P]：`Group.Policy` 带 `required:""`（[config.go:107](/home/vcup/projects/dae/config/config.go#L107)），缺省即启动失败。这点在 Loimi 侧没有任何对应说法——不存在"默认策略"合同。

**边界一：组为空仍被容忍** [P]。构建时只在 `select` 且成员非空时校验索引越界（[control_plane.go:718-725](/home/vcup/projects/dae/control/control_plane.go#L718-L725)），空组被显式允许（注释：filter 可能在下一次订阅更新后重新匹配）。但运行时空组任何策略都返回 `no dialer in this group`（[dialer_group.go:711-713](/home/vcup/projects/dae/component/outbound/dialer_group.go#L711-L713)）。**构建成功 ≠ 可路由**。

**边界二：`fixed` 与 `select` 完全不过健康门槛** [P]。策略层就把它们标为 `IgnoresDialerHealth`（[dialer.go:44-46](/home/vcup/projects/dae/common/consts/dialer.go#L44-L46)），因此**不为它们建 alive set**（`policyNeedsAliveState` 返回 false，[dialer_group.go:1025-1026](/home/vcup/projects/dae/component/outbound/dialer_group.go#L1025-L1026)），探针也就不会被激活。组对外公布时按"乐观存活"处理（[dialer_group.go:975-984](/home/vcup/projects/dae/component/outbound/dialer_group.go#L975-L984)），`_select` 里直接返回而不看 excluded（[dialer_group.go:734-755](/home/vcup/projects/dae/component/outbound/dialer_group.go#L734-L755)）。把这两条串起来可推出（**[S]** 跨两处源码推断）**`fixed`/`select` 组里的节点永远不健康检查，也永远不被判死** ——Loimi 的 EG-02 只说"保留显式选择尝试及理由"，没有说"该组不产生健康证据"。

**边界三：pin 与 select 是两套机制** [P]。`select` 改的是 `indexes` 槽；自动策略的 pin 改的是 `overrides` 槽（[dialer_group.go:98-104](/home/vcup/projects/dae/component/outbound/dialer_group.go#L98-L104)），pin 只对 `random`/`min*` 生效（`SupportsOverride`，[dialer.go:50-60](/home/vcup/projects/dae/common/consts/dialer.go#L50-L60)）。两者都只在内存里，reload 从配置重建（[dialer_group.go:166-172](/home/vcup/projects/dae/component/outbound/dialer_group.go#L166-L172)）。

**默认值** [P]：`select()` 默认索引 0（[dialer_selection_policy.go:60-65](/home/vcup/projects/dae/component/outbound/dialer_selection_policy.go#L60-L65)）；其余五个策略没有可选参数。语义文档在 [desc.go:102-110](/home/vcup/projects/dae/config/desc.go#L102-L110)，并明确 `fixed`/`select` 会关闭连通性检查（"Connectivity check will be disabled"）。

---

## 3. dae 过滤器：三种 AND/OR 层级只在一处注释里说清

**层级一：同一函数内的多个参数是 OR** [P]。`filter: name(HK_node)` 与 `name(keyword: hk, regex: '^.*hk.*$')` 两种写法都在内层循环里"命中一个就 `break loop`"（[filter.go:246-268](/home/vcup/projects/dae/component/outbound/filter.go#L246-L268)），源码注释 `// Or` 在 L246。

**层级二：顶层多个函数是 AND** [P]。外层 `for _, filter := range filters`（[filter.go:241](/home/vcup/projects/dae/component/outbound/filter.go#L241)）注释 `// And`（L240）；任一函数不命中即 `return false`（[filter.go:322-324](/home/vcup/projects/dae/component/outbound/filter.go#L322-L324)），且取反 `!` 是在**参数 OR 之后**整体取反，不是逐参数取反。

**层级三：多行 `filter:` 之间是 OR** [P]。`FilterAndAnnotate` 对每个 dialer 顺序试每行，命中即收（L343-357，注释 `// Hit any` 在 L342）。因为 filter 字段是 `repeatable` 的二维切片（[config.go:105](/home/vcup/projects/dae/config/config.go#L105)、[parser.go:122-134](/home/vcup/projects/dae/config/parser.go#L122-L134)），**行序即优先级**。

**首个命中行的 annotation 生效** [P]。命中第 j 行时取 `annotations[j]`，然后 `continue nextDialerLoop`（L348-356）——所以第 j+1 行即使也命中，其 annotation 不会覆盖。annotation 长度必须与 filter 长度对齐，否则 alive set 构造时 panic（[alive_dialer_set.go:73-75](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L73-L75)）。

**annotation 只有 `add_latency`** [P]。`AnnotationKey_AddLatency` 是唯一合法 key（[annotation.go:15-17](/home/vcup/projects/dae/component/outbound/dialer/annotation.go#L15-L17)），解析时"只有第一次生效"且 0 视为未设（L32-35），其它 key 直接报 `unknown filter annotation`（L36-38）。

**没有 filter 时纳入所有 dialer** [P]（[filter.go:230-233](/home/vcup/projects/dae/component/outbound/filter.go#L230-L233)），并给每个 dialer 分配空 annotation（[filter.go:333-339](/home/vcup/projects/dae/component/outbound/filter.go#L333-L339)）。

**成员顺序是确定性的，而且这是为了 `fixed(n)` 的语义** [P]。provider tag 排序后逐个 provider、逐个链接建 dialer（[filter.go:166-176](/home/vcup/projects/dae/component/outbound/filter.go#L166-L176)）；注释直接写明"Go 会随机化 map 迭代，直接 range 会让同一配置在每次启动把索引 n 解析到不同节点"。

---

## 4. dae 健康检查：六域、四探针、四种失败阈值

**六域来自 HealthKey 的笛卡尔积** [P]：`HealthDomain ∈ {TCP, DnsUDP, DataUDP}`（[health_domain.go:10-16](/home/vcup/projects/dae/component/outbound/dialer/health_domain.go#L10-L16)）× `IpVersion ∈ {4,6}`，`StandardHealthKeys()` 固定返回 6 个（L135-143），collection 索引 0/1 = TCP-DNS 别名、2/3 = DNS-UDP4/6、4/5 = TCP4/6、6/7 = data-UDP4/6（[dialer.go:53-61](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L53-L61)）。

**两处刻意的索引别名** [P]：①TCP DNS 与普通 TCP 共用 `IdxTcp4/IdxTcp6`（`collections[IdxDnsTcp4] = collections[IdxTcp4]`，[dialer.go:301-302](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L301-L302)），理由写在 [dialer.go:30-52](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L30-L52) 注释：传输层相同，重复探针没有意义；②UDP 拆成 DNS-UDP 与 data-UDP 两个**独立**域，防止 DNS 探针抖动毒化 QUIC/游戏长连接（同段注释）。

**实际只跑四个探针** [P]：`aliveBackground` 构造 tcp4/tcp6/dns-udp4/dns-udp6 四个 `CheckOption`（[connectivity_check.go:663-774](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L663-L774)）。**data-UDP 没有探针**，只由真实代理流量翻转（L264-283 注释；`ReportAvailableTraffic` 在 L1340-1348）。

**探针 URL 的两种写法** [P]：`tcp_check_url` 的第一个元素被 `url.Parse`（L429），**其余元素被当成字面 IP**（L434-435）；只给一个元素时才用系统 DNS 解析主机名（L436-439），解析不出任何 IP 就构建失败（L440-442）。`udp_check_dns` 同构但要求 `host:port`（L483-489）。`tcp_check_http_method` 为空时退化为 `GET`（[connectivity_check.go:403-405](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L403-L405)），而配置默认是 `HEAD`（[config.go:28](/home/vcup/projects/dae/config/config.go#L28)）；非法的 method 会在补丁阶段被替换成 `CONNECT` 并打 warn（[patch.go:34-40](/home/vcup/projects/dae/config/patch.go#L34-L40)）——即**同一个字段有三条不同的默认路径**。另外探针成功判定不是“HTTP 200”：路径以 `generate_` 开头时把文件名当期望状态码，否则接受 `200..499`（[connectivity_check.go:1481-1495](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L1481-L1495)）。

**1 个固定超时 = 10s** [P]（`const Timeout = 10 * time.Second`，[connectivity_check.go:38](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L38)），用在三处：构建探针选项时解析探针主机名（L528、L561）、以及每次尝试的 `context.WithTimeout`（L1356）。**没有独立的"探针超时"配置项**——只有 `check_interval`。

**失败不是一次即死** [P]（[connectivity_check.go:1159-1180](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L1159-L1180)）：基础阈值 1；UDP 探针 3（DNS 丢包极常见）；TCP 真实流量失败 10；UDP 真实流量失败 50（避免抖动踢掉已建会话）。`ErrNoApplicableIP` 与"探针设施不可用"被显式排除在重试与惩罚之外（L1375-1383）。

**alive set 的更新语义** [P]：①通知到达时先回读 dialer 当前状态，`actual != alive` 就丢弃通知（[alive_dialer_set.go:348-360](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L348-L360)）——防止迟到的失败覆盖更新的成功；②alive 时追加条目并带排序延迟（[alive_dialer_set.go:395-400](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L395-L400)），dead 时交换删除并修正被交换者的索引（[L417-430](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L417-L430)）；③每次延迟更新都可能改变"最佳"，变化时打一条带 `reason`/`_old_dialer`/`latency_delta_ms` 的 info 日志（L496-520）；④"组没有活节点"由 `aliveChangeCallback(false)` 上报（L536-544），这是内核连接准入 map 的唯一来源。

**组级调度约束** [P]：`MinCheckInterval` = 组内最小 `check_interval`，**下限 2s**，空组 30s（[dialer_group.go:508-522](/home/vcup/projects/dae/component/outbound/dialer_group.go#L508-L522)）；它同时是"复活探针"的限流间隔（L601-603）。`check_interval <= 0` 在配置层被拒（[patch.go:44-58](/home/vcup/projects/dae/config/patch.go#L44-L58)），负的组级值也被拒，**0 表示继承全局**。

**乐观初始值** [P]：新 collection 的 `Alive` 直接置 `true`（[connectivity_check.go:188-195](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L188-L195)），组构造时对六个网络类型各发布一次 `alive=true`（[dialer_group.go:174-176](/home/vcup/projects/dae/component/outbound/dialer_group.go#L174-L176)）——即"启动瞬间不阻塞流量，等探针把节点打下来"。F4 那句"组对外公布 optimistic alive 与真实健康也不总相同"指的就是这里。

---

## 5. dae 路由规则：语法、求值、三个特殊出口

**语法形状** [P]：`<and-functions> -> <outbound>`，`&&` 连接，`!` 前缀取反（[walker.go:233-268](/home/vcup/projects/dae/pkg/config_parser/walker.go#L233-L268)、[section.go:225-228](/home/vcup/projects/dae/pkg/config_parser/section.go#L225-L228)）。

**匹配器全集** [P]：`domain`/`ip`/`sip`/`port`/`sport`/`l4proto`/`ipversion`/`mac`/`pname`/`dscp`（[routing.go:16-25](/home/vcup/projects/dae/common/consts/routing.go#L16-L25)），注册表见 [routing_matcher_builder.go:201-225](/home/vcup/projects/dae/control/routing_matcher_builder.go#L201-L225)；`domain` 只接受 `suffix`/`keyword`/`regex`/`full` 四个 key（同文件 L206-213），无 key 默认 `suffix`（[desc.go:20](/home/vcup/projects/dae/config/desc.go#L20)）。裸值函数**拒绝具名参数**并报出正确写法（[function_parser.go:52-65](/home/vcup/projects/dae/component/routing/function_parser.go#L52-L65)）——这是修掉"`port(bogus_param:443)` 静默生效"之后的行为，文档在 [routing.md:233-247](/home/vcup/projects/dae/docs/en/configuration/routing.md#L233-L247)。

**多值 = OR，跨函数 = AND** [P]：`MatcherBuilder.Apply` 按参数 key 分组，每组生成一个 match set；非最后一组的出口被改写成 `LogicalOr`，最后一组是 `LogicalAnd`，只有整条规则的最后一个函数落到真实出口（[matcher_builder.go:59-88](/home/vcup/projects/dae/component/routing/matcher_builder.go#L59-L88)）。内核侧用 `ROUTE_STATE_BAD_RULE`/`GOOD_SUBRULE` 两个位跨 match set 累积（[tproxy.c:1885-1955](/home/vcup/projects/dae/control/kern/tproxy.c#L1885-L1955)）。

**首个命中行出结果** [P]：`route_finalize_match` 在规则尾（非逻辑出口）时若没有 `BAD_RULE` 就写结果并 `return 1`（tproxy.c L1907-1944）。userspace 路由镜像同一逻辑（[routing_matcher_userspace.go:311-322](/home/vcup/projects/dae/control/routing_matcher_userspace.go#L311-L322)）。

**三个特殊出口互不相同** [P]：
- `must_rules`：命中后**只置 must 位并继续匹配下一行**，不结束（tproxy.c L1918-1919；userspace L311-313）。用途是"这条流不要被 DNS 接管，但后面所有规则照常生效"。
- `X(must)` / `must_X`：命中即停，但豁免 DNS 接管。别名在配置补丁里改写（[patch.go:71-95](/home/vcup/projects/dae/config/patch.go#L71-L95)），`must_rules` 被显式保留不平移（L74-77），fallback 也支持 `must_` 前缀（L88-94）。
- DNS 查询在**非 must** 时被改投控制面（`OUTBOUND_CONTROL_PLANE_ROUTING`，tproxy.c L1924-1936），这就是"普通 `direct` 仍会劫持 DNS"的来源。

**出口参数只有两个** [P]：`mark`（uint32，按 `ParseUint(...,0,32)`，支持 0x 前缀）与裸词 `must`；其它一律报错（[matcher_builder.go:104-130](/home/vcup/projects/dae/component/routing/matcher_builder.go#L104-L130)）。

**fallback 必须最后** [P]：两次构建都校验 `routes[len-1].Type == Fallback`，否则报 "fallback rule MUST be the last"（[routing_matcher_builder.go:1013-1016](/home/vcup/projects/dae/control/routing_matcher_builder.go#L1013-L1016)、L1190-1194）。

**上限** [P]：规则/match set 总数 1024（`MaxMatchSetLen = 32*32`，[ebpf.go:57](/home/vcup/projects/dae/common/consts/ebpf.go#L57)）；自定义出口 251 个（`OutboundUserDefinedMax = OutboundMustRules - 1`，[ebpf_generated.go:29-35](/home/vcup/projects/dae/common/consts/ebpf_generated.go#L29-L35)），超出或重名在构建时报错（[control_plane.go:737-748](/home/vcup/projects/dae/control/control_plane.go#L737-L748)）。

**domain 匹配的实际键不含 MAC** [P]：内核按 `{routing_epoch_slot, 目的 IP}` 查 `domain_routing_map` 的位图（tproxy.c L1746-1768），所以设备级域名白名单必须靠 `mac(...) && domain(...)` 这种组合行 + 自动 sniff-punt 兜底，文档把这套机制写明在 [routing.md:196-229](/home/vcup/projects/dae/docs/en/configuration/routing.md#L195-L231)。

---

## 6. dae 延迟排序：加法、一个容差、两个独立度量

**排序键是加法** [P]：`sortingLatency = rawLatency + dialerToLatencyOffset[dialer]`，出现在 alive 入口（[alive_dialer_set.go:398](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L398)）、延迟更新（L456）、无语义探针的 min 策略（L550）、策略切换重算（L629）四处；offset 来自 annotation 的 `AddLatency`（L76-80）。

**三个度量的确切定义** [P]：`min` = `Latencies10.LastLatency()`；`min_avg10` = `Latencies10.AvgLatency()`；`min_moving_avg` = `collection.MovingAverage`（[connectivity_check.go:289-297](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L289-L297)）。滑动平均的更新式是 `(旧 + 新) / 2`（L1234），即 α=0.5 的指数平滑，**没有窗口**。10 样本环的均值除以**实际样本数**而不是 10（[latencies_n.go:67-75](/home/vcup/projects/dae/component/outbound/dialer/latencies_n.go#L67-L75)）。

**tolerance 只在"换最佳"时起作用，而且在旧值很小时失效** [P]：条件是 `新 <= 旧 && (旧 < tolerance || 新 <= 旧 - tolerance)`（[alive_dialer_set.go:461-463](/home/vcup/projects/dae/component/outbound/dialer/alive_dialer_set.go#L461-L463)）。所以 `tolerance=0` 时退化为普通严格更优；而 `tolerance=50ms`、旧值 30ms 时，任何 ≤30ms 的新值都直接换（因为 `旧 < tolerance`）。

**IPv4/IPv6 分别排序，不是一次排序两族混排** [P]：每个 HealthKey 一个独立 `AliveDialerSet`（[dialer_group.go:833-869](/home/vcup/projects/dae/component/outbound/dialer_group.go#L833-L869) 按 `StandardHealthKeys()` 逐个建），选择时先按请求族，`strictIpVersion=false` 才翻转（[dialer_group.go:685-693](/home/vcup/projects/dae/component/outbound/dialer_group.go#L685-L693)），并且还要在"选定 dialer 实际存活于哪个族"上做一次重定向（`preferAlternateSelectionNetworkType`，L1057-1072）——**选中的节点和最终使用的地址族可以是两个族**。

**data-UDP 的排序输入是借来的** [P]：`snapshotLatencyForPolicy` 对 data-UDP 换用同族 DNS-UDP 的 collection（[connectivity_check.go:278-288](/home/vcup/projects/dae/component/outbound/dialer/connectivity_check.go#L278-L288)），并叠加大者惩罚（L299-309）；没有延迟时 `add_latency` 是**唯一**排序信号（L546-558 的注释明说）。

**惩罚项不在这些度量里，但会加进去** [P]：`getBackoffPenaltyForType` → `getBackoffPenaltyByIndex`（[dialer.go:864-873](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L864-L873)），在 `snapshotLatencyForPolicy` 末尾加到 `rawLatency` 上（L299-306）。Loimi 的 F3 只说"带 offset 与 tolerance"，**没有提惩罚项**——所以即便未来实现 offset 与 tolerance，排序结果也不会与 dae 一致。

---

## 7. Loimi 覆盖度：哪些段落真的构成可验收合同

### 7.1 已经可验收的（A 类）

`docs/models/egress/design.md` 里与出站选择直接相关、且**给出可观察输出**的 D 段落合同有四组，全部靠 §6 的向量落地（这四组在 §8 展开为 6 行判定：`SelectionResult` 的义务覆盖「单节点下限」「跨族回退」「select/pin」三行）：

| 合同 | 位置 | 验收向量给出的可观察结果 |
| --- | --- | --- |
| `SelectionResult` 必须返回选中节点、policy/override revision、请求族、准入族、准入健康域、选择原因、未满足的软偏好 | [design.md:19](<../models/egress/design.md#L19>) | EG-02（fixed/select 遇 unhealthy 与硬约束）、EG-03（单节点下限） |
| 健康记录字段与六个具名结果（含 `BorrowedAdmission`、`ProbeInfrastructureError`） | [design.md:27](<../models/egress/design.md#L27>) | EG-01（借用准入）、EG-12（旧失败不覆盖新成功、取消不算故障） |
| 显式 pin 与自动策略 pin 的区分、两槽原子更新、reload 清 pin | [design.md:15](<../models/egress/design.md#L15>)、§4.1 Group 行（L121） | EG-02、EG-05（亲和 TTL 只影响新选择） |
| 借用准入不得升级为"data-UDP 已成功" | [design.md:23](<../models/egress/design.md#L23>)、[design.md:27](<../models/egress/design.md#L27>) | EG-01 |

这四组的判据都是「返回哪个具名值」（`NoAlive`、`BorrowedAdmission`、`policy/override revision`、准入域），可以被写成会失败的测试，所以算 A。

### 7.2 只有一句话的（B 类）

- **`add_latency` 与 tolerance**：F3 一句"latency ranking 带 `add_latency` offset 与 tolerance"（[design.md:17](<../models/egress/design.md#L17>)）。没有算术、没有"只有第一个 annotation 生效"、没有容差失效条件、没有惩罚项。**无法据此写出一个会失败的测试**，因为任何排序结果都能解释成"带了 offset 和 tolerance"。
- **六种策略本身**：只在 F1 里作为**参考事实**列出（[design.md:13](<../models/egress/design.md#L13>)），D 段落（L19）只承接"pin/单节点兼容"。既没说 Loimi 要支持六种，也没说默认值，更没说 `fixed(9)` 在只有 3 个成员时应该报错还是截断。
- **过滤表达式**：同样只有 F1 一句"函数内 OR / 函数间 AND / 行之间 OR / 首命中 annotation"。D 段落完全没提 filter，"展开候选"里只有"按 filter 结果……选候选"（[design.md:99](<../models/egress/design.md#L99>)）这一句过程描述。
- **探针参数**：F12 说"参考默认和 group override 的具体组合**按源配置导入**，不在此指定 Loimi 新默认"（[design.md:187](<../models/egress/design.md#L187>)）。这句把配置面推给"导入"，既不定义 Loimi 自己的配置 schema，也不定义导入后如何表达"0 表示继承"这类语义。
- **网络规则的顺序与 must**：`规则顺序、must/mark 与 DNS 特例按原能力保留`（[network/design.md:229](<../models/network/design.md#L229>)）。这是本文找到的、Loimi 对 dae 规则语义的**唯一**正面表述，且不可证伪。

### 7.3 一句话都没有的（C 类）

1. **组的配置面**：§2 声明了所有权——"出口拥有本域配置 schema、版本校验及状态恢复合同"（[design.md:65](<../models/egress/design.md#L65>)）——但**从不列字段**。实测：`tcp_check_url`/`udp_check_dns`/`tcp_check_http_method` 在 `egress/design.md` 各出现 **0 次**，`check_interval`/`check_tolerance` 各出现 **1 次**（都在 F12 的默认值句，[design.md:187](<../models/egress/design.md#L187>)），`add_latency` 也出现 **1 次**（F3 的举例，[design.md:17](<../models/egress/design.md#L17>)）——全部是「参考这样」的陈述，没有一条是 Loimi 的配置字段定义。对照组：`crates/loimi-core/src/config.rs` 的 `Config` 只有 `version/management/dns/network/lan`（[config.rs:9-17](/home/vcup/projects/loimi/crates/loimi-core/src/config.rs#L9-L17)），连 `routing`/`rule` 都不存在。
2. **规则语言**：见 §9，全仓零落点。
3. **规则/出口数量上限**：无。dae 的两个 1024/251 是硬上限，超出即构建失败；Loimi 既没有上限也没有"超限如何失败"的合同。
4. **注释式 annotation 的可扩展性**：dae 只有一个 `add_latency`；Loimi 既没说继承这一个，也没说允许扩展，也没有"未知 annotation 报错"的合同。
5. **组内成员索引稳定性**（**[S]** 解读，非源码事实）：这是**主动冲突**而不是遗漏——Loimi 要求 `NodeRef` 不得按列表位置复用（[design.md:75](<../models/egress/design.md>)），而 dae 的 `fixed(n)`/`select(n)` 语义**就是**位置索引，且 dae 专门排序以保证位置稳定（[filter.go:166-176](/home/vcup/projects/dae/component/outbound/filter.go#L166-L176)）。两者不能同时成立：要么 Loimi 放弃 dae 的 `fixed(n)` 兼容（需要登记为"明确不支持"），要么 Loimi 的节点身份必须能承载"位置"这一维度。**本文只指出冲突，不替 Lead 裁决。**

---

## 8. 缺口分类汇总

按 §1 的 24 行逐行判定，**每行只归一类**，合计必须等于 24：A 纯 5 + A 部分 1 + B 纯 7 + B 部分 5 + C 纯 5 + 冲突 1 = **24**。

"部分"指同一行里一侧有承接、另一侧没有（例如 alive set 的语义是 A、同一行的 tolerance 算术是 B）。把它压成单一等级会掩盖真实缺口，所以下面按"该行主要缺口在哪"归类，并在括号里注明另一侧的性质。

### A 类：设计已覆盖、待实现、可验收（纯 5 项 + 部分 1 项）

**纯 A**：单节点可用性下限（EG-03）、跨地址族回退（F3+EG-08）、六健康域（F4+D+EG-01/EG-12）、data-UDP 借用与惩罚（EG-01）、运行时 select/pin（F2+§4.1+EG-02/EG-05）。

**部分 A**：alive set 更新语义——"回读当前状态、不吃旧 bool、无活时上报"是 A 类（F5+D+EG-12）；同一行里的 **tolerance 算术**属 B 类。

这 6 项的判据都是"返回哪个具名值"（`BorrowedAdmission`、`NoAlive`、`policy/override revision`、准入域），可以写成会失败的测试。

### B 类：设计只有一句话、不可验收（纯 7 项 + 部分 5 项）

**纯 B**（有句子，但句子里没有任何数值/状态/错误名）：

1. 组策略枚举——F1 罗列 dae 有哪六种（[design.md:13](<../models/egress/design.md#L13>)），不说 Loimi 要支持哪些、默认是什么。
2. 策略运行时分支与边界——无任何承接。
3. 首个命中行 annotation——F1 半句"首个命中行的 annotation 生效"。
4. `add_latency` 注入——F3 半句"ranking 带 offset"。
5. 延迟排序算术——同上；三个度量的公式全无。
6. tolerance 判定——只有 F12 的默认值 `0`。
7. 规则求值顺序与 must 三态——"按原能力保留"（[network/design.md:229](<../models/network/design.md#L229>)）。

**部分 B**（描述层面有句子，配置面/语义面是 C）：过滤表达式、探针调度与失败阈值、outbound `mark`、内外一致（run/validate 同源）、geo 数据集展开。

判据统一：这 12 项都无法写出一条"当前设计会判失败"的测试——因为没有任何具名数值、具名状态或具名错误。

### C 类：设计完全没提（纯 5 项）

**纯 C**（一句话都没有）：

1. 探针配置与默认的**配置 schema**——`tcp_check_url`/`udp_check_dns` 在 egress 文档出现 0 次，仓库配置结构里也没有对应字段。
2. 组级探针覆盖语义——包括 `!= 0` 才覆盖、覆盖会克隆 dialer。
3. 路由规则的匹配器全集——无清单、无语法、无可配置的匹配域。
4. fallback 必须最后 + 规则数 1024 / 出口数 251 上限——无上限、无超限失败合同。
5. 负号规则不可合并——无优化器概念，也没有"合并不得改变语义"的合同。

**另有 5 行的"配置面一侧"是 C，但该行主要缺口在别处，故未计入 C 类**：过滤表达式（行本身是 B）、探针调度与失败阈值（B）、outbound `mark`（B）、内外一致（B）、geo 展开（B）。这 5 行的共同形态是：有散文描述，但没有任何字段名、上限或错误码可以据此写测试。

### 冲突项（1 项，需裁决）

组内成员索引稳定性：dae 的 `fixed(n)`/`select(n)` 是位置索引，且 dae 专门排序保证位置稳定；Loimi 的 `DialIntent.selection` 要求不得按列表位置复用身份（[design.md:75](<../models/egress/design.md#L75>)）。二者不能同时成立。

---

## 9. 专项：用户写的"自定义规则"，Loimi 有没有配置面

**结论：没有。** 存在四样东西，没有一样是语义设计。

| 存在物 | 位置 | 它是什么 | 它不是什么 |
| --- | --- | --- | --- |
| 能力 ID `D-RULE-01` | [capability-matrix.md:78](<../capability-matrix.md#L78>) | 一行索引 + 一句验收义务："domain/IP/port/MAC/process/DSCP/geo、否定/组合/顺序、must_rules/must_direct/must-group、mark；parser/optimizer等价逐条验" | 不是合同：没有字段、没有动作、没有错误、没有优先级 |
| 术语"网络规则" | [network/GLOSSARY.md:40](<../models/network/GLOSSARY.md#L40>) | 一句定义："根据当前可得的网络信息决定转发、接管、拒绝或出口约束的规则" | 没有语法、没有匹配域、没有表达能力边界 |
| 内部对象"网络规则与转发决定" | [network/design.md:31](<../models/network/design.md#L31>) | 内部状态描述：来源、地址族、方向、元组、显式元数据、规则顺序及版本 → 内核转发/接管/拒绝/出口约束 | 是 module 内部语义，不是用户可写的配置面 |
| UI 页面范畴 V-12 | [view-inventory.md:615-643](<../ui/view-inventory.md#L615-L643>)、[information-architecture.md:115](<../ui/information-architecture.md#L115>) | 规则页面的信息特质/操作特质：**"规则是**有序**的（顺序即语义）"（L623）、"不可压平的字段：规则顺序……must/硬约束 vs 软偏好"（L624）、"规则编译失败（带源/行/列诊断）"（L635）** | 是 UI 范畴文档，不是领域设计；且该文档自述属于"设计提案，未实现" |

**能不能自定义匹配条件和动作？** 按当前文档：**不能，而且不是"还没实现"的问题，是"还没定义"**。因为：

1. 没有匹配域清单。dae 的十个流量匹配器（`domain`(suffix/keyword/regex/full)、`ip`、`sip`、`port`、`sport`、`l4proto`、`ipversion`、`mac`、`pname`、`dscp`）在 Loimi 全仓只以散文形式出现在能力矩阵那一行（`domain/IP/port/MAC/process/DSCP/geo`，[capability-matrix.md:78](<../capability-matrix.md#L78>)），**没有一份文档把它们列成可配置的匹配域**：`docs/models/` 下 `qname`/`pname`/`l4proto`/`dport`/`dscp` 全部零命中；`qtype` 在 `docs/models/` 只出现 2 次，一次是 DNS 负缓存规则里的 DNS 记录类型（[dns/design.md:82](<../models/dns/design.md#L82>)），一次是答案贡献字段（[dns/design.md:281](<../models/dns/design.md#L281>)），都不是流量匹配器。
2. 没有动作集。dae 的动作是"出口"（direct/block/组名/`must_rules`/`X(must)`）+ 可写 `mark`。Loimi 的"网络规则"输出了四类结果（转发/接管/拒绝/出口约束，[design.md:31](<../models/network/design.md#L31>)），但没有一个名字、没有一个错误码、没有"哪个结果可被用户配置"。
3. 没有顺序语义。全仓唯一写"首个匹配"的是 DNS 设计（[dns/design.md:17](<../models/dns/design.md#L17>)、[dns/design.md:173](<../models/dns/design.md#L173>)）——**网络规则侧没有对应句子**，只有"规则顺序按原能力保留"。这恰好说明本仓有能力写清这个合同（DNS 侧就写了 `DnsView` + 有序 `DnsRule` + 首个匹配终结），只是网络侧没写。
4. 没有验证/编译合同。matrix 把 "kernel-user agreement" 写进了 ID 名字，但没有任何文档说"运行路径与校验路径必须共用同一份解析器"（dae 用一份 `registerRoutingProgramParsers` 强制了这件事，[routing_matcher_builder.go:197-200](/home/vcup/projects/dae/control/routing_matcher_builder.go#L197-L200)、[routing_matcher_builder.go:290-295](/home/vcup/projects/dae/control/routing_matcher_builder.go#L290-L295)）。
5. 没有验收向量。`docs/acceptance.md` 对 `D-RULE-01` 的引用数为 **0**；对 `L-ROUTE-01`/`D-GROUP-01`/`D-PATH-01`/`D-SNIFF-01`/`D-NODE-01`/`D-SUB-01` 也都是 0。网络模型的 34 条 `NET-V` 向量里没有一条测规则匹配、顺序、must 或 mark（NET-V08 是 NAT/黑名单，NET-V09 是 dae **内部** `skb->cb[0]` 交接合同，不是用户规则）。

**一个反向证据，说明这不是"刻意不做"**：`docs/ui/scope-inventory.md` 在归纳"整块能力域缺失"时列出一份 24 条"三种口径都没命中"的 ID 清单，`D-RULE-01` 就在其中（[scope-inventory.md:116](<../ui/scope-inventory.md#L116>)），并写明"这和……规则语言、A-* 协议族、MCP/Agent 全缺是同一件事"。也就是说**本仓已经有过这个判断**，本文只是把它落到源码行。

---

## 10. 结论摘要

**一句话：代理组和自定义规则都还没到"缺失功能"这一层——它们是"缺设计"，不是"设计好了没写代码"。**

拆开说：

1. **组/选择/健康的"结果语义"设计得比预期好**：六健康域、借用准入、`fixed`/`select` 无视健康、单节点下限、双槽 revision、六态健康记录，都有具名值 + 验收向量（EG-01/02/03/05/12），属 A 类。这部分可以直接开工。
2. **组/选择/健康的"配置面与算术"几乎空白**：七个 group key 一个都没进配置面；`add_latency`+tolerance 只有一句话；探针阈值、2s 下限、10s 固定超时、group override 的 `!=0` 陷阱全部没写。这部分属 B/C 类，**不能靠"实现 A 类"顺手带出来**。
3. **自定义路由规则几乎全是 C 类，只有 must/顺序一句话是 B**：没有匹配器清单、没有动作集、没有"首个匹配"的正面表述（只有"规则顺序按原能力保留"）、没有 `must_rules`/`X(must)`/普通出口的三态定义、没有用户可写 `mark`、没有上限、没有验证/编译合同、没有验收向量。全仓对它的全部内容是"一个 ID 名 + 一句按原能力保留"。DNS 侧已经有 `DnsRule` 的有序首个匹配合同，**网络侧缺的正是同一层东西**——所以这不是"做不到"，是"还没做"。
4. **一处真实冲突需要裁决**：dae 的 `fixed(n)`/`select(n)` 是位置索引并专门维护位置稳定，而 Loimi 要求节点身份不得按列表位置复用。二者不能同时成立，必须先定"是否保留 dae 的位置索引兼容"。
5. **一条给规划的建议**（不改变任何结论）：如果目标是"L/D 全能力替代"，则 `D-GROUP-01` 至少需要一次与 DNS 设计同粒度的下钻——把七个配置键、六种策略的参数形态与越界行为、过滤表达式的三层组合、探针默认值与边界写成带数值的合同，并为每条配一个可失败的向量；`D-RULE-01` 需要一份独立设计文档（匹配器/动作/顺序/must 三态/上限/校验一致性），否则它只能停留在"按原能力保留"这句话上，而这句话无法验收。
