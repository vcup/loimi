#!/usr/bin/env python3
"""Exhaustively check the v0.3.0 LAN contract (lease book + lifecycle) against oracles.

This is a finite contract model, not a proof of the Rust adapter, of the kernel or of
fsync. The LAN slice has three independent state machines, so the model has three
independently checked halves sharing one driver:

* **lease_book** — `leases.rs`: offer/request/renew/release/decline/expire, the
  purge-at-next-mutation sweep, persistence failure ("commit before visible"),
  corrupt-file refusal and the restore drops.
* **lifecycle** — `service.rs`/`nat.rs`/`runtime.rs`: `start` ordering (open book ->
  `nat.apply` -> bind), `stop` ordering (unbind -> `nat.remove`), NAT ownership by
  readback, bind-failure rollback, the named `bind_failed_and_nat_cleanup_failed`
  case, idempotent repeated `stop`, and a read-only `status` that reports drift
  without mutating anything. This half also models the two things that are only true
  *because of the phase guard and the sysctl seam*: `Starting`/`Stopping` are held
  across a whole call, so a second `start`/`stop` arriving inside that window is
  refused with zero effects (`start_begin`/`start_finish`, `stop_begin`/`stop_finish`
  expose the interior); and `ip_forward` is a namespace-global sysctl, so an enabled
  value is never by itself evidence of ownership -- `forwarding_claim` tracks who
  wrote it, an external write is recorded but never claimed, and a `remove` that owns
  no table must not write the sysctl at all.
* **forwarding baseline** -- the durable half of the sysctl contract (B3/M7): the
  value observed before the gateway's *first* write is persisted in
  `<lease_path>.forwarding`, survives attempts and process death, is what a release
  restores, and is deleted by the release that ends ownership. The model therefore
  keeps two forwarding memories apart: `forwarding_before` (what *this attempt*
  observed) and `baseline` (what the lineage recorded). A `restart` event re-creates
  the per-process state of a fresh service while keeping the durable file, which is
  what makes an inherited `nat=owned`/`forwarding=1` slice -- a table a dead gateway
  left behind -- a reachable state instead of an assumption. A stopped slice that
  still owns its table must report 需恢复 and its `stop` must actually release it;
  reporting 已停用 there is the lie `stopped_owned_table_is_recovery` forbids.
  The record is a second, independent residue. The table can be **gone** while the
  `ip_forward` this lineage enabled is still on, and only `<lease_path>.forwarding`
  says which value belongs back -- so a stopped slice that still owes a recorded
  baseline is 需恢复 too (`stopped_baseline_debt_is_recovery`), its `stop` must run
  the release instead of answering "already stopped", and the release must restore
  the recorded value rather than clear the file. `forwarding_restore_pending` is the
  Rust name for that debt and the reason the status word is recovery.
* **cross-slice table ownership** -- the CIDR half of the same layer. One
  `ip loimi` table is host-global, so "the table carries our chain layout" is not
  ownership: the owner identity is the `loimi-lan:<lan_cidr>` comment the table
  carries, and a second gateway with a different `lease_path` therefore has a
  different CIDR. The model carries **two** foreign identities, `foreign` (no
  identity of ours) and `foreign:other` (another slice's CIDR on a structurally
  ours-shaped table), and requires them to be one refusal: `start` adopts nothing,
  deletes nothing, writes no sysctl and records no baseline, and `stop` deletes
  nothing even when the delete "succeeds" by shape -- `NatController::remove`
  refuses it, so a confirmed delete of a table we do not own is a contradiction
  (`cross_slice_stop_never_deletes_foreign_table`). A stopped slice that observes a
  foreign table is 需恢复, not 已停用, for the same reason `NatStatus` is: it cannot
  prove the absence of a rule it did not write (`stopped_foreign_table_is_recovery`).
  Where a pending record and a foreign table are both present the reason names the
  **table**, matching `service.rs::status`, which quotes the observation that is
  itself 需恢复 before it falls through to the record; the record still keeps the
  slice out of 已停用 on its own, so the precedence decides the reason and never
  the word.
* **dhcp_wire** — `dhcp.rs`: how book outcomes become `DhcpOutcome`s, replies and
  `DhcpCounters`, including the quarantine branches. The declared detail/reply/
  event/counter vocabularies are checked for closure *and* reachability, so no
  invariant over them can be vacuously true. A peer's record is carried separately,
  which is what makes `address_quarantined` (the address, not the client, is the
  problem) a reachable witness rather than dead vocabulary.

As in `network_operation_formal.py`, each half pairs a declarative transition table
(`*_oracle`) with an independent imperative executor (`*_step`), and every reachable
state is crossed with every finite event payload. A disagreement between oracle and
executor is therefore a counterexample with a replayable trace, not a claim.

Deliberate scope boundaries, restated in the report:

* Lease *timing* is a finite clock with four instants (0, 1, 2, 3) and
  `offer_seconds=2`, `lease_seconds=3`, `quarantine_seconds=1`; only the
  comparisons `expires_at > now` that `leases.rs` performs are modelled, not wall
  time or clock skew. `offer_seconds < lease_seconds` matches the real plan
  constraint, and the "an extension never shortens the window" rule is still
  non-vacuous because `offer` reserves `max(expires_at, now + offer_seconds)`.
* DNS forwarding and DHCP option encoding are out of scope: they are pure functions
  covered by their own contract tests. What *is* modelled is the outcome/counter
  mapping in `dhcp.rs`, because that is where a reply can contradict the book.
* The model opens just after a previous run left a file holding one live, one expired
  and one now-out-of-pool record, so the restore contract is reachable without
  modelling process death; `lease_open` is "a (re)start re-reads the file".
* The Rust `LeaseBook`, `NatController` and `LanService` are not proven; only the
  contract stated by their tests and docs is.

Quarantine is modelled as a **client** property on both paths: `offer` refuses a
quarantined client before candidate selection, so no offered address can be the one
the following `request` refuses with `client_quarantined`. `address_quarantined` is
the *peer* case and is modelled by tracking the peer's record state, so the
"the address, not the client, is the problem" rule has a reachable witness instead
of being vacuously true.

The reachable state set is computed once from the unmutated oracle and cached; each
mutant reuses it and visits only its own trigger seam (`*_event_exercises_mutant`).

Two cost rules keep the *check* intact while removing work that proved nothing:

* **The unmutated matrix is exhaustive and must stay exhaustive.** All 11,127,346
  reachable-state/event pairs are visited, so `coverage.state_event_pairs` is a
  measurement, not a declaration. The Table 4 classification adds a second kind of
  exhaustiveness: its 36 rows are the declared fact product, so every row of the
  RFC's own table is checked rather than sampled.
* **A mutant check is existential, so it stops at its first counterexample.** The
  question a mutant answers is "does some reachable pair diverge?", not "does every
  pair diverge?"; the first divergence is the whole verdict and the replayable
  witness. `mutant_matrix` therefore retires each mutant as soon as it is killed,
  which is why the registry costs a few thousand mutant/pair evaluations instead of
  71,693,569. The declared cross product is still reported (`declared_pairs`) and
  still pinned by the suite, and `early_stop=False` keeps the pre-optimisation full
  traversal as an audit mode; `tests/lan_operation_formal_check.py` runs the two
  modes against each other on a cost-capped shard of the registry and requires the
  same verdict and the same witness.
* **A disabled differential is refused with a bounded, measured sample.** With
  `differential=False` the walk visits the first 64 (state, event) pairs in declared
  order, raises the flag from inside the loop, and reports `matrix.walked=False`
  with the bound in `matrix.reason` and `matrix.sampled_pairs` -- instead of
  re-walking 11.12M pairs only to flip one flag (the pre-fix library default, 54.4s
  in the suite) or visiting none at all (the pre-fix CLI short cut, no witness).
  `run_matrix=True` keeps the full-matrix in-loop witness for the suite.
"""

import argparse
import hashlib
import itertools
import json
import sys
from pathlib import Path
from dataclasses import dataclass
from dataclasses import fields as _dataclass_fields

SCHEMA_VERSION = 1


# --- State evolution -------------------------------------------------------
# Every transition builds a new state, so this is the innermost operation of the
# whole model: the matrix below asks millions of pairs of each half, and each mutant
# asks its seam again. `dataclasses.replace` re-validates every field through
# `__init__` on each call (measured ~4-5us on the 20-field `LifecycleState`), which
# dominated the profile. `_evolve` builds the same immutable image directly and
# validates the field names once per class, after which an unknown field still
# raises instead of silently setting a new attribute. Frozen-ness, equality,
# hashing and the `FrozenInstanceError` on assignment are all unchanged: only the
# already-built instance is ever written, and only before it is returned.
_EVOLVE_FIELDS = {}


def _evolve(state, **changes):
    """Return a new state equal to `dataclasses.replace(state, **changes)`.

    The field-name check runs on every call -- a typo must raise `TypeError` exactly
    as `dataclasses.replace` does, instead of creating a shadow attribute that no
    equality or hash would ever see -- but it is a set comparison against the
    class's cached field names, not a re-walk of every field through `__init__`.
    """
    state_class = type(state)
    allowed = _EVOLVE_FIELDS.get(state_class)
    if allowed is None:
        allowed = _EVOLVE_FIELDS[state_class] = frozenset(
            field.name for field in _dataclass_fields(state_class))
    if not allowed.issuperset(changes):
        unknown = ", ".join(sorted(changes.keys() - allowed))
        raise TypeError(f"{state_class.__name__} has no field(s): {unknown}")
    evolved = object.__new__(state_class)
    image = state.__dict__.copy()
    image.update(changes)
    object.__setattr__(evolved, "__dict__", image)
    return evolved


# --- Lease vocabulary ------------------------------------------------------
# Three clients for two addresses: pool exhaustion is then reachable without any
# synthetic capacity switch, and every "held by a third party" rule still has a
# spare identity to test with.
CLIENTS = ("client-a", "client-b", "client-c")
# A two-address pool. With three clients, `pool_exhausted` is reachable on its own.
POOL = ("pool-1", "pool-2")
OUTSIDE = "pool-3"
LEASE_STATES = ("offered", "bound", "quarantined")
# Finite timings (see module docstring). `offer_seconds` is deliberately larger
# than `lease_seconds`, which `plan.rs` forbids for a real plan but which this
# contract model must still consider: `offer` extends an existing reservation with
# `max(expires_at, now + offer_seconds)`, so equal-length windows would make the
# "an extension never shortens the window" rule vacuous.
OFFER_SECONDS = 2
LEASE_SECONDS = 3
QUARANTINE_SECONDS = 1
CLOCK_INSTANTS = (0, 1, 2, 3)
SAVE_OUTCOMES = ("ok", "fail")
LOAD_OUTCOMES = ("absent", "ok", "corrupt")

# --- Lifecycle vocabulary --------------------------------------------------
# `Starting`/`Stopping` are *not* observable through `status` -- `Phase::state()`
# maps them to `需恢复` -- but they are observable as a *refusal*: `start` while
# `Stopping` and `stop` while `Stopping` both return `already_*` with no effect.
# The model therefore tracks them as an internal phase distinct from the three
# state words, which is what makes the concurrency contract checkable.
PHASES = ("stopped", "running", "needs_recovery")
# Internal phases, including the two in-flight ones. `PHASES` stays the closed
# set of *observable* phases; this is the full internal vocabulary.
INTERNAL_PHASES = PHASES + ("starting", "stopping")
# Closed state vocabulary, docs/ui/data-contract.md §R3: only these three are ours.
STATES = ("运行中", "已停用", "需恢复")
STATE_WORDS = {"stopped": "已停用", "running": "运行中", "needs_recovery": "需恢复"}
# `Phase::state()`: the in-flight phases report 需恢复, never 已停用/运行中.
INTERNAL_STATE_WORDS = {
    "stopped": "已停用", "running": "运行中", "needs_recovery": "需恢复",
    "starting": "需恢复", "stopping": "需恢复",
}
# Owned and foreign tables, as one closed vocabulary. Ownership is not "the table
# has our chain layout": the owner identity is the `loimi-lan:<lan_cidr>:<digest>`
# comment the table carries, naming the subnet *and* the lease file. Three foreign
# values keep the three ways of not owning a table apart, because they are the three
# different mistakes an ownership test can make:
#
# * `foreign` -- no identity of ours at all (an operator's table, or a table from
#   before the identity existed). Refused without a single mutation;
# * `foreign:other` -- another slice's **CIDR**. Its chain and rule comments are
#   ours, so a chain-shape-only test adopts it and then deletes it on `stop`
#   (`remove` would end a live gateway's masquerading);
# * `foreign:lease` -- **the same CIDR** from another lease file. This is the finest
#   of the three and the one a *rule*-shape test gets wrong: the masquerade rule in
#   that table names exactly our `lan_cidr`, so "a rule for my subnet is present"
#   says yes while the table belongs to a different gateway. A slice is a lease
#   file -- the cross-process lock is keyed by one -- so two configs that serve one
#   subnet from two lease files are two legitimate slices that never exclude each
#   other, and only the lease field of the identity tells them apart.
FOREIGN_TABLES = ("foreign", "foreign:other", "foreign:lease")
# The same-CIDR sibling specifically. Named separately because its *witness* is
# different from the other two: the rule the model would have to trust to adopt it
# matches our subnet byte for byte, so the refusal cannot be about the rule at all.
SAME_CIDR_FOREIGN = "foreign:lease"
# A `start` payload that reaches the ownership decision reports the table it found.
# Failures that never look at a table (`readback`/`command` are decided by the
# apply's own rollback) stay in `NAT_FAILURES`, so the event space is the product
# of "book outcome x table observation x bind x cleanup" rather than a hand-listed
# cross product that could quietly drop a combination.
NAT_FAILURES = ("readback:0", "readback:1", "command:0")
# NAT apply outcomes. The suffix on `ok:`/`readback:` is the `ip_forward` value
# observed before the apply and rewritten by any rollback, so a rollback is
# checkable against it.
# The **one** abstract result a lifecycle call may learn about forwarding ownership:
# `forwarding_foreign`. Everything finer -- which slice, which baseline, whether it
# had written -- is the `forwarding_owner` half's finite domain, because those
# distinctions do not change what `start`/`stop`/`status` *do*: a slice that does not
# own the namespace record refuses, and one that does proceeds. Carrying the finer
# domain here multiplied the lifecycle matrix by five owners without adding a single
# distinguishable transition, which is why it lives in its own half instead.
FOREIGN_FORWARDING = "forwarding_foreign"
RECORD_OWNERS = ("ours", "absent", "foreign")
# The refusal a record written in **another network namespace** produces (B7).
#
# It is a *separate* word on the wire -- the operator's next step differs (stop the
# sibling slice in this namespace, versus point `lan.forwarding_state_path` at this
# namespace's own record) -- and a *separate* dimension in the `forwarding_owner`
# half, which is where the record's own domain lives.
#
# It deliberately does **not** become a second value in this half's vocabulary. The
# abstract outcome is the same one `forwarding_foreign` already names: the slice does
# not own this namespace's forwarding record, so `start` refuses with zero mutation
# (no sysctl write, no baseline, no claim), `stop` leaves the record alone, and a
# stopped slice that meets one is 需恢复 rather than 已停用. Carrying the finer word
# here would multiply the lifecycle matrix by another payload without adding a single
# distinguishable transition -- the same argument that keeps owner identity, baseline
# and `applied` out of this half. `REFUSAL_OUTCOMES` below is the declared map, so the
# closure relation is stated rather than assumed.
FOREIGN_NAMESPACE = "forwarding_foreign_namespace"
# The **incarnation** word a record raises when it names no namespace incarnation this
# build can place: `forwarding::MISSING_NAMESPACE` in Rust, one of the four rows of
# `refusal::RECORD_REFUSALS` and therefore a classified `409`, not a `500`.
#
# B9 reuses it for the sixth owner form instead of declaring a fifth namespace word,
# because what is wrong with an earlier build's default record is exactly this: it
# names no incarnation. A fifth word would need a fifth `RECORD_REFUSALS` row saying
# the same thing, and `tests/webui/test_webui.py` pins that table at five rows and the
# namespace-kind array at four -- so the reuse is the contract, not a convenience.
NO_NAMESPACE = "forwarding_state_no_namespace"
# The abstract lifecycle outcome each ownership refusal maps to.
#
# The suite pins this as a *relation* (every refusal word the ownership half can
# produce maps into this half's vocabulary) rather than as an equality, because the
# two halves legitimately have different vocabularies: the record's own protocol needs
# to distinguish four ways of not owning it, and the lifecycle needs only the one
# outcome they all imply.
REFUSAL_OUTCOMES = {
    FOREIGN_FORWARDING: FOREIGN_FORWARDING,
    FOREIGN_NAMESPACE: FOREIGN_FORWARDING,
    "forwarding_state_unreadable": "需恢复",
    "forwarding_legacy_baseline": "需恢复",
    # B9: an earlier build's default record. The *word* is the incarnation one (what is
    # wrong with the file is that it names no incarnation this build can place), and the
    # *outcome* is 需恢复 like the other two forms: a stopped slice that meets it owes a
    # sysctl value nobody has put back, so 已停用 would hide the debt.
    "forwarding_state_no_namespace": "需恢复",
}

NAT_APPLIES = ("ok:0", "ok:1") + FOREIGN_TABLES + NAT_FAILURES + (FOREIGN_FORWARDING,)
BIND_OUTCOMES = ("ok", "bind_failed")
CLEANUP_OUTCOMES = ("ok", "fail")
# `stop` releases NAT through the same `NatController::remove`, so the observable
# outcomes are the same: success, a table it refuses to delete (all three foreign
# identities), and a readback failure after the delete.
NAT_REMOVES = ("ok",) + FOREIGN_TABLES + ("readback", FOREIGN_FORWARDING)
UNBIND_OUTCOMES = ("ok", "stop_failed")
# Table observations. `owned` is the only one that may let this slice call the
# table its own, and it requires the identity to be *this slice's* — its lease file
# and, trivially, the subnet that file serves; the three foreign identities are one
# refusal with three provenances.
NAT_OBSERVATIONS = ("owned",) + FOREIGN_TABLES + ("absent", "unreadable",
                                                    FOREIGN_FORWARDING)
# Someone else may flip `ip_forward`; it is a namespace-global sysctl, not a value
# this gateway can treat as its own. Modelling that external write is what keeps
# "forwarding == 1 never proves ownership" a non-vacuous rule.
EXTERNAL_FORWARDING = ("0", "1")
# The **namespace's** forwarding ownership record (`lan.forwarding_state_path`):
# whose pre-state `net.ipv4.ip_forward` must return to.
#
# This is deliberately not a per-slice value. `ip_forward` is one sysctl for the
# whole namespace while a slice is one lease file, so two slices are two writers of
# one resource and the cross-process lease lock cannot order them -- it is keyed by
# lease file. A per-slice record implements the record faithfully and still produces
# a machine that can never be switched off: A records `0`, writes `1`; B reads A's
# `1`, records `1`, writes `1`; A stops and restores `0` *while B is forwarding*;
# B's later stop restores its own `1`. The record therefore carries the identity of
# the slice that owns it, and the model carries that dimension:
#
# * `ours` -- the record names this slice: it may reserve, write and release;
# * `foreign` -- it names another slice: `apply` refuses (`forwarding_foreign`) with
#   **zero** sysctl writes and stores no baseline, and `stop` restores nothing;
# * `absent` -- nobody claimed it: a start reserves it, a stop is a no-op;
# * `unreadable` -- the file exists and cannot be interpreted: a debt, never an
#   absence, so it is recovery and refuses mutation;
# * `legacy` -- a pre-global `<lease_path>.forwarding` file: refused by name, never
#   adopted into the global record.
# What the store *reports* to a call. Same five values as the durable field because a
# record is both: the payload is the observation and the state field is what the slice
# now knows. Keeping one vocabulary is what makes "the store said X, so the slice did
# Y" checkable instead of two names that could drift apart.
# The owners that refuse a mutation, and the owners that make a stopped slice 需恢复.
# Derived, so a value added above cannot silently skip a rule.
FOREIGN_RECORDS = tuple(owner for owner in RECORD_OWNERS if owner not in ("ours", "absent"))
# The durable baseline a recorded owner holds (`<state_path>.forwarding` value), or
# `None` when this slice owns no record. `None` is a first-class value: it is the
# provenance "this slice never wrote `ip_forward`", and exactly what a release must
# not fabricate a value for.
BASELINE_VALUES = (None, "0", "1")
LOADS = ("disabled", "absent", "ok", "corrupt")
# `LeaseLock` ownership, as seen by *one* service. `free` is nobody holds the
# `flock`; `ours` is this service's guard, parked or in hand; `other` is another
# open file description (a second process, or a second `LanService` in this
# process that was started over the same lease file). The distinction matters
# because only `other` is a refusal, and because a parked `ours` guard must be
# *reused* by a retry instead of making the service a second gateway to itself.
LOCK_OWNERS = ("free", "ours", "other")
# What `LeaseLock::try_acquire` reports when the descriptor is held elsewhere,
# and the two failure modes that are named separately so a refusal is never
# confused with an unusable lock file.
LOCK_ACQUIRE_OUTCOMES = ("ok", "held", "unopenable")

MUTANTS = (
    # lease book
    "lease-persist-failure-visible",
    "lease-status-writes-book",
    "lease-status-purges-memory",
    "lease-release-keeps-record",
    "lease-decline-no-quarantine",
    "lease-decline-quarantines-unknown",
    "lease-expiry-ignored",
    "lease-corrupt-file-reset",
    "lease-restore-keeps-expired",
    "lease-offer-grants-held-address",
    "lease-request-accepts-held-address",
    "lease-renew-does-not-extend",
    "lease-bound-uses-offer-window",
    "lease-no-pool-check",
    # lifecycle
    "nat-after-bind",
    "bind-failure-keeps-nat",
    "bind-failure-cleanup-hidden",
    "stop-duplicate-effects",
    "stop-claims-stopped-while-owning",
    "stop-skips-nat-release",
    "status-claims-running-on-disabled",
    "status-writes-phase",
    "foreign-table-adopted",
    # the CIDR dimension of the same rule: a table whose chain layout is ours but
    # whose owner identity is another slice's
    "foreign-cidr-adopted",
    # the *lease* dimension: one subnet, two lease files, so the rule in the table
    # names exactly our `lan_cidr`. A rule-shape test adopts it and a `stop` then
    # deletes a live same-subnet sibling's table
    "foreign-lease-adopted",
    "cross-slice-stop-deletes-table",
    "same-cidr-stop-deletes-table",
    "same-cidr-sibling-reported-stopped",
    "start-twice-second-apply",
    "start-ignores-book-failure",
    "nat-readback-failure-success",
    # concurrency: the phase guard is what serializes start/stop
    "lifecycle-start-during-in-flight",
    "lifecycle-stop-during-in-flight",
    # sysctl ownership: forwarding enabled is not the same as forwarding owned
    "stop-rewrites-forwarding-not-owned",
    "forwarding-claimed-without-table",
    # the durable forwarding baseline (B3/M7): what a release restores, and who
    # may write the file
    "baseline-overwritten-by-adoption",
    "baseline-restore-from-transient-observation",
    "baseline-kept-after-release",
    "baseline-released-without-table",
    # inherited ownership: a phase that says stopped over a live table
    "restart-claims-stopped-while-owning",
    "stopped-owned-table-reported-stopped",
    # the foreign-table sibling of the rule above (cross-slice ownership)
    "stopped-foreign-table-reported-stopped",
    "inherited-table-not-released-by-stop",
    # inherited *debt* (M9): a stopped slice whose recorded baseline is still
    # pending, i.e. `forwarding_restore_pending()` without a table to see
    "stopped-baseline-debt-reported-stopped",
    "inherited-baseline-not-released-by-stop",
    # the abstract forwarding-ownership result: adopted instead of refused
    "foreign-forwarding-adopted",
    # quarantine: the client-property defect and its frame-layer consequences
    "lease-quarantined-client-offered",
    "wire-offer-quarantined-client",
    "wire-quarantined-discover-naks",
    "wire-quarantine-counts-as-lease-error",
    "wire-peer-quarantine-reported-as-in-use",
    "wire-peer-quarantine-blocks-own-client",
    # cross-process lock: one gateway serves one lease file
    "lock-second-owner-adopted",
    "lock-refusal-records-side-effects",
    "lock-released-while-owning",
    "lock-kept-after-confirmed-unwind",
    "lock-not-reused-by-retry",
    # RFC 2131 §4.2 identity: option 61 is the key when the client sends one, and
    # `chaddr` only the fallback. Each mutant is one half of that sentence.
    "request-identity-always-chaddr",
    "request-identity-always-client-id",
    # RFC 6842 §3 echo: present when the client sent one, absent when it did not.
    "request-client-id-never-echoed",
    "request-client-id-echoed-when-absent",
    # §4.3.2/Table 4: the three paths, and the shapes no path may serve.
    "request-renew-needs-option-50",
    "request-rebinding-not-served",
    "request-malformed-shape-answered",
    "request-other-server-answered",
    # §4.3.2 silence: the MUST (INIT-REBOOT, unknown client), the registered design
    # choice (RENEWING, unknown client), and the two ways to get its accounting wrong.
    "request-init-reboot-unknown-acks",
    "request-init-reboot-unknown-naks",
    "request-renew-unknown-commits",
    "request-renew-unknown-naks",
    "request-silent-counted-as-nak",
    "request-silent-treated-as-lease-error",
    # duties: address reasons before the path, the refuse/commit decisions, and the
    # two fields a reply must carry (Table 3's `ciaddr`) or must not (Table 5's 50).
    "request-address-reasons-yield-to-path",
    "request-renewal-naming-a-foreign-address-acks",
    "request-unleaseable-address-accepted",
    "request-renew-does-not-extend",
    "request-ack-carries-zero-ciaddr",
    "request-release-option-50-wins",
    # configuration gate (B6): the lease path is an absolute identity, so a
    # relative spelling may never be accepted or published
    "lease-path-relative-accepted",
    "lease-path-plan-outlives-refusal",
    # configuration gate (B7): the plan's default record path is resolved in the
    # plan's own namespace, so no two namespaces can be handed one record
    "record-path-from-another-namespace",
    # configuration gate (B8): the record *name* carries the incarnation cookie, so
    # two incarnations of one reused nsfs inode are two records. Dropping the cookie
    # from the name is exactly B7's default and exactly the adoption B8 measured.
    "record-path-ignores-incarnation",
    # namespace forwarding ownership: the record's own protocol
    "owner-identity-ignored",
    "foreign-record-adopted",
    "baseline-overwritten-by-retry",
    "release-keeps-record",
    # B7: the record's identity is the network namespace, not the path it lives at.
    # Two namespaces on one path (or one reboot later, one inode number) share a
    # record; a build that compares only the owner adopts the other namespace's
    # pre-state and its `stop` writes that value into a namespace whose `ip_forward`
    # was something else.
    "foreign-namespace-adopted",
    # B8: the record comes from another *incarnation* of this namespace's own inode
    # (nsfs inode numbers are reused inside one boot), so a build that compares the
    # inode and the boot -- B7's pair -- adopts it. The cookie is the dimension that
    # separates the two, and this mutant is the build that does not read it.
    "reused-inode-adopted",
    # B9 (M-b): a record an earlier build derived and left at a name this build no longer
    # derives. The defect is not adoption but *invisibility*: the file is never opened,
    # so this build's own derived name reads as "no record" and the baseline the old file
    # carries belongs to nobody. The mutant models exactly the pre-fix build -- it treats
    # the form as absent -- and the harm is the measured one: a `baseline = 1` the
    # previous build enabled forwarding with is never restored, so deleting the stale
    # file leaves forwarding on with no record of why.
    "superseded-record-treated-as-absent",
)

# The events that mutate the book. `lease_status`/`lease_advance`/`lease_open` are
# deliberately absent: they must never reach the persistence seam.
MUTATION_EVENTS = ("lease_offer", "lease_request", "lease_release", "lease_decline")


# =========================================================================
# Lease book
# =========================================================================


@dataclass(frozen=True)
class LeaseState:
    """One lease book plus its persisted file image.

    Keeping memory (`leases`) and the file (`persisted`) separate is what makes
    "commit before visible" checkable: a failed save must leave both untouched, a
    successful one must leave them equal.

    `effect` is the saturated last observable outcome, not an unbounded counter:
    counters would multiply the state space without adding a single decision.
    `purged` records whether the last mutation swept expired entries in memory.
    """

    now: int = 0
    leases: tuple = ()
    persisted: tuple = ()
    effect: str = "none"
    purged: bool = False
    # Whether the last mutation actually reached the persistence seam. A NAK, a
    # pool-exhausted refusal and an unknown release/decline never do, so the
    # "failed save must stay invisible" rule must not apply to them.
    attempted: bool = False


# The file a previous run left behind: one restored record, one already-expired
# record and one record for an address outside the current pool.
SEED_FILE = (
    ("client-a", "pool-2", "bound", 4),
    ("client-b", "pool-1", "bound", 0),
    ("client-c", OUTSIDE, "bound", 4),
)


def lease_initial():
    return LeaseState(persisted=SEED_FILE)


def lease_event_space():
    events = [{"kind": "lease_status"}]
    events += [{"kind": "lease_advance", "now": instant} for instant in CLOCK_INSTANTS]
    events += [{"kind": "lease_open", "outcome": outcome} for outcome in LOAD_OUTCOMES]
    for client, address, save in itertools.product(
            CLIENTS, POOL + (OUTSIDE, None), SAVE_OUTCOMES):
        events += [{"kind": kind, "client": client, "address": address, "save": save}
                   for kind in MUTATION_EVENTS]
    return events


def _sorted(records):
    """Canonical map image: `leases` is a `BTreeMap<client, Entry>`.

    One record per client, last write wins — the model must reproduce that, or an
    offer would appear to leave two records for the same client.
    """
    by_client = {}
    for record in records:
        by_client[record[0]] = record
    return tuple(sorted(by_client.values()))


def _alive(record, now):
    return record[3] > now


def _live(records, now):
    return [record for record in records if _alive(record, now)]


def _free_for(records, client, address):
    """`Book::free_for`: free when no *other* client holds it (own record ignored)."""
    return all(record[0] == client or record[1] != address for record in records)


def _own(records, client):
    return [record for record in records if record[0] == client]


def _leaseable(address, pool):
    return address in pool


def lease_oracle(state, item):
    """Declarative lease rules, deliberately independent of `lease_step`."""
    kind = item["kind"]
    if kind == "lease_status":
        # `summary`/`snapshot` count live entries and write nothing: the only
        # observable change is the read itself.
        return _evolve(state, effect="read", attempted=False)
    if kind == "lease_advance":
        return _evolve(state, now=max(state.now, item["now"]), effect="none",
                       attempted=False)
    if kind == "lease_open":
        # A (re)start re-reads the file. A corrupt file is refused: nothing is
        # adopted, and the caller sees a named lease_corrupt failure.
        if item["outcome"] == "corrupt":
            return _evolve(state, effect="error", attempted=False)
        if item["outcome"] == "absent":
            return _evolve(state, leases=(), persisted=(), effect="memory-only",
                           attempted=False)
        kept = [record for record in state.persisted
                if _alive(record, state.now) and _leaseable(record[1], POOL)]
        return _evolve(state, leases=_sorted(kept), effect="memory-only",
                       attempted=False)
    if kind not in MUTATION_EVENTS:
        return _evolve(state, effect="none", attempted=False)

    client, address = item["client"], item["address"]

    def commit(records, sweep=False):
        records = _sorted(records)
        if item.get("save", "ok") != "ok":
            # Commit before visible: a failed save changes neither memory nor the
            # file, and the caller gets a named lease_persist error.
            return _evolve(state, effect="error", attempted=True)
        return _evolve(state, leases=records, persisted=records,
                       effect="write", purged=sweep, attempted=True)

    if kind == "lease_offer":
        purged = _live(state.leases, state.now)
        mine = _own(purged, client)
        # Quarantine is a *client* property, not only an address property: the
        # check runs before candidate selection, so neither the requested-address
        # branch nor the first-free scan can route around it.
        if mine and mine[0][2] == "quarantined":
            return _evolve(state, effect="quarantined", attempted=False)
        if mine:
            # A live reservation is extended (never shortened) and keeps its state.
            current = mine[0]
            extended = (client, current[1], current[2],
                        max(current[3], state.now + OFFER_SECONDS))
            return commit([record for record in purged if record[0] != client] + [extended],
                          sweep=True)
        granted = address if _leaseable(address, POOL) and _free_for(purged, client, address) \
            else next((candidate for candidate in POOL
                       if _free_for(purged, client, candidate)), None)
        if granted is None:
            return _evolve(state, effect="error", attempted=False)
        return commit(purged + [(client, granted, "offered", state.now + OFFER_SECONDS)],
                      sweep=True)
    if kind == "lease_request":
        purged = _live(state.leases, state.now)
        if not _leaseable(address, POOL):
            return _evolve(state, effect="error", attempted=False)
        if any(record[0] != client and record[1] == address for record in purged):
            # Held by another client: NAK without touching the book.
            return _evolve(state, effect="nak", attempted=False)
        mine = _own(purged, client)
        if mine and mine[0][2] == "quarantined":
            return _evolve(state, effect="nak", attempted=False)
        return commit([record for record in purged if record[0] != client]
                      + [(client, address, "bound", state.now + LEASE_SECONDS)], sweep=True)
    if kind == "lease_release":
        # release/decline do not purge: an expired record with a matching address is
        # still removed, exactly like leases.rs.
        mine = [record for record in state.leases
                if record[0] == client and record[1] == address]
        if not mine:
            return _evolve(state, effect="noop", attempted=False)
        return commit([record for record in state.leases if record != mine[0]])
    if kind == "lease_decline":
        mine = [record for record in state.leases
                if record[0] == client and record[1] == address]
        if not mine:
            return _evolve(state, effect="noop", attempted=False)
        return commit([record for record in state.leases if record != mine[0]]
                      + [(client, address, "quarantined",
                          state.now + QUARANTINE_SECONDS)])
    return _evolve(state, effect="none", attempted=False)


