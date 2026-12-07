# 浅色主题业界实践研究

**研究日期**：2026-12-06
**研究对象**：Loimi 管理 WebUI 的**浅色主题层级机制**。直接动因是 [`visual-spec.md`](../ui/visual-spec.md) §10.3 登记的待决策 **D-1**——§0「相邻表面亮度差 ≥ 8」在浅色下结构性不可满足（`card = #FFFFFF` 已是亮度上限 255，再向上需要 263）。
**上游文档**：[`visual-spec.md`](../ui/visual-spec.md)（令牌与组件规格的唯一有效来源，本文**不修改**它）、[`styling-layer.md`](./styling-layer.md)（附录 B 的浅色候选值）。
**本文要回答的问题**：不要 Loimi 自己发明规则——**业界到底怎么处理浅色层级**，有什么可复用的做法、有什么是没有共识的。

> **整合状态（2026-12-06）**：本文的推荐「**C 的形式 + A 的内容**」已被采纳为 [`visual-spec.md`](../ui/visual-spec.md) §10.3 的 **D-1 裁定**；§6.2 的六项修改清单与 §6.3 的浅色令牌建议值已落进该文 §0 / §0.1 / §1 / §3 / §7 / §10.2 / §10.4。**本文结论未被改写。** 其中 `accent-model #00766A`、`warn`/`handoff`/`info` 三个状态色、五个状态底色块、`text-tertiary` 与 `canvas` 两个硬化值仍按本文原标注保留为 `[推导]` 候选，待设计侧逐值确认。逐条映射见 [`../ui/integrate-round4.md`](../ui/integrate-round4.md)。

**证据标记**（沿用本仓库惯例）：
`[P]` 一手已验证（官方文档原文 / 官方仓库源码 / 设计令牌源文件）· `[推导]` 本文用一手色值自行计算（公式均在文中给出，可复算）· `[无共识]` 业界做法分歧，明确列出各方立场 · `[NV]` 未验证。

**边界**：

1. 本文只研究**层级机制**（表面色阶、方向、阴影、描边），不做完整配色评审，不产出新品牌色。
2. 凡"某系统怎么做"的陈述都给出可核对的一手位置；凡数字都给出计算公式。
3. 本文的推荐**不改动任何既有规范文件**；§6.3 给出的浅色取值是**提案**，采纳时必须同步更新 `visual-spec.md` 的 §0、§0.1、§1 注、§7、§10.2、§10.3。
4. 行业**不存在**与 §0 等价的数量规则（见 §1.5、§4.3）——这不是取证失败，是事实本身。因此本文不假装业界有"数字阈值共识"，只报告能取证的部分。

**本文自己执行的验证**（区别于引用）：

| # | 验证 | 方法 | 结果 |
| --- | --- | --- | --- |
| V1 | 各系统浅色/深色表面色阶的**实际数值** | 从官方令牌源文件读取（`@carbon/themes` DTCG JSON、`@fluentui/tokens` 编译产物、Primer 发布 CSS、Ant 主题算法源码、M3 SCSS 令牌、Radix/Apple 官方表） | 见 §三各表，全部为原始 hex [P] |
| V2 | 各系统"相邻台阶"在 §0 公式下的量级 | 用 `0.2126R+0.7152G+0.0722B`（0–255）逐对计算 | 浅色 3.00–31.93，深色 4.14–43.14（实测极值）；主表面色阶中位数 8.00 / 11.00 [推导] |
| V3 | 浅色"卡片/页面"是不是都靠表面色差 | 检查 Fluent Card 样式源码、Ant `colorBgElevated` 派生算法 | Fluent 卡片 = `colorNeutralBackground1` + `shadow4`；Ant 浅色 elevated == container [P] |
| V4 | 阴影在两种主题下的等效强度 | 把 `rgba(0,0,0,α)` 合成到各主题基色上算 Δ亮度 | 光面 α=0.04 → Δ10.0；暗面 α=0.24 → Δ7.9 [推导] |
| V5 | 业界浅色方案有没有 WCAG 违规 | 对 8 个系统逐个算三段文本/描边的对比度 | Ant `colorTextTertiary` 3.36:1、shadcn `--muted-foreground` 对 `--muted` 4.349:1、shadcn `--ring` 2.584:1 **均不达 AA** [推导] |
| V6 | WCAG 是否对主题有特殊条款 | 全文检索 Understanding 1.4.3 / 1.4.11 | "theme" / "light mode" / "dark mode" 出现次数 **0** [P] |

---

## 结论摘要

1. **层级机制本身没有"深色提亮、浅色压暗"的固定方向——方向由主题决定，且规律是「逐层远离背景色」。** Material 3 的 `tonalElevation` 文档原文是最直接的证据："a higher the elevation will result in a **darker color in light theme and lighter color in dark theme**" [P]。Carbon 把同一件事写成两套 layering model：「In the light themes, layers **alternate between White and Gray 10** with each added layer. In the dark themes, layers **become one step lighter** with each added layer.」[P] 所以"深色=提亮"只是这句规律在深色下的一个特例，不是普适规则。
2. **浅色主题撞"白色天花板"是普遍问题，业界有三种成熟解法，且没有一种是"要求更亮的第四层"：** ①**页面压暗、内容用白**（Ant `colorBgLayout #F5F5F5` → `colorBgContainer #FFFFFF`；Carbon Gray 10 主题 `$background #F4F4F4` → `$layer-01 #FFFFFF`；M3 把纯白留给 `surface-container-lowest`，`surface` 只取 tone 98）；②**页面用白、区块压暗**（Carbon White 主题 `$background #FFFFFF` → `$layer-01 #F4F4F4`；Fluent `bg1 #FFFFFF` → `bg2…6 #FAFAFA…#E6E6E6`；Primer `default #FFFFFF` → `muted #F6F8FA`；shadcn `--background #FFFFFF` → `--muted #F5F5F5`）；③**第四层不新增更亮色，而是变成"凹陷/inset"**——Primer `bgColor.inset`（两主题都比 default 暗）、M3 填充输入框用 `surface-container-highest`（浅色下比 surface **暗** 23.14）、Radix step 2/3、Carbon `$layer-01`（在 White 主题里就是"比背景暗的一层"）。**共同点是：谁拿纯白是选择，但"比最亮表面再亮一级"这件事没有任何系统做过。** [P]
3. **浅色主题的层级不只有"表面色阶"一条路，业界有五种手段，且最常见的是「色阶 + 阴影/描边」而非单纯色阶。** Fluent 2 的 Card 直接是 `backgroundColor: colorNeutralBackground1` + `boxShadow: shadow4`（同一填充色，靠阴影分离）；Ant 浅色下 `colorBgElevated` **等于** `colorBgContainer`，分离完全靠阴影 [P]。Loimi 现行「零描边、纯表面色差」是 Carbon/Radix 一脉的做法，可行但**放弃了阴影这条通道**，代价是对色阶精度的要求更高。
4. **阴影在浅色下"更省"而不是"要更强"——这是本文纠正的一个常见误解。** Primer 浅色阴影 alpha 0.04–0.32、深色 0.24–1.0；Fluent 浅色 0.12/0.14、深色 0.24/0.28；Ant 浅色用黑、深色改用 **白色** `rgba(255,255,255,0.2)` [P]。原因可量化：黑色 α=0.04 叠在 `#FFFFFF` 上把亮度压低 **10.0**，而 α=0.24 叠在 `#1D2024` 上只压低 **7.9** [推导]。**所以把深色阴影的 alpha 搬到浅色会得到脏而重的阴影，而不是"更清晰"。**
5. **浅色下真正的高发缺陷是"前景色不够"，而不是"表面色差不够"。** 业界实测：Ant `colorTextTertiary` 对白 **3.36:1**（< 4.5）、shadcn `--muted-foreground` 对 `--muted` **4.349:1**（< 4.5）、shadcn `--ring` **2.584:1**（< 3:1）、Carbon `border-subtle-00` **1.32:1**、Primer `borderColor-default` 浅色 **1.43:1** [推导]·[P]。前三项是真的 AA 违规，说明"主流系统也会在浅色掉链子"，Loimi 不该照抄这些值。
6. **WCAG 2.2 对主题完全中立，且根本不对"表面色阶"提任何要求。** Understanding 1.4.3 / 1.4.11 全文 0 次提及 theme / light mode / dark mode [P]；1.4.11 只约束**可交互控件边界、状态、有意义的图形**要达到 3:1，并且明确把 "3D drop-shadow" 视为被吸收、把 hover 类附加处理称为 supplemental [P]。也就是说：**§0 的「相邻差 ≥ 8」是 Loimi 自定的、超出 WCAG 的规则**（业界无人提出等价数量规则 → 该数字**无共识**），WCAG 只兜住前景。
7. **双主题架构的业界共识是「两套取值 + 一套令牌名 + 一条主题相关子句」。** Carbon："Tokens are universal and never change across themes. Roles cannot be changed between themes."——变的是 value [P]；Primer 用单一令牌加 `org.primer.overrides.dark` [P]；shadcn/Tailwind 在 `:root` 与 `.dark` 下用**完全相同的令牌名**、不同取值 [P]；`light-dark()` 已 Baseline（2024-05 起）[P]。**没有系统维护两套"规则"，但每个系统都把"层级方向"这一条写成了分主题的。** 这正是 D-1 需要的形式。

**一句话答复 D-1**：选 **C 的形式 + A 的内容**——把 §0 改写为「相邻且**实际相邻**的表面，亮度差 **|Δ| ≥ 8**，**方向由主题定义**」，浅色方向为 `chrome < canvas < card`（递增到白），第四层 `raised` 从"更高一级"改为 **`inset`（凹陷）**、方向反转。**不选 B**：放宽阈值既无业界依据（浅色台阶实测 3.00–31.93，**并不比深色宽松**——同口径中位数 8.00 vs 11.00），也不解决"没有更亮处可去"这个方向性问题。

---

## 一、深色与浅色的层级机制差异

### 1.1 机制是"逐层改变色调"，方向由主题给出

各系统表述方式不同，但机制是同一个：**层级 = 同一组色相下的色调步进**，每加一层就沿调色板走一步。

**Material 3（最明确的表述）** [P]

`androidx.compose.material3.Surface` 的 `tonalElevation` 参数文档（`compose/material3/.../Surface.kt`）：

> When [color] is [ColorScheme.surface], a higher the elevation will result in a **darker color in light theme and lighter color in dark theme**.

`ColorScheme` 的 `surfaceDim` / `surfaceBright` 文档进一步说明这两个角色是**跨主题恒定**的：

> `surfaceBright` — A surface variant that is **always brighter** than surface, **whether in light or dark mode**.
> `surfaceDim` — A surface variant that is **always dimmer** than surface, **whether in light or dark mode**.

这两句合起来是关键：**"更高层"的方向是主题相关的，但"背离表面"的方向是主题无关的。** `surfaceDim` 在浅色下比 surface 暗、在深色下也比 surface 暗；`surfaceBright` 在两主题下都更亮。层级的本质不是"更高就更亮"，而是**"更高就离背景更远"**。

**Carbon（分主题写两段规则）** [P]

`carbondesignsystem.com/elements/color/overview/`，Layering model 一节：

> In the light themes, layers **alternate between White and Gray 10** with each added layer.
> In the dark themes, layers **become one step lighter** with each added layer.

并给出具体实例：

> White theme: uses White as the global background color and is layered first with components using **Gray 10** backgrounds. The second layer uses White and the third layer used Gray 10.
> Gray 100 theme: uses Gray 100 as the global background color and is layered first with components using **Gray 90** backgrounds. The second layer uses Gray 80 and the third layer used Gray 70.

注意两个细节：①浅色下第二层（layer-02）**回到白**，也就是**来回振荡**，不是单调；②深色下 layer-01/02/03 是 90/80/70 **每一步变亮**。**同一个令牌名 `$layer-01`，在浅色是 #F4F4F4（比背景暗），在深色是 #262626（比背景亮）。**

**Fluent 2（"更亮的中性色承载主焦点"）** [P]

> Use **lighter neutrals on surfaces** to highlight areas of primary focus and create a sense of hierarchy.
> The Fluent palettes are often used to indicate interaction states on components. Generally, a component will get **darker as someone interacts with it**, from the lightest rest state, to a darker hover, all the way to the darkest selected state.
> Platform distinction: Windows interaction states currently **treat color in reverse**; controls will get lighter as a person interacts with them.

第三句很重要：Fluent 自己承认交互方向是**平台约定**而非普适法则，且 Windows 与 Fluent 网页规范**相反**。这直接说明"提亮/压暗"没有跨平台的唯一答案。

**Ant Design（浮层在深色下变亮，浅色下不变）** [P]

`components/theme/interface/maps/colors.ts` 的 `colorBgElevated` JSDoc：

> 浮层容器背景色，在暗色模式下该 token 的色值会比 `colorBgContainer` 要**亮一些**。例如：模态框、弹出框、菜单等。
> in dark mode the color value of this token will be a little **brighter** than `colorBgContainer`.

