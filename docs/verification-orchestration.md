# 验证编排与组织策略

状态：工程验证与 **v0.3.0** 生产切片合同。本文规定通用基座、生产后端、Leptos WebUI、三 VM 场景与 R2 探针的入口、证据及维护规则；**v0.3.0 在 v0.2.0 写入切片上交付首个 LAN 网络服务切片（DHCPv4 最小客户端接入、UDP+TCP 透明 DNS 转发、IPv4 forwarding 与专属 nftables 表所有权），但它不是 dnsmasq 替代、不是完整 Loimi 产品，也不把任一子层通过记作产品验收通过。** 范围、证据与限制见[v0.3.0 发布记录](product/v0.3.0-release-record.md)；阶段依赖和完成判据仍以[路线图](../ROADMAP.md)、[已确认要求](requirements.md)与[分阶段验收合同](acceptance.md)为准。

机器可读策略见 [`config/verification.json`](../config/verification.json)。[`tools/verify.py`](../tools/verify.py) 消费该配置执行检查并生成报告；本文与配置冲突时，先修复策略或实现，不得由执行者临时选择更弱的规则。

## 1. 固定角色与模型映射

角色按职责分配，不以“同一模型”冒充独立复核。模型/provider 映射固定如下，不得因可用性、成本或个人偏好静默替换。

| 角色 | 固定 provider/model | 职责与边界 |
| --- | --- | --- |
| 前端与交互设计 | `workbuddy/minimax-m4` | 设计 `make help`、CLI 与一键入口的可发现性和错误体验；v0.3.0 另交付 Leptos CSR `/lan` 只读视图（plan 投影、NAT/DHCP/DNS 计数、租约与 `opened` 证据、start/stop 动词与 `需恢复`/未知态边界） |
| 功能实现 | `workbuddy/step-5` | 实现 Makefile、验证工具、薄包装与测试，并承担 Step-5 文档实现；不得自签最终验收 |
| 独立冗余审查 | 必需：`deepseek-official/deepseek-flash`；可选增派：`workbuddy/minimax-m4`、`workbuddy/step-5`、`deepseek-official/deepseek-v4-pro` | v0.3.0 必需集只有 Flash：同一 Flash 以**独立上下文 + 异构 prompt**分别承担集成/证据、WebUI/无障碍、Rust/API/形式化三个视角，不再要求 MiniMax 或 Step-5 才能签署；其余路由按风险增派，不固定全模型 |
| 专职测试 | 本轮由 Lead 指派的专职 libvirt 测试角色执行 | 独立检查真实 libvirt/KVM/QEMU 环境，执行 VM 实测、收集证据并清理；不得以 dry-run/preflight 代替真实 VM 通过 |

独立审查必须是新的、只读的审查上下文：阅读最终文件与 diff，执行适用检查，给出 blocker/major/minor、命令与结果、是否批准。实现者不得签署自己的工作：其实现必须由不同于实现会话的上下文复核；任何审查者都不得修改被审查文件。

同一模型不等于同一视角。v0.3.0 的必需复审只有 `deepseek-official/deepseek-flash`，因此 Flash 必须按下列三视角分派，**每个视角各自使用独立会话上下文与异构 prompt**，互不读取对方结论，并各自留下具名报告与批准状态：集成/证据视角（配置与门禁、候选 receipt 绑定、哈希与 run-id、清理与证明范围）、WebUI/无障碍视角（字段呈现、键盘与焦点、aria/IDREF、响应式、browser 证据锚点）、Rust/API/形式化视角（状态机、错误合同、持久化与回滚、形式化动作词表与差分）。三视角的并集才是原先多模型分工的替代，不能由一个会话串行覆盖后自称满足三视角；任一视角未返回或未批准时不得签署。视角划分本身可随候选风险调整，但调整必须在当次复审记录中具名，且不得减少独立上下文数量。

审查还有机器门槛：`config/verification.json` 的 `required_review_models` 必须是 `models.independent_review` 已知路由的非空子集且不得重复；`review_policy` 必须声明 `manifest`、与 `required_review_models` 集合完全一致的 `required_models`，并设置 `require_approved: true`。v0.3.0 的必需子集只有 `deepseek-official/deepseek-flash`；`workbuddy/minimax-m4`、`workbuddy/step-5` 与 `deepseek-official/deepseek-v4-pro` 保留为已知可选路由，按风险增派，不是发布必需模型，其缺席、`rejected` 或 `blocked` 不改变 Flash 门槛的结论。增派必须显式修订配置与发布合同，不得由执行者临时把可选模型改称必需或伪造批准。[`config/review-manifest.json`](../config/review-manifest.json) 必须存在且 schema 有效。manifest 中**每个模型只能有一条记录**，重复模型（包括重复的必需模型）直接拒绝，不采用“最后一条生效”。因此 Flash 的三个视角共用同一条 Flash 记录，视角结论写入具名报告章节，`reviewer` 仍须是该记录的合法非占位值。每条记录必须有合法且非占位的 `reviewer`（空值及 `pending`/`todo`/`tbd`/`n/a`/`none`/`-` 均拒绝）、`approved`/`rejected`/`blocked` 状态、非负整数 `blockers` 与仓库内报告路径；报告若带 `#anchor`，该 anchor 必须真实存在。每个必需模型都要存在，且 `status` 必须为 `approved`、`blockers` 必须为 `0`、报告文件必须存在；非必需模型可以没有记录，已有记录也仍须通过 schema 与路径校验，但其未批准状态不替代必需模型门槛。历史审查与多轮意见保留在 [`docs/research/verification-review-record.md`](research/verification-review-record.md)，当前 manifest 只列每个模型的唯一有效结论。缺策略、缺/无效 manifest、重复/缺必需模型、必需模型非 `approved`、必需模型 `blockers > 0`、占位 reviewer、非法字段、anchor 缺失或报告路径越界/缺失都使聚合状态为 `blocked` 并非零退出。生产入口只接受仓库内固定的 `config/review-manifest.json`，不接受 review manifest 的 CLI/配置覆盖；`LOIMI_TEST_REVIEW_MANIFEST` 仅用于隔离测试，一旦出现在生产验证进程就强制阻止 `passed`。审查门槛在本地检查之后求值，因此本地 static/formal/build/vm 仍会执行并保留各自证据；审查未过不能把本地通过提升为整体通过。

生产 manifest 通过顶层 `candidate_receipt: "artifacts/review/candidate.json"` 绑定唯一发布候选，不在已提交 manifest 内写提交 SHA，避免提交引用自身。receipt 由 `make review-candidate` 在最终提交后生成，包含 `schema_version: 1`、完整 40 位 `commit`、代码补丁 `diff_sha256` 与 UTC `created_at`；它位于已 gitignore 的 `artifacts/`，不会污染 clean 工作树；生成器还通过 `git check-ignore` 确认 receipt 路径确实被忽略，否则拒绝生成。验证器在生产 manifest 模式下依次要求 Git HEAD 等于 receipt 的 `commit`、`git status --porcelain --untracked-files=all` 为空、`git show --no-ext-diff --no-textconv --format= --binary <commit> -- . ':(exclude)config/review-manifest.json' ':(exclude)docs/product/v0.1.0-release-record.md' ':(exclude)docs/research/v0.1.0-review-record.md'` 原始 stdout 的 SHA-256 等于 receipt 的 `diff_sha256`。这三个排除项是审查结论和发布证据文件；候选仍必须覆盖其余全部已提交文件。任一条件不满足、receipt 路径不符/缺失/字段非法、Git 不可用或命令失败，审查状态都为 `blocked` 并非零退出；不得以 dirty 树、旧提交或摘要不匹配的补丁冒充候选审查。审查证据同时记录 receipt 候选值与实际 HEAD、dirty、diff 摘要。测试专用 manifest 覆盖不要求候选绑定，但生产验证进程出现 `LOIMI_TEST_REVIEW_MANIFEST` 时仍强制阻止 `passed`。候选更新后必须重新取得独立审查；在最终批准前 manifest 保持 `blocked`/`rejected`，不得仅因本地检查通过而伪造 `approved`。最终顺序为当次必需模型批准 → 提交 approved manifest → `make review-candidate` → `make verify` → `make verify-all` → `make version-check` → 从该干净提交创建 annotated tag；候选、manifest 或证据更新后，相关检查与批准须对应当次内容重新取得。

