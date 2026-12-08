# Loimi first-class verification entry point.
include mk/common.mk
include mk/static.mk
include mk/formal.mk
include mk/build.mk
include mk/vm.mk
include mk/verify.mk
include mk/probe.mk
include mk/map-probe.mk
include mk/timer-probe.mk

verify-all: map-probe-verify timer-probe-verify

help: probe-help map-probe-help timer-probe-help
