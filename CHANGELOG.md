# Changelog

本文件遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)；版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。日期表示工程发布日期，不代表产品成熟度或验收完成。

## [0.2.0] - 2026-12-09

### Added

- 交付网络写入生产切片：接口配置四面、desired CAS 持久化、纯计划 `plan`、绑定计划与幂等 key 的 `apply`、独立 operation 账本、readback 生效确认、失败补偿与 `needs_recovery`/`unknown` 分报，以及显式 `reconcile`。
- 新增 Leptos CSR 接口配置抽屉与 operation 详情：admin up/down、IPv4 add/replace、计划评审、自锁 fail-closed、409 冲突双方 revision、提交结果未知按幂等 key 重查、受限轮询、恢复行动与本地替代路径。
- 新增双 NIC 多 VM 写配置场景，在真实 KVM 中验证无地址 LAN 接口配置、LAN 连通、陈旧 revision 拒绝、operation 终态、进程重启后的持久化恢复与资源清理；当前证据为 `v020-release9`（277 Chrome checks、20/20 KVM 标记通过、三份 manifest `sources` 76 项零漂移），边界见[实测报告](./docs/research/v0.2.0-multi-vm.md)。新增 `make product-vm-sources` 构建期门禁：递归收集 `crates/**/*.rs` 并断言编译源集合包含于 manifest `sources`（task-118，修 M-A）。

### Changed

- 生产 workspace、WebUI 与独立 probes workspace 的版本元数据同步升级为 `0.2.0`；公开配置 `version=1`、API/观测 `schema_version=1` 保持不变。
- 管理 API 新增 `GET/PUT /api/v1/network/interfaces/{id}/config`、`POST …/plan`、`POST …/apply`、`GET /api/v1/operations/{id}`、`GET /api/v1/operations?idempotency_key=…` 与 `POST /api/v1/network/reconcile`；错误继续使用具名 JSON envelope，revision 冲突带双方 revision 与当前配置。最终合同要求 `input_digest=SHA256(plan_id + "\n" + plan_hash)`、有计划不可逆点时 `confirm_irreversible=true`，reconcile 以 `operations[]` 逐项保留部分失败；`rejected` 保留为未受理 phase，当前后端拒绝不产出 operation。

### Fixed

