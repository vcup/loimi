"""LAN contract fixtures: independent expected transitions, executors and defects."""

import itertools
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
# maps them to 需恢复 -- but they are observable as a *refusal*: `start` while
# `Stopping` and `stop` while `Stopping` both return `already_*` with no effect.
# The model therefore tracks them as an internal phase distinct from the three
# state words, which is what makes the concurrency contract checkable.
PHASES = ("stopped", "running", "needs_recovery")
INTERNAL_PHASES = PHASES + ("starting", "stopping")
# Closed state vocabulary, docs/ui/data-contract.md §R3: only these three are ours.
STATES = ("运行中", "已停用", "需恢复")
STATE_WORDS = {"stopped": "已停用", "running": "运行中", "needs_recovery": "需恢复"}
# `Phase::state()`: the in-flight phases report 需恢复, never 已停用/运行中.
INTERNAL_STATE_WORDS = {
    "stopped": "已停用", "running": "运行中", "needs_recovery": "需恢复",
    "starting": "需恢复", "stopping": "需恢复",
}

# --- The namespace forwarding record (P0-4/P0-5) ---------------------------
# `ip_forward` is one sysctl for the whole network namespace, so the durable
# record is one per namespace incarnation and names the slice (lease digest) that
# owns it. Seven forms, in two very different classes:
#
# * `absent` -- nobody claimed it: a start reserves it, a stop is a no-op;
# * `ours` -- this slice owns it: it may reserve, write and release;
# * `foreign` -- a live owner in this namespace: the one form that *refuses* a
#   mutation (`forwarding_foreign`) with zero writes;
# * `foreign_namespace`, `legacy`, `superseded`, `unreadable` -- **unprovable**
#   evidence: the pre-state was observed in a namespace incarnation, build or
#   file form this slice cannot prove is its own. It is never adopted, restored,
#   rewritten or deleted, it does **not** block a start, and the observation
#   reports it as `restore_pending` instead.
#
# The earlier model had a NAT table dimension (three foreign table identities and
# a same-CIDR sibling). The nftables backend was deleted with the ownct datapath:
# there is no table to own or delete, and the record plus the sysctl is the whole
# resource. Those values are retired rather than renamed.
RECORD_OWNERS = ("absent", "ours", "foreign", "foreign_namespace", "legacy",
                 "superseded", "unreadable")
UNPROVABLE_RECORDS = ("foreign_namespace", "legacy", "superseded", "unreadable")
# The one form that is a live owner and therefore refuses.
FOREIGN_RECORDS = ("foreign",)
# The refusal / kind word each non-ours form reports (the operator's next step
# differs). `foreign` is a refusal; the other four are reported pending.
FOREIGN_FORWARDING = "forwarding_foreign"
FOREIGN_NAMESPACE = "forwarding_foreign_namespace"
NO_NAMESPACE = "forwarding_state_no_namespace"
RECORD_WORDS = {
    "foreign": FOREIGN_FORWARDING,
    "foreign_namespace": FOREIGN_NAMESPACE,
    "legacy": "forwarding_legacy_baseline",
    "superseded": NO_NAMESPACE,
    "unreadable": "forwarding_state_unreadable",
}
# The abstract lifecycle outcome each record report maps to. A live foreign
# owner is a refusal; an unprovable form is pending evidence. The suite pins this
# as a relation so a word the ownership half can produce cannot lack a caller
# vocabulary.
PENDING_OUTCOME = "nat_forwarding_pending"
RECORD_OUTCOMES = {
    FOREIGN_FORWARDING: FOREIGN_FORWARDING,
    **{RECORD_WORDS[form]: PENDING_OUTCOME for form in UNPROVABLE_RECORDS},
}
# The durable baseline this slice owes a restore for, or `None` when it owns no
# record. A record that names this slice carries a baseline; every other form
# carries none *for this slice* (another slice's baseline is its own evidence).
BASELINE_VALUES = (None, "0", "1")
LOADS = ("disabled", "corrupt", "ok")
# What `start`'s socket reservation reports. `dns_failed` is the second failure
# domain: the DHCP socket bound and will serve, only the resolver did not, so the
# slice runs without advertising option 6.
BIND_OUTCOMES = ("ok", "bind_failed", "dns_failed")
# `nat.apply()` outcomes: success with the pre-apply `ip_forward` value, a
# readback failure after a write attempt, and a failure of the activation step
# that follows a successful apply.
NAT_APPLIES = ("ok:0", "ok:1", "readback", "activate")
CLEANUP_OUTCOMES = ("ok", "fail")
UNBIND_OUTCOMES = ("ok", "stop_failed")
NAT_REMOVES = ("ok", "fail")
# A capability gap is a fact about the plan or the host, decided **before** the
# phase leaves `Stopped` and before the lease book, NAT or a socket is touched.
GAPS = ("none", "nat_unavailable", "source_validation_unknown_interface")
# The observation `NatController::status` projects from the sysctl and the
# record, as one closed vocabulary of *reason words*. The service layer re-words
# them (`nat_drift:` / `nat_residual:`), which is what the state machine checks.
OBSERVATION_REASONS = (
    "nat_forwarding_owned",
    "nat_forwarding_drift",
    "nat_forwarding_enabled_elsewhere",
    "nat_forwarding_disabled",
    "nat_forwarding_pending",
    "forwarding_foreign",
    "forwarding_unreadable",
)
# Someone else may flip `ip_forward`; it is a namespace-global sysctl, not a value
# this gateway can treat as its own.
EXTERNAL_FORWARDING = ("0", "1")
# `LeaseLock` ownership, as seen by *one* service. `free` is nobody holds the
# `flock`; `ours` is this service's guard, parked or in hand; `other` is another
# open file description (a second process, or a second `LanService` in this
# process that was started over the same lease file).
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
    # lifecycle (P0-4 ordering/failure domains, P0-5 records)
    "nat-before-bind",
    "bind-failure-keeps-lock",
    "bind-failure-owns-state",
    "bind-failure-enters-recovery",
    "corrupt-book-enters-recovery",
    "confirmed-cleanup-reported-recovery",
    "unconfirmed-cleanup-reported-stopped",
    "failure-reported-running",
    "foreign-start-proceeds",
    "unprovable-record-blocks-start",
    "unprovable-record-adopted",
    "unprovable-record-reported-recovery",
    "unreadable-reported-clean",
    "baseline-overwritten-by-adoption",
    "lock-second-owner-adopted",
    "lock-refusal-records-side-effects",
    "lock-not-reused-by-retry",
    "in-flight-start-during",
    "in-flight-stop-during",
    "in-flight-reported-running",
    "start-twice-second-apply",
    "status-writes-phase",
    "status-claims-running-on-disabled",
    "stopped-owned-baseline-reported-stopped",
    "stopped-foreign-reported-stopped",
    "stop-duplicate-effects",
    "stop-claims-stopped-while-owning",
    "stop-skips-nat-release",
    "stop-rewrites-unowned-forwarding",
    "unprovable-record-deleted-by-stop",
    "foreign-record-deleted-by-stop",
    "baseline-kept-after-release",
    "baseline-restore-from-transient-observation",
    "lock-kept-after-confirmed-unwind",
    "lock-released-while-owning",
    "restart-claims-stopped-while-owning",
    "external-forwarding-claimed",
    "lease-quarantined-client-offered",
    "wire-offer-quarantined-client",
    "wire-quarantined-discover-naks",
    "wire-quarantine-counts-as-lease-error",
    "wire-peer-quarantine-reported-as-in-use",
    "wire-peer-quarantine-blocks-own-client",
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
    # namespace forwarding ownership: the record's own protocol (P0-5: the four
    # unprovable forms are evidence, never ownership; a live foreign owner is the
    # one refusal). `unprovable-record-adopted` is declared once and owned by both
    # halves, exactly like `foreign-record-adopted`.
    "unprovable-record-deleted",
    "unprovable-record-refused-by-status",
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
#
# `service.rs`'s `start`/`stop`/`status` for one LAN slice, with the two
# failure domains P0-4 introduced and the record protocol P0-5 introduced:
#
#   * ordering: the sockets are reserved **before** any NAT/sysctl write, so a
#     bind failure owns nothing and is a retryable `已停用`; a corrupt lease file
#     stops the start even earlier; a capability gap is refused before the phase
#     leaves `Stopped`.
#   * cleanup: only a post-bind failure whose unwind cannot be confirmed is
#     `需恢复`, and only it keeps the cross-process guard and the baseline.
#   * records: a live foreign owner refuses with zero writes; the four unprovable
#     forms (another namespace incarnation, an earlier build's name, the
#     pre-global file, an unreadable file) never block a start, are never
#     adopted/restored/deleted, and are reported as `restore_pending`.
#   * DNS: the resolver is a second failure domain. Its bind failure leaves the
#     DHCP socket serving (`运行中`), sets `dns_bind_error`, omits option 6, and
#     clears on `stop`; it never becomes `需恢复` by itself.
#
# The oracle is the declarative relation; the executor mutates resources in
# acquisition order and is the only side that sees defects.


@dataclass(frozen=True)
class LifecycleState:
    """`LanService` phase, the durable record and the resources it claims.

    `record_owner` is the namespace forwarding record's form, one of seven:
    `absent` and `ours` are this slice's to write, `foreign` is a live owner in
    this namespace and the one form that refuses a mutation, and
    `foreign_namespace`/`legacy`/`superseded`/`unreadable` are **unprovable**
    evidence of a pre-state this build may not act on. An unprovable form never
    blocks a start, is never adopted, restored, rewritten or deleted, and is
    reported as `restore_pending` instead.

    `baseline` is the persisted pre-state: the `ip_forward` value observed before
    this lineage's *first* write. It is written once (first write wins), survives
    attempts and process death, is what a restore puts back, and is deleted by the
    release that ends the ownership. `None` means no record this slice may act on.

    `applied` is **this instance's** claim that it wrote `ip_forward`; a fresh
    process inherits the record and the sysctl but not the claim, which is what
    lets `status` tell "this gateway enabled it" from "it was already on".
    `owned` is the backend's own datapath resource (the ownct attachments) being
    provably this slice's; `forwarding` is the *observed* sysctl value
    (`0`, `1`, or `unreadable`), and `forwarding_claim` records who last wrote it:
    `us` only when this instance applied it beside an `ours` record, `external`
    when someone else enabled it, `none` when it is off or unreadable.

    `nat` is the last `NatController::status` observation word (`owned`,
    `running`, `absent`, `unreadable`, `foreign`, `pending`).

    `stored_reason` is what `inner.reason` holds; `state_word`/`reason` are the
    *reported* pair (`LanService::status`), which for a `Stopped` slice can differ
    from the stored reason (a residual debt re-words it to `nat_residual: …; last=…`).

    `dns` is the resolver half of the bind result: `none` before a start, `ok` when
    the resolver bound (or none was configured), `failed` when the DHCP socket
    bound and only the DNS pair did not. `dns_error` is the status flag that goes
    with it and is cleared by `stop`.

    `lock` is this service's view of the cross-process `flock` on
    `<lease_path>.lock`: `ours` is the guard it holds (parked after an attempt
    that could not confirm its unwind), `other` is a different open file
    description holding it, `free` is nobody. `refusals` counts calls the phase
    guard or the lock turned away before any resource was touched.
    """

    phase: str = "stopped"
    state_word: str = "已停用"
    reason: str = "lan_disabled"
    stored_reason: str = "lan_disabled"
    record_owner: str = "absent"
    baseline: str | None = None
    forwarding: str = "0"
    sysctl_ok: bool = True
    forwarding_claim: str = "none"
    applied: bool = False
    owned: bool = False
    nat: str = "absent"
    dns: str = "none"
    dns_error: bool = False
    bound: bool = False
    book: bool = False
    applies: int = 0
    removes: int = 0
    binds: int = 0
    unbinds: int = 0
    reads: int = 0
    refusals: int = 0
    lock: str = "free"
    lock_acquires: int = 0
    lock_refusals: int = 0
    lock_refused: bool = False


