# Loimi

全 Rust 的统一网关、透明代理与任意协议应用流量处理平台。目标是整合 Landscape 与 dae 的完整功能，并把 dnsmasq 的相关网络功能（DHCP 地址服务与启动、PXE/iPXE、TFTP 交付、relay/ProxyDHCP 及其 DNS 角色）作为已确认的覆盖目标纳入网络基础；通过专门协议模块和 around 扩展承载身份路由、内容提取与改写、业务观测、记账及自动化。设计另以 MCP 引入受限 Agent，增强流量分析、应用制作、调试和跨域能力组合。HTTP 是重要场景，非 HTTP TCP/UDP 和其他协议同样属于扩展范围；TLS 终结是可选分支。

**统一产品通过多个自治模型协作。** 网络、流量承载、各协议、各应用业务和扩展运行时各有自己的身份、规则及生命周期，通过明确的 interface 连接；不把所有协议化约为 HTTP 交换。

**所有已交付 module 和具名能力都可热启停。** 默认由 Loimi 接管 Landscape、dae、dnsmasq 的已纳入重叠角色；用户也可按角色和作用域显式保留外部 provider。启停须在进程持续运行时完成，并分别报告配置、真实行为和资源交接结果，而非只切换一个状态位。

**网关基础功能不要求设备安装 CA。** “信赖网络”是在指定范围内信任 CA 的客户端关系视图，不是全局设备类型；同设备不同应用也可能不同。依赖相应 TLS 明文的功能按终结条件启用；其他协议的高级能力不因此受限，无需拓扑分离。

