//! The application shell: app bar, domain rail, tabs, page header, command
//! palette, toast host and the view dispatcher.
use crate::components::primitives::*;
use crate::router::Route;
use crate::state::{App, Load, Pulse, Theme, on_link};
use crate::view_meta::{self, DomainMeta, ViewMeta};
use leptos::*;
use wasm_bindgen::JsCast;

#[component]
pub fn AppShell() -> impl IntoView {
    let app = expect_context::<App>();
    let pulse = RwSignal::new(Pulse {
        gateway: "off",
        sampler: "off",
        proxy: "off",
        attention: 0,
    });
    provide_context(pulse);
    // Load the shell pulse on each session epoch, and only when signed in.
    create_effect(move |_| {
        let _ = app.epoch.get();
        let signed_in = app.session.get().is_some();
        let auth_loaded = app.auth.get().is_some();
        if signed_in && auth_loaded {
            crate::state::load_pulse(app);
        }
    });
    // Keep the document title in sync with the route.
    create_effect(move |_| {
        let title = app.route.get().title();
        if let Some(document) = crate::state::window().document() {
            document.set_title(&format!("{title} · loimi"));
        }
    });
    // Redirect routes (/, /network, ...) to their canonical view.
    create_effect(move |_| {
        let route = app.route.get();
        if let Some(target) = route.redirect.clone() {
            app.redirect(&target);
        }
    });
    // Global shortcuts: Ctrl/Cmd+K opens the palette, Escape closes it.
    let keydown = window_event_listener(leptos::ev::keydown, move |event| {
        let key = event.key();
        if (event.ctrl_key() || event.meta_key()) && key.eq_ignore_ascii_case("k") {
            event.prevent_default();
            app.palette.update(|open| *open = !*open);
        } else if key == "Escape" && app.palette.get_untracked() {
            app.palette.set(false);
        }
    });
    on_cleanup(move || keydown.remove());

    view! {
        <a class="skip-link" href="#main">"跳转到主内容"</a>
        {move || {
            let auth_loaded = app.auth.get().is_some();
            let auth_error = app.auth_error.get();
            if !auth_loaded {
                return match auth_error {
                    Some(error) => view! {
                        <div class="boot-screen">
                            <div class="boot-card">
                                <h1>"无法读取认证状态"</h1>
                                <ErrorState failure=error retry=Some(Callback::new(move |_| {
                                    app.auth_error.set(None);
                                    let app = app;
                                    spawn_local(async move {
                                        match crate::api::get::<crate::models::AuthStatus>("/api/v1/auth/status").await {
                                            Ok(status) => app.auth.set(Some(status)),
                                            Err(error) => app.auth_error.set(Some(error)),
                                        }
                                    });
                                }))/>
                            </div>
                        </div>
                    }.into_view(),
                    None => view! {
                        <div class="boot-screen">
                            <div class="boot-card">
                                {crate::icons::brand_mark()}
                                <h1>"loimi"</h1>
                                <span class="secondary">"正在检查会话…"</span>
                                <span class="spinner" aria-hidden="true"></span>
                            </div>
                        </div>
                    }.into_view(),
                };
            }
            let route = app.route.get();
            let signed_in = app.session.get().is_some();
            let gate_route = matches!(route.view.map(|view| view.id), Some("V-01" | "V-02"));
            if !signed_in {
                return view! {
                    <div class="gate-shell">
                        <GateHeader/>
                        <main id="main" tabindex="-1">
                            {crate::views::auth::gate_view(route)}
                        </main>
                        <ToastHost/>
                    </div>
                }.into_view();
            }
            if gate_route {
                // A signed-in operator visiting /login or /bootstrap: the session
                // view is still reachable at /settings; /login redirects to overview.
                return view! {
                    <div class="gate-shell">
                        <GateHeader/>
                        <main id="main" tabindex="-1">
                            {if route.view.map(|view| view.id) == Some("V-02") {
                                crate::views::auth::session_view().into_view()
                            } else {
                                view! { <SessionRedirect/> }.into_view()
                            }}
                        </main>
                        <ToastHost/>
                    </div>
                }.into_view();
            }
            view! {
                <div class="app">
                    <AppBar/>
                    <Rail/>
                    <div class="main-column">
                        <main id="main" tabindex="-1">
                            <div class="content">
                                {view_for(&route)}
                            </div>
                        </main>
                        <footer class="app-footer">
                            <span>"loimi"</span>
                            <span class="meta">"会话 " {move || app.session.get().map(|session| session.username).unwrap_or_default()}</span>
                        </footer>
                    </div>
                </div>
                <CommandPalette/>
                <ToastHost/>
            }.into_view()
        }}
    }
}

#[component]
fn SessionRedirect() -> impl IntoView {
    let app = expect_context::<App>();
    create_effect(move |_| {
        app.redirect("/overview");
    });
    view! { <Loading label="正在跳转"/> }
}

