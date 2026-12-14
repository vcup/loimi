# R2 探针三：Aya raw `bpf_timer` 生命周期实测（init / set_callback / start / cancel）

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

**研究日期**：2026-12-08
**研究问题**：Loimi R2 的定时驱动数据面（周期性刷新、按 tick 采样）能否用 Aya 0.16.0 / aya-ebpf 0.3.0 的**裸 helper** 在本机内核跑通——`bpf_timer_init` / `set_callback` / `start` / `cancel` 的正确调用形状、callback 签名与 verifier 约束、map value 的 BTF 布局、TC classifier 作为控制入口、ticks 增长与 cancel 后冻结。
**上游文档**：[`r2-aya-toolchain.md`](./r2-aya-toolchain.md)（固定版本与构建 flags）、[`r2-aya-tc-probe-run.md`](./r2-aya-tc-probe-run.md)（探针一）、[`r2-map-in-map-toolchain.md`](./r2-map-in-map-toolchain.md)（探针二）、[`../adr/0003-upstream-first.md`](../adr/0003-upstream-first.md)。

**证据等级**：`[P]` 本机实际执行并观察（编译、`BPF_PROG_LOAD` verifier 输出、`BPF_MAP_CREATE`、TCX attach、真实流量、helper 返回码、ticks 读数）· `[S]` 本机 crate 源码核对（`~/.cargo/registry/src/.../aya-0.16.0`、`aya-ebpf-0.3.0`、`aya-ebpf-bindings-0.3.0`、`aya-obj-0.6.0`）· `[NV]` 未验证。

**范围声明**：本文是**工具链与 API 可行性实测**，不是产品实现。实验代码只存在于仓库外的临时 workspace（`/var/tmp/r2timer/`），未改动 Loimi 的 `crates/`、`Cargo.toml`、`Makefile`、`mk/`。

---

## 结论摘要

**结论先行：raw `bpf_timer` 在 Aya 0.16.0 / aya-ebpf 0.3.0 上完全可用，Aya 侧无任何 timer 封装（必须直接调 `aya_ebpf::helpers`），四个 helper 全部被 TC classifier verifier 接受。生命周期在本机精确成立：10 ms 周期实测 500 ms 涨 50 ticks，cancel 后 800 ms 零增量。但有五个必须显式处理的 API 陷阱（§5）加一个生命周期陷阱（§4.3、§6）：前者是 `#[no_mangle]` 破坏 callback、两态 CONTROL 不够、`init` 只能成功一次、`cancel` 后 `start` 返回 `-22`、callback 必须返回 0 且自续期；后者是 **detach 不停 timer**。其中「`cancel` 后 `start` 返回 `-22`」「`init` 只能成功一次」「detach 不停 timer」三条会让「编译通过、加载成功、行为却错」。另有两个看似反直觉、实测被否定的传言：`pub` 无罪、`#[inline(never)]` 非必需。**

七条决定性事实：

1. **Aya 没有 timer 抽象，必须用裸 helper**。`aya-ebpf 0.3.0` 源码 `grep -rn timer` 命中 0 处（`btf_maps/`、`maps/`、`programs/` 全无）[P/S]。可用的是 `aya_ebpf::helpers::{bpf_timer_init, bpf_timer_set_callback, bpf_timer_start, bpf_timer_cancel}`（id `169/170/171/172`）[S]。
2. **callback 必须是「本地绑定」的函数，`#[no_mangle]` 会让加载失败**。`#[no_mangle]` 强制 `GLOBAL` ELF 符号 → verifier 报 **`callback function not static`** 并返回 `EINVAL(22)` 拒绝加载 [P]。去掉 `#[no_mangle]`（保留 `pub` 也可以）后符号变 `LOCAL FUNC`，正常通过 [P]。这与「`pub` 不行」的直觉相反——**限制在 ELF 符号绑定，不在 Rust 可见性**。
3. **map value 布局 = `bpf_timer[2]`(16B) + `u64`(8B) = 24 B**，`Array<TimerValue,1>`、key `u32`。`MapInfo` 实测 `value_size=24`、`key_size=4`、`max_entries=1`、`map_type=Array` [P]。ticks 实际偏移 **16**，反汇编 `*(u64 *)(r3 + 0x10)` 直接证实 [P]。
4. **`bpf_timer_init` 第二参数要 map 指针，不是 fd**；且同一 timer **只能 init 成功一次**，第二次永远 `-16 (EBUSY)` [P]。这是「永久不可重 init」——不是可重试的瞬态错误。
5. **`cancel` 后 `start` 返回 `-22 (EINVAL)`**：timer 被 cancel 后**必须重新 `set_callback` 再 `start`** 才能恢复 [P]。这是本次实验最容易做错的一点：把 cancel 当「暂停」会得到永不再触发的静默失败。
6. **timer 与 TCX link 生命周期解耦**：detach 后已 armed 的 timer **继续按周期增长**（实测 detach 后 400 ms 涨 40）[P]。因此「detach 就停」是错误的假设，停必须显式 `cancel`。
7. **`bpf_timer_start` 是 oneshot，周期完全由 callback 自续期实现**。专门构造「callback 不续期」的对照：arm 后 100 ms 采样 10 次，ticks 恒为 `1`，1 秒内 `final_ticks = 1` [P]。所以「10 ms 周期」不是 `nsecs` 参数带来的重复，而是 callback 内再调一次 `start` 的结果。

