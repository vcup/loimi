# Rust 中文排序与国际化实现研究

**研究日期**：2026-12-05
**研究问题**：`framework-cross-review.md` §4.2.3 指出的硬缺口——S-11.4 要求中文按拼音排序，`ui-tech-feasibility.md` 把 collation 划给 Rust/WASM 层，但**没有任何 Rust 实现被点名**。本文补上这次评估。
**上游文档**：[`design-framework.md`](../ui/design-framework.md) §3.11（S-11.1–S-11.6）、[`ui-tech-feasibility.md`](./ui-tech-feasibility.md)（T14 格式化层、§三.1 组件缺口矩阵、§3.4 构建产物体积）、[`framework-cross-review.md`](../ui/framework-cross-review.md) §4.2.3 与 §5.1 第 11 项。

**证据等级**：`[P]` 一手已验证（本文实际执行的编译、运行、datagen 生成、wasm 构建与体积测量、crates.io/GitHub API、官方文档、CLDR 源文件）· `[S]` 二手 · `[NV]` 未验证 · `[估]` 工程量估算。

**本文实际执行过的验证**（区别于引用）：

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| `icu_collator` 是否真做拼音排序 | 本机 `cargo` 编译 `icu_collator 2.4.1`，对 24 个声母锚点字、声调组、多音字实测 | **是**。`zh` 默认 = pinyin；`妈麻马骂` 按 1/2/3/4 声输出；`阿八擦搭…中` 声母序全对 [P] |
| ICU4X 与浏览器顺序是否一致 | 同一 3755 字 GB2312 一级字表，Rust ICU4X（CLDR 49）与 Node 26 Intl.Collator（ICU 78.3 / CLDR 48）各自排序后逐对比较 | 逐对逆序 **2170 / 7,048,135 = 0.031%**；根因是 CLDR 48→49 对 `啦/哇/匙` 三个字的声调归组变更，**不是实现缺陷** [P] |
| CLDR 版本变更的定位 | 抓取 CLDR release-48 与 main（49）的 `zh.xml`，比对同一字所在音节组 | CLDR48：`啦→la`、`哇→wa`、`匙→shi`；CLDR49：`啦→lā`、`哇→wā`、`匙→chí`。**逐字对上** [P] |
| WASM 体积 | `rustup target add wasm32-unknown-unknown`，`opt-level="z"` + `lto` + `codegen-units=1` + `panic=abort` + `strip`，实测产物 | 见 §1.3 表。`icu_collator` 全 locale compiled_data **1229 KB raw / 330 KB brotli**；zh-only baked **761 KB / 242 KB brotli**；`pinyin` crate **493 KB / 108 KB brotli** [P] |
| 体积是否真能用 | Node 加载产出的 `.wasm` 并调用导出函数 | 三个变体均加载成功，`compare("张","李")=1`、`("李","张")=-1`，排序正确 [P] |
| ICU4X locale 别名解析 | `zh`/`zh-Hans`/`zh-CN`/`zh-SG`/`zh-Hant`/`zh-TW`/`zh-HK`/`zh-MO`/`yue`/`yue-CN` 逐个构造 collator 比对顺序 | 与浏览器**逐条一致**：Hans/CN/SG→pinyin，Hant/TW/HK/MO→stroke，yue→stroke，yue-CN→pinyin [P] |
| ICU4X 其它 i18n 组件 | 编译 `icu 2.4.0` 实测 `icu_decimal`/`icu_plurals`/`icu_datetime` 对 `zh` | 全部可用且输出正确，见 §1.2 [P] |
| 数据体积归因 | `icu4x-datagen 2.4.0` 按 marker 逐项生成 blob 并测量 | root 134 KB→gzip 51 KB；zh tailoring 449 KB→gzip 201 KB；decimal/plural/datetime 各 <20 KB，见 §1.3 [P] |
| 性能基准 | 1M 行中文短串生成，release 原生 x86_64 实测 | 单次 compare ~122 ns（3 次运行 121.5–123.5 ns）；100k 行全排序 166–168 ms；1M 行流式取最大 89–92 ms；100k 行 sort-key 建键+排序 32–33 ms [P] |
| `pinyin` crate 的拼音质量 | 对 `重庆`/`银行`/`行长`/`厦门`/`单于` 等词实测；再对同一 3755 字表与 ICU4X 顺序做 Kendall τ | **不做词级多音字消歧**：`重庆→zhong qing`、`银行→yin xing`、`厦门→sha men`。Kendall **τ=0.995**，成对逆序 0.25%；**20 个字（0.53%）的读音与 ICU4X 分组不符**（如 `椎`、`匙`、`埔`、`辗`、`仔`、`拓`）[P] |

---

## 结论摘要

**结论先行：collation 必须放在 Rust 后端（方案 B 主力 + 方案 C 辅助），不放在浏览器。ICU4X 完全支持真正的中文拼音排序——它不是「只有 und 根 locale 排序」，S-11.4 可以在纯 Rust 侧满足。真正的冲突不在「Rust 能不能做」，而在于「同一批数据不能有两个排序器」。**

六条决定性事实：

1. **ICU4X 真的做拼音排序。** `icu_collator 2.4.1` 对 `zh` 给出 CLDR 拼音序：声母 `阿八擦搭鹅发噶哈鸡喀拉妈拿哦怕期然撒他挖西压杂中` 完全按键名字典序排列 [P]；声调 `妈麻马骂` 按 1/2/3/4 声排列 [P]；`zh` 的默认 collation 在 CLDR 源文件里就是 `pinyin`（`common/collation/zh.xml` 的 `<defaultCollation>pinyin</defaultCollation>`）[P]。`zh-Hant` 默认 `stroke`，与浏览器一致 [P]。**「ICU4X 不支持中文拼音」这个假设是错的**；此前两份研究把它划给 Rust 却不敢点名，是评估缺失，不是能力缺失。

2. **S-11.4 与「全 Rust」不冲突。** 唯一会冲突的是**在两层各排一次**：ICU4X（CLDR 49）与浏览器 `Intl.Collator`（Chrome/Node 用它自带的 ICU，本次实测 CLDR 48）在 3755 个常用字上逐对逆序 0.031%（7,048,135 对里 2,170 对）[P]，根因是 CLDR 48→49 把 `啦/哇/匙` 三个字的声调归组改了 [P]。这个量级不会让整页乱序，但**足以让分页边界上的行重复或丢失**。所以规则不是「选边站」，而是**只允许一个排序权威**。

