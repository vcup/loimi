# Loimi KDL · schema 1 字段参考

由 `cargo run --quiet -p loimi-core --example config_reference` 生成，不手工编辑。见[配置手册](configuration.md)。

路径表示直接父节点与子节点。`root` 指文档顶层。次数按每个父节点单独计算；跨字段约束以 `loimi config check` 为准。

| 父节点 / 子节点 | 参数或结构 | 次数 |
| --- | --- | --- |
| `root/schema` | U32 | 1 |
| `root/management` | 子节点块 | 1 |
| `root/dns` | 子节点块 | 0..1 |
| `root/network` | 子节点块 | 0..1 |
| `root/lan` | 子节点块 | 0..1 |
| `root/wan` | 子节点块 | 0..1 |
| `root/uplink` | 线路 ID + 子节点块 | 0..n |
| `root/proxy` | 子节点块 | 0..1 |
| `proxy/fake-ip-range` | 字符串 | 0..1 |
| `proxy/fake-ip-filter` | 字符串 | 0..n |
| `proxy/fake-ip-filter-mode` | 字符串 | 0..1 |
| `proxy/deny-target` | 字符串 | 0..n |
| `proxy/deny-endpoint` | 字符串 | 0..n |
| `proxy/geoip` | 字符串 | 0..1 |
| `proxy/geosite` | 字符串 | 0..1 |
| `proxy/probe-http` | IP:端口 | 0..n |
| `proxy/manage-subscriptions` | `#true` / `#false` | 0..1 |
| `proxy/subscription-store` | 字符串 | 0..1 |
| `proxy/probe-dns` | IP:端口 | 0..n |
| `proxy/borrow-dns-health` | `#true` / `#false` | 0..1 |
| `proxy/strict-affinity-secs` | U64 | 0..1 |
| `node/udp` | `#true` / `#false` | 0..1 |
| `node/mptcp` | `#true` / `#false` | 0..1 |
| `subscription/allow-mptcp` | `#true` / `#false` | 0..1 |
| `node/tfo` | `#true` / `#false` | 0..1 |
| `proxy/chain` | 名称 + 子节点块 | 0..n |
| `chain/hop` | 字符串 | 1..n |
| `proxy/node` | 名称 + 子节点块 | 0..n |
| `node/protocol` | 字符串 | 1 |
| `node/vmess-masking` | `#true` / `#false` | 0..1 |
| `node/vmess-padding` | `#true` / `#false` | 0..1 |
| `node/alpn` | 字符串 | 0..n |
| `node/sni` | 字符串 | 0..1 |
| `node/cipher` | 字符串 | 0..1 |
| `node/tls` | `#true` / `#false` | 0..1 |
| `node/http-upgrade` | `#true` / `#false` | 0..1 |
| `node/grpc-service` | 字符串 | 0..1 |
| `node/ws-host` | 字符串 | 0..1 |
| `node/ws-path` | 字符串 | 0..1 |
| `node/host` | 字符串 | 1 |
| `node/port` | U16 | 1 |
| `node/username` | 敏感字符串 | 0..1 |
| `node/password` | 敏感字符串 | 0..1 |
| `node/obfs-host` | 字符串 | 0..1 |
| `node/interface` | 字符串 | 0..1 |
| `node/resolver` | IP:端口 | 0..1 |
| `proxy/subscription` | 名称 + 子节点块 | 0..n |
| `subscription/url` | 敏感字符串 | 1 |
| `subscription/policy` | 字符串 | 0..1 |
| `subscription/node-resolver` | 字符串 | 0..n |
| `subscription/node-provider-url` | 字符串 | 0..n |
| `subscription/enforce-account` | `#true` / `#false` | 0..1 |
| `subscription/use-update-interval` | `#true` / `#false` | 0..1 |
| `subscription/import-dns` | `#true` / `#false` | 0..1 |
| `subscription/provider-url` | 敏感字符串 | 0..n |
| `subscription/allow-direct` | `#true` / `#false` | 0..1 |
| `subscription/interface` | 字符串 | 0..1 |
| `subscription/resolver` | IP:端口 | 0..1 |
| `subscription/interval-secs` | U64 | 1 |
| `proxy/group` | 名称 + 子节点块 | 0..n |
| `group/strategy` | 字符串 | 1 |
| `group/member` | 字符串 | 1..n |
| `proxy/rule` | 子节点块 | 0..n |
| `rule/source` | 字符串 | 0..1 |
| `rule/destination` | 字符串 | 0..1 |
| `rule/network` | 字符串 | 0..1 |
| `rule/dscp` | U8 | 0..1 |
| `rule/source-port` | 字符串 | 0..1 |
| `rule/exclude-source-port` | 字符串 | 0..n |
| `rule/port` | 字符串 | 0..1 |
| `rule/exclude-port` | 字符串 | 0..n |
| `rule/exclude-source` | 字符串 | 0..n |
| `rule/exclude-destination` | 字符串 | 0..n |
| `rule/domain` | 字符串 | 0..1 |
| `rule/domain-suffix` | 字符串 | 0..1 |
| `rule/action` | 字符串 | 1 |
| `proxy/tcx-order` | `first` / `last` | 0..1 |
| `proxy/default` | 字符串 | 1 |
| `management/listen` | IP:端口 | 1 |
| `management/token` | 敏感字符串 | 1 |
| `management/allow-remote` | `#true` / `#false` | 0..1 |
| `management/state-dir` | 字符串 | 0..1 |
| `management/public-url` | 字符串 | 0..1 |
| `management/tls` | 子节点块 | 0..1 |
| `management/tls/cert-file` | 字符串 | 0..1 |
| `management/tls/key-file` | 字符串 | 0..1 |
| `management/tls/server-name` | 字符串 | 0..1 |
| `management/tls/ca-file` | 字符串 | 0..1 |
| `network/state-path` | 字符串 | 0..1 |
| `dns/upstream` | IP:端口 | 0..n |
| `dns/tls` | 子节点块 | 0..n |
| `tls/address` | IP:端口 | 1 |
| `tls/server-name` | 字符串 | 1 |
| `tls/ca-file` | 字符串 | 0..1 |
| `dns/timeout-ms` | U64 | 0..1 |
| `dns/cache-entries` | U64 | 0..1 |
| `dns/max-reply-ttl` | U32 | 0..1 |
| `dns/fixed-ttl` | 子节点块 | 0..n |
| `fixed-ttl/domain-suffix` | 字符串 | 1 |
| `fixed-ttl/seconds` | U32 | 1 |
| `dns/stale-if-timeout` | U32 | 0..1 |
| `dns/dnssec-trust-anchor` | 字符串 | 0..1 |
| `dns/lease-domain` | 字符串 | 0..1 |
| `dns/route` | 域名 + 子节点块 | 0..n |
| `dns/response` | 子节点块 | 0..n |
| `response/domain-suffix` | 字符串 | 0..1 |
| `response/cidr` | 字符串 | 1 |
| `response/action` | 字符串 | 1 |
| `dns/zone` | 名称 + 子节点块 | 0..n |
| `route/upstream` | IP:端口 | 1..n |
| `zone/client` | 字符串 | 0..n |
| `zone/allow-transfer` | IP | 0..n |
| `zone/ttl` | U32 | 0..1 |
| `zone/serial` | U32 | 0..1 |
| `zone/record` | 名称 + 子节点块 | 0..n |
| `record/type` | 字符串 | 1 |
| `record/value` | 字符串 | 1 |
| `lan/enabled` | `#true` / `#false` | 0..1 |
| `lan/interface` | 字符串 | 0..1 |
| `lan/address` | 字符串 | 0..1 |
| `lan/pool-start` | 字符串 | 0..1 |
| `lan/pool-end` | 字符串 | 0..1 |
| `lan/lease-path` | 字符串 | 0..1 |
| `lan/forwarding-state-path` | 字符串 | 0..1 |
| `lan/lease-seconds` | U64 | 0..1 |
| `lan/offer-seconds` | U64 | 0..1 |
| `lan/quarantine-seconds` | U64 | 0..1 |
| `lan/dns-listen` | IP:端口 | 0..1 |
| `lan/dns-upstream` | IP:端口 | 0..n |
| `lan/dns-timeout-ms` | U64 | 0..1 |
| `lan/masquerade` | `#true` / `#false` | 0..1 |
| `lan/tcx-order` | `first` / `last` | 0..1 |
| `lan/source-validation` | 字符串 | 0..1 |
| `lan/wan-interface` | 字符串 | 0..n |
| `wan/interface` | 字符串 | 1 |
| `wan/mode` | `static` / `dhcp` / `pppoe` | 0..1 |
| `wan/ipv6` | `#true` / `#false` | 0..1 |
| `wan/device` | 字符串 | 0..1 |
| `wan/username` | 敏感字符串 | 0..1 |
| `wan/password` | 敏感字符串 | 0..1 |
| `wan/address` | 字符串 | 0..1 |
| `wan/gateway` | IPv4 | 0..1 |
| `uplink/priority` | U32 | 1 |
| `uplink/weight` | U16 | 0..1 |
| `uplink/prefer-client` | IPv4 | 0..n |
| `uplink/dns-upstream` | IP:端口 | 0..n |
| `uplink/maintenance-line` | U32 | 0..1 |
| `uplink/probe` | 子节点块 | 0..1 |
| `uplink/quota` | 子节点块 | 0..1 |
| `uplink/wan` | 子节点块 | 1 |
| `probe/tcp` | IPv4:端口 | 1 |
| `probe/failures` | U8 | 1 |
| `quota/sim` | U32 | 1 |
| `quota/outlet` | U32 | 1 |
| `quota/group` | U32 | 1 |
| `quota/interface` | 字符串 | 0..1 |