def lease_step(state, item, mutants=()):
    """Imperative lease executor, differentially checked against `lease_oracle`."""
    kind = item["kind"]
    if kind == "lease_status":
        if "lease-status-writes-book" in mutants and state.leases:
            return _evolve(state, effect="write", persisted=state.leases,
                           attempted=True)
        if "lease-status-purges-memory" in mutants:
            return _evolve(state, effect="read", attempted=False,
                           leases=_sorted(_live(state.leases, state.now)))
        return _evolve(state, effect="read", attempted=False)
    if kind == "lease_advance":
        return _evolve(state, now=max(state.now, item["now"]), effect="none",
                       attempted=False)
    if kind == "lease_open":
        outcome = item["outcome"]
        if outcome == "corrupt":
            if "lease-corrupt-file-reset" in mutants:
                return _evolve(state, leases=(), persisted=(), effect="error",
                               attempted=False)
            return _evolve(state, effect="error", attempted=False)
        if outcome == "absent":
            return _evolve(state, leases=(), persisted=(), effect="memory-only",
                           attempted=False)
        kept = []
        for record in state.persisted:
            if "lease-restore-keeps-expired" in mutants:
                kept.append(record)
            elif _leaseable(record[1], POOL) and _alive(record, state.now):
                kept.append(record)
        return _evolve(state, leases=_sorted(kept), effect="memory-only",
                       attempted=False)

    client, address = item["client"], item["address"]
    sweep = kind in ("lease_offer", "lease_request")
    if sweep and "lease-expiry-ignored" not in mutants:
        working = _live(state.leases, state.now)
    else:
        working = list(state.leases)

    def save(records):
        records = _sorted(records)
        if "lease-persist-failure-visible" in mutants:
            return _evolve(state, leases=records, effect="write", purged=sweep,
                           attempted=True)
        if item.get("save", "ok") != "ok":
            return _evolve(state, effect="error", attempted=True)
        return _evolve(state, leases=records, persisted=records, effect="write",
                       purged=sweep, attempted=True)

    if kind == "lease_offer":
        mine = _own(working, client)
        if mine and mine[0][2] == "quarantined" \
                and "lease-quarantined-client-offered" not in mutants:
            return _evolve(state, effect="quarantined", attempted=False)
        if mine and mine[0][2] != "quarantined":
            current = mine[0]
            expiry = current[3] if "lease-renew-does-not-extend" in mutants \
                else max(current[3], state.now + OFFER_SECONDS)
            return save([record for record in working if record[0] != client]
                        + [(client, current[1], current[2], expiry)])
        if "lease-offer-grants-held-address" in mutants:
            return save(working + [(client, address if address in POOL else POOL[0],
                                    "offered", state.now + OFFER_SECONDS)])
        granted = address if _leaseable(address, POOL) and _free_for(working, client, address) \
            else next((candidate for candidate in POOL
                       if _free_for(working, client, candidate)), None)
        if granted is None:
            return _evolve(state, effect="error", attempted=False)
        return save(working + [(client, granted, "offered", state.now + OFFER_SECONDS)])
    if kind == "lease_request":
        if "lease-no-pool-check" not in mutants and not _leaseable(address, POOL):
            return _evolve(state, effect="error", attempted=False)
        held = any(record[0] != client and record[1] == address for record in working)
        if held and "lease-request-accepts-held-address" not in mutants:
            return _evolve(state, effect="nak", attempted=False)
        mine = _own(working, client)
        if mine and mine[0][2] == "quarantined":
            return _evolve(state, effect="nak", attempted=False)
        window = OFFER_SECONDS if "lease-bound-uses-offer-window" in mutants \
            else LEASE_SECONDS
        return save([record for record in working if record[0] != client]
                    + [(client, address, "bound", state.now + window)])
    if kind == "lease_release":
        mine = [record for record in state.leases
                if record[0] == client and record[1] == address]
        if not mine:
            return _evolve(state, effect="noop", attempted=False)
        if "lease-release-keeps-record" in mutants:
            # Reports success and rewrites the file, but forgets to drop the record.
            return save(list(state.leases))
        return save([record for record in state.leases if record != mine[0]])
    if kind == "lease_decline":
        mine = [record for record in state.leases
                if record[0] == client and record[1] == address]
        if not mine:
            if "lease-decline-quarantines-unknown" in mutants:
                return save(list(state.leases)
                            + [(client, address, "quarantined",
                                state.now + QUARANTINE_SECONDS)])
            return _evolve(state, effect="noop", attempted=False)
        kept = [record for record in state.leases if record != mine[0]]
        if "lease-decline-no-quarantine" in mutants:
            return save(kept)
        return save(kept + [(client, address, "quarantined",
                             state.now + QUARANTINE_SECONDS)])
    return _evolve(state, effect="none", attempted=False)


LEASE_INVARIANTS = (
    "clock_never_goes_backwards",
    "status_never_mutates_the_book",
    "corrupt_file_preserves_the_book",
    "restore_drops_expired_and_out_of_pool",
    "memory_matches_file_after_commit",
    "persist_failure_is_invisible_and_named",
    "expired_records_leave_on_the_next_mutation",
    "live_leases_hold_distinct_addresses",
    "lease_states_are_declared",
    "offer_never_grants_an_address_held_by_another_client",
    "offer_extension_never_shortens_the_window",
    "request_binds_the_requested_address_with_the_lease_window",
    "request_refuses_only_unleaseable_held_or_quarantined",
    "release_removes_the_record",
    "decline_quarantines_with_the_quarantine_window",
    "unknown_release_or_decline_creates_nothing",
)


def lease_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive)."""
    failures = []
    kind = item["kind"]
    if after.now < before.now:
        failures.append("clock_never_goes_backwards")
    if kind == "lease_status":
        if (after.leases, after.persisted) != (before.leases, before.persisted):
            failures.append("status_never_mutates_the_book")
    if kind == "lease_open" and item["outcome"] == "corrupt":
        if (after.leases, after.persisted) != (before.leases, before.persisted):
            failures.append("corrupt_file_preserves_the_book")
    if kind == "lease_open" and item["outcome"] == "ok":
        for record in after.leases:
            if not _alive(record, after.now) or not _leaseable(record[1], POOL):
                failures.append("restore_drops_expired_and_out_of_pool")
    if kind in MUTATION_EVENTS:
        saved_ok = item.get("save", "ok") == "ok"
        # `wrote` is the executed commit, observed as a memory change in the book.
        wrote = after.leases != before.leases
        if saved_ok and after.effect == "write" and after.leases != after.persisted:
            failures.append("memory_matches_file_after_commit")
        if not saved_ok and after.attempted:
            # A mutation that found nothing to do (a release/decline with no
            # matching record) never reaches the persistence seam; every attempt
            # that does must fail closed with a named error and no visible change.
            if after.effect != "error":
                failures.append("persist_failure_is_invisible_and_named")
            if wrote:
                failures.append("persist_failure_is_invisible_and_named")
        if after.effect == "write" and after.purged:
            if any(not _alive(record, after.now) for record in after.leases):
                failures.append("expired_records_leave_on_the_next_mutation")
        live = _live(after.leases, after.now)
        if len({record[1] for record in live}) != len(live):
            failures.append("live_leases_hold_distinct_addresses")
        if any(record[2] not in LEASE_STATES for record in after.leases):
            failures.append("lease_states_are_declared")
        mine = _own(after.leases, item["client"])
        if kind == "lease_offer" and after.effect == "write":
            held_before = [record for record in _live(before.leases, before.now)
                           if record[0] != item["client"] and record[2] != "quarantined"]
            if not mine:
                failures.append("offer_never_grants_an_address_held_by_another_client")
            elif any(record[1] == mine[0][1] for record in held_before):
                failures.append("offer_never_grants_an_address_held_by_another_client")
            previous = [record for record in _live(before.leases, before.now)
                        if record[0] == item["client"] and record[2] != "quarantined"]
            if previous and mine and mine[0][1] == previous[0][1]:
                # leases.rs: entry.expires_at.max(now + offer_seconds). A shortened
                # window is a regression whatever the timing values are, because the
                # model keeps offer_seconds strictly positive.
                if mine[0][3] < max(previous[0][3], before.now + OFFER_SECONDS):
                    failures.append("offer_extension_never_shortens_the_window")
        if kind == "lease_request" and after.effect == "write":
            if not mine or mine[0][1] != item["address"] or mine[0][2] != "bound":
                failures.append("request_binds_the_requested_address_with_the_lease_window")
            elif mine[0][3] != after.now + LEASE_SECONDS:
                failures.append("request_binds_the_requested_address_with_the_lease_window")
        if kind == "lease_request" and after.effect == "nak":
            held = any(record[0] != item["client"] and record[1] == item["address"]
                       for record in _live(before.leases, before.now))
            mine_before = _own(_live(before.leases, before.now), item["client"])
            quarantined = bool(mine_before) and mine_before[0][2] == "quarantined"
            if _leaseable(item["address"], POOL) and not (held or quarantined):
                # A NAK must name a real reason, not refuse a free address.
                failures.append("request_refuses_only_unleaseable_held_or_quarantined")
        if kind == "lease_release" and after.effect == "write":
            if any(record[0] == item["client"] and record[1] == item["address"]
                   for record in after.leases):
                failures.append("release_removes_the_record")
        if kind == "lease_decline" and after.effect == "write":
            declined = [record for record in after.leases
                        if record[0] == item["client"] and record[1] == item["address"]]
            if not declined or declined[0][2] != "quarantined":
                failures.append("decline_quarantines_with_the_quarantine_window")
            elif declined[0][3] != after.now + QUARANTINE_SECONDS:
                failures.append("decline_quarantines_with_the_quarantine_window")
    if kind in ("lease_release", "lease_decline") and after.effect == "noop":
        if after.leases != before.leases or after.persisted != before.persisted:
            failures.append("unknown_release_or_decline_creates_nothing")
    return failures


def lease_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    if mutant == "lease-persist-failure-visible":
        return kind in MUTATION_EVENTS and item.get("save") == "fail"
    if mutant in ("lease-status-writes-book", "lease-status-purges-memory"):
        return kind == "lease_status"
    if mutant == "lease-expiry-ignored":
        return kind in ("lease_status", "lease_offer", "lease_request")
    if mutant == "lease-corrupt-file-reset":
        return kind == "lease_open" and item["outcome"] == "corrupt"
    if mutant == "lease-restore-keeps-expired":
        return kind == "lease_open" and item["outcome"] == "ok"
    if mutant == "lease-release-keeps-record":
        return kind == "lease_release" and item.get("save") == "ok"
    if mutant in ("lease-decline-no-quarantine", "lease-decline-quarantines-unknown"):
        return kind == "lease_decline"
    if mutant in ("lease-offer-grants-held-address", "lease-renew-does-not-extend"):
        return kind == "lease_offer" and item.get("save") == "ok"
    if mutant in ("lease-request-accepts-held-address", "lease-bound-uses-offer-window"):
        return kind == "lease_request" and item.get("save") == "ok"
    if mutant == "lease-no-pool-check":
        return kind == "lease_request" and item["address"] == OUTSIDE
    if mutant == "lease-quarantined-client-offered":
        return kind == "lease_offer"
    return False


# =========================================================================
# Lifecycle
# =========================================================================


@dataclass(frozen=True)
class LifecycleState:
    """`LanService` phase plus the resources it claims to own.

    `forwarding_before` is the `ip_forward` value observed by *this attempt* before
    its own write. It is transient evidence: a restart has no such observation, and
    a rollback may not treat it as the value to put back.

    `baseline` is the **persisted** baseline in `<lease_path>.forwarding`, i.e. the
    value observed before the gateway's *first* `ip_forward` write. It is written
    once (first write wins), survives attempts and process death, is what a release
    restores, and is deleted by the release that ends ownership. `None` means no
    file: this lineage never wrote the sysctl, so no release may invent a value.

    Keeping the two apart is the whole of M7/B3: a retry or a fresh process that
    adopts a table a dead gateway left behind observes `1`, but the value it must
    eventually put back is the file's, not the `1` it happens to read now -- and a
    second apply must not overwrite the file with that `1`.

    `forwarding` is the *observed* sysctl value, while `forwarding_claim` records
    who last wrote it: `"us"` only when this gateway enabled forwarding alongside a
    table it owns, `"external"` when someone else enabled it, `"none"` when it is
    off. Keeping value and claim apart is what makes "`ip_forward == 1` never
    proves ownership" checkable instead of asserted.

    `phase` is the *internal* phase. `Starting`/`Stopping` are modelled because a
    call holds them across its whole critical section: `status` maps both to 需恢复
    (`Phase::state`), and a second `start`/`stop` arriving in that window must be
    refused without touching any resource. `refusals` counts those refusals, so
    "refused therefore inert" is observable rather than assumed.

    `lock` is this service's view of the cross-process `flock` on
    `<lease_path>.lock`: `ours` is the guard it holds (parked after a start that
    could not confirm its unwind), `other` is a different open file description
    holding it, `free` is nobody. The kernel drops the lock when the descriptor
    closes, so `other` becoming `free` (the holder exiting) is modelled as an
    event rather than an assumption.
    """

    phase: str = "stopped"
    state_word: str = "已停用"
    reason: str = "lan_disabled"
    nat: str = "absent"
    forwarding: str = "0"
    # The value *this attempt* observed before its own forwarding write. Transient:
    # a fresh process has its own observation and cannot inherit this one.
    forwarding_before: str | None = None
    # The **persisted** baseline (`<lease_path>.forwarding`): the value observed
    # before the gateway's *first* forwarding write, durable across attempts and
    # across processes. `None` means no file, i.e. this lineage never wrote
    # `ip_forward` and a later `remove` therefore restores nothing.
    #
    # Keeping it apart from `forwarding_before` is the whole point of the field: a
    # retry or a process that adopts a table a dead one left behind observes `1`,
    # but the value it must eventually put back is the file's, not the `1` it
    # happens to read now.
    baseline: str | None = None
    # Whose pre-state the **namespace** record holds (`lan.forwarding_state_path`).
    #
    # This is the dimension a per-slice `<lease_path>.forwarding` file cannot
    # express: `ip_forward` is one sysctl for the whole namespace, so "this lineage
    # recorded it" is not a claim one slice may make on its own. `ours` gates every
    # sysctl write and restore; `foreign` refuses both with zero writes; the two
    # unreadable forms are debts that never collapse into 已停用.
    record_owner: str = "absent"
    forwarding_claim: str = "none"
    bound: bool = False
    book: bool = False
    applies: int = 0
    removes: int = 0
    binds: int = 0
    unbinds: int = 0
    reads: int = 0
    refusals: int = 0
    # Cross-process lease lock. `lock_acquires` counts successful acquisitions
    # (a reused parked guard counts, because that is still this service holding
    # it through a new attempt); `lock_refusals` counts `lan_already_running`.
    lock: str = "free"
    lock_acquires: int = 0
    lock_refusals: int = 0
    # Why the last start was turned away: `True` when the *lock* refused it, which
    # is what distinguishes `lan_already_running` (another gateway) from a phase
    # refusal (this slice already busy).
    lock_refused: bool = False


def lifecycle_initial(nat="absent", forwarding="0", baseline=None, record_owner=None):
    """A fresh process whose phase is `Stopped`, at the first observable instant.

    The three arguments are the *durable* facts a fresh process inherits rather
    than chooses: what the kernel currently shows (`nat`, `forwarding`) and what
    the lineage recorded in `<lease_path>.forwarding` (`baseline`). The default
    call is the clean gateway that owns nothing. Passing ``nat="owned"`` and
    ``forwarding="1"`` represents the state a **dead predecessor left behind** --
    a masquerade table and an enabled sysctl with no process holding them -- which
    is the state the release contract and the 需恢复 rule are about. It is not just
    representable: `restart` makes exactly this state reachable from a running
    gateway, and it must report 需恢复, never 已停用.
    """
    # The owner default is derived from the baseline, not chosen: a recorded
    # baseline with no owner would be a value nobody may restore, and an owner with
    # no baseline would be a claim over a pre-state nobody observed.
    if record_owner is None:
        record_owner = "ours" if baseline is not None else "absent"
    return _stopped_with_observed(nat=nat, forwarding=forwarding, baseline=baseline,
                                  record_owner=record_owner)


def _stopped_with_observed(nat, forwarding, baseline, record_owner="absent"):
    """The standing state of a `Stopped` slice, given what the kernel shows.

    A stopped slice that still owns a table is `需恢复`: reporting `已停用` over a
    live masquerade table would invite a second `start` on top of it, and the only
    honest observation is "recovery". `ip_forward == 1` alone is not ownership, so
    an absent table keeps `已停用` whatever the sysctl says.

    The durable record is the **second, independent** residue, and it is the one the
    table's absence hides: a predecessor may have been removed its table while the
    `ip_forward` it enabled is still on, so `baseline` names a value this lineage
    still owes back. `可停用` there would be the same lie in a quieter form -- the
    debt would stay invisible until a release happened to run. `NatStatus` alone
    cannot report it (it cannot tell a dead predecessor's record from a live
    gateway's), which is exactly why the service layer's `forwarding_restore_pending`
    decides this word. Rust has the same rule in `LanService::status`: a read that
    cannot prove the record is not pending is recovery, never 已停用.

    The **third** such observation is a table that is not ours. `NatStatus` reports
    a foreign `ip loimi` as 需恢复 (`nat_foreign_table_present`), because it cannot
    prove the absence of a masquerade rule it did not write, and the service layer
    keeps that word under `Stopped` instead of collapsing it into 已停用. Both
    provenances count: no identity of ours at all, and another slice's CIDR on a
    table whose chain layout is ours -- a stopped slice may not answer for a table
    it does not own, whichever way it fails to own it.
    """
    claim = _claim(forwarding)
    if nat == "owned":
        return LifecycleState(phase="stopped", state_word="需恢复",
                              reason="nat_drift: owned", nat=nat,
                              forwarding=forwarding, baseline=baseline,
                              record_owner=record_owner, forwarding_claim=claim)
    if nat == "unreadable":
        return LifecycleState(phase="stopped", state_word="需恢复",
                              reason="forwarding_unreadable", nat=nat,
                              forwarding=forwarding, baseline=baseline,
                              record_owner=record_owner, forwarding_claim=claim)
    if nat in FOREIGN_TABLES:
        # A table that is not ours: `NatStatus` reports 需恢复
        # (`nat_foreign_table_present`) because it cannot prove a rule it did not
        # write is absent, and the service layer keeps that word under `Stopped`
        # rather than collapsing it into 已停用. This branch outranks the pending
        # record on purpose: `service.rs::status` matches the observation that is
        # itself 需恢复 *first*, so the reason names the table the read just saw and
        # `last=` still carries the stored reason. The record only speaks when the
        # table observation is clean (`a_stopped_slice_with_a_foreign_table_and_a_
        # baseline_names_the_table_not_the_record`).
        return LifecycleState(phase="stopped", state_word="需恢复",
                              reason="nat_residual: nat_foreign_table_present", nat=nat,
                              forwarding=forwarding, baseline=baseline,
                              record_owner=record_owner, forwarding_claim=claim)
    if record_owner in FOREIGN_RECORDS:
        # The namespace's forwarding record is not this slice's to answer for. Three
        # provenances, one rule: a foreign record names another slice's pre-state (this
        # slice must not restore it), an unreadable one names a pre-state nobody can
        # read (guessing would write a value never observed), and a pre-global file
        # names a form this build refuses to adopt. Each is 需恢复: 已停用 would claim
        # this slice released everything it took, and the sysctl's true owner is
        # exactly what it does not know.
        detail = {"foreign": "forwarding_foreign",
                  "unreadable": "forwarding_state_unreadable",
                  "legacy": "forwarding_legacy_baseline"}[record_owner]
        return LifecycleState(phase="stopped", state_word="需恢复",
                              reason=f"nat_residual: {detail}", nat=nat,
                              forwarding=forwarding, baseline=baseline,
                              record_owner=record_owner, forwarding_claim=claim)
    if baseline is not None:
        # The record is the residue no table read can see: the table is absent (or
        # unreadable), and only the namespace record says which value belongs back.
        # `forwarding_restore_pending` is the Rust name and the reason the word is
        # recovery rather than 已停用.
        return LifecycleState(phase="stopped", state_word="需恢复",
                              reason="nat_residual: forwarding_restore_pending",
                              nat=nat, forwarding=forwarding, baseline=baseline,
                              record_owner=record_owner, forwarding_claim=claim)
    return LifecycleState(nat=nat, forwarding=forwarding, baseline=baseline,
                          record_owner=record_owner, forwarding_claim=claim)


def _settle_stopped(state):
    """Land in the standing `Stopped` state and let the observations pick the words.

    A release that confirmed everything it owed still lands *over whatever the
    kernel shows afterwards*. When that is nothing of ours, the slice is simply
    已停用/`lan_stopped`. When a table that is not ours is still there -- another
    slice's, or an operator's -- the standing rule applies unchanged: the slice may
    not answer 已停用 for a table it does not own, so the words are the standing
    recovery words and the reason names the foreign observation. Keeping this in one
    place is what makes "the word follows the observation" true for `stop`,
    `restart` and `status` alike instead of only where someone remembered it.
    """
    standing = _stopped_with_observed(state.nat, state.forwarding, state.baseline,
                                      state.record_owner)
    if standing.state_word == "已停用":
        return _evolve(state, phase="stopped", state_word="已停用", reason="lan_stopped")
    return _evolve(state, phase="stopped", state_word=standing.state_word,
                   reason=standing.reason)


def lifecycle_event_space():
    # A call's payload is the set of seam outcomes its critical section observes.
    payloads = list(itertools.product(LOADS, NAT_APPLIES, BIND_OUTCOMES,
                                      CLEANUP_OUTCOMES))
    # `start` is the whole call in one transition; `start_begin`/`start_finish`
    # expose the same call's two halves so the interior of the critical section is
    # reachable and `status`/a concurrent call can be observed inside it.
    events = [{"kind": "start", "load": load, "nat": nat, "bind": bind,
               "cleanup": cleanup} for load, nat, bind, cleanup in payloads]
    # A start whose `try_acquire` fails: the competing-gateway refusal and the
    # unusable-lock-file failure are both reachable outcomes of the same call.
    events += [{"kind": "start", "load": load, "nat": "ok:0", "bind": "ok",
                "cleanup": "ok", "acquire": acquire}
               for load, acquire in itertools.product(
                   ("absent", "corrupt"), ("held", "unopenable"))]
    events += [{"kind": "start_begin", "load": load} for load in LOADS]
    events += [{"kind": "start_begin", "load": "absent", "acquire": "held"}]
    events += [{"kind": "start_finish", "load": load, "nat": nat, "bind": bind,
                "cleanup": cleanup} for load, nat, bind, cleanup in payloads]
    events += [{"kind": "stop", "unbind": unbind, "remove": remove}
               for unbind, remove in itertools.product(UNBIND_OUTCOMES, NAT_REMOVES)]
    events += [{"kind": "stop_begin"}]
    events += [{"kind": "stop_finish", "unbind": unbind, "remove": remove}
               for unbind, remove in itertools.product(UNBIND_OUTCOMES, NAT_REMOVES)]
    events += [{"kind": "status", "observed": observed}
               for observed in NAT_OBSERVATIONS]
    # A (re)start is a new process: it loses every in-memory claim and every
    # transient observation, and keeps exactly the durable files -- the lease book
    # and `<lease_path>.forwarding`. Its payload is what the kernel shows it, which
    # is how an inherited `nat=owned`/`forwarding=1` slice becomes reachable rather
    # than assumed. The kernel also drops the `flock` with the dead descriptor, so
    # the guard starts free.
    events += [{"kind": "restart", "nat": nat, "forwarding": forwarding}
               for nat, forwarding in itertools.product(NAT_OBSERVATIONS,
                                                        EXTERNAL_FORWARDING)]
    # `net.ipv4.ip_forward` is namespace-global: someone else may enable or disable
    # it at any time, which must neither grant nor revoke ownership on its own.
    events += [{"kind": "external_forwarding", "value": value}
               for value in EXTERNAL_FORWARDING]
    # The lock seam. A start's payload carries what `try_acquire` reports, so the
    # refusal path is a reachable outcome of the same call instead of a special
    # case bolted on. `lock_acquire`/`lock_release` expose the guard itself, and
    # `lock_holder_exits` is the kernel releasing it when the holder's descriptor
    # closes -- the property that makes a crashed gateway leave no stale lock.
    events += [{"kind": "lock_acquire"}, {"kind": "lock_release"}]
    events += [{"kind": "lock_holder_exits"}, {"kind": "lock_holder_appears"}]
    return events


def _rollback_target(state, before):
    """The value a rollback inside this attempt puts back.

    A rollback runs in the same call that observed `before`, so it has both
    memories available. The persisted baseline wins: a retry or an adoption that
    observes `1` must still put back the value the *lineage* found, not the `1` the
    previous attempt left behind. Only a first write (no file yet) uses `before`,
    and there the two are equal by construction.
    """
    return state.baseline if state.baseline is not None else before


def _write_once(baseline, before):
    """First write wins: an adoption never overwrites the recorded baseline."""
    return baseline if baseline is not None else before


def _claim(value):
    """Who owns an `ip_forward` value that is not ours: nobody, or someone else."""
    return "external" if value == "1" else "none"


def _observed_claim(observed_table, forwarding):
    """Re-derive the ownership claim from one observation.

    `us` needs *both* halves of the evidence: a table this gateway owns **and** the
    value it wrote to justify it. A table we own with forwarding off is
    需恢复/nat_table_present_without_forwarding in `nat.rs`, not an ownership claim
    over a sysctl that is 0, and a sysctl of 1 without our table belongs to whoever
    else wrote it.
    """
    if observed_table == "owned" and forwarding == "1":
        return "us"
    return _claim(forwarding)


def _resources(state):
    """Resource claims and phase, excluding the cross-process guard."""
    return (state.phase, state.state_word, state.reason, state.nat, state.forwarding,
            state.forwarding_before, state.baseline, state.record_owner,
            state.forwarding_claim, state.bound, state.book, state.applies,
            state.removes, state.binds, state.unbinds)


def _effects(state):
    """Every field except the read/refusal counters: the resource claims + phase.

    The cross-process lock is part of it: a *phase* refusal must not change who
    holds the lease file either, so "refused means inert" covers the lock too. The
    persisted baseline is part of it as well: a call that is refused before it owns
    anything must not have written `<lease_path>.forwarding`.
    """
    return (state.phase, state.state_word, state.reason, state.nat, state.forwarding,
            state.forwarding_before, state.baseline, state.record_owner,
            state.forwarding_claim, state.bound, state.book, state.applies,
            state.removes, state.binds, state.unbinds, state.lock)


def _refused(state):
    """A call the phase guard turned away: only the refusal counter moves."""
    return _evolve(state, refusals=state.refusals + 1)


def _begin_start(state, load, acquire="ok"):
    """`start`'s entry: the phase guard and then the cross-process lock.

    `service.rs` runs these in that order and both before anything is owned: the
    phase check refuses a call that meets `Running`/`Starting`/`Stopping`, and
    only then does `acquire_lease_lock` try the `flock`. The lock is taken before
    the lease book, `nft` or a socket, so a refused start owns nothing at all --
    no lease read, no apply, no bind, no `ip_forward` write.
    """
    if load == "disabled":
        return state
    if state.phase in ("running", "starting", "stopping"):
        # already_started / already_starting / already_stopping: a second call
        # never applies NAT or binds twice, and one arriving inside another call's
        # window touches nothing at all.
        return _refused(state)
    if state.lock == "ours":
        # A guard parked by an earlier attempt that could not confirm its unwind is
        # *reused*: the owning service must not become a second gateway to its own
        # lease file, or a retry would be locked out by itself forever.
        acquired = _evolve(state, lock_acquires=state.lock_acquires + 1)
    else:
        if acquire == "held" or state.lock == "other":
            # Another open file description holds the `flock`: a second `loimi`
            # process, or a second `LanService` over the same lease file. Refused
            # with `lan_already_running` and zero side effects.
            return _evolve(state, lock_refusals=state.lock_refusals + 1,
                           lock="other", lock_refused=True)
        if acquire == "unopenable":
            # The lock file itself cannot be created or opened: `lease_lock`, which
            # is a different failure from a competing gateway.
            return _evolve(state, lock_refusals=state.lock_refusals + 1,
                           lock_refused=True)
        acquired = _evolve(state, lock="ours",
                           lock_acquires=state.lock_acquires + 1)
    return _evolve(acquired, phase="starting", state_word="需恢复",
                   reason="lan_starting", lock_refused=False)


def _finish_start(state, load, nat, bind, cleanup, record=None):
    """`start`'s critical section: book -> `nat.apply` -> bind, rollback on failure.

    The lock rule runs through every arm: the guard is *kept* exactly while this
    attempt may still own kernel state, and dropped the moment its unwind is
    confirmed. A corrupt book owns nothing yet, so the guard goes; `nat.apply`
    failing with a table still owned (`foreign` or an unconfirmed rollback) keeps
    it; a bind failure whose NAT rollback succeeded drops it.
    """
    if state.phase != "starting":
        return _refused(state)
    if load == "corrupt":
        # The book is refused before any NAT ownership or socket: nothing is owned,
        # so the guard is released and the next gateway may take the slice.
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="lease_corrupt", lock="free")
    if nat in FOREIGN_TABLES:
        # A table that is not ours is refused with zero mutation and nothing binds.
        # This covers both provenances: no identity of ours at all, and another
        # slice's CIDR on a table whose *chain* layout happens to be ours. Seeing
        # someone else's table also means our ownership of `ip_forward` is gone: a
        # claim of "us" cannot outlive the table that justified it. The guard is
        # released: a table we refused to touch is not one we may still own.
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="nat_foreign_table", nat=nat,
                       forwarding_claim=_claim(state.forwarding), lock="free")
    if nat.split(":")[0] in ("readback", "command"):
        # The apply rolled itself back: the table is deleted and the value read
        # before applying is rewritten, so forwarding ends at that value and the
        # claim on it is whoever held it before us. A completed rollback owns
        # nothing, so the guard is released.
        #
        # The value to put back is the *persisted* baseline when one exists: a retry
        # that observes `1` (left by the attempt this one is retrying) must still
        # restore the value the lineage found, not the inherited `1`. A first write
        # has no file yet, so there `before` and the baseline would be the same.
        restored = _rollback_target(state, nat.split(":")[1])
        # The rollback puts the value back, so a record this attempt created ends with
        # it; a record this attempt *inherited* from its own lineage stays, because the
        # debt it names may predate this attempt.
        kept = state.baseline
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="nat_readback", nat="absent",
                       forwarding=restored, baseline=kept,
                       record_owner="ours" if kept is not None else "absent",
                       forwarding_claim=_claim(restored), lock="free")
    if nat == FOREIGN_FORWARDING:
        # The abstract result of the ownership half: the namespace's forwarding record
        # belongs to another slice. `start` refuses with the same zero-side-effect
        # guarantee a foreign *table* gets -- no sysctl write, no baseline stored and no
        # `applied` record -- and the reason names it.
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason=FOREIGN_FORWARDING, nat=state.nat,
                       forwarding=state.forwarding, baseline=state.baseline,
                       forwarding_claim=_claim(state.forwarding))
    before = nat.split(":")[1]
    applied = state.applies + 1
    # The reservation step: the namespace record is claimed *before* the sysctl is
    # written, and only when nobody else owns it. A recorded pre-state of this slice
    # wins over the fresh observation (a retry after a failed attempt observes the `1`
    # that attempt wrote); a foreign, unreadable or pre-global record refuses the whole
    # start with zero sysctl writes, because restoring another slice's value is how a
    # live gateway's forwarding gets switched off.
    observed = state.record_owner if record is None else record
    if observed in FOREIGN_RECORDS:
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason=f"forwarding_{observed}", nat=state.nat,
                       forwarding=state.forwarding, baseline=state.baseline,
                       record_owner=observed,
                       forwarding_claim=_claim(state.forwarding))
    if bind == "bind_failed":
        if cleanup == "ok":
            # NAT is released before the failure is reported. The confirmed unwind
            # owns nothing, so the guard is released with it. The sysctl goes back
            # to the persisted baseline when there is one; the release does *not*
            # delete that file, because the table is what ended, not the lineage.
            restored = _rollback_target(state, before)
            kept = state.baseline
            return _evolve(state, phase="needs_recovery", state_word="需恢复",
                           reason="bind_failed_after_nat_rollback", nat="absent",
                           forwarding=restored, baseline=kept,
                           record_owner="ours" if kept is not None else "absent",
                           forwarding_claim=_claim(restored),
                           applies=applied, removes=state.removes + 1, lock="free")
        # The rollback itself failed: the table may still be owned, so the guard is
        # *kept* -- another gateway adopting and deleting that table is exactly the
        # failure the lock exists to prevent -- and the reason says so instead of
        # hiding it behind bind_failed.
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="bind_failed_and_nat_cleanup_failed", nat="owned",
                       forwarding="1", forwarding_claim="us", applies=applied,
                       lock="ours", record_owner="ours",
                       baseline=_write_once(state.baseline, before))
    # Running: the guard is parked before `Running` is published, so a reader never
    # sees a running slice whose lock this service does not hold.
    #
    # The baseline file is written by the *first* forwarding write only. A retry or
    # an adoption observes the `1` a previous attempt left behind, and recording
    # that `1` would make the release put back forwarding-enabled -- the exact
    # regression the durable baseline exists to prevent.
    return _evolve(state, phase="running", state_word="运行中", reason="lan_running",
                   nat="owned", forwarding="1", forwarding_before=before,
                   baseline=_write_once(state.baseline, before), record_owner="ours",
                   forwarding_claim="us", bound=True, book=True,
                   applies=applied, binds=state.binds + 1, lock="ours")


def _begin_stop(state):
    """`stop`'s entry: the guard is taken; sockets and NAT are still held.

    `service.rs` matches phase exactly here: `Running`, `NeedsRecovery` *and*
    `Starting` all move to `Stopping`, so a `stop` arriving while a `start` is
    in flight is accepted and finishes the half-owned resources rather than being
    turned away. Only `Stopping` is refused (`already_stopping`), because that
    call already owns the release.

    A `Stopped` slice that still owns its table is the exception to idempotence:
    the phase says stopped but the kernel says otherwise, so `stop` must actually
    run the release instead of returning "already stopped" over a live table. The
    *second* exception is the durable record: a table can be gone while the
    `ip_forward` this lineage enabled is still on, and only
    `<lease_path>.forwarding` says which value belongs back. Treating that as
    "already clean" leaves forwarding enabled with nobody's name on it, so a
    pending `forwarding_restore_pending()` is a residue too and enters the section.
    """
    if state.phase == "stopped":
        if state.nat == "owned":
            # Inherited ownership: the phase is stopped but a table is still ours.
            # Take the entry and let the section release it; a no-op here would
            # leave a masquerade rule forwarding traffic from a service that
            # reports it is 已停用.
            return _evolve(state, phase="stopping", state_word="需恢复",
                           reason="lan_stopping")
        if state.record_owner in FOREIGN_RECORDS:
            # A record another slice owns (or one this build cannot interpret) is not
            # a debt this stop may discharge: restoring it would write a value this
            # slice never observed, and deleting it would destroy the only evidence
            # its owner has. With no table of ours either, the stop is an observation
            # (the `state.nat == "owned"` branch above already took the other case,
            # where a table of ours is still a residue this slice must release).
            return state
        if state.baseline is not None:
            # Inherited *debt*: no table of ours, but the value this slice recorded is
            # still pending. The table's absence proves nothing about the sysctl, so
            # the release must run to put the value back and delete the record -- the
            # same section, minus the table delete.
            return _evolve(state, phase="stopping", state_word="需恢复",
                           reason="lan_stopping")
        # A stopped slice owns nothing, so a guard it still held cannot be
        # protecting anything: `stop` releases it instead of leaving the next
        # gateway outside a slice that is already its to take. Everything else is a
        # no-op (idempotent: no second unbind, no second nat remove).
        return _evolve(state, lock="free") if state.lock == "ours" else state
    if state.phase == "stopping":
        return _refused(state)
    return _evolve(state, phase="stopping", state_word="需恢复",
                   reason="lan_stopping")


def _finish_stop(state, unbind, remove):
    """`stop`'s critical section: unbind -> `nat.remove`, then release the rest.

    The release is keyed off **what this lineage recorded**, not off the phase:
    `remove` deletes the table when one is ours, and it restores `ip_forward` only
    when `<lease_path>.forwarding` records a value this gateway wrote -- then it
    deletes that file too. Both facts are durable, so a fresh process that adopts a
    dead predecessor's table finishes the debt the same way the dead one would
    have, while a process that never wrote the sysctl writes nothing at all.
    """
    if state.phase != "stopping":
        return _refused(state)
    nat, forwarding, claim = state.nat, state.forwarding, state.forwarding_claim
    removes = state.removes
    baseline = state.baseline
    owned_record = state.record_owner == "ours"
    # Only an owned record's value may be written back. A foreign record's value is
    # its owner's to restore, and doing it here is how a live gateway's forwarding is
    # switched off by a slice that never observed a pre-state.
    wrote_sysctl = False
    if remove == "ok":
        # The table first, then the sysctl: the recorded pre-state is only handed
        # back once nothing of ours is forwarding through it any more.
        if nat == "owned":
            removes += 1
            nat = "absent"
        wrote_sysctl = baseline is not None and owned_record
        if wrote_sysctl:
            # The recorded value goes back, and the record ends with the debt it
            # described. A value from a record this slice does **not** own is neither
            # written back nor deleted: it is its owner's evidence, and `remove` must
            # leave both alone.
            forwarding = baseline
            baseline = None
        # Deleting the table ends whatever claim `us` rested on. A value that is
        # still 1 afterwards belongs to whoever enabled it before us, so the claim is
        # re-derived from the value that remains -- never carried over.
        if wrote_sysctl or state.nat == "owned":
            claim = _claim(forwarding)
    # A `remove` that owns no table and holds no recorded baseline writes no
    # sysctl at all: `forwarding`, `claim` and the file stay untouched.
    released = _evolve(state, nat=nat, forwarding=forwarding, forwarding_claim=claim,
                       baseline=baseline, record_owner=(
                           "absent" if wrote_sysctl else state.record_owner),
                       removes=removes, bound=False, book=False,
                       unbinds=state.unbinds + 1)
    if unbind == "ok" and remove == "ok":
        # A confirmed stop releases everything it owned, including the
        # cross-process guard: the slice is now the next gateway's to take. A table
        # that was never ours is left where it is, so the landing state still has to
        # answer for what a reader can see -- `_settle_stopped` does that.
        return _evolve(_settle_stopped(released), lock="free")
    # A failure in either step is recovery, never 已停用 -- and the guard is
    # *kept*: whatever may still be owned is not handed to another gateway that
    # would adopt and delete it.
    return _evolve(released, phase="needs_recovery", state_word="需恢复",
                   reason="lan_stop_incomplete", lock="ours")


def lifecycle_oracle(state, item):
    """Declarative lifecycle rules; here the ordering *is* the contract."""
    kind = item["kind"]
    if kind == "restart":
        # A new process: every in-memory claim and transient observation is gone
        # (the guard, sockets, the book, `forwarding_before`, the counters). What
        # survives is exactly what is on disk -- the lease book, which the next
        # `start` re-reads, and `<lease_path>.forwarding`. The kernel state it
        # inherits is its payload, and it is *observed*, not claimed: an inherited
        # table with forwarding enabled is 需恢复, never 已停用.
        return _stopped_with_observed(nat=item["nat"], forwarding=item["forwarding"],
                                      baseline=state.baseline,
                                      record_owner=item.get("record",
                                                            state.record_owner))
    if kind == "external_forwarding":
        # A foreign sysctl write is recorded, never claimed, and moves no phase:
        # whoever enabled forwarding is not this gateway until an apply of ours
        # owns a table and writes the value itself.
        value = item["value"]
        return _evolve(state, forwarding=value, forwarding_claim=_claim(value))
    if kind == "status":
        # `status` is an *observation*: it records what it saw in `nat` and the
        # state word that observation justifies, and changes no resource claim.
        # `nat` is that observation field (`status_is_read_only` compares every
        # ownership field and deliberately leaves `nat` out).
        observed = item["observed"]
        reads = state.reads + 1
        # An observation that does not show our own table revokes the ownership
        # claim: `us` is only ever justified by a table this gateway owns. Recording
        # the observation without dropping the claim would leave the model holding
        # "we enabled forwarding" with no table behind it.
        claim = _observed_claim(observed, state.forwarding)
        if observed == "unreadable":
            # An unreadable sysctl or table is 需恢复/forwarding_unreadable; it is
            # never evidence that nothing is owned (nat.rs status table).
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="forwarding_unreadable", nat="unreadable")
        if observed == "owned" and state.phase == "stopped":
            # Our own table exists while this service reports 已停用: drift, and the
            # only honest word is 需恢复 (`NatStatus::status` decides ownership from
            # the chain itself, so this is not "someone else's table").
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="nat_drift: owned", nat="owned")
        if observed in FOREIGN_TABLES and state.phase == "stopped":
            # A table that is not ours -- another slice's CIDR, or an operator's --
            # still makes `NatStatus` 需恢复 (`nat_foreign_table_present`), because
            # it cannot prove the absence of a rule it did not write. The service
            # layer keeps that word under `Stopped` instead of collapsing it into
            # 已停用: the slice is not entitled to answer for a table it does not
            # own, and 已停用 would read as "nothing of Loimi is here".
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="nat_residual: nat_foreign_table_present",
                           nat=observed)
        if state.phase == "stopped" and state.baseline is not None:
            # The table is absent (or unreadable) but `<lease_path>.forwarding` still
            # records a value this lineage wrote and never put back. `NatStatus`
            # deliberately does not escalate a pending record -- it cannot tell a
            # dead predecessor's debt from a live gateway's -- so the service layer
            # decides it, and `forwarding_restore_pending()` is exactly that fact.
            # 已停用 here would hide the debt until some later release happened to
            # run; the honest word is 需恢复 with the pending record named.
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="nat_residual: forwarding_restore_pending",
                           nat=observed)
        if state.phase == "running" and observed == "owned" \
                and state.forwarding != "1":
            # `nat.rs`'s `(Some(_), _)` arm: our table is there but `ip_forward` is
            # not 1, so `NatStatus` is 需恢复/nat_table_present_without_forwarding and
            # the service layer re-words it as 需恢复/`nat_drift: <reason>`
            # (`service.rs`: `(Phase::Running, Some(observed)) if observed.state !=
            # "运行中"`). 运行中 here would be the one lie that matters -- it tells the
            # operator this gateway is forwarding while the sysctl says it is not.
            # The ownership claim dies with it too: `_observed_claim` needs both
            # halves of the evidence and the value half is missing.
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="nat_drift: nat_table_present_without_forwarding",
                           nat=observed, forwarding_claim=claim)
        if state.phase == "running" and observed != "owned":
            # Drift: a running service whose own table is gone is recovery, and the
            # reason names the observation. `ip_forward == 1` never proves ownership,
            # so the observed value replaces the claim in `nat` and the ownership
            # claim dies with the table that justified it.
            return _evolve(state, reads=reads, state_word="需恢复",
                           reason="nat_drift: " + observed, nat=observed,
                           forwarding_claim=claim)
        return _evolve(state, reads=reads, nat=observed, forwarding_claim=claim,
                       state_word=INTERNAL_STATE_WORDS[state.phase])
    if kind in ("lock_acquire", "lock_release", "lock_holder_appears",
                "lock_holder_exits"):
        # The lock seam itself. `ours` is this service's own guard: releasing it
        # frees the file, and re-acquiring while another description holds it is
        # the refusal. A holder exiting frees it without this service doing
        # anything -- the kernel dropping the lock with the descriptor.
        if kind == "lock_acquire":
            if state.lock != "free":
                return state  # already held (by us) or refused (by them)
            return _evolve(state, lock="ours")
        if kind == "lock_release":
            # `service.rs` releases the guard only on a confirmed stop or when the
            # slice is already stopped. A release while the slice may still own
            # kernel state is refused here rather than modelled as possible.
            if state.lock != "ours" or state.phase in ("running", "starting",
                                                       "stopping"):
                return state
            return _evolve(state, lock="free")
        if kind == "lock_holder_appears":
            return _evolve(state, lock="other") if state.lock == "free" else state
        # `lock_holder_exits`: the holder's descriptor closed, so the file is free.
        return _evolve(state, lock="free") if state.lock == "other" else state
    if kind == "start":
        # The whole call: entry, then the critical section, in one transition. A
        # refused entry must not go on to run the section, so the entry's decision
        # is what decides whether the section runs at all.
        entered = _begin_start(state, item["load"], item.get("acquire", "ok"))
        if entered.refusals != state.refusals or entered.lock_refusals \
                != state.lock_refusals or item["load"] == "disabled":
            # A refused entry (phase or lock) runs no critical section. The compare
            # is against *this* attempt's counters, so a stale flag from an earlier
            # refusal cannot suppress a start that legitimately takes the slice.
            return entered
        return _finish_start(entered, item["load"], item["nat"], item["bind"],
                             item["cleanup"], item.get("record"))
    if kind == "start_begin":
        return _begin_start(state, item["load"], item.get("acquire", "ok"))
    if kind == "start_finish":
        return _finish_start(state, item["load"], item["nat"], item["bind"],
                             item["cleanup"], item.get("record"))
    if kind == "stop":
        entered = _begin_stop(state)
        if entered.refusals != state.refusals:
            return entered
        if entered.phase != "stopping":
            return entered  # already stopped: idempotent, nothing released twice
        return _finish_stop(entered, item["unbind"], item["remove"])
    if kind == "stop_begin":
        return _begin_stop(state)
    if kind == "stop_finish":
        return _finish_stop(state, item["unbind"], item["remove"])
    return state


def lifecycle_step(state, item, mutants=()):
    """Imperative lifecycle executor, differentially checked against the oracle."""
    kind = item["kind"]
    if kind == "restart":
        inherited = _stopped_with_observed(nat=item["nat"],
                                           forwarding=item["forwarding"],
                                           baseline=state.baseline,
                                           record_owner=item.get("record",
                                                                 state.record_owner))
        if "restart-claims-stopped-while-owning" in mutants \
                and item["nat"] == "owned":
            # Reports 已停用 over a masquerade table this gateway still owns. The
            # leak is silent: the operator sees a clean stop, and the table keeps
            # forwarding traffic from a service that claims to be off.
            return _evolve(inherited, state_word="已停用", reason="lan_disabled")
        return inherited
    if kind == "external_forwarding":
        if "forwarding-claimed-without-table" in mutants and item["value"] == "1":
            # Claims a sysctl someone else wrote as if this gateway owned it.
            return _evolve(state, forwarding="1", forwarding_claim="us")
        value = item["value"]
        return _evolve(state, forwarding=value, forwarding_claim=_claim(value))
    if kind == "status":
        observed = item["observed"]
        if "status-writes-phase" in mutants and state.phase == "needs_recovery" \
                and observed == "owned":
            # A "helpful" status that repairs the phase it was only asked to observe.
            return _evolve(state, reads=state.reads + 1, phase="running",
                           state_word="运行中", reason="lan_running")
        if "status-claims-running-on-disabled" in mutants:
            word = "运行中" if observed == "owned" else INTERNAL_STATE_WORDS[state.phase]
            return _evolve(state, reads=state.reads + 1, state_word=word)
        if "stopped-owned-table-reported-stopped" in mutants \
                and state.phase == "stopped" and observed == "owned":
            # A status that trusts its own phase over the kernel: a stopped service
            # that still owns a masquerade table reports 已停用.
            return _evolve(state, reads=state.reads + 1, state_word="已停用",
                           nat=observed)
        claim = _observed_claim(observed, state.forwarding)
        if observed == "unreadable":
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="forwarding_unreadable", nat=observed)
        if observed == "owned" and state.phase == "stopped":
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="nat_drift: owned", nat=observed)
        if "stopped-foreign-table-reported-stopped" in mutants \
                and state.phase == "stopped" and observed in FOREIGN_TABLES:
            # The foreign half of `stopped-owned-table-reported-stopped`: a status
            # that only asks "is a table there?" reports 已停用 over another slice's
            # masquerading, or over an operator's rules it never wrote.
            return _evolve(state, reads=state.reads + 1, state_word="已停用",
                           nat=observed)
        if "same-cidr-sibling-reported-stopped" in mutants \
                and state.phase == "stopped" and observed == SAME_CIDR_FOREIGN:
            # The lease dimension of the same read: the sibling's rule names this
            # plan's subnet, so a status that recognises a table by its rule
            # content answers 已停用 over a live same-subnet gateway.
            return _evolve(state, reads=state.reads + 1, state_word="已停用",
                           nat=observed)
        if observed in FOREIGN_TABLES and state.phase == "stopped":
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="nat_residual: nat_foreign_table_present",
                           nat=observed)
        if "stopped-baseline-debt-reported-stopped" in mutants \
                and state.phase == "stopped" and state.baseline is not None:
            # A status that only looks at the table: the record of a value this
            # lineage wrote is still pending, but the phase says stopped and no
            # table is visible, so it answers 已停用 and the debt goes unreported.
            return _evolve(state, reads=state.reads + 1, state_word="已停用",
                           nat=observed)
        if state.phase == "stopped" and state.baseline is not None:
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="nat_residual: forwarding_restore_pending",
                           nat=observed)
        if state.phase == "running" and observed == "owned" \
                and state.forwarding != "1":
            # The `(Some(_), _)` arm of `NatController::status`, executed: a table of
            # ours with forwarding off is recovery, not `运行中`. Written out here as
            # well as in the oracle so the two stay independent write-ups of the same
            # Rust match arm rather than one shared helper.
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="nat_drift: nat_table_present_without_forwarding",
                           nat=observed, forwarding_claim=claim)
        if state.phase == "running" and observed != "owned":
            return _evolve(state, reads=state.reads + 1, state_word="需恢复",
                           reason="nat_drift: " + observed, nat=observed,
                           forwarding_claim=claim)
        return _evolve(state, reads=state.reads + 1, nat=observed,
                       forwarding_claim=claim,
                       state_word=INTERNAL_STATE_WORDS[state.phase])
    if kind in ("lock_acquire", "lock_release", "lock_holder_appears",
                "lock_holder_exits"):
        if "lock-coupling-ignored" in mutants and state.phase == "running" \
                and kind == "lock_release":
            # A "helpful" release that drops the guard while the slice still runs:
            # another gateway could now adopt and delete the live table.
            return _evolve(state, lock="free")
        if kind == "lock_acquire":
            if state.lock != "free":
                return state
            return _evolve(state, lock="ours")
        if kind == "lock_release":
            if state.lock != "ours" or state.phase in ("running", "starting",
                                                       "stopping"):
                return state
            return _evolve(state, lock="free")
        if kind == "lock_holder_appears":
            return _evolve(state, lock="other") if state.lock == "free" else state
        return _evolve(state, lock="free") if state.lock == "other" else state
    if kind in ("start", "start_begin"):
        load = item["load"]
        if load == "disabled":
            return state
        blocked = state.phase in ("running", "starting", "stopping")
        if "start-twice-second-apply" in mutants and state.phase == "running":
            # A "convenient" second start that re-applies NAT and re-binds while the
            # first instance is still running.
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           forwarding_claim="us", bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1)
        if blocked and "lifecycle-start-during-in-flight" not in mutants:
            # The guard is held by the running call: refuse without any effect.
            return _refused(state)
        # The lock gate, before anything is owned.
        acquire = item.get("acquire", "ok")
        if state.lock == "ours" and "lock-second-owner-adopted" not in mutants:
            # A parked guard is reused, never re-acquired and never refused -- and
            # the reused attempt clears the flag left by an earlier refusal.
            holder = _evolve(state, lock_acquires=state.lock_acquires + 1,
                             lock_refused=False)
        elif acquire == "held" or state.lock == "other" \
                or "lock-second-owner-adopted" in mutants:
            if "lock-second-owner-adopted" in mutants:
                # Takes the table anyway: adopts the holder's nftables table and
                # rewrites `ip_forward`, believing it is the only gateway.
                return _evolve(state, phase="running", state_word="运行中",
                               reason="lan_running", nat="owned", forwarding="1",
                               forwarding_claim="us", bound=True, book=True,
                               applies=state.applies + 1, binds=state.binds + 1,
                               lock="ours", lock_acquires=state.lock_acquires + 1)
            if "lock-refusal-records-side-effects" in mutants:
                # Refuses, but records the apply and forwarding write it never did:
                # a refused start that claims to have touched kernel state.
                return _evolve(state, lock="other",
                               lock_refusals=state.lock_refusals + 1,
                               lock_refused=True, nat="owned",
                               forwarding="1", forwarding_claim="us",
                               applies=state.applies + 1)
            return _evolve(state, lock="other", lock_refusals=state.lock_refusals + 1,
                           lock_refused=True)
        elif acquire == "unopenable":
            return _evolve(state, lock_refusals=state.lock_refusals + 1,
                           lock_refused=True)
        else:
            # A fresh acquisition clears the sticky refusal flag: `lock_refused`
            # describes the *last* attempt, and this one was not refused.
            holder = _evolve(state, lock="ours",
                             lock_acquires=state.lock_acquires + 1,
                             lock_refused=False)
        state = holder
        if kind == "start_begin":
            return _evolve(state, phase="starting", state_word="需恢复",
                           reason="lan_starting", lock_refused=False)
        if state.lock_refused and state.lock != "ours":
            # Refused by the lock for *this* attempt only; a cleared flag or a held
            # guard means the section runs.
            return state
        if "nat-after-bind" in mutants:
            # Creates sockets first and only then takes NAT ownership.
            if item["bind"] == "ok":
                return _evolve(state, phase="running", state_word="运行中",
                               reason="lan_running", bound=True, book=True,
                               binds=state.binds + 1)
            return _evolve(state, phase="needs_recovery", state_word="需恢复",
                           reason="bind_failed_after_nat_rollback")
        return _step_finish_start(_evolve(state, phase="starting"), load,
                                  item["nat"], item["bind"], item["cleanup"],
                                  mutants, item.get("record"))
    if kind == "start_finish":
        if state.phase != "starting" \
                and "lifecycle-start-during-in-flight" not in mutants:
            return _refused(state)
        return _step_finish_start(state if state.phase == "starting"
                                  else _evolve(state, phase="starting"),
                                  item["load"], item["nat"], item["bind"],
                                  item["cleanup"], mutants, item.get("record"))
    if kind in ("stop", "stop_begin", "stop_finish"):
        if kind == "stop_begin":
            if state.phase == "stopped" and state.nat != "owned" \
                    and state.record_owner in FOREIGN_RECORDS:
                # Mirror of the oracle's rule: with no table of ours and a record
                # another slice owns (or one this build cannot read), there is
                # nothing this stop may release. It stays an observation -- a guard
                # that protects nothing is dropped, and no section is entered.
                if state.lock == "ours" \
                        and "lock-kept-after-confirmed-unwind" not in mutants:
                    return _evolve(state, lock="free")
                return state
            if state.phase == "stopped" and state.nat != "owned" \
                    and state.baseline is None:
                # A stopped slice owns nothing -- no table and no pending record --
                # so a guard it still held protects nothing: release it (unless a
                # mutant refuses to).
                if state.lock == "ours" \
                        and "lock-kept-after-confirmed-unwind" not in mutants:
                    return _evolve(state, lock="free")
                return state
            if state.phase == "stopping" \
                    and "lifecycle-stop-during-in-flight" not in mutants:
                return _refused(state)
            return _evolve(state, phase="stopping", state_word="需恢复",
                           reason="lan_stopping")
        if kind == "stop_finish":
            if state.phase != "stopping" \
                    and "lifecycle-stop-during-in-flight" not in mutants:
                return _refused(state)
            return _step_finish_stop(state if state.phase == "stopping"
                                     else _evolve(state, phase="stopping"),
                                     item["unbind"], item["remove"], mutants)
        # The whole call in one transition.
        if state.phase == "stopped" and state.nat != "owned" \
                and state.record_owner in FOREIGN_RECORDS:
            # A stopped slice whose namespace record another slice owns (or that this
            # build cannot interpret) runs no release section: `_begin_stop` leaves it
            # in `stopped`, so the atomic `stop` shows no unbind and no remove --
            # discharging another slice's debt is how a live gateway's forwarding is
            # switched off. A guard that protects nothing is dropped, exactly as the
            # no-residue branch below does.
            if "stop-duplicate-effects" in mutants:
                return _evolve(state, unbinds=state.unbinds + 1,
                               removes=state.removes + 1)
            if state.lock == "ours" \
                    and "lock-kept-after-confirmed-unwind" not in mutants:
                return _evolve(state, lock="free")
            return state
        if state.phase == "stopped" and state.nat != "owned" \
                and state.baseline is None:
            if "stop-duplicate-effects" in mutants:
                # Releases NAT and increments the books a second time.
                return _evolve(state, unbinds=state.unbinds + 1,
                               removes=state.removes + 1)
            if state.lock == "ours" \
                    and "lock-kept-after-confirmed-unwind" not in mutants:
                return _evolve(state, lock="free")
            return state
        if state.phase == "stopping" \
                and "lifecycle-stop-during-in-flight" not in mutants:
            return _refused(state)
        return _step_finish_stop(_evolve(state, phase="stopping"), item["unbind"],
                                 item["remove"], mutants)
    return state


def _step_finish_start(state, load, nat, bind, cleanup, mutants, record=None):
    """Imperative critical section, mirroring `_finish_start`'s rules."""
    if load == "corrupt" and "start-ignores-book-failure" not in mutants:
        released = "ours" if "lock-kept-after-confirmed-unwind" in mutants else "free"
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="lease_corrupt", lock=released)
    if nat in FOREIGN_TABLES:
        if "foreign-table-adopted" in mutants:
            # Adopts someone else's table and even rewrites forwarding -- and, as an
            # adoption, records the `1` it observed as a baseline of its own.
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           forwarding_claim="us", bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1,
                           baseline="1")
        if "foreign-cidr-adopted" in mutants and nat == "foreign:other":
            # The narrower defect the CIDR dimension exists for: the table's chain
            # layout is ours (some *other* slice built it), so a shape-only ownership
            # test calls it adopted and the caller reports 运行中 over another
            # gateway's masquerading. Zero side effects is the whole contract here.
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           forwarding_claim="us", bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1,
                           baseline=_write_once(state.baseline, state.forwarding))
        if "foreign-lease-adopted" in mutants and nat == SAME_CIDR_FOREIGN:
            # The narrowest of the three, and the one no *rule*-shape test can see:
            # the table's masquerade rule names exactly this plan's `lan_cidr`,
            # because the sibling slice serves the same subnet from another lease
            # file. "A rule for my subnet is present" therefore says yes, the table
            # is adopted, and the caller reports 运行中 over a different gateway's
            # masquerading -- with the same subnet on both sides, so an operator
            # reading the rule sees nothing wrong. Only the lease field of the owner
            # identity separates the two slices.
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           forwarding_claim="us", bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1,
                           baseline=_write_once(state.baseline, state.forwarding))
        released = "ours" if "lock-kept-after-confirmed-unwind" in mutants else "free"
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="nat_foreign_table", nat=nat,
                       forwarding_claim=_claim(state.forwarding), lock=released)
    if nat.split(":")[0] in ("readback", "command"):
        if "nat-readback-failure-success" in mutants:
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           forwarding_claim="us", bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1)
        restored = nat.split(":")[1]
        if "baseline-restore-from-transient-observation" in mutants:
            # "Restores" the value it read at the top of *this* attempt, which is
            # the `1` the failed attempt before it left behind, instead of the
            # baseline the lineage recorded. The sysctl ends up enabled and nobody
            # remembers having enabled it.
            restored = nat.split(":")[1]
        elif state.baseline is not None:
            restored = state.baseline
        released = "ours" if "lock-kept-after-confirmed-unwind" in mutants else "free"
        kept = state.baseline
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="nat_readback", nat="absent",
                       forwarding=restored, baseline=kept,
                       record_owner="ours" if kept is not None else "absent",
                       forwarding_claim=_claim(restored),
                       lock=released)
    if nat == FOREIGN_FORWARDING:
        if "foreign-forwarding-adopted" in mutants:
            # The defect the netns-global record exists to prevent: a slice that does
            # not own the namespace's record adopts it, overwrites the owner's
            # pre-state with its own observation, and writes the sysctl. The owner's
            # eventual release then restores a value nobody observed, and this slice's
            # release switches off forwarding a live gateway is still using.
            return _evolve(state, phase="running", state_word="运行中",
                           reason="lan_running", nat="owned", forwarding="1",
                           baseline=nat.split(":")[1] if ":" in nat
                           else state.forwarding,
                           record_owner="ours", forwarding_claim="us",
                           bound=True, book=True,
                           applies=state.applies + 1, binds=state.binds + 1,
                           lock="ours")
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason=FOREIGN_FORWARDING, nat=state.nat,
                       forwarding=state.forwarding, baseline=state.baseline,
                       forwarding_claim=_claim(state.forwarding))
    before = nat.split(":")[1]
    applied = state.applies + 1
    # The reservation step: the namespace record is claimed *before* the sysctl is
    # written, and only when nobody else owns it. A recorded pre-state of this slice
    # wins over the fresh observation (a retry after a failed attempt observes the `1`
    # that attempt wrote); a foreign, unreadable or pre-global record refuses the whole
    # start with zero sysctl writes, because restoring another slice's value is how a
    # live gateway's forwarding gets switched off.
    observed = state.record_owner if record is None else record
    if observed in FOREIGN_RECORDS:
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason=f"forwarding_{observed}", nat=state.nat,
                       forwarding=state.forwarding, baseline=state.baseline,
                       record_owner=observed,
                       forwarding_claim=_claim(state.forwarding))
    if bind == "bind_failed":
        if cleanup == "ok" and "bind-failure-keeps-nat" not in mutants:
            # NAT is released before the failure is reported; a confirmed unwind
            # owns nothing, so the guard goes with it. The sysctl returns to the
            # durable baseline when the lineage has one.
            restored = (state.baseline
                        if "baseline-restore-from-transient-observation"
                        not in mutants and state.baseline is not None
                        else before)
            released = "ours" if "lock-kept-after-confirmed-unwind" in mutants else "free"
            return _evolve(state, phase="needs_recovery", state_word="需恢复",
                           reason="bind_failed_after_nat_rollback", nat="absent",
                           forwarding=restored, baseline=state.baseline,
                           record_owner=("ours" if state.baseline is not None
                                         else "absent"),
                           forwarding_claim=_claim(restored),
                           applies=applied, removes=state.removes + 1,
                           lock=released)
        if cleanup == "ok":
            # Claims the rollback happened, but leaves the table owned.
            return _evolve(state, phase="needs_recovery", state_word="需恢复",
                           reason="bind_failed_after_nat_rollback", nat=state.nat,
                           forwarding=state.forwarding,
                           forwarding_claim=state.forwarding_claim, applies=applied)
        if "bind-failure-cleanup-hidden" in mutants:
            # Reports a plain bind_failed as if the table were already gone, and
            # silently drops the ownership claim with it.
            return _evolve(state, phase="needs_recovery", state_word="需恢复",
                           reason="bind_failed", nat="absent",
                           forwarding=before, forwarding_claim=_claim(before),
                           applies=applied)
        # The rollback itself failed: the table may still be owned and the reason
        # says so instead of hiding it behind bind_failed. The baseline file was
        # already written before the first mutation, so it stays.
        return _evolve(state, phase="needs_recovery", state_word="需恢复",
                       reason="bind_failed_and_nat_cleanup_failed", nat="owned",
                       forwarding="1", forwarding_claim="us", applies=applied,
                       record_owner="ours",
                       baseline=(state.baseline
                                 if state.baseline is not None else before))
    held = "free" if "lock-released-while-owning" in mutants else "ours"
    if "lock-not-reused-by-retry" in mutants and state.lock_acquires > 0:
        # Refuses to reuse its own parked guard: a retry would see `other` and be
        # locked out of its own slice forever.
        held = "other"
    if "baseline-overwritten-by-adoption" in mutants:
        # Overwrites the recorded baseline with the value this attempt observed:
        # after one retry the file says `1`, and the eventual release enables
        # forwarding instead of restoring what the lineage found.
        recorded = before
    else:
        recorded = state.baseline if state.baseline is not None else before
    return _evolve(state, phase="running", state_word="运行中", reason="lan_running",
                   nat="owned", forwarding="1", forwarding_before=before,
                   baseline=recorded, record_owner="ours", forwarding_claim="us",
                   bound=True, book=True,
                   applies=applied, binds=state.binds + 1, lock=held)


