// SPDX-License-Identifier: GPL-2.0
#![no_std]
#![no_main]
#![feature(core_intrinsics)]
#![allow(internal_features)]
#![allow(non_upper_case_globals)] // Stable map names.
use aya_ebpf::{
    bindings::{BPF_F_INVALIDATE_HASH, BPF_F_MARK_MANGLED_0, BPF_F_PSEUDO_HDR},
    helpers::{bpf_get_prandom_u32, bpf_ktime_get_ns},
    macros::{classifier, map},
    maps::{Array, LruHashMap},
    programs::TcContext as Skb,
    EbpfContext,
};
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
#[no_mangle]
#[link_section = "license"]
static LICENSE: [u8; 4] = *b"GPL\0";
// Continue through the TCX chain (including the other IP family).
const TCX_NEXT: i32 = -1;
const TCX_DROP: i32 = 2;
type Verdict = Result<(), i64>;
const DROP: Verdict = Err(1);
const SECOND: u64 = 1000000000;
// Addresses and ports remain in wire order. Map layout is shared with userspace.
#[repr(C)]
#[derive(Clone, Copy)]
struct Config {
    network: u32,
    mask: u32,
    public_ip: u32,
    l2: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Tuple {
    local: u32,
    peer: u32,
    port: u16,
    peer_port: u16,
    proto: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Binding {
    inside: Tuple,
    expires: u64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Fragment {
    addr: u32,
    pad: u32,
    expires: u64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Ip {
    version: u8,
    tos: u8,
    len: u16,
    id: u16,
    frag: u16,
    ttl: u8,
    proto: u8,
    sum: u16,
    src: u32,
    dst: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Ip6 {
    version: u32,
    len: u16,
    proto: u8,
    hops: u8,
    src: [u32; 4],
    dst: [u32; 4],
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Flow6 {
    local: [u32; 4],
    peer: [u32; 4],
    port: u16,
    remote: u16,
    proto: u32,
}
#[map]
static settings: Array<Config> = Array::with_max_entries(1, 0);
#[map]
static settings6: Array<Config> = Array::with_max_entries(1, 0);
#[map]
static forward: LruHashMap<Tuple, u16> = LruHashMap::with_max_entries(65536, 0);
#[map]
static reverse: LruHashMap<Tuple, Binding> = LruHashMap::with_max_entries(65536, 0);
#[map]
static fragments: LruHashMap<Tuple, Fragment> = LruHashMap::with_max_entries(65536, 0);
#[map]
static flows6: LruHashMap<Flow6, u64> = LruHashMap::with_max_entries(65536, 0);
// bpfel lacks std AtomicU64 cfg. Emit native BPF cmpxchg on aligned map deadlines.
#[inline(always)]
unsafe fn cas(ptr: *mut u64, old: u64, new: u64) -> u64 {
    use core::intrinsics::AtomicOrdering::SeqCst;
    core::intrinsics::atomic_cxchg::<u64, { SeqCst }, { SeqCst }>(ptr, old, new).0
}
#[classifier]
pub fn ownct_in(skb: Skb) -> i32 {
    if unsafe { translate::<true>(&skb) }.is_ok() {
        TCX_NEXT
    } else {
        TCX_DROP
    }
}
#[classifier]
pub fn ownct_out(skb: Skb) -> i32 {
    if unsafe { translate::<false>(&skb) }.is_ok() {
        TCX_NEXT
    } else {
        TCX_DROP
    }
}
#[classifier]
pub fn ownct6_in(skb: Skb) -> i32 {
    if unsafe { policy6::<true>(&skb) }.is_ok() {
        TCX_NEXT
    } else {
        TCX_DROP
    }
}
#[classifier]
pub fn ownct6_out(skb: Skb) -> i32 {
    if unsafe { policy6::<false>(&skb) }.is_ok() {
        TCX_NEXT
    } else {
        TCX_DROP
    }
}
#[inline(always)]
unsafe fn policy6<const IN: bool>(s: &Skb) -> Verdict {
    let ctx = s.as_ptr().cast::<aya_ebpf::bindings::__sk_buff>();
    if (*ctx).protocol != 0x86ddu16.to_be() as u32 {
        return Ok(());
    }
    let cfg = settings6.get(0).ok_or(1i64)?;
    let base = cfg.l2 as usize;
    let mut ip: Ip6 = s.load(base)?;
    if ip.version.to_be() >> 28 != 6 {
        return DROP;
    }
    let dest = ip.dst[0].to_be();
    if dest >> 22 == 0x3fa || dest & 0xff0f0000 == 0xff020000 {
        return Ok(());
    }
    let mut off = base + 40;
    let end = off + ip.len.to_be() as usize;
    if end > s.len() as usize || off + 8 > end {
        return DROP;
    }
    let mut w: [u16; 4] = s.load(off)?;
    let delegated = ip.dst[0] == cfg.network && ip.dst[1] == cfg.mask;
    if IN
        && !delegated
        && ip.proto == 58
        && ip.hops == 255
        && matches!(w[0].to_be(), 0x8700 | 0x8800)
    {
        return Ok(());
    }
    if !IN
        && (*ctx).ingress_ifindex != 0
        && (cfg.network | cfg.mask == 0 || ip.src[0] != cfg.network || ip.src[1] != cfg.mask)
    {
        return DROP;
    }
    // ICMPv6 errors must quote a tracked packet from this recipient.
    let quote = IN && ip.proto == 58 && matches!(w[0].to_be() >> 8, 1..=4);
    if quote {
        let recipient = ip.dst;
        off += 8;
        if off + 48 > end {
            return DROP;
        }
        ip = s.load(off)?;
        if ip.version.to_be() >> 28 != 6 || recipient != ip.src {
            return DROP;
        }
        off += 40;
        w = s.load(off)?;
    }
    let reply = IN && !quote;
    let mut key = Flow6 {
        local: if reply { ip.dst } else { ip.src },
        peer: if reply { ip.src } else { ip.dst },
        port: w[reply as usize],
        remote: w[!reply as usize],
        proto: ip.proto as u32,
    };
    let mut ttl = 60;
    let mut flags: u8 = 0;
    match ip.proto {
        58 => {
            if w[0].to_be() != if reply { 0x8100 } else { 0x8000 } {
                return DROP;
            }
            key.port = w[2];
            key.remote = w[3];
            ttl = 10
        }
        6 if !quote => {
            if off + 20 > end {
                return DROP;
            }
            flags = s.load(off + 13)?;
            if reply && flags & 20 == 0 {
                return DROP;
            }
            if flags & 7 == 0 {
                ttl = 300
            }
        }
        6 | 17 => {}
        _ => return DROP,
    }
    let now = bpf_ktime_get_ns();
    let expiry = flows6.get_ptr(&key);
    if (IN || ip.proto == 6 && flags & 23 != 2) && *expiry.ok_or(1i64)? <= now {
        return DROP;
    }
    if quote {
        return Ok(());
    }
    if reply && ip.proto == 58 || flags & 4 != 0 {
        let _ = flows6.remove(&key);
    } else if !IN {
        flows6.insert(&key, &(now + ttl * SECOND), 0)?;
    }
    Ok(())
}
#[inline(always)]
unsafe fn refresh(b: *mut Binding, now: u64, expiry: u64) -> Verdict {
    let d = (*b).expires;
    if d <= now || d < expiry && cas(&raw mut (*b).expires, d, expiry) <= now {
        return DROP;
    }
    Ok(())
}
#[inline(always)]
unsafe fn allocate(key: Tuple, public: u32, now: u64, expires: u64) -> Result<u16, i64> {
    let mut wire = Tuple {
        local: public,
        ..key
    };
    if let Some(p) = forward.get_ptr(&key) {
        wire.port = *p;
        if let Some(b) = reverse.get_ptr_mut(&wire) {
            if (*b).inside.local == key.local && (*b).inside.port == key.port && (*b).expires > now
            {
                refresh(b, now, expires)?;
                if wire.port != 0 {
                    return Ok(wire.port);
                }
            } else {
                let _ = forward.remove(&key);
            }
        } else {
            let _ = forward.remove(&key);
        }
    }
    let fresh = Binding {
        inside: key,
        expires,
    };
    for _ in 0..32 {
        wire.port = ((61000 + bpf_get_prandom_u32() % 4536) as u16).to_be();
        // Only the allocator that retires an expired reservation can remove it.
        if let Some(old) = reverse.get_ptr_mut(&wire) {
            let d = (*old).expires;
            if d == 0 || d > now || cas(&raw mut (*old).expires, d, 0) != d {
                continue;
            }
            let _ = reverse.remove(&wire);
        }
        if reverse.insert(&wire, &fresh, 1).is_ok() {
            if forward.insert(&key, &wire.port, 1).is_err() {
                let _ = reverse.remove(&wire);
                return Err(1);
            }
            return Ok(wire.port);
        }
    }
    Err(1)
}
impl Ip {
    fn header(self) -> Result<usize, i64> {
        if self.version >> 4 != 4 || self.version & 15 < 5 {
            return Err(1);
        }
        Ok((self.version & 15) as usize * 4)
    }
    fn key(self, w: [u16; 4], reply: bool) -> Tuple {
        let echo = self.proto == 1;
        Tuple {
            local: if reply { self.dst } else { self.src },
            peer: if reply { self.src } else { self.dst },
            port: if echo { w[2] } else { w[reply as usize] },
            peer_port: if echo { 0 } else { w[!reply as usize] },
            proto: self.proto.into(),
        }
    }
    fn checksum(self) -> usize {
        match self.proto {
            1 => 2,
            17 => 6,
            _ => 16,
        }
    }
    fn port_offset(self, reply: bool) -> usize {
        if self.proto == 1 {
            4
        } else {
            2 * reply as usize
        }
    }
}
#[inline(always)]
fn address<const IN: bool>(s: &Skb, base: usize, local: u32, target: u32) -> Verdict {
    s.l3_csum_replace(base + 10, local.into(), target.into(), 4)?;
    s.store(
        base + if IN { 16 } else { 12 },
        &target,
        BPF_F_INVALIDATE_HASH.into(),
    )
}
// Errors quote the opposite direction. Never create or refresh state from a quote.
#[inline(always)]
unsafe fn error_packet<const IN: bool>(
    s: &Skb,
    base: usize,
    icmp: usize,
    end: usize,
    local: u32,
    public: u32,
) -> Verdict {
    let inner = icmp + 8;
    let ip: Ip = s.load(inner)?;
    let data = inner + ip.header()?;
    if data + 8 > end || ip.frag.to_be() & 0x1fff != 0 || !matches!(ip.proto, 1 | 6 | 17) {
        return DROP;
    }
    let w = s.load(data)?;
    let key = ip.key(w, !IN);
    let echo = ip.proto == 1;
    let udp = ip.proto == 17;
    if key.local != local || echo && w[0].to_be() != if IN { 0x800 } else { 0 } {
        return DROP;
    }
    let mut wire = key;
    if !IN {
        wire.local = public;
        wire.port = *forward.get_ptr(&key).ok_or(1i64)?;
    }
    let b = match reverse.get_ptr(&wire) {
        Some(p) if (*p).expires > bpf_ktime_get_ns() => (*p).inside,
        _ => return if IN { Ok(()) } else { DROP },
    };
    if *forward.get_ptr(&b).ok_or(1i64)? != wire.port
        || !IN && (b.local != local || b.port != key.port)
    {
        return DROP;
    }
    let addr = if IN { b.local } else { public };
    let port = if IN { b.port } else { wire.port };
    // Quoted IP address and header checksum deltas cancel. Include any quoted transport checksum.
    let check = data + ip.checksum();
    if check + 2 <= end {
        let before: u16 = s.load(check)?;
        if !udp || before != 0 {
            if !echo {
                s.l3_csum_replace(check, local.into(), addr.into(), 4)?;
            }
            s.l3_csum_replace(check, key.port.into(), port.into(), 2)?;
            let mut after: u16 = s.load(check)?;
            if udp && after == 0 {
                after = 0xffff;
                s.store(check, &after, 0)?;
            }
            s.l4_csum_replace(icmp + 2, before.into(), after.into(), 2)?;
        }
    }
    s.l4_csum_replace(icmp + 2, key.port.into(), port.into(), 2)?;
    s.l3_csum_replace(inner + 10, local.into(), addr.into(), 4)?;
    s.store(inner + if IN { 12 } else { 16 }, &addr, 0)?;
    s.store(data + ip.port_offset(!IN), &port, 0)?;
    address::<IN>(s, base, local, addr)
}
#[inline(always)]
unsafe fn translate<const IN: bool>(s: &Skb) -> Verdict {
    let ctx = s.as_ptr().cast::<aya_ebpf::bindings::__sk_buff>();
    if (*ctx).protocol != 0x800u16.to_be() as u32 {
        return Ok(());
    }
    let Some(cfg) = settings.get(0) else {
        return Ok(());
    };
    let base = cfg.l2 as usize;
    let ip: Ip = s.load(base)?;
    let off = base + ip.header()?;
    let public = cfg.public_ip;
    if if IN {
        ip.dst != public
    } else {
        (*ctx).ingress_ifindex == 0 || ip.src & cfg.mask != cfg.network
    } {
        return Ok(());
    }
    let end = base + ip.len.to_be() as usize;
    let local = if IN { ip.dst } else { ip.src };
    let frag = ip.frag.to_be();
    let more = frag & 0x2000 != 0;
    if end > s.len() as usize || end <= off || more && (end - off) & 7 != 0 {
        return DROP;
    }
    // Reserve the translated reassembly tuple across LAN hosts sharing a packet ID.
    let id = Tuple {
        local: if IN { ip.src } else { public },
        peer: ip.dst,
        port: ip.id,
        peer_port: IN as u16,
        proto: ip.proto.into(),
    };
    let now = bpf_ktime_get_ns();
    let offset = frag & 0x1fff;
    if offset != 0 {
        let p = fragments.get_ptr(&id).ok_or(1i64)?;
        let owner = (*p).addr;
        if (*p).expires <= now || ip.proto == 6 && offset < 3 || owner == 0 || !IN && owner != local
        {
            return DROP;
        }
        return address::<IN>(s, base, local, if IN { owner } else { public });
    }
    if off + if ip.proto == 6 { 20 } else { 8 } > end {
        return DROP;
    }
    let echo = ip.proto == 1;
    let udp = ip.proto == 17;
    let unsupported = if IN { Ok(()) } else { DROP };
    if !matches!(ip.proto, 1 | 6 | 17) {
        return unsupported;
    }
    let w: [u16; 4] = s.load(off)?;
    if udp {
        let len = w[2].to_be() as usize;
        if len < 8
            || if more {
                len <= end - off
            } else {
                len > end - off
            }
        {
            return DROP;
        }
    } else if !echo {
        let tcp: [u8; 20] = s.load(off)?;
        let header = (tcp[12] >> 4) as usize * 4;
        if header < 20 || off + header > end {
            return DROP;
        }
    } else if matches!(w[0].to_be() >> 8, 3 | 11 | 12) {
        if more {
            return DROP;
        }
        return error_packet::<IN>(s, base, off, end, local, public);
    } else if w[0].to_be() != if IN { 0 } else { 0x800 } {
        return unsupported;
    }
    let key = ip.key(w, IN);
    let expiry = now
        + if echo {
            30
        } else if udp {
            120
        } else {
            7200
        } * SECOND;
    let (addr, port) = if IN {
        let Some(b) = reverse.get_ptr_mut(&key) else {
            return Ok(());
        };
        if (*b).expires <= now {
            return Ok(());
        }
        let inside = (*b).inside;
        if *forward.get_ptr(&inside).ok_or(1i64)? != key.port {
            return DROP;
        }
        refresh(b, now, expiry)?;
        (inside.local, inside.port)
    } else {
        (public, allocate(key, public, now, expiry)?)
    };
    if more {
        if let Some(p) = fragments.get_ptr_mut(&id) {
            let d = (*p).expires;
            if d > now {
                if IN || (*p).addr == local {
                    (*p).addr = 0;
                }
                return DROP;
            }
            if d == 0 || cas(&raw mut (*p).expires, d, 0) != d {
                return DROP;
            }
            let _ = fragments.remove(&id);
        }
        let save = Fragment {
            addr: if IN { addr } else { local },
            pad: 0,
            expires: now + 15 * SECOND,
        };
        fragments.insert(&id, &save, 1)?;
    }
    let check = off + ip.checksum();
    let flags = if udp { BPF_F_MARK_MANGLED_0 as u64 } else { 0 };
    if !echo {
        s.l4_csum_replace(
            check,
            local.into(),
            addr.into(),
            4 | BPF_F_PSEUDO_HDR as u64 | flags,
        )?;
    }
    s.l4_csum_replace(check, key.port.into(), port.into(), 2 | flags)?;
    address::<IN>(s, base, local, addr)?;
    s.store(off + ip.port_offset(IN), &port, 0)
}
