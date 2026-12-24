# 基础网关部署：配置预检与管理服务

本文适用于采用 [KDL 配置](configuration.md)的版本。CLI 命令及参数详见[命令参考](cli.md)。**Loimi 通常无头运行，管理员在主机之外操作**：管理面是嵌入式 WebUI 与 TLS 远程 CLI，不要求本机浏览器、本机终端或本机 CLI；只有管理面完全不可达时才使用本地逃生命令。先在隔离虚拟机验证管理服务，再从独立控制台切换到网关。网关会修改地址、路由和转发状态。

## 单文件试用

在当前用户拥有的空私有目录中放入 `loimi`，运行 `./loimi quickstart`。`./loimi` 只显示帮助。`quickstart` 生成 `0600` 的 `loimi.kdl` 与显式 state-dir，启动回环管理服务，并在启动日志打印一次性 bootstrap 链接。打开该链接创建管理员账号（不自动登录，完成后跳登录页），再用新凭据登录 WebUI。不要分享配置或令牌。再次启动沿用原令牌。修改配置后使用 `./loimi serve`，需要接管网络时在核对接口后显式使用 `./loimi serve --start-lan`。

交付物不需要外置页面、Wasm、BPF 对象或反向代理。当前 Linux 构建仍使用系统 C 运行库；WAN 管理需要 `ip`，ownct NAT 需要支持 TCX 的 Linux 6.6+。升级前先用旧版停止网关，确认旧挂载已清理，保留其他程序的过滤器。启用托管 PPPoE 还需要 root 运行的 pppd、对应插件与内核 PPP/PPPoE 支持，凭据写入配置，见[有线 PPPoE 托管拨号](pppoe.md)。只为实际启用的协议提供内核能力，无需为管理页面加载转发模块。旧版启用 netfilter 时先用旧程序停止服务并确认旧规则已清理，再替换二进制。

### 远程管理的最小配置

要在主机之外管理，管理监听需要显式允许远程并提供 TLS。自签证书会在 state dir 自动生成；生产也可使用外部证书。

```
management {
    listen "0.0.0.0:8787"
    token "EXAMPLE_ONLY_REPLACE_BEFORE_USE_0000"
    state-dir "/var/lib/loomi/management"
    public-url "https://gw.example:8787"
    tls {
        server-name "gw.example"
    }
}
```

