//! DHCPv4 responder over the durable lease book.
//!
//! The responder is pure with respect to sockets: it consumes a BOOTP frame and
//! returns the reply frame plus a named event. Transport binding belongs to the
//! runtime seam, which keeps packet semantics testable byte-for-byte.
//!
//! Failure policy: a malformed frame produces `malformed` and no reply; a REQUEST
//! for an address the book cannot honour produces NAK; a frame naming another
//! DHCP server as its target produces `other_server` and no reply. Nothing here
//! fabricates a lease.
//!
//! # Relayed frames (`giaddr`)
//!
//! This slice serves one subnet and does not implement the BOOTP relay role:
//! `lan` names one interface and one pool, and RFC 2131 §4.3.1 derives the
//! address to offer from "the subnet from which the message was received (if
//! 'giaddr' is 0) or on the address of the relay agent that forwarded the message
//! ('giaddr' when not 0)". A single-pool slice has no defensible answer for the
//! second case — it would hand a client behind a relay an address from this
//! gateway's own subnet — so a frame with a non-zero `giaddr` is refused by name
//! (`relay_unsupported`) with no reply at all.
//!
//! Refusing beats answering for a specific reason taken from RFC 2131 §4.1: "If
//! the 'giaddr' field in a DHCP message from a client is non-zero, the server
//! sends any return messages to the 'DHCP server' port on the BOOTP relay agent
//! whose address appears in 'giaddr'." A slice that is not serving the relayed
//! subnet has nothing to send to that relay, and the one thing it must *not* do is
//! fall through to the `ciaddr` rule — that rule is the `giaddr = 0` case, so
//! answering there would unicast a lease to an address on a network this server
//! does not administer. Both halves are enforced: this module refuses the frame,
//! and `runtime::reply_target` orders its lookup `giaddr` first so no future path
//! can reach the `ciaddr` branch with a relayed frame.
//!
//! # Observability of the refusals
//!
//! Four outcomes deliberately send nothing (`silent`, `quarantined`,
//! `other_server`, `relay_unsupported`). `DhcpHandler` returns only the reply
//! bytes, so the `event`/`client`/`detail` triple would never leave this module —
//! an operator would see a counter move and nothing else. RFC 1542 §1.2 asks that a
//! silently discarded message still be recorded, and a count alone cannot answer
//! "which client, and why". [`DhcpService::handle`] therefore emits one `tracing`
//! event per refused frame carrying `event`, `client` and `detail`, at a level the
//! shipped `RUST_LOG` default (`info`) actually shows.

use crate::{
    Error,
    lan::{
        leases::{LeaseBook, RequestOutcome, RequestPath},
        plan::LanPlan,
    },
};
use serde::Serialize;
use std::net::Ipv4Addr;

const BOOTREQUEST: u8 = 1;
const BOOTREPLY: u8 = 2;
const HARDWARE_ETHERNET: u8 = 1;
const MAC_LEN: u8 = 6;
const FRAME_LEN: usize = 240;
const MAGIC_COOKIE: [u8; 4] = [0x63, 0x82, 0x53, 0x63];

const OPTION_PAD: u8 = 0;
const OPTION_END: u8 = 255;
const OPTION_SUBNET_MASK: u8 = 1;
const OPTION_ROUTER: u8 = 3;
const OPTION_DNS: u8 = 6;
const OPTION_HOSTNAME: u8 = 12;
const OPTION_REQUESTED_ADDRESS: u8 = 50;
const OPTION_LEASE_TIME: u8 = 51;
const OPTION_MESSAGE_TYPE: u8 = 53;
const OPTION_SERVER_IDENTIFIER: u8 = 54;
const OPTION_MESSAGE: u8 = 56;
const OPTION_CLIENT_IDENTIFIER: u8 = 61;

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const DECLINE: u8 = 4;
const ACK: u8 = 5;
const NAK: u8 = 6;
const RELEASE: u8 = 7;

/// Operator-facing packet counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct DhcpCounters {
    pub discover: u64,
    pub request: u64,
    pub decline: u64,
    pub release: u64,
    pub offers: u64,
    pub acks: u64,
    pub naks: u64,
    pub other_server: u64,
    pub malformed: u64,
    pub lease_errors: u64,
    /// DISCOVERs dropped because the client is under an active quarantine.
    pub quarantined: u64,
    /// REQUESTs this server deliberately did not answer.
    ///
    /// RFC 2131 §4.3.2 makes silence a **MUST**, not a failure, for an INIT-REBOOT
    /// client this server has no record of ("necessary for peaceful coexistence of
    /// non-communicating DHCP servers on the same wire") and, by the same reasoning,
    /// for a RENEWING/REBINDING client whose `ciaddr` it cannot attribute to one of
    /// its own bindings. RFC 1542 §1.2 says a silently discarded message SHOULD
    /// still be recorded in a statistics counter, and the operator has to be able
    /// to tell this apart from `naks` (the client *was* told) and from `malformed`
    /// (the server faulted).
    pub silent: u64,
}

