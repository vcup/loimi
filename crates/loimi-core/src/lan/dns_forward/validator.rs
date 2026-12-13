//! DNSSEC forwarding. Only the caller's bounded exchange performs I/O.
use futures::{StreamExt, stream};
use hickory_net::{
    DnsHandle, NetError,
    dnssec::DnssecDnsHandle,
    proto::{
        dnssec::{
            Proof, TrustAnchors,
            rdata::{DNSSECRData, NSEC3},
        },
        op::{DnsRequest, DnsResponse, Edns, Message, MessageType, Query, ResponseCode},
        rr::{Name, RData, Record, RecordType},
        serialize::txt::trust_anchor::{Entry, Parser},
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
pub(crate) struct Validator {
    anchors: Arc<TrustAnchors>,
    anchor_names: Arc<[Name]>,
}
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

fn authenticated_signer<'a>(r: &'a DnsResponse, record: &Record) -> Option<&'a Name> {
    if record.proof != Proof::Secure {
        return None;
    }
    r.authorities.iter().find_map(|sig| {
        let RData::DNSSEC(DNSSECRData::RRSIG(rrsig)) = &sig.data else {
            return None;
        };
        let input = rrsig.input();
        (sig.proof == Proof::Secure
            && sig.name == record.name
            && input.type_covered == record.record_type())
        .then_some(&input.signer_name)
    })
}

fn proves_unsigned_delegation(r: &DnsResponse, child: &Name) -> bool {
    if r.metadata.response_code != ResponseCode::NoError || !r.answers.is_empty() {
        return false;
    }
    r.authorities.iter().any(|record| {
        let RData::DNSSEC(DNSSECRData::NSEC(nsec)) = &record.data else {
            return false;
        };
        record.name == *child
            && nsec.is_ancestor_delegation()
            && !nsec.type_set().contains(RecordType::DS)
            && authenticated_signer(r, record)
                .is_some_and(|signer| signer != child && signer.zone_of(child))
    }) || proves_nsec3_delegation(r, child).unwrap_or(false)
}

// NSEC3 SHA-1 hashes are encoded as 32 unpadded base32hex digits in owner names.
fn nsec3_owner_hash(name: &Name) -> Option<[u8; 20]> {
    let label = name.iter().next()?;
    if label.len() != 32 {
        return None;
    }
    let mut hash = [0; 20];
    let mut bits = 0u16;
    let mut n = 0;
    let mut out = hash.iter_mut();
    for byte in label {
        let digit = match byte.to_ascii_uppercase() {
            b'0'..=b'9' => byte - b'0',
            upper @ b'A'..=b'V' => upper - b'A' + 10,
            _ => return None,
        };
        bits = (bits << 5) | u16::from(digit);
        n += 5;
        if n >= 8 {
            n -= 8;
            *out.next()? = (bits >> n) as u8;
        }
    }
    Some(hash)
}

fn proves_nsec3_delegation(r: &DnsResponse, child: &Name) -> Option<bool> {
    let mut proofs = Vec::<([u8; 20], &NSEC3)>::new();
    let mut signer = None;
    for record in &r.authorities {
        let RData::DNSSEC(DNSSECRData::NSEC3(data)) = &record.data else {
            continue;
        };
        let s = authenticated_signer(r, record)?;
        if s == child
            || !s.zone_of(child)
            || record.name.base_name() != *s
            || *signer.get_or_insert(s) != s
            || data.next_hashed_owner_name().len() != 20
            || data.iterations() > 100
            || proofs.first().is_some_and(|(_, first)| {
                first.hash_algorithm() != data.hash_algorithm()
                    || first.iterations() != data.iterations()
                    || first.salt() != data.salt()
            })
        {
            return None;
        }
        proofs.push((nsec3_owner_hash(&record.name)?, data));
    }
    let parent = signer?;
    let params = proofs.first()?.1;
    let hash = |name: &Name| {
        params
            .hash_algorithm()
            .hash(params.salt(), name, params.iterations())
            .ok()
    };
    let find = |hash: &[u8]| {
        proofs
            .iter()
            .find(|(owner, _)| owner == hash)
            .map(|(_, data)| *data)
    };
    let child_hash = hash(child)?;
    if let Some(exact) = find(child_hash.as_ref()) {
        return Some(exact.is_ancestor_delegation() && !exact.type_set().contains(RecordType::DS));
    }

    // RFC 5155 §8.9: a matching closest encloser plus an Opt-Out interval
    // strictly covering its next closer name. An arbitrary covering record
    // (or NODATA at a non-delegation name) is not sufficient.
    let mut next_hash = child_hash;
    let mut enclosing = child.base_name();
    while parent.zone_of(&enclosing) {
        let enclosing_hash = hash(&enclosing)?;
        if let Some(exact) = find(enclosing_hash.as_ref()) {
            let types = exact.type_set();
            return Some(
                !exact.is_ancestor_delegation()
                    && !types.contains(RecordType::DNAME)
                    && !types.contains(RecordType::CNAME)
                    && proofs.iter().any(|(start, data)| {
                        let (start, end, target) = (
                            start.as_slice(),
                            data.next_hashed_owner_name(),
                            next_hash.as_ref(),
                        );
                        data.opt_out()
                            && if start < end {
                                start < target && target < end
                            } else {
                                start < target || target < end
                            }
                    }),
            );
        }
        if enclosing == *parent {
            break;
        }
        next_hash = enclosing_hash;
        enclosing = enclosing.base_name();
    }
    Some(false)
}

