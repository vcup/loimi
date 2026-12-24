# 验证编排与组织策略

适用于 v0.4.0 起。v0.7.0 的产品准入以 [v0.7.0 验收](product/v0.7.0-acceptance.md) 为准，历史基线见 [v0.4.0 验收](product/v0.4.0-acceptance.md)。历史验证方法和耗时见 `git show 4b9ab3a:docs/verification-orchestration.md`。

机器可读策略见 [`config/verification.json`](../config/verification.json)。[`tools/verify.py`](../tools/verify.py) 消费该配置执行检查并生成报告；本文与配置冲突时，先修复策略或实现，不得由执行者临时选择更弱的规则。

## 1. 独立复审

在干净、非浅克隆的仓库执行 `make major`、`make minor`、`make patch` 或 `make dev` 后自动生成候选收据。若仅生成收据失败，在相同的干净 HEAD 上运行 `make review-candidate` 重试。`config/review-manifest.json` 规定视角，不存放旧版本批准。无需特定模型。三个不同的独立审查者分别检查集成与证据、WebUI 与无障碍、运行时与 API 测试。提交历史中的作者、提交者与共同作者不能自批。

在 `artifacts/review/` 下分别收取 `integration-evidence.json`、`webui-accessibility.json`、`runtime-api-tests.json`。每份含 `schema_version: 1`，`perspective` 为文件名去掉扩展名，`reviewer` 为审查者小写邮箱，`candidate` 包含 VERSION 的 `version` 和候选凭据的 `commit`、`diff_sha256`。只有真实批准才能写 `status: approved` 和整数 `blockers: 0`。`evidence` 是非空数组，元素为相对 `evidence/` 子树的 `path`（含 `evidence/` 前缀）和文件 `sha256`；各视角证据集合不能完全相同。重新提交后重新取证。

默认由发布人从独立渠道确认身份，摘要只能核验内容一致，不能证明来源。设置本地 Git `loimi.reviewAllowedSignersFile` 为仓库外绝对路径，即要求每份 `.json.sig` 都通过 SSH 验签，命名空间 `loimi-release-review`，三个签名密钥必须不同。

## 2. 四类必需检查

依次执行 `verify-static`、`verify-integration`、`verify-build`、`verify-vm`。必需项未通过后停止，后续结果为 `not_run`，不能以部分通过宣称完整验收。

编排器直接测试 1,296 种状态向量。集成门禁运行 [LAN 用例](../tests/lan_contract/README.md)、[网络操作回归](../tests/network_contract/README.md)、Rust 单元测试和真实产品服务、CLI/API 用例。不从旧结果文件读取答案。

## 3. Makefile 是一级代码

根 [Makefile](../Makefile) 与 [`mk/*.mk`](../mk/) 是一级代码，不是临时脚本或文档附件。维护规则：

1. **根入口、分域实现。** 根 Makefile 负责公共默认目标、帮助和按域 include；静态、形式化、构建、VM 配方分别放入领域片段。领域片段不得互相复制命令。
2. **可读、可维护。** 目标名表达用户意图，依赖显式声明，公共变量集中定义；`.PHONY` 覆盖非文件目标。复杂逻辑放在可测试的 Python 工具中，Makefile 负责编排，不在 shell 单行代码中隐藏业务规则。
3. **可发现。** `make help` 列出 `verify`、四个分项入口及其用途。环境变量默认值显式可见，允许覆盖但必须记录到证据；VM helper 始终收到显式 URI 与 VM 名。
4. **失败关闭。** 必需命令缺失、非零退出、超时、不可用或阻塞均使 `make verify` 非零；不得用 `-` 前缀、`|| true`、条件跳过或把失败改成 warning。
5. VM 超时和中断必须保留清理时间。只清理有匹配所有权凭据的资源，清理失败保留现场。
6. **与代码同等审查。** Makefile 的增改必须带测试；测试目标失败、帮助入口缺失、配置与目标漂移都构成审查发现。不得绕过 Makefile 直接手写命令后宣称统一入口通过。
7. 根 Makefile 串行执行，避免争用回环端口与虚拟机。

## 4. 一键入口与退出语义

```bash
make verify                 # 通用基座必需检查：static/integration/build/vm
make version-check          # VERSION、生产 Cargo workspace/lock 与 CHANGELOG 一致性
make review-candidate       # 仅在需要重新生成审查收据时使用
make product-test           # loimi-core/loimi 生产后端测试
make webui-verify           # Leptos 构建、wire-contract 测试与真实浏览器验收
make product-vm-verify      # gateway/client/upstream 三 VM 场景与证据门禁
make verify-all             # 聚合五个必需前置
./scripts/verify-all.sh      # make verify-all 的薄包装
make help                    # 查看入口与用途
```

