//! Live LAN smoke probe: exercises the production seams against a real kernel.
//!
//! Run inside a throwaway network namespace, e.g.
//! `unshare -rn -- target/debug/examples/lan_live_probe <config.toml>`.
//! It is evidence of **escape-hatch** wiring (real nft, real `/proc` sysctl, real
//! sockets), not a substitute for the contract tests and not a verification gate.
//! The example requires `--features nat-netfilter`: the default build has no
//! `nft` code path to probe, and a probe that compiled in that build would claim
//! a backend the binary does not contain.

use loimi_core::{
    config::Config,
    lan::{
        CommandRunner, LanDependencies, LanPlan, LanService, NatController, SocketLanRuntime,
        SystemClock, SystemCommandRunner, TomlLeaseStore,
    },
};
use std::{net::UdpSocket, sync::Arc, time::Duration};

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: lan_live_probe <config.toml>");
    let text = std::fs::read_to_string(&path).expect("config readable");
    let config = Config::parse(&text).expect("config valid");
    let plan = LanPlan::from_config(&config)
        .expect("plan")
        .expect("lan enabled");
    println!("PLAN {}", serde_json::to_string(&plan.view()).unwrap());

    let controller = NatController::new(&plan, Arc::new(SystemCommandRunner));
    println!(
        "NAT_BEFORE {}",
        serde_json::to_string(&controller.status()).unwrap()
    );

    let service = LanService::new(
        &config,
        LanDependencies {
            runtime: Arc::new(SocketLanRuntime::new()),
            nat: Arc::new(NatController::new(&plan, Arc::new(SystemCommandRunner))),
            leases: Arc::new(TomlLeaseStore::new(plan.lease_path())),
            clock: Arc::new(SystemClock),
        },
    )
    .expect("service");
    match service.start() {
        Ok(status) => println!("START {}", serde_json::to_string(&status).unwrap()),
        Err(error) => {
            println!(
                "START_ERR {} {} {}",
                error.stage(),
                error.kind().unwrap_or("-"),
                error.message()
            );
            println!(
                "STATUS {}",
                serde_json::to_string(&service.status().unwrap()).unwrap()
            );
            return;
        }
    }
    let runner = SystemCommandRunner;
    println!(
        "NFT_TABLE_WHILE_RUNNING {:?}",
        runner.run("nft", &["list", "table", "ip", "loimi"])
    );

    // Real DHCP DISCOVER on the wire. The reply is broadcast, which an
    // unconfigured namespace cannot route, so the observable is the lease the
    // server persisted plus the counters it recorded.
    let discover = dhcp_discover([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01], 0x0bad_cafe);
    let dhcp_client = UdpSocket::bind("0.0.0.0:68").expect("dhcp client port 68");
    dhcp_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    dhcp_client
        .send_to(&discover, "127.0.0.1:67")
        .expect("discover sent");
    let mut buffer = [0u8; 1500];
    match dhcp_client.recv_from(&mut buffer) {
        Ok((size, peer)) => println!("DHCP_REPLY size={size} from={peer}"),
        Err(error) => println!("DHCP_REPLY_ERR {error}"),
    }
    std::thread::sleep(Duration::from_millis(200));

    // Real DHCP REQUEST for the address the OFFER just named.
    let request = dhcp_request(
        [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01],
        0x0bad_cafe,
        [127, 0, 0, 100],
    );
    dhcp_client
        .send_to(&request, "127.0.0.1:67")
        .expect("request sent");
    match dhcp_client.recv_from(&mut buffer) {
        Ok((size, peer)) => println!("DHCP_ACK size={size} from={peer}"),
        Err(error) => println!("DHCP_ACK_ERR {error}"),
    }
    std::thread::sleep(Duration::from_millis(200));
    println!(
        "LEASES {:?}",
        std::fs::read_to_string(plan.lease_path()).unwrap_or_default()
    );

    // Real DNS query to the bound LAN listener.
    let query = dns_query(0x4242, "example.test");
    let dns_client = UdpSocket::bind("127.0.0.1:0").expect("dns client");
    dns_client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    dns_client
        .send_to(&query, plan.dns_listen())
        .expect("dns query sent");
    match dns_client.recv_from(&mut buffer) {
        Ok((size, peer)) => {
            let reply = &buffer[..size];
            println!(
                "DNS_REPLY from={peer} xid={:02x}{:02x} qr={} rcode={} len={size}",
                reply[0],
                reply[1],
                (reply[2] >> 7) & 1,
                reply[3] & 0x0f
            );
        }
        Err(error) => println!("DNS_REPLY_ERR {error}"),
    }

    println!(
        "STATUS {}",
        serde_json::to_string(&service.status().unwrap()).unwrap()
    );
    println!("STOP {:?}", service.stop().map(|status| status.state));
    println!(
        "NFT_TABLE_AFTER {:?}",
        runner.run("nft", &["list", "table", "ip", "loimi"])
    );
    println!(
        "NAT_AFTER {}",
        serde_json::to_string(&controller.status()).unwrap()
    );
}

fn dhcp_discover(mac: [u8; 6], xid: u32) -> Vec<u8> {
    let mut frame = vec![0u8; 240];
    frame[0] = 1;
    frame[1] = 1;
    frame[2] = 6;
    frame[4..8].copy_from_slice(&xid.to_be_bytes());
    // No broadcast flag: the reply must be unicast to the offered yiaddr.
    frame[10..12].copy_from_slice(&0u16.to_be_bytes());
    frame[28..34].copy_from_slice(&mac);
    frame[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
    frame.extend_from_slice(&[53, 1, 1, 12, 6]);
    frame.extend_from_slice(b"probe1");
    frame.push(255);
    frame
}

fn dhcp_request(mac: [u8; 6], xid: u32, address: [u8; 4]) -> Vec<u8> {
    let mut frame = dhcp_discover(mac, xid);
    frame[10..12].copy_from_slice(&0u16.to_be_bytes());
    // Replace the head of the option area with REQUEST + requested address.
    frame.truncate(240);
    frame.extend_from_slice(&[53, 1, 3, 50, 4]);
    frame.extend_from_slice(&address);
    frame.extend_from_slice(&[54, 4, 127, 0, 0, 1, 255]);
    frame
}

fn dns_query(xid: u16, name: &str) -> Vec<u8> {
    let mut query = Vec::new();
    query.extend_from_slice(&xid.to_be_bytes());
    query.extend_from_slice(&0x0100u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&[0; 6]);
    for label in name.split('.') {
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query
}
