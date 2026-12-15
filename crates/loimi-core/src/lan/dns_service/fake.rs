//! Synthesize only at the client boundary. Never cache a client-specific IP.
use super::{DnsService, OPT_RECORD_LEN, Question, client_opt};
use crate::proxy::fake_ip::Pool;
use hickory_net::proto::{
    op::Message,
    rr::{DNSClass, RData},
};
use std::net::IpAddr;

pub(super) fn answer(
    pool: &Pool,
    client: IpAddr,
    query: &[u8],
    q: &Question,
    real: &[u8],
) -> Option<Vec<u8>> {
    if q.record_type != 1
        || q.class != 1
        || query[3] & 0x30 != 0
        || client_opt(query).is_some_and(|o| o.do_bit)
        || real[2] & 6 != 0
        || real[3] & 0x2f != 0
        || client_opt(real).is_some_and(|o| o.extended_rcode != 0)
    {
        return None;
    }
    if q.labels
        .iter()
        .flatten()
        .any(|c| !c.is_ascii_alphanumeric() && *c != b'-')
    {
        return None;
    }
    let domain = String::from_utf8(q.labels.join(&b'.'))
        .ok()?
        .to_ascii_lowercase();
    if pool.excluded(&domain) {
        return None;
    }
    let message = Message::from_vec(real).ok()?;
    let mut name = &message.queries.first()?.name;
    let mut ttl = 60;
    for _ in 0..16 {
        let record = message.answers.iter().find(|r| {
            r.dns_class == DNSClass::IN
                && &r.name == name
                && matches!(r.data, RData::CNAME(_) | RData::A(_))
        })?;
        // A zero TTL permits no reusable mapping, even for an alias.
        if record.ttl == 0 {
            return None;
        }
        ttl = ttl.min(record.ttl);
        match &record.data {
            RData::CNAME(alias) => name = &alias.0,
            RData::A(ip) => {
                let Some(fake) = pool.allocate(client, &domain, ip.0, ttl) else {
                    return Some(DnsService::local_reply(
                        query,
                        super::RCODE_SERVFAIL,
                        Some(q),
                        "fake address unavailable",
                    ));
                };
                let mut reply = DnsService::local_reply(query, 0, Some(q), "fake address");
                let offset = reply.len() - usize::from(reply[11]) * OPT_RECORD_LEN;
                let mut answer = [0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0];
                answer[6..10].copy_from_slice(&ttl.to_be_bytes());
                answer[12..].copy_from_slice(&fake.octets());
                reply.splice(offset..offset, answer);
                reply[7] = 1;
                return Some(reply);
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    fn fixture() -> (Vec<u8>, Question, Vec<u8>) {
        let query = vec![1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 65, 0, 0, 1, 0, 1];
        let q = super::super::first_question(&query).unwrap();
        let mut real = DnsService::local_reply(&query, 0, Some(&q), "fixture");
        real[7] = 2;
        real.extend([192, 12, 0, 5, 0, 1, 0, 0, 0, 12, 0, 3, 1, 98, 0]);
        real.extend([1, 98, 0, 0, 1, 0, 1, 0, 0, 1, 0, 0, 4, 192, 0, 2, 1]);
        (query, q, real)
    }
    #[test]
    fn alias_ttl_and_client_isolation() {
        let pool = Pool::new("198.18.0.0/30").unwrap();
        let (query, q, real) = fixture();
        for i in 1..=3 {
            let client = IpAddr::from([10, 0, 0, i]);
            let reply = answer(&pool, client, &query, &q, &real).unwrap();
            if i == 3 {
                assert_eq!(reply[3] & 15, 2);
                continue;
            }
            let msg = Message::from_vec(&reply).unwrap();
            assert_eq!(msg.answers.len(), 1);
            assert_eq!(msg.answers[0].ttl, 12);
            let addr = Ipv4Addr::new(198, 18, 0, i);
            assert_eq!(msg.answers[0].data.ip_addr(), Some(addr.into()));
            assert_eq!(
                pool.lookup(client, addr),
                Some(("a".into(), Ipv4Addr::new(192, 0, 2, 1)))
            );
            assert!(pool.lookup(IpAddr::from([10, 1, 1, 1]), addr).is_none());
        }
    }
    #[test]
    fn zero_ttl_at_any_hop_keeps_original_answer() {
        let pool = Pool::new("198.18.0.0/30").unwrap();
        let (query, q, real) = fixture();
        let client = IpAddr::from([10, 0, 0, 1]);
        for hop in 0..2 {
            let mut msg = Message::from_vec(&real).unwrap();
            msg.answers[hop].ttl = 0;
            assert!(answer(&pool, client, &query, &q, &msg.to_vec().unwrap()).is_none());
            assert!(pool.lookup(client, Ipv4Addr::new(198, 18, 0, 1)).is_none());
        }
    }
    #[test]
    fn bypass_proof_and_authority() {
        let pool = Pool::new("198.18.0.0/30").unwrap();
        let (query, q, real) = fixture();
        let client = IpAddr::from([10, 0, 0, 1]);
        for flag in [16, 32] {
            let mut query = query.clone();
            query[3] |= flag;
            assert!(answer(&pool, client, &query, &q, &real).is_none());
        }
        for (offset, bit) in [(2, 4), (2, 2), (3, 32), (3, 2)] {
            let mut real = real.clone();
            real[offset] |= bit;
            assert!(answer(&pool, client, &query, &q, &real).is_none());
        }
        let mut query = query;
        query[11] = 1;
        query.extend([0, 0, 41, 4, 208, 0, 0, 128, 0, 0, 0]);
        assert!(answer(&pool, client, &query, &q, &real).is_none());
    }
}
