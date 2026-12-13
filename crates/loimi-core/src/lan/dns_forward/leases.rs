//! Query the shared lease book directly. Neither direction enters the recursive cache.
use super::*;
use std::{ops::RangeInclusive, sync::Arc};
type Snapshot = dyn Fn() -> Vec<(String, Ipv4Addr, u64)> + Send + Sync;
#[derive(Clone)]
pub(super) struct Registration {
    domain: Name,
    subnet: RangeInclusive<Ipv4Addr>,
    reverse: Zone,
    snapshot: Arc<Snapshot>,
}
impl super::super::DnsForwarder {
    pub(crate) fn with_leases(
        mut self,
        domain: Option<&str>,
        network: Ipv4Addr,
        broadcast: Ipv4Addr,
        snapshot: impl Fn() -> Vec<(String, Ipv4Addr, u64)> + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        if let Some(domain) = domain {
            self.zones
                .register(domain, network..=broadcast, Arc::new(snapshot))?;
        }
        Ok(self)
    }
}
fn empty_zone(domain: &str) -> Result<Zone, Error> {
    Zone::compile(
        &DnsZone {
            clients: None,
            allow_transfer: vec![],
            name: domain.into(),
            ttl: 0,
            serial: 1,
            records: vec![],
        },
        &name(domain)?,
    )
}
impl Zones {
    /// Management queries without a live book still terminate locally.
    pub(crate) fn with_unavailable_leases(config: &crate::config::Config) -> Result<Self, Error> {
        let mut zones = Self::new(&config.dns.zones)?;
        if let Some(domain) = &config.dns.lease_domain {
            let (address, prefix) = config
                .lan
                .address
                .as_deref()
                .and_then(|cidr| cidr.split_once('/'))
                .ok_or_else(|| invalid("Lease DNS requires lan.address"))?;
            let address = address
                .parse()
                .map_err(|_| invalid("Invalid LAN address"))?;
            let prefix = prefix
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 32)
                .ok_or_else(|| invalid("Invalid LAN prefix"))?;
            let (network, broadcast) = crate::lan::plan::subnet(address, prefix);
            zones.register(domain, network..=broadcast, Arc::new(Vec::new))?;
        }
        Ok(zones)
    }
    pub(super) fn register(
        &mut self,
        domain: &str,
        subnet: RangeInclusive<Ipv4Addr>,
        snapshot: Arc<Snapshot>,
    ) -> Result<(), Error> {
        let apex = name(domain)?;
        if matches!(self.lookup(&apex, None), Ok(None)) {
            self.0.insert(
                apex.clone(),
                super::Views {
                    default: Some(empty_zone(domain)?),
                    ..Default::default()
                },
            );
        }
        let first = subnet.start().octets();
        let last = subnet.end().octets();
        let mut suffix = "in-addr.arpa".to_string();
        for (a, b) in first.into_iter().zip(last) {
            if a != b {
                break;
            }
            suffix = format!("{a}.{suffix}");
        }
        self.1 = Some(Registration {
            domain: apex,
            subnet,
            reverse: empty_zone(&suffix)?,
            snapshot,
        });
        Ok(())
    }
}
impl Registration {
    fn address(&self, owner: &Name) -> Option<Ipv4Addr> {
        if owner.len() != 6 || owner[4] != b"in-addr" || owner[5] != b"arpa" {
            return None;
        }
        let mut bytes = [0; 4];
        for (byte, label) in bytes.iter_mut().zip(owner[..4].iter().rev()) {
            *byte = std::str::from_utf8(label).ok()?.parse().ok()?;
        }
        let ip = Ipv4Addr::from(bytes);
        self.subnet.contains(&ip).then_some(ip)
    }
    pub(super) fn authority(&self, owner: &Name) -> Option<&Zone> {
        self.address(owner).map(|_| &self.reverse)
    }
    pub(super) fn record(
        &self,
        zones: &Zones,
        owner: &Name,
        peer: Option<std::net::IpAddr>,
    ) -> Option<Record> {
        let ip = self.address(owner);
        if ip.is_none() && (owner.len() != self.domain.len() + 1 || !owner.ends_with(&self.domain))
        {
            return None;
        }
        let rows = (self.snapshot)();
        let (host, address, _) = rows.iter().find(|(host, address, _)| match ip {
            Some(ip) => ip == *address,
            None => host.as_bytes() == owner[0],
        })?;
        // Fail closed on collisions, including reverse claims for static owners.
        if host == "ns" || rows.iter().filter(|(h, _, _)| h == host).count() != 1 {
            return None;
        }
        let mut target = self.domain.clone();
        target.insert(0, host.as_bytes().to_vec());
        if zones
            .lookup(&target, peer)
            .ok()??
            .nodes
            .contains_key(&target)
            || zones
                .0
                .values()
                .filter_map(|v| v.select(peer))
                .any(|zone| zone.reserved.contains(&target))
        {
            return None;
        }
        let (kind, data) = if ip.is_some() {
            let mut data = Vec::new();
            write_name(&mut data, &target);
            (12, data)
        } else {
            (1, address.octets().to_vec())
        };
        Some(Record {
            kind,
            wire: encode(owner, kind, 0, &data),
            alias: None,
        })
    }
}
