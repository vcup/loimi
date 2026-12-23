//! LAN authoritative DNS, caching and forwarding.
//!
//! The forwarder preserves the client transaction ID and question. Every
//! upstream response is checked against its corresponding request:
//!
//! * the message must be a response (`QR=1`) with the same transaction ID;
//! * it must contain exactly one question, matching name, type and class;
//! * a truncated (`TC=1`) UDP answer triggers a TCP retry of the same query.
//!
//! Names are compared as **label sequences of arbitrary octets**, never as text.
//! RFC 1035 §3.1 defines a label as an octet string ("labels can contain any 8
//! bit values") and RFC 2181 §11 repeats the comparison rule: A–Z fold to a–z,
//! and "Non-alphabetic codes must match exactly". Decoding to `str` would reject
//! legal names (an underscore, a raw `0xff` octet), and joining labels with a
//! separator would let `a.b` collide with a single label `a.b` — a comparison
//! that can be made to accept the wrong answer is a poisoning surface.
//!
//! Failure policy follows RFC 1035 §6.4.1: "all name servers must be at least
//! able to return the error response". A query whose question can be located is
//! answered with `FORMERR` (rcode 1) when the rest of it cannot be interpreted,
//! and with `NOTIMP` (rcode 4) when its OPCODE is not `QUERY` (§4.1.1). Only a
//! frame that carries no transaction to answer — shorter than a header, or a
//! response arriving on the query path — is dropped.
//!
//! A locally synthesised error echoes an `OPT` record when the client sent one
//! (RFC 6891 §6.1.1: "If an OPT record is present in a received request,
//! compliant responders MUST include an OPT record in their respective
//! responses") and echoes the client's `CD` bit, whose semantics a transparent
//! forwarder must not silently change (RFC 4035 §3.2.2).
//!
//! Only locally validated data can set AD, and only when the client signals
//! DO or AD. CD requests bypass validation and never use the cache.

mod cache;
pub(crate) mod dot;
mod fake;
#[cfg(test)]
mod fallback_tests;
mod privacy;
mod response;
pub(crate) mod routes;
mod validator;
pub(crate) use validator::Validator;

pub(crate) fn load_validator(config: &Config) -> Result<Option<Validator>, Error> {
    config
        .dns
        .dnssec_trust_anchor
        .as_deref()
        .map(Validator::load)
        .transpose()
        .map_err(|err| Error::new("config_dns_anchor", err.to_string()))
}
pub(crate) mod zone;

use crate::{Error, config::Config, lan::plan::LanPlan};
use serde::Serialize;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const HEADER_LEN: usize = 12;
const MAX_UDP_RESPONSE: usize = 65_535;

/// RFC 1035 §4.1.1 response codes this forwarder can produce locally.
pub const RCODE_FORMERR: u8 = 1;
pub const RCODE_SERVFAIL: u8 = 2;
pub const RCODE_NOTIMP: u8 = 4;
/// RFC 6891 §9: BADVERS is the one extended rcode (16) whose upper 8 bits live in
/// the OPT TTL rather than in the header.
pub const RCODE_BADVERS: u8 = 16;

/// Encoded length of an `OPT` pseudo-RR with no options: owner name, TYPE,
/// CLASS, TTL and RDLEN (RFC 6891 §6.1.2).
const OPT_RECORD_LEN: usize = 11;
const OPT_TYPE: u16 = 41;

/// The largest UDP payload this responder advertises and emits.
///
/// RFC 6891 §6.2.5 is explicit that the architectural limit is a poor choice
/// ("it is not recommended to advertise an architectural limit as a maximum UDP
/// payload size") and names 4096 octets as "a good compromise". A response above
/// the client's advertised limit — or above this one — is truncated with `TC=1`
/// so the client retries over TCP instead of receiving a payload whose RR lengths
/// no longer add up (RFC 1035 §4.2.1, RFC 6891 §6.2.3).
const RESPONDER_MAX_UDP_PAYLOAD: usize = 4_096;

/// One forwarded exchange result.
#[derive(Debug, Clone)]
pub struct DnsOutcome {
    /// `authoritative`, `cached`, `refused`, `forwarded`, `servfail`, `formerr`, `notimp`, or `badvers`.
    pub outcome: &'static str,
    pub upstream: Option<SocketAddr>,
    pub elapsed_ms: u64,
    pub reply: Vec<u8>,
}

/// Which transport a query arrived on.
///
/// It is part of the contract, not a detail: the EDNS(0) payload size limits a
/// *UDP* response only (RFC 6891 §6.2.3), so a TCP answer must never be cut to the
/// 512 octets of RFC 1035 §4.2.1. A seam that does not carry the transport would
/// silently truncate every TCP answer from a non-EDNS client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsTransport {
    Udp,
    Tcp,
}

/// Wire-level seam used by the runtime.
///
/// `handle_query` answers every frame that carries a transaction and returns
/// `Err` only for a frame with none (see the module docs). The runtime therefore
/// drops exactly what this seam refuses, and a client never times out on a query
/// the server could have answered.
pub trait DnsHandler: Send + Sync {
    /// Write an authorized AXFR as framed TCP messages. Otherwise use handle_query.
    fn transfer(
        &self,
        _peer: std::net::IpAddr,
        _query: &[u8],
        _out: &mut dyn Write,
    ) -> std::io::Result<bool> {
        Ok(false)
    }

    fn handle_query_from(
        &self,
        _peer: std::net::IpAddr,
        transport: DnsTransport,
        query: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.handle_query(transport, query)
    }

    /// Returns the datagram or TCP-stream payload to send back to the client.
    fn handle_query(&self, transport: DnsTransport, query: &[u8]) -> Result<Vec<u8>, Error>;
}

/// Readable counters for status surfaces.
///
/// `rejected` counts client frames this forwarder refused to forward. That includes
/// both frames it answered locally with `FORMERR`/`NOTIMP` (RFC 1035 §4.1.1) and
/// frames it had to drop because they carried no transaction to answer. Which of
/// the two happened for a given frame is on [`DnsOutcome::outcome`].
///
/// The three trailing fields count degradations where the query stayed on the
/// local path instead of failing: an imported policy could not be evaluated
/// (`remote_policy_unresolved`), selected only locally unauthorized nameservers
/// (`remote_policy_unauthorized`), or a restricted zone view shadowed the name
/// for a client it does not serve (`zone_view_fallback`). They are additive;
/// existing fields keep their meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct DnsCounters {
    pub authoritative: u64,
    pub cache_hits: u64,
    /// Recursive lookups without a usable answer, including disabled caching.
    pub cache_misses: u64,
    pub cache_entries: usize,
    pub cache_capacity: usize,
    /// One per resolver tried, including retries. TCP fallback stays one attempt.
    pub upstream_attempts: u64,
    /// Attempts ending in transport/validation errors (including timeout) or SERVFAIL.
    pub upstream_failures: u64,
    /// Client queries answered with an upstream response, including SERVFAIL.
    pub forwarded: u64,
    pub servfail: u64,
    /// Client frames refused to forward: answered locally with an error rcode, or
    /// dropped when there was no transaction to answer.
    pub rejected: u64,
    pub tcp_fallback: u64,
    pub timeout: u64,
    /// Imported DNS policies that needed geo/rule-set data which was
    /// unavailable, so the query stayed on the local path.
    #[serde(default)]
    pub remote_policy_unresolved: u64,
    /// Imported DNS policies that selected only nameservers the local
    /// configuration does not authorize; the query stayed on the local path
    /// and no unauthorized server was contacted.
    #[serde(default)]
    pub remote_policy_unauthorized: u64,
    /// Queries whose name is shadowed by a restricted zone view that does not
    /// apply to the client, so the query fell back to local recursion.
    #[serde(default)]
    pub zone_view_fallback: u64,
}

pub struct DnsService {
    projection: Option<crate::proxy::projection::Producer>,
    validator: Option<validator::Validator>,
    tls: std::collections::HashMap<SocketAddr, dot::Client>,
    responses: Vec<crate::config::DnsResponseRule>,
    fixed_ttl: Vec<crate::config::DnsFixedTtl>,
    stale_if_timeout: u32,
    max_reply_ttl: Option<u32>,
    routes: routes::Routes,
    zones: zone::Zones,
    cache: Mutex<cache::DnsCache>,
    listen: SocketAddr,
    upstreams: Vec<SocketAddr>,
    learned_devices: Vec<(SocketAddr, String)>,
    timeout: Duration,
    counters: Arc<AtomicCounters>,
}

#[derive(Default)]
struct AtomicCounters {
    authoritative: AtomicU64,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
    upstream_attempts: AtomicU64,
    upstream_failures: AtomicU64,
    forwarded: AtomicU64,
    servfail: AtomicU64,
    rejected: AtomicU64,
    tcp_fallback: AtomicU64,
    timeout: AtomicU64,
    remote_policy_unresolved: AtomicU64,
    remote_policy_unauthorized: AtomicU64,
    zone_view_fallback: AtomicU64,
}

impl AtomicCounters {
    fn snapshot(&self, (cache_entries, cache_capacity): (usize, usize)) -> DnsCounters {
        DnsCounters {
            cache_entries,
            cache_capacity,
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            upstream_attempts: self.upstream_attempts.load(Ordering::Relaxed),
            upstream_failures: self.upstream_failures.load(Ordering::Relaxed),
            authoritative: self.authoritative.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            forwarded: self.forwarded.load(Ordering::Relaxed),
            servfail: self.servfail.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            tcp_fallback: self.tcp_fallback.load(Ordering::Relaxed),
            timeout: self.timeout.load(Ordering::Relaxed),
            remote_policy_unresolved: self.remote_policy_unresolved.load(Ordering::Relaxed),
            remote_policy_unauthorized: self.remote_policy_unauthorized.load(Ordering::Relaxed),
            zone_view_fallback: self.zone_view_fallback.load(Ordering::Relaxed),
        }
    }
}

impl DnsService {
    pub(super) fn activate_projection(&self) {
        if let Some(producer) = &self.projection {
            producer.activate();
        }
    }

