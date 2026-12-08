# 验证编排与组织策略

状态：工程/验证基座合同。本文规定本轮验证基座的入口、证据与维护规则；**本轮只实现工程与验证基座，不实现完整 Loimi 产品，也不把基座通过记作产品验收通过。** 产品范围、阶段依赖和完成判据仍以[路线图](../ROADMAP.md)、[已确认要求](requirements.md)与[分阶段验收合同](acceptance.md)为准。

机器可读策略见 [`config/verification.json`](../config/verification.json)。[`tools/verify.py`](../tools/verify.py) 消费该配置执行检查并生成报告；本文与配置冲突时，先修复策略或实现，不得由执行者临时选择更弱的规则。

## 1. 固定角色与模型映射

角色按职责分配，不以“同一模型”冒充独立复核。模型/provider 映射固定如下，不得因可用性、成本或个人偏好静默替换。

| 角色 | 固定 provider/model | 职责与边界 |
| --- | --- | --- |
| 前端与交互设计 | `workbuddy/minimax-m4` | 设计 `make help`、CLI 与一键入口的可发现性和错误体验；本轮不实现产品 UI |
| 功能实现 | `workbuddy/step-5` | 实现 Makefile、验证工具、薄包装与测试；不得自签最终验收 |
| 独立冗余审查 | `workbuddy/minimax-m4`、`workbuddy/step-5`、`deepseek-official/deepseek-flash`、`deepseek-official/deepseek-v4-pro` | 四份独立审查，分别检查最终 diff、策略、测试有效性和证据边界 |
| 专职测试 | 本轮由 Lead 指派的专职 libvirt 测试角色执行 | 独立检查真实 libvirt/KVM/QEMU 环境，执行 VM 实测、收集证据并清理；不得以 dry-run/preflight 代替真实 VM 通过 |

独立审查必须是新的、只读的审查上下文：阅读最终文件与 diff，执行适用检查，给出 blocker/major/minor、命令与结果、是否批准。实现者可以担任 Step-5 审查模型，但必须由另一独立会话复核其自己的工作，且不得修改被审查文件。

审查还有机器门槛：`config/verification.json` 的 `review_policy` 必须声明 `manifest`、与 `required_review_models` 完全一致的 `required_models`，并设置 `require_approved: true`；[`config/review-manifest.json`](../config/review-manifest.json) 必须存在且 schema 有效。manifest 中**每个模型只能有一条记录**，重复模型（包括重复的必需模型）直接拒绝，不采用“最后一条生效”。每条记录必须有合法且非占位的 `reviewer`（空值及 `pending`/`todo`/`tbd`/`n/a`/`none`/`-` 均拒绝）、`approved`/`rejected`/`blocked` 状态、非负整数 `blockers` 与仓库内报告路径；报告若带 `#anchor`，该 anchor 必须真实存在。每个必需模型都要存在，且 `status` 必须为 `approved`、`blockers` 必须为 `0`、报告文件必须存在。历史审查与多轮意见保留在 [`docs/research/verification-review-record.md`](research/verification-review-record.md)，当前 manifest 只列每个模型的唯一有效结论。缺策略、缺/无效 manifest、重复/缺模型、非 `approved`、`blockers > 0`、占位 reviewer、非法字段、anchor 缺失或报告路径越界/缺失都使聚合状态为 `blocked` 并非零退出。生产入口只接受仓库内固定的 `config/review-manifest.json`，不接受 review manifest 的 CLI/配置覆盖；`LOIMI_TEST_REVIEW_MANIFEST` 仅用于隔离测试，一旦出现在生产验证进程就强制阻止 `passed`。审查门槛在本地检查之后求值，因此本地 static/formal/build/vm 仍会执行并保留各自证据；审查未过不能把本地通过提升为整体通过。

## 2. 四类必需检查

四类检查全部 `required: true`，顺序为 static → formal → build → vm。前一项非通过时不得把后续检查记为通过：编排器可以继续执行可安全运行的检查；若因必需项失败而停止，后续项明确记为 `not_run` 并保留原因，聚合仍非零。`not_run` 不是允许跳过。

| 类别 | 入口 | 能证明 | 不能证明 |
| --- | --- | --- | --- |
| 静态 static | `make verify-static` | 测试、策略/接口约束、Makefile 组织规则及配置一致性在源码层成立 | 程序在实际内核或真实 VM 中运行 |
| 形式化 formal | `make verify-formal` | 对具名、有限的状态模型穷举检查可达状态、转移、不变量和反例 | 未建模的分支、并发交错、真实协议或产品正确性 |
| 编译 build | `make verify-build` | 当前工具链可构建声明范围内的目标，锁定依赖与构建配置可复现 | 运行期行为、真实 libvirt、完整 Rust 产品或全部平台 |
| 真实 VM vm | `make verify-vm` | 在显式 libvirt URI/VM 名管理的真实客户机中执行入口并收集退出码、日志和环境 | 未测拓扑、生产部署、完整产品功能或未声明的支持平台 |

