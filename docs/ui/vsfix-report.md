# visual-spec 对比度修复报告

状态：**修复记录**。修复对象 [`visual-spec.md`](./visual-spec.md)、[`design-framework.md`](./design-framework.md)、[`requirements-mined.md`](./requirements-mined.md)、[`README.md`](./README.md)、[`../research/webui-design-standards.md`](../research/webui-design-standards.md)。

日期：2026-12-05。所有数字由 Python 3 标准库按 WCAG 2.2 相对亮度公式实测，**判定不四舍五入**（符合 [WCAG 2.2 Understanding 1.4.11](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html) 的 "computed values should not be rounded"）。

---

## 0. 结论先行

| 问题 | 结论 |
| --- | --- |
| P1 标称值错误 | **已修**。§2 的 5 个标称值中 **4 个错误**（`text-secondary`/`text-tertiary`/`line-strong` 取自旧 card `#181A1D`，`focus` 取自旧 chrome `#0C0D0F`），仅 `text-primary` 正确；`text-disabled`/`line` 原本缺值。全表按当前令牌重算，并新增"对 raised"列与下限列 |
| P2 `text-tertiary` 在 raised 上 4.24 | **已修**。改前景 `#858E9A` → `#8A93A0`（对 raised **4.52:1**）。任务书列的方案 A「降 raised」**经计算不可行**，已否决 |
| P3 `line-strong` 未达 1.4.11 | **已修**。`#454B52` → `#71777E`（对 card **3.61:1**、对 raised **3.11:1**） |
| 附带发现 | §3 状态色 5 行标称值也是旧 card 的值（任务书未列），已一并重算；§3 `accent` 标称 8.21 属 chrome 值但未标注表面，已补三个表面并列 |

**额外发现（任务书未列）**：

1. **旧标称值的真实来源不是 `#141B24`**，而是**色阶重设前的 Penpot card `#181A1D`**（相对亮度 0.010217）。`#141B24` 是更早的 DESIGN-SPEC 值，从未与这些数字对应。这一发现修正了交叉审校报告的归因。
2. **§3 状态色表 5 行全部是旧 card 的值**（`#181A1D` 上的值逐个精确复现标称值）。任务书只提了 §2，但同一缺陷在 §3 更严重。
3. **§3 `accent` 标称 8.21:1 是对旧 chrome `#0C0D0F` 的值**（实测 8.11，标称 8.21 是 `#0A0B0D` 上的值——即色阶已更新但手势混用）。

---

## 1. 修正前后的对比度表

### 1.1 §2 文字与线条

**修正前**（只有 1/6 行是按当前令牌算的）：

| 令牌 | 值 | 对 card（标称） | 真实对 card | 真实对 raised | 问题 |
| --- | --- | ---: | ---: | ---: | --- |
| `text-primary` | `#EDEFF2` | 14.19 | 14.19 | 12.20 | ✅ 唯一正确行 |
| `text-secondary` | `#A8AFB9` | 7.89 | **7.39** | 6.35 | 旧 card `#181A1D` |
| `text-tertiary` | `#858E9A` | 5.26 | **4.93** | **4.24** | 旧 card + raised 不达 AA |
| `text-disabled` | `#5E6B7A` | — | 3.01 | 2.58 | 缺值 |
| `line` | `#2A2E33` | — | 1.20 | 1.03 | 缺值 |
| `line-strong` | `#454B52` | 1.98 | **1.85** | **1.59** | 旧 card + 违反 1.4.11 |
| `focus` | `#8EC5FF` | 10.7 | **9.02** | 7.75 | 旧 chrome `#0C0D0F` |

**修正后**（含新增的 raised 列与下限列）：