    /// Builds the forwarder from the plan's listen/upstream/timeout fields. The
    /// `config` argument is accepted so the caller cannot accidentally forward
    /// to the management resolver's upstreams when `lan.dns-upstream` differ.
    /// An empty upstream list still builds: local zones and explicit routes keep
    /// answering, and an ordinary query that would need an upstream is refused
    /// when it arrives instead of preventing the gateway from starting.
    pub fn new(config: &Config, plan: &LanPlan) -> Result<Self, Error> {
        config
            .validate()
            .map_err(|_| Error::new("config_validation", "configuration is invalid"))?;
        Ok(Self {
            validator: load_validator(config)?,
            tls: config
                .dns
                .tls
                .iter()
                .map(|cfg| Ok((cfg.address, dot::Client::new(cfg)?)))
                .collect::<Result<_, Error>>()?,
            responses: config.dns.responses.clone(),
            fixed_ttl: config.dns.fixed_ttl.clone(),
            stale_if_timeout: config.dns.stale_if_timeout,
            max_reply_ttl: config.dns.max_reply_ttl,
            routes: routes::Routes::new(config),
            zones: zone::Zones::new(&config.dns.zones)?,
            projection: config.proxy.as_ref().map(|_| Default::default()),
            cache: Mutex::new(cache::DnsCache::new(config.dns.cache_entries)),
            listen: plan.dns_listen(),
            upstreams: plan.dns_upstreams().to_vec(),
            learned_devices: config.dns.learned_devices.clone(),
            timeout: plan.dns_timeout(),
            counters: Arc::new(AtomicCounters::default()),
        })
    }

    /// The address this forwarder is configured to listen on (`lan.dns-listen`).
    ///
    /// It is the *listening* address, not the resolver it forwards to. Those are
    /// two different addresses and the plan is the only place that knows the
    /// first: RFC 2131 §4.1's client contract, the DHCP `option 6` value and the
    /// bind all have to agree on where the LAN client should send its queries, and
    /// none of them is derivable from an upstream list. This was `upstreams[0]`
    /// once — a public seam that answered with another host's address and would
    /// have pointed a caller's client at the resolver instead of the gateway.
    pub fn listen(&self) -> SocketAddr {
        self.listen
    }

    pub fn counters(&self) -> DnsCounters {
        let cache = self.cache.lock().unwrap_or_else(|err| err.into_inner());
        self.counters.snapshot(cache.occupancy(Instant::now()))
    }

