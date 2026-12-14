# R2 探针二：Aya map-in-map 双槽（`ArrayOfMaps<PerCpuArray<u64,1>,2>`）实测

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

**研究日期**：2026-12-08
**研究问题**：Loimi R2 的代际切换数据面（double-buffer / 两槽轮换）能否用 Aya 0.16.0 的 `ArrayOfMaps` 在本机内核上真正跑通——eBPF 侧融合查询、userspace 建 inner map 与 `set`/`get`、BTF `inner_map` 模板、TCX attach、双槽切换开关、detach 后计数冻结。
**上游文档**：[`r2-aya-toolchain.md`](./r2-aya-toolchain.md)（固定版本与构建 flags）、[`r2-aya-tc-probe-run.md`](./r2-aya-tc-probe-run.md)（探针一真实 KVM 证据）、[`../adr/0003-upstream-first.md`](../adr/0003-upstream-first.md)。

**证据等级**：`[P]` 本机实际执行并观察（编译、`BPF_MAP_CREATE`、`BPF_MAP_UPDATE_ELEM`、TCX attach、真实流量、map ID、verifier 统计、负向 syscall）· `[S]` 本机 crate 源码核对（`~/.cargo/registry/src/.../aya-0.16.0`、`aya-ebpf-0.3.0`、`aya-obj-0.6.0`）· `[NV]` 未验证。

**范围声明**：本文是**工具链与 API 可行性实测**，不是产品实现，也不是 KVM 证据。实验代码只存在于仓库外的临时 workspace（`/var/tmp/r2map/`），未改动 Loimi 的 `crates/`、`Cargo.toml`、`Makefile`、`mk/`。真实 KVM 的 map-probe 证据归 task-24（`r2-map-in-map-run.md`）。

---

## 结论摘要

**结论先行：Aya 0.16.0 / aya-ebpf 0.3.0 的 `ArrayOfMaps<PerCpuArray<u64,1>,2>` 双槽方案在本机完整跑通——BTF `inner_map` 模板自动建 outer、userspace 自建两个 inner map 并装进两个槽、eBPF 融合查询按槽累加、切槽后旧槽冻结且新槽增长、detach 后两槽均冻结。方案可用，但有六个必须显式处理的 API 事实（§5），其中四个会导致「编译通过但运行时行为错」或「直接 `NotLoaded`」。**

六条决定性事实：

1. **eBPF 侧融合查询存在且语义正确**：`ArrayOfMaps::get_value_ptr_mut(outer_index, inner_key)` 返回 `Option<*mut V::Value>`，把 outer + inner 两次 `bpf_map_lookup_elem` 合成一次调用；编出的程序 verifier `verified_instruction_count=39` [P]。
2. **inner key 类型必须是 `&u32`**：`PerCpuArray` 的 `Key = u32`，所以 `inner_key` 写 `&0u32`。这是 `MapDef` 关联类型推出来的，不是 `usize`/`u64` [P/S]。
3. **loader 自动建 inner 模板 map**：`aya` 从 BTF `values` 指针解出 `inner_def`，先建一个临时 inner map 取 fd 作为 `inner_map_fd` 传给外层 `BPF_MAP_CREATE`，然后 drop。实测 `loaded_maps()` 只看到 outer 与 `ACTIVE_SLOT`，**看不到 `.inner`**——模板是瞬态的，不能靠 map ID 观察它 [P]。
4. **userspace inner map 不需要 BTF fd**：`PerCpuArray::<MapData,u64>::create(1, 0)` 直接建（`impl_creatable_map!`），`set` 装进槽用 `ArrayOfMaps::set(slot, &inner, 0)`，取回用 `get(&slot, 0)` [P]。
5. **双槽切换由另一个 map 承载**：`ACTIVE_SLOT: Array<u32,1>`；改它即可切槽。实测 slot0 6→6（冻结）、slot1 0→6（增长），detach 后再 ping 两槽均不变 [P]。
6. **四个必踩的 API 缺口**：`SchedClassifier` 不自动 `load()`（否则 `ProgramError::NotLoaded`）；`attach` 的接口参数是 `NetworkInterface::Name(c"lo")` 而非 `&str`；`take_link` 才能解掉 program 对 `bpf` 的 `&mut` 借用；typed map 句柄没有 `info()`/`fd()`，取 map ID 必须先 pin 再 `MapInfo::from_pin` [P]。

