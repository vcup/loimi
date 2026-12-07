# 数据密集型 WebUI 设计标准研究

研究日期：2026-12-05。范围：给 Loimi 管理 WebUI 设计框架提供**标准与权衡**依据，不是画图，不产出配色/布局决定。

**证据标记**：每条结论带来源 URL。三类强度分开写：

- **[强制]** — 规范条款，有 MUST/SHOULD 或 Level A/AA 约束力（WCAG、RFC、WAI-ARIA、K8s API 约定）。
- **[惯例]** — 大厂设计系统的一致做法，无规范约束力，但多个独立系统收敛。
- **[无共识]** — 业界做法分歧，明确给出各方立场。

**取证方法限制**（影响本文可信边界）：

- **Material Design 3 的正文无法取证**。`m3.material.io` 是纯客户端渲染，直接抓取只返回 "This website requires JavaScript."；`data-tables/specs` 返回 404，M3 sitemap 中根本没有 `data-tables` 路由——数据表是 **Material 2** 组件，未进入 M3。凡 Material 数字均来自 m1/m2 官方 spec 与 `material-components/material-web` 官方仓库，标注为 "Material 2 规格"，不冒充 M3。
- **Arco / Semi Design 无法静态取证**（同为客户端渲染）。Semi 完全无法取证，已从对比表移除；Arco 仅从官方仓库 token 取到尺寸。
- 未取得正文的条目一律标 **UNVERIFIED**，不以记忆补写。

---

## 结论摘要

**六条最关键的标准，按对 Loimi 的约束力排序：**

1. **状态色不能单独承载语义（WCAG 1.4.1，Level A，强制）**——"Color is not used as the only visual means of conveying information"。这是唯一一条真正强制的状态色规则；它不禁止用绿/红，只禁止**只**用颜色。Cloudscape 的落地表述最严："Never rely on color alone to communicate information"。
2. **`unknown` 必须是与"失败"和"正常"并列的第三态，不是异常的一种（K8s API 约定 + GEP-1364，规范性惯例）**——K8s `Condition.status` 是封闭三值 `True|False|Unknown`；GEP-1364 明确 Unknown 的语义是"controller 无法判定"。更关键的是 K8s 明确写出：**因为 condition 极性问题，无法计算资源的通用健康摘要**——这直接否证 Loimi 做"全局健康分"。
3. **危险操作的摩擦必须按后果分级，不是一律二次确认（Cloudscape 三档删除模式，惯例）**——one-click / simple confirmation / additional confirmation 按"是否影响运行中基础设施、重建成本、前置条件"三轴选择；原话：对低危操作加摩擦"can slow users down and create frustration"。
4. **表格密度是用户可选项，不是设计者一次性决定（Cloudscape density 模式，惯例）**——comfortable 必须是默认，compact 只能作为用户主动选择；且 compact 有明确豁免区（帮助面板、告警、表单校验、下拉/日期选择器等小目标控件）。这是"密度 vs 可读性"唯一给出取舍原则而非口号的一手来源。
5. **`applied ≠ actual` 是领域规范，不是 Loimi 的发明（RFC 2863 + Cisco/Junos，规范与厂商惯例）**——`ifAdminStatus`（desired）与 `ifOperStatus`（actual）是 SNMP 标准里分开的两个对象；RFC 2863 §3.1.13 明确二者不一致时如何解读。Cisco 的 `running-config` vs `startup-config` 同样是持久化与运行态的分离。
6. **自动更新内容必须提供暂停或调频机制（WCAG 2.2.2，Level A，强制）**——"there is a mechanism for the user to pause, stop, or hide it **or to control the frequency of the update**"；更新内容**没有 5 秒豁免**，且"保持聚焦才暂停"**不算**提供机制。这条对 Loimi 的实时流量视图是硬约束。

**对 Loimi 最关键的一条判断**：Loimi 的五视图（desired/effective/applied/actual/operation）在业界不是孤例。K8s 的 spec/status + `observedGeneration`、RFC 2863 的 admin/oper 双状态、Cisco 的 running/startup、Junos 的 candidate/active 都是同一族。**但没有任何参考系统把"已发布计划但声明不可观察"这种形态做出来**（见 §9），这是 Loimi 需要自定义标准的地方。

---

## 一、状态表达标准

### 1.1 状态色语义

**WCAG 的真实约束（强制）**

- **1.4.1 Use of Color（Level A）** 原文："Color is not used as the only visual means of conveying information, indicating an action, prompting a response, or distinguishing a visual element." — https://www.w3.org/TR/WCAG22/#use-of-color
- **1.4.11 Non-text Contrast（Level AA）**：UI 组件里"用于识别组件与状态"的视觉信息需 **≥ 3:1** 对比度；图形对象同理。原文："The visual presentation of the following have a contrast ratio of at least 3:1 against adjacent color(s): User Interface Components — Visual information required to identify user interface components and states …" — https://www.w3.org/TR/WCAG22/#non-text-contrast
- **1.4.3 Contrast (Minimum)（Level AA）**：正文 **4.5:1**，大字号 **3:1**。大字定义包含"CJK 等效字号"。— https://www.w3.org/TR/WCAG22/#contrast-minimum
- **WCAG 全文没有"绿=成功"这条规则**。"green"一词在 WCAG 2.2 正文中不出现；success criteria 明确声明技术中立。这是回答"绿=正常是否普适"的关键：**规范层面不普适，普适的是"颜色必须有多通道冗余"**。
- Understanding 1.4.1 直接点了红绿场景："if content relies on the user's ability to accurately perceive or differentiate a particular color an additional visual indicator will be required regardless of the contrast ratio between those colors. For example, knowing whether an outline is green for valid or red for invalid." — https://www.w3.org/WAI/WCAG22/Understanding/use-of-color.html
- Understanding 1.4.1 还给出一个常被忽略的量化边界：颜色差异只有在"relative luminance 差导致对比度 ≥ 3:1"时才算作额外的视觉区分。**深浅相近的红/绿不构成合规的冗余通道。**

**色觉缺陷比例（决定"为什么不能只靠色相"）**

- "Colour (color) blindness (colour vision deficiency, or CVD) affects approximately 1 in 12 men (8%) and 1 in 200 women." — https://www.colourblindawareness.org/colour-blindness/
- 美国国家眼科研究所："About 1 in 12 men have color vision deficiency" — https://www.nei.nih.gov/learn-about-eye-health/eye-conditions-and-diseases/color-blindness
- 推论：**红/绿是最常见的混淆对**，而运维 UI 最常用的恰恰是红/绿。这不是审美问题，是 8% 男性用户读不出状态的问题。

**各大系统怎么落地（惯例，且互相收敛）**

| 系统 | 原文 | URL |
| --- | --- | --- |
| Carbon（最严，量化） | "for WCAG compliance, **at least three** of these elements must be present"（四要素：Symbols / Shapes / Colors / Type） | https://carbondesignsystem.com/building-blocks/core/patterns/status-indicators#visual-guidance |
| Cloudscape | "**Never rely on color alone** to communicate information. Make sure the color reinforces the meaning of the icon and text." + "Always include text" | https://cloudscape.design/components/status-indicator/index.html.md |
| PatternFly | "They should not be used without a text label and/or additional context" / "Do not use status icons … To communicate a message without a text label." | https://www.patternfly.org/patterns/status-and-severity/ |
| GOV.UK | "Do not use colour alone to convey information, because it's not accessible. … This is to meet WCAG 2.2 success criterion 1.4.1 Use of colour." | https://design-system.service.gov.uk/components/tag/ |

**绿被滥用会怎样：两个有记录的失败**

1. **AWS S3 2017-02-28 事故**——状态面板本身是故障的一部分。AWS 官方事后报告原文："From the beginning of this event until 11:37AM PST, **we were unable to update the individual services' status** on the AWS Service Health Dashboard (SHD) because of a dependency the SHD administration console has on Amazon S3. Instead, we used the AWS Twitter feed (@AWSCloud) and SHD banner text to communicate status until we were able to update the individual services' status on the SHD." — https://aws.amazon.com/message/41926/
   - 这是最尖锐的案例：**状态页显示"正常"不是因为正常，而是因为状态页写不进去**。对 Loimi 的直接要求：自恢复路径必须**独立于**被观察对象；"无法更新"本身必须是一个可见状态。（第三方对此事的描述："the icons used on the control panel are stored in AWS, and they showed up as green when they should have been red" — https://www.lightreading.com/it-infrastructure/aws-s3-goes-down-internet-snow-day-declared ；该句为媒体转述，非 AWS 原文，仅作旁证。）
2. **"西瓜效应"（watermelon effect）**——微软官方博客的经典表述："It's the problem of reporting the status that you think managers want to see instead of reporting the actual status … Green means that everything is on track." 该文描述的失效机制是：团队报告自己认为上级想看的颜色，于是外部全绿、内部全红。— https://learn.microsoft.com/en-us/archive/blogs/anitag/theres-no-room-for-watermelons

**推论（对 Loimi）**：绿色的问题不是"用了绿"，而是**绿色被当成默认值**。当一个界面里大多数单元是绿的，绿色就不再传递信息，红色也会因为噪声被稀释。Carbon 给了量化上限："having more than five or six indicators can overwhelm users and make it harder for them to focus." — https://carbondesignsystem.com/building-blocks/core/patterns/status-indicators#cognitive-load

### 1.2 `unknown` 的表达

这是本次研究**最确定的发现**：`unknown` 在严肃运维系统里是**独立的第三态**，不是"异常"的子类，也不是"灰色装饰"。

**Kubernetes Conditions（规范性惯例，最权威）**

- `Condition.status` 是封闭三值枚举。API 约定原文（Go 注释）："status of the condition, one of **True, False, Unknown**." — https://raw.githubusercontent.com/kubernetes/community/master/contributors/devel/sig-architecture/api-conventions.md
- "The absence of a condition should be interpreted the same as `Unknown`, and typically indicates that reconciliation has not yet finished (or that the resource state may not yet be observable)." — 同上
- "Controllers should apply their conditions to a resource the first time they visit the resource, **even if the `status` is Unknown**." — 同上
- 中间态也编码为 Unknown，而不是发明新名字："Intermediate states may be indicated by setting the `status` of the condition to `Unknown`." — 同上
- **关键否定性结论**（直接否证全局健康分）："For some conditions, `True` represents normal operation, and for some conditions, `False` represents normal operation… **Without further knowledge of the conditions, it is not possible to compute a generic summary of the conditions on a resource.**" — 同上
- `observedGeneration` 是"陈旧"的机器可读表达："if .metadata.generation is currently 12, but the .status.conditions[x].observedGeneration is 9, the condition is **out of date** with respect to the current state of the instance." — 同上
- `lastTransitionTime` 语义："This should be when the **underlying condition changed**. If that is not known, then using the time when the API field changed is acceptable." — 同上
- Reason vs Message 分工："`Reason` is intended to be used in concise output, such as one-line `kubectl get` output … whereas `Message` is intended to be presented to users in detailed status explanations, such as `kubectl describe` output." — 同上
- conditions 不是状态机："conditions are observations and not, themselves, state machines … The system is level-based rather than edge-triggered, and should assume an Open World." — 同上

**Gateway API GEP-1364（为什么需要标准化，以及失败模式）**

- 问题描述："The status, particularly the Conditions, across the whole Gateway API have very much grown organically, and so have many inconsistencies and odd behaviors." — https://gateway-api.sigs.k8s.io/geps/gep-1364/
- 三类具体缺陷："status is inconsistent (#1111), that names are hard to understand (#1110), and that Reasons aren't explained properly (#1362)."
- **极性混乱的真实案例**（对 Loimi 双视图状态词表是直接警告）："we have GatewayClass with `Accepted`, Gateway with `Scheduled`, the Gateway Listeners with `Detached` (which you want to be **false**, unlike the previous two), and then Gateways and Gateway Listeners have `Ready`, but Route doesn't (and which also you want to be **true**)." — 同一个 API 里 True/False 的正常含义互相矛盾。
- Unknown 的认识论定义："Unknown in particular is important, because it means that the controller is **unable to determine the status** for some reason. (Also notable is that `""` is also valid, and must be treated as Unknown.)" — 同上
- 最终规范化方案："There will be a limited set of **positive polarity summary conditions**, and a number of other specific **negative-polarity error conditions**." + "All relevant positive-polarity summary Conditions must be added when observed. Negative polarity error conditions must only be added when the error is True." — 同上
- 命名规则："Conditions should describe the current state of the resource at observation time, which means that they should be an adjective (like `Ready`), or a past-tense verb (like `Accepted`)."
- `Programmed` 就是 applied 态，且**允许 Unknown**："It should be set to `Unknown` if the implementation performs updates to the status before it has all the information it needs to be able to determine if the condition is true."

**监控领域的 `unknown`：三个独立先例**

| 系统 | 原文 | URL |
| --- | --- | --- |
| Nagios（最老的运维状态机） | 插件返回码 `3` → Service State **`UNKNOWN`**（与 `OK`/`WARNING`/`CRITICAL` 并列四值） | https://assets.nagios.com/downloads/nagioscore/docs/nagioscore/4/en/pluginapi.html |
| AWS CloudWatch | 告警三态 `OK` / `ALARM` / **`INSUFFICIENT_DATA`**："the metric is not available, or not enough data is available for the metric to determine the alarm state" | https://docs.aws.amazon.com/AmazonCloudWatch/latest/monitoring/alarm-evaluation.html |
| Prometheus | 过期序列"**no value is returned**"，不是返回 0；"The lookback period is **5 minutes by default**" | https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md |
| Grafana | "**No Data** state occurs when the alert rule query runs successfully but returns no data points. **Error** state occurs when the alert rule fails to evaluate its query" — 两种失效模式分开 | https://grafana.com/docs/grafana/latest/alerting/fundamentals/alert-rule-evaluation/nodata-and-error-states/ |

**"unknown 该用什么颜色"——业界没有统一答案，但有三种可考的立场**

- **PatternFly：唯一的显式 `undefined` 档**（最强证据）。其 severity 六级含 `Undefined`，定义："Use if a severity level has not been determined yet, but is expected to change and be defined later." — https://www.patternfly.org/patterns/status-and-severity/
- **Carbon：紫色 = 未定义**。原话："Gray indicates drafts or jobs that haven't been started, and **purple indicates outliers or undefined statuses**." — https://carbondesignsystem.com/building-blocks/core/patterns/status-indicators#status-color-palette
- **Cloudscape：没有 unknown 类型，灰色兜底**。灰色映射："Grey — Stopped, inactive, pending, in progress, loading, idle, and unchanged states"；`type` 的默认值竟是 `success`（**这是一个危险的默认值，Loimi 不应继承**）。— https://cloudscape.design/components/status-indicator/index.html.md

**结论（回答关键问题 2）**：`unknown` 应当是**独立的状态类别**，不是颜色变体。业界一致的做法是给它保留一个不与 success/warning/error 争色的通道（PatternFly 的 `Undefined`、Carbon 的 purple），并配文字标签。**"灰色 + 问号"是本研究的建议，不是可引用的惯例**——可引用的只有"独立类别 + 文字标签"这一层。

### 1.3 多态状态的区分

**`applied` vs `actual`：这不是 Loimi 的发明**

- **RFC 2863（SNMP Interfaces MIB，标准）**把管理意图与运行观察分成两个对象：`ifAdminStatus`（desired）与 `ifOperStatus`（actual），并规定二者不一致时的解读方式：
  - "(1) if `ifAdminStatus` is **not** down and `ifOperStatus` is down then a **fault condition is presumed to exist** on the interface."
  - "(2) if `ifAdminStatus` **is** down, then `ifOperStatus` will normally also be down (or notPresent) i.e., there is **not (necessarily) a fault condition**."
  — https://www.rfc-editor.org/rfc/rfc2863.txt (§3.1.13)
  - 这条对 Loimi 直接可用：**同一个 `down`，因为 applied 不同而含义完全不同**。UI 若只显示 actual，就会把"用户主动关的"误报成故障。