#[component]
fn GateHeader() -> impl IntoView {
    view! {
        <header class="gate-header">
            <a class="brand" href="/overview" data-brand>
                {crate::icons::brand_mark()}
                <span>"loimi"</span>
            </a>
            <span class="appbar-spacer"></span>
            <ThemeControl/>
        </header>
    }
}

#[component]
fn AppBar() -> impl IntoView {
    let app = expect_context::<App>();
    let pulse = expect_context::<RwSignal<Pulse>>();
    let attention = move || pulse.get().attention;
    let has_attention = move || pulse.get().attention > 0;
    view! {
        <header data-appbar>
            <button type="button" class="icon-button" id="nav-toggle" aria-label="切换导航"
                on:click=move |_| {
                    if let Some(document) = crate::state::window().document()
                        && let Some(body) = document.body() {
                            let _ = body.class_list().toggle("rail-open");
                        }
                }>
                {crate::icons::icon("menu", 18)}
            </button>
            <a href="/overview" data-brand on:click=move |event| { on_link(app, &event, "/overview") }>
                {crate::icons::brand_mark()}
                <span>"loimi"</span>
            </a>
            <span class="appbar-title">{move || app.route.get().title()}</span>
            <span class="appbar-spacer"></span>
            <div class="appbar-group">
                <button type="button" id="command-palette-open" aria-label="打开命令面板"
                    on:click=move |_| app.palette.set(true)>
                    {crate::icons::icon("search", 14)}
                    <span>"跳转…"</span>
                    <kbd>"Ctrl K"</kbd>
                </button>
            </div>
            <div class="appbar-group" data-pulse>
                <span class="pulse-dot" data-pulse="gateway" data-state=move || pulse.get().gateway title="网关状态"></span>
                <span class="pulse-label">"网关"</span>
                <span class="pulse-dot" data-pulse="sampler" data-state=move || pulse.get().sampler title="采样器状态"></span>
                <span class="pulse-label">"采样"</span>
                <span class="pulse-dot" data-pulse="proxy" data-state=move || pulse.get().proxy title="代理状态"></span>
                <span class="pulse-label">"代理"</span>
                <Show when=has_attention fallback=|| view! {}>
                    <a href="/overview" class="pulse-attention" title="有需要处置的事项"
                       on:click=move |event| { on_link(app, &event, "/overview") }>
                        {crate::icons::icon("warning", 14)}
                        <span>{move || attention()}</span>
                    </a>
                </Show>
            </div>
            <ThemeControl/>
            <span class="appbar-user">{move || app.session.get().map(|session| session.username).unwrap_or_default()}</span>
            <a href="/settings" class="button ghost" id="user-menu"
               on:click=move |event| { on_link(app, &event, "/settings") }>"会话"</a>
            <button type="button" class="button ghost" id="sign-out" on:click=move |_| app.sign_out()>"退出"</button>
        </header>
    }
}

#[component]
fn Rail() -> impl IntoView {
    let app = expect_context::<App>();
    let pulse = expect_context::<RwSignal<Pulse>>();
    let current_domain = move || app.route.get().domain();
    view! {
        <nav data-rail aria-label="管理导航">
            {view_meta::DOMAINS.iter().filter(|domain| domain.rail).map(|domain| {
                let key = domain.key;
                let href = domain.route;
                let current = move || current_domain() == Some(key);
                view! {
                    <a href=href data-domain=key aria-current=move || current().then_some("page")
                       title=domain.title
                       on:click=move |event| { on_link(app, &event, href) }>
                        {crate::icons::icon(domain.icon, 18)}
                        <span class="rail-label">{domain.title}</span>
                        {move || (key == "overview" && pulse.get().attention > 0).then(|| view! {
                            <span data-attention-count>{move || pulse.get().attention}</span>
                        })}
                    </a>
                }
            }).collect_view()}
            <div class="rail-footer">
                <span>"v" {env!("CARGO_PKG_VERSION")}</span>
            </div>
        </nav>
    }
}

