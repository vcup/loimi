//! One LAN capture for the lifetime of the WAN supervisor. All flow and
//! subscription futures are owned here; dropping the loop closes them synchronously.
use super::{
    capture::Capture,
    config::ProxyConfig,
    policy::{self, Action, Group, Network, Policy, Strategy},
    subscription::{Candidate, Subscription, now},
    transport::{self, Node},
};
use futures::{StreamExt, stream::FuturesUnordered};
use std::{collections::HashMap, io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{sleep, timeout},
};

const CONNECT: Duration = Duration::from_secs(5);
const TCP_LIMIT: usize = 1024;
const UDP_LIMIT: usize = 256;
type Flow = (SocketAddr, SocketAddr);
type UdpKey = (Flow, Option<u8>);

fn udp_key(flow: Flow, required: bool, dscp: Option<u8>) -> Option<UdpKey> {
    let mark = if required { Some(dscp?) } else { None };
    Some((flow, mark))
}

use super::{profile::Profile, remote_groups::RemoteGroups, remote_rules::RemoteRules};
struct Imported {
    groups: Arc<RemoteGroups>,
    rules: RemoteRules,
    names: HashMap<String, String>,
    group: Option<String>,
    allow_direct: bool,
}
impl Imported {
    fn compile(
        feed: &Subscription,
        profile: &Profile,
        entries: &[Node],
        members: &[String],
        geo: &super::geo::Geo,
    ) -> Result<Self, String> {
        let groups = RemoteGroups::compile(profile, entries)?;
        let keys = entries.iter().map(|n| n.name.clone()).collect::<Vec<_>>();
        let group = feed
            .policy
            .as_deref()
            .and_then(|s| s.strip_prefix("group:"))
            .map(str::to_owned);
        let rules = if let Some(g) = &group {
            if !groups.names().contains(g) {
                return Err("unknown imported group".into());
            }
            RemoteRules::default()
        } else {
            if profile.summary().rules == 0 {
                return Err("missing subscription rules".into());
            }
            RemoteRules::compile_with_geo(profile, &keys, &groups.names(), &profile.1, geo)?
        };
        Ok(Self {
            groups: Arc::new(groups),
            rules,
            names: keys.into_iter().zip(members.iter().cloned()).collect(),
            group,
            allow_direct: feed.allow_direct == Some(true),
        })
    }
    fn route(
        &self,
        policy: &Policy,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> RemoteChoice {
        let latency = |name: &str| {
            self.names
                .get(name)
                .and_then(|key| policy.latency(key, network, destination))
        };
        use super::remote_rules::RouteDecision;
        let (selected, direct) = match &self.group {
            Some(group) => (
                self.groups
                    .resolve_for(group, network, (source, destination), latency),
                true,
            ),
            None => match self
                .rules
                .route_with_direct(network, source, destination, domain)
            {
                RouteDecision::Matched(Action::Group(g), ok) => (
                    self.groups
                        .resolve_for(g, network, (source, destination), latency),
                    ok,
                ),
                RouteDecision::Matched(a, ok) => (vec![a.clone()], ok),
                RouteDecision::Unmatched => return RemoteChoice::Fallback { unresolved: false },
                RouteDecision::Unresolved => {
                    return RemoteChoice::Fallback { unresolved: true };
                }
            },
        };
        RemoteChoice::Actions(
            selected
                .into_iter()
                .map(|a| match a {
                    Action::Node(n) => self
                        .names
                        .get(&n)
                        .cloned()
                        .map(Action::Node)
                        .unwrap_or(Action::Reject),
                    Action::Direct if self.allow_direct && direct => Action::Direct,
                    _ => Action::Reject,
                })
                .collect(),
        )
    }
}
/// Result of matching an imported subscription's rules.
enum RemoteChoice {
    Actions(Vec<Action>),
    /// No rule decided, or an unevaluable rule made a later DIRECT untrustworthy.
    /// The caller falls back to the local `default`.
    Fallback {
        unresolved: bool,
    },
}
type ChainFailure = Arc<Mutex<Option<(usize, &'static str)>>>;
type Decisions = Arc<Mutex<std::collections::VecDeque<Decision>>>;
#[derive(Clone, Copy, serde::Serialize)]
struct Decision {
    network: &'static str,
    action: &'static str,
    result: &'static str,
    reason: Option<&'static str>,
    domain_source: &'static str,
    sequence: u64,
    attempts: usize,
    borrowed_dns_health: bool,
}
// Also finish a pending decision when the outer dial deadline expires.
struct PendingDecision<'a>(&'a Decisions, Decision);
impl Drop for PendingDecision<'_> {
    fn drop(&mut self) {
        let mut log = self.0.lock().unwrap();
        if log.len() == 16 {
            log.pop_back();
        }
        self.1.sequence = log.front().map_or(1, |d| d.sequence + 1);
        log.push_front(self.1);
    }
}
struct Routes {
    decisions: Decisions,
    retired: tokio::sync::watch::Sender<bool>,
    bindings: Arc<super::affinity::Affinity>,
    strict: Option<Duration>,
    revisions: HashMap<String, u64>,
    last_chain_failure: ChainFailure,
    targets: Vec<policy::Prefix>,
    pool: Option<Arc<super::fake_ip::Pool>>,
    imported: HashMap<String, Imported>,
    policy: Policy,
    nodes: HashMap<String, Node>,
    unresolved: std::sync::Arc<super::remote_rules::UnresolvedState>,
}
impl Routes {
    fn compile(
        cfg: &ProxyConfig,
        feeds: &[Vec<Node>],
        profiles: &[Arc<Profile>],
        geo: &super::geo::Geo,
    ) -> Result<Self, String> {
        let mut imported = HashMap::new();
        let mut unresolved = 0;
        let mut groups = cfg.groups.clone();
        let mut nodes = HashMap::new();
        for node in &cfg.nodes {
            nodes.insert(node.name.clone(), node.clone());
        }
        for (index, (feed, entries)) in cfg.subscriptions.iter().zip(feeds).enumerate() {
            let mut members = Vec::new();
            for node in entries {
                // Feed names are unique within a subscription. Keep identities
                // stable across reorderings and escape configured names.
                let mut key = format!("subscription-{index}-{}", node.name);
                while nodes.contains_key(&key)
                    || cfg.chains.iter().any(|c| c.name == key)
                    || cfg.groups.iter().any(|g| g.name == key)
                    || cfg.subscriptions.iter().any(|s| s.name == key)
                {
                    key.insert(0, '#');
                }
                nodes.insert(key.clone(), node.clone());
                members.push(key);
            }
            if feed.policy.is_some() && !entries.is_empty() {
                let compiled = Imported::compile(feed, &profiles[index], entries, &members, geo)?;
                unresolved += compiled.rules.unresolved();
                imported.insert(feed.name.clone(), compiled);
            }
            groups.push(Group {
                name: feed.name.clone(),
                members,
                strategy: Strategy::Fallback,
            });
        }
        let parse = |list: &[String]| {
            list.iter()
                .map(|s| policy::Prefix::parse(s))
                .collect::<Result<Vec<_>, _>>()
        };
        let denied = Arc::new(parse(&cfg.deny_endpoint)?);
        for node in nodes.values_mut() {
            node.denied = denied.clone();
        }
        for chain in &cfg.chains {
            let hops = chain
                .hops
                .iter()
                .map(|key| nodes.get(key).cloned().ok_or("unknown chain member"))
                .collect::<Result<Vec<_>, _>>()?;
            let mut node = hops.first().ok_or("empty chain")?.clone();
            node.name = chain.name.clone();
            node.hops = hops;
            nodes.insert(node.name.clone(), node);
        }
        let targets = parse(&cfg.deny_target)?;
        let names = nodes.keys().cloned().collect::<Vec<_>>();
        let mut policy = Policy::compile(&cfg.rules, &cfg.default, &groups, &names)?;
        policy.borrow_dns_health = cfg.borrow_dns_health == Some(true);
        let mut revisions = HashMap::new();
        if cfg.strict_affinity_secs.is_some() {
            use sha2::{Digest, Sha256};
            for (name, node) in &nodes {
                // Locally authorized resolver alternatives are runtime-only fields.
                let path = std::iter::once(node)
                    .chain(&node.hops)
                    .map(|hop| (hop, &hop.alternate_resolvers))
                    .collect::<Vec<_>>();
                let bytes = serde_json::to_vec(&path).map_err(|_| "invalid path")?;
                revisions.insert(
                    name.clone(),
                    u64::from_be_bytes(Sha256::digest(bytes)[..8].try_into().unwrap()),
                );
            }
        }
        Ok(Self {
            retired: tokio::sync::watch::channel(false).0,
            bindings: Arc::new(super::affinity::Affinity::new(4096)),
            strict: cfg.strict_affinity_secs.map(Duration::from_secs),
            revisions,
            targets,
            decisions: Default::default(),
            last_chain_failure: Default::default(),
            pool: None,
            policy,
            nodes,
            imported,
            unresolved: std::sync::Arc::new(super::remote_rules::UnresolvedState::new(unresolved)),
        })
    }

    fn route(
        &self,
        net: Network,
        client: SocketAddr,
        target: SocketAddr,
        domain: Option<&str>,
        dscp: Option<u8>,
    ) -> (Vec<Action>, bool) {
        let mut action = self
            .policy
            .selected_with_dscp(net, client, target, domain, dscp)
            .clone();
        if let Action::Group(g) = &action
            && let Some(remote) = self.imported.get(g)
        {
            match remote.route(&self.policy, net, client, target, domain) {
                RemoteChoice::Actions(actions) => {
                    return self.policy.rank_imported(actions, net, target);
                }
                RemoteChoice::Fallback { unresolved } => {
                    if unresolved {
                        self.unresolved.note();
                    }
                    let fallback = self.policy.default_action().clone();
                    // An imported group cannot be its own fallback; never loop
                    // through the same unevaluable feed twice.
                    if matches!(&fallback, Action::Group(g) if self.imported.contains_key(g)) {
                        return (vec![Action::Reject], false);
                    }
                    action = fallback;
                }
            }
        }
        let (actions, borrowed) = self.policy.expand(&action, net, target);
        let (Some(ttl), Action::Group(group)) = (self.strict, &action) else {
            return (actions, borrowed);
        };
        use super::affinity::{Choice, Request, Ttl};
        let choices = actions
            .iter()
            .filter_map(|a| {
                let Action::Node(name) = a else {
                    return None;
                };
                let node = self.nodes.get(name)?;
                if node.account.as_ref().is_some_and(|a| a.blocked(now()))
                    || (net == Network::Udp && !node.supports_udp())
                {
                    return None;
                }
                Some(Choice {
                    node: name.clone(),
                    path_revision: *self.revisions.get(name)?,
                })
            })
            .collect::<Vec<_>>();
        let key = format!(
            "{}:{net:?}:{}:{group}",
            client.ip().to_canonical(),
            target.is_ipv6()
        );
        let request = Request {
            issuer: "lan",
            key: key.as_bytes(),
            scope: b"group",
            ttl: Ttl::Fixed(ttl),
            expected_revision: None,
        };
        let bound = self
            .bindings
            .bind(request, &choices)
            .map(|b| vec![Action::Node(b.choice.node)])
            .unwrap_or_default();
        (bound, borrowed)
    }
    fn allowed(&self, target: SocketAddr) -> bool {
        !self
            .targets
            .iter()
            .any(|p| p.contains(target.ip()) || p.contains(target.ip().to_canonical()))
    }
    fn cooling(&self, name: &str, net: Network, target: SocketAddr) -> bool {
        self.policy.cooling(name, net, target)
    }
    async fn dial<T>(
        &self,
        mut retired: tokio::sync::watch::Receiver<bool>,
        net: Network,
        flow: Flow,
        domain: Option<&str>,
        dscp: Option<u8>,
        connect: impl AsyncFn(Option<&Node>, SocketAddr, Duration) -> io::Result<T>,
    ) -> Result<(T, Option<policy::Health>), &'static str> {
        // The receiver is captured at admission, before sniffing. A pause remains
        // visible even when resume precedes the first poll.
        tokio::select! {
            biased;
            _=retired.changed()=>Err("route_retired"),
            result=self.dial_current(net,flow,domain,dscp,connect)=>result,
        }
    }
    async fn dial_current<T>(
        &self,
        net: Network,
        (client, target): Flow,
        domain: Option<&str>,
        dscp: Option<u8>,
        connect: impl AsyncFn(Option<&Node>, SocketAddr, Duration) -> io::Result<T>,
    ) -> Result<(T, Option<policy::Health>), &'static str> {
        let mut pending = PendingDecision(
            &self.decisions,
            Decision {
                network: if net == Network::Tcp { "tcp" } else { "udp" },
                action: "proxy",
                result: "failed",
                reason: Some("interrupted"),
                domain_source: "none",
                sequence: 0,
                attempts: 0,
                borrowed_dns_health: false,
            },
        );
        let decision = &mut pending.1;
        let result = self
            .dial_recorded(net, (client, target), domain, dscp, connect, decision)
            .await;
        decision.reason = result.as_ref().err().copied();
        if matches!(decision.reason, Some("target_denied" | "invalid_mapping"))
            && decision.attempts == 0
        {
            decision.action = "reject";
            decision.result = "rejected";
        }
        result
    }
    async fn dial_recorded<T>(
        &self,
        net: Network,
        (client, target): Flow,
        domain: Option<&str>,
        dscp: Option<u8>,
        connect: impl AsyncFn(Option<&Node>, SocketAddr, Duration) -> io::Result<T>,
        decision: &mut Decision,
    ) -> Result<(T, Option<policy::Health>), &'static str> {
        let mut target = target;
        let mapping = if let Some(pool) = &self.pool
            && pool.contains(target.ip())
        {
            let std::net::IpAddr::V4(fake) = target.ip() else {
                return Err("invalid_mapping");
            };
            let (name, real, until) = pool.plan(client.ip(), fake).ok_or("invalid_mapping")?;
            target.set_ip(real.into());
            Some((pool, fake, name, until))
        } else {
            None
        };
        if !self.allowed(target) {
            return Err("target_denied");
        }
        let mut reason = "no_eligible_node";
        let domain = mapping
            .as_ref()
            .map(|(_, _, name, _)| name.as_str())
            .or(domain);
        let projected = if domain.is_none() {
            super::projection::domains(client.ip(), target.ip())
        } else {
            Vec::new()
        };
        let domain = match projected.as_slice() {
            [only] => Some(only.as_str()),
            _ => domain,
        };
        decision.domain_source = match (mapping.is_some(), projected.len(), domain) {
            (true, _, _) => "fake_ip",
            (_, 1, _) => "dns",
            (_, 0, Some(_)) => "sniff",
            (_, 0, None) => "none",
            _ => "ambiguous",
        };
        let dial = async |node: Option<&Node>| {
            let Some((pool, fake, _, plan)) = &mapping else {
                return Ok(connect(node, target, CONNECT).await);
            };
            let mut deadline = plan.subscribe();
            let work = connect(node, target, CONNECT);
            tokio::pin!(work);
            loop {
                let until = *deadline.borrow_and_update();
                if tokio::time::Instant::now() >= until {
                    return Err("invalid_mapping");
                }
                tokio::select! {
                    biased;
                    _=deadline.changed()=>continue,
                    _=tokio::time::sleep_until(until)=>return Err("invalid_mapping"),
                    result=&mut work=>{
                        // Lease updates hold the pool lock while notifying this plan.
                        let expires = *deadline.borrow();
                        if tokio::time::Instant::now() >= expires || pool.lease(client.ip(), *fake).is_none() {
                            return Err("invalid_mapping");
                        }
                        return Ok(result);
                    }
                }
            }
        };

        let (actions, borrowed) = self.route(net, client, target, domain, dscp);
        decision.borrowed_dns_health = borrowed;
        // Every candidate was still cooling: this packet is a bounded recovery
        // attempt rather than an immediate rejection. It counts as no-alive
        // only when no candidate could be reached.
        let cooling = !actions.is_empty()
            && actions.iter().all(|a| match a {
                Action::Node(name) => self.cooling(name, net, target),
                _ => false,
            });
        for action in actions {
            let name = match action {
                Action::Direct => {
                    decision.action = "direct";
                    decision.attempts += 1;
                    return dial(None)
                        .await?
                        .map(|s| {
                            decision.result = "connected";
                            (s, None)
                        })
                        .map_err(|_| "direct_failed");
                }
                Action::Node(name) => name,
                _ => {
                    decision.action = "reject";
                    decision.result = "rejected";
                    return Err("policy_denied");
                }
            };
            let node = self.nodes.get(&name).ok_or("unknown_node")?;
            if node.account.as_ref().is_some_and(|a| a.blocked(now())) {
                reason = "account_blocked";
                continue;
            }
            if net == Network::Udp && !node.supports_udp() {
                if let Some(failure) = node.udp_chain_failure() {
                    *self.last_chain_failure.lock().unwrap() = Some(failure);
                }
                reason = "udp_unsupported";
                continue;
            }
            let health = self.policy.health(&name, net, target);
            decision.attempts += 1;
            let work = dial(Some(node));
            let outcome = if let Some(account) = &node.account {
                let Some(result) = account.while_valid(work).await else {
                    reason = "account_blocked";
                    continue;
                };
                result
            } else {
                work.await
            };
            // A transport failure is not fatal to the pool: try the next
            // cooled candidate, then report no-alive if every attempt failed.
            // `dial`'s own errors (invalid mapping, retired route) propagate.
            let result = outcome?;
            if let Err(error) = &result
                && let Some(failure) = transport::chain_failure(error)
            {
                *self.last_chain_failure.lock().unwrap() = Some(failure);
            }
            if result
                .as_ref()
                .is_err_and(transport::relay_port_unavailable)
            {
                reason = "relay_port_unavailable";
                continue;
            }
            if result.as_ref().is_err_and(super::egress::withdrawn) {
                reason = "source_withdrawn";
                continue;
            }
            if result.as_ref().is_err_and(transport::endpoint_denied) {
                reason = "endpoint_denied";
                continue;
            }
            if let Ok(socket) = result {
                decision.result = "connected";
                return Ok((socket, Some(health)));
            }
            reason = "transport_failed";
            health.report(false);
        }
        if cooling && !borrowed {
            self.policy.no_alive.fetch_add(1, Ordering::Relaxed);
        }
        Err(reason)
    }
}