/// One handled frame. `reply` is `None` when the frame must be ignored.
#[derive(Debug)]
pub struct DhcpOutcome {
    pub event: &'static str,
    pub client: Option<String>,
    pub address: Option<Ipv4Addr>,
    pub reply: Option<Vec<u8>>,
    pub detail: Option<String>,
}

impl DhcpOutcome {
    fn event(event: &'static str) -> Self {
        Self {
            event,
            client: None,
            address: None,
            reply: None,
            detail: None,
        }
    }
}

/// Transport seam used by the runtime: a decoded frame is itself the input.
pub trait DhcpHandler: Send + Sync {
    fn interface(&self) -> Option<&str> {
        None
    }
    /// Returns the reply frame to send, or `None` when the frame is ignored.
    fn handle_frame(&self, frame: &[u8], now_seconds: u64) -> Result<Option<Vec<u8>>, Error>;
}

#[derive(Clone)]
pub struct DhcpService {
    book: LeaseBook,
    plan: LanPlan,
    counters: std::sync::Arc<std::sync::Mutex<DhcpCounters>>,
    /// Whether a LAN DNS listener actually bound this start.
    ///
    /// RFC 2131 §4.3.1 option 6 names the resolver the client should use. A
    /// resolver that did not bind must not be advertised: when this is `false`
    /// the reply omits option 6 (the router option still gives the gateway).
    /// Defaults to `true` so a standalone/unit handler keeps the full option set;
    /// `LanService` sets it from the bind summary on every start.
    /// Shared like `counters`, because the runtime seam receives `Arc<dyn
    /// DhcpHandler>`: the service is in an `Arc` before it knows whether a DNS
    /// listener bound, so the flag is set through interior mutability.
    dns_advertised: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

struct ParsedFrame<'a> {
    message_type: u8,
    mac: [u8; 6],
    client: String,
    /// The verbatim option 61 value, when the client sent one.
    ///
    /// RFC 6842 §3 makes the server's echo obligation conditional on exactly this
    /// fact, so the *bytes* are kept, not a rendering of them: "unaltered" means
    /// byte-for-byte, including a length a normaliser would trim.
    client_identifier: Option<Vec<u8>>,
    xid: [u8; 4],
    flags: u16,
    /// RFC 2131 §4.1: "Relay agent IP address". Non-zero means a BOOTP relay
    /// forwarded this frame from another subnet; zero means the client is on this
    /// server's own subnet. It decides the reply *destination* and, for this
    /// single-pool slice, whether the frame is served at all.
    giaddr: Ipv4Addr,
    hostname: Option<String>,
    requested: Option<Ipv4Addr>,
    server_identifier: Option<Ipv4Addr>,
    _raw: &'a [u8],
}

impl std::fmt::Debug for DhcpService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DhcpService")
            .field("lan_cidr", &self.plan.lan_cidr())
            .finish()
    }
}

impl DhcpService {
    pub fn new(book: LeaseBook, plan: LanPlan) -> Result<Self, Error> {
        // The book already validated the pool against the plan when opened; this
        // guards the case where a caller builds the two independently.
        let pool = book.pool()?;
        if pool != *plan.pool() {
            return Err(
                Error::new("lan_dhcp", "lease book pool does not match the LAN plan")
                    .with_kind("plan_mismatch"),
            );
        }
        Ok(Self {
            book,
            plan,
            counters: std::sync::Arc::new(std::sync::Mutex::new(DhcpCounters::default())),
            dns_advertised: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        })
    }

    /// Records whether a DNS listener actually bound for this start.
    ///
    /// Set only from the runtime's bind result. `false` omits option 6 from
    /// OFFER/ACK replies; it never changes option 3 (the gateway) or any lease
    /// handling. A later start on the same service updates this again.
    pub fn set_dns_advertised(&self, advertised: bool) {
        self.dns_advertised
            .store(advertised, std::sync::atomic::Ordering::Relaxed);
    }

    /// Convenience constructor that opens the book from the plan.
    pub fn from_plan(
        plan: &LanPlan,
        persistence: std::sync::Arc<dyn crate::lan::leases::LeasePersistence>,
    ) -> Result<(Self, crate::lan::leases::RestoreReport), Error> {
        let (book, report) = LeaseBook::load(
            plan.pool().clone(),
            persistence,
            plan.lease_seconds(),
            plan.offer_seconds(),
            plan.quarantine_seconds(),
            crate::lan::leases::unix_now(),
        )?;
        Ok((Self::new(book, plan.clone())?, report))
    }

    pub fn book(&self) -> &LeaseBook {
        &self.book
    }

