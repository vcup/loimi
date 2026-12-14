# R2 探针一：Aya 0.16.0 / aya-ebpf 0.3.0 最小 TC ingress 与工具链实测

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

**研究日期**：2026-12-08
**研究问题**：Loimi R2 第一条探针（最小 TC ingress）该用什么固定版本、什么 crate 结构、什么 API shape、什么构建 flags，以及本机工具链能否真正产出可加载的 eBPF ELF。
**上游文档**：[`rust-dataplane.md`](./rust-dataplane.md)（§3 候选路线、A1 CO-RE 结论）、[`../adr/0002-rust-source-and-reference-reuse.md`](../adr/0002-rust-source-and-reference-reuse.md)、[`../adr/0003-upstream-first.md`](../adr/0003-upstream-first.md)。

**证据等级**：`[P]` 本文实际执行并观察到的结果（编译、加载、attach、计数、ELF/BTF 解析、crates.io API、本机命令输出）· `[S]` 二手（上游源码/文档注释）· `[NV]` 未验证 · `[估]` 估算。

**本文与 `rust-dataplane.md` 的关系**：该文是只读源码研究，结论明确"未编译、未运行内核探针"。本文补上那一层，并**纠正一处**：`rust-dataplane.md` 依据 Aya 官方 book 判断"Rust 原生 CO-RE 产物链未就绪"，本文用 `.BTF.ext` 记录数实测确认——**aya 0.16.0 + aya-ebpf 0.3.0 的 Rust 产物确实不生成 CO-RE relocation**，但这是**当前无需 CO-RE 也能完成第一条探针**，不改变该文的长期结论。

---

## 结论摘要

**结论先行：Aya 0.16.0 / aya-ebpf 0.3.0 / bpf-linker 0.13.0 在本机能跑通完整 TC ingress 生命周期——编译、加载、attach、内核计数、detach 全部实测成功。固定版本可用，但构建路径有三处必须显式处理的缺口：stable 工具链的 `-Z build-std`、缺失的 `rust-src`、以及 `aya-build` 会剥掉 `RUSTC` wrapper。三处都有本机验证过的绕法（§6.4）。**

六条决定性事实：

1. **版本组合可用且已固定**：`aya = "=0.16.0"`、`aya-ebpf = "=0.3.0"`、`aya-obj = 0.6.0`、`aya-build = "=0.2.1"`、`bpf-linker = "=0.13.0"`（默认 feature `llvm-23`）。crates.io 当前 latest/stable 就是这组，无 yanked [P]。
2. **本机 LLVM 匹配**：rustc 1.100.1 内建 LLVM 23.1.5；`bpf-linker 0.13.0` 动态链接 `libLLVM.so.23.1`（`ldd` 实测）；系统 clang/LLVM 也是 23.1.5。三者同版本，这是 bpf-linker 最关键的兼容条件 [P]。
3. **TC attach 的正确签名不是 `TcAttach::interface`**：`SchedClassifier::attach(interface: impl Into<NetworkInterface<'a>>, attach: impl Into<TcAttach>)`。`NetworkInterface` 是独立 enum（`Name(&CStr)` / `Index(u32)`），不在 `TcAttach` 里 [P/S]。
4. **最小 ELF 需要 `-Cdebuginfo=2 -Clink-arg=--btf`**。缺 `--btf` 时 bpf-linker 主动 strip debug info，产物无 `.BTF`，aya 报 `EbpfError::ParseError(NoBTF)` [P]。
5. **Rust 产物 0 条 CO-RE relocation**。实测 `.BTF.ext` 的 `core_relo` 段长度为 0；同结构用 clang `preserve_access_index` 则产生 1 条记录作为对照。aya-ebpf 也没有 `bpf_core_read`/CO-RE helper [P/S]。
6. **BTF map 与 legacy map 都能工作**，但取舍不同：`#[btf_map]` 写 `.maps` 段、需内核 4.18+ 且**必须带 BTF**；`#[map]` 写 `maps` 段（`bpf_map_def`），**无 BTF 也能加载**。两者在本机都通过 attach + 计数验证 [P]。

---

**路径说明（2026-12-09 更新，不改写历史实测）**：本文的 `target/` 路径（包括 `target/release/build/<loader>/<hash>/out/`、`target/bpfel-unknown-none/release/` 与 §8 的 `target/bpfel-unknown-none/release/loimi-probe-ebpf`）均为当时实验输出位置，不是当前入口。当前探针统一经 `probes/Cargo.toml` 与 `--target-dir target/probes` 构建：eBPF 产物为 `target/probes/bpfel-unknown-none/release/loimi-probe-ebpf`，userspace 产物为 `target/probes/{debug,release}/loimi-bpf-probe`。

## 1. 固定版本与来源

全部从 crates.io 官方 API 与 `static.crates.io` 取得，记录 SHA-256 以便复现 [P]。

| crate | 固定版本 | 发布时间 (UTC) | MSRV | edition | SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `aya` | **0.16.0** | 2026-10-28 | 1.98.0 | 2024 | `3c193744eaa31250fd29ceb101a85219ae3cc26ea595a2cdb848df5a866cf19e` |
| `aya-ebpf` | **0.3.0** | 2026-10-31 | 1.98.0 | 2024 | `7998c4bcc24fb07447fe3018679f7ee1402ac9f27771753bb8890fc17ed967f4` |
| `aya-obj` | **0.6.0** | 2026-10-27 | 1.98.0 | 2024 | `66254e485eda05c8ab20b83fb55ea4bde22a8436981f435e35cffa5e6aa6196d` |
| `aya-build` | **0.2.1** | 2026-10-16 | 1.98.0 | 2024 | `a356366c974ffb737700f9691962d7aabe52b3843702e381773afef5a0f51c9f` |
| `aya-ebpf-macros` | **0.4.0** | 2026-10-31 | 1.98.0 | 2024 | `4d4de6938af16fd321f0f9a9fa2a0ba6777bd2665b7b09d3ab68a40c1e592631` |
| `aya-ebpf-bindings` | **0.3.0** | 2026-10-31 | 1.98.0 | 2024 | `1f524fa99b4f6a4304d6f69a8f2591a716bfe3d82ca6b21e56561c262b6777a4` |
| `aya-ebpf-cty` | **0.4.0** | 2026-10-31 | 1.98.0 | 2024 | `8b5264d5e8093e23c4ec11bfddf9c5d29adb70bd22d0af684af65dd25616d517` |
| `aya-log` | **0.4.0** | 2026-11-01 | 1.98.0 | 2024 | `425a0093e7b0f87ef6fd0fcc33c33c7e9658dc2a2693b657195785c8b36efb04` |
| `aya-log-ebpf` | **0.3.0** | 2026-10-31 | 1.98.0 | 2024 | `8effcef81d5ab7f5eff3a967e798040ffbdb91ef5fdcb2b885eb93412a6f5d77` |
| `bpf-linker` | **0.13.0** | 2026-11-02 | 无 | 2024 | `998bea250d009a4719ed16ab6d772d519b77b031a0261e69223a35013972594b` |