3. **百万行的量级排除了「前端排」这个选项。** 1M 行不可能全部下发再在浏览器排序；一旦分页/游标在服务端，排序就必须在服务端。ICU4X 把这件事做得很好：单次 compare **约 122 ns**、100k 行全排序 **166–168 ms**、1M 行流式聚合仅 **89–92 ms** [P]。原生数字与 V8 的 `Intl.Collator`（1M compare 84 ms、200k 全排序 286 ms）同量级 [P]。排序不在前端，**WASM 就不必背 ICU4X 的体积**——这是本方案最关键的一步。

4. **体积只有在「浏览器内排序」时才成为问题，而那时它确实不小。** 实测：`icu_collator` + 全 locale compiled_data **330 KB brotli**；只带 `zh` baked 数据 **242 KB brotli**；纯 `pinyin` crate **108 KB brotli** [P]。作为对照，`ui-tech-feasibility.md` 记录的 PDM 基线是 14.4 MiB [S]。所以即便真的要在 WASM 里做，242 KB 也不构成否决项；但它比 pinyin 方案重约 2.2 倍（242 KB vs 108 KB），却**换不来正确的多音字**（见第 5 条）。

5. **`pinyin` crate 不能作为排序权威。** 它按字给默认读音、**不做词级多音字消歧**：实测 `重庆→zhong qing`（应 chong qing）、`银行→yin xing`（应 yin hang）、`行长→xing zhang`（应 hang zhang）、`厦门→sha men`（应 xia men）[P]。单字层面两者其实很接近——Kendall **τ=0.995**，成对逆序 0.25% [P]；但**有 20 个字（0.53%）的读音与 ICU4X 的 CLDR 分组不符**（`椎→chui`(CLDR zhui)、`匙→shi`(chí)、`埔→pu`(bù)、`辗→nian`(zhǎn)、`仔→zai`(zǐ)、`拓→tuo`(tà) 等）[P]。而这些恰好是**多音字**——即「凡多音字按最常见读音排」的系统性偏差，不是随机噪声。它适合做「汉字→检索用拼音串」（搜索、索引），**不适合做「排序答案」**。覆盖率上它对 GB2312 一级字 0/3755 缺失、扩展 A 区 812/6591 缺失、扩展 B 区前 2000 字 1485/2000 缺失 [P]。

6. **数字/日期/复数在 Rust 侧全部可用且对 `zh` 正确。** `icu_decimal`：`1234567.891 → 1,234,567.891`；`icu_plurals`：`zh` 全部返回 `Other`（正确，汉语无复数范畴）、`en` 正确区分 `One/Other` 与序数 `One/Two/Few`；`icu_datetime`：`2026年12月5日`、`12月5日` [P]。数据侧几乎不占体积：decimal 454 B、复数 111 B、日期名字月份 808 B（均 brotli，zh+en）[P]。

**因此对 S-11.4 的答复是：能达标。实现方式为——Rust 后端以 ICU4X 为唯一排序权威，服务端排序或输出排序键；前端只按给定顺序渲染，不做自己的 collation；静态/不变量数据在设计期预生成排序键。** 若日后有人在前端加 `Intl.Collator('zh')` 做二次排序，必须被明确禁止（见 §3 的规则与 §5 的风险）。

---

## 一、ICU4X 实际能力

### 1.1 中文 collation 支持

**版本与定位（一手）**：`icu_collator` **2.4.1**（2026-12-03 发布），MSRV **1.88**，许可证 `Unicode-3.0`，由 Unicode Consortium 的 ICU4X Technical Committee 治理 [P]。同批 `icu` 2.4.0（2026-10-22）。仓库 `unicode-org/icu4x`：**1,885★、313 fork、829 open issue、2026-12-05 仍在推送** [P]。下载量：`icu_collator` 累计 **18.56M**、近 90 天 **11.0M**；`icu` 3.36M / 1.20M [P]。数据由 **CLDR 49.0.0 + Unicode 18.0.0** 生成（`icu_collator_data` README 原文）[P]。

**是否真做拼音排序——实测。** 这是本文要回答的核心问题，直接跑而不是读文档：

```text
// icu_collator 2.4.1, Locale "zh", CollatorOptions::default()
initials : 阿 八 擦 搭 鹅 发 噶 哈 鸡 喀 拉 妈 拿 哦 怕 期 然 撒 他 挖 西 压 杂 中
tones    : 妈 麻 马 骂        (mā má mǎ mà)
multi    : 中 中东 中国 中华 中间 中文
ü        : 卢 路 驴 吕 绿 女   (lu2 在 lü 之前，符合汉语拼音 ü 排在 u 后的规则)
```

声母 24 字**逐个对应 b p m f d t n l g k h j q r z c s w y 加零声母**，顺序完全正确 [P]。三种可选的 `zh` collation type 也都能构造且互不相同 [P]：

| 类型 | 实测顺序（`张三 李四 王五 阿 波`） | 说明 |
| --- | --- | --- |
| `zh`（默认 = pinyin） | `阿 波 李四 王五 张三` | CLDR 默认 |
| `zh-u-co-stroke` | `王五 张三 李四 波 阿` | 笔画序 |
| `zh-u-co-zhuyin` | `波 李四 张三 阿 王五` | 注音序 |
| `zh-u-co-unihan` | `张三 李四 波 王五 阿` | 与 `und` 根序**实测完全一致**（见下，含显式 unihan 根数据） |
| `zh-u-co-trad` / `-compat` | 同 pinyin 顺序 | 简繁/兼容变体 |

**一个必须记录的边界：`unihan` 类型在 ICU4X 2.4.1 里不产出 radical-stroke 序，而是退回根序。** 这不是「默认数据没带 unihan」——**显式用 `--collation-root-han unihan` 生成的数据也一样**。验证方式：生成两套 baked provider（`implicit` 与 `unihan`），分别用 `impl_data_provider!` 生成 provider 并编译成原生程序，对同一批字排序：