    pub fn plan(&self) -> &LanPlan {
        &self.plan
    }

    pub fn counters(&self) -> DhcpCounters {
        self.counters
            .lock()
            .map(|counters| *counters)
            .unwrap_or_default()
    }

    fn bump(&self, update: impl FnOnce(&mut DhcpCounters)) {
        if let Ok(mut counters) = self.counters.lock() {
            update(&mut counters);
        }
    }

    /// Handles one frame. Errors are named; malformed input is not an error.
    pub fn handle(&self, frame: &[u8], now: u64) -> Result<DhcpOutcome, Error> {
        let outcome = self.handle_inner(frame, now)?;
        self.announce(&outcome);
        Ok(outcome)
    }

    /// Emits one `tracing` event for a frame this server answered with silence.
    ///
    /// `DhcpHandler::handle_frame` returns only the reply bytes, so without this
    /// every deliberate refusal would leave nothing behind but a counter. RFC 1542
    /// §1.2 asks that a discarded message still be recorded; a counter cannot say
    /// *which* client was dropped or *why*, which is the first question an operator
    /// diagnosing a client that never got a lease will ask.
    ///
    /// The level is `info` on purpose. The shipped `main` builds its filter with
    /// `EnvFilter::new("info")`, so anything quieter would be compiled out of the
    /// default production log — the very observability gap this closes. Only the
    /// four no-reply outcomes are announced; every other event already produced a
    /// frame on the wire, and logging those would be traffic accounting rather than
    /// fault reporting.
    fn announce(&self, outcome: &DhcpOutcome) {
        if outcome.reply.is_some() {
            return;
        }
        let client = outcome.client.as_deref().unwrap_or("unknown");
        let detail = outcome.detail.as_deref().unwrap_or("unspecified");
        let address = outcome
            .address
            .map(|address| address.to_string())
            .unwrap_or_else(|| "-".into());
        match outcome.event {
            "silent" => tracing::info!(
                lan = %self.plan.lan_cidr(),
                event = outcome.event,
                %client,
                %address,
                reason = detail,
                "DHCP REQUEST left unanswered: protocol silence (RFC 2131 §4.3.2)"
            ),
            "quarantined" => tracing::info!(
                lan = %self.plan.lan_cidr(),
                event = outcome.event,
                %client,
                %address,
                reason = detail,
                "DHCP DISCOVER dropped: client is under an active quarantine"
            ),
            "other_server" => tracing::info!(
                lan = %self.plan.lan_cidr(),
                event = outcome.event,
                %client,
                %address,
                reason = detail,
                "DHCP frame left unanswered: another server is named by the client"
            ),
            // `relay_unsupported` is not a counter of its own — the published
            // counter shape is fixed at twelve fields — so the log line is where
            // this refusal is visible by name.
            "relay_unsupported" => tracing::warn!(
                lan = %self.plan.lan_cidr(),
                event = outcome.event,
                %client,
                %address,
                reason = detail,
                "DHCP frame refused: a BOOTP relay forwarded it (giaddr != 0)"
            ),
            _ => {}
        }
    }

    fn handle_inner(&self, frame: &[u8], now: u64) -> Result<DhcpOutcome, Error> {
        let parsed = match parse_frame(frame) {
            Ok(parsed) => parsed,
            Err(reason) => {
                self.bump(|counters| counters.malformed += 1);
                let mut outcome = DhcpOutcome::event("malformed");
                outcome.detail = Some(reason);
                return Ok(outcome);
            }
        };
        // RFC 2131 §4.1 ties every reply for a relayed frame to the relay's own
        // address, and §4.3.1 ties the offered address to the relay's subnet.
        // This slice administers one subnet and implements no relay role, so it
        // refuses the frame by name and sends nothing. It must be checked *before*
        // the message-type dispatch so no branch — DISCOVER's offer, REQUEST's ACK
        // or NAK — can answer a relayed frame out of the `giaddr = 0` rules.
        if !parsed.giaddr.is_unspecified() {
            let mut outcome = DhcpOutcome::event("relay_unsupported");
            outcome.client = Some(parsed.client.clone());
            outcome.detail = Some(format!(
                "giaddr {} names a relay this single-subnet slice does not serve",
                parsed.giaddr
            ));
            return Ok(outcome);
        }
        match parsed.message_type {
            DISCOVER => self.handle_discover(&parsed, now),
            REQUEST => self.handle_request(&parsed, now),
            DECLINE => self.handle_decline(&parsed, now),
            RELEASE => self.handle_release(&parsed, now),
            other => {
                let mut outcome = DhcpOutcome::event("unsupported");
                outcome.detail = Some(format!("DHCP message type {other}"));
                Ok(outcome)
            }
        }
    }

