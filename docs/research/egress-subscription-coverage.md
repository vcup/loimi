# Loimi 订阅（subscription / provider）能力现状与设计覆盖度

研究日期：2026-12-11（Asia/Tokyo）。**事实基线**：dae 只读 checkout `/home/vcup/projects/dae`，HEAD `460cec77f4365abfd9ea6fae04b66466dd4861cb`（`git status --porcelain` 空）；Loimi 侧读 `1bd4c0a6e7409fc5040a7113b99bef2597dc2437` 的 `docs/` 与 `crates/`（工作树有 `CHANGELOG.md`/`Cargo.*`/`README.md`/`ROADMAP.md` 的未提交改动，不涉及本文引用的任何文件）。本文**只读**源码与文档：不运行 dae、不编译、不抓包、未执行任何探针，不改代码、不改 `docs/research/` 以外文件。

**调研问题**：用户期待"从订阅获取节点，支持多种多样的订阅，且不是简单刮削节点了事"。要回答两件可判定的事：

1. Loimi 设计文档是否覆盖"支持多种订阅格式"；
2. 设计是否超出"简单刮削节点"，即获取、解析、验证、缓存、刷新、失败回退、增量、身份、生命周期这些**订阅完整语义**是否被处理。

---

## 0. 范围、证据规则与前提核查

### 0.1 本文定位

沿用本目录既有约定：参考源码是**需求库与反例库**，不是实现模板。"dae 这样写"不构成"Loimi 应这样"的理由；每条 dae 行为都要回答"照搬 / 按规范修正 / 作为显式兼容选项 / 新增语义 / 明确不支持"之一。本文只做**覆盖度判定**，不替 owner 定实现方案。

### 0.2 证据级别

| 标记 | 含义 | 使用限制 |
| --- | --- | --- |
| **P** | 本文作者已直接读该 commit 的这段源码/文档原文，并核对行号 | 只表示"代码/文档这样写"，**不表示已运行、不表示符合规范或已验证** |
| **S** | 二手：来自该仓库的测试断言、代码注释、依赖声明，或从可读部分推出的实现事实 | 不作行为证据；与 P 冲突时以 P 为准 |
| **U** | 未闭合：必须写清缺什么、为什么本轮拿不到 | 不得当作"不支持"或"已支持" |

**本文没有任何运行证据**（未执行 `go test`、未起 dae、未抓包）。凡涉及"实际表现"处一律降级为 S 或 U。

### 0.3 对任务前提的核查（两条需更正）

