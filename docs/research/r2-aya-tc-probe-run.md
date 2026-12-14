# 真实 KVM：Rust/Aya TC 探针实测报告

> 历史记录。R2 的 TCX ingress、map-in-map 和 `bpf_timer` 独立探针均已退役，相关路径与命令仅适用于当时的源码。

状态：**真实 KVM 实测完成并通过**。使用 `qemu:///session` + 本机内核 direct boot，在一次性客户机内加载 Rust/Aya TCX ingress 程序、attach veth、在隔离 netns 内生成真实 ICMP ingress 流量、读 PerCpuArray 计数、显式 detach，四阶段标记全 0。

## 当前有效证据

当前聚合签署以 `artifacts/verification/evidence.json` 与其中引用的 run-id 为准；探针分项以同次 `make verify-all` 生成的 `artifacts/probe-vm/<run-id>-evidence/loimi-probe/` 为准。下面保留最近一次无漂移探针 run（`final-no-drift`）作为可复核示例：initramfs `artifacts/vm/probe-initramfs-final-no-drift.img`，domain UUID `a03423f6-2758-4edd-a4ef-f3d8461d838d`（shut off）。数据面为**隔离 netns 跨 veth**（`network: isolated netns loimi-probe-ns; veth peer loimi-peer0 pings host loimi0`）。

串口标记（`artifacts/probe-vm/final-no-drift-serial.log`）：
`LOIMI_STAGE_STATIC_EXIT=0`（negative_control）、`LOIMI_STAGE_FORMAL_EXIT=0`（positive_run）、`LOIMI_STAGE_BUILD_EXIT=0`（inspect）、`LOIMI_VM_RESULT=0`。

### 阴性/阳性对照（关键）

- **negative control（设计内负例，预期失败）**：隔离 netns 内未产生跨 veth 流量，`delta_packets=0` 低于 `min_packets=10` → `status=failed`、`stage=threshold`、`error="observed 0 packets, expected at least 10"`；此时 `post_detach_traffic=false`。证明探针不会在无流量时误报通过。
- **positive run（通过）**：跨 veth 注入流量后 `before_packets=0`、`after_packets=47`、`delta_packets=47` → `status=passed`、`stage=complete`。
- 两者均 `post_detach_checked=true`、`post_detach_delta=0`、`detached=true`、`attached=false`。

### detach 后流量验证（positive run）

```json
"post_detach_checked": true,
"post_detach_delta": 0,
"post_detach_exit_code": 0,
"post_detach_netns": "loimi-probe-ns",
"post_detach_target": "192.0.2.1",
"post_detach_traffic": true,
"post_detach_traffic_detail": "PING 192.0.2.1 (192.0.2.1) 56(84) bytes of data.\n64 bytes from 192.0.2.1: icmp_seq=1 ttl=64 time=0.028 ms\n\n--- 192.0.2.1 ping statistics ---\n1 packets transmitted, 1 received, 0% packet loss, time 0ms\n..."
```

证明：detach 后仍在 `loimi-probe-ns` 内 ping 成功（`post_detach_traffic=true`，0% 丢包），但 TCX 计数不再增长（`post_detach_delta=0`）——即 detach 干净、数据面仍通。

### ProgramInfo（verifier log level=STATS，positive run）

```json
"program_info": {
  "id": 4, "tag": "4cd254fc5ec603c7",
  "verified_instruction_count": 23,
  "size_translated": 216, "size_jitted": 141,
  "loaded_at": {"secs": 1796703126, "nanos": 565604695},
  "btf_id": 12, "map_ids": [2],
  "verifier_log_level": "STATS"
}
```

字段齐全：id/tag/verified_instruction_count/size_translated/size_jitted/loaded_at/btf_id/map_ids/verifier_log_level。

### 产物与绑定

- initramfs sha256 `d7269f8719d36c36fcf856cff3d34f7e226a89b42f01f69c89500357774b2268`（36,811,531 字节）。
- eBPF object `/probe/loimi-probe-ebpf` sha256 `659f2890e0c4c62e829eac38c8b4c0ba197faf2c6f861ed000c34681578b9a09`（68,216 字节，ELF64 BPF，1 程序 `probe_ingress`，1 map `PKT_COUNT` percpu_array）。
- 内核 `071e7c01…f33e941`（`7.3.6-arch1-2`）；工具链 `rustc 1.100.1`、`bpf-linker 0.13.0`。

### manifest sources 与 receipt build_sources 对齐