    fn handle_discover(&self, parsed: &ParsedFrame<'_>, now: u64) -> Result<DhcpOutcome, Error> {
        self.bump(|counters| counters.discover += 1);
        let address = match self.book.offer(
            &parsed.client,
            &parsed.mac_text(),
            parsed.hostname.as_deref(),
            parsed.requested,
            now,
        ) {
            Ok(address) => address,
            // RFC 2131 §4.3.2: a server only sends NAK in reply to a REQUEST, so a
            // DISCOVER from a quarantined client is dropped with a named event.
            // Answering it would either promise an address the following REQUEST
            // must refuse, or send a NAK the protocol does not define here.
            Err(error) if error.kind() == Some("client_quarantined") => {
                self.bump(|counters| counters.quarantined += 1);
                let mut outcome = DhcpOutcome::event("quarantined");
                outcome.client = Some(parsed.client.clone());
                outcome.detail = Some("client_quarantined".into());
                return Ok(outcome);
            }
            Err(error) => {
                self.bump(|counters| counters.lease_errors += 1);
                let mut outcome = DhcpOutcome::event("lease_error");
                outcome.client = Some(parsed.client.clone());
                outcome.detail = Some(format!("{}: {}", error.stage(), error.message()));
                return Ok(outcome);
            }
        };
        self.bump(|counters| counters.offers += 1);
        let reply = self.build_reply(parsed, address, OFFER, self.plan.lease_seconds());
        Ok(DhcpOutcome {
            event: "offer",
            client: Some(parsed.client.clone()),
            address: Some(address),
            reply: Some(reply),
            detail: None,
        })
    }

    fn handle_request(&self, parsed: &ParsedFrame<'_>, now: u64) -> Result<DhcpOutcome, Error> {
        self.bump(|counters| counters.request += 1);
        // RFC 2131 §4.3.2: "If the DHCPREQUEST message contains a 'server
        // identifier' option, the message is in response to a DHCPOFFER message."
        // A server this message does not name is not addressed by it and must not
        // answer: two ACKs for one client is the failure this silence prevents.
        // Table 4 also makes option 54 a client-side MUST NOT in INIT-REBOOT,
        // RENEWING and REBINDING, so a 54 that is present is the SELECTING shape
        // even when its value happens to be this server.
        if let Some(server) = parsed.server_identifier
            && server != self.plan.gateway()
        {
            self.bump(|counters| counters.other_server += 1);
            let mut outcome = DhcpOutcome::event("other_server");
            outcome.client = Some(parsed.client.clone());
            outcome.detail = Some(format!("REQUEST targets server {server}"));
            return Ok(outcome);
        }
        let ciaddr = parsed.client_address();
        let (address, path) = match classify_request(parsed, ciaddr) {
            Ok(classified) => classified,
            Err(detail) => {
                self.bump(|counters| counters.malformed += 1);
                let mut outcome = DhcpOutcome::event("malformed");
                outcome.client = Some(parsed.client.clone());
                outcome.detail = Some(detail);
                return Ok(outcome);
            }
        };
        if !self.plan.pool().leaseable(address) {
            // A REQUEST naming an address this pool cannot lease is a wrong-network
            // or wrong-address observation on every path, and §4.3.2 makes the NAK
            // the SHOULD answer for both INIT-REBOOT and REBINDING.
            self.bump(|counters| counters.naks += 1);
            return Ok(DhcpOutcome {
                event: "nak",
                client: Some(parsed.client.clone()),
                address: Some(address),
                reply: Some(self.build_nak(parsed, "address_not_in_pool")),
                detail: Some("address_not_in_pool".into()),
            });
        }
        match self.book.request(
            &parsed.client,
            &parsed.mac_text(),
            parsed.hostname.as_deref(),
            address,
            path,
            now,
        ) {
            Ok(RequestOutcome::Ack { address, state }) => {
                self.bump(|counters| counters.acks += 1);
                let reply = self.build_reply(parsed, address, ACK, self.plan.lease_seconds());
                let mut outcome = DhcpOutcome {
                    event: "ack",
                    client: Some(parsed.client.clone()),
                    address: Some(address),
                    reply: Some(reply),
                    detail: None,
                };
                outcome.detail = Some(format!("lease state {state}"));
                Ok(outcome)
            }
            // `LeaseBook::request` reports a refusal as `Ok(Nak(reason))`, not as
            // an error: quarantine, an address held by another client, and a
            // quarantined address all arrive here and all count as `naks`.
            // Only `address_unavailable` and `lease_persist` come back as `Err`.
            Ok(RequestOutcome::Nak(reason)) => {
                self.bump(|counters| counters.naks += 1);
                Ok(DhcpOutcome {
                    event: "nak",
                    client: Some(parsed.client.clone()),
                    address: Some(address),
                    reply: Some(self.build_nak(parsed, reason)),
                    detail: Some(reason.to_owned()),
                })
            }
            // The protocol's silence, kept distinct from a NAK so an operator can
            // tell "this server has nothing to say" from "this server rejected you".
            // RFC 2131 §4.3.2 makes this a MUST for an unknown INIT-REBOOT client;
            // for an unknown renewing client it is the same duty by §4.3.2's own
            // reasoning ("the server SHOULD check 'ciaddr' for correctness") — this
            // server has no correctness to check and no binding to extend.
            Ok(RequestOutcome::Silent(reason)) => {
                self.bump(|counters| counters.silent += 1);
                let mut outcome = DhcpOutcome::event("silent");
                outcome.client = Some(parsed.client.clone());
                outcome.address = Some(address);
                outcome.detail = Some(reason.to_owned());
                Ok(outcome)
            }
            Err(error) => {
                self.bump(|counters| counters.lease_errors += 1);
                let mut outcome = DhcpOutcome::event("lease_error");
                outcome.client = Some(parsed.client.clone());
                outcome.address = Some(address);
                outcome.detail = Some(format!("{}: {}", error.stage(), error.message()));
                Ok(outcome)
            }
        }
    }