def _step_finish_stop(state, unbind, remove, mutants):
    """Imperative critical section, mirroring `_finish_stop`'s rules."""
    if "stop-skips-nat-release" in mutants:
        remove = "skipped"
    nat, forwarding, claim = state.nat, state.forwarding, state.forwarding_claim
    removes = state.removes
    baseline = state.baseline
    if "inherited-table-not-released-by-stop" in mutants and nat == "owned":
        # Treats the inherited ownership as already released because the phase was
        # stopped: the table and the sysctl stay, and the service reports 已停用.
        return _evolve(state, phase="stopped", state_word="已停用",
                       reason="lan_stopped", nat=nat, bound=False, book=False,
                       unbinds=state.unbinds + 1, lock="free")
    if "inherited-baseline-not-released-by-stop" in mutants \
            and nat != "owned" and baseline is not None:
        # M9: the table is already gone, so the phase says stopped and this stop
        # answers "already clean" -- the recorded baseline is never written back and
        # never deleted, and the `ip_forward` this lineage enabled stays on with
        # nobody's name on it.
        return _evolve(state, phase="stopped", state_word="已停用",
                       reason="lan_stopped", bound=False, book=False,
                       unbinds=state.unbinds + 1, lock="free")
    # `stop-rewrites-forwarding-not-owned` releases the sysctl even when nothing of
    # ours was recorded: it writes back a value it never set.
    rewrite_unowned = "stop-rewrites-forwarding-not-owned" in mutants
    if "baseline-released-without-table" in mutants and baseline is not None \
            and state.nat != "owned" and remove == "ok":
        # Clears the record of "we wrote this sysctl" without putting the value back:
        # the table is already gone, so nothing looks wrong, and the debt the file
        # existed to remember becomes invisible to every later gateway.
        return _evolve(state, baseline=None, removes=removes, bound=False, book=False,
                       unbinds=state.unbinds + 1, phase="stopped",
                       state_word="已停用", reason="lan_stopped", lock="free")
    if "cross-slice-stop-deletes-table" in mutants \
            and remove == "ok" and state.nat in FOREIGN_TABLES:
        # The cross-slice defect the CIDR identity exists to prevent: the table's
        # chain layout is ours, so a shape-only delete test believes it is ours and
        # deletes another gateway's masquerading. The victim keeps reporting 运行中
        # with no table behind it.
        return _evolve(state, nat="absent", removes=state.removes + 1,
                       bound=False, book=False, unbinds=state.unbinds + 1,
                       phase="stopped", state_word="已停用", reason="lan_stopped",
                       lock="free")
    if "same-cidr-stop-deletes-table" in mutants \
            and remove == "ok" and state.nat == SAME_CIDR_FOREIGN:
        # The same deletion, decided by the *rule* instead of the identity: the
        # rule in the sibling's table names this plan's own `lan_cidr`, so a
        # rule-shape delete believes the table is ours and deletes a live
        # same-subnet gateway's masquerading. The victim keeps reporting 运行中 with
        # no table behind it, and -- unlike the CIDR case -- nothing in the rule
        # text distinguishes the two slices, so only the lease field does.
        return _evolve(state, nat="absent", removes=state.removes + 1,
                       bound=False, book=False, unbinds=state.unbinds + 1,
                       phase="stopped", state_word="已停用", reason="lan_stopped",
                       lock="free")
    owned_record = state.record_owner == "ours"
    # Only the record's owner may write its value back. The mutant
    # `stop-rewrites-forwarding-not-owned` is exactly the defect of not asking: a
    # slice with no record of its own "restores" `0`, switching off forwarding another
    # slice owns and is still using.
    wrote_sysctl = False
    if remove == "ok":
        if nat == "owned":
            removes += 1
            nat = "absent"
        wrote_sysctl = (baseline is not None and owned_record) \
            or (rewrite_unowned and state.phase != "stopped")
        if wrote_sysctl:
            if "baseline-restore-from-transient-observation" in mutants:
                forwarding = state.forwarding_before or "0"
            else:
                forwarding = baseline if baseline is not None else "0"
            if "baseline-kept-after-release" not in mutants:
                # Deleting the table ends the debt the file recorded: a later
                # gateway must not restore a value from a lineage it did not
                # continue. The mutant keeps the file, and the next release reads a
                # baseline that no longer belongs to anything.
                baseline = None
        if wrote_sysctl or state.nat == "owned":
            claim = _claim(forwarding)
    released = _evolve(state, nat=nat, forwarding=forwarding, forwarding_claim=claim,
                       baseline=baseline, record_owner=(
                           "absent" if wrote_sysctl else state.record_owner),
                       removes=removes, bound=False, book=False,
                       unbinds=state.unbinds + 1)
    stopped = unbind == "ok" and remove == "ok"
    if not stopped and "stop-claims-stopped-while-owning" in mutants:
        stopped = True
    if stopped:
        # A confirmed stop finishes everything it owned, so the guard goes. What the
        # slice *says* afterwards still follows the kernel: a table that was never
        # ours is left in place, and a stopped slice may not answer 已停用 over it.
        held = "ours" if "lock-kept-after-confirmed-unwind" in mutants else "free"
        return _evolve(_settle_stopped(released), lock=held)
    # `stop_incomplete` keeps the guard: whatever may still be owned is not handed
    # to another gateway. A mutant drops it anyway.
    held = "free" if "lock-released-while-owning" in mutants else "ours"
    return _evolve(released, phase="needs_recovery", state_word="需恢复",
                   reason="lan_stop_incomplete", lock=held)


