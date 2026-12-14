# R2 Rust/Aya map-in-map 双槽探针独立复审记录

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**四模型最终批准；map-in-map 双槽 primitive 真实 KVM 探针通过，R2 未完成。** 本记录保留初始发现、修复与最终批准状态；批准绑定 `map-findings-final` 候选，不把 primitive 探针通过外推为 G0–G2 全量 gate 或 R2 完成。工具链事实见[map-in-map 研究](./r2-map-in-map-toolchain.md)，当前运行证据见[真实 KVM 报告](./r2-map-in-map-run.md)。

## 1. 固定入口与当前证据

固定入口为 `make map-probe-build`、`make map-probe-clippy`、`make map-probe-test`、`make map-probe-inspect`、`make map-probe-vm`、`make map-probe-verify`。`make verify-all` 与 `scripts/verify-all.sh` 同时覆盖通用 `make verify`、TCX `make probe-verify` 和 map-in-map `make map-probe-verify`；`make verify` 本身不包含任一 Rust 探针。

修复后当前证据 run-id 为 **`map-findings-final`**：

- 串口：`artifacts/map-probe/map-findings-final-evidence/loimi-map-probe/serial.log`；
- lifecycle：`artifacts/map-probe/map-findings-final-lifecycle.json`，`status=passed`、三阶段退出码全 0、`LOIMI_VM_RESULT=0`、`postcheck=passed`、`partial_cleanup=false`；
- manifest：`artifacts/vm/map-initramfs-map-findings-final.img.manifest.json`，19 项 `sources`，并绑定 `object_sha256=8a4d8851239f9e36efa7ae79010315fc66e94687f325794b9dac356802654cf1` 与 `object_bytes=75952`；
- initramfs SHA-256：`ef359dbf618a31ff498fe52e256cbcb741356c90ab376e4d9f4c8d2105b812de`；客户机内核 `7.3.6-arch1-2`；URI `qemu:///session`；manifest `repository.head=983fac7aa3d50d2af9e22b5ce668e360d18ce253`、`dirty=true`。

旧 run-id `20261208T052207708523357` 与 `map-step5-final` 只保留为历史证据，不代表修复后候选。

## 2. 四模型初始审查

| 模型 | 独立上下文 | 初始 findings | 初始裁决 |
| --- | --- | --- | --- |
| `workbuddy/minimax-m4` | `map-review-minimax`，独立只读，未查看其他模型结论 | blocker 0 / major 5 / minor 8 | 暂不批准（changes requested） |
| `workbuddy/step-5` | `map-review-step5`，独立只读，未读取其他审查者结论 | blocker 0 / major 3 / minor 2 | 暂不批准；角色由固定分工指定，审查者自述无法核验底层模型标识 |
| `deepseek-official/deepseek-flash` | `map-review-flash`，独立只读，未与其他审查者交流或读取他人结论 | blocker 0 / major 3 / minor 5 | 初始批准（附修复条件） |
| `deepseek-official/deepseek-v4-pro` | `map-review-pro`，独立 session，未读他人结论 | blocker 0 / major 0 / minor 3 | 批准（仅适用于其审查候选） |

## 3. Findings 与修复

