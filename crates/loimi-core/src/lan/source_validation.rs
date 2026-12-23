//! Source-address validation uses kernel reverse-path filtering to reject
//! forged LAN sources on the WAN uplink (audit P0-A).
//!
//! # Why `rp_filter`, and what the measurements forced
//!
//! `net.ipv4.conf.<if>.rp_filter = 1` (strict) drops an inbound packet whose
//! **reverse** route does not leave through the interface it arrived on. For a
//! forged LAN source arriving on the WAN uplink the reverse route points at the
//! LAN interface, so the packet is dropped in the input path. Measured in four
//! network namespaces joined by veth pairs (`lan 10.14.0.50` — `gw` — `wan
//! 10.13.0.2`, plus `srv 10.15.0.2`), forged frame injected from `wan` with
//! `IP_HDRINCL`, observation at `srv`:
//!
//! | variant | forged `10.14.0.100` from WAN | legit `10.14.0.50` |
//! | --- | --- | --- |
//! | shipped default (nothing written) | **delivered**, `SRC=10.14.0.100` | delivered |
//! | `conf.wan=1`, `conf.all=0` | **dropped** (zero delivery) | delivered |
//! | `conf.wan=1`, **`conf.all=2`** | **delivered** — silently | delivered |
//! | `conf.wan=1`, `conf.all=1` | dropped | delivered |
//!
//! The third row is the finding that shapes this module. The kernel's effective
//! value is `max(conf.<if>, conf.all)`, so a namespace-wide `2` (loose) **silently
//! overrides** a per-interface `1`. Writing the interface alone and reporting
//! success would be exactly the "claim without evidence" this codebase forbids.
//! [`SourceValidation::apply`] therefore writes **nothing** while an override is in
//! place — not `conf.all`, not the interface, not a record — and leaves the gateway
//! forwarding with `strict=false` and the [`OVERRIDE`] reason: the host keeps its
//! namespace-wide `2`, and the status names the reverse-path gap instead of claiming
//! protection that is not in effect.
//!
//! # What it deliberately does not do
//!
//! * **It never writes `net.ipv4.conf.all.rp_filter`.** That value is shared with
//!   every interface in the namespace, including tunnels and container bridges this
//!   gateway does not own, and `2` is a common operator setting precisely because
//!   strict breaks asymmetric routing. Lowering it would be a namespace-wide
//!   change made on the operator's behalf; the status names it instead.
//! * **It never writes the LAN interface.** A routed LAN — a downstream router, a
//!   second uplink, a policy route that sends a client's `/32` out the WAN — has an
//!   asymmetric reverse path *by design*, and strict `rp_filter` on the LAN ingress
//!   drops that legitimate client. Measured: with `10.14.0.50/32` routed via the
//!   WAN and the LAN interface strict, the legitimate client's packets were
//!   **dropped**; with the LAN interface left loose and the WAN interface strict
//!   they were forwarded and the forgery was still dropped. So the LAN side stays
//!   loose — and the consequence is named: a LAN host forging a *WAN* source is not
//!   dropped by this mechanism (that direction needs a source-prefix check, which
//!   is the v0.3.1 eBPF datapath's job; see the design doc §5.5).
//! * **It does not use counters as evidence.** Measured: a strict drop advances
//!   `InReceives` and **nothing else** — `InAddrErrors`, `InDiscards` and the
//!   interface drop counters all stay at zero, so "is it dropping?" cannot be read
//!   from `/proc/net/snmp`. The evidence is the effective sysctl value, read back.
//!
//! # Ownership: one record per namespace, the same owner as forwarding
//!
//! `rp_filter` is per-interface, but the interfaces belong to **one** network
//! namespace, and two slices (`lease_path` A and B) inside it both forward. The
//! exact failure [`crate::lan::forwarding`] documents for `ip_forward` reappears
//! here: A records `2` and writes `1`, B reads `1` (A's value), records `1`, and
//! A's stop restores `2` while B is still forwarding. The record is therefore
//! **one per namespace**, carries the **same owner identity** as the forwarding
//! record (`lease_digest` of the lease path), and keeps its own `flock`. It is a
//! separate file because it describes a different resource (a vector of
//! per-interface sysctls, not one global one), not because it is a different
//! namespace.
//!
//! A **live foreign** record (another slice in this namespace) is refused with
//! [`FOREIGN`] and **zero sysctl writes**; only the owner may write and restore.
//! A record this build cannot prove it may act on — another namespace incarnation,
//! an earlier build's name, a file that cannot be read — is not adopted, restored
//! or rewritten either, but it is **reported**, not a start refusal (P0-5): no
//! sysctl is written, the lifecycle proceeds, and the status carries
//! `restore_pending` with the record's path. Callers apply source validation only
//! after the namespace forwarding record has been granted to them — which is what
//! [`crate::lan::backend::Forwarding::apply`] does, so "may this gateway turn
//! forwarding on" and "may it tighten reverse-path filtering" are one decision,
//! not two.
//!
//! # The namespace is part of the identity, not part of the path (B7)
//!
//! The same defect [`crate::lan::forwarding`] documents applies here, and it was
//! measured here too: the record's path is `<forwarding_state_path 所在目录>/source-validation.toml`,
//! and a directory is not namespaced. Two network namespaces sharing one directory
//! therefore shared one reverse-path record: namespace B adopted the per-interface
//! baselines namespace A had observed (`2`, its own kernel default) and restored
//! them into B's namespace on `stop`, silently loosening `rp_filter` on interfaces
//! B's operator had set to `1`. So [`SourceValidationState`] carries the namespace
//! identity exactly like the forwarding record — `netns_id`, `boot_id` and (B8)
//! `netns_cookie`, because inode numbers are reused inside one boot and the pair
//! alone cannot separate a dead namespace's baselines from a live one's. A record
//! from another namespace incarnation is [`Observation::ForeignNamespace`]: it is
//! never adopted, restored or rewritten (zero sysctl writes), and it is reported as
//! `restore_pending` rather than refusing the start. [`UNKNOWN_STATE`] names a
//! record that carries no namespace (or no incarnation) at all.

use crate::{
    Error,
    lan::{
        forwarding::{FileSerializer, ForwardingSerializer},
        identity::lease_digest,
        netns::{
            NetnsIdentity, SupersededForm, SupersededRecord, is_boot_id, is_netns_cookie,
            is_netns_id, superseded_record,
        },
        plan::LanPlan,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Resolve the policy from whether an ingress is named. The default.
pub const AUTO: &str = "auto";
/// No source validation: the P0-A gap, chosen explicitly.
pub const OFF: &str = "off";
/// Strict reverse-path filtering on the configured WAN ingress interface(s).
pub const RP_FILTER: &str = "rp_filter";

/// The reason word an overriding `conf.all.rp_filter = 2` produces: the interface
/// cannot be strict, so no `rp_filter` is written and the status reports
/// `strict = false` rather than refusing startup.
pub const OVERRIDE: &str = "source_validation_override";
/// The refusal a record owned by another slice produces. Zero sysctl writes.
pub const FOREIGN: &str = "source_validation_foreign";
/// The refusal a record written in **another network namespace** produces. Zero
/// sysctl writes: the interfaces it names are not this gateway's to loosen.
pub const FOREIGN_NAMESPACE: &str = "source_validation_foreign_namespace";
/// The named form of a record that carries no namespace identity at all (a pre-B7
/// record, or a state file written before this build existed).
pub const UNKNOWN_STATE: &str = "source_validation_state_no_namespace";
/// The named gap of a policy that is on but has no interface to apply it to.
pub const UNCONFIGURED: &str = "source_validation_unconfigured";
/// A configured interface that does not exist in this namespace.
pub const UNKNOWN_INTERFACE: &str = "source_validation_unknown_interface";

/// Schema version of the persisted record.
///
/// Version 2 added `netns_id`/`boot_id`; version 3 added `netns_cookie`. A record of
/// another version is refused like a corrupt one: it is evidence this build cannot
/// read, and versions 1 and 2 in particular cannot be placed in a namespace
/// *incarnation* — version 1 cannot be placed in a namespace at all (B7), version 2
/// cannot tell two incarnations of one nsfs inode apart (B8).
pub const SCHEMA_VERSION: u32 = 3;

/// `lo` is never written: forwarded traffic never arrives through it, and its
/// `rp_filter` cannot affect a packet this gateway forwards.
pub const LOOPBACK: &str = "lo";

/// Which source validation this slice asks for.
///
/// `Auto` exists so that **naming the untrusted ingress is itself the request**:
/// a configuration that says `wan_interface = ["eth0"]` has already told the
/// gateway which traffic it doubts, and defaulting that posture to "validate
/// nothing" is the gap the standard audit calls `P0-A`. `Auto` resolves to
/// [`Self::RpFilter`] exactly when at least one usable ingress is named, and to
/// [`Self::Off`] when none is — so a bare `lan` section (no `wan_interface`)
/// still starts, unchanged, while naming an uplink opts into the check.
///
/// `Off` stays available and explicit: it is the honest word for an operator who
/// knows their topology has asymmetric paths and accepts the gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceValidationPolicy {
    /// Resolve from `wan_interface`: `rp_filter` when a usable ingress is named,
    /// `off` when none is. The default for an omitted `source_validation`.
    Auto,
    /// No writes; the P0-A gap is reported rather than hidden.
    Off,
    /// Strict reverse-path filtering on the configured ingress interface(s).
    RpFilter,
}

impl SourceValidationPolicy {
    /// The stable wire word: what `lan.source-validation` accepts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => AUTO,
            Self::Off => OFF,
            Self::RpFilter => RP_FILTER,
        }
    }

    /// Parses a configured policy, refusing an unknown word by name.
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            AUTO => Ok(Self::Auto),
            OFF => Ok(Self::Off),
            RP_FILTER => Ok(Self::RpFilter),
            other => Err(Error::new(
                "config_lan",
                format!(
                    "lan.source-validation {other:?} is not a policy this build knows; expected \
                     \"auto\" (validate whenever an ingress is named), \"rp_filter\" (strict \
                     reverse-path filtering) or \"off\""
                ),
            )
            .with_kind("invalid_lan_config")),
        }
    }

    /// Resolves `auto` against the interfaces this slice can actually write.
    ///
    /// The resolution is a **pure function of the configuration**: it never
    /// consults `/proc`, so a plan always knows which policy it will attempt. The
    /// result is the only value the rest of the module acts on, and the configured
    /// word is what the status reports beside it — a reader must be able to tell
    /// "I asked for auto and it resolved to strict" from "I asked for strict".
    pub fn resolve(self, usable_ingress: usize) -> Self {
        match self {
            Self::Auto if usable_ingress > 0 => Self::RpFilter,
            Self::Auto => Self::Off,
            resolved => resolved,
        }
    }

    /// True when this policy, **as configured**, asks for the reverse-path check.
    ///
    /// `Auto` answers `true`: it asks for the check whenever one can be done, and
    /// the plan's `source_validation_unconfigured` decides the rest. This is the
    /// predicate the configuration gate uses to decide whether naming an ingress
    /// alongside `off` is a contradiction.
    pub fn asks_for_check(self) -> bool {
        matches!(self, Self::Auto | Self::RpFilter)
    }

    /// True when this **resolved** policy writes any sysctl.
    pub fn applies(self) -> bool {
        matches!(self, Self::RpFilter)
    }
}

