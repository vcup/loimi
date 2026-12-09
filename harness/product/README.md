# harness/product — v0.2.0 双 NIC 多 VM 产品场景

本目录是 **gateway/client/upstream 三 VM libvirt 场景** 的一级源码：三个角色化
initramfs + 一个编排器，用真实 KVM 证明 v0.2.0 生产垂直切片的最小闭环。它**不修改**
任何生产 Rust 代码。

v0.1.0 已证明只读闭环（虚拟网络、直接内核启动、静态地址、网关运行 loimi、客户端
DNS/HTTP 请求、上游 DNS/HTTP 服务、管理 API 验证、清理与证据）。v0.2.0 在此基础上
扩展 **双 NIC 网络写入**：gateway/client 各带第二块 NIC（eth1，LAN 面），gateway
eth1 启动时无地址，由 client 通过 loimi 管理 API 配置 `10.14.0.1/24 up`，并验证
LAN 连通、CAS 冲突、operation 状态机、loimi 进程重启后的持久化恢复与清理。

## 场景拓扑

```
  管理面 mcast (239.255.42.42:<port>)             LAN 面 mcast (239.255.42.43:<port>)
  ┌──────────────┐   eth0   ┌──────────────┐   eth0   ┌──────────────┐
  │   gateway    │◄────────►│    client    │◄────────►│   upstream   │
  │ eth0 10.13.0.1│          │ eth0 10.13.0.2│          │ eth0 10.13.0.3│
  │ loimi serve  │          │ DNS/HTTP+API │          │ DNS + HTTP   │
  │ :8443 mgmt   │          │  evidence    │          │ :53 / :8080  │
  │ :8999 ctrl   │          └──────┬───────┘          └──────────────┘
  │ eth1 (LAN)   │◄────────►│ eth1 10.14.0.2│  (upstream 无 LAN NIC)
  │  运行时 10.14.0.1/24   │
  └──────────────┘    eth1  └──────────────┘
```

- **两个 L2 面**：`<interface type='mcast'>`（QEMU `socket,mcast=ADDR:PORT`）每个
  面一组；管理面（10.13.0.0/24）承载全部三 guest 的 eth0 与上游 fixture；LAN 面
  （10.14.0.0/24）只承载 gateway/client 的 eth1。每轮 run 由编排器为**两个面各**
  分配独立端口，避免并发串扰。
- **直接内核启动**：`<kernel>/<initrd>/<cmdline>` 直启，无磁盘镜像。
- **角色化 initramfs**：同一 `poweroff.c` + `/init.sh` 按内核命令行
  `loimi.role=gateway|client|upstream` 分发到 `/roles/*`。
- **静态地址**：管理面与 client 的 LAN 面地址均为静态；gateway 的 LAN 面地址由
  运行时 API 配置（eth1 启动时仅 `ip link set up`，无地址）。
- **网关运行 loimi**：`loimi serve --config /roles/loimi.toml`（管理 API + DNS
  resolver + v0.2 网络写入 seam），上游指向 `upstream:53`，网络状态 TOML 落在
  `/run/loimi/state.toml`（tmpfs）。
- **上游服务**：合成权威 DNS（UDP 53，答 `loimi.test`）与 HTTP fixture
  （TCP 8080，`GET /hello`），均为 stdlib-only Python。
- **管理 API 验证**：client 经 Bearer token 调 `/healthz`、`/api/v1/status`、
  `/api/v1/network/interfaces`、`/api/v1/dns/resolve`，以及 v0.2 的
  `/api/v1/network/interfaces/{id}/config`（GET/PUT）、`{id}/plan`、`{id}/apply`、
  `/api/v1/network/reconcile`。
- **清理与证据**：每 domain 先写 receipt 再 `define/start`；`down` 核对
  receipt 身份后 `destroy/undefine` 并删 receipt；串口标记写入 evidence。

## 文件