| 令牌 | 值 | 对 card `#1D2024` | 对 raised `#282C31` | 下限 |
| --- | --- | ---: | ---: | --- |
| `text-primary` | `#EDEFF2` | **14.19:1** | **12.20:1** | ≥12:1（§0 自定） |
| `text-secondary` | `#A8AFB9` | **7.39:1** | **6.35:1** | ≥4.5:1 |
| `text-tertiary` | **`#8A93A0`** | **5.26:1** | **4.52:1** | ≥4.5:1 |
| `text-disabled` | `#5E6B7A` | 3.01:1 | 2.58:1 | 豁免（禁用态） |
| `line` | `#2A2E33` | 1.20:1 | 1.03:1 | 无（装饰） |
| `line-strong` | **`#71777E`** | **3.61:1** | **3.11:1** | ≥3:1（1.4.11） |
| `focus` | `#8EC5FF` | **9.02:1** | **7.75:1** | ≥3:1（1.4.11） |

### 1.2 §3 强调色（任务书未列，同轮修正）

| 令牌 | 值 | 修正前标称 | 真实值 | 修正后写法 |
| --- | --- | ---: | --- | --- |
| `accent` | `#7FA8F0` | 8.21（旧 chrome） | 对 card 6.82 / 对 raised 5.86 / 对 chrome 8.21 | 三表面并列 |
| `accent-solid` | `#2A5FB8` | 白字 4.5:1 | 白字 **6.13:1**；`text-primary` **5.32:1** | 改为实测值 |
| `accent-model` | `#4FD1C5` | 7.53 / 10.56 | 一致 | 不变 |

`accent-solid` 原标"白字 4.5:1"是下限冒充实测值——真实 6.13:1，余量充足。

### 1.3 §3 状态色（任务书未列，5/5 行全错）

| 状态 | 前景 / 底色 | 标称 | 对底色 | 对 card | 对 raised |
| --- | --- | ---: | ---: | ---: | ---: |
| success | `#5FCB93` / `#0D2A1E` | 8.68 | **7.64** | **8.14** | 6.99 |
| warn | `#E0A95C` / `#2A2012` | 8.30 | **7.61** | **7.79** | 6.69 |
| danger | `#E8797F` / `#2D151A` | 6.20 | **6.06** | **5.82** | 5.00 |
| handoff | `#B7A2F2` / `#201B36` | 7.86 | **7.44** | **7.37** | 6.33 |
| info | `#6FC0D4` / `#0C2530` | 8.44 | **7.68** | **7.92** | 6.80 |

标称值逐个与 **`#181A1D` 上的值完全相等**（8.68 / 8.30 / 6.20 / 7.86 / 8.44），确认同一来源错误。全部仍 ≥4.5:1，最低 danger 对 raised 5.00:1——**无合规风险，但数字全部错误**。

---

## 2. `line-strong` 新值的选择

### 2.1 候选实测

冷灰色族（保持原值 `#454B52` 的 R/G/B 步进比例）：

| 候选 | 亮度 | 对 card | 对 raised | 对 canvas | 判定 |
| --- | ---: | ---: | ---: | ---: | --- |
| `#5A626B` | 96.9 | 2.64 | 2.27 | 2.93 | ✗ |
| `#616970` | 103.8 | 2.93 | 2.52 | 3.25 | ✗ |
| `#666E76` | 108.9 | 3.16 | 2.71 | 3.50 | ✗ 对 raised 不足 |
| `#6B7379` | 113.7 | 3.39 | 2.91 | 3.76 | ✗ 对 raised 不足 |
| `#6F757C` | 116.2 | 3.51 | **3.02** | 3.89 | ⚠ 通过但无余量 |
| **`#71777E`** | **118.2** | **3.61** | **3.11** | 4.01 | ✅ **采用** |
| `#767F87` | 125.7 | 4.01 | 3.45 | 4.45 | 过亮 |

任务书给的四个候选**全部不达标对 raised**：`#5A626B`/`#616970`/`#666E76`/`#6B7379` 的对 raised 分别为 2.27 / 2.52 / 2.71 / 2.91——全部 <3:1。原因是任务书候选是按「对 card ≥3」筛的，而 `TextInput` 的实际底色是 `raised`。

### 2.2 为什么是 `#71777E`

