# harness/product — v0.3.0 DHCP/DNS/LAN 三 VM 产品场景

本目录是 **gateway/client/upstream 三 VM libvirt 场景** 的一级源码：三个角色化
initramfs + 一个编排器，用真实 KVM 证明 v0.3.0 LAN 切片（DHCPv4 + 透明 DNS 转发 +
**按 profile 选择的地址改写**）的最小闭环。它**不修改**任何生产 Rust 代码。

## 两个 profile，一个场景

同一个场景由 `PRODUCT_NAT_BACKEND` 选择一个 profile；**默认是 `none`**，也就是发布
配置本身：

| profile | 二进制 | `[lan]` | 上游 `/peer` 观测到 | 证明什么 |
| --- | --- | --- | --- | --- |
| `none`（默认） | 不含任何 NAT 实现 | `masquerade = false`、`nat_backend = "none"` | client 自己的租约地址 `10.14.0.100` | 网关**转发**且**没有改写**源地址；上游因此需要 `10.14.0.0/24 via 10.13.0.1` 回程路由 |
| `netfilter`（逃生舱/对照档） | `--features nat-netfilter` | `masquerade = true`、`nat_backend = "netfilter"` | 网关管理面地址 `10.13.0.1` | masquerade 真的改写了源地址；上游不需要回程路由 |

两侧必须一致，且**双向失败关闭**：
- 配置写 `netfilter` 而二进制没编译它 → `lan start` 以 `nat_backend_not_compiled`
  具名失败（`config_lan` 阶段就拒绝，不静默换后端）；
- 二进制报的 `nat.backend`/`available_backends` 与 profile 不符 → 客户端
  `LOIMI_PRODUCT_LAN_NAT_BACKEND` 标记失败；
- gateway manifest 的 `nat_backend`/`masquerade`/`nat_features`/模块闭包与
  `orchestrator.environment_binding` 期望不符 → **定义任何 domain 之前**就
  `SceneError`，不会烧掉一轮 KVM。

「默认档只转发」的合同也仍由 `make product-test` 覆盖：它按顺序跑**两种构建**
（先默认、后 `--features nat-netfilter`），两种都必须全绿。

v0.1.0 证明了只读闭环，v0.2.0 证明了双 NIC 网络写入（管理 API 配置 gateway eth1，
CAS/operation/持久化）。**v0.3.0 把 client 的 LAN 地址从静态改成真实 DHCP 租约**：
client eth1 启动时**无地址**，由运行中的 LAN 切片分配地址/默认网关/DNS；每次 LAN
DNS 查询都打到网关的透明转发器；每次 LAN HTTP 请求都经网关到达上游 fixture，而
**源地址是否被改写就是 profile 的判据**；租约跨 loimi 进程重启仍有效；`stop` 之后
两条路径都必须真的失效。

## 场景拓扑

```
  管理面 mcast (239.255.42.42:<port>)             LAN 面 mcast (239.255.42.43:<port>)
  ┌──────────────┐   eth0   ┌──────────────┐   eth0   ┌──────────────┐
  │   gateway    │◄────────►│    client    │◄────────►│   upstream   │
  │ eth0 10.13.0.1│          │ eth0 10.13.0.2│          │ eth0 10.13.0.3│
  │ loimi serve  │          │ DNS/HTTP+API │          │ DNS + HTTP   │
  │ :8443 mgmt   │          │  evidence    │          │ :53 / :8080  │
  │ :8999 ctrl   │          └──────┬───────┘          └──────────────┘
  │ eth1 10.14.0.1│◄────────►│ eth1 无地址起步         (upstream 无 LAN NIC)
  │ DHCP/DNS/转发 │          │  ← DHCP 租约 10.14.0.100│
  └──────────────┘    eth1  └──────────────┘
```

- **两个 L2 面**：`<interface type='mcast'>`（QEMU `socket,mcast=ADDR:PORT`）每个
  面一组；管理面（10.13.0.0/24）承载全部三 guest 的 eth0 与上游 fixture；LAN 面
  （10.14.0.0/24）只承载 gateway/client 的 eth1。每轮 run 由编排器为**两个面各**
  分配独立端口，避免并发串扰。
