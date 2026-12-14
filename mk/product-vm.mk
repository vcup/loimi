# v0.4.0 DHCP/DNS/forwarding gateway/client/upstream 3-VM product scene (Makefile fragment).
# The lead integrates `include mk/product-vm.mk` into the root Makefile.
CARGO ?= cargo
PRODUCT_VM_PREFIX ?= loimi-product
PRODUCT_VM_URI ?= qemu:///session
PRODUCT_VM_KERNEL ?= /usr/lib/modules/$(shell uname -r)/vmlinuz
PRODUCT_VM_GATEWAY_INITRAMFS ?= artifacts/vm/product-gateway-$(VERIFY_RUN_ID)-$(PRODUCT_NAT_BACKEND).img
PRODUCT_VM_CLIENT_INITRAMFS ?= artifacts/vm/product-client-$(VERIFY_RUN_ID)-$(PRODUCT_NAT_BACKEND).img
PRODUCT_VM_UPSTREAM_INITRAMFS ?= artifacts/vm/product-upstream-$(VERIFY_RUN_ID)-$(PRODUCT_NAT_BACKEND).img
PRODUCT_VM_STATE_DIR ?= artifacts/product-vm/$(VERIFY_RUN_ID)-$(PRODUCT_NAT_BACKEND)-state
PRODUCT_VM_SERIAL_DIR ?= artifacts/product-vm/$(VERIFY_RUN_ID)-$(PRODUCT_NAT_BACKEND)-serial
PRODUCT_VM_TIMEOUT ?= 300
PRODUCT_VM_RUN_ID ?= $(VERIFY_RUN_ID)
PRODUCT_VM_SOURCE_REVISION ?= $(shell git rev-parse HEAD)
PRODUCT_VM_GATEWAY_BINARY ?= target/product-vm/$(PRODUCT_NAT_BACKEND)/loimi

PRODUCT_NAT_BACKEND ?= ebpf
ifneq ($(PRODUCT_NAT_BACKEND),ebpf)
$(error PRODUCT_NAT_BACKEND must be ebpf)
endif
export PRODUCT_NAT_BACKEND


.PHONY: product-vm-help product-build product-vm-initramfs product-vm-sources product-vm-run product-vm-down product-vm-test product-vm-verify
product-vm-help:
	@printf '%s\n' \
	  '  make product-build       Build the loimi release binary for the selected NAT profile (gateway payload)' \
	  '  make product-vm-initramfs Build the three role initramfs images' \
	  '  make product-vm-sources Verify the manifests bind every compiled/run source' \
	  '  make product-vm-run      Run the DHCP/DNS/LAN 3-VM scene and collect evidence' \
	  '  make product-vm-down     Destroy and clean the owned scene domains' \
	  '  make product-vm-test     Run unit/dry-run tests (no hypervisor needed)' \
	  '  make product-vm-verify   Build + test + run the real DHCP/DNS/LAN 3-VM scene' \
	  '  make product-vm-deployment-test  Verify systemd rollback and cold-boot network state under KVM' \
	  '  Product VM variables: PRODUCT_VM_PREFIX, PRODUCT_VM_URI, PRODUCT_VM_KERNEL,' \
	  '               PRODUCT_VM_GATEWAY_INITRAMFS, PRODUCT_VM_CLIENT_INITRAMFS,' \
	  '               PRODUCT_VM_UPSTREAM_INITRAMFS, PRODUCT_VM_STATE_DIR,' \
	  '               PRODUCT_VM_SERIAL_DIR, PRODUCT_VM_TIMEOUT, VERIFY_RUN_ID' \
	  '  NAT profile: ebpf (ownct)'

product-build: loimi-single
	@mkdir -p "$(dir $(PRODUCT_VM_GATEWAY_BINARY))"
	@cp target/release/loimi "$(PRODUCT_VM_GATEWAY_BINARY)"
	@printf '%s\n' "product-build: $(PRODUCT_NAT_BACKEND) binary -> $(PRODUCT_VM_GATEWAY_BINARY) ($$(sha256sum '$(PRODUCT_VM_GATEWAY_BINARY)' | cut -d' ' -f1))"

product-vm-initramfs: product-build
	@mkdir -p artifacts/vm
	$(PYTHON) harness/product/build_initramfs.py --role gateway --output "$(PRODUCT_VM_GATEWAY_INITRAMFS)"
	$(PYTHON) harness/product/build_initramfs.py --role client --output "$(PRODUCT_VM_CLIENT_INITRAMFS)"
	$(PYTHON) harness/product/build_initramfs.py --role upstream --output "$(PRODUCT_VM_UPSTREAM_INITRAMFS)"