| 文件 | 用途 |
| --- | --- |
| `constants.py` | 场景常量（两平面地址/端口/token/mcast/串口标记）；单一事实来源。 |
| `poweroff.c` | 静态 `/init`：挂载 proc/sys/dev，`sh /init.sh`，打印 `LOIMI_VM_RESULT=<rc>`，`reboot(RB_POWER_OFF)`。 |
| `init.sh` | 按内核命令行 `loimi.role=` 分发。 |
| `roles/gateway.sh` | 双 NIC 静态地址（eth0）+ LAN eth1 up 无地址 + supervisor + 本地 `/healthz` 就绪。 |
| `roles/client.sh` | 双 NIC 静态地址 + 等待 L2 就绪 + 调用 `client_checks.py`。 |
| `roles/upstream.sh` | 单 NIC 静态地址 + 启动 DNS/HTTP fixture。 |
| `roles/client_checks.py` | 跨 VM 证据检查（L2、上游 HTTP、loimi 管理 API、DNS、双 NIC 写入/CAS/operation/重启恢复）。 |
| `roles/gateway_supervisor.py` | **仅测试夹具**：按控制端口请求重启 loimi 进程（证明持久化恢复）；非生产路径。 |
| `roles/dns_server.py` / `http_server.py` / `wait_http.py` | 上游 fixture 与就绪探测。 |
| `build_initramfs.py` | 按 `--role` 构建角色化 initramfs（复用 `harness/vm/build_initramfs.py`）。 |
| `orchestrator.py` | 三 domain 双 NIC 生命周期编排、串口标记核对、清理与证据。 |
| `README.md` | 本文件。 |

## 串口证据协议

每个角色在**自己的串口**打印属于它的标记；client 是场景的权威报告者，打印跨 VM
检查结果，最后退出。**`LOIMI_VM_RESULT=<rc>` 是 client-only**：静态 `/init` 在每个
guest 中打印它，但只有 client 角色脚本执行完整检查后退出；gateway 与 upstream 由
编排器保持运行直到 teardown，不产生本次检查的退出码。因此 `LOIMI_VM_RESULT=0` 只
证明 client 的全部检查通过，不能写成“三 guest 均为 0”。标记顺序与取值由
`constants.MARKERS` 固定，编排器与测试据此解析：

```
LOIMI_PRODUCT_GATEWAY_IFACE_UP=True        (gateway)
LOIMI_PRODUCT_GATEWAY_LAN_IFACE_UP=True    (gateway; eth1 up 且无地址)
LOIMI_PRODUCT_GATEWAY_HEALTHZ=True         (gateway)
LOIMI_PRODUCT_UPSTREAM_IFACE_UP=True       (upstream)
LOIMI_PRODUCT_CLIENT_IFACE_UP=True         (client)
LOIMI_PRODUCT_L2_GATEWAY=True              (client)
LOIMI_PRODUCT_L2_UPSTREAM=True             (client)
LOIMI_PRODUCT_HTTP_UPSTREAM=True           (client)
LOIMI_PRODUCT_API_HEALTHZ=True             (client)
LOIMI_PRODUCT_API_STATUS_NOAUTH=True       (client)
LOIMI_PRODUCT_API_STATUS=True              (client)
LOIMI_PRODUCT_API_INTERFACES=True          (client)
LOIMI_PRODUCT_API_RESOLVE=True             (client)
LOIMI_PRODUCT_LAN_API_CONFIG=True          (client; GET+PUT interface config)
LOIMI_PRODUCT_LAN_API_OPERATION=True       (client; admin_up 与 ipv4_add 两个 plan/apply -> applied；合并体被拒)
LOIMI_PRODUCT_LAN_API_CAS=True             (client; 409 revision_conflict)
LOIMI_PRODUCT_LAN_READBACK=True            (client; API + ping 10.14.0.1)
LOIMI_PRODUCT_LAN_API_RESTART=True         (client; 请求 supervisor 重启 loimi)
LOIMI_PRODUCT_LAN_API_RECOVERY=True        (client; 重启后 desired 存活 + reconcile(confirm_irreversible=true) + readback)
LOIMI_PRODUCT_ALL_CHECKS_PASSED=True       (client)
LOIMI_VM_RESULT=0                          (client-only)
```

## manifest sources 合同

每份角色 initramfs 的 `<image>.manifest.json` 都带 `sources`（路径 → SHA-256），
证据门 `tests/product_vm/product_vm_evidence_check.py` 逐项重算并与工作树比对。两处
必须同时成立，缺一即非零：

1. **零漂移**：manifest 中每一条都仍在工作树里、路径不越界、哈希相符。
2. **无遗漏**：manifest 必须覆盖 `required_scene_sources(role)`，即
   - 所有角色共有的 `Cargo.toml`/`Cargo.lock`/`Makefile`/`mk/common.mk`/
     `mk/product-vm.mk`/`harness/vm/{build_initramfs.py,init.c}`/
     `harness/product/{build_initramfs.py,constants.py,init.sh,poweroff.c,orchestrator.py}`；
   - `harness/product/roles/*.{sh,py}` 全量；
   - **gateway 额外**：`crates/*/Cargo.toml` 与 **递归** `crates/*/src/**/*.rs`。