def _observe(record, forwarding, sysctl_ok, owned, applied):
    """`NatController::status` as one pure projection.

    Returns `(word, state, reason, pending)` where `word` is the model's
    observation vocabulary, `state`/`reason` are the `NatStatus` pair and
    `pending` is `restore_pending` (only an unprovable record sets it). The
    record outranks the sysctl: reading `1` and reporting "enabled elsewhere"
    over a record naming another slice would hide the collision the record exists
    to expose, and an unreadable record must not collapse into `已停用`.
    """
    if not sysctl_ok:
        return ("unreadable", "需恢复", "forwarding_unreadable", False)
    if record == "foreign":
        return ("foreign", "需恢复", FOREIGN_FORWARDING, False)
    if record in UNPROVABLE_RECORDS:
        return ("pending", "已停用", PENDING_OUTCOME, True)
    if owned:
        if applied and forwarding == "1":
            return ("owned", "运行中", "nat_forwarding_owned", False)
        return ("owned", "需恢复", "nat_forwarding_drift", False)
    if applied and forwarding == "1":
        return ("running", "运行中", "nat_forwarding_owned", False)
    if applied:
        return ("absent", "需恢复", "nat_forwarding_drift", False)
    if forwarding == "1":
        return ("absent", "已停用", "nat_forwarding_enabled_elsewhere", False)
    return ("absent", "已停用", "nat_forwarding_disabled", False)


def _service_word(phase, stored_reason, record, baseline, forwarding, sysctl_ok,
                  owned, applied):
    """`LanService::status`'s `(state, reason)` match as one rule.

    A running slice whose observation is not `运行中` is drift -- **except** when
    the only gap is an unprovable record reported pending: this slice owns no
    forwarding to have lost and is serving. A stopped slice is only `已停用` when
    it can positively show nothing of ours is left: an owned resource, an
    observation that is itself `需恢复` (a live foreign owner, an unreadable
    sysctl, drift), or a baseline this slice still owes.
    """
    _word, obs_state, obs_reason, pending = _observe(record, forwarding, sysctl_ok,
                                                    owned, applied)
    if phase == "running":
        if obs_state != "运行中" and not (pending and not owned):
            return "需恢复", "nat_drift: " + obs_reason
        return "运行中", stored_reason
    if phase == "stopped":
        if owned or obs_state == "需恢复":
            return "需恢复", "nat_residual: " + obs_reason + "; last=" + stored_reason
        if record == "ours" and baseline is not None:
            return "需恢复", "nat_residual: forwarding_restore_pending; last=" + stored_reason
        return "已停用", stored_reason
    return "需恢复", stored_reason


def _settle(state):
    """Derive the observation word and the reported pair from the state fields."""
    word, _, _, _ = _observe(state.record_owner, state.forwarding, state.sysctl_ok,
                             state.owned, state.applied)
    if state.phase in ("starting", "stopping"):
        return _evolve(state, state_word="需恢复", reason=state.stored_reason,
                       nat=word)
    state_word, reason = _service_word(state.phase, state.stored_reason,
                                       state.record_owner, state.baseline,
                                       state.forwarding, state.sysctl_ok,
                                       state.owned, state.applied)
    return _evolve(state, state_word=state_word, reason=reason, nat=word)


def _claim(value):
    """Who owns an `ip_forward` value that is not ours: nobody, or someone else."""
    return "external" if value == "1" else "none"


def _claim_of(state, forwarding):
    """The claim this slice may make after observing `forwarding`.

    `us` needs this instance to have applied and the record to still name this
    slice: an external write of `1` is never claimed, and a record that stopped
    naming us takes the claim with it.
    """
    if state.applied and forwarding == "1" and state.sysctl_ok \
            and state.record_owner == "ours":
        return "us"
    return _claim(forwarding)


def _write_once(baseline, before):
    """First write wins: an adoption never overwrites the recorded baseline."""
    return baseline if baseline is not None else before


def _refused(state):
    """A call the phase guard turned away: only the refusal counter moves."""
    return _evolve(state, refusals=state.refusals + 1)


def lifecycle_initial(forwarding="0", sysctl_ok=True, owned=False, baseline=None,
                      record_owner=None):
    """A fresh process whose phase is `Stopped`, at the first observable instant.

    The arguments are the *durable* facts a fresh process inherits rather than
    chooses: what the kernel currently shows (`forwarding`, `owned`) and what the
    namespace record says (`record_owner`, `baseline`). The default call is the
    clean gateway that owns nothing. `record_owner="ours"` with a `baseline` is
    the state a dead predecessor left behind, which the release contract and the
    `需恢复` rule are about; `owned=True` is the ownct attachments it left too.
    """
    if record_owner is None:
        record_owner = "ours" if baseline is not None else "absent"
    if record_owner == "ours" and baseline is None:
        baseline = "0"
    if record_owner != "ours":
        # `owned`/`applied` need a record that names this slice to be provable.
        owned = False
    fresh = LifecycleState(phase="stopped", stored_reason="lan_disabled",
                           reason="lan_disabled", record_owner=record_owner,
                           baseline=baseline, forwarding=forwarding,
                           sysctl_ok=sysctl_ok, owned=owned,
                           forwarding_claim=("none" if not sysctl_ok
                                             else _claim(forwarding)))
    return _settle(fresh)


def lifecycle_event_space():
    # A call's payload is the set of seam outcomes its critical section observes.
    # `nat` is the *kind* of the apply outcome; the value it reads before writing
    # is the state's own `forwarding`, so no payload can assert a pre-state the
    # machine does not hold.
    payloads = list(itertools.product(LOADS, NAT_APPLIES, BIND_OUTCOMES,
                                      CLEANUP_OUTCOMES))
    events = [{"kind": "start", "load": load, "nat": nat, "bind": bind,
               "cleanup": cleanup} for load, nat, bind, cleanup in payloads]
    events += [{"kind": "start_finish", "load": load, "nat": nat, "bind": bind,
                "cleanup": cleanup}
               for load, nat, bind, cleanup in payloads if load != "disabled"]
    # A start whose `try_acquire` fails: the competing-gateway refusal and the
    # unusable-lock-file failure are both reachable outcomes of the same call.
    events += [{"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
                "cleanup": "ok", "acquire": acquire}
               for acquire in ("held", "unopenable")]
    events += [{"kind": "start_begin", "load": "ok", "acquire": acquire}
               for acquire in ("held", "unopenable")]
    # A capability gap is a fact about the plan or host, refused before the phase
    # leaves `Stopped`: nothing is bound, applied or recorded, and the guard goes.
    events += [{"kind": "start", "load": "ok", "nat": "ok", "bind": "ok",
                "cleanup": "ok", "gap": gap}
               for gap in GAPS if gap != "none"]
    events += [{"kind": "start_begin", "load": "ok", "gap": "nat_unavailable"}]
    events += [{"kind": "start_begin", "load": load} for load in LOADS]
    events += [{"kind": "stop", "unbind": unbind, "remove": remove}
               for unbind, remove in itertools.product(UNBIND_OUTCOMES, NAT_REMOVES)]
    events += [{"kind": "stop_finish", "unbind": unbind, "remove": remove}
               for unbind, remove in itertools.product(UNBIND_OUTCOMES, NAT_REMOVES)]
    events += [{"kind": "stop_begin"}]
    # `status` reads the observation and nothing else; it is the only call that can
    # observe an in-flight phase.
    events += [{"kind": "status"}]
    # A (re)start is a new process: every in-memory claim and transient observation
    # is gone, and the durable record plus the kernel state are what it inherits.
    # `owned` is only meaningful beside an `ours` record (see `lifecycle_initial`).
    for record in RECORD_OWNERS:
        for forwarding in ("0", "1"):
            for sysctl_ok in (True, False):
                owned_values = (False, True) if record == "ours" else (False,)
                for owned in owned_values:
                    events.append({"kind": "restart", "record": record,
                                   "forwarding": forwarding,
                                   "sysctl_ok": sysctl_ok, "owned": owned})
    # Another process may replace the record, and the sysctl is namespace-global:
    # someone else may flip it or make it unreadable at any time. None of that may
    # grant or revoke ownership on its own.
    events += [{"kind": "external_record", "record": record}
               for record in RECORD_OWNERS]
    events += [{"kind": "external_forwarding", "value": value}
               for value in EXTERNAL_FORWARDING]
    events += [{"kind": "sysctl_unreadable"}, {"kind": "sysctl_readable"}]
    events += [{"kind": "lock_acquire"}, {"kind": "lock_release"}]
    events += [{"kind": "lock_holder_exits"}, {"kind": "lock_holder_appears"}]
    return events


def _running_reason(item):
    return "lan_running_dns_bind_failed" if item.get("bind") == "dns_failed" else "lan_running"


def _start_entry(state, item):
    """`start`'s entry: phase guard, cross-process guard, capability probe."""
    if item.get("load") == "disabled":
        return state
    if state.phase in ("running", "starting", "stopping"):
        return _refused(state)
    if state.lock == "ours":
        held = state
    else:
        acquire = item.get("acquire", "ok")
        if state.lock == "other" or acquire in ("held", "unopenable"):
            refused = _evolve(state, lock_refusals=state.lock_refusals + 1,
                              refusals=state.refusals + 1, lock_refused=True)
            if state.lock == "free" and acquire == "held":
                refused = _evolve(refused, lock="other")
            if refused.phase == "stopped":
                # Only a stopped slice may adopt the refusal as its reason: a
                # `需恢复` reason names a failure of this slice.
                refused = _evolve(refused, stored_reason="lan_already_running")
            return _settle(refused)
        held = _evolve(state, lock="ours", lock_acquires=state.lock_acquires + 1)
    gap = item.get("gap", "none")
    if gap != "none":
        # Refused before the phase leaves `Stopped` and before the lease book, NAT
        # or a socket is touched. The guard goes with the attempt.
        dropped = _evolve(held, lock="free", lock_refused=False)
        if dropped.phase == "stopped":
            dropped = _evolve(dropped, stored_reason=gap)
        return _settle(dropped)
    return _evolve(held, phase="starting", stored_reason="lan_starting",
                   state_word="需恢复", reason="lan_starting", lock_refused=False)


