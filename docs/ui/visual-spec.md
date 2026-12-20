# Loimi 管理 Web UI：视觉规范（v0.8.0）

状态：**v0.8.0 完整重构的现行视觉规范**。设计基线已落为令牌、生成器与样式源；视图实现与验收进行中，验收证据待集成验证后填写（由 lead 记录真实命令与结果）。本文是令牌的**唯一规范来源**；机器可读镜像为 [`webui/design-tokens.json`](../../webui/design-tokens.json)，由 [`webui/build_tokens.py`](../../webui/build_tokens.py) 校验并生成 [`webui/design-tokens.css`](../../webui/design-tokens.css)；若两者不一致，以本文为准并报告 lead 修正 JSON，不得静默改 JSON 或 CSS。

**v0.1.0 与 v0.7.0 的取值表已整体作废**（旧深色 `#0A0B0D` 表面、`#7FA8F0` 强调、`#4FD1C5` 双域强调、`webui/charts.css`、A/B 双域模式与表格优先的呈现规则均不再有效）。变更与撤销清单见文末「变更记录」。

配套文档：
- [`webui-redesign.md`](./webui-redesign.md) — v0.8.0 重构公开基线（六条硬要求、IA、组件、状态、缺口政策、验证计划）
- [`information-architecture.md`](./information-architecture.md) — 12 个域 + 门禁、39 个规范路由、命令面板与路由约定
- [`view-design.md`](./view-design.md) — 39 个视图的问题、首屏键、状态、端点与能力落点（机器生成）
- [`capability-ledger.md`](./capability-ledger.md) — 62 个能力 ID 的覆盖与缺口（机器生成）
- [`design-framework.md`](./design-framework.md) — 131 条可判定标准（v0.8.0 未重写标准）
- [`data-contract.md`](./data-contract.md) — 实体、L1 词表、证据四档与 DOM 数据属性契约
- [`scope-inventory.md`](./scope-inventory.md) — 62 个能力 ID 的覆盖分母与呈现分类

---

## 0. 计算口径与不变量

本文全部数值由 [`webui/build_tokens.py`](../../webui/build_tokens.py) 的同一组公式计算；任何改色必须重算并保持下列不变量。

| 用途 | 公式 | 阈值 |
| --- | --- | --- |
| 相邻表面亮度差 | sRGB 0–255 上 `B = 0.2126×R + 0.7152×G + 0.0722×B`，取相邻表面 `|ΔB|` | **≥ 8**（Loimi 自定加严条款，非业界标准；出处只能写「Loimi 自定」） |
| WCAG 对比度 | sRGB 每通道线性化（`c ≤ 0.04045` 时 `c/12.92`，否则 `((c+0.055)/1.055)^2.4`），相对亮度 `0.2126R + 0.7152G + 0.0722B`，比值 `(L1+0.05)/(L2+0.05)` | 正文与元信息 **≥ 4.5:1**；主文本 **≥ 12:1**；非文本（控件边框、焦点）**≥ 3:1**；主按钮文字 **≥ 4.5:1**；图表色对 canvas/card/inset **≥ 4.5:1** |
| 状态底色块分离度 | CIELAB D65 的 `|ΔL*|`，宿主为 `card` | **∈ [5.0, 7.5]**，目标 6.0 |
| 字号 | 仅允许 24 / 22 / 15 / 13 / 12 px | 12px 为绝对下限，不允许 11 / 11.5 / 12.5 |

**方向由主题定义**：深色 `chrome → canvas → card → inset` 逐级变亮；浅色 `chrome → canvas → card` 逐级变亮到白，第四层 `inset` **反向变暗**（凹陷 / 内嵌）。`inset` 是「内嵌槽」角色：深色下比 `card` 亮，浅色下比 `card` 暗。

**实际相邻**：`inset` 只允许落在 `card` 之上。浅色下 `inset #EAF0F7` 对 `chrome` 仅 4.79、对 `canvas` 仅 7.42，均不足 8；深色下 `inset` 对 `canvas` 为 21.37，但按语义仍以 `card` 内嵌为主。

**判负方式**：任一不变量不满足即视为设计未落地；`build_tokens.py validate()` 与 `tests/webui/test_style.py` 按上述公式断言。不得用「近似」「视觉上够」替代数值判定。

---

## 1. 表面色阶

### 1.1 深色（主设计基线）

| 令牌 | 值 | 亮度 B | 相邻 ΔB | 相邻对比度 | L* | 用途 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `chrome` | `#06090F` | 8.80 | — | — | 2.43 | 顶栏、侧栏 |
| `canvas` | `#0D131B` | 18.30 | **+9.51** | 1.069:1 | 5.69 | 页面底 |
| `card` | `#151D28` | 28.09 | **+9.79** | 1.100:1 | 10.49 | 卡片、面板、表头、抽屉、对话框、浮层 |
| `inset` | `#1E2937` | 39.67 | **+11.58** | 1.153:1 | 16.19 | 内嵌槽：输入框、pill、hover、表头内嵌、状态底色块的禁用宿主 |

### 1.2 浅色

| 令牌 | 值 | 亮度 B | 相邻 ΔB | 相邻对比度 | L* | 用途 |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `chrome` | `#E6EBF2` | 234.44 | — | — | 92.86 | 顶栏、侧栏 |
| `canvas` | `#F4F7FB` | 246.65 | **+12.21** | 1.115:1 | 97.11 | 页面底 |
| `card` | `#FFFFFF` | 255.00 | **+8.35** | 1.075:1 | 100.00 | 卡片、面板、表头、抽屉、对话框、浮层 |
| `inset` | `#EAF0F7` | 239.23 | **−15.77**（反向） | 1.147:1 | 94.54 | 内嵌槽（只落在 `card` 之上） |

**浅色 `canvas → card` 为 8.35，是全表最弱一档**：面板/卡片必须叠加第二通道（1px `line` 描边；实现中 `.panel`、`.kpi` 等使用 `--semantic-color-line-subtle`）。该补强不得推广为其他相邻对的例外。

**禁止**：把 `card` 当作比 `#FFFFFF` 更亮的层；浅色下把 `inset` 直接铺在 `canvas` 或 `chrome` 上；用状态底色块替代表面层级。