- RFC 2863 还把 `ifOperStatus` 的枚举扩到 7 值（up/down/testing/unknown/dormant/notPresent/lowerLayerDown），其中 `unknown` 的定义是 "the state of the interface can **not be ascertained**"；`lowerLayerDown` 表示"因为下层接口 down 而 down"——**故障归因是状态枚举的一部分**，不是事后分析。— 同上 §3.1.12
- **Cisco running vs startup**："Startup configuration files (startup-config) are used during system startup … Running configuration files (running-config) contain the current configuration of the software. **The two configuration files can be different.**" — https://www.cisco.com/c/en/us/td/docs/IIOT/switches/ie35xx/sw-config-guide/17-18/b_ie3500_1718-cg/managing_configuration_files.html
- **Junos candidate / commit**："The device configuration is saved using a commit model—a **candidate configuration** is modified as desired and then **committed** to the system." + `commit check` 是 dry run："check — (Optional) Verify the syntax of the configuration, but **do not activate it**." — https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html
- **K8s spec/status**："The `status` describes the current state of the object, supplied and updated by the Kubernetes system … The Kubernetes control plane continually and actively manages every object's actual state to match the desired state you supplied." — https://kubernetes.io/docs/concepts/overview/working-with-objects/
- **Terraform 的 plan/apply 是第三层**：意图已算出但未执行（见 §3.2）。

**`disabled` / `unsupported` / `unavailable` / `not_started` 的业界区分**

- **Carbon 的三分法**（对"禁用"这个动作本身最有用）：`Default disabled`（因依赖/前置条件临时禁用）/"Read-only"（不可交互但内容仍可读、**屏幕阅读器可读**）/"Hidden"（完全隐藏）。原文："A disabled state prevents interaction with a component when permissions, dependencies, or prerequisites are unmet" — https://carbondesignsystem.com/patterns/disabled-states/
  - Carbon 规定 disabled 必须解释原因："The notification should describe how the user can **enable or re-enable** the disabled component." — 同上
  - **关键 a11y 事实**："It is **not read by a screen reader**"（默认 disabled 态不被 AT 朗读）——所以"为什么禁用"的原因必须放在别处，否则键盘/读屏用户得不到任何信息。— 同上
- **NN/g 的警告**："Disabled buttons often confuse users by appearing clickable but providing no response or feedback. Designers should use them **sparingly**…" — https://www.nngroup.com/videos/why-disabled-buttons-hurt-ux-and-how-to-fix-them/
- **"不支持"是一个真实且需要跟踪的轴**：Kubernetes Feature Gates 有明确阶段 `Alpha / Beta / Stable / Deprecated`，且弃用是一等公民而非脚注。— https://kubernetes.io/docs/reference/command-line-tools-reference/feature-gates/
- **"未开始"是独立态**：Cloudscape `not-started`："The resource or process is in its initial state and no execution has begun yet."；`pending`："has no errors, but is waiting for a process or task to finish before it can be used." — https://cloudscape.design/components/status-indicator/index.html.md

**"status" 与 "severity" 不是一回事（PatternFly 的核心贡献）**

- 原文："**Status**: Refers to the current state of a connected data source, system, or similar object. **Severity**: Refers to how critical an identified issue is." + "**severity icons and status icons are not interchangeable. Status does not automatically convey the level of impact an issue may have.**" — https://www.patternfly.org/patterns/status-and-severity/
- 这对 Loimi 是直接的设计约束：一个 capability 处于 `disabled`（status）与"这件事有多严重"（severity）是两个正交维度，不能用一个颜色字段同时编码。PatternFly 给的视觉区分是：status 用图标+色，severity 用**形状 + 视觉重量**递进（"As the icons progress from less severe to more severe, the visual weight shifts and the color becomes more attention-grabbing"）。

**极性与汇总的正确做法（GEP-1364 已裁定）**：少量 positive-polarity 汇总条件 + 大量 negative-polarity 错误条件；positive 必须总在，negative 只在为真时出现。**不要为每个 capability 只设一个布尔**——那必然在 `unknown` 处崩掉。

---

## 二、数据表格标准

### 2.1 密度与行高

**可考的行高数值（只有少数系统给了 px）**

| 系统 | 行高 | 证据强度 |
| --- | --- | --- |
| **Carbon v11** | **24 / 32 / 40 / 48 / 64** px（xs/sm/md/lg/xl）；表头**必须**与行同高；toolbar 与 pagination 也必须同高（XL 例外：pagination 用 lg） | [强制内部] 官方规格，逐值可查 |
| Carbon v10 | 24 / 32 / 48 / 64（compact/short/default/tall）；v11 的 40 是新档 | 官方规格 |
| Material **2** | 行 **52dp**，表头 **56dp**（比行高 4dp） | 官方 spec |
| Material 1 | 行 48dp、末行 56dp、卡头 64dp、列间最小 56dp padding | 官方 spec |
| **Ant Design** | **无 px 行高**；文档给的是 padding-block 16 / 12 / 8（large/middle/small）。唯一出现的 36px 是虚拟滚动 FAQ 里的固定行高要求 | 官方 API 表 |
| **Cloudscape** | **无 px 行高**；只有 comfortable / compact 两个密度模式 + `contentDensity` prop（默认 `'comfortable'`） | 官方 API |
| **Polaris** | 当前 web-component 文档**无**行高；旧 React 的 `condensed` 已不再文档化 | 无 |
| **Primer** | DataTable 标记为 **experimental**，无密度/行高文档 | 无 |
| **Fluent 2** | **没有 DataGrid/Table 的设计文档页**（47 个 core 组件里没有表） | 无 |
| **Arco** | 无 px 行高；padding-vertical token 9 / 7 / 5 / 2（default/middle/small/mini） | 官方仓库 token.less |

- Carbon 五档及每档的**理由**（原文）：xs "Use for **highly dense layouts** where maximizing information within limited space is a priority."；sm "Use for compact interfaces that require reduced component height while maintaining comfortable readability"；md "Use as **the default** and most commonly used size"；lg "Use in spacious layouts where increased emphasis and easier interaction are important"；xl "Use to provide greater visual spacing, support easier scanning, and accommodate rows containing multiple lines of information." — https://carbondesignsystem.com/components/data-table/usage/
- Carbon 的 XL 限制："Extra large row heights are only recommended if your data is expected to have **2 lines of content** in a single row." — 同上
- Material 2 规格（因 M3 无数据表，这是 Material 一侧唯一可引的数字）：行 **52dp**、表头 **56dp** — https://m2.material.io/components/data-tables

**密度 vs 可读性：唯一给原则的一手来源是 Cloudscape**

- 定义："**Content density is defined by the ratio of information visible compared to the space available in the interface.**" — https://cloudscape.design/foundation/visual-foundation/content-density/index.html.md
- 两个模式："**comfortable** … the standard density level of the system, **active by default**. It optimizes content consumption and readability, as well as cross device experiences." / "**compact** … an additional density level for **data intensive views**. It increases the visibility of large amounts of data by reducing the space between elements."
- **必须默认 comfortable，且必须让用户能切换**："**Always set comfortable mode as default.** … Compact mode can hinder readability, overwhelm, and prolong content consumption." / "**Compact mode does not replace comfortable mode. Always provide comfortable mode.**" / "Don't apply compact mode to individual pages or standalone components."
- **无障碍理由是明写的**："Compact mode reduced spacing can hinder readability of content for users with **vision impairment**, and interactivity with close targets for users with **physical disability**." — https://cloudscape.design/patterns/general/density-settings/index.html.md
- **compact 的豁免区（最实用的取舍规则）**：informational 组件（help panel / alert / flashbar / form validation）与受限目标控件（select / multiselect / autosuggest / date picker / data viz）**不完全套用紧凑标度**——"It is instead optimised for full page, data intensive views, such as dashboard, resource list, and resource details." — https://cloudscape.design/foundation/visual-foundation/content-density/index.html.md
- 表格级 `contentDensity` 的用法说明："This helps increase the visibility of large amounts of data, and can be useful when **higher information density leads to users making decisions faster. For example, when comparing data across multiple rows.**" — https://cloudscape.design/components/table/index.html.md
- 防止重复：既有全局密度开关时，"Don't use the content density preference feature if your application already has a global density mode switch." — 同上

**回答关键问题 3（行高标准是多少）**：**业界没有单一标准，只有区间与默认值**。可引用的收敛事实是：**40px 是多个系统的默认中档**（Carbon md=40；Material2 行 52 但表头 56；Ant 默认 large 的 padding 16 加 14px 字约 47；Loimi 现有视觉规范 44）。**真正有共识的不是数字，而是三条**：①表头与行必须同高（Carbon 明文）；②紧凑必须是用户可选项而非默认（Cloudscape 明文 + a11y 理由）；③紧凑需要豁免区（Cloudscape 明文）。Loimi 现有规范 44（密 36 / 双行 52）落在同一区间内，**不构成偏离**。

### 2.2 大数据量组织

**这是明确的 [无共识]，且证据充分。**

| 系统 | 立场 | 原文 |
| --- | --- | --- |
| **Cloudscape** | 明确偏好分页，且**禁止**同时用两种 | "Don't use progressive loading when pagination will work. Pagination provides several advantages over progressive loading, such as page load time and quicker access to specific items." / "**Don't use pagination and progressive loading at the same time, except in tables with expandable rows.**" / "Don't use sticky header for continuous scrolling. We strongly recommend using **pagination**…" — https://cloudscape.design/components/table/index.html.md |
| **Ant Design** | 两者都是一等 prop，同时存在 | `pagination`（默认开，可设 false 隐藏）与 `virtual`："Set `virtual` to enable virtual scroll, and `scroll.x` and `scroll.y` must be set at the same time with `number` type." — https://ant.design/components/table |
| **Carbon** | 分页是文档默认（"always placed at the bottom"），并提供 "Load more" 作为替代 | https://carbondesignsystem.com/components/data-table/usage/ + https://carbondesignsystem.com/patterns/loading/ |
| **Polaris** | 只有分页（`paginate` boolean） | https://shopify.dev/docs/api/app-home/latest/web-components/layout-and-structure/table |

- Cloudscape 的两分法（可直接借用）："Use **pagination** for organizing large datasets into manageable chunks… Use **progressive loading** when your user needs to see all the data in one view, to compare large data sets, and where context switching between pages creates a cognitive load and prevents easy comparison." — https://cloudscape.design/patterns/resource-management/view/table-view/index.html.md
- Carbon 的 "Load more"："A Load more option can be used to extend a list where only a small fraction of options are displayed… Using Load more allows the data to load in progressive batches." — https://carbondesignsystem.com/patterns/loading/

**虚拟滚动带来的 a11y 硬约束（强制）**

- 虚拟化表格在 DOM 里只有部分行，必须用 `aria-rowcount` / `aria-rowindex` / `aria-colcount` / `aria-colindex` 声明真实规模；`aria-rowcount="-1"` 表示总数未知。— https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/
- 表格 vs grid 的语义选择（决定 Tab 键序列长度）："each widget contained in a table is a separate stop in the page tab sequence. **If the number of widgets is large, replacing the table with a grid can dramatically reduce the length of the page tab sequence** because a grid is a composite widget." — https://www.w3.org/WAI/ARIA/apg/patterns/table/
- 但 APG 同时要求优先用原生元素："authors are strongly encouraged to use a **native HTML table** element whenever possible." — 同上

**结论**：分页 vs 虚拟滚动无共识；**但选择虚拟滚动会同时继承一组 ARIA 义务**，这是选型的真实成本，不是实现细节。

### 2.3 排序、筛选、列配置

**排序**

- Carbon 的三态模型（最完整）："A sorted data table has three states: unsorted (arrows), sorted-up (arrow--up) or sorted-down (arrow--down)… **Only the sorted column displays an icon, and unsorted icons are only visible on hover.**" — https://carbondesignsystem.com/components/data-table/usage/
- ARIA `aria-sort` 合法值：`ascending` / `descending` / `none`（默认）/ `other`；"Authors SHOULD only apply this property to table headers or grid headers … For each table or grid, authors SHOULD apply `aria-sort` to **only one header at a time**." — https://www.w3.org/TR/wai-aria-1.2/#aria-sort
- **多列排序与 ARIA 的冲突**（Loimi 若要支持多列排序必须知道）："ARIA does not provide a way to indicate levels of sort for data sets that have multiple sort keys. Thus, there is limited value to applying `aria-sort` with a value other than `none` to more than one column or row." — https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/
- Cloudscape 的做法（在多列排序可用性上给出折中）："**Sorted columns display a numbered priority badge** and a directional arrow." + "**Use single-column sort as the default.** Only use multi-column sort when users need to analyze data across multiple dimensions simultaneously." — https://cloudscape.design/components/table/index.html.md
- Cloudscape 的加载规则："use `sortingDisabled` to prevent the user from sorting before items are fully loaded." — 同上

**筛选**

- NN/g 的要求："**Filters need to be discoverable, quick, and powerful.** Filter syntax should be transparent to users. Moreover, users should be able to easily understand that they are looking at filtered data (that is, there should be a **clear visual indication that filters are active**)." — https://www.nngroup.com/articles/data-tables/
- Carbon 的工具栏预算："The table toolbar is reserved for global table actions such as table settings, complex filters, exporting, or editing table data… **Include up to five actions within the table toolbar.**" — https://carbondesignsystem.com/components/data-table/usage/
- Carbon 的首列规则（与 NN/g 一致）："the (default) **first column should be a human-readable record identifier** instead of a 'mystery meat' automatically generated ID."（NN/g）— https://www.nngroup.com/articles/data-tables/ 与 Cloudscape 的对应规则是"Use the second column for status when status is relevant, for example *Running*." — https://cloudscape.design/components/table/index.html.md

**列配置（Cloudscape 的 Collection preferences 是最完整的成熟先例）**

- 组件定位："With collection preferences, users can manage their display preferences within a collection." — https://cloudscape.design/components/collection-preferences/index.html.md
- 覆盖项：**page size / content display（列顺序与可见性）/ wrap lines / striped rows / content density / sticky columns**，外加 **"View as"**（表 ↔ 卡片）。— 同上
- 列顺序用拖拽："Reordering is performed via drag-and-drop…"；列多时的建议量："**Text filtering** - optional — **Recommended when there are more than 12 column values in a table.**" — 同上
- wrap lines 的默认值："**The default is to truncate.**" — 同上
- 必须持久化："Store all the table preferences when the user leaves the page and restore them when the user comes back to the same page." — https://cloudscape.design/components/table/index.html.md
- 不要把不合适的视图硬塞进去："Don't show the *View as* section in the preferences if the data set does not display properly as a card collection." — https://cloudscape.design/components/collection-preferences/index.html.md
- 列宽持久化（表格级）："it is recommended to persist the updated column widths to store the user preference and apply on the page reload." — https://cloudscape.design/components/table/index.html.md

**数字对齐（只有两个系统明写）**

