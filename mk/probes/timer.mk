# Rust/Aya bpf_timer callback lifecycle probe public entry points.
TIMER_PROBE_RUST_SRC_ROOT := $(abspath $(PROBE_TOOLCHAIN_DIR))/sysroot/lib/rustlib/src/rust/library
TIMER_PROBE_BPF_OBJECT := target/probes/bpfel-unknown-none/release/loimi-timer-probe-ebpf
TIMER_PROBE_BINARY := target/probes/debug/loimi-timer-probe
TIMER_PROBE_VM_INITRAMFS ?= artifacts/vm/timer-initramfs-$(VERIFY_RUN_ID).img
TIMER_PROBE_RUSTFLAGS := --cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf

.PHONY: timer-probe-build timer-probe-inspect timer-probe-test timer-probe-clippy timer-probe-vm timer-probe-verify timer-probe-help
timer-probe-help:
	@printf '%s\n' \
	  '  make timer-probe-build    Build the locked Rust/Aya bpf_timer probe' \
	  '  make timer-probe-inspect  Inspect ELF/BTF/map value/callback/license/hash' \
	  '  make timer-probe-test     Run Rust and public CLI/Make timer probe tests' \
	  '  make timer-probe-clippy   Lint host and bpfel targets separately' \
	  '  make timer-probe-vm       Run the owned direct-boot KVM timer lifecycle probe' \
	  '  make timer-probe-verify   Run clippy/test/inspect/vm' \
	  '  Timer VM variables: VERIFY_RUN_ID, VERIFY_VM_NAME, VERIFY_VM_URI, TIMER_PROBE_VM_INITRAMFS'
$(eval $(call probe_rules,timer-probe,TIMER_PROBE,loimi-timer-probe,probe-toolchain,timer-probe map-probe probe))

timer-probe-test: timer-probe-build probe-workspace-test
	@TIMER_PROBE_REQUIRE_BUILD=1 $(PYTHON) tests/probe/timer_probe_cli_test.py -v
timer-probe-vm: timer-probe-build
	@TIMER_PROBE_VM_INITRAMFS="$(TIMER_PROBE_VM_INITRAMFS)" bash harness/timer-probe/vm.sh
	@TIMER_PROBE_MANIFEST_PATH="$(TIMER_PROBE_VM_INITRAMFS).manifest.json" \
		TIMER_PROBE_SUMMARY_PATH="artifacts/timer-probe/$(VERIFY_RUN_ID)-lifecycle.json" \
		$(PYTHON) tests/probe/timer_probe_vm_test.py -v