**v0.3.0 在 v0.2.0 网络写入切片上交付首个 LAN 服务与控制切片（DHCPv4 / 透明 DNS 转发 / IPv4 forwarding，默认无 NAT），但完整产品仍在分阶段实施中。** `loimi-core::lan` 现提供 DHCPv4 最小客户端接入（DISCOVER/REQUEST/DECLINE/RELEASE、单池、租约原子持久化与恢复；RFC 2131 §4.2 的 option 61 身份、§4.3.2 的 SELECTING/INIT-REBOOT/RENEWING 三分与静默义务）、UDP+TCP 透明 DNS 转发（八位组名字解析、`FORMERR`/`NOTIMP` 具名应答、本地 SERVFAIL 回显 OPT、TCP 连接内流水线）、IPv4 forwarding 与持久基线；地址改写走 `NatBackend` seam，**默认后端是 `nat-none`（只转发）**，`nat-netfilter`（`ip loimi` 表 + masquerade，含表级 CIDR owner comment）只在 `--features nat-netfilter` 下编译，作为**对照实现 + 受控实验**（不是可依赖的应急出口）。管理 API 增加只读 `GET /api/v1/lan/status|config|leases` 与生命周期动词 `POST /api/v1/lan/start|stop`，CLI 增加 `loimi lan status|config|leases|start|stop`，Leptos CSR 增加 `/lan` 视图（只读 plan、12 项 DHCP 计数含 `silent`、后端名与 `available_backends`、租约，`需恢复` 时不给“重试即成功”入口）。三 VM 场景已从静态地址改为真实 DHCP→DNS→转发到上游：client eth1 启动无地址，经网关取得地址/默认路由/resolver，经租约 resolver 解析，经网关访问上游 HTTP（对照档以上游观测的 peer 证明 masquerade 改写；**这里的可达性由场景在上游装静态回程路由保证，不是产品能力**），并覆盖租约跨进程重启恢复与 `stop` 后失效。范围、证据与已知限制见 [v0.3.0 发布记录](./docs/product/v0.3.0-release-record.md)、[LAN 设计合同](./docs/product/v0.3.0-lan-design.md)、[DHCP/DNS/NAT 实测报告](./docs/research/v0.3.0-multi-vm.md)、[公开标准审计](./docs/research/v0.3.0-standards-compliance.md)与[v0.3.1 数据面对比](./docs/research/v0.3.1-datapath-architecture-comparison.md)。**该切片的主张边界要两句一起读：** ① **交付**——无地址客户端可取址、经租约 resolver 解析、经网关转发，且默认档 `nat-none` + `masquerade = false` **开箱即可 `start`**（task-213 把两个默认值改一致；旧组合「要求改写却没有改写后端」让每次开箱 `start` 都被 `nat_unavailable` 拒绝）；② **不交付、也不因本版更接近**——**出网**：网关不产生 WAN 口、不向上游通告 LAN 前缀，默认档的回程可达性由**部署方**在上游/下一跳铺好（三 VM 场景由 `upstream.sh` 装 `10.14.0.0/24 via 10.13.0.1`，不是产品行为），LAN 侧网关地址也由场景脚本静态安装、不归切片所有。因此本版**不主张“基本网络可用性”**。**源地址校验（标准审计 v2 的 P0-A）已实现，但只对命名了不可信入口的配置生效**：`source_validation` 默认 `auto`——**写了 `wan_interface` 即解析为 `rp_filter`**（per-interface strict 反向路径过滤，在内核 input 路径、netfilter 之前丢弃反向路径不从来路接口出去的包），**没写就解析为 `off`** 并如实由 `source_validation_strict=false` 与具名 reason 报缺口（裸 `[lan]` 节因此仍不校验，与升级前逐字相同）。三 VM 两档 KVM 各有一份三段观测：`strict=true`、**6 个伪造源包 0 个到达**、**2 个控制包 2 个到达**且合法 LAN HTTP 仍 200。它**不写 `conf.all`**（命名空间共享）、**不写 LAN 入口**（非对称客户端会被丢掉，netns 实测），`conf.all=2` 的宿主上按设计拒绝启动；只覆盖一个方向（LAN 主机伪造 WAN 源仍被转发，属 v0.3.1）与 IPv4。**因此“默认路径的标准缺口已清零”的说法不成立，条件句才是准确的说法**；`nat-netfilter` 对照实现另有 P0-3 两项缺口（规则不含 `iifname`——而 `iifname` 本身不是源校验——与 conntrack 超时整体委托宿主 sysctl）。该切片不表示 dnsmasq 替代完成，也未交付 eBPF 数据面、透明代理、出口选择、PPPoE/WAN 接入、DHCPv6/RA、PXE/iPXE/TFTP、relay/ProxyDHCP、权威区、DNSSEC 或缓存；XDP 已移出 v1.0（产品拓扑的 e1000 驱动无 native XDP），eBPF ownct 属 v0.3.1——**该版本边界是 ownct 数据面 + 源地址校验的 eBPF 实现 + 真实回环**（当前的 ownct 回环只有布局级 4/4 证据，端口分配/双表写入顺序/半对处理/ICMP·分片·hairpin·GSO·多核都还没有代码）。不表示 R3 完成或 R1–R6 已完成。**

## 版本与发布合同

当前工程版本为 [`VERSION`](./VERSION) 中的 **0.3.0**，变更加[变更日志](./CHANGELOG.md)管理。版本遵循 SemVer；`v0.x` 表示工程迭代版本，用于标识源码、生产切片、探针与验证证据的快照，不承诺稳定 API、配置格式或数据迁移兼容，也不表示完整产品验收。当前公开合同为配置 `version=1`、API/观测响应 `schema_version=1`、健康检查携带包版本与 `source_revision`；CLI 失败输出具名 `stage` 的结构化错误。**`v1.0.0` 只有在路线图 R1–R6 与最终完成判据全部满足、完整设计功能真实兑现并取得发布证据后才能发布**；达到某个探针、生产切片或内部演示节点不得提前升级主版本。

```bash
make version-show                 # 读取 VERSION
make version-check                # 校验 VERSION、生产/probes Cargo workspace/lock 与 CHANGELOG 一致
make version-bump VERSION_BUMP=patch  # 默认同步 VERSION/CHANGELOG/Cargo workspace/lock，并自动复检
```

