# dnsmasq DNS 族与全局/平台配置面 leaf 总账

研究日期：2026-11-25 UTC。范围：只读 checkout `/home/vcup/projects/dnsmasq`，HEAD `cf08eeee12b0f76a1259736c7795bfae82e08d2c`（`git describe` 为 `v2.93test4-11-gcf08eee`，`git status --short` 为空）。**本轮只读源码与 man page：未构建、未启动、未抓包、未跑 dnsmasq 测试。**

本文件负责 195 个具名长选项中的 **119 个**（DNS 族 97 + 全局/平台族 22）；DHCPv4/v6、TFTP、PXE/ProxyDHCP、relay 族的 76 个选项归 task-2，本文不重复展开，仅在共享配置面处标注耦合。

## 0. 范围、定位与证据规则

### 0.1 本文的定位

**源码事实是需求与反例的来源，不是实现模板。** 本文对每个 leaf 记录"参考做了什么"，但从不把"参考如此"当作"Loimi 应如此"的理由。判据：

- **覆盖单位 = 可观察能力 + 规范职责的完整承担**，不是逐 flag parity。本文的 119 行总账用于保证"没有哪项可观察能力被静默漏掉"，不用于宣称覆盖率。
- 每个 leaf 带一列**取用判据**，取值限定为五类：`照搬语义`（参考行为即目标行为，且已核对不违反规范）、`规范修正`（参考偏离 RFC/规范，Loimi 按规范）、`显式兼容选项`（保留参考行为但默认关闭、默认走规范路径）、`新增语义`（参考无结构化实现、Loimi 结构化提供）、`明确不支持`（缩减覆盖，须写理由并**需用户确认**）。
- 与 [需求 §参考实现作为需求库与替代判据](</home/vcup/projects/loimi/docs/requirements.md#L38-L66>) 的四类差异判定一一对应；`明确不支持` 须写理由并取得用户确认；尚未确认者标为 **待确认**，未确认的缩减按覆盖缺口处理，不转名为"参考不支持"。已裁定的缩减（如 `umbrella`）注明裁定结果与理由，不再标"待确认"，但仍不计为已覆盖。

### 0.2 证据级别

| 级别 | 含义 |
| --- | --- |
| **S** | 本轮读了该 commit 的源码并逐条定位到行 |
| **M** | 只到 man page 文字声明，未追到实现 |
| **P** | Loimi 已确认需求（[需求](</home/vcup/projects/loimi/docs/requirements.md#L24-L36>)）覆盖该项，但无对应实现核查 |
| **U** | 未核查或未闭合，明确待办（§6） |
| **W** | 报文实测。**本文初始静态轮不产生 W**；后续项目已在 [v6/RA/DNS 实验](./dnsmasq-v6-ra-dns-experiment.md) 的 DNS 块取得 UDP/TCP、缓存、stale、本地名、EDNS 与权威/AXFR 等 W。引用 W 须带该实验、构建和用例；未跑路径仍列 U-1，不从部分 DNS W 外推全族。 |

S 只表示"我读了这段代码"，不表示已在真实内核/客户端上跑通；`src/config.h` 的编译默认不等于任何发行版包的实际编译配置。

### 0.3 静态基线与索引约定

| 项 | 值与证据 |
| --- | --- |
| 长选项表 | `opts[]` [option.c:208-407](</home/vcup/projects/dnsmasq/src/option.c#L208-L407>)，**195 个具名项**（211–405）+ 1 个 `{NULL,0,0,0}` 终止项（406） |
| 帮助/元数据表 | `usage[]` [option.c:421-616](</home/vcup/projects/dnsmasq/src/option.c#L421-L616>)，193 条 + 终止项；条数少于具名项是因为别名共用一条（`server`/`local` 同为 `'S'`、`domain`/`domain-suffix` 同为 `'s'`、`dhcp-lease`/`dhcp-leasefile` 同为 `'l'`） |
| 短选项串 | `OPTSTRING` [option.c:67](</home/vcup/projects/dnsmasq/src/option.c#L67>)；非单字符选项走 `LOPT_*` 宏，[option.c:69-204](</home/vcup/projects/dnsmasq/src/option.c#L69-L204>) |
| 解析总入口 | `one_opt()` [option.c:2016](</home/vcup/projects/dnsmasq/src/option.c#L2016>)，主 `switch` 覆盖 2055–5549 |
| 默认值写入点 | `read_opts()` [option.c:5946](</home/vcup/projects/dnsmasq/src/option.c#L5946>)，`daemon` 先整体清零（[option.c:5961-5962](</home/vcup/projects/dnsmasq/src/option.c#L5961-L5962>)）再逐项赋默认（[option.c:5967-5996](</home/vcup/projects/dnsmasq/src/option.c#L5967-L5996>)）。**"清零"意味着任何未在表里赋默认的字段就是 0/NULL**，本文凡称"默认 0"处均指此语义 |
| 编译默认 | [config.h:185-192](</home/vcup/projects/dnsmasq/src/config.h#L185-L192>) 打开 `HAVE_DHCP/DHCP6/TFTP/SCRIPT/AUTH/IPSET/LOOP/DUMPFILE`；[config.h:201-207](</home/vcup/projects/dnsmasq/src/config.h#L201-L207>) 注释掉 `HAVE_LUASCRIPT/DBUS/IDN/LIBIDN2/CONNTRACK/DNSSEC/NFTSET`；`HAVE_INOTIFY` 在 Linux（及 FreeBSD≥15）自动开（[config.h:380-389](</home/vcup/projects/dnsmasq/src/config.h#L380-L389>)） |
| 布尔开关位 | `OPT_*` 位号 [dnsmasq.h:219-298](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L219-L298>)（`OPT_BOGUSPRIV`=0 … `OPT_LOG_MALLOC`=79） |
| 退出码 | `EC_GOOD/BADCONF/BADNET/FILE/NOMEM/MISC/INIT_OFFSET` [dnsmasq.h:211-217](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L211-L217>)，man [dnsmasq.8:2729-2749](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2729-L2749>) |

### 0.4 被本文替代/收窄的旧表述

| 旧表述 | 出处 | 本文更正 | 依据 |
| --- | --- | --- | --- |
| "dnsmasq 的 DNS 侧来源相关性只有四类" | [DNS 设计 §1.6 F25](</home/vcup/projects/loimi/docs/models/dns/design.md#L96>) | **四类正确但不完整**。漏了第五类：**RA 通告面**的 RDNSS/DNSSL 选择确实按 tag 变化（RA 复用 DHCPv6 option 表并跑 `option_filter`）。精确表述见 §3.1 | [radv.c:455-470](</home/vcup/projects/dnsmasq/src/radv.c#L455-L470>)、[radv.c:511-524](</home/vcup/projects/dnsmasq/src/radv.c#L511-L524>)、[radv.c:297-300](</home/vcup/projects/dnsmasq/src/radv.c#L297-L300>) |
| "`local-service=host` 限制来源为本机" | man [dnsmasq.8:277-285](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L277-L285>) 的措辞 | 代码路径上 `OPT_LOCALHOST_SERVICE` **没有任何准入判定**，它靠"只监听 lo + NOWILD"实现；`forward.c` 的两处 `OPT_LOCAL_SERVICE` 检查对它不生效 | 见 §3.1 表 |
| "DNS 选项默认值可参考发行版" | 一般假设 | 本文所有默认值均为**源码默认**；发行版编译开关未知（U） | §0.3 |
| "SIGHUP 重读配置" | 常见运维假设 | man 明确 **SIGHUP does NOT re-read the configuration file**；`servers-file` 是唯一例外 | §3.2 |

## 1. DNS 族选项总表（97 项）

阅读列约定：`默认` 列全部指源码默认（`config.h` 常量或 `read_opts` 赋的初值）。`证据` 列 S/M/U 见 §0.2。`取用判据` 列见 §0.1。

### 1.A 监听器与准入（12 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `port` | [表:224](</home/vcup/projects/dnsmasq/src/option.c#L224>) / [`'p'` 3439-3441](</home/vcup/projects/dnsmasq/src/option.c#L3439-L3441>) `atoi_check16` / 监听器创建 [network.c:1087-1102](</home/vcup/projects/dnsmasq/src/network.c#L1087-L1102>) 与全树 `daemon->port` 判定（[dnsmasq.c:870-886](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L870-L886>) 等 20 处） | `NAMESERVER_PORT`=53（[dns-protocol.h:17](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L17>)、[option.c:5970](</home/vcup/projects/dnsmasq/src/option.c#L5970>)）；`0`=完全关闭 DNS | S | 照搬语义（端口可配 + `0`=关闭是 Loimi 需要的可观察语义） |
| `interface` | [表:233](</home/vcup/projects/dnsmasq/src/option.c#L233>) / [`'i'` 2882-2888](</home/vcup/projects/dnsmasq/src/option.c#L2882-L2888>) 逗号重复 / `iface_check()` [network.c:112-176](</home/vcup/projects/dnsmasq/src/network.c#L112-L176>)，通配由 `wildcard_match` | 空=所有接口 | S | 照搬语义（接口→监听器装配是视图选择的输入，见 §3.1） |
| `listen-address` | [表:234](</home/vcup/projects/dnsmasq/src/option.c#L234>) / [`'a'` 2995-3036](</home/vcup/projects/dnsmasq/src/option.c#L2995-L3036>) `inet_pton`，非 IP 即 `ret_err` / 监听器创建、`if_addrs` 匹配 [network.c:112-135](</home/vcup/projects/dnsmasq/src/network.c#L112-L135>) | 空 | S | 照搬语义（必须支持"按地址分监听器"，这是视图选择的主输入） |
| `except-interface` | [表:264](</home/vcup/projects/dnsmasq/src/option.c#L264>) / [`'I'` 2896-2931](</home/vcup/projects/dnsmasq/src/option.c#L2896-L2931>) / `if_except` 判定 [network.c:151-154](</home/vcup/projects/dnsmasq/src/network.c#L151-L154>)，**总是覆盖** `interface`/`listen-address`（man [dnsmasq.8:250-260](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L250-L260>)) | 空 | S | 照搬语义（排除优先级是显式优先级规则，须保留） |
| `bind-interfaces` | [表:270](</home/vcup/projects/dnsmasq/src/option.c#L270>) / 无 case，走 usage 表布尔位 `OPT_NOWILD`（[option.c:500](</home/vcup/projects/dnsmasq/src/option.c#L500>)、[option.c:2044-2048](</home/vcup/projects/dnsmasq/src/option.c#L2044-L2048>)）→ `create_bound_listeners()` [network.c:1177](</home/vcup/projects/dnsmasq/src/network.c#L1177>) | 关（通配绑定） | S | **有意差异**：进程模型细节（通配 bind vs 逐地址 bind）不照搬；保留可观察语义"同机多实例能否共存" |
| `bind-dynamic` | [表:362](</home/vcup/projects/dnsmasq/src/option.c#L362>) / 布尔 `OPT_CLEVERBIND`（[option.c:573](</home/vcup/projects/dnsmasq/src/option.c#L573>)）/ `newaddress()` 重建 [network.c:1778-1792](</home/vcup/projects/dnsmasq/src/network.c#L1778-L1792>) | 关 | S | 照搬语义（运行期接口出现/消失后监听器跟随，是可观察行为） |
| `local-service` | [表:235](</home/vcup/projects/dnsmasq/src/option.c#L235>) / [`LOPT_LOCAL_SERVICE` 3485-3492](</home/vcup/projects/dnsmasq/src/option.c#L3485-L3492>) 接受 `net`/`host`，其它值 `ret_err` / UDP [forward.c:1671-1705](</home/vcup/projects/dnsmasq/src/forward.c#L1671-L1705>)、TCP [forward.c:2399-2429](</home/vcup/projects/dnsmasq/src/forward.c#L2399-L2429>)、地址表维护 [network.c:271-289](</home/vcup/projects/dnsmasq/src/network.c#L271-L289>)、**后置覆盖** [option.c:6305-6315](</home/vcup/projects/dnsmasq/src/option.c#L6305-L6315>) | 关；仅当**未**配置 `interface`/`except-interface`/`listen-address`/`auth-server` 时才生效，否则被静默 reset | S | 显式兼容选项（"未配置即安全"的默认姿态值得保留，但必须显式声明为策略而非常量；来源不匹配为**静默丢弃**，Loimi 须登记客户端可见差异） |
| `query-port` | [表:263](</home/vcup/projects/dnsmasq/src/option.c#L263>) / [`'Q'` 3503-3510](</home/vcup/projects/dnsmasq/src/option.c#L3503-L3510>)，`0` 置 `osport=1` / 出站源端口 [network.c:1524-1545](</home/vcup/projects/dnsmasq/src/network.c#L1524-L1545>)、[network.c:1737-1762](</home/vcup/projects/dnsmasq/src/network.c#L1737-L1762>) | 0=随机端口池 | S | 显式兼容选项（固定源端口削弱抗投毒，man [dnsmasq.8:195-201](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L195-L201>) 自述；默认必须随机） |
| `min-port` | [表:338](</home/vcup/projects/dnsmasq/src/option.c#L338>) / [`LOPT_MINPORT` 3444-3447](</home/vcup/projects/dnsmasq/src/option.c#L3444-L3447>) `atoi_check16` / 端口池 [network.c:1386-1430](</home/vcup/projects/dnsmasq/src/network.c#L1386-L1430>)、[forward.c:2859-2865](</home/vcup/projects/dnsmasq/src/forward.c#L2859-L2865>)；只配一个时另一个取 `MIN_PORT`/`MAX_PORT`（[dnsmasq.c:258-270](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L258-L270>)，常量 [dns-protocol.h:19-20](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L19-L20>)) | 0=不限制（实际用 `MIN_PORT`=1024 起） | S | 照搬语义（防火墙友好是真实运维需求；越界组合 `die` 的行为须保留为显式失败） |
| `max-port` | [表:339](</home/vcup/projects/dnsmasq/src/option.c#L339>) / [`LOPT_MAXPORT` 3449-3452](</home/vcup/projects/dnsmasq/src/option.c#L3449-L3452>) / 同上；`max<min` → `die` "max_port cannot be smaller than min_port" [dnsmasq.c:265-266](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L265-L266>)、`port-limit` 大于可用端口数 → `die` [dnsmasq.c:268-270](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L268-L270>) | 0 | S | 照搬语义 |
| `port-limit` | [表:399](</home/vcup/projects/dnsmasq/src/option.c#L399>) / [`LOPT_RANDPORT_LIM` 3512-3515](</home/vcup/projects/dnsmasq/src/option.c#L3512-L3515>)，`<1` → `ret_err` / `allocate_rfd()` [forward.c:2845-2890](</home/vcup/projects/dnsmasq/src/forward.c#L2845-L2890>) | 1（[option.c:5986](</home/vcup/projects/dnsmasq/src/option.c#L5986>)） | S | 显式兼容选项（>1 同时增加健壮性与资源/安全面，man [dnsmasq.8:201-209](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L201-L209>)） |
| `max-tcp-connections` | [表:403](</home/vcup/projects/dnsmasq/src/option.c#L403>) / [`LOPT_MAX_PROCS` 5450-5457](</home/vcup/projects/dnsmasq/src/option.c#L5450-L5457>)，`<1` → `ret_err` / 槽位分配 [dnsmasq.c:433-437](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L433-L437>)、**满槽不进 poll** [dnsmasq.c:1911-1926](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1911-L1926>) | `MAX_PROCS`=20（[config.h:18](</home/vcup/projects/dnsmasq/src/config.h#L18>)、[option.c:5988](</home/vcup/projects/dnsmasq/src/option.c#L5988>)） | S | **规范修正 + 新增语义**：fork-per-connection 是进程模型细节（不照搬，[需求](</home/vcup/projects/loimi/docs/requirements.md#L68>) 已明令禁止）；但"满槽时新连接在内核 backlog 排队、客户端看不到任何错误"是无法自行诊断的行为，Loimi 须显式选择并声明（见 §5 候选 4） |

### 1.B 上游与视图规则（17 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `no-resolv` | [表:252](</home/vcup/projects/dnsmasq/src/option.c#L252>) / 布尔 `OPT_NO_RESOLV`（[option.c:474](</home/vcup/projects/dnsmasq/src/option.c#L474>)）/ [dnsmasq.c:994-1008](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L994-L1008>)：清空 `resolv_files`，覆盖 `resolv-file` 时**只告警**；无上游时告警 | 关（读 `RESOLVFILE`） | S | 照搬语义（"不读系统 resolv.conf"必须可表达） |
| `resolv-file` | [表:219](</home/vcup/projects/dnsmasq/src/option.c#L219>) / [`'r'` 2304-2331](</home/vcup/projects/dnsmasq/src/option.c#L2304-L2331>) 首个替换默认项、后续追加 / 轮询 `poll_resolv()` [dnsmasq.c:1770-1843](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1770-L1843>) | `RESOLVFILE`=`/etc/resolv.conf`（[config.h:231-236](</home/vcup/projects/dnsmasq/src/config.h#L231-L236>)、[option.c:5973-5975](</home/vcup/projects/dnsmasq/src/option.c#L5973-L5975>)） | S | 照搬语义（多文件取"最后变更者"，man 语义保留） |
| `servers-file` | [表:220](</home/vcup/projects/dnsmasq/src/option.c#L220>) / [`LOPT_SERVERS_FILE` 2334-2336](</home/vcup/projects/dnsmasq/src/option.c#L2334-L2336>) / `read_servers_file()` [option.c:5842-5857](</home/vcup/projects/dnsmasq/src/option.c#L5842-L5857>)，读前 `mark_servers(SERV_FROM_FILE)` 再 `cleanup_servers()` | 无 | S | 照搬语义（**唯一随 SIGHUP 重读的配置文件**，见 §3.2；只允许 `server`/`rev-server`，其它选项触发 "illegal option" [option.c:5586](</home/vcup/projects/dnsmasq/src/option.c#L5586>)） |
| `no-poll` | [表:213](</home/vcup/projects/dnsmasq/src/option.c#L213>) / 布尔 `OPT_NO_POLL`（[option.c:462](</home/vcup/projects/dnsmasq/src/option.c#L462>)）/ `poll_resolv()` 首行直接 return [dnsmasq.c:1778](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1778>)；SIGHUP 时改走 `reload_servers()` [dnsmasq.c:1591-1594](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1591-L1594>)；与多 resolv 文件互斥 → `die` [option.c:6244-6248](</home/vcup/projects/dnsmasq/src/option.c#L6244-L6248>) | 关（主动轮询+inotify） | S | 照搬语义（"只在收到信号时重读"是明确的可观察更新语义） |
| `server` | [表:246](</home/vcup/projects/dnsmasq/src/option.c#L246>) / [`'S'`/`LOPT_LOCAL`/`'A'` 共用 3058-3158](</home/vcup/projects/dnsmasq/src/option.c#L3058-L3158>)：`parse_server()` [option.c:900-](</home/vcup/projects/dnsmasq/src/option.c#L900>)、多域展开、`#`=回标准服务器（`SERV_USE_RESOLV`，解析 [option.c:912-918](</home/vcup/projects/dnsmasq/src/option.c#L912-L918>)、消费 [domain-match.c:230-235](</home/vcup/projects/dnsmasq/src/domain-match.c#L230-L235>)）/ 选路 `lookup_domain()` [domain-match.c:106-374](</home/vcup/projects/dnsmasq/src/domain-match.c#L106-L374>)、`filter_servers()` [domain-match.c:284-374](</home/vcup/projects/dnsmasq/src/domain-match.c#L284-L374>)，优先级常量与排序 [domain-match.c:560-570](</home/vcup/projects/dnsmasq/src/domain-match.c#L560-L570>) | 无（除 resolv 读入） | S | **规范修正**（不照搬语法）：最长后缀/标签边界是**视图语义**，须转译为 `DnsRule`；`/*x/` 通配、`//` 无点名、`#` 回默认、`.domain` 历史等价形式**不进入 Loimi 配置面**，导入时翻译并保留来源（沿用 [DNS 设计 §2.4](</home/vcup/projects/loimi/docs/models/dns/design.md#L194>)） |
| `rev-server` | [表:247](</home/vcup/projects/dnsmasq/src/option.c#L247>) / [`LOPT_REV_SERV` 3161-3197](</home/vcup/projects/dnsmasq/src/option.c#L3161-L3197>)：前缀缺省 32/128，`domain_rev4/6()` 展开为 in-addr.arpa 域 / 与 `server` 同路径 | 无 | S | 新增语义（`server` 的高级语法糖；Loimi 用"反向域规则"表达，导入时展开，不引入 `rev-server` 语法） |
| `local` | [表:248](</home/vcup/projects/dnsmasq/src/option.c#L248>) / 同 `'S'` 分支，无地址 → `SERV_LITERAL_ADDRESS`（[option.c:3092-3093](</home/vcup/projects/dnsmasq/src/option.c#L3092-L3093>)）/ 字面应答 `is_local_answer()` [domain-match.c:379-409](</home/vcup/projects/dnsmasq/src/domain-match.c#L379-L409>)、`make_local_answer()` [domain-match.c:411-475](</home/vcup/projects/dnsmasq/src/domain-match.c#L411-L475>)，"无处可转"时 `setup_reply()` [rfc1035.c:1270-1299](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1270-L1299>) 给 **REFUSED**（[rfc1035.c:1291-1297](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1291-L1297>)） | 无 | S | 规范修正（`local=/d/` 的"本地权威但无记录"语义须映射为具名 `PolicyEmpty`，不得冒充上游 NODATA；无规则时给 REFUSED 而非 NXDOMAIN 这一点对照规范另行判定） |
| `address` | [表:249](</home/vcup/projects/dnsmasq/src/option.c#L249>) / 同分支，`#`→`SERV_ALL_ZEROS`、IPv4/IPv6 字面 → `SERV_4ADDR/SERV_6ADDR`（[option.c:3094-3104](</home/vcup/projects/dnsmasq/src/option.c#L3094-L3104>)）/ 应答填 `0.0.0.0`/`::` 或字面地址 [domain-match.c:437-467](</home/vcup/projects/dnsmasq/src/domain-match.c#L437-L467>)，TTL 用 `local_ttl` | 无 | S | 显式兼容选项（`address=/#/` 是广告拦截式全量改写；Loimi 只作为显式策略规则存在，默认不存在） |
| `domain` / `domain-suffix` | [表:231-232](</home/vcup/projects/dnsmasq/src/option.c#L231-L232>) / [`'s'`/`LOPT_SYNTH` 2621-2801](</home/vcup/projects/dnsmasq/src/option.c#L2621-L2801>)：第二参数可为 CIDR 或 `local`，`local` 额外注册反查字面域与域本身 / `daemon->domain_suffix` 用于 `expand-hosts` [cache.c:1487-1496](</home/vcup/projects/dnsmasq/src/cache.c#L1487-L1496>) 与 srv 名补全 [option.c:6281-6300](</home/vcup/projects/dnsmasq/src/option.c#L6281-L6300>) | 空 | S | 照搬语义（单一默认域是本地名装配的必需输入；但 `domain=...,<cidr>,local` 的复合写法须拆成"默认域"+"条件域"两个概念） |
| `domain-needed` | [表:268](</home/vcup/projects/dnsmasq/src/option.c#L268>) / 布尔 `OPT_NODOTS_LOCAL`（[option.c:429](</home/vcup/projects/dnsmasq/src/option.c#L429>)）/ UDP [forward.c:355-362](</home/vcup/projects/dnsmasq/src/forward.c#L355-L362>)、TCP [forward.c:2589-2595](</home/vcup/projects/dnsmasq/src/forward.c#L2589-L2595>)：无点名 A/AAAA 不上游，本地有则 `F_NOERR` 否则 `F_NXDOMAIN` | 关 | S | 显式兼容选项（Windows 风格"不转发单标签名"；默认应走规范路径） |
| `expand-hosts` | [表:253](</home/vcup/projects/dnsmasq/src/option.c#L253>) / 布尔 `OPT_EXPAND`（[option.c:431](</home/vcup/projects/dnsmasq/src/option.c#L431>)）/ `read_hostsfile()` [cache.c:1487-1500](</home/vcup/projects/dnsmasq/src/cache.c#L1487-L1500>) | 关 | S | 照搬语义（hosts 短名补默认域；man 明确**不**作用于 cname/PTR/TXT [dnsmasq.8:69-72](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L69-L72>)） |
| `localise-queries` | [表:280](</home/vcup/projects/dnsmasq/src/option.c#L280>) / 布尔 `OPT_LOCALISE`（[option.c:496](</home/vcup/projects/dnsmasq/src/option.c#L496>)）/ 目的地址→接口掩码 [forward.c:1783-1807](</home/vcup/projects/dnsmasq/src/forward.c#L1783-L1807>)；裁剪点两处：interface-name/dynamic-host [rfc1035.c:1953-1978](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1953-L1978>)、hosts/DHCP 缓存 [rfc1035.c:2002-2078](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2002-L2078>)；**同时抑制 auth-zone 直达** [forward.c:1843](</home/vcup/projects/dnsmasq/src/forward.c#L1843>)、[forward.c:2515](</home/vcup/projects/dnsmasq/src/forward.c#L2515>) | 关 | S | **规范修正**：仅 IPv4、仅本地数据（man [dnsmasq.8:335-344](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L335-L344>)）的裁剪是"按查询目的地址选答案"，Loimi 应表达为视图选择输入而非答案级过滤（见 §3.1(d)、§5 候选 5） |
| `all-servers` | [表:328](</home/vcup/projects/dnsmasq/src/option.c#L328>) / 布尔 `OPT_ALL_SERVERS`（[option.c:541](</home/vcup/projects/dnsmasq/src/option.c#L541>)）/ `forward->forwardall=1` [forward.c:422-423](</home/vcup/projects/dnsmasq/src/forward.c#L422-L423>) | 关 | S | 显式兼容选项（扇出用带宽换时延，且放大上游可见查询量——隐私/成本面须登记） |
| `strict-order` | [表:245](</home/vcup/projects/dnsmasq/src/option.c#L245>) / 布尔 `OPT_ORDER`（[option.c:465](</home/vcup/projects/dnsmasq/src/option.c#L465>)）/ 首查 [forward.c:425-439](</home/vcup/projects/dnsmasq/src/forward.c#L425-L439>)、重试 [forward.c:483-500](</home/vcup/projects/dnsmasq/src/forward.c#L483-L500>)、TCP [forward.c:2599](</home/vcup/projects/dnsmasq/src/forward.c#L2599>)；非严格模式下 `FORWARD_TEST`=50 次 / `FORWARD_TIME`=20s 后放行扇出（[config.h:33-34](</home/vcup/projects/dnsmasq/src/config.h#L33-L34>)） | 关 | S | 照搬语义（顺序 vs 竞速是可选策略，两者都须可表达，默认取哪个须显式决定） |
| `clear-on-reload` | [表:295](</home/vcup/projects/dnsmasq/src/option.c#L295>) / 布尔 `OPT_RELOAD`（[option.c:522](</home/vcup/projects/dnsmasq/src/option.c#L522>)）/ **仅**在 resolv.conf 变更路径生效 [dnsmasq.c:1825](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1825>) | 关 | S | 照搬语义（但须记录：SIGHUP 路径**无条件**清缓存，与此开关无关，见 §3.2） |
| `ignore-address` | [表:238](</home/vcup/projects/dnsmasq/src/option.c#L238>) / [`'B'`/`LOPT_IGNORE_ADDR` 2941-2993](</home/vcup/projects/dnsmasq/src/option.c#L2941-L2993>) 共用解析，支持 `/prefix` / 回包丢弃 [forward.c:1226-1229](</home/vcup/projects/dnsmasq/src/forward.c#L1226-L1229>)，判定 [rfc1035.c:1425-1428](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1425-L1428>) | 无 | S | 显式兼容选项（**丢弃回包并继续等**而不是返回错误，客户端只看到时延；Loimi 须补可诊断的事件） |

### 1.C 本地名与配置 RR（18 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `addn-hosts` | [表:261](</home/vcup/projects/dnsmasq/src/option.c#L261>) / [`'H'` 2405-2422](</home/vcup/projects/dnsmasq/src/option.c#L2405-L2422>)，每项独立 `index`/uid / `cache_reload()` [cache.c:1669-1672](</home/vcup/projects/dnsmasq/src/cache.c#L1669-L1672>)、`read_hostsfile()` [cache.c:1426-1536](</home/vcup/projects/dnsmasq/src/cache.c#L1426-L1536>)，读失败仅 `LOG_ERR` 继续 [cache.c:1436-1440](</home/vcup/projects/dnsmasq/src/cache.c#L1436-L1440>) | 无 | S | 照搬语义（外部 hosts 导入是核心能力；**文件缺失只告警不失败**须改为可诊断状态） |
| `hostsdir` | [表:262](</home/vcup/projects/dnsmasq/src/option.c#L262>) / [`LOPT_HOST_INOTIFY` 2432-2448](</home/vcup/projects/dnsmasq/src/option.c#L2432-L2448>) 置 `AH_HOSTS` / `set_dynamic_inotify()` [inotify.c:193-278](</home/vcup/projects/dnsmasq/src/inotify.c#L193-L278>) 首次读入；`inotify_check()` [inotify.c:280-380](</home/vcup/projects/dnsmasq/src/inotify.c#L280-L380>) 增量：删除时 `cache_remove_uid()`，否则 `read_hostsfile()` 重读该文件 | 无 | S | 照搬语义（**"改文件即生效、不需 SIGHUP"** 是必须保留的可观察语义；告警与原子性见 §6 U-3） |
| `no-hosts` | [表:212](</home/vcup/projects/dnsmasq/src/option.c#L212>) / 布尔 `OPT_NO_HOSTS`（[option.c:444](</home/vcup/projects/dnsmasq/src/option.c#L444>)）/ [cache.c:1659-1667](</home/vcup/projects/dnsmasq/src/cache.c#L1659-L1667>) | 关（读 `HOSTSFILE`=`/etc/hosts`，[config.h:49](</home/vcup/projects/dnsmasq/src/config.h#L49>)） | S | 照搬语义 |
| `host-record` | [表:361](</home/vcup/projects/dnsmasq/src/option.c#L361>) / [`LOPT_HOST_REC` 5257-5330](</home/vcup/projects/dnsmasq/src/option.c#L5257-L5330>)：多名字、A/AAAA、纯数字当 TTL；顺序保留（PTR 给首名）/ `cache_reload()` [cache.c:1637-1657](</home/vcup/projects/dnsmasq/src/cache.c#L1637-L1657>) 用 `hr->ttl`；TTL 缺省在 [option.c:6138-6145](</home/vcup/projects/dnsmasq/src/option.c#L6138-L6145>) 填 `local_ttl` | TTL 缺省=`local_ttl`（默认 0） | S | 照搬语义（但 `local-ttl=0` 的语义须按 §5 候选 3 重新定） |
| `dynamic-host` | [表:395](</home/vcup/projects/dnsmasq/src/option.c#L395>) / [`LOPT_INTNAME`/`LOPT_DYNHOST` 4904-4966](</home/vcup/projects/dnsmasq/src/option.c#L4904-L4966>)：与 `interface-name` 同解析，`dynamic-host` 必须给地址（否则 `ret_err`）；`/4`/`/6` 收窄 / 地址在应答期由当前接口地址合成 [network.c:360-410](</home/vcup/projects/dnsmasq/src/network.c#L360-L410>)、[rfc1035.c:1937-1995](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1937-L1995>) | 无 | S | 新增语义（"名字→接口当前地址"是动态装配能力，参考只有字节级实现；Loimi 应表达为"名称绑定到接口存在期"，man 自述 TTL 恒 0 [dnsmasq.8:711-715](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L711-L715>)） |
| `interface-name` | [表:319](</home/vcup/projects/dnsmasq/src/option.c#L319>) / 同上解析 / 同上应答期枚举，`enumerate_interfaces()` 每次现算 | 无 | S | 照搬语义（接口名→地址的可观察映射；同样受 `localise-queries` 裁剪） |
| `cname` | [表:341](</home/vcup/projects/dnsmasq/src/option.c#L341>) / [`LOPT_CNAME` 4968-5018](</home/vcup/projects/dnsmasq/src/option.c#L4968-L5018>)：多别名逗号、末项为目标或 TTL、**重复别名 `ret_err`** / `cache_reload()` 插入 [cache.c:1587-1600](</home/vcup/projects/dnsmasq/src/cache.c#L1587-L1600>) 带 `make_non_terminals()`；TTL 缺省补 `local_ttl` [option.c:6147-6159](</home/vcup/projects/dnsmasq/src/option.c#L6147-L6159>)，环检测 `NOLOOP/TESTLOOP` 同段 | TTL 缺省=`local_ttl` | S | 照搬语义（目标必须是参考已知名字、不能是上游记录，man [dnsmasq.8:732-743](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L732-L743>)；这条限制须转为 Loimi 的显式校验而非运行期空答） |
| `mx-host` | [表:221](</home/vcup/projects/dnsmasq/src/option.c#L221>) / [`'m'` 2338-2365](</home/vcup/projects/dnsmasq/src/option.c#L2338-L2365>)，`name[,target][,pref]`，坏偏好/坏名 `ret_err` / 应答 [rfc1035.c:2101-2120](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2101-L2120>)，`rec->offset` 供 additional 段 | 无 | S | 照搬语义 |
| `mx-target` | [表:222](</home/vcup/projects/dnsmasq/src/option.c#L222>) / [`'t'` 2369-2372](</home/vcup/projects/dnsmasq/src/option.c#L2369-L2372>) / `!mx->target` 时回填 [option.c:6239-6242](</home/vcup/projects/dnsmasq/src/option.c#L6239-L6242>) | 空 | S | 照搬语义 |
| `localmx` | [表:254](</home/vcup/projects/dnsmasq/src/option.c#L254>) / 布尔 `OPT_LOCALMX`（[option.c:459](</home/vcup/projects/dnsmasq/src/option.c#L459>)）/ 本地名无 MX 时补一条 [rfc1035.c:2122-2133](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2122-L2133>)；与 `selfmx`/`mx-target` 互斥检查 [option.c:6214-6242](</home/vcup/projects/dnsmasq/src/option.c#L6214-L6242>) | 关 | S | 显式兼容选项 |
| `selfmx` | [表:239](</home/vcup/projects/dnsmasq/src/option.c#L239>) / 布尔 `OPT_SELFMX`（[option.c:430](</home/vcup/projects/dnsmasq/src/option.c#L430>)）/ 同上，目标取自身名 | 关 | S | 显式兼容选项 |
| `srv-host` | [表:279](</home/vcup/projects/dnsmasq/src/option.c#L279>) / [`'W'` 5199-5255](</home/vcup/projects/dnsmasq/src/option.c#L5199-L5255>)：`name[,target[,port[,prio[,weight]]]]`，**port 缺省 1、prio/weight 缺省 0** / 应答 [rfc1035.c:2135-2174](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2135-L2174>) 且每条被答 SRV 移到链尾（轮转） | 无 | S | 照搬语义（默认 port=1 是可疑默认，须核对是否 Loimi 沿用——属 §6 U-4） |
| `txt-record` | [表:281](</home/vcup/projects/dnsmasq/src/option.c#L281>) / [`'Y'` 5152-5197](</home/vcup/projects/dnsmasq/src/option.c#L5152-L5197>)：逗号分多串、每串满 255 自动开新串（**不是错误**） / 应答 [rfc1035.c:1783-1794](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1783-L1794>) | 无 | S | 照搬语义（255 字节切分是 RFC 1035 字符-串要求，属规范实现） |
| `ptr-record` | [表:306](</home/vcup/projects/dnsmasq/src/option.c#L306>) / [`LOPT_PTR` 5020-5043](</home/vcup/projects/dnsmasq/src/option.c#L5020-L5043>) / 应答与 `in_arpa_name_2_addr` 分支合并 [rfc1035.c:1795-1940](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1795-L1940>)，`make_non_terminals()` [cache.c:1702-1706](</home/vcup/projects/dnsmasq/src/cache.c#L1702-L1706>) | 无 | S | 照搬语义 |
| `naptr-record` | [表:307](</home/vcup/projects/dnsmasq/src/option.c#L307>) / [`LOPT_NAPTR` 5045-5083](</home/vcup/projects/dnsmasq/src/option.c#L5045-L5083>)：必须≥6 段，第 7 段可选 replace / 应答 [rfc1035.c:2176-2192](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2176-L2192>) | 无 | S | 照搬语义 |
| `caa-record` | [表:282](</home/vcup/projects/dnsmasq/src/option.c#L282>) / [`LOPT_CAA` 5121-5150](</home/vcup/projects/dnsmasq/src/option.c#L5121-L5150>)：`name,flags,tag,value`；`new->txt[0]=flags` 前**只做 `atoi_check`，无 0–255 范围校验** / 应答走通用 `daemon->rr` 链 [rfc1035.c:1783-1794](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1783-L1794>) | 无 | S | 规范修正（见 §3.3 静默截断清单；CAA flags 是单字节，越界应显式失败） |
| `dns-rr` | [表:283](</home/vcup/projects/dnsmasq/src/option.c#L283>) / [`LOPT_RR` 5085-5119](</home/vcup/projects/dnsmasq/src/option.c#L5085-L5119>)：`name,type[,hex]`，`parse_hex` 失败 → `ret_err("bad RR record")` / 应答同上 | 无 | S | 显式兼容选项（任意类型 RR 注入：**不校验 rdata 与该类型的结构匹配**，见 §3.3；Loimi 若提供须加类型模板校验，或明确不支持） |
| `synth-domain` | [表:373](</home/vcup/projects/dnsmasq/src/option.c#L373>) / [`LOPT_SYNTH` 2621-2801](</home/vcup/projects/dnsmasq/src/option.c#L2621-L2801>)：`domain,start[-end]\|CIDR[,prefix[*]]`，`/4`/`/6` 前缀收窄 / 正向 `is_name_synthetic()` [domain.c:25-150](</home/vcup/projects/dnsmasq/src/domain.c#L25-L150>)、反查 `is_rev_synth()` [domain.c:153-200](</home/vcup/projects/dnsmasq/src/domain.c#L153-L200>)，调用点 [rfc1035.c:2091-2092](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2091-L2092>)、[rfc1035.c:1913](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1913>)、[auth.c:260](</home/vcup/projects/dnsmasq/src/auth.c#L260>)、[auth.c:420](</home/vcup/projects/dnsmasq/src/auth.c#L420>) | 无 | S | 新增语义（参考的合成 A/AAAA/PTR 是"地址空间↔名字"映射；Loimi 需判断这是否属于 L-DNS-03 的本地名能力，还是须显式声明为合成答案并在报告中标 EDE 29 `Synthesized`（[dns-protocol.h:120](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L120>)）） |

### 1.D 缓存与 TTL（12 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `cache-size` | [表:223](</home/vcup/projects/dnsmasq/src/option.c#L223>) / [`'c'` 3413-3437](</home/vcup/projects/dnsmasq/src/option.c#L3413-L3437>)：负数→0，>5000000→5000000（**静默钳制**） / `cache_init()` [cache.c:175-196](</home/vcup/projects/dnsmasq/src/cache.c#L175-L196>) 一次性分配；>10000 仅告警 [dnsmasq.c:876-879](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L876-L879>)；`0`=不分配缓存条目（`cache_init()` 的 `cachesize > 0` 判定 [cache.c:182-192](</home/vcup/projects/dnsmasq/src/cache.c#L182-L192>)） | `CACHESIZ`=150（[config.h:39](</home/vcup/projects/dnsmasq/src/config.h#L39>)、[option.c:5968](</home/vcup/projects/dnsmasq/src/option.c#L5968>)） | S | 照搬语义（容量可配 + `0` 关闭）；**容量数值不是产品默认**，Loimi 自己的默认另定 |
| `cache-rr` | [表:260](</home/vcup/projects/dnsmasq/src/option.c#L260>) / [`LOPT_CACHE_RR`/`LOPT_FILTER_RR` 共用 3575-3613](</home/vcup/projects/dnsmasq/src/option.c#L3575-L3613>)，`atoi_check` 或 `rrtype()`，失败 → `ret_err("bad RR type")` / 可缓存类型判定 [rfc1035.c:788-805](</home/vcup/projects/dnsmasq/src/rfc1035.c#L788-L805>)，`T_ANY` 特例 | 仅 A/AAAA/CNAME 天然缓存；SRV/PTR 在硬编码白名单，其余需此项 | S | 照搬语义（"哪些类型可缓存"须为配置面而非硬编码白名单） |
| `max-cache-ttl` | [表:335](</home/vcup/projects/dnsmasq/src/option.c#L335>) / TTL 共用分支 [3517-3549](</home/vcup/projects/dnsmasq/src/option.c#L3517-L3549>) / **仅插入时**钳制 [cache.c:680-681](</home/vcup/projects/dnsmasq/src/cache.c#L680-L681>) | 0=不钳 | S | 照搬语义（与 `max-ttl` 分属两个量，见 §3.4） |
| `min-cache-ttl` | [表:334](</home/vcup/projects/dnsmasq/src/option.c#L334>) / 同分支，**`>TTL_FLOOR_LIMIT` 静默钳到 3600** [option.c:3532-3537](</home/vcup/projects/dnsmasq/src/option.c#L3532-L3537>)，常量 [config.h:40](</home/vcup/projects/dnsmasq/src/config.h#L40>) / 仅插入时 [cache.c:682-683](</home/vcup/projects/dnsmasq/src/cache.c#L682-L683>)，DNSSEC 键例外走 `DNSSEC_MIN_TTL`=60 [cache.c:664-677](</home/vcup/projects/dnsmasq/src/cache.c#L664-L677>)、[config.h:48](</home/vcup/projects/dnsmasq/src/config.h#L48>) | 0 | S | 显式兼容选项（人为延长 TTL 违反上游声明寿命；man 自述"generally a bad idea" [dnsmasq.8:100-104](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L100-L104>)） |
| `max-ttl` | [表:333](</home/vcup/projects/dnsmasq/src/option.c#L333>) / 同分支 / **两处生效**：入缓存 [rfc1035.c:752-753](</home/vcup/projects/dnsmasq/src/rfc1035.c#L752-L753>)、[rfc1035.c:834-835](</home/vcup/projects/dnsmasq/src/rfc1035.c#L834-L835>)；出回复 `crec_ttl()` [rfc1035.c:1601-1606](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1601-L1606>) | 0 | S | 照搬语义（但**不得**与 `max-cache-ttl` 合并为一个字段，见 [DNS 设计 §2.4](</home/vcup/projects/loimi/docs/models/dns/design.md#L210>)） |
| `neg-ttl` | [表:332](</home/vcup/projects/dnsmasq/src/option.c#L332>) / 同分支 [3528-3529](</home/vcup/projects/dnsmasq/src/option.c#L3528-L3529>) / 无 SOA 时的负缓存寿命 [rfc1035.c:1092-1118](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1092-L1118>)，并置 `F_NO_RR` | 0=无 SOA 则不缓存 | S | **显式兼容选项**（RFC 2308 §5 "SHOULD NOT cache"；man 明确此选项的用途 [dnsmasq.8:83-90](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L83-L90>)。默认必须保持"无 SOA 不缓存"） |
| `no-negcache` | [表:256](</home/vcup/projects/dnsmasq/src/option.c#L256>) / 布尔 `OPT_NO_NEG`（[option.c:463](</home/vcup/projects/dnsmasq/src/option.c#L463>)）/ 负答案不插入 [rfc1035.c:1080](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1080>) | 关 | S | 照搬语义（"完全关闭负缓存"是独立于 `neg-ttl` 的开关） |
| `use-stale-cache` | [表:401](</home/vcup/projects/dnsmasq/src/option.c#L401>) / [`LOPT_STALE_CACHE` 5332-5349](</home/vcup/projects/dnsmasq/src/option.c#L5332-L5349>)：**0 存为 -1**（=无限期服务过期数据；负数本已被 `numeric_check` 拒绝，`<0` 检查是冗余防线）/ `is_expired()` [cache.c:464-486](</home/vcup/projects/dnsmasq/src/cache.c#L464-L486>)，DS/DNSKEY 永不借用；回复 TTL 为 0 [rfc1035.c:1597-1599](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1597-L1599>)；EDE 3 [forward.c:1957-1959](</home/vcup/projects/dnsmasq/src/forward.c#L1957-L1959>)、[dns-protocol.h:94](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L94>)，日志 [cache.c:2132-2133](</home/vcup/projects/dnsmasq/src/cache.c#L2132-L2133>) | 关；开启后窗口 `STALE_CACHE_EXPIRY`=86400（[config.h:70](</home/vcup/projects/dnsmasq/src/config.h#L70>)） | S | **规范修正**（RFC 8767 §4 MUST：过期记录回复 TTL 必须 > 0。参考给 0 是规范冲突，不可照搬，沿用 [DNS 设计 §2.4](</home/vcup/projects/loimi/docs/models/dns/design.md#L197>)） |
| `local-ttl` | [表:255](</home/vcup/projects/dnsmasq/src/option.c#L255>) / 同 TTL 分支 [3547-3548](</home/vcup/projects/dnsmasq/src/option.c#L3547-L3548>) / 用于 hosts/配置/DHCP 名 [rfc1035.c:1576-1591](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1576-L1591>) `crec_ttl()`、`make_local_answer` [domain-match.c:441](</home/vcup/projects/dnsmasq/src/domain-match.c#L441>)、[cache.c:1644](</home/vcup/projects/dnsmasq/src/cache.c#L1644>) | 0（man 明确"default sets TTL to zero, meaning requester should not cache" [dnsmasq.8:73-80](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L73-L80>)） | S | **规范修正 / 新增语义**：0 表示"下游不应缓存"，不等于"永久有效"；Loimi 的 Local 答案寿命须显式声明（§5 候选 3） |
| `no-round-robin` | [表:257](</home/vcup/projects/dnsmasq/src/option.c#L257>) / 布尔 `OPT_NORR`（[option.c:608](</home/vcup/projects/dnsmasq/src/option.c#L608>)）/ `cache_find_by_name()` 的 `no_rr` [cache.c:1166-1168](</home/vcup/projects/dnsmasq/src/cache.c#L1166-L1168>)，轮转实现在 [cache.c:1200-1215](</home/vcup/projects/dnsmasq/src/cache.c#L1200-L1215>) | 关（默认轮转） | S | 照搬语义（同名多地址顺序是可观察输出；默认值可协商） |
| `fast-dns-retry` | [表:400](</home/vcup/projects/dnsmasq/src/option.c#L400>) / [`LOPT_FAST_RETRY` 3552-3572](</home/vcup/projects/dnsmasq/src/option.c#L3552-L3572>)：`<50ms` → `ret_err`；第二参数毫秒→秒 / 重试定时 [forward.c:633-640](</home/vcup/projects/dnsmasq/src/forward.c#L633-L640>)、[forward.c:3188](</home/vcup/projects/dnsmasq/src/forward.c#L3188>)；开 DNSSEC 时自动启用 [option.c:6116-6121](</home/vcup/projects/dnsmasq/src/option.c#L6116-L6121>)，默认 `DEFAULT_FAST_RETRY`=1000ms（[config.h:69](</home/vcup/projects/dnsmasq/src/config.h#L69>)） | 关（除非 `dnssec`） | S | 新增语义（"服务器侧自建重试"改变上游可见查询量与客户端超时语义，man [dnsmasq.8:105-116](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L105-L116>)；Loimi 须作为显式预算项） |
| `dns-forward-max` | [表:294](</home/vcup/projects/dnsmasq/src/option.c#L294>) / [`'0'` 3454-3457](</home/vcup/projects/dnsmasq/src/option.c#L3454-L3457>) / `get_new_frec()` [forward.c:3124-3206](</home/vcup/projects/dnsmasq/src/forward.c#L3124-L3206>)：**按 server-group 计数**，满则 `query_full()` 告警并返回 NULL → 上层回 REFUSED [forward.c:369-371](</home/vcup/projects/dnsmasq/src/forward.c#L369-L371>) | `FTABSIZ`=150（[config.h:17](</home/vcup/projects/dnsmasq/src/config.h#L17>)、[option.c:5969](</home/vcup/projects/dnsmasq/src/option.c#L5969>)）；也决定随机端口池规模 `ftabsize/2` [dnsmasq.c:423-431](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L423-L431>) | S | 照搬语义（"按 server-group 而非全局"是 man 明确的可观察语义 [dnsmasq.8:878-884](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L878-L884>)；与端口池耦合是参考实现内部选择，不照搬） |

### 1.E 过滤 / 反投毒 / 环检测（12 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `bogus-priv` | [表:236](</home/vcup/projects/dnsmasq/src/option.c#L236>) / 布尔 `OPT_BOGUSPRIV`（[option.c:424](</home/vcup/projects/dnsmasq/src/option.c#L424>)）/ 反查字面 NXDOMAIN [rfc1035.c:1924-1933](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1924-L1933>)（条件是"无域名专属 server"），前缀表 `private_net/private_net6()` [rfc1035.c:410-440](</home/vcup/projects/dnsmasq/src/rfc1035.c#L410-L440>)；另影响 DNSSEC 反查判定 [dnssec.c:1026](</home/vcup/projects/dnsmasq/src/dnssec.c#L1026>) | 关 | S | 显式兼容选项（RFC 6761 §6.1 是 SHOULD；默认关闭与 SHOULD 不对齐，见 [DNS 设计 §1.6 F26](</home/vcup/projects/loimi/docs/models/dns/design.md#L110>)） |
| `bogus-nxdomain` | [表:237](</home/vcup/projects/dnsmasq/src/option.c#L237>) / [`'B'` 2941-2993](</home/vcup/projects/dnsmasq/src/option.c#L2941-L2993>) 含 `/prefix` / 命中即以 NXDOMAIN 改写并**自行插入缓存** [rfc1035.c:1406-1422](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1406-L1422>)，调用 [forward.c:811-821](</home/vcup/projects/dnsmasq/src/forward.c#L811-L821>) 并置 EDE 15 | 无 | S | 显式兼容选项（针对通配 DNS 的本地防御；须记录"改写并缓存"这一副作用） |
| `filterwin2k` | [表:240](</home/vcup/projects/dnsmasq/src/option.c#L240>) / 布尔 `OPT_FILTER`（[option.c:432](</home/vcup/projects/dnsmasq/src/option.c#L432>)）/ `T_SOA` 本地空答 [rfc1035.c:2195-2200](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2195-L2200>)、`T_SRV` 与 `_` 开头 ANY [rfc1035.c:2271-2276](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2271-L2276>) | 关 | S | 显式兼容选项（历史 Windows 兼容；名字暗示用途但行为是"抑制 SOA/SRV"，须按实际行为登记而非按名字） |
| `filter-A` | [表:241](</home/vcup/projects/dnsmasq/src/option.c#L241>) / 与 `filter-rr` 共用 [3575-3613](</home/vcup/projects/dnsmasq/src/option.c#L3575-L3613>)，直接置 `T_A` / `rrfilter()` [rrfilter.c:161-290](</home/vcup/projects/dnsmasq/src/rrfilter.c#L161-L290>)，回复侧 [forward.c:848-849](</home/vcup/projects/dnsmasq/src/forward.c#L848-L849>)，**缓存读出侧再裁一次** [rfc1035.c:2046-2058](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2046-L2058>) | 关 | S | 规范修正（"答案被裁但缓存仍留有该 RR"导致同一查询在缓冷/缓热路径结果一致性依赖二次裁剪；Loimi 须让过滤进入 CacheIdentity 或显式不缓存） |
| `filter-AAAA` | [表:242](</home/vcup/projects/dnsmasq/src/option.c#L242>) / 同上 / 同上 | 关 | S | 规范修正（同上；另注意这是 [DNS 设计 §2.3](</home/vcup/projects/loimi/docs/models/dns/design.md#L159>) `FilterTypes` 的现实对应物） |
| `filter-rr` | [表:243](</home/vcup/projects/dnsmasq/src/option.c#L243>) / [3575-3613](</home/vcup/projects/dnsmasq/src/option.c#L3575-L3613>)，`T_ANY` 触发 RFC 8482 式 ANY 裁剪 [rrfilter.c:213-222](</home/vcup/projects/dnsmasq/src/rrfilter.c#L213-L222>) / 短路径：被过滤类型已有缓存时直接 NODATA 免 upstream [rfc1035.c:2279-2298](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2279-L2298>) | 关 | S | 显式兼容选项（那条"免上游"捷径会伪造 NODATA 观感，须登记为策略空答而非上游否定） |
| `stop-dns-rebind` | [表:326](</home/vcup/projects/dnsmasq/src/option.c#L326>) / 布尔 `OPT_NO_REBIND`（[option.c:538](</home/vcup/projects/dnsmasq/src/option.c#L538>)）/ 判定 [rfc1035.c:993-1003](</home/vcup/projects/dnsmasq/src/rfc1035.c#L993-L1003>)，结果清三段+保留 rcode [forward.c:826-838](</home/vcup/projects/dnsmasq/src/forward.c#L826-L838>)，`FREC_NOREBIND` 例外 [forward.c:1415-1416](</home/vcup/projects/dnsmasq/src/forward.c#L1415-L1416>) | 关 | S | 规范修正（客户端看到"空答案 NOERROR"而非 REFUSED；沿用 [DNS 设计 §2.4](</home/vcup/projects/loimi/docs/models/dns/design.md#L200>) 的判定，须显式策略化） |
| `rebind-domain-ok` | [表:327](</home/vcup/projects/dnsmasq/src/option.c#L327>) / [`LOPT_NO_REBIND` 3037-3056](</home/vcup/projects/dnsmasq/src/option.c#L3037-L3056>) 支持 `/a/b/` 多域 / `domain_no_rebind()` [forward.c:145-163](</home/vcup/projects/dnsmasq/src/forward.c#L145-L163>)，置位 [forward.c:413-414](</home/vcup/projects/dnsmasq/src/forward.c#L413-L414>)、[forward.c:2532](</home/vcup/projects/dnsmasq/src/forward.c#L2532>) | 无 | S | 照搬语义（例外清单是必要的显式配置） |
| `rebind-localhost-ok` | [表:348](</home/vcup/projects/dnsmasq/src/option.c#L348>) / 布尔 `OPT_LOCAL_REBIND`（[option.c:539](</home/vcup/projects/dnsmasq/src/option.c#L539>)）/ 放宽 `private_net(..., ban_localhost)` 的 localhost 禁令 [rfc1035.c:997-1001](</home/vcup/projects/dnsmasq/src/rfc1035.c#L997-L1001>) | 关 | S | 显式兼容选项（RBL 场景；安全面必须显式声明） |
| `do-0x20-encode` | [表:259](</home/vcup/projects/dnsmasq/src/option.c#L259>) / 布尔 `OPT_DO_0x20`（[option.c:610](</home/vcup/projects/dnsmasq/src/option.c#L610>)）/ 位图生成 [forward.c:391](</home/vcup/projects/dnsmasq/src/forward.c#L391>)、回包复位 [forward.c:3222](</home/vcup/projects/dnsmasq/src/forward.c#L3222>) | **关**（man 明确 2.91 起默认关 [dnsmasq.8:860-870](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L860-L870>)） | S | 新增语义（抗投毒增强，但会与少数不回显大小写的上游不兼容；Loimi 须作为显式安全档位） |
| `no-0x20-encode` | [表:258](</home/vcup/projects/dnsmasq/src/option.c#L258>) / 布尔 `OPT_NO_0x20` / 判定式 `(!OPT_NO_0x20 && OPT_DO_0x20)` [forward.c:391](</home/vcup/projects/dnsmasq/src/forward.c#L391>) | 未设 | S | **不照搬**：两个反向开关表达一个布尔量是参考的历史包袱；Loimi 用一个显式枚举（开/关/默认）即可 |
| `dns-loop-detect` | [表:387](</home/vcup/projects/dnsmasq/src/option.c#L387>) / 布尔 `OPT_LOOP_DETECT`（[option.c:597](</home/vcup/projects/dnsmasq/src/option.c#L597>)）/ 探针发送 [loop.c:22-70](</home/vcup/projects/dnsmasq/src/loop.c#L22-L70>)、命中判定 `detect_loop()` [loop.c:80-110](</home/vcup/projects/dnsmasq/src/loop.c#L80-L110>)，探针名 `test`+TXT、uid 十六进制（[config.h:67-68](</home/vcup/projects/dnsmasq/src/config.h#L67-L68>)） | 关；需要 `HAVE_LOOP`（默认开）否则 `die` [dnsmasq.c:249-252](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L249-L252>) | S | 新增语义（主动探针会向上游注入合成查询，属**上游可见行为**，必须显式开关并计入隐私/噪音账） |

### 1.F 权威服务（6 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `auth-server` | [表:364](</home/vcup/projects/dnsmasq/src/option.c#L364>) / [`LOPT_AUTHSERV` 2451-2488](</home/vcup/projects/dnsmasq/src/option.c#L2451-L2488>)：首段域名 + 若干接口/IP，可 `/4`/`/6` / `iface_check()` 判定 `dns_auth` [network.c:154-176](</home/vcup/projects/dnsmasq/src/network.c#L154-L176>)、[network.c:575](</home/vcup/projects/dnsmasq/src/network.c#L575>)；路由 [forward.c:1841-1858](</home/vcup/projects/dnsmasq/src/forward.c#L1841-L1858>)、[forward.c:2513-2530](</home/vcup/projects/dnsmasq/src/forward.c#L2513-L2530>)；应答 [forward.c:1920-1924](</home/vcup/projects/dnsmasq/src/forward.c#L1920-L1924>) | 无；**配了 auth-zone 却没此项 → `die`** [dnsmasq.c:274-277](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L274-L277>) | S | **纳入承诺，待实现**（2026-11-25 用户裁定权威服务纳入覆盖范围，U-8 已关闭；证据仍只有 S，无 Loimi 实现）：权威与转发是两个运行职能，参考把它们塞在同一进程同一 socket 集（`iface_check` 的 `auth` 出参直接决定走 `answer_auth`）；Loimi 须按独立运行职能装配 |
| `auth-zone` | [表:363](</home/vcup/projects/dnsmasq/src/option.c#L363>) / [`LOPT_AUTHZONE` 2505-2588](</home/vcup/projects/dnsmasq/src/option.c#L2505-L2588>)：子网（v4 缺省 /24、v6 缺省 /64）、`exclude:` 前缀、接口名（可 `/4`/`/6`）/ `answer_auth()` [auth.c:99-140](</home/vcup/projects/dnsmasq/src/auth.c#L99-L140>)、`filter_zone/find_subnet/find_exclude` [auth.c:54-66](</home/vcup/projects/dnsmasq/src/auth.c#L54-L66>)、NS/SOA 生成 [auth.c:633-680](</home/vcup/projects/dnsmasq/src/auth.c#L633-L680>) | 无 | S | 纳入承诺，待实现（同上；须独立表达 zone cut、子网过滤、反向区生成） |
| `auth-ttl` | [表:365](</home/vcup/projects/dnsmasq/src/option.c#L365>) / TTL 共用分支 [3541-3542](</home/vcup/projects/dnsmasq/src/option.c#L3541-L3542>) / 权威应答全部 TTL [auth.c:217-671](</home/vcup/projects/dnsmasq/src/auth.c#L217-L671>) 共 15 处 | `AUTH_TTL`=600（[config.h:63](</home/vcup/projects/dnsmasq/src/config.h#L63>)、[option.c:5982](</home/vcup/projects/dnsmasq/src/option.c#L5982>)） | S | 纳入承诺，待实现 |
| `auth-soa` | [表:366](</home/vcup/projects/dnsmasq/src/option.c#L366>) / [`LOPT_AUTHSOA` 2590-2619](</home/vcup/projects/dnsmasq/src/option.c#L2590-L2619>)：serial、hostmaster（`@`→`.`）、refresh、retry、expiry / SOA 构造 [auth.c:634-640](</home/vcup/projects/dnsmasq/src/auth.c#L634-L640>)；serial 缺省在 [dnsmasq.c:279-287](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L279-L287>)（有 RTC 用当前时间，`HAVE_BROKEN_RTC` 时强制要求） | refresh/retry/expiry = 1200/180/1209600（[config.h:64-66](</home/vcup/projects/dnsmasq/src/config.h#L64-L66>)、[option.c:5983-5985](</home/vcup/projects/dnsmasq/src/option.c#L5983-L5985>)）；hostmaster 缺省 `hostmaster.<auth-server>` [option.c:6199-6204](</home/vcup/projects/dnsmasq/src/option.c#L6199-L6204>) | S | 纳入承诺，待实现 |
| `auth-sec-servers` | [表:367](</home/vcup/projects/dnsmasq/src/option.c#L367>) / [`LOPT_AUTHSFS` 2490-2503](</home/vcup/projects/dnsmasq/src/option.c#L2490-L2503>) 列表 / NS 记录 [auth.c:669-671](</home/vcup/projects/dnsmasq/src/auth.c#L669-L671>)；**同时是 AXFR 准入条件之一** [auth.c:455-458](</home/vcup/projects/dnsmasq/src/auth.c#L455-L458>) | 无 | S | 纳入承诺，待实现 |
| `auth-peer` | [表:368](</home/vcup/projects/dnsmasq/src/option.c#L368>) / 与 `listen-address` **共用**解析 [2995-3036](</home/vcup/projects/dnsmasq/src/option.c#L2995-L3036>) 存入 `auth_peers` / AXFR 来源白名单 [auth.c:439-466](</home/vcup/projects/dnsmasq/src/auth.c#L439-L466>)，不匹配则记日志并 `return 0`；**W 已证明这不是本地终结**：TCP 会落回普通转发并把 AXFR 泄漏给上游，UDP 臂则无回复（[验收 B-24](../acceptance.md#42-dhcppxeipxe-启动链proxydhcprelaytftp-与-dhcpv6ra)） | 无 | S + W（外部实验引用） | 纳入承诺，待实现；拒绝必须在本职能内显式 REFUSED，且上游 AXFR 计数保持 0（§5 候选 6） |

### 1.G DNSSEC（8 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `dnssec` | [表:374](</home/vcup/projects/dnsmasq/src/option.c#L374>) / 布尔 `OPT_DNSSEC_VALID`（[option.c:585](</home/vcup/projects/dnsmasq/src/option.c#L585>)）/ 启动检查 [dnsmasq.c:194-213](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L194-L213>)：**无根信任锚 `die`**、**缓存不得小于默认 150 否则 `die`**、未编译 `HAVE_DNSSEC` 时 `die`；加 DO 位 [forward.c:376-386](</home/vcup/projects/dnsmasq/src/forward.c#L376-L386>)；校验 [forward.c:962-963](</home/vcup/projects/dnsmasq/src/forward.c#L962-L963>)、[dnssec.c:1974-1990](</home/vcup/projects/dnsmasq/src/dnssec.c#L1974-L1990>) | **未编译**（[config.h:206](</home/vcup/projects/dnsmasq/src/config.h#L206>) 注释） | S（代码存在）/ 编译默认关 | 新增语义（可选运行职能，**已裁定纳入，待实现**）；**不得把源码存在当部署可用**：发行版是否开 `HAVE_DNSSEC` 未知（U） |
| `trust-anchor` | [表:375](</home/vcup/projects/dnsmasq/src/option.c#L375>) / [`LOPT_TRUST_ANCHOR` 5383-5445](</home/vcup/projects/dnsmasq/src/option.c#L5383-L5445>)：`name,[class,][keytag,algo,digesttype,digest]`，空白容错（RFC 4034），负信任锚=只给名字 / 插入缓存 [cache.c:1601-1626](</home/vcup/projects/dnsmasq/src/cache.c#L1601-L1626>)（`digestlen==0` → `F_NEG\|F_DNSSECOK`） | 无 | S | 新增语义 |
| `dnssec-check-unsigned` | [表:377](</home/vcup/projects/dnsmasq/src/option.c#L377>) / [`LOPT_DNSSEC_CHECK` 5373-5381](</home/vcup/projects/dnsmasq/src/option.c#L5373-L5381>)：只接受 `no`（置 `OPT_DNSSEC_IGN_NS`），其它值 `ret_err` / 传入校验器 [forward.c:962-963](</home/vcup/projects/dnsmasq/src/forward.c#L962-L963>)、[forward.c:2287-2288](</home/vcup/projects/dnsmasq/src/forward.c#L2287-L2288>) | 检查开启（默认 `check_unsigned=1`）；man 说明 2.80 起改默认并解释原因 [dnsmasq.8:911-924](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L911-L924>) | S | **规范修正**：`=no` 让未签名答复直接通过，man 自述"inherently dangerous"；Loimi 默认必须检查，`no` 仅作显式受限兼容 |
| `dnssec-no-timecheck` | [表:378](</home/vcup/projects/dnsmasq/src/option.c#L378>) / 布尔 `OPT_DNSSEC_TIME`（[option.c:589](</home/vcup/projects/dnsmasq/src/option.c#L589>)）/ 启动置位 [dnsmasq.c:941-943](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L941-L943>)；SIGINT 后关闭并清缓存 [dnsmasq.c:1711-1718](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1711-L1718>)、`is_check_date()` [dnssec.c:113-140](</home/vcup/projects/dnsmasq/src/dnssec.c#L113-L140>) | 关 | S | 新增语义（无 RTC 设备的引导问题；Loimi 须把它表达为"时间可信度"状态而不是一个开关，见 §5 候选 7） |
| `dnssec-timestamp` | [表:379](</home/vcup/projects/dnsmasq/src/option.c#L379>) / [`LOPT_DNSSEC_STAMP` 5369-5371](</home/vcup/projects/dnsmasq/src/option.c#L5369-L5371>) / `setup_timestamp()` [dnssec.c:68-108](</home/vcup/projects/dnsmasq/src/dnssec.c#L68-L108>)：文件不存在则创建并把 mtime 设为 2015-01-01；mtime 落后于当前时间即认为时间可信；降权后创建（[dnsmasq.c:922-936](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L922-L936>)）；周期性 utimes [dnsmasq.c:1748-1752](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1748-L1752>) | 无 | S | 新增语义（持久化"时间曾经可信"证据；Loimi 须声明该文件是可写的持久状态，且与时钟回拨的交互要单列） |
| `dnssec-limits` | [表:380](</home/vcup/projects/dnsmasq/src/option.c#L380>) / [`LOPT_DNSSEC_LIMITS` 5351-5367](</home/vcup/projects/dnsmasq/src/option.c#L5351-L5367>)：四项按序、**值 0 = 保留默认而非禁用** / 限额消费 [dnssec.c:479](</home/vcup/projects/dnsmasq/src/dnssec.c#L479>)、[dnssec.c:1592](</home/vcup/projects/dnsmasq/src/dnssec.c#L1592>)、[forward.c:416-417](</home/vcup/projects/dnsmasq/src/forward.c#L416-L417>) | sig_fail 20 / crypto 200 / work 40 / nsec3_iters 150（[config.h:26-29](</home/vcup/projects/dnsmasq/src/config.h#L26-L29>)，顺序由 `LIMIT_SIG_FAIL`=0… 决定 [dnsmasq.h:858-862](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L858-L862>)；赋值 [option.c:5992-5996](</home/vcup/projects/dnsmasq/src/option.c#L5992-L5996>)） | S | 照搬语义（DoS 预算必须可配且超限→BOGUS 是 man 明确的语义 [dnsmasq.8:953-961](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L953-L961>)） |
| `proxy-dnssec` | [表:354](</home/vcup/projects/dnsmasq/src/option.c#L354>) / 布尔 `OPT_DNSSEC_PROXY`（[option.c:562](</home/vcup/projects/dnsmasq/src/option.c#L562>)）/ AD 位保留 [forward.c:762-764](</home/vcup/projects/dnsmasq/src/forward.c#L762-L764>) | 关；未编译 DNSSEC 时 AD 被清 | S | **规范修正**：只复制上游 AD 而不校验；man 自述"caching the AD bit correctly in all cases is not technically possible"并建议 `cache-size=0` [dnsmasq.8:945-952](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L945-L952>)。Loimi 不得让 AD 位成为验证证据 |
| `dnssec-debug` | [表:376](</home/vcup/projects/dnsmasq/src/option.c#L376>) / 布尔 `OPT_DNSSEC_DEBUG`（[option.c:587](</home/vcup/projects/dnsmasq/src/option.c#L587>)）/ 上游设 CD 位 [forward.c:380-385](</home/vcup/projects/dnsmasq/src/forward.c#L380-L385>)；man 另称不把未验证答复改 SERVFAIL [dnsmasq.8:962-968](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L962-L968>)（**本轮未追到该分支，U**） | 关 | S（前半）/ U（后半） | 新增语义（诊断用；但"关闭失败改写"是安全相关，Loimi 若提供必须限定编译/构建档位而非运行期开关——待确认） |

### 1.H EDNS 改写族（7 项，隐私/信任边界，单列策略）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `add-mac` | [表:349](</home/vcup/projects/dnsmasq/src/option.c#L349>) / [`LOPT_ADD_MAC` 2852-2865](</home/vcup/projects/dnsmasq/src/option.c#L2852-L2865>)：无参=`OPT_ADD_MAC`，`base64`/`text` 分别置位，其它 `ret_err`；**调用前 `unhide_metas`** / `add_mac()` [edns0.c:306-332](</home/vcup/projects/dnsmasq/src/edns0.c#L306-L332>) 注入 EDNS 65001（[dns-protocol.h:81](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L81>)），同时 **`*cacheablep = 0`**；TCP 需预取 MAC `edns0_needs_mac()` [edns0.c:271-275](</home/vcup/projects/dnsmasq/src/edns0.c#L271-L275>)、[dnsmasq.c:2119-2125](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2119-L2125>) | 关 | S | **新增语义 + 隐私边界**：默认必须关；一旦开启，客户端 MAC 出现在发往上游的 OPT 里，且该查询不得进共享缓存（见 §3.6） |
| `strip-mac` | [表:350](</home/vcup/projects/dnsmasq/src/option.c#L350>) / 布尔 `OPT_STRIP_MAC`（[option.c:558](</home/vcup/projects/dnsmasq/src/option.c#L558>)）/ 与 `add-mac` 的两种组合：`add+strip`=替换，仅 `strip`=剥离 [edns0.c:277-303](</home/vcup/projects/dnsmasq/src/edns0.c#L277-L303>)、[edns0.c:313-330](</home/vcup/projects/dnsmasq/src/edns0.c#L313-L330>) | 关 | S | 新增语义（下游客户端自己塞的伪造 MAC 需要被剥离，这是**保护**方向，可与 `add-mac` 分开启用） |
| `add-subnet` | [表:351](</home/vcup/projects/dnsmasq/src/option.c#L351>) / [`LOPT_ADD_SBNET` 2216-2261](</home/vcup/projects/dnsmasq/src/option.c#L2216-L2261>)：`[v4addr/]len[, [v6addr/]len]`，无地址则用查询源地址 / `calc_subnet_opt()` [edns0.c:350-407](</home/vcup/projects/dnsmasq/src/edns0.c#L350-L407>) 注入 ECS 8；**给了固定地址才算 cacheable**，用源地址则不可缓存；回包不匹配整包丢弃 [forward.c:727-731](</home/vcup/projects/dnsmasq/src/forward.c#L727-L731>)、`check_source()` [edns0.c:445-](</home/vcup/projects/dnsmasq/src/edns0.c#L445>) | 关 | S | **新增语义 + 隐私边界**：ECS 把客户端子网暴露给上游，默认必须关；固定地址模式可缓存、源地址模式不可缓存——这个二分必须显式建模 |
| `strip-subnet` | [表:352](</home/vcup/projects/dnsmasq/src/option.c#L352>) / 布尔 `OPT_STRIP_ECS`（[option.c:560](</home/vcup/projects/dnsmasq/src/option.c#L560>)）/ [edns0.c:409-441](</home/vcup/projects/dnsmasq/src/edns0.c#L409-L441>)：不注入时若客户端自带 ECS 且内容不同则标不可缓存 | 关 | S | 新增语义（保护方向；注意参考在**未开** ECS 时也会把带 ECS 的答复标为不可缓存，这是保守正确选择） |
| `add-cpe-id` | [表:353](</home/vcup/projects/dnsmasq/src/option.c#L353>) / [`LOPT_CPE_ID` 2803-2806](</home/vcup/projects/dnsmasq/src/option.c#L2803-L2806>) 仅存字符串 / 注入 EDNS 65074 [edns0.c:563-565](</home/vcup/projects/dnsmasq/src/edns0.c#L563-L565>)；**未置不可缓存** | 无 | S | 显式兼容选项（固定标记；不改变可缓存性这点与 MAC/ECS 不同，须单独登记） |
| `umbrella` | [表:397](</home/vcup/projects/dnsmasq/src/option.c#L397>) / [`LOPT_UMBRELLA` 2808-2850](</home/vcup/projects/dnsmasq/src/option.c#L2808-L2850>)：`deviceid:<16hex>`（长度与十六进制双重校验）、`orgid:`、`assetid:`，其它 `ret_err` / `add_umbrella_opt()` [edns0.c:517-550](</home/vcup/projects/dnsmasq/src/edns0.c#L517-L550>) 注入 EDNS 20292 | 关 | S | **明确不支持**（理由已登记，非覆盖缺口）：EDNS 20292 是绑定单一商业解析服务商的私有编号，复刻它等于绑定某一家上游；Loimi 若需要"上游可见客户端标识"，交付形态应是**厂商中立的显式策略**（编号与语义待设计，不在本轮裁定内） |
| `edns-packet-max` | [表:276](</home/vcup/projects/dnsmasq/src/option.c#L276>) / [`'P'` 3494-3501](</home/vcup/projects/dnsmasq/src/option.c#L3494-L3501>)：`atoi_check` 后**强转 `unsigned short`，无范围校验** / 客户端宣告值夹取 [forward.c:1884-1887](</home/vcup/projects/dnsmasq/src/forward.c#L1884-L1887>)、上上游宣告 [forward.c:517](</home/vcup/projects/dnsmasq/src/forward.c#L517>)、缓冲区尺寸 [dnsmasq.c:130-132](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L130-L132>) | `EDNS_PKTSZ`=1232（[config.h:23](</home/vcup/projects/dnsmasq/src/config.h#L23>)、[option.c:5980](</home/vcup/projects/dnsmasq/src/option.c#L5980>)） | S | 照搬语义（1232 是 DNS flag day 2020 建议值，属规范实现而非任意默认）；**但 `>65535` 静默回绕须改为显式失败** |

### 1.I 内核联动（旁路写入，5 项）

| 选项 | 源码入口（表 / 解析 / 运行期） | 默认 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- |
| `ipset` | [表:369](</home/vcup/projects/dnsmasq/src/option.c#L369>) / [`LOPT_IPSET`/`LOPT_NFTSET` 3199-3282](</home/vcup/projects/dnsmasq/src/option.c#L3199-L3282>)：`/<domain>/…/<set>,…`，`#` 匹配全部；未编译时 `ret_err` [3199-3212](</home/vcup/projects/dnsmasq/src/option.c#L3199-L3212>) / 命中集合 [forward.c:710-718](</home/vcup/projects/dnsmasq/src/forward.c#L710-L718>)、写入 [rfc1035.c:1010-1018](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1010-L1018>) 经 `add_to_ipset()` [ipset.c:192-215](</home/vcup/projects/dnsmasq/src/ipset.c#L192-L215>)，TCP 子进程经管道回父进程 | 无；`HAVE_IPSET` 默认开（[config.h:190](</home/vcup/projects/dnsmasq/src/config.h#L190>)） | S | **明确不支持（作为 DNS 选项）**，理由已登记且不构成覆盖缺口：这是"DNS 答案→内核集合"的旁路写入，属网络侧事实投影；Loimi 的对应物是**答案贡献→网络投影**（[DNS 设计 §5](</home/vcup/projects/loimi/docs/models/dns/design.md#L247>)），能力由网络模型承担，不是 DNS 自己去改内核集合 |
| `nftset` | [表:370](</home/vcup/projects/dnsmasq/src/option.c#L370>) / 同上解析 / [rfc1035.c:1019-1027](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1019-L1027>)、[nftset.c:31-100](</home/vcup/projects/dnsmasq/src/nftset.c#L31-L100>)；创建失败 `die` [nftset.c:35-37](</home/vcup/projects/dnsmasq/src/nftset.c#L35-L37>) | **未编译**（[config.h:207](</home/vcup/projects/dnsmasq/src/config.h#L207>)） | S | 明确不支持（作为 DNS 选项）（同 `ipset`；且编译默认关，不能宣称可用） |
| `conntrack` | [表:356](</home/vcup/projects/dnsmasq/src/option.c#L356>) / 布尔 `OPT_CONNTRACK`（[option.c:565](</home/vcup/projects/dnsmasq/src/option.c#L565>)）/ 与 `query-port` 互斥 `die` [dnsmasq.c:220-227](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L220-L227>)；读入 mark 并写到上游 socket [forward.c:112-118](</home/vcup/projects/dnsmasq/src/forward.c#L112-L118>)、[forward.c:532-534](</home/vcup/projects/dnsmasq/src/forward.c#L532-L534>)、[forward.c:1073-1074](</home/vcup/projects/dnsmasq/src/forward.c#L1073-L1074>) | **未编译**（[config.h:205](</home/vcup/projects/dnsmasq/src/config.h#L205>)，Linux 专用） | S | 明确不支持（作为 DNS 选项）（需要 `CAP_NET_ADMIN`；Loimi 的网络侧归网络模型） |
| `connmark-allowlist-enable` | [表:371](</home/vcup/projects/dnsmasq/src/option.c#L371>) / [`LOPT_CMARK_ALST_EN` 3284-3300](</home/vcup/projects/dnsmasq/src/option.c#L3284-L3300>)，可选掩码 / 准入判定 [forward.c:1900-1918](</home/vcup/projects/dnsmasq/src/forward.c#L1900-L1918>)、拒绝应答 | 关 | S | **覆盖缺口/待归属，非豁免**：按 conntrack mark+mask 决定是否服务 DNS 是来源准入行为；须由网络与 DNS/装配共同确定 owner、动态更新及拒绝语义，未闭合前不得丢弃 |
| `connmark-allowlist` | [表:372](</home/vcup/projects/dnsmasq/src/option.c#L372>) / [`LOPT_CMARK_ALST` 3302-3411](</home/vcup/projects/dnsmasq/src/option.c#L3302-L3411>) / `is_query_allowed_for_mark()`、ubus 动态更新 [ubus.c:57-63](</home/vcup/projects/dnsmasq/src/ubus.c#L57-L63>) | 无 | S | **覆盖缺口/待归属，非豁免**：匹配/掩码、动态更新及拒绝语义随 `connmark-allowlist-enable` 一并闭合；只有完整迁移或用户确认后才能移出覆盖目标 |

## 2. 全局 / 平台选项总表（22 项）

**本族的核心判据：区分"进程模型细节"（Loimi 不需照搬）与"可观察语义"（必须保留）。**

| 选项 | 源码入口 | 默认 | 归类 | 证据 | 取用判据 |
| --- | --- | --- | --- | --- | --- |
| `conf-file` | [表:250](</home/vcup/projects/dnsmasq/src/option.c#L250>) / [`'C'` 6064-6082](</home/vcup/projects/dnsmasq/src/option.c#L6064-L6082>)+[2057-2066](</home/vcup/projects/dnsmasq/src/option.c#L2057-L2066>)：命令行多处出现时首个当主配置、其余立即读取；未给时读 `CONFFILE`（[config.h:225-227](</home/vcup/projects/dnsmasq/src/config.h#L225-L227>)） / `one_file()` [option.c:5624-5708](</home/vcup/projects/dnsmasq/src/option.c#L5624-L5708>)：`ENOENT` 对默认配置**静默放过**（[option.c:5676-5678](</home/vcup/projects/dnsmasq/src/option.c#L5676-L5678>)），重复文件按 dev/ino 去重 | 读 `/etc/dnsmasq.conf`（可缺） | 可观察语义 | S | 照搬语义（"配置文件可缺省"+"重复引用幂等"是可观察语义） |
| `conf-dir` | [表:290](</home/vcup/projects/dnsmasq/src/option.c#L290>) / [`'7'` 2079-2214](</home/vcup/projects/dnsmasq/src/option.c#L2079-L2214>)：`*ext` 白名单、无 `*` 后缀为黑名单；跳过 `~`/`#..#`/`.` 开头；只收常规文件；**按路径字符串排序**；打不开目录直接 `die` | 无 | 可观察语义 | S | 照搬语义（排序=确定性装配，是必须保留的可观察语义） |
| `conf-script` | [表:251](</home/vcup/projects/dnsmasq/src/option.c#L251>) / [`LOPT_CONF_SCRIPT` 2068-2076](</home/vcup/projects/dnsmasq/src/option.c#L2068-L2076>) → `one_file(file, LOPT_CONF_SCRIPT)` → `popen` [option.c:5676-5680](</home/vcup/projects/dnsmasq/src/option.c#L5676-L5680>)，退出码非 0 → `die(err+10)` [option.c:5699-5706](</home/vcup/projects/dnsmasq/src/option.c#L5699-L5706>) | 无 | 进程模型细节 + 一处可观察语义 | S | **有意差异**：`popen` 执行外部程序不是 Loimi 的实现方式（须 Rust owner 与明确信任边界）；但"生成式配置 + 非零退出即致命"是可观察语义，须由 Loimi 自己的校验/生成合同承担 |
| `user` | [表:217](</home/vcup/projects/dnsmasq/src/option.c#L217>) / [`'u'` 2867-2869](</home/vcup/projects/dnsmasq/src/option.c#L2867-L2869>) 仅存串 / 启动时 `getpwnam` 失败即报错 [dnsmasq.c:492-493](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L492-L493>)，`setuid` 失败致命 [dnsmasq.c:791-796](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L791-L796>)，能力集重算 [dnsmasq.c:745-812](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L745-L812>) | `CHUSER`=`nobody`（[config.h:53](</home/vcup/projects/dnsmasq/src/config.h#L53>)、[option.c:5976](</home/vcup/projects/dnsmasq/src/option.c#L5976>)） | 进程模型细节 | S | 有意差异（Loimi 的权限模型由自身定义；保留"降权失败即失败"而不是静默继续） |
| `group` | [表:218](</home/vcup/projects/dnsmasq/src/option.c#L218>) / [`'g'` 2871-2875](</home/vcup/projects/dnsmasq/src/option.c#L2871-L2875>) / `setgroups(0,·)`+`setgid` [dnsmasq.c:745-751](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L745-L751>)；未配置时回退 `CHGRP`=`dip` [dnsmasq.c:503-508](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L503-L508>)、[config.h:54](</home/vcup/projects/dnsmasq/src/config.h#L54>) | 无（回退 `dip`） | 进程模型细节 | S | 有意差异（同上；注意"默认附组 dip"是发行版适配，不是语义） |
| `pid-file` | [表:244](</home/vcup/projects/dnsmasq/src/option.c#L244>) / [`'x'` 2300-2302](</home/vcup/projects/dnsmasq/src/option.c#L2300-L2302>) / 写入与 `O_EXCL` 防重 [dnsmasq.c:651-710](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L651-L710>)，退出删除 [dnsmasq.c:1755-1756](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1755-L1756>) | `RUNFILE`（[config.h:239-244](</home/vcup/projects/dnsmasq/src/config.h#L239-L244>)、[option.c:5977](</home/vcup/projects/dnsmasq/src/option.c#L5977>)） | 进程模型细节 | S | 明确不支持作为 Loimi 配置面（进程模型细节，不入 Loimi 合同）：Loimi 的实例身份由管理模型承担（[管理设计 §3](</home/vcup/projects/loimi/docs/models/management/design.md#L100>) 的 `installation_id/operation_owner`），不引入 pid 文件语义 |
| `no-daemon` | [表:215](</home/vcup/projects/dnsmasq/src/option.c#L215>) / 布尔 `OPT_DEBUG`（[option.c:428](</home/vcup/projects/dnsmasq/src/option.c#L428>)）/ 联动多处：不 chdir/fork [dnsmasq.c:602-616](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L602-L616>)、**不降权** [dnsmasq.c:739](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L739>)、日志到 stderr [log.c:62](</home/vcup/projects/dnsmasq/src/log.c#L62>)、`prctl(PR_SET_DUMPABLE)` [dnsmasq.c:816-818](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L816-L818>)、TCP 不 fork [dnsmasq.c:2135](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2135>)、helper 行为变化 [helper.c:109-155](</home/vcup/projects/dnsmasq/src/helper.c#L109-L155>) | 关 | 进程模型细节 | S | 有意差异（一个"调试"开关同时改变 6 类可观察行为，是不可接受的耦合；Loimi 须把这些维度拆开——见 §5 候选 8） |
| `keep-in-foreground` | [表:277](</home/vcup/projects/dnsmasq/src/option.c#L277>) / 布尔 `OPT_NO_FORK`（[option.c:456](</home/vcup/projects/dnsmasq/src/option.c#L456>)）/ 仅抑制 fork [dnsmasq.c:610](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L610>)，保留 chdir/降权/pidfile | 关 | 进程模型细节 | S | 有意差异（同上；其"只影响后台化、不影响其它维度"的分界才是正确方向） |
| `log-queries` | [表:216](</home/vcup/projects/dnsmasq/src/option.c#L216>) / [`'q'` 3459-3475](</home/vcup/projects/dnsmasq/src/option.c#L3459-L3475>)：`extra`/`proto`/`auth`/`only_failed` 四个修饰值，互不排斥 / `OPT_LOG`、`OPT_EXTRALOG`、`OPT_LOG_PROTO`、`OPT_AUTH_LOG`、`OPT_LOG_ONLY_FAILED` 消费于 [cache.c:2320-2340](</home/vcup/projects/dnsmasq/src/cache.c#L2320-L2340>)、[cache.c:2479-2490](</home/vcup/projects/dnsmasq/src/cache.c#L2479-L2490>)、[forward.c:1473](</home/vcup/projects/dnsmasq/src/forward.c#L1473>) | 关 | 可观察语义 | S | 照搬语义（**逐查询可关联的日志**是必须保留的诊断能力；`extra` 的"序列号+请求者 IP"正是关联键） |
| `log-facility` | [表:291](</home/vcup/projects/dnsmasq/src/option.c#L291>) / [`'8'` 2279-2298](</home/vcup/projects/dnsmasq/src/option.c#L2279-L2298>)：含 `/` 或 `-` 当文件名，否则查 facility 表，未命中 `ret_err` / [log.c:59-90](</home/vcup/projects/dnsmasq/src/log.c#L59-L90>)，文件模式强制 `max_logs=0` | `-1`（=LOG_DAEMON），debug 时 LOG_LOCAL0 [log.c:64-68](</home/vcup/projects/dnsmasq/src/log.c#L64-L68>) | 可观察语义 | S | 照搬语义（"日志去哪"是可观察的运维语义；syslog facility 具体名属平台细节） |
| `log-async` | [表:314](</home/vcup/projects/dnsmasq/src/option.c#L314>) / [`LOPT_MAX_LOGS` 3477-3483](</home/vcup/projects/dnsmasq/src/option.c#L3477-L3483>)：无参=5，`>100` **静默钳到 100** / 队列 [log.c:83-110](</home/vcup/projects/dnsmasq/src/log.c#L83-L110>) | 0=同步 | 进程模型细节 | S | 有意差异（异步日志队列是性能实现；但"日志可丢"这一后果必须由 Loimi 的诊断模型显式声明） |
| `log-debug` | [表:396](</home/vcup/projects/dnsmasq/src/option.c#L396>) / 布尔 `OPT_LOG_DEBUG`（[option.c:596](</home/vcup/projects/dnsmasq/src/option.c#L596>)）/ **过滤** `MS_DEBUG` 级日志 [log.c:308-312](</home/vcup/projects/dnsmasq/src/log.c#L308-L312>) | 关 | 可观察语义 | S | 照搬语义（调试级日志默认静默是必要的噪音控制） |
| `log-malloc` | [表:405](</home/vcup/projects/dnsmasq/src/option.c#L405>) / 布尔 `OPT_LOG_MALLOC`（[option.c:614](</home/vcup/projects/dnsmasq/src/option.c#L614>)）/ 赋值 [dnsmasq.c:868](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L868>)，消费 [util.c:938-1015](</home/vcup/projects/dnsmasq/src/util.c#L938-L1015>) | 关 | 进程模型细节 | S | 明确不支持（进程模型细节，不入 Loimi 合同）：C 分配器追踪对 Rust 无对应物；Loimi 的诊断模型有自己的内存/分配观测入口 |
| `dumpfile` | [表:392](</home/vcup/projects/dnsmasq/src/option.c#L392>) / [`LOPT_DUMPFILE` 2374-2376](</home/vcup/projects/dnsmasq/src/option.c#L2374-L2376>) / `dump_init()` [dump.c:56-90](</home/vcup/projects/dnsmasq/src/dump.c#L56-L90>)：可选 FIFO/常规文件、magic `0xa1b2c3d4` pcap 头、坏头 `die`；未编译 `HAVE_DUMPFILE` 时 `die` [dnsmasq.c:440-447](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L440-L447>) | 无 | 可观察语义 | S | 照搬语义（**pcap 转储是唯一能离线复现 DNS 故障的能力**，属诊断模型的必须能力） |
| `dumpmask` | [表:393](</home/vcup/projects/dnsmasq/src/option.c#L393>) / [`LOPT_DUMPMASK` 2378-2380](</home/vcup/projects/dnsmasq/src/option.c#L2378-L2380>) `strtol(...,0)`**无校验** / 位定义 [dnsmasq.h:751-762](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L751-L762>)（`DUMP_QUERY`0x1、`REPLY`0x2、`UP_QUERY`0x4、`UP_REPLY`0x8、`SEC_QUERY`0x10、`SEC_REPLY`0x20、`BOGUS`0x40、`SEC_BOGUS`0x80、`DHCP`0x1000…）；掩码过滤 [dump.c:100](</home/vcup/projects/dnsmasq/src/dump.c#L100>)、[dump.c:127](</home/vcup/projects/dnsmasq/src/dump.c#L127>)；默认 `0xffffffff` [option.c:5990](</home/vcup/projects/dnsmasq/src/option.c#L5990>) | 全开 | 可观察语义 | S | 照搬语义（"抓哪些包"必须可分；但十六进制裸掩码不是好界面，Loimi 应用具名类别） |
| `enable-dbus` | [表:284](</home/vcup/projects/dnsmasq/src/option.c#L284>) / [`'1'` 2263-2269](</home/vcup/projects/dnsmasq/src/option.c#L2263-L2269>)，默认名 `DNSMASQ_SERVICE`（[config.h:60](</home/vcup/projects/dnsmasq/src/config.h#L60>)）/ `dbus_init()` 失败 `die` [dnsmasq.c:449-457](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L449-L457>)；运行期断线重连失败只 `reset_option_bool` 并停试 [dnsmasq.c:1277-1297](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1277-L1297>)；方法集含 `SetServers`/`SetServersEx`/`SetDomainServers`/`SetFilterWin2KOption`/`SetLocaliseQueriesOption`/`SetBogusPrivOption` 等 [dbus.c:826-900](</home/vcup/projects/dnsmasq/src/dbus.c#L826-L900>) | **未编译**（[config.h:202](</home/vcup/projects/dnsmasq/src/config.h#L202>)） | 进程模型细节 | S | 明确不支持（进程模型细节，不入 Loimi 合同）：Loimi 的管理面是自有 API（[管理设计 §3](</home/vcup/projects/loimi/docs/models/management/design.md#L100>)）；但注意参考的 DBus **能在不改配置文件的情况下改上游服务器与若干策略位**（含 `localise-queries`、`bogus-priv`）——这个"运行期可变更面"是 Loimi `DnsChange` 必须覆盖的语义，只是不通过 DBus |
| `enable-ubus` | [表:285](</home/vcup/projects/dnsmasq/src/option.c#L285>) / [`LOPT_UBUS` 2271-2277](</home/vcup/projects/dnsmasq/src/option.c#L2271-L2277>)，默认名 `DNSMASQ_UBUS_NAME`（[config.h:61](</home/vcup/projects/dnsmasq/src/config.h#L61>)）/ 方法集 `metrics`、`set_connmark_allowlist` 等 [ubus.c:57-71](</home/vcup/projects/dnsmasq/src/ubus.c#L57-L71>)；未编译 `die` [dnsmasq.c:254-257](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L254-L257>) | **未编译** | 进程模型细节 | S | 明确不支持（进程模型细节，不入 Loimi 合同）（同上；OpenWrt 平台适配） |
| `no-ident` | [表:402](</home/vcup/projects/dnsmasq/src/option.c#L402>) / 布尔 `OPT_NO_IDENT`（[option.c:611](</home/vcup/projects/dnsmasq/src/option.c#L611>)）/ **抑制注册** CHAOS TXT 记录 [option.c:6096-6115](</home/vcup/projects/dnsmasq/src/option.c#L6096-L6115>)：`version.bind`/`authors.bind`/`copyright.bind`/`cachesize.bind`/`insertions.bind`/`evictions.bind`/`misses.bind`/`hits.bind`/`auth.bind`/`servers.bind` | 关（**默认对外暴露版本与作者**） | 可观察语义 | S | **规范修正 + 安全**：默认向任意查询者暴露软件版本与内部计数器，是可观察的信息泄露面。Loimi 默认应关闭，开启须显式（`NO_ID` 编译期宏可整段移除，[option.c:6097-6115](</home/vcup/projects/dnsmasq/src/option.c#L6097-L6115>)、[config.h:149-150](</home/vcup/projects/dnsmasq/src/config.h#L149-L150>)） |
| `alias` | [表:272](</home/vcup/projects/dnsmasq/src/option.c#L272>) / [`'V'` 4869-4902](</home/vcup/projects/dnsmasq/src/option.c#L4869-L4902>)：`from,to[,mask]` 或 `from-to,to,mask`；非法范围 `ret_err` / `do_doctor()` [rfc1035.c:447-514](</home/vcup/projects/dnsmasq/src/rfc1035.c#L447-L514>) 改写 A 记录、**清 AA 位**、DNSSEC 时清该 RR 的 `rr_status`；调用 [forward.c:806-807](</home/vcup/projects/dnsmasq/src/forward.c#L806-L807>) | 无 | 显式兼容选项 | S | 显式兼容选项（这是**在应答里改地址**的机制，与视图规则不同层；若 Loimi 需要"地址重写"须作为视图内显式动作并登记"改写即失去权威性与验证状态"的代价） |
| `test` | [表:344](</home/vcup/projects/dnsmasq/src/option.c#L344>) / [`LOPT_TEST` 6038-6039](</home/vcup/projects/dnsmasq/src/option.c#L6038-L6039>) 置 `testmode` / 解析全部完成后打印 `syntax check OK` 并 `exit(0)` [option.c:6318-6322](</home/vcup/projects/dnsmasq/src/option.c#L6318-L6322>) | 关 | 可观察语义 | S | 照搬语义（**语法检查与运行分离**是必须保留的可观察语义，且退出码分类可沿用 [dnsmasq.h:211-217](</home/vcup/projects/dnsmasq/src/dnsmasq.h#L211-L217>)）；注意它只到语法层，不验证可达性 |
| `version` / `help` | [表:211](</home/vcup/projects/dnsmasq/src/option.c#L211>)、[表:214](</home/vcup/projects/dnsmasq/src/option.c#L214>) / [`'v'`/`'w'` 6040-6063](</home/vcup/projects/dnsmasq/src/option.c#L6040-L6063>)：`--help dhcp`/`dhcp6` 打印选项编号表 | — | 可观察语义 | S | 照搬语义（**"实际编译进来的能力"必须可查询**——这是 Loimi 能力发现（capability discovery）的最小对应物，见 §5 候选 9） |

## 3. 语义说明

### 3.1 来源与视图：真实的范围（纠正 F25 的关键）

**结论先行。** 对**查询应答**路径，dnsmasq 没有任何按客户端 tag 选择答案或上游的能力；对 **RA 通告**路径，DNS 相关参数（RDNSS/DNSSL）确实按 tag 选择。后者是 F25 漏掉的第五类。

**阴性检索（S，本轮复核）。** `match_netid`/`option_filter`/`run_tag_if` 的**全部**调用点集中在 DHCP/RA 面：

| 文件 | 调用点 |
| --- | --- |
| `dhcp-common.c` | 定义处 [82-230](</home/vcup/projects/dnsmasq/src/dhcp-common.c#L82-L230>)；内部互相调用 112/121/152/161/174/180/185 |
| `dhcp.c` | [710](</home/vcup/projects/dnsmasq/src/dhcp.c#L710>)、[734](</home/vcup/projects/dnsmasq/src/dhcp.c#L734>)、[741](</home/vcup/projects/dnsmasq/src/dhcp.c#L741>)、[851](</home/vcup/projects/dnsmasq/src/dhcp.c#L851>) |
| `dhcp6.c` | [521](</home/vcup/projects/dnsmasq/src/dhcp6.c#L521>)、[594](</home/vcup/projects/dnsmasq/src/dhcp6.c#L594>)、[611](</home/vcup/projects/dnsmasq/src/dhcp6.c#L611>) |
| `rfc2131.c` | 547、557、612-664、824-852、915-981、1139-1162、1358、1591、1689-1699、1779、2378、2401、2473、2571-2576、2636、2662、2999、3041-3047（26 处） |
| `rfc3315.c` | 547-619、723、1310-1463、1576、1695、1879 |
| `radv.c` | **[455](</home/vcup/projects/dnsmasq/src/radv.c#L455>)**（唯一一处与 DNS 参数相关的调用） |
| `forward.c` / `rfc1035.c` / `cache.c` / `domain-match.c` / `auth.c` / `edns0.c` / `rrfilter.c` | **0 处** |

**DNS 应答侧真实存在的来源相关性——四类（沿用 F25，逐条补证据）：**

| # | 机制 | 作用点 | 精确语义 | 证据 |
| --- | --- | --- | --- | --- |
| a | **监听地址/接口 → 分监听器** | `create_listeners()` 每个接口地址各建 UDP+TCP 一对 socket；`iface_check()` 决定"是否服务这个接口"以及是否 `dns_auth` | 来源相关性只体现为**哪个监听器收到**，进而决定走权威还是转发；同一监听器内不做任何来源区分 | [network.c:1087-1102](</home/vcup/projects/dnsmasq/src/network.c#L1087-L1102>)、[network.c:112-176](</home/vcup/projects/dnsmasq/src/network.c#L112-L176>) |
| b | **`local-service` 源网段/本机限制** | UDP [forward.c:1671-1705](</home/vcup/projects/dnsmasq/src/forward.c#L1671-L1705>)，TCP [forward.c:2399-2429](</home/vcup/projects/dnsmasq/src/forward.c#L2399-L2429>) | 不匹配 → **静默 return（丢弃，无任何响应）**，且 UDP 侧只告警一次。`=host` 走的是"只监听 lo + NOWILD"而不是准入检查：`OPT_LOCALHOST_SERVICE` 在 `forward.c` 中**从未被读取** | [option.c:6310-6315](</home/vcup/projects/dnsmasq/src/option.c#L6310-L6315>)；全树 `OPT_LOCALHOST_SERVICE` 仅 4 处（定义/置位/复位/日志），无准入判定 |
| c | **`localise-queries` 子网裁剪** | 目的地址→接口掩码 [forward.c:1783-1807](</home/vcup/projects/dnsmasq/src/forward.c#L1783-L1807>)；裁剪 [rfc1035.c:1953-1978](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1953-L1978>)、[rfc1035.c:2002-2078](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2002-L2078>) | **只对 IPv4、只对本地数据**（hosts/DHCP/interface-name/dynamic-host），且只裁 A 记录；副作用：开启后**抑制 auth-zone 直达** [forward.c:1843](</home/vcup/projects/dnsmasq/src/forward.c#L1843>) | man 自述限制 [dnsmasq.8:335-344](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L335-L344>) |
| d | **ECS/MAC 注入改变上游可见元数据** | [edns0.c:555-574](</home/vcup/projects/dnsmasq/src/edns0.c#L555-L574>) 汇总注入 | 改的是**上游看到什么**，不改本地答案；副作用是把查询标为不可缓存（§3.6） | §1.H |
| e | **（新增）conntrack mark 准入** | [forward.c:1900-1918](</home/vcup/projects/dnsmasq/src/forward.c#L1900-L1918>) | `connmark-allowlist` 按入向 conntrack mark 决定是否服务；这是**唯一一种能在 DNS 侧按外部态改变服务与否的机制**，但需 `HAVE_CONNTRACK`（默认未编译） | §1.I |

**第五类（新增）：RA 通告面的 tag 选择。**

```text
send_ra_alias():  iface_id.net = iface_name; parm.tags = &iface_id;      -- radv.c:299-300
                  ... 每个 dhcp-range 的 netid 压入 parm.tags                -- radv.c:675-678
option_filter(parm.tags, NULL, daemon->dhcp_opts6, 0);                     -- radv.c:455
if (!(opt_cfg->flags & DHOPT_TAGOK)) continue;                             -- radv.c:461
if (opt_cfg->opt == OPTION6_DNS_SERVER) -> emit RDNSS                     -- radv.c:465-509
if (opt_cfg->opt == OPTION6_DOMAIN_SEARCH) -> emit DNSSL                   -- radv.c:511-524
```

含义：**DHCPv6 的 `dns-server`/`domain-search` 选项一旦带 tag，RA 通告的 RDNSS/DNSSL 内容就随 tag（接口名 + range tag）变化。** 这不是 DNS 应答，但它是"客户端从 dnsmasq 得到的 DNS 配置"的一部分，属于 DNS 服务面。若 Loimi 拆开 DNS 与 RA 模型，必须显式声明这条"一份配置两个协议面"的一致性（沿用 [能力版图 §2.3](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L100>) 的提醒，但把证据从 man 级提升到源码级）。

另外 `daemon->port == NAMESERVER_PORT && !done_dns` 时 RA 会**默认通告自己**为 RDNSS（[radv.c:527-535](</home/vcup/projects/dnsmasq/src/radv.c#L527-L535>)）——这是一条"未配置即隐含承诺"的行为，Loimi 须显式化。

**能支撑的结论句（本文负责给出证据）：**

> dnsmasq 的 DNS 应答不按 tag 变化；tag 条件属于 DHCP option 发放（以及 RA 的 RDNSS/DNSSL 选择）。DNS 侧的等价物是"监听器/源网段 → 视图"的装配映射，而不是答案级匹配。

这同时印证并收窄了 [需求第 28 行](</home/vcup/projects/loimi/docs/requirements.md#L28>) 中"按 tag/子网选择上游或应答内容"的措辞：**该措辞描述的是需求方期望的迁移目标，不是 dnsmasq 的现有机制**。实际要迁移的是：接口/监听器装配（a）、源网段准入（b）、目的地址相关的本地答案选择（c）；而 tag（DHCP 面）与 ECS/MAC（上游可见面）各自归各自模型。

### 3.2 配置热更新三档

**第一档：重启才生效（绝大多数选项）。** `read_opts()` 只在启动执行一次（[option.c:5946](</home/vcup/projects/dnsmasq/src/option.c#L5946>)），`SIGHUP` 只触发 `EVENT_RELOAD`（[dnsmasq.c:1401-1402](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1401-L1402>)），man 明文：

> **SIGHUP does NOT re-read the configuration file.**（[dnsmasq.8:2358-2375](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2358-L2375>)）

**第二档：SIGHUP 重读（白名单）。** `EVENT_RELOAD` 路径 [dnsmasq.c:1581-1604](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1581-L1604>)：

| 顺序 | 动作 | 证据 |
| --- | --- | --- |
| 0 | `daemon->soa_sn++`（先 bump 权威区 serial，因为内容可能变了） | [dnsmasq.c:1584](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1584>) |
| 1 | `clear_cache_and_reload()` → `cache_reload()`：清空并重建 `/etc/hosts`、`addn-hosts`、`hostsdir` 内容、`host-record`、`cname`、`txt`、`dns-rr`、`ptr`、`interface-name`/`dynamic-host` 的非终结项、DNSSEC `DS` | [dnsmasq.c:1845-1853](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1845-L1853>)、[cache.c:1538-1712](</home/vcup/projects/dnsmasq/src/cache.c#L1538-L1712>) |
| 2 | `reread_dhcp()`：`dhcp-hostsfile`、`dhcp-optsfile`（先 `clear_dynamic_conf/opt` 再重读），并重建 inotify 监视 | [dnsmasq.c:1856](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1856>)、[option.c:5906-5943](</home/vcup/projects/dnsmasq/src/option.c#L5906-L5943>) |
| 3 | `read-ethers` 时 `dhcp_read_ethers()`；`dhcp_update_configs`、`lease_update_from_configs`、`lease_update_file`、`lease_update_dns` | [dnsmasq.c:1857-1861](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1857-L1861>) |
| 4 | `--no-poll` 时 `reload_servers(resolv_files->name)` | [dnsmasq.c:1591-1594](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1591-L1594>) |
| 5 | **`--servers-file` 例外：`read_servers_file()`** | [dnsmasq.c:1597-1601](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1597-L1601>)、[option.c:5842-5857](</home/vcup/projects/dnsmasq/src/option.c#L5842-L5857>)、man [dnsmasq.8:2299-2304](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2299-L2304>) |
| 6 | `check_servers()` 重建 server array | [dnsmasq.c:1603-1604](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1603-L1604>)、[network.c:1564-1697](</home/vcup/projects/dnsmasq/src/network.c#L1564-L1697>) |

**注意两处易误读：**
- **SIGHUP 无条件清缓存**（[dnsmasq.c:1587](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1587>) 在 `EVENT_RELOAD`/`EVENT_INIT` 两者共用），与 `clear-on-reload` 无关；后者只在 resolv.conf 变更路径生效（[dnsmasq.c:1823-1826](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1823-L1826>)）。
- `cache_reload()` 会重置两个计数器 `METRIC_DNS_CACHE_INSERTED`/`METRIC_DNS_CACHE_LIVE_FREED`（[cache.c:1556-1557](</home/vcup/projects/dnsmasq/src/cache.c#L1556-L1557>)），即 **SIGHUP 会让缓存统计归零** —— 这不是"清缓存"的副作用而是独立事实，用统计做跨 reload 对账会得到错误结论。

**第三档：inotify 自动（不须任何信号）。**

| 目标 | 监视事件 | 触发后行为 | 证据 |
| --- | --- | --- | --- |
| `hostsdir` | `IN_CLOSE_WRITE｜IN_MOVED_TO｜IN_DELETE` | 删除 → `cache_remove_uid()`；否则 `read_hostsfile()` 重读该文件 | [inotify.c:222](</home/vcup/projects/dnsmasq/src/inotify.c#L222>)、[inotify.c:316-337](</home/vcup/projects/dnsmasq/src/inotify.c#L316-L337>) |
| `dhcp-hostsdir` / `dhcp-optsdir` | `IN_CLOSE_WRITE｜IN_MOVED_TO`；**显式排除 `IN_DELETE`** | `option_read_dynfile()` 重读增改；删除后旧条目保留至 SIGHUP/重启，不能按 `hostsdir` 推断删除语义 | [inotify.c:350-378](</home/vcup/projects/dnsmasq/src/inotify.c#L350-L378>)、[B-13](../acceptance.md#42-dhcppxeipxe-启动链proxydhcprelaytftp-与-dhcpv6ra) |
| `resolv-file`（未 `no-poll`） | `IN_CLOSE_WRITE｜IN_MOVED_TO`（对**解析后的真实文件**加监视） | inotify 只是**唤醒**，真正重读仍由 `poll_resolv(1,1,now)` 完成 | [inotify.c:130](</home/vcup/projects/dnsmasq/src/inotify.c#L130>)、[inotify.c:91-140](</home/vcup/projects/dnsmasq/src/inotify.c#L91-L140>)、[dnsmasq.c:1251-1256](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1251-L1256>) |
| 无 inotify 平台 | — | 退化为每秒 `stat` 一次 | [dnsmasq.c:1258-1266](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1258-L1266>) |

初始化条件（易漏）：只有 `port != 0 && !no-resolv` 或存在 `dynamic_dirs` 时才建 inotify fd，否则 `inotifyfd = -1`（[dnsmasq.c:859-865](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L859-L865>)）；`no-resolv` 时连 resolv 监视都不建（[inotify.c:103-104](</home/vcup/projects/dnsmasq/src/inotify.c#L103-L104>)）。

**对 Loimi 的合同含义（D）。** 三档对应三个不同的 `DnsChange` 生效语义，**不能合成一个 reload**：
- 第一档 → **参考差分/迁移报告**标 `reference_apply_mode = restart_required`；它描述 dnsmasq 的行为，不是 Loimi 对应能力的运行合同。Loimi 的 module/能力启停仍须在进程持续运行时完成，不能只返回 restart（见 [管理设计 §6 MG-12](</home/vcup/projects/loimi/docs/models/management/design.md#6-验收向量设计均未执行>)）。
- 第二档 → 显式 `Invalidate/Reload(sources=[...])`，并**声明订阅了哪些文件来源**；`servers-file` 的"仅允许 server/rev-server"限制（[option.c:5586](</home/vcup/projects/dnsmasq/src/option.c#L5586>)）说明它是一类**受限子配置**，不是普通配置文件；
- 第三档 → 外部文件变更事件，须带来源 revision，且**不能与配置 revision 混同**（沿用 [DNS 设计 §2.4 装配与迁移](</home/vcup/projects/loimi/docs/models/dns/design.md#L212>) 的要求）。

### 3.3 静默忽略 vs 显式失败

**先说结论：DNS 侧的配置错误基本是显式失败（`die`，退出码 1）；真正静默的是"值被钳制/截断"与"运行期来源不满足被丢弃"。** 这与 DHCP 侧的"服务端保留 option 静默跳过"（[rfc2131.c:2878-2894](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2878-L2894>)，沿用 [能力版图 §2.2](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L88>)）是两类不同的问题。

**解析器错误处理链路（S）。** `one_opt()` 用 `ret_err()` 宏写错误串并返回 0（[option.c:884](</home/vcup/projects/dnsmasq/src/option.c#L884>)）；`read_file()` 据上下文分流：

| 上下文 | 行为 | 证据 |
| --- | --- | --- |
| 主配置/命令行（`hard_opt == 0`） | `die()`，退出码 `EC_BADCONF`=1 | [option.c:5600-5603](</home/vcup/projects/dnsmasq/src/option.c#L5600-L5603>) |
| `servers-file`（`hard_opt == LOPT_REV_SERV`） | **只 `my_syslog(LOG_ERR)` 并继续**，坏行被跳过 | [option.c:5601-5602](</home/vcup/projects/dnsmasq/src/option.c#L5601-L5602>) |
| 未知选项名 | `"bad option"` | [option.c:5580](</home/vcup/projects/dnsmasq/src/option.c#L5580>) |
| 该带参未带参 / 不该带参却带参 | `"missing parameter"` / `"extraneous parameter"` | [option.c:5582-5584](</home/vcup/projects/dnsmasq/src/option.c#L5582-L5584>) |
| `servers-file` 里出现非 `server`/`rev-server` | `"illegal option"` | [option.c:5585-5586](</home/vcup/projects/dnsmasq/src/option.c#L5585-L5586>) |
| 未编译进该功能（如 `--nftset`、`--dnssec`、`--enable-ubus`） | `"unsupported option (check that dnsmasq was compiled with …)"` 或启动期 `die` | [option.c:5461-5462](</home/vcup/projects/dnsmasq/src/option.c#L5461-L5462>)、[dnsmasq.c:211](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L211>)、[dnsmasq.c:254-257](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L254-L257>) |

**DNS 侧静默忽略/静默变形的完整清单（S，本轮新增）：**

| # | 情形 | 参考行为 | 客户端/运维可见后果 | 证据 |
| --- | --- | --- | --- | --- |
| S1 | `--cache-size` 超大值（>5000000）；**负数不是静默路径**——`numeric_check()` 拒绝 `-` 号，负值在 `atoi_check` 阶段就 `ret_err` | 超大值静默钳到 5000000 | 配置意图被改写，无任何日志 | [option.c:3431-3434](</home/vcup/projects/dnsmasq/src/option.c#L3431-L3434>)、[option.c:753-755](</home/vcup/projects/dnsmasq/src/option.c#L753-L755>)（`numeric_check` 只接受 `0`–`9`）；冗余的 `size < 0` 分支 [option.c:3423-3424](</home/vcup/projects/dnsmasq/src/option.c#L3423-L3424>) |
| S2 | `--min-cache-ttl > 3600` | 静默钳到 3600（`TTL_FLOOR_LIMIT`） | 与配置意图不符 | [option.c:3532-3537](</home/vcup/projects/dnsmasq/src/option.c#L3532-L3537>) |
| S3 | `--log-async > 100` | 静默钳到 100 | 同上 | [option.c:3479-3482](</home/vcup/projects/dnsmasq/src/option.c#L3479-L3482>) |
| S4 | `--edns-packet-max > 65535`（负数由 `numeric_check` 拒绝） | `atoi_check` 通过后强转 `unsigned short`，**静默回绕** | 宣告的 UDP 尺寸变成意外值，影响分片与截断 | [option.c:3495-3500](</home/vcup/projects/dnsmasq/src/option.c#L3495-L3500>) |
| S5 | `--caa-record` 的 `flags > 255`（负数被拒绝） | `atoi_check` 通过 → 赋给 `unsigned char`，**静默截断** | 发出与配置不符的 CAA flags 字节 | [option.c:5135-5143](</home/vcup/projects/dnsmasq/src/option.c#L5135-L5143>) |
| S6 | `--dns-rr` 的 rdata 与该 RR 类型结构不匹配 | 只校验 `class` 是整数、hex 可解析；**原样发出** | 非法 RDATA 直达客户端，服务器侧不拦 | [option.c:5098-5116](</home/vcup/projects/dnsmasq/src/option.c#L5098-L5116>)、[rfc1035.c:1783-1794](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1783-L1794>) |
| S7 | `--dumpmask` 非法十六进制 | `strtol(...,0)` **无失败检查** | 掩码变 0，什么也不抓，无告警 | [option.c:2378-2380](</home/vcup/projects/dnsmasq/src/option.c#L2378-L2380>) |
| S8 | `--interface=<不存在的接口>` | 仅在**非** `bind-interfaces` 时告警一次 | 静默不监听该接口 | [dnsmasq.c:989-992](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L989-L992>) |
| S9 | 同时配 `--no-resolv` 与 `--resolv-file` | `resolv-file` 被丢弃，仅告警 | 配置项无声失效 | [dnsmasq.c:995-997](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L995-L997>) |
| S10 | 配置 `--local-service` 但同时有接口/地址/`auth-server` 配置 | `local-service` 被**静默 reset** | 安全策略无声消失 | [option.c:6304-6309](</home/vcup/projects/dnsmasq/src/option.c#L6304-L6309>) |
| S11 | 上游服务器解析后是本地接口地址 / 无法 bind | 忽略该 nameserver，仅 `LOG_WARNING` | 少一个上游，无结构化状态 | [network.c:1602-1611](</home/vcup/projects/dnsmasq/src/network.c#L1602-L1611>)、[network.c:1613-1623](</home/vcup/projects/dnsmasq/src/network.c#L1613-L1623>) |
| S12 | hosts/addn-hosts 文件不存在或含坏地址 | `LOG_ERR` + 继续 | 名缺失但服务正常，运维难判 | [cache.c:1436-1440](</home/vcup/projects/dnsmasq/src/cache.c#L1436-L1440>)、[cache.c:1457-1463](</home/vcup/projects/dnsmasq/src/cache.c#L1457-L1463>) |
| S13 | `--no-ident` 未设（默认） | **默认**在 CHAOS TXT 暴露版本/作者/计数器 | 信息泄露面默认开启 | [option.c:6096-6115](</home/vcup/projects/dnsmasq/src/option.c#L6096-L6115>) |
| S14 | `--local-service` 来源不匹配（运行期） | **丢弃，不回应**（UDP 侧一次性告警） | 客户端只看到超时 | [forward.c:1690-1705](</home/vcup/projects/dnsmasq/src/forward.c#L1690-L1705>) |
| S15 | `--auth-peer` 不匹配的 AXFR | 记日志并 `return 0`，随后控制流可落回普通转发；W：TCP 把 AXFR 泄漏给上游，UDP 臂无回复 | 不是本地拒绝：TCP 客户端可收到上游回答且上游被查询；Loimi 必须 REFUSED 且上游计数为 0 | [auth.c:455-466](</home/vcup/projects/dnsmasq/src/auth.c#L455-L466>)、[B-24](../acceptance.md#42-dhcppxeipxe-启动链proxydhcprelaytftp-与-dhcpv6ra) |
| S16 | `--ignore-address` 命中 | 丢弃该回包并继续等 | 客户端只看到时延 | [forward.c:1226-1229](</home/vcup/projects/dnsmasq/src/forward.c#L1226-L1229>) |

**"语法通过但字节不合规"在 DNS 侧的对应物。** DHCP 侧的典型例子是 `option6:61` 奇数长度被原样发出（[能力版图 §3.4](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md#L291>) 的 W 证据，本轮未复跑）。DNS 侧的结构性等价物是 **S4/S5/S6**：配置语法层通过，但落到 wire 上的字节与配置者意图或类型约束不符。差别在于 DNS 侧没有"逐字段长度校验"这一层，因为 `dns-rr`/`caa-record` 把校验责任完全交给配置者。**这是 Loimi 必须显式决定的三选一**：(i) 按类型模板校验并拒绝；(ii) 接受但在配置报告中标记"未校验的原始 RDATA"；(iii) 明确不支持任意 RDATA 注入。本文建议 (i)+(iii) 组合，(ii) 仅作诊断期逃生口——需用户在 §6 U-5 确认。

### 3.4 缓存与负缓存

**默认值与三道钳制（S）。**

| 量 | 选项 | 默认 | 生效点 | 证据 |
| --- | --- | --- | --- | --- |
| 容量 | `cache-size` | 150（`CACHESIZ`） | 启动一次性 `malloc` + LRU 淘汰；`0`=关闭 | [config.h:39](</home/vcup/projects/dnsmasq/src/config.h#L39>)、[cache.c:175-196](</home/vcup/projects/dnsmasq/src/cache.c#L175-L196>) |
| 入缓存上限 | `max-cache-ttl` | 0=不限 | **仅** `cache_insert()` | [cache.c:680-681](</home/vcup/projects/dnsmasq/src/cache.c#L680-L681>) |
| 入缓存下限 | `min-cache-ttl` | 0；硬顶 3600 | **仅** `cache_insert()`，DNSSEC 键走 `DNSSEC_MIN_TTL`=60 | [cache.c:664-684](</home/vcup/projects/dnsmasq/src/cache.c#L664-L684>) |
| 出回复上限 | `max-ttl` | 0=不限 | 入缓存时也钳一次 + `crec_ttl()` 出回复时再钳 | [rfc1035.c:752-753](</home/vcup/projects/dnsmasq/src/rfc1035.c#L752-L753>)、[rfc1035.c:1601-1606](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1601-L1606>) |
| 负缓存寿命 | `neg-ttl` | 0=无 SOA 不缓存 | 仅用于**没有** SOA 的场合 | [rfc1035.c:1094-1108](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1094-L1108>) |
| 负缓存开关 | `no-negcache` | 关 | 完全不插入负条目 | [rfc1035.c:1080](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1080>) |
| 陈旧 | `use-stale-cache` | 关；窗口 86400 | `is_expired()` 放行过期条目（DS/DNSKEY 除外），回复 TTL=0 | [cache.c:464-486](</home/vcup/projects/dnsmasq/src/cache.c#L464-L486>)、[rfc1035.c:1597-1599](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1597-L1599>) |
| 本地 TTL | `local-ttl` | 0 | hosts/配置/DHCP 名；`dhcp-ttl` 单独覆盖 DHCP 派生 | [rfc1035.c:1576-1591](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1576-L1591>) |
| 可缓存类型 | 硬编码 + `cache-rr` | A/AAAA/CNAME/SRV/PTR + 配置 | 其它类型需 `cache-rr`；`T_ANY` 特例 | [rfc1035.c:788-805](</home/vcup/projects/dnsmasq/src/rfc1035.c#L788-L805>) |
| `TTL=0` | — | 默认**不插入**；开 stale 后插入但立即过期 | `cache_max_expiry == 0 && ttl == 0` → 拒绝插入 | [cache.c:703-709](</home/vcup/projects/dnsmasq/src/cache.c#L703-L709>) |

**负缓存 TTL 的来源（S，逐行）。** `find_soa()` 扫 authority 段找 SOA，要求 `qclass==C_IN && qtype==T_SOA` 且 SOA 名是被查名的后缀（[rfc1035.c:519-556](</home/vcup/projects/dnsmasq/src/rfc1035.c#L519-L556>)），然后：

```c
GETLONG(minttl, p);           /* SOA MINIMUM 字段 */
if (ttl < minttl) minttl = ttl;   /* 取 min(SOA TTL, MINIMUM) —— RFC 2308 §3 */
```
[rfc1035.c:629-631](</home/vcup/projects/dnsmasq/src/rfc1035.c#L629-L631>)

SOA 自身作为 RR 入缓存（[rfc1035.c:596-620](</home/vcup/projects/dnsmasq/src/rfc1035.c#L596-L620>)），命中负缓存时按已耗时间递减后放回 authority（[rfc1035.c:2312-2336](</home/vcup/projects/dnsmasq/src/rfc1035.c#L2312-L2336>)）。NXDOMAIN 可按任意 qtype 复用（插入时清掉 `F_IPV4|F_IPV6|F_RR`，[rfc1035.c:1070-1076](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1070-L1076>)），NODATA 绑定 qtype。`SERVFAIL`/`REFUSED` 不入负缓存——非 NOERROR/NXDOMAIN 直接原路返回（[forward.c:781-788](</home/vcup/projects/dnsmasq/src/forward.c#L781-L788>)）。

**CNAME 链上限（S）。** `CNAME_CHAIN=10`（[config.h:47](</home/vcup/projects/dnsmasq/src/config.h#L47>)），在 `extract_addresses()` 中作为递减计数器，耗尽即 `return 0` **放弃整条应答**（[rfc1035.c:788](</home/vcup/projects/dnsmasq/src/rfc1035.c#L788>)、[rfc1035.c:850-853](</home/vcup/projects/dnsmasq/src/rfc1035.c#L850-L853>)）。缓存读取侧另有一个 255 次的 `count` 上限防环（[rfc1035.c:1630](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1630>)、[rfc1035.c:1675](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1675>)）。**两个上限不同且都不产生错误码**——超限表现为"上游有答案但客户端拿到空/超时"，属须登记的静默行为。

### 3.5 权威服务：与转发角色是两件事

**S。** 授权面由 `iface_check()` 的 `auth` 出参决定（[network.c:154-176](</home/vcup/projects/dnsmasq/src/network.c#L154-L176>)），该标志在建监听器时落到 `iface->dns_auth`（[network.c:575](</home/vcup/projects/dnsmasq/src/network.c#L575>)），查询时 [forward.c:1622](</home/vcup/projects/dnsmasq/src/forward.c#L1622>)、[forward.c:1774](</home/vcup/projects/dnsmasq/src/forward.c#L1774>) 取出，命中即走 `answer_auth()` 而不是 `answer_request()`（[forward.c:1919-1942](</home/vcup/projects/dnsmasq/src/forward.c#L1919-L1942>)）。

| 事实 | 证据 |
| --- | --- |
| 权威应答的 AA 由 `auth` 量决定，AD **无条件清零**（"data is never DNSSEC signed"） | [auth.c:858-870](</home/vcup/projects/dnsmasq/src/auth.c#L858-L870>) |
| `auth-server` 的接口/地址**不必**出现在 `interface`/`listen-address` 里，且会覆盖它们 | man [dnsmasq.8:262-276](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L262-L276>) |
| zone cut 的 **DS 查询例外**：仍走父区解析（否则验证者拿不到不存在的证明） | [forward.c:1846-1855](</home/vcup/projects/dnsmasq/src/forward.c#L1846-L1855>)、[forward.c:2518-2527](</home/vcup/projects/dnsmasq/src/forward.c#L2518-L2527>) |
| AXFR 准入 = 配了 `auth-sec-servers` 或 `auth-peer`；`auth-peer` 存在时**必须**来源匹配，否则记日志并 `return 0`；这不是本地终结：W 的 TCP 臂落回转发并泄漏给上游，UDP 臂无回复 | [auth.c:439-466](</home/vcup/projects/dnsmasq/src/auth.c#L439-L466>)、[B-24](../acceptance.md#42-dhcppxeipxe-启动链proxydhcprelaytftp-与-dhcpv6ra) |
| `auth-peer` 不给而 `auth-sec-servers` 给 → AXFR 接受**任意**来源 | man [dnsmasq.8:1008-1017](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L1008-L1017>)（这是默认放开的口子，须单列） |
| 权威数据只来自本地已知记录（hosts/配置/DHCP/`synth-domain`），无 zone file 加载 | [auth.c:99-140](</home/vcup/projects/dnsmasq/src/auth.c#L99-L140>)；全树检索 `zonefile\|master file` 阴性（沿用 [DNS 设计 §1.6 F13](</home/vcup/projects/loimi/docs/models/dns/design.md#L72>)） |
| SOA serial 在每次 `EVENT_RELOAD` 自增 | [dnsmasq.c:1584](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1584>) |

**Loimi 的承诺状态：已裁定纳入（2026-11-25）。** [需求第 28 行](</home/vcup/projects/loimi/docs/requirements.md#L28>) 只说"dnsmasq 的 DNS 角色并入 DNS 模型的覆盖目标…与 Landscape、dae 的 DNS 能力逐项对账"，**未点名权威服务**；Landscape 与 dae 都不提供权威角色。用户已就此回答**「均纳入」**（同时覆盖 DNSSEC），因此：

- 权威服务是**纳入覆盖承诺的新增职能维度**，不是"参考有而 Loimi 不要"的缩减；本节的 6 个 leaf 全部属覆盖目标。
- **裁定只解除范围不确定性，不解除证据缺口**：本文 119 项在初始静态轮只有 S/M，后续可引用外部实验 W；权威的少量 W 来自 [v6/DNS 实验 §5.7](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) 的 `cases/dns-role.py` D9/`D9b`（参考实现侧报文行为），**Loimi 侧仍无任何实现与运行验证**。故"纳入"不等于"已实现"或"已通过验收"。
- 本文的 6 个 F 族 leaf 一律标 **纳入承诺，待实现**：不计为覆盖缺口（已承诺），也不计为已覆盖（无实现与运行证据）。
- 落地合同：**不得**照搬"权威与转发共享同一 socket 集、靠 `iface_check` 的布尔量分叉"这种耦合；两者应是不同运行职能的显式装配（见 §5 候选 10）。

### 3.6 DNSSEC：编译默认关闭，且不能把源码存在当部署可用

**承诺状态：已裁定纳入（2026-11-25）。** 用户裁定 DNSSEC 属 Loimi 替代范围，作为**可选运行职能**；因参考实现编译默认关闭，"纳入"的承诺是**能力可交付**，不是"默认开启且已在某发行版验证"。裁定不改变本文的证据结论（下面三层仍分别是 S / N / U）。

**S。** 三层证据必须分开陈述：

1. **源码存在**：`dnssec.c` 2410 行实现（`dnssec_validate_by_ds()` [dnssec.c:716](</home/vcup/projects/dnsmasq/src/dnssec.c#L716>)、NSEC3 证明 [dnssec.c:1554-1600](</home/vcup/projects/dnsmasq/src/dnssec.c#L1554-L1600>)、`dnssec_validate_reply()` [dnssec.c:1974](</home/vcup/projects/dnsmasq/src/dnssec.c#L1974>)）。
2. **编译默认关闭**：`HAVE_DNSSEC` 在 [config.h:206](</home/vcup/projects/dnsmasq/src/config.h#L206>) 被注释；未编译时 `--dnssec` 直接 `die`（[dnsmasq.c:210-212](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L210-L212>)），`--trust-anchor`/`--dnssec-limits` 等 case 整段在 `#ifdef HAVE_DNSSEC` 内（[option.c:5350](</home/vcup/projects/dnsmasq/src/option.c#L5350>)、[option.c:5444](</home/vcup/projects/dnsmasq/src/option.c#L5444>)），未编译时落到 `default:` 报 `unsupported option`。
3. **运行前置条件**（打开后仍然可能不可用）：必须有根信任锚（否则 `die`，[dnsmasq.c:196-206](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L196-L206>)）；缓存不得小于 150（[dnsmasq.c:208-209](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L208-L209>)）；上游必须能返回 DNSSEC 记录，否则 man 自述"DNS service will be entirely broken"（[dnsmasq.8:885-900](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L885-L900>)）。

| 机制 | 语义 | 证据 |
| --- | --- | --- |
| 信任锚 | DS 形式（keytag/algo/digesttype/digest），可只给名字表示**负信任锚**（"该区无 DS"），用于强制把 `server=/d/ip` 的区当未签名 | [option.c:5383-5445](</home/vcup/projects/dnsmasq/src/option.c#L5383-L5445>)、[cache.c:1601-1626](</home/vcup/projects/dnsmasq/src/cache.c#L1601-L1626>)、man [dnsmasq.8:901-910](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L901-L910>) |
| `dnssec-check-unsigned` | 默认**检查**未签名答复的合法性（可能为未签名区多发查询）；`=no` 时直接放行且不置 AD | [forward.c:962-963](</home/vcup/projects/dnsmasq/src/forward.c#L962-L963>)、[forward.c:2287-2288](</home/vcup/projects/dnsmasq/src/forward.c#L2287-L2288>) |
| 时间戳 `--dnssec-timestamp` | 持久文件的 mtime 充当"时间曾经可信"的证据；新文件 mtime 设为 2015-01-01；当前时间晚于 mtime 即视为可信并开始校验时间窗 | [dnssec.c:68-108](</home/vcup/projects/dnsmasq/src/dnssec.c#L68-L108>)、[dnssec.c:113-140](</home/vcup/projects/dnsmasq/src/dnssec.c#L113-L140>) |
| `--dnssec-no-timecheck` | 只在**首次 cache-reload 前**跳过时间窗校验（不是永久关闭）；SIGINT 触发 `EVENT_TIME` 使其转入正常校验并清缓存 | [dnsmasq.c:941-943](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L941-L943>)、[dnsmasq.c:1711-1718](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1711-L1718>) |
| `--dnssec-limits` | 四项预算，超限 → 校验失败、该域当 BOGUS；`0`=保留默认 | [dnssec.c:1592](</home/vcup/projects/dnsmasq/src/dnssec.c#L1592>)、[forward.c:416-417](</home/vcup/projects/dnsmasq/src/forward.c#L416-L417>) |
| `--proxy-dnssec` | 只透传上游 AD，不校验；man 明确建议配 `cache-size=0` | [forward.c:762-764](</home/vcup/projects/dnsmasq/src/forward.c#L762-L764>)、man [dnsmasq.8:945-952](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L945-L952>) |

**不能推出的结论**：源码里有 `dnssec_validate_reply()` 不等于"部署可用 DNSSEC"；`--dnssec` 被接受也不等于"上游支持"，更不等于"该部署实际在验证"。Loimi 侧的对应要求是：DNSSEC 必须作为**可查询的实际运行状态**（编译进来？信任锚配了？上游可验证？最近一次校验结果是 secure/insecure/bogus？），而不是一个布尔开关。

### 3.7 EDNS 改写族：策略与审计要求（单列）

**这一族不属于"普通选项"，属于隐私/信任边界决策。** 依据：[edns0.c:555-574](</home/vcup/projects/dnsmasq/src/edns0.c#L555-L574>) 的 `add_edns0_config()` 是**唯一的注入汇总点**，它在 `answer_request()` 之前执行（[forward.c:1935-1939](</home/vcup/projects/dnsmasq/src/forward.c#L1935-L1939>) UDP、[forward.c:2466](</home/vcup/projects/dnsmasq/src/forward.c#L2466>) TCP），并通过 `cacheable` 出参影响缓存决策。

| 机制 | 发往上游的内容 | 是否使查询不可缓存 | 证据 |
| --- | --- | --- | --- |
| `add-mac`（base64/text） | EDNS 65001 = 客户端 MAC | **是**（`*cacheablep = 0`） | [edns0.c:321-330](</home/vcup/projects/dnsmasq/src/edns0.c#L321-L330>) |
| `add-cpe-id` | EDNS 65074 = 固定字符串 | **否** | [edns0.c:563-565](</home/vcup/projects/dnsmasq/src/edns0.c#L563-L565>) |
| `add-subnet`（无固定地址） | ECS 8 = **查询源地址/前缀长度** | **是** | [edns0.c:386-405](</home/vcup/projects/dnsmasq/src/edns0.c#L386-L405>) |
| `add-subnet=<固定地址>` | ECS 8 = 配置的地址（与客户端无关） | 否（`cacheable = 1`） | [edns0.c:375-386](</home/vcup/projects/dnsmasq/src/edns0.c#L375-L386>) |
| `umbrella` | EDNS 20292 = 客户端 IP + 可选 deviceid/orgid/assetid | 是 | [edns0.c:517-550](</home/vcup/projects/dnsmasq/src/edns0.c#L517-L550>) |
| `strip-mac` / `strip-subnet` | 从客户端自带 OPT 中**移除**相应选项 | 不注入时，若客户端自带 ECS 且不匹配则标不可缓存 | [edns0.c:409-441](</home/vcup/projects/dnsmasq/src/edns0.c#L409-L441>) |

**承诺状态（2026-11-25）。** 本族除 `umbrella` 外的 6 项属 L-DNS-06 覆盖目标 → **纳入承诺，待实现**（`umbrella` 为**明确不支持**，理由见 §1.H 与其 leaf）。以下审计要求是该承诺的验收条件。

**审计要求（D，Loimi 侧）**，每条都可判定：

1. **默认全关**，且"关"必须是**真的不发**（不是发空选项）。可观察判据：默认配置下向抓包对比，上游查询的 OPT 里不含 65001/8/65074/20292。
2. 任一注入启用时，必须能回答四个问题：**注入了哪一类标识、取值来源（客户端地址/MAC/固定值）、对哪些视图生效、是否因此不缓存**。这四项进入 `CacheIdentity` 或明确 bypass（沿用 [DNS 设计 §2.1](</home/vcup/projects/loimi/docs/models/dns/design.md#L138>) "影响答案的 EDNS 若没有可靠 key 规范化，选择 bypass 共享缓存"）。
3. **`add-mac` 依赖链路层信息**：参考必须预取 MAC（`edns0_needs_mac()` [edns0.c:271-275](</home/vcup/projects/dnsmasq/src/edns0.c#L271-L275>)、[dnsmasq.c:2119-2125](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L2119-L2125>)），TCP 子进程还要靠父进程预填。这意味着"注入 MAC"隐含"必须在 L2 可见的链路上"，L3 转发来的查询拿不到 MAC → 静默不发。Loimi 须把这一前提写成配置前提而不是运行期惊喜。
4. **参考的"不缓存"是回避而非解决**：它承认缓存键缺 ECS/MAC 维度，于是干脆不缓存。Loimi 若沿用，须记录性能代价；若改用 key 维度，须证明等价类正确。**两者不可混称"已支持 ECS"。**
5. ECS 回包不匹配时参考**整包丢弃**（[forward.c:727-731](</home/vcup/projects/dnsmasq/src/forward.c#L727-L731>)），客户端只看到超时。Loimi 须给出可诊断的失败而不是静默丢弃。

### 3.8 运输与并发

| 事实 | 值/行为 | 证据 |
| --- | --- | --- |
| 监听面 | **只有 UDP 与 TCP 的 53**（每个监听地址各一对 socket）；无 DoT/DoH/DoQ | [network.c:1092-1098](</home/vcup/projects/dnsmasq/src/network.c#L1092-L1098>)；加密全树检索阴性（沿用 [DNS 设计 §1.6 F13](</home/vcup/projects/loimi/docs/models/dns/design.md#L72>)） |
| `SO_REUSEADDR` | 所有监听 socket 无条件设置 | [network.c:945](</home/vcup/projects/dnsmasq/src/network.c#L945>) |
| TCP backlog | `TCP_BACKLOG`=32 | [config.h:22](</home/vcup/projects/dnsmasq/src/config.h#L22>)、[network.c:961](</home/vcup/projects/dnsmasq/src/network.c#L961>) |
| TCP 单连接查询上限 | `TCP_MAX_QUERIES`=100 | [config.h:20](</home/vcup/projects/dnsmasq/src/config.h#L20>)、[forward.c:2441](</home/vcup/projects/dnsmasq/src/forward.c#L2441>) |
| TCP 子进程寿命 | `CHILD_LIFETIME`=150s `alarm` | [config.h:19](</home/vcup/projects/dnsmasq/src/config.h#L19>) |
| TCP 帧处理 | 长度 0 或超缓冲 → 断开；短于 DNS 头 → 跳过该帧继续 | [forward.c:2447-2457](</home/vcup/projects/dnsmasq/src/forward.c#L2447-L2457>) |
| **TCP 满槽** | 无空闲槽时**根本不 poll TCP listener**，新连接在内核 backlog 排队，客户端看不到任何错误 | [dnsmasq.c:1911-1926](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L1911-L1926>) |
| UDP 静默丢弃 | 短于 DNS 头 / `MSG_TRUNC` / `QR=1` | [forward.c:1645-1648](</home/vcup/projects/dnsmasq/src/forward.c#L1645-L1648>) |
| UDP 源端口 0 | 直接 return（无法回送） | [forward.c:1660-1666](</home/vcup/projects/dnsmasq/src/forward.c#L1660-L1666>) |
| 上游 UDP 超时 | `TIMEOUT`=10s 后丢 frec | [config.h:31](</home/vcup/projects/dnsmasq/src/config.h#L31>) |
| 上游 TCP 超时 | `TCP_TIMEOUT`=5s，等答复再乘 2 | [config.h:21](</home/vcup/projects/dnsmasq/src/config.h#L21>) |
| 在途查询上限 | 按 server-group 计，超限回 REFUSED | [forward.c:3158-3165](</home/vcup/projects/dnsmasq/src/forward.c#L3158-L3165>)、[forward.c:3197-3208](</home/vcup/projects/dnsmasq/src/forward.c#L3197-L3208>)、[forward.c:369-371](</home/vcup/projects/dnsmasq/src/forward.c#L369-L371>) |
| 出站端口池 | `ftabsize/2`，且不超过 `max_fd/3`；`min_port`/`max_port` 收窄后 <30 个端口（`SMALL_PORT_RANGE`=30）改用不同分配法 | [dnsmasq.c:423-431](</home/vcup/projects/dnsmasq/src/dnsmasq.c#L423-L431>)、[config.h:32](</home/vcup/projects/dnsmasq/src/config.h#L32>)、[network.c:1386-1430](</home/vcup/projects/dnsmasq/src/network.c#L1386-L1430>) |
| EDNS 尺寸夹取 | 客户端宣告的尺寸夹在 `[512, edns_pktsz]`，并把自己的 `edns_pktsz` 写回 OPT | [forward.c:1884-1887](</home/vcup/projects/dnsmasq/src/forward.c#L1884-L1887>)、[forward.c:517](</home/vcup/projects/dnsmasq/src/forward.c#L517>)；`PACKETSZ`=512 [dns-protocol.h:25](</home/vcup/projects/dnsmasq/src/dns-protocol.h#L25>) |
| 0x20 编码 | 默认关；开启后按位图翻转问题名大小写，回包时校验并复位 | [forward.c:391-395](</home/vcup/projects/dnsmasq/src/forward.c#L391-L395>)、[forward.c:3222](</home/vcup/projects/dnsmasq/src/forward.c#L3222>) |
| EDE | 仅当客户端带了 OPT 才附加 | [forward.c:1947-1960](</home/vcup/projects/dnsmasq/src/forward.c#L1947-L1960>)（沿用 [DNS 设计 §1.6 F16](</home/vcup/projects/loimi/docs/models/dns/design.md#L78>)） |

**观测面（S）。** DNS 侧 7 个进程内计数器（`CACHE_INSERTED/CACHE_LIVE_FREED/QUERIES_FORWARDED/AUTH_ANSWERED/LOCAL_ANSWERED/STALE_ANSWERED/UNANSWERED_QUERY`，[metrics.h:18-25](</home/vcup/projects/dnsmasq/src/metrics.h#L18-L25>)），另有 CHAOS TXT 统计名（[cache.c:1906-1998](</home/vcup/projects/dnsmasq/src/cache.c#L1906-L1998>)）、`SIGUSR1` 转储（man [dnsmasq.8:2376-2400](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L2376-L2400>)）、`log-queries=extra` 的关联序列号（[cache.c:2479-2490](</home/vcup/projects/dnsmasq/src/cache.c#L2479-L2490>)）。**计数器在 `cache_reload()` 里被清零两项**（[cache.c:1556-1557](</home/vcup/projects/dnsmasq/src/cache.c#L1556-L1557>)），不跨 reload，也不跨重启（沿用 [DNS 设计 §1.6 F24](</home/vcup/projects/loimi/docs/models/dns/design.md#L94>)）。

## 4. 与 Loimi DNS/管理模型的映射与转换合同

### 4.1 族级映射表

| 本文族 | 项数 | 落点（Loimi 侧） | 转换合同要点 |
| --- | --- | --- | --- |
| A 监听器与准入 | 12 | `ResolutionContext` 的 listener/接口存在期 + 装配层"监听器→`ViewId`" | 监听器是可观察语义；`bind-interfaces`/`fork-per-TCP`/进程降权是进程模型细节；`local-service` 的"静默丢弃"须改为显式策略 |
| B 上游与视图规则 | 17 | `DnsView` 内有序 `DnsRule` + `UpstreamScope` | `server`/`local`/`address` 的**字节语法不进配置面**，转译为规则并保留来源；`#`=引用视图默认上游；`rev-server` 展开为反向域规则 |
| C 本地名与配置 RR | 18 | `Local` 答案来源（目录 adapter + 配置记录） | 本地名寿命须显式（`local-ttl=0` 不等于永久）；`dynamic-host`/`interface-name` 绑定接口存在期；`synth-domain` 须标 EDE 29 |
| D 缓存与 TTL | 12 | `CacheIdentity` + `ReplyTTL`/`CacheTTL`/`ContributionValidity` 三量 | 三量独立；`min-cache-ttl` 类"抬升 TTL"必须是显式兼容项并登记代价；stale 回复 TTL 必须 >0 |
| E 过滤/反投毒/环检测 | 12 | 视图内 `FilterTypes` / `PolicyEmpty` + 显式安全档位 | 过滤须进 `CacheIdentity` 或显式不缓存；0x20 与环检测会改变**上游可见查询**，须计入隐私/噪音账 |
| F 权威服务 | 6 | 独立运行职能 `authoritative`（已裁定纳入，待实现） | 不共享 `CacheIdentity`；AXFR 拒绝方式从"无应答"改为显式 REFUSED；`auth-sec-servers` 无 `auth-peer` 时放开任意来源是安全默认，须改 |
| G DNSSEC | 8 | 可选运行职能 + **可查询的实际状态**（已裁定纳入，待实现） | 编译、信任锚、上游能力、最近校验结果四层分报；AD 位不是验证证据；承诺是能力可交付，不是默认开启且已在某发行版验证 |
| H EDNS 改写 | 7 | 视图内显式策略 + `CacheIdentity` 维度或 bypass | 默认全关；四项审计要求（§3.7）；`umbrella` 明确不支持（单一厂商私有编号，已登记理由）；其余改写项为纳入承诺、待实现 |
| I 内核联动 | 5 | **不归 DNS**：`ipset`/`nftset` → 答案贡献→网络投影；`conntrack`/`connmark` → 网络模型 | DNS 不写内核集合；DNS 不拥有 mark |
| J 全局/平台 | 22 | 管理模型（配置来源、日志、能力发现、诊断） + 诊断模型（dump、日志、指标） | 逐项区分进程模型细节 vs 可观察语义（§2 表"归类"列） |

### 4.2 导入既有 dnsmasq 配置的报告要求

导入器**必须**产出五类条目，每类可判定：

1. **无法表达**（须报错或明确降级，不得静默丢弃）
   - `server`/`local`/`address` 的通配与历史语法：`/*x/`、`/.x/`、`//`、`#`；
   - DHCP 专有构造：`tag:`/`set:`/`encap:`/`vendor:`（属 task-2 面，但同一份配置文件里会出现）；
   - `alias`（应答改写）、`synth-domain`（合成答案）等需要新语义承载的项；
   - **`auth-*` 全族不属于本类**：2026-11-25 已裁定纳入，目标模型必须能表达（F 族 → 独立运行职能 `authoritative`）。在 Loimi 实现前，导入器须报"目标可表达、当前尚无实现"，**不得**报"该配置无法在 Loimi 表达"，也不得忽略。
2. **语义变化**（须列出参考行为与 Loimi 行为）
   - 上游 NXDOMAIN 对本地已知名 → 参考改写成 `NOERROR+AA`，Loimi 不复制；
   - stale 回复 TTL 0 → Loimi 必须 >0；
   - `local-ttl=0` → 语义重解释（下游不缓存 ≠ 永久有效）；
   - `filter-rr` 命中后的"免上游 NODATA 捷径" → 具名 `PolicyEmpty`；
   - `local-service` 静默丢弃 → 显式策略 + 可诊断结果。
3. **参考解析默认与 Loimi 产品默认分开**：参考侧已核实 `reference_resolved_default`：`cache-size`(150)、`neg-ttl`(未设)、`max-cache-ttl`/`min-cache-ttl`(未设)、`edns-packet-max`(1232)、`max-tcp-connections`(20)、`dns-forward-max`(150)、`local-ttl`(0)、`auth-ttl`(600)、`use-stale-cache`(关)。空配置导入可保留这些已知参考值；Loimi 自身默认仍须显式决定，不得把“未配置”误记为参考值 unknown。
4. **静默行为迁移风险**（§3.3 的 S1–S16）：导入报告须逐条列出该配置是否落入任一静默路径，并说明 Loimi 的行为差异。
5. **依赖外部状态的项**：`conf-script`（执行外部程序）、`--pid-file`/`--user`/`--group`（进程模型）、`enable-dbus`/`enable-ubus`（宿主总线）、`ipset`/`nftset`/`conntrack`（内核联动）、`include` 类引用。这些项的导入结论必须是"需人工确认"，不能自动映射。

### 4.3 变更生效语义映射

| dnsmasq 变更类别 | 参考生效方式 | Loimi `DnsChange` |
| --- | --- | --- |
| 绝大多数选项 | 重启 | 导入/差分报告标 `reference_apply_mode = restart_required`；Loimi 对应能力的开关不得照抄此限制，须另给运行中切换路径 |
| hosts/addn-hosts/host-record/cname/txt/dns-rr/ptr/DS | SIGHUP（并清缓存） | `Invalidate/Reload(sources=[...])`，声明订阅来源 |
| `servers-file` | SIGHUP，且**只允许** `server`/`rev-server` | 独立的受限子配置来源，带自己的校验与 revision |
| `hostsdir`/`dhcp-hostsdir`/`dhcp-optsdir` | inotify 自动 | 外部文件事件 → 带来源 revision 的增量；不与配置 revision 混同 |
| `resolv-file` | 轮询/inotify → `poll_resolv` | 上游来源变更事件；须与"配置变更"分开报告 |

### 4.4 "有机结合"在 DNS 侧的落点

DNS 模型的输出不是孤岛。参考实现里有四条**已经存在的跨职能耦合**，它们说明这些交互确实存在；但参考的实现方式是共享进程内状态，Loimi 必须改成显式合同。

| # | 参考中的耦合（S） | Loimi 侧的消费关系 | 必须走显式合同而非共享内部状态 |
| --- | --- | --- | --- |
| 1 | **DHCP 租约名 → DNS 本地名**：`lease_update_dns()` 把租约写进同一张 cache，`cache_add_dhcp_entry()` [cache.c:1748-1826](</home/vcup/projects/dnsmasq/src/cache.c#L1748-L1826>) 被 [lease.c:583-605](</home/vcup/projects/dnsmasq/src/lease.c#L583-L605>) 调用；`OPT_DHCP_FQDN` 决定是否只发 FQDN | 设备目录（DHCP 租约）→ DNS `Local` 答案来源；租约撤销须撤销对应 `AnswerContribution` | 参考是"同一个 `struct crec` 表 + `F_DHCP` 标志"。Loimi 须由 DHCP 模型通过**具名目录 adapter** 提供"当前租约名→地址"快照（带 revision 与有效期），DNS 不读租约文件、不共享 cache 行。撤销租约必须触发贡献撤销而不是覆盖 cache |
| 2 | **DNS 本地名 → DHCP/PXE 应答字段**：`a_record_from_hosts()` [cache.c:1715-1730](</home/vcup/projects/dnsmasq/src/cache.c#L1715-L1730>) 被 rfc2131 五处调用（[rfc2131.c:927](</home/vcup/projects/dnsmasq/src/rfc2131.c#L927>)、[1011](</home/vcup/projects/dnsmasq/src/rfc2131.c#L1011>)、[2417](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2417>)、[2495](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2495>)、[2701](</home/vcup/projects/dnsmasq/src/rfc2131.c#L2701>)）把 hosts 里的 A 记录填进 `siaddr` | 本地名目录 → 启动协调模块（填 `siaddr`/`next server`） | 参考是"DHCP 直接查 DNS 的 cache"。Loimi 须由启动协调模块**显式请求**"某名字的 A 记录"并记录该次查询的来源与结果；DHCP 应答失败与 DNS 查名失败必须分报（[需求](</home/vcup/projects/loimi/docs/requirements.md#L20>) 已要求四阶段分账） |
| 3 | **DNS 答案 → 内核集合**：`--ipset`/`--nftset` 在 `extract_addresses()` 里直接写内核集合（[rfc1035.c:1010-1027](</home/vcup/projects/dnsmasq/src/rfc1035.c#L1010-L1027>)），TCP 子进程还得经管道回父进程（`cache_send_ipset()` [cache.c:935-943](</home/vcup/projects/dnsmasq/src/cache.c#L935-L943>)） | `AnswerContribution` → 网络消费者的路由投影 | 参考让 DNS 进程持有内核写权限并直接写。Loimi 的 DNS **不写内核**：它发布带视图/有效期/来源的贡献，由网络 owner 决定投影与安装，并各自报告失败（沿用 [DNS 设计 §5](</home/vcup/projects/loimi/docs/models/dns/design.md#L247>) 与[能力矩阵 D-DNS-03](</home/vcup/projects/loimi/docs/capability-matrix.md#L76>)） |
| 4 | **DNS 配置 ↔ RA 通告**：RA 复用 `daemon->dhcp_opts6` 并发 RDNSS/DNSSL（[radv.c:455-524](</home/vcup/projects/dnsmasq/src/radv.c#L455-L524>)），且 `port==53` 时默认通告自己（[radv.c:527-535](</home/vcup/projects/dnsmasq/src/radv.c#L527-L535>)） | DNS owner 发布带 revision 的解析服务地址贡献；RA owner 拥有 RDNSS/DNSSL 的 tag、寿命与通告，DHCPv6 owner 拥有 option 23/24；后两者仅按显式配置消费同一来源 | DNS/provider 交接必须传播到派生通告；旧 RDNSS/DNSSL 未撤销或替换前不得完成 handoff。不得因共享内部状态而隐式改变另一协议面 |

**共享配置面的一致性要求（D）。** 同一份"解析服务地址"配置同时流入 DHCPv6 option 23 与 RA RDNSS 时，两者必须是同一 revision 的同一事实，不能各自读一次配置文件；`--local-service` 式的"仅在无显式接口配置时生效"的后置改写（[option.c:6304-6315](</home/vcup/projects/dnsmasq/src/option.c#L6304-L6315>)）不得复制到 Loimi，因为它会让"配置写了什么"与"实际生效什么"分离。

## 5. "做得更好"的候选点（可观察判据 + 代价）

每条给出：参考行为（源码）→ Loimi 行为 → 判据 → 代价/风险。**这些是候选，不是已决定的产品行为。**

| # | 参考行为 | Loimi 候选行为 | 可观察判据 | 代价 / 风险 |
| --- | --- | --- | --- | --- |
| 1 | 配置值静默钳制/截断（§3.3 S1–S7）：`cache-size>5000000`、`min-cache-ttl>3600`、`log-async>100`、`edns-packet-max>65535` 回绕、`caa-record` flags 截断、`dns-rr` 任意 RDATA、`dumpmask` 非法 hex | 全部**显式拒绝**并给出字段名/允许范围；仅保留"合法但需钳制"的情形（如 `min-cache-ttl` 上限）并在报告中显示实际生效值 | 对每个越界输入：配置校验返回非零 + 指明字段；`--test` 等价模式同样失败；不产生任何监听器 | 与既有配置的兼容性（有些部署依赖钳制）；须提供 migrate 提示，不能静默通过 |
| 2 | 负答与 stale：无 SOA 默认不缓存（正确）；stale 回复 TTL=0（违反 RFC 8767 §4）；`STALE_CACHE_EXPIRY` 的 0 被内部转成 -1 表示无限期 | 保留"无 SOA 不缓存"为默认；stale 回复 TTL **必须 >0**（建议 30）；`stale window = 0` 显式解释为"不允许 stale"或被拒绝 | 构造"TTL=5、过期 8 秒、开 stale"：回复 TTL 断言 >0 且报告 `stale=true`；构造"无 SOA 的 NXDOMAIN"：断言未进缓存 | 与用户既有观感不同（TTL 从 0 变 30）；须在导入报告标注 |
| 3 | `local-ttl` 默认 0（"下游不应缓存"），且 `crec_ttl()` 对 DHCP 条目另有 lease 上限逻辑 | 把 Local 答案寿命变成**必填或显式默认**的三态：`no-cache-hint(0)` / 具体秒数 / `until-source-change`；三者分别映射不同下游语义，且 `no-cache-hint` 不生成长期地址贡献 | 同一本地名三种配置各查一次，断言回复 TTL 与 `AnswerContribution.validity` 的对应关系；断言 `no-cache-hint` 不产生长期 contribution | 需要 DNS 模型与网络投影同时改；`until-source-change` 的实现复杂（须绑定来源 revision） |
| 4 | TCP 满槽时**不 accept**，新连接在内核 backlog 排队，客户端只看到超时（`max-tcp-connections` 满） | 明确选择并声明一种策略：**立即 RST/close**、或在限定时间内排队再拒绝、或返回 SERVFAIL（若已读到报文）。默认取"快速失败 + 可诊断事件" | 打满 20 个连接后发第 21 个：断言客户端在 <1s 内收到连接关闭（而非 5s 超时）；断言产生一条可查询的过载事件 | 与"保护服务端"的直觉冲突（RST 比排队更早暴露容量）；需与 DDoS 缓解策略协调 |
| 5 | `localise-queries`：仅 IPv4、仅本地数据、答案级裁剪，且**副作用抑制 auth-zone** | 表达为"目的地址/接口 → 视图"的**装配期**选择，而不是答案级过滤；视图内的答案集合完整，不在回复时裁 | 同一名字有两个地址（同/异子网）：从两个来源各查一次，断言各自拿到**完整**的该视图答案，且报告 `view_id` 与选择依据 | 与参考行为不完全等价（参考是"裁到同子网"，Loimi 是"选到不同视图"）；需要视图配置能表达"按入向地址选视图" |
| 6 | AXFR 未授权时记日志并 return 0；W 证明 TCP 落回转发并泄漏给上游、UDP 臂无回复；且 `auth-sec-servers` 无 `auth-peer` 时接受任意来源 | 未授权 → 在本职能内显式 REFUSED；并有"未配置 peer 时默认拒绝全部 AXFR"的安全默认（与参考相反） | TCP/UDP 未授权 AXFR 都按 Loimi 合同收到 REFUSED，且上游 fixture 的 AXFR 计数均为 0；未配任何 peer/sec-servers 时默认拒绝 | 与参考的部署习惯相反（有人依赖"任意 secondary 可拉"）；须显式开关；只改客户端错误码而不堵转发仍失败 |
| 7 | DNSSEC 时间可信度靠"一个开关 + 一个文件 mtime"（`dnssec-no-timecheck` + `dnssec-timestamp`），且 SIGINT 是切换信号 | 时间可信度作为**显式状态机**（`unknown / assumed-valid-by-config / confirmed-by-clock`），状态可查询、转换有原因、切换不依赖特定信号 | 三态各自可查询；从 `assumed` 转 `confirmed` 时断言缓存中"未校验时间窗"的条目被撤销并可追溯 | 状态机与持久文件的实际语义不一致时（时钟回拨）须定义行为，比一个开关复杂 |
| 8 | `no-daemon` 一个开关同时改变 6 类可观察行为（不 chdir/fork、不降权、stderr 日志、PR_SET_DUMPABLE、TCP 不 fork、helper 行为） | 拆成独立维度：`foreground`、`privilege-drop`、`log-destination`、`tcp-isolation`、`debug-dumpable`，各自独立可选；**不允许**一个布尔改变安全相关行为 | 只要 `privilege-drop` 未显式关闭，断言进程仍降权；`foreground` 单独开启时断言不改其它四项（逐项 assert） | 更多配置项；须防止"组合爆炸"导致默认不安全 |
| 9 | 能力发现靠 `--version`/`--help dhcp` 打印编译期开关 | 结构化能力查询：每项能力的 `compiled_in / configured / actually_available / last_error` 四态可查 | 对 DNSSEC、nftset、conntrack、权威四族各查一次，断言四态分别可区分；未编译时 `configured=true` 必须报错误而不是静默忽略 | 需要统一的 capability 描述机制（[管理设计 §3](</home/vcup/projects/loimi/docs/models/management/design.md#L117>) 已有 `能力描述` 记录，此处是 DNS 侧填充） |
| 10 | 权威与转发共享同一 socket 集，靠 `iface_check()` 的 `auth` 出参在 `answer_request`/`answer_auth` 间分叉；权威侧 AD 无条件清零、无签名 | 权威与转发是**两个运行职能**，各自的监听面、缓存身份、拒绝语义、DNSSEC 能力分别声明；同一接口同时承担两者必须显式声明冲突解决顺序 | 同一接口同时配转发视图与权威区：断言冲突在 prepare 阶段报错或被显式顺序解决；断言权威答案不进转发缓存（反之亦然） | 若用户确实需要"同一接口既权威又转发"，配置更啰嗦；参考的做法在小规模部署里更省事 |
| 11 | `no-ident` 默认**不设**，即默认向任意查询者暴露 `version.bind`/`authors.bind`/计数器 | 默认不暴露任何 CHAOS TXT；显式开启时也只暴露最少字段，并可限定来源 | 默认配置下查 `CHAOS TXT version.bind`：断言 NXDOMAIN/REFUSED 且无版本串；开启后断言只含白名单字段 | 失去"顺手查版本"的便利；诊断改走管理面 |
| 12 | 环检测探针（`dns-loop-detect`）向上游注入合成 `test` 域 TXT 查询 | 若提供环检测，必须：默认关、探针命名可识别且不污染真实域名空间、探针量与失败可计入指标、可完全禁用 | 开启后抓包断言探针形态与数量；关闭后断言零探针 | 任何"主动发查询"的机制都会被上游视为异常流量，须能快速关停 |

## 6. 未闭合清单（具名）

| ID | 事项 | 状态 | 需要什么 |
| --- | --- | --- | --- |
| U-1 | **DNS 路径的剩余实测缺口**。本文初始静态轮只有 S/M；后续 [DNS 实验](./dnsmasq-v6-ra-dns-experiment.md) 已覆盖 17 例/81 断言，包括 UDP/TCP、缓存/负答/stale、本地名、0x20、EDNS 和权威/AXFR，但并非 119 leaf 全运行 | 部分 W，余项 U | 保持未跑项具名：DNSSEC 全部路径、IPv6 listener、加密 DNS、发行版构建、`max-tcp-connections` 真满槽、inotify 原子性等；引用已有 W 时绑定实验/构建/用例，不把 17 例外推为全族通过 |
| U-2 | **发行版编译开关未知**：DNSSEC/nftset/conntrack/dbus 是否在用户实际部署中编译进来 | U | 在目标发行版包上跑等价 `--version` 并记录；本文所有 G/I 族结论仅对源码默认成立 |
| U-3 | **`hostsdir` inotify 的原子性与失败可见性**：文件被写一半时读到什么、重读失败后旧条目是否保留、`IN_MOVED_TO` 与 `IN_CLOSE_WRITE` 的覆盖是否完整 | U | 需要实测（写一半 + rename 两种时序）+ 断言条目集合；沿用 [DNS 设计 U8](</home/vcup/projects/loimi/docs/models/dns/design.md#L214>) 但升级为具名实验 |
| U-4 | **`srv-host` 端口默认 1** 是否是刻意选择；`mx-host` 默认偏好 1；这类"可疑默认"是否应沿用 | U | 需要规范核对（RFC 2782 无默认端口）+ 用户确认；Mark `M` 待补 man 依据 |
| U-5 | **任意 RDATA 注入（`dns-rr`）的取用判据**：三选一（按类型模板校验 / 接受但标记未校验 / 不支持） | U | 需用户确认；本文建议 (i)+(iii) |
| U-6 | **`dnssec-debug` 的"不改写失败答复"分支未追到**。man 声明 [dnsmasq.8:962-968](</home/vcup/projects/dnsmasq/man/dnsmasq.8#L962-L968>)，但本轮未在 `dnssec.c` 定位到对应条件 | U | 追 `dnssec_validate()` 的失败返回路径；若确认存在，是安全相关行为，须单列 |
| U-7 | **`auth-zone` 的子网/排除与反向区生成完整语义**：`exclude:` 与 `subnet` 的交叠、IPv6 前缀边界、`/4`/`/6` 与接口名的组合 | U | 源码精读 + 规范核对（RFC 2317 类委派）；沿用 [DNS 设计 U8](</home/vcup/projects/loimi/docs/models/dns/design.md#L214>) |
| U-8 | **Loimi 是否承诺权威角色**——**已关闭（2026-11-25）**。用户裁定**「均纳入」**：权威服务（L-DNS-04）与 DNSSEC（L-DNS-05）均属 Loimi 替代范围 | **已裁定**（范围项关闭；证据项仍开放） | **裁定只解除范围不确定性，不解除证据缺口**：F 族 6 项改为**纳入承诺，待实现**；权威侧证据为 S + 部分 W（来自 [v6/DNS 实验 §5.7](</home/vcup/projects/loimi/docs/research/dnsmasq-v6-ra-dns-experiment.md>) `cases/dns-role.py` D9/`D9b`，本文初始静态轮不产生 W），Loimi 侧运行验证仍 U；DNSSEC 为 S（源码 2410 行）/N（编译默认关）/U（无任何 W、无运行验证）。两项均不得写成"已实现"或"已通过验收" |
| U-9 | **ECS/MAC 注入的 key 方案**：进入 `CacheIdentity` 还是 bypass 共享缓存 | U | 需设计与实测；与 [DNS 设计 U3](</home/vcup/projects/loimi/docs/models/dns/design.md#L140>) 合并 |
| U-10 | **`connmark-allowlist` 的来源准入迁移**：它是唯一能在 DNS 侧按外部标记改变服务的机制 | **覆盖缺口/待归属** | 网络与 DNS/装配须共同确定 owner、mark+mask、动态更新和拒绝结果，并做行为验收；`HAVE_CONNTRACK` 默认未编译不删除既有部署中的可观察行为，未获用户确认不得豁免 |
| U-11 | **参考丢弃 vs Loimi 显式分类的逐条差异表**：§3.3 的 S14/S15/S16 与 `stop-dns-rebind` 的空答案 | U | 需要 Loimi 侧每个入口选定策略（丢弃/断开/FORMERR/REFUSED）并逐项验收 |
| U-12 | **RA 面 RDNSS/DNSSL 的 owner 与交接** | **设计归属已关闭，运行验证仍 U** | DNS owner 发布带 revision 的服务地址贡献；RA owner 拥有 tag 选择、寿命与实际 RDNSS/DNSSL，DHCPv6 owner 拥有 option 23/24。交接计划纳入派生通告，旧指向撤销/替换并实际观察后才成功 |

## 7. 索引

### 7.1 本文引用的一手源码（固定 HEAD `cf08eee`）

| 文件 | 本文用到的关键位置 |
| --- | --- |
| [src/option.c](</home/vcup/projects/dnsmasq/src/option.c>) | `opts[]` 208-407、`usage[]` 421-616、`atoi_check` 系列 744-800、`ret_err` 884、`parse_server` 901-、`one_opt` 2016-5549、`read_file` 5471-5607、`one_file` 5624-5708、`read_servers_file` 5842-5857、`reread_dhcp` 5906-5943、`read_opts` 5946-6322 |
| [src/config.h](</home/vcup/projects/dnsmasq/src/config.h>) | 编译开关 185-207、`HAVE_INOTIFY` 380-389、常量 17-70 |
| [src/dnsmasq.h](</home/vcup/projects/dnsmasq/src/dnsmasq.h>) | 退出码 211-217、`OPT_*` 位 219-298、`DUMP_*` 751-762、`LIMIT_*` 858-862、`struct crec` 498-546 |
| [src/dns-protocol.h](</home/vcup/projects/dnsmasq/src/dns-protocol.h>) | 端口 17-20、`PACKETSZ` 25、`T_*` 64-79、EDNS 选项号 81-86、EDE 90-120 |
| [src/forward.c](</home/vcup/projects/dnsmasq/src/forward.c>) | `forward_query` 166-、`process_reply` 696-、`get_new_frec` 3124-3210、`receive_query` 1568-2330、`tcp_request` 2351-2770、`allocate_rfd` 2845-2900 |
| [src/rfc1035.c](</home/vcup/projects/dnsmasq/src/rfc1035.c>) | `do_doctor` 447-514、`find_soa` 519-640、`extract_addresses` 780-1130、`check_bad_address` 1340-1428、`crec_ttl` 1576-1610、`answer_request` 1613-2340、`setup_reply` 1620-1645 |
| [src/cache.c](</home/vcup/projects/dnsmasq/src/cache.c>) | `cache_init` 175-198、`is_expired` 464-486、`cache_insert` 661-696、`cache_find_by_name` 1166-1230、`read_hostsfile` 1426-1536、`cache_reload` 1538-1712、`cache_add_dhcp_entry` 1748-、`make_non_terminals` 1834-、`cache_make_stat` 1906-1996 |
| [src/domain-match.c](</home/vcup/projects/dnsmasq/src/domain-match.c>) | `lookup_domain` 106-374、`filter_servers` 284-374、`is_local_answer` 379-409、`make_local_answer` 411-475 |
| [src/domain.c](</home/vcup/projects/dnsmasq/src/domain.c>) | `is_name_synthetic` 25-150、`is_rev_synth` 153-200 |
| [src/auth.c](</home/vcup/projects/dnsmasq/src/auth.c>) | `in_zone` 65-96、`answer_auth` 99-880、AXFR 439-466、AD 清零 858-870 |
| [src/dnssec.c](</home/vcup/projects/dnsmasq/src/dnssec.c>) | `setup_timestamp` 68-108、`is_check_date` 112-140、`dnssec_validate_by_ds` 716-、NSEC3 1554-1600、`dnssec_validate_reply` 1974-1990 |
| [src/edns0.c](</home/vcup/projects/dnsmasq/src/edns0.c>) | `edns0_needs_mac` 271-275、`add_dns_client` 281-304、`add_mac` 306-332、`calc_subnet_opt` 350-407、`add_source_addr` 409-441、`add_umbrella_opt` 520-550、`add_edns0_config` 553-574 |
| [src/rrfilter.c](</home/vcup/projects/dnsmasq/src/rrfilter.c>) | `rrfilter` 161-290 |
| [src/radv.c](</home/vcup/projects/dnsmasq/src/radv.c>) | `send_ra_alias` 257-、tag 组装 299-300 / 675-678、`option_filter` 455-524、默认 RDNSS 527-535 |
| [src/inotify.c](</home/vcup/projects/dnsmasq/src/inotify.c>) | `inotify_dnsmasq_init` 90-180、`set_dynamic_inotify` 193-278、`inotify_check` 280-380 |
| [src/network.c](</home/vcup/projects/dnsmasq/src/network.c>) | `iface_check` 112-176、local-service 地址表 271-289、int_names 合成 360-410、`dns_auth` 575、`make_sock` 895-965、`create_listeners` 1087-1125、`create_bound_listeners` 1177-、端口分配 1382-1428、`check_servers` 1564-1697、`reload_servers` 1699-1843、`newaddress` 1778-1800 |
| [src/dnsmasq.c](</home/vcup/projects/dnsmasq/src/dnsmasq.c>) | 启动检查 193-290、缓冲区 130-132、daemonize 602-616、降权 739-812、启动日志 870-886、DNSSEC 时间 941-943、inotify/resolv 轮询 1251-1266、SIGHUP 事件 1583-1607、`EVENT_TIME` 1711-1718、`poll_resolv` 1770-1843、`clear_cache_and_reload` 1845-1875、TCP 槽 1911-1926、fork 2135/2260 |
| [src/dbus.c](</home/vcup/projects/dnsmasq/src/dbus.c>) | 方法分派 826-900 |
| [src/ubus.c](</home/vcup/projects/dnsmasq/src/ubus.c>) | 方法表 57-71 |
| [src/ipset.c](</home/vcup/projects/dnsmasq/src/ipset.c>) | `add_to_ipset` 192-215 |
| [src/nftset.c](</home/vcup/projects/dnsmasq/src/nftset.c>) | `nftset_init` 31-37、`add_to_nftset` 41-100 |
| [src/loop.c](</home/vcup/projects/dnsmasq/src/loop.c>) | `loop_send_probes` 22-70、`detect_loop` 80-110 |
| [src/log.c](</home/vcup/projects/dnsmasq/src/log.c>) | `log_start` 59-110、等级过滤 296-312 |
| [src/dump.c](</home/vcup/projects/dnsmasq/src/dump.c>) | `dump_init` 56-90、`dump_packet` 100/127 |
| [src/metrics.h](</home/vcup/projects/dnsmasq/src/metrics.h>) | DNS 侧计数器 18-25 |
| [man/dnsmasq.8](</home/vcup/projects/dnsmasq/man/dnsmasq.8>) | 见各处就地引用（本文件 2025-02-05 版，可能落后于代码；冲突以代码为准） |

### 7.2 本项目交叉引用

- [dnsmasq 能力版图](</home/vcup/projects/loimi/docs/research/dnsmasq-capability-map.md>)：DNS 段 §2.1、配置运维 §2.7、证据分级 §0。
- [DNS 模型设计](</home/vcup/projects/loimi/docs/models/dns/design.md>)：§1.6（F13–F26 参考事实）、§2.4（转换合同）、§6（DNS-26～DNS-33 向量）、§8.1（索引）。
- [名称解析词汇](</home/vcup/projects/loimi/docs/models/dns/GLOSSARY.md>)：`ResolutionRole`/`ViewId`/`Special-Name Policy`/`PolicyEmpty`/`AnswerContribution` 的用语来源。
- [管理装配设计](</home/vcup/projects/loimi/docs/models/management/design.md>)：§3（plan/execute/inspect）、§5（配置状态机）、§6（MG-12 参考 restart-only 与 Loimi 热开关的分界）。
- [需求](</home/vcup/projects/loimi/docs/requirements.md>)：§24-36（dnsmasq 覆盖范围）、§38-66（参考实现作为需求库与替代判据）。
- [能力矩阵](</home/vcup/projects/loimi/docs/capability-matrix.md>)：L-DNS-01/02/03、D-DNS-01/02/03 行与 §100-101（DNS producer / 路由投影 consumer）。
- [ipv4only.arpa 专项核查](</home/vcup/projects/loimi/docs/research/ipv4only-arpa.md>)：特殊用途名不得泛化为整域空答。

### 7.3 计数校验

| 项 | 数 | 校验方式 |
| --- | --- | --- |
| 具名长选项（`opts[]`） | 195 | `awk '/^    \{ "/' src/option.c`（[208–407](</home/vcup/projects/dnsmasq/src/option.c#L208-L407>) 区间）去重计数 |
| 本文负责 | **119** | 195 − 76（DHCP/TFTP/PXE/relay 族，task-2） |
| DNS 族 | 97 | A12 + B17 + C18 + D12 + E12 + F6 + G8 + H7 + I5 = 97 |
| 全局/平台族 | 22 | J = 22 |
| 表行数与选项数不等处 | 2 | `domain`/`domain-suffix` 同行（§1.B）、`version`/`help` 同行（§2）——各计 2 个选项、1 行，故 96+1 与 21+1 |
| 本文初始静态轮产生 W | **0** | 后续 DNS W 来自 [v6/RA/DNS 实验](./dnsmasq-v6-ra-dns-experiment.md)，不是本轮静态阅读的产物；剩余缺口见 U-1 |

选项名逐项比对（`opts[]` 全集 − task-2 的 76 项 − 本文 119 项 = 空集）已用脚本核对，无遗漏、无重复归属。
