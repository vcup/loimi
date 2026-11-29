# 扩展模型：包准入、注册目录与运行代

状态：设计研究，2026-11-17 UTC。本轮重新读取 Around 调用链，未编译、装载测试插件或运行探针。**F** 是固定源码事实，**D** 是拟议合同，**U** 是尚未证明的条件；D 中的类型、操作名和错误名描述语义，不是已有 Rust interface 或冻结的二进制布局。

本模型只拥有扩展材料、发布者准入、注册项与原生资源存活；消费者拥有处理计划、业务接纳与应用状态。总体要求和 UP/P 门槛沿用 [插件合同](../../plugin-design.md)，协议工作单位见 [协议处理](../../protocol-processing.md)，术语见 [本域词汇](./GLOSSARY.md)。本篇补足正常执行、具体数据和状态转换，不复制 HTTP SDK，也不建立统一 Session。

## 1. F：固定来源与实际调用链

本轮在只读参考目录执行 `git rev-parse HEAD`、`git status --short`、`git remote -v`：HEAD 为 `8b6b79b054bb8a09ff97f2296085246be2ff9a27`，short status 无输出，origin 为 `git@github.com:vcup/around.git`。以下本地行号均属于这个 SHA；查看其他 checkout 时须重核，不能按相同文件名推断证据仍成立。已读取 [仓库指引](</home/vcup/projects/around/AGENTS.md>)及其领域/feature 阅读入口。早期调查与许可证结论另见 [Around 研究](../../research/around.md)，本篇不把其历史检查当成本次执行结果。

### 1.1 从入口到使用者，而非从函数名猜行为

| 事实 | 实际调用与数据 | 对设计的约束 |
| --- | --- | --- |
| F-01 宿主登记 Slot | `Engine::new` 调 `init_codec`；后者取得静态 Register，向 singleton `Framework` 登记 `NAME + RegisterVTable + reg_ptr`。`RegisterVTable` 只有 `push_raw`、`remove_by_meta`。[S1] [S2] [S15] | 运行时确实不需理解 Codec；但登记一个裸 Register 不等于登记了使用其 entry 的消费者 |
| F-02 discovery 是原生加载 | `scan`/`fresh_scan` 按平台后缀选择文件，open 后读 `AROUND_META`，复制成 `IndexedMeta`，再关闭库。`scan` 同名保留先遇到者；`fresh_scan` 找到同名可更新 index。[S3] | 目前不是无执行的包索引，也不按摘要选版本；不能把目录枚举顺序当发布选择规则 |
| F-03 元数据是指针合同 | `ExtensionMeta` 有 name/semver/api_version、名称依赖和 Slot 名依赖等；字符串/数组按 null 终止读取，无长度字段。`IndexedMeta` 复制文本，`OwnedFFIMeta` 为加载态保有存储。[S4] [S16] | 这是受信任 FFI 数据，不是可安全解析任意坏指针的签名 manifest；semver 文本未构成依赖版本求解器 |
| F-04 正常 load 有明确顺序 | `load(name)` 已加载时返回同一 `Arc<Library>`；否则占用 loading-name，读 index/重新扫描，检查 api_version，**先检查所需 Slot，再递归加载名称依赖**，然后 open、init、登记 owned Slots、poll factories、写 live Registers，最后存 library/meta 并广播 OnLoad。[S5] | 依赖提供的新 Slot 不一定能由这条顺序自动满足；注册项在最后的 loaded 记录前已可见，不能称为完整候选的一次原子发布 |
| F-05 factory 与登记所有权不完整 | factory 用 Slot 名派生 symbol，连续传 index，null 表示结束；无 entry 数量上限或独立失败结果。`push_raw` 无返回所有权结果；owned push 失败可入 pending。新增 owned Slot 遇同名只警告后覆盖。[S2] [S5] [S17] | 缺失、空集合、失败及“已接受后出错”需要区分；不能盲重试同一拥有型指针，也不能无界等 factory 返回 null |
| F-06 正常调用经 SDK 选 entry | `open_codec` 取得 Register，probe 每个 Codec，选中者经 `assume_static` 保留，随后 `open`。SDK 明确要求这些引用存活时不得 remove；生成 Register 的 `for_each_entry` 在 mutex 内执行闭包，故该 probe 也在锁内。[S6] [S7] [S21] [S24] | 已做的 load 侧 snapshot 并不说明所有插件调用都在锁外。安全快照必须持有 entry 所有权，不能只复制裸指针再释放锁 |
| F-07 unload 不等待工作 | 检查名称 dependents 后，从各 Register remove entry、移除 owned Slots、取出 library、通知、deinit；外部 `Arc<Library>` 可让映射仍在，但不会阻止 entry 删除和 deinit。[S8] | 代码映射、注册对象、插件全局状态是不同寿命；普通库 Arc 不是完整运行代 lease |
| F-08 reload 不等于正常 load 的私有版本 | `prepare_reload` open 后先为既有 Slots 调 factory，再 init；`PendingReload.depends_on` 仅存储、未验证。commit 删除旧项、deinit 后才装新项，新 owned Slots 的 factory 还在 commit 中执行。[S9] [S23] | 不能直接保留当前 prepare/commit 行为并宣称 standby、取消清理或安全并存；源码注释中的“atomically”不证明跨结构原子性 |
| F-09 三种入口不等价 | C path/bytes 入口先 open 建 index 再按 name load；同名已有 index 时并不替换路径。engine IPC 的 `handle_load_codec(path)` 直接调用 `load(path)`；bytes handler 写临时文件后按文件 stem 调 load，未在该函数登记新 index。[S10] [S11] | 管理参数叫 path/bytes 不证明指定材料被装载；新 interface 必须报告实际 artifact 身份，不能只回显请求路径 |
| F-10 现有保障的范围 | runtime 字段没有 consumer 登记/工作 admission；生命周期 hooks 为 crate 内同步通知。[S12] [S18] framework 依赖清单和上述入口无签名准入实现；release 为 panic=abort。[S19] [S20] 测试检查 scan/load、计数和同名 load 的 Arc 相同，甚至在持有 Arc 时断言 deinit 已发生。[S13] [S22] | 不从测试名称推导安全动态替换，也不把 TrustCounter、catch_unwind 或通知当发布者认可、崩溃隔离或退出确认 |

