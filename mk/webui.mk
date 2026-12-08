# Leptos CSR WebUI: public build, wire-contract and browser seams.
CARGO ?= cargo
TRUNK ?= trunk
WEBUI_PYTHON ?= python3
# Earlier product.mk defines CARGO=cargo; prefer an explicit environment/CLI value,
# otherwise use the system toolchain rather than a rustup shim without a default.
ifeq ($(origin CARGO),file)
WEBUI_CARGO := /usr/bin/cargo
else
WEBUI_CARGO := $(CARGO)
endif
WEBUI_DIR := webui
WEBUI_DIST := $(WEBUI_DIR)/dist
WEBUI_TARGET := wasm32-unknown-unknown
# Browser driven by the acceptance gate: firefox, chrome, or empty to auto-detect.
WEBUI_BROWSER ?= firefox
WEBUI_RUSTFLAGS := RUSTC=$(if $(RUSTC),$(RUSTC),/usr/bin/rustc) RUSTDOC=$(if $(RUSTDOC),$(RUSTDOC),/usr/bin/rustdoc)
# Opt-in browser environment: never a prerequisite of the gates below.
WEBUI_VENV ?= tests/webui/.venv
WEBUI_VENV_PYTHON := $(WEBUI_VENV)/bin/python
WEBUI_REQUIREMENTS := tests/webui/requirements.txt

.PHONY: webui-build webui-test webui-browser-env webui-browser-test webui-verify webui-help
webui: webui-build

webui-build:
	python3 $(WEBUI_DIR)/build_tokens.py --check
	$(WEBUI_RUSTFLAGS) $(WEBUI_CARGO) build --locked -p loimi-webui --target $(WEBUI_TARGET)
	cd $(WEBUI_DIR) && $(WEBUI_RUSTFLAGS) $(TRUNK) build --release

webui-test:
	python3 -m unittest discover -s tests/webui -v
	$(WEBUI_RUSTFLAGS) $(WEBUI_CARGO) test --locked -p loimi-webui

webui-browser-env:
	$(WEBUI_PYTHON) -m venv $(WEBUI_VENV)
	$(WEBUI_VENV_PYTHON) -m pip install -r $(WEBUI_REQUIREMENTS)
	@printf '%s\n' \
	  'browser env ready: make webui-browser-test WEBUI_PYTHON=$(WEBUI_VENV_PYTHON)'

webui-browser-test: webui-build
	LOIMI_WEBUI_BROWSER_KIND=$(WEBUI_BROWSER) $(WEBUI_PYTHON) tests/webui/browser_test.py

webui-verify: webui-test webui-browser-test

webui-help:
	@printf '%s\n' \
	  '  make webui-build         Generate tokens and build the Leptos CSR bundle' \
	  '  make webui-test          Check token invariants, API models, and public build' \
	  '  make webui-browser-env   (optional) Create $(WEBUI_VENV) and install $(WEBUI_REQUIREMENTS)' \
	  '  make webui-browser-test  Build and exercise the UI with a real browser' \
	  '  make webui-verify        Run webui-test and webui-browser-test' \
	  '' \
	  'Browser gate prerequisites (make webui-browser-test / make webui-verify):' \
	  '  Selenium 4      installed in the Python named by WEBUI_PYTHON (default: python3).' \
	  '                  Reproduce it with: make webui-browser-env WEBUI_PYTHON=$(WEBUI_VENV_PYTHON)' \
	  '  WEBUI_VENV      where webui-browser-env builds that environment (default: $(WEBUI_VENV))' \
	  '  WEBUI_BROWSER   firefox (default), chrome, or empty to auto-detect a drivable browser' \
	  '  Firefox         geckodriver on PATH, plus a Firefox binary' \
	  '                  (LOIMI_WEBUI_FIREFOX, default /opt/firefox-nightly/firefox)' \
	  '  Chrome          chromedriver on PATH or LOIMI_WEBUI_CHROMEDRIVER, plus a Chrome binary' \
	  '                  (LOIMI_WEBUI_CHROME or the Selenium Manager cache ~/.cache/selenium)' \
	  'webui-browser-env is opt-in: no gate above depends on it, and it touches no UI source.' \
	  'It needs PyPI access and fails loudly when the pinned install cannot be satisfied.'
