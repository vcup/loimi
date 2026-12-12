//! Transparent DNS forwarding.
//!
//! The forwarder does not rewrite the client's query: the transaction ID, the
//! question name and the question type are part of the client's contract with its
//! resolver, and a forwarder that mutates them is indistinguishable from a cache
//! poisoning surface. Instead every response is validated against the query
//! before it is returned:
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
//! `AD` is never *set* here, and for exactly one reason: this slice validates no
//! signature, so a locally synthesised `AD` would fabricate a security result it
//! never computed. That reason does **not** apply to an `AD` the upstream set.
//! RFC 4035 §3.2.3 makes `AD` a claim about the RRsets in the response, and a
//! forwarder that changes neither the RRsets nor their signatures has no standing
//! to withdraw that claim. Two properties follow from this and are enforced
//! below: the two UDP paths — passthrough and truncation — carry the **same** `AD`
//! the upstream sent, and a truncated answer keeps it too. "The answer is
//! incomplete" is what `TC=1` says; `AD` says "these RRsets are authentic", and
//! truncation removes whole records without touching the authenticity of the ones
//! that remain. Clearing `AD` on truncation would make a validating client believe
//! its upstream verified nothing — this file used to do that and it was wrong.

use crate::{Error, config::Config, lan::plan::LanPlan};
use serde::Serialize;
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, UdpSocket},
    sync::{
        Arc,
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
    /// `forwarded`, `servfail`, `formerr`, `notimp`, or `badvers`.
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
    /// Returns the datagram or TCP-stream payload to send back to the client.
    fn handle_query(&self, transport: DnsTransport, query: &[u8]) -> Result<Vec<u8>, Error>;
}

/// Readable counters for status surfaces.
///
/// `rejected` counts client frames this forwarder refused to forward. That includes
/// both frames it answered locally with `FORMERR`/`NOTIMP` (RFC 1035 §4.1.1) and
/// frames it had to drop because they carried no transaction to answer; the field
/// set stays as it was so this status surface keeps its published shape. Which of
/// the two happened for a given frame is on [`DnsOutcome::outcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct DnsCounters {
    pub forwarded: u64,
    pub servfail: u64,
    /// Client frames refused to forward: answered locally with an error rcode, or
    /// dropped when there was no transaction to answer.
    pub rejected: u64,
    pub tcp_fallback: u64,
    pub timeout: u64,
}

pub struct DnsForwarder {
    listen: SocketAddr,
    upstreams: Vec<SocketAddr>,
    timeout: Duration,
    counters: Arc<AtomicCounters>,
}

#[derive(Default)]
struct AtomicCounters {
    forwarded: AtomicU64,
    servfail: AtomicU64,
    rejected: AtomicU64,
    tcp_fallback: AtomicU64,
    timeout: AtomicU64,
}

impl AtomicCounters {
    fn snapshot(&self) -> DnsCounters {
        DnsCounters {
            forwarded: self.forwarded.load(Ordering::Relaxed),
            servfail: self.servfail.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            tcp_fallback: self.tcp_fallback.load(Ordering::Relaxed),
            timeout: self.timeout.load(Ordering::Relaxed),
        }
    }
}

impl DnsForwarder {
    /// Builds the forwarder from the plan's listen/upstream/timeout fields. The
    /// `config` argument is accepted so the caller cannot accidentally forward
    /// to the management resolver's upstreams when `[lan].dns_upstreams` differ.
    pub fn new(config: &Config, plan: &LanPlan) -> Result<Self, Error> {
        config
            .validate()
            .map_err(|_| Error::new("config_validation", "configuration is invalid"))?;
        if plan.dns_upstreams().is_empty() {
            return Err(
                Error::new("lan_dns", "at least one LAN DNS upstream is required")
                    .with_kind("upstream_missing"),
            );
        }
        Ok(Self {
            listen: plan.dns_listen(),
            upstreams: plan.dns_upstreams().to_vec(),
            timeout: plan.dns_timeout(),
            counters: Arc::new(AtomicCounters::default()),
        })
    }