- **Cloudscape 三分法**（最精确）："**Left-align textual data**… / **Left-align categorical numeric data** (for example: dates, zip and postal codes, and phone numbers). / **Right-align quantitative numeric data** … to make them easier to compare and contrast (for example: amounts, measures, and percentages). **Format this data so that all are aligned and show the same number of decimal places.**" — https://cloudscape.design/components/table/index.html.md
- **Polaris**：表头 `format` 取 `currency`（"Right-aligned format for monetary values"）/ `numeric`（"Right-aligned format for numeric values"）。— https://shopify.dev/docs/api/app-home/latest/web-components/layout-and-structure/table
- **GOV.UK**："When comparing columns of numbers, align the numbers to the right in table cells." — https://design-system.service.gov.uk/components/table/
- **USWDS 补充了等宽字体这一层**："Right-align numerical data… consider formatting numbers that convey amounts, such as percentages, currency, or tallies, in a **monospace font**. (There's no need to apply monospace formatting or alignment to phone numbers, zip codes, dates, or other number content that can't be totaled.)" + "Predictably format columns. Take care not to vary units or formatting within the same column." — https://designsystem.digital.gov/components/table/
- **等宽数字（tabular figures）没有系统把它写成规则**——Carbon / Material / Primer 均未在表格文档中要求。这是本研究的**建议**，不是可引用的惯例。

### 2.4 空/加载/错误态

**空态必须与"零结果"和"错误"分开——三态，不是一态**

| 状态 | 定义 | 来源 |
| --- | --- | --- |
| **Empty**（真空） | 用户还没有数据 | Cloudscape："An empty state occurs when users haven't created a resource or have deleted all existing resources." |
| **Zero results**（筛选无匹配） | 有数据但筛选后为空 | Cloudscape："A zero results state occurs when users have filtered and there are no matches." 标题示例 "No matches"，动作 "Clear filter" |
| **Error**（加载失败） | 不是空态 | Cloudscape 明文禁止："**Don't use empty states for errors.** Use the flash bar and status indicator for displaying errors." |

— 以上三条均出自 https://cloudscape.design/patterns/general/empty-states/index.html.md

- Cloudscape 空态的硬要求："**Always provide an action.** Having no recourse creates confusion and prevents users from moving forward." + "**Always display a resource counter** to reflect the number of resources." — 同上
- 表格错误态的具体做法：数据获取失败用 Alert 放在表格 empty slot 里，并给 Retry；行内编辑错误走 inline edit / validation 模式；表格操作失败走 flashbar。— https://cloudscape.design/patterns/resource-management/view/table-view/index.html.md
- **Carbon 的 a11y 关键规则**："**Empty states should replace the element that would ordinarily show.** For example, an empty state for a table would replace the table and the column headers and footer should not be present. This practice avoids having a screen reader **read the entire table** before getting to the message that there is no content in the table." — https://carbondesignsystem.com/patterns/empty-states-pattern/
- Carbon 的空态三分法：no-data（首次使用）/ user-action（搜索无结果等）/ **error management**（权限、系统、配置问题）——注意 Carbon 把 error 归入空态的一种，与 Cloudscape 相反的立场。这就是 [无共识]：**错误是否算空态，Carbon 与 Cloudscape 明确对立**。— 同上
- 空值单元格的惯例：Cloudscape "**Use hyphen (-) for any empty values.**" — https://cloudscape.design/patterns/general/empty-states/index.html.md

**加载态：skeleton vs spinner**

- Carbon 的规则（最细）："**Only use skeleton states on container-based components** like tiles and structured lists or **data-based components like data tables and cards**. In most cases, action components (e.g. buttons, input fields, checkboxes, toggles) do not need to have a skeleton state." — https://carbondesignsystem.com/patterns/loading/
- Carbon 的硬禁止："**Never** represent toast notifications, overflow menus, dropdown items, modals, and loaders with skeleton states." — 同上
- Carbon 的时长阈值："If a process will take more than a moment or two to complete, **use a progress indicator instead**."（即 skeleton 只用于"几秒内"）— 同上
- Cloudscape 的对应规则："For tables, **use skeleton loading to display placeholder rows that match the table's column layout. Use a spinner for progressive loading or loading of expandable rows.**" — https://cloudscape.design/components/table/index.html.md
- Cloudscape 的加载标签 a11y 细节："`loadingText` … **In skeleton-loading mode this will be used as a label for screenreaders.**" — 同上
- 渐进加载的五态模型（可直接借用）："**Pending** — display the load more button … / **Loading** … / **Error** … / **Finished** — no more data to load. / **Empty** —" — 同上
- NN/g 的 skeleton 判断："skeleton screens are 'used **exclusively for full-page loads**'；frame-only skeletons **not recommended**" — https://www.nngroup.com/articles/skeleton-screens/

**响应时间阈值（NN/g，经典且仍被引用）**

- "**0.1 second** is about the limit for having the user feel that the system is reacting instantaneously, meaning that no special feedback is necessary except to display the result."
- "**1.0 second** is about the limit for the user's flow of thought to stay uninterrupted, even though the user will notice the delay."
- "**10 seconds** is about the limit for keeping the user's attention focused on the dialogue… they should be given feedback indicating when the computer expects to be done."
- "As a rule of thumb, **percent-done progress indicators should be used for operations taking more than about 10 seconds**."
— 均出自 https://www.nngroup.com/articles/response-times-3-important-limits/

---

## 三、操作安全标准

### 3.1 危险操作确认

**核心原则：摩擦必须按后果分级，不是一律二次确认。**

**NN/g 的八条确认框准则（最完整的通用依据）**

- "Use a confirmation dialog before committing to actions with **serious consequences**—such as destroying users' work or costing large amounts of money. In particular, consider a confirmation dialog before actions that **cannot be undone**." — https://www.nngroup.com/articles/confirmation-dialog/
- "**Do not use confirmation dialogs for routine actions.** Like in Aesop's fable, if you cry wolf too many times, people will stop paying attention to the question" — 同上
- "A confirmation dialog **must restate the user's request and explain what the computer is about to do**, with specific information that allows users to understand the effects of their action." — 同上
- 反例（为什么"你确定吗"有害）："When users are asked *Are you sure you want to do this?* without further details, the only sensible reaction is 'of course I want to do the thing I just told you to do', and hit Yes without further thinking. **Such automated behavior provides no protection at all**, and only serves to annoy users — and make them pay less attention to future warnings." — 同上
- "**Avoid giving confirmation dialogs a default Yes answer** … it's probably best not to have a default answer at all." — 同上
- 按钮标签要描述后果而非 yes/no："Instead of Yes/No answers, provide response options that summarize what will happen for each possible response. For example, in the case of file deletion, use buttons labeled **Delete file** and **Keep file**." — 同上
- 输入名称确认的门槛："Such a heavy-handed confirmation dialog should be **reserved for the most serious cases**." — 同上
- 最终兜底是撤销："do go to great lengths to provide **undo**, because some user errors will remain despite even the best of confirmation dialogs." — 同上

**Cloudscape 的三档模型（对"按后果分级"最可直接引用的落地）**

| 档 | 适用条件（原文） | 交互 |
| --- | --- | --- |
| **One-click** | "low-risk, non-critical resources that are easy to recreate… **does not use confirmation or friction**" | 立即执行，无弹窗 |
| **Simple confirmation** | "not likely to break users' running infrastructure, but … cannot be quickly recreated" | 一个 modal |
| **Additional confirmation** | "could have **serious, irreversible or cascading consequences**" | 需**书面确认**（type-to-confirm） |

— https://cloudscape.design/patterns/resource-management/delete/index.html.md

- 三档的选择轴（三维判定表）：**Severity**（是否影响运行中基础设施）/ **Cost of recreation**（低/中高/高）/ **Prerequisites**（是否有前置动作）— 同上
- 门槛规则："Use delete with additional confirmation **only for high severity deletions**, such as those that could **break running infrastructure, or create an outage**. Adding friction to low severity deletions can slow users down and create frustration." — https://cloudscape.design/patterns/resource-management/delete/delete-with-additional-confirmation/index.html.md
- **反 popover 的明确立场**："**Don't use other patterns (such as popovers or a new page) to add confirmation to a delete action. Always use a modal.**" — 同上。这与 Ant 的 `Popconfirm` 直接冲突，是 [无共识]；Cloudscape 的理由（高后果操作需要完整的后果说明空间）对 Loimi 更适用。
- Simple confirmation 的必需要素：A 标题（"Use *Delete* together with the resource type. For example: *Delete instance*"）/ B 安抚与不可逆声明（"*Permanently delete distribution X? You can't undo this action.*"）/ C 后果（"State the possible consequences… Use the info alert format"）/ D 按钮 — https://cloudscape.design/patterns/resource-management/delete/delete-with-simple-confirmation/index.html.md
- 批量删除必须给数量："*Permanently delete **7** distributions? You can't undo this action.*" — 同上

**type-to-confirm 的真实先例（都对得上 Loimi 的"删/断开"场景）**

- **GitHub 删除仓库**——三重摩擦叠加：Danger Zone → "I have read and understand these effects" → **输入仓库名**。原文："To verify that you're deleting the correct repository, **in the text box, type the name of the repository** you want to delete." — https://docs.github.com/en/repositories/creating-and-managing-repositories/deleting-a-repository
- **AWS IAM 删除角色**——先看证据再输名："review the last accessed information … If you want to proceed, **enter the name of the role** in the text input field and choose Delete." — https://docs.aws.amazon.com/IAM/latest/UserGuide/id_roles_manage_delete.html
- **AWS S3 删除桶**："confirm that you want to delete the bucket by **entering the bucket name** in the text field, and then choose Delete bucket." — https://docs.aws.amazon.com/AmazonS3/latest/userguide/delete-bucket.html

**danger 视觉通道的各系统规则**

- **Carbon**（最严）：danger button 有 primary/tertiary/ghost 三种强调度，按"是否是流程必需的主步骤"选择；且有硬禁止："**Danger buttons cannot be used in an icon only form.** Danger can be a critical action and should be applied to a button that holds higher emphasis along with a visual label." — https://carbondesignsystem.com/components/button/usage/
- **Carbon danger modal**（模态层的规范名）："**If the action is destructive or irreversible, then use a transactional danger modal.**" / "In danger modal, the **primary button is replaced by a danger button**." / "They are commonly used in high impact moments as a confirmation for an action that would result in a **significant data loss if done accidentally**." — https://carbondesignsystem.com/components/modal/guidelines/
- Carbon 还禁止模态套模态："One modal should never trigger another modal." — 同上
- **Primer**："**Danger**: Used sparingly for destructive actions, typically prompt a confirmation dialog." — https://primer.style/components/button/
- **Polaris**："Use **critical** tone only for destructive actions that are **difficult or impossible to undo**." + "Pair a cancel button with a critical-toned action button to help merchants avoid accidental destructive operations." — https://shopify.dev/docs/api/app-home/latest/web-components/actions/button
- **PatternFly**："Use danger buttons for actions a user can take that are potentially destructive or difficult/impossible to undo, like deleting or removing user data." — https://www.patternfly.org/components/button/design-guidelines/
- **Fluent 2**（最简判据）："**Alert dialogs are forceful interruptions. Use them only in cases of potential loss**, like unsaved changes or confirming destructive actions." — https://fluent2.microsoft.design/components/web/react/core/dialog/usage

**ARIA 层：确认框应是 alertdialog，不是 dialog**

- "An alert dialog is a modal dialog that **interrupts** the user's workflow to communicate an important message and acquire a response. Examples include **action confirmation prompts** and error message confirmations." — https://www.w3.org/WAI/ARIA/apg/patterns/alertdialog/
- 必需语义：`role="alertdialog"` + `aria-modal="true"` + `aria-labelledby`（可见标题）或 `aria-label`，且 `aria-describedby` 指向告警正文。— 同上
- 焦点行为：打开时焦点进入对话框内；Tab/Shift+Tab 在内部循环；Esc 关闭；关闭后焦点返回触发元素。— https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/
- **对危险操作的一条细则**："If a dialog contains the final step in a process that is not easily reversible, such as deleting data or completing a financial transaction, it may be advisable to **set focus on the least destructive action**." — 同上

### 3.2 dry-run 与预览

**这是本次研究中先例最厚的一节。四种成熟形态：**

**(a) 客户端 dry-run vs 服务端 dry-run（K8s）——语义不同，不能混用**

- `kubectl apply --dry-run` 原文："Must be `none`, `server`, or `client`. **If client strategy, only print the object that would be sent, without sending it. If server strategy, submit server-side request without persisting the resource.**" — https://kubernetes.io/docs/reference/kubectl/generated/kubectl_apply/
- `kubectl diff` 是与**在线对象**比较，不是与上次提交的文件比较：`kubectl diff` 显示 "between the current online configuration, and the configuration as it would be if applied"，退出码 0=无差异 / 1=有差异 / >1=出错。— https://kubernetes.io/docs/reference/kubectl/generated/kubectl_diff/
- **server-side dry run 会跑真实 admission**，因此需要真实写权限："Since diff performs a server-side apply request in dry-run mode, it requires granting PATCH, CREATE, and UPDATE permissions." — https://kubernetes.io/docs/tasks/manage-kubernetes-objects/declarative-config/

**(b) plan 是独立产物，且会过期（Terraform）**

- "The plan command alone **does not actually carry out** the proposed changes" — https://developer.hashicorp.com/terraform/cli/commands/plan
- "You can use the optional `-out=FILE` option to save the generated plan to a file on disk, which you can later execute by passing the file to `terraform apply`… This two-step workflow is primarily intended for when running Terraform in **automation**." — 同上
- 预览会陈旧，必须重算："If you run `terraform plan` without the `-out=FILE` option then it will create a **speculative plan**"（仅描述效果、无执行意图）— 同上
- 动作词汇表固定且含"替换"这一危险类：`-/+ Replace` "Terraform will destroy this resource and then recreate it"（replace 会销毁再建，是 infra 变更里最危险的一类）— 同上

**(c) change set 是"影响预览"的原生对象（CloudFormation，最接近 Loimi 需要的 impact preview）**

- "Change sets allow you to **preview how proposed changes to a stack might impact your running resources**, including the impact on resource properties and attributes. Whether your changes will **delete or replace any critical resources**, CloudFormation makes the changes to your stack only when you decide to execute the change set" — https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/using-cfn-updating-stacks-changesets.html
- 生成过程无副作用："CloudFormation compares your stack with the changes that you submitted to generate the change set; **it doesn't make changes to your stack at this point**."
- **诚实边界（Loimi 的 preview 也应照此措辞）**："**Change sets don't guarantee that CloudFormation will successfully update a stack.** However, pre-deployment validation checks for common failure causes during change set creation… Failures that occur because of **runtime conditions** might still occur during execution."
- 预览执行后即失效："CloudFormation removes all change sets that are associated with the stack because they aren't applicable to the updated stack."
- 每资源分类：Add / Modify / Remove；Modify 上再标 "A modification can cause the resource to be **interrupted or replaced** (recreated)."

**(d) check mode 的局限（Ansible）——最诚实的自我声明**

- "In check mode, Ansible runs without making any changes on remote systems. Modules that support check mode report the changes they would have made. **Modules that do not support check mode report nothing and do nothing.**" — https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_checkmode.html
- "**Check mode is just a simulation.** It will not generate output for tasks that use conditionals based on registered variables" — 同上
- **这条对 Loimi 是直接警示**：任何 dry-run 必须能把"本次预览未覆盖哪些判断"显式列出来，否则用户会误以为"预览通过 = 会成功"。

**Dry-run 的 UI 义务（从上述四条归纳，可引用其构成）**：预览必须（1）与真实执行走同一条校验路径（K8s server dry-run）；（2）声明有效期/陈旧条件（Terraform speculative plan、CFN change set 失效）；（3）声明覆盖率边界（Ansible 的"不支持的模块什么都不报"）；（4）把不可逆动作单列（Terraform replace、CFN replacement）。

### 3.3 撤销

**原则依据（NN/g 启发式 #3）**

