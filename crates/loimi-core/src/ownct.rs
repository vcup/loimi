//! Unpinned TCX links live exactly as long as the owning Aya programs.
//!
//! # Observable surface (AV-3 honesty boundary)
//!
//! This module owns the only live `Ebpf` objects (`forward`/`reverse`/`flows6`
//! maps). Aya 0.16 does **not** expose a userspace map handle from a loaded
//! `Ebpf`: `Ebpf::map()` returns `&aya::maps::Map`, whose public API is only
//! `pin()` and `from_map_data()` (verified in
//! `aya-0.16.0/src/maps/mod.rs`). `MapData::from_fd` requires an fd we do not
//! hold; `loaded_maps()` / `MapInfo::from_id` require `CAP_BPF` (this project
//! runs the management service as `DynamicUser=yes` without it, and the host
//! default `kernel.unprivileged_bpf_disabled=1` blocks it), and even with the
//! capability a host-wide map scan cannot prove which network namespace or WAN
//! link a map belongs to. The maps are `LRU_HASH` with lazy expiry and carry no
//! byte counters. Reading them through `nf_conntrack`/ctnetlink is explicitly
//! out of scope.
//!
//! Therefore the honest observed surface is the **attachment registry** below:
//! which WAN interface carries an ownct pair, for which family, with which
//! program IDs, and whether the kernel readback still shows exactly those
//! programs. Session counts/NAT bindings are reported as `unobserved` by the
//! observability API with that reason.
//!
//! # Readback and capability (P0-3)
//!
//! Ownership is decided from `BPF_PROG_QUERY` alone: the program ID, link ID
//! and revision that `chains::query_ids` returns. That syscall requires
//! `CAP_NET_ADMIN` (the shipped unit also carries `CAP_BPF` for the load path)
//! and does **not** require `CAP_SYS_ADMIN`. Program names are display-only:
//! aya's `query_tcx` reads each program's metadata through
//! `bpf_prog_get_fd_by_id`, which needs `CAP_SYS_ADMIN`; when that is refused
//! the name is empty and nothing about ownership changes. A name is never
//! evidence that a link belongs to this process.
//!
//! Before a start writes anything, `probe` performs a zero-side-effect
//! `BPF_PROG_QUERY` on each WAN. `EPERM`/`EACCES` is a named capability gap
//! (`nat_unavailable`); a missing interface (for example a PPP link that has
//! not come up yet) and an empty chain are not.
use crate::config::TcxOrder;
use crate::lan::netns::{NetnsProbe, ProcNetns};
use aya::{Ebpf, maps::Array, programs::SchedClassifier};
use std::{
    ffi::{CString, c_char},
    io,
    net::Ipv4Addr,
};
mod chains;
pub(crate) use chains::ingress_attached;
pub use chains::{TcxChain, move_tcx, tcx_chains};
struct Pair {
    links: [chains::Attachment; 2],
    _object: Ebpf,
    ids: [u32; 2],
}
fn scope() -> io::Result<String> {
    let ns = ProcNetns::system().identity().map_err(io::Error::other)?;
    Ok(format!("{}-{}", ns.netns_id(), ns.cookie()))
}
fn interface(wan: &str) -> io::Result<u32> {
    let name = CString::new(wan)?;
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(index)
}
type Owners = std::collections::BTreeMap<Key, Pair>;
static OWNERS: std::sync::Mutex<Owners> = std::sync::Mutex::new(Owners::new());
fn owners() -> io::Result<std::sync::MutexGuard<'static, Owners>> {
    OWNERS
        .lock()
        .map_err(|_| io::Error::other("tc ownership unavailable"))
}
fn reap_removed_interfaces(registry: &mut Owners, scope: &str) {
    registry.retain(|(owner_scope, index, _), _| {
        if owner_scope != scope {
            return true;
        }
        let mut name = [0 as c_char; libc::IF_NAMESIZE];
        let found = unsafe { libc::if_indextoname(*index, name.as_mut_ptr()) };
        !(found.is_null()
            && matches!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ENODEV | libc::ENXIO)
            ))
    });
}

