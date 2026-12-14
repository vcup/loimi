# Shared verification variables and discoverability
PYTHON := python3
PROBE_CARGO := cargo
PROBE_CARGO_FLAGS := --manifest-path probes/Cargo.toml --target-dir target/probes
VERIFY_CONFIG := config/verification.json
VERIFY_EVIDENCE_DIR := artifacts/verification
ifeq ($(strip $(VERIFY_RUN_ID)),)
VERIFY_RUN_ID := $(shell date -u +%Y%m%dT%H%M%S%N)
endif
export VERIFY_RUN_ID
VERIFY_VM_INITRAMFS_DEFAULT := artifacts/vm/initramfs-$(VERIFY_RUN_ID).img
VERIFY_VM_INITRAMFS_DIR := artifacts/vm
ifeq ($(strip $(VERIFY_VM_INITRAMFS)),)
VERIFY_VM_INITRAMFS := $(VERIFY_VM_INITRAMFS_DEFAULT)
endif
VERIFY_VM_SERIAL_LOG_DEFAULT := artifacts/verification/$(VERIFY_RUN_ID)-serial.log
ifeq ($(strip $(VERIFY_VM_SERIAL_LOG)),)
VERIFY_VM_SERIAL_LOG := $(VERIFY_VM_SERIAL_LOG_DEFAULT)
endif
VERIFY_VM_STATE_DIR_DEFAULT := artifacts/verification/$(VERIFY_RUN_ID)-vm-state
ifeq ($(strip $(VERIFY_VM_STATE_DIR)),)
VERIFY_VM_STATE_DIR := $(VERIFY_VM_STATE_DIR_DEFAULT)
endif
VERIFY_VM_EVIDENCE_DIR_DEFAULT := artifacts/verification/$(VERIFY_RUN_ID)-vm
ifeq ($(strip $(VERIFY_VM_EVIDENCE_DIR)),)
VERIFY_VM_EVIDENCE_DIR := $(VERIFY_VM_EVIDENCE_DIR_DEFAULT)
endif
VERIFY_VM_URI := qemu:///session
VERIFY_VM_NAME := loimi-verify
VERIFY_VM_POOL := default
VERIFY_VM_IMAGE :=
VERIFY_VM_BOOT := kernel
VERIFY_VM_KERNEL := /usr/lib/modules/$(shell uname -r)/vmlinuz
VERIFY_VM_VIRSH_TIMEOUT := 30
VERIFY_VM_CMDLINE := console=ttyS0 rdinit=/init
VERIFY_VM_COMMAND := uname -a
VERIFY_VM_DRY_RUN :=
VERIFY_TIMEOUT := 2400
export VERIFY_TIMEOUT
SHELL := /bin/bash
.SHELLFLAGS := -eu -o pipefail -c
.DEFAULT_GOAL := help
MAKEFLAGS += --no-print-directory

.PHONY: help verify-help clean
help:
	@printf '%s\n' 'Loimi verification targets' \
	  '  Build      loimi-single (gateway + UI)  webui-package (standalone UI)' \
	  '  Test       test (local suites)  product-test (Rust)  webui-test (UI)' \
	  '  Accept     product-single-test (KVM + browser)  product-vm-verify (3 VMs)' \
	  '  Verify     verify (ordered gates)  verify-all (gates, product, UI, probes and VMs)' \
	  '  Version    major | minor | patch | dev (signed commit + local tag)' \
	  '  Publish    release-plan -> review-candidate -> approvals -> release' \
	  '  Details    help-all  verify-help  product-help  product-vm-help  webui-help  version-help'
verify-help:
	@printf '%s\n' \
	  'Loimi verification targets:' \
	  '  Parallel suites default to up to 4 Make jobs. Override with make -jN.' \
	  '  WAN scenarios use PRODUCT_VM_WAN_JOBS=2 independently. Set to 1 for serial runs.' \
	  '  make verify-plan       Validate config/verification.json and print the ordered plan' \
	  '  make verify-policy     Check machine-readable Makefile organization policy' \
	  '  make verify-docs       Check relative links in Markdown documentation' \
	  '  make verify-static     Run public-seam tests and machine-readable organization policy' \
	  '  make verify-integration     Run unit and integration regressions' \
	  '  make verify-build      Check the production workspace; WebUI uses its wasm gate' \
	  '  make verify-vm         Run the explicit, ownership-scoped libvirt VM check' \
	  '                       (VERIFY_VM_BOOT=kernel uses --kernel/--initramfs and serial results)' \
	  '  make verify-vm-down    Safely clean the explicit owned VM, if a receipt exists' \
	  '  VM variables: VERIFY_VM_BOOT (image|kernel), VERIFY_VM_URI, VERIFY_VM_NAME,' \
	  '               VERIFY_VM_IMAGE, VERIFY_VM_POOL, VERIFY_VM_KERNEL, VERIFY_VM_INITRAMFS,' \
	  '               VERIFY_VM_CMDLINE, VERIFY_VM_SERIAL_LOG, VERIFY_VM_STATE_DIR,' \
	  '               VERIFY_VM_EVIDENCE_DIR, VERIFY_VM_COMMAND, VERIFY_VM_DRY_RUN, VERIFY_VM_VIRSH_TIMEOUT, VERIFY_TIMEOUT' \
	  '  make verify            Run static -> integration -> build -> vm and write JSON evidence' \
	  '  make verify-report     Read the latest JSON evidence (nonzero unless passed)' \
	  '  make clean             Safely down the owned VM, then remove generated evidence'
clean:
	$(PYTHON) tools/clean_verification.py --root . --evidence-dir "$(VERIFY_EVIDENCE_DIR)" --initramfs-dir "$(VERIFY_VM_INITRAMFS_DIR)"
