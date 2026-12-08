#!/bin/bash
# Build the self-contained initramfs and run it in an owned direct-boot libvirt VM.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
run_id=${VERIFY_RUN_ID:-$(date -u +%Y%m%dT%H%M%S%N)}
initramfs=${PROBE_VM_INITRAMFS:-"$root/artifacts/vm/probe-initramfs-$run_id.img"}
serial=${PROBE_VM_SERIAL_LOG:-"$root/artifacts/probe-vm/$run_id-serial.log"}
state=${VERIFY_VM_STATE_DIR:-"$root/artifacts/probe-vm/$run_id-state"}
evidence=${VERIFY_VM_EVIDENCE_DIR:-"$root/artifacts/probe-vm/$run_id-evidence"}
kernel=${VERIFY_VM_KERNEL:-/usr/lib/modules/$(uname -r)/vmlinuz}
[[ -f "$kernel" ]] || { echo "VERIFY_VM_KERNEL must name an existing kernel" >&2; exit 2; }
python3 "$root/harness/probe/build_initramfs.py" --output "$initramfs"
exec python3 "$root/tools/libvirt_vm.py" lifecycle \
    --name "${VERIFY_VM_NAME:-loimi-probe}" --uri "${VERIFY_VM_URI:-qemu:///session}" \
    --boot-mode direct --kernel "$kernel" --initramfs "$initramfs" \
    --cmdline 'console=ttyS0 rdinit=/init' --serial-log "$serial" \
    --state-dir "$state" --evidence-dir "$evidence" \
    --virsh-timeout "${VERIFY_VM_VIRSH_TIMEOUT:-30}" \
    --timeout-seconds "${VERIFY_TIMEOUT:-120}" ${VERIFY_VM_DRY_RUN:-}
