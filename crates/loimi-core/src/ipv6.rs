//! Linux WAN SLAAC and DHCPv6 prefix delegation for one downstream LAN.
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    net::{Ipv6Addr, SocketAddrV6, UdpSocket},
    os::fd::{AsRawFd, FromRawFd},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Delegation {
    pub prefix: Ipv6Addr,
    pub prefix_len: u8,
    pub preferred_secs: u32,
    pub valid_secs: u32,
}
#[derive(Clone, Debug)]
struct Offer {
    pd: Option<Delegation>,
    na: Option<Delegation>,
    server: Vec<u8>,
    renew: u32,
    rebind: u32,
}
impl Delegation {
    fn aged(mut self, seconds: u32) -> Self {
        self.valid_secs = self.valid_secs.saturating_sub(seconds);
        self.preferred_secs = self.preferred_secs.saturating_sub(seconds);
        self
    }
    fn ra(self) -> Vec<u8> {
        let mut b = vec![134, 0, 0, 0, 64, 0];
        b.extend((self.valid_secs.min(90) as u16).to_be_bytes());
        b.extend([0; 8]);
        b.extend([3, 4, 64, 192]);
        b.extend(self.valid_secs.to_be_bytes());
        b.extend(self.preferred_secs.to_be_bytes());
        b.extend([0; 4]);
        b.extend(self.prefix.octets());
        b
    }
    fn address(self, lan: &str, add: bool) -> io::Result<()> {
        let (addr, bits) = if self.prefix_len == 128 {
            (self.prefix, 128)
        } else {
            (Ipv6Addr::from(u128::from(self.prefix) | 1), 64)
        };
        // Reserve address protocol 186 for this service. Never replace an untagged address.
        let out = Command::new("ip")
            .args(["-N", "-j", "-6", "addr", "show", "dev", lan])
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        let links: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)?;
        let owned = links
            .iter()
            .filter_map(|link| link["addr_info"].as_array())
            .flatten()
            .any(|a| {
                a["local"] == addr.to_string()
                    && a["prefixlen"] == bits
                    && (a["protocol"] == "0xba" || a["protocol"] == 186 || a["protocol"] == "186")
            });
        if !add && !owned {
            return Ok(());
        }
        let mut cmd = Command::new("ip");
        cmd.args([
            "-6",
            "addr",
            if !add {
                "del"
            } else if owned {
                "change"
            } else {
                "add"
            },
            &format!("{addr}/{bits}"),
            "dev",
            lan,
        ]);
        if add {
            cmd.args([
                "proto",
                "186",
                "valid_lft",
                &self.valid_secs.to_string(),
                "preferred_lft",
                &self.preferred_secs.to_string(),
            ]);
        }
        let out = cmd.output()?;
        if !out.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        Ok(())
    }
}
fn put(b: &mut Vec<u8>, code: u16, data: &[u8]) {
    b.extend(code.to_be_bytes());
    b.extend((data.len() as u16).to_be_bytes());
    b.extend(data)
}
fn checked_option(mut b: &[u8], code: u16) -> Option<Option<&[u8]>> {
    let mut result = None;
    while !b.is_empty() {
        let id = u16::from_be_bytes(b.get(..2)?.try_into().ok()?);
        let n = u16::from_be_bytes(b.get(2..4)?.try_into().ok()?) as usize;
        let value = b.get(4..4 + n)?;
        if id == 13 && value.get(..2)? != [0, 0] {
            return None;
        }
        if id == code && result.replace(value).is_some() {
            return None;
        }
        b = &b[4 + n..];
    }
    Some(result)
}
fn option(b: &[u8], code: u16) -> Option<&[u8]> {
    checked_option(b, code)?
}
const IAID: [u8; 4] = 1u32.to_be_bytes();
fn packet(kind: u8, xid: [u8; 3], client: &[u8], offer: Option<&Offer>, elapsed: u16) -> Vec<u8> {
    let mut b = vec![kind];
    b.extend(xid);
    put(&mut b, 1, client);
    put(&mut b, 8, &elapsed.to_be_bytes());
    put(&mut b, 6, &[0, 23, 0, 24]);
    let mut ia = IAID.to_vec();
    ia.extend([0; 8]);
    let mut na = ia.clone();
    if let Some(o) = offer {
        if kind != 6 {
            put(&mut b, 2, &o.server)
        }
        if let Some(addr) = o.na {
            let mut hint = addr.prefix.octets().to_vec();
            hint.extend([0; 8]);
            put(&mut na, 5, &hint)
        }
        if let Some(pd) = o.pd {
            let mut hint = vec![0; 8];
            hint.push(pd.prefix_len);
            hint.extend(pd.prefix.octets());
            put(&mut ia, 26, &hint)
        }
    }
    put(&mut b, 3, &na);
    put(&mut b, 25, &ia);
    b
}
fn number(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}
fn parse(
    b: &[u8],
    kind: u8,
    xid: [u8; 3],
    client: &[u8],
    selected: Option<&Offer>,
) -> Option<Offer> {
    if b.first() != Some(&if kind == 1 { 2 } else { 7 })
        || b.get(1..4)? != xid
        || option(&b[4..], 1)? != client
    {
        return None;
    }
    let server = option(&b[4..], 2)?;
    if !(2..=130).contains(&server.len())
        || (kind != 6 && selected.is_some_and(|o| o.server != server))
    {
        return None;
    }
    let mut renew = u32::MAX;
    let mut rebind = u32::MAX;
    let mut association = |code, old: Option<Delegation>| -> Option<Option<Delegation>> {
        let mut retain = || {
            if let Some(lease) = old {
                let remaining = lease.valid_secs;
                rebind = rebind.min(remaining - remaining / 5);
                renew = renew.min((remaining / 2).max(1)).min(rebind);
            }
            Some(old)
        };
        let Some(ia) = checked_option(&b[4..], code)? else {
            return retain();
        };
        if ia.get(..4)? != IAID {
            return None;
        }
        let t1 = number(&ia[4..])?;
        let t2 = number(&ia[8..])?;
        if t2 != 0 && t1 > t2 {
            return None;
        }
        let mut rest = ia.get(12..)?;
        let mut timers = None;
        let mut active = None;
        let mut withdrawn = false;
        while !rest.is_empty() {
            let id = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?);
            let size = u16::from_be_bytes(rest.get(2..4)?.try_into().ok()?) as usize;
            let p = rest.get(4..4 + size)?;
            rest = &rest[4 + size..];
            if id == 13 && p.get(..2)? != [0, 0] {
                return retain();
            }
            if id != if code == 3 { 5 } else { 26 } {
                continue;
            }
            let (raw, prefix_len, times) = if code == 3 {
                (p.get(..16)?, 128, &p[16..])
            } else {
                (p.get(9..25)?, p[8], p)
            };
            let prefix = Ipv6Addr::from(<[u8; 16]>::try_from(raw).ok()?);
            let preferred_secs = number(times)?;
            let valid_secs = number(&times[4..])?;
            // We cannot safely allocate the first /64 with a prefix exclusion.
            if checked_option(p.get(if code == 3 { 24 } else { 25 }..)?, 67)?.is_some() {
                return None;
            }
            if !(matches!(prefix.octets()[0],0x20..=0x3f|0xfc..=0xfd))
                || preferred_secs > valid_secs
                || (code == 25
                    && (!(1..=64).contains(&prefix_len) || u128::from(prefix) << prefix_len != 0))
            {
                return None;
            }
            if valid_secs == 0 {
                if kind < 5
                    || !old.is_some_and(|x| x.prefix == prefix && x.prefix_len == prefix_len)
                {
                    return None;
                }
                withdrawn = true;
                continue;
            }
            let base = if preferred_secs == 0 {
                valid_secs
            } else {
                preferred_secs
            };
            let second = if t2 == 0 {
                (base - base / 5).max(t1)
            } else {
                t2
            };
            timers = Some((
                second,
                if t1 == 0 {
                    (base / 2).max(1).min(second)
                } else {
                    t1
                },
            ));
            if active
                .replace(Delegation {
                    prefix,
                    prefix_len,
                    preferred_secs,
                    valid_secs,
                })
                .is_some()
            {
                return None;
            }
        }
        if let Some((second, first)) = timers {
            rebind = rebind.min(second);
            renew = renew.min(first);
        } else if !withdrawn {
            return retain();
        }
        Some(active)
    };
    let previous = selected.filter(|_| kind >= 5);
    let pd = association(25, previous.and_then(|o| o.pd))?;
    let na = association(3, previous.and_then(|o| o.na))?;
    if pd.is_none() && na.is_none() && previous.is_none() {
        return None;
    }
    Some(Offer {
        pd,
        na,
        server: server.to_vec(),
        renew,
        rebind,
    })
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Device {
    name: String,
    index: u32,
}
impl Device {
    fn current(name: &str) -> io::Result<Self> {
        let c = CString::new(name)?;
        // SAFETY: c is a live NUL-terminated interface name.
        let index = unsafe { libc::if_nametoindex(c.as_ptr()) };
        if index == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            name: name.into(),
            index,
        })
    }
    fn owned(&self) -> io::Result<bool> {
        match Self::current(&self.name) {
            Ok(now) => Ok(now == *self),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENXIO | libc::ENODEV)) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[derive(Default)]
