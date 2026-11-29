# deepseek-harness/cordis 与 Loimi 模块化热重载调研

> 本文件包含两条独立支线：§0–11 调研 **deepseek-harness / cordis（Node.js）**；§12 起盘点 **Loimi 自身 Rust/Around 架构**并给出机制映射。二者只共享研究问题，不共享插件运行时，也不把外部框架能力冒充 Loimi 已有能力。
>
> 研究日期：2026-11-29（UTC）。外部支线全程**未编译、未运行、未执行任何测试**；所有外部结论均为对固定 commit 的静态源码/文档阅读。Loimi 仍处设计阶段，尚无产品代码；本地文档与参考程序证据也不构成 Loimi 的实现或运行证明。外部支线的标记约定如下：
>
> - **F**＝固定 commit 的一手源码事实（已读原文并给出行号位置）；
> - **D**＝一手文档声明（README / docs / 注释），非独立重验；
> - **U**＝未验证、或证据之间存在冲突未决；
> - **推论**＝由 F/D 组合出的判断，强度弱于 F/D，单独标注。

---

## 0. 结论摘要

1. **仓库身份**：deepseek-harness 官方仓库为 `deepseek-ai/deepseek-harness`（默认分支 `master`，MIT）。本支线固定 commit 为 **`841f76d3c51966375ebed9b25512ebce4ac02079`**（2026-11-28，PR #9462 合并，release `dsh-0.2.3-alpha.3`）。`github.com/deepseek-harness/cordis` **不存在**（HTTP 404），cordis 上游为 `cordiverse/cordis`（默认分支 `main`，MIT）。
2. **cordis 是 vendored + rescope**：DSH 把 cordis 框架及其插件以源码形式 vendored 在 `vendor/` 下，并把包名从上游名改名到 `@deepseek-ai/*` scope（`cordis`→`@deepseek-ai/cordis`，`@cordisjs/plugin-*`→`@deepseek-ai/cordis-plugin-*`）。核心/loader/include/group/timer 固定在上游 commit `01b396240ce47cf2779c40af9bc445bb748fe112`，hmr 固定在 `ed8a7755c26a27a72064a21dea036ad1d1d6833c`；并叠加了本地改动（B/U/P 三类，P1–P18）。
3. **配置机制归属切分**（详见 §3）：
   - **来自 cordis（vendored）**：`Context`/`Service`/`Fiber`/事件、`inject` 依赖注入、`isolate`/`intercept`、EntryTree/Loader 装载、Include 文件读写/patch 叠加/三路 reconcile、Group 嵌套分组、`!!js` 表达式、Schemastery 配置校验。
   - **deepseek-harness 自有**：`boot()` 引导胶水（`mountRootInclude`、`resolveConfigPath`、`loadOptionalPatches`、`renderConfigDump`、`recomposeProfile`、`auditStartupEntries`、`installFailLoud`）、profile/bundle 的 `cordis.patch.yml` 分层、`@deepseek-ai/dsh-hmr` 产品级配置热重载、以及 `@deepseek-ai/*` rescope 与 vendored 本地补丁。
   - **未证实**：任何"已运行验证"的行为结论（本项目未执行代码）；"插件行顺序完全无加载语义"这一强声明仅以文档+局部源码佐证，未穷尽所有路径；热重载失败恢复的端到端行为未运行验证。
4. **配置加载入口**：产品级入口是 `boot(binName, absoluteConfigPath, patches?, prepare?, bareModuleBaseUrl?)`（`packages/boot/app-boot/src/index.ts`）。它先装 `Loader` 服务，再 `mountRootInclude` 把根配置挂成 `cordis:include` builtin（`id: 'include'`），Include 读文件 → `applyPatches` 叠加 patch 层 → `EntryGroup.update` 装载条目。最小入口两行（**D**，README）：`installFailLoud('dsh')` + `boot('dsh', resolveConfigPath(argv[2], process.env.DSH_SNAPSHOT))`。
5. **Loimi 的硬要求**：所有已交付模块和功能都必须可热启停；Landscape、dae、dnsmasq 的已纳入重叠角色均由 Loimi 默认接管，用户选择保留外部 provider 时可精确关闭冲突行为。热启停允许受控暂停和在途排空，但不要求进程重启，也不承诺无损或全局原子切换。详见 §12–18。

---

## 1. 证据基线与仓库身份

### 1.1 固定 commit

