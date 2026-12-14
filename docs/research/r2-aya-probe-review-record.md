# R2 Rust/Aya TC 探针独立复审记录

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**四模型最终批准；首条 R2 工具链/TC 探针通过。** 本记录保留复审发现、修复与最终裁决，不把探针通过外推为完整 G0–G6 或 R2 完成。技术事实见[Aya 工具链实测](./r2-aya-toolchain.md)，当前运行证据见[真实 KVM 报告](./r2-aya-tc-probe-run.md)。

## 1. 模型与轮次

| 模型 | 独立上下文 | 最终裁决 |
| --- | --- | --- |
| `workbuddy/minimax-m4` | `r2-review-minimax` | approved；0 blocker / 0 major |
| `workbuddy/step-5` | `r2-review-step5` | approved；0 blocker / 0 major / 0 minor |
| `deepseek-official/deepseek-flash` | `r2-review-flash` | approved；0 blocker；剩余文档合同问题已同步修复 |
| `deepseek-official/deepseek-v4-pro` | `r2-review-pro` | approved；0 blocker / 0 major |

四轮审查均读取源码、构建产物、manifest/receipt、串口与清理状态，并实际运行格式、Clippy、测试、产物检查和真实 KVM。实现者与审查者使用不同上下文；审查期间产生的并发编辑已在各轮结论中披露，最终 `final-no-drift` 证据消除了源码漂移。

## 2. 关键发现与关闭

| 主题 | 发现 | 最终处置与证据 |
| --- | --- | --- |
| 流量因果 | 初版 ping 本机地址，计数来自 IPv6 ND 噪声 | 独立 netns + veth peer 跨接口 ping；阴性 `delta=0` 必须失败，阳性 `delta=47` 通过 |
| detach 语义 | 仅睡眠读计数，不能排除流量已停止 | detach 后在 `loimi-probe-ns` 内真实 ping，`1/1 received`，同时 `post_detach_delta=0` |
| 构建回归 | 根 workspace 让 host `cargo check` 编译 no_std eBPF 失败 | dev/release `panic=abort`；host 与 bpfel Clippy 分离；`make verify-build` 通过 |
| guest 基座 | 新测试需要 rsync，guest 无 cargo | generic guest 增加 rsync；guest build 明确 `engineering_foundation_guest`、cargo `not_run`、`product_compiled=false` |
| 证据绑定 | 固定镜像路径覆盖历史证据；receipt 源绑定不足 | run-id 镜像；manifest 16 项 sources + receipt 18 项 build_sources；`probe_vm_test` 逐项重算当前文件哈希 |
| 失败关闭 | probe 测试可被 generic static 跳过 | 测试改名并移出 generic discover；`make probe-test` 强制工具链，19 项无 skip |
| 清理 | 旧 probe state/evidence/镜像不在 clean 范围 | `clean_verification` 按 receipt 身份清理并覆盖旧布局；失败保留证据 |
| 一键入口 | `scripts/verify-all.sh` 与 `make verify-all` 范围不一致 | 脚本改为 `exec make verify-all`；generic verify 后执行 probe clippy/test/inspect/vm |
| 工具链 | 缓存未绑定 rustc，linker 版本未校验 | `.rustc-version` 校验；强制 `bpf-linker 0.13.0`；版本不符失败 |
| 文档 | 多轮历史结论并存 | 运行报告重写为单一 `final-no-drift` 当前证据；ROADMAP 明确探针通过但 R2 未完成 |

## 3. 当前证据边界

- 仅验证本机 `7.3.6-arch1-2`、TCX ingress、单 `PerCpuArray<u64,1>` 计数探针。
- Rust 产物 `core_relocations=false`；本探针不依赖 CO-RE，不证明跨内核 CO-RE 可移植性。
- 未验证 map-in-map、timer/callback、loop、tail call、socket assign/release、reuseport/migrate、sk_skb、TCX/classic 全矩阵、双栈 TCP/UDP/ICMP、NAT、回程、热更新与性能。
- `make verify-all` 的 generic VM 只验证工程基座；真实 Rust/eBPF 产物由 `probe-verify` 单独构建和检查。