1. **以 raised 为判定面**：`line-strong` 用于 `TextInput` 描边，而 `TextInput` 底色是 `raised`。WCAG 1.4.11 要求与**相邻色**对比，即描边内侧的 `raised`。对 card 的 3:1 是附带满足的（3.61）。
2. **最小充分值**：`#6F757C` 是数学上的首个通过值（3.02:1），余量仅 0.02，任何色值微调或显示器 sRGB 偏差都会跌破；`#71777E` 给到 0.11 余量（3.1054 未取整），是"最暗档 + 最小可容差余量"的平衡点。
3. **保持冷灰色相**：原值 `#454B52` 的通道差为 R→G +6、G→B +7；新值 `#71777E` 为 R113/G119/B126，同样 +6/+7。**色相角完全不变**，只提亮度——不会出现任务书警告的"偏暖"。
4. **不与文字色抢**：亮度 118.2，低于 `text-tertiary`（146.0）与 `text-secondary`（174.2）。描边仍明显弱于文字，符合 §7"靠表面色差建立层次，不靠描边"。
5. **仍显著弱于聚焦态**：`focus #8EC5FF` 对 raised 7.75:1，是描边的 2.5 倍——聚焦指示器依然一眼可辨。

**代价**：次级按钮与输入框的描边会比之前明显（原 1.59:1 几乎不可见）。这是 1.4.11 的强制要求；1.4.11 明确豁免"禁用控件"与"装饰性元素"，但不豁免可交互控件的边界。

---

## 3. `text-tertiary` 的处理决定：选 B（改前景），A 不可行

### 3.1 方案 A 的数学反证

任务书方案 A「`raised` 降到 `#24272C`」**无法同时满足 §0 与 AA**。推导：

1. §0 硬规则要求 `card → raised` 亮度差 ≥8。`card #1D2024` 的亮度是 31.65，故 `raised` 亮度必须 **≥39.65**。
2. 在固定亮度下，WCAG 相对亮度**取最小值的颜色是灰色**（三通道相等）——因为线性化函数 `f` 是凸函数，而亮度约束是线性加权和，凸函数在单纯形上的最小值在对称点取得。`#24272C` 亮度仅 38.72，**已经不满足 §0**（差值 7.07 < 8）。
3. 即使放宽到亮度恰为 39.65 的灰色 `#28282D` 级别，其相对亮度为 **0.020892**。`#858E9A` 的相对亮度为 0.266656，最大可能对比度 = (0.266656+0.05)/(0.020892+0.05) = **4.4668:1**——**低于 4.5**。
4. 任何非灰色 `raised` 在该亮度下相对亮度只会更高，对比度只会更**低**。故方案 A 的可行域是空的。

**结论：在 §0「相邻差 ≥8」不变的前提下，"降 raised 到能让 tertiary 达标"在数学上不存在解。** 这修正了 `dark-scale.md` 与 visual-spec §9 中"倾向降 raised"的原判断——原判断只验算了 `#24272C`（忽略了它违反 §0），没有验算 §0 约束下的上界。

### 3.2 选择的实现

`text-tertiary`：`#858E9A` → **`#8A93A0`**

| 对象 | 对 card | 对 raised | 对 canvas | 对 chrome |
| --- | ---: | ---: | ---: | ---: |
| 旧 `#858E9A` | 4.93 | **4.24** ✗ | 5.47 | 5.94 |
| 新 `#8A93A0` | **5.26** | **4.52** ✓ | 5.84 | 6.34 |

- 通道步进保持 R→G +9、G→B +12→+13（`#858E9A` = 133/142/154，`#8A93A0` = 138/147/160），**冷灰色相不变**，只是整体提亮 5 个 R 单位。
- 对 raised 4.5234（未取整），余量 0.023——很小，但这是 §0 约束下的**最优解**：任何再暗一档的冷灰（如 `#89929F`）对 raised 只有 4.47，不达标。
- 潜在风险已写入文档：余量小意味着若未来调 `raised` 亮度，必须重算此值。

### 3.3 为什么不动 raised（即使不考虑数学）

`raised` 是 4 个表面令牌之一，被 `Card`、`TextInput`、`Pill`、`Tab`、`SideNav` 当前项等 10+ 组件引用，且是 Penpot 已落地的组件主实例值。改它的回归面远大于改一个文字令牌。而 `#8A93A0` 的改动只影响文字色，且色相不变——在截图层面几乎不可见。

---