    /// Forwards one query. A frame with no addressable transaction is an `Err`;
    /// every other outcome is a reply for the client, so a malformed-but-locatable
    /// query still receives `FORMERR` or `NOTIMP` rather than silence.
    pub fn forward(&self, transport: DnsTransport, query: &[u8]) -> Result<DnsOutcome, Error> {
        self.forward_from(None, transport, query)
    }
    fn forward_from(
        &self,
        peer: Option<std::net::IpAddr>,
        transport: DnsTransport,
        query: &[u8],
    ) -> Result<DnsOutcome, Error> {
        self.forward_with_profiles(peer, transport, query, crate::proxy::runtime::dns_profiles)
    }
    fn forward_with_profiles(
        &self,
        peer: Option<std::net::IpAddr>,
        transport: DnsTransport,
        query: &[u8],
        profiles: impl FnOnce() -> crate::proxy::runtime::DnsProfiles,
    ) -> Result<DnsOutcome, Error> {
        let started = Instant::now();
        let question = match validate_query(query) {
            Ok(question) => question,
            Err(refusal) => return self.refuse(query, refusal, started),
        };
        let filtered = match privacy::sanitize(query) {
            Ok(packet) => packet,
            Err(()) => {
                return self.refuse(
                    query,
                    formerr("invalid DNS sections or EDNS options").with_question(
                        question.labels,
                        question.record_type,
                        question.class,
                    ),
                    started,
                );
            }
        };
        let query = filtered.as_ref();
        let view = *crate::proxy::runtime::DNS_VIEW.read().unwrap();
        // A local resolver may point back at the LAN listener. Keep gateway
        // bootstrap queries independent of subscription routes and fake addresses.
        let gateway = peer.is_some_and(|ip| {
            let ip = ip.to_canonical();
            ip.is_loopback()
                || ip == self.listen.ip().to_canonical()
                || crate::proxy::capture::local_source(ip)
        });
        let projection = self.projection.as_ref().filter(|_| !gateway);
        let ticket = projection.map(|p| p.begin(peer));
        let fixed = if !self.fixed_ttl.is_empty()
            && matches!(question.record_type, 1 | 28)
            && self.validator.is_none()
            && query[3] & 0x10 == 0
            && !client_opt(query).is_some_and(|opt| opt.do_bit)
            && crate::proxy::runtime::fake_pool().is_none()
        {
            self.fixed_ttl
                .iter()
                .filter(|rule| {
                    let mut labels = question.labels.iter().rev();
                    rule.domain_suffix
                        .trim_end_matches('.')
                        .rsplit('.')
                        .all(|part| {
                            labels
                                .next()
                                .is_some_and(|label| label.eq_ignore_ascii_case(part.as_bytes()))
                        })
                })
                .max_by_key(|rule| rule.domain_suffix.len())
                .map(|rule| rule.seconds)
        } else {
            None
        };
        let respond_at = |outcome, upstream, reply: Vec<u8>, base: Option<Instant>| {
            let current = crate::proxy::runtime::DNS_VIEW.read().unwrap();
            if projection.is_some() && *current != view {
                self.counters.servfail.fetch_add(1, Ordering::Relaxed);
                return Ok(DnsOutcome {
                    outcome: "servfail",
                    upstream: None,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    reply: Self::local_reply(
                        query,
                        RCODE_SERVFAIL,
                        Some(&question),
                        "DNS policy changed",
                    ),
                });
            }
            let fake_reply = if !gateway
                && matches!(outcome, "cached" | "forwarded")
                && let Some(client) = peer
                && let Some(pool) = crate::proxy::runtime::fake_pool()
            {
                fake::answer(&pool, client, query, &question, &reply)
            } else {
                None
            };
            let synthetic = fake_reply.is_some();
            let reply = fake_reply.unwrap_or(reply);
            let mut reply = match transport {
                DnsTransport::Udp => fit_to_client(query, reply),
                DnsTransport::Tcp => reply,
            };
            // Apply the same domain lifetime to fresh and cached routing evidence.
            if !synthetic
                && matches!(outcome, "forwarded" | "cached")
                && let Some(limit) = fixed
            {
                cap_reply(&mut reply, limit);
            }
            if outcome != "stale"
                && let Some(t) = &ticket
            {
                if let Some(base) = base {
                    t.record_at(&reply, base);
                } else {
                    t.record(&reply);
                }
            }
            // Preserve cache, projection and synthetic mapping lifetimes.
            if let Some(cap) = self.max_reply_ttl
                && !synthetic
                && self.validator.is_none()
                && query[3] & 0x10 == 0
                && !client_opt(query).is_some_and(|opt| opt.do_bit)
            {
                cap_reply(&mut reply, cap);
            }
            Ok(DnsOutcome {
                outcome,
                upstream,
                elapsed_ms: started.elapsed().as_millis() as u64,
                reply,
            })
        };
        let respond = |outcome, upstream, reply| respond_at(outcome, upstream, reply, None);
        // Only the peer-aware TCP path can authorize a transfer. Never recurse.
        if matches!(question.record_type, 251 | 252) {
            self.counters.rejected.fetch_add(1, Ordering::Relaxed);
            let mut reply = Self::local_reply(query, 5, Some(&question), "transfer refused");
            reply[3] &= !0x80;
            return respond("refused", None, reply);
        }
        match self.zones.answer_from(peer, query) {
            Some(zone::ZoneAnswer::Reply(mut reply)) => {
                if reply[3] & 15 == 5 {
                    self.counters.rejected.fetch_add(1, Ordering::Relaxed);
                    reply[3] &= !0x80;
                    return respond("refused", None, reply);
                }
                self.counters.authoritative.fetch_add(1, Ordering::Relaxed);
                if self.upstreams.is_empty() && self.routes.is_empty() {
                    reply[3] &= !0x80;
                }
                return respond("authoritative", None, reply);
            }
            // The name is shadowed by a restricted view that does not apply to
            // this client. Keep it off the parent view and out of upstream
            // policy: fall through to the local recursive path and count the
            // degradation.
            Some(zone::ZoneAnswer::NoView) => {
                self.counters
                    .zone_view_fallback
                    .fetch_add(1, Ordering::Relaxed);
            }
            None => {}
        }
        let upstreams = self
            .routes
            .select(question.labels.iter().map(Vec::as_slice), &self.upstreams);
        if upstreams.is_empty() {
            self.counters.rejected.fetch_add(1, Ordering::Relaxed);
            let mut reply = Self::local_reply(query, 5, Some(&question), "outside zone");
            reply[3] &= !0x80;
            return respond("refused", None, reply);
        }
        // Authoritative zones and explicit local forwarding rules always win.
        let mut remote = None;
        if projection.is_some()
            && std::ptr::eq(upstreams, self.upstreams.as_slice())
            && !upstreams.is_empty()
            && question.class == 1
        {
            let (profiles, geo) = profiles();
            if !profiles.is_empty()
                && question.labels.iter().all(|l| !l.contains(&b'.'))
                && let Ok(q) = String::from_utf8(question.labels.join(&b'.'))
            {
                if let Some(host) = profiles.iter().find_map(|p| p.lookup(&q)) {
                    self.counters.authoritative.fetch_add(1, Ordering::Relaxed);
                    return respond(
                        "authoritative",
                        None,
                        Self::subscription_reply(query, &question, host),
                    );
                }
                'routes: for name in [Some(q.as_str()), None] {
                    for p in &profiles {
                        match p.permitted(name, upstreams, &geo) {
                            Ok(Some(selected)) => {
                                remote = Some(selected);
                                break 'routes;
                            }
                            Ok(None) => {}
                            Err(gap) => {
                                // The imported policy cannot select a locally
                                // authorized resolver. Keep the query on the
                                // local path and report the gap; never fail the
                                // client or contact an unauthorized server.
                                match gap {
                                    crate::proxy::remote_dns::PolicyGap::Unresolved => self
                                        .counters
                                        .remote_policy_unresolved
                                        .fetch_add(1, Ordering::Relaxed),
                                    crate::proxy::remote_dns::PolicyGap::Unauthorized => self
                                        .counters
                                        .remote_policy_unauthorized
                                        .fetch_add(1, Ordering::Relaxed),
                                };
                                // A matched policy that cannot name an
                                // authorized resolver is terminal for policy
                                // selection: do not try the profile default
                                // afterwards, and never contact the listed
                                // endpoints. The local upstreams below remain.
                                break 'routes;
                            }
                        }
                    }
                }
            }
        }
        let upstreams = remote.as_deref().unwrap_or(upstreams);
        // This cache stores wire responses without proof status or signature expiry.
        let unchecked = query[3] & 0x10 != 0;
        let cacheable = remote.is_none() && self.validator.is_none() && !unchecked;
        if cacheable
            && let Some((reply, base)) = self.cache.lock().ok().and_then(|mut cache| {
                let current = crate::proxy::runtime::DNS_VIEW.read().unwrap();
                if *current != view || !cache.select_view(view) {
                    return None;
                }
                cache.get(query, Instant::now())
            })
        {
            self.counters.cache_hits.fetch_add(1, Ordering::Relaxed);
            return respond_at("cached", None, reply, Some(base));
        }
        self.counters.cache_misses.fetch_add(1, Ordering::Relaxed);
        let mut last_error: Option<Error> = None;
        let mut answer = None;
        // Default servers follow WAN priority, even when addresses repeat.
        // Conditional routes retain their own server order.
        let mut attempts = Vec::new();
        if std::ptr::eq(upstreams, self.upstreams.as_slice()) && !self.learned_devices.is_empty() {
            attempts.extend(
                self.learned_devices
                    .iter()
                    .map(|(addr, dev)| (*addr, Some(dev))),
            );
        } else {
            for &addr in upstreams {
                let before = attempts.len();
                for (server, dev) in &self.learned_devices {
                    if *server == addr {
                        attempts.push((addr, Some(dev)));
                    }
                }
                if attempts.len() == before {
                    attempts.push((addr, None));
                }
            }
        }
        let authorization = DnsAuthorization(projection.map(|_| view));
        let mut only_timeouts = !attempts.is_empty();
        for (upstream, device) in attempts {
            if authorization.check().is_err() {
                only_timeouts = false;
                break;
            }
            self.counters
                .upstream_attempts
                .fetch_add(1, Ordering::Relaxed);
            let result = match &self.validator {
                Some(validator) if !unchecked => Self::checked_exchange(
                    validator,
                    upstream,
                    device.cloned(),
                    query,
                    &question,
                    self.timeout,
                    (
                        Arc::clone(&self.counters),
                        authorization,
                        self.tls.get(&upstream).cloned(),
                    ),
                ),
                _ => exchange(
                    upstream,
                    device.map(String::as_str),
                    query,
                    &question,
                    self.timeout,
                    &self.counters,
                    (authorization, self.tls.get(&upstream)),
                )
                .map(|reply| (reply, false)),
            };
            match result {
                Ok((mut reply, secure)) => {
                    only_timeouts = false;
                    // This server is not authoritative for forwarded data.
                    reply[2] &= !0x04;
                    reply[3] = (reply[3] & !0x30) | (query[3] & 0x10);
                    if secure
                        && (query[3] & 0x20 != 0 || client_opt(query).is_some_and(|opt| opt.do_bit))
                    {
                        reply[3] |= 0x20;
                    }
                    // Keep the upstream error (including any EDNS diagnostics) if
                    // later resolvers are unreachable. Negative answers are final.
                    let retry = is_servfail(&reply);
                    if !retry && !self.responses.is_empty() {
                        match response::decide(&self.responses, &question.labels, &reply) {
                            response::Action::Accept => {}
                            response::Action::Reject => {
                                self.counters.rejected.fetch_add(1, Ordering::Relaxed);
                                let denied =
                                    Self::local_reply(query, 5, Some(&question), "response policy");
                                return respond("refused", None, denied);
                            }
                            response::Action::Retry => {
                                // Never publish a discarded answer, even on exhaustion.
                                answer = None;
                                continue;
                            }
                        }
                    }
                    answer = Some((upstream, reply));
                    if !retry {
                        break;
                    }
                    self.counters
                        .upstream_failures
                        .fetch_add(1, Ordering::Relaxed);
                }
                Err(error) => {
                    self.counters
                        .upstream_failures
                        .fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(%upstream, error = %error, "LAN DNS upstream failed");
                    if error.kind() == Some("timeout") {
                        self.counters.timeout.fetch_add(1, Ordering::Relaxed);
                    }
                    only_timeouts &= error.kind() == Some("timeout");
                    last_error = Some(error);
                }
            }
        }
        if let Some((upstream, mut reply)) = answer {
            self.counters.forwarded.fetch_add(1, Ordering::Relaxed);
            if cacheable && let Ok(mut cache) = self.cache.lock() {
                let current = crate::proxy::runtime::DNS_VIEW.read().unwrap();
                if *current == view && cache.select_view(view) {
                    if self.stale_if_timeout > 0 && !is_servfail(&reply) {
                        cache.invalidate(query);
                    }
                    cache.observe_response(query, &mut reply, Instant::now(), fixed);
                }
            }
            return respond("forwarded", Some(upstream), reply);
        }
        // An expired address may answer a query, never renew routing authority.
        if only_timeouts
            && cacheable
            && self.stale_if_timeout > 0
            && self.max_reply_ttl != Some(0)
            && matches!(question.record_type, 1 | 28)
            && !client_opt(query).is_some_and(|opt| opt.do_bit)
            && crate::proxy::runtime::fake_pool().is_none()
            && let Some(reply) = self.cache.lock().ok().and_then(|mut cache| {
                let current = crate::proxy::runtime::DNS_VIEW.read().unwrap();
                if *current != view || !cache.select_view(view) {
                    return None;
                }
                cache.stale(
                    query,
                    Instant::now(),
                    self.stale_if_timeout,
                    self.max_reply_ttl
                        .unwrap_or(30)
                        .min(fixed.unwrap_or(30))
                        .min(30),
                )
            })
        {
            return respond("stale", None, reply);
        }
        self.counters.servfail.fetch_add(1, Ordering::Relaxed);
        let reason = last_error
            .as_ref()
            .map(|error| error.kind().unwrap_or("transport_error"))
            .unwrap_or("no_upstream");
        let reply = Self::local_reply(query, RCODE_SERVFAIL, Some(&question), reason);
        Ok(DnsOutcome {
            outcome: "servfail",
            upstream: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
            reply,
        })
    }

    fn subscription_reply(
        query: &[u8],
        question: &Question,
        host: &crate::proxy::remote_dns::Host,
    ) -> Vec<u8> {
        use crate::proxy::remote_dns::Host;
        use std::net::IpAddr;
        let mut reply = Self::local_reply(query, 0, Some(question), "subscription host");
        let opt = if reply[11] != 0 {
            reply.split_off(reply.len() - OPT_RECORD_LEN)
        } else {
            Vec::new()
        };
        let mut count = 0u16;
        let mut record = |kind: u16, bytes: &[u8]| {
            reply.extend_from_slice(&[0xc0, 12]);
            reply.extend_from_slice(&kind.to_be_bytes());
            reply.extend_from_slice(&[0, 1, 0, 0, 0, 0]); // IN, TTL zero: policy may change on refresh.
            reply.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            reply.extend_from_slice(bytes);
            count += 1;
        };
        match host {
            Host::Alias(alias) => {
                let labels = alias
                    .split('.')
                    .map(|s| s.as_bytes().to_vec())
                    .collect::<Vec<_>>();
                let mut data = Vec::new();
                write_name(&mut data, &labels);
                record(5, &data);
            }
            Host::Addresses(addresses) => {
                for ip in addresses {
                    match (ip, question.record_type) {
                        (IpAddr::V4(a), 1 | 255) => record(1, &a.octets()),
                        (IpAddr::V6(a), 28 | 255) => record(28, &a.octets()),
                        _ => {}
                    }
                }
            }
        }
        reply[6..8].copy_from_slice(&count.to_be_bytes());
        reply.extend(opt);
        reply
    }
    /// Management queries share LAN proof checks without consulting LAN zones or caches.
    pub(crate) fn validated_query(
        validator: Option<&Validator>,
        tls: Option<dot::Client>,
        upstream: SocketAddr,
        query: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let question = validate_query(query).map_err(|err| refused("dns_query", err.message))?;
        let Some(validator) = validator else {
            return exchange(
                upstream,
                None,
                query,
                &question,
                timeout,
                &AtomicCounters::default(),
                (DnsAuthorization(None), tls.as_ref()),
            );
        };
        let (mut reply, _) = Self::checked_exchange(
            validator,
            upstream,
            None,
            query,
            &question,
            timeout,
            (Arc::default(), DnsAuthorization(None), tls),
        )?;
        reply[3] &= !0x20;
        Ok(reply)
    }

    fn checked_exchange(
        validator: &validator::Validator,
        upstream: SocketAddr,
        device: Option<String>,
        query: &[u8],
        question: &Question,
        timeout: Duration,
        (counters, authorization, tls): (
            Arc<AtomicCounters>,
            DnsAuthorization,
            Option<dot::Client>,
        ),
    ) -> Result<(Vec<u8>, bool), Error> {
        let deadline = Instant::now() + timeout;
        let result = validator.validate(query, deadline, move |packet| {
            let question = validate_query(packet)
                .map_err(|_| std::io::Error::other("invalid validation query"))?;
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(std::io::ErrorKind::TimedOut)?;
            exchange(
                upstream,
                device.as_deref(),
                packet,
                &question,
                remaining,
                &counters,
                (authorization, tls.as_ref()),
            )
            .map_err(|err| std::io::Error::other(err.to_string()))
        });
        if Instant::now() >= deadline {
            return Err(refused("timeout", "DNSSEC validation timed out"));
        }
        let (reply, secure) =
            result.map_err(|err| Error::new("lan_dns", err.to_string()).with_kind("dnssec"))?;
        validate_response(&reply, u16::from_be_bytes([query[0], query[1]]), question)?;
        Ok((reply, secure))
    }

    /// Answers a query this forwarder refuses to forward.
    ///
    /// A refusal that carries a rcode becomes that error response; a frame with
    /// nothing to answer is an `Err`, and the runtime drops it. Both paths count as
    /// `rejected` — a refused client frame — and the reply that was or was not sent
    /// is named by the returned outcome.
    fn refuse(
        &self,
        query: &[u8],
        refusal: QueryError,
        started: Instant,
    ) -> Result<DnsOutcome, Error> {
        self.counters.rejected.fetch_add(1, Ordering::Relaxed);
        let Some(rcode) = refusal.rcode else {
            return Err(refused("dns_query", refusal.message));
        };
        let mut reply = Self::local_reply(query, rcode, refusal.question.as_ref(), refusal.message);
        if self.upstreams.is_empty() && self.routes.is_empty() {
            reply[3] &= !0x80;
        }
        Ok(DnsOutcome {
            outcome: match rcode {
                RCODE_FORMERR => "formerr",
                RCODE_NOTIMP => "notimp",
                RCODE_BADVERS => "badvers",
                _ => "refused",
            },
            upstream: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
            reply,
        })
    }

    /// Synthesises an error response for a client query.
    ///
    /// The header is rebuilt rather than copied: `QR=1`, the client's `OPCODE`
    /// (RFC 1035 §4.1.1: set by the originator "and copied into the response"),
    /// its `RD` bit, `RA=1` because this resolver does answer on the client's
    /// behalf, and the requested rcode. `CD` is copied for the reason given in the
    /// module docs. Locally generated errors carry no authentication claim.
    ///
    /// The question is echoed when it could be read, so the client can match the
    /// reply (it must also match on ID), and an `OPT` is echoed when — and only
    /// when — the client sent one.
    ///
    /// A frame too short to hold a header yields an empty `Vec`: the caller
    /// counted it as dropped, and a fabricated transaction ID would be worse than
    /// silence.
    fn local_reply(query: &[u8], rcode: u8, question: Option<&Question>, _reason: &str) -> Vec<u8> {
        if query.len() < HEADER_LEN {
            return Vec::new();
        }
        let opt = client_opt(query);
        // RFC 6891 §6.1.3: the 4-bit header RCODE is the low nibble of the 12-bit
        // extended RCODE, and the upper 8 bits live in the OPT TTL. Carry the whole
        // value in one place so an extended rcode can never disagree with the
        // header nibble it shares a field with.
        let extended_rcode = u16::from(rcode);
        let mut reply = Vec::with_capacity(HEADER_LEN + 2 + OPT_RECORD_LEN);
        reply.extend_from_slice(&query[..2]);
        let mut flags = 0x8080u16 | (extended_rcode & 0x0f); // QR, RA, rcode
        flags |= u16::from(query[2] & 0x79) << 8; // QR=0 here; opcode + RD copied
        flags |= u16::from(query[3] & 0x10); // CD copied, AD never set
        reply.extend_from_slice(&flags.to_be_bytes());
        // QDCOUNT, ANCOUNT, NSCOUNT, ARCOUNT.
        let question_count = u16::from(question.is_some());
        reply.extend_from_slice(&question_count.to_be_bytes());
        reply.extend_from_slice(&[0; 6]);
        if let Some(question) = question {
            write_name(&mut reply, &question.labels);
            reply.extend_from_slice(&question.record_type.to_be_bytes());
            reply.extend_from_slice(&question.class.to_be_bytes());
        }
        // RFC 6891 §6.1.1: "If an OPT record is present in a received request,
        // compliant responders MUST include an OPT record in their respective
        // responses." §7 adds the layout: the minimal response is the header, the
        // question section and one OPT record.
        if let Some(opt) = opt {
            reply[10..12].copy_from_slice(&1u16.to_be_bytes()); // ARCOUNT
            reply.push(0); // root owner name (RFC 6891 §6.1.2: MUST be 0)
            reply.extend_from_slice(&OPT_TYPE.to_be_bytes());
            // The CLASS field is *this* responder's payload size, never a copy of
            // the client's advertisement: a responder must not promise a size it
            // will not send (RFC 6891 §6.2.4).
            reply.extend_from_slice(&(RESPONDER_MAX_UDP_PAYLOAD as u16).to_be_bytes());
            // Extended rcode (the RCODE's upper 8 bits), VERSION 0 (the only version
            // this slice speaks), and the client's DO bit echoed so a DNSSEC-aware
            // client is not told its request was understood as non-DNSSEC.
            let ttl = (u32::from(extended_rcode >> 4) << 24) | ((u32::from(opt.do_bit)) << 15);
            reply.extend_from_slice(&ttl.to_be_bytes());
            reply.extend_from_slice(&0u16.to_be_bytes()); // RDLEN: no options
        }
        reply
    }
}

