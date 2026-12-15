use sha2::{Digest, Sha256};
use std::net::IpAddr;

/// Rendezvous hashing scores each identity independently, so membership
/// changes only move flows whose winner changes.
pub(super) fn preferred(
    group: &str,
    client: IpAddr,
    target: IpAddr,
    members: &[String],
) -> Option<usize> {
    let mut prefix = Sha256::new();
    prefix.update((group.len() as u64).to_be_bytes());
    prefix.update(group.as_bytes());
    for ip in [client, target] {
        match ip {
            IpAddr::V4(ip) => prefix.update(ip.to_ipv6_mapped().octets()),
            IpAddr::V6(ip) => prefix.update(ip.octets()),
        }
    }
    members
        .iter()
        .enumerate()
        .max_by_key(|(_, name)| {
            let score = prefix.clone().chain_update(name.as_bytes()).finalize();
            (score, name.as_str())
        })
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_under_membership_changes() {
        let base = ["a", "b", "c"].map(String::from);
        let reordered = ["c", "a", "b"].map(String::from);
        let larger = ["a", "b", "c", "d"].map(String::from);
        let target = "2001:db8::1".parse().unwrap();
        let mut moved = 0;
        for last in 0..=255 {
            let client = IpAddr::from([192, 0, 2, last]);
            let choose = |pool: &[String]| preferred("pool", client, target, pool);
            assert_eq!(choose(&[]), None);
            let index = choose(&base).unwrap();
            assert_eq!(base[index], reordered[choose(&reordered).unwrap()]);
            if choose(&larger) == Some(3) {
                moved += 1;
            } else {
                assert_eq!(choose(&larger), Some(index));
            }
        }
        assert!((32..96).contains(&moved));
    }

    #[test]
    fn mapped_addresses_are_equivalent() {
        let pool = ["a", "b", "c"].map(String::from);
        let target = std::net::Ipv4Addr::new(198, 51, 100, 1);
        for last in 0..32 {
            let client = std::net::Ipv4Addr::new(192, 0, 2, last);
            assert_eq!(
                preferred("g", client.into(), target.into(), &pool),
                preferred(
                    "g",
                    client.to_ipv6_mapped().into(),
                    target.to_ipv6_mapped().into(),
                    &pool
                )
            );
        }
    }
}