---

## 2. 文字、线条、焦点与强调

对比度按 §0 公式计算；每列取实际承载该令牌的表面。`text-primary` 的 12:1 是 Loimi 自定加严门槛（WCAG AA 正文为 4.5:1）。

### 2.1 深色

| 令牌 | 值 | chrome | canvas | card | inset | 下限 | 用途 |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| `text-primary` | `#F2F5FA` | 18.24 | 17.07 | **15.52** | **13.46** | ≥12:1（自定） | 主文本、表格主值、状态词 |
| `text-secondary` | `#B3BDCC` | 10.50 | 9.83 | 8.94 | **7.75** | ≥4.5:1 | 次文本、说明句、图例 |
| `text-tertiary` | `#8E9AAA` | 6.98 | 6.53 | 5.94 | **5.15** | ≥4.5:1 | 元信息、表头、ID、坐标轴、caption |
| `text-disabled` | `#626D7C` | 3.79 | 3.55 | 3.23 | 2.80 | 豁免（禁用态） | 仅禁用态，不承载正文 |
| `line` | `#252F3D` | 1.47 | 1.38 | 1.25 | 1.09 | 装饰，无下限 | 行间、区块分隔、网格 |
| `line-strong` | `#6E7A8A` | 4.57 | 4.27 | 3.89 | **3.37** | ≥3:1（1.4.11） | 可交互控件边框、坐标轴 |
| `focus` | `#8FD8F5` | 12.63 | 11.82 | 10.75 | **9.32** | ≥3:1（1.4.11） | 焦点环（2px + 2px offset） |
| `accent` | `#6FD3F2` | 11.65 | 10.90 | 9.91 | **8.60** | ≥4.5:1 | 链接、当前导航指示条、选中条、hover 描边 |
| `accent-solid` | `#5BC6E8` | — | — | 8.63（对 card） | — | — | 主按钮实底、唯一视觉焦点 |
| `on-accent` | `#04151C` | — | — | 对 `accent-solid` **9.46** | — | ≥4.5:1 | 实底强调色之上的文字 |

### 2.2 浅色

| 令牌 | 值 | chrome | canvas | card | inset | 下限 | 用途 |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| `text-primary` | `#0E1218` | 15.67 | 17.48 | **18.78** | **16.37** | ≥12:1（自定） | 主文本、表格主值、状态词 |
| `text-secondary` | `#3F4A59` | 7.51 | 8.37 | 8.99 | **7.84** | ≥4.5:1 | 次文本、说明句、图例 |
| `text-tertiary` | `#5A6676` | 4.87 | 5.43 | 5.84 | **5.09** | ≥4.5:1 | 元信息、表头、ID、坐标轴、caption |
| `text-disabled` | `#8A94A2` | 2.56 | 2.86 | 3.07 | 2.68 | 豁免（禁用态） | 仅禁用态 |
| `line` | `#D5DDE8` | 1.14 | 1.27 | 1.37 | 1.19 | 装饰，无下限 | 行间、区块分隔、网格 |
| `line-strong` | `#6B7684` | 3.85 | 4.30 | 4.62 | **4.02** | ≥3:1（1.4.11） | 可交互控件边框、坐标轴 |
| `focus` | `#0B5C8A` | 6.02 | 6.71 | 7.21 | **6.29** | ≥3:1（1.4.11） | 焦点环（2px + 2px offset） |
| `accent` | `#0E6C85` | 5.01 | 5.58 | 6.00 | **5.23** | ≥4.5:1 | 链接、当前导航指示条、选中条、hover 描边 |
| `accent-solid` | `#0E5F76` | — | — | 7.20（对 card） | — | — | 主按钮实底、唯一视觉焦点 |
| `on-accent` | `#F4FCFE` | — | — | 对 `accent-solid` **6.93** | — | ≥4.5:1 | 实底强调色之上的文字 |

**`on-accent` 是独立角色**：表达「实底强调色之上的文字」，不得用 `text-primary` 替代（浅色下会翻成深色字，失去对比度）。主按钮、危险确认按钮、选中 pill 等「实底 + 反白字」一律使用 `accent.on-solid`。

**hover 规则**：主按钮 hover 使用 `accent`（深 `#6FD3F2` / 浅 `#0E6C85`）配 `on-accent`，对比度深 10.87:1、浅 5.77:1。

**边框策略**：层级首先靠表面色差；`line` 只用于行间/区块/网格；`line-strong` 用于可交互控件边框与坐标轴；面板/卡片在浅色下用 1px `line` 补强。

---

## 3. 状态色与状态字形

### 3.1 状态色（fg / bg 对）

`fg/bg` 用于 `Notice`、`Chip`、状态底色块内嵌；`fg/card` 用于状态色不经底色直接落在卡片上的情况。状态底色块只允许落在 `card` 上（见 §3.3）。

| 主题 | 状态 | 前景 | 底色 | fg/bg | fg/card | fg/inset | bg 对 card ΔL* | bg L* |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| 深 | success | `#5FCB93` | `#0F2D25` | **7.35** | 8.44 | 7.32 | **5.57** | 16.06 |
| 深 | warn | `#E0A95C` | `#302714` | **7.01** | 8.08 | 7.00 | **5.66** | 16.16 |
| 深 | danger | `#E8797F` | `#4E121B` | **5.24** | 6.03 | 5.23 | **5.67** | 16.16 |
| 深 | handoff | `#B7A2F2` | `#282447` | **6.60** | 7.64 | 6.63 | **5.85** | 16.34 |
| 深 | info | `#6FC0D4` | `#0E2B38` | **7.15** | 8.21 | 7.12 | **5.54** | 16.04 |
| 浅 | success | `#0B6B3F` | `#DFF6E8` | **5.80** | 6.58 | 5.74 | **5.08** | 94.92 |
| 浅 | warn | `#7A4B00` | `#FFEED0` | **6.49** | 7.41 | 6.46 | **5.28** | 94.72 |
| 浅 | danger | `#9A1F28` | `#FFECED` | **7.10** | 8.07 | 7.04 | **5.11** | 94.89 |
| 浅 | handoff | `#4B2F91` | `#F3EEFF` | **8.74** | 9.93 | 8.66 | **5.08** | 94.92 |
| 浅 | info | `#0B5A6B` | `#DDF5F9` | **6.88** | 7.81 | 6.81 | **5.04** | 94.96 |