impl Validator {
    pub(super) fn load(path: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let anchors = text
            .parse::<TrustAnchors>()
            .map_err(|_| io::Error::other("malformed DNSSEC trust anchors"))?;
        // Hickory exposes root keys but not the names of configured local anchors.
        let names = Parser::new(&text)
            .parse()
            .map_err(|_| io::Error::other("malformed DNSSEC trust anchors"))?
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::DNSKEY(record) => Some(record.name().clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Err(io::Error::other("empty DNSSEC trust anchors"));
        }
        Ok(Self {
            anchors: Arc::new(anchors),
            anchor_names: names.into(),
        })
    }

    fn authenticated_insecure(
        &self,
        handle: &DnssecDnsHandle<Transport>,
        q: &Query,
        response: &Message,
        deadline: Instant,
    ) -> bool {
        // DS at the delegation itself belongs to the parent, not the child.
        let mut child = if q.query_type() == RecordType::DS {
            q.name().base_name()
        } else {
            q.name().clone()
        };
        while !child.is_root() && Instant::now() < deadline {
            let records = || response.answers.iter().chain(&response.authorities);
            if !records().all(|record| child.zone_of(&record.name)) {
                child = child.base_name();
                continue;
            }
            if self.anchor_names.iter().any(|anchor| {
                child.zone_of(anchor)
                    && (anchor.zone_of(q.name()) || records().any(|r| anchor.zone_of(&r.name)))
            }) {
                return false;
            }
            let mut lookup = handle.lookup(
                Query::query(child.clone(), RecordType::DS),
                Default::default(),
            );
            if let Some(Ok(denial)) = futures::executor::block_on(lookup.next())
                && proves_unsigned_delegation(&denial, &child)
            {
                return true;
            }
            child = child.base_name();
        }
        false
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
        let h = DnssecDnsHandle::with_trust_anchor(transport, self.anchors.clone());
        let mut stream = h.send(DnsRequest::new(m.clone(), Default::default()));
        let mut r = futures::executor::block_on(stream.next())
            .ok_or_else(|| io::Error::other("missing DNSSEC response"))?
            .map_err(io::Error::other)?
            .into_message();
        // Hickory checks denial coverage. Require authenticated SOA and denial RRsets too.
        let positive = || {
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
        let secure = r
            .answers
            .iter()
            .chain(&r.authorities)
            .all(|a| a.proof == Proof::Secure);
        let valid = if !r.answers.is_empty() {
            positive()
        } else if secure {
            r.authorities
                .iter()
                .any(|a| a.record_type() == RecordType::SOA)
                && r.authorities
                    .iter()
                    .any(|a| matches!(a.record_type(), RecordType::NSEC | RecordType::NSEC3))
        } else {
            r.authorities
                .iter()
                .any(|a| a.record_type() == RecordType::SOA && a.name.zone_of(q.name()))
        };
        if !valid
            || !matches!(
                r.metadata.response_code,
                ResponseCode::NoError | ResponseCode::NXDomain
            )
            || (!secure
                && (!r
                    .answers
                    .iter()
                    .chain(&r.authorities)
                    .all(|a| a.proof == Proof::Insecure)
                    || !self.authenticated_insecure(&h, q, &r, deadline)))
            || Instant::now() >= deadline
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
        Ok((r.to_vec().map_err(io::Error::other)?, secure))
    }
}
