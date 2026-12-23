# Rust state-machine contract tests

`tests/contracts` is a standalone, test-only Cargo package (`loimi-contract-tests`, workspace root of its own) that runs bounded state-machine models of Loimi's LAN, ownership and network-operation contracts. It has no production code and no dependency on `loimi-core`; its executor and its independently written oracle are compared against each other. The crate is run by `make test-contract-matrix` (which also runs the two `--ignored` `loimi-core` unit tests `isolated_pd_routes` / `isolated_same_address`); `make test-contracts` depends on that and adds the network-service tests. See [`mk/verify/integration.mk`](../../mk/verify/integration.mk).

```sh
cargo test --locked --release --manifest-path tests/contracts/Cargo.toml
```

On 2026-12-24 that command reports **22 passed, 0 failed** (release, ~5.7 s). The 22 tests are listed below by module. A passing run means only what each test asserts: the model's own transitions agree with its oracle over the enumerated states/events, its declared invariants hold on that domain, and its named mutants are detected. It is not a proof of the production code, and it is not a kernel, crash-consistency or filesystem acceptance test.

## What the 22 tests are

| Module | Tests | Model scope |
| --- | --- | --- |
| `src/lifecycle.rs` | `full_matrix`, `retry_preserves_baseline` | Bounded LAN start/stop/status lifecycle. 23,170 reachable states, 349 event payloads, 8,086,330 state-event pairs, 44 declared rule names (43 invariant names plus the `differential_disabled` sentinel), 37 named mutants. |
| `src/lan.rs` | `lan_lease_reference` | Lease-book persistence and dispatch (offer/request/release/decline, expiry, corrupt file). 19,294 reachable states, 104 events, 2,006,576 pairs, 16 rule names plus sentinel, 15 mutants. |
| `src/ownership.rs` | `bounded_matrix_and_mutants`, `crash_preserves_unapplied_reservation`, `namespace_precedes_superseded_debt` | Bounded model of the durable, namespace-scoped forwarding record: ownership, first-observation-wins, release, crash survival, namespace/incarnation/superseded forms. 122 states, 29 events, 3,538 pairs, 13 invariants plus sentinel, 7 mutants. |
| `src/wire.rs` | `matrix_and_mutants`, `address_reason_precedes_client_and_expiry_allows_offer`, `offer_mutation_breaks_three_rules` | Bounded DHCP dispatch model (quarantine, counters, named drops). 779 states, 10,906 pairs, 12 rules plus sentinel, 5 mutants. |
| `src/request.rs` | `full_request_matrix`, `expiry_only_affects_live_lookups` | Bounded DHCP request-state model (RFC 2131 / RFC 6842 shape rules). 5,283 states, 193 events, 1,019,619 pairs, 20 mutants, and the 36-row classification. |
| `src/config.rs` | `full_matrix_and_mutants`, `contract_detects_drift_without_differential`, `status_cannot_revive_a_refused_plan` | LAN configuration gate: path identity, namespace ownership, inode/cookie reuse. 29 states, 13 events, 377 pairs, 12 printed invariants, 4 mutants. |
| `src/net_full.rs` | `exhaustive_matrix_and_mutants`, `fresh_observation_cannot_revoke_consent`, `partial_reconcile_is_recorded_once`, `unconfirmed_irreversible_and_unobservable_reconcile_are_named_failures` | Network-operation contract model (plan/CAS/idempotency/readback/rollback/reconcile). 27,225 states, 788 events, 21,453,300 pairs, 24 lock schedules, 38 invariants, 26 mutants, and the frozen `dec2b8f` audit fixture. |
| `src/network.rs` | `network_matrix` | Reconcile decision projection: 64 guard combinations × 540 events = 34,560 pairs, 5 mutants. Includes unreachable combinations on purpose. |
| `src/signature.rs` | `stop_only_on_required_nonpass`, `differential_for_all_required_masks`, `both_mutants_are_observable` | Exhaustive verification-orchestrator signature model (6^4 outcome vectors, 1,296 transitions) and its two-mutant differential. |

The counts in the table are the assertions held by the tests themselves (e.g. `lifecycle::tests::full_matrix`, `ownership::tests::bounded_matrix_and_mutants`, `net_full::tests::exhaustive_matrix_and_mutants`, `config::tests::full_matrix_and_mutants`). Coverage, mismatch, mutant and invariant counts are frozen constants in those tests, not measurements taken by this README.

`src/net_full.rs` and `src/network.rs` were rebaselined by commit `1a6b70d` for the per-interface confirmation change (P1-8(d)); the pre-change `dec2b8f` audit is retained in `fixtures/network-audit-dec2b8f.json` under `previous_dec2b8f_audit` and `rebaseline`. The other seven modules were not changed by that commit.