| 样本 | `zh-u-co-unihan` 输出 | 与 `und` 根序 |
| --- | --- | --- |
| 14 个单笔画/少笔画字（`一乙丁七乃九了二人十川山弓三`） | `一 丁 七 三 乃 乙 九 了 二 人 十 山 川 弓` | **完全相同** |
| GB2312 一级 3755 字 | — | **完全相同**（逐位置 0 处差异）[P] |
| 随机 2000 汉字 | — | **完全相同** [P] |

而 `zh-u-co-stroke` 对同一 14 字样本给出 `一 乙 丁 七 乃 九 了 二 人 十 三 山 川 弓`（真正的笔画序），与 unihan **不同** [P]。浏览器侧（Node 26 / ICU 78.3）对同一组样本给出**同样的根序** [P]。CLDR 源码解释了原因：`zh.xml` 的 `<collation type='unihan'>` 块只有 129 字节，内容是 `[import und-u-co-private-unihan]` + `[import zh-u-co-private-pinyin]` + `[reorder Hani Bopo]`——**它靠导入一份 `private-unihan` 数据来产生 radical-stroke 序**，而 datagen 的两个选项（`implicit`/`unihan`）产出的 `zh-u-co-unihan` 排序结果相同 [P]。附带的数据代价：`--collation-root-han unihan` 会让 `collation_root` baked 文件从 403,475 B 涨到 **1,560,693 B（+1.13 MB）**、jamo 从 6,627 B 涨到 6,875 B，**却不改变 `zh-u-co-unihan` 的结果** [P]。**结论：`unihan` 在 ICU4X 2.4.1 上不可用作「部首笔画」排序——实际可用的中文 collation type 是 `pinyin`、`stroke`、`zhuyin` 三种。** S-11.4 只需要 pinyin，因此这条不影响达标，但必须写进类型白名单（§五 R7）。

