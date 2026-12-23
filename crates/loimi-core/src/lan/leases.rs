//! Durable DHCPv4 lease book.
//!
//! Every mutation runs under one mutex and is committed to the persistence seam
//! before it becomes visible: a failed write leaves both the in-memory state and
//! the on-disk file untouched.
//!
//! Loading is fail-closed for the things that make the file *unreadable as a
//! lease book* — a file that does not parse and a version this build does not
//! know are `lease_corrupt`, never a silently reset pool. A single **record** that
//! cannot be trusted (a client identity this server could not have written, an
//! unknown state, a malformed address, a duplicate client or a duplicate address)
//! is a different failure domain: it is isolated and counted in [`RestoreReport`]
//! while every valid record is restored. One damaged line in a book of live leases
//! must not cost the whole pool, and a collision is never resolved by silently
//! picking one side: **every** record involved is isolated.

use crate::{Error, lan::plan::AddressPool};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Write,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub const LEASE_STATE_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

const STATES: [&str; 3] = ["offered", "bound", "quarantined"];

/// Longest persisted client identity, in bytes of the TOML string.
///
/// The identity is one of two shapes, and the bound follows from the wire
/// formats rather than from taste:
///
/// * `hw:` + 6 MAC octets as 17 hex characters → 20 characters;
/// * `cid:` + a DHCP option 61 value (RFC 2132 §9.14 allows 1..=255 octets) as
///   2 hex characters per octet → 4 + 510 = 514 characters.
///
/// A longer record cannot have been written by this server, so loading it is
/// `lease_corrupt` instead of a silent acceptance of an identity the DHCP layer
/// would never match again. (The earlier bound of 253 was borrowed from DNS name
/// limits and silently made the longest legal client identifier unpersistable.)
pub const MAX_CLIENT_IDENTITY_CHARS: usize = 4 + 2 * 255;

fn lease_error(message: impl Into<String>) -> Error {
    Error::new("lan_lease", message).with_kind("lease_invalid")
}

fn corrupt(message: impl Into<String>) -> Error {
    Error::new("lan_lease_load", message).with_kind("lease_corrupt")
}

fn persist(message: impl Into<String>) -> Error {
    Error::new("lan_lease_write", message).with_kind("lease_persist")
}

/// One persisted lease. `expires_at` is absolute seconds since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRecord {
    pub client: String,
    pub mac: String,
    pub address: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub offered_at: u64,
    pub expires_at: u64,
    pub updated_at: u64,
}

/// The whole persisted file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseState {
    pub version: u32,
    #[serde(default)]
    pub leases: Vec<LeaseRecord>,
}

impl Default for LeaseState {
    fn default() -> Self {
        Self {
            version: LEASE_STATE_VERSION,
            leases: Vec::new(),
        }
    }
}

/// Durable seam. Production uses [`TomlLeaseStore`]; tests inject faults.
pub trait LeasePersistence: Send + Sync {
    fn load(&self) -> Result<Option<LeaseState>, Error>;
    fn save(&self, state: &LeaseState) -> Result<(), Error>;
}

/// Atomically replaced TOML lease file.
#[derive(Debug, Clone)]
pub struct TomlLeaseStore {
    path: PathBuf,
}

impl TomlLeaseStore {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl LeasePersistence for TomlLeaseStore {
    fn load(&self) -> Result<Option<LeaseState>, Error> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(corrupt(format!("{}: {error}", self.path.display()))),
        };
        let state: LeaseState = toml::from_str(&text)
            .map_err(|error| corrupt(format!("{}: {}", self.path.display(), error.message())))?;
        Ok(Some(state))
    }

    fn save(&self, state: &LeaseState) -> Result<(), Error> {
        let text = toml::to_string_pretty(state).map_err(|error| {
            Error::new("lan_lease_encode", error.to_string()).with_kind("lease_persist")
        })?;
        let parent = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|error| persist(format!("{}: {error}", parent.display())))?;
        let file_name = self
            .path
            .file_name()
            .and_then(|item| item.to_str())
            .unwrap_or("leases.toml");
        let temp = parent.join(format!(
            ".{file_name}.{}.{}.{}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let write = || -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp, &self.path)?;
            File::open(parent)?.sync_all()?;
            Ok(())
        };
        write().map_err(|error| {
            let _ = std::fs::remove_file(&temp);
            persist(format!("{}: {error}", self.path.display()))
        })
    }
}