    fn handle_decline(&self, parsed: &ParsedFrame<'_>, now: u64) -> Result<DhcpOutcome, Error> {
        self.bump(|counters| counters.decline += 1);
        let Some(address) = parsed.requested else {
            self.bump(|counters| counters.malformed += 1);
            return Ok(DhcpOutcome::event("malformed"));
        };
        match self.book.decline(&parsed.client, address, now) {
            Ok(true) => Ok(DhcpOutcome {
                event: "declined",
                client: Some(parsed.client.clone()),
                address: Some(address),
                reply: None,
                detail: Some("address quarantined".into()),
            }),
            Ok(false) => Ok(DhcpOutcome {
                event: "declined_unknown_lease",
                client: Some(parsed.client.clone()),
                address: Some(address),
                reply: None,
                detail: Some("no matching live lease".into()),
            }),
            Err(error) => {
                self.bump(|counters| counters.lease_errors += 1);
                Err(error)
            }
        }
    }

    fn handle_release(&self, parsed: &ParsedFrame<'_>, _now: u64) -> Result<DhcpOutcome, Error> {
        self.bump(|counters| counters.release += 1);
        // RFC 2131 Table 5 puts 'requested IP address' at **MUST NOT** for
        // DHCPRELEASE, and §4.3.2's lease-identification sentence names the fields
        // that do identify it: "the client identifies the lease to be released with
        // its 'client identifier', or 'chaddr' and network address". So `ciaddr` is
        // authoritative here and an option 50 is a client defect this server must
        // not honour — honouring it would let a RELEASE free an address the client
        // never held while leaving the real lease bound.
        let address = parsed.client_address();
        if address.is_unspecified() {
            self.bump(|counters| counters.malformed += 1);
            let mut outcome = DhcpOutcome::event("malformed");
            outcome.client = Some(parsed.client.clone());
            outcome.detail = Some("RELEASE without ciaddr identifies no network address".into());
            return Ok(outcome);
        }
        if parsed.requested.is_some() {
            // Not fatal: the identity above is still unambiguous, so the release is
            // still applied. The defect is reported in the detail instead of being
            // silently absorbed, so an operator can see a client that breaks Table 5.
            let mut outcome = self.release_address(parsed, address)?;
            outcome.detail = Some(match outcome.detail {
                Some(detail) => format!("{detail}; RELEASE ignores option 50 (Table 5)"),
                None => "RELEASE ignores option 50 (Table 5)".into(),
            });
            return Ok(outcome);
        }
        self.release_address(parsed, address)
    }

    fn release_address(
        &self,
        parsed: &ParsedFrame<'_>,
        address: Ipv4Addr,
    ) -> Result<DhcpOutcome, Error> {
        match self.book.release(&parsed.client, address) {
            Ok(true) => Ok(DhcpOutcome {
                event: "released",
                client: Some(parsed.client.clone()),
                address: Some(address),
                reply: None,
                detail: None,
            }),
            Ok(false) => Ok(DhcpOutcome {
                event: "released_unknown_lease",
                client: Some(parsed.client.clone()),
                address: Some(address),
                reply: None,
                detail: Some("no matching live lease".into()),
            }),
            Err(error) => {
                self.bump(|counters| counters.lease_errors += 1);
                Err(error)
            }
        }
    }

