# Leptos 样式层方案研究

**研究日期**：2026-12-06
**研究对象**：Loimi WebUI 样式层——即在「Leptos SSR + islands、JS 最低限度、自建组件库、深色优先 + 浅色变体、中英双语、数据密集型」这组约束下，CSS 如何写、如何编译、如何隔离、如何换肤。
**上游文档**：[`visual-spec.md`](../ui/visual-spec.md)（令牌与组件规格的唯一有效来源）、[`ui-framework-selection.md`](./ui-framework-selection.md)（Leptos SSR + islands 已定）、[`webui-design-standards.md`](./webui-design-standards.md)（`docs/ui/design-framework.md` 的 120 条标准）。
**技术基线**：`leptos 0.8.23`、`cargo-leptos 0.2.x`、`lightningcss 1.0.0-alpha.72`（Rust crate）、Lightning CSS 1.33.0（npm，仅用于对照）、Tailwind CSS 4.3.5、UnoCSS 66.13.1、`stylance 0.8.4`、Firefox Nightly（用于渲染验证）。

**证据标记**（沿用本仓库惯例）：`[P]` 一手已验证（官方文档 / 源码 / crates.io API / **本文实际执行的编译与测量**）· `[S]` 二手 · `[NV]` 未验证 · `[估]` 工程量估算，非实测。

**本文的边界**：
1. **不修改 `visual-spec.md` 的任何令牌值。** 凡发现规范内部冲突或不可满足处，登记为 FINDING 并给出可选修法，由设计侧裁决。
2. **本文实测的是样式层本身**（编译产物字节数、类名生成、SSR 注入路径、浏览器渲染），**不是一个完整的 Leptos 应用**。凡涉及 Leptos 运行时行为，均为阅读官方文档与 `cargo-leptos` 源码，未跑起完整应用。
3. `[估]` 的工程量数字未经验证，只用于比较量级。

**本文自己执行过的验证**（区别于引用）：

| # | 验证 | 方法 | 结果 |
| --- | --- | --- | --- |
| V1 | `cargo-leptos` 的 CSS 管线到底是什么 | 克隆 `leptos-rs/cargo-leptos` 读 `src/compile/style.rs`、`src/compile/tailwind.rs`、`src/config/version.rs`、`src/ext/exe.rs` | Sass → 拼接 Tailwind 输出 → **Lightning CSS `StyleSheet::parse` + `minify(targets)` + `to_css(minify: release)`** [P] |
| V2 | Lightning CSS 的 CSS Modules 能否纯 Rust 使用 | 写 `build.rs`，用 `lightningcss` crate 解析 `.module.css`，导出类名常量 + 打包 CSS，`cargo test` | 通过，**7 个断言全绿**；产物见 §4.1 [P] |
| V3 | 类名 pattern 的 `[name]` 语义 | 同一文件 3 个类，测试 4 种 pattern | **`[name]` 是文件名**：`loimi-[name]-[hash]` 使 3 个类坍缩成 1 个；必须用 `[local]` [P] |
| V4 | 两个 Lightning CSS 实例的哈希是否一致 | npm `1.33.0` vs crate `alpha.72` 编译同一文件 | **不一致**（`9b48uG` vs `I6CRQq`）→ 类名与 CSS 必须同一进程产出 [P] |
| V5 | `composes` 与 `@layer` 是否相容 | 组合测试 | **不相容**：`The composes property cannot be used within nested rules` [P] |
| V6 | `@layer` 的优先级是否取决于拼接顺序 | 两个文件，一含前置 `@layer` 语句一不含 | **是**：无前置语句时「先遇到的层」胜出，与命名无关 → 必须显式声明层序 [P] |
| V7 | `light-dark()` 与 `@property` 注册冲突 | Lightning CSS 降级产出 + 真实 Firefox Nightly 渲染 + 截图取像素 | 降级产出是 `var(--lightningcss-light,X)var(--lightningcss-dark,Y)` 双 token 拼接；**实测两主题均渲染正确**，但 `@property` 会**掩盖缺失声明**（未定义时回落 `initial-value` 而非报错）[P] |
| V8 | Tailwind v4 的扫描器能否识别 Leptos 的 `class:name=...` | `@source` 指向 `.rs`，12 组探针 | **能，但有边界**：`view!{<span class:bg-x=…>}` ✅、`"x class:bg-x"` ✅、**字符串首位的 `"class:bg-x"` ❌** [P] |
| V9 | CSS 令牌架构的字节代价 | 三种主题令牌写法 + Lightning CSS 实测 | 重复块 668 B / `light-dark()` 668 B / `light-dark()` 降级后 1420 B（gzip 336 / 336 / 413）[P] |
| V10 | 完整组件库的 CSS 体积 | 40 个 Loimi 保真度的 `.module.css` → build.rs → Lightning CSS | **56,786 B / gzip 3,128 / brotli 2,437** [P] |
| V11 | Tailwind 与 CSS Modules 的同条件对比 | 同 2 个组件、同令牌，两种写法 | Tailwind `9,791 B / 2,823 gzip / 2,460 br`；CSS Modules `2,543 B / 891 gzip / 733 br` → **3.2× gzip** [P] |
| V12 | 工具类对 HTML 载荷的代价 | 同 100 行表格，两种写法 | 工具类 `63,000 B / 624 gzip`；语义类 `24,700 B / 283 gzip` → **2.55× raw / 2.2× gzip** [P] |
| V13 | 浅色令牌是否满足 `visual-spec.md` §0 与 WCAG | 按规范公式重算 + 全角色矩阵 | **§0 在浅色下不可满足**；**主按钮文字色 2.93:1 不达 AA** [P] |
| V14 | `light-dark()` 的参数顺序 | 真实 Firefox Nightly，`color-scheme: light` 下渲染 `light-dark(#111111, #eeeeee)` 并取像素 | **第一个参数是浅色**（实测 `rgb(17,17,17)`）。写反会把整个主题镜像反，且不报错 [P] |
| V15 | 附录 B 的最小可行样式层是否真的可用 | 从文档抽出 CSS → Lightning CSS 编译（2,706 B / gzip 949）→ Firefox Nightly 两主题渲染取像素 | **通过**：深色 `chrome #0A0B0D`/`raised #282C31`/`card #1D2024`，浅色 `raised #EFF3F8`/`card #FFFFFF`、`chrome #E7EBF0`（后者为本文提案，规范未定义浅色 chrome）；令牌解析与渲染一致 [P] |


> **整合状态（2026-12-06）**：§9.1 的 FINDING-1 已按本文推荐修法 1 落地——`visual-spec.md` §10.1 新增 `on-accent` 令牌（深色 `#EDEFF2` / 浅色 `#F5F9FF`，对 `accent-solid #2A5FB8` 分别 5.32:1 / 5.80:1），并在其 §3 令牌表、§6 `Button` 行、§11 硬要求中登记。§9.2 的 FINDING-2 已把"§0 只对深色生效"作为**事实**写入 `visual-spec.md` §0.1 与 §10.2；三个修法按任务要求**未替设计拍板**，登记为该文 §10.3 的**待决策 D-1**（附 A/B/C 代价对比）。§8.1 的技术方案未进 `visual-spec.md`（视觉规范不承担技术方案），由 `visual-spec.md` §11 以"归属实现层 + 两条可判定硬要求"的方式引用本文。逐条落点见 `docs/ui/integrate-round3.md`。

---

## 结论摘要

**结论先行：推荐「Lightning CSS（Rust crate，跑在 `build.rs` 里）+ CSS Modules + 显式 `@layer` + data 属性变体 + CSS 自定义属性令牌 + SSR 注入的 `data-theme`」。整条链路零 Node、零 CSS-in-JS 运行时、零客户端样式注入，产物是编译期 `&'static str` 与一个静态 CSS 文件。**

七条决定性事实，按对决策的冲击排序：

1. **`cargo-leptos` 内部已经在用 Lightning CSS。** `src/compile/style.rs` 直接 `use lightningcss::{stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet}, targets::{Browsers, Targets}}`，对 Sass/Tailwind/纯 CSS 的**统一终点**做 `minify` 与 `to_css` [P]。所以「用 Lightning CSS」不是新增依赖，而是**把已有的那一步提到台前并可编程**。这一条把「Lightning CSS 能不能替代 PostCSS」变成「PostCSS 在这个栈里本来就不存在」。

2. **CSS Modules 可以完全由 Rust 完成，且我把它跑通了。** `lightningcss` crate 的 `ParserOptions.css_modules` + `ToCssResult.exports` 提供类名映射；`build.rs` 用它同时产出 **`bundle.css`（`include_str!`）** 与 **`classes.rs`（`pub const root: &str`）**，`cargo test` 断言两者不漂移 [P]。这是「自建组件库 + 零运行时 + 编译期类型安全」三者的唯一交点。

3. **工具类方案的代价不在 CSS，在 HTML，而且这部分不可缓存。** 同 100 行表格：工具类 HTML `63,000 B`，语义类 `24,700 B`，**gzip 624 vs 283** [P]。整页更极端：`class` 属性占 HTML 字节的 **68%（7,231 / 10,611）** [P]。SSR 的每一页都重复付这笔钱，而 CSS 只付一次。这是数据密集型后台选择「语义类 + 组件 CSS」而非工具类的**第一性理由**——不是审美，是 SSR 经济学。

4. **CSS 体积在这个应用里根本不是约束。** 40 个组件（Loimi 保真度）的完整组件库 CSS 是 **gzip 3,128 B** [P]。整个库 gzip 3 KB 意味着：tree-shaking 无意义、分片无意义、「原子类更小」的论据失效。同条件 2 组件的公平对比里 Tailwind 是 **3.2× gzip** [P]（其固定开销来自 `@theme` 层 1,030 B + 23 个 `@property` 块 1,870 B，与应用规模无关）。

5. **Tailwind v4 的扫描器能读 `class:name=…`，但有一个未文档化的边界。** 12 组探针显示：属性位置与词中位置都能提取，**只有字符串字面量首位的 `"class:bg-x"` 提取不到** [P]。`cargo-leptos` 为此在默认 `tailwind.config.js` 里塞了一个 transform：`rs: (content) => content.replace(/(?:^|\s)class:/g, ' ')` [P]——这行代码本身就是「工具类方案与 Leptos 语法不咬合」的证据。若采用构件库路线，这个咬合问题整体消失。

6. **现代 CSS 已经足够支撑零 JS 样式层，且大部分特性已 Baseline。** `@layer`（2022-03）、`:has()` 与 Nesting（2023-12）、Container Queries（2023-02）、`color-mix()`/`oklch()`（2023-05）、`light-dark()` 与 `text-wrap: balance`（2024-05）全部 **Baseline high** [P]。**`@scope`**（2026-03）与 **`@starting-style`**（2024-08）是 Baseline low 但可用；**anchor positioning** 的 feature 标记是 `false`，但 325 个 compat key 里**只有 2 个**（`position-visibility` 的两个子值）非 Baseline [P]——核心锚点定位在 Chrome 125+/Safari 26+/Firefox 147+ 实为可用。**唯一真正不可用的是 `if()`、`interpolate-size`、customizable `<select>`**（单浏览器）。

7. **`visual-spec.md` 的浅色主题有两个可判定的缺陷（FINDING-1 / FINDING-2），且其中一个不是「未重算」而是「结构上不可满足」。** ①主按钮用 `text-primary`：深色下 `#2A5FB8` 对 `#EDEFF2` = **5.32:1** 达标，浅色下 `#2A5FB8` 对 `#14171B` = **2.93:1**，违反 WCAG 1.4.3 AA [P]。②§0 的「相邻表面亮度差 ≥ 8」在浅色下**结构上不可满足**：`visual-spec.md` §9.2 把浅色 `card` 定为 `#FFFFFF`（亮度上限 255），而 §0 要求 `raised` 比 `card` 更高一级且差 ≥ 8，即需要亮度 ≥ 263——**不存在这种颜色** [P]。这不是配色没调好，是规则本身只对深色成立。

**一句话推荐**：**Lightning CSS + CSS Modules + 显式 `@layer` 层序 + `data-*` 变体 + `@property` 注册的语义令牌 + `light-dark()`（浅色）+ Container Queries + `:has()`**，构建在 `build.rs` 里完成，产物是 `include_str!` 的静态 CSS 与 `&'static str` 类名常量。