async fn sniff_until_retired(
    admission: &tokio::sync::watch::Receiver<bool>,
    sniff: impl Future<Output = Option<String>>,
) -> Option<String> {
    // Preserve the original receiver so dial still reports route_retired.
    let mut retired = admission.clone();
    tokio::select! {
        biased;
        _ = retired.changed() => None,
        domain = sniff => domain,
    }
}

async fn tcp(
    admission: tokio::sync::watch::Receiver<bool>,
    meter: Arc<super::meter::Meter>,
    routes: Arc<Routes>,
    mut inbound: TcpStream,
    flow: Flow,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut prefix = Vec::new();
    let domain = if routes.policy.needs_domain()
        || routes.imported.values().any(|r| r.rules.needs_domain())
    {
        prefix.reserve(super::sniff::LIMIT);
        sniff_until_retired(&admission, async {
            timeout(Duration::from_millis(750), async {
                while prefix.len() < super::sniff::LIMIT {
                    let remaining = super::sniff::LIMIT - prefix.len();
                    if (&mut inbound)
                        .take(remaining as u64)
                        .read_buf(&mut prefix)
                        .await
                        .ok()?
                        == 0
                    {
                        break;
                    }
                    if let Some(domain) = super::sniff::completed(&prefix) {
                        return domain;
                    }
                }
                None
            })
            .await
            .unwrap_or(None)
        })
        .await
    } else {
        None
    };
    if let Some((outbound, health)) = meter.dial_result(
        "tcp",
        timeout(
            Duration::from_secs(20),
            routes.dial(
                admission,
                Network::Tcp,
                flow,
                domain.as_deref(),
                None,
                transport::connect_tcp,
            ),
        )
        .await,
    ) {
        drop(routes);
        let mut outbound = meter.wrap(outbound);
        if let Some(health) = health {
            // Once a relay can have sent application data, never retry another node.
            let result = relay(&mut inbound, &mut outbound, prefix, &health).await;
            outbound.finish(result);
            return;
        }
        if let Err(e) = outbound.write_all(&prefix).await {
            outbound.finish(Err(e));
            return;
        }
        drop(prefix);
        let result = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
        outbound.finish(result.map(|_| ()));
    }
}

const FIRST_REPLY: Duration = Duration::from_secs(20);

async fn relay(
    inbound: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
    outbound: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
    prefix: Vec<u8>,
    health: &policy::Health,
) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut client_read, mut client_write) = tokio::io::split(inbound);
    let (mut upstream_read, mut upstream_write) = tokio::io::split(outbound);
    let failed = |error: &io::Error| {
        if !super::egress::withdrawn(error) {
            health.report(false);
        }
    };
    let sent = tokio::sync::Notify::new();
    let upload = async {
        let mut first_write = true;
        let mut forward = async |mut bytes: &[u8]| -> io::Result<()> {
            if first_write && !bytes.is_empty() {
                let n = upstream_write.write(bytes).await?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                first_write = false;
                sent.notify_one();
                bytes = &bytes[n..];
            }
            upstream_write.write_all(bytes).await
        };
        forward(&prefix).await.inspect_err(failed)?;
        drop(prefix);
        let mut buf = vec![0; 8192];
        loop {
            let n = client_read.read(&mut buf).await?;
            if n == 0 {
                return upstream_write.shutdown().await.inspect_err(failed);
            }
            forward(&buf[..n]).await.inspect_err(failed)?;
        }
    };
    let download = async {
        let mut buf = vec![0; 8192];
        // An idle client is not a failed node. Slow replies demote the node
        // for subsequent connections without interrupting a live upload.
        let slow = async {
            sent.notified().await;
            sleep(FIRST_REPLY).await;
        };
        let mut n = tokio::select! {
            read=upstream_read.read(&mut buf)=>read,
            _=slow=>{health.report(false);upstream_read.read(&mut buf).await}
        }
        .inspect_err(failed)?;
        let replied = n > 0;
        health.report(replied);
        while n > 0 {
            client_write.write_all(&buf[..n]).await?;
            n = upstream_read.read(&mut buf).await.inspect_err(failed)?;
        }
        client_write.shutdown().await.map(|()| replied)
    };
    // A clean FIN only ends the download. Defer the empty-reply diagnostic
    // until upload completes, while real I/O errors still cancel both halves.
    let ((), replied) = tokio::try_join!(upload, download)?;
    if !replied {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

async fn udp_domain(
    first: &[u8],
    queue: &mut mpsc::Receiver<Vec<u8>>,
    pending: &mut std::collections::VecDeque<Vec<u8>>,
    mut push: impl FnMut(&[u8]) -> Result<Option<String>, ()>,
) -> Option<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(40);
    let mut result = push(first);
    while matches!(result, Ok(None)) && pending.len() < 3 {
        let Ok(Some(next)) = tokio::time::timeout_at(deadline, queue.recv()).await else {
            break;
        };
        result = push(&next);
        pending.push_back(next);
    }
    result.ok().flatten()
}

// Connected UDP may surface an asynchronous error on either send or receive.
// Do not infer the original destination from a proxy relay socket error.
fn record_udp_refusal(
    session: &transport::UdpSession,
    meter: &super::meter::Meter,
    error: &io::Error,
) {
    if error.raw_os_error() == Some(libc::ECONNREFUSED)
        && let transport::UdpSession::Plain { control, .. } = session
    {
        let counter = if control.is_some() {
            &meter.udp_relay_refused
        } else {
            &meter.udp_direct_refused
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) async fn send_datagram(
    session: &transport::UdpSession,
    packet: &[u8],
    meter: &super::meter::Meter,
    observer: Option<&policy::Health>,
) -> bool {
    match timeout(FIRST_REPLY, session.send(packet)).await {
        Ok(Ok(n)) if n == packet.len() => {
            meter.udp_upload(n);
            true
        }
        Ok(Err(e))
            if packet.is_empty()
                && e.kind() == io::ErrorKind::Unsupported
                && matches!(session, transport::UdpSession::Vmess(_)) =>
        {
            meter.udp_empty_unsupported.fetch_add(1, Ordering::Relaxed);
            false
        }
        // Encapsulation can exceed the path or socket limit even on a healthy node.
        Ok(Err(e)) if e.raw_os_error() == Some(libc::EMSGSIZE) => {
            meter.udp_message_too_large.fetch_add(1, Ordering::Relaxed);
            false
        }
        Ok(Err(e)) if super::egress::withdrawn(&e) => false,
        result => {
            if !session.source_valid() {
                return false;
            }
            if let Ok(Err(error)) = result {
                record_udp_refusal(session, meter, &error);
            }
            if let Some(h) = observer {
                h.report(false);
            }
            false
        }
    }
}

async fn udp(
    admission: tokio::sync::watch::Receiver<bool>,
    meter: Arc<super::meter::Meter>,
    capture: &Capture,
    routes: Arc<Routes>,
    key: UdpKey,
    mut queue: mpsc::Receiver<Vec<u8>>,
) -> UdpKey {
    let (flow, dscp) = key;
    let Some(packet) = queue.recv().await else {
        return key;
    };
    let mut pending = std::collections::VecDeque::new();
    let domain = if routes.policy.needs_domain()
        || routes.imported.values().any(|r| r.rules.needs_domain())
    {
        let mut initial = super::quic::Initial::default();
        sniff_until_retired(
            &admission,
            udp_domain(&packet, &mut queue, &mut pending, |data| initial.push(data)),
        )
        .await
    } else {
        None
    };
    let Some((session, mut health)) = meter.dial_result(
        "udp",
        timeout(
            Duration::from_secs(20),
            routes.dial(
                admission,
                Network::Udp,
                flow,
                domain.as_deref(),
                dscp,
                transport::connect_udp,
            ),
        )
        .await,
    ) else {
        return key;
    };
    drop(routes);
    let mut buffer = vec![0; 65536];
    let observer = health.clone();
    let mut questions =
        (health.is_some() && flow.1.port() == 53).then(super::dns_evidence::Pending::default);
    if !send_datagram(&session, &packet, &meter, observer.as_ref()).await {
        return key;
    }
    let first = sleep(FIRST_REPLY);
    tokio::pin!(first);
    if let Some(p) = &mut questions {
        p.sent(&packet);
    }
    drop(packet);
    // Health timeouts are observations, not traffic.
    let idle = sleep(Duration::from_secs(60));
    tokio::pin!(idle);
    loop {
        tokio::select! {
            packet=async {if let Some(next)=pending.pop_front(){Some(next)}else{queue.recv().await}}=>{
                let Some(packet)=packet else {break};
                if !send_datagram(&session, &packet, &meter, observer.as_ref()).await { break; }
                if let Some(p)=&mut questions{
                    let waiting=p.waiting();
                    p.sent(&packet);
                    if !waiting && p.waiting(){first.as_mut().reset(tokio::time::Instant::now()+FIRST_REPLY);}
                }

            }
            result=session.recv(&mut buffer)=>{
                let n = match result {
                    Ok(n) => n,
                    Err(error) => {
                        if !session.source_valid() {break}
                        record_udp_refusal(&session, &meter, &error);
                        if let Some(h)=&observer{h.report(false)}
                        break;
                    }
                };
                meter.udp_download(n);
                if questions.as_ref().is_none_or(|p|p.matched(&buffer[..n])) && let Some(h)=health.take(){h.report(true);questions=None;}
                if capture.reply(flow.1,flow.0,&buffer[..n]).await.is_err(){break}
            }
            // Ordinary UDP may be unidirectional. Silence is only evidence for DNS.
            _=&mut first, if questions.as_ref().is_some_and(|p|p.waiting())=>{
                if !session.source_valid(){break}
                if let Some(h)=health.take(){h.report(false)}
                meter.dns_health_timeouts.fetch_add(1, Ordering::Relaxed);
                questions=None;
                continue;
            }
            _=&mut idle=>break
        }
        idle.as_mut()
            .reset(tokio::time::Instant::now() + Duration::from_secs(60));
    }
    key
}

async fn refresh(
    index: usize,
    feed: Subscription,
    delay: u64,
    wake: Arc<tokio::sync::Notify>,
    previous: Option<(Candidate, bool)>,
    status: Option<Arc<Status>>,
) -> (
    usize,
    Result<Candidate, String>,
    Option<Candidate>,
    super::subscription::ParseReport,
) {
    if let Some((old, retry)) = previous {
        let now = super::subscription::now();
        let remaining = delay.saturating_sub(now.saturating_sub(old.source.fetched_at));
        let resources = old
            .profile
            .1
            .next_delay(&old.profile, &feed.provider_urls, now)
            .ok()
            .flatten();
        let nodes = old
            .source
            .node_sources
            .next_delay(&old.profile, &feed, now)
            .ok()
            .flatten();
        let due = resources
            .into_iter()
            .chain(nodes)
            .min()
            .map(|d| if retry { d.max(60) } else { d })
            .filter(|d| *d < remaining);
        tokio::select! {
            _=sleep(Duration::from_secs(due.unwrap_or(remaining)))=>{
                if due.is_some(){
                    if let Some(status) = &status {
                        status.feeds.lock().unwrap()[index].refreshing = true;
                    }
                    let now=super::subscription::now();
                    let mut report=Default::default();
                    let candidate=async {
                        let (rules, nodes)=tokio::join!(
                            old.profile.1.refresh_due(&feed,&old.profile,now),
                            old.source.node_sources.refresh_due(&feed,&old.profile,now)
                        );
                        feed.prepare_inner(old.source.with_resources(rules?, nodes?),Some(&mut report))
                    }.await;
                    return (index,candidate,Some(old),report);
                }
            }
            _=wake.notified()=>{}
        }
    } else {
        tokio::select! { _=sleep(Duration::from_secs(delay))=>{}, _=wake.notified()=>{} }
    }
    if let Some(status) = &status {
        status.feeds.lock().unwrap()[index].refreshing = true;
    }
    let (candidate, report) = feed.download_report().await;
    (index, candidate, None, report)
}

struct Catalog {
    geo: super::geo::Geo,
    geo_error: Option<String>,
    profiles: Vec<Arc<Profile>>,
    feeds: Vec<Vec<Node>>,
    routes: Arc<Routes>,
}
impl Catalog {
    fn new(cfg: &ProxyConfig) -> Result<Self, String> {
        let feeds = vec![vec![]; cfg.subscriptions.len()];
        let empty = Arc::new(Profile::default());
        let profiles = vec![empty; feeds.len()];
        // Missing or unreadable geo data makes the rules that need it
        // unresolved; it must not make every other proxy rule unusable.
        let (geo, geo_error) =
            match super::geo::Geo::load(cfg.geoip.as_deref(), cfg.geosite.as_deref()) {
                Ok(geo) => (geo, None),
                Err(error) => (super::geo::Geo::default(), Some(error)),
            };
        let mut routes = Routes::compile(cfg, &feeds, &profiles, &geo)?;
        routes.pool = cfg
            .fake_ip_range
            .as_ref()
            .map(|s| {
                super::fake_ip::Pool::with_mode(
                    s,
                    &cfg.fake_ip_filter,
                    cfg.fake_ip_filter_mode.unwrap_or_default(),
                )
                .map(Arc::new)
            })
            .transpose()?;
        let routes = Arc::new(routes);
        Ok(Self {
            geo,
            geo_error,
            feeds,
            routes,
            profiles,
        })
    }
    fn update(
        &mut self,
        cfg: &ProxyConfig,
        index: usize,
        result: Result<Vec<Node>, String>,
        profile: &Profile,
    ) -> Result<(), String> {
        let entries = result?;
        if self.feeds[index] == entries && *self.profiles[index] == *profile {
            return Ok(());
        }
        let mut feeds = self.feeds.clone();
        feeds[index] = entries;
        let mut profiles = self.profiles.clone();
        profiles[index] = Arc::new(profile.clone());
        let mut next = Routes::compile(cfg, &feeds, &profiles, &self.geo)?;
        next.bindings.clone_from(&self.routes.bindings);
        next.pool.clone_from(&self.routes.pool);
        next.last_chain_failure
            .clone_from(&self.routes.last_chain_failure);
        if let Some(pool) = &next.pool {
            let authorized: Vec<_> = profiles
                .iter()
                .zip(&cfg.subscriptions)
                .filter(|(_, s)| s.import_dns == Some(true))
                .map(|(p, _)| p.clone())
                .collect();
            pool.replace_filters(&authorized);
        }
        next.policy.inherit(&self.routes.policy, |name| {
            let (Some(new), Some(old)) = (next.nodes.get(name), self.routes.nodes.get(name)) else {
                return false;
            };
            if new.account == old.account {
                return new == old;
            }
            // Meter updates affect admission, but leave the dial path intact.
            let mut comparable = new.clone();
            comparable.account.clone_from(&old.account);
            &comparable == old
        });
        // A rule reload must not erase the reported fallback count of earlier
        // decisions in this generation; the rule count is replaced above.
        next.unresolved = std::sync::Arc::new(super::remote_rules::UnresolvedState::carrying(
            next.unresolved.rules,
            &self.routes.unresolved,
        ));
        let routes = Arc::new(next);
        self.feeds = feeds;
        self.routes.retired.send_replace(true);
        self.routes = routes;
        self.profiles = profiles;
        Ok(())
    }
}

use serde_json::{Value, json};
use std::sync::{
    Mutex, Weak,
    atomic::{AtomicUsize, Ordering},
};
pub(crate) static DNS_VIEW: std::sync::RwLock<u64> = std::sync::RwLock::new(0);
static CURRENT: Mutex<Weak<Status>> = Mutex::new(Weak::new());

/// How a runtime error should be handled by the supervisor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeErrorClass {
    /// Per-packet, monitor or refresh work failed; the proxy can keep serving.
    Retryable,
    /// The capture/guard attachment can no longer be trusted; stop and report.
    Fatal,
}

/// Classify an error leaving the proxy's packet/monitor loop. Errors about a
/// single packet or a stale route snapshot are retryable; a lost TCX attachment
/// or an unreadable guard snapshot means the proxy must be reported unavailable.
pub fn runtime_error_class(error: &io::Error) -> RuntimeErrorClass {
    // Guard/ownership failures are the only errors that prove the capture can
    // no longer be trusted. Packet, monitor and refresh failures can be retried
    // or dropped while the rest of the capture keeps serving.
    const FATAL: &[&str] = &[
        "unavailable: incomplete or unowned routes",
        "overlaps an earlier routing rule",
        "malformed ownership record",
        "proxy route guard",
        "proxy guard identity",
        "proxy LAN TCX attachment lost",
        "proxy LAN TCX query failed",
        "unsafe proxy runtime directory",
        "unsafe proxy route lock",
    ];
    let message = error.to_string();
    if FATAL.iter().any(|text| message.contains(text)) {
        RuntimeErrorClass::Fatal
    } else {
        RuntimeErrorClass::Retryable
    }
}
/// Backoff for consecutive retryable packet-level errors. The first error waits
/// 50 ms and each further consecutive error doubles the delay, capped at 2 s.
/// A successful accept or receive resets the streak.
fn packet_backoff(consecutive: u32) -> Duration {
    const BASE: Duration = Duration::from_millis(50);
    const MAX: Duration = Duration::from_secs(2);
    let shift = consecutive.saturating_sub(1).min(6);
    (BASE * (1u32 << shift)).min(MAX)
}
/// Bounds the rate of packet-level retries after consecutive failures. A
/// fatal capture/ownership error is never gated: it stops the runtime.
#[derive(Default)]
struct RetryGate {
    failures: u32,
    due: Option<tokio::time::Instant>,
}
impl RetryGate {
    fn ready(&self) -> bool {
        self.due
            .is_none_or(|due| tokio::time::Instant::now() >= due)
    }
    fn next_due(&self) -> Option<tokio::time::Instant> {
        self.due.filter(|_| !self.ready())
    }
    fn succeeded(&mut self) {
        self.failures = 0;
        self.due = None;
    }
    fn failed(&mut self, error: &io::Error) -> RuntimeErrorClass {
        let class = runtime_error_class(error);
        if class == RuntimeErrorClass::Retryable {
            self.failures = self.failures.saturating_add(1);
            self.due = Some(tokio::time::Instant::now() + packet_backoff(self.failures));
        }
        class
    }
}
fn note_retryable(status: &Status, site: &str, error: &io::Error) {
    status
        .runtime_retryable_errors
        .fetch_add(1, Ordering::Relaxed);
    *status.last_runtime_error.lock().unwrap() = Some(format!("{site}: {error}"));
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    StartFailed,
    RuntimeFailed,
}
impl UnavailableReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartFailed => "start_failed",
            Self::RuntimeFailed => "runtime_failed",
        }
    }
}
#[derive(Clone, serde::Serialize)]
struct Unavailable {
    reason: UnavailableReason,
    error: String,
}
static UNAVAILABLE: Mutex<Option<Unavailable>> = Mutex::new(None);
/// Record why the transparent proxy is unavailable without failing the gateway.
/// A recorded failure makes `snapshot()` report `running: false` until a later
/// successful `Runtime::start` or an explicit `clear_unavailable()`.
pub fn record_unavailable(reason: UnavailableReason, error: impl Into<String>) {
    *UNAVAILABLE.lock().unwrap() = Some(Unavailable {
        reason,
        error: error.into(),
    });
}
/// Clear a recorded proxy unavailable status (for example after a restart).
pub fn clear_unavailable() {
    *UNAVAILABLE.lock().unwrap() = None;
}
pub fn fake_pool() -> Option<Arc<super::fake_ip::Pool>> {
    CURRENT.lock().unwrap().upgrade()?.pool.clone()
}
pub(crate) type DnsProfiles = (Vec<Arc<super::remote_dns::RemoteDns>>, super::geo::Geo);
pub(crate) fn dns_profiles() -> DnsProfiles {
    let Some(status) = CURRENT.lock().unwrap().upgrade() else {
        return Default::default();
    };
    let feeds = status
        .feeds
        .lock()
        .unwrap()
        .iter()
        .filter_map(|f| f.dns.clone())
        .collect();
    (feeds, status.geo.clone())
}
#[derive(serde::Serialize)]
struct RefreshOutcome {
    parsed_nodes: Option<usize>,
    rejected_nodes: Option<usize>,
    candidate_nodes: Option<usize>,
    published: bool,
    persisted: Option<bool>,
}
struct FeedStatus {
    last_refresh: Option<RefreshOutcome>,
    refresh_attempts: u64,
    content_revision: u64,
    persisted_revision: Option<u64>,
    content_id: Option<[u8; 32]>,
    dns_authorized: bool,
    node_dns_authorized: bool,
    dns_declared: Option<super::remote_dns::DnsSummary>,
    enforce_account: bool,
    use_interval: bool,
    interval: u64,
    last_error: Option<&'static str>,
    last_http_status: Option<u16>,
    choices: Option<Arc<RemoteGroups>>,
    key: Vec<u8>,
    picks: HashMap<String, String>,
    dns: Option<Arc<super::remote_dns::RemoteDns>>,
    name: String,
    count: usize,
    state: &'static str,
    /// A refresh is in flight; the published snapshot (state/count) still
    /// describes the last accepted content until the new one is applied.
    refreshing: bool,
    cached: bool,
    fetched_at: Option<u64>,
    metadata: super::metadata::Metadata,
    profile: super::profile::ProfileSummary,
    wake: Arc<tokio::sync::Notify>,
}
impl FeedStatus {
    fn pending(feed: &Subscription) -> Self {
        Self {
            last_refresh: None,
            refresh_attempts: 0,
            content_revision: 0,
            persisted_revision: None,
            content_id: None,
            dns_authorized: feed.import_dns == Some(true),
            node_dns_authorized: !feed.node_resolvers.is_empty(),
            dns_declared: None,
            enforce_account: feed.enforce_account == Some(true),
            use_interval: feed.use_update_interval == Some(true),
            interval: feed.interval_secs,
            name: feed.name.clone(),
            last_error: None,
            last_http_status: None,
            count: 0,
            choices: None,
            key: pick_key(feed),
            picks: HashMap::new(),
            dns: None,
            state: "pending",
            refreshing: false,
            cached: false,
            fetched_at: None,
            metadata: Default::default(),
            profile: Default::default(),
            wake: Default::default(),
        }
    }
    fn view(&self) -> Value {
        let interval = if self.use_interval {
            self.metadata.suggested_interval(self.interval)
        } else {
            self.interval
        };
        let now = now();
        json!({"name":self.name,"refresh_attempts":self.refresh_attempts,"last_refresh":self.last_refresh,"content_revision":self.content_revision,"persisted_revision":self.persisted_revision,"interval_secs":interval,"account_blocked":self.enforce_account&&self.metadata.blocked(now),"last_error":self.last_error,"last_http_status":self.last_http_status,"nodes":self.count,"state":self.state,"refreshing":self.refreshing,"cached":self.cached,"fetched_at":self.fetched_at,"account":self.metadata.status(now),"profile":self.profile,"dns_authorized":self.dns_authorized,"node_dns_authorized":self.node_dns_authorized,"dns_declared":self.dns_declared})
    }
    fn record_failure(&mut self, error: Option<&str>) {
        self.last_error = Some(
            error
                .map(super::subscription::failure_kind)
                .unwrap_or("policy"),
        );
        self.last_http_status = error
            .and_then(|e| e.strip_prefix("subscription HTTP status "))
            .filter(|s| s.len() == 3)
            .and_then(|s| s.parse().ok())
            .filter(|code| (100..=599).contains(code) && *code != 200);
    }
    fn apply(&mut self, candidate: &Candidate, cached: bool, state: &'static str) {
        if !cached {
            self.refresh_attempts += 1;
            self.last_refresh = Some(RefreshOutcome {
                parsed_nodes: Some(candidate.nodes.len()),
                rejected_nodes: Some(0),
                candidate_nodes: Some(candidate.nodes.len()),
                published: true,
                persisted: None,
            });
        }
        if self.content_id != Some(candidate.content_id) {
            self.content_revision += 1;
            self.content_id = Some(candidate.content_id);
        }
        self.dns.clone_from(&candidate.dns);
        self.count = candidate.nodes.len();
        self.last_error = None;
        self.last_http_status = None;
        self.state = state;
        self.refreshing = false;
        self.cached = cached;
        if cached {
            self.persisted_revision = Some(self.content_revision);
        }
        self.metadata = candidate.source.metadata.clone();
        self.fetched_at = Some(candidate.source.fetched_at);
        self.profile = candidate.profile.summary();
        self.dns_declared = super::remote_dns::DnsSummary::declared(&candidate.profile);
    }
}
struct Checks {
    nodes: HashMap<String, Node>,
    http: Option<SocketAddr>,
    dns: Option<SocketAddr>,
    paused: tokio::sync::watch::Sender<bool>,
}
impl Checks {
    fn new(cfg: &ProxyConfig, routes: &Routes, paused: bool) -> Self {
        let first =
            |targets: &[SocketAddr]| targets.first().copied().filter(|t| routes.allowed(*t));
        Self {
            nodes: cfg
                .nodes
                .iter()
                .map(|n| (n.name.clone(), routes.nodes[&n.name].clone()))
                .collect(),
            http: first(&cfg.probe_http),
            dns: first(&cfg.probe_dns),
            paused: tokio::sync::watch::channel(paused).0,
        }
    }
    fn admit(
        &self,
        name: &str,
        network: &str,
    ) -> Option<(Node, SocketAddr, tokio::sync::watch::Receiver<bool>)> {
        let paused = self.paused.subscribe();
        if *paused.borrow() {
            return None;
        }
        let node = self.nodes.get(name)?;
        let target = match network {
            "tcp" => self.http?,
            "udp" if node.supports_udp() => self.dns?,
            _ => return None,
        };
        Some((node.clone(), target, paused))
    }
}

