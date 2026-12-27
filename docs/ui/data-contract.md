# UI 数据契约（跨页一致性基准）

状态：**设计提案；v0.8.0 更新（见 §6 与 §4 注）**。本文定义设计稿中所有跨页实体的**唯一标识、字段集与取值词表**。

> **v0.8.0 注**：R1（唯一前缀）、R3（L1 12 词表）、证据四档（observed / derived / inferred / illustrative）、`schema_version` 与「未观察不补零」继续有效；**§4 的旧域强调色（A 蓝 `#7FA8F0` / B 青 `#4FD1C5`）已随 A/B 双域撤销而作废**，现行强调色只有一个（深 `#6FD3F2` / 浅 `#0E6C85`，见 [`visual-spec.md`](./visual-spec.md) §2）。新增 §6「DOM 数据属性契约」：把同一份契约在客户端 DOM 上表达为 `data-*` 属性（浏览器测试与视图实现的接口）。

## 0. 为什么需要这份文档

40 个页面由多个 agent 分别绘制。实测诊断：

| 问题 | 实测 |
| --- | --- |
| 同一概念多套称谓 | `operation` 37 次 / `操作` 45 次 / `变更` 7 次；`capability` 19 / `能力` 88 |
| 同一实体跨页但属性不齐 | `node-hk-01` 在 A16 有协议、延迟、状态、revision；在 A17 只有矩阵格，无任何属性 |
| 自造实体语义漂移 | `v-lan-default` 在 A21 被当作 TLS/入口标识、A25 当作能力 scope、A24/A11/A09 当作 DNS 解析视图、A30 当作图表 scope |
| 198 个形似标识符中 48 个跨 3 页以上 | 无法判断哪个是真实体、哪个是示例值 |

**后果**：前端实现者无法从设计稿推导出数据结构，因为同一字段在不同页面含义不同。这正是"无法指导实现"的根因。

## 1. 三条规则

### R1 实体必须有唯一类型前缀

所有跨页实体使用固定前缀，**同一前缀只表达一种东西**：

| 前缀 | 实体 | 例 |
| --- | --- | --- |
| `L-` / `D-` / `P-` / `A-` | **固定能力 ID**（来自 `docs/capability-matrix.md`，62 个，一字不改） | `L-LAN-02` |
| `loimi.*.vN` | **运行组合能力 ID**（`capability_id`） | `loimi.dns.resolve.v1` |
| `v-` | **DNS 解析视图**（只有这一个含义） | `v-lan-default` |
| `node-` | **出口节点** | `node-hk-01` |
| `grp-` | **出口分组** | `grp-auto` |
| `ws-` / `srv-` | **网络设备** | `ws-01` |
| `if-` | **网络接口** | `if-lan0`（显示名 `lan0`） |
| `op-` | **operation** | `op-4c19` |
| `xchg-` | **HTTP 交换** | `xchg-8a24` |
| `sess-` | **协议会话** | `sess-7f35` |
| `rec-` | **调试录制** | `rec-201` |
| `mat-` | **证书材料** | `mat-3f22` |
| `iss-` | **签发操作** | `iss-...` |
| `g-` | **扩展运行代** | `g-1042` |
| `sub-` | **订阅** | `sub-...` |
| `zone-` | **权威区** | `zone-...` |

**禁止**：`v-lan-default` 不得出现在非 DNS 视图语境；`lan0:8443` 是 `if-lan0` 的监听，不是视图。

### R2 同一实体在所有页面必须字段齐

每个实体类型有固定的**最小展示字段集**。任一页面出现该实体，至少显示主键 + 状态；**详情页给全集**。