impl DnsHandler for DnsService {
    fn handle_query_from(
        &self,
        peer: std::net::IpAddr,
        transport: DnsTransport,
        query: &[u8],
    ) -> Result<Vec<u8>, Error> {
        Ok(self.forward_from(Some(peer), transport, query)?.reply)
    }
    fn transfer(
        &self,
        peer: std::net::IpAddr,
        query: &[u8],
        out: &mut dyn Write,
    ) -> std::io::Result<bool> {
        if self.zones.transfer(peer, query, out)? {
            self.counters.authoritative.fetch_add(1, Ordering::Relaxed);
            return Ok(true);
        }
        Ok(false)
    }

    fn handle_query(&self, transport: DnsTransport, query: &[u8]) -> Result<Vec<u8>, Error> {
        Ok(self.forward(transport, query)?.reply)
    }
}

/// One validated client question.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Question {
    /// Labels as octets. Empty is the root name, which RFC 1035 §3.1 makes a
    /// legal (label-free) question name.
    labels: Vec<Vec<u8>>,
    record_type: u16,
    class: u16,
}

/// Why a query is not forwarded, and what (if anything) answers it.
struct QueryError {
    message: &'static str,
    /// `Some(rcode)` when the frame carries a transaction to answer; `None` when
    /// it must be dropped.
    rcode: Option<u8>,
    /// The question as read, when it could be read; echoed in the error reply.
    question: Option<Question>,
}

/// The client's `OPT` record as this responder reads it (RFC 6891 §6.1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClientOpt {
    do_bit: bool,
    /// The client's advertised UDP payload size (the OPT CLASS field).
    advertised_size: u16,
    /// The EDNS version the request asks for; this slice implements only 0.
    version: u8,
    extended_rcode: u8,
    /// How many `OPT` records the message carries; more than one is a FORMERR
    /// (RFC 6891 §6.1.1).
    count: u32,
}

fn refused(kind: &'static str, message: &str) -> Error {
    Error::new("dns_query", message).with_kind(kind)
}

fn formerr(message: &'static str) -> QueryError {
    QueryError {
        message,
        rcode: Some(RCODE_FORMERR),
        question: None,
    }
}

fn notimp(message: &'static str) -> QueryError {
    QueryError {
        message,
        rcode: Some(RCODE_NOTIMP),
        question: None,
    }
}

fn drop_unanswerable(message: &'static str) -> QueryError {
    QueryError {
        message,
        rcode: None,
        question: None,
    }
}

impl QueryError {
    fn with_question(mut self, labels: Vec<Vec<u8>>, record_type: u16, class: u16) -> Self {
        self.question = Some(Question {
            labels,
            record_type,
            class,
        });
        self
    }
}

/// Appends a domain name in wire form: length-prefixed labels, zero terminator.
fn write_name(out: &mut Vec<u8>, labels: &[Vec<u8>]) {
    for label in labels {
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
}

/// Walks the message and returns its `OPT` record, if any.
///
/// Only the three things this responder needs are read: the DO bit (it must not
/// clear a DNSSEC request silently), the advertised size (it must respect it) and
/// the count (more than one OPT is a FORMERR). A record walk that cannot complete
/// reports `None`: the frame's question was already validated, and an unreadable
/// additional section is not a reason to invent an OPT.
fn client_opt(packet: &[u8]) -> Option<ClientOpt> {
    if packet.len() < HEADER_LEN {
        return None;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let ancount = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let nscount = u16::from_be_bytes([packet[8], packet[9]]) as usize;
    let arcount = u16::from_be_bytes([packet[10], packet[11]]) as usize;
    if arcount == 0 {
        return None;
    }
    let mut offset = HEADER_LEN;
    for _ in 0..qdcount {
        skip_name(packet, &mut offset)?;
        offset = offset.checked_add(4)?;
        if offset > packet.len() {
            return None;
        }
    }
    for _ in 0..(ancount + nscount) {
        skip_record(packet, &mut offset)?;
    }
    let mut found: Option<ClientOpt> = None;
    for _ in 0..arcount {
        skip_name(packet, &mut offset)?;
        let fixed = packet.get(offset..offset + 10)?;
        let record_type = u16::from_be_bytes([fixed[0], fixed[1]]);
        let class = u16::from_be_bytes([fixed[2], fixed[3]]);
        let ttl = u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]);
        let rdlength = u16::from_be_bytes([fixed[8], fixed[9]]) as usize;
        offset = offset.checked_add(10)?.checked_add(rdlength)?;
        if offset > packet.len() {
            return None;
        }
        if record_type == OPT_TYPE {
            let count = found.map_or(1, |opt| opt.count + 1);
            found = Some(ClientOpt {
                do_bit: found.map_or(ttl & 0x8000 != 0, |opt| opt.do_bit),
                advertised_size: found.map_or(class, |opt| opt.advertised_size),
                version: found.map_or((ttl >> 16) as u8, |opt| opt.version),
                extended_rcode: (ttl >> 24) as u8,
                count,
            });
        }
    }
    found
}

fn skip_name(packet: &[u8], offset: &mut usize) -> Option<()> {
    let mut cursor = *offset;
    let mut end = None;
    let mut visited = 0u32;
    loop {
        let length = *packet.get(cursor)?;
        if length & 0xc0 == 0xc0 {
            let pointer_end = cursor
                .checked_add(2)
                .filter(|value| *value <= packet.len())?;
            end.get_or_insert(pointer_end);
            cursor = (((length & 0x3f) as usize) << 8) | *packet.get(cursor + 1)? as usize;
            if cursor >= packet.len() {
                return None;
            }
        } else if length == 0 {
            *offset = end.unwrap_or(cursor + 1);
            return Some(());
        } else {
            cursor = cursor.checked_add(1 + usize::from(length))?;
            if cursor > packet.len() {
                return None;
            }
        }
        visited += 1;
        if visited > 128 {
            return None;
        }
    }
}

