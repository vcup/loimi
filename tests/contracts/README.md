# Rust state-machine contract tests

`tests/contracts` is a standalone, test-only Cargo package (`loimi-contract-tests`, workspace root of its own) that runs bounded state-machine models of Loimi's LAN, ownership and network-operation contracts. It has no production code and no dependency on `loimi-core`; its executor and its independently written oracle are compared against each other. The crate is run by `make test-contract-matrix` (which also runs the two `--ignored` `loimi-core` unit tests `isolated_pd_routes` / `isolated_same_address`); `make test-contracts` depends on that and adds the network-service tests. See [`mk/verify/integration.mk`](../../mk/verify/integration.mk).

```sh
cargo test --locked --release --manifest-path tests/contracts/Cargo.toml
```

On 2026-12-24 that command reports **24 passed, 0 failed** (release, ~12 s). The 24 tests are listed below by module. A passing run means only what each test asserts: the model's own transitions agree with its oracle over the enumerated states/events, its declared invariants hold on that domain, and its named mutants are detected. It is not a proof of the production code, and it is not a kernel, crash-consistency or filesystem acceptance test.

## What the 24 tests are

| Module | Tests | Model scope |
| --- | --- | --- |
| `src/lifecycle.rs` | `full_matrix`, `retry_needs_no_new_guard_and_stop_restores_the_first_baseline` | Bounded LAN start/stop/status lifecycle across the current failure domains. 17,584 reachable states, 121 event payloads, 2,127,664 state-event pairs, 34 declared rule names (33 invariant names plus the `differential_disabled` sentinel), 38 named mutants. |
| `src/lan.rs` | `lan_lease_reference` | Lease-book persistence and dispatch (offer/request/release/decline, expiry, corrupt file, per-record isolation, collision detection). 155,945 reachable states, 136 events, 21,208,520 pairs, 24 rule names (23 invariants plus sentinel), 20 mutants. |
| `src/ownership.rs` | `bounded_matrix_and_mutants`, `crash_preserves_unapplied_reservation`, `namespace_precedes_superseded_debt`, `unprovable_record_is_left_as_found`, `live_foreign_owner_refuses_without_writing` | Bounded model of the durable, namespace-scoped forwarding record: ownership, first-observation-wins, release, crash survival, namespace/incarnation/superseded forms, and the unprovable-record protocol (pending observation instead of refusal, never adopted/restored/written/deleted). 177 states, 33 events, 5,841 pairs, 19 invariants plus sentinel, 10 mutants. |
| `src/wire.rs` | `matrix_and_mutants`, `address_reason_precedes_client_and_expiry_allows_offer`, `offer_mutation_breaks_three_rules` | Bounded DHCP dispatch model (quarantine, counters, named drops). 779 states, 10,906 pairs, 12 rules plus sentinel, 5 mutants. |
| `src/request.rs` | `full_request_matrix`, `expiry_only_affects_live_lookups` | Bounded DHCP request-state model (RFC 2131 / RFC 6842 shape rules). 5,283 states, 193 events, 1,019,619 pairs, 20 mutants, and the 36-row classification. |
| `src/config.rs` | `full_matrix_and_mutants`, `contract_detects_drift_without_differential`, `status_cannot_revive_a_refused_plan` | LAN configuration gate: path identity, namespace ownership, inode/cookie reuse. 29 states, 13 events, 377 pairs, 12 printed invariants, 4 mutants. |
| `src/net_full.rs` | `exhaustive_matrix_and_mutants`, `fresh_observation_cannot_revoke_consent`, `partial_reconcile_is_recorded_once`, `unconfirmed_irreversible_and_unobservable_reconcile_are_named_failures` | Network-operation contract model (plan/CAS/idempotency/readback/rollback/reconcile). 27,225 states, 788 events, 21,453,300 pairs, 24 lock schedules, 38 invariants, 26 mutants, and the frozen `dec2b8f` audit fixture. |
| `src/network.rs` | `network_matrix` | Reconcile decision projection: 64 guard combinations × 540 events = 34,560 pairs, 5 mutants. Includes unreachable combinations on purpose. |
| `src/signature.rs` | `stop_only_on_required_nonpass`, `differential_for_all_required_masks`, `both_mutants_are_observable` | Exhaustive verification-orchestrator signature model (6^4 outcome vectors, 1,296 transitions) and its two-mutant differential. |

