# HTTP 交换

本模型只描述 HTTP 请求和响应的执行，不解释应用凭证、计费或账号。其他协议使用自身交互模型，不继承 Exchange/Attempt。

## 术语

**HTTP 连接（HTTP Connection）**：承载 HTTP 协议消息的一条通信连接，可承载多个交换。
_Avoid_: 应用会话、账号连接

**请求交换（Exchange）**：一个入站 HTTP 请求及其响应、取消或失败构成的处理过程，可包含零次或多次上游尝试。
_Avoid_: 网络流、上游尝试

**上游尝试（Attempt）**：为完成一次交换而发起的一次上游请求执行过程，其发送状态不等于业务操作结果。
_Avoid_: 入站请求次数、业务操作次数

**目标源站（Origin）**：HTTP 请求所寻址的应用服务端点。
_Avoid_: 代理节点、DNS 答案

**请求目标（Request Target）**：HTTP 请求寻址的资源及其协议表达，与实际承载请求的出站端点可以不同。
_Avoid_: Host 字段、拨号地址

**HTTP 消息结束（HTTP Message End）**：按当前 HTTP 版本和消息语义确定的正文与尾字段结束点，不等于承载连接关闭。
_Avoid_: TCP EOF、业务提交

**表示观察点（Representation Observation Point）**：处理器观察 HTTP 内容时所处的编码、转换与方向位置，决定同一交换中所见字节的含义。
_Avoid_: 原始正文、业务原始数据

**处理链（Processing Chain）**：为交换选定的、有顺序的 HTTP 处理步骤集合。
_Avoid_: 插件运行代、网络规则链

**HTTP 处理链快照（HTTP Chain Snapshot）**：为一个请求交换及其全部上游尝试固定的处理链版本，可关联多个扩展运行代。
_Avoid_: HTTP 连接解析状态、扩展运行代、业务存储快照

**HTTP 动作（HTTP Action）**：在当前协议阶段可执行的请求、响应或发送行为变更。
_Avoid_: 任意领域命令

**处理实例（Handler Session）**：一个处理器为特定交换保有的处理状态。
_Avoid_: 应用会话、TLS 会话
