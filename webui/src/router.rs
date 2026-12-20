//! Pure route table: canonical paths, redirects, view resolution and titles.
//!
//! One parse function is shared by the browser shell (popstate / anchor clicks)
//! and the host tests. No route is guessed at render time: an unknown path is
//! `not_found`, and a domain root redirects to its first view.
use crate::view_meta::{self, ViewMeta};

/// Standalone pages that are not one of the 39 views.
pub const STANDALONE: &[(&str, &str)] = &[("/maintenance", "维护窗口")];

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Route {
    /// Canonical path (without query).
    pub path: String,
    /// Raw query string including the leading `?`, or empty.
    pub query: String,
    /// The resolved view, when the path names one.
    pub view: Option<&'static ViewMeta>,
    /// Path parameter: operation id (`/runtime/operations/{id}`) or capability id.
    pub param: Option<String>,
    /// When set, the shell must replace the location with this canonical path.
    pub redirect: Option<String>,
    /// True when no view or standalone page matches.
    pub not_found: bool,
}

impl Route {
    /// The path to show in the address bar (redirect target wins).
    pub fn canonical(&self) -> &str {
        self.redirect.as_deref().unwrap_or(&self.path)
    }

    pub fn title(&self) -> String {
        if let Some(view) = self.view {
            return view.title.to_string();
        }
        for (path, title) in STANDALONE {
            if *path == self.path {
                return (*title).to_string();
            }
        }
        if self.not_found {
            "未找到".to_string()
        } else {
            "Loimi".to_string()
        }
    }

    /// The domain key for navigation highlighting.
    pub fn domain(&self) -> Option<&'static str> {
        self.view.map(|view| view.domain)
    }

    /// Read one query parameter (`?if=eth0` → `Some("eth0")`).
    pub fn query_value(&self, key: &str) -> Option<String> {
        let query = self.query.strip_prefix('?').unwrap_or(&self.query);
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (name == key && !value.is_empty()).then(|| percent_decode(value))
        })
    }

    /// The operation id when this is an operation detail route.
    pub fn operation_id(&self) -> Option<&str> {
        match self.view.map(|view| view.id) {
            Some("V-30") => self.param.as_deref(),
            _ => None,
        }
    }

    /// The capability id when this is a capability detail route.
    pub fn capability_id(&self) -> Option<&str> {
        match self.view.map(|view| view.id) {
            Some("V-06") => self.param.as_deref(),
            _ => None,
        }
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse a location (path or path + query) into a canonical route.
pub fn parse(location: &str) -> Route {
    let (raw_path, query) = match location.split_once('?') {
        Some((path, query)) => (path, format!("?{query}")),
        None => (location, String::new()),
    };
    let mut path = raw_path.trim().to_string();
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }

    // Domain roots redirect to the first view of the domain.
    for domain in view_meta::DOMAINS {
        if domain.root == path && view_meta::view_by_route(&path).is_none() {
            return Route {
                path: path.clone(),
                query,
                view: None,
                param: None,
                redirect: Some(domain.route.to_string()),
                not_found: false,
            };
        }
    }
    // The overview domain root is itself a view; `/` is the only special case.
    if path == "/" {
        return Route {
            path,
            query,
            view: None,
            param: None,
            redirect: Some("/overview".to_string()),
            not_found: false,
        };
    }

    if let Some(view) = view_meta::view_by_route(&path) {
        return Route {
            path,
            query,
            view: Some(view),
            param: None,
            redirect: None,
            not_found: false,
        };
    }
    if let Some(view) = view_meta::view_by_extra_route(&path) {
        return Route {
            path,
            query,
            view: Some(view),
            param: None,
            redirect: None,
            not_found: false,
        };
    }
    // Detail routes carry one path parameter.
    for (prefix, view_id) in [
        ("/runtime/operations/", "V-30"),
        ("/runtime/capabilities/", "V-06"),
    ] {
        if let Some(rest) = path.strip_prefix(prefix)
            && !rest.is_empty()
            && !rest.contains('/')
        {
            return Route {
                path: path.clone(),
                query,
                view: view_meta::view(view_id),
                param: Some(percent_decode(rest)),
                redirect: None,
                not_found: false,
            };
        }
    }
    for (standalone, _) in STANDALONE {
        if *standalone == path {
            return Route {
                path,
                query,
                view: None,
                param: None,
                redirect: None,
                not_found: false,
            };
        }
    }
    Route {
        path,
        query,
        view: None,
        param: None,
        redirect: None,
        not_found: true,
    }
}

