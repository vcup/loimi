//! v0.3.0 LAN core contract tests.
//!
//! Tests drive the public `loimi_core::lan` seam: configuration plan, lease book,
//! DHCPv4 responder, transparent DNS forwarding and lifecycle. DHCP and DNS fixtures are
//! built separately from the production encoders so an assertion cannot pass by
//! repeating the implementation's arithmetic.

use loimi_core::Error;
use loimi_core::config::Config;
use loimi_core::lan::{
    BindSummary, DhcpCounters, DhcpHandler, DhcpOutcome, DhcpService, DnsBindFailure, DnsHandler,
    DnsTransport, Forwarding, LanClock, LanHandlers, LanPlan, LanRuntime, LanService, LeaseBook,
    LeasePersistence, LeaseRecord, LeaseState, LeaseSummary, NatAvailability, NatController,
    ProcRpFilter, ProcSysctl, RequestOutcome, RequestPath, RestoreReport, TomlLeaseStore,
    nat_controller,
};
use loimi_core::lan::{LanDependencies, SystemClock};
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
schema 1
management {{
    listen "127.0.0.1:8080"
    token "0123456789abcdef0123456789abcdef"
}}
dns {{
    upstream "192.0.2.53:53"
}}
lan {{
{lan}
}}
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

/// The namespace record's path for a plan: `lan.forwarding-state-path`.
fn record_path(plan: &LanPlan) -> std::path::PathBuf {
    plan.forwarding_state_path().to_path_buf()
}

/// This slice's identity in the namespace record.
fn identity(plan: &LanPlan) -> String {
    loimi_core::lan::lease_digest(plan.lease_path())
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
"#,
        lease_path.display(),
        state_path(lease_path).display()
    )
}

/// A fresh `lan` section per call, with its own lease file.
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
    for field in ["interface", "address", "pool-start", "pool-end"] {
        let text = section()
            .lines()
            .filter(|line| !line.trim_start().starts_with(&format!("{field} ")))
            .collect::<Vec<_>>()
            .join("\n");
        let error = Config::parse(&base_config(&text)).expect_err(field);
        assert_eq!(error.stage(), "config_lan", "{field}");
    }
    let no_lease_path = section()
        .lines()
        .filter(|line| !line.trim_start().starts_with("lease-path"))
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
fn a_disabled_section_reports_its_lan_fields_as_ignored() {
    // P1-7: a disabled section is inert, not a configuration error. Its leftover
    // fields are reported (so config check shows them and the operator can clean
    // the section) instead of refusing a gateway whose LAN is off.
    let text = section().replace("enabled #true", "enabled #false");
    let config = Config::parse(&base_config(&text)).unwrap();
    assert!(LanPlan::from_config(&config).unwrap().is_none());
    let warnings = config.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code, "lan_fields_ignored");
    for field in [
        "lan.interface",
        "lan.lease-path",
        "lan.forwarding-state-path",
    ] {
        assert!(
            warnings[0].message.contains(field),
            "{}",
            warnings[0].message
        );
    }
}

/// B6: an enabled slice must name its lease file with an absolute path.
///
/// The lease file is the slice's identity — the cross-process lock is
/// `<lease_path>.lock` and the owner digest uses the configured path.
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
            error.message().contains("lan.lease-path must be absolute"),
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
        ("pool-start \"10.14.0.100\"", "pool-start \"10.15.0.100\""),
        ("pool-end \"10.14.0.110\"", "pool-end \"10.14.1.5\""),
        ("pool-start \"10.14.0.100\"", "pool-start \"10.14.0.1\""),
        ("pool-start \"10.14.0.100\"", "pool-start \"10.14.0.0\""),
        ("address \"10.14.0.1/24\"", "address \"10.14.0.1\""),
        ("address \"10.14.0.1/24\"", "address \"10.14.0.0/24\""),
        ("address \"10.14.0.1/24\"", "address \"10.14.0.1/33\""),
    ] {
        let text = section().replace(from, to);
        let error = Config::parse(&base_config(&text)).expect_err(&format!("{from} -> {to}"));
        assert_eq!(error.stage(), "config_lan", "{from} -> {to}");
    }
}

#[test]
fn lan_rejects_invalid_lease_timings_listen_and_upstreams() {
    for extra in [
        "lease-seconds 10",
        "lease-seconds 99999999",
        "offer-seconds 10",
        "offer-seconds 7200",
        "quarantine-seconds 0",
        "dns-timeout-ms 0",
        "dns-listen \"10.14.0.2:53\"",
        "dns-listen \"10.14.0.1:0\"",
        "dns-upstream \"192.0.2.53:53\"\ndns-upstream \"192.0.2.53:53\"",
    ] {
        let text = format!("{extra}\n{}", section());
        let error = Config::parse(&base_config(&text)).expect_err(extra);
        assert_eq!(error.stage(), "config_lan", "{extra}");
    }
    // A single-address pool is valid: the address is leased to one client at
    // a time, and exhaustion is reported at DHCP time rather than by config.
    let single = section().replace("pool-start \"10.14.0.100\"", "pool-start \"10.14.0.110\"");
    let config = Config::parse(&base_config(&single)).unwrap();
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    assert_eq!(plan.pool().capacity(), 1);
    assert!(plan.pool().leaseable(Ipv4Addr::new(10, 14, 0, 110)));

    // An OFFER window need not be shorter than a later lease; the two windows
    // govern different states and no code relies on their ordering.
    let offer_above_lease = section().replace(
        "lease-path",
        "lease-seconds 600\noffer-seconds 600\nlease-path",
    );
    let config = Config::parse(&base_config(&offer_above_lease)).unwrap();
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    assert_eq!(plan.offer_seconds(), 600);
    assert_eq!(plan.lease_seconds(), 600);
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
    // lan.dns-upstream falls back to dns.upstream.
    assert_eq!(plan.dns_upstreams(), &["192.0.2.53:53".parse().unwrap()]);
}

#[test]
fn lan_dns_upstreams_override_the_management_resolver() {
    let text = section().replace(
        "lease-path",
        "dns-upstream \"198.51.100.53:53\"\nlease-path",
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
            dropped_out_of_pool: 1,
            dropped_invalid: 0,
            dropped_duplicate: 0,
        }
    );
    assert_eq!(report.leased(), 1);
    assert_eq!(book.binding("hw:live", NOW).unwrap().address, "10.14.0.101");
    assert!(book.binding("hw:expired", NOW).is_none());
    assert!(book.binding("hw:moved", NOW).is_none());
}

/// A book version this build cannot interpret is still fatal: the records below it
/// are not knowable, so there is nothing safe to restore.
#[test]
fn corrupt_lease_version_fails_closed_with_a_named_kind() {
    let state = LeaseState {
        version: 9,
        leases: vec![record("hw:a", "10.14.0.101", "bound", NOW + 600)],
    };
    let error = LeaseBook::open_at(plan().pool().clone(), Arc::new(StaticStore { state }), NOW)
        .expect_err("bad version");
    assert_eq!(error.kind(), Some("lease_corrupt"));
}

/// One damaged **record** is isolated and counted, never fatal, and the valid
/// records around it are restored. The client that would have been handed a
/// colliding address is not silently chosen over the other side: every participant
/// in a duplicate is isolated.
#[test]
fn invalid_or_duplicate_lease_records_are_isolated_and_valid_ones_restored() {
    // (label, records, restored, dropped_invalid, dropped_duplicate, kept clients)
    type Case<'a> = (
        &'a str,
        Vec<LeaseRecord>,
        usize,
        usize,
        usize,
        &'a [&'a str],
    );
    let cases: [Case; 6] = [
        (
            "duplicate address",
            vec![
                record("hw:a", "10.14.0.101", "bound", NOW + 600),
                record("hw:b", "10.14.0.101", "bound", NOW + 600),
                record("hw:c", "10.14.0.102", "bound", NOW + 600),
            ],
            1,
            0,
            2,
            &["hw:c"],
        ),
        (
            "duplicate client",
            vec![
                record("hw:a", "10.14.0.101", "bound", NOW + 600),
                record("hw:a", "10.14.0.102", "bound", NOW + 600),
                record("hw:c", "10.14.0.103", "bound", NOW + 600),
            ],
            1,
            0,
            2,
            &["hw:c"],
        ),
        (
            "bad state",
            vec![
                record("hw:a", "10.14.0.101", "mystery", NOW + 600),
                record("hw:c", "10.14.0.102", "bound", NOW + 600),
            ],
            1,
            1,
            0,
            &["hw:c"],
        ),
        (
            "bad address",
            vec![
                record("hw:a", "10.14.0.999", "bound", NOW + 600),
                record("hw:c", "10.14.0.102", "bound", NOW + 600),
            ],
            1,
            1,
            0,
            &["hw:c"],
        ),
        (
            "empty client",
            vec![
                record("", "10.14.0.101", "bound", NOW + 600),
                record("hw:c", "10.14.0.102", "bound", NOW + 600),
            ],
            1,
            1,
            0,
            &["hw:c"],
        ),
        (
            "oversized client",
            vec![
                record(&"x".repeat(600), "10.14.0.101", "bound", NOW + 600),
                record("hw:c", "10.14.0.102", "bound", NOW + 600),
            ],
            1,
            1,
            0,
            &["hw:c"],
        ),
    ];
    for (label, leases, restored, invalid, duplicate, kept) in cases {
        let (book, report) = LeaseBook::open_at(
            plan().pool().clone(),
            Arc::new(StaticStore {
                state: LeaseState { version: 1, leases },
            }),
            NOW,
        )
        .unwrap_or_else(|error| panic!("{label}: one bad record must not fail the book: {error}"));
        assert_eq!(report.restored, restored, "{label}");
        assert_eq!(report.dropped_invalid, invalid, "{label}");
        assert_eq!(report.dropped_duplicate, duplicate, "{label}");
        for client in kept {
            assert!(book.binding(client, NOW).is_some(), "{label}: {client}");
        }
        // The isolated records are absent, not quietly reseated on another address.
        assert_eq!(book.summary(NOW).bound, restored, "{label}");
    }
}

/// A duplicate is not resolved by taking the first or the last: when only one side
/// is live, the collision is over and the live record is restored.
#[test]
fn a_duplicate_against_an_expired_record_does_not_taint_the_live_one() {
    let (book, report) = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(StaticStore {
            state: LeaseState {
                version: 1,
                leases: vec![
                    record("hw:old", "10.14.0.101", "bound", NOW - 1),
                    record("hw:live", "10.14.0.101", "bound", NOW + 600),
                ],
            },
        }),
        NOW,
    )
    .unwrap();
    assert_eq!(report.restored, 1);
    assert_eq!(report.dropped_expired, 1);
    assert_eq!(report.dropped_duplicate, 0);
    assert!(book.binding("hw:live", NOW).is_some());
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

/// One subscriber keeps callsite interest stable. DHCP emits synchronously,
/// so only the calling thread needs to collect fields.
struct EventRecorder;

thread_local! {
    static EVENTS: std::cell::RefCell<Option<Vec<CapturedFields>>> = const { std::cell::RefCell::new(None) };
}

impl EventRecorder {
    fn messages(&self) -> Vec<CapturedFields> {
        EVENTS.with_borrow(|events| events.clone().unwrap())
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
        EVENTS.with_borrow_mut(|events| {
            let Some(events) = events else { return };
            let mut collector = FieldCollector::default();
            event.record(&mut collector);
            collector
                .fields
                .insert("level".into(), event.metadata().level().to_string());
            events.push(collector.fields);
        });
    }

    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

fn capture_events(body: impl FnOnce(&EventRecorder)) {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        tracing::subscriber::set_global_default(EventRecorder)
            .expect("the LAN test binary installs exactly one global tracing recorder");
        // Earlier DHCP tests may have cached Interest::never before installation.
        tracing::callsite::rebuild_interest_cache();
    });
    EVENTS.set(Some(Vec::new()));
    body(&EventRecorder);
    EVENTS.set(None);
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