依赖关系（crates.io API 的 `dependencies` 端点）[P]：

- `aya 0.16.0` → `aya-obj ^0.6.0`（非可选）、`object 0.40`、`libc 0.2.187`、`hashbrown 0.17`、`thiserror 2.0.3`、`nix 0.31.1`（可选，`test-helpers`）。
- `aya-ebpf 0.3.0` → `aya-ebpf-bindings ^0.3.0`、`aya-ebpf-macros ^0.4.0`、`aya-ebpf-cty ^0.4.0`；**build-dependency** `aya-build ^0.2.1` + `rustversion 1.0.0`。
- `bpf-linker 0.13.0` features：`default = ["llvm-23"]`，可选 `llvm-21` / `llvm-22` / `llvm-23` / `llvm-link-static` / `no-llvm-linking`。

**版本漂移风险**：`aya` 与 `aya-ebpf` 的版本号不同步（0.16 对 0.3）是上游既定结构，不是笔误。`aya-ebpf` 的 `Cargo.toml` 用 `^0.3.0` 这类 caret 依赖，所以 Loimi 必须在 `Cargo.toml` 和 `Cargo.lock` **两处都钉死**，否则 `Cargo.lock` 重新生成时会漂到新的 patch 版本 [估]。

---

## 2. 本机环境核对

全部为 `[P]`，命令输出直接摘录。

| 项 | 实测值 | 对 Loimi 的意义 |
| --- | --- | --- |
| rustc | `1.100.1 (20ddd0171 2026-11-25) (Arch Linux rust 1:1.100.1-1)`，host `x86_64-unknown-linux-gnu` | 高于 MSRV 1.98.0，可编译 |
| rustc 内建 LLVM | **23.1.5** | 与 bpf-linker 0.13.0 的 `llvm-23` 默认 feature 对齐 |
| cargo | `1.100.1 (3acc79c0c 2026-11-05)` | stable 通道 |
| rustup | **不存在**（`command -v rustup` 空；无 `~/.rustup`） | Aya 官方推荐的 `cargo +nightly` / `rustup component add rust-src` **全部不可用** |
| rust-src | **不存在**（sysroot `/usr`，无 `/usr/lib/rustlib/src`） | `-Z build-std=core` 的前置条件缺失，必须自行补齐 |
| bpf-linker | `0.13.0`，位于 `/home/vcup/.cargo/bin/bpf-linker` | 由 `cargo install bpf-linker --version 0.13.0 --locked` 安装完成 |
| bpf-linker LLVM 依赖 | `ldd` → `libLLVM.so.23.1` | 与 rustc 及系统 LLVM 同版本，**这是能跑通的决定性条件** |
| clang / LLVM | `clang 23.1.5`，`llvm-config 23.1.5` | 用于独立产出对照用的 C/BPF object |
| kernel | `Linux 7.3.6-arch1-2 #1 SMP PREEMPT_DYNAMIC ... x86_64` | 远高于 TCX 所需的 6.6.0 |
| `/sys/kernel/btf/vmlinux` | 存在，`6603199` 字节，`-r--r--r--` | 内核 BTF 可用，能支撑 CO-RE 消费端与 BTF map 创建 |
| CPU | 12（`nproc` = 12，`/sys/devices/system/cpu/cpu[0-9]*` = 12） | `PerCpuValues` 长度必须等于 12 |
| bpffs | 已挂载：`bpf on /sys/fs/bpf type bpf (rw,nosuid,nodev,noexec,relatime,mode=700)` | pin map/link 可用 |
| tc | `tc utility, iproute2-7.3.0, libbpf 1.8.0` | 可做外部核对 |
| 内核配置 | `CONFIG_BPF_SYSCALL=y`、`CONFIG_BPF_JIT=y`、`CONFIG_BPF_JIT_ALWAYS_ON=y`、`CONFIG_DEBUG_INFO_BTF=y`、`CONFIG_NET_CLS_BPF=m`、`CONFIG_NET_SCH_INGRESS=m` | TC classifier 与 BTF 均具备 |
| 已加载模块 | `cls_bpf`、`sch_ingress` 均 Live | 无需额外 modprobe |
| 权限 | `uid=1000(vcup)`，`sudo -n` 免密可用；`kernel.unprivileged_bpf_disabled=1` | **加载 BPF 必须 root**，CI 需 sudo 或 cap_bpf+cap_net_admin |

**`bpftool`、`pahole`、`perf` 均未安装**。ELF/BTF 检查因此改用 `llvm-readelf` / `llvm-objdump` / `llvm-objcopy`（LLVM 23 已装），没有装额外工具 [P]。

---

## 3. 推荐 workspace / crate 结构

三个 crate 的布局是 Aya 上游模板的实际形状，并已在本机用 `aya_build::build_ebpf` 验证能产出可加载 ELF [P]。

```text
loimi/
├── Cargo.toml                  # [workspace] members + resolver = "3"
├── loimi-probe/                # userspace loader（普通 bin）
│   ├── Cargo.toml              # aya = "=0.16.0"; build-dependencies aya-build = "=0.2.1"
│   ├── build.rs                # aya_build::build_ebpf(...)
│   └── src/main.rs
├── loimi-probe-ebpf/           # eBPF 程序（bin target，非 lib）
│   ├── Cargo.toml              # aya-ebpf = "=0.3.0"
│   ├── build.rs                # aya_build::emit_bpf_target_arch_cfg()
│   └── src/main.rs             # #![no_std] #![no_main]
└── loimi-probe-common/         # 共享 ABI（#![no_std] const / #[repr(C)] 结构）
    ├── Cargo.toml
    └── src/lib.rs
```

