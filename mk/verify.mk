# JSON-driven ordered orchestration and evidence
.PHONY: verify verify-plan verify-report
verify: verify-policy verify-plan
	@$(PYTHON) tools/verify.py run --config "$(VERIFY_CONFIG)" --evidence-dir "$(VERIFY_EVIDENCE_DIR)"
verify-plan:
	@$(PYTHON) tools/verify.py plan --config "$(VERIFY_CONFIG)"
verify-report:
	@$(PYTHON) tools/verify.py report --evidence-dir "$(VERIFY_EVIDENCE_DIR)"
