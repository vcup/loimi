# DNS 模型：解析答案、缓存与名称关联贡献

状态：研究与设计，未实现、编译或运行。本文深入 `L-DNS-01/02/03`、`D-DNS-01/02/03` 的代表行为，并补齐 dnsmasq DNS 角色在同一组 ID 下的参考事实与转换合同（§1.6、§2.4），不替代[完整能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)的逐字段覆盖。约束继承[需求](</home/vcup/projects/loimi/docs/requirements.md>)、[主设计](</home/vcup/projects/loimi/docs/design.md>)及[模型关系合同](</home/vcup/projects/loimi/docs/model-map.md>)；词汇见[名称解析词汇](</home/vcup/projects/loimi/docs/models/dns/GLOSSARY.md>)。

- **F**：固定参考源码已读事实，不表示已测试或 Loimi 已支持。
- **D**：Loimi 设计合同；数值仅在标明“参考默认”或“向量输入”时使用，不冒充已决定的产品默认。
- **U**：未闭合的实现、规范或差分问题；保留原功能范围，不以研究未覆盖删功能。

**规范默认与显式策略分别说明。** 参考行为和测试只证明基准事实；默认解析按实际职能及适用规范工作。用户也可为特定视图配置过滤、发现抑制或受限兼容/实验行为，须说明目的、作用范围、来源和代价，结果不冒充正常权威答案或已完成的标准能力。SHOULD 的偏离须记录理由与影响，MUST 的冲突不能靠命名“兼容”消除；配置可表达受限服务，验证报告同时指出不能成立的合规声称。未核验项列 U，既不无条件复制参考行为，也不以修正默认为由删除有意配置的能力。

## 1. F：证据基线与直接影响

本次只读核对 HEAD；`git status --short` 在两个上游 checkout 上均为空（dae、dnsmasq），Landscape 检出里有两个**未跟踪的辅助脚本**（`disable-landscape-dae-tc.sh`、`reorder-landscape-dae-tc.sh`，均早于本轮研究，未修改任何受跟踪文件），故不能声称其工作树完全干净。未发现仓库内 `AGENTS.md`。Landscape 为 `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`，dae 为 `460cec77f4365abfd9ea6fae04b66466dd4861cb`，dnsmasq 为 `cf08eeee12b0f76a1259736c7795bfae82e08d2c`（§1.6、§8.1）。文末链接固定到这些提交和已读行；源码常量不等于用户部署配置。

### 1.1 角色与缓存隔离不是同一个维度

**F1.** Landscape 一个 flow handler 固定 `flow_id`，每次查询取得完整 runtime snapshot；缓存键是该实例内的 `(canonical name, RecordType)`。解析顺序是 redirect → local → cache → 首个匹配的有序 rule → upstream；没有匹配规则时返回 `NOERROR/empty`，不是超时或 NXDOMAIN。[L1] [L2] [L3] [L19]

**F2.** dae 先执行 request routing，再查缓存，因此 reject 不被旧 cache hit 绕过。基本键为 canonical FQDN+QTYPE，再加 `upstream@完整上游描述` 或 `asis@原目标地址:端口`；不同原目标的 as-is 不能互用答案。同键冷查询通过 singleflight 合并。其节点、订阅、订阅节点解析另有专用匹配：有 subscription tag 时先尝试 `subnode`，未命中再 `node`；订阅地址走 `sub`，上游自身域名经 bootstrap resolver 初始化。[D1] [D2] [D3]

**D.** `ResolutionRole` 表达用途，`ViewId` 表达共享答案语义的范围，`UpstreamScope` 表达本次选定的解析来源；三者不能相互代用。网络 policy-flow 到 `ViewId` 的映射属于装配，DNS 不使用网络流 ID 充当视图、设备或账号。订阅域名、代理节点域名和最终目标域名分别解析，不能因都来自同一插件而合并。

### 1.2 正、负、陈旧答案的实际差异

| 行为 | F：Landscape | F：dae | D：迁移合同 |
| --- | --- | --- | --- |
| 正缓存 | 记录最小 TTL；命中把各记录 TTL 改为该最小 TTL 的剩余值；`elapsed > min_ttl` 才失效 [L2] | 整个消息 Answer/Authority/Additional 的非 OPT 最小 TTL，最高一年；原 deadline 与 fixed-domain override 后 deadline 分开 [D4] | 保留“逐 RRset”与“整消息”缓存选择的显式语义；禁止将 OPT 的 flags 当 TTL |
| TTL=0 | 不插入缓存，也不经该插入路径写 marks [L2] | 正答案仍入缓存，deadline 为当前时刻，可进入 stale 规则 [D4] | 导入配置标明兼容档；不能把 0 统一解释为永久缓存或禁用 |
| NXDOMAIN | 保存空记录和 NXDOMAIN，使用配置的 negative TTL [L2] [L3] | 不缓存：当前 packed cache 只能忠实重放 success；刷新收到被接受的 NXDOMAIN 会撤掉过期正项 [D4] [D5] | 结果必须保留 NXDOMAIN，不得由“没有缓存”推断解析失败 |
| NODATA | `NOERROR/empty` 可缓存，空记录使用 negative TTL [L2] [L3] | 缺所问类型、带 SOA 的 NOERROR 可缓存；TTL=min(SOA TTL, MINIMUM,全部保留记录 TTL,3600)。无 SOA/NS-only referral 不缓存 [D4] | NODATA、referral、无规则空答、策略空答分开记录，即使 wire rcode 相同 |
| 显式 RCODE/运输错误 | NXDOMAIN 以外的显式错误原样返回、不缓存；超时/内部失败转错误结果 [L3] | 非 success 不入当前响应缓存；陈旧刷新失败保留旧项 [D4] [D5] | `ResolutionFailure` 不是“否定答案”；不因 SERVFAIL 覆盖有效地址贡献 |
| 乐观刷新 | 本次已读外层 cache 未提供 stale-while-refresh [L2] | 默认启用，过期窗口内返回 stale，并 CAS 保证一次后台刷新；失败保留，成功负答取代过期正答 [D4] [D5] | FreshDeadline、StaleServeUntil、ReplyTTL、ContributionValidity 分开；陈旧可回答不自动延长路由授权 |

**F3. 参考默认。** Landscape cache capacity=4096、容器保留 TTL=86400 秒、negative TTL=120 秒，监听 TCP 默认启用，DoH 端口=6053；默认上游 plaintext `1.0.0.1:53`。dae optimistic=true、stale window=60 秒、stale reply TTL=30 秒、max cache=65536；stale window=0 在相应配置下可无限陈旧保留并靠容量淘汰，reply TTL=0 则保留原 packed TTL。以上分别来自常量、配置默认与消费路径，不能合并为一个“DNS 默认 TTL”。[L4] [L5] [D4] [D6]

**U1.** 两者均有为性能将多条 RR TTL 收敛到缓存最短寿命的路径；dae packed TTL 允许近似更新，不能直接宣称严格逐秒、逐 RRset 保真。本轮未差分 DNSSEC、CNAME 链、各类 Authority/Additional 组合。Loimi 默认采用何种缓存保真/兼容策略，须在这些 fixture 后确定，而不是复制某个数字。

### 1.3 监听、上游运输与信息损失

**F4.** Landscape wire adapter 只接受单个 IN 查询；ANY/AXFR/IXFR 拒绝，OPT/ZERO 返回 FORMERR，TSIG/TKEY 返回 NOTIMP；保留原 question 大小写用于回复。UDP 按 EDNS 宣告限额编码，TCP 用 16-bit framing、同一 flow handler 顺序回答 pipelined 查询，参考每 flow 上限 256 连接、完整下一帧等待 5 秒。DoH 入口只接受 HTTP/2+HTTPS、配置路径与可选 authority，支持 GET base64url 与 POST DNS body，检查媒体类型、长度和读取超时。[L6] [L7] [L8]

**F5.** Landscape 上游配置包含 Plaintext、TLS、HTTPS、QUIC，带源地址绑定；实验 pool 是运行期开关并受编译 feature 控制，无相应 feature 时回 legacy。**已读明确缺口**：Native adapter 将 `answer.records` 转成 `Lookup`，只记录 truncated；协议错误携带的 SOA 在转换处显式丢弃。外层回复从 records/rcode 重建，不接收上游 TC 或 authority。这里能证明字段在已读链路未贯通，不能据此声称所有 backend/所有报文的运行结果相同。[L5] [L6] [L9] [L15]

**F6.** dae 接受 `tcp/udp/tcp+udp/udp+tcp/tls/quic/https/h3/http3`；plain 默认 53，TLS/QUIC 默认 853，HTTPS/H3 默认 443 与 `/dns-query`。`tcp+udp` 的 UDP 失败可回 TCP，具名 `udp` 只在 TC 截断时升级 TCP；as-is 明确保留自己的运输语义，不因内部构造了 `udp` scheme 就替客户端升级。TCP fallback 重新选择 dialer/transport，不复用旧 UDP forwarder。response rules 可 accept、清空 Answer reject、改上游重查；有递归深度上限。中央返回前校验 question echo。[D2] [D7]

**D.** 一个 `ResolutionAnswer` 必须保留 `rcode`、相关 flags、question、Answer/Authority/Additional、截断状态、来源、有效性及验证状态；`AnswerContribution` 只是从中提取的名称关联，不是完整答案的替代。加密 DNS 上游使用该方向的证书验证，不要求网关设备安装 CA，也不经过应用流量检查用的 TLS 终结。

**U2.** 补全 Landscape 通用 answer envelope 是上游 DNS seam 工作，不在 Loimi 私有复制 resolver；TC/SOA、UDP→TCP、DoH/DoQ wire 保真需要真实 fixture。dae 的 as-is TCP 入口与当前 synthesized UDP 目标之间的完整行为、所有 transport 的 ID/来源地址匹配、DoH3/DoQ 生命周期和 resolved QUIC 依赖尚未全部追完，保留能力而不宣布全通过。

### 1.4 本地域名与 mDNS 的准确范围

**F7.** Landscape local stage 处理 blocked TLD、localhost、LAN suffix、`.local`、反向/特殊 `.arpa` 与 DDR。已读 forward 路径：`invalid/test/onion` 为 NXDOMAIN；localhost 返回 loopback；LAN hostname 从设备目录查询，AAAA 选优先地址；本地 TTL=60 秒。LAN suffix 无记录为 NXDOMAIN，`.local` 无记录为 NOERROR/empty，均不继续上游；redirect 在这些分类之前。[L3] [L10] [L16]

**F8.** 其 mDNS responder 不是通用发现注册表：只回答固定 `landscape.local.` 的 A/AAAA/ANY，从相应入接口的本地地址生成；检查 hop-limit，选择 multicast/QU/legacy unicast，执行 known-answer suppression。参考 TTL 为普通 120 秒、legacy 10 秒；接口集合在 spawn 时装载。不能由 mDNS 文件存在推出服务浏览、跨接口反射、冲突探测或全部主机名发布。[L11] [L17] [L18]

**D.** 本地域名目录是网络模型提供的具名查询 adapter，不是 DNS 拥有设备生命期。本地答案可随目录 revision 更新，禁止塞进普通上游缓存后继续冒充新鲜目录状态。mDNS 使用 link/interface incarnation 范围；其发现/响应记录不默认发布为全网名称路由贡献。产品保留本地域名、DDR、反向记录及 mDNS responder 功能；正常默认与显式局部策略分别验证，后者依 §2.3 报告影响；是否扩展通用 mDNS 发现须另立 leaf，不能默认为已具备。

### 1.5 ipv4only.arpa 的角色、目的与规范默认

**F12.** 用户报告此前抓取失败来自 Landscape 网关的空答案，此为现场报告，未由作者抓包复现。固定版本的精确 `ipv4only.arpa` apex 分支忽略 QTYPE，返回 Local+空 records；`A` 也成为 NOERROR/空答案，现有测试明确断言此结果。无 redirect 提前回答时，local 的 Some 阻止继续上游。这不是所有 `.arpa` 均空答：其他分支含 NXDOMAIN、LAN记录及 public PTR fallthrough。[L3] [L20] [L21] [L22]

