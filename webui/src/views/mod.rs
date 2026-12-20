//! View dispatch: maps a resolved route to the component that renders it.
//!
//! Each domain module owns its views. `render` is the single entry point used by
//! the shell; a route whose view has no implementation yet renders a named gap
//! state rather than a blank page.
use crate::router::Route;
use crate::view_meta::ViewMeta;
use leptos::*;

pub mod auth;
pub mod dns;
pub mod egress;
pub mod http;
pub mod integrations;
pub mod network;
pub mod observability;
pub mod overview;
pub mod routing;
pub mod runtime;
pub mod system;
pub mod traffic;
pub mod trust;

/// The shared page scaffold: header + state switch.
#[component]
pub fn ViewPage(
    view: &'static ViewMeta,
    state: &'static str,
    #[prop(optional)] evidence: Option<String>,
    #[prop(optional)] freshness: Option<(String, bool)>,
    #[prop(optional)] note: Option<String>,
    #[prop(optional)] actions: Option<Children>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="view" data-view-id=view.id data-view-route=view.route data-view-state=state>
            <crate::components::shell::PageHeader view=view evidence=evidence freshness=freshness note=note actions=actions/>
            {children()}
        </div>
    }
}

/// Render the view named by the route.
pub fn render(view: &'static ViewMeta, param: Option<String>, route: Route) -> View {
    match view.id {
        "V-01" => auth::bootstrap_view().into_view(),
        "V-02" => auth::session_view().into_view(),
        "V-03" => system::access_view().into_view(),
        "V-04" => system::config_view().into_view(),
        "V-05" => overview::overview_view().into_view(),
        "V-06" => runtime::capabilities_view(param, route).into_view(),
        "V-07" => network::interfaces_view(route).into_view(),
        "V-08" => network::wan_view().into_view(),
        "V-09" => network::leases_view().into_view(),
        "V-10" => network::boot_view().into_view(),
        "V-11" => network::ipv6_view().into_view(),
        "V-12" => routing::policies_view(route).into_view(),
        "V-13" => dns::views_view().into_view(),
        "V-14" => dns::local_view().into_view(),
        "V-15" => dns::authoritative_view().into_view(),
        "V-16" => dns::explain_view(route).into_view(),
        "V-17" => dns::cache_view().into_view(),
        "V-18" => egress::nodes_view().into_view(),
        "V-19" => egress::groups_view().into_view(),
        "V-20" => egress::subscriptions_view().into_view(),
        "V-21" => trust::certs_view().into_view(),
        "V-22" => trust::tls_view().into_view(),
        "V-23" => http::rules_view().into_view(),
        "V-24" => http::exchanges_view().into_view(),
        "V-25" => http::apps_view().into_view(),
        "V-26" => traffic::sessions_view().into_view(),
        "V-27" => runtime::extensions_view().into_view(),
        "V-28" => runtime::composition_view().into_view(),
        "V-29" => runtime::datapath_view().into_view(),
        "V-30" => runtime::operations_view(param, route).into_view(),
        "V-31" => runtime::config_layers_view(route).into_view(),
        "V-32" => observability::metrics_view(route).into_view(),
        "V-33" => observability::live_view(route).into_view(),
        "V-34" => observability::recording_view().into_view(),
        "V-35" => integrations::docker_view().into_view(),
        "V-36" => integrations::ddns_view().into_view(),
        "V-37" => integrations::rule_data_view().into_view(),
        "V-38" => system::assistance_view().into_view(),
        "V-39" => system::workshop_view().into_view(),
        _ => view! { <div class="stack"><h1 data-page-title>{view.title}</h1><crate::components::primitives::EmptyState title="该视图尚未实现"/></div> }.into_view(),
    }
}
