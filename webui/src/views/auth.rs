//! V-01 首次引导 and V-02 登录与管理会话 (/login, /settings).
//!
//! The gate is public: /login and /bootstrap render without a session. The
//! session panel at /settings manages the operator's own sessions, password and
//! TOTP. Stable ids (#login-*, #bootstrap-*, #setup-complete-note) are part of
//! the DOM contract used by the browser gate and the real-binary scripts.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::shell::PageHeader;
use crate::models::{
    BootstrapReply, LoginReply, SessionInfo, SessionsReply, TotpConfirm, TotpSetup,
};
use crate::router::Route;
use crate::state::{App, Session, ToastKind};
use crate::view_meta;
use leptos::*;
use wasm_bindgen::JsValue;

/// Client-side advisory only; the gateway is authoritative (NFC, 15–128 chars,
/// full blocklist compare). Never blocks submission.
fn strength(username: &str, password: &str) -> (&'static str, &'static str) {
    let length = password.chars().count();
    let lower = password.to_lowercase();
    let common = [
        "password", "loimi", "123456", "qwerty", "admin", "letmein", "passw0rd",
    ];
    let username_lower = username.to_lowercase();
    if password.is_empty() {
        return ("未输入", "15–128 字符");
    }
    if length < 15 {
        return ("不足", "至少 15 字符");
    }
    if length > 128 {
        return ("过长", "最多 128 字符");
    }
    if common
        .iter()
        .any(|word| lower == *word || lower.contains(word))
        || (!username_lower.is_empty() && lower.contains(&username_lower))
    {
        return ("弱", "含常见词或用户名");
    }
    let classes = [
        password.chars().any(char::is_lowercase),
        password.chars().any(char::is_uppercase),
        password.chars().any(|ch| ch.is_ascii_digit()),
        password.chars().any(|ch| !ch.is_alphanumeric()),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if length >= 20 && classes >= 3 {
        ("强", "长度与字符种类充足")
    } else {
        ("中", "达到长度下限")
    }
}

fn login_failure_message(error: &ApiFailure, attempted_totp: bool) -> String {
    if error.network {
        return "无法连接网关：请检查网络后重试。".into();
    }
    match error.kind.as_deref() {
        Some("invalid_credentials") => {
            if attempted_totp {
                "用户名、密码或动态码不正确。".into()
            } else {
                "用户名或密码不正确。".into()
            }
        }
        Some("totp_required") => "该账号已启用 TOTP：请输入 6 位动态码，或使用恢复码。".into(),
        Some("rate_limited") => match error.retry_after {
            Some(seconds) => format!("尝试过于频繁，{seconds} 秒后重试。"),
            None => "尝试过于频繁，请稍后重试。".into(),
        },
        Some("locked") => "登录已锁定 15 分钟（连续失败 20 次），到期自动解除；也可等待或由管理员使用 loimi admin reset-password --remote --server <URL> 重置密码，或调用 POST /api/v1/admin/unlock 只解除锁定。".into(),
        Some("origin_invalid") | Some("csrf_failed") => {
            "来源校验失败（Origin/CSRF）：请通过配置的公开地址重新打开本页。".into()
        }
        Some(kind) => format!("登录未完成（kind={kind}）。"),
        None => error.summary(),
    }
}

fn bootstrap_failure_message(error: &ApiFailure) -> String {
    if error.network {
        return "无法连接网关：请检查网络后重试。".into();
    }
    match error.kind.as_deref() {
        Some("bootstrap_invalid") => "引导链接无效：token 不匹配。请使用启动日志中的链接，或执行 loimi admin reset-bootstrap --remote --server <URL>。".into(),
        Some("bootstrap_unavailable") => "管理员已创建，引导链接已失效。请直接登录；忘记密码时执行 loimi admin reset-password --remote --server <URL>。".into(),
        Some("password_too_short") => "密码过短：至少 15 个字符。".into(),
        Some("password_too_long") => "密码过长：最多 128 个字符。".into(),
        Some("password_blocklisted") => "该密码出现在已知泄露库中，请换一个未泄露的密码。".into(),
        Some("username_invalid") => "用户名无效：仅允许字母、数字、点、连字符与下划线。".into(),
        Some("origin_invalid") => "来源校验失败（Origin）：请通过配置的公开地址重新打开本页。".into(),
        Some(kind) => format!("引导未完成（kind={kind}）。"),
        None => error.summary(),
    }
}

fn recovery_note() -> &'static str {
    "远程恢复：loimi admin reset-password --remote --server <URL>（需要配置中的 management.token）；仅无管理员时：loimi admin reset-bootstrap --remote --server <URL>。"
}

