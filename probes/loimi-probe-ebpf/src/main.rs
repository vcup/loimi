#![no_std]
#![no_main]
// aya_ebpf::classifier generates the raw-pointer kernel ABI; the Rust entry point remains safe.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use aya_ebpf::{
    btf_maps::PerCpuArray,
    macros::{btf_map, classifier},
    programs::TcContext,
};

#[btf_map]
pub static PKT_COUNT: PerCpuArray<u64, 1> = PerCpuArray::new();

#[unsafe(link_section = "license")]
#[unsafe(export_name = "loimi_probe_license")]
static LICENSE: [u8; 13] = *b"Dual BSD/GPL\0";

#[classifier]
pub fn probe_ingress(_ctx: TcContext) -> i32 {
    if let Some(counter) = PKT_COUNT.get_ptr_mut(0) {
        unsafe { *counter = (*counter).saturating_add(1) };
    }
    aya_ebpf::bindings::TC_ACT_OK
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {}
}
