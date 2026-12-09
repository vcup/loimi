//! The CSR view is wasm-only; host tests exercise the pure wire models in `api`.
mod api;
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
