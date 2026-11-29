# 各应用业务模型的命名约定

每个应用插件定义自己的业务模型，可基于 HTTP、其他 TCP/UDP 应用或任意受支持协议。以下是命名约定，不是共同的账号、会话或存储模型；具体词义由对应应用限定。

## 术语

**应用凭证（Application Credential）**：特定应用用于证明身份或访问资格的数据，例如该应用的 API key；取得凭证不等于验证通过。
_Avoid_: 网络设备身份、插件签名

**应用主体（Application Subject）**：由特定应用识别的身份主体；它与凭证、设备的关联由该应用确定，可能多对多或未知。
_Avoid_: 全局账号、网络客户端

**应用会话（Application Session）**：由特定应用定义的多次交互之间的关联。
_Avoid_: HTTP 连接、处理实例、TLS 会话

**业务观测（Business Observation）**：具体应用功能取得的业务信息，例如用量、金额或状态。
_Avoid_: 代理流量统计、已经确认的账目

**业务提交证据（Business Commit Evidence）**：某应用按自己的操作语义认可的提交依据；协议确认、代理发送成功或本地观测入库不天然构成这类证据。
_Avoid_: 传输确认、统一成功状态

**业务操作键（Business Operation Key）**：某应用在明确作用域与有效期内用于识别同一业务操作的键；是否允许据此去重或重试由该应用合同决定。
_Avoid_: HTTP AttemptId、MQTT Packet Identifier、CoAP Message ID

**自动化操作（Automation Operation）**：某应用因已定义触发条件而主动发起的工作，具有该应用自己的责任归属与结果语义。
_Avoid_: 协议回调、全局工作流、无主后台任务

**业务出口绑定（Business Egress Binding）**：某应用按自身身份或会话语义建立的持续出口选择关系。
_Avoid_: 网络路由、所有应用通用的账号绑定

**应用状态交接（Application State Handoff）**：某应用的新旧实现之间，按该应用语义进行的状态复制或所有权转移；不等于更换处理快照或撤销已提交业务。
_Avoid_: 扩展运行代切换、通用会话迁移

**应用功能插件（Application Plugin）**：承载特定应用语义及自动化能力的扩展。
_Avoid_: 通用协议设施、插件运行时
