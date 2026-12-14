.PHONY: verify-integration test-contracts test-guest-integration
verify-integration: test-guest-integration test-contracts

# The direct-boot image contains Python but not a Rust toolchain.
test-guest-integration:
	$(PYTHON) tools/parallel_tests.py -s tests/lan_contract -p 'test_*.py' -v

.PHONY: test-contract-matrix
test-contract-matrix:
	$(CARGO) test --locked --release --manifest-path tests/contracts/Cargo.toml
	$(CARGO) test --locked -p loimi-core --lib -- --ignored isolated_pd_routes isolated_same_address

test-contracts: test-contract-matrix
	$(CARGO) test --locked -p loimi-core --test network_config --test network_contract
	$(CARGO) test --locked -p loimi --test product network_
