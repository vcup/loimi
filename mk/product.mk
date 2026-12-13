# Rust production backend: public core, HTTP API, and CLI seams.
CARGO ?= cargo
# Run isolated LAN port tests sequentially.
PRODUCT_TEST_ARGS ?= --test-threads=1
.PHONY: product-test product-test-default product-help packaging-test
packaging-test: loimi-single
	TMPDIR="$(CURDIR)/target" sh packaging/test-install.sh target/release/loimi

product-test: product-test-default
product-test-default:
	$(CARGO) test --locked -p loimi-core -- $(PRODUCT_TEST_ARGS)
	$(CARGO) test --locked -p loimi -- $(PRODUCT_TEST_ARGS)
.PHONY: loimi-single
loimi-single: webui-build
	$(CARGO) build --locked --release -p loimi
	sha256sum target/release/loimi >target/loimi-single.sha256

.PHONY: product-single-test
product-single-test: packaging-test webui-package product-vm-wan-test product-vm-deployment-test product-vm-ownct-load product-wan-isolation
	$(PYTHON) -B tests/single_boot.py target/release/loimi
	$(WEBUI_VENV_PYTHON) -B tests/webui/single_binary.py --binary target/release/loimi
	$(WEBUI_VENV_PYTHON) -B tests/webui/package_browser.py
	LOIMI_TEST_BINARY="$(CURDIR)/target/release/loimi" $(WEBUI_VENV_PYTHON) -B tests/webui/wan_browser.py
	$(WEBUI_VENV_PYTHON) -B tests/webui/multi_browser.py
	sha256sum -c target/loimi-single.sha256

product-help:
	@printf '%s\n' \
	  '  make loimi-single          Build release loimi with embedded WebUI and ownct' \
	  '  make product-single-test   Verify the release payload across installation, KVM and Chrome' \
	  '  make product-test            Run core and public HTTP/CLI tests for the shipped binary' \
	  '  make product-vm-wan-test    Exercise ownct NAT and WAN protocols in KVM' \
	  '  make packaging-test           Check staged installation and failed upgrades'
