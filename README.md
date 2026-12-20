# Loimi

全 Rust 的统一网关、透明代理与任意协议应用流量处理平台。目标是整合 Landscape 与 dae 的完整功能，并把 dnsmasq 的相关网络功能（DHCP 地址服务与启动、PXE/iPXE、TFTP 交付、relay/ProxyDHCP 及其 DNS 角色）作为已确认的覆盖目标纳入网络基础；通过专门协议模块和 around 扩展承载身份路由、内容提取与改写、业务观测、记账及自动化。设计另以 MCP 引入受限 Agent，增强流量分析、应用制作、调试和跨域能力组合。HTTP 是重要场景，非 HTTP TCP/UDP 和其他协议同样属于扩展范围；TLS 终结是可选分支。

**统一产品通过多个自治模型协作。** 网络、流量承载、各协议、各应用业务和扩展运行时各有自己的身份、规则及生命周期，通过明确的 interface 连接；不把所有协议化约为 HTTP 交换。

**所有已交付 module 和具名能力都可热启停。** 默认由 Loimi 接管 Landscape、dae、dnsmasq 的已纳入重叠角色；用户也可按角色和作用域显式保留外部 provider。启停须在进程持续运行时完成，并分别报告配置、真实行为和资源交接结果，而非只切换一个状态位。

**网关基础功能不要求设备安装 CA。** “信赖网络”是在指定范围内信任 CA 的客户端关系视图，不是全局设备类型；同设备不同应用也可能不同。依赖相应 TLS 明文的功能按终结条件启用；其他协议的高级能力不因此受限，无需拓扑分离。

**基础网关。** 网关模式下，声明 `wan` 时默认启用内置 eBPF NAT 和 ownct 连接跟踪。ownct 使用 Rust `aya-ebpf`，由 Aya 在 WAN 的 ingress 和 egress 仅通过 TCX 挂载。要求 Linux 6.6+，挂载失败时不得回退。设置 `lan` 的 `masquerade #false` 可关闭地址转换。单独配置 LAN 默认只转发。静态 WAN 会自动补回缺失的默认路由，`mode "dhcp"` 使用内建 DHCPv4 客户端。默认构建将 WebUI 与 ownct eBPF 对象嵌入单个 `loimi` 可执行文件，WebUI 也可独立打包，见[部署指南](./docs/product/gateway-quickstart.md)。当前配置系统见[v0.5.0 设计与验收](./docs/product/v0.5.0-config.md)。历史 LAN 切片见 [v0.3.0 发布记录](./docs/product/v0.3.0-release-record.md)。

**远程管理面（v0.7.0，代码与本地验证完成，尚未打标签/发布）。** Loimi 通常无头运行，管理员在主机之外完成整个生命周期。v0.7.0 把嵌入式 WebUI 作为主要管理面：单管理员账号 + 密码规则/TOTP/恢复码 + 服务端会话 cookie/CSRF，首次引导通过启动日志中的一次性 bootstrap 链接完成（不自动登录），远程 CLI 使用 `--server`/`--ca` 与 TLS；非回环管理监听必须启用 TLS。恢复同时有本地 `loimi admin` 与 TLS + Bearer 的远程 admin 路径；维护窗口可在 WebUI/API 完成；订阅写入可写 `proxy.subscription-store`，不写只读的 systemd 凭据副本。验收向量与证据见 [v0.7.0 验收](./docs/product/v0.7.0-acceptance.md)。**v0.7.0 的代码与本地验证已完成（产品测试、浏览器门禁、真实二进制脚本、静态/集成/构建/VM 检查），但尚未创建独立审查批准、签名提交或 annotated tag，也未发布；`VERSION` 的本地升级不构成发布。**

## 命令行

运行 `loimi` 查看命令，`loimi --help` 查看示例。单文件试用请在自己的空私有目录运行 `loimi quickstart`，然后打开启动日志中的一次性 bootstrap 链接创建管理员账号并登录。手动部署可先用 `loimi config init` 生成配置，编辑后用 `loimi config check` 预检。

```sh
loimi status
loimi --server https://gw.example:8787 --ca ca.pem status
loimi admin reset-password --remote
loimi admin reset-bootstrap --remote
loimi interface list
loimi wan status
loimi quota list
loimi maintenance status
loimi proxy subscription --help
```