/// True when `value` is one of the three `rp_filter` values.
fn rp_value(value: &str) -> Option<&str> {
    match value {
        "0" | "1" | "2" => Some(value),
        _ => None,
    }
}

/// The kernel's **effective** `rp_filter` for an interface: `max(conf.<if>, conf.all)`.
///
/// This is the whole reason the module cannot trust its own write. `2` (loose)
/// wins over `1` (strict) no matter which one the interface carries.
pub fn effective(interface_value: &str, all_value: &str) -> Result<u8, Error> {
    let interface = rp_value(interface_value)
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or_else(|| {
            Error::new(
                "lan_source_validation",
                format!("conf.<interface>.rp_filter read {interface_value:?}, not 0/1/2"),
            )
            .with_kind("source_validation_state")
        })?;
    let all = rp_value(all_value)
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or_else(|| {
            Error::new(
                "lan_source_validation",
                format!("conf.all.rp_filter read {all_value:?}, not 0/1/2"),
            )
            .with_kind("source_validation_state")
        })?;
    Ok(interface.max(all))
}

/// True when an effective value is strict.
pub fn is_strict(value: u8) -> bool {
    value == 1
}

/// The `/proc` seam for reverse-path filtering.
///
/// `interfaces` exists so a probe can name the namespace's interfaces without a
/// netlink dependency: the `conf` directory is exactly the set the kernel keeps
/// `rp_filter` for.
pub trait RpFilterSysctl: Send + Sync {
    fn index(&self, _interface: &str) -> Result<Option<u32>, Error> {
        Ok(None)
    }
    fn destroyed(&self, _index: u32) -> Result<bool, Error> {
        Ok(false)
    }
    fn read_owned(&self, interface: &str, _index: Option<u32>) -> Result<String, Error> {
        self.read(interface)
    }
    fn write_owned(&self, interface: &str, value: &str, _index: Option<u32>) -> Result<(), Error> {
        self.write(interface, value)
    }

    fn read(&self, interface: &str) -> Result<String, Error>;
    fn write(&self, interface: &str, value: &str) -> Result<(), Error>;
    fn read_all(&self) -> Result<String, Error>;
    fn write_all(&self, value: &str) -> Result<(), Error>;
    fn interfaces(&self) -> Result<Vec<String>, Error>;
}

/// `/proc/sys/net/ipv4` under a configurable root, so tests can decide every
/// value without touching the host.
#[derive(Debug, Clone)]
pub struct ProcRpFilter {
    root: PathBuf,
}

impl ProcRpFilter {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn system() -> Self {
        Self::new("/proc/sys/net/ipv4")
    }

    fn interface_path(&self, interface: &str) -> PathBuf {
        self.root.join("conf").join(interface).join("rp_filter")
    }

    fn all_path(&self) -> PathBuf {
        self.root.join("conf").join("all").join("rp_filter")
    }

    fn read_value(&self, path: &Path) -> Result<String, Error> {
        std::fs::read_to_string(path)
            .map(|text| text.trim().to_owned())
            .map_err(|error| {
                Error::new(
                    "lan_source_validation",
                    format!("{}: {error}", path.display()),
                )
                .with_kind("source_validation_unreadable")
            })
    }

    fn write_value(&self, path: &Path, value: &str) -> Result<(), Error> {
        std::fs::write(path, format!("{value}\n")).map_err(|error| {
            Error::new(
                "lan_source_validation",
                format!("{}: {error}", path.display()),
            )
            .with_kind("source_validation_write")
        })
    }
}

impl Default for ProcRpFilter {
    fn default() -> Self {
        Self::system()
    }
}

fn restore_interface(
    sysctl: &dyn RpFilterSysctl,
    interface: &str,
    baseline: &str,
    index: Option<u32>,
) -> Result<Option<String>, Error> {
    if let Some(id) = index
        && sysctl.destroyed(id)?
    {
        return Ok(None);
    }
    let result = sysctl
        .write_owned(interface, baseline, index)
        .and_then(|()| sysctl.read_owned(interface, index));
    // The link can also disappear between open, write and readback.
    if let Some(id) = index
        && sysctl.destroyed(id)?
    {
        return Ok(None);
    }
    result.map(Some)
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    #[test]
    fn destroyed_link_skips_replacement_and_live_write_errors_propagate() {
        let root = tempfile::tempdir().unwrap();
        let sys = ProcRpFilter::new(root.path());
        let file = sys.interface_path("ppp0");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "2\n").unwrap();
        assert_eq!(
            restore_interface(&sys, "ppp0", "1", Some(i32::MAX as u32)).unwrap(),
            None
        );
        assert_eq!(sys.read("ppp0").unwrap(), "2");
        let live = ProcRpFilter::system().index("lo").unwrap();
        assert!(restore_interface(&sys, "ppp0", "1", live).is_err());
        assert_eq!(sys.read("ppp0").unwrap(), "2");
        assert_eq!(
            restore_interface(&sys, "missing", "1", live)
                .unwrap_err()
                .kind(),
            Some("source_validation_write")
        );
    }
}

fn write_error(path: &Path, error: io::Error) -> Error {
    Error::new(
        "lan_source_validation",
        format!("{}: {error}", path.display()),
    )
    .with_kind("source_validation_write")
}

impl RpFilterSysctl for ProcRpFilter {
    fn read_owned(&self, interface: &str, index: Option<u32>) -> Result<String, Error> {
        let value = self.read(interface)?;
        if self.root == Path::new("/proc/sys/net/ipv4")
            && (index.is_none() || self.index(interface)? != index)
        {
            return Err(Error::new(
                "lan_source_validation",
                format!("cannot confirm rp_filter on {interface}: interface identity changed or was not recorded"),
            )
            .with_kind("source_validation_readback"));
        }
        Ok(value)
    }

