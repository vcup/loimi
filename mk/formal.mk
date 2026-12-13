# Exhaustive verification orchestration model
.PHONY: verify-formal verify-formal-lan
.PHONY: formal-rust-fast formal-rust-full formal-python-parallel
formal-rust-fast:
	cargo run --release --locked --manifest-path tools/formal-rs/Cargo.toml --bin loimi-formal
formal-rust-full:
	@cargo run --release --locked --manifest-path tools/formal-rs/Cargo.toml --bin native
formal-python-parallel:
	cargo run --release --locked --manifest-path tools/formal-rs/Cargo.toml --bin full
# The v0.2.0 network-operation model and the v0.3.0 LAN model are independent
# state machines with independent oracles; both must pass before the signature
# oracle runs. Each suite is listed by file so no test file is silently skipped.
#
# The LAN model is six halves. Four are v0.3.0 state machines: the lease book;
# the service lifecycle (the `Starting`/`Stopping` window, the cross-process
# `LeaseLock`, the `ip_forward` ownership claim, the durable
# `<lease_path>.forwarding` baseline, the `restart` event that makes an inherited
# `nat=owned` slice reachable, and the identity of table ownership, where one
# host-global `ip loimi` is claimed by the `loimi-lan:<lan_cidr>:<lease-digest>`
# comment so a second slice -- another CIDR, or the *same* CIDR from another lease
# file -- is refused with zero mutation instead of adopted and deleted); and the
# DHCP frame layer incl. the peer record behind `address_quarantined`; and the DHCP
# *request* machine the RFC standards review demanded: RFC 2131 §4.2's
# identity rule (option 61 is the key, `chaddr` the fallback), §4.3.2/Table 4's three
# client states with three different server duties, the silence §4.3.2 makes a MUST
# (INIT-REBOOT with no record), the silence this implementation registers as a design
# choice (RENEWING with no record), RFC 6842 §3's conditional echo of option 61, and
# RFC 2131 Table 3/5's reply fields (`ciaddr` in an ACK, option 50 ignored by a
# RELEASE). Its Table 4 classification is a pure function checked exhaustively over
# its declared fact domain (3 option 54 x 4 option 50 x 3 `ciaddr` = 36 rows) with its
# own independent executor. Every declared half, every declared vocabulary and every
# contract mutant is checked, so a model that silently stops covering one of them
# fails here instead of passing quietly.
#
# The baseline invariants are the B3/M7 half of the contract: `lifecycle_initial`
# can express a stopped slice that still owns its table, a restart keeps the record
# and drops every per-process claim, the record is written by the first forwarding
# write only, and a release restores the record rather than the value it happens to
# observe now. M9 extends the same rule to the record *on its own*: the table can be
# gone while the `ip_forward` this lineage enabled is still on, and only
# `<lease_path>.forwarding` says which value belongs back -- so a stopped slice that
# still owes a record is 需恢复 (`stopped_baseline_debt_is_recovery`), its `stop`
# must run the sysctl half of the release instead of answering "already clean", and
# `status` must name the pending record rather than report 已停用 over it.
#
# The cross-slice invariants are the CIDR half: a table whose owner identity is not
# this slice's CIDR is one refusal with two provenances (`foreign` has no identity
# of ours, `foreign:other` carries another slice's), `start` neither adopts nor
# deletes it, `stop` never deletes it even when a shape-only delete would "succeed"
# (`cross_slice_stop_never_deletes_foreign_table`), and a stopped slice that
# observes one is 需恢复 rather than 已停用 (`stopped_foreign_table_is_recovery`).
# Where a pending record and a foreign table coincide the reason names the *table*
# (`service.rs::status` quotes the observation that is itself 需恢复 first, and
# `last=` still carries the stored reason) while the record keeps the slice out of
# 已停用 on its own: the precedence decides the reason, never the word.
#
# The fifth half is **not** a state machine: `config_gate` models the one stage B6
# lives in, `LanConfig::validate`. A relative `lan.lease_path` can never reach the
# lifecycle -- the configuration stage refuses it before a `LanPlan` exists -- so
# the defect is only representable as "the gate admitted the spelling". The half
# therefore relates three pure functions: the identity (`lock_path` and the owner
# digest, both keyed by the spelling alone, deliberately uncanonicalised), the file
# `open(2)` reaches (spelling *and* working directory), and the verdict. A relative
# spelling gives one identity to one file per directory a gateway is started from,
# so two gateways would share a lock name and an owner identity over two lease
# files. `lease_path_is_absolute_when_a_plan_exists`,
# `a_relative_spelling_never_becomes_an_identity` and
# `a_refused_configuration_publishes_no_plan` pin the rule, with
# `lease-path-relative-accepted` and `lease-path-plan-outlives-refusal` as mutants.
#
# The sixth half is the namespace forwarding record's own protocol. B7 gave that half
# and the fifth one a second dimension each: the **network namespace**. `/run` is not
# namespaced, so a record keyed by a path is shared by every namespace that can reach
# it -- and the measured consequences ran both ways. A record written by the initial
# namespace was adopted by a second one whose operator had `ip_forward = 1` (two
# gateways from one config template share a lease digest, so the pre-fix owner
# comparison matched), and its `stop` then wrote the first namespace's `0` into a
# namespace whose pre-state was `1`. In the other direction, two slices in two
# different namespaces refused each other with `forwarding_foreign` although each
# fully owned its own namespace. So `forwarding_owner` carries `(netns_id, boot_id)`
# beside the owner -- `a_cross_namespace_record_is_never_mutated` and
# `the_namespace_is_checked_before_the_owner` pin the refusal, `foreign-namespace-
# adopted` is the mutant -- and `config_gate` carries the plan's namespace, from which
# the default record path is derived: `the_record_path_is_the_declared_function_of_
# the_namespace` and `two_namespaces_never_share_one_default_record` pin the relation,
# with `record-path-from-another-namespace` as the mutant. The boot id is not
# decoration: nsfs inode numbers are per-boot counters (`net:[4026531833]` is the
# initial namespace on every boot of this kernel series), so an inode alone names the
# same record again after a reboot whenever the record is on a durable filesystem.
#
# B8 (netns inode reuse) added a **third** declared namespace to both halves: `c`, a
# second incarnation of `a`'s inode. Measured on this host with successive
# `unshare -Urn`: inode `4026532924` twice inside one boot, cookies `14494`/`14517`.
# `/run` outlives the namespace, so a `(netns_id, boot_id)` record left by the dead
# incarnation names the *live* one's pair exactly -- `forwarding_owner` therefore
# gained the `incarnation` form, `a_reused_inode_is_not_this_namespace` and the mutant
# `reused-inode-adopted` (which models B7's build: it refuses `other` and `boot` and
# adopts `incarnation`), and `config_gate` gained
# `two_incarnations_of_one_inode_never_share_a_default_record` +
# `the_incarnation_cookie_is_in_the_default_record_name` with the mutant
# `record-path-ignores-incarnation` (the pre-B8 name, `forwarding-<inode>.toml`). The
# cookie (`SO_NETNS_COOKIE`) is the third part of the identity in `netns.rs` and it
# appears in the default record *name*; the kernel fact is printed by the same
# `netns_identity_probe` example, whose `netns_cookie` line changes between two fresh
# namespaces while the inode may repeat.
#
# Both halves are *models*: they decide the protocol, not the kernel. The kernel fact
# they rest on -- one `/run` for every namespace, one `ip_forward` per namespace -- is
# observed directly by `cargo run -p loimi-core --example netns_identity_probe` (the
# same command prints a different netns id and a different default record path inside
# `unshare -rn`), which is why the Rust contract tests can inject the identity instead
# of unsharing: the seam is the namespace *value*, and the value has a live witness.
#
# The lifecycle half deliberately does **not** grow a second refusal value for the
# cross-namespace case: the abstract outcome is the one `forwarding_foreign` already
# names (this slice owns no forwarding here, so `start` refuses with zero mutation and
# a stopped slice meeting one is 需恢复), and the finer word lives where the record's
# own domain does. `REFUSAL_OUTCOMES` declares that map and the suite pins it, so the
# closure between the two halves is stated rather than assumed.
# Both models are asked to write their whole-matrix answer to a run-scoped
# artifact, and both suites *read that artifact* instead of re-walking the matrix:
# - LAN: 11,127,346 pairs (the suite used to re-walk them ~55s),
# - network: 21.45M pairs (the suite used to re-walk the whole model via subprocess,
#   216.1s -- `tools/network_operation_formal.py` gained `--output` for this).
# The reuse is bound, not trusted: each artifact carries `producer.source_sha256`
# and each suite refuses a file whose digest is not the running source's, so a stale
# or foreign artifact still fails closed (and the suite then computes the matrix
# itself, which keeps a bare `python3 -m unittest ...` honest).
#
# The path is prefixed with `VERIFY_RUN_ID` on purpose: a fixed path is a cross-run
# collision waiting to happen (two concurrent runs, or a `make -j` neighbour), and
# the same fixed-path hazard is what `.NOTPARALLEL` in the root Makefile guards on
# the target level. `.PHONY` + `VERIFY_RUN_ID` means a fresh run never reads a
# previous run's artifact even if someone deletes the file mid-flight.
FORMAL_LAN_ARTIFACT := $(VERIFY_EVIDENCE_DIR)/$(VERIFY_RUN_ID)-lan-formal.json
FORMAL_NETWORK_ARTIFACT := $(VERIFY_EVIDENCE_DIR)/$(VERIFY_RUN_ID)-network-formal.json

