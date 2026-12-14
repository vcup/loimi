# LAN 透明代理

在已经能工作的[网关](gateway-quickstart.md)配置顶层添加下面的 `proxy` 块。用真实节点和订阅地址替换示例值。配置文件权限设为 `0600`，保密保存订阅链接和节点凭据。

```kdl
proxy {
    node "edge" { protocol "socks5"; host "192.0.2.2"; port 1080; }
    node "web" { protocol "http"; host "192.0.2.3"; port 3128; }
    group "pool" { strategy "fallback"; member "web"; member "edge"; }
    subscription "remote" { url "https://example.com/nodes"; interval-secs 600; }
    rule { destination "10.10.0.0/16"; action "direct"; }
    rule { network "tcp"; domain-suffix "example.org"; action "group:remote"; }
    rule { network "tcp"; port "80-443"; action "group:pool"; }
    rule { network "udp"; action "node:edge"; }
    default "reject"
}
```

用 `loimi serve --start-lan` 随网关启动。需要 Linux TCX、透明套接字、双栈策略路由和 iproute2。路由清理子进程依赖 `/bin/sh`。IPv4 与 IPv6 均使用策略优先级 100、路由表 19536 和标记 `0x4c50`。发现已有同优先级规则或表占用会拒绝启动。每 250 毫秒同步本机地址，变更到生效之间有短暂延迟。主进程退出时由子进程清理路由，同时强杀两者可能留下路由。只启动管理服务不会接管流量。删除整个代理块并重启可停用。

## 选择出口

按书写顺序取第一条匹配的规则，单条规则的条件要同时满足。`source` 与 `destination` 接受 IP 或 CIDR。`port` 是目标端口或闭区间，上例包含 80 和 443 之间的全部端口。`direct` 由网关连接目的端。`reject` 终止转发。节点失败不会隐式切换为直连。

TCP 可从 HTTP Host 或 TLS ClientHello SNI 获取域名。`domain` 匹配完整名称，`domain-suffix` 匹配域及其子域。UDP、加密的真实域名和无法识别的握手会跳过域名条件。域名由客户端提供，不宜作为访问授权依据。

HTTP CONNECT 仅用于 TCP。SOCKS5 支持 TCP 和 UDP，UDP 需要上游支持 UDP ASSOCIATE。认证时在节点内同时指定 `username` 和 `password`。两种代理握手均不提供传输加密，应使用可信网络。`fallback` 按顺序选择成员，`round-robin` 轮换起点，失败节点按传输协议暂时降级。

节点和订阅可用 `interface` 绑定 Linux 出口网卡。使用域名时同时指定 `resolver`，填写 DNS 服务器 IP 和端口。绑定失败会报错，节点组仍可尝试下一个成员。省略绑定时按系统路由选路。订阅内的节点继承本地订阅设置。

```kdl
subscription "remote" {
    url "https://example.com/nodes"
    interval-secs 600
    interface "wan1"
    resolver "192.0.2.53:53"
}
```

节点组按目标 IPv4、IPv6 分别记录 TCP、UDP 53 和其他 UDP 的健康与轮询位置。TCP 发出数据后 20 秒没有首个响应会降低后续选路优先级，原连接继续等待，迟到响应可以恢复健康。已经发送的业务数据不会自动重放。UDP 53 会话在首包等待 20 秒后降级并关闭。普通 UDP 允许单向传输。

## 订阅和诊断

每次刷新整体替换同名组。推荐使用 HTTPS。Loimi 根据响应内容识别原生 JSON 数组、SIP008 v1 的 `servers`、Clash 系列 YAML 的 `proxies`、SIP002 节点列表和 Quantumult X 节点行，支持外层 Base64 以及 Shadowrocket 的首行 `STATUS=`。只导入节点，保留本地规则和组策略。

外部格式目前支持 Shadowsocks AES-128-GCM，可带 HTTP obfs。手动设置时使用 `protocol "shadowsocks"`、`password` 和可选的 `obfs-host`。HTTP obfs 仅作用于 TCP。订阅更新成功表示节点信息通过校验，实际连通性需另行验证。

原生 JSON 示例

```json
[{"name":"remote-a","protocol":"socks5","host":"192.0.2.4","port":1080}]
```

绑定网卡时，下载前的域名解析另限 2 秒。单次 HTTP 请求最多 15 秒、1 MiB、1024 个节点，不跟随重定向。空数组、重复名称和非法节点会使整次刷新失败。首次成功前组内无可用节点。后续失败时保留内存中的上次结果，重启后重新获取。

用 `loimi proxy-status --config loimi.kdl` 或带管理令牌的 `GET /api/v1/proxy/status` 查看运行状态、节点数、TCP 和 UDP 会话数。订阅状态 `pending` 表示等待首次结果，`ready` 表示已更新，`failed` 表示尚无有效数据，`stale` 表示沿用上次结果。
