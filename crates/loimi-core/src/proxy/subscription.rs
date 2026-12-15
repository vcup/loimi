use std::{collections::HashSet, fmt, time::Duration};

use serde::{Deserialize, Serialize};

use super::{metadata::Metadata, profile::Profile, transport::Node};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_NODES: usize = 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolver: Option<std::net::SocketAddr>,
    pub url: String,
    pub interval_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_direct: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforce_account: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_update_interval: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_dns: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_provider_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_resolvers: Vec<std::net::SocketAddr>,
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("name", &self.name)
            .field("interval_secs", &self.interval_secs)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Source {
    pub fetched_at: u64,
    pub metadata: Metadata,
    body: String,
    #[serde(default)]
    pub(super) providers: super::providers::Providers,
    #[serde(default)]
    pub(super) node_sources: super::node_sources::NodeSources,
}
pub(super) struct Candidate {
    pub nodes: Vec<Node>,
    pub profile: Profile,
    pub source: Source,
    pub encoded: Vec<u8>,
    pub dns: Option<std::sync::Arc<super::remote_dns::RemoteDns>>,
}
pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Subscription {
    pub(super) fn identity(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serializable subscription")
    }
    pub(super) fn restore(&self, dir: &std::path::Path) -> Option<Candidate> {
        let bytes = super::cache::load(dir, &self.identity()).ok()??;
        self.prepare(serde_json::from_slice(&bytes).ok()?).ok()
    }
    pub(super) fn persist(&self, dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        super::cache::store(dir, &self.identity(), bytes)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.contains(char::is_control) {
            return Err("invalid subscription name".into());
        }
        if let Some(mode) = &self.policy
            && mode != "rules"
            && !mode
                .strip_prefix("group:")
                .is_some_and(|name| !name.trim().is_empty())
        {
            return Err("invalid subscription policy".into());
        }
        if self.node_resolvers.len() > 16
            || self.node_resolvers.iter().any(|a| {
                self.interface.is_none()
                    || a.ip().is_multicast()
                    || a.ip().is_unspecified()
                    || a.port() == 0
            })
        {
            return Err("invalid authorized node resolver".into());
        }
        if !(1..=31_536_000).contains(&self.interval_secs) {
            return Err("invalid subscription refresh interval".into());
        }
        let url = reqwest::Url::parse(&self.url).map_err(|_| "invalid subscription URL")?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
            || self.url.contains(char::is_control)
        {
            return Err("expected HTTP(S) subscription URL without credentials or fragment".into());
        }
        super::egress::validate(
            self.interface.as_deref(),
            self.resolver,
            url.domain().is_some(),
        )
        .map_err(|_| "invalid subscription interface or resolver".into())
    }

    /// Return a complete replacement. On any error the caller keeps the previous group.
    pub async fn fetch(&self) -> Result<Vec<Node>, String> {
        Ok(self.download().await?.nodes)
    }
    pub(super) async fn http_client(&self, url: &reqwest::Url) -> Result<reqwest::Client, String> {
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("Loimi/", env!("CARGO_PKG_VERSION")))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15));
        if let Some(device) = &self.interface {
            let port = url
                .port_or_known_default()
                .ok_or("invalid subscription URL")?;
            let addresses = if let Some(domain) = url.domain() {
                super::egress::resolve(domain, port, Some(device), self.resolver)
                    .await
                    .map_err(|_| "subscription DNS failed")?
            } else {
                url.socket_addrs(|| None)
                    .map_err(|_| "invalid subscription URL")?
            };
            let source = addresses
                .iter()
                .find_map(|a| super::egress::source_for(device, *a).ok())
                .ok_or("subscription request failed")?;
            builder = builder.interface(device).local_address(source);
            if let Some(domain) = url.domain() {
                let compatible = addresses
                    .into_iter()
                    .filter(|a| a.is_ipv4() == source.is_ipv4())
                    .collect::<Vec<_>>();
                builder = builder.resolve_to_addrs(domain, &compatible);
            }
        }
        builder
            .build()
            .map_err(|_| "cannot initialize subscription client".into())
    }
    pub(super) async fn download(&self) -> Result<Candidate, String> {
        self.validate()?;
        // Never forward a secret URL through environment proxies or redirects.
        let url = reqwest::Url::parse(&self.url).map_err(|_| "invalid subscription URL")?;
        let client = self.http_client(&url).await?;
        let mut response = client
            .get(&self.url)
            .send()
            .await
            .map_err(|_| "subscription request failed")?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(format!(
                "subscription HTTP status {}",
                response.status().as_u16()
            ));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_BYTES as u64)
        {
            return Err("subscription exceeds byte limit".into());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "subscription body read failed")?
        {
            if chunk.len() > MAX_BYTES - body.len() {
                return Err("subscription exceeds byte limit".into());
            }
            body.extend_from_slice(&chunk);
        }
        let metadata = Metadata::parse(response.headers(), &body);
        let body = String::from_utf8(body).map_err(|_| "invalid subscription text")?;
        let providers = if self.provider_urls.is_empty() {
            Default::default()
        } else {
            super::providers::fetch(self, &Profile::parse(body.as_bytes())?, &self.provider_urls)
                .await?
        };
        let node_sources = if self.node_provider_urls.is_empty() {
            Default::default()
        } else {
            super::node_sources::NodeSources::fetch(self, &Profile::parse(body.as_bytes())?)
                .await
                .map_err(|_| "invalid node provider")?
        };
        self.prepare(Source {
            node_sources,
            providers,
            fetched_at: now(),
            metadata,
            body,
        })
    }
    pub(super) fn prepare(&self, source: Source) -> Result<Candidate, String> {
        let body = source.body.as_bytes();
        if body.len() > MAX_BYTES {
            return Err("subscription exceeds byte limit".into());
        }
        let mut profile = Profile::parse(body)?;
        let resources = source
            .node_sources
            .nodes(self, &profile)
            .map_err(|_| "invalid node provider")?;
        let mut nodes = if resources.is_empty() {
            parse_nodes(body)?
        } else {
            super::feeds::primary(body)?
        };
        for (key, entries) in resources {
            profile
                .2
                .insert(key, entries.iter().map(|n| n.name.clone()).collect());
            nodes.extend(entries);
        }
        validate_count(nodes.len())?;
        let mut names = HashSet::new();
        if nodes.iter().any(|n| !names.insert(n.name.as_str())) {
            return Err("duplicate subscription node name".into());
        }
        let remote = if self.import_dns == Some(true) || !self.node_resolvers.is_empty() {
            Some(std::sync::Arc::new(super::remote_dns::RemoteDns::parse(
                &profile,
            )?))
        } else {
            None
        };
        let resolver = remote
            .as_ref()
            .and_then(|d| d.node_resolver(&self.node_resolvers))
            .or(self.resolver);
        let account = (self.enforce_account == Some(true))
            .then(|| std::sync::Arc::new(source.metadata.clone()));
        for node in &mut nodes {
            node.account.clone_from(&account);
            node.interface.clone_from(&self.interface);
            node.resolver = resolver;
            node.validate()
                .map_err(|_| "invalid bound subscription node")?;
        }
        source.providers.validate(&profile, &self.provider_urls)?;
        profile.1 = source.providers.clone();
        let dns = remote.filter(|_| self.import_dns == Some(true));
        Ok(Candidate {
            encoded: super::cache::encode(&source)?,
            nodes,
            dns,
            profile,
            source,
        })
    }
}

