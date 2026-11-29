# 全 Rust 网络数据面：源码证据、迁移 seam 与验收 gates

状态：设计研究，未编译、未运行内核探针、未编写 demo、未验证性能。研究日期：2026-11-16。源码研究为共享 task-3；task-12/16 修订架构建议，task-20 全文审计证据边界及合同，参考仓库保持只读。

本次架构修订遵循 [模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)与[领域语言地图](</home/vcup/projects/loimi/GLOSSARY-MAP.md>)：模型自治，通过具名值和入口/connector adapter 协作，不共享全局 Client、Policy 或 Generation。模型拆分与任意协议扩展是对旧提案的有意纠正，不是源码事实变化。全文审计又明确了 Rust 构件边界、承载表示、内核退休证据及 offload 失败切换条件；这些是合同修正，不冒充等义压缩。既有源码证据、风险及 G0–G6 验收目标保留，新 interface 和探针均未实现或执行。

## 结论与约束

Loimi 自有程序源码全部采用 Rust，**包括 eBPF**。保留 Landscape 的 C BPF object、在 Rust loader 下装载上游 C object、用 Go dae 作为最终用户态，都不能满足要求。目标仍是完整网关、透明代理及后续应用插件，不能用一个 TC/XDP 转发示例或代理 MVP 代替全部能力。依据是已确认的 [requirements](</home/vcup/projects/loimi/docs/requirements.md>)、[ADR 0002](</home/vcup/projects/loimi/docs/adr/0002-rust-source-and-reference-reuse.md>)；本文细化 [design](</home/vcup/projects/loimi/docs/design.md>) 的数据面部分，完整覆盖目标和待补索引由 [capability matrix](</home/vcup/projects/loimi/docs/capability-matrix.md>) 管理，不声称已穷尽接口或验证行为。

构件审计区分 Loimi 自有/生成程序、基准程序、第三方库、系统及构建工具。Rust FFI 不是 C 源码，但 Rust wrapper、vendor 路径或嵌入预编译 C BPF 均不改变产品实现来源；不能借依赖名义保留被排除的 C/Go 数据面。全部自有程序含管理/UI、各协议和应用插件须 Rust；第三方依赖语言与链接关系另行登记，不能从“全 Rust”推导 Linux/LLVM 等依赖也均为 Rust。[ADR 0002](</home/vcup/projects/loimi/docs/adr/0002-rust-source-and-reference-reuse.md>)记录这一边界，不据此选定新的非 Rust 产品依赖。

建议以 **Rust eBPF + Aya Rust loader + 普通 maps 优先**作为待验证主方案。这里的“普通 maps”仍包括 LPM、map-in-map、PROG_ARRAY、SOCKMAP/SOCKHASH；不是去掉网关、DNS、进程规则、offload 或热更新。上游内在算法可以改写，外部语义、配置表达力、默认行为、故障恢复和效率目标分别验收。

用户进一步明确：不适应需求的上游 crate 应更新，采用 **upstream-first**。所选路径确实需要的通用 loader、typed-map、BTF、TCX 或工具链缺口应在对应上游修复并增加回归测试；Loimi 不长期维护独立 loader 来绕过缺陷。普通 maps 可满足行为与效率时无需保留 arena 算法；确需 arena 或 CO-RE 时则推进相应上游能力，不删功能。本文仅规划这些工作，不提交上游修改；未来需要改参考源码时使用 `.scratch/extra-src` 副本。

有四项不能提前宣布可行：

1. **Rust 原生 CO-RE 产物链。** Aya loader 支持消费 CO-RE，不等于普通 Rust 字段访问会生成重定位。官方文档明确区分两者，原生编译器支持仍在开发；官方给出的 C shim 路径不符合本项目自有源码要求。[A1]
2. **Arena。** 本地 Landscape 生产 WAN dispatch 使用共享 arena；检查的 Aya 固定源码将 ARENA 映射为 `Map::Unsupported`。这证明没有可直接承诺的高层 arena 路径，不证明 Rust 永远不能实现 arena，也不证明原始 map syscall 一定失败。Rust 地址空间/ELF/loader/JIT 全链尚未验证，应先评估 LPM/hash 等价方案。[L2] [L3] [A2]
3. **NAT timer 与并发。** 已见 Aya 的 timer helper 和 `bpf_timer` Rust bindings，但 map-value BTF、回调重定位、verifier 接受以及跨代 timer 生命周期必须单独验证；不能把 bindings 存在当作可用实现。[L5] [L6] [A5]
4. **切换与回收。** 保留连接状态、切换策略和销毁旧程序是不同操作。Landscape 的两半 arena 使用 2ms grace；dae 源码明确承认尚无覆盖旧 TC invocation 的已证明 kernel grace period。Rust 重实现必须补足此合同，不能照抄延时后称为原子热更新。[L4] [D5]

## 1. 固定证据基线

| 来源 | 本轮读取的身份 | 证据范围与限制 |
| --- | --- | --- |
| 本地 Landscape | `/home/vcup/projects/landscape`，HEAD `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；origin `https://github.com/ThisSeanZhang/landscape.git`；`git status --short` 无输出 | 读取 C BPF、Rust runtime/build/maps/traits；目录内未发现 AGENTS.md；未构建或运行 |
| 本地 dae | `/home/vcup/projects/dae`，HEAD `460cec77f4365abfd9ea6fae04b66466dd4861cb`；origin `https://github.com/daeuniverse/dae.git`；`git status --short` 无输出 | 两个 headers submodule 均未初始化，gitlink 为 `56937c66784879fe5e2ff89db5bc05aa061d594c`；核心 C/Go 文件可读，不能把本轮当成可重现构建验证；目录内未发现 AGENTS.md |
| Aya 源码 | GitHub `aya-rs/aya` main 在读取时解析到 `cbda27857dbcb91dd5a53bedf807427bae6c0a64` | 通过 GitHub Contents API 只读取正文，引用固定 commit。该树 manifest 写 `aya=0.16.0`、`aya-ebpf=0.3.0`，**不表示已选择发布版本或验证过这一组合**。[A8] |
| Aya 官方 book | 2026-11-16 获取；CO-RE 页面自述状态检查日为 2026-10-19 | 能证实文档所述生产者/消费者区别；不能替代锁定 rustc、LLVM、bpf-linker 后的产物验证。[A1] [A9] |

