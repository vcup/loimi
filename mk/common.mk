# Shared verification variables and discoverability
PYTHON := python3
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
VERIFY_VM_CMDLINE := console=ttyS0
VERIFY_VM_COMMAND := uname -a
VERIFY_VM_DRY_RUN :=
VERIFY_TIMEOUT := 600
SHELL := /bin/bash
.SHELLFLAGS := -eu -o pipefail -c
.DEFAULT_GOAL := help
MAKEFLAGS += --no-print-directory

.PHONY: help clean
help:
	@printf '%s\n' \
	  'Loimi verification targets:' \
	  '  make verify-plan       Validate config/verification.json and print the ordered plan' \
	  '  make verify-policy     Check machine-readable Makefile organization policy' \
	  '  make verify-docs       Check relative links in Markdown documentation' \
	  '  make verify-static     Run public-seam tests and machine-readable organization policy' \
	  '  make verify-formal     Exhaustively check the verification state machine' \
	  '  make verify-build      Check the engineering foundation (currently no product workspace)' \
	  '  make verify-vm         Run the explicit, ownership-scoped libvirt VM check' \
	  '                       (VERIFY_VM_BOOT=kernel uses --kernel/--initramfs and serial results)' \
	  '  make verify-vm-down    Safely clean the explicit owned VM, if a receipt exists' \
	  '  VM variables: VERIFY_VM_BOOT (image|kernel), VERIFY_VM_URI, VERIFY_VM_NAME,' \
	  '               VERIFY_VM_IMAGE, VERIFY_VM_POOL, VERIFY_VM_KERNEL, VERIFY_VM_INITRAMFS,' \
	  '               VERIFY_VM_CMDLINE, VERIFY_VM_SERIAL_LOG, VERIFY_VM_STATE_DIR,' \
	  '               VERIFY_VM_EVIDENCE_DIR, VERIFY_VM_COMMAND, VERIFY_VM_DRY_RUN, VERIFY_TIMEOUT,' \
	  '               VERIFY_VM_INITRAMFS, VERIFY_VM_VIRSH_TIMEOUT' \
	  '  make verify            Run static -> formal -> build -> vm and write JSON evidence' \
	  '  make verify-report     Read the latest JSON evidence (nonzero unless passed)' \
	  '  make clean             Safely down the owned VM, then remove generated evidence'
clean:
	$(PYTHON) tools/clean_verification.py --root . --evidence-dir "$(VERIFY_EVIDENCE_DIR)" --initramfs-dir "$(VERIFY_VM_INITRAMFS_DIR)"