    fn index(&self, interface: &str) -> Result<Option<u32>, Error> {
        if self.root != Path::new("/proc/sys/net/ipv4") {
            return Ok(None);
        }
        let name = std::ffi::CString::new(interface)
            .map_err(|_| Error::new("lan_source_validation", "invalid interface"))?;
        // SAFETY: name is NUL terminated and lives through the call.
        let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
        if index == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Some(index))
    }

    fn write_owned(&self, interface: &str, value: &str, index: Option<u32>) -> Result<(), Error> {
        use std::io::Write;
        let Some(index) = index else {
            if self.root == Path::new("/proc/sys/net/ipv4") {
                return Err(Error::new(
                    "lan_source_validation",
                    "cannot restore interface without recorded index",
                ));
            }
            return self.write(interface, value);
        };
        // Open before checking identity so a later rename cannot redirect this write.
        let path = self.interface_path(interface);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|e| write_error(&path, e))?;
        if self.index(interface)? != Some(index) {
            return Err(Error::new(
                "lan_source_validation",
                "interface changed during rp_filter update",
            ));
        }
        writeln!(file, "{value}").map_err(|e| write_error(&path, e))
    }

    fn destroyed(&self, index: u32) -> Result<bool, Error> {
        let mut name = [0; libc::IF_NAMESIZE];
        // SAFETY: name has the IF_NAMESIZE writable bytes required by libc.
        if !unsafe { libc::if_indextoname(index, name.as_mut_ptr()) }.is_null() {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::ENODEV)) {
            Ok(true)
        } else {
            Err(error.into())
        }
    }

    fn read(&self, interface: &str) -> Result<String, Error> {
        self.read_value(&self.interface_path(interface))
    }

    fn write(&self, interface: &str, value: &str) -> Result<(), Error> {
        self.write_value(&self.interface_path(interface), value)
    }

    fn read_all(&self) -> Result<String, Error> {
        self.read_value(&self.all_path())
    }

    fn write_all(&self, value: &str) -> Result<(), Error> {
        self.write_value(&self.all_path(), value)
    }

    fn interfaces(&self) -> Result<Vec<String>, Error> {
        let directory = self.root.join("conf");
        let entries = std::fs::read_dir(&directory).map_err(|error| {
            Error::new(
                "lan_source_validation",
                format!("{}: {error}", directory.display()),
            )
            .with_kind("source_validation_unreadable")
        })?;
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().join("rp_filter").is_file())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .collect();
        names.sort();
        Ok(names)
    }
}

/// One interface's pre-write value, which is the only value a release may restore.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceBaseline {
    pub interface: Option<String>,
    pub baseline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ifindex: Option<u32>,
}

/// The persisted record. Every field is optional in the *type* so a damaged file
/// decodes and is then refused with a reason instead of failing somewhere that
/// cannot say why — the same shape [`crate::lan::forwarding::ForwardingState`] uses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceValidationState {
    pub schema_version: Option<u32>,
    /// The network-namespace inode these baselines were observed in
    /// (`/proc/self/ns/net`). Required: an interface baseline is a fact about one
    /// namespace's interfaces, so a record that cannot be placed is refused rather
    /// than applied to whichever namespace happens to read it.
    pub netns_id: Option<String>,
    /// The boot the namespace belongs to. Required with `netns_id`: nsfs inode
    /// numbers recur across boots, and `rp_filter` baselines outlive a reboot
    /// whenever the record is on a durable filesystem.
    pub boot_id: Option<String>,
    /// The namespace **incarnation** (`SO_NETNS_COOKIE`). Required with the other
    /// two: inode numbers are reused *inside* one boot as well, so an inode with its
    /// boot cannot separate a dead namespace's baselines from a live one's (B8) —
    /// adopting them would rewrite `rp_filter` on interfaces this gateway never
    /// observed.
    pub netns_cookie: Option<String>,
    /// The lease digest of the slice that owns this namespace's rp_filter writes.
    pub owner: Option<String>,
    pub policy: Option<String>,
    #[serde(default)]
    pub interfaces: Option<Vec<InterfaceBaseline>>,
    /// Whether this epoch has written the sysctls, which is what lets a rollback
    /// tell "recorded, nothing written" from "recorded and written".
    pub applied: Option<bool>,
}

impl SourceValidationState {
    pub fn claimed(
        netns: &NetnsIdentity,
        owner: &str,
        policy: &str,
        baselines: &[(String, String)],
    ) -> Self {
        Self {
            schema_version: Some(SCHEMA_VERSION),
            netns_id: Some(netns.netns_id().to_owned()),
            boot_id: Some(netns.boot_id().to_owned()),
            netns_cookie: Some(netns.cookie().to_owned()),
            owner: Some(owner.to_owned()),
            policy: Some(policy.to_owned()),
            interfaces: Some(
                baselines
                    .iter()
                    .map(|(interface, baseline)| InterfaceBaseline {
                        interface: Some(interface.clone()),
                        baseline: Some(baseline.clone()),
                        ifindex: None,
                    })
                    .collect(),
            ),
            applied: Some(false),
        }
    }

    /// Decodes the record, or names why this build cannot use it.
    pub fn decode(&self, path: &Path) -> Result<DecodedState, Error> {
        if let Some(version) = self.schema_version
            && version != SCHEMA_VERSION
        {
            // The incarnation word, not the layer's generic `source_validation_state`:
            // a v2 record is a readable pre-B8 record whose only defect is that it
            // cannot name the incarnation, which is exactly what [`UNKNOWN_STATE`]
            // means. `refusal::RECORD_REFUSALS` then answers `409` with
            // `delete_stale_record` instead of a `500` "this gateway is broken".
            return Err(state_error_kind(
                path,
                UNKNOWN_STATE,
                format!(
                    "schema_version {version} is not {SCHEMA_VERSION}; this build's record \
                     names the network namespace *incarnation* it belongs to \
                     (netns_id/boot_id/netns_cookie), and one that does not cannot be \
                     placed: version 1 names no namespace at all and version 2 cannot tell \
                     two incarnations of one nsfs inode apart. Its default name also moved: \
                     this build writes {}, while version 2 builds wrote {} for the same \
                     inode. Safe upgrade, in this order: (1) read this file first — the \
                     per-interface baselines in it are the only evidence of what rp_filter \
                     was before the previous build wrote it; (2) set \
                     conf.<interface>.rp_filter back to those values if they are what this \
                     namespace should hold, because the next start records whatever it \
                     observes; (3) delete it; (4) start again",
                    self.expected_incarnation_path(),
                    self.expected_b7_path()
                ),
            ));
        }
        let Some(netns_id) = self.netns_id.as_deref().filter(|item| is_netns_id(item)) else {
            return Err(state_error_kind(
                path,
                UNKNOWN_STATE,
                format!(
                    "{UNKNOWN_STATE}: the record carries no network-namespace identity \
                     (netns_id {:?}); per-interface rp_filter baselines belong to one \
                     namespace's interfaces, so this build refuses to restore them into \
                     whichever namespace reads the file: delete it and let the next start \
                     record a fresh pre-state",
                    self.netns_id
                ),
            ));
        };
        let Some(boot_id) = self.boot_id.as_deref().filter(|item| is_boot_id(item)) else {
            return Err(state_error_kind(
                path,
                UNKNOWN_STATE,
                format!(
                    "{UNKNOWN_STATE}: the record carries no boot identity (boot_id {:?}); \
                     namespace inode numbers recur across boots, so an inode without its \
                     boot cannot name a record that outlives one",
                    self.boot_id
                ),
            ));
        };
        let Some(cookie) = self
            .netns_cookie
            .as_deref()
            .filter(|item| is_netns_cookie(item))
        else {
            return Err(state_error_kind(
                path,
                UNKNOWN_STATE,
                format!(
                    "{UNKNOWN_STATE}: the record carries no namespace-incarnation \
                     identity (netns_cookie {:?}); network-namespace inode numbers are \
                     reused inside one boot, so an inode with its boot but without the \
                     incarnation cookie names a namespace this gateway cannot prove it \
                     is in, and its per-interface rp_filter baselines would be restored \
                     onto interfaces it never observed: delete it and let the next start \
                     record a fresh pre-state",
                    self.netns_cookie
                ),
            ));
        };
        let Some(owner) = self.owner.as_deref().filter(|item| !item.is_empty()) else {
            return Err(state_error(path, String::from("carries no owner identity")));
        };
        if !crate::lan::identity::is_lease_digest(owner) {
            return Err(state_error(
                path,
                format!("owner {owner:?} is not a lease digest"),
            ));
        }
        let Some(policy) = self.policy.as_deref() else {
            return Err(state_error(path, String::from("names no policy")));
        };
        let policy = SourceValidationPolicy::parse(policy).map_err(|_| {
            state_error(
                path,
                format!("policy {policy:?} is not one this build knows"),
            )
        })?;
        // A record names what was **applied**, never what was asked for: `auto` is
        // not a state this module can have written, so a record carrying it is
        // evidence this build cannot interpret rather than a policy to reuse.
        if policy == SourceValidationPolicy::Auto {
            return Err(state_error(
                path,
                String::from(
                    "records policy \"auto\", which is a configuration word and never an applied \
                     one; this build cannot tell which policy wrote these baselines",
                ),
            ));
        }
        let Some(baselines) = self.interfaces.as_deref() else {
            return Err(state_error(path, String::from("carries no interface list")));
        };
        let mut indices = BTreeMap::new();
        let mut decoded = Vec::with_capacity(baselines.len());
        for entry in baselines {
            let Some(interface) = entry.interface.as_deref().filter(|item| !item.is_empty()) else {
                return Err(state_error(
                    path,
                    String::from("carries an unnamed interface"),
                ));
            };
            let Some(baseline) = entry.baseline.as_deref().and_then(rp_value) else {
                return Err(state_error(
                    path,
                    format!(
                        "baseline {:?} for {interface} is not an rp_filter value (0, 1 or 2)",
                        entry.baseline
                    ),
                ));
            };
            if let Some(id) = entry.ifindex {
                if id == 0 {
                    return Err(state_error(path, "invalid interface index".into()));
                }
                indices.insert(interface.to_owned(), id);
            }
            decoded.push((interface.to_owned(), baseline.to_owned()));
        }
        Ok(DecodedState {
            netns: NetnsIdentity::new(netns_id, boot_id, cookie)?,
            owner: owner.to_owned(),
            policy,
            baselines: decoded,
            indices,
            applied: self.applied.unwrap_or(true),
        })
    }

