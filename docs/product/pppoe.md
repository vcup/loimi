# 有线 PPPoE 托管拨号

Loimi 自行启动并持有 pppd，在 `wan`（单 WAN）或每个 `uplink` 的 `wan` 中给出逻辑 PPP 接口、物理以太网接口和认证凭据。旧版 `wan.peer` 字段已删除，外部对端配置文件与 secrets 文件的配置说明一并移除。托管会话始终拥有 pppd 并负责重拨，不提供外部 pppd 或独立 systemd 拨号服务。

## 前提

- 安装发行版配套的 `/usr/sbin/pppd` 和系统 PPPoE 插件。Loimi 以 `plugin pppoe.so` 加载插件，请确认本机 pppd 能按该名称找到插件。确认内核支持 PPP、PPPoE 且可访问 `/dev/ppp`。
- Loimi 以 root 运行。pppd 需要创建 PPP 接口、配置地址与路由等特权操作；随附的 [loimi-gateway.service](../../packaging/loimi-gateway.service) 以 root 运行，若自行收紧 capability，需确认 pppd 与内核 PPP 操作仍被允许。
- 准备独占的物理以太网接口（示例 `eth1`），由系统置为 UP，不运行 DHCP 或静态 WAN。若运营商要求 VLAN，先建好 VLAN 接口（如 `eth1.100`），把 `device` 指向该 VLAN 接口，`interface` 仍为逻辑 PPP 名称。
- `device` 必须是已存在、类型为 Ethernet 或 PPP 的接口（PPPoE 插件按该物理接口名绑定），且不能与 `interface` 相同；`interface` 在启动前不能已存在。示例预留 `ppp0` 给此会话，转发和 NAT 的出口也使用 `ppp0`。配额计数接口 `quota.interface` 必须显式指向物理 `device`，不要指向会话期才存在的 `ppp0`。
- 切换前确保有独立管理通道。`loimi config check` 只校验配置字段与格式，不检查 pppd、插件、内核模块或 `device` 当前是否存在；启动拨号前 Loimi 会检查 `device`，见下文。

## 配置

在 `wan` 中同时给出 `interface`、`mode`、`device`、`username`、`password`：

```kdl
wan {
    interface "ppp0"
    mode "pppoe"
    device "eth1"
    username "ISP_ACCOUNT"
    password "ISP_PASSWORD"
}
```

多线路时，每条 `uplink` 的 `wan` 各自携带 `device`、`username`、`password`，`interface` 与 `device` 在线路间唯一：

```kdl
uplink "primary" {
    priority 10
    wan {
        mode "pppoe"
        interface "ppp0"
        device "eth1"
        username "ISP_ACCOUNT"
        password "ISP_PASSWORD"
    }
}

uplink "backup" {
    priority 20
    wan {
        mode "pppoe"
        interface "ppp1"
        device "eth2"
        username "ISP_ACCOUNT_2"
        password "ISP_PASSWORD_2"
    }
}
```

规则：

- `interface` 是逻辑 PPP 接口；`device` 是物理以太网接口；两者不能相同。`device` 必须是已存在、类型为 Ethernet 或 PPP 的接口，否则 pppd/PPPoE 插件无法建立会话。
- `mode "pppoe"` 下 `device`、`username`、`password` 三项均必填；出现在静态或 DHCP 模式会被 `loimi config check` 拒绝。`device` 与 `interface` 必须不同。`loimi config check` 不验证 `device` 当前是否存在或是否以太网接口；Loimi 在每次启动 pppd 前通过 `SIOCGIFHWADDR` 读取接口类型：不存在（内核报告无此设备）报 `pppoe_device_missing`，类型既非 Ethernet 也非 PPP（例如 `lo`、`tun*`）报 `pppoe_device_type`，暂时无法检查（如权限或资源不足）报 `pppoe_device_unavailable`。失败时不启动 pppd、不创建接口，记录 `last_error`，下次启动或重拨可重试。类型检查接受 Ethernet（`1`）与 PPP（`512`）：PPPoE 插件实际需要可承载 PPPoE 的以太网设备，`dummy` 等报告为 Ethernet 的接口能通过这项检查，仍可能在插件阶段失败；PPP 类型设备也通过检查，但通常不属于 PPPoE 部署。
- `username` 非空，限 ASCII 字母、数字及 `@._+-`，最长 253 字节；`password` 非空，不含回车、换行或 NUL，最长 254 字节（两者按 pppd `+ua` 的读取缓冲区限制）。
- 校验错误不回显账号或密码。
- 含密码的源配置（如 `/etc/loimi/loimi.kdl`）应为 root 所有、`0600`；`proxy` 的 include 片段被读取时要求归当前用户所有且组与其他用户不可写。WebUI/API 写出的私有 WAN 覆盖文件只允许所有者读写。不要把密码放入脚本、命令行参数或日志。
- 密码只写：API/CLI 读回与 WebUI 不显示已保存的密码。WebUI/API 写入时密码留空表示保留已保存值，填写则替换；在单线与多线之间切换时，空白密码按相同 `device` 与 `username` 匹配已保存的 PPPoE 线路。

