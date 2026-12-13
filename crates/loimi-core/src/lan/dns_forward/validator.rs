//! Strict signed-zone forwarding. Only the caller's bounded exchange performs I/O.
use futures::{StreamExt, stream};
use hickory_net::{
    DnsHandle, NetError,
    dnssec::DnssecDnsHandle,
    proto::{
        dnssec::{Proof, TrustAnchors},
        op::{DnsRequest, DnsResponse, Edns, Message, MessageType, ResponseCode},
        rr::{RData, RecordType},
    },
    runtime::TokioRuntimeProvider,
};
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
#[derive(Clone)]
pub(crate) struct Validator(Arc<TrustAnchors>);
type Exchange = dyn Fn(&[u8]) -> io::Result<Vec<u8>> + Send + Sync;
#[derive(Clone)]
struct Transport {
    exchange: Arc<Exchange>,
    deadline: Instant,
    attempts: Arc<AtomicUsize>,
}
impl Transport {
    fn request(&self, q: DnsRequest) -> Result<DnsResponse, NetError> {
        if Instant::now() >= self.deadline || self.attempts.fetch_add(1, Ordering::Relaxed) >= 16 {
            return Err(NetError::from("DNSSEC exchange budget exceeded"));
        }
        let (mut m, _) = q.into_parts();
        m.metadata.authentic_data = false;
        m.metadata.checking_disabled = true;
        m.edns.get_or_insert_default().set_dnssec_ok(true);
        let bytes = (self.exchange)(&m.to_vec()?)?;
        let mut r = Message::from_vec(&bytes)?;
        if r.metadata.id != m.metadata.id
            || r.metadata.message_type != MessageType::Response
            || r.metadata.op_code != m.metadata.op_code
            || r.queries != m.queries
            || r.metadata.truncation
        {
            return Err(NetError::from("invalid DNSSEC response"));
        }
        r.metadata.authentic_data = false;
        r.additionals.clear();
        Ok(DnsResponse::from_message(r)?)
    }
}
impl DnsHandle for Transport {
    type Runtime = TokioRuntimeProvider;
    type Response = stream::Iter<std::option::IntoIter<Result<DnsResponse, NetError>>>;
    fn send(&self, q: DnsRequest) -> Self::Response {
        stream::iter(Some(self.request(q)))
    }
}
impl Validator {
    pub(super) fn load(path: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let anchors = text
            .parse::<TrustAnchors>()
            .map_err(|_| io::Error::other("malformed DNSSEC trust anchors"))?;
        // TrustAnchors::is_empty only counts root keys.
        if !text.lines().any(|line| {
            line.split(';')
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .any(|word| word.eq_ignore_ascii_case("DNSKEY"))
        }) {
            return Err(io::Error::other("empty DNSSEC trust anchors"));
        }
        Ok(Self(anchors.into()))
    }
    pub(super) fn validate(
        &self,
        query: &[u8],
        deadline: Instant,
        exchange: impl Fn(&[u8]) -> io::Result<Vec<u8>> + Send + Sync + 'static,
    ) -> io::Result<(Vec<u8>, bool)> {
        let m = Message::from_vec(query).map_err(io::Error::other)?;
        let [q] = m.queries.as_slice() else {
            return Err(io::Error::other("expected one DNS question"));
        };
        let typ = q.query_type();
        let dnssec = m.edns.as_ref().is_some_and(|e| e.flags().dnssec_ok);
        let transport = Transport {
            exchange: Arc::new(exchange),
            deadline,
            attempts: Arc::default(),
        };
        let h = DnssecDnsHandle::with_trust_anchor(transport, self.0.clone());
        let mut stream = h.send(DnsRequest::new(m.clone(), Default::default()));
        let mut r = futures::executor::block_on(stream.next())
            .ok_or_else(|| io::Error::other("missing DNSSEC response"))?
            .map_err(io::Error::other)?
            .into_message();
        // Hickory checks denial coverage. Require authenticated SOA and denial RRsets too.
        let valid = if r.answers.is_empty() {
            r.authorities
                .iter()
                .any(|a| a.record_type() == RecordType::SOA)
                && r.authorities
                    .iter()
                    .any(|a| matches!(a.record_type(), RecordType::NSEC | RecordType::NSEC3))
        } else {
            // Follow only contiguous aliases; all RRsets still require secure proofs.
            let mut owner = q.name();
            r.metadata.response_code == ResponseCode::NoError
                && r.answers.iter().any(|a| {
                    if a.name != *owner {
                        return false;
                    }
                    if a.record_type() == typ {
                        return true;
                    }
                    if let RData::CNAME(target) = &a.data {
                        owner = &target.0;
                    }
                    false
                })
        };
        if Instant::now() >= deadline
            || !valid
            || !matches!(
                r.metadata.response_code,
                ResponseCode::NoError | ResponseCode::NXDomain
            )
            || r.answers
                .iter()
                .chain(&r.authorities)
                .any(|a| a.proof != Proof::Secure)
        {
            return Err(io::Error::other("DNSSEC validation failed"));
        }
        r.metadata.authentic_data = false;
        r.metadata.checking_disabled = m.metadata.checking_disabled;
        if !dnssec {
            r.answers
                .retain(|a| a.record_type() == typ || !a.record_type().is_dnssec());
            r.authorities.retain(|a| !a.record_type().is_dnssec());
        }
        // Request options are not response data (e.g. NSID, padding).
        r.edns = m.edns.map(|_| {
            let mut opt = Edns::default();
            opt.set_max_payload(super::RESPONDER_MAX_UDP_PAYLOAD as u16);
            opt.set_dnssec_ok(dnssec);
            opt
        });
        Ok((r.to_vec().map_err(io::Error::other)?, true))
    }
}