def _start_finish(state, item):
    """`start`'s critical section: book, bind, then NAT; unwind on failure."""
    if state.phase != "starting":
        return _refused(state)
    if item.get("load") == "corrupt":
        # A fact about the input, not kernel state: nothing bound, applied or
        # recorded, and the guard is dropped so the operator can fix the file.
        return _settle(_evolve(state, phase="stopped", stored_reason="lease_corrupt",
                               refusals=state.refusals + 1, lock="free",
                               bound=False, book=False, dns="none", dns_error=False))
    if item.get("bind") == "bind_failed":
        # P0-4: the sockets are reserved before any NAT write, so this owns nothing.
        return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                               refusals=state.refusals + 1, lock="free",
                               bound=False, book=False, dns="none", dns_error=False))
    s = _evolve(state, binds=state.binds + 1,
                dns=("failed" if item["bind"] == "dns_failed" else "ok"),
                dns_error=(item["bind"] == "dns_failed"))
    s = _evolve(s, applies=s.applies + 1)
    if not s.sysctl_ok:
        # The pre-state cannot be read, so no restore write can be confirmed. Every
        # record except this slice's own needs no restore write, which is the one
        # case a confirmed unwind can still reach `Stopped`.
        s = _evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                    bound=False, book=False, dns="none", dns_error=False)
        if s.record_owner == "ours" or item.get("cleanup") != "ok":
            return _settle(_evolve(s, phase="needs_recovery",
                                   stored_reason="forwarding_unreadable", lock="ours"))
        return _settle(_evolve(s, phase="stopped",
                               stored_reason="forwarding_unreadable", lock="free"))
    if s.record_owner == "foreign":
        # The one record collision that still refuses. The sockets bound, so the
        # start unwinds them; no sysctl, record or baseline is written.
        s = _evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                    bound=False, book=False, dns="none", dns_error=False)
        if item.get("cleanup") == "ok":
            return _settle(_evolve(s, phase="stopped", stored_reason=FOREIGN_FORWARDING,
                                   lock="free"))
        return _settle(_evolve(s, phase="needs_recovery",
                               stored_reason="cleanup_unconfirmed", lock="ours"))
    if s.record_owner in UNPROVABLE_RECORDS:
        # Evidence is not a refusal: nothing is adopted, written or restored, and
        # the slice serves DHCP/DNS without owning forwarding.
        return _settle(_evolve(s, phase="running", stored_reason=_running_reason(item),
                               bound=True, book=True, lock="ours"))
    if item.get("nat") == "ok":
        pre = s.forwarding
        baseline = _write_once(s.baseline, pre)
        return _settle(_evolve(s, baseline=baseline, record_owner="ours",
                               forwarding="1", owned=True, applied=True,
                               forwarding_claim="us", bound=True, book=True,
                               phase="running", stored_reason=_running_reason(item),
                               lock="ours"))
    pre = s.forwarding
    reason = "nat_readback" if item["nat"] == "readback" else "nat_activate"
    s = _evolve(s, refusals=s.refusals + 1)
    if item.get("cleanup") == "ok":
        # Confirmed cleanup: restore the recorded baseline, end the record the
        # attempt wrote, and drop the guard. The slice is retryable `已停用`.
        restore = s.baseline if s.baseline is not None else pre
        return _settle(_evolve(s, unbinds=s.unbinds + 1, removes=s.removes + 1,
                               forwarding=restore, baseline=None,
                               record_owner="absent", owned=False, applied=False,
                               bound=False, book=False, dns="none", dns_error=False,
                               forwarding_claim=_claim(restore), phase="stopped",
                               stored_reason=reason, lock="free"))
    # Unconfirmed: the write may be live, so the record, baseline and guard are
    # kept for the retry that reuses them.
    return _settle(_evolve(s, unbinds=s.unbinds + 1,
                           baseline=_write_once(s.baseline, pre),
                           record_owner="ours", forwarding="1", owned=True,
                           applied=True, forwarding_claim="us", bound=False,
                           book=False, dns="none", dns_error=False,
                           phase="needs_recovery",
                           stored_reason="cleanup_unconfirmed", lock="ours"))


def _release(state, item, unbind_called):
    """`stop`'s release: unbind (when there is a socket), then NAT, then report.

    The two halves are independent, exactly like `stop_locked`: `nat.remove()` runs
    even when the unbind failed, and a NAT release that succeeds restores and ends
    the record it owned. Only a *confirmed* pair returns to `Stopped`; an unbind
    that failed leaves the slice `需恢复` with the guard kept, holding no record.
    A foreign or unprovable record is left exactly as found.
    """
    unbind_ok = (not unbind_called) or item.get("unbind", "not_owned") == "ok"
    remove_ok = item.get("remove", "ok") == "ok"
    s = _evolve(state, unbinds=state.unbinds + (1 if unbind_called else 0),
                bound=False, book=False, dns="none", dns_error=False,
                removes=state.removes + (1 if remove_ok else 0))
    if remove_ok:
        if s.record_owner == "ours":
            restored = s.baseline if s.baseline is not None else s.forwarding
            s = _evolve(s, forwarding=restored, baseline=None,
                        record_owner="absent", forwarding_claim=_claim(restored))
        s = _evolve(s, owned=False, applied=False)
    if unbind_ok and remove_ok:
        s = _evolve(s, phase="stopped", stored_reason="lan_stopped",
                    lock=("free" if s.lock == "ours" else s.lock))
        return _settle(s)
    return _settle(_evolve(s, phase="needs_recovery",
                           stored_reason="lan_stop_incomplete",
                           lock=("other" if s.lock == "other" else "ours")))


def _stop_entry(state, item):
    """`stop`: the phase guard, then the release (or the stopped-slice cleanup)."""
    if state.phase == "stopping":
        return _refused(state)
    if state.phase == "stopped":
        # `stop_stopped`: the phase alone is not evidence that nothing is owned.
        debt = state.record_owner == "ours" and state.baseline is not None
        if not state.owned and not debt:
            if state.lock == "ours":
                return _evolve(state, lock="free")
            return state
        if state.lock == "other":
            if not state.owned:
                return state
            return _settle(_evolve(state, phase="needs_recovery",
                                   stored_reason="nat_residual_locked"))
        s = state
        if s.lock == "free":
            s = _evolve(s, lock="ours", lock_acquires=s.lock_acquires + 1)
        if item["kind"] == "stop_begin":
            return s
        return _release(s, item, unbind_called=False)
    s = _evolve(state, phase="stopping", stored_reason="lan_stopping",
                state_word="需恢复", reason="lan_stopping")
    if item["kind"] == "stop_begin":
        return s
    return _release(s, item, unbind_called=True)


def lifecycle_oracle(state, item):
    """Declarative lifecycle rules; the ordering *is* the contract."""
    kind = item["kind"]
    if kind in ("start", "start_begin"):
        if item.get("load") == "disabled":
            return state
        if state.phase in ("running", "starting", "stopping"):
            return _refused(state)
        begun = _start_entry(state, item)
        if kind == "start_begin" or begun.phase != "starting":
            return begun
        return _start_finish(begun, item)
    if kind == "start_finish":
        return _start_finish(state, item)
    if kind in ("stop", "stop_begin"):
        return _stop_entry(state, item)
    if kind == "stop_finish":
        if state.phase != "stopping":
            return _refused(state)
        return _release(state, item, unbind_called=True)
    if kind == "status":
        return _evolve(state, reads=state.reads + 1)
    if kind == "restart":
        baseline = None
        if item["record"] == "ours":
            baseline = (state.baseline if state.record_owner == "ours"
                        and state.baseline is not None else "0")
        fresh = LifecycleState(phase="stopped", stored_reason="lan_disabled",
                               reason="lan_disabled", record_owner=item["record"],
                               baseline=baseline, forwarding=item["forwarding"],
                               sysctl_ok=item["sysctl_ok"],
                               owned=(item["owned"] and item["record"] == "ours"),
                               forwarding_claim=("none" if not item["sysctl_ok"]
                                                 else _claim(item["forwarding"])))
        return _settle(fresh)
    if kind == "external_record":
        record = item["record"]
        s = _evolve(state, record_owner=record)
        if record == "ours":
            s = _evolve(s, baseline=_write_once(s.baseline, "0"))
        else:
            s = _evolve(s, baseline=None, owned=False, applied=False)
        return _settle(s)
    if kind == "external_forwarding":
        s = _evolve(state, forwarding=item["value"], sysctl_ok=True)
        return _settle(_evolve(s, forwarding_claim=_claim_of(s, item["value"])))
    if kind == "sysctl_unreadable":
        return _settle(_evolve(state, sysctl_ok=False, forwarding_claim="none"))
    if kind == "sysctl_readable":
        return _settle(_evolve(state, sysctl_ok=True))
    if kind == "lock_acquire":
        if state.lock == "free":
            return _evolve(state, lock="ours", lock_acquires=state.lock_acquires + 1)
        return state
    if kind == "lock_release":
        if state.lock == "ours" and state.phase in ("stopped", "needs_recovery"):
            return _evolve(state, lock="free")
        return state
    if kind == "lock_holder_appears":
        if state.lock == "free":
            return _evolve(state, lock="other")
        return state
    if kind == "lock_holder_exits":
        if state.lock == "other":
            return _evolve(state, lock="free")
        return state
    return state


def _step_start_entry(state, item, mutants):
    """Imperative `start` entry: phase guard, guard acquisition, capability probe."""
    if item.get("load") == "disabled":
        return state
    if state.phase in ("running", "starting", "stopping"):
        if "in-flight-start-during" in mutants and state.phase == "starting":
            return _step_start_finish(state, item, mutants)
        if "start-twice-second-apply" in mutants and state.phase == "running":
            return _step_start_finish(state, item, mutants)
        return _refused(state)
    if state.lock == "ours":
        held = state
        if "lock-not-reused-by-retry" in mutants:
            held = _evolve(held, lock_acquires=held.lock_acquires + 1)
    else:
        acquire = item.get("acquire", "ok")
        if state.lock == "other" or acquire in ("held", "unopenable"):
            refused = _evolve(state, lock_refusals=state.lock_refusals + 1,
                              refusals=state.refusals + 1, lock_refused=True)
            if state.lock == "free" and acquire == "held":
                refused = _evolve(refused, lock="other")
            if refused.phase == "stopped":
                refused = _evolve(refused, stored_reason="lan_already_running")
            if "lock-second-owner-adopted" in mutants and state.lock == "other":
                return _evolve(refused, lock="ours", lock_acquires=state.lock_acquires + 1)
            if "lock-refusal-records-side-effects" in mutants:
                refused = _evolve(refused, owned=True, applied=True, record_owner="ours",
                                  baseline="0", applies=state.applies + 1)
            return _settle(refused)
        held = _evolve(state, lock="ours", lock_acquires=state.lock_acquires + 1)
    gap = item.get("gap", "none")
    if gap != "none":
        dropped = _evolve(held, lock="free", lock_refused=False)
        if dropped.phase == "stopped":
            dropped = _evolve(dropped, stored_reason=gap)
        if "capability-gap-reported-recovery" in mutants:
            return _settle(_evolve(dropped, phase="needs_recovery"))
        if "capability-gap-claims-lock" in mutants:
            return _settle(_evolve(dropped, lock="ours"))
        return _settle(dropped)
    return _evolve(held, phase="starting", stored_reason="lan_starting",
                   state_word="需恢复", reason="lan_starting", lock_refused=False)