    /// The path this build writes for the incarnation the record *does* name, or the
    /// name template when the record cannot name one — a message must never invent an
    /// incarnation, because `source-validation-0-0.toml` reads like a real path.
    fn expected_incarnation_path(&self) -> String {
        match (
            self.netns_id.as_deref(),
            self.boot_id.as_deref(),
            self.netns_cookie.as_deref(),
        ) {
            (Some(netns_id), Some(boot_id), Some(cookie)) => {
                match NetnsIdentity::new(netns_id, boot_id, cookie) {
                    Ok(identity) => identity
                        .source_validation_state_path()
                        .display()
                        .to_string(),
                    Err(_) => Self::incarnation_name_template(),
                }
            }
            _ => Self::incarnation_name_template(),
        }
    }

    /// The name template, spelled once, for a record whose incarnation cannot be read.
    fn incarnation_name_template() -> String {
        format!(
            "{}/{}<inode>-<cookie>{}",
            crate::lan::netns::RECORD_DIRECTORY,
            crate::lan::netns::SOURCE_VALIDATION_PREFIX,
            crate::lan::netns::RECORD_SUFFIX
        )
    }

    /// The B7 default name for the inode this record names, or the template.
    fn expected_b7_path(&self) -> String {
        match self.netns_id.as_deref() {
            Some(inode) => crate::lan::netns::b7_source_validation_path(inode)
                .display()
                .to_string(),
            None => format!(
                "{}/{}<inode>{}",
                crate::lan::netns::RECORD_DIRECTORY,
                crate::lan::netns::SOURCE_VALIDATION_PREFIX,
                crate::lan::netns::RECORD_SUFFIX
            ),
        }
    }
}

/// One decoded record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedState {
    /// The namespace whose interfaces these baselines describe.
    pub netns: NetnsIdentity,
    pub owner: String,
    pub policy: SourceValidationPolicy,
    pub baselines: Vec<(String, String)>,
    indices: BTreeMap<String, u32>,
    pub applied: bool,
}

/// The record as this slice reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Absent,
    /// This slice's record, in this namespace.
    Ours(DecodedState),
    /// Another slice's record **in this namespace**.
    Foreign(DecodedState),
    /// A record written in another network namespace (or another boot). Its
    /// interfaces are not this gateway's, so nothing in it may be restored here.
    /// Unprovable (P0-5): reported as `restore_pending`, never adopted or deleted,
    /// and not a start refusal.
    ForeignNamespace(DecodedState),
    /// The record cannot be read or interpreted. Never treated as absence: the file
    /// is evidence, so it is reported as `restore_pending` and left as found.
    Unreadable(Error),
    /// An **earlier build's default record** sits where this build no longer looks:
    /// B7's `source-validation-<inode>.toml`, or the pre-B7 shared
    /// `source-validation.toml`.
    ///
    /// Invisible before, and that was the measured defect (M-b, the reverse-path
    /// half): the derived name carries the cookie, so a v2 record at B7's name was
    /// never opened, the derived name read as "no record", and the interfaces the old
    /// build made strict were left strict with nobody's name on them. The report
    /// names the file, the baselines in it, and the upgrade steps; the record is
    /// never adopted.
    Superseded(SupersededRecord),
}

impl Observation {
    /// True for another slice's record **in this namespace**: the one ownership
    /// collision a write must never cross.
    pub fn is_live_foreign(&self) -> bool {
        matches!(self, Self::Foreign(_))
    }

    /// True when a record exists that this build cannot prove it may act on:
    /// another namespace incarnation, an earlier build's default name, or an
    /// unreadable/corrupt record.
    ///
    /// Such a record is never adopted, deleted or restored, and its baselines are
    /// never written back. The lifecycle reports it as `restore_pending` with its
    /// path instead of refusing the start.
    pub fn is_unprovable(&self) -> bool {
        matches!(
            self,
            Self::ForeignNamespace(_) | Self::Unreadable(_) | Self::Superseded(_)
        )
    }

    pub fn is_ours(&self) -> bool {
        matches!(self, Self::Ours(_))
    }

    /// The decoded record, whoever it belongs to.
    pub fn decoded(&self) -> Option<&DecodedState> {
        match self {
            Self::Ours(state) | Self::Foreign(state) | Self::ForeignNamespace(state) => Some(state),
            _ => None,
        }
    }

    /// The earlier build's record this observation met, if any.
    pub fn superseded(&self) -> Option<&SupersededRecord> {
        match self {
            Self::Superseded(record) => Some(record),
            _ => None,
        }
    }
}

/// The record file, replaced atomically (a half-written record must never be
/// readable as an owner's pre-state).
#[derive(Debug, Clone)]
pub struct TomlSourceValidationStore {
    path: PathBuf,
}

impl TomlSourceValidationStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn load(&self) -> Result<Option<SourceValidationState>, Error> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(state_error(&self.path, format!("cannot be read: {error}")));
            }
        };
        toml::from_str(&text)
            .map(Some)
            .map_err(|error| state_error(&self.path, format!("is not a valid record: {error}")))
    }

    pub fn save(&self, state: &SourceValidationState) -> Result<(), Error> {
        let text = toml::to_string_pretty(state).map_err(|error| {
            Error::new("lan_source_validation", error.to_string())
                .with_kind("source_validation_state")
        })?;
        let parent = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|error| state_error(parent, format!("cannot be created: {error}")))?;
        let temporary = self.path.with_file_name(format!(
            "{}.{}.tmp",
            file_stem(&self.path),
            std::process::id()
        ));
        let write = || -> io::Result<()> {
            std::fs::write(&temporary, text.as_bytes())?;
            if let Ok(file) = std::fs::File::open(&temporary) {
                file.sync_all()?;
            }
            std::fs::rename(&temporary, &self.path)?;
            if let Ok(directory) = std::fs::File::open(parent) {
                directory.sync_all()?;
            }
            Ok(())
        };
        write().map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            state_error(&self.path, format!("cannot be written: {error}"))
        })
    }

    pub fn clear(&self) -> Result<(), Error> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(state_error(
                    &self.path,
                    format!("cannot be removed: {error}"),
                ));
            }
        }
        if let Some(parent) = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            && let Ok(directory) = std::fs::File::open(parent)
        {
            let _ = directory.sync_all();
        }
        Ok(())
    }
}

/// What one `apply` observed, so a failure unwinds exactly that and no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceValidationGrant {
    /// The interfaces this epoch made strict, and the value each must return to.
    pub baselines: Vec<(String, String)>,
    indices: BTreeMap<String, u32>,
    /// True when *this call* created the record.
    pub record_created: bool,
}

/// The observation a status reports, without mutating anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceValidationObservation {
    /// The configured policy word.
    pub policy: &'static str,
    /// The interfaces this slice's epoch made strict (empty when the policy is
    /// `off` or the record is absent).
    pub interfaces: Vec<String>,
    /// One human-readable reason word, so a reader never invents one.
    pub reason: String,
    /// True when the policy is on **and** provably strict on every interface it
    /// names. The only claim a gateway may make about P0-A.
    pub strict: bool,
}

/// Owns this namespace's `rp_filter` writes for one slice.
pub struct SourceValidation {
    lease_path: PathBuf,
    owner: String,
    /// The network namespace whose interfaces these baselines describe.
    netns: NetnsIdentity,
    /// The **resolved** policy this object acts on (never `Auto`).
    policy: SourceValidationPolicy,
    /// The policy word as configured, so a status can report both.
    configured_policy: SourceValidationPolicy,
    /// The configured ingress interfaces; empty means "policy on, no target".
    configured: Vec<String>,
    /// The LAN ingress, never written (see the module docs).
    lan_interface: Option<String>,
    state_path: PathBuf,
    sysctl: Arc<dyn RpFilterSysctl>,
    store: TomlSourceValidationStore,
    serializer: Arc<FileSerializer>,
}

