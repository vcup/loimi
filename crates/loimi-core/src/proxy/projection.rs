//! A DNS service generation owns its client views. Only the newest generation
//! can publish routes. Failed and truncated responses never replace an RRset.
use hickory_net::proto::{
    op::{Message, MessageType, ResponseCode},
    rr::{DNSClass, RData, RecordType},
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
static CURRENT: Mutex<Weak<Mutex<Table>>> = Mutex::new(Weak::new());
const LIMIT: usize = 4096;
const MAX_RRSET: usize = 64;
type Key = (IpAddr, String, bool);
#[derive(Default)]
struct Table {
    entries: HashMap<Key, Entry>,
    overflow: Vec<Option<Instant>>,
    retired: HashMap<u64, u64>,
    floor: u64,
    view: u64,
}
struct Entry {
    seq: u64,
    ips: Vec<(IpAddr, Instant)>,
}
pub(crate) struct Producer {
    table: Arc<Mutex<Table>>,
    seq: AtomicU64,
}
impl Default for Producer {
    fn default() -> Self {
        let table = Arc::new(Mutex::new(Table::default()));
        Self {
            table,
            seq: AtomicU64::new(1),
        }
    }
}
pub(crate) struct Ticket<'a> {
    producer: &'a Producer,
    client: Option<IpAddr>,
    view: u64,
    seq: u64,
}
impl Producer {
    /// Publish only after the LAN service has committed this generation.
    pub(crate) fn activate(&self) {
        *CURRENT.lock().unwrap() = Arc::downgrade(&self.table);
    }