## 运行时行为

仅启动管理服务（普通 `loimi serve`）不会拨号；在 `serve --start-lan` 接管网络时，Loimi 启动并持有 pppd 子进程。

- Loimi 执行 `/usr/sbin/pppd`，参数依次为 `nocrtscts nolock local logfd 2 plugin pppoe.so nic-<device> ifname <interface> nodetach persist maxfail 0 holdoff 10 noipdefault nodefaultroute usepeerdns hide-password noresolvconf noauth noproxyarp mtu 1492 mru 1492 lcp-echo-interval 20 lcp-echo-failure 3`，随后按配置追加 `+ipv6` 或 `noipv6`（IPv6 时另有 `nodefaultroute6`），再追加 `+ua <私有目录>/credentials` 与钩子选项（`ip-up-script`、`ipparam` 等）。`nocrtscts nolock local` 是 tty 选项，必须放在 `nic-<device>` 之前：pppd 2.5.5 读到 `nic-<device>` 后会切换到 PPPoE 插件的选项表，之后再给 tty 选项会以 `unrecognized option` 退出；`logfd 2` 同属 tty 选项，一并放在前面，把 pppd 日志从丢弃的 stdout 改到 stderr，由 Loimi 的有界管道读取。`noauth` 允许对端不向本机认证，本机仍使用配置的账号向运营商认证。
- 每次会话创建私有目录 `/run/loimi-ppp-<uuid>`（`0700`），其中凭据文件 `credentials` 权限 `0600`：第一行为用户名、第二行为密码。pppd 通过 `+ua` 读取该文件：读取前降到真实 uid，要求文件是属主为 root 或有效 uid 的普通文件、组与其他用户不可写、root 可读；pppd 默认启用 `strict-secrets-files`，组或其他用户可访问会被拒绝。保持目录 `0700`，不要放宽权限。会话结束时删除该目录及其中的凭据；进程被强杀时 `/run` 下可能残留旧目录，Loimi 每次会话使用新的 uuid 目录，不复用残留凭据。
- 密码不出现在 pppd 命令行或环境变量中，也不出现在 Loimi 的 API/CLI 读回、WebUI 或日志中；pppd 以 `hide-password` 运行，Loimi 另做自己的脱敏。pppd 的 stdout 丢弃；stderr 由独立读线程持续读到 EOF，只在内存保留最近 4KB 且从行边界开始，避免 pppd 写满管道阻塞，也避免把半行残片当诊断输出。进程退出时把 stderr 中至多 3 条诊断行（pppd 报错行，跳过版本与 usage 噪音；无诊断行时取末尾行）拼成最多 512 字符的摘要，先脱敏密码与用户名（替换为 `[***]`，包括被控制序列拆开的形式），再附加到错误消息。用户名一并脱敏，所以很短的账号名可能让摘要中多处出现 `[***]`；密码优先匹配，不会因用户名是密码的子串而残留。摘要不保证包含 pppd 原始输出的全部内容，只用于定位；完整诊断仍应查看日志或手工运行 pppd。
- Loimi 把 pppd 的 `ip-up-script`（IPv6 时另有 `ipv6-up-script`）指向自己的二进制并传入 `ipparam`；`ip-down-script`、`ip-pre-up-script`、`auth-up-script`、`auth-down-script`、`net-*-script`、`ipv6-down-script` 等其余钩子指向私有目录内不存在的文件，避免继承的系统脚本被执行。Loimi 不写 `/etc/ppp/resolv.conf`，也不直接修改系统解析器；运营商 DNS 由私有钩子记录后交给 Loimi 的解析器。系统选项文件若覆盖这些脚本路径，仍会生效，见下节。
- Loimi 以 `persist maxfail 0 holdoff 10` 让 pppd 自动重连，并持有该子进程。停止时先撤销自有默认路由，等待 pppd 退出最多 8 秒后强制终止并检查残留路由。进程收到 SIGINT/SIGTERM 时该 8 秒停止界仍在内：正常收尾快速清理退出 0；若托管 PPP 或 data-plane driver 未在进程收尾的约 12 秒宽限内完成（覆盖这 8 秒停止界），进程仍在界内退出但退出码为 1，stderr 给出 `stage=serve`、`kind=stop_incomplete` 的失败信封并记录 WARN 日志。`last_error` 不会因此清除（停止会话不清除，见下文）。进程存在不等于认证或联网成功。`persist` 下认证失败、协商失败等不会让 pppd 退出：这时的结果由接口观测（`address_missing`、`no_carrier` 等）和日志体现，不会进入 `last_error`；Loimi 能捕获的退出是早期失败（选项、内核 PPP、权限、启动错误）以及被信号终止。