- 写入以持久化 operation 账本先于内核副作用，并以写入后的 readback 作为生效判据；不再以 netlink ACK 单独声称成功。重启时未完成 operation 转为 `unknown` 并保留恢复责任，不盲目重放。
- 修复首轮独立复审发现的问题：CAS 锁覆盖 revision 检查、持久化与 apply；operation ID 全局唯一；幂等 key 绑定计划；管理接口自锁覆盖 PUT/plan/apply/reconcile；ACK 未知不自动补偿；applied/effective 以 readback 为准；reconcile 真正收敛；CLI 幂等 key 百分号编码；WebUI 未知态锁写、冲突 alert、恢复主行动、焦点与隐藏轮询修复；`product-vm-test` 不再触发真实域清理。三复审修复后的候选为 `v020-release4`；最终确认轮修复后的候选为 `v020-release6`；候选复验轮修复后的候选为 `v020-release8`（其后因 task-130 改 `mk/common.mk` 而源漂移，见下），当前候选为 `v020-release9`，浏览器证据为 Chrome 157.0.8103.78 / Selenium 4.54.0 的 277 项检查（277 个检查名互不重复），dist sha256 `2b68533120e923ba5b09073b24f4fbefbb7d6c1a51764efa7d69504b6afc57c6`（与当前 `webui/dist` 逐文件一致）；KVM 标记 20/20、三份 manifest `sources` 76 项零漂移、gateway binary `36ae575556fbe7288df8a4acdd6df104e7caa56b523669f7a14db8f512234549`。task-97–100 修复 reconcile 动作/唯一 key/部分失败、ACK unknown、显式不可逆确认、CLI 摘要与路径编码、formal ACTIONS、applied 归因过滤、未知态刷新锁、冲突 revision 标记、动作可达性与无障碍扫描；task-107–110 修复验证预算与 formal 重复发现、IPv4 动作禁带 `admin_up`、KVM 证据门 manifest `sources` 校验、reconcile 确认与真实计划、`operations[]` 失败记录、step `unknown` 封闭表与 v0.2 编排文档；task-116 将 KVM client 的管理状态与地址安装拆为两次 plan/apply 后重跑通过。最终确认轮 findings 由 task-118–121 修复：task-118 修 M-A（manifest 递归源集与 `product-vm-sources` 门禁）；task-119 修 M-B（`candidate_version` 合同，生产审查 manifest 必须绑定当前 `VERSION`，跨版本复用批准一律 blocked）；task-120 修 W-M1–M3（`sessionStorage` 不可用时具名 fail-closed 只读态、焦点陷阱按可聚焦集合计算、tablist 对称导航、删除恒真断言与重复检查名、workspace + wasm clippy 双门禁）；task-121 修 B1/B2/M1/M2/m1–m3（apply 写入前按最新观察重算不可逆步骤、reconcile 预扫描 observe 失败 fail-closed、admin-only apply 保留 owner-confirmed `applied` 快照、终态 `unknown` 的 `effects.applied=unknown`、CLI 非零退出与 `--id`/`--idempotency-key` 文案、`Query` 反序列化统一 JSON envelope）并扩充 formal 至 29 项。候选复验轮 findings 由 task-123–126 修复：task-123 修 M-C（生产审查要求每条 `review.report` 路径含 `v{candidate_version}`、anchor 以 `v020-` 开头，阻止跨版本/跨报告复用批准）；task-124 补 W-M1 残留（存储探针改为与真实幂等 key 等长形状，部分配额不再误判 Ready；`set_unresolved_key` 检查 `set_item` 结果；`start_apply` 前复核存储健康，浏览器检查增至 277 项）；task-125 以进程内 `Mutex` 串行化 `tests/product/backend.rs` 的 server 生命周期与端口分配（连跑 20 次通过）；task-126 以持锁重试绑定修复 `crates/loimi-core/tests/dns.rs` 的 UDP/TCP 端口竞争（连跑 100 次通过）。WebUI 复核轮 findings 由 task-128 修复：存储健康探针的槽名原先短于 `loimi.unresolved_key`，探针条目便宜 1 字节，在恰好 1 字节的配额窗口内会误报 `Ready` 而随后写锁失败；探针槽改为 20 字符的 `loimi.storage-canary`，与锁槽等长且不相等，`tests/webui/test_webui.py::StorageSlotTest` 与 `webui/src/write.rs` 单测锁定该等长契约与 1 字符判定边界。验证基础设施 findings 由 task-130 修复：N-1 内外层超时预算倒置（`mk/common.mk` 的 `VERIFY_TIMEOUT` 600→1200s，`config/verification.json` 的 VM 外层 900→1800s，static/formal 各 900s），`tests/test_make_policy.py` 与 `tests/test_verify.py` 从 `make -n verify-vm` 读取真实传入值断言 `outer ≥ inner + 180 + 180 + 60`、`inner ≥ 1200` 及各类预算下限；N-2 为 N-1 的直接后果——`v020-release8` 三份 initramfs manifest 绑定修复前的 `mk/common.mk`，改预算后证据门按设计报 `gateway initramfs source drift for mk/common.mk` 并非零退出，因此按修复后工作树重跑真实 KVM 得到 `v020-release9`（`sources` 76 项零漂移、20/20 标记与 release8 全同、gateway binary 哈希不变）。上述修复重绑 `v020-release9`。

### Known limitations