---

## 1. 固定版本与本机环境

版本组合与探针一/二完全相同，此处只记录本次实际用到且影响结论的部分 [P]。

| 项 | 实测值 |
| --- | --- |
| `aya` | `=0.16.0`（`EbpfLoader`、`Array<MapData,V>`、`MapInfo`、TCX） |
| `aya-ebpf` | `=0.3.0`（`btf_maps::Array`、`helpers::bpf_timer_*`） |
| `aya-ebpf-bindings` | `=0.3.0`（`bindings::bpf_timer`、`BPF_FUNC_timer_*`） |
| rustc / cargo | `1.100.1` / `1.100.1`，Arch Linux，无 rustup |
| `bpf-linker` | `0.13.0`（LLVM 23.1.5，与 rustc 内建 LLVM 同版本） |
| kernel | `7.3.6-arch1-2`（x86_64），`/sys/kernel/btf/vmlinux` 存在 |
| CPU 数 | 12（本例不用 per-CPU map，故与 timer 行为无耦合） |
| 权限 | `sudo -n` 免密；`kernel.unprivileged_bpf_disabled=1`，加载需 root |
| bpffs | 已挂载 `/sys/fs/bpf` |
| 流量工具 | `ping` 可用；**`ping lo` 失败**（`Name or service not known`），必须用 `127.0.0.1` |

**构建产物**（6 个实验二进制，均在 `target/bpfel-unknown-none/release/`）[P]：

| 二进制 | 字节 | sha256（前 16） | 用途 |
| --- | --- | --- | --- |
| `timer-ebpf` | 80312 | `50dce261dd06e1ea` | 生命周期主探针（三态 CONTROL）；**与 §3.1 代码逐字一致** |
| `timer-ebpf-stage` | 83024 | `1fb3c5514ea565f2` | 单动作分阶段探针（helper 返回码） |
| `timer-ebpf-edge` | 86360 | `40e85f8f1197da6e` | 边界：无 callback 的 start、nsecs 取值 |
| `timer-ebpf-vneg` | 81328 | `c4f854b51f9353fc` | verifier 负向（callback 形状） |
| `timer-ebpf-negative` | 73648 | `5bb9f642680a34fe` | map 类型负向（per-CPU vs hash） |
| `timer-ebpf-oneshot` | 79128 | `34d3c9573c1f5703` | oneshot 对照（callback 不续期） |

主探针段表：`.text`、`classifier`、`.relclassifier`、`license`（`Dual BSD/GPL`）、`.maps`(0x50)、`.BTF`、`.rel.BTF`、`.BTF.ext`、`.rel.BTF.ext` [P]。

**路径说明（2026-12-09 更新，不改写历史实测）**：本文 `target/` 下的产物与 §8 命令输出均属于当时 `/var/tmp/r2timer` 实验，不是当前入口。当前 timer probe 经 `probes/Cargo.toml` 与 `--target-dir target/probes` 构建：eBPF 产物为 `target/probes/bpfel-unknown-none/release/loimi-timer-probe-ebpf`，userspace 产物为 `target/probes/{debug,release}/loimi-timer-probe`。

## 2. 构建 flags（与前两个探针一致，无新增）

```bash
RUSTC_BOOTSTRAP=1 \
RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
__CARGO_TESTS_ONLY_SRC_ROOT=<repo>/artifacts/probe-toolchain/sysroot/lib/rustlib/src/rust/library \
cargo build --offline --release --target bpfel-unknown-none -p timer-ebpf -Z build-std=core
```

三点必须注意 [P]：

- **`-Clink-arg=--btf` 不可省**。缺它则无 `.BTF`，`#[btf_map]` 的 `value` 类型信息丢失，`map error: failed to create map ...`（timer map 建不出来）——比探针一的后果更靠前，连 load 都过不去。
- **必须 `--offline` + 复用 `artifacts/probe-toolchain`**：本机 crates.io 不可用。
- **`/tmp` 是 7.7G tmpfs 且已用约 79%**，`-Z build-std=core` 会 `Disk quota exceeded`。必须用真实磁盘目录（本文用 `/var/tmp/r2timer`）。