## 4. §9 未决清单的变化

**修正前**（3 项，第 1 项即 P2/P3 相关）：

1. `text-tertiary` 在 raised 上 4.24 —— 已解决
2. 状态底色在新 card 上分离度不足 —— 保留
3. 浅色主题未系统化 —— 保留

**修正后**：第 1 项移入新设的 **§9.1「本轮已解决」**，并明确记录 P3（`line-strong`，原先**根本不在清单里**）也已修。剩余未决 2 项：

1. 状态底色在新 card 上分离度不足（`#0C2530` 对 card 仅 +0.8）——本轮未动，属 §3 的设计判断
2. 浅色主题未系统化——**已补充说明**"其文字色尚未按 WCAG 重算（深色侧本轮已全部重算）"，避免读者误以为两侧同等可信

`design-framework.md` 侧：**U-6 标记为已解决并新增 §7.4 R-4**（保留 U-6 行占位以维持 U 编号连续）；**新增 §7.4 R-5** 登记 `line-strong` 修复。README 的"16 项待定"改为"16 项待定编号，其中 U-6 已解决并留档"。

---

## 5. 受影响的其它文档（已同步）

| 文档 | 改动 | 理由 |
| --- | --- | --- |
| `visual-spec.md` §2 | 重算整表 + 新增 raised 列与下限列 + 取色理由 | P1/P2/P3 主体修复 |
| `visual-spec.md` §3 | `accent`/`accent-solid` 修正，状态色表加两列 | 同源错误（旧 card `#181A1D`） |
| `visual-spec.md` §3.1 | 面包屑 `#858E9A` → `#8A93A0` | tertiary 令牌值变更 |
| `visual-spec.md` §6 | `TextInput` 行补描边令牌值与 3.11:1 | 让组件规格与 §2 自洽 |
| `visual-spec.md` §9 | 第 1 项移入 §9.1，补浅色主题的对比度状态 | 未决清单去 stale |
| `design-framework.md` S-12.2 | 标准补"必须分类别固定下限"、判定补"必须逐表面测，以最差表面判定" | 交叉审校 §1.3.2 第 4 项指出的判定缺口；不引入数值（框架零色值/零尺寸规则不变） |
| `design-framework.md` §6 边界表 | "颜色"行改为"§2 已给出四类下限…深色侧已重算，浅色侧尚未" | 原称"已定"不成立 |
| `design-framework.md` §7.3/§7.4 | U-6 标记已解决；新增 R-4、R-5 | 修复需在框架侧留痕 |
| `design-framework.md` §9.1（visual-spec） | — | 见上 |
| `requirements-mined.md` R-178 | 加注：未决已解决，注明降 raised 不可行的理由 | 提取产物原文不改写，用注记保持可追溯（沿用 R-174 的既有惯例） |
| `requirements-mined.md` R-201 | 加注：3 项未决中第 1 项已解决，另修了未列的 line-strong | 同上 |
| `requirements-mined.md` 6 处 `visual-spec.md:行号` 引用 | 因 §2/§3 扩写导致行号下移，逐处校正 | 行号引用失效会误导回源 |
| `docs/ui/README.md` | "16 项待定"补注 U-6 已解决 | 计数口径 |
| `../research/webui-design-standards.md` §6.1 / §9.1 M3 / 判断表 | 三处 `text-tertiary 4.24 不达标` 改为"曾不达标，已修"并注明改法 | 该文是 WCAG 判据的来源，保留旧结论会与新规范矛盾 |

**明确不改**：

- `.scratch/web-ui/` 全部（DESIGN-SPEC、dark-scale、discussion、review）：按 `docs/ui/README.md` 约定，`.scratch` 是上一轮快照，不作设计依据，也不回写。
- `framework-cross-review.md`：其文首已有"冻结快照"声明，正文保留修复前的实测值作为审校证据；该文 §1.3.4 与 §5.2 第 14/18 项的判断在本轮已被落实。
- `design-framework.md` 的零实现泄漏约束：R-4/R-5 初稿写入了 3 个 hex 色值，**已改写为不含色值的表述**，实测 hex 数仍为 0、组件名 0。