要点：

- **eBPF crate 必须是 bin target**，不能只声明 `[lib]`。`aya-build` 用 `cargo build --bins` 编译并从 `CompilerArtifact.executable` 取产物；只有 `[lib]` 时报 `can't find library ... rename file to src/lib.rs`（实测）[P]。
- `loimi-probe-ebpf/build.rs` 只需 `aya_build::emit_bpf_target_arch_cfg()`。它负责在没有外部传入 `--cfg bpf_target_arch` 时按宿主架构自己补上，并声明 `cargo::rustc-check-cfg` [S]。**但 `aya_build::build_ebpf` 会自己再传一次 `--cfg=bpf_target_arch="x86_64"`**，两条路径不要重复配置到冲突。
- `loimi-probe/build.rs` 调 `aya_build::build_ebpf([Package { name: "loimi-probe-ebpf", root_dir: "loimi-probe-ebpf", .. }], Toolchain::default())`，产物被复制到 `OUT_DIR/<bin-name>`，userspace 用 `include_bytes_aligned!` 或运行时 `EbpfLoader::load_file` 读取。
- 共享 crate 必须 `#![no_std]`，且只放 `const`、`#[repr(C)]` POD；不能放 `String`/`Vec`。

`.cargo/config.toml` 的关键项：

```toml
[target.bpfel-unknown-none]
# 仅需显式给 bpf_target_arch；linker 会自动选 bpf-linker
rustflags = ["--cfg=bpf_target_arch=\"x86_64\"", "-Cdebuginfo=2", "-Clink-arg=--btf"]
```

`-C linker=bpf-linker` **不需要**：本机 `rustc -Z unstable-options --print target-spec-json --target bpfel-unknown-none` 显示 `"linker-flavor": "bpf"`，rustc 对 bpf 目标自动选用 `bpf-linker`。实测清空 `CARGO_TARGET_BPFEL_UNKNOWN_NONE_LINKER` 后仍能链接成功 [P]。

---

## 4. 最小 API 代码 shape

### 4.1 eBPF 侧（`loimi-probe-ebpf/src/main.rs`）

以下代码已实际编译并加载运行 [P]。

```rust
#![no_std]
#![no_main]

use aya_ebpf::{
    bindings::TC_ACT_OK,
    btf_maps::{HashMap, PerCpuArray},
    macros::{btf_map, classifier},
    programs::TcContext,
};

#[btf_map]
pub static PKT_COUNT: PerCpuArray<u64, 1> = PerCpuArray::new();

#[btf_map]
pub static SEEN: HashMap<u32, u64, 1024> = HashMap::new();

#[classifier]
pub fn probe_ingress(ctx: TcContext) -> i32 {
    if let Some(p) = PKT_COUNT.get_ptr_mut(0) {
        unsafe { *p = *p + 1 };
    }
    let key = ctx.len();
    let cur = unsafe { SEEN.get(&key).copied() }.unwrap_or(0);
    let _ = SEEN.insert(&key, &(cur + 1), 0);
    TC_ACT_OK
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
```

shape 说明：

- `#[classifier]` 展开成 `#[unsafe(no_mangle)] #[unsafe(link_section = "classifier")] fn f(ctx: *mut __sk_buff) -> i32`，内部转 `TcContext`。**函数名就是 userspace 里 `program_mut("probe_ingress")` 的名字** [S]。
- `#[btf_map]` 展开成 `#[unsafe(link_section = ".maps")] #[unsafe(export_name = "...")]`；`#[map]` 则写 `maps` 段 [S]。
- 返回动作常量在 `aya_ebpf::bindings::TC_ACT_*`（即 `aya-ebpf-bindings`），`TC_ACT_OK = 0`、`TC_ACT_SHOT`、`TC_ACT_PIPE`、`TC_ACT_REDIRECT` 等 [S]。
- `ctx.len()` / `ctx.data()` / `ctx.data_end()` 是 `const fn`；包内容用 `ctx.load_bytes(offset, &mut buf)` 读 [S]。

**eBPF 侧 map API**（`aya_ebpf::btf_maps`）[S]：

| 类型 | 方法 |
| --- | --- |
| `PerCpuArray<T, M, F>` | `get(index: u32) -> Option<&T>`、`get_ptr(index) -> Option<*const T>`、`get_ptr_mut(index) -> Option<*mut T>`、`set(index, &T, flags) -> Result<(), i32>` |
| `HashMap<K, V, M, F>` | `get(&K) -> Option<&V>`（**`unsafe`**）、`get_ptr`、`get_ptr_mut`、`insert(&K,&V,flags)`、`remove(&K)` |

编译期断言（`const CHECK`）：per-CPU array 要求 `size_of::<T>() >= 1`、`MAX_ENTRIES > 0`、`align_of::<T>() <= 8`；hash 额外要求 key/value 非零大小、`MAX_ENTRIES >= 1`、value 对齐 ≤ 8 [S]。

### 4.2 userspace 侧

以下代码已实际编译并执行 [P]。

```rust
use std::ffi::CString;

use aya::{
    Ebpf,
    maps::{HashMap as AyaHashMap, PerCpuArray, PerCpuValues},
    programs::{SchedClassifier, TcAttach, TcAttachType, tc},
    util::nr_cpus,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ifname = CString::new("eth0")?;
    let mut bpf = Ebpf::load_file("probe-ebpf")?;

    // --- load + attach（TCX 显式后端） ---
    let link_id = {
        let prog: &mut SchedClassifier =
            bpf.program_mut("probe_ingress").ok_or("missing")?.try_into()?;
        prog.load()?;
        prog.attach(
            ifname.as_c_str(),                                     // impl Into<NetworkInterface>
            TcAttach::Tcx {
                attach_type: TcAttachType::Ingress,
                order: Default::default(),                          // LinkOrder
            },
        )?
    };

    // --- 读 per-CPU 计数 ---
    let sum = {
        let arr: PerCpuArray<_, u64> =
            PerCpuArray::try_from(bpf.map("PKT_COUNT").unwrap())?;
        let vals: PerCpuValues<u64> = arr.get(&0, 0)?;              // 注意 key 是 &u32
        vals.iter().sum::<u64>()
    };

    // --- 读 hash ---
    {
        let hm: AyaHashMap<_, u32, u64> =
            AyaHashMap::try_from(bpf.map("SEEN").unwrap())?;
        for k in hm.keys() {
            let k = k?;
            let _v: u64 = hm.get(&k, 0)?;
        }
    }

    // --- detach ---
    let prog: &mut SchedClassifier =
        bpf.program_mut("probe_ingress").unwrap().try_into()?;
    prog.detach(link_id)?;
    println!("total={sum}");
    Ok(())
}
```

