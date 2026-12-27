# loimi WebUI 前沿可视化能力研究

状态：**研究文档；v0.7.0 起部分落地（时序图、接口拓扑、DNS 路径、代理流量与 SSE），地图/3D/NAT 会话表未实现；v0.8.0 已按用户指令撤销「图形是第二编码 / 等价表格」定位并落地手写 Canvas 2D / WebGL2 组件库（见 §12）**；研究日期 2026-12-09（Asia/Tokyo）。本文是 [`docs/product/v0.1.0-webui-design.md`](./v0.1.0-webui-design.md) §7「可交互 SVG 拓扑」与 [`docs/ui/`](../ui/) 框架层之外的**增量研究**，为"是否、以及如何把 2D/3D 拓扑、DNS 路径、流量/NAT/路由、地图、时序与实时监控引入管理 WebUI"提供一手证据与可判定的落地建议。v0.7.0 的实际范围与证据见 [v0.7.0 验收](v0.7.0-acceptance.md) §9；**本节以下保留研究时的“未实现”表述作为当时基线，不代表 v0.7.0 现状**。

## 0. 本文是什么 / 不是什么

### 0.1 本文是

1. 七个能力域的**一手来源研究**：网络拓扑 2D/3D；DNS 查询路径 / 缓存 / 失败轨迹；流量 / 代理 / NAT / 路由走向；世界地图 / 地球 / 网络路径；时序图表与实时监控；Canvas 2D / WebGL / Three.js 与 Leptos/WASM 生态（含用户点名的 `threers` 核查）；性能 / 无障碍 / 证据真实性 / 降级 / 安全。
2. **按视图的信息架构提案**（§4）、**组件分层**（§5）、**与现有 Leptos CSR / 设计令牌的集成路径**（§6）、**分阶段落地建议**（§7）与**可判定验收标准**（§8）。
3. **对既有文档的反馈清单**（§10）——只登记，不改它们。

### 0.2 本文不是

| 不是 | 归谁 |
| --- | --- |
| 视觉取值（色值、字阶、间距、对比度下限） | [`docs/ui/visual-spec.md`](../ui/visual-spec.md) 是唯一来源 |
| 界面必须满足的标准 | [`docs/ui/design-framework.md`](../ui/design-framework.md)（P-1–P-10、S-x） |
| 导航树与路由约定 | [`docs/ui/information-architecture.md`](../ui/information-architecture.md) |
| 视图数量与拆分判据 | [`docs/ui/view-inventory.md`](../ui/view-inventory.md) |
| 状态词表、实体前缀、字段集 | [`docs/ui/data-contract.md`](../ui/data-contract.md) |
| 后端 API 字段与错误码 | 后端 owner；本文只写"哪些数据在源头**确实可得**" |
| 组件实现、构建配置、依赖清单的最终决定 | 实现层（`webui/`、`mk/webui.mk`） |

### 0.3 阅读约定

- **证据状态**：每条关键事实标 `已验证`（抓取到的一手页面明确陈述）或 `未验证（原因）`。`未验证` 不等于"不存在"，只表示本轮没有取得一手陈述。`web_search` 只用于发现 URL，不作为证据。
- **示例数据**：本文出现的具体数值（地址、耗时、阈值示例）全部是示例，不是产品事实（`data-contract.md` §2.1、`design-framework.md` S-9.6）。
- **状态三层**：L1 判断词（12 词封闭）/ L2 维度值 / L3 归因（`data-contract.md` §R3）。本文不把 L2 值写成 L1 词。
- **设计抽象**：`AV-*`（advanced view）与 `AC-*`（acceptance criterion）是**本文提出的设计抽象**，不是产品术语，不得反向写进既有文档。
- **不声称已实现**：v0.1.0/v0.2.0 只实现 status / 网络接口 / DNS 查询 / 接口写切片；本文任何"应显示 X"都不意味着 X 现在存在。

### 0.4 检索说明

- 七个能力域由 7 个并行子代理按主题抓取一手来源（官方文档、源码仓库、RFC、W3C/WHATWG 规范、crates.io / npm 注册表 API、MDN），每个域的完整证据表保留在 `.scratch/webui-viz-research/r1…r7-*.md`（**中间产物，不作为设计依据**）。
- 主代理**独立复核**了下列来源（亲自抓取并读到正文）：crates.io `threers` API、npm `@threers/threers` registry、threers 的 README / `docs/web.md` / `docs/webgl.md` / `docs/marks.md`、docs.rs `threers` 0.1.2、dnsmasq man page（2025-02-05）、WCAG 2.2 Recommendation 页面、three.js 文档索引。其余条目标注为子代理核验。
- 抓取期间 `web_fetch` 出现间歇性 `TypeError: fetch failed`（工具侧临时故障，非来源不可达）；因此失败项一律记 `未验证（抓取失败）`，不做推断。
- **前提纠正**（三条，均已验证）：`RFC 8335` 是 *PROBE: A Utility for Probing Interfaces*，**不是** Paris traceroute 规范（https://www.rfc-editor.org/rfc/rfc8335.txt）；`RFC 8630` 是 *RPKI Trust Anchor Locator*，**不是** OpenMetrics（https://www.rfc-editor.org/rfc/rfc8630.html）；trunk 的 link 资产类型里**没有** `rel="js"`（脚本用 `<script data-trunk src>`，https://raw.githubusercontent.com/trunk-rs/trunk/main/guide/src/assets/index.md）。

---

## 1. 结论摘要

| 能力域 | 结论 | 关键依据 |
| --- | --- | --- |
| 拓扑 2D/3D | **2D 为主、3D 为可选增强**；按语义选布局（分层 vs 力导向），大图先聚合再展开；不引入 React 系运行时；Cosmograph 因许可排除 | Three.js 自 r163 起要求 WebGL 2；Grafana node graph 默认最多 200 可见节点；Cosmograph 核心为 CC BY-NC 4.0（§3.1） |
| DNS 路径 | 只能忠实画 **client → dnsmasq → upstream**；dnsmasq 是转发器，上游之后的 root/TLD/权威**不得**画成已观测；完整失败轨迹需 pcap 证据 | dnsmasq man page DESCRIPTION；`--log-queries=extra` 的 serial；`--dumpfile`/`--dumpmask`（§3.2） |
| 流量 / NAT / 路由 | 数据面用 **ctnetlink/conntrack**；字节计数与时间戳依赖默认关闭的 sysctl；"路径"必须拆成三层证据（conntrack 实际态 / `ip route get` FIB 演算 / 按需 eBPF 观测），**不拼成互联网逐跳路径** | 内核 nf_conntrack-sysctl；`ip route get` "no packets are actually sent"（§3.3） |
| 地图 / 地球 | 默认 **offline-first 2D + bundled Natural Earth**；WebGL globe 只能做渐进增强；GeoIP 一律标 `inferred`；大圆弧是示意不是包路径；**不得**用公共 OSM 瓦片服务 | Natural Earth public domain；OSM tile policy 禁止 offline/bulk；MaxMind "inherently imprecise"（§3.4） |
| 时序 / 实时 | 单用户 LAN 管理面用 **SSE**；图表按真实采样时刻画，stale 显示断点不补零；实时面板**必须可暂停**；显示窗口有界 | WHATWG SSE；Prometheus scrape 1m / lookback 5m；WCAG 2.2 SC 2.2.2（§3.5、§3.7） |
| 渲染栈 | 2D 最短路径是 **web-sys Canvas 2D + Leptos SVG**，无需任何 JS 3D 栈；Leptos 0.6.15 自带 `request_animation_frame`；crates.io 上与 `leptos ^0.6` 兼容的可视化 crate 只有 3 个 | web-sys 0.3.107 feature 清单；leptos 0.6.15 docs.rs；crates.io 依赖 API（§3.6） |
| `threers` | **真实项目，不是拼写错误**：crates.io `threers` 0.1.2（2026-11-26，MIT）+ npm `@threers/threers` 0.0.12。但**不建议现在引入**：MSRV 1.99 高于本仓库 `rust-version = 1.98`；浏览器路径是**第二份 wasm**；WebGL2 构建使 wasm 约 3 倍；单人维护、约 5 个月历史 | crates.io API；npm registry；threers `docs/web.md`、`docs/webgl.md`（§3.6.1） |
| 非功能 | 每个 Canvas/WebGL 视图必须有等价替代内容；实时更新可暂停；CSP 必须声明 `'wasm-unsafe-eval'`；不可信字符串只用文本节点；不启用跨源瓦片（与 COOP/COEP 冲突） | HTML canvas 规范；WCAG 2.2；CSP Level 3；Trusted Types（§3.7） |

---

## 2. 现状基线（仓库内事实）

| 事实 | 位置 |
| --- | --- |
| Leptos **0.6.15** `csr`、gloo-net 0.5.0、gloo-timers 0.3.0、web-sys **0.3.107**（feature 列表不含任何 canvas / observer 类型）、wasm-bindgen 0.2.130、js-sys 0.3.107 | [`webui/Cargo.toml`](../../webui/Cargo.toml) |
| 现有拓扑是 **Leptos `view!` 生成的 SVG**：固定 `viewBox`、节点按后端顺序排列、roving tabindex、方向键 / Home / End、`aria-pressed`、显式 SVG 焦点矩形；接口数 > 64 退化为表格；窄屏（≤ 639px）隐藏图形并给"显示表格"出口；**不画对端**（"对端未观察"） | **v0.8.0 已废弃**：旧 `webui/src/ui.rs`、旧 `webui/style.css` 与旧 SVG 拓扑已删除；v0.8.0 拓扑为 `webui/src/components/viz/topology.rs` 的 Canvas 2D `TopologyGraph`（见 §12） |
| 令牌：三层（primitive / semantic / component），`component.topology.*` 已有 19 个槽位；`design-tokens.css` 由 `build_tokens.py` 生成；新增 component 槽位会改变生成的 CSS | **v0.8.0 已替换**：`webui/design-tokens.json`（`meta.version` 0.8.0）与 [`webui/build_tokens.py`](../../webui/build_tokens.py)；令牌由 `--check` 与 `tests/webui/test_style.py` 校验；图表色板为 `--semantic-color-chart-1..8` |
| 构建与门禁：`trunk build` + `wasm32-unknown-unknown`；`make webui-verify` = fmt + clippy(`-D warnings`) + test + 真实浏览器测试 | [`mk/webui.mk`](../../mk/product/webui.mk) `:23-56` |
| 渲染形态声明 `I-（CSR 子集）`、离线等级 **L0**、无流式端点（v0.1.0 §1.2、v0.2.0 §1.2 明确"不做自动轮询 / 实时流"） | **v0.8.0 现状**：仍为单一 CSR 形态；`/api/v1/observability/stream`（SSE）已由 v0.7.0 后端提供；离线/离线包未实现；见 [`webui-redesign.md`](../ui/webui-redesign.md) §2 |
| 设计原则 P-1（界面不得比系统知道得更多）、P-8（关联不是同一性）、P-10（尺度守恒）；S-9.1–S-9.3（规模策略、取数五态）、S-12.1–S-12.6（颜色非唯一通道、实时更新不得成为理解前提） | [`docs/ui/design-framework.md`](../ui/design-framework.md) §2、§3.9、§3.12 |
| 本机工具链（主代理实测）：`rustc 1.100.1`、`trunk` 在 `/usr/bin/trunk`；PATH 中**无** `wasm-pack`、无 `wasm-opt` | `rustc --version`；`which trunk wasm-pack wasm-opt` |

---

## 3. 领域研究

### 3.1 网络拓扑 2D / 3D

**渲染与布局库（均为已验证的一手陈述）**