| 模型 | 发现 | 修复与关闭条件 |
| --- | --- | --- |
| MiniMax | M1：clean 未覆盖 `artifacts/map-probe/**`、map initramfs 与残留 receipt | `clean_verification` 扩展 map receipt 身份扫描与 map 资产清理；复审须验证孤儿域可清理且失败保留证据 |
| MiniMax | M2：manifest 漏绑 `loimi-probe-init/src/lib.rs`、工具链脚本及 crate manifests | 补齐全部构建输入和 object hash；测试校验必需集合与逐项哈希 |
| MiniMax | M3：`verify-all` 未含 map-probe，三份维护文档缺入口/证据/边界 | Makefile 追加 `map-probe-verify`；README、ROADMAP 与验证编排同步第二条探针 |
| MiniMax | M4：观察阶段失败 JSON 缺完整 schema 与 lifecycle 状态，且无测试 | 所有失败路径统一保留完整报告；补参数、inspect、观测失败路径测试 |
| MiniMax | M5：Rust 层零测试，inspect 的 inner 模板/多级/类型尺寸负向分支无覆盖 | 增加 Rust 单元测试，缺 BTF、多级嵌套、形状错误均失败关闭 |
| Step-5 | M1：inner map ID 由全系统 `loaded_maps()` 差集推断，不能证明归属 | 改为直接从所建 inner 的 `MapData::info()` 读取 ID，并断言 distinct |
| Step-5 | M2：detach 成功前即写 `attached=false/detached=true`；观测错误丢失 lifecycle | detach 成功后才更新状态；错误 JSON 保留完整报告 |
| Step-5 | M3：manifest 缺 crate manifests 与 `loimi-probe-init/src/lib.rs` | 同 MiniMax M2，按最终源码重算并重跑 KVM |
| Step-5 | m1：旧槽冻结只适用于静默观测窗口 | 文档明确不证明并发旧 reader 可见性或原子配置切换 |
| Step-5 | m2：当前有效证据指向旧 run-id | 以 `map-findings-final` 为唯一当前证据，旧证据标历史 |
| Flash | M1：map-probe 不在聚合入口，文档缺第二条探针 | 同 MiniMax M3 |
| Flash | M2：clean 不覆盖 map-probe 产物 | 同 MiniMax M1 |
| Flash | M3：object SHA-256 未跨 manifest、receipt、lifecycle、CLI 绑定 | manifest 写入 object hash/bytes，helper 传播到 receipt/summary，测试核对解包对象与各层一致 |
| Flash | m4/m5：`MAP_PROBE_REQUIRE_BUILD` 是死旋钮；打包用 `assert` 校验子进程 | 最终复审核对显式 build gate 与 `-O` 下仍失败关闭 |
| Flash | m6/m8：阈值失败返回裸 JSON；`run --expect-sha256` 被忽略 | 完整失败 schema；`run` 消费 `--expect-sha256`，不符在 kernel 副作用前失败 |
| Flash | m7：工具链研究无入链 | README 增加工具链研究链接 |
| V4 Pro | m1：研究代码与交付代码的 slot guard、verifier 指令数不同 | 保留为研究/交付差异说明；以交付源码与实测为准 |
| V4 Pro | m2：`loaded_maps()` 差集依赖单租户串行 VM | 随 Step-5 M1 改为直接句柄身份，消除并发误归属 |
| V4 Pro | m3：initramfs 固定 work 目录不支持并发构建 | 验证流程保持串行；最终修复采用 run-id 隔离工作目录 |

实现者报告 `make map-probe-verify`（Clippy、Rust/CLI-Make 测试、inspect、真实 KVM 与 3 项 VM evidence 检查）、`make verify-static`（99 tests）和 `make verify-build` 均退出 0；四模型随后对最终候选逐项复验，结论见下节。最终签署依据是独立复核与证据，不是实现者自述。

## 4. 最终 delta 复审与批准

**已完成。** 四模型均对最终源码与 `map-findings-final` 证据给出批准，最终 `blockers=0`、无未关闭 major。MiniMax 与 Flash 保留非阻断 minor/N 项，均在批准中明确披露；这些残留不提升证据范围。

MiniMax 已最终批准：5/5 major 关闭；其 minor 中 m2–m5、m8 关闭，m1 部分关闭（inner 身份直接读取且装槽身份一致）。仍有 5 项非阻断 minor：m1 残余（未断言 `program_info.map_ids` 含 outer ID、未断言 verifier 指令数、无 `query_tcx` 回查、仅输出 CPU 总和、无 `--slot`）、m6（初始报告 `detached:true`）、m7（`git diff --check` 不覆盖未跟踪文件）及新增 N1（`MAP_PROBE_REQUIRE_BUILD` 成为死旋钮，构建依赖已保证测试先构建）。其复跑格式、Clippy、map-probe 测试/inspect、static（99 tests）与 build 均退出 0，并复算最终 KVM 证据零漂移。

