# Public-seam regression tests and static organization checks
.PHONY: verify-static verify-tests verify-policy verify-docs
verify-static: verify-tests verify-policy verify-docs version-check
verify-tests:
	$(PYTHON) tools/parallel_tests.py -s tests -p 'test_*.py' -v
verify-policy:
	$(PYTHON) tools/check_policy.py --config "$(VERIFY_CONFIG)"
verify-docs:
	$(PYTHON) tools/check_docs.py --root .