## 3. 最小代码 shape（实测可编译、可加载、可运行）

### 3.1 eBPF 侧

```rust
#![no_std]
#![no_main]

use aya_ebpf::{
    bindings::{TC_ACT_OK, bpf_timer},
    btf_maps::Array,
    helpers::{bpf_timer_cancel, bpf_timer_init, bpf_timer_set_callback, bpf_timer_start},
    macros::{btf_map, classifier},
    programs::TcContext,
};
use core::{ffi::c_void, ptr::addr_of_mut};

const INTERVAL_NS: u64 = 10_000_000; // 10 ms

/// 24 字节：bpf_timer(2 x u64) + ticks
#[repr(C)]
pub struct TimerValue {
    pub timer: bpf_timer,
    pub ticks: u64,
}

#[btf_map]
pub static TIMER_VALUE: Array<TimerValue, 1> = Array::new();

/// 0 = stop, 1 = arm request, 2 = armed（见 §5.2 为何必须是三态）
#[btf_map]
pub static CONTROL: Array<u32, 1> = Array::new();

#[unsafe(link_section = "license")]
#[unsafe(export_name = "timer_license")]
static LICENSE: [u8; 13] = *b"Dual BSD/GPL\0";

/// callback：不可加 #[no_mangle]（见 §5.1）。#[inline(never)] 可选，实测三种写法等价。
extern "C" fn timer_callback(_map: *mut c_void, _key: *mut u32, value: *mut TimerValue) -> i32 {
    if value.is_null() {
        return 0;
    }
    unsafe {
        (*value).ticks = (*value).ticks.wrapping_add(1);
        // 自续期：callback 内必须重新 start，否则只触发一次
        let _ = bpf_timer_start(addr_of_mut!((*value).timer), INTERVAL_NS, 0);
    }
    0 // 必须恒为 0，见 §5.5
}

fn timer_map_ptr() -> *mut c_void {
    (&TIMER_VALUE as *const Array<TimerValue, 1>).cast_mut().cast()
}

#[classifier]
pub fn timer_gate(_ctx: TcContext) -> i32 {
    let control = CONTROL.get(0).copied().unwrap_or(0);
    let Some(value) = TIMER_VALUE.get_ptr_mut(0) else {
        return TC_ACT_OK;
    };
    let timer = unsafe { addr_of_mut!((*value).timer) };
    unsafe {
        match control {
            1 => {
                // init 只在首次成功；重复返回 -16 EBUSY，必须容忍
                if bpf_timer_init(timer, timer_map_ptr(), 0) == 0 {
                    let _ = bpf_timer_set_callback(timer, timer_callback as *const () as *mut c_void);
                }
                let _ = bpf_timer_start(timer, INTERVAL_NS, 0);
                let _ = CONTROL.set(0, &2u32, 0); // 1 -> 2 边沿，防止每包重入
            }
            0 => {
                let _ = bpf_timer_cancel(timer);
            }
            _ => {}
        }
    }
    TC_ACT_OK
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! { loop {} }
```

要点：

- `bindings::bpf_timer` 是 `#[repr(C)] pub struct bpf_timer { pub __opaque: [__u64; 2] }`，size 16 / align 8 [S]。
- `&TIMER_VALUE as *const _ as *mut c_void` 是取 map 指针的唯一方式；`Array` 的 `as_ptr()` 是 `pub(crate)`，外部不可调用 [S]。
- `#[btf_map]`（不是 `#[map]`）才能产生 BTF value 类型；timer 的 map 创建依赖它 [P]。

### 3.2 生成的 BPF 指令（实测反汇编，主探针 classifier）

```text
 0: r7 = 0x0                          ; control 缺省 0
 1-6: *(__u32 *)(r10-4) = r7 ; r1 = CONTROL ll ; call 0x1
                                      ; bpf_map_lookup_elem(CONTROL, &key0)
 7: r6 = 0x0
 8: if r0 == 0x0 goto L0              ; CONTROL 缺失 -> control 保持 0
 9: w6 = *(u32 *)(r0 + 0x0)           ; control 值
L0:
10-15: r1 = TIMER_VALUE ll ; call 0x1 ; bpf_map_lookup_elem(TIMER_VALUE, &key0)
16: if r0 == 0x0 goto L4              ; value 缺失 -> 直接返回
17: if r6 == 0x0 goto L3              ; control==0 -> cancel
18: if r6 != 0x1 goto L4              ; control!=1 -> 什么都不做（含 2）
19: r6 = r0                           ; 保存 value 指针
20-24: call 0xa9                      ; bpf_timer_init(timer, map, 0)
25: if r0 == 0x0 goto L1              ; init 成功才装 callback
26: goto L2                           ; init 失败（-16 EBUSY）跳过 set_callback
L1:
27-30: call 0xaa                      ; bpf_timer_set_callback(timer, cb)
L2:
31-34: call 0xab                      ; bpf_timer_start(timer, 10000000, 0)
35-43: call 0x2                       ; bpf_map_update_elem(CONTROL, 2)
44: goto L4
L3:
45-46: call 0xac                      ; bpf_timer_cancel(timer)
L4:
47: r0 = 0x0 ; 48: exit
```