impl SourceValidation {
    /// Production ownership for `plan`: the plan names the policy, the ingress and
    /// the record's directory; the sysctl is the real `/proc`.
    pub fn system(plan: &LanPlan) -> Self {
        Self::with_sysctl(plan, Arc::new(ProcRpFilter::system()))
    }

    /// The same, with the sysctl seam replaced (a temp `/proc` for a test).
    pub fn with_sysctl(plan: &LanPlan, sysctl: Arc<dyn RpFilterSysctl>) -> Self {
        let state_path = plan.source_validation_state_path();
        Self {
            lease_path: plan.lease_path().to_path_buf(),
            owner: lease_digest(plan.lease_path()),
            netns: plan.netns().clone(),
            policy: plan.source_validation(),
            configured_policy: plan.configured_source_validation(),
            configured: plan.wan_interfaces().to_vec(),
            lan_interface: Some(plan.interface().to_owned()),
            store: TomlSourceValidationStore::new(state_path.clone()),
            serializer: Arc::new(FileSerializer::new(&state_path)),
            state_path,
            sysctl,
        }
    }

    /// This slice's identity in the record.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// The network namespace these baselines describe.
    pub fn netns(&self) -> &NetnsIdentity {
        &self.netns
    }

    /// The namespace's record path.
    pub fn state_path(&self) -> PathBuf {
        self.state_path.clone()
    }

    /// The **resolved** policy this object acts on.
    pub fn policy(&self) -> SourceValidationPolicy {
        self.policy
    }

    /// The policy word as configured (may be `auto`).
    pub fn configured_policy(&self) -> SourceValidationPolicy {
        self.configured_policy
    }

    pub fn lease_path(&self) -> &Path {
        &self.lease_path
    }

    /// The interfaces a policy-on `apply` would write, derived from configuration
    /// only (no `/proc`, no guessing): the configured WAN interface(s), minus the
    /// LAN ingress and minus loopback.
    ///
    /// An empty result is the named gap [`UNCONFIGURED`], and [`SourceValidation::apply`]
    /// **refuses** rather than returning success: a gateway that cannot name the
    /// interface its untrusted traffic arrives on cannot prove the P0-A check is in
    /// place, and starting anyway would run an unprotected gateway that reads as
    /// configured.
    pub fn targets(&self) -> Vec<String> {
        let mut targets: Vec<String> = self
            .configured
            .iter()
            .filter(|name| !name.is_empty())
            .filter(|name| name.as_str() != LOOPBACK)
            .filter(|name| Some(name.as_str()) != self.lan_interface.as_deref())
            .cloned()
            .collect();
        targets.dedup();
        targets
    }

    /// Reads the record into what it means for *this* slice.
    ///
    /// The namespace is compared before the owner, for the same reason and in the
    /// same order as the forwarding record: a baseline recorded on another
    /// namespace's interfaces is not a sibling slice's debt, it is a fact about a
    /// resource this gateway does not have.
    pub fn observe(&self) -> Observation {
        // An earlier build's *default* record outranks this build's own: while one sits
        // at the name this build used to derive, the namespace's reverse-path
        // baselines are exactly what nobody can place, and reading the absence of
        // *this* build's file as "no record" is how interfaces stay strict under a
        // record nobody owns. See [`Observation::Superseded`].
        if let Some(record) = superseded_record(
            &self.state_path,
            crate::lan::netns::SOURCE_VALIDATION_PREFIX,
            &self.netns,
        ) {
            return Observation::Superseded(record);
        }
        match self.store.load() {
            Ok(None) => Observation::Absent,
            Ok(Some(state)) => match state.decode(&self.store.path()) {
                Ok(decoded) if !decoded.netns.same(&self.netns) => {
                    Observation::ForeignNamespace(decoded)
                }
                Ok(decoded) if decoded.owner == self.owner => Observation::Ours(decoded),
                Ok(decoded) => Observation::Foreign(decoded),
                Err(error) => Observation::Unreadable(error),
            },
            Err(error) => Observation::Unreadable(error),
        }
    }

    /// True when this slice must report a reverse-path `restore_pending`.
    ///
    /// True for this slice's own record and for every record this build cannot
    /// prove it may act on: another namespace incarnation, an earlier build's
    /// default name, or one that cannot be read. The caller reports the latter with
    /// the record path; this method alone does not say the slice may restore it.
    /// A **live foreign** record is another slice's and is not pending for this one.
    pub fn restore_pending(&self) -> bool {
        let observation = self.observe();
        observation.is_ours() || observation.is_unprovable()
    }

    /// True only when this slice itself owns a record it must restore.
    ///
    /// Cleanup debt and `需恢复` decisions stay on this narrower question: an
    /// unprovable record is a reported pending observation, not a baseline this
    /// slice can restore or delete.
    pub fn owns_restore_debt(&self) -> bool {
        self.observe().is_ours()
    }

    /// The path and explanation of an unprovable record, for a status report.
    ///
    /// Returns `None` for records this build can act on (a baseline it owns, an
    /// absent record, or a live foreign owner, which is a refusal rather than a
    /// pending observation).
    pub fn unprovable_pending(&self) -> Option<(PathBuf, Error)> {
        match self.observe() {
            Observation::ForeignNamespace(state) => Some((
                self.state_path.clone(),
                self.foreign_namespace_error(&state),
            )),
            Observation::Unreadable(error) => Some((self.state_path.clone(), error)),
            Observation::Superseded(record) => {
                let path = record.path.clone();
                let error = self.superseded_error(&record);
                Some((path, error))
            }
            Observation::Ours(_) | Observation::Foreign(_) | Observation::Absent => None,
        }
    }

    /// The record path a pending report names, for either this slice's own
    /// baseline or an unprovable one. `None` when there is nothing pending.
    pub fn pending_path(&self) -> Option<PathBuf> {
        match self.observe() {
            Observation::Ours(_)
            | Observation::ForeignNamespace(_)
            | Observation::Unreadable(_) => Some(self.state_path.clone()),
            Observation::Superseded(record) => Some(record.path),
            Observation::Absent | Observation::Foreign(_) => None,
        }
    }

    fn foreign_error(&self, state: &DecodedState) -> Error {
        Error::new(
            "lan_source_validation",
            format!(
                "{} is owned by lease {} (policy {}); this slice is lease {} and must not adopt or \
                 overwrite another slice's reverse-path baselines",
                self.state_path.display(),
                state.owner,
                state.policy.as_str(),
                self.owner
            ),
        )
        .with_kind(FOREIGN)
    }

    /// The refusal a record from **another namespace** produces. Zero sysctl writes.
    fn foreign_namespace_error(&self, state: &DecodedState) -> Error {
        Error::new(
            "lan_source_validation",
            format!(
                "{FOREIGN_NAMESPACE}: {} was written in network namespace incarnation {} \
                 by lease {} (policy {}, baselines {:?}), but this gateway is in {}; a \
                 per-interface rp_filter baseline belongs to the interfaces of the \
                 namespace incarnation it was observed in, so this slice writes no sysctl \
                 and restores nothing: point the record at this namespace's own path (the \
                 default is per-incarnation) or let the next start record a fresh \
                 pre-state",
                self.state_path.display(),
                state.netns,
                state.owner,
                state.policy.as_str(),
                state.baselines,
                self.netns
            ),
        )
        .with_kind(FOREIGN_NAMESPACE)
    }

    /// The refusal an **earlier build's default record** produces. Zero sysctl writes.
    ///
    /// The reverse-path half of the same M-b defect: a v2 record at B7's name
    /// (`source-validation-<inode>.toml`) was never opened, so the interfaces the old
    /// build made strict read as "no record" and nothing named them. The refusal has
    /// to carry the two facts only the old file has — **the baselines it holds** (they
    /// are what the previous build overwrote, so they are the values the operator must
    /// decide about) and **the path this build now writes** — and it must not adopt
    /// them: the file names no incarnation, so no incarnation may claim it.
    ///
    /// The kind is [`UNKNOWN_STATE`], which is what the record's own defect is, and
    /// which `refusal::RECORD_REFUSALS` already classifies as `409` +
    /// `delete_stale_record`. The stage stays `lan_source_validation`.
    fn superseded_error(&self, record: &SupersededRecord) -> Error {
        let found = match record.carried.as_deref() {
            // The per-interface baselines, not the whole document: those are the values
            // the previous build overwrote and the ones an operator has to decide about.
            Some(text) => match toml::from_str::<SourceValidationState>(text)
                .ok()
                .and_then(|state| state.interfaces)
                .filter(|interfaces| !interfaces.is_empty())
            {
                Some(interfaces) => format!("It carries baselines {interfaces:?}"),
                None => format!("It carries {text:?}"),
            },
            None => String::from("Its content cannot be read as text"),
        };
        let form = match record.form {
            SupersededForm::Inode => format!(
                "a default record from a build before the namespace-incarnation cookie \
                 (schema_version 2 at {})",
                crate::lan::netns::SOURCE_VALIDATION_PREFIX.to_owned() + "<inode>.toml"
            ),
            SupersededForm::Shared => String::from(
                "the pre-global default record every network namespace on this host shared \
                 (`source-validation.toml`)",
            ),
        };
        state_error_kind(
            &record.path,
            UNKNOWN_STATE,
            format!(
                "{} is {form}; {found}, and this build cannot prove which namespace \
                 incarnation observed those per-interface rp_filter baselines, so they are \
                 refused rather than restored onto interfaces it never observed. This build \
                 keeps one record per incarnation and writes {}. Nothing was written: no \
                 sysctl, no record. Safe upgrade, in this order: (1) read {} and note the \
                 per-interface baselines in it — they are the only evidence of what \
                 rp_filter was before the previous build made those interfaces strict; \
                 (2) set conf.<interface>.rp_filter back to those values if they are what \
                 this namespace should hold; (3) delete {}; (4) run `start` again, which \
                 observes the current values in this namespace incarnation and records them \
                 as a fresh baseline at {}",
                record.path.display(),
                self.state_path.display(),
                record.path.display(),
                record.path.display(),
                self.state_path.display()
            ),
        )
    }