部分 docs.rs、docs.aya-rs.dev、raw.githubusercontent.com 和 kernel 文档抓取出现 DNS 错误；Aya 源码改由可访问的 GitHub Contents API 读取，并未将源码下载到仓库。引用的本地源文件均是上述 SHA 的只读工作树；第三方网页与注释是研究证据，不是本轮测试结果。首次研究时 Loimi 目录不含可用 Git repository，`git status` 返回 128；本文不将该历史结果当成当前仓库状态，也不声称当时有 Git diff 验证或初始化过仓库。

## 2. 本地代码实际上要求什么

### 2.1 Landscape：Rust 用户态不等于 Rust 内核实现

[构建脚本][L1] 使用 `libbpf_cargo::SkeletonBuilder` 收集 `.bpf.c`，要求 Clang 19+；[crate manifest][L0] 直接依赖 libbpf-rs/libbpf-sys，build-dependency 含 libbpf-cargo/vmlinux。整体搬入 `landscape-ebpf` 会继续携带 C datapath；仅把调用者换成 Rust 没有解决语言条件。

| 生产需求 | 实际源码证据 | Rust 迁移必须保留的行为 |
| --- | --- | --- |
| WAN dispatch：XDP 与 TC 共享查找表 | [XDP intro][L2] 声明 arena、解释 seed mmap 与 TC fd 复用；[TC intro][L2t] 使用相同表；[WAN trie][L3] 使用地址空间 1、两半表、IPv4/IPv6/PPP 编码 | IPv4 最长前缀；该 dispatch 的 IPv6 prefix64 语义；PPPoE `(ingress ifindex, session)` 隔离；首包前发布；miss/drop、广播/pass、外来 PPP session/pass 等分支不能一概简化成“未命中放行” |
| Arena 工具链约束 | [arena header][L3a] 明确 LLVM/Clang 版本条件、自定义 `BPF_ADDR_SPACE_CAST` asm、运行时索引问题；[runtime][L7] 提醒禁用 JIT 会导致 arena load 失败 | 如保留算法，Rust 地址空间表示、linker 重定位、mmap/fd 共享和目标架构 JIT 必须全验证。该 header 对 NAT arena 的注释不能代替实际生产路径证据 |
| TC/XDP 分阶段链 | [XDP stage][L8] 的 PROG_ARRAY 按来源方向与 IP family 分槽，替换前驱后释放 stage；[metadata][L9] 含 XDP→TC handoff、chain id、mark 与特殊 ctx accessor | tail-call 失败行为、阶段次序、最大路径深度；adjust_meta/pull/adjust_head 后重新获取指针；meta/`skb->cb` 的跨阶段布局与容量；不假定编译器自动保留 verifier 能理解的指针证明 |
| NAT4 状态与端口归还 | [NAT4 maps][L5] 的 QUEUE/HASH/ARRAY、generation、64-bit CAS 引用状态；[timer][L6] 负责报告、清理、queue retry、timer init/callback | 静态/动态映射、并发申请/释放、端口代际避免 ABA、report/backpressure、计时与重试；不是仅改包地址与 checksum |
| NAT6 timer | [NAT6 timer][L6v] 使用 `bpf_timer_init/set_callback/start`，维护过期与报告 | IPv6 对应状态机与完整回程要独立对照，不能由 NAT4 通过推导 |
| DNS/路由隔离与 cache | [flow6 maps][L10] 用 HASH_OF_MAPS→LRU_HASH/LPM_TRIE 按 flow 隔离；[maps orchestration][L11] 维护 shared pins、inner maps 与 cache | DNS 策略作用域、priority、缓存失效、inner-map 兼容性；不能用目标 IP 一个全局表吞并 per-flow 语义 |
| DNS socket dispatch | [reuseport 程序][L12] 使用 `sk_reuseport/migrate`、SOCKMAP、`bpf_sk_select_reuseport`，按 role 与 flow 编码选择 socket | UDP/DoH/plain TCP role 不串用；migrate attach type、监听生命周期、来源匹配与失败 drop 语义；Aya 某个高层 socket wrapper 不匹配时还要核查 raw helper/attach 合同 |
| 邻居学习 | [neigh kprobe][L13] 实际读取 neighbour/net_device 的内核字段；[Rust setting][L14] load 后尝试 attach，attach 失败可仅周期 netlink sync，周期 10s | 区分 load failure 与 attach fallback；ARP/IPv6、NUD、DAD 与收敛延迟。不能说“已有 fallback”就保证任意 BTF 缺失都可启动 |
| 单 owner 与 startup | [runtime][L7] 每 map-space 一个 owner；[map 初始化][L11] 区分 persistent/per-boot，某些 outer/cache 重建；`cleanup_pinned_maps` 当前数组长度是 0 | 冷启动、正常 reload、进程重启、整机重启、full stop 分开建模；不能从函数名推导 shutdown 真正删了 pins |

当前读取的生产 NAT4 使用普通 HASH/ARRAY/QUEUE；arena 的确证生产位置是 WAN dispatch。NAT arena benchmark 或公共 header 历史注释不能升级为“生产 NAT4 必须 arena”。这也说明应先提炼行为，再决定是否保留上游算法。[L5] [L2] [L3a]

### 2.2 dae：透明转发之外还有进程、offload 与 reload 合同