    fn build_reply(
        &self,
        parsed: &ParsedFrame<'_>,
        address: Ipv4Addr,
        message_type: u8,
        lease_seconds: u64,
    ) -> Vec<u8> {
        let mut frame = self.boot_reply(parsed, parsed.flags);
        // RFC 2131 Table 3: 'ciaddr' in a DHCPOFFER is 0, and in a DHCPACK is
        // "'ciaddr' from DHCPREQUEST or 0". A RENEWING/REBINDING client is already
        // using that address and matches the ACK to its REQUEST by it, so the ACK
        // must carry it back rather than the all-zero default.
        let ciaddr = if message_type == ACK {
            parsed.client_address()
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        if !ciaddr.is_unspecified() {
            frame[12..16].copy_from_slice(&ciaddr.octets());
        }
        frame[16..20].copy_from_slice(&address.octets());
        let mut options = vec![
            OPTION_MESSAGE_TYPE,
            1,
            message_type,
            OPTION_SERVER_IDENTIFIER,
            4,
        ];
        options.extend_from_slice(&self.plan.gateway().octets());
        options.push(OPTION_LEASE_TIME);
        options.push(4);
        options.extend_from_slice(&(lease_seconds as u32).to_be_bytes());
        options.push(OPTION_SUBNET_MASK);
        options.push(4);
        options.extend_from_slice(&self.plan.pool().mask().octets());
        options.push(OPTION_ROUTER);
        options.push(4);
        options.extend_from_slice(&self.plan.gateway().octets());
        // A resolver that did not bind is not advertised: omitting option 6 is
        // the honest answer, because the only address this server could name is
        // its own DNS listener, which is not there.
        if self
            .dns_advertised
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            let dns = match self.plan.dns_listen().ip() {
                std::net::IpAddr::V4(address) => address,
                std::net::IpAddr::V6(_) => self.plan.gateway(),
            };
            options.push(OPTION_DNS);
            options.push(4);
            options.extend_from_slice(&dns.octets());
        }
        push_client_identifier(&mut options, parsed);

        options.push(OPTION_END);
        frame.extend_from_slice(&options);
        frame
    }

    /// The BOOTP header every reply shares: `op`, hardware, `xid`, `flags`, `chaddr`
    /// and the magic cookie.
    ///
    /// `flags` is passed in because Table 3 gives it one rule for all three replies
    /// ("'flags' from client ... message") while the *transport* destination rule in
    /// §4.1 is a different question that `runtime::reply_target` answers from the
    /// reply frame itself.
    ///
    /// `giaddr` is copied verbatim from the client frame because Table 3 gives it
    /// the same single rule for all three replies ("'giaddr' from client ... message").
    /// It is a copy, not a decision: a frame that reaches here has already passed the
    /// `giaddr != 0` refusal, so the value is always zero in practice. Copying it
    /// anyway keeps the reply honest about which frame it answers, and keeps the
    /// `reply_target` contract (read the reply, not the request) intact should the
    /// relay role ever arrive.
    fn boot_reply(&self, parsed: &ParsedFrame<'_>, flags: u16) -> Vec<u8> {
        let mut frame = vec![0u8; FRAME_LEN];
        frame[0] = BOOTREPLY;
        frame[1] = HARDWARE_ETHERNET;
        frame[2] = MAC_LEN;
        frame[4..8].copy_from_slice(&parsed.xid);
        frame[10..12].copy_from_slice(&flags.to_be_bytes());
        frame[24..28].copy_from_slice(&parsed.giaddr.octets());
        frame[28..34].copy_from_slice(&parsed.mac);
        frame[236..240].copy_from_slice(&MAGIC_COOKIE);
        frame
    }

    fn build_nak(&self, parsed: &ParsedFrame<'_>, reason: &str) -> Vec<u8> {
        // RFC 2131 Table 3: a DHCPNAK's 'flags' is "'flags' from client DHCPREQUEST
        // message", not a constant. The broadcast *destination* that §4.3.2 requires
        // comes from `yiaddr = 0` in `runtime::reply_target`, so copying the client's
        // flags here does not weaken the "broadcast the NAK" rule — it stops the
        // server from claiming the client asked for a broadcast it may not have.
        let mut frame = self.boot_reply(parsed, parsed.flags);
        let mut options = vec![OPTION_MESSAGE_TYPE, 1, NAK, OPTION_SERVER_IDENTIFIER, 4];
        options.extend_from_slice(&self.plan.gateway().octets());
        options.append(&mut option_string(OPTION_MESSAGE, reason));
        push_client_identifier(&mut options, parsed);
        options.push(OPTION_END);
        frame.extend_from_slice(&options);
        frame
    }
}

/// RFC 6842 §3: echo option 61 verbatim when the client sent one, and omit it when
/// it did not.
///
/// The obligation is conditional and both halves are MUSTs in that RFC's
/// replacement of the RFC 2131 Table 3 row ("Client identifier (if sent by
/// client) MUST / MUST / MUST", "Client identifier (if not sent by client) MUST
/// NOT / MUST NOT / MUST NOT"). It is conditional on the *client's* frame and not
/// on the parameter request list, so no PRL check belongs here.
fn push_client_identifier(options: &mut Vec<u8>, parsed: &ParsedFrame<'_>) {
    let Some(value) = parsed.client_identifier.as_deref() else {
        return;
    };
    // The parser already refused values shorter than the RFC 2132 §9.14 minimum of
    // 2 and the option area caps a single option at 255 octets, so the length byte
    // cannot truncate the echo.
    debug_assert!((2..=255).contains(&value.len()));
    options.push(OPTION_CLIENT_IDENTIFIER);
    options.push(value.len() as u8);
    options.extend_from_slice(value);
}

