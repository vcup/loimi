# loimi 领域语言地图

loimi 是统一产品，由多个模型协作。模型决定概念、关系和规则的含义；module 用 interface 隐藏实现复杂度。模型、module、crate 与进程不要求一一对应。

## 模型与术语

| 模型 | 术语入口 | 自有语义 |
| --- | --- | --- |
| 网络连通与转发 | [网络术语](./docs/models/network/GLOSSARY.md) | 设备、地址、链路、网络流、接管、网络规则、名称路由投影与回程 |
| 名称解析 | [DNS 术语](./docs/models/dns/GLOSSARY.md) | 解析角色、视图、答案、贡献及有效期；不拥有网络路由投影 |
| 出站运输 | [出口术语](./docs/models/egress/GLOSSARY.md) | 目标、节点、组、选择、通道与运输亲和 |
| 流量承载与各协议模型 | [协议命名约定](./docs/models/protocols/GLOSSARY.md) | 包/字节流/数据报入口及各协议自己的消息、会话和状态；不是统一协议模型 |
| TLS 信任与终结 | [TLS 术语](./docs/models/tls/GLOSSARY.md) | CA 接受关系、各验证方向、终结选择与握手；可选协议分支 |
| HTTP 交换（一个具体协议模型） | [HTTP 术语](./docs/models/http/GLOSSARY.md) | HTTP 连接、交换、尝试、处理链与协议动作 |
| 各应用业务 | [应用命名约定](./docs/models/applications/GLOSSARY.md) | 每个应用自己的凭证、主体、会话、绑定与账目；没有统一业务模型 |
| 扩展运行时 | [扩展术语](./docs/models/extensions/GLOSSARY.md) | 扩展包、发布者信任、注册项、运行代、根句柄与租约 |
| 网络资源协调（支撑模型） | [资源术语](./docs/models/resources/GLOSSARY.md) | 资源身份、归属、变更与恢复 |
| 配置组合（支撑职责） | [配置术语](./docs/models/configuration/GLOSSARY.md) | 应用配置、节点、插件 ID、命名空间、模块、插件、artifact、package、loimi 应用、进程与领域；不拥有插件行为 |
| 智能协作（支撑职责） | [智能协作术语](./docs/models/assistance/GLOSSARY.md) | 协作任务、行动提案、执行授权、应用制作工坊、受控实验与验证手册；不拥有领域规则 |

配置组合把源文件与插件 schema 合成为配置树；管理界面组合各模型的配置和状态；诊断关联各模型的记录；智能协作把外部 Agent 的提案转为这些既有支撑职责可校验、可验证的工作。其支撑用语分别见[管理装配词汇](./docs/models/management/GLOSSARY.md)、[诊断录制词汇](./docs/models/diagnostics/GLOSSARY.md)与[智能协作词汇](./docs/models/assistance/GLOSSARY.md)，三者不建立覆盖所有领域的客户端实体或生命周期。少量跨产品用语见 [根术语表](./GLOSSARY.md)。

## 模型内部设计

领域划分覆盖当前要求的主要责任；内部完整性仍须逐项核对。以下文档展开正常流程、数据含义、状态与失败恢复，并将一手来源事实、loimi设计提案和待验证项分开。接口仍是可评审的语义合同，不表示 ABI 或全部实现已经定版。

| 责任范围 | 内部设计入口 | 重点 |
| --- | --- | --- |
| 网络连通与转发 | [网络设计](./docs/models/network/design.md) | 链路、地址、租约、路由、NAT及透明回程 |
| 名称解析 | [DNS设计](./docs/models/dns/design.md) | 视图、正负缓存、刷新及答案贡献 |
| 出站运输 | [出口设计](./docs/models/egress/design.md) | 节点/组、健康证据、选择、亲和与通道 |
| 承载与各协议 | [承载协议设计](./docs/models/protocols/design.md) | 双向进展、报文边界、识别与合法交接 |
| TLS与证书 | [TLS设计](./docs/models/tls/design.md) | 验证方向、握手、密钥、证书及更新 |
| HTTP | [HTTP设计](./docs/models/http/design.md) | 消息解析、交换/尝试、池复用与变换 |
| 各应用业务 | [应用设计](./docs/models/applications/design.md) | 插件自身身份、绑定、账目和自动化 |
| 扩展运行时 | [扩展设计](./docs/models/extensions/design.md) | 包准入、注册、consumer协调及运行代退场 |
| 网络资源协调 | [资源设计](./docs/models/resources/design.md) | 对象身份、claim、安装与恢复 |
| 管理装配（支撑职责） | [管理设计](./docs/models/management/design.md) | 配置、管理操作、身份和各域结果组合 |
| 运行组合（支撑职责） | [热重组设计](./docs/runtime-composition.md) | 可组合能力、激活依赖、provider 选择与角色交接；不拥有领域规则 |
| 诊断录制（支撑职责） | [诊断设计](./docs/models/diagnostics/design.md) | 观测范围、记录缺口、查询与受控复现 |
| 智能协作（支撑职责） | [智能协作设计](./docs/models/assistance/design.md) | MCP adapter、Agent 委托与授权、应用制作工坊、runbook、受控实验与能力组合 |

管理、诊断和智能协作的展开不创建统管其他领域的模型；“各协议”“各应用”也仍是模型族，而非要求所有实现共用一个状态机。覆盖目标仍以[功能矩阵](./docs/capability-matrix.md)为准，代表案例不能代替未展开的leaf。

## 关系

- 网络接管交付保留承载语义的包、字节流或数据报及来源证据；入口 adapter 选择 relay 或对应协议处理器，不要求存在 HTTP 交换。
- DNS 发布答案贡献；网络规则消费后形成路由投影。解析视图与网络策略流组由配置关联，不共用身份。
- 各协议可以直接处理可用内容，或组合解密、隧道、压缩及升级能力。TLS 是一种分支；DTLS/QUIC及协议升级由各自合同处理，不化约为统一 TLS 包装层。
- 各协议处理器和网络代理向出口请求所需运输能力；出口不解释业务账号或内容。
- 应用插件把业务决定译为所属协议的动作或出站选择；高级提取、路由、改写、记账、保存和自动化不限定 HTTP。跨应用共享身份需要双方明确合同。
- 各协议的动态 adapter 持有扩展租约；运行时不知道协议消息或 HTTP 交换。协议 owner 决定工作接纳和处理快照范围，运行时根句柄的可获取性不等于协议工作接纳。
- MCP adapter 只把外部 Agent 的 typed 请求交给管理、诊断与智能协作；协作任务和 Agent 运行是支撑记录，不成为网络、协议、业务或扩展的统一身份。行动提案经 owner 校验、管理授权后才可执行，证据与验证仍来自所属 owner。
- 各网络设施通过资源协调使用共享内核对象；它们保有自己的领域状态。
- 运行组合按稳定能力 ID 选择 provider 并求解激活依赖；它只调用各领域公开 interface，不把依赖、配置来源或角色交接变成共享领域状态。

关联的基数、缺失语义、版本及失效责任见 [模型关系合同](./docs/model-map.md)。单独出现的 `client / session / policy / scope / generation / trust / identity` 不作跨模型公共类型，必须注明所属模型。