---

## 6. 自检（可复跑）

脚本见 §8 附录（解析文档表格、逐行重算并与标称比对，全部通过才 exit 0）。工作目录仓库根。

**6.1 §2/§3 每一行重算与文档一致**

```
§2 文字与线条（逐行重算）
令牌             值            对card      标称   对raised      标称  ok
text-primary   #EDEFF2      14.19   14.19     12.20   12.20  OK
text-secondary #A8AFB9       7.39    7.39      6.35    6.35  OK
text-tertiary  #8A93A0       5.26    5.26      4.52    4.52  OK
text-disabled  #5E6B7A       3.01    3.01      2.58    2.58  OK
line           #2A2E33       1.20    1.20      1.03    1.03  OK
line-strong    #71777E       3.61    3.61      3.11    3.11  OK
focus          #8EC5FF       9.02    9.02      7.75    7.75  OK

§3 accent / accent-model 全部核对通过
§3 状态色 5/5 行全部 OK（对底色 / 对 card / 对 raised 三列）
```

**6.2 `line-strong` 对 card 与 raised 均 ≥3:1**

```
line-strong 对 card ≥3         3.6145  ≥3.0  OK
line-strong 对 raised ≥3       3.1054  ≥3.0  OK
```

**6.3 `text-tertiary` 对 raised 有明确结论**

```
text-tertiary 对 card ≥4.5     5.2648  ≥4.5  OK
text-tertiary 对 raised ≥4.5   4.5234  ≥4.5  OK
```

**6.4 §0 与其它阈值**

```
§0 相邻层级亮度差 ≥ 8
  chrome  10.93 -> canvas  21.79  Δ+10.86  OK
  canvas  21.79 -> card    31.65  Δ+9.86   OK
  card    31.65 -> raised  43.51  Δ+11.86  OK
text-secondary 对 raised 6.3535 ≥4.5；focus 7.7471 ≥3；accent 5.8613 ≥3
```

**6.5 无遗留旧数值**

```bash
# 活跃文档（排除冻结快照 framework-cross-review.md 与 .scratch/）
grep -rn '454B52\|858E9A' docs/ui/*.md docs/research/*.md README.md | grep -v framework-cross-review
```

命中仅剩**修复说明中"由 X 改为 Y"的历史引用**（`visual-spec.md` §2 取色理由、§9.1、R-4/R-5、requirements 注记、research 后补注），**无任何一处把旧值当作现行令牌值**。`requirements-mined.md` 的 R-178/R-201 原文保留旧值是有意的（提取产物可追溯性），且都已紧跟"已解决"注记。

**6.6 框架结构不变量**

```
standards: 113 unique 113      ✅ 未变
U ids: [1..16] continuous      ✅ 未变（U-6 保留行、标记已解决）
judgement items: 125           ✅ 未变
four-part missing: []          ✅ 113 条四段齐全
hex colors in framework: 0     ✅ 零色值约束未破坏
component words: 0             ✅ 零组件名约束未破坏
```

---

## 7. 遗留与建议

1. **`text-tertiary` 对 raised 余量仅 0.023**（4.5234 vs 4.5）。这是 §0 约束下的最优解，但很薄。建议在 `visual-spec.md` §0 附近加一句"任何表面亮度调整必须重算 §2 全表"——本轮已隐含在 §2 的方法段，可考虑显式化。
2. **状态色对 raised 的最低值是 danger 5.00:1**，对 card 5.82:1。虽达标，但若未来把状态色用于 `raised` 上更密集的呈现，余量需复查。
3. **浅色主题未重算**——已在 §9 显式标注。这是目前 visual-spec 最大的未验证面。
4. **Penpot 侧未同步**：`line-strong` 与 `text-tertiary` 的新值尚未写入 Penpot 组件库。按本文档定位（"本文是 Penpot 设计稿与未来 Rust 前端实现共用的视觉基线"），Penpot 侧需另起任务落地，否则设计稿与规范继续背离。
5. **`line-strong` 提亮后，次级按钮与输入框的视觉重量增加**。§7"靠表面色差建立层次，不靠描边"的原则未变，但建议在 Penpot 落地后做一次视觉复核，确认描边没有抢过卡片层级。