| 实体 | 最小字段（列表页） | 全集（详情页） |
| --- | --- | --- |
| 出口节点 `node-*` | id、协议链、端点、延迟、准入状态、**组归属** | + revision、最近探测时间、地址族×用途健康矩阵、transport 参数 |
| DNS 视图 `v-*` | id、解析角色、运行职能、上游作用域、缓存 id | + 规则数、命中率（带时间窗）、DNSSEC 四态 |
| 能力 `L-*/D-*/loimi.*` | id、owner、scope、五视图摘要 | + 依赖、资源 claim、热切换合同、operation |
| operation `op-*` | id、目标、阶段、开始时间、结果 | + 步骤、不可逆点、补偿、unknown 处置 |
| 设备 `ws-*` | id、地址、租约状态 | + 信任库（应用×CA）、TLS 客户端关系 |
| HTTP 交换 `xchg-*` | id、入口/视图、方法+路径、Attempt 数、状态 | + 处理链快照、尝试明细、关联会话 |

**关键**：A16 有的字段（协议、延迟、revision），A17 的同一节点行**必须也能显示**——哪怕以更紧凑的形式。

### R3 状态词表唯一（L1 判断词）

全库只用这一套。**不允许同义词**。

**本表只约束「词槽」**（L1 判断词）。各正交轴的取值——`desired/effective/applied/actual/operation` 五视图、执行结果三值、资源协调六态、操作结果八态、扩展生命周期六阶段、取数五态（`design-framework.md` S-9.3）——是**维度值（L2）**，归各自 owner 文档，不在本表内；其跨视图一致性由 `design-framework.md` 的 S-5.1 与 S-1.3（第二段"状态值"）承担。三层划分与投影表见本文 §R3.0。

| 概念 | 唯一词 | 禁止使用 |
| --- | --- | --- |
| 用户意图开启且实际工作 | `运行中` | 正常、已就绪、OK、active |
| 关闭（意图为关） | `已停用` | 关闭、disabled（中文语境）、inactive |
| 系统观察到的异常 | `降级` | 异常、warn、警告 |
| 配置改过但实际未生效 | `需恢复` | 待修复、异常、error |
| 无法观察 | `未知` | 不确定、unknown（中文语境）、?（单独用） |
| 能力未编译/未安装 | `未安装` | 缺失、missing |
| 明确不支持 | `不支持` | 不可用、N/A |
| 暂时不可用 | `暂不可用` | unavailable、稍后重试 |
| 产品尚未实现（设计阶段） | `设计未实现` | 未实现、待实现、TODO |
| 文档未核查 | `尚未核查` | U、未验证、待核查 |
| 交接进行中 | `交接中` | handing off、迁移中 |
| 等待人工批准 | `等待批准` | pending、待审 |

**特别注意**：
- `设计未实现` 与 `尚未核查` 不同。前者是产品没做，后者是文档没查清。
- `已停用`（用户关的）与 `默认关闭`（出厂设定）不同，**不得合并计数**。
  **修正（2026-12-06，F-2 裁定）**：`已停用` 是**状态词（L1）**，`默认关闭` 是它的**归因值（L3）**。二者不是两个词，是**两个槽位**。任何计数必须按 `(状态词, 归因)` 分组；**当归因改变主行动时，归因必须与状态词同屏可见，不得收进详情**（主行动不同 ⇒ 归因不得隐藏）。归因词表见 §R3.1。
- `不支持`（明确不做）与 `需恢复`（实现缺口）不同，**不得合并计数**。

### R3.0 三层与投影表（2026-12-06，F-1 裁定）

状态不是扁平枚举，分三层（`design-framework.md` S-1.18 是框架侧标准，本节是它的数据契约落点）：

| 层 | 是什么 | 成员来源 | 一致性要求 |
| --- | --- | --- | --- |
| **L1 判断词** | "这个主体现在怎么样、要不要我管" | 本文 §R3 的 12 词，**封闭** | 跨视图逐字一致、禁同义 |
| **L2 维度值** | 各正交轴的取值 | 各轴的 owner 文档（五视图、执行结果三值、资源六态、操作八态、扩展六阶段、取数五态） | 跨视图逐字一致，且必须引同一 owner 的结论，不得任一侧自行推导 |
| **L3 归因** | 值的来源 | 本文 §R3.1 的 4 值 | 与 L1/L2 正交；归因改变主行动时须与词同屏可见 |

**强制件：投影表 π : (L2 轴值组合, L3 归因) → L1 词**，三条可判定性质：