    pub(crate) fn begin(&self, client: Option<IpAddr>) -> Ticket<'_> {
        Ticket {
            producer: self,
            view: self.table.lock().unwrap().view,
            client,
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
        }
    }
}
impl Ticket<'_> {
    pub(crate) fn record(&self, reply: &[u8]) {
        self.record_at(reply, Instant::now());
    }
    pub(crate) fn record_at(&self, reply: &[u8], base: Instant) {
        let Some(client) = self.client else { return };
        let Ok(msg) = Message::from_vec(reply) else {
            return;
        };
        let [q] = msg.queries.as_slice() else { return };
        if msg.metadata.message_type != MessageType::Response
            || msg.metadata.truncation
            || q.query_class() != DNSClass::IN
            || !matches!(q.query_type(), RecordType::A | RecordType::AAAA)
        {
            return;
        }
        let nx = match msg.metadata.response_code {
            ResponseCode::NoError => false,
            ResponseCode::NXDomain => true,
            _ => return,
        };
        let name = q
            .name()
            .to_ascii()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let mut owner = q.name().clone();
        let mut ceiling = u32::MAX;
        for depth in 0..=16 {
            let mut next = None;
            let mut address = false;
            for rr in &msg.answers {
                if rr.name != owner || rr.dns_class != DNSClass::IN {
                    continue;
                }
                if let RData::CNAME(c) = &rr.data {
                    if next.is_some_and(|target| target != &c.0) {
                        return;
                    }
                    next = Some(&c.0);
                    ceiling = ceiling.min(rr.ttl);
                } else if rr.data.ip_addr().is_some() {
                    address = true;
                }
            }
            let Some(target) = next else { break };
            // A CNAME cannot coexist with addresses; cycles also hit the depth bound.
            if depth == 16 || address {
                return;
            }
            owner = target.clone();
        }
        let now = Instant::now();
        let mut ips = Vec::new();
        if !nx {
            for rr in &msg.answers {
                if rr.name != owner
                    || rr.dns_class != DNSClass::IN
                    || rr.data.record_type() != q.query_type()
                {
                    continue;
                }
                if let Some(ip) = rr.data.ip_addr() {
                    let ttl = rr.ttl.min(ceiling);
                    if ttl > 0 && ttl <= i32::MAX as u32 {
                        ips.push((ip, base + Duration::from_secs(ttl.into())));
                    }
                }
            }
        }
        let mut table = self.producer.table.lock().unwrap();
        if table.view != self.view {
            return;
        }
        let v6 = q.query_type() == RecordType::AAAA;
        table.replace(
            (client, name.clone(), v6),
            Entry { seq: self.seq, ips },
            now,
        );
        if nx {
            table.replace(
                (client, name, !v6),
                Entry {
                    seq: self.seq,
                    ips: vec![],
                },
                now,
            );
        }
    }
}
// Retain per-key sequence numbers without retaining domain names. Only overflow
// of this second bounded table requires a conservative global watermark.
fn retire(retired: &mut HashMap<u64, u64>, floor: &mut u64, id: u64, seq: u64) {
    if retired.len() >= LIMIT && !retired.contains_key(&id) {
        *floor = (*floor).max(seq);
    } else {
        retired.insert(id, seq);
    }
}
impl Table {
    // Collisions suppress a hint conservatively. Never infer uniqueness from incomplete data.
    fn slot(&self, client: IpAddr, target: IpAddr) -> usize {
        use std::hash::BuildHasher;
        self.entries.hasher().hash_one((client, target)) as usize % LIMIT
    }
    fn suppress(&mut self, client: IpAddr, update: &Entry) {
        for &(ip, until) in &update.ips {
            let slot = self.slot(client, ip);
            self.overflow.resize(LIMIT, None);
            self.overflow[slot] = self.overflow[slot].max(Some(until));
        }
    }
    fn replace(&mut self, key: Key, mut update: Entry, now: Instant) {
        use std::hash::BuildHasher;
        let hasher = self.entries.hasher().clone();
        let id = hasher.hash_one(&key);
        if update.seq
            <= self.entries.get(&key).map_or_else(
                || self.retired.get(&id).copied().unwrap_or_default(),
                |old| old.seq,
            )
        {
            return;
        }
        if update.seq <= self.floor
            && !self.entries.contains_key(&key)
            && !self.retired.contains_key(&id)
        {
            self.suppress(key.0, &update);
            return;
        }
        if update.ips.len() > MAX_RRSET {
            self.suppress(key.0, &update);
            update.ips.clear();
            tracing::warn!("DNS projection RRset exceeds capacity");
        }
        if self.entries.len() >= LIMIT && !self.entries.contains_key(&key) {
            // Keep the sequence watermark even when reclaiming withdrawal tombstones.
            self.entries.retain(|old, entry| {
                if entry.ips.iter().any(|(_, until)| *until > now) {
                    true
                } else {
                    retire(
                        &mut self.retired,
                        &mut self.floor,
                        hasher.hash_one(old),
                        entry.seq,
                    );
                    false
                }
            });
            if self.entries.len() >= LIMIT {
                self.suppress(key.0, &update);
                retire(&mut self.retired, &mut self.floor, id, update.seq);
                tracing::warn!("DNS projection table full");
                return;
            }
            if update.seq <= self.floor && !self.retired.contains_key(&id) {
                self.suppress(key.0, &update);
                return;
            }
        }
        self.retired.remove(&id);
        self.entries.insert(key, update);
    }
    fn domains(&self, client: IpAddr, target: IpAddr, now: Instant) -> Vec<String> {
        if self
            .overflow
            .get(self.slot(client, target))
            .is_some_and(|deadline| *deadline > Some(now))
        {
            return vec![];
        }
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .filter(|((c, _, v6), e)| {
                *c == client
                    && *v6 == target.is_ipv6()
                    && e.ips
                        .iter()
                        .any(|(ip, until)| *ip == target && *until > now)
            })
            .map(|((_, domain, _), e)| (std::cmp::Reverse(e.seq), domain.clone()))
            .collect();
        hits.sort_unstable();
        hits.into_iter().map(|(_, name)| name).collect()
    }
}
pub(super) fn invalidate() {
    if let Some(active) = CURRENT.lock().unwrap().upgrade() {
        let mut table = active.lock().unwrap();
        table.view = table.view.wrapping_add(1);
        table.entries.clear();
        table.overflow.clear();
        table.retired.clear();
        table.floor = 0;
    }
}
pub fn domains(client: IpAddr, target: IpAddr) -> Vec<String> {
    let Some(table) = CURRENT.lock().unwrap().upgrade() else {
        return vec![];
    };
    table
        .lock()
        .unwrap()
        .domains(client, target, Instant::now())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn reply(label: u8, ttl: u32) -> Vec<u8> {
        let mut b = vec![
            0, 1, 129, 128, 0, 1, 0, 1, 0, 0, 0, 0, 1, label, 0, 0, 1, 0, 1, 192, 12, 0, 1, 0, 1,
        ];
        b.extend(ttl.to_be_bytes());
        b.extend([0, 4, 192, 0, 2, 1]);
        b
    }
    #[test]
    fn cname_projection_requires_one_unambiguous_chain() {
        let client = "192.0.2.2".parse().unwrap();
        let target = "192.0.2.1".parse().unwrap();
        let check = |aliases: &[(u8, u8, u8)], end: u8, delay: u64| {
            let p = Producer::default();
            let mut b = reply(b'a', 60);
            b.truncate(19);
            b[7] = aliases.len() as u8 + 1;
            for &(from, to, ttl) in aliases {
                b.extend([1, from, 0, 0, 5, 0, 1, 0, 0, 0, ttl, 0, 3, 1, to, 0]);
            }
            b.extend([1, end, 0]);
            b.extend(&reply(end, 60)[21..]);
            p.begin(Some(client)).record(&b);
            p.table.lock().unwrap().domains(
                client,
                target,
                Instant::now() + Duration::from_secs(delay),
            )
        };
        let ab = (b'a', b'b', 30);
        let ac = (b'a', b'c', 20);
        assert_eq!(check(&[ab], b'b', 1), ["a"]);
        assert!(check(&[ab, ac], b'b', 1).is_empty());
        assert!(check(&[ac, ab], b'b', 1).is_empty());
        assert!(check(&[ab, (b'b', b'a', 20)], b'a', 1).is_empty());
        assert!(check(&[ab, (b'a', b'b', 2)], b'b', 3).is_empty());
    }
    #[test]
    fn failed_candidate_preserves_current_projection() {
        let old = Producer::default();
        old.activate();
        let client = "192.0.2.2".parse().unwrap();
        let dst = "192.0.2.1".parse().unwrap();
        old.begin(Some(client)).record(&reply(b'a', 30));
        let candidate = Producer::default();
        candidate.begin(Some(client)).record(&reply(b'b', 30));
        assert_eq!(domains(client, dst), ["a"]);
        drop(candidate);
        assert_eq!(domains(client, dst), ["a"]);
        let late = old.begin(Some(client));
        let next = Producer::default();
        next.activate();
        next.begin(Some(client)).record(&reply(b'c', 30));
        late.record(&reply(b'd', 30));
        assert_eq!(domains(client, dst), ["c"]);
        let pending = next.begin(Some(client));
        invalidate();
        pending.record(&reply(b'e', 30));
        assert!(domains(client, dst).is_empty());
        next.begin(Some(client)).record(&reply(b'f', 30));
        assert_eq!(domains(client, dst), ["f"]);
        drop(next);
        assert!(domains(client, dst).is_empty());
    }
    #[test]
    fn independent_contributions_and_late_updates() {
        let p = Producer {
            table: Default::default(),
            seq: AtomicU64::new(1),
        };
        let client = "192.0.2.2".parse().unwrap();
        let dst = "192.0.2.1".parse().unwrap();
        let send = || p.begin(Some(client));
        send().record(&reply(b'a', 10));
        send().record(&reply(b'b', 30));
        let names = |client, secs| {
            p.table
                .lock()
                .unwrap()
                .domains(client, dst, Instant::now() + Duration::from_secs(secs))
        };
        assert_eq!(names(client, 0), ["b", "a"]);
        assert_eq!(names(client, 11), ["b"]);
        assert!(names(dst, 0).is_empty());
        let delayed = send();
        send().record(&reply(b'a', 0));
        delayed.record(&reply(b'a', 20));
        assert_eq!(names(client, 0), ["b"]);
        let mut nx = reply(b'b', 30);
        nx[3] = 131;
        send().record(&nx);
        assert!(names(client, 0).is_empty());
    }
    #[test]
    fn cached_answer_keeps_original_expiration() {
        let producer = Producer::default();
        let client = "192.0.2.2".parse().unwrap();
        let dst = "192.0.2.1".parse().unwrap();
        let base = Instant::now() - Duration::from_millis(900);
        producer
            .begin(Some(client))
            .record_at(&reply(b'a', 1), base);
        let t = producer.table.lock().unwrap();
        assert_eq!(
            t.domains(client, dst, base + Duration::from_millis(900)),
            ["a"]
        );
        assert!(
            t.domains(client, dst, base + Duration::from_secs(1))
                .is_empty()
        );
    }
    #[test]
    fn dropped_contribution_hides_ambiguous_hint() {
        let ip = "192.0.2.1".parse().unwrap();
        let now = Instant::now();
        for full in [false, true] {
            let mut t = Table::default();
            for i in 0..if full { LIMIT } else { 1 } {
                let target = if i == 0 {
                    ip
                } else {
                    "192.0.2.2".parse().unwrap()
                };
                t.replace(
                    (ip, i.to_string(), false),
                    Entry {
                        seq: i as u64 + 1,
                        ips: vec![(target, now + Duration::from_secs(10))],
                    },
                    now,
                );
            }
            assert_eq!(t.domains(ip, ip, now), ["0"]);
            t.replace(
                (ip, "other".into(), false),
                Entry {
                    seq: 5000,
                    ips: vec![
                        (ip, now + Duration::from_secs(1));
                        if full { 1 } else { MAX_RRSET + 1 }
                    ],
                },
                now,
            );
            assert!(t.domains(ip, ip, now).is_empty());
            assert_eq!(t.domains(ip, ip, now + Duration::from_secs(1)), ["0"]);
        }
    }
    #[test]
    fn unrelated_reclamation_does_not_discard_delayed_client() {
        let mut table = Table::default();
        let now = Instant::now();
        let a = "192.0.2.1".parse().unwrap();
        let b = "192.0.2.2".parse().unwrap();
        for i in 0..LIMIT {
            table.replace(
                (b, i.to_string(), false),
                Entry {
                    seq: 10 + i as u64,
                    ips: vec![],
                },
                now,
            );
        }
        let delayed = || Entry {
            seq: 5,
            ips: vec![(b, now + Duration::from_secs(30))],
        };
        table.replace((a, "allowed".into(), false), delayed(), now);
        table.replace((b, "0".into(), false), delayed(), now);
        assert_eq!(table.domains(a, b, now), ["allowed"]);
        assert!(table.domains(b, b, now).is_empty());
    }
    #[test]
    fn saturated_retirement_cannot_create_a_unique_hint() {
        let mut table = Table::default();
        let now = Instant::now();
        let ip = "192.0.2.1".parse().unwrap();
        let entry = |seq| Entry {
            seq,
            ips: vec![(ip, now + Duration::from_secs(30))],
        };
        table.replace((ip, "known".into(), false), entry(1), now);
        for id in 0..=LIMIT as u64 {
            retire(&mut table.retired, &mut table.floor, id, id + 10);
        }
        assert_eq!(table.retired.len(), LIMIT);
        assert_eq!(table.domains(ip, ip, now), ["known"]);
        table.replace((ip, "uncertain".into(), false), entry(2), now);
        assert!(table.domains(ip, ip, now).is_empty());
    }
    #[test]
    fn bounded_and_expired_watermark() {
        let mut table = Table::default();
        let now = Instant::now();
        let ip = "192.0.2.1".parse().unwrap();
        let key = |id: usize| (ip, id.to_string(), false);
        let entry = |seq| Entry {
            seq,
            ips: vec![(ip, now + Duration::from_secs(1))],
        };
        for i in 1..=LIMIT {
            table.replace(key(i), entry(i as u64), now);
        }
        table.replace(key(0), entry(5000), now);
        assert!(!table.entries.contains_key(&key(0)));
        table.replace(
            key(1),
            Entry {
                seq: 4998,
                ips: vec![],
            },
            now,
        );
        assert!(table.entries[&key(1)].ips.is_empty());
        table.replace(key(0), entry(5001), now + Duration::from_secs(2));
        table.replace(key(1), entry(4997), now);
        assert_eq!(table.entries.len(), 1);
        // 4999 follows this key’s withdrawal (4998), irrespective of key 0.
        table.replace(key(1), entry(4999), now);
        assert_eq!(table.entries[&key(1)].seq, 4999);
        assert!(table.retired.len() <= LIMIT);
    }
}
