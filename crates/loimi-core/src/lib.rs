pub mod config;
pub mod dns;
pub mod error;
pub mod lan;
pub mod network;
pub mod network_config;
pub mod observation;
pub mod status;

pub use observation::{SOURCE_REVISION, captured_at};

pub use config::Config;
pub use dns::{DnsAnswer, DnsResolver, DnsResponse};
pub use error::Error;
pub use network::{InterfaceAddress, InterfaceInventory, NetworkInterface};
pub use status::StatusService;
pub use status::{ComponentStatus, ServiceStatus};