---

## 1. 固定版本与本机环境（延续探针一）

版本组合与探针一完全相同，此处只记录本次实际使用到的部分 [P]。

| 项 | 实测值 |
| --- | --- |
| `aya` | `=0.16.0`（`ArrayOfMaps`、`PerCpuArray`、`MapInfo`、TCX） |
| `aya-ebpf` | `=0.3.0`（`btf_maps::ArrayOfMaps`/`PerCpuArray`/`Array`、`get_value_ptr_mut`） |
| `aya-obj` | `=0.6.0`（`Object::parse`、`Map::inner()`） |
| `bpf-linker` | `0.13.0`（LLVM 23.1.5，与 rustc 1.100.1 内建 LLVM 同版本） |
| rustc / cargo | `1.100.1` / `1.100.1`，Arch Linux，无 rustup |
| kernel | `7.3.6-arch1-2`（x86_64），`/sys/kernel/btf/vmlinux` 存在 |
| CPU 数 | **12**（per-CPU 值必须 12 槽，否则 `PerCpuValues::try_from` 报 `value_len != nr_cpus`） |
| 权限 | `sudo -n` 免密；`kernel.unprivileged_bpf_disabled=1`，加载需 root |
| bpffs | 已挂载 `/sys/fs/bpf` |

**构建产物**：`target/bpfel-unknown-none/release/map-probe-ebpf`，ELF64-BPF，`75040` 字节，`sha256=c43a342f325a341874ebe12061fbcb7fc464e0f4d947254439521a92bc942982`。段表含 `.text`、`classifier`、`.relclassifier`、`license`、`.maps`(0x50)、`.BTF`、`.rel.BTF`、`.BTF.ext`、`.rel.BTF.ext` [P]。

**路径说明（2026-12-09 更新，不改写历史实测）**：本文 `target/` 下的产物与 §8 命令输出均属于当时 `/var/tmp/r2map` 实验，不是当前入口。当前 map probe 经 `probes/Cargo.toml` 与 `--target-dir target/probes` 构建：eBPF 产物为 `target/probes/bpfel-unknown-none/release/loimi-map-probe-ebpf`，userspace 产物为 `target/probes/{debug,release}/loimi-map-probe`。

## 2. 构建 flags（与探针一一致，无新增）

```bash
RUSTC_BOOTSTRAP=1 \
RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
__CARGO_TESTS_ONLY_SRC_ROOT=<repo>/artifacts/probe-toolchain/sysroot/lib/rustlib/src/rust/library \
cargo build --release --target bpfel-unknown-none -p map-probe-ebpf -Z build-std=core
```

三点必须注意 [P]：

- **`-Clink-arg=--btf` 不可省**。缺它 bpf-linker 会剥 debug info，产物无 `.BTF`，则 map-in-map **完全不可用**（inner template 只存在于 BTF），比探针一缺 BTF 的后果严重得多：`Object::parse` 里没有 `inner_def`，`Ebpf::load` 直接报 `MapError::MissingInnerMapDefinition`。
- **本机 crates.io 不可用**，必须 `--offline` + 复用 `artifacts/probe-toolchain` 里已缓存的 `rust-src`；否则 `cargo` 会在 `Updating crates.io index` 上反复超时失败。
- **`/tmp` 是 7.7G tmpfs 且已用 81%**。在 `/tmp` 下编译 `-Z build-std=core` 会中途 `Disk quota exceeded (os error 122)`。构建目录必须放在真实磁盘上（本文实验用 `/var/tmp/r2map`）。

## 3. 最小代码 shape（实测可编译可加载）

### 3.1 eBPF 侧

```rust
#![no_std]
#![no_main]

use aya_ebpf::{
    btf_maps::{Array, ArrayOfMaps, PerCpuArray},
    macros::{btf_map, classifier},
    programs::TcContext,
};

// outer：2 个槽；inner 模板类型 PerCpuArray<u64,1>
#[btf_map]
pub static SLOT_COUNTER: ArrayOfMaps<PerCpuArray<u64, 1>, 2> = ArrayOfMaps::new();

// 当前生效的槽号
#[btf_map]
pub static ACTIVE_SLOT: Array<u32, 1> = Array::new();

#[unsafe(link_section = "license")]
#[unsafe(export_name = "map_probe_license")]
static LICENSE: [u8; 13] = *b"Dual BSD/GPL\0";

#[classifier]
pub fn map_probe_ingress(_ctx: TcContext) -> i32 {
    let slot = ACTIVE_SLOT.get(0).copied().unwrap_or(0);
    if let Some(counter) = SLOT_COUNTER.get_value_ptr_mut(slot, &0u32) {
        unsafe { *counter = (*counter).saturating_add(1) };
    }
    aya_ebpf::bindings::TC_ACT_OK
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! { loop {} }
```