/// One gate panel frame: title, state word, optional note, body.
fn gate_frame(
    view_id: &'static str,
    route: &'static str,
    state: &'static str,
    title: String,
    status: Option<View>,
    body: View,
) -> impl IntoView {
    view! {
        <div class="view auth-view" data-view-id=view_id data-view-route=route data-view-state=state>
            <div class="auth-card">
                <header class="auth-head">
                    <div class="stack tight">
                        <span class="meta">{view_id} " · " {route}</span>
                        <h1 data-page-title>{title}</h1>
                    </div>
                    {status}
                </header>
                {body}
            </div>
        </div>
    }
}

fn password_input(
    id: &'static str,
    label: &'static str,
    value: RwSignal<String>,
    autocomplete: &'static str,
    described_by: &'static str,
) -> impl IntoView {
    let visible = RwSignal::new(false);
    let toggle_id = format!("{id}-toggle");
    view! {
        <div class="field">
            <label for=id>{label}</label>
            <div class="input-row">
                <input id=id type=move || if visible.get() { "text" } else { "password" }
                    autocomplete=autocomplete prop:value=value
                    on:input=move |event| value.set(event_target_value(&event))
                    aria-describedby=described_by/>
                <button type="button" class="button ghost" id=toggle_id
                    aria-pressed=move || if visible.get() { "true" } else { "false" }
                    on:click=move |_| visible.set(!visible.get())>
                    {move || if visible.get() { "隐藏" } else { "显示" }}
                </button>
            </div>
        </div>
    }
}

/// The public gate: /login renders the sign-in panel, /bootstrap the setup panel.
pub fn gate_view(route: Route) -> impl IntoView {
    if route.path == "/bootstrap" {
        bootstrap_panel(route).into_view()
    } else {
        login_panel().into_view()
    }
}

pub fn bootstrap_view() -> impl IntoView {
    bootstrap_panel(Route {
        path: "/bootstrap".into(),
        ..Route::default()
    })
}

pub fn session_view() -> impl IntoView {
    settings_panel().into_view()
}