def _status_rules(before, item, after):
    """`status` is a pure observation: unchanged claims, justified state word.

    `nat` is the observation field and is expected to move -- that is what a read
    produces. `forwarding_claim` follows it: `us` is only justified by an observed
    table of ours, so a read that cannot see one drops the claim instead of letting
    the model keep "we enabled forwarding" with nothing behind it.
    """
    failures = []
    if item["observed"] == "unreadable":
        # An unreadable observation is 需恢复; it never relaxes into 已停用/运行中, and
        # the reason names it (forwarding_unreadable or nat_drift: unreadable).
        if after.state_word != "需恢复" or "unreadable" not in after.reason:
            failures.append("unreadable_observation_is_recovery")
    owned = (after.phase, after.forwarding, after.bound,
             after.book, after.applies, after.removes, after.binds, after.unbinds,
             after.baseline)
    seen = (before.phase, before.forwarding, before.bound,
            before.book, before.applies, before.removes, before.binds, before.unbinds,
            before.baseline)
    if owned != seen:
        failures.append("status_is_read_only")
    if after.state_word == "运行中" and (after.phase != "running"
                                         or item["observed"] != "owned"):
        failures.append("status_never_claims_running_without_an_owned_table")
    if after.state_word == "运行中" and before.forwarding != "1":
        # The divergence the test review found: the model's `running` branch used to
        # ask only `observed != "owned"`, so `running + nat=owned + ip_forward=0`
        # answered 运行中/lan_running while `NatController::status`'s `(Some(_), _)`
        # arm answers 需恢复/nat_table_present_without_forwarding (and
        # `service.rs::status` re-words that to 需恢复/`nat_drift: …`). The state set
        # is reachable -- 106 states in the current space -- so this was a live
        # false negative, not a theoretical one. Stated over the *observed* value,
        # not over a helper, so it fires for any executor that forgets the arm.
        failures.append("running_without_enabled_forwarding_is_recovery")
    if item["observed"] == "owned" and after.state_word == "已停用":
        # `NatStatus::status` decides ownership from the chain itself, so a stopped
        # service that observes its own table is not entitled to 已停用.
        failures.append("status_never_claims_stopped_while_owning")
    if after.phase == "stopped" and after.nat == "owned" \
            and after.state_word != "需恢复":
        failures.append("stopped_owned_table_is_recovery")
    if after.phase == "stopped" and after.baseline is not None \
            and after.state_word != "需恢复":
        # The record is a residue in its own right: the table can be gone while the
        # `ip_forward` this lineage enabled is still on, and only the file says which
        # value belongs back. 已停用 would hide a debt the status just observed.
        failures.append("stopped_baseline_debt_is_recovery")
    return failures


def _restart_rules(before, item, after):
    """A fresh process inherits durable facts and may not claim them as its own.

    Only the durable state survives: the lease book (re-read by the next `start`)
    and `<lease_path>.forwarding` (`baseline`). Everything else -- phase, sockets,
    book ownership, the guard, `forwarding_before`, the counters -- belongs to the
    dead process and is reset. What the kernel shows is then an *observation*, and
    the rule is the one from `nat.rs`: an inherited table we cannot disclaim is
    需恢复, never 已停用.
    """
    failures = []
    if after.baseline != before.baseline:
        # The record is a file, so a process restart cannot change it.
        failures.append("baseline_not_overwritten_by_adoption")
    if after.nat == "owned" and after.state_word != "需恢复":
        # B3/M7 and the design table: the chain proves ownership, so a stopped
        # service that observes it must report recovery (the `stop` that follows is
        # what actually releases it).
        failures.append("stopped_owned_table_is_recovery")
    if after.nat in FOREIGN_TABLES and after.state_word != "需恢复":
        # The foreign half of the same table rule, and the one a *restart* is most
        # likely to meet: another slice's CIDR (or an operator's table) is on the
        # host, so a fresh process may not report 已停用 as if nothing of Loimi were
        # there. It also may not claim the table as ours -- `_stopped_with_observed`
        # never returns 已停用 or an ownership claim for it.
        failures.append("stopped_foreign_table_is_recovery")
    if after.bound or after.book:
        failures.append("stopped_holds_no_sockets_or_book")
    if after.phase != "stopped":
        # A restart lands in the standing phase; it is not a start.
        failures.append("start_never_ends_in_stopped")
    if after.forwarding_claim == "us":
        # The dead process's claim does not survive it: claiming `us` here would make
        # the next release write a sysctl this process never touched.
        failures.append("forwarding_is_claimed_only_with_the_owned_table")
    if after.baseline is not None and after.state_word != "需恢复":
        # The durable record is a debt a fresh process inherits, and it is *the*
        # residue the table's absence hides (`forwarding_restore_pending`). A restart
        # that keeps the file but reports 已停用 would hide the very thing a `stop`
        # has to finish.
        failures.append("stopped_baseline_debt_is_recovery")
    return failures


LIFECYCLE_INVARIANTS = (
    "nat_is_owned_before_any_bind",
    "bind_failure_releases_the_owned_table",
    "bind_failure_cleanup_failure_is_named",
    "start_never_ends_in_stopped",
    "corrupt_book_stops_the_start_before_nat",
    "nat_readback_failure_is_rolled_back",
    "unreadable_observation_is_recovery",
    "foreign_table_is_never_adopted_or_deleted",
    # ownership is the CIDR identity, not the chain shape: a table belonging to
    # another slice is refused exactly like an operator's table, and a stop that
    # meets one deletes nothing
    "cross_slice_stop_never_deletes_foreign_table",
    # the lease dimension of the same identity: one subnet, two lease files, so the
    # rule text is identical on both sides and only the lease field separates them
    "cross_slice_same_cidr_stop_never_deletes_foreign_table",
    "cross_slice_same_cidr_stop_is_never_stopped",
    # a table that is not ours is a residue too: the slimmer sibling of
    # `stopped_owned_table_is_recovery`, and the one a stopped *slice from another
    # CIDR* appears as
    "stopped_foreign_table_is_recovery",
    "running_requires_owned_nat_sockets_and_book",
    "start_twice_is_a_no_op",
    "stop_releases_sockets_book_and_nat",
    "duplicate_stop_has_no_effects",
    "stop_incomplete_is_recovery_never_stopped",
    # an inherited table is the one thing "stopped" does not mean "owns nothing"
    "stopped_owned_table_is_recovery",
    # and a pending `<lease_path>.forwarding` record is the second such thing
    "stopped_baseline_debt_is_recovery",
    "stopped_holds_no_sockets_or_book",
    "status_never_claims_stopped_while_owning",
    "status_is_read_only",
    "status_never_claims_running_without_an_owned_table",
    # the Rust `(Some(_), _)` arm: a table of ours with `ip_forward` off is
    # `需恢复/nat_table_present_without_forwarding`, never `运行中`
    "running_without_enabled_forwarding_is_recovery",
    # concurrency: the phase guard spans a call's whole critical section
    "in_flight_calls_are_refused_without_effects",
    "in_flight_is_never_reported_running",
    "start_entry_owns_nothing_yet",
    "stop_entry_releases_nothing_yet",
    # sysctl ownership is not the same thing as forwarding being enabled
    "remove_never_writes_an_unowned_forwarding",
    "remove_restores_persisted_baseline",
    "baseline_not_overwritten_by_adoption",
    "baseline_deleted_when_ownership_ends",
    "baseline_deleted_only_with_a_restore",
    "forwarding_is_claimed_only_with_the_owned_table",
    "external_forwarding_is_never_claimed_as_ours",
    # cross-process lock: one gateway serves one lease file
    "second_owner_refused",
    "refused_start_owns_nothing",
    "lock_follows_possession",
    "confirmed_stop_releases_the_lock",
    "incomplete_stop_keeps_the_lock",
    "running_holds_the_lock",
    "retry_reuses_a_parked_guard",
    "lock_acquisition_precedes_ownership",
)


def lifecycle_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive).

    An event that the contract declares inert is exempt: a `start` on a disabled
    slice and a second `start` while running touch no resource, so applying
    "bind/apply must have happened" rules to them would be a false positive.
    """
    failures = []
    kind = item["kind"]
    if kind in ("lock_acquire", "lock_release", "lock_holder_appears",
                "lock_holder_exits"):
        # A pure lock-seam event moves the guard and nothing else; the ownership
        # rules below describe resource transitions and would be false here.
        return failures
    lock_refused = after.lock_refusals > before.lock_refusals
    if after.refusals > before.refusals:
        # A refused call is defined by exactly one thing: the refusal counter moved
        # and nothing else did. Every rule below talks about a call that ran, so
        # applying them here would demand effects a refusal must not have.
        if _effects(after) != _effects(before) or after.refusals != before.refusals + 1:
            failures.append("in_flight_calls_are_refused_without_effects")
        return failures
    if kind == "status":
        # `status` observes and nothing else. `nat` is the observation field, so it
        # may change (that is the point); every *claim* must not, and the state word
        # must be justified by what was observed. Returning here keeps the
        # ownership/ordering rules below from being applied to a pure read.
        return _status_rules(before, item, after)
    if kind == "restart":
        # A new process starts from a blank per-process slate: its counters reset and
        # every in-memory claim is gone. The rules below describe calls on a live
        # service, so only the inherited-ownership rules apply.
        return _restart_rules(before, item, after)
    start_kind = kind in ("start", "start_begin", "start_finish")
    stop_kind = kind in ("stop", "stop_begin", "stop_finish")
    in_flight_before = before.phase in ("starting", "stopping")
    inert_start = start_kind and (item["load"] == "disabled"
                                  or lock_refused
                                  or before.phase in ("running", "starting",
                                                      "stopping"))
    # The critical section an event actually runs, for the ordering rules: a
    # `start_finish` runs the same body as the atomic `start`.
    applies_nat = (kind == "start" or kind == "start_finish") and not inert_start
    # A start refused by the namespace's forwarding record never reaches the NAT or
    # bind seams at all (`NatController::apply` reserves the record before it writes
    # the sysctl, and the reservation happens after the table decision but before any
    # mutation), so it owns nothing and the ordering/rollback rules below -- which
    # describe a call that *ran* those seams -- must not be applied to it. The
    # refusal has its own rule (`refused_start_owns_nothing` covers the lock; the
    # record case is pinned by `foreign_record_is_never_adopted`).
    record_refused = (start_kind
                      and (item.get("record") or before.record_owner) in FOREIGN_RECORDS
                      and before.phase not in ("running", "starting", "stopping"))
    if record_refused:
        applies_nat = False
    if after.bound and not before.bound:
        # The ordering contract: sockets bind only after NAT ownership exists, and
        # both happen in the very same transition.
        if after.nat != "owned" or after.applies <= before.applies:
            failures.append("nat_is_owned_before_any_bind")
    if applies_nat and item["bind"] == "bind_failed" \
            and item["nat"] in ("ok:0", "ok:1") and item["load"] != "corrupt":
        if item["cleanup"] == "ok" and after.nat == "owned":
            failures.append("bind_failure_releases_the_owned_table")
        if item["cleanup"] == "fail":
            if after.state_word != "需恢复" or "nat_cleanup_failed" not in after.reason:
                failures.append("bind_failure_cleanup_failure_is_named")
            if after.nat == "absent":
                failures.append("bind_failure_cleanup_failure_is_named")
    if applies_nat and after.phase == "stopped" and before.phase == "stopped" \
            and not lock_refused:
        failures.append("start_never_ends_in_stopped")
    if applies_nat and item["load"] == "corrupt":
        if after.applies != before.applies or after.binds != before.binds:
            failures.append("corrupt_book_stops_the_start_before_nat")
        if after.nat != before.nat:
            failures.append("corrupt_book_stops_the_start_before_nat")
    if applies_nat and item["load"] != "corrupt" \
            and item["nat"] in ("readback", "command"):
        if after.nat == "owned" or (after.forwarding == "1"
                                    and before.forwarding_before != "1"):
            failures.append("nat_readback_failure_is_rolled_back")
    if applies_nat and item["load"] != "corrupt" and item["nat"] in FOREIGN_TABLES:
        # A start that observes someone else's table must leave it alone: no
        # adoption, no delete, no forwarding write, no baseline recorded. Both
        # provenances count -- a table with no identity of ours and a table carrying
        # *another slice's* CIDR -- because the second one is exactly what a
        # chain-shape-only ownership test would adopt. A later retry after the table
        # is gone (or ours) is a new observation, not adoption.
        if after.nat != item["nat"] or after.removes != before.removes \
                or after.forwarding != before.forwarding \
                or after.applies != before.applies \
                or after.baseline != before.baseline \
                or after.binds != before.binds or after.bound or after.book:
            failures.append("foreign_table_is_never_adopted_or_deleted")
    if kind in ("stop", "stop_finish") and before.nat in FOREIGN_TABLES:
        # The delete half of the same refusal: a stop that meets a table it does not
        # own -- any remove outcome, confirmed or refused -- deletes nothing and
        # keeps naming it. This is the cross-slice case the CIDR dimension exists
        # for: two gateways with different `lease_path` (and so different
        # `lan_cidr`) share one `ip loimi`, and the second one's `remove` must not
        # end the first one's masquerading just because the *chain layout* is ours.
        # A confirmed delete of a table we do not own is a contradiction (the
        # `cross-slice-stop-deletes-table` mutant writes `nat="absent"` and bumps
        # `removes` together), so either move alone is a failure.
        if after.removes != before.removes or after.nat != before.nat:
            failures.append("cross_slice_stop_never_deletes_foreign_table")
    if kind in ("stop", "stop_finish") and before.nat == SAME_CIDR_FOREIGN:
        # The lease dimension, checked where it is *not* implied by the CIDR rule
        # above. The sibling slice serves the same subnet from another lease file, so
        # the rule in its table is textually identical to ours and the *only* correct
        # reason to refuse it is the owner identity's lease field. A stop that
        # answers 已停用, reports a second slice's subnet as the reason, or deletes
        # the table would each be a different way of trusting the rule over the
        # identity -- so all three are failures here, on every remove outcome.
        deleted = after.removes != before.removes or after.nat != before.nat
        if deleted:
            failures.append("cross_slice_same_cidr_stop_never_deletes_foreign_table")
        if after.state_word == "已停用":
            failures.append("cross_slice_same_cidr_stop_is_never_stopped")
    if after.phase == "running" and before.phase != "running" \
            and after.applies > before.applies:
        # The transition that *establishes* running must own a table, a socket and a
        # book. A state that is already running and merely observes a foreign table
        # (`nat` is the observation field) is drift, covered by its own rule.
        if not (after.nat == "owned" and after.bound and after.book):
            failures.append("running_requires_owned_nat_sockets_and_book")
    if start_kind and before.phase == "running" and _effects(after) != _effects(before):
        failures.append("start_twice_is_a_no_op")
    if kind in ("stop", "stop_finish") and before.phase != "stopped":
        # A released stop holds nothing: `stop_begin` is exempt because taking the
        # guard is exactly the point at which the release has not happened yet.
        if after.book:
            failures.append("stop_releases_sockets_book_and_nat")
        if after.bound:
            failures.append("stop_releases_sockets_book_and_nat")
        if before.nat == "owned" and item["remove"] == "ok" and after.nat != "absent":
            failures.append("stop_releases_sockets_book_and_nat")
    if kind in ("stop", "stop_begin") and before.phase == "stopped" \
            and before.nat != "owned" and before.baseline is None \
            and _resources(after) != _resources(before):
        # A redundant stop touches no resource. Two deliberate exceptions: a stopped
        # slice that still owns its table must run the release, and one that still
        # owes a recorded baseline must run the (sysctl-only) part of it -- in both
        # cases the stop is a real section, not a duplicate. Dropping a leftover
        # guard on an already-stopped slice is the other permitted difference
        # (`service.rs` calls `release_lock` there), so the guard is excluded from
        # this compare.
        failures.append("duplicate_stop_has_no_effects")
    if kind == "stop_finish" and before.phase != "stopped" \
            and (item["unbind"] != "ok" or item["remove"] != "ok"):
        if after.phase != "needs_recovery":
            failures.append("stop_incomplete_is_recovery_never_stopped")
    if kind == "status" and item["observed"] == "unreadable" \
            and after.state_word != "需恢复":
        # An unreadable observation is 需恢复; it never relaxes into 已停用/运行中.
        failures.append("unreadable_observation_is_recovery")
    if kind == "status" and item["observed"] == "unreadable" \
            and "unreadable" not in after.reason:
        # Either `forwarding_unreadable` (standing) or `nat_drift: unreadable`
        # (under a running service) is acceptable; claiming anything else is not.
        failures.append("unreadable_observation_is_recovery")
    if after.phase == "stopped":
        # A stopped service binds no socket and holds no book: those are per-process
        # resources and a stopped phase means this process released them. The
        # *table* is deliberately not in this rule -- a stopped slice can still own
        # an inherited one (see `stopped_owned_table_is_recovery`).
        if after.bound or after.book:
            failures.append("stopped_holds_no_sockets_or_book")
    if after.phase == "stopped" and after.nat == "owned" \
            and after.state_word != "需恢复":
        # B3: a stop that still owns the table is recovery, never 已停用, and an
        # inherited table observed by a fresh process is recovery too. Reporting
        # 已停用 over a live masquerade rule is the lie this rule forbids; the
        # `restart-claims-stopped-while-owning` mutant is its witness.
        failures.append("stopped_owned_table_is_recovery")
    if after.phase == "stopped" and after.nat == "owned" and after.reason == "lan_stopped":
        # A confirmed stop cannot leave the table behind and still name itself
        # "stopped" (`stop` releases what it owns).
        failures.append("stopped_owned_table_is_recovery")
    if after.phase == "stopped" and after.nat in FOREIGN_TABLES \
            and after.state_word != "需恢复":
        # The third residue, and the one this slice least controls: a table another
        # slice (or an operator) built. `NatStatus` reports 需恢复 for it because it
        # cannot prove a rule it did not write is absent, so a `Stopped` phase may
        # not collapse that into 已停用 -- the slice would be answering for a table
        # it does not own. `stopped-foreign-table-reported-stopped` is the witness.
        failures.append("stopped_foreign_table_is_recovery")
    if after.phase == "stopped" and after.baseline is not None \
            and after.state_word != "需恢复":
        # M9: the durable record is the residue the table's absence hides. A stopped
        # slice that still owes `<lease_path>.forwarding` reports 已停用 and the debt
        # becomes invisible until some release happens to run -- the exact lie the
        # table rule forbids, one layer quieter. Reached from the standing state
        # (`restart`/`lifecycle_initial`), from `status`, and from the two mutants
        # that trust the phase over the record.
        failures.append("stopped_baseline_debt_is_recovery")
    if kind == "status" and item["observed"] == "owned" \
            and after.state_word == "已停用":
        # `NatStatus::status` reports `owned` from the chain itself, so a stopped
        # service that observes its own table is not entitled to 已停用.
        failures.append("status_never_claims_stopped_while_owning")
    # --- cross-process lock -------------------------------------------------
    # A refusal from the lock is `lan_already_running`: the competing gateway owns
    # the durable state, so this attempt must have touched *nothing* -- no lease
    # read, no `nft`, no bind, no `ip_forward` write, and it must not have taken
    # the guard either. That is the whole of the refusal contract, so the
    # ownership rules below do not apply to it.
    if lock_refused and start_kind:
        if (after.nat, after.forwarding, after.forwarding_claim, after.applies,
                after.binds, after.bound, after.book, after.removes) \
                != (before.nat, before.forwarding, before.forwarding_claim,
                    before.applies, before.binds, before.bound, before.book,
                    before.removes):
            failures.append("refused_start_owns_nothing")
        if before.lock == "other" and after.lock != "other":
            # The refused attempt must not seize (or free) a guard that belongs to
            # whoever holds it.
            failures.append("second_owner_refused")
        if after.lock == "ours" and before.lock != "ours":
            failures.append("second_owner_refused")
        return failures
    # A stop runs its release section only when it was not a redundant stop on an
    # already-stopped slice and was not refused by the in-flight guard.
    during_own_stop = kind in ("stop", "stop_finish") \
        and before.phase != "stopped"
    # Owning kernel state and holding the guard are the same question *across a
    # stop*: a stop that could not confirm its release keeps the guard, and one
    # that did frees it. The lock seam events are exempt because they move the
    # guard and nothing else by definition.
    if kind in ("stop", "stop_finish") and after.nat == "owned" \
            and after.phase == "needs_recovery" and after.lock != "ours":
        failures.append("lock_follows_possession")
    if after.phase == "running" and after.lock != "ours":
        failures.append("running_holds_the_lock")
    if kind == "stop_finish" and after.phase == "needs_recovery" \
            and after.lock != "ours" and before.lock == "ours":
        failures.append("incomplete_stop_keeps_the_lock")
    if kind in ("stop", "stop_finish") and after.phase == "stopped" \
            and before.lock == "ours" and during_own_stop \
            and after.lock != "free":
        # Only a guard this service held may (and must) be released by its own
        # confirmed stop; a guard belonging to another description is not ours.
        failures.append("confirmed_stop_releases_the_lock")
    # A start that reused a parked guard is *this* service taking the slice again;
    # it must never be refused as a second owner of its own lease file.
    if start_kind and before.lock == "ours" and not lock_refused \
            and before.phase in ("stopped", "needs_recovery") \
            and item["load"] != "disabled" \
            and after.phase == "starting" and after.lock != "ours":
        failures.append("retry_reuses_a_parked_guard")
    # The lock is taken before anything is owned: no transition may acquire it and
    # also leave a resource owned by this same transition unless the phase is one
    # where ownership is legitimately established (running/needs_recovery).
    if after.lock == "ours" and before.lock != "ours" and after.bound \
            and not before.bound and after.applies == before.applies:
        # A bind happened in the same transition that first took the guard, without
        # an apply: the ordering "lock -> book -> NAT -> bind" was skipped.
        failures.append("lock_acquisition_precedes_ownership")
    own_section = ((kind == "start_finish" and before.phase == "starting")
                   or (kind == "stop_finish" and before.phase == "stopping"))
    # `service.rs` accepts `stop` during `Starting` (it takes the `Starting` branch
    # and finishes the half-owned resources), so only `stop` during `Stopping` is a
    # refusal.
    refused_stop = kind.startswith("stop") and before.phase == "stopping"
    if (start_kind or stop_kind) and in_flight_before and not own_section \
            and item.get("load") != "disabled" \
            and not (kind.startswith("stop") and before.phase == "stopped") \
            and (not kind.startswith("stop") or refused_stop):
        # A call arriving while another call holds the phase guard is refused: the
        # phase, the reason and every resource are untouched, and only the refusal
        # counter moves. Anything else is a second mutation on a half-finished
        # lifecycle, which is exactly what the guard exists to prevent.
        if after.refusals != before.refusals + 1 or _effects(after) != _effects(before):
            failures.append("in_flight_calls_are_refused_without_effects")
    if after.phase in ("starting", "stopping") and after.state_word != "需恢复":
        # `Phase::state()`: an in-flight phase reports recovery, never 已停用/运行中.
        failures.append("in_flight_is_never_reported_running")
    if kind == "start_begin" and not in_flight_before and item["load"] != "disabled" \
            and not lock_refused:
        # The entry owns nothing: it takes the guard and waits for its own section.
        if (after.phase != "starting" or after.applies != before.applies
                or after.binds != before.binds or after.bound or after.book
                or after.nat != before.nat):
            failures.append("start_entry_owns_nothing_yet")
    if kind == "stop_begin" and before.phase not in ("stopped", "starting", "stopping"):
        # The entry releases nothing: sockets and NAT are still held until the
        # section runs, so a reader never sees a half-released service.
        if (after.phase != "stopping" or after.bound != before.bound
                or after.book != before.book or after.nat != before.nat
                or after.removes != before.removes
                or after.forwarding != before.forwarding):
            failures.append("stop_entry_releases_nothing_yet")
    if kind in ("stop", "stop_finish") and before.nat != "owned" \
            and before.baseline is None:
        # A release with neither an owned table nor a recorded baseline must not
        # write `ip_forward` at all: restoring a value it never set would hand it a
        # resource it never had. A recorded baseline is the opposite case -- it is
        # literally the evidence that this lineage wrote the sysctl.
        if (after.forwarding, after.forwarding_claim) \
                != (before.forwarding, before.forwarding_claim):
            failures.append("remove_never_writes_an_unowned_forwarding")
    # --- durable forwarding baseline (B3/M7) --------------------------------
    # Four rules, each non-vacuous: the model reaches states with a recorded
    # baseline and states without one, and every one of these is breakable by a
    # named mutant.
    if kind in ("start", "start_finish", "stop", "stop_finish", "restart", "status") \
            and before.baseline is not None and after.baseline != before.baseline \
            and not (kind in ("stop", "stop_finish") and item["remove"] == "ok"):
        # Only a confirmed release may drop the record; nothing else may rewrite it.
        failures.append("baseline_not_overwritten_by_adoption")
    if kind in ("start", "start_finish") and before.baseline is None \
            and after.baseline is not None and after.phase == "running" \
            and item["nat"].startswith("ok:"):
        # First write wins, and it must record the value *this* attempt observed
        # before its own write -- never a value it did not read.
        if after.baseline != item["nat"].split(":")[1]:
            failures.append("baseline_not_overwritten_by_adoption")
    if kind in ("stop", "stop_finish") and before.nat == "owned" \
            and item["remove"] == "ok" and before.baseline is not None \
            and before.record_owner == "ours":
        # A confirmed release writes back exactly the recorded baseline -- never the
        # transient observation -- and deletes the record together with the
        # ownership it described.
        if after.forwarding != before.baseline \
                or after.forwarding_claim == "us":
            failures.append("remove_restores_persisted_baseline")
        if after.baseline is not None:
            failures.append("baseline_deleted_when_ownership_ends")
    if kind in ("stop", "stop_finish") and before.baseline is not None \
            and before.record_owner == "ours" \
            and item["remove"] == "ok" and item["unbind"] == "ok" \
            and after.baseline is not None:
        # The M9 half of the same rule, and the reason a pending record is a residue:
        # once this slice confirms a stop, no `<lease_path>.forwarding` may survive
        # it. A slice whose table was already gone still owes the sysctl value the
        # file records, so the section must run and delete both -- `stop` returning
        # "already clean" because the phase said stopped is exactly the mutant.
        failures.append("baseline_deleted_when_ownership_ends")
    if before.baseline is not None and after.baseline is None \
            and before.record_owner == "ours":
        # The record only ever disappears together with the write it described:
        # dropping the file without restoring the value forgets a debt the sysctl
        # still carries, and no later gateway can tell that forwarding was ours.
        if after.forwarding != before.baseline:
            failures.append("baseline_deleted_only_with_a_restore")
    if after.forwarding_claim == "us" \
            and (after.nat not in ("owned", "unreadable") or after.forwarding != "1"):
        # `us` is an ownership claim, so it may only exist next to a table we own
        # and the value we set to 1. `unreadable` is exempt because it is the
        # *observation* field going blind (`nat.rs` reports 需恢复), not evidence
        # that the table is gone -- an unreadable sysctl cannot revoke ownership.
        failures.append("forwarding_is_claimed_only_with_the_owned_table")
    if kind == "external_forwarding" and after.forwarding_claim == "us":
        failures.append("external_forwarding_is_never_claimed_as_ours")
    return failures


def lifecycle_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    if mutant == "nat-after-bind":
        return kind in ("start", "start_finish")
    if mutant == "bind-failure-keeps-nat":
        return (kind in ("start", "start_finish") and item["bind"] == "bind_failed"
                and item["nat"] in ("ok:0", "ok:1"))
    if mutant == "bind-failure-cleanup-hidden":
        return (kind in ("start", "start_finish") and item["bind"] == "bind_failed"
                and item["cleanup"] == "fail")
    if mutant == "stop-duplicate-effects":
        return kind in ("stop", "stop_begin")
    if mutant == "stop-claims-stopped-while-owning":
        return kind in ("stop", "stop_finish") and (item["remove"] != "ok"
                                                    or item["unbind"] != "ok")
    if mutant == "stop-skips-nat-release":
        return kind in ("stop", "stop_finish")
    if mutant in ("status-claims-running-on-disabled", "status-writes-phase"):
        return kind == "status"
    if mutant in ("foreign-table-adopted", "foreign-cidr-adopted"):
        return kind in ("start", "start_finish") and item["nat"] in FOREIGN_TABLES
    if mutant == "foreign-lease-adopted":
        # Same seam, narrower observation: only the sibling that serves *this*
        # subnet from another lease file can be mistaken for ours by a rule-shape
        # test, so only that payload exercises the defect.
        return kind in ("start", "start_finish") and item["nat"] == SAME_CIDR_FOREIGN
    if mutant == "cross-slice-stop-deletes-table":
        # A shape-only delete test reports success for any table carrying our chain,
        # so the defect surfaces on a *confirmed* remove. The states where the table
        # is in fact another slice's are the ones the mutant then diverges on.
        return kind in ("stop", "stop_finish") and item["remove"] == "ok"
    if mutant == "same-cidr-stop-deletes-table":
        # The lease dimension of the same seam. Any confirmed remove is a candidate
        # pair; the states the mutant actually diverges on are the ones whose
        # observation is the same-CIDR sibling, which the invariant below pins.
        return kind in ("stop", "stop_finish") and item["remove"] == "ok"
    if mutant == "start-twice-second-apply":
        return kind == "start"
    if mutant == "start-ignores-book-failure":
        return kind in ("start", "start_finish") and item["load"] == "corrupt"
    if mutant == "nat-readback-failure-success":
        return (kind in ("start", "start_finish")
                and item["nat"].split(":")[0] in ("readback", "command"))
    if mutant == "lifecycle-start-during-in-flight":
        return kind in ("start", "start_begin", "start_finish")
    if mutant == "lifecycle-stop-during-in-flight":
        return kind in ("stop", "stop_begin", "stop_finish")
    if mutant == "stop-rewrites-forwarding-not-owned":
        return kind in ("stop", "stop_finish")
    if mutant == "forwarding-claimed-without-table":
        return kind == "external_forwarding"
    # The durable baseline and inherited ownership. Each mutant is reachable only
    # from the seam it corrupts, which is why the event filter names that seam.
    if mutant == "baseline-overwritten-by-adoption":
        return kind in ("start", "start_finish") and item["nat"] in ("ok:0", "ok:1")
    if mutant == "baseline-restore-from-transient-observation":
        return kind in ("start", "start_finish") or kind in ("stop", "stop_finish")
    if mutant == "baseline-kept-after-release":
        return kind in ("stop", "stop_finish")
    if mutant == "baseline-released-without-table":
        return kind in ("stop", "stop_finish")
    if mutant == "restart-claims-stopped-while-owning":
        return kind == "restart"
    if mutant in ("stopped-owned-table-reported-stopped",
                  "stopped-foreign-table-reported-stopped",
                  "same-cidr-sibling-reported-stopped"):
        return kind == "status"
    if mutant == "inherited-table-not-released-by-stop":
        return kind in ("stop", "stop_finish")
    if mutant == "stopped-baseline-debt-reported-stopped":
        return kind == "status"
    if mutant == "inherited-baseline-not-released-by-stop":
        return kind in ("stop", "stop_finish")
    if mutant == "foreign-forwarding-adopted":
        return kind in ("start", "start_finish") and item["nat"] == FOREIGN_FORWARDING
    # Cross-process lock mutants. Each targets the seam where its defect lives: a
    # competing-owner adoption is only observable on a start that meets a held
    # lock; a wrong release/keep is only observable on a stop or a clean start.
    if mutant in ("lock-second-owner-adopted", "lock-refusal-records-side-effects"):
        return kind in ("start", "start_begin")
    if mutant == "lock-released-while-owning":
        return kind in ("stop", "stop_finish", "lock_release")
    if mutant == "lock-kept-after-confirmed-unwind":
        return kind in ("start", "start_finish", "stop", "stop_begin")
    if mutant == "lock-not-reused-by-retry":
        return kind in ("start", "start_begin")
    return False


# =========================================================================
# DHCP frame layer
# =========================================================================

# `handle_discover`/`handle_request` turn book outcomes into `DhcpOutcome`s and
# counters. That mapping is a second state machine: it is where the "a quarantined
# client was OFFERed and then NAKed" defect lived, because the book sent an offer
# and the request refused the address the offer had just promised.
#
# One client is modelled (`client-a`) with one address in play, which is exactly the
# scope of the defect; the frame payloads the model ignores (options, MAC, xid) are
# pure functions with dedicated contract tests. A second client's record is carried
# as `peer`, so the *address* reasons (`address_in_use` vs `address_quarantined`)
# are reachable observations rather than dead vocabulary.
WIRE_CLIENTS = ("client-a", "client-b")
# The `DhcpCounters` fields this layer can move. It is deliberately the complete
# vocabulary, not a subset: the shape test compares it for equality so that adding
# or dropping a counter in the model cannot pass unnoticed. Rust-side field checks
# stay in core's contract tests -- this is the model's own vocabulary.
WIRE_COUNTERS = ("offers", "acks", "naks", "lease_errors", "quarantined")
# Counters a quarantine must never be *charged* to. Isolation is a NAK-class
# outcome: `naks` is a legitimate counter for it (the REQUEST path has always
# counted it there), while `lease_errors` and the success counters are not.
# Derived from the vocabulary above rather than restated as a literal, so a counter
# added to `WIRE_COUNTERS` is covered automatically.
QUARANTINE_FORBIDDEN_COUNTERS = tuple(
    counter for counter in WIRE_COUNTERS if counter not in ("quarantined", "naks"))
WIRE_REPLIES = ("none", "offer", "nak", "ack")
# Closed detail vocabulary. `pool_exhausted`/`lease_persist` are the `Error::kind`
# values `dhcp.rs` renders into a `lease_error` detail, so the mapping has a declared
# target instead of a free-form string.
WIRE_DETAILS = ("none", "client_quarantined", "address_quarantined",
                "address_in_use", "address_not_in_pool", "pool_exhausted",
                "lease_persist")
WIRE_EVENTS = ("discover", "request", "decline", "release", "advance", "peer_decline")
# Closed event vocabulary. A quarantined client's DISCOVER is dropped as a named
# event, not answered; `lease_error` is the named failure path it must not share.
WIRE_OUTCOMES = ("none", "offer", "ack", "nak", "quarantined", "lease_error",
                 "declined", "released")
# The peer's record states. `quarantined` is what makes `address_quarantined`
# reachable: a peer that DECLINEd still holds the address it was handed.
PEER_STATES = ("none", "bound", "quarantined")


@dataclass(frozen=True)
class WireState:
    """One DHCP conversation for one client, plus the last observable outcome.

    `lease` is the client's record as `("none", addr, deadline)` / `("offered", ...)`
    / `("bound", ...)` / `("quarantined", ...)`; `peer` is a second client's record
    as `(address, state, deadline)`, so `address_in_use` and `address_quarantined`
    are both reachable *and* distinguishable instead of one being unreachable
    vocabulary.
    """

    now: int = 0
    lease: tuple = ("bound", "pool-1", 4)
    peer: tuple = ("", "none", 0)
    # Which client the last outcome belongs to. The model tracks one client's lease,
    # so an outcome for a peer must not be judged against it.
    last_client: str = "none"
    last_event: str = "none"
    last_reply: str = "none"
    last_counter: str = "none"
    last_detail: str = "none"


def wire_initial():
    return WireState()


def wire_event_space():
    # `book` values are `DhcpCounters`-side `Error::kind` names, so a lease_error
    # detail is always a member of the declared vocabulary.
    events = [{"kind": "discover", "book": book}
              for book in ("ok", "pool_exhausted", "lease_persist")]
    events += [{"kind": kind} for kind in ("decline", "release", "peer_decline")]
    events += [{"kind": "request", "address": address}
               for address in POOL + ("pool-9",)]
    events += [{"kind": "advance", "now": instant} for instant in CLOCK_INSTANTS]
    # A second client taking the other address, so "address held by someone else"
    # is a reachable observation rather than an assumption.
    events += [{"kind": "discover", "client": WIRE_CLIENTS[1], "book": "ok"}]
    return events


def _wire_client(item):
    return item.get("client", WIRE_CLIENTS[0])


def _wire_alive(state):
    return state.now < state.lease[2]


def _peer_alive(state):
    return state.peer[0] != "" and state.now < state.peer[2]


def _peer_detail(state, address):
    """The book reports a peer's record against the address, not against the asker."""
    if not _peer_alive(state) or state.peer[0] != address:
        return None
    return "address_quarantined" if state.peer[1] == "quarantined" else "address_in_use"


