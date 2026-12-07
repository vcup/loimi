# 真实 libvirt/KVM VM 实测报告

状态：**真实 VM 已多次运行并均清理**。direct-kernel 模式在 `qemu:///session` 上完成 preflight → up → run → (collect) → down 全生命周期。历史上 `static` 阶段曾因三类根因真实失败（见下）。**最终结论：裸 `make verify`（聚合入口，无变量/无 override）四类检查 static/formal/build/vm 全 passed，顶层 `status=passed`，退出码 0。**

## 最终签署证据（裸 `make verify`，run-id `20261207T192429653409334`）

聚合证据：`artifacts/verification/evidence.json`（sha256 `faea9e47…366af4b`）。

四类检查（从聚合 `evidence.json` 转录）：

| 检查 | exit_code | 结果 |
| --- | --- | --- |
| `static`（`make verify-static`） | 0 | **passed**（`Ran 89 tests … OK`；policy `errors: []`；docs `broken: []`） |
| `formal`（`make verify-formal`） | 0 | passed（1296 向量，`counterexamples: []`，`differential mismatches: 0`） |
| `build`（`make verify-build`） | 0 | passed（foundation_files/python_syntax/wrapper_syntax） |
| `vm`（`make verify-vm`） | 0 | passed（三阶段全 0，`LOIMI_VM_RESULT=0`） |

**顶层 `status=passed`**：`review.status=passed`（四模型全部 `approved`、`blockers: 0`），`counterexamples: []`，`environment.overrides.review_manifest_override: null`，`make verify` 退出码 **0**。

VM 三阶段（从 `artifacts/verification/20261207T192429653409334-serial.log` 转录）：`LOIMI_STAGE_STATIC_EXIT=0`、`LOIMI_STAGE_FORMAL_EXIT=0`、`LOIMI_STAGE_BUILD_EXIT=0`、`LOIMI_VM_RESULT=0`；`Ran 89 tests … OK`；domain UUID `93650608-c9be-4cae-8f70-9bb46aeb3000`。

哈希绑定（up 阶段记录）：`kernel_sha256=071e7c01…f33e941`、`initramfs_sha256=52cb978c…dd18366`、`build_manifest_sha256=81cb5fac…3874f0`、`build_sources{init.c,build_initramfs.py}={adf7eb70…,3ff83256…}`。

清理：`down postcheck=passed`、`receipt_removed`；`virsh list --all` 空、无残留卷。

## 此前聚合 run（blocked，已被最终签署证据取代，历史）

## 可重复性（此前连续两次裸 `make verify-vm`，85 tests 时代，历史）

## 可重复性（连续两次裸 `make verify-vm`）

| 项 | 第一次 run | 第二次 run（当前有效） |
| --- | --- | --- |
| run-id | `20261207T175935641880729` | `20261207T180027482133665` |
| tests | `Ran 85 tests … OK` | `Ran 85 tests … OK` |
| 三阶段 | 0 / 0 / 0 | 0 / 0 / 0 |
| `LOIMI_VM_RESULT` | 0 | 0 |
| lifecycle | passed | passed |
| initramfs sha256 | `7958acb4…20ab61` | `d23fb9c9…d8446f` |
| build_manifest sha256 | `ab74f136…877add` | `29e7b2d2…9134248` |
| domain UUID | （见其 receipt） | `b149c865-9f2c-490d-9de0-3286b4974600` |

两次路径互异（initramfs/serial/state/evidence 均含唯一 run-id），重跑不覆盖；`initramfs_sha256` 两次不同（gzip 内嵌时间戳，符合 `bitwise_deterministic=false`），但 `build_sources` 哈希一致、三阶段结果一致，可重复性成立。

## 历史通过 run（此前各次，已被当前有效证据取代）

## 客机构建源码迁入仓库（harness/vm）

真实 VM 构建源码已从 `artifacts/vm/` 迁移/复制为一级源码：

