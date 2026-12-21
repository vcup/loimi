# Loimi 配置手册 · schema 1

Loimi 只读取 KDL v2 用户配置。配置路径按 `-c/--config`、`LOIMI_CONFIG`、当前目录的 `loimi.kdl` 依次选取。命令行完整语法见 [CLI 命令参考](cli.md)。首次运行与远程部署见[试用与部署](gateway-quickstart.md)。代理规则与订阅见 [LAN 透明代理](proxy.md)。v0.7.0 的远程管理验收见 [v0.7.0 验收](v0.7.0-acceptance.md)。

**Loimi 通常无头运行，管理员在主机之外操作。** 日常管理以嵌入式 WebUI 为主，远程 CLI 使用 `--server` 与 TLS；不再要求“本机浏览器、本机终端或本机 CLI”。本文件描述部署期需要写入配置文件的字段；运行期的登录、会话、引导、维护窗口与订阅管理应通过 WebUI、管理 API 或远程 CLI 完成，而不是靠编辑配置并重启。

## 一份可远程管理的配置

把下例保存为 `/etc/loimi/loimi.kdl`。**必须换掉公开的示例令牌**，并按实际网络选择可达的 DNS 与证书名。使用自有私密目录，文件权限设为 `0600`。令牌至少 32 个非空白 ASCII 字符；可在私密环境用 `od -An -N32 -tx1 /dev/urandom | tr -d " \n"` 生成。

```kdl
schema 1

management {
    listen "0.0.0.0:8787"
    token "EXAMPLE_ONLY_REPLACE_BEFORE_USE_0000"
    allow-remote #true
    state-dir "/var/lib/loomi/management"
    public-url "https://gw.example:8787"
    tls {
        server-name "gw.example"
    }
}

dns {
    upstream "1.1.1.1:53"
    upstream "9.9.9.9:53"
}

network {
    state-path "/var/lib/loomi/network-state.toml"
}
```

若同时启用透明代理（还需 `lan` 块），在 `proxy` 块中加入可写订阅存储与必需的 `default`：

```kdl
proxy {
    default "reject"
    manage-subscriptions #true
    subscription-store "/var/lib/loomi/subscriptions.kdl"
}
```

```sh
loimi --config /etc/loimi/loimi.kdl config check
loimi --config /etc/loimi/loimi.kdl serve
```

预检成功再启动。启动后从服务日志或 `loimi admin reset-bootstrap --remote` 取得一次性 bootstrap 链接，在浏览器中打开并创建管理员账号；**首次建号不会自动登录**，完成后跳到登录页。之后从任意能访问管理地址的机器执行 `loimi --server https://gw.example:8787 --ca <证书文件> status`，或直接在浏览器使用 WebUI。

管理地址默认只允许回环。非回环监听必须同时设置 `allow-remote #true` 与 `management.tls`；远程管理始终使用 HTTPS，不提供跳过证书校验的选项。回环监听仍可明文运行，供 quickstart 与本地开发使用。预检不验证端口可绑定、DNS 可达或网关转发正常。

## 看懂配置