    /// The address this forwarder is configured to listen on (`lan.dns_listen`).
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
        self.counters.snapshot()
    }

    /// Forwards one query. A frame with no addressable transaction is an `Err`;
    /// every other outcome is a reply for the client, so a malformed-but-locatable
    /// query still receives `FORMERR` or `NOTIMP` rather than silence.
    pub fn forward(&self, transport: DnsTransport, query: &[u8]) -> Result<DnsOutcome, Error> {
        let started = Instant::now();
        let question = match validate_query(query) {
            Ok(question) => question,
            Err(refusal) => return self.refuse(query, refusal, started),
        };
        let mut last_error: Option<Error> = None;
        for upstream in &self.upstreams {
            let upstream = *upstream;
            match exchange(upstream, query, &question, self.timeout, &self.counters) {
                Ok(reply) => {
                    self.counters.forwarded.fetch_add(1, Ordering::Relaxed);
                    return Ok(DnsOutcome {
                        outcome: "forwarded",
                        upstream: Some(upstream),
                        elapsed_ms: started.elapsed().as_millis() as u64,
                        // Only UDP has a payload-size contract to honour; a TCP
                        // answer is bounded by the 16-bit length field (§4.2.2).
                        reply: match transport {
                            DnsTransport::Udp => fit_to_client(query, reply),
                            DnsTransport::Tcp => reply,
                        },
                    });
                }
                Err(error) => {
                    tracing::warn!(%upstream, error = %error, "LAN DNS upstream failed");
                    if error.kind() == Some("timeout") {
                        self.counters.timeout.fetch_add(1, Ordering::Relaxed);
                    }
                    last_error = Some(error);
                }
            }
        }
        self.counters.servfail.fetch_add(1, Ordering::Relaxed);
        let reason = last_error
            .as_ref()
            .map(|error| error.kind().unwrap_or("transport_error"))
            .unwrap_or("no_upstream");
        let reply = self.local_reply(query, RCODE_SERVFAIL, Some(&question), reason);
        Ok(DnsOutcome {
            outcome: "servfail",
            upstream: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
            reply,
        })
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
        let reply = self.local_reply(query, rcode, refusal.question.as_ref(), refusal.message);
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
    /// module docs. `AD` is clear — and here clearing it is *correct*, not a
    /// convenience: this reply is not the upstream's answer at all, it is one this
    /// forwarder invented because it never got (or never accepted) an answer, so
    /// there is no upstream security result to preserve. A forwarded answer is a
    /// different case and keeps the upstream's `AD` (see `fit_to_client`).
    ///
    /// The question is echoed when it could be read, so the client can match the
    /// reply (it must also match on ID), and an `OPT` is echoed when — and only
    /// when — the client sent one.
    ///
    /// A frame too short to hold a header yields an empty `Vec`: the caller
    /// counted it as dropped, and a fabricated transaction ID would be worse than
    /// silence.
    fn local_reply(
        &self,
        query: &[u8],
        rcode: u8,
        question: Option<&Question>,
        _reason: &str,
    ) -> Vec<u8> {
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

impl DnsHandler for DnsForwarder {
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
/// `AD` and `CD` are **copied from the upstream response untouched**, on the
/// truncated path exactly as on the passthrough path (see the module docs). The one
/// bit this function sets is `TC`, and the one thing it rewrites is the section
/// counts — both are statements about *this* message's completeness, which is the
/// only question a forwarder is entitled to answer. A truncated reply is still the
/// upstream's answer for the RRsets it kept: `TC=1` already tells the client the
/// answer is partial, so clearing `AD` would add a second, false signal ("nobody
/// verified this") to the true one.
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
    // `AD` and `CD` are *not* touched: they describe the upstream's answer and
    // this client's request respectively, and neither changed here.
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

fn exchange(
    upstream: SocketAddr,
    query: &[u8],
    question: &Question,
    timeout: Duration,
    counters: &AtomicCounters,
) -> Result<Vec<u8>, Error> {
    let xid = u16::from_be_bytes([query[0], query[1]]);
    let udp = udp_exchange(upstream, query, timeout)?;
    match udp {
        Some(response) => {
            validate_response(&response, xid, question)?;
            Ok(response)
        }
        None => {
            counters.tcp_fallback.fetch_add(1, Ordering::Relaxed);
            let response = tcp_exchange(upstream, query, timeout)?;
            validate_response(&response, xid, question)?;
            Ok(response)
        }
    }
}

/// Returns `Ok(None)` when the upstream set `TC=1`, which requires TCP retry.
fn udp_exchange(
    upstream: SocketAddr,
    query: &[u8],
    timeout: Duration,
) -> Result<Option<Vec<u8>>, Error> {
    let bind = if upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind).map_err(transport)?;
    socket.set_read_timeout(Some(timeout)).map_err(transport)?;
    socket.set_write_timeout(Some(timeout)).map_err(transport)?;
    socket.connect(upstream).map_err(transport)?;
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
    let xid = u16::from_be_bytes([query[0], query[1]]);
    if size >= 4 && u16::from_be_bytes([datagram[0], datagram[1]]) != xid {
        return Err(refused("dns_response", "DNS transaction ID mismatch"));
    }
    if size >= 4 && datagram[2] & 0x80 == 0 {
        return Err(refused("dns_response", "DNS message is not a response"));
    }
    if size >= 4 && datagram[2] & 0x02 != 0 {
        // The truncated payload only signals "retry over TCP"; it is never sent
        // to the client because it cannot carry the full answer.
        return Ok(None);
    }
    Ok(Some(datagram))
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
    match stream.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut message = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut message)?;
    Ok(Some(message))
}

fn tcp_exchange(upstream: SocketAddr, query: &[u8], timeout: Duration) -> Result<Vec<u8>, Error> {
    let address = match upstream {
        SocketAddr::V4(value) => SocketAddr::new(IpAddr::V4(*value.ip()), value.port()),
        SocketAddr::V6(value) => SocketAddr::new(IpAddr::V6(*value.ip()), value.port()),
    };
    let mut stream = TcpStream::connect_timeout(&address, timeout).map_err(transport)?;
    stream.set_read_timeout(Some(timeout)).map_err(transport)?;
    stream.set_write_timeout(Some(timeout)).map_err(transport)?;
    stream.write_all(&tcp_message(query)).map_err(transport)?;
    match read_tcp_message(&mut stream).map_err(transport)? {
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