struct Settings(Vec<(Device, String, String, String)>);
impl Settings {
    fn set(&mut self, iface: &str, key: &str, value: &str) -> io::Result<()> {
        let path = format!("/proc/sys/net/ipv6/conf/{iface}/{key}");
        let old = fs::read_to_string(&path)?;
        if old.trim() != value {
            let device = Device::current(iface)?;
            fs::write(&path, value)?;
            self.0.push((device, path, old, value.to_owned()))
        }
        Ok(())
    }
}
impl Settings {
    fn restore(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        while let Some((device, path, old, value)) = self.0.pop() {
            match device.owned() {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    result = Err(e);
                    continue;
                }
            }
            match fs::read_to_string(&path) {
                Ok(v) if v.trim() != value => continue, // another owner changed it
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    result = Err(e);
                    continue;
                }
                Ok(_) => {}
            }
            if let Err(e) = fs::write(&path, old) {
                tracing::warn!(%path,%e,"IPv6 rollback failed");
                result = Err(e);
            }
        }
        result
    }
}
impl Drop for Settings {
    fn drop(&mut self) {
        if let Err(e) = self.restore() {
            tracing::error!(%e, "IPv6 settings cleanup failed");
        }
    }
}
fn bind(sock: &UdpSocket, name: &str) -> io::Result<u32> {
    if name.is_empty()
        || name.len() >= libc::IFNAMSIZ
        || matches!(name, "all" | "default" | "." | "..")
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err(io::Error::other("invalid interface"));
    }
    let name = CString::new(name)?;
    // SAFETY: name is NUL terminated and remains live through both syscalls.
    unsafe {
        let idx = libc::if_nametoindex(name.as_ptr());
        if idx == 0
            || libc::setsockopt(
                sock.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.as_bytes_with_nul().len() as _,
            ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(idx)
    }
}
#[derive(Default)]
struct State {
    stop: AtomicBool,
    cleanup_failed: AtomicBool,
    current: Mutex<Option<(Delegation, Instant)>>,
}
fn dhcp_socket(dev: &str) -> io::Result<(UdpSocket, u32)> {
    // Bind the device before the wildcard port: one client per link, no SO_REUSEPORT.
    let sock = socket2::Socket::new(socket2::Domain::IPV6, socket2::Type::DGRAM, None)?;
    sock.set_only_v6(true)?;
    let sock: UdpSocket = sock.into();
    let index = bind(&sock, dev)?;
    socket2::SockRef::from(&sock)
        .bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 546, 0, 0).into())?;
    Ok((sock, index))
}