Step-5 已最终批准：初始 blocker 0 / major 3 / minor 2 全部关闭，最终 blocker 0 / major 0 / minor 0。独立复验格式、diff、Clippy、map-probe 测试（Rust 11 + CLI/Make 11）、inspect、static（99 tests）、build 与最终 VM tests 3/3 均通过；解包 object hash 与 manifest、receipt、lifecycle、串口一致。批准仅绑定最终候选，不外推并发、CO-RE 或 R2 完成。

V4 Pro 已最终批准：三条 minor 全部关闭，最终 blocker 0 / major 0 / minor 0。交付 eBPF 含 slot 边界守卫，inner ID 改直接句柄身份，构建 work 目录按 run-id 隔离且存在即失败关闭；格式、Clippy、map-probe 测试/inspect、static（99 tests）与 build 均通过，并复核 `map-findings-final` 的串口、清理与跨层 object hash。批准仅绑定最终候选。

Flash 已最终批准：初始 blocker 0 / major 3 / minor 5；3 major 全关闭，4 minor 关闭、1 minor（`MAP_PROBE_REQUIRE_BUILD` 死旋钮）部分关闭。独立复现 clean 删除全部 map 资产并在失败时保留证据；逐层复算 manifest、summary、receipt、本地 object 与解包 object 的 SHA-256/bytes 全一致。格式、Clippy、map-probe 测试（Python 11/11）、inspect、static（99 tests）、build 与全量 99 项 unittest 均通过。非阻断残留为 N1 死旋钮、N2 `map-probe-toolchain` 未列入 `.PHONY`、N3 map VM 脚本未透传 `VERIFY_VM_DRY_RUN` 且未用 `exec`；均不影响真实 KVM 证据。

| 模型 | 最终状态 |
| --- | --- |
| `workbuddy/minimax-m4` | **批准**；0 blocker / 0 未关闭 major；残留 5 项非阻断 minor |
| `workbuddy/step-5` | **批准**；最终 blocker 0 / major 0 / minor 0；初始 0/3/2 全部关闭 |
| `deepseek-official/deepseek-flash` | **批准**；0 blocker / 0 未关闭 major；3 major 全关闭，4 minor 关闭、1 minor 部分关闭，另有 2 项非阻断卫生残留 |
| `deepseek-official/deepseek-v4-pro` | **批准**；最终 blocker 0 / major 0 / minor 0；三条 minor 全部关闭 |

最终关闭条件：

1. 四模型均给出对同一最终候选的具名结论，`blockers=0` 且无未关闭 major；
2. `make map-probe-clippy`、`make map-probe-test`、`make map-probe-inspect` 与真实 `make map-probe-vm` 通过；
3. negative control、双槽切换和 detach 正对照均符合断言，清理 postcheck 通过；
4. 失败路径保持完整 schema，inner map 身份直接可证，manifest 绑定全部真实构建输入；
5. 文档只声明当前 run-id 的 primitive 证据，不声明生产代际语义、跨内核 CO-RE、并发或 R2 完成。

## 5. 证据边界

- 仅验证记录环境中的 `ArrayOfMaps<PerCpuArray<u64,1>,2>`、TCX ingress、双槽计数切换与 detach 冻结。
- 未证明配置 reload 原子性、并发旧 reader 可见性、旧 inner map 回收安全、其他 TC 挂载点或完整产品数据面。
- 当前对象没有实际 CO-RE relocation，不证明跨内核版本/BTF 可移植性。
- timer/loop/tailcall、至少两种 BTF 布局及 R2 其他并行分支仍未完成；两条探针通过不等于 G0–G2 全量 gate 或 R2 整体完成。
