# R2 Rust/Aya bpf_timer 回调探针独立复审记录

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**四模型最终批准；timer callback/cancel/re-arm/failure cleanup primitive 真实 KVM 探针通过，R2 未完成。** 批准绑定 `timer-step5-final-kvm-1` 候选，不把 primitive 探针通过外推为 G0–G2 全量 gate 或 R2 完成。 本记录保留四模型 findings、修复处置与最终批准状态；在最终批准前，不把 primitive 通过外推为 G0–G2 全量 gate 或 R2 完成。API 与工具链事实见[bpf_timer 研究](./r2-bpf-timer-toolchain.md)，运行证据见[真实 KVM 报告](./r2-bpf-timer-run.md)。

## 1. 固定入口与当前证据

固定入口为 `make timer-probe-build`、`make timer-probe-clippy`、`make timer-probe-test`、`make timer-probe-inspect`、`make timer-probe-vm`、`make timer-probe-verify`。完整聚合合同要求 `make verify-all` 与 `scripts/verify-all.sh` 同时覆盖通用 `make verify`、TCX `make probe-verify`、map-in-map `make map-probe-verify` 和 timer `make timer-probe-verify`；`make verify` 本身不包含任一 Rust 探针。GNU make 合并同名目标的 prerequisites；`make -n verify-all` 已确认实际顺序包含 generic verify → probe-verify → map-probe-verify → timer-probe-verify。该 dry-run 只证明入口编排，不代替各项目标的实际执行证据。

当前 primitive 真实 KVM 证据 run-id 为 **`timer-step5-final-kvm-1`**：`make timer-probe-vm` 退出 0，`tests/timer_probe_vm_test.py` 3/3 通过；串口记录未初始化 Δ0、arm control=2、500ms 增长 50 ticks、cancel ≥800ms Δ0、re-arm 后再增长 50 ticks、再次 freeze Δ0、arm 后 injected failure 的 failure cleanup Δ0（恰一个失败报告、真实控制流量 generated=true、CONTROL stopped ACK=3）及 detach 后 Δ0，三阶段退出码与 `LOIMI_VM_RESULT` 均为 0。object SHA-256 为 `947010fecfc9152aa5b2fc0c1e5b96d401d5941d242cdd3e8655e3694c5d17ac`、82,632 字节；packed/source/manifest/receipt/serial 各层哈希与字节数一致，`verified_instruction_count=61`。证据路径为 `artifacts/timer-probe/timer-step5-final-kvm-1-lifecycle.json` 与 `artifacts/timer-probe/timer-step5-final-kvm-1-evidence/loimi-timer-probe/serial.log`；环境仍为 `qemu:///session`、客户机内核 `7.3.6-arch1-2`。

旧 run-id `20261208T084045623492800`（object `1753813f…`）与 `timer-findings-kvm-1`（object `3b8b242f…`）只保留为历史候选，不代表当前候选。三份旧候选批准不得自动转移到 `timer-step5-final-kvm-1`；四模型须对新候选重新给出最终批准。

## 2. 四模型初始审查

四模型必须在新的独立只读上下文中审查最终源码、diff、测试有效性和证据边界，不得相互读取结论。Step-5 与 Flash 的初检明确要求修复后复验，V4 Pro 对其直接终审候选批准；当前实现修复与 KVM 复验已完成，四模型正对 `timer-findings-kvm-1` 最终候选复验。任何模型对其旧候选的批准都不自动转移到修复后的新候选。