callback 本体（`.text`）[P]：

```text
44: if r3 == 0x0 goto L0              ; value null 检查
45: r1 = *(u64 *)(r3 + 0x10)         ; ticks 偏移 = 16
46: r1 += 0x1
47: *(u64 *)(r3 + 0x10) = r1
48: r1 = r3                          ; timer = &value->timer（偏移 0）
49: r2 = 0x989680                    ; 10_000_000 ns
50: r3 = 0x0
51: call 0xab                        ; bpf_timer_start
L0:
52: r0 = 0x0
53: exit
```

**`r3 + 0x10` 就是 `bpf_timer[2]` = 16 字节的直接证据**；`timer` 在 `value + 0` [P]。

### 3.3 userspace 侧

```rust
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TimerValue {
    pub timer_opaque: [u64; 2], // 与 eBPF 侧 bpf_timer 逐字节对应
    pub ticks: u64,
}
unsafe impl aya::Pod for TimerValue {} // repr(C)、无 padding、任意位型合法

let mut bpf = aya::EbpfLoader::new()
    .verifier_log_level(aya::VerifierLogLevel::STATS)
    .load(&bytes)?;

// take_map 取得所有权，两个 typed 句柄可同时持有
let timer_value: Array<MapData, TimerValue> =
    Array::try_from(bpf.take_map("TIMER_VALUE").unwrap())?;
let mut control: Array<MapData, u32> =
    Array::try_from(bpf.take_map("CONTROL").unwrap())?;

// MapInfo 直接从 MapData 拿（typed 句柄自身没有 info()）
for (name, data) in [("TIMER_VALUE", timer_value.map()), ("CONTROL", control.map())] {
    let info = data.info()?; // 需要 use aya::maps::IterableMap
    // info.value_size() == 24 / info.key_size() == 4 / info.map_type() == Ok(Array)
}

// 读 ticks
let ticks: u64 = timer_value.get(&0, 0)?.ticks;

// 控制：0 = stop，1 = arm
control.set(0, &1u32, 0)?;
```

三个 userspace 侧的实测约束 [P][S]：

1. **`MapInfo` 从 `MapData` 拿**：typed 句柄（`Array<MapData,V>`）不暴露 `fd()`/`info()`；`timer_value.map()` 来自 `IterableMap` trait，必须 `use aya::maps::IterableMap`（否则 `map()` 方法不可见）。探针二记录的「pin 后 `MapInfo::from_pin`」仍然可用，但不是必需路径。
2. **`Array::set` 取引用、`get` 取引用键**：`set(0, &1u32, 0)`、`get(&0, 0)`。
3. **`Pod` 必须手写 `unsafe impl`**：`[u64; 2]` 与 `u64` 组合不在 Aya 的 blanket impl 范围内。[S]

## 4. 实测证据

### 4.1 map 几何（`MapInfo`，多次运行一致）

```json
"TIMER_VALUE": {"id": 3013, "map_type": "Ok(Array)", "key_size": 4, "value_size": 24, "max_entries": 1},
"CONTROL":     {"id": 3014, "map_type": "Ok(Array)", "key_size": 4, "value_size": 4,  "max_entries": 1}
```

`value_size=24` 与 `#[repr(C)] struct { bpf_timer(16), u64(8) }` 精确吻合 [P]。

### 4.2 verifier 接受度与程序属性

```json
"program_info": {
  "id": 5366,
  "program_type": "BPF_PROG_TYPE_SCHED_CLS",
  "verified_instruction_count": "Some(69)",
  "map_ids": "Ok(Some([3014, 3013, 3015]))"
}
```

- 69 条指令（§3.1 的最终形态；早期更简化的三态版本是 58 条，指令数差异只来自 `control` 缺省值与 key 栈槽的不同嵌套，helper 调用序列一致），`BPF_PROG_TYPE_SCHED_CLS` **直接接受全部四个 timer helper**，无需 `BPF_F_NO_PREALLOC`、无需特殊 attach 类型、无需 `cap_perfmon` 以外的权限 [P]。
- `map_ids` 三个：`CONTROL(3014)`、`TIMER_VALUE(3013)`、`.rodata.cst4(3015)`（`&0u32` 常量提升）[P]。

