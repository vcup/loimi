use super::Contract;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationSummary {
    pub id: String,
    pub phase: String,
    #[serde(default)]
    pub observed_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Interface {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub link_state: String,
    #[serde(default)]
    pub carrier: Option<bool>,
    #[serde(default)]
    pub mac: Option<String>,
    #[serde(default)]
    pub mtu: u32,
    #[serde(default)]
    pub addresses: Option<Vec<Address>>,
    #[serde(default)]
    pub observed_at: String,
    /// Peer ifindex from sysfs `iflink` (a number on the wire); `None` when
    /// unobserved.
    #[serde(default)]
    pub iflink: Option<u32>,
    #[serde(default)]
    pub master: Option<String>,
    /// `None` = not a bridge (or unreadable); `Some(vec![])` = observed bridge
    /// with no ports. The distinction is preserved, never collapsed.
    #[serde(default)]
    pub bridge_members: Option<Vec<String>>,
    #[serde(default)]
    pub netns: Option<String>,
    #[serde(default)]
    pub active_operation: Option<OperationSummary>,
}

impl Interface {
    /// Bridge members as an observed list, or `None` when the interface is not
    /// a bridge / the list was unreadable.
    pub fn members(&self) -> Option<&[String]> {
        self.bridge_members.as_deref()
    }

    /// The observed peer interface name for a veth pair, resolved through
    /// `iflink` against the same inventory. `None` when no peer is observed.
    pub fn peer<'a>(&self, inventory: &'a [Interface]) -> Option<&'a Interface> {
        let link = self.iflink?;
        inventory
            .iter()
            .find(|candidate| {
                candidate.iflink == Some(link)
                    && candidate.id != self.id
                    && candidate.iflink != Some(link)
            })
            .or_else(|| {
                inventory
                    .iter()
                    .find(|candidate| candidate.iflink == Some(link) && candidate.id != self.id)
            })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Interfaces {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub interfaces: Vec<Interface>,
}

impl Contract for Interfaces {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AddressView {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
}

impl AddressView {
    pub fn canonical(&self) -> String {
        format!("{}/{}", self.address, self.prefixlen)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct InterfaceStateView {
    #[serde(default)]
    pub admin_state: Option<String>,
    #[serde(default)]
    pub addresses: Option<Vec<AddressView>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Writable {
    #[serde(default)]
    pub admin_state: bool,
    #[serde(default)]
    pub ipv4_add: bool,
    #[serde(default)]
    pub ipv4_replace: bool,
    #[serde(default)]
    pub unsupported_reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ManagementBinding {
    #[serde(default)]
    pub carries_management: Option<bool>,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ClientRequirements {
    pub min_build: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ConfigView {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub interface_id: String,
    pub name: String,
    #[serde(default)]
    pub config_revision: Option<String>,
    #[serde(default)]
    pub revision_scope: Option<String>,
    #[serde(default)]
    pub desired: Option<InterfaceStateView>,
    #[serde(default)]
    pub effective: Option<InterfaceStateView>,
    #[serde(default)]
    pub applied: Option<InterfaceStateView>,
    #[serde(default)]
    pub applied_unavailable_reason: Option<String>,
    #[serde(default)]
    pub actual: Option<InterfaceStateView>,
    #[serde(default)]
    pub writable: Option<Writable>,
    #[serde(default)]
    pub management_binding: Option<ManagementBinding>,
    #[serde(default)]
    pub last_operation: Option<OperationSummary>,
    #[serde(default)]
    pub active_operation: Option<OperationSummary>,
    #[serde(default)]
    pub client_requirements: Option<ClientRequirements>,
}

impl Contract for ConfigView {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}