def _wire_out(state, client, **changes):
    """Record an outcome together with the client it belongs to."""
    return _evolve(state, last_client=client, **changes)


def wire_oracle(state, item):
    """Declarative DHCP frame rules; the counter/reply mapping is the contract."""
    kind = item["kind"]
    if kind == "advance":
        if item["now"] <= state.now:
            return state
        # An expired record is purged by the next mutation; the client then becomes
        # dispatchable again and its old address is reusable. The record stays in
        # `lease`/`peer` with a past deadline, exactly like the book's memory image.
        return _evolve(state, now=item["now"], last_client="none",
                       last_event="none", last_reply="none",
                       last_counter="none", last_detail="none")
    if kind == "peer_decline":
        # A peer's DECLINE moves the peer's record, never ours: it must not make
        # `client-a` undispatchable, and it does not touch any counter this model
        # attributes to the tracked client.
        if not _peer_alive(state) or state.peer[1] not in ("bound", "quarantined"):
            return state
        return _evolve(state, peer=(state.peer[0], "quarantined",
                                    state.now + QUARANTINE_SECONDS),
                       last_client=WIRE_CLIENTS[1], last_event="declined",
                       last_reply="none", last_counter="none", last_detail="none")
    if kind == "discover":
        if _wire_client(item) != WIRE_CLIENTS[0]:
            # A peer is observed in the same conversation: it takes the other
            # address, and it is served normally even while client-a is isolated.
            return _evolve(state, peer=("pool-2", "bound", state.now + LEASE_SECONDS),
                           last_client=_wire_client(item),
                           last_event="offer", last_reply="offer",
                           last_counter="offers", last_detail="none")
        if state.lease[0] == "quarantined" and _wire_alive(state):
            # RFC 2131 §4.3.2: NAK is only defined in reply to a REQUEST, so an
            # isolated client's DISCOVER is dropped with a named event and the
            # `quarantined` counter, never `lease_errors`.
            return _wire_out(state, WIRE_CLIENTS[0], last_event="quarantined",
                             last_reply="none", last_counter="quarantined",
                             last_detail="client_quarantined")
        if item.get("book", "ok") != "ok":
            # `offer` failed for a reason that is not isolation (pool exhausted, or
            # the commit failed): the frame is a named lease_error and no reply is
            # sent. This is the path isolation must NOT share.
            return _wire_out(state, WIRE_CLIENTS[0], last_event="lease_error",
                             last_reply="none", last_counter="lease_errors",
                             last_detail=item["book"])
        if state.lease[0] in ("offered", "bound") and _wire_alive(state):
            # A live reservation is re-offered as-is (idempotent offer).
            return _wire_out(state, WIRE_CLIENTS[0], last_event="offer",
                             last_reply="offer", last_counter="offers",
                             last_detail="none")
        return _wire_out(state, WIRE_CLIENTS[0], last_event="offer",
                         last_reply="offer", last_counter="offers",
                         last_detail="none",
                         lease=("offered", "pool-1", state.now + OFFER_SECONDS))
    if kind == "request":
        address = item["address"]
        if address not in POOL:
            return _wire_out(state, WIRE_CLIENTS[0], last_event="nak",
                             last_reply="nak", last_counter="naks",
                             last_detail="address_not_in_pool")
        held = _peer_detail(state, address)
        if held is not None:
            # Held by another client: the address, not the client, is the problem.
            # This runs before the asker's own quarantine, exactly like `request`.
            return _wire_out(state, WIRE_CLIENTS[0], last_event="nak",
                             last_reply="nak", last_counter="naks",
                             last_detail=held)
        if state.lease[0] == "quarantined" and _wire_alive(state):
            return _wire_out(state, WIRE_CLIENTS[0], last_event="nak",
                             last_reply="nak", last_counter="naks",
                             last_detail="client_quarantined")
        return _wire_out(state, WIRE_CLIENTS[0], last_event="ack", last_reply="ack",
                         last_counter="acks", last_detail="none",
                         lease=("bound", address, state.now + LEASE_SECONDS))
    if kind == "decline":
        if not _wire_alive(state) or state.lease[0] not in ("offered", "bound"):
            return _wire_out(state, WIRE_CLIENTS[0], last_event="none",
                             last_reply="none", last_counter="none",
                             last_detail="none")
        return _wire_out(state, WIRE_CLIENTS[0], last_event="declined",
                         last_reply="none", last_counter="none", last_detail="none",
                         lease=("quarantined", state.lease[1],
                                state.now + QUARANTINE_SECONDS))
    if kind == "release":
        if not _wire_alive(state) or state.lease[0] not in ("offered", "bound"):
            return _wire_out(state, WIRE_CLIENTS[0], last_event="none",
                             last_reply="none", last_counter="none",
                             last_detail="none")
        return _wire_out(state, WIRE_CLIENTS[0], last_event="released",
                         last_reply="none", last_counter="none", last_detail="none",
                         lease=("none", "", 0))
    return state


def wire_step(state, item, mutants=()):
    """Imperative frame executor, differentially checked against `wire_oracle`."""
    kind = item["kind"]
    if "wire-offer-quarantined-client" in mutants and kind == "discover" \
            and _wire_client(item) == WIRE_CLIENTS[0] \
            and state.lease[0] == "quarantined" and _wire_alive(state):
        # The defect core fixed: `offer`'s reuse branch skipped only non-quarantined
        # records, so an isolated client was OFFERed the address its following
        # REQUEST must refuse as `client_quarantined`.
        return _wire_out(state, WIRE_CLIENTS[0], last_event="offer",
                         last_reply="offer", last_counter="offers",
                         last_detail="none")
    if "wire-quarantine-counts-as-lease-error" in mutants and kind == "discover" \
            and _wire_client(item) == WIRE_CLIENTS[0] \
            and item.get("book", "ok") == "ok" \
            and state.lease[0] == "quarantined" and _wire_alive(state):
        # A guard against a *future* regression, not a reproduction of a past one:
        # `LeaseBook::request` only ever answers `Ok(Nak(..))` for a quarantine, so
        # `client_quarantined` has always been counted as a NAK. This mutant keeps
        # the isolation path out of `lease_errors` if anyone later routes it through
        # an `Err` arm (the unreachable arm core added and then removed).
        return _wire_out(state, WIRE_CLIENTS[0], last_event="lease_error",
                         last_reply="none", last_counter="lease_errors",
                         last_detail="client_quarantined")
    if "wire-quarantined-discover-naks" in mutants and kind == "discover" \
            and _wire_client(item) == WIRE_CLIENTS[0] \
            and state.lease[0] == "quarantined" and _wire_alive(state):
        return _wire_out(state, WIRE_CLIENTS[0], last_event="nak",
                         last_reply="nak", last_counter="naks",
                         last_detail="client_quarantined")
    if "wire-peer-quarantine-reported-as-in-use" in mutants and kind == "request" \
            and _peer_detail(state, item["address"]) == "address_quarantined":
        # Collapses the peer's quarantine into a plain "in use": the operator loses
        # the only signal that the address is isolated rather than merely taken.
        return _wire_out(state, WIRE_CLIENTS[0], last_event="nak",
                         last_reply="nak", last_counter="naks",
                         last_detail="address_in_use")
    if "wire-peer-quarantine-blocks-own-client" in mutants and kind == "discover" \
            and _wire_client(item) == WIRE_CLIENTS[0]:
        # Conflates "the address is isolated for the peer" with "this client is
        # isolated", which would lock a healthy client out of the pool.
        return _wire_out(state, WIRE_CLIENTS[0], last_event="quarantined",
                         last_reply="none", last_counter="quarantined",
                         last_detail="client_quarantined")
    # The baseline executor is written independently of `wire_oracle`; delegating to
    # it would make the differential check vacuous (always zero mismatches).
    return _wire_step_baseline(state, item)


def _wire_step_baseline(state, item):
    """Independent imperative frame executor (the unmutated contract).

    Written from `dhcp.rs`'s control flow rather than from `wire_oracle`'s tables:
    branch order is dispatch on `kind`, then the address reasons before the client
    reasons, and each arm mutates the fields it owns. A divergence from the oracle
    therefore has two independent authors behind it.
    """
    kind = item["kind"]
    if kind not in WIRE_EVENTS:
        return state
    if kind == "advance":
        if item["now"] <= state.now:
            return state
        return _evolve(state, now=item["now"], last_client="none",
                       last_event="none", last_reply="none",
                       last_counter="none", last_detail="none")
    if kind == "peer_decline":
        if not _peer_alive(state) or state.peer[1] not in ("bound", "quarantined"):
            return state
        return _evolve(state, peer=(state.peer[0], "quarantined",
                                    state.now + QUARANTINE_SECONDS),
                       last_client=WIRE_CLIENTS[1], last_event="declined",
                       last_reply="none", last_counter="none", last_detail="none")
    actor = _wire_client(item)
    if kind == "discover" and actor != WIRE_CLIENTS[0]:
        # A peer is served normally and records its own address.
        return _evolve(state, peer=("pool-2", "bound", state.now + LEASE_SECONDS),
                       last_client=actor, last_event="offer", last_reply="offer",
                       last_counter="offers", last_detail="none")
    if kind == "discover":
        isolated = state.lease[0] == "quarantined" and _wire_alive(state)
        if isolated:
            return _wire_out(state, actor, last_event="quarantined", last_reply="none",
                             last_counter="quarantined",
                             last_detail="client_quarantined")
        if item.get("book", "ok") != "ok":
            return _wire_out(state, actor, last_event="lease_error",
                             last_reply="none", last_counter="lease_errors",
                             last_detail=item["book"])
        live = state.lease[0] in ("offered", "bound") and _wire_alive(state)
        if live:
            return _wire_out(state, actor, last_event="offer", last_reply="offer",
                             last_counter="offers", last_detail="none")
        return _wire_out(state, actor, last_event="offer", last_reply="offer",
                         last_counter="offers", last_detail="none",
                         lease=("offered", "pool-1", state.now + OFFER_SECONDS))
    if kind == "request":
        address = item["address"]
        if address not in POOL:
            return _wire_out(state, actor, last_event="nak", last_reply="nak",
                             last_counter="naks",
                             last_detail="address_not_in_pool")
        # Address reasons are decided before any client reason.
        if _peer_alive(state) and state.peer[0] == address:
            detail = ("address_quarantined" if state.peer[1] == "quarantined"
                      else "address_in_use")
            return _wire_out(state, actor, last_event="nak", last_reply="nak",
                             last_counter="naks", last_detail=detail)
        if state.lease[0] == "quarantined" and _wire_alive(state):
            return _wire_out(state, actor, last_event="nak", last_reply="nak",
                             last_counter="naks", last_detail="client_quarantined")
        return _wire_out(state, actor, last_event="ack", last_reply="ack",
                         last_counter="acks", last_detail="none",
                         lease=("bound", address, state.now + LEASE_SECONDS))
    if kind in ("decline", "release"):
        usable = _wire_alive(state) and state.lease[0] in ("offered", "bound")
        if not usable:
            return _wire_out(state, actor, last_event="none", last_reply="none",
                             last_counter="none", last_detail="none")
        if kind == "release":
            return _wire_out(state, actor, last_event="released", last_reply="none",
                             last_counter="none", last_detail="none",
                             lease=("none", "", 0))
        return _wire_out(state, actor, last_event="declined", last_reply="none",
                         last_counter="none", last_detail="none",
                         lease=("quarantined", state.lease[1],
                                state.now + QUARANTINE_SECONDS))
    return state


WIRE_INVARIANTS = (
    "quarantined_client_is_never_offered",
    "quarantined_client_discover_is_a_named_drop_without_a_reply",
    "quarantined_client_request_is_nak_client_quarantined",
    "no_offer_is_followed_by_a_client_quarantined_nak",
    "quarantine_counting_is_mutually_exclusive",
    "quarantine_never_counts_as_a_lease_error",
    "address_quarantine_is_reported_as_the_address_reason",
    "peer_quarantine_does_not_isolate_the_asking_client",
    "quarantine_expiry_restores_dispatch",
    "quarantine_does_not_consume_the_pool",
    "dhcp_wire_vocabulary_is_closed",
    "peer_records_have_declared_states",
)


def wire_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive)."""
    failures = []
    kind = item["kind"]
    quarantined_before = (before.lease[0] == "quarantined" and _wire_alive(before))
    if after.last_event not in WIRE_OUTCOMES or after.last_reply not in WIRE_REPLIES \
            or after.last_counter not in WIRE_COUNTERS + ("none",) \
            or after.last_detail not in WIRE_DETAILS \
            or item["kind"] not in WIRE_EVENTS:
        # Closure of all four declared vocabularies. A free-form counter, reply or
        # detail would make the shape test pass while the frame layer drifted.
        failures.append("dhcp_wire_vocabulary_is_closed")
    if after.peer[1] not in PEER_STATES or state_peer_address_undeclared(after):
        failures.append("peer_records_have_declared_states")
    if kind == "discover" and _wire_client(item) == WIRE_CLIENTS[0]:
        if after.last_event == "offer" and quarantined_before:
            failures.append("quarantined_client_is_never_offered")
        if quarantined_before:
            if (after.last_event != "quarantined" or after.last_reply != "none"
                    or after.last_detail != "client_quarantined"):
                failures.append(
                    "quarantined_client_discover_is_a_named_drop_without_a_reply")
    if kind == "request" and quarantined_before and item["address"] in POOL \
            and _peer_detail(before, item["address"]) is None:
        if (after.last_event != "nak" or after.last_reply != "nak"
                or after.last_detail != "client_quarantined"):
            failures.append("quarantined_client_request_is_nak_client_quarantined")
    if kind == "request":
        held = _peer_detail(before, item["address"])
        if held is not None:
            # Someone else's hold/quarantine is reported against the address, and
            # the two cases stay distinguishable rather than collapsing together.
            if after.last_detail != held:
                failures.append(
                    "address_quarantine_is_reported_as_the_address_reason")
            if after.last_event != "nak" or after.last_counter != "naks":
                failures.append(
                    "address_quarantine_is_reported_as_the_address_reason")
            if after.lease != before.lease:
                failures.append("peer_quarantine_does_not_isolate_the_asking_client")
    if kind == "peer_decline" or (kind == "discover"
                                  and _wire_client(item) != WIRE_CLIENTS[0]):
        # One client's record must not be edited by another client's outcome.
        if after.lease != before.lease:
            failures.append("peer_quarantine_does_not_isolate_the_asking_client")
    if after.last_event == "offer" and after.last_client == WIRE_CLIENTS[0] \
            and after.lease[0] == "quarantined" and _wire_alive(after):
        # The formal statement of the fixed defect: no reachable state both promises
        # an address to a client and holds that client quarantined.
        failures.append("no_offer_is_followed_by_a_client_quarantined_nak")
    if after.last_counter == "quarantined" and after.last_event != "quarantined":
        failures.append("quarantine_counting_is_mutually_exclusive")
    if after.last_event == "quarantined" and after.last_counter != "quarantined":
        failures.append("quarantine_counting_is_mutually_exclusive")
    if after.last_counter == "quarantined" and after.last_event in ("nak", "offer", "ack"):
        failures.append("quarantine_counting_is_mutually_exclusive")
    if after.last_counter == "lease_errors" and after.last_detail == "client_quarantined":
        failures.append("quarantine_never_counts_as_a_lease_error")
    if kind == "discover" and _wire_client(item) == WIRE_CLIENTS[0] \
            and item.get("book", "ok") == "ok" \
            and before.lease[0] == "quarantined" and not _wire_alive(before):
        # Once the quarantine window has passed and the book can serve, the client
        # is dispatchable again. A book failure is a different (named) outcome and
        # is covered by its own path.
        if after.last_event != "offer":
            failures.append("quarantine_expiry_restores_dispatch")
    if kind == "discover" and _wire_client(item) != WIRE_CLIENTS[0] and quarantined_before:
        # One client's quarantine must not lock the pool for everybody else.
        if after.last_event == "quarantined":
            failures.append("quarantine_does_not_consume_the_pool")
    return failures


def state_peer_address_undeclared(state):
    """A peer record must carry an address exactly when it has a state."""
    return (state.peer[0] == "") != (state.peer[1] == "none")


def wire_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    if mutant in ("wire-offer-quarantined-client", "wire-quarantined-discover-naks",
                  "wire-quarantine-counts-as-lease-error"):
        return kind == "discover"
    if mutant == "wire-peer-quarantine-reported-as-in-use":
        return kind == "request"
    if mutant == "wire-peer-quarantine-blocks-own-client":
        return kind == "discover"
    return False


# =========================================================================
# DHCP request state machine: identity (§4.2) and the three §4.3.2 paths
# =========================================================================
#
# `dhcp_wire` models *dispatch*: which frames are answered, and what a quarantine
# does to the counters. This half models the machine a REQUEST is handed to --
# RFC 2131 §4.2's identity rule, §4.3.2/Table 4's three client states with three
# different server duties, the silence the RFC makes a MUST (INIT-REBOOT, unknown
# client), the silence the implementation registers as a *design choice* (RENEWING,
# unknown client), and RFC 6842 §3's conditional echo of option 61.
#
# It is a separate machine rather than more branches in `dhcp_wire` because the
# defects it exists for are *identity and duty* defects reached through a frame
# layer, and each is a statement about which record a frame addresses and what a
# frame must not answer: P0-1 (no renewing path at all: a spec-conforming renewal
# was `malformed`), P0-2 (an unknown INIT-REBOOT client ACKed, violating §4.3.2's
# MUST), and D-12/D-13 (option 61 neither used as the key nor echoed). Keeping it
# apart also leaves `dhcp_wire`'s quarantine vocabulary exactly as reviewed.
#
# Two structures carry the contract:
#
# * `classify_oracle` / `classify_step` -- Table 4 as a pure function of the three
#   wire facts (option 54 present, option 50 present, `ciaddr` set). The oracle is a
#   table over the fact triples; the executor is the if/elif chain `dhcp.rs` writes,
#   in its document order. `classify_report` visits the **whole** declared fact
#   domain (3 `option 54` x 4 `option 50` x 3 `ciaddr` = 36 triples), so no row of
#   the table goes unchecked.
# * `request_oracle` / `request_step` -- the duty chain, as a lazy declarative row
#   list on one side and as `dhcp.rs`'s own if/elif order on the other, both read
#   against `REQUEST_PRIORITY` rather than against each other.
#
# Deliberate boundaries, all restated in the report's `scope`:
#
# * **One record slot per identity source.** RFC 2131 §4.2 makes option 61 the
#   identity when present and `chaddr` the fallback, so the model has an `hw` slot and
#   a `cid` slot and the rule that neither frame kind may edit the other slot. The
#   *many clients of one pool* stay `lease_book`'s dimension (three clients, two
#   addresses); here the second slot is the same box's other identity source, which is
#   what makes the address-conflict reasons reachable without a third slot.
# * **One option 61 value** (`CLIENT_IDENTIFIERS`). The echo is therefore checked as
#   "exactly the value the client sent, and none when it sent none" (RFC 6842 §3's two
#   MUSTs), not as a comparison of two renderings; the byte-level echo is a pure
#   function covered by the Rust contract tests.
# * **RENEWING and REBINDING are one duty, two presentations.** §4.3.2/Table 4 give
#   both the same wire facts and the same server duty; they differ in channel
#   (unicast/broadcast). Classification is a function of the facts and cannot tell
#   them apart, so the channel travels as a separate fact and the invariant is that
#   both presentations produce one successor on the shape both are defined on. The
#   reply *destination* (RFC 2131 §4.1) and the broadcast flag stay out of the model.
# * **No timers.** Silence is about *knowledge*, not about T1/T2: the finite clock only
#   supplies the `expires_at > now` comparison `purge` performs, which is what makes
#   "silent because this server has no live record" reachable *after* a binding.
# * **The persistence seam is `lease_book`'s**, so every commit here is assumed to
#   land: the only variables are identity, path and duty. Likewise a DECLINE without
#   option 50 (which `dhcp.rs` counts as `malformed`) is `dhcp_wire`'s unchanged-lease
#   case, not a second body of truth here; the modeled DECLINE always names an address.

# RFC 2131 §4.2: option 61 when the client sends one, `chaddr` otherwise. The model
# carries one record slot per source, and `identifier_source_is_the_identity` is the
# invariant that a frame filed under one source never reads or writes the other's.
# A client that stops sending option 61 is consequently two clients to this server --
# a declared consequence of §4.2, not a defect.
IDENTITY_SOURCES = ("hw", "cid")
# One option 61 value (see the boundary above).
CLIENT_IDENTIFIERS = ("cid-1",)
REQUEST_CHANNELS = ("unicast", "broadcast")
# §4.3.2 / Table 4's three client states. REBINDING is the broadcast *presentation* of
# `renewing` (same facts, same duty) and travels as `REQUEST_CHANNELS`.
CLASSIFIED_PATHS = ("selecting", "init_reboot", "renewing")
# The wire facts classification reads, as a closed vocabulary: `absent`/`self`/`other`
# for option 54; the pool plus one unleaseable address for option 50 and `ciaddr`.
SERVER_FACTS = ("absent", "self", "other")
REQUESTED_FACTS = (None,) + POOL + (OUTSIDE,)
CIADDR_FACTS = (None,) + POOL
CLASSIFICATION_FACTS = tuple(itertools.product(SERVER_FACTS, REQUESTED_FACTS,
                                              CIADDR_FACTS))
# Table 4's four contradictions, declared so classification has a closed detail target.
CLASSIFICATION_DETAILS = ("server_identifier_with_ciaddr", "option_50_with_ciaddr",
                          "server_identifier_without_option_50", "no_address_at_all")
# The identity presentations the machine crosses its frames with.
#
#   (None, "mac-a")      -- no option 61: `hw:<mac-a>` is the identity
#   ("cid-1", "mac-a")   -- option 61: the `cid` slot is the identity
#   ("cid-1", "mac-b")   -- the same client identifier on a changed `chaddr`
#   (None, "mac-b")      -- a second hardware client, with no client identifier
#
# The cid/mac-b row is what makes "a `chaddr` change under a client identifier reuses
# the record" reachable. The `(None, "mac-b")` row is here for the *offer*: it is a
# third identity against two addresses, so `pool_exhausted` -- a declared detail of
# `dhcp.rs`'s DISCOVER path -- is produced by a reachable state instead of being
# vocabulary nobody can reach. (The many-client bookkeeping of `lease_book` stays
# that half's dimension; this row exists to make one capacity branch non-vacuous.)
IDENTITY_FRAMES = ((None, "mac-a"), (CLIENT_IDENTIFIERS[0], "mac-a"),
                   (CLIENT_IDENTIFIERS[0], "mac-b"), (None, "mac-b"))
# The book's record states plus "no record"; `offered` is reachable through an offer.
REQUEST_RECORD_STATES = ("none",) + LEASE_STATES
# The counters this half can move, as a declared vocabulary. `silent` is the counter
# RFC 1542 §1.2 asks for ("a silently discarded message SHOULD still be recorded");
# `lease_errors` is the target the isolation rule forbids (a book failure is the only
# thing that may charge it, and this half assumes the persistence seam lands, so it is
# never produced here -- `dhcp_wire` produces it); the message-level counters belong to
# `dhcp_wire` as well. The union of both halves plus `UNMODELLED_COUNTERS` is checked
# against `DhcpCounters`'s real field set by the suite, so no counter can be forgotten
# by both.
REQUEST_COUNTERS = ("offers", "acks", "naks", "silent", "other_server", "malformed",
                    "lease_errors", "quarantined")
# Counters a silence must never be charged to. Derived, so a counter added above is
# covered automatically.
SILENCE_FORBIDDEN_COUNTERS = tuple(
    counter for counter in REQUEST_COUNTERS if counter != "silent")
# Message-level counters neither frame half models: they count frames received, which
# is transport bookkeeping rather than a duty. Declared so the union check cannot be
# satisfied by simply forgetting them.
UNMODELLED_COUNTERS = ("discover", "request", "decline", "release")
REQUEST_OUTCOMES = ("none", "offer", "ack", "nak", "silent", "malformed",
                    "other_server", "lease_error", "quarantined", "declined",
                    "declined_unknown_lease", "released", "released_unknown_lease")
REQUEST_REPLIES = ("none", "offer", "ack", "nak")
# Closed detail vocabulary: Table 4's four contradictions, the book's refusals, the
# two silences, the offer's capacity failure and the unknown-lease replies. A
# free-form string would make the closure rule vacuous.
REQUEST_DETAILS = ("none",) + CLASSIFICATION_DETAILS + (
    "address_not_in_pool", "address_in_use", "address_quarantined",
    "client_quarantined", "address_mismatch",
    "init_reboot_unknown", "renew_unknown",
    "no_matching_lease", "release_without_ciaddr")
# The RFC 2131 Table 5 note a RELEASE carrying option 50 is annotated with. It is a
# note, not a reason: the release is still applied from `ciaddr`, which is the point.
RELEASE_NOTES = ("none", "release_ignores_option_50")
# The clock. `CLOCK_INSTANTS` stops at 3 while the seeded binding expires at 4, so one
# more instant is needed for "the binding is now expired, so it is no longer a record".
REQUEST_INSTANTS = CLOCK_INSTANTS + (4,)
# The order `handle_request` applies its refusals in, declared as data so both
# implementations are read against the RFC's numbering instead of against each other.
REQUEST_PRIORITY = ("other_server", "classification", "pool", "address_held",
                    "client_quarantined", "silence", "address_mismatch", "commit")


@dataclass(frozen=True)
class DhcpRequestState:
    """One identity's records, plus the last frame's outcome and reply shape.

    `hw` and `cid` are the two identity slots, each as
    `(state, address, deadline, chaddr)`. Keeping the `chaddr` column in the record is
    what makes RFC 6842 §2's zero-`chaddr` client visible: the identity can be the
    client identifier while the recorded hardware column stays whatever the frame
    carried, so "the key is not the hardware address" is a value a reader can see
    instead of a claim.

    `last_echo` is the option 61 value echoed, or `none`; `last_ciaddr` is the
    `ciaddr` the reply carried (Table 3: the ACK echoes the REQUEST's `ciaddr`,
    OFFER/NAK carry zero); `last_path` is the classification the frame reached. All
    three are reply-*shape* facts, kept because a client matches an ACK to its
    REQUEST by `ciaddr` and RFC 6842 §3's echo obligation is conditional on the
    client's own frame.
    """

    now: int = 0
    hw: tuple = ("bound", "pool-1", 4, "mac-a")
    cid: tuple = ("none", "", 0, "")
    last_identity: str = "none"
    last_event: str = "none"
    last_reply: str = "none"
    last_counter: str = "none"
    last_detail: str = "none"
    last_note: str = "none"
    last_echo: str = "none"
    last_ciaddr: str = "0"
    last_path: str = "none"


def request_initial():
    """One served client (`hw:<mac-a>`, bound) and its empty identifier slot."""
    return DhcpRequestState()


def request_event_space():
    # DISCOVER: one frame per identity presentation. The offer seam is capacity, not a
    # payload -- the persistence dimension belongs to `lease_book`'s commit rule.
    events = [{"kind": "discover", "cid": cid, "mac": mac}
              for cid, mac in IDENTITY_FRAMES]
    # REQUEST: the whole Table 4 fact product, crossed with the identity presentation.
    for cid, mac in IDENTITY_FRAMES:
        for server, requested, ciaddr in CLASSIFICATION_FACTS:
            events.append({"kind": "request", "cid": cid, "mac": mac,
                           "server": server, "requested": requested,
                           "ciaddr": ciaddr, "channel": REQUEST_CHANNELS[0]})
    # REBINDING is the broadcast presentation of the one shape it is defined on. The
    # channel changes no duty (§4.3.2 gives RENEWING and REBINDING one), so crossing it
    # with the whole product would add pairs testing the same rule; the invariant
    # `rebinding_is_served_like_renewing` pins the equivalence.
    # The REBINDING presentation. `REQUEST_CHANNELS` is a declared vocabulary, so the
    # space must emit every member of it; the suite asserts that rather than leaving the
    # constant as a comment.
    events += [{"kind": "request", "cid": cid, "mac": mac, "server": "absent",
                "requested": None, "ciaddr": POOL[0],
                "channel": REQUEST_CHANNELS[1]}
               for cid, mac in IDENTITY_FRAMES]
    # DECLINE/RELEASE: what makes a quarantined, released or unknown record reachable,
    # so the client-quarantined NAK and RFC 2131 Table 5's "RELEASE ignores option 50"
    # are checkable rather than declared.
    events += [{"kind": "decline", "cid": cid, "mac": mac, "address": address}
               for cid, mac in IDENTITY_FRAMES for address in POOL + (OUTSIDE,)]
    events += [{"kind": "release", "cid": cid, "mac": mac, "ciaddr": ciaddr,
                "requested": requested}
               for cid, mac in IDENTITY_FRAMES
               for ciaddr in (None,) + POOL
               for requested in (None, POOL[0])]
    events += [{"kind": "advance", "now": instant} for instant in REQUEST_INSTANTS]
    return events


# --- identity and record helpers -------------------------------------------


def _r_identity(item):
    """RFC 2131 §4.2 in one line: a client identifier *is* the identity."""
    return "cid" if item.get("cid") is not None else "hw"


def _r_slot(identity):
    """The state field a given identity source lives in."""
    return "cid" if identity == "cid" else "hw"


def _r_record(state, identity):
    return state.cid if identity == "cid" else state.hw


def _r_slots(state):
    return (("hw", state.hw), ("cid", state.cid))


def _r_set(identity, record):
    return {_r_slot(identity): record}


def _r_alive(record, now):
    """A record is live when its deadline is in the future.

    This is `leases.rs`'s `purge`: a dead record stops being an existing record, which
    is what makes "silent because this server has nothing" reachable *after* a binding
    that has since expired -- the case P0-2 got wrong in the other direction.
    """
    return record[0] != "none" and record[2] > now


def _r_match(record, address):
    """`release`/`decline` identify a lease by address and do **not** purge first.

    `LeaseBook::release`/`decline` read the raw map: an expired record with a matching
    address is still removable, and a quarantine on it still applies. Liveness is the
    REQUEST/DISCOVER path's concern (`purge`), not theirs.
    """
    return record[0] != "none" and record[1] == address


def _r_conflict(state, identity, address, now):
    """The address reason, as the book reports it against the *address*.

    §4.3.2 and `leases.rs::request` decide address reasons before any path-specific
    duty, so this runs before every duty branch in both implementations.
    """
    for name, record in _r_slots(state):
        if name == identity:
            continue
        if _r_alive(record, now) and record[1] == address:
            return ("address_quarantined" if record[0] == "quarantined"
                    else "address_in_use")
    return None


def _r_free_for(state, identity, address, now):
    return _r_conflict(state, identity, address, now) is None


def _r_first_free(state, identity, now):
    return next((address for address in POOL
                 if _r_free_for(state, identity, address, now)), None)


def _r_leaseable(address):
    return address in POOL


def _r_echo(item):
    """The option 61 value a reply must carry: the client's own, or none.

    RFC 6842 §3 is conditional on the *client's* frame ("if sent"), not on how the
    server keyed the record, so this reads the item and nothing else.
    """
    return item.get("cid") or "none"


def _reply(state, identity, event, reply, counter, detail="none", note="none",
           echo="none", ciaddr="0", path="none", **records):
    """One outcome, with every reply-shape field written out explicitly.

    The echo and the `ciaddr` are passed at each call site rather than derived, so the
    frame layer's two obligations (RFC 6842 §3's conditional echo, RFC 2131 Table 3's
    `ciaddr` in an ACK and zero in a NAK) are visible where they are decided -- and a
    mutant that forgets one is a readable deviation, not an edit to a shared helper.
    """
    return _evolve(state, last_identity=identity, last_event=event, last_reply=reply,
                   last_counter=counter, last_detail=detail, last_note=note,
                   last_echo=echo, last_ciaddr=ciaddr, last_path=path, **records)


def _r_idle(state):
    """No frame's outcome survives an `advance`: the last reply is not re-reportable."""
    return _evolve(state, last_identity="none", last_event="none", last_reply="none",
                   last_counter="none", last_detail="none", last_note="none",
                   last_echo="none", last_ciaddr="0", last_path="none")


# --- RFC 2131 §4.3.2 / Table 4 classification ------------------------------


def classify_oracle(facts):
    """Table 4 as an explicit table over the three wire facts.

    Returns `(path, address)` for a frame the client state machines produce, and
    `(None, detail)` for a pair of fields Table 4 forbids. The `other_server` row is
    kept in the table even though `handle_request` answers it earlier, so the two
    implementations cannot disagree about a frame neither of them serves.

    Independence: this is a predicate over fact triples, written from Table 4's rows;
    `classify_step` is the if/elif chain `dhcp.rs` writes, in its document order.
    Neither calls the other, and `classify_report` visits every fact triple.
    """
    server, requested, ciaddr = facts
    zero = ciaddr is None
    if server == "other":
        return ("other_server", None)
    if server == "self" and requested is not None and zero:
        return ("selecting", requested)
    if server == "absent" and requested is not None and zero:
        return ("init_reboot", requested)
    if server == "absent" and requested is None and not zero:
        return ("renewing", ciaddr)
    if server == "self" and requested is not None and not zero:
        return (None, "server_identifier_with_ciaddr")
    if server == "absent" and requested is not None and not zero:
        return (None, "option_50_with_ciaddr")
    if server == "self":
        return (None, "server_identifier_without_option_50")
    return (None, "no_address_at_all")