fn login_panel() -> impl IntoView {
    let app = expect_context::<App>();
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let totp = RwSignal::new(String::new());
    let recovery = RwSignal::new(String::new());
    let use_recovery = RwSignal::new(false);
    let totp_required = RwSignal::new(false);
    let submitting = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let live = RwSignal::new(String::new());
    let view = view_meta::view("V-02").unwrap_or(&view_meta::VIEWS[1]);

    let auth = move || app.auth.get();
    let setup_required =
        move || auth().is_some_and(|status| status.setup_required || !status.configured);
    let insecure = move || auth().is_some_and(|status| !status.tls);
    let setup_complete = move || {
        let _ = app.query.get();
        app.route.get_untracked().query_value("reason").as_deref() == Some("setup-complete")
    };

    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if submitting.get_untracked() {
            return;
        }
        error.set(None);
        let name = username.get_untracked().trim().to_string();
        let secret = password.get_untracked();
        if name.is_empty() || secret.is_empty() {
            error.set(Some("请输入用户名和密码。".into()));
            return;
        }
        let code = totp.get_untracked();
        let recovery_code = recovery.get_untracked();
        let attempted_totp = !code.is_empty() || !recovery_code.is_empty();
        submitting.set(true);
        live.set("正在登录…".into());
        spawn_local(async move {
            let request = crate::models::LoginRequest {
                username: &name,
                password: &secret,
                totp: (!code.is_empty()).then_some(code.as_str()),
                recovery_code: (!recovery_code.is_empty()).then_some(recovery_code.as_str()),
            };
            let reply: Result<LoginReply, ApiFailure> =
                api::post("/api/v1/auth/login", request).await;
            submitting.set(false);
            match reply {
                Ok(reply) => {
                    live.set(format!("登录成功：{}", reply.username));
                    let name = reply.username.clone();
                    app.session.set(Some(Session {
                        username: name.clone(),
                        totp_enabled: reply.totp_enabled.unwrap_or(false),
                    }));
                    app.auth.update(|current| {
                        if let Some(current) = current {
                            current.authenticated = true;
                            current.username = Some(name);
                        }
                    });
                    app.epoch.update(|value| *value += 1);
                    app.login_note.set(None);
                    let route = app.route.get_untracked();
                    let target = match route.query_value("next") {
                        Some(next) if next.starts_with('/') => next,
                        _ if route.path != "/login" && route.path != "/settings" => {
                            format!("{}{}", route.path, route.query)
                        }
                        _ => "/overview".into(),
                    };
                    app.navigate(&target);
                }
                Err(failure) => {
                    if failure.kind.as_deref() == Some("totp_required") {
                        totp_required.set(true);
                    }
                    let message = login_failure_message(&failure, attempted_totp);
                    live.set(message.clone());
                    error.set(Some(message));
                }
            }
        });
    };

    let signed_in = move || app.session.get().is_some();
    let status_view = view! {
        <div class="auth-status">
            {move || if signed_in() {
                view! { <StatusGlyph l1="运行中" weak=Some(true)/> }.into_view()
            } else {
                view! { <StatusGlyph l1="已停用" weak=Some(true)/> }.into_view()
            }}
            <EvidenceBadge evidence="observed"/>
        </div>
    };

    let facts = view! {
        <div class="auth-facts">
            <div class="auth-fact" data-q="identity">
                <span class="meta">"身份"</span>
                <strong>{move || app.session.get().map(|session| session.username).unwrap_or_else(|| "未登录".into())}</strong>
            </div>
            <div class="auth-fact" data-q="sessions">
                <span class="meta">"会话"</span>
                <strong>{move || if app.session.get().is_some() { "见 /settings".to_string() } else { "未登录".to_string() }}</strong>
            </div>
            <div class="auth-fact" data-q="second-factor">
                <span class="meta">"双因素"</span>
                <strong>{move || app.session.get().map(|session| if session.totp_enabled { "已启用" } else { "未启用" }).unwrap_or("未观察").to_string()}</strong>
            </div>
            <div class="auth-fact" data-q="failure">
                <span class="meta">"登录结果"</span>
                <strong>{move || error.get().unwrap_or_else(|| "无".into())}</strong>
            </div>
        </div>
    };

    let form = view! {
        <div class="auth-body">
            <form class="auth-form" on:submit=submit novalidate>
                {move || app.login_note.get().map(|note| view! {
                    <Notice tone=Tone::Warn title=Some("会话已结束".into())>{note}</Notice>
                })}
                {move || setup_complete().then(|| view! {
                    <div class="callout" id="setup-complete-note" data-tone="success" role="status">
                        <span>"管理员已创建：请用刚才设置的凭据登录。"</span>
                    </div>
                })}
                {move || setup_required().then(|| view! {
                    <div class="callout" id="setup-required-note" data-tone="warn" role="status">
                        <span>"尚未创建管理员：请打开启动日志中的引导链接（/bootstrap?t=…）。"</span>
                    </div>
                })}
                {move || insecure().then(|| view! {
                    <div class="callout" id="insecure-connection-note" data-tone="danger" role="status">
                        <span>"当前连接未加密（HTTP）：远程管理请使用 TLS 地址。"</span>
                    </div>
                })}
                <div class="field">
                    <label for="login-username">"用户名"</label>
                    <input id="login-username" type="text" autocomplete="username" autocapitalize="none" spellcheck="false"
                        prop:value=username on:input=move |event| username.set(event_target_value(&event))/>
                </div>
                {password_input("login-password", "密码", password, "current-password", "login-error")}
                <Show when=move || totp_required.get() fallback=|| view! {}>
                    <div class="field">
                        <label for="login-totp">"动态码（TOTP，6 位）"</label>
                        <input id="login-totp" type="text" inputmode="numeric" autocomplete="one-time-code" maxlength="8"
                            prop:value=totp on:input=move |event| totp.set(event_target_value(&event))/>
                        <label class="check-row">
                            <input type="checkbox" id="login-use-recovery" prop:checked=use_recovery
                                on:change=move |event| use_recovery.set(event_target_checked(&event))/>
                            <span>"使用恢复码"</span>
                        </label>
                    </div>
                    <Show when=move || use_recovery.get() fallback=|| view! {}>
                        <div class="field">
                            <label for="login-recovery">"恢复码（一次性）"</label>
                            <input id="login-recovery" type="text" autocomplete="off" spellcheck="false"
                                prop:value=recovery on:input=move |event| recovery.set(event_target_value(&event))/>
                        </div>
                    </Show>
                </Show>
                {move || error.get().map(|message| view! {
                    <p id="login-error" class="field-error" role="alert">{message}</p>
                })}
                <button class="button primary" id="login-submit" type="submit"
                    aria-busy=move || if submitting.get() { Some("true") } else { None }
                    disabled=move || submitting.get()>
                    {move || if submitting.get() { "正在登录…" } else { "登录" }}
                </button>
            </form>
            <div class="auth-side">
                {facts}
                <details class="auth-help">
                    <summary>"无法登录时的恢复路径"</summary>
                    <span class="meta">{recovery_note()}</span>
                </details>
            </div>
            <span class="sr-only" aria-live="polite">{move || live.get()}</span>
        </div>
    };
    gate_frame(
        view.id,
        view.route,
        "ready",
        view.title.to_string(),
        Some(status_view.into_view()),
        form.into_view(),
    )
}