### 1.1 `candidate_version` 与报告/锚点版本绑定

审查批准必须绑定到具体工程版本，不能跨版本复用。生产 manifest 的顶层 `candidate_version` 必须存在、为合法 semver 字符串，且等于 [`VERSION`](../VERSION) 的内容；`tools/verify.py` 在读取 receipt 之前先求值该合同，缺失、格式非法或与 `VERSION` 不符一律返回 `blocked`（具名原因 `candidate_version`）并非零退出，且不进入候选身份校验。因此 v0.2.0 不能复用任何为 `0.1.0` 取得的批准：当前 `config/review-manifest.json` 的 `candidate_version` 仍为 `0.1.0` 而 `VERSION` 是 `0.2.0`，生产审查因此按设计保持 `blocked`，直到对 v0.2.0 重新取得批准并更新 manifest。

同一版本绑定原则适用于证据锚点，报告与文档引用必须同时满足：

- **工程版本**：证据所属版本必须等于 `VERSION`（这里是 `0.3.0`）；跨版本复制的检查数、哈希或 run-id 都不构成该版本证据。
- **WebUI 浏览器证据**：稳定锚点是 `dist.sha256` + 具名 `checks` 数量 + Chrome/Selenium 版本三者同时匹配当前 `webui/dist` 与当次报告；`run_id` 每次重跑都会变，只用于标识当次运行，不得当作固定证据身份。`webui/artifacts/browser-report.json` 的 `dist.files` 必须与 `webui/dist` 逐文件哈希相等；dist 或 checks 数量变化后必须重新绑定全部四类锚点，旧绑定作废。
- **三 VM 证据**：`lifecycle-summary.json` 的 `run_id`、`source_revision`、`environment.artifacts`（kernel、三份 initramfs、gateway binary 的 sha256 与字节数）以及三份 initramfs manifest 的 sha256 必须与当次 invocation 的变量逐项相等；证据门按环境变量重算，任一不匹配即非零。
- **正式报告（`verify-report`）**：读取既有 evidence 时还要校验 `config_sha256` 与当前配置一致、`git_head` 与当前 HEAD 一致、`environment.git_dirty=false`，任一不符即具名非零，拒绝陈旧或 dirty 报告。

## 2. 四类必需检查

四类检查全部 `required: true`，顺序为 static → formal → build → vm。前一项非通过时不得把后续检查记为通过：编排器可以继续执行可安全运行的检查；若因必需项失败而停止，后续项明确记为 `not_run` 并保留原因，聚合仍非零。`not_run` 不是允许跳过。

| 类别 | 入口 | 能证明 | 不能证明 |
| --- | --- | --- | --- |
| 静态 static | `make verify-static` | 测试、策略/接口约束、Makefile 组织规则及配置一致性在源码层成立 | 程序在实际内核或真实 VM 中运行 |
| 形式化 formal | `make verify-formal` | 对具名、有限的状态模型穷举检查可达状态、转移、不变量和反例 | 未建模的分支、并发交错、真实协议或产品正确性 |
| 编译 build | `make verify-build` | 当前工具链可构建声明范围内的目标，锁定依赖与构建配置可复现 | 运行期行为、真实 libvirt、完整 Rust 产品或全部平台 |
| 真实 VM vm | `make verify-vm` | 在显式 libvirt URI/VM 名管理的真实客户机中执行入口并收集退出码、日志和环境 | 未测拓扑、生产部署、完整产品功能或未声明的支持平台 |

formal 层由三部分组成，均不得互相替代：签名优先级编排模型（穷举 `passed`、`failed`、`unavailable`、`skipped`、`blocked`、`not_run` 六种结果在四个域上的 **6⁴ = 1296** 个向量，见下文）、network-operation 状态机模型（**33 项**契约测试，含 task-121 的 apply 期竞态与 observe 失败模型）与 v0.3.0 LAN 模型（**六半**：`lease_book`、`lifecycle`、`dhcp_wire`、`dhcp_request`、**`config_gate`**、`forwarding_owner`；**159 项**契约测试与 **88 个** mutant、合计 **11,127,346** 状态×事件对、**133** 条打印不变式，见[LAN 设计](product/v0.3.0-lan-design.md)）。第四半是 DHCP **请求**状态机（RFC 2131 §4.2/§4.3.2、Table 3/4/5、RFC 6842 §3），其 Table 4 分类在 36 行事实域上被穷举；**第五半 `config_gate` 不是状态机**，只建模 `LanConfig::validate` 这一层（B6 的绝对 `lease_path` 门禁：身份只由拼写决定、`open(2)` 是拼写 + 工作目录、以及配置裁决），因为相对拼写在 `LanService` 之前就被拒——缺陷只可能表现为“门禁是否放行”；第六半 `forwarding_owner` 建模命名空间级转发记录（`lan.forwarding_state_path`）自身的认领/写入/释放协议。

**证据强度分两档，不得一律写成“独立 oracle + 独立执行器”。** `lease_book`、`lifecycle`、`dhcp_wire`、`dhcp_request`、`forwarding_owner` 的差分有效：oracle 与执行器是两份独立写出的代码，`mismatches` 是真实检查量。`config_gate` 不是：`config_oracle` 与 `config_step` 都调用同一组 `config_identity`/`config_file`/`config_verdict`，所以**共享原语里的偏差对差分结构性不可见**（测试审查 §3.2 的注入实测 `mismatches=0` 却 `status=passed`）。该半的真实检测力来自两条**独立声明表**（`IDENTITY_ORACLE`/`FILE_ORACLE`，不调用被测函数）加四条执行态不变式，外加 `ConfigGateTests` 的 5 条单测；`tests/lan_operation_formal_check.py` 的 `AnsweringTheTestReviewTests` 把审查的三次注入固化成**失败即红**的用例（身份随工作目录发散、`config_file` 忽略工作目录、门禁放行相对拼写），因此这一档的证据强度是可执行的，不是形容词。

形式化检查穷举 `passed`、`failed`、`unavailable`、`skipped`、`blocked`、`not_run` 六种结果在四个域上的 **6⁴ = 1296** 个向量。期望值来自独立描述规范优先级的 oracle：失败/禁止跳过优先，其次 blocked/not_run，再次 unavailable，最后才可能 passed；该 oracle 不得复用 runner 或 aggregator 的实现。每个向量同时跑真实 `run_checks`/`aggregate_checks` 的注入执行，并比较模型与真实结果。形式化报告必须写明状态空间、1296 个向量、转移、终止状态、独立 oracle、真实 runner 差分 mismatches、不变量和反例；**差分差值必须为 0，反例必须为空**，否则失败。`no_counterexample` 只对该模型与注入边界成立，不证明真实命令、协议或产品正确。VM 报告必须绑定实际 hypervisor/客户机、镜像或内核/initramfs、实际执行入口、退出码和清理结果。未建立连接、缺少 `/dev/kvm`、无权限、镜像不可用或命令不存在都不是通过。

`make verify-formal` 是唯一显式 formal 门禁入口，按固定顺序运行五条命令：v0.2.0 network-operation 模型（`--output` 写本轮产物）、`tests/network_operation_formal_check.py` 的**独立模型测试**、v0.3.0 LAN 模型（`--output` 写本轮产物）、`tests/lan_operation_formal_check.py` 的 **159 项**独立模型测试（88 个 mutant 全部被杀），最后才是 `tools/formal_check.py --config config/verification.json` 的签名优先级 oracle（`mk/formal.mk` 已同步这五条命令，且每个测试文件按文件名显式列出，避免 `test_*.py` 发现规则漏跑）。两个状态机模型各有独立 oracle 与差分，任一模型的差分 mismatches 非零或反例非空即整体失败；它们互不替代，也不得只跑其中一个。通用 `verify-static` 的 `test_*.py` 发现规则不得再次执行任何一组 formal 测试，也不得把 `verify-formal` 降为 static 的子步骤或仅凭测试通过替代完整模型与 oracle。

