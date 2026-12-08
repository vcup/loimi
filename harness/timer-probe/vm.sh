#!/bin/bash
# Thin run-id binding around the generic ownership-scoped VM lifecycle.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
run_id=${VERIFY_RUN_ID:-$(date -u +%Y%m%dT%H%M%S%N)}
initramfs=${TIMER_PROBE_VM_INITRAMFS:-"$root/artifacts/vm/timer-initramfs-$run_id.img"}
serial=${VERIFY_VM_SERIAL_LOG:-"$root/artifacts/timer-probe/$run_id-serial.log"}
state=${VERIFY_VM_STATE_DIR:-"$root/artifacts/timer-probe/$run_id-state"}
evidence=${VERIFY_VM_EVIDENCE_DIR:-"$root/artifacts/timer-probe/$run_id-evidence"}
summary="$root/artifacts/timer-probe/$run_id-lifecycle.json"
kernel=${VERIFY_VM_KERNEL:-/usr/lib/modules/$(uname -r)/vmlinuz}
[[ -f "$kernel" ]] || { echo "VERIFY_VM_KERNEL must name an existing kernel" >&2; exit 2; }
mkdir -p "$root/artifacts/timer-probe"
python3 "$root/harness/timer-probe/build_initramfs.py" --output "$initramfs"
python3 "$root/tools/libvirt_vm.py" lifecycle \
    --name "${VERIFY_VM_NAME:-loimi-timer-probe}" --uri "${VERIFY_VM_URI:-qemu:///session}" \
    --boot-mode direct --kernel "$kernel" --initramfs "$initramfs" \
    --cmdline 'console=ttyS0 rdinit=/init' --serial-log "$serial" \
    --state-dir "$state" --evidence-dir "$evidence" \
    --virsh-timeout "${VERIFY_VM_VIRSH_TIMEOUT:-30}" \
    --timeout-seconds "${VERIFY_TIMEOUT:-180}" | tee "$summary"