manifest `artifacts/vm/probe-initramfs-final-no-drift.img.manifest.json` 的 `sources` 共 **16 项**；receipt `build_sources` 共 **18 项**（16 项 sources + `harness/vm/init.c`、`harness/vm/build_initramfs.py` 两项通用 builder 绑定），两者内部逐项一致：

- `Cargo.lock` `a7085a62…`、`Cargo.toml` `62fc5e47…`、`Makefile` `9fd87281…`
- `crates/loimi-bpf-probe/src/{cli.rs,inspect.rs,main.rs,runner.rs}`、`crates/loimi-bpf-probe/tests/cli.rs`
- `crates/loimi-probe-ebpf/src/main.rs`、`crates/loimi-probe-init/src/{lib.rs,main.rs}`
- `harness/probe/{build_initramfs.py,toolchain.sh,vm.sh}`、`mk/{common.mk,probe.mk}`
- receipt 额外含 `harness/vm/init.c` `adf7eb70…`、`harness/vm/build_initramfs.py` `af54f1e2…`

上述 `crates/` 路径及全部 manifest/receipt 哈希均保留 **历史 `final-no-drift` run 当时快照**，不是当前文件路径或当前文件哈希。当前源码已从 `crates/` 重定位到 `probes/`（对应关系：`crates/loimi-bpf-probe/` → `probes/loimi-bpf-probe/`、`crates/loimi-probe-ebpf/` → `probes/loimi-probe-ebpf/`、`crates/loimi-probe-init/` → `probes/loimi-probe-init/`）；历史 manifest 与 receipt 不改写，重跑须以新 run 的绑定为准。

receipt 的 `build_manifest_sha256` = `62ce929a…288ed8`，与历史 manifest 文件实际 sha256 一致；`initramfs_sha256` = `d7269f87…b2268` 与历史 manifest `sha256` 一致。

### 清理

`down` 返回 `passed`、`deleted:["domain"]`、`receipt_removed`、`postcheck=passed`；`virsh --connect qemu:///session list --all` 为空，`final-no-drift-state/` 已空，无残留卷/域。

### CO-RE 边界

inspect 报告 `btf.core_relocations=false`、`extensions_present=true`、`present=true`：本次 eBPF object 未使用 CO-RE 重定位（`.rel.BTF`/`.rel.BTF.ext` 存在但 `core_relocations=false`）。因此本结论只证明「在含 BTF 的当前客户机内核（`7.3.6-arch1-2`）上通过 verifier 并 attach」，不证明跨内核版本可移植性（CO-RE 路径未在此夹具触发）。

## 历史 run（均被 final-no-drift superseded）

- `final-netns`（隔离 netns，positive delta=49；initramfs `943d6f26…`）—— superseded。
- `findings-final2`（隔离 netns，无 detach 后流量验证；initramfs `a9c39284…`）—— superseded。
- `probe-test`（G2 补强，veth 直连；`4359c06c…`）—— superseded。
- 首次 veth run（peer ifname 超 IFNAMSIZ 修复前 `4c41217c…`，修复后 `a397a75f…`）—— superseded。

## 环境

- libvirt URI：`qemu:///session`（`virsh 12.10.0`）；`qemu:///system` 无 socket 未使用。
- QEMU `/usr/bin/qemu-system-x86_64` 11.1.4；`/dev/kvm` 存在。
- 客户机内核 `/usr/lib/modules/7.3.6-arch1-2/vmlinuz`（sha256 `071e7c01…f33e941`），机器 `pc-i440fx-11.1`。
- 内核能力：`CONFIG_BPF=y`、`CONFIG_BPF_SYSCALL=y`、`CONFIG_BPF_JIT=y`、`CONFIG_DEBUG_INFO_BTF=y`；`CONFIG_VETH=m`（initramfs 含 `veth.ko.zst`）；`CONFIG_MODULE_COMPRESS_ZSTD=y`。
- domain：1 vCPU / 1024 MiB，`type='kvm'`，无 `<disk>`/无 guest-agent；direct-kernel + 串口结果。
- 源码 revision：`e4bc3bfd6433404b418faf8ad4e3f4cabdc70a22`（`dirty=true`）。

## 边界

本报告证明「TCX ingress 探针在真实 KVM 客户机内可加载、attach、计数、detach，且 detach 后计数停止而数据面仍通」，不证明生产拓扑、其他 TC 挂载点、并发或完整产品数据面。