反过来说：**浅色模式下它不比 container 亮**。源码证实（`components/theme/themes/default/colors.ts` vs `dark/colors.ts`）：

| 令牌 | 浅色派生 | 深色派生 |
| --- | --- | --- |
| `colorBgLayout` | `getSolidColor(base, 4)` → `#F5F5F5` | `getSolidColor(base, 0)` → `#000000` |
| `colorBgContainer` | `getSolidColor(base, 0)` → `#FFFFFF` | `getSolidColor(base, 8)` → `#141414` |
| `colorBgElevated` | `getSolidColor(base, 0)` → **`#FFFFFF`（同 container）** | `getSolidColor(base, 12)` → `#1F1F1F` |

**浅色下 `colorBgElevated === colorBgContainer`，两者靠阴影分离**（§2.2）。

**Radix Colors（两套量表方向相反）** [P]

同一套 12 步语义（1 应用背景、2 微妙背景、3–5 组件背景、6–8 描边、9–10 实底、11 低对比文本、12 高对比文本）在 `gray` 与 `grayDark` 两个文件里，**light 量表从 1 到 12 递减亮度，dark 量表从 1 到 12 递增亮度**：

| 步 | light `gray` | light 亮度 | dark `grayDark` | dark 亮度 |
| ---: | --- | ---: | --- | ---: |
| 1 | `#FCFCFC` | 252.00 | `#111111` | 17.00 |
| 2 | `#F9F9F9` | 249.00 | `#191919` | 25.00 |
| 3 | `#F0F0F0` | 240.00 | `#222222` | 34.00 |
| 4 | `#E8E8E8` | 232.00 | `#2A2A2A` | 42.00 |
| 5 | `#E0E0E0` | 224.00 | `#313131` | 49.00 |

（亮度列为 §0 公式，`[推导]`）。**同一语义位 `3` 在浅色是暗于背景的 #F0F0F0，在深色是亮于背景的 #222222。**

**Apple HIG（承认不是反相）** [P]

> The color palette in Dark Mode includes **dimmer background colors and brighter foreground colors**. It's important to realize that these colors **aren't necessarily inversions** of their light counterparts: while many colors are inverted, some are not.

且 iOS 的 `systemGray1…6` 在浅色下**越往后越亮**（#8E8E93 142.36 → #F2F2F7 242.36），深色下**越往后越暗**（#8E8E93 142.36 → #1C1C1E 28.14）——**同序号的灰度角色在两种主题下走相反方向** [推导]。

### 1.2 方向核对：把 §0 的"深色递增"放进业界坐标系

Loimi 深色侧（`visual-spec.md` §1）是单调递增，相邻差 10.86 / 9.86 / 11.86。把同一公式套到各系统的表面上：

| 系统 · 主题 | 层级序列（低→高） | 相邻 Δ（§0 式） | 方向 |
| --- | --- | --- | --- |
| **Loimi 深色** | `#0A0B0D` → `#141619` → `#1D2024` → `#282C31` | +10.86 / +9.86 / +11.86 | 单调**变亮** |
| Material 3 深色 | tone 6 → 10 → 12 → 17 → 22 → 24 | +8.93 / +4.14 / +10.00 / +11.00 / +4.14 | 单调**变亮** |
| Carbon Gray 100 | `#161616` → `#262626` → `#393939` → `#525252` | +16.00 / +19.00 / +25.00 | 单调**变亮** |
| Carbon Gray 90 | `#262626` → `#393939` → `#525252` → `#6F6F6F` | +19.00 / +25.00 / +29.00 | 单调**变亮** |
| Radix `grayDark` 1→5 | `#111111` → … → `#313131` | +8.00 / +9.00 / +8.00 / +7.00 | 单调**变亮** |
| shadcn 深色 | `#0A0A0A` → `#171717` → `#262626` | +13.00 / +15.00 | 单调**变亮** |
| **Material 3 浅色** | tone 98 → 96 → 94 → 92 → 90 → 87 | **−5.43 / −4.64 / −7.00 / −6.07 / −8.00** | 单调**变暗** |
| **Carbon White 浅色** | `#FFFFFF` → `#F4F4F4` → `#FFFFFF` → `#F4F4F4` | **−11.00 / +11.00 / −11.00** | **交替** |
| **Carbon Gray 10 浅色** | `#F4F4F4` → `#FFFFFF` → `#F4F4F4` → `#FFFFFF` | **+11.00 / −11.00 / +11.00** | **交替** |
| Fluent 2 浅色 bg1→bg6 | `#FFFFFF` → … → `#E6E6E6` | **−5.00 ×5** | 单调**变暗** |
| Ant 浅色 layout→container | `#F5F5F5` → `#FFFFFF` | +10.00 | **变亮** |
| Primer 浅色 default→muted | `#FFFFFF` → `#F6F8FA` | **−7.28** | **变暗** |
| Radix `gray` 1→5 | `#FCFCFC` → … → `#E0E0E0` | **−3.00 / −9.00 / −8.00 / −8.00** | 单调**变暗** |

（全部 `[P]` 取色 + `[推导]` 计算。）

**读法**：深色侧 6/6 单一方向（变亮），浅色侧**方向不统一**——有变暗（M3、Fluent、Radix、Primer）、有交替（Carbon）、有"背景暗、内容亮"（Ant）。**所以"深色=提亮、浅色=压暗"这个说法只对了一半**：它正确描述了"从背景往内容走时，深色变亮、浅色变暗"，但**漏掉了浅色最常见的形态——卡片就是全场最亮（白），第四层只能往回走**。

### 1.3 关键纠正：层级不是"更亮"，是"离背景更远"

把上表重新按"整组表面相对谁"排列，规律就统一了：

| 系统 · 主题 | 最亮的表面 | 第二亮 | 第三 | 第四 | 谁在"往上" |
| --- | --- | --- | --- | --- | --- |
| Carbon White | `#FFFFFF`（$layer-02） | `#F4F4F4`（bg/layer-01/03） | — | — | 交替，无单调 |
| Carbon Gray 10 | `#FFFFFF`（$layer-01/03） | `#F4F4F4`（bg/layer-02） | — | — | 交替 |
| Fluent 浅色 | `#FFFFFF`（bg1） | `#FAFAFA`（bg2） | … | `#E6E6E6`（bg6） | bg 序号越大越暗 |
| Ant 浅色 | `#FFFFFF`（container/elevated） | `#F5F5F5`（layout） | — | — | 内容亮于页面 |
| Primer 浅色 | `#FFFFFF`（default） | `#F6F8FA`（muted/inset） | `#25292E`（emphasis） | — | muted 比 default 暗 |
| M3 浅色 | `#FFFFFF`（container-lowest, tone 100） | `#FEF7FF`（surface, 98） | 94 → 90 → 87 | — | container 序号越大越暗 |
| Radix 浅色 | `#FCFCFC`（step1） | `#F9F9F9`（step2） | step3–5 更暗 | step9 实底 | 步号越大越暗 |

**结论**：浅色主题里，`#FFFFFF` 已经是天花板，**所有系统都把"白"分配给了某一个角色，其余角色只能比它暗**。谁拿白，取决于"页 vs 卡"哪个是主体：

- **卡片优先**（Ant、Primer、shadcn、Fluent、Carbon Gray 10、M3）：页面是灰的，卡片是白的 → **卡片比页面亮**，第四层（inset/well）比卡片暗。
- **页面优先**（Carbon White）：页面是白的，卡片是 Gray 10 → **卡片比页面暗**，第三层回到白。
- **M3 的独特解法**：`surface` 取 **tone 98（#FEF7FF）而不是 100**，把纯白 `#FFFFFF` 留给 `surface-container-lowest`（tone 100）。这样"表面"本身不撞顶，还留一档 [P]。

**这正好解释了 Loimi 的困境**：Loimi 深色是"卡片优先 + 单调递增"，浅色照搬就成了"卡片 = 白 + 要求第四层更亮"——**两个条件同时成立时才无解**。业界没有任何系统同时要这两条。

### 1.4 为什么"深色能单调递增"而"浅色不能"

不是审美问题，是**色域几何**：

- 深色侧：`chrome` 亮度 10.93，到上限 255 有 **244.07** 可用；4 级只有 3 个相邻对，需要 3×8 = **24**——余量是需求的 10 倍，随便排。
- 浅色侧：`card` 必须取 `#FFFFFF`（即 255，顶部没有任何空间），所以 4 级里**向上的只有 3 级**，可用高度就是 `chrome → canvas → card` 这一段。**问题不在总量，而在 `canvas` 的位置**：Loimi `canvas = 246.79`，它到 `card` 只剩 **8.21**，于是 `chrome→canvas` 必须先吃掉 12.28，`chrome` 被压到 234.51——这两级是够的。真正卡住的是**第 4 级 `raised`：它在 `card` 之上，需要 ≥263，不存在**。

用 §0 公式表达：若要"4 级、每级 ≥8、方向**全部向上**"，则 `chrome` 必须 ≤ 255 − 3×8 = **231**，且 `raised` 必须 ≥263（不存在）[推导]。**注意这两个条件里任何一个都足以判死该方案**——`raised` 那条更根本，与 `chrome` 取值无关。**结论：浅色的"四级全向上"无解，不是某一级取色没调好。**

**准确的说法（避免一个常见误算）**：无解的是**"`card` 取纯白 + 还有一级要更高"这个组合**，不是"浅色不能有 4 级"。浅色的可行解只有两条：①**把背景压低、并把纯白让给某一级**——Carbon Gray 10 / Ant / M3 都是这么做的（页面灰、内容白；M3 更彻底：`surface` 取 tone 98，把 100 留给 container-lowest）；②**让第 4 级不向上**（inset/凹陷——Primer / Carbon White / M3 组件级）。**Loimi 现行 `card = #FFFFFF` 且 `raised` 要更高，所以只剩第 ②条路可走**——这才是 D-1 的真实约束。

**这个几何事实是 D-1 的根因，且是业界共有**（所以大家才发明了交替/inset/阴影）。反过来说：**B（放宽阈值）在几何上方向错了**——阈值降到 4 时，`chrome` 需 ≤ 255 − 3×4 = 243，看似松了；但 `raised` 仍须 ≥ 255+4 = 259，**依然不存在**。**任何"第 4 级必须比纯白更亮"的规则，无论阈值为多少都不可满足**——阈值只是让前三级更好排，救不了第 4 级。真正要改的是"第四级是否必须向上"（或把 `card` 从纯白让出去）。

### 1.5 层级方向有强共识；"数字阈值"无共识

| 命题 | 业界状态 | 证据 |
| --- | --- | --- |
| 相邻表面必须可辨（必须有台阶） | **强共识** | 8/8 系统都有明确的层级序列与取值差（§三） |
| 台阶方向由主题决定 | **强共识** | M3 `tonalElevation`、Carbon 两段 layering model、Ant elevated 仅深色变亮、Radix 两套量表、Apple 灰度反向 |
| 浅色下第四层是"凹陷/inset"而非"更高" | **共识（卡片优先流派）** | Primer `bgColor.inset`、Carbon `$layer-01 = Gray 10`、M3 填充输入框 `surface-container-highest`、Radix step 2–3、Fluent/Ant 靠阴影 |
| **给出"相邻差 ≥ N 亮度单位"的数量规则** | **无共识 —— 无人提出** | 8 个系统全部只给"方向 + 令牌序列"，把可辨性交给连续色阶与 WCAG 前景门槛。**检索范围内没有任何设计系统文档出现"相邻表面亮度差 ≥ N"这类条款。** |
| 浅色台阶的典型量级 | **有实测范围，无规定** | §0 式 Δ：M3 4.64–8.00、Carbon 11.00、Fluent 5.00、Radix 3.00–19.00、Primer 7.28、Ant 10.00、shadcn 10.00–15.00、Apple 10.00–31.93（§三）。**26 个主表面相邻对：中位数 8.00、均值 8.48、85% 落在 5–11 区间**（§3.9 注） |

**对 Loimi 的含义**：§0 的「≥ 8」**是自定规则，不是在抄业界**——这一点必须诚实写明。但它的**目的**（防止"糊成一片"）业界也认同，只是业界用"方向 + 连续色阶 + 前景门槛"来达成，没有用绝对亮度差。因此：**「≥8」可以保留为 Loimi 加严的自律条款，但不能声称它是业界标准；而"方向"必须补上主题子句**（这正是 C）。

---

## 二、浅色主题的层级表达手段

浅色主题可用的层级通道有五条。按业界使用普遍度排序：

### 2.1 表面色阶（surface ramp）——8/8 系统采用，是主通道

见 §1.1、§1.2 的完整表格。要点：

