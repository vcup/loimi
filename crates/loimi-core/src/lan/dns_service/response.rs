use crate::config::DnsResponseRule;
use hickory_net::proto::{
    op::{Message, MessageType, ResponseCode},
    rr::{DNSClass, Name},
};
use std::net::IpAddr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Action {
    Accept,
    Reject,
    Retry,
}

fn in_network(network: IpAddr, prefix: u32, ip: IpAddr) -> bool {
    match (network, ip) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= prefix,
        (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= prefix,
        _ => false,
    }
}

pub(super) fn decide(rules: &[DnsResponseRule], labels: &[Vec<u8>], reply: &[u8]) -> Action {
    if rules.is_empty() {
        return Action::Accept;
    }
    let Ok(msg) = Message::from_vec(reply) else {
        return Action::Accept;
    };
    let [query] = msg.queries.as_slice() else {
        return Action::Accept;
    };
    if msg.metadata.message_type != MessageType::Response
        || msg.metadata.truncation
        || msg.metadata.response_code != ResponseCode::NoError
        || query.query_class != DNSClass::IN
        || Name::from_labels(labels.iter().map(Vec::as_slice))
            .ok()
            .as_ref()
            != Some(&query.name)
    {
        return Action::Accept;
    }
    let Some((owner, _)) = crate::proxy::dns_alias::terminal(&msg, query.name.clone()) else {
        return Action::Accept;
    };
    let addresses = msg
        .answers
        .iter()
        .filter(|rr| rr.name == owner && rr.dns_class == DNSClass::IN)
        .filter_map(|rr| rr.data.ip_addr());
    for rule in rules {
        if let Some(suffix) = &rule.domain_suffix {
            let mut parts = labels.iter().rev();
            if !suffix.trim_end_matches('.').rsplit('.').all(|part| {
                parts
                    .next()
                    .is_some_and(|label| label.eq_ignore_ascii_case(part.as_bytes()))
            }) {
                continue;
            }
        }
        let Some((base, bits)) = rule.cidr.split_once("/") else {
            continue;
        };
        let (Ok(network), Ok(prefix)) = (base.parse(), bits.parse()) else {
            continue;
        };
        if addresses.clone().any(|ip| in_network(network, prefix, ip)) {
            return match rule.action.as_str() {
                "reject" => Action::Reject,
                "retry" => Action::Retry,
                _ => Action::Accept,
            };
        }
    }
    Action::Accept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(suffix: Option<&str>, cidr: &str, action: &str) -> DnsResponseRule {
        DnsResponseRule {
            domain_suffix: suffix.map(String::from),
            cidr: cidr.into(),
            action: action.into(),
        }
    }

    fn check(rules: &[DnsResponseRule], answers: &[(u8, u8, &[u8])]) -> Action {
        let mut wire = vec![
            0,
            1,
            129,
            128,
            0,
            1,
            0,
            answers.len() as u8,
            0,
            0,
            0,
            0,
            1,
            b'a',
            4,
            b'T',
            b'e',
            b's',
            b't',
            0,
            0,
            1,
            0,
            1,
        ];
        for &(owner, kind, data) in answers {
            wire.extend([
                1,
                owner,
                192,
                14,
                0,
                kind,
                0,
                1,
                0,
                0,
                0,
                60,
                0,
                data.len() as u8,
            ]);
            wire.extend(data);
        }
        decide(rules, &[b"A".to_vec(), b"test".to_vec()], &wire)
    }

    #[test]
    fn original_suffix_and_first_matching_rule_win() {
        let answers = [
            (b'a', 5, &[1, b'b', 192, 14][..]),
            (b'b', 1, &[192, 0, 2, 255]),
        ];
        let mut rules = [
            rule(Some("est"), "0.0.0.0/0", "reject"),
            rule(Some("a.test"), "192.0.2.0/24", "retry"),
            rule(None, "0.0.0.0/0", "reject"),
        ];
        assert_eq!(check(&rules, &answers), Action::Retry);
        rules[1] = rule(Some("TEST"), "192.0.2.255/32", "accept");
        assert_eq!(check(&rules, &answers), Action::Accept);
        assert_eq!(check(&rules[2..], &answers), Action::Reject);
    }

    #[test]
    fn ipv6_and_unrelated_owners() {
        let rules = [rule(None, "2001:db8::/32", "reject")];
        let ip = "2001:db8::1"
            .parse::<std::net::Ipv6Addr>()
            .unwrap()
            .octets();
        assert_eq!(check(&rules, &[(b'a', 28, &ip)]), Action::Reject);
        assert_eq!(check(&rules, &[(b'b', 28, &ip)]), Action::Accept);
    }

    #[test]
    fn ambiguous_chain_does_not_match() {
        let rules = [rule(None, "0.0.0.0/0", "reject")];
        assert_eq!(
            check(
                &rules,
                &[
                    (b'a', 5, &[1, b'b', 192, 14]),
                    (b'a', 5, &[1, b'c', 192, 14]),
                    (b'b', 1, &[192, 0, 2, 1])
                ]
            ),
            Action::Accept
        );
    }
}
