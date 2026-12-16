use std::{collections::HashSet, fmt, time::Duration};

use serde::{Deserialize, Serialize};

use super::{metadata::Metadata, profile::Profile, transport::Node};

const MAX_BYTES: usize = 1024 * 1024;
pub(super) const MAX_NODES: usize = 1024;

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
    pub allow_mptcp: Option<bool>,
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
impl Source {
    fn content_id(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(Sha256::digest(self.body.as_bytes()));
        for (kind, name, body) in self
            .providers
            .bodies()
            .map(|(n, b)| (0u8, n, b))
            .chain(self.node_sources.bodies().map(|(n, b)| (1u8, n, b)))
        {
            hash.update([kind]);
            hash.update((name.len() as u64).to_be_bytes());
            hash.update(name.as_bytes());
            hash.update((body.len() as u64).to_be_bytes());
            hash.update(body.as_bytes());
        }
        hash.finalize().into()
    }
    pub(super) fn with_resources(
        &self,
        providers: super::providers::Providers,
        node_sources: super::node_sources::NodeSources,
    ) -> Self {
        Self {
            fetched_at: self.fetched_at,
            metadata: self.metadata.clone(),
            body: self.body.clone(),
            providers,
            node_sources,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ParseReport {
    pub(super) parsed: Option<usize>,
    pub(super) rejected: Option<usize>,
}
impl ParseReport {
    fn known(parsed: usize, rejected: usize) -> Self {
        Self {
            parsed: Some(parsed),
            rejected: Some(rejected),
        }
    }
    fn diagnose(body: &str, sources: &super::node_sources::NodeSources) -> Option<Self> {
        let mut names = HashSet::new();
        let mut total = 0;
        let mut record = |entry: Option<Node>| {
            total += 1;
            if total > MAX_NODES {
                return None;
            }
            if let Some(node) = entry.filter(|n| n.validate().is_ok()) {
                names.insert(node.name);
            }
            Some(())
        };
        super::feeds::inspect_entries(
            body.as_bytes(),
            sources.bodies().next().is_some(),
            &mut record,
        )?;
        for (_, body) in sources.bodies() {
            super::feeds::inspect_entries(body.as_bytes(), false, &mut record)?;
        }
        Some(Self::known(names.len(), total - names.len()))
    }
}

pub(super) struct Candidate {
    pub nodes: Vec<Node>,
    pub profile: Profile,
    pub source: Source,
    pub encoded: Vec<u8>,
    pub content_id: [u8; 32],
    pub dns: Option<std::sync::Arc<super::remote_dns::RemoteDns>>,
}
pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn validated_http_url(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "invalid subscription URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
        || raw.contains(char::is_control)
    {
        return Err("expected HTTP(S) subscription URL without credentials or fragment".into());
    }
    Ok(url)
}

impl Subscription {
    pub(super) fn identity(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serializable subscription")
    }
    pub(super) fn restore(&self, dir: &std::path::Path) -> Option<Candidate> {
        let bytes = super::cache::load(dir, &self.identity()).ok()??;
        let candidate = self.prepare(serde_json::from_slice(&bytes).ok()?).ok()?;
        // Offline snapshots bypass the body checks in Providers::update.
        // Validate even when the current policy only consumes the node pool.
        candidate
            .source
            .providers
            .entries(&candidate.profile)
            .ok()?;
        Some(candidate)
    }
    pub(super) fn persist(&self, dir: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        super::cache::store_subscription(dir, &self.identity(), bytes)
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
        if self.allow_mptcp == Some(true) && self.interface.is_some() {
            return Err("MPTCP cannot be granted on a bound subscription".into());
        }
        let url = validated_http_url(&self.url)?;
        for grant in self.provider_urls.iter().chain(&self.node_provider_urls) {
            validated_http_url(grant)?;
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
    pub(super) async fn http_get(&self, url: &reqwest::Url) -> Result<reqwest::Response, String> {
        const FAILED: &str = "subscription request failed";
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let client = || {
            reqwest::Client::builder()
                .user_agent(concat!("Loimi/", env!("CARGO_PKG_VERSION")))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
        };
        let Some(device) = &self.interface else {
            return client()
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|_| FAILED)?
                .get(url.clone())
                .send()
                .await
                .map_err(|_| FAILED.into());
        };
        let port = url
            .port_or_known_default()
            .ok_or("invalid subscription URL")?;
        let addresses = if let Some(host) = url.domain() {
            super::egress::resolve(host, port, Some(device), self.resolver)
                .await
                .map_err(|_| "subscription DNS failed")?
        } else {
            url.socket_addrs(|| None)
                .map_err(|_| "invalid subscription URL")?
        };
        let mut seen = HashSet::new();
        let mut families = [
            std::collections::VecDeque::new(),
            std::collections::VecDeque::new(),
        ];
        for addr in addresses {
            if seen.insert(addr) {
                families[usize::from(addr.is_ipv6())].push_back(addr);
            }
        }
        // Each destination can require a different source, even within a family.
        // Keep the URL intact for Host and TLS verification.
        let mut family = 0;
        while let Some(addr) = families[family]
            .pop_front()
            .or_else(|| families[1 - family].pop_front())
        {
            family = usize::from(addr.is_ipv4());
            let Ok(source) = super::egress::source_for(device, addr) else {
                continue;
            };
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let attempts = (families[0].len() + families[1].len() + 1).min(4);
            let mut builder = client()
                .interface(device)
                .local_address(source)
                .timeout(remaining)
                .connect_timeout(remaining / attempts as u32);
            if let Some(domain) = url.domain() {
                builder = builder.resolve(domain, addr);
            }
            match builder
                .build()
                .map_err(|_| FAILED)?
                .get(url.clone())
                .send()
                .await
            {
                Ok(response) => return Ok(response),
                Err(e) if e.is_connect() => continue,
                Err(_) => return Err(FAILED.into()),
            }
        }
        Err(FAILED.into())
    }
    pub(super) async fn download(&self) -> Result<Candidate, String> {
        self.download_report().await.0
    }
    pub(super) async fn download_report(&self) -> (Result<Candidate, String>, ParseReport) {
        let mut report = ParseReport::default();
        let result = self.download_inner(&mut report).await;
        (result, report)
    }
    async fn download_inner(&self, report: &mut ParseReport) -> Result<Candidate, String> {
        self.validate()?;
        let url = reqwest::Url::parse(&self.url).map_err(|_| "invalid subscription URL")?;
        let mut response = self.http_get(&url).await?;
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
        self.prepare_inner(
            Source {
                node_sources,
                providers,
                fetched_at: now(),
                metadata,
                body,
            },
            Some(report),
        )
    }
    pub(super) fn prepare(&self, source: Source) -> Result<Candidate, String> {
        self.prepare_inner(source, None)
    }
    pub(super) fn prepare_inner(
        &self,
        source: Source,
        report: Option<&mut ParseReport>,
    ) -> Result<Candidate, String> {
        let body = source.body.as_bytes();
        if body.len() > MAX_BYTES {
            return Err("subscription exceeds byte limit".into());
        }
        let parsed = (|| -> Result<_, String> {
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
            Ok((profile, nodes))
        })();
        if let Some(report) = report {
            *report = match &parsed {
                Ok((_, nodes)) => ParseReport::known(nodes.len(), 0),
                Err(_) => {
                    ParseReport::diagnose(&source.body, &source.node_sources).unwrap_or_default()
                }
            };
        }
        let (mut profile, mut nodes) = parsed?;
        source.providers.validate(&profile, &self.provider_urls)?;
        profile.1 = source.providers.clone();
        use super::remote_dns::RemoteDns;
        let dns = (self.import_dns == Some(true))
            .then(|| RemoteDns::parse(&profile).map(std::sync::Arc::new))
            .transpose()?;
        let mut resolvers = match &dns {
            Some(policy) => policy.node_resolvers(&self.node_resolvers),
            None => RemoteDns::node_only(&profile, &self.node_resolvers)?,
        }
        .into_iter();
        let resolver = resolvers.next().or(self.resolver);
        let account = (self.enforce_account == Some(true))
            .then(|| std::sync::Arc::new(source.metadata.clone()));
        for node in &mut nodes {
            if self.allow_mptcp != Some(true) {
                node.mptcp = None;
            }
            node.account.clone_from(&account);
            node.interface.clone_from(&self.interface);
            node.resolver = resolver;
            node.alternate_resolvers = resolvers.as_slice().to_vec();
            node.validate()
                .map_err(|_| "invalid bound subscription node")?;
        }
        Ok(Candidate {
            content_id: source.content_id(),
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
        "unsupported subscription protocol" => "unsupported_protocol",
        "unsupported subscription plugin" => "unsupported_plugin",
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
    let raw = super::feeds::text(body)?;
    let text = super::feeds::content(&raw);
    let body = text.as_bytes();
    let nodes: Vec<Node> = if body.starts_with(b"[") {
        let mut input = serde_json::Deserializer::from_slice(body);
        let entries = super::feeds::bounded_list(&mut input).map_err(|e| {
            if e.to_string().starts_with("subscription exceeds node limit") {
                "subscription exceeds node limit"
            } else if e.is_data() {
                "invalid subscription node"
            } else {
                "invalid subscription JSON"
            }
        })?;
        input.end().map_err(|_| "invalid subscription JSON")?;
        entries
    } else {
        super::feeds::parse_text(text)?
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
    #[test]
    fn exact_feed_names_after_decoding() {
        let pair = |a: &str, b: &str| {
            parse_nodes(
                format!("http://relay.test:8080#{a}\nhttp://relay.test:8080#{b}").as_bytes(),
            )
        };
        for (a, b) in [
            ("A", "%41"),
            ("%20", "relay.test:8080"),
            ("repeat", "repeat"),
        ] {
            assert_eq!(pair(a, b).unwrap_err(), "duplicate subscription node name");
        }
        let nodes = pair("a", "A").unwrap();
        assert_eq!((&nodes[0].name[..], &nodes[1].name[..]), ("a", "A"));
    }
    #[test]
    fn exact_feed_merge_order_and_conflicts() {
        let mut feed = source("https://example.test/main");
        feed.node_provider_urls = vec![
            "https://example.test/z".into(),
            "https://example.test/a".into(),
        ];
        let body = r#"proxies: [{name: main, type: http, server: relay.test, port: 8080}]
proxy-providers:
  z: {type: http, url: https://example.test/z}
  a: {type: http, url: https://example.test/a}"#;
        let prepare = |a: &str, z: &str| {
            feed.prepare(Source {
                body: body.into(),
                metadata: Default::default(),
                providers: Default::default(),
                fetched_at: 1,
                node_sources: serde_json::from_value(serde_json::json!({
                    "z":{"url":feed.node_provider_urls[0],"body":z},
                    "a":{"url":feed.node_provider_urls[1],"body":a}
                }))
                .unwrap(),
            })
        };
        let a = "http://relay.test:8080#second\nhttp://relay.test:8080#first";
        let z = "http://relay.test:8080#last";
        let candidate = prepare(a, z).unwrap();
        assert_eq!(
            candidate
                .nodes
                .iter()
                .map(|n| n.name.as_str())
                .collect::<Vec<_>>(),
            ["main", "second", "first", "last"]
        );
        for (left, right, reason) in [
            (
                a,
                "http://relay.test:8080#main",
                "duplicate subscription node name",
            ),
            (z, z, "duplicate subscription node name"),
            (
                "http://relay.test:8080#a\nhttp://relay.test:8080#a",
                z,
                "invalid node provider",
            ),
        ] {
            assert_eq!(prepare(left, right).err().unwrap(), reason);
        }
    }
    #[test]
    fn link_failure_categories_are_redacted() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        for (text, kind) in [
            ("custom+v1://private.test:1234", "unsupported_protocol"),
            (
                "http://relay.test:80#ok\nunknown://private.test",
                "unsupported_protocol",
            ),
            ("socks5://private.test:bad", "invalid_node"),
            (
                "ss://YWVzLTEyOC1nY206aGlkZGVu@private.test:443/?plugin=unknown%3Bx",
                "unsupported_plugin",
            ),
            (
                "ss://YWVzLTEyOC1nY206aGlkZGVu@private.test:443/?plugin=obfs-local%3Bbad",
                "invalid_node",
            ),
            ("not a node list", "parse"),
        ] {
            for body in [text.to_owned(), STANDARD.encode(text)] {
                let error = parse_nodes(body.as_bytes()).unwrap_err();
                assert!(!error.contains("private"));
                assert_eq!(failure_kind(&error), kind);
            }
        }
    }
    const NODE: &str = r#"{"name":"n","protocol":"socks5","host":"::1","port":1080}"#;

    #[test]
    fn sip008_quota_requires_current_local_grant() {
        let mut feed = source("https://test.invalid/feed");
        let body = r#"{"version":1,"bytes_remaining":0,"servers":[{"remarks":"edge","server":"h.test","server_port":443,"method":"aes-128-gcm","password":"fixture"}]}"#;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("subscription-userinfo", "total=100".parse().unwrap());
        let metadata = Metadata::parse(&headers, body.as_bytes());
        let raw = serde_json::json!({"fetched_at":1,"metadata":metadata,"body":body});
        for grant in [None, Some(true), Some(false)] {
            feed.enforce_account = grant;
            let candidate = feed
                .prepare(serde_json::from_value(raw.clone()).unwrap())
                .unwrap();
            assert_eq!(candidate.source.metadata.status(1)["remaining_bytes"], 0);
            assert_eq!(
                candidate.nodes[0]
                    .account
                    .as_ref()
                    .is_some_and(|a| a.blocked(1)),
                grant == Some(true)
            );
        }
    }
    #[test]
    fn six_formats_prepare_same_shadowsocks_endpoint() {
        use base64::{Engine, engine::general_purpose::*};

        let feed = source("https://feed.invalid/");
        let auth = URL_SAFE_NO_PAD.encode("aes-128-gcm:fixture");
        let uri = format!(
            "ss://{auth}@edge.test:8443/?plugin=simple-obfs%3Bobfs%3Dhttp%3Bobfs-host%3Dmask.test#edge%201"
        );
        let quantum = "shadowsocks=edge.test:8443,method=aes-128-gcm,password=fixture,obfs=http,obfs-host=mask.test,fast-open=false,udp-relay=true,tag=edge 1";
        let yaml = "proxies:\n  - {name: edge 1, type: ss, server: edge.test, port: 8443, cipher: aes-128-gcm, password: fixture, plugin: obfs, plugin-opts: {mode: http, host: mask.test}, udp: true}";
        let status = format!("STATUS=upload=1;download=2;total=5\n{uri}");
        for (target, body, udp, tfo) in [
            ("Raw", STANDARD.encode(&uri), None, None),
            ("Shadowrocket", STANDARD.encode(status), None, None),
            (
                "Quantumult X",
                STANDARD.encode(quantum),
                Some(true),
                Some(false),
            ),
            (
                "Clash Meta",
                format!("{yaml}\nrule-providers: {{}}"),
                Some(true),
                None,
            ),
            (
                "Stash",
                format!("{yaml}\nrules: ['MATCH,DIRECT']"),
                Some(true),
                None,
            ),
            (
                "OpenClash",
                format!(
                    "{yaml}\nrule-providers:\n  sites: {{type: http, behavior: domain, url: https://rules.invalid/sites, interval: 86400}}"
                ),
                Some(true),
                None,
            ),
        ] {
            let candidate = feed
                .prepare(Source {
                    body,
                    fetched_at: 1,
                    providers: Default::default(),
                    node_sources: Default::default(),
                    metadata: Default::default(),
                })
                .expect(target);
            let mut expected: Node = serde_json::from_value(serde_json::json!({
                "name": "edge 1", "protocol": "shadowsocks", "host": "edge.test",
                "port": 8443, "cipher": "aes-128-gcm", "password": "fixture",
                "obfs_host": "mask.test"
            }))
            .unwrap();
            expected.udp = udp;
            expected.tfo = tfo;
            assert_eq!(candidate.nodes, [expected], "{target}");
        }
    }

    #[test]
    fn wrapped_feeds_share_one_decoding_boundary() {
        use base64::{Engine, engine::general_purpose::*};
        let native = format!("[{NODE}]");
        let expected = parse_nodes(native.as_bytes()).unwrap();
        for engine in [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD] {
            let encoded = engine.encode(format!("\u{feff}{native}"));
            let wrapped = format!("\u{feff}{}\r\n{}", &encoded[..8], &encoded[8..]);
            assert_eq!(parse_nodes(wrapped.as_bytes()).unwrap(), expected);
            assert_eq!(
                Profile::parse(wrapped.as_bytes()).unwrap(),
                Profile::default()
            );
            assert!(parse_nodes(engine.encode(encoded).as_bytes()).is_err());
            let status = engine
                .encode("\u{feff}STATUS=upload=2;download=3;total=5\nsocks5://h.test:1080#edge");
            assert!(Metadata::parse(&Default::default(), status.as_bytes()).blocked(0));
            assert_eq!(
                Profile::parse(status.as_bytes()).unwrap(),
                Profile::default()
            );
            assert_eq!(parse_nodes(status.as_bytes()).unwrap()[0].name, "edge");
        }
    }
    #[test]
    fn restore_rejects_missing_or_invalid_authorized_rule_body() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("subscriptions");
        let mut feed = source("https://test.invalid/feed");
        feed.provider_urls.push("https://test.invalid/rules".into());
        let body = "proxies: [{name: edge, type: http, server: 192.0.2.1, port: 3128}]\nrule-providers:\n  ports: {type: http, behavior: classical, format: text, url: https://test.invalid/rules}";
        let mut snapshot = serde_json::json!({"fetched_at":1,"metadata":{},"body":body});
        feed.persist(&cache, &serde_json::to_vec(&snapshot).unwrap())
            .unwrap();
        assert!(feed.restore(&cache).is_none());
        for invalid in [
            "# comment\n; ignored".to_owned(),
            "a".repeat(1025),
            "a\n".repeat(50_001),
        ] {
            snapshot["providers"] = serde_json::json!({"ports":invalid});
            feed.persist(&cache, &serde_json::to_vec(&snapshot).unwrap())
                .unwrap();
            assert!(feed.restore(&cache).is_none());
        }
        snapshot["providers"] = serde_json::json!({"ports":"DST-PORT,443"});
        feed.persist(&cache, &serde_json::to_vec(&snapshot).unwrap())
            .unwrap();
        assert_eq!(feed.restore(&cache).unwrap().nodes.len(), 1);
    }
    #[test]
    fn cached_mptcp_requires_current_authorization() {
        let mut feed = source("https://test.invalid/feed");
        let dir = tempfile::tempdir().unwrap();
        for body in [
            "proxies: [{name: edge, type: http, server: 192.0.2.1, port: 3128, mptcp: true}]",
            "http://192.0.2.1:3128?mptcp=true#edge",
        ] {
            feed.allow_mptcp = Some(true);
            let candidate = feed
                .prepare(
                    serde_json::from_value(
                        serde_json::json!({"fetched_at":1,"metadata":{},"body":body}),
                    )
                    .unwrap(),
                )
                .unwrap();
            let cache = dir.path().join("subscriptions");
            feed.persist(&cache, &candidate.encoded).unwrap();
            assert_eq!(feed.restore(&cache).unwrap().nodes[0].mptcp, Some(true));
            for grant in [None, Some(false)] {
                feed.allow_mptcp = grant;
                assert!(feed.restore(&cache).is_none());
                let parsed = feed
                    .prepare(serde_json::from_slice(&candidate.encoded).unwrap())
                    .unwrap();
                assert_eq!(parsed.nodes[0].mptcp, None);
            }
            feed.allow_mptcp = Some(true);
            assert_eq!(feed.restore(&cache).unwrap().nodes[0].mptcp, Some(true));
        }
    }
    #[test]
    fn local_provider_grants_are_validated_without_fetching() {
        for bad in [
            "file:///secret",
            "http://secret:p@localhost/",
            "https://localhost:0/secret",
            "https://localhost/#secret",
            "https://localhost/secret\n",
        ] {
            for nodes in [true, false] {
                let mut s = source("https://feed.test/");
                let grants = if nodes {
                    &mut s.node_provider_urls
                } else {
                    &mut s.provider_urls
                };
                grants.push(bad.into());
                assert!(!s.validate().unwrap_err().contains("secret"));
            }
        }
        let mut s = source("https://feed.test/");
        s.provider_urls.push("https://host.test/rules?v=1".into());
        s.node_provider_urls.push("http://[::1]:8080/nodes".into());
        s.validate().unwrap();
        s.interface = Some("wan0".into());
        s.resolver = Some("192.0.2.1:53".parse().unwrap());
        s.validate().unwrap();
        s.allow_mptcp = Some(true);
        assert!(s.validate().is_err());
    }
    fn source(url: &str) -> Subscription {
        Subscription {
            name: "feed".into(),
            policy: None,
            allow_direct: None,
            enforce_account: None,
            allow_mptcp: None,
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

    #[tokio::test]
    async fn bound_download_falls_back_only_before_http() {
        use hickory_net::proto::{
            op::{Message, MessageType},
            rr::{
                RData, Record, RecordType,
                rdata::{A, AAAA},
            },
        };
        use tokio::net::UdpSocket;
        let dns = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut attempts = 0;
        let (backup, ipv4, port) = loop {
            let backup = TcpListener::bind("[::1]:0").await.unwrap();
            let port = backup.local_addr().unwrap().port();
            let ipv4 = tokio::net::TcpSocket::new_v4().unwrap();
            attempts += 1;
            match ipv4.bind(([127, 0, 0, 1], port).into()) {
                Ok(()) => break (backup, ipv4, port),
                Err(e) if attempts < 32 && e.kind() == std::io::ErrorKind::AddrInUse => continue,
                Err(e) => panic!("binding shared loopback port: {e}"),
            }
        };
        let mut sub = source(&format!("http://feed.test:{port}/private"));
        sub.interface = Some("lo".into());
        sub.resolver = Some(dns.local_addr().unwrap());
        let url = reqwest::Url::parse(&sub.url).unwrap();
        let resolve = || async {
            for _ in 0..2 {
                let mut buf = [0; 512];
                let (n, peer) = dns.recv_from(&mut buf).await.unwrap();
                let mut reply = Message::from_vec(&buf[..n]).unwrap();
                reply.metadata.message_type = MessageType::Response;
                let q = &reply.queries[0];
                let data = match q.query_type() {
                    RecordType::A => RData::A(A::new(127, 0, 0, 1)),
                    RecordType::AAAA => RData::AAAA(AAAA(std::net::Ipv6Addr::LOCALHOST)),
                    _ => unreachable!(),
                };
                reply
                    .answers
                    .push(Record::from_rdata(q.name().clone(), 60, data));
                dns.send_to(&reply.to_vec().unwrap(), peer).await.unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(4), async {
            let mut ipv4 = Some(ipv4);
            let mut primary = None;
            for phase in 0..3 {
                let server = async {
                    let listener = primary.as_ref().unwrap_or(&backup);
                    let (mut stream, peer) = listener.accept().await.unwrap();
                    assert_eq!(peer.ip(), listener.local_addr().unwrap().ip());
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        request.push(stream.read_u8().await.unwrap());
                    }
                    assert!(
                        String::from_utf8(request)
                            .unwrap()
                            .to_ascii_lowercase()
                            .contains(&format!("\r\nhost: feed.test:{port}\r\n"))
                    );
                    if phase != 2 {
                        stream
                            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                            .await
                            .unwrap();
                    }
                };
                let (_, _, result) = tokio::join!(resolve(), server, sub.http_get(&url));
                if phase == 2 {
                    assert!(result.is_err())
                } else {
                    assert_eq!(result.unwrap().status(), 403)
                }
                if phase == 0 {
                    primary = Some(ipv4.take().unwrap().listen(8).unwrap());
                }
            }
        })
        .await
        .unwrap();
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
                "proxies: [{{name: edge, type: http, server: proxy.test, port: 3128}}]\ndns: {{enable: {enabled}, proxy-server-nameserver: [192.0.2.8, udp://192.0.2.2, 192.0.2.2, 192.0.2.3]}}"
            ),
        };
        assert_eq!(
            feed.prepare(snapshot(true)).unwrap().nodes[0].resolver,
            feed.resolver
        );
        feed.node_resolvers.push("192.0.2.2:53".parse().unwrap());
        let mut unrelated = snapshot(true);
        unrelated
            .body
            .push_str("\nhosts: {bad.test: [invalid, invalid]}\n");
        let isolated = feed
            .prepare(Source {
                body: unrelated.body.clone(),
                ..snapshot(true)
            })
            .unwrap();
        assert!(isolated.dns.is_none());
        assert_eq!(isolated.nodes[0].resolver, Some(feed.node_resolvers[0]));
        let mut importing = feed.clone();
        importing.import_dns = Some(true);
        assert!(importing.prepare(unrelated).is_err());
        let candidate = feed.prepare(snapshot(true)).unwrap();
        assert_eq!(candidate.nodes[0].resolver, Some(feed.node_resolvers[0]));
        assert!(candidate.dns.is_none());
        assert!(candidate.nodes[0].alternate_resolvers.is_empty());
        let secondary = "192.0.2.3:53".parse().unwrap();
        feed.node_resolvers.insert(0, secondary);
        let both = feed.prepare(snapshot(true)).unwrap();
        assert_eq!(both.nodes[0].resolver, candidate.nodes[0].resolver);
        assert_eq!(both.nodes[0].alternate_resolvers, [secondary]);
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("subscriptions");
        feed.persist(&dir, &both.encoded).unwrap();
        assert_eq!(
            feed.restore(&dir).unwrap().nodes[0].alternate_resolvers,
            [secondary]
        );
        let mut revoked = feed.clone();
        revoked.node_resolvers.remove(0);
        assert!(revoked.restore(&dir).is_none());
        let fresh = revoked
            .prepare(serde_json::from_slice(&both.encoded).unwrap())
            .unwrap();
        assert!(fresh.nodes[0].alternate_resolvers.is_empty());
        assert!(
            feed.prepare(snapshot(false)).unwrap().nodes[0]
                .alternate_resolvers
                .is_empty()
        );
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
        let trailing = format!("[{},null]", vec![NODE; MAX_NODES].join(","));
        assert_eq!(
            failure_kind(&parse_nodes(trailing.as_bytes()).unwrap_err()),
            "limit"
        );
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
    fn object_node_limits() {
        let entries = vec!["null"; MAX_NODES + 1].join(",");
        for body in [
            format!("proxies: [{entries}]"),
            format!(r#"{{"proxies":[{entries}]}}"#),
            format!(r#"{{"version":1,"servers":[{entries}]}}"#),
        ] {
            assert_eq!(
                failure_kind(&parse_nodes(body.as_bytes()).unwrap_err()),
                "limit"
            );
            assert_eq!(ParseReport::diagnose(&body, &Default::default()), None);
            assert_eq!(
                failure_kind(&super::super::profile::Profile::parse(body.as_bytes()).unwrap_err()),
                "limit"
            );
        }
    }
    #[test]
    fn node_limit_excludes_profile_metadata() {
        let entries = vec!["null"; MAX_NODES].join(",");
        let body = format!("metadata: [{entries},null]\nproxies: [{entries}]");
        assert_eq!(
            ParseReport::diagnose(&body, &Default::default()),
            Some(ParseReport::known(0, MAX_NODES))
        );
        let sources = serde_json::from_value(
            serde_json::json!({"a":{"url":"https://example.invalid/a","body":"[null]"}}),
        )
        .unwrap();
        assert_eq!(ParseReport::diagnose(&body, &sources), None);
    }
    #[test]
    fn parse_report_sources() {
        let sources=serde_json::from_value(serde_json::json!({"a":{"url":"https://example.invalid/a","body":format!("[{NODE},{}]", "{}")},"b":{"url":"https://example.invalid/b","body":format!("[{NODE}]")}})).unwrap();
        assert_eq!(
            ParseReport::diagnose("proxies: []", &sources),
            Some(ParseReport::known(1, 2))
        );
        assert_eq!(ParseReport::diagnose("proxies: [", &sources), None);
    }

    #[test]
    fn parse_report_atomic() {
        let sub = source("https://example.invalid/");
        let clash = "proxies: [{name: good, type: socks5, server: localhost, port: 1080}, {}]";
        for body in [
            format!("[{NODE},{{}}]"),
            format!("[{NODE},{NODE}]"),
            "socks5://localhost:1080#good\nbad".into(),
            clash.into(),
            format!("global-client-fingerprint: chrome\n{clash}"),
            r#"{"version":1,"servers":[{"server":"localhost","server_port":1234,"method":"aes-128-gcm","password":"secret","remarks":"good"},{}]}"#.into(),
        ] {
            let mut report = ParseReport::default();
            let source = Source {body, fetched_at:1,providers:Default::default(),node_sources:Default::default(),metadata:Default::default()};
            assert!(sub.prepare_inner(source,Some(&mut report)).is_err());
            assert_eq!(report,ParseReport::known(1,1));
        }
        assert_eq!(ParseReport::diagnose("[", &Default::default()), None);
        assert_eq!(
            ParseReport::diagnose(
                &format!("[{}]", vec![NODE; MAX_NODES + 1].join(",")),
                &Default::default()
            ),
            None
        );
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
