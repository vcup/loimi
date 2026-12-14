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
include mk/probes/tcx.mk
include mk/probes/map.mk
include mk/probes/timer.mk

verify-all: verify version-check probe-verify product-test webui-verify product-vm-verify map-probe-verify timer-probe-verify

.PHONY: test help-all
test: product-test webui-test verify-tests test-contract-matrix test-guest-integration
help-all: verify-help review-candidate-help version-help product-help product-vm-help webui-help probe-help map-probe-help timer-probe-help

build: loimi-single webui-package
check: verify-static webui-fmt webui-clippy
accept: product-single-test product-vm-verify
