pub mod config;
pub mod dhcp_client;
pub mod dns;
pub mod error;
pub mod ipv6;
mod kdl_config;
pub mod lan;
pub mod network;
pub mod network_config;
pub mod observation;
pub mod ownct;
pub mod pppoe;
pub mod proxy;
pub mod status;
pub mod uplinks;
pub mod wan;
pub use wan::active;
pub mod wan_dhcp;
pub mod zone_serial;

pub use observation::{SOURCE_REVISION, captured_at};

pub use config::Config;
pub use dns::{DnsAnswer, DnsResolver, DnsResponse};
pub use error::Error;
pub use network::{InterfaceAddress, InterfaceInventory, NetworkInterface};
pub use status::StatusService;
pub use status::{ComponentStatus, ServiceStatus};