- 浅色台阶**比深色更小**：M3 浅色 4.64–8.00 vs 深色 4.14–11.00（同量级）；Fluent 浅色 5.00（固定）vs 深色 10.00–11.00（**深色是浅色的 2 倍**）；Carbon 浅色 11.00 vs 深色 16–25 [推导]。
- 台阶粗细由各家自定，**没有统一标准**：Fluent 用固定 5.00 的 hex 步进，其 ΔL\* 稳定在 1.73–1.76（**这才是"感知均匀"的做法**）；M3 用 tone 步进（ΔL\* 1.61–2.83）；Carbon 直接跨 11 单位。Loimi 若沿用 §0 式校验，需注意它**不是感知均匀**的度量（见 §4.1）。

### 2.2 阴影——浅色下最容易被误用的一条

**业界做法（Fluent / Ant 最清楚）** [P]：

- **Fluent 2**：Card 的填充色是 `colorNeutralBackground1`（`#FFFFFF`），**和页面同色**，分离完全靠 `boxShadow: tokens.shadow4`（`0 0 2px ambient, 0 2px 4px key`）。hover 时 `shadow4 → shadow8`。`appearance="filled-alternative"` 才改用 `colorNeutralBackground2`。
- **Ant**：浅色下 `colorBgElevated === colorBgContainer === #FFFFFF`，靠 `boxShadowCard`（`0 1px 2px -2px rgba(0,0,0,.16), 0 3px 6px 0 rgba(0,0,0,.12), 0 5px 12px 4px rgba(0,0,0,.09)`）分离。
- **Carbon / Radix**：明确**不靠阴影**（Carbon 是 surface + border 一脉，Radix 说明阴影用"饱和透明灰"）。

**alpha 值的方向（关键且反直觉）** [P]：

| 系统 | 浅色阴影 alpha | 深色阴影 alpha | 深色阴影颜色 |
| --- | --- | --- | --- |
| Fluent 2 `colorNeutralShadowAmbient` / `Key` | `0.12` / `0.14` | `0.24` / `0.28` | 黑 |
| Primer `shadow.resting.*` | `0.04`–`0.32` | `0.24`–`1.0` | 黑 |
| Ant `colorShadow` | `#000` | **`rgba(255,255,255,0.2)`** | **白** |
| Carbon `$shadow` | alpha `0.3` | alpha `0.8` | 黑 |
| Radix（文档描述） | "saturated, transparent gray" | "pure black" | 黑 |

**所有系统的浅色 alpha 都比深色低，而深色有的直接改用白影（Ant）。** 原因是等效强度：`[推导]`

| 基底 | α=0.04 | α=0.12 | α=0.24 | α=0.5 | α=1.0 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `#FFFFFF`（浅色卡片） | **Δ10.0** | Δ31.0 | Δ61.0 | Δ127.0 | Δ255.0 |
| `#F5F7FA`（浅色画布） | Δ10.0 | Δ29.8 | Δ59.1 | Δ123.1 | Δ246.8 |
| `#1D2024`（Loimi 深色卡片） | Δ1.0 | Δ3.8 | **Δ7.9** | Δ15.9 | Δ31.7 |
| `#141619`（Loimi 深色画布） | Δ1.0 | Δ2.8 | Δ5.1 | Δ10.9 | Δ21.8 |
| `#0A0A0A`（shadcn 深色底） | Δ0.0 | Δ1.0 | Δ2.0 | Δ5.0 | Δ10.0 |

**结论**：**浅色阴影用 0.04–0.14 就有 10–31 单位的可见落差；深色要用 0.24–1.0 才勉强到 8。** 所以"浅色阴影要更重"是错的——浅色反而要更轻，重了会脏。Loimi 现行"零阴影"是合法选择（Carbon/Radix 一脉），但代价是必须靠表面色阶承担全部层级（§2.1），也就更需要把 D-1 定清楚。

### 2.3 描边——分"装饰"与"可交互"两档，不能混用

WCAG 1.4.11 只约束**可交互控件的边界/状态**与**有意义的图形**到 3:1；**装饰性分隔线无最低要求**。业界严格按这条分档 [P]·[推导]：

| 系统 | 装饰/弱描边 | 对白背景 | 强/可交互描边 | 对白背景 |
| --- | --- | ---: | --- | ---: |
| Carbon White | `border-subtle-00` `#E0E0E0` | 1.32:1 | `border-strong-01` `#8D8D8D` | **3.32:1** |
| Carbon Gray 100 | `border-subtle-00` `#393939` | 1.57:1 | `border-strong-01` `#6F6F6F` | 3.60:1 |
| Primer 浅色 | `borderColor-default` `#D1D9E0` | 1.43:1 | —（1.4.11 由焦点环承担） | — |
| Primer 深色 | `borderColor-default` `#3D444D` | 1.92:1 | — | — |
| Ant 浅色 | `colorBorderSecondary` `#F0F0F0` | 1.14:1 | `colorBorder` `#D9D9D9` | 1.41:1 ⚠️ |
| shadcn 浅色 | `--border` `#E5E5E5` | 1.26:1 | `--ring` `#A1A1A1` | **2.58:1 ⚠️（<3:1）** |
| M3 浅色 | `outline-variant` `#CAC4D0` | 1.62:1 | `outline` `#79747E` | **4.33:1** |
| **Loimi 浅色（候选）** | `line` `#DCE2EA` | 1.30:1（对 card） | `line-strong` `#6B7684` | **4.62:1** |

**Loimi 现行的分档与业界最强的一档（Carbon/M3）一致，甚至更稳**（`line-strong` 4.62:1 vs Carbon 3.32:1、M3 4.33:1）。**不要照抄 Ant/shadcn 的 1.41/2.58**——那两个是真实的 AA 违规（§4.4）。

### 2.4 底色 + 描边组合

Carbon 的核心做法：容器 = `$layer-XX` 底 + `$border-subtle-XX` 边。Primer 同理（`bgColor.muted` + `borderColor-muted` = `#D1D9E0B3`，带 alpha 的描边）。Loimi 现行"卡片零描边"与这条相悖，但**与 Radix/Apple 一致**（靠色阶或材质）。判定：两者都可，但**不能只做一半**——要么纯色阶（则色阶必须够强）、要么色阶+描边（则描边必须有 3:1 当它是控件边界时）。Loimi 现状是"纯色阶 + 控件另用 `line-strong`"，**这是自洽的**。

### 2.5 半透明与材质（translucency / vibrancy）

Apple 的做法：用 materials（blur + vibrancy）表达结构层次，而不是靠表面色阶 [P]：

> Use standard materials and effects — such as blur, vibrancy, and blending modes — to **convey a sense of structure** in the content beneath Liquid Glass.
> **Help ensure legibility by using vibrant colors on top of materials.**

Ant 也有 `colorBgBlur: 'transparent'`；Radix 提供整套 alpha 量表。

**风险（必须写明）**：半透明表面的实际对比度**取决于背后内容**，WCAG 判定要按最差情况测。Apple 的对着法则是"在材质上用 vibrant 前景色"，即**把可达性责任放在前景**。Loimi 目前不用半透明；**建议继续不用**——数据密集型表格下，半透明的对比度无法静态保证。

### 2.6 各手段对 Loimi 的适用性

| 手段 | 业界使用度 | Loimi 现状 | 判定 |
| --- | --- | --- | --- |
| 表面色阶 | 8/8 | 已用（§1） | **主通道，D-1 必须定清方向** |
| 阴影 | 4/8（Fluent、Ant、Primer、Carbon） | **未用（零阴影）** | 可选；若启用，浅色 alpha ≤0.14，切勿搬深色值 |
| 描边（装饰） | 5/8 | 已用（`line`） | 保留，无需 3:1 |
| 描边（控件边界） | 8/8 | 已用（`line-strong` ≥3:1） | **必须保留，且按最差表面校验** |
| 底色 + 描边 | 3/8（Carbon、Primer、Ant） | 部分（Notice 竖条） | 可选，不必全面引入 |
| 半透明/材质 | 2/8（Apple、Ant 少量） | 未用 | **不建议引入**（对比度不可静态保证） |

---

## 三、主流设计系统的浅色方案（含具体色值对比表）

> 全部色值取自官方令牌源文件或官方文档表格；Δ 与 L* 为 `[推导]`（公式见 §4.1）。"亮度"列 = §0 公式（0–255）。

### 3.1 Material Design 3

**来源**：`material-components/material-web` 的 `tokens/versions/v0_192/_md-sys-color.scss` + `_md-ref-palette.scss`（M3 基线中性调色板）；`androidx.compose.material3` 的 `Surface.kt` / `ColorScheme.kt` 文档；`material-color-utilities` 的 HCT 说明 [P]。

**浅色（tone 递减 = 越高越暗）**

| 角色 | tone | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| `surface` | 98 | `#FEF7FF` | 249.07 | 97.96 | — | — | — |
| `surface-container-low` | 96 | `#F7F2FA` | 243.64 | 96.07 | −5.43 | −1.89 | 1.049:1 |
| `surface-container` | 94 | `#F3EDF7` | 239.00 | 94.46 | −4.64 | −1.61 | 1.042:1 |
| `surface-container-high` | 92 | `#ECE6F0` | 232.00 | 92.01 | −7.00 | −2.45 | 1.066:1 |
| `surface-container-highest` | 90 | `#E6E0E9` | 225.93 | 89.87 | −6.07 | −2.14 | 1.058:1 |
| `surface-dim` | 87 | `#DED8E1` | 217.93 | 87.03 | −8.00 | −2.83 | 1.079:1 |
| `surface-container-lowest` | 100 | `#FFFFFF` | 255.00 | 100.00 | +37.07 | +12.97 | 1.399:1 |

**深色（tone 递增 = 越高越亮）**

| 角色 | tone | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| `surface` | 6 | `#141218` | 18.86 | 5.85 | — | — | — |
| `surface-container-low` | 10 | `#1D1B20` | 27.79 | 10.18 | +8.93 | +4.33 | 1.089:1 |
| `surface-container` | 12 | `#211F26` | 31.93 | 12.24 | +4.14 | +2.06 | 1.048:1 |
| `surface-container-high` | 17 | `#2B2930` | 41.93 | 17.05 | +10.00 | +4.81 | 1.135:1 |
| `surface-container-highest` | 22 | `#36343B` | 52.93 | 22.15 | +11.00 | +5.10 | 1.170:1 |
| `surface-bright` | 24 | `#3B383E` | 57.07 | 24.02 | +4.14 | +1.87 | 1.064:1 |
| `surface-container-lowest` | 4 | `#0F0D13` | 13.86 | 3.94 | −43.21 | −20.08 | 1.675:1 |

**关键事实**

1. **`surface` 不是纯白，取 tone 98**——这是 M3 避免"白色天花板"的手法：纯白留给 `surface-container-lowest`（tone 100）[P]。
2. **`tonalElevation` 方向随主题反转**（引文见 §1.1）[P]。
3. **`surfaceDim` / `surfaceBright` 跨主题恒定语义**（引文见 §1.1）：`surfaceDim` 永远比 surface 暗、`surfaceBright` 永远比 surface 亮 [P]。
4. **组件级印证**：M3 填充式输入框（`_md-comp-filled-text-field.scss`）用 `surface-container-highest` 作底——浅色下比 surface **暗 23.14**（`#E6E0E9` 225.93 vs `#FEF7FF` 249.07，对比度 1.232:1），深色下比 surface **亮 34.07**（`#36343B` vs `#141218`，1.515:1）[P]·[推导]。**同一个令牌，两种主题下方向相反。**
5. **导航栏**用 `surface-container`（浅色 239.00 vs surface 249.07，Δ10.07，1.093:1）[推导]。
6. **前景达标**：浅色 `on-surface #1C1B1F` 对 surface **16.28:1**、`on-surface-variant #49454F` **8.88:1**、`outline #79747E` **4.33:1**；深色分别 14.35 / 10.91 / 5.87 [推导]。
7. HCT 的 tone 就是 **CIE L\***（`hct.ts` 注释："`L*` from L\*a\*b\* … L\*, or perceptual luminance can be calculated from Y"），且文档给出性质："A difference of **40** in HCT tone guarantees a contrast ratio **≥ 3.0**, and a difference of **50** guarantees **≥ 4.5**" [P]。**这是业界最接近"数值规则"的表述，但它是"感知亮度差 → 对比度保证"，不是"表面相邻差必须 ≥N"。**

### 3.2 Carbon Design System

**来源**：`@carbon/themes` 的 DTCG 令牌（`$schema: .../2025.10/format.json`，White/Gray10/Gray90/Gray100 四主题各一份 JSON）+ `@carbon/colors`；文档 `carbondesignsystem.com/elements/color/overview/` [P]。

**浅色（White 主题，卡片优先的反面：页面白、层灰）**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `$background` | `#FFFFFF` | 255.00 | 100.00 | — | — | — |
| `$layer-01` | `#F4F4F4` | 244.00 | 96.19 | −11.00 | −3.81 | 1.100:1 |
| `$layer-02` | `#FFFFFF` | 255.00 | 100.00 | +11.00 | +3.81 | 1.100:1 |
| `$layer-03` | `#F4F4F4` | 244.00 | 96.19 | −11.00 | −3.81 | 1.100:1 |