- `harness/vm/init.c`：客户机 `/init`，串口协议输出 `LOIMI_STAGE_STATIC_EXIT=<rc>`、`LOIMI_STAGE_FORMAL_EXIT=<rc>`、`LOIMI_STAGE_BUILD_EXIT=<rc>`、`LOIMI_VM_RESULT=<bitmask>`（bitmask = static≠0?1 | formal≠0?2 | build≠0?4）。
- `harness/vm/build_initramfs.py`：从仓库根运行（按脚本位置推导根），默认输出 `artifacts/vm/initramfs.img`，排除 `.scratch/`、`.agents/`、`artifacts/` 内容、`__pycache__`，**但重建空 `repo/artifacts/` 目录**（`tests/test_clean_evidence.py`、`tests/test_verify.py` 需 `TemporaryDirectory(dir=ROOT/"artifacts")`）。
- `harness/vm/README.md`：协议、构建与运行说明。

**自测（未启动 VM）：** `gcc -static` 编译 `init.c` 通过且二进制含四个协议标记；`build_initramfs.py` 从仓库根构建成功，解包核验 `/init` 静态 ELF 含协议标记、`.scratch/.agents` 不在镜像、`repo/artifacts/` 为空目录、`repo/{Makefile,mk,tools,tests,harness/vm}` 与 `.git` 齐全。

## 最终 hardened run 中处理的两处缺陷

1. **initramfs 路径解析**：早期 helper 仅对 `--serial-log` 做 `.resolve()`，kernel/initramfs 相对路径原样写入 domain XML，QEMU 无法解析 → 首次 hardened up 报 `Failed to open file “artifacts/vm/initramfs.img”`（`unavailable`）。当时以绝对路径复跑绕过。**当前 helper 已修复**：`up` 的 direct 分支对 `--kernel`/`--initramfs`/`--serial-log` 全部 `resolve()` 为绝对路径后再写入 domain XML，相对路径与绝对路径均可。
2. **`repo/artifacts/` 目录缺失**：build 脚本早期把 `artifacts/` 整目录排除，导致 `tests/test_clean_evidence.py::test_contained_evidence_directory_is_removed` 在客户机内 `TemporaryDirectory(dir=ROOT/"artifacts")` 抛 `FileNotFoundError`（static 失败，`errors=1`）。已在 `harness/vm/build_initramfs.py` 修复为「排除内容、重建空目录」，修复后 static 全绿。

## 最终通过结论（第三次，`loimi-verify-pass`，历史记录）

> 第三次为早期通过（49 tests，旧 helper/wrapper），已被最终 hardened 复跑取代。此处保留完整过程。

| 阶段 | 客户机退出码 | 结果 |
| --- | --- | --- |
| `make verify-static` | 0 | **passed**（49 tests OK，`broken: []`，`external_absolute: 2503`） |
| `make verify-formal` | 0 | passed（1296 结果向量穷举，0 反例） |
| `make verify-build` | 0 | passed（foundation_files / python_syntax / wrapper_syntax 全通过） |
| 组合 `LOIMI_VM_RESULT` | 0 | static(0)｜formal(0)｜build(0) |

**最终 `make verify-vm` 退出码 0。** wrapper 完整执行 preflight(passed) → up(passed) → run(passed) → collect(passed) → down(passed)，证据齐全且清理干净。前两次失败根因均已修复并实测闭环。

## 复跑结论（第二次，最终候选）

> 第二次为中间复跑，`static` 仍失败（新根因 `.scratch` 链接），第三次已通过。此处保留完整过程。

| 阶段 | 客户机退出码 | 结果 |
| --- | --- | --- |
| `make verify-static` | 2 | **FAILED**（48 tests，1 失败：`test_repository_documentation_links_resolve`，82 条 broken） |
| `make verify-formal` | 0 | passed（1296 结果向量穷举，0 反例） |
| `make verify-build` | 0 | passed（foundation_files / python_syntax / wrapper_syntax 全通过） |
| 组合 `LOIMI_VM_RESULT` | 1 | static(1)｜formal(0)｜build(0) |

