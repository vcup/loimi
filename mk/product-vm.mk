# v0.3.0 DHCP/DNS/forwarding gateway/client/upstream 3-VM product scene (Makefile fragment).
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

# The NAT profile the scene proves. `constants.py` reads the same variable and
# derives everything from it (baked config, expected client peer, upstream return
# route, markers); this fragment only translates the profile into the build's
# cargo feature set, and the two sides are cross-checked by
# `harness/product/orchestrator.py` before a single domain is defined.
#
#   none       (default) released configuration: no NAT implementation, the
#              gateway forwards (`net.ipv4.ip_forward`) and rewrites nothing.
#   netfilter  escape hatch and comparison profile: `--features nat-netfilter`,
#              masquerade on, upstream sees the gateway's address.
PRODUCT_NAT_BACKEND ?= none

ifeq ($(PRODUCT_NAT_BACKEND),none)
PRODUCT_FEATURES ?=
else ifeq ($(PRODUCT_NAT_BACKEND),netfilter)
PRODUCT_FEATURES ?= --features nat-netfilter
else
$(error PRODUCT_NAT_BACKEND must be none or netfilter, got '$(PRODUCT_NAT_BACKEND)')
endif

# The profile has to reach every step that reads `constants.py`; exporting it
# once here is what keeps the build, the images, the orchestrator and the
# evidence gate on one value.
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
	  '  Product VM variables: PRODUCT_VM_PREFIX, PRODUCT_VM_URI, PRODUCT_VM_KERNEL,' \
	  '               PRODUCT_VM_GATEWAY_INITRAMFS, PRODUCT_VM_CLIENT_INITRAMFS,' \
	  '               PRODUCT_VM_UPSTREAM_INITRAMFS, PRODUCT_VM_STATE_DIR,' \
	  '               PRODUCT_VM_SERIAL_DIR, PRODUCT_VM_TIMEOUT, VERIFY_RUN_ID' \
	  '  NAT profiles (PRODUCT_NAT_BACKEND):' \
	  '               none       (default) forward only, no NAT implementation compiled' \
	  '               netfilter  escape hatch: nftables masquerade, comparison profile'

# Both profiles build the same package with different features, so cargo writes
# both to `target/release/loimi`: building one silently replaces the other's
# binary. Copy the fresh build to the profile-scoped path that the builder, the
# orchestrator and the evidence gate bind, so each run's binary is an artifact of
# record rather than a mutable build output.
product-build:
	$(CARGO) build --locked --release -p loimi $(PRODUCT_FEATURES)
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

product-vm-run: product-vm-initramfs product-vm-sources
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