| 对象 | 值 |
| --- | --- |
| deepseek-harness 仓库 | [deepseek-ai/deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)，默认分支 `master`，MIT |
| 本支线固定 commit | [`841f76d3c51966375ebed9b25512ebce4ac02079`](https://github.com/deepseek-ai/deepseek-harness/commit/841f76d3c51966375ebed9b25512ebce4ac02079)（2026-11-28T11:40:37Z，“Merge pull request #9462 … release-dsh-0.2.3-alpha.3”） |
| cordis 上游仓库 | [cordiverse/cordis](https://github.com/cordiverse/cordis)，默认分支 `main`，MIT |
| vendored core/loader/include/group/timer 上游 commit | [`01b396240ce47cf2779c40af9bc445bb748fe112`](https://github.com/cordiverse/cordis/commit/01b396240ce47cf2779c40af9bc445bb748fe112)（2026-10-21，“chore: bump versions”） |
| vendored hmr 上游 commit | [`ed8a7755c26a27a72064a21dea036ad1d1d6833c`](https://github.com/cordiverse/cordis/commit/ed8a7755c26a27a72064a21dea036ad1d1d6833c)（2026-08-29，“chore: bump versions”） |

仓库元数据经 GitHub API 当日核验（[DSH repo](https://api.github.com/repos/deepseek-ai/deepseek-harness)、[cordis repo](https://api.github.com/repos/cordiverse/cordis)、[DSH commit](https://api.github.com/repos/deepseek-ai/deepseek-harness/commits/841f76d3c51966375ebed9b25512ebce4ac02079)、[cordis pin](https://api.github.com/repos/cordiverse/cordis/commits/01b396240ce47cf2779c40af9bc445bb748fe112)）：DSH 默认分支 `master`、license MIT；cordis 默认分支 `main`、license MIT、描述 “Meta-Framework of Spatiotemporal Composability”。repo API 的默认分支描述是研究日观察，不是固定历史属性；源码行为仍以固定 commit 为准。

### 1.2 身份歧义消解

存在两个易混淆的“cordis”指称：

- `github.com/deepseek-harness/cordis`：**F** 当日 HTTP 404，不存在。
- `github.com/cordiverse/cordis`：**F** HTTP 200，是 vendored 源码在 `vendor/README.md` 声明的上游仓库。

因此上游 cordis 为 **cordiverse/cordis**，不是 deepseek-harness 组织下的同名仓库。DSH 仓库 README 与 `vendor/README.md` 也一致指向 `cordiverse/cordis`：**F** `README.md` “powered by [Cordis](https://github.com/cordiverse/cordis)”；**F** [`vendor/README.md`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/README.md#L15) 的 Manifest 表逐行给出上游仓库与 commit。

### 1.3 vendored 版本与本地改动

**F** [`vendor/README.md`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/README.md#L11-L24) 的 Manifest 表（权威；以“上游名 / 上游版本 / 上游 commit”为准）：

| vendor 目录 | 发布名 | 上游名 | 上游版本 | 上游 commit |
| --- | --- | --- | --- | --- |
| `vendor/cordis/` | `@deepseek-ai/cordis` | `cordis` | 4.0.0-rc.12 | `01b396240…112` |
| `vendor/loader/` | `@deepseek-ai/cordis-plugin-loader` | `@cordisjs/plugin-loader` | 1.0.0-rc.9 | `01b396240…112` |
| `vendor/include/` | `@deepseek-ai/cordis-plugin-include` | `@cordisjs/plugin-include` | 1.2.0 | `01b396240…112` |
| `vendor/group/` | `@deepseek-ai/cordis-plugin-group` | `@cordisjs/plugin-group` | 1.0.0 | `01b396240…112` |
| `vendor/timer/` | `@deepseek-ai/cordis-plugin-timer` | `@cordisjs/plugin-timer` | 1.1.4 | `01b396240…112` |
| `vendor/hmr/` | `@deepseek-ai/cordis-plugin-hmr` | `@cordisjs/plugin-hmr` | 1.0.15 | `ed8a7755c…833` |
| `vendor/cosmokit/` | `@deepseek-ai/cosmokit` | `cosmokit` | 1.8.1 | `02e691c5a…507` |
| `vendor/schemastery/` | `@deepseek-ai/schemastery` | `schemastery` | 3.18.0 | `cf0b7e548…f27` |

本地改动记录在同一文件 “Local modifications”，分 Build（B1–B8）、Upstream（U1–U2）、Patch（P1–P18）三类。与本支线直接相关的关键条目：

- **P1**：移除 hmr 的 `locales/*.yml` 运行时 YAML 导入（不 vendored `@cordisjs/unyaml`）。
- **P2**：`cordis/src/fiber.ts` 生命周期加固（reentrant disposal 等）。
- **P6**：Include 的 `stop()`/`flush()`/`refresh()` 持久化错误语义；构造函数有意省略上游 watch 注册（上游用 `ctx.inject(['hmr'], ctx => ctx.hmr.watch(this.filename, () => this.refresh()))`，见 §9.1），改由各方扫描 loader 条目找到 Include 并调用 `refresh()`。vendored Include 的 `Include.Config` 无 `watch` 字段，`ctx.inject(['hmr'], …)` 自监听注册被整段删除。
- **P7/P8**：跨 Core/Loader/Include/HMR 的配置访问与 volatile 配置。
- **P10**：Loader 生命周期适配（disabled 条目更新等待 disposal；失败的 fiber 需显式 update 后才能恢复）。

### 1.4 一处文档内部不一致（U）

`docs/rescope.md` 的 “Name mapping” 表（[`docs/rescope.md#L9-L27`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/rescope.md#L9-L27)）给出的 loader/include 版本为 `1.0.0-rc.8`/`1.1.1`（分别在 [`#L14-L15`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/rescope.md#L14-L15)），而 `vendor/README.md` Manifest 为 `1.0.0-rc.9`/`1.2.0`。**F**：两份文件同一 commit 下版本号不一致。本文以 `vendor/README.md`（明确标注 “This file covers the manifest”）为权威，rescope.md 视为消费者向映射、可能滞后。此不一致未进一步溯源，标记 U。

---

## 2. 配置文件格式（cordis.yml 方言）

### 2.1 顶层结构

- **F** 配置文件是**顶层数组**，元素是条目（entry）对象。Include 在 `_read()` 中对非数组形状抛 `ConfigFileError('validate', …, 'config file must be a top-level array')`：[`vendor/include/src/index.ts#L438-L444`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L438-L444)。
- **F** 支持扩展名 `.json` / `.yaml` / `.yml`（`types` 表，[`vendor/include/src/index.ts#L87-L91`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L87-L91)）；其他扩展名在构造时抛 `extension "<ext>" not supported`（[`#L278`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L278)）。
- **F** YAML 分支用 `yamlOptions = { schema: 'core', customTags: [JsExpr] }`，即 **YAML 1.2 core schema + 自定义 `!!js` 标签**（[`vendor/include/src/index.ts#L34-L37`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L34-L37)，`JsExpr` 标签体见 [`#L23-L32`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L23-L32)）。JSON 主读取路径先调用 `JSON.parse()`（[`#L425-L427`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L425-L427)）；YAML syntax parser 用于 YAML 分支及辅助定位 JSON 语法错误等，不表示 `.json` 主路径接受 YAML/`!!js` 方言（[`_read()` 的 JSON/YAML 分支](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L415-L434)）。

### 2.2 条目（entry）字段

**F** 序列化条目选项 `EntryOptions` 定义于 [`vendor/loader/src/config/entry.ts#L10-L23`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L10-L23)：

| 字段 | 类型 | 含义（源码注释） |
| --- | --- | --- |
| `id` | `string` | 所在 entry tree 内的稳定 id |
| `name` | `string` | 由 entry tree import 的模块 specifier |
| `config` | `any` | 传给插件的配置 |
| `group` | `boolean \| null` | 标记为嵌套分组，其 `config` 是子条目列表 |
| `disabled` | `boolean \| null` | 阻止本条目及其后代运行 |
| `inject` | `Inject \| null` | 本条目要求的服务或服务 intercept 配置 |

另有经模块增强（declaration merging）追加的字段，见 [`vendor/loader/src/config/isolate.ts#L5-L13`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/isolate.ts#L5-L13)：`intercept?: Dict | null`、`isolate?: Dict<true | string> | null`。

**F** 校验规则在 `validateOptions()`（[`vendor/loader/src/config/utils.ts#L119-L162`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/utils.ts#L119-L162)）：`id`/`name` 必须为字符串且 `name` 必填；`group` 布尔；`disabled` 布尔或 `!!js` 表达式；`group: true` 时 `config` 必须为（可为空的）数组；`inject` 为字符串数组或对象；`intercept`/`isolate` 为对象，`isolate` 值只能是 `true` 或字符串。

**F** 显式 id 可含 `:`（DSH 本地改动 P11，[`vendor/loader/src/config/utils.ts#L112-L115`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/utils.ts#L112-L115) 注释 “Explicit ids may contain `sep`” 与 validateOptions 实现）；但 `resolve()` 仍按 `:` 切分嵌套路径（[`vendor/loader/src/config/tree.ts#L142-L143`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/tree.ts#L142-L143)），故此类 id 不能按嵌套路径寻址。

### 2.3 `!!js` 表达式

- **F** 自定义 YAML 标签 `tag:yaml.org,2002:js`（`JsExpr` ScalarTag，[`vendor/include/src/index.ts#L23-L32`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L23-L32)）：`resolve` 产生 `{ __jsExpr: source }`。
- **F** `isJsExpr()` 判据为 `value instanceof Object && typeof value.__jsExpr === 'string'`（[`vendor/loader/src/config/utils.ts#L25-L27`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/utils.ts#L25-L27)）。
- **F** `evaluate()` 用 `new Function('ctx','expr', 'with (ctx) { return eval(expr) }')`（[`vendor/loader/src/config/utils.ts#L5-L9`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/utils.ts#L5-L9)）；`interpolate()` 递归替换 `!!js` 节点（[`#L12-L22`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/utils.ts#L12-L22)）。
- **D** 官方说明（[`docs/cordis-primer.md#L39`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/cordis-primer.md#L39)）：Include 把 `!!js` 解析为表达式节点；Loader 在（声明注入激活后、对该插件上下文）插值 entry 的 `config`，在（每次挂载决策时、对 loader 上下文）插值 `disabled`；Include 保留嵌套行表达式直到目标激活。**F 佐证**：Loader 里 `internal/config` 监听器对非 group 条目调用 `interpolate(fiber.ctx, config)`（[`vendor/loader/src/index.ts#L124-L131`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/index.ts#L124-L131)），`disabled` 在 `_resolveDisabled()` 里 `isJsExpr(options.disabled)` 时调用 `this.evaluate(...)`（[`vendor/loader/src/config/entry.ts#L108-L112`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L108-L112)）。

### 2.4 配置文件名族

**D**（[`docs/rescope.md#L36`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/rescope.md#L36)）明确 “The `cordis.yml` configuration family, including `*.cordis.yml`, `*.cordis.snapshot.yml`, and `cordis.patch.yml`” 不受 rescope 影响（保留 `cordis` 词）。**F** 仓库中可见 `cordis.yml`（snapshots/session 下 155 个）、`*.cordis.yml`（87 个，含 `apps/cli/config/examples/**` 与测试 fixture）、`cordis.patch.yml`（58 个，含 `packages/bundle/*/cordis.patch.yml`）；`*.cordis.snapshot.yml` 在本 checkout 中为 0 个——它是文档声明的名称族成员，但当前固定 commit 无落盘样例，只在 `resolveConfigPath` 的 replay 分支按名生成。

**F** `resolveConfigPath()` 只在 `$DSH_SNAPSHOT === 'replay'` 时把 `cordis.yml`/`cordis.yaml` basename 换成同级 `cordis.snapshot.yml`（[`packages/boot/app-boot/src/index.ts#L107-L114`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L107-L114)）。这是 DSH 自有机制（上游 cordis 无此概念）。

---

## 3. 归属总表：DSH 自有 vs cordis 机制

| 关注点 | 归属 | 一手位置（固定 commit） |
| --- | --- | --- |
| `Context`/`Service`/`Fiber`/事件总线/`Inject` 依赖注入 | **cordis（vendored core）** | [`vendor/cordis/src/context.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts)、[`registry.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts)、[`fiber.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts) |
| 条目树、模块 import、条目增删改 | **cordis（vendored loader）** | [`vendor/loader/src/config/tree.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/tree.ts)、[`entry.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts)、[`group.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/group.ts) |
| 配置文件读写、patch 叠加、journal 三路 reconcile | **cordis（vendored include）** | [`vendor/include/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts)、[`patch.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/patch.ts)、[`journal.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/journal.ts) |
| 嵌套插件分组 | **cordis（vendored group）** | [`vendor/group/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/group/src/index.ts)（`export default Group`） |
| 服务隔离 `isolate` / intercept | **cordis（vendored loader isolate + core Context）** | [`vendor/loader/src/config/isolate.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/isolate.ts)、[`vendor/cordis/src/context.ts#L126-L151`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts#L126-L151) |
| 配置校验 schema | **cordis（vendored schemastery，经 core `resolveConfig`）** | [`vendor/cordis/src/fiber.ts#L80-L92`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L80-L92) |
| 模块级 HMR（清缓存/重导入/尝试恢复） | **cordis（vendored hmr）** | [`vendor/hmr/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts) |
| 产品级配置热重载（profile/patch 监听） | **DSH 自有**（`@deepseek-ai/dsh-hmr`） | [`packages/boot/hmr/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts)、[`watch-config.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/watch-config.ts) |
| 根配置挂载 / profile 分层 / 启动失败审计 | **DSH 自有** | [`packages/boot/app-boot/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts) |
| `@deepseek-ai/*` rescope 与 P/B/U 补丁 | **DSH 自有** | [`vendor/README.md`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/README.md) |

> 注意：`@deepseek-ai/dsh-hmr`（产品级，`packages/boot/hmr`）与 vendored 的 `@deepseek-ai/cordis-plugin-hmr`（`vendor/hmr`）是**两个不同的插件**。前者是 DSH 自有的配置/模块热重载服务，后者是上游 cordis 的模块替换插件（vendored + rescope + 补丁）。**F**：产品 profile patch 中引用的是 `@deepseek-ai/dsh-hmr`（[`packages/bundle/base/cordis.patch.yml#L27-L32`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/bundle/base/cordis.patch.yml#L27-L32)），而非 vendored hmr。

---

## 4. 配置加载入口

### 4.1 产品级引导：`boot()`

**F** [`boot(binName, absoluteConfigPath, patches?, prepare?, bareModuleBaseUrl?)`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L1270-L1337) 的流程：

1. `new Context()`（cordis 根上下文）；装 startup 日志收集 exporter。
2. 设 `ctx.baseUrl = pathToFileURL(dirname(absoluteConfigPath)).href + '/'`；`ctx.provide('dshHomePath', …)`、`ctx.provide('dshPath', …)`。
3. `await ctx.plugin(Loader)`（安装 cordis Loader 服务）。
4. `await prepare?.(ctx)`（宿主前置，任一配置条目挂载前）。
5. `await mountRootInclude(ctx, absoluteConfigPath, patches, bareModuleBaseUrl, binName)`。
6. `await ctx.get('loader')?.await()`；若 loader 已被表面 dispose 则直接返回 ctx。
7. `await auditStartupEntries(ctx, binName)`（启动失败审计，见 §7）。
8. 失败时 dispose 根 fiber；`StartupError` 附 `startup.configurationPath` 与日志，其他错误包装为 `binName: <stage>: …`。

### 4.2 `mountRootInclude`

**F** [`mountRootInclude()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L762-L809)：

- 把 `ctx.loader.builtins.include` 设为 `Include`（当 `bareModuleBaseUrl` 提供时用 `HostResolvedRootInclude` 子类，覆盖 import 走 Node 内部 loader 与 `bareModuleBaseUrl`）。
- 把 `ctx.loader.builtins.group = Group`（`cordis:group` builtin）。
- 构造 `includeConfig: Include.Config = { path: pathToFileURL(absoluteConfigPath).href, ...(patches 非空时 { patches: prepared }) }`，`prepared = prepareProfilePatches(...)`（兼容性预检）。
- 创建根条目 `{ id: 'include', name: 'cordis:include', config: includeConfig }`（`id` 固定为 `'include'`，是 app 胶水，非配置行）。
- `ctx.loader.create(rootInclude)` 后记录到 `bootstrapIncludes` WeakMap。

**F 推论**：根配置文件通过 `cordis:include` builtin 进入 Loader，其 id 恒为 `include`；根配置路径解析由 `resolveConfigPath` 决定；DSH 的 profile/bundle patch 分层发生在 `prepareProfilePatches` 与 `Include.Config.patches`。

### 4.3 模块解析（Loader）

**F** [`EntryTree.import()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/tree.ts#L226-L273) 与 [`vendor/loader/src/resolve.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/resolve.ts) 与 [`vendor/loader/src/internal.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/internal.ts)：

- `name.startsWith('cordis:')` → 直接返回 `ctx.loader.builtins[name.slice(7)]`（`cordis:include` / `cordis:group` 即此机制）。
- Windows 盘符路径 → 转 file URL。
- 有 Node 内部 loader（`ModuleLoader.fromInternal()`）时走 `internal.import(name, parent, {})`；否则相对路径 `import(new URL(name, baseUrl).href)`；否则 `createResolve(baseUrl)` 解析后 `import(url)`。
- 解析失败且是“specifier 本身找不到”（而非插件内部的依赖缺失）→ 抛 `ModuleNotFoundError`（携带 specifier 与 source 位置）。

### 4.4 `resolveConfigPath` / 补丁层

- **F** [`resolveConfigPath()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L107-L114)：相对 `cwd` 解析；`snapshotMode === 'replay'` 时换 `cordis.snapshot.yml`。
- **F** [`loadOptionalPatches()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L535-L544) 与 `loadOverlayPatches`（`--patch <path>` overlay，[`#L555-L562`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L555-L562)）、`parsePatchList()`（[`#L590-L608`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L590-L608)）：patch 文件为**顶层 YAML 数组的 PatchOptions**，允许 `!!js`；非法字段/值抛错（因为完全不可应用即配置错误），单个 patch 目标行缺失则降级为 Loader 警告。
- **F** [`renderConfigDump()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L650-L717)：`--dump-config` 用与 `boot()` 相同的 `applyEntryPatches` 组合 base + patch 层并渲染为 YAML（`!!js` 原样保留、不求值）。

---

## 5. 模块/插件声明

### 5.1 条目如何变成插件

**F** [`Entry._init()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L263-L276)：

1. `await this.parent.tree.import(this.options.name, …)` 导入模块；
2. `this.loader.unwrapExports(moduleNamespace)` 归一化导出（`exports.default ?? exports`；`__esModule` 时再取 default，见 [`vendor/loader/src/index.ts#L230-L237`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/index.ts#L230-L237)）；
3. `await this._patchContext([])`（隔离/intercept 重算）；
4. `this.ctx.registry.plugin(plugin, this.options.config, …)` 挂载为 fiber。

### 5.2 插件形态与声明字段（cordis core）

**F** [`vendor/cordis/src/registry.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts)：

- `Plugin` 可为函数、构造器（class）、`{ apply(ctx, config) }` 对象（[`#L92-L96`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L92-L96)）。
- `Plugin.Base` 公共元数据：`name`、`Config`（Standard Schema 校验器）、`inject`、`provide`、`intercept`（[`#L100-L111`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L100-L111)）。

**F** `RegistryService.plugin()`（[`#L316-L336`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L316-L336)）：解析 callback、`ctx.fiber.assertActive()`、复用/新建 runtime、`new Fiber(ctx, config, Inject.resolve(plugin.inject), runtime, …)`，返回 `Fiber & PromiseLike<Fiber>`。

### 5.3 依赖声明 `inject`

**F** [`Inject` 类型](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L19-L20) = `(keyof M)[]`（仅服务名）或 `{ [K]: interceptConfig? }`（服务名 → intercept 配置）。

**F** [`@Inject` 装饰器](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L37-L60)：class 上贡献静态 `inject` map；方法上延迟调用到服务可用。

**F** `ctx.inject(deps, callback)`（[`#L300-L302`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/registry.ts#L300-L302)）是 `ctx.plugin({ inject, apply: callback })` 简写，服务变化时自动卸载/重跑。

**D** 官方说明（[`docs/user/develop/framework/service.md#L89-L109`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/user/develop/framework/service.md#L89-L109)）：`inject` 为必需依赖，缺失时插件等待而不运行；可选依赖用 `ctx.get()` 就地查询。**F 佐证**：Fiber 缺依赖时 epoch 置 INACTIVE（`_refresh`，[`vendor/cordis/src/fiber.ts#L639-L650`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L639-L650)），随后 state 回 PENDING（`_setEpoch` 触发的 UNLOADING/LOADING 分支，[`#L652-L668`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L652-L668)）。

### 5.4 服务提供 `Service` / `provide`

**F** [`Service` 基类](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/service.ts#L45-L60) 构造时 `ctx.reflect.provide(name, self, check)`，随 owning fiber 卸载自动注销。**F** 静态符号 `Service.init/check/invoke/metadata/extend/tracker/mergeIntercept/resolveIntercept` 定义于 [`service.ts#L14-L28`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/service.ts#L14-L28)。

---

## 6. 开关与禁用

### 6.1 `disabled` 字段语义

**F** [`Entry.disabled` getter](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L93-L102)：group 恒为 false；沿 owning parent 链向上，任一祖先 `disabled` 即 true。

**F** [`_resolveDisabled()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L108-L112)：`isJsExpr(options.disabled)` 时 `Boolean(this.evaluate(...))`（每次求值、对 loader 上下文），否则 `Boolean(options.disabled)`。**推论**：`disabled: !!js` 是动态开关，每次挂载决策重新求值；其求值抛错会从 `Entry.disabled` 冒泡。

**F** [`Entry.update()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L138-L171) 步骤 2：`if (this.disabled) { await this.fiber?.dispose(); return }` —— 变为 disabled 时 dispose 已有 fiber 并停步；`refresh()`（[`#L131-L135`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/entry.ts#L131-L135)）同样在 disabled 时直接 return（不启动）。

**F** 自 dispose 侦测：Loader 的 `internal/plugin` 监听器（[`vendor/loader/src/index.ts#L149-L195`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/index.ts#L149-L195)）区分自 dispose/父子卸载/loader 删除/ancestor 禁用等八种情形，最后一种（`entry.disabled`）会把条目 `options.disabled = true` 并 commit（写回）。

### 6.2 DSH 层的失败语义差异（文档 vs 源码）

**D** 失败策略表（[`packages/boot/app-boot/README.md#startup-and-reload-failures`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/README.md) 表格）区分：可选条目 vs 必选条目在启动时的表现、后续配置 HMR 的表现、致命（unhandled rejection / uncaught exception）。其中关于 `disabled: !!js` 求值抛错：“Report the evaluation error rather than treating the entry as disabled”。

**F 佐证**：`inactiveEntries()`（[`#L1109-L1152`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L1109-L1152)，具体分支 [`#L1113-L1118`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L1113-L1118)）中 `try { if (entry.disabled) continue } catch (error) { failures.push({ … phase: 'disabled expression failed' }) }`，即求值异常按“条目失败”而非“已禁用”记录。`enabledEntry()`（[`#L507-L514`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L507-L514)）注释 “a throwing `disabled` expression counts as disabled” 用于 `importFailed` 判定，语义与 `inactiveEntries` 不同用途，需分开读。**U**：两者的组合在 HMR 端到端下的最终裁决未运行验证。

---

## 7. 依赖注入与依赖关系

### 7.1 核心模型（cordis）

**F** [`Context`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts#L42-L152)：proxy 化上下文；`extend(meta)`（[`#L101-L109`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts#L101-L109)）创建原型继承的子上下文；`isolate(name, label?)`（[`#L126-L130`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts#L126-L130)）为某服务开独立作用域；`intercept(name, config)`（[`#L147-L151`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/context.ts#L147-L151)）叠加服务 intercept 元数据。

**F** 服务解析经 `ReflectService`（[`vendor/cordis/src/reflect.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/reflect.ts)）；intercept 合并顺序（注入优先、再祖先 intercept，根最近者先）见 [`Service[symbols.resolveIntercept]`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/service.ts#L99-L122)。

### 7.2 依赖驱动加载与卸载

**F** Fiber 生命周期核心在 [`vendor/cordis/src/fiber.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts)：

- `_checkImpl(name)`（[`#L625-L636`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L625-L636)）解析每个注入服务的 impl；check 失败或不存在则删除。
- `_refresh()`（[`#L639-L650`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L639-L650)）用「注入 impl 的 uid 拼接」构造 epoch；缺任一则 INACTIVE。
- `_setEpoch()`（[`#L652-L668`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L652-L668)）在 epoch 变化时触发 `_reload()`（LOADING）或 `_unload()`（UNLOADING）。
- `_unload()`（[`#L734-L768`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L734-L768)）先等所有 dependents 卸载，再逆序跑 disposers；之后释放依赖提供者。

**F 推论**：依赖关系是“服务名 → impl”，加载顺序由服务可用性驱动（provider 先于 consumer），不是由条目行顺序驱动。**D 佐证**：`packages/bundle/base/cordis.patch.yml` 头注释 “Row order carries no load semantics (activation is service-availability driven)”（[`packages/bundle/base/cordis.patch.yml#L10-L11`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/bundle/base/cordis.patch.yml#L10-L11)）。**F 佐证**：`EntryGroup.update()` 对条目用 `Promise.all` 并发 create/remove（[`vendor/loader/src/config/group.ts#L86-L104`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/group.ts#L86-L104)）。**注意**：patch **层**之间的顺序仍有语义（后写者胜，见 §8），不要把“条目行顺序”与“patch 层顺序”混为一谈。

### 7.3 隔离与 intercept（loader 层）

**F** [`vendor/loader/src/config/isolate.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/loader/src/config/isolate.ts)：

- `isolate` 值：`true` → entry-local `LocalRealm`；字符串 label → 共享 `GlobalRealm`（同 label 的条目共享作用域）。
- `loader/patch-context` 事件里重算 isolate 映射、diff 服务实现、替换实现、notify。
- `intercept` 直接 swap 到 entry ctx 的 intercept map。

**D** 官方示例（[`docs/user/develop/framework/service.md#L111-L139`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/docs/user/develop/framework/service.md#L111-L139)）：`cordis.yml` 中用 `isolate: { shell: true }` 让两个 group 各自看到独立的 shell 服务实例。

---

## 8. 配置包含与 patch 叠加（Include）

### 8.1 patch 模型

**F** [`PatchOptions`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/patch.ts#L5-L16)：`id`、`insert`（条目列表）、`name`（断言目标名）、`config`、`group`、`disabled`、`inject`、`intercept`、`isolate` 及任意键。

**F** [`applyPatches(data, patches, warn)`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/patch.ts#L105-L182)：克隆 data；`mount` 建索引；逐 patch：
- `insert`：目标为 group 则追加/填充其 `config`，否则追加到顶层；目标不存在或非 group 则 warn 跳过。
- 非 insert：`id` 必填；目标不存在 → warn；`name` 不匹配 → warn 跳过；`config` 覆盖（若目标是 group 且带 config 数组，先 unmount 旧子条目）。
- 每个被覆盖 key 记录 owner（patch index），后写的 patch 覆盖先写（`overridden.set(key, index)`）。

**F** `PatchIndex`（[`#L72-L93`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/patch.ts#L72-L93)）记录每个条目/键来自 file / patch / embedded，供 reconcile 与 source 定位使用。

### 8.2 journal 与三路 reconcile

**F** [`journal.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/journal.ts)：

- `record(journal, change, parent)`（[`#L73-L89`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/journal.ts#L73-L89)）把 tree-side 变更按条目 id 记录为 upsert/remove，含 parent/position/per-key delta。
- `reconcile(journal, base, theirs, fileOwned)`（[`#L195-L242`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/journal.ts#L195-L242)）做三方合并，**文件总是赢**：冲突 key 从 journal 丢弃并报告（`'modified both in file and at runtime'` 等）。
- `applyJournal()`（[`#L148-L179`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/journal.ts#L148-L179)）把 journal 叠加到数据。

**F** Include `_read()`（[`#L404-L470`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L404-L470)）：读文件 → 内容未变则 return（`#L411`）→ 解析 → 校验顶层数组（`#L438-L444`）与条目为对象（`#L446-L454`）→ `_assignIds`（匿名条目分配稳定 id，`#L456`）→ 若已有 cache 则 `applyPatches` + `reconcile`（冲突打日志，`#L458-L464`）→ 更新 cache → `_scheduleApply()`（`#L466-L469`）。

**F** `_write()`（[`#L472-L549`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L472-L549)）：写前重读，他人已改则置 `dirtyRead/dirtyWrite` 合并后回；journal 快照 swap；`routeJournal` 把 file-owned 变更写回 data、patch-owned 变更路由回 patches；`_writeText` 用临时文件 + rename（[`#L556-L580`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L556-L580)），带 rename 重试与 stale 检测。

**F** DSH 本地补丁 P5 导出 `parseEntryYaml`/`stringifyEntryYaml`/`applyEntryPatches` 供 `--dump-config` 与所有 DSH 读写者共用同一解析器（见 §1.3）。

---

## 9. 配置文件监听与热重载

### 9.1 上游 cordis 的 watch（被 DSH 改掉）

**F** 上游 [`cordiverse/cordis`](https://github.com/cordiverse/cordis/blob/01b396240ce47cf2779c40af9bc445bb748fe112/packages/include/src/index.ts) 的 `Include.Config` **没有** `watch` 字段（只有 `path/initial/patches/enableLogs`，[`#L110-L114`](https://github.com/cordiverse/cordis/blob/01b396240ce47cf2779c40af9bc445bb748fe112/packages/include/src/index.ts#L110-L114)）。自监听不是 Include 自带，而是构造器里 `ctx.inject(['hmr'], (ctx) => { ctx.hmr.watch(this.filename, () => this.refresh()) })`（上游 include [`#L212-L213`](https://github.com/cordiverse/cordis/blob/01b396240ce47cf2779c40af9bc445bb748fe112/packages/include/src/index.ts#L212-L213)）；`watch(path, callback)` 方法由上游 hmr 插件提供（[`packages/hmr/src/index.ts#L214-L235`](https://github.com/cordiverse/cordis/blob/01b396240ce47cf2779c40af9bc445bb748fe112/packages/hmr/src/index.ts#L214-L235)，keyed by absolute path）。

**F** DSH vendored Include **没有** `ctx.inject(['hmr'], …)` 这段自监听注册（DSH include 的 `Include.Config` 同样只有 `path/initial/patches/enableLogs`，[`vendor/include/src/index.ts#L186-L191`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L186-L191)，且构造器内无 `ctx.inject(['hmr'], …)`）。P6 日志说 “The constructor omits upstream's `ctx.hmr.watch(this.filename, () => this.refresh())` registration because neither HMR provider exposes `watch()`”——这与源码一致，不是转录错误。

**F 版本差异（勿混淆）**：`watch(path, callback)` 方法存在于上游 hmr 的 `01b396240…`（include 的 pin），但 DSH vendored hmr 固定在更早的 `ed8a7755c…`，该版本 **没有** `watch(path, callback)` 方法（无 `watchers` map，chokidar 只按 `root`/`ignored` 全局监听）。因此两个 pin 下 “HMR provider 是否提供 `watch()`” 结论不同：`01b396240…` 的上游 hmr 提供，`ed8a7755c…` 的 vendored hmr 不提供。P6 的 “neither HMR provider exposes `watch()`” 是对 DSH 实际装配的两个 HMR provider（vendored `ed8a7755c…` hmr 与自有 `dsh-hmr`）而言。**推论**：DSH 的 Include 自身不监听文件；监听由 DSH 自有 `dsh-hmr` 承担，Include 只暴露 `refresh()`/`flush()`。

### 9.2 Include 的 refresh/flush 语义

**F** [`refresh()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L353-L357)：置 `dirtyRead`、drain、`return this.flush()`。
**F** [`flush()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L337-L350)：处理 pending 读写、重试 pending 写入、仍有未保存变更则 reject（P6 语义）。
**F** `_loop()`（[`#L375-L402`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L375-L402)）：read 半写文件只 warn、停止本轮安全写入；write 失败记录 `persistenceError` 并 error 日志。`stop()`（[`#L317-L331`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/include/src/index.ts#L317-L331)）先 flush 再 `root.stop()`。

### 9.3 vendored cordis-hmr（模块级热替换）

**F** [`vendor/hmr/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts)：

- 要求 `--expose-internals`（否则构造抛错，[`#L77-L80`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts#L77-L80)）。
- watcher `ignoreInitial: true`（[`#L120-L124`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts#L120-L124)）。
- `change` 处理（[`#L129-L154`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts#L129-L154)）：变更文件属于 externals（CLI worker 入口依赖树）→ `loader.exit()` 全量重载；在 ESM loadCache → stash + `partialReload()`；命中某 Include 的 `filename` → `await include.refresh()`（拒绝则 warn、Include 保留运行树）；否则 emit `hmr/change`。
- `partialReload()`（[`#L252-L401`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts#L252-L401)）做 accepted/declined 分类、备份并清 ESM/CJS 缓存、重导入插件入口；失败后**尝试**恢复模块缓存并重挂旧插件。旧 runtime 已被 dispose，恢复过程中的异常只记录，缓存恢复也不撤销旧实例已经产生的副作用，因此不是确定成功的业务回滚。
- Config 类型（[`#L405-L422`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/hmr/src/index.ts#L405-L422)）：`base`/`root`/`ignored`/`debounce`（Schemastery schema，默认 `root: ['.']` 等）。

### 9.4 DSH 自有 dsh-hmr（产品级配置热重载）

**F** [`packages/boot/hmr/src/index.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts) 与 [`watch-config.ts`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/watch-config.ts)：

- `@Inject('loader') @Inject('timer')`（[`#L211-L212`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts#L211-L212)）；静态 Config 与 vendored hmr 兼容（`base`/`root`/`ignored`/`debounce`，[`#L215-L225`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts#L215-L225)）。
- profile 存在时，`watchConfig(manifestPath)` 与对每个 patch 文件（`profile.patchPath`、home `cordis.patch.yml`、`--patch` overlays）`watchConfig(filename, () => refresh(false))`（[`#L384-L414`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts#L384-L414)）。`refresh` 重读 bundle 列表与各 patch 文件，变化才 `reconcileProfile()`。
- 模块 watcher 的 change 处理（[`#L444-L489`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts#L444-L489)）：命中 configPaths 跳过；`package.json` manifest invalidate；externals → `loader.exit()`；ESM cache → stash；命中 Include `filename` → `include.refresh()`。
- `watch-config.ts` 用 chokidar 精确监听单一路径（`awaitWriteFinish: true`，`ignoreInitial: false`），refresh 串行执行（[`watch-config.ts#L38-L109`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/watch-config.ts#L38-L109)）。

**F** `recomposeProfile()`（[`#L323`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L323)）/ `reconcileProfilePatches()`（[`#L338`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L338)）应用完整 patch 列表并判定激活；成功后 emit `app-boot/config-reload`（无 diff，监听者重读 Loader 条目，见 [`#L58`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L58) 事件声明、[`#L426`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L426) emit）。

**D**（[`packages/boot/app-boot/README.md`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/README.md)）：profile 层顺序为 bundle patch（声明顺序）→ profile `cordis.patch.yml` → home `cordis.patch.yml` → `--patch` overlays（后写胜）。shipped `web` 模板开 HMR 实时重载，其他模板仅在启动时应用 patch。HMR 缺省/关闭时改动需重启（Config Editor 保存除外，它应用当前所有 patch/overlay 内容）。

---

## 10. 启动/停止/重载失败与状态语义

### 10.1 Fiber 状态机（cordis core）

**F** [`FiberState`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L177-L184)：`PENDING → LOADING → ACTIVE`，`LOADING → FAILED`，`ACTIVE → UNLOADING → DISPOSED`。`UNLOADING` 后可能再 `_reload()` 回 LOADING（更新/重载时）。

**F** 状态驱动：`_setEpoch`（[`#L652-L668`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L652-L668)）、`_reload`（[`#L703-L732`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L703-L732)）、`_unload`（[`#L734-L768`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L734-L768)）。`await()`（[`#L776-L782`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L776-L782)）等 inertia 结束并重抛启动错误。`update(config, noSave)`（[`#L805-L841`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L805-L841)）解析候选（`resolveConfig` 在 [`#L809`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L809)）、`internal/commit`（持久化通知）、`internal/update` waterfall（可被监听者 veto restart）。

**F** 失败语义：`_reload` catch 记 `_error`、epoch 置 INACTIVE，state 回 FAILED（`_getState` 由 `_error` 判 FAILED，[`#L602-L606`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L602-L606)）；失败的 fiber 只能通过 `update()` 清 `_error` 恢复（P10 + [`#L812`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/vendor/cordis/src/fiber.ts#L812)）。

### 10.2 DSH 启动审计与失败策略

**F** [`requiredStartupEntryIds`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L970-L981) 是 DSH 自有的全局必选条目表：`agent-loop`、`tool-registry-native`、`tool-registry-ptc`、`webserver`、`web-runtime`、`modules`、`connection`、`headless-runner`、`acp`、`sdk-jsonrpc-server`。

**F** [`auditStartupEntries()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L1222-L1237)：收集 `inactiveEntries`（失败/pending/被拒条目）；必选失败或 bootstrap Include 失败 → 抛 `StartupError`（含全部失败插件与 pending 服务分组、required 标记）；仅可选失败 → warn 并继续。

**F** [`installFailLoud()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/src/index.ts#L903-L969)：把 `unhandledRejection`/`uncaughtException` 转为一条 `util.inspect` 诊断 + `exit(1)`（await 可选 release，超时 2s），用于整个进程生命周期。

**D** 失败策略表（[`packages/boot/app-boot/README.md#startup-and-reload-failures`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/app-boot/README.md)）是 DSH 产品语义，关键行：

- 根配置/必选 overlay 缺失、不可读、格式错、含非法条目 → **停止启动**；HMR 期缺失/格式错/非法 live patch 被拒绝且不改运行配置，合法编辑应用。
- 模块导入/模块求值失败、配置 `!!js` 求值失败、同步或异步 `apply()` 失败 → 启动时可选条目 warn 继续、必选条目停止；HMR 期报告错误、保留成功 sibling，合法修正后可激活。**这些行没有承诺已存在条目一定保留旧实例。**
- schema 校验失败 → 启动时可选 warn、必选停止；HMR 期新条目不激活，已存在条目保留旧实例与旧配置，合法修正后应用。文档同时明确：这种候选拒绝**不是 sibling 变更的事务性回滚**。
- `disabled: !!js` 求值失败 → 启动时可选 warn、必选停止；HMR 期报告求值错误而非把它当成 disabled，合法修正后可激活。
- 注入服务缺失 → 启动时可选条目等待并 warn、必选条目停止；HMR 期条目继续等待，provider 出现后可激活。这不是“旧实例保留”条款。
- HTTP 端口绑定失败 → 可选条目 warn、无该 endpoint 继续；必选条目停止启动；HMR 期进程继续但没有该失败 endpoint，修正后可恢复。
- 进程生命周期内的 unhandled rejection / 未捕获异常 → 致命 dispose + exit(1)（不分条目）。

**U**：schema 校验失败时“保留旧实例与旧配置”的端到端行为有 `Fiber.update` 的 `resolveConfig` 抛错路径佐证，但**未运行验证**。**推论**：`Fiber.update` 先 `resolveConfig(config)`，校验失败即抛、不进 `internal/commit`/`internal/update`，故该路径未替换旧实例；不能外推到模块代码替换或其他失败。

**F**：DSH 自有 `dsh-hmr` 的 [`reconcileProfile()`](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/boot/hmr/src/index.ts) 注释明确区分另一类情况：替换插件加载或启动失败时，previous code 可能已不再运行。它也列出只能等重启的 pending module 与 restart reason。因此“配置 HMR”“候选 schema 拒绝”“模块替换失败恢复”必须分别判断。

---

## 11. 证据限制与未执行验证（U）

1. **全程静态阅读，未编译、未运行、未跑任何测试/示例**。所有“行为”结论均为源码+文档推论，不构成行为判定。
2. 未对 vendored 源码与上游 cordis 做逐文件 diff；DSH 与上游的差异以 `vendor/README.md` 的 B/U/P 日志为**一手声明**采纳（该日志本身声称 exhaustive），未独立穷尽校验。
3. 未读取 `vendor/cosmokit`、`vendor/schemastery`、`vendor/timer`、`vendor/element` 等辅助包的完整源码；它们对配置系统是辅助角色（工具函数、schema、timer），本文只采其被引用的接口事实。
4. HMR 的模块替换成功/失败恢复、Include 三路 reconcile 在多进程/并发写下的实际行为**未运行验证**。
5. `docs/rescope.md` 与 `vendor/README.md` 版本号不一致（§1.4）未进一步溯源。
6. “插件行顺序无加载语义”仅以 `EntryGroup.update` 的 `Promise.all` + 文档注释佐证；**未验证**所有路径（如 group 内 isolate 的 `loader/patch-context` 顺序、同 id 冲突）都无顺序依赖。
7. 上游 cordis 主分支 HEAD（本次研究日采到 [`5670d79f941091e5ebb0733f1a16ef406d815ef9`](https://github.com/cordiverse/cordis/commit/5670d79f941091e5ebb0733f1a16ef406d815ef9)，"feat(fs): return the URL itself from EntryRef.toJSON() (#395)"，`packages/include/package.json` 已是 `2.0.0-rc.1`）远新于 DSH vendored 的上游 pin；本文结论只对 DSH vendored 版本成立，不描述上游最新行为。主分支 HEAD 是研究日观察，不是固定历史属性。

---

## 12. Loimi 本地支线：证据状态与开关粒度

本节使用另一组标记，避免与外部支线的 **D（文档声明）** 混淆：**LF**＝当前仓库中可定位的需求或设计事实；**LD**＝由这些资料形成的候选设计；**LU**＝实施前仍未闭合的决策或验证。LF 只证明文档如此规定，不证明产品已经实现。

**LF**：[需求](../requirements.md#L1-L12)、[主设计](../design.md#L1-L25)、[能力矩阵](../capability-matrix.md#L1-L5)和[路线图](../../ROADMAP.md#L1-L18)均把当前状态限定为设计阶段；Loimi 尚无产品代码、编译或运行结果。下文出现的 interface、状态与验收都是设计输入。

### 12.1 默认替代不等于所有可选功能默认开启

**LF（既有文档）**：用户目标是让 Loimi 承担 Landscape、dae、dnsmasq 的相关可观察能力和规范职责，而不是长期并列运行三套 daemon；dnsmasq 的 DNS、DHCP、PXE/iPXE、TFTP、relay/ProxyDHCP 均在替代范围内（[需求](../requirements.md#L24-L50)）。**本轮用户决策（已回流[正式需求](../requirements.md#全能力开关与热重组)）**：默认由 Loimi 完整接管其声明支持的重叠角色，但用户可精确关闭 Loimi 的冲突行为，让外部软件显式承担该角色。

**本轮硬要求**：任意已交付模块和功能的开关都必须支持热重载。这里的最低含义是：用户能在 Loimi 进程持续运行时完成启用、停用和再启用，并得到实际状态；允许新工作切换、停接、排空、受控重建或明确的短暂暂停，但**不得用整个进程重启或 `import_on_boot` 代替热开关**。热重载不等于零中断、在途状态必然可迁移或跨领域原子事务。若某项开关只能 restart/import_on_boot，它就没有满足本轮要求，不能用现有参考实现的限制作为完成豁免。上述要求的正式 interface、状态与验收已另在[运行组合合同](../runtime-composition.md)展开；本报告保留研究证据与推导过程。

这里必须分开两种“默认”：

- **默认所有权**：已声明支持且需要该角色时，Loimi 是默认 provider；失败应显式报告，不静默启动 dnsmasq 等备用 daemon。
- **功能默认状态**：DNSSEC、TLS 终结、EDNS 元数据注入等可选能力仍按各自安全与协议语义决定默认是否开启。例如 DNSSEC 是“可交付的可选运行职能”，不是默认开启承诺；EDNS 客户端元数据改写默认全关（[能力矩阵](../capability-matrix.md#L174-L178)、[DNS 设计](../models/dns/design.md#L185-L232)）。

### 12.2 开关应落在能力合同上，而非任意源码文件上

下表是**候选配置/验收粒度**，不是冻结的 crate、进程或 schema。一个部署 module 可以拥有多项能力；一个能力也可由静态实现或动态插件提供。

| 能力族 | 可分别开关/配置的代表能力 | 关键依赖或外部资源 | 停用时必须保留的语义 |
| --- | --- | --- | --- |
| 网络配置与链路 | WAN/LAN、bridge/VLAN、地址与接口角色 | 接口存在期、地址、路由、sysctl 等具名资源 | 不把链路停用扩大成无关 DNS、业务或诊断状态删除 |
| DHCP 地址与启动 | 租约/静态登记/options、DHCPv4/v6、RA、PXE/iPXE 判定、relay、ProxyDHCP | 地址分配 owner、接口、UDP 67/68/4011 等；启动资料引用 | relay、地址 server 与 ProxyDHCP 不因同属 DHCP 就隐式共同启停；互斥角色须显式拒绝或选择 |
| 启动资料交付 | TFTP、HTTP boot、artifact 发布 | UDP 69/HTTP listener、文件/资料版本、可选出口 | 地址应答、资料发布、资料交付、客户端实际启动分账；关闭 TFTP 不得伪称 HTTP 也不可用 |
| DNS | 转发/cache/listener、规则/redirect、本地名/mDNS、权威/AXFR、DNSSEC、EDNS 改写 | 监听面、视图、上游、目录来源、信任锚、网络投影 consumer | 权威与转发不共享 CacheIdentity；DNSSEC 不是布尔运行状态；关闭某 listener/职能不得伪造其他来源的否定答案 |
| 转发与透明接管 | 网络规则、NAT/FW、TC/XDP/cgroup 附着、TPROXY、可选 offload | eBPF maps/hooks、mark/route/namespace、回程与安装代 | 关闭接管不等于删除基础网关；无法安全退休旧内核代时必须报告，不能只释放用户态对象 |
| 出站运输 | 节点、订阅、组、健康、传输协议、亲和 | 协议实现、远端依赖、DNS/网络约束 | 显式要求代理而出口不可用时应拒绝/报错，不静默降级 direct；显式 direct 不依赖代理池 |
| 协议与应用 | 各协议 parser/handler、HTTP、其他 TCP/UDP 协议、应用业务插件、可选 TLS/DTLS/QUIC | 对应承载、协议状态机、业务存储、Around 动态 adapter（仅动态路径） | 未选应用处理的流量按网络规则继续；无 HTTP/TLS/Around 仍可验收静态协议和基础网关 |
| 管理与支撑 | UI/CLI/HTTP/MCP adapter、诊断录制、智能协作 | 认证、各领域 typed interface、诊断预算 | 关闭某 adapter 不改变领域规则；诊断不得反向拥有业务生命周期 |

依据：module 边界见[主设计](../design.md#L31-L50)，DHCP 结果分离见[需求](../requirements.md#L16-L22)，DNS 职能见[能力矩阵](../capability-matrix.md#L47-L52)，协议/应用独立性见[主设计](../design.md#L99-L101)。这些行是能力盘点入口，不是完整 leaf 清单；实现前仍须逐项映射固定能力 ID。

### 12.3 三个需求库来源都必须进入默认替代范围

**LF**：固定参考版本为 Landscape `22ae6ad93c1e3bfa40c1dd4be9b25d49cbfbbcd1`、dae `460cec77f4365abfd9ea6fae04b66466dd4861cb`、dnsmasq `cf08eeee12b0f76a1259736c7795bfae82e08d2c`。现有[三方对账](./three-way-reconciliation.md#L1-L18)已按“生产者、消费者、资源、合同”比较它们，而非把三份配置直接拼接。下表把该证据进一步映射到本轮“Loimi 默认替代、用户可热停用”的要求；它不是新的完成声明。

| 能力/角色 | Landscape 提供的参照 | dae 提供的参照 | dnsmasq 提供的参照 | Loimi 默认 owner 与外部保留条件 |
| --- | --- | --- | --- | --- |
| 链路、WAN/LAN、PD/RA、NAT/FW | 接口/zone、WAN link、IPv4/v6、PD/RA、NAT、firewall、MSS 与生命周期 | 使用网络环境，但不是完整网关管理参照 | DHCPv6/RA 配置面是补充 | Loimi 网络/IPv6/NAT owner 默认承担；保留 Landscape 这些角色时，Loimi 停用同作用域的 link/service/NAT/FW writer，而非只停 UI |
| 透明接管、出口与回程 | eBPF 路由、VLAN/TProxy、mark、容器交接 | TC/TCX/cgroup、netns、DNS 截获、节点/组/健康、direct/proxy/drop、回程 | 无同形透明代理；其 listener/ipset/nftset 仍共享宿主资源 | Loimi 转发/出口 owner 默认承担；保留 dae 时，Loimi 必须关闭同作用域捕获、出口规则、DNS 截获及重叠 mark/NAT writer |
| DHCPv4 地址服务 | enrolled-device、per-MAC 配置与地址服务 | 无 DHCP server 专门实现证据，但其数据面可影响 DHCP 包 | client-id/MAC/hostname/tag、动态/静态租约与持久化 | Loimi AddressService 默认唯一分配 owner；保留任一外部 server 时关闭 Loimi 同广播域分配、应答和租约写入，设备目录可继续作为只读输入 |
| Boot options、PXE/iPXE、ProxyDHCP | 66/67/43 等配置参照，无完整 PXE/4011 证据 | 无专门启动服务证据，通用代理不能替代 BootDecision | 三档 option、PXE menu、ProxyDHCP、4011、通用 iPXE 匹配 | Loimi Boot Coordination 默认承担；保留 dnsmasq Proxy/PXE 时，Loimi 关闭对应 listener/claim，且不得让外部另行抢 AddressService |
| Relay / split-relay | option 82 可编码不等于 relay | 透明代理不等于 DHCP relay | giaddr、split、option 82、v6 relay | Loimi Relay owner 默认承担；外部 relay 与同接口 Loimi server 不得隐式叠加，须显式选择 client/server-facing 角色 |
| TFTP / HTTP boot | 无完整 TFTP/HTTP boot server 证据 | 无完整交付 server 证据 | 内置只读 TFTP；HTTP URL 只是指针，不是 HTTP 文件服务 | Loimi 默认提供 TFTP 和新增 HTTP Boot；保留外部 TFTP 时移交 69、传输状态和 boot 引用，不能只关 socket |
| DNS 全角色 | 隔离 view/cache、local、DoH、加密上游 | routing 关联、as-is/upstream scope、stale、加密上游、可选 listener/透明截获 | 转发/cache、本地名、权威/AXFR、可选 DNSSEC | Loimi DNS owner 默认承担；保留任何外部 DNS 角色时，同时处理其 listener、Loimi listener、透明捕获、RA/DHCP 通告和投影 consumer |
| DNS→网络投影 | per-flow `(IP,mark,priority)` | cache owner→`{routing slot,IP}` bitmap | ipset/nftset 是另一消费者 | Loimi DNS 发布贡献、网络 owner 安装投影；保留外部投影时关闭 Loimi 同域 writer，三种 key/撤销/失败合同不得直接共写 |
| listener 与内核资源 | map space、TC/XDP、DNS/DHCP/DoH 等 socket | TC/TCX、cgroup、netns/link、DNS listener 与 port-53 捕获分离 | 53、67、4011、69、DHCPv6/RA 等资源 | Loimi 资源协调默认按 namespace/interface incarnation/AF/bind tuple/role 裁决；`SO_REUSE*` 或 bind 成功不证明角色可竞争 |
| 管理与配置 | UI/API/CLI、配置/备份及运维入口 | CLI/API、配置 include/reload 与操作记录 | 配置文件与信号/辅助文件更新 | Loimi 管理装配提供统一 typed plan/CAS/receipt；三个来源的管理面是迁移输入，不成为对同一资源的第二隐式控制面 |

证据入口：三方对账 [R01–R08](./three-way-reconciliation.md#L20-L30) 覆盖地址、启动、交付、relay 与 IPv6，[R09–R12](./three-way-reconciliation.md#L30-L33) 覆盖 DNS、投影、listener 与数据面，[归属判定](./three-way-reconciliation.md#L82-L104)解释为何不能简单相加。Landscape 更完整的网关/管理面盘点见[本地网络基线](./local-network-baseline.md#L79-L90)，dae 的出口和协议范围见[dae 研究](./dae.md#L13-L49)。每一项仍须回到固定能力 ID 的 leaf 总账验收，不能用这张汇总表宣称替代已完成。

### 12.4 两两及三方冲突不能被“只保留 dnsmasq”覆盖

**LF/LD**：三方对账已经给出以下不同层次的冲突证据；它们决定外部保留时需要关闭什么，而不是给用户现场直接定因：

| 组合 | 必须处理的冲突/协作 | 证据等级与限制 |
| --- | --- | --- |
| Landscape × dnsmasq | DHCPv4 地址分配、DNS listener、DHCPv6/RA；同广播域只能有一个地址分配 owner，即使两个 socket 都 bind 成功 | S01/S02 是源码证实的竞争机制；实际双 OFFER、NAK+ACK 或无回复仍需同 xid 抓包 |
| dae × dnsmasq | dae 的 port-53 透明捕获可绕开/接管发往 dnsmasq socket 的查询；通用 route/drop 还可能影响 DHCP、4011、TFTP/HTTP boot | S05/S06 证实机制；H01/H02 仍是待复现假说，不能宣称用户现场已因此失败 |
| Landscape × dae | TC/TCX 顺序与终止动作、XDP 清理、mark 位布局、NAT/回程、DNS 投影合同；不能串联两个不兼容 TProxy ABI | S03 证实投影合同不等价；H03/F02 需要真实 namespace、attach、mark/mask、return-path 证据 |
| 三者共同 | DNS 答案可能分别进入 per-flow mark、slot/IP bitmap 与 ipset/nftset；启动链同时跨 listener、捕获、artifact 与回程 | 必须由 Loimi 显式翻译和协调；直接共写或同时启用不是功能相加，部署结论需 F01–F05 的现场证据 |

证据分级详见[源码证实项](./three-way-reconciliation.md#L48-L61)、[假说](./three-way-reconciliation.md#L63-L70)和[现场证据要求](./three-way-reconciliation.md#L72-L80)。本报告不把任何一项写成已观察到的生产事故。

## 13. Loimi 依赖与禁用后果

### 13.1 数据交接图不是强制加载链

**LF**：现有设计明确说网络接管→入口→协议→应用只是可选运行路径，扩展运行时只向动态 adapter 提供注册项与存活引用（[主设计](../design.md#L70-L103)）。因此：

- 禁用 TLS 不应禁用明文 HTTP 或其他协议；禁用 HTTP 不应影响非 HTTP TCP/UDP。
- 禁用动态扩展不应删除静态 Rust handler；禁用 Around 也不等于卸载所有协议。
- 禁用应用处理不应关闭管理 HTTP、DoH 或反向代理；这些名称中的“HTTP”不意味着同一业务模块。
- 禁用 DNS 路由投影 consumer 不等于停止 DNS producer；反过来，DNS producer 缺失时网络侧必须撤销/标缺相应贡献，而不是保留为永久事实。

### 13.2 必须进入依赖图的边

**LD**：实现前的依赖模型至少要包含以下类型，不能只记录“插件 A 依赖插件 B”：

| 依赖边 | 具体关系 | 禁用/失败后果 |
| --- | --- | --- |
| 服务/接口依赖 | consumer 需要某 owner 的 typed interface；Around 另有 artifact、Slot 与精确运行代依赖 | 必需提供者缺失则拒绝或等待；可选能力缺失须标 absent，不能拿 `GlobalContext` 猜取 |
| 资源依赖 | listener、端口、接口、hook、map、route、namespace 与文件对象 | prepare/reconcile 检测冲突；不得由普通 module 擅删外部对象 |
| 数据/证据依赖 | DHCP 租约名→DNS Local；DNS 答案→网络投影；DNS 服务地址→RA RDNSS；启动资料→交付 adapter | 来源撤销要传播到对应投影；投影失败与生产者自身结果分报 |
| 工作单位依赖 | 连接、association、Exchange、callback、任务持有所需处理快照和 lease | 停用先停新工作，再按合同排空/取消；不能任意切换在途解释器 |
| 外部角色依赖 | 显式选择由 dnsmasq 或其他 daemon 提供 DNS/DHCP/TFTP 等角色 | Loimi 必须释放/不占用对应资源，并停用会截获或改写该角色流量的行为；外部结果不能伪报为 Loimi 效果 |

**LF**：四条现有组合路径已经给出部分具体边：DHCP 启动协调↔资源协调、DNS→网络投影、本地名↔租约、启动交付×出口（[模型关系](../model-map.md#L79-L116)）；DNS 与 RA/DHCP 的四条耦合也必须改成显式合同而非共享内部状态（[DNS 设计](../models/dns/design.md#L311-L322)）。

### 13.3 “禁用”不是一个单一结果

**LD**：每次停用至少分别报告：

1. 配置是否已保存为 disabled；
2. 是否已停止接纳新工作；
3. 已接纳工作继续、完成、取消还是失败；
4. listener/内核/外部资源是否已释放或仍由旧代持有；
5. 依赖它的 consumer 是已切换、降级、拒绝还是等待；
6. 若任一步失败，当前实际状态与恢复入口是什么。

这样可同时表达“用户意图已持久化，但旧连接尚未排空”和“新模块已加载，但某协议计划尚未发布”。这也符合现有管理模型把 persisted、applied、unknown、needs_recovery 分报的要求（[管理设计](../models/management/design.md#L80-L89)）。

## 14. 外部软件协作与冲突：Loimi 优先的可逆接管

### 14.1 默认路径

**LD**：默认安装/启用某角色时，由 Loimi 拥有该角色的配置、执行和观察责任，适用于 Landscape、dae、dnsmasq 的全部已纳入重叠能力，而不是只针对 dnsmasq。它应先 `observe` 外部资源，再 `prepare` 接管计划；存在未声明的外国 writer、端口占用或角色互斥时，明确失败，不静默并行写入，也不自动把任意外部 daemon 当 fallback。资源协调只清理自己拥有的对象（[主设计](../design.md#L136-L152)）。

### 14.2 用户选择保留 Landscape、dae、dnsmasq 的全部或部分角色时

用户关闭的不是一个抽象“兼容模式”，而是 Loimi 的具体冲突行为。例如：

- 保留 **Landscape** 的链路、网关、NAT/FW、DNS 或 DHCP 角色时，Loimi 关闭同作用域的对应服务与 writer；保留其 UI/API 不等于已完成角色移交。Loimi 的 dae 来源能力或应用插件只有在另有兼容入口、资源与回程合同时才可继续，不能借“管理面已统一”绕开数据面冲突。
- 保留 **dae** 的透明接管、出口、DNS 截获或投影时，Loimi 关闭同作用域的捕获、规则、投影 writer 和重叠网络副作用；不得把 Loimi 与 dae 的 TProxy 串接当默认协作。Loimi 网关/DNS 能否保留，须按实际 listener、捕获、NAT 和回程逐角色验证。
- 保留 **dnsmasq** 时，可以只选择其 DNS、DHCP、ProxyDHCP、relay 或 TFTP 中的一部分；Loimi 只停用对应冲突角色及其派生配置，不无差别关闭无关能力。
- 外部 dnsmasq 承担 DNS 时，须关闭相应 Loimi DNS listener/应答职责，并检查透明 DNS 截获、路由投影和 RA/DHCP 通告是否仍把客户端导向 Loimi。
- 外部承担 DHCP 地址服务时，须关闭同作用域的 Loimi 地址分配和 listener；ProxyDHCP 能否保留要按“只提供启动信息、不拥有租约”单独判断，relay 与 server 不得在同接口隐式争抢。
- 外部承担 TFTP 时，须移交 UDP 69 及相关启动资料引用；只关 socket 而继续发布指向 Loimi TFTP 的 boot 配置并不是完整交接。
- 外部网络软件继续管理 TC hook、mark、route 或 NAT 时，须停用/重规划 Loimi 对应 writer；仅改用不同 priority 或名称不能证明无冲突。

**LD**：这些交接需要“角色 owner + 资源 claim + 配置引用 + 数据路径”四项一起核对。外部 adapter 可以翻译状态和命令，但外部 daemon 不被冒充为 Loimi 的 Rust 实现；已有租约、缓存、NAT、客户端配置能否迁移也必须单独证明，不能假设 dnsmasq 能读取 Loimi 状态。

### 14.3 外部 provider 的就绪与交接合同

**LD**：选择外部 provider 不会让它自动接管。实现前须区分两种管理模式：

- **用户自行管理**：用户或外部服务管理器负责 daemon 配置、启动、停止和升级；Loimi 只观察声明的外部前置条件与实际资源，不擅自向 dnsmasq 发命令。操作 receipt 应列出需要用户完成的外部步骤及 Loimi 已观察到的证据。
- **Loimi adapter 管理**：显式授权的 adapter 拥有约定的配置写入和进程/reload 操作，返回外部配置 revision、进程/operation 身份和实际 listener/健康观察；它不能把“进程已启动”当成相应角色已就绪。

两种模式都需要一份交接计划：确认期望 owner 和作用域；观察双方当前资源；校验外部配置与依赖；尽可能在不争用资源的情况下准备外部候选；按资源独占性决定先启动观察还是先停接/释放；停止 Loimi 相应新工作并处理在途工作；只释放 Loimi 拥有的资源；在外部实际就绪后报告 applied。非独占能力可在外部就绪后再撤 Loimi，独占端口则可能需要暂停服务窗口，不能套用同一顺序。

若外部启动失败、Loimi 释放失败或双方状态未知，receipt 必须保留已完成步骤、当前服务中断范围和 `needs_recovery` 恢复入口。只有旧 Loimi 实例、配置与资源仍可合法复用时才可尝试恢复；不能把“旧配置还在”当成可回滚证明。外部 adapter 管理的停止/重启也应与 Loimi 的启停操作串行化，避免两个 writer 同时交接同一角色。

### 14.4 dnsmasq 的 reload 反例

**LF**：dnsmasq 的 SIGHUP 会清缓存并重读 hosts/ethers/附加 hosts 等，但**不重读主配置文件**；`--servers-file` 是另行说明的例外（[DNS 设计](../models/dns/design.md#L221-L221)）。这说明“支持 SIGHUP/reload”不足以回答某字段是否会运行生效。Loimi 不应复制这种含混的单一 reload 按钮，而应显示变更来源、受影响能力、应用模式和每步结果。

## 15. DSH/cordis 机制到 Loimi 的可移植性

| 外部机制 | 可借鉴的设计原则 | Loimi 中不能直接照搬的部分 |
| --- | --- | --- |
| 稳定 entry id、`name/config/disabled` 分离 | 用户意图、对象身份和运行参数分开；嵌套 group 可继承禁用意图 | Loimi 的 id 应映射到具名能力/owner，而不是把任意模块路径当稳定产品合同 |
| `inject`、provider/consumer 与依赖驱动激活 | 在配置应用前解析依赖，停用 provider 时处理 dependents，不用列表顺序冒充 DAG | cordis 服务名和 Context 不能替代 Loimi 的 typed 领域合同、Around artifact/Slot 闭包或资源依赖 |
| Include + 有序 patch 层 + 来源索引 | 组合视图保留来源、覆盖关系和有效值；支持基础配置与用户 overlay | 不采用“后写者总是可以覆盖任意字段”代替 owner 校验；Loimi 需要 expected revision、秘密处理和冲突诊断 |
| watcher 与 Include `refresh()` 分离 | 文件检测、读取/解析、配置重组、运行应用是可独立失败的阶段 | 文件通知不是持久化或应用成功；还要处理重复/丢失事件、半写文件、并发编辑与重启对账 |
| schema 校验、启动审计、required/optional 条目 | 在副作用前做候选校验；按能力声明必选组合和可接受降级 | “required”须来自 Loimi 的用例与依赖，不复制 DSH 的全局条目表；校验通过不证明端口、eBPF、远端或业务迁移成功 |
| Fiber 状态机与 dependents 先卸载 | 状态显式化，卸载顺序和失败可见 | Loimi 还需独立的 candidate、consumer admission、在途工作、资源回收和业务恢复状态，不能只用一个 Fiber 状态概括 |
| schema 候选拒绝与 HMR 失败恢复 | 非破坏候选失败时尽量继续旧运行代；模块恢复与配置校验分别报告 | DSH 也只对特定 schema 路径明确保留旧实例，模块替换可能已停旧代码；已抢占独占资源或完成不可逆迁移后更不能承诺恢复；Around 当前 reload 不能原样称为安全热替换 |
| `disabled: !!js` 动态表达式 | 开关可依赖明确上下文，而不是只有静态布尔 | 不把 `new Function/eval` 移植为默认配置能力；若确有动态条件，优先使用 typed、可校验、可诊断的输入与表达式 |
| `isolate`/`intercept` | 显式表达服务实例作用域与替代关系 | 它不是 native 内存/崩溃沙箱，也不替代 Around 签名、ABI、lease 和延迟回收 |
| vendored `cordis-plugin-hmr` | 模块缓存、重导入与回滚是需要专门证据的另一条路径 | Node ESM/CJS 缓存语义不适用于 Rust 动态库；Loimi 动态路径必须走 Around 的 prepare/publish/retire 与协议计划发布 |

**LD**：可复用的是配置系统的分层与可观察性，不是 Node.js 运行时。Loimi 仍遵守全 Rust、Around 上游优先、各模型自治和显式用例组合（[插件合同](../plugin-design.md#L9-L43)、[ADR 0004](../adr/0004-separate-models-explicit-composition.md)）。

## 16. Loimi 热重载应有的完整链路

**LD**：以下是**非破坏候选可并存主路径**；它适用于新旧候选能够同时准备、旧资源无需先移交的变更。一个变更只有经过适用阶段并留下结果，才可称为相应范围的“热应用完成”：

1. **观察来源**：文件/API/CLI/UI 产生变更；记录来源与 revision，去重并处理乱序/丢失。
2. **组合候选**：解析基础配置与 overlay，保留每项来源和有效值；不得把 masked secret 当真实值保存。
3. **领域校验与依赖求解**：owner 校验 schema/语义，解析 provider、资源、外部角色和工作单位依赖。模块/功能的启停必须给出运行中可执行的 `live/new_work/pause_drain/handoff` 等具体路径；`restart/import_on_boot` 不是合格的热开关结果。
4. **无副作用计划**：网络资源先做 observe/prepare；远端动作、内核写入和业务副作用不得藏进 validate。Around `prepare` 是例外地可能产生受控 native 资源的阶段，不能把它误称纯函数。
5. **持久化与操作账本**：保存用户意图和 operation id；持久化成功只报告 persisted，不提前报告 applied。
6. **准备并发布运行候选**：构造独立 candidate，复核 expected revisions；各自 owner 发布，不伪造跨网络、DNS、Around、业务库的总事务。
7. **切换新工作准入**：新连接/association/message/Exchange 按协议规定选择新快照；配置重载不能任意重解释在途字节。
8. **旧工作退场**：先停新接纳和后台生产，再等待/取消已接纳工作；已发送内容、远端请求和业务写入不可撤回。
9. **资源回收与观察**：最后按依赖顺序释放 listener、旧扩展代、内核对象和外部 claim；用户态 lease 归零不证明内核已静默，取消也不证明 native 调用已退出。

依据：[管理计划/执行/查询](../models/management/design.md#L70-L89)、[网络与扩展生命周期](../design.md#L136-L172)、[协议快照约束](../model-map.md#L120-L141)。

### 16.1 独占资源与不可逆迁移使用另一条路径

同一 listener、端口、独占内核对象或业务 schema 不允许新旧候选并存时，不能执行上述“先发布候选、最后释放旧资源”的顺序。候选路径应先完成可非破坏的校验和准备，然后按 owner 合同执行：

1. 停止受影响范围的新工作接纳，记录暂停范围和不可逆点；
2. 排空或按明确策略取消旧工作，确认后台生产者与 callback 的停点；
3. 退休/移交旧 listener、内核对象或存储所有权；
4. 发布并启动候选，观察实际 listener、协议与依赖就绪；
5. 恢复新工作接纳，报告暂停窗口、实际效果和遗留恢复事项。

任一阶段失败都保留真实状态；若旧资源已经退役、外部副作用已发生或迁移不可逆，则报告 paused/unknown/needs_recovery，而不是自动沿旧指针恢复。具体顺序仍由资源和业务 owner 决定，不能把这个候选顺序升格为全产品统一事务。

### 16.2 热开关不统一承诺“无损”或“瞬时”

以下限制约束的是在途连续性、状态迁移与失败恢复，**不把热启停降为可选项**。实现必须选择可证明的热切换路径，并如实报告暂停、降级或恢复状态。

- 已接手 TLS 握手后的失败不能保证同一连接无损回到 relay；TLS 范围更新也不能原地翻转在途模式。
- 有状态 parser 不能按任意 chunk/数据报换版；合法 STARTTLS/HTTP Upgrade 只能由协议状态机在指定点交接。
- 独占 listener、schema 迁移或不可逆业务 handoff 失败后，旧指针仍存在不证明旧业务可继续。
- dae 参考中部分管理配置需 restart、部分接口 role 变化需 cold start；双 routing slot 未退役时不能继续 staging（[主设计](../design.md#L149-L152)）。这些是技术约束和反例，不是 Loimi 开关的完成豁免；Loimi 必须通过模块级停接、排空、重建或其他可验证路径满足热启停，而不能预先把这些限制抹掉或原样接受。
- 配置已保存、远端结果未知、操作记录重启后过期、旧 native 任务不退出等情况必须保留 unknown/needs_recovery，而非显示统一成功或失败。

## 17. 实施前的决策与验证清单

本轮不冻结配置语法或 Rust trait。进入实现前应按以下顺序闭合：

1. **能力总账**：把固定能力 ID 映射到实际 owner、配置项、provider/consumer、资源 claim 和外部角色；区分模块开关、运行职能、策略与兼容选项。
2. **默认与冲突矩阵**：逐项记录 Loimi 默认是否接管、可并存的外部角色、必须互斥的资源、用户关闭后的数据路径和恢复方式；默认失败不自动 fallback。
3. **依赖 DAG 与反向依赖**：覆盖服务、artifact/Slot、数据贡献、资源、工作单位和外部 provider；定义环、缺 provider、共享 provider 与停用竞争。
4. **每能力热启停合同**：明确 live、new_work、pause_drain、handoff 的路径，及缓存/NAT/租约/连接/业务状态的保留、迁移或失效规则。若只能 restart/import_on_boot，就登记为未满足本轮要求的实现缺口；不得把它保留为最终开关方案。
5. **配置组合合同**：选择格式、来源优先级、稳定 id、秘密处理、CAS、并发写与 watcher 开关；不得从 cordis 直接继承任意 JS 求值。
6. **操作与恢复**：持久化、运行效果、补偿和 unknown 分报；同 operation key 重查而非盲重放，跨重启对账实际资源。
7. **Around 与协议探针**：验证签名/ABI、共享依赖、consumer 停接、callback/任务排空、无法退出时保活，以及动态发布和协议计划发布的独立失败。
8. **外部接管实验**：分别在隔离环境覆盖 Loimi↔Landscape、Loimi↔dae、Loimi↔dnsmasq 及必要的三方组合，而不只测 dnsmasq；包含 Landscape 的网关/NAT/DNS/DHCP、dae 的捕获/出口/DNS/投影、dnsmasq 的 DNS/DHCP/TFTP 等代表角色。分别测用户自行管理与 adapter 管理，核对外部配置 revision、进程/端口实际就绪、hook/mark/NAT/回程、独占资源暂停窗口、外国进程抢占、relay/ProxyDHCP 并存、透明 DNS 与路由投影，以及交接中途失败后的实际状态和恢复。
9. **失败注入**：候选非法、保存成功但 apply 失败、补偿失败、watcher 重复/丢事件、在途工作未排空、重启后 operation unknown、外部副作用已发生但响应丢失。

最小验收应逐项执行“启用→停用→再启用”，证明 Loimi 进程持续运行、effective 状态与实际资源随操作变化；同时证明：关闭可选应用处理不影响网关；保留 Landscape、dae 或 dnsmasq 的任一选定角色时，Loimi 对应冲突服务和隐藏 writer 均已停用，外部角色可独立承担；停用共享 provider 不会误删其他 consumer；非法候选不破坏非破坏旧计划；旧连接、NAT、租约和业务状态均按各自合同处理。只能 restart/import_on_boot 的能力开关判为不合格，而不是改报成功后豁免。

## 18. 总结

DSH/cordis 证明了一种有价值的配置组织方式：稳定条目、显式禁用、依赖驱动生命周期、分层 patch、独立 watcher、候选校验和失败审计。但它并没有替 Loimi 解决 Rust 动态库、内核资源、协议在途状态、外部 daemon 接管或不可逆业务迁移。

因此 Loimi 的合理方向是：**统一管理入口，能力 owner 分责；默认 Loimi 接管，用户可精确停用并选择外部 provider；配置组合与运行应用分层；依赖、资源、工作单位和恢复结果全部显式。**“任意模块和功能可开关”必须落实为所有已交付能力都有可解释、可在进程运行中执行的启停合同；热重载是硬要求，但承诺的是可验证的运行中切换，而不是任意变更都瞬时、无损、全局原子地生效。