---

## 一、CSS 方案谱系与 SSR 适配

### 1.1 Leptos 自己没有样式立场

Leptos 书明说：

> "Leptos is in this latter camp: the framework itself has no opinions about CSS at all, but provides a few tools and primitives that allow others to build styling libraries." — [Interlude: Styling](https://book.leptos.dev/interlude_styling.html) [P]

书中列出的五条路线，以及它们在这套约束下的判定：

| 路线 | 机制 | SSR | 客户端 JS | 判定 |
| --- | --- | --- | --- | --- |
| Plain CSS（`trunk`/`cargo-leptos`） | `<link>` 到 `/pkg/{name}.css` | ✅ 静态文件 | 0 | 可用，但无隔离 |
| TailwindCSS | 扫描源文件生成原子类 | ✅ 静态文件 | 0 | 可用，代价见 §1.4 |
| **Stylers** | `style!{}` 宏，编译期抽取 | ✅ | 0 | ❌ **2023-09 后停更**（`1.0.0-alpha`，26,984 下载）[P] |
| **Stylance** | `import_style!` proc macro + CLI，纯 Rust | ✅ 文件 | 0 | 可用，见 §2.2 |
| **Styled** | 运行时作用域 | ⚠️ | **运行时注入** | ❌ 违反 JS 最低限度 |

`leptos-use` 没有样式工具：它已被官方标记 deprecated，拆成微 crate 只做 re-export，`use_color_mode` 是唯一的主题相关项 [P]。**样式层不能指望 Leptos 生态提供。**

### 1.2 主方案：CSS Modules，编译期完成

**为什么不是 scoped 属性（Angular 式）**：`leptos-scoped-style` 0.1.1 用「按组件类型引用计数的 `<style>` 标签，最后一个实例卸载时移除」[P]——这是**客户端 DOM 操作**，且每组件一个 `<style>` 元素。SSR 下它能通过 `leptos_meta::Style` 提前输出，但客户端仍需运行逻辑去比对、去重、移除。反过来，CSS Modules 是**纯编译期字符串变换**：`class` 就是一个哈希后的名字，运行时不存在「样式作用域」这个概念。全库下载量 153 次 [P]，也不构成可依赖的基础。

**为什么不是 Shadow DOM**：Declarative Shadow DOM 是 Baseline high（2024-02）[P]，SSR 可用；自定义属性会穿透 shadow 边界，令牌能继承。但代价是：每个组件多一份 `<template shadowrootmode>` 的 HTML、`position: sticky` 的表头与外部滚动容器的关系被切断、`:has()` 无法跨边界做父级联动、且 `@layer` 的层序在多个 shadow root 内各自重算。对一张需要固定表头 + 固定首列 + 行选中 + 外部虚拟滚动的密集表格，这些代价换不到任何收益——**CSS Modules 的隔离已经足够，因为它隔离的是「作者命名」，不是「层叠」。**

**CSS Modules 的实际行为（实测）**：

```
输入  styles/button.module.css
  .root { display: inline-flex; height: 32px; padding-inline: var(--s3); }
  .root[data-variant="primary"] { background: var(--accent-solid); }
  .icon { inline-size: 16px; }

输出  bundle.css
  @layer components{.loimi-button-module-root-I6CRQq{…}.loimi-button-module-root-I6CRQq[data-variant=primary]{…}.loimi-button-module-icon-I6CRQq{…}}

输出  classes.rs
  pub mod button_module {
      pub const icon: &str = "loimi-button-module-icon-I6CRQq";
      pub const root: &str = "loimi-button-module-root-I6CRQq";
  }
```

**三个必须写进规范的坑**（都是实测）：

1. **`[name]` 是文件名，不是类名。** `loimi-[name]-[hash]` 会把同一文件的 `.root`/`.icon`/`.label` **全部映射成同一个字符串**（实测 3 → 1）[P]。正确 pattern：`loimi-[name]-[local]-[hash]` 或 `loimi-[local]-[hash]`。这个坑不写下来一定会踩，且症状是「组件一半样式失效」而非报错。
2. **类名与 CSS 必须同一进程产出。** npm Lightning CSS 1.33.0 与 crate alpha.72 对同一文件给出不同哈希（`9b48uG` vs `I6CRQq`）[P]。所以：**要么全程 Rust crate，要么全程 npm**。混用会导致「class 存在、CSS 里没有」，同样是静默失败。
3. **`composes` 不能与 `@layer` 共存。** `The composes property cannot be used within nested rules` [P]。`composes` 是 CSS Modules 的继承机制，而 `@layer` 块本身就是嵌套规则。结论：**放弃 `composes`，变体一律走 `data-*` 属性**（§4.2）。这反而是好事——它把变体表达从「类名拼接」推向「属性 + CSS 选择器」，天然零 JS。

### 1.3 各方案在 SSR 下的 FOUC 与注入路径

FOUC 的根因只有两个：**样式在首屏 HTML 之后到达**，或**样式在客户端算出来**。逐个排除：

| 方案 | 样式何时可用 | FOUC 风险 | 依赖 JS |
| --- | --- | --- | --- |
| 静态 `<link>`（本项目推荐） | 首屏 HTML 的 `<head>` 里，与 HTML 同一响应 | **无** | 无 |
| `leptos_meta::Style`（内联 `<style>`） | SSR 时注入 `<head>` | 无 | 无 |
| `leptos_meta::HashedStylesheet` | SSR 时渲染 `<link>`，读 `cargo-leptos` 的 hash 清单 | 无 | 无（文档明确「只能用在服务端 shell」） |
| 按组件运行时注入（Styled / leptos-scoped-style） | 组件挂载后 | **有**：首次绘制无样式 | **有** |
| Tailwind/CSS Modules 静态产物 | 同第一条 | 无 | 无 |
| CSS-in-JS（运行时算 `style`） | 渲染后 | 有 | 有 |

`leptos_meta::HashedStylesheet` 的文档原话：**"This should only be used in the application's server-side shell function, as `LeptosOptions` is not available in the browser."** [P] 这正是「编译期产物 + 服务端 shell」路径的官方支持形态，也是本文推荐方案的最后一段。

**渲染阻塞**：`<link rel="stylesheet">` 天然阻塞首次绘制，这正是我们要的——不需要 `blocking="render"`（该属性为 `blocking-render` feature，Baseline **false**，Chrome 105+/Safari 18.2+）[P]。用 `<style>` 内联首屏关键样式时也不需要它。**别为了「更现代」引入一个非 Baseline 的属性。**

### 1.4 工具类方案（Tailwind / UnoCSS）的实测代价

**CSS 体积（公平对比：同 2 组件、同令牌）** [P]：

| 方案 | raw | gzip | brotli |
| --- | ---: | ---: | ---: |
| CSS Modules（build.rs 产物） | 2,543 | **891** | **733** |
| Tailwind CSS 4.3.5 | 9,791 | 2,823 | 2,460 |
| UnoCSS 66.13（`presetWind4`，含 preflight） | 19,821 | 3,877 | 3,343 |

Tailwind 的固定开销可分解（实测）[P]：`@theme` 层 1,030 B + **23 个 `@property` 声明块共 1,870 B** + 3 处 `@supports` 包裹。这部分与应用规模无关，所以小应用时占比极高。

**但 CSS 体积不是主要代价——HTML 是** [P]：

| 写法 | raw | gzip | 说明 |
| --- | ---: | ---: | --- |
| 100 行表格，工具类 | 63,000 | 624 | 每格都带 `h-11 px-3 border-b border-line align-middle …` |
| 100 行表格，语义类 | 24,700 | 283 | `class="mono num"` |
| 比值 | **2.55×** | **2.20×** | |
| 整页 HTML（113 个 `class` 属性） | 10,611 | 2,330 | `class` 属性占 **7,231 B = 68%** |
| 同上，去掉 `class` 属性 | 3,080 | 1,085 | |

**这是决定性的一条**：CSS 缓存一次，HTML 每页重付。33 个服务端渲染视图里，表格密集页会持续放大这个差距。

**扫描器咬合**（实测 12 组探针）[P]：

| Rust 源码形态 | 工具类被提取？ |
| --- | --- |
| `view! { <span class="bg-red-500 hover:bg-green-500"> }` | ✅ |
| `view! { <span class:bg-red-500=move \|\| c> }` | ✅ |
| `let a = "bg-green-500 class:bg-red-500";` | ✅ |
| `let a = "x class:bg-red-500";` | ✅ |
| **`let a = "class:bg-red-500";`** | **❌** |
| `let a = "class:bg-red-500 y";` | ❌ |

`cargo-leptos` 为此内建了一个 transform（默认生成的 `tailwind.config.js`）[P]：

```js
content: { relative: true, files: ["*.html", "./src/**/*.rs"],
  transform: { rs: (content) => content.replace(/(?:^|\s)class:/g, ' ') } }
```

注意这行 transform 是 **Tailwind v3 形态**；v4 已不需要 JS 配置，`cargo-leptos` 检测到 v4 时只打印一句提示 `JavaScript config files are no longer required in Tailwind CSS v4` 并把 `config_file` 设为 `None` [P]。于是 v4 下这个补丁**不再自动生效**，而扫描器的边界依旧存在。要么自己写 `@custom-variant` + 保证 `class:` 永不出现在字符串首位，要么放弃工具类。

**UnoCSS 额外问题**：`presetWind4` 会输出 24 个 `--un-*` 自定义属性 + 约 60 个 `@property` 声明来支撑透明度拼装，实测在关闭 preflight 的情况下 raw 反而**涨到 32,252 B**（`@property` 块本身）[P]。

### 1.5 各方案的 SSR 适配总表

| 方案 | SSR 产物 | FOUC | JS 运行时 | 与 Leptos 集成 | 构建复杂度 | 判定 |
| --- | --- | --- | --- | --- | --- | --- |
| 纯 CSS + BEM | 静态文件 | 无 | 0 | 无（纯字符串） | 最低 | 可用但无隔离 |
| **CSS Modules（Rust）** | 静态文件 + const | 无 | 0 | `build.rs` | 低（一个 build dep） | **首选** |
| CSS Modules（stylance） | 静态文件 + const | 无 | 0 | proc macro + CLI | 中（多一个 CLI） | 备选 |
| Tailwind CSS | 静态文件 | 无 | 0 | 内置 + 需绕语法 | 中（Node 或下载二进制） | 备选（HTML 代价） |
| UnoCSS | 静态文件 | 无 | 0 | 需 `@source` | 中 | 不推荐 |
| Lightning CSS（单独用） | 静态文件 | 无 | 0 | 已是 cargo-leptos 内部环节 | 最低 | **作为压缩/降级层** |
| Stylers | 编译期抽取 | 无 | 0 | 宏 | 低 | 不推荐（停更） |
| Styled | 运行时注入 | **有** | 有 | 宏 | 低 | **排除** |
| leptos-scoped-style | 每组件 `<style>` | 无 | **有**（引用计数） | 组件包裹 | 低 | 不推荐 |
| Sass/Less | 需编译步骤 | 无 | 0 | `cargo-leptos` 内置 dart-sass | 中（下载二进制） | 可选，但见 §8.3 |
| CSS Houdini（Paint/ Layout API） | — | — | **必须** | — | 高 | **排除**（除 `@property`） |

**关于 Houdini 的一条精确判断**：Houdini 里**只有 `@property`（Properties & Values API）是纯 CSS、可在无 JS 下使用**；`paint()`/`layout()` 需要 worklet，即必需 JS 运行时，直接违反硬约束。所以本文对 Houdini 的采纳范围就是 `@property` 一项（§3.4）。

---

## 二、Rust 生态的样式工具

### 2.1 Lightning CSS

**事实** [P]：

| 项 | 值 |
| --- | --- |
| 实现语言 | Rust，基于 `cssparser` + Servo `selectors`（Firefox 同款解析器） |
| crate 版本 | `1.0.0-alpha.72`（2026-07-20） |
| 下载 | 累计 **5,484,132**，近 90 天 **1,698,780** |
| 默认 feature | `bundler`、`nodejs`、`sourcemap`；另有 `browserslist`、`visitor`、`into_owned`、`substitute_variables` |
| 与 PostCSS 的关系 | **能替代**。PostCSS 的能力（前缀、语法降级、压缩、CSS Modules、`@import` 打包）它在同一 AST pass 内做完 |
| `cargo-leptos` 是否已用 | **是**，`src/compile/style.rs` 直接调用 |

**压缩率**（官方 benchmark，Bootstrap 4 ≈ 10,000 行）[P]：CSSNano 155.89 KB · ESBuild 156.57 KB · **Lightning CSS 139.74 KB**；耗时 CSSNano 544.81 ms · ESBuild 17.2 ms · **Lightning CSS 4.16 ms**。官方称单线程每秒可压缩 270 万行。

**本文自己的测量**（同一份 Loimi 保真度 CSS）[P]：

| 输入 | raw | Lightning CSS 后 | gzip | brotli |
| --- | ---: | ---: | ---: | ---: |
| 40 组件 `.module.css` 拼接 | 58,647 | **56,786** | **3,128** | **2,437** |
| 参考实现（2 组件 + base + 令牌） | 2,543 | 2,524 | **891** | **733** |

注意 raw 只降 ~3%——因为源文件本身已经很紧凑（短值、无冗余前缀）。**Lightning CSS 在一个已经手写紧凑的项目里的价值不在压缩率，在于三件事**：① `targets`/`browserslist` 驱动的语法降级（`light-dark()`、`oklch()`、Nesting、logical properties 按目标浏览器自动降级）；② 自动加/删前缀；③ **CSS Modules 的类名映射**（这是唯一提供该能力的 Rust 工具）。

**能不能替代 PostCSS？** 能，且在这个栈里 PostCSS **本来就不存在**——`cargo-leptos` 的管线是 Sass → Lightning CSS，没有 Node 环节。引入 Tailwind 才会引入 Node（或者下载 tailwindcss 的独立二进制）。

### 2.2 Stylance

**事实** [P]：`stylance` 0.8.4（2026-06-15），累计 **163,048** / 近 90 天 **49,191** 下载。两个部件：

1. **proc macro**：`import_style!` / `import_crate_style!`，**在编译期解析 CSS 文件**，把类名做成 `pub const`；用不存在的类名 → 编译错误，未使用的类名 → warning（可用 `#[allow(dead_code)]` 关掉）。
2. **CLI**：`stylance-cli`，扫描 `**/*.module.css` / `*.module.scss`，输出带哈希的 CSS bundle。

依赖面极小（`stylance-core`：`winnow`、`toml`、`serde`、`siphasher`）——**它自己实现了 CSS 解析，不用 Lightning CSS** [P]。

**与 Lightning CSS 路线的取舍**：

| 维度 | Stylance | Lightning CSS（build.rs） |
| --- | --- | --- |
| 类名映射 | proc macro，编译期，类型安全 | `build.rs` 生成 `pub const`，同样类型安全 |
| CSS 降级/前缀 | **无** | 有（`targets`） |
| `composes` | 支持（`:global()` 也能用） | **与 `@layer` 冲突** [P] |
| `@layer` 支持 | 支持（纯文本透传） | 支持 |
| 未使用类名检查 | **有**（编译错误/警告） | 需自己加断言 |
| 工具数 | **2**（crate + CLI） | **1**（crate，在 build.rs） |
| Rust-analyzer | 已知问题：**completion 不更新**（`import_crate_style!` 缓存不失效）[P] | 无此问题（普通 `include!`） |
| 产物一致性 | 宏与 CLI 必须版本匹配 | 同一进程，天然一致 |
| 类名哈希基准 | 相对路径 → `sip13` | 相对路径 → 内部算法 |

**结论**：Stylance 是**合格的备选**，优势是「未使用类名即编译错误」这条纪律，劣势是多一个 CLI、无 CSS 降级、RA completion 有问题。它的 `[name]-[hash]` 默认 pattern 里的 `[name]` 是**类名**（`.header` → `header-f45126d`），所以**不存在** §1.2 那个坍缩坑——这点它比 Lightning CSS 的默认 pattern 安全。

### 2.3 其他 Rust 方案的真实状态

| crate | 版本 / 日期 | 下载（累计 / 90 天） | 判定 |
| --- | --- | --- | --- |
| `stylers` | 1.0.0-alpha / **2023-09-26** | 26,984 / 1,144 | ❌ 停更 |
| `leptos-scoped-style` | 0.1.1 / 2026-05-15 | 153 / 98 | ❌ 太新、运行时注入 |
| `rustyle-css` | 0.3.0 / 2025-12-04 | 54 / 6 | ❌ 单次发布 |
| `tailwind-rs` | 0.2.0 / **2022-09-30** | 9,146 | ❌ 停更 |
| `twust` | 1.1.0 / 2025-01-19 | 10,900 | ❌ 类名→内联样式，违反零运行时 |
| `tailwind-typed` / `cargo-tw` / `tailwind-embed` | 0.2.x / 2026-11~12 | 13–94 | ❌ 未验证的新包 |
| `stylance` | 0.8.4 / 2026-06-15 | 163,048 / 49,191 | ✅ 备选 |
| `lightningcss` | 1.0.0-alpha.72 | 5,484,132 / 1,698,780 | ✅ 首选 |

**没有成熟的 Rust 原生 CSS-in-Rust 方案。** 存在的两个流派都不适合：①「Rust 类型描述的样式 DSL」（`tailwind-rs`、`twust`、MoonZoon 的 `.s(Width::exact(45))`）——把 CSS 词汇表重新编码成 Rust API，等于自建一个弱化的 CSS，且覆盖永远滞后；②「编译期抽取」——实质就是 CSS Modules，那不如直接用成熟的 CSS 解析器。

### 2.4 构建工具依赖：这是真正需要单列的

`cargo-leptos` **从 GitHub Releases 下载外部二进制**（不是 npm）[P]：`tailwindcss` 默认 `v4.2.1`、`sass` `1.86.0`、`wasm-opt` `version_123`、`wasm-bindgen` `0.2.104`；可经 `LEPTOS_TAILWIND_VERSION` / `LEPTOS_SASS_VERSION` 覆盖；支持 `--features no_downloads` 让用户自行管理 [P]。

这意味着：**默认模板会为了 Sass 下载 dart-sass 二进制**。本文推荐方案（纯 CSS + Lightning CSS crate）**既不需要 Tailwind 二进制也不需要 dart-sass**，把构建期外部依赖降到只有 `wasm-opt` 与 `wasm-bindgen-cli`（后者由 `cargo-leptos` 按 lockfile 版本自动匹配）。这一条直接改善 ADR-002 要求的「构建工具依赖关系必须可枚举」。

---

## 三、设计令牌的实现

### 3.1 令牌分层

沿用 `webui-design-spec` 惯例的三层，但**用 CSS 层来说话**：

```
tokens（语义令牌，可换肤）  →  base（元素默认值）  →  layout（骨架）
  →  components（组件样式）  →  utilities（少量布局工具）  →  overrides（使用者覆盖）
```

**层序必须显式声明一次，且只有一次** [P]：

```css
@layer tokens, base, layout, components, utilities, overrides;
```

**为什么必须显式**：实测显示，若没有前置的 `@layer a, b;` 语句，**哪一个层先被「遇到」就赢**，与命名无关 [P]：

```
输入 A：@layer components{.x{color:red}} @layer base{.x{color:blue}}
输出  ：@layer components{.x{color:#00f}}  ← components 胜出（错误）
输入 B：@layer tokens, base, components, utilities;  后接同样两条
输出  ：@layer tokens;@layer base{.x{color:#00f}}@layer components{.x{color:red}}  ← base 胜出（正确）
```

在 `build.rs` 拼接多文件时这是**真实的危机**：优先级会随文件名字母序变化，且没有任何报错。本文参考实现把它固化为第一条断言：

```rust
#[test]
fn layer_order_is_declared_explicitly_at_the_top() {
    let first = BUNDLE_CSS.lines().next().unwrap_or_default();
    assert!(first.starts_with("@layer tokens, base, layout, components, utilities, overrides;"));
}
```

### 3.2 Rust 常量 → CSS 变量的生成（推荐方向反过来）

两种方向都要考虑：

| 方向 | 做法 | 风险 |
| --- | --- | --- |
| **CSS 变量 → Rust 常量**（推荐） | 令牌写在 `tokens.css`/`tokens.toml`，`build.rs` 读出并生成 `pub const CHROME: &str = "#0A0B0D";` 之类 | 单一来源在 CSS 侧，与设计稿/规范同步 |
| Rust 常量 → CSS | `const` 定义在 `.rs`，`build.rs` 生成 `tokens.css` | 编译期类型安全，但 CSS 侧不可读、无法被设计师直接改 |

**推荐「CSS 变量 → Rust 常量」，但对需要参与计算的令牌用 Rust 类型。**

具体的三层落地：

1. **值层**（`tokens.css`）：`--chrome: #0A0B0D;` 等原始值，以及派生的 `--accent-hover: color-mix(in oklab, var(--accent-solid) 88%, white)`。`color-mix()` 是 Baseline high（2023-05）[P]，且 Lightning CSS 在两端色值都已知时会**静态求值**（官方文档：「Lightning CSS will evaluate this function statically when all components are known (i.e. not variables)」）——但一旦含 `var()` 就留在运行时，这正是我们要的（换肤即时生效，无需重编译）。
2. **语义层**：`--surface-card: var(--card)` 之类别名。**别名不要省**：换肤时改一层就够。
3. **Rust 层**：只把**需要类型安全的地方**做成 Rust 类型——状态色、变体、尺寸档位。例如：

```rust
#[derive(Clone, Copy, PartialEq)]
pub enum Status { Ok, Warn, Fail, Handoff, Info }

impl Status {
    /// 数据属性值，与 CSS `[data-status="…"]` 一一对应
    pub fn as_data_attr(self) -> &'static str {
        match self { Ok=>"ok", Warn=>"warn", Fail=>"fail", Handoff=>"handoff", Info=>"info" }
    }
}
```

**关键设计判断**：令牌的**类型安全不在「值是合法颜色」**（那由 `@property` 的 `syntax: "<color>"` 在浏览器侧保证），**而在「枚举覆盖完整」**。Rust 的 `match` 穷尽性检查能保证「新增一个状态就必须处理它」，这是 CSS 变量给不了的。

### 3.3 主题切换机制（三条路径，选一条）

| 路径 | JS | FOUC | 用户可覆盖系统偏好 | 适用 |
| --- | --- | --- | --- | --- |
| `@media (prefers-color-scheme)` + `color-scheme: light dark` | **0** | 无 | 否（只跟随系统） | 最小实现 |
| **SSR 注入 `<html data-theme>`（推荐）** | **0** | **无** | 是（cookie 存偏好，服务端读） | 本项目 |
| 客户端脚本读 `localStorage` 再设属性 | 有 | **有**（脚本在首绘后） | 是 | 排除 |

**推荐路径的完整机制**：

```css
:root { color-scheme: dark light; --card: light-dark(#FFFFFF, #1D2024); … }
/*          注意参数顺序：light-dark(<浅色>, <深色>)，浅色在前 */
html[data-theme="dark"]  { color-scheme: dark;  }
html[data-theme="light"] { color-scheme: light; }
```

服务端在渲染 shell 时读 cookie，把 `data-theme` 直接写进 `<html>` 标签。**零 JS、零 FOUC、可覆盖系统偏好**——这是 `light-dark()` + SSR 属性组合带来的结构性简化，也是本文最推荐采纳的现代 CSS 特性之一。

`color-scheme` 本身还免费提供两件事：**原生表单控件与滚动条跟随主题**（Baseline high 2022-02 [P]），省掉大量 `<select>`/滚动条的定制 CSS，这在数据密集后台是实打实的减量。

### 3.4 `light-dark()` 的真实收益与代价（实测）

**它不是省字节的** [P]：

| 写法 | raw（minified） | gzip |
| --- | ---: | ---: |
| A：两份令牌块（`@media` + `[data-theme]` 各写一遍） | 668 | 350 |
| B：`light-dark()` 单声明 | **668** | **336** |
| B'：同上，但 `targets` 到 Chrome 111/Safari 16（触发降级） | 1,420 | 413 |

**第一个参数是浅色，不是深色** [P]。实测：`color-scheme: light` 下 `light-dark(#111111, #eeeeee)` 渲染为 `rgb(17,17,17)`。这与 `color-scheme: dark light` 的书写顺序**无关**——`color-scheme` 只声明「支持哪些」，不决定参数顺序。写反的后果是**整个主题镜像反**：深色读者看到浅色界面，且**浏览器不报错**。本文初稿在附录 B 里写反了全部 11 个令牌，是靠这条实测抓出来的，所以它必须进规范。

**收益在别处**：① **不可能漏写一个主题变体**——双份写法里加一个令牌只改一边是常态化 bug，`light-dark()` 把它变成语法上不可能；② 换肤不需要 `@supports` 或媒体查询嵌套；③ 配合 `color-scheme` 自动获得原生控件主题。

**代价**：① 降到不支持它的浏览器（Chrome <123 / Safari <17.5 / Firefox <120）时体积 **2.1×**；② 降级形态是 `var(--lightningcss-light, X) var(--lightningcss-dark, Y)` 的双 token 拼接，与 `@property` 注册存在交互（见下）。

**判定**：Baseline high（2024-05-13）[P]，本项目的目标浏览器（现代管理后台）可直接采用，且**必须**采用——因为它消灭了「半更新的主题」这一整类缺陷。

### 3.5 `@property`：用在哪、不用在哪

`@property`（Registered Custom Properties）是 Baseline **low**（2024-07-09），Chrome 85 / Safari 16.4 / Firefox 128 [P]。它能给自定义属性加 **类型检查**、**`initial-value`**、**`inherits`** 控制，以及**可动画性**（这才是它不可替代的地方：未注册的自定义属性无法平滑过渡）。

**用途一：主题过渡动画（真正的收益）**

```css
@property --card { syntax: "<color>"; inherits: true; initial-value: #1D2024; }
.card { background: var(--card); transition: --card 200ms; }
```

深/浅切换时表面色平滑过渡，**零 JS**。这是「切换主题不闪」的唯一纯 CSS 手段。

**用途二：类型约束（有限收益）**

`syntax: "<length>"` 之类能让浏览器在非法值时回落 `initial-value`。但**这就是它的危险面**：

**实测的坑** [P]：注册后，若某个主题漏定义该属性，浏览器**静默回落 `initial-value`**，而不是像未注册时那样「无效 → 继承/透明」。

```
#unreg  { background: var(--unreg) }   /* 未注册且未定义 → 渲染为 transparent/#FFF */
#regbox { background: var(--reg) }     /* 已注册 @property --reg: <color> initial #111 → 渲染 #111111 */

Firefox Nightly 实测像素：unreg = (255,255,255)，regbox = (17,17,17)
```

后果：**注册令牌会把「漏写声明」从可见缺陷变成不可见缺陷**。所以：

- **只对需要动画的令牌注册**（通常 4–8 个表面色 + 强调色），不要无差别注册全部令牌。
- 注册了就**必须**在 `tokens.css` 里显式声明，并且**把 `initial-value` 设成一个不可能被误认为正常值的值**（如 `magenta`）以便在视觉审查中暴露漏配。

**`@property` 与 `light-dark()` 降级的交互** [P]：降级后 `--a` 的值是 `var(--lightningcss-light,#111)var(--lightningcss-dark,#eee)` 两个 token 拼接。若 `--a` 被 `syntax:"<color>"` 注册，替代后必须整体解析为 `<color>`。实测（Firefox Nightly，两个主题各渲染一次并用截图像素取色）：**浅色 `rgb(17,17,17)`、深色 `rgb(238,238,238)`，两种写法（注册 vs 原生 `light-dark()`）结果一致** [P]。所以该组合**可用**，但它依赖「空值 token 在替代时消失」这一细节，比其他 CSS 更脆——**如果目标浏览器包含需要降级的老版本，不要同时对同一属性使用 `@property` + `light-dark()`**。

---

## 四、自建组件库的样式架构

### 4.1 参考实现（已跑通，7 个测试全绿）

目录：

```
crates/loimi-style/
├── Cargo.toml            # [build-dependencies] lightningcss
├── build.rs              # 唯一的构建步骤：.module.css → bundle.css + classes.rs
├── styles/
│   ├── base.module.css
│   ├── button.module.css
│   └── datatable.module.css
└── src/lib.rs
```

`build.rs` 的核心（**每一行都有测试对应的失败模式**）：

```rust
const LAYERS: &str = "@layer tokens, base, layout, components, utilities, overrides;\n";
// pattern 必须含 [local]，否则同文件内所有类名坍缩（V3）
const PATTERN: &str = "loimi-[name]-[local]-[hash]";

fn main() {
    println!("cargo:rerun-if-changed=styles");
    let mut bundle = String::from(LAYERS);        // 层序只能声明一次（V6）
    let mut rust = String::from("// @generated\n");
    for path in sorted_css_modules("styles") {    // 排序保证产物可复现
        let mut sheet = StyleSheet::parse(&src, ParserOptions {
            filename: path.display().to_string(),
            css_modules: Some(Config {
                pattern: Pattern::parse(PATTERN).unwrap(),
                ..Default::default()
            }),
            ..Default::default()
        })?;
        // 同一次 to_css 同时给出 code 与 exports（V4：不能跨工具混用）
        let printed = sheet.to_css(PrinterOptions { minify: true, ..Default::default() })?;
        bundle.push_str(&printed.code);
        for (original, export) in printed.exports.unwrap() { /* → pub const */ }
    }
    fs::write(out.join("bundle.css"), bundle)?;
    fs::write(out.join("classes.rs"), rust)?;
}
```

`lib.rs`：

```rust
include!(concat!(env!("OUT_DIR"), "/classes.rs"));
pub const BUNDLE_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/bundle.css"));
```

**产物** [P]：

```
raw 2,543 B   gzip 891 B   brotli 733 B
@layer tokens, base, layout, components, utilities, overrides;
@layer base{…}@layer components{.loimi-button-module-root-I6CRQq{display:inline-flex;…}…}
```

**测试即架构约束**（这是本文认为最重要的可维护性机制）：

| 测试 | 它防的是什么 |
| --- | --- |
| `classes_within_a_file_are_distinct` | §1.2 坑 1：pattern 用 `[name]` 导致类名坍缩 |
| `class_names_and_css_never_drift` | §1.2 坑 2：类名与 CSS 由不同工具产出 |
| `layer_order_is_declared_explicitly_at_the_top` | §3.1：层序随文件序漂移 |
| `light_dark_arguments_are_light_first` | §3.4：`light-dark(<浅>,<深>)` 写反 → 主题镜像且不报错 |
| `every_class_is_a_single_css_token` | 有人往 `&'static str` 里塞空格拼接多个类 |
| `variant_and_size_cost_zero_extra_classes` | 变体退回类名拼接 |
| `cascade_layers_are_emitted` | `@layer` 被压缩器吃掉 |
| `bundle_size_report` | 体积预算回归 |

### 4.2 变体与尺寸：`data-*` 属性，不是类名拼接

**问题**：`variant="primary" size="sm"` 怎么表达？

**方案对比**：

| 方案 | class 数量 | 运行时成本 | `@layer` 相容 | 判定 |
| --- | --- | --- | --- | --- |
| 类名拼接 `"btn btn--primary btn--sm"` | 3 | 字符串拼接 / `format!` | ✅ | 可用但每次渲染分配 |
| CSS Modules `composes` | 1 + 继承 | 0 | ❌ **实测不相容** [P] | 排除 |
| **单个模块类 + `data-*` 属性** | **1** | **0** | ✅ | **推荐** |

推荐写法：

```css
/* button.module.css */
@layer components {
  .root { display: inline-flex; height: 32px; padding-inline: var(--s3); border-radius: var(--r6); }
  .root[data-variant="primary"] { background: var(--accent-solid); color: var(--on-accent); }
  .root[data-variant="danger"]  { color: var(--danger); border-color: var(--danger); }
  .root[data-size="sm"]         { height: 26px; padding-inline: var(--s2); font-size: var(--fs-meta); }
}
```

```rust
// 三个 &'static str，零分配
pub fn button_attrs(variant: Variant, size: Size) -> (&'static str, &'static str, &'static str) {
    (button_module::root, variant.as_data_attr(), size.as_data_attr())
}
```

```rust
view! { <button class=button_module::root
                data-variant=move || variant.get().as_data_attr()
                data-size=move || size.get().as_data_attr()> {children()} </button> }
```

**收益**：① `class` 永远是**一个 token**，可被静态断言；② 变体的新增只改 CSS + 一个 `enum` 分支（Rust 的 `match` 穷尽性检查会强制处理新变体）；③ 属性选择器 `[data-variant="primary"]` 的优先级是 (0,2,0)，高于 `.root` 的 (0,1,0)，天然形成「变体覆盖基础」的层叠，不需要 `!important`；④ `data-*` 天然是**可审计的公开接口**——它就是组件库的 API 表面。

### 4.3 使用者的样式覆盖：`@layer` 是答案，不是 `!important`

四级覆盖，全部零 JS：

1. **令牌级（最推荐）**：`<div style="--card: #222">` 或 `<div class="dense">`。因为令牌是自定义属性，**作用域就是 DOM 子树**，自动继承、自动隔离。
2. **`@layer overrides` 级**：使用者把自己的规则写进最后一个层，**不需要提高选择器优先级**就赢。
3. **`data-*` 级**：组件公开的属性即公开的定制点（如 `[data-density="compact"]`）。
4. **不使用 `!important`**。`@layer` 之后，`!important` 只会把使用者推进「层序倒置」的陷阱（在 `@layer` 中，`!important` 的层序是**反的**）。

**这一条是 `@layer` 被低估的价值**：它把「定制组件」从「优先级军备竞赛」变成「声明的层序」，而后者可以写进 lint 规则。

### 4.4 零运行时与 SSR/水合一致性

**为什么这套方案天然无闪烁**：客户端与服务器**引用同一个 `&'static str` 常量**，CSS 是**同一个静态文件**。水合时不存在「客户端算出不同 class」或「样式后到」这两种可能。这不是「调优到不闪」，是**结构上没有闪烁的位置**。

对比反例（`leptos-scoped-style` 的引用计数 `<style>`）：水合时客户端要重建标签集合、去重、并在卸载时移除。任何一步与 SSR 输出顺序不一致，就会出现「样式短暂消失」或「重复标签」。

**零运行的边界要说清**：以下三件事**必然**需要 JS，不应假装能做：

| 需求 | 纯 CSS 能否 | 备注 |
| --- | --- | --- |
| 虚拟滚动的行定位 | ❌ | 需要计算可见区间；样式只负责「不给布局抖动」 |
| 端口/时间/字节数的本地化格式 | ❌ | `Intl` 或 Rust 侧预格式化（推荐后者，见 `webui-design-standards.md`） |
| 焦点管理（命令面板、对话框） | ❌ | 需要 `FocusTrap`；样式只负责 `:focus-visible` 环 |

样式层的目标是**不让 JS 参与任何视觉决策**，不是「消灭 JS」。

---

## 五、现代 CSS 能力评估（2025-2026）

### 5.1 Baseline 状态总表

数据源：`web-platform-dx/web-features` 的 `data.json`（本地取用，2026-12-06）+ `mdn/browser-compat-data` [P]。

| 特性 | Baseline | 起始日期 | Chrome | Safari | Firefox | 本项目判定 |
| --- | --- | --- | --- | --- | --- | --- |
| `@layer` | **high** | 2022-03-14 | 99 | 15.4 | 97 | ✅ **必用** |
| `prefers-color-scheme` | **high** | 2020-01-15 | 76 | 12.1 | 67 | ✅ 必用 |
| `color-scheme` | **high** | 2022-02-03 | 98 | 13 | 96 | ✅ 必用 |
| `<dialog>` | **high** | 2022-03-14 | 37 | 15.4 | 98 | ✅ 可用（但见 §5.3） |
| Container Queries（尺寸） | **high** | 2023-02-14 | 105 | 16 | 110 | ✅ **必用** |
| `:has()` | **high** | 2023-12-19 | 105 | 15.4 | 121 | ✅ **必用** |
| Nesting | **high** | 2023-12-11 | 120 | 17.2 | 117 | ✅ 可用（作者侧便利） |
| `color-mix()` | **high** | 2023-05-09 | 111 | 16.2 | 113 | ✅ **必用**（派生态色） |
| `oklab()` / `oklch()` | **high** | 2023-05-09 | 111 | 15.4 | 113 | ✅ 可用（更准的色差） |
| Subgrid | **high** | 2023-09-15 | 117 | 16 | 71 | ⚪ 备用 |
| `light-dark()` | **high** | 2024-05-13 | 123 | 17.5 | 120 | ✅ **必用**（浅色） |
| `text-wrap: balance` | **high** | 2024-05-13 | 114 | 17.5 | 121 | ✅ 可用（标题折行） |
| `font-variant-numeric` | **high** | 2020-01-15 | 52 | 9.1 | 34 | ✅ **必用**（表格数字对齐） |
| Declarative Shadow DOM | **high** | 2024-02-20 | 111 | 16.4 | 123 | ❌ 不用（§1.2） |
| `@property` | low | 2024-07-09 | 85 | 16.4 | 128 | ✅ 选择性用（§3.5） |
| `@starting-style` | low | 2024-08-06 | 117 | 17.5 | 129 | ⚪ 弹出层入场 |
| `scrollbar-gutter` | low | 2024-12-11 | 94 | 18.2 | 97 | ✅ 可用（见 §6.2） |
| Popover | low | 2025-01-27 | 116 | 17 | 125 | ✅ 可用（无 JS 的浮层） |
| View Transitions | low | 2025-10-14 | 111 | 18 | 144 | ⚪ islands 导航可选 |
| `content-visibility` | low | 2025-09-15 | 108 | 26 | 130 | ⚪ 长页面跳过渲染 |
| `@scope` | low | 2026-03-24 | 143 | 26.4 | 146 | ⚪ 已知边界时可用 |
| Container **style** queries | low | 2026-05-19 | 111 | 18 | 151 | ⚪ 备选 |
| `field-sizing` | low | 2026-06-16 | 123 | 26.2 | 152 | ❌ 太新 |
| Anchor positioning | **false**\\* | — | 125/157 | 26 | 147 | ✅ **可用**（见 §5.2） |
| Scroll-driven animations | low | 2026-10-27 | 115 | 26 | 159 | ❌ 不需要 |
| `if()` | **false** | — | 137 | — | — | ❌ 单浏览器 |
| `interpolate-size` | **false** | — | 129 | — | — | ❌ 单浏览器 |
| Customizable `<select>` | **false** | — | 135 | 27 | — | ❌ 不用 |

\\* Anchor positioning 的 feature 标记是 `false`，但见 §5.2：325 个 compat key 中只有 2 个未达 Baseline。

### 5.2 一个重要的读数陷阱：feature 级 `false` ≠ 实际不可用

Anchor positioning 在 web-features 里 `baseline: false`，追踪 325 个 compat key。逐一检查后发现**未达 Baseline 的只有 2 个** [P]：

```
BLOCKING css.properties.position-visibility.anchor-valid    chrome 157 / safari 27
BLOCKING css.properties.position-visibility.anchor-visible  chrome 157 / safari 27
```

其余 `anchor-name`(Chrome 125/Safari 26/Firefox 147)、`position-anchor`(151/27/151)、`@position-try`、`position-area`、`anchor()`/`anchor-size()` 全部已达到「三家都实现」。所以：

- **可用**：下拉菜单、tooltip、popover 的定位——**用 CSS 锚点替代 JS 定位**，这在数据密集后台（表格行内浮动菜单、列头筛选器）是实打实的 JS 减量。
- **不可用**：`position-visibility` 的 `anchor-valid`/`anchor-visible`（「锚点滚出视口时自动隐藏浮层」）——这两个正是 Safari 26 之后才有的，缺了它就需要一小段 JS 或接受浮层留在原地。

**结论**：anchor positioning **采纳核心部分，把 `position-visibility` 当作渐进增强**。这是全文里「用 Baseline 元数据做决策而非做否决」的范例：feature 级的 `false` 会把一个 95% 可用的东西整体否掉。

### 5.3 明确不采纳的，以及理由

| 特性 | 不采纳理由 |
| --- | --- |
| CSS Houdini `paint()` / `layout()` | 需要 worklet = JS 运行时，违反硬约束 |
| `if()` | Chrome only（137+），无 Safari/Firefox |
| `interpolate-size` | Chrome only |
| Customizable `<select>` | Chrome 135 + Safari 27，且会替换原生控件语义（可访问性风险） |
| `<dialog>` 做主导航级弹层 | 可用，但 `showModal()` 需要 JS；`popover` 的 `popovertarget` 属性才是纯 HTML 的路径 |
| View Transitions | 只在 islands 导航（`islands_router`）有意义，且需确认与 hydration 的交互 |
| Scroll-driven animations | 不需要；实时流量视图的动画应尊重 `prefers-reduced-motion`（WCAG 2.2.2 已要求可暂停） |
| `@scope` | 与 CSS Modules 的职责重叠；CSS Modules 解决「作者命名」，`@scope` 解决「选择器作用域」，本项目的选择器本来就只由组件自己写 |

### 5.4 Container Queries：本项目最有价值的「新范式」

**为什么它比媒体查询正确**：Loimi 的组件在三种容器里出现——整宽主区（≈1200px）、卡片内（≈600px）、侧栏弹层（≈360px）。媒体查询只能看**视口**，于是「同一个 `Kpi` 组件在窄视口的主区里应该竖排、在宽视口的窄卡片里应该横排」这件事**用媒体查询表达不了**。

```css
/* datatable.module.css */
@layer layout {
  .cards { display: grid; gap: var(--s8); container-type: inline-size; }
  @container (min-width: 1024px) { .cards { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
  @container (max-width: 640px)  { .cards { grid-template-columns: 1fr; } }
}
```

**实测可用性**：Baseline high（2023-02）[P]，三家都已实现 3 年以上。

**关键约束（容易踩）**：`container-type: inline-size` 会给容器建立**containment**，从而影响 `position: sticky` 与 `overflow` 的交互。表格容器**不要**加 `container-type`；只在「卡片网格」这类纯布局容器上加。

---

## 六、数据密集型 UI 的样式挑战

### 6.1 表格：七个必须写对的点

**① 表头吸顶 + 边框消失的坑**

`border-collapse: collapse` 与 `position: sticky` 的表头**不相容**——边框会随表头滚动被裁掉。正确写法（本文实测产物即此形态）[P]：

```css
.table { border-collapse: separate; border-spacing: 0; }
.head th { position: sticky; inset-block-start: 0; z-index: 2;
           background: var(--card);            /* 必须不透明，否则内容从底下透出 */
           border-block-end: 1px solid var(--line); }  /* 边框放在格子上，不在 thead 上 */
```

**② 首列固定**

```css
.col-sticky { position: sticky; inset-inline-start: 0; z-index: 1; background: var(--card); }
```

必须显式给 `background`，否则横向滚动时内容会从固定列下面穿过。`z-index` 必须**低于**表头（表头 2 / 固定列 1），否则两者相交区域会错。

**③ 行选中不要用 `border-left`**

`border-left` 会改变盒宽 → **整表横向跳 2px**。用 inset 阴影（实测采用）：

```css
.row[aria-selected="true"] td { background: var(--raised); box-shadow: inset 2px 0 0 var(--accent); }
```

**④ 斑马纹与虚拟滚动的冲突（重要）**

`tbody tr:nth-child(even)` 依赖 DOM 顺序。虚拟滚动下行的 DOM 顺序 ≠ 视觉顺序（只有可见行存在），斑马纹会**随滚动变化**，产生闪烁。

三种解法：

| 解法 | 做法 | 代价 |
| --- | --- | --- |
| `background-image` 条纹 | 容器上 `repeating-linear-gradient` 按 `--row` 铺 | 需密度变化时改 `--row`；**不依赖 DOM** ✅ |
| 行 `data-index` 奇偶 | `.row[data-even="true"]` | 每行多一个属性；随滚动稳定 ✅ |
| 不用斑马纹 | 只用行分隔线 + hover | 视觉密度更高，与「密集排版」取向一致 |

**推荐第三种**：`visual-spec.md` 的令牌表里 `line` 已用于行间分隔，斑马纹与分隔线同时在密集表格里是**双通道冗余**，反而降低可读性。若产品坚持要斑马纹，用第二种。

**⑤ 行高密度：令牌驱动，零 JS**

```css
@layer tokens { :root { --row: 44px; --row-dense: 36px; --row-double: 52px; } }
.row td { block-size: var(--row); }
.dense  .row td { block-size: var(--row-dense); }
```

用户在「舒适/紧凑」之间切换时，只改容器上的一个 `data-density` 或 class，**不重算任何样式**。这也满足 `webui-design-standards.md` 记录的 Cloudscape 惯例（comfortable 默认、compact 用户主动选择）。

**⑥ 数字对齐（数据密集的关键细节）**

```css
.num { text-align: end; font-variant-numeric: tabular-nums;
       font-family: "JetBrains Mono", ui-monospace, monospace; }
```

`tabular-nums`（Baseline high 2020-01 [P]）让 `1` 和 `8` 等宽，**否则按右对齐的数字在小数点处仍会错位**。这是「密集表格看起来专业 vs 业余」的分水岭之一，且一行 CSS 搞定。

**⑦ 斑马纹/悬停/选中的层叠顺序**

三者会同时命中同一单元格。用层序而非优先级：

```css
@layer components {
  .row td { background: var(--card); }                       /* 底 */
  .row:hover td { background: var(--raised); }               /* 悬停 */
  .row[aria-selected="true"] td { background: var(--raised); box-shadow: inset 2px 0 0 var(--accent); }
}
```

因为 `[aria-selected="true"]` 的优先级 (0,2,0) > `:hover` (0,1,1)… 实际是 `:hover` 与 `[aria-selected]` 同层，需要**后写**选中规则才能赢；或者显式提高：`.row[aria-selected="true"]:hover td`。**这类「三态共存」的表格是样式层最容易出错的地方**，必须在组件库里固定下来，不能交给使用者。

### 6.2 虚拟滚动的抗抖动

四件事，全部纯 CSS：

| 措施 | 属性 | 作用 |
| --- | --- | --- |
| 容器稳定 | `scrollbar-gutter: stable` | 内容增高时**不出现/消失滚动条**导致的横向跳动（Baseline low 2024-12 [P]） |
| 项级隔离 | `contain: layout style paint` | 一行的重排不触发整表 reflow |
| 容器隔离 | `contain: strict`（已知高度时） | 滚动容器的布局与外部解耦 |
| 合成层 | `will-change: transform`（**仅对移动中的项**） | 避免每帧 relayout；滥用会吃显存 |

```css
.vlist { position: relative; overflow: auto; contain: strict; }
.vlist .spacer { position: relative; inline-size: 100%; }        /* 虚拟总高度的载体 */
.vlist .item { position: absolute; inset-inline: 0; height: var(--row);
               contain: layout style paint; will-change: transform; }
```

**样式层在这里的职责边界**：不参与「哪一行可见」的计算（那是 JS/Rust 的逻辑层），只保证「任何一行的出现/消失都不改变其他行的几何」。这个分工必须写进组件库文档，否则会有人试图用 `content-visibility` 去做虚拟滚动——那是错的（它跳过渲染但保留布局，无法承载万行）。

### 6.3 状态视觉编码

**WCAG 1.4.1 是强约束**：颜色不能是唯一手段。`visual-spec.md` 已经用「状态点 6px + 状态词 + 生效链 4 点」实现了多通道。样式层的任务是**让这个多通道结构在 CSS 里不可退化**：

```css
.status { display: inline-flex; align-items: center; gap: var(--s2); }
.status .dot { inline-size: 6px; block-size: 6px; border-radius: 50%; }
.status--success .dot { background: var(--success); }   /* 只给点上色 */
.status .word { color: var(--text-primary); }           /* 词用主文本色，不随状态变色 */
```

**关键判断：状态词不要用状态色。** 理由：① 状态色对正文 13px 需要 4.5:1，而 `visual-spec.md` 里 `danger` 对 `raised` 只有 **5.00:1**（余量仅 0.5）；一旦有人把状态词放进 `raised` 底色的 pill 里，余量立刻耗尽；② 色字 + 色点 = 同一通道用两次，**不增加冗余**。正确做法是「色点 = 色通道，状态词 = 文字通道，形状/位置 = 第三通道」。

**生效链（4 点）天然是形状 + 位置通道**，不依赖颜色即可区分 `●●●○` 与 `●○●●`——这是 Loimi 的强项，样式层只需保证 `i[data-state]` 的四态映射不塌缩。

### 6.4 密集排版的量化基线

`visual-spec.md` §4–§5 已给：字号 5 档（24/15/13/12/22）、行高（1.25/1.4/1.45/1.4/1.1）、间距阶（4/8/12/16/20/24/32/40）、行高 44（密 36 / 双行 52）、表头 32、导航 40/32、页宽 1440。

样式层的任务是把这些变成**不可绕过的约束**：

```css
@layer tokens {
  :root {
    --fs-h1: 24px; --lh-h1: 1.25;  --fs-h2: 15px;  --fs-body: 13px; --lh-body: 1.45;
    --fs-meta: 12px; --lh-meta: 1.4; --fs-num: 22px;
    --row: 44px; --row-dense: 36px; --row-double: 52px; --thead: 32px;
    --nav1: 40px; --nav2: 32px;
  }
}
```

**12px 是绝对下限，且必须用 lint 守住**——CSS 无法自己表达「不得小于 12px」。可审计的做法见 §7.2。

**中英双语的排版影响**（`webui-design-standards.md` 已记录 clreq 的结论）：

- 中文**不用 italic** 表达语义（合成斜体质量最差，clreq/`css-fonts-4` 明确合成是 fallback）；用 `font-synthesis-style: none` 禁掉合成。
- 中文正文用字重表达强调，不用斜体。
- 中英混排的行高：`Noto Sans SC` 的 CJK 字形比拉丁字形高，实测同一 `line-height: 1.45` 下二者基线稳定；**不要为中文单独调行高**，否则中英切换时整页跳动。
- `--fs-body: 13px` 对中文偏小（CJK 在 13px 下笔画密度高）。这是一个**FINDING**（见 §9），本文不建议改，但建议在浅色主题下验证 13px 中文的实际可读性。

### 6.5 深色主题下的对比度管理

`visual-spec.md` §0 的规则（相邻表面亮度差 ≥ 8，用 `0.2126R+0.7152G+0.0722B` 的非线性公式）**是有效的**，本文复算认为它对深色成立：

| 令牌 | 值 | 规范公式亮度 | 相邻差 | 复算 |
| --- | --- | ---: | ---: | --- |
| `chrome` | `#0A0B0D` | 10.93 | — | ✅ 与规范 10.9 一致 |
| `canvas` | `#141619` | 21.79 | **+10.9** | ✅ |
| `card` | `#1D2024` | 31.65 | **+9.9** | ✅ |
| `raised` | `#282C31` | 43.51 | **+11.8** | ✅ |

WCAG 复算也全部一致 [P]：`text-primary` 14.19 / 12.20、`text-secondary` 7.39 / 6.35、`text-tertiary` 5.26 / 4.52、`line-strong` 3.61 / 3.11、`accent` 6.82 / 5.86、`accent-model` 7.53。**`text-tertiary` 对 `raised` 的 4.52:1 是整个深色主题最薄的一处余量（门槛 4.50）。样式层不允许再在 `raised` 上叠加任何降低对比的处理**（如 `opacity`、半透明遮罩），否则立刻破线。

---

## 七、可维护性

### 7.1 可测试性：把架构约束写成 `cargo test`

这条已在 §4.1 落地。三个层次的测试：

| 层 | 手段 | 例子 |
| --- | --- | --- |
| 编译期 | Rust 类型系统 | 枚举变体穷尽性；类名是 `&'static str` 而非 `String` |
| 构建期 | `build.rs` 断言 | 令牌来源文件中出现裸 `#hex` 即 `panic!`；pattern 必须含 `[local]` |
| 产物期 | `cargo test` 断言 CSS 文本 | 类名 ↔ CSS 不漂移；层序在首行；体积预算 |

**产物期测试是这个栈独有的优势**：CSS 是一个 `include_str!` 的字符串常量，**可以直接用 `assert!` 检查它的内容**。传统前端项目里「CSS 对不对」只能靠视觉回归，这里可以靠单元测试。

视觉回归仍然需要（Playwright 已有 `cargo leptos end-to-end` 支持 [P]），但**它只用于验证「渲染结果」而非「样式定义」**，成本大幅下降。

### 7.2 可审计性：如何确保没人写内联魔法值

四道闸门，按成本递增：

**闸门 1（构建期，必做）**：`build.rs` 扫 `styles/*.module.css`，出现 `#` 后接 3/6 位十六进制即 `panic!`（`var()` 与 `color-mix()` 除外）。

```rust
// build.rs
if source.contains('#') && !source.contains("var(") { /* 引导到 tokens.css */ }
```

**闸门 2（构建期，必做）**：扫 `.rs`，`style=` 内联样式与 `#hex` 字面量一律失败。允许的例外清单显式枚举（如 `style:--badge-pad`）。

**闸门 3（测试期）**：字号档位只有 5 个合法值，断言 `BUNDLE_CSS` 中出现的 `font-size` 值集合 ⊆ `{24px,15px,13px,12px,22px,var(--…)}`。这条直接守住 `visual-spec.md` §4 的「仅 5 档，无例外」。

**闸门 4（测试期）**：`visual-spec.md` 的令牌表用**正则从 Markdown 里解析**，与 `tokens.css` 逐项比对。这让「文档与实现漂移」变成编译失败。

```rust
// 从 ../../docs/ui/visual-spec.md 解析 §1–§3 的表格，断言与 tokens.css 一致
```

这是本文认为**性价比最高的一条**：`visual-spec.md` 已经把令牌写成了 Markdown 表格，而它是「唯一有效来源」——那就让它同时是**构建输入**。

### 7.3 与设计令牌的同步

三条路径，按严格程度：

| 方式 | 同步强度 | 成本 |
| --- | --- | --- |
| 人读文档手写 CSS | 无 | 最低，必然漂移 |
| **`build.rs` 解析 `visual-spec.md`** | 强（不一致即失败） | 低（表格格式已稳定） |
| Design Token 交换格式（W3C DTCG `tokens.json`）+ 生成器 | 最强，可对接 Penpot/Figma | 中（多一个文件与一个生成步骤） |

**建议现在用第二条，等 Penpot 设计稿成为事实来源后升级到第三条。** 理由：`visual-spec.md` 已经是 Markdown 表格且带「唯一有效」声明；引入 DTCG 需要设计侧配合导出，而 `visual-spec.md` §9 还留着两个未决项（浅色主题未系统化、状态底色分离度不足），此时固化机器可读格式为时过早。

### 7.4 样式的 tree-shaking：这里不需要，且这是重要结论

**实测**：40 个 Loimi 保真度组件的完整 CSS 是 **gzip 3,128 B** [P]。整个组件库的 CSS 压缩后约 **3 KB**。

以 33 个视图的服务端渲染为例，无论做不做 tree-shaking，一次请求的 CSS 传输成本在 gzip 下都是 3 KB 量级——**相当于一张小图标**。因此：

- **不做 tree-shaking**。全量一份 CSS，`cargo-leptos hash-files` 加内容哈希，`Cache-Control: immutable`，永久缓存。
- **不做按路由分片**。分片会把「一次 3 KB」变成「N 次 3 KB + 管理成本」，净亏。
- 这一条与工具类方案形成鲜明对比：Tailwind 的 `content` 扫描**本身就是 tree-shaking**，但它换来的是 HTML 膨胀（§1.4），在 SSR 下是负和。

**唯一需要关注体积的场景**是内联首屏关键 CSS（把 3 KB 塞进 `<style>` 省一个往返）。**不要做**——它破坏缓存，且与 `HashedStylesheet` 的机制冲突。3 KB 的一个额外请求在 HTTP/2 下不构成首屏瓶颈。

---

## 八、推荐方案

### 8.1 首选

**技术组合（逐项具体）**：

| 层 | 选择 | 依据 |
| --- | --- | --- |
| **CSS 处理与降级** | **Lightning CSS**（`lightningcss` crate，跑在 `build.rs` 里） | §2.1；`cargo-leptos` 已内置，零新增构建依赖 |
| **作用域隔离** | **CSS Modules**（同一 crate 的 `css_modules`，pattern = `loimi-[name]-[local]-[hash]`） | §1.2、§4.1 实测跑通 |
| **层叠管理** | **`@layer tokens, base, layout, components, utilities, overrides;`**（显式声明一次） | §3.1，实测缺它会随文件序漂移 |
| **变体表达** | **`data-*` 属性 + 单个模块类**（弃用 `composes`） | §4.2，实测 `composes` 与 `@layer` 不相容 |
| **设计令牌** | **CSS 自定义属性** + `build.rs` 从 `visual-spec.md` 表格解析校验 | §3.2、§7.3 |
| **主题切换** | **`light-dark()` + SSR 注入的 `<html data-theme>`** + `color-scheme` | §3.3、§3.4；零 JS、零 FOUC、可覆盖系统偏好 |
| **选择性 `@property`** | 仅对 4–8 个需要过渡的表面色/强调色注册，`initial-value` 设成 `magenta` 以便暴露漏配 | §3.5，实测注册会掩盖缺失声明 |
| **响应式** | **Container Queries**（`@container`），媒体查询只用于 `prefers-reduced-motion` 与打印 | §5.4 |
| **父级联动** | **`:has()`**（Baseline high 2023-12） | §5.1 |
| **派生态色** | **`color-mix(in oklab, …)`** | §3.2；含 `var()` 时留在运行时，换肤即时生效 |
| **浮层定位** | **Anchor positioning**（核心部分）+ `popover` 属性 | §5.2 |
| **数字排版** | **`font-variant-numeric: tabular-nums`** | §6.1 ⑥ |
| **滚动稳定性** | **`scrollbar-gutter: stable`** + `contain: layout style paint` | §6.2 |
| **SSR 注入** | **`leptos_meta::HashedStylesheet`**（服务端 shell） | §1.3，官方文档明确限定于服务端 shell |
| **产物交付** | `include_str!` 的 `bundle.css` → `cargo-leptos` 的 `style-file` → 内容哈希 → `/pkg/{name}.css` | §8.4 |

**明确不用的东西**（每一件都有排除理由，不是遗漏）：Tailwind、UnoCSS、Sass/Less、`composes`、`!important`、CSS-in-JS、运行时 `<style>` 注入、Shadow DOM、`@scope`、`blocking="render"`、Houdini worklet、字体图标（用内联 SVG）。

**一句话**：**Lightning CSS + CSS Modules + 显式 `@layer` + `data-*` 变体 + `light-dark()` 令牌 + Container Queries + `:has()`，构建在 `build.rs`，交付是一个静态文件加一组 `&'static str`。**

### 8.2 备选

| 备选 | 触发条件 | 与首选的实际差别 |
| --- | --- | --- |
| **A. Stylance 替代 Lightning CSS 的 CSS Modules** | `build.rs` 方案在 §8.4 的文件时序上受阻；或团队更看重「未使用类名即编译错误」 | 多个 CLI；**失去** `targets` 驱动的语法降级（`light-dark()`/`oklch()` 必须自己保证兼容）；RA completion 不更新 |
| **B. 纯 CSS + BEM 命名 + Lightning CSS** | 组件库规模 < 10 个组件，或需要外部贡献者零工具链上手 | 无隔离 → 类名靠纪律；但可保留 `@layer` 与令牌的全部收益。**实际上这是最小的可行方案**，因为 §7.4 已证明体积不是问题 |
| **C. Tailwind CSS v4（仅供非数据密集视图）** | 产品侧坚持工具类，且接受 HTML 膨胀 | 实测 CSS 3.2× gzip、HTML 2.55× raw；需绕开 §1.4 的扫描器边界；需接受 Tailwind 二进制下载 |
| **D. 首选方案 + Sass（仅用于嵌套与函数）** | 组件数 > 100 且团队熟悉 Sass | 会引入 dart-sass 二进制下载（`cargo-leptos` 自动，或 `no_downloads` 手动）。**原生的 CSS Nesting 已 Baseline high，Sass 的必要性很低** |

### 8.3 不推荐 + 理由

| 方案 | 不推荐理由（按严重度） |
| --- | --- |
| **Tailwind / UnoCSS 作为主方案** | ① HTML 载荷 2.55×（SSR 每页重付，§1.4 实测）；② 扫描器与 `class:` 语法存在未文档化边界（§1.4 实测）；③ 需要 Node 或额外二进制下载；④ 变体组合在 Rust 侧仍需 `match`，工具类并没有省掉这层；⑤ 与「自建组件库」的方向冲突——工具类把样式决策散布到每个调用点，组件库要把它们收敛到组件内 |
| **运行时 CSS-in-JS（Styled 等）** | 违反 JS 最低限度；必然 FOUC；无 SSR 一致性保证 |
| **`leptos-scoped-style`** | 运行时引用计数 `<style>` 标签；153 次下载；Leptos 0.8 单点适配 |
| **`stylers`** | 2023-09 停更；`1.0.0-alpha` |
| **Shadow DOM / Declarative Shadow DOM** | §1.2：切断 `:has()` 跨边界、`position: sticky` 与外部滚动容器的关系、每组件一份 HTML；换不到 CSS Modules 之外的收益 |
| **CSS Houdini `paint()`/`layout()`** | 需要 worklet = JS 运行时 |
| **`!important` 作为覆盖机制** | 与 `@layer` 共存时**层序倒置**（`@layer` 内 `!important` 的优先级方向相反），会产生极难诊断的覆盖失败 |
| **`composes`** | 实测与 `@layer` 不相容（V5） |
| **`@scope`** | 与 CSS Modules 职责重叠；且 Baseline low（2026-03），换不到收益 |
| **工具类做「样式即组件 API」** | 与「自建组件库」的封装目标相反；`data-*` 才是可审计、可版本化的组件 API |

### 8.4 实施路径

**阶段 0：验证（1–2 天，必须先做）**

1. 建 `crates/loimi-style`，按 §4.1 落地 `build.rs`，跑通 7 个测试。
2. 在真实 `cargo-leptos` 项目里接上：`style-file` 指向产物、`HashedStylesheet` 注入、在浏览器里确认**首屏无 FOUC**、**水合无闪烁**。
3. **验证 §8.4 的文件时序问题**（这是唯一有真实风险的环节，见下）。

**文件时序（本文发现的实施风险，必须先验证）**：`build.rs` 写 `OUT_DIR`，而 `cargo-leptos` 在**编译之后**才读 `style-file`。两者不能直接串起来。三条解法：

| 解法 | 机制 | 风险 |
| --- | --- | --- |
| **A（推荐）** | `loimi-style` 的 `build.rs` 把 `bundle.css` 复制到 `crates/app/style/generated.css`；`style/main.css` 首行 `@import "./generated.css";`；`cargo-leptos` 的 `style-bundle = true` 由 Lightning CSS 内联 | `build.rs` 写源码树外文件是反模式，但可控；需 `.gitignore` |
| B | 独立 `xtask`：`cargo xtask style` → 生成 `generated.css` → 再 `cargo leptos build` | 多一个构建步骤，`watch` 下需 `watch-additional-files` 配合 |
| C | `build.rs` 只出 `classes.rs`，CSS 由 `cargo-leptos` 直接编译 `styles/**/*.module.css` | `cargo-leptos` 不做 CSS Modules，**类名无法产出** → 不可行 |

**必须验证的点**：`cargo leptos watch` 下改 `.module.css` 能否触发重建（`watch-additional-files` + `change-types = ["style"]` 是官方支持的结构 [P]）。若不触发，退到解法 B。

**阶段 1：令牌（2–3 天）**

4. 把 `visual-spec.md` §1–§5 的表格变成 `tokens.css`，并让 `build.rs` 解析 Markdown 做一致性断言（§7.3）。
5. 深色全套 + 浅色全套（浅色需先裁决 §9 的两个 FINDING）。
6. `data-theme` 的 SSR 注入 + cookie 持久化，验证零 FOUC。

**阶段 2：组件库骨架（1 周）**

7. 按 `visual-spec.md` §6 的 12 个组件建模块：`Screen`/`PageHeader`/`Card`/`DataTable`/`StatusCell`/`Button`/`TextInput`/`Toggle`/`Notice`/`Kpi`/`TabBar`/`chip`。
8. 每个组件：`.module.css` + `data-*` 变体 + 单元测试（类名唯一、变体覆盖、层序）。
9. 建立四道审计闸门（§7.2）。

**阶段 3：数据密集专项（1 周）**

10. `DataTable` 的七个要点（§6.1）逐条落地 + 视觉回归。
11. 虚拟滚动的抗抖动（§6.2）+ 万行实测。
12. 状态编码的多通道校验（§6.3）+ axe 扫描。

**阶段 4：现代 CSS 采纳（按需）**

13. Container Queries（§5.4）——**优先做，收益最大**。
14. `:has()` 做表格行内的父级联动（如「行内有错误 → 整行加左缘条」）。
15. Anchor positioning（§5.2）替代第一版里由 JS 做的浮层定位。
16. `@property` 的主题过渡（§3.5）。

---

## 九、FINDING：`visual-spec.md` 的两个可判定缺陷

这两条不是「样式方案」问题，而是**样式方案会立刻暴露出来的规范缺陷**。按本文边界，**不改规范值**，只登记 + 给可选修法。

### 9.1 FINDING-1：浅色主题的主按钮文字色违反 WCAG 1.4.3 AA

**事实**（WCAG 2.2 定义复算）[P]：

| 主题 | 组合 | 对比度 | 门槛 | 判定 |
| --- | --- | ---: | --- | --- |
| 深色 | `accent-solid #2A5FB8` + `text-primary #EDEFF2` | **5.32:1** | ≥4.5 | ✅ |
| **浅色** | `accent-solid #2A5FB8` + `text-primary #14171B` | **2.93:1** | ≥4.5 | ❌ |
| 修法 | `accent-solid #2A5FB8` + 专用 `#F5F9FF` | **5.80:1** | ≥4.5 | ✅ |

**根因**：`visual-spec.md` §6 规定 `Button` primary 用 `accent-solid` 实底，而文字色在规范里是「`text-primary`」（§3 表格里写「白字 6.13:1；`text-primary` 字 5.32:1」——这两个数都只在**深色**下成立）。浅色下 `text-primary` 变成近黑，与深蓝底几乎同亮度。

**可选修法**（需设计侧裁决）：

1. **引入 `--on-accent` 语义令牌**（推荐）：深色 `#EDEFF2`、浅色 `#F5F9FF`。它表达的是「实底强调色之上的文字」，与 `text-primary` 是两个不同的角色——这也符合 §3 已有的「令牌表达角色而非值」的思路。
2. 浅色下改用更亮的 `accent-solid`，但这会同时影响按钮底色的视觉重量。

**样式层的影响**：无论选哪种修法，都必须**新增一个令牌**，而 §3.2 的令牌流程（`visual-spec.md` → `build.rs` → `tokens.css`）会自动把它带进来。这正好说明「令牌从文档解析」这条设计的价值。

### 9.2 FINDING-2：§0 的「相邻差 ≥ 8」在浅色下结构上不可满足

**先限定证据范围**：`visual-spec.md` §9.2 只为浅色**定义了三个**令牌值 —— `canvas #F5F7FA`、`card #FFFFFF`、`raised #EFF3F8`；浅色的 `chrome`**未定义**。因此本条证明只用这三个值，不引入任何本文自拟的颜色。

**事实** [P]（按 §0 的公式 `0.2126R + 0.7152G + 0.0722B`，非线性）：

| 令牌 | 值 | 规范公式亮度 | 相邻差 |
| --- | --- | ---: | ---: |
| `canvas` | `#F5F7FA` | 246.79 | — |
| `card` | `#FFFFFF` | **255.00** | **+8.21** ✅ |
| `raised` | `#EFF3F8` | 242.51 | **−12.49** ❌ |

**证明（不依赖任何自拟值）**：

1. §0 的规则按语义要求「相邻层级亮度差 ≥ 8」，且层级顺序是 `chrome → canvas → card → raised` 递增（这是 §1 表格与 §7「唯一的层级来源是 `canvas → card → raised`」共同确定的）。
2. `card` 是 `#FFFFFF`，即**亮度上限 255**。任何「比 `card` 更高一级」的表面必须满足 亮度 ≥ 255 + 8 = **263**。
3. 263 > 255，**不可能存在这样的颜色**。

因此：**只要 `card` 取 `#FFFFFF`，「`card → raised` 递增且差 ≥ 8」就无法满足。** 现有 `raised #EFF3F8`（242.51）正是被迫向下走的产物——它比 `canvas` 还暗，层级倒置。

这也解释了为什么它在深色下没问题：深色从 `chrome`(10.93) 到 255 有 **244 单位**可用，4 级只需 3 × 8 = 24；浅色的 `canvas` 已经在 246.79，到 255 只剩 **8.21**，仅够 `canvas → card` 一级。

**可选修法**（需设计侧裁决）：

1. **浅色把「抬升」改成「凹陷」**（本文倾向）：浅色 UI 里 `card` 是白纸，`raised` 的自然隐喻不是「抬得更高」而是「内嵌/凹陷」（输入框、pill 底、表头下沿）。这样 `raised` 比 `card` 暗是**正确的**，§0 只需补一句「浅色下 `raised` 为凹陷表面，其与 `card` 的差按绝对值校验」。**代价最小**，不动 §7 的「不靠描边和阴影」。
2. **浅色压成 3 级 + 阴影补第 4 级**：`card` 加 `box-shadow: 0 1px 2px rgb(0 0 0 / 0.06)`。但 §7 明确「不靠描边和阴影」，需同时修订 §7。
3. **承认 §0 只对深色生效**，浅色另立规则。代价是两套规则，违反「唯一有效规范」的单表原则。

**样式层的准备**：无论怎么裁决，`tokens.css` 都用同一组令牌名（`--chrome`/`--canvas`/`--card`/`--raised`），差异只落在值上——这正是 `light-dark()` 架构的好处：**规则变化不改变组件样式**。附录 B 按「深色优先、浅色为变体」的现状给出可运行版本，并在 FINDING-1 处已修正 `--on-accent`；FINDING-2 未在附录 B 中预先裁决，因为它是设计侧决定。

---

## 参考文献

### 一手：框架与文档

1. Leptos Book — Interlude: Styling — https://book.leptos.dev/interlude_styling.html
2. Leptos Book — Guide: Islands — https://book.leptos.dev/islands.html
3. `leptos_meta` 0.8.7 文档（`Style` / `Stylesheet` / `HashedStylesheet` / `MetaTags`）— https://docs.rs/leptos_meta/latest/leptos_meta/
4. `cargo-leptos` README（参数参考、构建特性、外部二进制下载）— https://raw.githubusercontent.com/leptos-rs/cargo-leptos/main/README.md
5. `cargo-leptos` 源码 `src/compile/style.rs`（Lightning CSS 调用点）— https://github.com/leptos-rs/cargo-leptos/blob/main/src/compile/style.rs
6. `cargo-leptos` 源码 `src/compile/tailwind.rs`（Tailwind 调用与 transform）— https://github.com/leptos-rs/cargo-leptos/blob/main/src/compile/tailwind.rs
7. `cargo-leptos` 源码 `src/config/version.rs`（外部工具默认版本）— https://github.com/leptos-rs/cargo-leptos/blob/main/src/config/version.rs
8. `cargo-leptos` 源码 `src/ext/exe.rs`（GitHub Releases 下载 URL）— https://github.com/leptos-rs/cargo-leptos/blob/main/src/ext/exe.rs
9. Leptos 示例 `examples/tailwind_actix/`、`examples/tailwind_csr/`（`@import "tailwindcss";` 的单行形态）— https://github.com/leptos-rs/leptos/tree/main/examples

### 一手：CSS 处理与工具

10. Lightning CSS 官网（性能与体积 benchmark）— https://lightningcss.dev/
11. Lightning CSS — Transpilation（`targets`、`browserslist`、`include`/`exclude`、`light-dark()` 降级机制）— https://lightningcss.dev/transpilation.html
12. Lightning CSS — CSS Modules（`composes`、类名映射、tree-shaking）— https://lightningcss.dev/css-modules.html
13. Lightning CSS README（benchmark 与设计目标）— https://raw.githubusercontent.com/parcel-bundler/lightningcss/master/README.md
14. `lightningcss` crate 文档 — `css_modules` 模块 — https://docs.rs/lightningcss/latest/lightningcss/css_modules/index.html
15. `lightningcss` crate 文档 — `ParserOptions`（`css_modules` 字段）— https://docs.rs/lightningcss/latest/lightningcss/stylesheet/struct.ParserOptions.html
16. `lightningcss` crate 文档 — `ToCssResult.exports` — https://docs.rs/lightningcss/latest/lightningcss/stylesheet/struct.ToCssResult.html
17. Tailwind CSS v4.0 发布公告（`@layer`/`@property`/`color-mix()`/Container Queries 内建）— https://tailwindcss.com/blog/tailwindcss-v4
18. Tailwind CSS — Compatibility — https://tailwindcss.com/docs/compatibility
19. Stylance README（pattern、`:global()`、workspace 配置、RA completion 限制）— https://raw.githubusercontent.com/basro/stylance-rs/main/README.md
20. `stylance-core` 源码（`winnow` + `siphasher`，路径哈希）— https://raw.githubusercontent.com/basro/stylance-rs/main/internal/stylance-core/src/lib.rs
21. `leptos-scoped-style` README（引用计数 `<style>`、`leptos_meta::Style`、`:host`）— https://raw.githubusercontent.com/PulanDev/leptos-style/main/README.md
22. `stylers` README（编译期抽取、Leptos 示例）— https://raw.githubusercontent.com/abishekatp/stylers/main/README.md

### 一手：浏览器支持数据（本文实际取用）

23. `web-platform-dx/web-features` 计算数据 `data.json`（Baseline 状态与日期；本文通过 `https://unpkg.com/web-features@latest/data.json` 取用，2026-12-06）— https://github.com/web-platform-dx/web-features
24. `mdn/browser-compat-data`：`css/at-rules/{layer,scope,property,container,starting-style,view-transition}.json`、`css/selectors/{has,nesting}.json`、`css/types/{color,anchor}.json`、`css/properties/{color-scheme,container-type,scrollbar-gutter,anchor-name,position-anchor}.json` — https://github.com/mdn/browser-compat-data
25. MDN — `light-dark()` — https://developer.mozilla.org/en-US/docs/Web/CSS/color_value/light-dark
26. MDN — `@property` — https://developer.mozilla.org/en-US/docs/Web/CSS/@property
27. MDN — `@layer` — https://developer.mozilla.org/en-US/docs/Web/CSS/@layer
28. MDN — Container queries — https://developer.mozilla.org/en-US/docs/Web/CSS/CSS_containment/Container_queries
29. MDN — `:has()` — https://developer.mozilla.org/en-US/docs/Web/CSS/:has
30. MDN — Anchor positioning — https://developer.mozilla.org/en-US/docs/Web/CSS/CSS_anchor_positioning
31. CSS Cascade 5 §Layering（层序与 `!important` 倒置）— https://drafts.csswg.org/css-cascade-5/#layering
32. CSS Cascade 6 §Scoped Styles — https://drafts.csswg.org/css-cascade-6/#scoped-styles
33. CSS Color 5 §`light-dark()` — https://drafts.csswg.org/css-color-5/#light-dark
34. CSS Properties & Values API（`@property`）— https://drafts.css-houdini.org/css-properties-values-api/
35. CSS Conditional 5 §Container Queries — https://drafts.csswg.org/css-conditional-5/#container-rule
36. CSS Fonts 4 §`font-synthesis-style`（合成斜体是 fallback）— https://drafts.csswg.org/css-fonts-4/#font-synthesis-style
37. CSS Nesting — https://drafts.csswg.org/css-nesting/
38. CSS Containment（`contain: layout style paint`）— https://drafts.csswg.org/css-contain/

### 一手：crates.io API 观测（2026-12-06 当日值）

39. `lightningcss` — 5,484,132 累计 / 1,698,780 近 90 天 / `1.0.0-alpha.72`（2026-07-20）— https://crates.io/api/v1/crates/lightningcss
40. `stylance` — 163,048 / 49,191 / `0.8.4`（2026-06-15）— https://crates.io/api/v1/crates/stylance
41. `stylers` — 26,984 / 1,144 / `1.0.0-alpha`（**2023-09-26**）— https://crates.io/api/v1/crates/stylers
42. `leptos-scoped-style` — 153 / 98 / `0.1.1`（2026-05-15）— https://crates.io/api/v1/crates/leptos-scoped-style
43. `rustyle-css` — 54 / 6 / `0.3.0`（2025-12-04）— https://crates.io/api/v1/crates/rustyle-css
44. `tailwind-rs` — 9,146 / `0.2.0`（**2022-09-30**）— https://crates.io/api/v1/crates/tailwind-rs
45. `twust` — 10,900 / `1.1.0`（2025-01-19）— https://crates.io/api/v1/crates/twust
46. `leptos` — 6,841,588 / 2,280,347 / `0.9.0-rc2`（2026-12-04）· 稳定线 `0.8.23`（2026-10-31）— https://crates.io/api/v1/crates/leptos
47. `leptos-use` 0.20.0 —— **官方标记 deprecated**，拆为微 crate 仅做 re-export — https://docs.rs/leptos-use/latest/leptos_use/

### 一手：本项目内文档

48. `docs/ui/visual-spec.md` —— 令牌、字号、间距、组件规格的唯一有效来源（本文 §6.4、§6.5、§9 全部复算基于此）
49. `docs/research/webui-design-standards.md` —— WCAG 1.4.1/1.4.3/1.4.11、Cloudscape 密度模式、clreq 中文排版
50. `docs/research/ui-framework-selection.md` —— Leptos SSR + islands 的裁定与 33/6 视图分布（本文的 `--features islands` 前提）

### 本文执行的测量（可复现）

51. **V1**：`git clone --depth 1 https://github.com/leptos-rs/cargo-leptos` → 读 `src/compile/style.rs`
52. **V2/V3/V4/V5/V6**：`cargo test` 于 `/tmp/ref`（`build.rs` + `lightningcss 1.0.0-alpha.72`）；7 个测试
53. **V7**：`firefox-nightly --headless --screenshot` + PNG 手动解码取像素（`ld.png`/`ld4.png`/`ld5.png`）
54. **V8**：`npx tailwindcss@4.3.5 -i … -o …` 于 12 组 `.rs` 探针（`/tmp/probe`）
55. **V9–V12**：`node -e` 调用 `lightningcss@1.33.0` 的 `transform()`，`zlib.gzipSync`/`brotliCompressSync` 度量
56. **V10**：40 个合成 `.module.css` → `build.rs` → `56,786 B / gzip 3,128 / brotli 2,437`
57. **V13**：`python3` 按 WCAG 2.2 定义（sRGB 线性化 + `(L1+0.05)/(L2+0.05)`）与 `visual-spec.md` §0 公式分别复算

---

## 附录 A：本文实测数据汇总

| 度量 | 值 | 出处 |
| --- | --- | --- |
| 完整组件库 CSS（40 组件） | 56,786 B / **gzip 3,128** / brotli 2,437 | V10 |
| 参考实现（2 组件 + 令牌 + base） | 2,543 B / **gzip 891** / brotli 733 | V2 |
| 同 2 组件的 Tailwind 等价物 | 9,791 B / 2,823 gzip / 2,460 br（**3.2×**） | V11 |
| 同 2 组件的 UnoCSS 等价物 | 19,821 B / 3,877 gzip / 3,343 br | V11 |
| Tailwind 固定开销：`@theme` 层 | 1,030 B | V11 |
| Tailwind 固定开销：23 个 `@property` 块 | 1,870 B | V11 |
| 100 行表格 HTML：工具类 vs 语义类 | 63,000 vs 24,700（**2.55×** raw / 2.20× gzip） | V12 |
| 整页 HTML 中 `class` 属性占比 | 7,231 / 10,611 = **68%** | V12 |
| 令牌架构：双份块 / `light-dark()` / 降级后 | 668 / 668 / 1,420 B | V9 |
| 令牌架构 gzip | 350 / **336** / 413 | V9 |
| Lightning CSS 对 40 组件的压缩率 | 58,647 → 56,786（raw −3.2%） | V10 |
| 类名 pattern `[name]` 坍缩 | 3 类 → **1 个唯一名** | V3 |
| 跨工具哈希差异 | `9b48uG`（npm 1.33.0）vs `I6CRQq`（crate alpha.72） | V4 |
| `composes` 于 `@layer` 内 | **报错** | V5 |
| `@layer` 缺前置语句时的胜出者 | **先遇到的层**（非按名） | V6 |
| `@property` 掩盖缺失声明 | 未注册 → `#FFF`；注册 → `#111111` | V7 |
| 浅色主按钮对比度 | **2.93:1**（门槛 4.5） | V13 |
| 浅色下 §0 可用亮度范围 | 234.5 → 255 = **20.5**，需 24 | V13 |
| `light-dark()` 参数顺序 | **浅色在前**（`color-scheme:light` 下首参生效） | V14 |
| 附录 B 最小样式层体积 | 2,706 B / **gzip 949** | V15 |

## 附录 B：最小可行样式层（若只有一天）

若时间只够做一件事，做这个——它保留了全部关键性质，没有一行多余：

```css
/* style/main.css —— 全部样式层，约 60 行 */
@layer tokens, base, components, overrides;
@layer tokens {
  :root {
    color-scheme: dark light;
    /* light-dark(<浅色值>, <深色值>) —— 浅色在前，顺序固定，与 color-scheme 的书写顺序无关。
       浅色 chrome 值 visual-spec.md §9.2 未定义，此处 #E7EBF0 是本文的临时提案，待设计侧裁决。 */
    --chrome:  light-dark(#E7EBF0, #0A0B0D);  --canvas: light-dark(#F5F7FA, #141619);
    --card:    light-dark(#FFFFFF, #1D2024);  --raised: light-dark(#EFF3F8, #282C31);
    --text-primary: light-dark(#14171B, #EDEFF2);
    --text-secondary: light-dark(#4A5462, #A8AFB9);
    --text-tertiary: light-dark(#5F6B7A, #8A93A0);
    --line: light-dark(#DCE2EA, #2A2E33);  --line-strong: light-dark(#6B7684, #71777E);
    --accent: light-dark(#1D5FBF, #7FA8F0);  --accent-solid: #2A5FB8;
    --on-accent: light-dark(#F5F9FF, #EDEFF2);   /* FINDING-1 的修法 */
    --danger: light-dark(#A8222B, #E8797F);  --success: light-dark(#0E6B45, #5FCB93);
    --focus: light-dark(#1D5FBF, #8EC5FF);
    --s2: 8px; --s3: 12px; --s4: 16px; --s6: 24px; --s8: 32px;
    --fs-h1: 24px; --fs-body: 13px; --fs-meta: 12px;
    --row: 44px; --row-dense: 36px; --thead: 32px; --r6: 6px; --r10: 10px;
  }
}
html[data-theme="dark"]  { color-scheme: dark; }
html[data-theme="light"] { color-scheme: light; }
@layer base {
  body { margin: 0; background: var(--canvas); color: var(--text-primary);
         font: var(--fs-body)/1.45 "Noto Sans SC", system-ui, sans-serif;
         font-synthesis-style: none; }
  :focus-visible { outline: 2px solid var(--focus); outline-offset: 2px; border-radius: var(--r6); }
}
@layer components {
  .card { background: var(--card); border-radius: var(--r10); padding: var(--s6); }
  .table { inline-size: 100%; border-collapse: separate; border-spacing: 0; font-size: var(--fs-body); }
  .table th { position: sticky; inset-block-start: 0; z-index: 2; block-size: var(--thead);
              background: var(--card); text-align: start; font-size: var(--fs-meta);
              color: var(--text-tertiary); padding-inline: var(--s3); white-space: nowrap;
              border-block-end: 1px solid var(--line); }
  .table td { block-size: var(--row); padding-inline: var(--s3); vertical-align: middle;
              border-block-end: 1px solid var(--line); }
  .table tbody tr:hover td { background: var(--raised); }
  .table tbody tr[aria-selected="true"] td { background: var(--raised);
              box-shadow: inset 2px 0 0 var(--accent); }
  .num { text-align: end; font-variant-numeric: tabular-nums;
         font-family: "JetBrains Mono", ui-monospace, monospace; }
}
```

**这一个文件就能满足**：深/浅双主题（零 JS）、零 FOUC、令牌集中、层序固定、表格吸顶 + 选中 + 悬停 + 数字对齐、焦点环、12/13/24px 字阶、44/36/32 行高。

**加 20 行 `build.rs`** 就能升级到 CSS Modules + 编译期类名常量（§4.1）。剩下的都是增量。
