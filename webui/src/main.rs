//! The CSR view is wasm-only; host tests exercise the pure wire models in `api`.
mod api;
mod lan;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod lan_ui;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod maintenance_ui;
#[cfg(any(target_arch = "wasm32", test))]
mod proxy_ui;
#[cfg(any(target_arch = "wasm32", test))]
mod wan_form;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod wan_ui;
mod write;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod write_ui;
#[cfg(all(target_arch = "wasm32", not(test)))]
#[rustfmt::skip]
mod ui;

#[cfg(all(target_arch = "wasm32", not(test)))]
fn main() {
    ui::mount();
}

#[cfg(not(all(target_arch = "wasm32", not(test))))]
fn main() {}