def _step_start_finish(state, item, mutants):
    """Imperative critical section: book, bind, NAT; unwind on failure."""
    if item.get("load") == "corrupt":
        if "corrupt-book-enters-recovery" in mutants:
            return _settle(_evolve(state, phase="needs_recovery",
                                   stored_reason="lease_corrupt",
                                   refusals=state.refusals + 1, lock="ours"))
        if "start-ignores-book-failure" in mutants:
            return _settle(_evolve(state, phase="running", stored_reason="lan_running",
                                   refusals=state.refusals + 1, bound=True, book=True,
                                   lock="ours", binds=state.binds + 1,
                                   applies=state.applies + 1))
        return _settle(_evolve(state, phase="stopped", stored_reason="lease_corrupt",
                               refusals=state.refusals + 1, lock="free",
                               bound=False, book=False, dns="none", dns_error=False))
    if item.get("bind") == "bind_failed":
        if "nat-before-bind" in mutants:
            return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                                   refusals=state.refusals + 1, lock="free",
                                   applies=state.applies + 1, bound=True,
                                   record_owner="ours", baseline="0",
                                   forwarding="1", owned=True, applied=True))
        if "bind-failure-owns-state" in mutants:
            return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                                   refusals=state.refusals + 1, lock="free",
                                   applies=state.applies + 1, binds=state.binds + 1,
                                   bound=True, book=True, record_owner="ours",
                                   baseline="0", forwarding="1", owned=True,
                                   applied=True))
        if "bind-failure-enters-recovery" in mutants:
            return _settle(_evolve(state, phase="needs_recovery",
                                   stored_reason="bind_failed",
                                   refusals=state.refusals + 1, lock="ours",
                                   applies=state.applies + 1))
        if "bind-failure-keeps-lock" in mutants:
            return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                                   refusals=state.refusals + 1, lock="ours"))
        return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                               refusals=state.refusals + 1, lock="free",
                               bound=False, book=False, dns="none", dns_error=False))
    if item["bind"] == "dns_failed" and "dns-failure-aborts-start" in mutants:
        return _settle(_evolve(state, phase="stopped", stored_reason="bind_failed",
                               refusals=state.refusals + 1, lock="free",
                               bound=False, book=False, dns="failed",
                               dns_error=True))
    s = _evolve(state, binds=state.binds + 1,
                dns=("failed" if item["bind"] == "dns_failed" else "ok"),
                dns_error=(item["bind"] == "dns_failed"))
    s = _evolve(s, applies=s.applies + 1)
    if not s.sysctl_ok:
        if "unreadable-reported-clean" in mutants:
            s = _evolve(s, sysctl_ok=True, forwarding="0")
        else:
            s = _evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                        bound=False, book=False, dns="none", dns_error=False)
            if s.record_owner == "ours" or item.get("cleanup") != "ok":
                return _settle(_evolve(s, phase="needs_recovery",
                                       stored_reason="forwarding_unreadable",
                                       lock="ours"))
            return _settle(_evolve(s, phase="stopped",
                                   stored_reason="forwarding_unreadable", lock="free"))
    if s.record_owner == "foreign":
        if "foreign-record-adopted" in mutants:
            return _settle(_evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                                   record_owner="ours", baseline=s.forwarding,
                                   forwarding="1", owned=True, applied=True,
                                   forwarding_claim="us", bound=True, book=True,
                                   phase="running", stored_reason=_running_reason(item),
                                   lock="ours"))
        if "foreign-start-proceeds" in mutants:
            return _settle(_evolve(s, refusals=s.refusals + 1, bound=True, book=True,
                                   phase="running", stored_reason=_running_reason(item),
                                   lock="ours"))
        s = _evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                    bound=False, book=False, dns="none", dns_error=False)
        if item.get("cleanup") == "ok":
            return _settle(_evolve(s, phase="stopped", stored_reason=FOREIGN_FORWARDING,
                                   lock="free"))
        return _settle(_evolve(s, phase="needs_recovery",
                               stored_reason="cleanup_unconfirmed",
                               lock=("free" if "lock-released-while-owning" in mutants
                                     else "ours")))
    if s.record_owner in UNPROVABLE_RECORDS:
        if "unprovable-record-blocks-start" in mutants:
            return _settle(_evolve(s, unbinds=s.unbinds + 1, refusals=s.refusals + 1,
                                   bound=False, book=False, dns="none", dns_error=False,
                                   phase="needs_recovery",
                                   stored_reason="cleanup_unconfirmed", lock="ours"))
        if "unprovable-record-adopted" in mutants:
            return _settle(_evolve(s, record_owner="ours", baseline=s.forwarding,
                                   forwarding="1", owned=True, applied=True,
                                   forwarding_claim="us", bound=True, book=True,
                                   phase="running", stored_reason=_running_reason(item),
                                   lock="ours"))
        return _settle(_evolve(s, bound=True, book=True, phase="running",
                               stored_reason=_running_reason(item), lock="ours"))
    if item.get("nat") == "ok":
        pre = s.forwarding
        baseline = _write_once(s.baseline, pre)
        if "baseline-overwritten-by-adoption" in mutants:
            baseline = pre
        return _settle(_evolve(s, baseline=baseline, record_owner="ours",
                               forwarding="1", owned=True, applied=True,
                               forwarding_claim="us", bound=True, book=True,
                               phase="running", stored_reason=_running_reason(item),
                               lock="ours"))
    pre = s.forwarding
    reason = "nat_readback" if item["nat"] == "readback" else "nat_activate"
    s = _evolve(s, refusals=s.refusals + 1)
    if item.get("cleanup") == "ok":
        restore = s.baseline if s.baseline is not None else pre
        if "baseline-restore-from-transient-observation" in mutants:
            restore = pre
        settled = _evolve(s, unbinds=s.unbinds + 1, removes=s.removes + 1,
                          forwarding=restore, baseline=None, record_owner="absent",
                          owned=False, applied=False, bound=False, book=False,
                          dns="none", dns_error=False,
                          forwarding_claim=_claim(restore), phase="stopped",
                          stored_reason=reason, lock="free")
        if "confirmed-cleanup-reported-recovery" in mutants:
            settled = _evolve(settled, phase="needs_recovery",
                              stored_reason="cleanup_unconfirmed", lock="ours")
        if "failure-reported-running" in mutants:
            settled = _evolve(settled, phase="running", stored_reason="lan_running")
        return _settle(settled)
    kept = _write_once(s.baseline, pre)
    if "baseline-kept-after-release" in mutants:
        kept = None
    settled = _evolve(s, unbinds=s.unbinds + 1, baseline=kept, record_owner="ours",
                      forwarding="1", owned=True, applied=True,
                      forwarding_claim="us", bound=False, book=False, dns="none",
                      dns_error=False, phase="needs_recovery",
                      stored_reason="cleanup_unconfirmed",
                      lock=("free" if "lock-released-while-owning" in mutants
                            else "ours"))
    if "unconfirmed-cleanup-reported-stopped" in mutants:
        settled = _evolve(settled, phase="stopped", stored_reason=reason, lock="free",
                          baseline=None, record_owner="absent", owned=False,
                          applied=False, forwarding=pre,
                          forwarding_claim=_claim(pre))
    if "failure-reported-running" in mutants:
        settled = _evolve(settled, phase="running", stored_reason="lan_running")
    return _settle(settled)


def _step_release(state, item, mutants, unbind_called):
    """Imperative release: unbind, then restore only what this slice owns."""
    unbind_ok = (not unbind_called) or item.get("unbind", "not_owned") == "ok"
    remove_ok = item.get("remove", "ok") == "ok"
    s = _evolve(state, unbinds=state.unbinds + (1 if unbind_called else 0),
                bound=False, book=False, dns="none", dns_error=False,
                removes=state.removes + (1 if remove_ok else 0))
    if remove_ok:
        old_record = s.record_owner
        if "stop-skips-nat-release" in mutants:
            s = _evolve(s, owned=False, applied=False)
        else:
            if old_record == "ours":
                restore = s.baseline if s.baseline is not None else s.forwarding
                if "baseline-restore-from-transient-observation" in mutants:
                    restore = "0"
                s = _evolve(s, forwarding=restore,
                            baseline=(s.baseline if "baseline-kept-after-release" in mutants
                                      else None),
                            record_owner="absent",
                            forwarding_claim=_claim(restore))
            elif "unprovable-record-deleted-by-stop" in mutants \
                    and old_record in UNPROVABLE_RECORDS:
                s = _evolve(s, record_owner="absent", baseline=None, forwarding="0")
            elif "foreign-record-deleted-by-stop" in mutants and old_record == "foreign":
                s = _evolve(s, record_owner="absent", forwarding="0")
            elif "stop-rewrites-unowned-forwarding" in mutants:
                s = _evolve(s, forwarding=s.baseline if s.baseline is not None else "0")
            s = _evolve(s, owned=False, applied=False)
    if unbind_ok and remove_ok:
        if s.lock == "ours" and "lock-kept-after-confirmed-unwind" in mutants:
            lock = "ours"
        elif s.lock == "other":
            # A guard another description holds is not this service's to drop.
            lock = "other"
        else:
            lock = "free"
        return _settle(_evolve(s, phase="stopped", stored_reason="lan_stopped",
                               lock=lock))
    if "stop-claims-stopped-while-owning" in mutants:
        return _settle(_evolve(s, phase="stopped", stored_reason="lan_stopped",
                               lock=("other" if s.lock == "other" else "free")))
    if s.lock == "other":
        lock = "other"
    elif "lock-released-while-owning" in mutants:
        lock = "free"
    else:
        lock = "ours"
    return _settle(_evolve(s, phase="needs_recovery",
                           stored_reason="lan_stop_incomplete", lock=lock))


def _step_stop_entry(state, item, mutants):
    """Imperative `stop`: phase guard, stopped-slice cleanup, then the release."""
    if state.phase == "stopping":
        if "in-flight-stop-during" in mutants and state.phase == "starting":
            return _step_release(state, item, mutants, unbind_called=True)
        return _refused(state)
    if state.phase == "stopped":
        debt = state.record_owner == "ours" and state.baseline is not None
        if not state.owned and not debt:
            if "stop-duplicate-effects" in mutants:
                return _evolve(state, unbinds=state.unbinds + 1,
                               removes=state.removes + 1)
            if state.lock == "ours" and "lock-kept-after-confirmed-unwind" not in mutants:
                return _evolve(state, lock="free")
            return state
        if state.lock == "other":
            if not state.owned:
                return state
            return _settle(_evolve(state, phase="needs_recovery",
                                   stored_reason="nat_residual_locked"))
        s = state
        if s.lock == "free":
            s = _evolve(s, lock="ours", lock_acquires=s.lock_acquires + 1)
        if item["kind"] == "stop_begin":
            return s
        return _step_release(s, item, mutants, unbind_called=False)
    if "in-flight-stop-during" in mutants and state.phase == "starting":
        return _step_release(state, item, mutants, unbind_called=True)
    s = _evolve(state, phase="stopping", stored_reason="lan_stopping",
                state_word="需恢复", reason="lan_stopping")
    if item["kind"] == "stop_begin":
        return s
    return _step_release(s, item, mutants, unbind_called=True)


def _step_status(state, item, mutants):
    """Imperative `status`: observe, and never mutate a resource."""
    s = _evolve(state, reads=state.reads + 1)
    if "status-writes-phase" in mutants and s.phase == "needs_recovery" \
            and s.record_owner == "ours":
        s = _evolve(s, phase="running", stored_reason="lan_running")
    if "status-claims-running-on-disabled" in mutants and s.phase == "stopped" \
            and _observe(s.record_owner, s.forwarding, s.sysctl_ok, s.owned,
                         s.applied)[1] == "运行中":
        s = _evolve(s, phase="running", stored_reason="lan_running")
    if "unreadable-reported-clean" in mutants and not s.sysctl_ok:
        s = _evolve(s, sysctl_ok=True, forwarding="0")
    if "stopped-owned-baseline-reported-stopped" in mutants and s.phase == "stopped" \
            and s.record_owner == "ours" and s.baseline is not None:
        s = _evolve(s, baseline=None)
    if "stopped-foreign-reported-stopped" in mutants and s.phase == "stopped" \
            and s.record_owner == "foreign":
        s = _evolve(s, record_owner="absent")
    if "unprovable-record-reported-recovery" in mutants \
            and s.record_owner in UNPROVABLE_RECORDS:
        s = _evolve(s, owned=True, applied=True)
    if "in-flight-reported-running" in mutants and s.phase in ("starting", "stopping"):
        s = _evolve(s, phase="running", stored_reason="lan_running")
    return _settle(s)