**浅色（Gray 10 主题，页面灰、层白）**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `$background` | `#F4F4F4` | 244.00 | 96.19 | — | — | — |
| `$layer-01` | `#FFFFFF` | 255.00 | 100.00 | +11.00 | +3.81 | 1.100:1 |
| `$layer-02` | `#F4F4F4` | 244.00 | 96.19 | −11.00 | −3.81 | 1.100:1 |
| `$layer-03` | `#FFFFFF` | 255.00 | 100.00 | +11.00 | +3.81 | 1.100:1 |

**深色（Gray 100 主题，单调变亮）**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `$background` | `#161616` | 22.00 | 7.25 | — | — | — |
| `$layer-01`（Gray 90） | `#262626` | 38.00 | 15.16 | +16.00 | +7.91 | 1.196:1 |
| `$layer-02`（Gray 80） | `#393939` | 57.00 | 23.97 | +19.00 | +8.81 | 1.310:1 |
| `$layer-03`（Gray 70） | `#525252` | 82.00 | 34.88 | +25.00 | +10.91 | 1.478:1 |

**深色（Gray 90 主题）**：`#262626 → #393939 → #525252 → #6F6F6F`，Δ +19 / +25 / +29（1.310 / 1.478 / 1.555:1）[推导]。

**逐字引文（三条，直接对 D-1 有用）** [P]：

> In the light themes, layers **alternate between White and Gray 10** with each added layer.
> In the dark themes, layers **become one step lighter** with each added layer.
> **Avoid use of midtones.**
> **Do not apply components that are darker than the background unless using high-contrast mode.**

**交互方向也是分主题的** [P]：

> For values between Black and Gray 70, interaction gets **lighter**.
> For values between Gray 60 and White, interaction gets **darker**.

**其他关键事实**：`$border-subtle-00` 浅色 `#E0E0E0`（1.32:1）、`$border-strong-01` 浅色 `#8D8D8D`（**3.32:1**）[推导]；`$text-primary` 浅色 `#161616`（**18.10:1**）、`$text-secondary` `#525252`（7.81:1）、`$text-helper` `#6F6F6F`（5.02:1）、`$focus`/`$link-primary` `#0F62FE`（5.00:1）[推导]；`$shadow` 浅色 alpha 0.3、深色 0.8 [P]。

### 3.3 Fluent 2（Microsoft）

**来源**：`@fluentui/tokens` 的 `alias/lightColor.ts`、`alias/darkColor.ts`、`alias/lightColorPalette.ts`、`utils/shadows.ts`、`utils/createLightTheme.js`、`utils/createDarkTheme.js`；`react-components/.../Card/useCardStyles.styles.ts`；文档 `fluent2.microsoft.design/color` [P]。

**浅色（bg 序号越大越暗，固定 −5.00）**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `colorNeutralBackground1` | `#FFFFFF` | 255.00 | 100.00 | — | — | — |
| `…Background2` | `#FAFAFA` | 250.00 | 98.27 | −5.00 | −1.73 | 1.044:1 |
| `…Background3` | `#F5F5F5` | 245.00 | 96.54 | −5.00 | −1.73 | 1.045:1 |
| `…Background4` | `#F0F0F0` | 240.00 | 94.80 | −5.00 | −1.74 | 1.045:1 |
| `…Background5` | `#EBEBEB` | 235.00 | 93.05 | −5.00 | −1.75 | 1.046:1 |
| `…Background6` | `#E6E6E6` | 230.00 | 91.29 | −5.00 | −1.76 | 1.047:1 |

**深色（同样序号越大越暗，但步长翻倍）**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `colorNeutralBackground1` | `#292929` | 41.00 | 16.59 | — | — | — |
| `…Background2` | `#1F1F1F` | 31.00 | 11.76 | −10.00 | −4.83 | 1.133:1 |
| `…Background3` | `#141414` | 20.00 | 6.32 | −11.00 | −5.44 | 1.118:1 |
| `…Background4` | `#0A0A0A` | 10.00 | 2.74 | −10.00 | −3.58 | 1.075:1 |
| `…Background5` | `#000000` | 0.00 | 0.00 | −10.00 | −2.74 | 1.061:1 |

**注意**：Fluent 的 `Background1…N` 语义是**"页面级嵌套/区域"**而不是"海拔"，两主题都朝同一方向（序号越大越暗）。这说明"层级"在两家的含义不同：**Fluent 的序号 = 区域层级，Carbon 的 layer = 堆叠层次**。Loimi 的 `chrome/canvas/card/raised` 更接近后者。

**关键事实** [P]·[推导]：

1. **卡片不用不同填充色**：`Card` 的 `filled` / `filledInteractive` 都是 `backgroundColor: colorNeutralBackground1` + `boxShadow: shadow4`；hover 升到 `shadow8`。
2. **阴影按主题给不同颜色/强度**：浅色 ambient `rgba(0,0,0,0.12)`、key `rgba(0,0,0,0.14)`；深色 `0.24` / `0.28`。
3. 前景：浅色 `fg1 #242424` **15.52:1**、`fg3 #616161` 6.19:1、`fg4 #707070` 4.95:1；深色 `fg2 #D6D6D6` 10.01:1、`fg3 #ADADAD` 6.48:1、`fg4 #999999` 5.11:1；`colorNeutralStroke1` 浅色 `#D1D1D1` **1.53:1**、深色 `#666666` 2.53:1 [推导]。
4. `colorNeutralCardBackground` 存在（浅色 `#FAFAFA` gym[98]、深色 `#333333`），但**默认 Card 组件不用它**——用的是 `Background1` + 阴影 [P]。

### 3.4 Ant Design

**来源**：`components/theme/themes/{default,dark}/colors.ts`、`components/theme/interface/maps/colors.ts`（JSDoc）、`components/theme/util/alias.ts`（阴影合成）、`components/card/style/index.ts`；文档 `ant.design/docs/spec/shadow`、`ant.design/docs/spec/colors` [P]。

**浅色**

| 令牌 | 派生 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻对比度 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `colorBgLayout` | base+4 | `#F5F5F5` | 245.00 | 96.54 | — | — |
| `colorBgContainer` | base+0 | `#FFFFFF` | 255.00 | 100.00 | +10.00 | 1.090:1 |
| `colorBgElevated` | base+0 | `#FFFFFF` | 255.00 | 100.00 | **+0.00** | **1.000:1** |

**深色**

| 令牌 | 派生 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻对比度 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `colorBgLayout` | base+0 | `#000000` | 0.00 | 0.00 | — | — |
| `colorBgContainer` | base+8 | `#141414` | 20.00 | 6.32 | +20.00 | 1.140:1 |
| `colorBgElevated` | base+12 | `#1F1F1F` | 31.00 | 11.76 | +11.00 | 1.118:1 |

**关键事实** [P]·[推导]：

1. **浅色下 `colorBgElevated === colorBgContainer`**，二者分离完全靠阴影；深色下才靠亮度差。JSDoc 原文（见 §1.1）明确只说"暗色模式下会更亮一些"。
2. **浅色前景用透明度推导**：`colorText = getAlphaColor(#000, 0.88)` = `#1F1F1F`（**16.48:1**）、`colorTextSecondary` 0.65 = `#595959`（7.01:1）、`colorTextTertiary` 0.45 = `#8C8C8C`（**3.36:1 ⚠️ 不达 4.5**）、`colorTextQuaternary` 0.25 = `#BFBFBF`（1.84:1）。深色用白底 alpha 0.85/0.65/0.45/0.25 → 13.43 / 8.21 / 4.54 / 2.25 [推导]。
3. **描边**：浅色 `colorBorder #D9D9D9` **1.41:1**、`colorBorderSecondary #F0F0F0` 1.14:1；深色 `#424242` 1.83:1 [推导]。**`colorBorder` 用在输入框上时不足 1.4.11 的 3:1**——Ant 靠"输入框有明显填充"来满足非文本对比，而非边框。
4. **阴影规格**（`ant.design/docs/spec/shadow`）：4 档（无阴影 / 卡片 hover / 下拉 / 对话框），v4 起用三层合成；`boxShadowCard` = `0 1px 2px -2px rgba(0,0,0,.16), 0 3px 6px 0 rgba(0,0,0,.12), 0 5px 12px 4px rgba(0,0,0,.09)`；深色 `colorShadow = rgba(255,255,255,0.2)`（**白影**）[P]。
5. `colorBgSpotlight`（Tooltip）、`colorBgBlur`（`transparent`）等特殊层不参与层级 [P]。

### 3.5 Primer（GitHub）

**来源**：`primer/primitives` 的 JSON5 源（`bgColor.json5`、`fgColor.json5`、`shadow/shadow.json5`，含 `$extensions["org.primer.overrides"].dark`）+ 发布产物 `@primer/primitives/dist/css/functional/themes/{light,dark}.css`；文档 `primer.style/foundations/color` [P]。

**浅色**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bgColor.default`（neutral 0） | `#FFFFFF` | 255.00 | 100.00 | — | — | — |
| `bgColor.muted`（neutral 1） | `#F6F8FA` | 247.72 | 97.48 | −7.28 | −2.52 | 1.065:1 |
| `bgColor.inset`（= muted） | `#F6F8FA` | 247.72 | 97.48 | **±0.00（同值）** | 0.00 | 1.000:1 |
| `bgColor.emphasis`（neutral 12） | `#25292E` | 40.51 | 16.39 | −207.21 | −81.10 | 13.744:1 |

**深色**

| 令牌 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bgColor.default`（neutral 1） | `#0D1117` | 16.58 | 4.95 | — | — | — |
| `bgColor.muted`（neutral 2） | `#151B23` | 26.30 | 9.52 | +9.72 | +4.57 | 1.093:1 |
| `bgColor.inset`（neutral 0） | `#010409` | 3.72 | 1.02 | **−22.58** | −8.50 | 1.186:1 |
| `bgColor.emphasis`（neutral 12） | `#F0F6FC` | 245.16 | 96.60 | +241.43 | +95.58 | 18.867:1 |

**关键事实** [P]·[推导]：

1. **`inset` 是"凹陷"语义，两种主题下都比 `default` 暗**——浅色下等于 `muted`（#F6F8FA），深色下比 default 再暗一档（#010409）。**这是"跨主题恒定语义"的再一个例证**（同 M3 的 `surfaceDim`）。
2. **浅色 `inset` 与 `muted` 同值**：说明在浅色下"凹陷"只能用一档灰，没有更多空间——**又一个白色天花板的证据**。
3. 前景：浅色 `fgColor.default #1F2328` **15.80:1**、`fgColor.muted #59636E` 6.11:1；深色 `#F0F6FC` 17.39:1、`#9198A1` 6.50:1 [推导]。
4. 描边：浅色 `borderColor.default #D1D9E0` **1.43:1**、深色 `#3D444D` 1.92:1；另有带 alpha 的 `borderColor.muted #D1D9E0B3` [推导]。
5. **阴影按主题逐档覆盖**：`shadow.resting.xsmall` 浅色 alpha 0.05 / 深色 **0.8**；`shadow.inset` 浅色 0.04 / 深色 0.24；`shadow.floating.large` 浅色 0.24 / 深色 **1.0**。**深色阴影强度是浅色的 4–16 倍** [P]。

### 3.6 Radix Colors

**来源**：`radix-ui/colors` 的 `src/light/gray.ts`、`src/dark/gray.ts`；文档 `radix-ui.com/colors/docs/palette-composition/understanding-the-scale`、`.../overview/aliasing` [P]。

**12 步语义（官方表格逐字）** [P]：

| 步 | 用途 |
| ---: | --- |
| 1 | App background |
| 2 | Subtle background |
| 3 | UI element background |
| 4 | Hovered UI element background |
| 5 | Active / Selected UI element background |
| 6 | Subtle borders and separators |
| 7 | UI element border and focus rings |
| 8 | Hovered UI element border |
| 9 | Solid backgrounds |
| 10 | Hovered solid backgrounds |
| 11 | Low-contrast text |
| 12 | High-contrast text |

**gray（浅色）1–8**

| 步 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | `#FCFCFC` | 252.00 | 98.96 | — | — | — |
| 2 | `#F9F9F9` | 249.00 | 97.93 | −3.00 | −1.04 | 1.026:1 |
| 3 | `#F0F0F0` | 240.00 | 94.80 | −9.00 | −3.13 | 1.082:1 |
| 4 | `#E8E8E8` | 232.00 | 92.00 | −8.00 | −2.80 | 1.075:1 |
| 5 | `#E0E0E0` | 224.00 | 89.18 | −8.00 | −2.82 | 1.077:1 |
| 6 | `#D9D9D9` | 217.00 | 86.70 | −7.00 | −2.48 | 1.069:1 |
| 7 | `#CECECE` | 206.00 | 82.76 | −11.00 | −3.93 | 1.115:1 |
| 8 | `#BBBBBB` | 187.00 | 75.88 | −19.00 | −6.88 | 1.220:1 |

