# Release version management; the root Makefile includes this fragment.
PYTHON ?= python3
VERSION_BUMP ?= patch
VERSION_NO_CARGO ?=
VERSION_BUMP_FLAGS = $(if $(strip $(VERSION_NO_CARGO)),--no-cargo,)

.PHONY: version-show version-check version-bump version-help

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
release-plan:
	$(PYTHON) tools/release.py

release:
	$(PYTHON) tools/release.py --publish

version-help:
	@echo '  make major|minor|patch|dev  Sign a version commit and tag it locally'
	@printf '%s\n' '  make release-plan       Check version commit and tag availability' '  make release            Verify and atomically publish master and its version tag'
	@printf '%s\n' \
	  '  make version-show       Print the release version' \
	  '  make version-check      Check VERSION, Cargo metadata and CHANGELOG agree' \
	  '  make version-bump       Atomically bump VERSION/CHANGELOG/Cargo versions' \
	  '                       (VERSION_BUMP=major|minor|patch|dev; VERSION_NO_CARGO=1 skips Cargo)'