形式化检查穷举 `passed`、`failed`、`unavailable`、`skipped`、`blocked`、`not_run` 六种结果在四个域上的 **6⁴ = 1296** 个向量。期望值来自独立描述规范优先级的 oracle：失败/禁止跳过优先，其次 blocked/not_run，再次 unavailable，最后才可能 passed；该 oracle 不得复用 runner 或 aggregator 的实现。每个向量同时跑真实 `run_checks`/`aggregate_checks` 的注入执行，并比较模型与真实结果。形式化报告必须写明状态空间、1296 个向量、转移、终止状态、独立 oracle、真实 runner 差分 mismatches、不变量和反例；**差分差值必须为 0，反例必须为空**，否则失败。`no_counterexample` 只对该模型与注入边界成立，不证明真实命令、协议或产品正确。VM 报告必须绑定实际 hypervisor/客户机、镜像或内核/initramfs、实际执行入口、退出码和清理结果。未建立连接、缺少 `/dev/kvm`、无权限、镜像不可用或命令不存在都不是通过。

现有 [dnsmasq harness](../harness/dnsmasq/README.md) 是参考实现的合成报文/隔离 namespace 证据入口，可复用于后续差分；其 netns、合成报文与构建哈希**不等于**真实 libvirt VM，也不能证明 Loimi 实现。引用其结论时必须同时保留其环境、产物路径与“不能证明”边界。

## 3. Makefile 是一级代码

根 [Makefile](../Makefile) 与 [`mk/*.mk`](../mk/) 是一级代码，不是临时脚本或文档附件。维护规则：

1. **根入口、分域实现。** 根 Makefile 负责公共默认目标、帮助和按域 include；静态、形式化、构建、VM 配方分别放入领域片段。领域片段不得互相复制命令。
2. **可读、可维护。** 目标名表达用户意图，依赖显式声明，公共变量集中定义；`.PHONY` 覆盖非文件目标。复杂逻辑放在可测试的 Python 工具中，Makefile 负责编排，不在 shell 单行代码中隐藏业务规则。
3. **可发现。** `make help` 列出 `verify`、四个分项入口及其用途。环境变量默认值显式可见，允许覆盖但必须记录到证据；VM helper 始终收到显式 URI 与 VM 名。
4. **失败关闭。** 必需命令缺失、非零退出、超时、不可用或阻塞均使 `make verify` 非零；不得用 `-` 前缀、`|| true`、条件跳过或把失败改成 warning。
5. **安全清理。** `make verify-vm` 只负责参数装配并 `exec` Python lifecycle；[`tools/libvirt_vm.py`](../tools/libvirt_vm.py) 的 `lifecycle` 在同一进程中管理 preflight/up/run/collect/down、TERM/INT 信号处理和清理，不再依赖 shell EXIT trap。每次 `virsh` 子进程默认单次超时 30s（`VERIFY_VM_VIRSH_TIMEOUT`/`--virsh-timeout` 可显式覆盖）；串口/客户机结果等待采用内层 600s，配置中的 VM 检查外层限制为 900s，外层到期必须终止进程组并进入清理。Python lifecycle 在退出阶段保留 180s 清理宽限，先尽力 collect，再执行带 `--if-present` 的幂等 down，并保留原失败状态。中断后可手工运行 `make verify-vm-down`，必须复用相同的 `VERIFY_VM_URI`、`VERIFY_VM_NAME` 与 `VERIFY_VM_STATE_DIR`，只按 ownership receipt 清理。清理后必须 postcheck：VM 不存在、本次创建的存储已删除、receipt/状态已移除；部分清理、postcheck 失败、身份不明或结果未知都保持非通过。`make clean` 调用 [`tools/clean_verification.py`](../tools/clean_verification.py)：先扫描 `artifacts/verification/*-vm-state` 与旧 `vm-state` 下的全部 receipt，按各 receipt 自己的 VM 名、URI 和 state-dir 清理；任一 receipt 无效、清理失败或结果未知时立即非零退出并保留 evidence，不得继续删除证据。只有全部 receipt 清理成功后才删除 evidence，再安全删除 `artifacts/vm/initramfs-*.img` 及对应 manifest；路径必须限制在仓库内，不得删除同名外国 VM、网络、存储或任意路径。
6. **与代码同等审查。** Makefile 的增改必须带测试；测试目标失败、帮助入口缺失、配置与目标漂移都构成审查发现。不得绕过 Makefile 直接手写命令后宣称统一入口通过。

