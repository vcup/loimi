#![allow(unused_crate_dependencies)]

#[derive(Clone, Debug)]
pub struct TopologyPlan {
    pub host_interface: String,
    pub peer_interface: String,
    pub namespace: String,
}

impl Default for TopologyPlan {
    fn default() -> Self {
        Self {
            host_interface: "loimi0".to_owned(),
            peer_interface: "loimi-peer0".to_owned(),
            namespace: "loimi-probe-ns".to_owned(),
        }
    }
}

impl TopologyPlan {
    pub fn new(
        host_interface: &str,
        peer_interface: &str,
        namespace: &str,
    ) -> Result<Self, String> {
        for (label, value) in [
            ("host interface", host_interface),
            ("peer interface", peer_interface),
            ("namespace", namespace),
        ] {
            if value.is_empty()
                || value.len() > 15
                || value == "."
                || value == ".."
                || value.contains(['/', '\0', ' '])
            {
                return Err(format!("invalid {label}: {value:?}"));
            }
        }
        if host_interface == peer_interface {
            return Err("host and peer interfaces must differ".to_owned());
        }
        Ok(Self {
            host_interface: host_interface.to_owned(),
            peer_interface: peer_interface.to_owned(),
            namespace: namespace.to_owned(),
        })
    }

    pub fn setup_commands(&self) -> Vec<Vec<String>> {
        let values = |args: &[&str]| args.iter().map(|value| (*value).to_owned()).collect();
        vec![
            values(&["mkdir", "-p", "/run/netns", "/var/run/netns"]),
            values(&[
                "sh",
                "-c",
                "echo 1 > /proc/sys/net/ipv6/conf/all/disable_ipv6; echo 1 > /proc/sys/net/ipv6/conf/default/disable_ipv6",
            ]),
            values(&["modprobe", "/veth.ko.zst"]),
            values(&["ip", "netns", "add", &self.namespace]),
            values(&[
                "ip",
                "link",
                "add",
                &self.host_interface,
                "type",
                "veth",
                "peer",
                "name",
                &self.peer_interface,
            ]),
            values(&[
                "ip",
                "link",
                "set",
                &self.peer_interface,
                "netns",
                &self.namespace,
            ]),
            values(&[
                "ip",
                "addr",
                "add",
                "192.0.2.1/24",
                "dev",
                &self.host_interface,
            ]),
            values(&["ip", "link", "set", &self.host_interface, "up"]),
            values(&[
                "ip",
                "-n",
                &self.namespace,
                "addr",
                "add",
                "192.0.2.2/24",
                "dev",
                &self.peer_interface,
            ]),
            values(&[
                "ip",
                "-n",
                &self.namespace,
                "link",
                "set",
                &self.peer_interface,
                "up",
            ]),
            values(&["ip", "-n", &self.namespace, "link", "set", "lo", "up"]),
            values(&[
                "ip",
                "netns",
                "exec",
                &self.namespace,
                "sh",
                "-c",
                "echo 1 > /proc/sys/net/ipv6/conf/all/disable_ipv6; echo 1 > /proc/sys/net/ipv6/conf/default/disable_ipv6",
            ]),
        ]
    }

    pub fn traffic_command(&self) -> Vec<String> {
        [
            "ip",
            "netns",
            "exec",
            &self.namespace,
            "ping",
            "-4",
            "-q",
            "-i",
            "0.02",
            "-W",
            "1",
            "-c",
            "1000",
            "192.0.2.1",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::TopologyPlan;

    #[test]
    fn topology_isolates_peer_in_netns_and_disables_ipv6_noise() {
        let plan = TopologyPlan::default();
        assert_eq!(plan.host_interface, "loimi0");
        assert_eq!(plan.peer_interface, "loimi-peer0");
        assert_eq!(plan.namespace, "loimi-probe-ns");
        let commands = plan.setup_commands();
        assert!(commands.iter().any(|command| command
            == &vec![
                "ip",
                "link",
                "set",
                "loimi-peer0",
                "netns",
                "loimi-probe-ns"
            ]));
        assert!(commands.iter().any(|command| {
            command
                .iter()
                .any(|arg| arg.contains("ipv6/conf/all/disable_ipv6"))
        }));
        assert!(
            commands
                .iter()
                .any(|command| command == &vec!["mkdir", "-p", "/run/netns", "/var/run/netns"])
        );
        assert_eq!(
            plan.traffic_command(),
            vec![
                "ip",
                "netns",
                "exec",
                "loimi-probe-ns",
                "ping",
                "-4",
                "-q",
                "-i",
                "0.02",
                "-W",
                "1",
                "-c",
                "1000",
                "192.0.2.1",
            ]
        );
    }

    #[test]
    fn topology_rejects_invalid_interface_names() {
        assert!(TopologyPlan::new("", "loimi-peer0", "loimi-probe-ns").is_err());
        assert!(TopologyPlan::new("loimi0", "loimi-peer0", "../escape").is_err());
    }
}
