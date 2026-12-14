include mk/common.mk
include mk/release/version.mk
include mk/product/gateway.mk
include mk/product/webui.mk
include mk/product/vm.mk
include mk/verify/static.mk
include mk/verify/integration.mk
include mk/verify/build.mk
include mk/verify/vm.mk
include mk/verify/gates.mk
include mk/release/review.mk

verify-all: verify version-check product-test webui-verify product-vm-verify

.PHONY: test help-all
test: product-test webui-test verify-tests test-contract-matrix test-guest-integration
help-all: verify-help review-candidate-help version-help product-help product-vm-help webui-help
	@echo '  make verify-all        Run generic, version, product, WebUI and 3-VM verification'

build: loimi-single webui-package
check: verify-static webui-fmt webui-clippy
accept: product-single-test product-vm-verify
