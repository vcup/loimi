# Public build verification seam; probe crates use the separate probe-* targets
.PHONY: verify-build
verify-build:
	$(PYTHON) tools/check_build.py --config "$(VERIFY_CONFIG)"