#[component]
fn ThemeControl() -> impl IntoView {
    let app = expect_context::<App>();
    let choose = move |theme: Theme| {
        app.theme.set(theme);
        crate::theme::apply_theme(theme);
        crate::theme::store_theme(theme);
    };
    let key = move |event: web_sys::KeyboardEvent| {
        let order = [Theme::System, Theme::Light, Theme::Dark];
        let current = order
            .iter()
            .position(|theme| *theme == app.theme.get())
            .unwrap_or(0);
        let next = match event.key().as_str() {
            "ArrowRight" | "ArrowDown" => Some((current + 1) % 3),
            "ArrowLeft" | "ArrowUp" => Some((current + 2) % 3),
            _ => None,
        };
        if let Some(next) = next {
            event.prevent_default();
            choose(order[next]);
            if let Some(document) = crate::state::window().document()
                && let Some(element) =
                    document.get_element_by_id(crate::theme::theme_id(order[next]))
                && let Some(element) = element.dyn_ref::<web_sys::HtmlElement>()
            {
                let _ = element.focus();
            }
        }
    };
    view! {
        <div class="theme-control" role="radiogroup" aria-label="主题" on:keydown=key>
            {[Theme::System, Theme::Light, Theme::Dark].into_iter().map(|theme| {
                let id = crate::theme::theme_id(theme);
                let label = match theme {
                    Theme::System => "跟随系统",
                    Theme::Light => "浅色",
                    Theme::Dark => "深色",
                };
                let icon_name = match theme {
                    Theme::System => "theme",
                    Theme::Light => "info",
                    Theme::Dark => "clock",
                };
                view! {
                    <button type="button" id=id role="radio" aria-label=label title=label
                        aria-checked=move || if app.theme.get() == theme { "true" } else { "false" }
                        tabindex=move || if app.theme.get() == theme { "0" } else { "-1" }
                        on:click=move |_| choose(theme)>
                        {crate::icons::icon(icon_name, 14)}
                    </button>
                }
            }).collect_view()}
        </div>
    }
}

/// The page header: title, view id, status/evidence/freshness slot, actions and
/// at most one sentence of note. Every view renders exactly one.
#[component]
pub fn PageHeader(
    view: &'static ViewMeta,
    #[prop(optional_no_strip)] status: Option<ViewFn>,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] freshness: Option<(String, bool)>,
    #[prop(optional_no_strip)] note: Option<String>,
    #[prop(optional_no_strip)] actions: Option<Children>,
) -> impl IntoView {
    let domain = view_meta::domain(view.domain);
    let gap = view.kind == "gap";
    view! {
        <nav data-breadcrumb aria-label="面包屑">
            <a href="/overview" on:click=move |event| { on_link(expect_context::<App>(), &event, "/overview") }>"总览"</a>
            {domain.filter(|domain| domain.key != "overview").map(|domain| view! {
                <span aria-hidden="true">"/"</span>
                <a href=domain.route>{domain.title}</a>
            })}
            <span aria-hidden="true">"/"</span>
            <span>{view.title}</span>
        </nav>
        {domain.filter(|domain| domain.key != "overview" && view.kind != "gap").map(|domain| {
            let domain_key = domain.key;
            let tabs: Vec<&'static ViewMeta> = view_meta::VIEWS.iter()
                .filter(|candidate| candidate.domain == domain_key)
                .collect();
            (tabs.len() > 1).then(|| view! {
                <nav data-tabs aria-label=format!("{} 视图", domain.title)>
                    {tabs.into_iter().map(|tab| {
                        let active = tab.id == view.id;
                        view! {
                            <a href=tab.route data-tab-route=tab.route aria-current=if active { Some("page") } else { None }
                               on:click=move |event| { on_link(expect_context::<App>(), &event, tab.route) }>
                                <span class="tab-kind" data-kind=tab.kind aria-hidden="true"></span>
                                {tab.title}
                            </a>
                        }
                    }).collect_view()}
                </nav>
            })
        })}
        <div class="page-header">
            <div class="page-header-main">
                <h1 data-page-title>
                    {view.title}
                    <span class="view-id">{view.id}</span>
                </h1>
                <div class="page-header-meta">
                    {status.map(|status| view! { <span data-page-status>{status.run()}</span> })}
                    {evidence.map(|evidence| view! { <EvidenceBadge evidence=evidence/> })}
                    {freshness.map(|(at, stale)| view! { <Freshness captured_at=at stale=stale/> })}
                    {gap.then(|| view! { <StatusGlyph l1="设计未实现" weak=Some(true)/> })}
                </div>
                {note.map(|note| view! { <p data-page-note>{note}</p> })}
            </div>
            <div class="page-header-actions">
                {actions.map(|actions| actions())}
            </div>
        </div>
    }
}

/// Dispatch the current route to its view. Unknown paths render a named
/// not-found page; standalone routes are not views.
fn view_for(route: &Route) -> View {
    if route.not_found {
        return view! {
            <div class="stack">
                <h1 data-page-title>"未找到"</h1>
                <div class="stack">
                    <span class="secondary">"没有这个页面。"</span>
                    <nav class="row wrap" aria-label="可用入口">
                        {view_meta::DOMAINS.iter().filter(|domain| domain.rail).map(|domain| view! {
                            <a class="button secondary" href=domain.route
                               on:click=move |event| { on_link(expect_context::<App>(), &event, domain.route) }>
                                {domain.title}
                            </a>
                        }).collect_view()}
                    </nav>
                </div>
            </div>
        }.into_view();
    }
    if route.path == "/maintenance" {
        return crate::views::system::maintenance_view().into_view();
    }
    let Some(view) = route.view else {
        return view! { <Loading/> }.into_view();
    };
    let param = route.param.clone();
    crate::views::render(view, param, route.clone())
}