/// Result of loading a persisted file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RestoreReport {
    pub restored: usize,
    pub dropped_expired: usize,
    pub dropped_out_of_pool: usize,
    /// Records with a field this server could not have written (empty or oversized
    /// client identity, unknown state, malformed address). Isolated, not fatal.
    pub dropped_invalid: usize,
    /// Records that collide with another live record on `client` or `address`.
    /// Every member of the collision is isolated, so no side is chosen silently.
    pub dropped_duplicate: usize,
}

impl RestoreReport {
    /// Records that survived restoration.
    pub fn leased(&self) -> usize {
        self.restored
    }
}

/// Which DHCPREQUEST state the client sent, per RFC 2131 §4.3.2 / Table 4.
///
/// The wire facts that decide it (option 54 present, option 50 present, `ciaddr`
/// zero or not) are read once in `dhcp.rs`; the book only needs the conclusion,
/// because the *book* consequences differ per state and that is what it owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestPath {
    /// SELECTING: the client answered a DHCPOFFER and named this server.
    Selecting,
    /// INIT-REBOOT: the client has a cached address and is verifying it.
    InitReboot,
    /// RENEWING (unicast) or REBINDING (broadcast): the client is using the
    /// address in `ciaddr` and wants the lease extended.
    Renewing,
}

/// Result of a DHCPREQUEST handled against the book.
///
/// `Silent` is a protocol outcome, not a failure. RFC 2131 §4.3.2 makes silence a
/// **MUST** on two REQUEST paths (INIT-REBOOT for a client this server has no
/// record of; renewal for an address this server cannot attribute to the client),
/// because answering would break "peaceful coexistence of non-communicating DHCP
/// servers on the same wire". It is distinct from `Nak` on purpose: a NAK tells
/// the client its address is wrong and sends it back to INIT, which is exactly
/// the harm the MUST prevents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestOutcome {
    Ack {
        address: Ipv4Addr,
        state: &'static str,
    },
    Nak(&'static str),
    Silent(&'static str),
}

/// Operator-facing lease counts at a given instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct LeaseSummary {
    pub capacity: usize,
    pub offered: usize,
    pub bound: usize,
    pub quarantined: usize,
    pub free: usize,
}

/// A client's current lease view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BindingView {
    pub client: String,
    pub mac: String,
    pub address: String,
    pub state: String,
    pub hostname: Option<String>,
    pub expires_at: u64,
    pub seconds_remaining: u64,
}

#[derive(Debug, Clone)]
struct Entry {
    mac: String,
    address: Ipv4Addr,
    state: String,
    hostname: Option<String>,
    offered_at: u64,
    expires_at: u64,
    updated_at: u64,
}

impl Entry {
    fn alive(&self, now: u64) -> bool {
        self.expires_at > now
    }

    fn record(&self, client: &str) -> LeaseRecord {
        LeaseRecord {
            client: client.to_owned(),
            mac: self.mac.clone(),
            address: self.address.to_string(),
            state: self.state.clone(),
            hostname: self.hostname.clone(),
            offered_at: self.offered_at,
            expires_at: self.expires_at,
            updated_at: self.updated_at,
        }
    }
}

/// Cloneable handle over the lease state. Clones share one lock and one book.
#[derive(Clone, Debug)]
pub struct LeaseBook {
    inner: Arc<Mutex<Book>>,
}

struct Book {
    pool: AddressPool,
    persistence: Arc<dyn LeasePersistence>,
    leases: BTreeMap<String, Entry>,
    lease_seconds: u64,
    offer_seconds: u64,
    quarantine_seconds: u64,
}