**attach 签名（`src/programs/tc.rs:329`）**——注意任务书里写的 `TcAttach::interface` 在 0.16.0 中并不存在 [S]：

```rust
pub fn attach<'a>(
    &mut self,
    interface: impl Into<NetworkInterface<'a>>,
    attach: impl Into<TcAttach>,
) -> Result<SchedClassifierLinkId, ProgramError>
```

- `NetworkInterface<'a>` = `Name(&'a CStr)` | `Index(u32)`，有 `From<&T: AsRef<CStr>>` 与 `From<u32>`；所以 `c"eth0"`、`u32` ifindex、`NetworkInterface::Index(n)` 都合法 [S]。
- `TcAttach` 三变体 [S]：
  - `Auto(TcAttachType)` — 内核 ≥ 6.6.0 走 TCX，否则 netlink+clsact。本机 7.3.6 因此走 TCX。
  - `Tcx { attach_type, order: LinkOrder }` — 显式 TCX；**失败不会回落 netlink**。
  - `Netlink { parent: TcHandle, options: NlOptions }` — parent 必须已存在；需先 `tc::qdisc_add_clsact(iface)`。
- `impl From<TcAttachType> for TcAttach` 存在，所以 `prog.attach(ifname, TcAttachType::Ingress)` 也能编译（等价于 `Auto`）[S]。

**detach 的三条路径**（全部实测生效）[P]：

1. `prog.detach(link_id)` — 显式，内部 `Links::remove` → `Link::detach()`。
2. `prog.take_link(link_id)?` 后 `drop(link)` — `define_link_wrapper!` 生成的 `Drop` 调 detach；**实测 drop 后再打流量，计数 delta = 0**。
3. `Ebpf` / `ProgramData` 持有 `Links<T>`，其 `Drop` 调 `remove_all()` [S]。

netlink detach 真的删 tc filter：`tc filter show dev lomi0 ingress` 从 2 行变 0 行 [P]。**detach 不删 clsact qdisc**（实测残留），这是预期行为——qdisc 生命周期与 filter 分开。

---

## 5. 已实测的完整生命周期

环境：veth pair `lomi0` ↔ `lomi1`，`lomi1` 移入独立 netns，两端口各配 `10.99.7.x/24`，`lomi0` 侧挂 ingress。`ping -c 5` 驱动流量 [P]。

| 步骤 | 观察结果 |
| --- | --- |
| `Ebpf::load` | `ABI: 2 maps, 1 programs`；程序名 `probe_ingress`，map 名 `PKT_COUNT` / `SEEN` |
| `prog.load()` | 成功（verifier 通过） |
| `attach(TcAttach::Tcx { Ingress })` | `ATTACHED tcx` |
| 打流量 | `PERCPU_ARRAY` 计数从 0 增长（一次 5–7 包） |
| `take_link` 后 `drop(link)` | 再打流量 **delta = 0**（detach 生效） |
| `attach(TcAttach::Netlink)` | `ATTACHED netlink`；`tc filter show` 出现 `probe_ingress ... direct-action ... jited` |
| 打流量 | `PERCPU_ARRAY` delta=5..6；`HASH keys=1..2 value_sum` 与 per-CPU 总和一致 |
| `prog.detach(link_id)` | `DETACHED`；`tc filter show` 变 0 行 |
| `attach(c"does-not-exist0", ...)` | `ProgramError::UnknownInterface`（`unknown network interface "does-not-exist0"`） |
| `attach(9999u32, ...)` | `ProgramError::SyscallError`（`bpf_mprog_attach failed`） |

**`aya_build::build_ebpf` 路径也验证通过**：workspace 三 crate + `build.rs` 调 `build_ebpf`，产物落在 `target/release/build/<loader>/<hash>/out/<ebpf-bin>`，该 ELF 同样能加载并跑通上表流程 [P]。

---

## 6. 构建 flags 与本机构建路径

### 6.1 必须的 rustflags

```text
-Cdebuginfo=2 -Clink-arg=--btf
```

`--btf` 是 bpf-linker 的 flag，不是 rustc 的。bpf-linker `src/linker.rs:730` 明确：`btf` 为真时跑 `llvm::DISanitizer` 净化 DWARF 再生成 `.BTF`/`.BTF.ext`；为假时直接 `strip_debug_info()`。所以**漏掉 `--btf` 的产物没有 `.BTF`**，aya 抛 `EbpfError::ParseError(NoBTF)`（实测：无 `--btf` 产物 0 个 `.BTF` section，加载即报错）[P/S]。

另需 `--cfg=bpf_target_arch="x86_64"`：`aya-ebpf-bindings` 按该 cfg 选择架构绑定目录（目录名 `x86_64`、`aarch64`、`armv7`…），缺失时找不到 `__sk_buff` 等类型 [S]。

### 6.2 目标三元组

`bpfel-unknown-none`（小端；大端是 `bpfeb-unknown-none`）。rustc target spec：`"arch": "bpf"`、`"llvm-target": "bpfel"`、`"linker-flavor": "bpf"`、`"obj-is-bitcode": true`、`"panic-strategy": "abort"`、`"tier": 3` [P]。

### 6.3 本机为什么不能直接用官方命令

Aya 官方/上游推荐的两条命令在本机都失败 [P]：