- 写入只覆盖单接口 admin up/down 与 IPv4 add/replace；无 IPv6 写、公开地址删除、批量写、取消、自动回滚承诺或 operation 列表。
- `management_binding.carries_management=null` 与管理连通风险 `unknown` 在 UI 提交前禁用执行；管理 listener 与接口的关联只依据配置地址和接口观察，不是完整会话追踪。通配 listen 在接口有观察地址时为 `true`、无地址时为 `false`；`effective` 来自 actual readback。
- netlink ACK 不单独证明生效；ACK unknown 不自动补偿，保持 `unknown` 直至 readback 确认。该路径与 `confirm_irreversible`、CLI 摘要、reconcile 动作/部分失败、formal ACTIONS、未知态刷新锁已由 task-97–100 修复，apply 期不可逆重算与 observe 失败 fail-closed 由 task-121 修复，并已由最终 Flash 三视角复审在 `v020-release9` 上独立关闭。
- 双 NIC 场景使用合成 mcast L2、静态地址和 fixture；重启仅为 loimi 进程级重启，不是冷启动持久化。完整 R3 网络底座、参考功能、插件、迁移与性能验收仍未完成。
- 发布文档与独立复审记录已建立；首轮 findings 由 task-88–92 修复，二复审结论为 Flash 0 blocker/4 major/5 minor、MiniMax-M4 conditional、Step-5 reject，由 task-97–100/108/110 修复；三复审 Flash 7 项由 task-107–110/116 修复；最终确认轮 M-A/M-B、W-M1–M3、B1/B2/M1/M2/m1–m3 由 task-118–121 修复，候选复验轮 M-C、W-M1 残留与测试端口竞争由 task-123–126 修复，WebUI 存储探针槽等长由 task-128 修复，验证预算 N-1 与 manifest 源漂移 N-2 由 task-130 修复，并在 `v020-release9` 上复验（20/20 KVM、76 项 `sources`、277 checks）。task-131 把发布必需的复审模型收敛为仅 `deepseek-official/deepseek-flash`，由同一 Flash 以三个独立上下文 + 异构 prompt 承担集成/证据、WebUI/无障碍、Rust/API/形式化视角；三视角锚点（`v020-flash`、`v020-webui`、`v020-rust`）均已对 `v020-release9` 返回 **approved、0 blocker / 0 major**，非阻断 minor 为集成/证据 3 项、WebUI 3 项、Rust 0 项。三视角批准不等于发布完成：生产审查 manifest 的 `candidate_version` 仍停在 `0.1.0`，须在干净候选上提交 approved manifest、跑通 `make review-candidate` 与 `make verify-all` 后才可创建发布 tag。

## [Unreleased]

## [0.1.0] - 2026-12-08

### Added

- 交付 v0.1.0 首个生产垂直切片：`loimi-core`/`loimi` 的 TOML 配置校验、Linux 接口观察、DNS A/AAAA 解析、状态 API 与 `serve`/`status` CLI，包含具名失败错误与观测元数据。
- 交付 Leptos CSR 管理 WebUI 的凭据门、总览、接口表格/拓扑与 DNS 单次查询；包含证据抽屉、只读状态呈现、主题和响应式布局，以及真实 Chrome/Chromium 浏览器验收（当前证据为 Chrome 157）。
- 交付 gateway/client/upstream 三 VM 真实 KVM 场景、角色化 initramfs、串口证据、资源清理与证据门禁；以静态地址和共享 mcast L2 验证最小管理/DNS/HTTP 闭环，不表示完整网络底座。
- 建立 Rust workspace、固定依赖和公开 CLI/Make 测试缝。
- 建立 static/formal/build/真实 libvirt VM 验证编排、JSON 证据及安全清理入口。
- 增加 TCX ingress、map-in-map 双槽与 `bpf_timer` 回调 primitive 探针，并在记录环境中取得真实 KVM 证据；探针隔离在独立 `probes/` workspace、lockfile 与 `target/probes/`，不进入生产依赖。
