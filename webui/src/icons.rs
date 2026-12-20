//! Inline SVG icons (stroke, currentColor). One function, a fixed name set; an
//! unknown name falls back to `info` so a typo never breaks a page.
use leptos::*;

pub const NAMES: &[&str] = &[
    "overview",
    "network",
    "dns",
    "routing",
    "egress",
    "http",
    "traffic",
    "trust",
    "runtime",
    "observability",
    "integrations",
    "system",
    "search",
    "refresh",
    "close",
    "menu",
    "chevron-down",
    "chevron-right",
    "external",
    "play",
    "pause",
    "copy",
    "check",
    "warning",
    "info",
    "lock",
    "logout",
    "theme",
    "shield",
    "activity",
    "clock",
    "layers",
    "box",
    "globe",
    "route",
    "share",
    "filter",
    "more",
    "plus",
    "minus",
    "arrow-up",
    "arrow-down",
];

fn path_for(name: &str) -> &'static str {
    match name {
        "overview" => "M3 12h4l2-7 4 14 2-7h4",
        "network" => "M4 6h16M4 12h16M4 18h16M8 4v4M16 10v4M8 16v4",
        "dns" => {
            "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 0c3 3 3 15 0 18m0-18c-3 3-3 15 0 18M3 12h18"
        }
        "routing" => "M4 18h6a4 4 0 0 0 4-4V8a2 2 0 0 1 2-2h4M17 3l3 3-3 3",
        "egress" => "M5 12h14M13 6l6 6-6 6",
        "http" => "M4 6h16v12H4zM4 10h16M8 14h3",
        "traffic" => "M3 17l5-6 4 3 5-8 4 5",
        "trust" => "M12 3l7 3v6c0 4-3 7-7 9-4-2-7-5-7-9V6z",
        "runtime" => "M9 3h6v4h4v6h-4v4H9v-4H5V7h4z",
        "observability" => "M4 19V9m5 10V5m5 14v-7m5 7V3",
        "integrations" => "M8 4v5H4v6h4v5h8v-5h4V9h-4V4z",
        "system" => {
            "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm0-5v2m0 14v2M3 12h2m14 0h2M5.6 5.6l1.4 1.4m10 10 1.4 1.4M18.4 5.6 17 7m-10 10-1.4 1.4"
        }
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zm5 12 5 5",
        "refresh" => "M20 11a8 8 0 0 0-14-4L4 9m0-5v5h5M4 13a8 8 0 0 0 14 4l2-2m0 5v-5h-5",
        "close" => "M6 6l12 12M18 6 6 18",
        "menu" => "M4 7h16M4 12h16M4 17h16",
        "chevron-down" => "M6 9l6 6 6-6",
        "chevron-right" => "M9 6l6 6-6 6",
        "external" => "M14 4h6v6M20 4l-9 9M10 5H5v14h14v-5",
        "play" => "M7 5l12 7-12 7z",
        "pause" => "M8 5v14M16 5v14",
        "copy" => "M9 9h11v11H9zM4 15V4h11",
        "check" => "M5 13l4 4L19 7",
        "warning" => "M12 4l9 16H3zM12 10v4m0 3v.5",
        "info" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 8v5m0-8v.5",
        "lock" => "M6 11h12v9H6zM9 11V8a3 3 0 0 1 6 0v3",
        "logout" => "M10 5H5v14h5M14 8l4 4-4 4M18 12H9",
        "theme" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 0v18",
        "shield" => "M12 3l7 3v6c0 4-3 7-7 9-4-2-7-5-7-9V6zM9 12l2 2 4-4",
        "activity" => "M3 12h4l3-8 4 16 3-8h4",
        "clock" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 4v5l3 2",
        "layers" => "M12 3l9 5-9 5-9-5zM3 13l9 5 9-5M3 17l9 5 9-5",
        "box" => "M3 7l9-4 9 4v10l-9 4-9-4zM3 7l9 4 9-4M12 11v10",
        "globe" => {
            "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c3 3 3 15 0 18m0-18c-3 3-3 15 0 18"
        }
        "route" => {
            "M6 19a2 2 0 1 0 0-4 2 2 0 0 0 0 4zm12-10a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM8 17h5a4 4 0 0 0 4-4V7"
        }
        "share" => "M12 3v12M7 8l5-5 5 5M5 14v6h14v-6",
        "filter" => "M3 5h18l-7 8v6l-4-2v-4z",
        "more" => "M5 12h.01M12 12h.01M19 12h.01",
        "plus" => "M12 5v14M5 12h14",
        "minus" => "M5 12h14",
        "arrow-up" => "M12 19V5M6 11l6-6 6 6",
        "arrow-down" => "M12 5v14M6 13l6 6 6-6",
        _ => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 8v5m0-8v.5",
    }
}

/// Render one icon at the given pixel size. Decorative by default: the
/// surrounding control carries the accessible name.
pub fn icon(name: &'static str, size: u32) -> impl IntoView {
    let path = path_for(name);
    view! {
        <svg width=size height=size viewBox="0 0 24 24" fill="none" stroke="currentColor"
             stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
            <path d=path/>
        </svg>
    }
}

/// The Loimi mark (a stacked route glyph).
pub fn brand_mark() -> impl IntoView {
    view! {
        <svg class="brand-mark" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"
             stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
            <path d="M4 7h5l3 5h8M4 17h5l3-5"/>
            <circle cx="17" cy="12" r="2"/>
        </svg>
    }
}
