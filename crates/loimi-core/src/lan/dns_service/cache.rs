//! Whole-response cache for validated upstream exchanges. The exact request
//! except its transaction ID separates question case, flags and EDNS variants.
use super::{read_name, same_name, validate_query, write_name};
use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct DnsCache {
    capacity: usize,
    view: u64,
    entries: HashMap<Vec<u8>, Entry>,
    expiry: BTreeSet<(Instant, Vec<u8>)>,
}
#[derive(Debug)]
struct Entry {
    wire: Vec<u8>,
    name_end: usize,
    stored: Instant,
    expires: Instant,
    ttls: Vec<(usize, u32)>,
    stale_eligible: bool,
}
impl DnsCache {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            view: 0,
            entries: HashMap::new(),
            expiry: BTreeSet::new(),
        }
    }
    pub(super) fn select_view(&mut self, view: u64) -> bool {
        // A delayed query cannot evict a newer generation.
        if view < self.view {
            return false;
        }
        if self.view != view {
            self.entries.clear();
            self.expiry.clear();
            self.view = view;
        }
        true
    }
    pub(super) fn occupancy(&self, now: Instant) -> (usize, usize) {
        let expired = self
            .expiry
            .iter()
            .take_while(|(expires, _)| *expires <= now)
            .count();
        (self.entries.len() - expired, self.capacity)
    }
    pub(super) fn get(&mut self, query: &[u8], now: Instant) -> Option<(Vec<u8>, Instant)> {
        let key = query.get(2..)?;
        let entry = self.entries.get(key)?;
        if now >= entry.expires {
            if !entry.stale_eligible {
                self.remove(key);
            }
            return None;
        }
        let age = now.checked_duration_since(entry.stored)?.as_secs() as u32;
        let mut reply = entry.wire.clone();
        reply[..2].copy_from_slice(&query[..2]);
        for &(offset, ttl) in &entry.ttls {
            reply[offset..offset + 4].copy_from_slice(&(ttl - age).to_be_bytes());
        }
        // Preserve the fractional second omitted by wire TTL aging.
        Some((reply, entry.stored + Duration::from_secs(age.into())))
    }
    pub(super) fn stale(
        &mut self,
        query: &[u8],
        now: Instant,
        window: u32,
        ttl: u32,
    ) -> Option<Vec<u8>> {
        if window == 0 || ttl == 0 {
            return None;
        }
        let key = query.get(2..)?;
        let entry = self.entries.get(key)?;
        let elapsed = now.checked_duration_since(entry.expires)?;
        if !entry.stale_eligible || elapsed.as_secs() >= u64::from(window.min(86400)) {
            self.remove(key);
            return None;
        }
        // Only rewrite the returned copy. Recovery never resets the window.
        let mut reply = entry.wire.clone();
        reply[..2].copy_from_slice(&query[..2]);
        for &(offset, _) in &entry.ttls {
            reply[offset..offset + 4].copy_from_slice(&ttl.min(30).to_be_bytes());
        }
        Some(reply)
    }
    pub(super) fn invalidate(&mut self, query: &[u8]) {
        if let Some(key) = query.get(2..) {
            self.remove(key);
        }
    }
    fn remove(&mut self, key: &[u8]) {
        if let Some((key, entry)) = self.entries.remove_entry(key) {
            self.expiry.remove(&(entry.expires, key));
        }
    }
    #[cfg(test)]
    pub(super) fn insert(&mut self, query: &[u8], response: &[u8], now: Instant) -> bool {
        self.insert_limited(query, response, now, None)
    }
    #[cfg(test)]
    pub(super) fn insert_limited(
        &mut self,
        query: &[u8],
        response: &[u8],
        now: Instant,
        limit: Option<u32>,
    ) -> bool {
        self.observe(query, &mut response.to_vec(), now, limit)
    }
    pub(super) fn observe_response(
        &mut self,
        query: &[u8],
        reply: &mut [u8],
        now: Instant,
        limit: Option<u32>,
    ) {
        self.observe(query, reply, now, limit);
    }
    fn observe(
        &mut self,
        query: &[u8],
        response: &mut [u8],
        now: Instant,
        limit: Option<u32>,
    ) -> bool {
        let Some(entry) = parse(query, response, now, limit) else {
            return false;
        };
        if response[6..8] == [0, 0] {
            let (offset, ttl) = entry.ttls[0];
            response[offset..offset + 4].copy_from_slice(&ttl.to_be_bytes());
            // Validated questions are uncompressed IN. Include the root label
            // so a prefix cannot match a longer name; NODATA also includes QTYPE.
            let end = entry.name_end + if response[3] & 15 == 3 { 0 } else { 2 };
            let (entries, expiry) = (&mut self.entries, &mut self.expiry);
            entries.retain(|key, old| {
                if old.name_end == entry.name_end
                    && old.wire[12..end].eq_ignore_ascii_case(&query[12..end])
                {
                    expiry.remove(&(old.expires, key.clone()));
                    false
                } else {
                    true
                }
            });
        }
        if self.capacity == 0 || entry.expires == now {
            return false;
        }
        let key = &query[2..];
        self.remove(key);
        if self.entries.len() >= self.capacity
            && let Some((_, old)) = self.expiry.pop_first()
        {
            self.entries.remove(&old);
        }
        self.expiry.insert((entry.expires, key.to_vec()));
        self.entries.insert(key.to_vec(), entry);
        true
    }
}

