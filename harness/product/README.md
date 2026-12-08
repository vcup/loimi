# harness/product — v0.1.0 多 VM 产品场景

本目录是 **gateway/client/upstream 三 VM libvirt 场景** 的一级源码：三个角色化
initramfs + 一个编排器，用真实 KVM 证明 v0.1.0 生产垂直切片的最小闭环
（虚拟网络、直接内核启动、静态地址、网关运行 loimi、客户端 DNS/HTTP 请求、
上游 DNS/HTTP 服务、管理 API 验证、清理与证据）。它**不修改**任何生产 Rust 代码。

## 场景拓扑

```
            shared mcast virtual network (239.255.42.42:<per-run-port>)
  ┌──────────────┐      ┌──────────────┐      ┌──────────────┐
  │   gateway    │      │    client    │      │   upstream   │
  │  10.13.0.1   │◄────►│  10.13.0.2   │◄────►│  10.13.0.3   │
  │  loimi serve │      │ DNS/HTTP+API │      │ DNS + HTTP   │
  │  :8443 mgmt  │      │  evidence    │      │ :53 / :8080  │
  └──────────────┘      └──────────────┘      └──────────────┘
```

- **虚拟网络**：libvirt `<interface type='mcast'>`（QEMU `socket,mcast=ADDR:PORT`），
  三个 guest 共享同一 L2。每轮 run 由编排器分配独立端口，避免并发串扰。
- **直接内核启动**：`<kernel>/<initrd>/<cmdline>` 直启，无磁盘镜像。
- **角色化 initramfs**：同一 `poweroff.c` + `/init.sh` 按内核命令行
  `loimi.role=gateway|client|upstream` 分发到 `/roles/*`。
- **静态地址**：无需 DHCP，各 guest 用 `ip addr add` 配置 10.13.0.x/24。
- **网关运行 loimi**：`loimi serve --config /roles/loimi.toml`（管理 API + DNS
  resolver，上游指向 `upstream:53`）。
- **上游服务**：合成权威 DNS（UDP 53，答 `loimi.test`）与 HTTP fixture
  （TCP 8080，`GET /hello`），均为 stdlib-only Python。
- **管理 API 验证**：client 经 Bearer token 调 `/healthz`、`/api/v1/status`、
  `/api/v1/network/interfaces`、`/api/v1/dns/resolve`。
- **清理与证据**：每 domain 先写 receipt 再 `define/start`；`down` 核对
  receipt 身份后 `destroy/undefine` 并删 receipt；串口标记写入 evidence。

## 文件

| 文件 | 用途 |
| --- | --- |
| `constants.py` | 场景常量（地址、端口、token、mcast、串口标记）；单一事实来源。 |
| `poweroff.c` | 静态 `/init`：挂载 proc/sys/dev，`sh /init.sh`，打印 `LOIMI_VM_RESULT=<rc>`，`reboot(RB_POWER_OFF)`。 |
| `init.sh` | 按内核命令行 `loimi.role=` 分发。 |
| `roles/gateway.sh` | 静态地址 + `loimi serve` + 本地 `/healthz` 就绪。 |
| `roles/client.sh` | 静态地址 + 等待 L2 就绪 + 调用 `client_checks.py`。 |
| `roles/upstream.sh` | 静态地址 + 启动 DNS/HTTP fixture。 |
| `roles/client_checks.py` | 跨 VM 证据检查（L2、上游 HTTP、loimi 管理 API、DNS）。 |
| `roles/dns_server.py` / `http_server.py` / `wait_http.py` | 上游 fixture 与就绪探测。 |
| `build_initramfs.py` | 按 `--role` 构建角色化 initramfs（复用 `harness/vm/build_initramfs.py`）。 |
| `orchestrator.py` | 三 domain 生命周期编排、串口标记核对、清理与证据。 |
| `README.md` | 本文件。 |

## 串口证据协议

每个角色在**自己的串口**打印属于它的标记；client 是场景的权威报告者，
打印跨 VM 检查结果，最后退出。**`LOIMI_VM_RESULT=<rc>` 是 client-only**：
静态 `/init` 在每个 guest 中打印它，但只有 client 角色脚本执行完整检查后退出；
gateway 与 upstream 由编排器保持运行直到 teardown，不产生本次检查的退出码。
因此 `LOIMI_VM_RESULT=0` 只证明 client 的全部检查通过，不能写成“三 guest 均为 0”。
标记顺序与取值由 `constants.MARKERS` 固定，编排器与测试据此解析：

```
LOIMI_PRODUCT_GATEWAY_IFACE_UP=True    (gateway)
LOIMI_PRODUCT_GATEWAY_HEALTHZ=True     (gateway)
LOIMI_PRODUCT_UPSTREAM_IFACE_UP=True   (upstream)
LOIMI_PRODUCT_CLIENT_IFACE_UP=True     (client)
LOIMI_PRODUCT_L2_GATEWAY=True          (client)
LOIMI_PRODUCT_L2_UPSTREAM=True         (client)
LOIMI_PRODUCT_HTTP_UPSTREAM=True       (client)
LOIMI_PRODUCT_API_HEALTHZ=True         (client)
LOIMI_PRODUCT_API_STATUS_NOAUTH=True   (client)
LOIMI_PRODUCT_API_STATUS=True          (client)
LOIMI_PRODUCT_API_INTERFACES=True      (client)
LOIMI_PRODUCT_API_RESOLVE=True         (client)
LOIMI_PRODUCT_ALL_CHECKS_PASSED=True   (client)
LOIMI_VM_RESULT=0                      (client-only；每 guest 的 init 都可打印，但只有 client 在此退出)
```

## 边界（必须诚实标注）

- 这是**合成拓扑的 v0.1 垂直切片证明**，不等于完整产品实现（R3 网络底座 /
  R4 完整功能仍属路线图后续阶段）。
- mcast 虚拟网络共享单一 L2，**没有** VLAN、NAT、防火墙或真实二层硬件；
  静态地址**不经过 DHCP**。
- 上游 DNS fixture 只答 UDP 53 的 A 记录；**不**实现 TCP、DNSSEC、EDNS
  fallback 语义。HTTP fixture 是 stdlib 单线程 TCP 服务，**不**是生产 HTTP 栈。
- loimi 的 DNS resolver 走 `upstream:53`，不经过客户端本机 resolver 配置。
  网关运行 loimi 用的是 fixture token（`constants.TOKEN`），**非**生产凭证。
- `API_STATUS` 只检查状态合同与三个组件存在，不断言具体 L1 判断词；`API_INTERFACES`
  也不把 `link_state`（L2）当作 `state`（L1）。L1 分支由后端单元测试覆盖，不能由本场景外推。
- 若宿主缺 KVM/libvirt/内核/模块/内存，编排器精确报 `unavailable`，不伪报。