pub async fn check_node(name: &str, network: &str) -> Result<Value, String> {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    const UNAVAILABLE: &str = "check_unavailable";
    let _permit = LIMIT.try_acquire().map_err(|_| "check_busy")?;
    // Keep only a receiver so runtime shutdown also cancels the check.
    let (node, target, mut paused) = CURRENT
        .lock()
        .unwrap()
        .upgrade()
        .and_then(|s| s.checks.as_ref()?.admit(name, network))
        .ok_or(UNAVAILABLE)?;
    let work = async {
        if network == "tcp" {
            super::active::http(&node, target, CONNECT).await
        } else {
            super::active::dns(&node, target, CONNECT).await
        }
    };
    let result = tokio::select! {
    biased;
    _=paused.changed()=>return Err(UNAVAILABLE.into()),
    value=async {if let Some(account)=&node.account {account.while_valid(work).await}else{Some(work.await)}}=>value,
    };
    match result {
        Some(Ok(_)) => Ok(json!({"network":network,"ok":true})),
        None | Some(Err("endpoint-denied" | "relay-port-unavailable" | "source-withdrawn")) => {
            Err(UNAVAILABLE.into())
        }
        Some(Err(_)) => Err("check_failed".into()),
    }
}

#[derive(Default)]
struct Status {
    checks: Option<Checks>,
    tcx_order: crate::config::TcxOrder,
    geo: super::geo::Geo,
    geo_error: Option<String>,
    route_guard: Value,
    last_chain_failure: ChainFailure,
    decisions: Mutex<Decisions>,
    revision: AtomicUsize,
    meter: Arc<super::meter::Meter>,
    control: Option<mpsc::Sender<Command>>,
    generation: u64,
    paused: std::sync::atomic::AtomicBool,
    pool: Option<Arc<super::fake_ip::Pool>>,
    tcp: AtomicUsize,
    udp: AtomicUsize,
    feeds: Mutex<Vec<FeedStatus>>,
    fixed: usize,
    directory: std::path::PathBuf,
    no_alive: Arc<AtomicUsize>,
    borrowed_dns_routes: Arc<AtomicUsize>,
    endpoint_caches: Mutex<Vec<super::transport::EndpointCache>>,
    gateway_ready: Arc<tokio::sync::Notify>,
    probe_success: AtomicUsize,
    probe_failure: AtomicUsize,
    runtime_retryable_errors: AtomicUsize,
    last_runtime_error: Mutex<Option<String>>,
    unresolved: Arc<super::remote_rules::UnresolvedState>,
    runtime_issues: Vec<String>,
}
fn pick_key(feed: &Subscription) -> Vec<u8> {
    let mut key = b"select:".to_vec();
    key.extend(feed.identity());
    key
}
#[test]
fn udp_dscp_queue_isolation() {
    let status = Status::default();
    let mut queues = HashMap::new();
    let flow = (
        "192.0.2.1:1234".parse().unwrap(),
        "192.0.2.2:53".parse().unwrap(),
    );
    let plain = udp_key(flow, false, None).unwrap();
    assert_eq!(udp_key(flow, false, Some(46)), Some(plain));
    assert_eq!(udp_key(flow, true, None), None);
    let zero = udp_key(flow, true, Some(0)).unwrap();
    let ef = udp_key(flow, true, Some(46)).unwrap();
    let mut old = status.enqueue_udp(&mut queues, plain, b"plain").unwrap();
    let mut a = status.enqueue_udp(&mut queues, zero, b"zero").unwrap();
    let mut b = status.enqueue_udp(&mut queues, ef, b"ef").unwrap();
    queues.remove(&zero);
    status.enqueue_udp(&mut queues, ef, b"next");
    assert_eq!(old.try_recv().unwrap(), b"plain");
    assert_eq!(a.try_recv().unwrap(), b"zero");
    assert_eq!(b.try_recv().unwrap(), b"ef");
    assert_eq!(b.try_recv().unwrap(), b"next");
}

#[test]
fn udp_overload_across_pause_and_reload() {
    let old = Status::default();
    let mut queues = HashMap::new();
    let flow = |port| {
        (
            (
                SocketAddr::from(([127, 0, 0, 1], port)),
                SocketAddr::from(([127, 0, 0, 1], 53)),
            ),
            None,
        )
    };
    let mut receivers: Vec<_> = (1..=256)
        .map(|port| old.enqueue_udp(&mut queues, flow(port), b"first").unwrap())
        .collect();
    old.paused.store(true, Ordering::Relaxed);
    assert!(old.enqueue_udp(&mut queues, flow(257), b"paused").is_none());
    old.enqueue_udp(&mut queues, flow(1), b"existing");
    assert_eq!(receivers[0].try_recv().unwrap(), b"first");
    assert_eq!(receivers[0].try_recv().unwrap(), b"existing");
    let next = Status {
        meter: old.meter.clone(),
        ..Status::default()
    };
    assert!(next.enqueue_udp(&mut queues, flow(257), b"over").is_none());
    assert_eq!(next.meter.snapshot()["udp_capacity_rejections"], 1);
    assert_eq!(next.meter.snapshot()["udp_queue_full_drops"], 0);
    for _ in 0..6 {
        next.enqueue_udp(&mut queues, flow(1), b"data");
    }
    assert_eq!(next.meter.snapshot()["udp_queue_full_drops"], 2);
    assert_eq!(next.meter.snapshot()["udp_capacity_rejections"], 1);
}