def _step_restart(state, item, mutants):
    """Imperative new process: durable facts survive, in-memory claims are gone."""
    baseline = None
    if item["record"] == "ours":
        baseline = (state.baseline if state.record_owner == "ours"
                    and state.baseline is not None else "0")
    fresh = LifecycleState(phase="stopped", stored_reason="lan_disabled",
                           reason="lan_disabled", record_owner=item["record"],
                           baseline=baseline, forwarding=item["forwarding"],
                           sysctl_ok=item["sysctl_ok"],
                           owned=(item["owned"] and item["record"] == "ours"),
                           forwarding_claim=("none" if not item["sysctl_ok"]
                                             else _claim(item["forwarding"])))
    settled = _settle(fresh)
    if "restart-claims-stopped-while-owning" in mutants \
            and state.record_owner == "ours" and state.baseline is not None \
            and item["record"] == "ours":
        settled = _settle(_evolve(settled, baseline=None, record_owner="absent"))
    return settled


def lifecycle_step(state, item, mutants=()):
    """Imperative lifecycle executor, differentially checked against the oracle."""
    kind = item["kind"]
    if kind in ("start", "start_begin"):
        begun = _step_start_entry(state, item, mutants)
        if (kind == "start_begin" or state.phase == "starting"
                or begun.phase != "starting" or begun == state):
            return begun
        return _step_start_finish(begun, item, mutants)
    if kind == "start_finish":
        if state.phase != "starting":
            return _refused(state)
        return _step_start_finish(state, item, mutants)
    if kind in ("stop", "stop_begin"):
        return _step_stop_entry(state, item, mutants)
    if kind == "stop_finish":
        if state.phase != "stopping" and "in-flight-stop-during" not in mutants:
            return _refused(state)
        return _step_release(state, item, mutants, unbind_called=True)
    if kind == "status":
        return _step_status(state, item, mutants)
    if kind == "restart":
        return _step_restart(state, item, mutants)
    if kind == "external_record":
        record = item["record"]
        s = _evolve(state, record_owner=record)
        if record == "ours":
            s = _evolve(s, baseline=_write_once(s.baseline, "0"))
        else:
            s = _evolve(s, baseline=None, owned=False, applied=False)
        return _settle(s)
    if kind == "external_forwarding":
        value = item["value"]
        s = _evolve(state, forwarding=value, sysctl_ok=True)
        s = _evolve(s, forwarding_claim=_claim_of(s, value))
        if "external-forwarding-claimed" in mutants and value == "1":
            s = _evolve(s, record_owner="ours", baseline="1", owned=True,
                        applied=True, forwarding_claim="us")
        return _settle(s)
    if kind == "sysctl_unreadable":
        return _settle(_evolve(state, sysctl_ok=False, forwarding_claim="none"))
    if kind == "sysctl_readable":
        return _settle(_evolve(state, sysctl_ok=True))
    if kind == "lock_acquire":
        if state.lock == "free":
            return _evolve(state, lock="ours",
                           lock_acquires=state.lock_acquires + 1)
        return state
    if kind == "lock_release":
        if state.lock == "ours" and state.phase in ("stopped", "needs_recovery"):
            return _evolve(state, lock="free")
        if state.lock == "ours" and "lock-released-while-owning" in mutants:
            return _evolve(state, lock="free")
        return state
    if kind == "lock_holder_appears":
        if state.lock == "free":
            return _evolve(state, lock="other")
        return state
    if kind == "lock_holder_exits":
        if state.lock == "other":
            return _evolve(state, lock="free")
        return state
    return state


LIFECYCLE_INVARIANTS = (
    # P0-4 ordering: sockets first, then NAT; a bind failure owns nothing; a
    # corrupt lease file stops the start even earlier; a capability gap is refused
    # before the phase leaves Stopped.
    "nat_is_applied_only_after_the_sockets_are_bound",
    "a_bind_failure_owns_no_kernel_state",
    "a_corrupt_lease_file_stops_the_start_before_any_bind",
    "a_capability_gap_is_refused_before_any_write",
    # P0-4 cleanup: only an unconfirmable unwind is recovery with the guard kept.
    "a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard",
    "an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard",
    # P0-4 DNS is a second failure domain.
    "a_dns_bind_failure_keeps_the_slice_running",
    "a_dns_bind_failure_is_cleared_by_stop",
    # P0-5 records.
    "a_live_foreign_owner_refuses_the_start_with_zero_writes",
    "an_unprovable_record_is_never_adopted_restored_or_written",
    "an_unprovable_record_does_not_block_the_start",
    "an_unprovable_record_does_not_make_a_stopped_slice_recovery",
    "a_stopped_slice_over_a_live_foreign_owner_is_recovery",
    "a_stopped_slice_owing_a_baseline_is_recovery",
    "an_unreadable_sysctl_is_never_reported_stopped",
    "forwarding_drift_on_a_running_slice_is_recovery",
    # Phase and resource rules.
    "a_successful_start_reaches_running",
    "a_failed_start_never_reports_running",
    "running_requires_bound_sockets_the_book_a_guard_and_ownership",
    "start_twice_is_refused_without_effects",
    "a_second_owner_is_refused_without_effects",
    "in_flight_calls_are_refused_without_effects",
    "in_flight_is_never_reported_running",
    "start_entry_owns_nothing_yet",
    "stop_entry_releases_nothing_yet",
    "duplicate_stop_has_no_effects",
    "stop_releases_sockets_book_and_nat",
    "a_stop_with_failed_cleanup_is_recovery_with_the_guard_kept",
    "a_confirmed_stop_releases_everything_and_the_guard",
    "a_stop_never_writes_a_record_it_does_not_own",
    "a_stop_restores_the_recorded_baseline_with_its_release",
    "a_baseline_is_released_only_with_its_restore",
    "a_baseline_is_never_overwritten_by_a_start",
    "a_recovery_retry_reuses_the_parked_guard",
    "a_restart_preserves_the_durable_record_and_clears_the_process_state",
    "external_forwarding_is_never_claimed_as_ours",
    "status_is_read_only",
    "status_never_claims_stopped_while_owning",
    "status_never_claims_running_without_an_owned_resource",
    "running_without_enabled_forwarding_is_recovery",
    "stopped_holds_no_sockets_or_book",
)