全部 `fg/bg` ≥ 4.5:1；全部底色块对 `card` 的 `|ΔL*|` 落在 [5.0, 7.5]；最低 `fg/card` 为深色 danger 的 6.03:1、浅色 success 的 6.58:1。

### 3.2 12 个 L1 状态词与字形（唯一词表，封闭）

词表来源：[`data-contract.md`](./data-contract.md) §R3；映射来源：[`webui/src/evidence.rs`](../../webui/src/evidence.rs)。**形状是独立通道**，与颜色、文字并列；任何状态不得只靠颜色。

| L1 词 | 形状 | 标记档位 | 色调 | 语义 |
| --- | --- | --- | --- | --- |
| `运行中` | 实心圆点 | 弱 | success | 用户意图开启且实际工作 |
| `已停用` | 空心环 | 弱 | neutral | 关闭（意图为关） |
| `降级` | 实心菱形 | 强 | warn | 系统观察到的异常 |
| `需恢复` | 实心方 | 强 | danger | 配置改过但实际未生效 |
| `未知` | 虚线空心环 | 强（不可观察为弱） | neutral | 无法观察；不得使用状态色 |
| `交接中` | 半实心圆 | 强 | handoff | 交接进行中 |
| `等待批准` | 空心菱形 | 强 | warn | 等待人工批准 |
| `未安装` | 斜杠 | 弱 | gap | 能力未编译/未安装 |
| `不支持` | 虚线方 | 弱 | gap | 明确不支持 |
| `设计未实现` | 点线方 | 弱 | gap | 产品尚未实现（设计阶段） |
| `尚未核查` | 细空心环 | 弱 | gap | 文档未核查 |
| `暂不可用` | 断环 | 弱 | gap | 暂时不可用 |

**字形规则**：
- **强标记 ≤ 3 / 屏**（计法：强标记状态字形；弱标记不计入；超出必须给聚合计数 + 一个入口，不得静默弱化）。
- `未知` 必须用空心/虚线形状 + 中性前景（`text-secondary`）+ 文字 `未知`，不得占用任何状态色；`运行中` 使用弱标记实心绿点，`已停用` 使用弱标记空心环；旧规范「正常态无点、success 不得用于当前正常」已被 v0.8.0 字形映射取代（见文末变更记录）。
- 网关返回词表外的值时，`StatusGlyph` 显示 `未知` 并在旁保留网关原词（`.status-foreign` 文本 + `title` 提示），不得翻译成某个状态色。
- 状态色**不得**作强调色、**不得**可点击；强调色**不得**作状态色。
- 状态底色块是可选第四通道；灰度化去掉底色后，状态仍须由文字 + 形状判定。

### 3.3 状态底色块摆放

- **只允许落在 `card` 上**。深色下五个底色块对 `inset` 的 `|ΔL*|` 仅 0.03–0.16（完全糊在一起），对 `canvas` 为 10.34–10.65（超出 [5.0, 7.5]），对 `chrome` 为 13.61–13.92；浅色下对 `canvas` 2.16–2.39、对 `chrome` 1.86–2.10、对 `inset` 0.19–0.42。
- `Notice` 默认不用底色块，使用左缘 2px 竖条 + 文字；`Chip` 可用状态底色块，但必须落在 `card` 内的卡片/面板上。
- 状态色只标「需要处置」的强标记；弱标记与缺口形使用中性/缺口色，不占状态色。

### 3.4 证据四档

证据词与形状是封闭集合（`data-evidence` 四值）。未知或缺失的证据显示 `尚未核查`，不补零、不编造。

| 证据值 | 词 | 形状 | 深色前景 | 浅色前景 | 深色对 card / canvas / inset | 浅色对 card / canvas / inset |
| --- | --- | --- | --- | --- | --- | --- |
| `observed` | 直接观察 | 实线块 | `#5FCB93` | `#0B6B3F` | 8.44 / 9.28 / 7.32 | 6.58 / 6.13 / 5.74 |
| `derived` | 确定性推导 | 虚线块 | `#6FC0D4` | `#0B5A6B` | 8.21 / 9.03 / 7.12 | 7.81 / 7.27 / 6.81 |
| `inferred` | 推断 | 点线块 | `#E0A95C` | `#7A4B00` | 8.08 / 8.88 / 7.00 | 7.41 / 6.90 / 6.46 |
| `illustrative` | 示意（非事实） | 斜线填充块 | `#8E9AAA` | `#5A6676` | 5.94 / 6.53 / 5.15 | 5.84 / 5.43 / 5.09 |

**规则**：
- 证据徽标必须同时含文字与形状，不只靠颜色；四档不得合并。
- 每个图表、每个数据块标注证据档；缺口视图的蓝图必须标 `illustrative`（示意（非事实））。
- 未观察字段显示 `未观察`（或 `尚未核查`），不得以 0、空串、默认值或「—」冒充已观察。
- 证据徽标与能力矩阵的 `S/I/D/U/N/W` 是两套轴，不得互相换算或共用图例（见 [`requirements-mined.md`](./requirements-mined.md) R-119、R-212）。

---

## 4. 字号与字体

仅 5 档字号，**12px 为绝对下限**；禁止 11 / 11.5 / 12.5 或任意其他 px。

| 档 | 字号 / 行高 | 字重 | 字体栈 | 用途 |
| --- | --- | ---: | --- | --- |
| H1 | 24px / 1.25 | 600 | UI | 页标题 |
| H2 | 15px / 1.4 | 500 | UI | 区块标题、图表标题、面板标题 |
| body | 13px / 1.45 | 400 | UI | 正文、表格主值、状态词 |
| meta | 12px / 1.4 | 400 | Mono | 元信息、表头、ID、时间、图例、坐标轴 |
| number | 22px / 1.1 | 600 | Mono | KPI 数字（每屏 ≤3 个） |