The counts in the table are the assertions held by the tests themselves (e.g. `lifecycle::tests::full_matrix`, `lan::tests::lan_lease_reference`, `ownership::tests::bounded_matrix_and_mutants`, `net_full::tests::exhaustive_matrix_and_mutants`, `config::tests::full_matrix_and_mutants`). Coverage, mismatch, mutant and invariant counts are frozen constants in those tests, not measurements taken by this README.

`src/net_full.rs` and `src/network.rs` were rebaselined by commit `1a6b70d` for the per-interface confirmation change (P1-8(d)); the pre-change `dec2b8f` audit is retained in `fixtures/network-audit-dec2b8f.json` under `previous_dec2b8f_audit` and `rebaseline`. `src/lifecycle.rs`, `src/lan.rs` and `src/ownership.rs` were then rebaselined for the LAN relaxations described below.

## What the rebaselined LAN models now cover

`src/lifecycle.rs`, `src/lan.rs` and `src/ownership.rs` model the relaxed LAN failure-domain semantics: the ordering and failure domains of `start`/`stop`/`status`, the unprovable-record protocol, and per-record lease isolation. They replace models that encoded the earlier over-defensive rules (NAT before bind, bind failure as recovery, corrupt book as recovery, unprovable records as refusals, whole-book lease rejection). The behavioural contract is exercised by [`crates/loimi-core/tests/lan.rs`](../../crates/loimi-core/tests/lan.rs) and written down in [`docs/research/coexistence-tolerance.md`](../../docs/research/coexistence-tolerance.md).

| Model | What it now encodes |
| --- | --- |
| `src/lifecycle.rs` | **Ordering.** Sockets are bound before any NAT/sysctl write (`nat_is_applied_only_after_the_sockets_are_bound`); a bind failure owns nothing, leaves the guard free and returns a retryable `已停用` (`a_bind_failure_owns_no_kernel_state`); a corrupt lease file stops the start before any bind (`a_corrupt_lease_file_stops_the_start_before_any_bind`). An unreadable sysctl fails the NAT attempt before the record is consulted, so it is checked ahead of the record form. |
| `src/lifecycle.rs` | **Cleanup domain.** Only an unconfirmed post-bind cleanup is `需恢复` and keeps the guard and owned baseline (`an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard`); a confirmed cleanup returns to `已停用` with the guard released (`a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard`). A failed start never reports running. |
| `src/lifecycle.rs` | **Unprovable records.** Another namespace incarnation, an earlier build's default, the pre-global file and an unreadable file are never adopted, restored or written; a start proceeds and runs over them without owning anything (`an_unprovable_record_is_never_adopted_restored_or_written`, `an_unprovable_record_does_not_block_the_start`, `a_successful_start_reaches_running`); a stopped slice over one is not `需恢复` by that fact alone. |
| `src/lifecycle.rs` | **Live foreign owner and residue.** Only a live foreign owner (`forwarding_foreign`) refuses the start, with zero writes (`a_live_foreign_owner_refuses_the_start_with_zero_writes`); a stopped slice over one, over owned state, over an owed baseline or over an unreadable sysctl is `需恢复` (`a_stopped_slice_over_a_live_foreign_owner_is_recovery`, `a_stopped_slice_owing_a_baseline_is_recovery`, `an_unreadable_sysctl_is_never_reported_stopped`). |
| `src/lifecycle.rs` | **Stop and guard.** `stop` unbinds before releasing NAT; confirmed cleanup releases everything and the guard (`a_confirmed_stop_releases_everything_and_the_guard`), a failed cleanup keeps the guard (`a_stop_with_failed_cleanup_is_recovery_with_the_guard_kept`); a stop never writes a record it does not own, restores the recorded baseline with its release, and never deletes an unprovable or foreign record. A duplicate stop on a clean stopped slice has no effects; in-flight calls and a second owner are refused before any effect, and a recovery retry reuses the parked guard. |
| `src/lifecycle.rs` | **Status and restart.** `status` is read-only (`status_is_read_only`), a running slice with drifted forwarding is recovery (`forwarding_drift_on_a_running_slice_is_recovery`), running requires guarded bound sockets, the book and ownership, and a restart preserves the durable record and baseline while clearing process state. |
| `src/lan.rs` | **File-level failure.** An unparseable or unknown-version lease file is `lease_corrupt` and restores nothing; the persistent file is left untouched. |
| `src/lan.rs` | **Per-record isolation.** An invalid `state`, malformed address or empty/oversized client is dropped per record; expiry is applied per record; collisions are detected only over records that survived field validity, expiry and the pool; every duplicate participant is isolated; every valid record is kept. A duplicate against an expired record does not taint the live one. |
| `src/lan.rs` | **Dispatch.** Offer, request, release, decline and status follow the current lease protocol, including quarantine and persistence-failure visibility; the oracle and the executor are separate implementations and are compared on every pair. |
| `src/ownership.rs` | **Namespace first.** The record's identity is the network namespace incarnation; the namespace is compared before the form or owner, and a reused inode is not this namespace (`the_namespace_is_checked_before_the_owner`, `a_reused_inode_is_not_this_namespace`, `a_cross_namespace_record_is_never_mutated`). |
| `src/ownership.rs` | **Unprovable forms.** Another incarnation, an earlier build's default, the pre-global file and an unreadable record are evidence, not ownership: never adopted, restored, rewritten or deleted (`an_unprovable_record_is_never_adopted_restored_or_written`, `release_leaves_an_unprovable_record_as_found`); a read reports them with their kind word and `restore_pending` rather than failing the caller (`an_unprovable_record_is_reported_pending_not_refused`), and a start proceeds (`an_unprovable_record_does_not_block_a_start`). A superseded record is a debt, not an absence. |
| `src/ownership.rs` | **Live foreign owner.** A live foreign owner refuses a mutation before any write (`a_live_foreign_owner_refuses_before_any_write`), a read reports it as foreign, and a release leaves it as found (`a_foreign_record_is_never_deleted_or_adopted`). |
| `src/ownership.rs` | **Own record.** The record is reserved before it is written, the first observation wins, release restores the recorded value and ends the record, the record survives a crash, and a status read never mutates. |