def lifecycle_invariants(before, item, after):
    """Per-transition checks over the *executed* successor (mutant-sensitive)."""
    failures = []
    kind = item["kind"]
    start_like = kind in ("start", "start_begin", "start_finish")
    stop_like = kind in ("stop", "stop_begin", "stop_finish")
    fresh_start = kind == "start_finish" and before.phase == "starting"
    fresh_stop = kind == "stop_finish" and before.phase == "stopping"
    refused = after.refusals > before.refusals
    zero_effect = (after.refusals == before.refusals + 1
                   and after.binds == before.binds and after.unbinds == before.unbinds
                   and after.applies == before.applies
                   and after.removes == before.removes)

    def fail(name):
        failures.append(name)

    # --- ordering and failure domains ---------------------------------------
    if after.applies > before.applies and after.binds == before.binds:
        fail("nat_is_applied_only_after_the_sockets_are_bound")
    if fresh_start and item.get("load") == "corrupt":
        if after.phase != "stopped" or after.binds != before.binds \
                or after.applies != before.applies or after.bound or after.book:
            fail("a_corrupt_lease_file_stops_the_start_before_any_bind")
    if fresh_start and item.get("load") != "corrupt" and item.get("bind") == "bind_failed":
        if after.phase != "stopped" or after.lock != "free" \
                or after.applies != before.applies or after.binds != before.binds \
                or after.owned != before.owned or after.bound != before.bound \
                or after.book != before.book or after.record_owner != before.record_owner \
                or after.baseline != before.baseline \
                or after.forwarding != before.forwarding:
            fail("a_bind_failure_owns_no_kernel_state")
    if start_like and item.get("gap", "none") != "none" \
            and before.phase in ("stopped", "needs_recovery"):
        if after.phase != before.phase or after.applies != before.applies \
                or after.binds != before.binds or after.bound or after.book \
                or after.record_owner != before.record_owner \
                or after.baseline != before.baseline \
                or after.forwarding != before.forwarding \
                or (after.lock != before.lock
                    and not (before.lock == "ours" and after.lock == "free")):
            fail("a_capability_gap_is_refused_before_any_write")
    if fresh_start and item.get("load") == "ok" and item.get("bind") != "bind_failed" \
            and item.get("nat") in ("readback", "activate") and before.sysctl_ok \
            and before.record_owner not in ("foreign",) + UNPROVABLE_RECORDS:
        if item.get("cleanup") == "ok":
            if after.phase != "stopped" or after.lock != "free" or after.owned \
                    or after.baseline is not None or after.record_owner == "ours":
                fail("a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard")
        else:
            if after.phase != "needs_recovery" or after.lock != "ours" \
                    or after.record_owner != "ours" or after.baseline is None \
                    or not after.owned:
                fail("an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard")

    # --- DNS failure domain --------------------------------------------------
    if fresh_start and item.get("load") == "ok" and item.get("bind") == "dns_failed" \
            and before.sysctl_ok \
            and before.record_owner not in ("foreign",) + UNPROVABLE_RECORDS:
        if after.phase == "running":
            if not after.dns_error or after.dns != "failed":
                fail("a_dns_bind_failure_keeps_the_slice_running")
            if not after.stored_reason.startswith("lan_running_dns_bind_failed"):
                fail("a_dns_bind_failure_keeps_the_slice_running")
        elif after.dns_error:
            fail("a_dns_bind_failure_keeps_the_slice_running")
    if stop_like and after.phase == "stopped" and after.dns_error:
        fail("a_dns_bind_failure_is_cleared_by_stop")

    # --- the record protocol -------------------------------------------------
    if fresh_start and before.record_owner == "foreign" and before.sysctl_ok \
            and item.get("load") == "ok" and item.get("bind") != "bind_failed":
        if not refused or after.record_owner != "foreign" \
                or after.forwarding != before.forwarding \
                or after.baseline != before.baseline or after.owned \
                or after.phase == "running":
            fail("a_live_foreign_owner_refuses_the_start_with_zero_writes")
        if item.get("cleanup") == "ok":
            if after.phase != "stopped" or after.lock != "free" or after.owned:
                fail("a_confirmed_cleanup_returns_to_stopped_and_releases_the_guard")
        elif after.phase != "needs_recovery" or after.lock != "ours":
            fail("an_unconfirmed_cleanup_is_recovery_and_keeps_the_guard")
    if before.record_owner in UNPROVABLE_RECORDS             and kind not in ("external_record", "restart"):
        if after.record_owner != before.record_owner \
                or after.baseline != before.baseline \
                or after.owned or after.applied:
            fail("an_unprovable_record_is_never_adopted_restored_or_written")
        if fresh_start and before.sysctl_ok and item.get("load") == "ok" \
                and item.get("bind") != "bind_failed":
            if after.phase != "running":
                fail("an_unprovable_record_does_not_block_the_start")
    if after.phase == "stopped" and after.record_owner == "foreign" \
            and not after.owned and after.state_word != "需恢复":
        fail("a_stopped_slice_over_a_live_foreign_owner_is_recovery")
    if after.phase == "stopped" and (after.owned or (after.record_owner == "ours"
                                                     and after.baseline is not None)) \
            and after.state_word != "需恢复":
        fail("a_stopped_slice_owing_a_baseline_is_recovery")
    if after.phase == "stopped" and not after.sysctl_ok and after.state_word != "需恢复":
        fail("an_unreadable_sysctl_is_never_reported_stopped")
    if after.phase == "stopped" and after.record_owner in UNPROVABLE_RECORDS \
            and after.sysctl_ok and not after.owned and after.state_word != "已停用":
        fail("an_unprovable_record_does_not_make_a_stopped_slice_recovery")
    if after.phase == "running" and after.record_owner == "ours" and after.applied \
            and after.sysctl_ok and after.forwarding == "0" \
            and after.state_word != "需恢复":
        fail("forwarding_drift_on_a_running_slice_is_recovery")

    # --- phase and resource rules -------------------------------------------
    if fresh_start and not refused and before.sysctl_ok \
            and item.get("load") == "ok" and item.get("nat") == "ok" \
            and item.get("bind") in ("ok", "dns_failed") \
            and before.record_owner in ("absent", "ours"):
        if after.phase != "running":
            fail("a_successful_start_reaches_running")
    if fresh_start and refused and after.state_word == "运行中":
        fail("a_failed_start_never_reports_running")
    if after.phase == "running" and not (after.lock == "ours" and after.bound
                                         and after.book):
        fail("running_requires_bound_sockets_the_book_a_guard_and_ownership")
    if (kind in ("start", "start_begin")) and item.get("load") != "disabled" \
            and before.phase == "running":
        if not zero_effect or after.lock != before.lock \
                or after.record_owner != before.record_owner:
            fail("start_twice_is_refused_without_effects")
    if (kind in ("start", "start_begin")) and item.get("load") != "disabled" \
            and before.lock != "ours" and before.phase != "running":
        held = before.lock == "other" or item.get("acquire") in ("held", "unopenable")
        if held and (not zero_effect or after.record_owner != before.record_owner
                     or after.owned != before.owned or after.bound != before.bound
                     or after.book != before.book):
            fail("a_second_owner_is_refused_without_effects")
    if kind in ("start", "start_begin") and item.get("load") != "disabled" \
            and before.phase in ("starting", "stopping"):
        if not zero_effect or after.phase != before.phase:
            fail("in_flight_calls_are_refused_without_effects")
    if kind in ("stop", "stop_begin") and before.phase == "stopping":
        if not zero_effect or after.phase != before.phase:
            fail("in_flight_calls_are_refused_without_effects")
    if kind == "start_finish" and before.phase != "starting":
        if not zero_effect or after.phase != before.phase:
            fail("in_flight_calls_are_refused_without_effects")
    if kind == "stop_finish" and before.phase != "stopping":
        if not zero_effect:
            fail("in_flight_calls_are_refused_without_effects")
    if after.phase in ("starting", "stopping") and after.state_word != "需恢复":
        fail("in_flight_is_never_reported_running")
    if kind == "start_begin" and item.get("load") != "disabled" and not refused:
        if after.phase == "starting":
            if (after.binds, after.unbinds, after.applies, after.removes,
                    after.record_owner, after.baseline, after.forwarding,
                    after.bound, after.book, after.owned) \
                    != (before.binds, before.unbinds, before.applies, before.removes,
                        before.record_owner, before.baseline, before.forwarding,
                        before.bound, before.book, before.owned):
                fail("start_entry_owns_nothing_yet")
    if kind == "stop_begin" and after.phase == "stopping":
        if (after.binds, after.unbinds, after.applies, after.removes,
                after.record_owner, after.baseline, after.forwarding, after.bound,
                after.book) != (before.binds, before.unbinds, before.applies,
                                before.removes, before.record_owner,
                                before.baseline, before.forwarding, before.bound,
                                before.book):
            fail("stop_entry_releases_nothing_yet")
    if kind in ("stop", "stop_begin") and before.phase == "stopped" \
            and not before.owned \
            and not (before.record_owner == "ours" and before.baseline is not None):
        if after.unbinds != before.unbinds or after.removes != before.removes \
                or after.binds != before.binds or after.applies != before.applies \
                or after.record_owner != before.record_owner \
                or after.baseline != before.baseline \
                or after.forwarding != before.forwarding:
            fail("duplicate_stop_has_no_effects")
    if fresh_stop:
        held_elsewhere = before.lock == "other"
        expected_lock = "other" if held_elsewhere else "free"
        if item.get("unbind") == "ok" and item.get("remove") == "ok":
            if after.phase != "stopped" or after.lock != expected_lock \
                    or after.bound or after.book:
                fail("a_confirmed_stop_releases_everything_and_the_guard")
            if before.record_owner == "ours" \
                    and (after.record_owner != "absent" or after.baseline is not None
                         or after.forwarding != (before.baseline
                                                 if before.baseline is not None
                                                 else before.forwarding)):
                fail("a_stop_restores_the_recorded_baseline_with_its_release")
        elif after.phase != "needs_recovery" or after.lock != (
                "other" if held_elsewhere else "ours"):
            fail("a_stop_with_failed_cleanup_is_recovery_with_the_guard_kept")
        if after.bound or after.book:
            fail("stop_releases_sockets_book_and_nat")
    if stop_like and before.record_owner != "ours":
        if after.record_owner != before.record_owner \
                or after.baseline != before.baseline \
                or after.forwarding != before.forwarding:
            fail("a_stop_never_writes_a_record_it_does_not_own")
    if before.baseline is not None and after.baseline is None \
            and kind not in ("restart", "external_record"):
        if after.record_owner != "absent" or after.forwarding != before.baseline:
            fail("a_baseline_is_released_only_with_its_restore")
    if (kind in ("start", "start_begin", "start_finish")) and before.baseline is not None \
            and before.record_owner == "ours" and after.phase == "running":
        if after.baseline != before.baseline:
            fail("a_baseline_is_never_overwritten_by_a_start")
    if (kind in ("start", "start_begin", "start_finish")) \
            and before.phase == "needs_recovery" and before.lock == "ours" \
            and not refused and item.get("load") != "disabled":
        if after.lock_acquires != before.lock_acquires:
            fail("a_recovery_retry_reuses_the_parked_guard")
    if kind == "restart":
        expected = (before.baseline if before.record_owner == "ours"
                    else None) if item["record"] == "ours" else None
        if expected is None and item["record"] == "ours":
            expected = "0"
        if after.baseline != expected or after.phase != "stopped" \
                or after.owned != (item["owned"] and item["record"] == "ours") \
                or after.applied or after.bound or after.book \
                or after.lock != "free" or after.record_owner != item["record"] \
                or after.forwarding != item["forwarding"] \
                or after.sysctl_ok != item["sysctl_ok"]:
            fail("a_restart_preserves_the_durable_record_and_clears_the_process_state")
    if kind == "external_forwarding":
        if after.record_owner != before.record_owner \
                or after.baseline != before.baseline or after.owned != before.owned \
                or after.forwarding != item["value"]:
            fail("external_forwarding_is_never_claimed_as_ours")
    if kind == "status":
        if after.reads != before.reads + 1:
            fail("status_is_read_only")
        if (after.phase, after.record_owner, after.baseline, after.forwarding,
                after.sysctl_ok, after.owned, after.applied, after.bound,
                after.book, after.binds, after.unbinds, after.applies,
                after.removes, after.lock, after.lock_acquires,
                after.lock_refusals, after.dns, after.dns_error) \
                != (before.phase, before.record_owner, before.baseline,
                    before.forwarding, before.sysctl_ok, before.owned,
                    before.applied, before.bound, before.book, before.binds,
                    before.unbinds, before.applies, before.removes, before.lock,
                    before.lock_acquires, before.lock_refusals, before.dns,
                    before.dns_error):
            fail("status_is_read_only")
        if before.phase in ("running", "needs_recovery") and after.state_word == "已停用":
            fail("status_never_claims_stopped_while_owning")
        if after.state_word == "运行中" and not (after.bound and after.book):
            fail("status_never_claims_running_without_an_owned_resource")
        if before.phase == "running" and before.owned and before.forwarding == "0" \
                and before.sysctl_ok and before.record_owner == "ours" \
                and after.state_word == "运行中":
            fail("running_without_enabled_forwarding_is_recovery")
    if after.phase == "stopped" and (after.bound or after.book):
        fail("stopped_holds_no_sockets_or_book")
    return failures




