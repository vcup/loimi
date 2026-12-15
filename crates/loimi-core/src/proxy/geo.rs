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
    index: Arc<SiteIndex>,
    filter: Option<(String, bool)>,
}
#[derive(Default)]
struct SiteIndex {
    full: HashMap<String, Attributes>,
    suffix: HashMap<String, Attributes>,
    plain: HashMap<String, Attributes>,
    lengths: Vec<usize>,
    patterns: Vec<(regex::Regex, Attributes)>,
}

// For duplicate rules, positive selectors match the union of keys and
// negative selectors match keys missing from at least one occurrence.
#[derive(Default)]
struct Attributes {
    rows: u32,
    counts: HashMap<String, u32>,
}
impl Attributes {
    fn add(&mut self, keys: HashSet<String>) {
        self.rows += 1;
        for key in keys {
            *self.counts.entry(key).or_default() += 1;
        }
    }
    fn matches(&self, filter: &Option<(String, bool)>) -> bool {
        filter.as_ref().is_none_or(|(key, negative)| {
            let count = self.counts.get(key).copied().unwrap_or_default();
            if *negative {
                count < self.rows
            } else {
                count > 0
            }
        })
    }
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
        let Some((tag, selector)) = name.split_once('@') else {
            return self.site.get(&name.to_ascii_uppercase()).cloned();
        };
        let key = selector.strip_prefix('!').unwrap_or(selector);
        if !valid_key(key) {
            return None;
        }
        let base = self.site.get(&tag.to_ascii_uppercase())?;
        Some(Arc::new(Sites {
            index: base.index.clone(),
            filter: Some((key.to_ascii_lowercase(), selector.starts_with('!'))),
        }))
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

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && !key.contains(['!', '@'])
        && !key.chars().any(char::is_whitespace)
}
fn attribute(data: &[u8]) -> Result<String> {
    let mut fields = Wire(data);
    let mut key = None;
    while let Some((tag, val)) = fields.next()? {
        if tag == 10 {
            let name = val.text()?;
            if !valid_key(name) || key.is_some() {
                return Err(BAD);
            }
            key = Some(name.to_ascii_lowercase());
        }
    }
    key.ok_or(BAD)
}
impl Sites {
    fn parse(row: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut out = SiteIndex::default();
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
            let mut attrs = HashSet::new();
            while let Some((tag, value)) = domain.next()? {
                match tag {
                    8 => kind = value.number()?,
                    18 => text = Some(value.text()?),
                    26 => {
                        budget.entries = budget.entries.checked_sub(1).ok_or(BAD)?;
                        attrs.insert(attribute(value.bytes()?)?);
                    }
                    _ => {}
                }
            }
            let s = text.ok_or(BAD)?;
            match kind {
                0 => {
                    out.lengths.push(s.len());
                    out.plain
                        .entry(s.to_ascii_lowercase())
                        .or_default()
                        .add(attrs);
                }
                1 => {
                    budget.patterns = budget.patterns.checked_sub(1).ok_or(BAD)?;
                    let mut labels = Attributes::default();
                    labels.add(attrs);
                    out.patterns.push((
                        regex::RegexBuilder::new(s)
                            .size_limit(128 * 1024)
                            .dfa_size_limit(32 * 1024)
                            .build()
                            .map_err(|_| BAD)?,
                        labels,
                    ));
                }
                2 | 3 => {
                    let set = if kind == 2 {
                        &mut out.suffix
                    } else {
                        &mut out.full
                    };
                    set.entry(s.trim_end_matches('.').to_ascii_lowercase())
                        .or_default()
                        .add(attrs);
                }
                _ => return Err(BAD),
            }
        }
        if budget.entries == before {
            return Err(BAD);
        }

        out.lengths.sort_unstable();
        out.lengths.dedup();
        Ok(Self {
            index: Arc::new(out),
            filter: None,
        })
    }
    pub(super) fn contains(&self, domain: &str) -> bool {
        let index = &self.index;
        let allowed = |entry: &Attributes| entry.matches(&self.filter);
        if index.full.get(domain).is_some_and(allowed)
            || index
                .patterns
                .iter()
                .any(|(pattern, attrs)| allowed(attrs) && pattern.is_match(domain))
        {
            return true;
        }
        for &len in &index.lengths {
            if len > domain.len() {
                break;
            }
            if domain.as_bytes().windows(len).any(|part| {
                std::str::from_utf8(part)
                    .ok()
                    .and_then(|s| index.plain.get(s))
                    .is_some_and(allowed)
            }) {
                return true;
            }
        }
        let mut d = domain;
        loop {
            if index.suffix.get(d).is_some_and(allowed) {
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
    fn site_attribute_views() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("site");
        let marked = |kind, name| {
            let mut row = domain(kind, name);
            row.extend(field(26, &field(10, b"CN")));
            row
        };
        std::fs::write(
            &path,
            database(vec![
                marked(2, "x.test"),
                domain(3, "z.test"),
                marked(3, "both"),
                domain(3, "both"),
                marked(0, "word"),
                marked(1, "^re$"),
            ]),
        )
        .unwrap();
        let geo = Geo::load(None, Some(&path)).unwrap();
        let base = geo.site("xx").unwrap();
        let yes = geo.site("XX@cn").unwrap();
        let no = geo.site("xx@!CN").unwrap();
        assert!(Arc::ptr_eq(&base.index, &yes.index));
        for name in ["a.x.test", "word.test", "re"] {
            assert!(yes.contains(name));
            assert!(!no.contains(name));
        }
        assert!(no.contains("z.test") && !yes.contains("z.test"));
        assert!(no.contains("both") && yes.contains("both"));
        assert!(!no.contains("unrelated"));
        for bad in ["xx@", "xx@!", "xx@cn@us"] {
            assert!(geo.site(bad).is_none());
        }
        let mut malformed = domain(3, "x");
        malformed.extend(field(26, &[]));
        std::fs::write(&path, database(vec![malformed])).unwrap();
        assert!(Geo::load(None, Some(&path)).is_err());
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