**字体栈**（系统实际安装 Noto CJK 与 Adwaita；不使用 Inter / JetBrains Mono）：
- UI：`"Noto Sans CJK SC", "Noto Sans SC", "Adwaita Sans", system-ui, sans-serif`
- Mono：`"Noto Sans Mono CJK SC", "Adwaita Mono", ui-monospace, monospace`

**`font:` 简写顺序固定为 `weight size/line-height family`**（`build_tokens.py` 生成；`tests/webui/test_style.py` 断言该正则）。示例：`600 24px/1.25 "Noto Sans CJK SC", …`。

**数字与标识**：数字、ID、时间、字节、速率一律使用 Mono 字体与 `font-variant-numeric: tabular-nums`；不逐页拼接数字字符串，格式化由 [`webui/src/fmt.rs`](../../webui/src/fmt.rs) 统一提供。

---

## 5. 间距、尺寸与布局

### 5.1 令牌值

| 项 | 值 | 令牌 |
| --- | --- | --- |
| 间距阶 | 4 / 8 / 12 / 16 / 20 / 24 / 32 / 40 / 48 / 64 | `--primitive-dimension-space-*` |
| 页边距 | 28 | `--semantic-space-page` |
| 卡内距 | 20 | `--semantic-space-card` |
| 卡间距 | 20 | `--semantic-space-card-gap` |
| 区块间 | 20 | `--semantic-space-section` |
| 页底留白 | 32 | `--primitive-dimension-page-bottom-space` |
| 圆角 | 4 / 6 / 10 | `--primitive-dimension-radius-*` |
| 描边 | 0 / 1 / 2 / 3 | `--primitive-dimension-border-*` |
| 焦点环 | 2px + 2px offset | `--semantic-focus-width` / `--semantic-focus-offset` |
| 触控目标 | 最小 24，触控 40 | `--primitive-dimension-target-*` |
| 行高 | 表格 44 / 密 36 / 双行 52；表头 32；导航 40 / 32 | `--component-table-*`、`--component-rail-row` |
| 壳尺寸 | 顶栏 52；侧栏 232 / 紧凑 64；域标签 40；抽屉 560（紧凑 480）；命令面板 640 | `--component-*` |
| 页面宽度 | 1440（响应式 1024）；判定视口 1440×900；单页高度上限 1200 | `--primitive-dimension-page-*` |

### 5.2 判定视口与首屏预算

- **判定视口：1440×900 内容区**。每个视图的 3–5 个操作者问题必须在首屏不滚动可答；`data-q` 元素必须落在 900px 高度内。
- 首屏高度预算：顶栏 52 + 页头约 90 + 首屏区 ≤ 700；单页高度上限 1200 约束整页，与首屏是两个独立量。
- 1440 视口下的几何：主列 1208，内容区最大 1440，扣除 28×2 页边距后实际内容宽 **1152**；两列各 568（gap 16），三列各约 373（gap 16）。
- 1024 视口下：完整侧栏时内容宽 736；`≤1023` 侧栏收为 64px 后内容宽 904；`≤1279` 页边距收为 20。
- 断点只允许已声明档位：**1279 / 1023 / 767 / 479**；`<1024` 为降级只读区（§10）。

### 5.3 信息密度与视觉层次

- **每个视图 3–5 个操作者问题**，首屏给出答案；答案用图表、矩阵、状态字形、KPI、紧凑读数承载，不用解释性段落。
- **每屏视觉焦点 1 个**（唯一 `accent-solid` 实底元素）；**主行动 ≤1**；**KPI ≤3**；**强标记 ≤3**；**独立主体 ≤4**（按卡片/面板计）。
- **数据区优先占满**：`.grid`、`.viz-grid`、`.panel` 与 `section[data-block]` 组合；用发丝线（`line`）分隔，不堆叠装饰性卡片；区块之间默认 20。
- 页面级文案 ≤1 句；信息块内默认 0 句解释性文字（§9）。
- 单屏禁止跨协议相加的会话数、单一健康分、全局配置版本等无 owner 聚合（`design-framework.md` P-3）。

---

## 6. 组件规格

所有组件在 [`webui/src/components/`](../../webui/src/components) 实现，样式在 [`webui/css/`](../../webui/css)；DOM 属性是浏览器测试与数据契约的接口。

### 6.1 壳与导航

| 组件 | 规格 | 关键 DOM / 行为 |
| --- | --- | --- |
| App bar | 高 52；`chrome` 底；sticky；品牌、标题、命令面板入口、脉冲条、主题切换、用户、会话、退出、窄屏菜单 | `<header data-appbar>`；`a[data-brand]`；`#command-palette-open`；`[data-pulse]` 内 `[data-pulse="gateway|sampler|proxy"]`（`data-state=ok|warn|danger|off`）；`[data-attention-count]`；`#theme-system/#theme-light/#theme-dark`；`#user-menu`；`#sign-out`；`#nav-toggle` |
| 域侧栏 | 宽 232；`≤1023` 收为 64 图标栏；`≤767` 变为抽屉；12 个可点击域；当前域 `aria-current="page"`；当前项左侧 2px accent 条；overview 显示待处置计数；底部版本号 | `<nav data-rail aria-label>`；`a[data-domain="<key>"]`；`[data-attention-count]` |
| 域标签栏 | 高 40；同域多视图时显示；当前视图 2px accent 下划线；`tab-kind` 小点标识 `implemented/partial/gap`（不靠颜色单独区分） | `<nav data-tabs>`；`a[data-tab-route="<route>"]`；`aria-current="page"` |
| 页头 | H1 标题 + 视图编号；面包屑；状态/证据/freshness 槽；≤1 句 `data-page-note`；右侧至多 1 个主按钮；gap 视图自动显示 `设计未实现` 弱标记 | `nav[data-breadcrumb]`；`h1[data-page-title]`；`[data-page-status]`；`[data-freshness][data-stale]`；`[data-page-note]`；`.page-header-actions` |
| 区块 | `section[data-block="<key>"]` + `h2`；块头可带 meta（证据/状态/图例）；块内不写解释性 `<p>` | `section[data-block]`；`.block-head`；`.block-body` |
| 命令面板 | 宽 640；`Ctrl/Cmd+K` 打开；空查询列出视图，非空查询过滤视图与能力（`视图`/`能力` 类标，能力跳 `/runtime/capabilities/{id}`）；`↑↓` 选择、`Enter` 打开、`Esc` 关闭；当前实现**未接入 operation** | `[data-palette][role="dialog"][aria-modal="true"]`；`#palette-input`；`[data-palette-result][role="option"]`；当前项 `aria-selected` |

