#![no_std]
#![no_main]
mod handoff;
use aya_ebpf::{
    helpers::{
        bpf_sk_assign, bpf_sk_lookup_tcp, bpf_sk_lookup_udp, bpf_sk_release, bpf_skc_lookup_tcp,
    },
    macros::{classifier, map},
    maps::{Array, HashMap},
    programs::TcContext,
    EbpfContext,
};
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
#[no_mangle]
#[link_section = "license"]
static LICENSE: [u8; 4] = *b"GPL\0";
#[map]
static PORTS: Array<u16> = Array::with_max_entries(4, 0);
#[map]
static LOCAL: HashMap<[u32; 4], u8> = HashMap::with_max_entries(1024, 0);
const NEXT: i32 = -1;
const DROP: i32 = 2;
#[classifier]
pub fn intercept(ctx: TcContext) -> i32 {
    classify(&ctx).unwrap_or(DROP)
}
fn classify(ctx: &TcContext) -> Result<i32, i64> {
    let (tcp, v6, offset) = match u16::from_be(ctx.load(12)?) {
        0x800 => {
            let ip = ctx.load::<u8>(30)?;
            if ip >= 224 || ip == 127 || ip == 0 {
                return Ok(NEXT);
            }
            let proto = ctx.load::<u8>(23)?;
            if !matches!(proto, 6 | 17) {
                return Ok(NEXT);
            }
            if u16::from_be(ctx.load(20)?) & 0x3fff != 0 {
                return Ok(DROP);
            }
            (
                proto == 6,
                false,
                14 + 4 * (ctx.load::<u8>(14)? & 15) as usize,
            )
        }
        0x86dd => {
            let ip = u16::from_be(ctx.load(38)?);
            if ip >= 0xff00 || ip & 0xffc0 == 0xfe80 {
                return Ok(NEXT);
            }
            let proto = ctx.load::<u8>(20)?;
            if matches!(proto, 0 | 43 | 44 | 60) {
                return Ok(
                    if handoff::icmpv6_after_options(proto, |at| ctx.load(at))? {
                        NEXT
                    } else {
                        DROP
                    },
                );
            }
            if !matches!(proto, 6 | 17) {
                return Ok(NEXT);
            }
            (proto == 6, true, 54)
        }
        _ => return Ok(NEXT),
    };
    let mut tuple = [0u32; 9];
    let len = if v6 {
        tuple[..8].copy_from_slice(&ctx.load::<[u32; 8]>(22)?);
        tuple[8] = ctx.load(offset)?;
        36
    } else {
        tuple[0] = ctx.load(26)?;
        tuple[1] = ctx.load(30)?;
        tuple[2] = ctx.load(offset)?;
        12
    };
    let dst = if v6 {
        [tuple[4], tuple[5], tuple[6], tuple[7]]
    } else {
        [0, 0, 0xffff0000, tuple[1]]
    };
    if unsafe { LOCAL.get(&dst) }.is_some() {
        return Ok(NEXT);
    }
    let Some(port) = PORTS.get(2 * v6 as u32 + (!tcp) as u32) else {
        return Ok(DROP);
    };
    unsafe {
        let ptr = tuple.as_mut_ptr().cast();
        // The handshake ACK must reach the SYN request socket. A full-socket
        // lookup misses it and assigning the listener again resets the flow.
        let mut sk = if tcp {
            bpf_skc_lookup_tcp(ctx.as_ptr(), ptr, len, u64::MAX, 0)
        } else {
            core::ptr::null_mut()
        };
        if !sk.is_null() {
            if handoff::listener((*sk).state) {
                bpf_sk_release(sk.cast());
                sk = core::ptr::null_mut();
            }
        }
        if sk.is_null() {
            if v6 {
                tuple[4] = 0;
                tuple[5] = 0;
                tuple[6] = 0;
                tuple[7] = 1u32.to_be();
                tuple[8] = (tuple[8] & 65535) | ((*port as u32) << 16)
            } else {
                tuple[1] = 0x7f000001u32.to_be();
                tuple[2] = (tuple[2] & 65535) | ((*port as u32) << 16)
            }
            sk = if tcp {
                bpf_sk_lookup_tcp(ctx.as_ptr(), ptr, len, u64::MAX, 0)
            } else {
                bpf_sk_lookup_udp(ctx.as_ptr(), ptr, len, u64::MAX, 0)
            };
            if sk.is_null() {
                return Ok(DROP);
            }
            // Only the original tuple may reuse a child or request socket.
            if tcp && !handoff::listener((*sk).state) {
                bpf_sk_release(sk.cast());
                return Ok(DROP);
            }
        }
        let result = bpf_sk_assign(ctx.as_ptr(), sk.cast(), 0);
        bpf_sk_release(sk.cast());
        if result != 0 {
            return Ok(DROP);
        }
        (*ctx.as_ptr().cast::<aya_ebpf::bindings::__sk_buff>()).mark = 0x4c50;
    }
    Ok(NEXT)
}