/// The URL a view lives at (its canonical route).
pub fn href(view_id: &str) -> Option<&'static str> {
    view_meta::view(view_id).map(|view| view.route)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_domain_roots_redirect_to_their_first_view() {
        assert_eq!(parse("/").redirect.as_deref(), Some("/overview"));
        assert_eq!(
            parse("/network").redirect.as_deref(),
            Some("/network/interfaces")
        );
        assert_eq!(parse("/dns").redirect.as_deref(), Some("/dns/views"));
        assert_eq!(
            parse("/routing").redirect.as_deref(),
            Some("/routing/policies")
        );
        assert_eq!(parse("/egress").redirect.as_deref(), Some("/egress/nodes"));
        assert_eq!(parse("/http").redirect.as_deref(), Some("/http/rules"));
        assert_eq!(
            parse("/traffic").redirect.as_deref(),
            Some("/traffic/sessions")
        );
        assert_eq!(parse("/trust").redirect.as_deref(), Some("/trust/certs"));
        assert_eq!(
            parse("/integrations").redirect.as_deref(),
            Some("/integrations/docker")
        );
        assert_eq!(
            parse("/runtime").redirect.as_deref(),
            Some("/runtime/capabilities")
        );
        assert_eq!(
            parse("/observability").redirect.as_deref(),
            Some("/observability/metrics")
        );
        assert_eq!(parse("/system").redirect.as_deref(), Some("/system/access"));
        assert_eq!(parse("/overview").redirect, None);
        assert_eq!(parse("/overview").view.map(|view| view.id), Some("V-05"));
    }

    #[test]
    fn every_canonical_route_resolves_to_its_own_view() {
        for view in view_meta::VIEWS {
            let route = parse(view.route);
            assert_eq!(
                route.view.map(|found| found.id),
                Some(view.id),
                "{}",
                view.route
            );
            assert!(!route.not_found, "{}", view.route);
        }
    }

    #[test]
    fn detail_routes_carry_one_parameter() {
        let route = parse("/runtime/operations/op-123?x=1");
        assert_eq!(route.view.map(|view| view.id), Some("V-30"));
        assert_eq!(route.operation_id(), Some("op-123"));
        assert_eq!(route.query, "?x=1");
        let capability = parse("/runtime/capabilities/L-DNS-01");
        assert_eq!(capability.view.map(|view| view.id), Some("V-06"));
        assert_eq!(capability.capability_id(), Some("L-DNS-01"));
    }

    #[test]
    fn trailing_slashes_and_queries_normalise() {
        let route = parse("/network/interfaces/?if=eth0");
        assert_eq!(route.path, "/network/interfaces");
        assert_eq!(route.view.map(|view| view.id), Some("V-07"));
        assert_eq!(route.query_value("if").as_deref(), Some("eth0"));
        assert_eq!(route.query_value("missing"), None);
    }

    #[test]
    fn unknown_paths_are_not_found_and_keep_their_query() {
        let route = parse("/nope/deep?x=1");
        assert!(route.not_found);
        assert_eq!(route.query, "?x=1");
        assert_eq!(route.title(), "未找到");
    }

    #[test]
    fn settings_is_an_alias_of_the_session_view() {
        let route = parse("/settings");
        assert_eq!(route.view.map(|view| view.id), Some("V-02"));
        assert_eq!(route.view.map(|view| view.route), Some("/login"));
        assert_eq!(route.title(), "登录与管理会话");
    }

    #[test]
    fn standalone_maintenance_is_not_a_view() {
        let route = parse("/maintenance");
        assert!(!route.not_found);
        assert!(route.view.is_none());
        assert_eq!(route.title(), "维护窗口");
    }

    #[test]
    fn query_values_are_percent_decoded() {
        let route = parse("/dns/explain?name=example.com&type=A");
        assert_eq!(route.query_value("name").as_deref(), Some("example.com"));
        assert_eq!(route.query_value("type").as_deref(), Some("A"));
    }
}
