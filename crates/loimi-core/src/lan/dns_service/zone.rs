//! Local primary zones. Compile once, preserving label boundaries even for binary queries.
use super::write_name;
use crate::Error;
use crate::config::{DnsRecord, DnsZone};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

type Name = Vec<Vec<u8>>;
#[path = "leases.rs"]
mod leases;
#[path = "transfer.rs"]
mod transfer;
#[derive(Default, Clone)]
pub(crate) struct Zones(HashMap<Name, Views>, Option<leases::Registration>);

#[derive(Default, Clone)]
struct Views {
    default: Option<Zone>,
    restricted: Vec<(Vec<Prefix>, Zone)>,
}
/// A restricted child matched the name, but the peer has no view and the
/// child has no default view. This is a named gap: the LAN forwarder may fall
/// back to its local recursive path and report it, while management resolution
/// and zone transfers keep the explicit refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NoView;
/// Outcome of a peer-aware authoritative lookup.
pub(super) enum ZoneAnswer {
    /// The zone answered, including its explicit REFUSED for malformed classes.
    Reply(Vec<u8>),
    /// A restricted child shadows the name, but no view applies to this peer.
    /// The caller may recurse; it must never fall through to the parent view.
    NoView,
}
impl ZoneAnswer {
    /// The reply bytes of an answered lookup. A no-view outcome has none; it is
    /// a gap the caller decides how to resolve.
    #[cfg(test)]
    fn reply(self) -> Vec<u8> {
        match self {
            Self::Reply(reply) => reply,
            Self::NoView => panic!("no-view outcome has no reply"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Prefix {
    start: IpAddr,
    end: IpAddr,
    bits: u8,
}
impl Prefix {
    fn parse(text: &str) -> Result<Self, Error> {
        let bad = || invalid("Expected DNS client network CIDR");
        let (ip, bits) = text.split_once('/').ok_or_else(bad)?;
        let start = ip.parse().map_err(|_| bad())?;
        let bits = bits.parse::<u8>().map_err(|_| bad())?;
        let end = match start {
            IpAddr::V4(a) if bits <= 32 => {
                IpAddr::V4((a.to_bits() | u32::MAX.checked_shr(bits.into()).unwrap_or(0)).into())
            }
            IpAddr::V6(a) if bits <= 128 => {
                IpAddr::V6((a.to_bits() | u128::MAX.checked_shr(bits.into()).unwrap_or(0)).into())
            }
            _ => return Err(bad()),
        };
        let aligned = match start {
            IpAddr::V4(a) => a.to_bits().trailing_zeros() >= 32 - u32::from(bits),
            IpAddr::V6(a) => a.to_bits().trailing_zeros() >= 128 - u32::from(bits),
        };
        if !aligned {
            return Err(bad());
        }
        Ok(Self { start, end, bits })
    }
}
impl Views {
    fn select(&self, peer: Option<IpAddr>) -> Option<&Zone> {
        peer.and_then(|ip| {
            self.restricted
                .iter()
                .filter_map(|(nets, zone)| {
                    nets.iter()
                        .filter(|n| (n.start..=n.end).contains(&ip))
                        .map(|n| (n.bits, zone))
                        .max_by_key(|v| v.0)
                })
                .max_by_key(|v| v.0)
                .map(|(_, z)| z)
        })
        .or(self.default.as_ref())
    }
}
#[derive(Debug, Default, Clone)]
struct Zone {
    allow_transfer: Vec<std::net::IpAddr>,
    reserved: std::collections::HashSet<Name>,
    nodes: HashMap<Name, Vec<Record>>,
    soa: Vec<u8>,
}
#[derive(Debug, Clone)]
struct Record {
    kind: u16,
    wire: Vec<u8>,
    alias: Option<Name>,
}

fn invalid(message: &str) -> Error {
    Error::new("dns_zone", message)
}
fn name(s: &str) -> Result<Name, Error> {
    let text = s.strip_suffix('.').unwrap_or(s);
    if text.len() > 253
        || text.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return Err(invalid(&format!("Invalid DNS name {s:?}")));
    }
    Ok(text
        .split('.')
        .map(|s| s.as_bytes().to_ascii_lowercase())
        .collect())
}

fn encode(owner: &Name, kind: u16, ttl: u32, data: &[u8]) -> Vec<u8> {
    let mut wire = Vec::new();
    write_name(&mut wire, owner);
    wire.extend(kind.to_be_bytes());
    wire.extend(1u16.to_be_bytes());
    wire.extend(ttl.to_be_bytes());
    wire.extend((data.len() as u16).to_be_bytes());
    wire.extend(data);
    wire
}

impl DnsRecord {
    fn compile(&self, owner: &Name, ttl: u32) -> Result<Record, Error> {
        let mut data = Vec::new();
        let mut alias = None;
        let value = self.value.as_str();
        let bad = || {
            invalid(&format!(
                "Invalid {} record at {}",
                self.record_type, self.name
            ))
        };
        let kind = match self.record_type.to_ascii_uppercase().as_str() {
            "A" => {
                data.extend(value.parse::<Ipv4Addr>().map_err(|_| bad())?.octets());
                1
            }
            "AAAA" => {
                data.extend(value.parse::<Ipv6Addr>().map_err(|_| bad())?.octets());
                28
            }
            "NS" => {
                write_name(&mut data, &name(value)?);
                2
            }
            "PTR" => {
                write_name(&mut data, &name(value)?);
                12
            }
            "CNAME" => {
                let target = name(value)?;
                write_name(&mut data, &target);
                alias = Some(target);
                5
            }
            "MX" => {
                let mut fields = value.split_ascii_whitespace();
                let preference = fields
                    .next()
                    .and_then(|n| n.parse::<u16>().ok())
                    .ok_or_else(bad)?;
                data.extend(preference.to_be_bytes());
                write_name(&mut data, &name(fields.next().ok_or_else(bad)?)?);
                if fields.next().is_some() {
                    return Err(bad());
                }
                15
            }
            "SRV" => {
                let mut fields = value.split_ascii_whitespace();
                for _ in 0..3 {
                    let field = fields.next().ok_or_else(bad)?;
                    if !field.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(bad());
                    }
                    data.extend(field.parse::<u16>().map_err(|_| bad())?.to_be_bytes());
                }
                match fields.next().ok_or_else(bad)? {
                    "." => data.push(0),
                    target => write_name(&mut data, &name(target)?),
                }
                if fields.next().is_some() {
                    return Err(bad());
                }
                33
            }
            "TXT" if value.len() <= u8::MAX as usize => {
                data.push(value.len() as u8);
                data.extend(value.as_bytes());
                16
            }
            _ => return Err(bad()),
        };
        Ok(Record {
            kind,
            wire: encode(owner, kind, ttl, &data),
            alias,
        })
    }
}

impl Zone {
    fn compile(config: &DnsZone, apex: &Name) -> Result<Self, Error> {
        let ttl = config.ttl;
        if ttl > i32::MAX as u32 {
            return Err(invalid("DNS TTL exceeds 31 bits"));
        }
        let mut zone = Self {
            allow_transfer: config.allow_transfer.clone(),
            ..Self::default()
        };
        let mut primary = None;
        for rr in &config.records {
            let owner = if rr.name == "@" {
                apex.clone()
            } else if rr.name.ends_with('.') {
                name(&rr.name)?
            } else {
                name(&format!("{}.{}", rr.name, config.name))?
            };
            if !owner.ends_with(apex) {
                return Err(invalid("DNS owner outside zone"));
            }
            // Empty non-terminals exist and must return NODATA.
            for i in 1..owner.len() - apex.len() {
                zone.nodes.entry(owner[i..].to_vec()).or_default();
            }
            let record = rr.compile(&owner, ttl)?;
            // Reserve configured targets, except the SRV unavailable marker.
            if matches!(record.kind, 2 | 5 | 12 | 15 | 33)
                && let Some(target) = rr.value.split_ascii_whitespace().next_back()
                && target != "."
            {
                zone.reserved.insert(name(target)?);
            }
            if record.kind == 2 {
                if owner != *apex {
                    return Err(invalid("NS requires zone apex"));
                }
                primary.get_or_insert(name(&rr.value)?);
            }
            let set = zone.nodes.entry(owner.clone()).or_default();
            if (record.kind == 5 && (owner == *apex || !set.is_empty()))
                || set.iter().any(|r| r.kind == 5 || r.wire == record.wire)
            {
                return Err(invalid("Duplicate record or conflicting CNAME"));
            }
            set.push(record);
        }
        let set = zone.nodes.entry(apex.clone()).or_default();
        let mut data = Vec::new();
        if let Some(ns) = primary {
            write_name(&mut data, &ns)
        } else {
            write_name(&mut data, &name(&format!("ns.{}", config.name))?);
            set.push(Record {
                kind: 2,
                wire: encode(apex, 2, ttl, &data),
                alias: None,
            });
        }
        write_name(&mut data, &name(&format!("hostmaster.{}", config.name))?);
        for v in [config.serial, 3600, 600, 604800, ttl] {
            data.extend(v.to_be_bytes());
        }
        zone.soa = encode(apex, 6, ttl, &data);
        set.push(Record {
            kind: 6,
            wire: zone.soa.clone(),
            alias: None,
        });
        Ok(zone)
    }
}

impl Zones {
    pub(crate) fn new(config: &[DnsZone]) -> Result<Self, Error> {
        let mut zones = Self::default();
        let mut peers = std::collections::HashSet::from([None]);
        for z in config {
            let apex = name(&z.name)?;
            let zone = Zone::compile(z, &apex)?;
            let views = zones.0.entry(apex).or_default();
            if let Some(clients) = &z.clients {
                if clients.is_empty() {
                    return Err(invalid("Empty DNS clients"));
                }
                let mut nets = Vec::new();
                for client in clients {
                    let n = Prefix::parse(client)?;
                    if nets.contains(&n) || views.restricted.iter().any(|(ns, _)| ns.contains(&n)) {
                        return Err(invalid("Duplicate DNS client network"));
                    }
                    // CNAME chains can change only at network boundaries.
                    peers.insert(Some(n.start));
                    peers.insert(match n.end {
                        IpAddr::V4(a) => a.to_bits().checked_add(1).map(|x| IpAddr::V4(x.into())),
                        IpAddr::V6(a) => a.to_bits().checked_add(1).map(|x| IpAddr::V6(x.into())),
                    });
                    nets.push(n);
                }
                views.restricted.push((nets, zone));
            } else if views.default.replace(zone).is_some() {
                return Err(invalid("Duplicate DNS zone"));
            }
        }
        for peer in peers {
            for zone in zones.0.values().filter_map(|v| v.select(peer)) {
                for records in zone.nodes.values() {
                    let mut alias = records.first().and_then(|r| r.alias.as_ref());
                    let mut depth = 0;
                    while let Some(target) = alias {
                        depth += 1;
                        if depth > 16 {
                            return Err(invalid("CNAME cycle or chain exceeds 16 links"));
                        }
                        alias = zones
                            .lookup(target, peer)
                            .ok()
                            .flatten()
                            .and_then(|z| z.nodes.get(target))
                            .and_then(|rs| rs.first())
                            .and_then(|r| r.alias.as_ref());
                    }
                }
            }
        }
        Ok(zones)
    }
    // A restricted child shadows its parent even when no view matches.
    fn lookup(&self, owner: &Name, peer: Option<IpAddr>) -> Result<Option<&Zone>, NoView> {
        if let Some(v) = (0..owner.len()).find_map(|i| self.0.get(&owner[i..])) {
            return v.select(peer).map(Some).ok_or(NoView);
        }
        Ok(self.1.as_ref().and_then(|r| r.authority(owner)))
    }
    pub(crate) fn answer(&self, query: &[u8]) -> Option<Vec<u8>> {
        match self.answer_from(None, query)? {
            ZoneAnswer::Reply(reply) => Some(reply),
            // Management resolution has no recursion fallback for a shadowed
            // name: it keeps the explicit refusal instead of consulting a
            // parent view or an upstream.
            ZoneAnswer::NoView => {
                let question = super::first_question(query)?;
                Some(super::DnsService::local_reply(
                    query,
                    5,
                    Some(&question),
                    "zone",
                ))
            }
        }
    }
    pub(super) fn answer_from(&self, peer: Option<IpAddr>, query: &[u8]) -> Option<ZoneAnswer> {
        if self.0.is_empty() && self.1.is_none() {
            return None;
        }
        let question = super::first_question(query)?;
        let owner: Name = question
            .labels
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let mut current = &owner;
        let reply = |code| super::DnsService::local_reply(query, code, Some(&question), "zone");
        let mut zone = match self.lookup(&owner, peer) {
            Ok(zone) => zone?,
            Err(NoView) => return Some(ZoneAnswer::NoView),
        };
        if !matches!(question.class, 1 | 255) {
            return Some(ZoneAnswer::Reply(reply(5)));
        }
        let mut out = reply(0);
        out[2] |= 4; // AA
        let opt = out.split_off(out.len() - usize::from(out[11]) * super::OPT_RECORD_LEN);
        let mut count = 0u16;
        loop {
            let fixed = zone.nodes.get(current);
            let dynamic = if fixed.is_none() {
                self.1
                    .as_ref()
                    .and_then(|leases| leases.record(self, current, peer))
            } else {
                None
            };
            let records = fixed
                .map(Vec::as_slice)
                .or_else(|| dynamic.as_ref().map(std::slice::from_ref));
            let before = count;
            for r in records.into_iter().flatten().filter(|r| {
                r.kind == question.record_type || question.record_type == 255 || r.kind == 5
            }) {
                if out.len() + r.wire.len() + opt.len() > u16::MAX as usize {
                    return Some(ZoneAnswer::Reply(reply(2)));
                }
                out.extend(&r.wire);
                count += 1;
            }
            if count == before {
                if records.is_none() {
                    out[3] |= 3
                }
                out[9] = 1;
                out.extend(&zone.soa);
                break;
            }
            if matches!(question.record_type, 5 | 255) {
                break;
            }
            let Some(target) = fixed
                .and_then(|rs| rs.first())
                .and_then(|r| r.alias.as_ref())
            else {
                break;
            };
            let next = match self.lookup(target, peer) {
                Ok(Some(z)) => z,
                Ok(None) => break,
                // The alias target is shadowed by a restricted view this peer
                // has no view for. Keep the explicit refusal: recursing the
                // original query would resolve the shadowed target upstream.
                Err(NoView) => return Some(ZoneAnswer::Reply(reply(5))),
            };
            current = target;
            zone = next;
        }
        out[6..8].copy_from_slice(&count.to_be_bytes());
        out.extend(opt);
        Some(ZoneAnswer::Reply(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(rows: &[(&str, &str, &str)]) -> DnsZone {
        DnsZone {
            clients: None,
            allow_transfer: vec![],
            name: "home.arpa".into(),
            ttl: 60,
            serial: 42,
            records: rows
                .iter()
                .map(|&(n, t, v)| DnsRecord {
                    name: n.into(),
                    record_type: t.into(),
                    value: v.into(),
                })
                .collect(),
        }
    }
    fn query(n: &str, t: u16) -> Vec<u8> {
        let mut q = vec![1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        write_name(&mut q, &name(n).unwrap());
        q.extend(t.to_be_bytes());
        q.extend([0, 1]);
        q
    }
    #[test]
    fn axfr_limits_peer_apex_and_frame_size() {
        let peer = "192.0.2.1".parse().unwrap();
        let q = query("home.arpa", 252);
        let mut cfg = config(&[]);
        let mut output = Vec::new();
        assert!(
            !Zones::new(&[cfg.clone()])
                .unwrap()
                .transfer(peer, &q, &mut output)
                .unwrap()
        );
        cfg.allow_transfer.push(peer);
        for i in 0..300 {
            cfg.records.push(DnsRecord {
                name: format!("host{i}"),
                record_type: "TXT".into(),
                value: "a".repeat(255),
            });
        }
        let zones = Zones::new(&[cfg]).unwrap();
        assert!(
            !zones
                .transfer(peer, &query("host1.home.arpa", 252), &mut output)
                .unwrap()
        );
        assert!(
            !zones
                .transfer("192.0.2.2".parse().unwrap(), &q, &mut output)
                .unwrap()
        );
        assert!(output.is_empty());
        assert!(zones.transfer(peer, &q, &mut output).unwrap());
        let soa = &zones.0[&name("home.arpa").unwrap()]
            .default
            .as_ref()
            .unwrap()
            .soa;
        let mut input = output.as_slice();
        let mut count = 0;
        let mut frames = 0;
        while let Some(packet) = super::super::read_tcp_message(&mut input).unwrap() {
            assert_eq!(&packet[..3], &[1, 2, 0x85]);
            if frames == 0 {
                assert!(packet[q.len()..].starts_with(soa));
            }
            if input.is_empty() {
                assert!(packet.ends_with(soa));
            }
            count += u16::from_be_bytes([packet[6], packet[7]]);
            frames += 1;
        }
        assert!(frames > 1);
        assert_eq!(count, 303);
    }
    #[test]
    fn lease_authority_tracks_changes() {
        use std::sync::{Arc, Mutex};
        let ip = |n| Ipv4Addr::new(192, 168, 1, n);
        let rows = Arc::new(Mutex::new(vec![
            ("pc".to_string(), ip(10), 60),
            ("router".to_string(), ip(12), 60),
            ("phone".to_string(), ip(13), 60),
        ]));
        let source = rows.clone();
        let mut zones = Zones::new(&[config(&[
            ("router", "A", "192.168.1.1"),
            ("_sip._tcp", "SRV", "0 0 5060 phone.home.arpa."),
        ])])
        .unwrap();
        zones
            .register(
                "home.arpa",
                ip(0)..=ip(255),
                Arc::new(move || source.lock().unwrap().clone()),
            )
            .unwrap();
        let answer = |n, t| zones.answer(&query(n, t)).unwrap();
        let ptr = "10.1.168.192.in-addr.arpa";
        assert!(answer("PC.home.arpa", 1).ends_with(&ip(10).octets()));
        assert!(answer(ptr, 12).ends_with(b"\x02pc\x04home\x04arpa\0"));
        assert_eq!(answer("pc.home.arpa", 28)[7], 0);
        assert!(answer("router.home.arpa", 1).ends_with(&ip(1).octets()));
        assert_eq!(answer("12.1.168.192.in-addr.arpa", 12)[3] & 15, 3);
        assert_eq!(answer("phone.home.arpa", 1)[3] & 15, 3);
        assert_eq!(answer("13.1.168.192.in-addr.arpa", 12)[3] & 15, 3);
        assert!(
            zones
                .answer(&query("10.2.168.192.in-addr.arpa", 12))
                .is_none()
        );
        rows.lock().unwrap().push(("pc".into(), ip(11), 60));
        for _ in 0..2 {
            for (n, t) in [("pc.home.arpa", 1), (ptr, 12)] {
                let a = answer(n, t);
                assert_eq!(a[2] & 4, 4);
                assert_eq!(a[3] & 15, 3);
                assert_eq!(a[9], 1);
            }
            rows.lock().unwrap().clear();
        }
    }
    #[test]
    fn authoritative_types() {
        let zones = Zones::new(&[config(&[
            ("host", "A", "192.0.2.1"),
            ("host", "AAAA", "::1"),
            ("alias", "CNAME", "host.home.arpa"),
            ("@", "TXT", "text"),
            ("@", "MX", "10 host.home.arpa"),
            ("1", "PTR", "host.home.arpa"),
        ])])
        .unwrap();
        for (n, t) in [
            ("host", 1),
            ("host", 28),
            ("alias", 5),
            ("@", 16),
            ("@", 15),
            ("1", 12),
            ("@", 2),
            ("@", 6),
        ] {
            let n = if n == "@" {
                "home.arpa".into()
            } else {
                format!("{n}.home.arpa")
            };
            let q = query(&n, t);
            let out = zones.answer(&q).unwrap();
            assert_eq!(out[2], 0x85);
            assert_eq!(out[7], 1);
            assert_eq!(&out[q.len() + n.len() + 2..][..2], &t.to_be_bytes())
        }
        let out = zones.answer(&query("alias.home.arpa", 1)).unwrap();
        assert_eq!(out[7], 2);
        assert!(out.ends_with(&[192, 0, 2, 1]));
    }
    #[test]
    fn authoritative_srv() {
        let zones = Zones::new(&[config(&[
            ("_sip._tcp", "SRV", "10 256 5060 Host.example"),
            ("_sip._udp", "srv", "0 0 0 ."),
        ])])
        .unwrap();
        let out = zones.answer(&query("_sip._tcp.home.arpa", 33)).unwrap();
        assert_eq!(out[2], 0x85);
        assert_eq!(out[7], 1);
        assert!(out.ends_with(b"\x00\x0a\x01\x00\x13\xc4\x04host\x07example\x00"));
        let out = zones.answer(&query("_sip._udp.home.arpa", 33)).unwrap();
        assert!(out.ends_with(&[0, 7, 0, 0, 0, 0, 0, 0, 0]));
    }
    #[test]
    fn rejects_invalid_srv() {
        for value in [
            "65536 0 0 .",
            "0 -1 0 .",
            "0 0 65536 .",
            "0 0 0",
            "0 0 0 bad..name",
            "0 0 0 . extra",
        ] {
            assert!(Zones::new(&[config(&[("_sip._tcp", "SRV", value)])]).is_err());
        }
    }
    #[test]
    fn negatives_have_soa() {
        let zones = Zones::new(&[config(&[("host.sub", "A", "192.0.2.1")])]).unwrap();
        for (n, code) in [("missing", 3), ("host.sub", 0), ("sub", 0)] {
            let mut q = query(&format!("{n}.home.arpa"), 28);
            q[13] = q[13].to_ascii_uppercase();
            let out = zones.answer(&q).unwrap();
            assert_eq!(out[3] & 15, code);
            assert_eq!(&out[6..10], &[0, 0, 0, 1]);
            assert_eq!(&out[q.len() + 11..][..2], &6u16.to_be_bytes());
        }
        assert!(zones.answer(&query("otherhome.arpa", 1)).is_none());
    }
    #[test]
    fn client_views() {
        let peer: IpAddr = "10.14.0.5".parse().unwrap();
        let mut default = config(&[("host", "A", "192.0.2.1")]);
        default.allow_transfer.push(peer);
        let mut network = config(&[("host", "A", "192.0.2.2")]);
        network.clients = Some(vec!["10.14.0.0/24".into(), "2001:db8::/32".into()]);
        let mut exact = config(&[("host", "A", "192.0.2.3")]);
        exact.clients = Some(vec!["10.14.0.5/32".into()]);
        let views = Zones::new(&[exact.clone(), default, network.clone()]).unwrap();
        let q = query("host.home.arpa", 1);
        for (ip, last) in [
            (Some(peer), 3),
            (Some("10.14.0.4".parse().unwrap()), 2),
            (Some("2001:db8::1".parse().unwrap()), 2),
            (None, 1),
        ] {
            assert!(
                views
                    .answer_from(ip, &q)
                    .unwrap()
                    .reply()
                    .ends_with(&[192, 0, 2, last])
            );
        }
        assert!(
            !views
                .transfer(peer, &query("home.arpa", 252), &mut Vec::new())
                .unwrap()
        );
        let restricted = Zones::new(&[network.clone()]).unwrap();
        assert_eq!(restricted.answer(&q).unwrap()[3] & 15, 5);
        // The same unmatched peer through the peer-aware path is a named gap,
        // not a refusal, so the LAN forwarder can recurse and report it.
        let outsider: IpAddr = "10.15.0.1".parse().unwrap();
        assert!(matches!(
            restricted.answer_from(Some(outsider), &q),
            Some(ZoneAnswer::NoView)
        ));
        // A matching view still answers, and a client-only default still serves
        // peers outside every restricted suffix.
        let mut default_only = config(&[("host", "A", "192.0.2.1")]);
        default_only.name = "public.test".into();
        let both = Zones::new(&[network.clone(), default_only]).unwrap();
        assert!(
            both.answer_from(Some(peer), &query("host.public.test", 1))
                .unwrap()
                .reply()
                .ends_with(&[192, 0, 2, 1])
        );
        let mut nested = config(&[("host", "A", "192.0.2.7")]);
        nested.name = "sub.home.arpa".into();
        nested.clients = Some(vec!["10.14.0.5/32".into()]);
        let mut parent = config(&[("host", "A", "192.0.2.8")]);
        parent.clients = Some(vec!["10.14.0.0/24".into()]);
        let shadowed = Zones::new(&[parent, nested]).unwrap();
        // The matching restricted child answers its own client...
        assert!(
            shadowed
                .answer_from(Some(peer), &query("host.sub.home.arpa", 1))
                .unwrap()
                .reply()
                .ends_with(&[192, 0, 2, 7])
        );
        // ...and shadows the parent for a peer the child does not serve, even
        // though the parent's network would match that peer.
        assert!(matches!(
            shadowed.answer_from(
                Some("10.14.0.6".parse().unwrap()),
                &query("host.sub.home.arpa", 1)
            ),
            Some(ZoneAnswer::NoView)
        ));
        // Names outside the child still select the parent view.
        assert!(
            shadowed
                .answer_from(
                    Some("10.14.0.6".parse().unwrap()),
                    &query("host.home.arpa", 1)
                )
                .unwrap()
                .reply()
                .ends_with(&[192, 0, 2, 8])
        );
        // A peer outside the restricted parent has no view; the shadow holds.
        assert!(matches!(
            shadowed.answer_from(
                Some("10.15.0.1".parse().unwrap()),
                &query("host.home.arpa", 1)
            ),
            Some(ZoneAnswer::NoView)
        ));
        assert!(Zones::new(&[network.clone(), network]).is_err());
        for net in ["10.14.0.1/24", "::/129", "10.14.0.1"] {
            exact.clients = Some(vec![net.into()]);
            assert!(Zones::new(&[exact.clone()]).is_err());
        }
    }
    #[test]
    fn rejects_view_cycle() {
        let mut a = config(&[("x", "CNAME", "y.other.arpa")]);
        a.clients = Some(vec!["10.0.0.0/8".into()]);
        let mut b = config(&[("y", "CNAME", "x.home.arpa")]);
        b.name = "other.arpa".into();
        b.clients = Some(vec!["10.1.0.0/16".into()]);
        assert!(Zones::new(&[a, b]).is_err());
    }
    #[test]
    fn alias_into_a_shadowed_view_is_refused_not_recurseed() {
        // The parent default view aliases into a restricted child. A peer with
        // no view must not have the child's name resolved by recursion: the
        // alias is refused instead of handing the query to an upstream.
        let mut parent = config(&[("alias", "CNAME", "host.sub.home.arpa")]);
        parent.name = "home.arpa".into();
        let mut child = config(&[("host", "A", "192.0.2.7")]);
        child.name = "sub.home.arpa".into();
        child.clients = Some(vec!["10.14.0.5/32".into()]);
        let zones = Zones::new(&[parent, child]).unwrap();
        let peer: IpAddr = "10.14.0.6".parse().unwrap();
        let answered = zones
            .answer_from(Some(peer), &query("alias.home.arpa", 1))
            .unwrap();
        assert!(matches!(answered, ZoneAnswer::Reply(_)));
        assert_eq!(answered.reply()[3] & 15, 5);
        // The client that owns the child view resolves through the alias.
        let owner: IpAddr = "10.14.0.5".parse().unwrap();
        let answered = zones
            .answer_from(Some(owner), &query("alias.home.arpa", 1))
            .unwrap();
        assert!(answered.reply().ends_with(&[192, 0, 2, 7]));
        // Management resolution (no peer) keeps its refusal too.
        assert_eq!(
            zones.answer(&query("alias.home.arpa", 1)).unwrap()[3] & 15,
            5
        );
    }
    #[test]
    fn rejects_invalid() {
        for row in [
            ("@", "CNAME", "x"),
            ("x", "CNAME", "x.home.arpa"),
            ("x", "MX", "abc host"),
            ("x", "A", "::1"),
            ("external.", "NS", "host"),
            ("a..b", "TXT", "text"),
        ] {
            assert!(Zones::new(&[config(&[row])]).is_err())
        }
    }
}