### 6.2 数据与状态组件

| 组件 | 规格 | 关键 DOM / 行为 |
| --- | --- | --- |
| `StatusGlyph` | 7px 标记 + 词（词盒 88px）；12 词表；形状 + 文字 + 色调；弱/强由词决定，可显式覆盖；词表外值显示 `未知` 并保留原词 | `span.status[data-l1][data-weak][data-shape][data-tone]`；`.status-mark`；`.status-word` |
| `EvidenceBadge` | 四档证据词 + 形状块；未知值显示 `尚未核查` | `span.evidence[data-evidence="observed|derived|inferred|illustrative"][data-shape]`；`.evidence-mark` |
| `Kpi` | 每屏 ≤3；label 12、value 22 mono、可选 unit/trend/hint；其余紧凑读数用 `.stat-inline`，不得套 KPI 样式 | `.kpi[data-kpi][data-tone]`；`.kpi-value`；`.kpi-trend[data-direction]` |
| `Button` | primary 实底 `accent-solid` + `on-accent`；secondary `inset` 底 + `line-strong` 边框；ghost；danger（`status-danger` 底/字/边框，仅确认对话框与不可逆确认）；最小高度 40；圆角 6；焦点环 2px/2px | `button.button.primary|secondary|ghost|danger`；`disabled`；`aria-busy` |
| `Chip` | 高 24；圆角 4；中性底 `inset`；状态色调可用 fg/bg 对 | `.chip[data-tone]` |
| `Notice` | 左缘 2px 竖条 + 文字；默认无底色块；danger 用 `role="alert"`，其余 `role="status"` | `.notice[data-tone]` |
| `DataTable` | **仅用于逐行逐列查值或字段对比**；表头 32 吸顶；行高按 44/36/52 档（紧凑表更密）；数字右对齐 mono；caption 供读屏；横向滚动容器 | `[data-table]`；`.table-scroll`；`tr[data-row-key]`；`th[scope]` |
| `Drawer` | 宽 560（紧凑 480）；右侧滑出；Esc 关闭；`#drawer-close`；焦点陷阱；`aria-labelledby` | `aside[data-drawer][role="dialog"]`；`#drawer-close` |
| `Dialog` | 宽 ≤560；`aria-modal="true"`；Esc 关闭；danger 确认按钮仅在此处 | `div[data-dialog][role="dialog"][aria-modal="true"]`；`#dialog-title` |
| `Toast` | 单条；`role="status"`；成功/危险用边框色区分 | `[data-toast][role="status"]`；`.toast-host` |
| `Field` / `ErrorSummary` | `label[for]`；错误 `aria-describedby` + `role="alert"`；提交失败焦点移入 `[data-error-summary][role="alert"]` | `.field[.invalid]`；`.field-error`；`[data-error-summary]` |
| `Segmented` | 单选分段；`role="radiogroup"`；`aria-checked`；当前项 card 底 + 1px 线 | `.segmented button[role="radio"]` |
| `EmptyState` / `Loading` / `ErrorState` / `GapState` | 空态区分真实空与未观察；加载 `aria-busy`；错误具名 kind/stage + 下一步 + 重试；缺口 `data-gap` + 示意标记 | `[data-empty-state]`；`[data-loading]`；`[data-error-state]` 含 `[data-error-kind]` `[data-error-message]` `[data-error-next]` `[data-retry]`；`[data-gap="true"][data-gap-status]` |
| `Freshness` | 观察时刻 + 过期标志；stale 用 warn 色并带文字 `已过期` | `[data-freshness][data-stale="true|false"]` |
| `KeyValue` / `CodeBlock` / `CopyButton` / `RelativeTime` | 精确值、命令、复制、相对时间；时间 title 保留原始 RFC3339 | `.kv`；`.code-block`；`time.timestamp` |

### 6.3 图表与可视化组件

当前已实现的图表组件（`webui/src/components/viz/`）：`TimeSeriesChart`、`BarChart`、`Heatmap`、`Timeline`、`TopologyGraph`、`MetricRaster`（WebGL2，失败回退 Canvas 2D）、`Sparkline`、`VizDataTable`，以及共用 `VizFrame`。设计契约中的 `Donut`、`PathFlow`、`PoolMatrix`、`Topology3D` 尚未实现，**不主张**其存在。

**每个图表组件的契约**：
- 外壳 `<figure class="viz" data-viz="<title>">`，含标题、证据徽标、canvas 容器、图例（适用时）、键盘读数 `[data-viz-readout][aria-live="polite"]`、`details[data-viz-table]`（summary 为 `数据表`）与可选 caption。
- `<canvas data-chart="series|bars|heatmap|timeline|topology|raster|sparkline" role="img" aria-label="…" tabindex="0">`。**当前实现**：`TimeSeriesChart` 支持键盘读数（`ArrowLeft/Right/Home/End`）并渲染 `data-viz-readout`；`TopologyGraph` 支持键盘选择节点；`BarChart`/`Heatmap`/`Timeline`/`MetricRaster` 提供 canvas 焦点与 `数据表`，尚未接入方向键读数。交互图补齐键盘读数属于待实现契约。
- 颜色从 CSS 自定义属性读取（`getComputedStyle` 或 token 变量），主题切换后重绘；`ResizeObserver` 监听容器尺寸并重绘；DPR 缩放。
- 缺口不得插值、不得补零：`None` 样本断线；gap 区用 `inset` 底 + 标签；未观察值显示 `未观察`；空数据渲染 `data-empty` 文案。
- `MetricRaster` 优先 WebGL2；上下文不可用/丢失时回退 Canvas 2D；不得因 WebGL 失败阻断页面。
- 精确值一步可达：`数据表` 披露、抽屉或浮层；数据表是精确值通道，不是「图形等价物」的默认替代。
- `prefers-reduced-motion: reduce` 下无动画/过渡；图表不做自动滚动动画。

