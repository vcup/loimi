//! Native DHCPv4 on a dedicated Linux Ethernet interface.
use crate::Error;
use std::{
    io::{self, Read},
    net::Ipv4Addr,
    os::fd::{AsRawFd, FromRawFd},
    process::Command,
};
use tokio::{
    net::UdpSocket,
    sync::watch,
    time::{Duration, Instant, sleep_until, timeout_at},
};
mod packet;
mod wire;
use wire::{Reply, Request};
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct Lease {
    pub address: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub server: Ipv4Addr,
    pub lease_seconds: u32,
    pub renew_seconds: u32,
    pub rebind_seconds: u32,
}
fn err(e: impl std::fmt::Display) -> Error {
    Error::new("dhcp_client", e.to_string())
}
fn xid() -> io::Result<[u8; 4]> {
    let mut bytes = [0; 4];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}
struct Client {
    socket: UdpSocket,
    ifindex: u32,
    mac: [u8; 6],
}
impl Client {
    fn open(interface: &str) -> Result<Self, Error> {
        if interface.is_empty()
            || interface.len() >= libc::IFNAMSIZ
            || interface.starts_with('-')
            || !interface
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return Err(err("invalid interface"));
        }
        let ifindex = link_index(interface)?.ok_or_else(|| err("WAN interface disappeared"))?;
        let mac = std::fs::read_to_string(format!("/sys/class/net/{interface}/address"))
            .map_err(err)?
            .trim()
            .split(':')
            .map(|s| u8::from_str_radix(s, 16))
            .collect::<Result<Vec<_>, _>>()
            .map_err(err)?
            .try_into()
            .map_err(|_| err("expected ethernet MAC"))?;
        let name = std::ffi::CString::new(interface).map_err(err)?;
        // SAFETY: transfer the fresh descriptor exactly once, pass live buffers with their actual sizes.
        let socket = unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
            if fd < 0 {
                return Err(err(io::Error::last_os_error()));
            }
            let socket = std::net::UdpSocket::from_raw_fd(fd);
            let mut addr: libc::sockaddr_in = std::mem::zeroed();
            addr.sin_family = libc::AF_INET as _;
            addr.sin_port = 68u16.to_be();
            if libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                name.as_ptr().cast(),
                name.as_bytes_with_nul().len() as _,
            ) != 0
                || libc::bind(fd, std::ptr::addr_of!(addr).cast(), size_of_val(&addr) as _) != 0
            {
                return Err(err(io::Error::last_os_error()));
            }
            socket
        };
        if link_index(interface)? != Some(ifindex) {
            return Err(err("WAN interface identity changed"));
        }
        socket.set_nonblocking(true).map_err(err)?;
        Ok(Self {
            ifindex,
            socket: UdpSocket::from_std(socket).map_err(err)?,
            mac,
        })
    }
    async fn exchange(
        &self,
        id: [u8; 4],
        req: Request,
        dest: Ipv4Addr,
        expected: Option<Ipv4Addr>,
        end: Instant,
    ) -> Option<Reply> {
        let receive = async {
            let request = wire::packet(self.mac, id, req);
            if dest == Ipv4Addr::BROADCAST {
                return packet::exchange(self.ifindex, &request, self.mac, id, req, expected).await;
            }
            self.socket.send_to(&request, (dest, 67)).await?;
            let mut buf = [0; 4096];
            loop {
                let (n, peer) = self.socket.recv_from(&mut buf).await?;
                if peer.port() == 67
                    && let Some(reply) = wire::parse(&buf[..n], self.mac, id, req, expected)
                {
                    return Ok::<_, io::Error>(reply);
                }
                tokio::task::yield_now().await;
            }
        };
        match timeout_at(end, receive).await {
            Ok(Ok(reply)) => Some(reply),
            Ok(Err(e)) => {
                tracing::warn!(%e,"DHCP exchange failed");
                sleep_until(end).await;
                None
            }
            Err(_) => None,
        }
    }
    async fn acquire(&self) -> Result<(Lease, Instant), Error> {
        let mut delay = 4;
        loop {
            let id = xid().map_err(err)?;
            let end = Instant::now() + Duration::from_secs(delay);
            delay = (delay * 2).min(64);
            if let Some(Reply::Offer(ip, s)) = self
                .exchange(id, Request::Discover, Ipv4Addr::BROADCAST, None, end)
                .await
            {
                let sent = Instant::now();
                if let Some(Reply::Ack(l)) = self
                    .exchange(
                        id,
                        Request::Select(ip, s),
                        Ipv4Addr::BROADCAST,
                        Some(s),
                        sent + Duration::from_secs(4),
                    )
                    .await
                {
                    return Ok((l, sent));
                }
                sleep_until(end).await;
            }
        }
    }
    async fn renew(&self, l: &Lease, start: Instant) -> Result<Option<(Lease, Instant)>, Error> {
        let at = |n: u32| start + Duration::from_secs(n.into());
        sleep_until(at(l.renew_seconds)).await;
        let id = xid().map_err(err)?;
        for (server, end) in [
            (Some(l.server), at(l.rebind_seconds)),
            (None, at(l.lease_seconds)),
        ] {
            while Instant::now() < end {
                let sent = Instant::now();
                if sent >= end {
                    break;
                }
                let retry = (sent + (end - sent) / 2)
                    .max(sent + Duration::from_secs(1))
                    .min(end);
                match self
                    .exchange(
                        id,
                        Request::Renew(l.address),
                        server.unwrap_or(Ipv4Addr::BROADCAST),
                        server,
                        retry,
                    )
                    .await
                {
                    Some(Reply::Ack(next)) => return Ok(Some((next, sent))),
                    Some(Reply::Nak) => return Ok(None),
                    _ => {}
                }
            }
        }
        Ok(None)
    }
    async fn release(&self, l: &Lease) -> Result<(), Error> {
        self.socket
            .send_to(
                &wire::packet(
                    self.mac,
                    xid().map_err(err)?,
                    Request::Release(l.address, l.server),
                ),
                (l.server, 67),
            )
            .await
            .map_err(err)?;
        Ok(())
    }
}
fn lifetime(seconds: u32, elapsed: Duration) -> Result<String, Error> {
    if seconds == u32::MAX {
        return Ok("forever".into());
    }
    let remaining = u64::from(seconds).saturating_sub(elapsed.as_secs());
    if remaining == 0 {
        return Err(err("lease expired before installation"));
    }
    Ok(remaining.to_string())
}
#[test]
fn renewal_uses_new_lease_clock() {
    assert_eq!(lifetime(60, Duration::from_secs(30)).unwrap(), "30");
    assert_eq!(lifetime(120, Duration::from_millis(300)).unwrap(), "120");
    assert!(lifetime(60, Duration::from_secs(60)).is_err());
    assert_eq!(
        lifetime(u32::MAX, Duration::from_secs(90)).unwrap(),
        "forever"
    );
}
const DHCP_METRIC: &str = "4243";

