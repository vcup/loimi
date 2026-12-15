//! Node provider snapshots are inert until the current local allowlist is checked.
use super::{
    profile::Profile,
    subscription::{Subscription, parse_nodes},
    transport::Node,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
const LIMIT: usize = 1 << 20;
const TOTAL: usize = 3 * LIMIT;
const INVALID: &str = "invalid node provider";
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NodeSources(BTreeMap<String, Resource>);
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Resource {
    url: String,
    body: String,
}
fn authorized(sub: &Subscription, profile: &Profile) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    if sub.node_provider_urls.is_empty() {
        return Ok(out);
    }
    let Some(section) = profile.section("proxy-providers") else {
        return Ok(out);
    };
    let specs = section.as_mapping().ok_or(INVALID)?;
    if specs.len() > 32 {
        return Err(INVALID.into());
    }
    for (name, spec) in specs {
        let Some(url) = spec.get("url").and_then(|s| s.as_str()) else {
            continue;
        };
        if !sub.node_provider_urls.iter().any(|a| a == url) {
            continue;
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
        out.insert(name.to_owned(), url.to_owned());
    }
    Ok(out)
}
impl NodeSources {
    pub(super) async fn fetch(sub: &Subscription, profile: &Profile) -> Result<Self, String> {
        let mut result = Self::default();
        let mut remaining = TOTAL;
        for (name, url) in authorized(sub, profile)? {
            let limit = remaining.min(LIMIT);
            if limit == 0 {
                return Err(INVALID.into());
            }
            let address = reqwest::Url::parse(&url).map_err(|_| INVALID)?;
            let mut builder = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .user_agent(concat!("Loimi/", env!("CARGO_PKG_VERSION")));
            if let Some(device) = &sub.interface {
                builder = builder.interface(device);
                if let Some(host) = address.domain() {
                    let ips = super::egress::resolve(
                        host,
                        address.port_or_known_default().ok_or(INVALID)?,
                        Some(device),
                        sub.resolver,
                    )
                    .await
                    .map_err(|_| INVALID)?;
                    builder = builder.resolve_to_addrs(host, &ips);
                }
            }
            let mut response = builder
                .build()
                .map_err(|_| INVALID)?
                .get(address)
                .send()
                .await
                .map_err(|_| INVALID)?;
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
            result.0.insert(name, Resource { url, body });
        }
        Ok(result)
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
        for (name, url) in specs {
            let resource = self.0.get(&name).ok_or(INVALID)?;
            total += resource.body.len();
            if url != resource.url || resource.body.len() > LIMIT || total > TOTAL {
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
    async fn rejects_redirect_and_oversize() {
        for response in [
            "302 Found\r\nLocation: http://localhost/secret",
            "200 OK\r\nContent-Length: 1048577",
        ] {
            assert_eq!(
                fetch(&format!("HTTP/1.1 {response}\r\nConnection: close\r\n\r\n"))
                    .await
                    .err()
                    .as_deref(),
                Some(INVALID)
            );
        }
    }
}