### 4.3 生命周期（主探针，真实 `127.0.0.1` 流量）

| 阶段 | 观测 | 结论 |
| --- | --- | --- |
| `uninitialised` | control=0，ticks `0 → 0`（300 ms） | 未 init 的 timer 不产生任何动作 |
| `arm` | 一包触发边沿：control `1 → 2`，ticks=15 | init+set_callback+start 在一次分类中全部完成 |
| `armed_growth` | 500 ms 无流量，ticks `15 → 65`，**delta=50** | 10 ms 周期精确，timer 自主运行，**不依赖流量** |
| `cancel` | control → 0，一包触发 cancel；800 ms 后 `65 → 65`，**delta=0** | cancel 后**完全冻结**，不是减速 |
| `after_detach`（已 cancel） | detach 后 400 ms `65 → 65` | 已 cancel 的 timer 保持冻结 |
| `after_detach`（**armed**，独立实验） | detach 后 400 ms `42 → 82`，**delta=40** | detach **不**停 timer，必须显式 cancel |

**这是 R2 需要的两条硬断言**：timer 自续期精确（50 ticks/500 ms = 10 ms），cancel 是「零增量」而非「变慢」。

### 4.4 helper 返回码全表（分阶段探针，多次运行一致，仅 cancel 那一格有竞态）

每行是「一次包 → 一个 helper」，`init/setcb/start/cancel` 四列是该动作后四条 helper 的最近返回码 [P]：

| 阶段 | init | set_callback | start | cancel | 400 ms 内 ticks 增量 |
| --- | --- | --- | --- | --- | --- |
| `1_init`（首次 init） | **0** | – | – | – | 0 |
| `2_set_callback_before_init` | 0 | 0 | – | – | 0 |
| `3_start_before_init` | 0 | 0 | **0** | – | **50** |
| `4_init`（第二次 init） | **-16** | 0 | 0 | – | 51 |
| `5_set_callback`（重设同一 cb） | -16 | **0** | 0 | – | 51 |
| `6_start`（运行中重设到期） | -16 | 0 | **0** | – | 51 |
| `7_cancel` | -16 | 0 | 0 | **1** | 0–1（竞态，见下） |
| `8_start_after_cancel` | -16 | 0 | **-22** | 1 | **0** |
| `9_set_callback_after_cancel` | -16 | 0 | -22 | 1 | 0 |
| `10_start_after_cancel_set_cb` | -16 | 0 | **0** | 1 | **51** |
| `11_init_after_cancel` | **-16** | 0 | 0 | 1 | 51 |
| `12_cancel_again` | -16 | 0 | 0 | **1** | 0 |

**关于 `7_cancel` 的 `0–1`**：cancel 在一次分类中生效，但与「本次观测窗口起点」之间有一个 callback 可能刚好触发。实测两次运行分别得到 delta=0 与 delta=1，因此这一格是**竞态**而非稳定值；`cancel` 的硬断言必须放在更长的窗口上（§4.3 用 800 ms 得到稳定的 0），不能靠 400 ms 的单次读数。

四条从这张表读出的硬事实：

1. **`init` 一生只成功一次**。第二次起恒为 `-16 EBUSY`，与是否 cancel、是否 set_callback 无关（第 11 行证明）。→ 实现里必须把 `init` 写成「首次才调，失败可忽略」。
2. **`set_callback` 可以重复调用且返回 0**（第 5、9 行），是幂等的、唯一的「恢复手段」。
3. **`start` 对「未 cancel 的已启动 timer」返回 0**（第 6 行）——即重设到期时间是合法的，不会报错。
4. **`cancel` 后 `start` 返回 `-22 EINVAL`（第 8 行），且 `set_callback` 单独调用（第 9 行）不解锁；必须 `set_callback` 然后再 `start`（第 10 行）才恢复。**

### 4.5 边界：nsecs 取值与「从未装过 callback」

| 场景 | 结果 |
| --- | --- |
| `start` 且**从未** set_callback | **-22 (EINVAL)**，不触发 |
| `set_callback` 后再 `start(nsecs=10ms)` | 0，正常周期触发（delta ≈ 43/300 ms） |
| `set_callback` 后 `start(nsecs=0)` | **0**，可触发（delta ≈ 44） |
| `set_callback` 后 `start(nsecs=1)` | **0**，可触发（delta ≈ 43；未观察到 verifier/内核限速报错） |

`start(0)` 与 `start(1)` 均被接受，说明 `nsecs` 没有「必须 > 0」或最小间隔的强制校验 [P]。本文不对「1 ns 的真实触发频率」下结论（`[NV]`，告警/节流行为未观测）。