要点：

- `#[btf_map]`（**不是** `#[map]`）才能产生 `.maps` 段里的 BTF 定义；`ArrayOfMaps` 的 `values: [*const V; 0]` 字段是 inner template 的唯一载体，`btf_map_def!` 宏把它排在 `map_flags` 之后、`pinning` 之前，libbpf 兼容位置 [S]。
- inner template **不能**用 `Pinned<M>`（`#[btf_map(pin_by_name)]`）——Aya 文档明确「Inner-map templates must use the original, unpinned map type」，且 `parse_btf_map_struct(is_inner=true)` 会拒绝 inner 上的 `pinning` 字段（`BtfError::InnerMapCannotBePinned`）[S]。
- 反过来，outer **可以** `#[btf_map(pin_by_name)]`；此时 loader 走 `create_pinned_by_name` 路径，仍然先建 inner 模板再建 outer [S]。

### 3.2 生成的 BPF 指令（实测反汇编）

`map_probe_ingress` 主体是两次 `bpf_map_lookup_elem`（`call 0x1`）：先查 `ACTIVE_SLOT`（key 放 `r10-4`），用读出的 `w6` 作为外层 key 放进 `r10-8` 再查 `SLOT_COUNTER`，返回值做 `saturating_add` [P]：

```text
 4: r1 = 0x0 ll        R_BPF_64_64 ACTIVE_SLOT
 6: call 0x1                       ; bpf_map_lookup_elem(ACTIVE_SLOT, &key0)
 8: w6 = *(u32 *)(r0 + 0x0)
 9: *(u32 *)(r10 - 0x8) = w6
12: r1 = 0x0 ll        R_BPF_64_64 SLOT_COUNTER
14: call 0x1                       ; bpf_map_lookup_elem(SLOT_COUNTER, &slot)
20: call 0x1                       ; bpf_map_lookup_elem(inner, &0u32)
22: r1 = *(u64 *)(r0 + 0x0)
23: r1 += 0x1
```

`20:` 处的第二次 inner 查询用的是 `.rodata.cst4` 里的常量 `0u32` 作为 key，来自 `&0u32` 的常量提升——这解释了为什么 inner key 必须显式取地址写成 `&0u32`。

### 3.3 userspace 侧

```rust
type Outer = ArrayOfMaps<MapData, PerCpuArray<MapData, u64>>;
type Inner = PerCpuArray<MapData, u64>;

let mut loader = aya::EbpfLoader::new();
loader.verifier_log_level(aya::VerifierLogLevel::STATS);
let mut bpf = loader.load(&bytes)?;

// 1) 先 take_map，避免与 program 的 &mut bpf 借用冲突
let mut outer: Outer = Outer::try_from(bpf.take_map("SLOT_COUNTER").unwrap())?;
let mut active: Array<MapData, u32> =
    Array::try_from(bpf.take_map("ACTIVE_SLOT").unwrap())?;

// 2) 自建两个 inner map（不需要 BTF fd）
let cpus = aya::util::nr_cpus().map_err(|(_, e)| e)?.get() as usize;
let mut inner_a = Inner::create(1, 0)?;
let mut inner_b = Inner::create(1, 0)?;
inner_a.set(0, PerCpuValues::try_from(vec![0u64; cpus])?, 0)?;
inner_b.set(0, PerCpuValues::try_from(vec![0u64; cpus])?, 0)?;

// 3) 取 kernel map ID：先 pin，再 MapInfo
inner_a.pin("/sys/fs/bpf/loimi-map-probe/slot0")?;
let slot0_id = MapInfo::from_pin("/sys/fs/bpf/loimi-map-probe/slot0")?.id();

// 4) 装槽
outer.set(0, &inner_a, 0)?;
outer.set(1, &inner_b, 0)?;

// 5) 读值：per-CPU，必须跨 12 个 CPU 求和
let inner = outer.get(&0, 0)?;                 // PerCpuArray<MapData,u64>
let total: u64 = inner.get(&0, 0)?.iter().copied().sum();

// 6) 切槽
active.set(0, &1u32, 0)?;
```

