# Exhaustive verification orchestration model
.PHONY: verify-formal
verify-formal:
	$(PYTHON) tools/formal_check.py --config "$(VERIFY_CONFIG)"