fn word(data: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(pos..pos + 2)?.try_into().ok()?))
}
fn long(data: &[u8], pos: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(pos..pos + 4)?.try_into().ok()?))
}

// OPT carries flags instead of a TTL. Never share per-client options.
fn plain_opt(data: &[u8], pos: usize) -> bool {
    match word(data, 10) {
        Some(0) => pos == data.len(),
        Some(1) => {
            pos + 11 == data.len() && data[pos..pos + 3] == [0, 0, 41] && data[pos + 5..] == [0; 6]
        }
        _ => false,
    }
}

fn parse(q: &[u8], r: &[u8], stored: Instant, limit: Option<u32>) -> Option<Entry> {
    if q.len() > 512 || r.len() > 4096 || r.len() < 12 {
        return None;
    }
    let question = validate_query(q).ok()?;
    if question.class != 1
        || !matches!(question.record_type, 1 | 28 | 5 | 2 | 12 | 15 | 16 | 6)
        || q[2] != 1
        || q[3] & !0x20 != 0
        || q[6..10] != [0; 4]
    {
        return None;
    }
    let mut name = Vec::new();
    write_name(&mut name, &question.labels);
    let mut pos = 12 + name.len() + 4;
    if q.get(12..pos - 4)? != name
        || !plain_opt(q, pos)
        || q[..2] != r[..2]
        || r[2] & 0xfb != 0x81
        || r[3] & 0x70 != 0
        || r[4..6] != [0, 1]
        || r.get(12..pos)? != q.get(12..pos)?
        || r[10..12] > q[10..12]
    {
        return None;
    }
    let answers = word(r, 6)?;
    let authority = word(r, 8)?;
    let negative = answers == 0;
    match (negative, r[3] & 15, authority) {
        (true, 0 | 3, 1) | (false, 0, 0) => {}
        _ => return None,
    }
    // Pointers must refer to previous name boundaries, never mutable IDs or TTLs.
    let mut boundaries = vec![false; r.len()];
    let mut checked_name = |cursor: &mut usize| {
        let mut start = *cursor;
        let labels = read_name(r, cursor).ok()?;
        while start < *cursor {
            let size = r[start];
            if size >= 192 {
                let target = usize::from(word(r, start)? & 0x3fff);
                if !*boundaries.get(target)? {
                    return None;
                }
                boundaries[start] = true;
                break;
            }
            boundaries[start] = true;
            start += 1 + usize::from(size);
        }
        Some(labels)
    };
    let mut question_start = 12;
    checked_name(&mut question_start)?;
    let mut ttls = Vec::new();
    let mut expected = question.labels;
    let mut terminal = false;
    for _ in 0..answers.max(1) {
        let owner = checked_name(&mut pos)?;
        let kind = word(r, pos)?;
        if word(r, pos + 2)? != 1 {
            return None;
        }
        let offset = pos + 4;
        let mut ttl = long(r, offset)?;
        let len = usize::from(word(r, pos + 8)?);
        pos += 10;
        let end = pos + len;
        r.get(pos..end)?;
        if negative {
            let suffix = expected.get(expected.len().checked_sub(owner.len())?..)?;
            if kind != 6 || !same_name(&owner, suffix) {
                return None;
            }
        } else {
            if !same_name(&owner, &expected) {
                return None;
            }
            if kind == question.record_type {
                terminal = true;
            } else if kind != 5 || terminal {
                return None;
            }
        }
        match kind {
            1 if len == 4 => pos = end,
            28 if len == 16 => pos = end,
            2 | 5 | 12 | 15 => {
                if kind == 15 {
                    pos += 2;
                }
                let target = checked_name(&mut pos)?;
                if kind == 5 {
                    expected = target;
                }
            }
            16 if len > 0 => {
                while pos < end {
                    pos += 1 + usize::from(r[pos]);
                }
            }
            6 => {
                checked_name(&mut pos)?;
                checked_name(&mut pos)?;
                pos += 20;
                // RFC 2308: cap the returned negative SOA TTL as well as retention.
                if negative {
                    ttl = ttl.min(long(r, pos - 4)?);
                }
            }
            _ => return None,
        }
        if pos != end || (!negative && ttl == 0) || ttl > i32::MAX as u32 {
            return None;
        }
        ttls.push((offset, ttl));
    }
    if (!negative && !terminal) || !plain_opt(r, pos) {
        return None;
    }
    let mut stale_eligible = !negative && matches!(question.record_type, 1 | 28);
    if stale_eligible && let Some(limit) = limit {
        if limit == 0 {
            return None;
        }
        for (_, ttl) in &mut ttls {
            if *ttl > limit {
                *ttl = limit;
                stale_eligible = false;
            }
        }
    }
    let lifetime = ttls.iter().map(|x| x.1).min()?;
    Some(Entry {
        wire: r.to_vec(),
        name_end: 12 + name.len(),
        stale_eligible,
        stored,
        expires: stored.checked_add(Duration::from_secs(lifetime.into()))?,
        ttls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Vec<u8>, Vec<u8>) {
        let q = vec![1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 97, 0, 0, 1, 0, 1];
        let mut r = q.clone();
        r[2] = 0x81;
        r[3] = 128;
        r[7] = 1;
        r.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 192, 0, 2, 1]);
        (q, r)
    }
    #[test]
    fn timeout_then_hit_counts_only_one_upstream_attempt() {
        use super::super::{DnsService, DnsTransport, zone};
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let server = DnsService {
            projection: None,
            learned_devices: Default::default(),
            validator: None,
            tls: Default::default(),
            responses: Vec::new(),
            max_reply_ttl: Some(0),
            fixed_ttl: Vec::new(),
            stale_if_timeout: 0,
            routes: Default::default(),
            zones: zone::Zones::new(&[]).unwrap(),
            cache: std::sync::Mutex::new(DnsCache::new(2)),
            listen: "127.0.0.1:0".parse().unwrap(),
            upstreams: vec![silent.local_addr().unwrap()],
            timeout: Duration::from_millis(30),
            counters: Default::default(),
        };
        let (q, r) = pair();
        assert_eq!(
            server.forward(DnsTransport::Udp, &q).unwrap().outcome,
            "servfail"
        );
        assert!(server.cache.lock().unwrap().insert(&q, &r, Instant::now()));
        let hit = server.forward(DnsTransport::Tcp, &q).unwrap();
        assert_eq!(hit.outcome, "cached");
        assert_eq!(hit.reply[q.len() + 6..q.len() + 10], [0; 4]);
        let stats = server.counters();
        assert_eq!((stats.cache_entries, stats.cache_capacity), (1, 2));
        assert_eq!((stats.cache_hits, stats.cache_misses), (1, 1));
        assert_eq!((stats.upstream_attempts, stats.upstream_failures), (1, 1));
        assert_eq!((stats.timeout, stats.servfail, stats.forwarded), (1, 1, 0));
    }
    #[test]
    fn late_lookup_preserves_new_view_and_original_expiry() {
        let (q, mut r) = pair();
        r[25..29].copy_from_slice(&2u32.to_be_bytes());
        let now = Instant::now();
        let mut cache = DnsCache::new(1);
        assert!(cache.select_view(1));
        assert!(cache.select_view(2));
        assert!(cache.insert(&q, &r, now));
        assert!(!cache.select_view(1));
        assert!(cache.select_view(2));
        for millis in [900, 1900] {
            let (hit, base) = cache.get(&q, now + Duration::from_millis(millis)).unwrap();
            assert_eq!(
                base + Duration::from_secs(long(&hit, 25).unwrap().into()),
                now + Duration::from_secs(2)
            );
        }
        assert!(cache.get(&q, now + Duration::from_secs(2)).is_none());
    }
    #[test]
    fn ages_every_record_and_restores_client_id() {
        let (mut q, mut r) = pair();
        let now = Instant::now();
        let mut cache = DnsCache::new(1);
        r[7] = 2;
        r.extend_from_within(19..);
        r[44] = 8;
        r[50] = 2;
        assert!(cache.insert(&q, &r, now));
        q[0] = 9;
        let (hit, _) = cache.get(&q, now + Duration::from_secs(5)).unwrap();
        assert_eq!(&hit[..2], &q[..2]);
        assert_eq!(long(&hit, 25), Some(25));
        assert_eq!(long(&hit, 41), Some(3));
        assert!(cache.get(&q, now + Duration::from_secs(8)).is_none());
        let expired = now + Duration::from_secs(8);
        assert!(cache.stale(&q, now, 60, 30).is_none());
        assert!(cache.stale(&q, expired, 0, 30).is_none());
        assert!(cache.stale(&q, expired, 60, 0).is_none());
        let reply = cache.stale(&q, expired, 60, 7).unwrap();
        assert_eq!(&reply[..2], &q[..2]);
        assert_eq!(long(&reply, 25), Some(7));
        assert_eq!(long(&reply, 41), Some(7));
        let end = expired + Duration::from_secs(60);
        assert!(
            cache
                .stale(&q, end - Duration::from_nanos(1), 60, 30)
                .is_some()
        );
        assert!(cache.stale(&q, end, 60, 30).is_none());
        assert!(cache.expiry.is_empty());
    }
    #[test]
    fn limited_addresses_age_and_cannot_be_revived() {
        let (q, mut r) = pair();
        r[7] = 2;
        r.extend_from_within(19..);
        r[44] = 8;
        r[50] = 2;
        let now = Instant::now();
        let mut cache = DnsCache::new(1);
        assert!(!cache.insert_limited(&q, &r, now, Some(0)));
        for limit in [7, 12] {
            assert!(cache.insert_limited(&q, &r, now, Some(limit)));
            let hit = cache.get(&q, now + Duration::from_secs(2)).unwrap().0;
            assert_eq!(long(&hit, 25), Some(limit - 2));
            assert_eq!(long(&hit, 41), Some(limit.min(8) - 2));
            let expiry = now + Duration::from_secs(limit.min(8).into());
            assert_eq!(cache.occupancy(expiry), (0, 1));
            assert!(cache.stale(&q, expiry, 60, 1).is_none());
        }
    }
    #[test]
    fn stale_aaaa_respects_view_and_invalidation() {
        let (mut q, mut r) = pair();
        q[16] = 28;
        r[16] = 28;
        r[22] = 28;
        r[30] = 16;
        r.extend([0; 12]);
        let now = Instant::now();
        let expired = now + Duration::from_secs(30);
        let mut cache = DnsCache::new(1);
        assert!(cache.insert_limited(&q, &r, now, Some(7)));
        assert!(cache.get(&q, now + Duration::from_secs(7)).is_none());
        assert!(cache.insert_limited(&q, &r, now, Some(31)));
        assert_eq!(
            long(&cache.stale(&q, expired, 60, 90).unwrap(), 25),
            Some(30)
        );
        cache.invalidate(&q);
        assert!(cache.stale(&q, expired, 60, 30).is_none());
        assert!(cache.insert(&q, &r, now));
        assert!(cache.select_view(1));
        assert!(cache.stale(&q, expired, 60, 30).is_none());
    }
    #[test]
    fn both_negative_codes_require_soa_and_age_minimum() {
        let (q, mut r) = pair();
        let now = Instant::now();
        r.truncate(19);
        r[7] = 0;
        for code in [0, 3] {
            let mut cache = DnsCache::new(1);
            let mut reply = r.clone();
            reply[3] |= code;
            assert!(!cache.insert(&q, &reply, now));
            reply[9] = 1;
            reply.extend([192, 12, 0, 6, 0, 1, 0, 0, 0, 30, 0, 22]);
            reply.extend([0; 21]);
            reply.push(7);
            for (idx, value) in [(2, 0x83), (3, 130), (3, 144), (22, 46)] {
                let mut bad = reply.clone();
                bad[idx] = value;
                let original = bad.clone();
                cache.observe_response(&q, &mut bad, now, None);
                assert_eq!(bad, original);
            }
            let mut cd = q.clone();
            cd[3] = 16;
            let mut protected = reply.clone();
            cache.observe_response(&cd, &mut protected, now, None);
            assert_eq!(protected, reply);
            let mut dnssec = q.clone();
            dnssec[11] = 1;
            dnssec.extend([0, 0, 41, 4, 208, 0, 0, 128, 0, 0, 0]);
            cache.observe_response(&dnssec, &mut protected, now, None);
            assert_eq!(protected, reply);
            cache.observe_response(&q, &mut reply, now, Some(0));
            assert_eq!(long(&reply, 25), Some(7));
            assert_eq!(
                long(&cache.get(&q, now + Duration::from_secs(2)).unwrap().0, 25),
                Some(5)
            );
            assert!(
                cache
                    .stale(&q, now + Duration::from_secs(7), 60, 30)
                    .is_none()
            );
            assert!(cache.get(&q, now + Duration::from_secs(7)).is_none());
        }
    }
    #[test]
    fn negative_clears_only_conflicting_addresses() {
        let now = Instant::now();
        let expired = now + Duration::from_secs(30);
        for code in [0, 3] {
            let mut cache = DnsCache::new(5);
            let (q, r) = pair();
            let mut child = q.clone();
            child.splice(12..12, [1, 98]);
            let mut child_r = r.clone();
            child_r.splice(12..12, [1, 98]);
            assert!(cache.insert(&child, &child_r, now));
            assert!(cache.insert(&q, &r, now));
            let (mut v6, mut rr) = pair();
            v6[16] = 28;
            rr[16] = 28;
            rr[22] = 28;
            rr[30] = 16;
            rr.extend([0; 12]);
            assert!(cache.insert(&v6, &rr, now));
            let mut query = q.clone();
            query[13] = 65;
            query[3] = 32;
            let mut reply = query.clone();
            reply[2] = 0x81;
            reply[3] = 128 | code;
            reply[9] = 1;
            reply.extend([192, 12, 0, 6, 0, 1, 0, 0, 0, 30, 0, 22]);
            reply.extend([0; 22]);
            cache.observe_response(&query, &mut reply, expired, None);
            assert!(cache.stale(&q, expired, 60, 5).is_none());
            assert_eq!(cache.stale(&v6, expired, 60, 5).is_some(), code == 0);
            assert!(cache.stale(&child, expired, 60, 5).is_some());
            assert_eq!(long(&reply, 25), Some(0));
            assert_eq!(cache.expiry.len(), 1 + usize::from(code == 0));
        }
    }
    #[test]
    fn rejects_unsafe_and_incomplete_exchanges() {
        let (q, r) = pair();
        let now = Instant::now();
        let mut cache = DnsCache::new(1);
        for i in 0..r.len() {
            assert!(!cache.insert(&q, &r[..i], now));
        }
        for (index, value) in [
            (0, 2),
            (2, 0x83),
            (3, 130),
            (13, 98),
            (20, 19),
            (22, 46), // RRSIG
            (28, 0),
            (30, 3),
        ] {
            let mut bad = r.clone();
            bad[index] = value;
            assert!(!cache.insert(&q, &bad, now));
        }
    }
    #[test]
    fn edns_options_and_mutable_pointer_targets_are_excluded() {
        let (mut q, mut r) = pair();
        let now = Instant::now();
        let mut cache = DnsCache::new(2);
        q[0] = 1;
        q[1] = 97;
        r[..2].copy_from_slice(&q[..2]);
        for packet in [&mut q, &mut r] {
            packet[11] = 1;
            packet.extend([0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0]);
        }
        assert!(cache.insert(&q, &r, now));
        q[26] = 0x80; // DO
        assert!(!cache.insert(&q, &r, now));
        q[26] = 0;
        r[20] = 0;
        assert!(!cache.insert(&q, &r, now));
        r[20] = 12;
        *r.last_mut().unwrap() = 4;
        r.extend([0, 12, 0, 0]);
        assert!(!cache.insert(&q, &r, now));
    }
    #[test]
    fn capacity_bounds_both_indexes() {
        let (mut q, mut r) = pair();
        let now = Instant::now();
        let mut cache = DnsCache::new(1);
        assert!(!DnsCache::new(0).insert(&q, &r, now));
        let first = q.clone();
        for i in 1..10 {
            q[13] = i;
            r[13] = i;
            assert!(cache.insert(&q, &r, now));
        }
        assert!(cache.get(&first, now).is_none());
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.expiry.len(), 1);
        assert_eq!(cache.occupancy(now), (1, 1));
        assert_eq!(cache.occupancy(cache.expiry.first().unwrap().0), (0, 1));
    }
}
