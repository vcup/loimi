# Rust/Aya map-in-map generation probe public entry points.
MAP_PROBE_TOOLCHAIN_DIR ?= artifacts/probe-toolchain
MAP_PROBE_RUST_SRC_ROOT := $(abspath $(MAP_PROBE_TOOLCHAIN_DIR))/sysroot/lib/rustlib/src/rust/library
MAP_PROBE_BPF_OBJECT := target/probes/bpfel-unknown-none/release/loimi-map-probe-ebpf
MAP_PROBE_BINARY := target/probes/debug/loimi-map-probe
MAP_PROBE_VM_INITRAMFS ?= artifacts/vm/map-initramfs-$(VERIFY_RUN_ID).img
MAP_PROBE_RUSTFLAGS := --cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf

.PHONY: map-probe-build map-probe-inspect map-probe-test map-probe-clippy map-probe-vm map-probe-verify map-probe-help
map-probe-help:
	@printf '%s\n' \
	  '  make map-probe-build    Build the locked Rust/Aya map-in-map probe' \
	  '  make map-probe-inspect  Inspect ELF/BTF/map-in-map/inner template/hash' \
	  '  make map-probe-test     Run Rust and public CLI/Make map probe tests' \
	  '  make map-probe-clippy   Lint host and bpfel targets separately' \
	  '  make map-probe-vm       Run the owned direct-boot KVM generation probe' \
	  '  make map-probe-verify   Run clippy/test/inspect/vm' \
	  '  Map VM variables: VERIFY_RUN_ID, VERIFY_VM_NAME, VERIFY_VM_URI, MAP_PROBE_VM_INITRAMFS'
map-probe-toolchain:
	@bash harness/probe/toolchain.sh
map-probe-build: map-probe-toolchain
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(MAP_PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(MAP_PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release --target bpfel-unknown-none -p loimi-map-probe-ebpf -Z build-std=core
	@$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked -p loimi-map-probe
	@$(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release -p loimi-map-probe -p loimi-map-probe-init
	@RUSTFLAGS='-C target-feature=+crt-static' $(PROBE_CARGO) build $(PROBE_CARGO_FLAGS) --offline --locked --release -p loimi-map-probe-init
map-probe-inspect: map-probe-build
	@$(MAP_PROBE_BINARY) inspect --object $(MAP_PROBE_BPF_OBJECT)
map-probe-clippy: map-probe-toolchain
	@$(PROBE_CARGO) clippy $(PROBE_CARGO_FLAGS) --offline --workspace --exclude loimi-map-probe-ebpf --exclude loimi-probe-ebpf --exclude loimi-timer-probe-ebpf --all-targets --locked -- -D warnings
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(MAP_PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(MAP_PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) clippy $(PROBE_CARGO_FLAGS) --offline -p loimi-map-probe-ebpf -Z build-std=core --target bpfel-unknown-none --locked -- -D warnings
map-probe-test: map-probe-build
	@$(PROBE_CARGO) test $(PROBE_CARGO_FLAGS) --offline --workspace --locked
	@MAP_PROBE_REQUIRE_BUILD=1 $(PYTHON) tests/map_probe_cli_test.py -v
map-probe-vm: map-probe-build
	@MAP_PROBE_VM_INITRAMFS="$(MAP_PROBE_VM_INITRAMFS)" bash harness/map-probe/vm.sh
	@MAP_PROBE_MANIFEST_PATH="$(MAP_PROBE_VM_INITRAMFS).manifest.json" \
		MAP_PROBE_SUMMARY_PATH="artifacts/map-probe/$(VERIFY_RUN_ID)-lifecycle.json" \
		$(PYTHON) tests/map_probe_vm_test.py -v
map-probe-verify: map-probe-clippy map-probe-test map-probe-inspect map-probe-vm