fn ip(args: &[&str]) -> Result<Vec<u8>, Error> {
    let out = Command::new("ip")
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .map_err(err)?;
    // The kernel may expire the address and dependent routes before cleanup.
    let missing = args.get(1) == Some(&"del")
        && matches!(
            String::from_utf8_lossy(&out.stderr).trim(),
            "RTNETLINK answers: Cannot assign requested address"
                | "RTNETLINK answers: No such process"
                | "Error: ipv4: Address not found."
        );
    if out.status.success() || missing {
        Ok(out.stdout)
    } else {
        Err(err(String::from_utf8_lossy(&out.stderr)))
    }
}
struct Installed<'a> {
    interface: &'a str,
    ifindex: Option<u32>,
    leases: &'a watch::Sender<Option<Lease>>,
    manage_default: bool,
    current: Option<Lease>,
    // True only when this client successfully added its own DHCP default.
    // A foreign route with the same identity is never adopted or deleted.
    route_owned: bool,
}
impl Installed<'_> {
    fn same_link(&self) -> Result<bool, Error> {
        match self.ifindex {
            Some(index) => Ok(link_index(self.interface)? == Some(index)),
            None => Ok(true),
        }
    }
    fn clear(&mut self) -> Result<(), Error> {
        if self.current.is_some()
            && !self
                .same_link()
                .map_err(|e| cleanup_error("check interface identity", e))?
        {
            // Do not touch a replacement, or claim cleanup succeeded if the device was renamed.
            self.leases.send_replace(None);
            self.current = None;
            return Err(cleanup_error(
                "remove lease",
                err("WAN interface identity changed"),
            ));
        }
        self.clear_with(|args| ip(args).map(|_| ()))
    }
    fn clear_with(&mut self, ip: impl FnMut(&[&str]) -> Result<(), Error>) -> Result<(), Error> {
        let mut ip = ip;
        let route_owned = std::mem::take(&mut self.route_owned);
        self.leases.send_replace(None);
        let Some(l) = self.current.take() else {
            return Ok(());
        };
        let route = if let Some(g) = l.gateway.filter(|_| self.manage_default && route_owned) {
            ip(&[
                "route",
                "del",
                "default",
                "via",
                &g.to_string(),
                "dev",
                self.interface,
                "proto",
                "dhcp",
                "metric",
                DHCP_METRIC,
            ])
        } else {
            Ok(())
        };
        let addr = ip(&[
            "addr",
            "del",
            &format!("{}/{}", l.address, l.prefix),
            "dev",
            self.interface,
        ]);
        route
            .map_err(|e| cleanup_error("remove default route", e))
            .and(addr.map_err(|e| cleanup_error("remove address", e)))
    }
    fn apply(&mut self, l: &Lease, start: Instant) -> Result<(), Error> {
        if !self.same_link()? {
            return Err(err("WAN interface identity changed"));
        }
        self.apply_with(l, start, |args| ip(args).map(|_| ()))
    }
    fn apply_with(
        &mut self,
        l: &Lease,
        start: Instant,
        mut ip: impl FnMut(&[&str]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let refresh = self.current.as_ref().is_some_and(|old| {
            (old.address, old.prefix) == (l.address, l.prefix)
                && (!self.manage_default || old.gateway == l.gateway)
        });
        if !refresh {
            self.clear_with(&mut ip)?;
        }
        let remaining = lifetime(l.lease_seconds, start.elapsed())?;
        ip(&[
            "addr",
            if refresh { "replace" } else { "add" },
            &format!("{}/{}", l.address, l.prefix),
            "dev",
            self.interface,
            "valid_lft",
            &remaining,
            "preferred_lft",
            &remaining,
        ])?;
        if !refresh {
            self.current = Some(Lease {
                gateway: None,
                ..l.clone()
            });
            if let Some(g) = l.gateway.filter(|_| self.manage_default) {
                match ip(&[
                    "route",
                    "add",
                    "default",
                    "via",
                    &g.to_string(),
                    "dev",
                    self.interface,
                    "proto",
                    "dhcp",
                    "metric",
                    DHCP_METRIC,
                ]) {
                    Ok(()) => self.route_owned = true,
                    Err(error) => {
                        // A foreign sender may already hold this route identity.
                        // Keep the lease and address: the gateway must not exit
                        // because an operator's default route is present.
                        tracing::warn!(%error, interface = self.interface,
                            "DHCP default route was not installed; preserving existing routes");
                    }
                }
            }
        }
        self.current = Some(l.clone());
        self.leases.send_replace(Some(l.clone()));
        Ok(())
    }
}
fn restore_default(
    interface: &str,
    gateway: Ipv4Addr,
    mut ip: impl FnMut(&[&str]) -> Result<Vec<u8>, Error>,
) -> Result<(), Error> {
    let routes = ip(&[
        "-j", "-4", "route", "show", "table", "main", "exact", "default",
    ])?;
    let routes: Vec<serde_json::Value> = serde_json::from_slice(&routes).map_err(err)?;
    let own = routes.iter().any(|r| {
        r["dst"] == "default"
            && r["dev"] == interface
            && r["protocol"] == "dhcp"
            && r["metric"] == DHCP_METRIC.parse::<u32>().unwrap()
            && r["gateway"] == gateway.to_string()
    });
    if !own {
        ip(&[
            "route",
            "add",
            "default",
            "via",
            &gateway.to_string(),
            "dev",
            interface,
            "proto",
            "dhcp",
            "metric",
            DHCP_METRIC,
        ])?;
    }
    Ok(())
}

