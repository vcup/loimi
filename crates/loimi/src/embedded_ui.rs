use axum::{Router, http::header, routing::get};

const ASSETS: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

/// SPA routes served by the embedded `index.html`. Every page the WebUI can
/// navigate to directly (deep link or reload) must be listed here; unknown
/// paths still answer 404 so a typo cannot silently render the shell.
///
/// The list mirrors `webui/views.json`: the 39 canonical view routes, the 12
/// domain roots that redirect to their first view, the `/settings` alias of the
/// session view, the `/maintenance` standalone page, the two detail routes and
/// `/`. `tests/webui/test_view_contract.py` asserts this stays in sync.
const SPA_ROUTES: &[&str] = &[
    "/",
    "/overview",
    "/network",
    "/dns",
    "/routing",
    "/egress",
    "/http",
    "/traffic",
    "/trust",
    "/runtime",
    "/observability",
    "/integrations",
    "/system",
    "/login",
    "/bootstrap",
    "/settings",
    "/system/access",
    "/system/config",
    "/runtime/capabilities",
    "/runtime/capabilities/{id}",
    "/network/interfaces",
    "/network/wan",
    "/network/leases",
    "/network/boot",
    "/network/ipv6",
    "/routing/policies",
    "/dns/views",
    "/dns/local",
    "/dns/authoritative",
    "/dns/explain",
    "/dns/cache",
    "/egress/nodes",
    "/egress/groups",
    "/egress/subscriptions",
    "/trust/certs",
    "/trust/tls",
    "/http/rules",
    "/http/exchanges",
    "/http/apps",
    "/traffic/sessions",
    "/runtime/extensions",
    "/runtime/composition",
    "/runtime/datapath",
    "/runtime/operations",
    "/runtime/operations/{id}",
    "/runtime/config",
    "/observability/metrics",
    "/observability/live",
    "/observability/recording",
    "/integrations/docker",
    "/integrations/ddns",
    "/integrations/rule-data",
    "/system/assistance",
    "/system/workshop",
    "/maintenance",
];

pub(crate) fn routes() -> Router<crate::api::AppState> {
    let mut router = Router::new();
    for &(url, mime, bytes) in ASSETS {
        let handler = get(move || async move {
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "DENY"),
                    (header::CACHE_CONTROL, "no-cache"),
                    // The bootstrap URL carries a one-time token in the query
                    // string; never send it to any other origin.
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                bytes,
            )
        });
        if url == "/index.html" {
            for page in SPA_ROUTES {
                router = router.route(page, handler.clone());
            }
        }
        router = router.route(url, handler);
    }
    router
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_webui_route_is_served_by_the_embedded_shell() {
        for page in [
            "/",
            "/overview",
            "/network",
            "/network/interfaces",
            "/network/wan",
            "/network/leases",
            "/network/boot",
            "/network/ipv6",
            "/dns",
            "/dns/views",
            "/dns/local",
            "/dns/authoritative",
            "/dns/explain",
            "/dns/cache",
            "/routing",
            "/routing/policies",
            "/egress",
            "/egress/nodes",
            "/egress/groups",
            "/egress/subscriptions",
            "/http",
            "/http/rules",
            "/http/exchanges",
            "/http/apps",
            "/traffic",
            "/traffic/sessions",
            "/trust",
            "/trust/certs",
            "/trust/tls",
            "/runtime",
            "/runtime/capabilities",
            "/runtime/capabilities/{id}",
            "/runtime/extensions",
            "/runtime/composition",
            "/runtime/datapath",
            "/runtime/operations",
            "/runtime/operations/{id}",
            "/runtime/config",
            "/observability",
            "/observability/metrics",
            "/observability/live",
            "/observability/recording",
            "/integrations",
            "/integrations/docker",
            "/integrations/ddns",
            "/integrations/rule-data",
            "/system",
            "/system/access",
            "/system/config",
            "/system/assistance",
            "/system/workshop",
            "/login",
            "/bootstrap",
            "/settings",
            "/maintenance",
        ] {
            assert!(SPA_ROUTES.contains(&page), "missing SPA route {page}");
        }
        assert!(ASSETS.iter().any(|(url, _, _)| *url == "/index.html"));
    }

    #[test]
    fn spa_routes_are_unique_and_counted() {
        let mut seen = std::collections::BTreeSet::new();
        for page in SPA_ROUTES {
            assert!(seen.insert(*page), "duplicate SPA route {page}");
        }
        assert_eq!(SPA_ROUTES.len(), 55);
    }
}