// Collect offsets before editing so signed or negative responses stay intact.
fn cap_reply(packet: &mut [u8], cap: u32) -> Option<()> {
    let header = packet.get(..HEADER_LEN)?;
    if header[2] & 2 != 0 || header[3] & 0x3f != 0 || header[4..6] != [0, 1] {
        return None;
    }
    let count = |i| usize::from(u16::from_be_bytes([header[i], header[i + 1]]));
    let answers = count(6);
    let mut pos = HEADER_LEN;
    skip_name(packet, &mut pos)?;
    pos += 4;
    let mut offsets = Vec::new();
    for i in 0..answers + count(8) + count(10) {
        skip_name(packet, &mut pos)?;
        let rr = packet.get(pos..pos + 10)?;
        let kind = u16::from_be_bytes([rr[0], rr[1]]);
        match kind {
            24 | 43 | 46..=51 | 59 | 60 | 250 => return None,
            OPT_TYPE if rr[4] != 0 || rr[6] & 128 != 0 => return None,
            OPT_TYPE => (),
            6 if i >= answers => return None,
            _ if i < answers => offsets.push(pos + 4),
            _ => (),
        }
        pos += 10 + usize::from(u16::from_be_bytes([rr[8], rr[9]]));
    }
    if pos != packet.len() {
        return None;
    }
    for offset in offsets {
        let ttl = &mut packet[offset..offset + 4];
        let value = u32::from_be_bytes(ttl.try_into().ok()?);
        if value > cap && value <= i32::MAX as u32 {
            ttl.copy_from_slice(&cap.to_be_bytes());
        }
    }
    Some(())
}

fn skip_record(packet: &[u8], offset: &mut usize) -> Option<()> {
    skip_name(packet, offset)?;
    let fixed = packet.get(*offset..*offset + 10)?;
    let rdlength = u16::from_be_bytes([fixed[8], fixed[9]]) as usize;
    *offset = offset.checked_add(10)?.checked_add(rdlength)?;
    (*offset <= packet.len()).then_some(())
}

/// The largest UDP payload this client said it can receive.
///
/// RFC 6891 §6.2.3: the requestor's size is the `CLASS` of its `OPT` record, and
/// "Values lower than 512 MUST be treated as equal to 512". A client with no
/// `OPT` record is limited to the 512 octets of RFC 1035 §4.2.1, and no client is
/// promised more than this responder will emit.
fn client_payload_limit(query: &[u8]) -> usize {
    const DEFAULT: usize = 512;
    let advertised = match client_opt(query) {
        Some(opt) => usize::from(opt.advertised_size),
        None => DEFAULT,
    };
    advertised.clamp(DEFAULT, RESPONDER_MAX_UDP_PAYLOAD)
}

/// Keeps a forwarded UDP response inside what the client can receive.
///
/// RFC 1035 §4.2.1: "Messages carried by UDP are restricted to 512 bytes ... Longer
/// messages are truncated and the TC bit is set in the header." RFC 6891 §6.2.3
/// raises that bound to the requestor's advertised size and says values below 512
/// are treated as 512. Truncation cuts at a **resource-record boundary** and the
/// section counts are rewritten to match what is actually present, so the client
/// never parses an answer whose `RDLENGTH` claims octets that are not there. An
/// `OPT` record is reserved room and appended once — never copied twice — because
/// RFC 6891 §7 requires the truncated minimal response of an EDNS client to carry
/// its `OPT`.
///
/// Truncation preserves the AD and CD flags chosen by the resolver.
fn fit_to_client(query: &[u8], response: Vec<u8>) -> Vec<u8> {
    if query.len() < HEADER_LEN || response.len() < HEADER_LEN {
        return response;
    }
    let limit = client_payload_limit(query);
    if response.len() <= limit {
        return response;
    }
    let Ok(question) = validate_query(query) else {
        // The question was validated before forwarding, so this is unreachable;
        // the honest fallback is a header-only truncation notice rather than an
        // oversized datagram.
        let mut flags = u16::from_be_bytes([response[2], response[3]]);
        flags |= 0x0200;
        let mut reply = response[..2].to_vec();
        reply.extend_from_slice(&flags.to_be_bytes());
        reply.extend_from_slice(&[0; 8]);
        return reply;
    };
    let opt = client_opt(query);
    // Room kept for the OPT record this responder appends itself. It is reserved
    // up front so the record budget below can never crowd it out.
    let reserve = if opt.is_some() { OPT_RECORD_LEN } else { 0 };
    let question_len = 1
        + question
            .labels
            .iter()
            .map(|label| 1 + label.len())
            .sum::<usize>()
        + 4;
    // The hard ceiling for resource records: everything above it (header, echoed
    // question, reserved OPT) is already spoken for.
    let record_limit = limit.saturating_sub(HEADER_LEN + question_len + reserve);

    let mut reply = Vec::with_capacity(limit);
    reply.extend_from_slice(&response[..2]);
    let mut flags = u16::from_be_bytes([response[2], response[3]]);
    flags |= 0x0200; // TC=1: this answer is incomplete; retry over TCP.
    reply.extend_from_slice(&flags.to_be_bytes());
    reply.extend_from_slice(&[0; 8]); // counts are filled in below
    write_name(&mut reply, &question.labels);
    reply.extend_from_slice(&question.record_type.to_be_bytes());
    reply.extend_from_slice(&question.class.to_be_bytes());

    // Copy whole records from each section while the budget allows, skipping any
    // OPT the upstream echoed (this responder appends its own, and RFC 6891 §6.1.1
    // allows exactly one per message).
    let mut offset = response_question_end(&response).unwrap_or(response.len());
    let section_counts = [
        u16::from_be_bytes([response[6], response[7]]),
        u16::from_be_bytes([response[8], response[9]]),
        u16::from_be_bytes([response[10], response[11]]),
    ];
    let mut kept = [0u16; 3];
    'sections: for (index, count) in section_counts.iter().enumerate() {
        for _ in 0..*count {
            let record_start = offset;
            let Some(()) = skip_record(&response, &mut offset) else {
                break 'sections;
            };
            let record = &response[record_start..offset];
            if is_opt_record(&response, record_start) {
                continue;
            }
            if reply.len() - (HEADER_LEN + question_len) + record.len() > record_limit {
                break 'sections;
            }
            reply.extend_from_slice(record);
            kept[index] += 1;
        }
    }
    let mut arcount = kept[2];
    if let Some(opt) = opt
        && reply.len() + OPT_RECORD_LEN <= limit
    {
        reply.push(0); // root owner name
        reply.extend_from_slice(&OPT_TYPE.to_be_bytes());
        // The responder's own payload size: this is what it will send.
        reply.extend_from_slice(&(limit as u16).to_be_bytes());
        reply.extend_from_slice(&(u32::from(opt.do_bit) << 15).to_be_bytes());
        reply.extend_from_slice(&0u16.to_be_bytes());
        arcount += 1;
    }
    reply[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    reply[6..8].copy_from_slice(&kept[0].to_be_bytes());
    reply[8..10].copy_from_slice(&kept[1].to_be_bytes());
    reply[10..12].copy_from_slice(&arcount.to_be_bytes());
    reply
}

/// End offset of the question section of a forwarded response, when it parses.
fn response_question_end(packet: &[u8]) -> Option<usize> {
    let mut offset = HEADER_LEN;
    skip_name(packet, &mut offset)?;
    let end = offset.checked_add(4)?;
    (end <= packet.len()).then_some(end)
}

/// Whether the record starting at `start` is an `OPT` pseudo-RR (RFC 6891 §6.1.2).
fn is_opt_record(packet: &[u8], start: usize) -> bool {
    let mut offset = start;
    if skip_name(packet, &mut offset).is_none() {
        return false;
    }
    match packet.get(offset..offset + 2) {
        Some(kind) => u16::from_be_bytes([kind[0], kind[1]]) == OPT_TYPE,
        None => false,
    }
}

fn validate_query(query: &[u8]) -> Result<Question, QueryError> {
    if query.len() < HEADER_LEN {
        // Not even a header: there is no transaction ID to answer with.
        return Err(drop_unanswerable("DNS query is too short"));
    }
    if query[2] & 0x80 != 0 {
        // A response arriving on the query path is not a transaction we own, and
        // a FORMERR for it would be a message about our own message.
        return Err(drop_unanswerable("DNS message is not a query"));
    }
    let opcode = (query[2] >> 3) & 0x0f;
    if opcode != 0 {
        // RFC 1035 §6.4.1: a server that does not support the query kind "returns
        // an error response with the 'Not Implemented' error set in the header".
        let refusal = notimp("DNS query opcode is not QUERY");
        return Err(match first_question(query) {
            Some(question) => {
                refusal.with_question(question.labels, question.record_type, question.class)
            }
            None => refusal,
        });
    }
    let qdcount = u16::from_be_bytes([query[4], query[5]]);
    if qdcount != 1 {
        return Err(formerr("DNS query must carry exactly one question"));
    }
    let question = match first_question(query) {
        Some(question) => question,
        None => {
            // The name and the type/class pair are one unit: a query whose
            // question is cut cannot be echoed, so it is not forwarded either.
            let refusal = formerr("DNS query question is truncated");
            return Err(match read_question_labels(query) {
                Ok(labels) => refusal.with_question(labels, 0, 0),
                Err(error) => error,
            });
        }
    };
    if let Some(opt) = client_opt(query)
        && opt.version != 0
    {
        // RFC 6891 §6.1.3: "If a responder does not implement the VERSION level of
        // the request, then it MUST respond with RCODE=BADVERS."
        return Err(QueryError {
            message: "DNS query asks for an unsupported EDNS version",
            rcode: Some(RCODE_BADVERS),
            question: Some(question),
        });
    }
    if let Some(opt) = client_opt(query)
        && opt.count > 1
    {
        // RFC 6891 §6.1.1: "If a query message with more than one OPT RR is
        // received, a FORMERR (RCODE=1) MUST be returned." §7 says that response
        // still carries one OPT record, which local_reply supplies.
        return Err(
            formerr("DNS query carries more than one OPT record").with_question(
                question.labels,
                question.record_type,
                question.class,
            ),
        );
    }
    Ok(question)
}

/// The first question of a message, when both its name and its type/class pair
/// are present.
fn first_question(packet: &[u8]) -> Option<Question> {
    let mut offset = HEADER_LEN;
    let labels = read_name(packet, &mut offset).ok()?;
    let fixed = packet.get(offset..offset + 4)?;
    Some(Question {
        labels,
        record_type: u16::from_be_bytes([fixed[0], fixed[1]]),
        class: u16::from_be_bytes([fixed[2], fixed[3]]),
    })
}

/// The question name of a message, when only the name is readable.
fn read_question_labels(packet: &[u8]) -> Result<Vec<Vec<u8>>, QueryError> {
    let mut offset = HEADER_LEN;
    read_name(packet, &mut offset)
}

