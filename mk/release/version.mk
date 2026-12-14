# Release version management; the root Makefile includes this fragment.
PYTHON ?= python3
CLIFF_ROOT := $(CURDIR)/target/release-tools
export GIT_CLIFF ?= $(or $(wildcard $(CLIFF_ROOT)/bin/git-cliff),git-cliff)
CLIFF = "$(GIT_CLIFF)" --config cliff.toml

.PHONY: changelog-install changelog changelog-preview changelog-check version major minor patch dev version-check version-help

changelog-install:
	cargo install --locked --root "$(CLIFF_ROOT)" --version =2.14.2 git-cliff

changelog-preview:
	@$(PYTHON) tools/version.py --root . preview

changelog:
	@set -eu; tmp=$$(mktemp ./CHANGELOG.md.XXXXXX); trap 'rm -f "$$tmp"' EXIT; \
	  $(CLIFF) > "$$tmp"; chmod 644 "$$tmp"; mv "$$tmp" CHANGELOG.md

changelog-check:
	@set -eu; tmp=$$(mktemp); trap 'rm -f "$$tmp"' EXIT; \
	  $(CLIFF) > "$$tmp"; diff -u CHANGELOG.md "$$tmp"

version:
	@$(PYTHON) tools/version.py --root . status

major minor patch dev:
	@$(PYTHON) tools/version.py --root . bump $@ --commit
	@$(PYTHON) tools/review_candidate.py --root . || { echo "Version bumped. Retry only make review-candidate to regenerate the review receipt." >&2; exit 1; }

version-check:
	$(PYTHON) tools/version.py --root . check

.PHONY: release-plan release
release-plan: changelog-check
	$(PYTHON) tools/release.py

release: changelog-check
	$(PYTHON) tools/release.py --publish

version-help:
	@echo '  make changelog-install  Install git-cliff 2.14.2 locally'
	@echo '  make changelog-preview  Preview unreleased changes with git-cliff'
	@echo '  make changelog          Regenerate CHANGELOG.md from Git tags'
	@echo '  make changelog-check    Compare CHANGELOG.md with Git history'
	@echo '  make version            Show release status and pending changes (read-only)'
	@echo '  make major|minor|patch|dev  Sign a local version commit, tag and prepare review'
	@echo '  make release            Verify approvals and publish master and its tag atomically'