---

## 8. 附录：复跑脚本

保存为任意 `.py` 文件后 `python3 <file>` 运行。脚本直接解析 `visual-spec.md` 的表格，不硬编码标称值——文档改了而数字没跟上时会失败。

```python
import re, sys
DOC = "docs/ui/visual-spec.md"

def lum(h):
    h = h.lstrip("#")
    r, g, b = (int(h[i:i+2], 16)/255 for i in (0, 2, 4))
    f = lambda v: v/12.92 if v <= 0.03928 else ((v+0.055)/1.055)**2.4
    return 0.2126*f(r) + 0.7152*f(g) + 0.0722*f(b)

def cr(a, b):
    l1, l2 = lum(a), lum(b)
    return (max(l1, l2)+0.05)/(min(l1, l2)+0.05)

def brightness(h):
    h = h.lstrip("#")
    r, g, b = (int(h[i:i+2], 16) for i in (0, 2, 4))
    return 0.2126*r + 0.7152*g + 0.0722*b

CARD, RAISED, CANVAS, CHROME = "#1D2024", "#282C31", "#141619", "#0A0B0D"
text = open(DOC, encoding="utf-8").read()
fails = []

# §2 七个令牌行：逐行重算对 card / 对 raised
sec2 = text.split("## 2. 文字与线条")[1].split("## 3.")[0]
rows = re.findall(r"^\| `([\w-]+)` \| `(#[0-9A-F]{6})` \| [^|]*?([\d.]+):1[^|]*\| [^|]*?([\d.]+):1", sec2, re.M)
assert len(rows) == 7, f"§2 expected 7 rows, got {len(rows)}"
for name, val, c1, c2 in rows:
    for claim, bg in ((float(c1), CARD), (float(c2), RAISED)):
        real = round(cr(val, bg), 2)
        if abs(real - claim) > 0.005:
            fails.append((name, val, bg, real, claim))

# §3 状态色：对底色 / 对 card / 对 raised 三列
sec3 = text.split("## 3. 强调色与状态色")[1].split("### 3.1")[0]
st = re.findall(r"^\| (success|warn|danger|handoff|info) \| `(#[0-9A-F]{6})` \| `(#[0-9A-F]{6})` \| [^|]*?([\d.]+):1[^|]*\| [^|]*?([\d.]+):1[^|]*\| [^|]*?([\d.]+):1", sec3, re.M)
assert len(st) == 5, f"§3 expected 5 status rows, got {len(st)}"
for name, fg, bg, c1, c2, c3 in st:
    for claim, ref in ((float(c1), bg), (float(c2), CARD), (float(c3), RAISED)):
        real = round(cr(fg, ref), 2)
        if abs(real - claim) > 0.005:
            fails.append((name, fg, ref, real, claim))

# 阈值断言（未四舍五入）
for label, value, floor in [
    ("line-strong/card",  cr("#71777E", CARD),   3.0),
    ("line-strong/raised",cr("#71777E", RAISED), 3.0),
    ("tertiary/card",     cr("#8A93A0", CARD),   4.5),
    ("tertiary/raised",   cr("#8A93A0", RAISED), 4.5),
    ("secondary/raised",  cr("#A8AFB9", RAISED), 4.5),
    ("focus/raised",      cr("#8EC5FF", RAISED), 3.0),
    ("accent/raised",     cr("#7FA8F0", RAISED), 3.0),
]:
    if value < floor:
        fails.append((label, value, floor))
    print(f"  {label:<20}{value:8.4f}  >= {floor}")

# §0 相邻层级亮度差 >= 8
seq = [("chrome", CHROME), ("canvas", CANVAS), ("card", CARD), ("raised", RAISED)]
for (n1, c1), (n2, c2) in zip(seq, seq[1:]):
    d = brightness(c2) - brightness(c1)
    print(f"  {n1:>7} -> {n2:<7} D{d:+.2f}")
    if d < 8:
        fails.append((n1, n2, d))

if fails:
    print("FAILURES:", fails); sys.exit(1)
print("ALL CHECKS PASSED")
```