impl std::fmt::Debug for Book {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Book")
            .field("pool", &self.pool)
            .field("leases", &self.leases.len())
            .field("lease_seconds", &self.lease_seconds)
            .field("offer_seconds", &self.offer_seconds)
            .field("quarantine_seconds", &self.quarantine_seconds)
            .finish()
    }
}

/// Option 12 may supply only one host label inside the configured zone.
fn host_label(name: &str) -> Option<String> {
    ((1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then(|| name.to_ascii_lowercase())
}

impl LeaseBook {
    /// Bound DNS labels, addresses and remaining lease seconds at Unix time `now`.
    pub fn live_names(&self, now: u64) -> Vec<(String, Ipv4Addr, u64)> {
        let Ok(book) = self.inner.lock() else {
            return Vec::new();
        };
        book.leases
            .values()
            .filter(|entry| entry.state == "bound" && entry.alive(now))
            .filter_map(|entry| {
                Some((
                    entry.hostname.clone()?,
                    entry.address,
                    entry.expires_at - now,
                ))
            })
            .collect()
    }

    /// Opens the book with production timings: 3600s leases, 120s offers and a
    /// 300s quarantine, using the wall clock to judge restored leases.
    pub fn open(
        pool: AddressPool,
        persistence: Arc<dyn LeasePersistence>,
    ) -> Result<(Self, RestoreReport), Error> {
        Self::open_at(pool, persistence, unix_now())
    }

    /// Opens the book with production timings at an explicit instant.
    pub fn open_at(
        pool: AddressPool,
        persistence: Arc<dyn LeasePersistence>,
        now: u64,
    ) -> Result<(Self, RestoreReport), Error> {
        Self::load(
            pool,
            persistence,
            crate::lan::plan::DEFAULT_LEASE_SECONDS,
            crate::lan::plan::DEFAULT_OFFER_SECONDS,
            crate::lan::plan::DEFAULT_QUARANTINE_SECONDS,
            now,
        )
    }

    /// Opens the book with plan-derived values and restores prior leases.
    /// `now` decides which restored leases are still live, so the same clock that
    /// drives DHCP outcomes also drives recovery.
    pub fn load(
        pool: AddressPool,
        persistence: Arc<dyn LeasePersistence>,
        lease_seconds: u64,
        offer_seconds: u64,
        quarantine_seconds: u64,
        now: u64,
    ) -> Result<(Self, RestoreReport), Error> {
        if lease_seconds == 0 || offer_seconds == 0 || quarantine_seconds == 0 {
            return Err(lease_error("lease timings must be non-zero"));
        }
        let mut report = RestoreReport::default();
        let mut leases = BTreeMap::new();
        if let Some(state) = persistence.load()? {
            // Only the file-level facts — the version it claims — remain fatal.
            // Everything below is per record and isolated: a book with one damaged
            // or colliding line still restores every other lease.
            validate_version(&state)?;
            let mut candidates: Vec<(LeaseRecord, Ipv4Addr)> = Vec::new();
            for record in state.leases {
                let known = !record.client.trim().is_empty()
                    && record.client.len() <= MAX_CLIENT_IDENTITY_CHARS
                    && STATES.contains(&record.state.as_str());
                let address = record.address.parse::<Ipv4Addr>().ok();
                let (true, Some(address)) = (known, address) else {
                    report.dropped_invalid += 1;
                    continue;
                };
                if record.expires_at <= now {
                    report.dropped_expired += 1;
                    continue;
                }
                if !pool.leaseable(address) {
                    report.dropped_out_of_pool += 1;
                    continue;
                }
                candidates.push((record, address));
            }
            // Collisions are decided over the *surviving* records, so an expired or
            // out-of-pool duplicate does not taint a live one. Both a duplicate
            // client and a duplicate address isolate **all** participants: choosing
            // one side would silently hand a client an address the file also gives
            // another client.
            let mut clients: BTreeMap<String, usize> = BTreeMap::new();
            let mut addresses: BTreeMap<Ipv4Addr, usize> = BTreeMap::new();
            for (record, address) in &candidates {
                *clients.entry(record.client.clone()).or_default() += 1;
                *addresses.entry(*address).or_default() += 1;
            }
            for (record, address) in candidates {
                if clients[&record.client] > 1 || addresses[&address] > 1 {
                    report.dropped_duplicate += 1;
                    continue;
                }
                report.restored += 1;
                leases.insert(
                    record.client.clone(),
                    Entry {
                        mac: record.mac,
                        address,
                        state: record.state,
                        hostname: record.hostname.as_deref().and_then(host_label),
                        offered_at: record.offered_at,
                        expires_at: record.expires_at,
                        updated_at: record.updated_at,
                    },
                );
            }
        }
        Ok((
            Self {
                inner: Arc::new(Mutex::new(Book {
                    pool,
                    persistence,
                    leases,
                    lease_seconds,
                    offer_seconds,
                    quarantine_seconds,
                })),
            },
            report,
        ))
    }

    pub fn pool(&self) -> Result<AddressPool, Error> {
        Ok(self.lock()?.pool.clone())
    }

    /// Offers an address: `requested` when the client asked for one and it is
    /// assignable, otherwise the first address free in the pool.
    ///
    /// A client under an active quarantine is never offered anything. The
    /// quarantine exists because that client reported a conflict on an address
    /// (DHCPDECLINE); handing it another address would both defeat the operator
    /// inspection window and contradict `request`, which NAKs the same client as
    /// `client_quarantined`. The check runs before candidate selection, so it
    /// covers a requested address as well as the first-free scan.
    pub fn offer(
        &self,
        client: &str,
        mac: &str,
        hostname: Option<&str>,
        requested: Option<Ipv4Addr>,
        now: u64,
    ) -> Result<Ipv4Addr, Error> {
        let mut book = self.lock()?;
        book.purge(now);
        if book
            .leases
            .get(client)
            .is_some_and(|entry| entry.state == "quarantined")
        {
            return Err(Error::new(
                "lan_lease",
                "client is quarantined; no address may be offered",
            )
            .with_kind("client_quarantined"));
        }
        // A live, non-quarantined record keeps its address: re-offering the same
        // lease is idempotent and avoids churn in the operator's lease table.
        if book.leases.contains_key(client) {
            // DISCOVER alone cannot rename or extend a published binding.
            if let Some(entry) = book.leases.get(client).filter(|e| e.state == "bound") {
                return Ok(entry.address);
            }
            let offer_seconds = book.offer_seconds;
            let mut next = book.leases.clone();
            let entry = next.get_mut(client).expect("client exists");
            entry.updated_at = now;
            entry.expires_at = entry.expires_at.max(now + offer_seconds);
            entry.hostname = hostname.and_then(host_label);
            let address = entry.address;
            book.commit(&next)?;
            book.leases = next;
            return Ok(address);
        }
        let candidate = requested
            .filter(|address| book.pool.leaseable(*address) && book.free_for(client, *address))
            .or_else(|| book.first_free(client));
        let address = candidate.ok_or_else(|| {
            Error::new("lan_lease", "LAN address pool is exhausted").with_kind("pool_exhausted")
        })?;
        let entry = Entry {
            mac: mac.to_owned(),
            address,
            state: "offered".into(),
            hostname: hostname.and_then(host_label),
            offered_at: now,
            expires_at: now + book.offer_seconds,
            updated_at: now,
        };
        let mut next = book.leases.clone();
        next.insert(client.to_owned(), entry);
        book.commit(&next)?;
        book.leases = next;
        Ok(address)
    }

    /// Handles a DHCPREQUEST for `address` on the client state machine path it
    /// came from.
    ///
    /// The path is not cosmetic: RFC 2131 §4.3.2 gives three different server
    /// duties to the same message type, and two of them are *not* a NAK:
    ///
    /// | `path` | Shape of the message (RFC 2131 Table 4) | Server duty |
    /// | --- | --- | --- |
    /// | [`RequestPath::Selecting`] | option 54 present, 50 present, `ciaddr=0` | commit the binding |
    /// | [`RequestPath::InitReboot`] | no 54, 50 present, `ciaddr=0` | NAK on a wrong address; **MUST remain silent** with no record |
    /// | [`RequestPath::Renewing`] | no 54, **no 50**, `ciaddr` set | ACK (extend, or extend-not but still ACK) |
    ///
    /// The two silence cases are `RequestOutcome::Silent`, never `Nak`: a NAK tells
    /// the client its address is wrong and restarts configuration, which is exactly
    /// the harm §4.3.2's "peaceful coexistence of non-communicating DHCP servers on
    /// the same wire" exists to prevent.
    pub fn request(
        &self,
        client: &str,
        mac: &str,
        hostname: Option<&str>,
        address: Ipv4Addr,
        path: RequestPath,
        now: u64,
    ) -> Result<RequestOutcome, Error> {
        let mut book = self.lock()?;
        book.purge(now);
        if !book.pool.leaseable(address) {
            return Err(Error::new(
                "lan_lease",
                format!("{address} is not a leaseable LAN address"),
            )
            .with_kind("address_unavailable"));
        }
        if let Some((_, entry)) = book
            .leases
            .iter()
            .find(|(other, entry)| **other != client && entry.address == address)
        {
            // Address reasons outrank the path: an address another client holds is
            // a conflict on every path, and reporting it as anything else would let
            // a renewing client keep using an address the book has given away.
            return Ok(RequestOutcome::Nak(if entry.state == "quarantined" {
                "address_quarantined"
            } else {
                "address_in_use"
            }));
        }
        let existing = book.leases.get(client).cloned();
        if existing.as_ref().map(|entry| entry.state.as_str()) == Some("quarantined") {
            return Ok(RequestOutcome::Nak("client_quarantined"));
        }
        match path {
            // §4.3.2 INIT-REBOOT: with no record of this client the server MUST
            // remain silent, and MAY warn the administrator (the named outcome is
            // that warning, without a wire frame).
            RequestPath::InitReboot if existing.is_none() => {
                return Ok(RequestOutcome::Silent("init_reboot_unknown"));
            }
            // RENEWING/REBINDING: the client is already using `ciaddr` and asks for
            // it to be extended. This server holds no binding it can attribute to
            // the client, so it has nothing to say about that address.
            //
            // Strength, stated precisely. No clause makes this a MUST:
            //
            // * §4.3.2 RENEWING's "should return a DHCPACK message regardless" is a
            //   SHOULD about declining to *extend a lease the server does have*, not
            //   a duty to answer a client it cannot identify;
            // * §4.2 opens with "DHCP servers are not required to respond to every
            //   DHCPDISCOVER and DHCPREQUEST message they receive".
            //
            // So silence is a **design choice**, registered as such and not as
            // conformance. It is the smallest harm of the three options: an ACK
            // would commit an address this server cannot prove the client owns
            // (another server may have granted it), and a NAK is expensive for the
            // client — §4.4.5: "If the client receives a DHCPNAK message, it cannot
            // reuse its remembered network address. It must instead request a new
            // address by restarting the configuration process" — which would punish
            // a client whose configuration is demonstrably working.
            //
            // The reference implementation splits this differently and is recorded
            // here because it is *not* the same behaviour: `rfc2131.c` (RENEWING
            // arm) returns 0 — silent — only when the request arrived by broadcast
            // (i.e. REBINDING, `!unicast_dest`), and answers a *unicast* renewal
            // naming an unknown lease with a DHCPNAK "lease not found", unless
            // `dhcp-authoritative` is set. Loimi has no authoritative mode, so it
            // does not take that NAK branch; the difference is deliberate.
            RequestPath::Renewing if existing.is_none() => {
                return Ok(RequestOutcome::Silent("renew_unknown"));
            }
            _ => {}
        }
        if let Some(entry) = existing.as_ref()
            && entry.address != address
            && matches!(path, RequestPath::InitReboot | RequestPath::Renewing)
        {
            // §4.3.2 (INIT-REBOOT): "If [the client's notion of its IP address is
            // not] correct, then the server SHOULD send a DHCPNAK message", and
            // (REBINDING): "The DHCP server SHOULD check 'ciaddr' for correctness
            // before replying". The client's own record names a different address,
            // so the address it is asserting is not the one this server granted it.
            //
            // SELECTING is deliberately excluded: there the client is answering an
            // OFFER, and a client whose record names an older address is simply
            // moving (`state = "moved"`) — NAKing it would contradict the offer the
            // server has just made.
            return Ok(RequestOutcome::Nak("address_mismatch"));
        }
        let state = match existing.as_ref() {
            Some(entry) if entry.address == address && entry.state == "offered" => "new",
            Some(entry) if entry.address == address => "renewed",
            Some(_) => "moved",
            None => "new",
        };
        let entry = Entry {
            mac: mac.to_owned(),
            address,
            state: "bound".into(),
            hostname: match hostname {
                Some(name) => host_label(name),
                None => existing.as_ref().and_then(|entry| entry.hostname.clone()),
            },
            offered_at: existing
                .as_ref()
                .map(|entry| entry.offered_at)
                .unwrap_or(now),
            expires_at: now + book.lease_seconds,
            updated_at: now,
        };
        let mut next = book.leases.clone();
        next.insert(client.to_owned(), entry);
        book.commit(&next)?;
        book.leases = next;
        Ok(RequestOutcome::Ack { address, state })
    }

    /// Handles DHCPRELEASE: the lease disappears immediately.
    pub fn release(&self, client: &str, address: Ipv4Addr) -> Result<bool, Error> {
        let mut book = self.lock()?;
        if !book
            .leases
            .get(client)
            .is_some_and(|entry| entry.address == address)
        {
            return Ok(false);
        }
        let mut next = book.leases.clone();
        next.remove(client);
        book.commit(&next)?;
        book.leases = next;
        Ok(true)
    }

    /// Handles DHCPDECLINE: the address is quarantined so no other client gets
    /// it until the quarantine expires.
    pub fn decline(&self, client: &str, address: Ipv4Addr, now: u64) -> Result<bool, Error> {
        let mut book = self.lock()?;
        if !book
            .leases
            .get(client)
            .is_some_and(|entry| entry.address == address)
        {
            return Ok(false);
        }
        let quarantine_seconds = book.quarantine_seconds;
        let mut next = book.leases.clone();
        let entry = next.get_mut(client).expect("checked above");
        entry.state = "quarantined".into();
        entry.hostname = None;
        entry.updated_at = now;
        entry.expires_at = now + quarantine_seconds;
        book.commit(&next)?;
        book.leases = next;
        Ok(true)
    }

    pub fn binding(&self, client: &str, now: u64) -> Option<BindingView> {
        let book = self.inner.lock().ok()?;
        let entry = book.leases.get(client)?;
        if !entry.alive(now) {
            return None;
        }
        Some(BindingView {
            client: client.to_owned(),
            mac: entry.mac.clone(),
            address: entry.address.to_string(),
            state: entry.state.clone(),
            hostname: entry.hostname.clone(),
            expires_at: entry.expires_at,
            seconds_remaining: entry.expires_at - now,
        })
    }

    /// Counts live leases without persisting: `status` must not write.
    pub fn summary(&self, now: u64) -> LeaseSummary {
        let capacity = self
            .inner
            .lock()
            .map(|book| book.pool.capacity())
            .unwrap_or_default();
        let mut summary = LeaseSummary {
            capacity,
            ..Default::default()
        };
        let Ok(book) = self.inner.lock() else {
            return summary;
        };
        for entry in book.leases.values().filter(|entry| entry.alive(now)) {
            match entry.state.as_str() {
                "offered" => summary.offered += 1,
                "bound" => summary.bound += 1,
                "quarantined" => summary.quarantined += 1,
                _ => {}
            }
        }
        summary.free = summary
            .capacity
            .saturating_sub(summary.offered + summary.bound + summary.quarantined);
        summary
    }

    /// Snapshot for status/evidence surfaces; never mutates or persists.
    pub fn snapshot(&self, now: u64) -> Vec<BindingView> {
        let Ok(book) = self.inner.lock() else {
            return Vec::new();
        };
        let mut leases = book
            .leases
            .iter()
            .filter(|(_, entry)| entry.alive(now))
            .map(|(client, entry)| BindingView {
                client: client.clone(),
                mac: entry.mac.clone(),
                address: entry.address.to_string(),
                state: entry.state.clone(),
                hostname: entry.hostname.clone(),
                expires_at: entry.expires_at,
                seconds_remaining: entry.expires_at.saturating_sub(now),
            })
            .collect::<Vec<_>>();
        leases.sort_by(|left, right| left.address.cmp(&right.address));
        leases
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Book>, Error> {
        self.inner.lock().map_err(|_| {
            Error::new("lan_lease", "lease book lock poisoned").with_kind("lease_invalid")
        })
    }
}

impl Book {
    /// Drops expired entries in memory only; the file is rewritten by the next
    /// committed mutation so `status` and `binding` never write.
    fn purge(&mut self, now: u64) {
        self.leases.retain(|_, entry| entry.alive(now));
    }

    fn free_for(&self, client: &str, address: Ipv4Addr) -> bool {
        self.leases
            .iter()
            .all(|(other, entry)| other == client || entry.address != address)
    }

    fn first_free(&self, client: &str) -> Option<Ipv4Addr> {
        self.pool
            .iter()
            .find(|address| self.free_for(client, *address))
    }

    fn commit(&self, leases: &BTreeMap<String, Entry>) -> Result<(), Error> {
        let state = LeaseState {
            version: LEASE_STATE_VERSION,
            leases: leases
                .iter()
                .map(|(client, entry)| entry.record(client))
                .collect(),
        };
        self.persistence.save(&state)
    }
}

/// The one file-level refusal left: a version this build cannot interpret.
///
/// Every record-level defect is isolated by [`LeaseBook::load`] instead, so a
/// single unreadable record does not discard the rest of the book.
fn validate_version(state: &LeaseState) -> Result<(), Error> {
    if state.version != LEASE_STATE_VERSION {
        return Err(corrupt(format!(
            "lease file version {} is not supported (expected {LEASE_STATE_VERSION})",
            state.version
        )));
    }
    Ok(())
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_names_follow_committed_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(TomlLeaseStore::new(dir.path().join("leases.toml")));
        let ip = |n| Ipv4Addr::new(192, 168, 1, n);
        let pool = AddressPool::new(ip(10), ip(20), ip(0), ip(255), 24).unwrap();
        let open = || {
            LeaseBook::load(pool.clone(), store.clone(), 60, 120, 300, 100)
                .unwrap()
                .0
        };
        let book = open();
        let mac = "02:00:00:00:00:01";
        let addr = book.offer(mac, mac, Some("PC-1"), None, 100).unwrap();
        assert!(book.live_names(100).is_empty());
        book.request(mac, mac, None, addr, RequestPath::Selecting, 101)
            .unwrap();
        let book = open();
        book.offer(mac, mac, Some("other"), None, 102).unwrap();
        assert_eq!(book.live_names(102), [("pc-1".into(), addr, 59)]);
        assert!(book.live_names(161).is_empty());
        book.request(
            mac,
            mac,
            Some("bad.label"),
            addr,
            RequestPath::Renewing,
            103,
        )
        .unwrap();
        assert!(book.live_names(103).is_empty());
        book.request(mac, mac, Some("new"), addr, RequestPath::Renewing, 104)
            .unwrap();
        assert_eq!(book.live_names(104), [("new".into(), addr, 60)]);
        book.release(mac, addr).unwrap();
        assert!(book.live_names(104).is_empty());
        book.request(mac, mac, Some("again"), addr, RequestPath::Selecting, 105)
            .unwrap();
        book.decline(mac, addr, 106).unwrap();
        assert!(open().live_names(106).is_empty());
    }
    #[test]
    fn only_single_safe_labels() {
        for name in [
            "",
            "-a",
            "a-",
            "a.b",
            "a b",
            " a",
            "*",
            "a_b",
            "é",
            &"x".repeat(64),
        ] {
            assert_eq!(host_label(name), None);
        }
        assert!(host_label(&"x".repeat(63)).is_some());
    }
}
