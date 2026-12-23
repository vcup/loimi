# Loimi v0.4.0 依赖矩阵

单文件包含 WebUI 和 ownct 对象。ownct 使用 Rust `aya-ebpf`，由 Aya 在 WAN 的 ingress 和 egress 仅通过 TCX 挂载。要求 Linux 6.6+，挂载失败时不得回退。编译该对象无需 Clang 和 BPF C 头文件，构建和运行 ownct 均无需 libbpf。

| 阶段或功能 | 所需条件 | 依据 |
| --- | --- | --- |
| 构建单文件 `make loimi-single` | Make、Rust/Cargo、依赖源码、cc、与 Rust 匹配的 `rust-src`、PATH 中的 `bpf-linker`（子 Cargo 使用 `RUSTC_BOOTSTRAP=1` 和 `-Z build-std=core`），另需下行前端工具 | [对象构建](../../crates/loimi-core/build.rs)、[资源嵌入](../../crates/loimi/build.rs) |
| 单独构建 WebUI `make webui-build` | Python 3、Trunk、Rust 的 `wasm32-unknown-unknown` 目标及匹配的 wasm-bindgen 工具，输出 `webui/dist` | [前端规则](../../mk/product/webui.mk) |
| 安装现成二进制 | `/bin/sh`、GNU coreutils（含 `stat -c`、`mktemp`、`install`、`mv -fT`）、随附两个 unit 和目标目录写权限 | [安装脚本](../../packaging/install.sh) |
| 启动历史 x86-64 样本 | glibc 加载器、libc、libm、libgcc_s，具体 SONAME 见下 | 本地 ELF 核对 |
| 使用随附网关服务 | 支持 `LoadCredential` 的 systemd、0600 配置、可写状态目录。以 root 调整转发 sysctl，权限边界含 `CAP_BPF`、`CAP_NET_ADMIN`、`CAP_NET_BIND_SERVICE`、`CAP_NET_RAW` | [网关 unit](../../packaging/loimi-gateway.service) |
| ownct NAT | IPv4 转发、BPF 系统调用、TCX 双向链接支持。归属回读只用 `BPF_PROG_QUERY`（program ID、link ID 与 revision），所需能力为 `CAP_BPF` 与 `CAP_NET_ADMIN`，**不需要 `CAP_SYS_ADMIN`**；程序名仅作展示（`query_tcx` 经 `bpf_prog_get_fd_by_id` 读名字，需 `CAP_SYS_ADMIN`，被拒时名字为空，不影响归属判定与启动）。能力被拒时 LAN 启动在写任何资源前以 `nat_unavailable` 拒绝，状态保持「已停用」，不会出现中途 `nat_ebpf`；WAN 接口暂不存在（如 PPP 未就绪）不算能力缺失。无需外置 `.o`、clsact、nftables、iptables 或 nf_conntrack | [ownct](../../crates/loimi-core/src/ownct.rs) |
| WAN、DHCP 和 IPv6 | iproute2 的 `ip` 需在 PATH 中且可通过 `/usr/bin/ip` 调用，支持 JSON 输出。原始链路收发需 packet socket，双栈需内核 IPv6 | [WAN 管理接口](../../crates/loimi/src/wan_api.rs)、[WAN 模型](../../crates/loimi-core/src/wan.rs)、[DHCP](../../crates/loimi-core/src/dhcp_client.rs)、[IPv6](../../crates/loimi-core/src/ipv6.rs) |
| 仅有线 PPPoE | `/usr/sbin/pppd`、系统 PPPoE 插件、内核 PPP/PPPoE 支持、root 权限，以及 Loimi 配置中的 `device`/`username`/`password`（无需手写 peer 文件或 secrets 文件） | [拨号实现](../../crates/loimi-core/src/pppoe.rs) |
| 仅需 USB 模式切换时 | udev 规则触发 `usb_modeswitch`。不使用 ModemManager 或 `mmcli` | [验收范围](v0.4.0-acceptance.md) |

## 运行验证

在隔离来宾内记录 `uname -r`、`/proc/modules` 和 `bpftool link show`，比较启动前、运行中和停止后的 WAN 双向 TCX 链接。配置预检与 `ldd` 无法验证挂载。按[部署指南](gateway-quickstart.md)核对同一二进制的页面、API 和真实 NAT。

## 历史构建与测试记录（迁移前，不适用于当前部署）

源码基线 `ffd3194`。使用已有产物，未重新构建。`sha256sum` 核对 `target/release/loimi`、`target/product-vm/ebpf/loimi` 和 `artifacts/vm/product-initramfs-build/product-gateway-20261213T113450851037992-ebpf/rootfs/usr/bin/loimi`，三者均为 `4ce6b50d199bf3aaca887805faa9102eb4a910eac59c3aaad40055fd9203f06d`。

- `target/release/loimi --help` 可显示命令。`ldd target/release/loimi` 解析到 `/lib64/ld-linux-x86-64.so.2`、`libc.so.6`、`libm.so.6`、`libgcc_s.so.1`。`ldd /usr/lib/libbpf.so.1` 另见 `libelf.so.1`、`libz.so.1`、`libzstd.so.1`。上述 guest 根目录含 libbpf 1.8.0 和这些库。
- 宿主 `7.3.8-arch1-1` 的 `/proc/config.gz` 中 `CONFIG_INET`、`CONFIG_PACKET`、`CONFIG_BPF_SYSCALL`、`CONFIG_NET_CLS_ACT` 均为 `y`。`CONFIG_NET_SCH_INGRESS`、`CONFIG_NET_CLS_BPF` 为 `m`，在 `/proc/modules` 实见 `sch_ingress`、`cls_bpf`。另见 `bridge`。`CONFIG_NET_ACT_BPF=m` 但未见 `act_bpf`。JIT 和内核 BTF 均开启，本次未验证关闭时的兼容性。
- [产品 VM 打包脚本](../../harness/product/build_initramfs.py) 当时解析 TC 模块依赖。上述网关根目录实际含 `sch_ingress.ko.zst`、`cls_bpf.ko.zst` 和模拟网卡驱动 `e1000.ko.zst`。其中 e1000 随测试网卡选择。guest 中的 Python、Make、Git、rsync、ping、tc 等测试工具无需随单文件一并部署。

上述只读盘点未启动 VM。随后曾独立运行 `python3 -B harness/product/wan_smoke.py --binary target/release/loimi`，在同一来宾核对内嵌 HTML、Wasm、认证 API、TCP NAT 的失败对照及停机清理，`/proc/modules` 实测为 `cls_bpf`、`sch_ingress`、`veth`，其中 `veth` 用于隔离测试拓扑。打包清单和宿主模块不能证明 guest 实际加载情况。