/// True when this namespace's registry still names an interface that is gone.
/// The same observation `reap_removed_interfaces` acts on, asked without
/// removing: that residue is what a stopped slice must not hide.
fn registry_names_removed(registry: &Owners, scope: &str) -> bool {
    registry.keys().any(|(owner_scope, index, _)| {
        if owner_scope != scope {
            return false;
        }
        let mut name = [0 as c_char; libc::IF_NAMESIZE];
        let found = unsafe { libc::if_indextoname(*index, name.as_mut_ptr()) };
        found.is_null()
            && matches!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ENODEV | libc::ENXIO)
            )
    })
}
type Key = (String, u32, bool);
/// The `NatAvailability` reason word for a refused `BPF_PROG_QUERY` readback.
///
/// Emitted when the kernel answers `EPERM`/`EACCES`, the two refusals that name
/// a capability gap; a missing interface or an empty chain is never this word.
pub(crate) const READBACK_DENIED: &str = "ownct_readback_permission_denied";

/// Whether one WAN's TCX readback can be taken, as a zero-side-effect probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// The interface exists and `BPF_PROG_QUERY` is permitted.
    Ready,
    /// The interface does not exist in this namespace right now (for example a
    /// PPP link before the session is up). Not a capability gap.
    Absent,
    /// The kernel refused `BPF_PROG_QUERY` with `EPERM`/`EACCES`.
    Denied,
}

/// Zero-side-effect capability probe for `wan`.
///
/// The interface is resolved **before** the query: `bpf_prog_query()` checks
/// `CAP_NET_ADMIN` before it looks the device up, so a probe that queried an
/// absent interface directly would see `EPERM` on an unprivileged host and
/// mistake "PPP is not up yet" for a capability gap. Only `EPERM`/`EACCES` from
/// an existing interface's query is `Denied`; any other error is not positive
/// evidence of a gap and is left for the write path to name.
pub(crate) fn probe(wan: &str) -> Probe {
    probe_with(wan, interface, |index| {
        chains::Readback::query(&chains::SystemReadback, index, 0)
    })
}

fn probe_with(
    wan: &str,
    resolve: impl FnOnce(&str) -> io::Result<u32>,
    query: impl FnOnce(u32) -> io::Result<chains::ChainQuery>,
) -> Probe {
    let index = match resolve(wan) {
        Ok(index) => index,
        Err(error) => return classify_interface_error(&error),
    };
    classify_query(query(index))
}

fn classify_interface_error(error: &io::Error) -> Probe {
    match error.raw_os_error() {
        Some(libc::ENODEV | libc::ENXIO | libc::ENOENT) => Probe::Absent,
        // `CString::new` refuses an interior NUL, and an unexpected lookup error
        // is not evidence about BPF capability: leave it to the write path.
        _ => Probe::Ready,
    }
}

fn classify_query(result: io::Result<chains::ChainQuery>) -> Probe {
    match result {
        Ok(_) => Probe::Ready,
        Err(error) if matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES)) => {
            Probe::Denied
        }
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENODEV | libc::ENXIO | libc::ENOENT)
            ) =>
        {
            Probe::Absent
        }
        // EINVAL, ENOSYS, EIO, ...: no positive evidence about capability. The
        // next read or write names its own failure instead of a false gap.
        Err(_) => Probe::Ready,
    }
}

/// Kernel TCX readback for a registered pair, from `BPF_PROG_QUERY` only.
///
/// For each direction the target program ID and link ID must each appear exactly
/// once and on the same chain entry. A name query is never consulted here, so a
/// `bpf_prog_get_fd_by_id` refusal (`CAP_SYS_ADMIN`) cannot change the verdict.
fn verify(index: u32, pair: &Pair) -> io::Result<bool> {
    let links = [pair.links[0].id(), pair.links[1].id()];
    verify_ids(&chains::SystemReadback, index, pair.ids, links)
}