fn defaults() -> io::Result<Vec<serde_json::Value>> {
    let out = Command::new("ip")
        .args(["-j", "-6", "route", "show", "default"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn upstream_gateway(routes: &[serde_json::Value], dev: &str) -> Option<Ipv6Addr> {
    // Equal-metric defaults can be reported as one multipath route. Never feed
    // our own weighted default back into discovery after its RA expires.
    routes
        .iter()
        .filter(|r| r.get("from").is_none() && r["metric"] != 42 && r["type"] != "unreachable")
        .flat_map(|r| std::iter::once(r).chain(r["nexthops"].as_array().into_iter().flatten()))
        .filter(|hop| hop["dev"] == dev)
        .find_map(|hop| hop["gateway"].as_str()?.parse().ok())
}

// An ISP prefix must never follow a different ISP’s default. Preserve kernel RA routes.
#[derive(Default, Debug)]
struct SourceRoute {
    installed: Option<(Ipv6Addr, Ipv6Addr)>,
    missing_since: Option<Instant>,
}
impl SourceRoute {
    fn sync(&mut self, dev: &str, prefix: Option<Ipv6Addr>) -> io::Result<()> {
        if prefix.is_none() && self.installed.is_none() {
            return Ok(());
        }
        let routes = defaults()?;
        let next = prefix.zip(upstream_gateway(&routes, dev));
        if next.is_some() || prefix.is_none() {
            self.missing_since = None;
        }
        let change = |op: &str, (p, g): (Ipv6Addr, Ipv6Addr)| -> io::Result<()> {
            let out = Command::new("ip")
                .args([
                    "-6",
                    "route",
                    op,
                    "default",
                    "from",
                    &format!("{p}/64"),
                    "via",
                    &g.to_string(),
                    "dev",
                    dev,
                    "proto",
                    "196",
                    "metric",
                    "4242",
                ])
                .output()?;
            if out.status.success() {
                Ok(())
            } else {
                Err(io::Error::other(
                    String::from_utf8_lossy(&out.stderr).into_owned(),
                ))
            }
        };
        if let Some((p, g)) = self.installed {
            if routes.iter().any(|r| {
                r["dev"] == dev
                    && r["gateway"] == g.to_string()
                    && r["from"] == format!("{p}/64")
                    && r["metric"] == 4242
                    && r["protocol"] == "196"
            }) {
                if self.installed == next {
                    return Ok(());
                }
                // A renewal can race an RA refresh. Only bridge a bounded gap
                // with the exact source route still present on this uplink.
                // DHCP renewals must not restart the gateway grace period.
                if prefix == Some(p) && next.is_none() {
                    let since = self.missing_since.get_or_insert_with(Instant::now);
                    if since.elapsed() < Duration::from_secs(10) {
                        return Ok(());
                    }
                }
                change("del", (p, g))?;
            }
            self.installed = None;
        }
        if let Some(path) = next {
            change("add", path)?;
            self.installed = Some(path);
        } else if prefix.is_some() {
            return Err(io::Error::other("missing upstream IPv6 gateway"));
        }
        Ok(())
    }
}

// Unbound traffic uses weights; delegated sources use the more specific /64 above.
#[derive(Default)]
struct WeightedDefault(Vec<(Device, Ipv6Addr, u16)>);
impl WeightedDefault {
    fn matches(&self, r: &serde_json::Value) -> bool {
        if r["protocol"] != "196" || r["metric"] != 42 || r.get("from").is_some() {
            return false;
        }
        if let [(dev, gw, _)] = self.0.as_slice() {
            return r["dev"] == dev.name && r["gateway"] == gw.to_string();
        }
        !self.0.is_empty()
            && r["nexthops"].as_array().is_some_and(|h| {
                h.len() == self.0.len()
                    && h.iter().zip(&self.0).all(|(hop, (dev, gw, w))| {
                        hop["dev"] == dev.name
                            && hop["gateway"] == gw.to_string()
                            && hop["weight"] == *w
                    })
            })
    }
    fn sync(&mut self, links: &[(&str, u16)]) -> io::Result<()> {
        if links.is_empty() && self.0.is_empty() {
            return Ok(());
        }
        let routes = defaults()?;
        // Linux prunes a vanished nexthop. Never transfer ownership to a reused name.
        self.0.retain(|(dev, _, _)| dev.owned().unwrap_or(false));
        let present = routes.iter().any(|r| self.matches(r));
        if !present {
            self.0.clear();
        }
        // An external default at metric 42 is configuration to preserve.
        // Skip our weighted default while it is present; when it disappears a
        // later sync installs ours. Withdrawal of our own route still proceeds.
        if !links.is_empty() && weighted_conflict(&routes, |r| self.matches(r)) {
            return Ok(());
        }
        let next: Vec<_> = links
            .iter()
            .filter_map(|&(dev, w)| {
                Some((
                    Device::current(dev).ok()?,
                    upstream_gateway(&routes, dev)?,
                    w,
                ))
            })
            .collect();
        if self.0 == next {
            return Ok(());
        }
        let op = if next.is_empty() {
            "del"
        } else if present {
            "replace"
        } else {
            "add"
        };
        let mut cmd = Command::new("ip");
        cmd.args(["-6", "route", op, "default", "metric", "42", "proto", "196"]);
        for (dev, gw, w) in if next.is_empty() { &self.0 } else { &next } {
            cmd.args([
                "nexthop",
                "via",
                &gw.to_string(),
                "dev",
                &dev.name,
                "weight",
                &w.to_string(),
            ]);
        }
        let output = cmd.output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        self.0 = next;
        if !self.0.is_empty() && !defaults()?.iter().any(|r| self.matches(r)) {
            return Err(io::Error::other("weighted IPv6 default readback mismatch"));
        }
        Ok(())
    }
}

// A weighted default owns protocol 196 and metric 42. Any other route at
// metric 42 (without a source prefix) is external and must not be replaced.
fn weighted_conflict(
    routes: &[serde_json::Value],
    own: impl Fn(&serde_json::Value) -> bool,
) -> bool {
    routes
        .iter()
        .any(|r| r["metric"] == 42 && r.get("from").is_none() && !own(r))
}

struct Policy(Device);
impl Policy {
    fn remove(&self) -> io::Result<()> {
        if self.0.owned()? {
            crate::ownct::remove_v6(&self.0.name)?;
        }
        Ok(())
    }
}
impl Drop for Policy {
    fn drop(&mut self) {
        if self.0.index != 0
            && let Err(e) = self.remove()
        {
            tracing::warn!(%e,"IPv6 policy cleanup failed")
        }
    }
}
type Prefixes = Arc<Mutex<std::collections::BTreeSet<Ipv6Addr>>>;
#[derive(Default)]
pub(crate) struct MultiWan {
    prefixes: Prefixes,
    lan: String,
    tcx_order: crate::config::TcxOrder,
    links: Vec<Option<(String, u16)>>,
    weighted: WeightedDefault,
    ppp: Vec<bool>,
    services: std::collections::BTreeMap<usize, Ipv6Service>,
    downstream: Settings,
}
impl std::fmt::Debug for MultiWan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.services.keys()).finish()
    }
}
impl MultiWan {
    pub(crate) fn new(config: &crate::Config) -> Self {
        Self {
            tcx_order: config.lan.tcx_order,
            lan: config.lan.interface.clone().unwrap_or_default(),
            ppp: config
                .uplinks
                .iter()
                .map(|u| u.wan.mode == crate::config::WanMode::Pppoe)
                .collect(),
            links: config
                .uplinks
                .iter()
                .map(|u| {
                    u.wan
                        .ipv6
                        .then(|| (u.wan.interface.clone(), u.weight.unwrap()))
                })
                .collect(),
            ..Self::default()
        }
    }
    pub(crate) fn reconcile(&mut self, selected: &[usize]) -> io::Result<()> {
        let selected: Vec<_> = selected
            .iter()
            .copied()
            .filter(|&i| {
                self.links[i].as_ref().is_some_and(|(dev, _)| {
                    !self.ppp[i]
                        || crate::pppoe::status(dev)
                            .is_ok_and(|state| state["ipv6"]["reason"] == "negotiated")
                })
            })
            .collect();
        let mut result = Ok(());
        self.services.retain(|i, s| {
            if selected.contains(i) {
                return true;
            }
            result = std::mem::replace(&mut result, Ok(())).and(s.stop());
            false
        });
        if self.services.is_empty() {
            result = result.and(self.downstream.restore());
        }
        let links: Vec<_> = selected
            .iter()
            .filter_map(|&i| self.links[i].as_ref().map(|(d, w)| (d.as_str(), *w)))
            .collect();
        result.and(self.weighted.sync(&links))?;
        for i in selected {
            let Some((dev, _)) = &self.links[i] else {
                continue;
            };
            if self.services.contains_key(&i) {
                continue;
            }
            let service =
                Ipv6Service::start_on(dev, &self.lan, Some(self.prefixes.clone()), self.tcx_order)?;
            if self.services.is_empty() {
                self.downstream.set(&self.lan, "accept_ra", "0")?;
                forwarding(&mut self.downstream, &self.lan)?;
            }
            self.services.insert(i, service);
        }
        Ok(())
    }
}

