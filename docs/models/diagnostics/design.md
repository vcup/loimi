# 诊断与录制：观察证据、缺口与受控复现

状态：深入设计提案，未实现、未编译、未运行参考程序或验收。诊断负责保存和解释“在哪里、以何种形式观察到了什么”，不统管各模型，也不替应用插件定义业务成功或保存政策。上位约束见[需求](</home/vcup/projects/loimi/docs/requirements.md>)、[主设计](</home/vcup/projects/loimi/docs/design.md>)、[模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)和[能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)；用语见[诊断术语](</home/vcup/projects/loimi/docs/models/diagnostics/GLOSSARY.md>)。

**F**=固定源码/已取得规范的事实；**D**=Loimi合同；**U**=未闭合研究或待运行验证。以下正常流程和验收均为D，不是已运行结果。

## 1. 固定来源与可观察事实

**F**：本轮重查HEAD与short status：Landscape=`22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`；dae=`460cec77f4365abfd9ea6fae04b66466dd4861cb`，均无short status条目。下列本地链接属于这两个SHA；生产版本、现场流量与故障原因仍未知。参考目录只读，本轮没有改源、安装或执行探针。

| F编号 | 观察到的具体实现 | 证据边界 |
| --- | --- | --- |
| DF-01 指标模式 | Landscape有Off/Memory/Persistent，Persistent为enum默认，`duckdb`是反序列化别名。引擎persistent初始化失败会记录error并回退memory sink；无编译feature也回退。[settings:52–114](</home/vcup/projects/landscape/landscape-common/src/config/settings.rs#L52-L114>)、[sink:49–82](</home/vcup/projects/landscape/landscape-metric/src/lib.rs#L49-L82>) | 配置请求模式不是实际后端；`mode()`经feature解析而未反映一次初始化失败后的sink选择。[mode:234–248](</home/vcup/projects/landscape/landscape-metric/src/lib.rs#L234-L248>)、[resolved:403–415](</home/vcup/projects/landscape/landscape-metric/src/lib.rs#L403-L415>) |
| DF-02 聚合/历史 | 引擎实时态在内存，历史通过sink；非Off启worker，connect/DNS分writer；DNS实时window仅persistent成功时建立，启动不从磁盘回填；Off不提供两类sender。[engine:85–219](</home/vcup/projects/landscape/landscape-metric/src/lib.rs#L85-L219>) | 重启后实时0不能解释为历史0；Memory不等于完整持久历史仍可查询 |
| DF-03 多处损失 | NAT ringbuf reserve失败返回-1；用户态ringbuf回调错误wire size会warn，`try_send`失败被忽略；DNS完成后`try_send`也忽略失败。[kernel:42–68](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/nat4_metric.h#L42-L68>)、[ringbuf:63–83](</home/vcup/projects/landscape/landscape-ebpf/src/metric/mod.rs#L63-L83>)、[DNS:121–144](</home/vcup/projects/landscape/landscape-dns/src/server/handler.rs#L121-L144>)。writer另有dropped/failed批计数，普通flush用try_send，shutdown等待send最长5秒。[writer:26–112](</home/vcup/projects/landscape/landscape-metric/src/workers/mod.rs#L26-L112>) | writer丢批=0不能证明kernel→user→aggregation没有丢；drop“批数”也不是丢失记录数 |
| DF-04 局部身份与时钟 | ConnectKey仅`create_time,cpu_id`；wire结构含地址/端口、方向、ifindex、flow_id、trace_id、bytes/packets/status；report ns在fixup除为ms。[schema:12–19,67–130](</home/vcup/projects/landscape/landscape-common/src/metric/connect.rs#L12-L19>)、[wire转换](</home/vcup/projects/landscape/landscape-common/src/metric/connect.rs#L67-L130>)。NAT事件time调用`bpf_ktime_get_tai_ns`；DNSreport调用Unix ms，duration用Instant。[NAT时间](</home/vcup/projects/landscape/landscape-ebpf/src/bpf/nat_v4/nat4_metric.h#L57-L66>)、[DNS时间](</home/vcup/projects/landscape/landscape-dns/src/server/handler.rs#L121-L141>)、[time helpers:25–58](</home/vcup/projects/landscape/landscape-common/src/utils/time.rs#L25-L58>) | 相同数字不等于同一clock或对象；已读wire转换只改单位，不证明整个查询链已正确完成TAI/UTC转换 |
| DF-05 dump表示 | Landscape dump通过pnet datalink捕获，1024入/出通道；读到packet转EthFram，WS发送pretty JSON。[capture:24–95](</home/vcup/projects/landscape/landscape/src/dump/mod.rs#L24-L95>)、[WS:37–80](</home/vcup/projects/landscape/landscape-webserver/src/dump.rs#L37-L80>)。EthFram持MAC、direction、eth_type等，无timestamp字段；方向按接口MAC比较，IPv4走解码型，其他可Raw。[EthFram:6–48,83–108](</home/vcup/projects/landscape/landscape/src/dump/eth.rs#L6-L48>)、[方向与组装](</home/vcup/projects/landscape/landscape/src/dump/eth.rs#L83-L108>) | 这不是带完整时序/原字节证据的可重放格式；MAC推导方向也不等于可靠的双腿应用方向 |
| DF-06 查询与自监控 | connections实时、chart/history、iface/src/dst聚合、DNS history/summary均有入口。[metrics router:21–35](</home/vcup/projects/landscape/landscape-webserver/src/metrics/mod.rs#L21-L35>)。内存即时snapshot、RAM recent series、持久history分开，recent limit默认300，显式0传入全量语义。[memory:1–7,26–82](</home/vcup/projects/landscape/landscape-webserver/src/self_monitor/memory.rs#L1-L7>)、[读取参数](</home/vcup/projects/landscape/landscape-webserver/src/self_monitor/memory.rs#L26-L82>) | 路由存在不证明所有backend/编译feature同样可用，也不证明子系统归因完全精确 |
| DF-07 dae流量范围 | runtime traffic标`scope=visible, observed_by=userspace`；flow coverage仅userspace TCP/UDP partial，kernel direct/block/bypass与DNS intercept为none。[summary:127–155](</home/vcup/projects/dae/cmd/nativeapi_provider.go#L127-L155>)、[coverage:356–364](</home/vcup/projects/dae/cmd/nativeapi_flows.go#L356-L364>)。direct_stats默认off；启用后direct row相加的是kernel link bytes与userspace payload bytes，专门direct endpoint另给attached/counter_since/error。[config:181–189](</home/vcup/projects/dae/config/config.go#L181-L189>)、[merge:122–157](</home/vcup/projects/dae/cmd/nativeapi_runtime.go#L122-L157>)、[direct:160–206](</home/vcup/projects/dae/cmd/nativeapi_runtime.go#L160-L206>) | 该合计不是单一计量单位，更不是总业务计费；disabled端点返回0并带enabled=false，不能把0独立拿出来解释 |
| DF-08 SSE保留与重连 | dae日志/事件使用有界ring，满时覆盖旧frame；慢订阅者队列满即close。cursor绑定instance和filter，过期/未知返回409 event_cursor_expired；open在同一锁下取replay并登记subscriber。[hub:37–121](</home/vcup/projects/dae/cmd/nativeapi_observability.go#L37-L121>)、[cursor:163–297](</home/vcup/projects/dae/cmd/nativeapi_observability.go#L163-L297>)。每frame有写deadline，心跳不等于业务事件。[stream:51–96](</home/vcup/projects/dae/component/nativeapi/handlers_logs_events.go#L51-L96>) | catalogue含flow.gap不证明provider发布它；实际EventKinds仅ready/runtime.updated/operation.updated/generation.changed。[catalogue](</home/vcup/projects/dae/component/nativeapi/handlers_logs_events.go#L184-L191>)、[provider](</home/vcup/projects/dae/cmd/nativeapi_observability.go#L431-L455>) |
| DF-09 日志处理 | dae日志流hook清洗Bearer、query和inline URL，字段名含secret/token/authorization/password/cookie被排除；输出TS用UTC RFC3339Nano。[sanitize:323–388](</home/vcup/projects/dae/cmd/nativeapi_observability.go#L323-L388>)。run可选日志文件，空则stdout/stderr，轮转压缩。[run:216–274](</home/vcup/projects/dae/cmd/run.go#L216-L274>) | 这些规则作用于已读日志流路径，不是所有任意字符串无秘密泄露的证明，也不是插件存储权限 |
| DF-10 CLI与profile | trace是build-tag能力，默认IPv4、TCP、port80、stdout，拒同时IPv4/IPv6；sysdump收路由/接口/sysctl/netfilter/iptables并归档。[trace:1–75](</home/vcup/projects/dae/cmd/trace.go#L1-L75>)、[sysdump:35–55](</home/vcup/projects/dae/cmd/sysdump.go#L35-L55>)。pprof默认port0，开启bind localhost；reload先stop旧listener再起新，失败返回错误但不应使健康datapath reload失败。[config:55](</home/vcup/projects/dae/config/config.go#L55>)、[pprof:17–49](</home/vcup/projects/dae/cmd/pprof_server.go#L17-L49>)、[refresh:596–613](</home/vcup/projects/dae/cmd/reload_manager.go#L596-L613>) | sysdump不是恢复程序；profile listener成功不等于profile采集完成；Rust产品需等价诊断能力而非保留Go runtime实现 |
| DF-11 WS任务缺口 | Landscape Docker任务WS遇Lagged直接忽略；PTY输出同样忽略lag。[docker:58–79](</home/vcup/projects/landscape/landscape-webserver/src/websocket/docker_task.rs#L58-L79>)、[pty:114–136](</home/vcup/projects/landscape/landscape-webserver/src/websocket/web_pty.rs#L114-L136>) | 漏掉任务终态不能由客户端推成success；本文gap/resync是D改进，不是当前已有行为 |

### 1.1 实际默认与容量

**F**：仅列已追到的默认；数字不作为Loimi新预算的既定选择。

| 项 | 参考值及特殊含义 | 来源 |
| --- | --- | --- |
| Landscape连接历史 | 秒窗口5分钟；分钟桶1天、小时桶7天、天桶30天；summary retention缺省跟随天桶；summary max rows 500000，0表示不限行数 | [defaults:90–101](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L90-L101>)、[resolution:135–162](</home/vcup/projects/landscape/landscape-common/src/config/loader.rs#L135-L162>) |
| Landscape DNS历史 | 原始7天、分钟桶30天；connect库512MiB，DNS库1024MiB | [defaults:96–100](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L96-L100>) |
| Landscape容量/cleanup | 配置MB=0代表unlimited，否则16至1048576；cleanup budget1至60秒。默认write batch20000、flush30秒、cleanup budget2秒、slice300秒，cleanup interval debug60秒/release300秒 | [validator:116–143](</home/vcup/projects/landscape/landscape-common/src/config/settings.rs#L116-L143>)、[defaults:104–110,134–137](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L104-L110>)、[构建差异](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L134-L137>) |
| Landscape历史schema | DB版本17；设计注释说明新版本建新文件、不迁移旧文件且不自动删除；主库上限、WAL预留、逻辑容量与尽力物理缩容分别说明 | [DB约定:75–87](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L75-L87>)；完整SQLite清理算法仍为U |
| dae日志/事件 | 各保留300秒、ring各1024、客户端各32；subscriber queue256；heartbeat10秒、单次写timeout30秒 | [constants:227–240](</home/vcup/projects/dae/component/nativeapi/provider.go#L227-L240>)、[queue:285–297](</home/vcup/projects/dae/cmd/nativeapi_observability.go#L285-L297>) |
| dae日志文件 | loglevel info；文件轮转30MB、备份3份，MaxAge0、压缩true；timestamp默认开启；这是日志文件而非SSE历史预算 | [config:24](</home/vcup/projects/dae/config/config.go#L24>)、[flags与writer:216–274](</home/vcup/projects/dae/cmd/run.go#L216-L274>) |
| dae历史查询 | traffic/memory最大窗口3600秒、最大points180；connections window最大300秒 | [provider:15–38](</home/vcup/projects/dae/component/nativeapi/provider.go#L15-L38>) |

**F（规范）**：已取得[Linux timekeeping官方说明](https://docs.kernel.org/core-api/timekeeping.html#basic-ktime-t-based-interfaces)：MONOTONIC从启动起计、suspend暂停；BOOTTIME含suspend；REALTIME相对Unix epoch并可因NTP/设置时钟跳变；TAI使用另一时间基准，不能只按单位换算成UTC。这支持记录clock identity，不支持猜一个固定偏移。参考源码中的NTP模块确实调用CLOCK_REALTIME设置，见[实际设置](</home/vcup/projects/landscape/landscape-core/src/time/sync.rs#L387-L398>)；源码测试已有TAI/monotonic/boottime区别断言，但本轮未执行该测试：[time fixture:37–94](</home/vcup/projects/landscape/landscape-ebpf/src/tests/misc/time.rs#L37-L94>)。

## 2. 责任与小interface

**D**：诊断拥有记录选择、预算、记录文件/索引、观测能力与完整性描述、查询和受控回放计划。网络/DNS/出口/TLS/各协议/扩展/应用分别拥有产生事实的语义与本地ID；诊断引用不授予修改权或存活控制权。管理operation状态归[管理装配](</home/vcup/projects/loimi/docs/models/management/design.md>)；资源Applied只证明[资源owner](</home/vcup/projects/loimi/docs/models/resources/design.md>)的postconditions，不证明应用成功或全链路ready。

| Interface | 输入/输出 | 隐藏的复杂度与硬限制 |
| --- | --- | --- |
| `query/watch(selection, cursor)` | 带model/local ID与观察范围的查询；返回数据、观察水位、coverage和gap | 多source查询不是全局一致snapshot；cursor绑定producer存在期及过滤条件，失效须重取snapshot；慢查询不阻塞转发 |
| `record(plan) → recording_handle`，handle可inspect/stop | 指定观察点、表示层、方向、选择器、内容策略、预算/保留与依赖版本；返回实际生效选择和状态 | producer先报告真实能力；缺明文不启动试探TLS；停止有flush/drain结果，不能把异步stop请求当已完整封口 |
| `replay(manifest, fixture) → reproduction_report` | 录制及依赖清单，受控transport/clock/store/随机性等替身；返回可复现范围、输出及差异 | 默认为离线fixture，不自动联系真实源站/提交业务；缺关键前态明确unsupported或partial，而非静默改成在线重发 |

**D**：packet/stream/datagram/HTTP等记录沿用相应typed语义，只共享描述证据的envelope；这不是通用TrafficFact/Action总线。诊断消费owner状态，不让每个owner依赖全局诊断context。静态fixture和真实受控transport构成实际seam；不要给每个纯格式化函数造trait。

## 3. 记录schema的语义envelope

**D**：以下字段是可评审含义，不是最终文件格式/ABI。每个schema独立版本化；不把未知协议填进统一Exchange。

| 字段族 | 含义与缺失规则 |
| --- | --- |
| 记录身份 | `recording_id, producer_model, producer_instance, local_record_id, sequence`。instance标识本次producer存在期；与网络安装epoch、HTTP chain、扩展generation分别记录。缺owner ID保持absent，禁止按IP补造账号/设备ID |
| 观察点 | hook/namespace/接口实际身份、协议处理阶段、方向和腿（client-side/upstream-side等）、关联来源；必要时注明pre/post NAT、pre/post transform。接口ifindex复用不能并成同一观察对象 |
| 表示层 | packet及实际观察层、reassembled stream、datagram、TLS plaintext、decoded protocol、应用插件具名事件。加密/压缩/解码/变换链注明；不从明文HTTP回推原TLS包 |
| 内容边界 | packet原始与捕获长度；stream方向、字节offset及EOF/half-close；datagram边界、peer/local/原目标、零长、截断和原长是否已知；协议消息由其schema给framing/ID，不从read chunk推断消息 |
| 时间 | 原始值、单位、clock identity、producer/boot存在期；可另附wall-time映射及不确定度、映射生效区间、校时/暂停事件；wall-time用于展示，顺序/间隔以适用时钟与sequence说明 |
| 完整性 | `selected/observed/retained`范围、sampling策略/概率或确定性规则、截断、每阶段drop单位、gap区间/unknown范围、停止原因；unknown不是0，未选择不是丢失 |
| 版本/关联 | 所用owner schema/config/处理快照、插件artifact digest/运行代、关联类型/来源/有效范围；相同字符串不表示ID可互换，快照只固定本次处理而非全局版本 |
| 安全与变换 | 内容策略版本、明文是否实际可得、删除/遮蔽/替换范围及派生关系；redacted输入不冒充原始字节，完整性校验针对实际保存内容 |
| 依赖与封口 | fixture前态、外部依赖清单/版本、输入摘要、最后持久sequence、正常收尾/异常中断、索引可重建范围；无终止记录不能推断业务结束 |

**D：clock合同。** 不在同一全局时间轴里直接相减TAI、Unix ms与boot-relative值。校时前后分别保存映射段；未取得TAI offset时保留raw clock，不猜UTC。持续时间使用明确是否含suspend的基准；跨重启不能继续旧单调expiry。多个producer可只得偏序，关联图不能伪造精确总序。上游ConnectKey的timestamp+cpu是输入证据，Loimi记录仍需producer存在期以免跨重启碰撞。

**D：表示层合同。** 捕获hook可能见到重组/分片/offload后的对象；记录实际长度、checksum状态及可得分段元数据，不能默认一条skb/一次recv就是wire上的一包。若无法恢复原datagram/packet边界，声明记录层更高或边界缺失，拒绝要求精确wire重放的实验。具体捕获与回注由[承载协议owner](</home/vcup/projects/loimi/docs/models/protocols/design.md>)决定；诊断不会自行重算协议序列状态。

## 4. 正常流程

### 4.1 从观测到查询

**D**：以一条透明TCP流、一次DNS查询为例：

1. 网络和DNS分别发布本域快照/事件，带自身ID、观察点、版本和时钟；透明TCP没有HTTP也能记录，DNS结果不推断业务访问。
2. 诊断根据selection登记source与起始水位，验证实际capability，保存有效配置。切换观测配置也记录版本区间，不能将新旧采样率拼成全量。
3. producer在自己的预算内投递。诊断独立计数source drop、adapter丢失、聚合/写入失败；给每个阶段标明记录/字节/批等单位。
4. 原始记录或声明的聚合进入所选memory/persistent sink；实时摘要、持久水位与生效backend分别更新。持久写入尚未完成的样本不能显示为已耐久保存。
5. UI/CLI查询得到数据及coverage、reset/counter_since、表示层、时钟和部分错误。相同IP可关联候选流，但不会合并账号；日志事件只提示重新读取权威状态。

### 4.2 选定内容录制与封口

**D**：操作者选择受支持stream/datagram/packet或协议观察点；系统先给录制计划（是否明文、是否完整、预算与保留、预期成本），再启动实际可支持范围。普通网关、无CA明文协议和未知密文均可按可见层录制。录制不自行触发对既有端到端流的检查式终结；已配置的管理HTTPS或反向代理TLS server可按正常accept结果录制实际明文，无需预先知道客户端信任库。没有解析器不伪造空业务字段。

source和writer建立起始水位；收到数据先按内容策略处理，再写payload与envelope并更新持久水位。stop先停止新记录准入，等待已接纳内容按预算flush，最后封口manifest。尾部未写完标明missing suffix；进程异常时重启只能恢复到可验证的持久水位，不能从文件名/索引存在推断完整。

### 4.3 离线受控回放

**D**：先校验manifest/schema/摘要，明确入口层和所需前态。包记录交包fixture，重组字节交stream fixture，数据报保留边界；协议消息记录可仅复现该协议/插件阶段，不假装重现运输。

加载所需Rust协议处理器、配置与插件artifact；动态运行代按各自工作单位pin。注入受控双向transport、clock、DNS/证书材料、随机性、provider响应、应用store等所需依赖；仅在依赖齐备的范围运行。输出按协议合同比较字节、datagram、消息、动作及副作用请求；报告等价范围、已知差异和不能复现部分。它不能重现未经录制的并发调度或真实内核/NIC行为，故不替代真实数据面验收。

回放默认不向真实源站发送、不触发真实付款/DDNS/容器操作或业务写入。**这是fixture合作合同而非sandbox保证**：可信native插件仍可直接访问环境、阻塞或崩溃；不符合替身合同的插件只能标注副作用风险/拒绝宣称受控复现，不能承诺宿主强制拦截。在线重放是另一个明确管理操作，仍由相关协议/应用owner判断幂等与提交点。

## 5. 模式、失败与恢复

**D**：配置状态、source状态、sink状态与记录完整性四轴分报；不以一个enabled或service running掩盖问题。

| 事件/前态 | 观察结果 | 恢复合同 |
| --- | --- | --- |
| off | 未观察，不是观测到0；source未启用 | 启用后新存在期/起始水位，不回造缺失历史 |
| configured→starting→active | 标明source附着/实际backend/有效选择；预算准入成功才接纳 | source绑定失败保留失败范围，不把全部网络工作判失败 |
| requested persistent，实际memory | degraded，含fallback原因、persistent unavailable、持久水位未增长 | 日后恢复写库重新确认，声明历史缺口；不能把内存样本默认为已经补写 |
| source/adapter/queue溢出 | 对应阶段drop增加或unknown范围；相邻实时总量与历史可能不同 | 不让捕获拖停转发；停止/丢旧/丢新等策略由录制计划明确，不能无界排队 |
| ring cursor淘汰/producer重启/filter改变 | cursor_expired/gap，声明不能连续续读 | 取带水位snapshot后续接；不能仅清cursor而假称无缝 |
| sink满/IO失败 | 写入失败、最后durable sequence、retention动作分别可见 | 按配置清理/停止/明确降级；恢复后续接带gap，不无限重试挤占数据路径 |
| stopping→sealed | producer已停止、writer已退出且终止记录持久，给精确所选范围 | 仅deadline到不能封口。确认无后续写入，或写入已被隔离到可证明稳定的切点后，才可sealed_incomplete；未确认则保持stopping/needs_recovery及文件/任务引用，不伪造完整尾部 |
| restart/异常终止 | open manifest为interrupted；持久校验到最后可读记录 | 重建索引且保留corrupt/missing范围；内存实时态不从历史0推断 |
| replay缺key/握手前态/依赖 | partial或unreproducible，列缺项及可支持入口 | 可以缩小到有依据的处理阶段，但不能偷偷换成在线或改成“业务成功” |

**D：预算与retention。** plan分别限定source率/采样、内存字节/记录、单record/正文截断、writer队列、磁盘及索引/WAL、查询窗口/客户端、profile时长和停止等待；数值由差分/成本验证锁定，本轮不发明默认。容量淘汰、时间过期、记录未选中、真正丢失分别计。大query及导出有上限，慢客户端断开可恢复但不阻塞producer。日常指标允许显式采样/聚合，完整录制超预算就报不完整，不能将抽样按倍率还原成精确原文。

**D：计量单位。** 计数声明观察点、单位、方向、重置/累计范围、重复计数可能性和覆盖。packet/link/payload/application-token不可直接相加为同质总量；不同hook看见同一包不能按row数算多次业务。导出保留source范围，业务插件自行决定认证、usage、费用、重试去重与存储提交；诊断即使关联同一请求，也不拥有账目。

**D：敏感内容。** 管理认证/系统日志默认输出结构化安全摘要；选定录制可保存实际可得正文、凭证或Cookie，必须在录制配置、导出manifest和界面如实显示，不能把能力声明当作强制插件权限清单而禁止该功能；录制操作、读取和导出仍遵守管理入口授权及本设施访问配置。脱敏不是可逆转换；需要真实正文的fixture在数据被删后应报告不能复现。录制保留和访问配置只管该设施，不授权或禁止应用插件自己的业务存储。插件签名信任、CA信任和管理身份仍各自独立。

## 6. 参考功能去向

**D**：本模型保留原产品诊断，不只新增HTTP正文录制。所有Loimi源码包括采集eBPF、CLI和UI必须Rust；原C/Go只作差分参考，通用crate缺口上游优先。

| 能力ID | Loimi owner及保留的入口 | 边界 |
| --- | --- | --- |
| L-OBS-01 | 指标module：连接/接口/IP实时、history/chart/global stats、DNS历史/summary；自监控module：memory模块snapshot、RAM与持久history、系统信息 | producer定义计数语义；diagnostics负责查询、存储与完整性，不拥有应用记账 |
| L-UI-01 dump/WS、L-DOCKER-01任务、L-GEO/DDNS/CERT任务 | 诊断显示source task/event、gap与snapshot恢复；管理查询权威operation，PTY执行仍是管理能力 | PTY输出是终端字节，不当完整命令审计；任务进度不等于远端效果 |
| D-OBS-01 | runtime/history/memory/outbound/direct-stats/datapath、connections/flows、rules/trace、DNS cache/log/query、events/logs/probes | 原可见性partial、unsupported、默认off与计数开销保留可观察说明 |
| D-CLI-01 | log rotation、trace过滤/输出、sysdump、profile等价能力 | sysdump归档不自动执行恢复；pprof协议兼容范围与Rust采样实现待验证，不能以Go runtime替代产品 |
| A-TRAFFIC/PROTO/CRYPTO/LIFE/APP、P-LIFE | packet/stream/datagram及专门协议录制、处理快照/插件版本追踪、fixture回放 | HTTP只是具体分支；加密、升级、half-close、UDP重绑定及协议提交点由对应owner解释 |

## 7. 代表向量（D，未执行）

| 向量 | 输入/前态 → 可观察预期 | 原能力映射 |
| --- | --- | --- |
| DG-01 正常记录查询 | 有效packet/stream/DNS选择+足量预算 → source已启用、相同选择下记录→持久水位→query，显示本地ID、方向、表示层、clock与coverage；stop后manifest正常sealed | L-OBS-01、D-OBS-01 |
| DG-02 模式回退 | 请求persistent但打开数据库失败 → requested/persisted配置仍可读，effective backend=memory且degraded；历史缺口显式，不把mode()文字当落盘证据 | L-OBS-01、L-OPS-01 |
| DG-03 多阶段丢失 | kernel reserve或producer try_send失败，而writer dropped_batches=0 → end-to-end coverage仍partial/unknown；各计数单位正确，不宣称完整 | L-OBS-01、D-OBS-01 |
| DG-04 时钟跳变 | 同录制中NTP设置REALTIME倒退，另source是TAI/boot clock → 保留原clock/sequence与映射分段，不产生负持续时间或按绝对数字误排全局顺序 | L-OPS-01、L-OBS-01 |
| DG-05 单位不合并 | userspace payload100与kernel link140，或direct observer disabled返回0 → 分列scope/unit/enabled；不显示同质240“总应用用量”，不生成账单 | D-OBS-01 |
| DG-06 cursor恢复 | SSE cursor来自旧进程、旧filter或已淘汰ring → expired/gap；snapshot+续接后标覆盖区间，不能空replay冒充无遗漏 | D-OBS-01、L-UI-01 |
| DG-07 Docker/PTY lag | WS消费者缓慢丢若干事件/终端输出 → 可见gap；任务以管理query恢复，终端历史缺字节就保留不完整；不补造“命令已成功” | L-DOCKER-01、L-UI-01 |
| DG-08 数据报与表示层 | 零长datagram、截断、聚合后边界元数据缺失 → 保留零长与截断；不能拼接成stream或假称完整wire数据报；精确wire replay明确不可用 | A-TRAFFIC-01、T-04、T-14 |
| DG-09 部分停止/重启 | 尾部未落盘且stop超时、writer仍持文件 → 保持stopping/needs_recovery，不提前sealed；确认退出或稳定隔离切点才可sealed_incomplete。进程退出则interrupted，恢复到已校验durable水位；实时0与历史数据分报 | L-OBS-01 |
| DG-10 有条件明文 | 普通TLS未终结或key缺失 → 只录实际密文/元数据；同网段明文非HTTP正常录制；不探测CA、不变更VLAN、不把正文unavailable当空 | A-CRYPTO-01、A-TLS-01 |
| DG-11 正常离线回放 | 完整双向TCP协议fixture+明确前态/版本+clock/store/transport替身 → 可比较协议输出和副作用请求；不访问真实源站，不要求HTTP/网关/dynamic loader | A-PROTO-01、A-APP-01、T-16 |
| DG-12 不足以复现 | 正文已脱敏、缺握手前态或依赖响应 → 报partial/unreproducible及缺项；不自动真实发送、补造凭证或记业务成功 | A-APP-01、L-OBS-01 |
| DG-13 native实际限制 | 回放插件不合作停止或绕开store替身 → 超时/副作用风险可见，仍保活引用/按runtime合同恢复；不得声称同进程强制隔离 | P-LIFE-01、T-15 |
| DG-14 profile部分失败 | 网关reload成功但profile新端口占用 → 网络成功、profile unavailable分别呈现；不能反向声称网络reload失败或旧profile仍在 | D-RELOAD-01、D-OBS-01 |
| DG-15 identity/epoch分离 | ifindex被复用、同ConnectKey数字来自另producer、插件换代但旧流仍在 → 关联引用不碰撞；分别记录各自存在期/版本，不重建NAT或合并业务主体 | L-BPF-01、M-06 |

## 8. U与证据完成条件

**U**：尚未逐leaf核实metric SQLite容量/WAL/清理细节、所有query的分页/默认、source drop可观测性的完整补齐位置、所有direct/offload计数的重复/重置范围、TAI到展示时间的完整链路、trace构建与缺失headers、sysdump每项失败/秘密字段覆盖、profile Rust实现和全部UI视图；这些仍属于完整功能目标。代表向量不替代双栈/性能/现场差分。

**U**：记录wire格式、索引恢复、校验算法、精确预算和录制retention默认未冻结；必须在真实负载下测采集成本、丢失、磁盘满、重启、慢客户端与native失控，不能据Rust或模块化推断可靠性。规范获取只用于明确时钟基准，未执行网络/时钟探针。

**D：删除测试。** 删除诊断module后，各UI/CLI/插件fixture会重复实现观察点、clock、gap、水位与复现依赖，复杂度重新分散，因此值得保留；若删除它会阻止网关转发或强迫插件更换业务存储，说明职责放错。诊断关联不升级成统一实体，支持设施不变成全局业务核心。
