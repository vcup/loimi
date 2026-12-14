# 真实 KVM：Rust/Aya bpf_timer 回调探针实测报告

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**真实 KVM 实测完成并通过**。使用 `qemu:///session` + 本机内核 direct boot，在一次性客户机内加载 Rust/Aya `bpf_timer` 探针、验证未初始化/start control/周期增长/re-arm/cancel 冻结/failure cleanup（含真实控制流量）/detach 后不变，四阶段标记全 0。

## 当前有效证据（timer-step5-final-kvm-1）

`make timer-probe-vm` 退出码 0，`tests/timer_probe_vm_test.py` 3/3 通过。domain UUID `3bd825ba-ca7e-47a6-9e65-779e66bf9e6f`（shut off）。

### 定时器计数证据（从串口转录）

```
LOIMI_TIMER_UNINITIALISED_DELTA=0
LOIMI_TIMER_START_CONTROL=2
LOIMI_TIMER_GROWTH_DELTA=50
LOIMI_TIMER_FREEZE_DELTA=0
LOIMI_TIMER_REARM_GROWTH_DELTA=50
LOIMI_TIMER_REARM_FREEZE_DELTA=0
LOIMI_TIMER_FAILURE_CLEANUP_DELTA=0
LOIMI_TIMER_POST_DETACH_DELTA=0
LOIMI_TIMER_DETAIL=uninitialised/arm/periodic_growth/cancel_freeze/re-arm/cancel_freeze/detach/inspect
LOIMI_STAGE_STATIC_EXIT=0
LOIMI_STAGE_FORMAL_EXIT=0
LOIMI_STAGE_BUILD_EXIT=0
LOIMI_VM_RESULT=0
```

- **uninitialised Δ0**：`uninitialised{after:0,before:0,delta:0}`。
- **start control=2**：`start{control:2, interval_ms:10, ticks:12, traffic.generated=true}`。
- **growth Δ50（容差）**：`growth{before:12, after:62, delta:50, elapsed_ms:500, expected_ticks:50.0, lower_bound:25.0, upper_bound:77.0, traffic_generated:false}`。
- **cancel 冻结 ≥800ms**：`freeze{before:62, after:62, delta:0, observed_ms:800}`；`stop{control:0, ticks:62}`。
- **re-arm**：`rearm{growth_delta:50, before:74, after:124, elapsed_ms:500, freeze_delta:0, freeze_ms:800}`。
- **failure cleanup（真实控制流量）**：negative control（`stage=injected_failure`，`error="injected failure after arm"`）含 `failure_cleanup{checked:true, control:0, control_after:3, delta:0, errors:[], observed_ms:800, stop_acknowledged:true, traffic{exit_code:0, generated:true, netns:loimi-probe-ns, requested_packets:7, target:192.0.2.1}}`——失败路径通过真实控制流量发出 stop ACK，`CONTROL` 走到 3（stop acknowledged），随后清理到 `delta=0`。
- **detach 后 Δ0**：`post_detach{before:124, after:124, delta:0, traffic{generated:true, netns:loimi-probe-ns, requested_packets:7, exit_code:0}}`。

### ticks u64/INT8 与 callback BTF 绑定

- `maps.TIMER_VALUE`：`ticks_type=u64`、`ticks_size=8`、`ticks_offset=16`、`timer_offset=0`、`timer_size=16`、`value_size=24`（bpf_timer 16 字节 + u64 ticks at offset 16）。
- inspect `callback`：`name=timer_callback`、`kind=func`、`arguments=3`、`parameter_types=[c_void_ptr, u32_ptr, timer_value_ptr]`、`return_type=i32`、`returns_zero=true`、`self_rearms=true`、`binding=local`。
- `btf.timer_value_type_id=14`。

### timer 语义（从串口转录）

```json
"timer_semantics": {
  "init": "one-shot; later EBUSY expected",
  "start": "oneshot; callback self-rearms",
  "cancel": "not pause; arm reinstalls callback",
  "detach": "detach itself does not stop the timer; this probe explicitly cancels first"
}
```

**明确边界（detach 本身不停 timer）：** `detach` 只解除 BPF 程序的 TC 挂载点，**不会取消已在运行的内核 bpf_timer**；本探针在 `post_detach` 观测前**先显式 cancel**（`stop{control:0}` 触发 `bpf_timer_cancel`），因此 detach 后 ticks 不再增长。若省略显式 cancel，timer 会继续自增长。

### ProgramInfo / map（positive run）