fn forwarding(settings: &mut Settings, iface: &str) -> io::Result<()> {
    if fs::read_to_string("/proc/sys/net/ipv6/conf/all/forwarding")?.trim() != "1" {
        settings.set(iface, "force_forwarding", "1").map_err(|e| {
            io::Error::other(format!(
                "IPv6 routing disabled and {iface} force_forwarding unavailable: {e}"
            ))
        })?;
    }
    settings.set(iface, "forwarding", "1")
}

pub struct Ipv6Service {
    state: Arc<State>,
    worker: Option<thread::JoinHandle<()>>,
    settings: Settings,
    policy: Option<Policy>,
}
impl Drop for Ipv6Service {
    fn drop(&mut self) {
        if let Err(e) = self.stop() {
            tracing::error!(%e, "IPv6 service cleanup failed");
        }
    }
}
impl Ipv6Service {
    pub fn stop(&mut self) -> io::Result<()> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        self.state.stop.store(true, Ordering::Release);
        let joined = worker
            .join()
            .map_err(|_| io::Error::other("IPv6 worker panicked"));
        let settings = self.settings.restore();
        let filters = match self.policy.take() {
            Some(mut policy) => {
                let result = policy.remove();
                if result.is_ok() {
                    policy.0.index = 0;
                }
                result
            }
            None => Ok(()),
        };
        joined.and(settings).and(filters)?;
        if self.state.cleanup_failed.load(Ordering::Acquire) {
            return Err(io::Error::other("IPv6 lease withdrawal failed"));
        }
        Ok(())
    }
    pub fn delegation(&self) -> Option<Delegation> {
        self.state
            .current
            .lock()
            .ok()?
            .map(|(pd, t)| pd.aged(t.elapsed().as_secs() as u32))
            .filter(|pd| pd.valid_secs > 0)
    }
    pub fn start(wan: &str, lan: &str, order: crate::config::TcxOrder) -> io::Result<Self> {
        Self::start_on(wan, lan, None, order)
    }
    fn start_on(
        wan: &str,
        lan: &str,
        prefixes: Option<Prefixes>,
        order: crate::config::TcxOrder,
    ) -> io::Result<Self> {
        let multi = prefixes.is_some();
        if wan == lan {
            return Err(io::Error::other("distinct WAN and LAN required"));
        }
        let (dhcp, index) = dhcp_socket(wan)?;
        let upstream = SocketAddrV6::new("ff02::1:2".parse().unwrap(), 547, 0, index);
        dhcp.set_read_timeout(Some(Duration::from_millis(250)))?;
        // SAFETY: socket returns a fresh owned descriptor on success.
        let raw = unsafe {
            libc::socket(
                libc::AF_INET6,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::IPPROTO_ICMPV6,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let ra = unsafe { UdpSocket::from_raw_fd(raw) };
        let downstream = SocketAddrV6::new("ff02::1".parse().unwrap(), 0, 0, bind(&ra, lan)?);
        let hops = 255i32;
        // SAFETY: hops is a live native integer with matching length.
        if unsafe {
            libc::setsockopt(
                raw,
                libc::IPPROTO_IPV6,
                libc::IPV6_MULTICAST_HOPS,
                (&hops as *const i32).cast(),
                4,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut client = vec![0, 4];
        let mut digest = Sha256::new();
        digest.update(b"loimi-pd");
        if multi {
            digest.update(wan.as_bytes());
        }
        digest.update(
            fs::read("/etc/machine-id")
                .or_else(|_| fs::read(format!("/sys/class/net/{lan}/address")))?,
        );
        client.extend(&digest.finalize()[..16]);
        client[8] = (client[8] & 15) | 80;
        client[10] = (client[10] & 63) | 128;
        let device = Device {
            name: wan.to_owned(),
            index,
        };
        if !device.owned()? {
            return Err(io::Error::other("WAN interface replaced"));
        }
        crate::ownct::quarantine_v6(wan, order)?;
        let policy = Policy(device.clone());
        let mut settings = Settings::default();
        settings.set(wan, "accept_ra", "2")?;
        settings.set(wan, "autoconf", "1")?;
        forwarding(&mut settings, wan)?;
        if !multi {
            settings.set(lan, "accept_ra", "0")?;
            forwarding(&mut settings, lan)?;
        }
        let state = Arc::new(State::default());
        let worker_state = state.clone();
        let wan = wan.to_owned();
        let lan = lan.to_owned();
        let mut random = fs::File::open("/dev/urandom")?;
        let worker = thread::Builder::new()
            .name("ipv6-pd".into())
            .spawn(move || {
                let state = worker_state;
                let advertise = |pd: Delegation| {
                    if let Err(e) = ra.send_to(&pd.ra(), downstream) {
                        tracing::warn!(%e,"LAN RA failed")
                    }
                };
                let mut route = SourceRoute::default();
                let withdraw = |pd: Delegation, route: &mut SourceRoute| {
                    let owned = device.owned().unwrap_or_else(|e| {
                        tracing::error!(%e,%wan,"WAN identity unknown");
                        state.cleanup_failed.store(true, Ordering::Release);
                        false
                    });
                    if pd.prefix_len == 128 {
                        if !owned {
                            return;
                        }
                        if let Err(e) = pd.address(&wan, false) {
                            state.cleanup_failed.store(true, Ordering::Release);
                            tracing::error!(%e, %wan, "WAN address cleanup failed");
                        }
                        return;
                    }
                    if owned
                        && let Err(e) = crate::ownct::quarantine_v6(&wan, order)
                        && !matches!(e.raw_os_error(), Some(libc::ENODEV | libc::ENXIO))
                    {
                        state.cleanup_failed.store(true, Ordering::Release);
                        tracing::error!(%e,"IPv6 quarantine failed")
                    }
                    if owned && let Err(e) = route.sync(&wan, None) {
                        state.cleanup_failed.store(true, Ordering::Release);
                        tracing::error!(%e,%wan,"IPv6 route withdrawal failed");
                    }
                    let mut packet = pd.aged(u32::MAX).ra();
                    // All uplinks share this router. Deprecate only this PIO.
                    let mut claimed = prefixes.as_ref().map(|p| p.lock().unwrap());
                    if let Some(set) = &mut claimed
                        && set.iter().any(|p| *p != pd.prefix)
                    {
                        packet[6..8].copy_from_slice(&90u16.to_be_bytes());
                    }
                    if let Err(e) = ra.send_to(&packet, downstream) {
                        tracing::warn!(%e,"LAN RA withdrawal failed");
                    }
                    if let Err(e) = pd.address(&lan, false) {
                        state.cleanup_failed.store(true, Ordering::Release);
                        tracing::error!(%e, %lan, "LAN address cleanup failed");
                    }
                    if let Some(set) = &mut claimed {
                        set.remove(&pd.prefix);
                    }
                    *state.current.lock().unwrap() = None;
                };
                let mut leased: Option<Offer> = None;
                let mut selected = None;
                let mut since = Instant::now();
                let mut next_ra = since;
                let mut initial_repeats = 0u8;
                let mut next_tx = since;
                let mut started = since;
                let mut kind = 0;
                let mut xid = [0; 3];
                let mut delay = 1;
                let mut buf = [0; 8192];
                while !state.stop.load(Ordering::Acquire) && device.owned().unwrap_or(false) {
                    let now = Instant::now();
                    let age = since.elapsed().as_secs() as u32;
                    if let Some(o) = &mut leased {
                        for slot in [&mut o.pd, &mut o.na] {
                            if slot.is_some_and(|v| v.valid_secs <= age) {
                                withdraw(slot.take().unwrap(), &mut route);
                            }
                        }
                        if o.pd.is_none() && o.na.is_none() {
                            leased = None;
                        } else if let Some(pd) = o.pd
                            && now >= next_ra
                        {
                            if multi && let Err(e) = route.sync(&wan, Some(pd.prefix)) {
                                tracing::warn!(%e,%wan,"IPv6 route lost");
                                withdraw(pd, &mut route);
                                o.pd = None;
                            } else {
                                advertise(pd.aged(age));
                            }
                            // A client still bringing its link up may miss the first
                            // multicast. Send three initial RAs at four-second spacing
                            // before resuming the steady cadence (RFC 4861 §6.2.4).
                            let interval = if route.missing_since.is_some() {
                                1
                            } else if initial_repeats > 0 {
                                initial_repeats -= 1;
                                4
                            } else {
                                15
                            };
                            next_ra = now + Duration::from_secs(interval);
                        }
                    }
                    if selected.is_some() && started.elapsed().as_secs() >= 60 {
                        selected = None
                    }
                    let phase = match &leased {
                        Some(o) if age >= o.rebind => 6,
                        Some(o) if age >= o.renew => 5,
                        Some(_) => 0,
                        None if selected.is_some() => 3,
                        None => 1,
                    };
                    if phase != kind {
                        kind = phase;
                        started = now;
                        next_tx = now;
                        delay = 1;
                        if random.read_exact(&mut xid).is_err() {
                            break;
                        }
                    }
                    let chosen = leased.as_ref().or(selected.as_ref());
                    if kind != 0 && now >= next_tx {
                        let data = packet(
                            kind,
                            xid,
                            &client,
                            chosen,
                            (started.elapsed().as_millis() / 10).min(65535) as u16,
                        );
                        if let Err(e) = dhcp.send_to(&data, upstream) {
                            tracing::warn!(%e,"DHCPv6 send failed")
                        }
                        next_tx = now + Duration::from_secs(delay);
                        delay = (delay * 2).min(30)
                    }
                    let Ok((n, src)) = dhcp.recv_from(&mut buf) else {
                        continue;
                    };
                    if !device.owned().unwrap_or(false) {
                        break;
                    }
                    if kind == 0 || src.port() != 547 || n == buf.len() {
                        continue;
                    }
                    let received = Instant::now();
                    let mut previous = chosen.cloned();
                    if kind >= 5
                        && let Some(old) = &mut previous
                    {
                        let age = received.duration_since(since).as_millis().div_ceil(1000) as u32;
                        for v in [&mut old.pd, &mut old.na].into_iter().flatten() {
                            *v = v.aged(age)
                        }
                    }
                    let Some(mut o) = parse(&buf[..n], kind, xid, &client, previous.as_ref())
                    else {
                        continue;
                    };
                    if kind == 1 {
                        selected = Some(o);
                        continue;
                    }
                    for (slot, old, dev) in [
                        (&mut o.pd, leased.as_ref().and_then(|x| x.pd), &lan),
                        (&mut o.na, leased.as_ref().and_then(|x| x.na), &wan),
                    ] {
                        if let Some(v) = old
                            && slot.is_none_or(|new| new.prefix != v.prefix)
                        {
                            withdraw(v, &mut route);
                        }
                        if let Some(v) = *slot
                            && v.prefix_len != 128
                            && old.is_none_or(|p| p.prefix != v.prefix)
                            && let Some(prefixes) = &prefixes
                            && !prefixes.lock().unwrap().insert(v.prefix)
                        {
                            tracing::warn!(%wan,"duplicate LAN prefix on another uplink");
                            *slot = None;
                        }
                        if let Some(v) = *slot
                            && v.prefix_len != 128
                            && old.is_none_or(|p| p.prefix != v.prefix)
                            && let Err(e) = (if multi {
                                route.sync(&wan, Some(v.prefix))
                            } else {
                                Ok(())
                            })
                            .and_then(|()| crate::ownct::install_v6(&wan, v.prefix, order))
                        {
                            tracing::error!(%e,"IPv6 policy install failed");
                            if let Some(prefixes) = &prefixes {
                                prefixes.lock().unwrap().remove(&v.prefix);
                            }
                            if route.sync(&wan, None).is_err() {
                                state.cleanup_failed.store(true, Ordering::Release);
                            }
                            *slot = None;
                        }
                        if let Some(v) = *slot
                            && let Err(e) = v.address(dev, true)
                        {
                            tracing::warn!(%e,%dev,"IPv6 lease install failed");
                            withdraw(v, &mut route);
                            *slot = None;
                        }
                    }
                    selected = None;
                    kind = 0;
                    since = received;
                    if o.pd.map(|v| v.prefix)
                        != leased.as_ref().and_then(|old| old.pd.map(|v| v.prefix))
                    {
                        initial_repeats = 2;
                    }
                    next_ra = since;
                    *state.current.lock().unwrap() = o.pd.map(|pd| (pd, since));
                    leased = (o.pd.is_some() || o.na.is_some()).then_some(o);
                }
                if let Some(old) = leased {
                    for v in old.pd.into_iter().chain(old.na) {
                        withdraw(v, &mut route)
                    }
                }
            })?;
        Ok(Self {
            state,
            worker: Some(worker),
            settings,
            policy: Some(policy),
        })
    }
}
#[cfg(test)]
pub(crate) fn isolated(name: &str) -> bool {
    if std::env::var_os("LOIMI_CHILD_NETNS").is_none() {
        assert!(
            Command::new("unshare")
                .arg("-Urn")
                .arg(std::env::current_exe().unwrap())
                .args(["--ignored", name])
                .env("LOIMI_CHILD_NETNS", "1")
                .status()
                .unwrap()
                .success()
        );
        return false;
    }
    // SAFETY: create a new network namespace for this thread even if the marker was inherited.
    assert_eq!(unsafe { libc::unshare(libc::CLONE_NEWNET) }, 0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires unshare -Urn and iproute2"]
    fn isolated_pd_routes() {
        if !isolated("isolated_pd_routes") {
            return;
        }
        let mut paths = [SourceRoute::default(), SourceRoute::default()];
        let mut sockets = Vec::new();
        for (i, path) in paths.iter_mut().enumerate() {
            let dev = format!("wan{i}");
            for args in [
                format!("link add {dev} type dummy"),
                format!("link set {dev} up"),
                format!("-6 route append default via fe80::1 dev {dev} proto ra"),
            ] {
                assert!(
                    Command::new("ip")
                        .args(args.split_whitespace())
                        .status()
                        .unwrap()
                        .success()
                );
            }
            sockets.push(dhcp_socket(&dev).unwrap());
            path.sync(&dev, Some(format!("2001:db8:{i}::").parse().unwrap()))
                .unwrap();
        }
        let mut weighted = WeightedDefault::default();
        weighted.sync(&[("wan0", 1), ("wan1", 256)]).unwrap();
        assert!(
            defaults()
                .unwrap()
                .iter()
                .any(|r| r["nexthops"][1]["weight"] == 256)
        );
        for args in ["link add lan0 type dummy", "link set lan0 up"] {
            assert!(
                Command::new("ip")
                    .args(args.split_whitespace())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        for i in 0..2 {
            let out = Command::new("ip")
                .args([
                    "-6",
                    "-j",
                    "route",
                    "get",
                    "2001:db8:ff::1",
                    "from",
                    &format!("2001:db8:{i}::3"),
                    "iif",
                    "lan0",
                ])
                .output()
                .unwrap();
            assert!(out.status.success());
            let routes: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(routes[0]["dev"], format!("wan{i}"));
        }
        weighted.sync(&[("wan1", 256)]).unwrap();
        assert!(
            defaults()
                .unwrap()
                .iter()
                .any(|r| r["metric"] == 42 && r["dev"] == "wan1")
        );
        weighted.sync(&[]).unwrap();
        paths[0]
            .sync("wan0", Some("2001:db8:2::".parse().unwrap()))
            .unwrap();
        paths[1].sync("wan1", None).unwrap();
        let routes = defaults().unwrap();
        let active: Vec<_> = routes.iter().filter(|r| r.get("from").is_some()).collect();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0]["from"], "2001:db8:2::/64");
        assert_eq!(active[0]["dev"], "wan0");
        paths[0].sync("wan0", None).unwrap();
        assert!(defaults().unwrap().iter().all(|r| r["protocol"] == "ra"));
        let mut settings = Settings::default();
        let path = "/proc/sys/net/ipv6/conf/wan0/accept_ra";
        let value = if fs::read_to_string(path).unwrap().trim() == "2" {
            "0"
        } else {
            "2"
        };
        settings.set("wan0", "accept_ra", value).unwrap();
        weighted.sync(&[("wan0", 1)]).unwrap();
        for args in ["link del wan0", "link add wan0 type dummy"] {
            assert!(
                Command::new("ip")
                    .args(args.split_whitespace())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        for args in [
            "link set wan0 up",
            "-6 route add default via fe80::1 dev wan0 proto 196 metric 42",
        ] {
            assert!(
                Command::new("ip")
                    .args(args.split_whitespace())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        weighted.sync(&[]).unwrap();
        assert!(
            defaults()
                .unwrap()
                .iter()
                .any(|r| r["metric"] == 42 && r["dev"] == "wan0")
        );
        fs::write(path, value).unwrap();
        settings.restore().unwrap();
        assert_eq!(fs::read_to_string(path).unwrap().trim(), value);
    }
    fn reply() -> Vec<u8> {
        let mut b = vec![2, 1, 2, 3];
        put(&mut b, 1, b"test");
        put(&mut b, 2, b"server");
        let mut ia = IAID.to_vec();
        ia.extend([0; 8]);
        let mut p = vec![0, 0, 0, 100, 0, 0, 0, 200, 56];
        p.extend("2001:db8::".parse::<Ipv6Addr>().unwrap().octets());
        put(&mut ia, 26, &p);
        put(&mut b, 25, &ia);
        b
    }
    #[test]
    fn renumber_and_withdraw() {
        let mut b = reply();
        let mut na = IAID.to_vec();
        na.extend([0; 8]);
        let mut addr = "2001:db8:1::2"
            .parse::<Ipv6Addr>()
            .unwrap()
            .octets()
            .to_vec();
        addr.extend([0, 0, 0, 30, 0, 0, 0, 60]);
        put(&mut na, 5, &addr);
        put(&mut b, 3, &na);
        let old = parse(&b, 1, [1, 2, 3], b"test", None).unwrap();
        assert_eq!(old.renew, 15);
        assert_eq!(old.na.unwrap().prefix_len, 128);
        let mut msg = packet(5, [1, 2, 3], b"test", Some(&old), 0);
        msg[0] = 7;
        let empty = parse(&msg, 5, [1, 2, 3], b"test", Some(&old)).unwrap();
        assert!(empty.na.is_none() && empty.pd.is_none());
        let n = msg.len() - option(&msg[4..], 25).unwrap().len();
        let mut pd = msg.split_off(n);
        msg.truncate(n - 4);
        let mut replacement = pd[16..].to_vec();
        replacement[3] = 50;
        replacement[7] = 100;
        replacement[14] = 1;
        put(&mut pd, 26, &replacement);
        put(&mut msg, 25, &pd);
        let new = parse(&msg, 5, [1, 2, 3], b"test", Some(&old)).unwrap();
        assert_ne!(new.pd.unwrap().prefix, old.pd.unwrap().prefix);
        assert!(new.na.is_none());
    }
    #[test]
    fn exchanges() {
        let b = reply();
        let o = parse(&b, 1, [1, 2, 3], b"test", None).unwrap();
        assert_eq!((o.renew, o.rebind), (50, 80));
        for kind in [3, 5, 6] {
            let msg = packet(kind, [4, 5, 6], b"test", Some(&o), 0);
            assert_eq!(option(&msg[4..], 2).is_some(), kind != 6);
            assert!(option(&msg[4..], 25).is_some())
        }
    }
    #[test]
    fn reject_invalid() {
        let mut b = reply();
        for n in 0..b.len() {
            assert!(parse(&b[..n], 1, [1, 2, 3], b"test", None).is_none())
        }
        assert!(parse(&b, 1, [1, 2, 4], b"test", None).is_none());
        *b.last_mut().unwrap() = 1;
        assert!(parse(&b, 1, [1, 2, 3], b"test", None).is_none())
    }
    #[test]
    fn omitted_pd_keeps_renewal_deadline() {
        let mut old = parse(&reply(), 1, [1, 2, 3], b"test", None).unwrap();
        old.pd = old.pd.map(|pd| pd.aged(160));
        let mut msg = vec![7, 1, 2, 3];
        put(&mut msg, 1, b"test");
        put(&mut msg, 2, b"server");
        let retained = parse(&msg, 5, [1, 2, 3], b"test", Some(&old)).unwrap();
        assert_eq!((retained.renew, retained.rebind), (20, 32));
        assert_eq!(retained.pd.unwrap().valid_secs, 40);
        for _ in 0..2 {
            put(&mut msg, 25, &[0; 12]);
        }
        assert!(parse(&msg, 5, [1, 2, 3], b"test", Some(&old)).is_none());
    }
    #[test]
    fn lifetime() {
        let pd = parse(&reply(), 1, [1, 2, 3], b"test", None)
            .unwrap()
            .pd
            .unwrap();
        let ra = pd.aged(110).ra();
        assert_eq!(&ra[16..20], &[3, 4, 64, 192]);
        assert_eq!(number(&ra[20..]), Some(90));
        assert_eq!(number(&ra[24..]), Some(0));
        let expired = pd.aged(210).ra();
        assert_eq!(&expired[6..8], &[0; 2]);
        assert_eq!(&expired[20..28], &[0; 8]);
    }
    #[test]
    fn external_metric_42_is_preserved() {
        let own = serde_json::json!({"dst":"default","dev":"wan0","gateway":"fe80::1",
            "protocol":"196","metric":42});
        let foreign = serde_json::json!({"dst":"default","dev":"eth0","gateway":"fe80::2",
            "protocol":"static","metric":42});
        let sourced = serde_json::json!({"dst":"default","from":"2001:db8:1::/64",
            "dev":"wan0","gateway":"fe80::2","protocol":"static","metric":42});
        assert!(!weighted_conflict(&[own.clone()], |_| true));
        assert!(weighted_conflict(&[foreign.clone()], |_| false));
        assert!(weighted_conflict(&[foreign, own.clone()], |r| r == &own));
        // Source-specific routes and other metrics are not the weighted default.
        assert!(!weighted_conflict(&[sourced], |_| false));
    }
}
