# TLS 信任与终结

本模型描述证书接受关系与 TLS 通信处理。客户端一词在这里指参与 TLS 的应用端，不表示整个网络设备或业务账号。

## 术语

**TLS 客户端（TLS Client）**：在某条 TLS 通信中承担客户端角色的应用端；该角色本身不表示它接受某个 CA。
_Avoid_: 网络设备、账号

**CA 信任关系（CA Trust Relation）**：某客户端的适用信任库及验证规则接受指定 CA 的证书链的关系；未知关系不等于拒绝。
_Avoid_: 设备全局可信位、插件签名信任

**信赖网络（Trust Network）**：按用户用语，在所讨论范围内信任指定 CA 的客户端集合，是 CA 信任关系的逻辑视图。
_Avoid_: 网段、VLAN、安全等级、网络设备类型

**普通客户端（Ordinary Client）**：在当前 CA 信任讨论范围内未建立相应信任的客户端称呼，不是网络管理中的独立设备种类。
_Avoid_: 不可信设备、受限网关用户

**证书信任客户端（CA-trusting Client）**：在当前信任库和验证规则下接受指定 CA 的 TLS 客户端。
_Avoid_: 所有应用均可解密的设备

**终结选择（Termination Selection）**：对某次通信选择由 Loimi 终结 TLS 的配置决定。
_Avoid_: CA 信任事实、网络准入

**TLS 终结（TLS Termination）**：作为 TLS 通信的一端完成握手并取得其保护的明文。
_Avoid_: HTTP 解析、业务内容可理解

**TLS 透传（TLS Relay）**：转送 TLS 加密通信而不成为该 TLS 通信端点。
_Avoid_: HTTP 正文 Pass 模式

**TLS 验证方向（TLS Verification Direction）**：区分客户端验证 Loimi、Loimi 验证目标源站、Loimi 验证代理节点，以及启用双向认证时服务端验证客户端证书的关系方向；这些方向不共享同一信任含义。
_Avoid_: 全局 TLS 信任、插件签名信任

**TLS 参考身份（TLS Reference Identity）**：验证者根据应用目标及其规则预先确定、用于核对对端证书的预期身份。
_Avoid_: 对端自行声称的名称、解析所得任意别名

**证书材料（Certificate Material）**：供特定 TLS 用途使用的证书链及对应私钥身份的组合。
_Avoid_: 签发任务状态、CA 信任关系

**证书签发操作（Certificate Issuance Operation）**：为取得或更新证书材料而进行的一次签发过程及其结果。
_Avoid_: 正在服务的证书、客户端证书安装

**TLS 恢复上下文（TLS Resumption Context）**：一次恢复握手所继承并适用于该通信角色的密码与认证关联。
_Avoid_: 应用会话、跨验证方向共享的登录身份