def classify_step(facts):
    """The same classification as control flow, in `dhcp.rs`'s own order.

    Written as the source is written (54 first and answered before anything else, then
    the three shapes, then the contradictory pairs), so a divergence from
    `classify_oracle` has two independent authors behind it.
    """
    server, requested, ciaddr = facts
    if server == "other":
        return ("other_server", None)
    if server == "self":
        # Table 4 puts option 54 and a non-zero `ciaddr` at MUST NOT for the client, so
        # a frame carrying both is not a SELECTING frame this server may serve.
        if requested is None:
            return (None, "server_identifier_without_option_50")
        if ciaddr is not None:
            return (None, "server_identifier_with_ciaddr")
        return ("selecting", requested)
    if requested is not None:
        if ciaddr is not None:
            # RENEWING/REBINDING MUST NOT carry option 50 (Table 4).
            return (None, "option_50_with_ciaddr")
        return ("init_reboot", requested)
    if ciaddr is not None:
        # No option 54 and no option 50 with a set `ciaddr`: the renewing shape.
        return ("renewing", ciaddr)
    return (None, "no_address_at_all")


CLASSIFICATION_INVARIANTS = (
    "classification_matches_its_independent_executor",
    "selecting_names_the_requested_address",
    "init_reboot_names_the_requested_address",
    "renewing_names_the_ciaddr_and_never_needs_option_50",
    "a_ciaddr_with_option_50_is_never_served",
    "a_named_ciaddr_is_never_selecting",
    "a_server_identifier_without_option_50_is_never_served",
    "a_request_with_no_address_at_all_is_never_served",
    "every_declared_classification_outcome_is_reachable",
)


def classify_report():
    """Visit the whole Table 4 fact domain and check it against both implementations.

    This part of the model has a *declared product* for a domain rather than a
    reachable set, and it is exhaustive over it: 3 `option 54` values x 4 `option 50`
    values x 3 `ciaddr` values. Cheap enough (36 rows) that the report states it as a
    measurement, and closed enough that "every declared outcome is produced" is
    asserted rather than assumed.
    """
    counterexamples = []
    mismatches = 0
    produced = {}
    for facts in CLASSIFICATION_FACTS:
        declared = classify_oracle(facts)
        executed = classify_step(facts)
        outcome = declared[0] if declared[0] is not None else declared[1]
        produced[outcome] = produced.get(outcome, 0) + 1
        if declared != executed:
            mismatches += 1
            counterexamples.append(
                {"invariant": "classification_matches_its_independent_executor",
                 "facts": list(facts), "expected": list(declared),
                 "actual": list(executed)})
        path, detail = declared
        server, requested, ciaddr = facts
        if path == "selecting" and detail != requested:
            counterexamples.append({"invariant": "selecting_names_the_requested_address",
                                    "facts": list(facts), "address": detail})
        if path == "init_reboot" and detail != requested:
            counterexamples.append({"invariant": "init_reboot_names_the_requested_address",
                                    "facts": list(facts), "address": detail})
        if path == "renewing" and detail != ciaddr:
            counterexamples.append(
                {"invariant": "renewing_names_the_ciaddr_and_never_needs_option_50",
                 "facts": list(facts), "address": detail})
        if requested is not None and ciaddr is not None \
                and path in CLASSIFIED_PATHS:
            # Table 4 makes option 50 and a non-zero `ciaddr` mutually exclusive for
            # the client, so a frame carrying both is a defect no path may serve.
            counterexamples.append(
                {"invariant": "a_ciaddr_with_option_50_is_never_served",
                 "facts": list(facts), "path": path})
        if server == "self" and ciaddr is not None and path == "selecting":
            counterexamples.append({"invariant": "a_named_ciaddr_is_never_selecting",
                                    "facts": list(facts)})
        if server == "self" and requested is None and path in CLASSIFIED_PATHS:
            # Table 4 requires option 50 in every state that may name a server, so a
            # frame naming this server without one cannot be served.
            counterexamples.append(
                {"invariant": "a_server_identifier_without_option_50_is_never_served",
                 "facts": list(facts), "path": path})
        if server == "absent" and requested is None and ciaddr is None \
                and path is not None:
            counterexamples.append(
                {"invariant": "a_request_with_no_address_at_all_is_never_served",
                 "facts": list(facts), "path": path})
    declared_outcomes = set(CLASSIFICATION_DETAILS) | {"other_server"} \
        | set(CLASSIFIED_PATHS)
    missing = declared_outcomes - set(produced)
    if missing:
        counterexamples.append(
            {"invariant": "every_declared_classification_outcome_is_reachable",
             "missing": sorted(missing)})
    violated = {item["invariant"] for item in counterexamples}
    return {"status": "failed" if counterexamples else "passed",
            "coverage": {"facts": len(CLASSIFICATION_FACTS),
                         "server_facts": list(SERVER_FACTS),
                         "requested_facts": list(REQUESTED_FACTS),
                         "ciaddr_facts": list(CIADDR_FACTS),
                         "produced": produced,
                         "differential": {"enabled": True,
                                          "rows": len(CLASSIFICATION_FACTS),
                                          "mismatches": mismatches}},
            "invariants": {name: name not in violated
                           for name in CLASSIFICATION_INVARIANTS},
            "counterexamples": counterexamples}


# --- the declarative side: duties as a table -------------------------------


def request_oracle(state, item):
    """Declarative duty table; `request_step` is written from `dhcp.rs` instead."""
    kind = item["kind"]
    if kind == "advance":
        if item["now"] <= state.now:
            return state
        # Expiry is a *purge*: the record leaves the book's live view, and the memory
        # image keeps the past deadline until the next mutation, exactly like the
        # book's own map and the `dhcp_wire` half.
        return _r_idle(_evolve(state, now=item["now"]))
    if kind == "discover":
        return _offer_duty(state, item)
    if kind == "request":
        return _request_duty(state, item)
    if kind == "decline":
        return _decline_duty(state, item)
    if kind == "release":
        return _release_duty(state, item)
    return state


def _offer_duty(state, item):
    """The DISCOVER table: isolate, extend, or grant the first free address."""
    identity = _r_identity(item)
    record = _r_record(state, identity)
    echo = _r_echo(item)
    live = _r_alive(record, state.now)
    rows = (
        # §4.3.2: a NAK is only defined in reply to a REQUEST, so an isolated client's
        # DISCOVER is dropped with a named event and no reply.
        (live and record[0] == "quarantined",
         lambda: _reply(state, identity, "quarantined", "none", "quarantined",
                        "client_quarantined")),
        # A live reservation is extended, never shortened, and keeps its state.
        (live,
         lambda: _reply(state, identity, "offer", "offer", "offers", echo=echo,
                        **_r_set(identity, (record[0], record[1],
                                            max(record[2],
                                                state.now + OFFER_SECONDS),
                                            item["mac"])))),
        (True,
         lambda: _reply(state, identity, "offer", "offer", "offers", echo=echo,
                        **_r_set(identity, ("offered",
                                            _r_first_free(state, identity, state.now),
                                            state.now + OFFER_SECONDS, item["mac"])))),
    )
    for applies, outcome in rows:
        if applies:
            return outcome()


def _request_duty(state, item):
    """The REQUEST duty table, in `REQUEST_PRIORITY` order.

    Every row is a `(name, applies, outcome)` triple so the reader can check it against
    `REQUEST_PRIORITY` (which is the RFC's numbering) instead of against the executor.
    Rows are built lazily: only the first satisfied one is materialised, which keeps the
    matrix affordable while leaving the table complete.
    """
    identity = _r_identity(item)
    record = _r_record(state, identity)
    echo = _r_echo(item)
    live = _r_alive(record, state.now)
    path, detail = classify_oracle(
        (item["server"], item["requested"], item["ciaddr"]))
    address = detail
    leaseable = path is not None and _r_leaseable(address)
    conflict = _r_conflict(state, identity, address, state.now) if leaseable else None
    ciaddr = item["ciaddr"] or "0"
    commit = lambda **extra: _reply(  # noqa: E731 - one row factory
        state, identity, "ack", "ack", "acks", echo=echo, ciaddr=ciaddr, path=path,
        **_r_set(identity, ("bound", address, state.now + LEASE_SECONDS,
                            item["mac"])), **extra)
    rows = (
        # 1. Another server is named: §4.3.2 makes this frame not ours to answer, and
        #    the check precedes classification, so a forbidden shape here is not
        #    malformed.
        ("other_server", item["server"] == "other",
         lambda: _reply(state, identity, "other_server", "none", "other_server")),
        # 2. Table 4: a frame no client state machine produces gets no reply.
        ("classification", path is None,
         lambda: _reply(state, identity, "malformed", "none", "malformed", detail)),
        # 3. The pool: §4.3.2 makes the NAK the SHOULD answer on every path.
        ("pool", path is not None and not leaseable,
         lambda: _reply(state, identity, "nak", "nak", "naks",
                        "address_not_in_pool", echo=echo, path=path)),
        # 4. The address, before the asker: §4.3.2 and `leases.rs::request`.
        ("address_held", conflict is not None,
         lambda: _reply(state, identity, "nak", "nak", "naks", conflict,
                        echo=echo, path=path)),
        # 5. The client's own quarantine outranks the path.
        ("client_quarantined", path is not None and live
         and record[0] == "quarantined",
         lambda: _reply(state, identity, "nak", "nak", "naks",
                        "client_quarantined", echo=echo, path=path)),
        # 6. Silence: §4.3.2's MUST for an unknown INIT-REBOOT client and the
        #    registered design choice for an unknown renewing one. Never a NAK: §4.4.5
        #    makes a NAK restart a working client's configuration.
        ("silence", path is not None and path != "selecting" and not live,
         lambda: _reply(state, identity, "silent", "none", "silent",
                        "init_reboot_unknown" if path == "init_reboot"
                        else "renew_unknown", path=path)),
        # 7. A record naming a different address: §4.3.2's correctness check.
        #    SELECTING is excluded -- there the client answers an offer and is moving.
        ("address_mismatch", path is not None and path != "selecting" and live
         and record[1] != address,
         lambda: _reply(state, identity, "nak", "nak", "naks", "address_mismatch",
                        echo=echo, path=path)),
        # 8. Commit. §4.3.2 RENEWING asks for an ACK "regardless"; the window is
        #    extended because there is nothing to decline, and Table 3 makes the ACK
        #    echo `ciaddr`.
        ("commit", path is not None, commit),
    )
    # The table is asserted against `REQUEST_PRIORITY` at the seam it documents: a row
    # whose name or position drifts would make the declared order a comment rather than
    # a contract. It is a tuple comparison (microseconds) against a table that costs
    # millions of pairs, so the check is free where it matters.
    if tuple(name for name, _, _ in rows) != REQUEST_PRIORITY:
        raise AssertionError(
            "the REQUEST duty table drifted from REQUEST_PRIORITY: "
            f"{tuple(name for name, _, _ in rows)} != {REQUEST_PRIORITY}")
    for _, applies, outcome in rows:
        if applies:
            return outcome()
    return state


def _decline_duty(state, item):
    identity = _r_identity(item)
    record = _r_record(state, identity)
    address = item["address"]
    if not _r_match(record, address):
        return _reply(state, identity, "declined_unknown_lease", "none", "none",
                      "no_matching_lease")
    return _reply(state, identity, "declined", "none", "none",
                  **_r_set(identity, ("quarantined", address,
                                      state.now + QUARANTINE_SECONDS, record[3])))


def _release_duty(state, item):
    identity = _r_identity(item)
    record = _r_record(state, identity)
    address = item["ciaddr"]
    if address is None:
        # RFC 2131 Table 5 puts `requested IP address` at MUST NOT for a RELEASE and
        # §4.3.2 identifies the lease by `ciaddr`; a frame with neither identifies
        # nothing, so it is malformed rather than a released unknown lease.
        return _reply(state, identity, "malformed", "none", "malformed",
                      "release_without_ciaddr")
    note = "release_ignores_option_50" if item["requested"] is not None else "none"
    if not _r_match(record, address):
        # The address is still identified unambiguously, so the release is attempted
        # and reported as unknown; the Table 5 defect is a note, not an absorption.
        return _reply(state, identity, "released_unknown_lease", "none", "none",
                      "no_matching_lease", note=note)
    return _reply(state, identity, "released", "none", "none", note=note,
                  **_r_set(identity, ("none", "", 0, "")))


# --- the imperative side: `dhcp.rs`'s own order -----------------------------


def request_step(state, item, mutants=()):
    """Imperative executor, differentially checked against `request_oracle`.

    Written from `dhcp.rs`'s control flow and `leases.rs::request`'s order rather than
    from the oracle's row table: dispatch on the frame kind, then -- for a REQUEST --
    another server, the Table 4 shape, the pool, the identity's record (address
    reasons, client quarantine, path silence, address correctness), then the commit.

    Each mutant is an explicit branch carrying the defect and its RFC citation, so a
    divergence from the oracle is a readable deviation at a named seam instead of a
    flag threaded through the contract. `identity` and `echo` are threaded explicitly
    because RFC 2131 §4.2 (which record a frame addresses) and RFC 6842 §3 (which
    bytes a reply must carry) are *different* obligations: a mutant of one must not
    silently change the other.
    """
    kind = item["kind"]
    if kind not in ("discover", "request", "decline", "release", "advance"):
        return state
    if kind == "advance":
        if item["now"] <= state.now:
            return state
        return _r_idle(_evolve(state, now=item["now"]))
    identity = _r_identity(item)
    echo = _r_echo(item)
    # --- identity (RFC 2131 §4.2) -----------------------------------------
    if "request-identity-always-chaddr" in mutants and item.get("cid") is not None:
        # `chaddr` used even though the client supplied a client identifier.
        identity = "hw"
    elif "request-identity-always-client-id" in mutants and item.get("cid") is None:
        # An identifier fabricated for a client that sent none.
        identity = "cid"
    # --- echo (RFC 6842 §3) ----------------------------------------------
    elif "request-client-id-never-echoed" in mutants and item.get("cid") is not None:
        echo = "none"
    elif "request-client-id-echoed-when-absent" in mutants \
            and item.get("cid") is None:
        echo = CLIENT_IDENTIFIERS[0]
    record = _r_record(state, identity)
    live = _r_alive(record, state.now)
    if kind == "discover":
        if live and record[0] == "quarantined":
            # §4.3.2: a NAK is only defined in reply to a REQUEST, so an isolated
            # client's DISCOVER is dropped with a named event and no reply.
            return _reply(state, identity, "quarantined", "none", "quarantined",
                          "client_quarantined")
        if live:
            # A live reservation is extended, never shortened, and keeps its state.
            return _reply(state, identity, "offer", "offer", "offers", echo=echo,
                          **_r_set(identity, (record[0], record[1],
                                              max(record[2],
                                                  state.now + OFFER_SECONDS),
                                              item["mac"])))
        # A free address always exists here: two record slots, two addresses, and the
        # asking identity's own (dead) record never counts as a conflict. Capacity is
        # `lease_book`'s dimension (`pool_exhausted` there has three clients), so this
        # half does not duplicate the seam -- the suite pins that the free-address
        # search is total over the reachable set instead.
        candidate = _r_first_free(state, identity, state.now)
        return _reply(state, identity, "offer", "offer", "offers", echo=echo,
                      **_r_set(identity, ("offered", candidate,
                                          state.now + OFFER_SECONDS, item["mac"])))
    if kind == "decline":
        address = item["address"]
        if not _r_match(record, address):
            return _reply(state, identity, "declined_unknown_lease", "none", "none",
                          "no_matching_lease")
        return _reply(state, identity, "declined", "none", "none",
                      **_r_set(identity, ("quarantined", address,
                                          state.now + QUARANTINE_SECONDS,
                                          record[3])))
    if kind == "release":
        # §4.3.2 / Table 5: `ciaddr` identifies the lease and option 50 is a client
        # defect this server must not honour.
        if "request-release-option-50-wins" in mutants and item["requested"] is not None:
            address = item["requested"]
            note = "none"
        else:
            address = item["ciaddr"]
            note = ("release_ignores_option_50" if item["requested"] is not None
                    else "none")
        if address is None:
            return _reply(state, identity, "malformed", "none", "malformed",
                          "release_without_ciaddr")
        if not _r_match(record, address):
            # The address is still identified unambiguously, so the release is
            # attempted and reported as unknown: the Table 5 defect is a note.
            return _reply(state, identity, "released_unknown_lease", "none", "none",
                          "no_matching_lease", note=note)
        return _reply(state, identity, "released", "none", "none", note=note,
                      **_r_set(identity, ("none", "", 0, "")))
    # REQUEST.
    facts = (item["server"], item["requested"], item["ciaddr"])
    if "request-other-server-answered" in mutants and facts[0] == "other":
        # §4.3.2: this frame belongs to another server, and answering it is the double
        # ACK the rule exists to prevent.
        path = "selecting"
        address = item["requested"] if item["requested"] is not None \
            else item["ciaddr"]
    else:
        if facts[0] == "other":
            return _reply(state, identity, "other_server", "none", "other_server")
        path, address = classify_step(facts)
    if "request-renew-needs-option-50" in mutants and path == "renewing":
        # P0-1: a spec-conforming renewal refused as a malformed frame.
        return _reply(state, identity, "malformed", "none", "malformed",
                      "no_address_at_all")
    if "request-rebinding-not-served" in mutants and path == "renewing" \
            and item.get("channel") == "broadcast":
        # Only the unicast presentation is served, so a REBINDING client is dropped.
        return _reply(state, identity, "malformed", "none", "malformed",
                      "no_address_at_all")
    if path is None and "request-malformed-shape-answered" not in mutants:
        return _reply(state, identity, "malformed", "none", "malformed", address)
    if path is None:
        # Commits a binding out of a shape Table 4 forbids.
        path = "selecting"
        address = item["requested"] if item["requested"] is not None \
            else item["ciaddr"]
    if not _r_leaseable(address):
        if "request-unleaseable-address-accepted" not in mutants:
            # §4.3.2: the NAK is the SHOULD answer on every path.
            return _reply(state, identity, "nak", "nak", "naks",
                          "address_not_in_pool", echo=echo, path=path)
        # The defect: an address the pool cannot lease is committed anyway, so a
        # client can be bound to an address this server would refuse to offer.
        return _reply(state, identity, "ack", "ack", "acks", echo=echo,
                      ciaddr=item["ciaddr"] or "0", path=path,
                      **_r_set(identity, ("bound", address,
                                          state.now + LEASE_SECONDS, item["mac"])))
    if "request-address-reasons-yield-to-path" in mutants and path == "renewing":
        # §4.3.2/`leases.rs::request`: address reasons outrank the path. The defect is
        # consulting them only where the author remembered to.
        conflict = None
    else:
        conflict = _r_conflict(state, identity, address, state.now)
    if conflict is not None:
        return _reply(state, identity, "nak", "nak", "naks", conflict,
                      echo=echo, path=path)
    if live and record[0] == "quarantined":
        return _reply(state, identity, "nak", "nak", "naks", "client_quarantined",
                      echo=echo, path=path)
    if not live and path != "selecting":
        # §4.3.2's MUST (INIT-REBOOT) and the registered design choice (RENEWING):
        # silence, never a NAK (§4.4.5 makes a NAK restart a working client).
        silent_detail = "init_reboot_unknown" if path == "init_reboot" \
            else "renew_unknown"
        if "request-init-reboot-unknown-acks" in mutants and path == "init_reboot":
            # P0-2: the MUST violated by creating the binding silence forbids.
            pass
        elif "request-renew-unknown-commits" in mutants and path == "renewing":
            pass
        elif "request-init-reboot-unknown-naks" in mutants and path == "init_reboot":
            return _reply(state, identity, "nak", "nak", "naks", "address_mismatch",
                          echo=echo, path=path)
        elif "request-renew-unknown-naks" in mutants and path == "renewing":
            return _reply(state, identity, "nak", "nak", "naks", "address_mismatch",
                          echo=echo, path=path)
        elif "request-silent-counted-as-nak" in mutants:
            # The silence is right; its accounting collapses it into a NAK.
            return _reply(state, identity, "silent", "none", "naks", silent_detail,
                          path=path)
        elif "request-silent-treated-as-lease-error" in mutants:
            # A protocol outcome booked as a server fault.
            return _reply(state, identity, "silent", "none", "lease_errors",
                          "no_matching_lease", path=path)
        else:
            return _reply(state, identity, "silent", "none", "silent", silent_detail,
                          path=path)
        # The two "commit anyway" mutants fall through to the commit below, which is
        # exactly the divergence they stand for.
        address = address
    if live and path != "selecting" and record[1] != address \
            and "request-renewal-naming-a-foreign-address-acks" not in mutants:
        # §4.3.2's correctness check; SELECTING is excluded because there the client
        # answers an offer and is simply moving.
        return _reply(state, identity, "nak", "nak", "naks", "address_mismatch",
                      echo=echo, path=path)
    if "request-renew-does-not-extend" in mutants and live:
        deadline = record[2]
    else:
        deadline = state.now + LEASE_SECONDS
    if "request-ack-carries-zero-ciaddr" in mutants and item["ciaddr"] is not None:
        # Table 3: the ACK carries "'ciaddr' from DHCPREQUEST or 0", and a renewing
        # client matches the ACK to its REQUEST by it.
        return _reply(state, identity, "ack", "ack", "acks", echo=echo, ciaddr="0",
                      path=path,
                      **_r_set(identity, ("bound", address, deadline, item["mac"])))
    return _reply(state, identity, "ack", "ack", "acks", echo=echo,
                  ciaddr=item["ciaddr"] or "0", path=path,
                  **_r_set(identity, ("bound", address, deadline, item["mac"])))


REQUEST_INVARIANTS = (
    "request_vocabulary_is_closed",
    "records_keep_declared_states",
    "a_commit_never_takes_an_address_the_other_record_holds_live",
    "identifier_source_is_the_identity",
    "a_chaddr_change_under_a_client_identifier_reuses_the_record",
    "option_61_is_echoed_exactly_when_the_client_sent_one",
    "the_silent_counter_is_isolated",
    "a_renewing_request_with_a_record_is_acknowledged_and_extended",
    "renewing_is_never_a_malformed_frame",
    "rebinding_is_served_like_renewing",
    "an_unknown_init_reboot_is_silent",
    "an_unknown_renewal_is_silent_not_a_nak",
    "silence_commits_no_lease",
    "a_malformed_shape_is_dropped_without_a_reply",
    "a_request_naming_another_server_is_not_answered",
    "address_reasons_outrank_the_request_path",
    "a_renewal_naming_a_foreign_address_is_a_nak",
    "an_unleaseable_address_is_refused_with_a_nak",
    "ack_carries_the_client_ciaddr_and_a_nak_does_not",
    "a_quarantined_client_is_naked",
    "release_identifies_the_lease_by_ciaddr_not_option_50",
    "decline_quarantines_only_a_matching_lease",
    "an_offer_never_shortens_a_reservation",
)


def request_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive)."""
    failures = []
    kind = item["kind"]
    identity = _r_identity(item)
    if (after.last_event not in REQUEST_OUTCOMES
            or after.last_reply not in REQUEST_REPLIES
            or after.last_counter not in REQUEST_COUNTERS + ("none",)
            or after.last_detail not in REQUEST_DETAILS
            or after.last_note not in RELEASE_NOTES
            or after.last_path not in CLASSIFIED_PATHS + ("none",)
            or after.last_identity not in IDENTITY_SOURCES + ("none",)
            or kind not in ("discover", "request", "decline", "release", "advance")):
        # Closure of all six declared vocabularies. A free-form counter or detail would
        # make every rule quantified over them vacuous.
        failures.append("request_vocabulary_is_closed")
    for _, record in _r_slots(after):
        if record[0] not in REQUEST_RECORD_STATES:
            failures.append("records_keep_declared_states")
        if record[0] == "none" and record[1] != "":
            failures.append("records_keep_declared_states")
    if kind in ("discover", "request") and after.last_reply in ("offer", "ack"):
        # The address a commit grants may not be one the other identity source holds
        # live -- unless this identity already held it (then the commit extended an
        # existing grant). `lease_book`'s `free_for` is the same rule one level down;
        # here it has to hold across the two identity slots RFC 2131 §4.2 creates, or
        # option 61 becomes a way to hand one address to two clients.
        granted = _r_record(after, identity)
        other = "cid" if identity == "hw" else "hw"
        previous = _r_record(before, identity)
        already_held = _r_alive(previous, before.now) and previous[1] == granted[1]
        if not already_held and _r_alive(granted, after.now) \
                and _r_alive(_r_record(after, other), after.now) \
                and _r_record(after, other)[1] == granted[1]:
            failures.append("a_commit_never_takes_an_address_the_other_record_holds_live")
    if kind in ("discover", "request", "decline", "release"):
        other = "cid" if identity == "hw" else "hw"
        if _r_record(after, other) != _r_record(before, other):
            # RFC 2131 §4.2: the client identifier is the identity when present and
            # `chaddr` otherwise, so a frame filed under one source may not read, move
            # or release the other source's record.
            failures.append("identifier_source_is_the_identity")
        if after.last_identity != identity:
            failures.append("identifier_source_is_the_identity")
        # RFC 6842 §3: echo exactly and only when the client sent one. Checked on every
        # frame that produced a reply, and on every frame that did not.
        expected_echo = _r_echo(item) if after.last_reply != "none" else "none"
        if after.last_echo != expected_echo:
            failures.append("option_61_is_echoed_exactly_when_the_client_sent_one")
    if kind == "discover" and item.get("cid") is not None \
            and after.last_event == "offer":
        previous = _r_record(before, identity)
        if item["mac"] != previous[3] and _r_alive(previous, before.now) \
                and _r_record(after, identity)[1] != previous[1]:
            # The same client identifier on a changed `chaddr` addresses the same
            # record. A DISCOVER never moves a client (that would be churn in the
            # operator's lease table), so the offer must name the address the
            # identifier already had -- §4.2: the identifier, not the hardware
            # address, is the key. (A REQUEST *may* move, but only on SELECTING, where
            # the client is answering an offer for the address it now names; that
            # case is `request_renewal_binds_the_requested_address`.)
            failures.append(
                "a_chaddr_change_under_a_client_identifier_reuses_the_record")
    # The silent counter's isolation: silence is charged to `silent` and nothing else,
    # and `silent` is charged to silence and nothing else (RFC 1542 §1.2 asks for the
    # counter; §4.3.2 asks for the silence).
    if after.last_event == "silent" and after.last_counter != "silent":
        failures.append("the_silent_counter_is_isolated")
    if after.last_counter == "silent" and after.last_event != "silent":
        failures.append("the_silent_counter_is_isolated")
    if after.last_event == "silent" and (
            _r_record(after, "hw"), _r_record(after, "cid")) != (
                _r_record(before, "hw"), _r_record(before, "cid")):
        # The teeth of §4.3.2's MUST: silence is not "answer later with a lease".
        failures.append("silence_commits_no_lease")
    if kind == "discover" and after.last_event == "offer":
        previous = _r_record(before, identity)
        if _r_alive(previous, before.now) and _r_record(after, identity)[2] < max(
                previous[2], before.now + OFFER_SECONDS):
            failures.append("an_offer_never_shortens_a_reservation")
    if kind == "request":
        path, detail = classify_oracle(
            (item["server"], item["requested"], item["ciaddr"]))
        address = detail if path is not None else None
        record_before = _r_record(before, identity)
        live_before = _r_alive(record_before, before.now)
        if path is None and item["server"] != "other":
            if after.last_event != "malformed" or after.last_reply != "none" \
                    or after.last_counter != "malformed":
                failures.append("a_malformed_shape_is_dropped_without_a_reply")
            if _r_record(after, identity) != record_before:
                failures.append("a_malformed_shape_is_dropped_without_a_reply")
        if item["server"] == "other":
            if after.last_event != "other_server" or after.last_reply != "none" \
                    or after.last_counter != "other_server":
                failures.append("a_request_naming_another_server_is_not_answered")
        if path == "renewing" and after.last_event == "malformed":
            # §4.3.2 RENEWING/REBINDING: no option 50 is the *correct* shape.
            failures.append("renewing_is_never_a_malformed_frame")
        if path == "renewing" and item.get("channel") == "broadcast" \
                and after.last_path != "renewing":
            failures.append("rebinding_is_served_like_renewing")
        if path is not None and _r_leaseable(address):
            conflict = _r_conflict(before, identity, address, before.now)
            if conflict is not None:
                if after.last_event != "nak" or after.last_detail != conflict:
                    failures.append("address_reasons_outrank_the_request_path")
            elif live_before and record_before[0] == "quarantined":
                if after.last_event != "nak" \
                        or after.last_detail != "client_quarantined":
                    failures.append("a_quarantined_client_is_naked")
            elif not live_before and path != "selecting":
                # §4.3.2's MUST for INIT-REBOOT, the registered design choice for a
                # renewal: silence, no reply, no commit, the dedicated counter.
                expected = "init_reboot_unknown" if path == "init_reboot" \
                    else "renew_unknown"
                name = "an_unknown_init_reboot_is_silent" if path == "init_reboot" \
                    else "an_unknown_renewal_is_silent_not_a_nak"
                if after.last_event != "silent" or after.last_reply != "none" \
                        or after.last_detail != expected:
                    failures.append(name)
            elif live_before and path != "selecting" \
                    and record_before[1] != address:
                if after.last_event != "nak" \
                        or after.last_detail != "address_mismatch":
                    failures.append("a_renewal_naming_a_foreign_address_is_a_nak")
            elif live_before and path in ("renewing", "init_reboot") \
                    and record_before[1] == address:
                # §4.3.2: extend, and Table 3 puts the client's `ciaddr` in the ACK.
                if after.last_event != "ack":
                    failures.append(
                        "a_renewing_request_with_a_record_is_acknowledged_and_extended")
                else:
                    renewed = _r_record(after, identity)
                    if renewed[0] != "bound" or renewed[1] != address \
                            or renewed[2] != after.now + LEASE_SECONDS:
                        failures.append(
                            "a_renewing_request_with_a_record_is_acknowledged_and_extended")
        if path in CLASSIFIED_PATHS and not _r_leaseable(address):
            if after.last_event != "nak" or after.last_detail != "address_not_in_pool":
                failures.append("an_unleaseable_address_is_refused_with_a_nak")
        # Table 3: an ACK carries the REQUEST's `ciaddr`; a NAK carries zero.
        if after.last_reply == "ack" and after.last_ciaddr != (item["ciaddr"] or "0"):
            failures.append("ack_carries_the_client_ciaddr_and_a_nak_does_not")
        if after.last_reply == "nak" and after.last_ciaddr != "0":
            failures.append("ack_carries_the_client_ciaddr_and_a_nak_does_not")
    if kind == "release":
        address = item["ciaddr"]
        record_before = _r_record(before, identity)
        if address is None:
            if after.last_event != "malformed" \
                    or after.last_detail != "release_without_ciaddr":
                failures.append(
                    "release_identifies_the_lease_by_ciaddr_not_option_50")
        else:
            # Table 5: option 50 is a MUST NOT for a RELEASE, so the lease is the
            # `ciaddr` one and the defect is only a note.
            if after.last_note != ("release_ignores_option_50"
                                   if item["requested"] is not None else "none"):
                failures.append(
                    "release_identifies_the_lease_by_ciaddr_not_option_50")
            if _r_match(record_before, address):
                if after.last_event != "released" \
                        or _r_record(after, identity)[0] != "none":
                    failures.append(
                        "release_identifies_the_lease_by_ciaddr_not_option_50")
            elif after.last_event != "released_unknown_lease":
                failures.append(
                    "release_identifies_the_lease_by_ciaddr_not_option_50")
    if kind == "decline":
        address = item["address"]
        record_before = _r_record(before, identity)
        if _r_match(record_before, address):
            if after.last_event != "declined" \
                    or _r_record(after, identity)[0] != "quarantined" \
                    or _r_record(after, identity)[1] != address:
                failures.append("decline_quarantines_only_a_matching_lease")
        elif after.last_event != "declined_unknown_lease" \
                or _r_record(after, identity) != record_before:
            failures.append("decline_quarantines_only_a_matching_lease")
    return failures


def request_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    frames = kind in ("discover", "request", "decline", "release")
    if mutant == "request-identity-always-chaddr":
        return frames and item.get("cid") is not None
    if mutant == "request-identity-always-client-id":
        return frames and item.get("cid") is None
    if mutant == "request-client-id-never-echoed":
        return frames and item.get("cid") is not None
    if mutant == "request-client-id-echoed-when-absent":
        return frames and item.get("cid") is None
    if mutant == "request-release-option-50-wins":
        return kind == "release" and item["requested"] is not None
    if kind != "request":
        return False
    path = classify_oracle((item["server"], item["requested"], item["ciaddr"]))[0]
    if mutant == "request-renew-needs-option-50":
        return path == "renewing"
    if mutant == "request-rebinding-not-served":
        return path == "renewing" and item.get("channel") == "broadcast"
    if mutant == "request-malformed-shape-answered":
        return path is None
    if mutant == "request-other-server-answered":
        return item["server"] == "other"
    if mutant == "request-address-reasons-yield-to-path":
        return path == "renewing"
    if mutant in ("request-init-reboot-unknown-acks",
                  "request-init-reboot-unknown-naks"):
        return path == "init_reboot"
    if mutant in ("request-renew-unknown-commits", "request-renew-unknown-naks"):
        return path == "renewing"
    if mutant in ("request-silent-counted-as-nak",
                  "request-silent-treated-as-lease-error"):
        return path in ("init_reboot", "renewing")
    if mutant in ("request-renewal-naming-a-foreign-address-acks",
                  "request-renew-does-not-extend"):
        return path in ("init_reboot", "renewing")
    if mutant == "request-ack-carries-zero-ciaddr":
        return item["ciaddr"] is not None
    if mutant == "request-unleaseable-address-accepted":
        return item["requested"] == OUTSIDE
    return False


# =========================================================================
# Configuration gate: the lease path is an absolute identity
# =========================================================================
#
# This half models `config.rs`'s `LanConfig::validate`, because B6 is a defect the
# *service* can never exhibit: a relative `lan.lease_path` is refused before a
# `LanPlan` exists, so there is no lifecycle transition in which the collision
# could happen. What can happen is the configuration being accepted, and that is
# where the model sits.
#
# The fact being checked is a relation between three pure functions:
#
# * the **identity** the slice is assigned, `lock_path(lease_path)` for the
#   cross-process lock and `lease_digest(lease_path)` for the netfilter owner
#   comment. Both are functions of the *spelling* only, deliberately without
#   canonicalisation (`nat.rs` argues why: `LanPlan` is a pure contract).
# * the **file** `open(2)` reaches, which is a function of spelling *and* the
#   process's working directory. That is the whole of the defect: one spelling
#   names one identity but several files, one per directory a gateway is started
#   from.
# * the **configuration verdict**, which must be `refused` exactly when the
#   identity does not determine the file.
#
# A slice is therefore `identified` when its spelling is absolute — one spelling,
# one file, wherever the process runs — and `collided` when it is relative. The
# two working directories are modelled as a *declared two-element vocabulary*
# rather than an unconstrained set: the defect needs exactly two to exist, and a
# third adds pairs without adding a decision.

# The two working directories a gateway may be started from. Two is the minimum
# that makes "same identity, different file" observable at all.
WORKDIRS = ("a", "b")
# The network namespace *incarnations* a gateway may be started in, and the default
# record each one resolves to. Three, and the third is what B8 needs:
#
# * `a` and `b` are two namespaces with two inode numbers -- B7's dimension;
# * `c` is a **second incarnation of `a`'s inode**: the kernel hands an nsfs inode
#   number back when a namespace dies, so a later `unshare -n` reports `a`'s inode
#   with another cookie. Measured on this host: `4026532924` twice inside one boot,
#   cookies `14494`/`14517`. `/run` outlives the namespace, so before B8 the default
#   record of the dead incarnation was the default record of the live one.
#
# Two was the minimum for B7 (same config, different resource); **three** is the
# minimum for B8, because the collision needs one inode to appear twice. The inode
# numbers and cookies are the shape a real host produces (`/proc/self/ns/net` is
# `net:[4026531833]` for the initial namespace on every boot of this kernel series;
# `SO_NETNS_COOKIE` is `7` there and a few thousand in a fresh namespace).
PLAN_NAMESPACES = ("a", "b", "c")
RECORD_PATH_ORACLE = {
    "a": "/run/loimi/forwarding-4026533011-14330.toml",
    "b": "/run/loimi/forwarding-4026533012-14331.toml",
    # Same inode as `a`, another incarnation: the cookie is the only part of the
    # name that differs, and it is the only part that *can* differ.
    "c": "/run/loimi/forwarding-4026533011-14336.toml",
}
# The inode each declared incarnation reports. `a` and `c` agree on purpose; that is
# the reuse B8 measured, and it is what makes the cookie load-bearing rather than
# decorative.
NAMESPACE_INODES = {"a": "4026533011", "b": "4026533012", "c": "4026533011"}
NAMESPACE_COOKIES = {"a": "14330", "b": "14331", "c": "14336"}
SPELLINGS = ("absolute", "relative")
# What the configuration stage does with each spelling.
CONFIG_VERDICTS = ("accepted", "refused")
CONFIG_REASONS = ("none", "config_lan_lease_path_relative")


@dataclass(frozen=True)
class ConfigState:
    """One `[lan].lease_path` spelling and what the configuration stage did with it.

    `identity` is the lock/digest key (a function of the spelling alone) and
    `file` is the file the process would open (a function of the spelling and the
    working directory it was started from). Keeping them as two separate fields
    is the point: with an absolute spelling the pair is a bijection, and with a
    relative one `identity` stops determining `file`, which is exactly the state
    the configuration stage must refuse rather than admit.

    `verdict`/`reason` are what `LanConfig::validate` returned. `observations`
    counts `status` reads so "a refused configuration produces no plan" can be
    stated about a call that ran rather than assumed.

    `accepted_relative` is the *mutant* dimension made a value: the defect is not
    "a relative path exists" but "the gate let one through", so the model carries
    the verdict and lets the invariant relate it to the identity/file pair.
    """

    spelling: str = "absolute"
    workdir: str = "a"
    identity: str = "lock:/run/loimi/leases.toml"
    file: str = "/run/loimi/leases.toml"
    # B7: the record path the plan resolves, and the namespace it belongs to.
    #
    # B6 refused a spelling whose identity does not determine the *lease* file. B7 is
    # the same shape one resource over: with no `lan.forwarding_state_path`, the
    # record path is a function of the network namespace, so a plan that resolved the
    # default *before* knowing its namespace would give every namespace one record --
    # and two namespaces sharing a record is the adoption B7 measured. The half
    # therefore carries both halves of the relation: the plan's namespace and the
    # record it names.
    netns: str = "a"
    record_path: str = "/run/loimi/forwarding-4026533011.toml"
    verdict: str = "accepted"
    reason: str = "none"
    plan_exists: bool = True
    observations: int = 0
    refusals: int = 0


# The identity of the absolute spelling. A literal, not a computation: this half
# checks the *relation* between identity and file, and a value derived by the same
# code under test would make the relation true by construction.
ABSOLUTE_SPELLING = "/run/loimi/leases.toml"

# The **independent oracle** for this half: the declared bijection, written from
# docs/product/v0.3.0-lan-design.md §1's B6 rule and from `nat.rs`'s argument that
# the identity is a function of the configured spelling with no canonicalisation.
#
# It exists because the differential is structurally blind here: `config_oracle`
# and `config_step` both call `config_identity`/`config_file`/`config_verdict`, so
# a defect *shared by those three* produces `mismatches=0` on both sides (the test
# review's §3.2 injection: "a relative spelling's identity diverges with the
# working directory" passed with `status=passed`). The tables below never call the
# functions under test, which is what turns that injection into a red invariant.
IDENTITY_ORACLE = {
    "absolute": "lock:" + ABSOLUTE_SPELLING,
    # The configured spelling, verbatim: two configs that spell one file two ways
    # are two slices (`nat.rs` §"Why the lease file is part of the identity").
    "relative": "lock:lan-leases.toml",
}
FILE_ORACLE = {
    ("absolute", "a"): ABSOLUTE_SPELLING,
    ("absolute", "b"): ABSOLUTE_SPELLING,
    ("relative", "a"): "/srv/loimi-a/lan-leases.toml",
    ("relative", "b"): "/srv/loimi-b/lan-leases.toml",
}


def config_record_path_oracle(netns):
    """The default record path the contract assigns to one namespace.

    Written from `netns.rs`: the default name carries the namespace inode, so two
    namespaces never share it. A plan whose `record_path` came from anywhere else --
    a fixed `/run/loimi/forwarding.toml`, or the path resolved before the namespace
    was known -- contradicts this table, which is the B7 collision in its most
    literal form.
    """
    return RECORD_PATH_ORACLE[netns]


def config_record_collision_oracle(netns):
    """`True` when this namespace's default record is one another namespace also names."""
    return len({RECORD_PATH_ORACLE[other] for other in PLAN_NAMESPACES}) < len(
        PLAN_NAMESPACES)