```sh
# 直接构建：stable 拒绝 -Z
cargo build --target=bpfel-unknown-none -Z build-std=core --release
#   error: the `-Z` flag is only accepted on the nightly channel of Cargo

# 即使加 RUSTC_BOOTSTRAP=1 绕开 -Z 门槛，仍缺 rust-src
RUSTC_BOOTSTRAP=1 cargo build --target=bpfel-unknown-none -Z build-std=core --release
#   error: "/usr/lib/rustlib/src/rust/library/Cargo.lock" does not exist, unable to build with the standard library
```

根因是两个独立缺口：**(a) cargo 的 stable 通道拒绝 `-Z`**（`RUSTC_BOOTSTRAP=1` 可解除，它让 stable 表现成 nightly）；**(b) 没有任何 `rust-src`**（bpf target 没有预编译 `core`，必须 `-Z build-std=core` 从源码编，而源码不在）。

### 6.4 本机已验证可用的构建配方

两条配方都实测通过、产物都能加载 attach。**配方 A 更简单且对 `aya_build::build_ebpf` 也适用，推荐优先用 A**。

#### 配方 A（推荐）：`__CARGO_TESTS_ONLY_SRC_ROOT` 指向解包出的 rust-src

不需要改造系统 sysroot、不需要 rustc wrapper。已验证产物 `95480` 字节、4 个 BTF section、加载 attach 计数全通过，sha256 `ca9ef9ed6cc25c316cc47b302a3403ac0e5e5645e406c48b3a5b0397e650cd8a` [P]。

```sh
# 1) 取匹配 1.100.1 的 rust-src（Arch 包，不安装，只解包）
curl -L -o /tmp/rust-src.pkg.tar.zst \
  'https://mirrors.tuna.tsinghua.edu.cn/archlinux/extra/os/x86_64/rust-src-1:1.100.1-1-x86_64.pkg.tar.zst'
mkdir -p /tmp/pkg && tar --zstd -xf /tmp/rust-src.pkg.tar.zst -C /tmp/pkg
test -f /tmp/pkg/usr/lib/rustlib/src/rust/library/Cargo.lock   # 必须存在

# 2) 直接构建（无需 wrapper、无需改系统 sysroot）
cd <ebpf-crate-dir>
__CARGO_TESTS_ONLY_SRC_ROOT=/tmp/pkg/usr/lib/rustlib/src/rust/library \
RUSTC_BOOTSTRAP=1 \
RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
cargo build --release --target bpfel-unknown-none -Z build-std=core

# 产物：target/bpfel-unknown-none/release/<bin-name>
```

`__CARGO_TESTS_ONLY_SRC_ROOT` 是 cargo 内部用于 x.py 测试的变量，指向 `library/` 目录；cargo 的 build-std 逻辑会把它当作 std 源码根。它**通过环境变量继承**，所以 `aya_build` 的子 cargo 也能看到——这是配方 A 相对配方 A' 的关键优势。

#### 配方 A'（备选）：临时 sysroot + rustc wrapper

同样实测通过（产物 `95496` 字节、4 个 BTF section、可加载，sha256 `ec69446fcd56e80591dd16747d8bc3bcb9e3f28cb2f5af642e25dde14043cc76`）[P]。仅在配方 A 不可用时使用。

```sh
mkdir -p /tmp/sysroot/lib && cp -a /usr/lib/rustlib /tmp/sysroot/lib/rustlib
mkdir -p /tmp/sysroot/lib/rustlib/src
cp -a /tmp/pkg/usr/lib/rustlib/src/rust /tmp/sysroot/lib/rustlib/src/

printf '#!/bin/sh\nexec /usr/bin/rustc --sysroot /tmp/sysroot "$@"\n' > /tmp/rustc-sysroot.sh
chmod +x /tmp/rustc-sysroot.sh

RUSTC=/tmp/rustc-sysroot.sh \
RUSTC_BOOTSTRAP=1 \
RUSTFLAGS='--cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf' \
cargo build --release --target bpfel-unknown-none -Z build-std=core
```

**两条配方都是环境 workaround，不是上游推荐做法。** 共同前提：`RUSTC_BOOTSTRAP=1` 解除 stable 的 `-Z` 门槛 + 手工提供 rust-src。正式 CI 应装 `rustup` + nightly + `rust-src`，走标准 `cargo +nightly`。

### 6.5 `aya-build` 路径的额外约束

`aya_build::build_ebpf` 会在子进程上显式 **`env_remove("RUSTC")` 和 `env_remove("RUSTC_WORKSPACE_WRAPPER")`**（`aya-build src/lib.rs`）[S]。后果 [P]：

- **配方 A' 的 `RUSTC` wrapper 对 `build_ebpf` 路径无效**——子 cargo 看不到它。实测报错原文含 `env -u RUSTC -u RUSTC_WORKSPACE_WRAPPER`。
- **配方 A 的 `__CARGO_TESTS_ONLY_SRC_ROOT` 不受影响**——它是普通环境变量，会被子进程继承。实测走 `aya_build::build_ebpf` + `__CARGO_TESTS_ONLY_SRC_ROOT` 成功产出 `95504` 字节 ELF（4 个 BTF section，可加载 attach，sha256 `a1a9323039c27418e74a02fa5df9846f66859c1b7c7e573ea0c5e13cc82dbdbb`）。**这是标准 workspace 路径在无 rustup 机器上的推荐做法。**
- 若不用配方 A，`build_ebpf` 要求 **rust-src 在它解析到的 sysroot 里**（即 `/usr/lib/rustlib/src`），需真装包或 bind-mount，代价更大。
- `build_ebpf` 用 `which("rustup")` 决定是否加 `rustup run <toolchain>` 前缀；本机无 rustup，它打印 `which(rustup)=cannot find binary path; proceeding with current toolchain` 后**直接用当前工具链**，这条路径是可用的 [P]。
- 子 cargo 需要 `bpf-linker` 在 `PATH` 中。本机首次尝试报 `linker bpf-linker not found`，原因是 `sudo -n env PATH=...` 里丢了 `~/.cargo/bin`；把 `~/.cargo/bin` 加回 PATH 后通过 [P]。
- `build_ebpf` 自己会传 `--cfg=bpf_target_arch="..." -Cdebuginfo=2 -Clink-arg=--btf`（`CARGO_ENCODED_RUSTFLAGS`），所以走这条路径时**不必再配这三个 flag**；但主 crate 仍可能因其他原因需要 `.cargo/config.toml`，建议保留作为显式记录 [S]。

