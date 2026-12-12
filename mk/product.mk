# Rust production backend: public core, HTTP API, and CLI seams.
CARGO ?= cargo
# The LAN lifecycle product test re-executes itself inside `unshare -rn` (its own
# loopback, ports 67/53, and — in the escape-hatch build — an owned nftables
# table). `--test-threads=1` keeps the management-port lifecycle guard and that
# namespace re-exec serialized.
# A host without `unshare -rn` reports `LAN_NAMESPACE_SKIP`, never a silent pass.
PRODUCT_TEST_ARGS ?= --test-threads=1
# No NAT feature is a default. `NAT_NETFILTER_FEATURES` is the escape-hatch
# build: it is exercised **in addition** to the default one, never instead of it,
# because the default binary's contract (forward, rewrite nothing, contain no
# `nft` call) is what a released build must satisfy.
NAT_NETFILTER_FEATURES ?= --features nat-netfilter
.PHONY: product-test product-test-default product-test-netfilter product-help
# The gate runs both worlds, in order: the default build first, so a regression
# in the released configuration cannot be hidden behind the escape hatch.
product-test: product-test-default product-test-netfilter
product-test-default:
	$(CARGO) test --locked -p loimi-core -- $(PRODUCT_TEST_ARGS)
	$(CARGO) test --locked -p loimi -- $(PRODUCT_TEST_ARGS)
# `--features nat-netfilter` is forwarded to every crate under test: the core
# tests compile the nftables fixtures only when it is on, and the product test
# reads `cfg!(feature = "nat-netfilter")` to assert the escape-hatch contract.
product-test-netfilter:
	$(CARGO) test --locked -p loimi-core $(NAT_NETFILTER_FEATURES) -- $(PRODUCT_TEST_ARGS)
	$(CARGO) test --locked -p loimi $(NAT_NETFILTER_FEATURES) -- $(PRODUCT_TEST_ARGS)
product-help:
	@printf '%s\n' \
	  '  make product-test            Run core and public HTTP/CLI tests in BOTH NAT builds' \
	  '  make product-test-default    Default build: nat-none, forwarding only, no nft' \
	  '  make product-test-netfilter  Escape hatch build: --features nat-netfilter'