def config_incarnation_oracle(netns):
    """The `(inode, cookie)` a declared incarnation reports, from the table.

    Two namespaces may agree on the inode -- `a` and `c` do, on purpose -- and must
    never agree on the cookie. That relation is what B8 added, and writing it as a
    table rather than a computation is what lets an invariant notice a build whose
    resolution and whose table drifted together.
    """
    return (NAMESPACE_INODES[netns], NAMESPACE_COOKIES[netns])


def config_reincarnated_pair():
    """The two declared namespaces that share an inode: B8's collision partner."""
    by_inode = {}
    for netns in PLAN_NAMESPACES:
        by_inode.setdefault(NAMESPACE_INODES[netns], []).append(netns)
    return sorted(tuple(sorted(names)) for names in by_inode.values()
                  if len(names) > 1)


def config_reincarnation_collision_oracle():
    """`True` when two incarnations of one inode would resolve to one record.

    The B8 defect in its most literal form: the record name carries the inode but not
    the cookie, so a dead incarnation's record sits exactly where the live one's
    default points.
    """
    for first, second in config_reincarnated_pair():
        if RECORD_PATH_ORACLE[first] == RECORD_PATH_ORACLE[second]:
            return True
    return False


def config_identity_oracle(spelling):
    """The identity the contract assigns to one spelling, from the declared table.

    Not `config_identity`: the point of an oracle is that the value under test does
    not produce it. A spelling that acquired *two* identities across the declared
    working directories would contradict this table, which is the collision B6
    refuses.
    """
    return IDENTITY_ORACLE[spelling]


def config_files_oracle(spelling):
    """Every file `open(2)` reaches for one spelling, over the declared workdirs."""
    return frozenset(FILE_ORACLE[(spelling, workdir)] for workdir in WORKDIRS)


def config_collision_oracle(spelling):
    """`True` when one identity names several files: the whole of B6, stated purely."""
    return len(config_files_oracle(spelling)) > 1


def config_identity(spelling, workdir):
    """The lock/digest key for a spelling: the spelling itself, no canonicalisation."""
    if spelling == "absolute":
        return "lock:" + ABSOLUTE_SPELLING
    return "lock:lan-leases.toml"


def config_file(spelling, workdir):
    """The file `open(2)` would reach: spelling resolved against the working directory."""
    if spelling == "absolute":
        return ABSOLUTE_SPELLING
    return "/srv/loimi-" + workdir + "/lan-leases.toml"


def config_verdict(spelling):
    """`LanConfig::validate`'s decision, stated independently of the state image."""
    if spelling == "absolute":
        return "accepted", "none"
    return "refused", "config_lan_lease_path_relative"


def config_initial(spelling="absolute", workdir="a", netns="a"):
    """A fresh process reading one configured spelling from one working directory.

    The arguments are the two facts a process inherits rather than chooses: how the
    operator spelled the path and where the process was started. The default is the
    clean case — an absolute spelling, accepted, with identity and file agreeing.
    ``spelling="relative"`` is the B6 candidate: it is *representable*, and the gate
    must refuse it, which is what makes the refusal a decision rather than an
    impossibility.
    """
    verdict, reason = config_verdict(spelling)
    return ConfigState(
        spelling=spelling, workdir=workdir, netns=netns,
        identity=config_identity(spelling, workdir),
        file=config_file(spelling, workdir),
        record_path=config_record_path_oracle(netns),
        verdict=verdict, reason=reason,
        plan_exists=(verdict == "accepted"))


def config_event_space():
    """Every spelling crossed with every working directory, plus the reads.

    A `validate` event re-runs the configuration gate in a directory the process
    may have been started from (`chdir`-equivalent restart), and a `status` event
    observes the resulting slice without touching it. Both are needed: the first is
    how a collided configuration becomes *reachable* rather than stated, and the
    second is how "a refused configuration has no plan to observe" is a transition
    the matrix actually visits.
    """
    # The namespace is part of the payload because it is a fact a process inherits
    # rather than chooses, exactly like its working directory: `unshare -n` before
    # exec is the same shape as `cd` before exec, and both decide what the config
    # resolves to.
    events = [{"kind": "validate", "spelling": spelling, "workdir": workdir,
               "netns": netns}
              for spelling in SPELLINGS for workdir in WORKDIRS
              for netns in PLAN_NAMESPACES]
    events += [{"kind": "status"}]
    return events


def config_oracle(state, item):
    """Declarative configuration rule; the *verdict* is the whole contract."""
    kind = item["kind"]
    if kind == "status":
        # A read: it observes whether a plan exists and moves nothing else. A refused
        # configuration has no plan, so the read may not invent one.
        return _evolve(state, observations=state.observations + 1,
                       plan_exists=(state.verdict == "accepted"))
    spelling = item["spelling"]
    verdict, reason = config_verdict(spelling)
    if verdict == "refused":
        # A refused configuration never reaches a plan: the refusal is what keeps
        # the identity from being published at all -- and no plan means no record
        # path either, so the namespace fields stay where they were.
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       verdict=verdict, reason=reason, plan_exists=False,
                       refusals=state.refusals + 1)
    # A published plan resolves its default record path **in the namespace it was
    # built in**. That is the whole of B7's config half: the path is a function of
    # (configuration, namespace), and the namespace is part of what the plan records.
    return _evolve(state, spelling=spelling, workdir=item["workdir"],
                   netns=item["netns"],
                   identity=config_identity(spelling, item["workdir"]),
                   file=config_file(spelling, item["workdir"]),
                   record_path=config_record_path_oracle(item["netns"]),
                   verdict=verdict, reason=reason, plan_exists=True)


def config_step(state, item, mutants=()):
    """Imperative configuration executor, differentially checked against the oracle."""
    kind = item["kind"]
    if kind == "status":
        return _evolve(state, observations=state.observations + 1,
                       plan_exists=(state.verdict == "accepted"))
    spelling = item["spelling"]
    verdict, reason = config_verdict(spelling)
    if "record-path-from-another-namespace" in mutants and verdict == "accepted":
        # The B7 defect: the plan resolves the default record path in *the wrong
        # namespace* — the shape a build reads the namespace once at startup, or
        # falls back to the pre-B7 fixed path, produces. Every accepted plan then
        # names the same record, so two namespaces share one pre-state.
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       netns=item["netns"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       record_path=config_record_path_oracle(PLAN_NAMESPACES[0]),
                       verdict=verdict, reason=reason, plan_exists=True)
    if "record-path-ignores-incarnation" in mutants and verdict == "accepted":
        # The B8 defect: the plan resolves the default record name from the inode
        # alone, as B7's build did. Every field is otherwise correct -- the namespace
        # is the right one and its cookie is known -- but two incarnations of one
        # inode now name one file, and the dead one's record is what the live one
        # finds.
        inode = config_incarnation_oracle(item["netns"])[0]
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       netns=item["netns"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       # The pre-B8 name, spelled from the table: inode only.
                       record_path=f"/run/loimi/forwarding-{inode}.toml",
                       verdict=verdict, reason=reason, plan_exists=True)
    if "lease-path-relative-accepted" in mutants and spelling == "relative":
        # The defect: the gate admits the relative spelling. A plan is published,
        # and two gateways started from two directories now hold one identity over
        # two lease files -- the lock does not order them and the owner digest makes
        # them look like one slice.
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       verdict="accepted", reason="none", plan_exists=True)
    if "lease-path-plan-outlives-refusal" in mutants and verdict == "refused":
        # Refuses the config but keeps publishing a plan for it: the service would
        # then be handed an identity the gate had already rejected.
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       verdict=verdict, reason=reason, plan_exists=True,
                       refusals=state.refusals + 1)
    if verdict == "refused":
        return _evolve(state, spelling=spelling, workdir=item["workdir"],
                       identity=config_identity(spelling, item["workdir"]),
                       file=config_file(spelling, item["workdir"]),
                       verdict=verdict, reason=reason, plan_exists=False,
                       refusals=state.refusals + 1)
    return _evolve(state, spelling=spelling, workdir=item["workdir"],
                   netns=item["netns"],
                   identity=config_identity(spelling, item["workdir"]),
                   file=config_file(spelling, item["workdir"]),
                   record_path=config_record_path_oracle(item["netns"]),
                   verdict=verdict, reason=reason, plan_exists=True)


CONFIG_INVARIANTS = (
    "lease_path_is_absolute_when_a_plan_exists",
    "a_relative_spelling_never_becomes_an_identity",
    "a_refused_configuration_publishes_no_plan",
    "config_vocabulary_is_closed",
    # The four rules above are all stated over the *executed* state, i.e. over
    # values the functions under test produced. These three compare those values
    # against the declared tables instead, which is what makes a defect shared by
    # `config_identity`/`config_file`/`config_verdict` visible at all: the
    # differential cannot see it (both sides call the same three functions) and the
    # four rules above happen to be satisfiable by a collision.
    "identity_is_the_declared_function_of_the_spelling",
    "file_is_the_declared_function_of_the_spelling_and_workdir",
    "identity_determines_the_file_or_the_gate_refuses",
    # B7's config half, stated over the *declared* table for the same reason the
    # three rules above are: `record_path` is produced by the plan, and a defect
    # shared between the plan and the value it reads would be invisible to a
    # differential that computes both sides the same way.
    "the_record_path_is_the_declared_function_of_the_namespace",
    "two_namespaces_never_share_one_default_record",
    # B8: the inode is reused inside a boot, so the incarnation cookie is a third
    # part of the identity and it has to appear in the record's default name.
    "two_incarnations_of_one_inode_never_share_a_default_record",
    "the_incarnation_cookie_is_in_the_default_record_name",
)


def config_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive)."""
    failures = []
    if (after.spelling not in SPELLINGS or after.workdir not in WORKDIRS
            or after.netns not in PLAN_NAMESPACES
            or after.verdict not in CONFIG_VERDICTS
            or after.reason not in CONFIG_REASONS):
        # Closure of every declared vocabulary: a free-form verdict would make the
        # rules below vacuous.
        failures.append("config_vocabulary_is_closed")
    if after.plan_exists and after.spelling != "absolute":
        # B6 proper. A plan is the slice's identity: its `lease_path` becomes the
        # `flock` target and the owner-comment digest. Publishing one for a
        # relative spelling is the collision — the identity is fixed while the file
        # it names varies with the working directory, so two gateways started from
        # two directories share a lock name and an owner identity over two lease
        # files. The rule is stated on the *executed* state, so the mutant that
        # admits the relative spelling is caught here as well as in the
        # differential.
        failures.append("lease_path_is_absolute_when_a_plan_exists")
    if after.verdict == "accepted" and after.spelling != "absolute":
        failures.append("a_relative_spelling_never_becomes_an_identity")
    if after.verdict == "refused" and after.plan_exists:
        # A refusal that still hands the service a plan is the same defect one step
        # later: the gate said no and the identity was published anyway.
        failures.append("a_refused_configuration_publishes_no_plan")
    if after.verdict == "refused" \
            and after.reason != "config_lan_lease_path_relative":
        # The refusal is named at the configuration stage; an unnamed refusal would
        # leave the operator to guess which field to fix.
        failures.append("a_relative_spelling_never_becomes_an_identity")
    if after.identity != config_identity_oracle(after.spelling):
        # The executed identity must be the declared one. This is the B6 collision
        # in its most literal form: the identity stops being a function of the
        # spelling. A relative spelling that hashes its working directory into the
        # lock name gives one config *two* identities; the opposite drift gives one
        # identity two files. Neither is visible to the differential, because the
        # injection lands in the primitive both executors call.
        failures.append("identity_is_the_declared_function_of_the_spelling")
    if after.file != FILE_ORACLE[(after.spelling, after.workdir)]:
        # The other half of the pair. A `config_file` that "helpfully" resolves the
        # relative spelling, or that snaps every workdir onto one path, would make
        # the collision *unobservable* while leaving the gate's verdict correct --
        # the model would then be asserting a bijection it no longer measures.
        failures.append("file_is_the_declared_function_of_the_spelling_and_workdir")
    if after.plan_exists and after.verdict == "accepted" \
            and config_collision_oracle(after.spelling):
        # The contract in one sentence: a *published plan* is only sound when the
        # identity it hands out determines the file `open(2)` reaches -- which the
        # declared table says is true of the absolute spelling and false of the
        # relative one. This is stated over the declared tables only, so it holds
        # even when the executed identity/file fields happen to agree with each
        # other (one consistent lie).
        failures.append("identity_determines_the_file_or_the_gate_refuses")
    if after.plan_exists \
            and after.record_path != config_record_path_oracle(after.netns):
        # B7's config half. A published plan's default record path must be the one
        # the declared table assigns to *its* namespace. The defect this catches --
        # the path resolved before the namespace was known, or from the pre-B7 fixed
        # default -- leaves every other field correct, so no rule above can see it:
        # the plan is sound as a slice and wrong as a namespace member.
        failures.append("the_record_path_is_the_declared_function_of_the_namespace")
    if after.plan_exists and config_record_collision_oracle(after.netns):
        # The relation in one sentence: two namespaces cannot share one default
        # record. Stated over the declared table, so a build whose resolution and
        # whose table drifted together is still caught.
        failures.append("two_namespaces_never_share_one_default_record")
    if after.plan_exists and config_reincarnation_collision_oracle():
        # B8's relation, one dimension further in: two *incarnations of one inode*
        # cannot share a default record either, and here the inode is deliberately
        # equal -- only the cookie can separate them.
        failures.append("two_incarnations_of_one_inode_never_share_a_default_record")
    if after.plan_exists:
        # The cookie has to be **in the name**. A published plan whose record name
        # omitted it would put the live incarnation's default at the dead one's file
        # even if some other field still carried the cookie.
        cookie = config_incarnation_oracle(after.netns)[1]
        if cookie not in after.record_path:
            failures.append("the_incarnation_cookie_is_in_the_default_record_name")
    return failures


def config_event_exercises_mutant(mutant, item):
    if item["kind"] != "validate":
        return False
    if mutant == "lease-path-relative-accepted":
        return item["spelling"] == "relative"
    if mutant == "lease-path-plan-outlives-refusal":
        return item["spelling"] == "relative"
    if mutant == "record-path-from-another-namespace":
        # Only an *accepted* plan publishes a record path, so only the absolute
        # spelling can exhibit the collision.
        return item["spelling"] == "absolute"
    if mutant == "record-path-ignores-incarnation":
        # The same: a refusal publishes no path. Any incarnation exhibits it, and
        # `c` is the one where it collides with `a`.
        return item["spelling"] == "absolute"
    return False


# =========================================================================
# Forwarding ownership: the namespace record
# =========================================================================
#
# `net.ipv4.ip_forward` is **one** sysctl for a network namespace while a slice is one
# lease file, so two slices are two writers of one resource and the cross-process lease
# lock cannot order them -- it is keyed by lease file. The ownership truth is therefore
# one record per namespace (`lan.forwarding_state_path`), and *this* half models the
# record's own protocol: who may claim it, what it stores, what a release owes, and what
# every non-owner is told.
#
# It is a separate half, deliberately. The lifecycle half asks "what does the slice do
# with the answer"; the answer itself has a finite domain of its own -- owner identity,
# baseline, whether it had written, and the three ways of not owning it -- and carrying
# that domain into the lifecycle product multiplied its matrix by five owners without a
# single distinguishable transition. Splitting keeps the fine-grained rules checked
# exhaustively (this half's product is 3 base states x 6 events x 5 states x 4 baselines,
# ~360 pairs) while the lifecycle sees one abstract result: `forwarding_foreign`.
#
# The two halves are joined by a *closure* rule the suite pins: every value this half can
# produce for `Verdict.refusal` is reachable in the lifecycle's vocabulary, so a refusal
# cannot be invented here that the caller has no word for, and the abstract value the
# lifecycle carries cannot be produced by anything but a non-owner.

# The record's owner, as the store reports it to *this* slice.
#
# `superseded` is the sixth form and the one B9 (M-b) measured: a record an **earlier
# build** derived for this namespace and left at the name this build no longer opens.
# B7 wrote `forwarding-<inode>.toml`, B8 writes `forwarding-<inode>-<cookie>.toml`, so
# the old file is not merely unreadable -- it is *invisible*: this build's derived name
# is absent, the store reports "no record", and the baseline the old file carries (a
# `1` the previous build enabled forwarding with) belongs to nobody. The measured
# consequence is the one this form exists to make checkable: the operator deletes the
# stale file, `baseline = 1` never reaches a restore, and forwarding stays on.
#
# It is a distinct form rather than `unreadable` because the operator's next step
# differs -- read the value in *that* file, put the sysctl back to it, delete it, start
# again -- and because an unreadable record is one this build *opened* and could not
# interpret, while this one it never opened at all.
OWNERS = ("ours", "foreign", "unreadable", "legacy", "superseded")
# The **network namespace incarnation** the record names, as this slice compares it to
# its own.
#
# `/run` is not namespaced: a network namespace virtualises the stack, not the
# filesystem, so a record keyed by a *path* is shared by every namespace that can
# reach that path. Three ways for the record's identity to differ were measured:
#
# * `other` -- the record was written in another namespace (B7). Two gateways from one
#   config template share a lease digest, so a pre-fix slice matched the owner and
#   adopted the other namespace's pre-state; its `stop` then wrote that value into a
#   namespace whose `ip_forward` was something else.
# * `boot` -- the same collision one reboot later: nsfs inode numbers recur across
#   boots, so a record on a durable filesystem names the *same* inode next boot (B7's
#   own caveat).
# * `incarnation` -- the same collision one **namespace death** later (B8). nsfs inode
#   numbers are also reused *inside* one boot, so a record left on `/run` by a dead
#   namespace names the inode the live one reports; only the `SO_NETNS_COOKIE`
#   distinguishes them. This is the value B7's pair could not express, and the one the
#   measured reuse (`4026532924` twice in one boot, cookies `14494`/`14517`) produces.
# * `ours` -- the record names this namespace incarnation, in this boot.
#
# The dimension is a value rather than a path because the fix is: the record carries
# the namespace incarnation, so two namespaces -- or two incarnations of one inode --
# on one explicit path are a refusal, not a shared pre-state.
NAMESPACES = ("ours", "other", "boot", "incarnation")
# What a call may do to the record.
OWNERSHIP_VERBS = ("reserve", "write", "release", "status")
# The verdict of one call: what it did, and what the caller is told.
READ_VERDICTS = ("proceed", "refused", "absent", "debt")
OWNERSHIP_MUTATIONS = ("none", "reserved", "written", "restored", "cleared")
# The refusal word a non-owner produces, per owner form. This is the closure contract
# between the halves: `foreign` -> the abstract value the lifecycle carries, and the
# other two are named refusals the lifecycle words as recovery.
#
# `superseded` maps to the **incarnation** word, not to a word of its own, and that is
# the classification decision B9 makes rather than an abbreviation: what is wrong with
# the file is exactly that it names no incarnation this build can place, which is what
# `forwarding_state_no_namespace` says. Reusing the word is what gives the refusal its
# `409` + `delete_stale_record` in `refusal::RECORD_REFUSALS` instead of the generic
# `500`; a sixth word would need a sixth row, and the row would say the same thing.
REFUSAL_WORDS = {"foreign": FOREIGN_FORWARDING,
                 "unreadable": "forwarding_state_unreadable",
                 "legacy": "forwarding_legacy_baseline",
                 "superseded": "forwarding_state_no_namespace"}


@dataclass(frozen=True)
class OwnershipState:
    """The record as one slice sees it, plus what its calls did.

    `owner` is what the store says; `baseline` is the recorded pre-state (`None` when
    this slice owns no record); `applied` is whether the owning lineage has written the
    sysctl within this epoch, which is what makes a release owe a restore at all.
    """

    owner: str = "ours"
    netns: str = "ours"
    baseline: str | None = "0"
    applied: bool = True
    verdict: str = "absent"
    mutation: str = "none"
    refusal: str = "none"
    reserves: int = 0
    writes: int = 0
    releases: int = 0
    refusals: int = 0


def ownership_initial(owner="ours", baseline="0", applied=True, netns="ours"):
    """A slice that owns the record, holding the pre-state a release must restore."""
    return OwnershipState(owner=owner, netns=netns, baseline=baseline, applied=applied)


def ownership_event_space():
    """Every verb crossed with the two facts a call can observe about the sysctl.

    `observe` is the value this call reads from `ip_forward` *before* writing it: it is
    the one input the reservation step consumes besides the record itself, and modelling
    it is what makes "first write wins" checkable rather than asserted.
    """
    events = [{"kind": verb, "observe": observe}
              for verb, observe in itertools.product(OWNERSHIP_VERBS, ("0", "1"))]
    # A second process of the same slice may have died holding the record; the kernel
    # drops its `flock`, so the record survives while the process does not.
    events += [{"kind": "crash"}]
    # A fresh process reading the store. It is the only way the non-owner forms become
    # reachable, and it is exactly how they happen in production: this slice is looking
    # at a record another process -- or another slice -- left behind. Without it the
    # refusal rules would be vacuously true, which is the failure mode this event
    # exists to prevent (the suite asserts every owner form is reachable).
    # A fresh process reading the store also learns *which namespace* the record
    # names. It is a separate payload field rather than a second event because the
    # two facts are discovered by one read: a record naming another namespace is not
    # "another slice's record" and must not be reported as one.
    events += [{"kind": "reopen", "owner": owner, "netns": netns}
               for owner in OWNERS for netns in NAMESPACES]
    return events


def ownership_oracle(state, item):
    """The record's protocol, stated as one rule per verb."""
    kind = item["kind"]
    if kind == "crash":
        # The record is on disk: ownership, baseline and `applied` survive the process.
        # Nothing else does -- the counters are this process's.
        return _evolve(state, reserves=0, writes=0, releases=0, refusals=0,
                       verdict="absent", mutation="none", refusal="none")
    if kind == "reopen":
        # A new process reads the store. What it finds is the durable record, unchanged
        # by its arrival; only the per-process counters reset. A record it does not own
        # is still a record -- it may not be treated as absent. The namespace arrives
        # with it: a record naming another namespace is a record, and the pre-state it
        # carries belongs to a resource this slice does not have.
        owner = item["owner"]
        netns = item["netns"]
        baseline = state.baseline if (owner == "ours" and netns == "ours") else "0"
        return _evolve(state, owner=owner, netns=netns, baseline=baseline,
                       applied=baseline is not None, reserves=0, writes=0,
                       releases=0, refusals=0, verdict="absent", mutation="none",
                       refusal="none")
    if state.netns != "ours":
        # The namespace is compared **before** the owner, and the ordering is the fix
        # rather than a detail. A record from another namespace is not "another
        # slice's record": the two differ in what the operator must do, and reporting
        # one as the other sends them to the wrong file. It is a refusal with zero
        # mutation for the same reason a foreign owner is -- adopting it would restore
        # a value observed on a resource this gateway cannot write.
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=FOREIGN_NAMESPACE,
                       refusals=state.refusals + 1)
    if state.owner == "superseded":
        # An earlier build's default record: B7's `forwarding-<inode>.toml`, or the
        # pre-B7 `forwarding.toml` every namespace on the host shared. Every verb refuses
        # with zero mutation -- the file names no incarnation this build can place -- and
        # a read reports a **debt**, which is the distinction from `absent` that B9
        # exists for: this build's own derived name is empty, yet a value the previous
        # build enabled forwarding with is still on the sysctl, and only naming that file
        # ends it. A read therefore answers `debt` *and* the word -- the word is what a
        # caller puts in its reason, and `debt` is what stops a stopped slice from
        # summarising the file as "nothing of mine is here".
        if kind == "status":
            return _evolve(state, verdict="debt", mutation="none",
                           refusal=REFUSAL_WORDS[state.owner])
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=REFUSAL_WORDS[state.owner],
                       refusals=state.refusals + 1)
    if state.owner != "ours":
        # The same rule in the executor, plus the B9 form. A superseded record is
        # refused on every verb and nothing is written, deleted or adopted: the value
        # it carries was observed in a namespace incarnation this build cannot name,
        # so adopting it is the B7/B8 defect one level up. The *baseline* in it is
        # therefore deliberately not modelled as this slice's -- the form's whole
        # content is "refuse, and report a debt until an operator reads that file and
        # removes it".
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=REFUSAL_WORDS[state.owner],
                       refusals=state.refusals + 1)
    if kind == "status":
        # A read never mutates, and it reports whether the record names a debt.
        return _evolve(state, verdict="debt" if state.baseline is not None else "absent",
                       mutation="none", refusal="none")
    if kind == "reserve":
        if state.baseline is not None:
            # First write wins: a retry that observes the `1` a previous attempt wrote
            # must not record it.
            return _evolve(state, verdict="proceed", mutation="none",
                           refusal="none", reserves=state.reserves + 1)
        return _evolve(state, baseline=item["observe"], verdict="proceed",
                       mutation="reserved", refusal="none",
                       reserves=state.reserves + 1)
    if kind == "write":
        if state.baseline is None:
            # No recorded pre-state: writing the sysctl would be a claim about a value
            # nobody observed.
            return _evolve(state, verdict="refused", mutation="none",
                           refusal="forwarding_state_unreadable",
                           refusals=state.refusals + 1)
        return _evolve(state, applied=True, verdict="proceed", mutation="written",
                       refusal="none", writes=state.writes + 1)
    # release: restore the recorded value and end the record. An `applied` record owes
    # the restore; a reserved-but-unwritten one owes nothing, because nothing was
    # written, so its record is simply dropped.
    if state.baseline is None:
        return _evolve(state, verdict="absent", mutation="none", refusal="none",
                       releases=state.releases + 1)
    return _evolve(state, baseline=None, applied=False, verdict="absent",
                   mutation="restored" if state.applied else "cleared",
                   refusal="none", releases=state.releases + 1)


