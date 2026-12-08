# v0.1.0 Rust production backend: public core, HTTP API, and CLI seams.
CARGO ?= cargo
.PHONY: product-test product-help
product-test:
	$(CARGO) test --locked -p loimi-core -p loimi
product-help:
	@printf '%s\n' '  make product-test     Run Rust core and public HTTP/CLI product tests'