### DNS 与路由

- Loimi 以 `usepeerdns` 请求运营商 DNS，并由私有 `ip-up` 钩子记录每个会话的 IPv4 地址与 DNS。会话记录必须与拨号进程、接口索引和本地地址匹配，即使运营商没有下发 DNS。未协商到 DNS 时，请配置可达的上游（`dns.upstream`、`lan.dns-upstream` 或 `uplink.dns-upstream`）；LAN 与多线路的解析器优先级见[多线路和本地 DNS](gateway-quickstart.md#多线路和本地-dns)。
- Loimi 复核接口索引与本地地址后才添加自有主表默认路由。自有身份为：`dev <interface>`、`proto static`、`prefsrc <本地地址>`、无 gateway、metric 0。主表已有外部默认路由时，Loimi 保留外部路由并另行添加，不用 `ip route replace` 覆盖；停止时只撤销自有路由。
- 首次拨号和重连时，`default_missing` 表示接口已取得地址，正在等待 Loimi 完成 LAN 和已启用的 NAT 配置并发布自有路由。外部默认存在时状态报 `default_external` 或 `default_shared`，`foreign_defaults` 给出外部默认条数；不要依赖 Loimi 删除其他程序的默认路由。

### IPv6 与 IPv6CP

`wan` 中 `ipv6 #true` 时，Loimi 以 `+ipv6`、`nodefaultroute6` 启动 pppd，与 IPCP 同时协商 IPv6CP；`ipv6-up` 钩子记录链路本地地址对。Loimi 校验记录与当前接口索引、链路本地地址一致后，才在 PPP 接口上运行 IPv6 服务（RA 与 DHCPv6 前缀委派）并把前缀用于 LAN。接口为 PPP 且已 UP、有载波时，状态里的 `ipv6` 子对象给出 IPv6CP 结果：未协商到地址对时为 `link_local_missing_or_ambiguous` 或 `peer_missing_or_ambiguous`。运营商 DNS 来自 IPv4 IPCP；Loimi 的解析器上游仍按 `dns.upstream`、`lan.dns-upstream`、`uplink.dns-upstream` 配置与优先级选择。多线路下各线路的 IPv6 与 PD 由加权多 WAN 逻辑协调，见[多线路和本地 DNS](gateway-quickstart.md#多线路和本地-dns)。

## pppd 系统选项的边界

Loimi 不创建、也不依赖 `/etc/ppp/options`、`~/.ppprc`（Loimi 以 root 运行时为 root 的家目录）或经 pppoe 插件读取的 `/etc/ppp/options.<物理设备>`；这些文件不存在时 Loimi 仍可工作。但 pppd 仍会读取它们，Loimi 不能让 pppd 忽略系统选项。其中没有优先级标记的选项可能覆盖 Loimi 在命令行给出的脚本选项（例如 `ip-up-script`、`ipv6-up-script`、`nodefaultroute`、`usepeerdns`）或其他行为。管理员应审查全局 PPP 选项，移除或改写与 Loimi 冲突的默认路由、钩子脚本、插件、`user`/`password`、`file`/`call` 引用及调试选项。Loimi 使用需要特权的 pppd 选项，因此必须以 root 运行。

托管模式不读取 `/etc/ppp/peers`（也没有 peer 文件或 `call`/`file` 配置入口），不接管、不观测也不记录外部启动 pppd 的失败；`last_error` 与 Loimi 拉起的子进程一一对应。需要外部 pppd 时请使用独立的观察/路由配置，不要期望 Loimi 认领该会话或为其提供 `last_error`。

## 管理员核对

- 全局 PPP 选项：确认上述系统文件没有冲突选项，尤其是默认路由、钩子脚本、插件与凭据来源。
- 物理接口：`device` 为独占以太网接口，已 UP，不运行 DHCP 或静态 WAN，也没有其他拨号程序同时使用它。
- 其他默认路由：主路由表最好没有其他 IPv4 默认路由。存在外部默认时 Loimi 会保留并另行添加自有路由，请用 `ip -4 route show table main default` 核对实际出口，不要假设 Loimi 会接管或删除外部路由。
- 接口命名：`interface` 不与现有接口重名，`device` 与 `interface` 不同；`lan.wan-interface` 如显式配置，应填写逻辑 PPP 接口；`quota.interface` 填写物理 `device`。
- VLAN：VLAN 接口需预先创建，`device` 指向该 VLAN 接口，`interface` 仍是逻辑 PPP 接口。
- 切换前：先用 `loimi --config /etc/loimi/loimi.kdl config check` 预检，再在维护窗口启动并核对；保留独立管理通道。

## 本地状态

`loimi_core::pppoe::status("ppp0")` 只读本网络命名空间的接口和主表 IPv4 默认路由；`loimi wan inspect` 离线时使用同一观测，`loimi wan status` 核对运行期选择。`reason=configured` 要求 PPP 点对点接口有 `UP` 和 `LOWER_UP` 标志、一个全局作用域 IPv4 地址（`address` 为本地地址，`prefix_len=32`）、该接口的有效自有默认路由，且没有其他默认路由。接口上额外 IPv4 地址和其他默认路由不阻止报告：`default_external` 表示只有外部默认，`default_shared` 表示自有与外部默认并存，`foreign_defaults` 给出外部默认条数；`main_default_matches` 只表示自有默认路由是否存在，不表示内核一定选中它。可用 `ip -j address show dev ppp0` 和 `ip -j -4 route show table main default` 核对。

`status`（以及 `wan status` 的单 WAN `observation` 与多 WAN `uplink_status[]`）还带 `last_error`：Loimi 在进程内按 `interface` 记录本进程最近一次托管拨号失败，成功启动或 `check()` 观察到 pppd 仍存活时清除；停止会话不清除，便于停机后仍能看到上次失败。`last_error` 无记录时为 `null`，否则为对象：`kind`（如 `pppoe_device_missing`、`pppoe_auth_failed`、`pppoe_options_rejected`、`pppoe_kernel_unavailable`、`pppoe_privilege_required`、`pppoe_negotiation_failed`、`pppoe_exited`、`pppoe_signaled`）、`message`（已脱敏的错误文本，含 stderr 摘要）、`exit_code`（pppd 退出码，未退出时为 `null`）、`signal`（被信号终止时的信号编号，否则 `null`）、`stderr`（脱敏摘要，无输出时为 `null`）与 `captured_at`（RFC 3339，网关时钟）。该记录不持久化、不跨进程共享：`loimi wan inspect` 是独立离线进程，读不到 daemon 的记录，所以其 `last_error` 为 `null`；`loimi wan status` 与 HTTP 状态接口由运行中的服务进程返回，能看到记录。`last_error` 只描述 Loimi 托管的 pppd 进程，不包含外部 pppd、不证明链路健康、不覆盖 `persist` 下的认证或协商失败，也不含用户名或密码；记录条数上限为 64 个接口名，超出时淘汰最早记录。进程级 SIGTERM 收尾超时（未确认清理）不会把 `last_error` 作为清理结果；它只在失败信封（`stage=serve`/`kind=stop_incomplete`）与 WARN 日志中具名，`last_error` 仍是最近一次托管拨号失败。

`interface_missing`、`not_ppp`、`interface_down` 或 `no_carrier` 时检查服务、物理接口 `device`、网线和拨号日志。`address_missing` 时检查认证和 IPCP；`address_conflict` 时排查本 PPP 接口 IPv4 属性冲突。`default_missing`、`default_external` 或 `default_shared` 时核对默认路由归属；外部默认路由会被保留。重拨期间两次读取可能跨越会话，稍后复查。状态无法区分其他 PPP 传输，也不验证运营商身份或外网连通性（`reachability=null`）。`ipv6` 子对象在 `negotiated` 时带 `local`/`peer` 链路本地地址。

`last_error` 的 `kind` 来自 pppd 退出码：`19` 为本机认证失败（`pppoe_auth_failed`），`2` 为选项被拒（`pppoe_options_rejected`），`4` 为内核 PPP 不可用（`pppoe_kernel_unavailable`），`3` 为缺少特权（`pppoe_privilege_required`），`5` 为收到终止信号（`pppoe_terminated`），`10` 为协商失败（`pppoe_negotiation_failed`），`1` 为立即致命错误（`pppoe_fatal`），其他退出码为 `pppoe_exited`；被信号直接终止为 `pppoe_signaled`。启动前与检查失败另有 `pppoe_device_missing`、`pppoe_device_type`、`pppoe_device_unavailable`、`pppoe_device_conflict`、`pppoe_interface_exists`、`pppoe_interface_invalid`、`pppoe_credentials_invalid`、`pppoe_state_failed`、`pppoe_spawn_failed`、`pppoe_check_failed`、`pppoe_observe_failed` 等具名 `kind`。这些 `kind` 会原样出现在 JSON 错误信封与 `last_error` 中；CLI 的错误分类目前可能把它们归为通用请求失败，请以 `stage=pppoe`、`kind` 与 `message` 为准。