- **P1 可达集全定义**：每个**可达**组合（owner 文档能产生的组合）π 给出**恰好一个** L1 词；不可达组合由 owner 文档具名声明，**不得在界面上枚举**。
- **P2 主行动单值**：以 `(L1 词, L3 归因, 主体类型)` 为键，每键下只能对应**一个**主行动类。
- **P3 反向可逆**：从任一 L1 词可一步查到由哪些 L2/L3 值投影而来。

**新增词的门槛**：只有当某个**可达**组合的主行动类不落在现有 12 词覆盖的主行动类中时，才可加第 13 个词。`默认关闭` 不满足该门槛。

**投影表 π 的表体**：它是本文 §5 第 3 项「跨页校验脚本」的输入基线（表给脚本做 diff 基线，脚本给表做回归）。**表体随 owner 文档的轴值枚举稳定后补充**；在此之前，S-1.18 的判定按"表不存在即不通过"执行——这是刻意的：表不存在时无法声称"12 词够用"。

### R3.1 归因词表（L3，2026-12-06，F-2 裁定）

| 归因值 | 含义 | 与 `models/management/design.md:84` `resolution_origin` 的对应 | 与 S-4.10 四态的对应 |
| --- | --- | --- | --- |
| `默认` | 无任何层给出，取内建默认 | 未给值 | 未给值 |
| `继承` | 来自更低优先级层 | 继承 | 继承自下层 |
| `显式` | 本层显式给出（含显式给空值/假值/零） | 显式 false/0 | 显式给了空值/假值/零 |
| `读取失败` | 读取过程失败，值不可知 | 读取失败 / masked secret 读取失败 | 读取失败 |

**注意**：`masked secret` 不是归因值，它是**值的性质**（引用而非值），归 `S-4.10` 管。归因维只回答"这个值从哪来"。

**两条硬约束**：

1. **状态词与归因词是两个正交槽位**，不得合并成一个枚举（合并即 `design-framework.md` S-1.1 的违反）。
2. **计数身份 = (状态词, 归因)**：`已停用 + 默认` 与 `已停用 + 显式` 是两个可计数的桶，不得合并（R-147）；`ID-REGISTRY` 页必须把归因列进能力实体的字段全集（R-117）。

## 2. 示例数据规则

### 2.1 示例值必须标注

设计稿里的数字（延迟 38ms、命中率 62%、44 secure）都是**示例**，不是产品规格。

**要求**：
- 页面级说明里不得写成产品事实（"系统当前 57/62 运行中"）
- 具体数值可以出现在表格行里，但页面必须有一处声明"以下为示例数据"
- **不得引用参考实现的常量**（如 dae 的 4096、3600s）充当 loimi 的决定

### 2.2 跨页一致

同一实体在不同页面的属性值必须一致。例如：
- `node-hk-01` 在 A16 标 `38 ms`，A17 若显示延迟也必须是 `38 ms`
- `op-4c19` 在 A28 是"persisted"，在 B04 不能是"completed"

**若无法保证一致，就不要在多页重复该值**，只显示主键与状态，详情链接过去。

## 3. 中文/English 混用规则

### 3.1 术语层

- **能力 ID、字段名、状态值**：英文原样（`desired` / `running` / `capability_id`）
- **界面标签**：中文（`期望` / `运行中` / `能力 ID`）
- **不混用**：不要在同一位置既写 `running` 又写 `运行中` 当两个词用

### 3.2 标题层

页面标题格式统一：`中文 / English`
- 例：`接口与链路 / Interfaces`
- 例：`能力详情 / Capability detail`

**不统一的地方**（待修）：部分页面只有中文，部分中英并排，部分英文优先。

## 4. 已知违反项（历史；v0.8.0 已随重写作废）

> **v0.8.0 注**：本节列的是 v0.1.0–v0.7.0 旧设计稿的违反项；旧 UI 已整体重写，这些页面（A09/A11/A16/A17 等）与旧域强调色（A 蓝 / B 青）**不再存在**。**§4 的旧域强调色条款（A `#7FA8F0` / B `#4FD1C5`）作废**：v0.8.0 只有一个强调色（深 `#6FD3F2` / 浅 `#0E6C85`），域识别不靠按域换色；状态词表（§R3）与证据四档仍为现行契约。下表保留为历史记录。