### 4.6 verifier 负向（callback 形状）

三种错误写法与内核原话 [P]：

| 写法 | verifier 输出 | 退出 |
| --- | --- | --- |
| `#[no_mangle] extern "C" fn cb(...)`（GLOBAL 符号） | `callback function not static` | `EINVAL(22)` |
| 返回 7 而非 0 | `At async callback return the register R0 has smin=7 smax=7 should have been in [0, 0]` | `EINVAL(22)` |
| 多一个 `u64` 参数（4 参数） | `R4 !read_ok` | `EPERM(13)` |

对照：**`pub extern "C" fn`（无 `#[no_mangle]`）编译为 `LOCAL FUNC`，正常通过，`verified=31`** [P]。

**这是本文最容易被误传的一条**：限制在 ELF 符号绑定（`LOCAL` vs `GLOBAL`），不在 Rust 的 `pub`。`pub` 不产生 `GLOBAL` ELF 符号，`#[no_mangle]` 才产生。

### 4.7 map 类型负向：timer 不能放 per-CPU map

| map 类型 | 结果 |
| --- | --- |
| `Array<TimerValue,1>`（value 含 `bpf_timer`） | 创建成功，生命周期正常 |
| `HashMap<u32, TimerValue, 8>` | 创建成功，timer 正常（delta 40/400 ms） |
| `PerCpuArray<TimerValue,1>` | **`BPF_MAP_CREATE` 失败：`EOPNOTSUPP(95)`**，整个 `Ebpf::load` 直接失败 |
| `PerCpuArray<PlainValue,1>`（value **不含** timer，对照） | 创建成功、程序加载成功、`verified=22` |

错误链实测 [P]：

```json
"load_error_chain": [
  "map error: failed to create map `PERCPU_TIMER`",
  "failed to create map `PERCPU_TIMER`",
  "Operation not supported (os error 95)",
  "raw_os_error=Some(95)"
]
```

对照实验（4.7 第 4 行）证明失败原因**是 value 里的 `bpf_timer`**，不是 per-CPU map 本身。内核在 `BPF_MAP_CREATE` 阶段就拒绝，**verifier 根本不会运行**——这个错误只能靠 `Ebpf::load` 的错误链发现，Aya 默认把 errno 藏在 `source()` 里，必须自己遍历错误链才看得到 `95`。

## 5. 必须显式处理的 API 陷阱（全部实测踩到）

### 5.1 `#[no_mangle]` 破坏 callback：`callback function not static`

本文第一版把 callback 写成 `#[unsafe(no_mangle)] #[inline(never)] pub extern "C" fn`，加入 `#[no_mangle]` 后立即失败：

```text
the BPF_PROG_LOAD syscall returned Invalid argument (os error 22). Verifier output:
callback function not static
subprog 1 (timer_callback) global insns_self 0 insns_total 0 stack 0
```

去掉 `#[no_mangle]` 后同一函数变成 `subprog 1 (...) static` 并加载成功。

**`#[inline(never)]` 不是必需的，这点要纠正直觉**：对同一 callback 分别用「无属性 / `#[inline(always)]` / `#[inline(never)]`」三种写法编译，三者的 ELF 都保留独立的 `cb_no_rearm` `LOCAL FUNC` 符号，运行时 `final_ticks` 均为 1（oneshot 语义正确，说明 callback 确实被调用）[P]。原因是「取函数指针 + 交给 `set_callback`」构成一次逃逸引用，编译器必须保留实体；`inline(always)` 只影响直接调用点，无法消除该实体。**真正决定成败的是 `#[no_mangle]`（符号绑定），不是内联属性。**

### 5.2 CONTROL 的两态不够：必须有 `1 → 2` 边沿

`Array<u32,1>` 本身完全可靠（4.1 实测）。但 classifier **每次收包都会读一次 control**，因此两态 `0/1` 会在 `1` 上**每包重复执行 init+start**。实测后果是可控的（重复 init 返回 -16 被跳过、重复 start 返回 0 只是刷新到期），但语义上变成「持续重置周期」，使 ticks 增长的观测失真。

正确做法是**三态 + 边沿消费**：`0=stop`、`1=arm request`、`2=armed`。eBPF 在动作前或动作后写回 2（本文主探针在动作后写回，实测 `control_after_arm=2`）。更强的版本是「动作前先清零」（§4.4 的分阶段探针就是这么做的），保证一包只做一个动作，与包数完全解耦。

### 5.3 `init` 只能成功一次，`-16 EBUSY` 是永久状态

见 §4.4 表格第 4、11 行。实现必须写成：

