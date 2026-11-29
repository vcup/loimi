# 网络连通与转发

本模型描述网络接入、寻址、转发及透明接管。证书信任、HTTP 请求和业务账号不属于本模型。

## 术语

**受管理网络（Managed Network）**：由同一管理主体配置链路、地址与转发行为的网络范围。
_Avoid_: 信赖网络

**网络设备（Network Device）**：网络管理中登记或观察到的通信设备；设备与地址的对应随时间变化。
_Avoid_: 应用主体、TLS 客户端

**网关（Gateway）**：承担网络之间连通和转发职责的角色。
_Avoid_: TLS 终结器

**网络接口（Network Interface）**：网络通信的接入点，可为物理或虚拟接口；接口不是经其通信的网络设备。
_Avoid_: 设备身份

**网络区域（Network Zone）**：为接口分配的网络职责分类，如 LAN、WAN 或未指定；不表示应用信任程度。
_Avoid_: 信赖网络、安全等级

**上联（WAN Link）**：由一个接入接口承载、具有独立寻址方式及连通状态的对外网络连接；不等于代理节点或接口名称。
_Avoid_: 出口节点、全局会话

**地址租约（Address Lease）**：网络地址在指定范围和期限内的使用授权及其取得依据。
_Avoid_: 扩展租约、业务授权

**委派前缀（Delegated Prefix）**：上游允许本网络在期限内分配或继续委派的地址前缀；实际所得前缀与配置期望是不同事实。
_Avoid_: 预期前缀长度

**地址转换映射（Address Translation Mapping）**：指定网络范围内原端点与转换端点的对应关系，具有自己的适用流量条件和存在期。
_Avoid_: 业务会话、统一连接状态

**网络流（Network Flow）**：在明确网络范围内，由通信端点与传输协议标识、并具有自身存在期的一段通信。
_Avoid_: HTTP 请求交换、业务会话

**透明接管（Transparent Capture）**：在应用不显式配置代理地址时，将选定的包、网络流或数据报交给入口适配器处理。
_Avoid_: TLS 解密、CA 信任

**网络规则（Network Rule）**：根据当前可得的网络信息决定转发、接管、拒绝或出口约束的规则。
_Avoid_: 通用策略、业务规则

**策略流组（Policy Flow Group）**：共享指定 DNS 和网络路由规则的设备或地址集合。
_Avoid_: 网络流、信赖网络、解析视图

**回程关联（Return Association）**：使交接或地址转换后的通信能返回原通信方的对应关系。
_Avoid_: 账号绑定

**名称路由投影（Name Routing Projection）**：网络转发消费 DNS 答案贡献后持有的、适用于指定网络规则范围的路由依据。
_Avoid_: DNS 缓存本身、全局事实库

**启动客户端（Boot Client）**：沿用历史语义，指在网络上通过 DHCP/BOOTP 获取启动所需参数，并可能继续取得 PXE 或 iPXE 启动入口的客户端。Loimi **只在 DHCP 交换形态下**承担其启动协调；纯 BOOTP 报文（无 option 53）按 `Reject(UnsupportedExchangeForm{Bootp})` 处理并记诊断，不提供地址服务与启动资料交付。其启动阶段与普通地址租约、业务身份分开记录。
_Avoid_: 应用主体、已认证设备

**启动资料（Boot Artifact）**：DHCP 启动选项、PXE 菜单项、iPXE 脚本、TFTP 文件或 HTTP 启动 URL 等供启动客户端继续执行的配置或内容。
_Avoid_: DHCP 租约、DNS 答案

**DHCP 启动协调（DHCP Boot Coordination）**：根据客户端架构、vendor/user class、接口和网络策略，决定地址应答与启动资料如何组合、转交或拒绝的网络 module。
_Avoid_: 业务路由策略、通用插件策略

**ProxyDHCP**：只提供 PXE/iPXE 启动信息而不分配网络地址的 DHCP 协作角色；地址租约由另一 DHCP server 提供，两个交互的所有权和发送结果分别记录。
_Avoid_: DHCP relay、普通 DHCP server

**启动交付（Boot Delivery）**：客户端收到 DHCP 启动信息后，通过 TFTP、HTTP 或其他明确协议取得启动资料的后续交付；DHCP 应答成功不等于文件已取得或启动已完成。
_Avoid_: 网络地址安装、业务成功