| 固定模型 | 审查角色 | 初始/直接终审 findings | 初始裁决 | 修复后最终裁决 |
| --- | --- | --- | --- | --- |
| `workbuddy/minimax-m4` | `timer-review-minimax` | blocker 1 / major 4 / minor 7 | 不批准（changes requested）；修复后尚未复验 | **批准**；绑定 `timer-step5-final-kvm-1` / `947010fe…`，0 blocker / 0 major / 10 非阻断 minor |
| `workbuddy/step-5` | `timer-review-step5` | blocker 0 / major 2 / minor 2 | 不批准；修复后尚未复验 | **批准**；绑定 `timer-step5-final-kvm-1` / `947010fe…`，0 blocker / 0 major / 4 minor |
| `deepseek-official/deepseek-flash` | `timer-review-flash` | blocker 1 / major 4 / minor 6 | REJECT；修复后尚未复验 | **批准**；绑定 `timer-step5-final-kvm-1` / `947010fe…`，0 blocker / 0 major / 4 minor |
| `deepseek-official/deepseek-v4-pro` | `timer-review-pro` | blocker 0 / major 0 / minor 5 | 批准（仅其直接终审候选） | **批准**；绑定 `timer-step5-final-kvm-1` / `947010fe…`，0 blocker / 0 major / 3 文档 minor |

## 3. Findings 与修复

以下为四模型返回的独立 findings。重复项合并记录，但保留各模型的级别与独立结论；**“修复已落地”不等于“已由原审查者关闭”**。实现者自述、编译通过或单次 KVM 通过均不能代替独立复验。

| 来源 | 发现 | 修复与待复验条件 |
| --- | --- | --- |
| MiniMax B1 / Flash B1 | `make clean` 不识别 timer receipt、initramfs、build 目录，可能返回 passed 却遗留域与证据 | cleaner 已扩展 timer 身份扫描与资产清理；复验须在隔离临时仓库验证孤儿域按 receipt 清理、失败保留证据、成功后无残留 |
| MiniMax M1 / Step-5 M1 / MiniMax m1 | 观测失败仅 detach、不显式 cancel；detach 不停 timer，失败时 timer 可能继续运行 | runner 失败路径补 stop/控制流量/冻结验证后再 detach；复验须覆盖 growth/stop/freeze 失败并确认冻结与清理 |
| MiniMax M2 / Step-5 M2 / Flash M1 / V4 Pro m1 | 周期增长只断言 delta>0，`expected_ticks` 未参与判断 | 按 elapsed 计算 expected 并执行上下界容差；复验须确认慢速、单次触发与失控增长均不能误通过 |
| MiniMax M3 / Step-5 m1 / V4 Pro m2 | inspect 未完整证明 timer offset=0/size=16/struct size=24、callback 参数/返回类型或 `returns_zero` 指令 | 补 BTF/指令静态断言与负向测试；复验须用变异对象确认错误布局、参数、非零返回和缺自续期均失败关闭 |
| Step-5 m2 / V4 Pro m3 | 未自动覆盖 cancel 后重新 arm 并恢复 ticks 增长 | 补恢复路径测试；复验须区分代码路径覆盖与真实 KVM 证据，未在 KVM 重 arm 时不得宣称已验证 |
| MiniMax M4 / Flash M3 | 维护文档仍写两条探针/三层，timer 入口与证据缺失 | 本任务同步 README、ROADMAP、验证编排与复审记录；`make verify-docs` 须复跑通过 |
| Flash M2 | 镜像内 object 未直接回显哈希，工作区对象与 manifest 一致不直接证明镜像内容 | 镜像内回显并校验 object hash；复验须核对镜像解包对象与 manifest/receipt/lifecycle/串口一致 |
| Flash M4 | init 标记取值与退出码语义不完全一致 | 统一标记退出码语义；复验须确认 negative/positive/inspect 各路径均失败关闭且报告完整 |
| MiniMax m2 / Flash m5 | helper 返回码被丢弃、CONTROL=2 无条件写入；ticks offset 硬编码 | 最终候选由 inspect 结果提供 ticks offset，并注释 helper 返回码丢弃的边界；行为 oracle 为 ticks 增长/冻结，未逐 helper 记录返回码，仍作为非阻断残留 |
| MiniMax m4 | 三态 CONTROL 在 arm 后写 2，存在并发 stop 被覆盖的 TOCTOU | 调整边沿消费顺序或明确并发边界；复验不得外推未测并发安全 |
| MiniMax m5 / Flash m6 | negative control 依赖精确 stage 且可能受杂散包影响；VM 报告只取首个失败记录 | 稳定负控环境并断言失败报告数量；复验须确认假失败可诊断、缺报告不通过 |
| MiniMax m6 | 历史证据目录、错名 initramfs 与 build 残留未标注 | 区分当前/历史证据并解释或清理残留；复验不得把旧 run 当最终候选 |
| MiniMax m7 / Flash m1 | `TIMER_PROBE_REQUIRE_BUILD=1` 是测试不读取的死旋钮 | 消费该变量或移除无效约定；复验须确认 build gate 行为与文档一致 |
| Flash m2 | `inspect` 静默接受 run-only 参数 | 与 plan 一致拒绝不适用参数；复验须覆盖参数负向 |
| Flash m3 | build work 目录存在即失败且残留无清理提示 | 增加失败诊断与安全清理路径；不得删除外来或身份不明目录 |
| Flash m4 | license 符号名与两侧 `TimerValue` 字段名不一致 | 统一命名或补机械一致性检查，避免布局漂移 |
| Flash m6 / V4 Pro m4 | 运行报告与工具链研究的 verifier 指令数/代码变体差异未解释；VM 测试入口层级易误读 | 文档明确研究代码与交付对象差异，并写清 VM evidence 测试需由固定入口串联 |
| V4 Pro m5 | `verify-all` 三次重复执行 workspace test | 作为非阻断冗余记录；不得以减少测试换通过 |