## 4. 实测证据

### 4.1 静态解析：BTF 里的 inner template（`aya_obj::Object`）

`obj.maps` 实测输出 [P]：

```json
[
  {"name": "SLOT_COUNTER", "map_type": 12, "key_size": 4, "value_size": 4, "max_entries": 2,
   "section_kind": "BtfMaps",
   "inner": {"map_type": 6, "key_size": 4, "value_size": 8, "max_entries": 1}},
  {"name": "ACTIVE_SLOT",  "map_type": 2,  "key_size": 4, "value_size": 4, "max_entries": 1,
   "section_kind": "BtfMaps", "inner": null},
  {"name": ".rodata.cst4", "map_type": 2,  "key_size": 4, "value_size": 4, "max_entries": 1,
   "section_kind": "Rodata",  "inner": null}
]
```

- `map_type 12` = `BPF_MAP_TYPE_ARRAY_OF_MAPS`，`map_type 6` = `BPF_MAP_TYPE_PERCPU_ARRAY`，`map_type 2` = `BPF_MAP_TYPE_ARRAY`。
- **outer 的 `value_size` 被强制为 4**：BTF 里声明的是 `ArrayOfMaps<...>`，`parse_btf_map_struct` 在解析 `values` 之后无条件 `map_def.value_size = size_of::<u32>()`——即 inner 槽位存的是 fd（u32）[S][P]。
- `inner()` 是非 map-of-maps 返回 `None` 的朴素入口（`Map::inner() -> Option<Map>`），inspect 用它即可判定「是否 map-in-map」与「inner 模板形状」，无需自写 BTF 解析 [P]。
- `.maps` 段本体实测为 **80 字节全 0**（2 个 40 字节占位结构），说明**所有真实的 map 参数都在 `.BTF`，`.maps` 只剩符号占位**——任何「读 `.maps` 段做校验」的 inspect 实现都会读到全零并误判 [P]。

### 4.2 加载：inner 模板变成真实 map，且是瞬态的

load 后立即枚举 `aya::maps::loaded_maps()`（按 id ≥ outer 过滤）[P]：

```json
[{"id": 2572, "name": "SLOT_COUNTER", "map_type": "Ok(ArrayOfMaps)",
  "key_size": 4, "value_size": 4, "max_entries": 2}]
```

只有 outer 一个。`SLOT_COUNTER.inner` 这个模板 map **创建即用、用完即关**，不出现在 ID 空间里。因此「用 map ID 表证明 inner 模板存在」这条常见验证思路**不成立**；证明点必须落在 `Object::parse` 的 `inner()`（静态）或 `outer.set()` 是否被内核接受（动态）上。

外层 `MapInfo`（`MapInfo::from_id`）实测 [P]：

```json
{"id": 2572, "map_type": "Ok(ArrayOfMaps)", "key_size": 4, "value_size": 4, "max_entries": 2}
```

注意 `MapInfo` **没有** `inner_map_id` 字段（本机 `bpf_map_info` 结构里不存在该成员），Aya 也不提供 inner 查询 API——inner 关系只能靠 `ArrayOfMaps::get()` 拿到句柄后 `MapData::info()`（本实验）或 pin 后 `MapInfo::from_pin` [S][P]。

### 4.3 两个 inner map 的 kernel 身份

```json
"inner_map_ids": {"slot0": 2573, "slot1": 2574},
"inner_info": [
  {"id": 2573, "map_type": "Ok(PerCpuArray)", "key_size": 4, "value_size": 8, "max_entries": 1},
  {"id": 2574, "map_type": "Ok(PerCpuArray)", "key_size": 4, "value_size": 8, "max_entries": 1}
]
```

与 BTF inner 模板（`map_type 6`、`key 4`、`value 8`、`max_entries 1`）逐项一致 [P]。这正是内核接受 `set()` 的前提：`BPF_MAP_TYPE_ARRAY_OF_MAPS` 的更新会按 outer 创建时记录的 `inner_map_meta` 做 `map_meta_equal` 校验。

