# 管理装配：配置意图、执行结果与恢复

状态：深入设计提案，未实现、未编译、未运行参考程序或验收。本文回答管理入口如何完成一次可解释的变更；不建立控制所有领域的全局模型。产品要求以[需求](<../../requirements.md>)、[主设计](<../../design.md>)、[模型关系合同](<../../model-map.md>)和[能力矩阵](<../../capability-matrix.md>)为准；用语见[管理术语](<GLOSSARY.md>)。

**v0.7.0 实现状态（2026-12-17）**：管理认证/引导/会话/TLS/远程 CLI/维护完成/运维列表已进入实现；本文仍保留设计层的语义合同与未闭合项。引导与恢复的具体机制见 [UI 引导](../../ui/bootstrap.md)；v0.7.0 的可判定验收向量见 [v0.7.0 验收](../../product/v0.7.0-acceptance.md)。**无头部署下“本地命令是唯一恢复路径”不成立**：远程恢复经 TLS + Bearer 管理令牌调用 `/api/v1/admin/*`，本地命令保留为逃生路径。

- **F**：固定版本一手源码或已取得规范可直接支持的事实；静态路径分析不等于运行结果。
- **D**：Loimi 的语义合同；包括对参考行为的有意改进，不冒充上游已有能力。
- **U**：未读完的 leaf、依赖或尚待运行证明的事项；不是删除能力的许可。

## 1. 证据基线与研究范围

**F**：本轮重新读取 git HEAD 与 short status：Landscape=`22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`，dae=`460cec77f4365abfd9ea6fae04b66466dd4861cb`，两者 short status 均为空。以下本地源码链接均对应这两个 SHA；不是用户生产部署版本。两参考目录未发现 AGENTS 文件。未修改参考仓库、安装软件、生成配置或运行 daemon。

### 1.1 已追到行为的事实

