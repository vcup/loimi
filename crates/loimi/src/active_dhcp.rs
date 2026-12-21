use super::{Config, Error, Snapshot, combine, oneshot, serve_snapshot};
use loimi_core::{
    config::WanMode,
    dhcp_client::{Lease, run_address_only},
};
use tokio::{sync::watch, task::JoinSet};

#[derive(Clone, PartialEq, Eq)]
enum Route {
    Ppp {
        address: std::net::Ipv4Addr,
        ifindex: u64,
        dns: Vec<std::net::Ipv4Addr>,
    },
    Dhcp {
        address: String,
        gateway: std::net::Ipv4Addr,
        server: std::net::Ipv4Addr,
        dns: Vec<std::net::Ipv4Addr>,
    },
}

#[path = "active_ppp.rs"]
mod ppp;

fn route(lease: &Lease) -> Option<Route> {
    Some(Route::Dhcp {
        address: format!("{}/{}", lease.address, lease.prefix),
        gateway: lease.gateway?,
        server: lease.server,
        dns: lease.dns.clone(),
    })
}

fn project(config: &Config, routes: &[Option<Route>]) -> Config {
    let mut effective = config.clone();
    let mut learned = Vec::new();
    for (link, route) in effective.uplinks.iter_mut().zip(routes) {
        let dns: &[std::net::Ipv4Addr] = match route {
            Some(Route::Ppp { address, dns, .. }) => {
                link.wan.ppp_address = Some(*address);
                dns
            }
            Some(Route::Dhcp {
                address,
                gateway,
                server,
                dns,
            }) => {
                link.wan.mode = WanMode::Static;
                link.wan.address = Some(address.clone());
                link.wan.gateway = Some(*gateway);
                link.wan.dhcp_server = Some(*server);
                dns
            }
            None if link.wan.mode == WanMode::Static => &[],
            None => continue,
        };
        if config.lan.dns_upstreams.is_empty() {
            let servers = link
                .dns_upstreams
                .clone()
                .unwrap_or_else(|| dns.iter().map(|&ip| (ip, 53).into()).collect());
            learned.push((
                link.priority,
                link.id.as_str(),
                servers,
                &link.wan.interface,
            ));
        }
    }
    learned.sort_unstable_by_key(|&(priority, id, ..)| (priority, id));
    let mut upstreams = Vec::new();
    effective.dns.learned_devices.clear();
    for (_, _, servers, device) in learned {
        for server in servers {
            let binding = (server, device.clone());
            if !effective.dns.learned_devices.contains(&binding) {
                effective.dns.learned_devices.push(binding);
            }
            if !upstreams.contains(&server) {
                upstreams.push(server);
            }
        }
    }
    if !upstreams.is_empty() {
        effective.dns.upstreams = upstreams;
    }
    effective
        .uplinks
        .retain(|link| link.wan.mode == WanMode::Static || link.wan.ppp_address.is_some());
    // DHCP and IPCP may establish IPv4 connectivity without supplying DNS.
    effective.dns.awaiting_lease = effective.dns.upstreams.is_empty()
        && config
            .uplinks
            .iter()
            .any(|link| matches!(link.wan.mode, WanMode::Dhcp | WanMode::Pppoe));
    if effective.uplinks.is_empty() {
        effective.lan.masquerade = Some(false);
        effective.lan.wan_interface = None;
        effective.lan.source_validation = Some("off".into());
    }
    effective
}

fn dns_only(current: &Config, next: &Config) -> bool {
    let mut updated = current.clone();
    updated.dns.upstreams.clone_from(&next.dns.upstreams);
    updated
        .dns
        .learned_devices
        .clone_from(&next.dns.learned_devices);
    updated.dns.awaiting_lease = next.dns.awaiting_lease;
    updated == *next
}

#[test]
fn dns_projection_requires_stable_routes() {
    let (config, mut lease) = fixture();
    let before = project(&config, &[route(&lease), None]);
    lease.dns = vec![[192, 0, 2, 54].into()];
    let after = project(&config, &[route(&lease), None]);
    assert!(dns_only(&before, &after));
    assert!(dns_only(&after, &before));
    lease.address = [192, 0, 2, 3].into();
    let shared = project(&config, &[route(&lease), route(&lease)]);
    lease.dns.clear();
    assert!(dns_only(
        &shared,
        &project(&config, &[route(&lease), route(&lease)])
    ));
    assert!(!dns_only(&after, &project(&config, &[route(&lease), None])));
}