### 4.4 双槽切换与 detach（真实 `lo` 流量，ping 3 包，12 CPU）

| 阶段 | slot0 | slot1 | 说明 |
| --- | --- | --- | --- |
| before | 0 | 0 | 两槽都已装入，值为 0 |
| ping #1（active=0） | **6** | 0 | 只有 slot0 增长 |
| 切槽 `ACTIVE_SLOT=1` → ping #2 | **6** | **6** | slot0 冻结、slot1 增长 |
| detach → ping #3 | **6** | **6** | 两槽均不再增长 |

`ping1_ok/ping2_ok/ping3_ok` 全 `true`（三次都真实有流量），`cpu_count=12`。每轮 3 个 ICMP 请求 → 计数 6，正好是 2×3：回环上请求与应答各触发一次 ingress，且每次只落到一个 CPU 槽 [P][估]。

**这正是 R2 双槽语义需要的证据**：切槽只改数据面选路，不动旧槽内容；detach 后计数完全冻结（不是「暂停」，是 0 增量）。

### 4.5 verifier / ProgramInfo / link

```json
"program_info": {"id": 4702, "verified_instruction_count": "Some(39)",
                 "map_ids": "Ok(Some([2570, 2572, 2569]))"},
"link_id": "SchedClassifierLinkId(FdLinkId(FdLinkId(10)))"
```

- `verified_instruction_count=39`：融合查询把两次 helper 调用压进同一函数体，verifier 只需一次性验证一条直线路径（对比探针一的 `PerCpuArray` 单查询是 23）。
- `map_ids` 三个：`ACTIVE_SLOT(2570)`、`SLOT_COUNTER(2572)`、`.rodata.cst4(2569)`。**outer 的 map ID 在 `map_ids` 里，inner 的不在**——内核只登记程序直接引用的 map。
- `verifier_log_level=STATS` 由 `EbpfLoader::verifier_log_level()` 设置；默认级别拿不到统计 [P]。

### 4.6 负向（V 取 `MapData` 绕过编译期类型检查后打到内核）

| 场景 | 内核/Aya 结果 |
| --- | --- |
| `set(0, &Array<u64>)`（inner 类型不符） | `` `bpf_map_update_elem` failed `` |
| `set(0, &PerCpuArray<u32>)`（value_size 不符） | `` `bpf_map_update_elem` failed `` |
| `get(&1, 0)`（槽 1 未装 inner） | `key not found`（`MapError::KeyNotFound`） |
| `get(&2, 0)`（越界） | `` the index is 2 but `max_entries` is 2 `` |

两点结论 [P]：

1. **内核会校验 `set` 进来的 map 是否匹配 inner 模板**，但 Aya 把错误压成 `SyscallError{call:"bpf_map_update_elem"}`，**不带 errno**（实际是 `EINVAL`）。CLI 必须在自己的错误里补上「inner map 类型/尺寸不符」的语义，否则用户只看到一句无信息量的 syscall 名。
2. 空槽 `get` 返回 `KeyNotFound` 而非 `OutOfBounds`：**槽存在但没装 map 是合法状态**。因此「双槽都装好」必须是显式前置断言，不能靠「get 不报错」推断。

## 5. 必须显式处理的 API 事实（全部实测踩到）