三条路径的对照（全部本机实测）：

| | 直接构建 · 配方 A（SRC_ROOT） | 直接构建 · 配方 A'（wrapper） | `aya_build::build_ebpf` + 配方 A |
| --- | --- | --- | --- |
| flags 来源 | 自己配 `RUSTFLAGS` | 自己配 `RUSTFLAGS` | aya-build 自动注入 |
| rust-src 位置 | 解包目录，任意路径 | 临时 sysroot | 解包目录，任意路径 |
| 需改系统 sysroot | 否 | 否 | 否 |
| 需 rustc wrapper | 否 | 是 | 否（传了也被剥） |
| stable 支持 | 需 `RUSTC_BOOTSTRAP=1` | 需 `RUSTC_BOOTSTRAP=1` | 需 `RUSTC_BOOTSTRAP=1` |
| 产物位置 | `target/<triple>/release/<bin>` | 同左 | `OUT_DIR/<bin>`（`fs::copy`） |
| 本机实测 | ✅ `ca9ef9ed…` | ✅ `ec69446f…` | ✅ `a1a93230…` |

---

## 7. CO-RE / BTF 事实与限制

### 7.1 实测：Rust 产物 0 条 CO-RE relocation

对同一份含 `PerCpuArray` + `HashMap` + `#[classifier]` 的 aya-ebpf 产物解析 `.BTF.ext` [P]：

| 产物 | `.BTF.ext` func_info | line_info | **core_relo** |
| --- | --- | --- | --- |
| Rust（aya-ebpf 0.3.0，bpf-linker `--btf`） | 6 条 / 2 段 | 67 条 / 2 段 | **0 字节（0 条）** |
| C（clang `-g` + `preserve_access_index` + bpf-linker `--btf`） | 1 条 / 1 段 | 2 条 / 1 段 | **1 条**（`CO-RE <byte_off> [2] struct outer::in`） |

对照组证明：**同一 bpf-linker + 同一 `--btf`，clang 能产出 CO-RE 记录，Rust 前端不能**。`.BTF.ext` 头的 `core_relo` 段长在 Rust 产物里是 0。

源码层面一致 [S]：

- `aya-ebpf 0.3.0` 无 `bpf_core_read` / `bpf_core_field_exists` 之类 helper；`helpers.rs` 只有 `bpf_probe_read*` 系列（13 个 `pub unsafe fn`），那是传统 probe read，不是 CO-RE。
- `aya-ebpf-bindings` 里虽有 `BPF_CORE_FIELD_BYTE_OFFSET` 等**常量枚举**（供消费者识别 relocation kind），但没有产出端机制。
- 消费者端完备：`aya-obj 0.6.0` 有 `Object::relocate_btf(&target_btf)`，支持 12 种 relocation kind（`FieldByteOffset`、`FieldByteSize`、`FieldExists`、`TypeSize`、`EnumVariantValue` 等），`aya::EbpfLoader` 在 `obj.has_btf_relocations()` 为真时读 `/sys/kernel/btf/vmlinux` 做重定位 [S]。

**结论**：`aya` 能消费 CO-RE，但 `aya-ebpf` 目前不生产 CO-RE。这与 `rust-dataplane.md` 的 A1 判断一致。

### 7.2 这对第一条探针意味着什么

**不阻塞。** 最小 TC ingress 探针只做三件事：读 `__sk_buff` 的稳定字段（`len`、`data`、`data_end`、`mark`、`tc_classid`）、写 per-CPU 计数、写 hash。这些**不需要读内核私有结构**，因此不需要 CO-RE [P]。

需要 CO-RE 的场景（读 `task_struct`、`sk_buff` 内部字段、跨内核版本私有布局）**不在第一条探针范围**，但会是后续探针的前置阻塞。届时的选项：用 C shim（违反 ADR 0002 的"自有源码全 Rust"）、等上游 aya-ebpf 支持、或用 `bpf_probe_read_kernel` 硬编码偏移（脆弱，且需按内核版本分支）。这条应作为 R2 后续 probe 的显式风险登记 [估]。

### 7.3 BTF map vs legacy map（两条路都实测通过）

| | `#[btf_map]` + `btf_maps::*` | `#[map]` + `maps::*` |
| --- | --- | --- |
| ELF section | `.maps` | `maps` |
| 每项大小 | 40 字节（`*const` 占位字段 + BTF 编码） | 20 字节（`bpf_map_def`：type/key_size/value_size/max_entries/flags） |
| 产物是否必须带 BTF | **是**（`aya-obj` 的 `parse_btf_maps` 在 `self.btf.is_none()` 时直接 `NoBTF`） | 否（实测无 `.BTF` 也能加载 attach） |
| 内核要求 | per-CPU array 4.18+，hash 4.19+（BTF map-create） | 各自 map 类型本身的版本 |
| 实测加载 | ✅（`-Cdebuginfo=2 -Clink-arg=--btf`） | ✅（可无 BTF） |

**建议第一条探针用 `#[btf_map]`**：它是上游主推方向、`btf_maps` 有编译期内核约束断言（对齐、max_entries、flag 拒绝），能在编译期挡住一类 `EINVAL`。代价是构建必须带 `--btf`——而这条已经必须做了。legacy `#[map]` 作为"BTF 不可用时的降级路径"保留，不做默认 [估]。

### 7.4 BTF 依赖的实际边界

实测：把 `/sys/kernel/btf/vmlinux` 在 mount namespace 里用 tmpfs 遮掉后，**同一 ELF 仍能 load + attach + 计数** [P]。原因：该对象没有 CO-RE relocation、也没用 typed ksyms，`aya` 的 `EbpfLoader` 只在 `has_btf_relocations() || has_typed_ksyms()` 为真时才去读目标 BTF。所以：

- **"装了 BTF"和"需要 BTF"是两件事**。最小探针不依赖 vmlinux BTF。
- 但 map 创建仍需要**对象自带** `.BTF`（`--btf` 产出），这与目标 BTF 是不同概念。
- 一旦引入 CO-RE 或 typed ksym，目标 BTF 变成硬依赖，`/sys/kernel/btf/vmlinux` 缺失会直接 `EbpfError::BtfSourceError`。

---

## 8. 检查命令

