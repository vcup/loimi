# loimi 管理 Web UI：范畴总账

状态：**v0.8.0 重构的范畴基线；实现覆盖按能力逐条登记**。本文从仓库原始设计文档出发，把「Web UI 必须覆盖什么」逐项落到固定能力 ID 上。它是后续信息架构、页面设计、组件库的范畴依据（唯一的**覆盖分母**；不是交互规范，交互规范另文）。

> **v0.8.0 状态**：62 个固定能力 ID 仍是覆盖分母（§0、§4 保持）；§3 的 A/B 双域切分与 §5 的「不值得做重型可视化」结论**已撤销**（见 §3 首段、§5）。逐能力的 UI 交付覆盖状态（已实现 / 部分实现 / 设计未实现 / 尚未核查 / 不支持）现由机器生成的 [`capability-ledger.md`](./capability-ledger.md) 登记，与 [`webui/capabilities.json`](../../webui/capabilities.json) 同源；39 个视图的问题、首屏键、状态、端点与能力落点见 [`view-design.md`](./view-design.md)。**缺口显式，不声称未实现的能力已交付**；验收证据待集成验证后填写（由 lead 记录真实命令与结果）。

**本文不引用 `.scratch/web-ui/` 下的任何历史快照。** 那些文件是上一轮工作的中间产物，其中 `DESIGN-SPEC.md`、`content-spec.md`、`ux-checklist.md` 是对原始文档的部分抽取，存在片面性；`discussion/` 下的结论建立在那些抽取之上。凡本文与它们冲突，以本文和原始文档为准。历史快照只在 §7 被用于核对**上一轮实际交付了哪些屏幕**，不作为范畴或结论的来源。