| # | 前提 | 核查结果 |
| --- | --- | --- |
| 1 | `crates/loimi-core/src/` 无 subscription/provider 模块；`config.rs` grep 无命中 | **成立**。`crates/loimi-core/src/` 只有 `config.rs, dns.rs, error.rs, lan/, lib.rs, network_config{,.rs}, network.rs, observation.rs, status.rs`；对 `config.rs` 搜 `subscription|provider` 零命中。`crates/loimi` 亦无。全仓 `crates/` 搜 `subscription|provider` 零命中 [P] |
| 2 | `docs/models/egress/design.md` 有 §1.4"订阅与最后可用内容"，**约 6 段** | **不成立（更正为 2 段正文）**。§1.4 标题在 [design.md:41](/home/vcup/projects/loimi/docs/models/egress/design.md#L41)，正文只有 `**F7.**` 一段（L43）与 `**D.**` 一段（L45），合计 5 行即进入 §1.5（L47）。按"段"计是 **2 段**，按行计 **5 行（含标题）** [P] |
| 3 | 全仓 `订阅\|subscription` 在 `docs/` 下命中很少，且多在 `research/` 里 | **部分不成立（更正）**。**统计口径：排除本文自身**（本文含"订阅"143 次、"subscription"151 次，会把任何全仓计数推翻）。排除后：`订阅` 在 `docs/` 共 **82** 次——`research/` 24、`ui/` 25、`models/` 25、根目录 7、`product/` 1；英文 `subscription` 共 **24** 次——`research/` 12、`models/` 7、`ui/` 3、根目录 2、`product/` 0、`adr/` **0**。所以 **"多在 research"不成立**（ui+models 合计 32 > research 24）。正确的表述是：**命中数不算少，但绝大多数是无关语义**——事件订阅、reactive"每行订阅"、DNS 的 `sub()`/`subnode()` 解析角色、MQTT 会话订阅——真正指"节点订阅来源"的命中只有：`models/egress/design.md` 7 处、`models/egress/GLOSSARY.md` 1 处、`capability-matrix.md` 1 行、`ui/view-inventory.md`（V-20 段）、`ui/requirements-mined.md` R-139、`docs/design.md` 1 行、`model-map.md` 1 行、`product/v0.3.0-release-record.md` 1 行（"出口选择与节点/订阅/健康**全部未实现**"），而 **`requirements.md` 是 0 处** [P] |

第 3 条的更正会影响结论强度：不是"文档没提订阅"，而是**"提了，但只提在出口模型的 2 段里，没有进入需求层，也没有进入产品实现层"**。这个区分决定了缺口分类（见 §6）。

### 0.4 范围

覆盖：dae `common/subscription/`、`cmd/run_controlplane.go`、`cmd/nativeapi_*`、`component/nativeapi/{provider,handlers_runtime,handlers}.go`、`component/outbound/{filter.go,dialer/*}`、`config/*`、`docs/en/configuration/api.md`；Loimi `docs/models/egress/*`、`capability-matrix.md`、`requirements.md`、`acceptance.md`、`docs/ui/*`、`docs/design.md`、`model-map.md`、`docs/adr/`、`crates/`。

不在范围：`outbound` 依赖 fork 的逐协议实现（源码不可得，见 §2.1 末尾的 U）、Landscape 的节点能力（不在本能力 ID 内）。

---

## 1. 订阅能力对照表

这是全文的索引；每条断言的源码行在 §2–§3 展开。

| # | 能力维度 | dae 实现（一手源码） | Loimi 设计覆盖 | 缺口分类 |
| --- | --- | --- | --- | --- |
| 1 | 订阅格式**清单**（要支持哪几种） | 实际 2 条解析路径：SIP008 JSON、base64/分享链接文本。**无清单文档**；接受形状只看 `scheme://`，具体协议靠 dialer 注册表 [subscription.go:48-150](/home/vcup/projects/dae/common/subscription/subscription.go#L48-L150) | 只有一句"解析 SIP008 或 base64/分享链接形状"，**不枚举**任何格式、scheme、SIP008 版本或子集 | **C** 完全没提（清单） |
| 2 | 分享链接 scheme 覆盖 | 注册 11 个 dialer 包（anytls/http/hysteria2/juicity/naive/ss/ssr/socks/trojan/tuic/v2ray）[outbound.go:9-20](/home/vcup/projects/dae/component/outbound/outbound.go#L9-L20)；API 写入侧另有 12 scheme 白名单 [api.md:273-275](/home/vcup/projects/dae/docs/en/configuration/api.md#L273-L275) | 仅在 D-NODE-01 行要求"不是主协议名字可识别即完成"，**订阅侧无一 scheme 承诺** | **C**（订阅格式维度缺席） |
| 3 | 格式扩展机制（用户自己加一种） | 无。解析函数硬编码两分支 [subscription.go:359-369](/home/vcup/projects/dae/common/subscription/subscription.go#L359-L369) | 无。插件设计有 codec/slot 概念但**没有订阅解析器 seam** | **C** |
| 4 | 验收标准："解析成功"如何定义 | 两套不一致：订阅路径 = "能构造 dialer 即可" [filter.go:186-192](/home/vcup/projects/dae/component/outbound/filter.go#L186-L192)；API 写入路径 = "dialer + host:port 合法" [config_nodes.go:69-104](/home/vcup/projects/dae/cmd/config_nodes.go#L69-L104) | **未定义**。§1.4 只说"解析成功数/拒绝数"要分报，没说成功判据 | **B** 一句话不可验收 |
| 5 | 获取：2xx 检查 | 有，非 2xx 即失败刷新 [subscription.go:351-353](/home/vcup/projects/dae/common/subscription/subscription.go#L351-L353) | 有（F7 明写"检查 2xx"） | **A** |
| 6 | 获取：读取上限 | 10 MiB `io.LimitReader` [subscription.go:354](/home/vcup/projects/dae/common/subscription/subscription.go#L354) | 有（F7 "限制读取量为 10 MiB"） | **A** |
| 7 | 获取：UA 协商（服务端按 UA 返回不同格式） | 伪装 `dae/x (like v2rayA/1.0 WebRequestHelper) (like v2rayN/1.0 ...)` [subscription.go:345](/home/vcup/projects/dae/common/subscription/subscription.go#L345) [P]。**"服务端按 UA 返回不同格式"是订阅生态的通行做法，本文未取得 dae 对此的说明或测试**，属 [U] | **完全未提**。若确实存在"同一 URL 给不同 UA 不同格式"，则 Loimi 的格式覆盖必须以 UA 为维度，而非仅以 payload 形状为维度 | **C**（[U] 该机制的存在性，[P] Loimi 未提） |
| 8 | 获取：超时 / 并发 / 前置网络等待 | 30 s HTTP 超时、并发 4、启动前网络探测（可关）[run_controlplane.go:340-341](/home/vcup/projects/dae/cmd/run_controlplane.go#L340-L341)、[run_controlplane.go:364](/home/vcup/projects/dae/cmd/run_controlplane.go#L364)、[run_controlplane.go:293-323](/home/vcup/projects/dae/cmd/run_controlplane.go#L293-L323) | 只有预算一句"provider 抓取字节/解析节点数"（§6） | **B**（有维度、无值、无失败语义） |
| 9 | 条件获取（ETag/If-None-Match/Last-Modified/304） | **无**。`fetchSubscription` 只设 UA，不读/不存任何缓存头 [subscription.go:340-355](/home/vcup/projects/dae/common/subscription/subscription.go#L340-L355) | **完全未提** | **C**（属"增量"语义，见 #15） |
| 10 | `file://` 分支（路径/权限/目录拒绝） | 完全实现：拒绝绝对路径、`filepath.Join` 后 `EnsureFileInSubDir` 防逃逸、拒绝目录、`mode&0037>0` 拒绝（要求 0640/0600）、`@` 指令行**读取后丢弃且明确"not support yet"** [subscription.go:152-198](/home/vcup/projects/dae/common/subscription/subscription.go#L152-L198)、[utils.go:228-243](/home/vcup/projects/dae/common/utils.go#L228-L243) | F7 一句"file 分支先检查路径/权限"；§7 U 行列出"文件路径安全"为未闭合 leaf [design.md:216](/home/vcup/projects/loimi/docs/models/egress/design.md#L216) | **A/B**（方向对、无具体拒绝条件与错误码） |
| 11 | provider 身份：tag / 无 tag | tag 即 key；无 tag 则 `sub_`+sha256(规范化 URL)[:8] [subscription.go:312-320](/home/vcup/projects/dae/common/subscription/subscription.go#L312-L320)；对 API 再哈希成 `p_`+sha256[:8]，inline 固定 `p_inline` [nativeapi_providers.go:28](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L28)、[:90-96](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L90-L96) | 有（F7 完整照录该规则）；D 段要求"Provider identity / fetch attempt / content revision / node identity / group membership 分开" | **A**（规则有，**字段与接口未定义**） |
| 12 | **tag 冲突**（两个订阅同 tag） | **无任何校验**。`StringListParser` 只 append [parser.go:17-35](/home/vcup/projects/dae/config/parser.go#L17-L35)；同 tag → 同 ProviderKey → 节点被 append 合并、缓存同文件后写覆盖 [run_controlplane.go:373](/home/vcup/projects/dae/cmd/run_controlplane.go#L373)、[:390](/home/vcup/projects/dae/cmd/run_controlplane.go#L390) | 仅在 §7 U 行写"tag 冲突/排序/去重"待细查 | **B**（点名了、无判据） |
| 13 | 节点身份：稳定 ID 与"同名不同凭据" | `n_`+sha256(link)[:12]，**由链接派生** [nativeapi_groups.go:110-117](/home/vcup/projects/dae/cmd/nativeapi_groups.go#L110-L117)；同一链接被两个订阅提供 → 视为同一节点并合并组归属 [nativeapi_nodes.go:480-486](/home/vcup/projects/dae/cmd/nativeapi_nodes.go#L480-L486) | D 段"可读名称不是身份；同名不同凭据是不同运输配置" + EG-06 | **A**（语义有，**稳定性/跨刷新不变性无合同**） |
| 14 | 缓存：载体、写时机、失败回退 | `persist.d/<key>.sub`，原样 payload，0600/目录 0700 [subscription.go:265](/home/vcup/projects/dae/common/subscription/subscription.go#L265)、[:372-377](/home/vcup/projects/dae/common/subscription/subscription.go#L372-L377)；**只有链接变成 dialer 后才写**（Resolve 自己不写）[subscription.go:268-280](/home/vcup/projects/dae/common/subscription/subscription.go#L268-L280)、[:379-384](/home/vcup/projects/dae/common/subscription/subscription.go#L379-L384)；失败读缓存并标 `CacheFallback` [subscription.go:288-296](/home/vcup/projects/dae/common/subscription/subscription.go#L288-L296) | F7 覆盖"新 payload 只有转换为可用 dialer 后才写缓存；全部链接不可解析时保留旧缓存；缓存写失败不抹掉当前节点"；§4.1 表有 `ServingStale` | **A**（语义最完整的一段；**格式/版本/迁移仍缺**） |
| 15 | 增量：条件获取、diff、节点身份跨刷新 | 无（无 304、无 diff；身份靠 link 哈希，**天然稳定**） | **"增量"在 egress design 中 0 次命中**；无 diff/无"刷新后同一节点身份不变"合同 | **C** |
| 16 | 部分失败呈现 | 丢弃不可解析链接并计数：`noteParseFailure` 按 tag 累计、汇总告警 [filter.go:90-151](/home/vcup/projects/dae/component/outbound/filter.go#L90-L151)；`NodeParseReport{Links,Parsed}` 供门禁用 [filter.go:201-226](/home/vcup/projects/dae/component/outbound/filter.go#L201-L226) | D 段要求"解析成功数/拒绝数"；§4.1 表 `Prepared`"记录成功/拒绝链接"；EG-04 | **B**（有"数"的义务，**无逐链接原因、无字段、无验收**） |
| 17 | 零节点语义 | 解析 0 节点即错误 [subscription.go:365-367](/home/vcup/projects/dae/common/subscription/subscription.go#L365-L367)；reload 时"全部订阅失败且 0 节点"拒绝换代 [run_controlplane.go:450-452](/home/vcup/projects/dae/cmd/run_controlplane.go#L450-L452)；"成功但空"与"硬失败"分开（`resolvingfailed` 只在硬错时置位）[run_controlplane.go:375-379](/home/vcup/projects/dae/cmd/run_controlplane.go#L375-L379) | D 段"删除 provider、刷新失败、收到空列表是不同操作"；EG-04 | **A**（语义完整，**验收向量只覆盖登录页一种形状**） |
| 18 | 分层报告（获取≠解析≠可用≠发布≠持久化） | **有雏形但无对外合同**：日志分条、`NodeParseReport`、`subscriptionHealth` 只记"成功/最后错误"两态 [nativeapi_providers.go:36-85](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L36-L85) | D 段明确列出 6 层且"不能用一个 success bool 覆盖"；§4.1 状态表 | **A**（这是 Loimi **明显强于 dae** 的一处）；**但无类型/无字段 → 实现层仍 B** |
| 19 | 刷新触发 | **仅两道**：进程启动/配置 reload（SIGUSR1）时全量抓取 [run.go:588-596](/home/vcup/projects/dae/cmd/run.go#L588-L596)、API `POST /providers/{id}/refresh`（内部就是排队一次全量 reload）[handlers_runtime.go:262-282](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L262-L282)、[nativeapi_nodes_manage.go:152-195](/home/vcup/projects/dae/cmd/nativeapi_nodes_manage.go#L152-L195)。**无定时刷新、无退避、无单订阅刷新** | §2 `configure` 有"带 revision 的命令"；§4.1 有 `Fetching`；UI V-20 写"按刷新（手动或定时）" | **B/C**（定时=**C**；手动=**B**） |
| 20 | 刷新失败重试 | 无。失败即回退缓存，下次机会是"下一次 reload" | 未提 | **C** |
| 21 | 管理面：订阅 CRUD | **无**。`POST /providers` → 404 `capability_not_supported`；`DELETE/PUT/PATCH /providers/{id}` → 404 [handlers_runtime.go:177-181](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L177-L181)、[:218-222](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L218-L222)；增删改只能整文件替换 `config.d/subscription.dae`（需 managed 六文件布局 + If-Match + 全量校验）[config_layout.go:19](/home/vcup/projects/dae/cmd/config_layout.go#L19)、[config_editor.go:650-700](/home/vcup/projects/dae/cmd/config_editor.go#L650-L700) | §2 `configure` 一句"包含 provider/node/group 配置"；UI V-20 主行动"刷新一次订阅，或换一个 provider" | **B**（有 owner 归属、无字段/校验/冲突合同） |
| 22 | 订阅元数据：流量 / 到期 / 更新间隔 | **未解析** `subscription-userinfo` / `profile-update-interval` 响应头；`Provider.ExpiresAt`/`Traffic` 字段存在但**永为 nil** [types.go:397-415](/home/vcup/projects/dae/component/nativeapi/types.go#L397-L415)、[nativeapi_providers.go:165-198](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L165-L198) | **完全未提**（egress design 中"到期"只出现在亲和 TTL 语境） | **C** |
| 23 | 令牌/凭据不外泄 | `RedactURL` + `RedactInlineURLs`，错误文本与日志都脱敏 [redact.go:41-61](/home/vcup/projects/dae/common/redact.go#L41-L61)、[subscription.go:239-241](/home/vcup/projects/dae/common/subscription/subscription.go#L239-L241)、[:283](/home/vcup/projects/dae/common/subscription/subscription.go#L283) | §2 L81 与 §6 诊断段"诊断输出不含 URI userinfo/订阅令牌" | **A** |
| 24 | 多 provider 合并时的顺序与优先级 | 有确定性顺序（provider key 排序，inline 空 key 最前）[filter.go:170-176](/home/vcup/projects/dae/component/outbound/filter.go#L170-L176)；`subtag()` 过滤按 tag；同名节点在 API 层全局唯一（仅约束 inline 写入）[config_nodes.go:556-578](/home/vcup/projects/dae/cmd/config_nodes.go#L556-L578) | §7 U 行"排序/去重"待细查；**无优先级合同** | **B** |
| 25 | 一个 provider 失败不影响其他 | 并发独立 goroutine + 每订阅独立回退 [run_controlplane.go:345-368](/home/vcup/projects/dae/cmd/run_controlplane.go#L345-L368)；§4.1 表"现有其他来源不动" | §4.1 表 `Fetching`→"现有其他来源不动"；§6"不得让一个失败 provider 占满全部工作" | **A** |
| 26 | 现状：Loimi 有无实现 | — | `crates/` 零命中；`docs/product/` 三个 release 记录 **0 次**提到订阅；当前实现只有 config/DNS/LAN/network | **现状 = 零实现**（设计态） |

---

## 2. dae 一手源码：订阅到底做了什么

### 2.1 解析层：两条路径、两种格式，没有第三种

`resolveSubscriptionNodes` 是唯一入口，结构是"先试 SIP008，失败再试 base64/分享链接，出 0 个节点就报错"：

```go
nodes, err := ResolveSubscriptionAsSIP008(log, b)
if err != nil { nodes = ResolveSubscriptionAsBase64(log, b) }
if len(nodes) == 0 { return nil, fmt.Errorf("subscription resolved to 0 nodes") }
```

[subscription.go:359-369](/home/vcup/projects/dae/common/subscription/subscription.go#L359-L369) [P]

**格式 A：SIP008**（[subscription.go:30-46](/home/vcup/projects/dae/common/subscription/subscription.go#L30-L46)、[:119-150](/home/vcup/projects/dae/common/subscription/subscription.go#L119-L150)）[P]

- 结构只取 `version / servers[]`，另两个字段 `bytes_used / bytes_remaining` **声明了但从不使用**——即 SIP008 自带的流量信息在 dae 里被丢弃。
- `servers[]` 逐项取 `id/remarks/server/server_port/password/method/plugin/plugin_opts`；`id` 也**声明了但不使用**（节点名取 `remarks`）。
- 校验只有两条：`version != 1` 拒绝、`servers == nil` 拒绝。**SIP008 v2 或任何 version≠1 的合法订阅都被拒**。
- 输出被归一成 `ss://` 链接：userinfo = `base64.RawURLEncoding(method + ":" + password)`，`plugin` + `;` + `plugin_opts` 进 query，`remarks` 进 fragment。
- 所以 **SIP008 只产出 Shadowsocks 类节点**；SIP008 无法表达 vmess/trojan/hysteria2 等，这不是实现缺省，是格式本身的边界。

**格式 B：base64 / 分享链接文本**（[subscription.go:48-117](/home/vcup/projects/dae/common/subscription/subscription.go#L48-L117)）[P]

- 先 `Base64StdDecode`，失败再 `Base64UrlDecode`，然后按行切、trim、空行跳过。
- **每行必须过 `isShareLinkLine`**（[:77-117](/home/vcup/projects/dae/common/subscription/subscription.go#L77-L117)）：必须有 `://`、`://` 前有 scheme、scheme 首字符为字母、其余为字母/数字/`+`/`-`/`.`，且**允许行首 `tag:` 前缀**（`:82-104` 的注释说明这是历史缺陷修复：带 tag 的明文行曾被整行丢弃）。
- 这一段注释本身就是反例记录：HTML 登录页里 `<a href="https://...">` 曾算作一个节点并覆盖掉好缓存（[:72-77](/home/vcup/projects/dae/common/subscription/subscription.go#L72-L77)），因此过滤必须是"形状判定"而不是"含 `://` 即算"。
- **scheme 不做白名单**：任何 `xxx://yyy` 都通过形状过滤；能否用取决于 dialer 注册表。注册了 11 个包（`anytls, http, hysteria2, juicity, naive, shadowsocks, shadowsocksr, socks, trojan, tuic, v2ray`）[outbound.go:9-20](/home/vcup/projects/dae/component/outbound/outbound.go#L9-L20)，另有 `protocol/` 与 `transport/` 注册（`vless, vmess, shadowtls, simpleobfs, tls, ws` 等，[:20-36](/home/vcup/projects/dae/component/outbound/outbound.go#L20-L36)）。用户文档列出的 URI 格式见 [proxy-protocols.md:1-17](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L1-L17)。
- 形状过滤与协议白名单是**两件事**：形状过、协议不认 → 在构造 dialer 时失败 → 被丢弃并计入 `parseFailures`（[:186-192](/home/vcup/projects/dae/component/outbound/filter.go#L186-L192)）。

**格式支持的真实边界（本轮未能闭合的一处）**

`Base64StdDecode`/`Base64UrlDecode` 本身只是 re-export outbound 依赖（[utils.go:55-59](/home/vcup/projects/dae/common/utils.go#L55-L59)），而该依赖是 replace 到 `olicesx/outbound@cc86ced2e683` 的 fork（[go.mod:136](/home/vcup/projects/dae/go.mod#L136)），**源码不在本地 module cache**（`go list -m -json` 显示该版本 `.info` 拉取失败）。但 dae 自己的测试 `TestResolveSubscriptionAsBase64KeepsNamedLinks` 把**未编码的明文**直接喂给该函数并断言返回 2 个节点（[subscription_test.go:107-114](/home/vcup/projects/dae/common/subscription/subscription_test.go#L107-L114)），说明实际解码器不是严格 base64。

**这决定了一个关键问题："dae 到底支不支持纯文本（未 base64）订阅？"** 若解码器宽松，则支持；若严格，则 `file://` 分支（把文件字节交给同一函数，[:251-252](/home/vcup/projects/dae/common/subscription/subscription.go#L251-L252)）也只能读 **base64 编码过的** 文件。标 **[U]**：需读出 outbound fork 才能定论。本文不据此宣称"dae 支持明文订阅"。

**不支持的格式（可判定的否定）**：全仓 `common/`、`cmd/`、`config/` 搜 `clash|yaml`，在订阅路径**零命中**；`gopkg.in/yaml.v3` 在 manifest 里是 `// indirect`（[go.mod:85](/home/vcup/projects/dae/go.mod#L85)）[P]。即 **Clash / Clash.Meta YAML 订阅不支持**；sing-box JSON、SIP008 v2、Surge/Quantumult 等亦无任何代码痕迹 [P]。这就是"多种多样"在 dae 侧的真实基线：**两种**。

### 2.2 获取与 file 分支

| 环节 | 实现 | 证据 |
| --- | --- | --- |
| 方法/头 | 只 `GET`；只设 `User-Agent`，伪装成 v2rayA/v2rayN 客户端 | [subscription.go:340-345](/home/vcup/projects/dae/common/subscription/subscription.go#L340-L345) [P] |
| 状态码 | `<200 或 >299` 即失败刷新（注释明写：否则 500 的 body 会被解析成"0 节点"，与"故意空订阅"无法区分） | [:349-353](/home/vcup/projects/dae/common/subscription/subscription.go#L349-L353) [P] |
| 大小 | `io.LimitReader(resp.Body, 10*1024*1024)` | [:354](/home/vcup/projects/dae/common/subscription/subscription.go#L354) [P] |
| 缓存头 | **完全不读**（无 ETag / Last-Modified / If-None-Match / 304 处理） | [:340-355](/home/vcup/projects/dae/common/subscription/subscription.go#L340-L355) [P] |
| 超时 | 由调用方建 client：`30*time.Second` | [run_controlplane.go:364](/home/vcup/projects/dae/cmd/run_controlplane.go#L364)、[run_config.go:108-125](/home/vcup/projects/dae/cmd/run_config.go#L108-L125) [P] |
| 并发 | 信号量限 4 | [run_controlplane.go:340-341](/home/vcup/projects/dae/cmd/run_controlplane.go#L340-L341) [P] |
| 前置网络等待 | 默认先探测网络（`waitForNetworkOnline`），失败仍继续抓取并告警；`disable_waiting_network` 可跳 | [run_controlplane.go:293-323](/home/vcup/projects/dae/cmd/run_controlplane.go#L293-L323)、[example.dae:46-47](/home/vcup/projects/dae/example.dae#L46-L47) [P] |
| 抓取走哪个出口 | 走独立的 direct dialer；若 daeDNS 路由器存在，则套 `WrapSubscriptionDialer` 以便 `sub()` 规则为订阅域名单独选 DNS | [run_controlplane.go:347-362](/home/vcup/projects/dae/cmd/run_controlplane.go#L347-L362)、[router.go:343-360](/home/vcup/projects/dae/component/daedns/router.go#L343-L360) [P] |

**file 分支**（[subscription.go:152-198](/home/vcup/projects/dae/common/subscription/subscription.go#L152-L198)）[P]

1. `u.Host == ""` → 拒绝绝对路径（`file:///etc/passwd` 这种三段斜杠被挡；只接受 `file://relative/path`）。
2. `filepath.Join(configDir, u.Host, u.Path)` 后 `EnsureFileInSubDir(path, configDir)`：用 `filepath.Rel` 判 `..` 逃逸，且注释说明不用前缀匹配以免误伤 `...hidden` 这类合法兄弟目录（[utils.go:228-243](/home/vcup/projects/dae/common/utils.go#L228-L243)）。
3. 打开后 `Stat`：目录拒绝。
4. `fi.Mode()&0037 > 0` 拒绝，错误文案要求 0640 或 0600（组可写/组可执行/他人任何权限都不行）。
5. `Peek(1)` 若为 `@`，**读掉该行并丢弃**，注释"Instruction line. But not support yet."——即一个未实现的指令行语义，静默降级为普通内容。
6. `io.ReadAll` + `TrimSpace`，**不建缓存副本**（file 订阅不进 `persist.d`，`Resolution.CacheKey` 为空，[:212-215](/home/vcup/projects/dae/common/subscription/subscription.go#L212-L215)）。

`http-file://` / `https-file://` 是"带持久缓存"的 scheme 变体：要求必须有 tag（[:253-257](/home/vcup/projects/dae/common/subscription/subscription.go#L253-L257)），然后字符串替换掉 `-file` 再当普通 http(s) 处理。`example.dae` 的注释是它的用户文档（[example.dae:176-179](/home/vcup/projects/dae/example.dae#L176-L179)）[P]。

### 2.3 provider 与节点身份

| 身份 | 规则 | 证据 |
| --- | --- | --- |
| provider key（内部） | 有 tag → tag；无 tag → `sub_` + `sha256(normalizedURL)` 前 8 字节 hex | [subscription.go:312-320](/home/vcup/projects/dae/common/subscription/subscription.go#L312-L320) [P] |
| 规范化 | `http-file/https-file` 先去掉 `-file`，保证缓存键与请求 URL 一致 | [:324-334](/home/vcup/projects/dae/common/subscription/subscription.go#L324-L334) [P] |
| provider ID（API） | `p_` + `sha256(key)` 前 8 字节；inline 固定 `p_inline` | [nativeapi_providers.go:28](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L28)、[:90-96](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L90-L96) [P] |
| 节点 ID | `n_` + `sha256(property.Link)` 前 12 hex；无 Link 时退化为 `name\0address\0protocol` | [nativeapi_groups.go:25-27](/home/vcup/projects/dae/cmd/nativeapi_groups.go#L25-L27)、[:110-117](/home/vcup/projects/dae/cmd/nativeapi_groups.go#L110-L117) [P] |
| 两个订阅给同一链接 | 同一节点 ID，API 层合并组归属与健康，不返回重复 ID | [nativeapi_nodes.go:480-486](/home/vcup/projects/dae/cmd/nativeapi_nodes.go#L480-L486) [P] |
| 有 tag / 无 tag 的**双层**身份 | `SubscriptionTag`（给 `subtag()` 过滤与 DNS 规则看）与 `ProviderTag`（归属/计数用）分开；无 tag 订阅的 `SubscriptionTag` 保持空 | [dialer.go:238-243](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L238-L243)、[:342-350](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L342-L350)、[filter.go:159-196](/home/vcup/projects/dae/component/outbound/filter.go#L159-L196) [P] |

这个双层身份是**修过 bug 的结果**，注释很明确：若不分开，无 tag 订阅的节点会冒用 inline 身份，导致 `DELETE /nodes` 去改 `node.dae`（[nativeapi_provider_identity_test.go:35-39](/home/vcup/projects/dae/cmd/nativeapi_provider_identity_test.go#L35-L39)）[S]。

**身份的三个已知空洞**（均为 P）：

1. **tag 冲突零校验**：`subscription { a: 'url1'  a: 'url2' }` 两行都进 `conf.Subscription`（`StringListParser` 只 append，[parser.go:17-35](/home/vcup/projects/dae/config/parser.go#L17-L35)），两行算出同一个 ProviderKey，于是节点被 append 进同一 bucket、缓存写同一文件（后写覆盖），`displayTags` 也只留最后一个 [run_controlplane.go:373-390](/home/vcup/projects/dae/cmd/run_controlplane.go#L373-L390)。**没有任何层拒绝或告警。**
2. **订阅节点名不唯一**：`rejectDuplicateNodeName` 只作用于 inline 写入路径（[config_nodes.go:556-578](/home/vcup/projects/dae/cmd/config_nodes.go#L556-L578)）；订阅来的 `#fragment` 名可重复，两个不同链接同名的节点是**两个 ID、同名**。API 文档声称"Node names are unique across the whole engine"（[api.md:271-272](/home/vcup/projects/dae/docs/en/configuration/api.md#L271-L272)）——这对订阅节点**不成立** [P]。
3. **同一订阅内重复链接不去重**：`NewDialerSetFromLinksContext` 逐行建 dialer，不查重（[filter.go:186-195](/home/vcup/projects/dae/component/outbound/filter.go#L186-L195)）；于是组里可能有两个成员指向同一节点 ID，而 API 只显示一个。

### 2.4 缓存

- 位置：`<configDir>/persist.d/<cacheKey>.sub`，`os.MkdirAll(..., 0700)` + `WriteFile(..., 0600)` [subscription.go:265](/home/vcup/projects/dae/common/subscription/subscription.go#L265)、[:372-377](/home/vcup/projects/dae/common/subscription/subscription.go#L372-L377) [P]
- 内容：**原始 payload 字节，不是解析后的节点**；回退时重新解析（[:288-295](/home/vcup/projects/dae/common/subscription/subscription.go#L288-L295)）。因此缓存**没有格式版本、没有 schema、没有迁移路径**——它的"格式"就是服务端当时返回了什么。
- 写时机：`Resolve` **故意不写**，把 `Payload`/`CacheKey` 交给调用方，由调用方在"链接已变成 dialer"之后调 `PersistPayload`（[:203-216](/home/vcup/projects/dae/common/subscription/subscription.go#L203-L216)、[:379-384](/home/vcup/projects/dae/common/subscription/subscription.go#L379-L384)、[run_controlplane.go:153-178](/home/vcup/projects/dae/cmd/run_controlplane.go#L153-L178)）[P]。注释给出的理由是：否则登录页/无人能加载的 payload 会覆盖最后一份好副本。
- 拒绝持久化的条件：`NodeParseReport` 里 `Links > 0 && Parsed == 0` → 保留旧缓存并记一条 warn（[run_controlplane.go:165-169](/home/vcup/projects/dae/cmd/run_controlplane.go#L165-L169)）[P]。
- 写失败：只 warn，不使构建失败（"缓存是优化不是要求"，[:158-161](/home/vcup/projects/dae/cmd/run_controlplane.go#L158-L161)）[P]。
- 清理：reload 时删掉"当前配置里已不存在的订阅"的缓存文件；live 集合按**配置列表**算而不是按 `tagToNodeList`（否则首次抓取失败的无 tag 订阅会被误删缓存）[run_controlplane.go:404-431](/home/vcup/projects/dae/cmd/run_controlplane.go#L404-L431) [P]。

### 2.5 零节点、部分失败、分层报告的雏形

| 语义 | dae 的做法 | 证据 |
| --- | --- | --- |
| 解析出 0 节点 | 视为该订阅失败（`subscription resolved to 0 nodes`） | [subscription.go:359-369](/home/vcup/projects/dae/common/subscription/subscription.go#L359-L369) [P] |
| 有链接但全部不可用 | 不覆盖缓存；reload 时**拒绝换代**并保留当前代 | [run_controlplane.go:513-522](/home/vcup/projects/dae/cmd/run_controlplane.go#L513-L522) [P] |
| 全部订阅硬失败 + 0 节点 | reload 拒绝（启动不拒绝，因为没有上一代） | [run_controlplane.go:440-452](/home/vcup/projects/dae/cmd/run_controlplane.go#L440-L452) [P] |
| "成功但空" | 与"硬失败"分开：`resolvingfailed` 只在硬错时置位 | [run_controlplane.go:375-379](/home/vcup/projects/dae/cmd/run_controlplane.go#L375-L379) [P] |
| 部分链接不可解析 | 逐链接丢、按 provider 计数、汇总 warn；不阻塞本代 | [filter.go:90-151](/home/vcup/projects/dae/component/outbound/filter.go#L90-L151) [P] |
| 对外"健康" | 每 provider 只记 `{err, updatedAt}`；失败不推进 `updatedAt` | [nativeapi_providers.go:36-85](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L36-L85) [P] |
| Provider 状态 | `NodeCount>0` → `ok`，否则 `stale`；有 `last_error` 也 `stale` | [nativeapi_providers.go:165-198](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L165-L198) [P] |

**这里能看出 dae 的真实水平**：它已经区分了"获取失败"与"解析失败"（`FetchErr` vs 解析 0 节点）、"成功但空"与"硬失败"、"缓存回退"与"真刷新"（`CacheFallback`），并把"链接数 vs 成为 dialer 数"做成可查询的 report（`NodeParseReport`，经 `ControlPlane.NodeParseReport` 暴露，[control.go:69-77](/home/vcup/projects/dae/control/control.go#L69-L77)）。这是"不是简单刮削"的**部分**实现，但止步于：只到"计数"，**没有逐链接拒绝原因、没有内容 revision、没有发布/持久化分层回执**。

### 2.6 刷新与重试

- **没有任何定时器。** 订阅抓取只发生在 `newControlPlane` 构建期（[run_controlplane.go:288-402](/home/vcup/projects/dae/cmd/run_controlplane.go#L288-L402)）[P]；全仓 `time.NewTicker` 要么是 DNS 缓存 janitor、要么是连接/探针/内存采样，**没有一个是订阅刷新** [P]。
- 触发只有两种：进程启动/配置 reload（信号 `SIGUSR1` = reload、`SIGUSR2` = suspend、**`SIGHUP` 被显式忽略**，[run.go:588-596](/home/vcup/projects/dae/cmd/run.go#L588-L596)）；API 手动刷新。
- 手动刷新不是"只刷一个订阅"：`RefreshProvider` 注释直说"A reload refetches every subscription, so the refresh needs no separate fetch path"（[nativeapi_nodes_manage.go:150-152](/home/vcup/projects/dae/cmd/nativeapi_nodes_manage.go#L150-L152)）[P]。它排一次全量 reload，用 `Idempotency-Key` + providerID 作用域防重（[operation_store.go:109-150](/home/vcup/projects/dae/component/nativeapi/operation_store.go#L109-L150)）。
- 失败传播：因为回退缓存的那次 reload 是"成功"的，刷新失败必须另走 result resolver 才能让 operation 失败（[nativeapi_nodes_manage.go:181-195](/home/vcup/projects/dae/cmd/nativeapi_nodes_manage.go#L181-L195)、[nativeapi_provider_refresh_test.go:44-66](/home/vcup/projects/dae/cmd/nativeapi_provider_refresh_test.go#L44-L66)）[P/S]。
- **无退避、无重试、无抖动**：失败后唯一的下一次机会是下一次 reload。

### 2.7 管理面：读全、写零

| 操作 | 结果 | 证据 |
| --- | --- | --- |
| `GET /api/v1/providers` | 有，分页 + cursor | [handlers_runtime.go:171-201](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L171-L201)、[nativeapi_providers.go:208-239](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L208-L239) [P] |
| `GET /api/v1/providers/{id}` | 有 | [nativeapi_providers.go:242-261](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L242-L261) [P] |
| `POST /api/v1/providers/{id}/refresh` | 有（排队全量 reload） | [handlers_runtime.go:262-282](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L262-L282) [P] |
| `POST /api/v1/providers` | **404 `capability_not_supported`** | [handlers_runtime.go:177-181](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L177-L181) [P] |
| `DELETE/PUT/PATCH /api/v1/providers/{id}` | **404** | [:218-222](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go#L218-L222) [P] |
| capabilities 声明 | `can_refresh` 有，`can_manage` **硬编码 `false`** | [handlers.go:196-203](/home/vcup/projects/dae/component/nativeapi/handlers.go#L196-L203) [P] |
| 增删改的**唯一**通道 | `PUT /api/v1/config/sources/{id}` 整文件替换 `config.d/subscription.dae`，要求 managed 六文件布局、`If-Match`、全量校验 | [config_layout.go:19](/home/vcup/projects/dae/cmd/config_layout.go#L19)、[config_editor.go:650-700](/home/vcup/projects/dae/cmd/config_editor.go#L650-L700)、[api.md:40-95](/home/vcup/projects/dae/docs/en/configuration/api.md#L40-L95) [P] |

也就是说：**dae 提供了订阅的"刷新"与"全量文件替换"，没有提供订阅作为资源的 CRUD**。UI 侧的可用操作因此只有"刷新"和"改配置文件"。

### 2.8 dae 的静默缺陷清单（Loimi 不应用"参考如此"继承）

| # | 缺陷 | 证据 | 性质 |
| --- | --- | --- | --- |
| D1 | tag 冲突无校验 → 两订阅合并成一 bucket、缓存互相覆盖 | §2.3 空洞 1 | 静默数据丢失 |
| D2 | 订阅节点名不唯一，但文档声称全引擎唯一 | §2.3 空洞 2 | 文档与实现不符 |
| D3 | `@` 指令行读掉就丢，注释写"not support yet" | [subscription.go:185-191](/home/vcup/projects/dae/common/subscription/subscription.go#L185-L191) | 静默降级（内容被吞一行） |
| D4 | SIP008 的 `id`/`bytes_used`/`bytes_remaining` 解析后丢弃 | [:30-46](/home/vcup/projects/dae/common/subscription/subscription.go#L30-L46) | 元数据丢失（→ 无法做流量/到期展示） |
| D5 | 订阅路径不校验 `host:port`，API 写入路径校验 → "解析成功"两套标准 | [filter.go:186-192](/home/vcup/projects/dae/component/outbound/filter.go#L186-L192) vs [config_nodes.go:69-104](/home/vcup/projects/dae/cmd/config_nodes.go#L69-L104) | 验收判据不一致 |
| D6 | `Provider.ExpiresAt`/`Traffic` 字段存在但永不赋值 → 客户端读到的永远是 null | [types.go:397-415](/home/vcup/projects/dae/component/nativeapi/types.go#L397-L415) | 合同空洞 |
| D7 | 注释说"file provider 不可刷新"，但 `providers()` 把 file 订阅也标成 `kind=subscription`，`RefreshProvider` 只拒非 subscription → file 订阅实际可"刷新" | [nativeapi_nodes_manage.go:174-176](/home/vcup/projects/dae/cmd/nativeapi_nodes_manage.go#L174-L176)、[nativeapi_providers.go:129-135](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L129-L135) | 注释与代码不一致 |
| D8 | 健康记录纯内存，重启即丢（`updated_at`/`last_error` 不持久化） | [nativeapi_providers.go:44-47](/home/vcup/projects/dae/cmd/nativeapi_providers.go#L44-L47) | 状态不可跨重启审计 |

---

## 3. Loimi 设计文档逐条比对

### 3.1 §1.4 全文（唯一的订阅专节，L41–L45）

**F7**（[design.md:43](/home/vcup/projects/loimi/docs/models/egress/design.md#L43)）逐句拆开，与 §2 的一手事实对账：

| F7 断言 | 与源码一致？ |
| --- | --- |
| 检查 2xx | ✅ 一致（§2.2） |
| 10 MiB 读取上限 | ✅ 一致（§2.2） |
| "解析 SIP008 或 base64/分享链接形状" | ✅ 一致，但**精度不足**：没写 SIP008 只认 `version==1`、只产出 ss、丢弃流量字段；没写形状过滤允许 `tag:` 前缀；没写"scheme 不做白名单" |
| 拒绝零节点结果 | ✅ 一致 |
| file 分支先查路径/权限、交同一解析函数、不建远程缓存副本 | ✅ 一致，但**漏了**：拒绝绝对路径、目录拒绝、`0037` 权限位判据、`@` 指令行 |
| 无 tag → 规范化 URL 哈希；带 tag → tag 成为 key；不等于 inline | ✅ 一致 |
| 获取/解析失败可用缓存副本并保留 stale/fetch error | ✅ 一致 |
| 新 payload 只有变成可用 dialer 后才写缓存 | ✅ 一致 |
| 全部链接不可解析时保留旧缓存 | ✅ 一致 |
| 缓存写失败不抹掉当前节点 | ✅ 一致 |

**结论：F7 是准确的转写，但它转写的是 dae 的"实现行为摘要"，不是"Loimi 要支持什么"。** 它回答了"参考做了什么"，没有回答"我们要覆盖哪些格式、成功判据是什么、失败如何分层"。

**D 段**（[design.md:45](/home/vcup/projects/loimi/docs/models/egress/design.md#L45)）是真正的合同，逐条拆：

| D 段断言 | 覆盖评级 | 说明 |
| --- | --- | --- |
| Provider identity / fetch attempt / content revision / node identity / group membership **分开** | ✅ 语义清楚 | 但**没有任何类型/字段定义**（§2 的 `configure` 只有签名，§4 只有状态名） |
| 可读名称不是身份 | ✅ | 与 EG-06 呼应 |
| 同名不同凭据是不同运输配置 | ✅ | 比 dae 的"link 哈希决定身份"更强（dae 已满足，但没写成合同） |
| 更新必须分报 6 层（获取/解析数/拒绝数/候选已验证/发布/缓存持久化），不得一个 bool | ✅✅ **这是全文档最强的订阅合同**，明显超出 dae | 缺：报告类型、每层字段、失败时各层取值 |
| 删除 provider / 刷新失败 / 收到空列表是三件不同操作 | ✅ | 缺：三种操作的各自前置条件与确认合同（只有"另有确认合同"这句占位） |
| 导入 dae 时空列表的失败语义保留 | ✅ | 明确的迁移约束 |
| HTML 登录页 ≠ 空列表 | ✅ | 与 EG-04 一致 |

**评级**：§1.4 的 D 段在"语义分层"上**已经超出简单刮削**，但它是**声明式合同**，没有任何数据形状（类型、字段、错误码、状态机转移条件），因此按 Loimi 自己的"可观察行为 + 规范验收"判据（requirements.md:44）**尚不可验收**。

### 3.2 §2 接口 / §4 状态 / §7 U

| 位置 | 内容 | 是否覆盖订阅生命周期 |
| --- | --- | --- |
| §2 `configure(EgressChange, expected_egress_revision) -> EgressChangeReport`（[L63-65](/home/vcup/projects/loimi/docs/models/egress/design.md#L63-L65)） | "包含 provider/node/group 配置和带 revision 的手动 selection/pin 命令"；"分别报告持久化与运行应用结果" | **部分**：有 seam 与"分别报告"原则；**无** `EgressChange` 的 provider 变体定义、无 fetch 触发语义、无 report 字段 |
| §2 `watch(EgressCursor)` | "Selection/Health/Provider events" | provider 事件**只有名字**，无事件种类、无水位/gap 合同（对比 DNS 有 M-05 的完整水位合同） |
| §4.1 状态表（[L113-124](/home/vcup/projects/loimi/docs/models/egress/design.md#L113-L124)） | `Fetching / ServingStale / Prepared / Superseded / Active / Retiring / Closed` 七态，含"不伪报刷新成功""持久化结果另报""三种写入各需 expected revision" | ✅ **覆盖度最高的一段**；与 R-137 的 UI 要求一致。缺：状态转移的触发条件、超时、并发同 provider 的两个 fetch 的裁决、`Retiring` 何时结束 |
| §6 预算（[L185](/home/vcup/projects/loimi/docs/models/egress/design.md#L185)） | "provider 抓取字节/解析节点数…不得只设总内存上限而让一个失败 provider 占满全部工作" | ✅ 有预算意识；无具体上限、无超时、无并发数 |
| §6 诊断（[L189](/home/vcup/projects/loimi/docs/models/egress/design.md#L189)） | "provider token 不以明文默认日志化" | ✅ |
| EG-04（[L196](/home/vcup/projects/loimi/docs/models/egress/design.md#L196)） | 登录页/全部链接不可构造 + 旧缓存有效 → 不发布空组、不覆盖缓存、分报 parse 失败与构建拒绝、`ServingStale`、缓存写失败不抹当前节点 | ✅ 这是**唯一的订阅验收向量** |
| EG-14（[L206](/home/vcup/projects/loimi/docs/models/egress/design.md#L206)） | provider 候选 r8/r9 竞态 → Superseded | ✅ 覆盖了"发布竞态"，但**不覆盖"刷新失败"与"空列表"** |
| §7 U 行（[L216](/home/vcup/projects/loimi/docs/models/egress/design.md#L216)） | D-SUB-01 未闭合 leaf：**"每种编码和 tag 冲突/排序/去重、文件路径安全、管理刷新/持久化/restart 全部错误"** | ⚠️ **这一行是本文最重要的发现之一**：Loimi 自己已经把"每种编码"列为**未闭合缺口**。也就是说"多种多样订阅"在文档里被**显式承认为缺口**，而不是被覆盖 |

### 3.3 其他文档

| 文档 | 订阅相关表述 | 判定 |
| --- | --- | --- |
| `docs/models/egress/GLOSSARY.md:31` | "**订阅来源（Subscription Provider）**：提供一组出口节点描述及其更新的来源。来源身份、节点身份与一次获取到的内容不同。_Avoid_: 出口组、节点名称" | ✅ 术语是对的，且"身份三分"与 D 段一致。**但只有 1 行，没有"格式""刷新""缓存"的术语** |
| `docs/capability-matrix.md:85` | D-SUB-01 行：索引到 example.dae/provider 管理/refresh；"D/I；名称与出口+管理。tag、file/persist fallback、refresh/failure、稳定 identity、**编码/合并规则与持久化待细查**" | ⚠️ 与 §7 U 行同义：**"编码…待细查"= 格式覆盖未闭合**。且该行的"已知状态"是 D/I（设计+实现待做），不是已覆盖 |
| `docs/requirements.md` | **`订阅` 0 次命中**；只有 L131-134 的"外部 provider"（指 dnsmasq/Landscape 作为外部角色） | ❌ **订阅从未进入需求层**。这是 C 类缺口的根因：需求文档没有"订阅要支持多格式"这条目标，因此出口模型无法从上游继承该义务 |
| `docs/acceptance.md:27` | "网关与链路：配置、快照、**订阅变化**"（网络模块的输入之一） | ❌ 这是网络模型的触发源，不是订阅能力验收 |
| `docs/acceptance.md:30` | "DNS：resolve、**订阅答案贡献**" | ❌ 是 DNS 的 `sub()`/`subnode()` 解析角色，与节点订阅无关 |
| `docs/acceptance.md:126` | "导入规则、**订阅**与管理操作：保留默认值、排序、否定逻辑、错误报告" | ⚠️ 最接近一条验收，但主语是"导入"，且没有订阅专属向量 |
| `docs/acceptance.md:271` | "MQTT…自动取得**订阅**/会话迁移语义" | ❌ 无关（MQTT 订阅） |
| `docs/design.md:38` | 出站运输行："节点协议、代理链、**订阅**、TCP/UDP/双栈健康…" | ✅ 只表示归属，不表示覆盖 |
| `docs/model-map.md:130` | "出口配置与健康 \| **订阅**、节点配置、探测、通道事件" | ✅ 同上 |
| `docs/adr/` | `订阅` / `subscription` **各 0 次** | ❌ 无 ADR 记录订阅的取舍（例如"为什么不做 Clash YAML"） |
| `docs/product/*` | v0.1.0/v0.2.0 记录 **0 次**；v0.3.0 记录 1 次，且是**否定式**："出口选择与节点/订阅/健康全部未实现"（[v0.3.0-release-record.md:64](/home/vcup/projects/loimi/docs/product/v0.3.0-release-record.md#L64)） | ❌ 订阅不在任何已交付里程碑内，且被明示未交付 |
| `crates/` | 0 次 | ❌ **零实现** |

### 3.4 `docs/ui/` 有没有订阅管理界面设计

**有，而且比模型文档更细。** 这是本次调研的反直觉发现：**订阅语义写得最具体的地方不在 `models/egress`，在 `ui/`。**

| 位置 | 内容 | 价值 |
| --- | --- | --- |
| `information-architecture.md:54` | `出站 /egress └ 订阅 /egress/subscriptions  D-SUB-01` | ✅ 有独立路由 |
| `scope-inventory.md:347` | D-SUB-01 归类为"列表-详情"布局（[:387](/home/vcup/projects/loimi/docs/ui/scope-inventory.md#L387)） | ✅ 形态已定 |
| `view-inventory.md:969-1009`（V-20） | 职责"这次订阅抓到了什么、解析出几个可用节点、失败了在服务哪份旧内容"；**信息特质**："必须分报五个结果：获取成功、解析成功数/拒绝数、候选已验证、发布成功、缓存持久化成功。不能用一个 success bool 覆盖"；**不可压平字段**："provider 身份（规范化 URL 哈希或显式 tag，**不是名称**）；内容 revision；节点身份；组归属；fetch attempt 身份"；**空状态**："从未获取过 vs 获取到空列表（这是两个不同操作）"；**错误状态**："HTTP 200 但是登录页（不能当空列表）；全部链接不可解析时保留旧缓存；缓存写失败不抹掉已成功构建的当前节点；**同名 tag 冲突**" | ✅✅ **R-137/R-139 的具体化，是全仓订阅语义最完整的描述**；尤其"同名 tag 冲突"进了错误状态，补齐了 §1.4 D 段没写的一条 |
| `view-inventory.md:1001` | "前置知识：**需要懂订阅格式**" | ⚠️ 唯一一次出现"订阅格式"字样——但它是**用户前置条件**，不是系统要支持哪些格式的清单 |
| `ui/requirements-mined.md:1040`（R-139） | 与 D 段同义的"六层分报 + 三操作区分 + 显式清空须独立确认" | ✅ |
| `ui/data-contract.md:40` | ID 前缀表：`sub-` = 订阅 | ⚠️ 与 dae 的 `p_` 不同，说明 Loimi 自有 ID 方案；但**没有定义 `sub-` 之后的构成**（是否仍是标签/哈希？稳定性？） |
| `ui/offline-resilience.md:256` | V-20 定级 L1，"失败了在服务哪份旧内容"是离线近亲 | ✅ |
| `view-inventory.md:1906` | 明确反对把 V-18/V-19/V-20 合成一个"出站"视图，理由："订阅失败时'用旧内容服务'这个状态在节点行上没有位置" | ✅ 说明 UI 侧已经理解"订阅是独立时间尺度" |

**结论**：UI 文档覆盖了"订阅作为可管理资源"的**呈现与状态语义**（甚至强于模型文档），但**同样没有格式清单**，且它的所有约束都可追溯到 `design.md:45` 那一段——**上游只有一段，UI 层把它展开成了五六个字段**。一旦实现层要字段，会立刻撞到模型层没有定义。

### 3.5 全仓提及清点（`订阅` 82 次 / `subscription` 24 次，均已排除本文自身）

| 语义 | 次数（约） | 是否与"节点订阅"有关 |
| --- | --- | --- |
| 事件订阅 / SSE 订阅者 / reactive 每行订阅 | ~45 | ❌ |
| DNS 的 `sub()` / `subnode()` 解析角色 | ~4 | ❌（相关但不同：那是订阅域名的**解析角色**） |
| 外部 provider（dnsmasq/Landscape 角色交接） | ~10 | ❌ |
| **节点订阅来源** | ~21 | ✅ 集中在 egress design(7)、GLOSSARY(1)、capability-matrix(1)、ui V-20 段(~9)、R-139(1)、design.md(1)、model-map(1) |
| 其他（MQTT、TFTP、租约事件） | ~5 | ❌ |

（"约"是人工归类，不加总精确到 82；分类只用于说明"命中多≠覆盖多"。）

### 3.6 结构问题：订阅唯一的落点文档没有被主文档链到

这是本次调研发现的**第二个结构性缺口**，且它放大了 §7.2 的"不可验收"结论：

| 文档 | 链接到 `models/egress/design.md` 的次数 |
| --- | --- |
| `docs/design.md`（主设计） | **0** |
| `docs/model-map.md`（模型关系合同） | **0** |
| `docs/capability-matrix.md`（能力矩阵） | **0** |
| `docs/acceptance.md`（验收合同） | **0** |
| `docs/requirements.md`（需求） | **0** |
| `docs/verification-orchestration.md`（校验编排） | **0** |
| `docs/runtime-composition.md`（运行组合） | **0** |
| `docs/design-evolution.md` | 1（仅一处锚点，聚焦 UDP 迟到数据报） |
| `docs/documentation-audit.md` | 2（审计记录，非规范引用） |

（逐文件 `grep -c "models/egress"` [P]）

后果有三层：

1. **EG-01–EG-16 全部 16 条出口验收向量不在验收链上。** `docs/acceptance.md` 搜 `EG-` 为 **0**，`docs/verification-orchestration.md` 搜 `EG-`/`D-SUB` 为 **0**，`config/verification.json` 搜 `EG-`/`D-SUB` 为 **0** [P]。也就是说 **EG-04（唯一的订阅向量）当前不会被任何 gate 执行**，它是"写在一个未被链入的文档里的一条设计意图"。
2. **D-SUB-01 在能力矩阵里没有下行。** 矩阵行给出 owner 与"待细查"，但没有指向出口模型——读者从矩阵出发找不到 §1.4。
3. **`docs/ui/` 成了事实上的需求来源。** UI 文档（R-139、V-20）确实引用了 `models/egress/design.md`，但 UI 文档本身是"呈现约束的挖掘记录"，按 `docs/ui/README.md` 的定位不承担需求权威。于是订阅的语义义务存在两条互不连通的路径：模型文档（无下游验收）与 UI 文档（无上游需求）。

**这让 §6 的 B 类缺口更严重**：B 类的定义是"有一句话但没有可验收判据"。而订阅的 B 类不止缺判据，**连承载判据的文档都不在验收链上**。

---

## 4. 核心：简单刮削 vs 完整语义

判据取自用户原话"不是简单刮削节点了事"，拆成 16 个可判定维度。**"简单刮削"的定义**：拉一次 HTTP、切几行链接、塞进节点池、失败就算了。"完整语义"要求每一维都有 owner、有可观察结果、有失败形态。

| # | 语义维度 | "简单刮削"的形态 | dae 实际 | Loimi 设计 | 判定 |
| --- | --- | --- | --- | --- | --- |
| 1 | **获取 ≠ 解析 ≠ 可用 ≠ 发布 ≠ 持久化**（分层） | 一个 `success` 布尔 | **部分**：有 `FetchErr`/`CacheFallback`/`NodeParseReport` 三层，但对外只有 `{err, updated_at}` 两态 | **✅ 语义层完整**：D 段 6 层 + §4.1 七态 + R-139；**❌ 实现层无类型/无字段/无错误码** | dae 部分 / Loimi **A（设计覆盖，待实现）** |
| 2 | **部分失败**（10 个节点 2 个解析失败） | 整批失败或整批静默通过 | **✅ 正确**：逐个丢、按 provider 计数、汇总 warn、不阻塞本代 | **⚠️ 半**：要求"解析成功数/拒绝数"（有数）；**无逐链接原因、无"拒绝原因枚举"、无 EG 向量** | dae ✅ / Loimi **B** |
| 3 | **同名不同凭据 = 不同运输配置**（身份） | 按名字合并 | **✅ 正确**：节点 ID = 链接哈希，同名不同链接是两个节点（尽管名字不唯一） | **✅ 有明文合同**（L45 + EG-06） | dae ✅ / Loimi **A** |
| 4 | **三种操作区分**：删除 provider / 刷新失败 / 收到空列表 | 都表现成"没节点了" | **✅ 正确**：硬错 → 回退缓存 + `ServingStale`；成功但空 → 是该订阅真的空；删除 → 配置里没有它 → 缓存被清理 | **✅ 有明文合同**（D 段 + 显式清空需独立确认） | dae ✅ / Loimi **A** |
| 5 | **增量更新**（条件获取 / diff） | 每次全量重拉、全量重建 | **❌ 无**：无 ETag/304、无 diff | **❌ 无**：egress design 中"增量"0 次命中 | dae ❌ / Loimi **C** |
| 6 | **节点身份跨刷新稳定**（影响亲和与已建立连接） | 每次刷新重新编号，亲和全断 | **✅ 事实上稳定**：ID 由链接派生，刷新后同链接同 ID；但**没有写成合同**，且 `normalizeShadowTLSPluginOptions` 会改写链接（曾因此导致 ID 变化，见 [register.go:173-186](/home/vcup/projects/dae/component/outbound/dialer/register.go#L173-L186) 的注释） | **⚠️ 有 node identity 要求，无"跨刷新不变"合同**；§4.2 亲和合同依赖 `node identity + revision` 验证，但没规定 provider 刷新后身份必须保持 | dae ✅(impl) / Loimi **B** |
| 7 | **缓存文件的格式/版本/迁移** | 随手存字节，升级后读不出 | **❌ 无版本、无 schema**：存原始 payload，回退时重解析；格式即服务端格式 | **❌ 完全未提**：只说"缓存持久化成功"要分报 | dae ❌ / Loimi **C** |
| 8 | **失败回退**（用最后可用内容服务 + 不伪报成功） | 失败即清空 / 失败静默当成功 | **✅ 正确**（含登录页反例的回归测试） | **✅ 完整**（F7 + D + `ServingStale` + EG-04） | dae ✅ / Loimi **A** |
| 9 | **刷新机制**（定时/手动/退避/单订阅 vs 全量） | 只有启动时拉一次 | **❌ 无定时、无退避、无单订阅刷新**（手动刷新=全量 reload） | **⚠️ 只有"按刷新（手动或定时）"（UI 一句）与 `Fetching` 状态；无间隔、无退避、无"刷新一个 provider 是否影响其他 provider"的合同** | dae ❌ / Loimi **B（手动）/ C（定时、退避）** |
| 10 | **多 provider 合并的冲突与优先级** | 后写的覆盖先写的 / 随机顺序 | **⚠️ 半**：顺序确定（排序）、同一链接合并、`subtag()` 过滤；**tag 冲突静默合并**（D1） | **⚠️ 只在 U 行点名"tag 冲突/排序/去重"待细查** | dae 半 / Loimi **B** |
| 11 | **格式覆盖与扩展机制** | 只有一种格式，硬编码 | **⚠️ 两种格式、硬编码、无扩展点**；UA 伪装 [P]，但是否用于格式协商 [U] | **❌ 无清单、无扩展 seam、无 UA 策略** | dae 半 / Loimi **C** |
| 12 | **订阅元数据**（流量/到期/更新间隔） | 不解析 | **❌ 不解析**（字段存在但永为 nil，D6） | **❌ 完全未提** | dae ❌ / Loimi **C** |
| 13 | **管理面**（订阅可增删改查、刷新状态可查） | 只能改配置文件 | **⚠️ 读全 + 刷新 + 整文件替换；无 CRUD** | **⚠️ `configure` 一句 + UI 一个路由；无字段/校验/冲突合同** | dae 半 / Loimi **B** |
| 14 | **凭据不外泄** | 错误日志打印完整 URL | **✅ 完整**（URL/query/inline 三重脱敏） | **✅ 有明文要求** | dae ✅ / Loimi **A** |
| 15 | **一个 provider 失败不拖垮其他** | 串行、一失败全失败 | **✅ 正确**（独立 goroutine + 独立回退 + 预算意识） | **✅ 有**（§4.1"现有其他来源不动" + §6 预算） | dae ✅ / Loimi **A** |
| 16 | **引用参考缺陷还是修正** | — | 有 D1–D8 八个静默缺陷 | **❌ 未登记任何"dae 订阅缺陷 → Loimi 如何修正"的差异条目**（对比 DHCP/DNS 域有完整反例清单） | **C** |

**判据汇总**：16 维里，Loimi **设计覆盖（A）6 维**（1、3、4、8、14、15）、**一句话不可验收（B）4 维**（2、6、10、13）、**完全没提（C）5 维**（5、7、11、12、16），另有 **1 维（9 刷新机制）跨 B/C**——手动刷新的语义可算 B，定时/退避完全为 C。即 **A 6 / B 4 / C 5 / B-C 1**。

**一句话结论**：**设计已经明确超出"简单刮削"的语义骨架（分层、身份、三操作、回退、隔离这五条比 dae 更强），但缺的正好是"多种多样"那半边，以及所有让语义变成可验收字段的东西。**

---

## 5. "多种多样的订阅"是否被覆盖

### 5.1 有格式清单吗？——**没有**

- `docs/` 全文搜 `订阅格式`：只有 [view-inventory.md:1001](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L1001) 一处，且是"用户需要懂订阅格式"，不是系统支持的清单。
- 搜 `SIP008`：只有 [design.md:43](/home/vcup/projects/loimi/docs/models/egress/design.md#L43) 一处（F7 转写 dae）。
- 搜 `clash|yaml|sing-box|v2rayN|surge`：**0 命中**。
- 唯一最接近"清单"的表述是 capability-matrix 的 **"编码…待细查"**（[L85](/home/vcup/projects/loimi/docs/capability-matrix.md#L85)）与 §7 U 行的 **"每种编码"**（[L216](/home/vcup/projects/loimi/docs/models/egress/design.md#L216)）——**两者都是"缺口登记"，不是"覆盖"**。

**判定**：设计文档不仅没有列出支持哪些格式，而且**把自己的格式覆盖空缺显式登记为未闭合 leaf**。按 Loimi 自己的证据规则（"尚未核查仍属覆盖目标，只是不得写成已实现"），这可算"义务在册"；但按"设计文档是否覆盖用户期待"这个问法，答案是**未覆盖**。

### 5.2 有格式扩展机制吗？——**没有**

- 出口模型的 seam 只有 `configure / connect / watch` 三个（[design.md:61-65](/home/vcup/projects/loimi/docs/models/egress/design.md#L61-L65)），**没有 parser/codec 类型的注入点**。
- 扩展宿主（around）有 codec/slot 概念（[extensions/design.md:15-23](/home/vcup/projects/loimi/docs/models/extensions/design.md#L15-L23)），但那是**插件自身的 codec**（音频类 Around 语义），与"订阅载荷解析器"无关；全文没有把订阅解析器列为可扩展点。
- 因此"用户自己加一种订阅格式"这条路径在设计中**不存在**。

**这一条对用户期待是硬伤**：用户要"多种多样"，如果没有清单也没有扩展 seam，那么"多种多样"只能靠 Loimi 自己逐个内置，而内置清单又没写。

### 5.3 验收标准："解析成功"怎么定义？——**没有定义，且 dae 内部有两套**

- Loimi：无定义。§1.4 只出现"解析成功数/拒绝数"，未说判定条件。
- dae 有两套且不一致（D5）：订阅路径 = "能构造出 dialer"（[filter.go:186-192](/home/vcup/projects/dae/component/outbound/filter.go#L186-L192)）；API 写入路径 = "dialer + host:port 在 1..65535"（[config_nodes.go:69-104](/home/vcup/projects/dae/cmd/config_nodes.go#L69-L104)）。后果：订阅里一个地址为空的链接会**进入运行代**并参与选择，然后每次拨号才失败。
- Loimi 若照 F7 转写而不定义判据，会把这个不一致原样继承。

**建议的判据形状**（供 owner 采纳，非本文裁定）：一条链接的"解析成功"至少要说清四件事——(a) scheme 在声明集合内；(b) 生成的 dialer 有可路由的 host:port；(c) 必需字段（凭据/传输参数）齐备；(d) 该链接能被节点 ID 稳定命名。四者分别可观察，才能支持 D 段的"解析成功数/拒绝数"。

---

## 6. 缺口分类

分类口径：**A** = 设计已覆盖待实现；**B** = 有一句话但没有可验收判据/字段/向量；**C** = 完全没提。

> 本节按**缺口条目**计数，与 §4 按**语义维度**计数的结果不同（那里 A 6 / B 4 / C 5 / B-C 1），因为一个维度可以拆出多个缺口、也可以把多个维度并成一条合同。两者不矛盾，粒度不同。

### A 类（设计已覆盖待实现，7 条）

| # | 缺口 | 设计落点 |
| --- | --- | --- |
| A1 | 订阅获取的 2xx / 10 MiB / 失败即失败刷新 | [design.md:43](/home/vcup/projects/loimi/docs/models/egress/design.md#L43) |
| A2 | 新 payload 仅在链接成为可用节点后写缓存 | 同上 + §4.1 `Prepared`/`Active` |
| A3 | 失败回退到最后可用内容并标 stale（不伪报刷新成功） | 同上 + EG-04 |
| A4 | 全部链接不可解析时保留旧缓存；缓存写失败不抹当前节点 | 同上 |
| A5 | provider / fetch attempt / content revision / node identity / group membership 五者分开 | [design.md:45](/home/vcup/projects/loimi/docs/models/egress/design.md#L45) |
| A6 | 六层分报（不得一个 success bool） | 同上 + R-139 |
| A7 | 删除 provider / 刷新失败 / 收到空列表三操作区分（含显式清空确认） | 同上 |

### B 类（一句话不可验收，7 条）

| # | 缺口 | 现状 |
| --- | --- | --- |
| B1 | "解析成功"无判据 | 且 dae 内部两套标准（D5），照抄即继承 |
| B2 | 部分失败只有"数"，无逐链接原因/错误枚举/向量 | §1.4"拒绝数" |
| B3 | 节点身份跨刷新稳定性无合同 | 只有"node identity 分开"，无"刷新后不变"；亲和合同（§4.2）依赖它 |
| B4 | tag 冲突只在 §7 U 与 UI 错误态出现，无判据 | 对比 dae 的 D1 静默合并 |
| B5 | 多 provider 合并的排序/去重/优先级无判据 | §7 U"排序/去重" |
| B6 | 订阅 CRUD 无字段/校验/冲突合同（只有 `configure` 一句 + 一个 UI 路由） | 对比 dae 连 CRUD 都没有（只有整文件替换） |
| B7 | 刷新机制无间隔/无退避/无"单订阅 vs 全量"语义 | UI 一句"手动或定时"；dae 手动刷新=全量 reload |

### C 类（完全没提，6 条）

| # | 缺口 | 为什么是 C |
| --- | --- | --- |
| C1 | **订阅格式清单**（SIP008 版本/子集、base64、明文、Clash YAML、sing-box JSON…） | docs/ 无任何清单；只有"待细查" |
| C2 | **格式扩展机制**（用户/插件加一种格式） | 三个 seam 里没有 parser 注入点 |
| C3 | **UA 策略**（是否按 UA 协商格式、默认 UA 是什么） | dae 有 UA 伪装 [P] 但无说明其目的 [U]；Loimi 文档两者皆无 |
| C4 | **增量**（ETag/304/Last-Modified、payload diff） | egress design"增量"0 命中；dae 也无 |
| C5 | **缓存载体的格式/版本/迁移** | 只有"持久化成功"要分报，没有载体合同 |
| C6 | **订阅元数据**（`subscription-userinfo` 流量、`profile-update-interval` 到期、SIP008 流量字段） | 完全未提；且 dae 有字段无值（D6） |

### 附：两层结构性问题（放大上面全部缺口）

| # | 缺口 | 分类 | 证据 |
| --- | --- | --- | --- |
| X1 | **参考缺陷的差异登记**：dae 订阅路径有 D1–D8 八个静默缺陷（tag 合并、同名、`@` 行吞掉、SIP008 元数据丢弃、两套解析判据、空字段、注释/代码不一致、健康不持久化），Loimi 未登记任何一条"修正 / 兼容选项 / 明确不支持" | **C** | 对比：DHCP/DNS 域各有完整反例清单与五值取用判据（[dnsmasq-dhcp-surface.md §4](/home/vcup/projects/loimi/docs/research/dnsmasq-dhcp-surface.md)） |
| X2 | **订阅唯一的落点文档不在验收链上**：`docs/design.md`、`model-map.md`、`capability-matrix.md`、`acceptance.md`、`requirements.md`、`verification-orchestration.md`、`runtime-composition.md` 对 `models/egress/design.md` 的链接数**全为 0**；`acceptance.md`/`verification-orchestration.md`/`config/verification.json` 搜 `EG-`/`D-SUB` **全为 0** | **C** | §3.6。后果：**EG-04 作为唯一订阅向量当前不会被任何 gate 执行** |
| X3 | **订阅未进入需求层**：`docs/requirements.md` 中"订阅"0 次命中 | **C** | §3.3。这是 X1/X2 与 §5 全部缺口的共同根因 |

---

## 7. 结论摘要

**直接回答两个问法。**

### 7.1 "设计文档是否覆盖了'支持多种订阅格式'"——**没有覆盖**

三条可判定的事实：

1. **没有格式清单。** 全仓只有"解析 SIP008 或 base64/分享链接形状"这一句转写参考行为的描述（[design.md:43](/home/vcup/projects/loimi/docs/models/egress/design.md#L43)），没有"要支持哪些格式、每种支持到什么子集"的清单。
2. **文档自己把格式覆盖登记为未闭合缺口。** §7 U 行的 D-SUB-01 leaf 明写"**每种编码**和 tag 冲突/排序/去重…"[design.md:216](/home/vcup/projects/loimi/docs/models/egress/design.md#L216)，能力矩阵同行写"**编码/合并规则与持久化待细查**"[capability-matrix.md:85](/home/vcup/projects/loimi/docs/capability-matrix.md#L85)。按 Loimi 的证据规则，这算"义务在册"，但**恰恰说明设计阶段没有做这件事**。
3. **没有格式扩展机制。** 出口模型只有 `configure/connect/watch` 三个 seam，用户无法自己加一种格式；"多种多样"若不能靠清单、也不能靠扩展，实际是空的。

**根因**：订阅从未进入需求层——`docs/requirements.md` 中"订阅"**0 次命中**（只有作为"外部 provider 角色"的 provider）。上层没有目标，出口模型只能从 dae 源码倒推行为，于是只写下了"dae 怎么做"，没写下"Loimi 要支持到什么程度"。

### 7.2 "设计是否超出'简单刮削节点'？"——**语义骨架超出了，但只超出一半**

**已经超出（这是 Loimi 的真实优势，且强于 dae）**：

- 六层分报（获取/解析数/拒绝数/候选已验证/发布/缓存持久化）且"不得一个 bool 覆盖"——dae 只有 `{err, updated_at}` 两态。
- 删除 provider / 刷新失败 / 收到空列表是三件事，显式清空另有确认合同——dae 靠配置 diff 间接区分。
- 同名不同凭据是不同运输配置（名称不是身份）——dae 事实上满足但从未写成合同。
- 七态 provider 生命周期（`Fetching/ServingStale/Prepared/Superseded/Active/Retiring/Closed`）+ 发布竞态向量 EG-14——dae 只有"有节点/没节点/有错误"。
- 预算约束"一个失败 provider 不得占满全部工作"。
- 令牌不外泄作为明文要求。

**仍然停在"简单刮削"一侧**：

- 增量（无 ETag/304、无 diff、无"节点身份跨刷新不变"合同）；
- 缓存载体的格式/版本/迁移（dae 也没有，Loimi 也没提）；
- 刷新机制（无定时、无退避、无单订阅语义，dae 同样没有）；
- 订阅元数据（流量/到期）；UA 策略；
- 格式覆盖与扩展；
- 参考缺陷的差异登记（dae 有 8 个静默缺陷，Loimi 一条都没登记）。

**关键失衡**：语义骨架（A 类 7 条）比 dae 强，**但没有一条落到类型/字段/错误码/验收向量上**（B 类 7 条），因此按 Loimi 自己的"可观察行为 + 规范验收"判据，A 类目前也**不可验收**。EG-04 是唯一一条订阅验收向量，它覆盖"登录页 vs 空列表"，**不覆盖**"部分失败""tag 冲突""刷新失败无缓存""删除 vs 空列表"。

### 7.3 一句话结论

> **Loimi 的订阅设计在"不要简单刮削"这件事上已经写对了方向（分层、身份、三操作、回退、隔离、预算、脱敏），但在"多种多样"这件事上基本空白（无格式清单、无扩展机制、无 UA 策略、无元数据），并且全部语义都停在散文层——没有类型、字段、错误码与验收向量，唯一一条订阅向量 EG-04 只覆盖了登录页 vs 空列表，而它所在的文档不在验收链上。需求层（`requirements.md`）对整个订阅能力是 0 命中，这是缺口的根因。**

### 7.4 最小补齐清单（供后续任务拆解，非本文裁定）

按"用户期待 → 可验收"的依赖顺序，建议至少补齐五件：

1. **格式清单 + 每格式的验收判据**（含"解析成功"的四条判据，见 §5.3），落 `requirements.md` 与 `capability-matrix` D-SUB-01 行，替换"待细查"。
2. **格式扩展 seam**：在出口模型声明一个 parser 注入点（内置 + 可选插件），并写明"未知格式必须报 UnknownFormat 而非静默 0 节点"。
3. **六层报告的字段与错误码**，把 D 段的散文变成 `EgressChangeReport`/provider 投影的类型。
4. **订阅元数据合同**：`subscription-userinfo`/`profile-update-interval` 的解析与"有字段无值"的禁令（否则会复制 dae 的 D6）。
5. **dae 缺陷差异登记表**：D1–D8 每条给"修正 / 兼容选项 / 明确不支持"三选一，理由落在可观察行为上。

---

## 8. 证据索引

### 8.1 dae（HEAD `460cec77f4365abfd9ea6fae04b66466dd4861cb`）

- [subscription.go](/home/vcup/projects/dae/common/subscription/subscription.go) — L30-46 SIP008 结构；L48-70 base64 解析；L77-117 分享链接形状过滤；L119-150 SIP008→ss 链接；L152-198 file 分支；L203-216 `Resolution`；L227-298 `Resolve`；L303-320 CacheKey/ProviderKey；L336-355 `fetchSubscription`；L359-369 `resolveSubscriptionNodes`；L372-384 缓存写入
- [subscription_test.go](/home/vcup/projects/dae/common/subscription/subscription_test.go) — L18-62 SIP008 plugin；L64-105 SS2022 PSK；L107-114 明文命名链接
- [subscription_cache_test.go](/home/vcup/projects/dae/common/subscription/subscription_cache_test.go) — L24-70 空 payload 保缓存；L72-98 HTTP 500 保缓存；L100-144 无 tag 缓存；L146-176 成功覆盖；L178-224 登录页不覆盖
- [run_controlplane.go](/home/vcup/projects/dae/cmd/run_controlplane.go) — L131-143 `newSubscriptionResult`；L153-178 `persistFetchedSubscriptions`；L259-265 inline 节点并入池；L288-292 `resolvingfailed`；L293-323 网络等待；L337-402 抓取与汇总；L404-431 缓存清理；L440-452 reload 零节点拒绝；L513-522 无可用节点拒绝
- [run_config.go:108-125](/home/vcup/projects/dae/cmd/run_config.go#L108-L125) — HTTP client 与超时
- [run.go:585-597](/home/vcup/projects/dae/cmd/run.go#L585-L597) — 信号语义（SIGUSR1 reload / SIGUSR2 suspend / SIGHUP 忽略）
- [nativeapi_providers.go](/home/vcup/projects/dae/cmd/nativeapi_providers.go) — L28 inlineProviderID；L36-85 健康注册表；L90-108 providerID/名称；L113-206 provider 投影；L208-261 List/Get
- [nativeapi_nodes_manage.go](/home/vcup/projects/dae/cmd/nativeapi_nodes_manage.go) — L143-147 能力；L152-195 刷新；L197-209 `providerRefreshError`
- [nativeapi_groups.go:25-27,110-117](/home/vcup/projects/dae/cmd/nativeapi_groups.go#L110-L117) — ID 前缀与 nodeIDOf
- [nativeapi_nodes.go:431-500](/home/vcup/projects/dae/cmd/nativeapi_nodes.go#L431-L500) — 节点投影与同链接合并
- [filter.go](/home/vcup/projects/dae/component/outbound/filter.go) — L90-104 失败计数；L125-151 汇总告警；L159-196 建 dialer 集；L201-226 `NodeParseReport`
- [outbound.go:8-36](/home/vcup/projects/dae/component/outbound/outbound.go#L8-L36) — dialer/protocol/transport 注册
- [dialer.go:238-243,342-350](/home/vcup/projects/dae/component/outbound/dialer/dialer.go#L238-L243) — SubscriptionTag vs ProviderTag
- [register.go:30-40,173-186](/home/vcup/projects/dae/component/outbound/dialer/register.go#L173-L186) — 链接规范化与 ID 稳定性注释
- [redact.go:41-61](/home/vcup/projects/dae/common/redact.go#L41-L61) — URL 脱敏
- [config.go:158](/home/vcup/projects/dae/config/config.go#L158)、[decode.go:25,64-66](/home/vcup/projects/dae/config/decode.go#L64-L66)、[parser.go:17-35](/home/vcup/projects/dae/config/parser.go#L17-L35)、[desc.go:11](/home/vcup/projects/dae/config/desc.go#L11) — 配置结构与无重复校验
- [config_layout.go:19](/home/vcup/projects/dae/cmd/config_layout.go#L19)、[config_editor.go:650-700,739-771](/home/vcup/projects/dae/cmd/config_editor.go#L650-L700)、[config_nodes.go:64-104,556-578](/home/vcup/projects/dae/cmd/config_nodes.go#L556-L578) — 配置文件写入与节点名校验
- [handlers_runtime.go](/home/vcup/projects/dae/component/nativeapi/handlers_runtime.go) — L171-201 providers；L203-235 provider；L262-282 refresh
- [handlers.go:196-203](/home/vcup/projects/dae/component/nativeapi/handlers.go#L196-L203) — capabilities
- [types.go:397-415](/home/vcup/projects/dae/component/nativeapi/types.go#L397-L415) — Provider 合同字段
- [operation_store.go:40,109-150](/home/vcup/projects/dae/component/nativeapi/operation_store.go#L109-L150) — 操作与幂等
- [api.md:40-95,261-277](/home/vcup/projects/dae/docs/en/configuration/api.md#L261-L277) — 用户文档
- [proxy-protocols.md:1-17](/home/vcup/projects/dae/docs/en/proxy-protocols.md#L1-L17) — 协议/URI 格式
- [example.dae:167-180](/home/vcup/projects/dae/example.dae#L167-L180) — 配置示例
- [go.mod:85,136](/home/vcup/projects/dae/go.mod#L136) — yaml 为 indirect；outbound fork 替换

### 8.2 Loimi

- [docs/models/egress/design.md](/home/vcup/projects/loimi/docs/models/egress/design.md) — L41-45 §1.4；L61-65 §2 接口；L113-124 §4.1 状态；L185 预算；L189 诊断；L196 EG-04；L206 EG-14；L216 §7 U 行；L237 E9
- [docs/models/egress/GLOSSARY.md:31](/home/vcup/projects/loimi/docs/models/egress/GLOSSARY.md#L31)
- [docs/capability-matrix.md:85](/home/vcup/projects/loimi/docs/capability-matrix.md#L85)
- [docs/requirements.md](/home/vcup/projects/loimi/docs/requirements.md) — 全文无"订阅"；L44 覆盖判据；L131-134 外部 provider
- [docs/acceptance.md:27,30,126](/home/vcup/projects/loimi/docs/acceptance.md#L126)
- [docs/ui/view-inventory.md:969-1009](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L969-L1009) — V-20；[:100](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L100)、[:1906](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L1906)、[:2379](/home/vcup/projects/loimi/docs/ui/view-inventory.md#L2379)
- [docs/ui/information-architecture.md:54](/home/vcup/projects/loimi/docs/ui/information-architecture.md#L54)
- [docs/ui/scope-inventory.md:347,387](/home/vcup/projects/loimi/docs/ui/scope-inventory.md#L347)
- [docs/ui/requirements-mined.md:1040](/home/vcup/projects/loimi/docs/ui/requirements-mined.md#L1040) — R-139
- [docs/ui/data-contract.md:40](/home/vcup/projects/loimi/docs/ui/data-contract.md#L40)
- [docs/ui/offline-resilience.md:256](/home/vcup/projects/loimi/docs/ui/offline-resilience.md#L256)
- [docs/design.md:38](/home/vcup/projects/loimi/docs/design.md#L38)、[docs/model-map.md:130](/home/vcup/projects/loimi/docs/model-map.md#L130)
- [crates/loimi-core/src/](/home/vcup/projects/loimi/crates/loimi-core/src/) — 无订阅/provider 模块