正常旧路径可以概括为：`init Slot → scan/open 建 index → load(name) → init → push → loaded 记录 → SDK probe/open/read/drop → 调用方先 drain → unload`。其中“调用方先 drain”是 SDK 前置约定，不是现有 Framework 对消费者的强制登记/等待。[S5] [S6] [S8] [S21]

## 2. D：模型中的对象与身份

### 2.1 包与准入输入

统一接受 `ArtifactSource = 已知内容引用 | 文件输入 | 字节输入 | 纯数据索引选择`；它们只改变如何取得材料，不改变准入步骤。按名称/版本查到多个候选时，先按明确选择规则解析成确切材料；不让 `load("name")` 静默替换用户指定路径的含义。

| 输入/输出 | 必需含义 | 不能代用的值 |
| --- | --- | --- |
| 外置 manifest | schema、plugin namespace/id、发布版本、build identity、目标/字宽/ABI 声明、image 长度及 digest、提供/要求的 Slot 合同、插件依赖摘要、能力声明 | 文件名不是 plugin id；semver 不是 bytes identity |
| 签名 envelope | 被签规范化字节的 schema/用途、签名方案标识、key id 与 signature；签入所有影响加载/依赖选择的 manifest 字段 | key id 只是定位键，不证明宿主认可该发布者 |
| `ArtifactId` | 规范化 manifest digest 与实际 image digest；同名同版本但不同 bytes 是不同材料 | 路径、内存地址、扫描顺序 |
| `AdmissionEvidence` | 确切材料、认可的签名证据、宿主信任政策 revision、校验结果及适用平台依据 | 永久有效的许可、客户端 CA 信任 |
| `ResolvedClosure` | 每个插件依赖的确切 artifact/generation、Slot 提供者，以及实际 native 依赖解析计划；平台库独立列来源/兼容基线 | 仅 `depends_on` 名称集合，或“已签主库所以间接库也可信” |

签名 payload 不包含签名自身；image hash 在产物完成后计算并写入外置 manifest。导出 descriptor 提供可比对的 plugin/build/target/SDK/Slot 声明，**不要求将自身完整 image/package digest 嵌回自身**。实际 bytes digest 由宿主计算；否则会制造自引用哈希要求。