1. **`SchedClassifier` 不自动 load**。`bpf.program_mut("x")?.try_into::<&mut SchedClassifier>()` 之后必须 `program.load()?`，否则 `attach` 返回 `ProgramError::NotLoaded`。探针一（`probes/loimi-bpf-probe/src/runner.rs`）显式调用了 `.load()`，所以没踩到；本实验第一版漏了这一步，实测报 `NotLoaded` 后才补上——因此这条要在实现里当硬约束，不能靠「抄到 attach 就直接跑」。
2. **attach 的接口参数不是 `&str`**：`NetworkInterface::Name(c"lo")`（`&CStr`），或 `NetworkInterface::Index(u32)`；`&str` 不满足 `Into<NetworkInterface>`。
3. **`&mut bpf` 会被 program 长期借用**。`program` 是 `&mut SchedClassifier`，活到作用域结尾；这期间任何 `bpf.map_mut(...)` 都是第二次可变借用，编译失败。解法：`program.take_link(link_id)?` 拿 `SchedClassifierLink`（自有），再用 `aya::programs::links::Link::detach(link)` 显式 detach。
4. **typed map 句柄没有 `info()` / `fd()`**。`PerCpuArray<MapData, u64>`、`Array<MapData,u32>` 只暴露 map 操作；`info()` 和 `fd()` 在 `MapData` 上。取 map ID 的可行路径只有：pin 到 bpffs → `MapInfo::from_pin(path)?.id()`，或者自己持有 `MapData`（`bpf.take_map()` 返回的 `Map::PerCpuArray(MapData)`）。`MapInfo::new_from_fd` 是 `pub(crate)`，外部无法直接构造。
5. **`set` 的签名在两类 map 上不一致**：`Array::set(index: u32, value: &T, flags: u64)`（**取引用**，如 `&1u32`），`PerCpuArray::set(index: u32, value: PerCpuValues<T>, flags: u64)`（**按值**，不要 `&`）。混用直接编译错误。
6. **per-CPU 值必须覆盖全部 CPU**：`PerCpuValues::try_from(vec)` 要求长度恰好等于 `nr_cpus()`（本机 12），否则 `io::Error`「not enough values (…)」。且封包落在哪个 CPU 不确定，**读计数必须对 12 个槽求和**，只读 cpu0 会得到 0 或偏小值。

另有两个语义细节 [S][P]：

- `ArrayOfMaps::get(&index, flags)` **每次都新开一个 FD**，drop 时关闭。循环里反复 `get` 要注意 FD 耗尽。
- `ArrayOfMaps::get_value()`（eBPF 侧返回 `&V::Value`）只对 `SafeInnerLookup`（`Array`、`PerCpuArray`）可用；hash 家族刻意不实现，因为有 eviction 复用槽位。本方案的 `PerCpuArray` 满足条件，但**我们用的是 `get_value_ptr_mut`**（`impl V: MapDef`，任意 inner 类型），因为它需要 `*mut` 来累加。

## 6. 风险

| 风险 | 等级 | 证据/说明 |
| --- | --- | --- |
| inner 模板不可观测，验证易做假 | **高** | inner 模板 map 早于 outer 创建并立即 drop，不出现在 map ID 表；若 inspect 只查 outer 存在就宣称「map-in-map 可用」，则漏掉 inner 模板缺失。必须用 `Object::inner()` 静态断言 + `set()` 成功动态断言双证 [P]。 |
| `.maps` 段全零，误当损坏 | 中 | 实测 80 字节全 0。任何读 `.maps` 做参数校验的实现都会误报 [P]。 |
| inner 类型/尺寸错误被压成无 errno 的 syscall 失败 | 中 | §4.6。CLI 需自建语义化错误 [P]。 |
| `MissingInnerMapDefinition` 只在 load 期暴露 | 中 | 缺 `--btf` 或 inner 模板写错（如给 inner 加 `pinning`）时，`Ebpf::load` 直接失败，**编译期无任何提示**。构建期必须有 `Object::parse` + `inner().is_some()` 的 gate [S]。 |
| 12 CPU 耦合 | 中 | `PerCpuValues` 长度硬绑本机 CPU 数；KVM 客户机 CPU 数与宿主不同时，userspace `set` 会失败。探针必须以「客户机内 `nr_cpus`」为准，不能沿用宿主值 [P][估]。 |
| FD 泄漏 | 低 | `ArrayOfMaps::get` 每次新开 FD。双槽场景调用次数极少，风险可控 [S]。 |
| 单层嵌套上限 | 低 | `parse_btf_map_struct(is_inner=true)` 拒绝 inner 里的 `values`，报 `MultiLevelMapInMapNotSupported`；两层结构即上限，本方案正好两层 [S]。 |
| CO-RE 未使用 | 低 | 本实验与探针一相同，产物 `.BTF.ext` 无 `core_relo`，结论只覆盖「当前内核 + 当前 BTF」[P]。 |

## 7. 推荐的 CLI interface（给 task-23 实现者）

沿用探针一的 `plan / inspect / run` 三段，新增一个显式的装槽与切槽阶段，避免把 map-in-map 语义藏进 `run`：