**DOM 契约**：`data-viz-table`、`data-viz-readout`、`role="img"`、`aria-label`、`data-empty`、`data-renderer`（raster）、`data-chart`。

---

## 7. 图表调色板与规则

### 7.1 八色序列

图表序列色从 `--semantic-color-chart-1..8` 读取，按顺序分配；颜色只表示**序列/类别身份**，不得表示状态（状态用状态色 + 字形）。

| # | 深色 | 深色对 canvas / card / inset / chrome | 浅色 | 浅色对 canvas / card / inset / chrome |
| --- | --- | --- | --- | --- |
| 1 | `#6EA8FE` | 7.72 / 7.02 / 6.09 / 8.25 | `#1F5FBF` | 5.67 / 6.09 / 5.31 / 5.08 |
| 2 | `#3FD0B8` | 9.70 / 8.82 / 7.65 / 10.37 | `#0B7A6B` | 4.87 / 5.24 / 4.56 / 4.37 |
| 3 | `#F2B45C` | 10.18 / 9.25 / 8.03 / 10.87 | `#8A5A00` | 5.52 / 5.93 / 5.17 / 4.95 |
| 4 | `#C79BF2` | 8.35 / 7.59 / 6.58 / 8.92 | `#6B3FA8` | 6.74 / 7.24 / 6.31 / 6.04 |
| 5 | `#F27A8A` | 7.04 / 6.40 / 5.55 / 7.52 | `#A8222B` | 6.67 / 7.17 / 6.25 / 5.99 |
| 6 | `#9AD86B` | 11.02 / 10.02 / 8.69 / 11.78 | `#3F6B1A` | 5.87 / 6.31 / 5.50 / 5.27 |
| 7 | `#5CC8E8` | 9.66 / 8.79 / 7.62 / 10.33 | `#0F6B7D` | 5.72 / 6.14 / 5.35 / 5.13 |
| 8 | `#F2915C` | 7.97 / 7.25 / 6.29 / 8.52 | `#9A4A12` | 5.81 / 6.25 / 5.44 / 5.21 |

**校验范围**：图表色对 `canvas`、`card`、`inset` 全部 ≥ 4.5:1。深色最小值为 5.55（chart-5 对 inset），浅色最小值为 4.56（chart-2 对 inset）。**图表不得放在 `chrome` 上**：浅色 chart-2 对 chrome 为 4.37:1，低于 4.5。

### 7.2 图形规则

1. **图形优先**：结构、趋势、分布、关系、异常用图表/拓扑/时间线/矩阵/栅格；**不以表格为默认呈现**。
2. **表格只在逐行逐列精确查值或字段对比时使用**；不得把表格当「图形的等价物」来替代图形。
3. **精确值一步可达**：图表的 `数据表` 披露、抽屉或浮层；不能要求用户从像素反推数值。
4. **每个图形标注证据档**（直接观察/确定性推导/推断/示意）；无数据不补零、不插值、不画虚构对端/互联网/流量动画。
5. **图形须比表格多给可判读洞察**：趋势、形状、分布、排序、关联、异常；只换皮不增加洞察的图不算交付。
6. **降级**：WebGL2 不可用 → Canvas 2D；Canvas 不可用 → DOM 表/文本；数据缺失 → `未观察`；空数据 → 空态文案。降级不得丢证据标签与数据表。
7. **无障碍**：`role="img"` + `aria-label`、键盘可达、`aria-live` 读数、图例、数据表、reduced-motion；颜色不是唯一通道。
8. **禁止**：在图表上直接放写按钮（写入口在表单/抽屉/对话框）；用状态色画序列；把示例数据当真实数据；把 GeoIP/布局位置当事实。

---

## 8. 主题规则

- **属性**：`html[data-theme="system|light|dark"]`；`color-scheme` 同步设置（`system` 时按 `prefers-color-scheme` 解析为 light/dark）。
- **首屏前**：[`webui/index.html`](../../webui/index.html) 在 `<head>` 内联同步脚本读取 `localStorage["loimi.theme"]` 并设置 `data-theme` 与 `color-scheme`；不得在首绘后由客户端脚本再设主题（FOUC 缺陷）。
- **默认**：`system`（跟随系统）；深色是主设计基线；三档切换由顶栏 `radiogroup` 提供（`#theme-system/#theme-light/#theme-dark`），`aria-checked` + roving tabindex。
- **存储**：`localStorage` 键 `loimi.theme`，值 `system|light|dark`；不存任何秘密。
- **CSS 生成**：`design-tokens.json` 中 primitive 双主题值由 `build_tokens.py` 生成 `light-dark(<light>, <dark>)`；`html[data-theme]` 与 `color-scheme` 决定解析结果。
- **Canvas/WebGL**：CSS 自定义属性不能直接消费；图表在绘制时读取计算值（`getComputedStyle`/token 读取），主题切换后重绘；不得在 Rust 中硬编码主题色（仅允许回退值）。
- **主题一致性**：深/浅两套都必须满足 §0 不变量；不得只验证深色；不得按域更换语义色。
- **禁止**：第三方字体/图片/请求；用 `prefers-color-scheme` 之外的方式推断主题；把主题偏好写进 URL 或服务端状态。

---

## 9. 文案预算

**原则：更多信息，更少解释性文字。** 可决策信息由图形、布局、视觉编码、状态字形与证据徽标承载。

| 位置 | 预算 | 说明 |
| --- | --- | --- |
| 页面级（`PageHeader.note`） | **≤ 1 句** | 缺口说明 `gap_note`、安全说明、状态、证据、错误、无障碍文本豁免 |
| 信息块（`section[data-block]`） | **默认 0 句** | 禁止解释性 `<p>`；允许标签、数值、状态词、图例、证据徽标、`data-gap-note`、`data-error-*`、`data-a11y`、`.viz-caption`、`.viz-legend` |
| 错误 | 必须给下一步 | `ErrorState` 输出 kind/stage、message、next step、retry；不得只给红色错误 |
| 缺口 | `data-gap-note` | 说明缺什么、为什么、下一步；蓝图标 `illustrative` |
| 禁止的旧假设 | — | 「本机浏览器」「本机终端」「本机 CLI」「本地改配置重启」等措辞不得出现 |