    fn unknown_interface(&self, interface: &str) -> Error {
        Error::new(
            "lan_source_validation",
            format!(
                "lan.wan-interface names {interface:?}, which has no rp_filter in this network \
                 namespace ({} exists); name an interface this namespace has, or drop it from \
                 lan.wan-interface",
                self.sysctl
                    .interfaces()
                    .map(|names| if names.is_empty() {
                        String::from("none")
                    } else {
                        names.join(", ")
                    })
                    .unwrap_or_else(|_| String::from("an unreadable set of"))
            ),
        )
        .with_kind(UNKNOWN_INTERFACE)
    }

    /// The **capability** refusal this plan meets on this host, read-only.
    ///
    /// [`UNKNOWN_INTERFACE`] is reserved for the one case the write path cannot
    /// degrade around: **every** configured ingress is absent here, so there is
    /// nothing to make strict and an explicitly enabled policy would forward
    /// unprotected while reading as configured (fail-closed, and `apply` returns the
    /// same refusal). A *partial* absence is not a capability refusal: the available
    /// ingresses are made strict, the missing ones are reported by the status with
    /// `strict=false` and `source_validation_unreadable` naming them, and the slice
    /// starts. The audit's P0-5 named the old all-or-nothing refusal as over-broad:
    /// a spare WAN that is not plugged in must not refuse the whole LAN.
    ///
    /// An overriding `conf.all.rp_filter = 2` is **not** a refusal here: the write path
    /// tolerates it by writing nothing, and the status reports `strict=false` with
    /// [`OVERRIDE`], so a host with a namespace-wide loose value still starts and
    /// forwards. The write path checks availability for that branch too, with the
    /// same all-missing rule.
    ///
    /// Read-only by construction: it opens no record, writes no sysctl and takes no
    /// lock, and it never reads `conf.all` — an override there is tolerated by `apply`
    /// and reported by the status rather than turned into a start refusal.
    pub fn preflight(&self) -> Option<Error> {
        if !self.policy.applies() {
            return None;
        }
        let targets = self.targets();
        if targets.is_empty() {
            // [`UNCONFIGURED`] is refused by `apply` as a half-configured plan; it is
            // not a capability fact about this host, so it is deliberately not
            // claimed here.
            return None;
        }
        let missing: Vec<String> = targets
            .iter()
            .filter(|interface| self.sysctl.read(interface).is_err())
            .cloned()
            .collect();
        // Only an all-missing set is a capability refusal. One readable ingress is
        // enough to make the policy meaningful; the absent ones are reported as a
        // partial degradation by `apply`/`status`, never as a start refusal.
        if missing.len() == targets.len() {
            return Some(self.unknown_interface(&missing[0]));
        }
        None
    }

