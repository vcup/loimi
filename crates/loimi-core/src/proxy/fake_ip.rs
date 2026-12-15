//! Addresses are reserved for one client/name/address tuple for the pool lifetime.
//! Expiry disables lookup without redirecting stale client traffic to a new owner.
use super::profile::Profile;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilterMode {
    #[default]
    Blacklist,
    Whitelist,
}

#[derive(Default)]
struct Selection {
    deny: Filters,
    allow: Option<Filters>,
}
pub(super) fn validate_filters(profile: &Profile) -> Result<(), String> {
    Selection::default().import(profile)
}
impl Selection {
    fn import(&mut self, profile: &Profile) -> Result<(), String> {
        let Some(dns) = profile.section("dns") else {
            return Ok(());
        };
        let mode = match dns.get("fake-ip-filter-mode") {
            None => FilterMode::Blacklist,
            Some(v) => match v.as_str() {
                Some("blacklist") => FilterMode::Blacklist,
                Some("whitelist") => FilterMode::Whitelist,
                _ => return Err("invalid fake-ip-filter-mode".into()),
            },
        };
        let dest = self.list(mode);
        if let Some(value) = dns.get("fake-ip-filter") {
            for item in value.as_sequence().ok_or("invalid fake-ip-filter")? {
                dest.add(item.as_str().ok_or("invalid fake-ip-filter")?)?;
            }
        }
        Ok(())
    }
    fn list(&mut self, mode: FilterMode) -> &mut Filters {
        match mode {
            FilterMode::Blacklist => &mut self.deny,
            FilterMode::Whitelist => self.allow.get_or_insert_with(Filters::default),
        }
    }
    fn excluded(&self, name: &str) -> bool {
        self.deny.matches(name) || self.allow.as_ref().is_some_and(|list| !list.matches(name))
    }
}
#[derive(Default)]
struct Filters {
    exact: HashSet<String>,
    suffix: HashSet<String>,
    child: HashSet<String>,
}
fn canonical(s: &str) -> Option<String> {
    let s = s.strip_suffix('.').unwrap_or(s);
    (s.len() <= 253
        && s.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }))
    .then(|| s.to_ascii_lowercase())
}
impl Filters {
    fn add(&mut self, pattern: &str) -> Result<(), String> {
        let invalid = || "invalid fake-ip-filter".to_string();
        if let Some(p) = pattern.strip_prefix("+.") {
            let name = canonical(p).ok_or_else(invalid)?;
            self.exact.insert(name.clone());
            self.suffix.insert(name);
        } else if let Some(p) = pattern.strip_prefix("*.") {
            self.child.insert(canonical(p).ok_or_else(invalid)?);
        } else if let Some(p) = pattern.strip_prefix('.') {
            self.suffix.insert(canonical(p).ok_or_else(invalid)?);
        } else {
            self.exact.insert(canonical(pattern).ok_or_else(invalid)?);
        }
        Ok(())
    }
    fn matches(&self, name: &str) -> bool {
        self.exact.contains(name)
            || name
                .split_once('.')
                .is_some_and(|(_, s)| self.child.contains(s))
            || name
                .match_indices('.')
                .any(|(i, _)| self.suffix.contains(&name[i + 1..]))
    }
}
#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    client: IpAddr,
    domain: Arc<str>,
    real: Ipv4Addr,
}
pub(super) struct PendingPlan {
    leases: Arc<Mutex<Leases>>,
    index: usize,
    deadline: Arc<tokio::sync::watch::Sender<Instant>>,
}
impl PendingPlan {
    pub(super) fn subscribe(&self) -> tokio::sync::watch::Receiver<Instant> {
        self.deadline.subscribe()
    }
}
impl Drop for PendingPlan {
    fn drop(&mut self) {
        let mut leases = self.leases.lock().unwrap();
        if let Some(plans) = leases.pending.get_mut(&self.index) {
            plans.retain(|p| p.as_ptr() != Arc::as_ptr(&self.deadline));
            if plans.is_empty() {
                leases.pending.remove(&self.index);
            }
        }
    }
}
#[derive(Default)]
struct Leases {
    index: HashMap<Key, usize>,
    entries: HashMap<usize, (Key, Instant)>,
    pending: HashMap<usize, Vec<std::sync::Weak<tokio::sync::watch::Sender<Instant>>>>,
    cursor: usize,
    #[cfg(test)]
    scans: usize,
}
// A durable bitmap covers all subnets, including changes in the configured prefix.
struct Reservation {
    dir: std::path::PathBuf,
    bits: Vec<u8>,
    prior: Vec<u8>,
    expires: Instant,
    quarantined_all_free: bool,
}
const BITMAP: usize = 16384;
const ID: &[u8] = b"fake-ip-reservations-v1";
impl Reservation {
    fn reserve(&mut self, ip: u32) -> Option<bool> {
        let offset = (ip & 0x1ffff) as usize;
        let byte = offset / 8;
        let mask = 1 << (offset % 8);
        if Instant::now() < self.expires && self.prior[byte] & mask != 0 {
            return Some(false);
        }
        if self.bits[byte] & mask == 0 {
            let mut next = self.bits.clone();
            next[byte] |= mask;
            super::cache::store(&self.dir, ID, &next).ok()?;
            self.bits = next;
        }
        Some(true)
    }
}
pub struct Pool {
    base: u32,
    end: u32,
    local: Selection,
    filters: RwLock<Selection>,
    leases: Arc<Mutex<Leases>>,
    reservations: Arc<Mutex<Option<Reservation>>>,
}
impl Pool {
    pub(super) fn protect(&self, dir: std::path::PathBuf) -> std::io::Result<()> {
        let bits = super::cache::load(&dir, ID)?.unwrap_or_else(|| vec![0; BITMAP]);
        if bits.len() != BITMAP {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        *self.reservations.lock().unwrap() = Some(Reservation {
            dir,
            prior: bits.clone(),
            bits,
            expires: Instant::now() + Duration::from_secs(65),
            quarantined_all_free: false,
        });
        Ok(())
    }
    pub fn new(cidr: &str) -> Result<Self, String> {
        Self::with_filters(cidr, &[])
    }
    pub fn with_filters(cidr: &str, filters: &[String]) -> Result<Self, String> {
        Self::with_mode(cidr, filters, FilterMode::Blacklist)
    }
    pub fn with_mode(cidr: &str, filters: &[String], mode: FilterMode) -> Result<Self, String> {
        let invalid = || {
            "fake IP pool must be an aligned subnet of 198.18.0.0/15 with prefix /15 to /30"
                .to_string()
        };
        let (ip, bits) = cidr.split_once('/').ok_or_else(invalid)?;
        let base = u32::from(ip.parse::<Ipv4Addr>().map_err(|_| invalid())?);
        let bits = bits.parse::<u8>().map_err(|_| invalid())?;
        if !(15..=30).contains(&bits) || base >> 17 != u32::from(Ipv4Addr::new(198, 18, 0, 0)) >> 17
        {
            return Err(invalid());
        }
        let mask = u32::MAX >> bits;
        if base & mask != 0 {
            return Err(invalid());
        }
        let mut local = Selection::default();
        let list = local.list(mode);
        for item in filters {
            list.add(item)?;
        }
        Ok(Self {
            base,
            end: base | mask,
            filters: RwLock::default(),
            local,
            leases: Arc::default(),
            reservations: Arc::default(),
        })
    }
    pub(super) fn inherit(&mut self, old: &Pool) -> std::io::Result<()> {
        if (self.base, self.end) != (old.base, old.end) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        self.leases = old.leases.clone();
        self.reservations = old.reservations.clone();
        Ok(())
    }
    pub fn replace_filters(&self, profiles: &[Arc<Profile>]) {
        let mut filters = Selection::default();
        for profile in profiles {
            // Authorized profiles are validated before publication. Preserve
            // the complete previous selection if this invariant is ever lost.
            if filters.import(profile).is_err() {
                return;
            }
        }
        *self.filters.write().unwrap() = filters;
    }
    pub fn excluded(&self, domain: &str) -> bool {
        canonical(domain).is_none_or(|name| {
            self.local.excluded(&name) || self.filters.read().unwrap().excluded(&name)
        })
    }
    pub fn contains(&self, ip: IpAddr) -> bool {
        matches!(ip,IpAddr::V4(a) if (self.base..=self.end).contains(&u32::from(a)))
    }
    pub fn allocate(
        &self,
        client: IpAddr,
        domain: &str,
        real: Ipv4Addr,
        ttl: u32,
    ) -> Option<Ipv4Addr> {
        if ttl == 0 || self.contains(real.into()) {
            return None;
        }
        let name = canonical(domain)?;
        if self.local.excluded(&name) || self.filters.read().unwrap().excluded(&name) {
            return None;
        }
        let key = Key {
            client,
            domain: name.into(),
            real,
        };
        // Serialize new allocations across reloads, but never hold the lookup
        // lock while persisting a reservation. Existing flows only need leases.
        let mut reservations = self.reservations.lock().unwrap();
        let mut leases = self.leases.lock().unwrap();
        let until = Instant::now() + Duration::from_secs(ttl.into());
        let i = if let Some(&i) = leases.index.get(&key) {
            leases.entries.get_mut(&i)?.1 = until;
            if let Some(plans) = leases.pending.get_mut(&i) {
                plans.retain(|weak| {
                    let Some(plan) = weak.upgrade() else {
                        return false;
                    };
                    plan.send_if_modified(|end| {
                        if until < *end {
                            *end = until;
                            true
                        } else {
                            false
                        }
                    });
                    true
                });
            }
            i
        } else {
            let n = (self.end - self.base - 1) as usize;
            if leases.entries.len() == n
                || reservations
                    .as_ref()
                    .is_some_and(|g| g.quarantined_all_free && Instant::now() < g.expires)
            {
                return None;
            }
            #[cfg(test)]
            {
                leases.scans += 1;
            }
            let mut found = None;
            for _ in 0..n {
                let i = leases.cursor;
                leases.cursor = (i + 1) % n;
                if leases.entries.contains_key(&i) {
                    continue;
                }
                if let Some(guard) = reservations.as_mut() {
                    drop(leases);
                    let available = guard.reserve(self.base + 1 + i as u32)?;
                    leases = self.leases.lock().unwrap();
                    if !available {
                        continue;
                    }
                }
                found = Some(i);
                break;
            }
            let Some(i) = found else {
                // Only a complete scan proves quarantine. Storage errors return
                // immediately from reserve above and must remain retryable.
                if let Some(guard) = reservations.as_mut() {
                    guard.quarantined_all_free = true;
                }
                return None;
            };
            leases.index.insert(key.clone(), i);
            leases.entries.insert(i, (key, until));
            i
        };
        Some((self.base + 1 + i as u32).into())
    }
    #[cfg(test)]
    pub fn lookup(&self, client: IpAddr, fake: Ipv4Addr) -> Option<(String, Ipv4Addr)> {
        self.lease(client, fake).map(|(name, ip, _)| (name, ip))
    }
    pub(super) fn plan(
        &self,
        client: IpAddr,
        fake: Ipv4Addr,
    ) -> Option<(String, Ipv4Addr, PendingPlan)> {
        let i = u32::from(fake).checked_sub(self.base + 1)? as usize;
        let mut leases = self.leases.lock().unwrap();
        let (key, until) = leases.entries.get(&i)?;
        if key.client != client || Instant::now() >= *until || self.excluded(&key.domain) {
            return None;
        }
        let (domain, real) = (key.domain.to_string(), key.real);
        let plan = Arc::new(tokio::sync::watch::channel(*until).0);
        let plans = leases.pending.entry(i).or_default();
        plans.push(Arc::downgrade(&plan));
        Some((
            domain,
            real,
            PendingPlan {
                leases: self.leases.clone(),
                index: i,
                deadline: plan,
            },
        ))
    }
    pub(super) fn lease(
        &self,
        client: IpAddr,
        fake: Ipv4Addr,
    ) -> Option<(String, Ipv4Addr, Instant)> {
        let i = u32::from(fake).checked_sub(self.base + 1)?;
        let leases = self.leases.lock().unwrap();
        let (key, until) = leases.entries.get(&(i as usize))?;
        // Recheck the current policy only when opening a new flow. Existing
        // relays already own their destination and retain no lease dependency.
        (key.client == client && Instant::now() < *until && !self.excluded(&key.domain))
            .then(|| (key.domain.to_string(), key.real, *until))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn only_pending_plans_receive_lease_updates() {
        let pool = Pool::new("198.18.0.0/24").unwrap();
        let client = "192.0.2.1".parse().unwrap();
        let fake = pool
            .allocate(client, "edge.test", "192.0.2.2".parse().unwrap(), 10)
            .unwrap();
        let a = pool.plan(client, fake).unwrap();
        let b = pool.plan(client, fake).unwrap();
        drop(a);
        assert_eq!(
            pool.leases
                .lock()
                .unwrap()
                .pending
                .values()
                .next()
                .unwrap()
                .len(),
            1
        );
        drop(b);
        assert!(pool.leases.lock().unwrap().pending.is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn restart_quarantines_previous_addresses() {
        let root = tempfile::tempdir().unwrap();
        let client = "192.0.2.1".parse().unwrap();
        let real = Ipv4Addr::new(203, 0, 113, 1);
        let start = || {
            let p = Pool::new("198.18.0.0/30").unwrap();
            p.protect(root.path().join("pool")).unwrap();
            p
        };
        let first = start().allocate(client, "first.test", real, 60).unwrap();
        let pool = start();
        assert!(pool.lookup(client, first).is_none());
        assert_ne!(
            pool.allocate(client, "second.test", real, 60).unwrap(),
            first
        );
        assert!(pool.allocate(client, "third.test", real, 60).is_none());
        let scans = pool.leases.lock().unwrap().scans;
        tokio::time::advance(Duration::from_secs(64)).await;
        assert!(pool.allocate(client, "another.test", real, 60).is_none());
        assert!(pool.allocate(client, "second.test", real, 60).is_some());
        assert_eq!(pool.leases.lock().unwrap().scans, scans);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(pool.allocate(client, "third.test", real, 60), Some(first));
    }
    #[test]
    fn failed_reservation_retries_immediately() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pool = Pool::new("198.18.0.0/30").unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        pool.protect(dir.path().to_owned()).unwrap();
        let allocate = || {
            pool.allocate(
                "192.0.2.1".parse().unwrap(),
                "a.test",
                Ipv4Addr::LOCALHOST,
                60,
            )
        };
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(allocate().is_none());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(allocate().is_some());
    }
    #[tokio::test(start_paused = true)]
    async fn leases_are_client_scoped_and_never_rebound() {
        let pool = Pool::new("198.19.255.252/30").unwrap();
        let a = "192.0.2.1".parse().unwrap();
        let b = "2001:db8::2".parse().unwrap();
        let real = Ipv4Addr::new(203, 0, 113, 4);
        assert_eq!(pool.allocate(a, "a.example", real, 0), None);
        let first = pool.allocate(a, "A.Example.", real, 1).unwrap();
        assert_eq!(first, Ipv4Addr::new(198, 19, 255, 253));
        assert_eq!(pool.allocate(a, "a.example", first, 1), None);
        assert_eq!(pool.lookup(b, first), None);
        let second = pool.allocate(b, "a.example", real, 2).unwrap();
        assert_ne!(first, second);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(pool.lookup(a, first), None);
        assert_eq!(pool.lookup(b, second), Some(("a.example".into(), real)));
        let scans = pool.leases.lock().unwrap().scans;
        assert_eq!(pool.allocate(a, "b.example", real, 2), None);
        assert_eq!(pool.leases.lock().unwrap().scans, scans);
        assert_eq!(pool.allocate(a, "a.example", real, 2), Some(first));
        assert_eq!(pool.lookup(a, first), Some(("a.example".into(), real)));
    }
    #[test]
    fn address_boundaries() {
        for cidr in [
            "192.0.2.0/24",
            "198.18.0.0/14",
            "198.18.0.0/31",
            "198.19.0.1/24",
            "198.20.0.0/16",
        ] {
            assert!(Pool::new(cidr).is_err());
        }
        let pool = Pool::new("198.18.0.0/15").unwrap();
        assert!(pool.contains("198.19.255.255".parse().unwrap()));
        assert!(!pool.contains("198.20.0.0".parse().unwrap()));
    }
    #[test]
    fn profile_refresh_preserves_local_exceptions() {
        let pool = Pool::with_filters("198.18.1.0/24", &["+.local".into()]).unwrap();
        let profile =
            Profile::parse(b"dns: {fake-ip-filter: ['*.lan', time.example, .internal]}").unwrap();
        pool.replace_filters(&[Arc::new(profile)]);
        for name in [
            "local",
            "host.local",
            "h.lan",
            "TIME.EXAMPLE.",
            "a.b.internal",
        ] {
            assert!(pool.excluded(name))
        }
        for name in ["notlocal", "lan", "x.h.lan", "internal", "a.time.example"] {
            assert!(!pool.excluded(name))
        }
        pool.replace_filters(&[]);
        assert!(!pool.excluded("time.example"));
        assert!(pool.excluded("h.local"));
    }
    #[test]
    fn reload_preserves_live_leases() {
        let pool = Pool::new("198.18.0.0/24").unwrap();
        let client = "192.0.2.1".parse().unwrap();
        let real = Ipv4Addr::new(203, 0, 113, 12);
        let addr = pool.allocate(client, "example.test", real, 60).unwrap();
        let mut new = Pool::new("198.18.0.0/24").unwrap();
        new.inherit(&pool).unwrap();
        assert_eq!(
            new.lookup(client, addr),
            Some(("example.test".into(), real))
        );
        let mut restricted = Pool::with_mode("198.18.0.0/24", &[], FilterMode::Whitelist).unwrap();
        restricted.inherit(&new).unwrap();
        assert!(restricted.excluded("example.test"));
        assert_eq!(restricted.lookup(client, addr), None);
        assert!(Pool::new("198.18.1.0/24").unwrap().inherit(&pool).is_err());
    }
    #[test]
    fn whitelist_intersection_and_client_isolation() {
        let pool =
            Pool::with_mode("198.18.0.0/24", &["+.test".into()], FilterMode::Whitelist).unwrap();
        let profile = |s: &str| Arc::new(Profile::parse(s.as_bytes()).unwrap());
        pool.replace_filters(&[
            profile(
                "dns: {fake-ip-filter-mode: whitelist, fake-ip-filter: [outside.org, '*.test']}",
            ),
            profile("dns: {fake-ip-filter: [blocked.test]}"),
        ]);
        let a = "192.0.2.1".parse().unwrap();
        let b = "192.0.2.2".parse().unwrap();
        let real = Ipv4Addr::new(203, 0, 113, 5);
        for d in ["outside.org", "test", "x.y.test", "blocked.test"] {
            assert!(pool.excluded(d));
            assert_eq!(pool.allocate(a, d, real, 60), None);
        }
        let fake = pool.allocate(a, "A.TEST.", real, 60).unwrap();
        assert!(!pool.excluded("a.test"));
        assert_eq!(pool.lookup(b, fake), None);
        pool.replace_filters(&[profile(
            "dns: {fake-ip-filter-mode: whitelist, fake-ip-filter: []}",
        )]);
        assert!(pool.excluded("a.test"));
        assert_eq!(pool.lookup(a, fake), None);
        pool.replace_filters(&[]);
        assert!(!pool.excluded("test"));
        assert!(pool.excluded("outside.org"));
    }
}