| 生产需求 | 实际源码证据 | Rust 迁移必须保留的行为 |
| --- | --- | --- |
| C/Go 生成与加载 | [control 的 bpf2go 指令][D0] 编译主 tproxy 和独立 direct_stats；[loader][D1] 注入 `.rodata` 变量、检查完整性、调整 map geometry、分 mandatory/offload 两次 load | Rust artifact manifest 必须记录可加载程序、map/variable ABI、默认值和可选性；不能加载一个同名 ELF 就认为行为相同 |
| TC LAN/WAN/L2/L3 及 namespace 接管 | [tproxy][D2] 定义多类 TC programs，SOCKMAP、`bpf_sk_assign`、socket lookup/release、redirect/redirect_peer；[TC hook set][D3] 管理 TCX/classic 模式和部分失败 | 双栈、TCP/UDP、原目标、self-capture 防护、双向 handoff、回程 ifindex/MAC/时效、接口重建；TCX continuation 与 classic action 语义要按挂点验证 |
| 路由与域名投影 | [tproxy][D2] ARRAY_OF_MAPS→LPM、两 slot rules/meta、`(slot, IP)` domain bitmap、`bpf_loop` 路由 | 保留组合规则、优先与否定、must/mark/outbound、route revision 与活跃 DNS 投影；Loop helper 绑定存在不保证复杂回调 verifier 通过 |
| cgroup 进程匹配 | [cgroup attach][D6] 实际使用 sock_create/release、connect4/6、sendmsg4/6；[进程名读取][D7] 读取 `task_struct.mm.arg_start`，再解析 argv，另有 comm fallback | cookie→pid/pname、删除、失败时保留 pid 的防循环行为；`comm` 和 argv 中 real command name 不可无条件视为等价 |
| CO-RE 的精确位置 | [tproxy 开头][D2] 禁用 vmlinux 隐式 preserve-access-index，仍保留显式 `BPF_CORE_READ`；[offload header][D8] 读取 sk_buff 的 head/tail/network_header/transport_header | packet/UAPI ctx 与内核私有结构分开。包含 bpf_core_read header 本身不证明每段都需要 CO-RE；这里有真实字段读取，确实不能硬编码跨内核布局 |
| live flow state 继承 | [FreshDatapathState][D4] 复用 conn_state/redirect_track/cookie_pid，map 容量变化延迟到 cold start；[routing epoch][D5] 准备、发布、回滚、旧代清理 | map ABI 相容但语义不相容也不能复用；策略更新不清空 live state；不能在旧 UDP/session owner 仍写入时释放句柄 |
| TCP relay 内核 offload | [setup][D6] 默认关，需 `DAE_ALLOW_TCP_SOCKMAP=1`，另有禁用与诊断开关；[sk_skb 程序][D7] 使用 fast_sock、pause、sent；[hook selector][D9] 检验 BTF function ABI/真实符号并处理 LTO inner function | 此非默认能力仍在全功能范围。保留 enabled/disabled/unavailable 的可见区别；引用 socket 释放、miss fallback、暂停保留 psock、背压、link refcount/reload 复用都需验收 |
| offload accounting | [hook selector][D9] 可能选 fentry outer 或 kprobe inner，当前 kprobe fallback 只支持 amd64；[offload 程序注释][D7] 明说 attach 成功不代表实际执行，重试计数有偏差 | 不盲目跨架构移植寄存器 ABI；慢读/大块数据/重复 retry 要验证计数和内核内存增长，不能靠 attach 成功认定 fuse 正常 |
| 独立 direct traffic metrics | [direct_stats][D10] 与主程序共享 conn_state ABI，独立 PERCPU_ARRAY 统计；[verifier tests][D11] 单独验证该 object | 避免主数据面通过而 observer 无法加载或读错状态；统计不能改变转发语义 |

这些是数据面硬需求，并非 dae 功能穷举。DNS upstream、协议出口、订阅、管理、网关 DHCP/PPPoE/VLAN 等用户态能力仍按全功能矩阵迁移，不能因本文聚焦 eBPF 将其删掉。

## 3. Rust 候选路线与真实支持程度

必须逐层记录：**Rust 源语言表达 → LLVM/bpf-linker 输出 → ELF/BTF/CO-RE → loader → 内核 verifier/JIT/helper/attach → 网络行为**。任一层成功都不能推导下一层成功。Aya 的 `no_std`、无普通堆/解栈、有限栈、unsafe kernel/packet 访问等约束意味着不能把普通 Rust 服务代码直接编译成 BPF。[A9]

### 已核查 Aya 树，不把版本名称当作证明

| 能力 | 固定源码/官方文档提供的证据 | 本项目尚需验证 |
| --- | --- | --- |
| HASH/LRU/PERCPU、ARRAY、LPM、QUEUE、RINGBUF、SOCKMAP/HASH、PROG_ARRAY | userspace/eBPF map exports 可见。[A2] [A3] | 具体 key/value、flags、capacity、并发访问安全、pin/reuse 和目标 helper 许可 |
| map-in-map | 当前树 userspace 导出 ArrayOfMaps/HashOfMaps，eBPF `btf_maps` 亦有；不是声称任何旧 Aya release 都有。[A2] [A3] | inner template/flags/size、BTF `.maps` 产物、复用现存 FD、失效/切换、typed map value 与内核共享访问规则 |
| TC、TCX、XDP、cgroup sock/sock_addr、socket filter、sk_reuseport、sk_skb、fentry/kprobe | program exports 有对应入口；TC 实现提供明确 Netlink/TCX 模式与 order。[A4] | 全部 attach subtype、replace/rollback、跨 netns 所有权、设备模式与实际包路径；TC 的 Auto/TCX attach 失败不会自动回退 netlink，不可沿用 dae fallback 假设 |
| tail call | ProgramArray 的 Rust `tail_call` helper 存在；其文档明确失败返回 caller、无法区分几类失败。[A6] | 与上游 static tail-call 的 codegen/性能区别、栈与链长、空 slot、错误类型、fallback、热替换顺序 |
| timer / loop / socket helpers | 生成 bindings 包含 timer init/callback/start/cancel、loop、sk_lookup、sk_assign；bindings 还有 `bpf_timer` 结构。[A5] | 正确 callback ABI、BTF type identity、callback subprogram relocation、允许的 program type、栈与 verifier 复杂度；尚无 Loimi 实测结果 |
| BTF 与 CO-RE loader | `aya-obj` 有 `relocate_btf`；官方描述 loader 支持 CO-RE。[A7] [A1] | Rust 端需要真实 relocation producer；仅 BTF 或 aya-tool 生成内核 struct 不能自动产生字段重定位 |
| Arena | `BPF_MAP_TYPE_ARENA` 在 enum conversion 出现，但 userspace `Map` 分支为 Unsupported；未在核查的 eBPF map exports 看到 arena adapter。[A2] [A3] | 不能从“有数字 33/枚举”推导 `.addr_space.1`、特殊 cast、arena mmap/relocation、跨 program 共享均支持；若保留需专门 Rust adapter/toolchain 工作 |

### 方案比较

