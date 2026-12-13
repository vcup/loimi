//! Persistent SOA serials for configured authoritative views.
use crate::{Config, Error, config::DnsZone};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Write},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Entry {
    view: [u8; 32],
    fingerprint: [u8; 32],
    serial: u32,
}

fn hash(value: impl Serialize) -> Result<[u8; 32], Error> {
    let bytes =
        serde_json::to_vec(&value).map_err(|_| Error::new("dns", "Cannot encode zone data"))?;
    Ok(Sha256::digest(bytes).into())
}

fn entry(zone: &DnsZone) -> Result<Entry, Error> {
    let mut clients = Vec::new();
    for client in zone.clients.iter().flatten() {
        let invalid = || Error::new("dns", "Invalid zone client");
        let (ip, bits) = client.split_once('/').ok_or_else(invalid)?;
        clients.push((
            ip.parse::<IpAddr>().map_err(|_| invalid())?,
            bits.parse::<u8>().map_err(|_| invalid())?,
        ));
    }
    clients.sort_unstable();
    let name = zone.name.trim_end_matches('.').to_ascii_lowercase();
    let mut records: Vec<_> = zone
        .records
        .iter()
        .map(|r| {
            (
                r.name.to_ascii_lowercase(),
                r.record_type.to_ascii_uppercase(),
                &r.value,
            )
        })
        .collect();
    // The first NS determines SOA MNAME. Preserve that choice across sorting.
    let primary = records.iter().find(|r| r.1 == "NS").map(|r| r.2);
    records.sort_unstable();
    let fingerprint = match primary {
        Some(ns) => hash((zone.ttl, records, ns))?,
        None => hash((zone.ttl, records))?,
    };
    Ok(Entry {
        view: hash((name, clients))?,
        fingerprint,
        serial: zone.serial,
    })
}

fn load(path: &Path) -> Result<BTreeMap<[u8; 32], Entry>, Error> {
    let mut entries = BTreeMap::new();
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(entries),
        Err(e) => return Err(e.into()),
    };
    let invalid = || Error::new("dns", "Invalid zone serial journal");
    let rows: Vec<Entry> = serde_json::from_reader(file).map_err(|_| invalid())?;
    if rows.is_empty() {
        return Err(invalid());
    }
    for row in rows {
        if entries.insert(row.view, row).is_some() {
            return Err(invalid());
        }
    }
    Ok(entries)
}

fn persist(path: &Path, dir: &Path, entries: &BTreeMap<[u8; 32], Entry>) -> Result<(), Error> {
    let bytes = serde_json::to_vec(&entries.values().collect::<Vec<_>>())
        .map_err(|_| Error::new("dns", "Cannot encode zone serial journal"))?;
    let mut tmp = path.to_owned();
    tmp.add_extension("tmp");
    // The separate lock excludes writers even while replacing the journal inode.
    match fs::remove_file(&tmp) {
        Ok(()) => (),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

/// Advance a validated runtime configuration only after committing its serials.
pub fn advance(config: &mut Config) -> Result<(), Error> {
    if !config.lan.enabled || config.dns.zones.is_empty() {
        return Ok(());
    }
    let mut path = config.lan.lease_path.clone();
    if !path.add_extension("zones.json") {
        return Err(Error::new("dns", "Missing lease path"));
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut lock_path = path.clone();
    lock_path.add_extension("lock");
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(lock_path)?;
    lock.lock()?;
    let mut entries = load(&path)?;
    let mut serials = Vec::new();
    let mut changed = false;
    for zone in &config.dns.zones {
        let mut next = entry(zone)?;
        if let Some(old) = entries.get(&next.view) {
            // RFC 1982 excludes the ambiguous half-range from forward moves.
            if !(1..(1 << 31)).contains(&next.serial.wrapping_sub(old.serial)) {
                next.serial = old
                    .serial
                    .wrapping_add(u32::from(next.fingerprint != old.fingerprint));
            }
        }
        serials.push(next.serial);
        changed |= entries.get(&next.view) != Some(&next);
        entries.insert(next.view, next);
    }
    if changed {
        persist(&path, dir, &entries)?;
    }
    for (zone, serial) in config.dns.zones.iter_mut().zip(serials) {
        zone.serial = serial;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let mut c: Config = serde_json::from_value(
            serde_json::json!({"version":1,"management":{"listen":"127.0.0.1:80","token":"test"}}),
        )
        .unwrap();
        c.lan.enabled = true;
        c.lan.lease_path = dir.path().join("leases.db");
        c.dns.zones.push(serde_json::from_value(serde_json::json!({"name":"Example.","records":[{"name":"www","type":"A","value":"192.0.2.1"}]})).unwrap());
        (dir, c)
    }
    fn run(c: &mut Config) -> u32 {
        advance(c).unwrap();
        c.dns.zones[0].serial
    }
    #[test]
    fn restart_rollback_and_view_retention() {
        let (_dir, mut c) = setup();
        let mut original = c.clone();
        assert_eq!(run(&mut c), 1);
        c.dns.zones[0].name = "example".into();
        assert_eq!(run(&mut c), 1);
        c.dns.zones[0].records.clear();
        assert_eq!(run(&mut c), 2);
        c.dns.zones[0].clients = Some(vec!["::1/128".into(), "192.0.2.0/24".into()]);
        c.dns.zones[0].serial = 1;
        assert_eq!(run(&mut c), 1);
        c.dns.zones[0].ttl += 1;
        assert_eq!(run(&mut c), 2);
        c.dns.zones[0].clients.as_mut().unwrap().reverse();
        c.dns.zones[0].serial = 1;
        assert_eq!(run(&mut c), 2);
        assert_eq!(run(&mut original), 3);
        assert_eq!(run(&mut original), 3);
    }
    #[test]
    fn primary_change_advances_serial() {
        let (_dir, mut c) = setup();
        for host in ["ns1.example", "ns2.example"] {
            c.dns.zones[0].records.push(crate::config::DnsRecord {
                name: "@".into(),
                record_type: "NS".into(),
                value: host.into(),
            });
        }
        assert_eq!(run(&mut c), 1);
        c.dns.zones[0].records.swap(1, 2);
        assert_eq!(run(&mut c), 2);
    }
    #[test]
    fn explicit_serial_and_wrap() {
        let (_dir, mut c) = setup();
        c.dns.zones[0].serial = u32::MAX;
        assert_eq!(run(&mut c), u32::MAX);
        c.dns.zones[0].ttl += 1;
        assert_eq!(run(&mut c), 0);
        c.dns.zones[0].serial = 1 << 31;
        assert_eq!(run(&mut c), 0);
        c.dns.zones[0].serial = 12;
        assert_eq!(run(&mut c), 12);
    }
    #[test]
    fn disabled_empty_and_corrupt() {
        let (dir, mut c) = setup();
        c.lan.enabled = false;
        advance(&mut c).unwrap();
        let mut empty = c.clone();
        empty.lan.enabled = true;
        empty.dns.zones.clear();
        advance(&mut empty).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        c.lan.enabled = true;
        let path = dir.path().join("leases.db.zones.json");
        for bad in ["{", "[]", "[{}]"] {
            fs::write(&path, bad).unwrap();
            assert!(advance(&mut c).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }
}