**产物复用已接线，且复用是绑定的。** 两个模型都把整矩阵答案写到 `artifacts/verification/$(VERIFY_RUN_ID)-{lan,network}-formal.json`，两个套件**读该产物**而不是各自重算：LAN 套件原先重走 11.12M 对（实测 ~55s），network 套件原先用 subprocess 重走整模型（实测 **216.1s**，当时 network 连 `--output` 都没有——测试审查 W2-a/W2-b）。复用不是信任：产物携带 `producer.source_sha256` 与 `schema_version`，套件只在摘要等于**当前正在运行的模型源**时才接受，否则拒绝并自行计算（所以裸跑 `python3 -m unittest ...` 仍然诚实）。产物路径带 `VERIFY_RUN_ID` 前缀：固定路径是一次跨运行碰撞，而不是缓存。`test_cli_reports_a_passing_exhaustive_matrix` 与 `test_cli_exhausts_state_event_matrix_without_counterexamples` 在 `VERIFY_RUN_ID` 存在时**强制** `origin == "artifact"`（修复前是 `assertIn(origin, ("artifact","computed"))`，两种都接受——于是"复用"既不可用也不报错）。被丢弃的证据层只有"CLI 真能启动整矩阵"这一层，由 `test_the_cli_artifact_is_bound_to_the_model_source_it_ran`（LAN）与 `test_the_emitter_writes_the_bytes_it_prints_and_stamps_its_source`/`test_the_output_flag_reaches_the_emitter`（network）的小用例覆盖；本文件明确登记为证据降级。

**`differential=False` 用有界小样本失败关闭，不再走整矩阵。** 禁用差分的正确答复是"拒绝"，而先前的两个形状都不对：库调用默认 `run_matrix=True`，为了举起一个旗子把 11.12M / 21.45M 对全走一遍（LAN 套件 54.4s、network 82.4s）；CLI 缺省则在矩阵之前短路，**一对都不访问**，于是"旗子在循环内被举起"没有任何见证。现在两条路径都走同一个有界样本：按声明顺序访问前 `DISABLED_SAMPLE_PAIRS = 64` 个（状态，事件）对并在循环内举旗，报告写 `matrix.walked=false`、`matrix.reason` 具名边界、`matrix.sampled_pairs=64`，套件逐半断言该数与"已声明对数 > 已访问对数"。`run_matrix=True` 保留整矩阵见证供套件显式付费。

**`make formal-audit` 是门禁外的全量等价证据目标。** 门禁的 mutant 检查是存在性的：每个 mutant 停在首个反例，因此它回答"这个缺陷会被抓到"，但**不**证明早停没有掩盖更晚的分歧；套件此前只用一个成本受限的沙集证明"早停与全走一致"，审查实测该沙集只覆盖注册表的 14%。`formal-audit` 把**全注册表**两种走法各走一遍（`--audit-equivalence`：首见证 vs 缝末端，逐 mutant 比对判定与首个反例）并对 network 的 26 个 mutant 各走完整缝（`--audit-mutants`），产物带 `producer.source_sha256` 与逐 mutant 判定摘要。它**不进 `verify-formal`**：LAN 全注册表两种走法实测 ~360s（门禁批处理 ~9s），塞进门禁会顶破 1800s 预算——用"更贵的证据"换"更慢的门禁"不是改进，而"只有 14% 的等价证据"正是审查反对的形状。

现有 [dnsmasq harness](../harness/dnsmasq/README.md) 是参考实现的合成报文/隔离 namespace 证据入口，可复用于后续差分；其 netns、合成报文与构建哈希**不等于**真实 libvirt VM，也不能证明 Loimi 实现。引用其结论时必须同时保留其环境、产物路径与“不能证明”边界。

## 3. Makefile 是一级代码

根 [Makefile](../Makefile) 与 [`mk/*.mk`](../mk/) 是一级代码，不是临时脚本或文档附件。维护规则：

1. **根入口、分域实现。** 根 Makefile 负责公共默认目标、帮助和按域 include；静态、形式化、构建、VM 配方分别放入领域片段。领域片段不得互相复制命令。
2. **可读、可维护。** 目标名表达用户意图，依赖显式声明，公共变量集中定义；`.PHONY` 覆盖非文件目标。复杂逻辑放在可测试的 Python 工具中，Makefile 负责编排，不在 shell 单行代码中隐藏业务规则。
3. **可发现。** `make help` 列出 `verify`、四个分项入口及其用途。环境变量默认值显式可见，允许覆盖但必须记录到证据；VM helper 始终收到显式 URI 与 VM 名。
4. **失败关闭。** 必需命令缺失、非零退出、超时、不可用或阻塞均使 `make verify` 非零；不得用 `-` 前缀、`|| true`、条件跳过或把失败改成 warning。
5. **安全清理。** `make verify-vm` 只负责参数装配并 `exec` Python lifecycle；[`tools/libvirt_vm.py`](../tools/libvirt_vm.py) 的 `lifecycle` 在同一进程中管理 preflight/up/run/collect/down、TERM/INT 信号处理和清理，不再依赖 shell EXIT trap。每次 `virsh` 子进程默认单次超时 30s（`VERIFY_VM_VIRSH_TIMEOUT`/`--virsh-timeout` 可显式覆盖）；串口/客户机结果等待采用内层 `VERIFY_TIMEOUT`（当前 **2400s**，经 `mk/vm.mk` 的 `--timeout-seconds` 交给 helper），配置中的 static 外层限制为 **900s**、formal 为 **1800s**，VM 外层限制为 **3000s**，不得为压低运行时间而缩短；外层到期必须终止进程组并进入清理。**内外层预算不得倒置**：外层 VM 限额必须覆盖内层等待 + 180s 清理宽限 + 180s SIGTERM→SIGKILL 升级宽限 + initramfs 构建余量，否则慢速客户机会表现为不具名的进程组击杀，而不是带证据的具名超时（N-1）。内层预算同样必须覆盖客户机依次执行的 static + formal + build 三阶段（宿主 `config/verification.json` 记录的 formal 单次 **713.6s**，客户机串口实测 29 项 formal 契约测试单独占 **519.916s**；而旧内层 600s 的客户机运行在 formal 阶段即被击杀，只留下 `serial result marker timed out after 600 seconds` 的具名超时；该失败 run 的串口日志已随清理删除，只在 task-130 的修复记录中登记，不作为可引用证据），`tests/test_make_policy.py` 与 `tests/test_verify.py` 从 Makefile 图读取实际传入值并断言该不等式，不得只断言配置文件字面值。Python lifecycle 在退出阶段保留 180s 清理宽限，先尽力 collect，再执行带 `--if-present` 的幂等 down，并保留原失败状态。中断后可手工运行 `make verify-vm-down`，必须复用相同的 `VERIFY_VM_URI`、`VERIFY_VM_NAME` 与 `VERIFY_VM_STATE_DIR`，只按 ownership receipt 清理。清理后必须 postcheck：VM 不存在、本次创建的存储已删除、receipt/状态已移除；部分清理、postcheck 失败、身份不明或结果未知都保持非通过。`make clean` 调用 [`tools/clean_verification.py`](../tools/clean_verification.py)：先扫描 `artifacts/verification/*-vm-state` 与旧 `vm-state` 下的全部 receipt，按各 receipt 自己的 VM 名、URI 和 state-dir 清理；任一 receipt 无效、清理失败或结果未知时立即非零退出并保留 evidence，不得继续删除证据。只有全部 receipt 清理成功后才删除 evidence，再安全删除 `artifacts/vm/initramfs-*.img` 及对应 manifest；路径必须限制在仓库内，不得删除同名外国 VM、网络、存储或任意路径。
6. **与代码同等审查。** Makefile 的增改必须带测试；测试目标失败、帮助入口缺失、配置与目标漂移都构成审查发现。不得绕过 Makefile 直接手写命令后宣称统一入口通过。
7. **并发必须被显式禁止，而不是靠没人用 `-j`。** 根 [Makefile](../Makefile) 顶部声明 `.NOTPARALLEL:`。这不是性能开关，是正确性护栏：`product-test` 需要 `--test-threads=1` 且独占 loopback 67/53 与自有 nft 表，`product-vm-verify`/`map-probe-*`/`timer-probe-*` 各自起 libvirt 域，`verify-formal` 写共享证据目录，`verify` 又驱动同一串 static/formal/build/vm——一次 `make -j verify-all` 就会把它们互相对撞（formal 策略审查 §5.2 明令禁止、测试假设审查 §6.1 实测**零护栏**）。该声明无条件是刻意的：条件形式（`ifdef MAKEFLAGS`）正是那种重构后静默失效的护栏。`tests/test_make_policy.py` 用 `make -n` 与 `make -j4 -n` 对比配方顺序，确认 `-j` 不会重排，因此"护栏存在"与"护栏生效"都被断言。