MiniMax 初检实跑格式、Clippy、timer 测试、inspect、static（99 tests）、build 与旧 KVM evidence 回放 3/3 均通过，但据此仍不批准。Step-5 初检同样实跑格式、Clippy、timer 测试（Rust 15 + Python 11）、inspect、static、build、diff check 与旧证据回放 3/3 均通过。Flash 初检实跑格式、Clippy、timer 测试、inspect、static、build、diff check 与旧证据回放 3/3 均通过，并在隔离临时仓库复现 cleaner 遗漏。V4 Pro 对其直接终审候选给出批准，但保留上述非阻断 minor；该批准只绑定其审查快照，不自动适用于后续修复候选。

## 4. 最终批准

**已齐备。** 四模型均对 `timer-step5-final-kvm-1` / object `947010fecfc9152aa5b2fc0c1e5b96d401d5941d242cdd3e8655e3694c5d17ac` 给出具名批准，`blockers=0` 且无未关闭 major；MiniMax 的 run 报告旧候选条件已随文档更新满足。残留均为已披露的非阻断 minor，不提升证据范围。以下旧候选结论仅作审查历史，不追溯批准新候选。

| 模型 | 最终状态 |
| --- | --- |
| `workbuddy/minimax-m4` | **批准**；0 blocker / 0 major / 10 非阻断 minor |
| `workbuddy/step-5` | **批准**；0 blocker / 0 major / 4 minor |
| `deepseek-official/deepseek-flash` | **批准**；0 blocker / 0 major / 4 minor |
| `deepseek-official/deepseek-v4-pro` | **批准**；0 blocker / 0 major / 3 文档 minor |

最终关闭条件均已满足：四模型对同一最终候选给出具名结论；修复后格式、Clippy、测试、inspect、static、build 通过；真实 KVM 的周期增长、cancel/re-arm 冻结、arm 后失败的真实控制流量 stop ACK cleanup、detach 后计数及清理 postcheck 符合断言；packed object 哈希跨层一致；文档只声明当前候选的 primitive 证据，不声明生产周期刷新、reload、多 timer 抖动、并发、跨内核 CO-RE、G0–G2 全量 gate 或 R2 完成。最终 `make verify-docs` 通过：111 份文档、1419 个链接、0 broken；`git diff --check` 通过。

### 新候选 `timer-step5-final-kvm-1` 最终复验