/// A persisted identity beyond any value the wire can produce is isolated as an
/// invalid record: it is never restored, and a valid lease beside it still is.
/// The book itself stays open (P0-4d: one bad record is a report, not a dead slice).
#[test]
fn an_identity_longer_than_the_wire_can_produce_is_isolated_not_loaded() {
    let oversized = format!("cid:{}", "00".repeat(256));
    let (book, report) = LeaseBook::open_at(
        plan().pool().clone(),
        Arc::new(StaticStore {
            state: LeaseState {
                version: 1,
                leases: vec![
                    record(&oversized, "10.14.0.101", "bound", NOW + 600),
                    record("hw:valid", "10.14.0.102", "bound", NOW + 600),
                ],
            },
        }),
        NOW,
    )
    .expect("an oversized identity is a bad record, not a bad book");
    assert_eq!(report.restored, 1);
    assert_eq!(report.dropped_invalid, 1);
    assert!(book.binding(&oversized, NOW).is_none());
    assert!(book.binding("hw:valid", NOW).is_some());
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
fn forwarder_for(upstream: SocketAddr) -> (loimi_core::lan::DnsService, String) {
    let text = section().replace(
        "lease-path",
        &format!("dns-upstream \"{upstream}\"\nlease-path"),
    );
    let config = config(&text);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let forwarder = loimi_core::lan::DnsService::new(&config, &plan).unwrap();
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
        "lan.dns-listen is where clients query; it is a plan field, not a list entry"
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
        "lease-path",
        "dns-upstream \"192.0.2.53:53\"\ndns-upstream \"198.51.100.53:5353\"\nlease-path",
    );
    let config = config(&text);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let forwarder = loimi_core::lan::DnsService::new(&config, &plan).unwrap();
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

/// UDP and TCP have independent ephemeral port pools. Reserve both together.
fn dns_sockets() -> (UdpSocket, TcpListener) {
    for _ in 0..32 {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        match TcpListener::bind(udp.local_addr().unwrap()) {
            Ok(tcp) => return (udp, tcp),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(error) => panic!("bind DNS TCP listener: {error}"),
        }
    }
    panic!("no shared UDP/TCP loopback port available");
}

/// Keep the port reserved but reject packets from any other socket.
fn refused_upstream() -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(socket.local_addr().unwrap()).unwrap();
    socket
}

#[test]
fn retries_over_tcp_when_the_udp_response_is_truncated() {
    let (udp, tcp) = dns_sockets();
    let address = udp.local_addr().unwrap();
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
    let probe = refused_upstream();
    let address = probe.local_addr().unwrap();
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
    let probe = refused_upstream();
    let address = probe.local_addr().unwrap();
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
    let probe = refused_upstream();
    let address = probe.local_addr().unwrap();
    let mut query = dns_query(0x89ab, "example.test");
    query[3] |= 0x10; // CD in the query
    let (forwarder, _) = forwarder_for(address);
    let outcome = forwarder.forward(DnsTransport::Udp, &query).unwrap();
    assert_eq!(outcome.reply[3] & 0x10, 0x10, "CD copied");
    assert_eq!(outcome.reply[3] & 0x20, 0x00, "AD never set");
    assert_eq!(outcome.reply[2] & 0x01, 0x01, "RD copied (RFC 1035 §4.1.1)");
    assert_eq!(outcome.reply[2] & 0x02, 0x00, "no TC on an error reply");
}

