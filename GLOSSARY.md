# loimi 产品用语

loimi 的领域术语按模型分别定义，入口为 [领域语言地图](./GLOSSARY-MAP.md)。本表只保留跨产品的用语，不定义全局客户端、会话、策略或业务身份。

## 用语

**loimi**：协同提供网关、透明代理及任意协议应用流量处理的统一软件，应用处理按所选协议能力启用。
_Avoid_: 共享同一领域模型的单体

**调试录制（Debug Capture）**：为诊断和复现而保存选定通信过程的记录，包括被选中的包、字节流、数据报、协议消息及可取得的内容。
_Avoid_: 业务记账、插件权限

**诊断关联（Diagnostic Correlation）**：将不同模型的操作记录联系起来以解释一次处理过程的关系。
_Avoid_: 共享业务身份、全局事务

**可组合能力（Composable Capability）**：具有稳定身份和明确作用域、可被独立选择启停的可观察职能；一个 module 可拥有多个能力，一个能力也可选择不同 provider。
_Avoid_: 动态库名、配置布尔值、module 的同义词

**运行组合（Runtime Composition）**：一份配置意图下，各可组合能力、provider、依赖及作用域形成的运行选择。
_Avoid_: 共享领域模型、全局上下文、全局代际

**热重组（Live Recomposition）**：loimi 进程持续运行时改变运行组合并观察实际效果的过程；允许按所属合同停接或排空，不等于无损或全局原子切换。
_Avoid_: 进程重启、仅保存配置、无损回滚承诺

**角色交接（Role Handoff）**：同一逻辑角色在明确作用域内由一个 provider 转交另一个 provider 承担的关系，包含执行责任及可观察资源和引用的变化。
_Avoid_: 自动 fallback、仅改配置状态、仅以进程启动证明接管

## 覆盖用语

**需求库（Requirement Corpus）**：一个参考实现所承担的可观察能力与规范角色，被当作待覆盖的对象而不是待复制的实现；参考的入口与默认值只是线索。
_Avoid_: 实现模板、flag 清单、并列部署的多套程序

**覆盖目标（Coverage Target）**：loimi 承诺承担的可观察能力与规范角色总量；它不因证据不足或参考缺失而缩小，缩小只能由目标豁免作出。
_Avoid_: 当前已核查范围、MVP 范围、参考已有功能

**覆盖判据（Coverage Criterion）**：判定某项可观察能力或规范角色是否已被承担的尺度，由具名所有者、与适用规范一致的服务行为、已登记的差异三者共同构成。
_Avoid_: 覆盖率、功能数量、编译或测试通过

**覆盖声明（Coverage Claim）**：对某条覆盖目标之下、某个模式下的一条可观察行为作出的承担主张；它必须说明为什么重要、在哪个表面观察、期望看到什么。
_Avoid_: 已交付、已完成、笼统的“已支持”

**覆盖义务（Coverage Obligation）**：使一条覆盖声明、一条组合路径或一次版本推进尚不能成立的那一项具体缺失，并指出它缺在哪一条目标、路径或版本对上；它不是工作清单，也不是发布许可。
_Avoid_: 缺口计数、工作项、发布批准、待办列表

**覆盖裁决（Coverage Adjudication）**：对覆盖目标是否仍缺覆盖义务、对声明是否仍有未成立的义务、对组合路径是否闭合、以及版本推进是否被授权的判定；它既不判断声明为真，也不表示可以发布。
_Avoid_: 发布判定、合规认证、覆盖证明、一次性的总评

**差分事实（Differential Fact）**：关于 loimi 与某参考在同一条可观察行为上是否不同、以及差异属于哪一类的记录；参考源码事实只用于发现需求、反例与边界。
_Avoid_: 参考如此、上游默认、逐项对等

**版本推进（Version Advance）**：以一份已固定的覆盖目标集合为前版、另一份为当前版的变更事实，含目标增删、条目类型变化、必需行为的变化（含该行为所需的场景与观察面）、目标陈述与出处变化、以及必需路径增删；它由两份已固定集合相互比较得出，不由变更说明决定。
_Avoid_: 变更说明、调用者提供的差异、程序版本号

**有机结合（Explicit Composition）**：按领域分隔的多个模型只在具名协作关系上互相交付具名含义，不合并为一个共享模型，也不互相读取对方状态。
_Avoid_: 共享领域模型、跨模型全局状态、隐式耦合

**目标豁免（Target Exemption）**：经用户确认后把某项可观察能力移出覆盖目标的决定；未经确认的缩减只是覆盖缺口，不是豁免。
_Avoid_: 尚未核查、参考不支持、默认不支持

这些用语的展开见[覆盖裁决提案](./docs/coverage-adjudication.md)；该文件是未生效的设计材料，本表只给术语，不复制其规则。

## 术语入口

- [网络设备、网络流、策略流组与名称路由投影](./docs/models/network/GLOSSARY.md)
- [解析视图与答案贡献](./docs/models/dns/GLOSSARY.md)
- [出口节点、出站选择、出口亲和关联](./docs/models/egress/GLOSSARY.md)
- [包、字节流、数据报与协议会话](./docs/models/protocols/GLOSSARY.md)
- [信赖网络、CA 信任关系、TLS 客户端](./docs/models/tls/GLOSSARY.md)
- [请求交换、上游尝试、处理实例](./docs/models/http/GLOSSARY.md)
- [应用凭证、应用主体、应用会话与业务观测](./docs/models/applications/GLOSSARY.md)
- [发布者信任、扩展运行代、能力声明](./docs/models/extensions/GLOSSARY.md)
- [资源身份、资源归属、资源恢复](./docs/models/resources/GLOSSARY.md)
- [应用配置、节点、插件 ID、命名空间、模块、插件、artifact、package、loimi 应用、进程与领域](./docs/models/configuration/GLOSSARY.md)
- [协作任务、执行授权、应用制作工坊与验证手册](./docs/models/assistance/GLOSSARY.md)