终端显示摘要，管道输出 JSON。远程命令使用 TLS 与配置中的管理令牌作为 Bearer 凭据；WebUI 登录使用服务端会话，不把令牌写入浏览器存储。安装器随二进制部署补全；仅下载单文件时运行 `loimi completion bash --install`，将 `bash` 换成所用 shell。见[命令参考与六种 shell 的加载方式](./docs/product/cli.md#shell-补全)。

## 版本与发布合同

用户配置采用 KDL v2，默认文件为 `loimi.kdl`。先读[配置手册](./docs/product/configuration.md)，再按[部署指南](./docs/product/gateway-quickstart.md)预检和启动。远程管理、TLS、账号/引导与恢复见[配置手册](./docs/product/configuration.md#tls-与远程访问)、[引导与恢复](./docs/ui/bootstrap.md#6-恢复)与[CLI](./docs/product/cli.md#远程恢复与本地逃生)。

当前工程版本以 [`VERSION`](./VERSION) 为准，变更由[变更日志](./CHANGELOG.md)管理。版本遵循 SemVer；`v0.x` 表示工程迭代版本，用于标识源码、生产切片、探针与验证证据的快照，不承诺稳定 API、配置格式或数据迁移兼容，也不表示完整产品验收。当前公开合同为配置 `schema 1`、API/观测响应 `schema_version=1`、健康检查携带包版本与 `source_revision`；CLI 使用 `-o json` 时执行失败输出具名 `stage` 的结构化错误。**`v1.0.0` 只有在路线图 R1–R6 与最终完成判据全部满足、完整设计功能真实兑现并取得发布证据后才能发布**；达到某个探针、生产切片或内部演示节点不得提前升级主版本。

### 查看和发布

`make version` 在本地显示工作树、当前标签、下一版本号和已提交的待发布变更。它不会连接远端，也不是升版的前置步骤。

| 场景 | 操作 |
| --- | --- |
| 本地升版 | 单独运行 `make major`、`make minor`、`make patch` 或 `make dev` |
| 独立审查全部批准后 | `make release` 校验候选和日志，执行产品验收与 `verify-all`，原子推送分支和附注标签 |

例如在 `0.5.0` 执行 `make dev` 得到 `0.5.1-dev.1`。再次选择 `dev` 得到 `0.5.1-dev.2`，选择 `patch` 转为 `0.5.1`。签名仍需可用的密钥。

**升版只改本地。** 在完整克隆中获取标签，完成开发提交的整理和重签，在干净的 `master` 上运行升版命令。它同步版本、Cargo 元数据和[更新日志](CHANGELOG.md)，签名提交、创建附注标签并生成审查收据。按[独立复审流程](docs/verification-orchestration.md#1-独立复审)交给三位独立审查者。收据只记录候选身份。三份报告均须批准且无阻断项。保留该提交为 HEAD，直到发布完成。

**失败后先看 `make version`。** 签名失败且未产生提交时，修复签名环境后重试升版。若提交已成功但标签缺失，核对 HEAD 和版本号后补建对应附注标签。若仅收据生成失败，执行 `make review-candidate`。网络中断后直接重试 `make release`，远端分支和标签都与候选完全相同时会跳过推送。

**工具与维护。** 首次使用可通过 `make changelog-install` 安装 [git-cliff](https://git-cliff.org/) 2.14.2，或使用系统安装及 `GIT_CLIFF` 绝对路径。日常无需手动生成日志。`make version-help` 列出维护命令。日志按[项目模板](cliff.toml)和实际标签分组，早期说明见[历史存档](docs/product/changelog-archive.md)。

## 构建和测试

`make` 显示常用命令，`make help-all` 展开领域入口。使用 `make build` 构建网关与独立界面包，`make test` 运行本地测试，`make check` 执行静态检查和 lint，`make accept` 运行单文件与三机验收。

根 Makefile 提供补全入口。[依赖图](./mk/graph.mk) 按产品、验证和发布加载配方。Python 测试使用 Linux fork，默认最多四个进程。可用 `python3 tools/parallel_tests.py -s tests -p 'test_*.py' -j 2` 单独运行。Rust 由测试框架调度，可通过 `RUST_TEST_THREADS` 调整。Make 的 `-j` 只控制目标并发。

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
- [管理 Web UI 设计](./docs/ui/README.md)：v0.8.0 完整重构的设计基线（[`webui-redesign.md`](./docs/ui/webui-redesign.md)）、39 视图设计（[`view-design.md`](./docs/ui/view-design.md)）、62 能力覆盖总账（[`capability-ledger.md`](./docs/ui/capability-ledger.md)）、视觉规范、信息架构与核对记录。v0.8.0 重写 WebUI（Leptos CSR + 手写 Canvas 2D/WebGL2）；旧 v0.1.0–v0.7.0 界面与验收证据已作废。
- [领域语言地图](./GLOSSARY-MAP.md)：各模型独立的词汇表；[产品用语](./GLOSSARY.md)仅保留跨产品概念。

## 生产切片验证与 R2 技术探针

```bash
make verify                 # static/integration/build/vm 四类检查
make version-check          # VERSION、Cargo workspace/lock 与 CHANGELOG 一致性
make product-test           # loimi-core/loimi 的 API、DNS、配置与 CLI 测试
make webui-verify           # Leptos 构建、wire-contract 测试与真实浏览器验收
make product-vm-verify      # gateway/client/upstream 三 VM 真实场景及证据门禁
make verify-all             # 以上五个必需前置聚合
make verify-integration     # LAN、网络行为和生产接口回归
./scripts/verify-all.sh      # make verify-all 的薄包装
```

`make verify` **不包含** 生产切片、WebUI、三 VM检查；需要完整覆盖时必须运行 `make verify-all` 或 `scripts/verify-all.sh`。`verify-all` 的五个前置按 Makefile 声明顺序为 `verify`、`version-check`、`product-test`、`webui-verify` 与 `product-vm-verify`；任一前置失败都会使整体非零，不能用另一层通过代替。WebUI 真实浏览器验收使用合同形状的 fixture API，不等于生产后端联调；三 VM 场景也不等于完整网络底座。浏览器层要求 `WEBUI_PYTHON` 指定的解释器安装 Selenium 4、所选浏览器 binary 与匹配 driver；可用可选 `make webui-browser-env` 创建 `tests/webui/.venv` 后复现，详见[验证编排 §4.2](./docs/verification-orchestration.md#42-leptos-csr-webui)。入口合同见[验证编排 §4](./docs/verification-orchestration.md#4-一键入口与退出语义)。

**v0.7.0 本地验证（2026-12-18）**：`cargo test -p loimi`（lib 128、bin 30、auth 10、observability 8、operations 6、product 29、subscriptions 7）与 `loimi-core` 535 项通过；`webui-test`（test_webui 86、test_entry_contract 11、test_charts 20）与 `cargo test -p loimi-webui` 188 项通过，webui fmt/clippy 干净；浏览器门禁 `browser_test.py` 在 Firefox 164.0a1 上通过 814 项检查（48 张截图，`webui/artifacts/browser-report.json`，dist sha256 `d138ded36db24605…`）；`single_binary.py`、`package_browser.py`、`multi_browser.py`、`wan_browser.py` 真实二进制脚本全部通过；`packaging/test-install.sh` 与 `tests/single_boot.py` 通过；`verify-static`、`verify-integration`、`verify-build`、`verify-vm` 通过（`verify-vm` 在修复来宾 initramfs 后通过）。**尚未完成**：独立审查、签名提交/annotated tag、`make release` 与发布；`product-vm-*` 产品级 KVM 场景未作为 v0.7.0 发布证据运行。

v0.2.0 写路径的固定顺序是 **读取 config revision → 无持久化副作用的 plan → 绑定 plan/revision/idempotency key 的 apply → 查询 operation → readback**。`applied` 只能由 owner 在 readback 命中后确认；`persisted`、`applied`、`actual` 三列不得合并为单一成功布尔。提交超时、不可达或 5xx 按结果未知处理，只允许按原幂等 key 重查，不自动重发。当前后端提供按 key 查询与有界 operation 列表（`GET /api/v1/operations`，v0.7.0 起），不提供 operation 取消。

v0.3.0 的 LAN 生命周期固定顺序是 **`start`：取跨进程租约锁（`<lease_path>.lock`）→ 能力探测 `nat.availability()`（不足即 `nat_unavailable`，phase 仍 `已停用`、账本未打开）→ 打开租约账本（恢复）→ 构造 DHCP/DNS 处理器 → `nat.apply()` → 绑定 67 与 DNS UDP/TCP → 发布句柄 → `Running`；`stop`：先 `runtime.stop()` 解绑 → `nat.remove()` → 释放账本与锁**，两步都成功才报 `已停用`。清理失败时报告 `需恢复` + 具名 reason（`bind_failed_after_nat_rollback`、`bind_failed_and_nat_cleanup_failed`、`lan_stop_incomplete: …`、`nat_drift: …`），不压成布尔，也不谎报成功。第二个进程在读写租约、`bind` 之前即被具名拒绝（`409 lan_already_running`，零副作用）。`status` 只读：它读后端观测与租约计数，但不写租约文件。**源地址校验（P0-A）与转发记录属同一次裁决**：先取得命名空间**转发记录**（`lan.forwarding_state_path`，**默认按命名空间化身派生 `/run/loimi/forwarding-<inode>-<cookie>.toml`**，B7 之前是全局的 `/run/loimi/forwarding.toml`，`owner` 是租约摘要、v3 记录自带 `netns_id`/`boot_id`/`netns_cookie`），再写 WAN 入口的 `rp_filter=1`；失败先还反向路径、再还 `ip_forward`，两笔债分别报 `nat_residual: source_validation_pending` 与 `nat_residual: forwarding_restore_pending`。反向路径记录是独立文件（默认 `/run/loimi/source-validation-<inode>-<cookie>.toml`）、同一 owner、自己的 `flock`：非拥有者 `source_validation_foreign` 且零 sysctl 写；记录属于另一个化身或另一次启动则是 `source_validation_foreign_namespace`，同样零写。B9：`start` 和 `stop` 对五类记录冲突统一返回 409、具名原因和对应的 `operator_action`。升级时检查旧共享路径和仅含 inode 的旧路径，遇到旧记录先拒绝并提示核对原基线，不静默接管或覆盖。

网关配置、安装和验证见[部署指南](./docs/product/gateway-quickstart.md)。

B9 修改了 9 个 gateway 源文件，`v030-release16` 仅作历史记录。`v030-release18`（默认）和 `v030-release18-escape`（对照）各通过 23/23 个标记与 98 项源码校验，虚拟机和收据均清理完毕。上游分别看到 `10.14.0.100`（保留租约地址）与 `10.13.0.1`（改写为网关地址）。指定 WAN 入口时，两档均为 strict，异常源 0/6 到达、控制包 2/2 到达、LAN HTTP 200。两档只绑定 `1bd4c0a` 上的未提交工作树，不能签署发布提交。场景显式设置 `lan.forwarding_state_path`，没有验证默认派生路径、旧记录迁移、跨命名空间或跨化身拒绝及跨启动恢复。

浏览器结果只从 `webui/artifacts/browser-report.json` 读取，包括运行标识、检查名与数量、截图和 dist 摘要。核验时用 `tests/webui/report.py` 对照当次 `webui/dist`；报告不能替代真实后端或 KVM 证据。2026-12-18 的 v0.7.0 浏览器门禁为 Firefox 164.0a1、814 项检查、48 张截图（run `20261218T051820Z-e8e795b6`，dist sha256 `d138ded36db24605…`）。

### 已退役的 R2 技术探针

三个探针均已从仓库移除，以下为历史证据。

R2 首条 Rust/Aya TCX ingress 探针已在真实 KVM 客户机中通过：加载、attach、隔离 netns 跨 veth 计数及 detach 后计数停止且数据面仍通，并包含 negative/positive/detach 对照。证据见[TCX 真实 KVM 实测报告](./docs/research/r2-aya-tc-probe-run.md)与[工具链研究](./docs/research/r2-aya-toolchain.md)。

第二条 Rust/Aya map-in-map 双槽探针已在真实 KVM 客户机中通过：两个 distinct `PerCpuArray` inner map 装入 `ArrayOfMaps`，TCX ingress 计数从 slot0 增长切换为 slot1 增长，切换后旧槽在静默观测窗口内冻结，detach 后双槽均冻结；negative control 无流量时按阈值失败。API 与工具链事实见[map-in-map 研究](./docs/research/r2-map-in-map-toolchain.md)，历史证据见[map-in-map 真实 KVM 实测报告](./docs/research/r2-map-in-map-run.md)，四模型 findings、修复与批准见[独立复审记录](./docs/research/r2-map-in-map-review-record.md)。

第三条 Rust/Aya `bpf_timer` 回调 primitive 探针已在真实 KVM 客户机中通过：未初始化零增量、arm 边沿 control=2、10ms callback 自续期在 500ms 内增长 50 ticks、cancel 后 ≥800ms 零增量、detach 后计数不变。API 与工具链事实见[bpf_timer 研究](./docs/research/r2-bpf-timer-toolchain.md)，历史证据见[bpf_timer 真实 KVM 实测报告](./docs/research/r2-bpf-timer-run.md)，四模型 findings、修复与批准见[独立复审记录](./docs/research/r2-bpf-timer-review-record.md)。**四模型已最终批准 `timer-step5-final-kvm-1` 候选；真实 KVM 同时覆盖 cancel 后 re-arm 再增长，以及 arm 后失败经真实控制流量 stop ACK 清理。R2 仍未完成。**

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
