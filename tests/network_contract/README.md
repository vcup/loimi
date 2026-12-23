# Network operation regression tests

Run the bounded contract unit tests, and the service and public-interface integrations:

```sh
cargo test -j2 --locked --release --manifest-path tests/contracts/Cargo.toml net_full::tests
cargo test -j2 --locked -p loimi-core --test network_config --test network_contract
cargo test -j2 --locked -p loimi --test product network_
```

| Previous failure criterion | Replacement |
| --- | --- |
| Any oracle mismatch, invariant violation, counterexample, unwalked matrix, missing phase, or competing same-revision commit | `net_full::tests::exhaustive_matrix_and_mutants` recomputes the independent oracle and implementation across 27,225 reachable states, all 788 event payloads, and all 24 two-operator schedules. The test asserts 21,453,300 comparisons and zero mismatches, across all 10 phases. |
| A declared mutant escapes detection or its trigger subset is silently reduced | The same test checks all 26 named mutants, with the exact comparison and mismatch counts from the frozen audit rebaselined after P1-8(d) (the original dec2b8f snapshot is retained under `previous_dec2b8f_audit`; the three changed entries record before/after counts and the other 23 stay identical) and a retained counterexample trace for each. |
| Plan/CAS/idempotency conflicts alter desired state or write twice; a failed durable save is treated as success; optimistic ACKs, readback drift, compensation or rollback claim a false outcome | The matrix covers all injected outcomes. `network_config` exercises production CAS, ACK/readback, compensation and reconciliation; `network_contract` forces a real filesystem rename failure before any writer call and checks that a lost caller response is replayable after reopening the ledger without a second write. |
| IPv4 operations accept disallowed fields, `ipv4_add` removes an address, or observed but unmanaged addresses appear applied | The matrix plus `network_config` assert the allowed action/field pairs, preserved addresses and distinct observed/applied views. |
| Stale consent, failed observation treated as safe, prescan authorizes a later interface write, partial or unknown operation disappears | Unit matrix and focused consent/partial-reconcile tests; `network_config` exercises each race through the production service. Product tests check HTTP/CLI validation, concurrent CAS/idempotency and reporting. |
| Disabled differential checking, stale or wrong-run artifact, or incomplete output mirrored by the Python entry point | The test runner checks the fresh matrix unconditionally, with no disable switch, report cache or intermediate output file. Assertions fail through the normal Cargo exit code. Optional baseline variables compare live results after execution; they do not supply results. |

Migration cross-check: running the Rust test with `NET_FORMAL_BASELINE` and
`NET_FORMAL_AUDIT` against the legacy Python outputs matched coverage,
invariants, counterexamples, every mutant count, and each first witness.
The suite does not depend on those outputs. The frozen audit was rebaselined after P1-8(d): per-interface confirmation replaced the whole-batch rejection, changing mismatch counts (not pair counts or verdicts) for three of the 26 mutants while the original dec2b8f entries are kept under `previous_dec2b8f_audit`. The service tests use an injected
writer without touching host network interfaces. Neither suite constitutes
kernel, crash-consistency or power-loss acceptance.