| 问题 | 范围 | 严重度 |
| --- | --- | --- |
| `v-lan-default` 语义漂移（5 页 4 种含义） | A09/A11/A21/A24/A25/A30 | **P0** |
| `node-hk-01` 属性不齐（A16 有协议/延迟，A17 无） | A16/A17 | **P0** |
| 状态词 18 种写法 | 全库 | **P0** |
| 页面标题格式不统一 | 约 20 页 | P1 |
| `operation`/`操作`/`变更` 混用 | 全库 | P1 |
| 示例数据未标"示例" | 全库 | P1 |
| `capability`/`能力`/`cap` 混用 | 全库 | P2 |

## 5. 实施方式

这份契约不是"再画一遍"，而是：

1. **建一个 `ID-REGISTRY` 页**：列出所有跨页实体及其字段全集（作为设计稿的一部分，供前端开发者查阅）
2. **逐页对齐**：按 R2/R3 修正字段与词表
3. **跨页校验脚本**：同一实体的属性值在跨页必须一致，不一致即报错

第 1 项最关键——它把"散落在数页之间的一致性"变成**单一可查阅源**。

**v0.8.0 现状**：单一可查阅源改为机器生成——[`view-design.md`](./view-design.md)（39 视图的问题/首屏键/状态/端点/能力）与 [`capability-ledger.md`](./capability-ledger.md)（62 能力的覆盖与缺口），分别由 [`webui/views.json`](../../webui/views.json)、[`webui/capabilities.json`](../../webui/capabilities.json) 经 `webui/build_views.py` 生成；旧「ID-REGISTRY 页」不再作为独立页面。

---

## 6. DOM 数据属性契约（v0.8.0 新增：同一契约的客户端表达）

本节把 R1/R3、证据四档与状态/错误/缺口语义落到 DOM 的 `data-*` 属性上；浏览器测试与视图实现以这些属性为接口。属性是**契约的客户端表达**，不引入第二套词表或第二套证据轴。