- "Users often perform actions by mistake. They need a clearly marked **'emergency exit'** to leave the unwanted action without having to go through an extended process." + "Support Undo and Redo. Show a clear way to exit the current interaction, like a Cancel button." — https://www.nngroup.com/articles/ten-usability-heuristics/
- "When it's easy for people to back out of a process or undo an action, it fosters a sense of freedom and confidence." — 同上
- WCAG 侧的同向要求（3.3.4 Error Prevention，Level AA）：对"修改或删除用户可控数据"的提交，至少满足三者之一——Reversible / Checked / Confirmed。"At least one of the following is true: **Reversible** Submissions are reversible. **Checked** Data entered by the user is checked for input errors… **Confirmed** A mechanism is available for reviewing, confirming, and correcting information before finalizing." — https://www.w3.org/WAI/WCAG22/#error-prevention-legal-financial-data
  - **注意**：3.3.4 的标题限定在 legal/financial/data 场景，对运维配置是否属于 "user-controllable data in data storage systems" 存在解释空间；但它是 AA 级，且回滚能力本身是运维刚需，Loimi 应按"至少满足 Reversible 或 Confirmed"设计。

**运维领域的回滚是成熟机制，不是 UI 附加功能**

- **Junos commit confirmed（与 Loimi 场景最贴合）**："Require that the commit be confirmed within the specified amount of time… **If the commit is not confirmed within the time limit, the configuration rolls back automatically** to the precommit configuration and a broadcast message is sent to all logged-in users. … The allowed range is 1 through 65,535 minutes, and **the default is 10 minutes**." — https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html
  - 待确认期间可查询："To show when a rollback is scheduled, enter the `show system commit` command." — 同上
  - 该机制的设计目的原文："The confirmed commit operation is useful for verifying that a configuration change works correctly and **does not prevent management access to the device**." — https://www.juniper.net/documentation/us/en/software/junos/junos-xml-protocol/junos-xml-protocol.pdf
- **Junos rollback 是匿名世代**："The formerly active configuration file is saved as the first rollback configuration file (`juniper.conf.1.gz`), and any other rollback configuration files are incremented by 1."（每次 commit 都是一个回滚点）— https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html
- **MikroTik RouterOS safe mode（会话级自动回滚）**："A configuration change can cut your own connection to the router, for example a firewall rule or a wrong address. Safe mode protects against this: **if the session that holds safe mode ends without releasing it, the router undoes every change made while safe mode was on**, including changes made from other sessions." — https://manual.mikrotik.com/docs/getting-started/configuration-management
  - 会话结束方式决定结果："Control+X again … Kept. / Control+D — Undone. / The client closes the connection … Undone."
  - **有界容量且溢出行为明写**："safe mode remembers **at most 100 changes**. With more, the session leaves safe mode and **no changes are undone**."（静默失效——这正是 Loimi 必须避免的形态）
  - 并发限制："Only one session can hold safe mode."
  - 另有一条 URL 上的一手证据：https://help.mikrotik.com/docs/download/export/pdfexport-20220811-110822-1834-3013/ROS-ConfigurationManagement-110822-1834-3014.pdf
- **RouterOS undo/redo 是有界历史**："Every configuration change, made from the CLI, WinBox, WebFig or the API, is recorded in `/system/history`. The `/undo` and `/redo` commands… **The history keeps the last 100 changes and is cleared when the router reboots.**" — https://manual.mikrotik.com/docs/getting-started/configuration-management
- **kubectl rollout undo**（带修订目标）："Roll back to a previous rollout." / `--to-revision int` "The revision to rollback to. Default to 0 (last revision)." — https://kubernetes.io/docs/reference/kubectl/generated/kubectl_rollout/kubectl_rollout_undo/
  - 连回滚本身也可预览：`kubectl rollout undo --dry-run=server deployment/abc` — 同上

**UI 层撤销的成熟形态**

- Snackbar + Undo（Material 的经典模式）——**未能取证**：M3 snackbar 指南正文不可读，标 **UNVERIFIED**。可引用的替代是 NN/g 的 undo 原则（上）。
- Carbon 的 modal 变体里有独立的 `Acknowledgment` 类（只需确认信息，不产生变更），把"确认信息"与"确认动作"分开。— https://carbondesignsystem.com/components/modal/guidelines/

---

## 四、信息架构标准

### 4.1 导航模式

**深度 vs 广度（NN/g，有数据支撑）**

- "All other things being equal, **deep hierarchies are more difficult to use.** Categories that are [buried]…"— 用户在深层结构里更容易 "become lost, distracted, or … give up"；对策是需要 "**shortcuts that lead directly to lower levels**"。— https://www.nngroup.com/articles/flat-vs-deep-hierarchy/
- "3-click rule" 不被数据支持；隐藏导航会显著降低可发现性："**Discoverability is cut almost in half**"（汉堡菜单研究）— https://www.nngroup.com/articles/3-click-rule/ 与 https://www.nngroup.com/articles/hamburger-menus/

**面包屑：什么时候有用，什么时候浪费**

- "**Aren't Necessary (or Useful) for … Flat Hierarchies That Are Only 1 or 2 Levels Deep**"；且面包屑必须"**supplement** … do not replace"主导航。— https://www.nngroup.com/articles/breadcrumbs/
- 面包屑的收益场景："when they skip some of these levels (for example, because they arrived … by clicking on an external link …), breadcrumbs orient them"——**深链进站**才是面包屑的主场。— 同上
- APG 的语义要求（强制）：面包屑必须包在 `nav` landmark 内并用 `aria-label`/`aria-labelledby` 标注；当前页链接 `aria-current="page"`；`aria-current` 只能标一个元素。— https://www.w3.org/WAI/ARIA/apg/patterns/breadcrumb/ + https://www.w3.org/TR/wai-aria-1.2/#aria-current

**Tabs vs 侧栏 vs 内容切换器：Carbon 给出了最清晰的边界**

- **Tabs**："Tabs are used to group different but related content, allowing users to navigate views **without leaving the page**." 使用条件："To help reduce cognitive load, use tabs to group related information into different categories."
- Tabs 的**三个禁用场景**（原文）：
  1. "**Filtering the same content** — When toggling between different formats of the same content or filtering the same content, use **content switcher** instead."
  2. "**Indicating progress** — When the user needs to work through a step by step linear process, use a progress indicator."
  3. "**Comparing information** — Tabs should **not** be used if the user needs to compare information in different groups, as this would result in the user having to click back and forth to complete a task."
  — https://carbondesignsystem.com/components/tabs/guidelines
- **Content switcher**（低一级的视图切换）："Content switchers allow users to toggle between **alternate views of similar or related content**, showing only one content section at a time." / "Content switchers are frequently used to let users toggle between **different formats, like a grid view and a table view**." / 反向规则："When navigating between **distinct content areas** like subpages, use **tabs** instead … Content switcher is often used with tabs but at a **lower hierarchy**." — https://carbondesignsystem.com/components/content-switcher/guidelines
- **左侧导航**（Carbon UI shell left panel）用于"超过 5 个一级项"的场景；Cloudscape 的对应规则：side navigation 的四种 IA 类型（simple / collapsible / drilldown / flat），且 "**Breadcrumbs displayed on each page should reflect the same information architecture as used in the side navigation.**" — https://cloudscape.design/patterns/general/service-navigation/side-navigation/index.html.md
- Cloudscape 的收起态代价（对 Loimi 的窄屏决策有用）："**Collapsed:** … the navigation reduces to a narrow navigation rail of icons, text labels are surfaced as tooltips. Because labels are hidden by default in the collapsed state, **the rail depends on icons that users can recognize or learn easily**." — 同上

**Tabs 的 ARIA 义务（强制）**

- `tablist` / `tab` / `tabpanel` 三件套；激活 tab `aria-selected="true"`，其余 `false`；tab `aria-controls` → panel；panel `aria-labelledby` → tab。— https://www.w3.org/WAI/ARIA/apg/patterns/tabs/
- 键盘：Tab 进入 tablist 落在激活 tab，再 Tab 离开到 panel；左右方向键在 tab 间移动（可循环）；Home/End 可选；"It is recommended that tabs activate automatically when they receive focus as long as their associated tab panels are displayed **without noticeable latency**."；panel 内无可聚焦元素时 panel 应设 `tabindex="0"`。— 同上

**长页面（回答关键问题 6）**

- **没有后台管理系统专属的研究**。可用的是通用眼动数据：
  - "In our most recent study, users spent about **57% of their page-viewing time above the fold**. **74%** of the viewing time was spent in the **first two screenfuls**, up to 2160px."
  - "On general websites, more than **42%** of the viewing time fell within the top 20% of the page, and more than **65%** of the time was spent in the top 40% of the page."
  - "**81%** of the viewing time is spent in the first **three** screenfuls of information."
  - "People still don't scroll a lot — they rarely go beyond the third screenful of info."
  — 均出自 https://www.nngroup.com/articles/scrolling-and-attention/
- 该文的实践含义（原文）："Reserve the top of the page for high-priority content… Keep major CTAs above the fold." + "Beware of **false floors**… **Include signifiers (such as cut-off text) to tell people that there is content below the fold.**"
- **结论**：数据说明注意力随滚动急剧衰减，但**没有给出"页面最大高度"标准**。可引用的边界是：**首屏必须承载该页面的主要结论与主行动**；1000px+ 页面本身不被禁止，但"关键信息只在两屏之后"是可测量的缺陷。Loimi 现有规范里"单页 ≤ 1200px"是**项目自定阈值**（见 docs/ui/design-gaps.md D3），不是业界标准——引用时应这样标注。

### 4.2 双视图切换

**有成熟先例，且形态高度一致：都在对象级提供"同一对象的两种组织"，用低层级切换器。**

| 产品 | 形态 | 证据 |
| --- | --- | --- |
| **AWS Cloudscape** | Collection preferences 里的 **"View as"**：表格 ↔ 卡片 | "**View as** - optional — Users can choose to display the collection in different formats. For example: table view or card view." — https://cloudscape.design/components/collection-preferences/index.html.md |
| **AWS IAM 控制台** | 策略编辑的 **Visual / JSON 双向切换**，可对照 | "toggle … to compare the views" — https://docs.aws.amazon.com/IAM/latest/UserGuide/access_policies_create-console.html |
| **Grafana** | 面板 Inspector：**Data / Formatted data / JSON** 多视图 | https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/panel-inspector/ |
| **Carbon** | Content switcher 是通用组件，明确用于"不同格式的同一内容" | 见 §4.1 |

**切换模式的规范依据**

- 层级关系是明确的：**视图切换器比 tabs 低一级**。"Content switcher is often used **with tabs** but at a **lower hierarchy** to sort related contents within that tab content." — https://carbondesignsystem.com/components/content-switcher/guidelines
- 语义上适用的 ARIA 机制：若切换改变的是"呈现形式"而非"不同内容区"，用 `tablist` 语义也成立（APG Tabs），关键是 panel 与 tab 的 `aria-controls` / `aria-labelledby` 配对；若切换的是"同一页面的全局模式"，则应使用 `aria-pressed` 的 toggle button 或 `role="group"` + 独立按钮。
- **状态保持不变是双视图的关键要求**：Carbon 对 content switcher 的约束"Only one content tab can be selected at a time and there should always be **one selected**"（不允许全部未选）。— 同上
- **切换后不能丢上下文**：Cloudscape 的 table `critical` 经验——collection preferences 的偏好必须"Store … when the user leaves the page and restore them when the user comes back"（持久化）；对 Loimi 的 A/B 域切换，同理要求 URL 可深链、可后退（这是 Loimi 自己的 IA 文档已定的，非业界引用）。

**明确没有先例的部分**：Loimi 的 A（任务域）/ B（模型域）不是"同一数据的两种呈现格式"，而是**两种不同的组织原则 + 不同的写路径可见性**。业界最近的是 IAM 的 Visual/JSON（同一策略的两种编辑方式），但那是"同一对象的两种**表示**"，不是"两套 IA"。**这是 Loimi 需要自定义标准的区域**，见 §9。

---

## 五、实时数据标准

### 5.1 呈现方式

**强制约束：自动更新必须可暂停或可调频（WCAG 2.2.2，Level A）**

- 原文："For any auto-updating information that (1) starts automatically and (2) is presented in parallel with other content, there is a mechanism for the user to **pause, stop, or hide it or to control the frequency of the update** unless the auto-updating is part of an activity where it is essential." — https://www.w3.org/TR/WCAG22/#pause-stop-hide
- 关键细则（常被误读，原文）："The requirements for moving, blinking and scrolling content and for auto-updating content are the same except that: authors have the option of providing the user with a means to control the frequency of updates when content is auto-updating and **there is no five second exception for auto-updating** since it makes little sense to auto-update for a few seconds and then stop." — https://www.w3.org/WAI/WCAG22/Understanding/pause-stop-hide.html
  - 即：5 秒豁免只属于 moving/blinking/scrolling 分支；auto-updating 分支**从启动那一刻起**就需要机制。
- **只靠"聚焦时暂停"不合规**（原文）："For a mechanism to be considered 'a mechanism for the user to pause,' it must provide the user with a means to pause that **does not tie up the user or the focus** so that the page cannot be used… Having an animation stop only so long as a user has focus on it (where it restarts as soon as the user moves the focus away) **would not be considered a 'mechanism for the user to pause'** because it makes the page unusable in the process and would not meet this SC." — 同上
- **偏好单一全局控件**（注意：这是**非规范性 Note**）："**While not normatively required**, if a page contains more than one moving, blinking, scrolling, or auto-updating element, consider providing a **single mechanism** to pause, stop, hide, or (in the case of auto-updating content) control the update frequency that affects all these elements at the same time. While having separate controls for each of the elements does satisfy the normative requirements of this success criterion, **this won't result in a good user experience**." — 同上
- **暂停恢复的两种语义，取决于内容性质**（对实时流量视图很关键）："Pausing and resuming where the user left off is best for users who want to pause to read content and works best when the content is **not associated with a real-time event or status**." 反之："**Pausing and jumping to current display** (when pause is released) is better for information that is real-time or 'status' in nature. For example, weather radar, a stock ticker, a traffic camera, or an auction timer, would present **misleading information** if a pause caused it to display old information when the content was restarted." — 同上

**推 vs 拉、暂停 vs 继续：真实实现的取舍**

| 系统 | 事实 | URL |
| --- | --- | --- |
| Grafana | **默认不自动刷新**："By default, Grafana does not automatically refresh the dashboard." | https://grafana.com/docs/grafana/latest/visualizations/dashboards/use-dashboards/ |
| Grafana | "Auto" 间隔的算法理由："There is **no need to refresh more often then the pixels available** to draw any updates." | 同上 |
| Grafana | 手动刷新会取消在途请求："Grafana **cancels any pending requests** when you trigger a refresh." | 同上 |
| Grafana | 实时重渲染的代价（真实缺陷记录）："each re-render **dismisses any pinned tooltip** before you can interact with it" | https://grafana.com/docs/grafana/latest/visualizations/dashboards/troubleshoot-dashboards/ |
| Grafana | 防抖默认值："By default, Grafana queries your data source **every 30 seconds**" | 同上 |
| Grafana | Live 是显式的软实时："delay of a delivered message can be **up to several hundred milliseconds or higher**" | https://grafana.com/docs/grafana/latest/setup-grafana/set-up-grafana-live/ |
| Cloudscape | 刷新慢于"1-10 seconds"时要在刷新按钮旁给状态指示，文案 "Some data might be out of sync." | https://cloudscape.design/patterns/general/loading-and-refreshing/index.html.md |
| Cloudscape | **必须用 live region 宣告"最后刷新时间"的更新** | 同上 |
| 通用 | 响应时间三阈值 0.1s / 1s / 10s | https://www.nngroup.com/articles/response-times-3-important-limits/ |

**屏幕阅读器与流式更新（强制倾向）**