本机无 `bpftool`/`pahole`，以下用 LLVM 工具链（已装）[P]。

```sh
obj=target/bpfel-unknown-none/release/loimi-probe-ebpf

# 1) 是不是合法 eBPF ELF
file "$obj"
# 期待: ELF 64-bit LSB relocatable, eBPF, version 1 (SYSV), with debug_info, not stripped

# 2) 必需 section
llvm-readelf -S "$obj" | grep -E 'classifier|\.maps|maps|\.BTF|license'
# 必须见: classifier（程序）、.maps 或 maps（map 定义）、.BTF、.BTF.ext
# license 段可选（aya 不强制，但 GPL helper 需要）

# 3) 程序与 map 符号
llvm-readelf -s "$obj" | grep -E 'FUNC|OBJECT'
# 期待: GLOBAL FUNC <prog_name>，GLOBAL OBJECT <MAP_NAME> 在 .maps/maps 段

# 4) map 定义内容（legacy 时是 bpf_map_def）
llvm-objdump -s -j maps "$obj"
# 每 20 字节: type key_size value_size max_entries flags

# 5) 抽 BTF 单独检查
llvm-objcopy --dump-section .BTF=/tmp/x.btf "$obj" /dev/null
llvm-objcopy --dump-section .BTF.ext=/tmp/x.btfext "$obj" /dev/null
# .BTF 头: magic 0xeb9f, version 1；文件首 4 字节 = 9f eb 01 00

# 6) 运行时核对（需 root）
sudo tc filter show dev <iface> ingress
sudo tc qdisc show dev <iface>          # 看 clsact 是否残留
ls /sys/fs/bpf                          # pin 是否残留
```

`.BTF.ext` 的 `core_relo` 段长度可直接判定有无 CO-RE（本文 §7.1 的做法）：头长 32 字节，`core_relo` 的 `(type_off, type_len)` 在偏移 24 处；`type_len == 0` 即 0 条 relocation。

---

## 9. 风险

按对第一条探针的直接威胁排序。

| # | 风险 | 证据 | 影响 | 缓解 |
| --- | --- | --- | --- | --- |
| R1 | **本机无 rustup / rust-src，stable 拒 `-Z`** | 6.3 实测 | 官方构建命令不可用；任何"直接照抄 Aya 模板"都会失败 | 装 rustup+nightly（首选）；或按 6.4 配方 A 用 `__CARGO_TESTS_ONLY_SRC_ROOT` + `RUSTC_BOOTSTRAP=1` |
| R2 | **`aya_build::build_ebpf` 剥掉 `RUSTC`** | §6.5 实测 | `RUSTC` wrapper 方案在标准 workspace 路径失效 | 走 `build_ebpf` 时用配方 A（`__CARGO_TESTS_ONLY_SRC_ROOT` 会被继承，实测通过），不要用 wrapper |
| R3 | **漏 `-Clink-arg=--btf` 无报错但产物不可加载** | 6.1 实测（`ParseError(NoBTF)`） | 构建成功 ≠ 可加载；CI 绿但运行挂 | 把 `--btf` 写进 `.cargo/config.toml`；检查加断言（§8 第 2 步） |
| R4 | **Rust 侧无 CO-RE** | §7.1 实测 0 条 | 任何读内核私有字段的探针会被阻塞 | 第一条探针限定在 `__sk_buff` 稳定字段；后续探针单独立项评估 |
| R5 | **加载需 root** | `kernel.unprivileged_bpf_disabled=1`；`capsh` 无 cap_bpf | 用户态 loader 必须以 root/提权跑；测试与生产都要处理 | CI 用 sudo；生产用 `CAP_BPF`+`CAP_NET_ADMIN`，不用全 root |
| R6 | **clsact qdisc 副作用** | 实测 second `qdisc_add_clsact` 报 `NetlinkError`（`Exclusivity flag on, cannot modify`）；detach 不删 qdisc | 重复 attach / 重入会失败；残留 qdisc 影响后续测试与接口清理 | `qdisc_add_clsact` 只在启动时调一次；测试前查 `tc qdisc show` 再决定；cleanup 显式删 qdisc |
| R7 | **`TcAttach::Auto` 后端不确定** | 7.3.6 → TCX；老内核 → netlink | 测试行为随内核版本变；netlink 专属 API（`parent()`/`priority()`/`handle()`）在 TCX 下返回 `InvalidLinkOperation` | 探针测试**显式**指定 `Tcx` 或 `Netlink`，不用 `Auto` |
| R8 | **veth / 接口命名长度限制** | 实测 `ip link add loimi-aya-probe0` 报 `name not a valid ifname`（IFNAMSIZ 16） | 测试脚本用短名（如 `lomi0`） | 统一用 `lomi`/`veth0` 这类短名 |
| R9 | **借用冲突** | 实测 `program_mut` 的 `&mut` 期间不能再 `map_mut(bpf)` | 自然写法编译不过 | attach/detach 放独立 scope，或先取 `link_id` 再读 map |
| R10 | **版本漂移** | `aya-ebpf` 用 caret 依赖 `^0.3.0` | 重建 lockfile 会漂版本，行为可能变 | 钉死 `=0.16.0`/`=0.3.0`，提交 `Cargo.lock`，校验 §1 的 SHA-256 |
| R11 | **`TcAttachType::Ingress.into()` 得到的是 clsact parent** | `From<TcAttachType> for TcHandle` | 误以为是 ifindex 之类会传错 | 只用 `TcAttach::Netlink { parent: TcAttachType::Ingress.into(), .. }` |
| R12 | **无 `bpftool`/`pahole`** | 实测缺失 | 无法用惯例工具查 prog/map info、dump BTF | 用 §8 的 LLVM 工具链；或按需装 `bpftool`（本文未装） |

---

## 10. 对 R2 第一条探针的推荐 interface

给实现它的 agent 的最小合同（全部有实测支撑）：

