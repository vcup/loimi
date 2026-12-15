# 六种订阅响应的字段清点

2026-12-15 实测。来源为用户提供的同一订阅的六种 HTTPS 响应，均返回 HTTP 200。为避免泄露凭据，原始地址、账号用量、到期时间、节点详情、规则内容和正文均未随报告保存。样本仅代表此次抓取。

## 复现

将含一个 `target` 参数的完整 HTTPS 链接通过可信的秘密管理器管道传给 `python3 -B harness/product/feed_inventory.py` 的标准输入，需安装 PyYAML。不要在命令行中填写链接。[清点脚本](../../harness/product/feed_inventory.py) 依次替换目标格式，禁用环境代理和重定向，每份最多 1 MiB，只输出白名单统计。脚本不访问订阅内提及的第三方规则地址或代理节点。

## 发现

- 六份响应各含 232 个 Shadowsocks AES-128-GCM 节点，均带 HTTP obfs。Shadowrocket 和 Raw 是 Base64 编码的 SIP002 列表，前者另含 `STATUS=` 行，携带上行、下行、总量（GB）与到期日期。Quantumult X 的 Base64 行包含字符串形式的 UDP 与快速打开标志。
- Quantumult X 和三种 YAML 格式有 `Subscription-Userinfo`。`upload`、`download`、`total`、`expire` 均为十进制整数字段。仅三份 YAML 带 `Profile-Update-Interval` 和 `Content-Disposition`。
- 三份 YAML 均含 14 个 select 组和 30 条 hosts。Clash Meta 有 4110 条规则和空的规则提供者映射，Stash 有 4111 条规则，OpenClash 有 28 条规则及 25 个 HTTP 规则提供者。提供者声明使用 YAML，16 个 classical 和 9 个 domain。未下载这些提供者的规则内容。
- 下表记录订阅提供的字段。产品解析、保存、应用和回程测试需要分别验收。节点数一致无法说明附带策略等价。

## 新增协议导入范围

以下依据 `7456ab6` 的[导入器与合成用例](../../crates/loimi-core/src/proxy/feeds.rs)，四类协议均未出现在这次六份真实样本中。实际传输的证据边界见[代理覆盖矩阵](../product/proxy-coverage.md)。

- VMess AEAD 支持 Clash 的 `uuid` 和 `vmess://` Base64 JSON 的 `id`。旧式额外身份数量必须为零或省略。缺省和 `auto` 选用 AES-128-GCM，可使用 TLS 和 WebSocket。
- SS2022 支持 `2022-blake3-aes-128-gcm`、`2022-blake3-aes-256-gcm`、`2022-blake3-chacha20-poly1305`。`password` 使用 Base64，解码后依次为 16、32、32 字节。禁用 HTTP obfs。
- TUIC 支持 Clash 与 `tuic://` 的 v5 UUID 和密码认证。UDP 中继模式限 `native`，ALPN 为 `h3`。
- Hysteria2 支持 Clash 的 `password` 及 `hy2://`、`hysteria2://`。可指定 `sni` 和 `udp`。不接受关闭证书校验、Salamander 混淆和端口跳跃。

## 后续合成验证

以下字段组合没有出现在这批真实样本中，不能从实测表推断其互通性。

- VMess 允许 AES-128-GCM 和 ChaCha20-Poly1305。Clash `global-padding: true` 同时开启长度遮罩和全局填充。六种组合已通过 [V2Fly 回环](../../crates/loimi-core/src/proxy/vm_interop.rs)。
- Clash `mptcp` 需要本地 `allow-mptcp #true`。指定接口与多路径不能同时启用。详见[双出口约束](../../harness/product/mptcp_bound.py)。
- 三份 YAML 均仅观察到一个 `proxy-server-nameserver`。多解析器顺序与本地授权撤销由[合成订阅测试](../../crates/loimi-core/src/proxy/subscription.rs)覆盖，不改变订阅下载和 LAN 解析器。

## 按格式统计

数字为字段出现次数。`[]` 展开序列，`*` 归并动态或未知键，`=` 单列允许公开的枚举及布尔分布，`—` 表示未观察到。响应头按字段名计数。类型为解码后的 Python 类型，SIP002 凭据已拆分，节点和组的引用计数包含重复项。