def lifecycle_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    start_call = kind in ("start", "start_begin")
    finish = kind == "start_finish"
    stop_call = kind in ("stop", "stop_begin", "stop_finish")
    if mutant == "nat-before-bind":
        return (start_call or finish) and item.get("bind") == "bind_failed"
    if mutant in ("bind-failure-keeps-lock", "bind-failure-owns-state",
                  "bind-failure-enters-recovery"):
        return (start_call or finish) and item.get("bind") == "bind_failed"
    if mutant == "corrupt-book-enters-recovery":
        return (start_call or finish) and item.get("load") == "corrupt"
    if mutant in ("confirmed-cleanup-reported-recovery",
                  "unconfirmed-cleanup-reported-stopped",
                  "failure-reported-running",
                  "baseline-restore-from-transient-observation"):
        return (start_call or finish) and item.get("nat") in ("readback", "activate")
    if mutant in ("foreign-record-adopted", "foreign-start-proceeds"):
        return start_call or finish
    if mutant in ("unprovable-record-blocks-start", "unprovable-record-adopted"):
        return start_call or finish
    if mutant == "unreadable-reported-clean":
        return kind == "status" or (start_call or finish)
    if mutant in ("unprovable-record-reported-recovery",
                  "status-writes-phase", "status-claims-running-on-disabled",
                  "stopped-owned-baseline-reported-stopped",
                  "stopped-foreign-reported-stopped"):
        return kind == "status"
    if mutant == "baseline-overwritten-by-adoption":
        return (start_call or finish) and item.get("nat") == "ok"
    if mutant in ("lock-second-owner-adopted", "lock-refusal-records-side-effects",
                  "lock-not-reused-by-retry"):
        return start_call or finish
    if mutant in ("in-flight-start-during", "in-flight-stop-during"):
        return kind in ("start", "start_begin", "start_finish", "stop", "stop_begin",
                        "stop_finish")
    if mutant == "in-flight-reported-running":
        return kind in ("start_begin", "stop_begin", "status")
    if mutant == "start-twice-second-apply":
        return start_call or finish
    if mutant in ("stop-duplicate-effects",):
        return stop_call
    if mutant in ("stop-claims-stopped-while-owning", "stop-skips-nat-release",
                  "stop-rewrites-unowned-forwarding",
                  "unprovable-record-deleted-by-stop",
                  "foreign-record-deleted-by-stop", "baseline-kept-after-release",
                  "lock-kept-after-confirmed-unwind", "lock-released-while-owning"):
        return stop_call or start_call or finish
    if mutant == "restart-claims-stopped-while-owning":
        return kind == "restart"
    if mutant == "external-forwarding-claimed":
        return kind == "external_forwarding"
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
        # The contract of the fixed defect: no reachable state both promises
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
# *service* can never exhibit: a relative `lan.lease-path` is refused before a
# `LanPlan` exists, so there is no lifecycle transition in which the collision
# could happen. What can happen is the configuration being accepted, and that is
# where the model sits.
#
# The fact being checked is a relation between three pure functions:
#
# * the **identity** the slice is assigned, `lock_path(lease_path)` for the
#   cross-process lock and `lease_digest(lease_path)` for the resource owner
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
    """One `lan.lease-path` spelling and what the configuration stage did with it.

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
    # the same shape one resource over: with no `lan.forwarding-state-path`, the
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
# `net.ipv4.ip_forward` is **one** sysctl for a network namespace while a slice is
# one lease file, so two slices are two writers of one resource and the
# cross-process lease lock cannot order them -- it is keyed by lease file. The
# ownership truth is therefore one record per namespace incarnation
# (`lan.forwarding-state-path`), and *this* half models the record's own protocol:
# who may claim it, what it stores, what a release owes, and what every non-owner
# is told.
#
# Seven observed forms, in two very different classes (P0-5):
#
# * `absent` and `ours` are this slice's to write;
# * `foreign` is a live owner **in this namespace**: the one form that refuses a
#   mutation (`forwarding_foreign`) with zero writes;
# * `foreign_namespace`, `legacy`, `superseded`, `unreadable` are **unprovable**
#   evidence: never adopted, restored, rewritten or deleted, never a refusal, and
#   reported as `pending` (with the form's own kind word).
#
# The record's identity is the network namespace **incarnation**, not a path: the
# namespace is compared before the form or owner, so a record written in another
# incarnation is `foreign_namespace` however it names itself. The durable state
# also carries whether the owning lineage had written the sysctl (`applied`),
# which is what makes a release owe a restore at all.
#
# The lifecycle half asks "what does the slice do with the answer"; this half owns
# the answer's finite domain. The two are joined by a *closure* rule the suite
# pins: every refusal word this half produces maps into the lifecycle's vocabulary,
# so a refusal cannot be invented here that the caller has no word for.

# The record's owner, as the store reports it to *this* slice. `absent` is the
# durable fact "no record exists"; the other five are decoded forms. A record
# written in another namespace incarnation is reported as `foreign_namespace`
# before any of these is considered, so it is a seventh *observed* form and not a
# stored one.
OWNERS = ("absent", "ours", "foreign", "legacy", "superseded", "unreadable")
# The seven observed forms, including the one the namespace dimension produces.
OBSERVED_FORMS = ("absent", "ours", "foreign", "legacy", "superseded", "unreadable",
                  "foreign_namespace")
# The **network namespace incarnation** the record names, as this slice compares it
# to its own.
#
# `/run` is not namespaced: a network namespace virtualises the stack, not the
# filesystem, so a record keyed by a *path* is shared by every namespace that can
# reach that path. Three ways for the record's identity to differ were measured:
#
# * `other` -- the record was written in another namespace (B7);
# * `boot` -- the same collision one reboot later (B7's own caveat);
# * `incarnation` -- the same collision one **namespace death** later (B8): nsfs
#   inode numbers are reused *inside* one boot, so a record left on `/run` by a dead
#   namespace names the inode the live one reports; only `SO_NETNS_COOKIE` tells
#   them apart. This is the value B7's pair could not express.
#
# `ours` is the record naming this namespace incarnation, in this boot.
NAMESPACES = ("ours", "other", "boot", "incarnation")
# What a call may do to the record.
OWNERSHIP_VERBS = ("reserve", "write", "release", "status")
# The verdict of one call: what it did, and what the caller is told.
READ_VERDICTS = ("none", "proceed", "refused", "absent", "debt", "pending",
                 "foreign", "left")
OWNERSHIP_MUTATIONS = ("none", "reserved", "written", "restored", "cleared")
# The refusal / kind word a non-owner form produces. This is the closure contract
# between the halves: `foreign` -> the abstract value the lifecycle carries, and
# the four unprovable forms -> the pending word the lifecycle reports.
#
# `superseded` maps to the **incarnation** word, not to a word of its own: what is
# wrong with an earlier build's default record is exactly that it names no
# incarnation this build can place, which is what `forwarding_state_no_namespace`
# says. Reusing the word is what gives the refusal its `409` + `delete_stale_record`
# row in `refusal::RECORD_REFUSALS` instead of the generic `500`; a sixth word
# would need a sixth row saying the same thing.
REFUSAL_WORDS = {"foreign": FOREIGN_FORWARDING,
                 "foreign_namespace": FOREIGN_NAMESPACE,
                 "unreadable": "forwarding_state_unreadable",
                 "legacy": "forwarding_legacy_baseline",
                 "superseded": NO_NAMESPACE}
# The abstract lifecycle outcome each record form maps to: a live foreign owner is
# the refusal word; every unprovable form is reported pending (the same
# `nat_forwarding_pending` observation word).
REFUSAL_OUTCOMES = {
    FOREIGN_FORWARDING: FOREIGN_FORWARDING,
    FOREIGN_NAMESPACE: PENDING_OUTCOME,
    "forwarding_state_unreadable": PENDING_OUTCOME,
    "forwarding_legacy_baseline": PENDING_OUTCOME,
    NO_NAMESPACE: PENDING_OUTCOME,
}
# The protocol refusal a write without a recorded pre-state produces. It never
# reaches the lifecycle: `start` reserves the baseline before it writes, so no
# record form can produce it on the service path.
NO_BASELINE = "forwarding_state"
# The durable pre-state value a record may carry.
OWNERSHIP_BASELINES = ("0", "1")


def _kind_of(form):
    """The kind word each non-owner form reports (`none` for absent/ours)."""
    if form in REFUSAL_WORDS:
        return REFUSAL_WORDS[form]
    return "none"


@dataclass(frozen=True)
class OwnershipState:
    """The record as one slice sees it, plus what its calls did.

    `record` is the durable form, one of the six stored `OWNERS`; `netns` is the
    incarnation it names; `baseline` is the recorded pre-state (`None` when this
    slice owns no record) and `applied` is whether the owning lineage has written
    the sysctl within this epoch, which is what makes a release owe a restore.
    `verdict`/`mutation`/`reason` are the last call's answer: `reason` is the kind
    word (or `none`), `verdict` is what the caller is told, and `mutation` is what
    actually happened to the record.
    """

    record: str = "ours"
    netns: str = "ours"
    baseline: str | None = "0"
    applied: bool = True
    forwarding: str = "1"
    verdict: str = "none"
    mutation: str = "none"
    reason: str = "none"
    reserves: int = 0
    writes: int = 0
    releases: int = 0
    refusals: int = 0


def ownership_initial(record="ours", baseline="0", applied=True, netns="ours"):
    """A slice that owns the record, holding the pre-state a release must restore."""
    return OwnershipState(record=record, netns=netns, baseline=baseline,
                          applied=applied, forwarding="1" if applied else "0")


def ownership_event_space():
    """Every verb crossed with the two facts a call can observe about the sysctl.

    `observe` is the value this call reads from `ip_forward` *before* writing it: it
    is the one input the reservation step consumes besides the record itself, and
    modelling it is what makes "first write wins" checkable rather than asserted.
    """
    events = [{"kind": verb, "observe": observe}
              for verb, observe in itertools.product(OWNERSHIP_VERBS,
                                                     OWNERSHIP_BASELINES)]
    # A second process of the same slice may have died holding the record; the
    # kernel drops its `flock`, so the record survives while the process does not.
    events += [{"kind": "crash"}]
    # A fresh process reading the store. It is the only way the non-owner forms
    # become reachable, and it is exactly how they happen in production: this slice
    # is looking at a record another process -- or another slice -- left behind.
    # It also learns *which namespace incarnation* the record names, discovered by
    # the same read: a record naming another incarnation is not "another slice's
    # record" and must not be reported as one.
    events += [{"kind": "reopen", "record": record, "netns": netns}
               for record in OWNERS for netns in NAMESPACES]
    return events


def _observe_form(state):
    """`Forwarding::observe`: the namespace is compared before the form.

    The path-found forms (`absent`, `legacy`, `unreadable`) carry no namespace to
    compare, so they report themselves. `superseded` is found by path in this
    namespace; in another incarnation the path differs and what is left is the
    namespace mismatch. A decoded record (`ours`, `foreign`) is this namespace's
    only when `netns == "ours"`.
    """
    if state.record == "absent":
        return "absent"
    if state.record in ("legacy", "unreadable"):
        return state.record
    if state.record == "superseded" and state.netns == "ours":
        return "superseded"
    if state.netns != "ours":
        return "foreign_namespace"
    return state.record


def _fresh(record, netns):
    """A fresh process observing the durable record: it survives; process state does not."""
    netns = "ours" if record == "absent" else netns
    if record in ("absent", "unreadable"):
        baseline, applied = None, False
    elif record in ("legacy", "superseded"):
        baseline, applied = "0", False
    else:
        baseline, applied = "0", True
    return OwnershipState(record=record, netns=netns, baseline=baseline,
                          applied=applied, forwarding="1" if applied else "0")


def _answer(verdict, mutation="none", reason="none"):
    """The answer fields of one record call, as a kwargs dict."""
    return {"verdict": verdict, "mutation": mutation, "reason": reason}


def ownership_oracle(state, item):
    """The record's protocol, stated as one rule per verb."""
    kind = item["kind"]
    if kind == "crash":
        # The record is on disk: ownership, baseline, `applied` and the observed
        # value survive the process. Nothing else does -- the counters are this
        # process's.
        return OwnershipState(record=state.record, netns=state.netns,
                              baseline=state.baseline, applied=state.applied,
                              forwarding=state.forwarding)
    if kind == "reopen":
        return _fresh(item["record"], item["netns"])
    form = _observe_form(state)
    if kind == "status":
        if form == "ours":
            return _evolve(state, **_answer("debt" if state.baseline is not None
                                         else "absent"))
        if form == "absent":
            return _evolve(state, **_answer("absent"))
        if form == "foreign":
            return _evolve(state, **_answer("foreign", reason=FOREIGN_FORWARDING))
        if form == "superseded":
            # An earlier build's record is a **debt**, not an absence: this build's
            # own derived name is empty, yet a value the previous build enabled
            # forwarding with is still on the sysctl, and only naming that file ends
            # it.
            return _evolve(state, **_answer("debt", reason=NO_NAMESPACE))
        return _evolve(state, **_answer("pending", reason=_kind_of(form)))
    if kind == "reserve":
        if form == "ours":
            # First write wins: a retry that observes the `1` a previous attempt wrote
            # must not record it.
            return _evolve(state, reserves=state.reserves + 1,
                           **_answer("proceed"))
        if form == "absent":
            return _evolve(state, record="ours", baseline=item["observe"],
                           applied=False, forwarding=item["observe"],
                           reserves=state.reserves + 1,
                           **_answer("proceed", mutation="reserved"))
        if form == "foreign":
            return _evolve(state, refusals=state.refusals + 1,
                           **_answer("refused", reason=FOREIGN_FORWARDING))
        return _evolve(state, **_answer("pending", reason=_kind_of(form)))
    if kind == "write":
        if form == "ours":
            return _evolve(state, applied=True, forwarding="1",
                           writes=state.writes + 1,
                           **_answer("proceed", mutation="written"))
        if form == "foreign":
            return _evolve(state, refusals=state.refusals + 1,
                           **_answer("refused", reason=FOREIGN_FORWARDING))
        if form == "absent":
            # No recorded pre-state: writing the sysctl would be a claim about a
            # value nobody observed.
            return _evolve(state, refusals=state.refusals + 1,
                           **_answer("refused", reason=NO_BASELINE))
        return _evolve(state, **_answer("pending", reason=_kind_of(form)))
    # release: restore the recorded value and end the record. An `applied` record
    # owes the restore; a reserved-but-unwritten one owes nothing, so its record is
    # simply dropped.
    if form == "ours":
        restored = state.applied and state.baseline is not None
        return _evolve(state, record="absent", baseline=None, applied=False,
                       forwarding=(state.baseline if restored else state.forwarding),
                       releases=state.releases + 1,
                       **_answer("absent", mutation=("restored" if state.applied
                                                  else "cleared")))
    if form == "foreign":
        return _evolve(state, releases=state.releases + 1,
                       **_answer("left", reason=FOREIGN_FORWARDING))
    if form == "absent":
        return _evolve(state, releases=state.releases + 1, **_answer("absent"))
    return _evolve(state, releases=state.releases + 1,
                   **_answer("left", reason=_kind_of(form)))