1. **版本**：`aya = "=0.16.0"`、`aya-ebpf = "=0.3.0"`、`aya-build = "=0.2.1"`、`bpf-linker = "=0.13.0"`；lockfile 入库。
2. **结构**：`loimi-probe`（loader）+ `loimi-probe-ebpf`（bin target）+ `loimi-probe-common`（`no_std` ABI）。
3. **eBPF**：`#[classifier]` 单程序，`#[btf_map] PerCpuArray<u64, 1>` 计数 + `#[btf_map] HashMap<u32, u64, N>` 按 `ctx.len()` 分桶。
4. **attach**：`prog.attach(c"<iface>", TcAttach::Tcx { attach_type: TcAttachType::Ingress, order: Default::default() })`；测试同时覆盖一条 `TcAttach::Netlink`（需先 `qdisc_add_clsact`）。**不用 `Auto`**。
5. **detach**：主路径 `prog.detach(link_id)`；额外一条断言验证 `drop(take_link(..))` 也解挂。
6. **读**：`PerCpuArray::get(&0, 0)` → `PerCpuValues` → `.iter().sum()`；`HashMap::keys()` + `get`。长度对 `nr_cpus()`（本机 12）的断言必须做。
7. **构建**：`.cargo/config.toml` 里写死 `--cfg=bpf_target_arch`、`-Cdebuginfo=2`、`-Clink-arg=--btf`；CI 先解决 rust-src（R1/R2）——首选装 rustup + nightly + rust-src，无 rustup 时用 §6.4 配方 A（`__CARGO_TESTS_ONLY_SRC_ROOT`，对 `aya_build` 路径同样有效）。
8. **验收**：`tc filter show` 前后对比 + 计数增量 + detach 后增量为 0，三项都要。
9. **不做**：CO-RE、读内核私有结构、map-in-map、pinning、热更新。这些留给后续探针。

---

## 11. 本文实际执行过的验证清单

| 验证 | 方法 | 结果 |
| --- | --- | --- |
| crate 版本与发布时间 | crates.io API `/api/v1/crates/{name}`（带 User-Agent，无 UA 时 403） | §1 表；latest == 0.16.0/0.3.0，无 yanked [P] |
| crate 源码内容 | `static.crates.io` 下载 `.crate` + 解包 + `gzip -t` 校验 | 10 个 crate，SHA-256 记录；`aya-obj` 首次下载被 TLS 截断，重试后完整 [P] |
| rustc/cargo/LLVM 版本 | `rustc -vV`、`cargo --version`、`llvm-config --version`、`ldd bpf-linker` | §2 [P] |
| kernel/BTF/配置 | `uname -r`、`ls -l /sys/kernel/btf/vmlinux`、`/proc/config.gz`、`/proc/modules`、`mount` | §2 [P] |
| bpf target spec | `rustc --print target-spec-json --target bpfel-unknown-none -Z unstable-options` | `linker-flavor: bpf`、`obj-is-bitcode: true` [P] |
| stable 拒绝 `-Z` | `cargo build --target bpfel-unknown-none -Z build-std=core` | 报错原文 §6.3 [P] |
| rust-src 缺失 | 同上 + `RUSTC_BOOTSTRAP=1` | `Cargo.lock does not exist` 报错 [P] |
| eBPF 程序编译 · 配方 A | 解包 Arch `rust-src-1:1.100.1-1` → `__CARGO_TESTS_ONLY_SRC_ROOT` + `RUSTC_BOOTSTRAP=1` + rustflags，**无 wrapper、不改系统 sysroot** | 产出 95480 字节 eBPF ELF，4 个 BTF section，加载 attach 计数通过 [P] |
| eBPF 程序编译 · 配方 A' | 解包 rust-src → 临时 sysroot → `RUSTC` wrapper + `RUSTC_BOOTSTRAP=1` + rustflags | 产出 95496 字节 eBPF ELF，4 个 BTF section，加载 attach 通过 [P] |
| ELF/BTF inspect | `llvm-readelf -S/-s`、`llvm-objdump -s -j maps`、`llvm-objcopy --dump-section` | §8；`.BTF.ext` 三段解析 [P] |
| CO-RE 对照 | 自写 C + `preserve_access_index` + clang + `bpf-linker --btf`，与 Rust 产物比 `.BTF.ext` | Rust 0 条、C 1 条 [P] |
| 无 `--btf` 的后果 | 同程序去掉 `-Clink-arg=--btf` 重编 | 0 个 `.BTF`；`Ebpf::load` → `ParseError(NoBTF)` [P] |
| 无 vmlinux BTF 的后果 | `unshare -m` + tmpfs 遮 `/sys/kernel/btf` 后加载 | **仍成功** load+attach+计数 [P] |
| 完整生命周期 | veth + netns + `ping`，TCX 与 netlink 两条路径 | §5 表；计数增长、drop 后 delta=0、detach 后 filter 清空 [P] |
| legacy `#[map]` 路径 | 同上改用 `maps::*` + `#[map]`，并测试无 BTF 版本 | attach 与计数均通过，无 BTF 也能加载 [P] |
| `aya_build::build_ebpf` · 配方 A | 三 crate workspace + `build.rs` + `__CARGO_TESTS_ONLY_SRC_ROOT` | 产物 `<OUT_DIR>/loimi-probe-ebpf`，95504 字节，可加载 attach [P] |
| `aya_build::build_ebpf` · wrapper 失败 | 不用 SRC_ROOT、尝试 `RUSTC` wrapper 跑 workspace 构建 | 报错原文含 `env -u RUSTC -u RUSTC_WORKSPACE_WRAPPER` [P] |

**未验证**：`bpftool` 视角的 prog/map info（工具未装）；`aya-log` 端到端（未接 ringbuf）；map pinning / 跨进程复用；热更新与 link 替换；多队列/多 CPU 下的计数一致性（只跑了单次聚合）；老内核（<6.6）的 netlink 回退实际行为（本机 7.3.6）；x86 之外架构的 `bpf_target_arch`。

**环境说明**：全部实测在本机 `boat-laptop`（kernel 7.3.6-arch1-2）上完成，测试用 veth `lomi0`/`lomi1` 与 netns `lominet`，实验结束未清理（veth、netns、clsact qdisc 可能残留）。仓库实现代码未改动，本文是唯一新增文件。网络侧 `static.crates.io` 与 `mirrors.tuna.tsinghua.edu.cn` 出现过多次 TLS 瞬断（`SSL routines::unexpected eof while reading`），均通过重试解决——**不要把一次下载失败当成 crate 或 API 不存在**。