fn bootstrap_panel(route: Route) -> impl IntoView {
    let app = expect_context::<App>();
    let initial = route.query_value("t").unwrap_or_default();
    let token = RwSignal::new(initial);
    if !token.get_untracked().is_empty() {
        // Strip the one-time token from the address bar and history immediately.
        let _ = crate::state::window()
            .history()
            .ok()
            .map(|history| history.replace_state_with_url(&JsValue::NULL, "", Some("/bootstrap")));
    }
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let confirm = RwSignal::new(String::new());
    let submitting = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let live = RwSignal::new(String::new());
    let view = view_meta::view("V-01").unwrap_or(&view_meta::VIEWS[0]);
    let strength_word = move || strength(&username.get(), &password.get());
    let available = move || app.auth.get().map(|status| status.bootstrap_available);

    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if submitting.get_untracked() {
            return;
        }
        error.set(None);
        let supplied = token.get_untracked();
        let name = username.get_untracked().trim().to_string();
        let first = password.get_untracked();
        let second = confirm.get_untracked();
        if supplied.is_empty() {
            error.set(Some(
                "缺少引导 token：请使用启动日志中的完整链接（/bootstrap?t=…）。".into(),
            ));
            return;
        }
        if name.is_empty() {
            error.set(Some("请填写用户名。".into()));
            return;
        }
        if first.chars().count() < 15 {
            error.set(Some("密码过短：至少 15 个字符。".into()));
            return;
        }
        if first != second {
            error.set(Some("两次输入的密码不一致。".into()));
            return;
        }
        submitting.set(true);
        live.set("正在创建管理员…".into());
        spawn_local(async move {
            let body = serde_json::json!({"token": supplied, "username": name, "password": first});
            let reply: Result<BootstrapReply, ApiFailure> =
                api::post("/api/v1/auth/bootstrap", body).await;
            submitting.set(false);
            match reply {
                Ok(_) => {
                    live.set("管理员已创建，请登录。".into());
                    app.login_note.set(None);
                    app.auth.update(|current| {
                        if let Some(current) = current {
                            current.configured = true;
                            current.setup_required = false;
                            current.bootstrap_available = false;
                        }
                    });
                    app.navigate("/login?reason=setup-complete");
                }
                Err(failure) => {
                    let message = bootstrap_failure_message(&failure);
                    live.set(message.clone());
                    error.set(Some(message));
                }
            }
        });
    };

    let state_text = move || match (available(), app.auth.get()) {
        (Some(false), _) => "已创建",
        (_, Some(status)) if status.configured => "已创建",
        (Some(true), _) => "等待创建",
        _ => "未观察",
    };
    let body = view! {
        <div class="auth-body">
            <form class="auth-form" on:submit=submit novalidate>
                {move || app.auth.get().filter(|status| !status.tls).map(|_| view! {
                    <div class="callout" id="bootstrap-insecure-note" data-tone="danger" role="status">
                        <span>"当前连接未加密（HTTP）：远程管理请使用 TLS 地址。"</span>
                    </div>
                })}
                {move || (available() == Some(false)).then(|| view! {
                    <div class="callout" id="bootstrap-unavailable-note" data-tone="warn" role="status">
                        <span>"引导已不可用：管理员已创建，或链接无效。请直接登录。"</span>
                    </div>
                })}
                {move || (token.get().is_empty() && available() != Some(false)).then(|| view! {
                    <div class="callout" id="bootstrap-no-token-note" data-tone="warn" role="status">
                        <span>"缺少 token：请使用启动日志中的完整引导链接（/bootstrap?t=…）。"</span>
                    </div>
                })}
                <div class="field">
                    <label for="bootstrap-username">"用户名"</label>
                    <input id="bootstrap-username" type="text" autocomplete="username" autocapitalize="none" spellcheck="false"
                        aria-describedby="bootstrap-username-help"
                        prop:value=username on:input=move |event| username.set(event_target_value(&event))/>
                    <span id="bootstrap-username-help" class="field-hint">"字母、数字、点、连字符、下划线"</span>
                </div>
                {password_input("bootstrap-password", "密码", password, "new-password", "bootstrap-strength bootstrap-error")}
                {password_input("bootstrap-password-confirm", "再次输入密码", confirm, "new-password", "bootstrap-strength bootstrap-error")}
                <div class="auth-strength" id="bootstrap-strength" role="status">
                    <span class="meta">"强度"</span>
                    <strong>{move || strength_word().0}</strong>
                    <span class="meta">{move || strength_word().1}</span>
                </div>
                {move || error.get().map(|message| view! {
                    <p id="bootstrap-error" class="field-error" role="alert">{message}</p>
                })}
                <button class="button primary" id="bootstrap-submit" type="submit"
                    aria-busy=move || if submitting.get() { Some("true") } else { None }
                    disabled=move || submitting.get()>
                    {move || if submitting.get() { "正在创建…" } else { "创建管理员" }}
                </button>
            </form>
            <div class="auth-side">
                <div class="auth-facts">
                    <div class="auth-fact" data-q="state">
                        <span class="meta">"引导状态"</span>
                        <strong>{state_text}</strong>
                    </div>
                    <div class="auth-fact" data-q="irreversible">
                        <span class="meta">"不可逆点"</span>
                        <strong>"创建后引导入口永久关闭"</strong>
                    </div>
                    <div class="auth-fact" data-q="password">
                        <span class="meta">"密码规则"</span>
                        <strong>"15–128 字符"</strong>
                    </div>
                </div>
                <details class="auth-help">
                    <summary>"恢复路径"</summary>
                    <span class="meta">{recovery_note()}</span>
                </details>
            </div>
            <span class="sr-only" aria-live="polite">{move || live.get()}</span>
        </div>
    };
    gate_frame(
        view.id,
        view.route,
        "ready",
        view.title.to_string(),
        None,
        body.into_view(),
    )
}