- 第一行 `schema 1` 选择 Loimi 配置规则，不是产品版本，也不是 KDL 语法版本。文件采用 KDL v2。
- 每行写一个节点。字符串用双引号，数值直接写，开关用 `#true`、`#false`。用 `//` 写行注释。
- 花括号表示归属。`dns` 只写一次；增加解析器就在它里面另写一行 `upstream`，不写数组，也不重复整个块。不要依赖重复单值的“最后一项生效”。`dns.upstream` 可省略：网关照常启动，需要外部解析的管理查询或 LAN 查询会在查询时返回具名失败/拒绝；只有确实使用 DNS 时再配置上游。
- `network` 的 `state-path` 指向单独的状态文件。它仍可用 `.toml` 后缀；租约账本、转发记录与 WebUI 工作副本也不是用户配置。管理端单独保存 WAN 覆盖项和网络状态，不会改写 `loomi.kdl`。
- PPPoE 由 Loimi 托管拨号：在 `wan`（或每条 `uplink` 的 `wan`）中写 `interface`、`mode "pppoe"`、`device`、`username`、`password`；没有 `peer` 字段，也无需手写 pppd 对端配置或 secrets 文件。`device` 是物理以太网接口，`interface` 是逻辑 PPP 接口，两者必须不同。`password` 只写：API/CLI 读回与 WebUI 不显示已保存值，WebUI/API 写入时留空表示保留已保存密码。详见[有线 PPPoE 托管拨号](pppoe.md)。
- `management.state-dir` 保存账号、会话、TLS 自签证书与 bootstrap 文件；`proxy.subscription-store` 保存 WebUI/远程 CLI 可写的订阅片段。二者都不应放在只读的 systemd 凭据副本目录。
- 排查文件与实际线路不符时，也要检查[多线路和本地 DNS](gateway-quickstart.md#多线路和本地-dns)。

| 想做什么 | 修改位置 | 注意事项 |
| --- | --- | --- |
| 换管理端口 | `management` → `listen` | 远程客户端要同步更新 `--server`；端口不能为 0 |
| 允许远程管理 | `management` → `allow-remote` 与 `tls` | 非回环监听缺任一项会被拒绝；不要为了排查连接问题直接对外开放明文 |
| 指定管理状态目录 | `management` → `state-dir` | 必须是绝对路径；目录 0700、文件 0600；systemd 部署放在 `/var/lib/loomi` 下 |
| 指定外部证书 | `management` → `tls { cert-file; key-file; }` | 两者必须成对；只读文件即可 |
| 设置自签证书名与客户端校验名 | `management` → `tls { server-name; }` | 同时作为自签 SAN 与客户端 SNI/校验名 |
| 让 WebUI 能写订阅 | `proxy` → `manage-subscriptions #true` 与 `subscription-store` | store 必须绝对路径且可写；主配置与 include 片段仍只读 |
| 调整默认解析器 | `dns` → `upstream` | 地址带端口，IPv6 例如 `"[2606:4700:4700::1111]:53"`；不要重复 |
| 使用单个出口 | [静态 WAN](gateway-quickstart.md#静态-wan-配置)、[DHCP](gateway-quickstart.md#dhcp-上联) 或 [PPPoE](pppoe.md) | 只选一个 `wan` 块；PPPoE 另需 `device`、`username`、`password`，且 `device` 与 `interface` 不同 |
| 为客户端分配地址 | [实验网关配置](gateway-quickstart.md#实验网关配置) | 先确认广播域中没有其他发租者；普通 `serve` 不会启动 LAN |
| 设置主备线路 | [多线路和本地 DNS](gateway-quickstart.md#多线路和本地-dns) | 用多个 `uplink` 替换顶层 `wan`；保留各线路 ID |

## 默认值与范围

[字段参考](config-schema.md)列出所有节点、类型和出现次数。每个子块独立计数。`dns/route` 至少需要一个 `upstream`。

| 设置 | 省略时 | 限制 |
| --- | --- | --- |
| `management/allow-remote` | `#false` | 非回环监听必须显式开启，且必须有 `management/tls` |
| `management/tls` | 未启用 | 块存在即启用 TLS；回环监听也可启用 |
| `management/state-dir` | 优先 `network.state-path` 绝对父目录下 `management`；否则配置父目录下 `.loomi-state`（相对 `network.state-path` 按配置目录解析） | 若设置必须为绝对路径 |
| `management/public-url` | 由请求 scheme 与 Host 推导 | 仅 `http(s)`，不得含用户凭据、query 或 fragment；用于打印 bootstrap URL |
| `network/state-path` | `loomi-state.toml` | 指向文件 |
| `proxy/subscription-store` | 未设置 | 若设置必须为绝对路径；内容仅含 `subscription` 节点；与主配置重名报错。仅在启用 `lan`/`proxy` 的配置中有效；安装器的最小起始配置不含 `proxy`，启用代理时再加入 |
| `dns/timeout-ms` | 2000 毫秒 | 1 到 60000 |
| `dns/cache-entries` | 1024 | 最大 65536 |
| `zone/ttl` | 300 秒 | 以秒为单位 |
| `zone/serial` | 1 | 修改区域后按部署策略递增 |
| `lan/enabled` | `#false` | 启用后需提供地址池、接口和租约路径 |
| `lan/tcx-order` | `last` | `first` 或 `last` |
| `wan/device` | 未设置 | 仅 `mode "pppoe"` 必填，且非 PPPoE 模式不得出现；不等于 `wan/interface`；须为已存在的以太网接口（拨号时生效） |
| `wan/username` | 未设置 | 仅 `mode "pppoe"` 必填；ASCII 字母、数字及 `@._+-`，最长 253 字节 |
| `wan/password` | 未设置 | 仅 `mode "pppoe"` 必填；非空，不含回车、换行或 NUL，最长 254 字节；只写，读回不显示 |

## TLS 与远程访问

`management.tls` 块存在即启用 TLS：

| 字段 | 作用 | 规则 |
| --- | --- | --- |
| `cert-file` / `key-file` | 使用外部证书与私钥 | 必须同时给出；路径非空；启动时读取；Loimi 不修改外部文件 |
| `server-name` | 自签证书 SAN、客户端 SNI 与证书校验名 | 主机名或 IP；非空 |
| `ca-file` | 客户端信任锚 | 可选；提供时客户端只信任该锚，否则使用内置公共根（自签场景跨主机访问需 `--ca`） |

- 未提供 `cert-file`/`key-file` 时，Loimi 在 state dir 生成自签 DER 证书与私钥（文件 0600、目录 0700），SAN 包含监听 IP（非通配/组播时）、`localhost`/`127.0.0.1`/`::1`、`server-name`、`public-url` 主机名与系统 hostname，并在到期前 30 天自动轮换（证书有效期 365 天）。
- 远程客户端（CLI）使用 `--server https://<主机>:<端口>` 与 `--ca <文件>`；SNI 与校验名取 `tls.server-name`（未设置时取 URL 主机名），`Host` 取 URL 主机与端口。客户端拒绝非回环明文 HTTP，且没有 `--insecure` 或跳过校验的选项。
- 本机 CLI 在 `--server` 缺省时从配置的 `listen` 与 `tls` 推导 scheme 与地址；同一主机可自动信任 state dir 中的自签证书（`tls-self-signed.cert.der`）。跨主机使用自签证书时必须显式提供 `--ca` 或配置 `tls.ca-file`；显式 `--ca` 会替换内置公共根集合。
- 外部证书与 `ca-file` 由部署方负责签发、续期与权限；Loimi 只读取并在启动时校验可用性。
- Loimi 不读取 `X-Forwarded-Proto`；放在反向代理后时请设置 `management.public-url` 为外部 `https://` 地址，或让后端也启用 `management.tls`，否则浏览器 `Origin` 与后端推导的 scheme 不一致会被拒绝（`origin_invalid`）。
- `config check` 不泄露令牌、私钥或订阅凭据；它校验配置结构（含 `tls` 字段成对、非空、非目录等），并在 `tls` 使用外部证书/私钥时调用 `tls::validate` 解析文件内容；缺失或损坏的外部材料以 `stage=config_tls` 失败（退出 1），不写 state dir。自签证书仍只在 `serve` 首次启动时生成/轮换，`config check` 只解析 state dir 路径。

## 订阅存储

`proxy.manage-subscriptions #true` 授权管理端新增、完整替换和删除订阅。没有 `subscription-store` 时，订阅编辑仍作用于 `--config` 指定的主配置文件；设置 `subscription-store` 后，WebUI、管理 API 与远程 CLI 的 `proxy subscription list/put/delete` 改为操作该可写片段，并与主配置及 include 片段中的订阅合并：

- store 是只含 `subscription` 节点的 KDL 片段；与主配置重名是配置错误，不静默覆盖。
- 主配置和 include 片段保持只读；systemd 的 `%d/loomi.kdl` 是只读凭据副本，不能作为订阅写入目标。
- store 保存后，运行中的代理需显式重载（WebUI 或 `loimi proxy reload`）；重载失败保留旧运行配置，磁盘变更仍保留。
- store 路径必须为绝对路径，父目录须对服务用户可写；文件权限为 `0600`。

## 管理状态目录与账号文件

`management.state-dir` 是管理面的可写状态位置（目录 0700、文件 0600、原子写并 fsync），不写 `loomi.kdl`：

| 文件 | 内容 |
| --- | --- |
| `bootstrap.json` | 首次引导 token 的 sha256 哈希与创建时间；不存明文 |
| `account.json` | 单管理员账号：PBKDF2-HMAC-SHA256（210000 次迭代、版本化记录）密码哈希、TOTP 密钥、待确认 TOTP、恢复码哈希 |
| `sessions.json` | 会话 ID 哈希、公开会话 ID、CSRF 令牌与创建/最近活动/到期时间 |
| `login-state.json` | 连续失败次数、锁定标志、退避截止与最近失败时间 |
| `auth.lock` | 账号/会话/引导状态写入的串行锁 |
| `tls-self-signed.cert.der`、`tls-self-signed.key.der`、`tls-self-signed.json` | 未提供外部证书时自动生成的自签证书、私钥与元数据（到期时间/名称）；文件 0600，到期前 30 天轮换 |

上述文件由 Loimi 通过 WebUI、管理 API 或 `loimi admin` 维护；不要手工编辑，也不要放入只读的 systemd 凭据副本目录。备份 `state-dir` 与订阅 store 即可保留管理员账号、会话、TLS 与订阅配置。

## 修改并验证配置

1. 明确配置来源与部署方式：文件在主机上、由配置管理下发，或由安装器生成。不要在两台机器上各自维护一份“同一路径”的配置。运行期的账号、会话、订阅、维护窗口与代理控制应优先通过 WebUI/远程 CLI 完成，避免为日常操作修改配置并重启。
2. 在能访问配置来源的环境修改 KDL（或通过配置管理下发），保留备份；用同一绝对路径执行 `loimi --config /etc/loimi/loimi.kdl config check`。
3. 检查通过后按部署方式重新加载或重启服务（systemd：`systemctl restart loimi` 或 `systemctl restart loimi-gateway`）。若只改了订阅 store，优先重载代理而不是重启管理服务。
4. 从管理员所在机器远程验证：`loimi --server https://gw.example:8787 --ca <证书> status`，网关另查 `lan status`、`wan status`，再从客户端实测取址、解析和访问。失败时恢复备份并重新预检。远程管理连接中断时，使用 TLS + Bearer 的 admin 恢复路径或本地逃生命令，见[引导与恢复](../ui/bootstrap.md#6-恢复)。

## 排查顺序

| 现象 | 先检查 |
| --- | --- |
| 文件无法读取 | 命令和服务是否指向同一绝对路径；服务身份是否可进入目录并读取文件 |
| 解析失败 | 首节点、引号、括号、连字符和布尔值；节点名与参数用空格分隔 |
| `config_token` | 令牌长度、空白与非 ASCII 字符；不要在日志中打印令牌 |
| 非回环监听被拒绝 | 是否同时设置 `allow-remote #true` 与 `management.tls` |
| 远程 CLI 证书错误 | `--server` 主机名是否与 `tls.server-name`/证书 SAN 匹配；`--ca` 是否指向正确信任锚；系统时间是否准确 |
| 远程 CLI 拒绝明文 | 非回环地址必须使用 `https://`；没有跳过证书校验的开关 |
| `config_dns_upstream` | 检查已配置的 `dns.upstream` 不为零端口、不重复；未配置上游本身合法，查询时才返回 `dns_upstream` |
| 预检通过但启动失败 | 检查监听冲突、目录权限和服务日志。网络配置还要核对接口及运行环境，不能用反复启动代替诊断 |
| 订阅无法保存 | 是否设置 `subscription-store` 且父目录可写；是否授权 `manage-subscriptions`；主配置是否只读 |
| PPPoE 无法拨号或预检失败 | 是否同时给出 `device`、`username`、`password` 且 `device != interface`；`device` 是否已存在且为以太网接口；是否有其他 DHCP/静态 WAN 或 PPP 程序占用该接口；全局 PPP 选项是否冲突；见[有线 PPPoE 托管拨号](pppoe.md) |