`make verify` 只覆盖通用基座的 static/integration/build/vm 四类检查，**不包含**生产后端、WebUI、三 VM。`make verify-all` 有五个必需前置，按 Makefile 声明顺序为 `verify`、`version-check`、`product-test`、`webui-verify` 与 `product-vm-verify`；`scripts/verify-all.sh` 以 `exec make verify-all "$@"` 转发，因此也覆盖完整五层，而不是只转发到 `make verify`。

诊断时可单独运行各层入口，但**分项通过不等于完整验证通过**。通用基座结论取 `make verify` 的聚合报告；完整工程结论取 `make verify-all` 或 `scripts/verify-all.sh` 的运行结果，并同时保留通用聚合报告、后端测试、WebUI 测试/浏览器产物、三 VM 生命周期与串口证据。五个前置中任一目标失败、不可用、被阻塞或缺少本轮证据都会使 `make verify-all` 整体非零，不能用另一层通过代替。`verify-all` 已包含 `make version-check`，但仍不替代独立审查、候选 receipt 或发布授权，也不自动授予打 tag 许可。

每次 make 调用若未显式提供 `VERIFY_RUN_ID`，都会生成一个唯一值并导出给子进程。默认 initramfs、serial、state 与 VM evidence 路径都包含该 run id，因此裸 `make verify-vm` 或 `make verify` 可以连续重跑，不会覆盖上一轮产物或证据。需要关联多轮结果时应显式复用同一个 `VERIFY_RUN_ID`；自定义 serial 路径仍必须事先不存在，helper 拒绝覆盖，不能借 run id 语义改写这一保护。

### 4.1 生产后端与 CLI

`make product-test` 串行运行核心和网关测试。另用 `make product-single-test` 验收发行二进制、安装、隔离网络和浏览器。

这些测试证明当前源码的单元与进程内合同，不证明目标内核/硬件、真实上游多样性、透明代理或完整网络产品。它们不能替代通用 VM 层或三 VM 层。宿主无 `unshare -rn` 时 LAN 命名空间用例打印 `LAN_NAMESPACE_SKIP` 而非静默通过。

**LAN 生命周期调用仍不可取消；`restart_process` 仍是未答复 HTTP 调用的唯一出口（Rust 二复审 M8）。** `start`/`stop` 跑在不可取消的阻塞线程上，没有线程级取消、needs_recovery 隔离或 in-process 自愈，也没有健康探针重试；因此 `503 lan_outcome_unknown` 与 `409 lifecycle_busy` 两个 `unresolved` 信封都在 `details` 里给出 `operator_action=restart_process` 与 `operator_action_note`（词取自 `lan_api::LAN_OPERATOR_ACTION` 单一常量，API 与 CLI 引用同一个词，不各自拼写；当前 WebUI 没有 `/lan` 视图，不呈现该动作），而**已知拒绝**（`lan_already_running`、`lease_lock`、`already_started` 等）**不带**该字段——让这些操作员重启进程会杀死一个健康网关。**进程 SIGTERM 收尾现在有界**：正常 SIGINT/SIGTERM 路径仍快速清理并 exit 0；`serve --start-lan` 与 `serve` + `POST /api/v1/lan/start` 的 LAN 切片在 SIGTERM 时会被释放（管理 HTTP drain 自身 2s，等待 data-plane driver 有约 12s 界，清理中等待 LAN gate/事务释放与最终 `LanSurface::shutdown()` 每步约 2s，Tokio runtime 用 `shutdown_timeout` 约 2s 兜底）。若清理未能确认（worker 仍占用 gate/事务、driver 未在宽限内完成或最终 LAN 释放失败/超时），进程仍在界内退出但非零，stderr 输出 `status=failed`、`stage=serve`、`kind=stop_incomplete` 的失败信封并记录 WARN 日志（含 shutdown requested 与未确认项）；它不误报为 `outcome_unknown`/`lifecycle_busy`，也不加 `restart_process`（那是 HTTP 未答复调用的出口）。超时后由 OS 关闭 fd 释放 lease flock；仍持有 gate 的 worker 不会被请求侧强行释放。**证据**：`backend.rs` 的卡死用例仍只在同一进程内制造超时并读 status；新增真实 FIFO 卡死 SIGTERM 回归在生产二进制中以无 writer 的 FIFO 作为 `lan.lease-path`——场景 A `serve` + `POST /api/v1/lan/start` 得到 `503 lan_outcome_unknown` 后发 SIGTERM，场景 B `serve --start-lan` 启动阶段卡在租约加载时直接 SIGTERM；断言各自在有界时间内退出、未确认清理时非零退出并输出 `stage=serve`/`kind=stop_incomplete`、日志含警告、`<lease_path>.lock` 在进程退出后可被获取。正常 SIGTERM 用例仍 exit 0。**仍没有实测“杀掉卡死的 worker 线程”**（没有线程级取消），也不声称清理已确认或 worker 已被取消。`serve` 仍不自动 `start`，所以进程重启后第一次 `status` 不会自己恢复，必须显式 `start`；那一次观测的**词取决于前任留下了什么**：内核干净时 `已停用` + `lan_disabled`，仍有本网关的表或未还原的 `ip_forward` 基线（含历史 `<lease_path>.forwarding` 不可读或内容不是 `0`/`1`）时 `需恢复` + `nat_residual: …`（`nat_owned_table_present` 或 `forwarding_restore_pending`）。两个词都不代表服务已恢复，只代表这次观测是否还有本网关的残留。当前 WebUI 无 `/lan` 视图（v0.8.0 重构后旧 `/lan` 卡片与 shell 通知已移除）；历史 v0.7.0 页面曾把 `restart_process` 作为证据行转述、不渲染按钮。本节与[LAN 设计 §6.6.1、§9 第 12 条](product/v0.3.0-lan-design.md)是同一合同的两处登记。

