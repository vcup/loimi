# Exclusive operations change the checkout or remove active evidence.
ifneq ($(filter major minor patch dev version-bump release clean review-candidate,$(MAKECMDGOALS)),)
ifneq ($(words $(MAKECMDGOALS)),1)
$(error Version changes, release, review-candidate and clean require a standalone invocation)
endif
endif

# Keep explicit -j settings and inherited jobservers. Limit memory-heavy suites.
ifeq ($(filter -j% --jobserver%,$(MAKEFLAGS)),)
ifneq ($(filter build check accept test verify-all verify-integration verify-static webui-verify product-single-test,$(MAKECMDGOALS)),)
MAKEFLAGS += -j$(shell nproc | awk '{ print ($$1 < 4 ? $$1 : 4) }') --output-sync=target
endif
endif

.DEFAULT_GOAL := help
.PHONY: help help-all build test check accept verify verify-all major minor patch dev release-plan review-candidate release clean
# Zsh scans literal rules for targets and skips .PHONY declarations.
help-all build test check accept verify verify-all major minor patch dev release-plan review-candidate release clean:
help:
	@printf '%s\n' 'Loimi verification targets' \
	  '  Build      build (gateway + UI)  check (format and lint)' \
	  '  Test       test (local suites)  product-test (Rust)  webui-test (UI)' \
	  '  Accept     accept (single binary, browser and 3 VMs)' \
	  '  Verify     verify (ordered gates)  verify-all (gates, product, UI, probes and VMs)' \
	  '  Version    major | minor | patch | dev (signed commit + local tag)' \
	  '  Publish    release-plan -> review-candidate -> approvals -> release' \
	  '  Details    help-all  verify-help  product-help  product-vm-help  webui-help  version-help'

# Load the shared graph only for actual tasks. Completion reads the public database.
ifneq ($(filter-out help Makefile,$(MAKECMDGOALS)),)
# Zsh follows literal includes even inside inactive conditionals.
$(eval include mk/graph.mk)
endif