| 字段与类型 | clashmeta | openclash | quantumultx | raw | shadowrocket | stash |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `STATUS str` | — | — | — | — | 1 | — |
| `STATUS.Expires` | — | — | — | — | 1 | — |
| `STATUS.TOT` | — | — | — | — | 1 | — |
| `STATUS.↑` | — | — | — | — | 1 | — |
| `STATUS.↓` | — | — | — | — | 1 | — |
| `account.download int` | 1 | 1 | 1 | — | — | 1 |
| `account.expire int` | 1 | 1 | 1 | — | — | 1 |
| `account.total int` | 1 | 1 | 1 | — | — | 1 |
| `account.upload int` | 1 | 1 | 1 | — | — | 1 |
| `allow-lan bool` | 1 | — | — | — | — | 1 |
| `allow-lan=False` | 1 | — | — | — | — | 1 |
| `cfw-bypass list` | 1 | — | — | — | — | — |
| `cfw-bypass[] str` | 5 | — | — | — | — | — |
| `dns dict` | 1 | 1 | — | — | — | 1 |
| `dns.default-nameserver list` | 1 | 1 | — | — | — | 1 |
| `dns.default-nameserver[] str` | 3 | 3 | — | — | — | 3 |
| `dns.enable bool` | 1 | 1 | — | — | — | 1 |
| `dns.enable=True` | 1 | 1 | — | — | — | 1 |
| `dns.enhanced-mode str` | 1 | 1 | — | — | — | 1 |
| `dns.enhanced-mode=fake-ip` | 1 | 1 | — | — | — | 1 |
| `dns.fake-ip-filter list` | 1 | 1 | — | — | — | 1 |
| `dns.fake-ip-filter[] str` | 29 | 34 | — | — | — | 34 |
| `dns.fake-ip-range str` | 1 | 1 | — | — | — | 1 |
| `dns.listen str` | 1 | 1 | — | — | — | 1 |
| `dns.nameserver list` | 1 | 1 | — | — | — | 1 |
| `dns.nameserver-policy dict` | 1 | — | — | — | — | — |
| `dns.nameserver-policy.* list` | 1 | — | — | — | — | — |
| `dns.nameserver-policy.*[] str` | 3 | — | — | — | — | — |
| `dns.nameserver[] str` | 2 | 2 | — | — | — | 2 |
| `dns.proxy-server-nameserver list` | 1 | 1 | — | — | — | 1 |
| `dns.proxy-server-nameserver[] str` | 1 | 1 | — | — | — | 1 |
| `dns.use-hosts bool` | 1 | 1 | — | — | — | 1 |
| `dns.use-hosts=True` | 1 | 1 | — | — | — | 1 |
| `dns.use-system-hosts bool` | 1 | 1 | — | — | — | 1 |
| `dns.use-system-hosts=True` | 1 | 1 | — | — | — | 1 |
| `external-controller str` | — | — | — | — | — | 1 |
| `header.age` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.alt-svc` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.cache-control` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.cf-cache-status` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.cf-ray` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.connection` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.content-disposition` | 1 | 1 | — | — | — | 1 |
| `header.content-type` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.date` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.last-modified` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.nel` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.profile-update-interval` | 1 | 1 | — | — | — | 1 |
| `header.report-to` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.server` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.subscription-userinfo` | 1 | 1 | 1 | — | — | 1 |
| `header.transfer-encoding` | 1 | 1 | 1 | 1 | 1 | 1 |
| `header.vary` | 1 | 1 | 1 | 1 | 1 | 1 |
| `hosts dict` | 1 | 1 | — | — | — | 1 |
| `hosts.* str` | 30 | 30 | — | — | — | 30 |
| `keep-alive-interval int` | 1 | 1 | — | — | — | 1 |
| `log-level str` | 1 | 1 | — | — | — | 1 |
| `mixed-port int` | 1 | 1 | — | — | — | 1 |
| `mode str` | 1 | 1 | — | — | — | 1 |
| `proxies list` | 1 | 1 | — | — | — | 1 |
| `proxies[] dict` | 232 | 232 | 232 | 232 | 232 | 232 |
| `proxies[].cipher str` | 232 | 232 | — | — | — | 232 |
| `proxies[].cipher=aes-128-gcm` | 232 | 232 | — | — | — | 232 |
| `proxies[].fast-open str` | — | — | 232 | — | — | — |
| `proxies[].fast-open=true` | — | — | 232 | — | — | — |
| `proxies[].method str` | — | — | 232 | 232 | 232 | — |
| `proxies[].method=aes-128-gcm` | — | — | 232 | 232 | 232 | — |
| `proxies[].name str` | 232 | 232 | — | 232 | 232 | 232 |
| `proxies[].obfs str` | — | — | 232 | — | — | — |
| `proxies[].obfs-host str` | — | — | 232 | — | — | — |
| `proxies[].obfs=http` | — | — | 232 | — | — | — |
| `proxies[].password str` | 232 | 232 | 232 | 232 | 232 | 232 |
| `proxies[].plugin str` | 232 | 232 | — | 232 | 232 | 232 |
| `proxies[].plugin-opts dict` | 232 | 232 | — | 232 | 232 | 232 |
| `proxies[].plugin-opts.host str` | 232 | 232 | — | — | — | 232 |
| `proxies[].plugin-opts.mode str` | 232 | 232 | — | — | — | 232 |
| `proxies[].plugin-opts.mode=http` | 232 | 232 | — | — | — | 232 |
| `proxies[].plugin-opts.obfs str` | — | — | — | 232 | 232 | — |
| `proxies[].plugin-opts.obfs-host str` | — | — | — | 232 | 232 | — |
| `proxies[].plugin-opts.obfs=http` | — | — | — | 232 | 232 | — |
| `proxies[].plugin=obfs` | 232 | 232 | — | — | — | 232 |
| `proxies[].plugin=simple-obfs` | — | — | — | 232 | 232 | — |
| `proxies[].port int` | 232 | 232 | — | 232 | 232 | 232 |
| `proxies[].server str` | 232 | 232 | — | 232 | 232 | 232 |
| `proxies[].shadowsocks str` | — | — | 232 | — | — | — |
| `proxies[].tag str` | — | — | 232 | — | — | — |
| `proxies[].tfo bool` | — | 232 | — | — | — | 232 |
| `proxies[].tfo=True` | — | 232 | — | — | — | 232 |
| `proxies[].type str` | 232 | 232 | — | — | — | 232 |
| `proxies[].type=ss` | 232 | 232 | — | — | — | 232 |
| `proxies[].udp bool` | 232 | 232 | — | — | — | 232 |
| `proxies[].udp-relay str` | — | — | 232 | — | — | — |
| `proxies[].udp-relay=true` | — | — | 232 | — | — | — |
| `proxies[].udp=True` | 232 | 232 | — | — | — | 232 |
| `proxy-groups list` | 1 | 1 | — | — | — | 1 |
| `proxy-groups[] dict` | 14 | 14 | — | — | — | 14 |
| `proxy-groups[].include-all-proxies bool` | — | 3 | — | — | — | 3 |
| `proxy-groups[].include-all-proxies=True` | — | 3 | — | — | — | 3 |
| `proxy-groups[].name str` | 14 | 14 | — | — | — | 14 |
| `proxy-groups[].proxies list` | 14 | 14 | — | — | — | 14 |
| `proxy-groups[].proxies[] str` | 2345 | 3273 | — | — | — | 3273 |
| `proxy-groups[].type str` | 14 | 14 | — | — | — | 14 |
| `proxy-groups[].type=select` | 14 | 14 | — | — | — | 14 |
| `rule-providers dict` | 1 | 1 | — | — | — | — |
| `rule-providers.* dict` | — | 25 | — | — | — | — |
| `rule-providers.*.behavior str` | — | 25 | — | — | — | — |
| `rule-providers.*.behavior=classical` | — | 16 | — | — | — | — |
| `rule-providers.*.behavior=domain` | — | 9 | — | — | — | — |
| `rule-providers.*.format str` | — | 25 | — | — | — | — |
| `rule-providers.*.format=yaml` | — | 25 | — | — | — | — |
| `rule-providers.*.interval int` | — | 25 | — | — | — | — |
| `rule-providers.*.type str` | — | 25 | — | — | — | — |
| `rule-providers.*.type=http` | — | 25 | — | — | — | — |
| `rule-providers.*.url str` | — | 25 | — | — | — | — |
| `rules list` | 1 | 1 | — | — | — | 1 |
| `rules[] str` | 4110 | 28 | — | — | — | 4111 |
| `rules[]=DOMAIN` | 1070 | 1 | — | — | — | 1071 |
| `rules[]=DOMAIN-KEYWORD` | 75 | — | — | — | — | 75 |
| `rules[]=DOMAIN-SUFFIX` | 1538 | — | — | — | — | 1538 |
| `rules[]=DST-PORT` | 2 | — | — | — | — | 2 |
| `rules[]=GEOIP` | 1 | 1 | — | — | — | 1 |
| `rules[]=IP-CIDR` | 1389 | — | — | — | — | 1389 |
| `rules[]=IP-CIDR6` | 15 | — | — | — | — | 15 |
| `rules[]=MATCH` | 1 | 1 | — | — | — | 1 |
| `rules[]=PROCESS-NAME` | 19 | — | — | — | — | 19 |
| `rules[]=RULE-SET` | — | 25 | — | — | — | — |
| `unified-delay bool` | 1 | — | — | — | — | 1 |
| `unified-delay=True` | 1 | — | — | — | — | 1 |