**grayDark（深色）1–8**

| 步 | 色值 | 亮度 | L* | 相邻 Δ亮度 | 相邻 ΔL* | 相邻对比度 |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | `#111111` | 17.00 | 5.06 | — | — | — |
| 2 | `#191919` | 25.00 | 8.76 | +8.00 | +3.69 | 1.074:1 |
| 3 | `#222222` | 34.00 | 13.23 | +9.00 | +4.47 | 1.105:1 |
| 4 | `#2A2A2A` | 42.00 | 17.06 | +8.00 | +3.83 | 1.108:1 |
| 5 | `#313131` | 49.00 | 20.33 | +7.00 | +3.27 | 1.103:1 |
| 6 | `#3A3A3A` | 58.00 | 24.42 | +9.00 | +4.09 | 1.144:1 |
| 7 | `#484848` | 72.00 | 30.59 | +14.00 | +6.17 | 1.244:1 |
| 8 | `#606060` | 96.00 | 40.73 | +24.00 | +10.14 | 1.454:1 |

**关键事实** [P]：

1. **浅色量表步号越大越暗，深色量表步号越大越亮**——同一套 12 步语义，两套方向相反的量表。
2. **浅色第 2 步只比第 1 步暗 3.00**（1.026:1）——说明浅色下"微妙的背景差"可以非常小；**§0 的 ≥8 比 Radix 严格得多**。
3. 文档给出 "mutable aliases" 明示：浅色 `Card`/`Popover` 用白、深色用"灰色 Step 1 或 2"——**"卡片在浅色是白、在深色是提亮"是官方的推荐做法**：
   > You may want to use **white for your app background in light mode**, and Step 1 or 2 from a gray or coloured scale in dark mode. In this case, set up a **mutable alias** for AppBg and map it to a different color for each color mode.
4. 步骤 11/12 的设计目标是"低/高对比文本"，且文档承诺在 step 2 背景上满足 APCA Lc 60 / Lc 90 [P]。

### 3.7 Tailwind CSS / shadcn/ui

**来源**：`ui.shadcn.com/docs/theming`（默认主题 `:root` 与 `.dark` 令牌块）、`tailwindcss.com/docs/dark-mode` [P]。oklch → hex 用标准转换 `[推导]`（已交叉验证：`oklch(1 0 0)=#FFFFFF`、`oklch(0.145 0 0)=#0A0A0A`、`oklch(0.205 0 0)=#171717`、`oklch(0.922 0 0)=#E5E5E5`、`oklch(0.556 0 0)=#737373`、`oklch(0.708 0 0)=#A1A1A1`、`oklch(0.97 0 0)=#F5F5F5`）。

**浅色（`:root`）**

| 令牌 | oklch | hex | 亮度 | L* | 相邻 Δ亮度 | 相邻对比度 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `--background` | `oklch(1 0 0)` | `#FFFFFF` | 255.00 | 100.00 | — | — |
| `--muted` / `--secondary` / `--accent` | `oklch(0.97 0 0)` | `#F5F5F5` | 245.00 | 96.54 | −10.00 | 1.090:1 |
| `--card` / `--popover` | `oklch(1 0 0)` | `#FFFFFF` | 255.00 | 100.00 | **+10.00（回到白）** | 1.090:1 |
| `--sidebar` | `oklch(0.985 0 0)` | `#FAFAFA` | 250.00 | 98.27 | −5.00 | 1.044:1 |

**深色（`.dark`）**

| 令牌 | oklch | hex | 亮度 | L* | 相邻 Δ亮度 | 相邻对比度 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `--background` | `oklch(0.145 0 0)` | `#0A0A0A` | 10.00 | 2.74 | — | — |
| `--card` / `--popover` | `oklch(0.205 0 0)` | `#171717` | 23.00 | 7.74 | +13.00 | 1.104:1 |
| `--muted` / `--secondary` | `oklch(0.269 0 0)` | `#262626` | 38.00 | 15.16 | +15.00 | 1.185:1 |

**关键事实** [P]·[推导]：

1. **浅色 `--card === --background === #FFFFFF`——卡片和页面同色，层级完全靠 `--border`（1.26:1）和阴影。** 这是"卡片与页面同色"的极端做法，和 Fluent 的思路一致（Fluent 至少还有 shadow4 作为显式令牌）。
2. **`--muted-foreground #737373` 对 `--muted #F5F5F5` = 4.349:1**（不达 AA）；对 `--background` 4.742:1（勉强达标）。**同一令牌换个表面就挂**——这是浅色最典型的陷阱。
3. **浅色 `--ring #A1A1A1` 对白 = 2.584:1**，**不达 1.4.11 的 3:1**。
4. 深色对照：`--muted-foreground #A1A1A1` 对 `--muted` 5.86:1、`--ring #737373` 对背景 4.18:1——**深色的两个值都比浅色安全**。也就是说 shadcn 的浅色档位确实偏弱。
5. **`@custom-variant dark (&:is(.dark *))`**：默认 `dark:` 走 `prefers-color-scheme`，可覆盖为 `.dark` 类或 `[data-theme=dark]` 属性选择器；官方给出去 FOUC 的内联 head 脚本（`localStorage.theme` 三态：`"light"` / `"dark"` / 未设置 = 跟随系统）[P]。

### 3.8 Apple Human Interface Guidelines

**来源**：`developer.apple.com/design/human-interface-guidelines/{color,dark-mode,materials}`（`.md` 端点）+ iOS `systemGray` 官方表中的 RGB 通道值 [P]。

**iOS `systemGray1…6`（浅色越往后越亮，深色越往后越暗）**

| 角色 | 浅色 | 亮度 | L* | 深色 | 亮度 | L* |
| --- | --- | ---: | ---: | --- | ---: | ---: |
| `systemGray` | `#8E8E93` | 142.36 | 59.16 | `#8E8E93` | 142.36 | 59.16 |
| `systemGray2` | `#AEAEB2` | 174.29 | 71.20 | `#636366` | 99.22 | 42.06 |
| `systemGray3` | `#C7C7CC` | 199.36 | 80.38 | `#48484A` | 72.14 | 30.66 |
| `systemGray4` | `#D1D1D6` | 209.36 | 83.97 | `#3A3A3C` | 58.14 | 24.49 |
| `systemGray5` | `#E5E5EA` | 229.36 | 91.07 | `#2C2C2E` | 44.14 | 18.07 |
| `systemGray6` | `#F2F2F7` | 242.36 | 95.62 | `#1C1C1E` | 28.14 | 10.34 |

**背景层级语义（官方逐字）** [P]：

> iOS defines two sets of dynamic background colors — *system* and *grouped* — each of which contains primary, secondary, and tertiary variants that **help you convey a hierarchy of information**.
>
> - Primary for the overall view
> - Secondary for grouping content or elements within the overall view
> - Tertiary for grouping content or elements within secondary elements

**其他关键事实** [P]：

1. **深色"可能用更大的感知对比度"**：
   > In Dark Mode, the system uses a dark color palette for all screens, views, menus, and controls, and **may also use greater perceptual contrast** to make foreground content stand out against the darker backgrounds.
2. **不是反相**：见 §1.1 引文。
3. **层级也可用材质（半透明）表达**：见 §2.5 引文。
4. **禁止 app 级外观开关**："Avoid offering an app-specific appearance setting."；且要求"两个主题都要好看"，因为用户可能用 Auto。
5. **自定义色必须给两套 + 增强对比变体**："If you define a custom color, make sure to supply **light and dark variants, and an increased contrast option for each variant**."

### 3.9 横向对比：浅色台阶的量级与方向

**本表是本文最重要的一张**——它说明"业界浅色台阶有多细/多粗"，从而判定 §0 的 ≥8 是否过严。

| 系统 | 浅色层级序列（低→高感知层） | 相邻 Δ（§0 式） | 最小 Δ | 方向 | 白色天花板怎么处理 |
| --- | --- | --- | ---: | --- | --- |
| Material 3 | tone 98→87（container 递增） | 4.64–8.00 | 4.64 | 变暗 | `surface` 用 tone 98，白留给 container-lowest |
| Carbon White | 白 ↔ Gray 10 | 11.00 | 11.00 | 交替 | 交替：layer-02 回白 |
| Carbon Gray 10 | Gray 10 ↔ 白 | 11.00 | 11.00 | 交替 | 交替：页面灰、层白 |
| Fluent 2 | bg1→bg6 | 5.00 | 5.00 | 变暗 | 页面白、区域变暗；卡片靠阴影 |
| Ant Design | layout→container | 10.00 | 10.00（elevated 0） | 变亮 | elevated == container + 阴影 |
| Primer | default→muted→inset | 7.28 | 7.28 | 变暗 | inset 复用 muted 值 |
| Radix | step1→8 | 3.00–19.00 | **3.00** | 变暗 | step1 = #FCFCFC，不用纯白 |
| shadcn | background→muted | 10.00 | 10.00 | 变暗 | card == background，靠 border+shadow |
| Apple | gray1→gray6 | 10.00–31.93 | **10.00** | 变亮 | 用系统材质/半透明 |
| **Loimi 现行浅色（附录 B）** | canvas→card→raised | +8.21 / −12.49 | **8.21** | 第三级**反转** | **未处理（D-1）** |
| **Loimi 深色（§1）** | chrome→canvas→card→raised | 9.86–11.86 | 9.86 | 单调变亮 | 不适用 |

**结论**：

1. **浅色台阶的业界范围是 3.00–31.93；按 §0 式计，26 个"主表面相邻对"的中位数是 8.00、均值 8.48，85% 落在 5–11 区间。** 统计口径见本节末注。据此，**Loimi 的 ≥8 恰好落在业界中位数上**（比 Radix 的 3.00、M3 的 4.64–8.00、Fluent 的 5.00、Primer 的 7.28 严；与 Ant/shadcn 的 10.00、Carbon 的 11.00 同量级），**完全在业界可实现范围内**。
2. **因此"必须放宽到 ≥4"是伪需求**：8 是可达到的（Carbon 11、Ant 10、shadcn 10、Apple 10–20 都在 8 之上），只是**第四级不能继续往上**。这一条**直接否掉 B**。
3. **但要诚实标注一条不利因素**：把 §0 式换算成感知量（浅色端约 0.346 ΔL\*/单位，深色端约 0.49 [推导]），业界浅色台阶的 ΔL\* 中位数 ≈ **2.77**，深色 ≈ **5.39**——**业界的浅色台阶在感知上只有深色的一半强**，说明它们接受"浅色台阶更不易察觉"。**Loimi 的 §0 用同一个 8，在浅色端只得到 ΔL\* ≈2.84（`canvas→card`），与业界中位数几乎相同**——即"数字比业界严、观感与业界持平"。**这不构成放宽理由（B 依然错），但意味着 §0 的 8 不能保证浅色下"一眼看出"，最终仍需 §6.3 B-3 那条"用描边/阴影补强"的兜底规则。**
4. **Loimi 现行浅色 `canvas→card` = 8.21 已经满足 §0 的数值要求**——现状的问题**只在于第三级的方向与语义**，不在于量级。**D-1 的最小修法因此非常小**（见 §6.3）。

> **§3.9 注：统计口径（可复算）**
> 上表"最小 Δ"列是原始实测值，不做汇总。第 1、3 条里的中位数只统计**每个系统"主表面色阶"内部的相邻对**（即用于页面/卡片/容器嵌套的那些层），**排除**：Radix 的 6–8 步（描边专用）、任何 overlay/solid/emphasis 层、Apple `gray1→gray2`（跨中段的跳档，不属于嵌套台阶）。共 9 个系统、26 对：M3 5 对、Carbon White 3 对、Carbon Gray 10 3 对、Fluent 5 对、Radix(1–5) 4 对、Primer 1 对、Ant 1 对、shadcn 1 对、Apple(3–6) 3 对。深色侧同口径 28 对，中位数 11.00。
> **为什么不用"全部台阶"或"各系统中位数再取中位"**：两种口径分别得到 8.5 和 10.0，差异过大，说明这类汇总对口径敏感、**不宜当作"业界共识数值"引用**——本文只用它说明"Loimi 的 8 处于业界区间中部"，不用它论证任何阈值。

---

## 四、WCAG 与浅色主题

### 4.1 两个亮度公式不是一回事（必须先分清）

本文出现的所有数字分属两个度量，混用会得出错误结论：