纯数据解析先限制包总长、文件数、manifest 长度、字符串/依赖/Slot 数量与路径形式；拒绝重复关键字段、歧义编码、越出材料根的路径和未知必需 schema。算法、编码格式和具体预算尚未定型，不将某种签名工具或默认数值冒充既定选择。原生 descriptor 的指针有效性仍是受信任 ABI 前置条件；长度/布局检查不构成对恶意地址的内存沙箱。

准入分两段：

1. **open 前**：校验外置签名及 bytes、目标格式和可预检声明，固定内容与依赖解析。每条受运行时管理的 discovery/path/bytes/dependency/reload 路径均走此门；无法约束平台 loader 实际解析时不能声称闭包已验证。
2. **open 后、显式 init/factory 前**：对照实际导出 descriptor、必需 symbol 和 SDK 合同。此时 OS 装载期初始化可能已执行；拒绝后也须按清理状态报告，不保证“零原生执行”。装载期初始化与显式 init 均须遵守 standby 合作合同。

依赖求解先形成有向图：插件依赖、动态 Slot 定义提供者、析构/回调代码提供者都形成保活边。先定位 Slot 提供者，再按拓扑准备；缺 provider、不同要求互斥、同名 Slot 不兼容、未定义生命周期的环均在发布前拒绝，不沿用警告覆盖。平台动态库及进程已有符号解析另须平台证据；插件自行调用其他 loader/系统 interface 不受此准入层强制隔离。

### 2.2 从运行代到工作资源

| 对象 | 身份和 owner | 存活/关系 |
| --- | --- | --- |
| `GenerationId` | 运行时存在期 + 本次装载身份；runtime 拥有 library、导出元数据、初始化状态和精确依赖引用 | 同一材料重开不自动代表独立全局状态；共享映射须复用同一 owner，不能重复 init/deinit |
| `EntryId` | generation + Slot 合同身份 + 本代 entry 标识 | ordinal 只在本代有意义；entry 析构函数及其依赖代码必须保活 |
| `SlotContractId` | namespace、SDK/布局/版本兼容身份；协议 SDK 定义语义，runtime 只核对身份 | 静态宿主定义或动态提供者均可；动态 Register/vtable provider 也需要精确 lease |
| `ConsumerRegistration` | runtime 分配的登记 ID 与存在期；具体 protocol/host adapter 拥有自己的 admission | 一个 consumer 可用多代，一代可供多 consumer；重建登记不能复用旧确认 |
| 根句柄 | consumer + exact EntryId/GenerationId + 准入依据 | 在 runtime 获取点登记；可派生实例/计划/回调 lease，但 clone 不改变归属 |
| 派生 lease | 从根或另一持有者派生的 opaque 存活引用 | 保持 entry、状态与所需代码可用，不授权业务接纳，也不要求每个 chunk 复制 library Arc |
| RuntimeRevision | 本 runtime 目录的已提交 revision | 管可发现项及退役登记；不代表 trust policy、consumer admission 或协议计划 revision |

同一根句柄不能偷偷交给未登记的另一 consumer。跨 consumer 共享须为接收方建立登记/引用并复核当前准入，或保持原 consumer 为唯一 admission owner；不能仅复制裸指针后声称都在撤销清单中。

目录持有的资源所有权和外部工作引用分开计数。retire 先移除可获取的目录引用，运行代记录仍可留作回收账本；登记表不因持有自身强引用形成永不归零的环。可观察数量至少区分根/计划持有者、派生工作/回调、后台任务、内部回收保留及依赖引用，不用一个 `Arc::strong_count` 解释全部寿命。

## 3. D：深 module 的 interface

扩展 module 对调用者隐藏包校验、内容固定、依赖求解、native 装载、拥有型登记和回收。下表是同一个 interface 的操作族；消费者不再自行组合 `dlopen + push_raw + deinit`。