```text
loimi-map-probe plan    --json
loimi-map-probe inspect --object <ELF> [--expect-sha256 <hex>] --json
loimi-map-probe run     --object <ELF> --iface <name> --evidence-dir <dir> --json
loimi-map-probe verify  --evidence <file> --json     # 冷读证据、重算不变式
```

`inspect` 必须断言（每项失败即非零退出）：

1. ELF64-BPF、`.BTF` / `.BTF.ext` / `license=Dual BSD/GPL` 存在；
2. `Object::parse` 后 `maps["SLOT_COUNTER"].map_type() == 12`、`max_entries() == 2`、`value_size() == 4`；
3. `maps["SLOT_COUNTER"].inner()` 为 `Some`，且 `map_type()==6`、`key_size()==4`、`value_size()==8`、`max_entries()==1`；
4. `ACTIVE_SLOT` 存在且 `map_type()==2`；
5. 无 `MultiLevel` 迹象（inner 不应再有 `inner()`）。

`run` 的阶段与不变式（每阶段写进证据 JSON，`stage` 字段失败即停）：

| stage | 断言 |
| --- | --- |
| `load` | `SLOT_COUNTER` 为 `ArrayOfMaps`、`max_entries==2`；`program_info.map_ids` 含 outer ID；`verified_instruction_count` 有值 |
| `install` | 两个 inner map 的 `MapInfo` 与 BTF inner 模板逐项相等；`set(0)`/`set(1)` 均成功；空槽 `get` 的 `KeyNotFound` 在装槽后消失 |
| `attach` | TCX link ID 非空；`query_tcx` 能查回同一 program |
| `slot0_growth` | `slot0_delta > 0` 且 `slot1_delta == 0` |
| `switch` | `ACTIVE_SLOT` 改成 1 后 `slot0_delta == 0` 且 `slot1_delta > 0`（旧槽冻结是**硬断言**，不是统计观察） |
| `detach` | detach 后仍能产生流量（正对照），且两槽 `delta == 0` |

两条 interface 决策建议：

- **`--slot` 只接受 0/1，越界在参数解析期拒绝**，不要依赖内核报「the index is 2 but max_entries is 2」。
- **计数一律输出 `{slot0, slot1, per_cpu: [12 项]}` 三元组**：「跨 CPU 求和」是可审计的不变式，只给总和会掩盖单 CPU 偏移。

## 8. 复现命令

```bash
# 构建（离线、磁盘目录、勿用 /tmp）
cd /var/tmp/r2map
RUSTC_BOOTSTRAP=1 RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
  __CARGO_TESTS_ONLY_SRC_ROOT=/home/vcup/projects/loimi/artifacts/probe-toolchain/sysroot/lib/rustlib/src/rust/library \
  cargo build --offline --release --target bpfel-unknown-none -p map-probe-ebpf -Z build-std=core
cargo build --offline -p map-probe

# 正向：装槽 → attach lo → 两轮流量 → 切槽 → detach
sudo -n rm -rf /sys/fs/bpf/loimi-map-probe
sudo -n ./target/debug/map-probe target/bpfel-unknown-none/release/map-probe-ebpf lo /sys/fs/bpf/loimi-map-probe

# 负向：inner 类型/尺寸/空槽/越界
sudo -n MAP_PROBE_NEGATIVES=1 ./target/debug/map-probe target/bpfel-unknown-none/release/map-probe-ebpf lo /sys/fs/bpf/loimi-map-probe

# 清理
sudo -n rm -rf /sys/fs/bpf/loimi-map-probe
```

实验代码位置（仓库外，不构成交付物）：`/var/tmp/r2map/map-probe-ebpf/src/main.rs`、`/var/tmp/r2map/map-probe/src/main.rs`。

## 9. 与 R2 整体目标的关系

本文只证明 **map-in-map 双槽机制在本机可行**，以及实现必须绕开的 API 缺口。它**不**证明：

- 跨内核版本/跨 BTF 可移植（无 CO-RE，同探针一）；
- KVM 客户机内成立（宿主 CPU 数 12、`lo` 数据面；task-24 需在客户机内重跑并记录客户机 `nr_cpus`）；
- 双槽能承载真实代际语义（配置 reload 原子性、旧槽回收时机、并发读者的可见性）——这些属于 R2 设计问题，不在工具链研究范围。

R2 进度表述应保持：工具链第一个 + 第二个垂直切片可跑通 ≠ R2 完成。