发布前须由 `deepseek-official/deepseek-flash` 在三个独立上下文分别复审集成与证据、WebUI 与无障碍、Rust/API 与形式化。三方对同一候选全部批准且无 blocker，方可提交批准清单，依次运行 `make review-candidate`、`make verify`、`make verify-all`、`make version-check`。在干净提交上重跑双档 KVM 和浏览器验证、绑定产物哈希后，才可创建 `vX.Y.Z` annotated tag。见[复审记录](docs/research/v0.3.0-review-record.md)和[发布记录](docs/product/v0.3.0-release-record.md)。

## 设计评审入口

- [完整交付路线图](./ROADMAP.md)：当前成熟度、先完善整个设计图景，再推进技术验证、全功能实现及迁移发布的依赖与退出条件。
- [v0.3.0 发布记录](./docs/product/v0.3.0-release-record.md)：LAN 切片范围、版本/API 合同、诚实标注的验证证据（含证据漂移与待复跑项）、已知限制与审查状态。
- [v0.3.0 LAN 设计合同](./docs/product/v0.3.0-lan-design.md)：`loimi-core::lan` 的公开 seam、配置/租约/DHCP wire/DNS 转发/NAT 所有权/生命周期合同与失败关闭。
- [v0.3.0 DHCP/DNS/转发实测报告](./docs/research/v0.3.0-multi-vm.md)：两档上游地址对照、源地址校验、租约恢复与清理。
- [v0.3.0 公开标准符合性审计 v2](./docs/research/v0.3.0-standards-compliance.md)：以 RFC 一手原文逐条判 DHCPv4/DNS/转发/NAT，列出必修项与未覆盖项。**v2（2026-12-12）推翻了 v1 四处判定**：`iifname` 是匹配限定符、**不是**源地址校验（实测加它反而让 WAN 侧伪造包以原源地址离开；正解是 filter forward 链的 `drop`）；该缺口**在默认档 `nat-none` 同样成立且更严重**，v2 单列 **P0-A（当时未实现，后由 task-220 以条件性 `rp_filter` 实现）**，P0-3 降为对照面的已知缺口；P0-1 的服务器义务是 **SHOULD** 不是 MUST；conntrack 超时里 `tcp_timeout_time_wait` 被 RFC 5382 §3 明确排除、**不是偏差**，真偏差是 `fin_wait`/`close_wait`（established，下限 7440s）与 `syn_sent`/`syn_recv`/`last_ack`/`close`（下限 240s）。
- [v0.3.1 数据面架构对比](./docs/research/v0.3.1-datapath-architecture-comparison.md)：纯 eBPF ownct vs nf_conntrack kfunc vs nftables 的一手实测，以及"生产默认不含 netfilter、XDP 移出 v1.0"的裁定依据。
- [v0.3.0 复审记录](./docs/research/v0.3.0-review-record.md)：独立复审锚点（`v030-flash`/`v030-webui`/`v030-rust`）；首轮 4 blocker / 12 major / 20 minor 与二复审 B3/M7/M8、WebUI 刷新锁、确认轮 M9/B4 与三个 WebUI minor 的修复映射，以及**最终确认 pending** 状态。
- [v0.2.0 发布记录](./docs/product/v0.2.0-release-record.md)：网络写入切片的历史范围、证据与独立审查状态。
- [v0.2.0 WebUI 设计](./docs/product/v0.2.0-webui-design.md)：写入口、operation 呈现与后端最终字段合同。
- [v0.2.0 复审记录](./docs/research/v0.2.0-review-record.md)：历史首轮/二复审/三复审与各轮修复映射，以及 Flash 三视角批准。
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
make verify-formal-lan      # 仅 v0.3.0 LAN 状态机模型（不替代完整 formal 层）
./scripts/verify-all.sh      # make verify-all 的薄包装
```

`make verify` **不包含** 生产切片、WebUI、三 VM 或 Rust 探针检查；需要完整覆盖时必须运行 `make verify-all` 或 `scripts/verify-all.sh`。`verify-all` 的八个前置按 Makefile 声明顺序为 `verify`、`version-check`、`probe-verify`、`product-test`、`webui-verify`、`product-vm-verify`、`map-probe-verify` 与 `timer-probe-verify`；任一前置失败都会使整体非零，不能用另一层通过代替。WebUI 真实浏览器验收使用合同形状的 fixture API，不等于生产后端联调；三 VM 场景也不等于完整网络底座。浏览器层要求 `WEBUI_PYTHON` 指定的解释器安装 Selenium 4、所选浏览器 binary 与匹配 driver；可用可选 `make webui-browser-env` 创建 `tests/webui/.venv` 后复现，详见[验证编排 §4.2](./docs/verification-orchestration.md#42-leptos-csr-webui)。入口合同见[验证编排 §4](./docs/verification-orchestration.md#4-一键入口与退出语义)。

v0.2.0 写路径的固定顺序是 **读取 config revision → 无持久化副作用的 plan → 绑定 plan/revision/idempotency key 的 apply → 查询 operation → readback**。`applied` 只能由 owner 在 readback 命中后确认；`persisted`、`applied`、`actual` 三列不得合并为单一成功布尔。提交超时、不可达或 5xx 按结果未知处理，只允许按原幂等 key 重查，不自动重发。当前后端已提供按 key 查询，但不提供 operation 列表或取消。

v0.3.0 的 LAN 生命周期固定顺序是 **`start`：取跨进程租约锁（`<lease_path>.lock`）→ 能力探测 `nat.availability()`（不足即 `nat_unavailable`，phase 仍 `已停用`、账本未打开、零 `nft` 调用）→ 打开租约账本（恢复）→ 构造 DHCP/DNS 处理器 → `nat.apply()` → 绑定 67 与 DNS UDP/TCP → 发布句柄 → `Running`；`stop`：先 `runtime.stop()` 解绑 → `nat.remove()` → 释放账本与锁**，两步都成功才报 `已停用`。清理失败时报告 `需恢复` + 具名 reason（`bind_failed_after_nat_rollback`、`bind_failed_and_nat_cleanup_failed`、`lan_stop_incomplete: …`、`nat_drift: …`），不压成布尔，也不谎报成功。第二个进程在读写租约、`nft`、`bind` 之前即被具名拒绝（`409 lan_already_running`，零副作用）。`status` 只读：它读后端观测与租约计数，但不写租约文件。**源地址校验（P0-A）与转发记录属同一次裁决**：先取得命名空间**转发记录**（`lan.forwarding_state_path`，**默认按命名空间化身派生 `/run/loimi/forwarding-<inode>-<cookie>.toml`**，B7 之前是全局的 `/run/loimi/forwarding.toml`，`owner` 是租约摘要、v3 记录自带 `netns_id`/`boot_id`/`netns_cookie`），再写 WAN 入口的 `rp_filter=1`；失败先还反向路径、再还 `ip_forward`，两笔债分别报 `nat_residual: source_validation_pending` 与 `nat_residual: forwarding_restore_pending`。反向路径记录是独立文件（默认 `/run/loimi/source-validation-<inode>-<cookie>.toml`）、同一 owner、自己的 `flock`：非拥有者 `source_validation_foreign` 且零 sysctl 写；记录属于另一个化身或另一次启动则是 `source_validation_foreign_namespace`，同样零写。B9：`start` 和 `stop` 对五类记录冲突统一返回 409、具名原因和对应的 `operator_action`。升级时检查旧共享路径和仅含 inode 的旧路径，遇到旧记录先拒绝并提示核对原基线，不静默接管或覆盖。

**状态面四个字段里 `source_validation_strict` 才是证据**，策略词不是（`conf.all=2` 的宿主上策略词仍是 `rp_filter` 而 `strict=false`，且 `apply` 会在那种宿主上以 `source_validation_override` 拒绝启动）。LAN 配置**只归 `loomi.toml` 所有**，API 没有配置写入口。**默认档只转发（`nat-none`）且开箱可启动（task-213）**：`nat_backend` 默认 `none`、`masquerade` 默认 `false`，两者一致，所以只写必需字段的 `[lan]` 段可以直接 `start`（转发路径，不装规则、不需要 `nft`）；此前的组合相反（要求改写却无改写后端），使每次开箱 `start` 都在打开账本前被 `nat_unavailable` 拒绝——修的是默认值，不是放宽拒绝：显式 `nat_backend = "netfilter"` 仍必须配显式 `masquerade = true`，省略与显式 `false` 各有具名拒绝；默认档显式要求改写仍被 `nat_unavailable` 裁决拒绝；`nat_backend` 的未知词、`ebpf`、未编译后端各有具名拒绝。**表归属由表级 comment 判定（B4，仅 `nat-netfilter` 档；B5 又并入租约路径摘要，身份串是 `loimi-lan:<lan_cidr>:<16 位十六进制>`）：** 链名是每台网关共用的常量，只凭链形会把另一个子网的切片误判为可接管；comment 缺失、不匹配或属于另一子网一律 `nat_foreign_table` 零改动拒绝，`stop_stopped` 也不得删除他人表。仍未参数化的是表名与端口，所以两个不同池的切片只能互相拒绝，不能各用一张表。**租约路径必须绝对（B6）：** `lease_path` 是切片身份（锁名 `<lease_path>.lock` 与表 owner 摘要都只由拼写决定，刻意不规范化），而 `open(2)` 解析的是拼写 + 工作目录，因此相对拼写会让**一份身份对应多份文件**（两个从不同目录启动的网关持同一把锁、互不排斥）；`enabled = true` 时非绝对路径在 `config_lan` 阶段具名拒绝，拒绝发生在建 plan 之前，所以被拒的配置既没有身份也没有 plan。`make verify-formal` 现在同时跑 v0.2.0 network-operation 与 v0.3.0 LAN（**六半**：`lease_book`/`lifecycle`/`dhcp_wire`/`dhcp_request`/**`config_gate`**/**`forwarding_owner`**，合计 **11,127,346** 状态×事件对、**88** 个 mutant、**159** 项契约测试、**133** 条打印不变式；第五半 `config_gate` 不是状态机，只建模 `LanConfig::validate` 一层，第六半 `forwarding_owner` 建模命名空间转发记录自身的认领/写入/释放协议，B7 给它和第五半各加了命名空间维度）两个独立模型；`make verify-formal-lan` 是只跑 LAN 模型的聚焦入口，不能替代完整 formal 层。`make product-test` 依次跑默认构建与 `--features nat-netfilter` 构建两个合同的测试。

B9 修改了 9 个 gateway 源文件，`v030-release16` 仅作历史记录。`v030-release18`（默认）和 `v030-release18-escape`（对照）各通过 23/23 个标记与 98 项源码校验，虚拟机和收据均清理完毕。上游分别看到 `10.14.0.100`（保留租约地址）与 `10.13.0.1`（改写为网关地址）。指定 WAN 入口时，两档均为 strict，异常源 0/6 到达、控制包 2/2 到达、LAN HTTP 200。两档只绑定 `1bd4c0a` 上的未提交工作树，不能签署发布提交。场景显式设置 `lan.forwarding_state_path`，没有验证默认派生路径、旧记录迁移、跨命名空间或跨化身拒绝及跨启动恢复。

浏览器结果只从 `webui/artifacts/browser-report.json` 读取，包括运行标识、检查名与数量、截图和 dist 摘要。核验时用 `tests/webui/report.py` 对照当次 `webui/dist`；报告不能替代真实后端或 KVM 证据。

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