V4 Pro 已 fresh-context 批准绑定 object `947010fecfc9152aa5b2fc0c1e5b96d401d5941d242cdd3e8655e3694c5d17ac`/82,632B，0 blocker / 0 major / 3 文档 minor。它独立确认 ticks `u64`/size 8、callback 参数绑定 map value BTF type id/24B 布局、无 traffic 时 cleanup 报错、arm 后真实控制流量触发 injected failure、CONTROL=3 stop ACK 后才 freeze/detach 均关闭 Step-5 三 major；五层哈希与 19 项 sources 零漂移。格式、diff、Clippy、timer 测试（Rust 12 + Python 12）、inspect（verified 61）、static 与 build 均退出 0。三条文档 minor 为 run 报告仍指向旧候选、复审记录旧 run-id、55→61 指令差异未解释；其中复审记录旧 run-id 已在本任务修正，其余需 run 报告同步。

Flash 已最终批准新候选 `timer-step5-final-kvm-1` / object `947010fe…`，0 blocker / 0 major / 4 非阻断 minor，替代其旧候选批准。其 fresh-context 复跑格式、diff、Clippy、timer 测试（Rust 12 + Python 12）、inspect、static、build、VM tests 3/3、全量 unittest 102 项与 cleaner 11 项均通过；独立确认三条新 major、cleaner、周期、packed hash、init 标记与文档入口均关闭。五层哈希一致；manifest SHA-256 `29f15895d2f929e318227788b7eb3e519f7d8a90654c76fb8250342240765f91`，initramfs 37,284,669B/SHA-256 `2d99840da2b8faba20eb21ceca53d93dee168f17f79d5bdf203b17d6816ea976`，domain `3bd825ba-ca7e-47a6-9e65-779e66bf9e6f`；negative 为 arm 后 injected failure、真实 7 包、ACK=3、Δ0/800ms，恰一个失败报告。残留为 build gate 死旋钮、`--traffic-target` usage 仍写可选、detach refused 分支缺测试且 RAII 仍拆链、两侧字段名/BTF payload 可读性。批准不外推到生产周期刷新、reload、多 timer 抖动、跨内核 CO-RE、其他挂载点、并发、G0–G2 全量 gate 或 R2 完成。

Step-5 已最终批准新候选 `timer-step5-final-kvm-1` / object `947010fe…`，0 blocker / 0 major / 4 minor。其独立确认 ticks INT/u64/size8、callback 绑定 map value BTF type id/24B 布局、cleanup 必须真实控制流量 + ACK=3 + ≥800ms Δ0 后才 detach；KVM positive growth/re-arm/两次 freeze/post-detach 与 negative injected failure 均符合断言，VM tests 3/3。格式、Clippy、timer 测试（Rust 25 + Python 12）、inspect、static（102 tests）、build、diff check 均通过。残留为 cleanup 失败文案未区分 RAII teardown、`take_link` 失败状态、BTF parser 缺 FLOAT/TYPE_TAG、inspect 缺端到端 BTF 篡改测试及 ticks signed bit 检查。

MiniMax 第三轮复验起初给出有条件批准，0 blocker / 1 文档 major / 9 minor；短文档复核确认唯一 major 关闭，最终升级为批准（0 blocker / 0 major / 10 非阻断 minor），绑定同一新候选。它独立确认 cleaner、周期容差、re-arm、ticks/callback BTF、五层 packed hash、真实控制流量与 ACK=3 cleanup 均通过；唯一 major 曾是 `r2-bpf-timer-run.md` 仍指向旧候选；该报告已更新到 `timer-step5-final-kvm-1`，Lead 确认条件满足，无未关闭 major。其 10 项非阻断 minor 包括 timer 成员类型名未校验、stop/rearm_stop 未记 ACK、ACK 只证明已尝试 cancel、状态 3 后重试策略、极短 wait 容差冲突、TOCTOU/helper 返回码、死旋钮/历史产物、旧无流量负控移除、注入参数报告不显著，以及 run 报告未直接解释 61 与研究 69 条指令差异。

### 旧候选 `timer-findings-kvm-1` 复验历史