fn option_string(code: u8, value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut option = vec![code, bytes.len().min(255) as u8];
    option.extend_from_slice(&bytes[..bytes.len().min(255)]);
    option
}

impl DhcpHandler for DhcpService {
    fn interface(&self) -> Option<&str> {
        Some(self.plan.interface())
    }
    fn handle_frame(&self, frame: &[u8], now_seconds: u64) -> Result<Option<Vec<u8>>, Error> {
        Ok(self.handle(frame, now_seconds)?.reply)
    }
}

impl ParsedFrame<'_> {
    fn client_address(&self) -> Ipv4Addr {
        let raw = &self._raw[12..16];
        Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3])
    }

    /// The `chaddr` rendered for the lease record's informational `mac` column.
    ///
    /// This is *not* the lease key once option 61 is present: RFC 2131 §4.2 makes
    /// the client identifier the identity, and the recorded `chaddr` stays what the
    /// frame carried — which is `00:00:00:00:00:00` for the RFC 6842 §2 clients
    /// that have no hardware address to report. Keeping the two apart is what lets
    /// an operator see that a lease was granted to an identifier rather than to a
    /// hardware interface.
    fn mac_text(&self) -> String {
        self.mac
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

fn parse_frame(frame: &[u8]) -> Result<ParsedFrame<'_>, String> {
    if frame.len() < FRAME_LEN {
        return Err(format!("frame shorter than {FRAME_LEN} bytes"));
    }
    if frame[0] != BOOTREQUEST {
        return Err(format!("op {} is not BOOTREQUEST", frame[0]));
    }
    if frame[1] != HARDWARE_ETHERNET {
        return Err(format!("hardware type {} is not Ethernet", frame[1]));
    }
    if frame[2] != MAC_LEN {
        return Err(format!("hardware address length {} is not 6", frame[2]));
    }
    if frame[236..240] != MAGIC_COOKIE {
        return Err("missing DHCP magic cookie".into());
    }
    let mac: [u8; 6] = frame[28..34].try_into().expect("slice length checked");
    // RFC 6842 §2 records that a client "may not have a valid hardware address to
    // populate the 'chaddr' field and may set the field to all zeroes ... and both
    // the client and server use this field [the client identifier] to uniquely
    // identify the client within a subnet". So an all-zero `chaddr` is legal input
    // exactly when option 61 carries the identity; without it there is no identity
    // at all and no lease key to compute, which is the only case refused here.
    // The group bit is a separate, weaker question: no RFC forbids it, and it is
    // kept as a named refusal rather than silently folded into the malformed count.
    if mac[0] & 1 != 0 {
        return Err("Ethernet source address has the group bit set".into());
    }
    let mut options = std::collections::BTreeMap::new();
    let mut offset = FRAME_LEN;
    while offset < frame.len() {
        let code = frame[offset];
        if code == OPTION_PAD {
            offset += 1;
            continue;
        }
        if code == OPTION_END {
            break;
        }
        if offset + 1 >= frame.len() {
            return Err("truncated DHCP option".into());
        }
        let length = frame[offset + 1] as usize;
        let end = offset
            .checked_add(2 + length)
            .filter(|end| *end <= frame.len())
            .ok_or_else(|| "DHCP option overruns the frame".to_owned())?;
        options
            .entry(code)
            .or_insert_with(|| frame[offset + 2..end].to_vec());
        offset = end;
    }
    // RFC 2132 §9.14: "The code for this option is 61, and its minimum length is
    // 2." A shorter value cannot be a client identifier, and echoing it would mean
    // the server returned an option no conforming client could have sent.
    let client_identifier = match options.get(&OPTION_CLIENT_IDENTIFIER) {
        Some(value) if value.len() < 2 => {
            return Err(format!(
                "client identifier of {} octet(s) is below the RFC 2132 §9.14 minimum of 2",
                value.len()
            ));
        }
        Some(value) => Some(value.clone()),
        None => None,
    };
    if mac == [0, 0, 0, 0, 0, 0] && client_identifier.is_none() {
        return Err(
            "all-zero chaddr without a client identifier leaves the client unidentifiable".into(),
        );
    }
    let message_type = options
        .get(&OPTION_MESSAGE_TYPE)
        .and_then(|value| value.first().copied())
        .ok_or_else(|| "missing DHCP message type".to_owned())?;
    let requested = options.get(&OPTION_REQUESTED_ADDRESS).and_then(|value| {
        value
            .get(..4)
            .map(|raw| Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]))
    });
    let server_identifier = options.get(&OPTION_SERVER_IDENTIFIER).and_then(|value| {
        value
            .get(..4)
            .map(|raw| Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]))
    });
    // Preserve absent versus invalid: omission keeps the previous label on
    // renewal, while an explicit invalid value clears it at ACK time.
    let hostname = options
        .get(&OPTION_HOSTNAME)
        .map(|value| String::from_utf8_lossy(value).into_owned());
    Ok(ParsedFrame {
        message_type,
        mac,
        client: client_key(&mac, client_identifier.as_deref()),
        client_identifier,
        xid: frame[4..8].try_into().expect("slice length checked"),
        flags: u16::from_be_bytes([frame[10], frame[11]]),
        giaddr: Ipv4Addr::new(frame[24], frame[25], frame[26], frame[27]),
        hostname,
        requested,
        server_identifier,
        _raw: frame,
    })
}