impl Status {
    fn enqueue_udp(
        &self,
        queues: &mut HashMap<UdpKey, mpsc::Sender<Vec<u8>>>,
        flow: UdpKey,
        packet: &[u8],
    ) -> Option<mpsc::Receiver<Vec<u8>>> {
        if let Some(tx) = queues.get(&flow) {
            if let Err(mpsc::error::TrySendError::Full(_)) = tx.try_send(packet.to_vec()) {
                self.meter
                    .udp_queue_full_drops
                    .fetch_add(1, Ordering::Relaxed);
            }
            return None;
        }
        if self.paused.load(Ordering::Relaxed) {
            return None;
        }
        if queues.len() >= UDP_LIMIT {
            self.meter
                .udp_capacity_rejections
                .fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let (tx, rx) = mpsc::channel(4);
        tx.try_send(packet.to_vec()).expect("fresh UDP queue");
        queues.insert(flow, tx);
        Some(rx)
    }

    fn publish(&self, routes: &Routes) {
        *self.decisions.lock().unwrap() = routes.decisions.clone();
        *self.endpoint_caches.lock().unwrap() = routes
            .nodes
            .values()
            .filter(|n| n.hops.is_empty() && n.resolver.is_some())
            .map(|n| n.endpoint_cache.clone())
            .collect();
        let mut feeds = self.feeds.lock().unwrap();
        self.revision.fetch_add(1, Ordering::Relaxed);
        for f in feeds.iter_mut() {
            f.choices = routes.imported.get(&f.name).map(|r| r.groups.clone());
            if let Some(groups) = &f.choices {
                for (group, member) in &f.picks {
                    let _ = groups.select(group, member);
                }
            }
        }
    }
}
pub fn group_choices() -> Value {
    let mut groups = vec![];
    if let Some(status) = CURRENT.lock().unwrap().upgrade() {
        let feeds = status.feeds.lock().unwrap();
        let revision = status.revision.load(Ordering::Relaxed);
        for f in feeds.iter() {
            if let Some(pool) = &f.choices {
                for (group, members, selected) in pool.choices() {
                    let saved = f.picks.get(group);
                    groups.push(json!({"expansion":pool.expansion(group),"revision":revision,"subscription":f.name,"group":group,"members":members,"selected":selected,"override":saved.is_some_and(|s|s==selected),"invalid":saved.is_some_and(|s|s!=selected)}));
                }
            }
        }
    }
    json!({"schema_version":1,"groups":groups})
}
pub async fn select_member(
    name: String,
    group: String,
    member: Option<String>,
    expected: usize,
) -> Result<(), String> {
    let current = CURRENT.lock().unwrap().upgrade().ok_or("proxy offline")?;
    if expected != current.revision.load(Ordering::Relaxed) {
        return Err("group revision changed".into());
    }
    enqueue(
        "select",
        Some(Selection {
            name,
            group,
            member,
            expected,
        }),
    )
    .await
}
struct Selection {
    name: String,
    group: String,
    member: Option<String>,
    expected: usize,
}
fn select(status: &Status, s: Selection) -> Result<(), String> {
    let mut feeds = status.feeds.lock().unwrap();
    if s.expected != status.revision.load(Ordering::Relaxed) {
        return Err("group revision changed".into());
    }
    let (name, group, member) = (s.name.as_str(), s.group.as_str(), s.member.as_deref());
    let f = feeds
        .iter_mut()
        .find(|f| f.name == name)
        .ok_or("unknown subscription")?;
    let pool = f.choices.as_ref().ok_or("no delegated groups")?;
    let (_, members, _) = pool
        .choices()
        .find(|(g, _, _)| *g == group)
        .ok_or("unknown select group")?;
    let chosen = member.unwrap_or(&members[0]);
    if !members.iter().any(|v| v == chosen) {
        return Err("unknown group member".into());
    }
    let mut picks = f.picks.clone();
    if member.is_some() {
        picks.insert(group.into(), chosen.into());
    } else {
        picks.remove(group);
    }
    let key = f.key.clone();
    let pool = pool.clone();
    let chosen = chosen.to_owned();
    drop(feeds);
    super::cache::store_subscription(
        &status.directory,
        &key,
        &serde_json::to_vec(&picks).map_err(|_| "invalid choice")?,
    )
    .map_err(|_| "cannot persist group selection")?;
    let mut feeds = status.feeds.lock().unwrap();
    let f = feeds
        .iter_mut()
        .find(|f| f.name == name)
        .ok_or("unknown subscription")?;
    pool.select(group, &chosen)?;
    f.picks = picks;
    status.revision.fetch_add(1, Ordering::Relaxed);
    Ok(())
}
/// Release online refreshes and the first probe round only after the gateway installed its routes.
pub fn gateway_ready() {
    if let Some(status) = CURRENT.lock().unwrap().upgrade() {
        status.gateway_ready.notify_one();
    }
}

pub fn request_refresh(name: &str) -> Result<(), String> {
    let status = CURRENT.lock().unwrap().upgrade().ok_or("proxy offline")?;
    let mut feeds = status.feeds.lock().unwrap();
    let feed = feeds
        .iter_mut()
        .find(|f| f.name == name)
        .ok_or("unknown subscription")?;
    feed.refreshing = true;
    feed.wake.notify_one();
    Ok(())
}
fn decision_snapshot(decisions: &Decisions, view: &mut Value) {
    let log = decisions.lock().unwrap().clone();
    view["decisions_evicted"] = json!(log.back().map_or(0, |d| d.sequence - 1));
    view["recent_decisions"] = json!(log);
}
pub fn snapshot() -> Value {
    let unavailable = UNAVAILABLE.lock().unwrap().clone();
    let status = CURRENT.lock().unwrap().upgrade();
    let running = status.is_some() && unavailable.is_none();
    let status = status.unwrap_or_default();
    let feeds: Vec<Value> = status
        .feeds
        .lock()
        .unwrap()
        .iter()
        .map(FeedStatus::view)
        .collect();
    let nodes = status.fixed as u64
        + feeds
            .iter()
            .filter_map(|f| f["nodes"].as_u64())
            .sum::<u64>();
    let failure = status
        .last_chain_failure
        .lock()
        .unwrap()
        .map(|(hop, stage)| json!({"hop":hop,"stage":stage}));
    let mut view = json!({"last_dial_failure":status.meter.last_dial_failure(),"last_tcp_end":status.meter.last_tcp(),"udp_message_too_large":status.meter.udp_message_too_large.load(Ordering::Relaxed),"udp_empty_unsupported":status.meter.udp_empty_unsupported.load(Ordering::Relaxed),"udp_direct_refused":status.meter.udp_direct_refused.load(Ordering::Relaxed),"udp_relay_refused":status.meter.udp_relay_refused.load(Ordering::Relaxed),"dns_health_timeouts":status.meter.dns_health_timeouts.load(Ordering::Relaxed),"last_chain_failure":failure,"running":running,"traffic":status.meter.snapshot(),"paused":status.paused.load(Ordering::Relaxed),"generation":status.generation,"borrowed_dns_routes":status.borrowed_dns_routes.load(Ordering::Relaxed),"no_alive":status.no_alive.load(Ordering::Relaxed),"probe_success":status.probe_success.load(Ordering::Relaxed),"probe_failure":status.probe_failure.load(Ordering::Relaxed),"tcp_sessions":status.tcp.load(Ordering::Relaxed),"udp_sessions":status.udp.load(Ordering::Relaxed),"nodes":nodes,"subscriptions":*feeds});
    view["unresolved_rules"] = json!(status.unresolved.rules);
    view["unresolved_fallbacks"] = json!(status.unresolved.fallbacks());
    view["geo"] = json!({"error": status.geo_error, "available": status.geo_error.is_none()});
    view["route_guard"] = status.route_guard.clone();
    view["runtime_retryable_errors"] =
        json!(status.runtime_retryable_errors.load(Ordering::Relaxed));
    view["last_runtime_error"] = json!(*status.last_runtime_error.lock().unwrap());
    view["runtime_issues"] = json!(status.runtime_issues);
    let decisions = status.decisions.lock().unwrap().clone();
    decision_snapshot(&decisions, &mut view);
    if running {
        let mut totals = [0usize; 4];
        for cache in status.endpoint_caches.lock().unwrap().iter() {
            for (total, count) in totals.iter_mut().zip(cache.counts()) {
                *total = total.saturating_add(count);
            }
        }
        let [hits, misses, expired, invalidated] = totals;
        view["endpoint_cache"] =
            json!({"hits":hits,"misses":misses,"expired":expired,"invalidated":invalidated});
        view["tcx_order"] = json!(status.tcx_order);
    }
    view["unavailable"] = match unavailable {
        Some(Unavailable { reason, error }) => {
            json!({"reason": reason.as_str(), "error": error})
        }
        None => Value::Null,
    };
    view
}
fn probe_group(index: usize, total: usize) -> usize {
    index * total.div_ceil(8) / total
}
#[test]
fn dns_groups_never_isolate_tail_nodes() {
    for count in 2usize..=1024 {
        let mut sizes = vec![0; count.div_ceil(8usize)];
        for i in 0..count {
            sizes[probe_group(i, count)] += 1;
        }
        assert!(
            sizes.iter().all(|n| (2..=8).contains(n)),
            "{count}: {sizes:?}"
        );
    }
}
type ProbeCursor = std::sync::Mutex<Option<(String, bool, SocketAddr)>>;
type ProbeJob<'a, T> = (
    &'a String,
    T,
    Network,
    SocketAddr,
    Option<(SocketAddr, usize)>,
);

fn probe_queue<'a, T: 'a>(
    mut jobs: Vec<ProbeJob<'a, T>>,
    cursor: &'a ProbeCursor,
) -> impl Iterator<Item = ProbeJob<'a, T>> {
    let key = |job: &ProbeJob<'a, T>| (job.0, matches!(job.2, Network::Udp), job.3);
    jobs.sort_unstable_by_key(key);
    if let Some((name, udp, target)) = cursor.lock().unwrap().as_ref() {
        let start = jobs.partition_point(|job| key(job) <= (name, *udp, *target));
        jobs.rotate_left(start);
    }
    // Advance on admission: a reload can cancel every in-flight future.
    jobs.into_iter().inspect(move |job| {
        let (name, udp, target) = key(job);
        *cursor.lock().unwrap() = Some((name.clone(), udp, target));
    })
}

#[tokio::test]
async fn cancelled_probe_rounds_reach_every_node() {
    let cursor = ProbeCursor::default();
    let names: Vec<_> = (0..1024).map(|i| format!("node-{i:04}")).collect();
    let target = "192.0.2.1:80".parse().unwrap();
    let mut seen = std::collections::HashSet::new();
    for round in 0..128 {
        let mut jobs: Vec<_> = names
            .iter()
            .map(|name| (name, (), Network::Tcp, target, None))
            .collect();
        jobs.rotate_left(round);
        let mut admitted = 0;
        {
            let mut stream = futures::stream::iter(probe_queue(jobs, &cursor))
                .map(|job| {
                    admitted += 1;
                    seen.insert(job.0);
                    std::future::pending::<()>()
                })
                .buffer_unordered(8);
            assert!(futures::poll!(stream.next()).is_pending());
        }
        assert_eq!(admitted, 8);
    }
    assert_eq!(seen.len(), names.len());
}