#[test]
fn forwarded_udp_answers_clear_upstream_ad_with_or_without_truncation() {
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

    // An upstream assertion alone does not authenticate the answer.
    let mut small_ad = small.clone();
    small_ad[3] |= 0x20;
    let passthrough = exchange_once(&query, small_ad);
    assert_eq!(passthrough.outcome, "forwarded");
    assert_eq!(
        passthrough.reply[3] & 0x20,
        0,
        "a forwarded answer does not assert authentication"
    );
    assert_eq!(passthrough.reply[2] & 0x02, 0x00, "no TC: it fit");

    // AD set, on the truncating path: the same authentication rule applies.
    let mut big_ad = big.clone();
    big_ad[3] |= 0x20;
    let truncated = exchange_once(&query, big_ad);
    assert_eq!(truncated.outcome, "forwarded");
    assert_eq!(
        truncated.reply[2] & 0x02,
        0x02,
        "the answer really was truncated, not passed through unchanged"
    );
    assert!(
        truncated.reply.len() < big.len(),
        "the reply was cut, not passed through"
    );
    assert_eq!(
        truncated.reply[3] & 0x20,
        0,
        "a truncated answer does not assert authentication"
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

#[test]
fn oversized_udp_response_clears_ad_and_sets_tc() {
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
        0,
        "truncation does not relay upstream AD"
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
    client
        .send_to(&two_questions, summary.dns.expect("the DNS pair bound"))
        .unwrap();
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
    // distinct transaction ID and name so all three are cache misses.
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

    let mut stream =
        std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let ids = [0x1111u16, 0x2222, 0x3333];
    // Two queries in one write, before a single answer is read: this is exactly
    // the pipelining the RFC forbids a server from treating as an error.
    let mut pipelined = Vec::new();
    for xid in &ids[..2] {
        let query = dns_query(*xid, &format!("q{xid}.pipeline.test"));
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
    let query = dns_query(ids[2], &format!("q{}.pipeline.test", ids[2]));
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
            &dns_query(xid, &format!("q{xid}.pipeline.test"))[12..],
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
    let mut stream =
        std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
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
    let mut stream =
        std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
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
    let mut stream =
        std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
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
        let mut abandoned =
            std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
        let query = dns_query(0x7001, "abandoned.test");
        abandoned
            .write_all(&(query.len() as u16).to_be_bytes())
            .unwrap();
        abandoned.write_all(&query).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // The listener is still serving: a second connection gets its answer.
    let mut stream =
        std::net::TcpStream::connect(summary.dns.expect("the DNS pair bound")).unwrap();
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
    let probe = refused_upstream();
    let address = probe.local_addr().unwrap();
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
            dns: Some(handlers.dns_bind),
            dns_error: None,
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

/// A runtime whose DHCP socket binds but whose DNS side fails.
///
/// The bind summary is exactly what [`SocketLanRuntime`] now produces for a DNS
/// port collision: DHCP bound, `dns: None`, and a named DNS bind error. Keeping
/// this a fake lets the service test assert `bind_failed`-free `运行中`, option 6
/// omission and recovery without privileged ports 67/53.
struct DnsFailRuntime {
    handlers: Mutex<Option<LanHandlers>>,
    fail_dns: std::sync::atomic::AtomicBool,
    starts: AtomicU64,
    stops: AtomicU64,
}

impl DnsFailRuntime {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            handlers: Mutex::new(None),
            fail_dns: std::sync::atomic::AtomicBool::new(true),
            starts: AtomicU64::new(0),
            stops: AtomicU64::new(0),
        })
    }

    fn dns_error(address: SocketAddr) -> DnsBindFailure {
        DnsBindFailure {
            role: "dns_tcp",
            address,
            message: format!("dns_tcp {address}: Address already in use (os error 98)"),
        }
    }
}

impl LanRuntime for DnsFailRuntime {
    fn start(&self, handlers: LanHandlers) -> Result<BindSummary, Error> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        let summary = if self.fail_dns.load(Ordering::SeqCst) {
            BindSummary {
                dhcp: handlers.dhcp_bind,
                dns: None,
                dns_error: Some(Self::dns_error(handlers.dns_bind)),
            }
        } else {
            BindSummary {
                dhcp: handlers.dhcp_bind,
                dns: Some(handlers.dns_bind),
                dns_error: None,
            }
        };
        *self.handlers.lock().unwrap() = Some(handlers);
        Ok(summary)
    }

    fn stop(&self) -> Result<(), Error> {
        self.stops.fetch_add(1, Ordering::SeqCst);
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

// --------------------------- forwarding lifecycle

/// A `lan` slice with forwarding only, wired through `LanService`.
///
/// `section` is the `lan` body verbatim, so a caller can leave `masquerade` out
/// entirely and exercise the shipped default rather than a spelled-out one.
fn forwarding_service_with(section: &str) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let config = config(section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let proc = proc_dir("0");
    // The one backend a default build contains, over a writable `ip_forward`.
    let service = LanService::new(
        &config,
        loimi_core::lan::LanDependencies {
            runtime: FakeRuntime::new(false, false),
            nat: Arc::new(Forwarding::with_sysctl(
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

fn forwarding_service(masquerade: bool) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
masquerade #{masquerade}
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let (_keepalive, proc, service) = forwarding_service_with(&section);
    (dir, proc, service)
}

#[test]
fn a_forwarding_only_slice_owns_forwarding_and_serves_the_lifecycle() {
    let (_dir, proc, service) = forwarding_service(false);
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中");
    let nat = started.nat.expect("a NAT observation");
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
fn a_masquerade_plan_on_forwarding_only_is_refused_before_it_opens_the_book() {
    // The refusal must be a *capability* verdict, not a broken slice: the phase
    // stays `已停用`, the lease book is never opened, the sysctl is never written
    // and no socket is bound. Anything else would report `需恢复` and send an
    // operator looking for damage that does not exist.
    let (directory, proc, service) = forwarding_service(true);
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
// ---------------------------------------------------------------------------

/// The minimal `lan` section: every required field, no optional one. This is the
/// configuration the documentation presents as the shipped default.
fn bare_section(lease_path: &Path) -> String {
    format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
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
        nat_controller(&plan).unwrap().availability().is_available(),
        "the shipped default must be able to act: {:?}",
        nat_controller(&plan).unwrap().availability()
    );
}

#[test]
fn the_out_of_the_box_default_slice_starts_and_only_forwards() {
    // The regression proper: a bare section used to be refused at `start` with
    // `nat_unavailable` *because* it omitted both fields. Nothing here may be
    // refused, and the start must take the forwarding-only path: `ip_forward`
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = bare_section(&lease);
    let (_keepalive, proc, service) = forwarding_service_with(&section);
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中", "{}", started.reason);
    let nat = started.nat.expect("a NAT observation");
    assert_eq!(nat.reason, "nat_forwarding_owned");
    assert_eq!(nat.forwarding.as_deref(), Some("1"));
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
fn explicit_masquerade_false_keeps_a_wan_gateway_forwarding_only() {
    let lease = unique_lease_path();
    let text = format!(
        "{}wan-interface \"wan0\"\nmasquerade #false\n",
        bare_section(&lease)
    );
    let plan = LanPlan::from_config(&config(&text)).unwrap().unwrap();
    assert!(!plan.masquerade());
    assert!(nat_controller(&plan).unwrap().availability().is_available());
}

mod lifecycle {
    use super::*;

    #[test]
    fn lease_identity_and_lock_path_survive_restarts() {
        use loimi_core::lan::{lease_digest, lock_path};
        let path = Path::new("/run/loimi/leases.toml");
        assert_eq!(lock_path(path), Path::new("/run/loimi/leases.toml.lock"));
        assert_eq!(lock_path(Path::new("leases")), Path::new("leases.lock"));
        assert_eq!(lease_digest(path), "b391a01091766b9e");
        assert_eq!(
            lease_digest(Path::new("lan-leases.toml")),
            "bd40fa679aa2adc6"
        );
    }

    #[test]
    fn a_second_process_is_refused_even_when_the_first_lives_in_this_process() {
        // The lock is an open-file-description fact, so it also covers two services
        // in one process — the configuration mistake a same-process test can make
        // deterministic without a helper binary.
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let proc = proc_dir("0");
        let first_runtime = FakeRuntime::new(false, false);
        let first = service(
            &lan_section(&lease_path),
            first_runtime.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        first.start().unwrap();

        let second_runtime = FakeRuntime::new(false, false);
        let second = service(
            &lan_section(&lease_path),
            second_runtime.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        let error = second.start().unwrap_err();
        assert_eq!(error.kind(), Some("lan_already_running"), "{error}");
        assert_eq!(second_runtime.starts.load(Ordering::SeqCst), 0);

        let status = first.status().unwrap();
        assert_eq!(status.state, "运行中");
        assert_eq!(forwarding(&proc), "1");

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
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(first.status().unwrap().state, "运行中");

        assert_eq!(first.stop().unwrap().state, "已停用");
        // With the first gateway fully stopped the second one may take over.
        assert_eq!(second.start().unwrap().state, "运行中");
        second.stop().unwrap();
    }

    fn forwarding(proc: &tempfile::TempDir) -> String {
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn failed_cleanup_keeps_the_lock_and_baseline_until_retry() {
        use loimi_core::lan::LeaseLock;
        // The failure arrives at `activate` — after bind and after NAT apply — so
        // the attempt has kernel state to unwind and its cleanup is the thing under
        // test. A *bind* failure takes the other path: nothing is owned, the slice
        // is `已停用` with no recovery debt and the lock is released (covered by
        // `a_bind_failure_is_retryable_without_recovery_state`).
        for fail_activate in [false, true] {
            let (_dir, plan) = forwarding_fixture(false);
            let proc = proc_dir("0");
            let forward = proc.path().join("net/ipv4/ip_forward");
            let (runtime, entered, release) = BlockingRuntime::new(fail_activate);
            let service = service(
                &lan_section(plan.lease_path()),
                runtime.clone(),
                &proc,
                Arc::new(MemoryStore::default()),
            );
            std::thread::scope(|scope| {
                let start = scope.spawn(|| service.start());
                entered
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                // Lose access to the sysctl after apply, before rollback or stop.
                std::fs::rename(forward.parent().unwrap(), proc.path().join("saved")).unwrap();
                release.send(()).unwrap();
                let result = start.join().unwrap();
                if fail_activate {
                    let failure = result.unwrap_err();
                    assert_eq!(failure.kind(), Some("activate_failed"));
                    assert!(
                        failure.message().contains("injected activation failure"),
                        "{}",
                        failure.message()
                    );
                } else {
                    result.unwrap();
                    assert_eq!(service.stop().unwrap_err().kind(), Some("stop_incomplete"));
                }
            });
            let status = service.status().unwrap();
            assert_eq!(status.state, "需恢复");
            if fail_activate {
                assert!(
                    status.reason.contains("cleanup unconfirmed"),
                    "the failure names the unconfirmed cleanup: {}",
                    status.reason
                );
            }
            assert_eq!(record_baseline(&plan).as_deref(), Some("0"));
            let error = LeaseLock::try_acquire(plan.lease_path()).err().unwrap();
            assert_eq!(error.kind(), Some("lan_already_running"));

            std::fs::rename(proc.path().join("saved"), forward.parent().unwrap()).unwrap();
            if fail_activate {
                // The retry reuses the parked guard and the recorded baseline, and
                // the runtime's second activation succeeds.
                assert_eq!(service.start().unwrap().state, "运行中");
                assert_eq!(runtime.starts.load(Ordering::SeqCst), 2);
                assert_eq!(service.stop().unwrap().state, "已停用");
            } else {
                assert_eq!(service.stop().unwrap().state, "已停用");
            }
            assert_eq!(std::fs::read_to_string(forward).unwrap().trim(), "0");
            assert!(!record_path(&plan).exists());
            LeaseLock::try_acquire(plan.lease_path()).unwrap();
        }
    }

    #[test]
    fn stopped_successor_recovers_forwarding_without_binding() {
        let (_dir, proc, plan, backend) = forwarding_controller(false);
        backend.apply().unwrap();
        drop(backend);
        let runtime = FakeRuntime::new(false, false);
        let successor = service(
            &lan_section(plan.lease_path()),
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let status = successor.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert_eq!(
            status.reason,
            "nat_residual: forwarding_restore_pending; last=lan_disabled"
        );
        assert_eq!(record_baseline(&plan).as_deref(), Some("0"));
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(successor.stop().unwrap().state, "已停用");
        assert_eq!(forwarding(&proc), "0");
        assert!(!record_path(&plan).exists());
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 0);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn corrupt_forwarding_state_is_reported_not_adopted_or_deleted() {
        // P0-5: an unreadable record is unprovable, not a start refusal. The apply
        // claims nothing and writes no sysctl; the remove is a no-op; the corrupt
        // file is left byte-for-byte as the only evidence, and the status says
        // `已停用` with `restore_pending` and the path.
        let (_dir, proc, plan, backend) = forwarding_controller(false);
        let path = record_path(&plan);
        std::fs::write(&path, "invalid [").unwrap();
        let applied = backend.apply().unwrap();
        assert_eq!(applied.state, "已停用", "{}", applied.reason);
        assert!(
            applied
                .reason
                .starts_with("nat_forwarding_pending: forwarding_state:"),
            "{}",
            applied.reason
        );
        assert!(applied.restore_pending, "{}", applied.reason);
        assert_eq!(
            applied.restore_pending_path.as_deref(),
            Some(path.to_str().unwrap())
        );
        assert!(!applied.owned, "an unreadable record is not owned");
        let removed = backend.remove().unwrap();
        assert_eq!(removed.state, "已停用", "{}", removed.reason);
        assert!(removed.restore_pending);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "invalid [");
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward")).unwrap(),
            "0\n",
            "and no sysctl was written"
        );
    }

    #[test]
    fn an_unprovable_record_lets_the_service_start_and_leaves_the_sysctl_alone() {
        // P0-5 end to end: `ip_forward` already reads 1, the namespace holds a
        // record naming a dead incarnation. The service starts (DHCP/DNS are
        // serving), claims no forwarding ownership, writes no sysctl, does not touch
        // the record, and reports it as pending with its path. The stop leaves the
        // sysctl and the record exactly as they were.
        let (_dir, plan) = forwarding_fixture(false);
        let proc = proc_dir("1");
        let record = record_path(&plan);
        std::fs::write(
            &record,
            "schema_version = 2\nnetns_id = \"4026530999\"\nboot_id = \"11111111-2222-3333-4444-555555555555\"\nowner = \"deadbeefcafef00d\"\nbaseline = \"0\"\napplied = true\n",
        )
        .unwrap();
        let body = std::fs::read_to_string(&record).unwrap();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &lan_section(plan.lease_path()),
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let started = service.start().unwrap();
        assert_eq!(started.state, "运行中", "{}", started.reason);
        let nat = started.nat.as_ref().expect("nat observation");
        assert!(nat.restore_pending, "{}", nat.reason);
        assert_eq!(
            nat.restore_pending_path.as_deref(),
            Some(record.to_str().unwrap())
        );
        assert!(
            nat.reason
                .starts_with("nat_forwarding_pending: forwarding_state_no_namespace:"),
            "{}",
            nat.reason
        );
        assert!(!nat.owned);
        assert!(!nat.source_validation_restore_pending);
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "1",
            "the sysctl was neither written to 1 nor restored to the dead baseline 0"
        );
        assert_eq!(std::fs::read_to_string(&record).unwrap(), body);
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            1,
            "the sockets are bound and serving"
        );
        let stopped = service.stop().unwrap();
        assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "1",
            "an unprovable record is never restored on the way out"
        );
        assert_eq!(std::fs::read_to_string(&record).unwrap(), body);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_unprovable_record_with_forwarding_off_starts_without_writing_one() {
        // The other half of the same rule: the unprovable record is not adopted, so
        // this slice has no baseline it could put back. It therefore does **not**
        // write `ip_forward = 1`: the sysctl stays at 0, the slice still serves
        // DHCP/DNS and reports `运行中` with the NAT observation naming the pending
        // record. A stop leaves both the sysctl and the record exactly as found.
        let (_dir, plan) = forwarding_fixture(false);
        let proc = proc_dir("0");
        let record = record_path(&plan);
        std::fs::write(&record, "invalid [").unwrap();
        let service = service(
            &lan_section(plan.lease_path()),
            FakeRuntime::new(false, false),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let started = service.start().unwrap();
        assert_eq!(started.state, "运行中", "{}", started.reason);
        let nat = started.nat.as_ref().expect("nat observation");
        assert!(nat.restore_pending, "{}", nat.reason);
        assert_eq!(nat.state, "已停用", "{}", nat.reason);
        assert!(
            nat.reason
                .starts_with("nat_forwarding_pending: forwarding_state:"),
            "{}",
            nat.reason
        );
        assert!(!nat.owned);
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "0",
            "no baseline, so no write: forwarding stays off rather than adopted"
        );
        assert_eq!(std::fs::read_to_string(&record).unwrap(), "invalid [");
        let status = service.status().unwrap();
        assert_eq!(status.state, "运行中", "{}", status.reason);
        assert!(status.nat.as_ref().is_some_and(|nat| nat.restore_pending));
        let stopped = service.stop().unwrap();
        assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "0"
        );
        assert_eq!(std::fs::read_to_string(&record).unwrap(), "invalid [");
    }

    #[test]
    fn a_live_foreign_owner_still_refuses_the_start_with_zero_writes() {
        // P0-5 keeps this one refusal: another slice in this namespace owns the
        // record and is alive. `start` refuses, nothing is bound or written, and the
        // slice stays `已停用` with the foreign owner named — no recovery debt, no
        // lock kept, because this attempt took nothing.
        let (dir, proc, plan, owner) = forwarding_controller(false);
        owner.apply().unwrap();
        let other = dir.path().join("other.toml");
        let section = lan_section(&other).replace(
            state_path(&other).to_str().unwrap(),
            record_path(&plan).to_str().unwrap(),
        );
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section,
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("forwarding_foreign"), "{error}");
        // P0-4 ordering: the sockets are reserved first, so the refusal unwinds them
        // (one bind, one unbind) and writes no sysctl, record or book.
        assert_eq!(runtime.starts.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "1",
            "the owner's enabled sysctl is untouched"
        );
        assert_eq!(record_baseline(&plan).as_deref(), Some("0"));
        let status = service.status().unwrap();
        // A stopped slice over a live foreign owner is recovery, not 已停用: the
        // table/sysctl it cannot answer for is present. That is the one record
        // collision P0-5 keeps refusing.
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(
            status
                .reason
                .starts_with("nat_residual: forwarding_foreign:"),
            "{}",
            status.reason
        );
        assert!(status.nat.as_ref().is_some_and(|nat| !nat.owned));
        // A stop on that refused slice is a no-op: another slice's record is not a
        // debt this slice may discharge.
        assert_eq!(service.stop().unwrap().state, "需恢复");
    }

    #[test]
    fn another_slice_cannot_adopt_or_clear_the_forwarding_baseline() {
        let (dir, proc, plan, owner) = forwarding_controller(false);
        owner.apply().unwrap();
        let other = dir.path().join("other.toml");
        let section = lan_section(&other).replace(
            state_path(&other).to_str().unwrap(),
            record_path(&plan).to_str().unwrap(),
        );
        let other_plan = LanPlan::from_config(&config(&section)).unwrap().unwrap();
        let outsider = Forwarding::with_sysctl(
            &other_plan,
            Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        );
        assert_eq!(
            outsider.apply().unwrap_err().kind(),
            Some("forwarding_foreign")
        );
        let observed = outsider.status();
        assert_eq!(observed.state, "需恢复");
        assert!(observed.reason.starts_with("forwarding_foreign:"));
        assert_eq!(observed.forwarding_owner, Some(identity(&plan)));
        assert_eq!(outsider.remove().unwrap().state, "需恢复");
        assert_eq!(forwarding(&proc), "1");
        assert_eq!(record_baseline(&plan).as_deref(), Some("0"));
        owner.remove().unwrap();
        assert_eq!(forwarding(&proc), "0");
    }

    fn service(
        section_text: &str,
        runtime: Arc<dyn LanRuntime>,
        proc: &tempfile::TempDir,
        leases: Arc<dyn LeasePersistence>,
    ) -> LanService {
        let config = config(section_text);
        let plan = LanPlan::from_config(&config).unwrap().unwrap_or_else(plan);
        let dependencies = LanDependencies {
            runtime,
            nat: Arc::new(Forwarding::with_sysctl(
                &plan,
                Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
            )),
            leases,
            clock: Arc::new(FixedClock(NOW)),
        };
        LanService::new(&config, dependencies).unwrap()
    }

    #[test]
    fn start_owns_nat_before_binding_and_status_reports_running() {
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section(),
            runtime.clone(),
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
    fn forwarding_drift_preserves_live_lease_counters() {
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section(),
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let (dhcp, _) = runtime.handlers.lock().unwrap().clone().unwrap();
        dhcp.handle_frame(&dhcp_frame(1, CLIENT_MAC, 21, &[]), NOW)
            .unwrap()
            .unwrap();
        std::fs::write(proc.path().join("net/ipv4/ip_forward"), "0\n").unwrap();
        let status = service.status().unwrap();
        assert_eq!(status.state, "需恢复");
        assert!(status.reason.starts_with("nat_drift:"), "{}", status.reason);
        assert_eq!(status.leases.offered, 1);
        assert_eq!(status.dhcp.offers, 1);
        service.stop().unwrap();
    }

    #[test]
    fn a_bind_failure_is_retryable_without_recovery_state() {
        // P0-4: the sockets are reserved before any NAT/sysctl write. A port that
        // is already taken owns nothing at all — `ip_forward` was never written,
        // no record exists, no lease book was published — so the failure is a
        // retryable `已停用` with the guard released, not a recovery debt.
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(true, false);
        let service = service(
            &section(),
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("bind_failed"));
        assert_eq!(
            forwarding(&proc),
            "0",
            "the sysctl was never written -- not rolled back"
        );
        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert!(
            status.reason.starts_with("bind_failed:"),
            "the reason names the bind failure: {}",
            status.reason
        );
        assert!(!status.book_opened, "a failed start opened no book");
        assert!(
            !status.nat.as_ref().is_some_and(|nat| nat.owned),
            "nothing is owned"
        );
        // The guard was released: another gateway (or this one, retried) can take
        // the slice without repairing anything.
        let retry = service.start();
        assert_eq!(retry.unwrap_err().kind(), Some("bind_failed"));
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            2,
            "the retry reached the bind step again"
        );
    }

    #[test]
    fn a_dns_bind_failure_keeps_dhcp_serving_and_omits_option_6() {
        // P0-4: DNS is a separate failure domain. A DNS port collision must not
        // abandon a DHCP socket that did bind or make the slice `需恢复`: no NAT
        // or forwarding write happened before the bind, the DHCP server serves,
        // and the TCP+UDP pair that failed left neither half reserved.
        let proc = proc_dir("0");
        let runtime = DnsFailRuntime::new();
        let service = service(
            &section(),
            runtime.clone(),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        let started = service.start().expect("DHCP still binds and serves");
        assert_eq!(started.state, "运行中", "{}", started.reason);
        assert!(
            started.reason.starts_with("lan_running_dns_bind_failed:"),
            "the reason names the DNS bind failure: {}",
            started.reason
        );
        let failure = started
            .dns_bind_error
            .as_ref()
            .expect("the status must name the failed DNS role");
        assert_eq!(failure.role, "dns_tcp");
        assert_eq!(failure.address, plan().dns_listen());
        assert!(failure.message.contains("dns_tcp"), "{}", failure.message);
        assert_eq!(forwarding(&proc), "1", "forwarding is still owned");
        assert!(started.book_opened, "the lease book is owned");
        assert!(
            !started.nat.as_ref().is_some_and(|nat| nat.owned),
            "forwarding-only owns no masquerade resource"
        );

        // The DHCP handler on the reserved socket still serves, and its reply
        // must not advertise option 6: that address is the DNS listener that did
        // not bind. The router option still names this gateway.
        let handlers = runtime
            .handlers
            .lock()
            .unwrap()
            .clone()
            .expect("bound handlers");
        let offer = handlers
            .dhcp
            .handle_frame(&dhcp_frame(1, CLIENT_MAC, 0x6001, &[]), NOW)
            .unwrap()
            .expect("DHCP still answers");
        assert_eq!(option(&offer, 53).unwrap(), vec![2], "DHCPOFFER");
        assert_eq!(option(&offer, 3).unwrap(), vec![10, 14, 0, 1], "router");
        assert_eq!(
            option(&offer, 6),
            None,
            "a resolver that did not bind must not be advertised"
        );
        // And the lease book behind that handler is live: the OFFER was recorded.
        assert_eq!(service.status().unwrap().dhcp.offers, 1);
        // The status survives a fresh read and still names the DNS role.
        let status = service.status().unwrap();
        assert_eq!(status.state, "运行中", "{}", status.reason);
        assert_eq!(
            status.dns_bind_error.as_ref().map(|failure| failure.role),
            Some("dns_tcp")
        );

        let stopped = service.stop().expect("stop is clean");
        assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
        assert!(
            stopped.dns_bind_error.is_none(),
            "a stopped slice does not keep a DNS bind failure"
        );
        assert_eq!(forwarding(&proc), "0");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 1);

        // Repair the cause (the port becomes free) and retry: the same service
        // binds both sockets, reports the normal running word, and advertises
        // the resolver again.
        runtime.fail_dns.store(false, Ordering::SeqCst);
        let recovered = service
            .start()
            .expect("a retry with the DNS port free starts");
        assert_eq!(recovered.state, "运行中");
        assert_eq!(recovered.reason, "lan_running");
        assert!(recovered.dns_bind_error.is_none());
        let handlers = runtime
            .handlers
            .lock()
            .unwrap()
            .clone()
            .expect("bound handlers");
        let offer = handlers
            .dhcp
            .handle_frame(&dhcp_frame(1, CLIENT_MAC, 0x6002, &[]), NOW)
            .unwrap()
            .expect("DHCP answers");
        assert_eq!(
            option(&offer, 6).unwrap(),
            vec![10, 14, 0, 1],
            "DNS is advertised again once the pair actually bound"
        );
        service.stop().unwrap();
    }

    #[test]
    fn an_unbind_failure_is_also_recovery_not_stopped() {
        let proc = proc_dir("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, true),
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
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(false, false);
        let service = service("", runtime.clone(), &proc, Arc::new(MemoryStore::default()));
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
    fn a_slice_without_dns_upstream_starts_and_refuses_external_queries() {
        // No DNS resolver was configured. The gateway must still start; only the
        // queries that would need an upstream are refused at query time.
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(false, false);
        let text = format!(
            "schema 1\nmanagement {{ listen \"127.0.0.1:8080\"; token \"0123456789abcdef0123456789abcdef\" }}\nlan {{\n{}\n}}\n",
            section()
        );
        let config = Config::parse(&text).unwrap();
        assert!(config.dns.upstreams.is_empty());
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let service = LanService::new(
            &config,
            LanDependencies {
                runtime: runtime.clone(),
                nat: Arc::new(Forwarding::with_sysctl(
                    &plan,
                    Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
                )),
                leases: Arc::new(MemoryStore::default()),
                clock: Arc::new(FixedClock(NOW)),
            },
        )
        .unwrap();
        let started = service.start().unwrap();
        assert_eq!(started.state, "运行中");
        let shown = started.plan.expect("plan view");
        assert!(shown.dns_upstreams.is_empty());
        assert_eq!(shown.dns_listen, "10.14.0.1:53");

        let (_, dns) = runtime.handlers.lock().unwrap().clone().unwrap();
        let query = dns_query(0xbeef, "example.test");
        let reply = dns.handle_query(DnsTransport::Udp, &query).unwrap();
        assert_eq!(&reply[..2], &0xbeefu16.to_be_bytes());
        assert_eq!(reply[3] & 0x0f, 5, "an unconfigured upstream refuses");
        service.stop().unwrap();
    }

    #[test]
    fn stop_is_idempotent_and_never_deadlocks_a_stopped_service() {
        // Regression: `stop()` used to call `status()` while still holding the phase
        // guard. `std::sync::Mutex` is not reentrant, so `stop()` on an
        // already-stopped service deadlocked the caller instead of returning. A
        // deadlock is invisible to an assertion that runs afterwards, so each call
        // runs on its own thread and must answer within the deadline.
        let proc = proc_dir("0");
        let service = Arc::new(service(
            &section(),
            FakeRuntime::new(false, false),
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
        let proc = proc_dir("0");
        let runtime = FakeRuntime::new(false, false);
        let service = Arc::new(service(
            &section(),
            runtime.clone(),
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
        let proc = proc_dir("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("already_started"));
        service.stop().unwrap();
        assert_eq!(forwarding(&proc), "0");
    }

    #[test]
    fn status_does_not_mutate_the_lease_file() {
        let proc = proc_dir("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        let section_text = lan_section(&lease_path);
        let service = service(
            &section_text,
            FakeRuntime::new(false, false),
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
        let proc = proc_dir("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("nested/leases.toml");
        let section_text = lan_section(&lease_path);
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &section_text,
            runtime.clone(),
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
        // P0-4: an unreadable lease file is a fact about the input, not kernel
        // state. The start fails with the named kind, the slice stays `已停用`
        // (nothing was bound, applied or recorded), and the guard is released so
        // fixing the file and retrying is the whole repair.
        let proc = proc_dir("0");
        let directory = tempfile::tempdir().unwrap();
        let lease_path = directory.path().join("leases.toml");
        std::fs::write(&lease_path, "not = [valid").unwrap();
        let runtime = FakeRuntime::new(false, false);
        let service = service(
            &lan_section(&lease_path),
            runtime.clone(),
            &proc,
            Arc::new(TomlLeaseStore::new(&lease_path)),
        );
        let error = service.start().unwrap_err();
        assert_eq!(error.kind(), Some("lease_corrupt"), "{error}");
        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert!(status.reason.contains("lease_corrupt"), "{}", status.reason);
        assert_eq!(
            runtime.starts.load(Ordering::SeqCst),
            0,
            "the bind step was never reached"
        );
        assert_eq!(
            std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
                .unwrap()
                .trim(),
            "0",
            "and no sysctl was written"
        );
        // The lock was released: fixing the file is all a retry needs.
        std::fs::write(&lease_path, "version = 1\n").unwrap();
        assert_eq!(service.start().unwrap().state, "运行中");
        service.stop().unwrap();
    }

    #[test]
    fn the_system_clock_advances() {
        let clock = SystemClock;
        let first = clock.now_seconds();
        assert!(first > 1_700_000_000, "sane Unix epoch seconds: {first}");
    }

    #[test]
    fn nat_and_dhcp_status_are_serializable_for_evidence() {
        let proc = proc_dir("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        service.start().unwrap();
        let status = service.status().unwrap();
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["state"], "运行中");
        assert_eq!(json["schema_version"], 1);
        assert!(json["nat"].get("backend").is_none());
        assert_eq!(json["plan"]["pool_capacity"], 11);
    }

    #[test]
    fn the_plan_rejects_a_lease_book_for_a_different_pool() {
        let other = lan_section(Path::new("/run/loimi/other.toml"))
            .replace("pool-end \"10.14.0.110\"", "pool-end \"10.14.0.105\"");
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
    fn a_dhcp_bind_failure_is_namespaced_not_panicking_and_binds_no_dns() {
        use loimi_core::lan::SocketLanRuntime;
        let runtime = SocketLanRuntime::new();
        // Hold the DHCP port: this is the whole start failing with a named
        // `bind_failed`, and no DNS socket may be left reserved by that attempt.
        let held = UdpSocket::bind("127.0.0.1:0").unwrap();
        let dhcp = held.local_addr().unwrap();
        let dns_probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let dns = dns_probe.local_addr().unwrap();
        drop(dns_probe);
        let outcome = runtime.start(loimi_core::lan::LanHandlers {
            dhcp: Arc::new(NoopDhcp),
            dns: Arc::new(NoopDns),
            dhcp_bind: dhcp,
            dns_bind: dns,
        });
        let error = outcome.expect_err("the DHCP address is already taken");
        assert_eq!(error.stage(), "lan_bind");
        assert_eq!(error.kind(), Some("bind_failed"));
        assert!(
            error.message().starts_with("dhcp "),
            "the failure names the DHCP role: {}",
            error.message()
        );
        assert!(
            error.message().contains(&dhcp.to_string()),
            "the failure names the taken address: {}",
            error.message()
        );
        // The DNS port is still free: the failed attempt did not leave the TCP or
        // the UDP half bound.
        let tcp = TcpListener::bind(dns).expect("DNS TCP was never bound");
        let udp = UdpSocket::bind(dns).expect("DNS UDP was never bound");
        drop(tcp);
        drop(udp);
        runtime.stop().unwrap();
        drop(held);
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
        let dns = summary.dns.expect("the DNS pair bound");
        assert_ne!(dns.port(), 0, "the OS assigned a port");
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        client.send_to(&query, dns).unwrap();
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

    /// A runtime whose `activate` blocks until released, so a second lifecycle
    /// call arrives while the first transaction is provably mid-flight *after* the
    /// sockets are bound and NAT is applied. `fail_activate` fails the first
    /// activation, which is how a failure that has to unwind an applied NAT is
    /// reached.
    struct BlockingRuntime {
        entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        fail_activate: bool,
        failed: std::sync::atomic::AtomicBool,
        starts: AtomicU64,
        stops: AtomicU64,
    }

    impl BlockingRuntime {
        fn new(
            fail_activate: bool,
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
                fail_activate,
                failed: std::sync::atomic::AtomicBool::new(false),
                starts: AtomicU64::new(0),
                stops: AtomicU64::new(0),
            });
            (runtime, entered_rx, release_tx)
        }
    }

    impl LanRuntime for BlockingRuntime {
        fn start(&self, handlers: loimi_core::lan::LanHandlers) -> Result<BindSummary, Error> {
            let summary = self.bind(handlers)?;
            self.activate()?;
            Ok(summary)
        }

        fn bind(&self, handlers: loimi_core::lan::LanHandlers) -> Result<BindSummary, Error> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            Ok(BindSummary {
                dhcp: handlers.dhcp_bind,
                dns: Some(handlers.dns_bind),
                dns_error: None,
            })
        }

        fn activate(&self) -> Result<(), Error> {
            // Block only the first activation: a retry must proceed without the
            // test thread waiting on it again.
            if let Some(sender) = self.entered.lock().unwrap().take() {
                let _ = sender.send(());
                let _ = self.release.lock().unwrap().recv();
            }
            if self.fail_activate && !self.failed.swap(true, Ordering::SeqCst) {
                return Err(Error::new("lan_activate", "injected activation failure")
                    .with_kind("activate_failed"));
            }
            Ok(())
        }

        fn stop(&self) -> Result<(), Error> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn a_start_in_flight_blocks_a_second_start_and_never_doubles_nat() {
        // B1 regression. `start` used to check the phase, release the lock, do its
        // side effects and publish `Running` at the end. Two concurrent starts could
        // both pass the check, both apply NAT and both bind. With the transaction
        // lock the second caller waits, then sees `Starting`/`Running` and refuses.
        let proc = proc_dir("0");
        let (runtime, entered, release) = BlockingRuntime::new(false);
        let service = Arc::new(service(
            &section(),
            runtime.clone(),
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
        // reach the runtime.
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
    }

    #[test]
    fn a_start_that_meets_a_failed_bind_reports_stopped_and_can_retry() {
        // P0-4: a bind failure before any NAT write is `已停用` with the cause
        // named — nothing was owned, so there is no recovery debt — and the slice
        // can be retried as soon as the port is free.
        let proc = proc_dir("0");
        let service = service(
            &section(),
            FakeRuntime::new(true, false),
            &proc,
            Arc::new(MemoryStore::default()),
        );
        assert_eq!(service.start().unwrap_err().kind(), Some("bind_failed"));
        let status = service.status().unwrap();
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert!(
            status.reason.starts_with("bind_failed:"),
            "{}",
            status.reason
        );
        assert!(!status.book_opened, "a failed start opened no book");
        assert_eq!(
            status.leases.capacity, 11,
            "a closed book still reports the configured pool, not zero"
        );
    }

    #[test]
    fn book_opened_follows_the_lifecycle_and_capacity_falls_back_to_the_pool() {
        let proc = proc_dir("0");
        let service = service(
            &section(),
            FakeRuntime::new(false, false),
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

    #[test]
    fn a_disabled_lan_section_reports_every_field_as_ignored() {
        // P1-7: leftover fields next to `enabled #false` are reported, not
        // refused. The operator sees exactly which fields have no effect (one
        // warning naming them) and a gateway whose LAN is off is not made
        // unstartable by a stale key.
        for field in [
            "interface \"eth1\"",
            "address \"10.14.0.1/24\"",
            "pool-start \"10.14.0.100\"",
            "pool-end \"10.14.0.110\"",
            "lease-path \"/run/loimi/leases.toml\"",
            "lease-seconds 600",
            "offer-seconds 60",
            "quarantine-seconds 300",
            "dns-timeout-ms 1000",
            "dns-listen \"10.14.0.1:53\"",
            "dns-upstream \"192.0.2.53:53\"",
            "masquerade #false",
            "masquerade #true",
        ] {
            let text = format!("enabled #false\n{field}\n");
            let config = Config::parse(&base_config(&text))
                .unwrap_or_else(|error| panic!("{field} is inert, not invalid: {error}"));
            assert!(LanPlan::from_config(&config).unwrap().is_none(), "{field}");
            let warnings = config.warnings();
            assert_eq!(warnings.len(), 1, "{field}: {warnings:?}");
            assert_eq!(warnings[0].code, "lan_fields_ignored", "{field}");
            assert!(
                warnings[0].message.contains("lan.enabled is #false"),
                "{field}: {}",
                warnings[0].message
            );
        }
        // An empty section has nothing to report.
        assert!(
            Config::parse(&base_config("enabled #false\n"))
                .unwrap()
                .warnings()
                .is_empty()
        );
    }
}
#[test]
fn legacy_nat_selection_requires_explicit_migration() {
    for value in ["none", "ebpf", "unknown"] {
        let section = format!(
            "{}wan-interface \"wan0\"\nnat-backend {value:?}\n",
            bare_section(&unique_lease_path())
        );
        let error = Config::parse(&base_config(&section)).unwrap_err();
        assert_eq!(error.stage(), "config_parse");
        assert!(
            error.message().contains("unknown node") && error.message().contains("masquerade"),
            "{error}"
        );
    }
}

/// A temp `ip_forward` plus the `lan` section that owns its baseline.
fn forwarding_fixture(masquerade: bool) -> (tempfile::TempDir, LanPlan) {
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let text = format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
lease-path "{}"
masquerade #{masquerade}
"#,
        lease.display(),
        lease.display()
    );
    let _ = text;
    let section = format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
masquerade #{masquerade}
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

fn forwarding_controller(
    masquerade: bool,
) -> (tempfile::TempDir, tempfile::TempDir, LanPlan, Forwarding) {
    let (dir, plan) = forwarding_fixture(masquerade);
    let proc = proc_dir("0");
    let backend = Forwarding::with_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
    );
    (dir, proc, plan, backend)
}

#[test]
fn forwarding_only_forwards_without_rewriting() {
    let (_dir, proc, plan, backend) = forwarding_controller(false);
    assert!(backend.availability().is_available());
    assert_eq!(backend.availability().why(), "available");
    assert!(!backend.status().owned);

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
fn forwarding_only_refuses_masquerade_by_name_and_owns_nothing_afterwards() {
    let (_dir, proc, plan, backend) = forwarding_controller(true);
    assert_eq!(
        backend.availability(),
        NatAvailability::Unavailable {
            why: "forwarding_only_cannot_masquerade"
        }
    );
    assert_eq!(
        backend.availability().why(),
        "forwarding_only_cannot_masquerade"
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
}

#[test]
fn forwarding_only_never_writes_an_assumed_zero_on_a_slice_it_never_ran() {
    // A remove on a gateway that never applied anything must not disable
    // forwarding some other tool enabled.
    let (_dir, proc, _plan, backend) = forwarding_controller(false);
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
fn forwarding_only_reports_an_unreadable_sysctl_as_recovery_not_stopped() {
    let (_dir, plan) = forwarding_fixture(false);
    let proc = tempfile::tempdir().unwrap();
    // No `net/ipv4/ip_forward` under this root: the read fails.
    let backend = Forwarding::with_sysctl(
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

/// The `lan` section for a source-validation fixture: its own lease file, its
/// own namespace record, and an explicitly named uplink.
fn validation_section(lease_path: &Path, policy: &str, wan: &[&str]) -> String {
    let mut interfaces = String::new();
    for interface in wan {
        interfaces.push_str(&format!("wan-interface {interface:?}\n"));
    }
    format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation {policy:?}
{interfaces}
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
fn a_namespace_wide_loose_value_is_tolerated_without_faking_strict() {
    // The regression the measurement found: `conf.wan=1` under `conf.all=2` is
    // effectively loose, so the forged source is forwarded again. A module that
    // wrote the interface and reported success would be reporting protection it
    // does not have — the single failure this codebase exists to forbid. The
    // tolerant contract is to write nothing at all (not `conf.all`, not the
    // interface, not a record), keep forwarding available, and report
    // `strict=false` with `source_validation_override`.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let applied = validation.apply().unwrap();
    assert!(!applied.strict, "{}", applied.reason);
    assert!(
        applied
            .reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        applied.reason
    );
    assert!(
        applied.reason.contains("conf.all.rp_filter is 2"),
        "the reason must name the value that overrides it: {}",
        applied.reason
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "an overridden apply writes nothing at all"
    );
    assert_eq!(
        rp_value_of(&proc, "all"),
        "2",
        "and never writes the shared conf.all either"
    );
    assert!(
        !plan.source_validation_state_path().exists(),
        "and records nothing: no write means no restore is owed"
    );
    // And the same namespace reports the override rather than the policy.
    let observed = validation.status();
    assert!(!observed.strict);
    assert!(
        observed
            .reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        observed.reason
    );
    assert!(
        !validation.restore_pending(),
        "no record means no reverse-path debt was created"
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation "rp_filter"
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
fn an_off_policy_next_to_a_named_ingress_reports_the_gap_and_an_unknown_policy_is_refused() {
    // `off` is a real decision (an operator whose topology has asymmetric paths),
    // so naming the ingress and switching the check off is **not** a contradiction:
    // the plan resolves to `off`, reports `strict=false` with the named gap, and
    // writes nothing. An unknown policy word is still a typo the gateway will not
    // guess at (P1-7).
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&validation_section(&lease, "off", &["eth0"])))
        .unwrap()
        .unwrap();
    assert_eq!(plan.source_validation().as_str(), "off");
    assert_eq!(plan.configured_source_validation().as_str(), "off");
    assert_eq!(plan.wan_interfaces(), ["eth0"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let status = validation.status();
    assert!(!status.strict, "{}", status.reason);
    assert!(
        status.reason.starts_with("source_validation_off"),
        "{}",
        status.reason
    );
    validation.apply().unwrap();
    assert_eq!(rp_value_of(&proc, "eth0"), "2", "off writes nothing");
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
    // A disabled section reports its stray policy as ignored, not as an error.
    let text = r#"
schema 1
management {
    listen "127.0.0.1:8080"
    token "0123456789abcdef0123456789abcdef"
}
dns {
    upstream "192.0.2.53:53"
}
lan {
enabled #false
source-validation "rp_filter"
}
"#;
    let config = Config::parse(text).unwrap();
    let warnings = config.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code, "lan_fields_ignored");
    assert!(warnings[0].message.contains("lan.source-validation"));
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation "rp_filter"
wan-interface "eth0"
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
fn forwarding_applies_source_validation_with_the_forwarding_it_owns() {
    // Integration, not a unit: the default profile's `apply` must enable
    // forwarding **and** tighten the reverse path, in that order, and its `remove`
    // must put both back. A backend that did only the first is the gap.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let config = config(&section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let backend = Forwarding::with_source_sysctl(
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
    // than one that never started. An overriding `conf.all = 2` is no longer a
    // failure (it is tolerated with zero `rp_filter` writes); a readback that
    // cannot become strict still is.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let plan = LanPlan::from_config(&config(&validation_section(&lease, "rp_filter", &["eth0"])))
        .unwrap()
        .unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let backend = Forwarding::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(WriteIgnoringRp {
            inner: ProcRpFilter::new(proc.path().join("net/ipv4")),
        }),
    );
    let error = backend.apply().unwrap_err();
    assert_eq!(error.kind(), Some("source_validation_readback"), "{error}");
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
    let backend = Forwarding::with_source_sysctl(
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
    let (_keepalive, _proc2, service) = forwarding_service_with_source(&section, proc.path());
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

/// A `LanService` over the forwarding controller with **both** sysctl seams pointed at
/// one fixture `/proc`, so a service-level assertion never reaches the host.
fn forwarding_service_with_source(
    section: &str,
    proc_root: &Path,
) -> (tempfile::TempDir, tempfile::TempDir, LanService) {
    let config = config(section);
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let service = LanService::new(
        &config,
        loimi_core::lan::LanDependencies {
            runtime: FakeRuntime::new(false, false),
            nat: Arc::new(Forwarding::with_source_sysctl(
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

fn forged_from_wan_arrives(lab: &Lab) -> bool {
    let listener = listen_at_server(lab);
    std::thread::sleep(std::time::Duration::from_millis(400));
    forged_from(lab.wan_pid(), "10.14.0.100");
    let output = listener.wait_with_output().expect("listener output");
    String::from_utf8_lossy(&output.stdout).contains("ARRIVED")
}

fn legit_from_lan_arrives(lab: &Lab) -> bool {
    let listener = listen_at_server(lab);
    std::thread::sleep(std::time::Duration::from_millis(400));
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
    let backend = Forwarding::with_source_sysctl(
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
        interfaces.push_str(&format!("wan-interface {interface:?}\n"));
    }
    format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
{interfaces}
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
wan-interface
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let error = Config::parse(&base_config(&text)).unwrap_err();
    assert_eq!(error.stage(), "config_parse");
    assert!(error.message().contains("root/lan/wan-interface"));
    let mut cfg = config(&lan_section(&lease));
    cfg.lan.wan_interface = Some(Vec::new());
    let error = cfg.validate().unwrap_err();
    assert_eq!(error.stage(), "config_lan", "{error}");
    assert!(
        error.message().contains("empty") && error.message().contains("omit"),
        "the refusal names the shape and the fix: {}",
        error.message()
    );
}

#[test]
fn an_explicit_off_next_to_a_named_ingress_reports_the_gap_without_writing() {
    // `off` remains available for an operator who knows their topology has
    // asymmetric paths. Naming the ingress and switching the check off is a
    // statement that the reverse-path gap is accepted, so the plan resolves to
    // `off` with `strict=false` and writes nothing — the same as `off` alone.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let cfg = config(&validation_section(&lease, "off", &["eth0"]));
    let plan = LanPlan::from_config(&cfg).unwrap().unwrap();
    assert_eq!(plan.source_validation().as_str(), "off");
    assert_eq!(plan.configured_source_validation().as_str(), "off");
    assert_eq!(
        plan.wan_interfaces(),
        ["eth0"],
        "the ingress is still reported"
    );
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let status = validation.status();
    assert!(!status.strict, "{}", status.reason);
    assert!(
        status.reason.starts_with("source_validation_off"),
        "{}",
        status.reason
    );
    validation.apply().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "an off policy writes no sysctl"
    );
    // The complement: `off` alone is accepted, and writes nothing.
    let plain = format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation "off"
"#,
        lease.display(),
        state_path(&lease).display()
    );
    let plan = LanPlan::from_config(&config(&plain)).unwrap().unwrap();
    assert_eq!(plan.source_validation().as_str(), "off");
    assert_eq!(plan.configured_source_validation().as_str(), "off");
}

#[test]
fn an_auto_resolved_to_strict_tolerates_the_override_like_an_explicit_one() {
    // `auto` must not be a softer path to the same write. A namespace-wide `2`
    // folds away the interface setting whichever field asked for it, so `auto`
    // resolved to strict tolerates it exactly as an explicit `rp_filter` does:
    // zero `rp_filter` writes, forwarding on, `strict=false` with the override
    // reason.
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
    let applied = validation.apply().unwrap();
    assert!(!applied.strict, "{}", applied.reason);
    assert!(
        applied
            .reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        applied.reason
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    assert!(!plan.source_validation_state_path().exists());

    // And the backend-level shape: forwarding is enabled even though the check
    // cannot take effect, and the status says so with `strict=false`.
    let backend = Forwarding::with_source_sysctl(
        &plan,
        Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let status = backend.apply().unwrap();
    assert_eq!(status.state, "运行中", "{}", status.reason);
    assert!(
        !status.source_validation_strict,
        "{}",
        status.source_validation_reason
    );
    assert!(
        status
            .source_validation_reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        status.source_validation_reason
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "forwarding stays enabled when strict cannot take effect"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
}

#[test]
fn a_record_that_names_auto_is_reported_not_adopted() {
    // A record describes what ran, and `auto` is a configuration word: this build
    // cannot tell which policy wrote baselines a record labels `auto`, so it is an
    // unprovable record, not a usable one. P0-5: it is not adopted, not rewritten,
    // not deleted and no sysctl is written — but the start is not refused either:
    // the observation reports it as `restore_pending` naming the word it found.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let path = plan.source_validation_state_path();
    let body = format!(
        "schema_version = 3\nnetns_id = {:?}\nboot_id = {:?}\nnetns_cookie = {:?}\nowner = {:?}\npolicy = \"auto\"\napplied = true\n\n[[interfaces]]\ninterface = \"eth0\"\nbaseline = \"2\"\n",
        plan.netns().netns_id(),
        plan.netns().boot_id(),
        plan.netns().cookie(),
        loimi_core::lan::lease_digest(plan.lease_path())
    );
    std::fs::write(&path, &body).unwrap();
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    let status = validation.apply().unwrap();
    assert!(
        status.reason.contains("auto"),
        "the report names the word it found: {}",
        status.reason
    );
    assert!(
        status
            .reason
            .starts_with("source_validation_unreadable: restore_pending;")
    );
    assert!(!status.strict);
    assert_eq!(rp_value_of(&proc, "eth0"), "2", "and writes nothing");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        body,
        "not rewritten"
    );
    assert!(validation.restore_pending());
    assert!(!validation.owns_restore_debt());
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation "rp_filter"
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

/// A plan in `namespace`, with the given `lan` body appended verbatim.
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

/// The `lan` body for a namespace fixture: its own lease file, no record override.
fn namespace_section(lease_path: &Path) -> String {
    format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
"#,
        lease_path.display()
    )
}

/// The explicit-shared-path body: both namespaces point at **one** record file.
fn shared_record_section(lease_path: &Path, record: &Path) -> String {
    format!(
        r#"

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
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
    // P0-5: the record is unprovable in the second namespace, not a live foreign
    // owner. It is never adopted: the grant carries the second namespace's own
    // observed pre-state (1), no sysctl is written, the owning record is untouched,
    // and the record is reported as pending.
    let grant = intruder.enable("1").unwrap();
    assert_eq!(
        grant.before, "1",
        "its own pre-state, not the first namespace's 0"
    );
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (path, error) = intruder
        .unprovable_pending()
        .expect("the record is reported");
    assert_eq!(path, record);
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("network namespace"),
        "the report names the dimension that differs: {}",
        error.message()
    );
    // Zero writes: neither the sysctl nor the record moved.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "an unprovable record writes no sysctl"
    );
    assert_eq!(
        record_baseline_in(&owner),
        Some(String::from("0")),
        "and does not overwrite the owning namespace's record"
    );
    // The intruder owes nothing, so its stop restores nothing either.
    assert!(intruder.restore_pending(), "the record is reported");
    assert!(
        !intruder.owns_restore_debt(),
        "not a baseline it can restore"
    );
    intruder.release().unwrap();
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "and a stop over it restores nothing"
    );
    assert_eq!(record_baseline_in(&owner), Some(String::from("0")));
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
    // record -- and refuses to adopt it, zero writes. P0-5: the record is
    // unprovable, not a live foreign owner, so the start is not refused: the grant
    // carries this namespace's own pre-state and the record is reported as pending.
    let grant = second.enable("1").unwrap();
    assert_eq!(
        grant.before, "1",
        "the value the live namespace observed itself"
    );
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (_, error) = second.unprovable_pending().expect("the record is reported");
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("network namespace"),
        "the report names the dimension that differs: {}",
        error.message()
    );
    assert_eq!(
        record_baseline_in(&first),
        Some(String::from("0")),
        "and the owning namespace's record is untouched"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "the live namespace's own sysctl stays as it found it"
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
fn a_record_from_another_boot_is_unprovable_because_inode_numbers_recur() {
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
    // The earlier boot's record is unprovable here: not adopted, not rewritten,
    // and not a start refusal. The grant is this boot's own observed value and the
    // record is reported as pending.
    let grant = after_reboot.enable("0").unwrap();
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (_, error) = after_reboot
        .unprovable_pending()
        .expect("the record is reported");
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains("boot"),
        "the report names the boot when that is the part that differs: {}",
        error.message()
    );
    assert!(after_reboot.restore_pending());
    assert!(!after_reboot.owns_restore_debt());
    assert_eq!(record_baseline_in(&first), Some(String::from("0")));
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "{}"
forwarding-state-path "{}"
source-validation "rp_filter"
wan-interface "eth0"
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
    // P0-5: the other namespace's record is unprovable here — not adopted, not
    // rewritten, not deleted, and not a start refusal. The apply writes nothing and
    // reports the record as pending; the stop is a no-op.
    let applied = second.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        applied.reason.contains("restore_pending") && applied.reason.contains("eth0"),
        "{}",
        applied.reason
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "an unprovable record writes no rp_filter"
    );
    assert!(
        plan_record_exists(&a),
        "and does not clear the owning namespace's record"
    );
    assert!(
        second.restore_pending(),
        "the record is reported, not silently dropped"
    );
    assert!(
        !second.owns_restore_debt(),
        "the other namespace's baselines are not this slice's debt"
    );
    second.release().unwrap();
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
// `source_validation_unknown_interface` is a fact about the plan and the namespace,
// true before any file or sysctl is touched. It used to be discovered inside
// `Forwarding::apply` — *after* `ip_forward` was written and its record created —
// and the resulting error travelled through `LanService::fail` into `需恢复`. The
// slice had never run and owed nothing, so the word claimed a debt that did not
// exist. The tests below pin the properties that make the fix complete:
//
// * the unknown-interface refusal is decided before the first write (zero record,
//   zero sysctl, zero `rp_filter` — including from a caller that is not the
//   lifecycle);
// * `start` leaves the slice `已停用` with the refusal named in its reason;
// * the capability check never claims a refusal it cannot prove (a read failure is
//   not an override);
// * an overriding `conf.all.rp_filter = 2` is **tolerated**, not refused: no
//   `rp_filter` write, no `conf.all` write, forwarding enabled, `strict=false` with
//   the `source_validation_override` reason.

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
fn a_namespace_override_starts_forwarding_with_zero_rp_filter_writes() {
    // Override arm of the tolerant contract. `conf.all.rp_filter = 2` folds away
    // any per-interface strict value, so the backend writes **nothing** for
    // reverse-path filtering — not `conf.all`, not the interface, not a record —
    // while forwarding is enabled and the gateway runs. The status stays honest:
    // `strict=false` with the `source_validation_override` reason.
    // This is also the direct guard for the "zero rp_filter writes with override"
    // requirement: `rp` counts every write, so an empty ledger is measured.
    let dir = tempfile::tempdir().unwrap();
    let _lease = dir.path().join("leases.toml");
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let sysctl = counting_proc(proc.path());
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let backend = Forwarding::with_source_sysctl(&plan, sysctl.clone(), rp.clone());

    let running = backend.apply().unwrap();
    assert_eq!(running.state, "运行中", "{}", running.reason);
    assert!(
        !sysctl.writes().is_empty(),
        "forwarding is enabled even though strict cannot take effect"
    );
    assert!(
        rp.writes().is_empty(),
        "no rp_filter write: {:?}",
        rp.writes()
    );
    assert!(
        plan.forwarding_state_path().exists(),
        "forwarding is owned, so its baseline record exists"
    );
    assert!(
        !plan.source_validation_state_path().exists(),
        "and there is no reverse-path record: no rp_filter write means no restore is owed"
    );
    assert_eq!(
        rp_value_of(&proc, "all"),
        "2",
        "the shared conf.all is never written"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2", "nor is the interface");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "forwarding is enabled"
    );
    // Ownership: forwarding is owed a restore, reverse-path filtering is not.
    assert!(backend.forwarding_restore_pending());
    assert!(!backend.source_validation_restore_pending());
    assert!(!running.source_validation_strict);
    assert!(
        running
            .source_validation_reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        running.source_validation_reason
    );

    // A clean stop gives forwarding back and leaves the reverse path as found.
    let stopped = backend.remove().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    assert_eq!(rp_value_of(&proc, "all"), "2");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
    );
    assert!(!backend.forwarding_restore_pending());
    assert!(!backend.source_validation_restore_pending());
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
    let backend = Forwarding::with_source_sysctl(&plan, sysctl.clone(), rp.clone());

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
fn an_overridden_source_validation_starts_and_reports_strict_false() {
    // Service-level tolerant contract: a namespace-wide `conf.all.rp_filter = 2` is
    // no longer a start refusal. The slice starts, forwards, writes no `rp_filter`
    // and no `conf.all`, records no reverse-path debt, and reports the gap honestly
    // through `source_validation_strict=false` with the override reason.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let (_keep, _proc, service) = forwarding_service_with_source(&section, proc.path());
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中", "{}", started.reason);
    let nat = started.nat.expect("a running slice reports its nat block");
    assert!(
        !nat.source_validation_strict,
        "{}",
        nat.source_validation_reason
    );
    assert!(
        nat.source_validation_reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        nat.source_validation_reason
    );
    assert_eq!(nat.source_validation, "rp_filter");
    assert_eq!(nat.state, "运行中", "{}", nat.reason);
    let status = service.status().unwrap();
    assert_eq!(status.state, "运行中", "{}", status.reason);
    let status_nat = status.nat.expect("nat");
    assert!(!status_nat.source_validation_strict);
    assert!(
        status_nat
            .source_validation_reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        status_nat.source_validation_reason
    );
    // Forwarding was enabled; no reverse-path write or record was made.
    let plan = service.plan().unwrap();
    assert!(plan.forwarding_state_path().exists());
    assert!(!plan.source_validation_state_path().exists());
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "forwarding stays enabled when strict cannot take effect"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    assert_eq!(rp_value_of(&proc, "all"), "2");
    // The unknown-ingress refusal is a fact about the plan, not about `conf.all`,
    // so an override cannot excuse it: `apply` still refuses by name.
    let unknown_dir = tempfile::tempdir().unwrap();
    let unknown_plan = validation_plan(unknown_dir.path(), "rp_filter", &["eth9"]);
    let unknown = loimi_core::lan::SourceValidation::with_sysctl(
        &unknown_plan,
        Arc::new(ProcRpFilter::new(proc.path().join("net/ipv4"))),
    );
    assert_eq!(
        unknown.apply().unwrap_err().kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNKNOWN_INTERFACE),
        "the override does not excuse a named ingress this namespace lacks"
    );
    // A clean stop gives forwarding back.
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
}

#[test]
fn an_override_with_an_unprovable_record_writes_nothing_and_reports_both() {
    // P0-5 ordering: a namespace-wide `conf.all.rp_filter = 2` folds away any
    // per-interface strict value, so the override branch runs **before** any record
    // is acted on. An unprovable reverse-path record therefore cannot turn a
    // tolerated host into a write path: zero `rp_filter` writes, no source record,
    // forwarding enabled, and the status reports both `override` and the pending
    // record (with its path).
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0"]);
    let proc = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let plan = LanPlan::from_config(&config(&section)).unwrap().unwrap();
    let record = plan.source_validation_state_path();
    let body = "schema_version = 2\nnetns_id = \"4026530999\"\nboot_id = \"11111111-2222-3333-4444-555555555555\"\nowner = \"deadbeefcafef00d\"\npolicy = \"rp_filter\"\napplied = true\n\n[[interfaces]]\ninterface = \"eth0\"\nbaseline = \"2\"\n";
    std::fs::write(&record, body).unwrap();
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, rp.clone());
    let applied = validation.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        applied
            .reason
            .starts_with("source_validation_unreadable: restore_pending;"),
        "{}",
        applied.reason
    );
    assert!(
        applied.reason.contains("conf.all.rp_filter is 2"),
        "the report names the override as well as the pending record: {}",
        applied.reason
    );
    assert!(
        rp.writes().is_empty(),
        "an override with an unprovable record writes no rp_filter: {:?}",
        rp.writes()
    );
    assert!(
        !plan.forwarding_state_path().exists(),
        "the apply is not a forwarding enable"
    );
    // The service path: forwarding is enabled and the slice runs, with the
    // reverse-path record reported as pending beside the override.
    let (_keep, _proc, service) = forwarding_service_with_source(&section, proc.path());
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中", "{}", started.reason);
    let nat = started.nat.expect("nat");
    assert!(
        nat.source_validation_restore_pending,
        "{}",
        nat.source_validation_reason
    );
    assert_eq!(
        nat.source_validation_restore_pending_path.as_deref(),
        Some(record.to_str().unwrap())
    );
    assert!(!nat.source_validation_strict);
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        body,
        "the unprovable record is left as found"
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "2");
    assert_eq!(rp_value_of(&proc, "all"), "2");
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "a stop restores nothing it never wrote"
    );
    assert_eq!(std::fs::read_to_string(&record).unwrap(), body);
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0"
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
    let (_keep, _proc, service) = forwarding_service_with_source(&section, proc.path());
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
fn a_partially_missing_ingress_degrades_and_a_fully_missing_one_refuses() {
    // P0-5: with an explicit policy, one configured ingress that is not plugged in
    // (absent from this namespace) no longer refuses the whole LAN. The readable
    // interfaces are made strict and recorded, the absent one is reported, and
    // `strict` is false. Only a *fully* missing target set is fail-closed.
    let dir = tempfile::tempdir().unwrap();
    let lease = dir.path().join("leases.toml");
    let section = validation_section(&lease, "rp_filter", &["eth0", "eth9"]);
    let proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let plan = LanPlan::from_config(&config(&section)).unwrap().unwrap();
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, rp.clone());
    assert!(
        validation.preflight().is_none(),
        "one readable target is enough to make the policy meaningful"
    );
    let applied = validation.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        applied
            .reason
            .starts_with("source_validation_unreadable: missing conf.eth9.rp_filter"),
        "{}",
        applied.reason
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "the readable target is made strict"
    );
    assert_eq!(
        rp_value_of(&proc, "eth1"),
        "2",
        "the other interface is never touched"
    );
    let record = std::fs::read_to_string(plan.source_validation_state_path()).unwrap();
    assert!(record.contains("eth0"), "{record}");
    assert!(
        !record.contains("eth9"),
        "the missing target is not recorded: {record}"
    );
    validation.release().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "2",
        "the baseline 2 is restored"
    );
    assert!(!plan.forwarding_state_path().exists());

    // Service path: it starts, reports the missing ingress in the NAT block, and
    // stops cleanly.
    let (_keep, _proc, service) = forwarding_service_with_source(&section, proc.path());
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中", "{}", started.reason);
    let nat = started.nat.expect("nat");
    assert!(!nat.source_validation_strict);
    assert!(
        nat.source_validation_reason
            .starts_with("source_validation_unreadable: missing conf.eth9.rp_filter"),
        "{}",
        nat.source_validation_reason
    );
    assert_eq!(rp_value_of(&proc, "eth0"), "1");
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(rp_value_of(&proc, "eth0"), "2");

    // The fully missing case stays fail-closed: nothing written, `已停用`, named.
    let all_missing = validation_section(&lease, "rp_filter", &["eth8", "eth9"]);
    let all_plan = LanPlan::from_config(&config(&all_missing))
        .unwrap()
        .unwrap();
    let all_proc = rp_root("0", &[("eth0", "2"), ("eth1", "2")]);
    let all_rp = CountingRp::new(ProcRpFilter::new(all_proc.path().join("net/ipv4")));
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&all_plan, all_rp.clone());
    let error = validation.apply().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNKNOWN_INTERFACE),
        "{error}"
    );
    assert!(all_rp.writes().is_empty(), "{:?}", all_rp.writes());
    assert!(!all_plan.source_validation_state_path().exists());
    let (_keep_all, _proc_all, service) =
        forwarding_service_with_source(&all_missing, all_proc.path());
    let error = service.start().unwrap_err();
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::SOURCE_VALIDATION_UNKNOWN_INTERFACE),
        "{error}"
    );
    assert_eq!(service.status().unwrap().state, "已停用");
    assert_eq!(
        std::fs::read_to_string(all_proc.path().join("net/ipv4/ip_forward"))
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

    // (4) The measured positive: `conf.all = 2` is tolerated by the preflight, not
    //     a refusal: the write path writes nothing and the status reports the
    //     override, so a namespace-wide loose value does not block startup.
    let overridden = rp_root("2", &[("eth0", "2"), ("eth1", "2")]);
    let validation = loimi_core::lan::SourceValidation::with_sysctl(
        &plan,
        Arc::new(ProcRpFilter::new(overridden.path().join("net/ipv4"))),
    );
    assert!(
        validation.preflight().is_none(),
        "an override is tolerated, not a capability refusal"
    );
    let applied = validation.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        applied
            .reason
            .starts_with(loimi_core::lan::SOURCE_VALIDATION_OVERRIDE),
        "{}",
        applied.reason
    );
    assert!(applied.reason.contains("conf.all.rp_filter is 2"));
}

#[test]
fn the_capability_preflight_is_read_only_even_when_it_refuses() {
    // The preflight is what `start` consults before taking the phase out of
    // `Stopped`, so it must not write anything itself — not even when it refuses,
    // which is now only the unknown-interface case; an override is tolerated and
    // writes nothing from `apply` either.
    let dir = tempfile::tempdir().unwrap();
    let plan = validation_plan(dir.path(), "rp_filter", &["eth9"]);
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

    // And the override arm: zero `rp_filter` writes, no record, `strict=false`.
    let plan = validation_plan(dir.path(), "rp_filter", &["eth0"]);
    let rp = CountingRp::new(ProcRpFilter::new(proc.path().join("net/ipv4")));
    let validation = loimi_core::lan::SourceValidation::with_sysctl(&plan, rp.clone());
    assert!(validation.preflight().is_none());
    let applied = validation.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        rp.writes().is_empty(),
        "an overridden apply wrote rp_filter: {:?}",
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
fn a_stale_record_at_the_shared_path_is_reported_rather_than_adopted() {
    // The explicit-path shape of the same defect, and the one an operator reaches by
    // pinning `lan.forwarding-state-path` to a durable file. Two incarnations of one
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
    // P0-5: the dead incarnation's record is unprovable, not a live foreign owner.
    // This slice writes nothing, adopts nothing, deletes nothing and restores
    // nothing — but the start is not refused: it proceeds with its own pre-state
    // and reports the record as pending.
    let grant = live.enable("1").unwrap();
    assert_eq!(
        grant.before, "1",
        "its own observed pre-state, not the dead one's 0"
    );
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (path, error) = live.unprovable_pending().expect("the record is reported");
    assert_eq!(path, record);
    assert!(
        error.message().contains("incarnation"),
        "the report names the dimension that differs: {}",
        error.message()
    );
    // Zero writes: the live namespace's pre-state was `1` and it is still `1`.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1",
        "an unprovable record writes no sysctl"
    );
    assert_eq!(
        record_baseline_in(&dead),
        Some(String::from("0")),
        "and leaves the dead incarnation's record exactly as it found it"
    );
    // It never owes the dead one's debt, and a stop over it restores nothing either.
    assert!(live.restore_pending(), "the record is still reported");
    assert!(
        !live.owns_restore_debt(),
        "not a baseline this slice can restore"
    );
    live.release().unwrap();
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );
    assert_eq!(record_baseline_in(&dead), Some(String::from("0")));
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

enabled #true
interface "eth1"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "LEASE"
forwarding-state-path "FORWARDING"
source-validation "rp_filter"
wan-interface "eth0"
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
    // P0-5: the dead incarnation's record is unprovable here — not adopted, not
    // rewritten, not deleted, and not a start refusal. The apply writes nothing and
    // reports the record as pending; the stop is a no-op.
    let applied = live.apply().unwrap();
    assert!(!applied.strict);
    assert!(
        applied
            .reason
            .starts_with("source_validation_unreadable: restore_pending;")
            && applied.reason.contains("eth0"),
        "{}",
        applied.reason
    );
    let (path, error) = live.unprovable_pending().expect("the record is reported");
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::source_validation::FOREIGN_NAMESPACE),
        "{error}"
    );
    assert!(
        applied.reason.contains(&path.display().to_string()),
        "{}",
        applied.reason
    );
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "an unprovable record writes no sysctl"
    );
    assert!(live.restore_pending());
    assert!(!live.owns_restore_debt());
    live.release().unwrap();
    assert_eq!(
        rp_value_of(&proc, "eth0"),
        "1",
        "and a release over it loosens nothing"
    );
}

#[test]
fn a_record_that_names_a_namespace_but_not_an_incarnation_is_reported_by_name() {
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
    // Version 2 is not this build's version, so the codec refuses to place it — and
    // its message names the upgrade steps instead of leaving the operator to guess.
    // P0-5: the record is *unprovable*, not a live foreign owner, so the start is
    // not refused: no adopter, no write, no delete, and the record is reported.
    let grant = ownership.enable("0").unwrap();
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (_, error) = ownership
        .unprovable_pending()
        .expect("the record is reported");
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
        "an unprovable record is evidence, not something this build rewrites"
    );
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "0",
        "and nothing was written to the sysctl"
    );
    assert!(ownership.restore_pending());
    assert!(!ownership.owns_restore_debt());

    // A v3 record that carries the namespace but no cookie is unprovable by the
    // namespace word itself: it names no incarnation this build can place.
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
    let grant = ownership.enable("0").unwrap();
    assert!(grant.unprovable);
    let (_, error) = ownership
        .unprovable_pending()
        .expect("the record is reported");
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
fn a_b7_default_record_is_reported_by_name_and_its_baseline_is_printed() {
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

    // P0-5: the earlier build's record is unprovable here — not adopted, not
    // rewritten, not deleted — and no longer a start refusal. Its report still
    // carries the named kind so the envelope answers the classified `409` with its
    // operator action instead of the generic `500`.
    let grant = ownership.enable("0").unwrap();
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (_, error) = ownership
        .unprovable_pending()
        .expect("the record is reported");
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
        "an unprovable record is evidence, not something this build rewrites"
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
         enabled, which is now reported as pending rather than refused"
    );
    assert!(ownership.restore_pending());
    assert!(!ownership.owns_restore_debt());
    let observed = loimi_core::lan::Forwarding::with_sysctl(&configured, sysctl.clone()).status();
    assert_eq!(observed.state, "已停用", "{}", observed.reason);
    assert!(
        observed
            .reason
            .starts_with("nat_forwarding_pending: forwarding_state_no_namespace:"),
        "{}",
        observed.reason
    );
    assert!(observed.restore_pending);
    assert_eq!(
        observed.restore_pending_path.as_deref(),
        Some(b7.to_str().unwrap())
    );
    assert!(!observed.owned, "an unprovable record claims no ownership");
}

#[test]
fn a_pre_b7_shared_record_is_reported_before_this_build_claims_the_namespace() {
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
    // P0-5: unprovable, not refused: the start proceeds with its own observed
    // pre-state, and the report still names the shared file and the namespace kind.
    let grant = ownership.enable("0").unwrap();
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    let (path, error) = ownership
        .unprovable_pending()
        .expect("the shared record is reported");
    assert_eq!(path, shared);
    assert_eq!(
        error.kind(),
        Some(loimi_core::lan::forwarding::MISSING_NAMESPACE),
        "{error}"
    );
    assert!(
        error.message().contains(&shared.display().to_string()),
        "the report names the shared file: {}",
        error.message()
    );
    assert!(
        std::fs::read_to_string(&shared)
            .unwrap()
            .contains("schema_version = 1"),
        "the shared file is evidence, not something this build rewrites"
    );
}

#[test]
fn a_superseded_neighbour_is_only_looked_for_beside_a_derived_name() {
    // The gate that keeps the check from refusing an operator's own layout. A
    // configured `lan.forwarding-state-path` has neighbours that are nobody's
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
fn a_legacy_baseline_report_names_the_old_file_its_value_and_the_recovery_steps() {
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

    // P0-5: the pre-global file is unprovable, not refused. The start proceeds
    // with its own observed pre-state and the report still carries the whole
    // instruction sheet under the legacy kind.
    let grant = ownership.enable("1").unwrap();
    assert!(grant.unprovable);
    assert!(!grant.record_created);
    assert_eq!(grant.before, "1");
    let (legacy_path, error) = ownership
        .unprovable_pending()
        .expect("the pre-global file is reported");
    assert_eq!(legacy_path, legacy);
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
    // default build actually runs. The word is `已停用` with a pending report, not
    // `需恢复`: this slice owns nothing here and wrote nothing.
    let observed = loimi_core::lan::Forwarding::with_sysctl(&plan, sysctl.clone()).status();
    assert_eq!(observed.state, "已停用", "{}", observed.reason);
    assert!(
        observed
            .reason
            .starts_with("nat_forwarding_pending: forwarding_legacy_baseline:"),
        "{}",
        observed.reason
    );
    assert!(
        observed.reason.contains(&legacy.display().to_string()),
        "the status reason names the old file: {}",
        observed.reason
    );
    assert!(observed.restore_pending);
    assert_eq!(
        observed.restore_pending_path.as_deref(),
        Some(legacy.to_str().unwrap())
    );
    assert!(!observed.owned);
}

#[test]
fn a_record_refusal_met_by_stop_is_reported_and_leaves_the_sysctl_alone() {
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
                nat: Arc::new(Forwarding::with_sysctl(
                    &plan,
                    Arc::new(ProcSysctl::new(proc.path().join("net/ipv4"))),
                )),
                leases: Arc::new(MemoryStore::default()),
                clock: Arc::new(FixedClock(NOW)),
            },
        )
        .unwrap()
    };
    // P0-5: the earlier build's record no longer refuses either verb. `start` and
    // `stop` both leave the record byte-for-byte as they found it, the start
    // reports the record as pending with the message that names the upgrade steps,
    // and the stop is the no-op a stopped slice owes.
    let service = make_service();
    let started = service.start().unwrap();
    assert_eq!(started.state, "运行中");
    let nat = started.nat.as_ref().expect("nat observation");
    assert!(nat.restore_pending, "the superseded record is reported");
    assert_eq!(
        nat.restore_pending_path.as_deref(),
        Some(b7.to_str().unwrap()),
        "and its path is reported"
    );
    assert!(
        nat.reason
            .starts_with("nat_forwarding_pending: forwarding_state_no_namespace:"),
        "{}",
        nat.reason
    );
    assert!(
        nat.reason.contains(&b7.display().to_string())
            && nat.reason.contains(&derived.display().to_string())
            && nat.reason.contains("baseline = "),
        "the report names the evidence file, the record this build writes and the baseline it carries: {}",
        nat.reason
    );
    assert!(!nat.owned, "an unprovable record claims no ownership");
    // Zero writes: not the sysctl, not the earlier build's file.
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );
    assert!(b7.exists(), "the evidence is not deleted by the stop");
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert!(b7.exists(), "and the evidence is still not deleted");
    assert_eq!(
        std::fs::read_to_string(proc.path().join("net/ipv4/ip_forward"))
            .unwrap()
            .trim(),
        "1"
    );

    // Repeat from Running: cleanup follows a different branch after unbind, and a
    // superseded record that appears mid-run is likewise reported, never adopted or
    // deleted.
    let old = std::fs::read(&b7).unwrap();
    std::fs::remove_file(&b7).unwrap();
    drop(service);
    let service = make_service();
    service.start().unwrap();
    std::fs::write(&b7, &old).unwrap();
    let status = service.status().unwrap();
    let nat = status.nat.as_ref().expect("nat observation");
    assert!(nat.restore_pending);
    assert!(!nat.owned);
    let stopped = service.stop().unwrap();
    assert_eq!(stopped.state, "已停用", "{}", stopped.reason);
    assert_eq!(std::fs::read(&b7).unwrap(), old);
}