/// Which client state a DHCPREQUEST came from, and the address it names.
///
/// RFC 2131 §4.3.2 and Table 4 turn one message type into three states with three
/// different server duties. The wire facts decide it, and the table is small
/// enough to write down:
///
/// | option 54 | option 50 | `ciaddr` | state | server duty |
/// | --- | --- | --- | --- | --- |
/// | present | present | 0 | SELECTING | commit the binding |
/// | absent | present | 0 | INIT-REBOOT | NAK a wrong address; **silent** with no record |
/// | absent | absent | set | RENEWING/REBINDING | ACK (extend, or refuse to extend but still ACK) |
///
/// Everything else is a frame the client state machine does not produce, and the
/// returned detail says which pair of fields contradicts Table 4. Guessing an
/// address out of an ambiguous frame is how a server commits a lease the client
/// never asked for.
fn classify_request(
    parsed: &ParsedFrame<'_>,
    ciaddr: Ipv4Addr,
) -> Result<(Ipv4Addr, RequestPath), String> {
    let server_named = parsed.server_identifier.is_some();
    let ciaddr_set = !ciaddr.is_unspecified();
    match (server_named, parsed.requested, ciaddr_set) {
        // SELECTING. Table 4 also forbids a non-zero `ciaddr` here, which is why the
        // `(server named, option 50 present, ciaddr set)` combination is rejected
        // below instead of being read as SELECTING with a second address.
        (true, Some(address), false) => Ok((address, RequestPath::Selecting)),
        (false, Some(address), false) => Ok((address, RequestPath::InitReboot)),
        // RENEWING (unicast) and REBINDING (broadcast) are the same request from the
        // server's side: both carry the address in `ciaddr`, both MUST NOT carry
        // option 50, and §4.3.2 gives both the same "extend or ACK anyway" duty.
        (false, None, true) => Ok((ciaddr, RequestPath::Renewing)),
        (true, Some(_), true) => Err(
            "REQUEST carries a server identifier together with a non-zero ciaddr; RFC 2131 Table 4 forbids that pair".into(),
        ),
        (false, Some(_), true) => Err(
            "REQUEST carries option 50 together with a non-zero ciaddr; Table 4 makes them mutually exclusive (RENEWING/REBINDING MUST NOT send option 50)".into(),
        ),
        (true, None, _) => Err(
            "REQUEST carries a server identifier without option 50; Table 4 requires option 50 in every state that may name a server".into(),
        ),
        (false, None, false) => Err(
            "REQUEST has no address at all: no option 50 and no ciaddr".into(),
        ),
    }
}

/// The lease key, per RFC 2131 §4.2.
///
/// "If the client supplies a 'client identifier', ... the server MUST use that
/// identifier to identify the client. If the client does not provide a 'client
/// identifier' option, the server MUST use the contents of the 'chaddr' field to
/// identify the client." So option 61 wins whenever it is present, and `chaddr`
/// is only the fallback — including for an all-zero `chaddr`, which RFC 6842 §2
/// says such a client pairs with a client identifier precisely so it stays
/// identifiable.
///
/// The key is rendered as hex rather than as the raw octets because it is written
/// into the durable TOML lease file and read back by a validator that compares
/// characters: a rendering that can contain a newline or a quote would let the
/// identity break the file it keys. RFC 2132 §9.14 says identifiers are opaque,
/// which rules out interpreting the first octet as a hardware type — hex keeps it
/// opaque while making the key safe to persist and comparable byte-for-byte.
fn client_key(mac: &[u8; 6], client_identifier: Option<&[u8]>) -> String {
    match client_identifier {
        Some(value) => format!(
            "cid:{}",
            value
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
        None => format!(
            "hw:{}",
            mac.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(":")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rejects_short_frames() {
        assert!(parse_frame(&[]).is_err());
        assert!(parse_frame(&[1; 200]).is_err());
    }
}