**结论：** wrapper 的 trap blocker 已修复并实测生效（run 失败后 trap 仍执行 `down`，domain 清理干净）。但客户机 static 仍失败，**新根因**见下；基座聚合状态仍**不是 passed**，须再修复后复跑。

## 复跑新失败根因（第二次 blocker，未修复）

`docs/coverage-adjudication.md`（已 git 跟踪）含 **82 条指向 `../.scratch/adr-005-coverage-demo/...` 的相对链接**，而 `.scratch/` 在 `.gitignore:37` 中被忽略、**0 个文件被 git 跟踪**：

- 主机 `python3 tools/check_docs.py --root .` 通过（broken=0），仅因开发者主机本地存在 `.scratch/adr-005-coverage-demo/`。
- 干净环境（`git clone` 或本 initramfs，后者显式排除 `.scratch`）没有这些文件 → 全部 82 条被判 broken。
- 与首次失败同类：文档引用了仅存在于开发者机器上的文件。首修的 `check_docs.py` 只处理**仓库外绝对路径**（`external_absolute`），未覆盖"仓库内被 `.gitignore` 排除的目录"这一相对链接泄漏。

**证据：** 82 条 broken 全部来自 `docs/coverage-adjudication.md`，目标全部为 `.scratch/adr-005-coverage-demo/*`；`git ls-files .scratch/ | wc -l` = 0；`git check-ignore` 确认 `.scratch/` 被忽略。

**恢复条件：** 要么（a）`docs/coverage-adjudication.md` 中指向 `.scratch/` 的引用改写为仓库内可跟踪路径或标注为非校验外链，要么（b）把被引用的 `.scratch/adr-005-coverage-demo` 材料纳入 git 跟踪。此为实现/文档缺陷，超出本测试角色写入范围（仅 `artifacts/vm/` 与本报告）。

**修复闭环（第三次已验证）：** Step-5 已将 `docs/coverage-adjudication.md` 的 82 条 `.scratch` 链接改为纯文本（不再被链接检查器解析），第三次 run 中 `broken: []`。

## 首次失败根因（已由 Step-5 修复，本次已验证不再出现）

`docs/research/` 中指向开发者主机绝对路径（`/home/vcup/projects/{dnsmasq,landscape,dae}/...`）的链接被 `check_docs.py` 当作本地相对链接校验，干净客户机全判 broken（首次 3148 条）。修复后 `check_docs.py` 把仓库外绝对路径单独记为 `external_absolute` 不再判 broken。本次复跑中此类 broken 已**不再出现**（external_absolute=3066，broken 仅剩 `.scratch` 82 条）。

## 实测 helper 快照（历史，已被最终版取代）

> 以下为第三次 run 的历史快照记录，仅供追溯。**当前最终 run（裸 `make verify-vm`）的 helper/initramfs 哈希以文末「证据路径」为准。**

- 第三次快照 `artifacts/vm/bin/libvirt_vm.py` sha256：`04af3831…0b427`（与当时 `tools/libvirt_vm.py` 一致）。历史快照：`edd0c930…88b235`（首次）、`009c854f…4560`（第二次）。

## initramfs 内容说明

initramfs 由 `harness/vm/build_initramfs.py` 从仓库重建，包含：

- 静态 `init`（`harness/vm/init.c`）：挂载 proc/sys/devtmpfs，依次跑 `make verify-static|formal|build`，串口按顺序打印 `LOIMI_STAGE_STATIC_EXIT`、`LOIMI_STAGE_FORMAL_EXIT`、`LOIMI_STAGE_BUILD_EXIT`、`LOIMI_VM_RESULT=<位掩码>`（static=1/formal=2/build=4），`reboot(RB_POWER_OFF)`。
- python3.14、make、bash、git、coreutils/findutils/sed/gawk；`ldd` 闭包含 SONAME 符号链接。
- Python 3.14 stdlib（排除 site-packages/__pycache__/tkinter/curses/ensurepip）。
- 仓库副本：工作树 + `.git`（排除 `.scratch`、`.agents`、`artifacts` 内容、`__pycache__`；重建空 `repo/artifacts/`）。