pub(super) async fn run(
    config: &Config,
    listener: &std::net::TcpListener,
    policy: watch::Receiver<Snapshot>,
    mut halted: oneshot::Receiver<()>,
) -> Result<(), Error> {
    let (stop, _) = watch::channel(false);
    let (updates, mut routes) = watch::channel(vec![None; config.uplinks.len()]);
    let mut leased = Vec::new();
    let mut workers = JoinSet::new();
    for (index, link) in config.uplinks.iter().enumerate() {
        if link.wan.mode == WanMode::Pppoe {
            let interface = link.wan.interface.clone();
            let credentials = link.wan.pppoe_credentials()?;
            let shutdown = stop.subscribe();
            let updates = updates.clone();
            let ipv6 = link.wan.ipv6;
            workers.spawn_blocking(move || {
                ppp::run(interface, credentials, ipv6, index, shutdown, updates)
            });
            continue;
        }
        if link.wan.mode != WanMode::Dhcp {
            continue;
        }
        let interface = link.wan.interface.clone();
        leased.push(interface.clone());
        let shutdown = stop.subscribe();
        let updates = updates.clone();
        workers.spawn(async move {
            let (tx, mut rx) = watch::channel(None);
            let client = run_address_only(&interface, shutdown, tx);
            tokio::pin!(client);
            loop {
                tokio::select! {
                    result = &mut client => return result,
                    changed = rx.changed() => {
                        if changed.is_err() { return client.await; }
                        let next = rx.borrow_and_update().as_ref().and_then(route);
                        updates.send_if_modified(|routes| {
                            if routes[index] == next { return false; }
                            routes[index] = next;
                            true
                        });
                    }
                }
            }
        });
    }
    if workers.is_empty() {
        let effective = project(config, &routes.borrow());
        let (_tx, dns) = watch::channel(None);
        return serve_snapshot(listener, config, &effective, leased, dns, policy, async {
            let _ = halted.await;
        })
        .await;
    }
    let joined = |r: Result<Result<(), Error>, tokio::task::JoinError>| {
        r.map_err(|e| Error::new("weighted_worker", e.to_string()))
            .and_then(|r| r)
    };
    let mut result = 'generations: loop {
        let snapshot = routes.borrow_and_update().clone();
        let effective = project(config, &snapshot);
        let (end, ended) = oneshot::channel::<()>();
        let (refresh, dns) = watch::channel(None);
        let running = serve_snapshot(
            listener,
            config,
            &effective,
            leased.clone(),
            dns,
            policy.clone(),
            async {
                let _ = ended.await;
            },
        );
        tokio::pin!(running);
        let mut requested = effective.clone();
        let exit = loop {
            tokio::select! {
                biased;
                _ = &mut halted => break Some(Ok(())),
                Some(r) = workers.join_next() => break Some(joined(r)),
                result = &mut running => break 'generations result,
                change = routes.changed() => {
                    if change.is_err() { break Some(Ok(())); }
                    let latest = routes.borrow_and_update().clone();
                    if ppp::changed(&snapshot, &latest) { break None; }
                    let next = project(config, &latest);
                    if next == requested { continue; }
                    if !dns_only(&effective, &next) { break None; }
                    refresh.send_replace(Some(next.clone()));
                    requested = next;
                }
            }
        };
        // Withdraw routes and finish LAN teardown before replacing this generation.
        drop(end);
        let cleanup = running.await;
        if let Some(exit) = exit {
            break combine(exit, cleanup);
        }
        if cleanup.is_err() {
            break cleanup;
        }
    };
    stop.send_replace(true);
    while let Some(r) = workers.join_next().await {
        result = combine(result, joined(r));
    }
    result
}

#[cfg(test)]
fn fixture() -> (Config, Lease) {
    let config = Config::parse(
        r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns { upstream "192.0.2.1:53"; }
lan {
    enabled #true
    interface "lan0"
    address "10.1.0.1/24"
    pool-start "10.1.0.10"
    pool-end "10.1.0.20"
    lease-path "/run/loimi/test.toml"
}
uplink "a" {
    priority 1
    weight 1
    wan { interface "wan0"; mode "dhcp"; }
}
uplink "b" {
    priority 2
    weight 2
    wan { interface "wan1"; mode "dhcp"; }
}
"#,
    )
    .unwrap();
    let lease = Lease {
        address: "192.0.2.2".parse().unwrap(),
        prefix: 24,
        gateway: Some("192.0.2.1".parse().unwrap()),
        server: "192.0.2.1".parse().unwrap(),
        dns: vec![],
        lease_seconds: 60,
        renew_seconds: 30,
        rebind_seconds: 50,
    };
    (config, lease)
}