- `aria-live="polite"` 是默认；更新不得 "so rapid as to be annoying"。— https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Guides/Live_regions
- `assertive` 只用于"time-sensitive/critical"；否则 "**extremely annoying and disruptive … used sparingly**"。— 同上
- `role="alert"` 隐含 `aria-live="assertive"` + `aria-atomic="true"`；`role="status"` 隐含 `polite`。— https://www.w3.org/TR/wai-aria-1.2/#alert 与 https://www.w3.org/TR/wai-aria-1.2/#status
- APG 对告警的硬要求："**avoid designing alerts that disappear automatically**"；并警告"frequency of interruption"会降低可用性。— https://www.w3.org/WAI/ARIA/apg/patterns/alert/
- WCAG 4.1.3 Status Messages（AA）："status messages can be programmatically determined through role or properties such that they can be presented to the user by assistive technologies **without receiving focus**." — https://www.w3.org/TR/WCAG22/#status-messages
  - 范围澄清：搜索结果**列表本身**不是 status message，但 "Searching…" / "18 results returned" / "No results returned" 是。— https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html

**结论（对 Loimi 的实时流量视图）**：**强制部分**——默认必须有可暂停/可调频的机制，且该机制不能依赖"保持聚焦"；恢复时对实时数据应当**跳到当前**而不是回放暂停期的旧值（WCAG 对"实时/状态类"内容的建议语义）。**非强制部分**——"单一全局控件"是 WCAG 的非规范性 Note 建议，但它是本研究中唯一同时解决"可用性"与"实现成本"的形态。流式更新不得用 `assertive`；"最后更新时间"必须用 live region 宣告（WCAG 4.1.3 AA）。频率默认值参考 Grafana 的 30s 轮询与"不要比像素更快"的原则。

### 5.2 数据陈旧表达

**陈旧是一个有标准语义的状态，不是一个颜色**

| 系统 | 机制 | 原文 |
| --- | --- | --- |
| **K8s** | `observedGeneration` 与 `generation` 比对 | "if .metadata.generation is currently 12, but the .status.conditions[x].observedGeneration is 9, the condition is **out of date** with respect to the current state of the instance." — https://raw.githubusercontent.com/kubernetes/community/master/contributors/devel/sig-architecture/api-conventions.md |
| **Prometheus** | lookback 窗口后**不返回值**（不是返回 0 或旧值） | "If a query is evaluated at a sampling timestamp after a time series is marked as stale, then **no value is returned** for that time series." / "The lookback period is **5 minutes by default**" — https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md |
| **Prometheus** | 自打时间戳的 exporter 行为不同（会保留旧值 5 分钟） | "series that stop being exported take the last value for (by default) 5 minutes before disappearing." — 同上 |
| **Grafana** | null/空值有专门渲染配置 | "No value: Enter what Grafana should display if the field value is empty or null. **The default value is a hyphen (-)**." — https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/configure-standard-options/ |
| **Grafana** | "No data" 与 "Error" 是两种不同的告警评估状态 | 见 §1.2 表 |
| **Cloudscape** | 相对时间阶梯（有明确边界值） | `0-59s` → "Now"；`1-59m` → "# minutes ago"；`1-24h`；`1-31d`；`1-4w`；`1-12mo`；`>12mo` → "# years ago" — https://cloudscape.design/patterns/general/timestamps/index.html.md |
| **Cloudscape** | **推荐相对时间** | "**Relative timestamps are easier for users to read, so we recommend them for most use cases.**" — 同上 |
| **Cloudscape** | "最后更新"的固定标签 | "For the last successful refresh, use the label: ***Last updated***" — 同上 |
| **Cloudscape** | 相对时间必须暴露绝对时间 | `<time datetime="..." title="...">` 需给绝对时间（其文档含示例片段）— 同上 |
| **Cloudscape** | 刷新慢时的状态指示文案 | "Some data might be out of sync." — https://cloudscape.design/patterns/general/loading-and-refreshing/index.html.md |

**对 Loimi 的直接含义**：`applied ≠ actual` 的"分离"本身就是一种陈旧，且 Loimi 的五视图里 applied 携带 revision、actual 携带观察时刻——**这两个时间戳与版本号必须在同一行可见**，否则"applied 与 actual 不一致"无法与"actual 只是还没刷新"区分。K8s 用 `observedGeneration` 正是为了解决这个歧义。

---

## 六、可访问性标准

### 6.1 对比度

**[强制] WCAG 2.2 的四个数值门槛**

| SC | 级别 | 要求 | 原文 |
| --- | --- | --- | --- |
| **1.4.3** Contrast (Minimum) | AA | 正文 **4.5:1**；大字号 **3:1** | "The visual presentation of text and images of text has a contrast ratio of at least 4.5:1" — https://www.w3.org/TR/WCAG22/#contrast-minimum |
| **1.4.11** Non-text Contrast | AA | UI 组件与状态、图形对象 **3:1** | "at least 3:1 against adjacent color(s)" — https://www.w3.org/TR/WCAG22/#non-text-contrast |
| **1.4.1** Use of Color | A | 颜色不得为唯一手段 | 见 §1.1 |
| **1.4.12** Text Spacing | AA | 用户覆盖行高到 1.5×、段距 2×、字距 0.12×、词距 0.16× 时内容不得丢失 | "no loss of content or functionality occurs by setting all of the following" — https://www.w3.org/WAI/WCAG22/Understanding/text-spacing.html |

- 大字的定义含 CJK："with at least 18 point or 14 point bold or **font size that would yield equivalent size for Chinese, Japanese and Korean (CJK) fonts**" — https://www.w3.org/TR/WCAG22/#dfn-large-scale
- 对比度公式（规范定义）："(L1 + 0.05) / (L2 + 0.05)" — https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio
- **不要四舍五入**："computed values should not be rounded (e.g. **2.999:1 would not meet** the 3:1 threshold)" — https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html
- **焦点环也必须满足 3:1**：同一条 1.4.11 的要求覆盖"focus indicator"与相邻背景的对比。— 同上
- **Loimi 现有规范的自查点**〔2026-12-05 后补：已修〕：visual-spec.md §9 曾自报 `text-tertiary #858E9A` 在 `raised #282C31` 上只有 **4.24:1**（低于 AA 正文 4.5:1），约 67 处使用——**这是一个已识别的强制项违规**。该文倾向的"降 raised"方案经计算不可行：受该文 §0 自身"相邻表面亮度差 ≥8"约束，`raised` 亮度须 ≥39.7，而该亮度下原 `#858E9A` 对任何 `raised` 的对比度上限只有 4.46:1。最终改前景：`text-tertiary` → `#8A93A0`（对 raised 4.52:1）。同轮另修了本文未列的控件边框违规（`line-strong` `#454B52` 对 raised 1.59:1 → `#71777E` 3.11:1）。

### 6.2 键盘

**[强制] 相关 SC（全部为 A/AA）**

- **2.1.1 Keyboard (A)**："All functionality of the content is operable through a keyboard interface without requiring specific timings for individual keystrokes…" — https://www.w3.org/TR/WCAG22/#keyboard
- **2.1.2 No Keyboard Trap (A)**：焦点进入组件必须能用键盘移出；若需要非常规按键，必须告知用户方法。— https://www.w3.org/TR/WCAG22/#no-keyboard-trap
- **2.4.3 Focus Order (A)**："focusable components receive focus in an order that preserves meaning and operability" — https://www.w3.org/TR/WCAG22/#focus-order
- **2.4.7 Focus Visible (AA)**：必须有键盘焦点可见的操作模式。— https://www.w3.org/TR/WCAG22/#focus-visible
- **2.4.11 Focus Not Obscured (Minimum) (AA，2.2 新增)**："When a user interface component receives keyboard focus, the component is **not entirely hidden due to author-created content**." — https://www.w3.org/TR/WCAG22/#focus-not-obscured-minimum
  - 这条对**吸顶表头 + 吸底工具条 + 侧滑抽屉**的密集后台界面是真实约束：焦点不能落在被这些固定层遮住的位置。
- **2.5.7 Dragging Movements (AA，2.2 新增)**："All functionality that uses a dragging movement for operation can be achieved by a **single pointer without dragging**, unless dragging is essential…" — https://www.w3.org/TR/WCAG22/#dragging-movements
  - 直接命中 Cloudscape 的**拖拽调整列顺序**（collection preferences）与列宽拖拽：必须提供非拖拽替代路径。
- **2.5.8 Target Size (Minimum) (AA，2.2 新增)**："The size of the target for pointer inputs is at least **24 by 24 CSS pixels**"，例外含 Spacing（24px 圆不与其他目标相交）/ Inline / Equivalent / UA / Essential。— https://www.w3.org/TR/WCAG22/#target-size-minimum
  - **对紧凑表格的直接约束**：行内操作按钮（图标按钮、开关）在 compact 密度下最容易跌破 24px。这也是 Cloudscape 把紧凑标度豁免于小目标控件的原因。

**APG 提供的具体键盘模型**

- **Grid（可交互表格）**：方向键逐单元格移动；Home/End 行首/行尾；Ctrl+Home/Ctrl+End 表格首/末单元格；PageUp/PageDown 按作者定义的行数翻页。— https://www.w3.org/WAI/ARIA/apg/patterns/grid/
- **Table（静态表格）**：无键盘交互；每个内嵌 widget 都是独立 Tab 停靠点——**这就是为什么"表格里塞满开关"会让 Tab 序列爆炸**。— https://www.w3.org/WAI/ARIA/apg/patterns/table/
- **Dialog**：打开时焦点进入；Tab/Shift+Tab 内部循环；**Esc 关闭**；关闭后焦点返回触发元素。— https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/
- **Combobox（筛选器）**：Down 进入弹层；Esc 关闭弹层；Enter 接受选中项。— https://www.w3.org/WAI/ARIA/apg/patterns/combobox/
- **Listbox**：Home/End "strongly recommended for lists with more than five options"；"**Type-ahead is recommended for all listboxes, especially those with more than seven options**"。— https://www.w3.org/WAI/ARIA/apg/patterns/listbox/
- **重要负面发现**：APG 的 "live regions" practice 页**已 404**（`/practices/live-regions/`）；当前权威指引是 WCAG 技术 **ARIA22**。— https://www.w3.org/WAI/ARIA/apg/practices/live-regions/ (404) 与 https://www.w3.org/WAI/WCAG22/Techniques/aria/ARIA22

### 6.3 屏幕阅读器

**[强制] 语义要求**

- **4.1.2 Name, Role, Value (A)**：所有 UI 组件的名称与角色可程序化确定；可设置的状态/属性/值可程序化设置；变更可被 AT 感知。— https://www.w3.org/TR/WCAG22/#name-role-value
- **4.1.3 Status Messages (AA)**：见 §5.1。
- **1.4.13 Content on Hover or Focus (AA)**（对 tooltip 密集的运维界面是硬约束）：必须 **Dismissible**（不移动指针/焦点即可关闭）、**Hoverable**（指针能移到内容上而不消失）、**Persistent**（直到触发移除或用户关闭）。— https://www.w3.org/TR/WCAG22/#content-on-hover-or-focus
- **表格语义**：优先原生 `<table>`；`role="table"` 需要 `row`/`cell`/`columnheader`/`rowheader` 完整结构；表格需 `aria-labelledby`。"authors are **strongly encouraged** to use a native HTML table element whenever possible" — https://www.w3.org/WAI/ARIA/apg/patterns/table/
- **`aria-sort`**：见 §2.3。
- **虚拟滚动的行/列索引**：见 §2.2。
- **状态指示器的无障碍陷阱**（Cloudscape 给的实例，对 Loimi 的"点+词"模式直接相关）："If the icon and color of the status indicator communicate additional information to the status text, add an `aria-label`… Without the aria-label, it is unclear whether *terminated* is an expected outcome or not." — https://cloudscape.design/components/status-indicator/index.html.md
- **Carbon 的 a11y 后果链**（why disabled 必须配解释）：默认 disabled "is **not read by a screen reader**" → 所以"为什么禁用"不能只靠变灰。— https://carbondesignsystem.com/patterns/disabled-states/
- **空态必须替换表格本身**（否则读屏会先读完整张空表）：见 §2.4。

**当前 WCAG 2.2 的变化（引用时不要用旧版）**

- WCAG 2.2 于 2023-10-05 成为 Recommendation；相对 2.1 新增 **9** 条 SC，并**移除了 4.1.1 Parsing**（obsolete）。— https://www.w3.org/WAI/standards-guidelines/wcag/new-in-22/
- 新增条目与级别：2.4.11 Focus Not Obscured (Minimum) **AA**；2.4.12 (Enhanced) **AAA**；2.4.13 Focus Appearance **AAA**；2.5.7 Dragging Movements **AA**；2.5.8 Target Size (Minimum) **AA**；3.2.6 Consistent Help **A**；3.3.7 Redundant Entry **A**；3.3.8 Accessible Authentication (Minimum) **AA**；3.3.9 (Enhanced) **AAA**。— 同上
- **不要引用 4.1.1 Parsing**——它在 2.2 已删除。

---

## 七、国际化标准

### 7.1 数字、日期、单位

**标准层：CLDR 是这些格式的权威数据源**

- "CLDR (Common Locale Data & Rules) supplies key information and structures critical for programs and operating systems around the world… you'll see the format of the dates …, numbers, units …, and the alphabetical order of the files. All of these will vary depending on your language." + "Over 100 languages are supported" — https://cldr.unicode.org/
- UTS #35（LDML）规范覆盖："identifiers for locales, units of measurement, numbering systems, and calendars; formatting of dates, times, timezones, numbers, currencies, and measurements; sorting and searching data and rules" — https://www.unicode.org/reports/tr35/
- 当前版本 **CLDR 49**，UTS #35 dated 2026-10-21。— 同上

**数字分组：这是 Loimi docs/ui/design-gaps.md D2 提出的问题的标准答案**

- 分组符与分组大小是 **locale 数据**，不是常量："`group` separates clusters of integer digits… commonly used for thousands (**grouping size 3**, e.g. 100,000,000) or in some locales, **ten-thousands (grouping size 4**, e.g. "1,0000,0000"). There may be **two different grouping sizes**: the primary grouping size used for the least significant integer group, and the secondary grouping size used for more significant groups; these are not the same in all locales (e.g. "12,34,56,789")." — https://www.unicode.org/reports/tr35/tr35-numbers.html
- `minimumGroupingDigits` 控制"多少位以上才分组"，且**各 locale 不同**（波兰语 4 位才分组）："The minimumGroupingDigits can be used to **suppress groupings below a certain value**. This is used for languages such as Polish, where one would only write the grouping separator for values above 9999." — 同上
  - 该页给了完整对照表（minimumGroupingDigits × grouping size × input → formatted），例如 `2 / 3 / 1000 → 1000`、`1 / 4 / 10000 → 1,0000`。— 同上
  - **这直接支持 Loimi 用户提出的"4 位分组"要求**：4 位分组是 CLDR 里真实存在的一类（东亚 locale 的 ten-thousands），不是自定义。
- ECMAScript 侧对应物是 `Intl.NumberFormat` 的 `useGrouping`，取值 `"always" | "auto" | "min2" | true | false`，且"**The default is `"min2"` if notation is `"compact"`, and `"auto"` otherwise**"——即浏览器默认就按 locale 决定是否分组，而不是恒分组。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/NumberFormat/NumberFormat
- **`Intl.NumberFormat` 的能力边界（覆盖 Loimi D2 的大部分类别）**：
  - `style`: `"decimal"` / `"currency"` / `"percent"` / `"unit"`；`style:"unit"` 时 `unit` 必填，`unitDisplay` 取 `"short"`（默认，如 "16 l"）/ `"narrow"`（"16l"）/ `"long"`（"16 litres"）。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/NumberFormat/NumberFormat
  - `notation: "compact"` 依赖 locale：同一数值在 zh-CN 输出 `9.9亿`、在 fr long 输出 `988 millions`、在 en-GB 输出 `988M`。**这就是"1.28M vs 128万"问题的标准解**——不该手写后缀。— 同上
  - `useGrouping` / `compactDisplay` / `roundingIncrement` 等选项同页。
