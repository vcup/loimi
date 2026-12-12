# Loimi first-class verification entry point.
#
# `.NOTPARALLEL` is a correctness guard, not a speed knob. These targets are not
# independent: `product-test` needs `--test-threads=1` and owns loopback 67/53 plus
# its own nft table, `product-vm-verify`/`map-probe-*`/`timer-probe-*` each start a
# libvirt domain, `verify-formal` writes a run-scoped artifact under a fixed
# evidence directory, and `verify` drives the same static/formal/build/vm chain the
# other targets touch. A single `make -j verify-all` would run them against each
# other -- the concurrency the formal-strategy review (§5.2) forbids and the
# test-assumption review (§6.1) found had no guard at all. Without this line the
# only thing preventing it was that nobody had typed `-j`; luck is not protection.
#
# The line is unconditional (not `ifdef MAKEFLAGS`) because the hazard exists
# whenever the top-level invocation is parallel, and a conditional form is exactly
# the kind of guard that silently stops applying after a refactor. `verify-all` is
# the aggregation entry, so serialising it is the intended semantics.
.NOTPARALLEL:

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