| F 编号 | 已核查行为及证据 | 不能推出的结论 |
| --- | --- | --- |
| MF-01 配置来源 | Landscape 的有效值由传入 args 优先于文件、再取默认；文件读取/解析失败会记录错误并回落默认。[loader:44–132](</home/vcup/projects/landscape/landscape-common/src/config/loader.rs#L44-L132>)；args 声明环境变量入口。[args:56–129](</home/vcup/projects/landscape/landscape-common/src/args.rs#L56-L129>) | 磁盘存在不等于当前使用它；帮助注释不一定等于执行默认，见下表 |
| MF-02 局部 CAS 与落盘 | Landscape 按 section 序列化后 SHA256；进程内写锁下重读文件、核 expected hash、保留其他 TOML section、临时文件 sync 后 rename，再更新内存。[config_service:39–148](</home/vcup/projects/landscape/landscape/src/sys_service/config_service.rs#L39-L148>) | 是一个配置文件 section 的并发合同，不是 Linux、引擎、数据库和外部系统总事务；也未证明可串行化任意外部文件编辑器 |
| MF-03 运行应用与补偿 | metric 更新先校验/CAS/保存并合并内存，再 apply 引擎；失败时分别尝试文件回滚、旧引擎恢复，任一步再次失败只写 error 日志，HTTP 返回原 apply 错误。[metric_config:50–108](</home/vcup/projects/landscape/landscape-webserver/src/system/metric_config.rs#L50-L108>) | 不能把请求错误解读为“什么也没改”；源码没有返回本文设计的完整多维恢复报告 |
| MF-04 导入导出 | init 上传上限16 MiB、`upload_only`默认true；解析/version检查后在临时内存 DB 验证导入。false仅持久化 init 文件并移除 lock，不修改当前 DB/runtime；删 lock 失败会尝试还原文件，失败可再留日志。[config:16–62,145–206](</home/vcup/projects/landscape/landscape-webserver/src/system/config.rs#L16-L62>)、[导入分支](</home/vcup/projects/landscape/landscape-webserver/src/system/config.rs#L145-L206>)、[DB验证:149–150](</home/vcup/projects/landscape/landscape-database/src/provider.rs#L149-L150>) | 导入200不等于运行已生效；验证可导入也不证明下一次启动所有资源可用 |
| MF-05 版本与备份 | init 只接受当前 release version；boot 无 lock 才读取初始化，已有 lock 则跳过。[boot:45–98](</home/vcup/projects/landscape/landscape/src/boot/mod.rs#L45-L98>)。导出依次读取各 repository 并组合 runtime 的 file_config。[export:151–181](</home/vcup/projects/landscape/landscape/src/sys_service/config_service.rs#L151-L181>)。DB导入有数据库事务；DB回滚调用逐 migration 的 transactional runner。[provider:173–220](</home/vcup/projects/landscape/landscape-database/src/provider.rs#L173-L220>)、[rollback:213–220](</home/vcup/projects/landscape/landscape-database/src/rollback.rs#L213-L220>) | 已读导出路径未提供跨 repository 一致快照；逐 migration 可恢复不等于整个版本降级原子，更不是业务插件数据库回滚 |
| MF-06 管理认证与WS | Landscape登录使用常量时间比较、JWT；普通管理走Bearer，WS从query token验证。登录token默认1小时，剩余不足半小时可在普通响应刷新；签名key为进程随机值。[auth:41–49,116–205](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L41-L49>)、[JWT生成与验证](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L116-L205>)、[WS验证:208–235](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L208-L235>)、[login:261–283](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L261-L283>)。路由包含auth、静态UI、Docker tasks、PTY、dump。[main:589–665](</home/vcup/projects/landscape/landscape-webserver/src/main.rs#L589-L665>) | 管理JWT、CA接受关系、插件签名与应用凭证不是同一信任；WS连接成功不证明任务完成 |
| MF-07 dae 配置操作 | GET完整未mask source才返回ETag；PUT缺If-Match先报428，错误类型再报415；含content、If-Match、Idempotency-Key，接受返回202+Location。[handler:81–145](</home/vcup/projects/dae/component/nativeapi/handlers_config.go#L81-L145>)。editor重读、限制可写来源，重复key在副作用前查重；stale返回412；full validate后拒绝API listener变更；持有reload读锁跨`.bak`、原子文件替换、排队，排队失败尝试还原。[editor:628–706](</home/vcup/projects/dae/cmd/config_editor.go#L628-L706>)、[guards:735–813](</home/vcup/projects/dae/cmd/config_editor.go#L735-L813>)、[commit:469–502](</home/vcup/projects/dae/cmd/config_nodes.go#L469-L502>) | 入队失败的文件恢复不等于异步reload所有失败均可自动恢复文件；管理listener变更不是普通热更新 |
| MF-08 dae 操作记录 | store为内存map；queued/running/succeeded/failed；同key不同kind/scope报冲突，准入中的key不提前返回202，入队后发布replay binding。[store:17–61,103–193](</home/vcup/projects/dae/component/nativeapi/operation_store.go#L17-L61>)、[准入](</home/vcup/projects/dae/component/nativeapi/operation_store.go#L103-L193>)。终态受retention/capacity淘汰，未完成不淘汰；查询不存在回404。[prune:313–360](</home/vcup/projects/dae/component/nativeapi/operation_store.go#L313-L360>)、[query:62–89](</home/vcup/projects/dae/component/nativeapi/handlers_operations.go#L62-L89>) | 内存幂等记录不跨进程重启；404不证明旧操作从未执行；请求ID也不是操作ID |
| MF-09 校验与CLI | dae syntax只解析提交文本，full则合并候选并执行完整检查，返回源/行/列diagnostics。[editor:516–625](</home/vcup/projects/dae/cmd/config_editor.go#L516-L625>)。CLI validate复用运行路径的routing、DNS routing和fixed_domain_ttl检查，但不触碰BPF。[validate:25–86](</home/vcup/projects/dae/cmd/validate.go#L25-L86>) | 校验通过不证明内核安装、远端provider或网关连通成功 |
| MF-10 时间同步 | `sync_now`只发送唤醒，disabled时报错；配置更新归time模块。[time handler](</home/vcup/projects/landscape/landscape-webserver/src/system/time_config.rs#L19-L82>)、[time sync:108–145](</home/vcup/projects/landscape/landscape-core/src/time/sync.rs#L108-L145>)。成功NTP查询后每次都调用set_time；threshold只决定action标签；clock_settime失败不记成功，指数退避5至300秒。[action:173–180](</home/vcup/projects/landscape/landscape-core/src/time/sync.rs#L173-L180>)、[loop:319–398](</home/vcup/projects/landscape/landscape-core/src/time/sync.rs#L319-L398>) | `sync_now`200不是时间已同步；不能把`step_threshold_ms`解释成低于阈值不改时钟 |
| MF-11 Geo阶段 | IP/site均有CRUD/batch、cache lookup/detail/search、DAT/snapshot下载、上传/refresh/task/cancel入口。[IP router](</home/vcup/projects/landscape/landscape-webserver/src/geo/ips.rs#L21-L38>)、[site router](</home/vcup/projects/landscape/landscape-webserver/src/geo/sites.rs#L21-L38>)。IP路径raw先持久化，再子进程build snapshot，最后apply；build失败可留新raw，apply失败以日志报告。[pipeline:77–185](</home/vcup/projects/landscape/landscape/src/geo/ip_service/snapshot_pipeline.rs#L77-L185>) | “fetch完成”“snapshot可用”“规则数据已发布”是三个结果；未据IP路径推断site全部格式语义 |
| MF-12 DDNS任务 | 配置ID、WAN link/device与PD来源、zone/provider/TTL/records独立建模；手动sync重复占用报冲突，自动trigger忙时mark pending，finish可继续下一轮；cancel只是token请求。[config:20–159](</home/vcup/projects/landscape/landscape-common/src/ddns/config.rs#L20-L159>)、[registry:35–118,156–172](</home/vcup/projects/landscape/landscape/src/ddns/task_registry.rs#L35-L118>)、[取消](</home/vcup/projects/landscape/landscape/src/ddns/task_registry.rs#L156-L172>)。远端清理由profile+zone+name+family定位，失败留局部runtime；缺profile不删除远端。[cleanup:80–173](</home/vcup/projects/landscape/landscape/src/ddns/job_sync.rs#L80-L173>) | 取消/删除本地配置不证明远端记录消失；一个job的IPv4成功不代表IPv6也成功 |
| MF-13 Docker | 容器run先create再start；start失败返回错误但该路径未删除已创建容器；remove使用force=true、v=false、link=false。[containers:104–129,200–211](</home/vcup/projects/landscape/landscape-webserver/src/docker/mod.rs#L104-L129>)、[remove](</home/vcup/projects/landscape/landscape-webserver/src/docker/mod.rs#L200-L211>)。images有pull/task/delete，networks是inspect入口。[images:16–35,62–68](</home/vcup/projects/landscape/landscape-webserver/src/docker/image.rs#L16-L35>)、[pull](</home/vcup/projects/landscape/landscape-webserver/src/docker/image.rs#L62-L68>)、[networks:12–30](</home/vcup/projects/landscape/landscape-webserver/src/docker/network.rs#L12-L30>) | Docker管理不等于透明流量交接；create/start不是一个远端原子操作；外部Docker集成不允许用其程序源码代替Loimi Rust实现 |

### 1.2 字段、默认与缺省含义

**F**：以下是参考默认，不自动成为Loimi新安装默认。**D**：兼容导入必须携带来源profile；新产品默认或有意差异须显式确定，不能借迁移静默改变行为。

| 输入 | 已核查缺省/验证 | 来源 |
| --- | --- | --- |
| Landscape管理用户/密码、web监听 | loader默认`root/root`，HTTP6300、HTTPS6443、IPv6 unspecified；args帮助地址注释却写`0.0.0.0`。实际bind能力仍需平台验证 | [loader:97–125](</home/vcup/projects/landscape/landscape-common/src/config/loader.rs#L97-L125>)、[args:63–73](</home/vcup/projects/landscape/landscape-common/src/args.rs#L63-L73>) |
| Landscape登录限制 | 5失败/300秒窗口，基础阻塞30秒、上限900秒；map清理阈值4096，不据此宣称严格4096硬上限 | [auth:45–49,79–105](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L45-L49>)、[失败处理](</home/vcup/projects/landscape/landscape-webserver/src/auth/mod.rs#L79-L105>) |
| Landscape导入 | `upload_only=true`；最大16 MiB；version必须与当前release相同 | MF-04/05 |
| Landscape time | enabled=false；服务器为aliyun/cloudflare/pool的123端口；interval3600s、timeout3s、threshold500ms、samples3；执行层把interval/timeout/samples至少归一到1 | [defaults:125–132](</home/vcup/projects/landscape/landscape-common/src/lib.rs#L125-L132>)、[normalize:141–145](</home/vcup/projects/landscape/landscape-core/src/time/sync.rs#L141-L145>) |
| DDNS | job与record enable=true；max_ips_per_record=1；TTL absent是未显式设置，不是0；给定TTL=0、空records/sources、重复source/normalized record会拒绝 | [config:44–159](</home/vcup/projects/landscape/landscape-common/src/ddns/config.rs#L44-L159>) |
| dae管理listener | enabled=false、listen=`127.0.0.1:9527`、anonymous_loopback=false、config_write=false；写配置需要listener secret | [Api:166–189](</home/vcup/projects/dae/config/config.go#L166-L189>) |
| dae认证 | 有secret时Bearer必需；无secret时仅显式anonymous且listener与remote均loopback放行；`/api`允许无凭证公共discovery，错误凭证拒绝 | [auth:15–76](</home/vcup/projects/dae/component/nativeapi/auth.go#L15-L76>) |
| dae候选配置 | 单source上限61440 bytes、候选sources上限16；validation总候选字节也受max_bytes约束；mode必须syntax/full | [editor:33–41](</home/vcup/projects/dae/cmd/config_editor.go#L33-L41>)、[handler:147–197](</home/vcup/projects/dae/component/nativeapi/handlers_config.go#L147-L197>) |
| dae操作记录 | 终态retention默认3600s、replay key预算1024、记录淘汰目标4096；未完成记录不淘汰，所以不是无条件硬封顶；容量淘汰可能早于retention | [provider:21–22](</home/vcup/projects/dae/component/nativeapi/provider.go#L21-L22>)、[store:25–46,313–360](</home/vcup/projects/dae/component/nativeapi/operation_store.go#L25-L46>)、[prune](</home/vcup/projects/dae/component/nativeapi/operation_store.go#L313-L360>) |
| PTY | shell默认bash；尺寸缺失/不可解析归零；输出WS lag被忽略 | [web_pty:24–52](</home/vcup/projects/landscape/landscape-webserver/src/websocket/web_pty.rs#L24-L52>)、[output:114–136](</home/vcup/projects/landscape/landscape-webserver/src/websocket/web_pty.rs#L114-L136>) |

**F（规范）**：[RFC 9110 §13.1.1](https://www.rfc-editor.org/rfc/rfc9110.html#section-13.1.1)要求If-Match使用强比较、在执行方法前检查，条件false不得执行；字段语法允许`*`或entity-tag列表。已取得[官方正文](https://www.rfc-editor.org/rfc/rfc9110.txt)该节。dae已读路径把去引号后的值作为单hash比较，不能据它直接宣称支持规范全部形式。**D**：Loimi HTTP adapter遵守规范；若某管理资源只接受一个精确revision，明确接口限制并拒绝不支持输入，而不是把格式错误解释成有效版本。

## 2. 职责与能力去向

**D**：管理装配拥有管理身份、请求准入、配置来源视图、操作记录和结果展示；领域配置schema、持久化合同/adapter、校验含义、执行顺序、实际状态、幂等性与恢复归目标领域。它们可以同进程，但不能共享`GlobalContext/Client/Policy/Generation`。下表是责任分配，不是为每行新建crate。

| 能力ID与完整入口族 | 语义owner与管理所交付内容 | 明确不归管理装配的状态 |
| --- | --- | --- |
| L-NET/WAN/LAN/IP6/WIFI、L-ROUTE/FW/NAT、D-CAP/HOOK/NS/PATH/MARK/RULE/OFFLOAD | 网络配置/转发owner校验各自配置；资源协调拥有claim、安装步骤和恢复。管理仅组合计划、展示领域revision/观察结果 | NAT/回程、内核writer、设备身份；不能所有apply都转成“重启整个网关” |
| L-DNS-01/02/03、D-DNS-01/02/03 | DNS配置和运行查询归DNS；答案路由投影归网络consumer | 管理不改TTL缓存为业务状态，不拥有投影算法 |
| D-NODE/TRANS/SUB/GROUP | 出口owner负责节点、订阅刷新、group选择/health；管理呈现资源、操作与错误 | 账号映射、出口亲和业务含义 |
| L-DOCKER-01、L-TPROXY-01 | **容器集成module**拥有daemon连接、镜像/容器/网络inspect、pull任务、注册端点和daemon重连；把显式流量交接意图交网络owner，经资源协调安装。保留run_cmd及容器start/stop/remove，不能只剩listener | 容器对象不等于网络flow；镜像/卷/容器内业务数据仍由外部系统或应用负责，不变成核心业务库 |
| L-DDNS-01 | **DDNS发布module**拥有job、各record/family的期望与远端观察、provider请求/重试/cleanup；网络只提供地址来源证据。**DNS provider配置module**拥有provider profile、凭证与校验，供DDNS和证书明确引用 | 不属于递归resolver缓存；job_id不等于一次sync operation_id；provider账号不等于应用账号 |
| L-GEO-01、D-RULE-01的geo消费、D-UNSUP-01 | **规则数据源module**拥有IP/site source、raw/snapshot/cache版本、导入/查询/刷新与取消；网络/DNS owner消费自己的编译投影。CLI fetch/build/inspect、管理lookup/search/DAT/snapshot/upload均保留。dae原`geodata/update` [unsupported路径](</home/vcup/projects/dae/component/nativeapi/server.go#L553-L560>)不能伪装为已支持 | 下载状态不是网络安装epoch；不将geo解释塞进全局规则上下文 |
| L-OPS-01 time | **系统时间module**拥有NTP配置、来源、样本、设置时钟结果与backoff；管理只发update/sync_now与查询；诊断消费时钟关联证据 | UI timezone不是系统时钟；time配置更新不重建网络对象 |
| L-CERT-01 | **TLS/证书owner**拥有ACME账户、provider引用、签发/续期/撤销、密钥和证书材料发布；管理转交命令和显示各阶段。参考schema默认Http challenge但issue路径只支持DNS-01，见[默认](</home/vcup/projects/landscape/landscape-common/src/cert/order.rs#L8-L36>)与[拒绝分支](</home/vcup/projects/landscape/landscape/src/cert/order_service.rs#L730-L734>) | 管理不把Processing等同旧材料失效；活跃证书与签发操作状态分离，由[TLS设计](<../tls/design.md>)负责；无CA也不改变设备拓扑或接入权 |
| L-GW-01 | HTTP反向代理owner负责listener/rule/backend/streaming/WS；管理保留status/restart/config/rules操作 | 反向代理不是自动MITM；不因可选应用HTTP关闭而删除原产品能力 |
| L-OBS-01、D-OBS-01、D-CLI-01 trace/sysdump/pprof | [诊断owner](<../diagnostics/design.md>)负责指标、日志、事件、录制、profile与受控复现；管理负责认证、配置和用户发起的operation | 计数不是业务账目；观察证据不拥有对象寿命 |
| L-OPS-01备份/DB/config、D-CFG/RELOAD/CLI、D-API/UI/UNSUP、L-UI-01 | 管理装配与各owner共同提供validate、import/export、schema迁移/恢复、reload/suspend/resume、CLI输出、认证、UI偏好、OpenAPI、PTY及能力发现。Rust实现UI与CLI，保留等价功能，不复制TS/Go产品代码 | 普通配置保存不暗示schema迁移；PTY是显式系统管理能力，不是插件sandbox，也不由诊断自动执行 |

**D**：证书、DNS provider、订阅等专用module只接收所需引用及具名结果；没有传入所有store的万能context。业务插件的credential/subject/usage和业务保存仍归插件。通用Rust库缺陷优先更新上游；Loimi保留装配合同及领域翻译，不私有复制上游通用框架。

## 3. 深module的interface与数据合同

**D**：管理module的外部seam有三类调用；它们隐藏版本比对、操作追踪、重连和部分结果呈现。下列为语义，不冻结Rust trait或万能命令ABI。

| Interface | 输入与输出 | 顺序/失败/成本合同 |
| --- | --- | --- |
| `plan(change, expected_revisions)` | owner定义的typed变更及目标；返回候选摘要、领域校验、依赖步骤、各自expected revision、生效方式与不可逆点 | 不执行apply/外部副作用。依赖解析或读取必要文件要声明；“syntax有效”与“领域可执行”分别返回。计划有有效期与前置条件，不保证稍后可执行 |
| `execute(plan_or_owned_command, operation_key)` | 已认证的请求、相同语义输入摘要；返回receipt和状态查询引用 | apply时再次核前置条件；并发只串行化相同owner/资源，独立目标可并行。远端请求、内核执行、插件迁移不在一个事务中 |
| `inspect(query_or_operation)` | 配置来源/有效值/运行状态/能力/operation查询或有水位订阅；返回所属模型的只读结果 | 订阅断线可过期；补snapshot再续接。诊断或任务事件不替代权威operation查询。UI、CLI与HTTP adapter跨同一个seam |

**D：关键数据不能合并。**

| 记录 | 必需含义 |
| --- | --- |
| 配置读取结果 | `owner, target, source_kind, source_revision, explicit_values, resolved_values, resolution_origin`；未给值、显式false/0、继承、masked secret、读取失败分开。UI不能将masked值保存回去当真实凭证 |
| 候选计划 | `owner_schema, normalized_input_digest, dependencies, expected_revisions, apply_mode(live/new_work/pause_drain/handoff), steps, irreversible_points`；摘要覆盖会改变含义的输入与前置revision，不是hash一段展示文本；秘密引用还须绑定不透明版本/受保护指纹并纳入CAS与授权，plan后轮换须重新plan，inspect仍只显示masked引用。参考行为或迁移导入可另标 `restart_required/import_on_boot`，但任一已交付 module/能力的启停若只有这两种路径，必须判为未满足热开关要求 |
| 操作标识 | `installation_id / operation_owner / opaque_operation_id`是记录身份；request_id标识一次传输请求；幂等key标识某个作用域中的重复意图。可关联，不能代用 |
| 操作receipt | 已受理/是否持久可查、保留策略及预计过期、每owner目标与步骤、旧/期望/观察revision、效果证据、warning/error、补偿和恢复事项。终态不是唯一一个success bool |
| 执行结果 | 配置持久化状态与运行效果分别报告；`applied_revision`只在owner确认后赋值；无法观察为unknown，尚未执行为not_started，明确无需执行为not_applicable |
| 能力描述 | schema、稳定能力ID/作用域、支持的method/动作/模式、依赖与资源claim、`live/new_work/pause_drain/handoff`热切换路径、可查询期限、可取消阶段、需要的外部daemon/数据源。unsupported、配置disabled、暂时unavailable分别表示；参考的restart-only行为可作迁移说明，不是Loimi能力开关的合格实现 |

**D：管理身份只用于本次入口操作归属。** 不从它推导网络设备或应用主体。兼容adapter保留参考认证行为的可观察合同；Loimi原生新安装不默默采用`root/root`或开放地址。引导方案由 [UI 引导](../../ui/bootstrap.md) 给出：单管理员、一次性 bootstrap token 只用于首次建号、不自动登录、可选 TOTP/恢复码；浏览器使用服务端会话 cookie + CSRF，管理令牌保留为 Bearer 的 CLI/break-glass 凭据。读取/错误/日志不得因query token、source path或provider credential泄露而改变默认隐私预期；这属于管理接口和诊断输出，不构成强制插件权限系统。

## 4. 正常端到端流程

### 4.1 单领域配置更新

**D**：以metric配置为代表，顺序与MF-02/03的有益结构一致，但增加完整结果：

1. UI/CLI读取持久配置revision、effective配置与实际后端状态，不从一个`mode`推断三者相同。
2. 调用owner校验候选（如容量范围），生成计划，说明是否切换引擎、是否中断观察和可能丢失的尾部。
3. `execute`核管理身份、幂等key和输入摘要；创建可查询operation。重复同key同输入返回原receipt，不能重新apply；异输入冲突。
4. owner在自身串行区内再次比较revision，持久化配置并返回耐久性证据；管理记录`persisted`，不显示`applied`。
5. metric owner切换/重建所需后端、更新producer sender并观测实际模式；确认后报告applied。观察空窗/回退是显式warning，不抹去配置成功。
6. UI获取最终receipt及effective snapshot。计数器/采样数据不随管理operation成为业务账目。
7. 后续观察发生漂移时，所属owner重新observe/plan/reconcile；管理关联新的恢复operation并展示差异。已完成receipt是当时结果，不保证永久一致；网络内核资源的reconcile由资源owner执行，不由管理重解释网络规则。

### 4.2 备份导入与启动恢复

**D**：导出manifest列产品版本、每owner schema/revision、包含/排除对象、秘密材料是否完整及一致性级别。若不能取跨owner一致快照，返回revision集合并标注区间快照，不能宣称“一时刻全机备份”。配置与业务数据分开；插件可提供自己的备份/迁移合同，不由管理设施决定业务保存。

导入先完成格式、版本、引用及秘密完整性验证。兼容Landscape模式分别提供：仅验证；保存为下次启动导入。receipt明确`persisted_for_boot`及当前active revision不变。当前生效导入如作为Loimi新增能力，必须独立声明依赖步骤、停接范围、备份和恢复，不复用原200假装已有能力。

启动读取操作账本与各owner实际状态，逐项对账：配置已保存但未apply的可幂等计划由owner重做；外部请求可能已执行却未记结果的先查询；不可确认的保留unknown。数据库schema迁移归该store owner，记录已完成migration，不跨内核或插件业务库作总回滚。备份存在不证明可恢复，未来必须演练恢复与重启后重查询。

### 4.3 DDNS、Geo与Docker的正常异步操作

**D**：DDNS地址变化→network提供带来源/有效性的地址证据→DDNS确定各record/family期望→查询provider现状→执行必要更新→再观察并记录成功。中途再来地址变化合并为pending工作，不盲并发发布；“trigger accepted”只说明启动/合并意图。provider超时需要查询现状后重试，不把本地cancel当远端撤销。

Geo fetch/build/apply分别返回产物与状态；source raw摘要、snapshot schema/摘要、consumer加载revision各自记录。新raw成功、build失败时保留可重建输入和旧生效snapshot；重试从可验证阶段继续，不必重复下载，更不能宣称规则已更新。

Docker创建后以实际容器ID继续start；start失败保留`created=true, started=false`和对象定位；重试先inspect同一对象，不能按名称盲创建第二个容器。daemon事件重连后用inspect重建清单；透明注册是否安装成功另由网络owner回答。

## 5. 配置状态、执行状态与并发

**D**：operation phase只是导航，效果向量才是事实；不存在可包住所有领域的线性“保存成功”。

| 当前阶段/事件 | 下一状态与记录 | 允许的恢复 |
| --- | --- | --- |
| 未受理，语法/权限/前置revision失败 | rejected；效果not_started | 调整输入或重读revision；不用新key规避同目标冲突 |
| 校验完成，持久operation准入成功 | accepted；公布可查范围 | 同key重查；发送方超时不能取消后台效果的事实 |
| 保存成功、apply尚未完成 | persisted + pending/running | 只重试owner声明幂等的步骤；等待、取消请求或重启对账 |
| owner确认全部要求效果 | completed，含applied revision及warnings | UI显示生效；可选profile失败不等于网络reload失败，但必须单独显示 |
| apply失败，补偿成功 | failed + compensated，列最终保存/运行revision | 新变更前重读；“曾经发送过”不能因补偿抹去 |
| apply或补偿部分失败 | needs_recovery，保留已知效果与owner恢复项 | 不覆写成总失败；仅串行化受影响目标，不冻结无关模型 |
| 请求取消/截止时间到 | cancel_requested或deadline_exceeded；执行结果可仍running/unknown | 等owner确认停点；非合作native或远端操作不能强制当未执行 |
| 重启/operation记录过期/远端结果不明 | unknown或record_expired；说明可查询覆盖与现有资源证据 | 查询各owner、比对输入/资源；缺证据不能自动重做非幂等动作 |

**D：作用域与保留。** 幂等key的命名空间为installation与管理调用者；key首次准入后绑定领域owner、目标、操作种类及完整语义输入摘要。同一命名空间重用key但绑定不同则冲突；不同调用者不能借相同key读到对方结果。跨owner子操作使用各自返回的ID，不继承一个全局执行版本。管理写操作在首个副作用前保存最小operation账本（输入摘要、目标、预期版本、执行阶段、owner引用），不保存无关业务正文。receipt说明是否可跨重启查询、保留时间/容量和淘汰策略；Loimi数值未定，不借dae常量冒充决定。未完成操作不能因环形日志淘汰而丢失恢复责任；预算用准入拒绝/背压兑现。已完成replay窗口结束后返回明确覆盖信息；即使只剩unknown，也不能把记录消失变成“安全重试”。

**D：执行与记录间仍有裂隙。** 操作账本不是exactly-once魔法：效果已发生但完成记录未写入时，必须由owner查验资源、对端去重令牌或幂等语义恢复；无此证据只报告结果未知。管理客户端对unknown先query/inspect，不自动换key重发。所有owner确认都保留其来源revision；一域修改不使其他域revision同步增长。

**D：计划与并发。** 每个owner核自己的revision、资源前置条件和外部状态；跨域计划列依赖DAG和补偿，不持一个全产品大锁。保存和运行应用若需同目标串行化，由该owner锁/调度实现。读取后存在外部变更时拒绝陈旧计划；hash相同不证明外部资源身份相同。管理事件只是失效提示，gap后需snapshot而不是补造“完成”。

**D：文件热重载不是第二条隐式控制面。** watcher 只发现 add/change/unlink 并请求重新读取、组合和 `plan/execute`；相同 owner/资源的文件刷新、UI/CLI/API 写入和外部 adapter 交接进入同一串行/CAS 路径。重复事件可合并，但合并后必须读取最新完整来源；事件间隙、半写文件、非法候选和刷新失败保留当前非破坏旧运行代并报告。watcher 自身可经管理入口热停/再启；关闭 watcher 后文件编辑不再自动应用，但其他已启用的管理入口仍可执行新候选。任何停用组合都必须保留至少一个可热恢复配置输入，或明确拒绝关闭最后一个入口；不得让用户只有重启进程才能撤销一次已成功的开关操作。完整控制面反例见[运行组合设计](../../runtime-composition.md)。

## 6. 验收向量（设计，均未执行）

每项以相同interface覆盖正常、竞争和恢复；不靠检查内部变量代替调用者可见结果。原能力ID保留，编号`MG-*`仅为本模型向量。

| 向量 | 输入/前态 → 可观察预期 | 映射 |
| --- | --- | --- |
| MG-01 正常保存应用 | 合法metric候选+当前revision+新key → 一次持久化、一次引擎应用、receipt含两个成功与effective backend；UI/CLI结果同义 | L-OPS-01、L-OBS-01 |
| MG-02 并发CAS | 两操作者读r0后修改同section；A已发布r1 → B旧revision拒绝，无B副作用；其他独立section不因数值相同被误判同域 | L-OPS-01、D-CFG-01 |
| MG-03 幂等重发 | 首请求已排队但响应丢失；同key同摘要重发 → 同operation，不重复保存/apply；同key异输入或异目标 → conflict | D-API-01、D-CFG-01 |
| MG-04 保存/运行/补偿分裂 | 新配置已落盘，apply失败且文件回滚再次失败 → receipt保留实际保存revision、旧/未知引擎状态、恢复事项；不得显示“未修改” | L-OPS-01、D-RELOAD-01 |
| MG-05 init导入 | 同版本合法init默认上传 → validation成功、当前配置不变；显式写入 → persisted_for_boot；重启前仍显示旧active；异版本拒绝 | L-OPS-01 |
| MG-06 unknown恢复 | 效果发生后进程退出、终态未落账；旧operation查询 → 可查账本恢复或unknown；以资源证据核验，不因404/过期新建远端对象 | D-API-01、L-OPS-01 |
| MG-07 Docker部分完成 | create成功而start失败 → 返回实际容器引用及created/not_started；恢复inspect并start同对象，不声称create回滚或删除卷 | L-DOCKER-01 |
| MG-08 DDNS合并与取消 | sync运行中地址两次变化+cancel → 手动重复按合同冲突，自动触发合并；远端成功/未知按record/family保留；cancel不伪称删除远端 | L-DDNS-01 |
| MG-09 Geo分阶段 | fetch成功但snapshot格式/转换失败 → raw产物可追踪、旧已发布数据不误标新；修复后从验证/构建继续，consumer应用单独确认 | L-GEO-01 |
| MG-10 时间命令与效果 | enabled=false时sync_now拒绝；enabled后查询成功但set_time失败 → accepted与clock error分报，不更新成功证据；UI timezone变化不改变时钟 | L-OPS-01 |
| MG-11 事件lag/reconnect | Docker任务WS lag或断连 → gap/coverage unknown可见，随后query task/inspect重建；不从漏掉终态推断任务仍运行或已完成 | L-UI-01、L-DOCKER-01 |
| MG-12 参考restart-only与unsupported | 导入/差分修改dae式管理listener时，报告参考的restart_required；请求未支持能力则报告unsupported，API禁用与功能不存在分开。另对任一Loimi能力执行启用→停用→再启用：若实现只给restart/import_on_boot，则热开关验收失败，不得借本向量豁免 | D-API-01、D-UNSUP-01、D-RELOAD-01 |
| MG-13 非原子备份 | 导出途中另一个owner变更 → manifest注明revision集合/非同点快照或重试取一致导出；不把混合快照宣称可原子恢复 | L-OPS-01 |
| MG-14 证书续期展示 | 旧有效材料仍可用且签发操作Processing → 管理分别显示active与issuance，不将处理中改为“所有TLS已停”；TLS owner决定发布/过期/撤销 | L-CERT-01、L-GW-01 |

## 7. 未闭合项与后续证据

**U**：以上代表链路已下钻，但不是所有endpoint/field parity完成。仍需逐leaf核查Docker run_cmd参数/注册协议与daemon版本、全部DNS provider/错误分类/TTL约束、site格式与geo cache事务、UI每页/locale/主题、全部CLI兼容输出、DB migration runner及schema降级保证、init导出跨表一致性、文件rename后目录耐久性、认证轮换/WS会话撤销和host/origin保护的完整组合。不得因列U删除这些能力。

**U**：Loimi管理引导认证、operation持久格式及保留预算、跨owner备份一致性级别和导入迁移格式尚未锁定；默认值、性能和崩溃恢复需探针/差分证据。所有Loimi自有源码包含UI/eBPF必须Rust；外部集成单列许可及支持范围；通用缺口上游优先。无强制sandbox前提，无业务数据集中到core的提案。

**D：删除测试。** 去掉管理module后，认证后多个adapter会重复实现CAS、操作去重、保存/运行分报与恢复呈现，因此它有Depth；删掉某领域owner却要求管理还能解释其规则，则是越责。正常网关无需CA/HTTP应用插件，管理功能仍完整；诊断停止也不改变配置owner及业务存储归属。