### 4.2 Leptos CSR WebUI

`make webui-verify` 依赖 `webui-test` 与 `webui-browser-test`：

- `webui-test` 校验设计令牌、运行 Python/Rust wire-model 测试，并通过 wasm target 构建公开 UI；
- `webui-browser-test` 先执行 `webui-build`（令牌检查、wasm 构建、trunk release），再用真实浏览器/Selenium 验证 v0.7.0 的登录/引导/会话与 CSRF、路由导航（`/overview`、`/network/interfaces`、`/network/routes`、`/wan`、`/lan`、`/dns`、`/proxy`、`/operations`、`/maintenance`、`/settings`）、接口表格/拓扑、DNS 查询与路径、图表与证据标签、配置写入、计划/确认、冲突、operation、未知态刷新锁、错误态、主题与响应式行为。**路由列表是 v0.7.0 历史：**v0.8.0 重构后旧路由（含 `/lan`、`/network/routes`、`/wan`、`/dns/resolve`、`/proxy`、`/operations`）已移除，当前 39 视图路由见 `webui/views.json`，**当前 WebUI 没有 `/lan` 只读视图或路由**；下方 2026-12-18 的 814 项证据也只针对旧 UI。浏览器 fixture 已实现 auth/status/session/login/logout/sessions、cookie+CSRF+Origin、observability series/SSE/routes、operations 列表、maintenance、subscriptions 与拓扑字段（不含 password/TOTP 端点），不存管理令牌到 `sessionStorage`/`localStorage`；2026-12-18 在 Firefox 164.0a1 上通过 814 项检查（48 张截图，报告 `webui/artifacts/browser-report.json`，run `20261218T051820Z-e8e795b6`，dist sha256 `d138ded36db246051c089ef1678fe338c2534b16fd9d94db8d99e33b1df66222`，`report.py` 校验通过）。`WEBUI_BROWSER=chrome` 选择 Chrome/Chromium（本轮未跑 Chrome），`WEBUI_BROWSER=firefox` 选择 Firefox，留空时自动探测；
- 浏览器测试使用合同形状的本地 fixture API，产物在 `webui/artifacts/`；它不连接生产后端，因此**不证明浏览器到真实网关的端到端联调**。

浏览器门禁的环境前置必须显式满足：`WEBUI_PYTHON` 指定的解释器（默认 `python3`）安装 Selenium 4；可用 `make webui-browser-env` 在默认 `tests/webui/.venv` 创建环境并安装锁定依赖，再以 `make webui-browser-test WEBUI_PYTHON=tests/webui/.venv/bin/python` 或 `make webui-verify WEBUI_PYTHON=tests/webui/.venv/bin/python` 运行。该环境目标是可选复现入口，不会自动成为门禁依赖。Firefox 需要 `PATH` 上的 `geckodriver` 与 Firefox binary（默认 `/opt/firefox-nightly/firefox`，可用 `LOIMI_WEBUI_FIREFOX` 覆盖）；Chrome 需要 chromedriver（`PATH`、`LOIMI_WEBUI_CHROMEDRIVER` 或 Selenium Manager 缓存）与 Chrome binary（`LOIMI_WEBUI_CHROME` 或缓存）。`WEBUI_BROWSER` 可选 `firefox`（默认）、`chrome` 或留空自动探测；缺解释器依赖、浏览器或匹配 driver 时按失败/不可用处理，不得跳过浏览器层。

