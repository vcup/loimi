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
timer-probe-build: probe-toolchain
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(TIMER_PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(TIMER_PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release --target bpfel-unknown-none -p loimi-timer-probe-ebpf -Z build-std=core
	@$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked -p loimi-timer-probe
	@$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release -p loimi-timer-probe -p loimi-timer-probe-init
	@RUSTFLAGS='-C target-feature=+crt-static' $(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release -p loimi-timer-probe-init
timer-probe-inspect: timer-probe-build
	@$(TIMER_PROBE_BINARY) inspect --object $(TIMER_PROBE_BPF_OBJECT)
timer-probe-clippy: probe-toolchain
	@$(PROBE_CARGO) clippy $(PROBE_CARGO_FLAGS) --offline --workspace --exclude loimi-timer-probe-ebpf --exclude loimi-map-probe-ebpf --exclude loimi-probe-ebpf --all-targets --locked -- -D warnings
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(TIMER_PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(TIMER_PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) clippy $(PROBE_CARGO_FLAGS) --offline -p loimi-timer-probe-ebpf -Z build-std=core --target bpfel-unknown-none --locked -- -D warnings
timer-probe-test: timer-probe-build
	@$(PROBE_CARGO) test $(PROBE_CARGO_FLAGS) --offline --workspace --locked
	@TIMER_PROBE_REQUIRE_BUILD=1 $(PYTHON) tests/timer_probe_cli_test.py -v
timer-probe-vm: timer-probe-build
	@TIMER_PROBE_VM_INITRAMFS="$(TIMER_PROBE_VM_INITRAMFS)" bash harness/timer-probe/vm.sh
	@TIMER_PROBE_MANIFEST_PATH="$(TIMER_PROBE_VM_INITRAMFS).manifest.json" \
		TIMER_PROBE_SUMMARY_PATH="artifacts/timer-probe/$(VERIFY_RUN_ID)-lifecycle.json" \
		$(PYTHON) tests/timer_probe_vm_test.py -v
timer-probe-verify: timer-probe-clippy timer-probe-test timer-probe-inspect timer-probe-vm