**每个视图 3–5 个操作者问题**：写在 [`webui/views.json`](../../webui/views.json)，由 `build_views.py` 生成 [`view-design.md`](./view-design.md)；每个问题在首屏有对应 `data-q` 键。问题以问号结尾，答案必须是值/状态/图，不得是解释段落。

---

## 10. 可访问性与降级只读

### 10.1 可访问性

- **对比度**：按 §0/§2/§3/§7 的下限；正文与元信息 ≥4.5:1，主文本 ≥12:1，非文本控件/焦点 ≥3:1，主按钮文字 ≥4.5:1，图表色对 canvas/card/inset ≥4.5:1。
- **焦点**：`:focus-visible` 2px `focus` 色环 + 2px offset；`:focus:not(:focus-visible)` 不显示；焦点不被遮挡；抽屉/对话框/命令面板焦点管理，Esc 关闭并归还焦点。
- **键盘**：所有交互可 Tab 到达；分段/主题/命令面板/图表/拓扑支持方向键；表格不强制网格漫游（虚拟滚动 + ARIA 仍为 `design-framework.md` F-11 待证项）。
- **语义**：`<html lang="zh-CN">`；`main#main`；跳转链接 `.skip-link`；`nav[aria-label]`；`aria-current="page"`；`aria-busy`；`aria-live="polite"`；`role="status"`/`role="alert"`；`aria-modal="true"`；`label[for]`；`aria-describedby`；错误摘要焦点。
- **颜色不作唯一通道**：状态有形状 + 文字；证据有形状 + 文字；图表有图例 + 数据表 + 读数；矩阵有文字/图案。
- **动效**：`prefers-reduced-motion: reduce` 下关闭动画与过渡；无自动播放的连续动画。
- **触控目标**：最小 24px；主要控件 40px。
- **文本替代**：canvas `role="img"` + `aria-label`；装饰性 SVG `aria-hidden`；图表数据表为真实 `<table>`；`sr-only` 用于仅读屏文本。

### 10.2 <1024 降级只读

- **视口 < 1024 为未声明视口 = 降级只读区**：只读呈现必须可用；所有写入口必须显式禁用并给出具名原因 `[data-readonly-reason]`（共用判定为 `write_entry_allowed` / `readonly_reason`，原因文本包含 `1024`；视图实现须接入该判定与属性）。
- **不新增视图、不声明 <1024 布局基线**；侧栏收为 64px 图标栏；`≤767` 侧栏变抽屉；`≤767` 单列；表格放入 `.table-scroll` 横向滚动；页面不得横向溢出。
- **只读不是离线**：<1024 降级只读不等于离线缓存/离线包；离线与离线包能力未实现，不在 v0.8.0 主张内。

---

## 11. 与实现层的边界

| 事项 | 归属 |
| --- | --- |
| 令牌生成（`design-tokens.json` → `design-tokens.css`） | [`webui/build_tokens.py`](../../webui/build_tokens.py) |
| 应用样式合成（`webui/css/*.css` → `style.css`） | [`webui/build_css.py`](../../webui/build_css.py) |
| 视图元数据与生成文档 | [`webui/build_views.py`](../../webui/build_views.py) + [`webui/views.json`](../../webui/views.json) + [`webui/capabilities.json`](../../webui/capabilities.json) |
| 主题切换实现 | [`webui/src/theme.rs`](../../webui/src/theme.rs) + [`webui/index.html`](../../webui/index.html) 首屏前脚本 |
| 构建产物 | Trunk 输出 `design-tokens-*.css` + `style-*.css`；**不再有 `charts.css`**；`webui/dist/`（构建产物，gitignore） 仅含入口 HTML、两份 CSS、JS、Wasm |
| 构建入口 | `make webui-build` 先跑 `build_views.py --check`、`build_tokens.py --check`、`build_css.py --check`，再 `cargo build` 与 `trunk build --release`（见 [`mk/product/webui.mk`](../../mk/product/webui.mk)） |
| 组件实现 | [`webui/src/components/`](../../webui/src/components)（primitives、shell、viz） |
| 视觉规范 | 本文；`design-framework.md` 的 131 条标准不重写 |

**硬要求**：
1. **令牌以本文为唯一规范来源**；`design-tokens.json` 与本文不一致时报告 lead 修正 JSON，不得在别处另造同名令牌。
2. **主题必须在首屏前确定**；不得首绘后切换。
3. **CSS 只用令牌变量**，禁止裸 hex/rgb/hsl、写死字号、第三方 URL；Canvas 颜色从 token 读取。
4. **无兼容层**：旧 `charts.css`、旧 `style.css`、旧 `webui/src/ui.rs`、旧路由与旧组件不保留；旧路由不重定向（除域根与 `/` 外）。

---

## 12. 验收与证据

**验收证据待集成验证后填写（由 lead 记录真实命令与结果）。** 本节只给结构与判定项，不预填结果。

**规范与机器令牌的核对结果（2026-12-18，文档侧发现，待 lead 决定是否修 JSON）**：以下差异是 `webui/design-tokens.json` 的 `component` 层内部不一致；本文不静默改 JSON，也不把这些令牌当作已生效的判据：

| 令牌 | 机器值 | 应然值 | 说明 |
| --- | --- | --- | --- |
| `component.status.budget.strong-per-screen` | `1`（指向 `primitive.number.z.sticky-col`） | 3 | 上限见 §5.3；该令牌当前误指 z-index 槽位，CSS 未消费 |
| `component.button.count.primary-per-screen` | `1`（同上误指） | 1（正确值，但语义槽位错） | 当前恰好为 1；建议改为独立的数值令牌 |
| `component.kpi.count-per-screen` | `2`（指向 `primitive.number.z.sticky-head`） | 3 | 上限见 §5.3；CSS 未消费 |
| `component.viz.height.sm` / `height.md` | 均 `64px` | 未定义（图表高度由组件 prop 提供，默认 220 / 200 / 180 等） | 两个槽位重复且语义不明；当前未被 CSS/组件消费 |
| `component.card.border-width` | `0px` | 0（深色）/ 1px（浅色补强） | 浅色补强由 `.panel`/`.kpi` 的 `1px solid var(--semantic-color-line-subtle)` 承担；令牌未区分主题 |
| `component.chip.height` | `24px` | 24px | 与 `webui/css/20-components.css` 的 `.chip { height: 22px }` 不一致（实现取 22）；请 lead 决定统一到哪一侧 |

