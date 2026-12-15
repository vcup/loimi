//! Validate the alias path before using a DNS reply for routing or dialing.
use hickory_net::proto::{
    op::Message,
    rr::{DNSClass, Name, RData},
};

// RFC 2181 section 8: treat a received TTL with the top bit set as zero.
pub(super) fn ttl(seconds: u32) -> u32 {
    if seconds > i32::MAX as u32 {
        0
    } else {
        seconds
    }
}

pub(crate) fn terminal(msg: &Message, mut owner: Name) -> Option<(Name, u32)> {
    let mut ceiling = u32::MAX;
    for depth in 0..=16 {
        let mut next = None;
        let mut address = false;
        for rr in &msg.answers {
            if rr.name != owner || rr.dns_class != DNSClass::IN {
                continue;
            }
            if let RData::CNAME(c) = &rr.data {
                if next.is_some_and(|target| target != &c.0) {
                    return None;
                }
                next = Some(&c.0);
                ceiling = ceiling.min(ttl(rr.ttl));
            } else if rr.data.ip_addr().is_some() {
                address = true;
            }
        }
        let Some(target) = next else { break };
        // A CNAME cannot coexist with addresses; cycles also hit the depth bound.
        if depth == 16 || address {
            return None;
        }
        owner = target.clone();
    }
    Some((owner, ceiling))
}