### 3.1 预算容量（v0.3.0：task-140 上调，本轮保持）

**v0.3.0 的预算容量（task-140 上调，task-178 的上调尝试已整体回退）。** 当前值：formal 外层 **1800s**、内层 `VERIFY_TIMEOUT` **2400s**、VM 外层 **3000s**（= 2400 + 180 清理宽限 + 180 SIGTERM→SIGKILL 升级宽限 + 60 initramfs 余量）、static **900s**、build **120s**，并保持 `formal ≥ static ≥ 900s`。`make verify-formal` 串行执行两个独立模型及其各自的契约测试（v0.2.0 network-operation 与 v0.3.0 LAN），再运行签名优先级 oracle。

**B9 LAN 形式化实测。** LAN 六部分模型共 11,127,346 个状态×事件对，133 条打印不变式全真，88 个 mutant 全部检出，159 项契约测试通过。`forwarding_owner` 新增 `superseded` 形态，覆盖 122 个状态、3,538 对；`superseded-record-treated-as-absent` 检查是否把旧记录误判为空。`config_gate` 的 oracle 与执行器共享原语，须结合独立声明表和注入回归解读，不能外推为 Rust 或内核证明。

**以下两个数字是历史值，不再描述当前工作树，保留它们是因为“为什么这些预算是这个量级”只有它们能回答：**

- **951.5s**（`real 15m51.452s`，退出 0）是 task-140 那一轮：它越过当时 900s 的旧外层限额 51.5s，因而促成 900→1800s 与 1200→2400s。
- **1806.6s**（`real 30m6.582s`，退出 0，当时 LAN 契约测试 89 项/1003.7s）是 task-180/182 优化**之前**的一轮，它越过 1800s 限额 6.6s。那一轮直接跑 `make verify-formal`，所以外层超时未介入；经 `tools/verify.py` 执行会在末段被判具名超时。优化后 LAN 契约测试从 ~1000s 降到 ~202s（`_evolve` 取代热路径 `dataclasses.replace`、mutant 批量化 + 首反例早停），因此**当前不存在那次越界**；完整链本轮随 `make verify-all` 跑通（退出 0），总墙钟未单独记录，故此处不写一个未实测的总秒数。

**容量纪律不变：** 预算上调只扩大具名超时与带证据清理的空间，不放宽任何判定条件。任何后续 formal 增长都必须先上调外层预算并同步 `tests/test_make_policy.py`/`tests/test_verify.py` 的负向用例（「回到旧值即失败」），不得靠缩短套件、跳过 mutant 或加 `-`/`|| true` 换取通过。三个数字由 `config/verification.json` 与 `mk/common.mk` 承载；测试从 `make -n verify-vm` 读取真实传入值并断言 `outer ≥ inner + 180 + 180 + 60`、`inner ≥ 1200`、`formal ≥ static`，不做字面值断言。

`make verify` 读取配置并调用 [`tools/verify.py`](../tools/verify.py) 的 `run`；分项目标执行实际检查，不回调 `make verify`，避免递归。[`scripts/verify-all.sh`](../scripts/verify-all.sh) 仅以 `exec make verify-all "$@"` 转发参数，不复制检查逻辑。[`tools/libvirt_vm.py`](../tools/libvirt_vm.py) 提供 preflight/up/run/collect/down 与 Python `lifecycle`；preflight 和 dry-run 只能报告能力，不能生成真实 VM 通过证据。

## 4. 一键入口与退出语义

```bash
make verify                 # 通用基座必需检查：static/formal/build/vm
make version-check          # VERSION、生产/probes Cargo workspace/lock 与 CHANGELOG 一致性
make review-candidate       # 提交 approved manifest 后，为干净 HEAD 生成候选 receipt
make product-test           # loimi-core/loimi 生产后端测试
make webui-verify           # Leptos 构建、wire-contract 测试与真实浏览器验收
make product-vm-verify      # gateway/client/upstream 三 VM 场景与证据门禁
make probe-verify           # TCX ingress 探针：probe-clippy/test/inspect/vm
make map-probe-verify       # map-in-map 探针：map-probe-clippy/test/inspect/vm
make timer-probe-verify     # bpf_timer 探针：timer-probe-clippy/test/inspect/vm
make verify-all             # 聚合八个必需前置
./scripts/verify-all.sh      # make verify-all 的薄包装
make help                    # 查看入口与用途
```

`make verify` 只覆盖通用基座的 static/formal/build/vm 四类检查，**不包含**生产后端、WebUI、三 VM 或 Rust 探针。`make verify-all` 有八个必需前置，按 Makefile 声明顺序为 `verify`、`version-check`、`probe-verify`、`product-test`、`webui-verify`、`product-vm-verify`、`map-probe-verify` 与 `timer-probe-verify`；`scripts/verify-all.sh` 以 `exec make verify-all "$@"` 转发，因此也覆盖完整八层，而不是只转发到 `make verify`。

诊断时可单独运行各层入口，但**分项通过不等于完整验证通过**。通用基座结论取 `make verify` 的聚合报告；完整工程结论取 `make verify-all` 或 `scripts/verify-all.sh` 的运行结果，并同时保留通用聚合报告、后端测试、WebUI 测试/浏览器产物、三 VM 生命周期与串口证据、三条探针各项证据。八个前置中任一目标失败、不可用、被阻塞或缺少本轮证据都会使 `make verify-all` 整体非零，不能用另一层通过代替。`verify-all` 已包含 `make version-check`，但仍不替代独立审查、候选 receipt 或发布授权，也不自动授予打 tag 许可。

每次 make 调用若未显式提供 `VERIFY_RUN_ID`，都会生成一个唯一值并导出给子进程。默认 initramfs、serial、state 与 VM evidence 路径都包含该 run id，因此裸 `make verify-vm` 或 `make verify` 可以连续重跑，不会覆盖上一轮产物或证据。需要关联多轮结果时应显式复用同一个 `VERIFY_RUN_ID`；自定义 serial 路径仍必须事先不存在，helper 拒绝覆盖，不能借 run id 语义改写这一保护。

### 4.1 生产后端与 CLI