| 度量 | 公式 | 取值范围 | 用途 | 谁在用 |
| --- | --- | --- | --- | --- |
| **§0 式加权和** | `0.2126·R + 0.7152·G + 0.0722·B`，R/G/B 取 **0–255 原始值** | 0–255 | 相邻表面亮度差 | `visual-spec.md` §0 |
| **WCAG 相对亮度 L** | 每通道先 sRGB 线性化（`c≤0.04045 ? c/12.92 : ((c+0.055)/1.055)^2.4`），再 `0.2126·R + 0.7152·G + 0.0722·B` | 0–1 | 对比度 `(L₁+0.05)/(L₂+0.05)` | WCAG 1.4.3 / 1.4.11 |
| **CIE L\*** | 由 Y（=WCAG 的 L，按 100 缩放）换算：`L* = 116·Y^(1/3) − 16` | 0–100 | 感知均匀亮度（本文全部 ΔL\* 列的来源） | M3/HCT 的 tone；本文用于比较"同样 Δ 在两种主题下的感知强度" |

**关键差异（本文所有"ΔL*"列都因此存在）**：§0 式是**线性加权**（等价于 gamma 空间的灰度），L\* 是**立方根压缩**。因此**同样多的 §0 式单位，在浅色端换来的感知增量比深色端更少**——不是更多：

- 同一个 §0 式 Δ = 10，在浅色端约等于 ΔL\* ≈ **3.46**，在 Loimi 深色端约等于 ΔL\* ≈ **4.8–5.0** [推导]（单位换算率：浅色端 0.346 ΔL\*/单位，深色端 0.48–0.50）。
- 换句话说，**要在浅色端达到与深色端相同的"看得出来"，需要更大的 §0 式 Δ**（约 1.4–1.45 倍）。
- **这也解释了为什么行业浅色台阶的 §0 式 Δ 普遍比深色小**（同口径中位数：浅色 8.00 vs 深色 11.00，约为 73%，见 §3.9 注）：若这些系统是按**感知**调参的，它们的浅色台阶 ΔL\* 就只有深色的一半左右（≈2.77 vs ≈5.39）[推导]——**浅色台阶在感知上是"更细"的，不是"更松"的**。
- **对 §0 的含义（重要，且与直觉相反）**：§0 的「≥8」在**深色端是"刚好够"**（≈4.0 ΔL\*），在**浅色端是"偏松"**（≈2.8 ΔL\*）——也就是说 §0 用同一个 8 时，**浅色侧的实际感知台阶比深色侧更弱**。这**不是**"浅色可以放宽"的理由，恰恰相反：**若要在浅色达到与深色相同的感知清晰度，浅色反而需要 ≥ 12**（Loimi 候选里 `chrome→canvas` 12.28、`card→inset` 12.49 正好落在这个量级，而 `canvas→card` 的 8.21 是三者中最弱的一档，ΔL\* 仅 2.84）。
- **§0 原始理由的适用边界**：§0 说"人眼在**暗部**可辨的最小亮度差约 6–10"——**这个经验值确实是为暗部标定的**，但它只在"用 §0 式度量暗部"时成立；浅色端同样的"看得出来"需要的 §0 式单位更多，**不能直接套用 6–10，也不能因为"8 在深色刚好"就认为"8 在浅色也刚好"**。

### 4.2 门槛：4.5:1 / 3:1，且不四舍五入

WCAG 2.2 SC 1.4.3（对比度-最小，AA）与 SC 1.4.11（非文本对比度，AA）[P]：

- **1.4.3**：正文 ≥ **4.5:1**；大字（≥18pt，或 ≥14pt 粗体）≥ **3:1**。
- **1.4.11**：**可交互 UI 组件的视觉边界、状态**，以及**有意义图形**的必要部分 ≥ **3:1**。
- **判定不四舍五入**（Understanding 1.4.3 原文）：
  > ratio, the computed values should **not be rounded** (e.g., **4.499:1 would not meet the 4.5:1 threshold**).

### 4.3 WCAG 对"表面色阶"完全没有要求

**这是 D-1 必须知道的事实**：

1. Understanding 1.4.3 与 1.4.11 全文中，**"theme" / "light mode" / "dark mode" 出现 0 次**（全文检索确认）[P]。WCAG 2.2 不含任何主题专属条款，也没有"暗色模式豁免/加严"。
2. WCAG **没有任何条款要求相邻表面之间必须有亮度差**。相邻表面的可辨性对 WCAG 而言**只在它构成"UI 组件边界"时才被 1.4.11 约束**；页面区块之间的分隔、卡片与画布的差异，**不受 1.4.x 约束**。
3. 阴影被明确吸收：Understanding 1.4.11 原文 [P]：
   > If components use several colors, any color which does not interfere with identifying the component can be ignored for the purpose of measuring contrast ratio. For example, a **3D drop-shadow on an input**, or a dark border line between contrasting backgrounds is considered to be **subsumed** into the color closest in brightness.
   即：**不能靠阴影来满足 1.4.11**——边界必须由颜色差承担。
4. hover 类附加处理被称为 "supplemental"，不作为满足 1.4.11 的必要条件 [P]。

**结论**：`§0 的「相邻表面亮度差 ≥ 8」是 Loimi 自定的、超出 WCAG 的可用性规则**（出发点与业界一致，数字无业界依据——§1.5）。**采纳 C 不会削弱 WCAG 合规性**，因为 WCAG 合规性本来只由前景对比度决定。

### 4.4 业界浅色方案的真实 WCAG 达标情况（照抄有风险）

用 WCAG 定义复算 8 个系统的浅色前景 [推导]：

| 系统 | 组合 | 对比度 | 门槛 | 判定 |
| --- | --- | ---: | --- | --- |
| **Ant** | `colorTextTertiary #8C8C8C` 对 `#FFFFFF` | **3.36:1** | 4.5 | ❌ **不达 AA** |
| **Ant** | `colorBorder #D9D9D9` 对 `#FFFFFF` | **1.41:1** | 3.0（作控件边界时） | ❌ 不达 1.4.11 |
| **shadcn** | `--muted-foreground #737373` 对 `--muted #F5F5F5` | **4.349:1** | 4.5 | ❌ **不达 AA** |
| **shadcn** | `--ring #A1A1A1` 对 `#FFFFFF` | **2.584:1** | 3.0 | ❌ **不达 1.4.11** |
| Carbon | `$border-subtle-00 #E0E0E0` 对白 | 1.32:1 | —（装饰） | ✅（合法，非控件边界） |
| Primer | `borderColor.default #D1D9E0` 对白 | 1.43:1 | —（装饰） | ✅（合法） |
| M3 | `outline #79747E` 对 surface | 4.33:1 | 3.0 | ✅ |
| M3 | `outline-variant #CAC4D0` 对 surface | 1.62:1 | —（装饰） | ✅（合法） |
| Carbon | `$border-strong-01 #8D8D8D` 对白 | 3.32:1 | 3.0 | ✅ |
| Fluent | `fg4 #707070` 对白 | 4.95:1 | 4.5 | ✅（勉强） |
| Primer | `fgColor.muted #59636E` 对白 | 6.11:1 | 4.5 | ✅ |
| **Loimi 浅色（候选）** | `text-tertiary #5F6B7A` 对最差表面 `chrome #E7EBF0` | **4.53:1** | 4.5 | ✅（余量仅 0.03，建议硬化） |
| **Loimi 浅色（候选）** | `line-strong #6B7684` 对 `chrome` | **3.86:1** | 3.0 | ✅ |

**读法**：主流系统的**深色档通常更稳，浅色档更易踩线**（shadcn 的 ring/muted-fg、Ant 的 tertiary/border 都是浅色单侧不达标）。**Loimi 的候选值全部通过，且留下余量（`line-strong` 3.86 ≥ 3；`text-tertiary` 4.53 仅高出 0.03，建议硬化到 `#5C6877` = 4.74），不要把 Ant/shadcn 的值当"业界标准"照抄。**

### 4.5 APCA 的极性证据（参考，不是要求）

APCA 文档明确说 WCAG 2.x 的对比度公式**对深色不精确** [P]：

> This is absolutely not the case with WCAG 2.x, which **far overstates contrast for dark colors**. The WCAG 4.5:1 ratio can be functionally unreadable when a color is near black. As a result, WCAG 2.x contrast cannot provide useful guidance when designing "dark mode".

且 APCA 的 Lc 值**符号带极性**：正 Lc = 文字比背景暗（浅色模式），负 Lc = 文字比背景亮 [P]。

**判定**：APCA 目前**不是 WCAG 要求**（WCAG 2.2 未采纳，属草案级指导），**不能作为合规依据**。但它提供了两条对 Loimi 有用的信息：

1. **"同一对比度数值在两种极性下不等价"是有权威依据的**——这从另一面支持"层级规则必须分主题写"，而不是用一个数值规则套两主题。
2. Loimi 若将来引入 APCA 校验，需要**分别给正/负极性两套目标值**，同样回到主题子句的结构。

---

## 五、双主题架构实践

### 5.1 令牌命名：语义化，名称跨主题不变

**Carbon（最明确的表述）** [P]：

> A token is the role-based identifier that assigns a color. Unlike hex codes, tokens apply **universally across themes**. For example, `$layer`, `$border-subtle`, `$support-error`.
> **Tokens are universal and never change across themes. Roles cannot be changed between themes.**
> The **value** is the actual style (such as a hex code) assigned to a token.
> Color token names and roles are the same across themes, **only the assigned value will change** with the theme.

**这直接支持 C 而排除"两套规则"**：结构上是"一组角色 + 每主题取值"，**不是"两套令牌体系"**。

### 5.2 三种落地形态

| 形态 | 代表 | 机制 | 优点 | 代价 |
| --- | --- | --- | --- | --- |
| **独立主题文件** | Carbon | `@carbon/themes` 出 4 份 DTCG JSON，各含全部 `$token` 值 | 主题可整包替换/定制；构建期可静态校验 | 值重复，包体较大 |
| **单令牌 + 覆盖块** | Primer | 一份 JSON5，`$extensions["org.primer.overrides"].dark` 逐令牌覆盖 | 一处可读，diff 干净 | 需构建工具展开 |
| **CSS 自定义属性双块** | shadcn / Tailwind | `:root { --x: light }` + `.dark { --x: dark }`，**令牌名完全相同** | 零构建，运行时切换；可用 `light-dark()` 折叠 | 无编译期校验，漏写一块就静默错色 |

**Tailwind 的三种触发方式** [P]：

1. 默认：`dark:` 走 `prefers-color-scheme: dark`（跟随系统）。
2. 选择器覆盖：`@custom-variant dark (&:where(.dark, .dark *))` 或 `(&:where([data-theme=dark], [data-theme=dark] *))`。
3. 三态（浅/深/跟随系统）用 `localStorage` + 内联 head 脚本避免 FOUC：
   > On page load or when changing themes, best to add **inline in `head`** to avoid FOUC

**`light-dark()` 是否可用** [P]：

- MDN 标 **Baseline: Widely available，2024 年 5 月起全浏览器可用**。
- 前提：**必须**声明 `color-scheme: light dark`（通常放 `:root`），否则函数不生效。
- 语义：**第一个参数永远是浅色值**（"returns the first value if the used color scheme is light **or if no preference is set**"），与 `color-scheme` 的书写顺序无关。
- 对 Loimi 的意义：`styling-layer.md` 已选定 `light-dark()` 路线（V7 里实测过 Lightning CSS 降级），**与本调研不冲突**；但要注意"无偏好时走浅色"，所以**默认主题会是浅色而不是深色**——若 Loimi 要"深色优先"，必须显式设 `color-scheme` 与 `data-theme` 初值，不能只靠 `light-dark()` 默认。

### 5.3 回答"两套令牌，还是两套规则？"

**业界答案是：两套取值 + 一套令牌名 + 一套规则，但规则里有一条按主题分叉的子句。**

逐项核对：

| 层 | 是否分主题 | 证据 |
| --- | --- | --- |
| 令牌**名**（角色） | **不分** | Carbon："Tokens are universal and never change across themes"；shadcn `:root` 与 `.dark` 同名 [P] |
| 令牌**值** | **分** | 所有系统 [P] |
| 对比度**门槛**（4.5/3.0） | **不分** | WCAG 对主题中立（§4.3）[P] |
| 前景色与表面的**配对关系**（谁配谁） | **不分** | `on-surface` / `onAccent` / `fgColor.onEmphasis` 都是角色对角色 [P] |
| **层级方向**（更高层更亮还是更暗） | **分** | M3 `tonalElevation`、Carbon layering model、Ant elevated、Radix 两套量表、Apple 灰度 [P] |
| **阴影强度/颜色** | **分** | Fluent 0.12/0.14 vs 0.24/0.28；Ant 黑 vs 白；Primer 0.05 vs 0.8；Carbon α 0.3 vs 0.8 [P] |
| **凹陷/浮出语义的方向** | **不分**（`inset` 恒暗、`surfaceDim` 恒暗） | Primer `inset`、M3 `surfaceDim`/`surfaceBright` [P] |

**所以"两套规则"是过度设计，"一套规则"又不够**——正确形态是**一套规则 + 三条主题子句（层级方向、阴影强度、交互方向）**。Loimi 需要的正是其中第一条。这就是 C 的具体含义。

### 5.4 浅色主题的五个高发缺陷（业界实测，Loimi 需逐条防）