- **警告**：CLDR/`Intl` 覆盖不了 Loimi D2 里列的"字节单位（MB vs MiB）"与"MAC 地址分隔符"——前者是**工程惯例而非 locale 数据**，后者是**协议表示而非 locale 数据**。这两类必须由 Loimi 自己的格式化层定义，不能指望 `Intl`。

**日期与时间**

- **传输用 UTC，展示按 locale**：
  - RFC 3339 §4.1："Because the daylight saving rules for local time zones are so convoluted and can change based on local law at unpredictable times, true interoperability is best achieved by using **Coordinated Universal Time (UTC)**." — https://www.rfc-editor.org/rfc/rfc3339
  - RFC 3339 §5.2："Because no date and time format is readable according to the conventions of all countries, Internet clients **SHOULD be prepared to transform dates into a display format suitable for the locality**. This may include translating UTC to local time." — 同上
  - RFC 3339 对歧义格式的判词：`10/11/1996` is "**completely unsuitable for global interchange** because it is interpreted differently in different countries" — 同上
  - W3C "Working with Time and Timezones"："Whenever possible, use UTC or choose a consistent time zone when creating time-based content or data value so that values from discrete sources can be compared more readily." — https://www.w3.org/TR/timezone/
  - 同文的另外两条实战建议："Generating content that omits zone offset information (where it exists) is a **recipe for errors later**"；"Serializations that use **time zone IDs** instead of relying on offsets are **RECOMMENDED**"。
- **展示能力在 `Intl.DateTimeFormat`**：`timeZone` 接受 IANA 名（默认取运行时时区）；`dateStyle`/`timeStyle` 取 `full|long|medium|short`，会随 locale 展开成不同字段组合，且不能与 `weekday`/`month` 等单字段选项同用。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/DateTimeFormat/DateTimeFormat
- **相对时间**：`Intl.RelativeTimeFormat` 的 `numeric:"auto"` 可输出 "yesterday" 而非 "1 day ago"（中文对应"昨天"/"1 天前"）。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/RelativeTimeFormat
- **一周首日/周末日是地区数据**，不能假设周一起或日起：CLDR `weekData/firstDay`（`001`=mon，BD/MV=fri，AE/AF/BH/DZ/EG/IQ/IR/JO…=sat）；`Intl.Locale.getWeekInfo()` 直接给 `firstDay`（1=周一…7=周日），例如 `en-US → {firstDay:7}`、`en-GB → {firstDay:1}`。— https://www.unicode.org/reports/tr35/tr35-dates.html#Week_Data 与 https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/Locale/getWeekInfo

**单位**

- 单位模式是 CLDR 数据且**带复数变格**：`<unitPattern count="one">{0} day</unitPattern>` / `count="other">{0} days</unitPattern>`；德语还有性/格变体。— https://www.unicode.org/reports/tr35/tr35-general.html
- 单位体系随地区且随**用途**变，不只是公制/英制："a program (or database) could use 1.88 meters internally, but then for person-height have that measurement convert to **6 foot 2 inches for en-US** and to **188 centimeters for de-CH**" — 同上
- 度量制是 territory 数据：metric（`001`）/ US / UK（UK 混用且英制容积与 US 不同）。— 同上

**复数、列表、排序（Loimi D2 明确提到的三类）**

- `Intl.PluralRules.select()` 返回 `zero|one|two|few|many|other`；英语只有 two forms，中文只有 other。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/PluralRules
- `Intl.ListFormat` 的 `type` 取 `conjunction`（默认，"A, B, and C"）/ `disjunction`（"A, B, or C"）/ `unit`。**这正是"甲、乙、丙" vs "A, B, and C" 的标准解**。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/ListFormat/ListFormat
- `Intl.Collator` 的 `collation` 选项："Variant collations for certain locales, such as `"emoji"`, `"pinyin"`, `"stroke"`"；`numeric:true` 使 "1" < "2" < "10"。— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/Collator/Collator
- **中文排序的默认值有标准答案**（Loimi D2 问的"拼音 vs 笔画"）：CLDR 里 `zh` 的默认 collation 是 **pinyin**，`zh-Hant` 的默认是 **stroke**："`zh → zh/pinyin — default type for zh`" / "`zh-Hant … default type for zh-Hant is "stroke"`" — https://www.unicode.org/reports/tr35/tr35-collation.html

**数字列对齐（交叉引用 §2.3）**：GOV.UK 与 Cloudscape/USWDS 的三方规则是唯一可引用的一手依据。**cell 内数字与列宽计算的耦合**（Loimi D2 提到的"列宽依赖格式"）在任何设计系统里都没有成文标准——属于 Loimi 需自定义的部分。

### 7.2 中英排版

**行高：中文需要比同字号拉丁文更大的行距（有规范数值）**

- clreq（W3C 中文排版需求）："The line gap for the type area is commonly set to a value **between 50% and 100% of the height of the character frame** … the line gap **usually does not exceed the font size**. Increasing the line gap beyond the font size **does not improve the reading experience**."（clreq §7.1.1.5）— https://www.w3.org/TR/clreq/#x7-1-1-5-considerations-when-designing-the-type-area
- clreq 的行高定义："line height = font size / 2 + line gap + font size / 2 = **font size + line gap**"（clreq §7.1.1.5）— 同上
  - 即行高 = 1.5×–2.0× 字号。**注意 clreq 是 W3C Group Note（Draft），不是 Recommendation**，其数值是可引用的排版指导，不构成 WCAG 那样的合规要求。
- jlreq（日文）对应值："It is common that the line gap for the kihon-hanmen is set to a value between **half-em spacing and the one em spacing** of the character frame … one em spacing or close to it is more appropriate when the line length is longer than 35 characters."（jlreq §2.4.2）— https://www.w3.org/TR/jlreq/
- **Loimi 现有规范的对照**：visual-spec.md 用 body 13/1.45、meta 12/1.4——**低于 clreq 给出的 1.5×–2.0× 区间**。这是可引用的中文可读性风险，但按证据强度应归入惯例层（clreq 是 Group Note Draft，非规范）。

**字距：中文默认不拉字距**

- clreq §6.3.1："When composing a line with characters, in principle, **no extra spacing appears between their character frames**. This is called **solid setting**." — https://www.w3.org/TR/clreq/#x6-3-1-principles-for-arranging-characters-during-chinese-composition
- 拉开字距只用于短展示串（标题、图表题注等少数场景）："It is common in books to increase the tracking … for the following cases: To achieve a balance between running heads with different numbers of characters … For captions of illustrations and tables, which only have a few characters"（clreq §6.3.1.1）— 同上
- 直接含义：**UI 正文（尤其表格单元格）不应加 letter-spacing**。

**斜体：中文没有斜体，不要伪造**

- 在 clreq 与 jlreq 的英文正文中，检索 "italic"/"oblique" 命中 **0 次**。
- 中文的强调机制是**着重号**（不是斜体）：clreq §5.3.1 "Emphasis marks, also known as emphasis dots, are symbols placed on the line head or line foot to emphasize the text…" — https://www.w3.org/TR/clreq/#x5-3-1-emphasis-marks
- jlreq 给的强调手段是换字面（明朝体 → ゴシック体）、换色、加括号、傍线，而非斜体。— https://www.w3.org/TR/jlreq/ (§3.3.9)
- 中文正文用**黑体加粗**表强调："In body text, characters in Hei style with thicker strokes typically indicate emphasis."（clreq §3.1.1.3）— https://www.w3.org/TR/clreq/
- **CSS 层同向支持**：浏览器会对没有 italic 面的字体做**几何倾斜合成**，这是质量最差的做法——`font-style: italic` 的合成斜体在 CSS Fonts 4 中被定义为 fallback："Synthesis is a fallback strategy because the end result, while perhaps better than nothing at all, **does not meet the level of quality of a face designed for the purpose**." — https://drafts.csswg.org/css-fonts-4/#font-synthesis-style
  - 可用 `font-synthesis-style: none` 禁止合成。**对中文 UI，正确做法是根本不用 italic 表达语义**。

**断行：标点禁则**

- clreq §6.1.1（推荐做法 "basic"）："Pause or stop punctuation marks (secondary commas, commas, semicolons, colons, periods, exclamation marks, and question marks), **closing** quotation marks, closing parentheses, closing angle brackets, connector marks, interpuncts, and solidi **should not appear at the line start**. **Opening** quotation marks, opening parentheses, and opening angle brackets **should not appear at the line end**." — https://www.w3.org/TR/clreq/#x6-1-1-prohibition-rules-for-line-start-and-line-end
- 该规则的性质："Prohibition rules for line start and line end are **styling issues**. The user agent can choose or customize the rules…" — 同上（即不是强制规范，但浏览器默认行为需要被 UI 的 `word-break`/`line-break` 设置配合，而不是被覆盖）
- 西文词不得在中文里从中间断开："Western words interspersed in horizontal text … **must not be broken across two lines**, unless they're hyphenated."（clreq §6.1.4）— https://www.w3.org/TR/clreq/

**行宽（measure）**

- WCAG 1.4.8（**AAA**）："Width is no more than **80 characters or glyphs (40 if CJK)**" — https://www.w3.org/TR/WCAG22/#visual-presentation
- clreq：正文行宽 "most books have line lengths of body text in the range between **17 to 40 characters**"；横排正文 "should not exceed **48 characters**"。（§7.1.1.5）— https://www.w3.org/TR/clreq/#x7-1-1-5-considerations-when-designing-the-type-area
- jlreq："The best line length … is around 52 characters, maximum, in vertical writing mode, and **40 characters, maximum**, in horizontal writing mode."（§2.4.2）— https://www.w3.org/TR/jlreq/

**中英混排的间距**

- 中文与西文/数字之间默认约 **1/4 em**："use a spacing of no more than one-quarter of the width of a Han character between Han characters and Western letters or European numerals."（clreq §2.1.3 与 §6.2.2.4）— https://www.w3.org/TR/clreq/
- 全角 ASCII 不应用于排版：clreq §4.1 指出"Formerly, fullwidth ASCII characters were often used… Nowadays, typesetting engines allow for proportional or monospace fonts … rather than forcing the user to resort to the old **fullwidth blocks of Latin letters and European numerals**"。— https://www.w3.org/TR/clreq/
  - **对 Loimi 的具体含义**：ID、IP、MAC、协议名一律用比例/等宽西文字面，不要用全角字符对齐。这与 visual-spec.md 把 ID/数值改用 `JetBrains Mono` 的方向一致。
- 中文标点占 1 em（两字宽破折号/省略号除外）；标点是否挤压是**地区差异**（台湾多不调、大陆与香港多调）——clreq §6.3.2。— https://www.w3.org/TR/clreq/

**字号：中文需要更大**

- clreq 正文标准是 5 号（10.5pt ≈ 3.7mm）；"The acceptable **minimum** size … is Size 6 (**7.875 pt** ≈ 2.8 mm). If a smaller size is used, it will be **difficult to read** due to the complex structure of Han characters."（§7.1.1.5）— https://www.w3.org/TR/clreq/#x7-1-1-5-considerations-when-designing-the-type-area
  - 7.875pt ≈ **10.5px**。Loimi 现有规范把 12px 定为"绝对下限"，高于 clreq 的可接受下限，方向正确。
- 标题字号："the characters in the heading should be **10% to 20% larger**"（clreq §7.1.3.2）— https://www.w3.org/TR/clreq/
- WCAG 的"大字号"定义也显式包含 CJK 等效字号（见 §6.1），说明规范层已承认 CJK 的字号语义不同。

**文本膨胀（设计余量）**

- W3C i18n："English and Chinese text is typically very compact, and **text translated from these languages will typically be longer** in the translation than the original – sometimes to an alarming degree." — https://www.w3.org/International/articles/article-text-size
- 该文引用 IBM 的膨胀率（英→欧语）：≤10 字符 **200–300%**；11–20 → **180–200%**；21–30 → **160–180%**；31–50 → **140–160%**；51–70 → **151–170%**；>70 → **130%**。— 同上
- 设计含义（原文）："the more **flexibly** you can design the layout, the better. Allow text to reflow and avoid small fixed-width containers or tight squeezes"；"the smaller the English text, the more likely it is to be squeezed into a small space, such as alongside a form entry field, or inside a graphic, or a set of **width restricted tabs**"。— 同上
- **对 Loimi 的含义**：即使只做中英双语，中→英方向的膨胀仍然存在（中文 2–4 字的状态词译成英文常变 8–15 字符），所以**状态词列宽、tab 标签宽、按钮宽都必须按"不可预设固定宽"设计**。中文 4 字状态（如"交接中"3 字）→ 英文 "handing off" 会明显变宽。

---

## 八、各设计系统对比

**说明**：只填有官方来源的格；"未文档化"表示官方文档没写，不是不存在。

| 维度 | Carbon (IBM) | Material 3 | Ant Design | Cloudscape (AWS) | Primer (GitHub) | Polaris (Shopify) | PatternFly | Fluent 2 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **表格行高** | **24/32/40/48/64** px，五档，表头必须同高 | **M3 无数据表**；M2：行 52dp / 表头 56dp | 无 px；padding-block 16/12/8 | 无 px；comfortable/compact 两模式 | 未文档化（experimental） | 未文档化 | — | 无 DataGrid 文档 |
| **密度模型** | 五档组件尺寸 | 4dp density 阶梯（实现层） | `size`: large(默认)/middle/small（small 仅 modal） | **两模式，comfortable 强制默认**，用户可切 | 无 | 无 | — | 无 |
| **状态类型集** | 通知四态 + 状态色板（含 gray/purple） | **仅 error**（无 success/warning/info 角色） | Badge `status`: success/processing/default/error/warning | 9 类：error/warning/success/info/stopped/pending/in-progress/loading/not-started | Label 10 变体（含 attention/severe/done） | Badge tone 含 **caution 与 warning 双档** + critical | status 四态 + severity 六档 | MessageBar 四态 |
| **`unknown` 的表达** | **purple = undefined**；gray = 未开始 | 无 | `default`（中性） | 无显式 unknown；gray 兜底 | `default` | `neutral` | **显式 `Undefined` 档** | 未文档化 |
| **禁止纯色编码** | **是，量化（≥3/4 要素）** | — | — | **"Never rely on color alone"** | — | — | 图标必须带文字 | — |
| **空态** | 三分法（含 error management）；**必须替换表格本身**（a11y） | 无官方空态模式 | `Empty` 组件 + ConfigProvider | **empty ≠ zero-results**；"Don't use empty states for errors" | 未取证 | `empty-state` 跨全部列 | — | — |
| **加载** | skeleton 仅限容器/数据类；**禁止用于 modal/toast/menu** | spinner；无 skeleton | `Spin` + `Skeleton`（无选择规则） | 表格用 skeleton 行；渐进加载用 spinner | 组件存在，无规则 | spinner/progress；无 skeleton | — | Skeleton/Spinner |
| **危险操作** | danger button（primary/tertiary/ghost，**禁 icon-only**）+ **transactional danger modal** | 仅 error 色 | `Modal.confirm` + `okButtonProps danger`；`Popconfirm` | **三档删除模式**，**必须用 modal**（禁 popover） | danger variant "used sparingly" | `critical` tone 仅限不可逆 | danger button 用于破坏性操作 | "Alert dialogs only for potential loss" |
| **排序** | 表头三态；只有排序列显示图标 | 表头排序 | `sorter` + `sortDirections` | 单列默认；多列带优先级数字徽标 | 未文档化 | 表头排序 | — | — |
| **列配置** | 工具栏 table display settings（≤5 个动作） | 未文档化 | 应用自拼（`columns`/`hidden`） | **Collection preferences**（列序/可见性/页大小/wrap/density/sticky/**View as**） | 未文档化 | 未文档化 | — | — |
| **分页 vs 虚拟** | 分页在底部 + Load more | 核心无分页 | **两者都是一等 prop** | **偏好分页，禁止同时用** | 未文档化 | 仅分页 | — | — |
| **数字对齐** | 未文档化 | 未文档化 | 未文档化 | **三分法（文本左/categorical 左/quantitative 右）** | 未文档化 | **`format`: currency/numeric 右对齐** | — | — |

**引用注意**：
- **M3 的"仅 error"是结构性事实**，由两条独立一手来源确认：① `material-web` 的官方 color token 文档只列 Primary/Secondary/Tertiary/**Error**/Neutral，无 success/warning/info（https://raw.githubusercontent.com/material-components/material-web/main/docs/theming/color.md ；② M3 color roles 页的六个角色组是 primary/secondary/tertiary/**error**/surface/outline。**因此"想要 success/warning 状态色就不能从 M3 取"是一个可引用结论**，但应表述为"Material 的角色集不含 success/warning"，而非"Material 禁止"。
- **不要把 M3 的 26 个 role 数字写进文档**——该数字未能从 M3 的一手渲染页取证。
- **Carbon 没有"绿色只能用于 success"的成文规定**。Carbon 做的是给状态色分配语义 token 角色（`$support-*` = "Notification elements and status indicators"，https://carbondesignsystem.com/building-blocks/foundations/color#roles 。**不要写成"Carbon 禁止绿色他用"**——证据不支持这个更强的说法。