async fn probe_round(
    cursor: &ProbeCursor,
    routes: Arc<Routes>,
    http: Vec<SocketAddr>,
    dns: Vec<SocketAddr>,
    status: Arc<Status>,
) {
    #[derive(Default)]
    struct Observers<'a> {
        remaining: usize,
        answered: bool,
        silent: Vec<((&'a str, u16), policy::Health)>,
    }
    let mut groups = HashMap::new();
    let mut jobs = Vec::new();
    let udp_count = routes.nodes.values().filter(|n| n.supports_udp()).count();
    let mut udp_index = 0;
    for (name, node) in &routes.nodes {
        for &target in &http {
            if routes.allowed(target) {
                jobs.push((name, node, Network::Tcp, target, None));
            }
        }
        if node.supports_udp() {
            let group = probe_group(udp_index, udp_count);
            udp_index += 1;
            for &target in &dns {
                if routes.allowed(target) {
                    groups
                        .entry((target, group))
                        .or_insert_with(Observers::default)
                        .remaining += 1;
                    jobs.push((name, node, Network::Udp, target, Some((target, group))));
                }
            }
        }
    }
    // Correlation groups never block admission of unrelated work.
    let probes = futures::stream::iter(probe_queue(jobs, cursor))
        .map(|(name, node, net, target, key)| {
            let health = routes.policy.probe_health(name, net, target);
            async move {
                let work = async {
                    match net {
                        Network::Tcp => super::active::http(node, target, CONNECT).await,
                        Network::Udp => super::active::dns(node, target, CONNECT).await,
                    }
                };
                let result = if let Some(account) = &node.account {
                    account.while_valid(work).await
                } else {
                    Some(work.await)
                };
                (key, node, health, result)
            }
        })
        .buffer_unordered(8);
    tokio::pin!(probes);
    while let Some((key, node, health, result)) = probes.next().await {
        let mut group = key.and_then(|id| groups.get_mut(&id));
        match result {
            None | Some(Err("endpoint-denied" | "relay-port-unavailable" | "source-withdrawn")) => {
            }
            Some(Err("dns-silence")) => {
                health.invalidate_sample();
                group
                    .as_mut()
                    .expect("DNS observation")
                    .silent
                    .push(((&node.host, node.port), health));
            }
            Some(Ok(rtt)) => {
                if let Some(g) = group.as_mut() {
                    g.answered = true;
                }
                health.record(true, Some(rtt));
                status.probe_success.fetch_add(1, Ordering::Relaxed);
            }
            Some(Err(reason)) => {
                if reason == "dns-servfail" {
                    health.invalidate_sample();
                } else {
                    health.record(false, None);
                }
                status.probe_failure.fetch_add(1, Ordering::Relaxed);
            }
        }
        let Some(group) = group else { continue };
        group.remaining -= 1;
        if group.remaining == 0 {
            let shared = !group.answered
                && group
                    .silent
                    .iter()
                    .any(|(endpoint, _)| endpoint != &group.silent[0].0);
            for (_, health) in group.silent.drain(..) {
                if !shared {
                    health.record(false, None);
                }
                status.probe_failure.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
static CONFIG_PATH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
pub fn config_path() -> Option<std::path::PathBuf> {
    CONFIG_PATH.lock().unwrap().clone()
}
pub fn set_config_path(path: std::path::PathBuf) {
    *CONFIG_PATH.lock().unwrap() = Some(path);
}
struct Command {
    selection: Option<Selection>,
    action: String,
    answer: tokio::sync::oneshot::Sender<Result<(), String>>,
}
pub async fn control(action: &str) -> Result<(), String> {
    enqueue(action, None).await
}
async fn enqueue(action: &str, selection: Option<Selection>) -> Result<(), String> {
    let status = CURRENT.lock().unwrap().upgrade().ok_or("proxy offline")?;
    let (answer, rx) = tokio::sync::oneshot::channel();
    status
        .control
        .as_ref()
        .ok_or("proxy offline")?
        .try_send(Command {
            action: action.into(),
            selection,
            answer,
        })
        .map_err(|_| "proxy busy")?;
    rx.await.map_err(|_| "proxy offline")?
}
pub struct Runtime {
    commands: mpsc::Receiver<Command>,
    lan: String,
    state: std::path::PathBuf,
    capture: Capture,
    cfg: ProxyConfig,
    catalog: Catalog,
    status: Arc<Status>,
    directory: std::path::PathBuf,
}
pub fn reconcile_cache(state: &std::path::Path, cfg: Option<&ProxyConfig>) -> io::Result<()> {
    let ids: Vec<_> = cfg
        .into_iter()
        .flat_map(|c| &c.subscriptions)
        .flat_map(|s| [s.identity(), pick_key(s)])
        .collect();
    super::cache::retain(&state.with_added_extension("subscriptions"), &ids)
}
impl Runtime {
    pub fn start(lan: &str, cfg: &ProxyConfig, state: &std::path::Path) -> io::Result<Self> {
        match Self::start_owned(lan, cfg, state) {
            Ok(runtime) => Ok(runtime),
            Err(error) => {
                record_unavailable(UnavailableReason::StartFailed, error.to_string());
                Err(error)
            }
        }
    }
    fn start_owned(lan: &str, cfg: &ProxyConfig, state: &std::path::Path) -> io::Result<Self> {
        let (tx, commands) = mpsc::channel(8);
        let (catalog, mut status) = Self::prepare(cfg, state, tx, 1, false, None)?;
        let capture = Capture::start(lan, cfg.tcx_order)?;
        // Record the guard identity now allocated (or recovered) on the capture.
        // Nothing else can observe this generation before CURRENT is set below.
        if let Some(status) = Arc::get_mut(&mut status) {
            status.route_guard = capture.route_guard();
        }
        clear_unavailable();
        let mut view = DNS_VIEW.write().unwrap();
        *CURRENT.lock().unwrap() = Arc::downgrade(&status);
        *view += 1;
        super::projection::invalidate();
        Ok(Self {
            commands,
            lan: lan.into(),
            state: state.into(),
            capture,
            directory: status.directory.clone(),
            cfg: cfg.clone(),
            catalog,
            status,
        })
    }
    fn prepare(
        cfg: &ProxyConfig,
        state: &std::path::Path,
        control: mpsc::Sender<Command>,
        generation: u64,
        paused: bool,
        old_pool: Option<&super::fake_ip::Pool>,
    ) -> io::Result<(Catalog, Arc<Status>)> {
        let directory = state.with_added_extension("subscriptions");
        let mut catalog = Catalog::new(cfg).map_err(io::Error::other)?;
        if let Some(old) = old_pool {
            let routes = Arc::get_mut(&mut catalog.routes).ok_or(io::ErrorKind::InvalidInput)?;
            let pool = routes
                .pool
                .as_mut()
                .and_then(Arc::get_mut)
                .ok_or(io::ErrorKind::InvalidInput)?;
            pool.inherit(old)?;
        } else if let Some(pool) = &catalog.routes.pool {
            pool.protect(state.with_added_extension("fake-ip"))?;
        }
        use std::hash::BuildHasher;
        let seed = std::collections::hash_map::RandomState::new().hash_one(generation)
            & ((1u64 << 52) - 1);
        let status = Arc::new(Status {
            checks: Some(Checks::new(cfg, &catalog.routes, paused)),
            tcx_order: cfg.tcx_order,
            geo: catalog.geo.clone(),
            geo_error: catalog.geo_error.clone(),
            route_guard: Value::Null,
            revision: AtomicUsize::new(seed as usize),
            control: Some(control),
            generation,
            paused: paused.into(),
            decisions: Default::default(),
            last_chain_failure: catalog.routes.last_chain_failure.clone(),
            no_alive: catalog.routes.policy.no_alive.clone(),
            borrowed_dns_routes: catalog.routes.policy.borrowed_dns_routes.clone(),
            unresolved: catalog.routes.unresolved.clone(),
            runtime_issues: cfg.runtime_issues(),
            pool: catalog.routes.pool.clone(),
            fixed: cfg.nodes.len(),
            directory: directory.clone(),
            feeds: Mutex::new(cfg.subscriptions.iter().map(FeedStatus::pending).collect()),
            ..Status::default()
        });
        for (i, feed) in cfg.subscriptions.iter().enumerate() {
            if let Some(candidate) = feed.restore(&directory)
                && catalog
                    .update(cfg, i, Ok(candidate.nodes.clone()), &candidate.profile)
                    .is_ok()
            {
                status.feeds.lock().unwrap()[i].apply(&candidate, true, "stale");
            }
        }
        for f in status.feeds.lock().unwrap().iter_mut() {
            if let Some(bytes) = super::cache::load(&directory, &f.key)? {
                f.picks = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            }
        }
        status.publish(&catalog.routes);
        Ok((catalog, status))
    }
    fn reload(
        lan: String,
        state: std::path::PathBuf,
        old: Arc<Status>,
    ) -> Result<(ProxyConfig, Catalog, Arc<Status>), String> {
        let path = CONFIG_PATH
            .lock()
            .unwrap()
            .clone()
            .ok_or("missing config path")?;
        let config = crate::Config::load(path).map_err(|_| "invalid configuration")?;
        config.validate().map_err(|_| "invalid configuration")?;
        if config.lan.interface.as_deref() != Some(&lan) || config.network.state_path != state {
            return Err("gateway restart required".into());
        }
        let cfg = config.proxy.ok_or("proxy block required")?;
        if cfg.tcx_order != old.tcx_order {
            return Err("gateway restart required".into());
        }
        let (catalog, mut status) = Self::prepare(
            &cfg,
            &state,
            old.control.clone().unwrap(),
            old.generation + 1,
            old.paused.load(Ordering::Relaxed),
            old.pool.as_deref(),
        )
        .map_err(|_| "proxy resource load failed")?;

        let next = Arc::get_mut(&mut status).ok_or("candidate status shared")?;
        next.meter = old.meter.clone();
        next.gateway_ready = old.gateway_ready.clone();
        reconcile_cache(&state, Some(&cfg))
            .map_err(|_| "subscription storage unavailable".to_owned())?;
        Ok((cfg, catalog, status))
    }
    pub async fn run(&mut self) -> io::Result<()> {
        let result = self.run_inner().await;
        if let Err(error) = &result {
            // Stop publishing a running proxy and release its captured sessions
            // before the caller drops Runtime, which releases Capture's TCX
            // link. Capture's route guard snapshot and lease preserve external
            // routes/rules while removing loimi-owned ones.
            super::transport::clear_sessions();
            *CURRENT.lock().unwrap() = Weak::new();
            // Stopping the proxy ends DNS policy use for this generation.
            // In-flight local cache entries and projected hints are dropped
            // with it; bumping DNS_VIEW here is only for observers that keep
            // a DNS service running across a proxy failure.
            *DNS_VIEW.write().unwrap() += 1;
            super::projection::invalidate();
            // Publish the failure only after owned resources are released, so
            // observers of the unavailable status see a quiescent proxy.
            record_unavailable(UnavailableReason::RuntimeFailed, error.to_string());
        }
        result
    }
    async fn run_inner(&mut self) -> io::Result<()> {
        let mut failures = vec![0u32; self.cfg.subscriptions.len()];
        let mut feeds = FuturesUnordered::new();
        for (index, feed) in self.cfg.subscriptions.iter().enumerate() {
            feeds.push(refresh(
                index,
                feed.clone(),
                0,
                self.status.feeds.lock().unwrap()[index].wake.clone(),
                None,
                Some(self.status.clone()),
            ));
        }
        let mut streams = FuturesUnordered::new();
        let mut sessions = FuturesUnordered::new();
        let mut queues = HashMap::<UdpKey, mpsc::Sender<Vec<u8>>>::new();
        let mut buf = vec![0; 65536];
        // Serialize snapshot commits with refresh publication and cache reconciliation,
        // never with packet forwarding or session progress.
        let mut selections = FuturesUnordered::new();
        let mut writes = FuturesUnordered::new();
        let mut reloads = FuturesUnordered::new();
        let probe_cursor = ProbeCursor::default();
        let mut probes = FuturesUnordered::new();
        let mut ready = false;
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut refresh_addresses = tokio::time::interval(Duration::from_millis(250));
        let route_monitor = self.capture.monitor_routes();
        tokio::pin!(route_monitor);
        let mut monitor_backoff = Duration::from_millis(250);
        let mut monitor_due = tokio::time::Instant::now();
        let mut accept_gate = RetryGate::default();
        let mut recv_gate = RetryGate::default();
        loop {
            self.status.tcp.store(streams.len(), Ordering::Relaxed);
            self.status.udp.store(sessions.len(), Ordering::Relaxed);
            tokio::select! {
                // Backoffs disable the accept/receive branches; sleep until the
                // earliest gate opens instead of spinning the loop.
                _=tokio::time::sleep_until(
                    [accept_gate.next_due(), recv_gate.next_due()].into_iter().flatten().min().unwrap_or_else(tokio::time::Instant::now)
                ), if !accept_gate.ready() || !recv_gate.ready() => {}
                _=self.status.gateway_ready.notified(), if !ready => {
                    if let Err(error) = self.capture.refresh()
                        && self.retryable("capture refresh", &error) == RuntimeErrorClass::Fatal
                    {
                        return Err(error);
                    }
                    ready=true;
                    tick.reset_immediately();
                }
                _=tick.tick(), if ready && probes.is_empty() && (!self.cfg.probe_http.is_empty()||!self.cfg.probe_dns.is_empty())=>probes.push(probe_round(&probe_cursor,self.catalog.routes.clone(),self.cfg.probe_http.clone(),self.cfg.probe_dns.clone(),self.status.clone())),
                Some(())=probes.next()=>{}
                Some(())=selections.next()=>{}
                Some(command) = self.commands.recv(), if reloads.is_empty() && selections.is_empty() => {
                    if !writes.is_empty() && (command.selection.is_some() || command.action=="reload") {
                        let _=command.answer.send(Err("proxy busy".into()));
                        continue;
                    }
                    if let Some(s)=command.selection{
                        let status=self.status.clone();
                        selections.push(async move {
                            let result=tokio::task::spawn_blocking(move || select(&status,s)).await
                                .unwrap_or_else(|_|Err("group selection failed".into()));
                            let _=command.answer.send(result);
                        });
                        continue;
                    }
                    match command.action.as_str() {
                        "pause" | "resume" => {
                            let checks=&self.status.checks.as_ref().unwrap().paused;
                            if command.action=="pause" {checks.send_replace(true);self.catalog.routes.retired.send_replace(true);}
                            self.status.paused.store(command.action == "pause", Ordering::Relaxed);
                            if command.action=="resume" {checks.send_if_modified(std::mem::take);}
                            let _ = command.answer.send(Ok(()));
                        }
                        "reload" => {
                            let (lan, state, old) = (self.lan.clone(), self.state.clone(), self.status.clone());
                            reloads.push(async move {
                                let result = tokio::task::spawn_blocking(move || Self::reload(lan, state, old)).await;
                                (command.answer, result)
                            });
                        }
                        _ => { let _ = command.answer.send(Err("unknown operation".into())); }
                    }
                }
                Some((answer, result)) = reloads.next() => {
                    let outcome = result.unwrap_or_else(|_| Err("proxy preparation failed".into())).map(|(cfg, mut catalog, status)| {
                        feeds.clear();
                        probes.clear();
                        self.status.checks.as_ref().unwrap().paused.send_replace(true);
                        self.cfg = cfg;
                        super::transport::clear_sessions();
                        // Retire both sides together: an old completion must not remove a new queue.
                        if self.catalog.routes.policy.needs_dscp() || catalog.routes.policy.needs_dscp() {
                            sessions.clear();
                            queues.clear();
                        }
                        if catalog.routes.strict==self.catalog.routes.strict{Arc::get_mut(&mut catalog.routes).expect("unpublished routes").bindings.clone_from(&self.catalog.routes.bindings);}
                        self.catalog.routes.retired.send_replace(true);
                        self.catalog = catalog;
                        status.revision.store(self.status.revision.load(Ordering::Relaxed)+1,Ordering::Relaxed);
                        self.status = status;
                        failures = vec![0; self.cfg.subscriptions.len()];
                        for (i, feed) in self.cfg.subscriptions.iter().enumerate() {
                            feeds.push(refresh(i, feed.clone(), 0, self.status.feeds.lock().unwrap()[i].wake.clone(),None,Some(self.status.clone())));
                        }
                        let mut view=DNS_VIEW.write().unwrap();*view+=1;
                        let mut current=CURRENT.lock().unwrap();
                        *current=Arc::downgrade(&self.status);
                        super::projection::invalidate();
                    });
                    let _ = answer.send(outcome);
                }
                result = &mut route_monitor, if tokio::time::Instant::now() >= monitor_due => {
                    match result {
                        Ok(()) => return Ok(()),
                        Err(error) => {
                            let retry = self.retryable("route monitor", &error);
                            if retry == RuntimeErrorClass::Retryable {
                                monitor_backoff = (monitor_backoff * 2).min(Duration::from_secs(10));
                                monitor_due = tokio::time::Instant::now() + monitor_backoff;
                                route_monitor.set(self.capture.monitor_routes());
                            } else {
                                return Err(error);
                            }
                        }
                    }
                },
                _ = refresh_addresses.tick() => {
                    if let Err(error) = self.capture.refresh()
                        && self.retryable("capture refresh", &error) == RuntimeErrorClass::Fatal
                    {
                        return Err(error);
                    }
                },
                incoming = self.capture.accept(), if streams.len() < TCP_LIMIT && accept_gate.ready() => {
                    let (socket, client, target) = match incoming {
                        Ok(value) => {
                            accept_gate.succeeded();
                            value
                        }
                        Err(error) if accept_gate.failed(&error) == RuntimeErrorClass::Retryable => {
                            // Drop this accept failure, count it, and retry after
                            // a bounded backoff instead of exiting.
                            note_retryable(&self.status, "accept", &error);
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    if self.status.paused.load(Ordering::Relaxed){continue;}
                    streams.push(tcp(self.catalog.routes.retired.subscribe(),self.status.meter.clone(),self.catalog.routes.clone(), socket, (client, target)));
                }
                Some(()) = streams.next() => {}
                packet = self.capture.recv(&mut buf), if recv_gate.ready() => {
                    let (n, client, target, dscp) = match packet {
                        Ok(value) => {
                            recv_gate.succeeded();
                            value
                        }
                        Err(error) if recv_gate.failed(&error) == RuntimeErrorClass::Retryable => {
                            // One malformed/truncated datagram must not tear down
                            // the capture; retry after a bounded backoff.
                            note_retryable(&self.status, "receive", &error);
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    let Some(flow) = udp_key((client, target), self.catalog.routes.policy.needs_dscp(), dscp) else { continue };
                    if let Some(rx) = self.status.enqueue_udp(&mut queues, flow, &buf[..n]) {
                        sessions.push(udp(self.catalog.routes.retired.subscribe(),self.status.meter.clone(),&self.capture, self.catalog.routes.clone(), flow, rx));
                    }
                }
                Some(flow) = sessions.next() => { queues.remove(&flow); }
                Some((index,cached))=writes.next()=>{
                    let mut entries=self.status.feeds.lock().unwrap();
                    let entry:&mut FeedStatus=&mut entries[index];
                    entry.cached=cached;
                    if let Some(refresh)=&mut entry.last_refresh {refresh.persisted=Some(cached); }
                    if cached { entry.persisted_revision=Some(entry.content_revision); }
                    entry.state="ready";
                    entry.refreshing=false;
                    if !cached {tracing::warn!(index,"subscription cache write failed");}
                }
                Some((index, result, previous, report)) = feeds.next(), if ready && reloads.is_empty() && writes.is_empty() && selections.is_empty() => {
                    let feed=&self.cfg.subscriptions[index];
                    let candidate_nodes=result.as_ref().ok().map(|c|c.nodes.len());
                    let (candidate,error)=match result { Ok(c)=>(Some(c),None), Err(e)=>(None,Some(e)) };
                    let mut view=DNS_VIEW.write().unwrap();
                    let previous_routes = self.catalog.routes.clone();
                    let mut accepted=candidate.filter(|c| self.catalog.update(&self.cfg,index,Ok(c.nodes.clone()),&c.profile).is_ok());
                    let mut delay=feed.interval_secs;
                    if let Some(candidate)=&mut accepted {
                        if feed.use_update_interval==Some(true){delay=candidate.source.metadata.suggested_interval(delay);}
                        failures[index]=0;
                        if !Arc::ptr_eq(&previous_routes, &self.catalog.routes) {
                            // The pending round owns the previous endpoints and admission policy.
                            probes.clear();
                            super::transport::clear_sessions();
                            self.status.publish(&self.catalog.routes);
                        }
                        {
                            let mut entries=self.status.feeds.lock().unwrap();
                            let dns_changed = entries[index].dns != candidate.dns;
                            // In-flight DNS queries may only fail when DNS data
                            // changed. Unrelated route/feed failures never
                            // invalidate them.
                            if dns_changed {
                                *view+=1;
                            }
                            if dns_changed || !Arc::ptr_eq(&previous_routes,&self.catalog.routes){
                                super::projection::invalidate();
                            }
                            entries[index].apply(candidate,false,"persisting");
                        }
                        drop(view);
                        let bytes=std::mem::take(&mut candidate.encoded);
                        let directory=self.directory.clone();
                        let subscription=feed.clone();
                        writes.push(async move {
                            let result=tokio::task::spawn_blocking(move ||subscription.persist(&directory,&bytes)).await;
                            (index,matches!(result,Ok(Ok(()))))
                        });
                    }else{
                        if let Some(old)=&previous {
                            if feed.use_update_interval==Some(true){delay=old.source.metadata.suggested_interval(delay);}
                        } else {delay=delay.min(1u64<<failures[index]);}
                        failures[index]=(failures[index]+1).min(8);
                        let mut entries=self.status.feeds.lock().unwrap();
                        entries[index].refresh_attempts+=1;
                        entries[index].last_refresh=Some(RefreshOutcome{
                            parsed_nodes:report.parsed,
                            rejected_nodes:report.rejected,
                            candidate_nodes,published:false,persisted:None});
                        entries[index].record_failure(error.as_deref());
                        entries[index].state=if entries[index].count==0{"failed"}else{"stale"};
                        entries[index].refreshing=false;
                        tracing::warn!(index,"proxy subscription refresh failed; retaining previous routes");
                    }
                    {
                        let entries = self.status.feeds.lock().unwrap();
                        feeds.push(refresh(index, feed.clone(), delay, entries[index].wake.clone(), accepted.filter(|_| !feed.provider_urls.is_empty() || !feed.node_provider_urls.is_empty()).map(|next| (next, false)).or_else(|| previous.map(|old| (old, true))), Some(self.status.clone())));
                    }
                }
            }
        }
    }
    fn retryable(&self, site: &str, error: &io::Error) -> RuntimeErrorClass {
        let class = runtime_error_class(error);
        if class == RuntimeErrorClass::Retryable {
            self.status
                .runtime_retryable_errors
                .fetch_add(1, Ordering::Relaxed);
            *self.status.last_runtime_error.lock().unwrap() = Some(format!("{site}: {error}"));
        }
        class
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    async fn serve_feed(listener: &TcpListener, code: &str, body: &str) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
        }
        let response = format!(
            "HTTP/1.1 {code}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }
    #[tokio::test]
    async fn subscription_loopback_provider_failure_keeps_snapshot() {
        for nodes in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let url = format!("http://{addr}/private-resource");
            let mut config = json!({"name":"sample","interval_secs":3600,"url":format!("http://{addr}/private-main")});
            let mut source = json!({"fetched_at":super::super::subscription::now(),"metadata":{}});
            let edge = "proxies: [{name: edge, type: http, server: 127.0.0.1, port: 3128}]";
            if nodes {
                config["node_provider_urls"] = json!([url]);
                source["body"] = json!(format!(
                    "proxy-providers:\n  pool: {{type: http, url: {url}, interval: 60}}"
                ));
                source["node_sources"] = json!({"pool":{"url":url,"body":edge,"fetched_at":1}});
            } else {
                config["provider_urls"] = json!([url]);
                source["body"] = json!(format!(
                    "{edge}\nrule-providers:\n  rules: {{type: http, url: {url}, interval: 60, behavior: domain, format: text}}"
                ));
                source["providers"] = json!({"rules":{"body":"example.test","fetched_at":1}});
            }
            let feed: Subscription = serde_json::from_value(config).unwrap();
            let old = feed
                .prepare(serde_json::from_value(source).unwrap())
                .unwrap();
            let id = old.content_id;
            let mut status = FeedStatus::pending(&feed);
            status.apply(&old, true, "stale");
            status.record_failure(Some("subscription HTTP status 429"));
            assert!(status.view()["last_http_status"] == 429);
            let (_, (_, result, previous, _)) =
                tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::join!(
                        serve_feed(&listener, "403 Forbidden", "private-error"),
                        refresh(0, feed, 3600, status.wake.clone(), Some((old, false)), None)
                    )
                })
                .await
                .unwrap();
            status.record_failure(Some(&result.err().expect("expected resource failure")));
            let view = status.view();
            assert!(view["last_error"] == "provider");
            assert!(view["last_http_status"].is_null());
            assert!(!view.to_string().contains("private-"));
            let retained = previous.unwrap();
            assert_eq!(retained.content_id, id);
            assert_eq!(retained.nodes.len(), 1);
        }
    }
    #[tokio::test]
    async fn subscription_loopback_rate_limit_then_recovery() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let feed: Subscription = serde_json::from_value(json!({
            "name":"sample","interval_secs":3600,
            "url":format!("http://{}/private-path",listener.local_addr().unwrap())
        }))
        .unwrap();
        let mut status = FeedStatus::pending(&feed);
        for (code, body) in [
            ("429 Too Many Requests", "private-error"),
            (
                "200 OK",
                "# private-content\nproxies: [{name: edge, type: http, server: 127.0.0.1, port: 3128}]",
            ),
        ] {
            let serve = serve_feed(&listener, code, body);
            let (_, (_, result, _, _)) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    serve,
                    refresh(0, feed.clone(), 0, status.wake.clone(), None, None)
                )
            })
            .await
            .unwrap();
            match result {
                Err(error) => status.record_failure(Some(&error)),
                Ok(candidate) => status.apply(&candidate, false, "persisting"),
            }
            let view = status.view();
            assert!(!view.to_string().contains("private-"));
            if code.starts_with("429") {
                assert!(view["last_error"] == "download");
                assert!(view["last_http_status"] == 429);
            } else {
                assert!(view["last_error"].is_null());
                assert!(view["last_http_status"].is_null());
                assert!(view["nodes"] == 1);
            }
        }
    }
    #[test]
    fn subscription_http_status_is_redacted_and_replaced() {
        let feed: Subscription = serde_json::from_value(json!({
            "name":"sample","interval_secs":3600,"url":"https://feed.invalid/"
        }))
        .unwrap();
        let mut status = FeedStatus::pending(&feed);
        for code in [429, 403] {
            status.record_failure(Some(&format!("subscription HTTP status {code}")));
            assert_eq!(status.view()["last_error"], "download");
            assert_eq!(status.view()["last_http_status"], code);
        }
        status.record_failure(Some("subscription DNS failed"));
        assert!(status.view()["last_http_status"].is_null());
        status.record_failure(Some("subscription HTTP status 403 secret"));
        assert!(status.view()["last_http_status"].is_null());
        assert!(!status.view().to_string().contains("secret"));
    }
    #[test]
    fn subscription_content_revision_ignores_fetch_time() {
        let feed:Subscription=serde_json::from_value(json!({"name":"sample","interval_secs":3600,"url":"https://private.invalid/feed","provider_urls":["https://private.invalid/rules"]})).unwrap();
        let mut status = FeedStatus::pending(&feed);
        let body = "proxies: [{name: edge, type: http, server: edge.invalid, port: 3128}]\nrule-providers:\n  rules: {type: http, behavior: domain, format: text, url: https://private.invalid/rules}";
        for (time, rule, rev) in [
            (1, "first.test", 1),
            (2, "first.test", 1),
            (3, "second.test", 2),
        ] {
            let source=serde_json::from_value(json!({"fetched_at":time,"metadata":{},"body":body,"providers":{"rules":{"body":rule,"fetched_at":time}}})).unwrap();
            let candidate = feed.prepare(source).unwrap();
            status.record_failure(Some("subscription HTTP status 429"));
            status.apply(
                &candidate,
                time == 1,
                if time == 1 { "stale" } else { "persisting" },
            );
            let view = status.view();
            assert!(view["last_http_status"].is_null());
            assert_eq!(view["content_revision"], rev);
            assert_eq!(view["persisted_revision"], 1);
            assert_eq!(view["refresh_attempts"], time - 1);
            if time == 1 {
                assert!(view["last_refresh"].is_null());
            } else {
                assert_eq!(view["last_refresh"]["published"], true);
                assert_eq!(view["last_refresh"]["candidate_nodes"], 1);
            }
            assert!(!view.to_string().contains(rule));
        }
    }
    #[test]
    fn unavailable_snapshot_survives_stale_status_and_clears() {
        clear_unavailable();
        *CURRENT.lock().unwrap() = Weak::new();
        let view = snapshot();
        assert_eq!(view["unavailable"], Value::Null);
        assert_eq!(view["running"], false);
        record_unavailable(UnavailableReason::StartFailed, "table 19536 unavailable");
        let view = snapshot();
        assert_eq!(
            view["unavailable"],
            json!({"reason": "start_failed", "error": "table 19536 unavailable"})
        );
        assert_eq!(view["running"], false);
        assert!(view.get("endpoint_cache").is_none());
        // A stale running status must not hide the recorded failure.
        let status = Arc::new(Status::default());
        *CURRENT.lock().unwrap() = Arc::downgrade(&status);
        assert_eq!(snapshot()["running"], false);
        clear_unavailable();
        let view = snapshot();
        assert_eq!(view["unavailable"], Value::Null);
        assert_eq!(view["running"], true);
        record_unavailable(UnavailableReason::RuntimeFailed, "route monitor failed");
        let view = snapshot();
        assert_eq!(
            view["unavailable"],
            json!({"reason": "runtime_failed", "error": "route monitor failed"})
        );
        assert_eq!(view["running"], false);
        assert_eq!(
            serde_json::to_value(UnavailableReason::StartFailed).unwrap(),
            "start_failed"
        );
        assert_eq!(UnavailableReason::RuntimeFailed.as_str(), "runtime_failed");
        clear_unavailable();
        *CURRENT.lock().unwrap() = Weak::new();
        assert_eq!(snapshot()["unavailable"], Value::Null);
    }
    #[test]
    fn runtime_errors_are_classified_and_packet_failures_back_off() {
        use io::ErrorKind;
        for kind in [
            ErrorKind::WouldBlock,
            ErrorKind::Other,
            ErrorKind::Interrupted,
        ] {
            assert_eq!(
                runtime_error_class(&io::Error::new(kind, "proxy route inspection failed: busy")),
                RuntimeErrorClass::Retryable
            );
        }
        for message in [
            "proxy route guard unavailable: incomplete or unowned routes (table 19635, priority 99)",
            "proxy route guard: -4 mark 0x4c50 overlaps an earlier routing rule at priority 70",
            "proxy route guard unavailable: malformed ownership record",
            "proxy guard identity unavailable: no free rule priority",
            "proxy LAN TCX attachment lost",
            "proxy LAN TCX query failed: EPERM",
            "unsafe proxy runtime directory",
            "unsafe proxy route lock",
        ] {
            assert_eq!(
                runtime_error_class(&io::Error::other(message)),
                RuntimeErrorClass::Fatal,
                "{message}"
            );
        }
        // Consecutive packet-level failures wait longer, then stay bounded.
        let delays: Vec<_> = (1..=9).map(|n| packet_backoff(n).as_millis()).collect();
        assert_eq!(delays, [50, 100, 200, 400, 800, 1600, 2000, 2000, 2000]);
        let mut gate = RetryGate::default();
        assert!(gate.ready());
        let error = io::Error::other("invalid peer");
        assert_eq!(gate.failed(&error), RuntimeErrorClass::Retryable);
        assert!(!gate.ready());
        gate.succeeded();
        assert!(gate.ready());
        let fatal = io::Error::other("proxy LAN TCX attachment lost");
        assert_eq!(gate.failed(&fatal), RuntimeErrorClass::Fatal);
        assert!(
            gate.ready(),
            "fatal errors are never hidden by a backoff gate"
        );
    }
    #[test]
    fn snapshot_exposes_unresolved_geo_guard_and_runtime_diagnostics() {
        clear_unavailable();
        let mut status = Status {
            unresolved: Arc::new(super::super::remote_rules::UnresolvedState::new(3)),
            ..Default::default()
        };
        status.unresolved.note();
        status.geo_error = Some("cannot open geo data".into());
        status.route_guard = json!({"table":19635,"priority":99,"mark":"0x4c50","protocol":196,"assigned":true,"recovered":false});
        status.runtime_retryable_errors.store(2, Ordering::Relaxed);
        *status.last_runtime_error.lock().unwrap() =
            Some("receive: truncated proxy datagram".into());
        status.runtime_issues =
            vec!["chain \"x\": requires 2 to 8 distinct local nodes (1 hop)".into()];
        let status = Arc::new(status);
        *CURRENT.lock().unwrap() = Arc::downgrade(&status);
        let view = snapshot();
        assert_eq!(view["unresolved_rules"], 3);
        assert_eq!(view["unresolved_fallbacks"], 1);
        assert_eq!(
            view["geo"],
            json!({"error":"cannot open geo data","available":false})
        );
        assert_eq!(view["route_guard"]["table"], 19635);
        assert_eq!(view["route_guard"]["priority"], 99);
        assert_eq!(view["route_guard"]["assigned"], true);
        assert_eq!(view["runtime_retryable_errors"], 2);
        assert_eq!(
            view["last_runtime_error"],
            "receive: truncated proxy datagram"
        );
        assert_eq!(
            view["runtime_issues"][0],
            "chain \"x\": requires 2 to 8 distinct local nodes (1 hop)"
        );
        *CURRENT.lock().unwrap() = Weak::new();
        // With no status the fields are still present and neutral.
        let idle = snapshot();
        assert_eq!(idle["unresolved_rules"], 0);
        assert_eq!(idle["unresolved_fallbacks"], 0);
        assert_eq!(idle["geo"], json!({"error":null,"available":true}));
        assert_eq!(idle["route_guard"], Value::Null);
        assert_eq!(idle["runtime_retryable_errors"], 0);
        assert_eq!(idle["last_runtime_error"], Value::Null);
        assert_eq!(idle["runtime_issues"], json!([]));
    }
    #[test]
    fn feed_refreshing_flag_is_exposed_and_cleared_by_publication() {
        let feed: Subscription = serde_json::from_value(json!({
            "name":"sample","interval_secs":3600,"url":"https://feed.invalid/"
        }))
        .unwrap();
        let mut status = FeedStatus::pending(&feed);
        assert_eq!(status.view()["state"], "pending");
        assert_eq!(status.view()["refreshing"], false);
        status.refreshing = true;
        assert_eq!(status.view()["refreshing"], true);
        status.record_failure(Some("subscription DNS failed"));
        status.refreshing = false;
        assert_eq!(status.view()["state"], "pending");
        assert_eq!(status.view()["refreshing"], false);
    }
    #[test]
    fn declared_dns_does_not_grant_policy() {
        let body = "proxies: [{name: edge, type: http, server: edge.invalid, port: 3128}]\ndns: {use-system-hosts: true, nameserver: [192.0.2.53], proxy-server-nameserver: [192.0.2.54]}";
        for (lan, node) in [(false, false), (false, true), (true, false)] {
            let mut feed:Subscription=serde_json::from_value(json!({"name":"sample","interval_secs":3600,"url":"https://private.invalid/feed","import_dns":lan})).unwrap();
            if node {
                feed.interface = Some("wan0".into());
                feed.node_resolvers.push("192.0.2.54:53".parse().unwrap());
            }
            let source =
                serde_json::from_value(json!({"fetched_at":1,"metadata":{},"body":body})).unwrap();
            let candidate = feed.prepare(source).unwrap();
            assert_eq!(candidate.dns.is_some(), lan);
            assert_eq!(candidate.nodes[0].resolver.is_some(), node);
            let mut status = FeedStatus::pending(&feed);
            status.apply(&candidate, false, "ready");
            let view = status.view();
            assert_eq!(view["dns_authorized"], lan);
            assert_eq!(view["node_dns_authorized"], node);
            assert_eq!(view["dns_declared"]["nameservers"], 1);
            assert_eq!(view["dns_declared"]["use_system_hosts"], true);
            assert!(!view.to_string().contains("192.0.2."));
            assert!(!view.to_string().contains("invalid"));
        }
    }
    fn config(default: Action) -> ProxyConfig {
        ProxyConfig {
            tcx_order: Default::default(),
            chains: vec![],
            deny_target: vec![],
            deny_endpoint: vec![],
            fake_ip_range: None,
            fake_ip_filter: Vec::new(),
            fake_ip_filter_mode: None,
            geoip: None,
            geosite: None,
            probe_http: vec![],
            probe_dns: vec![],
            borrow_dns_health: None,
            strict_affinity_secs: None,
            manage_subscriptions: None,
            subscription_store: None,
            nodes: vec![],
            groups: vec![],
            rules: vec![],
            subscriptions: vec![],
            default,
        }
    }
    #[test]
    fn manual_check_limits_and_cancellation() {
        let mut cfg = config(Action::Node("edge".into()));
        cfg.nodes.push(
            serde_json::from_value(
                json!({"name":"edge","protocol":"socks5","host":"192.0.2.1","port":1080}),
            )
            .unwrap(),
        );
        cfg.probe_http = vec![
            "192.0.2.2:80".parse().unwrap(),
            "192.0.2.3:80".parse().unwrap(),
        ];
        let catalog = Catalog::new(&cfg).unwrap();
        let checks = Checks::new(&cfg, &catalog.routes, false);
        assert!(checks.admit("unknown", "tcp").is_none());
        assert!(checks.admit("edge", "udp").is_none());
        assert!(checks.admit("edge", "other").is_none());
        let (_, target, rx) = checks.admit("edge", "tcp").unwrap();
        assert_eq!(target, cfg.probe_http[0]);
        checks.paused.send_replace(true);
        assert!(checks.admit("edge", "tcp").is_none());
        checks.paused.send_replace(false);
        assert!(rx.has_changed().unwrap());
        cfg.deny_target.push("192.0.2.2/32".into());
        assert!(
            Checks::new(&cfg, &Catalog::new(&cfg).unwrap().routes, false)
                .http
                .is_none()
        );
    }
    #[tokio::test]
    async fn explicit_node_respects_endpoint_denial_during_cooldown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = config(Action::Node("edge".into()));
        cfg.nodes.push(serde_json::from_value(json!({"name":"edge","protocol":"socks5","host":"127.0.0.1","port":listener.local_addr().unwrap().port()})).unwrap());
        let flow = (
            "192.0.2.1:2050".parse().unwrap(),
            "198.51.100.1:443".parse().unwrap(),
        );
        for denied in [false, true] {
            if denied {
                cfg.deny_endpoint.push("127.0.0.1/32".into());
            }
            let routes = Catalog::new(&cfg).unwrap().routes;
            routes
                .policy
                .health("edge", Network::Tcp, flow.1)
                .report(false);
            let attempt =
                routes.dial_current(Network::Tcp, flow, None, None, transport::connect_tcp);
            if denied {
                assert!(matches!(attempt.await, Err("endpoint_denied")));
                assert!(
                    timeout(Duration::from_millis(100), listener.accept())
                        .await
                        .is_err()
                );
            } else {
                let refuse = async {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut greeting = [0; 3];
                    socket.read_exact(&mut greeting).await.unwrap();
                    assert_eq!(greeting, [5, 1, 0]);
                    socket.write_all(&[5, 255]).await.unwrap();
                };
                let (result, ()) = timeout(Duration::from_secs(2), async {
                    tokio::join!(attempt, refuse)
                })
                .await
                .unwrap();
                assert!(matches!(result, Err("transport_failed")));
            }
        }
    }
    #[tokio::test]
    async fn denied_client_cannot_change_independent_probe_sample() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = config(Action::Reject);
        let dns = "127.0.0.1:53".parse().unwrap();
        cfg.probe_dns.push(dns);
        cfg.nodes.push(serde_json::from_value(json!({"name":"edge","protocol":"socks5","host":"127.0.0.1","port":server.local_addr().unwrap().port()})).unwrap());
        let routes = Catalog::new(&cfg).unwrap().routes;
        let status = Arc::new(Status::default());
        timeout(Duration::from_secs(3), async {
            let cursor = ProbeCursor::default();
            tokio::join!(
                probe_round(
                    &cursor,
                    routes.clone(),
                    vec![],
                    cfg.probe_dns,
                    status.clone()
                ),
                super::super::active::tests::dns_peer(&server, false, false)
            )
        })
        .await
        .unwrap();
        let sample = routes.policy.latency("edge", Network::Udp, dns).unwrap();
        let flow = ("192.0.2.1:3456".parse().unwrap(), dns);
        let result = routes
            .dial_current::<()>(Network::Udp, flow, None, None, async |_, _, _| {
                panic!("denied client dialed")
            })
            .await;
        assert!(matches!(result, Err("policy_denied")));
        assert_eq!(routes.policy.observations("edge", Network::Udp, dns), 1);
        assert_eq!(
            routes.policy.latency("edge", Network::Udp, dns),
            Some(sample)
        );
        assert_eq!(status.probe_success.load(Ordering::Relaxed), 1);
        assert_eq!(status.probe_failure.load(Ordering::Relaxed), 0);
    }
    #[tokio::test(start_paused = true)]
    async fn recent_decisions_are_bounded_and_generation_local() {
        let routes = Catalog::new(&config(Action::Direct)).unwrap().routes;
        let status = Status::default();
        status.publish(&routes);
        let flow = (
            "192.0.2.1:1234".parse().unwrap(),
            "192.0.2.2:443".parse().unwrap(),
        );
        for _ in 0..17 {
            assert!(
                routes
                    .dial_current::<()>(
                        Network::Tcp,
                        flow,
                        Some("private.test"),
                        None,
                        async |_, _, _| Err(io::Error::other("secret"))
                    )
                    .await
                    .is_err()
            );
        }
        let next = Catalog::new(&config(Action::Reject)).unwrap().routes;
        status.publish(&next);
        assert!(
            routes
                .dial_current(Network::Udp, flow, None, None, async |_, _, _| Ok(()))
                .await
                .is_ok()
        );
        let log = routes.decisions.lock().unwrap().clone();
        assert_eq!(log.len(), 16);
        let mut view = json!({});
        decision_snapshot(&routes.decisions, &mut view);
        assert_eq!(view["decisions_evicted"], 2);
        assert_eq!(view["recent_decisions"][15]["sequence"], 3);
        assert_eq!(
            json!(log[0]),
            json!({"sequence":18,"borrowed_dns_health":false,"domain_source":"none","reason":null,"network":"udp","action":"direct","result":"connected","attempts":1})
        );
        assert_eq!(
            json!(log[1]),
            json!({"sequence":17,"borrowed_dns_health":false,"domain_source":"sniff","reason":"direct_failed","network":"tcp","action":"direct","result":"failed","attempts":1})
        );
        assert!(
            next.dial_current(Network::Udp, flow, None, None, async |_, _, _| Ok(()))
                .await
                .is_err()
        );
        let current = status.decisions.lock().unwrap().clone();
        assert_eq!(
            json!(*current.lock().unwrap()),
            json!([{"sequence":1,"borrowed_dns_health":false,"domain_source":"none","reason":"policy_denied","network":"udp","action":"reject","result":"rejected","attempts":0}])
        );
    }
    #[tokio::test(start_paused = true)]
    async fn renewed_mapping_only_extends_new_plans() {
        let mut cfg = config(Action::Direct);
        cfg.fake_ip_range = Some("198.18.0.0/24".into());
        let routes = Catalog::new(&cfg).unwrap().routes;
        let client: SocketAddr = "192.0.2.1:1234".parse().unwrap();
        let allocate = |ttl| {
            routes
                .pool
                .as_ref()
                .unwrap()
                .allocate(client.ip(), "edge.test", "192.0.2.2".parse().unwrap(), ttl)
                .unwrap()
        };
        let fake = allocate(10);
        let flow = (client, SocketAddr::new(fake.into(), 443));
        let started = tokio::time::Instant::now();
        let shortened = routes
            .dial_current(Network::Tcp, flow, None, None, async |_, _, _| {
                assert_eq!(allocate(1), fake);
                sleep(Duration::from_secs(3)).await;
                Ok(())
            })
            .await;
        assert!(matches!(shortened, Err("invalid_mapping")));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(allocate(1), fake);
        let result = routes
            .dial_current(Network::Tcp, flow, None, None, async |_, _, _| {
                assert_eq!(allocate(10), fake);
                sleep(Duration::from_secs(2)).await;
                Ok(())
            })
            .await;
        assert!(matches!(result, Err("invalid_mapping")));
        assert!(
            routes
                .dial_current(Network::Tcp, flow, None, None, async |_, _, _| Ok(()))
                .await
                .is_ok()
        );
    }
    #[tokio::test(start_paused = true)]
    async fn fake_lease_bounds_pending_fallback() {
        for net in [Network::Tcp, Network::Udp] {
            for ttl in [1, 5] {
                let mut cfg = config(Action::Group("pool".into()));
                cfg.fake_ip_range = Some("198.18.0.0/24".into());
                for name in ["a", "b"] {
                    cfg.nodes.push(
                        serde_json::from_value(
                            json!({"name":name,"protocol":"socks5","host":"127.0.0.1","port":1080}),
                        )
                        .unwrap(),
                    );
                }
                cfg.groups.push(Group {
                    name: "pool".into(),
                    members: vec!["a".into(), "b".into()],
                    strategy: Strategy::Fallback,
                });
                let routes = Catalog::new(&cfg).unwrap().routes;
                let client: SocketAddr = "192.0.2.1:1234".parse().unwrap();
                let fake = routes
                    .pool
                    .as_ref()
                    .unwrap()
                    .allocate(client.ip(), "edge.test", "192.0.2.2".parse().unwrap(), ttl)
                    .unwrap();
                let calls = AtomicUsize::new(0);
                let result = routes
                    .dial_current(
                        net,
                        (client, SocketAddr::new(fake.into(), 443)),
                        None,
                        None,
                        async |_, _, _| {
                            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                                sleep(Duration::from_secs(2)).await;
                                Err(io::Error::other("failed"))
                            } else {
                                Ok(())
                            }
                        },
                    )
                    .await;
                if ttl == 1 {
                    assert_eq!(calls.load(Ordering::Relaxed), 1);
                    assert!(matches!(result, Err("invalid_mapping")));
                } else {
                    assert!(result.is_ok());
                    assert_eq!(calls.load(Ordering::Relaxed), 2);
                }
            }
        }
    }
    #[tokio::test]
    async fn stalled_proxy_never_falls_back_to_direct() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = config(Action::Node("edge".into()));
        cfg.nodes.push(serde_json::from_value(json!({"name":"edge","protocol":"socks5","host":"127.0.0.1","port":server.local_addr().unwrap().port()})).unwrap());
        let routes = Catalog::new(&cfg).unwrap().routes;
        let flow = (
            "192.0.2.1:3456".parse().unwrap(),
            target.local_addr().unwrap(),
        );
        let started = std::time::Instant::now();
        let handshake = async {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut greeting = [0; 3];
            socket.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 1, 0]);
            socket
        };
        let (result, _socket) = timeout(CONNECT + Duration::from_secs(2), async {
            tokio::join!(
                routes.dial_current(Network::Tcp, flow, None, None, transport::connect_tcp),
                handshake
            )
        })
        .await
        .unwrap();
        assert!(matches!(result, Err("transport_failed")));
        assert!(started.elapsed() >= CONNECT);
        assert!(
            timeout(Duration::from_millis(100), target.accept())
                .await
                .is_err()
        );
    }
    #[test]
    fn denied_routes_do_not_dial_or_record_failure() {
        let mut cfg = config(Action::Reject);
        cfg.nodes.push(
            serde_json::from_value(
                json!({"name":"edge","protocol":"socks5","host":"127.0.0.1","port":1080}),
            )
            .unwrap(),
        );
        let routes = Catalog::new(&cfg).unwrap().routes;
        let client = "192.0.2.1:2050".parse().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for network in [Network::Tcp, Network::Udp] {
            for dest in ["198.51.100.1:443", "[2001:db8::1]:53"] {
                let target = dest.parse().unwrap();
                let result = runtime.block_on(routes.dial_current::<()>(
                    network,
                    (client, target),
                    None,
                    None,
                    async |_, _, _| panic!("policy rejection dialed"),
                ));
                assert!(matches!(result, Err("policy_denied")));
                assert_eq!(routes.policy.observations("edge", network, target), 0);
            }
        }
    }
    #[test]
    fn strict_affinity_preserves_node_and_rejects_path_replacement() {
        let mut cfg = config(Action::Group("pool".into()));
        cfg.strict_affinity_secs = Some(60);
        for name in ["a", "b"] {
            cfg.nodes.push(serde_json::from_value(serde_json::json!({"name":name,"protocol":"socks5","host":"127.0.0.1","port":1080})).unwrap());
        }
        cfg.groups.push(Group {
            name: "pool".into(),
            members: vec!["a".into(), "b".into()],
            strategy: Strategy::RoundRobin,
        });
        let old = Catalog::new(&cfg).unwrap().routes;
        let addr = "192.0.2.3:80".parse().unwrap();
        let choose = |r: &Routes| r.route(Network::Tcp, addr, addr, None, None).0;
        let first = choose(&old);
        assert_eq!(first.len(), 1);
        assert_eq!(choose(&old), first);
        let mut changed = cfg.clone();
        for node in &mut changed.nodes {
            node.username = Some("user".into());
            node.password = Some("first".into());
        }
        let authenticated = Catalog::new(&changed).unwrap().routes;
        assert_eq!(choose(&authenticated).len(), 1);
        for node in &mut changed.nodes {
            node.password = Some("rotated".into());
        }
        let mut rotated = Catalog::new(&changed).unwrap().routes;
        Arc::get_mut(&mut rotated)
            .unwrap()
            .bindings
            .clone_from(&authenticated.bindings);
        assert!(choose(&rotated).is_empty());
        let mut changed = cfg.clone();
        for n in &mut changed.nodes {
            n.alternate_resolvers.push("192.0.2.53:53".parse().unwrap());
        }
        let mut alternate = Catalog::new(&changed).unwrap().routes;
        Arc::get_mut(&mut alternate)
            .unwrap()
            .bindings
            .clone_from(&old.bindings);
        assert!(choose(&alternate).is_empty());
        for n in &mut cfg.nodes {
            n.port += 1;
        }
        let mut new = Catalog::new(&cfg).unwrap().routes;
        Arc::get_mut(&mut new)
            .unwrap()
            .bindings
            .clone_from(&old.bindings);
        assert!(choose(&new).is_empty());
        assert_eq!(
            new.route(
                Network::Tcp,
                "192.0.2.4:80".parse().unwrap(),
                addr,
                None,
                None
            )
            .0
            .len(),
            1
        );
    }
    #[tokio::test(start_paused = true)]
    async fn udp_prefetch_is_bounded() {
        let (tx, mut rx) = mpsc::channel(4);
        let mut pending = Default::default();
        let start = tokio::time::Instant::now();
        tx.send(vec![1]).await.unwrap();
        assert_eq!(
            udp_domain(&[0], &mut rx, &mut pending, |_| Err(())).await,
            None
        );
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(rx.len(), 1);
        assert_eq!(
            udp_domain(&[0], &mut rx, &mut pending, |_| Ok(None)).await,
            None
        );
        assert_eq!(start.elapsed(), Duration::from_millis(40));
        assert_eq!(pending.pop_front(), Some(vec![1]));
        for i in 1..=4 {
            tx.send(vec![i]).await.unwrap();
        }
        udp_domain(&[0], &mut rx, &mut pending, |_| Ok(None)).await;
        assert_eq!(
            pending.into_iter().collect::<Vec<_>>(),
            [vec![1], vec![2], vec![3]]
        );
        assert_eq!(rx.len(), 1);
    }
    #[tokio::test(start_paused = true)]
    async fn retirement_interrupts_pending_sniff() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let start = tokio::time::Instant::now();
        let sniff = async {
            sleep(Duration::from_millis(750)).await;
            Some(String::from("unused.test"))
        };
        let retire = async {
            tokio::task::yield_now().await;
            tx.send_replace(true);
            tx.send_replace(false);
        };
        let (domain, _) = tokio::join!(sniff_until_retired(&rx, sniff), retire);
        assert!(domain.is_none());
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(rx.has_changed().unwrap());
    }
    #[tokio::test]
    async fn deny_before_dial() {
        // A policy denial must never run the transport.
        let mut cfg = config(Action::Direct);
        cfg.deny_target.push("192.0.2.0/24".into());
        let routes = Catalog::new(&cfg).unwrap().routes;
        let addr = "192.0.2.1:80".parse().unwrap();
        let meter = crate::proxy::meter::Meter::default();
        let result = routes
            .dial::<()>(
                routes.retired.subscribe(),
                Network::Tcp,
                (addr, addr),
                None,
                None,
                async |_, _, _| panic!("unexpected dial"),
            )
            .await;
        assert!(meter.dial_result("tcp", Ok(result)).is_none());
        assert_eq!(
            meter.last_dial_failure(),
            Some(serde_json::json!({"network":"tcp","reason":"target_denied"}))
        );
    }
    #[test]
    fn endpoint_constraints_cover_mapped_addresses() {
        // Check IPv4 and mapped IPv6 forms with the same prefix.
        let mut cfg = config(Action::Direct);
        cfg.deny_target.push("192.0.2.0/24".into());
        let routes = Catalog::new(&cfg).unwrap().routes;
        for dst in ["192.0.2.1:80", "[::ffff:192.0.2.1]:443"] {
            assert!(!routes.allowed(dst.parse().unwrap()));
        }
        assert!(routes.allowed("192.0.3.1:80".parse().unwrap()));
    }
    #[test]
    fn refresh_keeps_rotation_and_health_despite_name_collision() {
        let mut cfg = config(Action::Group("pool".into()));
        let node = |name: &str| Node {
            name: name.into(),
            protocol: transport::Protocol::Socks5,
            host: "127.0.0.1".into(),
            port: 8000,
            username: None,
            password: None,
            obfs_host: None,
            cipher: None,
            sni: None,
            tls: None,
            ws_host: None,
            ws_path: None,
            http_upgrade: None,
            grpc_service: None,
            alpn: vec![],
            vmess_masking: None,
            vmess_padding: None,
            account: None,
            hops: vec![],
            alternate_resolvers: vec![],
            endpoint_cache: Default::default(),
            denied: Default::default(),
            udp: None,
            tfo: None,
            mptcp: None,
            interface: None,
            resolver: None,
        };
        let first = "subscription-0-0";
        cfg.nodes = vec![node(first), node("second")];
        cfg.groups.push(Group {
            name: "pool".into(),
            members: vec![first.into(), "second".into()],
            strategy: Strategy::RoundRobin,
        });
        cfg.subscriptions.push(Subscription {
            name: "feed".into(),
            policy: None,
            allow_direct: None,
            enforce_account: None,
            allow_mptcp: None,
            use_update_interval: None,
            import_dns: None,
            provider_urls: Vec::new(),
            node_provider_urls: Vec::new(),
            node_resolvers: Vec::new(),
            url: "https://example.org/".into(),
            interval_secs: 3600,
            interface: None,
            resolver: None,
        });
        let mut catalog = Catalog::new(&cfg).unwrap();
        let addr = "127.0.0.1:8080".parse().unwrap();
        let route = |c: &Catalog, net| c.routes.policy.route(net, addr, addr, None);
        let old = catalog.routes.clone();
        assert_eq!(route(&catalog, Network::Tcp)[0], Action::Node(first.into()));
        old.policy.health(first, Network::Udp, addr).report(false);
        catalog
            .update(&cfg, 0, Ok(vec![node("0")]), &Profile::default())
            .unwrap();
        assert_eq!(catalog.routes.nodes.len(), 3);
        let second = Action::Node("second".into());
        assert_eq!(route(&catalog, Network::Tcp)[0], second);
        assert_eq!(route(&catalog, Network::Udp)[0], second);
        old.policy.health(first, Network::Udp, addr).report(true);
        // The degraded lookup already advanced the UDP cursor once.
        assert_eq!(route(&catalog, Network::Udp)[0], second);
        assert_eq!(route(&catalog, Network::Udp)[0], Action::Node(first.into()));
    }

    #[tokio::test(start_paused = true)]
    async fn first_reply_decides_health() {
        let mut cfg = config(Action::Group("pool".into()));
        for name in ["first", "second"] {
            cfg.nodes.push(Node {
                name: name.into(),
                protocol: transport::Protocol::Http,
                host: "127.0.0.1".into(),
                port: 80,
                username: None,
                password: None,
                obfs_host: None,
                cipher: None,
                sni: None,
                tls: None,
                ws_host: None,
                ws_path: None,
                http_upgrade: None,
                grpc_service: None,
                alpn: vec![],
                vmess_masking: None,
                vmess_padding: None,
                account: None,
                hops: vec![],
                alternate_resolvers: vec![],
                endpoint_cache: Default::default(),
                denied: Default::default(),
                udp: None,
                tfo: None,
                mptcp: None,
                interface: None,
                resolver: None,
            });
        }
        cfg.groups.push(Group {
            name: "pool".into(),
            members: vec!["first".into(), "second".into()],
            strategy: Strategy::Fallback,
        });
        let routes = Catalog::new(&cfg).unwrap().routes;
        let addr = "192.0.2.1:443".parse().unwrap();
        let preferred = || routes.policy.route(Network::Tcp, addr, addr, None)[0].clone();
        let health = routes.policy.health("first", Network::Tcp, addr);
        for write in [false, true] {
            let meter = std::sync::Arc::new(super::super::meter::Meter::default());
            let (_client, mut inbound) = tokio::io::duplex(32);
            let mut outbound = meter.wrap(super::super::active::tests::Withdrawn(write));
            let result = relay(&mut inbound, &mut outbound, b"query".to_vec(), &health).await;
            assert!(result.as_ref().is_err_and(super::super::egress::withdrawn));
            outbound.finish(result);
            drop(outbound);
            assert_eq!(preferred(), Action::Node("first".into()));
            assert_eq!(meter.last_tcp().unwrap()["reason"], "source_withdrawn");
        }
        {
            let (mut client, mut inbound) = tokio::io::duplex(32);
            let (mut outbound, mut server) = tokio::io::duplex(1);
            outbound.write_all(b"X").await.unwrap();
            let transfer = relay(&mut inbound, &mut outbound, b"ab".to_vec(), &health);
            let peer = async {
                client.shutdown().await.unwrap();
                sleep(FIRST_REPLY + Duration::from_secs(1)).await;
                assert_eq!(preferred(), Action::Node("first".into()));
                assert_eq!(server.read_u8().await.unwrap(), b'X');
                sleep(FIRST_REPLY + Duration::from_secs(1)).await;
                assert_eq!(preferred(), Action::Node("second".into()));
                let mut data = Vec::new();
                server.read_to_end(&mut data).await.unwrap();
                assert_eq!(data, b"ab");
                server.write_all(b"Y").await.unwrap();
                server.shutdown().await.unwrap();
            };
            let (result, _) = tokio::join!(transfer, peer);
            result.unwrap();
        }
        {
            let (mut client, mut inbound) = tokio::io::duplex(32);
            let (mut outbound, mut server) = tokio::io::duplex(32);
            let transfer = relay(&mut inbound, &mut outbound, b"a".to_vec(), &health);
            let peer = async {
                assert_eq!(server.read_u8().await.unwrap(), b'a');
                server.shutdown().await.unwrap();
                assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
                assert_eq!(preferred(), Action::Node("second".into()));
                client.write_all(b"tail").await.unwrap();
                client.shutdown().await.unwrap();
                let mut tail = Vec::new();
                server.read_to_end(&mut tail).await.unwrap();
                assert_eq!(tail, b"tail");
            };
            let (result, _) = tokio::time::timeout(Duration::from_secs(1), async {
                tokio::join!(transfer, peer)
            })
            .await
            .unwrap();
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        }
        for outcome in ["eof", "reply", "timeout"] {
            let (mut client, mut inbound) = tokio::io::duplex(32);
            let (mut outbound, mut server) = tokio::io::duplex(32);
            let transfer = relay(&mut inbound, &mut outbound, b"once".to_vec(), &health);
            let peer = async {
                client.shutdown().await.unwrap();
                let mut request = vec![];
                server.read_to_end(&mut request).await.unwrap();
                assert_eq!(request, b"once");
                if outcome == "reply" {
                    assert_eq!(preferred(), Action::Node("second".into()));
                    server.write_all(b"ok").await.unwrap();
                } else if outcome == "timeout" {
                    sleep(FIRST_REPLY + Duration::from_secs(1)).await;
                    assert_eq!(preferred(), Action::Node("second".into()));
                    server.write_all(b"late").await.unwrap();
                }
                server.shutdown().await.unwrap();
            };
            let (result, _) = tokio::join!(transfer, peer);
            if outcome != "eof" {
                result.unwrap();
                assert_eq!(preferred(), Action::Node("first".into()));
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
                assert_eq!(preferred(), Action::Node("second".into()));
            }
        }
    }
    #[test]
    fn remote_rules_change_without_node_churn() {
        let mut cfg = config(Action::Group("feed".into()));
        cfg.subscriptions.push(serde_json::from_value(json!({"name":"feed","url":"https://example.org/","interval_secs":60,"policy":"rules"})).unwrap());
        let node: Node = serde_json::from_value(
            json!({"name":"a","host":"127.0.0.1","port":1080,"protocol":"socks5"}),
        )
        .unwrap();
        let mut catalog = Catalog::new(&cfg).unwrap();
        let addr = "127.0.0.1:443".parse().unwrap();
        let route = |c: &Catalog| c.routes.route(Network::Tcp, addr, addr, None, None).0;
        let apply = |c: &mut Catalog, action: &str| {
            let profile=Profile::parse(format!("proxy-groups: [{{name: edge, type: select, proxies: [a]}}]\nrules: ['MATCH,{action}']").as_bytes()).unwrap();
            c.update(&cfg, 0, Ok(vec![node.clone()]), &profile)
        };
        apply(&mut catalog, "edge").unwrap();
        assert_eq!(
            route(&catalog),
            vec![Action::Node("subscription-0-a".into())]
        );
        assert!(apply(&mut catalog, "unknown").is_err());
        assert_eq!(
            route(&catalog),
            vec![Action::Node("subscription-0-a".into())]
        );
        apply(&mut catalog, "DIRECT").unwrap();
        assert_eq!(route(&catalog), vec![Action::Reject]);
    }
    #[test]
    fn unresolved_remote_rules_fall_back_to_the_local_default() {
        let mut cfg = config(Action::Node("local".into()));
        cfg.nodes.push(
            serde_json::from_value(
                json!({"name":"local","host":"127.0.0.1","port":1080,"protocol":"socks5"}),
            )
            .unwrap(),
        );
        cfg.subscriptions.push(
            serde_json::from_value(json!({
                "name":"feed","url":"https://example.org/","interval_secs":60,"policy":"rules"
            }))
            .unwrap(),
        );
        cfg.rules.push(policy::Rule {
            action: Action::Group("feed".into()),
            ..Default::default()
        });
        let node: Node = serde_json::from_value(
            json!({"name":"a","host":"127.0.0.1","port":1081,"protocol":"socks5"}),
        )
        .unwrap();
        let mut catalog = Catalog::new(&cfg).unwrap();
        let addr = "127.0.0.1:443".parse().unwrap();
        let route = |c: &Catalog| c.routes.route(Network::Tcp, addr, addr, None, None).0;
        // A process rule cannot be evaluated for LAN clients. With no later
        // match it must not turn into an implicit REJECT; the caller falls back
        // to its local default and counts the unresolved fallback.
        let profile = Profile::parse(
            b"proxy-groups: [{name: edge, type: select, proxies: [a]}]\nrules: ['PROCESS-NAME,secret,REJECT']",
        )
        .unwrap();
        catalog
            .update(&cfg, 0, Ok(vec![node.clone()]), &profile)
            .unwrap();
        assert_eq!(catalog.routes.unresolved.rules, 1);
        assert_eq!(catalog.routes.unresolved.fallbacks(), 0);
        assert_eq!(route(&catalog), vec![Action::Node("local".into())]);
        assert_eq!(catalog.routes.unresolved.fallbacks(), 1);
        // An explicitly matched REJECT stays a rejection.
        let profile = Profile::parse(
            b"proxy-groups: [{name: edge, type: select, proxies: [a]}]\nrules: ['DOMAIN,blocked.test,REJECT']",
        )
        .unwrap();
        catalog.update(&cfg, 0, Ok(vec![node]), &profile).unwrap();
        assert_eq!(catalog.routes.unresolved.rules, 0);
        let blocked = addr;
        assert_eq!(
            catalog
                .routes
                .route(Network::Tcp, addr, blocked, Some("blocked.test"), None)
                .0,
            vec![Action::Reject]
        );
        assert_eq!(
            catalog.routes.route(Network::Tcp, addr, addr, None, None).0,
            vec![Action::Node("local".into())]
        );
    }
    #[tokio::test]
    async fn selected_member_cannot_bypass_endpoint_denial() {
        let allowed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let blocked = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let mut cfg = config(Action::Group("feed".into()));
        cfg.subscriptions.push(serde_json::from_value(json!({"name":"feed","url":"https://example.invalid/","interval_secs":60,"policy":"group:edge"})).unwrap());
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("network.toml");
        let body = format!(
            "proxies:\n  - {{name: allowed, type: socks5, server: 127.0.0.1, port: {}}}\n  - {{name: blocked, type: socks5, server: 127.0.0.2, port: {}}}\nproxy-groups: [{{name: edge, type: select, proxies: [allowed, blocked]}}]",
            allowed.local_addr().unwrap().port(),
            blocked.local_addr().unwrap().port()
        );
        let bytes = serde_json::to_vec(&json!({"fetched_at":1,"body":body,"metadata":{}})).unwrap();
        cfg.subscriptions[0]
            .persist(&state.with_added_extension("subscriptions"), &bytes)
            .unwrap();
        let (tx, _rx) = mpsc::channel(1);
        let (_, status) = Runtime::prepare(&cfg, &state, tx.clone(), 1, false, None).unwrap();
        select(
            &status,
            Selection {
                name: "feed".into(),
                group: "edge".into(),
                member: Some("blocked".into()),
                expected: status.revision.load(Ordering::Relaxed),
            },
        )
        .unwrap();
        drop(status);
        cfg.deny_endpoint.push("127.0.0.2/32".into());
        let (catalog, _) = Runtime::prepare(&cfg, &state, tx, 2, false, None).unwrap();
        let routes = catalog.routes;
        let flow = (
            "192.0.2.1:2050".parse().unwrap(),
            "198.51.100.1:443".parse().unwrap(),
        );
        let name = "subscription-0-blocked";
        routes
            .policy
            .health(name, Network::Tcp, flow.1)
            .report(false);
        assert_eq!(
            routes.route(Network::Tcp, flow.0, flow.1, None, None).0,
            [Action::Node(name.into())]
        );
        let attempt = routes.dial_current(Network::Tcp, flow, None, None, transport::connect_tcp);
        assert!(matches!(attempt.await, Err("endpoint_denied")));
        assert!(
            timeout(Duration::from_millis(100), async {
                tokio::select! { _=allowed.accept()=>{}, _=blocked.accept()=>{} }
            })
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn dns_silence_requires_distinct_endpoints_and_no_success() {
        use super::super::active::tests::dns_response;
        for alias in [true, false] {
            let mut cfg = config(Action::Group("pool".into()));
            let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let c = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let second = if alias { &a } else { &b };
            let mut members = vec![];
            for (name, server) in [("a", &a), ("b", second), ("c", &c)] {
                if alias && name == "c" {
                    continue;
                }
                cfg.nodes.push(serde_json::from_value(json!({"name":name,"protocol":"socks5","host":"127.0.0.1","port":server.local_addr().unwrap().port()})).unwrap());
                members.push(name.into());
            }
            cfg.groups.push(Group {
                name: "pool".into(),
                members,
                strategy: Strategy::Fallback,
            });
            let routes = Catalog::new(&cfg).unwrap().routes;
            let status = Arc::new(Status::default());
            let dns = "127.0.0.1:53".parse().unwrap();
            timeout(Duration::from_secs(9), async {
                let cursor = ProbeCursor::default();
                tokio::join!(
                    probe_round(&cursor, routes.clone(), vec![], vec![dns], status.clone()),
                    dns_response(&a, None),
                    dns_response(second, None),
                    async {
                        if !alias {
                            dns_response(&c, Some((false, false))).await;
                        }
                    }
                )
            })
            .await
            .unwrap();
            assert_eq!(status.probe_failure.load(Ordering::Relaxed), 2);
            let choices = routes.policy.route(Network::Udp, dns, dns, None);
            if alias {
                // Fully cooled pool: bounded recovery attempt instead of Reject.
                let mut names: Vec<_> = choices
                    .iter()
                    .map(|a| match a {
                        Action::Node(n) => n.as_str(),
                        _ => panic!("unexpected action"),
                    })
                    .collect();
                names.sort();
                assert_eq!(names, ["a", "b"]);
            } else {
                assert_eq!(
                    choices,
                    [
                        Action::Node("c".into()),
                        Action::Node("a".into()),
                        Action::Node("b".into())
                    ]
                );
            }
        }
    }
    #[tokio::test]
    async fn shared_dns_servfail_counts_without_disabling_the_pool() {
        use super::super::active::tests::dns_peer;
        let mut cfg = config(Action::Group("pool".into()));
        let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (name, server) in [("a", &a), ("b", &b)] {
            cfg.nodes.push(serde_json::from_value(json!({"name":name,"protocol":"socks5","host":"127.0.0.1","port":server.local_addr().unwrap().port()})).unwrap());
        }
        cfg.groups.push(Group {
            name: "pool".into(),
            members: vec!["a".into(), "b".into()],
            strategy: Strategy::Fallback,
        });
        let routes = Catalog::new(&cfg).unwrap().routes;
        let status = Arc::new(Status::default());
        let dns = "127.0.0.1:53".parse().unwrap();
        timeout(Duration::from_secs(3), async {
            let cursor = ProbeCursor::default();
            tokio::join!(
                probe_round(&cursor, routes.clone(), vec![], vec![dns], status.clone()),
                dns_peer(&a, false, true),
                dns_peer(&b, false, true)
            )
        })
        .await
        .unwrap();
        assert_eq!(status.probe_failure.load(Ordering::Relaxed), 2);
        assert_eq!(
            routes.policy.route(Network::Udp, dns, dns, None),
            [Action::Node("a".into()), Action::Node("b".into())]
        );
    }
    fn subscription_fixture() -> (ProxyConfig, Node) {
        let mut cfg = config(Action::Group("feed".into()));
        cfg.subscriptions.push(Subscription {
            name: "feed".into(),
            policy: None,
            allow_direct: None,
            enforce_account: None,
            allow_mptcp: None,
            use_update_interval: None,
            import_dns: None,
            provider_urls: Vec::new(),
            node_provider_urls: Vec::new(),
            node_resolvers: Vec::new(),
            url: "https://example.org/".into(),
            interval_secs: 3600,
            interface: None,
            resolver: None,
        });
        let node = Node {
            name: "one".into(),
            protocol: transport::Protocol::Socks5,
            host: "127.0.0.1".into(),
            port: 8000,
            username: None,
            password: None,
            obfs_host: None,
            cipher: None,
            sni: None,
            tls: None,
            ws_host: None,
            ws_path: None,
            http_upgrade: None,
            grpc_service: None,
            alpn: vec![],
            vmess_masking: None,
            vmess_padding: None,
            account: None,
            hops: vec![],
            alternate_resolvers: vec![],
            endpoint_cache: Default::default(),
            denied: Default::default(),
            udp: None,
            tfo: None,
            mptcp: None,
            interface: None,
            resolver: None,
        };
        (cfg, node)
    }
    #[test]
    fn subscription_dns_sample_follows_dial_identity_not_position_or_usage() {
        let (mut cfg, mut one) = subscription_fixture();
        cfg.borrow_dns_health = Some(true);
        one.username = Some("user".into());
        one.password = Some("initial".into());
        let mut two = one.clone();
        two.name = "two".into();
        two.port += 1;
        let addr = "192.0.2.1:9000".parse().unwrap();
        let dns = "192.0.2.1:53".parse().unwrap();
        let name = "subscription-0-one";
        let group = Action::Group("feed".into());
        let route = |c: &Catalog| c.routes.policy.expand(&group, Network::Udp, addr);
        let borrowed = (vec![Action::Node(name.into())], true);
        let publish =
            |c: &mut Catalog, nodes| c.update(&cfg, 0, Ok(nodes), &Profile::default()).unwrap();
        for rotate_password in [false, true] {
            let mut catalog = Catalog::new(&cfg).unwrap();
            publish(&mut catalog, vec![one.clone(), two.clone()]);
            let old = catalog.routes.clone();
            for key in [name, "subscription-0-two"] {
                old.policy.health(key, Network::Udp, addr).report(false);
            }
            old.policy
                .probe_health(name, Network::Udp, dns)
                .record(true, Some(Duration::from_millis(5)));
            assert_eq!(route(&catalog), borrowed);
            let mut changed = one.clone();
            changed.account = Some(Arc::new(
                serde_json::from_str(r#"{"used_bytes":42}"#).unwrap(),
            ));
            publish(&mut catalog, vec![two.clone(), changed.clone()]);
            assert!(!Arc::ptr_eq(&old, &catalog.routes));
            assert_eq!(route(&catalog), borrowed);
            let pending = catalog.routes.policy.probe_health(name, Network::Udp, dns);
            if rotate_password {
                changed.password = Some("rotated".into());
            } else {
                changed.port += 2;
            }
            publish(&mut catalog, vec![two.clone(), changed]);
            let (actions, used_sample) = route(&catalog);
            assert!(!used_sample);
            assert_eq!(actions[0], Action::Node(name.into()));
            catalog
                .routes
                .policy
                .health(name, Network::Udp, addr)
                .report(false);
            // Both candidates are cooling; no borrowed DNS sample remains, so
            // the pool makes its bounded recovery attempt instead of Reject.
            let (actions, borrowed) = route(&catalog);
            assert!(!borrowed);
            assert_eq!(actions.len(), 2);
            assert!(actions.iter().all(|a| matches!(a, Action::Node(_))));
            pending.record(true, Some(Duration::from_millis(1)));
            let (actions, borrowed) = route(&catalog);
            assert!(!borrowed);
            assert_eq!(actions.len(), 2);
            assert_eq!(
                catalog
                    .routes
                    .policy
                    .borrowed_dns_routes
                    .load(Ordering::Relaxed),
                2
            );
        }
    }
    #[tokio::test]
    async fn subscription_swap_keeps_only_established_socks_stream() {
        async fn open(routes: Arc<Routes>, exit: &TcpListener) -> (TcpStream, TcpStream) {
            let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = TcpStream::connect(ingress.local_addr().unwrap())
                .await
                .unwrap();
            let (socket, source) = ingress.accept().await.unwrap();
            tokio::spawn(tcp(
                routes.retired.subscribe(),
                Default::default(),
                routes,
                socket,
                (source, "192.0.2.1:80".parse().unwrap()),
            ));
            client.write_all(b"a").await.unwrap();
            let (mut peer, _) = exit.accept().await.unwrap();
            let mut hello = [0; 3];
            peer.read_exact(&mut hello).await.unwrap();
            assert_eq!(hello, [5, 1, 0]);
            peer.write_all(&[5, 0]).await.unwrap();
            let mut request = [0; 10];
            peer.read_exact(&mut request).await.unwrap();
            assert_eq!(request, [5, 1, 0, 1, 192, 0, 2, 1, 0, 80]);
            peer.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 1, 1])
                .await
                .unwrap();
            assert_eq!(peer.read_u8().await.unwrap(), b'a');
            (client, peer)
        }
        timeout(Duration::from_secs(5), async {
            let (cfg, mut node) = subscription_fixture();
            let mut catalog = Catalog::new(&cfg).unwrap();
            let a = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let b = TcpListener::bind("127.0.0.1:0").await.unwrap();
            node.port = a.local_addr().unwrap().port();
            catalog
                .update(&cfg, 0, Ok(vec![node.clone()]), &Profile::default())
                .unwrap();
            let retired = Arc::downgrade(&catalog.routes);
            let (mut old, mut first) = open(catalog.routes.clone(), &a).await;
            node.port = b.local_addr().unwrap().port();
            catalog
                .update(&cfg, 0, Ok(vec![node]), &Profile::default())
                .unwrap();
            assert!(retired.upgrade().is_none());
            let (mut new, mut second) = open(catalog.routes.clone(), &b).await;
            old.write_all(b"x").await.unwrap();
            assert_eq!(first.read_u8().await.unwrap(), b'x');
            first.write_all(b"y").await.unwrap();
            assert_eq!(old.read_u8().await.unwrap(), b'y');
            old.shutdown().await.unwrap();
            assert_eq!(first.read(&mut [0]).await.unwrap(), 0);
            second.write_all(b"z").await.unwrap();
            assert_eq!(new.read_u8().await.unwrap(), b'z');
        })
        .await
        .unwrap();
    }
    #[test]
    fn unused_candidates_release_metadata_without_retiring_routes() {
        let (mut cfg, mut node) = subscription_fixture();
        let mut catalog = Catalog::new(&cfg).unwrap();
        node.account = Some(Default::default());
        catalog
            .update(&cfg, 0, Ok(vec![node.clone()]), &Profile::default())
            .unwrap();
        let live = catalog.routes.clone();
        for invalid in [false, true] {
            let mut candidate = node.clone();
            candidate.account = Some(Default::default());
            let weak = Arc::downgrade(candidate.account.as_ref().unwrap());
            if invalid {
                candidate.port += 1;
                cfg.deny_target.push("invalid-prefix".into());
            }
            let result = catalog.update(&cfg, 0, Ok(vec![candidate]), &Profile::default());
            assert_eq!(result.is_err(), invalid);
            assert!(weak.upgrade().is_none());
            assert!(Arc::ptr_eq(&live, &catalog.routes));
            assert!(!*live.retired.borrow());
        }
    }
    #[test]
    fn failed_refresh_preserves_last_routes() {
        let (cfg, node) = subscription_fixture();
        let mut catalog = Catalog::new(&cfg).unwrap();
        let addr = "127.0.0.1:8080".parse().unwrap();
        let route = |c: &Catalog| c.routes.policy.route(Network::Tcp, addr, addr, None);
        assert_eq!(route(&catalog), vec![Action::Reject]);
        catalog
            .update(&cfg, 0, Ok(vec![node]), &Profile::default())
            .unwrap();
        let before = catalog.routes.clone();
        assert!(
            catalog
                .update(&cfg, 0, Err("offline".into()), &Profile::default())
                .is_err()
        );
        assert!(Arc::ptr_eq(&before, &catalog.routes));
        let [Action::Node(name)] = &route(&catalog)[..] else {
            panic!()
        };
        let elapsed = Duration::from_millis(14);
        before
            .policy
            .health(name, Network::Tcp, addr)
            .record(true, Some(elapsed));
        let mut changed = catalog.feeds[0][0].clone();
        changed.account = Some(Default::default());
        catalog
            .update(&cfg, 0, Ok(vec![changed.clone()]), &Profile::default())
            .unwrap();
        assert_eq!(
            catalog.routes.policy.latency(name, Network::Tcp, addr),
            Some(elapsed)
        );
        let pending = catalog.routes.policy.health(name, Network::Tcp, addr);
        changed.password = Some("rotated".into());
        changed.username = Some("user".into());
        catalog
            .update(&cfg, 0, Ok(vec![changed]), &Profile::default())
            .unwrap();
        pending.record(true, Some(elapsed));
        assert_eq!(
            catalog.routes.policy.latency(name, Network::Tcp, addr),
            None
        );
    }
    #[tokio::test]
    async fn relay_preserves_half_close_and_response() {
        timeout(Duration::from_secs(3), async {
            let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let dest = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut client = TcpStream::connect(ingress.local_addr().unwrap())
                .await
                .unwrap();
            let (socket, source) = ingress.accept().await.unwrap();
            let mut cfg = config(Action::Reject);
            cfg.rules.push(policy::Rule {
                domain: Some("example.org".into()),
                action: Action::Direct,
                ..Default::default()
            });
            let routes = Catalog::new(&cfg).unwrap().routes;
            let old_routes = Arc::downgrade(&routes);
            let relay = tcp(
                routes.retired.subscribe(),
                Default::default(),
                routes,
                socket,
                (source, dest.local_addr().unwrap()),
            );
            let request = async {
                client.write_all(b"GET / HTTP/1.1\r\nHo").await.unwrap();
                sleep(Duration::from_millis(10)).await;
                client.write_all(b"st: example.org\r\n\r\n").await.unwrap();
                client.shutdown().await.unwrap();
                let mut response = vec![];
                client.read_to_end(&mut response).await.unwrap();
                assert_eq!(response, b"world")
            };
            let reply = async {
                let (mut peer, _) = dest.accept().await.unwrap();
                let mut request = vec![];
                peer.read_to_end(&mut request).await.unwrap();
                assert_eq!(request, b"GET / HTTP/1.1\r\nHost: example.org\r\n\r\n");
                assert!(old_routes.upgrade().is_none(), "relay retained routes");
                peer.write_all(b"world").await.unwrap();
            };
            tokio::join!(relay, request, reply);
        })
        .await
        .unwrap();
    }
}