- **直接内核启动**：`<kernel>/<initrd>/<cmdline>` 直启，无磁盘镜像。
- **角色化 initramfs**：同一 `poweroff.c` + `/init.sh` 按内核命令行
  `loimi.role=gateway|client|upstream` 分发到 `/roles/*`。
- **管理面静态、LAN 面动态**：eth0 三台全静态（这是带外控制与证据通道，LAN 故障
  不得把它一起带走）；gateway eth1 由 `gateway.sh` 在启动时装 `10.14.0.1/24`
  （是 LAN 切片的**配置前提**，`stop` 故意保留）；**client eth1 启动时只有链路
  up、没有地址**，并就地断言这一点（`LOIMI_CLIENT_LAN_ADDRESSLESS=True`）——
  否则 DHCP 证据不成立。
- **网关运行 loimi**：`loimi serve --config /roles/loimi.toml`（管理 API + DNS
  resolver + v0.2 网络写入 seam + v0.3 `[lan]` 切片），上游指向 `upstream:53`，
  租约账本落在 `/run/loimi/leases.toml`（tmpfs）。
- **LAN 切片生命周期由 API 驱动**：`GET /api/v1/lan/status` 在 `start` 前必须报
  `已停用/lan_disabled`（配置已存在但**未服务**），`POST /api/v1/lan/start` 才取得
  转发所有权（逃生舱档还建立 nft 表）并绑定 67/53，`POST /api/v1/lan/stop` 先解绑
  再释放。（`nat.owned` 是后端属性，不是通用期望：逃生舱档证明它拥有 `ip loimi`
  表，默认档不拥有任何独占对象——`ip_forward` 是共享的内核状态。）
- **上游服务**：合成权威 DNS（UDP 53，答 `loimi.test`）与 HTTP fixture
  （TCP 8080，`GET /hello` 与 `GET /peer`），均为 stdlib-only Python。**默认档还会
  装一条回程路由** `10.14.0.0/24 via 10.13.0.1`：没有改写时它必须能回一个它不
  直连的前缀，否则"转发成功"就无从证明。逃生舱档**不**装这条路由——masquerade 已经
  让回包指向网关上，静态路由只会掩盖 NAT 故障。
- **管理 API 验证**：client 经 Bearer token 调 `/healthz`、`/api/v1/status`、
  `/api/v1/network/interfaces`、`/api/v1/dns/resolve`，以及 v0.3 的
  `/api/v1/lan/{status,leases,start,stop}`。
- **清理与证据**：每 domain 先写 receipt 再 `define/start`；`down` 核对
  `task/name/uri/domain_uuid` 后按 receipt 的 lifecycle 标志决定 `destroy` 与
  `undefine`，并删 receipt；串口标记写入 evidence。**部分创建的 receipt**
  （`domain_defined=true`、`resources_created=false`，即 `define` 之后、`start`
  之前崩掉）必须能被安全 undefine 掉；但 receipt 未声明 `domain_started` 的
  运行中 domain 一律拒绝 `destroy`。


## 文件

