use super::{Error, Route, watch};
use loimi_core::pppoe::{self, PppoeCredentials, Session};
use std::{net::Ipv4Addr, time::Duration};

// A reconnect may reuse the address while replacing the device.
pub(super) fn changed(old: &[Option<Route>], new: &[Option<Route>]) -> bool {
    old.iter().zip(new).any(|(a, b)| match (a, b) {
        (Some(Route::Ppp { ifindex: old, .. }), Some(Route::Ppp { ifindex: new, .. })) => {
            old != new
        }
        (Some(Route::Ppp { .. }), _) => true,
        _ => false,
    })
}

fn observe(
    state: &serde_json::Value,
    dns: impl FnOnce(u64, Ipv4Addr) -> Option<Vec<Ipv4Addr>>,
) -> Option<Route> {
    // Only local IPCP evidence matters. A default may belong to another link
    // or to our own weighted generation.
    match state["reason"].as_str()? {
        "default_missing" | "default_external" | "default_shared" | "configured" => {
            let address = state["address"].as_str()?.parse().ok()?;
            let ifindex = state["ifindex"].as_u64().filter(|i| *i != 0)?;
            Some(Route::Ppp {
                address,
                ifindex,
                dns: dns(ifindex, address)?,
            })
        }
        _ => None,
    }
}

// Each child has a dedicated blocking worker: status runs ip and stop waits
// for pppd. Neither should stall DHCP renewals or another PPP session.
pub(super) fn run(
    interface: String,
    credentials: PppoeCredentials,
    ipv6: bool,
    index: usize,
    mut shutdown: watch::Receiver<bool>,
    updates: watch::Sender<Vec<Option<Route>>>,
) -> Result<(), Error> {
    let publish = |next: Option<Route>| {
        updates.send_if_modified(|routes| {
            if routes[index] == next {
                return false;
            }
            routes[index] = next;
            true
        });
    };
    let wait = |shutdown: &mut watch::Receiver<bool>, seconds| {
        tokio::runtime::Handle::current().block_on(async {
            tokio::time::timeout(Duration::from_secs(seconds), shutdown.changed())
                .await
                .is_ok()
        })
    };
    while !*shutdown.borrow() {
        match Session::start_weighted(&interface, credentials.clone(), ipv6) {
            Ok(mut session) => {
                loop {
                    if let Err(error) = session.check() {
                        tracing::warn!(%interface,%error,"PPP child exited");
                        break;
                    }
                    let next = match pppoe::status(&interface) {
                        Ok(state) => {
                            observe(&state, |index, addr| session.session_dns(index, addr))
                        }
                        Err(error) => {
                            tracing::warn!(%interface,%error,"PPP observation failed");
                            None
                        }
                    };
                    publish(next);
                    if wait(&mut shutdown, 1) {
                        return session.stop();
                    }
                }
                publish(None);
                if let Err(error) = session.stop() {
                    tracing::warn!(%interface,%error,"PPP cleanup failed before retry");
                }
            }
            Err(error) => tracing::warn!(%interface,%error,"PPP startup failed"),
        }
        if wait(&mut shutdown, 10) {
            break;
        }
    }
    Ok(())
}

#[test]
fn weighted_ppp_dns() {
    let (mut config, mut lease) = super::fixture();
    config.uplinks[0].wan.mode = loimi_core::config::WanMode::Pppoe;
    config.uplinks[0].wan.device = Some("eth0".into());
    config.uplinks[0].wan.username = Some("user".into());
    config.uplinks[0].wan.password = Some("secret".into());
    let state = serde_json::json!({"reason":"configured","ifindex":3,"address":"198.51.100.2"});
    let a = Ipv4Addr::new(198, 51, 100, 53);
    let b = lease.server;
    lease.dns = vec![b, a];
    let routes = [
        observe(&state, |index, addr| {
            assert_eq!((index, addr), (3, Ipv4Addr::new(198, 51, 100, 2)));
            Some(vec![a, a])
        }),
        super::route(&lease),
    ];
    let server = |ip: Ipv4Addr| std::net::SocketAddr::from((ip, 53));
    assert_eq!(
        super::project(&config, &routes).dns.upstreams,
        [server(a), server(b)]
    );
    config.uplinks[0].priority = 3;
    assert_eq!(
        super::project(&config, &routes).dns.upstreams,
        [server(b), server(a)]
    );
    config.lan.dns_upstreams = vec![server(b)];
    assert_eq!(super::project(&config, &routes).dns, config.dns);
}

