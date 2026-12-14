# Public build verification seam
.PHONY: verify-build
verify-build:
	$(PYTHON) tools/check_build.py --config "$(VERIFY_CONFIG)"