```rust
if bpf_timer_init(timer, map_ptr, 0) == 0 {
    let _ = bpf_timer_set_callback(timer, cb); // 只在首次 init 后装
}
let _ = bpf_timer_start(timer, nsecs, 0);        // start 单独、无条件
```

把 `init` 放在 `set_callback` 之前并只在成功时装 callback 是必要形态；反过来的顺序（先 set_callback 再 init）在实测里也返回 0，但依赖内核的宽松检查，**不值得依赖**。

### 5.4 `cancel` 不是暂停：恢复需要 `set_callback` + `start`

见 §4.4 表格第 8、9、10 行。这是最危险的一条：`cancel → start` **返回 -22 且静默不恢复**；若 CLI 只报「start 失败」而不说明「必须先 set_callback」，使用者会以为是参数错误。**推荐把恢复封装成一个动作**（`arm`），内部永远是 `set_callback` → `start`。

### 5.5 callback 必须 `return 0`，且必须自续期

- 返回非 0 → verifier 直接拒绝（§4.6 表格第 2 行），错误信息是寄存器范围检查而非「callback 返回值」，可读性差。
- callback 内**必须再调一次 `bpf_timer_start`**：`bpf_timer_start` 是 **oneshot** 语义，不是 period 语义。本文所有周期增长的证据都来自 callback 内的自续期。

**oneshot 实测（专门构造「callback 不续期」的对照）**：arm 后以 100 ms 间隔采样 10 次，ticks 恒为 `[1,1,1,1,1,1,1,1,1,1]`，1 秒内 `final_ticks = 1` [P]。所以「10 ms 周期」在本方案里完全由 callback 内的自续期实现，与 `nsecs` 参数是否被理解为周期无关。

## 6. 风险

| 风险 | 等级 | 证据/说明 |
| --- | --- | --- |
| `cancel` 后 `start` 静默失败（-22） | **高** | §5.4。若实现把 cancel 当暂停，恢复路径会永久失效且只表现为「不涨」。必须把「set_callback + start」绑成一个原子 CLI 动作 [P]。 |
| `#[no_mangle]` 让加载失败且错误信息误导 | **高** | §5.1。报的是「callback function not static」，看起来像「函数该 static」，实际是 ELF 符号绑定问题。Rust 侧 `pub` 无罪 [P]。 |
| timer 放 per-CPU map → 整个 load 失败 | **中** | §4.7。`EOPNOTSUPP(95)` 藏在 `source()` 链里，Aya 顶层只显示 `failed to create map`。CLI 必须打印完整错误链 [P]。 |
| detach 不停 timer | **中** | §4.3 最后一行。已 armed 的 timer 在 detach 后继续增长。任何「detach 即静默」的假设都是错的；停必须显式 cancel [P]。 |
| 两态 CONTROL 造成周期性重置 | 中 | §5.2。不致命但污染观测。必须三态 + 边沿 [P]。 |
| `init` 失败被当瞬态重试 | 中 | §5.3。`-16` 是永久状态，重试永不成功。实现必须容忍并把 init 视为一次性 [P]。 |
| 缺 `--btf` → timer map 建不出来 | 中 | §2。后果比探针一更早（load 阶段就失败）[P]。 |
| 误以为需要 `#[inline(never)]` | 低 | 实测三种内联属性等价（§5.1）。真正的坑是 `#[no_mangle]`。若沿用「必须 inline(never)」的传言，会掩盖真因、把调试引向错误方向 [P]。 |
| `nsecs=1` 的真实频率未验证 | 低 | §4.5。start 被接受，但 1 ns 周期的实际触发率与内核节流未观测（`[NV]`）。生产应使用有意义的周期。 |
| CO-RE 未使用 | 低 | 同前两个探针：产物 `.BTF.ext` 无 `core_relo`，结论只覆盖当前内核 + 当前 BTF [P]。 |
| 单 CPU 观测 | 低 | 用 `Array` 而非 per-CPU，不涉及跨 CPU 求和；但也因此不能用于 per-CPU 采集 [P]。 |

## 7. 推荐的 CLI interface（给实现者）

timer 的语义有三条独立轴：**arm（装回调+启动）**、**cancel（停）**、**read（读 ticks）**。把三者拆成独立子命令，能避免 §5.4 的恢复陷阱被藏进「start」里：

```text
loimi-timer-probe plan    --json
loimi-timer-probe inspect --object <ELF> [--expect-sha256 <hex>] --json
loimi-timer-probe run     --object <ELF> --iface <name> --interval-ms <n> \
                          --arm-ms <n> --cancel-ms <n> --evidence-dir <dir> --json
loimi-timer-probe read    --object <ELF> --json          # 只读 ticks，不改状态
loimi-timer-probe arm     --object <ELF> --interval-ms <n> --json   # = set_callback + start
loimi-timer-probe cancel  --object <ELF> --json
loimi-timer-probe verify  --evidence <file> --json        # 冷读证据、重算不变式
```

