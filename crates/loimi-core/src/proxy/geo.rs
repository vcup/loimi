//! Bounded V2Ray GeoIPList / GeoSiteList reader. Only local paths are trusted.
use std::{
    collections::{HashMap, HashSet},
    fs::OpenOptions,
    io::Read,
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::Arc,
};
const MAX: u64 = 64 * 1024 * 1024;
const BAD: &str = "invalid or oversized geo data";
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Default, Clone)]
pub struct Geo {
    ip: Arc<HashMap<String, Arc<Ips>>>,
    site: Arc<HashMap<String, Arc<Sites>>>,
}
#[derive(Default)]
pub(super) struct Ips {
    reverse: bool,
    v4: Vec<(u128, u128)>,
    v6: Vec<(u128, u128)>,
}
#[derive(Default)]
pub(super) struct Sites {
    full: HashSet<String>,
    suffix: HashSet<String>,
    plain: Vec<String>,
    patterns: Vec<regex::Regex>,
}
impl Geo {
    pub fn load(geoip: Option<&Path>, geosite: Option<&Path>) -> std::result::Result<Self, String> {
        Ok(Self {
            ip: Arc::new(load(geoip, Ips::parse)?),
            site: Arc::new(load(geosite, Sites::parse)?),
        })
    }
    pub(super) fn ip(&self, name: &str) -> Option<Arc<Ips>> {
        self.ip.get(&name.to_ascii_uppercase()).cloned()
    }
    pub(super) fn site(&self, name: &str) -> Option<Arc<Sites>> {
        self.site.get(&name.to_ascii_uppercase()).cloned()
    }
}
fn load<T>(
    path: Option<&Path>,
    parse: fn(&[u8], &mut Budget) -> Result<T>,
) -> Result<HashMap<String, Arc<T>>> {
    let mut map = HashMap::new();
    let Some(path) = path else { return Ok(map) };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "cannot open geo data")?;
    let meta = file.metadata().map_err(|_| BAD)?;
    if !meta.is_file() || meta.len() > MAX {
        return Err(BAD);
    }
    let mut data = Vec::new();
    file.take(MAX + 1).read_to_end(&mut data).map_err(|_| BAD)?;
    if data.len() as u64 > MAX {
        return Err(BAD);
    }
    let mut budget = Budget {
        entries: 2_000_000,
        patterns: 4096,
    };
    let mut list = Wire(&data);
    while let Some((tag, item)) = list.next()? {
        if tag != 10 {
            continue;
        }
        let row = item.bytes()?;
        let mut fields = Wire(row);
        let mut key = None;
        while let Some((tag, val)) = fields.next()? {
            if tag == 10 {
                if key.is_some() {
                    return Err(BAD);
                }
                key = Some(val.text()?.to_ascii_uppercase());
            }
        }
        let key = key.ok_or(BAD)?;
        if map.len() >= 32768
            || key.len() > 256
            || map
                .insert(key, Arc::new(parse(row, &mut budget)?))
                .is_some()
        {
            return Err(BAD);
        }
    }
    if map.is_empty() {
        return Err(BAD);
    }
    Ok(map)
}
struct Budget {
    entries: usize,
    patterns: usize,
}
struct Wire<'a>(&'a [u8]);
enum Value<'a> {
    Bytes(&'a [u8]),
    Int(u64),
}
impl<'a> Value<'a> {
    fn bytes(self) -> Result<&'a [u8]> {
        if let Self::Bytes(b) = self {
            Ok(b)
        } else {
            Err(BAD)
        }
    }
    fn number(self) -> Result<u64> {
        if let Self::Int(n) = self {
            Ok(n)
        } else {
            Err(BAD)
        }
    }
    fn text(self) -> Result<&'a str> {
        let bytes = self.bytes()?;
        if bytes.is_empty() || bytes.len() > 4096 {
            return Err(BAD);
        }
        std::str::from_utf8(bytes).map_err(|_| BAD)
    }
}
impl<'a> Wire<'a> {
    fn varint(&mut self) -> Result<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (&b, tail) = self.0.split_first().ok_or(BAD)?;
            self.0 = tail;
            if shift == 63 && b > 1 {
                return Err(BAD);
            }
            n |= u64::from(b & 127) << shift;
            if b < 128 {
                return Ok(n);
            }
        }
        Err(BAD)
    }
    fn next(&mut self) -> Result<Option<(u64, Value<'a>)>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let tag = self.varint()?;
        if !(8..=u32::MAX as u64).contains(&tag) {
            return Err(BAD);
        }
        let len = match tag & 7 {
            0 => return Ok(Some((tag, Value::Int(self.varint()?)))),
            1 => 8,
            2 => usize::try_from(self.varint()?).map_err(|_| BAD)?,
            5 => 4,
            _ => return Err(BAD),
        };
        let (data, tail) = self.0.split_at_checked(len).ok_or(BAD)?;
        self.0 = tail;
        Ok(Some((tag, Value::Bytes(data))))
    }
}
impl Ips {
    fn parse(row: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut out = Self::default();
        let mut row = Wire(row);
        while let Some((tag, value)) = row.next()? {
            match tag {
                24 => out.reverse = value.number()? != 0,
                18 => {
                    budget.entries = budget.entries.checked_sub(1).ok_or(BAD)?;
                    let mut cidr = Wire(value.bytes()?);
                    let mut ip = &[][..];
                    let mut bits = 0;
                    while let Some((tag, value)) = cidr.next()? {
                        match tag {
                            10 => ip = value.bytes()?,
                            16 => bits = value.number()?,
                            _ => {}
                        }
                    }
                    let (ranges, addr, width) = match ip.len() {
                        4 => (
                            &mut out.v4,
                            u128::from(u32::from_be_bytes(ip.try_into().unwrap())),
                            32u64,
                        ),
                        16 => (
                            &mut out.v6,
                            u128::from_be_bytes(ip.try_into().unwrap()),
                            128,
                        ),
                        _ => return Err(BAD),
                    };
                    let host = width.checked_sub(bits).ok_or(BAD)?;
                    let mask = 1u128.checked_shl(host as u32).unwrap_or(0).wrapping_sub(1);
                    ranges.push((addr & !mask, addr | mask));
                }
                _ => {}
            }
        }
        if out.v4.is_empty() && out.v6.is_empty() {
            return Err(BAD);
        }
        // Prefix maxima keep binary searches correct even for nested CIDRs.
        for ranges in [&mut out.v4, &mut out.v6] {
            ranges.sort_unstable();
            let mut end = 0;
            for (_, hi) in ranges {
                end = end.max(*hi);
                *hi = end
            }
        }
        Ok(out)
    }
    pub(super) fn contains(&self, ip: IpAddr) -> bool {
        let (ranges, x) = match ip {
            IpAddr::V4(v) => (&self.v4, u128::from(v.to_bits())),
            IpAddr::V6(v) => (&self.v6, v.to_bits()),
        };
        let pos = ranges.partition_point(|(lo, _)| *lo <= x);
        self.reverse ^ (pos > 0 && ranges[pos - 1].1 >= x)
    }
}
impl Sites {
    fn parse(row: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut out = Self::default();
        let before = budget.entries;
        let mut row = Wire(row);
        while let Some((tag, value)) = row.next()? {
            if tag != 18 {
                continue;
            }
            budget.entries = budget.entries.checked_sub(1).ok_or(BAD)?;
            let mut domain = Wire(value.bytes()?);
            let mut kind = 0;
            let mut text = None;
            while let Some((tag, value)) = domain.next()? {
                match tag {
                    8 => kind = value.number()?,
                    18 => text = Some(value.text()?),
                    _ => {}
                }
            }
            let s = text.ok_or(BAD)?;
            match kind {
                0 => out.plain.push(s.to_ascii_lowercase()),
                1 => {
                    budget.patterns = budget.patterns.checked_sub(1).ok_or(BAD)?;
                    out.patterns.push(
                        regex::RegexBuilder::new(s)
                            .size_limit(128 * 1024)
                            .dfa_size_limit(32 * 1024)
                            .build()
                            .map_err(|_| BAD)?,
                    );
                }
                2 | 3 => {
                    let set = if kind == 2 {
                        &mut out.suffix
                    } else {
                        &mut out.full
                    };
                    set.insert(s.trim_end_matches('.').to_ascii_lowercase());
                }
                _ => return Err(BAD),
            }
        }
        if budget.entries == before {
            return Err(BAD);
        }
        Ok(out)
    }
    pub(super) fn contains(&self, domain: &str) -> bool {
        if self.full.contains(domain)
            || self.plain.iter().any(|p| domain.contains(p))
            || self.patterns.iter().any(|p| p.is_match(domain))
        {
            return true;
        }
        let mut d = domain;
        loop {
            if self.suffix.contains(d) {
                return true;
            }
            let Some((_, tail)) = d.split_once('.') else {
                return false;
            };
            d = tail;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::{
        policy::{Action, Network},
        profile::Profile,
        providers::Providers,
        remote_rules::RemoteRules,
    };
    fn field(tag: u8, value: &[u8]) -> Vec<u8> {
        assert!(value.len() < 128);
        [&[tag, value.len() as u8][..], value].concat()
    }
    fn database(entries: Vec<Vec<u8>>) -> Vec<u8> {
        let mut row = field(10, b"XX");
        for item in entries {
            row.extend(field(18, &item));
        }
        field(10, &row)
    }
    fn cidr(ip: &[u8], bits: u8) -> Vec<u8> {
        let mut row = field(10, ip);
        row.extend([16, bits]);
        row
    }
    fn domain(kind: u8, name: &str) -> Vec<u8> {
        let mut row = vec![8, kind];
        row.extend(field(18, name.as_bytes()));
        row
    }
    #[test]
    fn local_dat_matches_in_order() {
        let root = tempfile::tempdir().unwrap();
        let ip = root.path().join("ip");
        let site = root.path().join("site");
        std::fs::write(
            &ip,
            database(vec![
                cidr(&[192, 0, 2, 0], 24),
                cidr(&[192, 0, 2, 1], 32),
                cidr(
                    &"2001:db8::".parse::<std::net::Ipv6Addr>().unwrap().octets(),
                    32,
                ),
            ]),
        )
        .unwrap();
        std::fs::write(
            &site,
            database(vec![
                domain(0, "keyword"),
                domain(1, "^re[0-9]+[.]org$"),
                domain(2, "example.org"),
                domain(3, "exact.net"),
            ]),
        )
        .unwrap();
        let geo = Geo::load(Some(&ip), Some(&site)).unwrap();
        let p = Profile::parse(
            b"rules:\n - GEOSITE,xx,REJECT\n - GEOIP,XX,DIRECT,no-resolve\n - MATCH,REJECT",
        )
        .unwrap();
        let rules =
            RemoteRules::compile_with_geo(&p, &[], &[], &Providers::default(), &geo).unwrap();
        assert_eq!(rules.unresolved(), 0);
        assert!(rules.needs_domain());
        let addr = "192.0.2.99:80".parse().unwrap();
        let route = |dst, name| rules.route(Network::Tcp, addr, dst, name);
        for name in ["keyword.xyz", "RE1.ORG.", "a.example.org", "exact.net"] {
            assert_eq!(route(addr, Some(name)), Some(&Action::Reject));
        }
        for name in ["badexample.org", "sub.exact.net"] {
            assert_eq!(route(addr, Some(name)), Some(&Action::Direct));
        }
        assert_eq!(
            route("[2001:db8::1]:80".parse().unwrap(), None),
            Some(&Action::Direct)
        );
        assert_eq!(
            route("192.0.3.1:80".parse().unwrap(), None),
            Some(&Action::Reject)
        );
    }
    #[test]
    fn rejects_malformed_data_without_disclosing_paths() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("secret");
        for bytes in [
            vec![255; 12],
            vec![10, 2, 1],
            database(vec![cidr(&[0; 4], 33)]),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(Geo::load(Some(&path), None).err().unwrap(), BAD)
        }
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX + 1)
            .unwrap();
        assert!(Geo::load(None, Some(&path)).is_err());
    }
}
