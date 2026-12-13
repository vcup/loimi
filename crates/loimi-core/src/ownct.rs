//! WAN clsact ownership: reserve priority 42420 (IPv4), 42421 (IPv6) / handle 0x10ad in each direction.
//! Both filters retain the same maps after the loader closes the ELF.
use std::{
    ffi::{CString, c_char, c_void},
    io,
    net::Ipv4Addr,
    ptr,
};
type Ptr = *mut c_void;
#[repr(C)]
struct Hook {
    size: usize,
    index: i32,
    point: u32,
    parent: u32,
    #[cfg(target_pointer_width = "64")]
    reserved: u32,
}
#[repr(C)]
struct Options {
    size: usize,
    fd: i32,
    flags: u32,
    id: u32,
    handle: u32,
    priority: u32,
    // libbpf checks all bytes through sz, including C trailing padding.
    #[cfg(target_pointer_width = "64")]
    reserved: u32,
}
impl Options {
    fn new(v6: bool) -> Self {
        Self {
            size: size_of::<Self>(),
            fd: 0,
            flags: 0,
            id: 0,
            handle: 0x10ad,
            priority: 42420 + u32::from(v6),
            #[cfg(target_pointer_width = "64")]
            reserved: 0,
        }
    }
}
struct Library(Ptr);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.0);
        }
    }
}
impl Library {
    fn open() -> io::Result<Self> {
        let p = unsafe { libc::dlopen(c"libbpf.so.1".as_ptr(), libc::RTLD_NOW) };
        if p.is_null() {
            Err(io::Error::other("cannot load libbpf.so.1"))
        } else {
            Ok(Self(p))
        }
    }
}
// Resolve only stable libbpf 1.x signatures while Library is alive.
macro_rules! symbol {
    ($lib:expr,$name:literal,$ty:ty) => {{
        let p = libc::dlsym($lib.0, concat!($name, "\0").as_ptr().cast());
        if p.is_null() {
            return Err(io::Error::other(concat!("missing ", $name)));
        }
        std::mem::transmute::<Ptr, $ty>(p)
    }};
}
fn check(rc: i32) -> io::Result<()> {
    if rc < 0 {
        Err(io::Error::from_raw_os_error(-rc))
    } else {
        Ok(())
    }
}
fn interface(wan: &str) -> io::Result<Hook> {
    let name = CString::new(wan)?;
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Hook {
        size: size_of::<Hook>(),
        index: index as i32,
        point: 1,
        parent: 0,
        #[cfg(target_pointer_width = "64")]
        reserved: 0,
    })
}
#[cfg(target_pointer_width = "64")]
#[test]
fn tc_padding_is_initialized() {
    assert_eq!(Options::new(false).reserved, 0);
    assert_eq!(
        std::mem::offset_of!(Options, reserved) + 4,
        size_of::<Options>()
    );
    assert_eq!(std::mem::offset_of!(Hook, reserved) + 4, size_of::<Hook>());
}
type Filter = unsafe extern "C" fn(*const Hook, *mut Options) -> i32;
// Only this process’s successful attaches convey ownership. A fresh daemon
// must not adopt a filter left behind by an earlier process.
type Owners = std::collections::BTreeMap<(i32, bool, u32), u32>;
static OWNERS: std::sync::Mutex<Owners> = std::sync::Mutex::new(Owners::new());
fn owners() -> io::Result<std::sync::MutexGuard<'static, Owners>> {
    OWNERS
        .lock()
        .map_err(|_| io::Error::other("tc ownership unavailable"))
}
fn owned(owners: &mut Owners, key: (i32, bool, u32), id: Option<u32>) -> io::Result<bool> {
    if id.is_some() && owners.get(&key).copied() == id {
        return Ok(true);
    }
    owners.remove(&key);
    if let Some(id) = id {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "foreign tc program {id} at ifindex {}, priority {}, point {}",
                key.0,
                Options::new(key.1).priority,
                key.2
            ),
        ));
    }
    Ok(false)
}
fn present(owners: &mut Owners, lib: &Library, h: &Hook, v6: bool) -> io::Result<bool> {
    let mut opts = Options::new(v6);
    let rc = unsafe { symbol!(lib, "bpf_tc_query", Filter)(h, &mut opts) };
    let id = if rc == -libc::ENOENT || rc == -libc::EINVAL {
        None
    } else {
        check(rc)?;
        Some(opts.id)
    };
    owned(owners, (h.index, v6, h.point), id)
}
fn check_pair(owners: &mut Owners, lib: &Library, h: &mut Hook, v6: bool) -> io::Result<bool> {
    h.point = 1;
    let ingress = present(owners, lib, h, v6)?;
    h.point = 2;
    let egress = present(owners, lib, h, v6);
    h.point = 1;
    Ok(egress? && ingress)
}
pub fn installed(wan: &str) -> io::Result<bool> {
    pair_present(wan, false)
}
pub fn installed_v6(wan: &str) -> io::Result<bool> {
    pair_present(wan, true)
}
fn pair_present(wan: &str, v6: bool) -> io::Result<bool> {
    let mut h = interface(wan)?;
    let lib = Library::open()?;
    check_pair(&mut *owners()?, &lib, &mut h, v6)
}
pub fn remove(wan: &str) -> io::Result<()> {
    detach(wan, false)
}
pub fn remove_v6(wan: &str) -> io::Result<()> {
    detach(wan, true)
}
fn detach(wan: &str, v6: bool) -> io::Result<()> {
    let mut h = match interface(wan) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENODEV | libc::ENXIO)) => return Ok(()),
        r => r?,
    };
    let lib = Library::open()?;
    let mut registry = owners()?;
    for point in [2, 1] {
        h.point = point;
        let key = (h.index, v6, point);
        if !registry.contains_key(&key) {
            continue;
        }
        match present(&mut registry, &lib, &h, v6) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Ok(false) => continue,
            Err(e) => return Err(e),
            Ok(true) => {
                check(unsafe { symbol!(lib, "bpf_tc_detach", Filter)(&h, &mut Options::new(v6)) })?;
                registry.remove(&key);
            }
        }
    }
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
pub fn install(wan: &str, lan: Ipv4Addr, prefix: u8, public: Ipv4Addr) -> io::Result<()> {
    attach_pair(wan, settings(lan, prefix, public, 0)?, false)
}
pub(crate) fn quarantine_v6(wan: &str) -> io::Result<()> {
    attach_pair(wan, [0; 4], true)
}
/// Protect a routed LAN /64 before enabling forwarding.
pub fn install_v6(wan: &str, lan_prefix: std::net::Ipv6Addr) -> io::Result<()> {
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
    )
}
fn attach_pair(wan: &str, mut config: [u32; 4], v6: bool) -> io::Result<()> {
    let mut hook = interface(wan)?;
    let l2 = match std::fs::read_to_string(format!("/sys/class/net/{wan}/type"))?.trim() {
        "1" => 14,
        "512" => 0,
        _ => return Err(io::Error::other("expected Ethernet or PPP WAN")),
    };
    config[3] = l2;
    let lib = Library::open()?;
    static OBJECT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ownct.bpf.o"));
    // SAFETY: pointers come from the same library. Keep the object alive through
    // both attaches. settings is a singleton array with a 16-byte value.
    unsafe {
        let close = symbol!(lib, "bpf_object__close", unsafe extern "C" fn(Ptr));
        let obj = symbol!(
            lib,
            "bpf_object__open_mem",
            unsafe extern "C" fn(*const c_void, usize, Ptr) -> Ptr
        )(OBJECT.as_ptr().cast(), OBJECT.len(), ptr::null_mut());
        if obj.is_null() {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            check(symbol!(
                lib,
                "bpf_object__load",
                unsafe extern "C" fn(Ptr) -> i32
            )(obj))?;
            let map = symbol!(
                lib,
                "bpf_object__find_map_by_name",
                unsafe extern "C" fn(Ptr, *const c_char) -> Ptr
            )(obj, (if v6 { c"settings6" } else { c"settings" }).as_ptr());
            if map.is_null() {
                return Err(io::Error::other("missing settings"));
            }
            check(symbol!(
                lib,
                "bpf_map__update_elem",
                unsafe extern "C" fn(Ptr, *const u32, usize, *const u32, usize, u64) -> i32
            )(map, &0, 4, config.as_ptr(), 16, 0))?;
            let create = symbol!(
                lib,
                "bpf_tc_hook_create",
                unsafe extern "C" fn(*mut Hook) -> i32
            )(&mut hook);
            if create != -libc::EEXIST {
                check(create)?;
            }
            let mut registry = owners()?;
            check_pair(&mut registry, &lib, &mut hook, v6)?;
            let attach = symbol!(lib, "bpf_tc_attach", Filter);
            for (point, name) in if v6 {
                [(1, c"ownct6_in"), (2, c"ownct6_out")]
            } else {
                [(1, c"ownct_in"), (2, c"ownct_out")]
            } {
                hook.point = point;
                let program = symbol!(
                    lib,
                    "bpf_object__find_program_by_name",
                    unsafe extern "C" fn(Ptr, *const c_char) -> Ptr
                )(obj, name.as_ptr());
                if program.is_null() {
                    return Err(io::Error::other("missing tc program"));
                }
                let mut opts = Options::new(v6);
                opts.fd =
                    symbol!(lib, "bpf_program__fd", unsafe extern "C" fn(Ptr) -> i32)(program);
                opts.flags = present(&mut registry, &lib, &hook, v6)? as u32;
                check(attach(&hook, &mut opts))?;
                if opts.id == 0 {
                    return Err(io::Error::other("tc attach returned no program ID"));
                }
                registry.insert((hook.index, v6, point), opts.id);
            }
            Ok(())
        })();
        close(obj);
        // Keep IPv6 ingress protection; IPv4 rollback must release forwarding first.
        result
    }
}
#[test]
fn tc_ownership_is_bound_to_program_interface_protocol_and_direction() {
    for v6 in [false, true] {
        let key = (7, v6, 1);
        let mut registry = Owners::from([(key, 52)]);
        for other in [(8, v6, 1), (7, !v6, 1), (7, v6, 2)] {
            assert_eq!(
                owned(&mut registry, other, Some(52)).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
        }
        assert!(owned(&mut registry, key, Some(52)).unwrap());
        assert!(owned(&mut registry, key, Some(53)).is_err());
        assert!(registry.is_empty());
        registry.insert(key, 54);
        assert!(!owned(&mut registry, key, None).unwrap());
        assert!(owned(&mut registry, key, Some(54)).is_err());
    }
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