#[test]
fn restores_own_default_next_to_external_routes() {
    for (routes, expected) in [
        (b"[]".as_slice(), 2),
        (br#"[{"dev":"external"}]"#.as_slice(), 2),
        (br#"[{"dst":"default","dev":"test-no-device","protocol":"dhcp","metric":4243,"gateway":"192.0.2.1"}]"#.as_slice(), 1),
    ] {
        let mut writes = 0;
        restore_default("test-no-device", Ipv4Addr::new(192, 0, 2, 1), |args| {
            writes += 1;
            if writes == 1 {
                return Ok(routes.to_vec());
            }
            assert_eq!(
                args,
                [
                    "route",
                    "add",
                    "default",
                    "via",
                    "192.0.2.1",
                    "dev",
                    "test-no-device",
                    "proto",
                    "dhcp",
                    "metric",
                    DHCP_METRIC
                ]
            );
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(writes, expected);
    }
}

impl Drop for Installed<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.clear() {
            tracing::warn!(%e,"DHCP cleanup failed")
        }
    }
}
#[test]
fn client_future_is_send() {
    fn check<T: Send + 'static>(_: T) {}
    let (_, shutdown) = watch::channel(false);
    let (leases, _) = watch::channel(None);
    check(run("wan0", shutdown, leases));
}

/// Check for an offer without requesting a lease or changing local routes.
pub async fn probe(interface: &str) -> Result<bool, Error> {
    let client = Client::open(interface)?;
    let end = Instant::now() + Duration::from_secs(4);
    Ok(matches!(
        client
            .exchange(
                xid().map_err(err)?,
                Request::Discover,
                Ipv4Addr::BROADCAST,
                None,
                end
            )
            .await,
        Some(Reply::Offer(..))
    ))
}

/// Caller raises the dedicated interface and consumes the published DNS list.
pub async fn run(
    interface: &str,
    shutdown: watch::Receiver<bool>,
    leases: watch::Sender<Option<Lease>>,
) -> Result<(), Error> {
    run_inner(interface, shutdown, leases, true).await
}

/// Publish the full lease and manage only its address. The caller owns default routes.
pub async fn run_address_only(
    interface: &str,
    shutdown: watch::Receiver<bool>,
    leases: watch::Sender<Option<Lease>>,
) -> Result<(), Error> {
    run_inner(interface, shutdown, leases, false).await
}

async fn run_inner(
    interface: &str,
    mut shutdown: watch::Receiver<bool>,
    leases: watch::Sender<Option<Lease>>,
    manage_default: bool,
) -> Result<(), Error> {
    let client = Client::open(interface)?;

    let mut state = Installed {
        interface,
        ifindex: Some(client.ifindex),
        leases: &leases,
        manage_default,
        current: None,
        route_owned: false,
    };
    let result = async {
        loop {
            let epoch = tokio::select! {
                biased;
                _ = async { let _ = shutdown.wait_for(|v| *v).await; } => return Ok(()),
                up = wait_carrier(interface, client.ifindex, None) => up?,
            };
            tokio::select! {
                biased;
                changed = wait_carrier(interface, client.ifindex, Some(epoch)) => {
                    changed?;
                    state.clear()?;
                }
                _ = async { let _ = shutdown.wait_for(|v| *v).await; } => {
                    let release = match &state.current {
                        Some(l) if state.same_link()? && carrier(interface).map_err(|e| cleanup_error("release carrier check", e))? == Some(epoch) => client.release(l).await,
                        _ => Ok(()),
                    };
                    return release.map_err(|e| cleanup_error("release", e));
                }
                result = maintain(&client, &mut state, epoch) => result?,
            }
        }
    }.await;
    // A failed apply can leave an address installed without its route.
    // Roll it back before reporting whether switching WANs is safe.
    state.clear().and(result)
}

fn cleanup_error(action: &str, cause: Error) -> Error {
    Error::new("wan_cleanup", format!("DHCP {action}: {cause}"))
}

#[test]
fn address_only_renews_and_clears_without_routes() {
    let (leases, rx) = watch::channel(None);
    let mut state = Installed {
        interface: "test-no-device",
        ifindex: None,
        leases: &leases,
        manage_default: false,
        current: None,
        route_owned: false,
    };
    let mut lease = Lease {
        address: Ipv4Addr::LOCALHOST,
        prefix: 24,
        gateway: None,
        dns: vec![],
        server: Ipv4Addr::LOCALHOST,
        lease_seconds: 60,
        renew_seconds: 30,
        rebind_seconds: 50,
    };
    let mut commands = Vec::new();
    let mut record = |args: &[&str]| {
        commands.push(args[..2].join(" "));
        Ok(())
    };
    for n in [1, 2] {
        lease.gateway = Some(Ipv4Addr::new(192, 0, 2, n));
        lease.dns = vec![Ipv4Addr::new(192, 0, 2, n + 2)];
        state
            .apply_with(&lease, Instant::now(), &mut record)
            .unwrap();
        let published = rx.borrow();
        let current = published.as_ref().unwrap();
        assert_eq!(current.gateway, lease.gateway);
        assert_eq!(current.dns, lease.dns);
    }
    state.clear_with(record).unwrap();
    assert!(rx.borrow().is_none());
    assert_eq!(commands, ["addr add", "addr replace", "addr del"]);
}

#[test]
fn incomplete_cleanup_blocks_switch() {
    let lease = Lease {
        address: Ipv4Addr::LOCALHOST,
        prefix: 24,
        gateway: Some(Ipv4Addr::LOCALHOST),
        dns: vec![],
        server: Ipv4Addr::LOCALHOST,
        lease_seconds: 60,
        renew_seconds: 30,
        rebind_seconds: 50,
    };
    for failed in ["route", "addr"] {
        let (leases, rx) = watch::channel(Some(lease.clone()));
        let mut state = Installed {
            interface: "wan0",
            ifindex: None,
            leases: &leases,
            manage_default: true,
            current: Some(lease.clone()),
            route_owned: true,
        };
        let mut attempts = Vec::new();
        let rollback = state.clear_with(|args| {
            attempts.push(args[0].to_owned());
            if args[0] == failed {
                Err(err("denied"))
            } else {
                Ok(())
            }
        });
        assert_eq!(attempts, ["route", "addr"]);
        assert!(rx.borrow().is_none());
        assert_eq!(rollback.unwrap_err().stage(), "wan_cleanup");
    }
}

#[test]
fn foreign_default_identity_is_not_adopted_or_removed() {
    use std::cell::RefCell;
    let (leases, _rx) = watch::channel(None);
    let lease = Lease {
        address: Ipv4Addr::new(192, 0, 2, 2),
        prefix: 24,
        gateway: Some(Ipv4Addr::new(192, 0, 2, 1)),
        dns: vec![],
        server: Ipv4Addr::new(192, 0, 2, 1),
        lease_seconds: 60,
        renew_seconds: 30,
        rebind_seconds: 50,
    };
    let mut state = Installed {
        interface: "wan0",
        ifindex: None,
        leases: &leases,
        manage_default: true,
        current: None,
        route_owned: false,
    };
    // The kernel refuses the add because a foreign sender owns the DHCP
    // identity. Keep the lease and address; the gateway must keep running and
    // must not later delete that foreign route.
    let commands = RefCell::new(Vec::new());
    state
        .apply_with(&lease, Instant::now(), |args| {
            commands.borrow_mut().push(args.join(" "));
            if args[0] == "route" {
                Err(err("RTNETLINK answers: File exists"))
            } else {
                Ok(())
            }
        })
        .unwrap();
    assert!(state.current.is_some());
    assert!(commands.borrow().iter().any(|c| c.starts_with("addr add")));
    state
        .clear_with(|args| {
            commands.borrow_mut().push(args.join(" "));
            Ok(())
        })
        .unwrap();
    // Cleanup removes only our address; the foreign route is left untouched.
    let commands = commands.borrow();
    assert!(commands.iter().any(|c| c.starts_with("addr del")));
    assert!(
        !commands.iter().any(|c| c.starts_with("route del")),
        "{commands:?}"
    );
}

fn link_index(interface: &str) -> Result<Option<u32>, Error> {
    match std::fs::read_to_string(format!("/sys/class/net/{interface}/ifindex")) {
        Ok(index) => index.trim().parse().map(Some).map_err(err),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

// The counter catches a complete down/up cycle between samples. Read it first
// so a concurrent flap cannot silently extend the previous lease.
fn carrier(interface: &str) -> Result<Option<u64>, Error> {
    let base = format!("/sys/class/net/{interface}");
    let changes = std::fs::read_to_string(format!("{base}/carrier_changes"))
        .map_err(err)?
        .trim()
        .parse()
        .map_err(err)?;
    match std::fs::read_to_string(format!("{base}/carrier")) {
        Ok(s) if s.trim() == "1" => Ok(Some(changes)),
        Ok(s) if s.trim() == "0" => Ok(None),
        Ok(_) => Err(err("invalid carrier state")),
        // Administratively down devices return EINVAL.
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(None),
        Err(e) => Err(err(e)),
    }
}

async fn wait_carrier(interface: &str, ifindex: u32, previous: Option<u64>) -> Result<u64, Error> {
    wait_change(previous, || {
        if link_index(interface)? != Some(ifindex) {
            return Err(err("WAN interface identity changed"));
        }
        carrier(interface)
    })
    .await
}

async fn wait_change(
    previous: Option<u64>,
    mut sample: impl FnMut() -> Result<Option<u64>, Error>,
) -> Result<u64, Error> {
    loop {
        let current = sample()?;
        if current != previous {
            return Ok(current.unwrap_or_default());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test]
async fn carrier_loss_restore_and_short_flap() {
    let mut samples = [Some(1), None, Some(3), Some(5)].into_iter();
    let mut sample = || Ok(samples.next().unwrap());
    wait_change(Some(1), &mut sample).await.unwrap();
    let restored = wait_change(None, &mut sample).await.unwrap();
    assert_eq!(restored, 3);
    assert_eq!(wait_change(Some(restored), sample).await.unwrap(), 5);
}

async fn maintain(client: &Client, state: &mut Installed<'_>, epoch: u64) -> Result<(), Error> {
    let mut next = Some(client.acquire().await?);
    while let Some((lease, start)) = next {
        if carrier(state.interface)? != Some(epoch) {
            break;
        }
        state.apply(&lease, start)?;
        let renew = client.renew(&lease, start);
        tokio::pin!(renew);
        let mut reconcile = tokio::time::interval_at(
            Instant::now() + Duration::from_secs(1),
            Duration::from_secs(1),
        );
        reconcile.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        next = loop {
            tokio::select! {
                biased;
                next = &mut renew => break next?,
                _ = reconcile.tick(), if state.manage_default && lease.gateway.is_some() => {
                    if !state.same_link()? || carrier(state.interface)? != Some(epoch) {
                        break None;
                    }
                    if let Some(gateway) = lease.gateway
                        && let Err(e) = restore_default(state.interface, gateway, ip)
                    {
                        tracing::warn!(%e, interface = state.interface, "DHCP default route repair failed");
                    }
                }
            }
        };
    }
    state.clear()
}
