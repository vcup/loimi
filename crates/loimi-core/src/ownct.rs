//! Unpinned TCX links live exactly as long as the owning Aya programs.
use crate::config::TcxOrder;
use crate::lan::netns::{NetnsProbe, ProcNetns};
use aya::{
    Ebpf,
    maps::Array,
    programs::{
        LinkOrder, SchedClassifier, TcAttach,
        TcAttachType::{Egress, Ingress},
    },
};
use std::{
    ffi::{CString, c_char},
    io,
    net::Ipv4Addr,
};
struct Pair {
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
type Key = (String, u32, bool);
fn verify(index: u32, pair: &Pair) -> io::Result<bool> {
    for (id, point) in pair.ids.into_iter().zip([Ingress, Egress]) {
        let (_, programs) = SchedClassifier::query_tcx(index, point).map_err(io::Error::other)?;
        if !check_ids(id, programs.iter().map(|program| program.id()))? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn check_ids(target: u32, observed: impl Iterator<Item = u32>) -> io::Result<bool> {
    match observed.filter(|&id| id == target).count() {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "duplicate ownct TCX program",
        )),
    }
}

pub fn installed(wan: &str) -> io::Result<bool> {
    pair_present(wan, false)
}
pub fn installed_v6(wan: &str) -> io::Result<bool> {
    pair_present(wan, true)
}
fn pair_present(wan: &str, v6: bool) -> io::Result<bool> {
    let key = (scope()?, interface(wan)?, v6);
    let registry = owners()?;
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
    let mut ids = [0; 2];
    for (i, attach_type) in [Ingress, Egress].into_iter().enumerate() {
        let program: &mut SchedClassifier = object
            .program_mut(names[i])
            .ok_or_else(|| io::Error::other("missing ownct program"))?
            .try_into()
            .map_err(io::Error::other)?;
        program.load().map_err(io::Error::other)?;
        ids[i] = program.info().map_err(io::Error::other)?.id();
        program
            .attach(
                index,
                TcAttach::Tcx {
                    attach_type,
                    order: match order {
                        TcxOrder::First => LinkOrder::first(),
                        TcxOrder::Last => LinkOrder::last(),
                    },
                },
            )
            .map_err(io::Error::other)?;
    }
    let pair = Pair {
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