    /// Tightens reverse-path filtering on the configured ingress interfaces.
    ///
    /// Order, and why (P0-5):
    ///
    /// 1. An `off` policy is a pure observation.
    /// 2. A policy that is on with **no** usable target is refused
    ///    ([`UNCONFIGURED`], fail-closed: it would forward forged sources while
    ///    reading as configured).
    /// 3. A **live foreign** record — another slice `owner` in this namespace — is
    ///    refused with zero writes. That slice is alive and using the sysctls.
    /// 4. `conf.all.rp_filter = 2` returns **before** any unprovable-record handling:
    ///    the namespace-wide value folds away every per-interface `1`, so no write
    ///    is made at all (no `rp_filter`, no `conf.all`, no record) and the status
    ///    reports `strict=false` with [`OVERRIDE`]. Still refused in this branch:
    ///    all targets missing (the same fail-closed fact as `preflight`).
    /// 5. A record this build cannot prove it may act on — another namespace
    ///    incarnation, an earlier build's default name, or one that cannot be read —
    ///    is **not** refused and not adopted: no write, no record change, no
    ///    restore. Its presence is reported as `restore_pending` with the path;
    ///    because no baseline of this slice exists, this call writes **nothing**
    ///    and the status reports `strict=false`.
    /// 6. This slice's **own** record is reused (a mismatched policy on it still
    ///    refuses: its baselines belong to the other policy). Otherwise baselines
    ///    are recorded **before** the first write, and the effective value read back
    ///    **after** it (a write the kernel folds away is not a protection). A target
    ///    interface that no longer exists is skipped, the remaining ones are made
    ///    strict, and the status reports `strict=false` naming the missing one.
    ///
    /// Idempotent: a retry that meets this slice's own record reuses its recorded
    /// baselines rather than re-recording the value this gateway already wrote —
    /// recording `1` there would permanently lose the true pre-state.
    pub fn apply(&self) -> Result<SourceValidationObservation, Error> {
        if !self.policy.applies() {
            return Ok(self.status());
        }
        let targets = self.targets();
        if targets.is_empty() {
            // Fail-closed, and deliberately not a quiet success. A policy that is
            // **explicitly on** and names no interface it can act on is a
            // half-configured gateway: it would run, forward forged sources, and
            // read as "source validation configured". The configuration stage
            // cannot refuse it (an `off` slice legitimately names nothing), so the
            // refusal belongs here, where the write would have happened.
            return Err(Error::new(
                "lan_source_validation",
                format!(
                    "{UNCONFIGURED}: lan.source-validation {:?} but lan.wan-interface names no \
                     interface this gateway can make strict (the LAN ingress {:?} and loopback are \
                     never written); name the uplink untrusted traffic arrives on, or set \
                     lan.source-validation \"off\" to state that you accept the reverse-path gap",
                    self.policy.as_str(),
                    self.lan_interface.as_deref().unwrap_or("-")
                ),
            )
            .with_kind(UNCONFIGURED));
        }
        let _guard = self.serializer.acquire()?;
        let observation = self.observe();
        // A live foreign owner is the one record collision that refuses, and it
        // refuses before `conf.all` is even read: the sibling slice is using these
        // sysctls, so the override must not make the refusal conditional on the
        // host's value.
        if let Observation::Foreign(state) = &observation {
            return Err(self.foreign_error(state));
        }
        let all_value = self.sysctl.read_all()?;
        // The namespace-wide `2` folds away any per-interface `1`, so writing would
        // only produce a protection this gateway does not have. Tolerate the host's
        // setting without touching it: no `conf.all`, no interface, no record. This
        // branch runs **before** any record is acted on, so an unprovable record
        // (another namespace incarnation, an earlier build's name, an unreadable
        // file) cannot turn a tolerated host into a write path: nothing is written
        // either way, and the status reports `strict=false` with [`OVERRIDE`] plus
        // the pending record's path. The all-targets-missing refusal is a fact about
        // the plan, not the sysctl, and still applies.
        if rp_value(&all_value) == Some("2") {
            if let Some(refusal) = self.preflight() {
                return Err(refusal);
            }
            return Ok(self.status());
        }
        // Unprovable records are never adopted, restored or rewritten: their values
        // were observed on interfaces this build cannot prove are its own. With no
        // baseline of this slice nothing may be written either, so this returns
        // before the grant and the status reports `restore_pending` with the path.
        let existing = match observation {
            Observation::Ours(state) => {
                if state.policy != self.policy {
                    return Err(state_error(
                        &self.state_path,
                        format!(
                            "records policy {} but the configuration now asks for {}; the recorded \
                             baselines belong to the other policy, so this slice refuses to reuse \
                             them: stop the slice that wrote the record, or delete {}",
                            state.policy.as_str(),
                            self.policy.as_str(),
                            self.state_path.display()
                        ),
                    ));
                }
                Some(state)
            }
            Observation::Foreign(_) => unreachable!("handled above"),
            Observation::ForeignNamespace(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => return Ok(self.status()),
            Observation::Absent => None,
        };
        let grant = match existing {
            Some(state) => SourceValidationGrant {
                baselines: state.baselines,
                indices: state.indices,
                record_created: false,
            },
            None => {
                let mut indices = BTreeMap::new();
                let mut baselines = Vec::with_capacity(targets.len());
                let mut missing = Vec::new();
                for interface in &targets {
                    // A target that has gone away (a spare WAN that is not plugged in)
                    // is a partial degradation, not a start refusal: the remaining
                    // targets are still made strict and the status reports the
                    // missing one. An all-missing set was refused by `preflight`.
                    let index = match self.sysctl.index(interface) {
                        Ok(index) => index,
                        Err(error) if error.kind() == Some("source_validation_readback") => {
                            return Err(error);
                        }
                        Err(_) => {
                            missing.push(interface.clone());
                            continue;
                        }
                    };
                    let baseline = match self.sysctl.read_owned(interface, index) {
                        Ok(baseline) => baseline,
                        Err(error) if error.kind() == Some("source_validation_readback") => {
                            return Err(error);
                        }
                        Err(_) => {
                            missing.push(interface.clone());
                            continue;
                        }
                    };
                    if rp_value(&baseline).is_none() {
                        return Err(state_error(
                            &self.state_path,
                            format!(
                                "conf.{interface}.rp_filter read {baseline:?}, which is not an \
                                 rp_filter value (0, 1 or 2)"
                            ),
                        ));
                    }
                    if let Some(id) = index {
                        indices.insert(interface.clone(), id);
                    }
                    baselines.push((interface.clone(), baseline));
                }
                // No readable target at all: fail closed rather than write a
                // record that would claim an empty set was made strict.
                if baselines.is_empty() {
                    return Err(self.unknown_interface(
                        missing.first().map(String::as_str).unwrap_or_default(),
                    ));
                }
                let grant = SourceValidationGrant {
                    baselines,
                    indices,
                    record_created: true,
                };
                self.save_grant(&grant, false)?;
                grant
            }
        };
        // Recorded before the write (see `applied`), then written.
        self.save_grant(&grant, true)?;
        for (interface, _) in &grant.baselines {
            if let Err(error) =
                self.sysctl
                    .write_owned(interface, "1", grant.indices.get(interface).copied())
            {
                return Err(self.unwind(&grant, error));
            }
        }
        match self.verify(&grant) {
            Ok(()) => Ok(self.status()),
            Err(error) => Err(self.unwind(&grant, error)),
        }
    }

    /// Preserve the original interface identity even across an interrupted claim.
    fn save_grant(&self, grant: &SourceValidationGrant, applied: bool) -> Result<(), Error> {
        let baselines = &grant.baselines;
        self.store.save(&SourceValidationState {
            schema_version: Some(SCHEMA_VERSION),
            netns_id: Some(self.netns.netns_id().to_owned()),
            boot_id: Some(self.netns.boot_id().to_owned()),
            netns_cookie: Some(self.netns.cookie().to_owned()),
            owner: Some(self.owner.clone()),
            policy: Some(self.policy.as_str().to_owned()),
            interfaces: Some(
                baselines
                    .iter()
                    .map(|(interface, baseline)| InterfaceBaseline {
                        interface: Some(interface.clone()),
                        baseline: Some(baseline.clone()),
                        ifindex: grant.indices.get(interface).copied(),
                    })
                    .collect(),
            ),
            applied: Some(applied),
        })
    }

    /// Confirms every named interface is **effectively** strict.
    ///
    /// Reading the interface alone is not enough: `conf.all` can fold a `1` away
    /// (see the module docs), and a successful `apply` that leaves the effective
    /// value loose is the lie this readback exists to stop.
    fn verify(&self, grant: &SourceValidationGrant) -> Result<(), Error> {
        let all_value = self.sysctl.read_all()?;
        for (interface, _) in &grant.baselines {
            let value = self
                .sysctl
                .read_owned(interface, grant.indices.get(interface).copied())?;
            let effective = effective(&value, &all_value)?;
            if !is_strict(effective) {
                return Err(Error::new(
                    "lan_source_validation",
                    format!(
                        "readback: conf.{interface}.rp_filter is {value} with conf.all {all_value}, \
                         so the effective value is {effective}, not strict (1); this gateway cannot \
                         claim the reverse-path check"
                    ),
                )
                .with_kind("source_validation_readback"));
            }
        }
        Ok(())
    }

    /// Restores what this call recorded and drops a record it created.
    ///
    /// A restore that cannot be confirmed keeps the record: the debt is still owed,
    /// and the next attempt must find what to write back. The returned error names
    /// both the original failure and the incomplete rollback, so a caller cannot
    /// report the first as if the second had not happened.
    fn unwind(&self, grant: &SourceValidationGrant, error: Error) -> Error {
        let mut problems = Vec::new();
        for (interface, baseline) in &grant.baselines {
            match restore_interface(
                self.sysctl.as_ref(),
                interface,
                baseline,
                grant.indices.get(interface).copied(),
            ) {
                Ok(None) => {}
                Ok(Some(current)) if current == *baseline => {}
                Ok(Some(current)) => problems.push(format!(
                    "restore {interface}: readback {current} is not the recorded {baseline}"
                )),
                Err(restore) => problems.push(format!(
                    "restore {interface}={baseline}: {}",
                    restore.kind().unwrap_or("source_validation_write")
                )),
            }
        }
        // A record this call created is dropped only when the unwind is complete:
        // the record exists to undo a write, and every write it names is provably
        // back. A partially restored namespace keeps the record, because the debt
        // is still owed.
        if problems.is_empty()
            && grant.record_created
            && let Err(clear) = self.store.clear()
        {
            problems.push(format!(
                "clear record: {}",
                clear.kind().unwrap_or("source_validation_state")
            ));
        }
        if problems.is_empty() {
            return error;
        }
        Error::new(
            "lan_source_validation",
            format!(
                "{}: {}; rollback incomplete: {}",
                error.kind().unwrap_or("source_validation"),
                error.message(),
                problems.join(", ")
            ),
        )
        .with_kind(error.kind().unwrap_or("source_validation_rollback"))
    }

    /// Ends ownership: the record's baselines are written back and the record is
    /// cleared. A slice with no record is a pure observation.
    pub fn release(&self) -> Result<SourceValidationObservation, Error> {
        let _guard = self.serializer.acquire()?;
        match self.observe() {
            Observation::Absent => Ok(self.status()),
            Observation::Foreign(_) => Ok(self.status()),
            // Unprovable records are not this slice's to restore or delete: another
            // namespace's baselines, an earlier build's default record, or one that
            // cannot be read. No sysctl write and no file mutation; the status
            // reports the record as `restore_pending` with its path.
            Observation::ForeignNamespace(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => Ok(self.status()),
            Observation::Ours(state) => {
                if state.applied {
                    for (interface, baseline) in &state.baselines {
                        let Some(readback) = restore_interface(
                            self.sysctl.as_ref(),
                            interface,
                            baseline,
                            state.indices.get(interface).copied(),
                        )?
                        else {
                            continue;
                        };
                        if readback != *baseline {
                            return Err(Error::new(
                                "lan_source_validation",
                                format!(
                                    "readback: conf.{interface}.rp_filter is {readback} after \
                                     restore (expected {baseline})"
                                ),
                            )
                            .with_kind("source_validation_readback"));
                        }
                    }
                }
                self.store.clear()?;
                Ok(self.status())
            }
        }
    }

    /// Observes without mutating: safe from a status and from a probe.
    ///
    /// `strict` is `true` only when the policy is on, the configuration names at
    /// least one target, and every recorded interface reads **effectively** strict
    /// right now. Anything else is reported with the word that says why, so a
    /// gateway cannot borrow the "protected" claim from its configuration.
    pub fn status(&self) -> SourceValidationObservation {
        let configured = self.targets();
        let record = self.observe();
        // The reported word is **always** the configured one, so `auto` stays
        // visible: the record's own word is the resolved policy (it may not carry
        // `auto` at all), and replacing the configuration word with it would hide
        // that this gateway was never told to validate anything directly.
        let (interfaces, applied) = match &record {
            Observation::Ours(state) => (
                state
                    .baselines
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect(),
                state.applied,
            ),
            _ => (Vec::new(), false),
        };
        let policy = self.configured_policy.as_str();
        // A record this build cannot prove it may act on is reported, not hidden,
        // and never summarised away: its baselines may still be the values the
        // sysctls hold (the previous build wrote them and nothing put them back),
        // and a status is the only place an operator who never starts a slice can
        // learn the file exists. It stays `restore_pending` with its path and the
        // record's own kind word, and `strict=false` because this slice wrote
        // nothing. The head word is the closed vocabulary's `unreadable`, so a
        // reader can branch on it like every other observation.
        if record.is_unprovable() {
            let (kind, message) = match &record {
                Observation::ForeignNamespace(state) => (
                    FOREIGN_NAMESPACE,
                    self.foreign_namespace_error(state).message().to_owned(),
                ),
                Observation::Unreadable(error) => (
                    error.kind().unwrap_or("source_validation_state"),
                    error.message().to_owned(),
                ),
                Observation::Superseded(record) => (
                    UNKNOWN_STATE,
                    self.superseded_error(record).message().to_owned(),
                ),
                _ => unreachable!("only unprovable records reach this arm"),
            };
            // Beside the pending report, name an overriding namespace-wide value
            // when there is one: it is the other reason this slice's `strict` is
            // false, and an operator reading only the reason should not have to
            // guess whether the record is the whole story.
            let overridden = self
                .sysctl
                .read_all()
                .ok()
                .filter(|value| rp_value(value) == Some("2"))
                .map(|value| {
                    format!(
                        "; conf.all.rp_filter is {value}, so the effective value is loose \
                         whatever the interfaces carry"
                    )
                })
                .unwrap_or_default();
            return SourceValidationObservation {
                policy,
                interfaces,
                reason: format!(
                    "source_validation_unreadable: restore_pending; {kind}: {message}{overridden}"
                ),
                strict: false,
            };
        }
        if !self.policy.applies() {
            return SourceValidationObservation {
                policy,
                interfaces,
                reason: String::from(
                    "source_validation_off: lan.source-validation \"off\" states that this \
                     gateway does not verify source addresses; the reverse-path gap of the \
                     public-standard audit (P0-A) applies",
                ),
                strict: false,
            };
        }
        if configured.is_empty() && interfaces.is_empty() {
            return SourceValidationObservation {
                policy,
                interfaces,
                reason: format!(
                    "{UNCONFIGURED}: no lan.wan-interface names the ingress this gateway's \
                     untrusted traffic arrives on, so no interface can be made strict (apply \
                     refuses this plan) and the reverse-path gap (P0-A) stands"
                ),
                strict: false,
            };
        }
        let all_value = match self.sysctl.read_all() {
            Ok(value) => value,
            Err(error) => {
                return SourceValidationObservation {
                    policy,
                    interfaces,
                    reason: format!(
                        "source_validation_unreadable: {}: {}",
                        error.kind().unwrap_or("source_validation_unreadable"),
                        error.message()
                    ),
                    strict: false,
                };
            }
        };
        if rp_value(&all_value) == Some("2") {
            return SourceValidationObservation {
                policy,
                interfaces,
                reason: format!(
                    "{OVERRIDE}: conf.all.rp_filter is {all_value}, so the effective value is loose \
                     whatever the interfaces carry"
                ),
                strict: false,
            };
        }
        // A target that is configured but absent from this namespace is a partial
        // degradation, reported without borrowing the "strict" claim: after an
        // apply that skipped it, the record names only the interfaces that were
        // written, so comparing the record against the configuration is what keeps
        // the missing one visible instead of silently dropped (P0-5).
        let missing: Vec<String> = if interfaces.is_empty() {
            Vec::new()
        } else {
            configured
                .iter()
                .filter(|interface| !interfaces.contains(interface))
                .cloned()
                .collect()
        };
        if !missing.is_empty() {
            let named: Vec<String> = missing
                .iter()
                .map(|interface| format!("conf.{interface}.rp_filter"))
                .collect();
            return SourceValidationObservation {
                policy,
                interfaces,
                reason: format!(
                    "source_validation_unreadable: missing {}: the configured ingress is not \
                     present in this namespace, so it could not be made strict; the remaining \
                     interfaces were handled and the reverse-path gap applies to the absent one",
                    named.join(", ")
                ),
                strict: false,
            };
        }
        let names = if interfaces.is_empty() {
            configured
        } else {
            interfaces
        };
        let strict = applied;
        for interface in &names {
            let readback = match &record {
                Observation::Ours(state) => self
                    .sysctl
                    .read_owned(interface, state.indices.get(interface).copied()),
                _ => self.sysctl.read(interface),
            };
            let value = match readback {
                Ok(value) => value,
                Err(error) => {
                    return SourceValidationObservation {
                        policy,
                        interfaces: names.clone(),
                        reason: format!(
                            "source_validation_unreadable: conf.{interface}.rp_filter: {}",
                            error.kind().unwrap_or("source_validation_unreadable")
                        ),
                        strict: false,
                    };
                }
            };
            match effective(&value, &all_value) {
                Ok(value) if is_strict(value) => {}
                Ok(value) => {
                    return SourceValidationObservation {
                        policy,
                        interfaces: names.clone(),
                        reason: format!(
                            "source_validation_drift: conf.{interface}.rp_filter is {value} with \
                             conf.all {all_value}, effective {value}, not strict; the reverse-path \
                             check this slice applied is no longer in place"
                        ),
                        strict: false,
                    };
                }
                Err(error) => {
                    return SourceValidationObservation {
                        policy,
                        interfaces: names,
                        reason: format!(
                            "source_validation_unreadable: {}",
                            error.kind().unwrap_or("source_validation_state")
                        ),
                        strict: false,
                    };
                }
            }
        }
        let named: Vec<String> = names
            .iter()
            .map(|interface| format!("conf.{interface}.rp_filter=1"))
            .collect();
        SourceValidationObservation {
            policy,
            interfaces: names,
            reason: format!(
                "source_validation_strict: effective rp_filter is 1 on {} with conf.all \
                 {all_value}, so a forwarded packet whose reverse path leaves through another \
                 interface is dropped by reverse-path filtering",
                named.join(", ")
            ),
            strict,
        }
    }

    /// Drops a record this call created when the sysctls provably still hold their
    /// recorded baselines: the record exists to undo a write, and there was none.
    /// A read failure keeps the record.
    pub fn discard_unwritten(&self) -> bool {
        let Observation::Ours(state) = self.observe() else {
            return false;
        };
        for (interface, baseline) in &state.baselines {
            match self.sysctl.read(interface) {
                Ok(value) if value == *baseline => {}
                _ => return false,
            }
        }
        self.store.clear().is_ok()
    }
}

fn file_stem(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("source-validation.toml")
        .to_owned()
}

fn state_error(path: &Path, detail: String) -> Error {
    state_error_kind(path, "source_validation_state", detail)
}

/// [`state_error`] carrying `kind`, for a refusal whose classification is a named row
/// of [`crate::lan::refusal::RECORD_REFUSALS`]: the kind is what selects the HTTP
/// status, the operator action and the note, so it may not be folded into the layer's
/// generic word. The stage stays `lan_source_validation`, which names *who* refused.
fn state_error_kind(path: &Path, kind: &'static str, detail: String) -> Error {
    Error::new(
        "lan_source_validation",
        format!("{}: {detail}", path.display()),
    )
    .with_kind(kind)
}

#[test]
fn superseded_reverse_path_record_exposes_baselines_and_blocks_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, value) in [("all", "0"), ("eth0", "1")] {
        let dir = root.join("conf").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rp_filter"), value).unwrap();
    }
    let netns = NetnsIdentity::new("42", "11111111-2222-4333-8444-555555555555", "91").unwrap();
    let state_path = root.join(format!("source-validation-{}.toml", netns.record_stem()));
    let validation = SourceValidation {
        lease_path: root.join("leases"),
        owner: "owner".into(),
        netns,
        policy: SourceValidationPolicy::RpFilter,
        configured_policy: SourceValidationPolicy::RpFilter,
        configured: vec!["eth0".into()],
        lan_interface: Some("eth1".into()),
        sysctl: Arc::new(ProcRpFilter::new(root)),
        store: TomlSourceValidationStore::new(state_path.clone()),
        serializer: Arc::new(FileSerializer::new(&state_path)),
        state_path,
    };
    let old = root.join("source-validation-42.toml");
    let text = "schema_version = 2\n[[interfaces]]\ninterface = \"eth0\"\nbaseline = \"2\"\n";
    std::fs::write(&old, text).unwrap();
    let status = validation.status();
    assert!(
        status.reason.contains("restore_pending"),
        "the unprovable record is reported as pending: {}",
        status.reason
    );
    assert!(
        status.reason.contains("eth0") && status.reason.contains("\"2\""),
        "with the baselines only the old file carries: {}",
        status.reason
    );
    assert!(
        status.reason.contains(&old.display().to_string()),
        "and its path: {}",
        status.reason
    );
    assert!(!status.strict);
    // P0-5: an unprovable record is not a start refusal. Neither half adopts,
    // restores, deletes or rewrites anything: the old file and the sysctl are
    // byte-identical after both calls, and this build's own record is not created.
    validation.apply().unwrap();
    validation.release().unwrap();
    assert_eq!(std::fs::read_to_string(old).unwrap(), text);
    assert_eq!(
        std::fs::read_to_string(root.join("conf/eth0/rp_filter")).unwrap(),
        "1"
    );
    assert!(!validation.state_path.exists());
    assert!(validation.restore_pending(), "the record is still reported");
    assert!(
        !validation.owns_restore_debt(),
        "but it is not a baseline this slice can restore"
    );
}
