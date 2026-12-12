//! LAN core: DHCPv4 leases, transparent DNS forwarding, forwarding/NAT ownership.
//!
//! The module is split along the seams a gateway operator can observe:
//!
//! * [`plan`] – pure configuration contract; no side effect.
//! * [`leases`] – durable lease book with fail-closed persistence.
//! * [`dhcp`] – BOOTP/DHCPv4 packet responder over the lease book.
//! * [`dns_forward`] – transparent UDP/TCP forwarder with response validation.
//! * [`backend`] – the backend-neutral [`backend::NatBackend`] seam. The default
//!   backend is [`backend::NoneNatBackend`]: forwarding, no address rewriting.
//! * [`netns`] – the network namespace a record belongs to
//!   (`/proc/self/ns/net` inode + boot id). Every record below is keyed by it, so
//!   two namespaces sharing a `/run` cannot share a pre-state.
//! * [`forwarding`] – `net.ipv4.ip_forward` and its durable restore baseline,
//!   owned by every backend that runs a gateway (a sysctl is not a netfilter
//!   resource).
//! * [`source_validation`] – `rp_filter` source validation for forwarded traffic,
//!   the default profile's answer to the audit's `P0-A` without netfilter. Same
//!   namespace-global ownership discipline as [`forwarding`], because
//!   `rp_filter` belongs to interfaces in one namespace.
//! * [`nat`] – the nftables escape hatch, compiled only with the
//!   `nat-netfilter` feature. Never a default, never selected automatically.
//! * [`lock`] – cross-process lease lock: one gateway per lease file.
//! * [`runtime`] – socket ownership and the wall-clock seam.
//! * [`service`] – start/stop/status lifecycle that owns NAT before binding.
//!
//! # Not hard-binding the datapath
//!
//! The core links no NAT implementation into a default build. `--features
//! nat-netfilter` adds the nftables backend for the escape hatch and for the
//! test reference; the eBPF datapath is v0.3.1 work and is refused by name in
//! configuration rather than silently substituted.

pub mod backend;
pub mod dhcp;
pub mod dns_forward;
pub mod forwarding;
pub mod identity;
pub mod leases;
pub mod lock;
#[cfg(feature = "nat-netfilter")]
pub mod nat;
pub mod netns;
pub mod plan;
pub mod refusal;
pub mod runtime;
pub mod service;
pub mod source_validation;

pub use backend::{
    NAT_UNAVAILABLE, NatAvailability, NatBackend, NatBackendKind, NatStatus, NoneNatBackend,
    backend_for, compiled_backend_names, compiled_backends, is_compiled,
};
pub use dhcp::{DhcpCounters, DhcpHandler, DhcpOutcome, DhcpService};
pub use dns_forward::{
    DnsCounters, DnsForwarder, DnsHandler, DnsOutcome, DnsTransport, RCODE_FORMERR, RCODE_NOTIMP,
    RCODE_SERVFAIL,
};
pub use forwarding::{
    DEFAULT_STATE_PATH, DecodedState, FileSerializer, ForwardingGrant, ForwardingGuard,
    ForwardingOwnership, ForwardingSerializer, ForwardingState, ForwardingStateStore,
    ForwardingSysctl, Observation as ForwardingObservation, ProcSysctl, TomlStateStore,
};
pub use identity::{LEASE_DIGEST_DIGITS, is_lease_digest, lease_digest};
pub use leases::{
    BindingView, LeaseBook, LeasePersistence, LeaseRecord, LeaseState, LeaseSummary,
    RequestOutcome, RequestPath, RestoreReport, TomlLeaseStore,
};
pub use lock::{LeaseLock, lock_path};
#[cfg(feature = "nat-netfilter")]
pub use nat::{
    CHAIN_NAME, CommandOutput, CommandRunner, NatController, RULE_COMMENT, SystemCommandRunner,
    TABLE_COMMENT_PREFIX, TABLE_FAMILY, TABLE_NAME, owner_comment,
};
pub use netns::{NetnsCookieReader, NetnsIdentity, NetnsProbe, ProcNetns, SocketNetnsCookie};
pub use plan::{AddressPool, LanPlan, LanPlanView};
pub use refusal::{NAMESPACE_KINDS, RECORD_REFUSALS, RefusalFacts, refusal_facts};
pub use runtime::{BindSummary, LanClock, LanHandlers, LanRuntime, SocketLanRuntime, SystemClock};
pub use service::{LanDependencies, LanService, LanStatus};
pub use source_validation::{
    FOREIGN as SOURCE_VALIDATION_FOREIGN, OFF as SOURCE_VALIDATION_OFF,
    OVERRIDE as SOURCE_VALIDATION_OVERRIDE, ProcRpFilter, RP_FILTER, SourceValidation,
    SourceValidationObservation, SourceValidationPolicy, SourceValidationState,
    UNCONFIGURED as SOURCE_VALIDATION_UNCONFIGURED,
    UNKNOWN_INTERFACE as SOURCE_VALIDATION_UNKNOWN_INTERFACE, effective as effective_rp_filter,
    is_strict as is_effective_strict,
};
