# 真实 KVM：Rust/Aya map-in-map 双槽切换探针实测报告

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**真实 KVM 实测完成并通过**。使用 `qemu:///session` + 本机内核 direct boot，在一次性客户机内加载 Rust/Aya map-in-map TCX ingress 程序、attach veth、在隔离 netns 内生成真实 ICMP ingress 流量、验证 slot0 计数→切换 slot1 后旧槽冻结/新槽增长→detach 后双槽冻结，四阶段标记全 0。

## 当前有效证据（map-findings-final）

`make map-probe-vm` 退出码 0，`tests/map_probe_vm_test.py` 3/3 通过。domain UUID `5907c051-9604-41e7-812e-07f3b4781b86`（shut off）。

### 双槽切换与 detach 计数（从串口转录）

```
LOIMI_MAP_SLOT0_DELTA=28
LOIMI_MAP_SLOT0_SWITCH_DELTA=0
LOIMI_MAP_SLOT1_DELTA=27
LOIMI_MAP_POST_DETACH_SLOT0_DELTA=0
LOIMI_MAP_POST_DETACH_SLOT1_DELTA=0
LOIMI_MAP_PROBE_DETAIL=negative_control/dual_generation_handoff/inspect
LOIMI_STAGE_STATIC_EXIT=0
LOIMI_STAGE_FORMAL_EXIT=0
LOIMI_STAGE_BUILD_EXIT=0
LOIMI_VM_RESULT=0
```

- **slot0 增长**：`slot0_observe` before=0 → after=28，`delta=28`；此时 `slot1_delta=0`。
- **切换后旧槽冻结/新槽增长**：`slot1_observe` 里 slot0 保持 28（`slot0_delta=0`），slot1 0→27（`slot1_delta=27`）；`LOIMI_MAP_SLOT0_SWITCH_DELTA=0`。
- **detach 后双槽冻结**：`post_detach` slot0=28、slot1=27，`slot0_delta=0`、`slot1_delta=0`。
- **negative control（预期失败，完整失败 schema）**：`{"attached":false,"detached":true,"error":"slot0 grew by 0 (expected >= 2); inactive slot1 grew by 0","interface":"loimi0","loaded":true,"maps":{"active_id":3,"outer_id":5,"slot0_id":6,"slot1_id":7,"slot0_type":"PerCpuArray","slot1_type":"PerCpuArray","distinct_inner_ids":true,"inner_template_checked":true,"installed_slots_checked":true,"cpu_count":1},"slot0_observe":{"before":0,"after":0,"delta":0,"slot1_before":0,"slot1_after":0,"slot1_delta":0,"traffic":{"generated":false,"external_traffic_required":true}},"slot0_checked":true,"slot1_checked":false,"post_detach_checked":false,"program_info":{"id":3,"tag":"9f6fe68eb58ca297","verified_instruction_count":38,"size_translated":448,"size_jitted":264,"loaded_at":{"secs":1796711781,"nanos":1288972},"btf_id":7,"map_ids":[3,5,2]},"stage":"slot0_threshold","status":"failed","traffic_netns":null,"traffic_target":null}`。

### map IDs / inner 直接 info / verifier stats（positive run）

```json
"maps": {
  "active_id": 9, "outer_id": 12, "slot0_id": 13, "slot1_id": 14,
  "slot0_type": "PerCpuArray", "slot1_type": "PerCpuArray",
  "cpu_count": 1, "distinct_inner_ids": true,
  "inner_template_checked": true, "installed_slots_checked": true
},
"program_info": {
  "id": 6, "tag": "9f6fe68eb58ca297",
  "verified_instruction_count": 38, "size_translated": 448, "size_jitted": 264,
  "loaded_at": {"secs": 1796711781, "nanos": 309111443},
  "btf_id": 12, "map_ids": [9, 12, 10]
}
```

- `outer_id=12`（`SLOT_COUNTER`，array_of_maps max_entries=2），`slot0_id=13`、`slot1_id=14` 两个 distinct inner map（`distinct_inner_ids=true`，直接 info 到 `PerCpuArray` 类型），`active_id=9`（`ACTIVE_SLOT`）。
- inner template：`percpu_array`（key_size=4、value_size=8、max_entries=1）。
- `counting_notes`：third ProgramInfo map ID 是 `.rodata.cst4` 常量 map，非代际计数；首个跨 veth ping 可能多 1 个 ARP 包（`requested_packets=27` → 观察 28）。
- verifier stats（STATS）：`verified_instruction_count=38`、`size_translated=448`、`size_jitted=264`。

### 产物与绑定

- initramfs `artifacts/vm/map-initramfs-map-findings-final.img`（37,014,622 字节；sha256 `ef359dbf618a31ff498fe52e256cbcb741356c90ab376e4d9f4c8d2105b812de`）
- manifest `…/map-initramfs-map-findings-final.img.manifest.json`（sha256 `ecbdb61dc3ffea0eb71602643bdfd6ca17f375dcb63131a3adcd92078021ad64`）；`sources` **19 项**，`object_sha256=8a4d8851239f9e36efa7ae79010315fc66e94687f325794b9dac356802654cf1`（75,952 字节）
- 内核 `071e7c01…f33e941`（`7.3.6-arch1-2`）；工具链 `rustc 1.100.1`、`bpf-linker 0.13.0`
- `repository.head=983fac7aa3d50d2af9e22b5ce668e360d18ce253`、`dirty=true`

### 清理

`down` 返回 `passed`、`deleted:["domain"]`、`receipt_removed`、`postcheck=passed`；`virsh --connect qemu:///session list --all` 为空；`artifacts/map-probe/map-findings-final-state/` 已空，无残留卷/域。

## 历史 run（均被 map-findings-final superseded）

- `20261208T052207708523357`（早期通过；inner ID 未直接 info，sources 14 项）—— superseded。
- `map-step5-final`（中间 run）—— superseded。

## 环境

- libvirt URI：`qemu:///session`（`virsh 12.10.0`）；`qemu:///system` 无 socket 未使用。
- QEMU `/usr/bin/qemu-system-x86_64` 11.1.4；`/dev/kvm` 存在。
- 客户机内核 `/usr/lib/modules/7.3.6-arch1-2/vmlinuz`，机器 `pc-i440fx-11.1`。
- 内核能力：`CONFIG_BPF=y`、`CONFIG_BPF_SYSCALL=y`、`CONFIG_BPF_JIT=y`、`CONFIG_DEBUG_INFO_BTF=y`；`CONFIG_VETH=m`；`CONFIG_MODULE_COMPRESS_ZSTD=y`。
- domain：1 vCPU / 1024 MiB，`type='kvm'`，无 `<disk>`/无 guest-agent；direct-kernel + 串口结果。
- 数据面：隔离 netns `loimi-probe-ns` 内 veth pair（`loimi0` ↔ `loimi-peer0`），peer ping `192.0.2.1` 产生真实 ingress；positive 各阶段 `requested_packets=27`、`generated=true`、`exit_code=0`。

## 边界

本报告证明「map-in-map 双槽探针在真实 KVM 客户机内可加载、attach、计数、切换槽位（旧槽冻结/新槽增长）、detach 后双槽冻结」，不证明生产拓扑、其他 TC 挂载点、并发或完整产品数据面。CO-RE 未触发（object 含 `.rel.BTF` 但本夹具未验证跨内核可移植性）。
