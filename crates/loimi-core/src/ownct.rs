//! WAN clsact ownership: reserve priority 42420 (IPv4), 42421 (IPv6) / handle 0x10ad in each direction.
//! Both filters retain the same maps after the loader closes the ELF.
mod journal;
use journal::{Program, Record, Slot};
use std::{
    ffi::{CString, c_char, c_void},
    io,
    net::Ipv4Addr,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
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
type Owners = std::collections::BTreeMap<(String, i32, bool), Slot>;
static OWNERS: std::sync::Mutex<Owners> = std::sync::Mutex::new(Owners::new());
fn owners() -> io::Result<std::sync::MutexGuard<'static, Owners>> {
    OWNERS
        .lock()
        .map_err(|_| io::Error::other("tc ownership unavailable"))
}
fn reap_removed_interfaces(registry: &mut Owners, scope: &str) {
    registry.retain(|(owner_scope, index, _), slot| {
        if owner_scope != scope {
            return true;
        }
        let mut name = [0 as c_char; libc::IF_NAMESIZE];
        let found = unsafe { libc::if_indextoname(*index as u32, name.as_mut_ptr()) };
        if found.is_null()
            && matches!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ENODEV | libc::ENXIO)
            )
        {
            // TC filters disappeared with the link. Drop its live lock too,
            // so repeated PPP creation/removal cannot leak descriptors.
            return slot.clear().is_err();
        }
        true
    });
}
// Stable prefix of Linux UAPI struct bpf_prog_info, through load_time.
#[repr(C, align(8))]
#[derive(Default)]
struct ProgInfo {
    kind: u32,
    id: u32,
    tag: [u8; 8],
    jited_len: u32,
    xlated_len: u32,
    jited: u64,
    xlated: u64,
    loaded_ns: u64,
}
fn program_info(lib: &Library, fd: i32) -> io::Result<Program> {
    let mut info = ProgInfo::default();
    let mut len = size_of::<ProgInfo>() as u32;
    check(unsafe {
        symbol!(
            lib,
            "bpf_obj_get_info_by_fd",
            unsafe extern "C" fn(i32, *mut ProgInfo, *mut u32) -> i32
        )(fd, &mut info, &mut len)
    })?;
    if len != size_of::<ProgInfo>() as u32 || info.kind != 3 || info.id == 0 || info.loaded_ns == 0
    {
        return Err(io::Error::other("missing TC program identity"));
    }
    Ok(Program {
        id: info.id,
        tag: info.tag,
        loaded_ns: info.loaded_ns,
    })
}
fn present(lib: &Library, h: &Hook, v6: bool, record: &Record) -> io::Result<Option<Program>> {
    let mut opts = Options::new(v6);
    let rc = unsafe { symbol!(lib, "bpf_tc_query", Filter)(h, &mut opts) };
    if rc == -libc::ENOENT || rc == -libc::EINVAL {
        return Ok(None);
    }
    check(rc)?;
    let foreign = || {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "foreign tc program {} at ifindex {}, priority {}, point {}",
                opts.id, h.index, opts.priority, h.point
            ),
        )
    };
    let fd = unsafe {
        symbol!(
            lib,
            "bpf_prog_get_fd_by_id",
            unsafe extern "C" fn(u32) -> i32
        )(opts.id)
    };
    if fd == -libc::ENOENT {
        return Err(foreign());
    }
    check(fd)?;
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let program = program_info(lib, fd.as_raw_fd())?;
    if program.id != opts.id || !record.contains(h.point, program) {
        return Err(foreign());
    }
    Ok(Some(program))
}
fn check_pair(
    lib: &Library,
    h: &mut Hook,
    v6: bool,
    record: &Record,
) -> io::Result<[Option<Program>; 2]> {
    h.point = 1;
    let ingress = present(lib, h, v6, record)?;
    h.point = 2;
    let egress = present(lib, h, v6, record);
    h.point = 1;
    Ok([ingress, egress?])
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
    let registry = owners()?;
    let key = (Slot::scope()?, h.index, v6);
    let mut read = |slot: &Slot| check_pair(&lib, &mut h, v6, &slot.read()?);
    if let Some(slot) = registry.get(&key) {
        return Ok(read(slot)?.iter().all(Option::is_some));
    }
    // Validate stale hooks, but don't report them active: installation must
    // apply the requested settings, even after a crash before forwarding setup.
    read(&Slot::lock(&key)?)?;
    Ok(false)
}
pub fn remove(wan: &str) -> io::Result<()> {
    detach(wan, false)
}
pub fn remove_v6(wan: &str) -> io::Result<()> {
    detach(wan, true)
}
fn detach(wan: &str, v6: bool) -> io::Result<()> {
    let scope = Slot::scope()?;
    let mut registry = owners()?;
    reap_removed_interfaces(&mut registry, &scope);
    let mut h = match interface(wan) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENODEV | libc::ENXIO)) => return Ok(()),
        r => r?,
    };
    let lib = Library::open()?;
    let key = (scope, h.index, v6);
    let Some(slot) = registry.get(&key) else {
        return Ok(());
    };
    let record = slot.read()?;
    for point in [2, 1] {
        h.point = point;
        match present(&lib, &h, v6, &record) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Ok(None) => continue,
            Err(e) => return Err(e),
            Ok(Some(_)) => {
                check(unsafe { symbol!(lib, "bpf_tc_detach", Filter)(&h, &mut Options::new(v6)) })?;
            }
        }
    }
    slot.clear()?;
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
            let scope = Slot::scope()?;
            reap_removed_interfaces(&mut registry, &scope);
            let key = (scope, hook.index, v6);
            let pending = if registry.contains_key(&key) {
                None
            } else {
                Some(Slot::lock(&key)?)
            };
            let slot = pending.as_ref().unwrap_or_else(|| &registry[&key]);
            let mut record = slot.read()?;
            check_pair(&lib, &mut hook, v6, &record)?;
            let slot = if let Some(pending) = pending {
                registry.entry(key).or_insert(pending)
            } else {
                registry.get_mut(&key).unwrap()
            };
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
                let next = program_info(&lib, opts.fd)?;
                let current = present(&lib, &hook, v6, &record)?;
                record.stage(point, current, Some(next));
                slot.write(&record)?;
                // Recheck after publishing the stage; classic TC has no ID CAS.
                if present(&lib, &hook, v6, &record)? != current {
                    return Err(io::Error::other("TC filter changed before attach"));
                }
                opts.flags = u32::from(current.is_some());
                check(attach(&hook, &mut opts))?;
                if opts.id != next.id {
                    return Err(io::Error::other("TC attach returned unexpected program ID"));
                }
                record.stage(point, Some(next), None);
                slot.write(&record)?;
            }
            Ok(())
        })();
        close(obj);
        // Keep IPv6 ingress protection; IPv4 rollback must release forwarding first.
        result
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