fn settings_panel() -> impl IntoView {
    let app = expect_context::<App>();
    let view = view_meta::view("V-02").unwrap_or(&view_meta::VIEWS[1]);
    let session = RwSignal::new(None::<Result<SessionInfo, ApiFailure>>);
    let sessions = RwSignal::new(None::<Result<SessionsReply, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let notice = RwSignal::new(None::<String>);
    let current_password = RwSignal::new(String::new());
    let new_password = RwSignal::new(String::new());
    let totp_code = RwSignal::new(String::new());
    let totp_setup = RwSignal::new(None::<TotpSetup>);
    let recovery_codes = RwSignal::new(Vec::<String>::new());
    let disable_password = RwSignal::new(String::new());
    let disable_code = RwSignal::new(String::new());

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        spawn_local(async move {
            let info = api::get::<SessionInfo>("/api/v1/auth/session").await;
            let list = api::get::<SessionsReply>("/api/v1/auth/sessions").await;
            session.set(Some(info));
            sessions.set(Some(list));
        });
    });

    let can_write = move || app.viewport.get() >= 1024;
    let readonly = move || crate::write_policy::readonly_reason(app.viewport.get());

    let refresh = Callback::new(move |_| {
        reload.update(|value| *value += 1);
    });
    let act = move |path: &'static str,
                    body: serde_json::Value,
                    success: &'static str,
                    reload_after: bool| {
        let app = app;
        notice.set(None);
        spawn_local(async move {
            match api::post_value(path, &body).await {
                Ok(_) => {
                    app.toast(ToastKind::Success, success);
                    if reload_after {
                        reload.update(|value| *value += 1);
                    }
                    app.epoch.update(|value| *value += 1);
                }
                Err(failure) => {
                    notice.set(Some(format!("{} {}", success, failure.summary())));
                }
            }
        });
    };

    let state = move || match (session.get(), sessions.get()) {
        (Some(Err(_)), _) | (_, Some(Err(_))) => "error",
        (Some(Ok(_)), Some(Ok(_))) => "ready",
        _ => "loading",
    };

    let header = view! {
        <PageHeader view=view
            evidence=Some("observed".into())
            note=Some("管理当前会话、密码与双因素；写入口在 1024px 以下禁用。".into())/>
    };

    let content = move || match (session.get(), sessions.get()) {
        (Some(Err(error)), _) | (_, Some(Err(error))) => view! {
            <ErrorState failure=error retry=Some(refresh)/>
        }
        .into_view(),
        (Some(Ok(info)), Some(Ok(list))) => {
            let info = info.clone();
            let list = list.clone();
            let current_id = list
                .sessions
                .iter()
                .find(|row| row.current)
                .map(|row| row.id.clone());
            view! {
                <div class="grid wide-first">
                    <div class="stack">
                        <section data-block="sessions" data-q="sessions" class="panel">
                            <div class="panel-head">
                                <h3>"会话"</h3>
                                <span class="badge-count">{list.sessions.len()}</span>
                                <span class="spacer"></span>
                                <Button kind=ButtonKind::Secondary on_click=Some(refresh)>"刷新"</Button>
                            </div>
                            <div class="list-row">
                                <span class="status" data-l1="运行中" data-weak="true">
                                    <span class="status-mark" aria-hidden="true"></span>
                                    <span class="status-word">{info.username.clone()}</span>
                                </span>
                                <span class="grow"></span>
                                <span class="meta">"当前会话"</span>
                                {info.expires_at.clone().map(|expires| view! { <RelativeTime at=expires/> })}
                            </div>
                            {list.sessions.iter().map(|row| {
                                let id = row.id.clone();
                                let is_current = Some(&row.id) == current_id.as_ref();
                                view! {
                                    <div class="list-row" data-session-id=row.id.clone()>
                                        <span class="mono">{crate::fmt::short_id(&row.id, 12)}</span>
                                        {is_current.then(|| view! { <Chip tone=Tone::Success>"当前"</Chip> })}
                                        <span class="grow"></span>
                                        <span class="meta">"最近 " <RelativeTime at=row.last_seen_at.clone()/></span>
                                        {(!is_current).then(|| {
                                            let id = id.clone();
                                            view! {
                                                <Button kind=ButtonKind::Ghost disabled=!can_write()
                                                    on_click=Some(Callback::new(move |_| {
                                                        act("/api/v1/auth/sessions/revoke", serde_json::json!({"id": id}), "已撤销会话", true);
                                                    }))>"撤销"</Button>
                                            }
                                        })}
                                    </div>
                                }
                            }).collect_view()}
                            <div class="row wrap">
                                <Button kind=ButtonKind::Secondary disabled=!can_write()
                                    on_click=Some(Callback::new(move |_| {
                                        act("/api/v1/auth/sessions/revoke", serde_json::json!({"all": true}), "已撤销其他会话", true);
                                    }))>"撤销其他会话"</Button>
                                {(!can_write()).then(|| view! { <span class="meta" data-readonly-reason=readonly()>{readonly()}</span> })}
                            </div>
                        </section>

                        <section data-block="password" data-q="second-factor" class="panel">
                            <div class="panel-head"><h3>"密码"</h3></div>
                            <div class="grid cols-2">
                                {password_input("settings-current-password", "当前密码", current_password, "current-password", "settings-password-submit")}
                                {password_input("settings-new-password", "新密码", new_password, "new-password", "settings-password-submit")}
                            </div>
                            <div class="row wrap">
                                <Button kind=ButtonKind::Secondary disabled=!can_write()
                                    on_click=Some(Callback::new(move |_| {
                                        let body = serde_json::json!({
                                            "current_password": current_password.get_untracked(),
                                            "new_password": new_password.get_untracked(),
                                        });
                                        act("/api/v1/auth/password", body, "密码已更新", false);
                                    }))>"更新密码"</Button>
                                {(!can_write()).then(|| view! { <span class="meta" data-readonly-reason=readonly()>{readonly()}</span> })}
                            </div>
                        </section>

                        <section data-block="totp" class="panel">
                            <div class="panel-head">
                                <h3>"双因素"</h3>
                                <span class="grow"></span>
                                <StatusGlyph l1=if info.totp_enabled { "运行中" } else { "已停用" }.to_string() weak=Some(true)/>
                            </div>
                            {if info.totp_enabled {
                                view! {
                                    <div class="grid cols-2">
                                        {password_input("settings-totp-password", "当前密码", disable_password, "current-password", "settings-totp-disable")}
                                        <div class="field">
                                            <label for="settings-totp-code">"动态码（6 位）"</label>
                                            <input id="settings-totp-code" type="text" inputmode="numeric" autocomplete="one-time-code"
                                                prop:value=disable_code on:input=move |event| disable_code.set(event_target_value(&event))/>
                                        </div>
                                    </div>
                                    <div class="row wrap">
                                        <Button kind=ButtonKind::Secondary disabled=!can_write()
                                            on_click=Some(Callback::new(move |_| {
                                                let body = serde_json::json!({
                                                    "password": disable_password.get_untracked(),
                                                    "code": disable_code.get_untracked(),
                                                });
                                                act("/api/v1/auth/totp/disable", body, "已停用双因素", true);
                                            }))>"停用双因素"</Button>
                                        {(!can_write()).then(|| view! { <span class="meta" data-readonly-reason=readonly()>{readonly()}</span> })}
                                    </div>
                                }.into_view()
                            } else {
                                view! {
                                    {move || totp_setup.get().map(|setup| view! {
                                        <div class="stack">
                                            <div class="callout" data-tone="info">
                                                <div class="stack tight">
                                                    <span class="meta">"密钥（手动录入）"</span>
                                                    <code class="break">{setup.secret.clone()}</code>
                                                    <span class="meta">"otpauth URI"</span>
                                                    <code class="break">{setup.otpauth_uri.clone()}</code>
                                                </div>
                                            </div>
                                            <div class="field">
                                                <label for="settings-totp-confirm-code">"动态码（6 位）"</label>
                                                <input id="settings-totp-confirm-code" type="text" inputmode="numeric" autocomplete="one-time-code"
                                                    prop:value=totp_code on:input=move |event| totp_code.set(event_target_value(&event))/>
                                            </div>
                                            <div class="row wrap">
                                                <Button kind=ButtonKind::Secondary disabled=!can_write()
                                                    on_click=Some(Callback::new(move |_| {
                                                        let code = totp_code.get_untracked();
                                                        notice.set(None);
                                                        spawn_local(async move {
                                                            match api::post::<TotpConfirm>("/api/v1/auth/totp/confirm", serde_json::json!({"code": code})).await {
                                                                Ok(reply) => {
                                                                    recovery_codes.set(reply.recovery_codes);
                                                                    totp_setup.set(None);
                                                                    reload.update(|value| *value += 1);
                                                                    app.epoch.update(|value| *value += 1);
                                                                }
                                                                Err(failure) => notice.set(Some(format!("确认失败：{}", failure.summary()))),
                                                            }
                                                        });
                                                    }))>"确认启用"</Button>
                                            </div>
                                        </div>
                                    })}
                                    {move || (!recovery_codes.get().is_empty()).then(|| view! {
                                        <div class="stack">
                                            <span class="meta">"恢复码（仅显示一次）"</span>
                                            <ul class="recovery-codes">
                                                {recovery_codes.get().into_iter().map(|code| view! { <li>{code}</li> }).collect_view()}
                                            </ul>
                                        </div>
                                    })}
                                    <div class="row wrap">
                                        <Button kind=ButtonKind::Secondary disabled=!can_write()
                                            on_click=Some(Callback::new(move |_| {
                                                notice.set(None);
                                                spawn_local(async move {
                                                    match api::post_value("/api/v1/auth/totp/setup", &serde_json::json!({})).await {
                                                        Ok(value) => match serde_json::from_value::<TotpSetup>(value) {
                                                            Ok(setup) => totp_setup.set(Some(setup)),
                                                            Err(error) => notice.set(Some(format!("无法解析 TOTP 设置：{error}"))),
                                                        },
                                                        Err(failure) => notice.set(Some(format!("无法开始 TOTP 设置：{}", failure.summary()))),
                                                    }
                                                });
                                            }))>"开始设置双因素"</Button>
                                        {(!can_write()).then(|| view! { <span class="meta" data-readonly-reason=readonly()>{readonly()}</span> })}
                                    </div>
                                }.into_view()
                            }}
                        </section>
                    </div>
                    <div class="stack">
                        <section data-block="identity" data-q="identity" class="panel">
                            <div class="panel-head"><h3>"身份"</h3></div>
                            <KeyValue rows=vec![
                                ("用户名", info.username.clone()),
                                ("会话数", info.sessions_count.to_string()),
                                ("双因素", if info.totp_enabled { "已启用".into() } else { "未启用".into() }),
                                ("当前会话到期", info.expires_at.clone().unwrap_or_default()),
                            ]/>
                        </section>
                        <section data-block="failure" data-q="failure" class="panel">
                            <div class="panel-head"><h3>"最近操作"</h3></div>
                            {move || match notice.get() {
                                Some(message) => view! { <Notice tone=Tone::Danger>{message}</Notice> }.into_view(),
                                None => view! { <span class="empty-inline">"无失败"</span> }.into_view(),
                            }}
                        </section>
                        <section data-block="session-actions" class="panel">
                            <div class="panel-head"><h3>"会话"</h3></div>
                            <div class="row wrap">
                                <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| app.sign_out()))>"退出登录"</Button>
                                <a class="button ghost" href="/overview" on:click=move |event| {
                                    event.prevent_default();
                                    app.navigate("/overview");
                                }>"返回总览"</a>
                            </div>
                        </section>
                    </div>
                </div>
            }.into_view()
        }
        _ => view! { <Loading label="正在读取会话"/> }.into_view(),
    };

    view! {
        <div class="view auth-settings" data-view-id=view.id data-view-route=view.route data-view-state=state>
            <div class="content auth-settings-content">
                {header}
                {content}
            </div>
        </div>
    }
}