/// Reads one domain name as a label sequence.
///
/// Labels are octet strings (RFC 1035 §3.1), so nothing here validates UTF-8 or
/// any character set. The cumulative encoded length is bounded by the 255-octet
/// limit of §3.1, compression pointers are followed with a hop limit, and the root
/// name (zero labels) is a legal result.
fn read_name(packet: &[u8], offset: &mut usize) -> Result<Vec<Vec<u8>>, QueryError> {
    let mut cursor = *offset;
    let mut end = None;
    let mut visited = 0;
    let mut labels: Vec<Vec<u8>> = Vec::new();
    let mut encoded_len = 0usize;
    loop {
        let length = *packet
            .get(cursor)
            .ok_or_else(|| formerr("truncated DNS name"))?;
        if length & 0xc0 == 0xc0 {
            let pointer_end = cursor
                .checked_add(2)
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| formerr("truncated DNS pointer"))?;
            end.get_or_insert(pointer_end);
            cursor = (((length & 0x3f) as usize) << 8) | packet[cursor + 1] as usize;
            if cursor >= packet.len() {
                return Err(formerr("truncated DNS pointer"));
            }
        } else if length & 0xc0 == 0 {
            if length == 0 {
                *offset = end.unwrap_or(cursor + 1);
                return Ok(labels);
            }
            let start = cursor + 1;
            let label_end = start
                .checked_add(usize::from(length))
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| formerr("truncated DNS label"))?;
            encoded_len += 1 + usize::from(length);
            if encoded_len > 255 {
                // RFC 1035 §3.1: the encoded name is limited to 255 octets.
                return Err(formerr("DNS name exceeds 255 octets"));
            }
            labels.push(packet[start..label_end].to_vec());
            cursor = label_end;
        } else {
            return Err(formerr("invalid DNS label"));
        }
        visited += 1;
        if visited > 128 {
            return Err(formerr("DNS compression loop"));
        }
    }
}

/// Compares two names as label sequences, folding only A–Z.
///
/// RFC 1035 §2.3.3 and §3.1, RFC 2181 §11: case-insensitive for ASCII letters,
/// exact for every other octet. Comparing labels (not a joined string) keeps the
/// label boundaries significant, so `a.b` never matches a single label `a.b`.
fn same_name(left: &[Vec<u8>], right: &[Vec<u8>]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
        })
}

/// Validates a response against the query it answers (RFC 5452 §9.1).
fn validate_response(response: &[u8], xid: u16, question: &Question) -> Result<(), Error> {
    if response.len() < HEADER_LEN + 5 {
        return Err(refused("dns_response", "DNS response is too short"));
    }
    if u16::from_be_bytes([response[0], response[1]]) != xid {
        return Err(refused("dns_response", "DNS transaction ID mismatch"));
    }
    if response[2] & 0x80 == 0 {
        return Err(refused("dns_response", "DNS message is not a response"));
    }
    if u16::from_be_bytes([response[4], response[5]]) != 1 {
        return Err(refused(
            "dns_response",
            "DNS response question count mismatch",
        ));
    }
    let mut offset = HEADER_LEN;
    let labels =
        read_name(response, &mut offset).map_err(|error| refused("dns_response", error.message))?;
    if offset + 4 > response.len() {
        return Err(refused(
            "dns_response",
            "DNS response question is truncated",
        ));
    }
    let record_type = u16::from_be_bytes([response[offset], response[offset + 1]]);
    let class = u16::from_be_bytes([response[offset + 2], response[offset + 3]]);
    if !same_name(&labels, &question.labels) {
        return Err(refused(
            "dns_response",
            "DNS response name does not match the query",
        ));
    }
    if record_type != question.record_type {
        return Err(refused(
            "dns_response",
            "DNS response type does not match the query",
        ));
    }
    if class != question.class {
        return Err(refused(
            "dns_response",
            "DNS response class does not match the query",
        ));
    }
    Ok(())
}

fn is_servfail(reply: &[u8]) -> bool {
    reply[3] & 0x0f == RCODE_SERVFAIL && client_opt(reply).is_none_or(|opt| opt.extended_rcode == 0)
}

#[derive(Clone, Copy)]
struct DnsAuthorization(Option<u64>);
impl DnsAuthorization {
    fn check(self) -> Result<(), Error> {
        if self
            .0
            .is_some_and(|view| view != *crate::proxy::runtime::DNS_VIEW.read().unwrap())
        {
            return Err(refused("dns_view", "DNS policy changed"));
        }
        Ok(())
    }
}

fn exchange(
    upstream: SocketAddr,
    device: Option<&str>,
    query: &[u8],
    question: &Question,
    timeout: Duration,
    counters: &AtomicCounters,
    (authorization, tls): (DnsAuthorization, Option<&dot::Client>),
) -> Result<Vec<u8>, Error> {
    let deadline = Instant::now() + timeout;
    let xid = u16::from_be_bytes([query[0], query[1]]);
    // Large TCP client queries can exceed even the maximum UDP datagram.
    if tls.is_none() && query.len() <= RESPONDER_MAX_UDP_PAYLOAD {
        let response = udp_exchange(upstream, device, query, timeout, authorization)?;
        validate_response(&response, xid, question)?;
        if response[2] & 0x02 == 0 {
            return Ok(response);
        }
        counters.tcp_fallback.fetch_add(1, Ordering::Relaxed);
    }
    let response = tcp_exchange(upstream, device, query, deadline, authorization, tls)?;
    validate_response(&response, xid, question)?;
    if response[2] & 0x02 != 0 {
        return Err(refused("dns_response", "DNS TCP response is truncated"));
    }
    Ok(response)
}

fn udp_exchange(
    upstream: SocketAddr,
    device: Option<&str>,
    query: &[u8],
    timeout: Duration,
    authorization: DnsAuthorization,
) -> Result<Vec<u8>, Error> {
    let bind = if upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).map_err(transport)?;
    if let Some(device) = device {
        socket2::SockRef::from(&socket)
            .bind_device(Some(device.as_bytes()))
            .map_err(transport)?;
    }
    socket.set_read_timeout(Some(timeout)).map_err(transport)?;
    socket.set_write_timeout(Some(timeout)).map_err(transport)?;
    socket.connect(upstream).map_err(transport)?;
    authorization.check()?;
    socket.send(query).map_err(transport)?;
    let mut datagram = vec![0u8; MAX_UDP_RESPONSE];
    let size = match socket.recv(&mut datagram) {
        Ok(size) => size,
        // A UDP timeout or transport failure is not fatal: TCP may still work.
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            return Err(transport_kind(error, "timeout"));
        }
        Err(error) => return Err(transport_kind(error, "transport_error")),
    };
    datagram.truncate(size);
    Ok(datagram)
}

/// One DNS message over TCP, with the length field and the message in a single
/// write (RFC 7766 §8: "SHOULD pass the two-octet length field, and the message
/// described by that length field, to the TCP layer at the same time (e.g., in a
/// single 'write' system call)").
pub(crate) fn tcp_message(payload: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(2 + payload.len());
    framed.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    framed.extend_from_slice(payload);
    framed
}

/// Reads one length-prefixed DNS message.
///
/// Returns `Ok(None)` on a clean end of stream *between* messages, which is the
/// normal end of a reused connection (RFC 7766 §6.2.4), and `Err` for a stream
/// that ends inside a message. RFC 7766 §8 forbids closing a connection merely
/// because the first read did not contain the whole message, so both the length
/// field and the payload are read to completion.
pub(crate) fn read_tcp_message(stream: &mut impl Read) -> std::io::Result<Option<Vec<u8>>> {
    let mut length = [0u8; 2];
    match stream.read_exact(&mut length[..1]) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    stream.read_exact(&mut length[1..])?;
    let mut message = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut message)?;
    Ok(Some(message))
}

fn tcp_exchange(
    upstream: SocketAddr,
    device: Option<&str>,
    query: &[u8],
    deadline: Instant,
    authorization: DnsAuthorization,
    tls: Option<&dot::Client>,
) -> Result<Vec<u8>, Error> {
    fn remaining(deadline: Instant) -> std::io::Result<Duration> {
        deadline
            .checked_duration_since(Instant::now())
            .ok_or(std::io::ErrorKind::TimedOut.into())
    }
    struct TimedReader(TcpStream, Instant);
    impl Read for TimedReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.set_read_timeout(Some(remaining(self.1)?))?;
            self.0.read(buf)
        }
    }
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(upstream),
        socket2::Type::STREAM,
        None,
    )
    .map_err(transport)?;
    if let Some(device) = device {
        socket
            .bind_device(Some(device.as_bytes()))
            .map_err(transport)?;
    }
    authorization.check()?;
    socket
        .connect_timeout(&upstream.into(), remaining(deadline).map_err(transport)?)
        .map_err(transport)?;
    let mut stream = TcpStream::from(socket);
    if let Some(client) = tls {
        return client.exchange(stream, query, deadline, authorization);
    }

    stream
        .set_write_timeout(Some(remaining(deadline).map_err(transport)?))
        .map_err(transport)?;
    authorization.check()?;
    stream.write_all(&tcp_message(query)).map_err(transport)?;
    match read_tcp_message(&mut TimedReader(stream, deadline)).map_err(transport)? {
        Some(response) => Ok(response),
        None => Err(transport_kind(
            std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "upstream closed the connection without a message",
            ),
            "transport_error",
        )),
    }
}

fn transport(error: std::io::Error) -> Error {
    transport_kind(error, "transport_error")
}