initramfs **可从源码重建，但非逐位确定**（gzip 内嵌时间戳）；最终 hardened run 的实际哈希见文末「证据路径」。

## 复跑命令（修复后 `make verify-vm` wrapper，不再绕过）

```bash
make verify-vm \
  VERIFY_VM_BOOT=kernel \
  VERIFY_VM_URI=qemu:///session \
  VERIFY_VM_NAME=loimi-verify-final \
  VERIFY_VM_KERNEL=/usr/lib/modules/7.3.6-arch1-2/vmlinuz \
  VERIFY_VM_INITRAMFS=/home/vcup/projects/loimi/artifacts/vm/initramfs.img \
  VERIFY_VM_CMDLINE='console=ttyS0 rdinit=/init' \
  VERIFY_VM_SERIAL_LOG=/home/vcup/projects/loimi/artifacts/vm/loimi-verify-final-serial.log \
  VERIFY_VM_STATE_DIR=artifacts/vm/state-final \
  VERIFY_VM_EVIDENCE_DIR=artifacts/vm/evidence
```

wrapper 实测输出顺序：preflight(passed) → up(passed, UUID `04073aab-46cf-4d1f-8c29-222eedf26e87`) → run(failed, `exit_code=1`) → down(passed, trap 触发)。`make verify-vm` 最终退出码 2（`run` 非零经 `set -euo pipefail` 传播）。

## wrapper 行为观察（记录，非本角色改动）

- **trap 修复生效**：run 失败后 `down` 仍执行，domain 清理完成（见"清理结果"）。
- **collect 被跳过**：因 `run` 非零 + `set -euo pipefail`，`collect` 在 run 之后、down 之前，本次未执行 → 最终 run 无 `artifacts/vm/evidence/loimi-verify-final/` 目录，仅有串口日志与 up 输出的 UUID。这是 fail-closed 下的证据收集缺口，建议实现侧评估是否将 `collect` 也纳入 trap/容错。

## 环境证据（两次一致，最终 run 为准）

- libvirt：`virsh 12.10.0`；URI `qemu:///session`（可用）。`qemu:///system` 无 socket（未使用）。
- QEMU 11.1.4；`/dev/kvm` 存在（`crw-rw-rw- root kvm`）。
- 客户机内核 `/usr/lib/modules/7.3.6-arch1-2/vmlinuz`（sha256 `071e7c01…f33e941`），`7.3.6-arch1-2`，机器 `pc-i440fx-11.1`。
- 客户机 uname：`Linux archlinux 7.3.6-arch1-2 #1 SMP PREEMPT_DYNAMIC … x86_64 GNU/Linux`；root；Python 3.14.10 / Make 4.4.1 / bash 5.3.20 / git 2.56.1；`LC_ALL=C`。
- 最终 domain UUID `04073aab-46cf-4d1f-8c29-222eedf26e87`，1 vCPU / 1024 MiB，`type='kvm'`，无 `<disk>`；`State: shut off`（客户机 `reboot(RB_POWER_OFF)`）。

## 清理结果（最终 run）

- `down` 返回 `passed`，`deleted:["domain"]`，`receipt_removed:true`。
- down 后 `virsh --connect qemu:///session list --all` 为空；`artifacts/vm/state-final/` 为空；无残留卷（direct 模式无卷）。
- 首次 run 的 `loimi-verify` 亦已清理，无 loimi 域残留。

## 最终通过 run 详情（第三次，`loimi-verify-pass`）

```bash
make verify-vm \
  VERIFY_VM_BOOT=kernel \
  VERIFY_VM_URI=qemu:///session \
  VERIFY_VM_NAME=loimi-verify-pass \
  VERIFY_VM_KERNEL=/usr/lib/modules/7.3.6-arch1-2/vmlinuz \
  VERIFY_VM_INITRAMFS=/home/vcup/projects/loimi/artifacts/vm/initramfs.img \
  VERIFY_VM_CMDLINE='console=ttyS0 rdinit=/init' \
  VERIFY_VM_SERIAL_LOG=/home/vcup/projects/loimi/artifacts/vm/loimi-verify-pass-serial.log \
  VERIFY_VM_STATE_DIR=artifacts/vm/state-pass \
  VERIFY_VM_EVIDENCE_DIR=artifacts/vm/evidence
```