| 文件 | 用途 |
| --- | --- |
| `constants.py` | 场景常量（两平面地址/端口/token/mcast/串口标记/**NAT profile**）；单一事实来源。 |
| `poweroff.c` | 静态 `/init`：挂载 proc/sys/dev，`sh /init.sh`，打印 `LOIMI_VM_RESULT=<rc>`，`reboot(RB_POWER_OFF)`。 |
| `init.sh` | 按内核命令行 `loimi.role=` 分发。 |
| `roles/gateway.sh` | eth0 静态 + LAN eth1 `10.14.0.1/24` + 广播路由 fail-closed + **仅当 profile 面包了 netfilter 闭包时**加载模块并检查 `nft` + supervisor + 本地 `/healthz` 就绪。 |
| `roles/client.sh` | eth0 静态 + **eth1 只 up、无地址**（就地断言并打印 `LOIMI_CLIENT_LAN_ADDRESSLESS=True`）+ 等待 L2 就绪 + 调用 `client_checks.py`。 |
| `roles/client_checks.py` | 跨 VM 证据检查（L2、上游 HTTP、loimi 管理 API、LAN start/stop、DHCP 租约/账本、透明 DNS、**按 profile 判定的转发/改写**、**源地址校验三段观测**、进程重启后的租约恢复）。 |
| `roles/dhcp_client.py` | **测试用**手写 DHCPv4 客户端（DISCOVER/OFFER/REQUEST/ACK + `ip` 装租约）；不是产品组件。 |
| `roles/upstream.sh` | eth0 静态 + **默认档的回程路由**（fail-closed）+ **两档都装的注入路由**（fail-closed）+ 启动 DNS/HTTP/注入三个 fixture。 |
| `roles/dns_server.py` / `http_server.py` / `wait_http.py` | 上游 fixture（DNS + HTTP，含 `/peer` 源地址观测）与就绪探测。 |
| `roles/forge_probe.py` | **测试夹具**：`POST /forge` 用 `IP_HDRINCL` 原始套接字发源地址伪造成 LAN 地址的包（加同数量的真实源控制包），供源地址校验证据使用；自述实际发出的数量，缺注入路由即拒绝启动。 |
| `roles/gateway_supervisor.py` | **仅测试夹具**：按控制端口请求重启 loimi 进程（证明持久化恢复）；非生产路径。 |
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
LOIMI_PRODUCT_GATEWAY_LAN_IFACE_UP=True    (gateway; eth1 up 且已装 10.14.0.1/24)
LOIMI_PRODUCT_GATEWAY_HEALTHZ=True         (gateway)
LOIMI_PRODUCT_UPSTREAM_IFACE_UP=True       (upstream)
LOIMI_CLIENT_LAN_ADDRESSLESS=True          (client; 前提而非标记：eth1 启动时无地址)
LOIMI_PRODUCT_CLIENT_IFACE_UP=True         (client)
LOIMI_PRODUCT_L2_GATEWAY=True              (client)
LOIMI_PRODUCT_L2_UPSTREAM=True             (client)
LOIMI_PRODUCT_HTTP_UPSTREAM=True           (client)
LOIMI_PRODUCT_API_HEALTHZ=True             (client)
LOIMI_PRODUCT_API_STATUS_NOAUTH=True       (client)
LOIMI_PRODUCT_API_STATUS=True              (client)
LOIMI_PRODUCT_API_INTERFACES=True          (client)
LOIMI_PRODUCT_API_RESOLVE=True             (client)
LOIMI_PRODUCT_LAN_SERVICE_RUNNING=True     (client; 已停用 -> 运行中，nat 回读)
LOIMI_PRODUCT_LAN_NAT_BACKEND=True         (client; nat.backend/available_backends/nft_available 与 profile 一致)
LOIMI_PRODUCT_LAN_DHCP_LEASE=True          (client; 内核 ip addr/route + wire ACK 交叉校验)
LOIMI_PRODUCT_LAN_DHCP_BOOK=True           (client; 网关持久账本 bound 条目与本客户端匹配)
LOIMI_PRODUCT_LAN_DNS_RESOLVE=True         (client; 向租约 resolver 10.14.0.1:53 真发 UDP 查询)
LOIMI_PRODUCT_LAN_NAT_HTTP=True            (client; 仅逃生舱档：上游 /peer 观测的两个源地址必须不同)
LOIMI_PRODUCT_LAN_FORWARD_HTTP=True        (client; 仅默认档：上游 /peer 观测到 client 自己的租约地址，源地址未被改写)
LOIMI_PRODUCT_LAN_SOURCE_VALIDATION=True   (client; 源校验三段：status strict=true + reason 是 source_validation_strict 词 + 上游伪造的 LAN 源包 0 到达 + 同数量控制包全部到达 + 窗口内合法 LAN HTTP 仍 200)
LOIMI_PRODUCT_LAN_LEASE_RESTART=True       (client; 重启后先观测到 已停用/lan_disabled 或 需恢复/nat_residual:，再 start 得 restored>=1 且地址不变)
LOIMI_PRODUCT_LAN_STOP_DENIES=True         (client; stop 后同一 DNS/HTTP 路径必须失败)
LOIMI_PRODUCT_ALL_CHECKS_PASSED=True       (client)
LOIMI_VM_RESULT=0                          (client-only)
```

**HTTP 标记是两选一，不是两个都要。** 声明里同时存在 `LAN_NAT_HTTP` 与
`LAN_FORWARD_HTTP`（它们是同一位置上的两种**主张**），而**一次 run 的合同只含其中
一个**：`constants.markers_for(role)` 按 profile 剔除另一个，编排器按那份序列解析。
名称来自被证明的主张本身——masquerade 的证据是"两个观测源地址不同"，转发的证据是
"源地址就是 client 自己的租约、且回包只能经网关回来"。因此默认档的串口不可能被当作
逃生舱档的 masquerade 证据，反之亦然；证据门也按 profile 的 active 集合精确比对。

**`LAN_SOURCE_VALIDATION` 是三段观测的合取，不是一个布尔断言。** (a) `POST /lan/start`
返回的 `nat.source_validation_strict` 必须为 `true`、`plan.source_validation_resolved`
必须是 `rp_filter`、reason 必须以 `source_validation_strict:` 开头——策略词只说"要求了
什么"，`strict` 才说"此刻在不在位"（`conf.all=2` 的宿主上接口写 `1` 会以 `_override`
被拒，此时策略词仍是 `rp_filter`）；(b) 上游 `roles/forge_probe.py` 发出的 6 个
源地址伪造成 LAN 地址、从 `eth0` 进来的包**一个都不能到达** client 的探测端口；(c) 同
数量的**控制包**（真实管理面源地址、同一目的地与端口）必须**全部到达**，且同一窗口内
client 经网关的合法 LAN HTTP 仍 200——否则"什么都没到"可以被"客户端根本没有 LAN 路径"
或"夹具一个字节都没发出去"满足（实测：无路由的 raw send 返回成功却什么都没发）。
判定本体由 client 打在 `LOIMI_SOURCE_VALIDATION_OBSERVATION=<JSON>`（不是
`LOIMI_PRODUCT_*`，不进标记合同），证据门会重读这一行并**自己重算**判定，不采信
布尔标记。

**标记必须都有产生者。** v0.2.0 的六个写配置标记（`LAN_API_CONFIG`、
`LAN_API_OPERATION`、`LAN_API_CAS`、`LAN_READBACK`、`LAN_API_RESTART`、
`LAN_API_RECOVERY`）在 v0.3.0 随其打印代码一起移除：本场景不再走网络写入路径，
把它们留在合同里会让标记集不可达——编排器会等一个没人打印的标记，该轮永远无法
通过（r5 就是如此：client `LOIMI_VM_RESULT=0` 且 `ALL_CHECKS_PASSED=True`，编排器
仍在 300s 后超时）。写路径的覆盖仍在 `tests/product` 与其自己的 KVM 记录里，见
[`docs/research/v0.2.0-multi-vm.md`](../../docs/research/v0.2.0-multi-vm.md)。
`tests/product_vm` 的 `MarkerContractTests` 三向钉住这条不变式：声明的标记必须有
产生者，产生者必须已声明，且**产生顺序必须等于声明顺序**
（`test_produced_order_matches_the_declared_client_order`）。顺序不是排版细节：
`orchestrator.parse_serial_markers` 要求串口里的序列恰好等于 `CLIENT_MARKERS`，
一处错位就足以让"当轮全部标记均为 True"的一轮判失败——v030-release10 首轮正是如此
（§6.17.1）。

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

- 这是**合成拓扑的 v0.3 LAN 垂直切片证明**，不等于完整产品实现（透明代理、
  PPPoE、DNSSEC、IPv6 等仍属路线图后续阶段；见
  [`docs/product/v0.3.0-release-record.md`](../../docs/product/v0.3.0-release-record.md)）。
- 两个 mcast 虚拟网络各是共享单一 L2，**没有** VLAN、真实交换硬件或真实二层
  干扰；DHCP 客户端是手写 fixture（`roles/dhcp_client.py`），不是 dhclient/udhcpc。
  它证明的是**网关 responder 与客户端状态机的互通**，不是"兼容所有客户端实现"。
- **管理面仍是静态地址**：这是带外控制与证据通道，故意不走进 LAN 切片。因此本
  场景不能外推"管理面也由 loimi 供给"。
- **重启边界**：guest 无持久磁盘，`/run/loimi/leases.toml` 与 `state.toml` 都在
  tmpfs 上。场景中的“重启后租约恢复”是 **loimi 进程级重启**（由
  `gateway_supervisor.py` 夹具触发 SIGTERM + 重新 `loimi serve`），证明的是新进程
  重新读账本、同一客户端拿回同一地址；**不是**整机断电/冷启动或磁盘持久化。
  冷启动持久化需真实磁盘镜像，超出本场景范围。
- `gateway_supervisor.py` 是**仅测试**夹具（无鉴权控制端口 :8999，dev-only），
  **不是** loimi 的恢复路径；其 `drift` 动词在 v0.3.0 场景中**未被使用**（LAN 地址
  是启动前提，删它测的是地址供给而不是 DHCP/DNS/NAT）。
- LAN 切片的地址 `10.14.0.1/24` 由 `gateway.sh` 在启动时安装，**不是** `LanService`
  自己装的。`docs/research/v0.3.0-review-record.md` §4.4 的 P-4 已登记该边界：本
  切片证明的是 DHCP/DNS/NAT 服务，不是"LAN 地址由切片自管"。
- 上游 DNS fixture 只答 UDP 53 的 A 记录；**不**实现 TCP、DNSSEC、EDNS fallback。
  HTTP fixture 是 stdlib 单线程 TCP 服务，**不**是生产 HTTP 栈；它的 `/peer`
  端点是**证据专用**观测面。
- `LAN_STOP_DENIES` 的失效原因必须是"网关不再服务"：client 保留租约（内核不会自动
  删除已装地址），所以 stop 之后 DNS 无监听、HTTP 无人 masquerade。本场景**不**
  验证 stop 后客户端重新获取租约的流程。
- `API_STATUS` 只检查状态合同与三个组件存在，不断言具体 L1 判断词；`API_INTERFACES`
  也不把 `link_state`（L2）当作 `state`（L1）。L1 分支由后端单元测试覆盖，不能由本场景外推。
- **前提可证伪**：client 的 `LOIMI_CLIENT_LAN_ADDRESSLESS=True` 与
  `LOIMI_VM_RESULT=0` 都由证据门逐份重解析原始串口并要求**恰好一次**；一个仍带静态
  LAN 地址的旧镜像过不了这道门，即使它打印了全部标记。
- 若宿主缺 KVM/libvirt/内核/模块/内存，编排器精确报 `unavailable`，不伪报。
- **netfilter 闭包是构建期契约，且只属于逃生舱档**：`build_initramfs.py` 的
  `required_module_files()` 对 `constants.NETFILTER_MODULES` 的每个名字要求**恰好
  命中一个文件**，否则构建失败；默认档的该集合为空，因此它**成功返回空映射**而不是
  中止一次正确的构建（否则发布档根本构建不出来）。`gateway.sh` 以"面包是否给了模块"
  为分支：非空则逐个 `insmod` 并对 `nft` 可用性 fail-closed，空则如实说明"该后端
  只转发、没有模块要加载"——静默跳过会让"跳过"与"从未包含"在串口里无法区分。
- **NAT profile 是 manifest 事实**：gateway manifest 记 `nat_backend`、`masquerade`、
  `nat_features` 与模块闭包，编排器在**绑定阶段**（定义任何 domain 之前）校验它们与
  环境一致；不符即 `SceneError`，不允许用另一 profile 的二进制冒充本轮证据。三份
  manifest 的 `sources` 都不含 `docs/**`，所以文档回填不会使 KVM 证据漂移。
- **默认档的 KVM 证据只覆盖"转发不改写"**：它证明网关确实按路由把
  `10.14.0.100 ↔ 10.13.0.3` 双向送达且源地址未被改写；它**不**证明 NAT、也不证明
  任何 eBPF 数据面。
- **源地址校验只覆盖一个方向、一个地址族、一个对称拓扑**：`rp_filter=1` strict 只丢
  "反向路径不从来路接口出去"的包，所以本场景证明的是"从 WAN 入口进来、源地址伪装成
  LAN 的包被丢"，**不**证明 LAN 主机伪造 WAN 源地址（那需要源前缀检查，属 v0.3.1
  eBPF 数据面），也不覆盖 IPv6。伪造包由上游 fixture 用 `IP_HDRINCL` 发出，不经过
  真实交换机的 ingress 过滤；它证明的是**网关的反向路径检查**，不是"网络里没人能
  伪造源地址"。一个 `conf.all=2` 的宿主上该策略按设计以 `source_validation_override`
  拒绝启动（本模块不写共享的 `conf.all`），本场景**没有**该形态的观测：本机实测
  `all=0 default=2`、guest 里 `eth0`/`eth1` 都是 `0`。
