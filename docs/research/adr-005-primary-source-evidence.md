# ADR-005 举证所需的一手规范核查

研究日期：2026-11-25 UTC。范围：只回答会改变「规范修正 / 做得更好 / 新增语义」举证的规范问题。标记：**F**=已读一手规范原文或固定源码事实并给出位置；**D**=对 Loimi 设计判断的影响（建议，不是已裁定结论）；**U**=未验证或存在冲突未决。参考源码基线固定为只读挂载的 dnsmasq checkout（HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`）。**本文未编译、未运行、未抓包、未发送任何报文**；所有 dnsmasq 事实均为静态阅读，不构成行为判定，也不升级任何既有验收状态。

ADR-005 要求差异登记必须给「规范条款 + 参考源码位置」。本文只做这一半工作：把候选差异的条款原文、适用条件与参考实现位置核准，并标出哪些候选**其实不是**差异（照抄条款会造出反向偏离）。

**复核修正（2026-11-25，task-7）。** 本文经非作者复核后修正**十一处**规范强度或适用条件错误，覆盖复审提出的九项（其中 option 61 与 TFTP 各拆为两条）。每一项均已回到一手原文重核（见 §0.1）。修正保留原 F/D/U 分层与引用；凡结论强度被下调者，原文中的「规范修正」提议相应降为「设计选择」或「待定」，不保留更强的措辞。

---

## 0. 结论摘要（按对设计判断的冲击排序）

| # | 候选差异 | 判定 | 依据 |
| --- | --- | --- | --- |
| 1 | DHCPv4 普通 OFFER/ACK 不回显 option 61 | **确为规范偏离（条件 MUST）**，且现有文档未登记 | RFC 6842 §3 更新 RFC 2131 §4.3.1 表格 |
| 2 | relay 丢弃 `hops > 20` | **确为规范偏离**：RFC 1542 对「超过 16」是 MUST 丢弃；可配更低阈值与默认 4 只是 SHOULD | RFC 1542 §4.1.1 |
| 3 | 「服务端保留 option 静默跳过」整体登记为规范修正 | **定性必须拆分**：55/57 的跳过是表 3 的 `MUST NOT`；58/59/81 由专用条款合成；**52 属表 3「All others MAY」，禁配只能是 Loimi 设计选择** | RFC 2131 §4.3.1 表 3、§4.4.5；RFC 4702 §4 |
| 4 | 「server 原样回显全部 option 82」作为单条规则 | **默认义务仍成立**，例外仅限**具体子选项定义**；未知子选项据此**不得**被随意丢弃 | RFC 3046 §2.2 + RFC 6607 §8 |
| 5 | `giaddr=0` 且带 82 丢弃 | **有条款依据**，但漏了「可信电路」例外 | RFC 3046 §2.1、RFC 3527 §4 |
| 6 | split relay 把 giaddr 填 server-facing 地址 | **不能写成通用规则**：这是 RFC 3527 触发的偏离，普通 relay 应填**接收接口**地址 | RFC 1542 §4.1.1 vs RFC 3527 §3 |
| 7 | DNS over TCP 并发/复用/超时语义 | **整块覆盖缺口**：仓库全部文档 0 处引 RFC 7766；但各条强度不同，不得一律升格 | RFC 7766 §5–§8 |
| 8 | `arch >= 6` 触发 4011 重定向 | **不是规范规则**：PXE 2.1 只定义 0–5；IANA 现表含 ≥6 的非 UEFI 值 | PXE 2.1 表 2-1；IANA 注册表 |
| 9 | 4011 的角色 | **是 PXE 规范角色**，但有两个用途（ProxyDHCP 第二阶段、Boot Server Discovery），且 ProxyDHCP 用 4011 仅限「与 DHCP 服务同机」 | PXE 2.1 §2.2.1、§2.2.3 |
| 10 | TFTP `blksize` 被上钳到 1 | **确为规范偏离**：既低于合法下界 8，也违反「OACK 值不得超过请求值」；`0–7` 不能靠上钳到 8 修 | RFC 2348 "Blocksize Option Specification"、RFC 2347 |
| 11 | TFTP 末包判据 | 取 RFC 2348 的块层表述：**数据长度小于协商块大小**；数据报字节数（516/512/524）不得单引 | RFC 2348；RFC 1350 勘误 eid7167 与 eid4971 互相冲突 |
| 12 | DHCPv6 option 61 与 59/60/62 同级门控 | **不成立**：61 是客户端先发送的选项，服务器侧以「客户端是否用过」为条件（SHOULD），IANA 标 Client-ORO=No | RFC 5970 §3.3、§4；IANA DHCPv6 参数 |

### 0.1 本轮修正清单

| # | 原表述的问题 | 修正后 |
| --- | --- | --- |
| 1 | 把 DHCPv4 的 option 61 结论外推到 DHCPv6，并把 61 与 59/60/62 统一按 ORO 门控 | 两条独立规则：v4 是 RFC 6842 的条件 MUST 回显；DHCPv6 61 是客户端提供、服务器「若客户端用过则 SHOULD 回送」，IANA Client-ORO=No |
| 2 | 把「未知子选项」写成可任选保留或丢弃 | 默认回显义务不变，例外只来自具体子选项定义；未知子选项无定义可援，须回显 |
| 3 | 把 RFC 5010 flags 子选项写成对任何加 82 的 relay 都成立 | 义务仅适用于「声称符合该规范 / 支持该子选项」的 relay |
| 4 | 把 hops 的 16 上限、低阈值与默认 4 混为一谈 | 「超过 16」是 MUST；更低阈值与默认 4 是 SHOULD |
| 5 | 把 option 52 写成「由服务器决定，非可配应答值」并暗示禁配 | 表 3 归入「All others MAY」；禁配只能写成 Loimi 设计选择 |
| 6 | 把 RFC 4702 的 RCODE=255 当作硬要求 | 原文为 SHOULD |
| 7 | 用 RFC 7766 支撑「规范要求连接上限可配」「禁止 fork」「禁止绝对寿命」 | 逐条保留 MUST/SHOULD/MAY；它不含上述任何一项 |
| 8 | 把 4011 只写成 ProxyDHCP 端口；把 iPXE 的四元组接受条件写成通用客户端契约 | 补 Boot Server Discovery 用途；四元组限定为 iPXE 的实现选择 |
| 9 | 把「无 ORO 不发送 59」写成唯一合规读法 | 是合规选择之一；RFC 9915 §21.3/§21.4 的 MAY 仍允许配置性额外发送 |
| 10 | 把 `blksize 0–7` 的修法写成「上钳到 8」 | 上钳同时违反「OACK ≤ 请求值」；RFC 2348/RFC 2347 均未规定该处置，只能登记为设计选择（忽略选项或治理） |
| 11 | 让末包判据在 516/512/524 之间择一 | 改用块层判据（数据长度 < 协商块大小） |

---

## 1. 研究问题与来源

问题只取「登记差异时必须引条款」的那几条：

1. option 82 三处不对称（入站读/出站加/回显）里，哪些是条款、哪些是参考私有用法；回显义务是否仍无条件；`giaddr=0` 带 82 的处置是否有依据。
2. 「服务端保留 option 跳过」能否登记为规范修正；T1/T2、option 61 与 RFC 2131 表 3 的关系。
3. ADR-005 禁止照搬 fork-per-TCP-connection：DNS over TCP 的现行规范义务是什么，哪些是必须保留的**可观察语义**。
4. RFC 5970 option 59–62 的长度/ORO/消息类型约束与勘误现状；PXE 架构编号的现行权威来源。
5. 4011 与 ProxyDHCP 属标准职责还是既成事实。

一手来源（均当日 HTTP 200，除注明）：

- [RFC 3046](https://www.rfc-editor.org/rfc/rfc3046.txt)、[RFC 3527](https://www.rfc-editor.org/rfc/rfc3527.txt)、[RFC 5010](https://www.rfc-editor.org/rfc/rfc5010.txt)、[RFC 6607](https://www.rfc-editor.org/rfc/rfc6607.txt)
- [RFC 1542](https://www.rfc-editor.org/rfc/rfc1542.txt)、[RFC 2131](https://www.rfc-editor.org/rfc/rfc2131.txt)、[RFC 2132](https://www.rfc-editor.org/rfc/rfc2132.txt)、[RFC 6842](https://www.rfc-editor.org/rfc/rfc6842.txt)、[RFC 4702](https://www.rfc-editor.org/rfc/rfc4702.txt)
- [RFC 7766](https://www.rfc-editor.org/rfc/rfc7766.txt)、[RFC 8490](https://www.rfc-editor.org/rfc/rfc8490.txt)、[RFC 9103](https://www.rfc-editor.org/rfc/rfc9103.txt)
- [RFC 5970](https://www.rfc-editor.org/rfc/rfc5970.txt)、[RFC 4578](https://www.rfc-editor.org/rfc/rfc4578.txt)、[RFC 9915](https://www.rfc-editor.org/rfc/rfc9915.txt)、[RFC 8415](https://www.rfc-editor.org/rfc/rfc8415.txt)
- [RFC 1350](https://www.rfc-editor.org/rfc/rfc1350.txt)、[RFC 2347](https://www.rfc-editor.org/rfc/rfc2347.txt)、[RFC 2348](https://www.rfc-editor.org/rfc/rfc2348.txt)、[RFC 2349](https://www.rfc-editor.org/rfc/rfc2349.txt)、[RFC 7440](https://www.rfc-editor.org/rfc/rfc7440.txt)
- [IANA BOOTP/DHCP 参数](https://www.iana.org/assignments/bootp-dhcp-parameters/bootp-dhcp-parameters.xhtml)（含 Relay Agent Sub-Option Codes、Processor Architecture Types）
- [RFC 3046 / 2131 / 2132 / 4578 / 1350 勘误页](https://www.rfc-editor.org/errata/rfc3046)（5970、7766 无勘误）
- Intel《Preboot Execution Environment (PXE) Specification》Version 2.1, 1999-09-20：原始 `pix.net` 链接已失效（空应答/TLS 中断），本次用 [Wayback 存档 PDF](https://web.archive.org/web/20150901000000/http://www.pix.net/software/pxeboot/archive/pxespec.pdf)（119 页，本地文本抽取后逐节阅读）。
- iPXE 上游源码，`master` 固定于 `b847e5f0734f6130c6ee1a4cacdcff508e7aaa3e`（2026-11-24）：[`src/net/udp/dhcp.c`](https://github.com/ipxe/ipxe/blob/b847e5f0734f6130c6ee1a4cacdcff508e7aaa3e/src/net/udp/dhcp.c)、[`src/include/ipxe/dhcp.h`](https://github.com/ipxe/ipxe/blob/b847e5f0734f6130c6ee1a4cacdcff508e7aaa3e/src/include/ipxe/dhcp.h)、[iPXE DHCP howto](https://ipxe.org/howto/dhcpd)。

---

## 2. option 82：条款、私有用法与被更新过的义务

### 2.1 F：relay 侧条款

[RFC 3046 §2.1](https://www.rfc-editor.org/rfc/rfc3046.txt) 的原文义务（逐条）：

| 条款 | 强度 | 原文要点 |
| --- | --- | --- |
| 整体可配 + 默认关 | SHOULD | “Overall adding of the DHCP relay agent option SHOULD be configurable, and SHOULD be disabled by default.” 子选项应各有独立配置项 |
| 位置 | SHALL | 作为**最后一个 option**（在 End 之前）加入 client→server 报文 |
| `giaddr=0` 却已有 82 | **SHALL discard + 计数** | “Relay agents receiving a DHCP packet from an **untrusted circuit** with giaddr set to zero … but with a Relay Agent Information option already present … SHALL discard the packet and increment an error count.” |
| 可信下游网桥例外 | MAY/不得重复 | 可信电路中的下游网桥可加 82 但不设 giaddr；此时 relay **不再加第二个**，按普通 relay 流程转发并自行设置 giaddr |
| 超长 | 转发但不加 | 追加后超过可配上限时**不带 82 转发**并 SHOULD 计数；无配置项时不得使转发报文超过出接口 MTU |
| 剥离 | MUST | “The Relay Agent Information option echoed by a server MUST be removed by either the relay agent or the trusted downstream network element which added it” |
| 不得占用 overload | SHALL NOT | 不得加 Option Overload，也不得用 `file`/`sname` 携带 82；也不得解析/移除 server→client 报文 `sname`/`file` 中的 82 |
| 单播不受监控 | 不要求 | 不要求监控客户端直接单播给 server 的报文，含进入 RENEWING 时的 DHCPREQUEST |
| IPSEC | MUST NOT | 带 AH/ESP 的 DHCP 报文不得修改 |

`giaddr` 非零的再转发见 [§2.1.1](https://www.rfc-editor.org/rfc/rfc3046.txt)：giaddr 伪造为本地 agent 自己的地址时 SHALL discard；否则 SHALL **不加任何 relay agent option** 转发，且按 RFC 2131 不得修改 giaddr。

**D。** 仓库要求条目里「giaddr 为零却携带 option 82 的不可信入包按 §2.1 丢弃并计数」有条款依据，但缺两件事：①「不可信电路」是**条件**，可信下游元素加 82 但 giaddr=0 属合法情形，此时不得丢弃、不得重复添加；②该条同时要求「计数」，而计数属于可观察输出，须进验收。另需补「超长则不带 82 转发」与「不得用 overload/`file`/`sname`」两条，否则 relay adapter 的失败分类不完整。

### 2.2 F：server 侧回显义务已被更新

[RFC 3046 §2.2](https://www.rfc-editor.org/rfc/rfc3046.txt) 原文：「DHCP servers claiming to support the Relay Agent Information option SHALL echo the entire contents of the Relay Agent Information option in all replies.」

这条**不再是完整条款**。[RFC 6607 §8](https://www.rfc-editor.org/rfc/rfc6607.txt) 明确更新该句，加入限定：「… in all replies, **except if otherwise specified in the definition of specific Relay Agent Information sub-options**」。RFC 6607 自己就给出了反例：支持 VSS 的服务端 `MUST copy` 子选项 151、`MUST NOT copy` 子选项 152，未按 VSS 分配时 `MUST NOT` 回显两者。

RFC 3046 §2.2 其余仍有效：SHOULD 作为**最后一个** option 复制；SHALL NOT 放入重载的 `sname`/`file`；若无法复制完整字段，SHALL 发不含该字段的应答并 **SHOULD 递增错误计数**。

**D（复核修正）。** 正确的读法是**默认整体回显 + 仅具体子选项定义可开例外**，不是「默认由每子选项策略决定」：
- 例外必须有出处。RFC 6607 §8 的措辞是 “except if otherwise specified **in the definition of specific Relay Agent Information sub-options**”，只有已定义子选项（如 VSS 151/152）才能偏离默认。
- **未知子选项没有可援引的定义**，因此落入默认义务：服务端应原样回显。把它们写成「可保留或丢弃并报告」会造出 RFC 3046 §2.2 之外的裁剪权。可选的是**诊断**（报告出现了未识别的子选项），不是**回显与否**。
- [IANA Relay Agent Sub-Option Codes](https://www.iana.org/assignments/bootp-dhcp-parameters/bootp-dhcp-parameters.xhtml) 现有登记为 **1–19 连续段 + 151/152（VSS）**，其中 3 明确保留（“proprietary and incompatible usages … have been seen”），19 是 RFC 8357 的 source-port 子选项，13–18 是 RFC 7839 的接入网信息；这些登记说明「未识别」是配置演进的常态，正因如此默认回显更重要。

**D。** 因此 Loimi 的模型应是「**一个默认回显义务 + 一张具名例外表**」，而不是「一张任意默认值的策略表」。参考实现的行为正是无条件整体回显（`rfc2131.c:189-205`），这方向上与条款一致；它的缺陷只在失败时无计数（见 §2.3 差异 1）。

### 2.3 F：参考实现的位置与两处可判定差异

| 事实 | 位置 |
| --- | --- |
| 普通 relay 只设 giaddr，不注入 82 | [`rfc2131.c:3087-3101`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3087-L3101>)（`!split_mode` 分支只有 `mess->giaddr = relay->local.addr4`） |
| split relay 写入子选项 5/11/10/2，`remote-id` 存 **ifindex** | [`rfc2131.c:3102-3173`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3102-L3173>)，其中 `endopt[17] = SUBOPT_REMOTE_ID` |
| 回包按 giaddr/remote-id/入接口选路，**split 才删除 agent-info** | [`rfc2131.c:3227-3261`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3227-L3261>)（注释 “delete agent info before return RFC 3046 para 2.1”） |
| 应答前把**整条** 82 复制到缓冲区尾部逐字回显 | [`rfc2131.c:189-205`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L189-L205>) |
| 无空间时**静默不回显** | 同上 `if (last_opt && last_opt < end - total)`，无日志、无计数 |
| 普通 relay 无子选项 10（flags），split 才写 | 同 3102-3173 段（`endopt[14] = SUBOPT_FLAGS`） |
| 跳数上限 20 | [`rfc2131.c:3066`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3066>)：`if (mess->op != BOOTREQUEST || (mess->hops++) > 20) return;` |

**F（差异 1，回显失败无计数）。** RFC 3046 §2.2 要求复制不下时 SHOULD 递增错误计数；参考在 189-205 处静默放弃，既无日志也无计数。属**可判定差异**（条款 + 源位置），按 ADR-005 应登记为规范修正：Loimi 须产出「回显被裁剪」的可查询结果。

**F（差异 2，跳数上限）。** [RFC 1542 §4.1.1](https://www.rfc-editor.org/rfc/rfc1542.txt) 两条强度不同，不可合并：

| 原文 | 强度 | 含义 |
| --- | --- | --- |
| “The relay agent MUST silently discard BOOTREQUEST messages whose 'hops' field exceeds the value 16.” | **MUST** | 超过 **16** 必须静默丢弃，这是硬上限 |
| “A configuration option SHOULD be provided to set this threshold to a smaller value if desired … The default setting for a configurable threshold SHOULD be 4.” | **SHOULD** | 「提供更低阈值配置项」与「默认 4」都是 SHOULD，不是义务 |

**D（复核修正）。** 可判定的偏离只有一处：参考 [`rfc2131.c:3066`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L3066>) 用 `> 20`，允许 hop=17–20 的报文继续转发，**越过 MUST 的 16 上限**。这是条款级差异，登记为规范修正（改为 >16 丢弃）。

**D。** 「可配更低阈值」「默认 4」属 SHOULD，Loimi 不实现不构成偏离，只能写成设计选择；验收向量应分两层：**MUST 层**断言 hop=17 被静默丢弃（这是唯一可用于「做得更好」条款依据的向量），**SHOULD 层**若实现则断言阈值可配与默认值，未实现时登记为有意差异而非缺陷。前文把 16/4 并列为「Loimi 须以」的要求，强度是错的。

**F（不能写成通用规则的一条）。** 同一 RFC 段要求 giaddr 为零时「the relay agent MUST fill this field with the IP address of the interface on which the request was received」——即**接收接口**（client-facing）地址。参考 split 模式填的是 **server-facing（uplink）** 地址，其正当性来自 [RFC 3527 §3](https://www.rfc-editor.org/rfc/rfc3527.txt)：link-selection 子选项 5 把「选子网」与「回程地址」拆开，relay 使用该子选项时「MUST assume that the server … supports the sub-option」，并应只在支持它的 server 上使用。**D。** 仓库要求文本「client-facing 转发在 giaddr 为零时设置自己的 server-facing 地址」把 split 行为写成了通用规则，方向正好与 RFC 1542 相反。正确写法是分模式：普通 relay 填接收接口地址；split relay 填 server-facing 地址**并且必须同时携带 link-selection 子选项**，且该组合只能用于明确支持它的 server。

**F（有条件的义务，不得泛化）。** [RFC 5010 §4](https://www.rfc-editor.org/rfc/rfc5010.txt) 的义务以**自我声明**为前提：“A DHCP relay agent **that claims to conform to this specification** MUST include this suboption in every Relay Agent Information Option it adds”；第二段同样限定 “a relay agent **that supports** the relay-agent-flags suboption MUST always include it”。服务端侧（§5）只规定收到长度 > 1 时 MUST 只评估第一个八位组，且 DHCP 服务器 MAY 使用该信息（不是必须）。

**D（复核修正）。** 这条**不能**读成「任何加 82 的 relay 都必须带子选项 10」。准确表述：Loimi 若声明支持 RFC 5010，则每次加 82 都必须带 10；若声明不支持，加 82 而不带 10 不构成对 5010 的违反。因此它是**能力声明与实现一致性问题**，登记类型是「新增语义（显式声明支持面 + 自检）」，不是「参考违反条款」。参考的普通 relay 不加 82、split relay 加 82 且带 10（`endopt[14] = SUBOPT_FLAGS`），与「支持 5010 时应始终带 10」自洽。同时 [RFC 3527 §4](https://www.rfc-editor.org/rfc/rfc3527.txt) 引述 3046 §2.1 的零 giaddr 丢弃规则，可作二次佐证。

**U。** `remote-id = ifindex` 是私有用法（RFC 3046 §3.2 要求 remote ID 全局唯一、SHOULD 仅按精确字节匹配），与任何 RFC 无关；此处只记录为“参考私有约定”，不构成差异登记对象。

---

## 3. 「服务端保留 option 静默跳过」不能整体登记为规范修正

参考实现 [`rfc2131.c:2881-2889`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2881-L2889>) 在配置 option 循环里 `continue` 掉 81/57/52/0/255/58/59。把这条整体写成“参考偏离规范、Loimi 改为显式失败”，会**反向制造偏离**。逐项核对 [RFC 2131 §4.3.1 表 3](https://www.rfc-editor.org/rfc/rfc2131.txt)：

| 选项 | 表 3 的服务器义务 | 参考行为是否偏离 |
| --- | --- | --- |
| 55 Parameter request list | OFFER/ACK `MUST NOT` | 不偏离（不得出现在应答里） |
| 57 Maximum message size | OFFER/ACK `MUST NOT` | 不偏离 |
| 52 Option Overload | 表 3 **没有为 52 单列一行**，因此归入 “All others MAY”；52 的实际用法由 RFC 2131 §4.1 规定（“the 'option overload' option MUST appear in the 'options' field”） | 不偏离：参考不把 52 当可配值，只是把该角色留给自身逻辑 |
| 58/59 T1/T2 | §4.4.5：“The server SHOULD return T1 and T2”；默认 0.5/0.875 lease，且 SHOULD 加随机 fuzz、按剩余租期调整 | 不偏离：参考在 [`rfc2131.c:2749-2781`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2749-L2781>) 单独合成 `t1val=lease/2`、`t2val=7/8·lease` 并减 fuzz，跳过的是**同号配置项**而非该选项的角色 |
| 81 Client FQDN | [RFC 4702 §4](https://www.rfc-editor.org/rfc/rfc4702.txt)：服务器按位规则生成并回填（清 S/O/N、复制 E、必要时置 O）为 MUST；「SHOULD send its notion of the complete FQDN」与「**SHOULD** set the RCODE1 and RCODE2 fields to 255」为 SHOULD | 不偏离：参考在 [`rfc2131.c:2816-2867`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2816-L2867>) 分支单独生成（注释明写忽略 `--dhc-option=81` 的配置），并置 RCODE=255 |
| 0 / 255 | PAD / End，不是选项 | 不适用 |

**F（复核修正，52 的强度）。** 前文把 52 写成「由服务器自己决定并置位，不是可配置的应答值」，据此主张「Loimi 也不得把它作为可配应答值」是**越权**：表 3 既未禁 52，也未要求它，52 属 “All others MAY”。RFC 2131 §4.1 约束的是**服务器自己发 overload 时的报文布局**，不是管理员能否配置。因此：
- 「禁止把 52 作为可配应答值」只能是 **Loimi 的设计选择**（理由是 overload 属报文预算策略、须与最终字节布局一起裁决），不能引条款说参考或配置方违规。
- 若 Loimi 允许配置 52，必须同时保证 §4.1 的布局一致性（`file`/`sname` 被占用时不得再兼作 bootfile 通道），否则才是真偏离。

**F（复核修正，81 的强度）。** RFC 4702 §4 中 **RCODE1/RCODE2 置 255 是 SHOULD**，不是 MUST（原文 “The server SHOULD set the RCODE1 and RCODE2 fields to 255”）。§2 另指出这两个字段已 deprecated。因此「RCODE 必须为 255」不能作为验收的 MUST 向量。

**F（真正可判定的偏离只在一处）。** 参考的**配置解析层**对部分号是拒绝的（`option:<name>` 路径检查 `OT_INTERNAL`，[`option.c:1488-1496`](</home/vcup/projects/dnsmasq/src/option.c#L1488-L1496>)），但对**纯数字**写法不检查该位（`new->opt = atoi(arg); option_ok = 1`，[`option.c:1480-1486`](</home/vcup/projects/dnsmasq/src/option.c#L1480-L1486>)），于是同一号的接收/拒绝取决于该号在 `opttab` 里有没有类型（例如 52/57/61/81 标 `OT_INTERNAL`，58/59 未标）。**这是配置校验矩阵的偶然性，不是条款问题**，因此它的登记类型是「新增语义（配置期显式校验 + 迁移诊断）」，可以引用需求文档的配置校验要求，但**不能**引用某条 RFC 说参考违反了它。

**D。** 验收条目应把「保留 option」拆成三类，否则会出现两类错误：

1. **表 3 明文禁止（合规）**：55/57 及 0/255 —— Loimi 也不得把它们作为可配应答值。这是规范要求。
2. **服务器合成（合规）**：58/59/81 —— 可从配置接受但必须走合成路径、校验取值（T1<T2<lease），取值非法时显式失败；这是 Loimi 的**校验新增语义**，不是修正参考的协议行为。81 的 RCODE=255 按 SHOULD 处理。
3. **表 3 允许但 Loimi 选择禁配（设计选择）**：52 —— 须写明理由（overload 是报文预算决策）与替代路径，不得写成条款要求。
4. **配置层拒绝（参考实现偶然）**：同一号在数字/具名两种写法下行为不同 —— 这才是「参考实现不一致」的可判定事实，登记为新增语义并给迁移诊断。

### 3.1 F：DHCPv4 option 61 回显义务（条件 MUST）

[RFC 6842 §3](https://www.rfc-editor.org/rfc/rfc6842.txt)（Standards Track，`Updates: 2131`）明确修改 RFC 2131 §4.3.1 表格：

> “If the 'client identifier' option is present in a message received from a client, the server MUST return the 'client identifier' option, unaltered, in its response message.”

并给出替换表：client identifier（**客户端发过**）在 DHCPOFFER/DHCPACK/DHCPNAK 全部 `MUST`；**未发过**则 `MUST NOT`。义务以「客户端是否发过」为条件，不是无条件回显。

参考实现的事实：option 61 的**唯一**写出点在 [`rfc2131.c:1195-1197`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1195-L1197>)，该处位于 `case DHCPLEASEQUERY:`（[`rfc2131.c:1067`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1067>) 起）分支内，且受 `in_list(req_options, OPTION_CLIENT_ID)` 门控；普通 OFFER/ACK 路径（[`rfc2131.c:1740-1749`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1740-L1749>)）不写该选项。除 `--dhcp-option=61,…` 被人为配置外，普通应答不回显客户端送来的 client identifier。

**D。** 这是**条款级条件 MUST 偏离 + 源位置**齐全的一项，正好满足 ADR-005 的举证要求，且现有文档未登记。它的可观察后果不是理论性的：RFC 6842 §2 指出，`chaddr` 全零时若应答缺 `client identifier`，合法的 DHCPOFFER/ACK/NAK **MAY** 在 relay 处被丢弃，客户端也无法仅凭 `xid` 确认应答归属（`xid` 在子网内不保证唯一）。这是 MAY 级后果，不能写成“必然被丢弃”。Loimi 应登记为规范修正并新增验收向量（客户端带 61 → OFFER/ACK/NAK 逐字节回显；客户端不带 → 三种应答均不得出现；`chaddr` 全零的组合单独一条）。

### 3.2 F（复核修正）：DHCPv6 option 61 与 59/60/62 不是同一类

前文把「option 61 回显」当作可跨 v4/v6 统一的条目，并把 v6 的 61 与 59/60/62 一起按 ORO 门控描述。**这条外推不成立**，三条事实各自独立：

| 事实 | 内容 | 依据 |
| --- | --- | --- |
| v6 61 的方向与 v4 相反 | RFC 5970 §3.3：客户端 MAY 用该选项**发送**受支持架构列表（最偏好在前）；**服务器**在客户端用过该选项时 SHOULD 回送，且回送列表 MUST 只含客户端最初查询过的类型、MUST 按降序优先级 | [RFC 5970 §3.3](https://www.rfc-editor.org/rfc/rfc5970.txt) |
| v6 61 无 v4 式回显义务 | RFC 5970 未给 v6 61 任何“MUST 原样回显客户端所发内容”的条款；RFC 6842 只更新 RFC 2131（DHCPv4），不涉及 DHCPv6 | RFC 6842 `Updates: 2131` |
| v6 61 不可列入 ORO | [IANA DHCPv6 参数](https://www.iana.org/assignments/dhcpv6-parameters/dhcpv6-parameters.xhtml) 的 “Client ORO” 列对 61 标 **No**，表注：「a 'No' means that the option MUST NOT be included (and servers SHOULD silently ignore that option code if it appears in a client's Option Request option)」；59/60/62 均标 **Yes** | IANA 注册表表注 |

**D（复核修正）。** 由此产生四条互不相同的规则，不能合并为「59–62 统一按 ORO 门控」：

1. **v4 61**：条件 MUST 回显（§3.1），与 ORO/PRL 无关——按 RFC 6842 的表，即使客户端 PRL 没请求也要回显。
2. **v6 59/60/62**：Client-ORO=Yes，按 RFC 9915 §21.7 的常规 ORO 门控（见 §5.1）。
3. **v6 61**：客户端发、服务器**按客户端是否发过**决定是否回送（SHOULD），**不经 ORO**；若客户端错误地把它列进 ORO，服务器 SHOULD 静默忽略该 code。
4. **v6 61 的回送内容受结构约束**：MUST 只含客户端查询过的架构、MUST 降序；这与「原样回显」相反——服务器须**裁剪与排序**，不是复制。

**U。** RFC 5970 §4 的原文是「The option-codes of these options **MAY** appear in the Option Request option…」，与 IANA 对 61 标 No 表面上不一致。可调和的读法是 §4 描述的是**可能出现的场景**（MAY 出现）而非**客户端应当请求**，IANA 表描述的是客户端**规范行为**（MUST NOT 列入）；两者约束对象不同。但这是本文的推断，未在任何一手文本中见到冲突的显式裁决，故保留为 **U**，不在验收里依赖任一方。

### 3.3 F：无 PRL 时的应答集合

参考 [`rfc2131.c:2245-2251`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2245-L2251>)：`in_list()` 在 `list == NULL` 时返回 1，注释 “If no requested options, send everything, not nothing.”。RFC 2131 §4.3.1 允许服务器返回“specific to this client/class/subnet”的额外参数，因此**发送全部不违反条款**，但它是一个需要显式选择的策略（客户端可能因此收到远超期望的 option 集合）。登记类型：显式兼容选项或有意差异，取决于 Loimi 默认值。

---

## 4. DNS over TCP：条款依据与必须保留的可观察语义

现行规范是 [RFC 7766](https://www.rfc-editor.org/rfc/rfc7766.txt)（Standards Track，`Obsoletes: 5966`，`Updates: 1035, 1123`；另有 [RFC 8490](https://www.rfc-editor.org/rfc/rfc8490.txt) 与 [RFC 9103](https://www.rfc-editor.org/rfc/rfc9103.txt) 更新它，均限会话/区传送范围）。RFC 7766 与 RFC 5970 均无勘误。

| 段落 | 义务 | 强度 |
| --- | --- | --- |
| §5 | recursive server/forwarder MUST support TCP；应答 MUST 用查询到达的同一传输，TCP 时 MUST 是同一条连接 | MUST |
| §6.2.1 | 客户端与服务器 SHOULD 支持**同一条持久连接上的复用** | SHOULD |
| §6.2.1.1 | 服务器（尤其 recursive）**MUST expect** 收到流水线查询；SHOULD 并发处理；SHOULD 应答全部流水线查询 | MUST / SHOULD |
| §6.2.2 | 客户端 MUST 尽量少开并发连接；服务器 MAY 对每客户端 IP/子网设并发上限，且 SHOULD 明显宽于客户端 | MAY / SHOULD |
| §6.2.3 | 服务器默认空闲期 RECOMMENDED 为“on the order of seconds”；SHOULD 在**收到完整 DNS 消息**时重置空闲计时，而非收到任意片段（防 slow-read） | RECOMMENDED / SHOULD |
| §6.2.4 | 若客户端在未发完所有应答前关闭会话，服务器 MUST NOT 再尝试发送这些应答 | MUST |
| §7 | stub/recursive resolver MUST 能处理乱序应答；recursive SHOULD 并行处理并可能乱序返回；客户端 MUST 用 Message ID（含 question 时还须 QNAME/QCLASS/QTYPE）匹配 | MUST / SHOULD |
| §8 | 长度字段与消息 SHOULD 一次写入；服务器 MUST NOT 仅因首次 read 未含完整消息就关闭连接 | SHOULD / MUST |

参考实现的对应事实：

| 事实 | 位置 |
| --- | --- |
| 每条被接受的 TCP 连接 fork 一个子进程 | [`dnsmasq.c:2135`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2135>)、[`2143`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2143>)、[`2260`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2260>) |
| 子进程绝对寿命 150 s（`alarm` 一次性设置，不按活动重置） | [`config.h:19`](</home/vcup/projects/dnsmasq/src/config.h#L19>)、[`dnsmasq.c:2193`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2193>)、[`2308`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2308>) |
| 并发连接上限默认 20，`--max-tcp-connections` 可配 | [`config.h:18`](</home/vcup/projects/dnsmasq/src/config.h#L18>)、[`option.c:5450-5457`](</home/vcup/projects/dnsmasq/src/option.c#L5450-L5457>) |
| 监听 fd 仅在有空槽时才 poll；无空槽时不 accept | [`dnsmasq.c:1921-1926`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1921-L1926>)、[`2000-2015`](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2000-L2015>)；内核 backlog 32（[`network.c:961`](</home/vcup/projects/dnsmasq/src/network.c#L961>)、[`config.h:22`](</home/vcup/projects/dnsmasq/src/config.h#L22>)） |
| 单连接内**串行**处理：读一条 → 解析 → 写出 → 再读 | [`forward.c:2430-2756`](</home/vcup/projects/dnsmasq/src/forward.c#L2430-L2756>)（`while (1)` 内先 `read_write` 读查询、末尾 `read_writev` 写应答后回到循环头；无并发/乱序路径） |
| 单连接查询数上限 100，超出即 break 关连接 | [`config.h:20`](</home/vcup/projects/dnsmasq/src/config.h#L20>)、[`forward.c:2441-2442`](</home/vcup/projects/dnsmasq/src/forward.c#L2441-L2442>) |

**D（复核修正：不得把 RFC 7766 读成比原文更强）。** 前文用 RFC 7766 支撑「规范要求连接上限可配」「禁止 fork」「禁止绝对寿命」，这三条**都不在原文档中**。逐条对照：

| 主张 | RFC 7766 的实际内容 | 结论 |
| --- | --- | --- |
| 「规范要求连接上限可配」 | §6.2.2 只说服务器 **MAY** 对每客户端 IP/子网设上限（“servers MAY impose limits”），并未要求**可配**，也未要求任何具体机制 | **无依据**。上限存在与否、是否可配都是实现/运维选择 |
| 「规范禁止 fork-per-connection」 | 全文无任何进程模型约束；它约束的是**可观察行为**（复用、流水线、超时、乱序、上限不得阻碍复用） | **无依据**。同一行为可用进程、线程或异步 IO 实现，规范不选边 |
| 「规范禁止绝对寿命」 | §6.2.3 只说默认空闲期 **RECOMMENDED** 为 “on the order of seconds”，且 SHOULD 在收到**完整消息**时重置；并明说 “the idle period can vary dynamically” 且服务器 MAY 允许更长的空闲期 | **无依据**。绝对寿命与「按完整消息重置」不同，但后者是 SHOULD 而非 MUST，登记为差异即可，不能称违约 |

**D。** 因此支持 ADR-005「不照搬进程模型」的正确论证不是「条款禁止 fork」，而是三条较弱但站得住的事实：

1. 参考的 150 s 绝对寿命、20 槽上限、100 查询上限是**实现参数**；把参数变成 interface 约束会妨碍满足 §6.2.1/§6.2.1.1 的复用与流水线 SHOULD。
2. §6.2.1.1「服务器 MUST expect 收到流水线查询」与参考的单连接串行处理（`forward.c:2430-2756` 无并发/乱序路径）是**可观察层面的张力**：串行实现仍在「应答全部流水线查询」的 SHOULD 范围内，但达不到 §7「recursive SHOULD 并行处理并可能乱序返回」。
3. §8「服务器 MUST NOT 仅因首次 read 未含完整消息就关闭连接」是**唯一可直接判定的 MUST**，与进程模型无关；参考走阻塞 `read_write` 累读，不违反它。

**D。** 可登记为差异的（按强度排序）：
- **MUST 层**：§5「应答 MUST 用同一连接」；§6.2.4「客户端已关闭则 MUST NOT 再发」；§8「不得因首包不完整关连接」；§7「客户端 MUST 用 Message ID 匹配（提供方视角是 MUST 保证 ID 唯一）」。这些是任何实现都必须守住的。
- **SHOULD 层**：复用、流水线并发、按完整消息重置空闲、并行与乱序返回、上限宽于客户端。参考在「重置空闲」（绝对寿命）与「并行/乱序」（串行）上偏离，登记为显式差异；不实现也不构成违约。
- **MAY 层**：设并发上限、零超时、DSO/keepalive 参数。属实现选择。

4. **整块覆盖缺口仍然成立**：仓库全部文档 0 处引用 RFC 7766。按 ADR-005「规范职责也计入覆盖」，DNS 模型应新增 DNS-over-TCP 的规范职责条目（至少覆盖上列 MUST 层四项），而不是把它隐藏在“参考如此”之下。

**U。** RFC 7766 §6.2.3 的 “on the order of seconds” 无数值，且被 RFC 8490 的 DSO 会话参数细化；本次未读 DSO TLV 细节，Loimi 若要支持 edns-tcp-keepalive/DSO 须另行核查。

---

## 5. RFC 5970 与 PXE 架构编号

### 5.1 F：59–62 的条款

| 项 | 条款 | 强度 |
| --- | --- | --- |
| §3 总则 | boot-file-url（59）是**唯一**“mandatory for booting”，其余可选 | 定义 |
| §3.1 opt 59 | URL MUST 符合 STD 66（RFC 3986）；字符串**不带 NUL**；主机为 IPv6 地址时 MUST 加 `[` `]` | MUST |
| §3.2 opt 60 | 多段 UTF-8 字符串，每段前置 16-bit `param-len`；`option-len` 不含 code/len；固件 MUST 按出现顺序传递 | MUST |
| §3.3 opt 61 | `option-len` **MUST be an even number greater than zero**；客户端 MAY 送列表，最偏好在前；客户端用过该选项时服务器 SHOULD 回送以说明 boot file 支持的 pre-boot 环境；回送列表 **MUST 只含客户端最初查询过的类型**，且 **MUST 按降序优先级**排列 | MUST / SHOULD |
| §3.4 opt 62 | `option-len` = 3（Type/Major/Minor） | 定义 |
| §4 | 这些选项 MUST NOT 出现在除 Solicit/Advertise/Request/Renew/Rebind/Information-Request/Reply 之外的消息；option-code MAY 出现在相应消息的 ORO 中 | MUST NOT / MAY |
| §6 | 新注册表 “Processor Architecture Types”，Expert Review；初值取自 RFC 4578 §2.1 | — |

**F（与 DHCPv6 基规范的交叉）。** RFC 5970 的规范引用是 RFC 3315；其后的更替链是 [RFC 8415](https://www.rfc-editor.org/rfc/rfc8415.txt)（`Obsoletes: 3315, 3633, …`）→ [RFC 9915](https://www.rfc-editor.org/rfc/rfc9915.txt)（2026-01，STD 102，`Obsoletes: 8415`）。RFC 9915 §21.7 原文：“Other top-level option codes **MUST appear in the Option Request option or they will not be sent by the server**.” 这与 RFC 5970 §3「59 是 boot 的 mandatory 选项」并不矛盾，但**改变了它的读法**：59 是“若要能启动则必须有的选项”，不是“服务器无需 ORO 就应主动发送的选项”。

**D（复核修正：无 ORO 不发送是合规选择之一，不是唯一读法）。** RFC 9915 §21.7 有两句需要分开读：前句是「Other top-level option codes MUST appear in the Option Request option **or they will not be sent by the server**」，后句在 §21.7 与 §21.3/§21.4 相关段落反复允许「The server MAY return additional options to the client if it has been configured to do so」。因此：

- **合规选择 A（ORO 门控，推荐默认）**：ORO 缺席或未列 59–62 时不发送。这是 RFC 9915 描述的常规路径，也是与「Client-ORO=Yes」一致的做法。
- **合规选择 B（配置性额外发送）**：服务器可因配置主动发送 59–62，属 §21.3/§21.4 明文允许的 MAY（返回额外选项）。参考实现「ORO 缺席则整个门控被跳过、全发」（[`rfc3315.c` 的 `if (!(...) && oro)` 结构](/home/vcup/projects/dnsmasq/src/rfc3315.c)）落在此类，登记为**有意差异或兼容选项**，不是缺陷。
- **不合规的只有一种**：把「59 必须无条件发送」写成实现义务或验收判据——那会把 MAY 升格为 MUST，并与 9915 §21.7 冲突。

前文把选择 A 写成「符合现行基规范」而只把 B 说成「登记为有意差异」，措辞上把 A 当成了唯一合规读法；实际两者都合规，差别在默认值与可诊断性。

### 5.2 F：架构编号的现行权威

- [RFC 4578 §2.1](https://www.rfc-editor.org/rfc/rfc4578.txt) 是 **Informational**，其表格把 7 列作 “EFI BC”、9 列作 “EFI x86-64”，并与 `option-len` 偶数且 > 0 的要求、以及“MUST be present in all DHCP and PXE packets sent by PXE-compliant clients and servers”并列。
- **已核实勘误**：[Errata ID 4624](https://www.rfc-editor.org/errata/eid4624)（Verified, Technical, 2016）指出 7 与 9 应对调，实际 UEFI 实现用 7 表示 EFI x86-64；[IANA Processor Architecture Types](https://www.iana.org/assignments/dhcpv6-parameters/dhcpv6-parameters.xhtml) 与之一致：`0x07 x64 UEFI`、`0x09 EBC`。
- IANA 现表已远超 RFC 4578：`0x0a ARM 32-bit UEFI`、`0x0b ARM 64-bit UEFI`、`0x0c PowerPC Open Firmware`、`0x0f–0x14` 各类 “boot from http”、`0x15–0x18` U-Boot、`0x19–0x1e` RISC-V、`0x1f/0x20` s390、`0x21–0x24` MIPS/Sunway、`0x25` LoongArch。
- Intel PXE 2.1 表 2-1 自身的架构表只列 **0–5**（IA x86 PC / NEC PC98 / IA64 PC / DEC Alpha / ArcX86 / Intel Lean Client），并规定 option 93 长度 2、option 94 长度 3、option 97 为 UUID（17 字节）、option 60 为大小写敏感的 `PXEClient:Arch:xxxxx:UNDI:yyyzzz`（arch 范围 0–65535，不以 NUL 结尾）、option 57 为最大消息长度、PXE 专用 option 1–63。

**D（不是规范规则的规则）。** 参考用 `if (pxearch >= 6) redirect4011` 对“UEFI 客户端”分流（[`rfc2131.c:993-998`](</home/vcup/projects/dnsmasq/src/rfc2131.c#L993-L998>)）。数值 6 不来自任何规范：PXE 2.1 只到 5，RFC 4578/IANA 的 6/7 恰是 UEFI 系列，但 **IANA 现表里 ≥6 存在大量非 UEFI-boot-server 语义的值**（如 `0x0c` PowerPC Open Firmware、`0x1f/0x20` s390、`0x15/0x16` U-Boot）。因此：

1. `arch>=6 ⇒ 走 4011 重定向` 必须登记为**参考私有启发式**，只能作为兼容模式，不能作为 Loimi 的分类法。
2. Loimi 需要**显式的每架构启动策略**（含“该架构是否为 UEFI/是否走两阶段”），未登记架构走显式 unknown 分支而非数值比较。
3. 若照抄数值阈值，一旦出现 `0x0c` 之类客户端就会得到与规范/固件预期不符的两阶段流程，这是可观察行为差异，可写进验收向量。

---

## 6. 4011 与 ProxyDHCP：PXE 规范定义的条件角色

**F。** Intel PXE 2.1 §2.2.3（存档 PDF 第 17–18 页）原文要点：

- ProxyDHCP 与 DHCP 服务**同机**时监听 **UDP 4011**，“because it cannot share port (67) with the DHCP service”，且 ProxyDHCP 交互发生在标准 DHCP 流程完成之后。
- ProxyDHCP 与 DHCP 服务**异机**时“the Proxy DHCP service listens to UDP port (67) and responds in parallel with the DHCP service”。
- 客户端如何知道要去问 ProxyDHCP：“the DHCPOFFER from the DHCP service contains an Option #60 ‘PXEClient’ tag **without** corresponding Option #43 tags or a boot file name.”

**F（复核修正：4011 有第二个用途，不是 ProxyDHCP 专属）。** PXE 2.1 §2.2.1（Figure 2-1 Step 5）另规定 Boot Server Discovery 报文的目的地本身就可是 4011：“Boot Service Discover to port 67 or 4011”；正文进一步写“This packet may be sent broadcast (port 67), multicast (port 4011), or unicast (port 4011) **depending on discovery control options** included in the previous DHCPOFFER”。因此 4011 同时承载两类交互：

| 用途 | 触发条件 | 依据 |
| --- | --- | --- |
| ProxyDHCP 第二阶段（取启动信息） | DHCPOFFER 带 option 60 `PXEClient` 但**无** option 43 或无 bootfile → 客户端到 4011 | §2.2.3，Figure 2-3 |
| Boot Server Discovery（找 boot server） | DHCPOFFER 的 PXE 扩展标签含 discovery control 位（bit 0 禁广播发现、bit 1 禁多播发现等）→ 可走多播/单播 4011 | §2.2.1 Step 5，表 2-1 的 `PXE_DISCOVERY_CONTROL` |

**D。** 这改变了 4011 的资源建模：它不是一个「ProxyDHCP 端口」，而是**PXE 启动第二阶段/Boot Server Discovery 的共同目的地**。二者可能在同一监听器上被不同类型的请求命中，验收须按报文内容（是否含 boot server type 字段）区分，而不是按端口推断角色。前文只写 ProxyDHCP 是漏项。

**F（客户端侧的可观察接受条件，仅限 iPXE）。** iPXE `master@b847e5f`：

- `PXE_PORT 4011`（[`src/include/ipxe/dhcp.h:33`](https://github.com/ipxe/ipxe/blob/b847e5f0734f6130c6ee1a4cacdcff508e7aaa3e/src/include/ipxe/dhcp.h#L33)）；
- ProxyDHCP 请求把 server-id 设为 proxy 地址、目的端口设为 4011（`dhcp_proxy_tx`）；
- 接受条件：`peer->sin_port == 4011` **且** msgtype ∈ {OFFER, ACK} **且** server-id 与 proxy 地址一致 **且** 报文含 PXE opts，任一不满足即丢弃（`dhcp_proxy_rx`）；
- ProxyDHCP offer 的识别靠 **option 60 以 "PXEClient" 前缀开头**（`has_pxeclient`），而不是靠端口；
- 除非 `no-pxedhcp` 置位，客户端要等 ProxyDHCP 应答或超时才进入 REQUEST（`DHCP_DISC_PROXY_TIMEOUT_SEC`）。

**D（复核修正：iPXE 的四元组不得泛化为客户端契约）。** 前述 (端口 4011, server-id 匹配, msgtype ∈ {OFFER,ACK}, 含 PXE opts) 是**iPXE 这一实现**的过滤器，不是 PXE 2.1 对所有客户端的要求。理由是 iPXE 自身的 `has_pxeclient` 用 option 60 前缀判定，而 PXE 2.1 把「是否去问 ProxyDHCP」定义为「DHCPOFFER 有 option 60 但没有 option 43 或 bootfile」——两者判据不同，且其它固件实现未必相同。因此：

1. 该四元组只能用作**该客户端的兼容性测试判据**，不得写成 Loimi 的服务端合同义务。
2. Loimi 的义务应按 PXE 2.1 的叙述侧写：发出可被「option 60 存在 + 无 option 43/bootfile」规则识别的 OFFER，或按 discovery control 提供 boot server 列表；具体固件接受度保持 **U**。
3. 验收须能区分「服务器没发」「客户端按自身规则过滤」「客户端固件未实现该路径」三种结果——把 iPXE 的丢弃记为「服务器失败」是错误归因。

**D。** 三条设计判断受影响：

1. 4011 是**规范角色**而非“既成事实”，但它是**有条件**的：只有与 DHCP 地址服务同机时 ProxyDHCP 才占 4011；异机时它占 67 并与地址服务并行应答。资源协调模型必须能表达「ProxyDHCP 可占 67（并行 responder）」与「ProxyDHCP 占 4011（同机第二阶段）」两种形态，且两者的冲突语义不同——前者与地址 server 是**逻辑**角色冲突（同口两个 responder），后者是**套接字**资源冲突。此外 4011 还承接 Boot Server Discovery，其请求方与响应内容与 ProxyDHCP 不同。
2. 原先的「地址应答 / 启动决策 / 资料交付 / 客户端执行」分账仍然成立；后续验收已另补 `response_build`（逐项 option 与最终字节布局），因此当前为五态，不能把报文构造省略隐含进启动决策；ProxyDHCP 报文能否被特定客户端接受取决于该固件的过滤器（iPXE 见上），不能由端口或 option 60 单独担保。
3. `no-pxedhcp`（iPXE 私有封装 option 176）只影响客户端等待时长，不影响服务器义务；不得据此推断 ProxyDHCP 已废弃。

**U。** PXE 2.1 是厂商规范（Intel，1999-09-20），无 IETF 状态、无勘误机制；本次仅取得 Wayback 存档副本。真实 UEFI HTTP Boot 固件行为、以及 `option 43` 之外的厂商扩展未测。

---

## 7. TFTP：blksize 违规与末包判据写法

| 条款 | 原文要点 | 参考实现 |
| --- | --- | --- |
| [RFC 2347](https://www.rfc-editor.org/rfc/rfc2347.txt) "Negotiation Protocol" | 服务器 **must not** 在 OACK 里加入客户端未请求的选项；不支持的选项应省略而**不得**回 ERROR；「If the value of a supported option is invalid, the specification for that option will indicate whether the server should simply omit the option from the OACK, respond with an alternate value, or send an ERROR packet, with error code 8」；请求报文最大 512 八位组（该 RFC 无编号章节，按节标题引用） | 只回已知项（与条款一致） |
| [RFC 2348](https://www.rfc-editor.org/rfc/rfc2348.txt) "Blocksize Option Specification" | 合法值 **8–65464**；「The specified value must be **less than or equal to** the value specified by the client」。**RFC 2348 未规定请求值非法时服务器该怎么做**；它提到的 ERROR code 8 是**客户端**收到 OACK 后的退出手段，不是服务器的非法值处置 | [`tftp.c:385-398`](</home/vcup/projects/dnsmasq/src/tftp.c#L385-L398>)：`if (val < 1) val = 1`，即 `blksize=0` 回 OACK **1**；**既低于合法下界 8，也大于客户端请求的 0** |
| [RFC 2349](https://www.rfc-editor.org/rfc/rfc2349.txt) "Timeout Interval Option Specification" | 合法值 1–255；OACK 值 must **与客户端值相同** | 上限钳到 255，与条款一致（对非法值只做向下钳） |
| [RFC 7440 §3](https://www.rfc-editor.org/rfc/rfc7440.txt) | 合法值 1–65535；OACK 值 must ≤ 客户端值 | 钳到 `TFTP_MAX_WINDOW`=32（[`tftp.c:412-421`](</home/vcup/projects/dnsmasq/src/tftp.c#L412-L421>)），向下钳属允许 |

**F（可判定差异，两处独立违规）。** `blksize=0` 时参考回 OACK `blksize=1`，同时违反两条：
1. **合法域**：RFC 2348 规定 8–65464，1 越界。
2. **上界**：「OACK 值 must ≤ 客户端值」，1 > 0，越界。

**D（复核修正：`0–7` 不能靠上钳到 8 修）。** 直觉修法「把 <8 抬到 8」会**制造第二类违规**：客户端请求 0–7 时，8 > 请求值，仍违反 ≤ 约束。而 RFC 2348 **没有**规定非法请求值的处置方式（见上表），RFC 2347 则把这件事交给具体选项定义——两处都没给答案。因此三种处理都是**设计选择**，须显式写明：

| 客户端请求 | 可选处理 | 条款状态 |
| --- | --- | --- |
| 0–7（非法值） | ①略过该选项（OACK 里不含 blksize，退回 512 默认）②回 ERROR code 8 终止 ③向下钳到 ≤ 请求值（但 0–7 无合法下界可达，故 ③ 实际不可行） | **U/无条款**：RFC 2348 未规定；RFC 2347 的「省略不支持的选项」与「非法值由选项定义决定」都不能直接套用，因该值在 RFC 2348 里是**非法**而非**不支持** |
| 8–65464 | 可接受，值必须 ≤ 请求值（可因 MTU/缓冲区向下钳） | RFC 2348 明确 |
| >65464 | 非法值，同 0–7 处理；或向下钳到合法值（此时仍 ≤ 请求值） | 同上 |

因此该项登记为**规范修正 + 显式策略选择**：确定要修正的是「回越界值」（OACK 1 同时违反合法域与 ≤ 约束，任何处理下都不是合格答案）；而「略过 / ERROR」之间的选择属 Loimi 设计判断，须写明默认与可观察结果。

**F（复核修正：末包判据用块层表述）。** 前文让末包判据在 516/512/524 之间择一，这是把**数据报字节数**当判据，而这正是两条 Verified 勘误冲突之处：[eid7167](https://www.rfc-editor.org/errata/eid7167)（Technical, 2024 核验）主张 `< 524`（UDP 头 8 + TFTP 头 4 + 512）；[eid4971](https://www.rfc-editor.org/errata/eid4971)（Editorial, 2019 核验）主张 `< 512`。二者互斥，不得任选其一作为合规判据。

避开冲突的正确表述来自 RFC 2348（它明确取代 RFC 1350 的定长 512 假设）：「The reception of a data packet with a **data length less than the negotiated blocksize** is the final packet.」这是**块层**判据，与 UDP/IP 头长度无关，且在协商块大小 = 512 时与 RFC 1350 的意图等价。

**D。** 验收统一写成：**收到 DATA 的数据长度 < 协商块大小即为末包**；若数据量恰为块大小整数倍，须多发一个零长度 DATA 块。只有在需要描述线缆字节数时才提数据报长度，并同时标注两条勘误冲突与「本实现采用块层判据」。本项不改变实现，只改变举证写法。

---

## 8. 会改变的设计判断（汇总）

1. **option 82 是「默认回显义务 + 具名例外表」，不是任意策略表。** RFC 6607 只允许**具体子选项定义**开例外；未知子选项无定义可援，落回默认回显。可选的是诊断（报告未识别子选项），不是回显与否。
2. **`giaddr=0` + 82 的丢弃必须带“不可信电路”条件**，并补可信下游元素例外（此时不得丢弃、不得重复加 82）。
3. **relay 的 giaddr 填法分模式**：普通 relay 填接收接口地址（RFC 1542 MUST）；split relay 填 server-facing 地址并**必须**同时带 link-selection（RFC 3527），且仅对明确支持的 server 使用。要求文本当前把后者写成通用规则。
4. **跳数：超过 16 是 MUST 丢弃**（参考用 20，允许 17–20 通过，是可判定偏离）；**更低阈值与默认 4 只是 SHOULD**，不实现不构成偏离，只能记为设计选择。验收分两层写。
5. **flags 子选项 10 的义务以自我声明为前提**（RFC 5010 §4 “claims to conform”）：Loimi 若声明支持则每次加 82 必须带 10，否则不构成违反；这是能力声明一致性问题，不是参考违规。
6. **「保留 option 跳过」拆四类**：表 3 明文禁（55/57/0/255）、服务器合成（58/59/81）、**表 3 允许但 Loimi 选择禁配（52，属 “All others MAY”，须写明设计理由）**、配置层偶然不一致。只有最后一类可写成参考不一致。
7. **DHCPv4 option 61 回显是条件 MUST**（RFC 6842 §3，以「客户端是否发过」为条件）且参考缺失：新增规范修正条目与三条验收向量（带 61 / 不带 61 / `chaddr` 全零）。
8. **DHCPv6 option 61 与 59/60/62 不同类**：61 由客户端发送、服务器按「客户端是否用过」回送（SHOULD，非 v4 式原样回显），且 IANA 标 Client-ORO=**No** 故不得列入 ORO；59/60/62 为 Client-ORO=Yes，走常规门控。另有结构性约束：v6 61 的回送 MUST 只含客户端查询过的架构并 MUST 降序，属**裁剪排序**而非复制。
9. **DNS-over-TCP 是整块覆盖缺口，但 RFC 7766 不含「连接上限可配」「禁止 fork」「禁止绝对寿命」**。可按 MUST 层登记的是 §5 同一连接应答、§6.2.4 已关闭不再发、§8 不得因首包不完整关连接、§7 ID 唯一性；复用/流水线/按完整消息重置空闲/并行乱序/上限宽于客户端均为 SHOULD，参考在其中两项上偏离，登记为显式差异即可。
10. **`arch>=6` 是私有启发式**：换成每架构显式策略 + unknown 分支；`arch>=6` 仅作兼容模式。
11. **4011 有两个用途**：同机 ProxyDHCP 第二阶段，以及 Boot Server Discovery（可按 discovery control 走多播/单播 4011）；资源 claim 须表达这两类交互，不能按端口推断角色。异机 ProxyDHCP 用 67 并行。
12. **iPXE 的四元组接受条件是实现选择，不得泛化为客户端契约**；验收须区分「服务器没发 / 客户端按自身规则过滤 / 固件未实现」。
13. **ORO 与 59：两种选择都合规**。无 ORO 不发送（常规路径）与按配置额外发送（RFC 9915 §21.3/§21.4 的 MAY）都成立；不合规的只有把「59 必须无条件发送」写成义务。
14. **TFTP `blksize` 登记为规范修正 + 显式策略选择**：参考回 OACK 1 同时违反合法域（8–65464）与「OACK ≤ 请求值」；`0–7` 不能靠上钳到 8 修（仍 > 请求值），RFC 2348/RFC 2347 均未规定该处置，属设计选择。
15. **TFTP 末包用块层判据**：DATA 数据长度 < 协商块大小；整数倍时补零长度块。数据报字节数不得单引（RFC 1350 两条 Verified 勘误互斥）。

## 9. 证据限制

- **U（方法）**：全部 dnsmasq 事实为静态源码阅读。本文不判定任何运行时行为，也不替代仓库既有 W（实测）记录；源码事实只用于“发现需求/反例/边界”，按 ADR-005 不构成“Loimi 应如此”的理由。
- **U（可观察性）**：DHCPv4 option 61 回显缺失、82 回显无计数、blksize 越界三项都可从源码直接判定，但**未做报文级验证**；三者都应进入 W 型实验而不是直接写成“已复现缺陷”。
- **U（规范强度）**：RFC 4578 与 PXE 2.1 均非 Standards Track。RFC 4578 虽定义 MUST（§1.1 要求语言），仍只能按 Informational 强度引用；PXE 2.1 是厂商规范，其 4011/ProxyDHCP 描述是事实标准而非 IETF 条款。任何“违反 PXE 规范”的主张都须降级表述。
- **U（本次复核引入的未决点）**：RFC 5970 §4 写 option-code「MAY appear in ORO」，IANA 对 option 61 标 Client-ORO=No。两者约束对象不同（前者描述可出现，后者规定客户端规范行为），本文采此调和读法，但未在任何一手文本中见到显式裁决——验收不依赖任一方，且该处只影响 v6 61 的错误列法，不影响 59/60/62。
- **U（无条款的处置）**：TFTP 请求值非法（`blksize` 0–7、>65464）时服务器应忽略选项还是回 ERROR，RFC 2347 交给选项定义、RFC 2348 未规定。本文只断言「不得回越界值」，未断言唯一正确处置。
- **U（勘误）**：RFC 1350 两条 Verified 勘误冲突未决；不得引用任一方作为合规判据。RFC 5970、RFC 7766 经勘误页核查无勘误，但该页可能滞后于最新提交。
- **U（范围）**：本次未读 RFC 8490 的 DSO TLV、RFC 7828 的 keepalive 细节、RFC 3118 DHCP 认证、RFC 6939 DHCPv6 CLIENT_MAC、RFC 8106 RA 选项细则；涉及这些条款的举证仍待补。
- **U（环境）**：PXE 2.1 仅得 Wayback 存档；iPXE 事实固定在 `master@b847e5f`，上游默认分支移动后须重新取址。真实 PXE/UEFI 固件、真实交换机 option 82 注入、真实 DHCPv6 客户端均未测。
- **U（复核边界）**：本轮是 task-4 的引导修复，不是新的独立研究样本；只按 task-7 列出的九项回到一手来源重核，**未重审其余结论**（例如 §2.1 relay 侧条款表、§5.1 59–62 编码条款、§2.3 参考实现位置）未逐条重读原文，若其中含同类强度错误需另立任务。