fn transport_kind(error: std::io::Error, fallback: &'static str) -> Error {
    let kind = match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "timeout",
        std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::AddrNotAvailable
        | std::io::ErrorKind::NetworkUnreachable => "upstream_unreachable",
        _ => fallback,
    };
    Error::new("lan_dns", error.to_string()).with_kind(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUERY: [u8; 17] = [0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1];

    fn fixture() -> Config {
        configured("")
    }

    fn configured(rule: &str) -> Config {
        let text = r#"
schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns {
    cache-entries 0
    zone "home.arpa" {
        record "host" { type "A"; value "192.0.2.1" }
    }
}
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/run/loimi/leases.toml"
}
"#;
        Config::parse(&text.replace("cache-entries 0", &format!("cache-entries 0\n    {rule}")))
            .unwrap()
    }

    #[test]
    fn reply_ttl_cap_only_shortens_authoritative_answers() {
        let mut query = QUERY[..12].to_vec();
        query.extend(b"\x04host\x04home\x04arpa\0\0\x01\0\x01");
        for (rule, expected) in [
            ("", 60u32),
            ("max-reply-ttl 7", 7),
            ("max-reply-ttl 120", 60),
            ("max-reply-ttl 0", 0),
        ] {
            let mut config = configured(rule);
            config.dns.zones[0].ttl = 60;
            let plan = LanPlan::from_config(&config).unwrap().unwrap();
            let service = DnsService::new(&config, &plan).unwrap();
            for transport in [DnsTransport::Tcp, DnsTransport::Udp] {
                let reply = service.handle_query(transport, &query).unwrap();
                let end = reply.len();
                assert_eq!(reply[end - 10..end - 6], expected.to_be_bytes());
                let mut dnssec = query.clone();
                dnssec[11] = 1;
                dnssec.extend([0, 0, 41, 4, 0, 0, 0, 128, 0, 0, 0]);
                let protected = service.handle_query(transport, &dnssec).unwrap();
                assert_eq!(protected[end - 10..end - 6], 60u32.to_be_bytes());
            }
        }
    }

    fn dns_socket_pair() -> (UdpSocket, std::net::TcpListener) {
        for _ in 0..32 {
            let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
            match std::net::TcpListener::bind(udp.local_addr().unwrap()) {
                Ok(tcp) => return (udp, tcp),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
                Err(e) => panic!("DNS test listener: {e}"),
            }
        }
        panic!("no shared TCP/UDP loopback port available");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_device_never_sends_to_default_route() {
        let (socket, listener) = dns_socket_pair();
        let addr = socket.local_addr().unwrap();
        let mut config = fixture();
        config.dns.learned_devices.push((addr, "missing/if".into()));
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut server = DnsService::new(&config, &plan).unwrap();
        server.upstreams = vec![addr];
        server.timeout = Duration::from_millis(40);
        server.forward(DnsTransport::Udp, &QUERY).unwrap();
        assert_eq!(server.counters().upstream_attempts, 1);
        tcp_exchange(
            addr,
            Some("missing/if"),
            &QUERY,
            Instant::now() + server.timeout,
            DnsAuthorization(None),
            None,
        )
        .unwrap_err();
        socket.set_nonblocking(true).unwrap();
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            socket.recv(&mut [0; 32]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn authority_only_serves_both_transports_without_advertising_recursion() {
        let config = fixture();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut missing = config.clone();
        missing.dns.dnssec_trust_anchor = Some("/dev/null/missing.key".into());
        assert!(DnsService::new(&missing, &plan).is_err());
        let server = DnsService::new(&config, &plan).unwrap();
        for transport in [DnsTransport::Udp, DnsTransport::Tcp] {
            let mut query =
                b"\x01\x02\x01\0\0\x01\0\0\0\0\0\0\x04host\x04home\x04arpa\0\0\x01\0\x01".to_vec();
            let answer = server.handle_query(transport, &query).unwrap();
            assert_eq!(answer[2] & 4, 4);
            assert_eq!(answer[3], 0);
            assert!(answer.ends_with(&[192, 0, 2, 1]));
            query[18] = b'z';
            let refused = server.handle_query(transport, &query).unwrap();
            assert_eq!(refused[3], 5);
        }
        assert_eq!(server.counters().authoritative, 2);
        assert_eq!(server.counters().cache_misses, 0);
        assert_eq!(server.counters().forwarded, 0);
    }

    #[test]
    fn tcp_eof_is_clean_only_between_messages() {
        assert_eq!(read_tcp_message(&mut &[][..]).unwrap(), None);
        for mut partial in [&[0][..], &[0, 2, 1][..]] {
            assert_eq!(
                read_tcp_message(&mut partial).unwrap_err().kind(),
                std::io::ErrorKind::UnexpectedEof
            );
        }
    }

    #[test]
    fn missing_site_or_unauthorized_upstream_falls_back_locally() {
        use crate::proxy::{profile::Profile, remote_dns::RemoteDns};
        let config = fixture();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut service = DnsService::new(&config, &plan).unwrap();
        service.projection = Some(Default::default());
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        local
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let local_addr = local.local_addr().unwrap();
        service.upstreams = vec![local_addr];
        // Both a missing geo site and a policy naming only unauthorized
        // endpoints must fall back to the authorized local upstream. The
        // unauthorized endpoint is never contacted.
        for key in ["geosite:missing", "+.test"] {
            let yaml = format!("dns: {{nameserver-policy: {{'{key}': [192.0.2.199]}}}}");
            let profile = RemoteDns::parse(&Profile::parse(yaml.as_bytes()).unwrap()).unwrap();
            let mut packet = QUERY[..12].to_vec();
            write_name(&mut packet, &[b"api".to_vec(), b"test".to_vec()]);
            packet.extend([0, 1, 0, 1]);
            let responder = std::thread::spawn({
                let local = local.try_clone().unwrap();
                move || {
                    let mut buf = [0; 512];
                    let (n, peer) = local.recv_from(&mut buf).unwrap();
                    buf[2] = 0x81;
                    buf[3] = 0x80;
                    local.send_to(&buf[..n], peer).unwrap();
                }
            });
            let response = service
                .forward_with_profiles(None, DnsTransport::Udp, &packet, || {
                    (vec![Arc::new(profile)], Default::default())
                })
                .unwrap();
            responder.join().unwrap();
            assert_eq!(response.reply[3] & 15, 0);
            assert_eq!(response.upstream, Some(local_addr));
        }
        let counters = service.counters();
        assert_eq!(counters.remote_policy_unresolved, 1);
        assert_eq!(counters.remote_policy_unauthorized, 1);
        assert_eq!(counters.upstream_attempts, 2);
        assert_eq!(counters.servfail, 0);
        assert_eq!(counters.rejected, 0);
    }
    #[test]
    fn subscription_policy_is_scoped_and_cache_isolated() {
        use crate::proxy::{profile::Profile, remote_dns::RemoteDns};
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        let selected = UdpSocket::bind("127.0.0.1:0").unwrap();
        let selected_addr = selected.local_addr().unwrap();
        let mut config = fixture();
        config.dns.cache_entries = 16;
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut service = DnsService::new(&config, &plan).unwrap();
        service.projection = Some(Default::default());
        service.upstreams = vec![local.local_addr().unwrap(), selected_addr];
        let yaml = format!(
            "hosts: {{host.home.arpa: 192.0.2.99, other.test: 192.0.2.88}}\ndns: {{nameserver-policy: {{api.test: [192.0.2.3, \"{selected_addr}\"]}}}}"
        );
        let profile =
            Arc::new(RemoteDns::parse(&Profile::parse(yaml.as_bytes()).unwrap()).unwrap());
        let ask = |name: &str, on: bool| {
            let mut packet = QUERY[..12].to_vec();
            let labels = name
                .split('.')
                .map(|s| s.as_bytes().to_vec())
                .collect::<Vec<_>>();
            write_name(&mut packet, &labels);
            packet.extend([0, 1, 0, 1]);
            service
                .forward_with_profiles(None, DnsTransport::Udp, &packet, || {
                    (
                        if on { vec![profile.clone()] } else { vec![] },
                        Default::default(),
                    )
                })
                .unwrap()
        };
        assert_eq!(ask("host.home.arpa", true).reply.last(), Some(&1));
        assert_eq!(ask("other.test", true).reply.last(), Some(&88));
        let server = std::thread::spawn(move || {
            for (socket, n) in [(local, 1), (selected, 2)] {
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut packet = [0; 512];
                let (len, peer) = socket.recv_from(&mut packet).unwrap();
                let mut reply = packet[..len].to_vec();
                reply[2] = 0x81;
                reply[3] = 0x80;
                reply[7] = 1;
                reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, n]);
                socket.send_to(&reply, peer).unwrap();
            }
        });
        let mut packet = QUERY[..12].to_vec();
        write_name(&mut packet, &[b"api".to_vec(), b"test".to_vec()]);
        packet.extend([0, 1, 0, 1]);
        for peer in [
            service.listen.ip(),
            "127.0.0.1".parse().unwrap(),
            "::1".parse().unwrap(),
        ] {
            let answer = service
                .forward_with_profiles(Some(peer), DnsTransport::Udp, &packet, || {
                    panic!("gateway consulted subscription DNS")
                })
                .unwrap();
            assert_eq!(answer.reply.last(), Some(&1));
        }
        assert_eq!(ask("api.test", false).reply.last(), Some(&1));
        assert_eq!(ask("api.test", true).upstream, Some(selected_addr));
        assert_eq!(ask("api.test", false).reply.last(), Some(&1));
        server.join().unwrap();
    }
    #[test]
    fn zone_view_gap_falls_back_to_local_recursion() {
        let config = configured(
            r#"zone "private.test" {
                ttl 60
                client "10.14.0.100/32"
                record "host" { type "A"; value "192.0.2.12" }
            }"#,
        );
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut service = DnsService::new(&config, &plan).unwrap();
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        local
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let local_addr = local.local_addr().unwrap();
        service.upstreams = vec![local_addr];
        service.timeout = Duration::from_secs(2);
        let mut packet = QUERY[..12].to_vec();
        write_name(
            &mut packet,
            &[b"host".to_vec(), b"private".to_vec(), b"test".to_vec()],
        );
        packet.extend([0, 1, 0, 1]);
        let answer = |sock: &UdpSocket| {
            std::thread::spawn({
                let sock = sock.try_clone().unwrap();
                move || {
                    let mut buf = [0; 512];
                    let (n, peer) = sock.recv_from(&mut buf).unwrap();
                    let mut reply = buf[..n].to_vec();
                    reply[2] = 0x81;
                    reply[3] = 0x80;
                    reply[7] = 1;
                    reply.extend_from_slice(&[
                        0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 50,
                    ]);
                    sock.send_to(&reply, peer).unwrap();
                }
            })
        };
        // The client with a matching view is answered authoritatively.
        let reply = service
            .handle_query_from("10.14.0.100".parse().unwrap(), DnsTransport::Udp, &packet)
            .unwrap();
        assert_eq!(reply[3] & 15, 0);
        assert!(reply.ends_with(&[192, 0, 2, 12]));
        assert_eq!(service.counters().zone_view_fallback, 0);
        assert_eq!(service.counters().authoritative, 1);
        // The peer without a view is not refused and never sees the parent
        // view: it falls back to the authorized local upstream and is counted.
        let responder = answer(&local);
        let reply = service
            .handle_query_from("10.14.0.101".parse().unwrap(), DnsTransport::Udp, &packet)
            .unwrap();
        responder.join().unwrap();
        assert_eq!(reply[3] & 15, 0);
        assert!(reply.ends_with(&[192, 0, 2, 50]));
        let counters = service.counters();
        assert_eq!(counters.zone_view_fallback, 1);
        assert_eq!(counters.rejected, 0);
        assert_eq!(counters.upstream_attempts, 1);
    }
    #[test]
    fn zone_view_gap_and_unauthorized_policy_both_fall_back_locally() {
        use crate::proxy::{profile::Profile, remote_dns::RemoteDns};
        let config = configured(
            r#"zone "private.test" {
                ttl 60
                client "10.14.0.100/32"
                record "host" { type "A"; value "192.0.2.12" }
            }"#,
        );
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let mut service = DnsService::new(&config, &plan).unwrap();
        service.projection = Some(Default::default());
        let local = UdpSocket::bind("127.0.0.1:0").unwrap();
        let policy = UdpSocket::bind("127.0.0.1:0").unwrap();
        local
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        policy.set_nonblocking(true).unwrap();
        let local_addr = local.local_addr().unwrap();
        let policy_addr = policy.local_addr().unwrap();
        // The policy endpoint is deliberately not in the local upstream list,
        // so it is unauthorized and must never be contacted. Both the shadowed
        // view and the policy gap degrade to the same authorized local upstream.
        service.upstreams = vec![local_addr];
        service.timeout = Duration::from_secs(2);
        let yaml = format!("dns: {{nameserver-policy: {{'+.private.test': ['{policy_addr}']}}}}");
        let profile =
            Arc::new(RemoteDns::parse(&Profile::parse(yaml.as_bytes()).unwrap()).unwrap());
        let mut packet = QUERY[..12].to_vec();
        write_name(
            &mut packet,
            &[b"host".to_vec(), b"private".to_vec(), b"test".to_vec()],
        );
        packet.extend([0, 1, 0, 1]);
        let responder = std::thread::spawn({
            let local = local.try_clone().unwrap();
            move || {
                let mut buf = [0; 512];
                let (n, peer) = local.recv_from(&mut buf).unwrap();
                let mut reply = buf[..n].to_vec();
                reply[2] = 0x81;
                reply[3] = 0x80;
                reply[7] = 1;
                reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 50]);
                local.send_to(&reply, peer).unwrap();
            }
        });
        let reply = service
            .forward_with_profiles(
                Some("10.14.0.101".parse().unwrap()),
                DnsTransport::Udp,
                &packet,
                || (vec![profile.clone()], Default::default()),
            )
            .unwrap();
        responder.join().unwrap();
        assert_eq!(reply.reply[3] & 15, 0);
        assert_eq!(reply.upstream, Some(local_addr));
        let counters = service.counters();
        assert_eq!(counters.zone_view_fallback, 1);
        assert_eq!(counters.remote_policy_unauthorized, 1);
        assert_eq!(counters.upstream_attempts, 1);
        let mut buf = [0; 512];
        assert_eq!(
            policy.recv_from(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn cd_bypasses_cache_and_clears_upstream_ad() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let forwarder = DnsService {
            projection: None,
            validator: None,
            tls: Default::default(),
            responses: Vec::new(),
            fixed_ttl: Vec::new(),
            stale_if_timeout: 0,
            max_reply_ttl: None,
            routes: Default::default(),
            zones: zone::Zones::new(&[]).unwrap(),
            cache: Mutex::new(cache::DnsCache::new(16)),
            listen: "127.0.0.1:0".parse().unwrap(),
            upstreams: vec![udp.local_addr().unwrap()],
            learned_devices: Default::default(),
            timeout: Duration::from_secs(2),
            counters: Arc::default(),
        };
        let server = std::thread::spawn(move || {
            for n in 1..=2 {
                let mut packet = [0; 512];
                let (size, peer) = udp.recv_from(&mut packet).unwrap();
                assert_ne!(packet[3] & 0x10, 0);
                let mut reply = packet[..size].to_vec();
                reply[2] = 0x81;
                reply[3] = 0xa0;
                reply[7] = 1;
                reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, n]);
                udp.send_to(&reply, peer).unwrap();
            }
        });
        let mut query = QUERY;
        query[3] = 0x30;
        for n in 1..=2 {
            let reply = forwarder.forward(DnsTransport::Udp, &query).unwrap().reply;
            assert_eq!(reply[3], 0x90);
            assert_eq!(reply.last(), Some(&n));
        }
        server.join().unwrap();
        assert_eq!(forwarder.counters().cache_entries, 0);
    }

    #[test]
    fn upstream_ad_is_cleared_on_udp_and_cached_tcp_replies() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = udp.local_addr().unwrap();
        let forwarder = DnsService {
            projection: None,
            validator: None,
            tls: Default::default(),
            responses: Vec::new(),
            fixed_ttl: Vec::new(),
            stale_if_timeout: 0,
            max_reply_ttl: None,
            routes: Default::default(),
            zones: zone::Zones::new(&[]).unwrap(),
            cache: Mutex::new(cache::DnsCache::new(16)),
            listen: "127.0.0.1:0".parse().unwrap(),
            upstreams: vec![address],
            learned_devices: Default::default(),
            timeout: Duration::from_secs(2),
            counters: Arc::default(),
        };
        let server = std::thread::spawn(move || {
            let mut packet = [0; 512];
            let (size, peer) = udp.recv_from(&mut packet).unwrap();
            let mut reply = packet[..size].to_vec();
            reply[2] = 0x85; // upstream AA is not local authority
            reply[3] = 0xa0; // RA + AD
            reply[7] = 1;
            reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 1]);
            udp.send_to(&reply, peer).unwrap();
        });
        for transport in [DnsTransport::Udp, DnsTransport::Tcp] {
            let result = forwarder.forward(transport, &QUERY).unwrap();
            assert_eq!(result.reply[2], 0x81);
            assert_eq!(result.reply[3], 0x80);
        }
        server.join().unwrap();
        assert_eq!(forwarder.counters().cache_hits, 1);
    }

    #[test]
    fn tcp_client_gets_complete_retry_or_servfail_if_tcp_is_also_truncated() {
        for truncated in [false, true] {
            let (udp, tcp) = dns_socket_pair();
            let address = udp.local_addr().unwrap();
            let forwarder = DnsService {
                projection: None,
                validator: None,
                tls: Default::default(),
                responses: Vec::new(),
                fixed_ttl: Vec::new(),
                stale_if_timeout: 0,
                max_reply_ttl: None,
                routes: Default::default(),
                zones: zone::Zones::new(&[]).unwrap(),
                cache: Mutex::new(cache::DnsCache::new(16)),
                listen: "127.0.0.1:0".parse().unwrap(),
                upstreams: vec![address],
                learned_devices: vec![(address, "missing/if".into()), (address, "lo".into())],
                timeout: Duration::from_secs(2),
                counters: Arc::default(),
            };
            let server = std::thread::spawn(move || {
                let mut packet = [0; 512];
                let (size, peer) = udp.recv_from(&mut packet).unwrap();
                assert_eq!(packet[..size], QUERY);
                packet[2] |= 0x82;
                udp.send_to(&packet[..size], peer).unwrap();
                let (mut stream, _) = tcp.accept().unwrap();
                assert_eq!(read_tcp_message(&mut stream).unwrap().unwrap(), QUERY);
                if !truncated {
                    packet[2] &= !2;
                    packet[3] |= 0x20;
                }
                stream.write_all(&tcp_message(&packet[..size])).unwrap();
            });
            let result = forwarder.forward(DnsTransport::Tcp, &QUERY).unwrap();
            assert_eq!(forwarder.counters().upstream_attempts, 2);
            assert_eq!(forwarder.counters().tcp_fallback, 1);
            assert_eq!(result.reply[2] & 2, 0);
            assert_eq!(result.reply[3] & 0x20, 0);
            assert_eq!(
                result.reply[3] & 15,
                if truncated { RCODE_SERVFAIL } else { 0 }
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn extended_rcode_with_low_bits_two_is_not_servfail() {
        let mut reply = QUERY.to_vec();
        reply[2] |= 0x80;
        reply[3] = 2;
        reply[11] = 1;
        reply.extend_from_slice(&[0, 0, 41, 2, 0, 1, 0, 0, 0, 0, 0]);
        assert!(!is_servfail(&reply));
    }

    #[test]
    fn upstream_servfail_retries_but_nxdomain_is_final() {
        for (rcode, expected) in [(RCODE_SERVFAIL, 1), (3, 0)] {
            let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
            let secondary = UdpSocket::bind("127.0.0.1:0").unwrap();
            let upstreams = vec![
                primary.local_addr().unwrap(),
                secondary.local_addr().unwrap(),
            ];
            let forwarder = DnsService {
                projection: None,
                validator: None,
                tls: Default::default(),
                responses: Vec::new(),
                fixed_ttl: Vec::new(),
                stale_if_timeout: 0,
                max_reply_ttl: None,
                learned_devices: Default::default(),
                routes: Default::default(),
                zones: zone::Zones::new(&[]).unwrap(),
                cache: Mutex::new(cache::DnsCache::new(16)),
                listen: "127.0.0.1:0".parse().unwrap(),
                upstreams,
                timeout: Duration::from_secs(1),
                counters: Arc::default(),
            };
            let server = std::thread::spawn(move || {
                for (socket, code) in [(primary, rcode), (secondary, 0)]
                    .into_iter()
                    .take(expected + 1)
                {
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut packet = [0; 512];
                    let (size, peer) = socket.recv_from(&mut packet).unwrap();
                    assert_eq!(packet[..size], QUERY);
                    packet[2] |= 0x80;
                    packet[3] = code;
                    socket.send_to(&packet[..size], peer).unwrap();
                }
            });
            let result = forwarder.forward(DnsTransport::Udp, &QUERY).unwrap();
            assert_eq!(result.upstream, Some(forwarder.upstreams[expected]));
            assert_eq!(forwarder.counters().forwarded, 1);
            let stats = forwarder.counters();
            assert_eq!(stats.cache_misses, 1);
            assert_eq!(stats.upstream_attempts, expected as u64 + 1);
            assert_eq!(stats.upstream_failures, expected as u64);
            assert_eq!(stats.timeout, 0);
            server.join().unwrap();
        }
    }
}