| 库 | 渲染 | 许可 | 与 loimi 相关的要点 | 证据 |
| --- | --- | --- | --- | --- |
| Cytoscape.js | Canvas | MIT | 内建多种布局；无逐节点 DOM，无障碍需另做 | [intro.md](https://raw.githubusercontent.com/cytoscape/cytoscape.js/72c580c2ba4b1b4e774bf36f5b9030e327b75e1c/documentation/md/intro.md) |
| Sigma.js + graphology | WebGL | MIT | 官方目标是 "thousands of nodes and edges or more"（目标，不是基准） | [README](https://unpkg.com/sigma@3.0.0-beta.6/README.md) |
| AntV G6 5.x | Canvas / SVG / WebGL | MIT | 内建 10+ 布局；Minimap、Fisheye、Edge Bundling、Hull/Bubble Sets；大图交互时**暂时隐藏非关键图形**（文档示例阈值 500 elements，是指导值不是容量上限） | [introduction](https://g6.antv.antgroup.com/en/manual/introduction)、[OptimizeViewportTransform](https://g6.antv.antgroup.com/en/manual/behavior/OptimizeViewportTransform.md)、[plugins](https://g6.antv.antgroup.com/en/manual/plugin/overview.md) |
| React Flow / xyflow | DOM/SVG | MIT | 键盘 / ARIA / 读屏支持值得借鉴；但 npm peer dependency 是 React/ReactDOM | [docs](https://reactflow.dev/llms-full.txt)、[npm](https://registry.npmjs.org/@xyflow%2freact/latest) |
| D3（force / zoom / selection） | 无关渲染技术 | ISC | `d3-zoom` "agnostic about the DOM"；规模与无障碍由应用自定 | [d3-zoom](https://unpkg.com/d3-zoom@3.0.0/README.md)、[d3-force](https://unpkg.com/d3-force@3.0.1/README.md) |
| dagre | 不渲染 | MIT | 客户端有向分层布局 | [README](https://unpkg.com/@dagrejs/dagre@3.1.4/README.md) |
| ELK / elkjs | 不渲染 | EPL-2.0 或 GPL-3.0-or-later | "not a diagramming framework itself"；Web Worker 原生支持；适合有方向与端口的 node-link | [README](https://unpkg.com/elkjs@0.12.2/README.md) |
| Graphviz WASM | 输出 SVG | Apache-2.0（wrapper） | 浏览器内跑 DOT → SVG | [README](https://unpkg.com/@hpcc-js/wasm-graphviz@1.32.1/README.md) |
| Cosmograph | WebGL（GPU 力模拟） | **CC BY-NC 4.0（核心 Web 软件禁止商业使用）** | 规模数字为厂商声明，无统一基准 | [citing-and-licensing](https://cosmograph.app/docs-general/citing-and-licensing/) |
| vis-network | Canvas | Apache-2.0 或 MIT | "up to a few thousand nodes and edges"，更多用 clustering | [README](https://unpkg.com/vis-network@10.1.6/README.md) |
| force-graph / 3d-force-graph | Canvas / Three.js | force-graph MIT；3d-force-graph **未验证** | 3D 版把布局与渲染分阶段（`warmupTicks` / `cooldownTicks`），代价是失去动画或指针交互 | [force-graph](https://raw.githubusercontent.com/vasturiano/force-graph/master/README.md)、[3d-force-graph](https://github.com/vasturiano/3d-force-graph/blob/cf4c8d7f1e2173763fb221c8575dc7139d11881e/README.md) |

**运维产品的做法与限制**：NetBox topology-views 的边来自**人工录入的 cable**，不是自动发现（[README](https://raw.githubusercontent.com/netbox-community/netbox-topology-views/main/README.md)）；LibreNMS 官方警告 "A large map draws slowly and responds slowly."（[Network Map](https://docs.librenms.org/Extensions/Network-Map/)）；Grafana node graph "show up to 200 visible nodes by default"（[docs](https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/visualizations/node-graph/)）；Observium 的自动刷新**不重新查询邻居拓扑**（[Traffic Map](https://docs.observium.org/traffic_map/)）；Hubble 默认只见本节点（[docs](https://docs.cilium.io/en/stable/observability/hubble/)）；Weave Scope 已停止维护（[README](https://raw.githubusercontent.com/weaveworks/scope/master/README.md)）；Kiali 不区分 pod 与 VM 工作负载（[Topology](https://kiali.io/docs/features/topology/)）；Linkerd viz 内建指标只存 6 小时（[Dashboard](https://linkerd.io/2-edge/features/dashboard/)）。**没有**一个产品把 netns / VM / container 作为与节点同等的一等分组（本轮未找到一手陈述）。

**必须建模的对象语义**（不能都画成"线"）：network namespace 是隔离边界（[network_namespaces(7)](https://www.man7.org/linux/man-pages/man7/network_namespaces.7.html)）；veth 是成对设备，一端发出即另一端收到（[veth(4)](https://www.man7.org/linux/man-pages/man4/veth.4.html)）；VRF 是 L3 路由域，与 netns 的 device-layer 隔离不同，路由必须按 VRF/table 查询（[Linux VRF](https://docs.kernel.org/networking/vrf.html)）；bridge 有 link/fdb/mdb/vlan/vni 五类对象（[bridge(8)](https://www.man7.org/linux/man-pages/man8/bridge.8.html)）；TUN 处理 IP 包、TAP 处理以太网帧（[tuntap](https://docs.kernel.org/networking/tuntap.html)）；bond 聚合多接口为一个逻辑接口（[bonding](https://docs.kernel.org/networking/bonding.html)）；libvirt 网络区分 bridge 地址、DHCP range、静态 host、NAT range 与独立 `<route>`，且 macvtap direct 不允许 host 与 guest 直接通信（[formatnetwork](https://libvirt.org/formatnetwork.html)）。

**3D 的硬约束**：当前 three.js `WebGLRenderer` "WebGL 1 is not supported since r163"（[WebGLRenderer](https://threejs.org/docs/pages/WebGLRenderer.html)）；`WebGLRenderer.info.memory` 只列对象数，不是显存字节。未找到任何库给出可引用的最低显存或跨库规模基准——**不得**把厂商示例规模当作容量承诺。

### 3.2 DNS 查询路径 / 缓存 / 失败轨迹

**dnsmasq 可观测表面**（man page 2025-02-05，https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html；主代理已复读 DESCRIPTION、`--log-queries`、`--conntrack`、`--fast-dns-retry`、`--log-async` 段）

- **它是转发器**："Dnsmasq accepts DNS queries and either answers them from a small, local, cache or forwards them to a real, recursive, DNS server."（DESCRIPTION，主代理核验）→ **上游之后的 root / TLD / 权威过程不是 dnsmasq 的观测事实**。
- `--log-queries=extra` "consists of a serial number which ties together the log lines associated with an individual query, and the IP address of the requestor"（主代理核验）；`=proto` 再加协议，`=only_failed` 只记 Error/NXDOMAIN/NODATA。
- 2.91 源码 `src/cache.c::log_query` 的 source 取值：`query[…]` / `forwarded` / `reply` / `cached` / `cached-stale` / `config` / `DHCP` / `auth` / `validation`；negative 结果为 `NXDOMAIN` 或 `NODATA`；EDE 附为 `(EDE: …)`（子代理核验，源码包 https://thekelleys.org.uk/dnsmasq/dnsmasq-2.91.tar.xz）。
- SIGUSR1 输出 cache size、insertions、每上游 `queries sent / retried / failed / nxdomain replies / avg. latency`，并可 dump 完整 cache（表头 `Host Address Flags Expires Source`）；未禁用 `--no-ident` 时可用 CHAOS TXT `cachesize.bind` 等读统计（子代理核验）。
- `--dumpfile` 写 pcap，`--dumpmask` 区分 client query/reply、upstream query/reply、DNSSEC 子查询与验证失败应答（子代理核验）→ **完整时延 / 重试 / TC / EDE / DNSSEC 子查询的证据源是 pcap，不是普通日志**。
- 默认 "dnsmasq relies on DNS clients to do retries; it does not generate timeouts itself"；`--log-async` 队列满会记录 overflow 与丢失条数（主代理核验）→ **采集端必须承认日志可能缺失**。
- DBus（2.91 `dbus/DBus-interface`）实际方法：`GetVersion`、`ClearCache`、`SetServers`/`SetServersEx`/`SetDomainServers`、`GetLoopServers`、`AddDhcpLease`/`RemoveDhcpLease`、`GetMetrics`、`GetServerMetrics`、`ClearMetrics`；信号 `Up`、`DhcpLeaseAdded/Deleted/Updated`。**没有** `DumpCache`、`GetServers`、`SetDomain`、`SetLocalHsts`（[接口文本](https://raw.githubusercontent.com/imp/dnsmasq/master/dbus/DBus-interface)）→ 不得把这些名字写进上游能力合同。

**协议事实（路径与失败视图必须建模）**：消息五段与 header 标志（[RFC 1035 §4.1](https://www.rfc-editor.org/rfc/rfc1035.html#section-4.1)）；NXDOMAIN 按 `(QNAME,QCLASS)` 缓存、NODATA 按 `(QNAME,QTYPE,QCLASS)`，negative TTL = `min(SOA.MINIMUM, SOA TTL)`（[RFC 2308](https://www.rfc-editor.org/rfc/rfc2308.html)）；解析失败缓存与不存在缓存必须分开，且 "Resolvers MUST cache resolution failures for at least 1 second"（[RFC 9520 §3.2](https://www.rfc-editor.org/rfc/rfc9520.html#section-3.2)）；serve-stale 返回 TTL 必须 > 0、建议 30 秒（[RFC 8767](https://www.rfc-editor.org/rfc/rfc8767.html)）；DNSSEC 四态 Secure / Insecure / Bogus / Indeterminate（[RFC 4035 §4.3](https://www.rfc-editor.org/rfc/rfc4035.html#section-4.3)），Insecure 需要经验证的 DS 不存在证明（[RFC 6840 §4.4](https://www.rfc-editor.org/rfc/rfc6840.html#section-4.4)）；QNAME minimisation（[RFC 9156](https://www.rfc-editor.org/rfc/rfc9156.html)）；术语 stub / recursive / forwarder / authoritative（[RFC 8499](https://www.rfc-editor.org/rfc/rfc8499.html)）；EDE 是 EDNS option 15，含 INFO-CODE 与 EXTRA-TEXT，可被转发器丢弃或改写（[RFC 8914](https://www.rfc-editor.org/rfc/rfc8914.html)），代码全集以 [IANA 注册表](https://www.iana.org/assignments/dns-parameters/dns-parameters.xhtml#extended-dns-error-codes) 为准。

**失败模式与可区分证据**（子代理核验）：SERVFAIL 不专属 DNSSEC；timeout **没有** RCODE/EDE，只能按跳记录；`no reachable authority` = EDE 22；TC 是 header 标志不是 RCODE；stale 最直接的证据是 `cached-stale` 或 EDE 3/19；缓存投毒**没有**单一字段，只能组合证据。

**既有工具**：DNSViz 的图例已公开（zone cluster、RRset 圆角矩形、DNSKEY 椭圆、NSEC/NSEC3 分格；蓝 secure / 红 bogus / 黑 insecure；紫色实线专指 RRSIG 过期或未生效），并可输出 DOT/HTML（[dnsviz-graph.html](https://raw.githubusercontent.com/dnsviz/dnsviz/9368fbbf5194ff50c268e6d02c480976c2b7f188/doc/dnsviz-graph.html)、[README](https://raw.githubusercontent.com/dnsviz/dnsviz/master/README.md)）；`dig +trace` / `+yaml`（[dig.rst](https://raw.githubusercontent.com/isc-projects/bind9/main/bin/dig/dig.rst)）；`delv +vtrace` / `+yaml`（[delv](https://bind9.readthedocs.io/en/latest/manpages.html#delv-dns-lookup-and-validation-utility)）；`kdig +json` / dnstap（[kdig](https://www.knot-dns.cz/docs/latest/html/man_kdig.html)）；Wireshark flow graph 的主机竖线 + 时间行 + 方向箭头（[Flow Graph](https://www.wireshark.org/docs/wsug_html_chunked/ChStatFlowGraph.html)）。**flame graph、cache hit/miss matrix、TTL countdown bar 未找到这些 DNS 工具的原生官方描述**——它们是可设计的新编码，必须标为 loimi 新设计，不是既有能力。

### 3.3 流量 / 代理 / NAT / 路由走向

**conntrack 与 NAT**：`nf_conntrack_acct` 与 `nf_conntrack_timestamp` **默认关闭**，开启后才有 64-bit 字节/包计数与 flow 时间戳（[nf_conntrack-sysctl](https://docs.kernel.org/networking/nf_conntrack-sysctl.html)，子代理核验；主代理复读该页失败）；ctnetlink 属性含 original/reply tuple、status、mark、双向 counters、NAT（`CTA_NAT_SRC/DST` 及地址/端口范围）、zone、timestamp（[nfnetlink_conntrack.h](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/linux/netfilter/nfnetlink_conntrack.h)）；`conntrack -E` 事件流消费过慢会 `ENOBUFS`，加大 buffer 只降低概率（[conntrack.8](https://raw.githubusercontent.com/Distrotech/conntrack-tools/master/conntrack.8)）；NAT 表只由新连接首包遍历（[netfilter-hacking-HOWTO](https://www.netfilter.org/documentation/HOWTO/netfilter-hacking-HOWTO-3.html)）→ **rule dump 不是逐包 NAT 事件流**。

**路由**：`ip route get` "is equivalent to sending a packet along this path … no packets are actually sent"（[ip-route(8)](https://man7.org/linux/man-pages/man8/ip-route.8.html)）；RPDB 按 priority 递增扫描，默认 local(0) / main(32766) / default(32767)（[ip-rule(8)](https://man7.org/linux/man-pages/man8/ip-rule.8.html)）→ **只画 main 表会漏掉策略路由**；`rtnl_link_stats64` 的 tx_packets "does not necessarily mean that packets had been successfully transmitted out of the device"（[statistics](https://docs.kernel.org/networking/statistics.html)）；`ss -ti` 只是本机 socket 快照（[ss(8)](https://man7.org/linux/man-pages/man8/ss.8.html)）；转发包主序列 PRE_ROUTING → routing → FORWARD → POST_ROUTING（同 HOWTO）。

**eBPF**：Aya 0.16 提供 `HashMap` / `PerCpuHashMap` / `Array` / `PerfEventArray` / `RingBuf` / `ArrayOfMaps` / `HashOfMaps`（[aya maps](https://docs.rs/aya/latest/aya/maps/index.html)）；ring buffer 满时 "reservation fails, no blocking"（[ringbuf](https://docs.kernel.org/bpf/ringbuf.html)）→ **UI 必须能呈现事件丢失与降级，不能承诺无损实时**；BCC `tcplife` 在 close 时读 `tcp_info`，明确 "we do not trace send/receive"（[tcplife.py](https://raw.githubusercontent.com/iovisor/bcc/master/tools/tcplife.py)）；`pwru` 可跨 NAT/tunnel 继续跟踪 skb，要求内核 ≥ 5.3（[README](https://raw.githubusercontent.com/cilium/pwru/main/README.md)）。**本轮未取得任何可泛化的 events/s 或 CPU 开销数字**——缓冲、采样、轮询周期必须在目标硬件实测。

**代理**：HAProxy 明确 "there is no relation between packets observed on the two sides"（[management.txt](https://raw.githubusercontent.com/haproxy/haproxy/master/doc/management.txt)）→ 代理视图只能画应用层 downstream → proxy/cluster → upstream；Envoy `/clusters?format=json`、`/stats?format=json` 可机器读取，但 admin "should only be allowed via a secure network"（[admin](https://www.envoyproxy.io/docs/envoy/latest/operations/admin)）。

**流记录与主动测量**：NetFlow v9 的 flow 是 "unidirectional sequence of packets"（[RFC 3954](https://www.rfc-editor.org/rfc/rfc3954.html)）；IPFIX 可导出 `ignoredPacketTotalCount` / `notSentFlowTotalCount`（[RFC 7011](https://www.rfc-editor.org/rfc/rfc7011.html)）；sFlow 是采样，drops 必须显式展示（[sFlow v5](https://sflow.org/SFLOW-DATAGRAM5.txt)）；Paris traceroute 官方说明经典 traceroute 在负载均衡下产生 "inaccurate and incomplete paths"（[paris-traceroute.net](https://paris-traceroute.net/)）。**主动 traceroute 是另发 probe，不能自动证明某条业务流同路径。**

**编码**：Sankey / alluvial 可表达聚合守恒流，但 d3-sankey / ECharts sankey / Grafana Sankey 的输入契约与高 link 数可读性阈值**本轮未由一手来源核实** → 只能先做 top-N + Other + drill-down，不得声称来源规定的硬上限。flame graph 的 x 轴是排序后的 population 而非时间（[flamegraphs](https://www.brendangregg.com/flamegraphs.html)）→ 不得当流量 waterfall 用。

### 3.4 世界地图 / 地球 / 网络路径

**渲染器**（子代理核验）：MapLibre GL JS v6 "WebGL1 support has been removed; WebGL2 is now required"，无 WebGL2 时构造 `Map` 抛 `GPUInitializationError`（[v5→v6](https://maplibre.org/maplibre-gl-js/docs/guides/v5-to-v6-migration-guide/)）；deck.gl 是 WebGL2/WebGPU 库，`GlobeView` 仍标 "experimental"（[GlobeView](https://deck.gl/docs/api-reference/core/globe-view)）；当前 three.js 只支持 WebGL2；CesiumJS 核心可回退 WebGL1，但 ion 内容 "may not copy, store, or redistribute … in, or for use in, an offline, disconnected, or local computer environment"（[ion ToS](https://cesium.com/legal/terms-of-service/)）；**D3 `geoPath`、Leaflet、OpenLayers、ECharts 2D `geo`/`lines` 都不需要 WebGL**（[d3-geo/path](https://d3js.org/d3-geo/path)、[Leaflet](https://leafletjs.com/reference-1.9.4.html)、[OpenLayers](https://openlayers.org/workshop/en/webgl/meteorites.html)）。**没有任何 WebGL globe 库描述了自动降级到 2D 的 fallback**——2D 路径必须由 loimi 自己提供。

**底图数据与许可**：Natural Earth "All versions … are in the public domain"，"Crediting the authors is unnecessary"（[terms](https://www.naturalearthdata.com/about/terms-of-use/)）；`world-atlas` 是 Natural Earth 4.1.0 的 TopoJSON 再分发，ISC（[README](https://unpkg.com/world-atlas@2.0.2/README.md)）；**`tile.openstreetmap.org` "Offline use is not permitted"，"no SLA or guarantee"**（[tile policy](https://operations.osmfoundation.org/policies/tiles/)）；PMTiles 是单文件归档，支持 Range Requests 与 100% offline（[pmtiles](https://docs.protomaps.com/pmtiles/)、[security-privacy](https://docs.protomaps.com/guide/security-privacy)）；CARTO raster tiles 自 2026-09-25 起必须带 API key（[carto-basemaps](https://docs.carto.com/faqs/carto-basemaps.md)）。

**IP 地理定位**：MaxMind "IP geolocation is inherently imprecise"，"should not be used to identify a particular address or household"（[city-and-country](https://dev.maxmind.com/geoip/docs/databases/city-and-country/)）；GeoLite City 精度半径 "from a few kilometers to 1000 kilometers"（[geolite2](https://dev.maxmind.com/geoip/geolite2-free-geolocation-data/)）；GeoLite2 受 CC BY-SA 4.0 + EULA 约束，须署名且旧版本 30 天内销毁（[EULA](https://www.maxmind.com/en/geolite/eula)）；DB-IP Lite 为 CC BY 4.0（[lite](https://db-ip.com/db/lite.php)）；IPinfo Lite 为 CC BY-SA 4.0（[ipinfo-lite](https://ipinfo.io/developers/ipinfo-lite-database)）；anycast / VPN / proxy / CGNAT 都会破坏"一个 IP 一个地点"（[evaluate-ip-data-accuracy](https://ipinfo.io/blog/evaluate-ip-data-accuracy)）；私网地址没有公网位置。

**路径语义**：traceroute "the path may change during this process"，且 "does not trace the return path"（[RFC 1393](https://www.rfc-editor.org/rfc/rfc1393.html)）；deck.gl `GreatCircleLayer` 只是 "flat arcs along the great circle"（[docs](https://deck.gl/docs/api-reference/geo-layers/great-circle-layer)）；Cloudflare Radar 的 AS path "derived from RouteViews RIB snapshots"（[docs](https://developers.cloudflare.com/api/radar/bgp/routes/paths/methods/list/index.md)）；RIPEstat 数据不得重新打包再分发（[terms](https://www.ripe.net/about-us/legal/ripestat-service-terms-and-conditions/)）；TeleGeography 海底电缆数据是年度商业许可（[license](https://www2.telegeography.com/license-geocoded-map-data)）。

**隐私**：第三方瓦片请求会暴露 IP、referer、时间与页面（[OSMF privacy](https://osmfoundation.org/wiki/Privacy_Policy)）；第三方 geolocation API 把被查地址放进 URL（[ipinfo API](https://ipinfo.io/developers/llms-full.txt)）；`navigator.geolocation` 定位的是**用户设备**，需要 secure context 与授权（[Geolocation API](https://developer.mozilla.org/en-US/docs/Web/API/Geolocation_API)）→ **网关地图不得调用它**。

### 3.5 时序图表与实时监控

**图表库**（子代理核验）：uPlot 是 Canvas 2D、MIT、约 50 KB min，文档警告 "it may begin to struggle beyond 100k in-view points"（[README](https://leeoniya.github.io/uPlot/README.md)）；ECharts 默认 Canvas 可切 SVG、Apache-2.0，`appendData` 与 `dataset` 不兼容，无障碍默认关闭、开启后生成 `aria-label`（[canvas-vs-svg](https://echarts.apache.org/handbook/en/best-practices/canvas-vs-svg/)、[aria](https://echarts.apache.org/handbook/en/best-practices/aria)、[api](https://echarts.apache.org/en/llms-documents/api-parts/api.echartsInstance.md)）；Chart.js 官方明确 "canvas content will not be accessible to screen readers"，内置 decimation 支持 `lttb` / `min-max`（[accessibility](https://www.chartjs.org/docs/latest/general/accessibility.html)、[decimation](https://www.chartjs.org/docs/latest/configuration/decimation.html)）；Lightweight Charts 为 Apache-2.0 **加 attribution 要求**（[README](https://raw.githubusercontent.com/tradingview/lightweight-charts/master/README.md)）；Dygraphs 有 high/low bands 与 error bars（[jsdoc](https://dygraphs.com/2.2.1/jsdoc/symbols/src/src_dygraph-canvas.js.html)）；Vega / Vega-Lite 为 BSD-3-Clause；Observable Plot 返回 SVG/HTML figure；`plotters` 有 WASM `CanvasBackend`（[README](https://raw.githubusercontent.com/plotters-rs/plotters/master/README.md)）。**"Perseverance" 无法定位一手项目 URL，全部未验证。**

**Rust/Leptos 图表 crate**：`leptos-chartistry` 0.1.x → Leptos 0.6，0.2.x → 0.7/0.8，SVG，MPL-2.0（[0.1.3 Cargo.toml](https://raw.githubusercontent.com/feral-dot-io/leptos-chartistry/v0.1.3/leptos-chartistry/Cargo.toml)、[0.2.3](https://docs.rs/crate/leptos-chartistry/0.2.3)）；`leptos_chart` 0.3.0 → Leptos 0.6，SVG，MIT（[docs.rs](https://docs.rs/crate/leptos_chart/latest)）；`charming` 0.6.0 是 ECharts 的 Rust binding，有 `WasmRenderer`（[README](https://raw.githubusercontent.com/yuankunzhang/charming/827206e0ce927e6d8470b3192b7617bc59ee3718/README.md)）；`forge-charts`、`lodviz_components`、`trading-charts` 均要求 Leptos 0.8（crates.io API）。

**传输**：SSE 是 `text/event-stream`、单向、自动重连并携带 `Last-Event-ID`（[WHATWG SSE](https://html.spec.whatwg.org/multipage/server-sent-events.html#sse-processing-model)）；WebSocket 双向但**无应用层 backpressure**（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/WebSocket)）；WebTransport 需 HTTP/3 + secure context；非 HTTP/2 时每域 6 条 SSE 连接上限是 MDN 记录值（[EventSource](https://developer.mozilla.org/en-US/docs/Web/API/EventSource)）。

**监控语义**：Prometheus 默认 `scrape_interval: 1m`，lookback 5m，stale 后查询不返回值（[configuration](https://raw.githubusercontent.com/prometheus/prometheus/330735aca6c7ea2cd98986699ee76e3a0f659b47/docs/configuration/configuration.md)、[basics](https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md)）；OpenMetrics 1.0 规定 "NaN … MUST NOT be used as a marker for missing or otherwise bad data"（[spec](https://prometheus.io/docs/specs/om/open_metrics_spec/)）；OTel metrics 有 cumulative / delta temporality（[data-model](https://raw.githubusercontent.com/open-telemetry/opentelemetry-specification/19044c06077185dd1e79da42b16c4e02eff514b3/specification/metrics/data-model.md)）。**刷新率 ≠ 采样率**；stale 必须显示断点而不是补零（后者是设计推导，不是来源规范）。

**浏览器技术**：rAF "before the next repaint"，后台标签页暂停（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/Window/requestAnimationFrame)）；`ResizeObserver`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/ResizeObserver)）；`OffscreenCanvas` + `transferControlToOffscreen`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/OffscreenCanvas)）；LTTB 参考实现 "does not support null gaps"（[flot-downsample](https://raw.githubusercontent.com/sveinn-steinarsson/flot-downsample/master/README.md)）→ **降采样前必须分段处理缺口**；ECharts `connectNulls` 默认 `false`。

### 3.6 渲染栈与 Leptos / WASM 生态

#### 3.6.1 `threers` 核查（主代理独立复核）

**结论：`threers` 是真实存在的项目，不是拼写错误。置信度：高。**

| 事实 | 证据（主代理抓取） |
| --- | --- |
| crates.io `threers`：最新 **0.1.2**（2026-11-26），MIT，发布者 `eugenehp`，仓库 `github.com/eugenehp/threers`，首次创建 2026-07-16，12 个版本，累计下载 1090，`rust_version` **1.99**，edition 2024 | https://crates.io/api/v1/crates/threers |
| 描述："Drop-in three.js replacement for Rust and WebAssembly (wgpu) — THREE.\* API, scene graph, PBR, post-fx, mesh BVH, CSG, an OpenSCAD front end …, headless render, and native media codecs" | 同上 |
| npm 上真实包名是带作用域的 **`@threers/threers`**（latest **0.0.12**，2026-11-10，MIT，解包 2,140,131 字节，`peerDependencies: three ^0.165.0`）；**裸名 `threers` 返回 404** | https://registry.npmjs.org/@threers/threers ；https://registry.npmjs.org/threers |
| README："One Rust core runs natively, headless, and as WebAssembly on WebGPU or WebGL2. A JavaScript shim exposes the `THREE.*` API, so existing three.js code runs with an import change." | https://raw.githubusercontent.com/eugenehp/threers/main/README.md |
| 浏览器路径是**独立 wasm 模块**：`initThreers('/web/pkg/threers_bg.wasm')`；`WebGLRenderer.create(canvas, { backend })` 取 `'auto' | 'webgpu' | 'webgl2'`；"WebGL2 support makes the wasm about three times larger (1.6 to 5.4 MiB for mini), and one wasm cannot load that backend later." | https://raw.githubusercontent.com/eugenehp/threers/main/docs/web.md |
| WebGL2 后端无 compute shader / storage buffer；`mini` brotli 0.30 MiB，`mini + webgl` 0.785 MiB（未压缩 2.86 MiB）；页面写 `threers = { version = "0.1.3", features = ["webgl"] }`（**该版本尚未发布到 crates.io**） | https://raw.githubusercontent.com/eugenehp/threers/main/docs/webgl.md |
| 自带数据图层：`PointMarks` / `SegmentMarks` / `PolygonMarks` / `TextLabels` / `DensityMarks`、`MapView`、`MapControls`、`GlobeControls`、great-circle、GeoJSON 解析、GPU picking；"None of it needs compute or storage buffers … runs on WebGL2 as well as WebGPU" | https://raw.githubusercontent.com/eugenehp/threers/main/docs/marks.md |
| docs.rs 只为 `x86_64-unknown-linux-gnu` 构建文档；文档覆盖率 63.87% | https://docs.rs/crate/threers/0.1.2 |

**版本落差（已验证）**：crates.io 0.1.2 / 仓库 `Cargo.toml` 0.1.3（未发布）/ npm 0.0.12 / README 徽章 0.1.0。npm 与 crate **不是同一条版本线**。

**成熟度风险（均为已验证事实）**：约 5 个月历史；crates.io 累计下载 1090；单人维护；MSRV 1.99 **高于本仓库 `rust-version = 1.98`**（本机 `rustc 1.100.1` 可编译，但仓库声明的 MSRV 会被破坏）；浏览器路径意味着页面同时加载**两份 wasm**；WebGL2 构建约 3 倍体积。

**未验证**：threers 是否提供 Rust 侧浏览器渲染器 API（docs.rs 的 `Renderer` 方法列表中未见 `web`/`canvas`/`surface` 构造）；能否作为 rlib 链进 Leptos 的 wasm 并工作；实际渲染正确性 / 性能 / 稳定性；113 个 parity 场景的通过率。

**最接近的真实候选**（子代理核验）：`three-rs` 0.3.0（Rust，wgpu，README 自述 "Early, working, incomplete"，并主动提到 "the similarly named `threers`"，https://raw.githubusercontent.com/oneilltomhq/three-rs/main/README.md）；**Threlte** `@threlte/core` 8.7.0（Svelte + JS，MIT，官方站 https://threlte.xyz ，`threlte.dev` 本轮不可达）；`three-d` 0.19.0（Rust，WebGL 2.0）；`threepp`（C++20，Emscripten/WebGL2）；Bevy 0.20.1（feature `webgl2` / `webgpu` / `web`）。

#### 3.6.2 从 Rust/WASM 调 three.js 与 trunk

`#[wasm_bindgen(module = "...")]` 生成 ES `import`（[module.md](https://raw.githubusercontent.com/rustwasm/wasm-bindgen/main/guide/src/reference/attributes/on-js-imports/module.md)）；trunk 的 link 资产类型是 `rust / sass / scss / css / tailwind-css / icon / inline / copy-file / copy-dir`，**没有 `rel="js"`**；脚本用 `<script data-trunk src>`；wasm-bindgen JS snippets 会被 trunk 自动复制并加哈希（[assets](https://raw.githubusercontent.com/trunk-rs/trunk/main/guide/src/assets/index.md)）。three.js `WebGLRenderer` 在上下文创建失败时**抛 `Error`**（源码只请求 `webgl2`），并在创建前就注册 `webglcontextlost` / `webglcontextrestored`（[WebGLRenderer.js](https://raw.githubusercontent.com/mrdoob/three.js/dev/src/renderers/WebGLRenderer.js)）；`WebGPURenderer` 内建 WebGL 2 fallback（[docs](https://raw.githubusercontent.com/mrdoob/three.js/dev/docs/pages/WebGPURenderer.html)）。

#### 3.6.3 原生 Canvas 2D / WebGL（Rust 侧）

`web-sys` 0.3.107 提供 `CanvasRenderingContext2d`、`OffscreenCanvas`、`OffscreenCanvasRenderingContext2d`、`WebGl2RenderingContext`、`ImageBitmap`、`Path2d`、`TextMetrics`、`HtmlCanvasElement`；**没有 `WebGpu`**，WebGPU 类型是 `Gpu*` 且需 `RUSTFLAGS=--cfg=web_sys_unstable_apis`（[web-sys Cargo.toml](https://raw.githubusercontent.com/wasm-bindgen/wasm-bindgen/main/crates/web-sys/Cargo.toml)、[Leptos book](https://book.leptos.dev/web_sys.html)）。取 context 的固定套路是 `get_context("2d")` → `dyn_into::<CanvasRenderingContext2d>()`（[wasm-bindgen 2D canvas 示例](https://wasm-bindgen.github.io/wasm-bindgen/examples/2d-canvas.html)）。`wgpu` 31.0.1 在 wasm 上有 WebGPU 与 WebGL2 两个后端，**WebGL2 不支持 compute**（[DownlevelFlags](https://docs.rs/wgpu/latest/wgpu/struct.DownlevelFlags.html)）；`glow` 0.18.0 支持 wasm32 的 WebGL1/2；`softbuffer` 只给像素缓冲不给图元；**`canvas` crate 不是 wasm 绑定**（2017 年的服务端 WebSocket 方案）。`canvas` crate 是否被官方标记废弃**未验证**。

#### 3.6.4 Leptos 集成与版本

- `NodeRef::get` 返回类型正确的 `web-sys` 元素；effect 在组件渲染后的下一 tick 运行，默认不在服务端运行（[web_sys](https://book.leptos.dev/web_sys.html)、[create_effect](https://book.leptos.dev/reactivity/14_create_effect.html)）；`on_cleanup` 承担卸载清理（[docs.rs](https://docs.rs/leptos/latest/leptos/prelude/fn.on_cleanup.html)）。
- **`request_animation_frame` 在 Leptos 自己里**（0.6.15 crate 根、0.7.8 / 0.8.23 prelude 均导出，返回可取消的 handle）；`gloo-timers` 的 `callback` 模块在 0.2.6 / 0.3.0 / 0.4.1 **只有 `Interval` 与 `Timeout`**，没有 `AnimationFrame`（`AnimationFrame` 在 `gloo-render`）。→ **loimi 无需为逐帧循环新增依赖**。
- 版本：loimi 锁定的 0.6.15（2024-09-08，MSRV 1.75）是最后一个 0.6.x；当前稳定 0.8.23（2026-10-31，MSRV 1.88）；0.7 的破坏性变更（prelude 重组、`create_*` 改名、`View` enum → 静态类型视图、默认 `SyncStorage`、`batch` 移除）见 [v0.7.0 release](https://api.github.com/repos/leptos-rs/leptos/releases/tags/v0.7.0)；0.8 对纯 CSR 影响很小，且 `--cfg=erase_components` 改善 trunk 编译时间（[v0.8.0 release](https://api.github.com/repos/leptos-rs/leptos/releases/tags/v0.8.0)）。Leptos book **没有**独立 migration 章节（`/upgrade/` 返回 404）。
- WASM 体积：book 建议 size 优先的 release profile、`lto`、`codegen-units = 1`，生产必须提供压缩 WASM（"typically shrinking to less than 50% its uncompressed size"），`regex` 默认 feature 约 +500 KB（[binary_size](https://book.leptos.dev/deployment/binary_size.html)）。
- **生态现实**：crates.io 上与 `leptos ^0.6` 兼容的可视化 crate 只有 3 个（`leptos_chart` 0.3.0、`leptos-chartistry` 0.1.7、`leptos-leaflet` 0.8.2）；所有 canvas / GPU 类（`detaxine-charts`、`leptos-bevy-canvas`、`berthacharts-leptos`、`leptos_maplibre`、`leptos-helios`（已归档）…）都要求 `^0.7` 或 `^0.8`。`leptos_three` 只有 0.0.0（2023，依赖 `leptos ^0.4.5`，`repository: null`）——**不可用**。`leptos-echarts` / `leptos-plotly` / `leptos-chartjs` / `leptos-cytoscape` / `leptos-d3` 等 42 个名字在 crates.io 返回 404。`leptos-use` 没有任何 canvas / WebGL helper（只有 `use_raf_fn`、`use_element_size` 等间接积木）。
- Rust 侧布局：`petgraph` 0.8.3（算法 + DOT，依赖仅 fixedbitset/foldhash/hashbrown）；`force_graph` 0.4.0；`dagre-rs` 0.1.0（**许可字段为 `non-standard`**）；`layout-rs` 0.1.3（Graphviz dot 解析+渲染）；`fdg` / `sugiyama` / `layered-graph` / `force-directed` **不存在**（crates.io 404）。跨 JS↔WASM 边界：`&[T]` 是视图不拷贝，`Box<[T]>` 双向拷贝（[number-slices](https://wasm-bindgen.github.io/wasm-bindgen/reference/types/number-slices.html)）。

### 3.7 性能 / 无障碍 / 证据真实性 / 降级 / 安全

**无障碍（WCAG 2.2，W3C Recommendation 2024-12-12，主代理核验页面）**：1.1.1 非文本内容必须有等价文本替代；1.3.1 结构与关系可程序判定或以文本提供；1.4.1 颜色不得是唯一视觉手段；1.4.3 文本对比度 4.5:1（大字 3:1）；1.4.11 图形必需部分 3:1；2.1.1 全功能键盘可达；**2.2.2 自动更新信息必须可暂停 / 停止 / 隐藏或可调频率（Level A）**；2.4.11 焦点不得被完全遮盖；2.5.7 拖拽动作需非拖拽替代（准则存在已核验，正文未复读）；4.1.2 名称角色值；4.1.3 状态消息（https://www.w3.org/TR/WCAG22/）。WAI-ARIA `graphics-document` / `graphics-object` / `graphics-symbol` 是 2018-10-02 的 Recommendation（https://www.w3.org/TR/graphics-aria-1.0/）；`aria-live="polite"`，`assertive` "SHOULD NOT … unless the interruption is imperative"（[aria-live](https://www.w3.org/TR/wai-aria-1.2/#aria-live)）；`role="status"` 隐含 polite + atomic。

**canvas 的替代内容**：HTML 规范要求 "authors must also provide content that, when presented to the user, conveys essentially the same function or purpose as the canvas's bitmap"，且交互区域应与 fallback 中可聚焦区域一一对应（[canvas](https://html.spec.whatwg.org/multipage/canvas.html)）；WAI 复杂图像教程要求"短描述 + 长描述"，长描述可用表格承载，而 `aria-describedby` 引用内容被当作连续段落、辅助技术读不到表格结构（[complex images](https://www.w3.org/WAI/tutorials/images/complex/)）。

**性能**：CWV 以第 75 百分位衡量，LCP ≤ 2.5 s、INP ≤ 200 ms、CLS ≤ 0.1（[vitals](https://web.dev/articles/vitals)）；LoAF 长帧阈值 50 ms（[long-animation-frames](https://w3c.github.io/long-animation-frames/)）；Lighthouse DOM 规模审计在 body > ~800 节点警告、> ~1,400 节点报错（[dom-size](https://developer.chrome.com/docs/lighthouse/performance/dom-size/)）；`navigator.deviceMemory` 非标准且被刻意粗化（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/Navigator/deviceMemory)）；后台标签页定时器被强制最小延迟（[setTimeout](https://developer.mozilla.org/en-US/docs/Web/API/Window/setTimeout)）。**没有任何规范要求长驻页面必须用 ring buffer**——固定窗口是设计选择，不是规范要求。

**证据真实性**：W3C Data on the Web Best Practices（Recommendation 2017-01-31）：BP5 来源与改动、BP7 版本/日期（实时数据可用自动时间戳）、BP31 "Values generated by inference-based techniques should be labeled as such, and it should be possible to retrieve any original values replaced by enrichment"、BP6/22 已知质量问题与缺失数据必须显式说明（[DWBP](https://www.w3.org/TR/dwbp/)）；PROV-O 的 `prov:generatedAtTime` / `prov:hadPrimarySource`（[prov-o](https://www.w3.org/TR/prov-o/)）；测量注意事项：RFC 4656（单向延迟需时钟同步）、RFC 5357（往返测量不需同步）、RFC 6349（网络异常时无法得到准确吞吐测量，结果须附测试条件）、RFC 9198（"Parallel subpaths contained within clouds cannot be discovered"）。

**降级**：WebGL 上下文丢失必须 `preventDefault` 才会恢复，恢复后旧资源全部失效（[WebGL 1.0 spec](https://registry.khronos.org/webgl/specs/latest/1.0/)）；`getContext` 不支持时返回 `null`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/HTMLCanvasElement/getContext)）；`prefers-reduced-motion` / `prefers-contrast` / `forced-colors` / `prefers-reduced-data`（[MQ5](https://www.w3.org/TR/mediaqueries-5/)；`prefers-reduced-data` 目前**无 UA 支持**）；WASM `instantiateStreaming` 的 MIME 错误 → `TypeError`，编译/链接失败 → `CompileError` / `LinkError`（[MDN](https://developer.mozilla.org/en-US/docs/WebAssembly/JavaScript_interface/instantiateStreaming)）。

**安全**：CSP 未声明 `'wasm-unsafe-eval'` 时 "WebAssembly is blocked from loading and executing on the page"（[script-src](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/script-src)）；`connect-src` 控制 EventSource 与 WebSocket，`'self'` 在并非所有浏览器都解析为 websocket scheme（[connect-src](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/connect-src)）；`innerHTML` 是 DOM XSS injection sink（[Trusted Types](https://www.w3.org/TR/trusted-types/)），文本用 `textContent`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/Node/textContent)）；SRI 哈希不匹配则拒绝加载（[SRI](https://developer.mozilla.org/en-US/docs/Web/Security/Subresource_Integrity)）；`SharedArrayBuffer` 需要 COOP `same-origin` + COEP `require-corp`/`credentialless`（[crossOriginIsolated](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated)）→ **与跨源地图瓦片直接冲突**；`rel="noopener noreferrer"`；three.js 有 `SECURITY.md`，wasm-bindgen 与 trunk 仓库根目录**没有**（已验证缺失）。

---

## 4. 按视图的信息架构（提案）

> **v0.8.0 改判（用户指令覆盖）**：本节「每个图形都是**同一响应的第二编码**，不是新数据源；**表格是等价文本呈现**」的定位**已被 v0.8.0 撤销**。现行规则：图形是**第一等呈现**（结构、趋势、分布、关系、异常用图表/拓扑/时间线/矩阵/栅格）；表格**不是**图形的默认等价物，只在逐行逐列精确查值或字段对比时使用；精确值一步可达（数据表/抽屉/浮层）；图形须比表格多给可判读洞察；证据层标签保留。见 [`docs/ui/information-architecture.md`](../ui/information-architecture.md) §5、[`docs/ui/visual-spec.md`](../ui/visual-spec.md) §7、[`docs/ui/webui-redesign.md`](../ui/webui-redesign.md) §11。
>
> **仍有效的部分**：本节证据层四分（observed / derived / inferred / illustrative）、AV-1–AV-9 的领域研究与「不得呈现」清单继续作为背景；`等价表格` 仍作为无障碍与精确值通道保留（`data-viz-table`），但不再是「图形定位」的替代理由。

**原则（v0.8.0 修订）**：图形是**结构、趋势、分布、关系、异常的首选呈现**，不是第二编码；每个图形元素带**证据层**标签；精确值通过数据表/抽屉/浮层一步可达。证据层四分（本文提出的设计抽象）：

- `observed`：后端直接观察到的字段（如 conntrack tuple、`link_state`、dnsmasq 日志行）。
- `derived`：由 observed 经确定性规则计算（如 `ip route get` 的 FIB 演算、negative TTL = `min(SOA.MINIMUM, SOA TTL)`）。
- `inferred`：推断（如 GeoIP 城市、任何"对端设备"猜测）。
- `illustrative`：纯示意（如大圆弧、3D 布局位置）。

| ID（本文抽象） | 视图 / 现有落点 | 新增呈现 | 证据层 | 数据源（已验证可得 / 需后端新增） | 不得呈现 | 优先级 |
| --- | --- | --- | --- | --- | --- | --- |
| AV-1 | 接口与链路拓扑（V-07；`/network/interfaces?view=topology`） | 按 netns / VRF / bridge / bond **分组轮廓**；层级布局；聚合 + 展开；节点固定位置与视口保存 | observed | 现有 `GET /api/v1/network/interfaces`；分组需后端新增 netns / VRF / bridge 成员字段（内核与 iproute2 已验证可得） | 对端设备、"互联网"节点、流量动画、CPU/负载等未观察属性（承接 v0.1.0 §7.2） | P1 |
| AV-2 | 分流策略与路由走向（V-12；`/routing/policies`） | RPDB priority → table → `ip route get` 结果的三段式；每段标输入条件与时刻 | observed（规则）+ derived（FIB 演算） | `ip rule` / `ip route show table` / `ip route get`：已验证；需后端新增只读端点 | 把 FIB 演算画成"包实际走的互联网路径" | P1 |
| AV-3 | NAT 与连接（`/routing/nat`、`/traffic/sessions`） | conntrack 表（original/reply tuple、NAT 映射、mark、zone）；talker-pair 矩阵 / top-N；采样与丢失计数 | observed | ctnetlink（已验证）；字节/时间戳**仅在** `nf_conntrack_acct=1` / `nf_conntrack_timestamp=1` 时显示并标明开关；事件流需 `dropped_events` 字段 | 无 acct 时显示 0 字节；把事件流当无损 | P1 |
| AV-4 | DNS 查询路径（V-16；`/dns/resolve`） | client → dnsmasq → upstream 的**三节点序列**；命中来源（cached / cached-stale / config / DHCP / reply / forwarded）；失败分类（EDE + RCODE + 逐跳证据） | observed | `--log-queries=extra` 的 serial 关联（已验证）；完整时延/重试/TC/EDE 需 `--dumpfile`/`--dumpmask` pcap（已验证）；`answer_source` 在 v0.1.0 **后端不提供**（槽位恒缺失） | root / TLD / 权威服务器作为已观测节点；由 SERVFAIL 单独判 DNSSEC bogus；由 UI 推断答案来源 | P1 |
| AV-5 | DNS 缓存与上游健康（V-17） | 缓存四类（positive / NXDOMAIN / NODATA / resolution-failure）+ stale 标记；每上游 sent/retried/failed/nxdomain/avg latency | observed | SIGUSR1 dump、CHAOS TXT `*.bind`、DBus `GetMetrics` / `GetServerMetrics`（已验证） | 把累计计数画成逐条 hit/miss 历史；用 `DumpCache` / `GetServers` 等上游不存在的 DBus 方法 | P1 |
| AV-6 | 指标与历史（V-32；`/system/observability`） | 时序图（真实采样时刻、stale 断点、聚合窗口声明）；降采样策略可见 | observed | 需后端新增采样与保留端点；Prometheus 语义可借鉴（scrape / lookback / stale） | 补零、隐藏采样间隔、把刷新率当采样率、示例值当产品值 | P2 |
| AV-7 | 实时观测（V-33） | 事件流（SSE）+ 有界窗口 + **暂停 / 频率控制** + `role="status"` 摘要 | observed | 需后端新增流式端点（v0.1.0 / v0.2.0 明确"不做"） | 不可暂停的滚动；用 `assertive` 播报常规更新 | P2 |
| AV-8 | 出口路径地图（新增，可选） | offline 2D 世界图（bundled Natural Earth / world-atlas）；本机 egress、next-hop AS、每 hop RTT；GeoIP 点标 `inferred` + 数据源 + 精度半径 + 库日期 | observed / inferred / illustrative 分标 | traceroute 类主动测量（另发 probe）；GeoIP 需自托管离线库（GeoLite2 / DB-IP / IPinfo Lite 许可已核） | 把大圆弧当实际包路径；把 GeoIP 城市点当真实 hop；用公共 OSM 瓦片；调用 `navigator.geolocation` | P3 |
| AV-9 | 3D 拓扑 / 地球（实验） | WebGL 视图，仅作渐进增强；无 WebGL2 时回落到同一数据的 2D | 同源 | 候选：three.js / threers / deck.gl（均需 WebGL2） | 作为默认运维视图；无 2D 等价物；把 3D 布局位置当事实 | P3 |

**A 树落点待裁定**：V-08（上联与寻址）、V-17、V-32、V-33 在 [`information-architecture.md`](../ui/information-architecture.md) §1.2 的 33 个二级项中没有一一对应的现成路由；本文不代改 IA，只登记"需要落点"。

---

## 5. 组件分层

| 层 | 职责 | 禁止 | 关键依据 |
| --- | --- | --- | --- |
| **L0 证据与数据层**（后端端口） | 提供 `captured_at` / `source_revision` / 证据层标签 / 采集开关状态（如 `nf_conntrack_acct`）/ 丢失与降级计数（`dropped_events`、`source_degraded`） | 由 UI 推导 L1 词、答案来源、对端身份 | P-1、P-8；v0.1.0 §1.3(c)；§3.3 |
| **L1 场景模型层**（Rust，WASM 内） | 图模型（节点 / 边 / 分组 / 证据层）、确定性布局、聚合与展开、有界时序缓冲、降采样、排序与格式化 | 引入第二套格式化或排序实现；把布局位置当事实 | S-11.1、S-11.4；`petgraph`（§3.6.4） |
| **L2 渲染层** | SVG（Leptos `view!`，小规模、DOM 可达）；Canvas 2D（web-sys，中规模）；WebGL2（仅 P3 增强）。每种渲染都必须由同一 L1 模型驱动 | 在渲染层直接读后端响应；手写色值 / 字号；为 3D 而 3D | §3.6.3；`visual-spec.md` 唯一取值来源 |
| **L3 交互与无障碍层** | roving tabindex + 方向键；选中态同步表格与 URL；等价数据表；`role="status"` 摘要；暂停 / 频率控制；`prefers-reduced-motion`；显式 SVG / DOM 焦点指示 | hover-only 信息；只靠颜色的状态；不可暂停的自动更新；仅图形表达的状态 | WCAG 2.2 SC 1.1.1 / 1.4.1 / 2.1.1 / 2.2.2 / 2.4.11 / 4.1.3；S-12.1–S-12.6；v0.1.0 §7.4–§7.5 |
| **L4 令牌与主题层** | 图形颜色 / 字号 / 线宽 / 目标尺寸一律引用 `component.*` 令牌；主题切换时重绘 | 新增三层令牌而不重新生成 CSS；用状态底色块落在 `canvas` 表面 | `design-tokens.json` `meta.v020.tokenDecision`；v0.1.0 §7.2 |

**跨层不变量**：① 同一对象在表格与图形中只计一次强标记（v0.1.0 §6.5）；② 图形不是唯一信息通道，页内必须有"跳到表格"；③ 取数五态（正在取 / 取到了空 / 拒绝 / 不可达 / 被截断）在图形层同样五分（S-9.3）；④ L0 视图在不可达时不显示任何业务数据（S-15.5）。

---

## 6. 与现有 Leptos CSR / 设计令牌的集成路径

### 6.1 不变量（引入可视化不得破坏）

1. 渲染形态仍是 `I-（CSR 子集）`、离线等级仍是 **L0**：图形层不引入本地快照、不缓存业务数据、不引入写入口（v0.1.0 §1.3、v0.2.0 §1.3）。
2. 每个数据面仍显示 `观察于 <时刻> · revision <r> · L0 · I-（CSR 子集）`；图形与表格共享同一响应，**不为图形单独再取数**（v0.1.0 §7.1）。
3. 写入口仍只在接口配置抽屉；图形上不新增任何写按钮（v0.2.0 §3.4）。
4. 令牌仍是唯一取值来源；`python3 webui/build_tokens.py --check` 与 `make webui-verify` 必须继续通过。

### 6.2 令牌 → Canvas / WebGL

- CSS 自定义属性不能被 Canvas / WebGL API 直接消费；实现层需要在**主题确定后**读取计算值（`getComputedStyle(document.documentElement).getPropertyValue("--semantic-color-…")`），并在主题切换（`html[data-theme]` / `color-scheme`，`index.html` 首屏前脚本已设置）时重绘。**该读取机制是实现层决定，本文不规定 API。**
- 新增图形槽位（例如 chart 的线宽、序列色、焦点环）必须登记到 `webui/design-tokens.json` 的 `component.*`，并由**允许重新生成 CSS 的任务**同时更新 `design-tokens.css`；否则会打破 `tests/webui/test_webui.py` 的 CSS == generate(JSON) 断言（`meta.v020.tokenDecision`）。在此之前只能复用既有 `component.topology.*` 与语义层。
- 状态编码仍遵守三子通道（档位 / 形状 / 颜色），颜色最多是其中一条；状态底色块不得落在 `canvas` 表面（v0.1.0 §7.2、S-12.1）。
- Canvas 位图尺寸 = CSS 尺寸 × `devicePixelRatio`（[MDN](https://developer.mozilla.org/en-US/docs/Web/API/Window/devicePixelRatio)）。

### 6.3 Leptos 集成点

- **SVG 优先**：小规模图形继续用 `view!` 生成 SVG（现有拓扑已如此），保留 DOM 可达性、roving tabindex 与显式焦点矩形。
- **Canvas 2D**：`NodeRef<HtmlCanvasElement>` + `create_effect` 取 context（`get_context("2d")` → `dyn_into`）+ `on_cleanup` 释放；逐帧循环用 **Leptos 0.6.15 自带的 `request_animation_frame` / `request_animation_frame_with_handle`**（可取消），**不需要** gloo-timers（无 `AnimationFrame`）或 gloo-render。
- **不要把每帧状态写进 signal 再让 effect 重跑**：渲染循环应由 rAF 直接驱动，只在需要同步到 DOM / UI 时写 signal（这是基于 effect 语义的推论，不是 Leptos 文档原句）。
- **需要新增的 `web-sys` feature**（已验证存在）：`CanvasRenderingContext2d`、`OffscreenCanvas`、`OffscreenCanvasRenderingContext2d`、`Path2d`、`TextMetrics`、`ImageBitmap`、`HtmlCanvasElement`。`ResizeObserver` / `IntersectionObserver` / `Performance` 等 feature 是否存在**本轮未逐条核对**，落地前须查 `web-sys` 的 `[features]` 段。
- **JS 库（若最终引入）**：用 `#[wasm_bindgen(module = "…")]` 生成 ES import，trunk 用 `<script data-trunk src="…">` 声明脚本资产（**没有 `rel="js"`**）；wasm-bindgen JS snippets 会被 trunk 自动复制并加哈希。任何 JS 库都意味着 CSP `script-src` 与供应链审查的新增面。

### 6.4 降级链（必须实现，不允许只画"最佳情况"）

`WebGL2`（仅 P3）→ `Canvas 2D` → `SVG`（Leptos `view!`）→ **等价数据表**。每一级都由同一 L1 模型驱动；`getContext` 返回 `null` 时降级；WebGL 上下文丢失必须 `preventDefault` 并在恢复后重建全部资源；WASM 加载失败（`TypeError` / `CompileError` / `LinkError`）必须给出具名失败而不是空白页；`prefers-reduced-motion: reduce` 下无动效；`forced-colors` 下不得被作者色覆盖。

### 6.5 部署与安全

- CSP 必须声明 `script-src 'wasm-unsafe-eval'`（否则 WASM 被阻止并抛 `CompileError`）；SSE / WebSocket 需列入 `connect-src`（`'self'` 不一定解析为 websocket scheme）；任何地图 worker / 图像需列入 `worker-src` / `img-src`。
- 主机名、DHCP 客户端名、DNS 名、SSID、MAC 厂商串等不可信字符串**只以文本节点渲染**（Leptos 文本插值天然如此；SVG `<text>` / Canvas `fillText` 同样不解析 HTML），禁止 `innerHTML`。
- **不启用 `SharedArrayBuffer`**：它需要 COOP + COEP，而 COEP 与跨源瓦片冲突；同时本项目已决定不使用跨源瓦片。
- 若引入 JS 依赖：SRI、外部链接 `rel="noopener noreferrer"`、`cargo-audit` 审计 `Cargo.lock`（wasm-bindgen 与 trunk 无 `SECURITY.md` 是已验证事实）。

### 6.6 版本与依赖风险

- 现有 Leptos 0.6.15 生态里只有 3 个可视化 crate 可用（§3.6.4）；任何 canvas / GPU 类 Leptos crate 都要求 0.7/0.8。**升级 Leptos 是独立决策**，其收益（`--cfg=erase_components` 编译时间、静态类型视图的体积）不应与可视化需求混为一谈。
- `threers` 的 MSRV 1.99 高于仓库声明的 1.98，且引入第二份 wasm；`dagre-rs` 许可字段为 `non-standard`；Cosmograph 为 CC BY-NC。**这三者在本轮都不进入依赖。**

---

## 7. 分阶段落地建议

| 阶段 | 内容 | 退出条件 | 明确不做 |
| --- | --- | --- | --- |
| **P0 基线与 spike**（无新后端数据、无新依赖） | ① 证据层标签与"等价表格"在现有拓扑上落地；② 图形层的取数五态、五分空态、规模策略（> N 退化）声明；③ 无障碍基线（暂停位、`role="status"`、焦点指示、`prefers-reduced-motion`）；④ **spike**：web-sys Canvas 2D + 令牌读取 + DPR + rAF + 降级到 SVG/表格，证明 `make webui-verify` 不受影响 | spike 在 Chrome 与 Firefox 的 `make webui-browser-test` 通过；令牌 `--check` 通过；图形与表格同源可判定 | 不新增三层令牌（除非同任务重新生成 CSS）；不引入 JS 库；不改既有设计文档 |
| **P1 证据驱动的 2D 视图**（需后端只读端点） | AV-1 分组拓扑、AV-2 路由三段式、AV-3 conntrack / NAT、AV-4 DNS 三节点路径 + 失败分类、AV-5 缓存四类 + 上游指标 | 每个视图的每个图形元素都能追到后端字段与证据层；缺失槽位显示缺失而非默认值；采集开关状态可见 | 不画上游之后的 DNS 过程；不画互联网逐跳路径；不在无 acct 时显示字节数 |
| **P2 时序与实时**（需后端流式端点） | AV-6 时序（真实采样、stale 断点、窗口与降采样声明）、AV-7 SSE 事件流（有界窗口、暂停 / 频率、`dropped_events` 可见） | 实时面板可暂停且可回看；隐藏标签页停止轮询；stale 显示断点；无补零 | 不承诺无损实时；不用 `assertive` 播报常规更新；不把刷新率当采样率 |
| **P3 增强与实验** | AV-8 offline 2D 地图（bundled Natural Earth；GeoIP 标 `inferred`）、AV-9 WebGL 3D（可选）；评估 Leptos 升级 | 3D 有 2D 等价物且可一键降级；地图零第三方请求；许可与隐私审查完成 | 不把 3D 设为默认；不用公共瓦片服务；不调用 `navigator.geolocation`；不引入 `threers` / Cosmograph / `dagre-rs`（本轮） |

**排序理由**：P0 只依赖已有数据与已有依赖，风险最低且直接补齐现有拓扑的证据与无障碍缺口；P1 的价值取决于后端是否能提供 conntrack / dnsmasq 日志 / 路由只读端点（源头可得性已在 §3.2–§3.3 核验）；P2 需要后端**新增流式端点**，与 v0.1.0 / v0.2.0 的"不做实时流"声明冲突，必须先由 owner 重新声明；P3 的收益最小、风险最大（WebGL2、许可、隐私、第二份 wasm）。

---

## 8. 验收标准（可判定）

| ID（本文抽象） | 判据 | 依据 |
| --- | --- | --- |
| AC-01 | 每个 Canvas / WebGL 视图提供与位图功能等同的替代内容，且页内有"跳到表格"入口 | HTML canvas 规范；WCAG 2.2 SC 1.1.1；v0.1.0 §7.1 |
| AC-02 | 图表的短描述 + 长描述（数据表）同时存在；长描述是真实 `<table>`，不是 `aria-describedby` 文本 | WAI complex images；WCAG 2.2 SC 1.3.1 |
| AC-03 | 去掉颜色后每个状态仍可判定；一个视觉单元承载的正交轴数 ≤ 其可分辨子通道数 | WCAG 2.2 SC 1.4.1；S-12.1 |
| AC-04 | 图形必需部分对比度 ≥ 3:1，文本 ≥ 4.5:1；逐表面测量并以最差表面判定 | WCAG 2.2 SC 1.4.11 / 1.4.3；S-12.2 |
| AC-05 | 图形全部功能可纯键盘完成；复合图形用 roving tabindex；焦点指示可见且不被遮挡 | WCAG 2.2 SC 2.1.1 / 2.4.7 / 2.4.11；WAI-ARIA APG |
| AC-06 | 自动更新区域可暂停 / 停止 / 隐藏或可调频率；状态类消息用 `role="status"`，`assertive` 仅限紧急 | WCAG 2.2 SC 2.2.2 / 4.1.3；WAI-ARIA 1.2 |
| AC-07 | 任何平移 / 缩放 / 拖拽交互都有非拖拽替代 | WCAG 2.2 SC 2.5.7（准则存在已核验，正文未复读） |
| AC-08 | 每个图形元素带证据层标签（observed / derived / inferred / illustrative）；`inferred` 值可取回原值 | DWBP BP5 / BP31；P-1 |
| AC-09 | 每个数据面显示观察时点与 revision；不可达时不显示业务数据 | DWBP BP7；S-15.2 / S-15.5 |
| AC-10 | 取数五态在图形层两两可分；`不可达` 与 `取到了空` 零个共用视觉编码 | S-9.3 |
| AC-11 | 缺失字段显示缺失（`—` + 具名原因），不显示 0 / false / 空串；`取到了空` 与缺失文案不同 | v0.1.0 §4.3；S-2.6 |
| AC-12 | L1 词只来自后端；UI 不把 L2 值投影成 L1 词 | v0.1.0 §1.3(c)；v0.2.0 §1.3(c) |
| AC-13 | 拓扑不画对端设备、"互联网"或任何未观察节点；配置决定的路径节点与观察节点在图形上可区分 | P-8；v0.1.0 §7.2 |
| AC-14 | DNS 路径图最多到 dnsmasq 的上游；root / TLD / 权威不作为已观测节点出现 | dnsmasq man page DESCRIPTION |
| AC-15 | DNS 缓存分 positive / NXDOMAIN / NODATA / resolution-failure 四类并另标 stale；不以单一 "miss" 呈现 | RFC 2308；RFC 9520 §3.2；RFC 8767 |
| AC-16 | SERVFAIL 不单独判 DNSSEC bogus / insecure；Insecure 需有 DS 不存在的验证证明 | RFC 4035 §4.3；RFC 6840 §4.4 |
| AC-17 | timeout 跳没有 RCODE / EDE 时显示"该跳无响应证据"，不反推故障位置 | RFC 9520；RFC 8914 |
| AC-18 | conntrack 字节 / 包计数仅在 `nf_conntrack_acct=1` 时显示，时间戳仅在 `nf_conntrack_timestamp=1` 时显示，并标明开关 | 内核 nf_conntrack-sysctl |
| AC-19 | 事件流显示 `dropped_events` / `source_degraded`；不出现"实时无损"措辞 | 内核 ringbuf；conntrack(8) `ENOBUFS` |
| AC-20 | 路由视图显示 RPDB 全部相关表与 `ip route get` 的输入条件与时刻；不把结果标为实际发包路径 | ip-route(8)；ip-rule(8) |
| AC-21 | 代理视图是应用层 downstream → proxy → upstream；不出现逐包对应关系 | HAProxy management.txt |
| AC-22 | 采样流记录显示 observation point、采样率与 drops；不把采样当全量 | RFC 3954；sFlow v5 |
| AC-23 | 主动测量结果标注为独立 probe，并声明路径可能不完整 / 不含返回路径 | RFC 1393；RFC 9198；Paris traceroute |
| AC-24 | 地图视图零第三方请求（可在断网环境完整渲染）；不使用公共 OSM 瓦片服务 | OSM tile policy；Protomaps security-privacy |
| AC-25 | GeoIP 结果标 `inferred` + 数据源 + 精度半径 + 库日期；私网 / 保留地址不显示位置；大圆弧标 `illustrative` | MaxMind；IPinfo；DWBP BP31 |
| AC-26 | 不调用 `navigator.geolocation` | Geolocation API（定位的是用户设备） |
| AC-27 | 时序图按真实采样时刻绘制；stale 显示断点；不补零；NaN 不用作缺失标记 | Prometheus staleness；OpenMetrics 1.0 |
| AC-28 | 降采样策略可见且可判定影响；降采样前按缺口分段（保留 null gap） | S-9.2；LTTB 参考实现；ECharts `connectNulls` |
| AC-29 | 渲染降级链可逐级触发：WebGL2 → Canvas 2D → SVG → 表格；`getContext` 返回 `null`、上下文丢失、WASM 加载失败都有具名呈现 | WebGL 1.0 spec；MDN `getContext` / `instantiateStreaming` |
| AC-30 | CSP 声明 `'wasm-unsafe-eval'`；不可信字符串只以文本节点渲染；外部资源带 SRI；外部链接 `rel="noopener noreferrer"` | CSP3；Trusted Types；MDN SRI；HTML 规范 |
| AC-31 | 长驻页面在 `visibilitychange` 时停止轮询 / 流式渲染；不假设定时器准点 | MDN Page Visibility；HTML 规范 timers |
| AC-32 | 性能目标按 CWV 第 75 百分位衡量（LCP ≤ 2.5 s、INP ≤ 200 ms、CLS ≤ 0.1），长帧以 50 ms 为界；DOM 规模不超过 ~800 节点 | web.dev vitals；LoAF；Lighthouse dom-size |
| AC-33 | 令牌：图形零内联魔法值；`python3 webui/build_tokens.py --check` 与 `make webui-verify` 通过 | `meta.v020.tokenDecision`；`mk/webui.mk` |
| AC-34 | 规模策略：每个可能超长的集合声明策略（聚合 / 采样 / 截断 / 虚拟化）并对用户可见；超出阈值时退化并具名 | S-9.1 / S-9.2；v0.1.0 §7.3 |

---

## 9. 未验证与不确定（不得当作已验证事实使用）

1. **3d-force-graph 许可证**（多次抓取失败）；**Zabbix / ntopng** 的拓扑模型与限制（正文截断或 404）。
2. **Grafana Geomap network layer / 独立 flow panel**、**Sankey 类库的高 link 数可读性阈值**（未取得一手正文）。
3. **任何库的统一节点 / 边硬上限或跨库基准**；Cosmograph 的规模数字是厂商声明。
4. **threers**：Rust 侧浏览器渲染器 API、作为 rlib 链入 Leptos wasm 的可行性、实际渲染正确性与性能、113 个 parity 场景通过率、GitHub 上是否另有同名仓库（搜索 API 限流）。
5. **dnsmasq**：`--conntrack-ttl` 在 2.91 不存在（已验证 `--conntrack`）；DBus `DumpCache` / `GetServers` / `SetDomain` / `SetLocalHsts` 在上游 2.91 不存在；`/proc/net/nf_conntrack` 逐列文本格式无独立内核文档证据（优先用 netlink）。
6. **eBPF / conntrack / Envoy / Hubble 的吞吐与 CPU 开销数字**：本轮未取得任何可泛化数值，必须在目标硬件实测。
7. **RIPE Atlas** 完整数据再使用条款（正文截断）、**RIPE IPmap** 专用许可、**RouteViews** 许可（页面自身不一致）、**TeleGeography** 固定署名文本、**PMTiles** 精确 SPDX。
8. **WebGL 2.0 规范**的 context loss 章节未找到（以 WebGL 1.0 规范为准）；**WebGL 专有的无障碍规范性要求**无一手来源；面向网络 / 拓扑图的现行规范性无障碍指南只找到 2002 年 W3C Note。
9. **流式数据的播报频率阈值**、**长驻页面必须用 ring buffer** 的规范要求：无一手来源（属设计选择）。
10. **WASM 跨边界调用的量化成本**：wasm-bindgen 指南无专门性能章节；已验证的只有按类型的拷贝 / 视图语义。
11. **`web-sys` 中 `ResizeObserver` / `IntersectionObserver` / `Performance` 等 feature 是否存在**：本轮未逐条核对。
12. **"Perseverance"** 图表库：无法定位一手项目 URL。
13. **Leptos**：`spawn_local` 在 0.7 / 0.8 的确切归属路径；`NodeRef` 在 0.6.15 → 0.8.23 的签名变化；book 无独立 migration 章节（404）。
14. **Zabbix / ntopng / pmacct / softflowd / scamper / mtr / Globalping / Squid / Privoxy / mitmproxy** 的机器可读细节；Envoy access-log / tap 的精确格式。
15. **Paris traceroute 的 RFC**：未找到以该标题命名的 RFC；本轮用 RFC 1393 的 traceroute 语义与 paris-traceroute.net 官方说明。

---

## 10. 对现有文档的反馈（只登记，不修改）

> **v0.8.0 落地状态（2026-12-18）**：本节「未实现/范围张力」与建议保留为研究时点记录；v0.8.0 已按用户指令撤销「图形是第二编码 + 等价表格」并落地手写 Canvas 2D / WebGL2 组件库（见 §12）。以下旧文不改写。
>
> **v0.7.0 落地状态（2026-12-17）**：本节的“未实现/范围张力”是研究时点记录。v0.7.0 已实现 SVG 时序图（真实采样、gap 断开、无零填充、等价表格、键盘/读屏、reduced motion）、真实字段的接口拓扑、DNS 解析路径与上游健康（缺数据处显示 unobserved）、代理流量/会话摘要与 SSE；**未实现** P3 地图/3D/WebGL、NAT 会话表、路由 FIB 视图与逐查询缓存命中来源，原因见 [v0.7.0 验收](v0.7.0-acceptance.md) §15 与实现说明。证据状态以该验收文档为准。

1. [`information-architecture.md:190`](../ui/information-architecture.md#L190) 写"**不做**：通用图表框架、仪表盘画布、自由布局面板。数据面不需要。"——与本文 AV-6 / AV-7（时序与实时）存在**范围张力**。建议的调和方式：保留"不做通用框架"，把图形限定为"同一响应的第二编码 + 证据层标签 + 等价表格"，并由 owner 裁定是否接受这一读法。
2. [`information-architecture.md:188`](../ui/information-architecture.md#L188) 把"拓扑图"列为 **P2**（服务 5 个能力）；本文 AV-1 建议提到 P1，因为它承载分组语义（netns / VRF / bridge）且是 P-8 的主要风险面。
3. v0.1.0 §7.3 "**不提供平移 / 缩放控件**"——当拓扑引入分组与聚合后，平移 / 缩放成为必需；WCAG 2.2 SC 2.5.7 要求非拖拽替代，需在后续版本重新声明。
4. v0.1.0 §1.2 与 v0.2.0 §1.2 均声明"不做自动轮询 / 实时流"——AV-7 需要后端新增流式端点，属**范围变更**，必须由 owner 重新声明并回到 `design-framework.md` S-15.1 的枚举。
5. `design-framework.md` S-15.1 的渲染目标枚举仍只有 `I` / `II` / `I+II`，未含 CSR 形态（v0.1.0 §1.3(b) 已登记该滞后）；本文不代改。
6. `docs/ui/README.md` 的选型结论（Leptos SSR + islands）与实际交付（CSR）不同；本文 §3.6.4 补充一条新事实：**Leptos 0.6 生态只有 3 个可视化 crate**，这会提高"是否升级 Leptos"这一决策的权重。
7. `webui/design-tokens.json` `meta.v020.tokenDecision` 记录"新增 component 槽位会改变生成的 CSS 并打破 `make webui-test`"——任何新增图形令牌都必须与 CSS 重新生成放在同一任务。

---

## 11. 参考文献（一手来源；按主题）

**拓扑**：[three.js WebGLRenderer](https://threejs.org/docs/pages/WebGLRenderer.html) · [G6 introduction](https://g6.antv.antgroup.com/en/manual/introduction) · [G6 OptimizeViewportTransform](https://g6.antv.antgroup.com/en/manual/behavior/OptimizeViewportTransform.md) · [G6 plugins](https://g6.antv.antgroup.com/en/manual/plugin/overview.md) · [ELK README](https://unpkg.com/elkjs@0.12.2/README.md) · [Cytoscape.js intro](https://raw.githubusercontent.com/cytoscape/cytoscape.js/72c580c2ba4b1b4e774bf36f5b9030e327b75e1c/documentation/md/intro.md) · [Sigma README](https://unpkg.com/sigma@3.0.0-beta.6/README.md) · [React Flow docs](https://reactflow.dev/llms-full.txt) · [Cosmograph licensing](https://cosmograph.app/docs-general/citing-and-licensing/) · [Grafana node graph](https://grafana.com/docs/grafana/latest/visualizations/panels-visualizations/visualizations/node-graph/) · [LibreNMS Network Map](https://docs.librenms.org/Extensions/Network-Map/) · [network_namespaces(7)](https://www.man7.org/linux/man-pages/man7/network_namespaces.7.html) · [veth(4)](https://www.man7.org/linux/man-pages/man4/veth.4.html) · [Linux VRF](https://docs.kernel.org/networking/vrf.html) · [bridge(8)](https://www.man7.org/linux/man-pages/man8/bridge.8.html) · [tuntap](https://docs.kernel.org/networking/tuntap.html) · [libvirt Network XML](https://libvirt.org/formatnetwork.html)

**DNS**：[dnsmasq man page](https://thekelleys.org.uk/dnsmasq/docs/dnsmasq-man.html) · [dnsmasq 2.91 源码包](https://thekelleys.org.uk/dnsmasq/dnsmasq-2.91.tar.xz) · [DBus 接口](https://raw.githubusercontent.com/imp/dnsmasq/master/dbus/DBus-interface) · [RFC 1035](https://www.rfc-editor.org/rfc/rfc1035.html) · [RFC 2308](https://www.rfc-editor.org/rfc/rfc2308.html) · [RFC 8499](https://www.rfc-editor.org/rfc/rfc8499.html) · [RFC 8914](https://www.rfc-editor.org/rfc/rfc8914.html) · [RFC 9156](https://www.rfc-editor.org/rfc/rfc9156.html) · [RFC 9520](https://www.rfc-editor.org/rfc/rfc9520.html) · [RFC 8767](https://www.rfc-editor.org/rfc/rfc8767.html) · [RFC 4035](https://www.rfc-editor.org/rfc/rfc4035.html) · [RFC 6840](https://www.rfc-editor.org/rfc/rfc6840.html) · [IANA DNS parameters](https://www.iana.org/assignments/dns-parameters/dns-parameters.xhtml) · [DNSViz 图例](https://raw.githubusercontent.com/dnsviz/dnsviz/9368fbbf5194ff50c268e6d02c480976c2b7f188/doc/dnsviz-graph.html) · [dig](https://raw.githubusercontent.com/isc-projects/bind9/main/bin/dig/dig.rst) · [kdig](https://www.knot-dns.cz/docs/latest/html/man_kdig.html)

**流量 / NAT / 路由**：[nf_conntrack-sysctl](https://docs.kernel.org/networking/nf_conntrack-sysctl.html) · [nfnetlink_conntrack.h](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/linux/netfilter/nfnetlink_conntrack.h) · [conntrack(8)](https://raw.githubusercontent.com/Distrotech/conntrack-tools/master/conntrack.8) · [ip-route(8)](https://man7.org/linux/man-pages/man8/ip-route.8.html) · [ip-rule(8)](https://man7.org/linux/man-pages/man8/ip-rule.8.html) · [networking/statistics](https://docs.kernel.org/networking/statistics.html) · [netfilter-hacking-HOWTO](https://www.netfilter.org/documentation/HOWTO/netfilter-hacking-HOWTO-3.html) · [BPF ringbuf](https://docs.kernel.org/bpf/ringbuf.html) · [Aya maps](https://docs.rs/aya/latest/aya/maps/index.html) · [tcplife](https://raw.githubusercontent.com/iovisor/bcc/master/tools/tcplife.py) · [pwru](https://raw.githubusercontent.com/cilium/pwru/main/README.md) · [HAProxy management](https://raw.githubusercontent.com/haproxy/haproxy/master/doc/management.txt) · [Envoy admin](https://www.envoyproxy.io/docs/envoy/latest/operations/admin) · [RFC 3954](https://www.rfc-editor.org/rfc/rfc3954.html) · [RFC 7011](https://www.rfc-editor.org/rfc/rfc7011.html) · [sFlow v5](https://sflow.org/SFLOW-DATAGRAM5.txt) · [Paris traceroute](https://paris-traceroute.net/) · [RFC 8335（PROBE）](https://www.rfc-editor.org/rfc/rfc8335.txt)

**地图**：[Natural Earth terms](https://www.naturalearthdata.com/about/terms-of-use/) · [world-atlas](https://unpkg.com/world-atlas@2.0.2/README.md) · [OSM tile policy](https://operations.osmfoundation.org/policies/tiles/) · [OSM copyright](https://www.openstreetmap.org/copyright) · [PMTiles](https://docs.protomaps.com/pmtiles/) · [Protomaps security-privacy](https://docs.protomaps.com/guide/security-privacy) · [MapLibre v5→v6](https://maplibre.org/maplibre-gl-js/docs/guides/v5-to-v6-migration-guide/) · [deck.gl GlobeView](https://deck.gl/docs/api-reference/core/globe-view) · [Cesium ion ToS](https://cesium.com/legal/terms-of-service/) · [d3-geo path](https://d3js.org/d3-geo/path) · [Leaflet reference](https://leafletjs.com/reference-1.9.4.html) · [MaxMind city-and-country](https://dev.maxmind.com/geoip/docs/databases/city-and-country/) · [MaxMind GeoLite EULA](https://www.maxmind.com/en/geolite/eula) · [DB-IP Lite](https://db-ip.com/db/lite.php) · [IPinfo Lite](https://ipinfo.io/developers/ipinfo-lite-database) · [IPinfo accuracy](https://ipinfo.io/blog/evaluate-ip-data-accuracy) · [RFC 1393](https://www.rfc-editor.org/rfc/rfc1393.html) · [Geolocation API](https://developer.mozilla.org/en-US/docs/Web/API/Geolocation_API) · [OSMF privacy](https://osmfoundation.org/wiki/Privacy_Policy)

**时序 / 实时**：[uPlot](https://leeoniya.github.io/uPlot/README.md) · [ECharts aria](https://echarts.apache.org/handbook/en/best-practices/aria) · [Chart.js accessibility](https://www.chartjs.org/docs/latest/general/accessibility.html) · [Chart.js decimation](https://www.chartjs.org/docs/latest/configuration/decimation.html) · [Lightweight Charts](https://raw.githubusercontent.com/tradingview/lightweight-charts/master/README.md) · [leptos-chartistry 0.1.3](https://raw.githubusercontent.com/feral-dot-io/leptos-chartistry/v0.1.3/leptos-chartistry/Cargo.toml) · [leptos_chart](https://docs.rs/crate/leptos_chart/latest) · [charming](https://raw.githubusercontent.com/yuankunzhang/charming/827206e0ce927e6d8470b3192b7617bc59ee3718/README.md) · [WHATWG SSE](https://html.spec.whatwg.org/multipage/server-sent-events.html) · [MDN EventSource](https://developer.mozilla.org/en-US/docs/Web/API/EventSource) · [Prometheus configuration](https://raw.githubusercontent.com/prometheus/prometheus/330735aca6c7ea2cd98986699ee76e3a0f659b47/docs/configuration/configuration.md) · [Prometheus staleness](https://raw.githubusercontent.com/prometheus/prometheus/main/docs/querying/basics.md) · [OpenMetrics 1.0](https://prometheus.io/docs/specs/om/open_metrics_spec/) · [RFC 8630（RPKI TAL）](https://www.rfc-editor.org/rfc/rfc8630.html) · [LTTB 参考实现](https://raw.githubusercontent.com/sveinn-steinarsson/flot-downsample/master/README.md) · [MDN rAF](https://developer.mozilla.org/en-US/docs/Web/API/Window/requestAnimationFrame)

**渲染栈 / Leptos**：[crates.io threers API](https://crates.io/api/v1/crates/threers) · [npm @threers/threers](https://registry.npmjs.org/@threers/threers) · [threers README](https://raw.githubusercontent.com/eugenehp/threers/main/README.md) · [threers web.md](https://raw.githubusercontent.com/eugenehp/threers/main/docs/web.md) · [threers webgl.md](https://raw.githubusercontent.com/eugenehp/threers/main/docs/webgl.md) · [threers marks.md](https://raw.githubusercontent.com/eugenehp/threers/main/docs/marks.md) · [docs.rs threers 0.1.2](https://docs.rs/crate/threers/0.1.2) · [three-rs README](https://raw.githubusercontent.com/oneilltomhq/three-rs/main/README.md) · [Threlte](https://threlte.xyz) · [three.js WebGLRenderer.js](https://raw.githubusercontent.com/mrdoob/three.js/dev/src/renderers/WebGLRenderer.js) · [three.js WebGPURenderer](https://raw.githubusercontent.com/mrdoob/three.js/dev/docs/pages/WebGPURenderer.html) · [trunk assets](https://raw.githubusercontent.com/trunk-rs/trunk/main/guide/src/assets/index.md) · [wasm-bindgen module](https://raw.githubusercontent.com/rustwasm/wasm-bindgen/main/guide/src/reference/attributes/on-js-imports/module.md) · [web-sys Cargo.toml](https://raw.githubusercontent.com/wasm-bindgen/wasm-bindgen/main/crates/web-sys/Cargo.toml) · [Leptos book web_sys](https://book.leptos.dev/web_sys.html) · [Leptos book create_effect](https://book.leptos.dev/reactivity/14_create_effect.html) · [Leptos book binary_size](https://book.leptos.dev/deployment/binary_size.html) · [leptos 0.6.15 docs](https://docs.rs/leptos/0.6.15/leptos/index.html) · [Leptos v0.7.0 release](https://api.github.com/repos/leptos-rs/leptos/releases/tags/v0.7.0) · [Leptos v0.8.0 release](https://api.github.com/repos/leptos-rs/leptos/releases/tags/v0.8.0) · [wgpu DownlevelFlags](https://docs.rs/wgpu/latest/wgpu/struct.DownlevelFlags.html) · [petgraph](https://crates.io/api/v1/crates/petgraph) · [wasm-bindgen number-slices](https://wasm-bindgen.github.io/wasm-bindgen/reference/types/number-slices.html)

**非功能**：[WCAG 2.2](https://www.w3.org/TR/WCAG22/) · [WAI-ARIA graphics](https://www.w3.org/TR/graphics-aria-1.0/) · [WAI-ARIA 1.2 aria-live](https://www.w3.org/TR/wai-aria-1.2/#aria-live) · [HTML canvas](https://html.spec.whatwg.org/multipage/canvas.html) · [WAI complex images](https://www.w3.org/WAI/tutorials/images/complex/) · [WAI-ARIA APG keyboard](https://www.w3.org/WAI/ARIA/apg/practices/keyboard-interface/) · [Media Queries Level 5](https://www.w3.org/TR/mediaqueries-5/) · [web.dev vitals](https://web.dev/articles/vitals) · [LoAF](https://w3c.github.io/long-animation-frames/) · [Lighthouse dom-size](https://developer.chrome.com/docs/lighthouse/performance/dom-size/) · [DWBP](https://www.w3.org/TR/dwbp/) · [PROV-O](https://www.w3.org/TR/prov-o/) · [RFC 4656](https://www.rfc-editor.org/rfc/rfc4656.txt) · [RFC 5357](https://www.rfc-editor.org/rfc/rfc5357.txt) · [RFC 6349](https://www.rfc-editor.org/rfc/rfc6349.txt) · [RFC 9198](https://www.rfc-editor.org/rfc/rfc9198.txt) · [WebGL 1.0 spec](https://registry.khronos.org/webgl/specs/latest/1.0/) · [MDN getContext](https://developer.mozilla.org/en-US/docs/Web/API/HTMLCanvasElement/getContext) · [MDN instantiateStreaming](https://developer.mozilla.org/en-US/docs/WebAssembly/JavaScript_interface/instantiateStreaming) · [CSP Level 3](https://www.w3.org/TR/CSP3/) · [MDN script-src](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy/script-src) · [Trusted Types](https://www.w3.org/TR/trusted-types/) · [MDN SRI](https://developer.mozilla.org/en-US/docs/Web/Security/Subresource_Integrity) · [MDN crossOriginIsolated](https://developer.mozilla.org/en-US/docs/Web/API/Window/crossOriginIsolated)

---

## 附：本文提出的设计抽象（不得反向写成产品术语）

- **证据层四分**（observed / derived / inferred / illustrative）：把 P-1「界面不得比系统知道得更多」在图形层落成可判定标签。
- **AV-1 – AV-9**：九个候选视图及其证据层、数据源与禁止项（§4）。
- **AC-01 – AC-34**：可判定验收标准（§8）。
- **降级链**（WebGL2 → Canvas 2D → SVG → 等价数据表）：由同一场景模型驱动的四级呈现。

---

## 12. v0.8.0 落地（2026-12-18；用户指令撤销第二编码定位后实际建成的内容）

本节只描述**实际建成**的实现，不含测试结果、通过数、运行 ID、截图数或 dist 哈希；验收证据待集成验证后填写（由 lead 记录真实命令与结果）。

**定位变化**：v0.8.0 用户指令撤销了「图形是同一响应的第二编码」「等价表格」的定位与「不做通用图表框架」的限制；图形成为结构、趋势、分布、关系、异常的第一等呈现，表格只用于逐行逐列精确查值或字段对比，精确值一步可达（数据表/抽屉/浮层）。研究中的证据层四分（observed / derived / inferred / illustrative）与「不得呈现」清单保留。

**实际交付的组件**（[`webui/src/components/viz/`](../../webui/src/components/viz)，手写 Canvas 2D / WebGL2，零第三方图表库、零新增依赖）：

| 组件 | 渲染 | 关键行为 |
| --- | --- | --- |
| `TimeSeriesChart` | Canvas 2D | 多序列共享时间轴；gap 区段着色、**不插值、不补零**；`None` 样本断线；键盘读数（←/→/Home/End）；`数据表` 披露；证据徽标；ResizeObserver；主题重绘 |
| `BarChart` | Canvas 2D | 横向条 + 标签 + 数值；空值 `未观察`；`数据表` |
| `Heatmap` | Canvas 2D | 行×列矩阵；缺失格单独画法；`数据表`；图例/caption |
| `Timeline` | Canvas 2D | 行/泳道 + 事件；`数据表` |
| `TopologyGraph` | Canvas 2D | 分层布局（`viz/layout.rs`）；只画真实节点/边，指向缺失节点的边被丢弃；键盘选择节点；`数据表`；不画虚构对端/互联网 |
| `MetricRaster` | **WebGL2**，失败回退 Canvas 2D | 指标栅格；`data-renderer="webgl2\|canvas2d"`；WebGL2 上下文不可用/丢失时回退；`数据表` |
| `Sparkline` | Canvas 2D | KPI/行内趋势；不画 gap |
| `VizDataTable` / `VizFrame` | DOM | 共用外壳：标题、证据徽标、图例、读数（`data-viz-readout`，`aria-live="polite"`）、`details[data-viz-table]`（`数据表`）、空数据 `data-empty`、caption |

**共同契约**：`<figure class="viz" data-viz>`；`<canvas data-chart="…" role="img" aria-label="…" tabindex="0">`；颜色从 CSS 自定义属性读取（`getComputedStyle`/token 读取），主题变化重绘；`ResizeObserver` + DPR；空数据/未观察显式；`prefers-reduced-motion` 下无动画。

**与研究的对应关系**：
- 已落地：时序图（AV-6）、实时观测（AV-7，SSE 由 `/api/v1/observability/stream` 提供）、接口/挂载点/路径拓扑（AV-1 的部分）、DNS 查询路径（AV-4 的部分，受后端能力限制）、流量/会话摘要（AV-3 的部分）。
- 未实现、不主张：AV-8 地图、AV-9 3D/WebGL 拓扑、NAT/conntrack 会话表（无后端）、逐查询缓存命中来源（无后端）、`Donut`、`PathFlow`、`PoolMatrix`、`Topology3D` 组件。
- 缺口视图（19 个）不显示伪造运行数据；以 `GapState` + 示意蓝图（`evidence="illustrative"`）呈现。

**降级与无障碍**：WebGL2 → Canvas 2D → DOM 表/文本；`role="img"` + `aria-label` + 键盘读数 + 图例 + `数据表`；颜色不作唯一通道（状态字形 + 证据形状）；图表不放在 `chrome` 表面（浅色 chart-2 对 chrome 4.37:1 < 4.5）。

**样式与令牌**：`webui/charts.css` 已删除；图表样式在 `webui/css/40-viz.css`，随 `webui/css/*.css` 经 `build_css.py` 合成为 `style.css`；图表 8 色为 `--semantic-color-chart-1..8`（深/浅双主题，对 canvas/card/inset 全部 ≥4.5:1，见 [`visual-spec.md`](../ui/visual-spec.md) §7）。

**文档**：现行规则见 [`webui-redesign.md`](../ui/webui-redesign.md)、[`visual-spec.md`](../ui/visual-spec.md) §6–§7、[`information-architecture.md`](../ui/information-architecture.md) §5；本文 §4 与 §10 的旧建议保留为研究时点记录，不再作为现行依据。
