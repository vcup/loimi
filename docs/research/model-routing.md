# 复审模型路由与经验

状态：**基于本会话真实复审记录的默认路由与历史研究记录。** 本文总结 TCX、map-in-map、
timer 与 v0.1.0 四组复审中可复用的分工，不把 findings 数量当作模型能力排名，也不把历史
四模型批准外推为以后每次都必须调用四个模型。

**当前政策（v0.2.0，task-131 起）：** 发布必需的独立复审只有
`deepseek-official/deepseek-flash`。同一 Flash 以**独立上下文 + 异构 prompt**分别承担
集成/证据、WebUI/无障碍、Rust/API/形式化三个视角（锚点 `v020-flash`、`v020-webui`、
`v020-rust`，见[v0.2.0 复审记录 §11](./v0.2.0-review-record.md#11-v020-三视角审查锚点)），
`config/review-manifest.json` 中唯一的 Flash 记录汇总三视角结论。MiniMax-M4、Step-5 与
V4 Pro 已从必需集降为**可选增派路由**：它们的分工经验仍有效、仍可按风险调用，但其缺席
或未批准不改变 Flash 门槛结论。下表与后续各节保留历史复审事实，用于说明"为什么按这些
视角分工"，不再作为必需模型清单。

## 1. 默认路由

### 1.1 实现与修复也按特长分工

| 工作类型 | 默认实现/修复角色 | 增派条件 | 目标 |
| --- | --- | --- | --- |
| WebUI、可视化、交互、无障碍 | **MiniMax-M4** | 涉及 wire 合同时由 Flash 复审 | 视觉与交互实现、浏览器验收、设计令牌 |
| Rust/Aya、DNS/API、状态机、失败路径 | **Step-5** | 复杂生命周期或跨层证据时由 Flash 主复审 | 类型、协议、错误合同、资源身份与失败关闭 |
| 集成、Makefile、证据链、审查门禁、文档 | **Flash** | 涉及真实多 VM 因果时按需 V4 Pro | 组合正确性、哈希/run-id、清理、候选绑定与文档一致性 |
| 多 VM、libvirt/KVM、内核因果 | **V4 Pro** | 仅在该类任务出现时调用 | 真实拓扑、标记归属、清理与证明范围 |

### 1.2 复审路由

| 场景 | 必需复审（视角） | 可选增派 | 目标 |
| --- | --- | --- | --- |
| 一般验证、API、文档与证据链 | **Flash · 集成/证据视角**（`v020-flash`） | 视风险增派 | 集成入口、失败关闭、候选与证据绑定、文档合同 |
| WebUI、视觉、交互、无障碍 | **Flash · WebUI/无障碍视角**（`v020-webui`） | 按需 MiniMax-M4 | Flash 检查 wire 合同、状态词、测试与证据；MiniMax 补视觉/交互/键盘/对比度 |
| 复杂 Rust/Aya、状态机、失败路径 | **Flash · Rust/API/形式化视角**（`v020-rust`） | 按需 Step-5 | 直接读 Rust/API/BTF/生命周期，核对身份、状态转换与失败关闭 |
| 多 VM 因果、清理、证据范围 | **Flash · 集成/证据视角**（`v020-flash`） | 按需 V4 Pro | 区分跨 VM 观测、标记归属、清理结果与未证明范围 |

v0.2.0 之前的历史路由把 WebUI 写成「Flash + MiniMax-M4」、把多 VM 写成「Flash + 按需 V4 Pro」；
task-131 后这些组合降为可选增派，必需面统一由 Flash 三视角覆盖。历史复审记录（含各模型
原始 findings 数量）保留不改写。

执行规则：

1. **Flash 是二复审主审，不固定全模型。** 每次至少有一份独立只读复审；不需要为了
   对称而自动调用四个模型。
2. **WebUI 不得只由 MiniMax 复审。** MiniMax 负责用户可见面，Flash 仍须核对 API、
   状态词、测试和证据；视觉通过不等于 wire 合同或运行证据通过。
3. **Step-5 与 V4 Pro 按风险增派。** 复杂 Rust/API 的状态转换、身份归属、失败清理
   需要 Step-5；多 VM 标记因果、receipt 身份、清理和证明范围需要 V4 Pro。风险不存在
   时可以不增派。
4. **实现者不得自签。** 增派模型也必须使用独立上下文，绑定同一候选源码、diff、
   run-id、对象哈希与证据路径；不得读取其他审查者结论后冒充独立发现。
5. **历史合同优先于默认路由。** 既有发布记录或 manifest 若明文要求四模型，须由该
   合同任务显式修订；本页不静默撤销已签署的批准门槛。v0.2.0 的该修订由 task-131 完成
   （`config/verification.json` 的 `required_review_models` 收敛为仅 Flash），v0.1.0 的
   历史三模型批准记录按原样保留，不回写、不追溯撤销。
6. **三视角不等于三次同质复跑。** 每个视角须使用独立会话上下文与异构 prompt，互不读取
   对方结论，并各自留下具名结论；一个会话串行覆盖三个视角不满足要求。

## 2. 联网资料校正

本轮联网调研见 [模型特长与证据边界](./model-capabilities-research.md)。它只用于路由，不把厂商
benchmark 当作本项目验收证据：

- **别名必须记录。** `deepseek-flash` 当前可能路由到 V4.1-Flash-1017，`deepseek-v4-pro`
  的发布说明与定价页存在版本矛盾；复审记录只写别名不足以复现，必须同时记录会话候选与证据。
- **Step 5 适合工程实现。** 官方发布材料强调代码正确性、改动精简、符合既有架构与规范，
  与本会话观察到的 Rust/API、状态机和失败路径强项一致。
- **MiniMax M4 适合长程 Agent 与视觉/前端。** 官方与 Arena 材料强调多模态、长上下文和
  软件工程；但 Agent 榜单中的 shell 可靠性并不等同于本项目 cleaner/receipt 安全，不能因此
  省略身份与清理复审。
- **Flash 仍是默认主审。** 其官方定位是高效 Agent 与代码任务，适合跨文件集成、工具复跑、
  证据重算和文档合同检查；本会话的候选绑定、证据漂移与 cleaner 发现支持这一路由。
- **V4 Pro 按需而非默认。** 第三方同尺数据与官方说明都提示不能把型号名当作稳定能力排序；
  本项目只在多 VM 因果、内核证据和范围边界需要时增派。

资料是一手模型卡、官方发布/API 文档与 Arena/LMArena 快照；不同版本、推理档位、价格和
榜单口径不可直接横比。实现与复审仍以当次候选的真实测试和证据为准。

## 3. 观察到的擅长面

### MiniMax-M4：WebUI 与边界清理

本会话中，MiniMax 对 WebUI 的视觉、交互、键盘可达、焦点、对比度、响应式与无障碍
检查形成了稳定增量；在验证复审中，它反复指出清理范围不足。map-in-map 初始
**blocker 0 / major 5 / minor 8**，其中 major 包括 clean 未覆盖 map 产物、manifest
漏绑构建输入、`verify-all` 缺 map 入口、失败报告 schema 不完整和 Rust 负向测试不足。
timer 初检为 **blocker 1 / major 4 / minor 7**，blocker 是 clean 不识别 timer
receipt/initramfs/build 目录，可能返回 passed 却残留资源。

**使用边界：** MiniMax 适合作为 WebUI 复审与清理边界审阅者，不单独承担 Rust 状态机
或跨层哈希正确性的最终把关。

### Step-5：Rust/API、状态机与失败路径

Step-5 的强项是把行为断言追到身份、类型、布局和生命周期，而不是接受“测试全绿”。
map-in-map 初始 **blocker 0 / major 3 / minor 2**，三项 major 分别指出：inner map ID
不能由全系统 `loaded_maps()` 差集证明归属；detach 成功前就写 `detached=true` 会制造
虚假状态；manifest 漏绑 crate 与 init 源码。timer 复审又指出 ticks 类型/尺寸、callback
参数与 map value BTF 布局未被证明，以及无 traffic 时 failure cleanup 只 sleep、不能
证明 stop 已发生。这些都是复杂 Rust/API 复审应保留的检查视角。

**使用边界：** Step-5 不应被当作 WebUI 视觉/无障碍主审，也不能因自身实现或复跑命令
通过而自签最终批准。

### Flash：集成、证据、文档与候选绑定

Flash 最适合检查“各层各自正确，但组合后不成立”的问题。map-in-map 初始
**blocker 0 / major 3 / minor 5**，指出聚合入口缺 map、clean 缺覆盖，以及 object
SHA-256 未跨 manifest、receipt、lifecycle 与 CLI 绑定。timer 初检为
**blocker 1 / major 4 / minor 6**，除 cleaner blocker 外，还指出镜像内 object 未直接
回显哈希、init 标记与退出码语义不一致、失败报告只取首条等证据链问题。

Flash 同时能发现文档合同与候选绑定问题：通用验证第一轮 **3 blocker / 4 major**，
包括 VM 失败误归 unavailable、内部绝对链接被静默跳过、形式化差分可被禁用；timer
最终批准仍保留 4 项非阻断 minor。它能复跑 cleaner、重算哈希并检查失败时是否保留证据，
因此适合担任默认主审。

**使用边界：** Flash 也可能漏掉 cleaner 身份扫描或深层 BTF/Rust 状态问题；主审不等于
全知，复杂路径仍应按需增派 Step-5 或 V4 Pro。

### V4 Pro：真实 VM 因果与证据范围

V4 Pro 的价值在于核对“观察到了什么”与“能够证明什么”。map-in-map 初始
**blocker 0 / major 0 / minor 3**，三条 minor 涉及研究/交付 verifier 指令数差异、
`loaded_maps()` 差集的单租户串行前提，以及 initramfs 固定 work 目录不支持并发构建。
timer 直接终审为 **blocker 0 / major 0 / minor 5**，重点覆盖周期容差、callback/BTF
布局、真实 KVM re-arm 与 failure cleanup、测试冗余和文档差异。

v0.1.0 三 VM 记录进一步说明证据范围必须逐层限定：13 个标记全 True 只证明该合成
拓扑的最小闭环；`LOIMI_VM_RESULT=0` 仅是 client 角色退出码，不是三 guest 的统一结果；
`API_STATUS` 只检查组件存在与元数据，不单独证明 gateway/network/dns 的具体 L1 值。
这类因果归属与反证边界适合交给 V4 Pro 复核。

**使用边界：** V4 Pro 的批准只绑定其审查候选；发现数量少不代表其他维度无需复审，
尤其不能替代 WebUI 无障碍或 Rust 失败路径检查。

## 4. Findings 数量怎么读

下表只摘录复审记录中明确保存的数量；不补造缺失数字。

| 复审 | MiniMax-M4 | Step-5 | Flash | V4 Pro |
| --- | --- | --- | --- | --- |
| 通用验证第一轮 | 0 blocker / 6 major | 2 blocker / 3 major | 3 blocker / 4 major | 1 blocker / 2 major |
| TCX 探针 | 记录最终 0 blocker / 0 major，未保留初始分级数量 | 同左 | 同左 | 同左 |
| map-in-map 初始 | 0 / 5 / 8 | 0 / 3 / 2 | 0 / 3 / 5 | 0 / 0 / 3 |
| timer 初始 | 1 / 4 / 7 | 0 / 2 / 2 | 1 / 4 / 6 | 0 / 0 / 5 |
| v0.1.0 首轮 | 1 / 8 / 14 | 0 / 4 / 3 | 4 / 7 / 6 | 0 / 2 / 5 |

格式为 **blocker / major / minor**。数量受候选质量、审查深度、重复项合并方式和文档
保存口径影响，不能直接排名。代表问题比数量更重要：身份归属、状态提前写成成功、
清理误报、哈希跨层断裂、镜像对象未回显、client-only 标记被误作全 VM 结果，均能改变
批准结论。

## 5. 历史依据与适用范围

- [通用验证独立复审记录](./verification-review-record.md)：四轮复审、失败分类、清理、
  结构化签署、形式化差分与文档链接问题。
- [TCX 探针独立复审记录](./r2-aya-probe-review-record.md)：流量因果、detach 语义、构建
  回归、证据绑定与失败关闭。
- [map-in-map 独立复审记录](./r2-map-in-map-review-record.md)：各模型初始 findings、
  inner map 身份、detach 状态、manifest 绑定与最终候选批准。
- [timer 独立复审记录](./r2-bpf-timer-review-record.md)：cleaner、周期容差、callback/BTF、
  failure cleanup、跨层哈希与最终候选批准。
- [v0.1.0 多 VM 场景](./v0.1.0-multi-vm.md)：三 VM 实测、client-only 退出码、L1/L2
  状态语义与未证明范围。
- [模型特长联网调研](./model-capabilities-research.md)：官方模型卡、发布/API 文档与
  Arena/LMArena 快照，以及版本别名和不可比性说明。

这些记录是经验来源，不是新的验收合同。任何批准仍须绑定当次候选和真实证据；本页不
授予发布批准，也不把 primitive 探针通过外推为完整产品、跨内核 CO-RE、并发安全或 R2
完成。