**F / D.** 已取得 [RFC 7050](https://www.rfc-editor.org/rfc/rfc7050)与更新它的 [RFC 8880 §7.1](https://www.rfc-editor.org/rfc/rfc8880.html#section-7.1)：普通 forwarding resolver **SHOULD NOT** 特殊处理此名/子域，Loimi 以透传保留上游 DNS64 告知前缀的路径；API/library 的查询 **MUST** 使用目标接口获知的 resolver，不以手工/VPN覆盖替代；显式配套 NAT64 的 DNS64 resolver 才 **MUST** 本地权威回答 A=`192.0.0.170/171`、AAAA=实际前缀合成、其他类型 NOERROR/空（DS普通解析例外）、子域 NXDOMAIN。无 DNS64 的正常路径 AAAA NODATA 并非错误，不能伪造前缀使所有查询正答。这些运行职能与§1.1的业务解析用途角色是不同维度。

**D.** 配置和 interface 必须能区分这些运行职能；接口定向查询携带目标接口存在期及配置来源，缓存/合并不得跨接口混用 Pref64。按 [RFC 8880 §5](https://www.rfc-editor.org/rfc/rfc8880.html#section-5)保留 insecure delegation、特殊 AAAA 不验证 DNSSEC 与 DS正常查询；不扩大成关闭其他名称验证。PTR 要区分 API/library 的本地响应建议、recursive 的默认不特殊处理、DNS64可选提供反向服务与自行合成客户端的强制反向处理。完整适用条件、源码反例及上游修复归属见[专项核查](</home/vcup/projects/loimi/docs/research/ipv4only-arpa.md>)；本轮未实现完整 DNS64/NAT64，也不发送该域名地址的连通性探针。

**F：机制的理由。** [RFC 8880 §§2–4](https://www.rfc-editor.org/rfc/rfc8880.html#section-2)把此查询解释为接口上的客户端与 NAT64 网关之间的前缀发现通信：普通转发保留上游发现路径，DNS64 本地生成则避免已知常量的冗余权威查询及其时延/故障依赖。因此“少发一次上游请求”可支持具备真实前缀的本地回答，却不能单独证明全类型空答正确。**D：策略的理由。** 某视图可能有意抑制自动发现、隔离一个未验证的合成路径，或重现旧客户端行为；这需要比较“按接口正确选 resolver”“只过滤 AAAA”“全部空答”的代价。前者解决前缀来源，第二种保留 A 而抑制该发现机制，第三种还会改变 A 等调用者行为；过滤只抑制这条 DNS 发现路径，不能证明 NAT64 已关闭，也不能强制阻止缓存、RA 等其他前缀来源或已建立流量。**U：历史动机。** 这些是候选用途，不是对 Landscape 作者动机的认定；提交证据及其限度由[专项核查](</home/vcup/projects/loimi/docs/research/ipv4only-arpa.md>)记录。

### 1.6 F：dnsmasq DNS 角色（固定只读 checkout，静态阅读）

**范围与限度。** 参照 `/home/vcup/projects/dnsmasq`，HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`（提交时间 `2026-03-15T16:03:29Z`，`git describe` 为 `v2.93test4-11-gcf08eee`，`git status --short` 无输出；`VERSION` 文件是 git archive 占位符 `$Format:%d$`，不能当版本号）。本稿的 F 事实**只读源码与 man page**：未构建、未启动 dnsmasq、未抓包、未跑其测试；凡标 W 处均为**转引自本轮实验文档**（[v6/RA/DNS 实验](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>)，构建 sha256 `dhcpv4pxe`=123ea6d6…c60cca），本稿不新增实测、也不把 DHCP 面 W 外推到 DNS 面。同一工作区另有仓库内 harness 的树外构建产物（见 [harness/dnsmasq/README.md](</home/vcup/projects/loimi/harness/dnsmasq/README.md>)）；本稿未执行其中二进制。下文“默认”一律指**源码默认编译配置**：`HAVE_DHCP/DHCP6/TFTP/SCRIPT/AUTH/IPSET/LOOP/DUMPFILE` 打开、`HAVE_DBUS/IDN/LIBIDN2/CONNTRACK/DNSSEC/NFTSET` 关闭（[M1] L185-L207），`HAVE_INOTIFY` 在 Linux 上自动打开（[M1] L380-L389）。**用户发行版包的编译选项未知（U）**；因此 DNSSEC、conntrack、nftset 相关条目只是“源码事实”，不能写成“部署已具备”。

**F13. 角色是多职能单进程，DNS 只是其中之一。** 同一二进制同时承担转发/缓存、可选权威服务、DHCPv4/v6、RA、TFTP、PXE/ProxyDHCP 及若干宿主集成；DNS 侧监听只有 UDP 与 TCP 两种（[M3] L1087-L1098）。它**没有**本地迭代递归解析器（只转发）、**没有** DNS64、**没有** mDNS、**没有** 加密 DNS（DoT/DoH/DoQ）监听或加密上游：对 `src/*.c`、`src/*.h`、`Makefile` 检索 `dns-over-https|dnsoverhttps|dns-over-tls|libcurl|openssl|libssl` 无命中，`Makefile` 的加密相关链接只有 DNSSEC 用的 `nettle`/`hogweed`（[M16] L66-L68）；检索 `5353` 无监听；`dns64|ipv4only|pref64|64:ff9b` 与 `resolver.arpa|DDR` 全树无命中；`zonefile|named.conf|master file` 亦无命中。**这些都是本 commit 的阴性检索结果**，不构成“上游永远没有”的断言，发行版补丁与后续版本未知。结论：dnsmasq 的 DNS 覆盖单位是**转发器 + 缓存 + 本地名 + 可选权威**，不是“全套解析器职能”。

**F14. 监听、准入与运输。** 每个监听地址上 UDP 与 TCP 各建一个 socket（[M3] L1087-L1098），TCP backlog 固定 32（[M1] L22、[M3] L961），监听 socket 全部设 `SO_REUSEADDR`（[M3] L945）；地址集合来自 `--interface`/`--listen-address`/`--bind-interfaces`/`--bind-dynamic`（[M17] L293-L330）。UDP 侧对以下情形**静默丢弃、不产生任何错误响应**：短于 DNS 头、`MSG_TRUNC`、`QR=1`（[M4] L1645-L1648）、源端口为 0（[M4] L1660-L1666）。TCP 侧用 2 字节长度前缀：长度为 0 或超过内部缓冲即断开（[M4] L2450-L2453），帧短于 DNS 头则跳过该帧继续（[M4] L2455-L2456），单连接查询数上限 `TCP_MAX_QUERIES=100`（[M1] L20、[M4] L2441），子进程 `alarm(CHILD_LIFETIME=150)`（[M1] L19、[M11] L2186-L2193）。**满槽行为是可观察差异**：没有空闲 TCP 子进程时 `poll` 根本不监听 TCP listener（[M11] L1911-L1926），新连接在内核 backlog 排队而不是收到关闭或错误；默认并发 TCP 子进程 `MAX_PROCS=20`（[M1] L18）。这与 Landscape 的“FORMERR/NOTIMP 显式分类、超限直接关闭新连接”是不同策略，不能互相冒充。出站源端口取自随机端口池（`ftabsize/2`，[M11] L425-L431），受 `--query-port/--port-limit/--min-port/--max-port` 影响（[M17] L193-L216）；`--conntrack` 与 `--query-port`/`--port-limit` 互斥，启动即 `die`（[M11] L220-L231）。到上游的 TCP 连接读超时为 `TCP_TIMEOUT` 的 2 倍（[M4] L2090-L2104）。

**F15. 上游选择与“作用域”的真实形状。** 作用域是**域名后缀**：长后缀优先、按标签边界匹配，`/*example.com/` 才做前缀通配且非通配优先，`//` 只匹配无点名称，`#` 表示“回到标准服务器”（[M7] L106-L283；[M17] L497-L540）。同一名字下按 `filter_servers()` 的固定顺序收窄候选：IPv6 字面 → IPv4 字面 → 全零 → NODATA/NXDOMAIN 字面（`--local=/d/` 或无地址 `--address`）→ 标准 resolv 服务器 → 域名专属上游（[M7] L284-L370、L379-L409，排序常量见 [M2] L576-L582）；字面应答由 `make_local_answer()` 生成，`SERV_ALL_ZEROS` 时填 `0.0.0.0`/`::`（[M7] L411-L477）。每条 server 可带源地址/接口/端口；把 server 写成**主机名**时用系统 `getaddrinfo()` 在启动期解析（[M10] L981-L990），失败即启动失败，若系统解析器又指向本实例则只能超时失败——**参考实现没有内建 bootstrap 防环**，这正是 §2.2 第 5 步要求防止的依赖环。重试侧记录 `last_server`，累计超过 `FORWARD_TEST=50` 次或 `FORWARD_TIME=20` 秒后允许扇出到全部服务器（[M1] L33-L34、[M4] L425-L440）；收到 REFUSED/SERVFAIL 且未处于“发给全部服务器”时换服务器重发（[M4] L1235-L1246）；`--strict-order`/`--all-servers` 改变顺序与扇出（[M17] L443-L453）。

**F16. 应答处理、过滤与 EDE。** 上游 rcode 既非 NOERROR 也非 NXDOMAIN 时**原样返回且不入缓存**（[M4] L781-L788）。被本地目录认得的名字收到上游 NXDOMAIN 时，会被改写成 `NOERROR` 并置 `AA`（[M4] L795-L804）——这是“本地存在即 NODATA”的显式转换，与 §2.3 要求的“策略空答不冒充上游 NODATA”方向相反，导入时不能顺手复制。`--stop-dns-rebind` 命中时**清空三个 section、保留原 rcode**并置 EDE 15（[M4] L826-L838；码表 [M15] L91-L120），即客户端看到“空答案的 NOERROR”而非 REFUSED（W：D8 实测确认，且 EDE 15 只在客户端带 OPT 时附加，不带 OPT 拿到同样的空答案 NOERROR 但无 EDE）；`--do-0x20-encode` 开启后上游回包大小写不匹配时**丢弃该答复并记告警**（“Case mismatch in DNS reply”，</home/vcup/projects/dnsmasq/src/forward.c#L3255>），客户端只看到超时、收不到任何错误码（W：D10b）；畸形应答改 `SERVFAIL` 并置 EDE 0（[M4] L840-L845）；`--bogus-nxdomain` 把命中地址改写成 NXDOMAIN 并置 EDE 15（[M4] L809-L821）；`--ignore-address` 命中则**丢弃该回包继续等**（判定函数 `check_for_ignored_address()` [M6] L1425；调用点 [M4] L1228-L1230）。`--filter-A/--filter-AAAA/--filter-rr` 在回复侧裁剪（`rrfilter()` [M9] L161-L293；[M17] L390-L408），**并在缓存读出侧再裁一次**（[M6] L2046-L2057），被裁掉的 RR 仍留在缓存里。EDE 只在客户端本来带了 OPT（`FREC_HAS_PHEADER`）时附加（[M4] L1957-L1975）。上游回包身份校验：UDP 按 id + 问题名 + 来源 sockaddr 匹配（[M4] L1141-L1220、L3211-L3275）；TCP 额外比对问题类型/类别（[M4] L2161-L2172）。

**F17. 缓存是“单实例、按名字+类型”的一张表，没有视图维度。** 条目结构 `struct crec` 带 `ttd`（绝对到期时刻）与 32 位 `flags`（[M2] L498-L546）。插入走 `cache_insert()` → `really_insert()`；子进程通过管道把条目编组回父进程后由父进程提交（[M5] L661-L687、L690-L900、L955-L1041）。TTL 有**三道互不相同的钳制**：`--max-ttl` 在入缓存与出回复两处都生效（[M6] L752-L753、L834-L835、L1601-L1605），`--max-cache-ttl`/`--min-cache-ttl` 只在插入时生效（[M5] L680-L683，且 `--min-cache-ttl` 被硬顶在 `TTL_FLOOR_LIMIT=3600`，[M1] L40、[M10] L3535-L3537）；DNSSEC 的 DS/DNSKEY 另有 `DNSSEC_MIN_TTL=60` 下限（[M1] L48、[M5] L664-L677）。`TTL=0` 默认不入缓存，除非开启 stale 模式（[M5] L703-L708）。默认可缓存类型只有 A/AAAA/CNAME/SRV，其余需 `--cache-rr`（[M6] L790-L804；[M17] L403-L408）；对 CNAME 的查询所带数据明确不缓存（[M6] L804）。非递归上游（无 RA）、客户端置 CD 或本次应答被判不可缓存时不提交（[M6] L1124-L1132）。**容量**是启动时一次性分配的 `cachesize` 个条目并按 LRU 淘汰（[M5] L175-L196），默认 150（[M1] L39、[M10] L5968），超过 10000 只告警不拒绝（[M11] L874-L882；[M17] L2751-L2767），`--cache-size` 解析上限 5000000（[M10] L3431-L3432）；**负数不是静默路径**：`numeric_check()` 只接受 `0`–`9`，负值在 `atoi_check` 阶段就 `ret_err`（[M10] L753-L755），源码里 `size < 0` 分支是冗余防线而非实际静默钳制路径。同名等值记录默认 round-robin，`--no-round-robin` 关闭（[M5] L1165-L1210；[M17] L853）。**上游缓存在本 commit 未见落盘或启动读回路径**：`cache.c` 内唯一 `fopen` 是 `read_hostsfile()`（[M5] L1428），`cache_reload()` 只重建配置/hosts/DHCP 派生条目（[M5] L1538-L1657）——重启即失缓存；发行版是否另加持久化未知（U）。

**F18. 负答案默认要求带 SOA。** `find_soa()` 从 authority 段取 SOA，负缓存寿命取 `min(SOA TTL, SOA MINIMUM)`，并把 SOA 自身作为 RR 缓存（[M6] L519-L650）。无 SOA 时只有在配置 `--neg-ttl` 的情况下才缓存（[M6] L1092-L1105；[M17] L83-L88）；`--no-negcache` 关闭负缓存（[M6] L1080-L1081；[M17] L848）。NXDOMAIN 可对任意 qtype 复用，NODATA 只绑定被问 qtype（[M6] L1068-L1076）。命中负缓存时把缓存 SOA 按已耗时间递减后放回 authority 段（[M6] L2312-L2335）。SERVFAIL/REFUSED 不进负缓存，超时也不改写为否定答案（[M4] L781-L788）。另有一条捷径：当 `filter_rr` 将要过滤被问类型、而该名字已有别类型缓存时，直接答 NODATA 而不发上游（[M6] L2279-L2298）。**W（D3）确认负缓存寿命确实取 SOA MINIMUM 而非 SOA TTL**：刻意为两者设不同值（300 vs 2），3 秒后再问上游调用数增加，证明缓存 2 秒即失效；回放里 SOA 的 RR TTL 仍 300，不能靠该字段判断负缓存寿命。

**F19. 陈旧答案默认关闭，且回复 TTL 为 0。** `--use-stale-cache` 未配置时不服务陈旧数据；开启后默认只允许过期不到 `STALE_CACHE_EXPIRY=86400` 秒的条目，参数 0 在内部存为 -1 表示无限陈旧（[M1] L70、[M10] L5332-L5348；[M17] L871-L877）。判定在 `is_expired()`：窗口内的过期条目视为可用，但 DS/DNSKEY 永不借用（[M5] L464-L486）。**回复时 `crec_ttl()` 对过期条目返回 0**（[M6] L1597-L1599），并置 `EDE_STALE`(3)（[M4] L1957-L1959、L2724-L2726）。刷新时机：UDP 路径先答复客户端、再以 `fd=-1` 发起一次上游刷新（[M4] L1991-L2014）；TCP 路径在发出 stale 答复后**关闭该连接**再刷新（[M4] L2758-L2777）。参考实现没有独立的“失败重查定时器”，每次 stale 命中都触发刷新；这与 RFC 8767 §5 的示例方法（四个定时器）不同，属实现选择而非规范义务。**W（D5）确认 stale 返回 TTL=0 + EDE 3，且每次都触发上游刷新**；这是 [RFC 8767 §4 MUST（过期记录 TTL 必须 >0）](https://www.rfc-editor.org/rfc/rfc8767.txt) 的规范冲突，Loimi 的 `ReplyTTL` 必须 >0 并在验收断言 `TTL≠0`（关键缺陷，见 DNS-28）。

**F20. 本地名来源与 TTL 语义。** 来源包括 `/etc/hosts`（`HOSTSFILE`，[M1] L49）、`--addn-hosts`/`--hostsdir`（inotify 自动重读，[M17] L52-L66）、`--host-record`（[M17] L689-L705）、`--interface-name`/`--dynamic-host`（应答时按当前接口地址生成，[M6] L1937-L1995）、`--synth-domain`（合成 A/AAAA 与 PTR，[M17] L765-L774）、DHCP 租约名（`cache_add_dhcp_entry()`，[M5] L1748-L1832）、以及 CNAME/TXT/MX/SRV/NAPTR/CAA/`--dns-rr` 等配置记录（[M17] L653-L745）。**本地/配置/租约应答 TTL 默认为 0**（[M17] L71-L80；代码上 `local_ttl` 仅在被选项赋值时非零，[M10] L3538-L3548），`--local-ttl`/`--dhcp-ttl` 才给非零值。`--localise-queries` 只对 **IPv4** 且只对 hosts/interface-name/dynamic-host 这类本地数据按“查询目的地址所在子网”裁剪（[M17] L335；[M6] L1959-L1978、L2006-L2078）。为使“本地存在”不被上游 NXDOMAIN 遮住，本地名会额外生成父级空条目（`make_non_terminals()`，[M5] L1834-L1905），这正是 F16 那次 NXDOMAIN→NODATA 改写的前提。

**F21. 权威角色默认编入，但不等同完整权威服务器。** `--auth-server`/`--auth-zone` 指定的接口或地址上的查询直接由 `answer_auth()` 回答（[M12] L99-L140；路由分支 [M4] L1836-L1858，[M17] L262-L276、L969-L1030），zone cut 的 DS 查询例外、仍走父区解析。AXFR 只有在配置 `--auth-sec-servers` 或 `--auth-peer` 时才受理，否则 `answer_auth()` 返回 0 后**控制流落回普通转发路径**，把 AXFR 当普通查询发给上游（W：D9 实测未授权 AXFR 被泄漏给上游，客户端收到上游答复而非无应答）；`auth-peer` 存在时来源不匹配才只记日志返回 0。源码自述权威侧“can't do DNSSEC”（[M4] L1839-L1842），且应答中 AD 被清（[M12] L866-L867）。作者未在代码或 man 中承诺权威角色的 DNSSEC 签名，故“参考实现可做权威 + DNSSEC”不成立。Loimi 已裁定纳入权威角色（2026-11-25），因此 AXFR 拒绝必须在本职能内终结（显式 REFUSED），不能“return 不处理”就让报文落到转发路径。

**F22. DNSSEC 是本 commit 的编译可选项（默认关闭）。** 打开 `HAVE_DNSSEC` 后：缺信任锚直接 `die`，且缓存不得小于默认 150（[M11] L205-L209；[M17] L885-L960）；校验入口 `dnssec_validate_by_ds()`/`prove_non_existence_nsec3()`/`dnssec_validate_reply()`（[M13] L716、L1554-L1600、L1974-L1990）；开 `--dnssec` 时自动启用快速重试（[M10] L6115-L6121）。`--proxy-dnssec` 只复制上游 AD 而不校验，man 明确“缓存 AD 在技术上不可能总是正确”并建议配 `--cache-size=0`（[M17] L945-L952）。默认（未编译 DNSSEC）时 `process_reply()` 会清掉非签名的 AD（[M4] L762-L764）。

**F23. EDNS 与“会把答案变成不可缓存”的元数据注入。** 客户端宣告的 UDP 尺寸被夹在 `[512, edns_pktsz=1232]`（[M4] L1880-L1887、[M1] L23）；向上游转发时把自己的 `edns_pktsz` 写回 OPT（[M4] L517、[M8] L119-L124）；若客户端本来没有 OPT 而参考添加过，回复前会剥掉（[M4] L733-L740）。DO/AD/CD 被折叠进 `frec` 标志参与去重（[M4] L1891-L1898、[M2] L788-L800）。会改写上游可见客户端元数据的注入族：`--add-mac`（EDNS 65001）、`--add-cpe-id`（65074）、`--strip-mac`、`--add-subnet`/`--strip-subnet`（ECS 8）、`--umbrella`（20292）（[M15] L81-L86、[M8] L271-L573；[M17] L793-L843）。缓存行为须按选项分开：`add-mac`、按查询源地址生成 ECS 及 `umbrella` 会置不可缓存（`FREC_NO_CACHE` → `no_cache_dnssec=1`，[M4] L1424-L1428；提交前拒绝见 [M6] L1124-L1132）；固定地址 ECS 与 `add-cpe-id` **不置该位**，第二次同键查询可命中缓存。`strip-*` 的剥离行为另记，不能混入“所有注入都不可缓存”。ECS 与回包不匹配时整包丢弃（[M4] L727-L731）；参考只在部分注入上用“不缓存”回避缓存键缺维度的问题。**未发现** NSID、EDNS Cookie、TCP Keepalive、EDNS Padding 的收发实现（阴性检索）。EDE 见 F16。

**F24. 观测是进程内计数器与文本日志，不能按请求追溯。** `metrics.h` 共 30 个计数器，其中 DNS 侧 7 个：`CACHE_INSERTED/CACHE_LIVE_FREED/QUERIES_FORWARDED/AUTH_ANSWERED/LOCAL_ANSWERED/STALE_ANSWERED/UNANSWERED_QUERY`（[M14] L18-L25）；另有 `CHAOS TXT *.bind` 统计名（[M10] L6096-L6113；[M5] L1906-L1996）与 `SIGUSR1` 日志转储（[M17] L2376-L2400）。这些计数存于 daemon 结构，`cache_reload()` 会重置其中两项（[M5] L1556-L1557）；**未见写入磁盘的路径**（结构性观察，非运行验证），因此不支持跨重启对账，也不表达单次查询的输入/来源/revision。

**F25. “按客户端来源改变答案”的实际范围比 requirements 措辞更窄，且“四类来源相关性”不完整。** 全树检索显示 `match_netid()`/`option_filter()`/`run_tag_if()` 只被 `dhcp*.c`/`rfc2131.c`/`rfc3315.c`/`radv.c` 调用，**DNS 应答路径没有任何 tag 匹配**（阴性检索，对照 `dhcp-common.c`）。dnsmasq DNS 侧真实存在的来源相关性是**五类**（不是四类）：

- (a) 按监听地址/接口分监听器（`create_listeners()` 每接口地址各建 UDP+TCP 一对 socket；同一监听器内不做来源区分）。
- (b) `--local-service[=net|host]` 的源网段/本机限制：不匹配时 UDP/TCP 都**静默丢弃、无任何响应**（UDP 侧只告警一次）。**`=host` 走的是“只监听 lo + NOWILD”而不是准入检查**：`OPT_LOCALHOST_SERVICE` 在 `forward.c` 中**从未被读取**（全树仅定义/置位/复位/日志 4 处，无准入判定）；并且当配置了 `interface`/`except-interface`/`listen-address`/`auth-server` 任一项时，`local-service` 被**静默 reset**（</home/vcup/projects/dnsmasq/src/option.c#L6303-L6315>）——安全策略无声消失。Loimi 必须把“未配置即安全”的默认姿态显式声明为策略而非常量，且来源不匹配必须登记客户端可见差异（不是静默丢弃）。
- (c) `--localise-queries` 对本地数据做 IPv4 子网裁剪；裁剪依据是**查询目的地址所在子网**，不是客户端源地址（W：D7）；且开启后抑制 auth-zone 直达。
- (d) ECS/MAC 注入改变**上游可见**元数据（F23）。
- (e) **（新增第五类）RA 通告面的 tag 选择**：RDNSS/DNSSL 复用 DHCPv6 `dhcp_opts6` 并经 `option_filter(parm.tags, …)` 按 tag 过滤（</home/vcup/projects/dnsmasq/src/radv.c#L454-L470>、</home/vcup/projects/dnsmasq/src/radv.c#L297-L300>），即 DHCPv6 的 `dns-server`/`domain-search` 一旦带 tag，RA 通告内容就随接口名 + range tag 变化。这是“客户端从 dnsmasq 得到的 DNS 配置”的一部分，不是 DNS 应答，但属于 DNS 服务面。
- **（另记）conntrack mark 准入**：`connmark-allowlist` 按入向 conntrack mark 决定是否服务 DNS（</home/vcup/projects/dnsmasq/src/forward.c#L1906-L1914>），是**唯一能在 DNS 侧按外部标记改变服务与否的机制**，但需 `HAVE_CONNTRACK`（默认未编译）。它是否属 Loimi 视图选择输入须单独判定（U8）。

因此“把 dnsmasq 的 tag/子网选择上游或应答内容转成视图规则”需先纠正前提：**DNS 应答本身并不按 tag 变化**（tag 条件属于 DHCP option 发放以及 RA 的 RDNSS/DNSSL 选择）；DNS 侧的等价物是“监听器/源网段/目的地址 → 视图”的装配映射。方向与[需求第 28 行](</home/vcup/projects/loimi/docs/requirements.md#L28>)“dnsmasq 特有的配置化匹配方式（如按 tag/子网选择上游或应答内容）须转换为解析视图规则语义”一致，但要求按实际机制而非名称迁移。

**F26. 与本项目已确认的规范回归交叉核对。** 下表只说明“参考默认与规范的相对位置”，不把参考当标准；“规范原文”一列均为本轮实际取得的 RFC 文本。

| 名称/条款 | 规范原文要求 | 本 commit 默认行为 | 判定 |
| --- | --- | --- | --- |
| `ipv4only.arpa.`，普通转发器 | RFC 8880 §7.1 / RFC 7050：转发解析器 SHOULD NOT 特殊处理（§1.5） | 无任何特殊分支，按普通名字转发/缓存 | **默认符合**；这同时是 §1.5 正常路径的第三个交叉证据：Landscape 在该名上返回空答（§1.5 F12）、dnsmasq 与 dae 都不特殊处理。dae 侧本轮另做阴性检索：对固定 HEAD `460cec7` 的 605 个 `.go` 文件检索 `ipv4only`、`dns64`、`pref64`、`64:ff9b` 四个词（不区分大小写）无命中（[dae 仓库](</home/vcup/projects/dae>)） |
| 无 SOA 否定应答 | RFC 2308 §5：“Negative responses without SOA records SHOULD NOT be cached” | 默认不缓存，需 `--neg-ttl` 显式开启（F18） | 默认符合；`--neg-ttl` 是显式兼容项，不得变成 Loimi 默认 |
| 负缓存 TTL 与回放 | RFC 2308 §3/§6：TTL 取 `min(SOA TTL, MINIMUM)`；回放时递减并附 SOA | 同（F18） | 符合 |
| SERVFAIL 缓存 | RFC 2308 §7.1：MAY 缓存，但“MUST NOT cache it for longer than five (5) minutes”，按 `<query name, type, class, server IP>` | 不缓存 | 符合（选择了 MAY 中的“不缓存”） |
| 陈旧应答 TTL | RFC 8767 §4：“MUST set the TTL of each expired record in the message to a value greater than 0, with a RECOMMENDED value of 30 seconds” | 过期条目回复 TTL=0（F19） | **规范冲突**：不可照搬；Loimi 的 `ReplyTTL` 须显式且 >0，并在验收中记录该差异 |
| `localhost.` | RFC 6761 §6.3-4：缓存服务器 SHOULD 对地址类查询给环回、其他类型给否定 | 无特殊分支，依赖 `/etc/hosts` 等本地数据（阴性检索） | 默认不满足 SHOULD；是否由部署的 hosts 兜住属 **U** |
| `invalid.` | RFC 6761 §6.4-4：SHOULD 直接给 NXDOMAIN（该条**未**要求提供开关） | 无特殊分支，默认转发上游 | 默认不满足 SHOULD；`--local=/invalid/` 可手工表达 |
| `test.` | RFC 6761 §6.2-4：SHOULD 直接给否定，并 SHOULD 提供**默认关闭**的上游解析开关 | 无特殊分支，默认转发上游 | 默认不满足 SHOULD；“默认关闭的开关”无对应物，只能在导入时显式造一条规则 |
| 私有地址反向域 | RFC 6761 §6.1-4：SHOULD 默认直接应答并提供默认关闭的上游解析开关 | 默认转发；`--bogus-priv`（默认关闭）对 `private_net()`/`private_net6()` 列出的非全局路由前缀给 NXDOMAIN（[M17] L346-L350、[M6] L1924-L1932、L410-L445） | 只满足“提供开关”一半，默认行为不与 SHOULD 对齐 |
| `.onion` | RFC 7686 §2-4：缓存服务器“MUST generate NXDOMAIN for all such queries” | 无特殊分支，默认转发上游 | **默认不满足 MUST**（除非部署显式配置 `--server=/onion/` 类规则）；Loimi 须按角色显式实现并在报告中区分“默认不满足”与“显式策略” |

**U6.** 上述 RFC 6761/7686 判定只针对“未加配置的默认行为”，不评价用户现有部署是否已用 `--server=`/`--local=` 补齐；现场配置仍需核对。**U7.** `--use-stale-cache` 与 NXDOMAIN/NODATA 的交互（过期否定答案是否可服务、是否置 EDE 19）本轮未逐路径确认；`EDE_STALE_NXD` 在代码中只出现在 EDE 名称表（[M5] L2286），不能据此断言行为。

## 2. D：一个可独立调用的深 module

DNS module 的 interface 隐藏规则顺序、上游运输、重试、缓存、同键合并和贡献账本；调用者无需选择具体 cache/map 类型。

```text
resolve(Query, ResolutionContext) -> ResolutionResult
configure(DnsChange, expected_dns_revision) -> DnsChangeReport
contributions(SnapshotRequest | ResumeCursor) -> ContributionStream
```

`DnsChange` 包括规则/视图配置与有作用域的 `Invalidate / Flush / Refresh`；只读 check 返回解析报告，不隐式刷新缓存。管理模型负责认证、配置操作编排、调用相应持久化 adapter 与操作追踪；DNS 拥有本域配置/缓存 schema、校验与恢复语义，分别返回持久化和运行应用结果。管理不变成 DNS 账本或业务数据库的 owner。测试通过同一 interface 注入受控上游、目录、时钟和 contribution consumer；这些是实际会变化的 seam，不给纯解析 helper 增加公共 trait。

### 2.1 输入、结果与所有权

| 数据 | 必需含义与缺失行为 |
| --- | --- |
| `Query` | 原始 question 与规范化 name/QTYPE/QCLASS；RD/CD/DO 与已解析 EDNS 影响因素；原始 wire 中可保留但不理解的扩展。transaction ID/原大小写是回复关联，不用作缓存身份 |
| `ResolutionContext` | `role, view_id, expected/admitted dns_revision, deadline, cancellation`；as-is 需原目标和入站运输；接口定向特殊查询另带 `interface incarnation / network resolver config revision`；节点/订阅角色只接收其所需名称、来源 tag 等事实，不收业务凭证 |
| `CacheIdentity` | `view + purpose/cache-domain + resolver function/revision + canonical question + answer-affecting options + selected upstream/asis scope + effective policy revision`；接口发现另含接口/resolver配置身份。产品不强制直接拼接所有字段；可用已校验等价类，不能未经证明省略 |
| `ResolutionResult` | `Answer / Rejected / Failure`；Answer 再分 Positive/NXDOMAIN/NODATA/Referral/Local/PolicyEmpty，并保留 wire envelope；包含 matched rule、actual upstream、transport attempts、cache fresh/stale、剩余有效性 |
| `ResolutionFailure` | InvalidQuery、UnknownView、BootstrapUnavailable、UpstreamTimeout、ProtocolFailure、ResponseMismatch、RequeryLimit、BudgetExceeded、Canceled；错误上下文可显示运输路径，不泄露订阅令牌 |
| `DnsChangeReport` | 新配置是否验证/发布、旧查询影响、cache 保留/撤销范围、贡献水位。资源安装或投影错误另列，不能将 DNS 解答成功等同内核状态成功 |

影响答案的 EDNS/QCLASS/flags 若没有可靠 key 规范化，**D** 选择 bypass shared cache/singleflight 而非猜测等价。wire adapter 在交入 module 前完成 framing 和长度检查；module 不保存可变调用者 buffer。接受答案时核验 question、响应身份和适用来源，不能仅靠 16-bit ID。

**F / U3.** 已读 dae key 只有 name/type/upstream scope，但乐观刷新保留 initiating query 的 OPT；Landscape 外层 lookup 只交 name/type。可确认 interface 中缺少部分查询影响因素；是否已被外围限定、实际会否交叉服务 ECS/DO/CD 答案尚未证实。须用两个相同 name/type、不同 ECS/DO/CD 查询验证；不能把源码注释中的“透明转发”写成已验证保证。[D1] [D5] [L1] [L9]

### 2.2 正常端到端流程

1. **入站归属。** listener/透明入口 adapter 校验报文，显式决定 role/view/as-is 原目标；不认识来源设备时仍可按配置的普通视图解析，不探测 CA。
2. **固定语义。** query admission 固定 DNS 配置快照与 cache mutation token。已有 TCP 连接上的下一条独立 DNS 查询可取新配置；不能在一个查询的 response requery 中途随意混用新规则。
3. **规则分类。** 先由运行职能和名称/QTYPE 得到规范基线及接口要求，再按 §2.3 执行该视图显式策略；基线分类本身不先发上游请求。未选择改写时走正常路径，策略终结时返回具名 PolicyEmpty/Rejected，不能由隐含 local 空答替代。普通 redirect/local/request-rule 的优先关系在编译计划中明确；reject/过滤在可交付缓存命中前判断，response 规则仍处理实际答案。redirect metadata passthrough 是首匹配规则的决定，不能继续用更宽 redirect 抢回；Landscape 只允许 NS/SOA/TXT/MX/CAA 该例外，HTTPS/SVCB 等仍截留。[L12]
4. **缓存/合并。** 形成完整 cache identity。fresh 立即答；eligible stale 先返回受限 TTL 并触发一次 refresh；miss 同键合并。共享工作不因一个 waiter 取消终止所有 waiter，但须有 module lifetime 与总预算，最后 waiter 离开是否继续作为 refresh 由配置明确。
5. **上游尝试。** 按 role 解析上游/节点地址，防 bootstrap 依赖环；每次选择运输和实际 endpoint，执行出口约束。retry 预算包含拨号、读取、TC fallback、response reroute；不同错误不一律重试，不超总 deadline 再返回成功。
6. **接受与发布。** 验证响应，执行 response rules、地址族过滤及可能重查，计算缓存有效性。cache 和 contribution ledger 的同一 accepted-answer mutation 原子提交；若 token 过期，不写新缓存或发布贡献。此时贡献只陈述解析后过滤/拟回复状态，尚无发送结果；向客户端发送与网络 projection 安装也分别报告。
7. **交付。** wire adapter 补 requester ID/大小写、按运输封装和接收限额截断；逐次记录 delivery 的本地发送成功、失败或取消，可关联 contribution ID，不按waiter另建cache owner。UDP本地send成功不证明客户端实收；实收状态保持unknown，不额外要求DNS ACK。一个waiter取消不改变另一个的交付记录，客户端断开不把成功解析改成 NXDOMAIN。

### 2.3 视图内的显式特殊名称策略

以下是 **D 候选语义**，不是已经冻结的选项名或新增全局 Policy。`DnsView` 持有本视图的运行职能、上游及有序 `DnsRule`；规则复用名称/QTYPE 匹配，在需要时附具名特殊用途的 typed action。网络策略流组可选择 view，listener/接口等也可作为选择输入；它不是 TCP 连接、DNS transaction，也不自动成为 Pref64 的接口作用域。接口发现仍须带真实接口存在期、该接口获知的 resolver 与配置 revision，不能用 flow ID 替代。

| 视图内决定 | 实际输入 → 效果 | 必须说明的来源、边界与代价 |
| --- | --- | --- |
| `Normal`（缺省） | 名称/QTYPE + 运行职能 + 必需接口配置 → §1.5 的正常解析/生成路径 | 转发保留上游答案；DNS64 用实际前缀；没有合成能力时不自行造 AAAA。显式 Normal 例外可免受本视图较宽 DNS 内容过滤规则影响，但不越过网络硬约束 |
| `FilterTypes` | 精确特殊名称范围 + QTYPE 集 + 明确 response action → 仅命中类型拒绝或策略空答 | 必填目的/理由与配置来源，如管理员要求对该视图抑制 AAAA 发现；未命中 A/DS 等继续 Normal。拒绝用 REFUSED；选择空答则 NOERROR/空 Answer、内部标 PolicyEmpty，不能伪造上游 NODATA |
| `CompatibilityEmpty`（显式启用） | 明确名称范围（apex/是否含子域）、QTYPE 集或显式 all、导入/实验来源 → 受限兼容空答 | 允许重现指定空答形状；不是无范围的总开关。报告每种受影响类型、发现不可用及标准偏离；all 包括 DS 或子域时相应正常合同也被替代，不能仍声称满足 §1.5 |

每条有效决定附 `view/rule id + revision、intent/reason、config source、matched name/type、effective action、baseline difference`，并说明启停及有效期（持续到撤销或显式到期，不默认凭空选择分钟数）；来源可为用户编辑或具名导入配置，不把推测的旧作者动机写进理由。请求记录另列实际 answer source（upstream/local DNS64/policy），不能把配置来源伪装成权威来源。导入报告列出正常职能与显式兼容策略的预期差异，按调用方已选导入模式生成配置；不能静默把旧硬编码空答变成所有 view 的默认，或声称切换 Normal 无行为变化。理由证据缺失时标 unknown/兼容复现目的，不代替原作者认定意图，也不把旧全类型空答改成“没有 DNS64”的事实。规则数量沿用原有预算，不为每个特殊域名建立独立全局开关。

**优先级与声称。** prepare 先计算运行职能的规范基线，再编译唯一有序的视图规则决定（首个匹配的显式 Normal/过滤/兼容动作终结该策略选择），然后进入其正常解析或策略响应路径；它不是“先请求上游再丢弃”的强制流程。普通通配 redirect/local 分支不能在后续偷偷改掉已经选定的特殊名称决定；导入有重叠时展示具体胜者与效果。运行职能的 MUST 不因后置策略而消失：DNS64 上抑制 AAAA 时可配置为受限服务，但报告 `discovery-suppressed`，不能同时批准“该视图提供标准正常前缀发现”的声称；已有 NAT64 数据面是否可用由网络 owner 另报。要求该能力必须成立的部署配置发生冲突时拒绝发布该组合；明确选择受限服务时保留策略及差异。SHOULD 偏离保存具体理由/影响；不是有一个 reason 字符串就证明偏离合理。

**最小正常路径。** 网络策略流组 G1→view V1、G2→V2；两者都声明 forwarding。V1 缺省 Normal，V2 仅对 `ipv4only.arpa. AAAA` 选择 FilterTypes/PolicyEmpty。入口先选 view 并固定 revision：V1 的 A/AAAA 发给其正确上游，返回固定 A、有效合成 AAAA 或真实 NODATA；V2 的 AAAA 本地返回策略空答且不发上游，V2 的 A/DS 仍按 Normal。每次查询返回决定/来源和 wire 结果，管理面显示 V2 抑制的是该发现路径；网络投影不从策略空答生成地址，也不宣称 V2 网络不存在 NAT64。策略复用同一 `resolve/configure` interface，caller 不重建特殊域名判断链。

**wire、缓存与贡献。** 策略空答不伪造权威 SOA/NSEC、签名、验证成功或非授权的 AA；本候选策略响应 AD=0，保留真正上游否定答案的独立来源与有效期。策略生成的 NOERROR/空 Answer 同时记录内部 PolicyEmpty，不能伪装超时/SERVFAIL或把名字不存在当作过滤证据；正常上游的同形响应仍按其真实来源分类。候选的合成空答不放入上游负缓存，也不捏造 negative TTL；默认不缓存此策略结果，只重用有版本的规则决定。若后续需要缓存策略结果，必须另定可见寿命和失效合同，不能借原负答 TTL 延长策略。内部决定的有效期不是 wire negative caching TTL；空 Answer 本身没有可供设置的 RR TTL，也不能靠清 Loimi cache 清掉客户端缓存。普通客户端仍可能把 NOERROR/空 Answer 当成 NODATA，EDE 可能被丢弃或忽略；内部 provenance/日志不使这种响应语义无损。客户自身可能缓存/重试，恢复配置不承诺能清远端缓存。

**F / D：EDE 可解释而不授权改写。** 本轮已读 [RFC 8914 §§2–3、4.16–4.19、6](https://www.rfc-editor.org/rfc/rfc8914.txt)：请求含 OPT 时可带 EDE；15 对应运营者安全阻断、17 对应客户端请求过滤、18 对应未授权客户端的 REFUSED，不能仅因动作名叫 Filter 就选17。EDE 不改变 RCODE 处理，也不证明答案认证或客户端已识别策略。D：只有原因确实匹配已核查代码语义时附加 EDE，否则不强配一个代码；保留本地诊断，必要时给不泄露私密配置的简短说明。可选 EDE 不能把违反特殊名称基线的空答变成标准正常回答。

**更新与恢复。** cache/singleflight identity 含 view、解析用途、运行职能（forwarding/iterative/DNS64/API-library）及其语义 revision、QTYPE、有效策略 revision；同名 view 改变运行职能不继承旧身份。接口发现另含接口存在期/获知 resolver 配置与前缀有效性，按需分域，不把所有 DNS 查询强绑一个接口。不同策略结果不共享 waiter 答案，旧缓存也不能绕过新过滤。策略发布推进受影响 scope 的 mutation barrier，撤销旧可交付地址贡献；仅部分地址仍可用时以完整新集合替换 owner，不按 IP 删除其他 view 的贡献。旧在途查询可按明确的 admission 快照完成回复，但不能提交已失效缓存/贡献；要求立即停旧交付的变更须先协调取消/发送边界，已发响应不能撤回。PolicyEmpty 不产生地址贡献，kind/source/disposition 与投影安装结果仍分别报告；撤销贡献不自动销毁既有 NAT/通道。恢复 Normal 后只复用语义和剩余寿命均可证明的正常答案，否则重查，不把策略空答转成真实 NODATA。

`DnsChangeReport`/只读 check 展示预期与有效 view/rule revision、匹配示例、选择来源、声称冲突、持久化/发布/缓存失效/贡献撤销水位各自结果。发布失败保留旧有效策略并报告差异；重启从持久配置重建规则，接口存在期与前缀重新核验，不能把上次“发现可用”恢复成当前事实。尚未确定的选项编码、完整策略响应 TTL/EDNS/DNSSEC 矩阵及标准兼容组合列 U；这里提供可评审、待实现的正常流程和明确扩展位置，不宣称完整 DNS64/NAT64 已实现。

### 2.4 D：dnsmasq DNS 角色的转换合同

**需求逐条对账。** [需求第 28 行](</home/vcup/projects/loimi/docs/requirements.md#L28>)的四项 DNS 覆盖要求与“不能直接移植 dnsmasq 术语”的约束，在本文的落点如下；每行都指向**待实现**条款与**未运行**向量，不表示已达标。

| 需求子项 | 参考事实 | 本文落点 | 验收向量 |
| --- | --- | --- | --- |
| 本地转发与缓存 | F17、F18、F19、F23 | §2.1 `CacheIdentity`、§3 状态机、§2.4 TTL 三量与负/陈旧条款 | DNS-26、DNS-27、DNS-28 |
| 按客户端来源的条件行为 | F25 | §2.4“接口/监听器粒度”行 + §2.3 视图选择输入 | DNS-29、DNS-31 |
| 本地名/hosts 导入 | F20 | §2.4“本地名默认 TTL=0”行、§5.1 本地贡献 | DNS-32、DNS-33 |
| 与已确认规范回归一致的答案语义 | F26 | §1.6 F26 九行对照 + §1.5 | DNS-16～DNS-21（既有）、DNS-27、DNS-28 |
| tag/子网匹配→视图规则、不得移植术语 | F15、F25 | §2.4 前两行 + “装配与迁移”段 | DNS-29、DNS-33 |
| 权威与 DNSSEC 角色（参考具备，需求未列；**2026-11-25 用户已裁定「均纳入」**） | F21、F22 | §2.4 两行；按新增职能维度处理 | DNS-39（权威/AXFR，仅参考侧 W）；DNSSEC 尚无向量（U8 仍含该项） |

§1.6 的事实如何进入本模型，逐条给出落点。**全部是待实现合同**，不表示 Loimi 已具备任一项。原则：覆盖单位是**可观察行为 + 规范验收**，不是逐 flag 复刻；参考行为只证明基准，不证明正确。凡与规范冲突处按 F26 显式记录差异，不静默照搬。

| 参考行为（F） | 在本模型中的落点 | 明确不承诺 |
| --- | --- | --- |
| 单实例缓存、无视图维度（F17） | 缓存实体必须显式携带 `view` 与 `CacheIdentity` 的全部答案影响因素（§2.1）；“一张表”只能作为**单视图装配**下的退化形态 | 不把“按域名后缀作用域”当作 `ViewId`；不以“参考只有一个 cache”为理由省略 view 维度 |
| 按域名后缀选上游（F15） | 编译为 `DnsView` 内有序 `DnsRule`：最长后缀优先、标签边界匹配、通配需显式；字节级 `server`/`local`/`address` 语法不进入配置面，导入时翻译为规则并保留来源 | 不承诺 `#`（回到标准服务器）这类专有语法；其语义须表达为“引用视图默认上游”并单独验收 |
| 字面应答与“本地即 NODATA”（F15、F16） | 归入 `Local` 与 `PolicyEmpty` 两类具名结果，按 §2.3 记录 `matched rule / reason / baseline difference` | 不复制“上游 NXDOMAIN 改写为 NOERROR+AA”的隐式转换；若需等价效果，须作为显式规则并在报告中标为本地答案 |
| 负答案要求 SOA（F18） | Negative 结果必须保留 authority 段 SOA 与原 rcode；`--neg-ttl` 等价能力只作**显式配置**，默认保持“无 SOA 不缓存” | 不把 `neg_ttl` 设为产品默认；不因参考可配就把它当成 RFC 2308 允许的默认 |
| 陈旧答案回复 TTL=0（F19） | `ReplyTTL` 独立于 `StaleServeUntil`；**Loimi 的 stale 回复 TTL 必须 > 0**（RFC 8767 §4 MUST），并在报告中记录与参考的差异 | 不复刻 TTL=0；不因参考行为把 stale 当新鲜事实或延长贡献有效期 |
| 每次 stale 命中即刷新（F19） | 刷新去重与失败重查按 §3 状态机与 §4 预算执行；“每次命中都刷新”只是参考实现选择 | 不承诺与参考相同的上游请求数量；也不承诺 stale 命中必然产生一次上游请求 |
| EDE 仅在客户端带 OPT 时附加（F16、F23） | 按 §2.3“原因确凿才附加”的合同；EDE 不改变 RCODE，也不作为策略授权证据 | 不把参考的 EDE 码表当语义清单；不对无 OPT 客户端伪造 EDE |
| `--stop-dns-rebind` 清空答案但保留 NOERROR（F16） | 可作为视图内显式 `FilterTypes`/受限策略，来源与代价必须记录；**默认不开** | 不把“空答案 NOERROR + EDE 15”当作标准拒绝语义，不称其为 REFUSED 等价物 |
| 元数据注入使答案不可缓存（F23） | 若要 ECS/MAC 注入，这些字段必须进入 `CacheIdentity`，或显式拒绝缓存（§2.1 已取“无可靠规范化则绕过共享缓存”） | 不以“参考不缓存”替代 Loimi 自己的 key 合同；参考的不缓存只是回避问题 |
| 本地名默认 TTL=0（F20） | `Local` 答案的有效期须显式声明；0 表示下游不应缓存，不等于永久有效，也不生成长期地址贡献（§5.1） | 不把本地名答案塞进上游缓存冒充新鲜目录状态；不默认沿用参考的 0 |
| 接口/监听器粒度的来源相关性（F25） | `ResolutionContext` 携带 listener/接口存在期与来源网段事实，由**装配**映射到 `ViewId`；DNS 不用 flow ID 或设备身份。第五类（RA 面 RDNSS/DNSSL 的 tag 选择）与 conntrack mark 准入单独判定是否属 DNS 视图选择输入（U8） | 不承诺“按客户端 tag 改变 DNS 应答”；参考无此能力，Loimi 若需要须先定义新的视图选择输入与验收 |
| 权威角色（F21，**2026-11-25 裁定纳入**，待实现） | 作为独立 DNS 运行职能（authoritative）在视图中表达；zone cut 的 DS 例外、AXFR 授权条件、拒绝方式都要显式 | 不把权威角色与转发角色混进同一 `CacheIdentity`；不承诺权威侧 DNSSEC 签名（参考亦不提供）；未授权 AXFR 不得落回转发路径（W：参考会泄漏给上游），须在本职能内终结为 REFUSED |
| DNSSEC 校验器（F22，**2026-11-25 裁定纳入**，待实现） | 作为可选运行职能（参考实现编译默认关闭，承诺为能力可交付）；缓存与验证状态必须进入身份；验证失败与“未验证”在结果中可区分 | 不因参考有该开关就宣称 Loimi 默认校验；不把 AD 位当验证证据（§1.3 D） |
| 计数器 + 文本日志（F24） | 由诊断/观测模型按 `contribution_id` 与查询关联；DNS 只发布结构化事件 | 不以进程内计数器满足 §5 的贡献追溯；不承诺跨重启对账 |

**准入、满槽与 framing 的差异必须显式。** 参考对畸形 UDP 报文、源端口 0、超范围来源一律**静默丢弃**（F14）；TCP 满槽时**不 accept**（连接在 backlog 排队）；超长帧直接断开。Loimi 的 wire adapter 必须为每个入口选定并声明一种可观察策略（丢弃／断开／返回 FORMERR 等），在验收中逐项记录；不得混用而不说明，也不得把“参考丢弃”写成“协议要求静默丢弃”。同理 `TCP_MAX_QUERIES=100`、`CHILD_LIFETIME=150`、`MAX_PROCS=20`、`TCP_BACKLOG=32`、`FTABSIZ=150` 均为**参考默认**，只能作差分输入。

**TTL 钳制的转换。** 参考有 `--max-ttl`（入缓存与出回复都生效）、`--max-cache-ttl`/`--min-cache-ttl`（仅入缓存）、以及 `--min-cache-ttl ≤ 3600` 的硬顶（F17）。Loimi 不得把它们合并为“一个 TTL 上限”：`ReplyTTL`（出回复）、`CacheTTL`（入缓存）、`ContributionValidity`（§5.1）是三个独立量，允许配置成相同值但不得共享同一可变字段；任何“抬升 TTL”的选项都必须显式说明其违反上游声明寿命的代价（[M17] L91-L105 亦有同类警告）。

**装配与迁移。** 导入既有 dnsmasq 配置时，`interface`/`listen-address` 与 `server`/`local`/`address` 分别映射为“监听器→视图”和“视图内规则”；同一监听器命中多个视图的冲突必须在 prepare 阶段报错而非择一。参照 man 的记录：SIGHUP 清缓存并重读 hosts/ethers/附加 hosts 等文件、但**不重读配置文件**（[M17] L2359-L2374），`--servers-file` 例外、会随 SIGHUP 重读（[M17] L2299-L2304）——这两个不同层级的“热更新”必须在 Loimi 的 `DnsChange` 里分开表达，不能合成一个 reload。

导入报告按**四类**逐条产出，每类都必须可判定（不静默丢弃、不把参考默认冒充产品默认）。下表按 DNS 族（97 项）与全局/平台族（22 项）分列，并给代表例：

| 类 | DNS 族示例 | 全局/平台族示例 | 处理要求 |
| --- | --- | --- | --- |
| **可表达**（语义直接落入 Loimi 配置面） | `port=53`、`interface`/`listen-address`（监听器装配输入）、`server=/d/ip`（视图内规则）、`no-resolv`、`domain-needed`、`expand-hosts`、`cache-rr`、`no-negcache`、`no-round-robin`、`host-record`/`cname`/`txt-record`/`srv-host`/`ptr-record`/`naptr-record`/`caa-record`、`addn-hosts`/`hostsdir`、`no-hosts`、`strict-order`/`all-servers`、`rebind-domain-ok`、`bogus-nxdomain`、`localmx`/`selfmx`/`mx-host`/`mx-target` | `conf-dir`（确定性排序装配）、`log-facility`、`log-queries`、`log-debug`、`dumpfile`/`dumpmask`（pcap 离线复现）、`test`（语法检查与运行分离）、`version`/`help`（能力发现） | 翻译为 `DnsRule`/装配/诊断能力，保留来源，逐项验收 |
| **需转换**（可观察语义保留，语法/内部形态改变） | `server`/`local`/`address` 的字节语法（`/*x/`、`//`、`#`、`.domain` 历史等价形式）→ `DnsRule`；`rev-server` 展开为反向域规则；`filter-A/AAAA/rr` 的“缓存侧再裁一次”须改为进入 `CacheIdentity` 或显式不缓存；`localise-queries` 的答案级裁剪改为“目的地址/接口 → 视图”装配；`stop-dns-rebind` 的“空答案 NOERROR+EDE 15”改为显式 `FilterTypes`/受限策略并默认不开；`no-0x20-encode`/`do-0x20-encode` 两个反向开关合为单个三态枚举；`interface-name`/`dynamic-host` 绑定到接口存在期；`dns-loop-detect` 的主动探针改为显式开关并计入噪音账；`auth-*` 全族（**2026-11-25 已裁定纳入**，转入独立运行职能 `authoritative` 表达；在实现前导入器须报“目标可表达、Loimi 尚无实现”，不得报“该配置无法在 Loimi 表达”，也不得忽略） | `no-daemon`（一个开关改 6 类行为）拆为 `foreground`/`privilege-drop`/`log-destination`/`tcp-isolation`/`debug-dumpable`；`keep-in-foreground` 只保留“不后台化”语义；`conf-script` 的 `popen` 生成配置改为 Loimi 自身校验/生成合同；`pid-file` 改为管理模型实例身份；`enable-dbus`/`enable-ubus` 的“运行期可变更面”（上游/策略位）转为 `DnsChange` 语义而非宿主总线 | 语法不进配置面；转换时记录来源与行为差异 |
| **无法表达**（须报错或明确降级，不得静默丢弃） | `tag:`/`set:`/`encap:`/`vendor:` 等 DHCP 专有构造（同一份配置里会出现）；`alias`（应答内改写地址，与视图规则不同层）；`synth-domain`（合成答案，若承诺须标 EDE 29）；`umbrella`（私有商业标识，**明确不支持**，理由已登记：复刻单一厂商私有编号等于绑定某家上游；厂商中立的“上游可见客户端标识”才是 Loimi 的交付形态目标） | `enable-dbus`/`enable-ubus`（宿主总线）、`log-malloc`（C 分配器追踪，Rust 无对应物）、`pid-file`/`user`/`group`（进程模型，须转管理模型） | 报错或具名降级；绝不自动映射 |
| **参考默认已知，产品默认另决** | `cache-size`(150)、`neg-ttl`(未设)、`max-cache-ttl`/`min-cache-ttl`(未设)、`edns-packet-max`(1232)、`local-ttl`(0)、`dns-forward-max`(150)、`use-stale-cache`(关) | `max-tcp-connections`(20)、`auth-ttl`(600) | 报告分别写 `reference_resolved_default` 与 Loimi 默认；空配置可准确显示参考解析值，不得称其为 unknown，也不得未经决定就把参考数值当产品默认 |

**U8：覆盖闭合待办（owner = DNS 模型）**。范围已定（权威与 DNSSEC 于 2026-11-25 裁定**均纳入**），仍待补齐的是**证据与验收**，不是范围：每种参考默认在 §6 有对应向量；`--hostsdir`/inotify 的原子性与失败可见性；TCP 满槽在 Loimi 侧选定的策略及其客户端可观察结果；`--auth-zone` 的子网/排除与反向区生成完整语义；DNSSEC 打开后负答案与 NSEC3 覆盖；ECS/MAC 注入下的 key 方案；“参考丢弃 vs Loimi 显式分类”的逐条差异表。这些记录**不改变覆盖目标**（[需求 §dnsmasq 功能覆盖范围](</home/vcup/projects/loimi/docs/requirements.md#L24-L36>)），只标记证据与验收状态。

**U8 进展（本轮 surface 总账 + W 实测后的收口）：**

- “每种参考默认在 §6 有对应向量” → **已补 DNS-34 起**（见 §6），覆盖缓存命中/TTL 递减、负答 SOA MINIMUM、`neg-ttl`、`local-ttl=0`、`localise-queries`、rebind、权威 AXFR、EDNS add-mac/add-subnet、`max-tcp-connections` 满槽。
- “TCP 满槽在 Loimi 侧选定的策略及其客户端可观察结果” → 参考侧满槽**未取得报文级证据**（`-d`=OPT_DEBUG 下 TCP 不 fork，满槽路径不可达；W：D12 只观察到串行/排队/关闭后服务）。Loimi 仍须自选策略（快速失败/排队/REFUSED），且**不得**把“-d 下串行”当满槽语义。
- “`--auth-zone` 子网/排除与反向区生成” → 仍未闭合（W：D9 只测正向区与 AXFR 条件）。
- “DNSSEC 打开后负答案与 NSEC3 覆盖” → 未执行（`dhcpv4pxe` 不含 DNSSEC；`full` 仅可构建未跑用例）。
- “ECS/MAC 注入下的 key 方案” → 已取得上游可见字节（65001/ECS 8）与“注入即不缓存”事实，key 方案仍待设计。
- “参考丢弃 vs Loimi 显式分类的逐条差异表” → 新增三条可入表：rebind 空答案+EDE 15、0x20 不匹配丢弃（客户端超时）、AXFR 未授权落回转发。

## 3. D：缓存与更新的状态机

| 原状态 + 事件 | 新状态 / 可观察行为 | 禁止的隐式效果 |
| --- | --- | --- |
| Absent + miss | Resolving；同完整 key 合并；预算满返回明确过载 | 先清空同域所有视图缓存 |
| Resolving + accepted positive | Fresh；记录原有效期、实际来源、贡献版本 | 从 shared IP 推断设备或应用 |
| Resolving + accepted negative | NegativeFresh 或不缓存；保留 rcode/否定依据 | 把超时合并为 negative |
| Fresh + fresh deadline 到期 | StaleEligible 或 Expired，取决于兼容配置 | 重置原 TTL 为初值 |
| StaleEligible + 请求 | stale 回复；刷新从 Idle→Refreshing，只一份 | 用 stale reply TTL 延长无限路由资格 |
| Refreshing + timeout/SERVFAIL | 旧项在剩余 stale window 内保留；报告刷新错误 | 删除仍可服务的旧项或伪装刷新成功 |
| Refreshing + accepted NXDOMAIN/NODATA | 替换/撤销被推翻的正项及其贡献，按负缓存策略存储 | 因负答不能缓存而继续保留已被否定正答 |
| 任意 + invalidate/flush | mutation barrier 前进；撤销该 scope 的贡献；旧在途结果不得重新插入 | 清别的 view/producer 或复活已撤销答案 |
| Fresh/Stale + capacity eviction | 移除缓存项并撤销该缓存 owner 的贡献 | 按 IP 删除其他名称贡献 |
| 配置变更 + 已准入查询完成 | 可按其旧快照完成回复；提交必须通过当前可接受 token | 旧 handler 向新 projection 发无版本 marks |

**F9.** Landscape rules refresh 迁移 cache 时保留原 insert time，把 `min_ttl` 上限设为 5 秒；不是“从 refresh 时再有效 5 秒”。redirect 新占有的域名被移出 cache；snapshot 换代前刷新 marks，再发布 runtime，随后 rebuild route cache。旧查询持有旧 snapshot 和 sink。[L1] [L13]

**F10.** dae refresh 在发起前捕获 cache invalidation epoch，并在同一 mutation lock 下比较后写入；delete/flush 发生后，迟到结果不覆盖撤销。cache reload 对每项调用 `CloneForReload` 并重建投影；恢复先同步投影，以配对的 runtime/epoch 防止旧 matcher 结果当新结果发布。[D5] [D8]

**D.** 不照搬上述执行顺序作为跨模型事务。DNS rule revision、cache invalidation token、contribution sequence 与网络 installation epoch 独立。语义未变的缓存可继承剩余有效期，不能续命；规则变更明确选择丢弃、重新分类或短期兼容，不能在未经验证时同时声称“新规则立即生效”和“旧答案无损”。

## 4. D：并发、预算与失败合同

- **准入与成本**：按 view/role 限制在途查询数、TCP 连接数、单连接未完成 queries、上游尝试、缓存项数/字节、单 RR/message 大小、后台刷新与 mDNS 队列。容量为运行配置；参考数字仅用于差分。dae 默认 in-flight=16384，满时返回 REFUSED；Landscape TCP overflow 直接关闭新连接，两者 wire 行为不能悄悄互换。[D2] [D9] [L7]
- **单键并发**：lookup、refresh、invalidate、容量淘汰都有 mutation 条件；等待者只拿不可变 answer。刷新任务有自身 incarnation，旧任务不能清除新任务的 refreshing 状态。新配置不等待全缓存扫描才能处理每个请求；迁移批次与账本有预算。
- **过期时间**：同进程用单调 clock epoch 表达有效期。重启不复用旧 monotonic 值；缓存若持久化，恢复时必须证明可换算的剩余寿命，否则丢弃重查。系统时钟回拨不增加 TTL。
- **投影积压**：有限 delta retention。consumer 落后超窗口返回 `ResyncRequired`，不静默跳过事件；不能为保全部历史无限占内存。解析仍可返回已校验答案，但受影响网络规则按网络 owner 的 degraded/deny/replan 合同执行。
- **错误隔离**：一次上游失败不撤销整个视图；某个 bootstrap/downstream dialer 故障不等于客户端没有 CA；DNS 失败不重置业务账号、TLS 连接或 NAT。取消/关闭是否已发出 query 须可观察，不能承诺远端未看到。

## 5. D：答案贡献的快照、增量与网络投影

这是 DNS→网络的专用合同，不是全局 facts bus。网络投影由[网络模型](</home/vcup/projects/loimi/docs/models/network/GLOSSARY.md>)拥有；内核对象创建、替换和 writer 协调归资源模型。DNS 没有 `set_mark` 或 `rebuild_route_cache` 的外部职责。

### 5.1 数据合同

```text
ContributionCursor = (producer_id, incarnation, sequence)
AnswerContribution = {
  contribution_id, view_id, role, canonical_name, qtype,
  source: {resolver/rule/local-source, dns_revision, upstream_scope},
  evidence: [{address, owner_name, kind: A|AAAA|HttpsAddressHint,
              original_ttl, validity}],
  cache_state: Fresh|Stale, answer_disposition, validity_clock
}
Delta = Upsert(cursor, complete_contribution)
      | Withdraw(cursor, contribution_id, reason)
Snapshot = {producer_id, incarnation, watermark, complete_contributions}
```

- `sequence` 在整个 producer incarnation 内递增，不是每个 contribution 各自计数；`source.dns_revision` 是 DNS 规则版本，不是网络 installation revision。
- `contribution_id` 在 producer incarnation 内稳定标识一个答案 owner，而非 IP；不同 view、question/options 语义或 upstream scope 不能重用。Upsert **整体替换这个 owner** 的地址集合，不累加历史地址。
- `kind` 保留 A/AAAA 与 HTTPS address hint 的区别；hint 不是实际访问证据。别名链中 owner name、查询名及有效性不能随意合并。**F** Landscape 对 HTTPS hints 也生成 marks，并在回复阶段按 v4/v6 filter 剔除不适用 hint。[L2] [L3] **D** `answer_disposition` 仅表达解析后过滤/拟回复语义，不表示客户端已实收；消费者只用其规则明示接受的 evidence。实际每次本地发送结果另记，可关联贡献而不改其cache owner身份；拟回复记录、send成功和原始上游候选均不得冒充客户端实收证明。
- 每个 evidence 的有效期有 clock epoch、观测点和已耗寿命。新鲜期限、允许 stale 服务期限分别交付；网络可以拒用 stale、限定 stale 使用或重新计划，但不能声称 stale 是新鲜事实。TTL=0 的一次性答案不生成可长期保留的贡献。
- NXDOMAIN/NODATA 不产生地址 Upsert；它们撤销相应被取代正答案。resolver 报错不自动删除其他未到期贡献。本地/redirect 贡献若启用，由自己的 source revision/存活期驱动，不伪造来自普通 upstream cache 的 TTL。

### 5.2 初始同步、恢复与竞争

1. DNS 在账本上取一致快照并记录 watermark `s`；快照内容对应所有不大于 `s` 的已提交 mutation。快照生成期间后续变更保留为 `s+1…`，不能先枚举后另读一个无关水位。
2. 网络 consumer 在自己的 staging ledger 中载入完整集合，计算 view→网络规则投影；何时安装/发布网络计划由网络 owner 决定，并报告自己的 installation revision。
3. consumer 从 `s+1` 连续消费。重复或旧 sequence 不重做；发现 gap 不应用后续增量，要求续传或新快照。Withdraw 的水位/tombstone 在允许的重放窗口内保留，不能被迟到 Upsert 复活。
4. `incarnation` 改变代表 producer 重建；旧 cursor 不可续接。consumer 不能因为 ID 数字相同延长旧贡献，必须以新快照替换该 producer 的集合，删除在新集合缺席的旧 owner；时钟不可比较时先按失效合同处理。
5. 网络按每个贡献保留来源，再对同 view/规则/IP 合并；撤销 A 不删除 B 仍拥有的同 IP 作用。map 满、部分安装失败留在网络报告并可重试；resolver answer status 不改成 NXDOMAIN，也不假称路由已生效。
6. producer失联、consumer重启、网络规则改变而 DNS 答案不变，分别触发 expiry/resync/reprojection；不能靠 DNS 再查询才能恢复规则投影。

**F11.** Landscape `DnsResultSink` 只有 flow_id+marks 与全量 refresh/rebuild 调用，没有贡献身份、TTL、来源、续接点或失败返回。dae tracker 按 owner 保留 IP 集合，合并各 owner bitmap；kernel key 为 slot+IP，删除旧 key 后更新新 key，只有成功后才提交 tracker 状态，map 满单独返回。[L14] [D10]

**U4.** Landscape 自动 expiry/eviction 与 marks 撤销、旧 snapshot 迟到 lookup 的端到端竞争尚未验证；dae batch 部分成功后的恢复也不能由内存 tracker 未提交推断内核未变。通用修复需向上游提供版本化答案/贡献 seam 与失败结果；Loimi 的 view→网络规则映射留本项目，不私有复制通用 resolver。

### 5.3 D：dnsmasq“有机结合”的四条跨职能消费关系（DNS 侧落点）

参考实现里有四条**已经存在的跨职能耦合**，说明这些交互确实存在；但参考的实现方式是共享进程内状态（同一 `struct crec` 表、同一 `daemon->dhcp_opts6`、DNS 进程直接写内核集合）。Loimi 必须把它们改成**显式合同**，DNS 不读租约文件、不直接写内核、不共享 cache 行：

| # | 参考中的耦合（S/W） | Loimi 侧的消费关系 | 必须走显式合同而非共享内部状态 |
| --- | --- | --- | --- |
| 1 | **DHCP 租约名 → DNS 本地名**：`lease_update_dns()` 把租约写进同一张 cache，`cache_add_dhcp_entry()` [M5] L1748-L1826 被 [lease.c:583-605](</home/vcup/projects/dnsmasq/src/lease.c#L583-L605>) 调用；`OPT_DHCP_FQDN` 决定是否只发 FQDN | 设备目录（DHCP 租约）→ DNS `Local` 答案来源；租约撤销须撤销对应 `AnswerContribution` | 参考是“同一个 `struct crec` 表 + `F_DHCP` 标志”。Loimi 须由 DHCP 模型通过**具名目录 adapter** 提供“当前租约名→地址”快照（带 revision 与有效期），DNS 不读租约文件、不共享 cache 行。撤销租约必须触发贡献撤销而不是覆盖 cache |
| 2 | **DNS 本地名 → DHCP/PXE 应答字段**：`a_record_from_hosts()` [M5] L1715-L1730 被 rfc2131 多处调用（[rfc2131.c:1011](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1011>)、[rfc2131.c:2701](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2701>) 等）把 hosts 里的 A 记录填进 `siaddr` | 本地名目录 → 启动协调模块（填 `siaddr`/`next server`） | 参考是“DHCP 直接查 DNS 的 cache”。Loimi 须由启动协调模块**显式请求**“某名字的 A 记录”并记录该次查询的来源与结果；DHCP 应答失败与 DNS 查名失败必须分报（[需求](</home/vcup/projects/loimi/docs/requirements.md#L20>) 已要求启动结果分账） |
| 3 | **DNS 答案 → 内核集合**：`--ipset`/`--nftset` 在 `extract_addresses()` 里直接写内核集合（[rfc1035.c:1010-1027](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1010-L1027>)），TCP 子进程经管道回父进程（`cache_send_ipset()`） | `AnswerContribution` → 网络消费者的路由投影 | 参考让 DNS 进程持有内核写权限并直接写。Loimi 的 DNS **不写内核**：它发布带视图/有效期/来源的贡献，由网络 owner 决定投影与安装，并各自报告失败（§5.1/§5.2） |
| 4 | **DNS 配置 ↔ RA 通告**：RA 复用 `daemon->dhcp_opts6` 发 RDNSS/DNSSL（[radv.c:455-524](</home/vcup/projects/dnsmasq/src/radv.c#L455-L524>)），且 `port==53` 时默认通告自己（[radv.c:527-535](</home/vcup/projects/dnsmasq/src/radv.c#L527-L535>)）；W：RDNSS/DNSSL 寿命取接口 preferred lifetime | DNS owner 发布带 revision 的解析服务地址贡献；**RA owner** 拥有 RDNSS/DNSSL 的 tag 选择、寿命与实际通告，**DHCPv6 owner** 拥有 option 23/24；后两者只在显式配置同一来源时消费该贡献 | DNS 监听面或 provider 交接触发 RA/DHCPv6 按新 revision 撤销或替换派生通告；旧 RDNSS/DNSSL 仍指向已停用 listener 时 handoff 不得成功。参考共享 option 表只证明耦合存在，不决定 Loimi 共享状态 |

**共享配置面的一致性要求（D）。** 同一份“解析服务地址”配置同时流入 DHCPv6 option 23 与 RA RDNSS 时，两者必须是同一 revision 的同一事实，不能各自读一次配置文件；`--local-service` 式的“仅在无显式接口配置时生效”的后置改写（[option.c:6304-6315](</home/vcup/projects/dnsmasq/src/option.c#L6304-L6315>)）不得复制到 Loimi，因为它会让“配置写了什么”与“实际生效什么”分离。以上四条都不新增能力 ID，只把参考的共享内部状态改为 §2.4 与 §5.1 已声明的具名合同。

## 6. D：输入 → 可观察预期向量

所有向量是待执行验收；时间值是 fixture 相对经过量，不是产品默认。除 wire 结果，还记录 cache state、贡献 cursor 与网络 consumer 状态。

| 向量 / 能力 | 输入 | 预期可观察输出 |
| --- | --- | --- |
| DNS-01 / L-DNS-01、D-DNS-02 | view A/B 同问 `x.example A`，分别上游返回 `192.0.2.10/20` | 两个 key、两个 owner；A 再查不命中 B；换 CA/应用账号不改变这两个 key |
| DNS-02 / D-DNS-01/02 | 同 view as-is 分别原目标 `192.0.2.53:53`、`198.51.100.53:53` | 不共享响应缓存或 singleflight；报告实际目标；普通 direct 与显式 bypass 不混作一种接管结果 |
| DNS-03 / L-DNS-01、D-DNS-02 | 正 RR TTL=30，经过 10；另 NXDOMAIN、SOA NODATA、SERVFAIL 各一条 | 正答不续命；Landscape兼容 NXDOMAIN 可缓存，dae兼容不缓存；SOA NODATA 按其规则；SERVFAIL 不作负答/地址贡献 |
| DNS-04 / D-DNS-02 | stale window 内 20 个同键请求，同时 refresh 超时，再收到 accepted NXDOMAIN | 先 stale 回复且一次 refresh；超时不删尚可服务旧项；accepted NXDOMAIN 撤销旧正项，后续不可继续旧地址 |
| DNS-05 / D-DNS-02、M-05 | refresh 已开始→flush→旧 refresh 成功完成 | flush 水位之后无旧 Upsert，缓存不复活；后续新查询才可产生新贡献 |
| DNS-06 / D-DNS-01 | 具名 udp 上游返回 TC=1；TCP完整成功/失败各测；另 as-is TC=1 | 具名路径尝试TCP并记录新的选择，失败保留明确截断/错误；as-is不擅自升级；partial answers不标完整 |
| DNS-07 / L-DNS-02 | v4-only redirect 匹配；问AAAA/HTTPS/TXT且 metadata pass-through 开启 | AAAA/HTTPS仍截留，TXT放行且不被后续宽规则接管；贡献不含被过滤的hint |
| DNS-08 / L-DNS-03 | `.local` 缺项、LAN suffix缺项、localhost；mDNS未知名和错误hop-limit | 分别NOERROR/empty、NXDOMAIN、loopback；未知mDNS名无伪答，坏hop-limit丢弃；不泄漏至公网上游 |
| DNS-09 / L-DNS-02、D-DNS-03 | owner A/B共同指向同IP，撤销A；重放A旧Upsert | B仍生效；A旧事件拒绝；已有NAT/通道不因DNS撤销自行清空 |
| DNS-10 / D-DNS-03、M-05 | snapshot水位100→delta102丢101→producer重启 | 不跳序应用；恢复101或新快照；新incarnation不能沿用旧单调deadline；只替换该producer集合 |
| DNS-11 / L-DNS-01 | native上游NXDOMAIN含SOA，另带TC的partial answer | 新envelope完整保留authority/rcode/TC；若adapter仍丢字段，U2 gate失败，不靠空records假通过 |
| DNS-12 / L-DNS-01、D-DNS-02 | 同名/type但两个ECS或DO/CD值，同时查询 | 保证不同语义不共享结果；未支持key维度则显式不缓存/不合并；不声称DNSSEC已验证 |
| DNS-13 / L-DNS-01 | DNS/TCP一帧分三次read，两帧合一次read，超出UDP limit的大答 | 各frame准确解析且ID对应；TCP不按UDP EDNS截断，UDP明确TC；半个length prefix EOF的诊断不冒充完整查询 |
| DNS-14 / D-DNS-03 | DNS答案已接受，但网络投影map满 | DNS解答与projection失败各有结果；网络按其硬约束降级/拒绝/重规划，绝不报告“已放行” |
| DNS-15 / D-DNS-02/03 | 两个waiter共享已接受答案；一个发送前取消，另一个UDP send成功但网络丢包 | 保持同一cache/contribution owner与过滤/拟回复语义；两个delivery分别记录取消、本地发送成功，客户端实收均不由此证明；不预写Delivered、不新增DNS ACK |

以下 6 项验证 Normal 模式下的 [RFC 7050/8880 专项核查](</home/vcup/projects/loimi/docs/research/ipv4only-arpa.md>)，标准为 oracle，参考全类型空答作为正常服务反例；其显式策略用途另由 DNS-22～25 验证。均用受控 fixture，不代表已运行。

| 向量 / 能力 | 输入与角色前提 | 预期可观察输出 |
| --- | --- | --- |
| DNS-16 / L-DNS-01/03、D-DNS-01 | 普通 forwarding resolver，无redirect；分别以UDP/TCP查询`ipv4only.arpa.`与`IpV4OnLy.ArPa.`，覆盖冷缓存、相同scope热缓存；上游fixture的A为两固定地址，AAAA分别为无DNS64的NODATA、有DNS64的有效合成答案、超时 | A保持`192.0.0.170/171`；AAAA分别透传NODATA/合成答案/报告运输失败，不统一本地空答、不自行填WKP。冷查询进入正确上游，热命中保留同scope正确语义与剩余TTL；大小写不改变分类，UDP/TCP语义一致。以Landscape现有A-empty断言为失败反例，检查热缓存不掩盖错误的冷查询路径 |
| DNS-17 / L-DNS-01/03 | 显式DNS64配套NAT64，fixture前缀`64:ff9b::/96`；分别问A/AAAA；另提交无有效前缀的新配置 | A生成`.170/.171`；AAAA生成`64:ff9b::c000:aa`、`64:ff9b::c000:ab`，不查询权威求前缀；缺前缀候选拒绝发布，不把此fixture前缀当隐式默认；前缀替换后新请求不复用旧合成缓存 |
| DNS-18 / L-DNS-01/03 | 同一DNS64：`ipv4only.arpa TXT`、`x.ipv4only.arpa A`、apex DS | 依次NOERROR/空、NXDOMAIN、DS普通解析；前两者立即本地回答，DS不被统一空答/本地权威分支吞掉；没有所有类型都必须positive的断言 |
| DNS-19 / L-DNS-01/03、D-DNS-02 | API/library请求目标接口I/J；网络resolver分别宣告不同Pref64；另有手工公共DNS/VPN override；先缓存I再查J并推进fixture TTL | 查询各自接口获知的resolver，不被无关override替代；I/J不共享结果或singleflight；负答重试尊重TTL，发现节点缓存答复并按规范的SHOULD在合成TTL到期前十秒重新发现；接口存在期变更不沿用旧前缀 |
| DNS-20 / L-DNS-01/03、D-DNS-01 | 发现节点发AAAA；特殊zone为insecure delegation、AAAA由DNS64合成；另有普通签名域名及DS查询 | 发现查询CD=0；不尝试DNSSEC验证该特殊AAAA、不伪标权威签名；普通域验证与DS正常查询仍保留；不对返回的`.170/.171`或合成地址发连通性探针 |
| DNS-21 / L-DNS-03 | API/library与recursive分别问两IPv4反向名的PTR/其他type/子域；再给自行合成客户端及选择提供反向服务的DNS64一个已知前缀内嵌`.170`的IPv6 PTR | API/library按SHOULD本地答`ipv4only.arpa`/NOERROR空/NXDOMAIN；recursive按SHOULD NOT默认特殊处理，正常解析。后两类按§7.2.1直接生成`ipv4only.arpa`而不再查`.170`的PTR；未提供反向服务的DNS64不被该条件错误升级为必须提供；未知前缀不猜测归属 |

以下 4 项验证显式视图策略，名称/模式为 fixture 候选，不增加已实现能力：

| 向量 / 能力 | 输入与前提 | 预期可观察输出 |
| --- | --- | --- |
| DNS-22 / L-DNS-01/03、D-DNS-02 | G1→V1 Normal，G2→V2 FilterTypes，仅apex AAAA→PolicyEmpty；上游A=`192.0.0.170/171`、AAAA有合成记录；两view并发问A/AAAA/DS | V1正常上游结果；V2 AAAA本地NOERROR/空Answer、AD=0、source=policy且不上游，A/DS正常。view/QTYPE/策略key不合并，PolicyEmpty不变成源站NODATA，无地址贡献；只报告该发现路径受抑，不报告NAT64关闭 |
| DNS-23 / L-DNS-03、L-OPS-01 | 导入旧全类型空答，分别选Normal和显式CompatibilityEmpty（仅apex、all）；有OPT/无OPT客户端各问A/AAAA/DS，reason来源未知 | 导入差异与有效规则可查；Normal按DNS-16～20；兼容形状空答但标受限/标准偏离及复现目的，不归因旧作者。无伪造SOA/negative TTL或AD；EDE仅按真实原因且OPT支持时可选，丢失/忽略时client仍可能当NODATA，不能宣称语义无损或默认迁入所有view |
| DNS-24 / D-DNS-02/03、M-05 | 同名V的r1 Normal有地址贡献/在途查询；r2过滤AAAA发布，随后r3恢复Normal；另将同名view由forwarding改DNS64或目标接口I改J | r2推进barrier并撤受影响旧贡献，其他view owner保留；r1迟到不写cache/贡献，旧回复按声明admission边界处理。r3重查或仅用语义/寿命可证正常缓存；不同职能/接口不共享cache或singleflight。已发响应、client缓存及既有NAT不因本地撤销可收回 |
| DNS-25 / L-DNS-01/03 | DNS64有真实前缀，同时配置AAAA空答且声明“必须提供标准前缀发现”；另明确选择受限服务，再撤销过滤 | 首个组合报告能力冲突且不发布；受限配置可发布并显示discovery-suppressed及规则来源，NAT64数据面另报，不把空答算发现成功。恢复时重新核验前缀/接口和缓存身份；满足Normal合同才恢复相应服务声称，不以EDE豁免MUST |

以下 8 项把 §1.6 的参考默认与 §2.4 的转换合同变成可判定向量。全部**未运行**；“预期”是 Loimi 的目标行为，与参考默认不同处已显式标注，不把参考行为当预期。

| 向量 / 能力 | 输入与前提 | 预期可观察输出 |
| --- | --- | --- |
| DNS-26 / L-DNS-01、D-DNS-02 | 同 view 冷缓存 `x.example A`：第一次上游返回 TTL=30，第 10 秒再问；另配 `CacheTTL=10`、`ReplyTTL=5` 的候选配置各跑一遍 | 未额外配置时三者等于 RR 声明寿命：第 10 秒仍 fresh、回复剩余 20；单独配 `ReplyTTL=5` 时回复 5 但缓存仍按 30 计龄；单独配 `CacheTTL=10` 时第 10 秒起需重查。三个量必须能独立变化，报告分别显示 `reply_ttl/cache_ttl/validity`，不允许出现“改一个字段三处同时变”。**本节不据此宣布产品默认 TTL 策略**，具体默认值仍为 U |
| DNS-27 / L-DNS-01、D-DNS-02 | 上游对 `y.example` 返回 NXDOMAIN 且带 SOA（TTL 300、MINIMUM 60）；另一组返回 NXDOMAIN **不带** SOA；第三组返回 SERVFAIL | 前者负缓存寿命 60，回放时 SOA TTL 递减且 rcode 保持 NXDOMAIN；无 SOA 默认**不缓存**（对照 RFC 2308 §5），若显式配置 `NegTTL` 才缓存并在报告中标为兼容项；SERVFAIL 不产生否定答案、不生成地址贡献，也不被改写为 NXDOMAIN。参考实现那次“本地已知名字的 NXDOMAIN→NOERROR+AA”改写不出现在默认路径（它是视图内可选的显式规则，不是合同） |
| DNS-28 / L-DNS-01、D-DNS-02 | 正 RR TTL=5，经过 8 秒；启用 stale 且窗口足够，另配 `ReplyTTL` 候选值；再让刷新超时与成功各一次 | 启用 stale 时先返回过期记录，**TTL 必须 > 0**（RFC 8767 §4），并在报告中标 `stale=true` 与该 TTL 的来源；超出 stale 窗口则报告失败而非返回无限期旧值；刷新超时不删除仍可服务的旧项，刷新成功则替换并撤销旧贡献。参考实现的 TTL=0 是**被显式排除**的差异项，验收应断言 TTL≠0 |
| DNS-29 / L-DNS-01、L-DNS-03 | 三个 view：V1 配 `local=/internal/`、V2 把 `internal/x` 指向专用上游、V3 无规则；分别问 `x.internal A`、`y.example A`、以及 `#`（回退标准上游）语义的导入配置 | V1 对 `internal` 子树本地答或策略空答且不上游；V2 走其专用上游；V3 走默认上游。最长后缀胜出、标签边界不被截断（`notinternal/` 不匹配 `internal/`）；导入 `#` 的候选要么报“无法表达”、要么显式映射为“引用默认上游”并有独立断言，不静默丢弃 |
| DNS-30 / L-DNS-01、D-DNS-01 | UDP 上游对 `z.example A` 返回 TC=1 且答案不全；TCP 完整成功 / TCP 失败各一次；另一路径让上游回 REFUSED 与 SERVFAIL | UDP 截断时按配置升级 TCP 并记录新的原子尝试；TCP 失败保留明确截断/错误而不伪装完整；REFUSED/SERVFAIL 触发换服务器重试（受总预算约束），两次都失败则返回可解释失败，**不**把这三种情况统一成本地空答或 NXDOMAIN |
| DNS-31 / L-DNS-01、L-DNS-03 | 监听器 L1 限本机子网、L2 全域；从域外地址分别查询两者；另在同一监听器上发畸形报文（短于 DNS 头、源端口 0、QR=1）与超长 TCP 帧 | 域外查询在 L1 上按其声明策略被丢弃（参考实现即丢弃），L2 正常回答；畸形报文与超长帧各按该入口**已声明**的策略处理并在报告中列出，同类输入不得在不同入口得到未说明的不同结果。策略是显式配置项而非“参考怎样就怎样” |
| DNS-32 / D-DNS-03、L-DNS-03 | 视图内 `--host-record` 等价本地名、DHCP 租约名、`/etc/hosts` 同名三类来源各一条；另让上游对这些名字回 NXDOMAIN | 三类都是具名 `Local` 答案，来源分列、TTL 按显式声明；若采用参考默认 0，其含义是“下游不应缓存”，**不等于**永久有效，参考 `reference_resolved_default=0` 已知，Loimi 产品默认是否采用仍为 U；**不**生成长期地址贡献冒充新鲜上游数据；上游 NXDOMAIN 不得把本地名改写为空白 NOERROR（该改写只是参考行为，不是合同）。撤销本地记录后对应贡献按 §5 撤销 |
| DNS-33 / L-DNS-03、L-DNS-02 | 导入一份含 `tag:`/`set:`、`#`、`--neg-ttl`、`--use-stale-cache`、`--filter-rr` 的既有 dnsmasq 配置 | 导入报告逐条列出：无法表达的 DHCP 专有语法、被翻译的 `server/local/address` 规则及其来源、语义变化的项（stale TTL、`local-ttl=0`）、以及 `reference_resolved_default` 已知的项（`cache-size`、`neg-ttl`）与 Loimi 产品默认之间的差异。不把参考默认未经决定地写入产品默认；同一监听器命中多视图时在 prepare 阶段报错而非择一 |

以下 8 项（DNS-34 起）把本轮 surface 总账 + W 实测新增的参考事实变成可判定向量，编号不复用 DNS-26～DNS-33。全部**未运行**；“预期”是 Loimi 目标行为，参考行为只作差分输入。

| 向量 / 能力 | 输入与前提 | 预期可观察输出 |
| --- | --- | --- |
| DNS-34 / L-DNS-01、D-DNS-02 | 同 view 冷缓存 `n.example A` TTL=30，第 10 秒再问；另让 TTL=0 的答案、以及 `--min-cache-ttl=70`（>3600 被钳到 3600）各跑一遍 | 第 10 秒回复剩余 20、缓存按 30 计龄；TTL=0 默认不入缓存（开 stale 才入但立即过期）；`ReplyTTL`/`CacheTTL`/`ContributionValidity` 三量独立变化。参考“TTL 递减量与经过时间一致”是 W（D2）确认的差分臂 |
| DNS-35 / L-DNS-01、D-DNS-02 | 上游 NXDOMAIN 带 SOA（TTL=300、MINIMUM=2）；3 秒后再问；另无 SOA + `neg-ttl=45`、`no-negcache` | 负缓存寿命取 SOA **MINIMUM**（2 秒失效），回放 SOA RR TTL 仍 300，不能靠 SOA RR TTL 判断负缓存寿命；无 SOA 默认不缓存，`NegTTL` 才缓存并标兼容；`no-negcache` 每次都上游。参考 W（D3）确认此差分 |
| DNS-36 / L-DNS-03、D-DNS-02 | `host-record` 本地名缺省 / `local-ttl=77` / `local-ttl=0` 三变体 | 回复 TTL 分别 0 / 77 / 0，三者都不上游；`local-ttl=0` 语义是“下游不应缓存”，**不等于永久有效**，也不生成长期地址贡献。参考 W（D6）确认；参考 `reference_resolved_default=0` 已知，Loimi 产品默认是否采用仍为 U |
| DNS-37 / L-DNS-03、D-DNS-02 | 同一名字两条 host-record 分别落在 `10.10.0.0/24` 与 `10.20.0.0/24`；查询发往两个不同监听目的地址；再测不配 `localise-queries` | 裁剪依据是**查询目的地址所在子网**（不是客户端源地址）；配 `localise-queries` 只回目的地址同子网那条，不配则两条都回。Loimi 若用作视图选择必须显式说明输入是目的地址。参考 W（D7）确认 |
| DNS-38 / L-DNS-01、D-DNS-02 | 上游对 `private.example` 回私网地址；`rebind-domain-ok` 里的名字回私网地址；有 OPT / 无 OPT 客户端各查一次 | 拒绝形态是**空答案 + 保留 NOERROR + EDE 15**，不是 REFUSED；EDE 15 只在客户端带 OPT 时出现，无 OPT 拿到同样的空答案 NOERROR 但无 EDE。Loimi 须显式选定拒绝语义并记录（参考的“空答案+EDE”不是标准 REFUSED 等价物） |
| DNS-39 / L-DNS-01、D-DNS-03 | `auth-server`/`auth-zone` 配正向区；未配 `auth-peer`/`auth-sec-servers` 发 AXFR；配 `auth-peer` 后发 AXFR | 未授权 AXFR 参考**落回转发路径**（W：D9 客户端收到上游答复）；Loimi 必须在本职能内终结为显式 REFUSED，不泄漏给上游。配 `auth-peer` 后 TCP AXFR 返回区数据 |
| DNS-40 / L-DNS-01、D-DNS-02 | `do-0x20-encode` 开启，上游原样回显 vs 回全小写；另测 `no-0x20-encode` | 上游大小写不匹配时参考**丢弃答复并记告警**（客户端超时）；Loimi 须给出可诊断失败（而非静默丢弃），并把两个反向开关合为单三态枚举。参考 W（D10/D10b）确认 |
| DNS-41 / L-DNS-01、D-DNS-01 | `add-mac`（option 65001）与 `add-subnet`（ECS option 8）各测一例，同名再查 | 上游可见字节正确；注入后查询**不缓存**（同名再查仍走上游）。Loimi 须把这些字段纳入 `CacheIdentity` 或显式 bypass，参考的“不缓存”只是回避。参考 W（D11）确认；loopback 上无 65001（需 L2 可见） |
| DNS-42 / L-DNS-01、D-DNS-02 | `max-tcp-connections=20` 打满后发第 21 个连接 | 参考在 `-d`（OPT_DEBUG）下 TCP 不 fork，满槽路径不可达，只观察到串行/排队/关闭后服务（W：D12）；Loimi 须**自选**满槽策略（快速失败/排队/REFUSED）并给出可观察结果，不得把“-d 下串行”当满槽语义，也不得照搬参考的“不 accept 静默排队” |
| DNS-43 / L-DNS-06 | 分别配置固定地址 `add-subnet` 与 `add-cpe-id`，同 view 同名查询两次；另以 `add-mac`、源地址 ECS 作对照 | 固定地址 ECS 与 CPE-ID 不置参考的不可缓存位，第二次可命中；MAC 与源地址 ECS 的对照组不缓存。Loimi 逐项记录 cache 决策与来源，不把“全部注入不缓存”当通用规则；隐私 default-off 与缓存命中不是同一维度 |

## 7. U：范围、修复归属与关闭门槛

| 保留范围 | 本次已推进 | 仍需闭合 / owner |
| --- | --- | --- |
| L-DNS-01 | flow缓存、负答、listener framing、DoH入口、native信息丢失 | 三种pool逐transport、绑定源地址/接口变化、取消/退休、DNSSEC/EDNS全部选项、许可证；通用DNS库/上游 |
| L-DNS-02 | redirect precedence、metadata例外、filter/hints、sink缺失 | 所有matcher/geo叶子、dynamic batch覆盖/撤销、自动过期到map撤销；DNS语义归DNS，投影归网络 |
| L-DNS-03 | local forward与固定mDNS responder | `.arpa`/DDR完整记录、DHCP目录冲突、接口变更重建、mDNS重名/丢包；DNS与网络目录显式合同 |
| D-DNS-01 | schemes、TCP fallback、as-is区别 | 每种运输真实frame/证书/源地址验证、入口TCP as-is、依赖QUIC fork；通用Rust库优先上游补缺 |
| D-DNS-02 | role匹配、scoped keys、负/stale、flush barrier | 全request/response matcher、bootstrap环检测、family preference等待、完整cache restore条件、近似TTL差分 |
| D-DNS-03 | owner合并与slot/IP事实、贡献恢复设计 | 内核ABI/部分写入重放与严格网络约束由network/resources验证；不把slot当ViewId |

**dnsmasq DNS 角色的归属。** §1.6 的事实按职能分摊到既有 ID，不新增能力项：转发/缓存/负答/stale 与 §7 的 `L-DNS-01`、`D-DNS-02` 同源；本地名、hosts 导入与接口相关来源选择归 `L-DNS-03`、`D-DNS-02`；答案贡献与网络投影（含“本地答案不进上游缓存”）归 `D-DNS-03`；权威与 DNSSEC 角色是**已裁定纳入的新增职能维度**，不占用上述 ID（权威为独立运行职能、DNSSEC 为可选运行职能），其实现与验收仍待立项（U8 的证据部分）。转换合同见 §2.4，覆盖目标见[需求](</home/vcup/projects/loimi/docs/requirements.md#L24-L36>)。

**U5：规范复核（本轮部分关闭）。** 前一轮 fetch RFC 2308 与 RFC 8767 均失败，返回 `getaddrinfo ENOTFOUND ipv4only.arpa`；该错误是**本机名称解析/DNS 环境问题**，不是 RFC 不存在或不可引用。本轮已实际取得并阅读：RFC 2308 §3（负答 TTL = `min(SOA TTL, MINIMUM)`）、§5（无 SOA 的否定应答 SHOULD NOT 缓存；NXDOMAIN 按 `<QNAME,QCLASS>`、NODATA 按 `<QNAME,QTYPE,QCLASS>` 复用）、§6（回放时 SOA TTL 递减）、§7.1（SERVFAIL MAY 缓存，但 MUST NOT 超过 5 分钟且按 `<query name, type, class, server IP>`）；RFC 8767 §4（返回过期记录时 MUST 令 TTL > 0，RECOMMENDED 30 秒；过期数据可当作未过期使用的前置条件）、§5（示例方法含四个定时器，属示例而非唯一实现）、§9（讨论过 EDNS 选择加入与“已用 stale”上报，最终**均未采纳**，故不能用 EDE/EDNS 选项作为 stale 的授权或证据）、§10（stale 与 DNSSEC 有效期的风险）。结论已写入 §1.6 F18/F19/F26 与 §2.4，仅用于**说明参考默认与规范的相对位置**，不构成任何实现或运行验证。仍**未读**的规范（DNS64/NAT64 细节、DDR、DNSSEC 算法与 NSEC3 的完整条款）保持未读；不得因部分工具恢复就把它们标为已完成。

**U5b：以下结论仍为推断，不得升格。** (a) `man/dnsmasq.8` 头部日期为 `2025-02-05`，可能落后于本 commit 的代码，凡 man 与代码不一致时以代码为准并记差异；(b) 发行版的编译开关、补丁与打包默认值未知，故 DNSSEC/conntrack/nftset/`--filter-rr` 等不能按源码默认推断为现场可用；(c) 全部 §1.6 条目均为静态阅读，没有编译、启动、抓包或延迟测量，性能类数字（如 `--dns-forward-max` 调优建议）只作 man 原文引用，不作测量结论。

**其他仍在推进的项。** Landscape 通用分类应提供正确的角色/QTYPE 默认及可表达的显式策略扩展，测试分别覆盖正常规范、策略效果与兼容差异；修正默认不等于必须删除全部空答用途。Loimi 保留角色/接口/视图与网络装配，通用 Rust 库缺口优先回上游。RFC 8880/8914 已读，§2.3 的策略编码、响应细节和组合验证仍待实现，不将历史动机假说或 EDE 可选支持升格为已完成。§1.6/§2.4 新增的验收向量见 §6 DNS-26～DNS-42，全部未运行（DNS-34 起为本轮 surface 总账 + W 实测新增）。

## 8. 一手源码索引

引用均为以上固定 HEAD；读源码而未运行。路径行段给出断言所在范围，不把文件中的自述性能注释当测量结果。

[L1]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/server/handler.rs#L28-L170
[L2]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/cache.rs#L24-L282
[L3]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/chain.rs#L33-L568
[L4]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-common/src/lib.rs#L112-L122
[L5]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-common/src/dns/config.rs#L13-L74
[L6]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/listener/wire.rs#L23-L195
[L7]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/listener/tcp.rs#L26-L186
[L8]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/listener/doh/request.rs#L8-L165
[L9]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/upstream/mod.rs#L36-L169
[L10]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/forward.rs#L14-L123
[L11]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/mdns/response.rs#L23-L179
[L12]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/redirect.rs#L23-L103
[L13]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/server/snapshot.rs#L22-L249
[L14]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-common/src/flow/dns_result_sink.rs#L3-L28
[L15]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-common/src/dns/upstream.rs#L5-L24
[L16]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/mod.rs#L47-L105
[L17]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/mdns/mod.rs#L22-L95
[L18]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/mdns/runtime.rs#L55-L82
[L19]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/engine.rs#L6-L18
[L20]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/arpa.rs#L74-L127
[L21]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/local/tests.rs#L139-L196
[L22]: https://github.com/ThisSeanZhang/landscape/blob/22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1/landscape-dns/src/resolve/answer.rs#L21-L26
[D1]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_controller_cache.go#L309-L350
[D2]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_controller_handle.go#L65-L827
[D3]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/daedns/router.go#L317-L386
[D4]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_controller_cache.go#L987-L1379
[D5]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_control_optimistic.go#L19-L193
[D6]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/config/config.go#L130-L148
[D7]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/component/dns/upstream.go#L34-L237
[D8]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_controller_cache.go#L216-L300
[D9]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/dns_control.go#L289-L338
[D10]: https://github.com/daeuniverse/dae/blob/460cec77f4365abfd9ea6fae04b66466dd4861cb/control/domain_routing_tracker.go#L129-L237

### 8.1 dnsmasq 参考（固定 HEAD `cf08eee`，只读）

[M1]–[M17] 指向本地文件；具体行段**在引用处就地给出**，不在此重复，避免两处行号漂移。全部为静态阅读，未构建/未运行。

[M1]: </home/vcup/projects/dnsmasq/src/config.h>
[M2]: </home/vcup/projects/dnsmasq/src/dnsmasq.h>
[M3]: </home/vcup/projects/dnsmasq/src/network.c>
[M4]: </home/vcup/projects/dnsmasq/src/forward.c>
[M5]: </home/vcup/projects/dnsmasq/src/cache.c>
[M6]: </home/vcup/projects/dnsmasq/src/rfc1035.c>
[M7]: </home/vcup/projects/dnsmasq/src/domain-match.c>
[M8]: </home/vcup/projects/dnsmasq/src/edns0.c>
[M9]: </home/vcup/projects/dnsmasq/src/rrfilter.c>
[M10]: </home/vcup/projects/dnsmasq/src/option.c>
[M11]: </home/vcup/projects/dnsmasq/src/dnsmasq.c>
[M12]: </home/vcup/projects/dnsmasq/src/auth.c>
[M13]: </home/vcup/projects/dnsmasq/src/dnssec.c>
[M14]: </home/vcup/projects/dnsmasq/src/metrics.h>
[M15]: </home/vcup/projects/dnsmasq/src/dns-protocol.h>
[M16]: </home/vcup/projects/dnsmasq/Makefile>
[M17]: </home/vcup/projects/dnsmasq/man/dnsmasq.8>
