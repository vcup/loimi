# Loimi first-class verification entry point.
include mk/common.mk
include mk/version.mk
include mk/product.mk
include mk/webui.mk
include mk/product-vm.mk
include mk/static.mk
include mk/formal.mk
include mk/build.mk
include mk/vm.mk
include mk/verify.mk
include mk/review.mk
include mk/probe.mk
include mk/map-probe.mk
include mk/timer-probe.mk

verify-all: verify version-check probe-verify product-test webui-verify product-vm-verify map-probe-verify timer-probe-verify

help: version-help product-help product-vm-help webui-help probe-help map-probe-help timer-probe-help
