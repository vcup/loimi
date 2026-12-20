# 有线 PPPoE 单 WAN（IPv4）

在网关上安装发行版配套的 pppd、Linux PPPoE 插件和 iproute2，确认内核支持 PPP、PPPoE 且可访问 `/dev/ppp`。示例用独占的 `eth1`，由系统先置为 UP，不运行 DHCP 或静态 WAN。若运营商要求 VLAN，先建好 VLAN 接口并替换下方网卡名。预留 `ppp0` 给此会话，转发和 NAT 的出口也选 `ppp0`。切换前确保有独立管理通道，主路由表没有其他 IPv4 默认路由。

## 本机拨号配置

在 `/etc/ppp/peers/loimi-wan` 写入以下配置，换成实际账号。旧版发行包可能使用 `rp-pppoe.so`，以本机 pppd 配套插件名为准。

```text
plugin pppoe.so
nic-eth1
ifname ppp0
user "ISP_ACCOUNT"
noauth
noipdefault
defaultroute
mtu 1492
mru 1492
lcp-echo-interval 20
lcp-echo-failure 3
```

按运营商认证方式在 `/etc/ppp/chap-secrets` 或 `/etc/ppp/pap-secrets` 添加 `"ISP_ACCOUNT" * "ISP_PASSWORD"`，保留原有记录。配置和凭据文件归 root 所有，权限 0600。`noauth` 允许对端不向本机认证，本机仍使用账号向运营商认证。不要将密码放入命令行、Loimi 配置或日志。

## Loimi 托管

在 `wan` 设置 `mode "pppoe"`、`interface "ppp0"`、`peer "loimi-wan"`。不要同时启用下方外部服务。名称限 1–64 位 ASCII 字母、数字、下划线和短横线，首位为字母或数字。`/etc/ppp` 和 `peers` 必须是 root 所有、组及其他用户不可写的真实目录。配置及所有已存在的上述凭据文件必须是 root 0600 普通文件，不接受符号链接，至少有一个凭据文件。按示例一行一项，账号限字母数字及 `@._+-`，MTU/MRU 范围 576–1492；拒绝密码、额外插件、脚本、调试和文件引用。全局 PPP 选项及系统钩子仍由管理员审查。

启动前必须没有同名接口。托管模式在读取配置后追加 `nodefaultroute`，覆盖示例中的 `defaultroute`。首次拨号和重连时，`default_missing` 表示接口已取得地址，正在等待 Loimi 完成 LAN 和已启用的 NAT 配置。Loimi 复核接口索引和本地地址后才添加自有主表默认路由；主表已有外部默认路由时保留外部路由并另行添加，不以 `ip route replace` 覆盖。停止时只撤销本会话的默认路由。请勿让系统拨号钩子另外设置默认路由。Loimi 运行前台 `/usr/sbin/pppd`，使用 `persist maxfail 0 holdoff 10` 自动重连，手动重拨会先复查配置再停止原进程。停止等待最多 8 秒再强制终止，强停后检查残留路由。进程运行不等于认证或联网成功。

Loimi 托管会话会请求运营商 DNS，并用私有 `ip-up-script` 取代默认的 ip-up 回调。会话必须有与拨号进程、接口索引和本地地址匹配的记录，即使运营商没有下发 DNS。Loimi 不借助全局 `/etc/ppp/resolv.conf`，也不直接修改系统解析器。未协商到 DNS 时，请配置可达的上游。

## 外部拨号服务（省略 peer，另行配置 DNS）

将以下单元保存到 `/etc/systemd/system/loimi-pppoe.service`，按安装位置调整 pppd 路径。由 systemd 负责重拨，检查全局 PPP 选项和拨号钩子，避免其他程序同时接管默认路由。

```ini
[Unit]
Description=Loimi wired PPPoE uplink
After=network.target

[Service]
Type=simple
ExecStart=/usr/sbin/pppd call loimi-wan nodetach nopersist
Restart=always
RestartSec=10s

[Install]
WantedBy=multi-user.target
```

在目标网关执行 `systemctl daemon-reload` 和 `systemctl enable --now loimi-pppoe.service`。回退时执行 `systemctl disable --now loimi-pppoe.service`，确认会话及其默认路由已撤销后恢复原 WAN。

## 本地状态

`loimi_core::pppoe::status("ppp0")` 只读本网络命名空间的接口和主表 IPv4 默认路由。`reason=configured` 要求 PPP 点对点接口有 `UP` 和 `LOWER_UP` 标志、一个全局作用域 IPv4 地址（`address` 为本地地址，`prefix_len=32`）、该接口的有效自有默认路由，且没有其他默认路由。接口上额外 IPv4 地址和其他默认路由不阻止报告：`default_external` 表示只有外部默认，`default_shared` 表示自有与外部默认并存，`foreign_defaults` 给出外部默认条数。可用 `ip -j address show dev ppp0` 和 `ip -j -4 route show table main default` 核对。

`interface_missing`、`not_ppp`、`interface_down` 或 `no_carrier` 时检查服务、网卡和拨号日志。`address_missing` 时检查认证和 IPCP，`address_conflict` 时排查本 PPP 接口 IPv4 属性冲突。`default_missing`、`default_external` 或 `default_shared` 时核对默认路由归属；外部默认路由会被保留。重拨期间两次读取可能跨越会话，稍后复查。状态无法区分其他 PPP 传输，也不验证运营商身份或外网连通性（`reachability=null`）。