| 操作族 | 输入 → 结果 | 线性化与副作用 |
| --- | --- | --- |
| inspect | 查询条件 → 纯数据候选/目录、generation 与 operation 状态 | 不为显示列表打开未知库；结果标明观察 revision，不许作为永久授权 |
| prepare / discard | 确切 source、host trust policy、预算、operation id → CandidateId、准备账本或结构化错误 | prepare 可产生受控 native/内存资源，**不是无副作用函数**；不改 live 目录、不启生产工作。discard 请求清理而非立即 drop |
| publish | CandidateId、expected RuntimeRevision → 已发布 generation/entry 集与新 revision | 当前政策及候选依赖复核后一次提交目录；锁内无插件代码。失败不改变原目录，但候选清理仍有独立状态 |
| consumer 登记/获取/确认 | 登记存在期、exact EntryId → 根句柄；notice → 覆盖该 notice 的 admission 确认 | 登记与根获取在同一准入同步点留下可追踪关系；consumer 自己串行化计划发布与新工作接纳 |
| retire / observe retirement | GenerationId、expected RuntimeRevision、退役请求 → 停新获取、consumer 确认、排空和回收进度 | runtime owner 汇总共享消费者，不由任一协议单独释放共享代；最终回收异步可观察 |

宿主信任政策更新是独立输入：更新后影响 prepare/publish/acquire，并生成相应撤销 notice；不借 RuntimeRevision 数值相同推导仍获信任。通知可排队，但查询面必须能列出未确认 consumer；通知丢失或接收方离线不能假作确认。

测试与产品跨同一 interface：受控静态 fixture adapter 用于确定性错误/顺序测试，真实签名 native adapter 验证装载与 ABI；前者不伪造动态 generation，也不能代替后者通过 UP1/UP2。删除该 module 后，摘要绑定、注册所有权、撤销同步及回收拓扑将重新散落到每个 consumer，故它不是薄 loader facade。通用实现进入 Around 上游；Loimi 只保留 trust policy 注入、协议 SDK/adapter 和用例装配。

## 4. D：成功路径

### 4.1 首次加载、发布、使用

以扩展 A 提供 Slot S 的 entry，依赖 D 为例；S 可由宿主或 D 定义。

1. 宿主准备版本化 Slot 合同；consumer C 建立登记。纯数据索引解析 A 的确切材料，验证签名和依赖图，预留候选/内存预算。
2. 准备 D，再准备 A；可复用的已存在 D 持有精确代引用，不按同名“最新”临时借用。新依赖与 A 先处于私有候选集合，不污染 live Register。
3. 平台 adapter 固定实际加载材料，open；记录已映射对象和装载期状态，再核对导出声明。显式 init 成功后调用 factory；每次返回的拥有型 entry 先登记到候选账本，再进行下一步。
4. 候选确认必需 Slot/entry 完整、所有初始化与创建结果可清理、依赖仍存活、无生产动作，得到 Prepared。共享依赖只增引用；重复请求不重复初始化同一运行代。
5. publish 复核当前政策、候选有效性、依赖与 expected RuntimeRevision；构造好的目录记录一次提交。需要共同发布的新依赖形成一个闭合 runtime 发布集合；已独立发布的共享依赖保持原状态。此局部原子性不涵盖 OS open 或消费者计划。
6. C 按返回的 EntryId 获取根句柄。检查准入与登记根引用在同一 runtime 同步点完成；根一旦返回，撤销清单必能找到 C。此处不调用插件 factory 或 probe。
7. C 在锁外用 typed SDK 建立自己的 standby 处理计划和实例，按本域规则发布。候选携带精确根/依赖与准入状态；runtime 发布不替它开始业务。
8. 工作在 C 的 admission 点被接纳，固定该工作所需快照。动态 adapter 从计划持有者派生 lease，之后在协议要求的串行/并发规则下调用 entry；runtime 不解析业务输入。必要的正常子操作沿同一拥有关系存活。
9. 工作完成后先结束所有可访问其状态的回调、释放插件实例和借用资源，再释放 lease；计划可继续接纳后续工作，直到 C 发布另一计划或停止该入口。

factory 必须明确区分 `Entry(拥有权与release合同)`、`End`、`Failure`。必需导出缺失与合法空集合不是同一结果；`push/adopt` 要么在调用前仍由候选拥有，要么明确转移给目标 owner。未知是否已接受时不得原指针重试。已接受 entry 的 destructor 不在目录锁内执行，也不依赖推测 stabby 内存偏移。

### 4.2 更新成功、旧代自然完成

C 仍用 A₁ 时，runtime 准备并发布 A₂；新目录可指向 A₂，A₁ 的精确句柄仍稳定。C 取得 A₂，完成本域非破坏准备后，以自己的 revision 发布新计划；新工作用新计划，已接纳工作继续持 A₁。另一 consumer Q 可以仍使用 A₁，C 的切换不能代 Q 停接。C 的旧计划不再接纳后释放其长期根引用，但旧工作、callback 或依赖引用尚在则继续保活。

