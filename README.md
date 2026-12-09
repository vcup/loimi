# Loimi

全 Rust 的统一网关、透明代理与任意协议应用流量处理平台。目标是整合 Landscape 与 dae 的完整功能，并把 dnsmasq 的相关网络功能（DHCP 地址服务与启动、PXE/iPXE、TFTP 交付、relay/ProxyDHCP 及其 DNS 角色）作为已确认的覆盖目标纳入网络基础；通过专门协议模块和 around 扩展承载身份路由、内容提取与改写、业务观测、记账及自动化。设计另以 MCP 引入受限 Agent，增强流量分析、应用制作、调试和跨域能力组合。HTTP 是重要场景，非 HTTP TCP/UDP 和其他协议同样属于扩展范围；TLS 终结是可选分支。

**统一产品通过多个自治模型协作。** 网络、流量承载、各协议、各应用业务和扩展运行时各有自己的身份、规则及生命周期，通过明确的 interface 连接；不把所有协议化约为 HTTP 交换。

**所有已交付 module 和具名能力都可热启停。** 默认由 Loimi 接管 Landscape、dae、dnsmasq 的已纳入重叠角色；用户也可按角色和作用域显式保留外部 provider。启停须在进程持续运行时完成，并分别报告配置、真实行为和资源交接结果，而非只切换一个状态位。

**网关基础功能不要求设备安装 CA。** “信赖网络”是在指定范围内信任 CA 的客户端关系视图，不是全局设备类型；同设备不同应用也可能不同。依赖相应 TLS 明文的功能按终结条件启用；其他协议的高级能力不因此受限，无需拓扑分离。

**v0.2.0 在 v0.1.0 只读切片上交付网络写入闭环，但完整产品仍在分阶段实施中。** `loimi-core`/`loimi` 现提供接口配置四面、desired CAS 持久化、`plan`/`apply`、独立 operation 账本、readback、补偿与显式 `reconcile`；Leptos CSR WebUI 增加接口配置抽屉和 operation 详情，覆盖 admin up/down、IPv4 add/replace、自锁拒绝、冲突与未知结果重查。双 NIC gateway/client/upstream 场景已在真实 KVM 中贯通 LAN 地址配置、连通、CAS 拒绝、进程重启恢复与清理。范围、证据与已知限制见 [v0.2.0 发布记录](./docs/product/v0.2.0-release-record.md)和[双 NIC 实测报告](./docs/research/v0.2.0-multi-vm.md)。该切片不表示完整网络数据面、参考功能、插件或 R1–R6 已经完成。

## 版本与发布合同

当前工程版本为 [`VERSION`](./VERSION) 中的 **0.2.0**，变更加[变更日志](./CHANGELOG.md)管理。版本遵循 SemVer；`v0.x` 表示工程迭代版本，用于标识源码、生产切片、探针与验证证据的快照，不承诺稳定 API、配置格式或数据迁移兼容，也不表示完整产品验收。当前公开合同为配置 `version=1`、API/观测响应 `schema_version=1`、健康检查携带包版本与 `source_revision`；CLI 失败输出具名 `stage` 的结构化错误。**`v1.0.0` 只有在路线图 R1–R6 与最终完成判据全部满足、完整设计功能真实兑现并取得发布证据后才能发布**；达到某个探针、生产切片或内部演示节点不得提前升级主版本。

```bash
make version-show                 # 读取 VERSION
make version-check                # 校验 VERSION、生产/probes Cargo workspace/lock 与 CHANGELOG 一致
make version-bump VERSION_BUMP=patch  # 默认同步 VERSION/CHANGELOG/Cargo workspace/lock，并自动复检
```