上述差异不影响 §0–§7 的色板、对比度、字号、间距与图表色板（这些已由 `build_tokens.py validate()` 与 `tests/webui/test_style.py` 守护）。

| 判定项 | 判定方式 | 证据（待填） |
| --- | --- | --- |
| 令牌不变量（表面 Δ≥8、文本对比、状态色 ΔL、图表色对比、字号集、字体栈） | `python3 webui/build_tokens.py --check`；`tests/webui/test_style.py` | 待填 |
| 样式合成与无裸色/无写死字号/无第三方 URL | `python3 webui/build_css.py --check`；`tests/webui/test_style.py` | 待填 |
| 生成文档与视图元数据一致（39 视图 / 62 能力 / 路由） | `python3 webui/build_views.py --check`；`tests/webui/test_view_contract.py` | 待填 |
| 图表契约（`data-viz-table`、`role="img"`、`data-viz-readout`、`aria-label`、ResizeObserver） | `tests/webui/test_charts.py` 与浏览器门禁 | 待填 |
| 39 视图 ready/error/empty 状态、首屏 `data-q`、无横向溢出、主题、键盘、reduced-motion、响应式 | `tests/webui/browser_test.py` | 待填 |
| 真实二进制与独立打包 | `tests/webui/single_binary.py`、`package_browser.py`、`wan_browser.py`、`multi_browser.py`、`make webui-package` | 待填 |

---

## 13. 变更记录（v0.8.0 撤销与取代）

| 项 | v0.1.0 / v0.7.0 旧值或旧规则 | v0.8.0 现行规则 |
| --- | --- | --- |
| 深色表面 | `#0A0B0D` / `#141619` / `#1D2024` / `#282C31`（`raised`） | `#06090F` / `#0D131B` / `#151D28` / `#1E2937`（`inset`，跨主题统一命名） |
| 浅色表面 | `#E7EBF0` / `#F5F7FA` / `#FFFFFF` / `#EFF3F8` | `#E6EBF2` / `#F4F7FB` / `#FFFFFF` / `#EAF0F7` |
| 深色文本 | `#EDEFF2` / `#A8AFB9` / `#8A93A0` / `#5E6B7A` | `#F2F5FA` / `#B3BDCC` / `#8E9AAA` / `#626D7C` |
| 浅色文本 | `#14171B` / `#4A5462` / `#5F6B7A` / `#8A93A0` | `#0E1218` / `#3F4A59` / `#5A6676` / `#8A94A2` |
| 强调色 | 深 `#7FA8F0` / 浅 `#1D5FBF`；`accent-solid` 深 `#2A5FB8` / 浅 `#2A5FB8`；`accent-model` 双域色 | 深 `#6FD3F2` / 浅 `#0E6C85`；`accent-solid` 深 `#5BC6E8` / 浅 `#0E5F76`；`on-accent` 深 `#04151C` / 浅 `#F4FCFE`；**删除 `accent-model` 与双域强调色** |
| 状态底色块 | 旧 `#00180C` 等（ΔL*≈6） | 新 fg/bg 对（§3.1）；ΔL* 5.04–5.85，全部只落 `card` |
| 状态字形 | 「正常态无点」「success 不得用于当前正常」 | `运行中` = 弱实心绿点；`已停用` = 弱空心环；`未知` = 中性虚线环；强标记 ≤3（旧「正常态无点 / success 不得用于当前正常」的字面规则不再作为判据；弱/强标记与三子通道见 §3.2–§3.3） |
| 图表 | 无通用图表框架；图形是「同一响应的第二编码」；等价表格 | **撤销**；通用图表组件库（Canvas 2D / WebGL2 手写）；图形优先；表格仅查值/对比；精确值一步可达；`charts.css` 删除 |
| A/B 双域 | A 运维 / B 模型两套导航与模式指示器；`?mode=` | **撤销**；12 个域 + 门禁、39 个视图；无模式指示器；`data-contract.md` §4 旧域强调色作废 |
| 导航 | A 8 组 / 33 项；B 20 行 | 12 个 rail 域 + 门禁；39 个规范路由；域根重定向 |
| 布局值 | 页边距 24、卡内距 24、卡间距 32、区块 24；间距 4–40 | 页边距 28、卡内距 20、卡间距 20、区块 20、页底 32；间距 4–64；圆角 10/6 |
| 字号 | 5 档 24/22/15/13/12（沿用） | 5 档不变；字体栈改为 Noto Sans CJK SC / Noto Sans Mono CJK SC；简写顺序固定 |
| 主题 | 深色默认；`html[data-theme]` | 默认 `system`（深色为主设计基线）；`html[data-theme]`；首屏前脚本；`light-dark()` |
| 构建 | `charts.css` 单独链接；`style.css` 手写 | `design-tokens-*.css` + `style-*.css`；`style.css` 由 `webui/css/*.css` 合成；`charts.css` 不存在 |

**旧文档状态**：v0.1.0 与 v0.7.0 视觉表、`visual-spec.md` 旧 §0–§10、`webui/charts.css`、A/B 双域强调色、旧 `webui/src/ui.rs`/`lan_ui.rs`/`write.rs` 均不再作为现行依据；保留为历史记录。

**仍有效的旧标准（下限）**：对比度、12px 字号下限、相邻表面 Δ≥8、强标记 ≤3、主按钮 ≤1、KPI ≤3、视觉焦点 1、1440×900 判定视口、单页高度 ≤1200、证据四档、L1 12 词、不伪造数据、<1024 降级只读。
