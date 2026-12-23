//! Node provider snapshots are inert until the current local allowlist is checked.
use super::{
    profile::Profile,
    subscription::{Subscription, parse_nodes},
    transport::Node,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(test)]
use std::time::Duration;
const LIMIT: usize = 1 << 20;
const TOTAL: usize = 3 * LIMIT;
const INVALID: &str = "invalid node provider";
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NodeSources(BTreeMap<String, Resource>);
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Resource {
    url: String,
    body: String,
    #[serde(default)]
    fetched_at: u64,
}
struct Spec {
    url: String,
    interval: u64,
}
fn authorized(sub: &Subscription, profile: &Profile) -> Result<BTreeMap<String, Spec>, String> {
    let mut out = BTreeMap::new();
    if sub.node_provider_urls.is_empty() {
        return Ok(out);
    }
    let Some(section) = profile.section("proxy-providers") else {
        return Ok(out);
    };
    let specs = section.as_mapping().ok_or(INVALID)?;
    for (name, spec) in specs {
        let Some(url) = spec.get("url").and_then(|s| s.as_str()) else {
            continue;
        };
        if !sub.node_provider_urls.iter().any(|a| a == url) {
            continue;
        }
        if out.len() >= 32 {
            return Err(INVALID.into());
        }
        let name = name.as_str().ok_or(INVALID)?;
        if name.trim().is_empty()
            || name.contains(char::is_control)
            || spec.get("type").and_then(|s| s.as_str()) != Some("http")
        {
            return Err(INVALID.into());
        }
        let u = reqwest::Url::parse(url).map_err(|_| INVALID)?;
        if !matches!(u.scheme(), "http" | "https")
            || !u.has_host()
            || u.fragment().is_some()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.port() == Some(0)
            || url.contains(char::is_control)
        {
            return Err(INVALID.into());
        }
        let interval = match spec.get("interval") {
            None => 0,
            Some(v) => v.as_u64().filter(|v| *v <= 31_536_000).ok_or(INVALID)?,
        };
        out.insert(
            name.to_owned(),
            Spec {
                url: url.to_owned(),
                interval,
            },
        );
    }
    Ok(out)
}
impl NodeSources {
    pub(super) async fn fetch(sub: &Subscription, profile: &Profile) -> Result<Self, String> {
        Self::default().update(sub, profile, None).await
    }
    fn delay(&self, name: &str, spec: &Spec, now: u64) -> Option<u64> {
        if spec.interval == 0 {
            return None;
        }
        let age = self
            .0
            .get(name)
            .filter(|r| r.url == spec.url)
            .map_or(u64::MAX, |r| now.saturating_sub(r.fetched_at));
        Some(spec.interval.max(60).saturating_sub(age))
    }
    pub(super) fn next_delay(
        &self,
        profile: &Profile,
        sub: &Subscription,
        now: u64,
    ) -> Result<Option<u64>, String> {
        Ok(authorized(sub, profile)?
            .iter()
            .filter_map(|(name, spec)| self.delay(name, spec, now))
            .min())
    }
    pub(super) async fn refresh_due(
        &self,
        sub: &Subscription,
        profile: &Profile,
        now: u64,
    ) -> Result<Self, String> {
        self.update(sub, profile, Some(now)).await
    }
    async fn update(
        &self,
        sub: &Subscription,
        profile: &Profile,
        now: Option<u64>,
    ) -> Result<Self, String> {
        let mut result = Self::default();
        let mut remaining = TOTAL;
        let mut pending = Vec::new();
        // Reserve retained bytes before downloading, independent of provider order.
        for (name, spec) in authorized(sub, profile)? {
            if let Some(now) = now
                && self.delay(&name, &spec, now) != Some(0)
            {
                let old = self
                    .0
                    .get(&name)
                    .filter(|r| r.url == spec.url && r.body.len() <= LIMIT)
                    .ok_or(INVALID)?;
                remaining = remaining.checked_sub(old.body.len()).ok_or(INVALID)?;
                result.0.insert(name, old.clone());
            } else {
                pending.push((name, spec.url));
            }
        }
        for (name, url) in pending {
            let limit = remaining.min(LIMIT);
            if limit == 0 {
                return Err(INVALID.into());
            }
            let address = reqwest::Url::parse(&url).map_err(|_| INVALID)?;
            let mut response = sub.http_get(&address).await.map_err(|_| INVALID)?;
            if response.status() != reqwest::StatusCode::OK
                || response.content_length().is_some_and(|n| n > limit as u64)
            {
                return Err(INVALID.into());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| INVALID)? {
                if chunk.len() > limit - bytes.len() {
                    return Err(INVALID.into());
                }
                bytes.extend_from_slice(&chunk);
            }
            remaining -= bytes.len();
            let body = String::from_utf8(bytes).map_err(|_| INVALID)?;
            result.0.insert(
                name,
                Resource {
                    url,
                    body,
                    fetched_at: now.unwrap_or_else(super::subscription::now),
                },
            );
        }
        Ok(result)
    }
    pub(super) fn bodies(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, r)| (name.as_str(), r.body.as_str()))
    }
    pub(super) fn nodes(
        &self,
        sub: &Subscription,
        profile: &Profile,
    ) -> Result<BTreeMap<String, Vec<Node>>, String> {
        let specs = authorized(sub, profile)?;
        if self.0.len() != specs.len() {
            return Err(INVALID.into());
        }
        let mut nodes = BTreeMap::new();
        let mut total = 0;
        let mut count = 0;
        for (name, spec) in specs {
            let resource = self.0.get(&name).ok_or(INVALID)?;
            total += resource.body.len();
            if spec.url != resource.url || resource.body.len() > LIMIT || total > TOTAL {
                return Err(INVALID.into());
            }
            let entries = parse_nodes(resource.body.as_bytes()).map_err(|_| INVALID)?;
            count += entries.len();
            super::subscription::validate_count(count).map_err(|_| INVALID)?;
            nodes.insert(name, entries);
        }
        Ok(nodes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    fn setup(url: &str) -> (Subscription, Profile) {
        let sub=serde_json::from_value(serde_json::json!({"name":"test","url":"https://example.org/feed","interval_secs":60,"node_provider_urls":[url]})).unwrap();
        let profile = Profile::parse(
            format!(
                "proxy-providers:
  pool: {{type: http, url: '{url}'}}
  forbidden: {{type: file, url: file:///secret}}"
            )
            .as_bytes(),
        )
        .unwrap();
        (sub, profile)
    }
    async fn fetch(response: &str) -> Result<(NodeSources, Subscription, Profile), String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/secret", listener.local_addr().unwrap());
        let (sub, profile) = setup(&url);
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 1024];
            let len = stream.read(&mut buf).await.unwrap();
            assert!(buf[..len].starts_with(b"GET /secret "));
            stream.write_all(response.as_bytes()).await.unwrap();
        };
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(server, NodeSources::fetch(&sub, &profile)).1
        })
        .await
        .unwrap()?;
        Ok((result, sub, profile))
    }
    #[test]
    fn only_authorized_providers_count_toward_refresh_limit() {
        let url = "https://example.org/pool";
        let (sub, _) = setup(url);
        let sources = NodeSources::default();
        let profile = |other: &str, count: usize| {
            let mut yaml = String::from("proxy-providers:\n");
            for i in 0..count {
                yaml.push_str(&format!("  p{i}: {{type: http, url: {other}}}\n"));
            }
            yaml.push_str(&format!("  pool: {{type: http, url: {url}, interval: 60}}"));
            Profile::parse(yaml.as_bytes()).unwrap()
        };
        let mixed = profile("https://example.org/ignored", 33);
        assert_eq!(sources.next_delay(&mixed, &sub, 0).unwrap(), Some(0));
        assert!(sources.nodes(&sub, &mixed).is_err());
        assert_eq!(
            sources.next_delay(&profile(url, 31), &sub, 0).unwrap(),
            Some(0)
        );
        assert!(sources.next_delay(&profile(url, 32), &sub, 0).is_err());
    }
    #[test]
    fn provider_fields_are_strict_only_for_authorized_urls() {
        let url = "https://example.org/pool";
        let (mut sub, _) = setup(url);
        let other = "https://example.org/other";
        for fields in ["type: file", "type: http, interval: bad"] {
            let yaml = format!(
                "proxy-providers:\n  other: {{{fields}, url: {other}}}\n  pool: {{type: http, url: {url}, interval: 60}}"
            );
            let profile = Profile::parse(yaml.as_bytes()).unwrap();
            let sources = NodeSources::default();
            assert_eq!(sources.next_delay(&profile, &sub, 0).unwrap(), Some(0));
            sub.node_provider_urls.push(other.into());
            assert!(sources.next_delay(&profile, &sub, 0).is_err());
            sub.node_provider_urls.pop();
        }
    }
    #[tokio::test]
    async fn cache_requires_current_authorization_and_valid_payload() {
        let (snapshot,mut sub,profile)=fetch("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nproxies:\n  - {type: ss, name: a, server: localhost, port: 123, cipher: aes-128-gcm, password: example}\nproxy-providers:\n  nested: {type: http, url: http://localhost/}").await.unwrap();
        let mut cache: NodeSources =
            serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        let entries = cache.nodes(&sub, &profile).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries["pool"][0].name, "a");
        sub.node_provider_urls.clear();
        assert!(cache.nodes(&sub, &profile).is_err());
        assert!(
            NodeSources::fetch(&sub, &profile)
                .await
                .unwrap()
                .0
                .is_empty()
        );
        let (other, other_profile) = setup("https://example.org/changed");
        assert!(cache.nodes(&other, &other_profile).is_err());
        cache.0.get_mut("pool").unwrap().url = other.node_provider_urls[0].clone();
        for body in ["[]".to_string(), " ".repeat(LIMIT + 1)] {
            cache.0.get_mut("pool").unwrap().body = body;
            assert!(cache.nodes(&other, &other_profile).is_err());
        }
    }
    #[tokio::test]
    async fn refresh_only_due_sources_and_recheck_authorization() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/fresh", listener.local_addr().unwrap());
        let (mut sub, default_profile) = setup(&url);
        let fixed = "http://127.0.0.1:1/fixed";
        sub.node_provider_urls.push(fixed.into());
        let profile=Profile::parse(format!("proxy-providers:\n  pool: {{type: http, url: '{url}', interval: 1}}\n  fixed: {{type: http, url: '{fixed}'}}").as_bytes()).unwrap();
        let mut old = NodeSources::default();
        for (name, address) in [("pool", url.as_str()), ("fixed", fixed)] {
            old.0.insert(
                name.into(),
                Resource {
                    url: address.into(),
                    body: "previous".into(),
                    fetched_at: 100,
                },
            );
        }
        assert_eq!(old.next_delay(&default_profile, &sub, 160).unwrap(), None);
        assert_eq!(old.next_delay(&profile, &sub, 159).unwrap(), Some(1));
        assert_eq!(old.next_delay(&profile, &sub, 160).unwrap(), Some(0));
        assert!(old.refresh_due(&sub, &profile, 159).await.unwrap() == old);
        let server = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req = [0; 10];
            socket.read_exact(&mut req).await.unwrap();
            assert_eq!(&req, b"GET /fresh");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew")
                .await
                .unwrap()
        };
        let next = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(server, old.refresh_due(&sub, &profile, 160)).1
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(next.0["pool"].body, "new");
        assert_eq!(next.0["pool"].fetched_at, 160);
        assert_eq!(next.0["fixed"].fetched_at, 100);
        assert_eq!(next.next_delay(&profile, &sub, 160).unwrap(), Some(60));
        sub.node_provider_urls.remove(0);
        assert_eq!(next.next_delay(&profile, &sub, 221).unwrap(), None);
        assert_eq!(
            next.refresh_due(&sub, &profile, 221).await.unwrap().0.len(),
            1
        );
    }
    #[tokio::test]
    async fn retained_resources_count_towards_budget() {
        let url = "http://127.0.0.1:1/source";
        let (sub, _) = setup(url);
        let mut old = NodeSources::default();
        let mut text = String::from("proxy-providers:\n");
        for i in 0..4 {
            let name = format!("p{i}");
            text.push_str(&format!("  {name}: {{type: http, url: '{url}'}}\n"));
            old.0.insert(
                name,
                Resource {
                    url: url.into(),
                    body: " ".repeat(LIMIT),
                    fetched_at: 10,
                },
            );
        }
        let profile = Profile::parse(text.as_bytes()).unwrap();
        assert!(old.refresh_due(&sub, &profile, 15).await.is_err());
    }
    #[tokio::test]
    async fn rejects_unsafe_redirect_and_oversize() {
        for response in [
            "302 Found",
            "302 Found\r\nLocation: http://localhost:0/secret",
            "302 Found\r\nLocation: file:///secret",
            "302 Found\r\nLocation: http://user:pass@localhost/secret",
            "302 Found\r\nLocation: http://localhost/secret#fragment",
            "302 Found\r\nLocation: /one\r\nLocation: /two",
            "302 Found\r\nLocation: ftp://localhost/secret",
            "200 OK\r\nContent-Length: 1048577",
        ] {
            assert_eq!(
                fetch(&format!("HTTP/1.1 {response}\r\nConnection: close\r\n\r\n"))
                    .await
                    .err()
                    .as_deref(),
                Some(INVALID),
                "{response}"
            );
        }
    }

    #[tokio::test]
    async fn follows_bounded_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/secret");
        let (sub, profile) = setup(&url);
        let serving = crate::proxy::subscription::test_support::serve_http(
            &listener,
            vec![
                "HTTP/1.1 301 Moved Permanently\r\nLocation: /pool\r\nConnection: close\r\n\r\n"
                    .to_owned(),
                format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nproxies:\n  - {{type: ss, name: a, server: localhost, port: 123, cipher: aes-128-gcm, password: example}}\nproxy-providers:\n  nested: {{type: http, url: http://localhost/}}"
                ),
            ],
        );
        let (requests, result) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(serving, NodeSources::fetch(&sub, &profile))
        })
        .await
        .unwrap();
        assert!(!result.unwrap().0["pool"].body.is_empty());
        assert_eq!(
            requests
                .iter()
                .map(|request| request.lines().next().unwrap())
                .collect::<Vec<_>>(),
            ["GET /secret HTTP/1.1", "GET /pool HTTP/1.1"]
        );
    }

    #[tokio::test]
    async fn stops_after_three_redirect_hops() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/secret");
        let (sub, profile) = setup(&url);
        let serving = crate::proxy::subscription::test_support::serve_http(
            &listener,
            (1..=4)
                .map(|next| {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: /hop{next}\r\nConnection: close\r\n\r\n"
                    )
                })
                .collect(),
        );
        let (requests, result) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(serving, NodeSources::fetch(&sub, &profile))
        })
        .await
        .unwrap();
        assert_eq!(result.err().as_deref(), Some(INVALID));
        assert_eq!(requests.len(), 4);
    }
}
