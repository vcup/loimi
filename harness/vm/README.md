# harness/vm — 真实 KVM 验证客户机构建

本目录是 Loimi 真实 libvirt/KVM VM 验证的**客机构建源码**，供 `make verify-vm`（direct-kernel 模式）使用。它是可复现、可审查的一级源码，不是临时脚本。

## 文件

| 文件 | 用途 |
| --- | --- |
| `init.c` | 客户机 `/init`：静态链接；挂载 proc/sys/devtmpfs 后依次运行三阶段验证并串口输出退出码，最后 `reboot(RB_POWER_OFF)`。 |
| `build_initramfs.py` | 从仓库根构建最小 initramfs（cpio.gz），默认输出 `artifacts/vm/initramfs.img`。 |
| `README.md` | 本文件。 |

## 串口协议（客户机 init 输出，严格顺序）

```
LOIMI_STAGE_STATIC_EXIT=<rc>
LOIMI_STAGE_INTEGRATION_EXIT=<rc>
LOIMI_STAGE_BUILD_EXIT=<rc>
LOIMI_VM_RESULT=<bitmask>
```

`bitmask = (static!=0 ? 1 : 0) | (integration!=0 ? 2 : 0) | (build!=0 ? 4 : 0)`；全过为 `0`。

`tools/libvirt_vm.py run`（direct 模式）读取 `LOIMI_VM_RESULT=<exit>` 作为结果标记，非零即失败。

## 构建 initramfs

在仓库根运行（工作目录无关，脚本按自身位置推导仓库根）：

```bash
python3 harness/vm/build_initramfs.py
# 等价：python3 harness/vm/build_initramfs.py --root . --output artifacts/vm/initramfs.img
```

产物默认写入 `artifacts/vm/initramfs.img`，中间 `rootfs/` 构建后删除（`--keep-rootfs` 可保留）。**initramfs 可从源码重建，但并非逐位确定**：gzip 内嵌时间戳，同一源码不同时刻构建的 sha256 可能不同。

构建同时在与 initramfs 同目录写入机器可读 manifest `<output>.manifest.json`（默认 `artifacts/vm/initramfs.img.manifest.json`），字段：

- `output` / `sha256` / `bytes`：产物路径、sha256、字节数。
- `build_command`：本次构建命令。
- `toolchain`：`python` / `gcc` / `make` 版本。
- `sources`：`harness/vm/init.c` 与 `build_initramfs.py` 的 sha256。
- `repository`：仓库 `HEAD` 与 `dirty` 状态。
- `bitwise_deterministic`：固定 `false`（gzip 内嵌时间戳）。

依赖：`gcc`/`cc`（静态编译 init）、`rsync`、`cpio`、`gzip`、`ldd`，以及宿主的 python3/make/bash/git/coreutils 与 glibc 动态库。

## initramfs 内容

- 静态 `init`（由 `init.c` 编译）。
- 二进制：`python3.14`、`make`、`bash`、`git`、coreutils/findutils/sed/gawk 等；动态依赖取 `ldd` 闭包并重建 SONAME 符号链接。
- Python 3.14 stdlib（排除 site-packages/__pycache__/tkinter/curses/ensurepip 等）。
- 仓库快照：工作树 + `.git`，排除 `.scratch/`、`.agents/`、`artifacts/`、`__pycache__` 与 `*.pyc`——保证从干净 checkout 可复现，且 `test_verify.py` 的 git head 断言成立。

## 运行真实 VM

```bash
make verify-vm \
  VERIFY_VM_BOOT=kernel \
  VERIFY_VM_URI=qemu:///session \
  VERIFY_VM_NAME=loimi-verify \
  VERIFY_VM_KERNEL=/usr/lib/modules/7.3.6-arch1-2/vmlinuz \
  VERIFY_VM_INITRAMFS=artifacts/vm/initramfs.img \
  VERIFY_VM_CMDLINE='console=ttyS0 rdinit=/init' \
  VERIFY_VM_SERIAL_LOG=artifacts/vm/loimi-verify-serial.log \
  VERIFY_VM_STATE_DIR=artifacts/vm/state \
  VERIFY_VM_EVIDENCE_DIR=artifacts/vm/evidence
```

`--kernel/--initramfs/--serial-log` 的相对路径会由 helper（`up` 的 direct 分支）`resolve()` 解析为绝对路径后再写入 domain XML，故相对或绝对路径均可。

## 边界

本 initramfs 只证明「验证基座在真实 KVM 客户机内可执行并返回退出码」。它不包含 guest-agent、不模拟生产拓扑，也不证明 Loimi 网络数据面或产品功能。
