#![no_std]
#![no_main]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use aya_ebpf::{
    bindings::{TC_ACT_OK, bpf_timer},
    btf_maps::Array,
    helpers::{bpf_timer_cancel, bpf_timer_init, bpf_timer_set_callback, bpf_timer_start},
    macros::{btf_map, classifier},
    programs::TcContext,
};
use core::{ffi::c_void, ptr::addr_of_mut};

pub const TIMER_INTERVAL_NS: u64 = 10_000_000;

/// Exact BTF value layout: 16-byte timer followed by the callback tick counter.
#[repr(C)]
pub struct TimerValue {
    pub timer: bpf_timer,
    pub ticks: u64,
}

#[btf_map]
pub static TIMER_VALUE: Array<TimerValue, 1> = Array::new();

/// 0=stop request, 1=arm request, 2=armed, 3=stopped acknowledgement.
#[btf_map]
pub static CONTROL: Array<u32, 1> = Array::new();

#[unsafe(link_section = "license")]
#[unsafe(export_name = "loimi_timer_probe_license")]
static LICENSE: [u8; 13] = *b"Dual BSD/GPL\0";

// Deliberately no #[no_mangle]: the verifier requires a local callback symbol.
extern "C" fn timer_callback(_map: *mut c_void, _key: *mut u32, value: *mut TimerValue) -> i32 {
    if value.is_null() {
        return 0;
    }
    unsafe {
        (*value).ticks = (*value).ticks.wrapping_add(1);
        // start is oneshot: callback self-rearming creates the periodic ticks.
        let _ = bpf_timer_start(addr_of_mut!((*value).timer), TIMER_INTERVAL_NS, 0);
    }
    0
}

fn timer_map_ptr() -> *mut c_void {
    (&TIMER_VALUE as *const Array<TimerValue, 1>)
        .cast_mut()
        .cast()
}

#[classifier]
pub fn timer_gate(_ctx: TcContext) -> i32 {
    let control = CONTROL.get(0).copied().unwrap_or(0);
    let Some(value) = TIMER_VALUE.get_ptr_mut(0) else {
        return TC_ACT_OK;
    };
    let timer = unsafe { addr_of_mut!((*value).timer) };
    unsafe {
        match control {
            0 => {
                let _ = bpf_timer_cancel(timer);
                // Acknowledgement is written only after the cancel helper runs.
                let _ = CONTROL.set(0, &3u32, 0);
            }
            1 => {
                // Diagnostic boundary: helper return codes are deliberately not
                // persisted in a LAST_ERROR map. CONTROL=2 proves this packet
                // consumed the edge; ticks growth/freeze is the behavioral oracle.
                // init returns 0 once and EBUSY thereafter; arm must tolerate both.
                let _ = bpf_timer_init(timer, timer_map_ptr(), 0);
                // arm always reinstalls the callback: start alone fails after cancel.
                let _ = bpf_timer_set_callback(timer, timer_callback as *const () as *mut c_void);
                let _ = bpf_timer_start(timer, TIMER_INTERVAL_NS, 0);
                let _ = CONTROL.set(0, &2u32, 0);
            }
            _ => {}
        }
    }
    TC_ACT_OK
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
