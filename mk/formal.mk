# Exhaustive verification orchestration model
.PHONY: verify-formal
verify-formal:
	$(PYTHON) tools/network_operation_formal.py
	$(PYTHON) -m unittest discover -s tests -p 'network_operation_formal_check.py' -v
	# verify.py validates the final JSON result; emit the signature oracle last.
	$(PYTHON) tools/formal_check.py --config "$(VERIFY_CONFIG)"