#[test]
fn weighted_ppp_pending_dns() {
    let (mut config, _) = super::fixture();
    config.uplinks.truncate(1);
    config.uplinks[0].wan.mode = loimi_core::config::WanMode::Pppoe;
    config.uplinks[0].wan.device = Some("eth0".into());
    config.uplinks[0].wan.username = Some("user".into());
    config.uplinks[0].wan.password = Some("secret".into());
    config.dns.upstreams.clear();
    assert!(super::project(&config, &[None]).dns.awaiting_lease);
    let state = serde_json::json!({"reason":"configured","ifindex":3,"address":"198.51.100.2"});
    assert!(observe(&state, |_, _| None).is_none());
    let pending = [observe(&state, |_, _| Some(vec![]))];
    let ready = [observe(&state, |_, _| {
        Some(vec![Ipv4Addr::new(198, 51, 100, 53)])
    })];
    assert!(super::project(&config, &pending).dns.awaiting_lease);
    assert!(!super::project(&config, &ready).dns.awaiting_lease);
    assert!(!changed(&pending, &ready));
}

#[test]
fn weighted_ppp_reconnect() {
    let (mut config, lease) = super::fixture();
    config.uplinks[0].wan.mode = loimi_core::config::WanMode::Pppoe;
    config.uplinks[0].wan.device = Some("eth0".into());
    config.uplinks[0].wan.username = Some("user".into());
    config.uplinks[0].wan.password = Some("secret".into());
    let mut state = serde_json::json!({
        "reason":"default_external","ifindex":3,"address":"198.51.100.2","foreign_defaults":1
    });
    let before = [observe(&state, |_, _| Some(vec![])), super::route(&lease)];
    state["ifindex"] = 4.into();
    let after = [observe(&state, |_, _| Some(vec![])), super::route(&lease)];
    assert!(changed(&before, &after));
    assert!(!changed(&after, &after));
    let current = super::project(&config, &after);
    assert_eq!(
        current.uplinks[0].wan.ppp_address,
        Some([198, 51, 100, 2].into())
    );
    assert_eq!(current, super::project(&config, &before));
    state["reason"] = "interface_down".into();
    let offline = super::project(
        &config,
        &[observe(&state, |_, _| Some(vec![])), super::route(&lease)],
    );
    assert_eq!(offline.uplinks, &current.uplinks[1..]);
}

#[test]
fn weighted_ppp_accepts_shared_and_external_defaults() {
    let address = "198.51.100.2";
    for (reason, ifindex, ready) in [
        ("default_missing", 3, true),
        ("default_external", 3, true),
        ("default_shared", 3, true),
        ("configured", 3, true),
        ("address_conflict", 3, false),
        ("interface_down", 3, false),
        ("default_external", 4, true),
    ] {
        let foreign = matches!(reason, "default_external" | "default_shared");
        let state = serde_json::json!({
            "reason": reason, "ifindex": ifindex, "address": address,
            "foreign_defaults": foreign
        });
        let route = observe(&state, |index, addr| {
            assert_eq!((index, addr), (ifindex, address.parse().unwrap()));
            Some(vec![])
        });
        assert_eq!(route.is_some(), ready, "{reason}");
        if let Some(Route::Ppp {
            address: seen,
            ifindex: seen_index,
            ..
        }) = route
        {
            assert_eq!(seen, address.parse::<Ipv4Addr>().unwrap());
            assert_eq!(seen_index, ifindex);
        }
    }
}
