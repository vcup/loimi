#![no_std]
#![no_main]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use aya_ebpf::{
    btf_maps::{Array, ArrayOfMaps, PerCpuArray},
    macros::{btf_map, classifier},
    programs::TcContext,
};

/// Two independently allocated per-CPU generation counters.
#[btf_map]
pub static SLOT_COUNTER: ArrayOfMaps<PerCpuArray<u64, 1>, 2> = ArrayOfMaps::new();

/// Userspace switches the active generation without replacing the TCX link.
#[btf_map]
pub static ACTIVE_SLOT: Array<u32, 1> = Array::new();

#[unsafe(link_section = "license")]
#[unsafe(export_name = "loimi_map_probe_license")]
static LICENSE: [u8; 13] = *b"Dual BSD/GPL\0";

#[classifier]
pub fn map_probe_ingress(_ctx: TcContext) -> i32 {
    let slot = ACTIVE_SLOT.get(0).copied().unwrap_or(0);
    if slot > 1 {
        return aya_ebpf::bindings::TC_ACT_OK;
    }
    if let Some(counter) = SLOT_COUNTER.get_value_ptr_mut(slot, &0u32) {
        unsafe { *counter = (*counter).saturating_add(1) };
    }
    aya_ebpf::bindings::TC_ACT_OK
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