verify-formal:
	$(PYTHON) tools/network_operation_formal.py --output "$(FORMAL_NETWORK_ARTIFACT)"
	$(PYTHON) -m unittest discover -s tests -p 'network_operation_formal_check.py' -v
	$(PYTHON) tools/lan_operation_formal.py --output "$(FORMAL_LAN_ARTIFACT)"
	$(PYTHON) -m unittest discover -s tests -p 'lan_operation_formal_check.py' -v
	# verify.py validates the final JSON result; emit the signature oracle last.
	$(PYTHON) tools/formal_check.py --config "$(VERIFY_CONFIG)"

# Evidence target, **not** part of `verify-formal` and not inside the `formal`
# budget: it proves the thing the cheap gate can only assume. The gate's mutant
# check is existential and stops at each mutant's first witness; this walks the
# whole declared registry in *both* modes (first witness vs seam end) and requires
# the same verdict and the same first counterexample per mutant, then repeats the
# full-seam walk for the network model's 26 mutants.
#
# Cost is why it is separate: ~360s for the LAN registry alone against ~9s for the
# gate's batched pass, plus the network model's full-seam audit (~200s). The gate
# budget (1800s `formal` in config/verification.json) has room for the gate, not for
# this; adding it would push the chain past the limit and the honest alternative --
# a sampled equivalence claim -- is exactly what the test review objected to
# ("early stop proves equivalence on 14% of the registry"). Artifacts carry
# `source_sha256` and per-mutant verdict digests so a reader can refuse a stale one.
.PHONY: formal-audit
formal-audit:
	@mkdir -p "$(VERIFY_EVIDENCE_DIR)"
	$(PYTHON) tools/lan_operation_formal.py --audit-equivalence --output "$(VERIFY_EVIDENCE_DIR)/$(VERIFY_RUN_ID)-lan-formal-audit.json"
	$(PYTHON) tools/network_operation_formal.py --audit-mutants --output "$(VERIFY_EVIDENCE_DIR)/$(VERIFY_RUN_ID)-network-formal-audit.json"