V4 Pro 最终批准绑定 `timer-findings-kvm-1` 与 object `3b8b242f02d7060eae7f204d319baa4c4a8b05ef415432cd5e74b971748045bc`/81,384B；独立核对工作区对象、manifest `packed_object_sha256`、receipt、serial 五层哈希一致、零漂移。其复跑 `git diff --check`、`cargo fmt --all -- --check`、timer clippy/test（Rust 9 + Python 12）/inspect、static（99 tests）、build 均退出 0。五条 minor 中周期容差、完整 callback/布局检查、真实 KVM re-arm 与 failure cleanup、冗余 workspace test 处置已关闭；保留一项非阻断文档残留：`r2-bpf-timer-run.md` 尚未直接解释交付对象 verified 55 与研究 §4.2 的 69 条指令差异。

Flash 最终批准绑定 `timer-findings-kvm-1` 与同一 object，0 blocker / 0 major / 3 非阻断 minor。其 fresh-context 复跑格式、diff、Clippy、timer 测试（Rust 9 + Python 12）、inspect、static、build、VM tests 3/3、全量 unittest 102 项与 cleaner 11 项均通过；独立复现 cleaner 按 receipt 身份 down、删除 timer 资产并保留无关 evidence，确认 packed hash、周期容差、镜像对象绑定、init 标记、inspect 参数拒绝与单一失败报告均关闭。残留为 `TIMER_PROBE_REQUIRE_BUILD` 死旋钮未修、build work 目录存在即失败仍无明确提示、两侧 `TimerValue` 字段名未统一。其批准不外推到生产周期刷新、reload、多 timer 抖动、跨内核 CO-RE、其他挂载点、并发、G0–G2 全量 gate 或 R2 完成。

MiniMax 最终批准绑定同一候选，0 blocker / 0 major / 9 非阻断 minor。其复跑格式、diff、Clippy、timer 测试（Rust 9 + Python 12）、inspect、static（111 文档/1418 链接/0 broken）、build、cleaner 11/11 与最终 VM tests 3/3 均通过；旧证据回放因 object 漂移正确失败。它从 initramfs 解包重算 packed object 哈希五层一致，独立复现 timer receipt 按身份 down 与资产清理，确认 failure cleanup、周期容差、inspect 负向、re-arm 和 packed hash 关闭。残留为：detach 报告未直接写明“已先 cancel”、inspect 未校验 timer 类型名及部分 callback 负向、CLI plan 字段清单过期、极短 wait 与容差下限冲突、helper 返回码仍未逐项记录、三态 TOCTOU 未变、负控仍怕杂散包、历史产物未全标注及 `TIMER_PROBE_REQUIRE_BUILD` 死约定。该复验在同一会话完成，非严格 fresh context；批准只绑定当前源码与 `timer-findings-kvm-1`，后续源码或证据变化须重新复验。

Step-5 在新独立上下文中对 `timer-findings-kvm-1` 复验后仍不批准（0 blocker / 3 major / 2 minor）：inspect 未解析 ticks 类型/大小；callback `TimerValue` 未绑定 map value BTF type id/布局，且缺 `validate_callback_types` 负向测试；`failure_cleanup` 在无 traffic target 时只 sleep，未证明 stop 包发生，arm 后失败仍可能未 cancel 即 detach。minor 为 `take_link` 失败状态与显式 detach、BTF parser 缺 FLOAT/TYPE_TAG。其格式、Clippy、测试（Rust 22 + Python 12）、inspect、static（102 tests）、build 与 VM tests 3/3 虽通过，但行为断言不足，不能据命令全绿批准。此裁决要求再次修复与重新生成 KVM 证据。

## 5. 证据边界

- 仅验证记录环境中的 `bpf_timer` 未初始化、arm、callback 自续期增长、cancel 冻结与 detach 后计数不变。
- 未证明生产周期刷新一致性、配置 reload 交互、多 timer 调度抖动、其他挂载点、并发或完整产品数据面。
- 当前对象没有实际 CO-RE relocation，不证明跨内核版本/BTF 可移植性。
- loop/tailcall、至少两种 BTF 布局及 R2 其他并行分支仍未完成；三条 primitive 探针通过不等于 G0–G2 全量 gate 或 R2 整体完成。
