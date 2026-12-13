use crate::config::Config;
use std::{collections::HashMap, net::SocketAddr};

/// Reversed DNS labels bound lookup cost by name depth, independent of route count.
#[derive(Default)]
pub(crate) struct Routes {
    children: HashMap<Vec<u8>, Routes>,
    servers: Option<Vec<SocketAddr>>,
}

impl Routes {
    pub(crate) fn new(config: &Config) -> Self {
        let mut root = Self::default();
        for route in &config.dns.routes {
            let mut node = &mut root;
            for label in route
                .domain
                .trim_end_matches('.')
                .rsplit('.')
                .filter(|l| !l.is_empty())
            {
                node = node
                    .children
                    .entry(label.as_bytes().to_ascii_lowercase())
                    .or_default();
            }
            node.servers = Some(route.upstreams.clone());
        }
        root
    }

    pub(super) fn is_empty(&self) -> bool {
        self.children.is_empty() && self.servers.is_none()
    }

    /// Choose one pool before attempting any exchange. A failed pool stays isolated.
    pub(crate) fn select<'a, 'b>(
        &'a self,
        labels: impl DoubleEndedIterator<Item = &'b [u8]>,
        default: &'a [SocketAddr],
    ) -> &'a [SocketAddr] {
        let mut node = self;
        let mut selected = self.servers.as_deref().unwrap_or(default);
        for label in labels.rev() {
            if node.children.is_empty() {
                break;
            }
            let Some(child) = node.children.get(&label.to_ascii_lowercase()) else {
                break;
            };
            node = child;
            if let Some(servers) = &node.servers {
                selected = servers;
            }
        }
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DnsForwarder, DnsTransport, LanPlan};
    use super::*;
    use std::net::UdpSocket;

    #[tokio::test]
    async fn failed_longest_route_never_leaks_to_parent_or_default() {
        let socket = || {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_nonblocking(true).unwrap();
            s
        };
        let selected = socket();
        let parent = socket();
        let default = socket();
        let config = Config::parse(&format!(
            r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
lease_domain = "home.arpa"
timeout_ms = 20
upstreams = ["{default}"]
[[dns.routes]]
domain = "dept.example.test"
upstreams = ["{selected}"]
[[dns.routes]]
domain = "example.test"
upstreams = ["{parent}"]
[lan]
enabled = true
interface = "eth1"
address = "10.14.0.1/24"
pool_start = "10.14.0.100"
pool_end = "10.14.0.110"
lease_path = "/run/loimi/leases.toml"
dns_timeout_ms = 20
dns_upstreams = ["{default}"]
"#,
            default = default.local_addr().unwrap(),
            parent = parent.local_addr().unwrap(),
            selected = selected.local_addr().unwrap()
        ))
        .unwrap();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let lan = DnsForwarder::new(&config, &plan).unwrap();
        let query = b"\x01\x02\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x04host\x04DEPT\x07example\x04test\x00\x00\x01\x00\x01";
        assert_eq!(
            lan.forward(DnsTransport::Udp, query).unwrap().outcome,
            "servfail"
        );
        let management = crate::dns::DnsResolver::new(&config).unwrap();
        for name in ["Laptop.Home.Arpa.", "100.0.14.10.in-addr.arpa"] {
            assert!(management.resolve(name, "A").await.is_err());
        }
        assert!(
            management
                .resolve("Host.Dept.Example.Test.", "A")
                .await
                .is_err()
        );
        let mut buf = [0; 512];
        for _ in 0..2 {
            selected.recv_from(&mut buf).unwrap();
        }
        for s in [parent, default] {
            assert_eq!(
                s.recv_from(&mut buf).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        assert!(
            lan.routes
                .select([b"dept.example".as_slice(), b"test"].into_iter(), &[])
                .is_empty()
        );
    }
}
