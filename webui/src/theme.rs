//! Theme preference: read once before first paint (inline script in index.html)
//! and kept in sync from the app bar's radiogroup.
use crate::state::{Theme, window};
use wasm_bindgen::JsCast;

pub fn read_theme() -> Theme {
    let value = window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| storage.get_item("loimi.theme").ok().flatten());
    match value.as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        _ => Theme::System,
    }
}

pub fn apply_theme(theme: Theme) {
    let root = window()
        .document()
        .and_then(|document| document.document_element());
    if let Some(root) = root {
        let value = match theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        };
        let _ = root.set_attribute("data-theme", value);
        let dark = matches!(theme, Theme::Dark)
            || (matches!(theme, Theme::System)
                && window()
                    .match_media("(prefers-color-scheme: light)")
                    .ok()
                    .flatten()
                    .map(|query| !query.matches())
                    .unwrap_or(true));
        let scheme = match theme {
            Theme::System => {
                if dark {
                    "dark"
                } else {
                    "light"
                }
            }
            Theme::Light => "light",
            Theme::Dark => "dark",
        };
        let style = root
            .dyn_ref::<web_sys::HtmlElement>()
            .map(|element| element.style());
        if let Some(style) = style {
            let _ = style.set_property("color-scheme", scheme);
        }
    }
}

pub fn store_theme(theme: Theme) {
    let value = match theme {
        Theme::System => "system",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item("loimi.theme", value);
    }
}

pub fn theme_id(theme: Theme) -> &'static str {
    match theme {
        Theme::System => "theme-system",
        Theme::Light => "theme-light",
        Theme::Dark => "theme-dark",
    }
}