第 2 条是本轮 M-A 修复的要点。此前构建器用非递归 `glob("*.rs")`，嵌套模块
`crates/loimi-core/src/network_config/linux.rs` 不在 manifest 里；此时"零漂移"
只在**残缺集合**上成立，改动该文件不会触发任何失败。现在收集与校验两侧都改为递归，
且校验侧独立重算必需集合（不 import 构建器的实现），两侧可以分歧而不是同源同错。
client/upstream 不嵌入 `loimi` binary，因此不绑定 Rust 源——给它们绑定会伪造
"这两张镜像运行了那份代码"的证据。

`make product-vm-sources` 是这条合同的廉价入口（无 hypervisor）：它在
`product-vm-run` 之前运行，对已构建的三份 manifest 做同一套判定。它刻意不叫
`test_*.py`，因为 `product-vm-test` 必须保持无副作用，且"单测通过"不应与
"manifest 绑定正确源集"混为一谈。真实场景结束时 `product_vm_evidence_check.py`
会再判定一次（此时额外核对串口、environment 与 receipt 清理）。

## 边界（必须诚实标注）

- 这是**合成拓扑的 v0.2 垂直切片证明**，不等于完整产品实现（R3 网络底座 /
  R4 完整功能仍属路线图后续阶段）。
- 两个 mcast 虚拟网络各是共享单一 L2，**没有** VLAN、NAT、防火墙或真实二层硬件；
  静态地址**不经过 DHCP**。eth0/eth1 顺序由 libvirt interface 声明顺序保证
  （e1000 模型）。
- **重启边界**：guest 无持久磁盘，`/run/loimi/state.toml` 在 tmpfs 上。场景中的
  “重启后持久化恢复”是 **loimi 进程级重启**（由 `gateway_supervisor.py` 夹具触发
  SIGTERM + 重新 `loimi serve`），证明的是 loimi 自身把 desired 状态写盘并在启动时
  重新载入 + reconcile 的语义，**不是**整机断电/冷启动持久化。冷启动持久化需真实
  磁盘镜像，超出本场景范围。
- `gateway_supervisor.py` 是**仅测试**夹具（无鉴权控制端口 :8999，dev-only），
  **不是** loimi 的恢复路径；生产恢复由 `POST /api/v1/network/reconcile` 承担。
- 上游 DNS fixture 只答 UDP 53 的 A 记录；**不**实现 TCP、DNSSEC、EDNS fallback。
  HTTP fixture 是 stdlib 单线程 TCP 服务，**不**是生产 HTTP 栈。
- loimi 的 DNS resolver 走 `upstream:53`，不经过客户端本机 resolver 配置。网关运行
  loimi 用的是 fixture token（`constants.TOKEN`），**非**生产凭证。
- `API_STATUS` 只检查状态合同与三个组件存在，不断言具体 L1 判断词；`API_INTERFACES`
  也不把 `link_state`（L2）当作 `state`（L1）。L1 分支由后端单元测试覆盖，不能由本场景外推。
- v0.2 的 CAS/operation/持久化字段名与状态词以 task-73 后端冻结合同为准；本场景
  `client_checks.py` 按冻结后的最终合同实现。
- **operation 分离（本场景强制）**：`ipv4_add`/`ipv4_replace` 禁止携带 `admin_up`
  （字段必须显式为 `null`）。因此 `LAN_API_OPERATION` 走**两个**独立 plan/apply
  往返——`admin_up`（管理状态）与 `ipv4_add`（地址安装），各自 plan_id/plan_hash
  与幂等 key；此外再发一个刻意合并的 `ipv4_add + admin_up` 体，要求网关返回
  `400 kind=invalid_input` 且零副作用，作为该标记的负向对照。`reconcile` 请求恒带
  `confirm_irreversible=true`；`apply` 仅在计划含 `irreversible_points` 时携带该字段。
  诚实边界：`gateway.sh` 已把 eth1 `ip link set up`，所以本场景的 `admin_up`
  operation 通常**不产生内核写入**（计划只剩 readback 步）；该标记证明的是**两个
  action 的合同分离与状态机**，真正的内核变更由 `ipv4_add` 一步完成，并只由
  `LAN_READBACK`/`LAN_API_RECOVERY` 的 readback + ping 证据确认。
- 若宿主缺 KVM/libvirt/内核/模块/内存，编排器精确报 `unavailable`，不伪报。