| # | 缺陷 | 业界实例 | Loimi 现状 | 防法 |
| --- | --- | --- | --- | --- |
| 1 | **三级文本掉到 4.5:1 以下** | Ant `colorTextTertiary` 3.36:1 | 候选 `#5F6B7A` 对 chrome **4.53:1** ✅（但仅 0.03 余量） | 按**最差表面**（`chrome`）校验，不用 `raised`；可硬化到 `#5C6877`（4.74） |
| 2 | **描边"消失"** | shadcn `--border` 1.26:1；Ant `--border` 1.41:1 | `line` 1.30:1（装饰，合法）；`line-strong` 4.62:1（控件） | 严守"装饰 vs 控件"分档 |
| 3 | **焦点环不足 3:1** | shadcn `--ring #A1A1A1` 2.58:1 | `focus #1D5FBF` **5.10:1** ✅ | 焦点环按最差表面校验 |
| 4 | **把深色阴影 alpha 搬到浅色** | 若照搬 Primer 深色 0.8 / Ant 深色白影 → 浅色会脏 | Loimi 不用阴影 | 若启用：浅色 alpha ≤0.14 |
| 5 | **把深色对比度预算搬到浅色** | 无（业界都是各自调） | `text-primary` 需求 ≥12 在浅色下实际 15.01–17.98 ✅ | 双主题各自校验，不共享余量 |

---

## 六、对 Loimi D-1 的答复

### 6.1 三个候选的业界对应

| D-1 候选 | 原始描述 | 业界对应物 | 支持强度 |
| --- | --- | --- | --- |
| **A** 浅色下反转方向，`raised` 比 `card` 暗，语义改为"凹陷/内嵌" | 方向反转 + 语义改变 | **Carbon `$layer-01 = Gray 10`（浅色层比背景暗）**；**Primer `bgColor.inset`（两主题都更暗）**；**M3 填充输入框在浅色用更暗的 `surface-container-highest`（Δ −23.14）**；**Radix step 2/3**；**Fluent / Ant 浮层靠阴影而非更亮填充** | **强**——**8/8 系统都不新增更亮层**（Carbon/Primer/M3 组件级/Radix 用更暗的填充层；Fluent/Ant 用阴影；shadcn 用同色+边框；Apple 用材质），其中 **4 个直接用"暗于最亮层"的填充表达** |
| **B** 放宽差值要求（≥4 或改用 WCAG 对比度） | 改阈值 | **无对应物**。业界浅色台阶实测最小 3.00、最大 31.93，**并没有"浅色可以更松"的规定**；且 §0 的 ≥8 在浅色**可满足**（§3.9），没有放宽理由。改用 WCAG 对比度则是**换度量**（不同物理量，且 §0 式 8 单位在浅色端只对应 WCAG 对比度约 **1.07–1.08:1**——`#FFFFFF`/`#F7F7F7` = 8.00 单位 / 1.071:1；`#FFFFFF`/`#EDEEF0` = 8.86 单位 / 1.082:1。这个量级远低于 WCAG 任何门槛，说明"改用对比度"实际是把一条可辨性规则换成一条没有门槛的规则，等于取消它） | **零**——且与"业界实践"直接相反 |
| **C** 承认 §0 只对深色生效，浅色另立规则 | 规则分主题 | **M3 `tonalElevation`（方向随主题）**；**Carbon 两段 layering model**；**Ant `colorBgElevated` 仅深色变亮**；**Radix 两套相反量表**；**Apple 灰度反向**；**Carbon "Tokens universal / roles cannot change"**（= 只变值不变角色） | **强**——形式上是所有系统的做法 |

**关键判定**：A 与 C **不是互斥的**——C 是**规则的形式**（主题子句），A 是**该子句在浅色下的内容**（方向反转 + inset 语义）。业界的实际形态就是"C 的形式 + A 的内容"。**B 是唯一没有任何业界对应物的选项**，且它连问题都没解决：几何上第四级仍然无处可去（§1.4）。

### 6.2 推荐方案 + 理由

> **推荐：C 的形式 + A 的内容。**
> 把 §0 改写为：
>
> **相邻且实际相邻的表面，亮度差 |Δ| ≥ 8；方向由主题定义。**
>
> - **深色**：`chrome → canvas → card → raised`，逐级变亮（不变，§1 表已满足）。
> - **浅色**：`chrome → canvas → card` 逐级变亮到白；第四层 **`raised` 更名为 `inset`**（凹陷：输入框、pill 底、表头内嵌、行 hover），**比 `card` 暗**。
>
> 并保留 §0 原意：**"≥8" 是 Loimi 的自定加严条款，不是业界标准**（§1.5）；出处写成"Loimi 自定"，不要写成"业界经验"。

**六条理由**

1. **业界 8/8 系统的浅色都不新增更亮表面**（§6.1）：其中 4 个直接用"比最亮层更暗"的填充表达（Carbon、Primer、M3 组件级、Radix），其余 4 个改用阴影/描边/材质/同色分离（Fluent、Ant、shadcn、Apple）。**A 的内容是抄来的，不是发明的。**
2. **几何上无解，只有改方向、改语义或把纯白让出去**（§1.4）：`card` 取 `#FFFFFF` 后，`raised` 需要 ≥263；**任何"第 4 级必须比纯白更亮"的规则都不可满足，与阈值取 8 还是 4 无关**。**这不是配色没调好，是色域上限。**
3. **C 不引入新数值，不产生"两套阈值"**——阈值只有 8 一个，只是加了**方向**这一条主题子句。这正好是业界"一套规则 + 三条主题子句"的标准结构（§5.3），也是 Carbon 说的"只变值不变角色"。
4. **B 被否掉有三重理由**：①无业界对应物（§6.1）；②没有必要性——Loimi 现有浅色值 `canvas→card = 8.21` 已经 ≥8，收缩到 4 是自我降标（§3.9）；③**不解决病根**——降到 4 虽然能在 `canvas` 之上塞下 2 个台阶（8.21 / 4 = 2.05），但实测每级只有 ΔL\* ≈ **1.38**（`#F7F7F7`→`#FBFBFB`→`#FFFFFF`，对比度 1.035:1），**远小于 §0 现方案在浅色端的 2.84**，等于把 §0 想解决的"糊成一片"重新引回来 [推导]。**B 用降低可辨性换取规则形式的满足，不成立。**
5. **A 单独用不够**：若只改方向不改规则形态，§0 仍写"逐级递增"，浅色就变成"违反规则但被容忍"，回到 D-1 的现状；必须让**规则本身**承认方向分主题（这就是 C）。
6. **改动面最小**：现有浅色四个值里**三个不用动**（`canvas #F5F7FA`、`card #FFFFFF`、第四层 `#EFF3F8` 保留色值只改语义），`chrome` 用 `styling-layer.md` 附录 B 已提案的 `#E7EBF0`。**D-1 的实质是"改语义 + 补 `chrome`"，不是重做配色。**

**采纳时必须同步改的地方**（否则规范会自相矛盾）：

| 位置 | 改什么 |
| --- | --- |
| `visual-spec.md` §0 标题与正文 | 去掉"只对深色生效"，改为"方向由主题定义 + \|Δ\| ≥ 8"，并注明该阈值是 Loimi 自定加严 |
| §0.1 | 重写为"深色递增 / 浅色递增到白后第四层反转"，删除"数学上不可满足"的表述（改为"方向不可延续"） |
| §1 表 | 加"本节为深色；浅色见 §10.4" |
| §3 | 加 `accent-model` 浅色值（§6.3） |
| §7 第 1 条 | "层级只由表面色差建立"补一句"深色四级递增，浅色三级递增 + 一级反转" |
| §10.2 | 保留证明（它是对的），但结论从"规则不可满足"改为"方向上不可延续" |
| §10.3 | 标记 D-1 已裁决为 C+A，记录裁决日期 |
| §10.4 | 换成 §6.3 的完整表（含 `chrome`、`inset`、状态色、`accent-model`） |
| `styling-layer.md` 附录 B | `--raised` 改名 `--inset`（深色仍叫 raised 或统一为 `--inset` 需定），`--text-tertiary` 可选硬化到 `#5C6877` |

### 6.3 浅色令牌建议值

**A. 四个表面（核心）**

| 令牌 | 浅色 | 深色（不变） | 浅色亮度 | 浅色 L* | 相邻 Δ | 相邻 ΔL* | 相邻对比度 |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| `chrome` | **`#E7EBF0`** | `#0A0B0D` | 234.51 | 92.88 | — | — | — |
| `canvas` | `#F5F7FA` | `#141619` | 246.79 | 97.16 | **+12.28** | +4.28 | 1.116:1 |
| `card` | `#FFFFFF` | `#1D2024` | 255.00 | 100.00 | **+8.21** | +2.84 | 1.073:1 |
| `inset`（原 `raised`） | `#EFF3F8` | `#282C31` | 242.51 | 95.68 | **−12.49** | −4.32 | 1.114:1 |

**校验**：三个相邻对的 §0 式 |Δ| = 12.28 / 8.21 / 12.49，**全部 ≥ 8，无需放宽阈值**。方向：`chrome < canvas < card`（递增到白），`inset` 反向（凹陷）。

**可选硬化（若认为 8.21 余量太薄）**：`canvas` → `#F2F5F9`，则 `chrome→canvas` = +10.14、`canvas→card` = **+10.35**，四级更均匀（业界 Ant 10.00 / shadcn 10.00 / Carbon 11.00 都在这个量级）。代价是要改现有 `--canvas` 值。

> 说明：`chrome = #E7EBF0` 取自 `styling-layer.md` 附录 B 的既有提案，**不是本文新造**；该文已注明"浅色 chrome 值 visual-spec.md §9.2 未定义，此处是临时提案，待设计侧裁决"。

**B. 表面使用约束（必须写进规范）**

1. **`inset` 只出现在 `card` 之上**（输入框、pill、表头内嵌、行 hover）。不要让它直接落在 `canvas` 上：`#EFF3F8`(242.51) 对 `#F5F7FA`(246.79) 只差 **4.28**，不足 8——**这就是 §0 必须限定"实际相邻"的原因**（Carbon 的交替模型同理：Gray 10 只出现在白之上）。
2. **`card` 是最亮的表面**，`#FFFFFF` 不再有"更高一级"。任何"需要比卡片更突出"的诉求**不得用更亮的底色**表达，改用 `accent` 描边 / 阴影 / 实底强调色（业界一致做法：shadcn 的 primary 用 `#0A0A0A` 实底，Ant 用 primary 色实底）。
3. **`canvas→card`（8.21，ΔL\* 2.84）是浅色最弱的一档，必须用第二条通道补强**：按 §3.9 结论 3，业界的浅色台阶感知上更细（ΔL\* 中位数 ≈2.77），**Loimi 的 8 只能保证"达到业界中位数"，不能保证"一眼看出"**。因此卡片在浅色下**不得纯靠 `#FFFFFF` vs `#F5F7FA` 承担层级**，至少叠加一条：①1px `line` 描边（业界 shadcn/Tailwind 的做法：`--card === --background` + border）；②浅阴影（alpha ≤0.06，§2.2 实测 α=0.04 即 Δ10.0）。**若两者都不加，建议把 `canvas` 硬化到 `#F2F5F9`（`canvas→card` 抬到 10.35、ΔL\* 3.58）。**
4. **深色侧语义对齐**：建议深色 `raised` 也改名 `inset` 或保留双名（深色下它确实是"凸起"），**但令牌名跨主题应一致**（Carbon 的原则）。推荐统一为 `inset`：深色下 `#282C31` 比 `card` 亮，可解释为"内嵌槽在深色下用提亮表达"，与 M3 `surfaceDim`/`surfaceBright` 的"跨主题恒定语义"同理。

**C. 前景色（在最差表面 `chrome #E7EBF0` 上全部达标）**

| 令牌 | 浅色值 | chrome | canvas | card | inset | 下限 | 判定 |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| `text-primary` | `#14171B` | **15.01** | 16.75 | 17.98 | 16.13 | ≥12（§0 自定） | ✅ |
| `text-secondary` | `#4A5462` | **6.41** | 7.15 | 7.68 | 6.89 | ≥4.5 | ✅ |
| `text-tertiary` | `#5F6B7A` | **4.53** | 5.06 | 5.43 | 4.87 | ≥4.5 | ✅（余量仅 0.03） |
| `text-tertiary`（硬化） | `#5C6877` | **4.74** | 5.29 | 5.67 | 5.09 | ≥4.5 | ✅（推荐） |
| `text-disabled` | `#8A93A0` | 2.59 | 2.89 | 3.11 | 2.79 | 豁免 | — |
| `line` | `#DCE2EA` | 1.09 | 1.21 | 1.30 | 1.17 | 装饰 | ✅ |
| `line-strong` | `#6B7684` | **3.86** | 4.30 | 4.62 | 4.14 | ≥3（1.4.11） | ✅ |
| `accent` | `#1D5FBF` | **5.10** | 5.69 | 6.10 | 5.48 | ≥4.5（文本）/≥3 | ✅ |
| `focus` | `#1D5FBF` | **5.10** | 5.69 | 6.10 | 5.48 | ≥3（1.4.11） | ✅ |
| `accent-solid` | `#2A5FB8` | —（实底） | — | — | — | — | 对 `chrome` 5.12:1 |
| `on-accent` | `#F5F9FF` | —（对 `accent-solid` **5.80:1**） | — | — | — | ≥4.5 | ✅ |

