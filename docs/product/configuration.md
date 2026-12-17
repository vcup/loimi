# Loimi 配置手册 · schema 1

Loimi 只读取 KDL v2 用户配置。配置路径按 `-c/--config`、`LOIMI_CONFIG`、当前目录的 `loimi.kdl` 依次选取。命令行完整语法见[CLI 命令参考](cli.md)。首次运行见[试用与部署](gateway-quickstart.md)。代理规则与订阅见[LAN 透明代理](proxy.md)。

## 一份只运行管理服务的配置

把下例保存为 `loimi.kdl`。**必须换掉公开的示例令牌**，并按本地网络选择可达的 DNS。使用自有私密目录，文件权限设为 `0600`。令牌至少 32 个非空白 ASCII 字符；可在私密终端用 `od -An -N32 -tx1 /dev/urandom | tr -d " \n"` 生成。

```kdl
schema 1

management {
    listen "127.0.0.1:8787"
    token "EXAMPLE_ONLY_REPLACE_BEFORE_USE_0000"
}

dns {
    upstream "1.1.1.1:53"
    upstream "9.9.9.9:53"
}

network {
    state-path "/var/lib/loimi/network-state.toml"
}
```

```sh
loimi --config ./loimi.kdl config check
loimi --config ./loimi.kdl serve
```

预检成功再启动。另开终端运行 `loimi --config ./loimi.kdl status`，在本机浏览器打开 `http://127.0.0.1:8787/`。管理地址默认只允许回环；不要为了排查连接问题直接对外开放。预检不验证端口可绑定、DNS 可达或网关转发正常。

## 看懂配置

- 第一行 `schema 1` 选择 Loimi 配置规则，不是产品版本，也不是 KDL 语法版本。文件采用 KDL v2。
- 每行写一个节点。字符串用双引号，数值直接写，开关用 `#true`、`#false`。用 `//` 写行注释。
- 花括号表示归属。`dns` 只写一次；增加解析器就在它里面另写一行 `upstream`，不写数组，也不重复整个块。不要依赖重复单值的“最后一项生效”。
- `network` 的 `state-path` 指向单独的状态文件。它仍可用 `.toml` 后缀；租约账本、转发记录与 WebUI 工作副本也不是用户配置。管理端单独保存 WAN 覆盖项和网络状态，不会改写 `loimi.kdl`。排查文件与实际线路不符时，也要检查[多线路工作副本](gateway-quickstart.md#多线路和本地-dns)。

| 想做什么 | 修改位置 | 注意事项 |
| --- | --- | --- |
| 换管理端口 | `management` → `listen` | 同时更新浏览器地址；端口不能为 0 |
| 调整默认解析器 | `dns` → `upstream` | 地址带端口，IPv6 例如 `"[2606:4700:4700::1111]:53"`；不要重复 |
| 使用单个出口 | [静态 WAN](gateway-quickstart.md#静态-wan-配置) 或 [DHCP](gateway-quickstart.md#dhcp-上联) | 只选一个 `wan` 块 |
| 为客户端分配地址 | [实验网关配置](gateway-quickstart.md#实验网关配置) | 先确认广播域中没有其他发租者；普通 `serve` 不会启动 LAN |
| 设置主备线路 | [多线路和本地 DNS](gateway-quickstart.md#多线路和本地-dns) | 用多个 `uplink` 替换顶层 `wan`；保留各线路 ID |

## 默认值与范围

[字段参考](config-schema.md)列出所有节点、类型和出现次数。每个子块独立计数。`dns/route` 至少需要一个 `upstream`。

| 设置 | 省略时 | 限制 |
| --- | --- | --- |
| `management/allow-remote` | `#false` | 非回环监听必须显式开启 |
| `network/state-path` | `loimi-state.toml` | 指向文件 |
| `dns/timeout-ms` | 2000 毫秒 | 1 到 60000 |
| `dns/cache-entries` | 1024 | 最大 65536 |
| `zone/ttl` | 300 秒 | 以秒为单位 |
| `zone/serial` | 1 | 修改区域后按部署策略递增 |
| `lan/enabled` | `#false` | 启用后需提供地址池、接口和租约路径 |
| `lan/tcx-order` | `last` | `first` 或 `last` |

## 修改并验证配置

1. 保留独立控制台，备份当前 KDL 和私有状态。修改前确认服务实际使用的配置路径，避免在另一个目录中生成新配置。
2. 运行 `loimi --config /etc/loimi/loimi.kdl config check`，按实际路径替换参数。检查通过后，正常停止并重新启动对应服务。
3. 用同一路径运行 `status`，网关另查 `lan status`、`wan status`，再从客户端实测取址、解析和访问。失败时正常停止服务、恢复备份并重新预检。

## 排查顺序

| 现象 | 先检查 |
| --- | --- |
| 文件无法读取 | 命令和服务是否指向同一绝对路径；服务身份是否可进入目录并读取文件 |
| 解析失败 | 首节点、引号、括号、连字符和布尔值；节点名与参数用空格分隔 |
| `config_token` | 令牌长度、空白与非 ASCII 字符；不要在日志中打印令牌 |
| `config_dns_upstream` | 仅运行管理服务时先用一个带非零端口的单播地址；检查重复项 |
| 预检通过但启动失败 | 检查监听冲突、目录权限和服务日志。网络配置还要核对接口及运行环境，不能用反复启动代替诊断 |