**沿用的证据标记**：按[能力矩阵](../capability-matrix.md#L5)的 `S/I/D/U/N/W` 六值（源码读 / 入口定位 / 文档声明 / 未闭合 / 本地不支持 / 报文实测）。本文自造标记只有一处，见 §2.4（`〔推导〕`）。

---

## 0. 为什么需要这份总账

### 0.1 固定的覆盖分母

[功能覆盖矩阵](../capability-matrix.md)的固定能力 ID 行共 **62** 个：L-* 31、D-* 21、P-* 2、A-* 8。这是矩阵自己的计数口径（[_「能力 ID 统计（2026-11-27 复核）」_](../capability-matrix.md#L27)），[路线图 §4](../../ROADMAP.md#L138-L140)与[路线图 §1](../../ROADMAP.md#L18)重复了同一组数字，三处一致。

可复现的提取方式（判据：表格行首单元格以 `L-/D-/P-/A-` 加两位序号开头，其余行不计）：

```bash
python3 - <<'EOF'
import re
pat = re.compile(r'^([LDAP]-[A-Z0-9]+-\d{2})\s+')
seen = []
for line in open('docs/capability-matrix.md', encoding='utf-8'):
    if not line.startswith('|'): continue
    cells = line[1:-1].split('|')
    m = pat.match(cells[0].strip()) if cells else None
    if m: seen.append(m.group(1))
print(len(seen), len(set(seen)))            # 62 62（无重复）
from collections import Counter
print(Counter(x.split('-')[0] for x in seen))  # L31 D21 P2 A8
EOF
```

**v0.8.0 交付覆盖**：62 个能力 ID 的 UI 交付状态（已实现 / 部分实现 / 设计未实现 / 尚未核查 / 不支持）、所属视图与后端端点登记在机器生成的 [`capability-ledger.md`](./capability-ledger.md)（与 [`webui/capabilities.json`](../../webui/capabilities.json) 同源；当前 已实现 6、部分实现 19、设计未实现 37）；39 个视图的落点见 [`view-design.md`](./view-design.md)。本文 §4 仍是范畴分母与能力定义的落点；**覆盖分母逻辑（62 个固定 ID）不变**。

**UI 的范畴分母是这 62 条，不是"页数"。** 依据：[ROADMAP](../../ROADMAP.md#L113) 的 R4 退出条件是「全部 L/D 能力展开的 leaf 在支持矩阵中闭合」且「UI 功能不因全 Rust 而删减」；[R1.5](../../ROADMAP.md#L67) 要求「一个功能从配置、观察、诊断到撤销都可用」。

### 0.2 上一轮 12 屏的覆盖情况

上一轮交付的 12 个屏幕页名称（按 `.scratch/web-ui/DESIGN-SPEC.md` §「文件结构」的实际页面表，**不是** 8 条侧栏）：运行组合、总览、网络与启动、DNS、出站与流量、TLS 信任与终结、扩展与协作、调试录制、能力详情、设计基础、浅色+英文、1024 响应式。

其中**功能性**屏幕 9 个，另 3 个是设计基础/主题轴/响应式轴。

| 系列 | 固定 ID | 文本中逐字出现 | 未出现 |
| --- | ---: | ---: | ---: |
| L-（Landscape 参考面） | 31 | 8 | 23 |
| D-（dae 参考面） | 21 | 2 | 19 |
| P-（插件运行时） | 2 | 1 | 1 |
| A-（新增应用/协作面） | 8 | 1 | 7 |
| **合计** | **62** | **12** | **50** |

**口径（必须与数字一起写，否则不可复算）**：在 `.scratch/web-ui/backup/screens/` 下 12 个导出 SVG 的**原始 XML 文本**中，对 62 个固定 ID 做子串匹配；命中即计入，不论它出现在表格单元格、页头还是页面标题里（实践中这些 ID 只出现在文本节点中，唯一例外是 09 屏把 `L-LAN-02` 与 `DHCP` 拼在相邻节点里，不影响计数）。

实际命中的 12 个是：`L-NET-01`、`L-LAN-01`、`L-LAN-02`、`L-LAN-03`、`L-LAN-04`、`L-DNS-01`、`L-DNS-05`、`L-BPF-01`、`D-CAP-01`、`D-GROUP-01`、`P-HOST-01`、`A-TLS-01`。

复算脚本：

```bash
cd .scratch/web-ui/backup/screens
python3 - <<'EOF'
import re, glob, os
pat = re.compile(r'^([LDAP]-[A-Z0-9]+-\d{2})\s+')
ids = []
for line in open('../../../../docs/capability-matrix.md', encoding='utf-8'):
    if not line.startswith('|'): continue
    cells = line[1:-1].split('|')
    m = pat.match(cells[0].strip()) if cells else None
    if m: ids.append(m.group(1))
hits = {}
for f in sorted(glob.glob('*.svg')):
    t = open(f, encoding='utf-8', errors='replace').read()
    for cid in ids:
        if cid in t: hits.setdefault(cid, []).append(os.path.basename(f)[:2])
print(len(hits)); [print(k, hits[k]) for k in sorted(hits)]
EOF
```

**这个数字的三种口径，差别很大，不可混用**：

| 口径 | 结果 | 说明 |
| --- | ---: | --- |
| A. 原始文本子串命中（上表所用） | **12** | 含页面标题、表头等所有位置；`L-BPF-01`/`D-CAP-01` 只在「能力详情」屏的副标题里出现 |
| B. 独立文本节点精确等于 ID | **10** | 去掉嵌在长句里的 2 个 |
| C. 有对应的**领域对象内容**（不只是 ID 字符串） | **38 / 62** | 见下文，这是"有落点"的宽松上界 |

口径 C 的算法：对每条能力指定 2–4 个**该能力必有**的领域名词，在 12 屏文本中做子串搜索，任一命中即计入。这给出一个**上界**——词出现了不等于有操作面（例如 06 屏出现 `NAT` 只为说明"普通客户端无需 CA 也能获得 NAT"，没有任何 NAT 配置入口）。逐能力的覆盖判定见 §4，**不看口径 C**。

关键词表（复算需用此表，换词表结果会变，见下）：

```
L-NET-01 zone|bridge|接口   L-NET-02 VLAN|overlay      L-WAN-01 WAN|链路|health
L-WAN-02 PPPoE|pppd         L-LAN-01 租约|静态登记|地址池 L-LAN-02 启动决策|PXE|iPXE
L-LAN-03 relay|ProxyDHCP    L-LAN-04 TFTP              L-LAN-05 租约持久|DUID|恢复状态
L-LAN-06 事件订阅|dhcp-script|钩子  L-IP6-01 DHCPv6|RA|前缀  L-WIFI-01 WiFi
L-DNS-01 解析视图|缓存|监听面 L-DNS-02 规则|重定向       L-DNS-03 本地名|hosts|mDNS|Local
L-DNS-04 权威|AXFR          L-DNS-05 DNSSEC            L-DNS-06 EDNS|add-mac|客户端标识
L-ROUTE-01 策略流|路由|flow  L-FW-01 防火墙|MSS|黑名单    L-NAT-01 NAT|静态映射
L-BPF-01 eBPF|map|XDP       L-TPROXY-01 TProxy|route-mode L-DOCKER-01 Docker|容器
L-GEO-01 geo|IP 库|site     L-DDNS-01 DDNS             L-CERT-01 ACME|证书|签发
L-GW-01 反向代理|backend     L-OBS-01 指标|metrics|图表  L-OPS-01 备份|导入|schema 迁移|时区
L-UI-01 认证|JWT|PTY|WebSocket
D-CAP-01 捕获|接管  D-HOOK-01 TCX|classic|cgroup|挂载  D-NS-01 namespace|Netkit|veth
D-PATH-01 回程|direct|proxy 路径  D-MARK-01 mark|ABI  D-RULE-01 规则语言|routing
D-SNIFF-01 嗅探|sniff  D-DNS-01 拦截|DoH|DoT|transport  D-DNS-02 optimistic|bootstrap
D-DNS-03 投影  D-NODE-01 节点|协议  D-TRANS-01 tuning|uTLS  D-SUB-01 订阅
D-GROUP-01 组选择|健康  D-OFFLOAD-01 offload|sockmap  D-RELOAD-01 reload|挂起|suspend
D-CFG-01 parser|includes|默认值  D-API-01 管理接口|Bearer  D-OBS-01 流量|连接|debug
D-CLI-01 CLI|工具  D-UNSUP-01 不支持
P-HOST-01 运行代|签名|发布者  P-LIFE-01 退役|publish|quarantine|已隔离
A-REQ-01 HTTP 交换|Exchange|处理链  A-TLS-01 终结|验证方向|CA 材料  A-TRAFFIC-01 承载预算|探测
A-PROTO-01 协议会话  A-CRYPTO-01 STARTTLS|QUIC|升级  A-LIFE-01 工作单位|快照
A-APP-01 业务|主体|账目  A-ASSIST-01 协作任务|执行授权|MCP|Agent
```

**这个口径对词表极其敏感**：把它换成"能力名称自动分词、任一词命中"的另一版，结果会从 38 变成 **40**；换成"全部词都要命中"，结果降到 **1**。**2–37 个点的浮动**完全由口径决定——所以这类指标**不能单独作为覆盖率使用**，只能作为"哪些能力完全没被提及"的粗筛。真正逐条的判定在 §4 的 `落点判定` 列。

**没有争议的结论：缺的不是细节，是整块能力域。** 用口径 C 也未命中的 **24** 条是：`L-WAN-02`、`L-LAN-05`、`L-LAN-06`、`L-IP6-01`、`L-WIFI-01`、`L-FW-01`、`L-BPF-01`、`L-TPROXY-01`、`L-DOCKER-01`、`L-GEO-01`、`L-DDNS-01`、`L-GW-01`、`L-OBS-01`、`D-HOOK-01`、`D-NS-01`、`D-MARK-01`、`D-RULE-01`、`D-DNS-02`、`D-TRANS-01`、`D-OFFLOAD-01`、`D-RELOAD-01`、`D-CFG-01`、`D-API-01`、`D-CLI-01`。这和"路由、防火墙、NAT、WiFi、IPv6/RA、Docker、Geo、DDNS、反向代理、规则语言、A-* 协议族、MCP/Agent 全缺"是同一件事。

> **纠正一处上一轮遗留的错误归因**：`L-CERT-01`（ACME/证书）并非全缺——06 屏有「CA 材料 / 根 CA / 中间 CA / ACME 账户 / 最近签发」区块（`certificate` 词命中）。缺的是**签发/续期/撤销的操作面**与**材料状态与签发操作分离**的表达（[design.md §3](../design.md#L116)、[management §2](../models/management/design.md#L63)）。同理 `L-OPS-01` 在 08 屏有「备份 / 导入 / schema 迁移」三行，缺的是**执行面与 `persisted_for_boot` 语义**（[management §4.2](../models/management/design.md#L107-L111)）。

---

## 1. 产品形态决定 UI 形态

在决定页面之前，先把原始文档里决定 UI 结构的硬事实列出来。

| 事实 | 出处 | 对 UI 的直接含义 |
| --- | --- | --- |
| 统一产品由**多个自治模型**协作，各有身份、规则、生命周期，通过显式 interface 连接 | [design.md §1](../design.md#L5-L7) | UI 不能设计一个"全局对象"，每个列表的行身份来自各自模型 |
| 有 **12 个模型**：网络、DNS、出站、协议、TLS、HTTP、应用、扩展、资源、管理、诊断、协作 | [GLOSSARY-MAP `模型与术语`](../../GLOSSARY-MAP.md#L7-L20)；`docs/models/` 下 12 个目录 | v0.8.0 的导航按 12 个任务域组织，模型只作能力归属与能力详情维度（旧「两套视图」见 §3，已撤销） |
| 每个能力同时维护**五个视图**：desired / effective / applied / actual / operation，不许压成一个布尔值 | [runtime-composition §3](../runtime-composition.md#L60-L68) | **不能**直接等同 spec/status，见 §2 |
| 所有能力可**热重组**：`enable → disable → enable` 在同一进程内完成；`restart`/`import_on_boot` 不达标 | [runtime-composition §1](../runtime-composition.md#L12)；[requirements §全能力开关](../requirements.md#L128) | UI 必须能表达"正在重组的中间态"，且不能把重启当开关 |
| 能力有稳定 ID（`loimi.dns.resolve.v1` 形式）+ `scope`；module 是一等目标 | [runtime-composition §2](../runtime-composition.md#L17) | 每行都必须能显示 ID 与 scope |
| 外部 provider 可显式接管角色；**选中 ≠ 已接管**；交接须观察真实 ready | [runtime-composition §4](../runtime-composition.md#L100-L113) | 需要"角色交接"这个专门界面 |
| 发现 foreign writer/资源时**显式失败并报告冲突**，不自动抢占 | [runtime-composition §1](../runtime-composition.md#L9)；`available/claimed/foreign/conflict/drift/recovery` 六态见 [§4](../runtime-composition.md#L99) | 需要 conflict 状态与其处置流 |
| 控制面自恢复：必须保留至少一个可写配置入口，`plan` 会拒绝停用最后一个 | [runtime-composition §3「控制面可恢复性」](../runtime-composition.md#L72-L74) | UI 自身是可被锁死的前提，需显式提示 |
| **祖先禁用优先**：关闭 module 是对其所有 capability 的祖先级 desired，子项不能以 `enabled` 覆盖 | [runtime-composition §3](../runtime-composition.md#L70) | 列表必须能显示"子项 desired=enabled 但被祖先压制"，且这不是 4 个状态的任何一种 |
| 普通设备**无需安装 CA**；"信赖网络"只是 TLS 讨论中的客户端集合，不是设备类型 | [model-map §2](../model-map.md#L35-L43) | 设备列表不能有 Trusted/Ordinary 分类 |
| 同设备不同应用可有不同信任库；TLS 有**四个验证方向** | [model-map §2](../model-map.md#L39-L41) | 信任关系是"应用×CA×方向"的，不是设备的，也不是一个布尔 |
| 五类启动结果分报：response_build / address_reply / boot_decision / delivery_attempt / client_execution | [design.md §2「DHCP 启动协调的 seam」](../design.md#L61)；[model-map §3 组合路径 4](../model-map.md#L115) | 启动链需要逐阶段可见 |
| 权威 DNS 与转发 DNS 是**独立运行职能**，不共享 `CacheIdentity` | [capability-matrix L-DNS-04](../capability-matrix.md#L50)；[dns design F21](../models/dns/design.md#L88) | DNS 界面要区分"转发"与"权威"两类区 |
| 配置来源分层：内置默认 → bundle → 本地基础 → 用户 overlay，每层带 revision | [runtime-composition §2「配置层与覆盖」](../runtime-composition.md#L54-L56) | 每个有效值要能回答"它来自哪一层" |
| **masked secret 只保留引用**，不作为真实值写回 | [runtime-composition §2](../runtime-composition.md#L58)；[management §3](../models/management/design.md#L84) | 秘密字段的 UI 必须区分"引用"与"值" |
| 全部 loimi 源码为 Rust，**含 UI** | [requirements §已确认的实现约束](../requirements.md#L164)；[design.md §9](../design.md#L232)；[ROADMAP §2](../../ROADMAP.md#L22) | 组件与状态模型按易实现设计，不复制上游 TS 产品源码 |

---

## 2. 声明式系统类比：它的边界在哪里

> **定位纠正。** 本节是**给设计者看的框架说明**，用它决定"哪些信息该常驻、哪些该收进详情"。它**不是**要塞进每一屏的 UI 文案，也不是要教用户理解 loimi 宇宙观的产品叙事。用户已明确：这类实践取舍属于**边界声明**，默认用户理解，计划用单独文档深入浅出地介绍（该文档尚未创建——见 §7）。

### 2.1 为什么这个类比成立

loimi 的五视图不是"诚实哲学"的修辞，它就是一个**声明式配置系统**的标准形态：意图（desired）与观察（actual）分离，中间要过解析（effective）与发布确认（applied），每次变更有独立账本（operation）。这与 Kubernetes 的 spec/status 同构，因此设计可以复用成熟惯例，而不必为每个状态发明一套解释。

### 2.2 映射表（修正版）

| loimi 概念 | K8s 近似 | **类比在哪里断裂（不可照着 K8s 设计）** | UI 含义 |
| --- | --- | --- | --- |
| `desired` | `spec` | — | 用户写的意图；改了立即显示新值，标"未生效" |
| `effective` | **不等同于"准入后的 spec"** | K8s 的准入只做默认值填充与策略校验，产出仍是**一份**对象。loimi 的 effective 是**多个 owner 各自校验后求解出的组合结果**（[§3 L64-66](../runtime-composition.md#L64-L66)），没有单一写者能给出全局 effective | 显示"**各 owner 分别**会把这件事执行成什么"；一个 effective 值必须能追到 owner，不能显示成一个全局结论 |
| `applied` | **不是** `observedGeneration` 追上前的 status | K8s 里 `applied` 与 `actual` 是同一 controller 的先后两跳。loimi 的 applied 是"**owner 已确认发布的运行计划**"，且**明确写着「尚未证明全部资源观察一致」**（[§3 L66-67](../runtime-composition.md#L66)）。它是一份**已发布的计划快照**，不是 status 的一部分 | applied 需要显示为"已发布计划 + revision"，可与 actual **并列不一致**；它有一个 K8s 没有的第三种形态：**计划已发布但 owner 声明该资源不可观察**，此时 applied 有值、actual 是 `unknown`，两者都不是错误 |
| `actual` | `status` 的实测字段 | K8s 的 status 由单一 controller 写。loimi 的 actual 只能由**所属 owner 的观察证据**确认，跨模型不可代填（[§2 inspect](../runtime-composition.md#L52)） | 只能由观察证据写，不可推测；不同 owner 的 actual 不可相加 |
| `operation` | Job / Events | **最大的一处失真**。K8s 的 Job 是被 spec 管理的对象。loimi 的 operation 是**在首个副作用前建立的独立账本**（[§2 apply](../runtime-composition.md#L46)），它记录不可逆点、补偿、`needs_recovery`，并且**不能由客户端超时或 404 推断"未执行"**（[§6 L128](../runtime-composition.md#L128)）。它不是 spec 的派生物 | operation 必须是**独立一级对象**，有独立 URL、独立保留期、独立查询入口；不能做成某一行下面的日志 |
| `plan` | dry-run + admission | K8s 的 dry-run 不承诺稍后可执行。loimi 的 plan 带**有效期**，外部状态或 revision 变化后必须重新 plan（[§2 L38](../runtime-composition.md#L38)） | 计划必须有"过期"状态，且过期不是失败 |
| `receipt` | `status.conditions` | conditions 是单一对象的字段集合。receipt 是**跨 owner 的结果向量**，含 `accepted/persisted/effective/applied/actual` 五段各自结果（[§2 L48](../runtime-composition.md#L48)） | 结果向量，不是布尔 |
| `unknown` | `Unknown` condition | **关键**：K8s 的 Unknown 是 condition 的一个值，会被 controller 重试覆盖。loimi 的 unknown 是**证据缺失的终态之一**，须由人决定下一步，且**不得自动重发非幂等动作**（[§6 L128](../runtime-composition.md#L128)） | 不等于失败，也不等于成功，且**不能靠等待自动收敛** |
| `needs_recovery` | 需要人工介入的 Degraded | K8s 里 Degraded 通常仍可自愈。loimi 的 `needs_recovery` 是"部分完成/结果不明"，**保留已知效果**，只有 owner 证明旧状态仍有效才可回退（[§6 L127](../runtime-composition.md#L127)） | 必须给下一步，且不可承诺回滚 |
| `foreign/conflict` | 资源被他人占用 | K8s 里冲突通常由 controller 重试解决。loimi **明确禁止自动抢占/detach/stop**，必须显式失败并等用户处置（[§1 L9](../runtime-composition.md#L9)） | 不抢占，只报告，且**没有"重试即可"这个出路** |
| `provider handoff` | 控制器移交 | **第二大失真**。K8s 没有"同一逻辑角色由外部自治程序承担"的等价物。loimi 的 handoff 是**两条独立路径**（loimi 停新工作并退休自己的对象；provider 以自己的接口确认接管/释放），且 **scope 是逐角色枚举的**——`roles: [pxe_boot]` 不隐含 lease/TFTP/HTTP artifact（[§4 L101](../runtime-composition.md#L101)、[§7 示例 L154](../runtime-composition.md#L154)） | 交接界面必须是**逐角色勾选 + 双向确认**，不是一个"移交"按钮 |
| （无 K8s 对应） | — | loimi 的 **owner 是多个自治模型**，不是单一 controller。没有 `observedGeneration` 那种"总体收敛指标"可看 | **禁止**设计一个"全局配置版本"或"整体健康度"指标（[model-map §4 L144](../model-map.md#L144)、[design.md §4](../design.md#L126)） |

### 2.3 由此得到的四条设计规则

类比成立的部分给便利，断裂的部分给约束：

1. **让滞后可见**——但只能按 owner 分别显示，不能合并成一个"同步状态"。
2. **让收敛可等**——等的是 operation 账本，不是某个 status 字段。
3. **让偏离可查**——偏离是"哪个 owner 的哪个视图与哪个其他视图不一致"，不是"对象不健康"。
4. **让失败有出路**——每个非正常状态有且只有一个主行动；`foreign/conflict` 与 `unknown` 的出路是"查证 + 人工决定"，不是"重试"。

### 2.4 本文提出的设计抽象（非文档原文）

下列概念是本文为设计需要提出的，**文档中没有对应术语**，实现时须作为设计抽象对待，不得反向写成产品术语，也不得据此改写任何模型文档：

- **〔推导〕"能力有 UI 落点"** —— 判定尺度见 §4 的 `落点判定` 列（四值：直接面 / 只读证据面 / 引用面 / 缺口）。这是本文操作化的指标，不是文档概念。
- **〔推导〕`foreign` 与 `conflict` 的区别** —— 文档把 `available/claimed/foreign/conflict/drift/recovery` 列为资源协调的六种报告态（[runtime-composition §4 L99](../runtime-composition.md#L99)、[resources §2.3](../models/resources/design.md#L75-L85)），但**没有处处区分 foreign（他人在写）与 conflict（两个 claim 相互排斥）**。UI 是否合并显示须另定，本文按"合并显示、详情区分"处理。
- **〔推导〕"两套视图"的具体切分** —— 见 §3，用户在原始要求中只给了原则（任务域 × 模型视角、隔离、有重叠），切分方式是本设计的选择。

除以上三项，§4 的"视图归属"列、§5 的"管理面"六分类均属**本文提出的设计抽象**，标注见各节。

---

## 3. 两套视图，隔离设计（v0.8.0 已撤销：A/B 双域不再是现行 IA）

> **v0.8.0 撤销**：本节及 §3.1–§3.4 的 A/B 双域（A 运维 / B 模型）切分、模式开关与 `?mode=` **不再是现行信息架构**。用户指令撤销了「表格优先 / 图形是第二编码」的框架，39 个视图成为唯一设计面；现行 IA 为 12 个域 + 门禁，见 [`information-architecture.md`](./information-architecture.md)。本节保留为**历史与领域论证**（为什么同一批能力既需要任务化入口、又需要能力目录与详情），其中仍有效的约束——同一对象状态词逐字一致、同一写路径、`operation` 独立一级对象、能力 ID 与 scope 可寻址——继续有效。

### 3.1 用户原话与它的三段含义

用户要求：**按运维任务域要做；严格的领域模型、模块视角的更细致视图集也要做；但分开两部分隔离，它们有重叠。**

这句话包含三个独立要求，缺一不可：

1. **两个都要做** —— 不是二选一，也不是"模型视图当前够了"。
2. **分开两部分隔离** —— 两种组织方式不能混在同一个导航树里；混在一起会让用户不知道自己在问"我要做什么"还是"这是什么"。
3. **它们有重叠** —— 同一批能力、同一个对象会同时出现在两边。**重叠是要求，不是缺陷**；"隔离"绝不能实现为"去重"或"只在一侧存在"。

**最常见的一种误读**（上一轮的教训）：把"隔离"读成"两套 IA 不得共享一级入口"，于是做成"两棵树抢侧栏"，结果重叠的部分被强行择一。正确的隔离对象是**导航路径**，不是**内容**。

### 3.2 两个心智

| | A. 运维视图（Operator） | B. 模型视图（Model / Module） |
| --- | --- | --- |
| 回答的问题 | 我要让某件事发生 / 为什么不工作 | 这个能力现在是什么状态、由谁拥有、卡在哪一段 |
| 组织依据 | 任务域（接入、解析、分流、信任、运行时…） | 12 个自治模型 + 62 个能力 ID + 稳定 capability ID |
| 行身份 | 用户能命名的对象（设备、视图、节点、规则…） | `CompositionTarget { kind, id, scope }` |
| 变更入口 | 面向任务的表单与向导 | 面向能力的 `describe → plan → apply → inspect` |
| 保真度 | 收敛：结论 + 一个行动 | 展开：五视图、各 owner revision、依赖图、claim |
| 默认在场的解释 | 无（解释性内容不进驻） | 允许密集，但仍不写哲学宣言 |
| 典型用户 | 管网络的人 | 写插件的人、排查疑难的人、审设计的人 |
| 布局 | 常规页面 | 密集工作台 |

### 3.3 "隔离"与"重叠"如何并存

**隔离的对象（必须分开）**：

- **导航路径**：两套视图各有自己的树，**不在同一棵树里混排版块**。A 的树按任务域，B 的树按模型→能力。
- **默认时间观**：A 默认"现在要我做什么"（待处置 → 一个行动）；B 默认"这段能力的当前画像"（五视图 + 依赖 + claim）。

**允许重叠、且必须重叠的对象**：

- **同一个对象**（一个 LAN 视图、一个出口节点、一条能力）在两套视图里都能被找到；
- **同一批能力 ID**——62 个 ID 在 A 的某些行上出现，在 B 里是主键；
- **同一个 operation**——A 里是"刚才那次变更卡住了"，B 里是"这个能力最近一次 apply 的账本"。

**实现重叠的机制（三条，缺一即变成"两张皮"）**：

1. **稳定 URL + 双向深链**：每个对象、每条能力在两套视图里各有稳定地址，可互跳；跨过去的落点必须**保持同一对象上下文**，不是跳回列表。
2. **共享设计令牌与组件**：两套视图用同一套色板、字阶、状态词表。重叠对象的**状态词必须一字不差**——同一能力在 A 显示"交接中"，在 B 不得显示"Handing off"。
3. **共享数据合同**：两边读同一个 seam（[runtime-composition §2](../runtime-composition.md#L17)：HTTP/CLI/UI/MCP adapter 穿过同一管理 seam），不允许一侧自己拼接状态。

**显式的模式切换，而不是并存的入口**：

- 顶层一个显式开关；当前所在模式在顶栏可见；切换后停留在**对应对象**上（若该对象在另一侧存在），否则落在该侧默认页并说明。
- 开关状态可深链（带进 URL），可被运维视图的"查看模型视角"按钮携带上下文触发。

**两处硬禁止**（避免互相污染）：

- **A 里禁止**把模型术语做成导航项（不能有一个叫"资源协调"的侧栏组）；模型名可作为**行的归属列**或详情里的 owner 标签出现。
- **B 里禁止**用任务化措辞掩盖能力 ID 与 scope（不能把 `L-DNS-05` 显示成"开启域名安全"而不给 ID）。

### 3.4 两套视图的能力关系：B 是 A 的超集（用户已定）

**用户裁定（2026-12-04）：「两套视图的功能是重叠的，包括它们能做的修改和状态显示都是同一套。但后者可能是前者的超集。」**

这条裁定回答了初版遗留的未决项（"两侧编辑能力是否重叠"），并给出明确的结构：

| 维度 | A 运维视图 | B 模型视图 | 关系 |
| --- | --- | --- | --- |
| **状态显示** | 显示同一批状态 | 显示同一批状态 | **完全同一套**——同一数据源、同一状态词表、同一时间戳。不允许"两边对同一件事显示不同结论" |
| **修改能力** | 能改的对象与操作 | **不劣于** A，通常更多 | A 的每个操作在 B 都有等价入口；B 额外暴露 A 为了简洁而收敛掉的操作（直接改某 owner 的 config、单 capability 级 switch、plan 级操作） |
| **对象覆盖** | 任务域涉及的对象 | **可能更广**——所有 `CompositionTarget`，含 A 未涉及的能力 | B ⊇ A |
| **保真度（呈现深度）** | 收敛：结论 + 一个行动 | 展开：完整五视图、依赖、claim、revision | B 更深，但**深度是呈现选项，不是权限差异** |

**这意味着三条实现约束**：

1. **同一写路径**。两套视图的每个修改都进入同一个 `plan → apply` 与同一 operation 账本。A 的"向导"只是预先填好 plan 的表单外壳，不产生第二条写路径。A 能做而 B 不能做的事**不存在**。
2. **A 的功能是 B 的子集，逐项可验证**。实施时须能回答："A 的这个按钮，在 B 里走哪条路径？"若有 A 独有操作，则 B 的设计有缺口，须补。
3. **B 的多余能力不是"高级模式"特权**，而是 A 为了任务导向而**主动收敛**的部分。收敛是可解释的省事，不是隐藏权限。

**因此"隔离"的确切范围收窄为**：

- 隔离的是**导航路径与默认视角**（A 按任务域、B 按模型/能力）；
- 隔离的**不是**能力集——B 覆盖 A 的全部能力；
- 共享的是**数据、状态词、写路径、operation 账本**——即三层机制（§3.3）。

**一处仍需注意**：B 虽然能力上 ⊇ A，但**不等于**"B 可以替代 A"。A 的价值是让用户不必先学会模型划分；B 的价值是完整的可寻址性与可审计性。两者是同一系统的两种入口密度，不是主次关系。

**因此编辑界面的形态可以不同、语义必须相同**：A 可以是"给设备固定地址"一个预填表单；B 可以是"编辑 `loimi.dhcp.lease.v4` 在 `lan0` 的 desired 与 config"。两者产出同一个候选、进同一个账本、显示同一组状态词。

---

## 4. 完整范畴总账（62 个固定能力 ID）

下表把每个 ID 落到具体的管理面上，并给出**落点判定**（本文设计抽象，见 §2.4）与**视图归属**（本文设计抽象）。

**`落点判定` 四值，必须可复现**：

| 值 | 含义 | 判据 |
| --- | --- | --- |
| **直接面** | 该能力自己拥有可写对象 | 需要至少一个表单/编辑器 + 一个 plan 结果 |
| **只读证据面** | 能力本身不可编辑（内核/外部资源/参考程序事实），但必须能看到观察结果与失败 | 只需列表 + 详情 + 证据链，无写入动作 |
| **引用面** | 能力不独立成页，在其它能力的面里作为列/标签/选项出现 | 无独立 URL 也可接受 |
| **缺口** | 文档明确该能力不可用或未实现，UI 只许显示"无此能力 + 原因" | 必须是显式状态，不许隐藏 |

**`视图归属`** 记作 `A <任务域> · B <模型>`。

### 4.1 L- 系列（Landscape 参考面，31 个）

| ID | 能力 | 管理面 | 落点判定 | 视图归属 |
| --- | --- | --- | --- | --- |
| L-NET-01 | 接口 / bridge / zone | 接口列表、接口详情、bridge 成员、zone 归属 | 直接面 | A 接入 · B 网络模型 |
| L-NET-02 | VLAN / overlay | VLAN 子接口、overlay 接口 | **缺口**（矩阵为 `U`：[矩阵 L36](../capability-matrix.md#L36)；[design.md §9 L234](../design.md#L234)「VLAN/overlay 完整管理范围仍待证实」） | A 接入 · B 网络模型 |
| L-WAN-01 | WAN link / 地址 / health | WAN 链路列表、地址配置、健康检查、`runtime-status` | 直接面 | A 接入 · B 网络模型 |
| L-WAN-02 | PPPoE / pppd | PPPoE 配置（凭据、AC、MRU、echo、redial）、native/pppd 选择 | 直接面 | A 接入 · B 网络模型 |
| L-LAN-01 | DHCPv4 / LAN devices | 地址池、租约表、静态登记、设备目录、options | 直接面 | A 接入 · B 网络模型 |
| L-LAN-02 | DHCP boot / PXE / iPXE | 启动策略、PXE 菜单、iPXE 脚本、五阶段结果 | 直接面 | A 接入 · B 网络模型 |
| L-LAN-03 | DHCP relay / ProxyDHCP | relay 配置、split relay、ProxyDHCP 角色、giaddr/option82 视图 | 直接面 | A 接入 · B 网络模型 |
| L-LAN-04 | TFTP / network boot delivery | TFTP 根与访问限制、交付记录、**分阶段失败原因**、协商后实际值 | 直接面 | A 接入 · B 网络模型 |
| L-LAN-05 | DHCP 租约持久化与恢复 | 租约文件、容量上限、`leasefile-ro` 所有权转移、DUID、恢复状态 | 直接面 | A 接入 · B 网络模型 |
| L-LAN-06 | DHCP 事件与脚本钩子 | 事件订阅、字段清单、事件流 | 直接面 | A 接入 · B 网络模型 |
| L-IP6-01 | PD / RA / DHCPv6 | 前缀组、RA 参数、DHCPv6 模式、寿命、renumber | 直接面 | A 接入 · B 网络模型 |
| L-WIFI-01 | WiFi | WiFi 配置、AP/接口模式 | 直接面 | A 接入 · B 网络模型 |
| L-DNS-01 | 隔离 resolver / cache / listener | 解析视图、监听器、缓存、TTL、上游 transport | 直接面 | A 解析 · B DNS 模型 |
| L-DNS-02 | DNS rule / redirect / facts | 规则、重定向、答案贡献、路由投影 | 直接面 | A 解析 · B DNS 模型 |
| L-DNS-03 | LAN hostname / mDNS | 本地名、hosts 导入、mDNS 发现范围 | 直接面 | A 解析 · B DNS 模型 |
| L-DNS-04 | 权威服务与 AXFR | 权威区、SOA、AXFR 准入、**未授权必须显式 REFUSED** | 直接面 | A 解析 · B DNS 模型 |
| L-DNS-05 | DNSSEC 验证（可选运行职能） | 四态可查：compiled / configured / available / last_result | 直接面 | A 解析 · B DNS 模型 |
| L-DNS-06 | EDNS 客户端元数据改写（隐私/信任边界） | add-mac / add-subnet / add-cpe-id / strip-* 策略 + **缓存影响** | 直接面 | A 解析 · B DNS 模型 |
| L-ROUTE-01 | policy-flow / route | 策略流组、mark、目标规则、路由 trace | 直接面 | A 分流 · B 转发模型 |
| L-FW-01 | firewall / MSS | 防火墙规则、黑名单、MSS 钳制 | 直接面 | A 分流 · B 转发模型 |
| L-NAT-01 | NAT4 / NAT6 / static mappings | NAT 配置、静态映射、批量、冲突检测 | 直接面 | A 分流 · B 转发模型 |
| L-BPF-01 | runtime / maps / TC / XDP | eBPF runtime 状态、map 列表、挂载点、XDP 模式 | 只读证据面 | A 运行时 · B 数据面模型 |
| L-TPROXY-01 | 容器 TProxy / route-mode handoff | TProxy 模式、mark、flow port、route-mode 交接 | 直接面 | A 分流 · B 数据面模型 |
| L-DOCKER-01 | Docker管理 / 注册 | 容器列表、镜像、网络、run/start/stop/remove、注册状态 | 直接面 | A 系统 · B 集成模型 |
| L-GEO-01 | geo pipeline | IP/site 数据源、raw/snapshot 版本、fetch/build/apply 三段、refresh/cancel、lookup | 直接面 | A 分流 · B 规则数据模型 |
| L-DDNS-01 | DDNS / provider profiles | DDNS 任务、**逐 record/family** 期望与观察、地址来源、provider 凭据（masked）、sync 状态 | 直接面 | A 系统 · B 集成模型 |
| L-CERT-01 | ACME / certs | 账户、证书列表、签发/续期/撤销、**材料状态与签发操作分离** | 直接面 | A 信任 · B TLS 模型 |
| L-GW-01 | HTTP(S) reverse proxy | 监听器、规则、后端、streaming/WS | 直接面 | A 分流 · B HTTP 模型 |
| L-OBS-01 | metrics / diagnostics | 指标模式（off/memory/persistent）、保留期、图表、历史 | 直接面 | A 观测 · B 诊断模型 |
| L-OPS-01 | config / backup / DB / time | 配置导入导出、备份恢复、DB migration、NTP/时区 | 直接面 | A 系统 · B 管理模型 |
| L-UI-01 | auth / UI / WebSockets | 登录、会话、认证方式、WebSocket 任务、PTY、dump | 直接面 | A 系统（全站） · B 管理模型 |

### 4.2 D- 系列（dae 参考面，21 个）

| ID | 能力 | 管理面 | 落点判定 | 视图归属 |
| --- | --- | --- | --- | --- |
| D-CAP-01 | LAN / host TCP+UDP capture | 捕获开关、接口范围、host/LAN 模式 | 直接面 | A 分流 · B 数据面模型 |
| D-HOOK-01 | TCX / classic / cgroup | 挂载点列表、backend 选择、attach 状态 | 直接面 | A 运行时 · B 数据面模型 |
| D-NS-01 | namespace / Netkit / veth | 命名空间、设备类型选择 | 直接面 | A 运行时 · B 数据面模型 |
| D-PATH-01 | direct / proxy / return binding | 路径绑定、回程配置 | 直接面 | A 分流 · B 转发模型 |
| D-MARK-01 | marks / state ABI | mark 布局、状态 ABI 版本 | 只读证据面 | A 运行时 · B 数据面模型 |
| D-RULE-01 | rule language / kernel-user agreement | 规则语言编辑器、校验诊断、编译产物 | 直接面 | A 分流 · B 规则模型 |
| D-SNIFF-01 | TLS/HTTP/QUIC metadata | 嗅探范围、元数据提取结果 | 直接面 | A 观测 · B 协议模型 |
| D-DNS-01 | intercept / bind / transport | DNS 拦截、绑定、transport 选择 | 直接面 | A 解析 · B DNS 模型 |
| D-DNS-02 | DNS rules / cache / bootstrap | DNS 规则、缓存、bootstrap | 直接面 | A 解析 · B DNS 模型 |
| D-DNS-03 | domain routing projection | 域名路由投影（**与答案贡献分列**） | 只读证据面 | A 解析 · B DNS 模型 |
| D-NODE-01 | protocols / chains | 节点列表、协议、链式组合 | 直接面 | A 出站 · B 出口模型 |
| D-TRANS-01 | transport tuning | 传输参数、tuning | 直接面 | A 出站 · B 出口模型 |
| D-SUB-01 | subscription / provider | 订阅、provider 来源、刷新 | 直接面 | A 出站 · B 出口模型 |
| D-GROUP-01 | filters / selection / health | 分组、筛选、选择、健康矩阵 | 直接面 | A 出站 · B 出口模型 |
| D-OFFLOAD-01 | optional TCP sockmap | offload 开关（默认关）、命中状态 | 直接面 | A 运行时 · B 数据面模型 |
| D-RELOAD-01 | reload / suspend / resume | 重载、挂起、恢复、暂停范围 | 直接面 | A 运行时 · B 管理模型 |
| D-CFG-01 | parser / includes / defaults / validation | 配置解析、包含、默认值、校验诊断 | 直接面 | A 系统 · B 管理模型 |
| D-API-01 | native management / UI / auth | 原生管理接口、认证（与 L-UI-01 共用面） | 直接面 | A 系统 · B 管理模型 |
| D-OBS-01 | traffic / flow / DNS / debug | 流量、流、DNS、debug 观测 | 只读证据面 | A 观测 · B 诊断模型 |
| D-CLI-01 | operations / tooling | 操作记录、工具入口 | 只读证据面 | A 系统 · B 管理模型 |
| D-UNSUP-01 | explicit unsupported | 明确不支持清单（**必须可见，不得隐藏**） | 缺口（表格化展示） | A 系统 · B 管理模型 |

### 4.3 P- 系列（插件运行时，2 个）

| ID | 能力 | 管理面 | 落点判定 | 视图归属 |
| --- | --- | --- | --- | --- |
| P-HOST-01 | runtime / interface / 签名 | 扩展宿主、ABI、签名验证、租约 | 直接面 | A 运行时 · B 扩展模型 |
| P-LIFE-01 | 动态替换 | 运行代、prepare/publish/retire、quarantine | 直接面 | A 运行时 · B 扩展模型 |

### 4.4 A- 系列（新增应用与协作面，8 个）

| ID | 能力 | 管理面 | 落点判定 | 视图归属 |
| --- | --- | --- | --- | --- |
| A-REQ-01 | HTTP 请求级 TLS/提取/改写/出口 | HTTP 交换列表、处理链、Attempt | 直接面 | A 流量 · B HTTP 模型 |
| A-TLS-01 | CA 信任子集与终结选择 | 信任关系（应用×CA）、终结范围、**四方向**握手结果 | 直接面 | A 信任 · B TLS 模型 |
| A-TRAFFIC-01 | 任意承载接入与有界分派 | 入口能力、分派结果、探测预算 | 直接面 | A 流量 · B 协议模型 |
| A-PROTO-01 | 协议专属识别、路由与改写 | 协议会话、识别证据、处理快照 | 直接面 | A 流量 · B 协议模型 |
| A-CRYPTO-01 | 合法升级与可选加密处理 | 升级点、DTLS/QUIC 组合、交接点 | 直接面 | A 流量 · B 协议模型 |
| A-LIFE-01 | 各协议处理版本与工作单位 | 工作单位、处理版本、静默点 | 只读证据面 | A 运行时 · B 协议模型 |
| A-APP-01 | HTTP 之外的真实应用闭环 | 应用列表、业务主体、绑定、账目 | 直接面 | A 应用 · B 应用模型 |
| A-ASSIST-01 | MCP 与 Agent 智能协作 | 协作任务、行动提案、授权、制作工坊、runbook | 直接面 | A 协作 · B 协作模型 |

---

## 5. 管理面分类（UI 的原子单元；v0.8.0 已撤销「表格优先 / 不值得重型可视化」结论）

〔本文提出的设计抽象，非文档原文〕

> **v0.8.0 撤销**：本节旧结论「62 条里 39 条是列表-详情，说明组件库的重心不在花式可视化，而在高密度的可筛选表格 + 统一的详情抽屉 + 统一的状态列；图形/矩阵类合计只有 9 条，不值得为它们做重型可视化框架」**整体撤销**。现行规则：**结构、趋势、分布、关系、异常用图表/拓扑/时间线/矩阵/栅格（Canvas 2D / WebGL2）呈现，不以表格为默认呈现**；表格只在逐行逐列精确查值或字段对比时使用；精确值一步可达（数据表/抽屉/浮层）；图形须比表格多给可判读洞察；缺口与未观察显式（见 [`information-architecture.md`](./information-architecture.md) §5、[`webui-redesign.md`](./webui-redesign.md)）。下面的 6 类**仅作为能力的主呈现形态分类**保留，不再推出「表格优先」的组件库结论；每类的新图表优先映射见 §5.1。

62 个能力落到 **6 类管理面，每类数量合计 = 62**（单一归属，不重复计数）。每类的 UI 形态不同，这决定了组件库的构成。

| 面 | 定义 | 主要控件 | 数量 | 成员（可逐一核对） |
| --- | --- | --- | ---: | --- |
| **列表-详情** | 有多个同类实例，需要检索、筛选、批量操作 | 表格、筛选器、详情抽屉 | **39** | L-NET-02、L-WAN-01、L-WAN-02、L-LAN-01、L-LAN-02、L-LAN-03、L-LAN-04、L-LAN-05、L-WIFI-01、L-DNS-01、L-DNS-02、L-DNS-03、L-DNS-04、L-DNS-05、L-DNS-06、L-ROUTE-01、L-FW-01、L-NAT-01、L-DOCKER-01、L-GEO-01、L-DDNS-01、L-CERT-01、L-GW-01、D-PATH-01、D-SNIFF-01、D-DNS-01、D-DNS-02、D-DNS-03、D-NODE-01、D-TRANS-01、D-SUB-01、D-UNSUP-01、P-HOST-01、A-REQ-01、A-TLS-01、A-TRAFFIC-01、A-PROTO-01、A-APP-01、A-ASSIST-01 |
| **单例配置** | 全局唯一（或按 scope 唯一），只有一份配置 | 分组表单、校验反馈 | **6** | L-TPROXY-01、L-OPS-01、L-UI-01、D-CAP-01、D-OFFLOAD-01、D-API-01 |
| **拓扑/图** | 关系是主要信息（接口、链路、挂载点、交接路径） | 图、节点、连线、状态叠加 | **5** | L-NET-01、L-BPF-01、D-HOOK-01、D-NS-01、A-CRYPTO-01 |
| **矩阵/多维状态** | 二维以上状态组合（健康按节点×用途×地址族；寿命按前缀×客户端） | 矩阵表、色块网格 | **4** | L-IP6-01、D-MARK-01、D-GROUP-01、A-LIFE-01 |
| **流/时间轴** | 事件、操作、交付记录是有序的 | 时间线、虚拟滚动 | **6** | L-LAN-06、L-OBS-01、D-RELOAD-01、D-OBS-01、D-CLI-01、P-LIFE-01 |
| **编辑器** | 需要写结构化文本（规则语言、配置文本） | 代码编辑器、诊断面板 | **2** | D-RULE-01、D-CFG-01 |
| **合计** | | | **62** | |

**上一版的问题（已修正）**：上一版给的是 `~35 + ~8 + ~4 + ~4 + ~5 + ~3 = 59`，既不是 62，也没有成员清单可核对。本版改为**单一归属 + 逐条列名**，合计严格为 62。

**单一归属是本文的选择，不是文档要求。** 事实上多数能力会**同时**用到两类面（例如 L-LAN-02 既是列表也是流：启动决策表 + 五段结果轴）。上表记的是**主面**（决定该能力的主要组件形态）；次面在实现时另记，不参与计数。

**数量分布的含义（v0.8.0 改判）**：62 条里 39 条仍以列表/集合为入口，但这**不推出**「组件库重心在表格」；现行组件库重心是**图表/拓扑/时间线/矩阵 + 状态字形 + 证据徽标 + 抽屉/对话框**，表格只承担逐行逐列查值与字段对比。图形/矩阵类合计 9 条这一旧计数也不再作为「不值得做可视化」的依据：62 个能力中的结构、趋势、分布、关系、异常都由图表承载（如 §5.1），缺口能力以设计态蓝图呈现（标 `示意（非事实）`），不伪造运行数据。

### 5.1 v0.8.0 的 6 类呈现映射（图表优先）

| 主面类别 | 数量 | 旧组件重心 | v0.8.0 图表优先映射（示例） |
| --- | ---: | --- | --- |
| 列表-详情 | 39 | 高密度可筛选表格 + 详情抽屉 | 以**拓扑/矩阵/时间线/条图/热图 + 紧凑列表**承载集合；`DataTable` 只在查值/字段对比时出现；详情进抽屉 |
| 单例配置 | 6 | 分组表单 | 配置项用**状态链/矩阵/表单**；保存前给 plan 与不可逆点；写入口 <1024 具名禁用 |
| 拓扑/图 | 5 | 拓扑图 P2 | `TopologyGraph`（Canvas 2D，分层布局，键盘选择，数据表）；接口、挂载点、交接路径、数据面关系 |
| 矩阵/多维状态 | 4 | 矩阵表 P1 | `Heatmap` / `MetricRaster`（WebGL2，失败回退 Canvas 2D）/ 矩阵格；健康按节点×用途×地址族、寿命按前缀×客户端 |
| 流/时间轴 | 6 | operation 时间线 | `Timeline` + 时序图（`TimeSeriesChart`，gap 断开不插值）+ SSE 实时读数；operation 账本仍独立一级对象 |
| 编辑器 | 2 | 代码编辑器 + 诊断 | 结构化编辑 + 诊断列表；写路径走 `plan → apply`；不做纯表格 |

**映射不是能力清单的替代**：每个能力的落点、视图与后端端点见 [`capability-ledger.md`](./capability-ledger.md)；`view-design.md` 给出 39 个视图的 3–5 个操作者问题与首屏键。

---

## 6. UI 必须表达的硬约束（从原始文档补录）

上一版遗漏了一整类内容：**文档里已裁定、且会直接改变界面形态的硬约束**。它们不是"细节"，每一条都决定某个控件能不能做、某个状态能不能合并。以下按能力分组，每条给出出处；凡文档标注为有意偏离参考的，UI 不得按参考行为设计。

### 6.1 控制面与配置层

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **不能停用最后一个可写配置入口**：`plan` 必须拒绝停用最后一个此类入口，即使目标是可热停用的 HTTP adapter 或 watcher | [runtime-composition §3 L72-74](../runtime-composition.md#L72-L74)；[requirements L135](../requirements.md#L135) | 该能力行**必须**有一个"停用会导致自锁"的显式状态；拒绝需给出替代入口的启用路径，不能只报错 |
| **祖先禁用压制子项**：module 关闭时子项不能以 `enabled` 覆盖；祖先禁用期间仍可保存子项意图但不得激活 | [runtime-composition §3 L70](../runtime-composition.md#L70) | 需要第五个"已保存但被祖先压制"的表达，它既不是 disabled 也不是 enabled |
| **配置来源四层 + 每层 revision**：内置默认 → bundle → 本地基础 → 用户 overlay；写入必须选定可写 overlay，删除上层后显示下层值 | [runtime-composition §2 L54-56](../runtime-composition.md#L54-L56) | 每个有效值要能回答"来自哪一层"；"删除"不等于"删除能力或业务数据" |
| **masked secret 只存引用**：不得把 masked 值当真实值写回 | [runtime-composition §2 L58](../runtime-composition.md#L58)；[management §3 L84](../models/management/design.md#L84) | 秘密字段的编辑控件必须区分"未设置/已设置(引用)/轮换中"，回写 masked 文本是禁止操作 |
| **同层重复目标 / 未知目标 / scope 歧义在副作用前拒绝** | [runtime-composition §2 L58](../runtime-composition.md#L58) | 编辑器需要"作用域歧义"这类预检错误，且错误必须指向具体行 |
| **operation 账本在首个副作用前建立**；客户端超时或 404 不能推断"未执行"；非幂等动作在 unknown 下不得自动重发 | [runtime-composition §2 L46](../runtime-composition.md#L46)、[§6 L128](../runtime-composition.md#L128)；[management §5 L136-140](../models/management/design.md#L136-L140) | unknown 状态必须给"先查询"的出路，且 UI 不得提供"重发"作为默认行动 |
| **幂等 key 绑定完整语义输入**：同 key 同输入返回同一 operation，异输入/异目标冲突 | [management §5 L138](../models/management/design.md#L138) | 用户重复提交必须被识别为"同一操作"，不是"又一次变更" |
| **restart_required / import_on_boot 不是合格热开关** | [runtime-composition §1 L12](../runtime-composition.md#L12)；[management §3 L89](../models/management/design.md#L89) | 这类结果必须标为**实现缺口**，不得显示为"已启用但有延迟" |

### 6.2 资源、provider 与交接

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **foreign 资源不自动抢占**：不自动 detach/stop，须显式失败并报告冲突 | [runtime-composition §1 L9](../runtime-composition.md#L9) | 冲突状态的唯一出路是"提交显式交接计划"，没有"强制接管"按钮 |
| **资源报告六态**：`available/claimed/foreign/conflict/drift/recovery` | [runtime-composition §4 L99](../runtime-composition.md#L99) | claim 详情必须能区分"被我自己占"/"被他人占"/"漂移" |
| **交接 scope 逐角色枚举**：`roles: [pxe_boot]` 不隐含 lease / TFTP listener / HTTP boot artifact | [runtime-composition §4 L101](../runtime-composition.md#L101)、[§7 L147-154](../runtime-composition.md#L154) | 交接界面必须逐角色勾选并逐项显示 ready/inspect 证据，不能一个总开关 |
| **provider 两种管理模式**：用户自行管理（loimi 只观察，不发命令）vs adapter 管理（需精确授权） | [runtime-composition §4 L105](../runtime-composition.md#L105) | 同一角色的两种模式下，可执行动作集合不同，UI 必须按模式变灰而非统一禁用 |
| **共享 provider 停用需精确 cascade 清单**；可选 consumer 只报 absent/degraded，不自动级联 | [runtime-composition §3 L86](../runtime-composition.md#L86) | 停用对话框必须列出受影响 consumer 且可逐项确认 |
| **一次 reload/restart 影响多个角色**：同一 provider instance 的操作须串行，每个受影响角色分别记 receipt | [runtime-composition §4 L107](../runtime-composition.md#L107) | 必须能预览"这次操作会打断哪些角色"，不能只显示目标角色 |
| **DNS 交接还须处理派生指向**：RA RDNSS/DNSSL、DHCPv6 option 23/24 的撤销或替换未完成前，handoff 不得成功 | [runtime-composition §4 L101](../runtime-composition.md#L101)；[model-map §3 L100](../model-map.md#L100) | 交接清单里必须有"派生通告"这一类，它的 ready 证据来自别的 owner |

### 6.3 DNS

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **stale 回复 TTL 必须 > 0**（RFC 8767 §4 MUST）；参考实现回 TTL=0 属有意修正 | [dns design F19 L84](../models/dns/design.md#L84)、[§2.4 L206](../models/dns/design.md#L206) | 缓存视图要能同时显示"stale 可用窗口"与"回复 TTL"，两个值不可合并 |
| **本地名 TTL 三态**：缺省 0 / 显式非零 / 显式 0，前两者与"永久"都不是一回事 | [dns design F20 L86](../models/dns/design.md#L86)；[model-map §3 L107](../model-map.md#L107) | 必须三态显示；"下游不缓存"不得渲染成"永久有效" |
| **DNSSEC 四态可查**：compiled / configured / available / last_result | [capability-matrix L-DNS-05 L51](../capability-matrix.md#L51) | 四个独立字段；"编译未含"与"配置未启"与"验证失败"是三种不同的事 |
| **AD 位不是验证证据**；权威侧 AD 无条件清零 | [capability-matrix L-DNS-04/05](../capability-matrix.md#L50-L51)；[dns design F21 L88](../models/dns/design.md#L88) | 握手/应答详情里 AD 只能作为原始字段展示，不能作为"已验证"徽标 |
| **未授权 AXFR 必须在本职能内显式 REFUSED**，不得落回转发（参考实现会泄漏给上游） | [capability-matrix L-DNS-04 L50](../capability-matrix.md#L50)；[dns design F21 L88](../models/dns/design.md#L88) | AXFR 尝试需单独记录并显示"已拒绝且无上游流量"，这是可观测的安全事件 |
| **EDNS 注入导致不缓存**：`add-mac`/`add-subnet` 注入后该查询不进缓存；`add-cpe-id` 不影响 | [capability-matrix L-DNS-06 L52](../capability-matrix.md#L52)；[dns design F19](../models/dns/design.md#L84) | EDNS 策略的配置页必须显示"本策略使哪些查询不可缓存"，性能代价要可见 |
| **策略空答 ≠ 上游 NODATA**：`PolicyEmpty` 必须与否定答案分开 | [dns design L168](../models/dns/design.md#L168) | 答案来源列必须有 `PolicyEmpty` 这一取值，且不得显示成 NODATA |
| **`ipv4only.arpa` A 必须有正常答案**；AAAA 区分无 DNS64 的 NODATA 与 DNS64 合成 | [requirements L82](../requirements.md#L82)；[capability-matrix L151](../capability-matrix.md#L151) | 特殊用途名需要独立的检查/回归入口，不能靠用户碰巧遇到 |
| **负缓存寿命取 `min(SOA TTL, SOA MINIMUM)`**，不能靠回放的 SOA RR TTL 判断 | [capability-matrix L-DNS-01 L47](../capability-matrix.md#L47) | 负缓存条目要显示"计算来源"，不只显示一个 TTL 数字 |

### 6.4 DHCP / 启动交付

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **纯 BOOTP 明确不支持，但不得静默丢弃**：须产出 `Reject(UnsupportedExchangeForm{Bootp})` 并记诊断 | [capability-matrix L166](../capability-matrix.md#L166)；[network design L119/L162](../models/network/design.md#L162)；NET-V21 [network design L298](../models/network/design.md#L298) | 这是"明确不支持"的**样板**：能力清单页要能看到它，启动决策表要能显示这类拒绝，且不得计为 DHCP 处理成功 |
| **TFTP 交付不得以服务端 `sent` 日志为成功依据**；`delivery_attempt.success` 只由端到端内容校验支撑，否则显式未知 | [network design L151](../models/network/design.md#L151) | 交付记录必须区分"服务端已发出"与"客户端已取得"；只有后者能出绿色 |
| **"无应答"必须是服务端侧显式状态**：并发超限、单端口失败在 RFC 1350 下客户端无法区分"丢弃"与"网络丢包" | [network design L151](../models/network/design.md#L151)；NET-V31 [L308](../models/network/design.md#L308) | 失败原因要按阶段分类（名字/路径、打开/权限、帧非法、读取、放弃、并发丢弃、TID 错），"无应答"是其中一类 |
| **选项协商记协商后实际值**，不是请求值（blksize/timeout/windowsize 都会被服务端改写） | [network design L137](../models/network/design.md#L137) | 交付详情须并列 configured / effective / 实际使用值 |
| **`--tftp-max=N` 实际服务 N+1 并发且超限静默丢弃**；容量不得按配置值显示 | [network design L124](../models/network/design.md#L124) | 容量字段必须 `configured` 与 `effective` 分列并带原因 |
| **租约与交付分账**：`leasefile-ro` 是把租约库所有权交给外部脚本，不是"只读文件"；"发租约"与"落盘"分开记账 | [network design L129](../models/network/design.md#L129)；[capability-matrix L-LAN-05 L43](../capability-matrix.md#L43) | 若提供等价能力必须换名，并在 UI 上写清所有权转移 |
| **`--lease-max` 耗尽：OFFER 照发、REQUEST 才 NAK** | [capability-matrix L-LAN-05 L43](../capability-matrix.md#L43) | 容量告警不得描述为"新客户端无法获得应答" |
| **relay+server 同接口实测双 OFFER**：`prepare` 必须返回 `Conflict`，不能把歧义推给客户端 | [network design L133](../models/network/design.md#L133)；[capability-matrix L-LAN-03 L41](../capability-matrix.md#L41) | 接口配置页要有角色冲突判定，且不能在保存后才报 |
| **ProxyDHCP 不拥有租约**；`--dhcp-proxy` 会改写 server-id，导致"用 server-id 区分谁应答"失效 | [capability-matrix L-LAN-03 L41](../capability-matrix.md#L41) | 应答归属须用来源地址/端口展示，不能只显示 server-id |
| **DHCPv6 启动选项须按 RFC 5970 单独核对**，不能套用 DHCPv4 的 66/67 语义 | [requirements L18](../requirements.md#L18) | 启动配置界面必须按地址族分栏，字段不可复用 |
| **DUID 由租约文件承载**，有该行时配置项被静默忽略 | [capability-matrix L-IP6-01 L45](../capability-matrix.md#L45) | DUID 显示须标注实际来源（文件行 vs 配置），冲突要显式告警 |
| **RA 的 RDNSS/DNSSL 寿命取接口 preferred lifetime**，与 RFC 8106 的 ≤2×MaxRtrAdvInterval 不同 | [capability-matrix L-IP6-01 L45](../capability-matrix.md#L45) | 寿命字段须标注来源与偏离原因 |

### 6.5 协议、TLS 与流量

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **四个 TLS 验证方向互不代用**：客户端→loimi、loimi→源站、loimi→出口节点、服务端→客户端 | [model-map §2 L41](../model-map.md#L41) | 信任关系必须是"方向 × 应用 × CA"三维，一维二维都是错的 |
| **未知/未配置信任不得触发试探**；不得显示"已检测到客户端信任" | [design.md §3 L112](../design.md#L112)；[model-map §2 L43](../model-map.md#L43) | 客户端信任状态的合法取值包含"不可观察"，且没有"立即探测"动作 |
| **终结范围撤销 ≠ 撤销网关接入**；配置不任意翻转在途连接 | [design.md §3 L120](../design.md#L120) | 关掉终结的确认框必须说明"在途连接按其合同处理" |
| **证书材料与签发操作分离**：Processing 不等于旧材料失效 | [design.md §3 L116](../design.md#L116)；[management §2 L63](../models/management/design.md#L63) | 证书列表必须有两列：当前可服务材料 / 进行中的签发操作 |
| **插件签名信任 ≠ TLS CA 信任 ≠ 管理认证 ≠ 应用凭证** | [model-map §2 L41](../model-map.md#L41)；[design.md §1 L15](../design.md#L15) | 四类信任不得在同一列表里混排，不得共用一个"可信"徽标 |
| **扩展运行代退役 ≠ consumer 停止新业务 ≠ 在途排空** | [runtime-composition §5 L120](../runtime-composition.md#L120)；[design.md §6 L165](../design.md#L165) | 运行代详情需要三个独立勾选状态，不能一个"已卸载" |
| **旧代未退出前不得卸载**；quarantined 不等于已清理 | [runtime-composition §6 L129](../runtime-composition.md#L129) | quarantine 状态必须显示"仍占用的资源" |
| **工作单位绑定协议状态**：新连接用新快照，旧连接保持旧快照；不得按 chunk/包换代 | [runtime-composition §2 L24](../runtime-composition.md#L24)、[§5 L121](../runtime-composition.md#L121) | 处理链版本变化必须能显示"当前在途单位各自用哪个版本"，不是一个"当前版本"字段 |
| **探测预算耗尽须保留已读内容并原样 relay** | [design.md §4 L135](../design.md#L135) | 未知协议会话要显示"已探测字节/上限"与后续去向 |
| **默认关闭仍属覆盖**：DNSSEC、EDNS 改写、TLS 终结、offload 不得因 loimi 接管而自动开启 | [runtime-composition §1 L10](../runtime-composition.md#L10)；[requirements L132](../requirements.md#L132) | 默认值与"能力是否存在"分开；"默认关"不得显示成"未实现" |
| **offload 故障回退不得算作 offload 通过**；在途转换需进度/引用证明 | [capability-matrix D-OFFLOAD-01 L87](../capability-matrix.md#L87) | offload 状态必须能表达"新流禁用 + 在途按连接合同结束"这种混合态 |

### 6.6 观测、诊断与协作

| 约束 | 出处 | UI 后果 |
| --- | --- | --- |
| **计数不是业务账目**；观察开销与 byte scope 须随数字标注 | [management §2 L65](../models/management/design.md#L65)；[design.md §7 L199](../design.md#L199) | 任何汇总数字必须带观察范围与时间窗，且不得出现跨协议相加的"总会话数" |
| **录制 ≠ 完整重放**：预算、截断、丢失与不完整收尾须可见 | [design.md §7 L199](../design.md#L199) | 录制条目的主状态里必须有"不完整封口"这一档 |
| **离线回放默认接入替身**，不向真实源站发送；在线重放是另一个明确操作 | [design.md §7 L201](../design.md#L201) | 回放入口必须区分"离线受控"与"在线"，默认前者 |
| **诊断关联不赋予同一性** | [GLOSSARY.md L13](../../GLOSSARY.md#L13)；[model-map §3 L61](../model-map.md#L61) | 关联视图必须写"这只是关联" |
| **Agent 文本不是完成证据**；低风险 envelope 不得扩大到生产高危动作 | [requirements §MCP L101](../requirements.md#L101)；[design.md §7 L189](../design.md#L189) | 协作任务必须有"证据来源"字段，且授权范围要显示具体动作集合 |
| **MCP 请求/进度/通知不替代领域 receipt** | [model-map §3 L62](../model-map.md#L62) | 任务进度条不能代替 operation 结果 |

### 6.7 四组"看起来像状态、其实不是"的东西

这一小节是为了防止设计时把下列四组词合并（每一组内部都是不同的事实，不得互相折叠）：

1. **`disabled`（用户关的） / `unsupported`（明确不做） / `unavailable`（暂时不可用） / 尚未核查（`U`）** —— [management §3 L89](../models/management/design.md#L89) 分了前三者；第四者文档无词，见 §8 第 1 条。
2. **`unknown`（无法观察） / `not_started`（尚未执行） / `not_applicable`（明确无需执行）** —— [management §3 L89](../models/management/design.md#L89)。
3. **`foreign`（他人在写） / `conflict`（claim 互斥） / `drift`（与声明不符）** —— [runtime-composition §4 L99](../runtime-composition.md#L99)。
4. **"已发送"（本地状态机） / "已交付"（端到端证据） / "已执行"（客户端回执）** —— 启动链五段与 TFTP 交付判据，见 §6.4。

---

## 7. 与上一轮设计的关系

上一轮的 12 屏可作为**已验证的渲染产物**（字号、配色、密度、对比度在真实渲染下检验过）参考，但**不可作为范畴依据**。

**为什么不能作为范畴依据**：上一轮的设计依据是 `.scratch/web-ui/` 下的二手摘要（`DESIGN-SPEC.md`/`content-spec.md`/`ux-checklist.md`），这三份是对原始文档的部分抽取。它们本身的质量不评价——问题是**抽取范围决定了设计范围**，抽取没覆盖的能力域在设计里就不存在。原始文档在 `docs/` 与仓库根，`README.md`+`GLOSSARY-MAP.md`+`requirements.md`+`design.md`+`runtime-composition.md`+`model-map.md`+`capability-matrix.md`+`models/management/design.md`+`ROADMAP.md` 这 9 份核心文档合计约 **15.5 万字符**（全 `docs/` 39 份约 67 万字符），摘要覆盖的是其中一部分。

**处理原则**：

1. **有落点的 12 个能力 ID** 保留其设计语言（状态词、五视图标签、错误文案），按本文框架重做。
2. **未覆盖的 50 个**从零设计，不得假设上一轮的布局能扩展。
3. 上一轮 `discussion/DECISION.md` §0 记录的 11 项硬缺陷仍是有效缺陷清单（`undefined` 字面量、缺 `effective` 列、`#000000` 文字、<12px、0 组件实例、0 表单、0 交互等），实施时须修——但那 11 项是**呈现层**缺陷清单，不构成范畴结论。

**一个必须保留的判断**：上一轮把五视图**并列摊开在列表行**（`FiveViewStrip` 组件），本文 §2 的判断是那样做与声明式系统的惯例相反——列表只留一列"生效链"，完整五格收进详情。这是**呈现方式的改动，不是数据合同的改动**：五视图必须仍然全部可查，只是不在列表里同时占五列。

---

## 8. 未决

1. ~~**L-NET-02（VLAN/overlay）本身是 `U`**（[矩阵 L36](../capability-matrix.md#L36)）。UI 需要为"能力缺口"设计一种通用表达……但 **"尚未核查"没有对应词**，需定义。~~ **v0.8.0 已解决**：12 词表含 `设计未实现` 与 `尚未核查` 两个独立缺口词（另加 `未安装`、`不支持`、`暂不可用`），缺口视图以 `GapState` + 示意蓝图显式呈现；L-NET-02 在 V-07 标为设计未实现（见 [`capability-ledger.md`](./capability-ledger.md)）。
2. **A-ASSIST-01 的 UI 面最大**，且产品未实现。UI 需要明确"这是开发者/运维助手工具"而非日常运维面；其证据边界（Agent 文本不是完成证据、授权不自签）必须可见。
3. ~~两套视图之间编辑能力是否重叠未定~~ **已由用户裁定（2026-12-04）**：两套视图功能重叠，修改能力与状态显示是同一套；B 模型视图是 A 运维视图的超集。详见 §3.4。
4. ~~UI 自身的认证引导是 `U`~~ **已由用户裁定（2026-12-04）**，共四项：
   - 首次启动生成随机 token 附在 URL 内；
   - 进入管理页面创建账号密码后 token 失效；
   - token **无期限、不限使用次数**，直到账号建立为止（唯一的失效条件是「已存在用户」，无消耗标记）；
   - 创建完成后**不自动登录**，须用新凭据重新登录一次；
   - **不考虑多用户**——系统单管理员，UI 不设计用户管理页。

   完整流程见 [`bootstrap.md`](./bootstrap.md)。剩余子项（密码强度规则、是否在设置页提供 TOTP、reset 命令的具体形态）见该文 §10。
5. ~~`docs/ui/declarative-model.md` 与本文 §2 的口径需要一次对齐~~ **已对齐**（2026-12-04）：`declarative-model.md` §10 术语对照已改为标注近似度，并新增 §11「类比在哪里断裂」四条断裂点（effective 多 owner 求解 / applied 无 k8s 对应 / operation 是独立账本 / provider handoff 无等价物）+ 一条硬禁止（不得设计全局配置版本或整体健康度）。该文 §1 五视图表的"最接近的熟悉概念"列也已同步。两文现在口径一致。
6. ~~**"能力缺口"与"尚未核查"的视觉区分**在整个设计系统里只有 12 个状态词的空间（上一轮词表），需要决定是加词还是合并。~~ **v0.8.0 已解决**：12 词表（`data-contract.md` §R3）已含 `未安装`、`不支持`、`暂不可用`、`设计未实现`、`尚未核查` 五个缺口词，各配独立字形（斜杠 / 虚线方 / 断环 / 点线方 / 细空心环）与缺口色调；见 [`visual-spec.md`](./visual-spec.md) §3.2。

---

## 9. 本文不覆盖什么

- **交互细节**（步数、焦点、乐观更新边界）：属交互规范，另文。
- **视觉规范**（色板、字阶、密度）：上一轮有实测产物，但本文不继承其结论，也不评价。
- **能力矩阵本身是否完备**：本文以矩阵为准，矩阵的完备性由 [ROADMAP R1.1](../../ROADMAP.md#L63) 与[文档审计](../documentation-audit.md)负责。
- **哪些能力已实现**：v0.8.0 的 UI 交付覆盖按能力登记在 [`capability-ledger.md`](./capability-ledger.md)（当前：已实现 6、部分实现 19、设计未实现 37；无「尚未核查」「不支持」条目）。该表只描述 **UI 按后端实际能力可交付的程度**，不声称逐能力实时运行状态；运行态证据必须来自实际端点。旧文「全部 62 条均未实现」已过时（v0.1.0–v0.7.0 已有后端与 UI 实现），不再沿用。
