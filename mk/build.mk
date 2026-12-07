# Engineering foundation, explicitly not a product build before a workspace exists
.PHONY: verify-build
verify-build:
	$(PYTHON) tools/check_build.py --config "$(VERIFY_CONFIG)"