每次发布使用 `vX.Y.Z` 格式的 **annotated tag**，指向通过版本检查、完整验证和独立审查的干净发布提交。v0.2.0 的固定顺序为：**当次必需模型对同一候选 `approved` 且零 blocker → 提交 approved manifest → `make review-candidate` → `make verify` → `make verify-all` → `make version-check` → 证据索引齐全后打 tag**。当前必需复审只有 **`deepseek-official/deepseek-flash`**：同一 Flash 以三个**独立上下文 + 异构 prompt**分别承担集成/证据、WebUI/无障碍、Rust/API/形式化视角（锚点 `v020-flash`、`v020-webui`、`v020-rust`，均待返回），manifest 中唯一的 Flash 记录汇总三视角结论；MiniMax-M4、Step-5 与 V4 Pro 不是发布必需模型，仅在显式修订配置后按风险增派。tag 必须绑定变更日志、完整证据索引、产物来源与已知限制；dirty 工作树、缺少真实 VM 证据、未关闭 blocker 或未批准审查均阻止打 tag。详细门槛见[验证编排 §5.2](./docs/verification-orchestration.md#52-发布版本与证据门槛)。

## 设计评审入口

- [完整交付路线图](./ROADMAP.md)：当前成熟度、先完善整个设计图景，再推进技术验证、全功能实现及迁移发布的依赖与退出条件。
- [v0.2.0 发布记录](./docs/product/v0.2.0-release-record.md)：网络写入切片范围、版本/API 合同、验证证据、已知限制与独立审查状态。
- [v0.2.0 WebUI 设计](./docs/product/v0.2.0-webui-design.md)：写入口、operation 呈现与后端最终字段合同；§1.4/§16 已回写实现边界。
- [v0.2.0 复审记录](./docs/research/v0.2.0-review-record.md)：历史首轮/二复审/三复审与各轮修复映射，以及当前 Flash 三视角锚点的 pending 状态。
- [v0.1.0 发布记录](./docs/product/v0.1.0-release-record.md)：此前只读生产切片的历史范围与证据。
- [设计演进日志](./docs/design-evolution.md)：不记录日期时间，按推进顺序回溯问题、证据、修正及方法反思。
- [文档审计记录](./docs/documentation-audit.md)：逐份覆盖、实质修正、需求到验收的对照及尚未闭合的证据。
- [模型关系与取舍](./docs/model-map.md)：模型所有者、关联基数、跨模型合同、生命周期与设计纠正。
- [模块化设计](./docs/design.md)：deep modules、用例组合、资源归属、技术验证和阶段路线。
- [运行组合与热开关](./docs/runtime-composition.md)：稳定能力 ID、依赖/资源求解、热启停、外部 provider 交接与恢复。
- [MCP 与 Agent 智能协作](./docs/models/assistance/design.md)：流量分析、应用制作、调试，以及跨域意图编译、迁移预检、策略反例、runbook、协议工厂和受控优化的设计。
- [已确认要求](./docs/requirements.md)：完整目标、全 Rust（含 eBPF）、插件签名信任、业务存储归插件及上游优先修复。
- [功能覆盖矩阵](./docs/capability-matrix.md)：本地参考版本（Landscape、dae、dnsmasq 固定 commit）、能力索引、源码证据、未闭合项和覆盖判据。
- [协议流量处理](./docs/protocol-processing.md)：包/字节流/数据报、专门协议模型、协议转换、动作承诺及跨协议示例。
- [插件接入合同](./docs/plugin-design.md)：around 上游修复、各协议 SDK 族、签名、调用与在途版本替换；保留完整 HTTP 专门合同。
- [验收合同](./docs/acceptance.md)：内核技术探针、全功能对照、生命周期、插件热替换与性能验证。
- [验证编排与组织策略](./docs/verification-orchestration.md)：固定模型分工、静态/形式化/编译/真实 libvirt VM 检验、一级 Makefile 维护规则与一键入口。
- [真实 VM 构建源码](./harness/vm/README.md)与[实测报告](./docs/research/verification-vm-run.md)：可重建 initramfs、串口协议、KVM 证据和清理记录。
- [验证基座独立审查记录](./docs/research/verification-review-record.md)：四模型 findings、修复处置与最终批准状态。
- [map-in-map 探针独立复审记录](./docs/research/r2-map-in-map-review-record.md)：第二条 R2 探针的四模型 findings、修复与批准及证据边界。
- [bpf_timer 探针独立复审记录](./docs/research/r2-bpf-timer-review-record.md)：第三条 R2 探针的四模型 findings、修复、最终批准与 R2 未完成边界。
- [管理 Web UI 设计](./docs/ui/README.md)：UI 范畴总账（62 个能力 ID 的覆盖分母、两套隔离视图、必表达的硬约束）与核对记录。
- [领域语言地图](./GLOSSARY-MAP.md)：各模型独立的词汇表；[产品用语](./GLOSSARY.md)仅保留跨产品概念。

## 生产切片验证与 R2 技术探针

```bash
make verify                 # 通用基座：static/formal/build/vm 四类检查
make version-check          # VERSION、Cargo workspace/lock 与 CHANGELOG 一致性
make probe-verify           # 仅 TCX ingress 探针：probe-clippy/test/inspect/vm
make product-test           # loimi-core/loimi 的 API、DNS、配置与 CLI 测试
make webui-verify           # Leptos 构建、wire-contract 测试与真实浏览器验收
make product-vm-verify      # gateway/client/upstream 三 VM 真实场景及证据门禁
make map-probe-verify       # 仅 map-in-map 探针：map-probe-clippy/test/inspect/vm
make timer-probe-verify     # 仅 bpf_timer 探针：timer-probe-clippy/test/inspect/vm
make verify-all             # 以上八个必需前置聚合
./scripts/verify-all.sh      # make verify-all 的薄包装
```

`make verify` **不包含** 生产切片、WebUI、三 VM 或 Rust 探针检查；需要完整覆盖时必须运行 `make verify-all` 或 `scripts/verify-all.sh`。`verify-all` 的八个前置按 Makefile 声明顺序为 `verify`、`version-check`、`probe-verify`、`product-test`、`webui-verify`、`product-vm-verify`、`map-probe-verify` 与 `timer-probe-verify`；任一前置失败都会使整体非零，不能用另一层通过代替。WebUI 真实浏览器验收使用合同形状的 fixture API，不等于生产后端联调；三 VM 场景也不等于完整网络底座。浏览器层要求 `WEBUI_PYTHON` 指定的解释器安装 Selenium 4、所选浏览器 binary 与匹配 driver；可用可选 `make webui-browser-env` 创建 `tests/webui/.venv` 后复现，详见[验证编排 §4.2](./docs/verification-orchestration.md#42-leptos-csr-webui)。入口合同见[验证编排 §4](./docs/verification-orchestration.md#4-一键入口与退出语义)。

v0.2.0 写路径的固定顺序是 **读取 config revision → 无持久化副作用的 plan → 绑定 plan/revision/idempotency key 的 apply → 查询 operation → readback**。`applied` 只能由 owner 在 readback 命中后确认；`persisted`、`applied`、`actual` 三列不得合并为单一成功布尔。提交超时、不可达或 5xx 按结果未知处理，只允许按原幂等 key 重查，不自动重发。当前后端已提供按 key 查询，但不提供 operation 列表或取消。

技术探针隔离在 [`probes/`](./probes/Cargo.toml) 独立 workspace 与 lockfile 中，使用 `target/probes/`；它们不进入生产 workspace、生产 `Cargo.lock` 或发布依赖。

R2 首条 Rust/Aya TCX ingress 探针已在真实 KVM 客户机中通过：加载、attach、隔离 netns 跨 veth 计数及 detach 后计数停止且数据面仍通，并包含 negative/positive/detach 对照。证据见[TCX 真实 KVM 实测报告](./docs/research/r2-aya-tc-probe-run.md)与[工具链研究](./docs/research/r2-aya-toolchain.md)。

第二条 Rust/Aya map-in-map 双槽探针已在真实 KVM 客户机中通过：两个 distinct `PerCpuArray` inner map 装入 `ArrayOfMaps`，TCX ingress 计数从 slot0 增长切换为 slot1 增长，切换后旧槽在静默观测窗口内冻结，detach 后双槽均冻结；negative control 无流量时按阈值失败。固定入口为 `make map-probe-verify`，API 与工具链事实见[map-in-map 研究](./docs/research/r2-map-in-map-toolchain.md)，当前有效证据见[map-in-map 真实 KVM 实测报告](./docs/research/r2-map-in-map-run.md)，四模型 findings、修复与批准见[独立复审记录](./docs/research/r2-map-in-map-review-record.md)。

第三条 Rust/Aya `bpf_timer` 回调 primitive 探针已在真实 KVM 客户机中通过：未初始化零增量、arm 边沿 control=2、10ms callback 自续期在 500ms 内增长 50 ticks、cancel 后 ≥800ms 零增量、detach 后计数不变。固定入口为 `make timer-probe-verify`，API 与工具链事实见[bpf_timer 研究](./docs/research/r2-bpf-timer-toolchain.md)，当前有效证据见[bpf_timer 真实 KVM 实测报告](./docs/research/r2-bpf-timer-run.md)，四模型 findings、修复与批准见[独立复审记录](./docs/research/r2-bpf-timer-review-record.md)。**四模型已最终批准 `timer-step5-final-kvm-1` 候选；真实 KVM 同时覆盖 cancel 后 re-arm 再增长，以及 arm 后失败经真实控制流量 stop ACK 清理。R2 仍未完成。**

三条探针都只闭合记录环境中的具名 primitive 路径，不等于 G0–G2 全量 gate 或 R2 整体完成。CO-RE 跨内核可移植性、其他挂载点、并发、生产代际切换/旧槽回收、loop/tailcall、至少两种 BTF 布局及完整产品数据面仍未验证；timer 的产品周期刷新、reload 交互与多 timer 调度抖动也未验证。

## 已接受的决定

- [签名信任的插件模型](./docs/adr/0001-trusted-plugin-model.md)。
- [全部 Loimi 程序源码采用 Rust](./docs/adr/0002-rust-source-and-reference-reuse.md)。
- [通用缺陷优先更新上游 crate](./docs/adr/0003-upstream-first.md)。

## 模型修订提案

- [自治模型与显式用例组合](./docs/adr/0004-separate-models-explicit-composition.md)：替代共享客户端/策略/代际的旧设计，产品需求保持不变。
- [MCP 作为外部 seam，Agent 作为受限调用者](./docs/adr/0006-mcp-external-agent-composition.md)：Agent 负责搜索与编排，既有深模块负责校验、执行与证据。

## 参考项目与研究

参考项目以只读方式挂载。若需改动，先在 `.scratch/extra-src` 准备副本，不修改原项目。

- [around 本地核查](./docs/research/around.md)。
- [Landscape / dae 本地网络基线](./docs/research/local-network-baseline.md)。
- [DHCP / PXE / iPXE 集成核查](./docs/research/ipxe-dhcp-integration.md)（含 dnsmasq 官方文档与本地 checkout 证据）。
- [全 Rust 数据面研究](./docs/research/rust-dataplane.md)。
- [deepseek-harness / Cordis 配置系统核查](./docs/research/deepseek-harness-cordis-config.md)：固定版本源码事实、配置/HMR 边界及 Loimi 机制映射。
- 早期公开来源调查：[Landscape](./docs/research/landscape.md)、[dae](./docs/research/dae.md)。本地核查与后续用户要求优先于早期建议。

正式实施由团队角色完成一线开发；Lead 负责设计协调、共享任务、依赖与独立验收。设计中的待验证能力不代表已经运行通过。
