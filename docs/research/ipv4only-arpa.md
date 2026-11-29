# ipv4only.arpa：标准解析、历史空答与显式策略

本次只做规范与源码研究，未实施、运行测试或发送网络诊断探针。**F** 为已读官方规范/固定源码事实，**D** 为 Loimi 合同，**U** 为未验证项。用户报告此前 `web_fetch` 的 `getaddrinfo ENOTFOUND ipv4only.arpa` 是 Landscape 网关对该查询回答为空所致；这是 **user-reported 现场归因**，不等于作者抓包复现。本轮已用 `web_fetch` 取得 [RFC 7050 原文](https://www.rfc-editor.org/rfc/rfc7050.txt)及 [RFC 8880 原文](https://www.rfc-editor.org/rfc/rfc8880.txt)，均 HTTP 200；后者更新前者。历史抓取失败与规范核验分别保留，RFC 2308/8767 的未读状态不因此自动关闭。后续按用户要求增加提交历史与策略用途研究：默认标准解析仍按角色核验，但显式阻断、发现抑制、兼容或实验策略可以单独设计和保留，不能把“该输出不是标准答案”直接推成“任何场景都不许提供该能力”。下文 **H** 专指有待验证的动机假说，不冒充作者原意。

## 1. F：规范先区分角色，再区分查询类型

`ipv4only.arpa.` 用于发现接口上的 NAT64 合成前缀，不是连通性测试网站。它固定有 A=`192.0.0.170`、`192.0.0.171`，没有其他 IPv4/原生 IPv6 地址；经 DNS64 查询时，AAAA 来自该网络实际 NAT64 前缀与这两个 IPv4 地址的合成。多个前缀可产生多对 AAAA。其子域不存在。见 [RFC 8880 §2](https://www.rfc-editor.org/rfc/rfc8880.html#section-2)、[§7.1 开头](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.1)。

| 角色 | 规范要求及强度 | 不能据此推导的行为 |
| --- | --- | --- |
| 普通应用 | 正常处理用户输入时照常调用解析 API；应用可专门使用此名发现前缀。§7.1 item 2 | 所有应用必须自行合成 A/AAAA |
| 名称解析 API/library | **MUST** 识别；此名及子域查询 **MUST** 发给目标接口通过 RA、DHCPv6 或其他配置机制学到的 resolver，而非任意手工/VPN/loopback override；多接口客户端 **MUST** 使用接口感知 API。结果仅对相应接口有效。§7.1 item 3 | 一个设备只有一个 Pref64；选最快的公共 DoH 即等价；所有查询直接本地返回固定 A |
| 传统 forwarding recursive resolver，例如未启用 DNS64 的家用网关 | **SHOULD NOT** 特殊处理此名或子域；透传使其上游 DNS64 能告知正确前缀。§7.1 item 4 | 为所有查询硬编码空答，或要求每个普通转发器在本地合成 A |
| 传统 iterative recursive resolver，未显式配套 NAT64 合成 | 无需识别或采取特殊动作。§7.1 item 4 | 没有 NAT64 配置也应伪造 AAAA |
| 显式为配套 NAT64 执行合成的 DNS64 recursive resolver，forwarding/iterative 都包括 | **MUST** 识别此名和子域；**MUST NOT** 为解析此名查询 NS 或其他权威服务器；**MUST** 作为该 zone 的权威立即回答，DS 查询除外。§7.1 item 4 | 把全部 `.arpa` 声明为本地权威；绕过 DS 普通解析；复制示例前缀即宣称 NAT64 可用 |
| 普通权威服务器软件 | 无需特殊处理；负责该名称的运营方须提供规定记录及 insecure delegation。§7.1 items 5–6 | 每个任意 zone 的权威服务器都需接管它 |

表的逐项依据是 [RFC 8880 §7.1](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.1)。其中 traditional forwarding 原文为 “SHOULD NOT recognize 'ipv4only.arpa' as special”；DNS64 的原文为 “MUST act as authoritative for this zone”。两者不能压成一条“所有 resolver 都必须本地回答”的规则。

### A、AAAA、其他类型并非都要正答案

| 输入/前提 | 规范所定义的结果 |
| --- | --- |
| apex A，成功取得规定答案 | 两条 A：`192.0.0.170` 与 `192.0.0.171`；DNS64 **MUST** 本地生成，普通转发器走正常上游路径 |
| apex AAAA，无 DNS64 合成的普通解析路径 | 该名称没有原生 AAAA；NOERROR/NODATA 是合理结果，不能强制正答或擅加 `64:ff9b::/96` |
| apex AAAA，经正确配置的 DNS64 | **MUST** 返回与配套 NAT64 的实际前缀相符的合成地址；不得用其他接口/VPN的前缀替代 |
| DNS64 的 apex 其他 QTYPE，DS 除外 | **MUST** 返回 negative “no error no answer”，即 NOERROR/空答案；不是 NXDOMAIN |
| DS 查询 | 按普通路径解析，以允许客户端验证 insecure delegation；不得套用统一空答短路 |
| DNS64 的子域，例如 `x.ipv4only.arpa. A` | **MUST** 立即 NXDOMAIN；不继承 apex 的固定地址 |

依据：[RFC 8880 §7.1 item 4](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.1-7.4.4)。普通解析的超时、SERVFAIL 和没有 AAAA 是不同结果；规范不要求遇到网络失败时凭空伪造成功。

### 发现客户端与缓存

**F.** [RFC 7050 §3](https://www.rfc-editor.org/rfc/rfc7050#section-3)要求需要发现信息的节点发送 AAAA 查询，并将 CD 置 0；IPv6-only 和 dual-stack 都可使用。节点须检查全部 AAAA，按标准嵌入位置识别已知 IPv4 值，不能把任意 AAAA 当有效 Pref64。AAAA 未获正答时 **MAY** 再查 A；负答或超时可能表示未提供 DNS64、被过滤或解析故障，不是“确定网络没有 NAT64”的唯一证明。

该节还要求节点 **SHALL** 缓存发现答复，负答后重试 **MUST** 遵守其 TTL，**SHOULD** 在合成 AAAA 的 TTL 到期前十秒重新发现。这是发现节点行为，不是把十秒当全产品 DNS TTL。接口作用域由 [RFC 8880 §7.1 item 3](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.1-7.3.2)约束；缓存命中不能把接口 A 的结果交给接口 B。**D：**接口存在期、前缀/配置变化必须进入发现状态的有效性判断，不能给旧前缀无限 stale 续命。

**F.** [RFC 7050 §3.2.1](https://www.rfc-editor.org/rfc/rfc7050#section-3.2.1)明示 “Clients MUST NOT send a connectivity check” 到该查询返回的地址；其用途不是通用探针目标。测试只能验证解析与合成语义，不以连接 `192.0.0.170/171` 或其合成地址成功为验收条件。

## 2. F：DNSSEC 与 PTR 的适用条件

**DNSSEC。** [RFC 8880 §5](https://www.rfc-editor.org/rfc/rfc8880.html#section-5)明确纠正 RFC 7050 对该 zone 必须签名的旧要求：`ipv4only.arpa` **MUST** 为 insecure delegation；DNSSEC-capable resolver **MUST NOT** 尝试验证该名的 AAAA 答案。DNS64 无权威私钥，合成 AAAA 不能冒充权威签名数据。DS 正常查询的例外仍保留。这个特例不授权关闭其他名称的 DNSSEC，也不等于已认证当前网络；节点可用受信运输及独立机制校验网络信息。

**IPv4 反向名称。** [RFC 8880 §7.2](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.2)定义 `170.0.0.192.in-addr.arpa.`、`171.0.0.192.in-addr.arpa.` 各自仅有 PTR→`ipv4only.arpa.`，其他类型 NOERROR/空答案，子域 NXDOMAIN。名称解析 API/library **SHOULD** 识别并本地生成；recursive resolver **SHOULD NOT** 默认特殊处理；普通应用 **SHOULD NOT** 自行特殊处理。不能把 API/library 的本地合成建议转成所有 recursive resolver 的硬要求。

**合成 IPv6 的反向名称。** [RFC 8880 §7.2.1](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.2.1)区分：

- DNS64 resolver **若选择提供**反向 PTR，须按合成前缀提取 IPv4 并生成相应反向答案；对嵌入 `.170/.171` 的合成地址，直接回答 `ipv4only.arpa.`，不再查询这两个 IPv4 的 PTR。
- 客户端若通过此发现机制取得前缀并**自行合成地址**，则 **MUST** 同时处理这些前缀的 `ip6.arpa` PTR：嵌入 `.170/.171` 返回固定名称，其他 IPv4 查询其 PTR 后生成对应 IPv6 反向答案。

**U.** RFC 7050 §3.1 还描述带额外运营配置与信任前提的可选 NAT64 FQDN/DNSSEC 验证流程；不能把它与 RFC 8880 的普通 PTR 合成或对 `ipv4only.arpa` AAAA 的验证混为一谈。该可选流程与更新后 PTR 合同的完整组合不在本轮宣布实现/兼容。全文 DNS64/NAT64、DNSSEC、非 /96 合成算法及其他特殊域名仍须各自规范研究，不从一个修复推断全覆盖。

## 3. F：Landscape 的静态行为及标准模式反例

本次核对 HEAD 为 `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`。以下均只读源码，不把现有测试断言视为已执行测试或标准正确性证明。

| 调用点 | 已读行为与限制 | 固定版本证据 |
| --- | --- | --- |
| 解析主链 | redirect 先于 local；若无 redirect 提前回答，local 返回 Some 就结束，不进入 cache/upstream | [chain.rs:157–180](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/chain.rs#L157-L180) |
| local dispatcher | `name().ends_with(".arpa")` 转入 `resolve_arpa` | [local/mod.rs:91–105](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/mod.rs#L91-L105) |
| 精确 apex 分支 | `label == ipv4only && arpa_suffix == ipv4only` 时不看 QTYPE，返回空 records + Local；注释称 RFC 8880/NODATA，但这不是规范正确性证据 | [arpa.rs:92–99](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L92-L99) |
| 输出码 | LocalAnswer 转 `response_code_for`；Local 属于默认 NoError 分支。因此 A 也成为 NOERROR/空答案 | [local/mod.rs:33–43](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/mod.rs#L33-L43)、[answer.rs:21–26](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/answer.rs#L21-L26) |
| 现有测试 | `resolve_local_dispatches_arpa_locally` 对 `ipv4only.arpa A` 明确 assert records.empty + Local，证明该空答是有意的行为期待；若当默认标准解析验收，则该期待不正确 | [tests.rs:139–166](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/tests.rs#L139-L166) |
| 其他 `.arpa` / PTR | 其余名称走 LAN zone 或 NXDOMAIN；反向地址若非 managed 则返回 None，继续上游。不能称所有 `.arpa` 都空答或所有 public PTR 都被本地阻断 | [arpa.rs:74–115](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L74-L115)、[arpa.rs:13–35](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L13-L35)、[arpa.rs:119–127](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L119-L127) |

**静态结论。** 若目标是普通 forwarding 的默认标准解析，应使查询可到正确上游，而非只给 A 加两条记录、仍吞掉 AAAA/DS。若目标是标准 DNS64，则须按 QTYPE 与真实前缀执行上述合同。当前 A 空答不是规定的标准答案；无合成路径上的 AAAA NODATA 也不能为所有类型无条件空答提供规范依据。但管理员若明确要求抑制发现或复现历史客户端行为，可以研究相同 wire 输出作为独立策略结果，其用途、范围和影响须另作证据与验收，不能由标准模式的反例直接否定。源码中相邻 `ipv6only.arpa` 注释不能从 RFC 8880 得到对称 NAT46 规范依据，本轮不扩展它的产品合同。

**U：现场边界。** 未核对用户部署二进制/配置、实际 QTYPE、上游、redirect、抓包或错误映射；因此本文不声称已证明现场因果全链、所有版本均如此，或仅此一项即可解释所有 ENOTFOUND。

## 4. F：历史证明了什么动机，尚未证明什么

本次在固定 HEAD 可达的非 shallow 仓库内，对 `landscape-dns` 做 `git log -S ipv4only`，并限定相关路径用 `-G`、`blame`、`show`追踪；未遍历全部分支、外部 issue 或作者讨论。历史修改并非都等于新设计理由。

| 固定提交/一手材料 | 可确认的意图或演变 | 不能从中推出 |
| --- | --- | --- |
| [0f867b5：Harden reverse DNS preflight handling](https://github.com/ThisSeanZhang/landscape/commit/0f867b5349eda3c4bf930ec42cb8668225a9358b) | 所查历史首次引入该分支：放在 `classify_overrideable_local_zone(domain)`，与 `.local` 空答、其他本地特殊名负答同一分类层；函数不接收QTYPE。初始匹配 apex **及子域**，返回NOERROR/空。同期新增 `ipv4only_arpa_gets_empty_local_answer` 测试，明确要求本地空答 | 提交说明只有标题，没有说明为了禁NAT64、隐私、减少探测或修哪个客户端；“Harden reverse DNS”不能单独证明这些深层动机 |
| [原始分类代码](https://github.com/ThisSeanZhang/landscape/blob/0f867b5349eda3c4bf930ec42cb8668225a9358b/landscape-dns/src/server/preflight.rs#L61-L81)与[原始测试](https://github.com/ThisSeanZhang/landscape/blob/0f867b5349eda3c4bf930ec42cb8668225a9358b/landscape-dns/src/server/preflight.rs#L262-L274) | 有意把它纳入“可覆盖”的本地分类；不是一次网络失败或意外漏填records。代码名字提供了可被其他规则覆盖的设计线索 | 名字不证明已存在每flow、每QTYPE、可透传正确上游的完整配置功能 |
| [f7b2292：统一分派并移除preflight](https://github.com/ThisSeanZhang/landscape/commit/f7b2292cb669fa0542d30874b447b5416a7fd8fc)、[26f387c：Extract local DNS answers into LocalResolver without changing behavior](https://github.com/ThisSeanZhang/landscape/commit/26f387c0076ce3c8664e262947b2918354fe27c6) | 提交主题表明重构职责与保持行为的意图；后来空答继续存在 | 不能把重构迁移当成对原始RFC解释的独立再验证 |
| [646ff8f：Unify DNS query paths and fix reverse lookup refresh semantics](https://github.com/ThisSeanZhang/landscape/commit/646ff8f5f28b75c9f46a1459b9bab02646f6c50b)、[5311f0b：拆分local子模块](https://github.com/ThisSeanZhang/landscape/commit/5311f0be416799f0bdc2d27bb73a1f7ea1f2d9d1) | 统一查询路径后拆文件；当前blame指向拆分提交，须再追更早历史。固定HEAD最终是精确apex空答，而非最早的apex+子域同样空答 | 只看最后一次blame会误把搬迁提交当原始决定；两个历史范围不能混写 |
| [固定HEAD注释及分支](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L92-L99) | 注释明确把ipv4only/ipv6only与NAT64/NAT46发现及RFC8880关联，说明实现把它视为特殊用途名 | 仍未说明为何所有QTYPE应为空；也未给出RFC8880对称定义ipv6only的依据 |

**F结论：**空答是明确选择并被测试保护的行为，后续存在保持行为的意图。**U结论：**尚无一手理由说明选择它是为发现禁用、地址族偏好、隐私、节省上游查询或特定客户端兼容；也没有在所读提交中找到可追的issue说明。不能把“有意实现”误写成“规范要求”，也不能把“与默认标准冲突”误写成“没有合理产品用途”。

## 5. F：DNS策略反馈确实存在，但不是把空答重新命名为标准事实

[RFC 8914 §2–3](https://www.rfc-editor.org/rfc/rfc8914.html#section-2)允许对带OPT的查询，在包括NOERROR、NXDOMAIN、REFUSED等响应中附加EDE。它不改变RCODE处理规则，也不保证客户端会采取动作；转发EDE与否由实现决定。对应策略来源须准确：

| EDE | RFC含义 | 本场景不能滥用的地方 |
| --- | --- | --- |
| 15 Blocked | 服务器运营者内部安全策略的域名blocklist，[§4.16](https://www.rfc-editor.org/rfc/rfc8914.html#section-4.16) | 不是所有兼容空答、所有性能优化的统一标签 |
| 17 Filtered | 客户端请求的域名过滤，[§4.18](https://www.rfc-editor.org/rfc/rfc8914.html#section-4.18) | 不能把运营者自己决定的限制说成客户端请求 |
| 18 Prohibited | 对未获准客户端的REFUSED可加此注释，[§4.19](https://www.rfc-editor.org/rfc/rfc8914.html#section-4.19) | 不等于某个名称不存在，也不自动适用于仅AAAA发现抑制 |

**F.** [RFC 8914 §3](https://www.rfc-editor.org/rfc/rfc8914.html#section-3)没有替任意RCODE/EDE组合背书；[§6](https://www.rfc-editor.org/rfc/rfc8914.html#section-6)把EDE视为诊断信息，不能改变DNS协议处理。它说明标准具有表达策略原因的机制，并非授权绕过RFC8880的主体要求。无EDNS或客户端忽略EDE时，同一空答仍可能被理解为无记录，因此不能把“有EDE”当互操作性或客户端理解的证明。

**F.** [RFC 7754 §3](https://www.rfc-editor.org/rfc/rfc7754#section-3)从过滤的设置者、目的、目标与实施组件分析其特征；[§6](https://www.rfc-editor.org/rfc/rfc7754#section-6)强调尽量靠近合作端点、及时告知阻断以便纠错。该文是 **Informational** 的架构分析，不是某种空答策略的强制许可或禁令。它支持精确作用域和可诊断性，而非全网隐式改答。

## 6. H：值得保留的用途与验证问题

以下是从行为效果和产品目标推导的假说，**不是已证实的Landscape作者动机**。判断应问“要达成什么结果、有哪些更窄的手段、如何证明达到且没有误伤”，而不只问“是否保留这段代码”。

| 可能目的 | 可研究的能力/较窄作用方式 | 需要验证及不能承诺的结果 |
| --- | --- | --- |
| 避免错误接口、远端公共DNS或代理上游的Pref64污染本地发现 | 优先按目标接口选正确resolver；在明确不使用该发现服务的view中，按QTYPE抑制AAAA | 先证明错误前缀确是问题。抑AAAA只阻止此路径的发现，不证明关闭所有NAT64，也不等于禁用IPv6；全压A并非必要手段 |
| 对不适合IPv6/转换路径的设备保留旧客户端行为 | 设备组/flow选择专用view，再由该view的DNS规则控制QTYPE与响应形式 | 需客户端fixture证明NOERROR空、REFUSED或其他动作的真实回退；全压A可能让发现失败而非平稳回到IPv4，不能凭猜测宣称修复 |
| 不把本地发现请求发给无关上游，减少无效外送 | 正确的接口解析或DNS64本地合成优先；明确离线/隔离scope可选阻断 | 常量名称不是普通私有主机名；减少请求不是自动改变所有答案的理由。须量化路径、重试与影响，不能把性能/隐私收益当已测事实 |
| 管理员或客户端明确不允许某scope使用发现服务 | 配置可诊断的发现抑制/拒绝规则，声明设置者及来源，适用时加准确EDE | 策略拒绝与“网络没有DNS64”的事实分开；停止声称该scope提供正常发现。必须说明服务损失，不能借策略名保证RFC8880标准查询成功 |
| 重现既有网关行为、排查回归、对照实验 | 显式legacy-empty/实验配置，固定适用名字、QTYPE、返回码、有效期与scope | 允许保留可观察行为，默认关闭；对原始apex+子域和当前仅apex分别建fixture。该测试通过仅说明兼容/实验目标达成，不是标准解析验收通过 |

**D建议：**保留“标准解析”和“显式策略”两条可观察路径。标准路径默认遵循§1–2；策略路径可选择按QTYPE过滤、拒绝或复现空答，明确适用范围与后果。SHOULD级偏离要记录理由与影响，MUST级冲突不能因加了开关就声称已满足。以策略限制服务与以标准身份提供错误事实是不同合同；配置必须把这个差别呈现出来。

## 7. D：适合的模型与验收归属

网络策略流组（flow group，区别于单条运输flow）可作为**选择DNS视图的输入**，DNS的规则/视图拥有策略；发现上下文由DNS按网络提供的接口身份/存在期限定。不新造全局FlowSession或把业务账号、出口group直接当缓存身份。相同策略可复用视图；需求不同的策略流组可映射不同视图。当前[redirect先于local](https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/chain.rs#L157-L180)说明已有覆盖位置，不能据此声称完整的标准透传或按flow策略已经实现。

策略应明确匹配的名称/子域、QTYPE、scope、优先级、动作、原因/来源、配置revision与有效期。解析原始事实和最终策略结果分开；若缓存最终结果，其身份必须隔离策略scope/revision，关闭策略后不能继续命中旧空答。允许共享原始上游答案的前提是其解析语义等价，随后仍分别应用策略，不能因热缓存绕过新规则。策略空答不成为“上游无记录”事实或其他view的负缓存；其答案贡献与撤销仅作用本owner，不把抑制记录转换成正常地址授权，不冒领原始DNSSEC验证状态。

[DNS 设计](</home/vcup/projects/loimi/docs/models/dns/design.md>)的 DNS-16～21 **6个标准模式向量**继续有效；策略模式另验按scope隔离、规则优先级、冷/热缓存、更新与关闭恢复、无EDNS客户端、EDE来源、贡献撤销和实际客户端回退。使用受控上游/接口/时钟fixture，不向该特殊地址发送连通性探针。原测试可保留为显式兼容/实验fixture，并另有标准模式对照；不把“复现旧空答”与“标准正确”合并成同一个通过标志。

原完整功能范围不缩减；本轮也不扩大已支持角色集合或承诺完整DNS64/NAT64实现。上游修复应优先把通用分类从无条件空答改为明确角色/策略及正确默认，并修正相应标准测试、保留有用途的策略测试。通用Rust resolver缺口同样优先上游处理；Loimi负责领域规则、view/flow/interface装配与诊断，业务插件无需各自添加私有绕行。