# Focused target: the LAN model alone. It runs the same two commands
# verify-formal runs for that model, so it cannot drift from the gate. The model
# itself is ~77s (11,127,346 state/event pairs, 88 contract mutants; the lifecycle
# half is 23,170 states / 8,086,330 pairs, which is where the CIDR and lease
# dimensions of the owner identity land -- its third foreign observation multiplies
# every `start`/`stop` payload -- and the request half is 5,283 / 1,019,619, which is
# where the Table 4 product lands) and the suite is ~305s on this host, so this target
# takes ~385s against the previous ~1103s for the same two commands. Three clean
# `make verify-formal` runs on this host measured 1285.5s, 1150.3s, 1142.0s (exit 0),
# all inside the 1800s `formal` budget in config/verification.json.
# Neither that budget nor `VERIFY_TIMEOUT` moves for this: the saving is the work
# done, not the limit it is measured against.
#
# Two costs were removed without narrowing any check, and both are asserted in
# `tests/lan_operation_formal_check.py`:
#
# * `_evolve` replaces `dataclasses.replace` on the hot path. Every transition
#   builds a new state, so `replace`'s per-call re-validation of all 20 lifecycle
#   fields dominated the profile (~4-5us per call at millions of pairs). `_evolve` builds
#   the same immutable image and still raises `TypeError` for an unknown field; a
#   test compares value, hash, repr, frozen-ness and the error against
#   `dataclasses.replace` for every field of every state class.
# * `mutant_reports` checks all 85 mutants in one pass per half instead of one pass
#   per mutant. The oracle does not depend on the mutant, so the batch computes each
#   expected value once and asks the mutated executors on exactly the same
#   (state, event) pairs. The old shape re-ran the shared oracle once per mutant
#   (>600s measured); the batch visits the identical 71,691,419 mutant/pair
#   evaluations and a test pins that total so "cheaper" cannot drift into "less".
#
# The LAN suite's mutant groups share one batched answer instead of re-running one
# mutant per group; each group still asserts its own contract section, and
# `test_every_contract_mutant_is_detected_with_a_replayable_counterexample` replays
# a retained counterexample per mutant so the shared answer is a witness, not a
# claim.
verify-formal-lan:
	$(PYTHON) tools/lan_operation_formal.py --output "$(FORMAL_LAN_ARTIFACT)"
	$(PYTHON) -m unittest discover -s tests -p 'lan_operation_formal_check.py' -v