def ownership_step(state, item, mutants=()):
    """Imperative executor, differentially checked against the oracle."""
    kind = item["kind"]
    if kind == "crash":
        return OwnershipState(record=state.record, netns=state.netns,
                              baseline=state.baseline, applied=state.applied,
                              forwarding=state.forwarding)
    if kind == "reopen":
        return _fresh(item["record"], item["netns"])
    if "owner-identity-ignored" in mutants:
        # The defect: the record is read but its owner is not compared, so a slice
        # that does not own the namespace's pre-state adopts it anyway.
        state = _evolve(state, record="ours", netns="ours")
    form = _observe_form(state)
    unprovable = form in UNPROVABLE_RECORDS
    observe = item.get("observe", state.forwarding)

    def adopt(record_absent=False):
        """The adoption defect: claim the record and its observed value as ours."""
        return _evolve(state, record="ours", netns="ours",
                       baseline=(state.baseline if state.baseline is not None
                                 else observe),
                       forwarding=observe, applied=True,
                       writes=state.writes + 1,
                       **_answer("absent" if record_absent else "proceed",
                                 mutation="restored" if record_absent else "written"))

    # A live foreign owner in this namespace refuses before any write at all:
    # nothing is adopted, and no baseline is recorded for another slice's namespace.
    if form == "foreign" and not ("foreign-record-adopted" in mutants
                                  and kind in ("reserve", "write")):
        if kind == "status":
            return _evolve(state, **_answer("foreign", reason=FOREIGN_FORWARDING))
        if kind == "release":
            return _evolve(state, releases=state.releases + 1,
                           **_answer("left", reason=FOREIGN_FORWARDING))
        return _evolve(state, refusals=state.refusals + 1,
                       **_answer("refused", reason=FOREIGN_FORWARDING))
    # The unprovable forms never mutate and never block a caller; only a status
    # read that refuses, or a mutation that adopts, is a defect.
    adopt_unprovable = unprovable and (
        ("unprovable-record-adopted" in mutants
         and kind in ("reserve", "write", "release"))
        or ("unprovable-record-deleted" in mutants and kind == "release")
        or ("foreign-namespace-adopted" in mutants and form == "foreign_namespace")
        or ("reused-inode-adopted" in mutants and form == "foreign_namespace"
            and state.netns == "incarnation")
        or ("superseded-record-treated-as-absent" in mutants and form == "superseded"))
    if adopt_unprovable:
        return adopt(record_absent=(kind == "release"))
    if unprovable:
        if kind == "status":
            if "unprovable-record-refused-by-status" in mutants:
                return _evolve(state, refusals=state.refusals + 1,
                               **_answer("refused", reason=_kind_of(form)))
            return _evolve(state,
                           **_answer("debt" if form == "superseded" else "pending",
                                     reason=_kind_of(form)))
        if kind == "release":
            return _evolve(state, releases=state.releases + 1,
                           **_answer("left", reason=_kind_of(form)))
        return _evolve(state, **_answer("pending", reason=_kind_of(form)))
    if kind == "status":
        return _evolve(state, **_answer("debt" if state.baseline is not None
                                        else "absent"))
    if kind == "reserve":
        if state.baseline is not None and "baseline-overwritten-by-retry" in mutants:
            # Overwrites an already-recorded pre-state with the value this attempt
            # observes, so a retry records the `1` its predecessor wrote.
            return _evolve(state, baseline=observe, forwarding=observe,
                           record="ours", netns="ours",
                           reserves=state.reserves + 1,
                           **_answer("proceed", mutation="reserved"))
        recorded = state.baseline if state.baseline is not None else observe
        return _evolve(state, record="ours", netns="ours", baseline=recorded,
                       forwarding=(state.forwarding if state.baseline is not None
                                   else observe),
                       reserves=state.reserves + 1,
                       **_answer("proceed",
                                 mutation="none" if state.baseline is not None
                                 else "reserved"))
    if kind == "write":
        if state.baseline is None:
            return _evolve(state, refusals=state.refusals + 1,
                           **_answer("refused", reason=NO_BASELINE))
        return _evolve(state, applied=True, forwarding="1",
                       writes=state.writes + 1,
                       **_answer("proceed", mutation="written"))
    # release
    if "release-keeps-record" in mutants and state.baseline is not None:
        # Restores the value but keeps the record: every later start believes it
        # still owes a restore.
        return _evolve(state, applied=False, forwarding=state.baseline,
                       releases=state.releases + 1,
                       **_answer("absent", mutation="restored"))
    if state.baseline is None:
        return _evolve(state, record="absent", applied=False,
                       releases=state.releases + 1, **_answer("absent"))
    return _evolve(state, record="absent", baseline=None, applied=False,
                   forwarding=(state.baseline if state.applied else state.forwarding),
                   releases=state.releases + 1,
                   **_answer("absent",
                             mutation="restored" if state.applied else "cleared"))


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
    # P0-5: the four unprovable forms are evidence, not ownership.
    "an_unprovable_record_is_never_adopted_restored_or_written",
    "an_unprovable_record_is_reported_pending_not_refused",
    "an_unprovable_record_does_not_block_a_start",
    "release_leaves_an_unprovable_record_as_found",
    # A live foreign owner refuses before any write, and a release or read leaves
    # it as found rather than claiming the namespace.
    "a_live_foreign_owner_refuses_before_any_write",
    "a_foreign_record_is_never_deleted_or_adopted",
)


def ownership_invariants(before, item, after):
    """Per-transition rules over the *executed* successor (mutant-sensitive)."""
    failures = []

    def fail(name):
        failures.append(name)

    kind = item["kind"]
    if kind in ("crash", "reopen"):
        if kind == "crash" and (after.record, after.baseline, after.applied,
                                 after.forwarding) \
                != (before.record, before.baseline, before.applied,
                    before.forwarding):
            fail("the_record_survives_a_crash")
        return failures
    form = _observe_form(before)
    unprovable = form in UNPROVABLE_RECORDS
    mutated = (after.record, after.baseline, after.applied, after.forwarding) \
        != (before.record, before.baseline, before.applied, before.forwarding)
    if kind == "status" and (mutated or after.mutation != "none"):
        fail("status_never_mutates")
    if form == "foreign_namespace":
        # The namespace is compared before the form or owner: a record from another
        # incarnation is not this namespace's however it names itself.
        if mutated:
            fail("a_cross_namespace_record_is_never_mutated")
            fail("a_non_owner_never_mutates_the_record")
            if before.netns == "incarnation":
                fail("a_reused_inode_is_not_this_namespace")
        if after.reason != FOREIGN_NAMESPACE:
            fail("the_namespace_is_checked_before_the_owner")
    if form == "foreign":
        if mutated:
            fail("a_foreign_record_is_never_deleted_or_adopted")
            fail("a_live_foreign_owner_refuses_before_any_write")
            fail("a_non_owner_never_mutates_the_record")
        if after.reason != FOREIGN_FORWARDING:
            fail("a_refusal_names_which_form_it_found")
        if kind in ("reserve", "write") and after.verdict != "refused":
            fail("a_live_foreign_owner_refuses_before_any_write")
        return failures
    if unprovable:
        if mutated:
            fail("an_unprovable_record_is_never_adopted_restored_or_written")
            fail("a_non_owner_never_mutates_the_record")
            if form == "superseded":
                fail("a_superseded_record_is_never_adopted")
        if after.reason != _kind_of(form):
            fail("an_unprovable_record_is_reported_pending_not_refused")
        if after.verdict == "refused":
            fail("an_unprovable_record_is_reported_pending_not_refused")
        if kind in ("reserve", "write") and after.verdict == "refused":
            fail("an_unprovable_record_does_not_block_a_start")
        if kind == "status":
            expected = "debt" if form == "superseded" else "pending"
            if after.verdict != expected:
                fail("an_unprovable_record_is_reported_pending_not_refused")
            if form == "superseded" and after.verdict != "debt":
                fail("a_superseded_record_is_a_debt_not_an_absence")
        if kind == "release":
            if mutated:
                fail("release_leaves_an_unprovable_record_as_found")
            if after.verdict != "left":
                fail("release_leaves_an_unprovable_record_as_found")
        return failures
    # No record at all: a reservation may create one, a write with no baseline is
    # refused, and a release is a pure observation.
    if before.record == "absent":
        if kind == "write" and after.verdict != "refused":
            fail("the_record_is_reserved_before_it_is_written")
        if kind == "reserve" and after.baseline is None:
            fail("the_record_is_reserved_before_it_is_written")
        return failures
    # The record is this slice's own.
    if kind == "write" and after.mutation == "written":
        if not after.applied:
            fail("the_record_is_reserved_before_it_is_written")
        if before.baseline is None:
            fail("the_record_is_reserved_before_it_is_written")
    if kind == "reserve" and before.baseline is not None \
            and after.baseline != before.baseline:
        # First write wins: the recorded pre-state is the value observed before the
        # *first* write of this epoch, not the value a retry happens to read.
        fail("the_first_observation_wins")
    if kind == "release":
        if after.record != "absent" or after.baseline is not None:
            fail("release_ends_the_record")
        if before.applied:
            expected = before.baseline if before.baseline is not None \
                else before.forwarding
            if after.mutation != "restored" or after.forwarding != expected:
                fail("release_restores_the_recorded_value")
    return failures


def ownership_event_exercises_mutant(mutant, item):
    kind = item["kind"]
    if mutant == "owner-identity-ignored":
        return True
    if mutant in ("foreign-namespace-adopted", "reused-inode-adopted",
                  "superseded-record-treated-as-absent"):
        # Only a verb can exhibit the adoption; `reopen` is the read that *discovers*
        # the namespace and `crash` makes no call at all.
        return kind in OWNERSHIP_VERBS
    if mutant == "foreign-record-adopted":
        return kind in ("reserve", "write")
    if mutant == "unprovable-record-adopted":
        return kind in ("reserve", "write", "release")
    if mutant == "unprovable-record-deleted":
        return kind == "release"
    if mutant == "unprovable-record-refused-by-status":
        return kind == "status"
    if mutant == "baseline-overwritten-by-retry":
        return kind == "reserve"
    if mutant == "release-keeps-record":
        return kind == "release"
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
        "scope": ("P0-4/P0-5 LAN lease book, service lifecycle (bind-before-NAT, "
                  "separate DNS failure domain, seven forwarding-record forms), "
                  "namespace forwarding ownership record and DHCPv4 frame/request "
                  "contract (RFC 2131 §4.2/§4.3.2, Table 3/4/5, RFC 2132 §9.14, "
                  "RFC 6842 §3); not a Rust, kernel, NAT, crash-consistency or fsync "
                  "proof, and not the lease per-record isolation or the rp_filter "
                  "source-validation half (see README)"),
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