---

## 九、对 Loimi 的启示

### 9.1 必须遵守（强制项，违反即缺陷）

| # | 标准 | 出处 | 对 Loimi 的具体后果 |
| --- | --- | --- | --- |
| M1 | 颜色不得为唯一状态编码 | WCAG 1.4.1 (A) | "点 + 词"方向正确；但 status 单元必须有**文字**，且文字必须在 DOM 中对 AT 可见 |
| M2 | 状态相关非文本对比 ≥ 3:1 | WCAG 1.4.11 (AA) | `StatusCell` 的 6px 状态点若与底色 <3:1 即违规；**小色点尤其容易不达标** |
| M3 | 正文 4.5:1 / 大字 3:1 | WCAG 1.4.3 (AA) | visual-spec.md §9 曾自报 `text-tertiary` 4.24:1 **不达标**；**已于 2026-12-05 修复**（改前景为 `#8A93A0`，对 raised 4.52:1）。注：M2 的 3:1 同样适用于控件边框，`line-strong` 同轮修复（→ `#71777E`，对 raised 3.11:1） |
| M4 | 自动更新必须提供暂停或可调频机制 | WCAG 2.2.2 (A) | 流量/会话实时视图必须可暂停；"保持聚焦才暂停"**不算**。全局控件是 Note 级建议（→ C16） |
| M5 | 全部功能键盘可达，且无键盘陷阱 | WCAG 2.1.1 / 2.1.2 (A) | 表格行内操作、域切换、抽屉都要有键盘路径 |
| M6 | 焦点可见且不被固定层完全遮挡 | WCAG 2.4.7 / 2.4.11 (AA) | 吸顶表头 + 吸底操作条 + 抽屉三者叠加时，焦点可能落在遮挡区 |
| M7 | 指针目标 ≥ 24×24 CSS px（或满足间距例外） | WCAG 2.5.8 (AA) | **compact 36px 行里的图标按钮是高风险区** |
| M8 | 拖拽功能必须有非拖拽替代 | WCAG 2.5.7 (AA) | 列宽拖拽、列序拖拽必须配按钮式替代 |
| M9 | 状态消息可被 AT 感知且不抢焦点 | WCAG 4.1.3 (AA) | operation 结果、刷新时间、错误都必须走 live region |
| M10 | 确认对话框用 alertdialog 语义 + Esc + 焦点返回 | APG Alert Dialog / Dialog | 危险操作的 modal 必须满足 |
| M11 | 面包屑用 nav landmark + `aria-current="page"` | APG Breadcrumb | Loimi IA 的深层次导航已需要面包屑，语义必须对 |
| M12 | 虚拟滚动表格必须声明真实行数/索引 | APG grid-and-table-properties | 若列表用虚拟滚动，`aria-rowcount`/`aria-rowindex` 是前提，不是优化 |
| M13 | 传 UTC、按 locale 展示；不手写日期格式 | RFC 3339 §4.1/§5.2 | operation 账本的时间戳必须存 UTC、显示本地时区并标注时区 |

### 9.2 应当遵守（惯例，强证据，偏离需理由）

| # | 惯例 | 出处 | 说明 |
| --- | --- | --- | --- |
| C1 | `unknown` 是**独立第三态**，不与 error 合流 | K8s Conditions / GEP-1364 / Nagios / CloudWatch | Loimi 五视图里 actual=unknown 是"证据缺失的终态"，绝不能渲染成 warning |
| C2 | 禁用必须解释原因，且原因不能被 disabled 样式承载 | Carbon disabled states（"not read by a screen reader"） | 祖先禁用压制子项这类状态，文字原因必须在 DOM 里 |
| C3 | status 与 severity 是正交两维 | PatternFly | capability 的"启用与否"与"影响多大"必须分列表达 |
| C4 | 密度是用户可选项，默认宽松 | Cloudscape density | 44px 默认 + 可选 36px 密度，方向与该惯例一致 |
| C5 | 紧凑密度有豁免区（帮助/告警/表单错误/小目标控件） | Cloudscape density | 若引入 compact，这些区域不得压缩 |
| C6 | 危险操作摩擦按后果分级（三档） | Cloudscape delete patterns | Loimi 的"断开网络"类操作天然是最高档 |
| C7 | 致命操作需 type-to-confirm，且要说明后果 | NN/g + GitHub/AWS 先例 | "停用最后一个可写入口"是该档 |
| C8 | dry-run 必须声明覆盖边界与有效期 | K8s dry-run / Terraform plan / CFN change set / Ansible check mode | Loimi 的 plan 评审面板必须写"本预览未覆盖什么" |
| C9 | 空态 ≠ 零结果 ≠ 错误（三态分开） | Cloudscape（Carbon 在"错误是否算空态"上持相反立场 → 有分歧） | Loimi 至少要区分"没数据"与"筛选无匹配" |
| C10 | 数字列右对齐；categorical（时间/编号）左对齐 | Cloudscape + Polaris + GOV.UK | 五视图里的 revision/TTL/字节数属 quantitative |
| C11 | 分页优先，不与无限滚动混用 | Cloudscape | 与 Ant 的立场冲突（Ant 两者都提供）→ 这是选择点，不是强制 |
| C12 | 相对时间为主，绝对时间可查（`<time datetime>`） | Cloudscape timestamps | 陈旧度判断依赖此 |
| C13 | 中文排序默认拼音（zh）/ 笔画（zh-Hant） | CLDR collation | 不要自己实现排序 |
| C14 | 数值/日期/列表/复数一律走 `Intl`，不手拼 | ECMA-402 / CLDR | 直接回应 design-gaps D2 |
| C15 | 中英混排不加全角 ASCII；ID 用等宽/比例西文字面 | clreq §4.1 | 与现有 JetBrains Mono 方向一致 |
| C16 | 多个自动更新组件用**单一全局**暂停/频率控件 | WCAG 2.2.2 Understanding（**非规范性 Note**） | 每组件独立控件合规但"won't result in a good user experience" |
| C17 | 实时/状态类内容恢复时**跳到当前**，不回放旧值 | WCAG 2.2.2 Understanding | 否则"would present misleading information" |
| C18 | 空单元格用连字符 `-` 而非留空 | Cloudscape empty states | 留空会被读成"无此列"或"渲染失败" |
| C19 | skeleton 只用于数据/容器类组件，不用于 modal/toast/menu | Carbon loading pattern（"Never"） | 模态与浮层用 skeleton 会制造错误的空间预期 |
| C20 | 中文正文不加 letter-spacing（solid setting 是默认） | clreq §6.3.1 | 只有标题/图表题注这类短串才可拉开 |
| C21 | 中文强调用字重/着重号，不用 italic | clreq §5.3.1 + CSS Fonts 4 | 合成斜体是 fallback 品质，且中文无 italic 传统 |
| C22 | 中文正文行高 1.5×–2.0× 字号（line gap 50%–100%） | clreq §7.1.1.5（**W3C Group Note Draft，非规范**） | visual-spec.md 的 13/1.45、12/1.4 低于该区间；clreq 自述这是 Note，不构成一致性要求 |

### 9.3 可以取舍 / 无共识（选择点，不是对错）

| 议题 | 分歧 | Loimi 需要考虑的 |
| --- | --- | --- |
| **分页 vs 虚拟滚动 vs 无限滚动** | Cloudscape 主张分页并禁止混用；Ant 两者都一等支持；Carbon 分页 + load more | 虚拟滚动会强制引入 ARIA 行索引义务（M12）与焦点管理成本 |
| **错误算不算空态** | Carbon 把 error management 纳入空态；Cloudscape 明文禁止 | Loimi 的"加载失败"建议独立于空态（Cloudscape 立场更贴近运维） |
| **确认用 modal 还是 popover** | Cloudscape 禁止 popover；Ant 提供 `Popconfirm` | 高后果操作（断网/自锁）应走 modal |
| **`unknown` 用什么视觉通道** | PatternFly 独立档 / Carbon purple / Cloudscape gray 兜底 | 三条都不能直接照搬，需自定义；但"独立类别 + 文字"这层是共识。**Loimi 的裁定见 `design-framework.md` S-1.19**：形状承载不可判定、颜色只承载处置类型——这是把三条先例的**共性**（独立类别 + 文字）与**差异**（用哪种颜色）分开处理的结果，**不采纳任何一条的具体色值** |
| **默认行高** | Carbon 40 / Material2 52 / Loimi 44 | 无标准；两条硬约束是"表头与行同高"和"密度可选" |
| **页面最大高度** | **无业界标准**（NN/g 只给注意力衰减数据） | Loimi 的 ≤1200px 是项目阈值，不是引用标准 |

### 9.4 Loimi 独有、业界无先例的部分（需要自定义标准）

1. **"已发布计划但 owner 声明不可观察"**——`applied` 有值、`actual` 为 unknown，且二者都不是错误。K8s 的 `Programmed=Unknown` 最接近，但那是"还没拿到信息"，不是"声明该资源不可观察"这种**有意为之的终态**。spec-inventory 提到的这种形态在任何参考系统里都没有直接对应，需要 Loimi 自己定义状态词与视觉层级。
2. **五视图并列 vs 收敛**——业界没有"同一对象同时暴露 5 个时间/来源不同的状态"的成熟 UI。K8s 是 spec/status 两栏 + conditions 列表；Cisco/Junos 是两态。五个视图的层级关系（哪些同行、哪些进详情）必须自定义。
3. **双域（任务域 vs 模型域）且 B ⊇ A**——业界最近的是 IAM Visual/JSON（同一对象的两种表示）与 Cloudscape View-as（同一集合的两种排版），都不是"两套 IA + 两套写路径可见性"。**没有可引用的先例**，只能借用 §4.2 的"切换器层级低于 tabs"这一条形式原则。
4. **"祖先禁用压制子项"的第五态**——既不是 disabled 也不是 enabled。Carbon 的三分 disabled（default/read-only/hidden）都不覆盖"意图已保存但因祖先未激活"。
5. **格式化契约里 `Intl` 覆盖不到的部分**——字节单位（MB vs MiB）、MAC 分隔符、端口范围符号。CLDR 不管这些，必须由 Loimi 定义。
6. **自锁防护的 UI 形态**——"停用最后一个可写入口"必须被拒绝，且拒绝时要给出替代路径。RFC 2863 与 Junos commit confirmed 都只处理"暂时失去访问"，不处理"主动关掉自己的管理面"。Junos 的 `commit confirmed` 是最接近的保护机制（超时自动回滚），可作为 Loimi 该功能的**机制**参考，但其 UI 表达无先例。

### 9.5 对现有 Loimi UI 文档的直接反馈

对照 `docs/ui/visual-spec.md` 与 `docs/ui/design-gaps.md` 的现状：

| 现有判断 | 标准侧裁决 |
| --- | --- |
| visual-spec.md §0 "相邻层级亮度差 ≥ 8" | 这是**项目自定**的可测量规则，不是业界标准；但它解决的问题（暗部层级糊在一起）真实存在。保留，但不要声称是标准。 |
| visual-spec.md "状态色只标异常、正常态无点无色" | **与 Carbon/NN/g 的方向一致**（避免西瓜效应），但会与 WCAG 1.4.1 冲突的场合需检查：若"无色"表示正常，则"无点"必须不是唯一区分手段——文字层必须仍可读。 |
| visual-spec.md "12px 绝对下限" | clreq 给出的可接受下限约 7.875pt（≈10.5px），故 12px 高于该下限，方向正确（clreq 为 Group Note，此对照仅供参考）。 |
| visual-spec.md 13/1.45、12/1.4 行高 | **低于 clreq 的 1.5×–2.0× 区间**（C22）；clreq 为 Group Note Draft，故这是可引用的可读性风险，不是合规缺陷。 |
| visual-spec.md §9 自报 text-tertiary 4.24:1 | **确认违规**（M3：正文需 4.5:1；且 1.4.11 要求状态相关非文本 3:1）。**已修**：改前景 `#8A93A0`（对 raised 4.52:1）；"降 raised"方案受该文 §0 亮度差 ≥8 约束而不可行。 |
| visual-spec.md "表格行高 44（密 36 / 双行 52）" | 落在业界区间内；36 需检查行内按钮是否满足 24×24（M7）。 |
| design-gaps.md D2 要求"可配置 locale 层" | **方向正确且必要**；CLDR/`Intl` 能覆盖其中大部分（分组、小数、日期、复数、列表、排序、相对时间），但字节单位与 MAC 需自定义（§7.1、§9.4）。 |
| design-gaps.md D3 "单页 ≤1200px" | 项目阈值，非标准。可引用的依据只有 NN/g 的注意力衰减数据（57% 首屏 / 81% 前三屏）。 |
| design-gaps.md D4 面包屑 0 处 | 面包屑在多层 IA 里确有收益；语义按 APG（M11）。 |
| design-gaps.md D5 双域未区分 | 无业界先例（§9.4 第 3 条），只能按形式原则设计。 |

---

## 参考文献