def ownership_step(state, item, mutants=()):
    """Imperative executor, differentially checked against the oracle."""
    kind = item["kind"]
    if "owner-identity-ignored" in mutants:
        # The defect: the record is read but its `owner` field is not compared, so a
        # slice that does not own the namespace's pre-state adopts it anyway.
        state = _evolve(state, owner="ours")
    if kind == "crash":
        return _evolve(state, reserves=0, writes=0, releases=0, refusals=0,
                       verdict="absent", mutation="none", refusal="none")
    if kind == "reopen":
        owner = item["owner"]
        netns = item["netns"]
        baseline = state.baseline if (owner == "ours" and netns == "ours") else "0"
        return _evolve(state, owner=owner, netns=netns, baseline=baseline,
                       applied=baseline is not None, reserves=0, writes=0,
                       releases=0, refusals=0, verdict="absent", mutation="none",
                       refusal="none")
    if state.netns != "ours":
        # The B8 defect, and it is narrower than B7's: a build that compares the
        # inode and the boot but not the incarnation *does* refuse `other` and `boot`
        # and still adopts `incarnation` -- because that record's inode and boot are
        # this namespace's own. The precedent is exact: B7 shipped the pair, and the
        # reuse inside one boot defeated it.
        if "reused-inode-adopted" in mutants and state.netns == "incarnation":
            return _evolve(state, owner="ours", netns="ours",
                           baseline=item["observe"], applied=True,
                           verdict="proceed", mutation="written",
                           refusal="none", writes=state.writes + 1)
        # The mutant adopts across namespaces: whatever the record's `netns_id` says,
        # this slice treats the pre-state as its own. That is the B7 defect exactly --
        # one configured record path, two namespaces, and the second `stop` restoring
        # the first namespace's value into a namespace whose `ip_forward` differed.
        if "foreign-namespace-adopted" in mutants:
            return _evolve(state, owner="ours", netns="ours",
                           baseline=item["observe"], applied=True,
                           verdict="proceed", mutation="written",
                           refusal="none", writes=state.writes + 1)
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=FOREIGN_NAMESPACE,
                       refusals=state.refusals + 1)
    if state.owner == "superseded":
        if "superseded-record-treated-as-absent" in mutants:
            # The pre-fix build: the file sits at a name this build no longer derives, so
            # it is never opened and the store answers "no record". From here the slice
            # behaves like a first start over a clean namespace -- it reserves what it
            # observes and writes the sysctl -- and the `1` the previous build left
            # behind becomes this build's own baseline, which its release then restores
            # to `1`. Forwarding stays on and no record says why: exactly the measured
            # M-b harm.
            if kind == "status":
                return _evolve(state, verdict="absent", mutation="none",
                               refusal="none")
            if kind == "reserve":
                return _evolve(state, baseline=item["observe"], verdict="proceed",
                               mutation="reserved", refusal="none",
                               reserves=state.reserves + 1)
            if kind == "write":
                return _evolve(state, baseline="1", applied=True, verdict="proceed",
                               mutation="written", refusal="none",
                               writes=state.writes + 1)
            if kind == "release":
                return _evolve(state, baseline=None, applied=False, verdict="absent",
                               mutation="cleared", refusal="none",
                               releases=state.releases + 1)
            return _evolve(state, verdict="absent", mutation="none", refusal="none")
        if kind == "status":
            return _evolve(state, verdict="debt", mutation="none",
                           refusal=REFUSAL_WORDS[state.owner])
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=REFUSAL_WORDS[state.owner],
                       refusals=state.refusals + 1)
    if state.owner != "ours":
        if "foreign-record-adopted" in mutants and state.owner == "foreign":
            # Adopts another slice's record: records its own observation over the
            # owner's pre-state and claims `applied`. The owner's release then restores
            # a value nobody observed.
            return _evolve(state, owner="ours", baseline=item["observe"], applied=True,
                           verdict="proceed", mutation="written",
                           refusal="none", writes=state.writes + 1)
        return _evolve(state, verdict="refused", mutation="none",
                       refusal=REFUSAL_WORDS[state.owner],
                       refusals=state.refusals + 1)
    if kind == "status":
        return _evolve(state, verdict="debt" if state.baseline is not None else "absent",
                       mutation="none", refusal="none")
    if kind == "reserve":
        if state.baseline is not None and "baseline-overwritten-by-retry" in mutants:
            # Overwrites an already-recorded pre-state with the value this attempt
            # observes, so a retry records the `1` its predecessor wrote: the debt the
            # record exists to remember becomes "leave forwarding on".
            return _evolve(state, baseline=item["observe"], verdict="proceed",
                           mutation="reserved", refusal="none",
                           reserves=state.reserves + 1)
        recorded = state.baseline if state.baseline is not None else item["observe"]
        return _evolve(state, baseline=recorded, verdict="proceed",
                       mutation="none" if state.baseline is not None else "reserved",
                       refusal="none", reserves=state.reserves + 1)
    if kind == "write":
        if state.baseline is None:
            return _evolve(state, verdict="refused", mutation="none",
                           refusal="forwarding_state_unreadable",
                           refusals=state.refusals + 1)
        return _evolve(state, applied=True, verdict="proceed", mutation="written",
                       refusal="none", writes=state.writes + 1)
    if "release-keeps-record" in mutants and state.baseline is not None:
        # Restores the value but keeps the record: the debt stays readable, so every
        # later start believes it still owes a restore.
        return _evolve(state, applied=False, verdict="absent", mutation="restored",
                       refusal="none", releases=state.releases + 1)
    if state.baseline is None:
        return _evolve(state, verdict="absent", mutation="none", refusal="none",
                       releases=state.releases + 1)
    return _evolve(state, baseline=None, applied=False, verdict="absent",
                   mutation="restored" if state.applied else "cleared",
                   refusal="none", releases=state.releases + 1)


OWNERSHIP_INVARIANTS = (
    "a_non_owner_never_mutates_the_record",
    "a_refusal_names_which_form_it_found",
    # B7: the record's identity is a network namespace, not a path.
    "a_cross_namespace_record_is_never_mutated",
    "the_namespace_is_checked_before_the_owner",
    # B8: an incarnation form is a cross-namespace record too. It is the one form
    # whose inode and boot *match* this namespace's, so a build that compares only
    # those two reports it as its own.
    "a_reused_inode_is_not_this_namespace",
    # B9 (M-b): an earlier build's default record is not adopted, and it is a debt
    # rather than an absence -- the two halves of "silently ignored" being a defect.
    "a_superseded_record_is_never_adopted",
    "a_superseded_record_is_a_debt_not_an_absence",
    "the_record_is_reserved_before_it_is_written",
    "the_first_observation_wins",
    "release_restores_the_recorded_value",
    "release_ends_the_record",
    "the_record_survives_a_crash",
    "status_never_mutates",
)


def ownership_invariants(before, item, after):
    """Per-transition rules over the *executed* successor (mutant-sensitive)."""
    failures = []
    if before.netns == "incarnation" and after.mutation not in ("none", "restored",
                                                               "cleared"):
        # The B8 rule, stated on the *record form this call met* and the effect it had.
        # A record naming another incarnation is never adopted, whoever its owner field
        # happens to match -- and it is the form whose inode and boot *are* this
        # namespace's, which is why the pair could not refuse it. The mutation is read
        # rather than the successor's `netns`, because an adopter rewrites both.
        failures.append("a_reused_inode_is_not_this_namespace")
    if before.netns != "ours":
        # A record from another namespace is refuse-only, exactly like a foreign
        # owner, and for the stronger reason that the resource itself is elsewhere.
        if (after.baseline, after.applied, after.mutation)                 != (before.baseline, before.applied, before.mutation):
            failures.append("a_cross_namespace_record_is_never_mutated")
        if item["kind"] not in ("crash", "reopen")                 and after.refusal != FOREIGN_NAMESPACE:
            failures.append("the_namespace_is_checked_before_the_owner")
        return failures
    if before.owner == "superseded":
        # The B9 rule, stated on the *form this call met* rather than on the successor,
        # because the defect it catches rewrites the successor into an ordinary first
        # start. An earlier build's default record may not be adopted, restored, cleared
        # or overwritten: its value was observed in a namespace incarnation this build
        # cannot name, and treating the form as an absence is what leaves forwarding on.
        if after.mutation != "none":
            failures.append("a_superseded_record_is_never_adopted")
        # And it is a debt, not an absence: a read that answered `absent` over it is the
        # same defect one step earlier, because nothing else would ever tell an operator
        # that the file is there.
        if item["kind"] == "status" and after.verdict != "debt":
            failures.append("a_superseded_record_is_a_debt_not_an_absence")
        return failures
    if before.owner != "ours":
        if (after.baseline, after.applied, after.mutation)                 != (before.baseline, before.applied, before.mutation):
            # A slice that does not own the namespace's record may not write it, and
            # may not delete it either: its owner's pre-state is the only evidence of
            # what the sysctl must return to.
            failures.append("a_non_owner_never_mutates_the_record")
        if item["kind"] not in ("crash", "reopen") \
                and after.refusal not in REFUSAL_WORDS.values():
            # Every *verb* on a non-owner is a named refusal. `crash` reports nothing
            # (no call was made) and `reopen` is the read that discovers the form, so
            # neither has a refusal word -- their effect is on the state, not a verdict.
            failures.append("a_refusal_names_which_form_it_found")
        return failures
    if item["kind"] == "status" and after.mutation != "none":
        failures.append("status_never_mutates")
    if item["kind"] == "write" and after.mutation == "written" and after.applied is not True:
        failures.append("the_record_is_reserved_before_it_is_written")
    if item["kind"] == "write" and before.baseline is None and after.mutation == "written":
        # The one write that must never happen: no recorded pre-state means no claim.
        failures.append("the_record_is_reserved_before_it_is_written")
    if item["kind"] == "reserve" and before.baseline is not None             and after.baseline != before.baseline:
        # First write wins: the recorded pre-state is the value observed before the
        # *first* write of this epoch, not the value a retry happens to read.
        failures.append("the_first_observation_wins")
    if after.baseline is None and before.baseline is not None:
        # The record only disappears through a release, and a release is only correct
        # when it restores (or provably had nothing to restore).
        if item["kind"] != "release":
            failures.append("release_ends_the_record")
        elif before.applied and after.mutation != "restored":
            failures.append("release_restores_the_recorded_value")
    if item["kind"] == "release" and before.applied and after.mutation == "restored"             and after.baseline is not None:
        failures.append("release_ends_the_record")
    if item["kind"] == "crash" and (after.owner, after.baseline, after.applied)             != (before.owner, before.baseline, before.applied):
        failures.append("the_record_survives_a_crash")
    return failures


def ownership_event_exercises_mutant(mutant, item):
    if mutant == "owner-identity-ignored":
        return True
    if mutant == "foreign-namespace-adopted":
        # Only a verb can exhibit the adoption; `reopen` is the read that *discovers*
        # the namespace, and `crash` makes no call at all.
        return item["kind"] in OWNERSHIP_VERBS
    if mutant == "reused-inode-adopted":
        # The same, and only for the incarnation form: the other two are already
        # refused by the honest executor.
        return item["kind"] in OWNERSHIP_VERBS
    if mutant == "foreign-record-adopted":
        return item["kind"] in ("reserve", "write")
    if mutant == "superseded-record-treated-as-absent":
        # The form is invisible to every verb, and the read is where the wrong "absent"
        # answer is produced, so all four verbs are seams.
        return item["kind"] in OWNERSHIP_VERBS
    if mutant == "baseline-overwritten-by-retry":
        return item["kind"] == "reserve"
    if mutant == "release-keeps-record":
        return item["kind"] == "release"
    return False


# =========================================================================
# Driver
# =========================================================================


@dataclass(frozen=True)
class Half:
    name: str
    initial: object
    events: object
    oracle: object
    step: object
    invariants: tuple
    check: object
    exercises: object
    max_depth: int


HALVES = (
    Half("lease_book", lease_initial, lease_event_space, lease_oracle, lease_step,
         LEASE_INVARIANTS, lease_invariants, lease_event_exercises_mutant, 7),
    Half("lifecycle", lifecycle_initial, lifecycle_event_space, lifecycle_oracle,
         lifecycle_step, LIFECYCLE_INVARIANTS, lifecycle_invariants,
         lifecycle_event_exercises_mutant, 4),
    Half("dhcp_wire", wire_initial, wire_event_space, wire_oracle, wire_step,
         WIRE_INVARIANTS, wire_invariants, wire_event_exercises_mutant, 4),
    Half("dhcp_request", request_initial, request_event_space, request_oracle,
         request_step, REQUEST_INVARIANTS, request_invariants,
         request_event_exercises_mutant, 3),
    # The configuration gate (B6). It sits after the four state machines because it
    # is not one: it checks the relation `LanConfig::validate` establishes *before*
    # a `LanPlan` exists, and the collision it closes is not reachable through any
    # lifecycle transition. Depth 2 makes both working directories and both
    # spellings reachable from the initial state.
    Half("config_gate", config_initial, config_event_space, config_oracle,
         config_step, CONFIG_INVARIANTS, config_invariants,
         config_event_exercises_mutant, 2),
    # The namespace forwarding record on its own. Depth 3 is what makes a crash-then-
    # retry (reserve, crash, reserve) reachable, which is the takeover path the record
    # exists for.
    Half("forwarding_owner", ownership_initial, ownership_event_space,
         ownership_oracle, ownership_step, OWNERSHIP_INVARIANTS,
         ownership_invariants, ownership_event_exercises_mutant, 3),
)


def _reachable(half):
    events = half.events()
    initial = half.initial()
    states = {initial: ()}
    frontier = [initial]
    for _ in range(half.max_depth):
        following = []
        for state in frontier:
            for item in events:
                candidate = half.oracle(state, item)
                if candidate in states:
                    continue
                states[candidate] = states[state] + (item,)
                following.append(candidate)
        frontier = following
        if not frontier:
            break
    return events, states


_REACHABLE_CACHE = {}


def half_space(half):
    if half.name not in _REACHABLE_CACHE:
        _REACHABLE_CACHE[half.name] = _reachable(half)
    return _REACHABLE_CACHE[half.name]


def _counterexample(invariant, trace, item=None, **details):
    value = {"invariant": invariant, "trace": list(trace)}
    if item is not None:
        value["event"] = dict(item)
    value.update(details)
    return value


MAX_RETAINED = 40

# A half whose `coverage.state_event_pairs` is not a measurement is not a matrix.
# `differential=False` is refused, and the refusal is *measured*, not asserted: the
# walk visits a bounded deterministic sample of the pairs and raises the flag from
# inside the loop before it stops. The pre-fix shape was the opposite in both
# directions -- the library default walked the whole 11.12M-pair matrix just to
# report the flag (54.4s in the LAN suite alone; 82.4s for the network model), and
# the CLI-only short cut visited *zero* pairs, so "the flag is enforced inside the
# loop" had no witness at all. A sample of 64 pairs is cheap, deterministic (it is
# the first 64 (state, event) pairs in declared order) and strictly more evidence
# than an unvisited matrix.
DISABLED_DIFFERENTIAL = "differential_disabled"
DISABLED_SAMPLE_PAIRS = 64


def _disabled_differential(counterexamples, violated):
    violated.add(DISABLED_DIFFERENTIAL)
    counterexamples.append({"invariant": DISABLED_DIFFERENTIAL, "trace": [],
                            "reason": "differential checking is mandatory"})


def check_half(half, differential=True, mutants=(), event_filter=None,
               run_matrix=False):
    events, states = half_space(half)
    if event_filter is not None:
        events = [item for item in events if event_filter(item)]
    counterexamples = []
    violated = set()
    sample_limit = None
    if not differential:
        _disabled_differential(counterexamples, violated)
        # `run_matrix=True` is the expensive witness the suite uses on one half: it
        # walks every pair with the flag raised from inside the loop. The default is
        # the bounded sample, because a caller that asked for a *disabled*
        # differential has already been refused and does not need the full product.
        if not run_matrix:
            sample_limit = DISABLED_SAMPLE_PAIRS
    transitions = 0
    mismatches = 0
    event_counts = {}
    for state, trace in states.items():
        for item in events:
            if sample_limit is not None and transitions >= sample_limit:
                break
            transitions += 1
            event_counts[item["kind"]] = event_counts.get(item["kind"], 0) + 1
            expected = half.oracle(state, item)
            actual = half.step(state, item, mutants=mutants)
            if actual != expected:
                mismatches += 1
                violated.add("model_matches_independent_oracle")
                if len(counterexamples) < MAX_RETAINED:
                    counterexamples.append(_counterexample(
                        "model_matches_independent_oracle", trace, item,
                        expected=dict(expected.__dict__),
                        actual=dict(actual.__dict__)))
            for name in half.check(state, item, actual):
                violated.add(name)
                if len(counterexamples) < MAX_RETAINED:
                    counterexamples.append(_counterexample(
                        name, trace, item, expected=dict(expected.__dict__),
                        actual=dict(actual.__dict__)))
    return {
        "status": "failed" if counterexamples else "passed",
        "coverage": {
            "reachable_states": len(states),
            "event_payloads": len(events),
            "state_event_pairs": transitions,
            "declared_state_event_pairs": len(states) * len(events),
            "event_checks": event_counts,
            "max_depth": half.max_depth,
            "counterexamples_retained": len(counterexamples),
            # A sampled refusal must never read as a matrix: `walked` stays False
            # and the reason names the bound, so "we refused before the walk" and
            # "we walked everything" cannot be confused by a reader or by a test.
            "matrix": ({"walked": True, "reason": "every reachable pair visited"}
                       if sample_limit is None else
                       {"walked": False,
                        "reason": ("differential disabled: refused after a bounded "
                                   f"sample of {DISABLED_SAMPLE_PAIRS} pairs"),
                        "sampled_pairs": transitions}),
            "differential": {"enabled": differential, "pairs": transitions,
                             "mismatches": mismatches, "mutants": list(mutants)},
        },
        "invariants": {name: name not in violated for name in half.invariants}
        | {DISABLED_DIFFERENTIAL: DISABLED_DIFFERENTIAL not in violated},
        "counterexamples": counterexamples,
    }


def check_model(differential=True, mutants=(), event_filter=None,
                halves=None, run_matrix=False):
    """Walk every declared half (or the `halves` subset) once.

    `halves` narrows *which* models are walked, not how deeply: a narrowed run
    reports only the halves it walked and their pairs, so `--model` cannot be used
    to claim a whole-model total it did not measure. The signature gate runs the
    default (every half, differential on, matrix walked).

    The Table 4 classification is folded into the same answer, not reported beside it:
    it is a declared machine (it owns invariants and a differential), so a row that
    disagreed with its independent executor must fail the whole model rather than sit
    in `coverage` as a passing-looking statistic nobody gates on. Its counterexamples
    join `counterexamples` and its invariants join `invariants`, which is the same
    treatment every other half gets.
    """
    selected = [half for half in HALVES
                if halves is None or half.name in halves]
    reports = {}
    counterexamples = []
    invariants = {}
    classification = (classify_report()
                      if halves is None or set(halves) & {"dhcp_request"} else None)
    if classification is not None:
        counterexamples.extend(classification["counterexamples"])
        for name, holds in classification["invariants"].items():
            invariants[f"classification.{name}"] = holds
    for half in selected:
        report = check_half(
            half, differential=differential, mutants=mutants, run_matrix=run_matrix,
            event_filter=(None if event_filter is None
                          else (lambda item, name=half.name: event_filter(name, item))))
        reports[half.name] = report
        counterexamples.extend(report["counterexamples"])
        for name, holds in report["invariants"].items():
            invariants[f"{half.name}.{name}"] = holds
    return {
        "schema_version": SCHEMA_VERSION,
        "status": "failed" if counterexamples else "passed",
        "method": ("bounded reachability plus exhaustive reachable-state/event "
                   "differential matrix; the declarative oracle and the imperative "
                   "executor are written independently"),
        "scope": ("v0.3.0 LAN lease book, service lifecycle, namespace forwarding "
                  "ownership record and DHCPv4 frame/request contract (RFC 2131 "
                  "§4.2/§4.3.2, Table 3/4/5, RFC 2132 §9.14, RFC 6842 §3); not a "
                  "Rust, kernel, nftables, crash-consistency or fsync proof"),
        "models": reports,
        "classification": classification,
        "coverage": {
            "halves": [half.name for half in selected],
            "lease_book": reports["lease_book"]["coverage"]
            if "lease_book" in reports else None,
            "lifecycle": reports["lifecycle"]["coverage"]
            if "lifecycle" in reports else None,
            "dhcp_wire": reports["dhcp_wire"]["coverage"]
            if "dhcp_wire" in reports else None,
            "dhcp_request": reports["dhcp_request"]["coverage"]
            if "dhcp_request" in reports else None,
            "config_gate": reports["config_gate"]["coverage"]
            if "config_gate" in reports else None,
            "forwarding_owner": reports["forwarding_owner"]["coverage"]
            if "forwarding_owner" in reports else None,
            "classification": classification["coverage"]
            if classification is not None else None,
            "state_event_pairs": sum(report["coverage"]["state_event_pairs"]
                                     for report in reports.values()),
            "mutants": list(mutants),
        },
        "invariants": invariants,
        "counterexamples": counterexamples,
    }


def check_mutant(mutant, name):
    """Reuse the cached reachable set, visiting only this mutant's trigger seam.

    This is the *full* seam walk for one mutant -- every reachable state crossed with
    every event that exercises the defect -- and it is what `mutant_report` answers
    with. The batched gate (`mutant_matrix`) stops each mutant at its first witness
    instead; the two must agree on the verdict and the witness, which is the
    equivalence the suite pins (`test_early_stop_agrees_with_the_full_walk`).
    """
    half = next(item for item in HALVES if item.name == name)
    return check_half(half, mutants=(mutant,),
                      event_filter=lambda item: half.exercises(mutant, item))


def _mutant_owners(mutant, half):
    """True when `half` declares at least one event seam for `mutant`."""
    return any(half.exercises(mutant, item) for item in half.events())


def mutant_matrix(half, mutants, early_stop=True):
    """Kill every mutant that `half` declares, in one pass over its trigger seams.

    The oracles do not depend on `mutants`, so a per-mutant pass recomputes the same
    expected value once per mutant. This walks each reachable state once, computes
    every expected value of the union of the declared seams once, and then asks the
    mutated executors per mutant -- with the pairs, in the order, that
    `check_half(half, mutants=(mutant,), event_filter=seam)` would have used. The
    per-mutant answer is therefore identical, not merely similar: the only thing
    shared is the unmutated side of the differential.

    A mutant check is existential: "does some reachable pair diverge?" The first
    divergence is the whole verdict and the replayable witness, so a killed mutant
    is dropped from the rest of the walk (`early_stop=True`, the gate's mode).
    `early_stop=False` keeps walking every declared seam after the kill and is the
    audit mode the suite compares against -- the two modes must agree on `status`
    and on the first witness, which is what makes "cheaper" provably "the same
    verdict" rather than "less checked".

    `pairs` is the count of mutant/pair evaluations actually executed, so a mutant
    whose seam was never reached reports zero; `status` is then "failed", which is
    the same fail-closed verdict `check_half` reaches through its empty
    counterexample list. `declared_pairs` is the cross product the registry declares
    (`reachable_states * event_payloads`) and does not depend on the mode.
    """
    events, states = half_space(half)
    seams = {mutant: [item for item in events if half.exercises(mutant, item)]
             for mutant in mutants}
    active = {mutant: seam for mutant, seam in seams.items() if seam}
    if not active:
        return {}
    # The union is the seam union in `events` order, and each union entry carries
    # exactly the mutants whose seam contains it. Inverting the membership test
    # this way is what makes the batch's inner loop do *only* the work a per-mutant
    # pass would do: the alternative -- scanning every mutant per union item -- adds
    # a membership check for every (state, item, mutant) triple, which cost more
    # than the oracle it saved.
    union = []
    interested = []
    for item in events:
        owners = tuple(mutant for mutant, seam in active.items() if item in seam)
        if owners:
            union.append(item)
            interested.append(owners)
    results = {}
    for mutant in active:
        results[mutant] = {"status": "passed", "mismatches": 0, "pairs": 0,
                           "declared_pairs": 0, "event_checks": {},
                           "seam_kinds": frozenset(item["kind"] for item in active[mutant]),
                           "counterexamples": []}
    # A killed mutant is retired once its verdict is settled **and** every event
    # kind of its declared seam has been seen: the existential answer is the first
    # divergence, so nothing after it can change the verdict, while "the defect was
    # only ever exercised through one kind of event" is exactly the narrowing a
    # cheap batch could hide. `seam_kinds` is a per-half declaration, so the extra
    # cost is a few hundred pairs against the 38.3M the full walk spends.
    # The retained counterexample list is filled in the same order `check_half`
    # fills it (the differential first, then the invariants of the same pair), so
    # the first witness is the same one the full walk would report.
    remaining = dict(active)
    states_visited = 0
    for state, trace in states.items():
        if not remaining:
            break
        states_visited += 1
        for position, item in enumerate(union):
            owners = interested[position]
            if len(remaining) == len(active):
                live = owners
            else:
                live = [mutant for mutant in owners if mutant in remaining]
                if not live:
                    continue
            expected = half.oracle(state, item)
            kind = item["kind"]
            for mutant in live:
                result = results[mutant]
                result["pairs"] += 1
                counts = result["event_checks"]
                counts[kind] = counts.get(kind, 0) + 1
                actual = half.step(state, item, mutants=(mutant,))
                retained = result["counterexamples"]
                if actual != expected:
                    result["mismatches"] += 1
                    if len(retained) < MAX_RETAINED:
                        retained.append(_counterexample(
                            "model_matches_independent_oracle", trace, item,
                            expected=dict(expected.__dict__),
                            actual=dict(actual.__dict__)))
                # The invariants read the *mutated* executor's state, so they are
                # per-mutant work and cannot be shared; they run here in the same
                # order `check_half` runs them, which keeps the retained
                # counterexamples identical as well.
                for name in half.check(state, item, actual):
                    if len(retained) < MAX_RETAINED:
                        retained.append(_counterexample(
                            name, trace, item, expected=dict(expected.__dict__),
                            actual=dict(actual.__dict__)))
                if (early_stop and retained
                        and result["seam_kinds"] <= set(counts)):
                    del remaining[mutant]
    for mutant, result in results.items():
        # Killed means "the differential has a counterexample", which is exactly
        # `check_half`'s own status rule: a mutant that produced no divergence on
        # its declared seam -- because the seam was never reached, or because the
        # defect is masked -- fails closed here instead of passing vacuously.
        result["status"] = "passed" if result["counterexamples"] else "failed"
        result["reachable_states"] = len(states)
        result["states_visited"] = states_visited
        # The seam size is declared so a reader can recompute the pair count the
        # registry asks for: `declared_pairs == reachable_states * event_payloads`.
        # `pairs` is what this walk actually executed.
        result["event_payloads"] = len(seams[mutant])
        result["declared_pairs"] = len(states) * len(seams[mutant])
        result["seam_kinds_exercised"] = all(
            kind in result["event_checks"] for kind in result["seam_kinds"])
        result["seam_kinds"] = sorted(result["seam_kinds"])
    return results


def mutant_reports(halves=None, mutants=None, early_stop=True):
    """Batch form of `mutant_report` for every declared mutant, one pass per half.

    Each half runs its declared mutants through `mutant_matrix` once. The result is
    the same report shape `mutant_report` returns, so callers do not branch on which
    form they used; the only difference is that the expected values were shared and
    a killed mutant stopped at its first witness.

    `halves` narrows which halves are walked, exactly like `--model` narrows
    `check_model`: the report then covers only the mutants those halves declare,
    in declared order. The orphan check -- a declared mutant no half can trigger --
    belongs to the full pass, because it is the registry that is being checked.
    """
    selected = [half for half in HALVES
                if halves is None or half.name in halves]
    registry = [mutant for mutant in MUTANTS
                if mutants is None or mutant in mutants]
    by_half = {half.name: [mutant for mutant in registry
                           if _mutant_owners(mutant, half)]
               for half in selected}
    matrices = {half.name: mutant_matrix(half, by_half[half.name],
                                         early_stop=early_stop)
                for half in selected}
    reports = []
    for mutant in registry:
        owners = [half for half in selected if mutant in by_half[half.name]]
        if (halves is not None and mutants is None) and not owners:
            continue
        if not owners:
            reports.append({"mutant": mutant, "status": "failed",
                            "error": "no half declares an event seam for this mutant",
                            "counterexamples": []})
            continue
        models = []
        for half in owners:
            result = matrices[half.name][mutant]
            models.append({"model": half.name,
                           "status": result["status"],
                           "mismatches": result["mismatches"],
                           "pairs": result["pairs"],
                           "declared_pairs": result["declared_pairs"],
                           "reachable_states": result["reachable_states"],
                           "event_payloads": result["event_payloads"],
                           "event_checks": result["event_checks"],
                           "seam_kinds": result["seam_kinds"],
                           "seam_kinds_exercised": result["seam_kinds_exercised"],
                           "counterexamples": result["counterexamples"][:2]})
        reports.append({
            "mutant": mutant,
            "status": "passed" if all(model["mismatches"] for model in models)
            else "failed",
            "models": models})
    return reports


def mutant_report(mutant, early_stop=False):
    """Check one mutant in the half that declares it; fail closed if none does.

    The single-mutant form is kept so a focused check names one defect; the whole
    registry is checked by `mutant_reports`, which shares the oracle across mutants.
    By default this is the *full* seam walk (`check_mutant`), so a caller that wants
    the pre-optimisation answer still gets it; `early_stop=True` routes through the
    same first-witness walk the gate uses, and the suite requires the two to agree.
    """
    owners = [half for half in HALVES if _mutant_owners(mutant, half)]
    if not owners:
        return {"mutant": mutant, "status": "failed",
                "error": "no half declares an event seam for this mutant",
                "counterexamples": []}
    if early_stop:
        reports = []
        for half in owners:
            result = mutant_matrix(half, [mutant], early_stop=True)[mutant]
            # `mutant_matrix` reports a killed mutant as "passed" (the property it
            # checks is "this defect is caught"); `check_half` reports the same fact
            # as a "failed" differential. This form speaks the latter because it is
            # the shape `mutant_report` returns either way.
            reports.append({"status": "failed" if result["counterexamples"]
                            else "passed",
                            "coverage": {"differential": {
                                "mismatches": result["mismatches"]}},
                            "counterexamples": result["counterexamples"]})
    else:
        reports = [check_mutant(mutant, half.name) for half in owners]
    return {"mutant": mutant,
            "status": "passed" if all(report["status"] == "failed"
                                      for report in reports) else "failed",
            "models": [{"model": half.name,
                        "status": report["status"],
                        "mismatches": report["coverage"]["differential"]["mismatches"],
                        "counterexamples": report["counterexamples"][:2]}
                       for half, report in zip(owners, reports)]}


def audit_equivalence(halves=None):
    """Full-registry early-stop equivalence audit: the `make formal-audit` answer.

    The gate's mutant check is existential and stops at a mutant's first witness, so
    it answers "is this defect caught?" without ever proving that stopping early did
    not hide a *later* divergence. This audit walks every declared mutant twice --
    once at its first witness (`early_stop=True`, the gate) and once to the end of
    its declared seam (`early_stop=False`, the pre-optimisation shape) -- and
    requires the two to agree on both the verdict and the first counterexample.

    It is deliberately *not* part of `verify-formal`: the full walk costs ~360s on
    this host (the gate's early stop costs ~9s), and the suite only pins a
    cost-capped shard of it, so this target is the evidence that the shard's claim
    really covers all 85 mutants. The report carries `source_sha256` and a digest per
    mutant verdict so a later reader can tell which model source the equivalence was
    measured against.
    """
    selected = [half for half in HALVES
                if halves is None or half.name in halves]
    registry = [mutant for mutant in MUTANTS
                if any(_mutant_owners(mutant, half) for half in selected)]
    fast = {report["mutant"]: report
            for report in mutant_reports(halves=[half.name for half in selected],
                                         mutants=registry)}
    full = {report["mutant"]: report
            for report in mutant_reports(halves=[half.name for half in selected],
                                         mutants=registry, early_stop=False)}
    disagreements = []
    verdicts = {}
    for mutant in registry:
        left, right = fast.get(mutant), full.get(mutant)
        if left is None or right is None:
            disagreements.append({"mutant": mutant,
                                  "reason": "one of the two passes reported no entry"})
            continue
        left_witness = [(item["model"], item["counterexamples"][0]
                         if item["counterexamples"] else None)
                        for item in left.get("models", [])]
        right_witness = [(item["model"], item["counterexamples"][0]
                          if item["counterexamples"] else None)
                         for item in right.get("models", [])]
        verdicts[mutant] = hashlib.sha256(
            json.dumps([left["status"], right["status"], left_witness],
                       sort_keys=True, ensure_ascii=False).encode("utf-8")
        ).hexdigest()
        if left["status"] != right["status"]:
            disagreements.append({"mutant": mutant, "reason": "verdicts disagree",
                                  "early_stop": left["status"],
                                  "full": right["status"]})
        elif left_witness != right_witness:
            disagreements.append({"mutant": mutant,
                                  "reason": "first counterexamples disagree",
                                  "early_stop": left_witness,
                                  "full": right_witness})
    return {"schema_version": SCHEMA_VERSION,
            "status": "failed" if disagreements else "passed",
            "method": "full-registry early-stop equivalence (first witness vs seam end)",
            "scope": "every declared mutant of the walked halves, both walk modes",
            "halves": [half.name for half in selected],
            "mutants": len(registry),
            "agreements": len(registry) - len(disagreements),
            "verdict_sha256": hashlib.sha256(
                json.dumps(verdicts, sort_keys=True, ensure_ascii=False)
                .encode("utf-8")).hexdigest(),
            "disagreements": disagreements}


def _producer():
    """Provenance of this report: exactly which model source produced it.

    The `verify-formal` recipe writes the report to `--output` and the suite re-reads
    it instead of walking the 11.12M-pair matrix a second time. That reuse is only
    sound while the artifact provably came from the source under test, so the source
    digest travels with the report and a reader (or the suite) can refuse a stale or
    foreign file rather than silently accepting another build's answer.
    """
    return {"source": "tools/lan_operation_formal.py",
            "source_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "python": sys.version.split()[0],
            "schema_version": SCHEMA_VERSION}


def _emit(document, output=None):
    """Print the report, and mirror the exact same bytes to `--output`.

    The mirror is what lets the suite check the CLI's whole-matrix answer without
    paying for a second 11.12M-pair run: the file is the CLI's own serialisation, and
    the suite binds to its `producer.source_sha256`. Printing first keeps the make
    log unchanged; the file is written through a temporary name so a failed run
    cannot leave a half-written artifact that a later reader would accept.
    """
    document = {**document, "producer": _producer()}
    text = json.dumps(document, indent=2, ensure_ascii=False)
    print(text)
    if output is not None:
        path = Path(output)
        path.parent.mkdir(parents=True, exist_ok=True)
        temporary = path.with_name(path.name + ".tmp")
        temporary.write_text(text + "\n", encoding="utf-8")
        temporary.replace(path)
    return 0 if document["status"] == "passed" else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disable-differential", action="store_true",
                        help=argparse.SUPPRESS)
    parser.add_argument("--mutant", action="append", choices=MUTANTS, default=[],
                        help=argparse.SUPPRESS)
    parser.add_argument("--all-mutants", action="store_true",
                        help=argparse.SUPPRESS)
    parser.add_argument("--model", action="append", choices=[half.name for half in HALVES],
                        default=[], help=argparse.SUPPRESS)
    parser.add_argument("--output", type=Path, default=None,
                        help=argparse.SUPPRESS)
    parser.add_argument("--audit-mutants", action="store_true",
                        help=argparse.SUPPRESS)
    parser.add_argument("--walk-disabled-matrix", action="store_true",
                        help=argparse.SUPPRESS)
    parser.add_argument("--audit-equivalence", action="store_true",
                        help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.audit_equivalence:
        return _emit(audit_equivalence(halves=args.model or None), args.output)
    if args.all_mutants and args.mutant:
        parser.error("--all-mutants and --mutant are one or the other")
    if args.all_mutants:
        reports = mutant_reports(halves=args.model or None,
                                 early_stop=not args.audit_mutants)
        return _emit({"schema_version": SCHEMA_VERSION,
                      "status": "passed" if all(report["status"] == "passed"
                                                for report in reports) else "failed",
                      "early_stop": not args.audit_mutants,
                      "mutants": reports}, args.output)
    if args.mutant:
        reports = [mutant_report(mutant, early_stop=not args.audit_mutants)
                   for mutant in args.mutant]
        return _emit({"schema_version": SCHEMA_VERSION,
                      "status": "passed" if all(report["status"] == "passed"
                                                for report in reports) else "failed",
                      "early_stop": not args.audit_mutants,
                      "mutants": reports}, args.output)
    report = check_model(differential=not args.disable_differential,
                         mutants=tuple(args.mutant),
                         halves=args.model or None,
                         run_matrix=args.walk_disabled_matrix)
    return _emit(report, args.output)


if __name__ == "__main__":
    sys.exit(main())
