# Real VM verification: the helper owns signal handling, evidence, and cleanup.
ifeq ($(VERIFY_VM_BOOT),kernel)
VM_UP_ARGS := --boot-mode direct --kernel "$(VERIFY_VM_KERNEL)" --initramfs "$(VERIFY_VM_INITRAMFS)" --cmdline "$(VERIFY_VM_CMDLINE)" --serial-log "$(VERIFY_VM_SERIAL_LOG)"
VM_RUN_ARGS := --timeout-seconds "$(VERIFY_TIMEOUT)"
ifeq ($(VERIFY_VM_INITRAMFS),$(VERIFY_VM_INITRAMFS_DEFAULT))
verify-vm: verify-vm-initramfs
endif
verify-vm: verify-vm-check
else ifeq ($(VERIFY_VM_BOOT),image)
VM_UP_ARGS := --boot-mode image --pool "$(VERIFY_VM_POOL)" --image "$(VERIFY_VM_IMAGE)"
VM_RUN_ARGS := --command "$(VERIFY_VM_COMMAND)" --timeout-seconds "$(VERIFY_TIMEOUT)"
else
$(error VERIFY_VM_BOOT must be image or kernel)
endif

.PHONY: verify-vm verify-vm-down verify-vm-initramfs verify-vm-check
verify-vm-check:
	@if [ -z "$(VERIFY_VM_KERNEL)" ] || [ ! -f "$(VERIFY_VM_KERNEL)" ]; then \
	  echo "VERIFY_VM_KERNEL must name an existing kernel; check VERIFY_VM_BOOT=$(VERIFY_VM_BOOT) VERIFY_VM_KERNEL=$(VERIFY_VM_KERNEL) VERIFY_VM_URI=$(VERIFY_VM_URI)" >&2; exit 2; \
	fi
verify-vm-initramfs: verify-vm-check
	@mkdir -p artifacts/vm
	$(PYTHON) harness/vm/build_initramfs.py --output "$(VERIFY_VM_INITRAMFS)"
verify-vm:
	@set -euo pipefail; \
	if [ "$(VERIFY_VM_BOOT)" = image ] && [ -z "$(VERIFY_VM_IMAGE)" ]; then \
	  echo 'VERIFY_VM_IMAGE must name an existing qcow2 image for VERIFY_VM_BOOT=image' >&2; exit 2; \
	fi; \
	exec $(PYTHON) tools/libvirt_vm.py lifecycle --name "$(VERIFY_VM_NAME)" --uri "$(VERIFY_VM_URI)" \
		--state-dir "$(VERIFY_VM_STATE_DIR)" --evidence-dir "$(VERIFY_VM_EVIDENCE_DIR)" \
		--virsh-timeout "$(VERIFY_VM_VIRSH_TIMEOUT)" $(VM_UP_ARGS) $(VM_RUN_ARGS) $(VERIFY_VM_DRY_RUN)
verify-vm-down:
	@$(PYTHON) tools/libvirt_vm.py down --name "$(VERIFY_VM_NAME)" --uri "$(VERIFY_VM_URI)" \
		--state-dir "$(VERIFY_VM_STATE_DIR)" --if-present $(VERIFY_VM_DRY_RUN)
