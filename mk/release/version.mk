# Release version management; the root Makefile includes this fragment.
PYTHON ?= python3
CLIFF_ROOT := $(CURDIR)/target/release-tools
export GIT_CLIFF ?= $(or $(wildcard $(CLIFF_ROOT)/bin/git-cliff),git-cliff)
CLIFF = "$(GIT_CLIFF)" --config cliff.toml
VERSION_BUMP ?= patch
VERSION_NO_CARGO ?=
VERSION_BUMP_FLAGS = $(if $(strip $(VERSION_NO_CARGO)),--no-cargo,)

.PHONY: changelog-install changelog changelog-preview changelog-check version-show version-check version-bump version-help

changelog-install:
	cargo install --locked --root "$(CLIFF_ROOT)" --version =2.14.2 git-cliff

changelog-preview:
	@$(CLIFF) --unreleased --strip all

changelog:
	@set -eu; tmp=$(mktemp ./CHANGELOG.md.XXXXXX); trap 'rm -f "$tmp"' EXIT; \
	  $(CLIFF) > "$tmp"; chmod 644 "$tmp"; mv "$tmp" CHANGELOG.md

changelog-check:
	@set -eu; tmp=$(mktemp); trap 'rm -f "$tmp"' EXIT; \
	  $(CLIFF) > "$tmp"; diff -u CHANGELOG.md "$tmp"

version-show:
	$(PYTHON) tools/version.py --root . show

.PHONY: major minor patch dev
major minor patch dev:
	$(PYTHON) tools/version.py --root . bump $@ --commit

version-check:
	$(PYTHON) tools/version.py --root . check

# Atomically bump VERSION/CHANGELOG/Cargo.toml/Cargo.lock unless VERSION_NO_CARGO=1.
version-bump:
	$(PYTHON) tools/version.py --root . bump "$(VERSION_BUMP)" $(VERSION_BUMP_FLAGS)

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
	@echo '  make major|minor|patch|dev  Sign a version commit and tag it locally'
	@printf '%s\n' '  make release-plan       Check version commit and tag availability' '  make release            Verify and atomically publish master and its version tag'
	@printf '%s\n' \
	  '  make version-show       Print the release version' \
	  '  make version-check      Check VERSION, Cargo metadata and CHANGELOG agree' \
	  '  make version-bump       Atomically bump VERSION/CHANGELOG/Cargo versions' \
	  '                       (VERSION_BUMP=major|minor|patch|dev; VERSION_NO_CARGO=1 skips Cargo)'