| 路线 | 判断 | 取舍与退出条件 |
| --- | --- | --- |
| A. Rust eBPF + Aya；WAN dispatch 改普通 maps；内核字段读取有单独适配 | **优先验证** | 避开未经证明的 arena 地址空间链，保留完整行为。G1–G3 任一必需语义没有纯 Rust 路径即停在设计/探针阶段，不进入大规模功能移植 |
| B. 向 Aya/aya-obj/aya-ebpf 及必要工具链贡献 Rust 能力补齐 | A 遇到真实通用缺口时的必经路径 | 将缺口分配至正确上游，附独立最小复现、修复和跨内核回归；Loimi 消费锁定的修复版本。临时 patch 也保留上游提交关联与移除条件，不形成长期自有 loader |
| C. Rust eBPF ELF + libbpf-rs 装载 | 仅记录技术比较，**不作为当前选定或绕开上游修复的备用实施路线** | 第三方 libbpf 是 C 库，不能解决 Rust arena/CO-RE **生成**问题；原 C skeleton 也不能证明 Rust 产物兼容。优先修复所选 Aya 路线，当前不引入这一额外依赖取舍 |
| D. 保留/封装上游 C BPF 或 Go daemon | **排除为最终实现** | 可以作为只读行为基准或未来隔离测试 oracle；不成为产品备选退出方案 |

本轮没有锁定 rustc/nightly、LLVM、bpf-linker 组合，也没有安装工具链。正式实施先记录精确版本/commit、编译 flags、目标 CPU/架构、BTF hash、license string 与所有 artifact hash；LLVM 版本匹配和 BTF emission 依据官方说明，但最终以产物检查为准。[A1]

### 通用改进与 Loimi 领域策略的归属

下表是待验证后的工作归属，**不是已确认每项都有 bug，也不是已提交或已合并的上游修复**。

| 通用能力或缺口 | 首选上游归属与回归要求 | Loimi 保留的领域职责 |
| --- | --- | --- |
| map-in-map 创建/FD 复用/模板校验、typed map 安全 interface、pin 生命周期 | Aya/aya-obj/aya-ebpf 对应层；有效/无效 inner template、BTF map、共享访问和 FD/pin 生命周期回归 | 哪些 map 随策略换代、哪些连接状态保留、owner 与 schema manifest、拒绝 foreign object 的策略 |
| arena typed interface、mmap/section/relocation | 如普通 maps 无法满足已冻结目标，再向 Aya/aya-obj 提出通用支持；跨程序共享和失败清理回归 | WAN key 编码、root 分派、配置语义和性能预算；不把 WAN trie 写进 Aya |
| BTF 字段路径/类型/位域解析、可审查的 load-time 常量注入 | 优先复用 Aya/aya-obj 已有 interface；缺失能力在上游补齐，含缺字段、类型错配、不同布局、大小端回归 | 声明要读哪些 task/sk_buff/neighbour 事实、功能不可用时的产品语义；不保留私有 BTF loader |
| timer/loop callback、BTF 类型及 Rust ELF codegen | 先定位 aya-ebpf wrapper、aya-obj relocation、bpf-linker 或 rustc/LLVM 哪层导致失败，再在该层修复；不能把所有问题都叫 Aya bug | NAT 回收状态机、端口 generation、规则遍历、计时/扫描成本 |
| TCX/link update/query/排序、cgroup/sk_reuseport/sk_skb attach subtype | Aya programs 层的通用缺口及跨内核回归；现有明确不自动 fallback 的行为不必然是 bug | 是否选择 classic/TCX、foreign-filter 仲裁、部分失败补偿与可选能力降级 |
| Rust 原生 CO-RE、arena 地址空间与特殊 cast 的生产者 | rustc/LLVM/bpf-linker 对应项目；检查真实 relocation/指令与不同 kernel layout 下的 verifier 结果 | 支持矩阵、部署 artifact 选择；不在产品里偷偷嵌 C shim 或做未经规范的指令改写 |

上游修复 gate 要同时追踪 issue/PR 或提交、测试 fixture、支持版本、下游集成结果和临时 patch 移除条件。上游 review/merge 尚未完成不等于测试通过；也不允许以等待上游为理由悄悄缩减功能。本轮只给出拟议归属与 gates，后续获准实施时在 scratch 副本工作，原参考库继续只读。

## 4. 减少工具链风险，但不减少功能

以下均为**设计建议**，不是已验证支持。

### 4.1 WAN arena 的普通 map 替代

最接近上游、改动最少的选择是一个 `LPM_TRIE`，继续使用上游 8 字节带 tag 的 key/前缀长度与 root id。IPv4 前缀为 `8+plen`，IPv6 使用 prefix64，PPP exact key 包含 ifindex/session；共享同一 inner-map FD 供 TC/XDP 查找。这样内核 LPM 替代 stride-8 arena 遍历，保留控制面规范化/命名空间合同。[L3] [L15]

也可拆为 IPv4 LPM、IPv6 LPM、PPPoE hash，避免 tag 编码耦合；但统一发布要覆盖三张表，需更多 generation 管理。优先验证前一方案，并用后一方案做容量和性能比较，不预建两个永久运行的 backend。

共同验收要求：随机与边界前缀、重叠/同前缀替换、非 byte-aligned 前缀、删除、root=0、pool/map 满、相同 session 不同 ifindex；所有已接受输入产生同一 root，原非法输入仍有明确验证错误。IPv6 prefix64 是 WAN dispatch 的内部行为，**不限制其他 IPv6 路由表支持的前缀长度**。ARP/NDP、广播/组播、foreign PPP、畸形包和 tail-call miss 的 pass/drop 行为继续逐路径对照。

发布可构建新 immutable inner map 后替换 outer slot，保留旧对象直到合适的内核/用户态引用释放。map-in-map 原子换一个 FD 仅解决这一个引用；网络规则、网络侧 DNS 投影、PROG_ARRAY 或多个挂点不随之全局原子化。新 packet 在网络入口采样网络安装版本，并沿该 packet chain 使用对应规则；old flow 继续使用连接绑定的网络规则语义。该版本不控制 DNS 缓存、TLS、HTTP 或插件生命周期，也不能把“换 map FD”当作所有 stage 已排空。

性能风险明确保留：arena 原实现的少量依赖 load 与普通 LPM helper/cache locality 不同。用固定规则规模、IPv4/IPv6/PPP 比例、包长和 CPU 条件比较吞吐、p99、cycles/packet、更新延迟与驻留内存；没有数据前不声称更快或已达标。若普通 maps 达不到事先确定的效率预算，再启动纯 Rust arena 专项；若二者均失败，记录未完成的效率目标，不偷偷交付 C artifact。

### 4.2 内核字段读取：可用路径与不等价降级

尽量使用稳定 BPF context/UAPI 与 packet bytes，减少对内核私有结构布局的依赖；这对 TC/XDP 大部分逻辑有效，不能消除进程名或 offload accounting 的真实需求。