/// Only fixed categories may enter public diagnostics.
pub(super) fn failure_kind(error: &str) -> &'static str {
    match error {
        "subscription DNS failed"
        | "cannot initialize subscription client"
        | "subscription request failed"
        | "subscription body read failed" => "download",
        e if e.starts_with("subscription HTTP status ") => "download",
        "empty subscription" => "empty",
        "invalid subscription node"
        | "duplicate subscription node name"
        | "invalid bound subscription node" => "invalid_node",
        "subscription exceeds byte limit" | "subscription exceeds node limit" => "limit",
        "invalid rule provider" | "invalid node provider" => "provider",
        _ => "parse",
    }
}
pub(super) fn validate_count(count: usize) -> Result<(), String> {
    match count {
        0 => Err("empty subscription".into()),
        1..=MAX_NODES => Ok(()),
        _ => Err("subscription exceeds node limit".into()),
    }
}

pub(super) fn parse_nodes(body: &[u8]) -> Result<Vec<Node>, String> {
    let body = body
        .strip_prefix(&[0xef, 0xbb, 0xbf])
        .unwrap_or(body)
        .trim_ascii();
    let nodes: Vec<Node> = if body.starts_with(b"[") {
        serde_json::from_slice(body).map_err(|e| {
            if e.is_data() {
                "invalid subscription node"
            } else {
                "invalid subscription JSON"
            }
        })?
    } else {
        super::feeds::parse(body)?
    };
    validate_count(nodes.len())?;
    let mut names = HashSet::new();
    for node in &nodes {
        node.validate().map_err(|_| "invalid subscription node")?;
        if !names.insert(&node.name) {
            return Err("duplicate subscription node name".into());
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    const NODE: &str = r#"{"name":"n","protocol":"socks5","host":"::1","port":1080}"#;

    fn source(url: &str) -> Subscription {
        Subscription {
            name: "feed".into(),
            policy: None,
            allow_direct: None,
            enforce_account: None,
            use_update_interval: None,
            import_dns: None,
            provider_urls: Vec::new(),
            node_provider_urls: Vec::new(),
            node_resolvers: Vec::new(),
            interface: None,
            resolver: None,
            url: url.into(),
            interval_secs: 60,
        }
    }

    #[test]
    fn resolver_scope_is_separate_from_lan_and_download() {
        let mut feed = source("https://example.org/list");
        feed.interface = Some("wan0".into());
        feed.resolver = Some("192.0.2.1:53".parse().unwrap());
        let snapshot = |enabled: bool| Source {
            metadata: Default::default(),
            fetched_at: 1,
            providers: Default::default(),
            node_sources: Default::default(),
            body: format!(
                "proxies: [{{name: edge, type: http, server: proxy.test, port: 3128}}]\ndns: {{enable: {enabled}, proxy-server-nameserver: [192.0.2.8, udp://192.0.2.2]}}"
            ),
        };
        assert_eq!(
            feed.prepare(snapshot(true)).unwrap().nodes[0].resolver,
            feed.resolver
        );
        feed.node_resolvers.push("192.0.2.2:53".parse().unwrap());
        let candidate = feed.prepare(snapshot(true)).unwrap();
        assert_eq!(candidate.nodes[0].resolver, Some(feed.node_resolvers[0]));
        assert!(candidate.dns.is_none());
        assert_eq!(
            feed.prepare(snapshot(false)).unwrap().nodes[0].resolver,
            feed.resolver
        );
        assert_eq!(feed.resolver.unwrap().port(), 53);
    }
    #[test]
    fn rejects_invalid_settings_without_url_disclosure() {
        for url in [
            "file:///secret",
            "https://u:secret@example.org",
            "http://example.org/#secret",
        ] {
            let sub = source(url);
            assert!(!format!("{sub:?} {}", sub.validate().unwrap_err()).contains("secret"));
        }
        let mut sub = source("https://example.org/secret");
        sub.validate().unwrap();
        sub.interval_secs = 0;
        assert!(sub.validate().is_err());
    }

    #[test]
    fn status_reports_only_safe_failure_categories() {
        for (input, expected) in [
            ("", "empty"),
            ("[]", "empty"),
            ("proxies: []", "empty"),
            ("[", "parse"),
            (r#"[{"secret":1}]"#, "invalid_node"),
        ] {
            let error = parse_nodes(input.as_bytes()).unwrap_err();
            assert_eq!(failure_kind(&error), expected);
        }
        let excessive = format!("[{}]", vec![NODE; MAX_NODES + 1].join(","));
        assert_eq!(
            failure_kind(&parse_nodes(excessive.as_bytes()).unwrap_err()),
            "limit"
        );
        assert_eq!(failure_kind("invalid rule provider"), "provider");
        assert_eq!(failure_kind("subscription HTTP status 403"), "download");
        assert_eq!(failure_kind("subscription DNS failed"), "download");
        assert_eq!(failure_kind("url?secret=hidden"), "parse");
    }
    #[test]
    fn rejects_entire_invalid_feed() {
        for text in [
            "[]".into(),
            format!("[{NODE},{NODE}]"),
            format!("[{NODE},{}]", NODE.replace("1080", "0")),
            format!(r#"[{NODE},{{"secret":1}}]"#),
            format!("[{}]", vec![NODE; MAX_NODES + 1].join(",")),
        ] {
            assert!(!parse_nodes(text.as_bytes()).unwrap_err().contains("secret"));
        }
    }

    async fn fetch(response: String) -> Result<Vec<Node>, String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut sub = source(&format!("http://{}/secret", listener.local_addr().unwrap()));
        sub.interface = Some("lo".into());
        sub.resolver = Some("127.0.0.1:53".parse().unwrap());
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            assert!(request.starts_with(b"GET /secret "));
            assert!(
                String::from_utf8_lossy(&request)
                    .to_ascii_lowercase()
                    .contains("\r\nuser-agent: loimi/")
            );
            let _ = socket.write_all(response.as_bytes()).await;
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(server, sub.fetch()).1
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn http_fetch_and_limits() {
        let remote = NODE.replace(
            "1080",
            r#"1080,"interface":"untrusted","resolver":"192.0.2.1:53""#,
        );
        let nodes = fetch(format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[{remote}]"
        ))
        .await
        .unwrap();
        assert_eq!(nodes[0].name, "n");
        assert_eq!(nodes[0].interface.as_deref(), Some("lo"));
        assert_eq!(nodes[0].resolver, Some("127.0.0.1:53".parse().unwrap()));
        for response in [
            "HTTP/1.1 302 Found\r\nLocation: /secret\r\n\r\n".into(),
            "HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n".into(),
            format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
                " ".repeat(MAX_BYTES + 1)
            ),
        ] {
            let error = fetch(response).await.unwrap_err();
            assert!(error.contains("byte limit") || error.contains("302"));
        }
    }
}