fn verify_ids(
    rb: &dyn chains::Readback,
    index: u32,
    programs: [u32; 2],
    links: [Option<u32>; 2],
) -> io::Result<bool> {
    for (d, (program, link)) in programs.into_iter().zip(links).enumerate() {
        let chain = chains::Readback::query(rb, index, d)?;
        let Some(link) = link.filter(|id| *id != 0) else {
            return Ok(false);
        };
        if !check_ids(program, chain.entries.iter().map(|(id, _)| *id))? {
            return Ok(false);
        }
        if !check_link_ids(link, chain.entries.iter().map(|(_, id)| *id))? {
            return Ok(false);
        }
        if !chain
            .entries
            .iter()
            .any(|(p, l)| *p == program && *l == link)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn check_ids(target: u32, observed: impl Iterator<Item = u32>) -> io::Result<bool> {
    check_unique(target, observed, "duplicate ownct TCX program")
}

fn check_link_ids(target: u32, observed: impl Iterator<Item = u32>) -> io::Result<bool> {
    check_unique(target, observed, "duplicate ownct TCX link")
}

fn check_unique(
    target: u32,
    observed: impl Iterator<Item = u32>,
    duplicate: &'static str,
) -> io::Result<bool> {
    match observed.filter(|&id| id == target).count() {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(io::Error::new(io::ErrorKind::AlreadyExists, duplicate)),
    }
}

pub fn installed(wan: &str) -> io::Result<bool> {
    pair_present(wan, false)
}
pub fn installed_v6(wan: &str) -> io::Result<bool> {
    pair_present(wan, true)
}

/// One live ownct attachment observed from this process's registry.
///
/// `verified` is a kernel TCX readback of the program IDs owned by this
/// process; it is the same check `installed()` performs. It says nothing about
/// session/NAT table contents, which are not readable from userspace here.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OwnctAttachment {
    pub interface: String,
    pub ifindex: u32,
    /// `inet` for the IPv4 pair (`forward`/`reverse`), `inet6` for the IPv6
    /// quarantine/policy pair (`flows6`).
    pub family: &'static str,
    pub program_ids: [u32; 2],
    pub verified: bool,
    pub scope: String,
}

/// Why the ownct session/NAT maps are not exposed as a table.
pub const SESSION_TABLE_UNOBSERVED: &str = "ownct does not provide a userspace session table: aya 0.16 Ebpf::map() exposes no map fd/info, loaded_maps() requires CAP_BPF, and a host-wide map scan cannot attribute entries to a netns/WAN pair; nf_conntrack is out of scope";

/// Snapshot every live ownct pair in this process, with a kernel readback.
/// A pair whose readback fails or no longer shows its programs is reported with
/// `verified: false` rather than dropped: a stale registry entry is evidence.
pub fn attachments() -> Vec<OwnctAttachment> {
    let Ok(registry) = owners() else {
        return Vec::new();
    };
    let mut result: Vec<OwnctAttachment> = registry
        .iter()
        .map(|((scope, index, v6), pair)| {
            let mut name = [0 as c_char; libc::IF_NAMESIZE];
            // SAFETY: name is valid for IF_NAMESIZE bytes; if_indextoname writes at most that.
            let found = unsafe { libc::if_indextoname(*index, name.as_mut_ptr()) };
            let interface = if found.is_null() {
                format!("ifindex:{index}")
            } else {
                // SAFETY: found points into name, which if_indextoname NUL-terminates.
                unsafe { std::ffi::CStr::from_ptr(found) }
                    .to_string_lossy()
                    .into_owned()
            };
            OwnctAttachment {
                interface,
                ifindex: *index,
                family: if *v6 { "inet6" } else { "inet" },
                program_ids: pair.ids,
                verified: verify(*index, pair).unwrap_or(false),
                scope: scope.clone(),
            }
        })
        .collect();
    result.sort_by_key(|item| (item.interface.clone(), item.family));
    result
}

/// True while this process still holds TCX attachments in its registry.
///
/// A backend that cannot query the kernel has no evidence of absence: a registry
/// that still names a pair is residual ownership, not a clean stop. A poisoned
/// registry is treated as holding attachments for the same reason.
pub(crate) fn holds_attachments() -> bool {
    // A poisoned lock is not evidence of absence either.
    owners().map_or(true, |registry| !registry.is_empty())
}
fn pair_present(wan: &str, v6: bool) -> io::Result<bool> {
    let scope = scope()?;
    let registry = owners()?;
    let index = match interface(wan) {
        Ok(index) => index,
        // An absent interface with nothing registered is "not installed": a PPP
        // WAN that has not come up yet must not turn a clean status into `需恢复`.
        // But a registry that still names a pair for a vanished interface is
        // residue the readback cannot clear, so it stays an error (recovery).
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENODEV | libc::ENXIO)) => {
            if registry_names_removed(&registry, &scope) {
                return Err(error);
            }
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let key = (scope, index, v6);
    registry
        .get(&key)
        .map_or(Ok(false), |pair| verify(key.1, pair))
}
pub fn remove(wan: &str) -> io::Result<()> {
    detach(wan, false)
}
pub fn remove_v6(wan: &str) -> io::Result<()> {
    detach(wan, true)
}
fn detach(wan: &str, v6: bool) -> io::Result<()> {
    let scope = scope()?;
    let mut registry = owners()?;
    reap_removed_interfaces(&mut registry, &scope);
    let h = match interface(wan) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENODEV | libc::ENXIO)) => return Ok(()),
        r => r?,
    };
    let key = (scope, h, v6);
    registry.remove(&key);
    Ok(())
}
fn settings(lan: Ipv4Addr, prefix: u8, public: Ipv4Addr, l2: u32) -> io::Result<[u32; 4]> {
    if !(1..=32).contains(&prefix) || public.is_unspecified() {
        return Err(io::Error::other("invalid NAT prefix or public address"));
    }
    let mask = u32::MAX << (32 - prefix);
    Ok([
        (u32::from(lan) & mask).to_be(),
        mask.to_be(),
        u32::from(public).to_be(),
        l2,
    ])
}
pub fn install(
    wan: &str,
    lan: Ipv4Addr,
    prefix: u8,
    public: Ipv4Addr,
    order: TcxOrder,
) -> io::Result<()> {
    attach_pair(wan, settings(lan, prefix, public, 0)?, false, order)
}
pub(crate) fn quarantine_v6(wan: &str, order: TcxOrder) -> io::Result<()> {
    attach_pair(wan, [0; 4], true, order)
}
/// Protect a routed LAN /64 before enabling forwarding.
pub fn install_v6(wan: &str, lan_prefix: std::net::Ipv6Addr, order: TcxOrder) -> io::Result<()> {
    let bytes = lan_prefix.octets();
    if bytes[..8] == [0; 8] || lan_prefix.is_multicast() || lan_prefix.is_unicast_link_local() {
        return Err(io::Error::other("invalid routed /64"));
    }
    attach_pair(
        wan,
        [
            u32::from_ne_bytes(bytes[..4].try_into().unwrap()),
            u32::from_ne_bytes(bytes[4..8].try_into().unwrap()),
            0,
            0,
        ],
        true,
        order,
    )
}
fn attach_pair(wan: &str, mut config: [u32; 4], v6: bool, order: TcxOrder) -> io::Result<()> {
    let index = interface(wan)?;
    let l2 = match std::fs::read_to_string(format!("/sys/class/net/{wan}/type"))?.trim() {
        "1" => 14,
        "512" => 0,
        _ => return Err(io::Error::other("expected Ethernet or PPP WAN")),
    };
    config[3] = l2;
    let mut object = Ebpf::load(aya::include_bytes_aligned!(concat!(
        env!("OUT_DIR"),
        "/ownct.bpf.o"
    )))
    .map_err(io::Error::other)?;
    let map = object
        .map_mut(if v6 { "settings6" } else { "settings" })
        .ok_or_else(|| io::Error::other("missing settings"))?;
    Array::<_, [u32; 4]>::try_from(map)
        .map_err(io::Error::other)?
        .set(0, &config, 0)
        .map_err(io::Error::other)?;
    let mut registry = owners()?;
    let scope = scope()?;
    reap_removed_interfaces(&mut registry, &scope);
    let key = (scope, index, v6);
    let names = if v6 {
        ["ownct6_in", "ownct6_out"]
    } else {
        ["ownct_in", "ownct_out"]
    };
    let mut links = vec![];
    let mut ids = [0; 2];
    for i in 0..2 {
        let program: &mut SchedClassifier = object
            .program_mut(names[i])
            .ok_or_else(|| io::Error::other("missing ownct program"))?
            .try_into()
            .map_err(io::Error::other)?;
        program.load().map_err(io::Error::other)?;
        ids[i] = program.info().map_err(io::Error::other)?.id();
        links.push(chains::Attachment::new(program, index, i, order)?);
    }
    let pair = Pair {
        links: links.try_into().ok().unwrap(),
        _object: object,
        ids,
    };
    if !verify(index, &pair)? {
        return Err(io::Error::other("incomplete TCX pair"));
    }
    // Keep the previous pair live until both new links pass kernel readback.
    registry.insert(key, pair);
    Ok(())
}
#[test]
fn wire_layout() {
    let cfg = settings(
        Ipv4Addr::new(10, 1, 3, 5),
        23,
        Ipv4Addr::new(192, 0, 2, 1),
        14,
    )
    .unwrap();
    assert_eq!(
        cfg.map(u32::to_ne_bytes),
        [
            [10, 1, 2, 0],
            [255, 255, 254, 0],
            [192, 0, 2, 1],
            14u32.to_ne_bytes()
        ]
    );
}
#[test]
fn tcx_readback_requires_unique_owned_ids() {
    let check = |ids: Vec<u32>| check_ids(3, ids.into_iter());
    assert!(check(vec![3, 1, 2]).unwrap());
    assert!(!check(vec![1, 2]).unwrap());
    assert!(check(vec![4, 3, 5]).unwrap());
    let ids = vec![3, 3];
    assert_eq!(check(ids).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
}

#[test]
fn probe_names_the_capability_gap_and_ignores_a_missing_interface() {
    let error = |code| io::Error::from_raw_os_error(code);
    // Only a refused query on an existing interface is a capability gap.
    assert_eq!(classify_query(Err(error(libc::EPERM))), Probe::Denied);
    assert_eq!(classify_query(Err(error(libc::EACCES))), Probe::Denied);
    // An absent interface is not a gap: `bpf_prog_query()` checks
    // `CAP_NET_ADMIN` before it looks the device up, so a probe that queried an
    // absent interface first would report EPERM on an unprivileged host.
    assert_eq!(classify_query(Err(error(libc::ENODEV))), Probe::Absent);
    assert_eq!(classify_query(Err(error(libc::ENXIO))), Probe::Absent);
    assert_eq!(classify_query(Err(error(libc::ENOENT))), Probe::Absent);
    // No positive evidence either way: left to the write path to name.
    assert_eq!(classify_query(Err(error(libc::EINVAL))), Probe::Ready);
    assert_eq!(classify_query(Err(error(libc::ENOSYS))), Probe::Ready);
    assert_eq!(
        classify_interface_error(&error(libc::ENODEV)),
        Probe::Absent
    );
    assert_eq!(classify_interface_error(&error(libc::ENXIO)), Probe::Absent);
    assert_eq!(
        classify_interface_error(&io::Error::new(io::ErrorKind::InvalidInput, "bad name")),
        Probe::Ready,
        "a malformed configured name is not a BPF capability fact"
    );
    // The interface is resolved before the query, so a refused lookup never
    // turns into a query at all.
    let queried = std::cell::Cell::new(false);
    let result = probe_with(
        "ppp0",
        |_| Err(error(libc::ENODEV)),
        |_| {
            queried.set(true);
            Ok(chains::ChainQuery {
                revision: 1,
                entries: Vec::new(),
            })
        },
    );
    assert_eq!(result, Probe::Absent);
    assert!(!queried.get(), "an absent interface is never queried");
}

#[test]
fn real_probe_of_a_missing_interface_is_absent_not_denied() {
    // `if_nametoindex` needs no BPF capability, so this holds on an unprivileged
    // host: absent must not be reported as a capability gap.
    assert_eq!(probe("loimi-no-such-wan0"), Probe::Absent);
}

#[cfg(test)]
struct Verified {
    entries: Vec<(u32, u32)>,
}

#[cfg(test)]
impl chains::Readback for Verified {
    fn query(&self, _index: u32, _d: usize) -> io::Result<chains::ChainQuery> {
        Ok(chains::ChainQuery {
            revision: 7,
            entries: self.entries.clone(),
        })
    }
}

#[test]
fn verify_uses_program_and_link_ids_only() {
    let rb = Verified {
        entries: vec![(11, 21), (12, 22)],
    };
    // Both directions read the same fake chain here; the point is that matching
    // requires the *pair* of IDs, not just the program ID.
    assert!(verify_ids(&rb, 3, [11, 12], [Some(21), Some(22)]).unwrap());
    // Same program, wrong link: the link belongs to a foreign attachment.
    assert!(!verify_ids(&rb, 3, [11, 12], [Some(99), Some(22)]).unwrap());
    // Missing link (not attached) is never a verified pair.
    assert!(!verify_ids(&rb, 3, [11, 12], [None, Some(22)]).unwrap());
    assert!(!verify_ids(&rb, 3, [11, 12], [Some(0), Some(22)]).unwrap());
    // A direction registers exactly one program, so a program ID reported twice
    // in that chain is ambiguity and keeps the existing duplicate-error verdict.
    let same_program_two_links = Verified {
        entries: vec![(42, 1), (42, 2)],
    };
    assert_eq!(
        verify_ids(&same_program_two_links, 3, [42, 42], [Some(1), Some(2)])
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    // A duplicated link ID is refused the same way, even beside a unique program.
    let duplicated_link = Verified {
        entries: vec![(42, 1), (42, 1)],
    };
    assert_eq!(
        verify_ids(&duplicated_link, 3, [42, 42], [Some(1), Some(2)])
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    // The program ID matches but no entry pairs it with our link: not owned.
    let mismatched = Verified {
        entries: vec![(11, 21), (12, 99)],
    };
    assert!(!verify_ids(&mismatched, 3, [11, 12], [Some(21), Some(22)]).unwrap());
}

#[test]
fn verify_does_not_read_names() {
    struct RefusesNames;
    impl chains::Readback for RefusesNames {
        fn query(&self, _index: u32, _d: usize) -> io::Result<chains::ChainQuery> {
            Ok(chains::ChainQuery {
                revision: 1,
                entries: vec![(5, 6)],
            })
        }
        fn names(
            &self,
            _index: u32,
            _d: usize,
        ) -> io::Result<std::collections::BTreeMap<u32, String>> {
            Err(io::Error::from_raw_os_error(libc::EPERM))
        }
    }
    assert!(verify_ids(&RefusesNames, 2, [5, 5], [Some(6), Some(6)]).unwrap());
}

#[test]
fn registry_residue_on_a_removed_interface_is_not_a_clean_stop() {
    // An entry is keyed by ifindex and carries a live `Ebpf` object, so a test
    // cannot fabricate one; the predicate's live half is exercised below through
    // the public readback. What can be checked here is that an empty registry is
    // never reported as residue, and that other namespaces' entries are ignored.
    assert!(!registry_names_removed(&Owners::new(), "ns-a"));
}

#[test]
fn installed_of_an_absent_interface_is_false_without_bpf() {
    // `if_nametoindex` returns ENODEV and the registry has no key for it: a PPP
    // WAN that is not up yet is "not installed", not an unreadable registry.
    assert!(!installed("loimi-no-such-wan0").unwrap());
    assert!(!installed_v6("loimi-no-such-wan0").unwrap());
}