`make product-test` 使用 `--test-threads=1` 串行验证两种构建。B9 默认档与 `--features nat-netfilter` 对照档的 `loimi-core` 单元分别为 42/42、LAN 合同 143/250、`loimi` 单元 16/27。B9：`start` 和 `stop` 对五类记录冲突统一返回 409、具名原因和对应的 `operator_action`。升级时检查旧共享路径和仅含 inode 的旧路径，遇到旧记录先拒绝并提示核对原基线，不静默接管或覆盖。顺序是合同的一部分：默认构建先跑，已发布配置的回归不能藏在逃生舱后面；默认档**一条 nft 调用都不含**，`a_default_build_contains_only_the_none_backend` 断言这一点。它覆盖 TOML 配置与校验、网络接口观察、DNS A/AAAA 与 TCP fallback、状态 API、Bearer 认证、错误 envelope，以及 `loimi serve`/`loimi status` 的公开合同；v0.2.0 另覆盖配置 CAS、plan/apply、幂等重放、`confirm_irreversible`、readback、ACK unknown、reconcile 部分失败与恢复；v0.3.0 再覆盖 LAN 只读面（status/config/leases）、鉴权与「拒绝未实现字段」、命名空间内 start/stop 往返与重复 `stop` 幂等、`503 lan_outcome_unknown`（含 `operator_action=restart_process` 与 `status_path`）与 `409 lifecycle_busy`、第二个网关持锁被具名拒绝 `409 lan_already_running`，以及**后端能力裁决**：默认档 + `masquerade=true` 在打开账本之前以 `nat_unavailable` 拒绝（phase 仍 `已停用`、`book_opened=false`），`nat_backend` 的 `nat_backend_not_compiled`/`nat_backend_unimplemented` 名称级拒绝，`nat.backend`/`available_backends` 的构建事实投影，DHCP 12 个计数器（含 `silent`）的呈现。当前具名测试见 [`tests/product/backend.rs`](../tests/product/backend.rs)（本轮 `21 passed`），LAN 实现边界见[v0.3.0 发布记录 §1–2](product/v0.3.0-release-record.md#1-交付范围交付了什么)与[LAN 设计合同 §6.6](product/v0.3.0-lan-design.md)。

这些测试证明当前源码的单元与进程内合同，不证明目标内核/硬件、真实上游多样性、透明代理或完整网络产品。它们不能替代通用 VM 层或三 VM 层。宿主无 `unshare -rn` 时 LAN 命名空间用例打印 `LAN_NAMESPACE_SKIP` 而非静默通过。

**LAN 生命周期卡死只有 `restart_process` 一个出口（Rust 二复审 M8）。** `start`/`stop` 跑在不可取消的阻塞线程上，切片没有超时取消、信号处理、supervisor 挂钩或健康探针重试；因此 `503 lan_outcome_unknown` 与 `409 lifecycle_busy` 两个 `unresolved` 信封都在 `details` 里给出 `operator_action=restart_process` 与 `operator_action_note`（词取自 `lan_api::LAN_OPERATOR_ACTION` 单一常量，API/CLI/WebUI 引用同一个词，不各自拼写），而**已知拒绝**（`lan_already_running`、`lease_lock`、`already_started` 等）**不带**该字段——让这些操作员重启进程会杀死一个健康网关。WebUI 只把它作为证据行转述、不渲染按钮，并明写“本页不能代为重启”与“无取消、无自愈”。这条出口的证据是**契约 + 边界声明**：`backend.rs` 的卡死用例在同一进程内制造超时并读 status，**未实测**“真的卡死后重启进程”这条运维路径（宿主上无法安全制造真实卡死而不影响其它测试，故不伪报）；`serve` 也不自动 `start`，所以进程重启后第一次 `status` 不会自己恢复，必须显式 `start`；那一次观测的**词取决于前任留下了什么**：内核干净时 `已停用` + `lan_disabled`，仍有本网关的表或未还原的 `ip_forward` 基线（含 `<lease_path>.forwarding` 不可读或内容不是 `0`/`1`）时 `需恢复` + `nat_residual: …`（`nat_owned_table_present` 或 `forwarding_restore_pending`）。两个词都不代表服务已恢复，只代表这次观测是否还有本网关的残留。本节与[LAN 设计 §6.6.1、§9 第 12 条](product/v0.3.0-lan-design.md)是同一合同的两处登记。

### 4.2 Leptos CSR WebUI

`make webui-verify` 依赖 `webui-test` 与 `webui-browser-test`：

- `webui-test` 校验设计令牌、运行 Python/Rust wire-model 测试，并通过 wasm target 构建公开 UI；
- `webui-browser-test` 先执行 `webui-build`（令牌检查、wasm 构建、trunk release），再用真实浏览器/Selenium 验证凭据门、总览、接口表格/拓扑、DNS 查询、配置写入、计划/确认、冲突、operation、未知态刷新锁、错误态、主题与响应式行为；`WEBUI_BROWSER=chrome` 选择 Chrome/Chromium（当前证据为 Chrome 157），`WEBUI_BROWSER=firefox` 选择 Firefox，留空时自动探测；
- 浏览器测试使用合同形状的本地 fixture API，产物在 `webui/artifacts/`；它不连接生产后端，因此**不证明浏览器到真实网关的端到端联调**。

浏览器门禁的环境前置必须显式满足：`WEBUI_PYTHON` 指定的解释器（默认 `python3`）安装 Selenium 4；可用 `make webui-browser-env` 在默认 `tests/webui/.venv` 创建环境并安装锁定依赖，再以 `make webui-browser-test WEBUI_PYTHON=tests/webui/.venv/bin/python` 或 `make webui-verify WEBUI_PYTHON=tests/webui/.venv/bin/python` 运行。该环境目标是可选复现入口，不会自动成为门禁依赖。Firefox 需要 `PATH` 上的 `geckodriver` 与 Firefox binary（默认 `/opt/firefox-nightly/firefox`，可用 `LOIMI_WEBUI_FIREFOX` 覆盖）；Chrome 需要 chromedriver（`PATH`、`LOIMI_WEBUI_CHROMEDRIVER` 或 Selenium Manager 缓存）与 Chrome binary（`LOIMI_WEBUI_CHROME` 或缓存）。`WEBUI_BROWSER` 可选 `firefox`（默认）、`chrome` 或留空自动探测；缺解释器依赖、浏览器或匹配 driver 时按失败/不可用处理，不得跳过浏览器层。

浏览器结果只从 `webui/artifacts/browser-report.json` 读取，包括运行标识、检查名与数量、截图和 dist 摘要。核验时用 `tests/webui/report.py` 对照当次 `webui/dist`；报告不能替代真实后端或 KVM 证据。
v0.3.0 的实现延续 Leptos **CSR**，在 v0.2.0 写路径上增加 `/lan` 只读视图，仍无离线快照；不得把它写成既有 UI 研究中的 SSR + islands 已交付。具体范围、字段与已知偏离见[LAN 设计合同](product/v0.3.0-lan-design.md)与[v0.3.0 发布记录](product/v0.3.0-release-record.md)。

### 4.3 gateway/client/upstream 三 VM 场景

`make product-vm-verify` 依赖 `product-vm-test` 与 `product-vm-run`。前者运行无 hypervisor 的单元/dry-run 测试；后者构建 release `loimi` 与三个角色 initramfs，在显式 `PRODUCT_VM_URI`/`PRODUCT_VM_PREFIX` 下运行真实 libvirt/KVM 场景，并在编排结束后执行 `product_vm_evidence_check.py`。

v0.3.0 场景固定为 gateway（`loimi serve`、管理 API、LAN DHCP/DNS；地址改写按 profile 可选）、client（跨 VM 检查与权威串口报告，eth1 **启动无地址**并在 DHCP 前断言 `LOIMI_CLIENT_LAN_ADDRESSLESS=True`）、upstream（合成 DNS/HTTP fixture），gateway/client 各带一块 LAN NIC。**同一条拓扑跑两档 profile**，由 `PRODUCT_NAT_BACKEND` 唯一决定：`none`（默认/发布档，不编译任何 NAT 实现、`masquerade=false`、上游装 `10.14.0.0/24 via 10.13.0.1` 回程路由）与 `netfilter`（逃生舱/对照档，`--features nat-netfilter`、`masquerade=true`、上游不装回程路由）；镜像名与 state/serial 目录都带 profile 后缀，两档在同一 run-id 下不互相覆盖。证据要求包含 **22 个具名标记均为字符串 `True`**（gateway 3 + upstream 1 + client 18，与 `constants.MARKERS` 的差集双向为空）、client-only `LOIMI_VM_RESULT=0`、三份串口日志存在，以及三 domain receipt 已清理。**标记的产生顺序也是合同**：`orchestrator.parse_serial_markers` 要求实际序列恰好等于声明序列，`MarkerContractTests.test_produced_order_matches_the_declared_client_order` 从产生者源码重建序列并逐项比对——这条不变式是因为 `v030-release10` 首轮在 22 个标记全部为 `True` 的情况下仍以顺序不符失败才补上的。网关的 NAT 档位同样被钉住：gateway manifest 必须绑定 `nat_backend`、`nat_features`、7 个 netfilter 模块名与 `nft_sha256`，编排器在绑定阶段就校验它们与 `constants.NAT_BACKEND` 一致，缺失即 `SceneError`——"逃生舱档"不是靠命令行记忆维持的，而是镜像事实。构建期另有独立的廉价门禁 `make product-vm-sources`（`tests/product_vm/manifest_source_check.py`）：它断言每个角色的「编译源集合 ⊆ manifest `sources`」，并以递归方式收集 `crates/**/*.rs`，从而在启动任何 VM 之前就拦住浅层 `glob("*.rs")` 造成的漏项（M-A 回归）。证据门还读取三份 `<initramfs>.manifest.json`，逐项重算 `sources` 的 SHA-256 并与当前工作树比对，同时校验 gateway binary、manifest、initramfs、kernel 与 source revision；`sources` 缺失/为空、路径越界、文件缺失或任一哈希漂移都非零。

B9 修改了 9 个 gateway 源文件，`v030-release16` 仅作历史记录。`v030-release18`（默认）和 `v030-release18-escape`（对照）各通过 23/23 个标记与 98 项源码校验，虚拟机和收据均清理完毕。上游分别看到 `10.14.0.100`（保留租约地址）与 `10.13.0.1`（改写为网关地址）。指定 WAN 入口时，两档均为 strict，异常源 0/6 到达、控制包 2/2 到达、LAN HTTP 200。两档只绑定 `1bd4c0a` 上的未提交工作树，不能签署发布提交。场景显式设置 `lan.forwarding_state_path`，没有验证默认派生路径、旧记录迁移、跨命名空间或跨化身拒绝及跨启动恢复。详见[多 VM 实测](research/v0.3.0-multi-vm.md)。两档必须分别设置匹配的 `PRODUCT_NAT_BACKEND` 和不同的 `VERIFY_RUN_ID`，不可跨档复用镜像和摘要。

该场景使用双 mcast L2、网关启动期静态 LAN 地址与手写 DHCP 客户端，**按 profile 覆盖两条出网路径**：默认档的「转发、源地址原样到达」与逃生舱档的「masquerade 改写源地址」，两档都另加**源地址校验**（伪造源被 strict 反向路径过滤丢弃、控制包仍到达），链路为 DHCP 取址（含 RFC 2131 §4.3.2 的续租/INIT-REBOOT 路径）→租约恢复→透明 DNS 转发→出网→stop 后同路径失效，以及清理与源漂移门禁。**两档从不共存**：一次 run 只跑一档，双 NAT 互斥只有 `tests/lan.rs` 与 formal 覆盖。它不覆盖 VLAN、DHCPv6/RA、PXE/iPXE/TFTP、relay/ProxyDHCP、真实固件客户端、真实二层硬件、真实上游多样性、NAT 规模与并发、冷启动持久化（租约账本在 tmpfs，重启仅为进程级）、透明代理或完整 R3 网络底座；`10.14.0.1/24` 由 `gateway.sh` 启动期安装，**不由 LAN 切片拥有**。dry-run 或单元测试通过不能替代真实三 VM 证据。**部分创建的 receipt 收口边界：** `up` 在 `define` 之前就写 receipt，`down` 对同一场景的己方 receipt 允许 `resources_created=false` + `domain_defined=true` 的安全 `undefine`，但**存在两个只能人工收尾的崩溃窗口**：崩溃发生在 `define` 已成功而 `domain_defined=true` 尚未回写时，`down` 以 `domain UUID mismatch … refusing deletion` 拒绝（recorded UUID 为 `null`，live UUID 非空）；崩溃发生在 `domain_defined=true` 已回写而 `domain_uuid` 尚未回写时，`receipt_cleanup_plan` 以 `receipt UUID missing or invalid … refusing deletion` 拒绝且一次 `virsh` 都不发。两者都会留下已定义（未启动）的 domain 与 receipt，必须人工 `virsh undefine` 并删 receipt 才能继续。`define` 之前崩溃不属于这两个窗口：此时无 domain、receipt 的 `domain_uuid` 为 `null`，`down` 会丢弃 receipt 且不发任何 `virsh`。这条边界不改变“未声明 `domain_started` 的运行中 domain 一律拒绝 `destroy`”的安全边界，但**不能**把 §4.5 的部分创建清理读成“任何崩溃都能自动收尾”。

### 4.4 Rust/Aya TC 探针范围
三条 Rust/Aya 技术探针位于 [`probes/`](../probes/Cargo.toml) 独立 workspace，使用独立 `probes/Cargo.lock` 与 `target/probes/`。它们不进入生产 workspace、生产 lockfile 或发布依赖；`make verify-build` 只检查生产 crate，探针由各自 `*-probe-verify` 目标构建和验证。

R2 首条探针是独立于通用四类检查的 Rust/Aya TCX ingress 验证。`make probe-verify` 依次运行：

- `make probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make probe-test`：Rust workspace 测试及公开 CLI/Make 探针测试；
- `make probe-inspect`：检查 eBPF ELF/BTF/maps/sections/license/hash；
- `make probe-vm`：构建探针 initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 测试，并校验结果与清理证据。

首条探针的真实 KVM 通过证据与边界见[实测报告](research/r2-aya-tc-probe-run.md)。该报告只证明当前环境中 TCX ingress 的加载、attach、计数和 detach 路径；不证明 CO-RE 跨内核可移植性、其他 TC 挂载点、并发或完整产品数据面，也不等于 G0–G2 全量 gate 或 R2 整体完成。探针通过不能替代通用 `make verify`，通用基座通过也不能替代探针检查。

### 4.5 Rust/Aya map-in-map 双槽探针范围

R2 第二条探针使用 `make map-probe-verify`，依次运行：

- `make map-probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make map-probe-test`：Rust workspace 测试及公开 CLI/Make map probe 测试；
- `make map-probe-inspect`：检查 ELF/BTF、`ArrayOfMaps` outer、inner 模板形状与哈希；
- `make map-probe-vm`：构建 map-probe initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 双槽测试，并校验结果与清理证据。

该探针验证 `ArrayOfMaps<PerCpuArray<u64,1>,2>` 的两个 distinct inner map 装槽、TCX ingress 计数、slot0→slot1 切换后旧槽在静默观测窗口内冻结/新槽增长，以及 detach 后双槽冻结。真实 KVM 通过证据与边界见[实测报告](research/r2-map-in-map-run.md)，四模型 findings、修复与批准见[独立复审记录](research/r2-map-in-map-review-record.md)。该结果只闭合记录环境中的 map-in-map primitive 探针，不证明生产代际切换、配置 reload 原子性、旧 reader 可见性或旧槽回收安全，也不证明跨内核 CO-RE、其他挂载点、并发、完整产品数据面、G0–G2 全量 gate 或 R2 整体完成。两条探针均不能替代通用 `make verify`。

### 4.6 Rust/Aya bpf_timer 回调探针范围

R2 第三条探针使用固定入口 `make timer-probe-verify`，依次运行：

- `make timer-probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make timer-probe-test`：Rust workspace 测试及公开 CLI/Make timer probe 测试；
- `make timer-probe-inspect`：检查 ELF/BTF、timer map value 尺寸、callback 形状与对象哈希；
- `make timer-probe-vm`：构建 timer initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 生命周期测试，并校验结果与清理证据。

该探针验证 `bpf_timer` 未初始化时零增量、arm 边沿（control=2）、callback 自续期带来的周期增长、cancel 冻结、re-arm 后再增长、arm 后失败经真实控制流量 stop ACK 清理，以及 detach 后计数不变。真实 KVM 通过证据见[实测报告](research/r2-bpf-timer-run.md)，四模型 findings、修复与批准见[独立复审记录](research/r2-bpf-timer-review-record.md)。**当前状态：四模型已最终批准 `timer-step5-final-kvm-1` 候选；primitive 真实 KVM 已通过，R2 未完成。** 该结果不证明生产周期刷新一致性、配置 reload 交互、多 timer 调度抖动、其他挂载点、并发、跨内核 CO-RE、完整产品数据面、G0–G2 全量 gate 或 R2 整体完成。三条探针均不能替代通用 `make verify`。

### 4.7 通用 VM 启动模式与 direct serial 结果

`VERIFY_VM_BOOT` 只接受 `kernel`（默认）或 `image`（显式可选）；其他值使 Makefile 立即失败。默认 `VERIFY_VM_URI=qemu:///session`、`VERIFY_VM_KERNEL=/usr/lib/modules/$(uname -r)/vmlinuz`，因此常规真实 KVM 验证只需 `make verify-vm`。`kernel` 模式通过 libvirt direct kernel boot 使用宿主内核与 initramfs，不创建磁盘镜像；需要镜像启动时必须显式设置 `VERIFY_VM_BOOT=image`、`VERIFY_VM_IMAGE`、`VERIFY_VM_POOL` 等变量。默认从纳入 Git 的 [`harness/vm/init.c`](../harness/vm/init.c) 与 [`harness/vm/build_initramfs.py`](../harness/vm/build_initramfs.py) 重建 initramfs；生成 initramfs、串口日志和构建日志可以不纳入 Git，但构建源码、脚本与串口协议必须可追踪。initramfs **可从源码重建，但并非逐位确定**（例如 gzip 时间戳会使不同构建的 SHA-256 不同）；证据必须绑定本次实际 kernel/initramfs/cmdline 及 kernel、initramfs 的 SHA-256，而不能只引用源码或旧产物。

构建脚本在 initramfs 旁写入 `<output>.manifest.json`，至少绑定 `output`、产物 `sha256`、`bytes`、实际 `build_command`、`toolchain`、harness 源文件哈希、仓库 `HEAD`/`dirty`，并明确 `bitwise_deterministic: false`。direct 签署强制要求该 build manifest 存在且可读，校验 manifest 自身哈希、`schema_version`、产物 SHA-256/字节数、`sources` 与 helper 绑定值一致，以及 `bitwise_deterministic` 必须为 `false`；缺文件、不可读、产物或来源不一致都使本轮不可签署。helper 的 receipt 与 lifecycle summary 必须记录 manifest 路径、`build_manifest_sha256` 与 `build_sources`。以下为显式变量示例，内核路径必须替换为当前宿主实际存在的文件：

```bash
make verify-vm \
  VERIFY_VM_BOOT=kernel \
  VERIFY_VM_URI=qemu:///session \
  VERIFY_VM_NAME=loimi-verify-kernel \
  VERIFY_VM_KERNEL=/boot/vmlinuz-linux \
  VERIFY_VM_CMDLINE='console=ttyS0'
```

direct 模式不通过 QEMU guest agent 执行 `VERIFY_VM_COMMAND`。客户机 init/initramfs 必须实际运行 static、formal、build 三阶段，并按固定顺序向串口 `ttyS0` 写入真实结果：

```text
LOIMI_STAGE_STATIC_EXIT=<exit>
LOIMI_STAGE_FORMAL_EXIT=<exit>
LOIMI_STAGE_BUILD_EXIT=<exit>
LOIMI_VM_RESULT=<mask>
```

阶段退出码必须是对应命令的真实退出码。位掩码使用 static=`1`、formal=`2`、build=`4` 表示**失败位**：某阶段退出码非零才设置对应位，三阶段全部通过时 `LOIMI_VM_RESULT=0`。helper 校验四个标记齐全且顺序正确，逐阶段核对退出码与汇总位掩码；只有三阶段均为 0 且掩码为 `0` 才通过。单独的 `LOIMI_VM_RESULT=0`、缺阶段标记、乱序/重复标记、阶段非零但掩码遗漏失败位、最终掩码与阶段不一致都无效，按失败或不可签署处理，不能伪装成通过。run JSON 分别记录 stages、mask、marker；成功时进程 `exit_code=0`，失败时为 `1`，不把掩码本身当作进程退出码。串口日志必须事先不存在，helper 拒绝覆盖外来证据；日志路径、内核、initramfs 来源/哈希、cmdline 与 URI 都进入资源 receipt 和采集证据。

**客户机内也跑 LAN formal，且串口里有它的证据。** 客户机 `/init` 执行的是 `cd /repo && make verify-formal`，因此客户机串口日志中 `=== LOIMI_STAGE formal ===` 之后必须能看到完整的五条命令：`network_operation_formal.py --output "…-network-formal.json"`、network 套件、`lan_operation_formal.py --output "…-lan-formal.json"`、LAN 套件、`formal_check.py`。测试审查 §12 的旧观测是 `grep -rl lan_operation_formal artifacts --include='*serial*.log'` → **0**（48 份 verification 串口日志 + 101 份含 `LOIMI_STAGE formal` 的日志里一个都没有），即客户机从未承接 LAN formal 的实际成本；该观测已在本轮被推翻，见下。

**本轮真实 KVM 实测（task-215，两次）：** `make verify-vm`（`qemu:///session`、direct kernel、宿主内核 `7.3.8-arch1-1`、12 vCPU 宿主 / 客户机 `<vcpu>1</vcpu>`）两轮均退出 0、`status=passed`、`partial_cleanup=false`、cleanup `collect/down` 均 `passed` 且 postcheck `passed`。

- **历史耗时样本（当时为 148 项 LAN 契约测试，不代表 B9）：** `real 13m57.357s`，串口 `artifacts/verification/20261212T013244719659754-serial.log`（1574 行），四个标记按序为 `LOIMI_STAGE_STATIC_EXIT=0` / `LOIMI_STAGE_FORMAL_EXIT=0` / `LOIMI_STAGE_BUILD_EXIT=0` / `LOIMI_VM_RESULT=0`。**LAN formal 的命令与套件都在 formal 段内**：`lan_operation_formal.py --output "artifacts/verification/20261212T013328394136799-lan-formal.json"`，`grep -c lan_operation_formal` → **151**（修复前该计数是 **0**）；客户机内 `Ran 33 tests in 307.498s … OK`（network）、**`Ran 148 tests in 177.889s … OK`（LAN）**、`Ran 329 tests in 28.725s … OK`（static 段，含本轮新增的两条目的策略测试）。该轮串口也包含新增的 `test_the_audit_fails_closed_when_the_two_walks_disagree ... ok`，即 audit 失败关闭在客户机侧也实际执行过。
- **前一轮（较早工作树，147 项）：** `artifacts/verification/20261212T004811917764893-serial.log`（1543 行），同样四标记全 0、`grep -c lan_operation_formal` → 150、`Ran 147 tests in 171.664s … OK`。保留它是为说明**那次运行早于新增的 `test_the_audit_fails_closed_when_the_two_walks_disagree`**，两轮数字各自对应各自时刻的工作树，不得混引。

**边界：** 客户机证明的是"验证基座在真实 KVM 客户机内完整执行了含 LAN formal 的整链并返回真实退出码"，不证明 LAN 数据面、内核 nftables 行为或生产拓扑；客户机 `<vcpu>1</vcpu>` 也意味着它不能用来支撑任何"客户机侧并发更快"的主张。

`qemu:///session` 连接当前用户的 libvirt session，不等同于 `qemu:///system`：可见 VM、存储和权限范围不同，URI 必须显式记录。session 模式要求当前用户可访问 KVM；system 模式还受 libvirt/qemu 用户权限、SELinux/AppArmor 与目录遍历权限约束。内核和 initramfs 须对实际 qemu 执行用户可读，串口日志父目录须可写；按实际运行用户授予最小必要权限，不得用全局可写或关闭安全策略绕过。权限不足、文件不可读或 URI 不可达均按 `unavailable`/`blocked` 非零处理，不得改用 dry-run 冒充真实 VM 通过。

`verify-vm-down` 用于异常退出后的显式清理；它只作用于同一 URI、VM 名和 state-dir 下由 helper receipt 证明拥有的资源。清理后仍应核对 VM、存储与状态目录的实际消失，不能把已调用 `down` 当作清理完成证据。

| 状态 | 含义 | 聚合退出 |
| --- | --- | --- |
| `passed` | 所有必需检查均执行并满足断言 | 0 |
| `failed` | 检查已执行但断言失败、命令非零或超时 | 非零 |
| `unavailable` | 命令、依赖、libvirt/KVM/镜像或目标环境不足，不能取得该证据 | 非零 |
| `blocked` | 权限、安全策略、独立审查或其他前置条件阻止执行或签署 | 非零 |

`unavailable` 与 `blocked` 必须保留精确原因、已尝试入口和恢复条件。它们不是 `skipped`，也不得降级为通过；部分通过不抵消任一必需项的非通过状态。VM 的 collect/down 任一阶段失败、`partial_cleanup` 为真、清理后复查失败或资源结果未知，都不得签署为通过。dry-run 产生的 `planned` 只证明动作已规划，即使命令退出码为 0 也不是通过：VM 结构化结果为 `planned`、`blocked` 或 `not_run`，或退出码为 0 但缺少可签署 JSON 结果时，聚合按 `blocked` 处理。禁止用旧报告、mock、编译成功、链接检查、dry-run 或 planned 填补缺失证据。

## 5. 证据格式与签署

每次聚合运行在 `artifacts/verification/` 原子写入 `evidence.json`，失败运行也留下报告。顶层至少包含：

| 字段 | 要求 |
| --- | --- |
| `schema_version` | 证据格式版本，与工具约定一致 |
| `status` | `passed` / `failed` / `unavailable` / `blocked` 之一 |
| `checks` | 按四类检查记录实际结果，不能只写汇总 |
| `review` | 审查 manifest、必需模型、逐模型状态/blockers/报告、候选 commit/diff 绑定校验与门槛结论 |
| `counterexamples` | 失败、不可用、阻塞及边界反例；无时显式为空列表 |

每个检查记录包含 `kind`、`status`、实际命令、开始时间、退出码与标准输出/错误内容；适用时记录耗时、`VERIFY_RUN_ID`、环境快照和日志路径。VM lifecycle 记录另含 URI、显式 VM 名、启动模式、镜像或内核/initramfs/cmdline、实际执行入口、采集结果与清理状态；direct 模式必须绑定 `kernel`、`initramfs`、`cmdline`、`kernel_sha256`、`initramfs_sha256`、manifest 路径与 `build_manifest_sha256`，缺少路径或合法 SHA-256 不可签署。image 模式记录客户机内命令；direct 模式记录三阶段退出码、汇总掩码、串口标记与 initramfs 构建来源，**不得声称执行了 `VERIFY_VM_COMMAND`**。资源身份不明、清理未 postcheck、部分清理、清理失败或结果未知时保持非通过。

证据必须绑定可追溯来源：`environment.git_head` 记录实际 Git HEAD，`git_head_status` 区分可取得与不可取得；`git_dirty` 与 `git_status_porcelain` 记录包括未跟踪文件在内的工作树状态；`environment.config_sha256` 是被消费配置原始字节的 SHA-256；`policy.sha256` 是对 `makefile_policy` 与 `evidence_policy` 组成的策略摘要按排序键规范 JSON 编码后的 SHA-256，同时保留策略原文。Git、配置或策略摘要不可取得时必须写明原因，不得签署“可复现通过”。dirty 工作树的结果只能绑定到这次实际文件集合，不能冒充干净 HEAD 的结果。

### 5.1 内部链接与外部绝对路径

`check_docs` 的扫描范围包括 `README.md`、`ROADMAP.md`、`GLOSSARY*.md`、`docs/**/*.md` 与 `harness/**/README.md`；行内/引用式链接、HTML `href`/`src` 和 `<...>` autolink 都纳入检查，fenced code 与行内代码作为示例数据排除。文档中的内部绝对链接若以当前仓库根路径开头，检查器必须映射到**当前仓库根**后校验，而不是依赖原机器的目录仍然存在；相对链接仍相对来源文件解析。参考 checkout、系统目录等外部绝对路径不属于仓库链接，必须单列为外部依赖/证据来源并计数，记录其可用性、版本与访问边界，不得当作当前仓库文件或可复现交付物。

每项结论必须区分**预期、实际结果、证据范围、未覆盖项**。每个必需模型各留下具名报告与批准状态；必需模型承担多视角时，报告须逐视角标注上下文与 prompt 差异，并按视角分别给出结论。按需增派模型同样须独立绑定当次候选，不得读取他人结论后冒充独立发现。审查意见未关闭时，聚合状态不得签署为 `passed`。禁止跳过、伪报、复用不适用证据或把“已通知”当作验收。

### 5.2 发布版本与证据门槛

工程版本以 [`VERSION`](../VERSION) 为单一事实源，遵循 Semantic Versioning；[`CHANGELOG.md`](../CHANGELOG.md) 遵循 Keep a Changelog，区分 Added/Changed/Deprecated/Removed/Fixed/Security 并保留 Unreleased。当前 `0.3.0` 属于 `v0.x` 工程迭代线：API、配置与数据格式可能变化，每次发布标识源码、生产切片、探针和证据快照，不承诺完整产品或稳定兼容性。当前版本合同包括配置 `version=1`、API/观测 `schema_version=1`、健康检查包 `version=0.3.0` 与 `source_revision`（`loimi-0.3.0`）、CLI 具名 `stage` 错误 envelope，接口 plan/apply/reconcile 与 operation 九值 phase（v0.2.0 起未变），以及 v0.3.0 新增的可缺省 `[lan]` 段（配置 `version=1` 未变）与 LAN 生命周期动词；详见[v0.3.0 发布记录](product/v0.3.0-release-record.md)。`v1.0.0` 只有[路线图 R1–R6](../ROADMAP.md)和第 6 节八项最终判据全部满足、完整设计功能真实兑现后才能发布；任何工程基座、生产切片或 primitive 探针通过都不满足该条件。

发布必须按以下顺序完成，不得倒置候选绑定与验证门槛：

1. 当次 `required_review_models` 所列独立审查均为 `approved` 且 `blockers = 0`，报告可追踪；v0.3.0 必需模型只有 Flash，因此还须满足 §1 的三视角要求——集成/证据、WebUI/无障碍、Rust/API/形式化三份独立上下文复审各自返回且批准，manifest 中唯一的 Flash 记录汇总该结论。MiniMax、Step-5 与 V4 Pro 仅在显式增派并修订配置后成为必需，其可选记录不替代也不放大 Flash 门槛。遗留必修项未关闭时不得签署。
2. 提交 approved `config/review-manifest.json`。
3. 运行 `make review-candidate`，为该干净 HEAD 生成并校验候选 receipt。
4. `make verify` 通过：通用 static/formal/build/真实 libvirt VM 取得本轮证据。
5. `make verify-all` 通过：八个前置 `verify`、`version-check`、`probe-verify`、`product-test`、`webui-verify`、`product-vm-verify`、`map-probe-verify`、`timer-probe-verify` 全部取得本轮证据；不能用旧报告、dry-run、mock 或分项通过替代。
6. `make version-check` 通过：VERSION 是合法 SemVer，生产与 probes Cargo workspace、成员与 lock 版本一致，CHANGELOG 存在当前版本发布标题。`verify-all` 已执行此检查，发布序列仍显式确认其结果。
7. 发布候选证据索引绑定 Git HEAD、干净工作树、工具链、产物来源与摘要、依赖/许可、已知限制、目标环境与复现入口；目标环境发布/迁移/恢复验收未执行时不得声明 v1.0.0 完整交付。
8. 从该干净提交创建 `vX.Y.Z` **annotated tag**（`git tag -a vX.Y.Z -m <release-notes>`），tag 说明包含变更日志引用、证据索引与已知限制。轻量 tag、dirty 树或无法绑定证据的 tag 不满足发布合同。

`make version-bump VERSION_BUMP=patch|minor|major` 默认原子同步 VERSION、CHANGELOG、生产与 probes 的 Cargo.toml/Cargo.lock；仅在显式设置 `VERSION_NO_CARGO=1` 时跳过 Cargo 元数据。随后审阅 diff 并再次运行 `make version-check`。`bump` 成功不等于发布许可。v1.0.0 之后，破坏公开合同升主版本，兼容新能力升次版本，兼容修复升修订号。

## 6. 本轮完成边界

本轮交付验证编排、机器可读策略、Makefile 分域入口、测试与证据工具，以及 v0.3.0 首个 LAN 网络服务切片：`loimi-core::lan`（DHCPv4 最小客户端接入，含 RFC 2131 §4.3.2 的请求三分与 option 61 身份；UDP+TCP 透明 DNS 转发，含 `FORMERR`/`NOTIMP`/OPT 回显/TCP 流水线；IPv4 forwarding 与持久基线）、`NatBackend` 后端 seam（**默认 `nat-none`**，`nat-netfilter` 仅作逃生舱与测试对照）、只读 LAN 管理 API/CLI、Leptos CSR `/lan` 视图、DHCP→DNS→转发/逃生舱 NAT 三 VM 场景、六半 LAN 形式化模型（11,127,346 状态×事件对、88 mutant、159 项契约测试、133 条打印不变式；B7 与 B8 各给第五、六半加一维），以及沿用自 v0.2.0 的写入路径与三条 R2 primitive 探针。**它不交付**：透明代理（L-TPROXY-01）、出口选择、WAN/PPPoE 接入（L-WAN-01/02）、DHCPv6/RA、PXE/iPXE/TFTP、relay/ProxyDHCP、权威区/DNSSEC/EDNS 改写/缓存、插件、完整管理产品、迁移能力或 systemd/冷启动持久化；**也不交付 eBPF 数据面**——ownct 属 v0.3.1，XDP 已移出 v1.0（产品拓扑的 e1000 驱动无 native XDP）。量化的判据与未验证项见[v0.3.0 数据面对比](research/v0.3.1-datapath-architecture-comparison.md)与[标准审计](research/v0.3.0-standards-compliance.md)。

各层验证只能证明具名路径，不能替代独立复审。发布前须由 `deepseek-official/deepseek-flash` 在三个独立上下文分别复审集成与证据、WebUI 与无障碍、Rust/API 与形式化。三方对同一候选全部批准且无 blocker，方可提交批准清单，依次运行 `make review-candidate`、`make verify`、`make verify-all`、`make version-check`。在干净提交上重跑双档 KVM 和浏览器验证、绑定产物哈希后，才可创建 `vX.Y.Z` annotated tag。