| 属性 | 取值 | 所在元素 / 含义 | 对应规则 |
| --- | --- | --- | --- |
| `data-view-id` | `V-01`…`V-39` | 视图根（`main` 内）；声明当前视图 | 视图身份；与 `views.json` 一致 |
| `data-view-route` | 规范路由（如 `/network/interfaces`） | 视图根；声明当前规范路由 | 路由唯一性 |
| `data-view-state` | `ready` / `loading` / `error` / `empty` / `gap` | 视图根；当前呈现状态（`stale` 仍为 `ready`，由 `data-stale` 表达） | 状态可判定；五态不得混用 |
| `data-q` | `views.json` 的 `first_screen` 键 | 首屏答案元素；每个问题键对应一个 `data-q` | 每视图 3–5 个操作者问题、1440×900 首屏可答 |
| `data-block` | 区块 key | `section[data-block]`；区块身份 | 区块内不得放解释性 `<p>`（文案预算） |
| `data-l1` | 12 个 L1 词之一 | `span.status`；L1 判断词 | R3 唯一词表；词表外值显示 `未知` 并保留原词 |
| `data-weak` | `true` / `false` | `span.status`；弱/强标记（强标记 ≤3/屏） | 强标记预算 |
| `data-shape` | `dot` / `ring` / `diamond` / `square` / `unknown` / `half` / `diamond-open` / `slash` / `dashed-square` / `dotted-square` / `ring-open` / `broken-ring` | 状态字形或证据徽标形状 | 颜色不作唯一通道（形状 + 文字） |
| `data-evidence` | `observed` / `derived` / `inferred` / `illustrative` | `span.evidence` 与证据徽标 | 证据四档；未观察不补零 |
| `data-gap` | `true` | 缺口容器 | 缺口显式，不隐藏 |
| `data-gap-status` | `设计未实现` / `尚未核查` / `不支持` / `暂不可用` | 缺口容器；缺口词 | 缺口词来自 12 词表 |
| `data-error-state` | —（容器） | 错误态容器；内含 `data-error-kind`、`data-error-message`、`data-error-next` 与重试按钮（当前实现为 `Button`，未使用 `data-retry` 属性） | 错误必须具名 kind/stage 并给下一步 |
| `data-error-kind` / `data-stage` | 网关错误 kind / stage | 错误态；具名失败 | 不得把失败原因说得比网关更具体 |
| `data-empty-state` | —（容器） | 真实空态（与错误、未观察区分） | 空态 ≠ 错误 ≠ 未知 |
| `data-loading` | —（容器，`aria-busy="true"`） | 加载骨架 | 取数五态之一 |
| `data-stale` | `true` / `false` | `[data-freshness]`；观察是否过期 | stale 具名；不得把旧快照当当前状态 |
| `data-readonly-reason` | 具名原因文本（含 `1024`） | 写入口被禁用的位置 | `<1024` 降级只读；写入口禁用并具名 |
| `data-page-note` | ≤1 句 | 页头说明 | 页面级文案预算 |
| `data-gap-note` | 缺口/边界说明 | 缺口态或页头 | 豁免文案预算；说明缺什么/为什么/下一步 |
| `data-viz-table` | —（`details` 容器） | 图表精确值数据表 | 精确值一步可达 |
| `data-viz-readout` | 读数文本（`aria-live="polite"`） | 图表键盘读数 | 键盘可达 + 读屏 |
| `data-table` | —（`table`） | 精确值表格（仅查值/对比） | 表格不是默认呈现 |
| `data-chart` | `series` / `bars` / `heatmap` / `timeline` / `topology` / `raster` / `sparkline` | `canvas` 图表类型 | 图形优先；canvas `role="img"` + `aria-label` |
| `data-renderer` | `webgl2\|canvas2d` | `MetricRaster` 画布 | WebGL2 失败回退 Canvas 2D |
| `data-palette` / `data-palette-result` | — | 命令面板与结果 | 命令面板可达性 |
| `data-drawer` / `data-dialog` / `data-toast` | — | 抽屉 / 对话框 / Toast | 焦点、Esc、`role` 语义 |
| `data-tabs` / `data-tab-route` | — | 域标签栏与标签 | 当前视图 `aria-current="page"` |
| `data-rail` / `data-domain` | — | 域侧栏与域项 | 当前域 `aria-current="page"` |
| `data-pulse` / `data-pulse="gateway\|sampler\|proxy"` | `ok` / `warn` / `danger` / `off` | 顶栏脉冲条 | 壳层状态，不替代视图证据 |
| `data-freshness` | —（容器） | 观察时刻 | 与 `data-stale` 配合 |
| `data-row-key` | 实体主键 | 表格行 | 行身份可追溯 |
| `data-kpi` | 键 | KPI 元素（≤3/屏） | 每屏 KPI 上限 |

**约束**：
- 这些属性**不新增状态词或证据档**；`data-l1` 必须取 12 词之一，`data-evidence` 必须取四值之一。
- 视图根只允许一个 `data-view-state`；`stale` 不单独成为 `data-view-state` 值。
- 浏览器测试与视图实现只依赖本表与 [`visual-spec.md`](./visual-spec.md) §6 的 DOM 契约；新增/改名的属性必须同步本表。
- 具体实现见 [`webui/src/views/mod.rs`](../../webui/src/views/mod.rs)（`data-view-*`）、[`webui/src/components/primitives.rs`](../../webui/src/components/primitives.rs)（`data-l1`、`data-evidence`、`data-error-state`、`data-gap`、`data-empty-state`、`data-drawer`、`data-dialog`、`data-toast`、`data-table`）、[`webui/src/components/shell.rs`](../../webui/src/components/shell.rs)（`data-appbar`、`data-rail`、`data-tabs`、`data-breadcrumb`、`data-page-title`、`data-palette`）与 [`webui/src/components/viz/mod.rs`](../../webui/src/components/viz/mod.rs)（`data-viz-table`、`data-viz-readout`）。