/// Command palette: jump to any view, domain or capability. Type to filter; Enter
/// opens the first result; arrow keys move the active row.
#[component]
fn CommandPalette() -> impl IntoView {
    let app = expect_context::<App>();
    let query = RwSignal::new(String::new());
    let active = RwSignal::new(0usize);
    let input = NodeRef::<leptos::html::Input>::new();
    create_effect(move |_| {
        if app.palette.get() {
            query.set(String::new());
            active.set(0);
            if let Some(input) = input.get() {
                let _ = input.focus();
            }
        }
    });
    let results = move || {
        let needle = query.get().trim().to_lowercase();
        let mut rows: Vec<(String, String, String, &'static str)> = Vec::new();
        for view in view_meta::VIEWS {
            let haystack = format!("{} {} {}", view.title, view.id, view.route).to_lowercase();
            if needle.is_empty() || haystack.contains(&needle) {
                rows.push((
                    view.title.to_string(),
                    view.route.to_string(),
                    view.id.to_string(),
                    "视图",
                ));
            }
        }
        for capability in crate::catalog::CAPABILITIES {
            let haystack = format!(
                "{} {} {}",
                capability.name, capability.id, capability.coverage
            )
            .to_lowercase();
            if !needle.is_empty() && haystack.contains(&needle) {
                rows.push((
                    capability.name.to_string(),
                    format!("/runtime/capabilities/{}", capability.id),
                    capability.id.to_string(),
                    "能力",
                ));
            }
        }
        rows.truncate(14);
        rows
    };
    let choose = move |target: String| {
        app.palette.set(false);
        app.navigate(&target);
    };
    view! {
        <Show when=move || app.palette.get() fallback=|| view! {}>
            <div class="palette-layer" on:click=move |_| app.palette.set(false)>
                <div class="palette" data-palette role="dialog" aria-modal="true" aria-label="命令面板"
                     on:click=|event| event.stop_propagation()>
                    <div class="palette-input-row">
                        {crate::icons::icon("search", 16)}
                        <input id="palette-input" type="text" placeholder="跳转到视图、能力或操作…" autocomplete="off"
                            node_ref=input
                            prop:value=move || query.get()
                            on:input=move |event| { query.set(event_target_value(&event)); active.set(0); }
                            on:keydown=move |event: web_sys::KeyboardEvent| {
                                let rows = results();
                                match event.key().as_str() {
                                    "ArrowDown" => { event.prevent_default(); active.update(|index| *index = (*index + 1).min(rows.len().saturating_sub(1))); }
                                    "ArrowUp" => { event.prevent_default(); active.update(|index| *index = index.saturating_sub(1)); }
                                    "Enter" => {
                                        event.prevent_default();
                                        if let Some((_, target, _, _)) = rows.get(active.get()) {
                                            choose(target.clone());
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        />
                        <kbd>"Esc"</kbd>
                    </div>
                    <ul class="palette-results" role="listbox" aria-label="跳转结果">
                        {move || results().into_iter().enumerate().map(|(index, (title, target, id, kind))| {
                            let target_click = target.clone();
                            view! {
                                <li>
                                    <button type="button" data-palette-result role="option"
                                        aria-selected=move || if active.get() == index { "true" } else { "false" }
                                        class:active=move || active.get() == index
                                        on:click=move |_| choose(target_click.clone())>
                                        <span class="palette-kind">{kind}</span>
                                        <span class="grow">{title}</span>
                                        <span class="meta">{id}</span>
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    <div class="palette-foot meta">
                        <span>"↑↓ 选择 · Enter 打开 · Esc 关闭"</span>
                        <span>"共 " {view_meta::VIEWS.len()} " 个视图 · " {crate::catalog::CAPABILITIES.len()} " 个能力"</span>
                    </div>
                </div>
            </div>
        </Show>
    }
}

/// A shared helper: the domain of a view for tab bars in gap views (which skip
/// the standard tabs in the page header and draw their own domain nav).
pub fn domain_for(view: &'static ViewMeta) -> Option<&'static DomainMeta> {
    view_meta::domain(view.domain)
}

/// Render a generic loading/error wrapper for a resource load.
pub fn render_load<T: Clone + 'static>(
    load: Memo<Load<T>>,
    retry: Callback<()>,
    render: impl Fn(T) -> View + 'static,
) -> impl IntoView {
    move || match load.get() {
        Load::Idle | Load::Loading => view! { <Loading/> }.into_view(),
        Load::Failed(error) => view! { <ErrorState failure=error retry=Some(retry)/> }.into_view(),
        Load::Ready(value) => render(value),
    }
}
