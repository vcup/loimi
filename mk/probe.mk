# Rust/Aya TC probe public entry points. Toolchain preparation is isolated under artifacts/.
PROBE_TOOLCHAIN_DIR ?= artifacts/probe-toolchain
PROBE_OFFLINE ?= 0
PROBE_LOCKED_FLAGS = $(strip $(PROBE_CARGO_FLAGS) $(if $(filter 1,$(PROBE_OFFLINE)),--offline)) --locked
PROBE_RUST_SRC_ROOT := $(abspath $(PROBE_TOOLCHAIN_DIR))/sysroot/lib/rustlib/src/rust/library
PROBE_BPF_OBJECT := target/probes/bpfel-unknown-none/release/loimi-probe-ebpf
PROBE_BINARY := target/probes/debug/loimi-bpf-probe
PROBE_VM_INITRAMFS ?= artifacts/vm/probe-initramfs-$(VERIFY_RUN_ID).img
PROBE_TEST_INITRAMFS := artifacts/vm/probe-test-initramfs-$(VERIFY_RUN_ID).img
PROBE_RUSTFLAGS := --cfg=bpf_target_arch="x86_64" -Cdebuginfo=2 -Clink-arg=--btf

.PHONY: probe-build probe-inspect probe-vm probe-test probe-clippy probe-verify probe-toolchain probe-initramfs probe-help verify-all
probe-help:
	@printf '%s\n' \
	  '  make probe-build       Build the locked Rust/Aya userspace and BPF objects' \
	  '  make probe-inspect     Inspect ELF/BTF/maps/sections/license/hash' \
	  '  make probe-vm          Run the probe in an owned direct-boot libvirt VM' \
	  '  make probe-test        Run Rust and public CLI/Make probe tests' \
	  '  make probe-clippy      Lint host targets and the bpfel eBPF target separately' \
	  '  make probe-verify      Run probe-clippy/probe-test/probe-inspect/probe-vm' \
	  '  make verify-all        Run generic, version, TCX, product, WebUI, 3-VM, map, and timer verification' \
	  '  PROBE_OFFLINE=1       Use only cached dependencies and rust-src' \
	  '  Probe VM variables: VERIFY_RUN_ID, VERIFY_VM_NAME, VERIFY_VM_URI, PROBE_VM_INITRAMFS'
probe-toolchain:
	@PROBE_OFFLINE="$(PROBE_OFFLINE)" PROBE_TOOLCHAIN_DIR="$(PROBE_TOOLCHAIN_DIR)" bash harness/probe/toolchain.sh

probe-build: probe-toolchain
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) build $(PROBE_LOCKED_FLAGS) --release --target bpfel-unknown-none -p loimi-probe-ebpf -Z build-std=core
	@$(PROBE_CARGO) build $(PROBE_LOCKED_FLAGS) -p loimi-bpf-probe
	@$(PROBE_CARGO) build $(PROBE_LOCKED_FLAGS) --release -p loimi-bpf-probe
	@RUSTFLAGS='-C target-feature=+crt-static' $(PROBE_CARGO) build $(PROBE_LOCKED_FLAGS) --release -p loimi-probe-init

probe-inspect: probe-build
	@$(PROBE_BINARY) inspect --object $(PROBE_BPF_OBJECT)

probe-clippy: probe-toolchain
	@$(PROBE_CARGO) clippy $(PROBE_LOCKED_FLAGS) --workspace --exclude loimi-probe-ebpf --exclude loimi-map-probe-ebpf --exclude loimi-timer-probe-ebpf --all-targets -- -D warnings
	@RUSTC_BOOTSTRAP=1 RUSTFLAGS='$(PROBE_RUSTFLAGS)' \
		__CARGO_TESTS_ONLY_SRC_ROOT="$(PROBE_RUST_SRC_ROOT)" \
		$(PROBE_CARGO) clippy $(PROBE_LOCKED_FLAGS) -p loimi-probe-ebpf -Z build-std=core --target bpfel-unknown-none -- -D warnings

probe-initramfs: probe-build
	@$(PYTHON) harness/probe/build_initramfs.py --output "$(PROBE_TEST_INITRAMFS)"

probe-vm: probe-build
	@PROBE_VM_INITRAMFS="$(PROBE_VM_INITRAMFS)" bash harness/probe/vm.sh
	@PROBE_MANIFEST_PATH="$(PROBE_VM_INITRAMFS).manifest.json" $(PYTHON) tests/probe_vm_test.py -v

probe-test: probe-build
	@$(PROBE_CARGO) test $(PROBE_LOCKED_FLAGS) --workspace
	@PROBE_REQUIRE_BUILD=1 $(PYTHON) tests/probe_cli_test.py -v
	@$(PYTHON) -m unittest discover -s tests/probe -v

probe-verify: probe-clippy probe-test probe-inspect probe-vm
