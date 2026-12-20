//! Application state, routing glue, session lifecycle and the shell's data loads.
//!
//! One `App` context is provided to every component. It holds the route, the
//! session, the viewport width, the theme, the command palette and the toast
//! queue. Views keep their own data in local resources/signals so switching a
//! view drops the previous view's observation (nothing stale survives a route
//! change); the shell only owns what outlives a view.
use crate::api::{self, ApiFailure};
use crate::models::{AuthStatus, SessionInfo};
use crate::router::{self, Route};
use leptos::*;
use wasm_bindgen::prelude::*;

/// The signed-in operator. The session itself lives in an HttpOnly cookie the
/// page cannot read; this is only what the gateway reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub username: String,
    pub totp_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(ApiFailure),
}

impl<T> Load<T> {
    pub fn is_loading(&self) -> bool {
        matches!(self, Load::Loading)
    }
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(value) => Some(value),
            _ => None,
        }
    }
    pub fn failure(&self) -> Option<&ApiFailure> {
        match self {
            Load::Failed(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Danger,
    Info,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
}

/// The shared application context. Copy because every field is a signal handle.
#[derive(Clone, Copy)]
pub struct App {
    pub session: RwSignal<Option<Session>>,
    pub auth: RwSignal<Option<AuthStatus>>,
    pub auth_error: RwSignal<Option<ApiFailure>>,
    pub login_note: RwSignal<Option<String>>,
    pub route: RwSignal<Route>,
    pub path: RwSignal<String>,
    pub query: RwSignal<String>,
    /// Bumped whenever the session changes so views re-read the gateway.
    pub epoch: RwSignal<u32>,
    pub theme: RwSignal<Theme>,
    pub viewport: RwSignal<u32>,
    pub toast: RwSignal<Option<Toast>>,
    pub palette: RwSignal<bool>,
    /// Count of views/attention items currently flagged (rail badge).
    pub attention: RwSignal<u32>,
}

impl App {
    /// Client-side navigation to a path (optionally with a query string).
    pub fn navigate(&self, to: &str) {
        let parsed = router::parse(to);
        let target = parsed.canonical().to_string();
        let full = if parsed.query.is_empty() {
            target.clone()
        } else {
            format!("{target}{}", parsed.query)
        };
        let _ = window()
            .history()
            .ok()
            .map(|history| history.push_state_with_url(&JsValue::NULL, "", Some(&full)));
        self.path.set(target);
        self.query.set(parsed.query.clone());
        self.route.set(router::parse(&full));
    }

    /// Replace the location with the canonical path (used for redirects).
    pub fn redirect(&self, to: &str) {
        let _ = window()
            .history()
            .ok()
            .map(|history| history.replace_state_with_url(&JsValue::NULL, "", Some(to)));
        self.path.set(to.to_string());
        self.query.set(String::new());
        self.route.set(router::parse(to));
    }

    pub fn toast(&self, kind: ToastKind, text: impl Into<String>) {
        let toast = Toast {
            kind,
            text: text.into(),
        };
        self.toast.set(Some(toast));
        let signal = self.toast;
        set_timeout(
            move || signal.set(None),
            std::time::Duration::from_millis(5_000),
        );
    }

    pub fn sign_out(&self) {
        let app = *self;
        spawn_local(async move {
            match api::send_json::<crate::models::AckReply>(
                "POST",
                "/api/v1/auth/logout",
                Some(&serde_json::json!({})),
            )
            .await
            {
                Ok(_) => {}
                Err(error) if error.status == Some(401) => {}
                Err(error) => {
                    app.toast(
                        ToastKind::Danger,
                        format!("退出未完成：{}", error.summary()),
                    );
                    return;
                }
            }
            app.end_session();
            app.navigate("/login");
        });
    }

    /// Drop the local session and every shell-owned observation.
    pub fn end_session(&self) {
        self.session.set(None);
        self.auth.update(|current| {
            if let Some(current) = current {
                current.authenticated = false;
                current.username = None;
            }
        });
        self.attention.set(0);
        self.epoch.update(|value| *value += 1);
    }

    /// The current path with query, for links that need it.
    pub fn href(&self, path: &str) -> String {
        path.to_string()
    }
}

pub fn window() -> web_sys::Window {
    web_sys::window().expect("browser window")
}

pub fn current_viewport() -> u32 {
    window()
        .inner_width()
        .ok()
        .and_then(|width| width.as_f64())
        .map(|width| width as u32)
        .unwrap_or(1440)
}

/// Mount the application: read the location, install the popstate listener and
/// the 401 hook, then render the shell.
pub fn mount() {
    console_error_panic_hook::set_once();
    let initial = format!(
        "{}{}",
        window()
            .location()
            .pathname()
            .unwrap_or_else(|_| "/".into()),
        window().location().search().unwrap_or_default()
    );
    let parsed = router::parse(&initial);
    let app = App {
        session: RwSignal::new(None),
        auth: RwSignal::new(None),
        auth_error: RwSignal::new(None),
        login_note: RwSignal::new(None),
        route: RwSignal::new(parsed.clone()),
        path: RwSignal::new(parsed.path.clone()),
        query: RwSignal::new(parsed.query.clone()),
        epoch: RwSignal::new(0),
        theme: RwSignal::new(crate::theme::read_theme()),
        viewport: RwSignal::new(current_viewport()),
        toast: RwSignal::new(None),
        palette: RwSignal::new(false),
        attention: RwSignal::new(0),
    };
    provide_context(app);
    crate::theme::apply_theme(app.theme.get_untracked());
    crate::api::on_unauthorized(move || {
        if app.session.get_untracked().is_some() {
            app.login_note
                .set(Some("会话已失效或已过期，请重新登录。".into()));
            app.end_session();
            app.navigate("/login");
        }
    });
    // Back/forward drives the same route state as a click.
    let pop = Closure::<dyn Fn(web_sys::Event)>::new(move |_| {
        let location = format!(
            "{}{}",
            window()
                .location()
                .pathname()
                .unwrap_or_else(|_| "/".into()),
            window().location().search().unwrap_or_default()
        );
        let parsed = router::parse(&location);
        app.path.set(parsed.path.clone());
        app.query.set(parsed.query.clone());
        app.route.set(parsed);
    });
    let _ = window().add_event_listener_with_callback("popstate", pop.as_ref().unchecked_ref());
    pop.forget();
    // Viewport width drives the <1024 read-only zone and chart resize.
    let resize = Closure::<dyn Fn(web_sys::Event)>::new(move |_| {
        app.viewport.set(current_viewport());
    });
    let _ = window().add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref());
    resize.forget();
    // First answer: who is signed in, and whether the gateway still needs its
    // admin account created. No data view fetches anything before this.
    spawn_local(async move {
        match api::get::<AuthStatus>("/api/v1/auth/status").await {
            Ok(status) => {
                if status.authenticated {
                    match api::get::<SessionInfo>("/api/v1/auth/session").await {
                        Ok(info) => {
                            app.session.set(Some(Session {
                                username: info.username.clone(),
                                totp_enabled: info.totp_enabled,
                            }));
                            let mut ready = status;
                            ready.authenticated = true;
                            ready.username = Some(info.username);
                            app.auth.set(Some(ready));
                        }
                        Err(_) => app.auth.set(Some(status)),
                    }
                } else {
                    app.auth.set(Some(status));
                }
            }
            Err(error) => app.auth_error.set(Some(error)),
        }
        app.epoch.update(|value| *value += 1);
    });
    mount_to_body(move || view! { <crate::components::shell::AppShell/> });
}

/// Resolve a link click: same-origin paths navigate client-side, anything else
/// is left to the browser.
pub fn on_link(app: App, event: &web_sys::MouseEvent, to: &str) {
    if event.meta_key()
        || event.ctrl_key()
        || event.shift_key()
        || event.alt_key()
        || event.button() != 0
    {
        return;
    }
    event.prevent_default();
    app.navigate(to);
}

/// The shell-level status: what the app bar's pulse strip reports. It reads the
/// three cheap endpoints on the current epoch and keeps the last answer; a
/// failed read is an unknown pulse, never a green one.
#[derive(Clone, Debug, PartialEq)]
pub struct Pulse {
    pub gateway: &'static str,
    pub sampler: &'static str,
    pub proxy: &'static str,
    pub attention: u32,
}

pub fn load_pulse(app: App) {
    spawn_local(async move {
        let mut pulse = Pulse {
            gateway: "off",
            sampler: "off",
            proxy: "off",
            attention: 0,
        };
        match api::get::<crate::models::Status>("/api/v1/status").await {
            Ok(status) => {
                pulse.gateway = "ok";
                if let Some(components) = &status.components {
                    let bad = components.iter().any(|component| {
                        matches!(
                            component.state.as_str(),
                            "降级" | "需恢复" | "交接中" | "等待批准"
                        )
                    });
                    if bad {
                        pulse.gateway = "warn";
                        pulse.attention += 1;
                    }
                }
            }
            Err(error) if error.network => pulse.gateway = "danger",
            Err(_) => pulse.gateway = "warn",
        }
        match api::get_value("/api/v1/observability/overview").await {
            Ok(overview) => {
                let blocks = overview.get("blocks");
                let sampler = blocks.and_then(|blocks| blocks.get("sampler"));
                let persisted = sampler
                    .and_then(|sampler| sampler.get("persisted"))
                    .and_then(serde_json::Value::as_bool);
                pulse.sampler = match persisted {
                    Some(true) => "ok",
                    Some(false) => "warn",
                    None => "off",
                };
            }
            Err(_) => pulse.sampler = "off",
        }
        match api::get::<crate::models::ProxyStatus>("/api/v1/proxy/status").await {
            Ok(proxy) => {
                if !proxy.running {
                    pulse.proxy = "off";
                } else if proxy.paused {
                    pulse.proxy = "warn";
                } else {
                    pulse.proxy = "ok";
                }
                if proxy.no_alive.unwrap_or(0) > 0 {
                    pulse.proxy = "warn";
                    pulse.attention += 1;
                }
            }
            Err(_) => pulse.proxy = "off",
        }
        app.attention.set(pulse.attention);
        if let Some(existing) = use_context::<RwSignal<Pulse>>() {
            existing.set(pulse);
        }
    });
}
