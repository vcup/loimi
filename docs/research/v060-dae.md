# dae 对照 · 出口与订阅

本地源码静态核查，未跑回归。dae `460cec77f436`，Loimi `85312bf484cb`。

1. **TCP 正常时，线路探测看不到 DNS 单独失效。** dae `component/outbound/dialer/health_domain.go:117–142` 按地址族分别记录 TCP、DNS UDP 和数据 UDP。Loimi `crates/loimi/src/uplinks.rs:63–75,165,193–213` 按线路累计 TCP 失败，成功即清零。仅 DNS UDP 丢包不会触发该判据，DNS 能否绕行需独立验证。建议双 WAN 只阻断主线 UDP/53，验证未缓存查询经备用上游成功、原 TCP 会话保持、解除后恢复。

2. **SIP008 v1 订阅无法直接导入。** dae `common/subscription/subscription.go:119–149,359–370` 识别 `version` 和 `servers`。Loimi `crates/loimi-core/src/proxy/subscription.rs:92–102` 将 JSON 数组交给原生节点解析，标准 SIP008 对象进入 `crates/loimi-core/src/proxy/feeds.rs:14–53` 的 Clash 分支，缺少 `proxies` 即失败。即使节点使用已支持的 Shadowsocks 算法也受影响。建议用同节点的 `ss://` 和 SIP008 v1 验证导入等价，另测空列表与错误版本拒绝且保留原节点。

3. **节点可用性判断过早。** dae `component/outbound/dialer/connectivity_check.go:1463–1482` 发出 HTTP 请求并检查响应。Loimi `crates/loimi-core/src/proxy/ss.rs:62–70` 写入首包即返回，`runtime.rs:77–80,134` 记录成功，转发中的后续错误没有反馈。应补测 TCP 建连后立即断开、握手无响应和健康恢复，避免自动重放已发送的业务请求。

4. **测试出口与产品出口有差别。** Loimi `crates/loimi-core/src/proxy/transport.rs:82–85` 默认跟随系统路由。双网关对照使用临时测试绑定设备。dae `control/control_plane.go:369–375,983` 使用自身套接字标记避免本机重复接管。这个标记本身无法选择远端网关，多 WAN 下需分别核实订阅、解析、探测和业务连接的实际出口。