**关键变化：浅色最差表面从 `raised`（旧）变成 `chrome #E7EBF0`（新）**——因为新方案里 `chrome` 是最暗的浅色表面（234.51），而 `inset` 是 242.51。**所有前景校验必须改按 `chrome` 做**，否则会漏掉最差情况。

**D. 状态色（`warn` / `handoff` / `info` 是补齐项，`success` / `danger` 沿用 §10.4 候选）**

| 状态 | 浅色前景 | chrome | canvas | card | inset | 浅色底色块 | 前景对底色块 |
| --- | --- | ---: | ---: | ---: | ---: | --- | ---: |
| `success` | `#0E6B45` | 5.47 | 6.10 | 6.55 | 5.88 | `#E3F2EA` | **5.66:1** |
| `warn` | `#8A5A00` | 4.95 | 5.52 | 5.93 | 5.32 | `#FBF0DC` | **5.25:1** |
| `danger` | `#A8222B` | 5.99 | 6.68 | 7.17 | 6.43 | `#FBE7E8` | **6.04:1** |
| `handoff` | `#6B4FBB` | 5.07 | 5.65 | 6.07 | 5.45 | `#EDE7FB` | **5.03:1** |
| `info` | `#0F6B7D` | 5.13 | 5.72 | 6.14 | 5.51 | `#E0F0F4` | **5.25:1** |

**证据分级**：`success #0E6B45` / `danger #A8222B` 来自 `visual-spec.md` §10.4 既有候选 [P]；`warn` / `handoff` / `info` 与五个底色块是**本文按"前景对最差表面 ≥4.5、底色块对 `card` 可辨、前景对底色块 ≥4.5"三条约束推导的候选值** [推导]，**需设计侧确认后才可入库**（业界可参照的处理是 Carbon `$support-*` 与 Primer `bgColor.*.muted` = 量表浅档，本文未逐一取证其浅色值，标 `[NV]`）。

**底色块的摆放约束（新增，必须写进规范）**：这五个底色块的亮度在 233.7–240.9，**只与 `card #FFFFFF` 拉开足够距离**（14.11–21.28）；对 `canvas #F5F7FA` 只有 5.90–13.07（warn 最差 5.90）、对 `chrome` 只有 **0.79–6.38**、对 `inset` 只有 **1.62–8.79** [推导]。因此：

- **状态底色块只允许落在 `card` 之上**（`Notice`、`StatusCell` 内嵌在卡片内）——这与现状用法一致。
- **不得把状态底色块直接铺在 `canvas` 或 `chrome` 上**（否则底色块与背景无法分辨，`warn` 尤其只剩 5.90）。
- **不得叠在 `inset` 上**（`warn` 只剩 1.62）。
- 若确需在页面级表面显示状态，改用"前景色 + 竖条/图标"（不铺底色），这也是 `visual-spec.md` §3 现有 `Notice` 的形态。

> 注：§0 的「≥8」约束的是**表面层级**，不是状态底色块；此处用同一量级做"底色块是否可辨"的判据，属本文加严的建议 [推导]，非 §0 原文。

**E. 两域强调色（§3.1 的浅色缺口）**

| 令牌 | 浅色候选 | chrome | canvas | card | inset | 与 `info` 的 ΔE00 | 与 `success` 的 ΔE00 | 与 `handoff` 的 ΔE00 |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `accent`（A 运维域） | `#1D5FBF` | 5.10 | 5.69 | 6.10 | 5.48 | 19.4 | 41.7 | **14.3** |
| `accent-model`（B 模型域） | **`#00766A`** | **4.62** | 5.15 | 5.53 | 4.96 | **14.0** | **10.5** | 约 33 |

**约束依据**：§3.1 要求"强调色与 `info` 可分、与 `success` 不混、与 `handoff`（紫）可分"，并给出深色实测 `#4FD1C5` 对 `info` ΔE00 = **13.8**、对 `success` **13.5**、对 `accent #7FA8F0` **29.8**（本文复算一致）[推导]。本文为浅色选 `#00766A` 使同量级的约束成立（对 `info` 14.0、对 `success` 10.5、对 `accent` 33.3）。

**两点必须标注的风险**：

1. `#00766A` 对 `success #0E6B45` 的 ΔE00 只有 **10.5**，**低于深色侧 13.5 的基准**——青绿与绿在浅色下天然接近。若设计侧要求严格对齐深色基准，需换更偏蓝的青（如 `#00695C`，对 `success` 8.8 更差）或接受"B 模型域强调色不与 `success` 同屏大量并用"。
2. `accent #1D5FBF` 对 `handoff #6B4FBB` 只有 **14.3**（深色侧 14.7，量级一致），说明**蓝紫两色在浅色下同样偏近**，这是既有配色的性质，不是本次引入的。

**这两个值（`#00766A` 及五个状态色/底色块）均为本文推导候选 [推导]，未经设计侧确认，不得径直接入 `visual-spec.md`。**

**F. 采用后的净效果**

1. §0 仍是**一条**规则，阈值仍是 **8**，只是加了"方向由主题定义"——**没有第二套阈值**（B 被排除）。
2. 浅色四级 **全部满足 |Δ| ≥ 8**（12.28 / 8.21 / 12.49），**无需放宽**。
3. `raised` 的语义从"更高一级"变成 `inset`（凹陷），**与 Carbon/Primer/M3 的做法一致**。
4. 既有 `canvas`/`card`/第四层色值**全部保留**，只新增 `chrome`——**D-1 的改动成本远低于重做配色**。
5. 最差表面从 `raised` 变成 `chrome`，**前景校验须整体重算**（§6.3 C 表已给出）。

---

## 参考文献

### 设计系统官方文档

- Material Design 3 — Color roles — https://m3.material.io/styles/color/roles
- Material Design 3 — Elevation overview — https://m3.material.io/styles/elevation/overview
- Material Design 2 — Dark theme（elevation overlay 的旧表述）— https://m2.material.io/design/color/dark-theme.html
- Android Developers — Jetpack Compose theming codelab（tonal / shadow elevation 说明）— https://developer.android.com/codelabs/jetpack-compose-theming
- Carbon Design System — Color overview（layering model、interaction states、token/role 定义）— https://carbondesignsystem.com/elements/color/overview/
- Carbon Design System — Themes overview — https://carbondesignsystem.com/guidelines/themes/overview/
- Fluent 2 Design System — Color（中性色层级、交互方向、平台差异、共享色在深色下调整）— https://fluent2.microsoft.design/color
- Fluent UI React v9 — Theme colors / tokens 文档 — https://react.fluentui.dev/?path=/docs/theme-colors--docs
- Ant Design — 阴影（4 档阴影规格、三层合成）— https://ant.design/docs/spec/shadow
- Ant Design — 色彩（色板与中性色）— https://ant.design/docs/spec/colors
- Ant Design — 定制主题（seed / map / alias token 体系）— https://ant.design/docs/react/customize-theme
- Primer（GitHub）— Foundations / Color — https://primer.style/foundations/color
- Radix Colors — Understanding the scale（12 步语义）— https://www.radix-ui.com/colors/docs/palette-composition/understanding-the-scale
- Radix Colors — Aliasing（mutable aliases、明暗两套映射）— https://www.radix-ui.com/colors/docs/overview/aliasing
- shadcn/ui — Theming（`:root` 与 `.dark` 令牌、`@custom-variant`）— https://ui.shadcn.com/docs/theming
- Tailwind CSS — Dark mode（`prefers-color-scheme` 默认、`.dark` / `[data-theme]` 覆盖、防 FOUC）— https://tailwindcss.com/docs/dark-mode
- Apple Human Interface Guidelines — Dark Mode — https://developer.apple.com/design/human-interface-guidelines/dark-mode
- Apple Human Interface Guidelines — Color（背景层级、systemGray 表、非反相）— https://developer.apple.com/design/human-interface-guidelines/color
- Apple Human Interface Guidelines — Materials（材质/半透明表达结构）— https://developer.apple.com/design/human-interface-guidelines/materials

### 一手令牌源码（本文所有 hex 的取数位置）

- Material 3 system tokens（`_md-sys-color.scss` / `_md-ref-palette.scss` / `_md-comp-filled-text-field.scss` / `_md-comp-navigation-bar.scss`，版本 v0_192）— https://github.com/material-components/material-web/tree/main/tokens/versions/v0_192
- Material 3 `Surface.kt`（`tonalElevation` 方向说明）— https://github.com/androidx/androidx/blob/androidx-main/compose/material3/material3/src/commonMain/kotlin/androidx/compose/material3/Surface.kt
- Material 3 `ColorScheme.kt`（`surfaceDim` / `surfaceBright` 跨主题恒定语义）— https://github.com/androidx/androidx/blob/androidx-main/compose/material3/material3/src/commonMain/kotlin/androidx/compose/material3/ColorScheme.kt
- Material Color Utilities — `hct.ts`（tone = L\*；Δ40 保证 3:1、Δ50 保证 4.5:1）— https://github.com/material-foundation/material-color-utilities/blob/main/typescript/hct/hct.ts
- Carbon themes（`@carbon/themes`，DTCG 2025.10 格式，四主题）— https://github.com/carbon-design-system/carbon/tree/main/packages/themes
- Carbon colors（`@carbon/colors` 调色板）— https://github.com/carbon-design-system/carbon/tree/main/packages/colors
- Fluent UI tokens（`packages/tokens/src/alias/lightColor.ts`、`darkColor.ts`、`utils/shadows.ts`）— https://github.com/microsoft/fluentui/tree/master/packages/tokens/src
- Fluent UI Card 样式（`useCardStyles.styles.ts`：`colorNeutralBackground1` + `shadow4`）— https://github.com/microsoft/fluentui/blob/master/packages/react-components/react-card/library/src/components/Card/useCardStyles.styles.ts
- Ant Design 主题算法（`components/theme/themes/{default,dark}/colors.ts`、`util/alias.ts`、`util/genStyleUtils`）— https://github.com/ant-design/ant-design/tree/master/components/theme
- Ant Design `colorBgElevated` JSDoc（`components/theme/interface/maps/colors.ts`）— https://github.com/ant-design/ant-design/blob/master/components/theme/interface/maps/colors.ts
- Primer primitives（`src/tokens/functional/color/bgColor.json5`、`fgColor.json5`、`src/tokens/functional/shadow/shadow.json5`，含 `org.primer.overrides.dark`）— https://github.com/primer/primitives/tree/main/src/tokens
- Radix Colors 源（`src/light/gray.ts`、`src/dark/gray.ts`）— https://github.com/radix-ui/colors/tree/main/src

### 规范

- WCAG 2.2 — SC 1.4.3 Contrast (Minimum) — https://www.w3.org/TR/WCAG22/#contrast-minimum
- WCAG 2.2 — Understanding SC 1.4.3（不四舍五入口径：4.499 不通过）— https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html
- WCAG 2.2 — Understanding SC 1.4.11 Non-text Contrast（3:1；drop-shadow 被吸收；hover 附加处理为 supplemental）— https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html
- APCA — The Easy Intro to the APCA Contrast Method（极性、对 WCAG 2.x 深色高估的批评；非 WCAG 要求）— https://git.apcacontrast.com/documentation/APCAeasyIntro
- MDN — `light-dark()`（Baseline 2024-05；需 `color-scheme: light dark`；第一参数为浅色）— https://developer.mozilla.org/en-US/docs/Web/CSS/color_value/light-dark
- DTCG Design Tokens Format Module（Carbon 令牌采用的 `$schema: .../2025.10/format.json`）— https://www.designtokens.org/tr/drafts/format/

### 本仓库内相关文档

- [`../ui/visual-spec.md`](../ui/visual-spec.md) — §0 硬规则、§0.1 生效范围、§1 深色色阶、§10.2 不可满足证明、§10.3 D-1 三候选、§10.4 浅色候选值
- [`./styling-layer.md`](./styling-layer.md) — 附录 B 最小样式层（`light-dark()` 写法与浅色候选值 `#E7EBF0` / `#F5F7FA` / `#FFFFFF` / `#EFF3F8`）；§9.1 `on-accent` 令牌；§9.2 三种修法
- [`./webui-design-standards.md`](./webui-design-standards.md) — WCAG 强制/惯例/无共识的三级证据标记来源
- [`../ui/design-framework.md`](../ui/design-framework.md) — §0.4 自我限制（设计决定不代拍）
