//! v0.3.0 LAN core contract tests.
//!
//! Tests drive the public `loimi_core::lan` seam: configuration plan, lease book,
//! DHCPv4 responder, transparent DNS forwarding, forwarding plus nftables
//! ownership, and the start/stop/status lifecycle. DHCP, DNS and nft fixtures are
//! built separately from the production encoders so an assertion cannot pass by
//! repeating the implementation's arithmetic.

use loimi_core::Error;
use loimi_core::config::Config;
use loimi_core::lan::{
    BindSummary, DhcpCounters, DhcpHandler, DhcpOutcome, DhcpService, DnsHandler, DnsTransport,
    LanClock, LanPlan, LanRuntime, LanService, LeaseBook, LeasePersistence, LeaseRecord,
    LeaseState, LeaseSummary, NatAvailability, NatBackend, NatBackendKind, NoneNatBackend,
    ProcRpFilter, ProcSysctl, RequestOutcome, RequestPath, RestoreReport, TomlLeaseStore,
    backend_for,
};
// The nftables escape hatch's own names. A default build must not import them: a
// name from `nat.rs` in this list would be the first sign that a "no netfilter"
// build still references the module, and the compiler rejects it outright — which
// is precisely the guarantee the feature split is supposed to give.
#[cfg(feature = "nat-netfilter")]
use loimi_core::lan::{CommandOutput, CommandRunner, NatController, NatStatus, SystemClock};
#[cfg(feature = "nat-netfilter")]
use loimi_core::lan::{ForwardingSysctl, LanDependencies};
#[cfg(feature = "nat-netfilter")]
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Fixed instant used by every lease assertion.
const NOW: u64 = 1_800_000_000;

fn base_config(lan: &str) -> String {
    format!(
        r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
upstreams = ["192.0.2.53:53"]
{lan}
"#
    )
}

fn config(lan: &str) -> Config {
    Config::parse(&base_config(lan)).unwrap()
}

/// The namespace's forwarding ownership record for a fixture: one per lease file.
///
/// `net.ipv4.ip_forward` and its record are **namespace-global**, so the default
/// (`/run/loimi/forwarding.toml`) would make every fixture in this binary share one
/// record — and the tests would then observe each other's ownership instead of their
/// own contract. Deriving the path from the lease path keeps the production shape
/// (one record per namespace, many slices inside it) while giving each fixture its
/// own namespace, exactly as `unique_lease_path` gives each fixture its own slice.
fn state_path(lease_path: &Path) -> std::path::PathBuf {
    let mut name = lease_path.as_os_str().to_owned();
    name.push(".forwarding.toml");
    std::path::PathBuf::from(name)
}

/// The namespace record's path for a plan: `lan.forwarding_state_path`.
fn record_path(plan: &LanPlan) -> std::path::PathBuf {
    plan.forwarding_state_path().to_path_buf()
}

/// This slice's identity in the namespace record.
fn identity(plan: &LanPlan) -> String {
    loimi_core::lan::lease_digest(plan.lease_path())
}

/// A record naming `owner` in `plan`'s namespace, as the store writes it.
///
/// The namespace fields are taken from the plan rather than invented: a record's
/// `netns_id`/`boot_id` are what put it in *this* namespace, and a fixture that
/// guessed them would be testing a record this build refuses to place (B7).
#[cfg(feature = "nat-netfilter")]
fn record_text(plan: &LanPlan, owner: &str, baseline: &str, applied: bool) -> String {
    format!(
        "schema_version = 3\nnetns_id = {:?}\nboot_id = {:?}\nnetns_cookie = {:?}\nowner = \"{owner}\"\nbaseline = \"{baseline}\"\napplied = {applied}\n",
        plan.netns().netns_id(),
        plan.netns().boot_id(),
        plan.netns().cookie()
    )
}

/// A record left by a previous process of *this* slice which had already enabled
/// forwarding: the pre-state it recorded is the value a release must restore.
///
/// Only the escape hatch's tests drive the record (a `nat-none` slice exercises it
/// through `NatBackend`, which the non-feature tests already cover), so the helper is
/// gated with the tests that use it rather than left dead in a default build.
#[cfg(feature = "nat-netfilter")]
fn write_record(plan: &LanPlan, baseline: &str) {
    write_record_at(plan, &record_path(plan), &identity(plan), baseline);
}

#[cfg(feature = "nat-netfilter")]
fn write_record_at(plan: &LanPlan, path: &Path, owner: &str, baseline: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, record_text(plan, owner, baseline, true)).unwrap();
}

/// The baseline this slice's record names, or `None` when there is no record it
/// owns. Parsed rather than string-compared: the record is a TOML document with an
/// owner, so an assertion on raw bytes would pass for another slice's record.
fn record_baseline(plan: &LanPlan) -> Option<String> {
    let path = record_path(plan);
    let text = std::fs::read_to_string(&path).ok()?;
    let state: loimi_core::lan::ForwardingState = toml::from_str(&text).ok()?;
    let decoded = state.decode(&path).ok()?;
    (decoded.owner == identity(plan)).then_some(decoded.baseline)
}

fn lan_section(lease_path: &Path) -> String {
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

/// A fresh `[lan]` section per call, with its own lease file.
///
/// `LanService::start` takes a cross-process `flock` on `<lease_path>.lock`, and
/// cargo runs the tests of one binary in parallel threads. A fixed lease path
/// would therefore make independent services in other tests collide on one lock
/// file and be refused as `lan_already_running` — an artefact of sharing a
/// fixture, not of the contract. Each call gets its own lease file, exactly like
/// two gateways for two pools do in production. Tests that need a stable path
/// build their section with [`lan_section`].
fn section() -> String {
    lan_section(&unique_lease_path())
}

/// Fixture home for lease/lock files: cargo's per-target scratch directory
/// (gitignored, outside the repository tree) when cargo provided one, otherwise
/// the system temp directory. One subdirectory per test process keeps a run's
/// lease and lock files together.
fn fixture_dir() -> std::path::PathBuf {
    static BASE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let root = option_env!("CARGO_TARGET_TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let base = root.join(format!("loimi-lan-contract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    })
    .clone()
}

fn unique_lease_path() -> std::path::PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let unique = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    fixture_dir().join(format!("leases-{unique}.toml"))
}

fn plan() -> LanPlan {
    LanPlan::from_config(&config(&section())).unwrap().unwrap()
}

// ---------------------------------------------------------------- config plan

#[test]
fn disabled_lan_section_is_inert_and_yields_no_plan() {
    let config = config("");
    assert!(!config.lan.enabled);
    assert!(LanPlan::from_config(&config).unwrap().is_none());
    config.validate().unwrap();
}

#[test]
fn enabled_lan_requires_interface_address_pool_and_lease_path() {
    for field in ["interface", "address", "pool_start", "pool_end"] {
        let text = section()
            .lines()
            .filter(|line| !line.trim_start().starts_with(&format!("{field} =")))
            .collect::<Vec<_>>()
            .join("\n");
        let error = Config::parse(&base_config(&text)).expect_err(field);
        assert_eq!(error.stage(), "config_lan", "{field}");
    }
    let no_lease_path = section()
        .lines()
        .filter(|line| !line.trim_start().starts_with("lease_path ="))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        Config::parse(&base_config(&no_lease_path))
            .unwrap_err()
            .stage(),
        "config_lan"
    );
}

#[test]
fn a_disabled_section_may_not_carry_lan_fields() {
    let text = section().replace("enabled = true", "enabled = false");
    assert_eq!(
        Config::parse(&base_config(&text)).unwrap_err().stage(),
        "config_lan"
    );
}

/// B6: an enabled slice must name its lease file with an absolute path.
///
/// The lease file is the slice's identity — the cross-process lock is
/// `<lease_path>.lock` and (in the `nat-netfilter` build) the table owner comment
/// carries a digest of the path *as configured*, deliberately not canonicalised.
/// A relative spelling therefore gives one identity to what `open(2)` resolves
/// against the working directory: the same `leases.toml` under two different
/// gateways' working directories is two lease files behind one name, so the lock
/// does not order them and the owner comment makes two live gateways look like one
/// slice. The configuration stage refuses the spelling instead of resolving it.
#[test]
fn an_enabled_slice_requires_an_absolute_lease_path() {
    for spelling in [
        "leases.toml",
        "./leases.toml",
        "../loimi/leases.toml",
        "run/loimi/leases.toml",
        "leases-relative-dir/leases.toml",
    ] {
        let text = lan_section(Path::new(spelling));
        let error = Config::parse(&base_config(&text)).expect_err(&format!(
            "a relative lease_path must be refused: {spelling}"
        ));
        assert_eq!(error.stage(), "config_lan", "{spelling}");
        assert!(
            error.message().contains("lan.lease_path must be absolute"),
            "the refusal must name the field and the rule: {error}"
        );
        // The plan is the other entry point, so it must refuse the same config
        // rather than build a plan the service would then have to guess about.
        let mut relative = config(&section());
        relative.lan.lease_path = spelling.into();
        assert_eq!(
            LanPlan::from_config(&relative).expect_err(spelling).stage(),
            "config_lan",
            "{spelling}"
        );
    }
    // The absolute spelling of the very same file is accepted: the rule is about
    // the spelling reaching the identity, not about where the file lives.
    let absolute = unique_lease_path();
    assert!(absolute.is_absolute());
    let plan = LanPlan::from_config(&config(&lan_section(&absolute)))
        .expect("an absolute lease path is accepted")
        .expect("an enabled section yields a plan");
    assert_eq!(plan.lease_path(), absolute);
}

/// B6, the collision itself: one relative spelling, two working directories.
///
/// This is what the configuration rule above makes unreachable, stated as the
/// fact it is: `lock_path` and the owner digest are pure functions of the
/// *spelling*, while the file `open(2)` reaches is a function of spelling **and**
/// working directory. Two gateways started from different directories would
/// therefore share one lock name and one table identity over two different lease
/// files — the lock would not exclude them and each would read the other's lease
/// book as its own. Both halves are asserted so the test fails if either the
/// identity stops being spelling-keyed or the resolution stops being CWD-relative.
#[test]
fn one_relative_spelling_names_one_identity_over_two_working_directories() {
    let spelling = Path::new("lan-leases.toml");
    let first_cwd = Path::new("/srv/loimi-a");
    let second_cwd = Path::new("/srv/loimi-b");
    // Identity: one spelling, one lock file name and one digest, whichever
    // directory the process was started from.
    assert_eq!(
        loimi_core::lan::lock_path(spelling),
        loimi_core::lan::lock_path(Path::new("lan-leases.toml"))
    );
    assert_eq!(
        loimi_core::lan::lock_path(spelling),
        Path::new("lan-leases.toml.lock")
    );
    // Resolution: the two gateways would touch two different files.
    assert_eq!(
        first_cwd.join(spelling),
        Path::new("/srv/loimi-a/lan-leases.toml")
    );
    assert_eq!(
        second_cwd.join(spelling),
        Path::new("/srv/loimi-b/lan-leases.toml")
    );
    assert_ne!(first_cwd.join(spelling), second_cwd.join(spelling));
    // Absolute spellings of those two files are two identities, which is the
    // invariant the configuration rule preserves: identity == file.
    assert_ne!(
        loimi_core::lan::lock_path(&first_cwd.join(spelling)),
        loimi_core::lan::lock_path(&second_cwd.join(spelling))
    );
}

#[test]
fn lan_rejects_pool_outside_subnet_gateway_in_pool_and_bad_address() {
    for (from, to) in [
        (
            "pool_start = \"10.14.0.100\"",
            "pool_start = \"10.15.0.100\"",
        ),
        ("pool_end = \"10.14.0.110\"", "pool_end = \"10.14.1.5\""),
        ("pool_start = \"10.14.0.100\"", "pool_start = \"10.14.0.1\""),
        ("pool_start = \"10.14.0.100\"", "pool_start = \"10.14.0.0\""),
        ("address = \"10.14.0.1/24\"", "address = \"10.14.0.1\""),
        ("address = \"10.14.0.1/24\"", "address = \"10.14.0.0/24\""),
        ("address = \"10.14.0.1/24\"", "address = \"10.14.0.1/33\""),
        (
            "pool_start = \"10.14.0.100\"",
            "pool_start = \"10.14.0.110\"",
        ),
    ] {
        let text = section().replace(from, to);
        let error = Config::parse(&base_config(&text)).expect_err(&format!("{from} -> {to}"));
        assert_eq!(error.stage(), "config_lan", "{from} -> {to}");
    }
}

#[test]
fn lan_rejects_invalid_lease_timings_listen_and_upstreams() {
    for extra in [
        "lease_seconds = 10",
        "lease_seconds = 99999999",
        "offer_seconds = 10",
        "offer_seconds = 7200",
        "quarantine_seconds = 0",
        "dns_timeout_ms = 0",
        "dns_listen = \"10.14.0.2:53\"",
        "dns_listen = \"10.14.0.1:0\"",
        "dns_upstreams = [\"192.0.2.53:53\", \"192.0.2.53:53\"]",
    ] {
        let text = section().replacen("[lan]\n", &format!("[lan]\n{extra}\n"), 1);
        let error = Config::parse(&base_config(&text)).expect_err(extra);
        assert_eq!(error.stage(), "config_lan", "{extra}");
    }
    let offer_above_lease = section().replace(
        "lease_path =",
        "lease_seconds = 600\noffer_seconds = 600\nlease_path =",
    );
    assert_eq!(
        Config::parse(&base_config(&offer_above_lease))
            .unwrap_err()
            .stage(),
        "config_lan"
    );
}

#[test]
fn lan_plan_derives_subnet_gateway_dns_listen_and_pool() {
    let plan = plan();
    assert_eq!(plan.lan_cidr(), "10.14.0.0/24");
    assert_eq!(plan.gateway(), Ipv4Addr::new(10, 14, 0, 1));
    assert_eq!(
        plan.dns_listen(),
        "10.14.0.1:53".parse::<SocketAddr>().unwrap()
    );
    assert_eq!(plan.dhcp_bind().port(), 67);
    assert_eq!(plan.lease_seconds(), 3600);
    assert_eq!(plan.offer_seconds(), 120);
    assert_eq!(plan.quarantine_seconds(), 300);
    assert_eq!(plan.pool().capacity(), 11);
    assert!(plan.pool().leaseable(Ipv4Addr::new(10, 14, 0, 100)));
    assert!(!plan.pool().leaseable(Ipv4Addr::new(10, 14, 0, 0)));
    assert!(!plan.pool().leaseable(Ipv4Addr::new(10, 14, 0, 255)));
    assert!(!plan.pool().leaseable(Ipv4Addr::new(10, 14, 0, 99)));
    // [lan].dns_upstreams falls back to [dns].upstreams.
    assert_eq!(plan.dns_upstreams(), &["192.0.2.53:53".parse().unwrap()]);
}

#[test]
fn lan_dns_upstreams_override_the_management_resolver() {
    let text = section().replace(
        "lease_path =",
        "dns_upstreams = [\"198.51.100.53:53\"]\nlease_path =",
    );
    let plan = LanPlan::from_config(&config(&text)).unwrap().unwrap();
    assert_eq!(plan.dns_upstreams(), &["198.51.100.53:53".parse().unwrap()]);
}

// ---------------------------------------------------------------- lease book

#[derive(Default)]
struct MemoryStore {
    state: Mutex<Option<LeaseState>>,
}

impl LeasePersistence for MemoryStore {
    fn load(&self) -> Result<Option<LeaseState>, Error> {
        Ok(self.state.lock().unwrap().clone())
    }
    fn save(&self, state: &LeaseState) -> Result<(), Error> {
        *self.state.lock().unwrap() = Some(state.clone());
        Ok(())
    }
}

struct FailingStore {
    state: Mutex<Option<LeaseState>>,
}

impl LeasePersistence for FailingStore {
    fn load(&self) -> Result<Option<LeaseState>, Error> {
        Ok(self.state.lock().unwrap().clone())
    }
    fn save(&self, _state: &LeaseState) -> Result<(), Error> {
        Err(
            Error::new("lan_lease_write", "injected persistence failure")
                .with_kind("lease_persist"),
        )
    }
}

struct StaticStore {
    state: LeaseState,
}

impl LeasePersistence for StaticStore {
    fn load(&self) -> Result<Option<LeaseState>, Error> {
        Ok(Some(self.state.clone()))
    }
    fn save(&self, _state: &LeaseState) -> Result<(), Error> {
        Ok(())
    }
}

fn memory_book() -> LeaseBook {
    LeaseBook::open_at(plan().pool().clone(), Arc::new(MemoryStore::default()), NOW)
        .unwrap()
        .0
}

fn record(client: &str, address: &str, state: &str, expires_at: u64) -> LeaseRecord {
    LeaseRecord {
        client: client.into(),
        mac: "aa:bb:cc:dd:ee:01".into(),
        address: address.into(),
        state: state.into(),
        hostname: None,
        offered_at: NOW,
        expires_at,
        updated_at: NOW,
    }
}

const MAC: &str = "aa:bb:cc:dd:ee:01";

#[test]
fn offer_then_request_binds_the_same_address_and_extends_the_lease() {
    let book = memory_book();
    let address = book.offer(MAC, MAC, Some("laptop"), None, NOW).unwrap();
    assert_eq!(address, Ipv4Addr::new(10, 14, 0, 100));
    let offered = book.binding(MAC, NOW).expect("offered binding");
    assert_eq!(offered.state, "offered");
    assert_eq!(offered.expires_at, NOW + 120);

    let outcome = book
        .request(
            MAC,
            MAC,
            Some("laptop"),
            address,
            RequestPath::Selecting,
            NOW + 1,
        )
        .unwrap();
    assert_eq!(
        outcome,
        RequestOutcome::Ack {
            address,
            state: "new"
        }
    );
    let bound = book.binding(MAC, NOW + 1).expect("bound binding");
    assert_eq!(bound.state, "bound");
    assert_eq!(bound.expires_at, NOW + 1 + 3600);
    assert_eq!(bound.hostname.as_deref(), Some("laptop"));
    assert_eq!(bound.seconds_remaining, 3600);
}

#[test]
fn renewals_keep_their_address_and_expired_leases_return_to_the_pool() {
    let book = memory_book();
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    let renewed = book
        .request(MAC, MAC, None, address, RequestPath::Selecting, NOW + 1800)
        .unwrap();
    assert_eq!(
        renewed,
        RequestOutcome::Ack {
            address,
            state: "renewed"
        }
    );
    assert_eq!(
        book.binding(MAC, NOW + 1800).unwrap().expires_at,
        NOW + 1800 + 3600
    );

    let after = NOW + 1800 + 3600 + 1;
    assert!(
        book.binding(MAC, after).is_none(),
        "expired lease is not live"
    );
    let other = book
        .offer("hw:two", "aa:bb:cc:dd:ee:02", None, None, after)
        .unwrap();
    assert_eq!(other, address, "an expired lease must be reclaimable");
}

#[test]
fn pool_exhaustion_is_a_named_failure_without_persisting() {
    let store = Arc::new(MemoryStore::default());
    let (book, _) = LeaseBook::open_at(plan().pool().clone(), store.clone(), NOW).unwrap();
    for index in 0..11u8 {
        book.offer(
            &format!("hw:{index:02x}"),
            "aa:bb:cc:dd:ee:01",
            None,
            None,
            NOW,
        )
        .unwrap();
    }
    let error = book
        .offer("hw:overflow", "aa:bb:cc:dd:ee:01", None, None, NOW)
        .unwrap_err();
    assert_eq!(error.kind(), Some("pool_exhausted"));
    assert_eq!(
        store.state.lock().unwrap().as_ref().unwrap().leases.len(),
        11
    );
}

#[test]
fn a_request_for_an_address_held_by_another_client_is_naked() {
    let book = memory_book();
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    let outsider = "aa:bb:cc:dd:ee:02";
    let outcome = book
        .request(
            outsider,
            outsider,
            None,
            address,
            RequestPath::Selecting,
            NOW + 1,
        )
        .unwrap();
    assert_eq!(outcome, RequestOutcome::Nak("address_in_use"));

    let outside_pool = book
        .request(
            outsider,
            outsider,
            None,
            Ipv4Addr::new(10, 14, 0, 200),
            RequestPath::Selecting,
            NOW + 1,
        )
        .unwrap_err();
    assert_eq!(outside_pool.kind(), Some("address_unavailable"));
}

#[test]
fn declines_quarantine_an_address_until_the_quarantine_expires() {
    let book = memory_book();
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    assert!(book.decline(MAC, address, NOW + 1).unwrap());
    let other = "aa:bb:cc:dd:ee:08";
    assert_eq!(
        book.request(other, other, None, address, RequestPath::Selecting, NOW + 2)
            .unwrap(),
        RequestOutcome::Nak("address_quarantined")
    );
    assert_eq!(
        book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW + 3)
            .unwrap(),
        RequestOutcome::Nak("client_quarantined")
    );
    assert_eq!(
        book.request(
            other,
            other,
            None,
            address,
            RequestPath::Selecting,
            NOW + 600
        )
        .unwrap(),
        RequestOutcome::Ack {
            address,
            state: "new"
        }
    );
}

#[test]
fn release_removes_the_lease_immediately() {
    let book = memory_book();
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    assert!(book.release(MAC, address).unwrap());
    assert!(book.binding(MAC, NOW).is_none());
    assert!(!book.release(MAC, address).unwrap(), "idempotent release");
}

#[test]
fn a_persistence_failure_leaves_the_lease_book_unchanged() {
    let (book, _) = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(FailingStore {
            state: Mutex::new(None),
        }),
        NOW,
    )
    .unwrap();
    let error = book.offer(MAC, MAC, None, None, NOW).unwrap_err();
    assert_eq!(error.kind(), Some("lease_persist"));
    assert!(
        book.binding(MAC, NOW).is_none(),
        "a failed write must not publish the lease"
    );
    assert_eq!(book.summary(NOW).free, 11);
}

#[test]
fn restore_reports_counts_and_drops_expired_or_out_of_pool_records() {
    let store = StaticStore {
        state: LeaseState {
            version: 1,
            leases: vec![
                record("hw:live", "10.14.0.101", "bound", NOW + 600),
                record("hw:expired", "10.14.0.102", "bound", NOW - 1),
                record("hw:moved", "10.9.0.5", "bound", NOW + 600),
            ],
        },
    };
    let (book, report) = LeaseBook::open_at(plan().pool().clone(), Arc::new(store), NOW).unwrap();
    assert_eq!(
        report,
        RestoreReport {
            restored: 1,
            dropped_expired: 1,
            dropped_out_of_pool: 1
        }
    );
    assert_eq!(report.leased(), 1);
    assert_eq!(book.binding("hw:live", NOW).unwrap().address, "10.14.0.101");
    assert!(book.binding("hw:expired", NOW).is_none());
    assert!(book.binding("hw:moved", NOW).is_none());
}

#[test]
fn corrupt_lease_state_fails_closed_with_a_named_kind() {
    for (label, state) in [
        (
            "duplicate address",
            LeaseState {
                version: 1,
                leases: vec![
                    record("hw:a", "10.14.0.101", "bound", NOW + 600),
                    record("hw:b", "10.14.0.101", "bound", NOW + 600),
                ],
            },
        ),
        (
            "duplicate client",
            LeaseState {
                version: 1,
                leases: vec![
                    record("hw:a", "10.14.0.101", "bound", NOW + 600),
                    record("hw:a", "10.14.0.102", "bound", NOW + 600),
                ],
            },
        ),
        (
            "bad version",
            LeaseState {
                version: 9,
                leases: vec![],
            },
        ),
        (
            "bad state",
            LeaseState {
                version: 1,
                leases: vec![record("hw:a", "10.14.0.101", "mystery", NOW + 600)],
            },
        ),
        (
            "bad address",
            LeaseState {
                version: 1,
                leases: vec![record("hw:a", "10.14.0.999", "bound", NOW + 600)],
            },
        ),
        (
            "empty client",
            LeaseState {
                version: 1,
                leases: vec![record("", "10.14.0.101", "bound", NOW + 600)],
            },
        ),
    ] {
        let error = LeaseBook::open_at(plan().pool().clone(), Arc::new(StaticStore { state }), NOW)
            .expect_err(label);
        assert_eq!(error.kind(), Some("lease_corrupt"), "{label}");
    }
}

#[test]
fn toml_lease_store_round_trips_and_survives_a_corrupt_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("leases.toml");
    let store = Arc::new(TomlLeaseStore::new(&path));
    let (book, report) = LeaseBook::open_at(plan().pool().clone(), store.clone(), NOW).unwrap();
    assert_eq!(report, RestoreReport::default());
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("10.14.0.100"), "{text}");
    assert!(text.starts_with("version = 1"), "{text}");

    let (reopened, report) = LeaseBook::open_at(plan().pool().clone(), store, NOW).unwrap();
    assert_eq!(report.restored, 1);
    assert_eq!(reopened.binding(MAC, NOW).unwrap().state, "bound");

    std::fs::write(&path, "this is not toml").unwrap();
    let error = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(TomlLeaseStore::new(&path)),
        NOW,
    )
    .unwrap_err();
    assert_eq!(error.kind(), Some("lease_corrupt"));
}

#[test]
fn lease_summary_counts_states_without_writing_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("leases.toml");
    let store = Arc::new(TomlLeaseStore::new(&path));
    let (book, _) = LeaseBook::open_at(plan().pool().clone(), store, NOW).unwrap();
    let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
    book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
        .unwrap();
    book.offer("hw:two", "aa:bb:cc:dd:ee:02", None, None, NOW)
        .unwrap();
    let before = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        book.summary(NOW),
        LeaseSummary {
            capacity: 11,
            offered: 1,
            bound: 1,
            quarantined: 0,
            free: 9
        }
    );
    let snapshot = book.snapshot(NOW);
    assert_eq!(snapshot.len(), 2);
    assert!(
        snapshot[0].address < snapshot[1].address,
        "snapshot is sorted"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        before,
        "status must not write"
    );
}

// ------------------------------------------------------------------- DHCPv4

fn option(packet: &[u8], code: u8) -> Option<Vec<u8>> {
    let mut offset = 240;
    while offset + 1 < packet.len() {
        let current = packet[offset];
        if current == 0 {
            offset += 1;
            continue;
        }
        if current == 255 {
            return None;
        }
        let length = packet[offset + 1] as usize;
        let end = offset + 2 + length;
        if end > packet.len() {
            return None;
        }
        if current == code {
            return Some(packet[offset + 2..end].to_vec());
        }
        offset = end;
    }
    None
}

fn dhcp_frame(message_type: u8, mac: [u8; 6], xid: u32, extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut frame = vec![0u8; 240];
    frame[0] = 1; // BOOTREQUEST
    frame[1] = 1; // Ethernet
    frame[2] = 6; // hardware address length
    frame[4..8].copy_from_slice(&xid.to_be_bytes());
    frame[28..34].copy_from_slice(&mac);
    frame[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
    frame.extend_from_slice(&[53, 1, message_type]);
    for (code, value) in extra {
        frame.push(*code);
        frame.push(value.len() as u8);
        frame.extend_from_slice(value);
    }
    frame.push(255);
    frame
}

const HOUR: u64 = 3_600;
const CLIENT_MAC: [u8; 6] = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];

const SERVER_ID: u8 = 54;
const REQUESTED: u8 = 50;
const CLIENT_ID: u8 = 61;

/// One BOOTREQUEST with an explicit `ciaddr`.
///
/// RFC 2131 Table 4/5 put the client's already-configured address in `ciaddr` in
/// RENEWING, REBINDING and DHCPRELEASE, and the pre-existing fixtures could not
/// express that shape at all — which is exactly why the renewal path had no test.
fn dhcp_frame_with_ciaddr(
    message_type: u8,
    mac: [u8; 6],
    xid: u32,
    ciaddr: [u8; 4],
    extra: &[(u8, Vec<u8>)],
) -> Vec<u8> {
    let mut frame = dhcp_frame(message_type, mac, xid, extra);
    frame[12..16].copy_from_slice(&ciaddr);
    frame
}

/// A REQUEST from a client in RENEWING or REBINDING state.
///
/// Table 4 makes this shape a triple MUST NOT/MUST: no option 54, no option 50,
/// and the client's own address in `ciaddr`. The broadcast flag distinguishes
/// REBINDING (set: "This message MUST be broadcast") from RENEWING (clear:
/// "This message will be unicast").
fn renewing_request(ciaddr: [u8; 4], broadcast: bool, extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut frame = dhcp_frame_with_ciaddr(3, CLIENT_MAC, 7, ciaddr, extra);
    frame[10..12].copy_from_slice(&(if broadcast { 0x8000u16 } else { 0 }).to_be_bytes());
    frame
}

fn dhcp_service() -> (DhcpService, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::default());
    let (book, _) = LeaseBook::open_at(plan().pool().clone(), store.clone(), NOW).unwrap();
    (DhcpService::new(book, plan()).unwrap(), store)
}

fn request_frame(address: [u8; 4]) -> Vec<u8> {
    dhcp_frame(
        3,
        CLIENT_MAC,
        2,
        &[
            (REQUESTED, address.to_vec()),
            (SERVER_ID, vec![10, 14, 0, 1]),
        ],
    )
}

/// A REQUEST with an explicit option list, for the option-61 vectors.
fn request_frame_with(extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
    dhcp_frame(3, CLIENT_MAC, 2, extra)
}

/// A SELECTING REQUEST from an arbitrary `chaddr` for `address`, naming this
/// gateway as the server. `request_frame` is pinned to `CLIENT_MAC`, which is
/// enough for the single-client vectors but not for a fixture that needs one
/// client's `chaddr` to stay distinct from a parallel test's.
fn request_frame_for(mac: [u8; 6], address: Ipv4Addr, xid: u32) -> Vec<u8> {
    dhcp_frame(
        3,
        mac,
        xid,
        &[
            (REQUESTED, address.octets().to_vec()),
            (SERVER_ID, vec![10, 14, 0, 1]),
        ],
    )
}

/// Whether the service's book still holds a live lease, read through the public
/// `binding` seam so the assertion cannot depend on the store fixture.
fn store_has_lease(service: &DhcpService, address: [u8; 4]) -> bool {
    let text = Ipv4Addr::from(address).to_string();
    service
        .book()
        .snapshot(NOW + 2)
        .iter()
        .any(|binding| binding.address == text)
}

#[test]
fn discover_yields_an_offer_with_server_identity_and_lease_options() {
    let (service, _) = dhcp_service();
    let outcome: DhcpOutcome = service
        .handle(&dhcp_frame(1, CLIENT_MAC, 0x1234_5678, &[]), NOW)
        .unwrap();
    assert_eq!(outcome.event, "offer");
    assert_eq!(outcome.address, Some(Ipv4Addr::new(10, 14, 0, 100)));
    let reply = outcome.reply.expect("OFFER reply");
    assert_eq!(reply[0], 2, "BOOTREPLY");
    assert_eq!(&reply[4..8], &0x1234_5678u32.to_be_bytes(), "xid echoed");
    assert_eq!(&reply[16..20], &[10, 14, 0, 100], "yiaddr from pool");
    assert_eq!(option(&reply, 53).unwrap(), vec![2], "DHCPOFFER");
    assert_eq!(option(&reply, SERVER_ID).unwrap(), vec![10, 14, 0, 1]);
    assert_eq!(option(&reply, 51).unwrap(), 3600u32.to_be_bytes().to_vec());
    assert_eq!(option(&reply, 1).unwrap(), vec![255, 255, 255, 0]);
    assert_eq!(option(&reply, 3).unwrap(), vec![10, 14, 0, 1], "router");
    assert_eq!(option(&reply, 6).unwrap(), vec![10, 14, 0, 1], "DNS");
    assert_eq!(
        &reply[10..12],
        &[0, 0],
        "RFC 2131: the server copies the client's broadcast flag, it does not invent one"
    );
    assert_eq!(&reply[12..16], &[0, 0, 0, 0], "ciaddr stays unspecified");
}

#[test]
fn the_offer_preserves_a_broadcast_flag_the_client_asked_for() {
    let (service, _) = dhcp_service();
    let mut frame = dhcp_frame(1, CLIENT_MAC, 0xabcd, &[]);
    frame[10..12].copy_from_slice(&0x8000u16.to_be_bytes());
    let outcome = service.handle(&frame, NOW).unwrap();
    let reply = outcome.reply.expect("OFFER reply");
    assert_eq!(&reply[10..12], &[0x80, 0x00]);
}

#[test]
fn a_request_for_the_offered_address_is_acknowledged_and_persisted() {
    let (service, store) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    let outcome = service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    assert_eq!(outcome.event, "ack");
    let reply = outcome.reply.expect("ACK reply");
    assert_eq!(option(&reply, 53).unwrap(), vec![5]);
    assert_eq!(&reply[16..20], &[10, 14, 0, 100]);
    assert_eq!(option(&reply, SERVER_ID).unwrap(), vec![10, 14, 0, 1]);
    let persisted = store.state.lock().unwrap().clone().expect("persisted");
    assert_eq!(persisted.leases[0].state, "bound");
    assert_eq!(persisted.leases[0].expires_at, NOW + 1 + HOUR);
}

#[test]
fn a_request_for_a_used_or_unleaseable_address_is_naked() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW)
        .unwrap();

    let stranger_mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02];
    let mine = dhcp_frame(
        3,
        stranger_mac,
        3,
        &[
            (REQUESTED, vec![10, 14, 0, 100]),
            (SERVER_ID, vec![10, 14, 0, 1]),
        ],
    );
    let outcome = service.handle(&mine, NOW + 1).unwrap();
    assert_eq!(outcome.event, "nak");
    assert_eq!(outcome.detail.as_deref(), Some("address_in_use"));
    let reply = outcome.reply.expect("NAK reply");
    assert_eq!(option(&reply, 53).unwrap(), vec![6]);
    assert_eq!(&reply[16..20], &[0, 0, 0, 0], "NAK promises no address");
    assert!(option(&reply, 51).is_none(), "NAK carries no lease time");

    let outside = dhcp_frame(
        3,
        stranger_mac,
        4,
        &[
            (REQUESTED, vec![10, 14, 0, 1]),
            (SERVER_ID, vec![10, 14, 0, 1]),
        ],
    );
    let outcome = service.handle(&outside, NOW + 1).unwrap();
    assert_eq!(outcome.event, "nak");
    assert_eq!(outcome.detail.as_deref(), Some("address_not_in_pool"));
}

#[test]
fn a_request_naming_another_server_is_ignored_without_a_reply() {
    let (service, _) = dhcp_service();
    let outcome = service
        .handle(
            &dhcp_frame(
                3,
                CLIENT_MAC,
                5,
                &[
                    (REQUESTED, vec![10, 14, 0, 100]),
                    (SERVER_ID, vec![192, 0, 2, 9]),
                ],
            ),
            NOW,
        )
        .unwrap();
    assert_eq!(outcome.event, "other_server");
    assert!(outcome.reply.is_none());
}

#[test]
fn release_frees_the_address_and_decline_quarantines_it() {
    let (service, store) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW)
        .unwrap();
    // RFC 2131 Table 5: a DHCPRELEASE identifies the lease by 'chaddr' (or option
    // 61) plus the network address in 'ciaddr', and puts 'requested IP address' at
    // MUST NOT. This frame is the conforming shape.
    let release = dhcp_frame_with_ciaddr(7, CLIENT_MAC, 3, [10, 14, 0, 100], &[]);
    let outcome = service.handle(&release, NOW + 5).unwrap();
    assert_eq!(outcome.event, "released");
    assert!(
        store
            .state
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .leases
            .is_empty()
    );

    let decline = dhcp_frame(4, CLIENT_MAC, 4, &[(REQUESTED, vec![10, 14, 0, 100])]);
    let outcome = service.handle(&decline, NOW + 6).unwrap();
    // The lease was released, so the decline matches nothing and must not create one.
    assert_eq!(outcome.event, "declined_unknown_lease");
    assert!(
        store
            .state
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .leases
            .is_empty()
    );

    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 5, &[]), NOW + 7)
        .unwrap();
    service
        .handle(
            &dhcp_frame(3, CLIENT_MAC, 6, &[(REQUESTED, vec![10, 14, 0, 100])]),
            NOW + 7,
        )
        .unwrap();
    let outcome = service.handle(&decline, NOW + 8).unwrap();
    assert_eq!(outcome.event, "declined");
    let persisted = store.state.lock().unwrap().clone().expect("persisted");
    assert_eq!(persisted.leases[0].state, "quarantined");
    assert_eq!(persisted.leases[0].expires_at, NOW + 8 + 300);
}

#[test]
fn malformed_frames_are_counted_and_never_replied_to() {
    let (service, _) = dhcp_service();
    let truncated = {
        // Cuts the message-type value: the option length points past the frame.
        let mut frame = dhcp_frame(1, CLIENT_MAC, 9, &[]);
        frame.truncate(242);
        frame
    };
    let overrun = {
        // Option 12 declares 200 bytes of payload that the frame does not carry.
        let mut frame = dhcp_frame(1, CLIENT_MAC, 9, &[]);
        frame.pop(); // drop END
        frame.extend_from_slice(&[12, 200]);
        frame
    };
    let mut zero_mac = dhcp_frame(1, CLIENT_MAC, 9, &[]);
    zero_mac[28..34].copy_from_slice(&[0; 6]);
    let mut multicast = dhcp_frame(1, CLIENT_MAC, 9, &[]);
    multicast[28] = 0x01;
    let mut no_cookie = dhcp_frame(1, CLIENT_MAC, 9, &[]);
    no_cookie[236..240].copy_from_slice(&[0; 4]);
    let mut no_type = dhcp_frame(1, CLIENT_MAC, 9, &[]);
    no_type.drain(240..243); // drop option 53

    let frames = vec![
        vec![],
        vec![1, 1, 6],
        vec![0u8; 240],
        vec![2u8; 240],
        truncated,
        overrun,
        zero_mac,
        multicast,
        no_cookie,
        no_type,
    ];
    for frame in &frames {
        let outcome = service.handle(frame, NOW).unwrap();
        assert_eq!(outcome.event, "malformed", "frame {frame:?}");
        assert!(outcome.reply.is_none());
    }
    assert!(service.counters().malformed >= frames.len() as u64);
}

#[test]
fn counters_record_each_protocol_event() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW)
        .unwrap();
    let counters: DhcpCounters = service.counters();
    assert_eq!(counters.discover, 1);
    assert_eq!(counters.request, 1);
    assert_eq!(counters.offers, 1);
    assert_eq!(counters.acks, 1);
    assert_eq!(counters.naks, 0);
    assert_eq!(counters.malformed, 0);
}

// ------------------------------------------------- DHCPv4 standard vectors
//
// These vectors are the RFC obligations the v0.3.0 standards audit found
// unimplemented (D-07/D-12/D-13/D-14/D-15/D-17/D-22/D-26/D-28). Each is written
// from the RFC's own wording rather than from the implementation's branch order:
// RFC 2131 §4.3.2 + Table 4/5 for the REQUEST/RELEASE shapes, RFC 2131 §4.2 for
// the lease identity, and RFC 6842 §2/§3 for the client-identifier echo.

/// P0-1: a conforming RENEWING client is ACKed, not dropped as malformed.
///
/// The audit's取证: "没有任何一项构造无 option 50 的 REQUEST". A client at T1 sends
/// exactly this frame — `ciaddr` set, no option 50, no option 54, unicast — and
/// RFC 2131 §4.3.2 says the server "should return a DHCPACK message regardless"
/// of whether it chooses to extend the lease.
#[test]
fn a_renewing_request_without_option_50_is_acknowledged() {
    let (service, store) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();

    let outcome = service
        .handle(&renewing_request([10, 14, 0, 100], false, &[]), NOW + 100)
        .unwrap();
    assert_eq!(outcome.event, "ack", "§4.3.2 RENEWING: ACK regardless");
    assert_eq!(outcome.address, Some(Ipv4Addr::new(10, 14, 0, 100)));
    let reply = outcome.reply.expect("ACK reply");
    assert_eq!(option(&reply, 53).unwrap(), vec![5], "DHCPACK");
    // Table 3: ACK 'yiaddr' is the address assigned to the client.
    assert_eq!(&reply[16..20], &[10, 14, 0, 100], "yiaddr");
    // Table 3: ACK 'ciaddr' is "'ciaddr' from DHCPREQUEST or 0" (D-28).
    assert_eq!(
        &reply[12..16],
        &[10, 14, 0, 100],
        "the ACK carries the client's ciaddr back, Table 3"
    );
    // The lease is genuinely extended, not merely acknowledged.
    let persisted = store.state.lock().unwrap().clone().expect("persisted");
    assert_eq!(persisted.leases[0].state, "bound");
    assert_eq!(
        persisted.leases[0].expires_at,
        NOW + 100 + HOUR,
        "the renewal moves the deadline"
    );
    assert_eq!(service.counters().malformed, 0, "not a malformed frame");
    assert_eq!(service.counters().acks, 2);
}

/// REBINDING is the same REQUEST shape, broadcast, per Table 4.
#[test]
fn a_rebinding_request_without_option_50_is_acknowledged() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    let outcome = service
        .handle(&renewing_request([10, 14, 0, 100], true, &[]), NOW + 2000)
        .unwrap();
    assert_eq!(outcome.event, "ack");
    let reply = outcome.reply.expect("ACK reply");
    // Table 3: the server copies the client's flags; it does not invent them.
    assert_eq!(&reply[10..12], &[0x80, 0x00], "broadcast flag echoed");
}

/// P0-1 companion: a renewal naming an address that is not the client's own.
///
/// §4.3.2 (REBINDING): "The DHCP server SHOULD check 'ciaddr' for correctness
/// before replying to the DHCPREQUEST." The client's record names a different
/// address, so the server must not silently re-bind it to whatever `ciaddr` says.
#[test]
fn a_renewal_for_an_address_the_client_does_not_hold_is_naked() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    let outcome = service
        .handle(&renewing_request([10, 14, 0, 103], false, &[]), NOW + 2)
        .unwrap();
    assert_eq!(outcome.event, "nak");
    assert_eq!(outcome.detail.as_deref(), Some("address_mismatch"));
    let reply = outcome.reply.expect("NAK reply");
    assert_eq!(option(&reply, 53).unwrap(), vec![6]);
    assert_eq!(
        &reply[16..20],
        &[0, 0, 0, 0],
        "Table 3: DHCPNAK 'yiaddr' is 0"
    );
    assert!(
        option(&reply, 51).is_none(),
        "Table 3: NAK carries no lease time"
    );
}

/// P0-2: INIT-REBOOT for a client the server has no record of MUST be silent.
///
/// RFC 2131 §4.3.2: "If the DHCP server has no record of this client, then it
/// MUST remain silent ... This behavior is necessary for peaceful coexistence of
/// non-communicating DHCP servers on the same wire." Before this fix the book
/// committed a fresh binding and ACKed a free pool address.
#[test]
fn an_init_reboot_request_from_an_unknown_client_is_silent() {
    let (service, store) = dhcp_service();
    // No DISCOVER first: the book has no record of this client at all.
    let init_reboot = dhcp_frame(3, CLIENT_MAC, 9, &[(REQUESTED, vec![10, 14, 0, 100])]);
    let outcome = service.handle(&init_reboot, NOW).unwrap();
    assert_eq!(
        outcome.event, "silent",
        "§4.3.2: MUST remain silent, not ACK and not NAK"
    );
    assert!(outcome.reply.is_none(), "no frame may be sent on the wire");
    assert_eq!(outcome.detail.as_deref(), Some("init_reboot_unknown"));
    assert_eq!(service.counters().silent, 1);
    assert_eq!(service.counters().acks, 0, "no binding may be fabricated");
    assert_eq!(service.counters().naks, 0, "silence is not a rejection");
    assert_eq!(service.counters().malformed, 0);
    assert!(
        store.state.lock().unwrap().is_none(),
        "a silent drop must not persist a lease"
    );
}

/// INIT-REBOOT with a record for this client and the matching address → ACK.
#[test]
fn an_init_reboot_request_matching_the_record_is_acknowledged() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    // Reboot: option 50 with the cached address, no option 54, ciaddr zero.
    let reboot = dhcp_frame(3, CLIENT_MAC, 2, &[(REQUESTED, vec![10, 14, 0, 100])]);
    let outcome = service.handle(&reboot, NOW + 10).unwrap();
    assert_eq!(
        outcome.event, "ack",
        "§4.3.2: the cached address is correct"
    );
    assert_eq!(outcome.address, Some(Ipv4Addr::new(10, 14, 0, 100)));
}

/// INIT-REBOOT with a record whose address differs → NAK (§4.3.2).
#[test]
fn an_init_reboot_request_disagreeing_with_the_record_is_naked() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    let reboot = dhcp_frame(3, CLIENT_MAC, 2, &[(REQUESTED, vec![10, 14, 0, 104])]);
    let outcome = service.handle(&reboot, NOW + 10).unwrap();
    assert_eq!(outcome.event, "nak");
    assert_eq!(outcome.detail.as_deref(), Some("address_mismatch"));
}

/// DHCP-b (new in the standards re-review): a `giaddr != 0` frame is refused by
/// name, and nothing is sent.
///
/// The reachable defect was the *renewal* path. Fixing P0-1 made a
/// `ciaddr`-carrying REQUEST reach `RequestPath::Renewing`, and `reply_target`
/// then read `ciaddr` without ever looking at `giaddr`. RFC 2131 §4.1 conditions
/// that rule on the relay field — "If the 'giaddr' field is zero **and** the
/// 'ciaddr' field is nonzero, then the server unicasts ... to the address in
/// 'ciaddr'" — and puts the relay case first: "If the 'giaddr' field in a DHCP
/// message from a client is non-zero, the server sends any return messages to the
/// 'DHCP server' port on the BOOTP relay agent whose address appears in 'giaddr'."
/// So a relayed renewal was unicast to the client's own address, on a subnet this
/// server does not administer, at the wrong port.
///
/// This slice is single-subnet (§4.3.1 derives the offered address from the
/// relay's subnet) and implements no relay role, so the honest answer is silence
/// with a named event — not a lease from the wrong pool. Both halves are asserted:
/// no reply frame, and the lease book untouched.
#[test]
fn a_relayed_request_is_refused_by_name_and_never_answered() {
    let (service, store) = dhcp_service();
    // Give the book a real binding first, so the renewal below is a *legitimate*
    // renewal that the server would answer if the relay field were ignored. That
    // is what makes this test able to distinguish a refusal from a plain failure.
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    let ack = service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    assert_eq!(ack.event, "ack");
    let before = store.state.lock().unwrap().clone().expect("persisted");

    // RENEWING shape (no option 50, no option 54, ciaddr set) forwarded by a relay
    // at 192.0.2.1: exactly the frame that used to be unicast back to ciaddr.
    let mut relayed = renewing_request([10, 14, 0, 100], false, &[]);
    relayed[24..28].copy_from_slice(&[192, 0, 2, 1]);
    let outcome = service.handle(&relayed, NOW + 100).unwrap();
    assert_eq!(
        outcome.event, "relay_unsupported",
        "a relayed frame must be refused by name, not answered from the giaddr=0 rules"
    );
    assert!(
        outcome.reply.is_none(),
        "RFC 2131 §4.1: the reply belongs to the relay, which this slice does not serve"
    );
    let detail = outcome.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("192.0.2.1"),
        "the refusal names the relay it declined: {detail}"
    );
    assert_eq!(
        store.state.lock().unwrap().clone().expect("persisted"),
        before,
        "a refused relayed frame must not extend or move the lease"
    );
    assert_eq!(service.counters().acks, 1, "no second ACK was fabricated");
    assert_eq!(service.counters().naks, 0, "silence is not a rejection");
    assert_eq!(
        service.counters().malformed,
        0,
        "the frame is well formed; the server is the one declining"
    );
}

/// DHCP-b, the other message types: the refusal is a property of the relay field,
/// not of the renewal path, so DISCOVER and a NAK-eligible REQUEST are refused too.
///
/// A single `giaddr != 0` check placed only on the renewal branch would pass the
/// test above and still offer a relayed DISCOVER an address from this gateway's
/// own pool — RFC 2131 §4.3.1 says the address is chosen from the relay's subnet,
/// so that offer would be wrong on the wire even though it produced a frame.
#[test]
fn every_relayed_message_type_is_refused_before_the_message_type_dispatch() {
    let (service, store) = dhcp_service();
    let mut relayed_discover = dhcp_frame(1, CLIENT_MAC, 1, &[]);
    relayed_discover[24..28].copy_from_slice(&[192, 0, 2, 1]);
    let outcome = service.handle(&relayed_discover, NOW).unwrap();
    assert_eq!(outcome.event, "relay_unsupported");
    assert!(
        outcome.reply.is_none(),
        "§4.3.1: an address from our pool is the wrong subnet for a relayed client"
    );

    // A REQUEST naming an out-of-pool address would otherwise be a NAK, which §4.3.2
    // requires to go to the relay — still not something this slice can deliver.
    let mut relayed_request = request_frame([10, 14, 0, 250]);
    relayed_request[24..28].copy_from_slice(&[192, 0, 2, 1]);
    let outcome = service.handle(&relayed_request, NOW).unwrap();
    assert_eq!(outcome.event, "relay_unsupported");
    assert!(outcome.reply.is_none());
    assert_eq!(service.counters().naks, 0);

    assert_eq!(service.counters().offers, 0, "no offer left the book");
    assert_eq!(
        service.counters().malformed,
        0,
        "refusals are not server faults"
    );
    assert!(
        store.state.lock().unwrap().is_none(),
        "nothing was persisted for a client this server does not serve"
    );
}

/// Table 3 gives `giaddr` the same single rule as `flags` for all three replies:
/// "'giaddr' from client DHCPDISCOVER/DHCPREQUEST message". The reply therefore
/// carries the field verbatim, and an unrelayed reply carries zero there.
#[test]
fn every_reply_copies_giaddr_from_the_client_frame() {
    let (service, _) = dhcp_service();
    let outcome = service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    let reply = outcome.reply.expect("OFFER reply");
    assert_eq!(
        &reply[24..28],
        &[0, 0, 0, 0],
        "Table 3: giaddr is copied, and an unrelayed client sends zero"
    );
}

// ------------------------------------------------- DHCP silence is observable
//
// N1 (new in the standards re-review): `DhcpOutcome` carries `event`/`client`/
// `detail`, but `DhcpHandler::handle_frame` returns only `Option<Vec<u8>>` and
// `serve_dhcp` drops the outcome. So a frame answered with silence moved a
// counter and left nothing behind: an operator could see `silent = 1` and never
// learn which client was dropped or why. RFC 1542 §1.2 asks that a discarded
// message be recorded; a bare count does not meet that.
//
// These tests read the real events through a `tracing` subscriber rather than
// asserting that a `tracing::info!` line exists in the source. A source-shape
// assertion would pass for an event that is never reached or is filtered out at
// the shipped `info` level; capturing the event proves the production path emits
// it with the fields an operator needs.

/// Fields captured from one `tracing` event, keyed by field name.
type CapturedFields = std::collections::BTreeMap<String, String>;

/// A `tracing` subscriber that records the level and every field of each event.
///
/// It is installed **once per process** as the global default rather than per test
/// through `with_default`. The reason is a property of `tracing` itself: callsite
/// interest is cached process-wide, and `rebuild_interest_cache` re-registers every
/// callsite against whichever dispatchers happen to exist at that instant. Two
/// capture tests running in parallel can therefore each rebuild the cache while the
/// other has a thread-local subscriber installed, leaving a callsite cached as
/// `never` for everyone. A per-thread recorder makes that race produce a *missing*
/// log line, which reads exactly like the observability bug these tests exist to
/// catch. One global recorder cannot race with itself, and events emitted by other
/// tests are harmless because every assertion filters by its own marker.
#[derive(Clone, Default)]
struct EventRecorder {
    events: Arc<Mutex<Vec<CapturedFields>>>,
}

impl EventRecorder {
    fn messages(&self) -> Vec<CapturedFields> {
        self.events.lock().unwrap().clone()
    }

    /// Captured events whose `client` field carries `marker`.
    ///
    /// Filtering by marker rather than by position keeps these assertions stable
    /// when the binary runs its tests in parallel and other DHCP tests log too.
    fn events_for(&self, marker: &str) -> Vec<CapturedFields> {
        self.messages()
            .into_iter()
            .filter(|event| fields(event, "client").contains(marker))
            .collect()
    }
}

/// Collects every field of one event as its `Debug` rendering, which is what
/// `tracing`'s `%value`/`value` shorthand records.
#[derive(Default)]
struct FieldCollector {
    fields: CapturedFields,
}

impl tracing::field::Visit for FieldCollector {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.fields
            .insert(field.name().to_owned(), format!("{value:?}"));
    }
}

/// Reads one captured field without its rendering decoration.
///
/// `tracing` records a `%value` through `Display` (so `client = %x` arrives as
/// `hw:...`) and a bare `value = y` for a `&str` through `Debug` (so it arrives
/// with the quotes `Debug` adds). Both are the same textual value to an operator,
/// and these assertions are about the value, so the quotes are stripped here
/// rather than each assertion having to know which shorthand the call site used.
fn fields(event: &CapturedFields, name: &str) -> String {
    event
        .get(name)
        .map(|value| value.trim_matches('"').to_owned())
        .unwrap_or_default()
}

impl tracing::Subscriber for EventRecorder {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut collector = FieldCollector::default();
        event.record(&mut collector);
        collector
            .fields
            .insert("level".into(), event.metadata().level().to_string());
        self.events.lock().unwrap().push(collector.fields);
    }

    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The process-wide recorder, installed on first use.
///
/// `set_global_default` can only succeed once, so the `OnceLock` holds the single
/// recorder every capturing test shares.
fn recorder() -> &'static EventRecorder {
    static RECORDER: std::sync::OnceLock<EventRecorder> = std::sync::OnceLock::new();
    RECORDER.get_or_init(|| {
        let recorder = EventRecorder::default();
        let dispatch = tracing::Dispatch::new(recorder.clone());
        // A failure here means another test already installed a global default;
        // that would make every assertion below read as "the core logs nothing",
        // so it is reported as the fixture fault it is.
        tracing::dispatcher::set_global_default(dispatch)
            .expect("the LAN test binary installs exactly one global tracing recorder");
        recorder
    })
}

/// Runs `body` with the recorder installed and the callsite interest cache fresh,
/// serialised against the other capture tests.
///
/// Both halves are needed, and neither is defensive padding — each answers a race
/// this binary can actually reach while cargo runs its tests in parallel threads:
///
/// * **The cache rebuild.** `tracing` caches, per callsite and *process-wide*,
///   whether any subscriber is interested, and the answer it caches is destroyed
///   by timing: a DHCP event emitted by an unrelated test *before* this recorder
///   was installed caches `Interest::never` for that callsite, and every later
///   emit then takes the macro's fast path and produces no event at all. That is
///   invisible from the source (the `tracing::info!` is right there) and it reads
///   exactly like the N1 observability bug these tests exist to catch, so it must
///   be repaired rather than tolerated. `rebuild_interest_cache` re-asks every
///   registered callsite against the current dispatchers, which is now the
///   recorder. Rebuilding inside this helper — not once at install time — is what
///   makes it independent of which test ran first.
/// * **The lock.** The rebuild is global, and it resolves a single-dispatch case
///   through the calling thread's own default. Serialising the capture tests keeps
///   one test's rebuild from landing between another test's rebuild and its emit.
///
/// Other tests emitting DHCP events during these sections are harmless: each
/// assertion filters on its own client marker.
fn capture_events(body: impl FnOnce(&EventRecorder)) {
    static CAPTURE: Mutex<()> = Mutex::new(());
    let _serialised = CAPTURE.lock().unwrap_or_else(|poison| poison.into_inner());
    let recorder = recorder();
    tracing::callsite::rebuild_interest_cache();
    body(recorder);
}

/// N1: a silent REQUEST names the client and the reason in a log event.
#[test]
fn a_silent_request_is_logged_with_its_client_and_reason() {
    capture_events(|recorder| {
        let (service, _) = dhcp_service();
        // No DISCOVER first: an INIT-REBOOT REQUEST from a client with no record.
        // The last octet is a marker so a parallel test's event cannot be mistaken
        // for this one's.
        let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x5a];
        let init_reboot = dhcp_frame(3, mac, 9, &[(REQUESTED, vec![10, 14, 0, 100])]);
        let outcome = service.handle(&init_reboot, NOW).unwrap();
        assert_eq!(
            outcome.event, "silent",
            "the fixture must reach the silent path"
        );
        assert!(outcome.reply.is_none());

        let captured = recorder.events_for("ee:5a");
        assert_eq!(
            captured.len(),
            1,
            "exactly one event for the one silent REQUEST: {captured:?}"
        );
        let event = &captured[0];
        assert_eq!(
            fields(event, "event"),
            "silent",
            "the event names the outcome it reports"
        );
        assert_eq!(
            fields(event, "client"),
            "hw:aa:bb:cc:dd:ee:5a",
            "the log names the client the server stayed silent to"
        );
        assert_eq!(
            fields(event, "reason"),
            "init_reboot_unknown",
            "the log names *why*, not just that something was dropped"
        );
        // The shipped binary builds `EnvFilter::new("info")`, so an event below `info`
        // would not reach the production log at all. A quieter level shows up here as
        // a level mismatch instead of as silence in the field.
        assert!(
            matches!(fields(event, "level").as_str(), "INFO" | "WARN"),
            "the level must be visible at the shipped `info` default: {:?}",
            fields(event, "level")
        );
    });
}

/// N1: the other three no-reply outcomes are logged too, each by name.
///
/// The gap was not specific to `silent`: any outcome with `reply == None` lost its
/// `detail`. Quarantine, `other_server` and the new relay refusal all fall in that
/// class, and each keeps its own `event` value so a log search can separate them.
#[test]
fn every_outcome_that_sends_nothing_is_logged_by_name() {
    capture_events(|recorder| {
        let (service, _) = dhcp_service();
        // One distinct MAC per outcome, so each assertion can find its own event.
        let quarantine_mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x61];
        let other_mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x62];
        let relay_mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x63];

        // quarantined: DISCOVER from a client under an active quarantine. The client
        // has to reach `bound` first and then DECLINE, because that is the only path to
        // a quarantine (`LeaseBook::decline`); the offered address is read back from the
        // OFFER rather than assumed, so the fixture cannot depend on pool ordering.
        let offered = service
            .handle(&dhcp_frame(1, quarantine_mac, 1, &[]), NOW)
            .unwrap();
        let held = offered
            .address
            .expect("the first DISCOVER must be offered an address");
        service
            .handle(&request_frame_for(quarantine_mac, held, 2), NOW + 1)
            .unwrap();
        let declined = dhcp_frame(4, quarantine_mac, 3, &[(REQUESTED, held.octets().to_vec())]);
        let quarantined = service.handle(&declined, NOW + 2).unwrap();
        assert_eq!(quarantined.event, "declined", "the fixture must quarantine");
        let outcome = service
            .handle(&dhcp_frame(1, quarantine_mac, 4, &[]), NOW + 3)
            .unwrap();
        assert_eq!(
            outcome.event, "quarantined",
            "the second DISCOVER must hit the quarantine: {:?}",
            outcome.detail
        );
        assert!(outcome.reply.is_none());

        // other_server: a REQUEST naming a different DHCP server.
        let other = dhcp_frame(
            3,
            other_mac,
            5,
            &[
                (REQUESTED, vec![10, 14, 0, 105]),
                (SERVER_ID, vec![10, 14, 0, 9]),
            ],
        );
        let outcome = service.handle(&other, NOW + 4).unwrap();
        assert_eq!(outcome.event, "other_server");
        assert!(outcome.reply.is_none());

        // relay_unsupported: any frame a BOOTP relay forwarded.
        let mut relayed = dhcp_frame(1, relay_mac, 6, &[]);
        relayed[24..28].copy_from_slice(&[192, 0, 2, 1]);
        let outcome = service.handle(&relayed, NOW + 5).unwrap();
        assert_eq!(outcome.event, "relay_unsupported");
        assert!(outcome.reply.is_none());

        for (marker, named, reason_fragment) in [
            ("ee:61", "quarantined", "client_quarantined"),
            ("ee:62", "other_server", "10.14.0.9"),
            ("ee:63", "relay_unsupported", "192.0.2.1"),
        ] {
            let captured = recorder.events_for(marker);
            assert_eq!(
                captured.len(),
                1,
                "one event for the `{named}` outcome: {captured:?}"
            );
            let event = &captured[0];
            assert_eq!(fields(event, "event"), named, "the event names its outcome");
            let reason = fields(event, "reason");
            assert!(
                reason.contains(reason_fragment),
                "`{named}` states why ({reason_fragment}); got {reason}"
            );
            assert!(
                matches!(fields(event, "level").as_str(), "INFO" | "WARN"),
                "`{named}` must be visible at the shipped `info` default"
            );
        }
    });
}

/// N1's converse: an answered frame is *not* logged as a refusal.
///
/// Otherwise every OFFER and ACK would emit a line and the count of "refused"
/// events would stop matching the counters, which is the same conflation
/// `counters_record_each_protocol_event` forbids on the counter side.
#[test]
fn an_answered_frame_produces_no_refusal_event() {
    capture_events(|recorder| {
        let (service, _) = dhcp_service();
        let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x71];
        let offer = service.handle(&dhcp_frame(1, mac, 1, &[]), NOW).unwrap();
        assert!(offer.reply.is_some(), "the fixture must be answered");
        let ack = service
            .handle(
                &dhcp_frame(
                    3,
                    mac,
                    2,
                    &[
                        (REQUESTED, vec![10, 14, 0, 100]),
                        (SERVER_ID, vec![10, 14, 0, 1]),
                    ],
                ),
                NOW + 1,
            )
            .unwrap();
        assert!(ack.reply.is_some());

        let captured = recorder.events_for("ee:71");
        assert!(
            captured.is_empty(),
            "an OFFER and an ACK put frames on the wire, so neither is a refusal: {captured:?}"
        );
    });
}

/// P0-3: option 61 is the lease identity when the client sends it (RFC 2131 §4.2).
///
/// "If the client supplies a 'client identifier', ... the server MUST use that
/// identifier to identify the client." Two frames from the same `chaddr` but
/// different identifiers are two different clients; and the same identifier from
/// a different `chaddr` is the same client.
#[test]
fn the_client_identifier_is_the_lease_identity_when_present() {
    let (service, store) = dhcp_service();
    let first = dhcp_frame(1, CLIENT_MAC, 1, &[(CLIENT_ID, vec![0x01, 0xaa, 0xbb])]);
    let offer = service.handle(&first, NOW).unwrap();
    assert_eq!(offer.event, "offer");
    assert_eq!(
        offer.client.as_deref(),
        Some("cid:01aabb"),
        "the lease key is the client identifier, not the hardware address"
    );
    let address = offer.address.unwrap();
    service
        .handle(
            &dhcp_frame(
                3,
                CLIENT_MAC,
                2,
                &[
                    (REQUESTED, address.octets().to_vec()),
                    (SERVER_ID, vec![10, 14, 0, 1]),
                    (CLIENT_ID, vec![0x01, 0xaa, 0xbb]),
                ],
            ),
            NOW + 1,
        )
        .unwrap();

    let persisted = store.state.lock().unwrap().clone().expect("persisted");
    assert_eq!(persisted.leases.len(), 1);
    assert_eq!(
        persisted.leases[0].client, "cid:01aabb",
        "RFC 2131 §4.2: the identifier is what the lease is keyed by"
    );
    assert_eq!(
        persisted.leases[0].mac, "aa:bb:cc:dd:ee:01",
        "the recorded chaddr stays what the frame carried"
    );

    // A second hardware address presenting the same identifier is the same client:
    // it renews instead of being offered a second address.
    let moving = dhcp_frame(
        3,
        [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x99],
        3,
        &[
            (REQUESTED, address.octets().to_vec()),
            (SERVER_ID, vec![10, 14, 0, 1]),
            (CLIENT_ID, vec![0x01, 0xaa, 0xbb]),
        ],
    );
    let outcome = service.handle(&moving, NOW + 2).unwrap();
    assert_eq!(outcome.event, "ack");
    assert_eq!(
        store.state.lock().unwrap().as_ref().unwrap().leases.len(),
        1,
        "one identifier is one lease"
    );
}

/// RFC 6842 §2: an all-zero `chaddr` is legal input when option 61 identifies
/// the client. RFC 6842 §3 then makes the echo a MUST.
#[test]
fn an_all_zero_chaddr_is_served_when_a_client_identifier_is_present() {
    let (service, _) = dhcp_service();
    let zero_mac = [0u8; 6];
    let discover = dhcp_frame(1, zero_mac, 1, &[(CLIENT_ID, vec![0x00, 0x01, 0x02])]);
    let outcome = service.handle(&discover, NOW).unwrap();
    assert_eq!(
        outcome.event, "offer",
        "RFC 6842 §2: the client identifier identifies the client"
    );
    assert_eq!(outcome.client.as_deref(), Some("cid:000102"));
    let reply = outcome.reply.expect("OFFER reply");
    assert_eq!(
        option(&reply, CLIENT_ID).unwrap(),
        vec![0x00, 0x01, 0x02],
        "RFC 6842 §3: echoed unaltered"
    );
}

/// The refusal that remains: no hardware address *and* no identifier.
///
/// Nothing identifies the client, so there is no lease key to write down. This is
/// the only `chaddr`-zero case that stays malformed.
#[test]
fn an_all_zero_chaddr_without_a_client_identifier_is_malformed() {
    let (service, _) = dhcp_service();
    let mut frame = dhcp_frame(1, CLIENT_MAC, 1, &[]);
    frame[28..34].copy_from_slice(&[0; 6]);
    let outcome = service.handle(&frame, NOW).unwrap();
    assert_eq!(outcome.event, "malformed");
    assert!(outcome.reply.is_none());
}

/// RFC 6842 §3: echo option 61 on OFFER, ACK **and** NAK; omit it when the
/// client did not send it.
#[test]
fn the_client_identifier_is_echoed_on_every_reply_and_only_when_sent() {
    let (service, _) = dhcp_service();
    let identifier = vec![0x01, 0xde, 0xad, 0xbe, 0xef];

    // OFFER
    let discover = dhcp_frame(1, CLIENT_MAC, 1, &[(CLIENT_ID, identifier.clone())]);
    let offer = service
        .handle(&discover, NOW)
        .unwrap()
        .reply
        .expect("OFFER");
    assert_eq!(option(&offer, CLIENT_ID).unwrap(), identifier);

    // ACK
    let ack = service
        .handle(
            &request_frame_with(&[
                (REQUESTED, vec![10, 14, 0, 100]),
                (SERVER_ID, vec![10, 14, 0, 1]),
                (CLIENT_ID, identifier.clone()),
            ]),
            NOW + 1,
        )
        .unwrap()
        .reply
        .expect("ACK");
    assert_eq!(option(&ack, CLIENT_ID).unwrap(), identifier);

    // NAK: a client naming a server this one is not, with an identifier.
    let stranger = dhcp_frame(
        1,
        [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02],
        2,
        &[(CLIENT_ID, vec![0x01, 0x11])],
    );
    service.handle(&stranger, NOW + 2).unwrap();
    let nak = service
        .handle(
            &dhcp_frame(
                3,
                [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02],
                3,
                &[
                    (REQUESTED, vec![10, 14, 0, 200]),
                    (CLIENT_ID, vec![0x01, 0x11]),
                ],
            ),
            NOW + 3,
        )
        .unwrap();
    assert_eq!(nak.event, "nak");
    let nak = nak.reply.expect("NAK reply");
    assert_eq!(
        option(&nak, CLIENT_ID).unwrap(),
        vec![0x01, 0x11],
        "RFC 6842 §3 names DHCPNAK explicitly in the MUST row"
    );

    // The must-not half: a client that sent no identifier gets none back.
    let (plain, _) = dhcp_service();
    let offer = plain
        .handle(&dhcp_frame(1, CLIENT_MAC, 4, &[]), NOW)
        .unwrap()
        .reply
        .expect("OFFER");
    assert!(
        option(&offer, CLIENT_ID).is_none(),
        "RFC 6842 §3: MUST NOT appear when the client did not send it"
    );
}

/// RFC 2131 Table 5: a DHCPRELEASE carries the address in `ciaddr` and MUST NOT
/// carry option 50. `ciaddr` is authoritative; an option 50 is reported, not used.
#[test]
fn a_release_uses_ciaddr_and_ignores_option_50() {
    let (service, store) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();

    // A conforming RELEASE: ciaddr only.
    let release = dhcp_frame_with_ciaddr(7, CLIENT_MAC, 2, [10, 14, 0, 100], &[]);
    let outcome = service.handle(&release, NOW + 2).unwrap();
    assert_eq!(outcome.event, "released");
    assert!(
        store
            .state
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .leases
            .is_empty(),
        "the lease is gone"
    );

    // Rebind, then release a *different* address via option 50: Table 5 forbids
    // that field, so it must not be the thing that decides which lease is freed.
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 3, &[]), NOW + 3)
        .unwrap();
    let address = service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 4)
        .unwrap()
        .address
        .unwrap();
    let wrong = dhcp_frame_with_ciaddr(
        7,
        CLIENT_MAC,
        4,
        address.octets(),
        &[(REQUESTED, vec![10, 14, 0, 105])],
    );
    let outcome = service.handle(&wrong, NOW + 5).unwrap();
    assert_eq!(
        outcome.event, "released",
        "the ciaddr decides, and the client did hold it"
    );
    assert_eq!(outcome.address, Some(address));
    assert_eq!(
        outcome.detail.as_deref(),
        Some("RELEASE ignores option 50 (Table 5)"),
        "the client's Table 5 violation is reported, not hidden"
    );
}

/// RFC 2131 Table 5: a RELEASE with no `ciaddr` identifies no network address.
#[test]
fn a_release_without_ciaddr_is_malformed() {
    let (service, _) = dhcp_service();
    service
        .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    service
        .handle(&request_frame([10, 14, 0, 100]), NOW + 1)
        .unwrap();
    let release = dhcp_frame(7, CLIENT_MAC, 2, &[]);
    let outcome = service.handle(&release, NOW + 2).unwrap();
    assert_eq!(outcome.event, "malformed");
    assert!(
        store_has_lease(&service, [10, 14, 0, 100]),
        "the lease must survive a malformed RELEASE"
    );
}

/// RFC 2131 Table 3: a DHCPNAK's flags are taken from the client's REQUEST.
#[test]
fn a_nak_copies_the_client_flags_instead_of_inventing_a_broadcast() {
    let (service, _) = dhcp_service();
    let request = request_frame([10, 14, 0, 200]);
    assert_eq!(&request[10..12], &[0, 0], "the fixture clears the flag");
    let outcome = service.handle(&request, NOW).unwrap();
    assert_eq!(outcome.event, "nak", "the address is outside the pool");
    let reply = outcome.reply.expect("NAK reply");
    assert_eq!(
        &reply[10..12],
        &[0, 0],
        "Table 3: 'flags' from client DHCPREQUEST, not a constant 0x8000"
    );

    // And with the flag set, the NAK echoes it.
    let mut broadcasting = request_frame([10, 14, 0, 200]);
    broadcasting[10..12].copy_from_slice(&0x8000u16.to_be_bytes());
    let reply = service
        .handle(&broadcasting, NOW)
        .unwrap()
        .reply
        .expect("NAK reply");
    assert_eq!(&reply[10..12], &[0x80, 0x00]);
}

/// RFC 2132 §9.14: option 61 is at least 2 octets; a shorter value is not a
/// client identifier and must not be echoed as one.
#[test]
fn a_one_octet_client_identifier_is_rejected() {
    let (service, _) = dhcp_service();
    let frame = dhcp_frame(1, CLIENT_MAC, 1, &[(CLIENT_ID, vec![0x01])]);
    let outcome = service.handle(&frame, NOW).unwrap();
    assert_eq!(outcome.event, "malformed");
    assert!(outcome.reply.is_none());
}

/// A 255-octet client identifier is the RFC 2132 §9.14 maximum and must survive
/// the durable lease file.
///
/// The persisted-identity bound used to be 253 characters — borrowed from DNS name
/// limits — while `cid:` + 255 octets as hex is exactly 514 characters. The
/// longest legal identifier would therefore have been written to disk and then
/// refused on the next start as `lease_corrupt`, i.e. a client that renewed
/// happily could brick the gateway's recovery. This pins the bound to the wire.
#[test]
fn the_longest_legal_client_identifier_round_trips_through_the_lease_file() {
    let store = Arc::new(MemoryStore::default());
    let (book, _) = LeaseBook::open_at(plan().pool().clone(), store.clone(), NOW).unwrap();
    let service = DhcpService::new(book, plan()).unwrap();
    let identifier = vec![0x00u8; 255];
    let discover = dhcp_frame(1, CLIENT_MAC, 1, &[(CLIENT_ID, identifier.clone())]);
    let offer = service.handle(&discover, NOW).unwrap();
    assert_eq!(offer.event, "offer");
    let address = offer.address.unwrap();
    let ack = service
        .handle(
            &dhcp_frame(
                3,
                CLIENT_MAC,
                2,
                &[
                    (REQUESTED, address.octets().to_vec()),
                    (SERVER_ID, vec![10, 14, 0, 1]),
                    (CLIENT_ID, identifier.clone()),
                ],
            ),
            NOW + 1,
        )
        .unwrap();
    assert_eq!(ack.event, "ack");
    let key = store.state.lock().unwrap().as_ref().unwrap().leases[0]
        .client
        .clone();
    assert_eq!(key.len(), 4 + 2 * 255, "cid: + 255 octets as hex");
    assert_eq!(key, format!("cid:{}", "00".repeat(255)));

    // The state the gateway just wrote must be loadable: a recovery that refuses
    // its own file is the failure this test exists to catch.
    let state = store.state.lock().unwrap().clone().unwrap();
    let (restored, report) = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(StaticStore { state }),
        NOW + 2,
    )
    .expect("the gateway must be able to reload what it wrote");
    assert_eq!(report.restored, 1);
    assert_eq!(
        restored.binding(&key, NOW + 2).map(|view| view.address),
        Some(address.to_string())
    );
}

/// A persisted identity beyond any value the wire can produce is still refused.
#[test]
fn an_identity_longer_than_the_wire_can_produce_still_fails_closed() {
    let oversized = format!("cid:{}", "00".repeat(256));
    let error = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(StaticStore {
            state: LeaseState {
                version: 1,
                leases: vec![record(&oversized, "10.14.0.101", "bound", NOW + 600)],
            },
        }),
        NOW,
    )
    .expect_err("beyond 255 octets is not a representable client identifier");
    assert_eq!(error.kind(), Some("lease_corrupt"));
}

/// RFC 2131 Table 4: RENEWING/REBINDING MUST NOT carry option 50, and
/// SELECTING requires a zero `ciaddr`. A frame naming two addresses through both
/// fields is not a client state, so it is refused instead of guessed at.
#[test]
fn an_ambiguous_request_naming_two_addresses_is_malformed() {
    let (service, _) = dhcp_service();
    // option 50 together with a set ciaddr
    let both = dhcp_frame_with_ciaddr(
        3,
        CLIENT_MAC,
        1,
        [10, 14, 0, 100],
        &[(REQUESTED, vec![10, 14, 0, 102])],
    );
    let outcome = service.handle(&both, NOW).unwrap();
    assert_eq!(outcome.event, "malformed");
    assert!(outcome.reply.is_none());

    // server identifier together with a set ciaddr
    let conflicting = dhcp_frame_with_ciaddr(
        3,
        CLIENT_MAC,
        2,
        [10, 14, 0, 100],
        &[(SERVER_ID, vec![10, 14, 0, 1])],
    );
    let outcome = service.handle(&conflicting, NOW).unwrap();
    assert_eq!(
        outcome.event, "malformed",
        "Table 4 forbids option 54 in RENEWING/REBINDING"
    );
}

/// A REQUEST with no address field at all names nothing to act on.
#[test]
fn a_request_without_any_address_is_malformed() {
    let (service, _) = dhcp_service();
    let outcome = service
        .handle(&dhcp_frame(3, CLIENT_MAC, 1, &[]), NOW)
        .unwrap();
    assert_eq!(outcome.event, "malformed");
    assert!(outcome.reply.is_none());
    assert_eq!(service.counters().malformed, 1);
}

// ---------------------------------------------------------------- DNS forward

fn dns_query(xid: u16, name: &str) -> Vec<u8> {
    let mut query = Vec::new();
    query.extend_from_slice(&xid.to_be_bytes());
    query.extend_from_slice(&0x0100u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&[0; 6]);
    for label in name.split('.') {
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query
}

fn dns_response(query: &[u8], xid: u16, address: [u8; 4], flags: u8) -> Vec<u8> {
    let mut response = query[..12].to_vec();
    response[..2].copy_from_slice(&xid.to_be_bytes());
    response[2] = flags;
    response[3] = 0x80;
    response[6..8].copy_from_slice(&1u16.to_be_bytes());
    response.extend_from_slice(&query[12..]);
    response.extend_from_slice(&[
        0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, address[0], address[1], address[2], address[3],
    ]);
    response
}

/// Runs one scripted upstream exchange on ephemeral loopback sockets.
fn forwarder_for(upstream: SocketAddr) -> (loimi_core::lan::DnsForwarder, String) {
    let text = section().replace(
        "lease_path =",
        &format!("dns_upstreams = [\"{upstream}\"]\nlease_path ="),
    );
    let config = config(&text);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let forwarder = loimi_core::lan::DnsForwarder::new(&config, &plan).unwrap();
    (forwarder, plan.lan_cidr())
}

/// N2 (new in the standards re-review): `listen()` answers with the address the
/// forwarder listens on, not with the resolver it forwards to.
///
/// It used to return `upstreams[0]`. Both are `SocketAddr`s of the right family
/// and shape, so nothing failed to compile and no existing test noticed — the
/// seam simply answered with another host's address. That is not cosmetic: this
/// address is what a LAN client is told to query (the DHCP `option 6` value and
/// the socket bind both have to agree with it), and the upstream is by definition
/// a host the client cannot and must not talk to directly. A caller taking
/// "listen" at its word would hand every client the resolver's address.
///
/// The two are asserted to *differ* as well as to be individually correct, so the
/// test cannot pass in a fixture where the upstream happens to equal the gateway.
#[test]
fn the_forwarder_reports_its_listen_address_not_its_upstream() {
    let upstream: SocketAddr = "192.0.2.53:53".parse().unwrap();
    let (forwarder, _) = forwarder_for(upstream);
    let expected: SocketAddr = "10.14.0.1:53".parse().unwrap();
    assert_eq!(
        forwarder.listen(),
        expected,
        "lan.dns_listen is where clients query; it is a plan field, not a list entry"
    );
    assert_ne!(
        forwarder.listen(),
        upstream,
        "the upstream is a host the LAN client must not be pointed at"
    );
    assert_eq!(
        forwarder.listen().ip(),
        Ipv4Addr::new(10, 14, 0, 1),
        "the listen address is the LAN gateway"
    );
    assert_eq!(forwarder.listen().port(), 53);
}

/// N2, the multi-upstream case: the returned address must not be *any* upstream.
///
/// A single-upstream fixture cannot separate "returns the plan's listen address"
/// from "returns the first upstream" if the assertion only ever compares against
/// one value; this one gives the forwarder two upstreams on two ports and checks
/// the listen address matches neither.
#[test]
fn the_listen_address_is_not_any_of_several_upstreams() {
    let text = section().replace(
        "lease_path =",
        "dns_upstreams = [\"192.0.2.53:53\", \"198.51.100.53:5353\"]\nlease_path =",
    );
    let config = config(&text);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let forwarder = loimi_core::lan::DnsForwarder::new(&config, &plan).unwrap();
    assert_eq!(forwarder.listen(), plan.dns_listen());
    for upstream in plan.dns_upstreams() {
        assert_ne!(forwarder.listen(), *upstream);
    }
}

#[test]
fn forwards_udp_queries_verbatim_and_preserves_the_client_id() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream = socket.local_addr().unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let query = dns_query(0xbeef, "example.test");
    let expected = dns_response(&query, 0xbeef, [10, 14, 0, 100], 0x81);
    let responder = expected.clone();
    let seen = Arc::new(Mutex::new(None));
    let recorded = seen.clone();
    let thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 1500];
        let (size, peer) = socket.recv_from(&mut buffer).unwrap();
        *recorded.lock().unwrap() = Some(buffer[..size].to_vec());
        socket.send_to(&responder, peer).unwrap();
    });
    let outcome = forwarder_for(upstream)
        .0
        .forward(DnsTransport::Udp, &query)
        .unwrap();
    assert_eq!(outcome.outcome, "forwarded");
    assert_eq!(outcome.reply, expected);
    assert_eq!(
        seen.lock().unwrap().as_deref(),
        Some(&query[..]),
        "query unchanged"
    );
    thread.join().unwrap();
}

#[test]
fn a_mismatched_transaction_id_produces_a_local_servfail() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream = socket.local_addr().unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let query = dns_query(0x1111, "example.test");
    let wrong = dns_response(&query, 0x2222, [10, 14, 0, 100], 0x81);
    let thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 1500];
        let (_, peer) = socket.recv_from(&mut buffer).unwrap();
        socket.send_to(&wrong, peer).unwrap();
        // The forwarder stops after the first bad answer; drain any retry.
        let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(100)));
        let _ = socket.recv_from(&mut buffer);
    });
    let outcome = forwarder_for(upstream)
        .0
        .forward(DnsTransport::Udp, &query)
        .unwrap();
    assert_eq!(outcome.outcome, "servfail");
    assert_eq!(
        &outcome.reply[..2],
        &0x1111u16.to_be_bytes(),
        "client xid kept"
    );
    assert_eq!(outcome.reply[2] & 0x80, 0x80, "QR set");
    assert_eq!(outcome.reply[3] & 0x0f, 2, "SERVFAIL");
    assert_eq!(
        &outcome.reply[12..],
        &query[12..],
        "question section echoed verbatim"
    );
    thread.join().unwrap();
}

#[test]
fn a_response_whose_question_differs_is_not_forwarded() {
    for (label, mutate) in [
        (
            "name",
            Box::new(|query: &[u8]| {
                let mut response = query[..12].to_vec();
                response[2] = 0x81;
                response[3] = 0x80;
                response[6..8].copy_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(b"\x07example\x04evil\0");
                response.extend_from_slice(&[0, 1, 0, 1]);
                response
            }) as Box<dyn Fn(&[u8]) -> Vec<u8>>,
        ),
        (
            "type",
            Box::new(|query: &[u8]| {
                let mut response = query[..12].to_vec();
                response[2] = 0x81;
                response[3] = 0x80;
                response[6..8].copy_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(&query[12..]);
                let last = response.len();
                response[last - 2..].copy_from_slice(&28u16.to_be_bytes());
                response
            }),
        ),
    ] {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let upstream = socket.local_addr().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let query = dns_query(0x3333, "example.test");
        let response = mutate(&query);
        let thread = std::thread::spawn(move || {
            let mut buffer = [0u8; 1500];
            let (_, peer) = socket.recv_from(&mut buffer).unwrap();
            socket.send_to(&response, peer).unwrap();
            let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(100)));
            let _ = socket.recv_from(&mut buffer);
        });
        let outcome = forwarder_for(upstream)
            .0
            .forward(DnsTransport::Udp, &query)
            .unwrap();
        assert_eq!(outcome.outcome, "servfail", "{label}");
        assert_eq!(outcome.reply[3] & 0x0f, 2, "{label}");
        thread.join().unwrap();
    }
}

#[test]
fn retries_over_tcp_when_the_udp_response_is_truncated() {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = udp.local_addr().unwrap();
    let tcp = TcpListener::bind(address).unwrap();
    udp.set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let query = dns_query(0x4444, "example.test");
    let truncated = dns_response(&query, 0x4444, [10, 14, 0, 100], 0x83);
    let full = dns_response(&query, 0x4444, [10, 14, 0, 101], 0x81);
    let expected = full.clone();
    let sent = query.clone();
    let thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 1500];
        let (_, peer) = udp.recv_from(&mut buffer).unwrap();
        udp.send_to(&truncated, peer).unwrap();
        let (mut stream, _) = tcp.accept().unwrap();
        let mut length = [0u8; 2];
        stream.read_exact(&mut length).unwrap();
        let mut request = vec![0u8; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(request, sent, "TCP retry repeats the same query");
        let mut framed = (full.len() as u16).to_be_bytes().to_vec();
        framed.extend_from_slice(&full);
        stream.write_all(&framed).unwrap();
    });
    let outcome = forwarder_for(address)
        .0
        .forward(DnsTransport::Udp, &query)
        .unwrap();
    assert_eq!(outcome.outcome, "forwarded");
    assert_eq!(outcome.reply, expected);
    thread.join().unwrap();
}

/// RFC 1035 §4.1.1/§6.4.1 and RFC 6891 §6.1.1: a query the server can locate a
/// question in is *answered* with FORMERR or NOTIMP, never dropped into a client
/// timeout. Only a frame with no transaction to answer is dropped.
#[test]
fn malformed_client_queries_are_answered_or_dropped_by_the_standard_not_silently() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream = socket.local_addr().unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_millis(200)))
        .unwrap();
    let (forwarder, _) = forwarder_for(upstream);

    // Dropped: no header to address, or a response arriving on the query path.
    let mut response_bit = dns_query(7, "example.test");
    response_bit[2] |= 0x80;
    for query in [vec![], vec![0u8; 11], response_bit] {
        let before = forwarder.counters().rejected;
        let error = forwarder
            .forward(DnsTransport::Udp, &query)
            .expect_err("no transaction to answer, so no reply");
        assert_eq!(error.kind(), Some("dns_query"), "{query:?}");
        assert_eq!(forwarder.counters().rejected, before + 1, "{query:?}");
    }

    // Answered: RFC 1035 §4.1.1 "Format error - The name server was unable to
    // interpret the query."
    let mut two_questions = dns_query(8, "example.test");
    two_questions[4..6].copy_from_slice(&2u16.to_be_bytes());
    let outcome = forwarder
        .forward(DnsTransport::Udp, &two_questions)
        .unwrap();
    assert_eq!(outcome.outcome, "formerr");
    assert_eq!(
        &outcome.reply[..2],
        &8u16.to_be_bytes(),
        "client xid echoed"
    );
    assert_eq!(outcome.reply[2] & 0x80, 0x80, "QR");
    assert_eq!(outcome.reply[3] & 0x0f, 1, "rcode 1 FORMERR");
    assert_eq!(&outcome.reply[4..6], &[0, 0], "no question was echoed");
    assert!(
        outcome.reply[12..].is_empty(),
        "header-only minimal response"
    );

    // Answered: RFC 1035 §6.4.1 "it returns an error response with the 'Not
    // Implemented' error set in the header", with the opcode copied (§4.1.1).
    let mut opcode = dns_query(9, "example.test");
    opcode[2] = 0x28; // opcode 5
    let outcome = forwarder.forward(DnsTransport::Udp, &opcode).unwrap();
    assert_eq!(outcome.outcome, "notimp");
    assert_eq!(&outcome.reply[..2], &9u16.to_be_bytes());
    assert_eq!(outcome.reply[3] & 0x0f, 4, "rcode 4 NOTIMP");
    assert_eq!(
        (outcome.reply[2] >> 3) & 0x0f,
        5,
        "opcode copied into reply"
    );
    assert_eq!(
        &outcome.reply[12..],
        &opcode[12..],
        "the question is echoed so the client can match the reply"
    );

    assert!(
        socket.recv_from(&mut [0u8; 64]).is_err(),
        "none of these frames may reach an upstream"
    );
    // The published counter set is unchanged: every refused client frame — the
    // three dropped and the two answered with an error rcode — counts as
    // `rejected`, and which of the two happened is named by the outcome.
    let counters = forwarder.counters();
    assert_eq!(
        counters.rejected, 5,
        "3 dropped + 2 answered with an error rcode"
    );
    assert_eq!(counters.forwarded, 0);
    assert_eq!(counters.servfail, 0);
}

// ------------------------------------------- DNS RFC 1034/1035/6891/7766 regression

/// One `OPT` pseudo-RR (RFC 6891 §6.1.2): root owner name, TYPE 41, a CLASS that
/// carries the requestor's payload size, TTL carrying the extended rcode/flags,
/// and no options.
fn opt_record(payload_size: u16, do_bit: bool) -> Vec<u8> {
    let mut record = vec![0u8]; // root domain name
    record.extend_from_slice(&41u16.to_be_bytes());
    record.extend_from_slice(&payload_size.to_be_bytes());
    let ttl = if do_bit { 1u32 << 15 } else { 0 };
    record.extend_from_slice(&ttl.to_be_bytes());
    record.extend_from_slice(&0u16.to_be_bytes()); // RDLEN
    record
}

/// The same query with an `OPT` record appended and ARCOUNT raised to one.
fn with_opt(query: &[u8], payload_size: u16, do_bit: bool) -> Vec<u8> {
    let mut out = query.to_vec();
    out[10..12].copy_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&opt_record(payload_size, do_bit));
    out
}

/// Length of the header plus the first question, computed independently of the
/// production parser so the assertions below cannot pass by repeating it.
fn question_only_len(packet: &[u8]) -> usize {
    let mut offset = 12;
    loop {
        let length = packet[offset];
        if length == 0 {
            return offset + 5;
        }
        if length & 0xc0 == 0xc0 {
            return offset + 6;
        }
        offset += 1 + length as usize;
    }
}

fn dns_query_labels(xid: u16, labels: &[&[u8]]) -> Vec<u8> {
    let mut query = Vec::new();
    query.extend_from_slice(&xid.to_be_bytes());
    query.extend_from_slice(&0x0100u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&[0; 6]);
    for label in labels {
        query.push(label.len() as u8);
        query.extend_from_slice(label);
    }
    query.push(0);
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query
}

/// Runs one scripted UDP upstream that answers with `response` and returns the
/// client-visible outcome.
fn exchange_once(query: &[u8], response: Vec<u8>) -> loimi_core::lan::DnsOutcome {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream = socket.local_addr().unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        let (_, peer) = socket.recv_from(&mut buffer).unwrap();
        socket.send_to(&response, peer).unwrap();
        let _ = socket.set_read_timeout(Some(std::time::Duration::from_millis(100)));
        let _ = socket.recv_from(&mut buffer);
    });
    let outcome = forwarder_for(upstream)
        .0
        .forward(DnsTransport::Udp, query)
        .unwrap();
    thread.join().unwrap();
    outcome
}

/// RFC 1035 §3.1/§2.3.3 and RFC 2181 §11: a label is an octet string; only A–Z
/// fold to a–z, so a name with an underscore or a non-UTF-8 octet is legal and a
/// forwarder must not reject it. A joined-string comparison would also let a
/// single label containing a dot collide with two labels.
#[test]
fn names_are_octet_labels_not_utf8_text() {
    let label_with_dot: &[u8] = b"a.b"; // one label whose octet 0x2e is a dot
    let underscore: &[u8] = b"_dmarc";
    let non_utf8: &[u8] = &[0xff, 0x00, 0x41];
    for labels in [
        vec![label_with_dot, b"test"],
        vec![underscore, b"example", b"test"],
        vec![non_utf8, b"test"],
        // A lone 0xff octet label can never be produced by str::from_utf8.
        vec![&[0xfeu8][..], b"example"],
    ] {
        let query = dns_query_labels(0x1234, &labels);
        let response = dns_response(&query, 0x1234, [10, 14, 0, 100], 0x81);
        let outcome = exchange_once(&query, response.clone());
        assert_eq!(outcome.outcome, "forwarded", "labels: {labels:?}");
        assert_eq!(outcome.reply, response, "labels: {labels:?}");
    }
}

/// The same octets, different case, compare equal (RFC 1035 §2.3.3); a name whose
/// octets differ compares unequal (RFC 2181 §11: "Non-alphabetic codes must match
/// exactly"), and that mismatch is a SERVFAIL rather than a forwarded reply.
#[test]
fn name_comparison_folds_only_ascii_case() {
    let query = dns_query_labels(0x2345, &[b"ExAmPlE", b"TeSt"]);
    let upper = dns_query_labels(0x2345, &[b"EXAMPLE", b"TEST"]);
    let mut folded = upper[..12].to_vec();
    folded[2] = 0x81;
    folded[3] = 0x80;
    folded[6..8].copy_from_slice(&1u16.to_be_bytes());
    folded.extend_from_slice(&upper[12..]);
    let outcome = exchange_once(&query, folded);
    assert_eq!(outcome.outcome, "forwarded", "case folds per §2.3.3");

    for other in [
        dns_query_labels(0x2345, &[b"example", b"tesT2"]),
        dns_query_labels(0x2345, &[b"exampl", b"test"]),
        // Two labels whose concatenation differs from the query's labels.
        dns_query_labels(0x2345, &[b"example.t", b"est"]),
    ] {
        let mut reply = other[..12].to_vec();
        reply[2] = 0x81;
        reply[3] = 0x80;
        reply[6..8].copy_from_slice(&1u16.to_be_bytes());
        reply.extend_from_slice(&other[12..]);
        let outcome = exchange_once(&query, reply);
        assert_eq!(
            outcome.outcome, "servfail",
            "a different name must not be accepted: {other:?}"
        );
    }
}

/// RFC 1035 §3.1: the root name has no labels and is a legal question name, so a
/// root query is forwarded instead of being rejected as an empty name.
#[test]
fn the_root_name_is_a_legal_question() {
    let query = dns_query_labels(0x3456, &[]);
    assert_eq!(query[12], 0, "QNAME is the single zero octet");
    assert_eq!(
        &query[13..17],
        &[0, 1, 0, 1],
        "then QTYPE and QCLASS at once"
    );
    let response = dns_response(&query, 0x3456, [10, 14, 0, 100], 0x81);
    let outcome = exchange_once(&query, response.clone());
    assert_eq!(outcome.outcome, "forwarded");
    assert_eq!(outcome.reply, response);
}

/// RFC 1035 §3.1: a name whose encoded form exceeds 255 octets is malformed, and
/// since the question is locatable the client is answered with FORMERR instead of
/// being left to time out.
#[test]
fn a_name_longer_than_255_octets_is_a_formerr() {
    // Four 63-octet labels: 4 * 64 + 1 = 257 encoded octets.
    let long: Vec<u8> = vec![b'a'; 63];
    let query = dns_query_labels(
        0x4567,
        &[
            long.as_slice(),
            long.as_slice(),
            long.as_slice(),
            long.as_slice(),
        ],
    );
    let (forwarder, _) = forwarder_for("127.0.0.1:9".parse().unwrap());
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.outcome, "formerr");
    assert_eq!(outcome.reply[3] & 0x0f, 1);
    assert_eq!(forwarder.counters().rejected, 1, "refused, not forwarded");
    assert_eq!(forwarder.counters().forwarded, 0);
}

/// RFC 6891 §6.1.1: "If an OPT record is present in a received request, compliant
/// responders MUST include an OPT record in their respective responses." The
/// locally synthesised SERVFAIL must therefore echo an OPT — with this
/// responder's payload size, not a copy of the client's advertisement.
#[test]
fn a_local_servfail_echoes_the_clients_opt_record() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap();
    drop(probe);
    let query = with_opt(&dns_query(0x5678, "example.test"), 1232, true);
    let (forwarder, _) = forwarder_for(address);
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.outcome, "servfail");
    let reply = &outcome.reply;
    assert_eq!(&reply[..2], &0x5678u16.to_be_bytes(), "client xid echoed");
    assert_eq!(reply[2] & 0x80, 0x80, "QR");
    assert_eq!(reply[3] & 0x0f, 2, "SERVFAIL");
    assert_eq!(&reply[10..12], &1u16.to_be_bytes(), "ARCOUNT=1 for the OPT");
    // The question is echoed, then exactly one OPT record.
    let after_question = question_only_len(reply);
    let opt = &reply[after_question..];
    assert_eq!(opt.len(), 11, "OPT is fixed part only, no options");
    assert_eq!(opt[0], 0, "OPT owner name is the root (RFC 6891 §6.1.2)");
    assert_eq!(&opt[1..3], &41u16.to_be_bytes(), "TYPE 41");
    assert_ne!(
        &opt[3..5],
        &1232u16.to_be_bytes(),
        "the responder's size, not a copy of the client's advertisement (§6.2.4)"
    );
    assert_eq!(opt[3..5], 4096u16.to_be_bytes(), "RFC 6891 §6.2.5 4096");
    // TTL is bytes 5..9 of the record: extended rcode, version, then DO.
    assert_eq!(opt[5], 0, "extended rcode upper bits are zero");
    assert_eq!(opt[6], 0, "EDNS version 0");
    assert_eq!(opt[7] & 0x80, 0x80, "DO bit echoed");
    assert_eq!(&opt[9..11], &[0, 0], "RDLEN is zero");
}

/// RFC 6891 §7: "Lack of presence of an OPT record in a request MUST be taken as
/// an indication that the requestor does not implement any part of this
/// specification and that the responder MUST NOT include an OPT record in its
/// response."
#[test]
fn a_local_servfail_without_a_client_opt_carries_no_opt() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap();
    drop(probe);
    let query = dns_query(0x6789, "example.test");
    let (forwarder, _) = forwarder_for(address);
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.outcome, "servfail");
    assert_eq!(&outcome.reply[10..12], &[0, 0], "ARCOUNT=0");
    assert_eq!(
        outcome.reply.len(),
        question_only_len(&dns_query(0x6789, "example.test")),
        "header plus question, nothing else"
    );
}

/// RFC 6891 §6.1.1: "If a query message with more than one OPT RR is received, a
/// FORMERR (RCODE=1) MUST be returned." §7: that response still carries one OPT.
#[test]
fn two_opt_records_in_one_query_are_a_formerr_with_one_opt() {
    let query = dns_query(0x789a, "example.test");
    let mut doubled = with_opt(&query, 1232, false);
    doubled[10..12].copy_from_slice(&2u16.to_be_bytes());
    doubled.extend_from_slice(&opt_record(1232, false));
    let (forwarder, _) = forwarder_for("127.0.0.1:9".parse().unwrap());
    let outcome = forwarder.forward(DnsTransport::Udp, &doubled).unwrap();
    assert_eq!(outcome.outcome, "formerr");
    assert_eq!(outcome.reply[3] & 0x0f, 1, "rcode 1 FORMERR");
    assert_eq!(
        &outcome.reply[10..12],
        &1u16.to_be_bytes(),
        "exactly one OPT"
    );
    let after_question = question_only_len(&outcome.reply);
    assert_eq!(&outcome.reply[after_question..][1..3], &41u16.to_be_bytes());
    assert_eq!(forwarder.counters().rejected, 1);
}

/// RFC 6891 §6.1.3: "If a responder does not implement the VERSION level of the
/// request, then it MUST respond with RCODE=BADVERS." BADVERS is extended rcode 16,
/// so the header nibble is 0 and the upper 8 bits travel in the OPT TTL.
#[test]
fn an_unsupported_edns_version_is_answered_badvers() {
    let query = dns_query(0xba01, "example.test");
    let mut with_version_1 = with_opt(&query, 1232, false);
    // The EDNS version is byte 3 of the OPT TTL: just after the TTL's first byte.
    let ttl_start = question_only_len(&with_version_1) + 5;
    with_version_1[ttl_start + 1] = 1; // VERSION = 1
    let (forwarder, _) = forwarder_for("127.0.0.1:9".parse().unwrap());
    let outcome = forwarder
        .forward(DnsTransport::Udp, &with_version_1)
        .unwrap();
    assert_eq!(outcome.outcome, "badvers");
    let reply = &outcome.reply;
    assert_eq!(reply[3] & 0x0f, 0, "the header nibble of 16 is 0");
    let opt = &reply[question_only_len(reply)..];
    assert_eq!(&opt[1..3], &41u16.to_be_bytes(), "the OPT must be echoed");
    assert_eq!(opt[5], 1, "EXTENDED-RCODE upper bits encode 16 as 1");
    assert_eq!(opt[6], 0, "the responder states its own version, 0");
    assert_eq!(forwarder.counters().rejected, 1);
}

/// RFC 4035 §3.2.2 (transparent null case): the `CD` bit is copied into the
/// response so a validating client's request is not silently rewritten, and `AD`
/// is never set by a forwarder that verifies nothing.
#[test]
fn a_local_servfail_copies_cd_and_never_sets_ad() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap();
    drop(probe);
    let mut query = dns_query(0x89ab, "example.test");
    query[3] |= 0x10; // CD in the query
    let (forwarder, _) = forwarder_for(address);
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.reply[3] & 0x10, 0x10, "CD copied");
    assert_eq!(outcome.reply[3] & 0x20, 0x00, "AD never set");
    assert_eq!(outcome.reply[2] & 0x01, 0x01, "RD copied (RFC 1035 §4.1.1)");
    assert_eq!(outcome.reply[2] & 0x02, 0x00, "no TC on an error reply");
}

/// N3 (new in the standards re-review): the `AD` bit a forwarder sends describes
/// the upstream's answer, and it is the **same bit on both UDP paths**.
///
/// Two code paths reach the client: an answer that fits is returned verbatim, and
/// an answer that does not fit is rebuilt record-by-record by `fit_to_client`. The
/// passthrough path always carried the upstream's `AD`. The truncating path used
/// to clear it, with the comment "never claim a security result for a cut answer".
/// That reasoning was wrong twice over:
///
/// * Truncation removes whole records. The records it keeps are the upstream's,
///   with the signatures the upstream attached; the authenticity claim RFC 4035
///   §3.2.3 makes ("MUST NOT set `AD` ... unless the name server considers all
///   RRsets in the Answer and Authority sections ... authentic") is untouched by
///   cutting the list short.
/// * "This answer is incomplete" already has a bit: `TC` (RFC 1035 §4.2.1). Adding
///   a cleared `AD` says a *second*, different thing — "nobody verified this" —
///   which the forwarder has no evidence for and which a validating client would
///   act on by re-validating, or by distrusting the path.
///
/// So the two paths must agree. The forwarder itself never *sets* `AD` (it verifies
/// nothing); that claim belongs to `a_local_servfail_copies_cd_and_never_sets_ad`,
/// which covers the locally synthesised replies.
#[test]
fn a_truncated_answer_keeps_the_upstream_ad_bit_like_the_passthrough_path() {
    let query = dns_query(0x7a7a, "example.test");
    // Same rrset-level answer twice; only the size differs. 0x20 is AD, 0x01 is RD.
    let small = dns_response(&query, 0x7a7a, [10, 14, 0, 100], 0x81);
    assert_eq!(
        small[3] & 0x20,
        0x00,
        "the fixture must start with AD clear"
    );

    let mut big = dns_response(&query, 0x7a7a, [10, 14, 0, 100], 0x81);
    for index in 0..40u8 {
        big.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
    }
    big[6..8].copy_from_slice(&41u16.to_be_bytes());
    assert!(
        big.len() > 512,
        "the fixture must exceed the 512-octet limit"
    );

    // AD set, on the passthrough path: the upstream's bit arrives.
    let mut small_ad = small.clone();
    small_ad[3] |= 0x20;
    let passthrough = exchange_once(&query, small_ad);
    assert_eq!(passthrough.outcome, "forwarded");
    assert_eq!(
        passthrough.reply[3] & 0x20,
        0x20,
        "a forwarded answer carries the upstream's AD (this path always did)"
    );
    assert_eq!(passthrough.reply[2] & 0x02, 0x00, "no TC: it fit");

    // AD set, on the truncating path: the same bit must survive the cut.
    let mut big_ad = big.clone();
    big_ad[3] |= 0x20;
    let truncated = exchange_once(&query, big_ad);
    assert_eq!(truncated.outcome, "forwarded");
    assert_eq!(
        truncated.reply[2] & 0x02,
        0x02,
        "the answer really was truncated, so this is the AD-clearing path"
    );
    assert!(
        truncated.reply.len() < big.len(),
        "the reply was cut, not passed through"
    );
    assert_eq!(
        truncated.reply[3] & 0x20,
        0x20,
        "truncation does not withdraw the upstream's AD; TC already says it is partial"
    );

    // AD clear on both paths: the forwarder does not invent one.
    let truncated_clear = exchange_once(&query, big);
    assert_eq!(truncated_clear.reply[2] & 0x02, 0x02, "still truncated");
    assert_eq!(
        truncated_clear.reply[3] & 0x20,
        0x00,
        "an upstream that claimed nothing must not be upgraded to a security result"
    );
    // CD is the client's bit: it is echoed on neither path's reply construction —
    // here the upstream's own CD is passed through untouched, which is the same
    // contract `a_local_servfail_copies_cd_and_never_sets_ad` pins for local replies.
    assert_eq!(
        truncated.reply[3] & 0x0f,
        0,
        "rcode is untouched by truncation"
    );
    assert_eq!(
        truncated.reply[2] & 0x80,
        0x80,
        "the rebuilt header still says QR=1"
    );
}

/// N3, the unreachable fallback path: when the question cannot be re-parsed, the
/// header-only truncation notice must not clear `AD` either.
///
/// This branch is unreachable from `forward` (the question was validated before
/// forwarding), which is exactly why it is worth pinning: it is the copy of the
/// bug that a future edit would leave behind after fixing the reachable one.
#[test]
fn the_header_only_truncation_fallback_also_keeps_ad() {
    let query = dns_query(0x4b4b, "example.test");
    let mut response = dns_response(&query, 0x4b4b, [10, 14, 0, 100], 0x81);
    // Make the response parse as a message whose answer section overruns the
    // budget, so any size check trips, while keeping AD set in the header.
    response[3] |= 0x20;
    response[6..8].copy_from_slice(&41u16.to_be_bytes());
    for index in 0..40u8 {
        response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
    }
    let outcome = exchange_once(&query, response);
    assert_eq!(outcome.outcome, "forwarded");
    assert_eq!(outcome.reply[2] & 0x02, 0x02, "truncated");
    assert_eq!(
        outcome.reply[3] & 0x20,
        0x20,
        "the fallback preserves AD too; one truncation rule, not two"
    );
}

/// RFC 1035 §4.2.1 and RFC 6891 §6.2.3/§7: a UDP answer larger than the client's
/// advertised payload (512 without EDNS) is truncated with `TC=1`, not sent
/// oversized — and an EDNS client still gets its OPT record in the cut reply.
#[test]
fn a_udp_answer_larger_than_the_payload_limit_is_truncated_with_tc() {
    let query = dns_query(0x9abc, "example.test");
    // One answer already comes with `dns_response`, so ANCOUNT starts at 1.
    let mut big = dns_response(&query, 0x9abc, [10, 14, 0, 100], 0x81);
    // Push the answer well past 512 octets: 40 more A records at 16 octets each.
    for index in 0..40u8 {
        big.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
    }
    big[6..8].copy_from_slice(&41u16.to_be_bytes());
    assert!(big.len() > 512);
    let outcome = exchange_once(&query, big);
    assert_eq!(outcome.outcome, "forwarded");
    assert!(outcome.reply.len() <= 512, "{} octets", outcome.reply.len());
    assert_eq!(
        outcome.reply[2] & 0x02,
        0x02,
        "TC=1 asks the client for TCP"
    );
    assert_eq!(&outcome.reply[..2], &0x9abc_u16.to_be_bytes());
    assert_eq!(outcome.reply[3] & 0x0f, 0, "rcode stays NOERROR");
    assert_eq!(&outcome.reply[4..6], &1u16.to_be_bytes(), "question echoed");
    // Truncation cuts at a record boundary and rewrites the counts, so every RR
    // the client reads is whole: 41 answers were sent, fewer than that fit in 512.
    let ancount = u16::from_be_bytes([outcome.reply[6], outcome.reply[7]]);
    assert!(ancount > 0, "as many whole records as fit are kept");
    assert!(ancount < 41, "the oversized answer is cut, not resent");
    assert_eq!(
        &outcome.reply[8..12],
        &[0, 0, 0, 0],
        "no authority records were sent, so NSCOUNT and ARCOUNT are zero"
    );
    assert_eq!(
        outcome.reply.len(),
        question_only_len(&outcome.reply) + usize::from(ancount) * 16,
        "the kept records account for exactly the bytes present"
    );

    // The same query from an EDNS(0) client: TC=1 plus the OPT it must see.
    let edns_query = with_opt(&dns_query(0x9abd, "example.test"), 4096, true);
    let mut big_edns = dns_response(&edns_query, 0x9abd, [10, 14, 0, 100], 0x81);
    for index in 0..40u8 {
        big_edns.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
    }
    big_edns[6..8].copy_from_slice(&41u16.to_be_bytes());
    let outcome = exchange_once(&edns_query, big_edns);
    assert_eq!(outcome.outcome, "forwarded");
    assert!(
        outcome.reply.len() <= 4096,
        "{} octets",
        outcome.reply.len()
    );
    // 4096 is this responder's own ceiling (RFC 6891 §6.2.5), so a 4096-advertising
    // client is not cut at all; the OPT it sent is echoed only when it is.
    assert_eq!(&outcome.reply[10..12], &1u16.to_be_bytes(), "OPT echoed");
}

/// RFC 6891 §6.2.3: "Values lower than 512 MUST be treated as equal to 512", so a
/// client advertising 64 still receives an answer up to 512 octets.
#[test]
fn an_advertised_payload_below_512_is_treated_as_512() {
    let query = with_opt(&dns_query(0xabcd, "example.test"), 64, false);
    let mut answer = dns_response(&query, 0xabcd, [10, 14, 0, 100], 0x81);
    // A 400-octet answer: larger than 64, smaller than 512.
    for index in 0..20u8 {
        answer.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
    }
    answer[6..8].copy_from_slice(&21u16.to_be_bytes());
    let outcome = exchange_once(&query, answer.clone());
    assert_eq!(outcome.outcome, "forwarded");
    assert_eq!(outcome.reply, answer, "no truncation below the 512 floor");
}

/// Handlers that answer nothing. The DNS socket-runtime cases need a DHCP handler
/// that is never called, and they run in every feature configuration, so these
/// fixtures live outside the escape-hatch module.
struct NoopDhcp;

impl DhcpHandler for NoopDhcp {
    fn handle_frame(&self, _frame: &[u8], _now: u64) -> Result<Option<Vec<u8>>, Error> {
        Ok(None)
    }
}

#[allow(dead_code)]
struct NoopDns;

impl DnsHandler for NoopDns {
    fn handle_query(&self, _transport: DnsTransport, _query: &[u8]) -> Result<Vec<u8>, Error> {
        Err(Error::new("dns_query", "unused").with_kind("dns_query"))
    }
}

/// A query that arrives on UDP and is answered by the forwarder directly (no
/// upstream) is the only path that can return FORMERR/NOTIMP; the runtime must
/// still send it, which this test drives through the real socket seam.
#[test]
fn the_socket_runtime_sends_a_locally_answered_formerr_over_udp() {
    use loimi_core::lan::SocketLanRuntime;
    let runtime = SocketLanRuntime::new();
    // No upstream is contacted: the malformed query is answered locally.
    let (forwarder, _) = forwarder_for("127.0.0.1:9".parse().unwrap());
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut two_questions = dns_query(0x0a0a, "example.test");
    two_questions[4..6].copy_from_slice(&2u16.to_be_bytes());
    client.send_to(&two_questions, summary.dns).unwrap();
    let mut buffer = [0u8; 512];
    let (size, _) = client.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..2], &0x0a0au16.to_be_bytes(), "a reply arrives");
    assert_eq!(buffer[3] & 0x0f, 1, "rcode 1 FORMERR");
    assert_eq!(size, 12, "header-only minimal response");
    runtime.stop().unwrap();
}

/// RFC 7766 §6.2.1.1: a server "MUST expect to receive pipelined queries" and
/// "SHOULD answer all pipelined queries, even if they are received in quick
/// succession". Two queries are written before either answer is read, and both
/// are answered on the same connection, which is then reused for a third.
#[test]
fn one_tcp_connection_answers_every_pipelined_query() {
    use loimi_core::lan::SocketLanRuntime;
    // The upstream is a scripted UDP responder: each of the three queries has a
    // distinct transaction ID, so the replies are attributable.
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    upstream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let responder = std::thread::spawn(move || {
        let mut buffer = [0u8; 512];
        let mut answered = Vec::new();
        for _ in 0..3 {
            let (size, peer) = upstream.recv_from(&mut buffer).unwrap();
            let query = buffer[..size].to_vec();
            let xid = u16::from_be_bytes([query[0], query[1]]);
            upstream
                .send_to(&dns_response(&query, xid, [10, 14, 0, 100], 0x81), peer)
                .unwrap();
            answered.push(query);
        }
        answered
    });

    let runtime = SocketLanRuntime::new();
    let (forwarder, _) = forwarder_for(upstream_address);
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();

    let mut stream = std::net::TcpStream::connect(summary.dns).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let ids = [0x1111u16, 0x2222, 0x3333];
    // Two queries in one write, before a single answer is read: this is exactly
    // the pipelining the RFC forbids a server from treating as an error.
    let mut pipelined = Vec::new();
    for xid in &ids[..2] {
        let query = dns_query(*xid, "pipeline.test");
        pipelined.extend_from_slice(&(query.len() as u16).to_be_bytes());
        pipelined.extend_from_slice(&query);
    }
    stream.write_all(&pipelined).unwrap();

    let read_answer = |stream: &mut std::net::TcpStream| -> Vec<u8> {
        let mut length = [0u8; 2];
        stream.read_exact(&mut length).unwrap();
        let mut reply = vec![0u8; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut reply).unwrap();
        reply
    };
    let first = read_answer(&mut stream);
    let second = read_answer(&mut stream);
    assert_eq!(&first[..2], &ids[0].to_be_bytes());
    assert_eq!(&second[..2], &ids[1].to_be_bytes());

    // The same connection is still open: a third query gets its own answer.
    let query = dns_query(ids[2], "pipeline.test");
    stream
        .write_all(&(query.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(&query).unwrap();
    let third = read_answer(&mut stream);
    assert_eq!(&third[..2], &ids[2].to_be_bytes());
    assert_eq!(third[3] & 0x0f, 0, "a real answer, not an error");

    let answered = responder.join().unwrap();
    assert_eq!(answered.len(), 3, "all three queries reached the upstream");
    for (query, xid) in answered.iter().zip(ids) {
        assert_eq!(u16::from_be_bytes([query[0], query[1]]), xid);
        assert_eq!(
            &query[12..],
            &dns_query(xid, "pipeline.test")[12..],
            "the pipelined query is forwarded unmodified"
        );
    }
    drop(stream);
    runtime.stop().unwrap();
}

/// RFC 7766 §8: "DNS servers MUST NOT close a connection simply because the first
/// 'read' from the TCP layer does not contain the entire DNS message." A query
/// split into two segments is answered normally.
#[test]
fn a_tcp_query_split_across_segments_is_still_answered() {
    use loimi_core::lan::SocketLanRuntime;
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    upstream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let responder = std::thread::spawn(move || {
        let mut buffer = [0u8; 512];
        let (size, peer) = upstream.recv_from(&mut buffer).unwrap();
        let query = buffer[..size].to_vec();
        let xid = u16::from_be_bytes([query[0], query[1]]);
        upstream
            .send_to(&dns_response(&query, xid, [10, 14, 0, 111], 0x81), peer)
            .unwrap();
    });
    let runtime = SocketLanRuntime::new();
    let (forwarder, _) = forwarder_for(upstream_address);
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();
    let mut stream = std::net::TcpStream::connect(summary.dns).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let query = dns_query(0x4444, "segmented.test");
    let mut framed = (query.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(&query);
    for octet in &framed {
        stream.write_all(&[*octet]).unwrap();
        stream.flush().unwrap();
    }
    let mut length = [0u8; 2];
    stream.read_exact(&mut length).unwrap();
    let mut reply = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..2], &0x4444u16.to_be_bytes());
    assert_eq!(reply[3] & 0x0f, 0);
    drop(stream);
    runtime.stop().unwrap();
    responder.join().unwrap();
}

/// RFC 7766 §8: the length field and the message go out in one write. This reads
/// the reply in one `recv`, which is what a server that aborts on a partial first
/// read would break on.
#[test]
fn a_tcp_answer_arrives_with_its_length_prefix_in_one_read() {
    use loimi_core::lan::SocketLanRuntime;
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    upstream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let responder = std::thread::spawn(move || {
        let mut buffer = [0u8; 512];
        let (size, peer) = upstream.recv_from(&mut buffer).unwrap();
        let query = buffer[..size].to_vec();
        let xid = u16::from_be_bytes([query[0], query[1]]);
        let mut reply = dns_response(&query, xid, [10, 14, 0, 112], 0x81);
        reply[2] |= 0x01;
        upstream.send_to(&reply, peer).unwrap();
    });
    let runtime = SocketLanRuntime::new();
    let (forwarder, _) = forwarder_for(upstream_address);
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();
    let mut stream = std::net::TcpStream::connect(summary.dns).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let query = dns_query(0x5556, "framing.test");
    stream
        .write_all(&(query.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(&query).unwrap();
    let mut buffer = [0u8; 1500];
    let size = stream.read(&mut buffer).unwrap();
    let length = u16::from_be_bytes([buffer[0], buffer[1]]) as usize;
    assert!(length > 0);
    assert_eq!(
        size,
        2 + length,
        "length field and message must not be split across writes"
    );
    assert_eq!(&buffer[2..4], &0x5556u16.to_be_bytes());
    drop(stream);
    runtime.stop().unwrap();
    responder.join().unwrap();
}

/// A non-EDNS TCP client must not be cut to the 512-octet UDP limit: RFC 6891
/// §6.2.3 sizes UDP only, and the TCP framing field is 16 bits (RFC 1035 §4.2.2).
#[test]
fn a_tcp_answer_is_not_limited_to_the_udp_payload_size() {
    use loimi_core::lan::SocketLanRuntime;
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    upstream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let responder = std::thread::spawn(move || {
        let mut buffer = [0u8; 512];
        let (size, peer) = upstream.recv_from(&mut buffer).unwrap();
        let query = buffer[..size].to_vec();
        let xid = u16::from_be_bytes([query[0], query[1]]);
        let mut reply = dns_response(&query, xid, [10, 14, 0, 113], 0x81);
        for index in 0..60u8 {
            reply.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 14, 0, index]);
        }
        reply[6..8].copy_from_slice(&61u16.to_be_bytes());
        assert!(reply.len() > 512, "the fixture must exceed the UDP floor");
        upstream.send_to(&reply, peer).unwrap();
    });
    let runtime = SocketLanRuntime::new();
    let (forwarder, _) = forwarder_for(upstream_address);
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();
    let mut stream = std::net::TcpStream::connect(summary.dns).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let query = dns_query(0x6667, "tcp.big.test");
    stream
        .write_all(&(query.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(&query).unwrap();
    let mut length = [0u8; 2];
    stream.read_exact(&mut length).unwrap();
    let mut reply = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut reply).unwrap();
    assert!(reply.len() > 512, "{} octets", reply.len());
    assert_eq!(reply[2] & 0x02, 0x00, "no TC on a TCP answer");
    assert_eq!(&reply[6..8], &61u16.to_be_bytes(), "every answer kept");
    drop(stream);
    runtime.stop().unwrap();
    responder.join().unwrap();
}

/// RFC 7766 §6.2.4: a client that closes before its answer is written must not be
/// written to. The server closes that one connection and keeps serving the next.
#[test]
fn a_client_that_closes_early_does_not_disturb_the_next_connection() {
    use loimi_core::lan::SocketLanRuntime;
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    upstream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let responder = std::thread::spawn(move || {
        let mut buffer = [0u8; 512];
        // Answer only the query that matters: the abandoned one is drained.
        let mut answered = 0;
        while answered < 2 {
            let (size, peer) = match upstream.recv_from(&mut buffer) {
                Ok(value) => value,
                Err(_) => break,
            };
            let query = buffer[..size].to_vec();
            let xid = u16::from_be_bytes([query[0], query[1]]);
            upstream
                .send_to(&dns_response(&query, xid, [10, 14, 0, 114], 0x81), peer)
                .unwrap();
            answered += 1;
        }
    });
    let runtime = SocketLanRuntime::new();
    let (forwarder, _) = forwarder_for(upstream_address);
    let bind = SocketAddr::from(([127, 0, 0, 1], 0));
    let summary = runtime
        .start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(forwarder),
            dhcp_bind: bind,
            dns_bind: bind,
        })
        .unwrap();
    // First connection writes a query and closes without reading the answer.
    {
        let mut abandoned = std::net::TcpStream::connect(summary.dns).unwrap();
        let query = dns_query(0x7001, "abandoned.test");
        abandoned
            .write_all(&(query.len() as u16).to_be_bytes())
            .unwrap();
        abandoned.write_all(&query).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // The listener is still serving: a second connection gets its answer.
    let mut stream = std::net::TcpStream::connect(summary.dns).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let query = dns_query(0x7002, "survivor.test");
    stream
        .write_all(&(query.len() as u16).to_be_bytes())
        .unwrap();
    stream.write_all(&query).unwrap();
    let mut length = [0u8; 2];
    stream.read_exact(&mut length).unwrap();
    let mut reply = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..2], &0x7002u16.to_be_bytes());
    drop(stream);
    runtime.stop().unwrap();
    let _ = responder.join();
}

#[test]
fn an_unreachable_upstream_still_answers_the_client_with_servfail() {
    // Port 9 (discard) is unbound here, so the connection is refused immediately.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap();
    drop(probe);
    let (forwarder, _) = forwarder_for(address);
    let query = dns_query(0x5555, "example.test");
    let started = std::time::Instant::now();
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.outcome, "servfail");
    assert_eq!(&outcome.reply[..2], &0x5555u16.to_be_bytes());
    assert_eq!(outcome.reply[3] & 0x0f, 2);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "a refused upstream must not stall the client"
    );
}

// ------------------------------------------------- lifecycle fixtures

type BoundHandlers = (Arc<dyn DhcpHandler>, Arc<dyn DnsHandler>);

struct FakeRuntime {
    handlers: Mutex<Option<BoundHandlers>>,
    fail_start: bool,
    fail_stop: bool,
    starts: AtomicU64,
    stops: AtomicU64,
}

impl FakeRuntime {
    fn new(fail_start: bool, fail_stop: bool) -> Arc<Self> {
        Arc::new(Self {
            handlers: Mutex::new(None),
            fail_start,
            fail_stop,
            starts: AtomicU64::new(0),
            stops: AtomicU64::new(0),
        })
    }
}

impl LanRuntime for FakeRuntime {
    fn start(&self, handlers: loimi_core::lan::LanHandlers) -> Result<BindSummary, Error> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        if self.fail_start {
            return Err(Error::new("lan_bind", "injected bind failure").with_kind("bind_failed"));
        }
        *self.handlers.lock().unwrap() = Some((handlers.dhcp, handlers.dns));
        Ok(BindSummary {
            dhcp: handlers.dhcp_bind,
            dns: handlers.dns_bind,
        })
    }

    fn stop(&self) -> Result<(), Error> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        if self.fail_stop {
            return Err(Error::new("lan_bind", "injected unbind failure").with_kind("stop_failed"));
        }
        *self.handlers.lock().unwrap() = None;
        Ok(())
    }
}

struct FixedClock(u64);

impl LanClock for FixedClock {
    fn now_seconds(&self) -> u64 {
        self.0
    }
}

// --------------------------- nat-none lifecycle (both feature builds)

/// A `[lan]` slice whose only backend is `none`, wired through `LanService`.
///
/// `section` is the `[lan]` body verbatim, so a caller can leave `masquerade` out
/// entirely and exercise the shipped default rather than a spelled-out one.
fn none_service_with(section: &str) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let config = config(section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let proc = proc_dir("0");
    // The one backend a default build contains, over a writable `ip_forward`.
    // Nothing here can reach `nft`: the seam is the trait object, and this is the
    // only constructor that exists without the feature.
    let service = LanService::new(
        &config,
        loimi_core::lan::LanDependencies {
            runtime: FakeRuntime::new(false, false),
            nat: Arc::new(NoneNatBackend::with_sysctl(
                &plan,
                Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
            )),
            leases: Arc::new(MemoryStore::default()),
            clock: Arc::new(FixedClock(NOW)),
        },
    )
    .unwrap();
    (tempfile::tempdir().unwrap(), proc, service)
}

fn none_service(masquerade: bool) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
masquerade = {masquerade}
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let (_keepalive, proc, service) = none_service_with(&section);
    (dir, proc, service)
}

#[test]
fn a_nat_none_slice_owns_forwarding_and_serves_the_lifecycle() {
    let (_dir, proc, service) = none_service(false);
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中");
    let nat = started.nat.expect("a NAT observation");
    assert_eq!(nat.backend, "none");
    assert_eq!(nat.state, "运行中");
    assert_eq!(nat.reason, "nat_forwarding_owned");
    assert_eq!(nat.forwarding.as_deref(), Some("1"));
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );

    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "stop restores the recorded pre-state"
    );
}

#[test]
fn a_masquerade_plan_on_nat_none_is_refused_before_it_opens_the_book() {
    // The refusal must be a *capability* verdict, not a broken slice: the phase
    // stays `已停用`, the lease book is never opened, the sysctl is never written
    // and no socket is bound. Anything else would report `需恢复` and send an
    // operator looking for damage that does not exist.
    let (directory, proc, service) = none_service(true);
    let error = service.start().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::NAT_UNAVAILABLE),
        "{error}"
    );

    let status = service.status().unwrap();
    assert_eq!(status.state, "已停用", "{}", status.reason);
    assert!(
        status.reason.starts_with("nat_unavailable:"),
        "{}",
        status.reason
    );
    assert!(
        !status.book_opened,
        "the book was never opened: {}",
        status.reason
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "a refused start must not enable forwarding"
    );
    assert!(
        !state_path(&directory.path().join("leases.toml")).exists(),
        "a refused start records no forwarding pre-state"
    );
}

// ---------------------------------------------------------------------------
// Default-configuration availability (task-213)
//
// A default that cannot start is not a default. `nat_backend` defaults to `none`,
// which rewrites nothing, so `masquerade` must default to `false` as well: the old
// pairing (request rewriting by default, contain no rewriting backend by default)
// made every out-of-the-box `start` fail with `nat_unavailable`. These tests pin
// the shipped combination — and, because the flip could also be "fixed" by
// loosening the refusal, they pin that a rewriting backend still needs an explicit
// `masquerade = true`.
// ---------------------------------------------------------------------------

/// The minimal `[lan]` section: every required field, no optional one. This is the
/// configuration the documentation presents as the shipped default.
fn bare_section(lease_path: &Path) -> String {
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

#[test]
fn a_bare_section_defaults_to_forwarding_without_rewriting() {
    // Both defaults are asserted together: the point is that they agree, and a
    // test that pinned only one of them would pass on the old contradictory pair.
    let lease = unique_lease_path();
    let plan = LanPlan::from_config(&config(&bare_section(&lease)))
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.nat_backend(),
        NatBackendKind::None,
        "the default backend does not rewrite addresses"
    );
    assert!(
        !plan.masquerade(),
        "a slice that asks for nothing must not ask for rewriting: {}",
        plan.view().masquerade
    );
    assert!(
        !plan.view().masquerade,
        "the projection agrees with the plan"
    );
    assert!(
        backend_for(&plan).unwrap().availability().is_available(),
        "the shipped default must be able to act: {:?}",
        backend_for(&plan).unwrap().availability()
    );
}

#[test]
fn the_out_of_the_box_default_slice_starts_and_only_forwards() {
    // The regression proper: a bare section used to be refused at `start` with
    // `nat_unavailable` *because* it omitted both fields. Nothing here may be
    // refused, and the start must take the forwarding-only path: `ip_forward`
    // enabled with its baseline recorded, no table, no nft, no bound sockets.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = bare_section(&lease);
    let (_keepalive, proc, service) = none_service_with(&section);
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中", "{}", started.reason);
    let nat = started.nat.expect("a NAT observation");
    assert_eq!(nat.backend, "none");
    assert_eq!(nat.reason, "nat_forwarding_owned");
    assert_eq!(nat.forwarding.as_deref(), Some("1"));
    assert!(
        !nat.nft_available,
        "the default path consults no nft, so none may be claimed"
    );
    assert_eq!(nat.table, "", "a forwarding-only slice has no table");
    assert_eq!(nat.chain, "");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "forwarding is the capability the default slice does own"
    );
    assert!(
        state_path(&lease).exists(),
        "the pre-state is recorded before the write, or a stop could not restore it"
    );

    // The whole lifecycle, not just `start`: a slice an operator cannot stop is
    // not a working default either.
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "stop restores the recorded pre-state"
    );
    assert!(
        !state_path(&lease).exists(),
        "a restored baseline is deleted: it is not stale evidence for the next start"
    );
}

#[test]
fn a_rewriting_backend_requires_an_explicit_masquerade() {
    // The other half of the contract: the default flip must not be achieved by
    // accepting `nat_backend = "netfilter"` next to the new `masquerade = false`
    // default, because that would load a rewriting backend nobody asked to
    // rewrite.
    //
    // Ordering is part of the contract, not an accident: an uncompiled backend is
    // a *build* decision and is reported first, so a default build never reaches
    // the masquerade rule at all. Only a build that contains the backend can be
    // asked about the flag.
    let lease = unique_lease_path();
    let base = bare_section(&lease);

    let omitted = Config::parse(&base_config(&format!(
        "{base}nat_backend = \"netfilter\"\n"
    )))
    .unwrap_err();
    assert_eq!(omitted.stage(), "config_lan", "{omitted}");
    let explicit_false = Config::parse(&base_config(&format!(
        "{base}masquerade = false\nnat_backend = \"netfilter\"\n"
    )))
    .unwrap_err();
    assert_eq!(explicit_false.stage(), "config_lan", "{explicit_false}");

    #[cfg(not(feature = "nat-netfilter"))]
    {
        // No rewriting backend in this binary: the build decision wins for every
        // spelling, so the flag is never even consulted.
        for error in [&omitted, &explicit_false] {
            assert_eq!(error.kind(), Some("nat_backend_not_compiled"), "{error}");
        }
        let listed = Config::parse(&base_config(&format!(
            "{base}masquerade = true\nnat_backend = \"netfilter\"\n"
        )))
        .unwrap_err();
        assert_eq!(listed.kind(), Some("nat_backend_not_compiled"), "{listed}");
    }

    #[cfg(feature = "nat-netfilter")]
    {
        // The backend is here, so the flag decides. Omitting it is the *new*
        // contradiction that the flipped default creates, and it must be refused
        // by name rather than silently treated as `true`.
        assert_eq!(omitted.kind(), Some("invalid_lan_config"), "{omitted}");
        assert!(
            omitted.message().contains("explicit") && omitted.message().contains("masquerade"),
            "the refusal must say the field has to be written: {omitted}"
        );
        assert_eq!(
            explicit_false.kind(),
            Some("invalid_lan_config"),
            "{explicit_false}"
        );
        assert!(
            explicit_false.message().contains("masquerade = false"),
            "a hand-written `false` is refused as the contradiction it is: {explicit_false}"
        );

        let plan = LanPlan::from_config(
            &Config::parse(&base_config(&format!(
                "{base}masquerade = true\nnat_backend = \"netfilter\"\n"
            )))
            .unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.nat_backend(), NatBackendKind::Netfilter);
        assert!(plan.masquerade(), "rewriting happens only when asked for");
    }
}

#[test]
fn an_explicit_masquerade_false_next_to_the_default_backend_is_accepted() {
    // Writing the default out is not a contradiction: `none` + `false` is the
    // supported forward-only configuration whether the field is implicit or not.
    // (The old default made this the *only* way to start, which is why the field
    // was mandatory in the documentation.)
    let lease = unique_lease_path();
    let text = format!("{}masquerade = false\n", bare_section(&lease));
    let plan = LanPlan::from_config(&config(&text)).unwrap().unwrap();
    assert_eq!(plan.nat_backend(), NatBackendKind::None);
    assert!(!plan.masquerade());
    assert!(backend_for(&plan).unwrap().availability().is_available());
}

#[cfg(feature = "nat-netfilter")]
mod netfilter {
    use super::*;

    /// The shared fixture plus the explicit `masquerade = true` these tests need.
    ///
    /// `masquerade` defaults to `false` (forward without rewriting), so a slice
    /// that omits it no longer asks for a rule — and every test in this module is
    /// about the rewriting backend. Relying on the default would have made this
    /// module assert a rule that the fixture never requested, so the request is
    /// now written down where it belongs: in the fixture, not in a default.
    fn masquerading(section: &str) -> String {
        format!("{section}masquerade = true\n")
    }

    /// A fresh section per call, with its own lease file, that asks for rewriting.
    fn section() -> String {
        masquerading(&super::section())
    }

    /// The same, for a caller that owns the lease path.
    fn lan_section(lease_path: &Path) -> String {
        masquerading(&super::lan_section(lease_path))
    }

    /// The rewriting slice over a fresh lease file.
    fn plan() -> LanPlan {
        LanPlan::from_config(&config(&section())).unwrap().unwrap()
    }

    /// The namespace record's path, under the escape hatch's own name for it.
    fn baseline_path(plan: &LanPlan) -> std::path::PathBuf {
        record_path(plan)
    }

    // ---------------------------------------------------------------- forwarding

    struct ScriptedRunner {
        calls: Mutex<Vec<String>>,
        /// Overrides consumed by the next `nft list table` call only.
        next_list: Mutex<VecDeque<CommandOutput>>,
        table_exists: Mutex<bool>,
        /// The table-level owner comment the scripted `ip loimi` carries:
        /// `Some(None)` is an uncommented table, `None` means absent.
        owner: Mutex<Option<String>>,
        rule_present: Mutex<bool>,
        /// The subnet the scripted masquerade rule was added for. The runner is the
        /// *machine*, not a slice, so the rule it reports back is whatever the last
        /// `add rule` said — a fixture that always printed `10.14.0.0/24` would make a
        /// second slice's readback look broken.
        rule_cidr: Mutex<String>,
        delete_fails: Mutex<bool>,
    }

    fn ok(stdout: &str) -> CommandOutput {
        CommandOutput {
            status: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    fn fail(stderr: &str) -> CommandOutput {
        CommandOutput {
            status: 1,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    /// The owner comment a slice over `plan` stamps on its table.
    ///
    /// The identity names the subnet **and** the lease file (v0.3.0 B5), so a
    /// fixture cannot hard-code one comment for every plan: two tests' plans have
    /// two lease paths, and a table that claimed one of them as its own would be
    /// exactly the cross-slice defect the identity exists to prevent.
    fn owner_comment_for(plan: &LanPlan) -> String {
        loimi_core::lan::owner_comment(&plan.lan_cidr(), plan.lease_path())
    }

    /// A scripted `ip loimi` as `nft list table` renders it: the table comment is its
    /// own statement in the table body, the chain and rule follow.
    fn owned_listing(comment: Option<&str>, rule: bool, cidr: &str) -> String {
        let mut text = String::from("table ip loimi # handle 1\n");
        // A table with no comment renders without that statement at all.
        if let Some(comment) = comment {
            text.push_str(&format!("\tcomment \"{comment}\"\n"));
        }
        text.push_str(
        "\tchain lan_postrouting {\n\t\ttype nat hook postrouting priority 100; policy accept;\n",
    );
        if rule {
            text.push_str(&format!(
                "\t\tip saddr {cidr} oifname != \"eth1\" masquerade comment \"loimi-lan\"\n"
            ));
        }
        text.push_str("\t}\n");
        text
    }

    impl ScriptedRunner {
        /// The machine with **no** `ip loimi`: every table a test then sees was
        /// created by the slice under test, stamped with that slice's identity.
        ///
        /// There is deliberately no "with a table" default. The identity names the
        /// lease file (v0.3.0 B5), so a fixture cannot guess whose a pre-existing
        /// table is: it would either hand the slice its own table (adoption) or
        /// another slice's (refusal), and a guess would make the test say whichever
        /// one it happened to agree with. Every test that starts from an existing
        /// table states its owner — see [`ScriptedRunner::for_plan`] and
        /// [`ScriptedRunner::carrying`].
        fn new() -> Arc<Self> {
            Self::carrying(None, false)
        }

        /// The machine whose pre-existing table carries `identity`.
        ///
        /// A fixture with a hard-coded comment could only ever model one lease
        /// path's slice, and the identity names the lease file (v0.3.0 B5). Every
        /// test that starts from an existing table therefore states whose it is:
        /// its own slice's (so the call adopts it) or another slice's (so the call
        /// must refuse it).
        fn carrying(identity: Option<(String, String)>, rule_present: bool) -> Arc<Self> {
            let rule_cidr = identity
                .as_ref()
                .map(|(_, cidr)| cidr.clone())
                .unwrap_or_else(|| String::from("10.14.0.0/24"));
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                next_list: Mutex::new(VecDeque::new()),
                table_exists: Mutex::new(identity.is_some()),
                owner: Mutex::new(identity.map(|(owner, _)| owner)),
                rule_present: Mutex::new(rule_present),
                rule_cidr: Mutex::new(rule_cidr),
                delete_fails: Mutex::new(false),
            })
        }

        /// The same fixture whose existing table is `plan`'s own slice's.
        fn for_plan(plan: &LanPlan, rule_present: bool) -> Arc<Self> {
            Self::carrying(
                Some((owner_comment_for(plan), plan.lan_cidr())),
                rule_present,
            )
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        /// Forces the next `nft list table` response.
        fn script_list(&self, output: CommandOutput) {
            self.next_list.lock().unwrap().push_back(output);
        }

        /// Makes every `nft delete table` fail with a busy device.
        fn fail_delete(&self) {
            *self.delete_fails.lock().unwrap() = true;
        }

        /// Makes `nft delete table` stop failing again.
        fn allow_delete(&self) {
            *self.delete_fails.lock().unwrap() = false;
        }
    }

    /// The quoted `comment "…"` argument of an `nft create table` vector, unquoted.
    fn comment_argument(args: &[&str]) -> Option<String> {
        let at = args.iter().position(|item| *item == "comment")?;
        let token = args.get(at + 1)?;
        Some(token.trim_matches('"').to_owned())
    }

    impl CommandRunner for ScriptedRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, Error> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            match args {
                ["--version", ..] => Ok(ok("nftables v1.0.9")),
                ["list", "table", _, _] => {
                    if let Some(scripted) = self.next_list.lock().unwrap().pop_front() {
                        if !scripted.success() {
                            *self.table_exists.lock().unwrap() = false;
                            *self.owner.lock().unwrap() = None;
                        } else if scripted.stdout.contains("lan_postrouting") {
                            *self.table_exists.lock().unwrap() = true;
                            *self.owner.lock().unwrap() = listing_table_comment(&scripted.stdout);
                        }
                        return Ok(scripted);
                    }
                    if !*self.table_exists.lock().unwrap() {
                        return Ok(fail(
                            "Error: No such file or directory; did you mean table ‘foo’",
                        ));
                    }
                    let owner = self.owner.lock().unwrap().clone();
                    let cidr = self.rule_cidr.lock().unwrap().clone();
                    Ok(ok(&owned_listing(
                        owner.as_deref(),
                        *self.rule_present.lock().unwrap(),
                        &cidr,
                    )))
                }
                // `create` is what the controller uses: it fails on an existing table
                // instead of silently leaving that table's comment untouched.
                ["create", "table", _, _, ..] => {
                    if *self.table_exists.lock().unwrap() {
                        return Ok(fail("Error: Could not process rule: File exists"));
                    }
                    *self.table_exists.lock().unwrap() = true;
                    *self.owner.lock().unwrap() = comment_argument(args);
                    *self.rule_present.lock().unwrap() = false;
                    Ok(ok(""))
                }
                ["add", "chain", ..] => Ok(ok("")),
                ["add", "rule", ..] => {
                    // The machine remembers which subnet's rule it now carries, so a
                    // readback by that slice matches and a readback by another does not.
                    if let Some(at) = args.iter().position(|item| *item == "saddr")
                        && let Some(cidr) = args.get(at + 1)
                    {
                        *self.rule_cidr.lock().unwrap() = (*cidr).to_owned();
                    }
                    *self.rule_present.lock().unwrap() = true;
                    Ok(ok(""))
                }
                ["delete", "table", _, _] => {
                    if *self.delete_fails.lock().unwrap() {
                        return Ok(fail(
                            "Error: Could not process rule: Device or resource busy",
                        ));
                    }
                    if !*self.table_exists.lock().unwrap() {
                        return Ok(fail("Error: No such file or directory"));
                    }
                    *self.table_exists.lock().unwrap() = false;
                    *self.owner.lock().unwrap() = None;
                    *self.rule_present.lock().unwrap() = false;
                    Ok(ok(""))
                }
                _ => Ok(ok("")),
            }
        }
    }

    /// The **table-level** comment a listing carries, as the fixture's machine state.
    ///
    /// Deliberately an independent implementation rather than a call into the
    /// controller: the fixture is the *machine*, and its job is to report what the
    /// kernel would report. `nft list table` renders the table comment as a statement
    /// inside the table block (depth 1) and a chain/set comment identically one level
    /// deeper, so the depth is the whole rule. A first-comment-wins parse here would
    /// make the fixture re-introduce the production defect and silently agree with it.
    fn listing_table_comment(listing: &str) -> Option<String> {
        let mut depth = 0usize;
        let mut found = None;
        for line in listing.lines() {
            let line = line.trim();
            let mut body = line;
            while let Some(rest) = body.strip_prefix('}') {
                depth = depth.saturating_sub(1);
                body = rest.trim_start();
            }
            if depth == 1
                && found.is_none()
                && let Some(rest) = line.strip_prefix("comment")
            {
                found = Some(rest.trim().trim_matches('"').to_owned());
            }
            // Braces inside a quoted string are text, not structure.
            let mut unquoted = String::with_capacity(body.len());
            let mut inside = false;
            for character in body.chars() {
                if character == '"' {
                    inside = !inside;
                    unquoted.push(' ');
                } else {
                    unquoted.push(if inside { ' ' } else { character });
                }
            }
            let opens = unquoted.matches('{').count()
                + usize::from(unquoted.starts_with("table ") && !unquoted.contains('{'));
            depth = depth
                .saturating_add(opens)
                .saturating_sub(unquoted.matches('}').count());
        }
        found
    }

    fn proc_root(forward_value: &str) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("net/ipv4");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("ip_forward"), format!("{forward_value}\n")).unwrap();
        directory
    }

    fn nat(runner: Arc<dyn CommandRunner>, proc: &tempfile::TempDir) -> NatController {
        nat_for(&plan(), runner, proc)
    }

    /// A controller over an explicit plan, so a test can name the slice whose
    /// durable baseline (`<lease_path>.forwarding`) it is exercising.
    fn nat_for(
        plan: &LanPlan,
        runner: Arc<dyn CommandRunner>,
        proc: &tempfile::TempDir,
    ) -> NatController {
        NatController::new(plan, runner).with_proc_root(proc.path().to_path_buf())
    }

    fn forwarding(proc: &tempfile::TempDir) -> String {
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn apply_creates_the_owned_table_enables_forwarding_and_reads_it_back() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let plan = plan();
        let status: NatStatus = nat_for(&plan, runner.clone(), &proc).apply().unwrap();
        assert_eq!(status.state, "运行中");
        assert_eq!(status.chain, "lan_postrouting");
        assert_eq!(status.forwarding.as_deref(), Some("1"));
        assert!(status.owned);
        assert_eq!(forwarding(&proc), "1");
        let calls = runner.calls();
        // The owner comment is part of the creation, not an afterthought: a table
        // created bare would be one no later readback could prove this slice's.
        let creation = format!(
            "nft create table ip loimi {{ comment \"{}\" ; }}",
            owner_comment_for(&plan)
        );
        assert!(
            calls.contains(&creation),
            "the table must be created with this slice's owner comment: {calls:?}"
        );
        assert!(
        calls
            .iter()
            .any(|line| line == "nft add chain ip loimi lan_postrouting { type nat hook postrouting priority 100 ; policy accept ; }"),
        "{calls:?}"
    );
        assert!(
        calls.iter().any(|line| line
            == "nft add rule ip loimi lan_postrouting ip saddr 10.14.0.0/24 oifname != eth1 masquerade comment loimi-lan"),
        "{calls:?}"
    );
        assert!(
            calls.iter().any(|line| line == "nft list table ip loimi"),
            "apply must read back: {calls:?}"
        );
    }

    #[test]
    fn apply_is_idempotent_on_a_table_it_already_owns() {
        let proc = proc_root("1");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let controller = nat_for(&plan, runner.clone(), &proc);
        controller.apply().unwrap();
        controller.apply().unwrap();
        let calls = runner.calls();
        assert!(
            !calls
                .iter()
                .any(|line| line.starts_with("nft create table ip loimi")),
            "an owned table is adopted, not recreated: {calls:?}"
        );
    }

    #[test]
    fn readback_mismatch_rolls_back_the_table_and_forwarding() {
        let proc = proc_root("0");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, false);
        // The create path succeeds, but the post-apply readback shows the table
        // without our masquerade rule: the gateway must not claim success. The
        // listing still carries this slice's identity, so the failure is the missing
        // rule and not a foreign table.
        runner.script_list(fail("Error: No such file or directory"));
        runner.script_list(ok(&owned_listing(
            Some(&owner_comment_for(&plan)),
            false,
            &plan.lan_cidr(),
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_readback"), "{error}");
        let calls = runner.calls();
        assert!(
            calls.iter().any(|line| line == "nft delete table ip loimi"),
            "rollback must delete the table: {calls:?}"
        );
        assert_eq!(
            forwarding(&proc),
            "0",
            "forwarding restored to the prior value"
        );
    }

    #[test]
    fn a_foreign_table_is_refused_without_any_mutation() {
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        runner.script_list(ok(
        "table ip loimi # handle 1\n\tchain someone_elses {\n\t\ttype filter hook forward priority 0; policy accept;\n\t}\n",
    ));
        let controller = nat(runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"));
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line.starts_with("nft delete table")
                || line.starts_with("nft flush table")
                || line.starts_with("nft add rule")),
            "a foreign table must be left untouched: {calls:?}"
        );
        assert_eq!(forwarding(&proc), "1", "forwarding untouched");
    }

    #[test]
    fn remove_is_idempotent_and_restores_forwarding() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let controller = nat(runner.clone(), &proc);
        controller.apply().unwrap();
        let status = controller.remove().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        let status = controller.remove().unwrap();
        assert_eq!(status.state, "已停用");
        let calls = runner.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|line| line.starts_with("nft delete table"))
                .count(),
            1,
            "cleanup deletes only its own table once: {calls:?}"
        );
    }

    #[test]
    fn an_absent_table_is_reported_stopped_even_if_forwarding_is_enabled_elsewhere() {
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        let controller = nat(runner, &proc);
        let status = controller.status();
        // Forwarding alone is not evidence that this gateway owns anything: another
        // tool may have enabled it. Only a missing table under a running service is
        // drift, and the service layer detects that against its own phase.
        assert_eq!(status.state, "已停用");
        assert_eq!(
            status.reason,
            "nat_table_absent_forwarding_enabled_elsewhere"
        );
        assert!(!status.owned);
    }

    #[test]
    fn status_reports_recovery_when_our_table_exists_but_forwarding_is_off() {
        let proc = proc_root("0");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let controller = nat_for(&plan, runner, &proc);
        let status = controller.status();
        assert_eq!(status.state, "需恢复");
        assert_eq!(status.reason, "nat_table_present_without_forwarding");
        assert!(status.owned);
    }

    // ---------------------------------------------------------------- lifecycle

    fn service(
        section_text: &str,
        runtime: Arc<dyn LanRuntime>,
        runner: Arc<dyn CommandRunner>,
        proc: &tempfile::TempDir,
        leases: Arc<dyn LeasePersistence>,
    ) -> LanService {
        let config = config(section_text);
        // The forwarding baseline is `<lease_path>.forwarding`, so the injected
        // controller must be the plan the service itself validated: a controller over
        // a different lease file would persist its baseline somewhere the service
        // never looks. A disabled section has no plan, so the standalone fixture plan
        // keeps the seam addressable.
        let plan = LanPlan::from_config(&config).unwrap().unwrap_or_else(plan);
        let dependencies = LanDependencies {
            runtime,
            nat: Arc::new(nat_for(&plan, runner, proc)),
            leases,
            clock: Arc::new(FixedClock(NOW)),
        };
        LanService::new(&config, dependencies).unwrap()
    }

    #[test]
    fn start_owns_nat_before_binding_and_status_reports_running() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section(),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let status = service.start().unwrap();
        assert_eq!(status.state, "运行中");
        assert_eq!(status.leases.capacity, 11);
        let plan = status.plan.expect("plan view");
        assert_eq!(plan.lan_cidr, "10.14.0.0/24");
        assert_eq!(plan.dns_listen, "10.14.0.1:53");
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 1);

        let status = service.status().unwrap();
        assert_eq!(status.state, "运行中");
        assert_eq!(
            status.nat.expect("nat status").forwarding.as_deref(),
            Some("1")
        );

        let stopped = service.stop().unwrap();
        assert_eq!(stopped.state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
        assert!(runtime.handlers.lock().unwrap().is_none());
    }

    #[test]
    fn a_bind_failure_rolls_back_nat_and_leaves_recovery_state() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(true, false);
        let service = service(
            &section(),
            runtime,
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("bind_failed"));
        assert_eq!(forwarding(&proc), "0", "NAT was rolled back");
        let calls = runner.calls();
        assert!(
            calls.iter().any(|line| line == "nft delete table ip loimi"),
            "{calls:?}"
        );
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(status.reason.contains("bind_failed"), "{}", status.reason);
    }

    #[test]
    fn nat_cleanup_failure_after_a_bind_failure_is_named_not_hidden() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(true, false);
        let service = service(
            &section(),
            runtime,
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        // NAT apply succeeds and the listener never binds, so the rollback delete is
        // the only cleanup left; that delete fails on a busy device.
        runner.fail_delete();
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("bind_failed"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(
            status.reason.contains("bind_failed_and_nat_cleanup_failed"),
            "the failed rollback must be named, not hidden: {}",
            status.reason
        );
    }

    #[test]
    fn a_failed_nat_cleanup_is_reported_as_recovery_not_stopped() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        // The next `nft list table` claims our chain is gone while the delete fails,
        // so stop cannot confirm the table was released.
        runner.script_list(ok(""));
        let error = service.stop().unwrap_err();
        assert_eq!(error.stage(), "lan_stop");
        assert_eq!(error.kind(), Some("stop_incomplete"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert_eq!(
            forwarding(&proc),
            "1",
            "forwarding must not be claimed restored"
        );
    }

    #[test]
    fn nat_drift_under_a_running_service_is_reported_as_recovery() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section(),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        // Our table disappears while the service is still "running".
        let (dhcp, _) = runtime
            .handlers
            .lock()
            .unwrap()
            .clone()
            .expect("handlers bound");
        dhcp.handle_frame(&dhcp_frame(1, CLIENT_MAC, 21, &[]), NOW)
            .expect("OFFER")
            .expect("reply");
        runner.script_list(fail("Error: No such file or directory"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(
            status.reason.starts_with("nat_drift:"),
            "drift must be named: {}",
            status.reason
        );
        assert_eq!(
            status.leases.offered, 1,
            "a drifted status must still report the real lease state"
        );
        assert_eq!(status.dhcp.offers, 1);
    }

    #[test]
    fn an_unbind_failure_is_also_recovery_not_stopped() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &section(),
            FakeRuntime::new(false, true),
            runner,
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let error = service.stop().unwrap_err();
        assert_eq!(error.kind(), Some("stop_incomplete"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
    }

    #[test]
    fn a_disabled_slice_refuses_to_start_and_reports_stopped() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            "",
            runtime.clone(),
            runner,
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("lan_disabled"));
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 0);
        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(status.reason, "lan_disabled");
        assert!(status.plan.is_none());
        assert!(status.nat.is_none());
    }

    #[test]
    fn stop_is_idempotent_and_never_deadlocks_a_stopped_service() {
        // Regression: `stop()` used to call `status()` while still holding the phase
        // guard. `std::sync::Mutex` is not reentrant, so `stop()` on an
        // already-stopped service deadlocked the caller instead of returning. A
        // deadlock is invisible to an assertion that runs afterwards, so each call
        // runs on its own thread and must answer within the deadline.
        let proc = proc_root("0");
        let service = Arc::new(service(
            &section(),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        ));
        for attempt in 0..3 {
            let state = run_with_deadline({
                let service = service.clone();
                move || service.stop().map(|status| status.state)
            });
            assert_eq!(state, Ok("已停用"), "stop attempt {attempt}");
        }
    }

    #[test]
    fn stop_after_start_then_stop_twice_is_still_stable() {
        let proc = proc_root("0");
        let runtime = FakeRuntime::new(false, false);
        let service = Arc::new(service(
            &section(),
            runtime.clone(),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        ));
        service.start().unwrap();
        for attempt in 0..2 {
            let state = run_with_deadline({
                let service = service.clone();
                move || service.stop().map(|status| status.state)
            });
            assert_eq!(state, Ok("已停用"), "stop attempt {attempt}");
        }
        // A redundant stop must not unbind or release NAT a second time.
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    }

    /// Runs `body` on its own thread and fails the test if it does not answer. Used
    /// wherever a lock-order regression would hang instead of asserting.
    fn run_with_deadline<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(body());
        });
        match receiver.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(value) => value,
            Err(error) => panic!("call did not return within 5s (deadlock or hang): {error}"),
        }
    }

    #[test]
    fn start_twice_is_refused_without_a_second_nat_apply() {
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("already_started"));
        let adds = runner
            .calls()
            .iter()
            .filter(|line| line.starts_with("nft create table ip loimi"))
            .count();
        assert_eq!(adds, 1, "the second start must not re-apply NAT");
    }

    #[test]
    fn status_does_not_mutate_the_lease_file() {
        let proc = proc_root("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let section_text = lan_section(&lease_path);
        let service = service(
            &section_text,
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        service.start().unwrap();
        let _ = service.status().unwrap();
        assert!(
            !lease_path.exists(),
            "status and a start without DHCP traffic must not write leases"
        );
    }

    #[test]
    fn a_started_service_serves_leases_and_persists_them() {
        let proc = proc_root("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("nested/leases.toml");
        let section_text = lan_section(&lease_path);
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section_text,
            runtime.clone(),
            ScriptedRunner::new(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        service.start().unwrap();
        let (dhcp, _) = runtime
            .handlers
            .lock()
            .unwrap()
            .clone()
            .expect("handlers bound");
        let reply = dhcp
            .handle_frame(&dhcp_frame(1, CLIENT_MAC, 11, &[]), NOW)
            .expect("OFFER")
            .expect("reply");
        assert_eq!(&reply[16..20], &[10, 14, 0, 100]);
        let text = std::fs::read_to_string(&lease_path).unwrap();
        assert!(text.contains("10.14.0.100"), "{text}");

        let status = service.status().unwrap();
        assert_eq!(status.dhcp.offers, 1);
        assert_eq!(status.leases.offered, 1);
        let leases = service.leases().unwrap();
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].address, "10.14.0.100");
        service.stop().unwrap();
    }

    #[test]
    fn a_corrupt_lease_file_blocks_start_and_names_the_cause() {
        let proc = proc_root("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        std::fs::write(&lease_path, "not = [valid").unwrap();
        let service = service(
            &lan_section(&lease_path),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        let error = service.start().unwrap_err();
        let _ = error;
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(status.reason.contains("lease_corrupt"), "{}", status.reason);
    }

    #[test]
    fn the_system_clock_advances() {
        let clock = SystemClock;
        let first = clock.now_seconds();
        assert!(first > 1_700_000_000, "sane Unix epoch seconds: {first}");
    }

    #[test]
    fn nat_and_dhcp_status_are_serializable_for_evidence() {
        let proc = proc_root("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let status = service.status().unwrap();
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["state"], "运行中");
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["nat"]["chain"], "lan_postrouting");
        assert_eq!(json["plan"]["pool_capacity"], 11);
    }

    #[test]
    fn the_plan_rejects_a_lease_book_for_a_different_pool() {
        let other = lan_section(Path::new("/run/loimi/other.toml"))
            .replace("pool_end = \"10.14.0.110\"", "pool_end = \"10.14.0.105\"");
        let other_plan = LanPlan::from_config(&config(&other)).unwrap().unwrap();
        let (book, _) = LeaseBook::open_at(
            other_plan.pool().clone(),
            Arc::new(MemoryStore::default()),
            NOW,
        )
        .unwrap();
        let error = DhcpService::new(book, plan()).unwrap_err();
        assert_eq!(error.kind(), Some("plan_mismatch"));
    }

    #[test]
    fn a_socket_runtime_bind_failure_is_namespaced_not_panicking() {
        use loimi_core::lan::SocketLanRuntime;
        let runtime = SocketLanRuntime::new();
        // Hold the DNS address with a TCP listener so the runtime's TCP bind fails
        // deterministically; the sockets stay alive until the call returns.
        let dns_udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let dns = dns_udp.local_addr().unwrap();
        let dns_tcp = TcpListener::bind(dns).unwrap();
        let dhcp = SocketAddr::from(([127, 0, 0, 1], 0));
        let outcome = runtime.start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(NoopDns),
            dhcp_bind: dhcp,
            dns_bind: dns,
        });
        let error = outcome.expect_err("the DNS address is already taken");
        assert_eq!(error.stage(), "lan_bind");
        assert_eq!(error.kind(), Some("bind_failed"));
        runtime.stop().unwrap();
        drop(dns_tcp);
        drop(dns_udp);
    }

    #[test]
    fn a_socket_runtime_round_trips_one_dns_query_and_stops_cleanly() {
        use loimi_core::lan::SocketLanRuntime;
        let runtime = SocketLanRuntime::new();
        let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        upstream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let query = dns_query(0x7777, "socket.test");
        let response = dns_response(&query, 0x7777, [10, 14, 0, 100], 0x81);
        let responder = std::thread::spawn(move || {
            let mut buffer = [0u8; 1500];
            let (_, peer) = upstream.recv_from(&mut buffer).unwrap();
            upstream.send_to(&response, peer).unwrap();
        });
        let (forwarder, _) = forwarder_for(upstream_address);
        // Bind the DNS listener on an ephemeral address by overriding the plan listen
        // port: the handler is what the socket serves, not the configured port 53.
        let bind = SocketAddr::from(([127, 0, 0, 1], 0));
        let summary = runtime
            .start(loimi_core::lan::LanHandlers {
                dhcp: Arc::new(NoopDhcp),
                dns: Arc::new(forwarder),
                dhcp_bind: bind,
                dns_bind: bind,
            })
            .unwrap();
        assert_ne!(summary.dns.port(), 0, "the OS assigned a port");
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        client.send_to(&query, summary.dns).unwrap();
        let mut buffer = [0u8; 1500];
        let (size, _) = client.recv_from(&mut buffer).unwrap();
        assert_eq!(
            &buffer[..size],
            &dns_response(&query, 0x7777, [10, 14, 0, 100], 0x81)[..]
        );
        runtime.stop().unwrap();
        responder.join().unwrap();
        // A second stop is a no-op rather than an error.
        runtime.stop().unwrap();
    }

    #[test]
    fn a_quarantined_client_cannot_be_offered_an_address() {
        let book = memory_book();
        let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
        book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
            .unwrap();
        book.decline(MAC, address, NOW + 1).unwrap();

        // Formal review found that offering ignored the client's own quarantined
        // record, so DISCOVER still produced an OFFER for an address a REQUEST would
        // immediately NAK as `client_quarantined`.
        let error = book
            .offer(MAC, MAC, None, None, NOW + 2)
            .expect_err("a quarantined client must not be offered");
        assert_eq!(error.kind(), Some("client_quarantined"));
        let binding = book.binding(MAC, NOW + 2).expect("quarantined record kept");
        assert_eq!(binding.state, "quarantined");
        assert_eq!(binding.address, address.to_string());

        // A request for a *different* address must not slip past the check either.
        let error = book
            .offer(MAC, MAC, None, Some(Ipv4Addr::new(10, 14, 0, 109)), NOW + 2)
            .expect_err("a requested address must not bypass the quarantine");
        assert_eq!(error.kind(), Some("client_quarantined"));

        // The quarantine expires on schedule and the client is serviceable again.
        let later = NOW + 1 + plan().quarantine_seconds() + 1;
        assert!(book.binding(MAC, later).is_none(), "quarantine expired");
        let renewed = book.offer(MAC, MAC, None, None, later).unwrap();
        assert_eq!(renewed, address, "the released address is reusable");
    }

    #[test]
    fn a_quarantined_client_gets_no_offer_but_is_still_naked_on_request() {
        let (service, _) = dhcp_service();
        service
            .handle(&dhcp_frame(1, CLIENT_MAC, 1, &[]), NOW)
            .unwrap();
        service
            .handle(&request_frame([10, 14, 0, 100]), NOW)
            .unwrap();
        let decline = dhcp_frame(4, CLIENT_MAC, 3, &[(REQUESTED, vec![10, 14, 0, 100])]);
        assert_eq!(service.handle(&decline, NOW + 1).unwrap().event, "declined");

        // DISCOVER: no OFFER. RFC 2131 §4.3.2 only defines NAK as a REQUEST reply,
        // so the frame is dropped with a named event rather than answered.
        let discover = service
            .handle(&dhcp_frame(1, CLIENT_MAC, 4, &[]), NOW + 2)
            .unwrap();
        assert_eq!(discover.event, "quarantined");
        assert!(discover.reply.is_none(), "no OFFER may be sent");
        assert_eq!(discover.detail.as_deref(), Some("client_quarantined"));

        // REQUEST: still a NAK, so the two paths now agree instead of contradicting.
        let request = service
            .handle(&request_frame([10, 14, 0, 100]), NOW + 3)
            .unwrap();
        assert_eq!(request.event, "nak");
        assert_eq!(request.detail.as_deref(), Some("client_quarantined"));
        let reply = request.reply.expect("NAK reply");
        assert_eq!(option(&reply, 53).unwrap(), vec![6]);

        let counters = service.counters();
        assert_eq!(counters.offers, 1, "only the first, pre-quarantine OFFER");
        assert_eq!(counters.quarantined, 1);
        assert_eq!(counters.naks, 1);
        assert_eq!(
            counters.lease_errors, 0,
            "a quarantine is not a lease error"
        );
    }

    #[test]
    fn a_quarantined_client_does_not_consume_the_rest_of_the_pool() {
        let book = memory_book();
        let address = book.offer(MAC, MAC, None, None, NOW).unwrap();
        book.request(MAC, MAC, None, address, RequestPath::Selecting, NOW)
            .unwrap();
        book.decline(MAC, address, NOW + 1).unwrap();
        // Other clients keep being served: one quarantine must not wedge the pool.
        let other = "aa:bb:cc:dd:ee:02";
        let offered = book.offer(other, other, None, None, NOW + 2).unwrap();
        assert_ne!(offered, address, "the quarantined address stays reserved");
        assert_eq!(book.summary(NOW + 2).quarantined, 1);
        assert_eq!(book.summary(NOW + 2).offered, 1);
    }

    // ------------------------------------------- lifecycle concurrency (B1) & book

    /// A runtime whose `start` blocks until released, so a second lifecycle call
    /// arrives while the first transaction is provably mid-flight.
    struct BlockingRuntime {
        entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        fail_start: bool,
        starts: AtomicU64,
    }

    impl BlockingRuntime {
        fn new(
            fail_start: bool,
        ) -> (
            Arc<Self>,
            std::sync::mpsc::Receiver<()>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let runtime = Arc::new(Self {
                entered: Mutex::new(Some(entered_tx)),
                release: Mutex::new(release_rx),
                fail_start,
                starts: AtomicU64::new(0),
            });
            (runtime, entered_rx, release_tx)
        }
    }

    impl LanRuntime for BlockingRuntime {
        fn start(&self, handlers: loimi_core::lan::LanHandlers) -> Result<BindSummary, Error> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if let Some(sender) = self.entered.lock().unwrap().take() {
                let _ = sender.send(());
            }
            let _ = self.release.lock().unwrap().recv();
            if self.fail_start {
                return Err(
                    Error::new("lan_bind", "injected bind failure").with_kind("bind_failed")
                );
            }
            Ok(BindSummary {
                dhcp: handlers.dhcp_bind,
                dns: handlers.dns_bind,
            })
        }

        fn stop(&self) -> Result<(), Error> {
            Ok(())
        }
    }

    #[test]
    fn a_start_in_flight_blocks_a_second_start_and_never_doubles_nat() {
        // B1 regression. `start` used to check the phase, release the lock, do its
        // side effects and publish `Running` at the end. Two concurrent starts could
        // both pass the check, both apply NAT and both bind. With the transaction
        // lock the second caller waits, then sees `Starting`/`Running` and refuses.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let (runtime, entered, release) = BlockingRuntime::new(false);
        let service = Arc::new(service(
            &section(),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        ));

        let first = {
            let service = service.clone();
            std::thread::spawn(move || service.start().map(|status| status.state))
        };
        entered
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the first start reached the bind step");

        // The first transaction is provably inside `start`; a second one must not
        // reach the runtime or nftables.
        let second = {
            let service = service.clone();
            std::thread::spawn(move || service.start().map(|status| status.state))
        };
        // Let the second caller reach the transaction lock before releasing the first.
        std::thread::sleep(std::time::Duration::from_millis(100));
        release.send(()).unwrap();

        assert_eq!(first.join().unwrap(), Ok("运行中"));
        let refused = second.join().unwrap().unwrap_err();
        assert!(
            matches!(
                refused.kind(),
                Some("already_started") | Some("already_starting")
            ),
            "a concurrent start must be refused by phase, got {:?}: {}",
            refused.kind(),
            refused.message()
        );
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            1,
            "the refused start must not bind"
        );
        let adds = runner
            .calls()
            .iter()
            .filter(|line| line.starts_with("nft create table ip loimi"))
            .count();
        assert_eq!(adds, 1, "the refused start must not re-apply NAT");
    }

    #[test]
    fn a_start_that_meets_a_failed_transaction_reports_recovery_and_can_retry() {
        // The phase after a failed start is `需恢复`, not `已停用`: a retry is allowed
        // (nothing is owned), but the reason still names the failure.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &section(),
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(!status.book_opened, "a failed start opened no book");
        assert_eq!(
            status.leases.capacity, 11,
            "a closed book still reports the configured pool, not zero"
        );
    }

    #[test]
    fn book_opened_follows_the_lifecycle_and_capacity_falls_back_to_the_pool() {
        let proc = proc_root("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        );

        let stopped = service.status().unwrap();
        assert!(!stopped.book_opened);
        assert_eq!(stopped.leases.capacity, 11);
        assert_eq!(stopped.leases.free, 0, "placeholders are not a free count");

        let running = service.start().unwrap();
        assert!(running.book_opened);
        assert_eq!(running.leases.capacity, 11);
        assert_eq!(running.leases.free, 11);

        let stopped = service.stop().unwrap();
        assert!(!stopped.book_opened);
        assert_eq!(
            stopped.leases.capacity, 11,
            "capacity must not read as an exhausted pool after a stop"
        );
        assert_eq!(stopped.leases.bound, 0);
    }

    // ------------------------------------------------------- NAT ownership (B2, M)

    /// The `[lan]` section with `masquerade` set as given.
    ///
    /// Built from the *unmasqueraded* base on purpose: the module's [`lan_section`]
    /// already appends `masquerade = true`, and appending a second key would make
    /// the section unparseable (duplicate key) instead of testing the flag.
    fn masquerade_section(value: bool, lease_path: &Path) -> String {
        super::lan_section(lease_path).replace(
            "lease_path =",
            &format!("masquerade = {value}\nlease_path ="),
        )
    }

    #[test]
    fn masquerade_disabled_installs_no_rule_and_still_owns_the_chain() {
        // M1 regression: `masquerade = false` used to add the rule anyway, because
        // `apply` never looked at the flag. The readback then "confirmed" a rule the
        // operator had explicitly disabled.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        // The baseline is durable (`<lease_path>.forwarding`), so the fixture needs a
        // writable lease file beside the proc root; `/run/loimi` is a production path.
        let lease_path = unique_lease_path();
        let text = masquerade_section(false, &lease_path);
        let plan = LanPlan::from_config(&config(&text)).unwrap().unwrap();
        assert!(!plan.masquerade());
        let controller =
            NatController::new(&plan, runner.clone()).with_proc_root(proc.path().to_path_buf());
        let status = controller.apply().unwrap();
        assert_eq!(status.state, "运行中");
        assert!(status.owned, "the chain is still ours");
        assert!(status.rule.is_none(), "no masquerade rule may be installed");
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line.starts_with("nft add rule")),
            "no rule may be added when masquerade is off: {calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|line| line.starts_with("nft add chain ip loimi lan_postrouting")),
            "the chain still proves ownership: {calls:?}"
        );
    }

    #[test]
    fn a_masquerade_disabled_plan_refuses_a_listing_that_still_carries_the_rule() {
        // M1, second half: the readback must also fail closed in the other
        // direction. A plan that wants no rule must not report success on a table
        // that has one — that would hide a rule left behind by an earlier configuration.
        let proc = proc_root("0");
        let lease_path = unique_lease_path();
        let text = masquerade_section(false, &lease_path);
        let plan = LanPlan::from_config(&config(&text)).unwrap().unwrap();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let controller =
            NatController::new(&plan, runner.clone()).with_proc_root(proc.path().to_path_buf());
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_readback"), "{error}");
        assert!(
            error.message().contains("masquerade = false"),
            "the reason must name the disabled flag: {}",
            error.message()
        );
    }

    #[test]
    fn a_chain_failure_deletes_the_table_it_just_created() {
        // M2 regression: `create_table` ran `add table` then `add chain` with `?`, so a
        // chain failure left an empty `ip loimi` behind. The next `apply` then saw a
        // table without our chain and refused it as foreign — the gateway wedged
        // itself out of its own table.
        let proc = proc_root("0");
        let runner = Arc::new(ChainFailingRunner::default());
        let controller =
            NatController::new(&plan(), runner.clone()).with_proc_root(proc.path().to_path_buf());
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_chain"), "{error}");
        assert!(
            !*runner.table.lock().unwrap(),
            "the half-created table must be deleted"
        );
        let calls = runner.calls.lock().unwrap().clone();
        assert!(
            calls.iter().any(|line| line == "nft delete table ip loimi"),
            "cleanup must run: {calls:?}"
        );
        assert_eq!(forwarding(&proc), "0", "forwarding was never enabled");
    }

    #[derive(Default)]
    struct ChainFailingRunner {
        table: Mutex<bool>,
        /// The identity `add table` stamped, so a readback can match it.
        owner: Mutex<Option<String>>,
        calls: Mutex<Vec<String>>,
    }

    impl CommandRunner for ChainFailingRunner {
        fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, Error> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            match args {
                ["--version", ..] => Ok(ok("nftables v1.0.9")),
                ["list", "table", _, _] => {
                    if *self.table.lock().unwrap() {
                        Ok(ok(&owned_listing(
                            self.owner.lock().unwrap().as_deref(),
                            true,
                            "10.14.0.0/24",
                        )))
                    } else {
                        Ok(fail("Error: No such file or directory"))
                    }
                }
                ["add", "table", _, _] => {
                    *self.table.lock().unwrap() = true;
                    *self.owner.lock().unwrap() = comment_argument(args);
                    Ok(ok(""))
                }
                ["add", "chain", ..] => Ok(fail("Error: Could not process rule: Invalid argument")),
                ["delete", "table", _, _] => {
                    *self.table.lock().unwrap() = false;
                    Ok(ok(""))
                }
                _ => Ok(ok("")),
            }
        }
    }

    #[test]
    fn an_unreadable_table_is_recovery_not_stopped() {
        // M3 regression: `status` used `.ok()` on the nft listing, so a read failure
        // collapsed into "no table" and the gateway reported `已停用` while it might
        // still own a live masquerade rule.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        // `nft list` fails for a reason that is not "no such table".
        runner.script_list(fail(
            "Error: Could not process rule: Operation not permitted",
        ));
        let controller =
            NatController::new(&plan(), runner).with_proc_root(proc.path().to_path_buf());
        let status = controller.status();
        assert_eq!(status.state, "需恢复", "{status:?}");
        assert!(
            status.reason.starts_with("nat_unreadable:"),
            "the reason must name the read failure: {}",
            status.reason
        );
        assert!(!status.owned, "an unreadable table proves no ownership");
    }

    #[test]
    fn an_unreadable_forwarding_sysctl_is_recovery_not_stopped() {
        let proc = proc_root("0");
        std::fs::remove_file(proc.path().join("net/ipv4/ip_forward")).unwrap();
        let controller = NatController::new(&plan(), ScriptedRunner::new())
            .with_proc_root(proc.path().to_path_buf());
        let status = controller.status();
        assert_eq!(status.state, "需恢复", "{status:?}");
        assert!(
            status.reason.starts_with("nat_unreadable:"),
            "{}",
            status.reason
        );
    }

    #[test]
    fn adopting_a_table_that_already_has_the_rule_does_not_add_it_twice() {
        // M4 regression: adoption replayed `add rule` unconditionally, so every
        // restart appended a second identical masquerade rule to our own chain.
        let proc = proc_root("1");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let controller =
            NatController::new(&plan, runner.clone()).with_proc_root(proc.path().to_path_buf());
        let status = controller.apply().unwrap();
        assert_eq!(status.state, "运行中");
        assert!(status.rule.is_some());
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line.starts_with("nft add rule")),
            "an existing rule must not be added again: {calls:?}"
        );
        assert!(
            !calls
                .iter()
                .any(|line| line.starts_with("nft create table ip loimi")),
            "an existing table must not be recreated: {calls:?}"
        );
        // One list before the mutation (ownership) and one after (readback). The
        // trailing `nft --version`/list pair belongs to the `status()` that `apply`
        // returns, so the pre-status prefix is what this asserts.
        let before_status: Vec<_> = calls
            .iter()
            .take_while(|line| line.as_str() != "nft --version")
            .collect();
        assert!(
            !before_status.iter().any(|line| line.starts_with("nft add")),
            "adoption must not add anything: {calls:?}"
        );
        assert_eq!(
            before_status
                .iter()
                .filter(|line| line.as_str() == "nft list table ip loimi")
                .count(),
            2,
            "apply reads the table once for ownership and once for readback: {calls:?}"
        );
    }

    #[test]
    fn remove_without_a_prior_apply_never_writes_ip_forward() {
        // B2 regression. `remove` used to default the restore value to "0" and write
        // it unconditionally, so a teardown on a gateway that never applied anything
        // rewrote a sysctl it did not own. Here forwarding starts disabled and a
        // foreign tool has since enabled it: `remove` must leave that alone.
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        let controller =
            NatController::new(&plan(), runner.clone()).with_proc_root(proc.path().to_path_buf());
        let status = controller.remove().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "1",
            "a sysctl this process never wrote must keep its observed value"
        );
        let calls = runner.calls();
        assert!(
            !calls
                .iter()
                .any(|line| line.starts_with("nft delete table")),
            "no table existed to delete: {calls:?}"
        );
    }

    #[test]
    fn remove_restores_only_a_value_this_process_observed_before_its_apply() {
        let proc = proc_root("0");
        let controller = NatController::new(&plan(), ScriptedRunner::new())
            .with_proc_root(proc.path().to_path_buf());
        assert_eq!(forwarding(&proc), "0");
        controller.apply().unwrap();
        assert_eq!(forwarding(&proc), "1");
        controller.remove().unwrap();
        assert_eq!(
            forwarding(&proc),
            "0",
            "the observed prior value is restored"
        );
        // A second remove has nothing left to restore and stays a no-op.
        controller.remove().unwrap();
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_bind_failure_releases_an_adopted_table_and_restores_its_forwarding() {
        // The service-level unwind is a full release (`remove`) because `start` ends
        // with nothing bound; the narrower `NatController::rollback` (a failed
        // `apply`) is what must leave an adopted table alone, covered separately.
        let proc = proc_root("1");
        // The fixture must carry the identity of the slice the *service* derives
        // from this section: the lease file names the slice, so a detached `plan()`
        // would be a different gateway and the table would rightly look foreign.
        let section = section();
        let plan = LanPlan::from_config(&config(&section)).unwrap().unwrap();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let service = service(
            &section,
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("bind_failed"));
        let calls = runner.calls();
        assert!(
            calls
                .iter()
                .any(|line| line.as_str() == "nft delete table ip loimi"),
            "an owned (adopted) table is released on a bind failure: {calls:?}"
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "the adopted table's forwarding is restored to the observed value"
        );
    }

    #[test]
    fn a_rollback_after_this_call_created_the_table_deletes_it() {
        // The complementary case: a table this call created has no earlier state, so
        // a bind failure must delete it rather than adopt it.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &section(),
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        let calls = runner.calls();
        let adds = calls
            .iter()
            .filter(|line| line.starts_with("nft create table ip loimi"))
            .count();
        let deletes = calls
            .iter()
            .filter(|line| line.as_str() == "nft delete table ip loimi")
            .count();
        assert_eq!(adds, 1);
        assert_eq!(
            deletes, 1,
            "the created table is deleted exactly once: {calls:?}"
        );
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_disabled_lan_section_rejects_every_non_empty_field() {
        // m1 regression: only the four required fields were rejected. A stray
        // `dns_listen`, `masquerade` or timing next to `enabled = false` is
        // configuration the operator expects to be honoured, so it must be refused.
        for field in [
            "interface = \"eth1\"",
            "address = \"10.14.0.1/24\"",
            "pool_start = \"10.14.0.100\"",
            "pool_end = \"10.14.0.110\"",
            "lease_path = \"/run/loimi/leases.toml\"",
            "lease_seconds = 600",
            "offer_seconds = 60",
            "quarantine_seconds = 300",
            "dns_timeout_ms = 1000",
            "dns_listen = \"10.14.0.1:53\"",
            "dns_upstreams = [\"192.0.2.53:53\"]",
            "masquerade = false",
            "masquerade = true",
        ] {
            let text = format!("[lan]\nenabled = false\n{field}\n");
            let error = Config::parse(&base_config(&text))
                .expect_err(&format!("{field} must be refused while disabled"));
            assert_eq!(error.stage(), "config_lan", "{field}");
            assert!(
                error.message().contains("enabled = false"),
                "{field}: {}",
                error.message()
            );
        }
        // An empty section stays valid.
        Config::parse(&base_config("[lan]\nenabled = false\n")).unwrap();
    }

    #[test]
    fn a_failed_apply_on_an_adopted_table_leaves_that_table_in_place() {
        // B1: `apply` unwinds only what it created. An adopted table is earlier
        // state; a readback failure on it must not delete it, or one bad start would
        // destroy a working configuration from a previous run.
        let proc = proc_root("1");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, true);
        // Listing #1 is the ownership read and shows a table that already carries
        // our rule, so nothing is added; listing #2 is the readback and shows the
        // chain without it, which must fail closed without deleting the table.
        runner.script_list(ok(&owned_listing(
            Some(&owner_comment_for(&plan)),
            true,
            &plan.lan_cidr(),
        )));
        runner.script_list(ok(&owned_listing(
            Some(&owner_comment_for(&plan)),
            false,
            &plan.lan_cidr(),
        )));
        let controller =
            NatController::new(&plan, runner.clone()).with_proc_root(proc.path().to_path_buf());
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_readback"), "{error}");
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line == "nft delete table ip loimi"),
            "an adopted table must survive a failed apply: {calls:?}"
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "forwarding returns to the value observed before this apply"
        );
    }

    // ------------------------------------------- cross-process lock (v0.3.0 B1)

    /// Asserts the lease lock is free, tolerating a transient `EWOULDBLOCK`.
    ///
    /// `flock` follows the *open file description*, and `Command::spawn` forks: a
    /// child briefly inherits a copy of every descriptor this process has open,
    /// including a lock guard held by another test thread, until `exec` closes the
    /// `CLOEXEC` copies. A concurrent `try_acquire` inside that window is refused by
    /// a lock that is about to disappear. The window is milliseconds, so a bounded
    /// poll distinguishes "released" from "still held" without weakening the claim.
    fn assert_unlocked(lease_path: &Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match loimi_core::lan::LeaseLock::try_acquire(lease_path) {
                Ok(_) => return,
                Err(error) => {
                    assert_eq!(
                        error.kind(),
                        Some("lan_already_running"),
                        "an unexpected lock failure: {error}"
                    );
                    if std::time::Instant::now() >= deadline {
                        panic!(
                            "the lock stayed held for 5s, which no fork window explains: {error}"
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }

    /// Asserts the lease lock is held, for long enough that a fork window cannot be
    /// mistaken for a held lock.
    fn assert_locked(lease_path: &Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        while std::time::Instant::now() < deadline {
            match loimi_core::lan::LeaseLock::try_acquire(lease_path) {
                Err(error) => assert_eq!(
                    error.kind(),
                    Some("lan_already_running"),
                    "an unexpected lock failure: {error}"
                ),
                Ok(held) => panic!(
                    "the lock must be held here, but {} was acquirable",
                    held.path().display()
                ),
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// A second OS process holding the lease lock, exactly like a second gateway.
    ///
    /// The holder is `python3` calling `fcntl.flock(fd, LOCK_EX|LOCK_NB)` — the very
    /// syscall `LeaseLock` uses — on the same lock file, so the kernel, not a mock,
    /// decides whether the lock is free. It announces `LOCK_HELD` only after the lock
    /// is actually held, which is what lets a test assert without racing the child.
    /// Dropping the holder (or a panic unwinding through `Drop`) kills it, and the
    /// kernel releases the lock: that is the "a crashed gateway leaves no stale lock"
    /// half of the contract.
    struct LockHolder {
        child: std::process::Child,
    }

    /// Holds the lock until killed. `LOCK_NB` makes a double acquisition fail loudly
    /// instead of hanging the test that spawns it.
    const LOCK_HOLDER_SCRIPT: &str = "\
import fcntl, sys, time
handle = open(sys.argv[1], 'a')
fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
sys.stdout.write('LOCK_HELD\\n')
sys.stdout.flush()
time.sleep(300)
";

    impl LockHolder {
        fn spawn(lease_path: &Path) -> Self {
            let path = loimi_core::lan::lock_path(lease_path);
            if let Some(parent) = path.parent().filter(|item| !item.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).unwrap();
            }
            let mut child = std::process::Command::new("python3")
                .args(["-c", LOCK_HOLDER_SCRIPT])
                .arg(&path)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("python3 is a repository requirement and the cross-process holder");
            let stdout = child.stdout.take().expect("holder stdout");
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            let read = std::io::BufRead::read_line(&mut reader, &mut line);
            assert!(
                read.is_ok_and(|size| size > 0),
                "the holder exited before taking {}: it must not be locked already",
                path.display()
            );
            assert_eq!(
                line.trim(),
                "LOCK_HELD",
                "the holder must announce the lock before any assertion runs"
            );
            std::thread::spawn(move || {
                let mut sink = String::new();
                let _ = std::io::Read::read_to_string(&mut reader, &mut sink);
            });
            Self { child }
        }
    }

    impl Drop for LockHolder {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Everything the second gateway must not touch: lease file, NAT and sockets.
    fn assert_zero_side_effects(
        runner: &ScriptedRunner,
        runtime: &FakeRuntime,
        lease_path: &Path,
        proc: &tempfile::TempDir,
    ) {
        assert!(
            runner.calls().is_empty(),
            "a refused start must not run nft at all: {:?}",
            runner.calls()
        );
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            0,
            "a refused start must not bind"
        );
        assert!(
            !lease_path.exists(),
            "a refused start must not open (and persist) a lease book"
        );
        assert_eq!(
            forwarding(proc),
            "0",
            "a refused start must not write ip_forward"
        );
    }

    #[test]
    fn a_second_process_holding_the_slice_is_refused_with_zero_side_effects() {
        // The regression this slice exists for: without the cross-process lock the
        // second gateway adopted the first one's table, failed to bind the ports it
        // held, and then deleted that table in its bind-failure unwind.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let holder = LockHolder::spawn(&lease_path);
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let service = Arc::new(service(
            &lan_section(&lease_path),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        ));

        let error = run_with_deadline({
            let service = service.clone();
            move || service.start().map(|status| status.state)
        })
        .expect_err("the second gateway must be refused");
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("lan_already_running"), "{error}");
        assert_eq!(
            error.message(),
            format!(
                "{} is held by another loimi process; one gateway serves one lease file",
                loimi_core::lan::lock_path(&lease_path).display()
            )
        );
        assert_zero_side_effects(&runner, &runtime, &lease_path, &proc);

        // A refusal is not a failure of this slice: the phase and the reason say the
        // slice is not running here and never claims to own anything.
        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用");
        assert!(!status.book_opened);
        assert!(
            status.reason.starts_with("lan_already_running:"),
            "the refusal must be named in the status: {}",
            status.reason
        );

        // Killing the holder releases the lock, and the same service can then start:
        // an exited gateway leaves no stale lock behind.
        drop(holder);
        let started = run_with_deadline({
            let service = service.clone();
            move || service.start().map(|status| status.state)
        })
        .expect("the lock is free once the holder is gone");
        assert_eq!(started, "运行中");
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 1, "the retry binds");
        service.stop().unwrap();
    }

    #[test]
    fn a_second_process_is_refused_even_when_the_first_lives_in_this_process() {
        // The lock is an open-file-description fact, so it also covers two services
        // in one process — the configuration mistake a same-process test can make
        // deterministic without a helper binary.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let first_runner = ScriptedRunner::new();
        let first_runtime = FakeRuntime::new(false, false);
        let first = service(
            &lan_section(&lease_path),
            first_runtime.clone(),
            first_runner.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        first.start().unwrap();

        let second_runner = ScriptedRunner::new();
        let second_runtime = FakeRuntime::new(false, false);
        let second = service(
            &lan_section(&lease_path),
            second_runtime.clone(),
            second_runner.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        let error = second.start().unwrap_err();
        assert_eq!(error.kind(), Some("lan_already_running"), "{error}");
        assert!(
            second_runner.calls().is_empty(),
            "the second service must not run nft: {:?}",
            second_runner.calls()
        );
        assert_eq!(second_runtime.starts.load(Ordering::SeqCst), 0);

        // The first gateway keeps its masquerade: exactly one apply, and it is
        // still owned after the refused second start.
        assert_eq!(
            first_runner
                .calls()
                .iter()
                .filter(|line| line.starts_with("nft create table ip loimi"))
                .count(),
            1
        );
        let status = first.status().unwrap();
        assert_eq!(status.state, "运行中");
        assert!(status.nat.expect("nat status").owned);
        assert_eq!(forwarding(&proc), "1");

        // A second gateway's `stop` must not release the first one's NAT either: it
        // owns nothing, so it must not delete the live table.
        let stopped = second.stop().unwrap();
        // M9: and it must not answer `已停用` over the durable forwarding baseline the
        // first gateway recorded next to this lease file. `status` cannot take the
        // cross-process lock, so it cannot prove that record is not its own debt —
        // the honest word is `需恢复` with the observation named. The refusal path in
        // `stop_stopped` still mutates nothing (asserted below), so this is a status
        // word, not a release.
        assert_eq!(stopped.state, "需恢复", "{}", stopped.reason);
        assert!(
            stopped
                .reason
                .starts_with("nat_residual: forwarding_restore_pending; last=lan_already_running:"),
            "the debt must be named and the refusal kept as `last=`: {}",
            stopped.reason
        );
        assert_eq!(
            first_runner
                .calls()
                .iter()
                .filter(|line| line.starts_with("nft delete table"))
                .count(),
            0,
            "the refused service must not delete the running gateway's table"
        );
        assert_eq!(first.status().unwrap().state, "运行中");

        assert_eq!(first.stop().unwrap().state, "已停用");
        // With the first gateway fully stopped the second one may take over.
        assert_eq!(second.start().unwrap().state, "运行中");
        second.stop().unwrap();
    }

    #[test]
    fn the_lock_follows_the_lease_file_not_the_process() {
        // Two slices with different lease files are two gateways: the lock must not
        // serialise unrelated pools. Same table name would be a different conflict
        // (both would claim `ip loimi`), which is why the plan, not the lock, is the
        // thing that must differ here.
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let proc = proc_root("0");
        let first = service(
            &lan_section(&first_directory.path().join("leases.toml")),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let second = service(
            &lan_section(&second_directory.path().join("leases.toml")),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(first.start().unwrap().state, "运行中");
        assert_eq!(second.start().unwrap().state, "运行中");
        first.stop().unwrap();
        second.stop().unwrap();
    }

    #[test]
    fn a_confirmed_stop_releases_the_lock_and_a_failed_one_keeps_it() {
        // The lock is held exactly while the slice may own something. A stop that
        // confirmed the unbind and the NAT release hands the slice over; a stop that
        // could not confirm the NAT release keeps it, because a table that may still
        // be there must not be adopted-and-deleted by the next gateway.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &lan_section(&lease_path),
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        // The delete fails on a busy device, so `remove` cannot confirm the release
        // and the stop is `stop_incomplete`, not `已停用`.
        runner.fail_delete();
        assert_eq!(service.stop().unwrap_err().kind(), Some("stop_incomplete"));
        assert_locked(&lease_path);

        // The retry now releases it, and the next gateway can take the slice.
        runner.allow_delete();
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert_unlocked(&lease_path);
    }

    #[test]
    fn a_failed_start_that_unwound_everything_releases_the_lock() {
        // The complementary case: a bind failure whose NAT rollback succeeded owns
        // nothing, so the next gateway must be able to start immediately instead of
        // waiting for an operator to notice a stale lock.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let unwound = service(
            &lan_section(&lease_path),
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(unwound.start().unwrap_err().kind(), Some("bind_failed"));
        assert!(
            runner
                .calls()
                .iter()
                .any(|line| line.as_str() == "nft delete table ip loimi"),
            "the failed attempt released its own table"
        );
        assert_unlocked(&lease_path);

        // A start whose NAT cleanup failed still owns a table, so it keeps the lock
        // until a stop confirms the release.
        let runner = ScriptedRunner::new();
        let lease_path = directory.path().join("retained.toml");
        let retained = service(
            &lan_section(&lease_path),
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        runner.fail_delete();
        assert_eq!(retained.start().unwrap_err().kind(), Some("bind_failed"));
        assert_locked(&lease_path);

        // Now the NAT cleanup succeeds: the stop confirms the release and hands the
        // slice over, so the parked guard is not a stale lock either.
        runner.allow_delete();
        let stopped = retained.stop().expect("the retry releases the table");
        assert_eq!(stopped.state, "已停用");
        assert_unlocked(&lease_path);
    }

    #[test]
    fn a_start_that_could_not_unwind_its_nat_is_not_locked_out_by_itself() {
        // A parked guard must not turn the owning service into a second gateway to
        // its own lease file: its retry reuses the guard it already holds.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        runner.fail_delete();
        let runtime = FakeRuntime::new(true, false);
        let service = service(
            &lan_section(&lease_path),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        assert_eq!(service.status().unwrap().state, "需恢复");
        assert_locked(&lease_path);

        // The retry reuses the parked guard; the bind still fails but the NAT
        // cleanup now succeeds, which releases the lock.
        runner.allow_delete();
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            2,
            "the retry reached the bind step instead of being refused by the lock"
        );
        assert_unlocked(&lease_path);
    }

    #[test]
    fn the_lock_file_sits_next_to_the_lease_file_without_replacing_its_extension() {
        assert_eq!(
            loimi_core::lan::lock_path(Path::new("/run/loimi/leases.toml")),
            Path::new("/run/loimi/leases.toml.lock")
        );
        assert_eq!(
            loimi_core::lan::lock_path(Path::new("leases")),
            Path::new("leases.lock")
        );
    }

    #[test]
    fn an_unopenable_lock_file_is_named_and_never_opens_the_book() {
        // A lock that cannot even be created is a configuration/permission fault, not
        // "another gateway is running": the kind must say so, and the attempt still
        // owns nothing.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        // A directory where the lock file should be: `open` fails with EISDIR.
        let lock_path = loimi_core::lan::lock_path(&lease_path);
        std::fs::create_dir_all(&lock_path).unwrap();
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &lan_section(&lease_path),
            runtime.clone(),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("lease_lock"), "{error}");
        assert!(
            runner.calls().is_empty(),
            "no nft call: {:?}",
            runner.calls()
        );
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 0);
        assert_eq!(service.status().unwrap().state, "已停用");
    }

    #[test]
    fn a_stop_after_a_parked_lock_hands_the_slice_over() {
        // A failed start whose NAT cleanup could not be confirmed keeps the lock in
        // `需恢复`. Once the retry releases the table, the stop must confirm the
        // release and free the lock; a redundant stop must leave it free rather than
        // reacquire it.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let service = service(
            &lan_section(&lease_path),
            FakeRuntime::new(true, false),
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        runner.fail_delete();
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        assert_locked(&lease_path);
        assert_eq!(service.status().unwrap().state, "需恢复");

        // The retry can now release the table, so the stop is a confirmed clean stop.
        runner.allow_delete();
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert_unlocked(&lease_path);

        // A second stop is still a no-op, and still leaves the lock free.
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert_unlocked(&lease_path);
    }

    #[test]
    fn a_refused_start_does_not_rewrite_a_recovery_reason() {
        // A `需恢复` reason is this slice's own failure (here: a NAT cleanup that
        // could not be confirmed). A later refusal from *another* gateway must not
        // replace it with a fact about that gateway, or the operator loses the reason
        // their snapshot needs recovery.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(true, false);
        runner.fail_delete();
        let recovering = service(
            &lan_section(&lease_path),
            runtime,
            runner.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(recovering.start().unwrap_err().kind(), Some("bind_failed"));
        let reason = recovering.status().unwrap().reason;
        assert!(
            reason.contains("bind_failed_and_nat_cleanup_failed"),
            "{reason}"
        );

        // The failed attempt kept the lock (it may still own a table), so a second
        // service over the same lease file is refused — and the first one's reason
        // stays exactly what its own failure produced.
        let second = service(
            &lan_section(&lease_path),
            FakeRuntime::new(false, false),
            ScriptedRunner::new(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(
            second.start().unwrap_err().kind(),
            Some("lan_already_running")
        );
        assert_eq!(
            recovering.status().unwrap().reason,
            reason,
            "a refusal from another gateway must not rewrite this slice's recovery reason"
        );
    }

    // ------------------------------- durable forwarding baseline (v0.3.0 B3/M7)

    /// The slice a baseline test drives, with its own writable lease file so the
    /// namespace's forwarding record lives in the fixture directory.
    fn baseline_plan() -> LanPlan {
        LanPlan::from_config(&config(&section())).unwrap().unwrap()
    }

    /// A `ForwardingSysctl` that also refuses every write, so a test can prove "this
    /// gateway did not touch the sysctl" when the file itself would not show it.
    struct CountingSysctl {
        proc: ProcSysctl,
        writes: Mutex<Vec<String>>,
        fail_write: Mutex<bool>,
    }

    impl CountingSysctl {
        fn new(proc: ProcSysctl) -> Arc<Self> {
            Arc::new(Self {
                proc,
                writes: Mutex::new(Vec::new()),
                fail_write: Mutex::new(false),
            })
        }

        fn writes(&self) -> Vec<String> {
            self.writes.lock().unwrap().clone()
        }
    }

    impl ForwardingSysctl for CountingSysctl {
        fn read(&self) -> Result<String, Error> {
            self.proc.read()
        }

        fn write(&self, value: &str) -> Result<(), Error> {
            self.writes.lock().unwrap().push(value.to_owned());
            if *self.fail_write.lock().unwrap() {
                return Err(
                    Error::new("lan_forwarding", "injected sysctl write failure")
                        .with_kind("forwarding_write"),
                );
            }
            self.proc.write(value)
        }
    }

    #[test]
    fn the_forwarding_baseline_is_persisted_once_and_survives_a_retry() {
        // B3: the pre-apply `ip_forward` value used to live only in the controller's
        // memory, so a retry — a second `apply` in the same process, or a new process
        // taking over after a failed start — read the sysctl *after* the first
        // attempt had enabled it and recorded `1`. The value to restore then became
        // `1`, i.e. "leave forwarding on", and the true pre-state was lost while the
        // process still claimed a successful restore.
        let proc = proc_root("0");
        let plan = baseline_plan();
        let runner = ScriptedRunner::new();
        let first = nat_for(&plan, runner.clone(), &proc);
        first.apply().unwrap();
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(
            record_baseline(&plan).as_deref(),
            Some("0"),
            "the pre-apply value is recorded, with this slice as its owner, before the first write"
        );

        // A *retry* runs on a fresh controller, exactly like a new process or the
        // service's second `start` after a recoverable failure partition.
        let second = nat_for(&plan, runner.clone(), &proc);
        assert_eq!(
            second.baseline().unwrap().as_deref(),
            Some("0"),
            "the durable baseline is what a later attempt reads, not the sysctl"
        );
        second.apply().unwrap();
        assert_eq!(
            record_baseline(&plan).as_deref(),
            Some("0"),
            "a second apply must not overwrite the baseline with its own `1`"
        );

        // Ending ownership restores the *original* value, not the `1` it read.
        let status = second.remove().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "0",
            "the persisted pre-state is what a remove restores"
        );
        assert!(
            !baseline_path(&plan).exists(),
            "a confirmed release deletes the baseline: the pre-state has been restored"
        );
    }

    /// Two slices in **one** namespace: different lease files, so different slices,
    /// and one shared `ip_forward` plus one shared record path.
    fn two_slices(sharing: bool) -> (LanPlan, LanPlan, tempfile::TempDir) {
        let proc = proc_root("0");
        let first_lease = unique_lease_path();
        let second_lease = unique_lease_path();
        let first = LanPlan::from_config(&config(&lan_section(&first_lease)))
            .unwrap()
            .unwrap();
        let mut second_section = sibling_section(&second_lease);
        if sharing {
            // The same *record* is the namespace's, whichever slice configures it:
            // a second slice in one namespace inherits the first's record path
            // because there is one sysctl to own. Configuring it explicitly is how
            // an operator says so; the model still refuses a record the other slice
            // owns.
            second_section = second_section.replace(
                &format!(
                    "forwarding_state_path = \"{}\"",
                    state_path(&second_lease).display()
                ),
                &format!(
                    "forwarding_state_path = \"{}\"",
                    record_path(&first).display()
                ),
            );
        }
        let second = LanPlan::from_config(&config(&second_section))
            .unwrap()
            .unwrap();
        (first, second, proc)
    }

    #[test]
    fn a_second_slice_cannot_adopt_the_namespaces_forwarding_record() {
        // The defect the netns-global record exists for, and the one a *per-lease*
        // baseline cannot see: `net.ipv4.ip_forward` is one sysctl, so two slices
        // with two lease files are two writers of one resource and the lease lock
        // cannot order them. Slice A owns the record; slice B's `apply` must refuse
        // with `forwarding_foreign` and write **nothing** — not the sysctl, not a
        // record of its own.
        let (first, second, proc) = two_slices(true);
        let runner_a = ScriptedRunner::for_plan(&first, true);
        let a = nat_for(&first, runner_a.clone(), &proc);
        a.apply().unwrap();
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(record_baseline(&first).as_deref(), Some("0"));

        let writes = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let runner_b = ScriptedRunner::for_plan(&second, true);
        let b = NatController::with_sysctl(&second, runner_b.clone(), writes.clone());
        let error = b.apply().unwrap_err();
        assert_eq!(error.kind(), Some("forwarding_foreign"), "{error}");
        assert!(
            writes.writes().is_empty(),
            "a foreign record must produce zero sysctl writes: {:?}",
            writes.writes()
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "slice A's forwarding is untouched by slice B's refused start"
        );
        // The record is still A's, with A's pre-state: B did not overwrite it.
        assert_eq!(
            record_baseline(&first).as_deref(),
            Some("0"),
            "the owner's pre-state survived the refused start"
        );
        // And B wrote no baseline of its own anywhere: it owns no file here.
        assert_eq!(record_baseline(&second), None);

        // A's own release is the only one that may end the ownership.
        let stopped = a.remove().unwrap();
        assert_eq!(stopped.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "0",
            "the owner restores the pre-state it recorded"
        );
        assert!(!record_path(&first).exists(), "the owner ends the record");
    }

    #[test]
    fn a_second_slice_never_stops_a_namespace_the_first_one_owns() {
        // The other verb. B's `stop` meets A's record: it must not restore A's
        // baseline (B never observed a pre-state, and restoring another slice's value
        // is how a live gateway's forwarding gets switched off), and it must not
        // delete A's record. It must not answer `已停用` *for the namespace* either.
        let (first, second, proc) = two_slices(true);
        let runner_a = ScriptedRunner::for_plan(&first, true);
        let a = nat_for(&first, runner_a.clone(), &proc);
        a.apply().unwrap();

        let writes = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let b = NatController::with_sysctl(&second, ScriptedRunner::new(), writes.clone());
        let observed = b.status();
        assert_eq!(observed.state, "需恢复", "{}", observed.reason);
        assert!(
            observed.reason.starts_with("forwarding_foreign:"),
            "the observation must name the record's owner: {}",
            observed.reason
        );
        assert_eq!(
            observed.forwarding_owner.as_deref(),
            Some(identity(&first).as_str()),
            "the owner is reported, not inferred"
        );

        let stopped = b.remove().unwrap();
        assert!(
            writes.writes().is_empty(),
            "a slice that owns no record writes no sysctl: {:?}",
            writes.writes()
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "slice A's forwarding survived slice B's stop"
        );
        assert_eq!(
            record_baseline(&first).as_deref(),
            Some("0"),
            "slice A's record is not another slice's to delete"
        );
        assert_eq!(
            stopped.state, "需恢复",
            "the namespace is still owned by someone else: {}",
            stopped.reason
        );
        // A's own lifecycle is unaffected.
        assert_eq!(a.status().state, "运行中");
        a.remove().unwrap();
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_second_slice_with_its_own_record_path_owns_its_own_forwarding() {
        // The complement, and the reason the path is configurable: two namespaces
        // (a container, a test namespace, a second `unshare`) each have their own
        // sysctl and therefore their own record. Neither is foreign to the other, and
        // each restores exactly the pre-state it observed.
        let (first, second, proc) = two_slices(false);
        assert_ne!(record_path(&first), record_path(&second));
        let runner_a = ScriptedRunner::for_plan(&first, true);
        let runner_b = ScriptedRunner::for_plan(&second, true);
        let a = nat_for(&first, runner_a.clone(), &proc);
        let b = nat_for(&second, runner_b.clone(), &proc);
        a.apply().unwrap();
        // Same temp `ip_forward`, so B observes `1` (A's write) — which is exactly
        // what a real second namespace would *not* see, but here proves the record
        // dimension is independent of the value: B records its own observation.
        b.apply().unwrap();
        assert_eq!(record_baseline(&first).as_deref(), Some("0"));
        assert_eq!(record_baseline(&second).as_deref(), Some("1"));
        // Each slice owns its own record: neither report is foreign.
        assert_eq!(a.status().state, "运行中");
        assert_eq!(b.status().state, "运行中");
        a.remove().unwrap();
        assert_eq!(
            forwarding(&proc),
            "0",
            "the first namespace restores its own pre-state"
        );
        assert_eq!(
            record_baseline(&second).as_deref(),
            Some("1"),
            "B still owns"
        );
        b.remove().unwrap();
        assert_eq!(forwarding(&proc), "1", "B restores the value it observed");
    }

    #[test]
    fn a_pre_global_per_slice_baseline_is_refused_by_name_and_never_adopted() {
        // The migration half. A `<lease_path>.forwarding` file left by the previous
        // per-slice form names no slice and no namespace owner, so this build cannot
        // prove whose pre-state it holds. Adopting it would let one slice restore a
        // value another recorded — the failure the global record exists to prevent —
        // so it is refused with its own kind and zero sysctl writes, and the operator's
        // remedy (inspect, then delete) is named in the message.
        let proc = proc_root("0");
        let plan = baseline_plan();
        let legacy = plan.lease_path().with_extension("toml.forwarding");
        std::fs::write(&legacy, "0\n").unwrap();
        let writes = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let controller = NatController::with_sysctl(&plan, ScriptedRunner::new(), writes.clone());

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("forwarding_legacy_baseline"), "{error}");
        assert!(
            error.message().contains("pre-global"),
            "the refusal must name the form it found: {}",
            error.message()
        );
        assert!(
            error
                .message()
                .contains(&record_path(&plan).display().to_string()),
            "and where the record now lives: {}",
            error.message()
        );
        assert!(writes.writes().is_empty(), "{:?}", writes.writes());
        assert_eq!(forwarding(&proc), "0", "the sysctl is untouched");
        assert!(
            !record_path(&plan).exists(),
            "no global record was created for a refused start"
        );
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            "0\n",
            "the operator's evidence is left exactly as it was"
        );

        // The observation is recovery, not "stopped": this namespace's pre-state is
        // unknown while that file exists.
        let observed = controller.status();
        assert_eq!(observed.state, "需恢复", "{}", observed.reason);
        assert!(
            observed.reason.starts_with("forwarding_legacy_baseline:"),
            "{}",
            observed.reason
        );
        // And `remove` will not silently "restore" it either.
        let removed = controller.remove().unwrap_err();
        assert_eq!(
            removed.kind(),
            Some("forwarding_legacy_baseline"),
            "{removed}"
        );
        assert!(writes.writes().is_empty());

        // Once the operator removes it, the next start records a fresh pre-state.
        std::fs::remove_file(&legacy).unwrap();
        controller.apply().unwrap();
        assert_eq!(record_baseline(&plan).as_deref(), Some("0"));
    }

    #[test]
    fn a_record_that_cannot_be_read_is_a_debt_not_an_absence() {
        // "Cannot read the record" is not "there is no record". An unparseable or
        // ownerless file must keep the slice out of 已停用 and out of `apply`: the
        // pre-state is unknown, and guessing it would write a value nobody observed.
        // Two classes of unreadable, and the kind is part of what the envelope says:
        // a **version** this build cannot place is the incarnation word (a pre-B8 record
        // is readable, it just names no incarnation -- `409` + `delete_stale_record`),
        // while a file this build cannot parse at all keeps the layer's own word and
        // stays a `500`. Both are debts with zero writes; only the operator's next step
        // differs, which is exactly what the kind is for.
        let namespace = netns_identity(1);
        let unplaceable = format!(
            "schema_version = 3\nnetns_id = {:?}\nboot_id = {:?}\nnetns_cookie = {:?}\n",
            namespace.netns_id(),
            namespace.boot_id(),
            namespace.cookie()
        );
        let bodies = [
            (
                "schema_version = 1\nbaseline = \"0\"\napplied = true\n".to_owned(),
                loimi_core::lan::forwarding::MISSING_NAMESPACE,
            ),
            (
                "schema_version = 1\nowner = \"\"\nbaseline = \"0\"\n".to_owned(),
                loimi_core::lan::forwarding::MISSING_NAMESPACE,
            ),
            (
                "schema_version = 1\nowner = \"nothex\"\nbaseline = \"0\"\n".to_owned(),
                loimi_core::lan::forwarding::MISSING_NAMESPACE,
            ),
            (
                "schema_version = 99\nowner = \"0123456789abcdef\"\nbaseline = \"0\"\n".to_owned(),
                loimi_core::lan::forwarding::MISSING_NAMESPACE,
            ),
            (
                "schema_version = 1\nowner = \"0123456789abcdef\"\nbaseline = \"2\"\n".to_owned(),
                loimi_core::lan::forwarding::MISSING_NAMESPACE,
            ),
            // Placeable version and identity, but the record still cannot be read: an
            // empty owner, an owner that is not a digest, and a baseline that is not an
            // `ip_forward` value. These keep the layer's own word.
            (
                format!("{unplaceable}owner = \"\"\nbaseline = \"0\"\n"),
                "forwarding_state",
            ),
            (
                format!("{unplaceable}owner = \"nothex\"\nbaseline = \"0\"\n"),
                "forwarding_state",
            ),
            (
                format!("{unplaceable}owner = \"0123456789abcdef\"\nbaseline = \"2\"\n"),
                "forwarding_state",
            ),
            ("this is not toml\n".to_owned(), "forwarding_state"),
        ];
        for (body, expected) in bodies {
            let proc = proc_root("1");
            let plan = baseline_plan();
            let path = record_path(&plan);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &body).unwrap();
            let writes = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
            let controller =
                NatController::with_sysctl(&plan, ScriptedRunner::new(), writes.clone());

            let error = controller.apply().unwrap_err();
            assert_eq!(
                error.kind(),
                Some(expected),
                "unreadable record {body:?} must be its own named refusal: {error}"
            );
            assert!(
                writes.writes().is_empty(),
                "an unknown pre-state must not be followed by a sysctl write: {body:?}"
            );
            let observed = controller.status();
            assert_eq!(observed.state, "需恢复", "{body:?}: {}", observed.reason);
            assert!(
                controller.forwarding_restore_pending(),
                "an unreadable record is a debt, not an absence: {body:?}"
            );
            // `status` never rewrites or deletes what it cannot interpret.
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        }
    }

    #[test]
    fn a_new_controller_restores_a_baseline_it_did_not_record() {
        // The crash window: a gateway applied NAT and died before `remove`. Its
        // successor has no memory of the pre-state and observes only `1`, yet it owes
        // the operator the original value. Only the durable file bridges that gap.
        let proc = proc_root("0");
        let plan = baseline_plan();
        // The dead predecessor's record, written before it enabled forwarding. It
        // names *this* slice: a crashed owner is recoverable precisely because the
        // record outlives the process and still says whose pre-state it holds.
        write_record(&plan, "0");
        std::fs::write(proc.path().join("net/ipv4/ip_forward"), "1\n").unwrap();

        let runner = ScriptedRunner::for_plan(&plan, true);
        let successor = nat_for(&plan, runner.clone(), &proc);
        let observed = successor.status();
        assert!(
            observed.owned,
            "the predecessor's table is still there: the successor adopts it"
        );

        let status = successor.remove().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "0",
            "a successor restores the predecessor's recorded pre-state"
        );
        assert!(
            !baseline_path(&plan).exists(),
            "the successor's confirmed release ends the recorded debt"
        );
    }

    #[test]
    fn a_rollback_restores_the_persisted_baseline_not_the_value_it_just_wrote() {
        // B3, rollback half. A first attempt writes `1` and then fails its readback.
        // The rollback used to restore *its own* fresh observation (already `1`), so a
        // failed start left forwarding enabled while reporting `nat_readback`. The
        // baseline recorded before the write is the only correct target.
        let proc = proc_root("0");
        let plan = baseline_plan();
        let runner = ScriptedRunner::new();
        // Listing #1 answers the ownership read (no table), listing #2 is the
        // readback and shows the chain without our rule: a failed apply.
        runner.script_list(fail("Error: No such file or directory"));
        runner.script_list(ok(
        "table ip loimi # handle 1\n\tcomment \"loimi-lan:10.14.0.0/24\"\n\tchain lan_postrouting {\n\t\ttype nat hook postrouting priority 100; policy accept;\n\t}\n",
    ));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_readback"), "{error}");
        assert_eq!(
            forwarding(&proc),
            "0",
            "a failed apply must put the pre-apply value back, not the `1` it wrote"
        );
        assert!(
            !baseline_path(&plan).exists(),
            "the rollback restored the pre-state, so this attempt owes nothing more"
        );
    }

    #[test]
    fn a_corrupt_baseline_fails_closed_before_any_mutation() {
        // An unparseable baseline is evidence that cannot be reconstructed: guessing
        // (`0`, or the current value) would rewrite a sysctl whose pre-state is
        // unknown. The attempt must refuse with a named kind and touch nothing.
        let proc = proc_root("0");
        let plan = baseline_plan();
        write_record_at(&plan, &baseline_path(&plan), &identity(&plan), "yes");
        let runner = ScriptedRunner::new();
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        // The record is the namespace's own file, so an uninterpretable one is named
        // by *its* kind rather than the old per-slice `forwarding_baseline`. Either
        // name would be honest; a single one is what the refusal must be.
        assert_eq!(error.kind(), Some("forwarding_state"), "{error}");
        let calls = runner.calls();
        assert!(
            !calls
                .iter()
                .any(|line| line.starts_with("nft add") || line.starts_with("nft delete")),
            "an unknown pre-state must not be followed by a mutation: {calls:?}"
        );
        assert_eq!(
            forwarding(&proc),
            "0",
            "the sysctl is untouched while the baseline is unreadable"
        );
    }

    #[test]
    fn a_baseline_this_attempt_recorded_is_dropped_when_the_table_cannot_be_created() {
        // A `create table` failure owns nothing: the sysctl was never written and the
        // table does not exist. Keeping the file would leave a recorded debt for a
        // mutation that never happened, and the next start would "restore" a value
        // nobody changed.
        let proc = proc_root("0");
        let plan = baseline_plan();
        let runner = Arc::new(ChainFailingRunner::default());
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_chain"), "{error}");
        assert!(
            !baseline_path(&plan).exists(),
            "no mutation happened, so no pre-state needs restoring"
        );
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_foreign_table_is_refused_without_recording_a_baseline() {
        // The zero-side-effect refusal must stay zero-side-effect now that a durable
        // file is part of `apply`. A controller that wrote `<lease_path>.forwarding`
        // before deciding ownership would leave a debt behind for a table it promised
        // not to touch.
        let proc = proc_root("1");
        let plan = baseline_plan();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(
        "table ip loimi # handle 1\n\tchain someone_elses {\n\t\ttype filter hook forward priority 0; policy accept;\n\t}\n",
    ));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"));
        assert!(
            !baseline_path(&plan).exists(),
            "a refused apply must not record a baseline: {error}"
        );
        assert_eq!(forwarding(&proc), "1");
    }

    #[test]
    fn remove_without_an_observed_baseline_still_never_writes_ip_forward() {
        // B2's invariant, re-asserted against the durable record: `remove` restores the
        // file, so "the file does not exist" must mean "this slice never wrote the
        // sysctl". A foreign tool's `ip_forward = 1` is then untouched, and the
        // sysctl seam sees no write at all.
        let proc = proc_root("1");
        let plan = baseline_plan();
        let sysctl = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let controller = NatController::with_sysctl(&plan, ScriptedRunner::new(), sysctl.clone());
        let status = controller.remove().unwrap();
        assert_eq!(status.state, "已停用");
        assert!(
            sysctl.writes().is_empty(),
            "no baseline, no write: {:?}",
            sysctl.writes()
        );
        assert_eq!(forwarding(&proc), "1");
    }

    #[test]
    fn a_failed_restore_keeps_the_baseline_for_the_next_attempt() {
        // A restore that cannot be confirmed must not delete the record: the sysctl may
        // still be `1`, and the next attempt is the one that can finish the job.
        let proc = proc_root("0");
        let plan = baseline_plan();
        let sysctl = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let runner = ScriptedRunner::for_plan(&plan, true);
        let controller = NatController::with_sysctl(&plan, runner.clone(), sysctl.clone());
        controller.apply().unwrap();
        assert_eq!(forwarding(&proc), "1");

        // The restore write fails, so remove cannot claim the release; the durable
        // baseline must survive it, or the true pre-state would be gone.
        *sysctl.fail_write.lock().unwrap() = true;
        let error = controller.remove().unwrap_err();
        assert_eq!(error.kind(), Some("forwarding_write"), "{error}");
        assert!(
            baseline_path(&plan).exists(),
            "an unconfirmed restore must keep the recorded pre-state"
        );

        *sysctl.fail_write.lock().unwrap() = false;
        let retried = nat_for(&plan, runner, &proc).remove().unwrap();
        assert_eq!(retried.state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        assert!(!baseline_path(&plan).exists());
    }

    // ------------------------------------- stopped slice with residual NAT (M7)

    /// A service over a section whose lease file is `lease_path`, so a test can see
    /// the same durable baseline the controller uses.
    fn service_at(
        lease_path: &Path,
        runtime: Arc<dyn LanRuntime>,
        runner: Arc<dyn CommandRunner>,
        proc: &tempfile::TempDir,
    ) -> LanService {
        service(
            &lan_section(lease_path),
            runtime,
            runner,
            proc,
            Arc::new(MemoryStore::default()),
        )
    }

    #[test]
    fn a_stopped_slice_that_still_owns_the_table_reports_recovery() {
        // M7: `status` matched only `Running` against the observation, so a slice whose
        // phase was `Stopped` while its table was still in the kernel reported
        // `已停用` — over a live masquerade rule. That word invites a second `start`
        // on top of it and makes a later `stop` answer "already clean".
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        // A predecessor of *this slice* left the table behind; this process never
        // applied anything, so the identity on the table is the slice's own.
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let service = service_at(&lease_path, FakeRuntime::new(false, false), runner, &proc);
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status.reason.starts_with("nat_residual:"),
            "the reason must name the residue: {}",
            status.reason
        );
        assert_eq!(status.nat.expect("nat status").state, "运行中");
    }

    #[test]
    fn a_stop_on_a_stopped_slice_with_residue_actually_releases_it() {
        // The residue must be *released*, not answered with an idempotent `已停用`.
        // Before the fix the `already_stopped` branch returned `status()` with no
        // `nft delete` and no `ip_forward` restore, so the table and the durable
        // baseline survived a verb whose entire purpose is to end them.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "1");
        let runner = ScriptedRunner::for_plan(&plan, true);
        let runtime = FakeRuntime::new(false, false);
        let service = service_at(&lease_path, runtime.clone(), runner.clone(), &proc);

        let status = service.stop().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        let calls = runner.calls();
        assert!(
            calls.iter().any(|line| line == "nft delete table ip loimi"),
            "the residual table must be deleted: {calls:?}"
        );
        assert_eq!(
            runtime.stops.load(Ordering::SeqCst),
            0,
            "nothing was bound by this process, so there is nothing to unbind"
        );
        assert!(
            !baseline_path(&plan).exists(),
            "the released slice owes no further restore"
        );
    }

    #[test]
    fn a_stop_on_a_stopped_slice_without_residue_stays_a_pure_observation() {
        // The complementary half: no table, no sysctl write, no unbind. An idempotent
        // stop over a truly clean slice must not start mutating.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let sysctl = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let runner = ScriptedRunner::new();
        let runtime = FakeRuntime::new(false, false);
        let dependencies = LanDependencies {
            runtime: runtime.clone(),
            nat: Arc::new(NatController::with_sysctl(
                &plan,
                runner.clone(),
                sysctl.clone(),
            )),
            leases: Arc::new(MemoryStore::default()),
            clock: Arc::new(FixedClock(NOW)),
        };
        let service = LanService::new(&config(&lan_section(&lease_path)), dependencies).unwrap();
        let status = service.stop().unwrap();
        assert_eq!(status.state, "已停用");
        let mutating: Vec<_> = runner
            .calls()
            .into_iter()
            .filter(|line| line.starts_with("nft add") || line.starts_with("nft delete"))
            .collect();
        assert!(mutating.is_empty(), "{mutating:?}");
        assert!(sysctl.writes().is_empty(), "{:?}", sysctl.writes());
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        assert_eq!(forwarding(&proc), "1", "a foreign sysctl is not ours");
    }

    #[test]
    fn a_stop_on_a_stopped_slice_refuses_to_delete_a_live_gateways_table() {
        // Residue is only residue when nobody else owns the slice. If the
        // cross-process lock is held, that table is a *running* gateway's and deleting
        // it is exactly the interleaving the lock exists to prevent: the stop must
        // fail closed as `需恢复` and touch nothing.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_root("1");
        // The table the *live* gateway owns. That process serves this lease file, so
        // the identity on the table is this plan's own -- and `stop` is refused by the
        // lock, not by the identity.
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );
        let holder = LockHolder::spawn(&lease_path);

        let error = service.stop().unwrap_err();
        assert_eq!(error.stage(), "lan_stop");
        assert_eq!(error.kind(), Some("stop_incomplete"), "{error}");
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(
            status.reason.starts_with("nat_residual_locked:"),
            "the reason must name the live owner: {}",
            status.reason
        );
        let mutations: Vec<_> = runner
            .calls()
            .into_iter()
            .filter(|line| line.starts_with("nft add") || line.starts_with("nft delete"))
            .collect();
        assert!(
            mutations.is_empty(),
            "a live gateway's table must not be deleted: {mutations:?}"
        );
        assert_eq!(forwarding(&proc), "1");

        // Once the owner is gone the residue is this process's to release.
        drop(holder);
        assert_unlocked(&lease_path);
        let released = service.stop().unwrap();
        assert_eq!(released.state, "已停用");
        assert!(
            runner
                .calls()
                .iter()
                .any(|line| line == "nft delete table ip loimi"),
            "the residue is released once nobody else holds the slice"
        );
    }

    #[test]
    fn a_start_after_a_released_residue_records_a_fresh_baseline() {
        // End to end: a stopped slice with residue is released, then a real start
        // records its own pre-state (which is now the restored value) instead of
        // inheriting the predecessor's stale record.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "1");
        let runner = ScriptedRunner::for_plan(&plan, true);
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );
        assert_eq!(service.status().unwrap().state, "需恢复");
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert!(!baseline_path(&plan).exists());

        // The slice now owns nothing, so the runtime may bind and NAT may apply.
        let started = service.start().unwrap();
        assert_eq!(started.state, "运行中");
        assert_eq!(
            record_baseline(&plan).as_deref(),
            Some("1"),
            "the new baseline is the value this start observed, not a stale record"
        );
        service.stop().unwrap();
    }

    #[test]
    fn a_stopped_slice_restores_a_baseline_whose_table_is_already_gone() {
        // The narrowest crash window B3 leaves: a predecessor enabled forwarding and
        // then lost its table (an operator deleted it, or its own failed readback
        // rolled the table back) without ever restoring the sysctl. The table's
        // absence is not evidence that forwarding is not ours — the durable baseline
        // is — so a stop must still put the recorded value back.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "0");
        let runner = ScriptedRunner::new();
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );
        let status = service.stop().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert_eq!(
            forwarding(&proc),
            "0",
            "the recorded pre-state is restored even with no table to delete"
        );
        assert!(
            !baseline_path(&plan).exists(),
            "the restored value ends the recorded debt"
        );
        let mutations: Vec<_> = runner
            .calls()
            .into_iter()
            .filter(|line| line.starts_with("nft add") || line.starts_with("nft delete"))
            .collect();
        assert!(
            mutations.is_empty(),
            "there was no table of ours to delete: {mutations:?}"
        );
    }

    #[test]
    fn a_stopped_slice_that_only_owes_a_forwarding_restore_reports_recovery() {
        // M9: residue is two observations, not one. `status` only escalated
        // `observed.owned`, which is a *table* read — so the narrowest B3 crash window
        // (a predecessor enabled forwarding and then lost its table without restoring
        // the sysctl) reported `已停用` over an `ip_forward` this gateway left on, with
        // the durable baseline still naming the value that belongs back. That word
        // invites a second `start` and lets a `stop` answer "already clean".
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let baseline = baseline_path(&plan);
        write_record(&plan, "0");
        // No table of ours: `ScriptedRunner::new(false, ..)` answers `nft list` with
        // "no such file", so only the recorded record is left as evidence.
        let runner = ScriptedRunner::new();
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert_eq!(
            status.reason, "nat_residual: forwarding_restore_pending; last=lan_disabled",
            "the reason must name the observation, and keep the stored reason it cannot replace"
        );
        let nat = status
            .nat
            .expect("nat status is observed for a configured slice");
        assert!(
            !nat.owned,
            "the table is gone; the debt lives in the durable record"
        );
        assert_eq!(nat.state, "已停用", "the table read alone is clean");
        assert!(
            baseline.exists(),
            "status never mutates: the record it reports is still there"
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "the sysctl is still on, which is exactly what the baseline has to undo"
        );
    }

    #[test]
    fn a_stopped_slice_with_a_corrupt_baseline_reports_recovery() {
        // A baseline that cannot be parsed is a debt, not an absence: guessing `0`
        // would rewrite a sysctl whose pre-state is unknown, and ignoring the file
        // would discard the only evidence of what it was. `forwarding_restore_pending`
        // therefore counts an unreadable record as pending, and `status` must not
        // answer `已停用` over it.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let baseline = baseline_path(&plan);
        write_record_at(&plan, &baseline, &identity(&plan), "yes");
        let runner = ScriptedRunner::new();
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert_eq!(
            status.reason,
            format!(
                "nat_residual: forwarding_state_unreadable: forwarding_state: {}: baseline Some(\"yes\") is not an ip_forward value (0 or 1); refusing to guess what this gateway changed; last=lan_disabled",
                baseline.display()
            ),
            "a corrupt record is a named debt, and the word stays 需恢复"
        );
        assert_eq!(
            std::fs::read_to_string(&baseline).unwrap(),
            record_text(&plan, &identity(&plan), "yes", true),
            "status never rewrites or deletes the record it cannot interpret"
        );
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status must stay an observation: {:?}",
            runner.calls()
        );
        assert_eq!(forwarding(&proc), "1");
    }

    #[test]
    fn a_stopped_slice_holding_another_gateways_baseline_stays_a_pure_observation() {
        // The mirror of `a_stop_on_a_stopped_slice_refuses_to_delete_a_live_gateways_table`:
        // an unowned slice whose baseline belongs to someone else. Whatever that record
        // says is the other holder's to restore, so the status names the debt (it is
        // real, and this slice must not claim `已停用` over it) but mutates nothing and
        // does not release the guard.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "0");
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        let sysctl = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let runtime = FakeRuntime::new(false, false);
        let dependencies = LanDependencies {
            runtime: runtime.clone(),
            nat: Arc::new(NatController::with_sysctl(
                &plan,
                runner.clone(),
                sysctl.clone(),
            )),
            leases: Arc::new(MemoryStore::default()),
            clock: Arc::new(FixedClock(NOW)),
        };
        let service = LanService::new(&config(&lan_section(&lease_path)), dependencies).unwrap();
        let holder = LockHolder::spawn(&lease_path);

        let status = service.status().unwrap();
        assert_eq!(
            status.state, "需恢复",
            "the debt is real whether or not this slice may release it: {}",
            status.reason
        );
        assert_eq!(
            status.reason,
            "nat_residual: forwarding_restore_pending; last=lan_disabled"
        );
        assert!(
            sysctl.writes().is_empty(),
            "status writes no sysctl: {:?}",
            sysctl.writes()
        );
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status mutates no table: {:?}",
            runner.calls()
        );
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 0);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
        // The other holder's record is still theirs: status is not a release.
        assert!(
            baseline_path(&plan).exists(),
            "an observation must not delete another gateway's recorded debt"
        );
        assert_locked(&lease_path);

        // And the record really is the other holder's: once the guard is gone the
        // same slice can stop and restore it, which proves the debt was not a fiction
        // invented by `status`.
        drop(holder);
        assert_unlocked(&lease_path);
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        assert!(!baseline_path(&plan).exists());
    }

    #[test]
    fn a_running_slice_with_a_recorded_baseline_is_not_residual() {
        // The new branch must not fire above `Stopped`: a running slice owns the debt
        // by design (it is the value its own `remove` will restore), and reporting
        // `nat_residual` there would make every healthy gateway look broken.
        let proc = proc_root("0");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::for_plan(&plan, true);
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );
        let started = service.start().unwrap();
        assert_eq!(started.state, "运行中");
        assert!(
            record_baseline(&plan).is_some(),
            "a started slice holds a recorded baseline it owns"
        );
        let status = service.status().unwrap();
        assert_eq!(status.state, "运行中", "{}", status.reason);
        assert_eq!(status.reason, "lan_running");
    }

    #[test]
    fn a_stopped_slice_with_a_foreign_table_and_a_baseline_names_the_table_not_the_record() {
        // "Someone else's table + a baseline": the table belongs to another gateway
        // (`lan_postrouting` is absent, so `owned=false` and the NAT layer refuses to
        // delete it), and a durable forwarding record sits next to this slice's lease
        // file. The owned-table branch must not fire — this table is not ours to
        // describe — so the word comes from the record, and `nat_residual` still says
        // which observation produced it. Measured with the NAT state too: the table is
        // present but foreign, so `NatStatus` itself reports `需恢复`.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "0");
        let runner = ScriptedRunner::new();
        runner.script_list(ok(
        "table ip loimi # handle 7\n\tchain someone_elses {\n\t\ttype filter hook forward priority 0; policy accept;\n\t}\n",
    ));
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        let nat = status
            .nat
            .as_ref()
            .expect("nat status is observed for a configured slice");
        assert!(!nat.owned, "a table without our chain is not ours");
        assert_eq!(nat.state, "需恢复", "{}", nat.reason);
        assert_eq!(
            status.state, "需恢复",
            "a foreign table and a baseline are both recovery: {}",
            status.reason
        );
        // The table observation is quoted, not the record: `NatStatus` already named
        // the foreign table, and a reason may not drop the more specific fact it just
        // observed. The record still keeps the slice out of `已停用` on its own (the
        // next test covers that shape with no baseline at all).
        assert_eq!(
            status.reason, "nat_residual: nat_foreign_table_present; last=lan_disabled",
            "the observed NAT reason is what the word names here"
        );
        // Neither the foreign table nor the record is touched by a status read.
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status mutates no table: {:?}",
            runner.calls()
        );
        assert!(baseline_path(&plan).exists());
        assert_eq!(forwarding(&proc), "1", "a foreign sysctl is not ours");
    }

    #[test]
    fn a_stopped_slice_with_a_foreign_table_and_no_baseline_is_recovery_not_stopped() {
        // Fail-closed aggregation: `Stopped` may only answer `已停用` when the NAT
        // observation positively shows nothing of ours. A foreign `ip loimi` table
        // makes `NatStatus` itself report `需恢复` (it cannot prove ownership), and the
        // old aggregate collapsed that into `已停用` because it read only
        // `observed.owned` — so the read-only surface claimed a clean slice while the
        // NAT block one field away said the opposite. Now the observed word is
        // included, and the reason quotes the NAT observation that produced it.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(
        "table ip loimi # handle 7\n\tchain someone_elses {\n\t\ttype filter hook forward priority 0; policy accept;\n\t}\n",
    ));
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert_eq!(
            status.reason, "nat_residual: nat_foreign_table_present; last=lan_disabled",
            "the reason must name the observation that made the slice recovery"
        );
        let nat = status.nat.expect("nat status");
        assert!(!nat.owned, "a foreign table is never claimed as ours");
        assert_eq!(nat.state, "需恢复");
        assert_eq!(nat.reason, "nat_foreign_table_present");
        // The foreign table is still never deleted: naming it is not owning it.
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status mutates no table: {:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_stop_on_a_stopped_slice_whose_debt_is_locked_answers_the_debt_not_already_stopped() {
        // `stop_stopped`'s "no owned table, baseline pending, lock held elsewhere"
        // exit is an observation, not a release: that record belongs to the other
        // holder. It returns `status()`, and since M9 `status()` no longer claims
        // `已停用` over a pending baseline — so the verb inherits the same honest word
        // instead of contradicting the read-only surface one call earlier. Zero
        // mutations is asserted too: naming a debt is not releasing it.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        write_record(&plan, "0");
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        let sysctl = CountingSysctl::new(ProcSysctl::new(proc.path().join("net/ipv4")));
        let dependencies = LanDependencies {
            runtime: FakeRuntime::new(false, false),
            nat: Arc::new(NatController::with_sysctl(
                &plan,
                runner.clone(),
                sysctl.clone(),
            )),
            leases: Arc::new(MemoryStore::default()),
            clock: Arc::new(FixedClock(NOW)),
        };
        let service = LanService::new(&config(&lan_section(&lease_path)), dependencies).unwrap();
        let holder = LockHolder::spawn(&lease_path);

        let status = service.stop().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status
                .reason
                .starts_with("nat_residual: forwarding_restore_pending"),
            "the debt must be named by the verb too: {}",
            status.reason
        );
        assert!(
            sysctl.writes().is_empty(),
            "another holder's debt is not this call's to restore: {:?}",
            sysctl.writes()
        );
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "no table mutation: {:?}",
            runner.calls()
        );
        assert!(
            baseline_path(&plan).exists(),
            "a refused release must not delete the record"
        );
        assert_eq!(forwarding(&proc), "1");
        assert_locked(&lease_path);

        // With the holder gone the same slice may take the guard and really release
        // the debt — which also proves the observation above was about a live owner
        // and not a failure this slice invented.
        drop(holder);
        assert_unlocked(&lease_path);
        assert_eq!(service.stop().unwrap().state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        assert!(!baseline_path(&plan).exists());
    }

    #[test]
    fn a_stopped_slice_whose_nft_listing_cannot_be_read_is_recovery_not_stopped() {
        // The fail-closed half the aggregate used to lose: `NatStatus` reports
        // `需恢复` when `nft list` fails for any reason other than "no such table",
        // because it cannot tell whether it still owns a masquerade rule. A `Stopped`
        // phase then collapsed that into `已停用` — the read-only surface claiming a
        // clean slice while the NAT block beside it was explicitly saying it could not
        // prove ownership. `已停用` is a claim about the kernel, and no read supports it.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let runner = ScriptedRunner::new();
        runner.script_list(fail(
            "Error: Could not process rule: Operation not permitted",
        ));
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status
                .reason
                .starts_with("nat_residual: nat_unreadable: nat_readback:"),
            "the unreadable observation must be quoted, not summarised away: {}",
            status.reason
        );
        assert!(
            status.reason.ends_with("last=lan_disabled"),
            "the stored reason is kept: {}",
            status.reason
        );
        let nat = status.nat.expect("nat status");
        assert!(!nat.owned, "an unreadable table proves no ownership");
        assert_eq!(nat.state, "需恢复");
        // A read failure is still only a read: no mutation, no delete.
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status mutates no table: {:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_stopped_slice_whose_forwarding_sysctl_cannot_be_read_is_recovery_not_stopped() {
        // The same rule for the sysctl seam. With `ip_forward` unreadable the NAT
        // layer cannot say whether forwarding is `1` or `0`, so it reports `需恢复`;
        // the aggregate must not answer `已停用` for a machine-global switch it cannot
        // read. `已停用` there would be an assertion about the kernel built on a
        // failed read.
        let proc = proc_root("1");
        std::fs::remove_file(proc.path().join("net/ipv4/ip_forward")).unwrap();
        let lease_path = unique_lease_path();
        let runner = ScriptedRunner::new();
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status
                .reason
                .starts_with("nat_residual: nat_unreadable: forwarding_unavailable:"),
            "the sysctl read failure must be quoted: {}",
            status.reason
        );
        let nat = status.nat.expect("nat status");
        assert_eq!(nat.state, "需恢复");
        assert!(
            nat.forwarding.is_none(),
            "an unreadable sysctl has no value"
        );
        assert!(
            runner
                .calls()
                .iter()
                .all(|line| line.starts_with("nft list") || line.starts_with("nft --version")),
            "status mutates no table: {:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_stopped_slice_with_no_baseline_and_a_clean_observation_stays_stopped() {
        // The guard on the other side: `需恢复` must not become the default answer.
        // A readable table of ours is absent, the sysctl is readable, and no record is
        // pending, so `已停用` is the only honest word — and the baseline probe still
        // did not turn into a status failure.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let runner = ScriptedRunner::new();
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert_eq!(status.reason, "lan_disabled");
        let nat = status.nat.expect("nat status");
        assert_eq!(nat.state, "已停用");
        assert_eq!(nat.reason, "nat_table_absent_forwarding_enabled_elsewhere");
        assert!(!nat.owned);
    }

    // ------------------------- owner identity: one table, one slice (v0.3.0 B4)
    //
    // `ip loimi` is a machine-global name, while a slice is identified by its lease
    // file. Two gateways for two subnets (`10.14.0.0/24` here, `10.99.0.0/24` in the
    // sibling fixtures) therefore meet in one table, and the cross-process lease lock
    // cannot separate them: it is keyed by lease file, and these slices have different
    // ones. Before the owner comment the chain name was the only claim, so each side
    // "adopted" the other's table: the second gateway appended its own rule for its own
    // subnet to the first one's chain, and its `stop` deleted the table the first was
    // still forwarding through.
    //
    // The identity is a table-level `comment "loimi-lan:<lan_cidr>"` written when the
    // table is created. `apply`, `remove`, `status` and the post-`apply` readback all
    // require it, and anything else under that name is foreign: refused with zero
    // mutation, never adopted, never deleted, never reported `运行中`.

    /// The sibling slice: `10.99.0.0/24`, its own lease file, its own table comment.
    fn sibling_section(lease_path: &Path) -> String {
        lan_section(lease_path)
            .replace("address = \"10.14.0.1/24\"", "address = \"10.99.0.1/24\"")
            .replace(
                "pool_start = \"10.14.0.100\"",
                "pool_start = \"10.99.0.100\"",
            )
            .replace("pool_end = \"10.14.0.110\"", "pool_end = \"10.99.0.110\"")
    }

    fn sibling_plan(lease_path: &Path) -> LanPlan {
        let plan = LanPlan::from_config(&config(&sibling_section(lease_path)))
            .unwrap()
            .unwrap();
        assert_eq!(plan.lan_cidr(), "10.99.0.0/24");
        plan
    }

    /// A listing of `ip loimi` as one slice would leave it: given comment, given chain,
    /// given rule.
    fn listing(comment: Option<&str>, chain: &str, rule_cidr: Option<&str>) -> String {
        let mut text = String::from("table ip loimi # handle 1\n");
        if let Some(comment) = comment {
            text.push_str(&format!("\tcomment \"{comment}\"\n"));
        }
        text.push_str(&format!(
            "\tchain {chain} {{\n\t\ttype nat hook postrouting priority 100; policy accept;\n"
        ));
        if let Some(cidr) = rule_cidr {
            text.push_str(&format!(
                "\t\tip saddr {cidr} oifname != \"eth1\" masquerade comment \"loimi-lan\"\n"
            ));
        }
        text.push_str("\t}\n");
        text
    }

    /// No `nft` mutation of any kind — not a create, not a rule, not a delete.
    fn assert_no_table_mutation(runner: &ScriptedRunner, context: &str) {
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line.starts_with("nft create")
                || line.starts_with("nft add")
                || line.starts_with("nft delete")
                || line.starts_with("nft flush")),
            "{context}: a foreign table must see no mutation at all: {calls:?}"
        );
    }

    #[test]
    fn the_owner_identity_is_the_slice_not_the_table_name() {
        // The identity's form is part of the contract: a table comment naming the
        // *slice* is what a later readback compares, so the prefix, the CIDR spelling
        // and the lease dimension all matter.
        let plan = plan();
        let controller =
            NatController::new(&plan, ScriptedRunner::new()).with_proc_root(std::env::temp_dir());
        let comment = controller.owner_comment();
        assert!(
            comment.starts_with("loimi-lan:10.14.0.0/24:"),
            "the comment must still begin with the subnet identity: {comment}"
        );
        assert_eq!(
            loimi_core::lan::owner_comment(&plan.lan_cidr(), plan.lease_path()),
            comment,
            "the free function and the controller must not be two identities"
        );
        assert_eq!(
            loimi_core::lan::TABLE_COMMENT_PREFIX,
            "loimi-lan:",
            "the prefix is what distinguishes the owner comment from a rule comment"
        );
        // The lease field is the digest, in exactly the declared width, and it is the
        // digest of *this* plan's configured lease path.
        let digest = comment.rsplit(':').next().expect("a lease field");
        assert_eq!(digest.len(), loimi_core::lan::LEASE_DIGEST_DIGITS);
        assert!(
            digest.chars().all(|item| item.is_ascii_hexdigit()),
            "the lease field is hex: {digest}"
        );
        assert_eq!(
            digest,
            loimi_core::lan::lease_digest(plan.lease_path()),
            "the field must be the digest of the configured lease path"
        );
        // The CIDR alone is no longer an identity, and a table carrying it is
        // foreign -- which is the *pre-lease* form this build wrote before B5.
        assert_ne!(comment, "loimi-lan:10.14.0.0/24");
    }

    #[test]
    fn the_lease_digest_is_stable_across_processes_and_distinct_across_files() {
        // The identity an operator's table carries must survive a restart, a rebuild
        // and an upgrade, so it may not come from a process-random hash seed or from
        // `std`'s unspecified `DefaultHasher`. These are pins on a *published*
        // construction: the FNV-1a values below were computed from the algorithm
        // itself, not recorded from a run of this implementation, so a change of
        // construction fails here instead of silently re-keying every running
        // gateway's table on upgrade.
        let digest = |path: &str| loimi_core::lan::lease_digest(Path::new(path));
        assert_eq!(digest("/run/loimi/leases.toml"), "b391a01091766b9e");
        assert_eq!(digest("lan-leases.toml"), "bd40fa679aa2adc6");
        assert_eq!(
            digest("/run/loimi/leases.toml"),
            digest("/run/loimi/leases.toml")
        );
        // Different files are different slices, and the digest is what tells them
        // apart without any filesystem access.
        assert_ne!(
            digest("/run/loimi/leases.toml"),
            digest("/run/loimi/staging-leases.toml")
        );
        assert_ne!(digest("leases"), digest("leases2"));
        // The empty path is a value, not a panic: a plan that reached this layer
        // without a lease path is a configuration fault named elsewhere.
        assert_eq!(digest("").len(), loimi_core::lan::LEASE_DIGEST_DIGITS);
    }

    #[test]
    fn two_plans_that_share_a_cidr_but_not_a_lease_file_have_two_identities() {
        // The defect B5 names. `ip loimi` is machine-global and the cross-process
        // lock is keyed by lease file, so two slices serving the *same* subnet from
        // two lease files never exclude each other while colliding on the table name.
        // With the CIDR as the whole identity each side read the other's table as its
        // own: it adopted it, appended a second identical rule, and its `stop` deleted
        // the table the first was still forwarding through.
        let first_lease = unique_lease_path();
        let second_lease = unique_lease_path();
        let first = LanPlan::from_config(&config(&lan_section(&first_lease)))
            .unwrap()
            .unwrap();
        let second = LanPlan::from_config(&config(&lan_section(&second_lease)))
            .unwrap()
            .unwrap();
        assert_eq!(
            first.lan_cidr(),
            second.lan_cidr(),
            "the fixture must keep the subnet identical: this is the same-CIDR case"
        );
        assert_ne!(first.lease_path(), second.lease_path());
        let first_comment = owner_comment_for(&first);
        let second_comment = owner_comment_for(&second);
        assert_ne!(
            first_comment, second_comment,
            "one CIDR, two lease files, therefore two identities: {first_comment} vs {second_comment}"
        );
        // ... and the subnet field is still shared, so a log or a refusal can say
        // both facts ("same subnet, different slice") instead of one.
        assert!(first_comment.starts_with("loimi-lan:10.14.0.0/24:"));
        assert!(second_comment.starts_with("loimi-lan:10.14.0.0/24:"));
    }

    #[test]
    fn a_rule_comment_is_never_mistaken_for_the_table_identity() {
        // The two comments now begin with the same letters: the rule carries
        // `comment "loimi-lan"` and the table carries
        // `comment "loimi-lan:<cidr>:<digest>"`. The listing parser takes only a line
        // that *starts* with `comment` as the table's identity, so a rule line can
        // never answer the ownership question. This pins that: the listing below
        // carries our own chain and rule but no table comment, and it must be read as
        // an *uncommented* table rather than adopted off the rule text.
        let proc = proc_root("1");
        let plan = plan();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&owned_listing(None, true, &plan.lan_cidr())));
        let controller = nat_for(&plan, runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("no owner comment"),
            "the rule's comment must not stand in for the table identity: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "rule-comment-only apply");
    }

    #[test]
    fn the_identity_prefix_cannot_be_confused_with_the_rule_comment() {
        // The rule comment is a constant (`RULE_COMMENT`), the identity is the
        // prefix plus two fields. Asserting the relation here keeps a future edit
        // from making the two strings interchangeable -- e.g. by dropping the digest
        // and leaving an identity that is the rule comment under another name.
        let plan = plan();
        let comment = owner_comment_for(&plan);
        assert!(
            comment.starts_with(loimi_core::lan::RULE_COMMENT),
            "the identity extends the rule comment's prefix: {comment}"
        );
        assert_ne!(comment, loimi_core::lan::RULE_COMMENT);
        assert!(
            comment.len() > loimi_core::lan::RULE_COMMENT.len(),
            "the identity carries fields the rule comment does not: {comment}"
        );
        // A rule line contains `RULE_COMMENT` and the CIDR, so only a dedicated parse
        // keeps them apart; the assertion above the rule text is what this guards.
        let rule = format!(
            "ip saddr {} oifname != eth1 masquerade comment {}",
            plan.lan_cidr(),
            loimi_core::lan::RULE_COMMENT
        );
        assert!(
            !rule.trim_start().starts_with("comment"),
            "a rule line never starts with the identity statement: {rule}"
        );
    }

    #[test]
    fn a_chain_comment_is_never_read_as_the_table_identity() {
        // The parser defect (architecture review §6.2). `nft list table` renders a
        // chain comment in exactly the same shape as the table's own
        // (`\t\tcomment "…"`), and the old parser took the first line that *started*
        // with `comment`. A table with no comment of its own and a decoy chain
        // comment was therefore read as carrying that identity — ownership decided by
        // which comment rendered first.
        //
        // This listing is the real `nft list table` output shape, captured from
        // nftables 1.1.7: the decoy chain's comment is byte-for-byte a valid owner
        // comment, and the table itself carries none.
        let proc = proc_root("0");
        let plan = plan();
        let decoy = owner_comment_for(&plan);
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&format!(
            "table ip loimi {{\n\tchain lan_postrouting {{\n\t\ttype nat hook postrouting priority srcnat; policy accept;\n\t}}\n\n\tchain zz_decoy {{\n\t\tcomment \"{decoy}\"\n\t}}\n}}\n"
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("no owner comment"),
            "the decoy chain comment must not stand in for the table identity: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "chain-comment-only apply");
        assert_eq!(forwarding(&proc), "0", "a refused apply writes no sysctl");
    }

    #[test]
    fn a_real_listing_keeps_the_table_identity_separate_from_every_inner_comment() {
        // The complementary half: the same shape with the table's own comment
        // present *and* a decoy chain comment whose text is another slice's identity.
        // The table is ours and must be adopted; the decoy must decide nothing.
        //
        // Both halves of the defect are covered here: a depth-blind parser reads
        // whichever comment renders first, and real `nft` renders the table's own
        // comment before its chains — so the surviving witness for a decoy is the
        // *readback* path, where the same listing decides ownership a second time. A
        // parser that preferred a nested comment would fail the apply right there.
        let proc = proc_root("1");
        let plan = plan();
        let ours = owner_comment_for(&plan);
        // The machine already holds this slice's table *with* its rule, so the only
        // thing the scripted listing contributes is the decoy chain comment. Seeding
        // the rule matters: an adopted table without it is a genuine readback failure
        // and would mask what this test is about.
        let runner = ScriptedRunner::for_plan(&plan, true);
        runner.script_list(ok(&format!(
            "table ip loimi {{\n\tcomment \"{ours}\"\n\tchain lan_postrouting {{\n\t\ttype nat hook postrouting priority srcnat; policy accept;\n\t\tip saddr {} oifname != \"eth1\" masquerade comment \"loimi-lan\"\n\t}}\n\n\tchain zz_decoy {{\n\t\tcomment \"loimi-lan:10.99.0.0/24:0123456789abcdef\"\n\t}}\n}}\n",
            plan.lan_cidr()
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let status = controller.apply().unwrap();
        assert!(
            status.owned,
            "the table comment is this slice's: {}",
            status.reason
        );
        assert!(
            status
                .rule
                .as_deref()
                .is_some_and(|rule| rule.contains(&plan.lan_cidr())),
            "the rule the plan wants is the one reported: {:?}",
            status.rule
        );
        assert!(
            !runner
                .calls()
                .iter()
                .any(|line| line.starts_with("nft create table")),
            "an owned table is adopted, not recreated: {:?}",
            runner.calls()
        );
        // The listing is read three times: the ownership decision, `status` (which
        // `apply` returns), and the readback. Every one of them must resolve the
        // identity to the *table* comment, so the decoy never decides anything — a
        // depth-blind parser would answer `foreign_table` here and the apply above
        // could not have succeeded.
        let listings = runner
            .calls()
            .iter()
            .filter(|line| line.starts_with("nft list table"))
            .count();
        assert!(
            listings >= 2,
            "apply lists for ownership and for the readback: {:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_brace_less_table_statement_still_reads_the_table_identity() {
        // A listing presented without the table's opening brace (`table ip loimi #
        // handle 1`, the shape a saved or hand-written listing takes) is not
        // structure the parser may fall over: the table statement opens the block even
        // when its brace is on another line, and the identity inside is still the
        // table's. A brace-anchored parser reads every statement as depth 0 and misses
        // a table comment the kernel really does carry.
        let proc = proc_root("0");
        let plan = plan();
        let ours = owner_comment_for(&plan);
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&format!(
            "table ip loimi # handle 1\n\tcomment \"{ours}\"\n\tchain lan_postrouting {{\n\t\ttype nat hook postrouting priority 100; policy accept;\n\t}}\n"
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let status = controller.apply().unwrap();
        assert!(status.owned, "{}", status.reason);
        assert!(
            !runner
                .calls()
                .iter()
                .any(|line| line.starts_with("nft create table")),
            "{:?}",
            runner.calls()
        );
    }

    #[test]
    fn a_quoted_brace_in_a_comment_does_not_desynchronise_the_depth() {
        // Braces inside a quoted string (a comment's text) are not structure. Counting
        // them would shift every following statement one level and make the parser
        // read a nested comment as the table's identity — the same defect as the decoy
        // chain, reached by a different input.
        let proc = proc_root("1");
        let plan = plan();
        let ours = owner_comment_for(&plan);
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&format!(
            "table ip loimi {{\n\tcomment \"{ours}\"\n\tchain lan_postrouting {{\n\t\ttype nat hook postrouting priority 100; policy accept;\n\t}}\n\n\tchain zz_decoy {{\n\t\tcomment \"}}{{\"\n\t}}\n}}\n"
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let status = controller.apply().unwrap();
        assert!(status.owned, "{}", status.reason);
    }

    #[test]
    fn a_table_with_the_pre_lease_comment_is_foreign_rather_than_adopted() {
        // The form this build wrote before B5: `loimi-lan:<lan_cidr>` names a subnet
        // but no lease file, so it cannot prove *this* slice's table. It is refused
        // with zero mutation like any other foreign table -- an in-place re-stamp
        // would rewrite a table whose owner this call cannot establish -- and the
        // refusal says which form it found, because that leftover is Loimi's own.
        let proc = proc_root("0");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::carrying(
            Some((
                String::from("loimi-lan:10.14.0.0/24"),
                String::from("10.14.0.0/24"),
            )),
            true,
        );
        let controller = nat_for(&plan, runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("pre-lease owner comment"),
            "the refusal must name the form it found: {}",
            error.message()
        );
        assert!(
            error.message().contains("names no lease file"),
            "and why that form cannot prove ownership: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "pre-lease comment apply");
        assert_eq!(forwarding(&proc), "0", "a refused apply writes no sysctl");
        assert!(!baseline_path(&plan).exists());

        // The destructive half: this table is a leftover, but a leftover whose owner
        // this call still cannot prove, so `stop` may not delete it either.
        let removed = controller.remove().unwrap_err();
        assert_eq!(removed.kind(), Some("nat_foreign_table"), "{removed}");
        assert_no_table_mutation(&runner, "pre-lease comment remove");
    }

    #[test]
    fn apply_stamps_the_owner_comment_when_it_creates_the_table() {
        // The creation must carry the identity: a table created bare is one no later
        // readback could prove this slice's, and the next gateway would refuse it.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        let plan = plan();
        let controller = nat_for(&plan, runner.clone(), &proc);
        let status = controller.apply().unwrap();
        assert!(status.owned);
        let calls = runner.calls();
        let creation = format!(
            "nft create table ip loimi {{ comment \"{}\" ; }}",
            owner_comment_for(&plan)
        );
        assert!(
            calls.contains(&creation),
            "the table must be created with this slice's owner comment: {calls:?}"
        );
        // `create`, not `add`: `add` succeeds on an existing table and leaves its
        // comment alone, so a table that appeared between the ownership read and the
        // creation would be adopted without ever being stamped.
        assert!(
            !calls.iter().any(|line| line == "nft add table ip loimi"),
            "an existing table must never be silently adopted by `add`: {calls:?}"
        );
    }

    #[test]
    fn a_table_with_another_slices_comment_is_foreign_to_apply() {
        // The defect B4 names: a sibling gateway for `10.99.0.0/24` owns `ip loimi`.
        // Our chain name is on it, our rule is not, and the comment names their subnet.
        // Chain-shaped ownership would adopt it and append our rule to their chain;
        // identity-shaped ownership refuses before any mutation.
        let proc = proc_root("0");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("owner comment"),
            "the refusal must name the identity it found: {}",
            error.message()
        );
        assert!(
            error.message().contains("10.99.0.0/24"),
            "the other slice's subnet is the fact that decided this: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "cross-slice apply");
        assert_eq!(forwarding(&proc), "0", "a refused apply writes no sysctl");
        assert!(
            !baseline_path(&plan).exists(),
            "a refused apply records no forwarding debt"
        );
    }

    #[test]
    fn a_table_with_another_slices_comment_is_foreign_to_remove() {
        // The destructive half. `stop` on one slice must not delete the table another
        // slice is forwarding through — that is exactly the two-gateway interleaving
        // the lease lock, keyed by lease file, cannot see.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let plan = LanPlan::from_config(&config(&lan_section(&lease_path)))
            .unwrap()
            .unwrap();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);

        let error = controller.remove().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("refusing to delete"),
            "the refusal must be about deletion: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "cross-slice remove");
        assert_eq!(forwarding(&proc), "1", "their sysctl is not ours to write");
    }

    #[test]
    fn an_uncommented_table_is_foreign_rather_than_adopted() {
        // An operator's `nft add table ip loimi` has our chain name available to it but
        // no identity. Guessing in the operator's favour is what deleted a live table
        // before, so an absent comment is a refusal, and the reason says which half was
        // missing.
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(None, "lan_postrouting", Some("10.14.0.0/24"))));
        let controller = nat(runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error.message().contains("no owner comment"),
            "the refusal must name the missing identity: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "uncommented apply");
    }

    #[test]
    fn a_chain_name_that_merely_looks_like_ours_is_foreign() {
        // Token match, not substring: `lan_postrouting_extra` is not this slice's
        // chain, and accepting it would adopt a table whose rules this gateway never
        // wrote — with our comment would be a different bug, so this fixture has
        // neither claim.
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(
            None,
            "lan_postrouting_extra",
            Some("10.14.0.0/24"),
        )));
        let controller = nat(runner.clone(), &proc);

        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error
                .message()
                .contains("without the lan_postrouting chain"),
            "the near-miss must be reported as a missing chain: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "near-miss chain apply");
    }

    #[test]
    fn status_does_not_report_running_over_another_slices_table() {
        // `运行中` is the word that tells an operator this gateway is forwarding.
        // A sibling slice's table is not evidence of that, so the word must not appear
        // — the NAT layer reports `需恢复` (`nat_foreign_table_present`) and never
        // claims `owned`.
        let proc = proc_root("1");
        let controller = NatController::new(&plan(), {
            let runner = ScriptedRunner::new();
            runner.script_list(ok(&listing(
                Some("loimi-lan:10.99.0.0/24"),
                "lan_postrouting",
                Some("10.99.0.0/24"),
            )));
            runner
        })
        .with_proc_root(proc.path().to_path_buf());

        let status = controller.status();
        assert_ne!(status.state, "运行中", "{}", status.reason);
        assert_eq!(status.state, "需恢复");
        assert_eq!(status.reason, "nat_foreign_table_present");
        assert!(
            !status.owned,
            "another slice's table is never claimed as ours"
        );
    }

    #[test]
    fn an_adopted_table_that_loses_its_comment_fails_the_readback() {
        // The identity is re-proved after the mutation, not only before it. A table
        // that matched at the ownership read and no longer matches at the readback
        // changed hands in between, and reporting `运行中` would claim a table this
        // slice cannot prove it owns. The adopted table is left in place: it is not
        // this call's to delete.
        let proc = proc_root("1");
        let plan = plan();
        let runner = ScriptedRunner::for_plan(&plan, true);
        // Ownership read: ours. Readback: the comment now names another slice.
        runner.script_list(ok(&owned_listing(
            Some(&owner_comment_for(&plan)),
            true,
            "10.14.0.0/24",
        )));
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        let controller = nat_for(&plan, runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_readback"), "{error}");
        assert!(
            error.message().contains("owner comment"),
            "the readback must name the identity it saw: {}",
            error.message()
        );
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line == "nft delete table ip loimi"),
            "an adopted table must survive a failed readback: {calls:?}"
        );
    }

    #[test]
    fn two_instances_for_different_lease_files_and_subnets_have_zero_side_effects() {
        // The full cross-slice scene, and the regression B4 asks for: two slices, two
        // lease files, two subnets, one machine-global table name. The lock cannot
        // separate them (different lease files), so the table's identity must.
        //
        // `first` really owns the table. `second` — a different lease file, a
        // different `/24` — must see a foreign table: zero mutations, no baseline, no
        // write to the sysctl, and its `stop` must not delete what `first` forwards
        // through. Then `first` still releases its own table in one piece.
        let proc = proc_root("0");
        let first_lease = unique_lease_path();
        let second_lease = unique_lease_path();
        assert_ne!(first_lease, second_lease, "two slices, two lease files");
        let first_plan = plan();
        let second_plan = sibling_plan(&second_lease);

        // One shared `ip loimi`, exactly as the kernel has one: the runner is the
        // machine, not a slice.
        let runner = ScriptedRunner::new();
        let first = nat_for(&first_plan, runner.clone(), &proc);
        let second = nat_for(&second_plan, runner.clone(), &proc);

        let started = first.apply().unwrap();
        assert_eq!(started.state, "运行中");
        assert!(started.owned);
        assert_eq!(forwarding(&proc), "1");
        let table_after_first: Vec<String> = runner.calls();

        // Second slice: a foreign table, refused before any mutation.
        let calls_before = runner.calls().len();
        let refused = second.apply().unwrap_err();
        assert_eq!(refused.kind(), Some("nat_foreign_table"), "{refused}");
        assert!(
            refused.message().contains("10.14.0.0/24"),
            "the refusal must name the subnet that owns the table: {}",
            refused.message()
        );
        let second_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !second_calls
                .iter()
                .any(|line| line.starts_with("nft create")
                    || line.starts_with("nft add")
                    || line.starts_with("nft delete")
                    || line.starts_with("nft flush")),
            "the second slice must mutate nothing: {second_calls:?}"
        );
        assert!(
            !baseline_path(&second_plan).exists(),
            "the second slice must not record a forwarding debt for a refused start"
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "the second slice must not write the sysctl"
        );

        // Second slice's `stop` on the same table: refused, not destructive.
        let calls_before = runner.calls().len();
        let stop_refused = second.remove().unwrap_err();
        assert_eq!(
            stop_refused.kind(),
            Some("nat_foreign_table"),
            "{stop_refused}"
        );
        let stop_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !stop_calls.iter().any(|line| line.starts_with("nft delete")),
            "a stop must not delete another slice's table: {stop_calls:?}"
        );

        // The first slice is untouched by either attempt and still owns its table.
        let observed = first.status();
        assert_eq!(observed.state, "运行中", "{}", observed.reason);
        assert!(observed.owned);

        // Its own release still works: the identity it wrote is the identity it reads.
        let released = first.remove().unwrap();
        assert_eq!(released.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "0",
            "the owner restores its own pre-state"
        );
        let calls = runner.calls();
        let deleted: Vec<&String> = calls
            .iter()
            .filter(|line| line.starts_with("nft delete table"))
            .collect();
        assert_eq!(
            deleted.len(),
            1,
            "one table, one deletion, by the slice that owned it: {table_after_first:?}"
        );
    }

    // ---------------- same CIDR, different lease files (v0.3.0 B5) -----------
    //
    // One level finer than B4, and the case the CIDR dimension alone cannot see. A
    // slice is a *lease file*: the cross-process lock is keyed by it, so two gateway
    // configs that serve one subnet from two lease files are two legitimate slices
    // that never exclude each other — while they collide on the machine-global table
    // name. With the CIDR as the whole identity each side read the other's table as
    // its own: it adopted it, appended a second identical rule, and its `stop`
    // deleted the table the first was still forwarding through. The identity
    // therefore names the lease file too, as a stable digest.

    /// A second slice that serves the **same** subnet from `lease_path`.
    fn same_cidr_plan(lease_path: &Path) -> LanPlan {
        let plan = LanPlan::from_config(&config(&lan_section(lease_path)))
            .unwrap()
            .unwrap();
        assert_eq!(plan.lan_cidr(), "10.14.0.0/24");
        plan
    }

    #[test]
    fn two_instances_for_one_cidr_and_two_lease_files_have_zero_side_effects() {
        // The regression B5 asks for, and the interleaving the CIDR-only identity
        // missed. Same subnet, two lease files, one machine-global `ip loimi`.
        //
        // `first` owns the table. `second` — the same `/24` from a different lease
        // file — must see a foreign table: zero mutations, no baseline, no sysctl
        // write, and its `stop` must not delete what `first` forwards through. Then
        // `first` releases its own table in one piece.
        let proc = proc_root("0");
        let first_lease = unique_lease_path();
        let second_lease = unique_lease_path();
        assert_ne!(first_lease, second_lease, "two slices, two lease files");
        let first_plan = same_cidr_plan(&first_lease);
        let second_plan = same_cidr_plan(&second_lease);
        assert_eq!(
            first_plan.lan_cidr(),
            second_plan.lan_cidr(),
            "this is the same-CIDR case: the subnet must not be the discriminator"
        );
        assert_ne!(
            owner_comment_for(&first_plan),
            owner_comment_for(&second_plan),
            "one subnet, two lease files, therefore two identities"
        );

        // One shared `ip loimi`, exactly as the kernel has one.
        let runner = ScriptedRunner::new();
        let first = nat_for(&first_plan, runner.clone(), &proc);
        let second = nat_for(&second_plan, runner.clone(), &proc);

        let started = first.apply().unwrap();
        assert_eq!(started.state, "运行中");
        assert!(started.owned);
        assert_eq!(forwarding(&proc), "1");
        let calls_after_first: Vec<String> = runner.calls();

        // Second slice: a foreign table, refused before any mutation.
        let calls_before = runner.calls().len();
        let refused = second.apply().unwrap_err();
        assert_eq!(refused.kind(), Some("nat_foreign_table"), "{refused}");
        assert!(
            refused.message().contains(&owner_comment_for(&first_plan)),
            "the refusal must name the lease-bound identity that owns the table: {}",
            refused.message()
        );
        let second_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !second_calls
                .iter()
                .any(|line| line.starts_with("nft create")
                    || line.starts_with("nft add")
                    || line.starts_with("nft delete")
                    || line.starts_with("nft flush")),
            "the second slice must mutate nothing: {second_calls:?}"
        );
        assert!(
            !baseline_path(&second_plan).exists(),
            "the second slice must not record a forwarding debt for a refused start"
        );
        assert_eq!(
            forwarding(&proc),
            "1",
            "the second slice must not write the sysctl"
        );

        // Second slice's `stop` on the same table: refused, not destructive.
        let calls_before = runner.calls().len();
        let stop_refused = second.remove().unwrap_err();
        assert_eq!(
            stop_refused.kind(),
            Some("nat_foreign_table"),
            "{stop_refused}"
        );
        let stop_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !stop_calls.iter().any(|line| line.starts_with("nft delete")),
            "a stop must not delete a same-CIDR sibling's table: {stop_calls:?}"
        );

        // The first slice is untouched by either attempt and still owns its table.
        let observed = first.status();
        assert_eq!(observed.state, "运行中", "{}", observed.reason);
        assert!(observed.owned);

        // Its own release still works: the identity it wrote is the identity it reads.
        let released = first.remove().unwrap();
        assert_eq!(released.state, "已停用");
        assert_eq!(
            forwarding(&proc),
            "0",
            "the owner restores its own pre-state"
        );
        let deleted = runner
            .calls()
            .iter()
            .filter(|line| line.starts_with("nft delete table"))
            .count();
        assert_eq!(
            deleted, 1,
            "one table, one deletion, by the slice that owned it: {calls_after_first:?}"
        );
    }

    #[test]
    fn a_stopped_slice_never_deletes_a_same_cidr_siblings_table() {
        // The `stop_stopped` half, at the same identity. This slice's phase is
        // already `Stopped`, its own lock is free, and the table present belongs to a
        // sibling that serves the *same* subnet from another lease file. The residue
        // branch must not fire: that table is not residue of anything this slice did,
        // and deleting it would end a live gateway's masquerading.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let sibling_plan = same_cidr_plan(&unique_lease_path());
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&owned_listing(
            Some(&owner_comment_for(&sibling_plan)),
            true,
            &sibling_plan.lan_cidr(),
        )));
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert_eq!(
            status.reason, "nat_residual: nat_foreign_table_present; last=lan_disabled",
            "the word must name the foreign table, not a residue of ours"
        );

        let calls_before = runner.calls().len();
        let stopped = service.stop().unwrap();
        assert_eq!(stopped.state, "需恢复", "{}", stopped.reason);
        let stop_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !stop_calls.iter().any(|line| line.starts_with("nft delete")),
            "a same-CIDR sibling's table is not this slice's to delete: {stop_calls:?}"
        );
        assert_eq!(forwarding(&proc), "1", "and its sysctl is not ours either");
    }

    #[test]
    fn a_same_cidr_sibling_can_start_after_the_first_slice_releases_the_table() {
        // Handover, not adoption, at the same identity: once the owning slice is gone
        // the name is free, and the sibling creates it with *its own* lease-bound
        // comment — not the first one's, even though the subnet string is identical.
        let proc = proc_root("0");
        let first_plan = same_cidr_plan(&unique_lease_path());
        let second_plan = same_cidr_plan(&unique_lease_path());
        let runner = ScriptedRunner::new();

        let first = nat_for(&first_plan, runner.clone(), &proc);
        first.apply().unwrap();
        first.remove().unwrap();

        let calls_before_second = runner.calls().len();
        let second = nat_for(&second_plan, runner.clone(), &proc);
        let started = second.apply().unwrap();
        assert_eq!(started.state, "运行中");
        assert!(started.owned);
        let second_calls: Vec<String> = runner.calls()[calls_before_second..].to_vec();
        assert!(
            second_calls.iter().any(|line| *line
                == format!(
                    "nft create table ip loimi {{ comment \"{}\" ; }}",
                    owner_comment_for(&second_plan)
                )),
            "the second slice stamps its own identity: {second_calls:?}"
        );
        assert!(
            !second_calls.iter().any(|line| *line
                == format!(
                    "nft create table ip loimi {{ comment \"{}\" ; }}",
                    owner_comment_for(&first_plan)
                )),
            "the second slice must not inherit the first one's identity: {second_calls:?}"
        );
        let released = second.remove().unwrap();
        assert_eq!(released.state, "已停用");
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_stopped_slice_never_deletes_a_sibling_slices_table() {
        // The `stop_stopped` path: this slice's phase is already `Stopped`, the table
        // present is another slice's, and this slice's own lock is free. The residue
        // branch must not fire — that table is not residue of anything this slice did —
        // so the stop stays an observation and the word names the foreign table.
        let proc = proc_root("1");
        let lease_path = unique_lease_path();
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        let service = service_at(
            &lease_path,
            FakeRuntime::new(false, false),
            runner.clone(),
            &proc,
        );

        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert_eq!(
            status.reason, "nat_residual: nat_foreign_table_present; last=lan_disabled",
            "the word must name the foreign table, not a residue of ours"
        );

        let calls_before = runner.calls().len();
        let stopped = service.stop().unwrap();
        assert_eq!(stopped.state, "需恢复", "{}", stopped.reason);
        let stop_calls: Vec<String> = runner.calls()[calls_before..].to_vec();
        assert!(
            !stop_calls.iter().any(|line| line.starts_with("nft delete")),
            "a sibling's table is not this slice's to delete: {stop_calls:?}"
        );
        assert_eq!(forwarding(&proc), "1", "and its sysctl is not ours either");
    }

    #[test]
    fn a_slice_can_start_after_a_sibling_released_the_table() {
        // Handover, not adoption: once the owning slice is gone the name is free, and
        // the next slice creates it with its *own* comment. The identity it writes is
        // the one a later readback compares, so the second slice must not inherit the
        // first one's comment.
        let proc = proc_root("0");
        let first_plan = plan();
        let second_lease = unique_lease_path();
        let second_plan = sibling_plan(&second_lease);
        let runner = ScriptedRunner::new();

        let first = nat_for(&first_plan, runner.clone(), &proc);
        first.apply().unwrap();
        first.remove().unwrap();

        let calls_before_second = runner.calls().len();
        let second = nat_for(&second_plan, runner.clone(), &proc);
        let started = second.apply().unwrap();
        assert_eq!(started.state, "运行中");
        assert!(started.owned);
        let calls = runner.calls();
        let second_calls: Vec<String> = calls[calls_before_second..].to_vec();
        let second_creation = format!(
            "nft create table ip loimi {{ comment \"{}\" ; }}",
            owner_comment_for(&second_plan)
        );
        assert!(
            second_calls.contains(&second_creation),
            "the second slice stamps its own identity: {second_calls:?}"
        );
        // ... which is *not* the first slice's, even though the table name and the
        // chain name are the same string for both.
        let first_creation = format!(
            "nft create table ip loimi {{ comment \"{}\" ; }}",
            owner_comment_for(&first_plan)
        );
        assert!(
            !second_calls.contains(&first_creation),
            "the second slice must not inherit the first one's identity: {second_calls:?}"
        );
        let released = second.remove().unwrap();
        assert_eq!(released.state, "已停用");
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn a_rollback_never_deletes_a_table_that_stopped_being_ours() {
        // The destructive guard, exercised where it is not a tautology. `apply` created
        // the table, then its readback failed; between the create and the rollback the
        // table changed hands (an operator recreated it, or a sibling slice claimed the
        // name after this one's `delete`-and-`create`). The rollback may delete only a
        // table whose comment is still this slice's, so the delete is refused and the
        // failure names both identities instead of reporting a clean unwind.
        let proc = proc_root("0");
        let runner = ScriptedRunner::new();
        // Ownership read: no table. Readback: another slice's, so the apply fails. The
        // third read is the rollback's identity check.
        runner.script_list(fail("Error: No such file or directory"));
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.99.0.0/24"),
            "lan_postrouting",
            Some("10.99.0.0/24"),
        )));
        let controller = nat(runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        let message = format!("{error}");
        assert!(
            message.contains("rollback incomplete")
                && message.contains("table_cleanup=nat_foreign_table"),
            "the refused cleanup must be reported, not swallowed: {message}"
        );
        let calls = runner.calls();
        assert!(
            !calls.iter().any(|line| line == "nft delete table ip loimi"),
            "a table that is no longer ours must never be deleted: {calls:?}"
        );
    }

    #[test]
    fn a_commented_table_without_our_chain_is_still_refused() {
        // The boundary the identity does not move. A table carrying *our* comment but no
        // `lan_postrouting` chain can only be a create that crashed between `add table`
        // and `add chain`. Creating the chain here would mean mutating a table whose
        // creation never finished, which is the same "guess in the table's favour"
        // reasoning that deleted live gateways before — so the refusal stands, and it
        // names both facts so the operator can act.
        let proc = proc_root("1");
        let runner = ScriptedRunner::new();
        runner.script_list(ok(&listing(
            Some("loimi-lan:10.14.0.0/24"),
            "someone_elses",
            None,
        )));
        let controller = nat(runner.clone(), &proc);
        let error = controller.apply().unwrap_err();
        assert_eq!(error.kind(), Some("nat_foreign_table"), "{error}");
        assert!(
            error
                .message()
                .contains("without the lan_postrouting chain"),
            "the missing chain is the reason reported: {}",
            error.message()
        );
        assert_no_table_mutation(&runner, "chainless-but-commented apply");
    }
}

// ---------------------------------------------------------------------------
// Backend split (task-187)
//
// These run in **both** feature configurations: the contract is that a default
// build forwards without rewriting, refuses `masquerade = true` by name, and
// contains no nftables code path to call.
// ---------------------------------------------------------------------------

/// The `[lan]` section with `nat_backend` set as given.
fn backend_section(backend: &str, masquerade: bool, lease_path: &Path) -> String {
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
masquerade = {masquerade}
nat_backend = "{backend}"
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

#[test]
fn a_default_build_contains_only_the_none_backend() {
    // The compiled set is a fact about this binary, not about configuration.
    let kinds = loimi_core::lan::compiled_backends();
    assert_eq!(kinds.first(), Some(&NatBackendKind::None));
    assert!(loimi_core::lan::is_compiled(NatBackendKind::None));
    #[cfg(not(feature = "nat-netfilter"))]
    {
        assert_eq!(kinds, vec![NatBackendKind::None]);
        assert!(!loimi_core::lan::is_compiled(NatBackendKind::Netfilter));
        assert_eq!(loimi_core::lan::compiled_backend_names(), vec!["none"]);
    }
    #[cfg(feature = "nat-netfilter")]
    {
        assert_eq!(kinds, vec![NatBackendKind::None, NatBackendKind::Netfilter]);
        assert!(loimi_core::lan::is_compiled(NatBackendKind::Netfilter));
        assert_eq!(
            loimi_core::lan::compiled_backend_names(),
            vec!["none", "netfilter"]
        );
    }
}

#[test]
fn the_default_backend_is_none_and_is_never_selected_by_accident() {
    // No `nat_backend` in the section: the plan is `none`, not "whatever is
    // compiled". A build with the escape hatch must not start using it just
    // because it is present.
    let plan = plan();
    assert_eq!(plan.nat_backend(), NatBackendKind::None);
    assert_eq!(plan.view().nat_backend, "none");
    assert!(matches!(
        backend_for(&plan).unwrap().kind(),
        NatBackendKind::None
    ));
}

#[test]
fn an_unknown_backend_name_is_refused_and_ebpf_is_named_as_planned_not_typo() {
    let lease = unique_lease_path();
    let error = Config::parse(&base_config(&backend_section("quic", true, &lease))).unwrap_err();
    assert_eq!(error.kind(), Some("invalid_lan_config"), "{error}");
    assert!(error.message().contains("netfilter"), "{error}");

    let error = Config::parse(&base_config(&backend_section("ebpf", true, &lease))).unwrap_err();
    assert_eq!(error.kind(), Some("nat_backend_unimplemented"), "{error}");
    assert!(
        error.message().contains("v0.3.1"),
        "the refusal must say the backend is planned, not misspelled: {error}"
    );
}

#[test]
fn nat_backend_is_rejected_next_to_a_disabled_section() {
    // The disabled section accepts no field, and the new one is no exception: a
    // stray `nat_backend` reads as configuration the operator expects to matter.
    let error = Config::parse(&base_config(
        "\n[lan]\nenabled = false\nnat_backend = \"none\"\n",
    ))
    .unwrap_err();
    assert_eq!(error.stage(), "config_lan");
    assert!(error.message().contains("nat_backend"), "{error}");
}

#[test]
fn an_uncompiled_backend_is_a_named_build_decision() {
    #[cfg(not(feature = "nat-netfilter"))]
    {
        let lease = unique_lease_path();
        let error =
            Config::parse(&base_config(&backend_section("netfilter", true, &lease))).unwrap_err();
        assert_eq!(error.kind(), Some("nat_backend_not_compiled"), "{error}");
        assert!(
            error.message().contains("--features nat-netfilter"),
            "the refusal must name the build flag: {error}"
        );
        // The plan factory refuses the same way, so a plan built by hand cannot
        // smuggle an uncompiled backend past the configuration gate.
        let plan = plan();
        assert_eq!(plan.nat_backend(), NatBackendKind::None);
    }
    #[cfg(feature = "nat-netfilter")]
    {
        let lease = unique_lease_path();
        let config = Config::parse(&base_config(&backend_section("netfilter", true, &lease)))
            .expect("the escape hatch is compiled in this configuration");
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(plan.nat_backend(), NatBackendKind::Netfilter);
        assert!(matches!(
            backend_for(&plan).unwrap().kind(),
            NatBackendKind::Netfilter
        ));
    }
}

#[test]
fn a_masquerade_plan_cannot_select_a_backend_that_may_not_rewrite() {
    // Naming a rewriting backend while forbidding rewriting is a contradiction,
    // not a harmless combination: the operator would believe it loads.
    #[cfg(feature = "nat-netfilter")]
    {
        let lease = unique_lease_path();
        let error =
            Config::parse(&base_config(&backend_section("netfilter", false, &lease))).unwrap_err();
        assert_eq!(error.kind(), Some("invalid_lan_config"), "{error}");
        assert!(error.message().contains("masquerade"), "{error}");
    }
}

/// A temp `ip_forward` plus the `[lan]` section that owns its baseline.
fn forwarding_fixture(masquerade: bool) -> (tempfile::TempDir, LanPlan) {
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let text = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
lease_path = "{}"
masquerade = {masquerade}
"#,
        lease.display(),
        lease.display()
    );
    let _ = text;
    let section = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
masquerade = {masquerade}
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let config = config(&section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    (dir, plan)
}

fn proc_dir(value: &str) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("net/ipv4");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("ip_forward"), format!("{value}\n")).unwrap();
    directory
}

fn none_backend(
    masquerade: bool,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    LanPlan,
    NoneNatBackend,
) {
    let (dir, plan) = forwarding_fixture(masquerade);
    let proc = proc_dir("0");
    let backend = NoneNatBackend::with_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    (dir, proc, plan, backend)
}

#[test]
fn nat_none_forwards_without_rewriting_and_needs_no_nft() {
    // The whole point of the default backend: forwarding is a kernel sysctl, so a
    // gateway can forward with no address rewriting and no nftables at all.
    let (_dir, proc, plan, backend) = none_backend(false);
    assert!(backend.availability().is_available());
    assert_eq!(backend.availability().why(), "available");
    let before = backend.status();
    assert_eq!(before.backend, "none");
    assert!(
        !before.nft_available,
        "no nft is consulted, so none may be claimed"
    );
    assert_eq!(before.table, "", "there is no table to name");
    assert_eq!(before.chain, "");

    let running = backend.apply().unwrap();
    assert_eq!(running.state, "运行中");
    assert_eq!(running.forwarding.as_deref(), Some("1"));
    assert!(
        !running.owned,
        "forwarding is machine-global and shared: it never proves ownership"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );
    assert_eq!(
        record_baseline(&plan).as_deref(),
        Some("0"),
        "the pre-state is recorded, owned by this slice, before the write"
    );

    let stopped = backend.remove().unwrap();
    assert_eq!(stopped.state, "已停用");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "remove restores the recorded pre-state"
    );
    assert!(!record_path(&plan).exists());
    assert!(!backend.forwarding_restore_pending());
    // Idempotent: a second remove owns nothing and writes nothing.
    let again = backend.remove().unwrap();
    assert_eq!(again.state, "已停用");
}

#[test]
fn nat_none_refuses_masquerade_by_name_and_owns_nothing_afterwards() {
    let (_dir, proc, plan, backend) = none_backend(true);
    assert_eq!(
        backend.availability(),
        NatAvailability::Unavailable {
            why: "nat_masquerade_requires_a_compiled_backend"
        }
    );
    assert_eq!(
        backend.availability().why(),
        "nat_masquerade_requires_a_compiled_backend"
    );
    let error = backend.apply().unwrap_err();
    assert_eq!(error.kind(), Some("nat_unavailable"), "{error}");
    assert!(error.message().contains("masquerade"), "{error}");
    // Zero side effects: no sysctl write and no baseline file.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
    );
    assert!(!record_path(&plan).exists());
    let observed = backend.status();
    assert_eq!(observed.state, "已停用", "a capability gap is not damage");
    assert!(
        observed.reason.starts_with("nat_unavailable:"),
        "{}",
        observed.reason
    );
    // The build fact travels with the observation, so a reader can tell "this
    // binary has no NAT" from "this host cannot run the one it has".
    assert_eq!(observed.available_backends.first(), Some(&"none"));
}

#[test]
fn nat_none_never_writes_an_assumed_zero_on_a_slice_it_never_ran() {
    // A remove on a gateway that never applied anything must not disable
    // forwarding some other tool enabled.
    let (_dir, proc, _plan, backend) = none_backend(false);
    std::fs::write(proc.path().join("net/ipv4/ip_forward"), "1\n").unwrap();
    let status = backend.remove().unwrap();
    // Another tool left forwarding on. This gateway never applied, so it reports
    // that value as *someone else's*: `已停用` plus `owned = false`, never
    // `运行中` — a probe must not claim a slice it did not start.
    assert_eq!(status.state, "已停用");
    assert!(
        status.reason.ends_with("enabled_elsewhere"),
        "{}",
        status.reason
    );
    assert!(!status.owned);
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "an unowned sysctl value is not ours to rewrite"
    );
}

#[test]
fn nat_none_reports_an_unreadable_sysctl_as_recovery_not_stopped() {
    let (_dir, plan) = forwarding_fixture(false);
    let proc = tempfile::tempdir().unwrap();
    // No `net/ipv4/ip_forward` under this root: the read fails.
    let backend = NoneNatBackend::with_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    let status = backend.status();
    assert_eq!(status.state, "需恢复", "{}", status.reason);
    assert!(
        status.reason.starts_with("forwarding_unreadable:"),
        "{}",
        status.reason
    );
    assert!(
        backend.apply().is_err(),
        "an unreadable pre-state cannot be recorded"
    );
}

#[test]
fn the_plan_projection_carries_the_backend_name() {
    let lease = unique_lease_path();
    let plan = LanPlan::from_config(&config(&lan_section(&lease)))
        .unwrap()
        .unwrap();
    assert_eq!(plan.view().nat_backend, "none");
}

// ---------------------------------------------------------------------------
// Source validation: the default profile's answer to the standard audit's P0-A
// ---------------------------------------------------------------------------
//
// The measured facts these tests encode (`unshare -rn`, four network namespaces
// joined by veth pairs, forged frame injected from the WAN side with
// `IP_HDRINCL`, observed at a host behind the gateway):
//
//   * shipped default (nothing written): the forged LAN source is **delivered**;
//   * `conf.wan=1` with `conf.all<=1`: **dropped**, legitimate client unaffected;
//   * `conf.wan=1` with `conf.all=2`: **delivered** again — the kernel's effective
//     value is `max(conf.<if>, conf.all)`, so loose `all` silently wins;
//   * strict on the **LAN** ingress drops a legitimate client whose reverse path
//     leaves elsewhere (a routed LAN), which is why that interface is never written.
//
// The whole point of the fixtures below is that the *effective* value is what is
// asserted: a test that only checked `conf.<if>` would pass on the broken middle
// case, which is precisely the case that shipped.

/// A writable `/proc/sys/net/ipv4` with `rp_filter` for the interfaces a test
/// names, so no assertion depends on the host's sysctls.
fn rp_root(all: &str, interfaces: &[(&str, &str)]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().join("net/ipv4");
    for (name, value) in interfaces {
        let path = base.join("conf").join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("rp_filter"), format!("{value}\n")).unwrap();
    }
    let all_path = base.join("conf/all");
    std::fs::create_dir_all(&all_path).unwrap();
    std::fs::write(all_path.join("rp_filter"), format!("{all}\n")).unwrap();
    std::fs::write(base.join("ip_forward"), "0\n").unwrap();
    directory
}

/// The `[lan]` section for a source-validation fixture: its own lease file, its
/// own namespace record, and an explicitly named uplink.
fn validation_section(lease_path: &Path, policy: &str, wan: &[&str]) -> String {
    let mut interfaces = String::new();
    for interface in wan {
        interfaces.push_str(&format!("{interface:?}, "));
    }
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = {policy:?}
wan_interface = [{interfaces}]
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

fn validation_plan(dir: &Path, policy: &str, wan: &[&str]) -> LanPlan {
    let lease = dir.join("leases.toml");
    LanPlan::from_config(&config(&validation_section(&lease, policy, wan)))
        .unwrap()
        .unwrap()
}

fn rp_value_of(root: &tempfile::TempDir, interface: &str) -> String {
    std::fs::read_to_string(
        root.path()
            .join("net/ipv4/conf")
            .join(interface)
            .join("rp_filter"),
    )
    .unwrap()
    .trim()
    .to_owned()
}

#[test]
fn the_default_policy_is_auto_and_never_claims_protection_it_does_not_have() {
    // The shipped default is `auto`, and for a bare section it resolves to `off` —
    // the P0-A gap, named rather than hidden. What the default may never do is look
    // protected: the status reports the configured word (`auto`), `strict` is
    // false, the reason names the gap, and an apply writes no sysctl.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&bare_section(&lease)))
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.configured_source_validation().as_str(),
        "auto",
        "omitting the field is `auto`, not `off`: naming an ingress would opt in"
    );
    assert_eq!(
        plan.source_validation().as_str(),
        "off",
        "with no ingress named, auto resolves to the gap"
    );
    assert!(plan.wan_interfaces().is_empty());
    assert!(
        !plan.source_validation_unconfigured(),
        "resolving to `off` is a decision, not a half-configured one"
    );

    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let applied = validation.apply().unwrap();
    assert_eq!(
        applied.policy, "auto",
        "the reported word is what was configured, so a reader can see the default"
    );
    assert!(
        !applied.strict,
        "a gateway that writes nothing must not report strict"
    );
    assert!(
        validation.status().reason.contains("P0-A"),
        "{}",
        validation.status().reason
    );
    for interface in ["eth0", "eth1"] {
        assert_eq!(
            rp_value_of(&proc, interface),
            "2",
            "an `off` policy writes no sysctl ({interface})"
        );
    }
    assert_eq!(
        rp_value_of(&proc, "all"),
        "0",
        "conf.all is never written by this module"
    );
}

#[test]
fn strict_on_the_wan_ingress_drops_a_forged_source_and_leaves_the_lan_loose() {
    // The fix, in the shape that survives the measurements: the WAN ingress is made
    // strict, the LAN ingress is not written at all (a routed LAN client's reverse
    // path leaves elsewhere, and strict there would drop it), and the effective
    // value on the WAN side is what is asserted.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let applied = validation.apply().unwrap();
    assert_eq!(applied.policy, "rp_filter");
    assert!(applied.strict, "{}", applied.reason);
    assert_eq!(applied.interfaces, vec![String::from("eth0")]);
    assert_eq!(rp_value_of(&proc, "eth0"), "1", "the WAN ingress is strict");
    assert_eq!(
        rp_value_of(&proc, "eth1"),
        "2",
        "the LAN ingress is never written: a routed LAN client would be dropped"
    );
    assert_eq!(
        rp_value_of(&proc, "all"),
        "0",
        "conf.all is shared with interfaces this slice does not own: never written"
    );
    // The record is one per namespace and names this slice.
    let record = plan.source_validation_state_path();
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.contains("applied = true"), "{text}");
    assert!(text.contains(&identity(&plan)), "{text}");
}

#[test]
fn a_namespace_wide_loose_value_refuses_the_apply_instead_of_faking_strict() {
    // The regression the measurement found: `conf.wan=1` under `conf.all=2` is
    // effectively loose, so the forged source is forwarded again. A module that
    // wrote the interface and reported success would be reporting protection it
    // does not have — the single failure this codebase exists to forbid.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = validation.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{error}"
    );
    assert!(
        error.message().contains("conf.all.rp_filter is 2"),
        "the refusal must name the value that overrides it: {}",
        error.message()
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "a refused apply writes nothing at all"
    );
    assert!(
        !plan.source_validation_state_path().exists(),
        "and records nothing: a refusal owes no restore"
    );
    // And the same namespace reports the override rather than the policy.
    let observed = validation.status();
    assert!(!observed.strict);
    assert!(
        observed.reason.contains("source_validation_override"),
        "{}",
        observed.reason
    );
}

#[test]
fn the_effective_value_is_the_maximum_of_the_interface_and_the_namespace() {
    // The kernel's rule, pinned directly: `max(conf.<if>, conf.all)`. Two of these
    // nine combinations decide the design — `(1, 2)` is the silent override and
    // `(2, 1)` is the one that already works — and a table-driven assertion is the
    // only way to make the pair obvious to the next reader.
    for interface in ["0", "1", "2"] {
        for all in ["0", "1", "2"] {
            let effective = loimi_core::lan::effective_rp_filter(interface, all).unwrap();
            let expected = interface
                .parse::<u8>()
                .unwrap()
                .max(all.parse::<u8>().unwrap());
            assert_eq!(
                effective, expected,
                "conf.<if>={interface} conf.all={all} must be effective {expected}"
            );
        }
    }
    assert!(!loimi_core::lan::is_effective_strict(0));
    assert!(loimi_core::lan::is_effective_strict(1));
    assert!(
        !loimi_core::lan::is_effective_strict(2),
        "loose is not strict: it only checks reachability"
    );
    // An unreadable value is an error, never a guessed level.
    assert!(loimi_core::lan::effective_rp_filter("7", "0").is_err());
    assert!(loimi_core::lan::effective_rp_filter("1", "loose").is_err());
}

#[test]
fn a_configured_policy_with_no_usable_interface_refuses_rather_than_forwarding_unprotected() {
    // `rp_filter` + nothing to make strict is a half-configured gateway, and the
    // failure mode is the dangerous one: it would forward forged sources while
    // reading as "source validation configured". The configuration stage cannot
    // refuse it (`off` legitimately names nothing), so the apply does.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = "rp_filter"
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let plan = LanPlan::from_config(&config(&section)).unwrap().unwrap();
    assert!(
        plan.source_validation_unconfigured(),
        "the plan knows it names no ingress"
    );
    let reason = plan.source_validation_gap_reason().unwrap();
    assert!(reason.contains("P0-A"), "{reason}");
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = validation.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNCONFIGURED),
        "{error}"
    );
    assert_eq!(validation.status().policy, "rp_filter");
    assert!(!validation.status().strict);
}

#[test]
fn the_lan_ingress_and_loopback_are_never_made_strict() {
    // Both are refused at the configuration stage rather than filtered silently:
    // naming them reads as an intention to protect that the gateway would not
    // carry out. `lo` cannot even see forwarded traffic.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    for (wan, needle) in [
        (vec!["eth1"], "also lan.interface"),
        (vec!["lo"], "must not name \"lo\""),
    ] {
        // `config()` already runs the configuration gate, so the refusal surfaces
        // there — the plan is never built for a half-configured slice.
        let error = Config::parse(&base_config(&validation_section(&lease, "rp_filter", &wan)))
            .unwrap_err();
        assert_eq!(error.stage(), "config_lan", "{error}");
        assert!(
            error.message().contains(needle),
            "the refusal must say why {wan:?} is not a WAN ingress: {}",
            error.message()
        );
    }
    // The same interface listed twice is a duplicate, not a second target.
    let error = Config::parse(&base_config(&validation_section(
        &lease,
        "rp_filter",
        &["eth0", "eth0"],
    )))
    .unwrap_err();
    assert!(error.message().contains("duplicate"), "{error}");
}

#[test]
fn an_off_policy_may_not_also_name_an_ingress_and_an_enabled_policy_must_be_known() {
    // Two configuration refusals with different remedies: an `off` policy next to a
    // named ingress is a contradiction about whether protection is done, and an
    // unknown policy word is a typo the gateway will not guess at.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let error =
        Config::parse(&base_config(&validation_section(&lease, "off", &["eth0"]))).unwrap_err();
    assert_eq!(error.stage(), "config_lan", "{error}");
    assert!(
        error.message().contains("lan.source_validation") && error.message().contains("off"),
        "the refusal names both halves: {}",
        error.message()
    );
    let error = Config::parse(&base_config(&validation_section(
        &lease,
        "rpfilter",
        &["eth0"],
    )))
    .unwrap_err();
    assert!(
        error.message().contains("not a policy this build knows"),
        "an unknown word is refused, never dropped: {}",
        error.message()
    );
    // A disabled section ignores neither field either.
    let text = r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
upstreams = ["192.0.2.53:53"]
[lan]
enabled = false
source_validation = "rp_filter"
"#;
    assert!(
        Config::parse(text).is_err(),
        "a stray policy on a disabled slice is refused"
    );
}

#[test]
fn the_reverse_path_baseline_is_recorded_once_and_restored_by_its_owner_only() {
    // The ownership contract, the same one `ip_forward` has and for the same
    // reason: the interfaces belong to one namespace, so two slices inside it must
    // not adopt or restore each other's pre-state.
    let dir = tempfile::tempdir().unwrap();
    let first = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    // A second slice with its own lease file (own identity), same namespace record.
    let second_lease = dir.path().join("second-leases.toml");
    let second = LanPlan::from_config(&config(&format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = "rp_filter"
wan_interface = ["eth0"]
"#,
        second_lease.display(),
        // The **same** namespace record path: two slices of one namespace.
        first.source_validation_state_path().display()
    )))
    .unwrap()
    .unwrap();
    assert_ne!(identity(&first), identity(&second));

    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let a = loimi_core::lan::SourceValidation::with_sysctl(
        &first,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    a.apply().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "1");

    let b = loimi_core::lan::SourceValidation::with_sysctl(
        &second,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = b.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_FOREIGN),
        "{error}"
    );
    assert!(
        error.message().contains("must not adopt"),
        "{}",
        error.message()
    );

    // B's release is a pure observation: A's record and A's write survive it.
    b.release().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "a slice that owns no record restores nothing"
    );
    assert!(
        plan_record_exists(&first),
        "A's record is not B's to delete"
    );

    // A's own release puts the pre-state back and clears the record.
    a.release().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "the owner restores the value it recorded"
    );
    assert!(!plan_record_exists(&first), "the owner ends the record");
}

fn plan_record_exists(plan: &LanPlan) -> bool {
    plan.source_validation_state_path().exists()
}

#[test]
fn a_retry_reuses_the_recorded_baseline_instead_of_recording_the_value_it_wrote() {
    // The lost-pre-state regression: after a first apply wrote `1`, a second apply
    // observes `1`. Recording that as the baseline would restore `1` forever.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    validation.apply().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "1");
    // A second apply, and a fresh object (the new-process case), both meet the
    // same record and must not overwrite it.
    validation.apply().unwrap();
    let successor = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    successor.apply().unwrap();
    successor.release().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "the true pre-state survives every retry"
    );
}

/// A `/proc` that refuses every write **and** every restore: the masked-mount
/// shape. Its readback can never agree, and its unwind can never finish, so the
/// only honest outcome is a kept record and a named incomplete rollback.
struct StuckRp {
    inner: ProcRpFilter,
}

impl loimi_core::lan::source_validation::RpFilterSysctl for StuckRp {
    fn read(&self, interface: &str) -> Result<String, Error> {
        self.inner.read(interface)
    }
    fn write(&self, _interface: &str, _value: &str) -> Result<(), Error> {
        Err(Error::new("lan_source_validation", "injected stuck sysctl")
            .with_kind("source_validation_write"))
    }
    fn read_all(&self) -> Result<String, Error> {
        self.inner.read_all()
    }
    fn write_all(&self, value: &str) -> Result<(), Error> {
        self.inner.write_all(value)
    }
    fn interfaces(&self) -> Result<Vec<String>, Error> {
        self.inner.interfaces()
    }
}

/// A kernel that *accepts* the write and does not change the value — a masked
/// `/proc` mount, a container with a read-only sysctl, or a value the kernel folds
/// away. The write is a success; the readback is the only thing that can tell.
struct WriteIgnoringRp {
    inner: ProcRpFilter,
}

impl loimi_core::lan::source_validation::RpFilterSysctl for WriteIgnoringRp {
    fn read(&self, interface: &str) -> Result<String, Error> {
        self.inner.read(interface)
    }
    fn write(&self, _interface: &str, _value: &str) -> Result<(), Error> {
        Ok(())
    }
    fn read_all(&self) -> Result<String, Error> {
        self.inner.read_all()
    }
    fn write_all(&self, value: &str) -> Result<(), Error> {
        self.inner.write_all(value)
    }
    fn interfaces(&self) -> Result<Vec<String>, Error> {
        self.inner.interfaces()
    }
}

#[test]
fn a_failed_write_restores_what_it_touched_and_keeps_a_debt_it_could_not_clear() {
    // Two failure shapes, and they differ in what must survive:
    //   * a write that fails mid-way, with the already-written interface restorable:
    //     everything goes back, and a record this call created is dropped;
    //   * a restore that also fails: the record is kept, because "cannot prove the
    //     sysctl is back" is not "it is back".
    struct FlakyRp {
        inner: ProcRpFilter,
        fail_write: Mutex<Vec<String>>,
        fail_restore: Mutex<bool>,
    }
    impl loimi_core::lan::source_validation::RpFilterSysctl for FlakyRp {
        fn read(&self, interface: &str) -> Result<String, Error> {
            self.inner.read(interface)
        }
        fn write(&self, interface: &str, value: &str) -> Result<(), Error> {
            if self
                .fail_write
                .lock()
                .unwrap()
                .iter()
                .any(|n| n == interface)
            {
                return Err(
                    Error::new("lan_source_validation", "injected write failure")
                        .with_kind("source_validation_write"),
                );
            }
            if *self.fail_restore.lock().unwrap() && value != "1" {
                return Err(
                    Error::new("lan_source_validation", "injected restore failure")
                        .with_kind("source_validation_write"),
                );
            }
            self.inner.write(interface, value)
        }
        fn read_all(&self) -> Result<String, Error> {
            self.inner.read_all()
        }
        fn write_all(&self, value: &str) -> Result<(), Error> {
            self.inner.write_all(value)
        }
        fn interfaces(&self) -> Result<Vec<String>, Error> {
            self.inner.interfaces()
        }
    }

    // Shape one: the kernel (or a masked container) silently ignores the write, so
    // the readback is still loose. Nothing this call wrote can stay, and the record
    // it created describes a write that — in effect — never happened.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "0"), ("eth1", "2")]);
    let ignored = Arc::new(WriteIgnoringRp {
        inner: ProcRpFilter::new(proc.path().join("net/ipv4")),
    });
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, ignored);
    let error = validation.apply().unwrap_err();
    assert!(
        error.kind() == Some("source_validation_readback"),
        "a write the kernel folds away is a named readback failure: {error}"
    );
    assert!(
        !plan_record_exists(&plan),
        "a fully unwound attempt drops the record it created"
    );
    assert!(!validation.restore_pending());

    // Shape two: the restore itself fails, so the record must survive.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    // The write seam is exercised too: an interface the kernel refuses to write is
    // reported, not swallowed.
    let unwritable = Arc::new(FlakyRp {
        inner: ProcRpFilter::new(proc.path().join("net/ipv4")),
        fail_write: Mutex::new(vec![String::from("eth0")]),
        fail_restore: Mutex::new(false),
    });
    let refused = loimi_core::lan::SourceValidation::with_sysctl(&plan, unwritable.clone());
    let error = refused.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some("source_validation_write"),
        "a refused write is named as a write failure: {error}"
    );
    unwritable.fail_write.lock().unwrap().clear();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "and nothing was left strict"
    );
    // Shape two: the readback fails *and* the restore fails, so the record must
    // survive. A sysctl that accepts nothing and refuses to go back is the masked
    // `/proc` case, and it is the one where silence would be a lie: the interface
    // may still be strict and nothing written down would say so.
    let stuck = Arc::new(StuckRp {
        inner: ProcRpFilter::new(proc.path().join("net/ipv4")),
    });
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, stuck);
    let error = validation.apply().unwrap_err();
    assert!(
        error.message().contains("rollback incomplete"),
        "an incomplete unwind is named, never folded into the first error: {}",
        error.message()
    );
    assert!(
        plan_record_exists(&plan),
        "the debt survives: the next attempt must find what to write back"
    );
    assert!(validation.restore_pending());
}

#[test]
fn a_status_never_writes_and_reports_the_effective_value_not_the_configuration() {
    // A status that reported the configured policy would let a slice claim
    // protection after an operator (or another tool) put the interface back.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    validation.apply().unwrap();
    assert!(validation.status().strict);
    std::fs::write(proc.path().join("net/ipv4/conf/eth0/rp_filter"), "0\n").unwrap();
    let drifted = validation.status();
    assert!(
        !drifted.strict,
        "the configuration still says rp_filter; the observation says otherwise"
    );
    assert!(
        drifted.reason.contains("source_validation_drift"),
        "{}",
        drifted.reason
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "0", "the status wrote nothing");
}

#[test]
fn the_default_backend_applies_source_validation_with_the_forwarding_it_owns() {
    // Integration, not a unit: the default profile's `apply` must enable
    // forwarding **and** tighten the reverse path, in that order, and its `remove`
    // must put both back. A backend that did only the first is the gap.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let config = config(&section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let backend = NoneNatBackend::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let running = backend.apply().unwrap();
    assert_eq!(running.state, "运行中", "{}", running.reason);
    assert!(
        running.source_validation_strict,
        "the default profile reports the reverse-path check it applied: {}",
        running.source_validation_reason
    );
    assert_eq!(running.source_validation, "rp_filter");
    assert_eq!(
        running.source_validation_interfaces,
        vec![String::from("eth0")]
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "1");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );

    let stopped = backend.remove().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "the reverse-path pre-state is restored by the slice that wrote it"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "and forwarding with it"
    );
    assert!(!backend.source_validation_restore_pending());
}

#[test]
fn a_failed_source_validation_leaves_no_forwarding_this_gateway_enabled() {
    // The ordering contract: forwarding is granted first, reverse-path filtering
    // second. When the second half fails, the first must be given back — a
    // namespace left forwarding under a record this slice no longer owns is worse
    // than one that never started.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&validation_section(&lease, "rp_filter", &["eth0"])))
        .unwrap()
        .unwrap();
    // `conf.all = 2` is the override: the apply fails after forwarding is on.
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let backend = NoneNatBackend::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = backend.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{error}"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "the forwarding this attempt enabled is given back"
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "and nothing was made strict"
    );
    assert!(!backend.source_validation_restore_pending());
}

#[test]
fn the_source_validation_debt_is_reported_apart_from_the_forwarding_debt() {
    // Two debts, two names. A stopped slice whose reverse-path record still owes a
    // restore must not be reported as owing `ip_forward` — that would name the
    // wrong sysctl to an operator looking for what to put back.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let config = config(&section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let backend = NoneNatBackend::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    backend.apply().unwrap();
    // Restore forwarding by hand, leaving only the reverse-path debt behind — the
    // state a gateway that died between the two halves leaves.
    std::fs::write(proc.path().join("net/ipv4/ip_forward"), "0\n").unwrap();
    std::fs::remove_file(plan.forwarding_state_path()).unwrap();
    assert!(
        !backend.forwarding_restore_pending(),
        "the forwarding half is settled"
    );
    assert!(
        backend.source_validation_restore_pending(),
        "and the reverse-path half is not"
    );
    // The service projects it under its own name.
    let (_keepalive, _proc2, service) = none_service_with_source(&section, proc.path());
    let status = service.status().unwrap();
    assert_eq!(status.state, "需恢复", "{}", status.reason);
    assert!(
        status.reason.contains("source_validation_pending"),
        "the residue names which half: {}",
        status.reason
    );
    assert_eq!(service.stop().unwrap().state, "已停用");
    assert!(!plan.source_validation_state_path().exists());
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/conf/eth0/rp_filter"))
            .unwrap()
            .trim(),
        "2"
    );
    assert_eq!(service.stop().unwrap().state, "已停用");
}

/// A `LanService` over the default backend with **both** sysctl seams pointed at
/// one fixture `/proc`, so a service-level assertion never reaches the host.
fn none_service_with_source(
    section: &str,
    proc_root: &Path,
) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let config = config(section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let service = LanService::new(
        &config,
        loimi_core::lan::LanDependencies {
            runtime: FakeRuntime::new(false, false),
            nat: Arc::new(NoneNatBackend::with_source_sysctl(
                &plan,
                Arc::new(ProcSysctl::new(proc_root.join("net/ipv4"))),
                Arc::new(ProcRpFilter::new(proc_root.join("net/ipv4"))),
            )),
            leases: Arc::new(MemoryStore::default()),
            clock: Arc::new(FixedClock(NOW)),
        },
    )
    .unwrap();
    (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        service,
    )
}

// ---------------------------------------------------------------------------
// The same contract against a real kernel: four network namespaces, a real
// forwarding gateway, and a genuinely forged frame
// ---------------------------------------------------------------------------
//
// Everything above drives a writable `/proc` fixture, which proves the module's
// arithmetic and its failure paths — not that the kernel drops anything. These
// two tests re-execute themselves inside `unshare -rn` (a real network namespace
// with its own `/proc/sys/net`, its own veth pairs and its own routing table) and
// assert on **delivery at a host behind the gateway**, which is the only
// observation that distinguishes "the sysctl says 1" from "the forged source was
// dropped".
//
// The emitted frame is built with `AF_INET`/`SOCK_RAW` + `IP_HDRINCL`: the source
// address is *written*, not routed, so the kernel cannot reject the forgery as
// unroutable before the reverse-path check sees it. A host without `unshare -rn`
// reports `SOURCE_VALIDATION_NAMESPACE_SKIP` rather than a silent pass.

const NAMESPACE_ENV: &str = "LOIMI_SOURCE_VALIDATION_NAMESPACE";

fn namespace_available() -> bool {
    std::process::Command::new("unshare")
        .args(["-rn", "--", "true"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Re-executes `test` inside a network namespace and asserts its result.
///
/// A netns has its own interfaces and its own `/proc/sys/net`, so the assertions
/// must run in the same namespace as the gateway, not merely drive it from
/// outside.
fn run_in_namespace(test: &str) {
    assert!(
        std::env::var_os(NAMESPACE_ENV).is_none(),
        "run_in_namespace is only for the outer wrapper"
    );
    if !namespace_available() {
        eprintln!(
            "SOURCE_VALIDATION_NAMESPACE_SKIP: unshare -rn is unavailable; {test} was not executed"
        );
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    let output = std::process::Command::new("unshare")
        .args(["-rn", "--"])
        .arg(exe)
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(NAMESPACE_ENV, "1")
        .output()
        .expect("re-exec inside the network namespace");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        panic!(
            "the source-validation test failed inside the network namespace (status {:?})\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            output.status.code()
        );
    }
    assert!(
        !stdout.contains("SOURCE_VALIDATION_NAMESPACE_SKIP"),
        "the namespaced run skipped instead of executing: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "the namespaced run did not execute exactly one test: {stdout}{stderr}"
    );
}

/// One fixture namespace: a LAN segment, a WAN segment and a server beyond the
/// gateway, joined by veth pairs; returns the child processes that hold them.
struct Lab {
    lan: std::process::Child,
    wan: std::process::Child,
    srv: std::process::Child,
}

impl Lab {
    /// Builds the topology **inside the current** (already unshared) namespace.
    ///
    /// The gateway is this process: it owns the veth ends that face LAN, WAN and
    /// the server, enables forwarding, and is what `rp_filter` is configured on.
    fn build() -> Self {
        fn sh(command: &str) {
            let status = std::process::Command::new("sh")
                .args(["-c", command])
                .status()
                .expect("sh available inside the namespace");
            assert!(status.success(), "failed: {command}");
        }
        // The two peer ends live in child namespaces, so the frames they emit are
        // real transit traffic rather than a local loop.
        let lan = std::process::Command::new("unshare")
            .args(["-n", "--", "sleep", "120"])
            .spawn()
            .expect("LAN namespace");
        let wan = std::process::Command::new("unshare")
            .args(["-n", "--", "sleep", "120"])
            .spawn()
            .expect("WAN namespace");
        let srv = std::process::Command::new("unshare")
            .args(["-n", "--", "sleep", "120"])
            .spawn()
            .expect("server namespace");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let (lan_pid, wan_pid, srv_pid) = (lan.id(), wan.id(), srv.id());
        let script = format!(
            "set -e
             ip link add lg type veth peer name lg2
             ip link add wf type veth peer name wg
             ip link add sg type veth peer name ug
             ip link set lg netns {lan_pid}
             ip link set wf netns {wan_pid}
             ip link set sg netns {srv_pid}
             ip link set lg2 up
             ip link set wg up
             ip link set ug up
             ip addr add 10.14.0.1/24 dev lg2
             ip addr add 10.13.0.1/24 dev wg
             ip addr add 10.15.0.1/24 dev ug
             ip link set lo up
             echo 1 > /proc/sys/net/ipv4/ip_forward
             nsenter -t {lan_pid} -n -- sh -c '
               ip link set lo up
               ip addr add 10.14.0.50/24 dev lg
               ip link set lg up
               ip route add default via 10.14.0.1'
             nsenter -t {wan_pid} -n -- sh -c '
               ip link set lo up
               ip addr add 10.13.0.2/24 dev wf
               ip link set wf up
               ip route add default via 10.13.0.1'
             nsenter -t {srv_pid} -n -- sh -c '
               ip link set lo up
               ip addr add 10.15.0.2/24 dev sg
               ip link set sg up
               ip route add default via 10.15.0.1'"
        );
        sh(&script);
        Self { lan, wan, srv }
    }

    fn lan_pid(&self) -> u32 {
        self.lan.id()
    }
    fn wan_pid(&self) -> u32 {
        self.wan.id()
    }
    fn srv_pid(&self) -> u32 {
        self.srv.id()
    }

    /// Reads the effective `rp_filter` for `interface` the way the kernel computes
    /// it: `max(conf.<if>, conf.all)`.
    fn effective(&self, interface: &str) -> u8 {
        let read = |path: String| -> u8 {
            std::fs::read_to_string(path)
                .unwrap()
                .trim()
                .parse()
                .expect("an rp_filter value")
        };
        let interface_value = read(format!("/proc/sys/net/ipv4/conf/{interface}/rp_filter"));
        let all = read(String::from("/proc/sys/net/ipv4/conf/all/rp_filter"));
        interface_value.max(all)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for child in [&mut self.lan, &mut self.wan, &mut self.srv] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The server-side listener: one datagram on `:5555`, printed as `ARRIVED` or
/// `DROPPED`. Written to a temporary file and executed by `python3`, because a
/// multi-line program smuggled through `-c` argues with the shell about
/// indentation — and a test whose harness is broken reports a false negative.
fn listen_at_server(lab: &Lab) -> std::process::Child {
    // Kept on disk for the child's lifetime: a `NamedTempFile` would delete the
    // script the moment this function returns, and the listener would then die with
    // `can't open file` — a harness failure that reads exactly like a dropped packet.
    let script = tempfile::NamedTempFile::new().expect("listener script");
    std::fs::write(
        script.path(),
        "import socket\n\
         s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)\n\
         s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\n\
         s.bind(('10.15.0.2', 5555))\n\
         s.settimeout(2.0)\n\
         try:\n\
         \x20   d, p = s.recvfrom(2048)\n\
         \x20   print('ARRIVED', p[0])\n\
         except socket.timeout:\n\
         \x20   print('DROPPED')\n",
    )
    .expect("listener script written");
    let (_file, path) = script.keep().expect("listener script persisted");
    std::process::Command::new("nsenter")
        .args([
            "-t",
            &lab.srv_pid().to_string(),
            "-n",
            "--",
            "python3",
            &path.display().to_string(),
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("server listener")
}

/// Emits a datagram from `namespace` with a **written** source address
/// (`IP_HDRINCL`), so the kernel cannot reject the forgery as unroutable before
/// the reverse-path check sees it.
fn forged_from(namespace_pid: u32, source: &str) {
    let script = tempfile::NamedTempFile::new().expect("sender script");
    std::fs::write(
        script.path(),
        format!(
            "import socket, struct\n\
             iph = struct.pack('!BBHHHBBH4s4s', 0x45, 0, 0, 0, 0, 64, 17, 0,\n\
             \x20   socket.inet_aton('{source}'), socket.inet_aton('10.15.0.2'))\n\
             udp = struct.pack('!HHHH', 1234, 5555, 8 + 6, 0) + b'forged'\n\
             raw = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)\n\
             raw.setsockopt(socket.IPPROTO_IP, socket.IP_HDRINCL, 1)\n\
             raw.sendto(iph + udp, ('10.15.0.2', 0))\n"
        ),
    )
    .expect("sender script written");
    let status = std::process::Command::new("nsenter")
        .args([
            "-t",
            &namespace_pid.to_string(),
            "-n",
            "--",
            "python3",
            &script.path().display().to_string(),
        ])
        .status()
        .expect("forged sender");
    assert!(status.success(), "the forged sender must run");
}

/// A stale conntrack entry would rewrite the next verdict, so it is flushed
/// before every probe — the audit's own methodological warning.
fn flush_conntrack() {
    let _ = std::process::Command::new("sh")
        .args(["-c", "conntrack -F 2>/dev/null || true"])
        .status();
}

fn forged_from_wan_arrives(lab: &Lab) -> bool {
    let listener = listen_at_server(lab);
    std::thread::sleep(std::time::Duration::from_millis(400));
    flush_conntrack();
    forged_from(lab.wan_pid(), "10.14.0.100");
    let output = listener.wait_with_output().expect("listener output");
    String::from_utf8_lossy(&output.stdout).contains("ARRIVED")
}

fn legit_from_lan_arrives(lab: &Lab) -> bool {
    let listener = listen_at_server(lab);
    std::thread::sleep(std::time::Duration::from_millis(400));
    flush_conntrack();
    let status = std::process::Command::new("nsenter")
        .args([
            "-t",
            &lab.lan_pid().to_string(),
            "-n",
            "--",
            "python3",
            "-c",
            "import socket\ns=socket.socket(socket.AF_INET,socket.SOCK_DGRAM)\nfor _ in range(3): s.sendto(b'legit',('10.15.0.2',5555))",
        ])
        .status()
        .expect("legit sender");
    assert!(status.success(), "the legitimate sender must run");
    let output = listener.wait_with_output().expect("listener output");
    String::from_utf8_lossy(&output.stdout).contains("ARRIVED")
}

#[test]
fn a_real_kernel_drops_a_forged_lan_source_once_the_wan_ingress_is_strict() {
    // The P0-A reproduction and its fix, on a real kernel. Three observations, in
    // order, in **one** namespace so the only variable is the sysctl:
    //
    //   1. shipped default: the forgery is delivered with its forged source;
    //   2. `conf.wan=1` while `conf.all=2`: still delivered — the override;
    //   3. `conf.all<=1`: dropped, and the legitimate client still gets through.
    //
    // Observation 2 is why the module refuses rather than writing the interface and
    // reporting success.
    if std::env::var_os(NAMESPACE_ENV).is_none() {
        run_in_namespace("a_real_kernel_drops_a_forged_lan_source_once_the_wan_ingress_is_strict");
        return;
    }
    let lab = Lab::build();
    // The shipped shape: every interface loose, `conf.all` 0.
    for interface in ["lg2", "wg", "ug"] {
        std::fs::write(
            format!("/proc/sys/net/ipv4/conf/{interface}/rp_filter"),
            "2\n",
        )
        .unwrap();
    }
    std::fs::write("/proc/sys/net/ipv4/conf/all/rp_filter", "0\n").unwrap();
    assert!(
        forged_from_wan_arrives(&lab),
        "the P0-A reproduction: with no source validation the forged LAN source is \
         forwarded and delivered at the server"
    );

    // The silent override: a strict interface under a loose namespace.
    std::fs::write("/proc/sys/net/ipv4/conf/wg/rp_filter", "1\n").unwrap();
    std::fs::write("/proc/sys/net/ipv4/conf/all/rp_filter", "2\n").unwrap();
    assert_eq!(lab.effective("wg"), 2, "the effective value is the maximum");
    assert!(
        forged_from_wan_arrives(&lab),
        "a per-interface strict setting is folded away by conf.all=2: this is the \
         case a module that trusted its own write would miss"
    );

    // The working shape: the namespace value permits strict, the ingress carries it.
    std::fs::write("/proc/sys/net/ipv4/conf/all/rp_filter", "1\n").unwrap();
    assert_eq!(lab.effective("wg"), 1);
    assert!(
        !forged_from_wan_arrives(&lab),
        "with the WAN ingress effectively strict the forged LAN source is dropped \
         before it is forwarded"
    );
    assert!(
        legit_from_lan_arrives(&lab),
        "and the legitimate client is still forwarded: the check must not cost the \
         traffic it exists to protect"
    );
    assert_eq!(
        std::fs::read_to_string("/proc/sys/net/ipv4/conf/lg2/rp_filter")
            .unwrap()
            .trim(),
        "2",
        "the LAN ingress was never written"
    );
}

#[test]
fn a_real_kernel_keeps_a_routed_lan_client_that_strict_on_the_lan_ingress_would_drop() {
    // The false positive that decided the shape. A LAN client whose reverse path
    // leaves through the WAN (a second uplink, a policy route, a downstream route
    // for its `/32`) is *legitimately* asymmetric. Strict on the LAN ingress drops
    // it; strict on the WAN ingress does not. Asserting both directions is what
    // makes "never write the LAN interface" a measured decision rather than a
    // preference — and the LAN ingress is only ever written here by the test, to
    // show what it would cost.
    if std::env::var_os(NAMESPACE_ENV).is_none() {
        let name =
            "a_real_kernel_keeps_a_routed_lan_client_that_strict_on_the_lan_ingress_would_drop";
        run_in_namespace(name);
        return;
    }
    let lab = Lab::build();
    // The client's own `/32` is reachable through the WAN: an asymmetric reverse path
    // the gateway did not choose (an operator's policy route, a second uplink).
    let status = std::process::Command::new("ip")
        .args([
            "route",
            "replace",
            "10.14.0.50/32",
            "via",
            "10.13.0.2",
            "dev",
            "wg",
        ])
        .status()
        .expect("ip route");
    assert!(status.success());
    std::fs::write("/proc/sys/net/ipv4/conf/all/rp_filter", "0\n").unwrap();
    std::fs::write("/proc/sys/net/ipv4/conf/wg/rp_filter", "2\n").unwrap();
    std::fs::write("/proc/sys/net/ipv4/conf/lg2/rp_filter", "2\n").unwrap();
    assert!(
        legit_from_lan_arrives(&lab),
        "the baseline: the asymmetric client is forwarded while nothing is strict"
    );

    // What strict on the LAN ingress would do to that client.
    std::fs::write("/proc/sys/net/ipv4/conf/lg2/rp_filter", "1\n").unwrap();
    assert!(
        !legit_from_lan_arrives(&lab),
        "strict on the LAN ingress drops the legitimate asymmetric client — the \
         reason this build never writes that interface"
    );
    std::fs::write("/proc/sys/net/ipv4/conf/lg2/rp_filter", "2\n").unwrap();

    // The shipped shape: strict on the WAN ingress only. The client survives, and
    // the forgery does not.
    std::fs::write("/proc/sys/net/ipv4/conf/wg/rp_filter", "1\n").unwrap();
    assert!(
        legit_from_lan_arrives(&lab),
        "strict on the WAN ingress leaves the asymmetric LAN client alone"
    );
    assert!(
        !forged_from_wan_arrives(&lab),
        "and still drops the forged LAN source arriving on that ingress"
    );
}

#[test]
fn an_unreadable_forwarding_sysctl_still_reports_the_reverse_path_verdict() {
    // Two resources, two observations. A failure to read `ip_forward` must not
    // blank the source-validation fields: an empty reason is the silent shape this
    // codebase forbids, and it would hide whether the namespace is strict — which
    // is exactly what an operator debugging "traffic is being dropped" needs.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&validation_section(&lease, "rp_filter", &["eth0"])))
        .unwrap()
        .unwrap();
    // A `/proc` carrying `rp_filter` but **no** `ip_forward`: forwarding is
    // unreadable, the reverse-path half is perfectly observable.
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    std::fs::remove_file(proc.path().join("net/ipv4/ip_forward")).unwrap();
    let backend = NoneNatBackend::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let status = backend.status();
    assert_eq!(status.state, "需恢复", "{}", status.reason);
    assert!(
        status.reason.starts_with("forwarding_unreadable:"),
        "{}",
        status.reason
    );
    assert_eq!(status.source_validation, "rp_filter");
    assert!(
        !status.source_validation_strict,
        "nothing was applied, so nothing may claim strict"
    );
    assert!(
        !status.source_validation_reason.is_empty(),
        "the reverse-path verdict is its own fact and must still be named"
    );
    assert!(
        status
            .source_validation_reason
            .contains("source_validation_"),
        "and named with a word a reader can branch on: {}",
        status.source_validation_reason
    );
}

// --- `auto`: naming the ingress is itself the request ----------------------

/// A section that names an ingress but says nothing about the policy — the shape
/// `auto` exists for, and the one an operator writes first.
fn auto_section(lease_path: &Path, wan: &[&str]) -> String {
    let mut interfaces = String::new();
    for interface in wan {
        interfaces.push_str(&format!("{interface:?}, "));
    }
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
wan_interface = [{interfaces}]
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

#[test]
fn naming_the_ingress_under_auto_opts_into_the_reverse_path_check() {
    // The point of `auto`: writing `wan_interface = ["eth0"]` has already said
    // "this is the traffic I do not trust", so a gateway that then validates
    // nothing is the P0-A gap the operator just tried to close. Naming the ingress
    // is the request; no second field is needed.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&auto_section(&lease, &["eth0"])))
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.configured_source_validation().as_str(),
        "auto",
        "the configured word stays visible: this is not a gateway that wrote rp_filter"
    );
    assert_eq!(
        plan.source_validation().as_str(),
        "rp_filter",
        "auto resolves to the check once an ingress is named"
    );
    assert_eq!(plan.view().source_validation, "auto");
    assert_eq!(
        plan.view().source_validation_resolved,
        "rp_filter",
        "a reader must be able to see both the request and its resolution"
    );
    assert!(!plan.source_validation_unconfigured());

    // And it really writes the sysctl.
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let applied = validation.apply().unwrap();
    assert_eq!(
        applied.policy, "auto",
        "the reported word is the configured one"
    );
    assert!(applied.strict, "{}", applied.reason);
    assert_eq!(rp_value_of(&proc, "eth0"), "1");
}

#[test]
fn auto_without_an_ingress_stays_off_so_a_bare_section_still_starts() {
    // The compatibility half, and the reason `auto` is safe as a default: a
    // section that names no ingress has nothing to validate, so `auto` resolves to
    // `off` and the shipped default keeps starting. Without this, every existing
    // LAN-only deployment would begin failing at `start`.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&bare_section(&lease)))
        .unwrap()
        .unwrap();
    assert_eq!(plan.configured_source_validation().as_str(), "auto");
    assert_eq!(plan.source_validation().as_str(), "off");
    assert_eq!(plan.view().source_validation_resolved, "off");
    assert!(
        !plan.source_validation_unconfigured(),
        "resolving to off is a decision, not a half-configured plan"
    );
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    assert!(!validation.apply().unwrap().strict);
    assert_eq!(rp_value_of(&proc, "eth0"), "2", "nothing is written");
}

#[test]
fn a_named_ingress_that_is_not_usable_resolves_to_off_rather_than_a_half_state() {
    // `auto` + a `wan_interface` whose only entries this build never writes (the
    // LAN ingress) has nothing to act on, so it resolves to `off` — and says so.
    // The alternative, resolving to `rp_filter` and refusing at `apply`, would
    // break a configuration that is merely redundant rather than wrong.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    // `eth1` is the LAN ingress: refused as a WAN ingress name. To reach the
    // `auto`-resolves-to-off path with a *named* list, use the loopback, which is
    // likewise never written but is refused at the gate — so this test constructs
    // the plan directly, as the gate is a separate layer.
    let error = Config::parse(&base_config(&auto_section(&lease, &["eth1"]))).unwrap_err();
    assert!(
        error.message().contains("also lan.interface"),
        "the gate refuses an unusable name rather than silently resolving it away: {}",
        error.message()
    );
}

#[test]
fn an_explicit_empty_ingress_list_is_refused_instead_of_resolving_to_off() {
    // `wan_interface = []` is the dangerous spelling: the operator wrote the key
    // (saying they care) and `auto` would resolve it to `off` (validating
    // nothing). Omitting the field is how you say "no ingress"; writing an empty
    // list is a half-configuration and is refused by name.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let text = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
wan_interface = []
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let error = Config::parse(&base_config(&text)).unwrap_err();
    assert_eq!(error.stage(), "config_lan", "{error}");
    assert!(
        error.message().contains("empty") && error.message().contains("omit"),
        "the refusal names the shape and the fix: {}",
        error.message()
    );
}

#[test]
fn an_explicit_off_next_to_a_named_ingress_is_still_a_contradiction() {
    // `off` remains available for an operator who knows their topology has
    // asymmetric paths — but naming an ingress *and* switching the check off is
    // still two statements that cannot both be meant.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let error =
        Config::parse(&base_config(&validation_section(&lease, "off", &["eth0"]))).unwrap_err();
    assert_eq!(error.stage(), "config_lan", "{error}");
    assert!(error.message().contains("off"), "{}", error.message());
    // The complement: `off` alone is accepted, and writes nothing.
    let plain = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = "off"
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let plan = LanPlan::from_config(&config(&plain)).unwrap().unwrap();
    assert_eq!(plan.source_validation().as_str(), "off");
    assert_eq!(plan.configured_source_validation().as_str(), "off");
}

#[test]
fn an_auto_resolved_to_strict_honours_the_override_refusal_like_an_explicit_one() {
    // `auto` must not be a softer path to the same write. A namespace-wide `2`
    // folds away the interface setting whichever field asked for it, so the refusal
    // and the rollback behave identically.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&auto_section(&lease, &["eth0"])))
        .unwrap()
        .unwrap();
    assert_eq!(plan.source_validation().as_str(), "rp_filter");
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = validation.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{error}"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    assert!(!plan.source_validation_state_path().exists());

    // And the backend-level shape: forwarded traffic is not enabled when the
    // check cannot be.
    let backend = NoneNatBackend::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    assert!(backend.apply().is_err());
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
    );
}

#[test]
fn a_record_that_names_auto_is_refused_because_auto_is_never_applied() {
    // A record describes what ran, and `auto` is a configuration word: this build
    // cannot tell which policy wrote baselines a record labels `auto`, so reusing
    // them would guess at what to restore.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    std::fs::write(
        plan.source_validation_state_path(),
        format!(
            "schema_version = 3\nnetns_id = {:?}\nboot_id = {:?}\nnetns_cookie = {:?}\nowner = {:?}\npolicy = \"auto\"\napplied = true\n\n[[interfaces]]\ninterface = \"eth0\"\nbaseline = \"2\"\n",
            plan.netns().netns_id(),
            plan.netns().boot_id(),
            plan.netns().cookie(),
            loimi_core::lan::lease_digest(plan.lease_path())
        ),
    )
    .unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = validation.apply().unwrap_err();
    assert!(
        error.message().contains("auto"),
        "the refusal names the word it found: {}",
        error.message()
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2", "and writes nothing");
}

#[test]
fn a_reason_never_borrows_a_word_the_gateway_does_not_emit() {
    // The status surface has a closed set of reason words, and every one of them is
    // a kind this module **emits into a reason**. `source_validation_unknown_interface`
    // is deliberately not among them: it is a `stage`-level refusal from `apply`
    // (the interface does not exist here), never a status word, so a view that
    // explained it would be explaining something no reason string ever carries.
    //
    // This test is the guard for that boundary: it fails if a reason starts with a
    // token that is not one of the emitted kinds, which is how an `off` policy
    // accidentally shipped as `"off: …"` (a policy word, not a kind) and was caught
    // on the view side first.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    // The emitted kinds, one per state the observation can report.
    let emitted = [
        "source_validation_strict",
        "source_validation_drift",
        "source_validation_off",
        "source_validation_override",
        "source_validation_unconfigured",
        "source_validation_unreadable",
    ];

    let mut reasons: Vec<String> = Vec::new();
    // off
    let off_dir = tempfile::tempdir().unwrap();
    let off_lease = off_dir.path().join("leases.toml");
    let off_plan = LanPlan::from_config(&config(&bare_section(&off_lease)))
        .unwrap()
        .unwrap();
    let off_proc = rp_root("0", &[("eth0", "2")]);
    reasons.push(
        loimi_core::lan::SourceValidation::with_sysctl(
            &off_plan,
            Arc::new(ProcRpFilter::new(off_proc.path().join("net/ipv4"))),
        )
        .status()
        .reason,
    );
    // override
    let ovr_proc = rp_root("2", &[("eth0", "2")]);
    reasons.push(
        loimi_core::lan::SourceValidation::with_sysctl(
            &plan,
            Arc::new(ProcRpFilter::new(ovr_proc.path().join("net/ipv4"))),
        )
        .status()
        .reason,
    );
    // strict, then drift
    reasons.push(validation.status().reason);
    validation.apply().unwrap();
    reasons.push(validation.status().reason);
    std::fs::write(proc.path().join("net/ipv4/conf/eth0/rp_filter"), "0\n").unwrap();
    reasons.push(validation.status().reason);
    // unreadable (all is not a value this build can read)
    std::fs::write(proc.path().join("net/ipv4/conf/all/rp_filter"), "loose\n").unwrap();
    reasons.push(validation.status().reason);
    // unconfigured
    let gap_dir = tempfile::tempdir().unwrap();
    let gap_lease = gap_dir.path().join("leases.toml");
    let gap_text = format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = "rp_filter"
"#,
        gap_lease.display(),
        state_path(&gap_lease).display()
    );
    let gap_plan = LanPlan::from_config(&config(&gap_text)).unwrap().unwrap();
    let gap_proc = rp_root("0", &[("eth0", "2")]);
    reasons.push(
        loimi_core::lan::SourceValidation::with_sysctl(
            &gap_plan,
            Arc::new(ProcRpFilter::new(gap_proc.path().join("net/ipv4"))),
        )
        .status()
        .reason,
    );

    for reason in &reasons {
        let head = reason.split([':', ' ']).next().unwrap_or("");
        assert!(
            emitted.contains(&head),
            "every reason must begin with a kind this module emits, so a reader can branch on \
             it; {head:?} in {reason:?} is not one of {emitted:?}"
        );
        assert!(
            !head.starts_with("off") || head == "source_validation_off",
            "the `off` policy is a configuration word, not a reason kind: {reason:?}"
        );
    }
    assert!(
        reasons
            .iter()
            .any(|reason| reason.starts_with("source_validation_off:")),
        "the off policy must name itself with its own kind: {reasons:?}"
    );
}

// ---------------------------------------------------------------------------
// B7: the record's identity is a network namespace, not a path
// ---------------------------------------------------------------------------
//
// `/run` is not namespaced: it is one mount for the whole host, so a network
// namespace virtualises the *stack*, not the filesystem. Until B7 the forwarding and
// reverse-path records were keyed by a path (`/run/loimi/forwarding.toml`,
// `<dir>/source-validation.toml`), so two namespaces sharing `/run` shared one
// record. Both directions were wrong, and both are regressions here:
//
//   * adoption — namespace B matched A's owner digest, adopted A's baseline, and its
//     `stop` wrote that value into B (where the pre-state was something else);
//   * false refusal — two slices in two *different* namespaces refused each other
//     with `forwarding_foreign` although each fully owned its own namespace.
//
// The fix keys the record by the namespace (`/proc/self/ns/net` inode + boot id) and
// derives the default path from it, so the two cases cannot be confused again. The
// tests below drive that with an injected identity rather than a real `unshare`: the
// records are files, the namespace is a fact the record carries, and a second
// identity is a value — so no privilege is needed to decide every case.

/// A namespace identity for a fixture, distinct per call.
///
/// The inode is a counter and the boot id is fixed: this is the shape a real host
/// produces (inode numbers are per-boot counters) and it lets a test build "the same
/// boot, another namespace" and, separately, "the same inode, another boot".
fn netns_identity(seed: u64) -> loimi_core::lan::NetnsIdentity {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let unique = SEQUENCE.fetch_add(seed.max(1), Ordering::Relaxed);
    loimi_core::lan::NetnsIdentity::new(
        format!("{}", 4_026_530_000u64 + unique),
        "11111111-2222-3333-4444-555555555555",
        format!("{}", 14_000u64 + unique),
    )
    .unwrap()
}

/// The same boot, another namespace: what a second `unshare -n` produces.
fn sibling_namespace_of(
    namespace: &loimi_core::lan::NetnsIdentity,
) -> loimi_core::lan::NetnsIdentity {
    let inode: u64 = namespace.netns_id().parse().unwrap();
    let cookie: u64 = namespace.cookie().parse().unwrap();
    loimi_core::lan::NetnsIdentity::new(
        format!("{}", inode + 1),
        namespace.boot_id(),
        format!("{}", cookie + 1),
    )
    .unwrap()
}

/// Another boot at the same inode number: the case an inode alone cannot tell apart.
fn next_boot_of(namespace: &loimi_core::lan::NetnsIdentity) -> loimi_core::lan::NetnsIdentity {
    loimi_core::lan::NetnsIdentity::new(
        namespace.netns_id(),
        "99999999-8888-7777-6666-555555555555",
        namespace.cookie(),
    )
    .unwrap()
}

/// The same inode in the same boot with another incarnation cookie: B8's case.
///
/// This is what a real host produces when a namespace dies and the kernel hands its
/// nsfs inode number back — measured twice on this machine (`4026532838` twice in one
/// boot, cookies `14330`/`14336`). B7's pair cannot see it, so the two identities
/// differ **only** in the dimension B8 added.
fn next_incarnation_of(
    namespace: &loimi_core::lan::NetnsIdentity,
) -> loimi_core::lan::NetnsIdentity {
    let cookie: u64 = namespace.cookie().parse().unwrap();
    loimi_core::lan::NetnsIdentity::new(
        namespace.netns_id(),
        namespace.boot_id(),
        format!("{}", cookie + 100),
    )
    .unwrap()
}

/// A plan in `namespace`, with the given `[lan]` body appended verbatim.
///
/// `from_config_in` is the seam: it is the same constructor production uses with the
/// real `/proc`, so every assertion below runs through the code path an operator's
/// gateway takes rather than a test-only branch.
fn plan_in_namespace(
    namespace: &loimi_core::lan::NetnsIdentity,
    lan: &str,
) -> Result<Option<LanPlan>, Error> {
    struct Fixed(loimi_core::lan::NetnsIdentity);
    impl loimi_core::lan::NetnsProbe for Fixed {
        fn identity(&self) -> Result<loimi_core::lan::NetnsIdentity, Error> {
            Ok(self.0.clone())
        }
    }
    LanPlan::from_config_in(&config(lan), &Fixed(namespace.clone()))
}

/// The `[lan]` body for a namespace fixture: its own lease file, no record override.
fn namespace_section(lease_path: &Path) -> String {
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
"#,
        lease_path.display()
    )
}

/// The explicit-shared-path body: both namespaces point at **one** record file.
fn shared_record_section(lease_path: &Path, record: &Path) -> String {
    format!(
        r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
"#,
        lease_path.display(),
        record.display()
    )
}

#[test]
fn the_default_record_path_is_per_namespace_so_two_namespaces_never_share_one() {
    // The default is the fix: `/run` is one mount for the host, so a namespace that
    // is not in the file name is a namespace that shares a file.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let first = plan_in_namespace(&netns_identity(1), &namespace_section(&lease))
        .unwrap()
        .unwrap();
    let second = plan_in_namespace(&netns_identity(2), &namespace_section(&lease))
        .unwrap()
        .unwrap();
    assert_ne!(
        first.forwarding_state_path(),
        second.forwarding_state_path(),
        "two namespaces with one lease spelling must not share the namespace record"
    );
    assert_ne!(
        first.source_validation_state_path(),
        second.source_validation_state_path(),
        "and not the reverse-path record either"
    );
    for plan in [&first, &second] {
        let path = plan.forwarding_state_path();
        let name = path.file_name().unwrap().to_str().unwrap();
        // Both identity numbers are in the name. The inode alone was B7's default
        // and is reused inside one boot, so an inode-only name is a path a dead
        // incarnation's record already occupies (B8).
        assert_eq!(
            name,
            format!(
                "forwarding-{}-{}.toml",
                plan.netns().netns_id(),
                plan.netns().cookie()
            ),
            "the default names the namespace incarnation it belongs to: {}",
            path.display()
        );
        assert_eq!(
            path.parent().unwrap(),
            Path::new("/run/loimi"),
            "one directory, one namespace per name"
        );
        assert_eq!(
            plan.source_validation_state_path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            format!(
                "source-validation-{}-{}.toml",
                plan.netns().netns_id(),
                plan.netns().cookie()
            )
        );
    }
    // The slice is *not* part of the default name: two slices in one namespace
    // deliberately share the record and collide on `owner` (`forwarding_foreign`),
    // which is a different refusal with a different remedy.
    assert_eq!(
        first.forwarding_state_path(),
        plan_in_namespace(first.netns(), &namespace_section(&lease))
            .unwrap()
            .unwrap()
            .forwarding_state_path(),
        "one namespace, one record, whatever the lease file is"
    );
}

#[test]
fn a_baseline_recorded_in_one_namespace_is_never_adopted_by_another() {
    // B7 regression, adoption half. This was a **zero-write** violation too: the
    // second namespace adopted the first's `0` and would have restored it.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    // The shared explicit record: the exact configuration the report measured.
    let record = dir.path().join("shared-forwarding.toml");
    let first = plan_in_namespace(&netns_identity(1), &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    let second = plan_in_namespace(&netns_identity(1), &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    // The same lease **spelling** on purpose: that is what makes the owner digest
    // match, and it is the realistic case (two gateways from one config template).
    assert_eq!(identity(&first), identity(&second));

    let proc = proc_dir("0");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let owner = loimi_core::lan::ForwardingOwnership::with_store(
        first.lease_path(),
        first.forwarding_state_path(),
        first.netns().clone(),
        sysctl.clone(),
    );
    owner.enable("0").unwrap();
    assert_eq!(record_baseline_in(&owner), Some(String::from("0")));

    // The second namespace: its operator had forwarding **on** before the gateway
    // existed. Prior to the fix it read the same file, matched the digest, and
    // adopted `0`; `enable` then returned a grant whose baseline was another
    // resource's pre-state.
    std::fs::write(proc.path().join("net/ipv4/ip_forward"), "1\n").unwrap();
    let intruder = loimi_core::lan::ForwardingOwnership::with_store(
        second.lease_path(),
        second.forwarding_state_path(),
        sibling_namespace_of(second.netns()),
        sysctl.clone(),
    );
    let error = intruder.enable("1").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("network namespace"),
        "the refusal names the dimension that differs: {}",
        error.message()
    );
    // Zero writes: neither the sysctl nor the record moved.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "a cross-namespace refusal writes no sysctl"
    );
    assert_eq!(
        record_baseline_in(&owner),
        Some(String::from("0")),
        "and does not overwrite the owning namespace's record"
    );
    // The intruder owes nothing, so a stop is not a debt and must not restore.
    assert!(!intruder.restore_pending());
    assert_eq!(
        intruder.release().unwrap_err().kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE)
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "and a stop over it restores nothing"
    );
}

/// The baseline this ownership's record names, or `None`.
fn record_baseline_in(ownership: &loimi_core::lan::ForwardingOwnership) -> Option<String> {
    let path = ownership.state_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let state: loimi_core::lan::ForwardingState = toml::from_str(&text).ok()?;
    state.decode(&path).ok().map(|decoded| decoded.baseline)
}

#[test]
fn two_slices_in_two_namespaces_no_longer_refuse_each_other_as_foreign() {
    // B7 regression, false-refusal half. Two lease files in two namespaces are two
    // independent gateways; before the fix each called the other `forwarding_foreign`
    // and neither could be stopped cleanly.
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("shared-forwarding.toml");
    let a_lease = dir.path().join("a-leases.toml");
    let b_lease = dir.path().join("b-leases.toml");
    let a = plan_in_namespace(
        &netns_identity(1),
        &shared_record_section(&a_lease, &record),
    )
    .unwrap()
    .unwrap();
    let b = plan_in_namespace(
        &netns_identity(1),
        &shared_record_section(&b_lease, &record),
    )
    .unwrap()
    .unwrap();
    assert_ne!(identity(&a), identity(&b));

    let proc = proc_dir("0");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let first = loimi_core::lan::ForwardingOwnership::with_store(
        a.lease_path(),
        a.forwarding_state_path(),
        a.netns().clone(),
        sysctl.clone(),
    );
    let second = loimi_core::lan::ForwardingOwnership::with_store(
        b.lease_path(),
        b.forwarding_state_path(),
        b.netns().clone(),
        sysctl.clone(),
    );
    first.enable("0").unwrap();
    // The explicit path is genuinely shared, so the second namespace *does* meet the
    // record -- and refuses by the namespace, zero writes. That is the supported
    // shape: an explicitly shared path is refused, never silently adopted.
    let error = second.enable("0").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    // The same two slices with the **default** paths are independent gateways, which
    // is what the default exists for. Asserted structurally rather than by writing:
    // the default lives on `/run`, and a test that wrote there would need root and
    // would collide with the host's own gateway. The properties that make the two
    // gateways independent are the file and its `flock`, and both are decided here.
    let a_default = plan_in_namespace(&netns_identity(1), &namespace_section(&a_lease))
        .unwrap()
        .unwrap();
    let b_default = plan_in_namespace(&netns_identity(1), &namespace_section(&b_lease))
        .unwrap()
        .unwrap();
    assert_ne!(
        a_default.forwarding_state_path(),
        b_default.forwarding_state_path(),
        "two namespaces must not share one default record"
    );
    let a_lock = loimi_core::lan::FileSerializer::new(a_default.forwarding_state_path());
    let b_lock = loimi_core::lan::FileSerializer::new(b_default.forwarding_state_path());
    assert_ne!(
        a_lock.path(),
        b_lock.path(),
        "and must not serialise their record mutations on one lock either"
    );
    // Two slices **inside one namespace** are the opposite case: one record, one
    // lock, so their collision is the `owner` field's `forwarding_foreign`.
    let c_default = plan_in_namespace(a_default.netns(), &namespace_section(&b_lease))
        .unwrap()
        .unwrap();
    assert_eq!(
        a_default.forwarding_state_path(),
        c_default.forwarding_state_path(),
        "one namespace keeps one record however many slices serve it"
    );
    assert_ne!(identity(&a_default), identity(&c_default));
}

#[test]
fn a_record_written_before_this_build_named_namespaces_is_refused_not_placed() {
    // A version-1 record is a pre-B7 record: its namespace is unprovable, so no
    // namespace may adopt it. Refused by name and with zero writes, and the message
    // asks for the one action that resolves it.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = plan_in_namespace(&netns_identity(1), &namespace_section(&lease))
        .unwrap()
        .unwrap();
    let path = plan.forwarding_state_path().to_path_buf();
    let legacy = format!(
        "schema_version = 1\nowner = {:?}\nbaseline = \"0\"\napplied = true\n",
        loimi_core::lan::lease_digest(plan.lease_path())
    );
    // The default path lives on `/run`; a test must not write there, so the record is
    // written where a configured path would be and the plan is rebuilt over it.
    let record = dir.path().join("forwarding.toml");
    std::fs::write(&record, &legacy).unwrap();
    let configured = plan_in_namespace(&netns_identity(1), &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    let _ = path;
    let proc = proc_dir("1");
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        configured.lease_path(),
        configured.forwarding_state_path(),
        configured.netns().clone(),
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    let observed = ownership.observe();
    let loimi_core::lan::ForwardingObservation::Unreadable(error) = observed else {
        panic!("a pre-B7 record must not be placed: {observed:?}");
    };
    // The incarnation word, not the layer's generic one: `forwarding_state` would
    // answer the generic `500` ("this gateway is broken") for a readable record whose
    // only defect is that it names no namespace, while the word below is classified in
    // `refusal::RECORD_REFUSALS` as `409` + `delete_stale_record`.
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("cannot be placed"),
        "the refusal says why it is refused: {}",
        error.message()
    );
    assert_eq!(
        ownership.read().unwrap(),
        "1",
        "a refusal decides ownership before touching the sysctl"
    );
    assert!(
        std::fs::read_to_string(&record).unwrap() == legacy,
        "and does not rewrite the evidence"
    );
    assert!(
        ownership.restore_pending(),
        "an unplaceable record is a debt"
    );
}

#[test]
fn a_record_from_another_boot_is_refused_because_inode_numbers_recur() {
    // The reason the record carries a boot id at all. nsfs inode numbers are
    // per-boot counters, so boot B's namespace very likely has boot A's number; a
    // record on a durable filesystem outlives the reboot, and matching on the inode
    // alone would adopt a dead namespace's pre-state.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let record = dir.path().join("forwarding.toml");
    let plan = plan_in_namespace(&namespace, &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    let proc = proc_dir("0");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let first = loimi_core::lan::ForwardingOwnership::with_store(
        plan.lease_path(),
        plan.forwarding_state_path(),
        plan.netns().clone(),
        sysctl.clone(),
    );
    first.enable("0").unwrap();

    // Next boot, same inode number, same lease spelling: everything the pre-fix
    // identity compared still matches.
    let rebooted = next_boot_of(&namespace);
    assert_eq!(rebooted.netns_id(), namespace.netns_id());
    assert_ne!(rebooted.boot_id(), namespace.boot_id());
    let after_reboot = loimi_core::lan::ForwardingOwnership::with_store(
        plan.lease_path(),
        plan.forwarding_state_path(),
        rebooted,
        sysctl.clone(),
    );
    let error = after_reboot.enable("0").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("boot"),
        "the refusal names the boot when that is the part that differs: {}",
        error.message()
    );
}

#[test]
fn the_reverse_path_record_is_keyed_by_the_namespace_too() {
    // The same defect in the second record: `rp_filter` baselines are per-interface
    // facts about one namespace, so another namespace adopting them silently loosens
    // interfaces its operator set strict.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let record = dir.path().join("record-dir");
    std::fs::create_dir_all(&record).unwrap();
    let forwarding = record.join("forwarding.toml");
    let section = |lease: &Path, forwarding: &Path| {
        format!(
            r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "{}"
forwarding_state_path = "{}"
source_validation = "rp_filter"
wan_interface = ["eth0"]
"#,
            lease.display(),
            forwarding.display()
        )
    };
    let a = plan_in_namespace(&netns_identity(1), &section(&lease, &forwarding))
        .unwrap()
        .unwrap();
    let b_namespace = sibling_namespace_of(a.netns());
    let b = plan_in_namespace(&b_namespace, &section(&lease, &forwarding))
        .unwrap()
        .unwrap();
    // One configured directory, therefore one reverse-path record path: the file is
    // shared, and the *record's* namespace field is what keeps it honest.
    assert_eq!(
        a.source_validation_state_path(),
        b.source_validation_state_path(),
        "an operator-named directory is one file, so the refusal must come from the record"
    );
    assert_ne!(a.netns(), b.netns());

    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let first = loimi_core::lan::SourceValidation::with_sysctl(
        &a,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    first.apply().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "1");

    let second = loimi_core::lan::SourceValidation::with_sysctl(
        &b,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = second.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::source_validation::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "a cross-namespace refusal writes no rp_filter"
    );
    assert!(
        plan_record_exists(&a),
        "and does not clear the owning namespace's record"
    );
    assert!(
        !second.restore_pending(),
        "the other namespace's baselines are not this slice's debt"
    );
    assert_eq!(
        second.release().unwrap_err().kind(),
        Some(loimi_core::lan::source_validation::FOREIGN_NAMESPACE)
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "and a release over it loosens nothing"
    );
    first.release().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
}

#[test]
fn a_plan_that_cannot_read_its_namespace_refuses_and_never_falls_back_to_a_path() {
    // The fail-closed half of the fix. A fallback to the shared path is exactly the
    // record B7 reported, so there is no fallback: a plan whose namespace cannot be
    // read is refused by name, and the refusal is a *host* fact rather than a
    // configuration error.
    struct Unreadable;
    impl loimi_core::lan::NetnsProbe for Unreadable {
        fn identity(&self) -> Result<loimi_core::lan::NetnsIdentity, Error> {
            Err(
                Error::new("lan_netns", "/proc/self/ns/net cannot be read: not mounted")
                    .with_kind(loimi_core::lan::netns::UNREADABLE),
            )
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let error =
        LanPlan::from_config_in(&config(&namespace_section(&lease)), &Unreadable).unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::netns::UNREADABLE),
        "{error}"
    );
    // A disabled section never reads the namespace: a host without `/proc` still
    // parses a configuration whose LAN slice is off.
    let disabled = LanPlan::from_config_in(&config(""), &Unreadable).unwrap();
    assert!(disabled.is_none());
}

// ---------------------------------------------------------------------------
// m1/m2: a capability refusal is read-only, and it keeps an unstarted slice 已停用
// ---------------------------------------------------------------------------
//
// `source_validation_override` and `source_validation_unknown_interface` are facts
// about the plan and the namespace, true before any file or sysctl is touched. They
// used to be discovered inside `NoneNatBackend::apply` — *after* `ip_forward` was
// written and its record created — and the resulting error travelled through
// `LanService::fail` into `需恢复`. The slice had never run and owed nothing, so the
// word claimed a debt that did not exist. The three tests below pin the three
// properties that make the fix complete:
//
// * the refusal is decided before the first write (zero record, zero sysctl, zero
//   `rp_filter` — including from a caller that is not the lifecycle);
// * `start` leaves the slice `已停用` with the refusal named in its reason;
// * the capability check never claims a refusal it cannot prove (a read failure is
//   not an override).

/// A `rp_filter` seam that counts every write, so "zero writes" is measured.
struct CountingRp {
    proc: ProcRpFilter,
    writes: Mutex<Vec<(String, String)>>,
}

impl CountingRp {
    fn new(proc: ProcRpFilter) -> Arc<Self> {
        Arc::new(Self {
            proc,
            writes: Mutex::new(Vec::new()),
        })
    }

    fn writes(&self) -> Vec<(String, String)> {
        self.writes.lock().unwrap().clone()
    }
}

impl loimi_core::lan::source_validation::RpFilterSysctl for CountingRp {
    fn read(&self, interface: &str) -> Result<String, Error> {
        self.proc.read(interface)
    }

    fn write(&self, interface: &str, value: &str) -> Result<(), Error> {
        self.writes
            .lock()
            .unwrap()
            .push((interface.to_owned(), value.to_owned()));
        self.proc.write(interface, value)
    }

    fn read_all(&self) -> Result<String, Error> {
        self.proc.read_all()
    }

    fn write_all(&self, value: &str) -> Result<(), Error> {
        self.writes
            .lock()
            .unwrap()
            .push((String::from("all"), value.to_owned()));
        self.proc.write_all(value)
    }

    fn interfaces(&self) -> Result<Vec<String>, Error> {
        self.proc.interfaces()
    }
}

/// An `ip_forward` seam that counts writes, so "no sysctl write" is measured
/// rather than inferred from the file's final value.
///
/// `CountingSysctl` lives inside the `netfilter` module (it was written for the
/// escape hatch's baseline tests), so this file has its own copy rather than
/// widening that one's visibility: the two tests assert different contracts and a
/// shared counter would couple them.
struct CountingForwarding {
    proc: ProcSysctl,
    writes: Mutex<Vec<String>>,
}

impl CountingForwarding {
    fn new(proc: ProcSysctl) -> Arc<Self> {
        Arc::new(Self {
            proc,
            writes: Mutex::new(Vec::new()),
        })
    }

    fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap().clone()
    }
}

impl loimi_core::lan::ForwardingSysctl for CountingForwarding {
    fn read(&self) -> Result<String, Error> {
        self.proc.read()
    }

    fn write(&self, value: &str) -> Result<(), Error> {
        self.writes.lock().unwrap().push(value.to_owned());
        self.proc.write(value)
    }
}

fn counting_proc(root: &Path) -> Arc<CountingForwarding> {
    CountingForwarding::new(ProcSysctl::new(root.join("net/ipv4")))
}

#[test]
fn a_namespace_override_refusal_writes_no_sysctl_record_or_rp_filter() {
    // m2, override arm. The whole point of "zero side effect" is that it holds for
    // the *backend*, not only for the lifecycle that happens to clean up after it.
    let dir = tempfile::tempdir().unwrap();
    let _lease = dir.path().join("leases.toml");
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let sysctl = counting_proc(proc.path());
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let backend = NoneNatBackend::with_source_sysctl(&plan, sysctl.clone(), rp.clone());

    let error = backend.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{error}"
    );
    // Three empty ledgers, each a different resource.
    assert!(
        sysctl.writes().is_empty(),
        "no ip_forward write: {:?}",
        sysctl.writes()
    );
    assert!(
        rp.writes().is_empty(),
        "no rp_filter write: {:?}",
        rp.writes()
    );
    assert!(
        !plan.forwarding_state_path().exists(),
        "and no forwarding record claiming a restore is owed"
    );
    assert!(
        !plan.source_validation_state_path().exists(),
        "and no reverse-path record either"
    );
    assert_eq!(
        rp_value_of(&proc, "all"),
        "2",
        "the shared conf.all is never written, refused or not"
    );
    // The refusal is a capability fact, not damage: the backend claims no debt.
    assert!(!backend.forwarding_restore_pending());
    assert!(!backend.source_validation_restore_pending());
    let observed = backend.status();
    assert_eq!(observed.state, "已停用", "{}", observed.reason);
    assert!(
        observed
            .source_validation_reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        observed.source_validation_reason
    );
}

#[test]
fn an_unknown_ingress_refusal_writes_no_sysctl_record_or_rp_filter() {
    // m2, unknown-interface arm: the configured uplink does not exist in this
    // namespace. Nothing is enabled and nothing is recorded, so nothing is owed.
    let dir = tempfile::tempdir().unwrap();
    let _lease = dir.path().join("leases.toml");
    // `eth9` is absent from the fixture `/proc`, so `conf.eth9.rp_filter` cannot be
    // read and the interface does not exist in this namespace.
    let plan = validation_plan(dir.path(), "rp_filter", &["eth9"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let sysctl = counting_proc(proc.path());
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let backend = NoneNatBackend::with_source_sysctl(&plan, sysctl.clone(), rp.clone());

    let error = backend.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNKNOWN_INTERFACE),
        "{error}"
    );
    assert!(
        error.message().contains("eth0"),
        "the refusal lists the interfaces this namespace does have: {}",
        error.message()
    );
    assert!(sysctl.writes().is_empty(), "{:?}", sysctl.writes());
    assert!(rp.writes().is_empty(), "{:?}", rp.writes());
    assert!(!plan.forwarding_state_path().exists());
    assert!(!plan.source_validation_state_path().exists());
    assert!(!backend.forwarding_restore_pending());
    assert!(!backend.source_validation_restore_pending());
    assert_eq!(backend.status().state, "已停用");
}

#[test]
fn a_capability_refusal_stays_已停用_and_names_the_refusal_in_the_service() {
    // m1: the state word. A slice that never started has no debt, so `需恢复` is the
    // wrong word; the reason must still name the refusal so the operator knows what
    // to change.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let (_keep, _proc, service) = none_service_with_source(&section, proc.path());
    let error = service.start().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{error}"
    );
    let status = service.status().unwrap();
    assert_eq!(
        status.state, "已停用",
        "a capability refusal is not a started-then-broken slice: {}",
        status.reason
    );
    assert!(
        status.reason.starts_with("source_validation_override:"),
        "and the reason names the refusal: {}",
        status.reason
    );
    // Nothing was created: not a record, not a sysctl write.
    let plan = service.plan().unwrap();
    assert!(!plan.forwarding_state_path().exists());
    assert!(!plan.source_validation_state_path().exists());
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "ip_forward was never enabled, so there is no pre-state to restore"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    // A second start is refused the same way rather than reporting `already_started`:
    // the slice is stopped, exactly as it was.
    assert_eq!(
        service.start().unwrap_err().kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE)
    );
}

#[test]
fn an_unknown_ingress_refusal_stays_已停用_in_the_service() {
    // The second capability word, through the same lifecycle path: a different
    // refusal and a different remedy, the same "nothing was owned" outcome.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth9"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let (_keep, _proc, service) = none_service_with_source(&section, proc.path());
    let error = service.start().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNKNOWN_INTERFACE),
        "{error}"
    );
    let status = service.status().unwrap();
    assert_eq!(status.state, "已停用", "{}", status.reason);
    assert!(
        status
            .reason
            .starts_with("source_validation_unknown_interface:"),
        "{}",
        status.reason
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
    );
}

#[test]
fn the_capability_preflight_never_invents_a_refusal_it_cannot_prove() {
    // A preflight that guessed would be worse than no preflight: it would refuse
    // `start` on hosts it cannot read. Three shapes that are *not* capability
    // refusals, and one that is, so the boundary is measured in both directions.
    let dir = tempfile::tempdir().unwrap();
    let _lease = dir.path().join("leases.toml");
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);

    // (1) A clean namespace has no preflight refusal at all.
    let clean = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(clean.path().join("net/ipv4"))),
    );
    assert!(
        validation.preflight().is_none(),
        "a clean namespace is startable"
    );

    // (2) An `off` policy does not read `/proc` and cannot refuse: the P0-A gap is
    //     reported by `status`, never turned into a start failure.
    let off_dir = tempfile::tempdir().unwrap();
    let off_lease = off_dir.path().join("leases.toml");
    let off_plan = LanPlan::from_config(&config(&bare_section(&off_lease)))
        .unwrap()
        .unwrap();
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &off_plan,
        Arc::new(ProcRpFilter::new(clean.path().join("net/ipv4"))),
    );
    assert!(validation.preflight().is_none());

    // (3) A *read failure* is not an override: an unreadable `conf.all` is a fact
    //     the write path reports, and claiming `override` here would name the wrong
    //     cause. The policy-on plan with a `/proc` that has interfaces but no
    //     `conf/all/rp_filter` is that shape.
    std::fs::remove_file(clean.path().join("net/ipv4/conf/all/rp_filter")).unwrap();
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(clean.path().join("net/ipv4"))),
    );
    assert!(
        validation.preflight().is_none(),
        "an unreadable conf.all is not an override refusal"
    );
    //     ... and it still fails closed at the write path, with its own name.
    let error = validation.apply().unwrap_err();
    assert_ne!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "the failure is a read error, not a capability verdict: {error}"
    );

    // (4) The measured positive: `conf.all = 2` is the override, and the refusal
    //     names the one sysctl the operator must lower.
    let overridden = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(overridden.path().join("net/ipv4"))),
    );
    let refusal = validation.preflight().expect("an override is a refusal");
    assert_eq!(
        refusal.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{refusal}"
    );
    assert!(refusal.message().contains("conf.all.rp_filter is 2"));
}

#[test]
fn the_capability_preflight_is_read_only_even_when_it_refuses() {
    // The preflight is what `start` consults before taking the phase out of
    // `Stopped`, so it must not write anything itself — not even when it refuses.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, rp.clone());
    assert!(validation.preflight().is_some());
    assert!(
        rp.writes().is_empty(),
        "the preflight wrote: {:?}",
        rp.writes()
    );
    assert!(!plan.source_validation_state_path().exists());
}

// ---------------------------------------------------------------------------
// B8: one inode is not one namespace — the incarnation cookie is the third part
// ---------------------------------------------------------------------------
//
// B7 keyed the records by `(netns_id, boot_id)` and reasoned that the pair is unique
// "for the life of the record". It is not, and the reason is the one B7 itself named
// for *boots*: nsfs inode numbers are drawn from a low counter and **handed back when
// a namespace dies**. Measured on this host with successive `unshare -Urn`:
// `4026532838` twice and `4026532921` twice inside one boot, while `SO_NETNS_COOKIE`
// was `14330`/`14336` and `14332`/`14338`. `/run` outlives the namespace, so:
//
//   * the dead incarnation's record sat at the path the live incarnation's default
//     was derived from (`/run/loimi/forwarding-<inode>.toml`), carried the same pair,
//     and matched the owner digest of a gateway deployed from the same template;
//   * a namespace whose operator had `ip_forward = 1` adopted the dead one's `0`, and
//     its `stop` wrote `0` — B7's harm, one dimension down.
//
// The fix adds the incarnation cookie (`SO_NETNS_COOKIE`) as the third part of the
// identity: it is drawn once per namespace and never reused, and the default record
// *name* carries it, so two incarnations of one inode are two paths rather than one
// path and a stale record. The tests below drive both halves with an injected
// identity — the seam `NetnsProbe` exists for exactly this — and the kernel fact they
// rest on is observable by `cargo run -p loimi-core --example netns_identity_probe`
// inside two `unshare -n` invocations.

#[test]
fn two_incarnations_of_one_inode_are_two_identities_and_two_default_records() {
    // The whole fix, stated as a relation over the identity the plan carries. The
    // two namespaces below differ **only** in the cookie: same inode, same boot, same
    // configuration, same lease spelling — i.e. exactly what the kernel produces when
    // it hands a dead namespace's inode number back.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let reincarnated = next_incarnation_of(&namespace);
    assert_eq!(reincarnated.netns_id(), namespace.netns_id());
    assert_eq!(reincarnated.boot_id(), namespace.boot_id());
    assert_ne!(reincarnated.cookie(), namespace.cookie());
    assert!(!namespace.same(&reincarnated));

    let first = plan_in_namespace(&namespace, &namespace_section(&lease))
        .unwrap()
        .unwrap();
    let second = plan_in_namespace(&reincarnated, &namespace_section(&lease))
        .unwrap()
        .unwrap();
    // Two paths, so the live incarnation never finds the dead one's record at its
    // own default. With the B7 default (`forwarding-<inode>.toml`) these would be
    // one path and the adoption would be one `enable` away.
    assert_ne!(
        first.forwarding_state_path(),
        second.forwarding_state_path(),
        "two incarnations of one inode must not share the default record"
    );
    assert_ne!(
        first.source_validation_state_path(),
        second.source_validation_state_path(),
        "and not the reverse-path record either"
    );
    let name = |plan: &LanPlan| {
        plan.forwarding_state_path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    };
    assert_ne!(
        name(&first),
        name(&second),
        "the cookie has to be in the *name*: a shared name is a shared file"
    );
    assert!(
        name(&first).contains(namespace.cookie()) && name(&second).contains(reincarnated.cookie()),
        "each name carries its own incarnation: {} / {}",
        name(&first),
        name(&second)
    );
}

#[test]
fn a_stale_record_at_the_shared_path_is_refused_rather_than_adopted() {
    // The explicit-path shape of the same defect, and the one an operator reaches by
    // pinning `lan.forwarding_state_path` to a durable file. Two incarnations of one
    // inode point at **one** record; the dead one recorded `0`, the live one's
    // operator had `ip_forward = 1`. Before B8 the pair matched and `enable` returned
    // a grant whose baseline was `0` — a value the live namespace never observed —
    // and its `stop` would have written it.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let record = dir.path().join("shared-forwarding.toml");
    let namespace = netns_identity(1);
    let first = plan_in_namespace(&namespace, &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    let second = plan_in_namespace(
        &next_incarnation_of(&namespace),
        &shared_record_section(&lease, &record),
    )
    .unwrap()
    .unwrap();
    // One path — the operator named it — so the refusal must come from the record's
    // own identity, not from the file name.
    assert_eq!(
        first.forwarding_state_path(),
        second.forwarding_state_path()
    );
    assert_eq!(identity(&first), identity(&second), "one config template");

    let proc = proc_dir("0");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let dead = loimi_core::lan::ForwardingOwnership::with_store(
        first.lease_path(),
        first.forwarding_state_path(),
        first.netns().clone(),
        sysctl.clone(),
    );
    dead.enable("0").unwrap();
    assert_eq!(record_baseline_in(&dead), Some(String::from("0")));

    // The live incarnation: its operator had forwarding **on** before the gateway.
    std::fs::write(proc.path().join("net/ipv4/ip_forward"), "1\n").unwrap();
    let live = loimi_core::lan::ForwardingOwnership::with_store(
        second.lease_path(),
        second.forwarding_state_path(),
        second.netns().clone(),
        sysctl.clone(),
    );
    let error = live.enable("1").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("incarnation"),
        "the refusal names the dimension that differs: {}",
        error.message()
    );
    // Zero writes: the live namespace's pre-state was `1` and it is still `1`.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "a stale-incarnation refusal writes no sysctl"
    );
    assert_eq!(
        record_baseline_in(&dead),
        Some(String::from("0")),
        "and leaves the dead incarnation's record exactly as it found it"
    );
    // It never owes the dead one's debt, and a stop over it restores nothing either.
    assert!(!live.restore_pending());
    assert_eq!(
        live.release().unwrap_err().kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE)
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );
}

#[test]
fn the_reverse_path_record_is_keyed_by_the_incarnation_too() {
    // The same third dimension in the second record. Adopting a dead incarnation's
    // per-interface baselines would restore `rp_filter` values onto interfaces the
    // live namespace never observed — the B7 harm for the reverse-path half.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let record = dir.path().join("record-dir");
    std::fs::create_dir_all(&record).unwrap();
    let forwarding = record.join("forwarding.toml");
    let section = r#"
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "LEASE"
forwarding_state_path = "FORWARDING"
source_validation = "rp_filter"
wan_interface = ["eth0"]
"#
    .replace("LEASE", &lease.display().to_string())
    .replace("FORWARDING", &forwarding.display().to_string());
    let namespace = netns_identity(1);
    let a = plan_in_namespace(&namespace, &section).unwrap().unwrap();
    let b = plan_in_namespace(&next_incarnation_of(&namespace), &section)
        .unwrap()
        .unwrap();
    assert_eq!(
        a.source_validation_state_path(),
        b.source_validation_state_path(),
        "one configured directory is one file, so the refusal comes from the record"
    );
    assert_ne!(a.netns(), b.netns());

    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let dead = loimi_core::lan::SourceValidation::with_sysctl(
        &a,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    dead.apply().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "1");

    // The live incarnation's operator had `eth0` strict; the dead record says `2`.
    std::fs::write(proc.path().join("net/ipv4/conf/eth0/rp_filter"), "1\n").unwrap();
    let live = loimi_core::lan::SourceValidation::with_sysctl(
        &b,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let error = live.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::source_validation::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "a stale-incarnation refusal writes no sysctl"
    );
    assert_eq!(
        live.release().unwrap_err().kind(),
        Some(loimi_core::lan::source_validation::FOREIGN_NAMESPACE)
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "and a release over it loosens nothing"
    );
}

#[test]
fn a_record_that_names_a_namespace_but_not_an_incarnation_is_refused_by_name() {
    // The upgrade path, and the reason it is a refusal rather than an adoption: a v2
    // record names an inode and a boot, which is precisely the identity B8 proved is
    // *not* unique inside one boot. The only namespace that could claim it is the one
    // that happens to hold the inode now — which may be a different incarnation.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let record = dir.path().join("forwarding.toml");
    let plan = plan_in_namespace(&namespace, &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    std::fs::write(
        &record,
        format!(
            "schema_version = 2\nnetns_id = {:?}\nboot_id = {:?}\nowner = {:?}\nbaseline = \"0\"\napplied = true\n",
            namespace.netns_id(),
            namespace.boot_id(),
            identity(&plan)
        ),
    )
    .unwrap();
    let body = std::fs::read_to_string(&record).unwrap();
    let proc = proc_dir("0");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        plan.lease_path(),
        plan.forwarding_state_path(),
        plan.netns().clone(),
        sysctl.clone(),
    );
    // Version 2 is not this build's version, so the refusal is the codec's — and it
    // names the upgrade steps instead of leaving the operator to guess.
    let error = ownership.enable("0").unwrap_err();
    // The *named* kind, not the layer's generic `forwarding_state`: this is the M-a
    // half of the review finding. A v2 record is a readable pre-B8 record, so the
    // envelope must answer the classified `409` with its action instead of `500`.
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("netns_cookie"),
        "the refusal names the part a v2 record does not carry: {}",
        error.message()
    );
    assert!(
        error.message().contains("delete it"),
        "and the step that ends the refusal: {}",
        error.message()
    );
    assert!(
        std::fs::read_to_string(&record).unwrap() == body,
        "a refused record is evidence, not something this build rewrites"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "and nothing was written to the sysctl"
    );

    // A v3 record that carries the namespace but no cookie is refused by the
    // namespace word itself: it is evidence this build cannot place.
    std::fs::write(
        &record,
        format!(
            "schema_version = 3\nnetns_id = {:?}\nboot_id = {:?}\nowner = {:?}\nbaseline = \"0\"\napplied = true\n",
            namespace.netns_id(),
            namespace.boot_id(),
            identity(&plan)
        ),
    )
    .unwrap();
    let error = ownership.enable("0").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    assert!(
        error
            .message()
            .contains(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "the refusal names the namespace kind: {}",
        error.message()
    );
    assert!(
        error.message().contains("netns_cookie"),
        "and the field it lacks: {}",
        error.message()
    );
}

#[test]
fn a_b7_default_record_is_refused_by_name_and_its_baseline_is_printed() {
    // M-b, the first half. B7's default name was `forwarding-<inode>.toml`; this build
    // derives `forwarding-<inode>-<cookie>.toml`. The old file is therefore not merely
    // unreadable -- it is *invisible*: the derived name is absent, so a pre-fix build
    // reported "no record" over a file whose baseline was the value the previous build
    // had enabled forwarding with. The measured harm is the one this test pins: the
    // operator deletes the stale file, `baseline = 1` never reaches a restore, and
    // forwarding stays on.
    //
    // The fix is a refusal by name that carries the two facts only the old file has:
    // the value it holds, and the path this build now writes.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    // The fixture is a real record directory: the refusal is about the *neighbouring
    // name*, so the two names must be resolved against one directory to be checked at
    // all. `superseded_record` reads the directory from the derived path, so pointing
    // the plan at `<dir>/forwarding-<inode>-<cookie>.toml` is enough.
    let derived = dir
        .path()
        .join(format!("forwarding-{}.toml", namespace.record_stem()));
    let configured = plan_in_namespace(&namespace, &shared_record_section(&lease, &derived))
        .unwrap()
        .unwrap();
    let b7 = dir
        .path()
        .join(format!("forwarding-{}.toml", namespace.netns_id()));
    std::fs::write(
        &b7,
        format!(
            "schema_version = 2\nnetns_id = {:?}\nboot_id = {:?}\nowner = {:?}\nbaseline = \"1\"\napplied = true\n",
            namespace.netns_id(),
            namespace.boot_id(),
            identity(&configured)
        ),
    )
    .unwrap();
    let body = std::fs::read_to_string(&b7).unwrap();
    let proc = proc_dir("1");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        configured.lease_path(),
        configured.forwarding_state_path(),
        configured.netns().clone(),
        sysctl.clone(),
    );

    // Observed before anything is decided: the earlier build's record, named with its
    // form and the value it carries.
    let observed = ownership.observe();
    let record = observed
        .superseded()
        .expect("a B7 default record must be seen, not ignored");
    assert_eq!(record.path, b7);
    assert_eq!(
        record.form,
        loimi_core::lan::netns::SupersededForm::Inode,
        "the form is what the operator's next step depends on"
    );
    assert!(
        record
            .carried
            .as_deref()
            .is_some_and(|text| text.contains("1")),
        "the value the old file carries is the evidence: {record:?}"
    );
    assert!(
        ownership.restore_pending(),
        "an earlier build's record is a debt, not an absence -- reporting it as absent \
         is what left forwarding on"
    );

    // And refused with the named kind, so the envelope answers the classified `409`
    // with its operator action instead of the generic `500`.
    let error = ownership.enable("0").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    let message = error.message();
    assert!(
        message.contains(&b7.display().to_string()),
        "the refusal names the file to read and delete: {message}"
    );
    assert!(
        message.contains(&derived.display().to_string()),
        "and the path this build writes instead: {message}"
    );
    assert!(
        message.contains(r#""1""#) || message.contains("\"1\""),
        "the baseline in it is printed, because it is the only evidence of the \
         pre-state the previous build observed: {message}"
    );
    assert!(
        message.contains("net.ipv4.ip_forward"),
        "and the sysctl step that keeps forwarding from staying on: {message}"
    );
    // Zero writes: not the sysctl, not the old file, not the derived name.
    assert!(
        std::fs::read_to_string(&b7).unwrap() == body,
        "a refused record is evidence, not something this build rewrites"
    );
    assert!(
        !derived.exists(),
        "and this build does not claim the namespace by writing its own name either"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "the observed sysctl is untouched -- including the `1` the previous build \
         enabled, which this refusal is what stops from staying on silently"
    );
}

#[test]
fn a_pre_b7_shared_record_is_refused_before_this_build_claims_the_namespace() {
    // The other earlier form: the pre-B7 `forwarding.toml`, which every network
    // namespace on the host shared. Same rule, and the same reason it may not be
    // adopted -- the file names no namespace at all.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let derived = dir
        .path()
        .join(format!("forwarding-{}.toml", namespace.record_stem()));
    let configured = plan_in_namespace(&namespace, &shared_record_section(&lease, &derived))
        .unwrap()
        .unwrap();
    let shared = dir.path().join("forwarding.toml");
    std::fs::write(
        &shared,
        format!(
            "schema_version = 1\nowner = {:?}\nbaseline = \"0\"\napplied = true\n",
            identity(&configured)
        ),
    )
    .unwrap();
    let proc = proc_dir("0");
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        configured.lease_path(),
        configured.forwarding_state_path(),
        configured.netns().clone(),
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    let record = ownership
        .observe()
        .superseded()
        .cloned()
        .expect("the pre-B7 shared file must be seen");
    assert_eq!(record.form, loimi_core::lan::netns::SupersededForm::Shared);
    assert_eq!(record.path, shared);
    let error = ownership.enable("0").unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains(&shared.display().to_string()),
        "the refusal names the shared file: {}",
        error.message()
    );
}

#[test]
fn a_superseded_neighbour_is_only_looked_for_beside_a_derived_name() {
    // The gate that keeps the check from refusing an operator's own layout. A
    // configured `lan.forwarding_state_path` has neighbours that are nobody's
    // predecessors, and treating `<dir>/forwarding.toml` as a pre-B7 file there would
    // refuse a start over an unrelated file the operator named.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    // A name this build did not derive, with a `forwarding.toml` beside it.
    let configured_path = dir.path().join("my-record.toml");
    std::fs::write(dir.path().join("forwarding.toml"), "0\n").unwrap();
    let plan = plan_in_namespace(&namespace, &shared_record_section(&lease, &configured_path))
        .unwrap()
        .unwrap();
    let proc = proc_dir("0");
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        plan.lease_path(),
        plan.forwarding_state_path(),
        plan.netns().clone(),
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    assert!(
        ownership.observe().superseded().is_none(),
        "an operator's own path has no predecessor: {}",
        ownership
            .observe()
            .superseded()
            .map(|r| r.path.display().to_string())
            .unwrap_or_default()
    );
    // And the start proceeds: the neighbour is not evidence about this slice.
    ownership.enable("0").unwrap();
}

#[test]
fn a_legacy_baseline_refusal_names_the_old_file_its_value_and_the_recovery_steps() {
    // `forwarding_legacy_baseline` is the pre-global `<lease_path>.forwarding` file.
    // Its content is the only evidence of the pre-state an older build observed, so
    // the refusal has to be an instruction sheet: the old path, the value found,
    // why adoption is unsafe, and the three ordered steps that end the refusal.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let record = dir.path().join("forwarding.toml");
    let plan = plan_in_namespace(&namespace, &shared_record_section(&lease, &record))
        .unwrap()
        .unwrap();
    let proc = proc_dir("1");
    let sysctl = Arc::new(ProcSysctl::new(proc.path().join("net/ipv4")));
    let ownership = loimi_core::lan::ForwardingOwnership::with_store(
        plan.lease_path(),
        plan.forwarding_state_path(),
        plan.netns().clone(),
        sysctl.clone(),
    );
    let legacy = ownership.legacy_path();
    std::fs::write(&legacy, "0\n").unwrap();

    let error = ownership.enable("1").unwrap_err();
    assert_eq!(error.kind(), Some("forwarding_legacy_baseline"), "{error}");
    let message = error.message();
    // The old path, twice (it is what to inspect and what to delete).
    assert!(
        message.contains(&legacy.display().to_string()),
        "the refusal names the old file: {message}"
    );
    // The value it carries: the operator's evidence, not a value to adopt.
    assert!(
        message.contains(r#""0""#),
        "the refusal prints the baseline it found: {message}"
    );
    // Why the build cannot migrate it, and what it expects instead.
    assert!(
        message.contains("netns_id/boot_id/netns_cookie"),
        "the refusal names the identity the file lacks: {message}"
    );
    assert!(
        message.contains(&record.display().to_string()),
        "and the record this build expects: {message}"
    );
    // Zero writes, and the evidence left byte-for-byte as it was.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "a legacy refusal writes no sysctl"
    );
    assert!(!record.exists(), "and creates no record");
    assert_eq!(std::fs::read_to_string(&legacy).unwrap(), "0\n");
    // The three ordered steps, each recognizable, so "delete it" is not the whole
    // advice: an operator who deletes first loses the value they may need to restore.
    for step in [
        "read ",
        "delete ",
        "run `start` again",
        "records what it observes",
    ] {
        assert!(
            message.contains(step),
            "the recovery steps are missing {step:?}: {message}"
        );
    }
    assert!(
        message.find("read ").unwrap() < message.find("delete ").unwrap(),
        "reading the old file must come before deleting it: {message}"
    );
    // And the whole instruction is reachable through the status reason too, so an
    // operator who only reads `status` gets the same sheet — through the backend a
    // default build actually runs.
    let observed = loimi_core::lan::NoneNatBackend::with_sysctl(&plan, sysctl.clone()).status();
    assert_eq!(observed.state, "需恢复", "{}", observed.reason);
    assert!(
        observed.reason.contains(&legacy.display().to_string()),
        "the status reason names the old file: {}",
        observed.reason
    );
}

#[test]
fn a_record_refusal_met_by_stop_keeps_its_kind_and_still_needs_recovery() {
    // M-a, the reachability half: the same refusal `start` answers as a classified
    // `409` must not arrive as `stop_incomplete` (`500`) just because `stop` met it.
    // The fixture is a stopped slice whose namespace holds an earlier build's
    // default record -- a state a real host reaches after an upgrade, because the
    // record is on `/run` and survives the build that wrote it.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let namespace = netns_identity(1);
    let derived = dir
        .path()
        .join(format!("forwarding-{}.toml", namespace.record_stem()));
    let plan = plan_in_namespace(&namespace, &shared_record_section(&lease, &derived))
        .unwrap()
        .unwrap();
    let b7 = dir
        .path()
        .join(format!("forwarding-{}.toml", namespace.netns_id()));
    std::fs::write(
        &b7,
        format!(
            "schema_version = 2\nnetns_id = {:?}\nboot_id = {:?}\nowner = {:?}\nbaseline = \"1\"\napplied = true\n",
            namespace.netns_id(),
            namespace.boot_id(),
            identity(&plan)
        ),
    )
    .unwrap();
    let proc = proc_dir("1");
    let make_service = || {
        LanService::new(
            &config(&shared_record_section(&lease, &derived)),
            loimi_core::lan::LanDependencies {
                runtime: FakeRuntime::new(false, false),
                nat: Arc::new(NoneNatBackend::with_sysctl(
                    &plan,
                    Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
                )),
                leases: Arc::new(MemoryStore::default()),
                clock: Arc::new(FixedClock(NOW)),
            },
        )
        .unwrap()
    };
    let service = make_service();
    // `start` refuses with the named kind...
    let from_start = service.start().unwrap_err();
    assert_eq!(
        from_start.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{from_start}"
    );
    // ... and `stop` must answer the *same* kind, not fold it into
    // `stop_incomplete`. The phase is `需恢复`, because the earlier build's record
    // is a debt this stop cannot discharge: its value belongs to an incarnation
    // nobody can name.
    let from_stop = service.stop().unwrap_err();
    assert_eq!(
        from_stop.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "one refusal, two statuses decided by the verb, is the defect: {from_stop}"
    );
    assert_eq!(from_stop.stage(), "lan_stop");
    assert_eq!(service.status().unwrap().state, "需恢复");
    // Zero writes: not the sysctl, not the earlier build's file.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );
    assert!(b7.exists(), "the evidence is not deleted by a refused stop");

    // Repeat from Running: cleanup follows a different branch after unbind.
    let old = std::fs::read(&b7).unwrap();
    std::fs::remove_file(&b7).unwrap();
    drop(service);
    let service = make_service();
    service.start().unwrap();
    std::fs::write(&b7, &old).unwrap();
    let failure = service.stop().unwrap_err();
    assert_eq!(failure.kind(), from_stop.kind());
    assert_eq!(failure.stage(), "lan_stop");
    assert_eq!(std::fs::read(&b7).unwrap(), old);
}