三条 interface 决策建议：

- **`arm` 永远执行 `set_callback` + `start`，永不只 `start`**。这样 cancel 后的恢复自动正确（§5.4），使用者无需知道 `-22` 陷阱。
- **`inspect` 必须断言 `value_size == 24`、`key_size == 4`、`map_type == Array`**，并把这三个值写进证据。`value_size` 是「value 里真的有 `bpf_timer`」的唯一静态可证点；缺 BTF 时它会是 0 或错误值。
- **`run` 的每个 stage 写进证据并硬断言**：

| stage | 断言 |
| --- | --- |
| `load` | `program_type == BPF_PROG_TYPE_SCHED_CLS`；`verified_instruction_count` 有值；`map_ids` 含 TIMER_VALUE 与 CONTROL |
| `uninitialised` | ticks 在 ≥300 ms 内**零增量**（正对照：timer 未启动就不会动） |
| `arm` | 边沿被消费（control 变 2）；`ticks_at_edge` 已 > 0 |
| `growth` | 在 ≥400 ms 无流量窗口内 `delta > 0`，且在容差内匹配 `interval_ms`（本机 10 ms → 500 ms 涨 50） |
| `cancel` | cancel 后 ≥800 ms **`delta == 0`**（硬断言，不是「变小」） |
| `after_detach` | 若 cancel 过则仍为 0；若 armed 则 `delta > 0`（二者都是正确行为，必须记录实际处于哪一支） |

**容差建议**：`growth` 用「`delta > 0` 且 `delta` 在 `[expected*0.5, expected*1.5]`」。本机 10 ms 周期实测严格 50/500 ms，但 KVM 客户机时钟精度不同，硬等号会误报 [估]。

## 8. 复现命令

```bash
# 构建（离线、真实磁盘目录，勿用 /tmp）
cd /var/tmp/r2timer
RUSTC_BOOTSTRAP=1 RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
  __CARGO_TESTS_ONLY_SRC_ROOT=/home/vcup/projects/loimi/artifacts/probe-toolchain/sysroot/lib/rustlib/src/rust/library \
  cargo build --offline --release --target bpfel-unknown-none -p timer-ebpf -Z build-std=core
cargo build --offline -p timer-probe

# 主探针：生命周期（arm → growth → cancel → detach）
sudo -n ./target/debug/timer-probe target/bpfel-unknown-none/release/timer-ebpf

# 分阶段：helper 返回码全表
sudo -n ./target/debug/stage target/bpfel-unknown-none/release/timer-ebpf-stage

# 边界：无 callback 的 start、nsecs=0/1
sudo -n ./target/debug/edge target/bpfel-unknown-none/release/timer-ebpf-edge

# armed 状态下 detach：证明 timer 不随 link 停止
sudo -n ./target/debug/detach target/bpfel-unknown-none/release/timer-ebpf-stage

# oneshot 对照：callback 不续期时 ticks 恒为 1
sudo -n ./target/debug/oneshot target/bpfel-unknown-none/release/timer-ebpf-oneshot

# verifier 负向：callback 形状
sudo -n ./target/debug/vneg target/bpfel-unknown-none/release/timer-ebpf-vneg cb_nonzero_probe cb_four_args_probe cb_nomangle_probe

# map 类型负向：per-CPU 拒绝 / hash 接受
sudo -n ./target/debug/loadcheck target/bpfel-unknown-none/release/timer-ebpf-negative
```

实验代码位置（仓库外，不构成交付物）：`/var/tmp/r2timer/timer-ebpf/src/{main,stage,edge,vneg,negative,oneshot}.rs`、`/var/tmp/r2timer/timer-probe/src/{main.rs,bin/{stage,edge,negative,loadcheck,vneg,detach,oneshot}.rs}`。

## 9. 与 R2 整体目标的关系

本文只证明 **raw `bpf_timer` 机制在本机可行**，以及实现必须绕开的五个 API 陷阱与「detach 不停 timer」这一生命周期陷阱。它**不**证明：

- 跨内核版本可移植（无 CO-RE，同前两个探针）；
- KVM 客户机内成立（`[NV]`；客户机时钟源与 CPU 数不同，`interval_ms` 与 tick 精度的关系需在客户机内重测）；
- timer 能承载真实产品语义（周期刷新的一致性、与配置 reload 的交互、多 timer 的调度抖动）——这些属于 R2 设计问题，不在工具链研究范围；
- `nsecs` 极小值下的节流/告警行为（`[NV]`）。

R2 进度表述应保持：工具链第三个垂直切片可跑通 ≠ R2 完成。