# Cheap, hypervisor-free gate: the three manifests must bind the same source set
# the worktree compiles (recursive crates/**/*.rs) and runs (orchestrator, roles).
# A missing source would otherwise surface only as "zero drift" over a subset.
product-vm-sources:
	@$(PYTHON) tests/product_vm/manifest_source_check.py \
		--gateway "$(PRODUCT_VM_GATEWAY_INITRAMFS)" \
		--client "$(PRODUCT_VM_CLIENT_INITRAMFS)" \
		--upstream "$(PRODUCT_VM_UPSTREAM_INITRAMFS)"

product-vm-run: product-vm-initramfs .WAIT product-vm-sources
	@mkdir -p artifacts/product-vm
	$(PYTHON) harness/product/orchestrator.py lifecycle \
		--prefix "$(PRODUCT_VM_PREFIX)" --uri "$(PRODUCT_VM_URI)" \
		--kernel "$(PRODUCT_VM_KERNEL)" \
		--initramfs "$(PRODUCT_VM_GATEWAY_INITRAMFS)" "$(PRODUCT_VM_CLIENT_INITRAMFS)" "$(PRODUCT_VM_UPSTREAM_INITRAMFS)" \
		--state-dir "$(PRODUCT_VM_STATE_DIR)" --serial-dir "$(PRODUCT_VM_SERIAL_DIR)" \
		--timeout-seconds "$(PRODUCT_VM_TIMEOUT)"
	@PRODUCT_VM_SUMMARY_PATH="$(PRODUCT_VM_STATE_DIR)/lifecycle-summary.json" \
		PRODUCT_VM_STATE_DIR="$(PRODUCT_VM_STATE_DIR)" \
		PRODUCT_VM_PREFIX="$(PRODUCT_VM_PREFIX)" \
		PRODUCT_VM_KERNEL="$(PRODUCT_VM_KERNEL)" \
		PRODUCT_VM_INITRAMFS_GATEWAY="$(PRODUCT_VM_GATEWAY_INITRAMFS)" \
		PRODUCT_VM_INITRAMFS_CLIENT="$(PRODUCT_VM_CLIENT_INITRAMFS)" \
		PRODUCT_VM_INITRAMFS_UPSTREAM="$(PRODUCT_VM_UPSTREAM_INITRAMFS)" \
		PRODUCT_VM_GATEWAY_BINARY="$(PRODUCT_VM_GATEWAY_BINARY)" \
		PRODUCT_VM_RUN_ID="$(PRODUCT_VM_RUN_ID)" \
		PRODUCT_VM_SOURCE_REVISION="$(PRODUCT_VM_SOURCE_REVISION)" \
		VERIFY_RUN_ID="$(VERIFY_RUN_ID)" \
		$(PYTHON) tests/product_vm/product_vm_evidence_check.py

product-vm-down:
	@$(PYTHON) harness/product/orchestrator.py down \
		--prefix "$(PRODUCT_VM_PREFIX)" --uri "$(PRODUCT_VM_URI)" \
		--kernel "$(PRODUCT_VM_KERNEL)" \
		--initramfs "$(PRODUCT_VM_GATEWAY_INITRAMFS)" "$(PRODUCT_VM_CLIENT_INITRAMFS)" "$(PRODUCT_VM_UPSTREAM_INITRAMFS)" \
		--state-dir "$(PRODUCT_VM_STATE_DIR)" --serial-dir "$(PRODUCT_VM_SERIAL_DIR)"

product-vm-test:
	@$(PYTHON) -m unittest discover -s tests/product_vm -p 'test_*.py' -v

product-vm-verify: product-vm-test product-vm-run

# Every scenario below must exercise the embedded release payload.
product-vm-wan-test product-vm-deployment-test product-wan-isolation: export LOIMI_TEST_BINARY := $(CURDIR)/target/release/loimi

.PHONY: product-vm-wan-test
PRODUCT_VM_WAN_JOBS ?= 2
product-vm-wan-test: loimi-single
	$(PYTHON) -B harness/product/wan_suite.py --jobs "$(PRODUCT_VM_WAN_JOBS)" --kernel "$(PRODUCT_VM_KERNEL)"

.PHONY: product-vm-ownct-load product-wan-isolation
product-vm-ownct-load: loimi-single
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/ownct_recovery.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/ownct_load.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"

product-wan-isolation: loimi-single
	$(PYTHON) -B tests/wan_isolation.py

.PHONY: product-vm-deployment-test
product-vm-deployment-test: loimi-single
	$(PYTHON) -B harness/product/systemd_smoke.py
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/upgrade_gateway.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/cold_boot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
	TMPDIR="$(CURDIR)/target" $(PYTHON) -B harness/product/lan_cold_boot.py --binary target/release/loimi --kernel "$(PRODUCT_VM_KERNEL)"