浏览器结果只从 `webui/artifacts/browser-report.json` 读取，包括运行标识、检查名与数量、截图和 dist 摘要。核验时用 `tests/webui/report.py` 对照当次 `webui/dist`；报告不能替代真实后端或 KVM 证据。`single_binary.py`、`package_browser.py`、`multi_browser.py`、`wan_browser.py` 通过 `tests/webui/gateway_login.py` 使用真实二进制完成引导（启动日志中的一次性链接）与登录流程，不以静态管理令牌代替；引导不自动登录，完成后跳 `/login?reason=setup-complete`，且管理令牌与 bootstrap token 不得进入浏览器存储或 URL。`multi_browser.py` 与 `wan_browser.py` 的真实 `--start-lan` 场景还断言长期管理面：在线应用切换数据面 generation 时，浏览器发起的写与滞留的旧请求都不会被管理面替换断开，应用成功后 `/api/v1/wan/status` 必须按已保存的期望形状报告活动 uplink 与其观测。`package_browser.py`/`multi_browser.py`/`wan_browser.py` 的前置反向代理使用 `tests/webui/http_relay.py` 逐字节转发响应（保留 `Set-Cookie`、`Host`/`Origin`/`Cookie`/`X-Loimi-CSRF` 与 SSE 分块流），不缓冲整包响应。四个真实二进制脚本已于 2026-12-18 在 Firefox 164.0a1 上全部通过；`browser_test.py` 的 814 项 fixture 检查通过，`webui/artifacts/browser-report.json` 的 run 为 `20261218T051820Z-e8e795b6`（48 张截图、dist sha256 `d138ded36db24605…`）。

### 4.3 gateway/client/upstream 三 VM 场景

网关、上游和客户端通过隔离二层网络通信。`make product-vm-verify` 核验真实 DHCP、DNS、转换源地址与 ownct 双向映射，重启恢复和停止后拒绝转发。禁止上游 LAN 回程与预装 NAT。

### 4.4 已退役的 R2 探针

以下实测仅证明当时环境中的指定路径，不参与当前验证。

首条探针的真实 KVM 通过证据与边界见[实测报告](research/r2-aya-tc-probe-run.md)。该报告只证明当前环境中 TCX ingress 的加载、attach、计数和 detach 路径；不证明 CO-RE 跨内核可移植性、其他 TC 挂载点、并发或完整产品数据面，也不等于 G0–G2 全量 gate 或 R2 整体完成。探针通过不能替代通用 `make verify`，通用基座通过也不能替代探针检查。

该探针验证 `ArrayOfMaps<PerCpuArray<u64,1>,2>` 的两个 distinct inner map 装槽、TCX ingress 计数、slot0→slot1 切换后旧槽在静默观测窗口内冻结/新槽增长，以及 detach 后双槽冻结。真实 KVM 通过证据与边界见[实测报告](research/r2-map-in-map-run.md)，四模型 findings、修复与批准见[独立复审记录](research/r2-map-in-map-review-record.md)。该结果只闭合记录环境中的 map-in-map primitive 探针，不证明生产代际切换、配置 reload 原子性、旧 reader 可见性或旧槽回收安全，也不证明跨内核 CO-RE、其他挂载点、并发、完整产品数据面、G0–G2 全量 gate 或 R2 整体完成。两条探针均不能替代通用 `make verify`。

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

direct 模式不通过 QEMU guest agent 执行 `VERIFY_VM_COMMAND`。客户机 init/initramfs 必须实际运行 static、integration、build 三阶段，并按固定顺序向串口 `ttyS0` 写入真实结果：

```text
LOIMI_STAGE_STATIC_EXIT=<exit>
LOIMI_STAGE_INTEGRATION_EXIT=<exit>
LOIMI_STAGE_BUILD_EXIT=<exit>
LOIMI_VM_RESULT=<mask>
```

阶段退出码必须是对应命令的真实退出码。位掩码使用 static=`1`、integration=`2`、build=`4` 表示**失败位**：某阶段退出码非零才设置对应位，三阶段全部通过时 `LOIMI_VM_RESULT=0`。helper 校验四个标记齐全且顺序正确，逐阶段核对退出码与汇总位掩码；只有三阶段均为 0 且掩码为 `0` 才通过。单独的 `LOIMI_VM_RESULT=0`、缺阶段标记、乱序/重复标记、阶段非零但掩码遗漏失败位、最终掩码与阶段不一致都无效，按失败或不可签署处理，不能伪装成通过。run JSON 分别记录 stages、mask、marker；成功时进程 `exit_code=0`，失败时为 `1`，不把掩码本身当作进程退出码。串口日志必须事先不存在，helper 拒绝覆盖外来证据；日志路径、内核、initramfs 来源/哈希、cmdline 与 URI 都进入资源 receipt 和采集证据。

客户机未安装 Cargo，只运行 Python 静态、LAN 集成与基础构建检查。Rust 单元和产品接口测试是宿主必需项。
| `review` | 候选、审查视角、证据摘要与拒绝原因 |
先核对版本并冻结源码，完成同一候选的全套实测、独立复审、`make verify`、`make verify-all` 和 `make version-check`。绑定版本、源码、产物哈希与证据后才可创建带注释的发布标签。