完整示例见[配置手册](configuration.md#一份可远程管理的配置)。

非回环监听（`listen` 不是回环地址）缺少 `management.tls` 会被配置校验与启动拒绝；`listen` 本身即暴露面声明，不再需要 `allow-remote`（旧配置中的该节点会作为未知节点被拒绝）。远程 CLI 必须用 `https://` 并校验证书；不提供跳过校验的开关。

## 手动配置部署

1. 按[依赖矩阵](runtime-requirements.md)准备匹配的 `rust-src` 和 `bpf-linker`，在仓库根目录运行 `make loimi-single`，得到内嵌 WebUI 和 ownct eBPF 对象的 `target/release/loimi`。如需单独打包 WebUI，运行 `make webui-build` 并收集 `webui/dist/`。
2. 在私有目录 `/etc/loimi`创建 `loimi.kdl`（权限 `0600`），填入以下配置。令牌可用 `od -An -N32 -tx1 /dev/urandom | tr -d " \n"` 生成，不使用示例字面值。`upstream` 应指向部署环境实际可达的 DNS；不使用外部解析时可省略 `dns` 块，网关仍会启动，相关查询会返回具名失败。若要远程管理，按上一节把 `listen` 改为非回环地址并加入 `state-dir` 与 `tls`；只在本机使用可保留回环明文。

```kdl
schema 1

management {
    listen "127.0.0.1:8787"
    token "EXAMPLE_ONLY_REPLACE_BEFORE_USE_0000"
    state-dir "/var/lib/loomi/management"
}

dns {
    upstream "1.1.1.1:53"
    upstream "9.9.9.9:53"
}

network {
    state-path "/var/lib/loomi/network-state.toml"
}
```

3. 运行 `target/release/loimi --config /etc/loimi/loimi.kdl config check`。成功显示 `Config valid`（`-o json` 返回 `"status":"valid"`）；同时报告管理监听地址、是否配置 LAN 以及 `warnings`（如主配置权限过宽、`lan.enabled #false` 的残留字段、尚未部署的外部证书）。警告不阻断预检。`config check` 不输出令牌，不绑定端口、不启动服务或验证实际 DNS 连通性。
4. 用同一配置运行 `target/release/loimi --config /etc/loimi/loimi.kdl serve`。从管理员所在机器验证：本机可运行 `loimi --config /etc/loimi/loimi.kdl status`；远程用 `loimi --server https://gw.example:8787 --ca <证书> status`（自签证书从 state dir 导出或使用 `--ca`）。`config_read` 表示配置文件无法读取；`config_parse` 表示不能解析；`listen` 表示服务无法绑定配置的管理地址。在浏览器打开管理地址（回环明文或 HTTPS），用启动日志中的 bootstrap 链接建号后登录。切换到 systemd 前停止前台服务。

## 安装管理服务

先暂存上一步构建的单文件版本。目标机无需另装 WebUI、ownct 对象或 BPF 编译工具。ownct 使用 Rust `aya-ebpf`，由 Aya 在 WAN 的 ingress 和 egress 仅通过 TCX 挂载。要求 Linux 6.6+，挂载失败时不得回退。无需安装 netfilter 工具或加载其模块。

```sh
set -e
stage=$(mktemp -d)
DESTDIR="$stage" sh packaging/install.sh target/release/loimi
"$stage/usr/local/bin/loimi" --config "$stage/etc/loimi/loimi.kdl" config check
```

目标 Linux 主机需要 systemd 247 或更新版本和 GNU coreutils。确认安装路径后，在目标机以管理员身份执行 `DESTDIR=/ sh packaging/install.sh target/release/loimi`。安装器同时部署[六种 shell 的补全](cli.md#shell-补全)，不改用户启动文件，不启动服务。再显式执行 `systemctl daemon-reload` 和 `systemctl start loimi`。用 `journalctl -u loimi -b` 诊断启动失败，或用 `systemctl stop loimi` 停止。该单元提供管理 API 和 WebUI，不获得配置 LAN 所需的网络管理权限。不要将带有生成令牌的暂存目录打包分发。

### 为什么 systemd 配置副本是只读的

`loimi.service` 与 `loimi-gateway.service` 使用 `LoadCredential=loomi.kdl:/etc/loimi/loomi.kdl`，把 `/etc/loimi/loomi.kdl` 复制到 systemd 的只读凭据目录（服务内为 `%d/loomi.kdl`）。`DynamicUser=yes`（管理单元）或 root（网关单元）运行的服务不应写这份副本；**也不应把订阅或状态写回 `/etc/loimi`**。因此：

- 账号、会话、TLS 自签证书（`tls-self-signed.*`）与 `bootstrap.json` 写入 `management.state-dir`（安装器生成的最小配置已写 `/var/lib/loomi/management`），位于 `StateDirectory=loomi`（`/var/lib/loomi`，0700，`UMask=0077`）内。
- WebUI/远程 CLI 可写的订阅写入 `proxy.subscription-store`（推荐 `/var/lib/loomi/subscriptions.kdl`），不写只读凭据副本。安装器生成的最小配置不含 `lan`/`proxy` 块，因此**不会**自动写 `subscription-store`；启用代理时在你的 `proxy` 块中加入 `subscription-store` 与 `manage-subscriptions #true`。
- 修改 `/etc/loimi/loomi.kdl` 本身仍由部署方/配置管理完成；改完运行 `loimi --config /etc/loimi/loomi.kdl config check`，再 `systemctl restart loimi`。日常的订阅、维护、会话与密码操作不需要编辑该文件。

systemd 单元示例（管理单元）：

```ini
[Service]
Type=exec
DynamicUser=yes
LoadCredential=loomi.kdl:/etc/loimi/loomi.kdl
StateDirectory=loomi
StateDirectoryMode=0700
UMask=0077
ExecStartPre=/usr/local/bin/loimi --config %d/loomi.kdl config check
ExecStart=/usr/local/bin/loimi --config %d/loomi.kdl serve
```

`loimi-gateway.service` 以 root 运行并限制 capability 为 `CAP_BPF CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW`，同时设置 `RuntimeDirectory=loomi`。`DynamicUser=yes` 的管理单元不能写 `/etc/loimi`，也不能写 root 所有的目录；自定义 `state-dir`/`subscription-store` 必须位于服务可写且持久的目录。

## 升级与回滚

从旧版回滚所需的外置资源也应随旧版保存。升级前备份当前二进制、shell 补全、systemd 单元和私有状态（含 `/var/lib/loomi` 下的 state-dir 与订阅 store）。安装器使用已有 KDL 配置预检候选二进制，成功后才替换文件；二进制、补全和单元分别原子替换，不构成跨文件事务。安装后执行 `systemctl daemon-reload` 和 `systemctl restart loimi`（网关模式改用 `systemctl restart loimi-gateway`），再用 `loimi --server https://gw.example:8787 --ca <证书> status`（或本机配置路径）确认 API 实际可用。失败时停止服务、恢复上一版二进制、补全及单元，然后重新加载并启动；若升级改变了状态格式，需先确认兼容性或恢复对应备份。

## 与其他网络服务共存

由用户按接口和资源分工，无需全局停用其他服务。先在目标网络命名空间用 `ss -luntp`、`networkctl status`、`ip route show table all` 和 `bpftool net show` 记录现状，启动、重启和停用后分别核对。

**TCX 顺序。** 在 `lan` 中设置 `tcx-order "last"`（默认）将 ownct 追加到已有程序之后，或设为 `"first"` 插到前面。此设置同时作用于 WAN ingress 和 egress，后续挂载仍可改变相对位置。需要观察原始报文的程序放在 ownct 前，需要观察转换结果的放在其后。ownct 返回 `TCX_NEXT` 继续执行。前序程序若直接返回 `TCX_PASS`、丢弃或重定向，ownct 可能收不到包。后序程序再改写地址或端口也可能破坏回程。在 WAN 页面按接口和方向查看实际挂载的程序。名称可能重复，可用程序 ID 和链接 ID 区分实例。拖动 Loimi 到两个实例之间或列表两端，其他程序保持原有顺序。若其他程序同时更改了链，请刷新后重新选择。拖动调整当前挂载，重新挂载后请复核实际顺序、双向计数及连通性。Loimi 只应移除自身链接。见[挂载逻辑](../../crates/loimi-core/src/ownct.rs)和[程序返回值](../../bpf/ownct/src/main.rs)。

**dnsmasq。** Loimi 的 [LAN 服务](../../crates/loimi-core/src/lan/runtime.rs)同时启动 DHCPv4（UDP 67）和 DNS（`dns-listen` 的 UDP 与 TCP）。DHCP 与 DNS 是两个独立失败域：DNS 的 UDP/TCP 对绑定失败时，DHCP 与转发继续运行，`lan status` 的 `dns_bind_error` 给出失败角色与地址、DHCP OFFER/ACK 省略 DNS 选项（option 6），LAN 组件显示为 `降级`；DNS 恢复后重新 `lan start` 即恢复通告。DHCP 端口被占则整个 `start` 以可重试的 `已停用` + `bind_failed:` 失败且不写任何转发状态。同一广播域只安排一个 DHCPv4 发租者。若 dnsmasq 只提供本机 DNS，可在其配置中使用以下设置，移除其他监听范围和 DHCP 地址池，让 Loimi 监听 LAN 网关地址的 53 端口。

```ini
listen-address=127.0.0.1
bind-interfaces
```

仅限制应答接口仍可能占用通配地址。`port=0` 只关闭 DNS，其他接口上的 DHCP 仍可能占用通配 UDP 67。若端口冲突，检查实际监听范围，必要时隔离到不同网络命名空间。避免两个解析器互相转发。见 [dnsmasq 手册](https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html)。

**systemd-networkd。** 可让 networkd 管理其他接口，或为 LAN 配置固定网关地址并设置 `[Network]` 下 `DHCPServer=no`。Loimi 管理 WAN 时，避免在同一接口重复启动 DHCP 客户端或写入同一地址、默认路由和策略规则。检查 networkd 重配时对外部路由和规则的清理，以及双方对 IPv4 转发、反向路径检查和 IPv6 RA 的设置。若另有机制负责创建并拉起 WAN，可在首个匹配该口的 `.network` 文件中用 `[Link]` 下的 `Unmanaged=yes` 交出管理权。见 [systemd.network](https://www.freedesktop.org/software/systemd/man/latest/systemd.network.html) 和 [networkd.conf](https://www.freedesktop.org/software/systemd/man/latest/networkd.conf.html)。

## 数据面边界

管理 API 可用不代表网关可用。实验主机上，可用 `serve --start-lan` 显式启动已配置的 LAN；部署方须准备接口、上游连接和必要权限。普通 `serve` 不自动启动 LAN，但通过管理 API `POST /api/v1/lan/start` 启动的切片会在进程收到 SIGINT/SIGTERM 时先释放转发与租约锁再退出；`serve --start-lan` 的 LAN 切片同样在 SIGINT/SIGTERM 时被停止并释放。正常 SIGINT/SIGTERM 路径快速清理并退出 0。**SIGTERM 收尾有界**：管理 HTTP drain 2s，等待 data-plane driver 约 12s（覆盖托管 pppd 自身 8s 停止界），清理中等待 LAN gate/事务释放与最终 `LanSurface::shutdown()` 每步约 2s，Tokio runtime 以 `shutdown_timeout` 约 2s 兜底。若清理未确认（LAN worker 仍占用 gate/事务、data-plane driver 未在宽限内完成，或最终 LAN 释放失败/超时），进程仍在界内退出但退出码为 1，stderr 输出 `status=failed`、`stage=serve`、`kind=stop_incomplete` 的失败信封并记 WARN 日志（含 shutdown requested 与未确认项）；它不误报为 `outcome_unknown`/`lifecycle_busy`，也不以 `restart_process` 作为进程退出出口。**阻塞生命周期 worker 仍不可取消，没有线程级取消、needs_recovery 隔离或 in-process 自愈**；超时后由 OS 在进程退出时关闭 fd 释放 `<lease_path>.lock` 的 lease flock，仍持有 gate 的 worker 不会被请求侧强行释放。强制终止（如 SIGKILL）不保证清理。`loimi.service`/`loimi-gateway.service` 的 `Restart=on-failure` 与 `RestartSec=5s` 意味着外部 SIGTERM 导致 exit 1 时 systemd 会在 5s 后重启；显式 `systemctl stop` 不触发该重启。基础验收还须验证客户端 DHCP、DNS、双向转发和重启恢复。历史版本边界见[发布记录](v0.3.0-release-record.md)。

## 静态 WAN 配置

静态模式需要 iproute2。WAN 接口必须已由部署系统创建并置为 UP，Loimi 会读取其 ifindex，添加配置中的静态 IPv4 和一个带专属 metric 的 main-table 默认路由。主路由表已有其他默认路由时，Loimi 保留外部默认并另行添加自有默认；不覆盖或删除外部路由。接口上额外的 IPv4 地址同样保留，也不接管 DHCP 地址、DHCP DNS 或链路状态。

```kdl
wan {
    interface "wan0"
    address "192.0.2.2/24"
    gateway "192.0.2.1"
}
```

`loimi --config /etc/loimi/loimi.kdl wan inspect` 在当前网络命名空间只读检查链路、IPv4 和主路由表默认路由，不依赖运行中的管理服务。`configured` 只表示本地状态相符，`reachability` 为 `null`；`default_missing` 表示没有任何默认路由，`default_external` 表示只有外部默认路由、Loimi 尚未发布自有路由，`default_shared` 表示自有与外部默认路由并存，`foreign_defaults` 给出外部默认条数。网关运行期间会定期检查静态配置，自动补回缺失的自有默认路由，无需重启。如有异常，请检查其他网络管理器和网关日志。

## DHCP 上联

用以下配置替换静态 `wan`。网关启动内建 DHCPv4 客户端取址和续租。确保 wan0 已启用、上游提供 DHCP，且没有其他客户端管理该接口。

```kdl
wan {
    mode "dhcp"
    interface "wan0"
}
```

## 实验网关配置

安装器同时部署两个互斥单元。`loimi` 使用动态用户。`loimi-gateway` 以 root 运行，能力包括 BPF、网络管理、绑定低端口和原始套接字。切换时管理连接会中断；远程操作时准备另一条管理路径（例如仍可达的 HTTPS/WebUI 或本地逃生命令），不要只依赖当前浏览器会话。

在安装器配置中追加上面任选一个 `wan` 和下面的 `lan`。按实际网络替换接口、地址和 DNS。确保 eth1 已启用、LAN 无其他 DHCP 服务，且 DNS 可经 wan0 到达。示例适用于对称路由。

声明 `wan` 时默认启用内置 eBPF NAT 和 ownct 连接跟踪。仅配置 `lan` 时默认只转发。

可在 `lan` 块中用 `masquerade #false` 显式关闭地址转换。启动前重新执行配置预检。

```kdl
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.109"
    lease-path "/var/lib/loomi/leases.toml"
    forwarding-state-path "/run/loimi/forwarding.toml"
    lease-seconds 3600
    dns-upstream "10.13.0.3:53"
    wan-interface "wan0"
}
```

```sh
loimi --config /etc/loimi/loimi.kdl config check
systemctl disable --now loimi
systemctl start loimi-gateway
loimi --config /etc/loimi/loimi.kdl lan status
journalctl -u loimi-gateway -b
```

验证客户端取址和解析后，可用 `systemctl enable loimi-gateway` 设置开机启动。仅选择一个服务开机启动。退出实验时执行 `systemctl disable --now loimi-gateway`，确认转发状态已恢复；落地检查 `journalctl -u loimi-gateway` 是否出现 `stage=serve`/`kind=stop_incomplete` 的未确认清理告警。需要恢复管理服务时执行 `systemctl start loimi`。两个单元均为 `Type=exec`、`Restart=on-failure`、`RestartSec=5s`、无 `TimeoutStopSec`：显式停止不会因退出码 1 重启；外部 SIGTERM 若使进程以 exit 1 结束（清理未确认），systemd 会在 5s 后重启并按当前配置再次尝试；仍无线程级取消，重启不等于已清理确认。

## 多线路和本地 DNS

下面是替换单一 `wan` 和 `dns` 的配置片段，保留管理和 LAN 配置，按实际接口修改；`lan` 中设置 `wan-interface "wan0"` 和 `wan-interface "wan1"`。两条物理接口需已启用。不要同时配置 `wan` 和 `uplink`。

```kdl
dns {
    lease-domain "home.arpa"
    cache-entries 1024
    upstream "192.0.2.53:53"
    route "corp.example" {
        upstream "192.0.2.54:53"
    }
}

uplink "primary" {
    priority 10
    dns-upstream "192.0.2.53:53"
    wan {
        mode "static"
        interface "wan0"
        address "192.0.2.2/24"
        gateway "192.0.2.1"
    }
}

uplink "backup" {
    priority 20
    wan {
        mode "dhcp"
        interface "wan1"
    }
}
```

优先级数值小的线路优先。单活模式按载波切换，不保证原连接不断。管理页 `/wan` 支持在单线与多线之间切换。仅保存配置不会更改运行状态；重启前可回滚至运行配置。工作副本保存在网络状态路径附加 `.uplinks.json` 后缀的私有文件中，配置预检也读取该文件。并发变更冲突返回 409，先刷新再编辑。`wan inspect` 读取期望配置及接口观测，用 `loimi wan status` 核对运行选线。

在 WebUI 的“多线路配置”中，可分别填写 TCP 探测目标（IPv4 地址和端口，例如 `192.0.2.1:8080`）与连续失败次数（1–10）。两项同时留空即可关闭该线路的主动探测。可仅保存或在线应用。

`serve --start-lan` 启动后可点击“在线应用”。切换会重建数据面；管理监听器、认证与长期管理面不随 generation 替换重建，已有管理连接（包括滞留的请求）不会被断开。`POST /api/v1/wan/apply` 返回 202 仅表示受理；用 `GET /api/v1/wan/apply` 核对操作 ID 和结果。**保存与激活分离**：候选配置可以先保存，即使它的链路当前未就绪；激活时在有限窗口（约 15 秒）内重试观察候选静态链路，失败则恢复原配置。候选就绪后才持久化；启动失败或 45 秒内未就绪会尝试恢复原配置。`applied`、`rolled_back` 和 `rollback_failed` 分别表示应用成功、已恢复、无法确认恢复。`rollback_failed` 时不要重复提交同一改动：可调用 `POST /api/v1/wan/recover`（或 `loimi` 管理接口）重新监督当前已保存配置并恢复；恢复成功记为 `recovered`，恢复失败仍是 `rollback_failed`。`rollback_failed` 期间只拦 WAN 激活与其他竞争性网络写，登录、只读诊断、配置保存、代理管理与该恢复操作仍可用。管理面先于数据面启动：`/api/v1/status` 顶层 `supervision` 报告 `waiting` 与各组件状态（`ready|waiting|degraded|unavailable|needs_recovery`）；等待 WAN 就绪期间只有与网络 owner 竞争的写被拒绝（`wan_waiting`），管理面其余功能保持可用。

在 `uplink` 中可设置稳定的 `maintenance-line 1` 和 `quota { sim 1; outlet 1; group 1; interface "wan0"; }`。先创建对应账本及限额；托管 PPP 必须显式指定物理计数接口。约每两秒采样，非逐包限速。硬限、维护窗口或相关账本不可用会排除绑定线路。按月换期或维护结束后还须符合链路健康条件。

点击“刷新线路状态”查看当前运行配置。多线路接口 `/api/v1/wan/status` 的 `uplink_status` 按运行线路 ID 返回 `selected`、`reason` 和外部默认路由条数 `foreign_defaults`。加权模式区分等待 DHCP 租约、等待 PPPoE 会话、物理链路断开、健康探测失败、偏好冲突（`preference_conflict`）和因外部路由占用保留度量值而未发布的默认（`unavailable`）。主备模式的“备用”只表示未选中，不证明备用线路可用。仅启动管理服务时显示“未接管”。“使用中”表示已选为出口，不保证公网可达。

可选：在 `uplink` 内、`wan` 之前加入 `probe { tcp "192.0.2.1:8080"; failures 3; }`，替换为本线路实际提供的稳定 TCP 服务。主备模式只在活动出口探测，单次超时 1 秒，探测间隔约 2 秒。连续失败达到阈值且有备用线路时换线。约 30 秒后试回主线，持续失败时退避至 5 分钟；试回可能短暂中断备线。未配置时不主动探测。

需要 LAN 跟随出口时，省略 `lan` 中的 `dns-upstream`：显式 LAN 配置优先于每线路 DNS，随后是 DHCP/PPP 协商结果、全局默认上游。条件转发按最长域名后缀选择独立上游池，失败不转给普通上游。

开启 `lease-domain` 后，LAN DNS 为确认的有效 DHCPv4 租约注册合法单标签主机名的 A 和 PTR，TTL 为 0。重名不抢占，静态权威记录优先。管理解析器没有实时租约时不会向外部查询租约域。

## IPv4 多活与区域传送

加权模式支持静态 IPv4、DHCPv4 和托管 PPPoE，可按线路启用 `ipv6 #true`。LAN 启用时 NAT 由 ownct 承担；`lan.masquerade #false` 或加权 IPv6 无 LAN 不再拒绝配置，而是由 `config check` 报告 `weighted_nat_unavailable` / `weighted_ipv6_unavailable` 警告并继续运行（IPv4 加权路由照常安装；加权 IPv6 无 LAN 时不启动 IPv6 半边）。加权与主备共用长期管理面：数据面 generation 失败、LAN 未就绪或等待租约/PPP 会话时，管理监听器、认证与只读诊断保持服务，`/api/v1/status` 的 `supervision` 报告 `waiting` 与组件状态。单 WAN 或主备模式下 `ipv6 #true` 但没有启用的 LAN 或 `lan.interface` 时，IPv6 前缀委派半边跳过并报告 `ipv6_without_lan`，IPv4 WAN 与管理面继续。委派前缀的源路由绑定提供前缀的出口；托管 PPP 先协商 IPv6CP。所有 `uplink` 都需填写 `weight`（1–256，写在 `wan` 之前），例如分别填 1 和 2。清空全部权重恢复主备模式。权重影响新流的分布，不承诺带宽比例。

在 WebUI 的“多线路配置”中为每条线路设置权重，然后在“首选本线路的客户端”中填写内网 IPv4 地址，多个地址用英文逗号分隔。清空该字段可取消偏好。可在线应用或仅保存后重启。

在首选出口的 `uplink` 下、`wan` 之前填写 `prefer-client "10.14.0.100"`，让来自 LAN 接口的该 IPv4 地址优先使用此线路。建议固定客户端租约。每个地址只能指定一个首选出口。线路退出后允许回退到其他健康线路，恢复后重新优先使用它。这不是禁止跨线路转发的访问控制，也不保证已有连接跨出口保持。未列出的客户端仍按权重分流。

使用偏好时，请预留规则优先级 21000 和表号 41000 起、按配置中的线路序号（从 0 开始）偏移的资源。其他线路掉线或重新拨号不会改变该序号，重排配置则会改变。发现外部占用时，该线路的偏好跳过且不写入，其他线路偏好仍生效；Loimi 不覆盖外部规则或路由。

LAN 显式指定的解析器优先。否则可在 `uplink` 下填写 `dns-upstream "192.0.2.54:53"`，仅替换该线路协商的 DNS。LAN 转发器按线路优先级和 ID 排序，即使两个接口提供相同地址和端口，首选超时后仍会通过备用接口查询。没有线路 DNS 时使用全局上游。

加权线路若续租仅改变 DNS 上游，网关在现有监听器上切换解析器，不重建 LAN 和 ownct。新查询使用空缓存，转发计数重新开始；在途查询仍可按旧配置完成。共享网关先添加新解析器所需的主机路由，切换后撤销不再需要的旧路由。刷新被拒绝时保留原解析器并重试，检查日志中的 `DNS update rejected` 及冲突的主机路由。地址、网关或 PPP 会话变化也不保证已有连接持续。

通常应使用不同出口子网。两个物理隔离的静态或 DHCP 出口可使用相同子网和相同网关地址，要求前缀长度相同、本机地址不同。部分重叠的子网和相同本机地址仍不支持。共享子网的 TCP 探测目标、线路直连 DNS 和 直连 DHCP 服务器（选项 54）使用多路径主机路由。运行中若该目标的主机路由消失，网关会自动补建；若同目标已有其他路由，保留该外部路由并跳过自有安装。停机按目标、协议、度量值与下一跳核对后清理，不删除外部路由。双 DHCP 单播续租已验证直连服务器与网关同址和不同址的场景。跨网段 DHCP 中继尚未实测。

双拨时每条线路使用不同的逻辑 `interface` 和物理 `device`，并在该线路的 `wan` 中分别给出 `device`、`username`、`password`；字段与运行时行为见[有线 PPPoE 托管拨号](pppoe.md)。托管会话使用 pppd 的 `ip-up-script` 通过 Loimi 私有钩子记录每个会话的 IPv4 地址与 DNS，取代默认的 ip-up 回调；不读取或写入全局 `/etc/ppp/resolv.conf`。有可用租约和网关的 DHCP 线路参与加权。单线失效后，剩余线路可以继续承接新流。租约集合变化或 PPPoE 重新拨号时只替换数据面 generation 与其 LAN/DNS owner，管理监听器、认证与只读诊断不重建；已有连接的 NAT 映射可能改变。全部动态线路失去租约且无静态线路时，保留 LAN DHCP、本地 DNS 和管理服务。离线服务不接管内核转发，重新取址后恢复出口。

加权线路可各自配置 `probe { tcp "192.0.2.1:8080"; failures 2; }`。目标必须是该 WAN 直连子网的其他主机，确保撤销默认路由后仍可探测。连续失败时移除该出口，全部失败时撤销默认路由；探测成功后重新加入。切换可能改变存量流出口。

`dns` 中的同名 `zone` 可按 `client "10.14.0.0/24"` 区分来源，最长前缀优先，省略 `client` 表示默认视图。受限子域没有匹配该来源的视图时回退到默认视图/递归解析并计入 `zone_view_fallback` 报告（管理解析仍只使用默认视图，不因此放宽授权）。转发前移除 ECS 和 COOKIE，保留 DO 位；这不等同于本地 DNSSEC 验证。

网关在当前网络命名空间设置 IPv4 多路径四层哈希，正常停止时撤销自己的默认路由并恢复原哈希策略。`fib_multipath_hash_policy` 被外部改成其他值或写/读回失败不会让 generation 失败：Loimi 不覆盖外部值，在运行日志中按状态变化报告 `multipath_hash_policy`（进入降级状态 `conflict`/`readback_mismatch`/`write_failed`/`unavailable` 时记警告并附触发错误，`applied`/`external`/`not_applied` 的转换记信息；状态未变不逐次刷屏），并继续安装加权默认路由（外部改动后恢复原值的义务也随之中止）。`/api/v1/status` 的 `supervision.weighted` 发布 `nat_unavailable`、`ipv6_unavailable`、`multipath_hash_policy`（`not_applied`/`applied`/`external`/`conflict`/`readback_mismatch`/`write_failed`/`unavailable`）与 `multipath_hash_policy_degraded`；这些字段只在加权配置下出现。主表已有其他默认路由时，Loimi 保留外部默认并安装自有的加权默认路由；若同一度量值已被外部路由占用而无法安装，网关保持运行并报告该线路不可用。加权模式下仍可由管理面 `lan start`/`lan stop` 启停 LAN，由同一个 owner 状态机协调：停止后撤下加权路由并等待，重新启动后恢复；路由器不会在管理员停止后自行再启动 LAN。等待期间 `waiting` 门只拦会与网络 owner 竞争的写，`/api/v1/lan/start`、`/api/v1/lan/stop`、登录、管理、配置保存、代理与恢复仍可用。

`dns` 中的 `zone` 可选 `allow-transfer "10.14.0.10"`，仅允许名单中的源地址通过 TCP 请求该静态区域的 AXFR；省略时拒绝所有传送。只在受控内网使用，IP 名单不提供加密或身份签名。动态 DHCP 名称不随区域传送。

### 保留权威区序列号

启动 LAN 服务时，网关按区域名和客户端视图保存 SOA 序列号。修改记录或 TTL 后重启服务，序列号会推进。内容不变时重启会沿用原值。首次启动使用配置中的 `serial`，默认值为 1。

状态文件名为 `lan` 中 `lease-path` 的值加上 `.zones.json`。需要跨整机重启保留历史时，请使用持久化目录并将该文件纳入备份。仅运行 `config check` 不会推进序列号。

### 发布局域网服务

在权威区中，SRV 记录名相对于区域填写，值依次为优先级、权重、端口和完整目标域名。例如，客户端查询 `_sip._tcp.home.arpa` 时可发现以下服务。将片段放进已有 `dns` 块。

```kdl
zone "home.arpa" {
    record "voice" {
        type "A"
        value "10.14.0.20"
    }
    record "_sip._tcp" {
        type "SRV"
        value "10 20 5060 voice.home.arpa"
    }
}
```

## 受控签名区的 DNSSEC 验证

在 `dns` 中设置 `dnssec-trust-anchor "/etc/loimi/anchor.key"`，文件使用 BIND 公共 DNSKEY 格式。只部署公钥。更新信任锚后先运行 `loimi --config /etc/loimi/loimi.kdl config check`，确认文件能加载后重启服务。管理端和 LAN 解析器在初始化时加载公钥。默认不启用验证，网关会清除上游 AD 位。

开启后，LAN 和管理端对远程答案执行严格验证。本地区保持本地应答。未签名子区只有在父区提供经验证的 DS 否定证明、记录位于委派子树内且没有更具体的信任锚冲突时才可应答，不设置 AD。证明缺失或签名损坏时拒绝。LAN 客户端设置 CD 可以跳过检查。开启验证时不复用普通递归缓存。公网委派链、未签名委派、CNAME 链及密钥轮换仍需验证。

## 复验

在上游没有 LAN 回程路由且未预装 NAT 的隔离环境中，让无地址客户端通过 DHCP 取址，用租约中的 DNS 解析并访问非直连目标。分别核对 TCP、UDP、ICMP 的 WAN 源地址、ownct 映射和回包。禁用转换后新连接应失败，恢复后应成功。启动前、运行中和停止后，用支持 TCX 的 `bpftool link show` 对照 WAN 接口和双向程序 ID，确认停机后本次新增的链接消失、转发状态恢复。静态路由恢复单独验证。完整要求见[发布验收清单](v0.4.0-acceptance.md)。

在具备 KVM 和匹配内核的 Arch Linux 构建机上，从仓库根目录运行以下独立测试：

```sh
make product-vm-deployment-test
```

systemd 测试在无网卡虚拟机中安装并启动管理服务，通过回环地址验证认证 API，并模拟一个通过配置预检却无法启动的升级，验证手工恢复原二进制与单元后 API 重新可用。随后切换到网关单元，验证 LAN 运行、转发开启和停止后恢复，再启动管理服务。冷启动测试在两次独立 KVM 启动之间复用持久化磁盘，验证网络期望配置持久化，并在第二次启动后显式 reconcile，确认地址进入内核。单独的 DHCP 测试在来宾内部通过 veth 和网络命名空间完成真实取址。第二次冷启动后，先核对账本中的客户端、地址和到期时间，再让客户端请求租约。这里只覆盖正常关机。