**locale 别名解析——与浏览器逐条一致。** CLDR 规定 `zh`/`zh-Hans` 默认 pinyin，`zh-Hant`/`zh-TW`/`zh-HK`/`zh-MO` 默认 stroke（[UTS #35 Part 5](https://www.unicode.org/reports/tr35/tr35-collation.html)；ICU4X 侧由 issue [#1964](https://github.com/unicode-org/icu4x/issues/1964) 与 PR [#4720](https://github.com/unicode-org/icu4x/pull/4720) 落实，2024 年已关闭）。实测两边逐条相同 [P]：

| locale | ICU4X 2.4.1 | Node 26 `Intl.Collator` |
| --- | --- | --- |
| `zh` / `zh-Hans` / `zh-CN` / `zh-SG` | PINYIN | PINYIN |
| `zh-Hant` / `zh-TW` / `zh-HK` / `zh-MO` | STROKE | STROKE |
| `yue` / `yue-Hant` | STROKE | STROKE |
| `yue-CN` | PINYIN | 回落 `en-US`（无 yue 数据） |

注：`yue` 在浏览器里因为 Node 的 ICU 数据裁剪回落到了 `en-US`，ICU4X 有完整 CLDR 数据因而走 stroke。这是**数据打包差异**，不是排序规则差异；服务端部署时可忽略。

**三个必须写进实现约束的 API 事实（一手，读源码 + 实测）**：

1. **无效的 collation type 静默回落，不报错。** `Collator::try_new(Locale::from("zh-u-co-bogus"))` 返回 `Ok`，排序行为等同于 `zh` 默认；`zh-u-co-gb2312`（CLDR 已弃用类型）同样 `Ok` 且回到 Pr 序 [P]。配置里写错 type 不会失败，只会静默降级。
2. **`resolved_options()` 不告诉你实际解析到哪个 collation type。** 它只有 `strength / alternate_handling / case_first / max_variable / case_level / numeric` 六个字段 [P]。所以**无法在运行时自证「我拿到的是 pinyin」**。相关的上游限制见 issue [#3906](https://github.com/unicode-org/icu4x/issues/3906)（ICU4X 对象无法暴露解析后的 locale，ECMA-402 要求）。
3. **sort key 的 sink trait 在 `unstable` feature 后面。** `write_sort_key_to` / `write_sort_key_utf8_to` / `write_sort_key_utf16_to` 存在且可用，但它们的 `CollationKeySink` 参数 trait 标注 *"Enabled with the `unstable` Cargo feature"* [P]。若要**持久化**排序键（方案 C），必须接受这个 unstable 依赖，并接受官方警告：*"Sort keys, if stored durably, should be presumed to be invalidated by a CLDR update, a new version of Unicode, or an update to the ICU4X code"* [P]。这条警告直接限定了设计期排序键的失效策略（见 §2.2）。

**生产案例（一手）**：**Firefox 已把 collation 迁移到 ICU4X**。Bugzilla [#1937541](https://bugzilla.mozilla.org/show_bug.cgi?id=1937541)「Migrate collation to ICU4X」状态 `RESOLVED / FIXED`，target milestone **150 Branch**，2026-03-11 关闭 [P]。Bug 1997048 Part 4「Modify Gecko side to use ICU4X 2.1」落在 **149.0a1**（2026-01）[P]。也就是说 `icu_collator` 已在浏览器级产品里承担 `Intl.Collator` 的后端，覆盖 Web 暴露面与 sqlite3/XUL/历史记录等内部用途 [P]。这是本文能给出的最强成熟度证据：**它不是实验室 crate，而是 Firefox 的 collation 实现**。

### 1.2 其它 i18n（数字/日期/复数）

全部为 `icu` 2.4.0 实测 [P]：

| 组件 | 实测输入 | 实测输出 | 判定 |
| --- | --- | --- | --- |
| `icu_decimal`（`zh`） | `1234567.891` | `1,234,567.891` | ✅ 千分位正确 |
| `icu_decimal`（`zh`） | `-42.5` / `0.0001` / `12345678901234567890` | `-42.5` / `0.0001` / `12,345,678,901,234,567,890` | ✅ 不丢精度 |
| `icu_plurals`（`zh` 基数） | `0,1,2,5,10,100` | 全 `Other` | ✅ 正确，汉语无复数范畴 |
| `icu_plurals`（`en` 基数） | `0,1,2,5` | `Other, One, Other, Other` | ✅ |
| `icu_plurals`（`en` 序数） | `1,2,3,4,11,21` | `One, Two, Few, Other, Other, One` | ✅ |
| `icu_datetime`（`zh` YMD long） | `2026-12-05` | `2026年12月5日` | ✅ |
| `icu_datetime`（`zh` MD medium） | `2026-12-05` | `12月5日` | ✅ |
| `icu_datetime`（`en` YMD long） | `2026-12-05` | `December 5, 2026` | ✅ |
| `icu_datetime`（`ja` YMD long） | `2026-12-05` | `2026年12月5日` | ✅ |

对照 `ui-tech-feasibility.md` T14 列的 17 类格式化，**数字、日期、时间、复数三类在 Rust 侧是现成的**；时长/字节/IP/MAC 等不属于 ICU 库职责，本来就要自写一层薄格式化（那部分与语言选型无关）。

### 1.3 体积与性能

**WASM 体积（实测，非估算）**。构建条件：`wasm32-unknown-unknown`、`opt-level="z"`、`lto=true`、`codegen-units=1`、`panic="abort"`、`strip=true`。每个变体都是一个最小 `cdylib`，只导出一个比较函数 [P]：

| 变体 | raw | gzip -9 | **brotli -q11** | 相对 noop |
| --- | ---: | ---: | ---: | ---: |
| 空壳 `noop` | 55 B | 82 B | 48 B | — |
| `pinyin 0.11`（含全部数据） | 493,481 B | 131,611 B | **107,793 B** | +108 KB |
| `icu_collator` + `zh`-only **baked** 数据 | 761,387 B | 312,555 B | **242,385 B** | +242 KB |
| `icu_collator` + **全 locale** `compiled_data` | 1,229,131 B | 423,424 B | **329,683 B** | +330 KB |

三个变体都在 Node 里实际实例化并执行过，排序结果正确 [P]。**结论：WASM 内做中文 collation 的增量是 242–330 KB brotli**；`pinyin` crate 是 108 KB。作为量级参照，`ui-tech-feasibility.md` 记录/反推的 PDM 基线体积 14.4 MiB（14,746 KB）是这些数字的 **45–137 倍** [S]。

**体积归因（datagen 逐 marker 实测，`zh` + `en`）** [P]：

| 数据 marker | raw | gzip -9 | brotli |
| --- | ---: | ---: | ---: |
| `CollationRootV1`（根表，任何 locale 都要） | 134,329 | 51,099 | 37,988 |
| `CollationTailoringV1`（**只 zh**） | 448,987 | 201,005 | 158,573 |
| `NormalizerNfd*`（排序键/规范化必需） | 37,211 | 8,368 | 6,911 |
| `DatetimePatternsDateGregorianV1` | 17,471 | 2,851 | 2,405 |
| `DatetimeNamesWeekdayV1` | 3,678 | 841 | 790 |
| `DatetimeNamesMonthGregorianV1` | 3,450 | 878 | 808 |
| `DecimalSymbolsV1` | 709 | 488 | 454 |
| `PluralsCardinalV1` + `PluralsOrdinalV1` | 194 | 125 | 111 |

**中文 tailoring 是成本主体**：`zh` 的 pinyin/stroke/zhuyin 三个 type 各约 265 KB JSON（去重前），baked 后 1.47 MB 源码 → 产物里约占 200 KB gzip。根表 51 KB 是所有 locale 的公共摊销。**非 collation 的 i18n 数据几乎免费**（decimal + plurals + 日期名字合计 < 5 KB brotli）——这一点值得强调：**如果要上 ICU4X，为数字/日期/复数上它是便宜的；贵的只有中文 collation 那一块**。

**性能（原生 x86_64 release，非 WASM）** [P]：

| 场景 | 耗时 |
| --- | ---: |
| 单次 `compare()`（中文字符串，3 次运行区间） | **121.5–123.5 ns** |
| 100k 行全排序（`sort_by` + compare） | **166–168 ms** |
| 200k 行全排序 | **373–383 ms** |
| 200k 行 sort-key 建键 + 按键排序 | **75–77 ms**（比直接 compare 快约 **5×**） |
| 1M 行流式取最大（只 compare，不排序） | **89–92 ms** |
| 对照：Node `Intl.Collator('zh')` 200k 全排序 | 286 ms |
| 对照：Node `Intl.Collator('zh')` 1M 次 compare | 84 ms |

**读法**：ICU4X 原生性能与 V8 的 `Intl.Collator` 同量级，**说明它不是「Rust 版慢实现」**。**sort-key 比逐次 compare 快 5 倍**，这是「后端输出排序键」方案（§2.2）的性能依据。1M 行流式扫描约 90 ms 意味着即便要算「下一页游标」，也只需扫一遍而不必全排序。

---

## 二、替代方案

### 2.1 纯 Rust 拼音库

**候选与成熟度（crates.io API，一手）** [P]：

| crate | 最新版 | 发布日期 | 累计下载 | 许可证 | 备注 |
| --- | --- | --- | ---: | --- | --- |
| `pinyin` | **0.11.0** | 2026-01-01 | 1,303,593 | MIT | 事实标准，mozillazg 维护 |
| `pinyin_pro` | 3.29.4 | 2026-09-13 | 2,476 | — | pinyin-pro 的 Rust 移植，`crates.io` 收录极新 |
| `hanzi-sort` | 0.2.3 | 2026-06-24 | 119 | **AGPL-3.0-only** | 自带 pinyin/stroke/zhuyin/jyutping/radical「collator」 |
| `pinyin-order` | 0.1.2 | 2020-11-13 | 8,549 | Unlicense | 停更，只做「转拼音串再排」 |

`hanzi-sort` 从描述看最接近「开箱即用的拼音排序」，但**119 次下载、单仓库、AGPL-3.0**，不可作为基础设施依赖 [P]。`pinyin-order` 停更五年 [P]。所以实际候选只有 `pinyin` 一个。

**`pinyin` 0.11.0 实测质量** [P]：

- **覆盖率（按字）**：GB2312 一级字表 3755 字 **0 缺失**；CJK 扩展 A 区（U+3400–U+4DBF）**812 / 6591 缺失**；扩展 B 区前 2000 字 **1485 / 2000 缺失**。生僻字与人名用字是它的盲区。数据源是 [`pinyin-data`](https://github.com/mozillazg/pinyin-data) `pinyin.txt` v0.15.0（41,925 行）[P]。
- **多音字——它只给「逐字默认读音」，不做词级消歧**。实测：

  | 词 | `pinyin` crate 输出 | 正确读音 |
  | --- | --- | --- |
  | 重庆 | `zhong qing` | chóng qìng ❌ |
  | 银行 | `yin xing` | yín háng ❌ |
  | 行长 | `xing zhang` | háng zhǎng ❌ |
  | 厦门 | `sha men` | xià mén ❌ |
  | 单于 | `dan yu` | chán yú ❌ |
  | 音乐 | `yin le` | yīn yuè ❌ |

  它提供 `to_pinyin_multi()` 返回一个字的**所有**读音（如 `重 → [zhong, chong, tong]`），但**没有语料/词表来选择哪一个** [P]。这意味着排序键在含多音字的词上系统性出错——不是偶发错误，而是「凡多音字按最常见读音排」。
- **与 ICU4X 拼音序的一致性（精确指标）**：同一 3755 字，**Kendall τ = 0.99497**，成对逆序 **17,722 / 7,048,135 = 0.2514%** [P]。逐字诊断：在 ICU4X 的拼音序里，只有 **20 个字**（**0.53%**）的 `pinyin` crate 读音会**破坏拼音单调性**——即这 20 个字被放错了音节组，其余 3735 字与 ICU4X 分组一致 [P]。这 20 个全部是多音字（`椎`、`匙`、`埔`、`辗`、`仔`、`拓`、`似`、`还`、`的`、`傀` 等）。**所以错误是「全部集中在一类字上」而不是「均匀散布」**：日常文本里多音字出现越频繁，误差越显著；纯单字表看起来只差 0.53%。作为对照，CLDR 48↔49 的差异是 0.031%，小 8 倍——**但那是版本差异，可以钉版本消除；crate 的读音差异是方法差异，钉不住**。
- **性能**：转拼音串再排序，200k 行含建键共 **48–51 ms**（ICU4X 直接 compare 约 373–383 ms）[P]。**它快，但快的是错的答案。**
- **体积**：WASM 增量 **108 KB brotli**，是 ICU4X zh-only 方案的 45% [P]。

**判定**：`pinyin` crate 适合做**「汉字 → 检索用拼音串」**（搜索索引、模糊匹配、首字母缩写），**不适合做排序权威**。把它当 collation 用，等于用「逐字最长匹配」冒充「词典排序」。

### 2.2 预生成排序键

**这是本文推荐的辅助方案，但要分清两种用法。**

**(a) 服务端算键、DB/索引侧排序（推荐）。** 后端用 `icu_collator` 为每行算出排序键（`write_sort_key_to`），写进索引列或物化列；SQL 的 `ORDER BY sort_key` 走 B-tree，分页用 `WHERE sort_key > :cursor`。实测依据 [P]：

- 建键 + 排序比逐次 compare 快约 **5×**（200k 行约 76 ms vs 约 378 ms）；
- 键是**字节串**，可直接做游标，天然支持 keyset pagination；
- 排序权威只有一个（后端），前端不需要 collation。

代价是必须面对官方警告 [P]：**排序键随 CLDR/Unicode/ICU4X 版本失效，必须能重算**。落地约束：把 `(cldr_version, icu4x_version, collation_type, strength)` 记进键的元数据，版本一变就整列重建；不能假设键长期稳定。

**(b) 前端拿到键自己排序（可接受但通常没必要）。** 若某个列表必须在前端重排（例如用户点表头切换排序方向、且数据已全量在内存），下发 `sort_key` 比下发 collator 便宜得多——键是普通 `Uint8Array`/字符串，比较是 `bytewise compare`，前端零 ICU 依赖。但**排序方向反转只需反序遍历，不需要重排**；真正需要前端重排的场景很少。

**(c) 设计期把排序键写进静态数据（推荐用于不变量）。** 状态词表、枚举标签、导航项这类**编译期就固定**的集合，键可以在构建时算好、随数据一起发布。这类数据不随 CLDR 升级而变（它们的中文标签本身也不变），失效风险最低。

**判定**：预生成排序键是「后端排序」的自然延伸，能同时解决性能与分页一致性；**但它不是 independent 方案**——键必须由 ICU4X（或等价权威）生成。用 `pinyin` crate 生成键会把 20 个多音字的读音偏差**固化进索引**，而且因为键被持久化，日后换成 ICU4X 需要整列重建。

### 2.3 浏览器 `Intl.Collator`

**支持面（MDN browser-compat-data，一手抓取）** [P]：

| API/选项 | Chrome | Firefox | Safari | Edge | Node |
| --- | --- | --- | --- | --- | --- |
| `Intl.Collator` 本体 | 24 | 29 | 10 | 12 | 0.12.0 |
| `compare` / `resolvedOptions` / `supportedLocalesOf` | 24 | 29 | 10 | 12 | 0.12.0/13.0.0 |
| **`collation` 选项** | **86** | **85** | **14.1** | mirror | **15.0.0** |
| `numeric` / `sensitivity` / `usage` / `ignorePunctuation` | 24 | 29 | 10 | 12 | 0.12.0 |

来源：`mdn/browser-compat-data` 的 `javascript/builtins/Intl/Collator.json`。

**读法**：**`new Intl.Collator('zh')` 的默认拼音排序自 2014–2016 年就可用了**（Chrome 24 / Firefox 29 / Safari 10）；但显式写 `{collation:'pinyin'}` **要 2020–2021 年之后的浏览器**（Chrome 86 / Firefox 85 / Safari 14.1）。对 Loimi 这种管理面产品，后者也不是门槛。**所以「浏览器侧有一个成熟、零体积、零依赖的拼音排序」是事实。**

**但它不是「更好」的答案，因为它引入了第二个排序权威。** 实测数据 [P]：

- 本机 Node 26：`process.versions` = `{ node: v26.10.0, icu: '78.3', cldr: '48.0', unicode: '17.0' }`。
- ICU4X 2.4.1 数据 = **CLDR 49.0.0 / Unicode 18.0.0**。
- 同一 3755 字，两者逐对逆序 **0.031%**；根因已定位到 CLDR 48→49 对 `啦/哇/匙` 的声调归组变更 [P]（见摘要第 2 条）。
- 表现为：`匙` 在 ICU4X 里排在 `chí` 组（`吃` 之后），在浏览器里排在 `shi` 组（`释` 之后）——**这两个位置相差约 2000 位**。

**这意味着什么**：如果后端用 ICU4X 分页、前端用 `Intl.Collator` 对当前页重排，那么跨页边界会出现**某一行在两页都出现、或两页都不出现**。这不是性能问题，是正确性问题。反过来，如果只有前端排序（数据量小、一次全量下发），那就没有一致性问题——但那等于放弃服务端分页，百万行场景不成立。

**另一个浏览器侧的事实**：**Firefox 149+ 的 `Intl.Collator` 后端就是 `icu_collator`** [P]（见 §1.1 生产案例）。也就是说「ICU4X vs 浏览器」不是两个独立世界，而是**同一份代码 + 不同 CLDR 版本快照**。这也解释了为什么两者的算法结果能对到 0.031%——它们本来就是同源的。**这反过来是 ICU4X 正确性的强证据。**

**判定**：`Intl.Collator` 是「浏览器内排序」的最佳答案，但**在 Loimi 的架构里它不该被使用**，因为排序权威必须在服务端（§2.3 末段）。它不是「唯一可靠方案」——ICU4X 是同一算法的服务端实现，且更可控（版本可钉）。

---

## 三、分层建议

| 方案 | 正确性（真拼音） | 性能（百万行） | 体积（WASM 增量） | 一致性（分页安全） |
| --- | --- | --- | --- | --- |
| **A. 前端 `Intl.Collator`** | ✅ 真 CLDR 拼音；但用浏览器自带 CLDR 快照（实测 CLDR 48） | ⚠️ 浏览器排序 200k 行 286 ms 尚可，**百万行必须全量下发**，不成立 | **0**（原生内建） | ❌ 与任何服务端排序器都会因 CLDR 版本差异在边界错位（实测 0.031% 逐对逆序） |
| **B. 后端 Rust ICU4X**（服务端排序） | ✅ CLDR 拼音，实测声母/声调/ü 全对；多音字按 CLDR 词典归组 | ✅ 单 compare 约 122 ns；100k 全排 166–168 ms；1M 流式 89–92 ms | **0**（在服务端，不进 WASM） | ✅ 唯一权威，无第二实现 |
| **B′. Rust ICU4X 编进 WASM**（若必须浏览器内排） | ✅ 同 B | ✅ WASM 约为原生 1.5–2.5×（未实测 wasm 性能，[NV]） | **242 KB**（zh-only baked）/ **330 KB**（全 locale）brotli | ✅ 只要前后端用同一份 ICU4X 数据版本即可 |
| **C. 设计期/服务端预生成排序键** | ✅ 取决于生成者：ICU4X 生成 ✅；`pinyin` crate 生成 ❌（20/3755 多音字读音偏差被固化） | ✅ 键排序比 compare 快约 5×；支持 keyset 分页 | 键本身很小（每行几十字节），可放数据里 | ✅ 键是唯一依据，排序后端/前端/DB 都可复用 |
| **D. 纯 Rust `pinyin` crate** | ⚠️ 单字 Kendall τ=0.995 接近，但 20/3755 多音字读音与 CLDR 不符；且完全不做词级消歧（重庆/银行/厦门/行长） | ✅ 200k 建键+排 48 ms（最快） | **108 KB** brotli | ⚠️ 内部自洽，但与任何 CLDR 实现都不一致（τ=0.995） |

**推荐组合：B（服务端 ICU4X 排序）+ C（排序键 + keyset 分页），A/D 都不作为排序权威。**

理由按 S-11.4 的四个维度：

1. **正确性**：只有 ICU4X 给出真正的 CLDR 拼音序——数据来自官方 CLDR `zh.xml` 的 autogenerated PINYIN LONG 块，含 44,567 个汉字的音序定义（CLDR 49，仅统计汉字）[P]。`pinyin` crate 的「逐字默认读音」在含多音字的词上系统性错；浏览器 `Intl.Collator` 正确但与后端不同源。
2. **性能**：百万行的唯一可行形态是「服务端排序 + 分页」。ICU4X 的约 122 ns/compare、约 90 ms/1M 流式扫描、约 5× 的 sort-key 加速都够用。前端排序在 1M 行下不可行。
3. **体积**：把 collation 放在服务端，**WASM 增量为 0**。这是「方案 D 的 Rust/WASM 前端」与 S-11.4 之间唯一的死结——而它可以用「collation 在服务端」这个切分直接解开，不必在 WASM 里塞 ICU4X。若将来确实需要 WASM 内排序，242 KB（zh-only）是可接受的量级，但不是第一选择。
4. **一致性**：唯一权威 = 后端。分页游标、导出、前端展示全部使用同一个排序键/同一份已排序结果。**这是「不冲突」的关键：S-11.1 要求「格式化必须是一层基础设施」，collation 作为「决定顺序的格式化」由后端这一层承担，前端不重复实现。**

**给方案 D 的具体落位**（`ui-tech-feasibility.md` 推荐的 Rust 后端 + TS 渲染层）：

- Rust 后端新增一个 `collation` 模块，`icu_collator` + `compiled_data`（服务端二进制，体积不敏感）。
- 列表 API 增加两个参数：`sort=<column>&order=asc|desc`、`cursor=<opaque sort_key>`；排序在 SQL/内存排序层完成，使用预生成的排序键列。
- 返回体带 `sort_meta: { cldr_version, collation: "pinyin", type: "lexical" }`，让前端能识别「这个顺序是后端定的」。
- 前端**禁止** `Intl.Collator`；ESLint 规则或 CI grep 封死（`new Intl.Collator` / `localeCompare` 在 `ui/` 下应为 0 处，与 X12 判据对齐）。
- 数字列用「类型感知排序」或 collator 的 `numeric_ordering`（见 §4 的数值条款），不使用字符串排序。

---

## 四、对 S-11.4 的答复

**S-11.4 原文**（[`design-framework.md:922`](../ui/design-framework.md#L922)）：「文本排序必须按区域排序规则；数值、地址、时长必须按其数值语义排序。判定：检查每个可排序列的排序依据。违反：字符串排序使数值乱序；中文按编码而非读音排序。」

**结论：S-11.4 可以在「全 Rust 后端」下满足，且不构成与 ADR-0002 的冲突。** 逐条对应：

| S-11.4 要求 | 满足方式 | 实测依据 |
| --- | --- | --- |
| 文本排序按区域排序规则 | 后端 `icu_collator`，locale 全局（S-11.2），`zh` 默认 pinyin | `阿八擦搭…中` 声母序正确；`妈麻马骂` 声调序正确 [P] |
| 中文按读音而非编码排序 | 同上。CLDR `zh` 的 `<defaultCollation>pinyin` 已内建 | 与 `und` 根序、Unicode 码位序均不同（实测）[P] |
| 数值按数值语义排序 | **不能依赖默认 collator 的 `numeric` 选项——它是 `false`**。实测 `zh` 默认给出 `1, 10, 100, 1000, 2, 20`；必须显式设 `numeric_ordering=True` 才得到 `1,2,10,20,100,1000`，或按列类型用数值排序 | [P] |
| 地址/时长按数值语义 | 同「数值」：钦定为列级类型排序，不进文本 collator | T14 的 17 类格式化之一 [估] |

**三条必须写进实现的判定项（建议补进 X 组，对应 X12「排序符合区域规则且数值不退化吗？」）**：

1. **`X12a` 排序权威唯一性**：全仓 `new Intl.Collator` / `String.prototype.localeCompare` 在 `ui/` 下必须为 **0 处**；所有列表排序必须经后端 `sort` 参数。理由：两套 collation 会因 CLDR 版本差异在分页边界错位（实测 0.031%）。
2. **`X12b` 数值列不得走文本 collator**：可排序列必须声明排序种类（`text | numeric | duration | bytes | ip | mac`）。`numeric` 类不得用 ICU4X 默认 collator（默认 `numeric=false` 会把 10 排在 2 前面），必须用类型排序或显式 `kn=true`。
3. **`X12c` 排序元数据可观测**：列表响应必须带 `{cldr_version, collation_type}`，导出/审计能复现「这一页是按哪份规则排的」。理由：ICU4X 的 `resolved_options()` **不暴露 collation type**（实测，§1.1），且无效 type 静默回落——所以「排序依据」必须由应用层显式记录，不能从库反查。

**关于 `unstable` 依赖的决定点**：若采用「服务端预生成排序键」（§2.2a），排序键 API 需要 `icu_collator` 的 `unstable` feature [P]。这是一个需要在 ADR 里明确接受的风险（unstable API 可随时破坏性变更），缓解方式是：把排序键生成封装在单一模块内，版本升级时只改一处。若不愿接受，可退化为「服务端排序 + 不持久化键」，按 `(sort_key_of_boundary_row)` 做游标——但那也依赖 sort key，所以本质上绕不开，只是把风险从「持久化」降为「单次请求内」。**建议：接受，并登记为 R-xxx 风险。**

---

## 五、风险

| # | 风险 | 证据 | 影响 | 缓解 |
| --- | --- | --- | --- | --- |
| R1 | **双排序器导致分页错位** | ICU4X（CLDR 49）vs 浏览器（CLDR 48）逐对逆序 0.031% [P] | 分页边界行重复/丢失；导出与界面顺序不一致 | 前端禁用 `Intl.Collator`（`X12a`）；服务端唯一权威 |
| R2 | **CLDR 升级改变排序** | CLDR 48→49 使 `啦/哇/匙` 换声调组 [P] | 升级后历史排序键失效；用户看到顺序变化 | 键元数据记 CLDR 版本；升级走「整列重建键」的发布流程，不静默 |
| R3 | **排序键持久化会失效** | ICU4X 官方警告：键「应假定会被 CLDR/Unicode/ICU4X 更新作废」[P] | 长期存储的键变错序 | 键只做「可重建的索引」，不做事实来源；保留原文列 |
| R4 | **`unstable` feature 依赖** | `CollationKeySink` 标注 "Enabled with the `unstable` Cargo feature" [P] | 升级时被破坏性变更打断 | 封装在单一模块；升级即改一处；CI 盯 ICU4X changelog |
| R5 | **无效 collation type 静默回落** | `zh-u-co-bogus` 返回 `Ok` 且行为等同默认 [P] | 配置写错不报错，排序悄悄降级 | 应用层维护白名单 `{pinyin, stroke, zhuyin}`；启动时断言配置在表内 |
| R6 | **无法自证排序类型** | `resolved_options()` 无 collation type 字段；上游 #3906 [P] | 「这一页按什么规则排的」无法从库反查 | 应用层显式记录 `collation_type`（`X12c`） |
| R7 | **`unihan` 类型不可用** | ICU4X（含显式 `unihan` 根数据）与浏览器均给出根序，与 `und` 逐位置 0 差异 [P] | 若有人按 Unicode 规范要「部首笔画」，拿不到 | 只用 `pinyin`/`stroke`/`zhuyin`；`unihan` 从白名单剔除 |
| R8 | **`pinyin` crate 被误用为排序** | 不做词级消歧（重庆/银行/厦门/行长）；20/3755 单字读音与 CLDR 不符，Kendall τ=0.995 [P] | 「看起来像拼音排序」的错误实现通过评审 | 明确其定位为「检索串生成」，不写进 collation 模块；文档显式禁止 |
| R9 | **生僻字/扩展区数据** | ICU4X 的 CLDR pinyin tailoring 覆盖 44,567 字（CLDR 49，仅统计汉字；CLDR 48 为 44,368）[P]；CLDR 之外的生僻字回落根序 | 人名、古籍用字排序不符合预期 | 登记为已知边界；如需覆盖需自建 tailoring 并接受 SDK 成本 |
| R10 | **浏览器差异（`yue` 等）** | Node 26 无 `yue` 数据回落 `en-US`，ICU4X 有 [P] | 若将来做粤语 locale，前后端行为不同 | 只对服务端排序；locale 全集以服务端 CLDR 为准 |
| R11 | **WASM 内 ICU4X 的性能未实测** | 本文只测原生；WASM 约为原生 1.5–2.5× 属推断 | 若真要在 WASM 内排序，性能预算可能超 | **[NV]** 若方案落到 B′，必须先做 spike |

---

## 六、参考文献

**项目内文档（一手）**
1. 设计框架 §3.11（S-11.1–S-11.6，其中 S-11.4 在 :922） — `docs/ui/design-framework.md`
2. 技术可行性评估（T14 at :75、格式化层划归 Rust at :190 与 :358、方案 D） — `docs/research/ui-tech-feasibility.md`
3. 框架交叉评审（§4.2.3 collation 硬缺口、§5.1 第 11 项） — `docs/ui/framework-cross-review.md`
4. 业界设计标准研究（Intl.Collator 的 collation 选项、CLDR zh 默认 pinyin） — `docs/research/webui-design-standards.md`
5. 全 Rust 决定 — `docs/adr/0002-rust-source-and-reference-reuse.md`
6. ROADMAP「全部 Loimi 程序源码均为 Rust，包含 eBPF 及 UI」 — `ROADMAP.md` §22、§113、§166

**ICU4X 与 CLDR（一手，本文实际抓取/编译）**
7. `icu_collator` 2.4.1（2026-12-03，MSRV 1.88，Unicode-3.0） — https://crates.io/crates/icu_collator
8. `icu_collator` API 文档 — https://docs.rs/icu_collator/2.4.1/icu_collator/
9. `icu` 2.4.0（2026-10-22） — https://crates.io/api/v1/crates/icu
10. ICU4X 仓库（1,885★、313 fork、829 open issue、2026-12-05 推送） — https://api.github.com/repos/unicode-org/icu4x
11. ICU4X releases（icu@2.4.0 2026-10-22） — https://api.github.com/repos/unicode-org/icu4x/releases
12. ICU4X README（Unicode Consortium TC 治理、设计目标） — https://github.com/unicode-org/icu4x/blob/main/README.md
13. `icu_collator_data` README（**CLDR 49.0.0、Unicode 18.0.0**） — https://crates.io/crates/icu_collator_data
14. CLDR `common/collation/zh.xml`（`<defaultCollation>pinyin</defaultCollation>`、pinyin/stroke/zhuyin/unihan tailoring、44,567 字音序） — https://github.com/unicode-org/cldr/blob/main/common/collation/zh.xml
15. CLDR `common/collation/zh_Hant.xml`（`<defaultCollation>stroke</defaultCollation>`） — https://github.com/unicode-org/cldr/blob/main/common/collation/zh_Hant.xml
16. CLDR release-48 `zh.xml`（`啦` 在 `la` 组，对比 49 的 `lā`） — https://github.com/unicode-org/cldr/blob/release-48/common/collation/zh.xml
17. CLDR BCP-47 collation type 注册表（`pinyin`/`stroke`/`zhuyin`/`unihan` 定义） — https://github.com/unicode-org/cldr/blob/main/common/bcp47/collation.xml
18. UTS #35 Part 5 Collation（`zh` 默认 pinyin、`zh-Hant` 默认 stroke） — https://www.unicode.org/reports/tr35/tr35-collation.html
19. ICU4X issue #1964「alias mapping for Traditional Chinese locales」（2024-11 关闭） — https://github.com/unicode-org/icu4x/issues/1964
20. ICU4X PR #4720「Compute collation fallback supplement from CLDR」（2024-03 合并） — https://github.com/unicode-org/icu4x/pull/4720
21. ICU4X issue #3906「expose resolved locale」（ECMA-402 解析结果不可自证） — https://github.com/unicode-org/icu4x/issues/3906
22. ICU4X PR #8682「Upstream Gecko performance changes to the normalizer and the collator」（2026-11，Firefox 侧性能改造） — https://github.com/unicode-org/icu4x/pull/8682
23. `icu4x-datagen` 2.4.0（marker/locale/attribute-filter 选项） — https://docs.rs/icu_provider_export/2.4.0

**生产部署证据（一手）**
24. Bugzilla #1937541「Migrate collation to ICU4X」— RESOLVED FIXED，target milestone *150 Branch*，2026-03-11 关闭 — https://bugzilla.mozilla.org/show_bug.cgi?id=1937541
25. Bug 1997048 Part 4「Modify Gecko side to use ICU4X 2.1」落在 149.0a1（2026-01） — https://hg-edge.mozilla.org/mozilla-central/rev/b0f80cca985f

**替代实现（一手）**
26. `pinyin` 0.11.0（2026-01-01，MIT，累计 1,303,593 下载） — https://crates.io/crates/pinyin
27. `pinyin-data` v0.15.0 数据源（41,925 行） — https://github.com/mozillazg/pinyin-data
28. `hanzi-sort` 0.2.3（AGPL-3.0-only，119 下载） — https://crates.io/crates/hanzi-sort
29. `pinyin-order` 0.1.2（2020-11 停更） — https://crates.io/crates/pinyin-order
30. `pinyin_pro` 3.29.4（2026-09，2,476 下载） — https://crates.io/crates/pinyin_pro

**浏览器侧（一手）**
31. MDN browser-compat-data `Intl.Collator`（`collation` 选项：Chrome 86 / Firefox 85 / Safari 14.1 / Node 15） — https://github.com/mdn/browser-compat-data/blob/main/javascript/builtins/Intl/Collator.json
32. MDN `Intl.Collator` 文档（`collation: "pinyin"`、`numeric`） — https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/Collator/Collator
33. ECMA-402 `ResolveLocale`（浏览器 locale 解析规范） — https://tc39.es/ecma402/#sec-resolvelocale

---

### 附：未能验证的事项

- **WASM 内 ICU4X 的实际性能** — `[NV]`。本文只测了原生 x86_64 的对比与排序耗时；WASM 的 1.5–2.5× 折算是行业经验值，需 spike 校准。
- **`icu_collator` 在 Firefox 之外的生产案例** — `[NV]`。Firefox 149/150 已确证 [P]；其它产品（如某个 Rust 后端服务）未逐一查证。
- **CLDR 50/51 的 zh 排序是否还会改动 `啦/哇/匙` 一类归组** — `[NV]`。只能确认 48→49 有过一次变更；未来变更幅度无法预测。
- **`unihan` collation 类型是否在更高版本 ICU4X/CLDR 恢复可用** — `[NV]`。本文只验证了 2.4.1 + CLDR 49。
- **`pinyin` crate 的 `to_pinyin_multi` 是否可配合分词库做词级消歧** — `[NV]`。理论上可行（分出词再查多音字表），但本文未做 spike；即使做成，也不如直接用 ICU4X。
- **Loimi 实际列表的排序键长度分布** — `[估]`。keyset 分页的游标大小取决于具体列，需在实现时测量。