```json
"maps": {
  "timer_id": 7, "control_id": 8,
  "timer_type": "Array", "control_type": "Array",
  "timer_value_size": 24, "ticks_offset": 16
},
"program_info": {
  "id": 6, "tag": "b9f48e6252b385fc",
  "verified_instruction_count": 61, "size_translated": 632, "size_jitted": 377,
  "loaded_at": {"secs": 1796726492, "nanos": 367703849},
  "btf_id": 14, "map_ids": [8, 7, 6]
}
```

- `timer_id=7`、`control_id=8` 均在 `program_info.map_ids`；`verified_instruction_count=61`（较上一版 55 增加）。

### 61 与工具链研究 §4.2「69 条指令」的差异说明

[工具链研究 §4.2](../research/r2-bpf-timer-toolchain.md) 记录的 `verified_instruction_count=Some(69)` 是**早期更复杂形态**：`control` 缺省值与 key 栈槽嵌套不同（§4.2 原文：指令数差异只来自 `control` 缺省值与 key 栈槽的不同嵌套，`bpf_timer_{init,set_callback,start,cancel}` 四个 helper 调用序列一致）。本次交付变体 `timer-step5-final-kvm-1`（object `947010fe…`）验证为 **61 条**，差异来自交付形态新增的 `CONTROL=3` stop-ACK 状态与 arm/edge 分支折叠，属同一 helper 序列的不同编译布局，不是功能退化；两者都 `BPF_PROG_TYPE_SCHED_CLS` 直接接受四个 timer helper。本报告以**交付对象实测值 61** 为准。

### 产物与绑定（packed object hash）

- initramfs `artifacts/vm/timer-initramfs-timer-step5-final-kvm-1.img`（37,284,669 字节；sha256 `2d99840da2b8faba20eb21ceca53d93dee168f17f79d5bdf203b17d6816ea976`）
- manifest `…/timer-initramfs-timer-step5-final-kvm-1.img.manifest.json`（sha256 `29f15895d2f929e318227788b7eb3e519f7d8a90654c76fb8250342240765f91`）；`sources` **19 项**
- **packed object**：`packed_object_sha256=947010fecfc9152aa5b2fc0c1e5b96d401d5941d242cdd3e8655e3694c5d17ac`、`packed_object_bytes=82632`（与 `object_sha256`/`object_bytes` 一致）
- 内核 `071e7c01…f33e941`；工具链 `rustc 1.100.1`、`bpf-linker 0.13.0`
- `repository.head=b1773b685cc894d34674ebc5bb0b3e5a7f046fda`、`dirty=true`

### 清理

`down` 返回 `passed`、`deleted:["domain"]`、`receipt_removed`、`postcheck=passed`；`virsh --connect qemu:///session list --all` 为空；`artifacts/timer-probe/timer-step5-final-kvm-1-state/` 已空，无残留卷/域。

## 历史 run（均被 timer-step5-final-kvm-1 superseded）

- `timer-findings-kvm-1`（object `3b8b242f…`；无 stop ACK/真实控制流量 cleanup）—— superseded。
- `20261208T084045623492800`（object `1753813f…`；无 re-arm/failure cleanup）—— superseded。

## 环境

- libvirt URI：`qemu:///session`（`virsh 12.10.0`）；`qemu:///system` 无 socket 未使用。
- QEMU `/usr/bin/qemu-system-x86_64` 11.1.4；`/dev/kvm` 存在。
- 客户机内核 `/usr/lib/modules/7.3.6-arch1-2/vmlinuz`，机器 `pc-i440fx-11.1`。
- 内核能力：`CONFIG_BPF=y`、`CONFIG_BPF_SYSCALL=y`、`CONFIG_BPF_JIT=y`、`CONFIG_DEBUG_INFO_BTF=y`；`CONFIG_VETH=m`；`CONFIG_MODULE_COMPRESS_ZSTD=y`。
- domain：1 vCPU / 1024 MiB，`type='kvm'`，无 `<disk>`/无 guest-agent；direct-kernel + 串口结果。
- 数据面：隔离 netns `loimi-probe-ns` 内 veth pair（`loimi0` ↔ `loimi-peer0`）。

## 边界

本报告证明「bpf_timer 探针在真实 KVM 客户机内可加载、arm（control=2）、周期回调自增长（10ms 周期，500ms 内 +50）、re-arm 再增长、cancel 冻结（≥800ms Δ0）、失败路径经真实控制流量 stop ACK（CONTROL=3）后清理（Δ0）、detach 后不再增长」，不证明生产拓扑、其他挂载点、并发或完整产品数据面。CO-RE 未触发（object 含 `.rel.BTF` 但本夹具未验证跨内核可移植性）。