#[test]
fn weighted_manual_dns() {
    let (mut config, mut lease) = fixture();
    let a = "192.0.2.8:5353".parse().unwrap();
    let b = "192.0.2.9:53".parse().unwrap();
    config.uplinks[0].dns_upstreams = Some(vec![a]);
    config.uplinks[1].wan.mode = WanMode::Pppoe;
    config.uplinks[1].dns_upstreams = Some(vec![b, a]);
    lease.dns = vec![[192, 0, 2, 7].into()];
    let routes = [
        route(&lease),
        Some(Route::Ppp {
            address: [203, 0, 113, 2].into(),
            ifindex: 1,
            dns: lease.dns.clone(),
        }),
    ];
    let current = project(&config, &routes);
    assert_eq!(current.dns.upstreams, [a, b]);
    let expected = [(a, "wan0".into()), (b, "wan1".into()), (a, "wan1".into())];
    assert_eq!(current.dns.learned_devices, expected);
    config.lan.dns_upstreams = vec![b];
    assert_eq!(project(&config, &routes).dns, config.dns);
    config.lan.dns_upstreams.clear();
    for link in &mut config.uplinks {
        link.wan.mode = WanMode::Static;
        link.priority = 1;
    }
    config.uplinks.reverse();
    let current = project(&config, &[None, None]);
    assert_eq!(current.dns.upstreams, [a, b]);
    assert_eq!(current.dns.learned_devices, expected);
}

#[test]
fn weighted_dhcp_dns() {
    let (mut config, mut lease) = fixture();
    let a = lease.server;
    let b = "198.51.100.53".parse().unwrap();
    let server = |ip: std::net::Ipv4Addr| std::net::SocketAddr::from((ip, 53));
    lease.dns = vec![a, a];
    let first = route(&lease);
    lease.dns = vec![b, a];
    let both = [first.clone(), route(&lease)];
    config.uplinks[0].priority = 3;
    let current = project(&config, &both);
    assert_eq!(current.dns.upstreams, [server(b), server(a)]);
    let empty = route(&Lease {
        dns: vec![],
        ..lease.clone()
    });
    let mut expected = current.clone();
    assert_eq!(
        expected.dns.learned_devices.pop(),
        Some((server(a), "wan0".into()))
    );
    assert_eq!(expected, project(&config, &[empty.clone(), route(&lease)]));
    assert_eq!(project(&config, &[empty, None]).dns, config.dns);
    config.uplinks[0].priority = 2;
    config.uplinks.swap(0, 1);
    let reversed = [route(&lease), first];
    assert_eq!(
        project(&config, &reversed).dns.upstreams,
        [server(a), server(b)]
    );
    config.lan.dns_upstreams = vec![server(b)];
    let overridden = project(&config, &reversed);
    assert_eq!(overridden.dns, config.dns);
    assert_eq!(overridden.lan, config.lan);
    lease.dns.clear();
    assert_eq!(
        overridden,
        project(&config, &[route(&lease), route(&lease)])
    );
}

#[test]
fn same_address_renewal_updates_dhcp_server() {
    let (config, mut lease) = fixture();
    let first = route(&lease);
    lease.server = "192.0.2.99".parse().unwrap();
    let renewed = route(&lease);
    assert!(first != renewed);
    let projected = project(&config, &[renewed, None]);
    let wan = &projected.uplinks[0].wan;
    assert_eq!(wan.dhcp_server, Some(lease.server));
    assert_eq!(wan.gateway, lease.gateway);
}

#[test]
fn weighted_dhcp_projection_and_renewal() {
    let (config, mut lease) = fixture();
    let first = route(&lease);
    lease.lease_seconds = 120;
    assert!(first == route(&lease));
    let offline = project(&config, &[None, None]);
    assert!(offline.uplinks.is_empty());
    assert!(offline.wan.is_none());
    super::snapshot_lan(&offline).unwrap();
    assert!(super::publication_slots(&config, &offline).is_empty());
    assert_eq!(offline.lan.masquerade, Some(false));
    let survivor = project(&config, &[None, first.clone()]);
    survivor.validate().unwrap();
    assert_eq!(survivor.uplinks.len(), 1);
    assert_eq!(survivor.uplinks[0].id, "b");
    assert_eq!(super::publication_slots(&config, &survivor), vec![1]);
    lease.gateway = Some("198.51.100.1".parse().unwrap());
    assert!(first != route(&lease));
    lease.address = "198.51.100.2".parse().unwrap();
    let projected = project(&config, &[first, route(&lease)]);
    projected.validate().unwrap();
    assert_eq!(
        projected.uplinks[1].wan.address.as_deref(),
        Some("198.51.100.2/24")
    );
    assert_eq!(config.uplinks[1].wan.mode, WanMode::Dhcp);
    lease.gateway = None;
    assert!(route(&lease).is_none());
}