`make verify` 读取配置并调用 [`tools/verify.py`](../tools/verify.py) 的 `run`；分项目标执行实际检查，不回调 `make verify`，避免递归。[`scripts/verify-all.sh`](../scripts/verify-all.sh) 仅以 `exec make verify-all "$@"` 转发参数，不复制检查逻辑。[`tools/libvirt_vm.py`](../tools/libvirt_vm.py) 提供 preflight/up/run/collect/down 与 Python `lifecycle`；preflight 和 dry-run 只能报告能力，不能生成真实 VM 通过证据。

## 4. 一键入口与退出语义

```bash
make verify                 # 通用基座必需检查：static/formal/build/vm
./scripts/verify-all.sh      # make verify-all 的薄包装：通用基座 + 三条 Rust 探针
make probe-verify           # 仅 TCX ingress 探针：probe-clippy/test/inspect/vm
make map-probe-verify       # 仅 map-in-map 探针：map-probe-clippy/test/inspect/vm
make timer-probe-verify     # 仅 bpf_timer 探针：timer-probe-clippy/test/inspect/vm
make help                    # 查看入口与用途
```

`make verify` 只覆盖通用基座的 static/formal/build/vm 四类检查，**不包含** Rust 探针。`make verify-all` 聚合 `make verify`、`make probe-verify`、`make map-probe-verify` 与 `make timer-probe-verify` 四层；`scripts/verify-all.sh` 以 `exec make verify-all "$@"` 转发，因此它也覆盖完整四层，而不是只转发到 `make verify`。

诊断时可单独运行 `make verify-static`、`make verify-formal`、`make verify-build`、`make verify-vm`、`make probe-verify`、`make map-probe-verify` 或 `make timer-probe-verify`，但**分项通过不等于完整验证通过**。通用基座结论取 `make verify` 的聚合报告；完整工程结论取 `make verify-all` 或 `scripts/verify-all.sh` 的运行结果，并同时保留通用聚合报告与三条探针各项证据。任一探针子目标失败会使 `make verify-all` 整体非零。

每次 make 调用若未显式提供 `VERIFY_RUN_ID`，都会生成一个唯一值并导出给子进程。默认 initramfs、serial、state 与 VM evidence 路径都包含该 run id，因此裸 `make verify-vm` 或 `make verify` 可以连续重跑，不会覆盖上一轮产物或证据。需要关联多轮结果时应显式复用同一个 `VERIFY_RUN_ID`；自定义 serial 路径仍必须事先不存在，helper 拒绝覆盖，不能借 run id 语义改写这一保护。

### 4.1 Rust/Aya TC 探针范围

R2 首条探针是独立于通用四类检查的 Rust/Aya TCX ingress 验证。`make probe-verify` 依次运行：

- `make probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make probe-test`：Rust workspace 测试及公开 CLI/Make 探针测试；
- `make probe-inspect`：检查 eBPF ELF/BTF/maps/sections/license/hash；
- `make probe-vm`：构建探针 initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 测试，并校验结果与清理证据。

首条探针的真实 KVM 通过证据与边界见[实测报告](research/r2-aya-tc-probe-run.md)。该报告只证明当前环境中 TCX ingress 的加载、attach、计数和 detach 路径；不证明 CO-RE 跨内核可移植性、其他 TC 挂载点、并发或完整产品数据面，也不等于 G0–G2 全量 gate 或 R2 整体完成。探针通过不能替代通用 `make verify`，通用基座通过也不能替代探针检查。

### 4.2 Rust/Aya map-in-map 双槽探针范围

R2 第二条探针使用 `make map-probe-verify`，依次运行：

- `make map-probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make map-probe-test`：Rust workspace 测试及公开 CLI/Make map probe 测试；
- `make map-probe-inspect`：检查 ELF/BTF、`ArrayOfMaps` outer、inner 模板形状与哈希；
- `make map-probe-vm`：构建 map-probe initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 双槽测试，并校验结果与清理证据。

该探针验证 `ArrayOfMaps<PerCpuArray<u64,1>,2>` 的两个 distinct inner map 装槽、TCX ingress 计数、slot0→slot1 切换后旧槽在静默观测窗口内冻结/新槽增长，以及 detach 后双槽冻结。真实 KVM 通过证据与边界见[实测报告](research/r2-map-in-map-run.md)，四模型 findings、修复与批准见[独立复审记录](research/r2-map-in-map-review-record.md)。该结果只闭合记录环境中的 map-in-map primitive 探针，不证明生产代际切换、配置 reload 原子性、旧 reader 可见性或旧槽回收安全，也不证明跨内核 CO-RE、其他挂载点、并发、完整产品数据面、G0–G2 全量 gate 或 R2 整体完成。两条探针均不能替代通用 `make verify`。

### 4.3 Rust/Aya bpf_timer 回调探针范围

R2 第三条探针使用固定入口 `make timer-probe-verify`，依次运行：