### 规范（强制层）
- WCAG 2.2 Recommendation — https://www.w3.org/TR/WCAG22/
- WCAG 2.2 Understanding 1.4.1 Use of Color — https://www.w3.org/WAI/WCAG22/Understanding/use-of-color.html
- WCAG 2.2 Understanding 1.4.11 Non-text Contrast — https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html
- WCAG 2.2 Understanding 1.4.12 Text Spacing — https://www.w3.org/WAI/WCAG22/Understanding/text-spacing.html
- WCAG 2.2 Understanding 2.2.2 Pause, Stop, Hide — https://www.w3.org/WAI/WCAG22/Understanding/pause-stop-hide.html
- WCAG 2.2 Understanding 2.5.8 Target Size (Minimum) — https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html
- WCAG 2.2 Understanding 4.1.3 Status Messages — https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html
- WCAG 2.2 What's New (9 条新增，4.1.1 移除) — https://www.w3.org/WAI/standards-guidelines/wcag/new-in-22/
- WCAG 2.2 Understanding 文档索引（WAI 托管，与 TR 正文分属不同路径）— https://www.w3.org/WAI/WCAG22/
- APG "Live regions" practice 页（**已 404**，本文据此改引 ARIA22）— https://www.w3.org/WAI/ARIA/apg/practices/live-regions/
- WAI-ARIA 1.2（`aria-sort`/`aria-current`/`aria-live`/`alert`/`status`）— https://www.w3.org/TR/wai-aria-1.2/
- APG Table — https://www.w3.org/WAI/ARIA/apg/patterns/table/
- APG Grid — https://www.w3.org/WAI/ARIA/apg/patterns/grid/
- APG Grid and Table Properties（aria-rowcount/aria-sort 多列限制）— https://www.w3.org/WAI/ARIA/apg/practices/grid-and-table-properties/
- APG Dialog (Modal) — https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/
- APG Alert Dialog — https://www.w3.org/WAI/ARIA/apg/patterns/alertdialog/
- APG Alert — https://www.w3.org/WAI/ARIA/apg/patterns/alert/
- APG Tabs — https://www.w3.org/WAI/ARIA/apg/patterns/tabs/
- APG Breadcrumb — https://www.w3.org/WAI/ARIA/apg/patterns/breadcrumb/
- APG Combobox — https://www.w3.org/WAI/ARIA/apg/patterns/combobox/
- APG Listbox — https://www.w3.org/WAI/ARIA/apg/patterns/listbox/
- WCAG 技术 ARIA22（status role）— https://www.w3.org/WAI/WCAG22/Techniques/aria/ARIA22
- WCAG 技术 ARIA19（role=alert 标识错误）— https://www.w3.org/WAI/WCAG22/Techniques/aria/ARIA19
- WAI 表单通知教程（polite vs assertive 的用法）— https://www.w3.org/WAI/tutorials/forms/notifications/
- RFC 2863 Interfaces Group MIB（admin/oper 双状态）— https://www.rfc-editor.org/rfc/rfc2863.txt
- RFC 3339 Date and Time on the Internet — https://www.rfc-editor.org/rfc/rfc3339
- RFC 9557 (RFC 3339 扩展) — https://www.rfc-editor.org/rfc/rfc9557
- Kubernetes API Conventions（Typical status properties）— https://raw.githubusercontent.com/kubernetes/community/master/contributors/devel/sig-architecture/api-conventions.md
- Gateway API GEP-1364 Status and Conditions Update — https://gateway-api.sigs.k8s.io/geps/gep-1364/
- W3C clreq（中文排版需求）— https://www.w3.org/TR/clreq/
- W3C jlreq（日文排版需求）— https://www.w3.org/TR/jlreq/
- W3C Working with Time and Timezones — https://www.w3.org/TR/timezone/
- CSS Fonts 4（synthetic oblique 是 fallback）— https://drafts.csswg.org/css-fonts-4/#font-synthesis-style
- Unicode UTS #35 Part 1 (Core) — https://www.unicode.org/reports/tr35/
- Unicode UTS #35 Part 3 (Numbers) — https://www.unicode.org/reports/tr35/tr35-numbers.html
- Unicode UTS #35 Part 4 (Dates) — https://www.unicode.org/reports/tr35/tr35-dates.html
- Unicode UTS #35 Part 5 (Collation，zh=pinyin / zh-Hant=stroke) — https://www.unicode.org/reports/tr35/tr35-collation.html
- Unicode UTS #35 Part 2 (General，单位/plural) — https://www.unicode.org/reports/tr35/tr35-general.html
- CLDR 项目主页 — https://cldr.unicode.org/
- ECMA-402 — https://tc39.es/ecma402/

### 设计系统（惯例层）
- Carbon 数据表 — https://carbondesignsystem.com/components/data-table/usage/
- Carbon 颜色/角色 — https://carbondesignsystem.com/building-blocks/foundations/color#roles
- Carbon 状态指示器模式 — https://carbondesignsystem.com/building-blocks/core/patterns/status-indicators
- Carbon disabled states — https://carbondesignsystem.com/patterns/disabled-states/
- Carbon 空态 — https://carbondesignsystem.com/patterns/empty-states-pattern/
- Carbon loading — https://carbondesignsystem.com/patterns/loading/
- Carbon button（danger，禁 icon-only）— https://carbondesignsystem.com/components/button/usage/
- Carbon modal（transactional danger modal）— https://carbondesignsystem.com/components/modal/guidelines/
- Carbon tabs — https://carbondesignsystem.com/components/tabs/guidelines
- Carbon content switcher — https://carbondesignsystem.com/components/content-switcher/guidelines
- Carbon notification — https://carbondesignsystem.com/components/notification/usage/
- (v10 遗留尺寸) — https://v10.carbondesignsystem.com/components/data-table/style/
- Material 2 data tables（52dp/56dp）— https://m2.material.io/components/data-tables
- Material 1 data tables（48dp）— https://m1.material.io/components/data-tables.html
- Material Web color tokens（无 success/warning）— https://raw.githubusercontent.com/material-components/material-web/main/docs/theming/color.md
- Material 3 color roles — https://m3.material.io/styles/color/roles （**正文不可取证**，仅角色组名可用）
- Ant Design Table（含 virtual/pagination/size/padding token）— https://ant.design/components/table
- Ant Design Badge（status 五值）— https://ant.design/components/badge
- Ant Design 色彩（functional color）— https://ant.design/docs/spec/colors
- Ant Design Empty — https://ant.design/components/empty
- Ant Design Modal（confirm + okButtonProps）— https://ant.design/components/modal
- Ant Design Popconfirm — https://ant.design/components/popconfirm
- Cloudscape 表格 — https://cloudscape.design/components/table/index.html.md
- Cloudscape Collection preferences（View as）— https://cloudscape.design/components/collection-preferences/index.html.md
- Cloudscape Status indicator — https://cloudscape.design/components/status-indicator/index.html.md
- Cloudscape 内容密度（基础）— https://cloudscape.design/foundation/visual-foundation/content-density/index.html.md
- Cloudscape 密度设置模式 — https://cloudscape.design/patterns/general/density-settings/index.html.md
- Cloudscape 空态 — https://cloudscape.design/patterns/general/empty-states/index.html.md
- Cloudscape 加载与刷新 — https://cloudscape.design/patterns/general/loading-and-refreshing/index.html.md
- Cloudscape 时间戳 — https://cloudscape.design/patterns/general/timestamps/index.html.md
- Cloudscape 表格视图模式 — https://cloudscape.design/patterns/resource-management/view/table-view/index.html.md
- Cloudscape 侧导航 — https://cloudscape.design/patterns/general/service-navigation/side-navigation/index.html.md
- Cloudscape 删除模式（三档）— https://cloudscape.design/patterns/resource-management/delete/index.html.md
- Cloudscape simple confirmation — https://cloudscape.design/patterns/resource-management/delete/delete-with-simple-confirmation/index.html.md
- Cloudscape additional confirmation — https://cloudscape.design/patterns/resource-management/delete/delete-with-additional-confirmation/index.html.md
- Cloudscape Modal — https://cloudscape.design/components/modal/index.html.md
- Primer Button（danger）— https://primer.style/components/button/
- Primer DataTable — https://primer.style/product/components/data-table/
- Primer Label — https://primer.style/product/components/label/
- Primer State label — https://primer.style/product/components/state-label/
- Polaris Table（format: currency/numeric）— https://shopify.dev/docs/api/app-home/latest/web-components/layout-and-structure/table
- Polaris Badge（tone 六档）— https://shopify.dev/docs/api/app-home/latest/web-components/feedback-and-status-indicators/badge
- Polaris Button（critical tone）— https://shopify.dev/docs/api/app-home/latest/web-components/actions/button
- Polaris Empty state — https://shopify.dev/docs/api/app-home/latest/web-components/feedback-and-status-indicators/empty-state
- PatternFly Status and severity（含 Undefined）— https://www.patternfly.org/patterns/status-and-severity/
- PatternFly Button — https://www.patternfly.org/components/button/design-guidelines/
- PatternFly Table — https://www.patternfly.org/components/table/design-guidelines
- Fluent 2 MessageBar — https://fluent2.microsoft.design/components/web/react/core/messagebar/usage
- Fluent 2 Dialog — https://fluent2.microsoft.design/components/web/react/core/dialog/usage
- Fluent 2 Badge — https://fluent2.microsoft.design/components/web/react/core/badge/usage
- GOV.UK 色彩（含 1.4.3 引用）— https://design-system.service.gov.uk/styles/colour/
- GOV.UK Tag（不得纯色编码）— https://design-system.service.gov.uk/components/tag/
- GOV.UK Table（数字右对齐）— https://design-system.service.gov.uk/components/table/
- USWDS Table（数字右对齐 + 等宽字体）— https://designsystem.digital.gov/components/table/

### 产品先例
- AWS S3 2017-02-28 事后报告（SHD 无法更新）— https://aws.amazon.com/message/41926/
- AWS S3 事故媒体旁证（图标该红却显示绿）— https://www.lightreading.com/it-infrastructure/aws-s3-goes-down-internet-snow-day-declared
- 微软 "There's No Room For Watermelons"（西瓜效应）— https://learn.microsoft.com/en-us/archive/blogs/anitag/theres-no-room-for-watermelons
- Nagios Plugin API（UNKNOWN = 返回码 3）— https://assets.nagios.com/downloads/nagioscore/docs/nagioscore/4/en/pluginapi.html
- AWS CloudWatch 告警状态 — https://docs.aws.amazon.com/AmazonCloudWatch/latest/monitoring/alarm-evaluation.html
- Prometheus 查询基础（staleness，5m lookback）— https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md
- Grafana 告警 NoData vs Error — https://grafana.com/docs/grafana/latest/alerting/fundamentals/alert-rule-evaluation/nodata-and-error-states/
- Grafana 仪表板刷新 — https://grafana.com/docs/grafana/latest/visualizations/dashboards/use-dashboards/
- Grafana 标准选项（No value = hyphen）— https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/configure-standard-options/
- Grafana 实时（Live）— https://grafana.com/docs/grafana/latest/setup-grafana/set-up-grafana-live/
- Grafana 排障（重渲染与 tooltip）— https://grafana.com/docs/grafana/latest/visualizations/dashboards/troubleshoot-dashboards/
- Grafana Panel inspector — https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/panel-inspector/
- Kubernetes spec/status — https://kubernetes.io/docs/concepts/overview/working-with-objects/
- Kubernetes Feature Gates（Alpha/Beta/Stable/Deprecated）— https://kubernetes.io/docs/reference/command-line-tools-reference/feature-gates/
- kubectl apply（--dry-run 语义）— https://kubernetes.io/docs/reference/kubectl/generated/kubectl_apply/
- kubectl diff — https://kubernetes.io/docs/reference/kubectl/generated/kubectl_diff/
- kubectl rollout undo — https://kubernetes.io/docs/reference/kubectl/generated/kubectl_rollout/kubectl_rollout_undo/
- Kubernetes 声明式配置（server-side dry-run 权限）— https://kubernetes.io/docs/tasks/manage-kubernetes-objects/declarative-config/
- Terraform plan（speculative plan / -out=FILE / replace）— https://developer.hashicorp.com/terraform/cli/commands/plan
- Ansible check mode（"just a simulation"；不支持的模块什么都不报）— https://docs.ansible.com/ansible/latest/playbook_guide/playbooks_checkmode.html
- CloudFormation change sets（影响预览 + 诚实边界）— https://docs.aws.amazon.com/AWSCloudFormation/latest/UserGuide/using-cfn-updating-stacks-changesets.html
- GitHub 删除仓库（type-to-confirm）— https://docs.github.com/en/repositories/creating-and-managing-repositories/deleting-a-repository
- AWS IAM 删除角色（type-to-confirm）— https://docs.aws.amazon.com/IAM/latest/UserGuide/id_roles_manage_delete.html
- AWS S3 删除桶（type-to-confirm）— https://docs.aws.amazon.com/AmazonS3/latest/userguide/delete-bucket.html
- AWS IAM 控制台策略编辑 Visual/JSON 双视图 — https://docs.aws.amazon.com/IAM/latest/UserGuide/access_policies_create-console.html
- Cisco running vs startup config — https://www.cisco.com/c/en/us/td/docs/IIOT/switches/ie35xx/sw-config-guide/17-18/b_ie3500_1718-cg/managing_configuration_files.html
- Junos commit（commit check / commit confirmed / rollback 世代）— https://www.juniper.net/documentation/us/en/software/junos/cli-reference/topics/ref/command/commit.html
- Junos XML Protocol（confirmed commit 目的）— https://www.juniper.net/documentation/us/en/software/junos/junos-xml-protocol/junos-xml-protocol.pdf
- MikroTik RouterOS 配置管理（safe mode / undo / history 100 条）— https://manual.mikrotik.com/docs/getting-started/configuration-management
- MikroTik 配置管理（PDF 版）— https://help.mikrotik.com/docs/download/export/pdfexport-20220811-110822-1834-3013/ROS-ConfigurationManagement-110822-1834-3014.pdf

### 可用性研究与本地化
- NN/g Data Tables: Four Major User Tasks — https://www.nngroup.com/articles/data-tables/
- NN/g Confirmation Dialogs — https://www.nngroup.com/articles/confirmation-dialog/
- NN/g 10 Usability Heuristics — https://www.nngroup.com/articles/ten-usability-heuristics/
- NN/g Response Times: The 3 Important Limits — https://www.nngroup.com/articles/response-times-3-important-limits/
- NN/g Scrolling and Attention（57% / 74% / 81%）— https://www.nngroup.com/articles/scrolling-and-attention/
- NN/g Breadcrumbs — https://www.nngroup.com/articles/breadcrumbs/
- NN/g Breadth vs Depth（deep hierarchies harder）— https://www.nngroup.com/articles/flat-vs-deep-hierarchy/
- NN/g 3-Click Rule — https://www.nngroup.com/articles/3-click-rule/
- NN/g Hamburger Menus（discoverability cut in half）— https://www.nngroup.com/articles/hamburger-menus/
- NN/g Skeleton Screens — https://www.nngroup.com/articles/skeleton-screens/
- NN/g Why Disabled Buttons Hurt UX — https://www.nngroup.com/videos/why-disabled-buttons-hurt-ux-and-how-to-fix-them/
- NN/g Mobile Tables — https://www.nngroup.com/articles/mobile-tables/
- MDN Live Regions — https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Guides/Live_regions
- MDN Intl.NumberFormat — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/NumberFormat
- MDN Intl.NumberFormat constructor options — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/NumberFormat/NumberFormat
- MDN Intl.DateTimeFormat — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/DateTimeFormat
- MDN Intl.DateTimeFormat constructor options — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/DateTimeFormat/DateTimeFormat
- MDN Intl.RelativeTimeFormat — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/RelativeTimeFormat
- MDN Intl.PluralRules — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/PluralRules
- MDN Intl.ListFormat — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/ListFormat/ListFormat
- MDN Intl.Collator — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/Collator/Collator
- MDN Intl.Locale.getWeekInfo — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/Locale/getWeekInfo
- MDN Date（epoch 语义）— https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Date
- W3C i18n: Text size in translation（膨胀率）— https://www.w3.org/International/articles/article-text-size
- W3C i18n: 本地化 vs 国际化 — https://www.w3.org/International/questions/qa-i18n
- W3C i18n authoring techniques — https://www.w3.org/International/techniques/authoring-html
- Colour Blind Awareness（1 in 12 men）— https://www.colourblindawareness.org/colour-blindness/
- NIH/NEI Color Blindness — https://www.nei.nih.gov/learn-about-eye-health/eye-conditions-and-diseases/color-blindness
- Google AIP-142（timestamp 命名与类型）— https://google.aip.dev/142