## Stale models: what still encodes pre-relaxation semantics

This suite passed before the over-defensive-policy relaxations and has **not** been rebaselined for the LAN failure-domain changes. Its models therefore describe the old contract, not the current implementation. The passing 22 tests prove those models are self-consistent; they do **not** prove the relaxed semantics. The current semantics are defined by the production code and exercised by [`crates/loimi-core/tests/lan.rs`](../../crates/loimi-core/tests/lan.rs), and recorded in [`docs/research/coexistence-tolerance.md`](../../docs/research/coexistence-tolerance.md). A separate, similarly stale Python model is documented in [`tests/lan_contract/README.md`](../../tests/lan_contract/README.md).

| Model | Stale rule (encodes old semantics) | Current code and tests say |
| --- | --- | --- |
| `src/lifecycle.rs` | `nat_is_owned_before_any_bind` (rule list, and the `nat-after-bind` mutant): NAT is applied before sockets are bound. | Start reserves sockets **before** any NAT/sysctl write; a DHCP bind failure owns nothing and returns `已停用` + `bind_failed:`. See `LanService::start`, `a_bind_failure_is_retryable_without_recovery_state` and `a_start_that_meets_a_failed_bind_reports_stopped_and_can_retry` in `tests/lan.rs`. |
| `src/lifecycle.rs` | `bind_failure_releases_the_owned_table`, `bind_failure_cleanup_failure_is_named`, `nat_readback_failure_is_rolled_back`: a bind failure after NAT is `需恢复` (with `bind_failed_after_nat_rollback` / `bind_failed_and_nat_cleanup_failed`). | A confirmed cleanup is a retryable `已停用` and releases the guard; **only** an unconfirmed cleanup (unbind/NAT release failed or an owned baseline remains) becomes `需恢复`. |
| `src/lifecycle.rs` | `corrupt_book_stops_the_start_before_nat` and `LOADS::corrupt => recovery("lease_corrupt")`: a corrupt lease file makes start end in `需恢复`. | A corrupt **file** (unparseable / unknown version) is a named `lease_corrupt` fact before any kernel state exists: `已停用`, cause named, guard released, no recovery debt (`a_corrupt_lease_file_blocks_start_and_names_the_cause`). Per-record defects (bad field, duplicate client/address) are isolated and the valid records restore. |
| `src/lifecycle.rs` | The unprovable-record dimensions are absent: the model's record owners are only `ours`/`absent`/`foreign`, so `forwarding_foreign_namespace`, `forwarding_state_no_namespace` (superseded), `forwarding_legacy_baseline` and unreadable records cannot be represented; `FF` (`forwarding_foreign`) always refuses start and a stopped slice over it is `需恢复`. | Only a **live** foreign owner (`forwarding_foreign`) refuses with zero writes. An unprovable baseline is never adopted, restored, deleted or written; start proceeds and the observation reports `restore_pending` + record path + kind word. `an_unprovable_record_lets_the_service_start_and_leaves_the_sysctl_alone`, `an_unprovable_record_with_forwarding_off_starts_without_writing_one`, `a_live_foreign_owner_still_refuses_the_start_with_zero_writes`. |
| `src/lifecycle.rs` | `unreadable_observation_is_recovery` and the status/restart branches: any unreadable observation backs `需恢复`. | A failed **sysctl** read is still `需恢复` (`forwarding_unreadable`), and that part is current. An unprovable **record** is now reported as `restore_pending` and does not by itself turn a clean stop into `需恢复`; the model does not separate the two. |
| `src/lifecycle.rs` | `stopped_baseline_debt_is_recovery` / the `baseline` field treat the durable baseline as this slice's own debt only; unprovable pending records are not represented. | Only a baseline this slice **owns** is a residue it must restore. An unprovable record is reported by the NAT observation and is not a reason to call a clean stop `需恢复` (`service.rs` `status`/`stop_stopped`; `an_unprovable_record_lets_the_service_start_and_leaves_the_sysctl_alone`). |
| `src/lifecycle.rs` | `foreign_lease_adopted` / `same-cidr` foreign identities: a same-CIDR sibling slice is treated as a foreign table, and a stopped slice over it is `需恢复`. | A live foreign owner in this namespace still refuses; an unprovable foreign-namespace record is reported, not refused. The model collapses all non-owner records into refusal. |
| `src/lan.rs` | `Open("corrupt")` and `lease-corrupt-file-reset`: the whole book is a single corrupt/valid unit. | File-level corruption (unparseable/unknown version) is `lease_corrupt`; a **single record** with an invalid field, duplicate client or duplicate address is isolated (`dropped_invalid` / `dropped_duplicate`) while every valid record is restored. `invalid_or_duplicate_lease_records_are_isolated_and_valid_ones_restored`, `a_duplicate_against_an_expired_record_does_not_taint_the_live_one`. |
| `src/lan.rs` | The opening oracle (`Open("ok")`) accepts any saved record; its state/event space has no per-record defect or collision dimension. | The same as above: per-record isolation is a current contract the lease reference model does not enumerate. |
| `src/ownership.rs` | Every namespace form (`other`, `boot`, `incarnation`) and every non-owner record form (`foreign`, `unreadable`, `legacy`, `superseded`) is a refusal in one protocol. | The record protocol's **mutation** half is still "never adopt, never delete, never restore" for each of these. The **lifecycle** half changed: only a live foreign owner refuses start; the others are reported as `restore_pending` with the path and kind word. The model covers the record protocol only; its `debt` verdict for superseded records is on the right side of the change, but the model does not distinguish a start refusal from a mutation refusal. |
| `src/ownership.rs` | `a_refusal_names_which_form_it_found` treats `forwarding_foreign_namespace`, `forwarding_state_no_namespace`, `forwarding_legacy_baseline` and unreadable as stop-the-caller refusals. | The names still exist and are still classified (`RECORD_REFUSALS`, 409) when they reach an error/status surface; they no longer refuse a plain start. |
| `src/config.rs` | B6/B7/B8 configuration gate: relative lease path refused, per-incarnation record paths, 4 mutants. | Matches current code (relative lease path refused; record paths are per namespace incarnation). No stale rule identified here. |
| `src/wire.rs`, `src/request.rs` | DHCP frame/request protocol models: quarantine, counters, RFC 2131/6842 behaviour. | Current for the modelled protocol surface; these are protocol-correctness models, not failure-domain models, and the DHCP code did not change in the relaxations. They do not model later additions such as `giaddr` / `relay_unsupported` (current `dhcp.rs` names that refusal; the models' event vocabulary omits it). |
| `src/signature.rs` | Verification-orchestrator outcome/signature model. Not a LAN model. | Current; reads `config/verification.json`. |
| `src/net_full.rs`, `src/network.rs` | Rebaselined for per-interface confirmation (P1-8(d)). | Current for that seam. The projection is bounded and is not the full network service. |

## What the passing 22 do and do not prove

- **Do:** for each model, every enumerated reachable state/event pair is compared with an independently written oracle; the declared invariants hold; every declared mutant is killed with a retained counterexample (or, in `signature`, the two mutants are detected); the frozen coverage counts in the tests still match.
- **Do not:** verify the production Rust implementation (no production code is imported), cover kernel behaviour, real sockets, filesystems, concurrency beyond the modelled lock schedules, crash consistency, or power loss. For the stale models listed above, they also do not verify the post-relaxation LAN failure-domain contract.
- **Not evidence for:** the claim that over-defensive policies were relaxed. That claim's evidence is [`crates/loimi-core/tests/lan.rs`](../../crates/loimi-core/tests/lan.rs) and the production code; see also [`docs/research/coexistence-tolerance.md`](../../docs/research/coexistence-tolerance.md).

## Where current semantics live

- Production code: [`crates/loimi-core/src/lan/service.rs`](../../crates/loimi-core/src/lan/service.rs) (start/stop/status order and failure domain), [`crates/loimi-core/src/lan/forwarding.rs`](../../crates/loimi-core/src/lan/forwarding.rs) and [`crates/loimi-core/src/lan/source_validation.rs`](../../crates/loimi-core/src/lan/source_validation.rs) (record protocol and `restore_pending`), [`crates/loimi-core/src/lan/leases.rs`](../../crates/loimi-core/src/lan/leases.rs) (per-record isolation).
- Behavioural contract tests: [`crates/loimi-core/tests/lan.rs`](../../crates/loimi-core/tests/lan.rs).
- Written current semantics and the relaxation register: [`docs/research/coexistence-tolerance.md`](../../docs/research/coexistence-tolerance.md).
- Historical v0.3.0 design contract (superseded in the listed points): [`docs/product/v0.3.0-lan-design.md`](../../docs/product/v0.3.0-lan-design.md).

## Reproducing and updating

```sh
cargo test --locked --release --manifest-path tests/contracts/Cargo.toml
cargo test --locked -p loimi-core --test network_config --test network_contract   # network service side, see tests/network_contract/README.md
```

When a model is rebaselined, update its frozen coverage/mutant assertions with the new run and update this file's stale-model table in the same change. Do not describe a model as current while it still encodes a superseded rule.
