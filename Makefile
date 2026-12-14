# Exclusive operations change the checkout or remove active evidence.
ifneq ($(filter major minor patch dev version-bump release clean review-candidate,$(MAKECMDGOALS)),)
ifneq ($(words $(MAKECMDGOALS)),1)
$(error Version changes, release, review-candidate and clean require a standalone invocation)
endif
endif

# Keep explicit -j settings and inherited jobservers. Limit memory-heavy suites.
ifeq ($(filter -j% --jobserver%,$(MAKEFLAGS)),)
ifneq ($(filter test verify-all verify-integration verify-static webui-verify product-single-test,$(MAKECMDGOALS)),)
MAKEFLAGS += -j$(shell nproc | awk '{ print ($$1 < 4 ? $$1 : 4) }') --output-sync=target
endif
endif

include mk/common.mk
include mk/version.mk
include mk/product.mk
include mk/webui.mk
include mk/product-vm.mk
include mk/static.mk
include mk/integration.mk
include mk/build.mk
include mk/vm.mk
include mk/verify.mk
include mk/review.mk
include mk/probe.mk
include mk/map-probe.mk
include mk/timer-probe.mk

verify-all: verify version-check probe-verify product-test webui-verify product-vm-verify map-probe-verify timer-probe-verify

.PHONY: test help-all
test: product-test webui-test verify-tests test-contracts test-guest-integration
help-all: verify-help review-candidate-help version-help product-help product-vm-help webui-help probe-help map-probe-help timer-probe-help