- `make timer-probe-clippy`：分别检查 host targets 与 `bpfel-unknown-none` eBPF target；
- `make timer-probe-test`：Rust workspace 测试及公开 CLI/Make timer probe 测试；
- `make timer-probe-inspect`：检查 ELF/BTF、timer map value 尺寸、callback 形状与对象哈希；
- `make timer-probe-vm`：构建 timer initramfs，在显式 URI/VM 名管理的 direct-boot libvirt 客户机中执行真实 KVM 生命周期测试，并校验结果与清理证据。

该探针验证 `bpf_timer` 未初始化时零增量、arm 边沿（control=2）、callback 自续期带来的周期增长、cancel 冻结、re-arm 后再增长、arm 后失败经真实控制流量 stop ACK 清理，以及 detach 后计数不变。真实 KVM 通过证据见[实测报告](research/r2-bpf-timer-run.md)，四模型 findings、修复与批准见[独立复审记录](research/r2-bpf-timer-review-record.md)。**当前状态：四模型已最终批准 `timer-step5-final-kvm-1` 候选；primitive 真实 KVM 已通过，R2 未完成。** 该结果不证明生产周期刷新一致性、配置 reload 交互、多 timer 调度抖动、其他挂载点、并发、跨内核 CO-RE、完整产品数据面、G0–G2 全量 gate 或 R2 整体完成。三条探针均不能替代通用 `make verify`。

### 4.4 VM 启动模式与 direct serial 结果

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
| `review` | 审查 manifest、必需模型、逐模型状态/blockers/报告与门槛结论 |
| `counterexamples` | 失败、不可用、阻塞及边界反例；无时显式为空列表 |

每个检查记录包含 `kind`、`status`、实际命令、开始时间、退出码与标准输出/错误内容；适用时记录耗时、`VERIFY_RUN_ID`、环境快照和日志路径。VM lifecycle 记录另含 URI、显式 VM 名、启动模式、镜像或内核/initramfs/cmdline、实际执行入口、采集结果与清理状态；direct 模式必须绑定 `kernel`、`initramfs`、`cmdline`、`kernel_sha256`、`initramfs_sha256`、manifest 路径与 `build_manifest_sha256`，缺少路径或合法 SHA-256 不可签署。image 模式记录客户机内命令；direct 模式记录三阶段退出码、汇总掩码、串口标记与 initramfs 构建来源，**不得声称执行了 `VERIFY_VM_COMMAND`**。资源身份不明、清理未 postcheck、部分清理、清理失败或结果未知时保持非通过。

证据必须绑定可追溯来源：`environment.git_head` 记录实际 Git HEAD，`git_head_status` 区分可取得与不可取得；`git_dirty` 与 `git_status_porcelain` 记录包括未跟踪文件在内的工作树状态；`environment.config_sha256` 是被消费配置原始字节的 SHA-256；`policy.sha256` 是对 `makefile_policy` 与 `evidence_policy` 组成的策略摘要按排序键规范 JSON 编码后的 SHA-256，同时保留策略原文。Git、配置或策略摘要不可取得时必须写明原因，不得签署“可复现通过”。dirty 工作树的结果只能绑定到这次实际文件集合，不能冒充干净 HEAD 的结果。

### 5.1 内部链接与外部绝对路径

`check_docs` 的扫描范围包括 `README.md`、`ROADMAP.md`、`GLOSSARY*.md`、`docs/**/*.md` 与 `harness/**/README.md`；行内/引用式链接、HTML `href`/`src` 和 `<...>` autolink 都纳入检查，fenced code 与行内代码作为示例数据排除。文档中的内部绝对链接若以当前仓库根路径开头，检查器必须映射到**当前仓库根**后校验，而不是依赖原机器的目录仍然存在；相对链接仍相对来源文件解析。参考 checkout、系统目录等外部绝对路径不属于仓库链接，必须单列为外部依赖/证据来源并计数，记录其可用性、版本与访问边界，不得当作当前仓库文件或可复现交付物。

每项结论必须区分**预期、实际结果、证据范围、未覆盖项**。四份独立审查各留下具名报告与批准状态；审查意见未关闭时，聚合状态不得签署为 `passed`。禁止跳过、伪报、复用不适用证据或把“已通知”当作验收。

## 6. 本轮完成边界

本基座交付验证编排、机器可读策略、Makefile 分域入口、测试与证据工具，以及可取得的真实 VM 证据。它不交付 Loimi 网络数据面、DHCP/DNS/PXE、代理、插件、管理产品或完整迁移能力。即使四类检查全部通过，也只能声明**工程/验证基座在其记录环境中通过**；[验收合同](acceptance.md)中的产品向量仍保持未执行，[路线图](../ROADMAP.md)的阶段状态不得据此提前完成。