- 输出顺序：preflight(passed, `virsh_version=12.10.0`) → up(passed, UUID `c10379c5-0f18-4de9-9133-2529dd283573`) → run(passed, `exit_code=0`, `LOIMI_VM_RESULT=0`) → collect(passed, 4 files) → down(passed, `deleted:["domain"]`)。`make verify-vm` 退出码 **0**。
- 客户机 49 tests `OK`（11.748s）；`broken: []`，`external_absolute: 2503`。
- 证据齐全：`dominfo.txt`/`domain.xml`/`vm-receipt.json`/`serial.log` 均在 `artifacts/vm/evidence/loimi-verify-pass/`。

## 清理结果（第三次，通过 run）

- `down` 返回 `passed`，`deleted:["domain"]`，`receipt_removed:true`。
- down 后 `virsh --connect qemu:///session list --all` 为空；`artifacts/vm/state-pass/` 为空；无残留卷（direct 模式无卷）。
- 历史 run（`loimi-verify`、`loimi-verify-final`）亦均清理，无 loimi 域残留。

## 证据路径（最终签署：裸 `make verify`，run-id `20261207T192429653409334`）

- **聚合证据**：`artifacts/verification/evidence.json`（sha256 `faea9e47…366af4b`）
- **VM 串口**：`artifacts/verification/20261207T192429653409334-serial.log`（sha256 `efbf28a0…6ec967`）
- **VM 证据**：`artifacts/verification/20261207T192429653409334-vm/loimi-verify/{dominfo.txt,domain.xml,serial.log,vm-receipt.json}`（domain UUID `93650608-c9be-4cae-8f70-9bb46aeb3000`）
- **build manifest**：`artifacts/vm/initramfs-20261207T192429653409334.img.manifest.json`（sha256 `81cb5fac…3874f0`）
- 当前 initramfs：`artifacts/vm/initramfs-20261207T192429653409334.img`（sha256 `52cb978c…dd18366`）
- 当前 helper：`tools/libvirt_vm.py` = `artifacts/vm/bin/libvirt_vm.py`（sha256 `7c7c448d…5b72b82`）
- 构建源码：`harness/vm/init.c`（sha256 `adf7eb70…`）、`harness/vm/build_initramfs.py`（sha256 `3ff83256…`）、`harness/vm/README.md`（sha256 `eb3dfd1d…`）

## 历史证据（已由最终签署 run 取代）

- 上次聚合 run（blocked，88 tests，run-id `…184353320020518`）：`evidence.json` 曾为 `97118566…e22686`；串口 `…184353320020518-serial.log`（sha256 `2391dbf9…ee6676e`）
- 两次裸 `make verify-vm`（85 tests，run-id `…175935641880729` 与 `…180027482133665`）：串口/initramfs/manifest 哈希见 §可重复性；证据分别在 `artifacts/verification/<run-id>-{serial.log,-vm/loimi-verify}`。
- 更早裸 run（80 tests，无 run-id 时期）：串口 `artifacts/verification/loimi-verify-serial.log`（sha256 `f9644a78…93abbd0`）
- hardened run（70 tests）：串口 `artifacts/vm/loimi-hardened-serial.log`（sha256 `8e5a3a90…916c9`）；证据 `artifacts/vm/evidence/loimi-verify-hardened/`
- 第三次（49 tests）：串口 `artifacts/vm/loimi-verify-pass-serial.log`（sha256 `74854c48…11aa2e`）；证据 `artifacts/vm/evidence/loimi-verify-pass/`
- 第二次：串口 `artifacts/vm/loimi-verify-final-serial.log`（sha256 `59f6b5f1…a3833a272372`）
- 首次：串口 `artifacts/vm/loimi-verify-serial.log`（sha256 `2794fa2c…853fc8aa8`）；证据 `artifacts/vm/evidence/loimi-verify/`
