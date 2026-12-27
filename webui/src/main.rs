//! loimi WebUI (v0.8.0 full redesign): Leptos CSR shell plus hand-written
//! Canvas 2D / WebGL visualisations. Pure modules compile on the host so
//! `cargo test -p loimi-webui` exercises routing, formatting, wire models,
//! write policy and chart geometry without a browser.
#![allow(clippy::let_unit_value)]
#![allow(dead_code)]

#[allow(dead_code)]
mod catalog;
#[allow(dead_code)]
mod evidence;
mod fmt;
#[allow(dead_code)]
mod models;
mod router;
#[allow(dead_code)]
mod view_meta;
mod viz;
#[allow(dead_code)]
mod write_policy;

#[cfg(all(target_arch = "wasm32", not(test)))]
mod api;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod components;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod icons;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod state;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod theme;
#[cfg(all(target_arch = "wasm32", not(test)))]
mod views;

#[cfg(all(target_arch = "wasm32", not(test)))]
fn main() {
    state::mount();
}

#[cfg(not(all(target_arch = "wasm32", not(test))))]
fn main() {}