对于有清晰字段集合的 `task_struct/mm_struct`、`neighbour/net_device`、`sk_buff`，评估 **通过 Aya/aya-obj 的 Rust interface 读取目标 BTF，按路径解析字段并在 load 前注入只读 offset/size/feature 常量；Rust BPF 用合适的 probe-read helper 读取**。缺失的通用解析/注入能力按上一节贡献上游；Loimi 只声明领域字段需求，不实现永久独立 BTF loader。这属于受控字段读取方案，不称为已具备完整 Rust CO-RE。必须检查类型/指针链、位域、符号别名、字段存在性、大小、字节序、内核 BTF 身份及 helper 可用性；每个内核字段清单可审查，遇到无法解释的类型应拒绝该 capability。禁止随便扫描指令中的数字偏移并替换。

另一路是针对目标内核 BTF 生成 Rust 类型并构建与 BTF hash 绑定的 artifact；它牺牲通用二进制的部署便利，必须在版本错配时拒绝加载。原生 Rust CO-RE 只有锁定生产者并在两种真实不同布局上验证后才可接替这两条路线。[A1]

可以用 Rust netlink event subscription + dump/resync 替代邻居 kprobe，但要证明 NUD/DAD 的事实与收敛时限、事件丢失恢复和启动一致性；只保留 10s polling 不能默认等价。进程规则只用 `bpf_get_current_comm` 会改变 argv real-name 匹配；异步读 `/proc` 也可能错过首包，均不能作为无损完成的捷径。[L13] [L14] [D7]

TCP offload 必须保留自身 capability gate：layout 能读取、function ABI 能验证、真实发送路径能命中、backlog fuse 实际有效。仅因为它默认关而删掉它，会违反完整覆盖；未支持的平台如参考行为允许 unavailable，可显式报告 unavailable，其他声称覆盖的平台仍必须通过启用测试。[D6] [D8] [D9]

### 4.3 NAT timer 与 loop

先验证 Rust 原生 timer/callback/BTF 路径；它与上游状态机最接近。共享 ABI 可以包含真正的 `bpf_timer` 类型，不能把 16 字节普通 padding 命名成 timer 后假定 verifier 会认出。初始化、异步 callback、取消、map 删除、旧程序引用释放、计数与报告都必须覆盖。[L5] [L6] [A5]

若 timer 产物链受阻，先定位并修复对应上游 crate/toolchain 的通用缺口。另可比较 Rust userspace 定时维护加 BPF 内 last-seen/generation 的等价算法，但不能用这一比较逃避所选路径真实需要的上游修复，且必须重新设计所有权：用户态“lookup 后 delete”会与新包刷新/新 generation 竞争；不能只添 generation 字段却仍无条件删 key。需要可证明的标记退休/最后访问核验/端口归还协议、崩溃恢复及扫描预算。这是状态算法变更，不是直接替换 timer helper。验证不过就保留为未解决技术 gate。

`bpf_loop` 可选择 Rust callback 或有界循环/规则编译分段，但必须保持完整规则容量与优先顺序；以减小最大规则数来通过 verifier 是功能缩减。每个分段的 tail-call 成本、栈和失败行为要一起验证。[D2] [A5] [A6]

## 5. Migration seam：深 module，而非 loader helper 集合

“转发与透明接管”属于网络模型。它根据已校验的 `NetworkPlan` 提交具体资源 claim、前置条件和有序操作；网络资源协调只裁决占用、执行与恢复，不拥有或解释网络、DNS、TLS、HTTP、业务规则。拟议 interface 细化为 `inspect() -> DataplaneSnapshot`、`prepare(NetworkPlan, snapshot_revision) -> PreparedNetworkInstall`、`install(prepared, resource_claim) -> InstallReport`。公开 `prepare` 无副作用；`install` 的资源预建、live attach、publish 分步报告，资源操作与协调器的 `reconcile` 对接。module 消费上游 loader interface，网络领域生命周期留在本地；不复制通用实现形成第二套 loader。

interface 必须包含以下合同：

- 输入是已校验网络规则/拓扑、可用内核能力、资源归属与现有网络安装版本，不是随意的 map 名称或 raw FD。输出包括 unsupported、ABI mismatch、foreign owner、stale snapshot、verifier failure、partial activation、recovery required；错误不简化成一个 bool。
- 先建立并验证未活动 program/maps/socket，再接线、发布 selector，最后开始旧网络安装版本 drain；多挂点/路由规则不是全局事务，报告每个已发生动作、流量影响、补偿和不可回滚点。
- `NetworkInstallLease` 约束 live flows、网络侧用户态消费者、map/program/link/timer 的释放，不控制 TLS、HTTP 或扩展运行代。lease Drop 不是“立刻删除所有 pinned paths”；删除必须核对 owner、netns incarnation、ifindex incarnation、program/link/map identity。
- 接管向**对应入口 adapter**交付有类型的 `CapturedFlow`（本文旧称 `FlowHandoff`）：包、双向字节流或数据报的拥有权，原始及转换后地址、协议/方向、必需回程信息、netns/接口身份、网络决定与安装版本、可追踪网络流 ID，以及可选来源证据。字节流保留各方向顺序及实际读写进度，不自带应用消息边界；数据报/包保留自身边界、捕获层、长度/截断和实际可得时序，不冒充完整应用消息或原始线速包。设备身份可未知；代理回程不重新猜 NAT 前地址。HTTP 仅是一个入口例证；未知/歧义输入依配置走原始表示处理、透明转发或显式拒绝，只有适用的专用 module 才解释协议。有界探测须精确交接已预读内容，不能制造“已识别”事实。ID 与 event 编码版本属于网络交接合同；内部 map layout、业务账号和插件运行代不跨入对方模型。
- DNS 发布带视图、来源和有效性的答案贡献；网络侧唯一投影 owner 合并、撤销并在丢事件后 resync。DNS 不直接拥有路由 maps，资源协调不解释答案；多个贡献指向同 IP 不能互相误删，到期不默认销毁现存连接。

module 隐藏 ELF/BTF、map templates、TC/TCX/XDP 排序、self-capture marks、网络回滚和旧网络安装版本回收，产生实际 depth。若删除它，这些内核不变量会散落在网关、代理、名称路由投影和 offload 调用者；它不因此成为跨模型状态 owner。Linux Rust adapter 和隔离内核/差分 harness 跨同一个 interface；纯网络规则 oracle 只验证决策，不能替代真实 attach。C 基准在隔离拓扑中运行，不与 Loimi adapter 争写同一资源，也不作为生产 runtime adapter。