运行代管理 owner 按明确退役策略或请求协调所有 consumer，并满足回收条件后进入最终回收；正常自动退役不增加逐次人工批准。独占业务迁移不是上述成功路径的一步；若必须迁移，按 [应用状态合同](../../plugin-design.md#8-状态关联与业务保存) 暂停相应写入者、提交所有权并执行应用恢复，不让 runtime 解释业务 schema。

### 4.3 正常退场及共享依赖

1. runtime retire 移除 A₁ 的新根获取入口并递增目录 revision；此时已存计划仍可能接新工作，状态报告为“停新获取，consumer 协调中”。
2. 各 consumer 在自己的 admission 同步点替换/停止旧计划，确认此后不再由缓存快照派生新工作；已接纳工作及其完成所必需的子操作继续。consumer-specific 后台生产者一并停止新生产，但不能关闭完成旧工作的依赖通道。
3. 通知相关 generation 的合作 stop，停止新增后台任务；工作及可访问实例的回调退出后，在实例自身 lease 仍有效时析构实例，再归还其 lease。排空外部缓冲/任务。共享 provider D 仍服务其他代时，不停止 D 的全局工作；需要 D 的消费者先完成析构/deinit，再归还该依赖引用。
4. 根、计划、实例等外部使用已退出且初始化状态允许清理后，由内部回收 owner 执行 entry 析构及该代最终 deinit；各执行一次、在锁外，并保持其调用所需依赖。成功后释放 metadata、library 及本代依赖；provider 自己满足条件才回收。
5. 观察面区分“运行时资源已安全释放”和“OS 映射确实消失”。其他 loader 引用或平台保留策略可能令映射仍在；不能仅因调用了 close 就报告物理 unmap 已证。这也不是重新接纳该代的许可。

## 5. D：状态、准备账本与撤销时序

### 5.1 不用一个 active 标志覆盖所有状态

| 状态维度 | 合法转换与条件 | 可观察结果 |
| --- | --- | --- |
| 候选 | Received → Verified → Mapped → InitReady → EntriesReady/Prepared → Published；检查失败转 Rejecting/Disposing | 每一阶段记录开始/完成，只有清理确认结束才为 Rejected/Disposed |
| 目录 | 未发布 → Published → RootsClosed | 发布后不再叫候选；普通 retire 关目录不等于 consumer 已静默 |
| consumer admission | Serving → StoppingNew → NoNewWork → Drained | NoNewWork 的确认对应具体 notice/generation 集和 consumer 存在期；Drained 还需已接纳工作退出 |
| 资源回收 | Live → Stopping → Draining → Finalizing → Released | stop 先于等待工作归零；Released 需析构/deinit/资源释放完成证据 |
| 保留异常 | 任一已执行 native 阶段 → Quarantined；确认安全后续接清理 | 不自动恢复 admission、不重跑未知是否已执行的 init/deinit；保留所有可达代码与状态 |
| 信任资格 | 当前允许 → 撤销/不再允许；以后重新认可属于新政策决定 | 不因目录 revision 未变而忽略撤销，也不因重新认可自动复活旧候选/计划 |

runtime 保存 **准备账本**，而不是只保存一个 future：

| 账本项 | 何时确立 owner | 取消/失败的收口 |
| --- | --- | --- |
| 材料及预算 reservation | 纯数据验证开始 | 归还本次 reservation；共享内容缓存按缓存策略处理，不删除其他运行代使用的材料 |
| 依赖引用及动态 Slot provider | 拓扑准备/复用成功时 | 只归还本候选的引用，不按 dependency name 调卸载 |
| native mapping 与元数据 | open 成功时，init 前记录 | 装载期任务/状态不能证明已结束则保留；ABI 拒绝不直接证明 dlclose 安全 |
| 初始化阶段 | 调 init 前记 InitStarted，返回后记 Ready/FailedClean/FailedNeedsCleanup | 插件需声明部分初始化清理入口或失败已自清理的确认；不能对未知部分状态盲调完整 deinit |
| factory entry | 每次返回成功并接管后 | 按创建关系逆序释放，exactly one owner；失败次数不能把已获 entry 从账本抹掉 |
| 后台任务/回调/保留缓冲 | 暴露可逃逸引用或启动任务前 | 记录完成义务；取消只请求退出，确认前保持相关对象和代码 |

账本只能记录经合同取得的资源，不能枚举受信任 native 任意隐蔽分配。若初始化无法给出可信完成/清理状态，停在 Quarantined；不能把“返回错误”视为无副作用证明。

### 5.2 撤销与 consumer 登记不能漏窗

设信任政策由 q₀ 更新至 q₁，A 或其依赖 D 被撤销：

1. runtime 在自己的准入同步点发布 q₁，拒绝新的相关 open/publish/acquire，标记相关 candidate 失效；已有映射的初始化事实保留。生成 notice，列确切 generation/依赖闭包和受影响登记。
2. `register+acquire` 与该点串行：获取在先，则登记必进入受影响集合；撤销在先，则获取失败。派生引用继承 consumer，不能在二者之间悄悄创建未登记 owner。
3. C 收到 notice，在自己的 admission/计划发布同步点，使所有受影响 active 与 prepared 计划不能再选用/发布，然后确认 `NoNewWork(notice, consumer_incarnation, affected_set)`。确认前已接纳的单位另列 drain/cancel 范围；不要求 runtime 识别它们的协议。
4. candidate 即使在 q₀ 下构造完成，确认后的 publish 也必须拒绝。C 不能用“我还持有 lease”绕过失效；已排队但未 admission 的输入不能补记为旧工作。
5. runtime 只在已关闭新获取、所有受影响 consumer 对该 notice 完成确认后报告 `NewWorkStopped`。未确认、关闭中或丢通知的登记仍列出；登记关闭只有在根与派生引用均退出后才完成，不能靠删除登记伪造排空。

这是两个同步点之间受预算约束、可报告未完成的协调，不是全系统瞬时撤销。确认之间可能仍有按旧计划接纳的工作，须可见；返回确认后绝不能再从旧 candidate 复活。确认丢失可以用相同 notice 查询/重传，过期存在期的确认不作用于新登记。

## 6. D：错误、并发、预算与恢复

所有可返回的 operation result 包含 operation id/作用域、阶段、确切 artifact/generation（若已分配）、期望/实际 revision、已产生资源或副作用、剩余清理、当前状态及允许的下一操作；不得只返回 null/false 或把请求路径当实际加载对象。

| 错误类别 | 数据与后续行为 |
| --- | --- |
| package-invalid / digest-mismatch / signature-invalid / signer-unaccepted / revoked | 指出材料与拒绝依据；open 前拒绝不得调用原生初始化；已 open 后的政策变化另记先前执行和清理 |
| dependency-missing / version-conflict / slot-contract-mismatch / dependency-cycle | 给出失败的依赖边与要求/实际身份；不以相同名称静默替换，也不无限递归 |
| native-open-failed / export-mismatch / init-failed / factory-failed | 分开 OS 加载、导出声明和显式调用；保留初始化阶段及清理状态。native abort/UB 无法保证返回此结构化错误 |
| stale-runtime / consumer-invalid / candidate-invalid / busy | 返回实际 revision 或冲突 owner/notice；重新观察可重规划，不自动重做不可逆步骤 |
| budget-exceeded / stop-timeout / cleanup-incomplete | 返回具体预算或尚活资源；取消/超时不表示线程退出，不能提前释放依赖 |

**并发合同。** 重复相同 operation id 与相同输入在其声明存在期内查询已有进度/结果；异输入冲突。独立请求同时准备同一材料时可共享已完成依赖、合并等待或返回 busy，不能重复 init 同一映射；循环依赖与并发占用分报，不沿用当前同一 loading-name 一律称 circular 的错误。publish/retire 的目录 CAS 和 consumer 的计划 CAS 各管自己的对象。锁内只检查/交换拥有型记录；factory、probe、生命周期通知、析构、deinit 均在锁外，回调的管理请求入队，不重入装卸事务。

**完成合同。** 异步 operation ID 带所属 generation、owner 存在期（候选或 consumer）与本地序号；每项完成义务只有一个 terminal owner。取消后，晚到/重复通知不再执行业务或重复释放同一资源；尚在执行的 callback 自己持有 lease，不能在排队了一条“完成”消息时就析构其 context。资源回收由已确认退出驱动，不序列化指针/回调伪造迁移。协议动作是否已提交及业务补偿仍由 consumer/应用解释。

**预算合同。** 分别限制包/metadata/依赖图规模、factory entry 数、并发候选、已映射总量/并存代、每 consumer 的根与派生资源、管理/完成队列和准备/退场等待时间。隔离/残留 generation 计入总预算；达到上限拒绝进一步更新并报告，不能无限累积或强卸旧代。保留 stop/完成的控制进展路径；实现阈值需按目标平台冻结并测量，软件预算不是 native 内存或 CPU 沙箱。

**重启合同。** native 指针、根/lease、candidate token 和 consumer 登记只在当前进程存在期有效；不得从磁盘恢复为可调用引用。可持久化的是材料、期望目录及诊断结果，重启仍须按当前政策重新准备。进程异常退出不证明外部业务副作用已回滚；已应用但响应丢失的操作为 unknown 时，由对应应用恢复，不盲重放 init、业务写入或自动化。

## 7. D：输入 → 可观察结果的验证向量

下列 EX-* 为本模型细化向量，补充而不替代原 UP1–4/P1–11/N1–10；全部未执行。fixture 保存真实输入、各事件序列、分配/释放记录、目录 revision、消费者状态与实际材料 digest。签名/装载/ABI 项必须用独立构建的真实库，不靠计数 Register 或 mock 自证。

| 向量及输入 | 预期可观察结果 | 原门槛 |
| --- | --- | --- |
| EX-01 正常首次使用：有效 A→D，S 由 D 提供；C 获取并完成一个实例 | 图先解析 Slot provider；D init/factory 完成后再准备 A，且每代 init 先于自己的 factory；publish 前 live 目录不见候选。C 获 exact entry 后才发布本域计划；调用结果符合 fixture，实例/回调退出后各释放一次 | UP1/2/3，P2/3 |
| EX-02 两 consumer 共享 A/D；C 更新到 A₂，Q 仍用 A₁ | C 新工作用 A₂、旧工作继续 A₁；Q 不被停用。C 清理不 deinit A₁/D；Q 及全部依赖使用者退出后才按拓扑清理 | UP2/3/4，P4/8，N7 |
| EX-03 path X 与 index 同名旧 Y；输入指定 X 的 digest | 成功结果必须指向 X 的实际材料；若选择/兼容冲突则明确拒绝。不能返回成功却加载 Y，不能把文件 stem 当包身份 | UP1/3，P1/3 |
| EX-04 签名失败、校验后换 bytes、依赖解析到未认可库 | 在可预检拒绝路径 native 初始化计数为零；错误列具体 artifact/依赖边。平台无法固定解析时该能力未通过，不先 load 后补说安全 | UP1，P1 |
| EX-05 包声明通过，open 后导出 SDK 不匹配 | 记录 open 可能执行的装载期初始化；显式 init/factory 不调用、目录不发布；按装载期清理证据释放或 quarantine，不宣称零执行 | UP1/2，P2 |
| EX-06 prepare 后撤销 D，C 尚未发布；另一次根获取与撤销竞态 | 获取前完成则 C 必在清单，获取后则拒绝；C 对 notice 确认后旧 candidate 不能发布。未确认 Q 时结果仍是 coordinating，而非全局 stopped | UP1/4，P3/8，N7 |
| EX-07 A init 部分失败，D 已供 Q 使用；另有 entry 已创建后 factory 失败 | 账本明确 InitStarted/Ready 与已获 entries；只调用该阶段允许的清理，entry 单次 release；D 只减候选引用，不被卸载。未知清理结果保留资源 | UP2/3，P3/8 |
| EX-08 A 后台任务只在 stop 后退出，完成 callback 延迟/重复 | stop 在等待任务归零前触发；等待中 library/entry/context 全部有效；晚通知不重做业务/重复 release，callback 真退出后才终结，deinit 最后一次 | UP3/4，P8，N10 |
| EX-09 两 publish 使用同一 RuntimeRevision，另含 Slot 冲突或环 | 最多一个 CAS 成功，另一个 stale；无半目录。Slot 身份冲突/环有具体边，非破坏失败不影响旧目录，不用旧 `push_raw` 补写部分候选 | UP3，P3 |
| EX-10 root 关闭但 C 旧计划仍接新工作；C 随后确认停接 | 前段报告 roots-closed/consumer-serving，不伪报 drained；确认后缓存旧计划不能接新单位，确认前已 admission 工作及完成子操作仍可用 | UP4，P8，N7 |
| EX-11 destructor 需要 D，且退场超时或 deinit 状态未知 | A 的析构/deinit 结束前 D 保活；超时保留可达闭包并计入预算，禁止重复盲调 deinit。后续有完成证据可续接清理，否则保留/受控重启 | UP2/3/4，P8 |
| EX-12 consumer 重建、旧确认晚到；进程重启后重用 token | 旧存在期的确认/token 不授权新 owner，不复活 candidate。新登记/重新加载复核当前政策，unknown 外部副作用不自动重放 | UP1/4，P3/8 |
| EX-13 factory 永不 End、候选总量耗尽、重入 probe 请求管理变更 | entry 数/候选限额产生明确失败并进入清理；同步 native 卡住仍报告保留而非抢占。probe 在拥有型快照外层锁释放后运行，管理请求排队，无锁内装卸 | UP2/3/4，P5/8/9 |

## 8. U：实施前仍须闭合

- 签名算法/规范化格式、key-store 与信任更新来源；各目标平台实际 native 依赖解析、符号相互影响、同 bytes 重开和不同版本并存。`RTLD_LOCAL` 的配置事实不能替代隔离证明。[S14]
- 拥有型 Register/entry 的真实 stabby ABI、typed release、布局与 allocator；新 factory/init/partial-cleanup/stop 合同及二进制版本迁移。原 audio SDK 的 `assume_static` 使用者也须改用正确 owner，不仅替换 loader。
- consumer 登记、根获取、notice/ack 的原子记录与关闭协议；候选图发布、通知背压、callback 退出及共享依赖回收。顺序表是设计，不是已有同步原语实现。
- 运行预算和性能数值，以及同进程失效的部署恢复措施。原生 abort、UB 或死循环不由类型检查、超时或签名治愈；无强制 sandbox 保证。

通用 package admission、图与拥有型注册、生命周期/错误协议及宏修复由 Around 上游承担；Loimi 的协议 adapter 定义工作 admission/终态、应用定义业务状态与保存。全部 Loimi 自有程序源码采用 Rust；原参考只读，正式实施才按 [上游优先决定](../../adr/0003-upstream-first.md) 在贡献副本准备修复与回归。现有 tests 只作来源 fixture；与“活引用仍立即 deinit”有关的断言须修订，不能当作新安全合同的兼容性目标。[S13]

## 源码索引

[S1]: </home/vcup/projects/around/crates/around-engine/src/pipeline.rs#L289-L298>
[S2]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L320-L335>
[S3]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L616-L732>
[S4]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L63-L207>
[S5]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L755-L986>
[S6]: </home/vcup/projects/around/crates/around-engine/src/pipeline.rs#L1043-L1118>
[S7]: </home/vcup/projects/around/crates/around-extensions-macros/src/lib.rs#L161-L199>
[S8]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L988-L1071>
[S9]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L1108-L1422>
[S10]: </home/vcup/projects/around/crates/around-extensions/src/cabi.rs#L95-L176>
[S11]: </home/vcup/projects/around/crates/around-engine/src/ipc/handlers.rs#L272-L356>
[S12]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L453-L486>
[S13]: </home/vcup/projects/around/crates/around-extensions/tests/framework_tests.rs#L216-L275>
[S14]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L43-L59>
[S15]: </home/vcup/projects/around/crates/around-audio-sdk/src/codec.rs#L593-L616>
[S16]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L214-L318>
[S17]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L531-L580>
[S18]: </home/vcup/projects/around/crates/around-extensions/src/lifecycle.rs#L135-L157>
[S19]: </home/vcup/projects/around/crates/around-extensions/Cargo.toml#L13-L18>
[S20]: </home/vcup/projects/around/Cargo.toml#L59-L64>
[S21]: </home/vcup/projects/around/crates/around-audio-sdk/src/codec.rs#L210-L237>
[S22]: </home/vcup/projects/around/crates/around-extensions/tests/framework_tests.rs#L516-L555>
[S23]: </home/vcup/projects/around/crates/around-extensions/src/lib.rs#L429-L446>
[S24]: </home/vcup/projects/around/crates/around-audio-sdk/src/codec.rs#L524-L549>