## What is current and what remains out of scope

| Model | Status |
| --- | --- |
| `src/config.rs` | Current: relative lease path refused; record paths are per namespace incarnation. |
| `src/wire.rs`, `src/request.rs` | Current for the modelled DHCP protocol surface (quarantine, counters, RFC 2131/6842 shape rules). These are protocol-correctness models, not failure-domain models. They do not model later additions such as `giaddr` / `relay_unsupported`, which current `dhcp.rs` names. |
| `src/signature.rs` | Current: verification-orchestrator outcome/signature model, reads `config/verification.json`. Not a LAN model. |
| `src/net_full.rs`, `src/network.rs` | Current for per-interface confirmation (P1-8(d)). The projection is bounded and is not the full network service. |
| `src/lifecycle.rs` | Does not model DNS as a separate failure domain (`dns_bind_error`; DHCP and forwarding continue when only DNS cannot bind). It models a single bind step and does not carry the source-validation record half or per-interface observations. |
| `src/lan.rs` | Does not model a malformed *file* beyond `lease_corrupt`, nor DHCP wire behaviour. |
| `src/ownership.rs` | Covers the record protocol only, not the lifecycle's `restore_pending` projection. It does not model the source-validation record half, which follows the same unprovable-record rule. |

The Python model in [`tests/lan_contract/README.md`](../../tests/lan_contract/README.md) is still the pre-relaxation model; it is tracked separately and is not evidence for the current LAN failure-domain semantics.

## What the passing 24 do and do not prove

- **Do:** for each model, every enumerated reachable state/event pair is compared with an independently written oracle; the declared invariants hold; every declared mutant is killed with a retained counterexample (or, in `signature`, the two mutants are detected); the frozen coverage counts in the tests still match.
- **Do not:** verify the production Rust implementation (no production code is imported), cover kernel behaviour, real sockets, filesystems, concurrency beyond the modelled lock schedules, crash consistency, or power loss.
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

When a model is rebaselined, update its frozen coverage/mutant assertions with the new run and update this file's model tables in the same change. Do not describe a model as current while it still encodes a superseded rule.