Landscape 已有 `NatDataplane`/`FlowRuleDataplane` 等较小 trait，可借鉴调用方向，但部分操作返回 `()`，无法表达网络安装失败/代际语义，需要适配或深化。不能把所有现有 trait 原样搬入再额外包一个总 facade。[L16] [L17]

后续应用能力通过用例 adapter 组合，而非 CapturedFlow→TLS/HTTP 的必经依赖链：网络可独立直转或 relay；入口 adapter 可接收显式入口，也可把有类型的包、双向流或数据报交给专用协议 module。按终结配置选择 TLS 的分支只在适用的承载和合法状态点执行；成功后再交给对应协议处理。HTTP 是一个具体例子：受支持 HTTP 才进入 HTTP module，明文 HTTP 无需 TLS；STARTTLS、HTTP Upgrade 等合法升级按协议合同交接剩余内容和状态。其他协议不伪装成 HTTP。

各协议 module 将实际目标、应用出站选择与适用网络硬约束交给 connector，形成 `DialIntent`；消息或握手改写后重新验证约束，缺必需约束时拒绝或重规划。出口不解释账号，插件不直接写 TC/XDP/maps，业务身份不进入内核。协议处理版本按协议规定的连接、关联、频道、事务或独立消息范围固定；HTTP/2 同连接不同 Exchange 可取得不同 HTTP ChainRevision 并选择不同出口；其他协议能否切换出口由其状态合同决定，不能按任意包换路。动态 handler adapter 持有所用扩展运行代引用。处理版本、扩展运行代、TLS 连接模式与网络安装版本互不等同，旧处理器仍在使用时不得回收。需正文或消息观察/变换的组合选择 userspace 路径，内核 relay 不得绕过已选处理器。具体关系及失效责任以 [模型关系合同](</home/vcup/projects/loimi/docs/model-map.md#3-跨模型只交付需要的含义>)为准；本文不规定 around runtime。

## 6. ABI 与 state generations

拟将 Loimi 网络用户态/BPF ABI 收入共同的 `no_std` Rust schema，采用显式 `repr(C)`、固定宽度整数、显式 padding、明确 host/network byte order；跨该 seam 不使用 Rust 默认布局、指针、usize、未定 discriminant enum。共用源码仍需独立验证不同 target 的 size/alignment/offset、BTF type、序列化 golden bytes，以及与只读参考 fixture 的差分；共享 Rust 类型不能消除大小端、非对齐和并发安全问题。[L11] [D1] [D10]

该 schema 不是全产品领域模型。下表区分网络内部身份与相关模型的独立版本；没有跨网络、DNS、TLS、HTTP、扩展及业务的全局 Generation 或统一 SessionManager。跨模型变更只协调显式依赖、各自 revision、失败补偿和不可逆点，详见 [独立生命周期合同](</home/vcup/projects/loimi/docs/model-map.md#4-独立生命周期及必要协调>)。

| 身份/状态类 | 提议的合同 | 为什么不能合并 |
| --- | --- | --- |
| `abi_revision` + schema hash | key/value/metadata/event 布局与语义版本；pin manifest 记录 type/flags/capacity/inner template、BTF 和 artifact hash | map 大小相等不足以证明字段含义相同；不能自动 adopt foreign pin |
| 网络 `program_generation` | 一组 Rust programs、helper 需求、attach identity；替换顺序和可回退集合有记录 | 代码更新不一定改变网络规则，也不应销毁连接 |
| 网络 `policy_generation` | 网络规则、网络侧名称路由投影与选择器的一致安装版本；slot 只是储存位置，不是唯一身份 | 两个 slot 会复用，不能代表长期 flow 的规则身份；须防 ABA/wrap；不拥有 DNS 缓存及贡献有效性 |
| 网络 `flow_generation` / NAT slot generation | 活跃连接、返回路径、端口分配与旧网络规则引用 | established flow 与新流可同时引用不同网络规则；不能用全局 reload 清表 |
| namespace/interface incarnation | namespace 身份、ifindex 及删除重建代际 | 同一个整数 ifindex 可以指向新设备；旧清理不能误删新 attach |
| socket/offload ownership | socket cookie/注册身份、listener role、psock、links 引用与 pause state | socket FD 是进程局部且可复用；旧代关闭不能拆掉新代仍用的 offload |
| 各协议处理版本 | 按协议规定的连接、关联、频道、事务或独立消息范围固定；有状态处理可引用多个扩展运行代 | 不随任意 chunk/包换版；不等于网络安装版本、TLS 模式或业务状态 |
| HTTP `ChainRevision`（具体实例） | 每个 HTTP Exchange 固定处理链快照；同一连接的新 Exchange 可取得新快照 | HTTP 处理链可引用多个扩展运行代；不代表其他协议的处理单位 |
| 扩展运行代 | 动态 handler adapter 持有运行代存活引用，最后使用者退出前不释放对象/库 | 不等于协议处理版本，不控制业务持久层迁移，也不要求重新装载 BPF |

网络规则快照尽量 immutable；live NAT/conntrack、socket 与计数状态单独管理。兼容升级复用状态 map，容量变更/不兼容 ABI 可选择 side-by-side drain 或明确冷切换；不能默认复制运行中含 timer 的 map value 到新 map，因为 kernel-owned timer/pointer 状态不是普通可序列化业务数据。

网络旧安装版本退休至少要求：新 admission 已停止指向旧网络规则；相关旧流、网络侧 writer/reader 与 flow leases 已排空或完成明确迁移；内核还可能执行的旧 program/tail-call/timer callback 有可信释放策略；pin、FD、link 引用清楚；网络 rollback 不再需要被清理的数据。停止新流入旧规则不等于现存流不能再引用旧规则，关 FD 也不等于 timer/内核引用已排空。G4 须逐类记录对象身份、仍可到达它的路径、所依赖内核释放保证及相应目标内核证据；压力测试未出错本身不是静默期证明。

各协议处理快照（含 HTTP 处理链）和扩展运行代各按其消费者独立 drain，不合并进网络退休合同。不能用用户态 `Arc` 归零推导内核无 reader，也不能将 2ms 等待或两 slot 轮换称为 RCU 证明。若尚不能证明，保留旧网络安装版本并限制可同时保留的代数，达到预算时拒绝进一步网络更新，报告原因，不能无限泄漏或提前复用 slot。受控冷切换是显式恢复选项，不算通过承诺热更新的场景。[L4] [D5]

## 7. 下一阶段 gates（本轮全部未执行）

下列既有 gates 保留；G6 的 TLS/HTTP/API-key 组合是具体探针，不限制高级能力的协议范围。任意协议的新增架构与验收由 [模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)及[验收合同](</home/vcup/projects/loimi/docs/acceptance.md>)管理，不能用 HTTP 探针代替其验证。

验证路径先从高风险组合开始，再扩展到完整网关与代理。每个 gate 保存精确输入/版本、实际日志、失败原因与结果；“源码有测试”标记为参考 fixture，不记作 Loimi 已通过。

每个 gate 的记录至少包含：能力/配置分支与目标支持矩阵、Rust artifact hash 和生成来源、工具链/crate/内核/BTF/架构身份、执行前后资源与状态、预期/实测结果及日志、失败/跳过原因。G1 特别区分 BTF 类型信息与 CO-RE relocation 的生成和消费；G2–G5 关联 verifier/attach 与真实包、引用、计数证据；G6 固定负载和数值预算。缺权限、缺依赖或未运行记为 skipped/未验证，不能计为通过；对用户要求的目标平台，记不支持也不等于完成该项。通用补丁需同时有上游回归及 Loimi 集成结果，上游合入本身不证明任一 gate 通过。

| Gate | 下一阶段工作与可检查产物 | 通过条件 | 失败退出/后续动作 |
| --- | --- | --- | --- |
| G0：范围与可重现来源 | 固定功能矩阵、参考 SHA/submodule、许可证与 source provenance；锁 rustc/LLVM/bpf-linker/Aya、BPF flags/target；扫描产品构建输入与 object 来源 | 所有 Loimi 程序与 BPF 来自 Rust；基准 C/Go 仅在测试材料；不漏可选/诊断功能 | 发现产品仍编译/嵌入上游 C BPF即不合格；先修构建来源，不能称“Rust wrapper 完成” |
| G1：产物/loader/ABI 与上游补齐 | Inspect Rust ELF/BTF/relocations 与 license；最小但**代表真实需求**的 map-in-map、timer callback、loop、tailcall、socket assign/release、reuseport/migrate、sk_skb、BTF字段读取；通用缺口形成对应上游复现/修复/回归与版本跟踪 | 每个 primitive 有预期 map/section、目标字段布局、callback、常量写入；错误布局/缺 BTF/缺 feature 被明确拒绝；上游补丁通过本身回归及 Loimi 集成，不留永久私有 loader | Arena先验证普通map等价；确需的通用能力修上游；CO-RE producer缺口推进对应工具链，同时评估上游BTF interface/目标构建；无可验收纯Rust路径则暂停必需功能依赖 |
| G2：verifier 与内核矩阵 | 在隔离 VM/namespace、目标发行版内核及至少两种不同 BTF 布局上 load；包含配置 switches 组合、strict-alignment、支持架构/JIT/attach modes；记录 verifier processed insns、stack、load time | 所有声明支持的强制程序加载/挂载；可选能力 unavailable 明确且不破坏主路径；callback/helper按 program type被允许 | 一个内核通过不外推全部；不支持的平台从可发布支持矩阵标未验证/不支持，不从产品功能清单删除 |
| G3：包与状态差分 | BPF test-run 支持的路径做 packet fixture；真实 namespace/VM 流量验证 helper side effects。与固定参考程序在相同输入、独立资源下比较 | 双栈 TCP/UDP/ICMP、NAT 静态动态、fragment/ICMP embedded、IPv6 extensions、checksum/offload、MTU/MSS、PPPoE/VLAN、host/LAN/WAN/回环/namespace 回程、DNS role/作用域/TTL、进程规则与默认拒绝等逐项一致或已有明确等价说明 | 普通maps若破坏语义则修算法；不得用“全部交userspace/全放行/禁用IPv6”通过；测试run不覆盖的路径必须实流验证 |
| G4：reload/故障/回收 | 持续 TCP 与 UDP、NAT端口压力下连续策略/程序更新；在 stage/load/attach/publish/cleanup各步注入失败；崩溃重启、foreign pin、接口重建；kernel reader/timer静默证据独立保存 | 无错误代际读、端口ABA、旧owner误删、双计费/漏计、未授权策略穿透；已有流按合同存活；失败可诊断与恢复；引用有界 | 不能证明安全回收就停止自动热切换并保留旧代/受控冷切换方案，不能用延时假装 drain；未达既定热更新合同仍是未完成项 |
| G5：完整可选 offload | 默认关与显式启用分别测试；验证 hook实际命中，IPv4/IPv6/扩展头、慢读大传输、半关闭、pause/resume、缺key fallback、内存/计数、reload link refcount；独立observer | 不绕过需处理的字节；fuse有效、queue/memory有预算、无重复转发/丢失；不支持内核可降级且状态准确；默认/禁用/诊断语义可追溯；失败日志包含 hook、link、socket、连接/协议处理单位及可知的已发送/待处理范围，未知进度明确标记 | accounting 或 hook 失败时，仅在协议/连接状态证明可无损切换的条件下关闭 offload 并继续常规 relay；否则保留必要引用、隔离该能力或结束该处理单位并报告，不能伪称已切换；引用排空后仅清理自有 links；该平台的 offload 覆盖不得记通过 |
| G6：性能与全功能集成 | 基准同CPU/NIC/队列/offload/规则/流规模；记录吞吐、p50/p99、CPU cycles、map/kernel/userspace内存、配置切换和恢复时延；联测网关控制/DNS/出口协议/管理与应用 seam | 达到实施前冻结的容量和效率预算，矩阵每行有结果；只选定流量进入TLS/HTTP，API-key逐exchange出口与正常流互不破坏 | 未设置数值预算或未测即不得称更高效；普通map不足则进入纯Rust优化/arena研究；不以保留C或删功能收尾 |

G0–G2 是大规模移植前的 go/no-go；G3–G6 是功能交付门槛。尚未取得用户实际部署内核/配置，因此先以“拟支持内核/架构矩阵”记录可验证范围，取得部署基线后补入；这不要求本轮询问用户或启动环境。内核版本号只是线索，backport、BTF、Kconfig、驱动模式和权限都要以目标环境证据核对。

参考验证材料：Landscape [测试 feature 清单][L0] 与 layout checks [maps module][L11]；dae [verifier tests][D11] 已展示 `.rodata` switches × strict alignment 和独立 observer load 的方法。它们提供测试设计依据；本轮没有执行其中任何测试。

## 8. 复用裁决与给 lead 的推进建议

- **可评估复用的 Rust 源码/设计：** Landscape 的配置/领域类型、纯规则计算、网络协议用户态逻辑、普通数据结构 builder/reference lookup、既有 capability seam。比如 [common manifest][L18] 本身不依赖 landscape-ebpf，适合作为检查依赖方向的起点，但仍须逐 crate 追踪 build scripts、FFI 与许可证，不能宣布整个 workspace 纯 Rust 可直接搬用。
- **需要抽离后适配：** map 编解码/layout checks、配置到规则编译、Rust chain/resource lifecycle 思路；移除 C skeleton 类型与 build coupling，换成 Loimi ABI与所有权合同。WAN builder 的纯 reference LPM 可用作算法 oracle，arena mmap 发布器不能当作普通安全 Rust库直接采用。[L4] [L11] [L15]
- **不能作为产品直接复用：** 上游 C BPF、其生成 object/skeleton 的构建链、dae Go control plane。设计或代码翻译仍需记录派生来源；语言改成 Rust不会自动消除 GPL/AGPL义务。Landscape crate 标 GPL-2.0-only、部分 C header 有 GPL-2.0-or-later；dae C 源文件 SPDX AGPL-3.0-only，而内核 license section 又是 Dual BSD/GPL，二者用途不同，不能用 kernel license string 当整份源码授权。[L0] [L5] [D2] [D7]

建议 lead 先确认**验证顺序而非预先确认实现可行**：把 G1 的 Rust timer + BTF字段读取 + map-in-map generation 原型工作放在正式实施第一批；同时冻结全部网络能力清单。WAN dispatch 采用普通 map 作为首个候选，不要求保留 arena 内在算法。代理、网关、各协议和插件团队按具名交接合同协作：有类型接管交给对应入口 adapter，各协议 connector 显式组合网络约束与出站选择，各模型保有自身版本；内核资源 claim 统一协调，避免重复 owner。若有一个强制功能的纯 Rust 路径失败，明确保持该 gate 未通过，重新研究等价算法；最终退出方案不会是 C artifact、Go sidecar 或缩减版代理。

## 源码与一手资料索引

本地链接的行号基于 §1 记录的只读 SHA；远程 Aya 源码链接固定该节所列 commit。官方 book 是读取时的页面状态，不是固定提交的源码证据；本文所述“当前支持”均限于这一研究基线，不外推后续 release。

[L0]: </home/vcup/projects/landscape/landscape-ebpf/Cargo.toml#L1>
[L1]: </home/vcup/projects/landscape/landscape-ebpf/build.rs#L10>
[L2]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/xdp_wan_intro.bpf.c#L18>
[L2t]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/tc_wan_ingress_intro.bpf.c#L23>
[L3]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/map/wan_trie.h#L20>
[L3a]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/map/arena.h#L8>
[L4]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/wan_trie/dispatcher.rs#L27>
[L5]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/tc_nat4_map.h#L37>
[L6]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/nat4_ct_timer.h#L140>
[L6v]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat/nat6_ct_timer.h#L131>
[L7]: </home/vcup/projects/landscape/landscape-ebpf/src/runtime.rs#L1>
[L8]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/chain/xdp_stage.h#L7>
[L9]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/chain/xdp_meta.h#L6>
[L10]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/route/flow6_maps.h#L19>
[L11]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/mod.rs#L506>
[L12]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/sk_dns_dispatcher.bpf.c#L14>
[L13]: </home/vcup/projects/landscape/landscape-ebpf/src/bpf/neigh_update.bpf.c#L30>
[L14]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/mac/setting.rs#L43>
[L15]: </home/vcup/projects/landscape/landscape-ebpf/src/maps/wan_trie/builder.rs#L19>
[L16]: </home/vcup/projects/landscape/landscape-common/src/wan_service/nat/dataplane.rs#L1>
[L17]: </home/vcup/projects/landscape/landscape-common/src/flow/dataplane.rs#L1>
[L18]: </home/vcup/projects/landscape/landscape-common/Cargo.toml#L12>
[D0]: </home/vcup/projects/dae/control/control.go#L106>
[D1]: </home/vcup/projects/dae/control/bpf_utils.go#L311>
[D2]: </home/vcup/projects/dae/control/kern/tproxy.c#L1>
[D3]: </home/vcup/projects/dae/control/tc_hook_set.go#L131>
[D4]: </home/vcup/projects/dae/control/fresh_datapath_state.go#L17>
[D5]: </home/vcup/projects/dae/control/routing_epoch.go#L423>
[D6]: </home/vcup/projects/dae/control/control_plane_core_bind.go#L300>
[D7]: </home/vcup/projects/dae/control/kern/tproxy.c#L4198>
[D8]: </home/vcup/projects/dae/control/kern/include/tcp_offload.h#L17>
[D9]: </home/vcup/projects/dae/control/tcp_offload_hook.go#L28>
[D10]: </home/vcup/projects/dae/control/kern/direct_stats.c#L110>
[D11]: </home/vcup/projects/dae/control/bpf_verifier_load_test.go#L25>
[A1]: <https://aya-rs.dev/book/aya/co-re/support.html>
[A2]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/aya/src/maps/mod.rs#L464>
[A3]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf/src/btf_maps/mod.rs#L1>
[A4]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/aya/src/programs/tc.rs#L229>
[A5]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf-bindings/src/x86_64/helpers.rs#L1715>
[A6]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf/src/maps/program_array.rs#L44>
[A7]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/aya-obj/src/btf/relocation.rs#L221>
[A8]: <https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/aya/Cargo.toml#L1>
[A9]: <https://aya-rs.dev/book/>

为避免把索引本身当作完整证据，还可直接核对 Aya [program exports](<https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/aya/src/programs/mod.rs#L98>)、[BPF program contexts](<https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf/src/programs/mod.rs#L1>)、[legacy map exports](<https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf/src/maps/mod.rs#L79>)、[timer type](<https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf-bindings/src/x86_64/bindings.rs#L3228>)、[aya-ebpf manifest](<https://github.com/aya-rs/aya/blob/cbda27857dbcb91dd5a53bedf807427bae6c0a64/ebpf/aya-ebpf/Cargo.toml#L1>)。官方 [XDP 示例](<https://aya-rs.dev/book/programs/xdp>) 与 [TC 示例](<https://aya-rs.dev/book/programs/classifiers>)仅证明基础 Rust 写法，不能用来替代以上 feature gates。
