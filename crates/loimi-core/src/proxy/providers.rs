//! Only locally authorized provider URLs can be downloaded.
use super::{profile::Profile, subscription::Subscription};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
const LIMIT: usize = 1024 * 1024;
const TOTAL: usize = 3 * LIMIT;
const INVALID: &str = "invalid rule provider";
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Providers(BTreeMap<String, Resource>);
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredResource")]
struct Resource {
    body: String,
    fetched_at: u64,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredResource {
    Timed { body: String, fetched_at: u64 },
    Body(String),
}
impl From<StoredResource> for Resource {
    fn from(value: StoredResource) -> Self {
        match value {
            StoredResource::Timed { body, fetched_at } => Self { body, fetched_at },
            StoredResource::Body(body) => Self {
                body,
                fetched_at: 0,
            },
        }
    }
}
#[derive(Deserialize)]
struct Spec {
    url: String,
    r#type: String,
    behavior: String,
    format: Option<String>,
    #[serde(default)]
    interval: u64,
}
fn specs(profile: &Profile) -> Result<BTreeMap<String, Spec>, String> {
    let mut out = BTreeMap::new();
    if let Some(section) = profile.section("rule-providers") {
        for (name, value) in section.as_mapping().ok_or(INVALID)? {
            let name = name.as_str().ok_or(INVALID)?;
            if out.len() >= 32 || name.is_empty() {
                return Err(INVALID.into());
            }
            let spec: Spec = serde_yaml_ng::from_value(value.clone()).map_err(|_| INVALID)?;
            out.insert(name.to_owned(), spec);
        }
    }
    Ok(out)
}
fn check(spec: &Spec) -> Result<reqwest::Url, String> {
    let u = reqwest::Url::parse(&spec.url).map_err(|_| INVALID)?;
    if spec.interval > 31_536_000
        || spec.r#type != "http"
        || !matches!(spec.behavior.as_str(), "domain" | "ipcidr" | "classical")
        || !matches!(spec.format.as_deref(), None | Some("text" | "yaml"))
        || !matches!(u.scheme(), "https" | "http")
        || u.host().is_none()
        || u.fragment().is_some()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port() == Some(0)
        || spec.url.contains(char::is_control)
    {
        return Err(INVALID.into());
    }
    Ok(u)
}
impl Providers {
    pub fn validate(&self, profile: &Profile, allowed: &[String]) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let specs = specs(profile)?;
        let mut total = 0;
        for (name, resource) in &self.0 {
            let body = &resource.body;
            let spec = specs.get(name).ok_or(INVALID)?;
            check(spec)?;
            total += body.len();
            if !allowed.contains(&spec.url) || body.len() > LIMIT || total > TOTAL {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }
    pub(super) fn entries(
        &self,
        profile: &Profile,
    ) -> Result<Vec<(String, String, Vec<String>)>, String> {
        if self.0.is_empty() {
            return Ok(vec![]);
        }
        let specs = specs(profile)?;
        let mut out = Vec::new();
        for (name, resource) in &self.0 {
            let body = &resource.body;
            let spec = specs.get(name).ok_or(INVALID)?;
            check(spec)?;
            #[derive(Deserialize)]
            struct Payload {
                payload: Vec<String>,
            }
            let items = if spec.format.as_deref() == Some("text") {
                body.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with(['#', ';']))
                    .map(str::to_owned)
                    .collect()
            } else {
                serde_yaml_ng::from_str::<Payload>(body)
                    .map_err(|_| INVALID)?
                    .payload
            };
            if items.is_empty()
                || items.len() > 50000
                || items.iter().any(|s| s.len() > 1024 || s.trim().is_empty())
            {
                return Err(INVALID.into());
            }
            out.push((name.clone(), spec.behavior.clone(), items));
        }
        Ok(out)
    }
}
pub(super) async fn fetch(
    sub: &Subscription,
    profile: &Profile,
    allowed: &[String],
) -> Result<Providers, String> {
    Providers::default()
        .update(sub, profile, allowed, None)
        .await
}
impl Providers {
    fn delay(&self, name: &str, spec: &Spec, now: u64) -> Option<u64> {
        if spec.interval == 0 {
            return None;
        }
        let age = self
            .0
            .get(name)
            .map_or(u64::MAX, |resource| now.saturating_sub(resource.fetched_at));
        Some(spec.interval.max(60).saturating_sub(age))
    }
    pub(super) fn next_delay(
        &self,
        profile: &Profile,
        allowed: &[String],
        now: u64,
    ) -> Result<Option<u64>, String> {
        if allowed.is_empty() {
            return Ok(None);
        }
        let mut next = None;
        for (name, spec) in specs(profile)? {
            if !allowed.contains(&spec.url) {
                continue;
            }
            check(&spec)?;
            if let Some(delay) = self.delay(&name, &spec, now) {
                next = Some(next.map_or(delay, |d: u64| d.min(delay)));
            }
        }
        Ok(next)
    }
    /// Build a replacement snapshot. Never mutate a live rule set on download failure.
    pub(super) async fn refresh_due(
        &self,
        sub: &Subscription,
        profile: &Profile,
        now: u64,
    ) -> Result<Self, String> {
        self.update(sub, profile, &sub.provider_urls, Some(now))
            .await
    }
    async fn update(
        &self,
        sub: &Subscription,
        profile: &Profile,
        allowed: &[String],
        now: Option<u64>,
    ) -> Result<Self, String> {
        let mut result = Providers::default();
        if allowed.is_empty() {
            return Ok(result);
        }
        let mut total = 0;
        for (name, spec) in specs(profile)? {
            if !allowed.contains(&spec.url) {
                continue;
            }
            let url = check(&spec)?;
            if let Some(now) = now
                && self.delay(&name, &spec, now) != Some(0)
                && let Some(resource) = self.0.get(&name)
            {
                total += resource.body.len();
                if total > TOTAL {
                    return Err(INVALID.into());
                }
                result.0.insert(name, resource.clone());
                continue;
            }
            let mut builder = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .user_agent(concat!("Loimi/", env!("CARGO_PKG_VERSION")));
            if let Some(device) = &sub.interface {
                builder = builder.interface(device);
                if let Some(host) = url.domain() {
                    let addresses = super::egress::resolve(
                        host,
                        url.port_or_known_default().ok_or(INVALID)?,
                        Some(device),
                        sub.resolver,
                    )
                    .await
                    .map_err(|_| INVALID)?;
                    builder = builder.resolve_to_addrs(host, &addresses);
                }
            }
            let mut response = builder
                .build()
                .map_err(|_| INVALID)?
                .get(url)
                .send()
                .await
                .map_err(|_| INVALID)?;
            if response.status() != reqwest::StatusCode::OK
                || response.content_length().is_some_and(|n| n > LIMIT as u64)
            {
                return Err(INVALID.into());
            }
            let mut data = Vec::new();
            while let Some(part) = response.chunk().await.map_err(|_| INVALID)? {
                total += part.len();
                if total > TOTAL || part.len() > LIMIT - data.len() {
                    return Err(INVALID.into());
                }
                data.extend_from_slice(&part);
            }
            result.0.insert(
                name,
                Resource {
                    body: String::from_utf8(data).map_err(|_| INVALID)?,
                    fetched_at: now.unwrap_or_else(super::subscription::now),
                },
            );
        }
        result.entries(profile)?;
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::{
        policy::{Action, Network},
        remote_rules::RemoteRules,
    };
    fn profile(url: &str, behavior: &str) -> Profile {
        Profile::parse(format!("rule-providers:\n  test: {{type: http, url: '{url}', behavior: {behavior}}}\nrules: ['RULE-SET,test,DIRECT', 'MATCH,REJECT']").as_bytes()).unwrap()
    }
    #[test]
    fn undated_cache_is_due_and_requires_authorization() {
        let url = "https://example.org/rules".to_owned();
        let p = profile(&url, "domain");
        let cached: Providers =
            serde_json::from_str(r#"{"test":"payload: [example.org]"}"#).unwrap();
        assert_eq!(cached.0["test"].fetched_at, 0);
        assert!(cached.validate(&p, &[]).is_err());
        cached.validate(&p, &[url]).unwrap();
    }
    #[test]
    fn cache_authorization_and_match() {
        let url = "https://example.org/rules".to_string();
        for (kind, rule) in [
            ("domain", "+.example.com"),
            ("classical", "DST-PORT,443"),
            ("ipcidr", "192.0.2.0/24"),
        ] {
            let p = profile(&url, kind);
            let data = Providers(BTreeMap::from([(
                "test".into(),
                Resource {
                    body: format!("payload: ['{rule}']"),
                    fetched_at: 0,
                },
            )]));
            let data: Providers =
                serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
            assert!(data.validate(&p, &[]).is_err());
            data.validate(&p, std::slice::from_ref(&url)).unwrap();
            let rules = RemoteRules::compile_with(&p, &[], &[], &data).unwrap();
            assert_eq!(rules.unresolved(), 0);
            assert_eq!(rules.needs_domain(), kind == "domain");
            let route = |dst: &str, d| {
                rules.route(
                    Network::Tcp,
                    "127.0.0.1:1".parse().unwrap(),
                    dst.parse().unwrap(),
                    Some(d),
                )
            };
            assert_eq!(
                route("192.0.2.1:443", "sub.example.com"),
                Some(&Action::Direct)
            );
            assert_eq!(
                route("192.0.3.1:80", "noexample.com"),
                Some(&Action::Reject)
            );
        }
    }
    #[tokio::test]
    async fn independent_intervals_and_atomic_failure() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/a", listener.local_addr().unwrap());
        let profile=Profile::parse(format!("rule-providers:\n  a: {{type: http, behavior: domain, url: {url}, interval: 1}}\n  b: {{type: http, behavior: domain, url: {url}/b, interval: 120}}\n  c: {{type: http, behavior: domain, url: {url}/c, interval: 60}}").as_bytes()).unwrap();
        let sub:Subscription=serde_json::from_value(serde_json::json!({"name":"test","url":url,"provider_urls":[url,format!("{url}/b")],"interval_secs":600})).unwrap();
        let original = Providers(
            ["a", "b"]
                .into_iter()
                .map(|k| {
                    (
                        k.into(),
                        Resource {
                            body: "payload: [old.example]".into(),
                            fetched_at: 100,
                        },
                    )
                })
                .collect(),
        );
        let delay = |now| {
            original
                .next_delay(&profile, &sub.provider_urls, now)
                .unwrap()
        };
        assert_eq!(delay(90), Some(60));
        assert_eq!(delay(159), Some(1));
        assert_eq!(delay(160), Some(0));
        assert_eq!(original.next_delay(&profile, &[], 160).unwrap(), None);
        assert!(original.refresh_due(&sub, &profile, 159).await.unwrap() == original);
        for body in ["payload: []", "payload: [new.example]"] {
            let serve = async {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut req = Vec::new();
                while !req.ends_with(b"\r\n\r\n") {
                    req.push(s.read_u8().await.unwrap());
                }
                assert!(req.starts_with(b"GET /a "));
                s.write_all(
                    format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}").as_bytes(),
                )
                .await
                .unwrap();
            };
            let (_, result) = tokio::join!(serve, original.refresh_due(&sub, &profile, 160));
            assert_eq!(original.0["a"].body, "payload: [old.example]");
            if body.contains("new") {
                let refreshed = result.unwrap();
                assert_eq!(refreshed.0["a"].body, body);
                assert_eq!(refreshed.0["b"].fetched_at, 100);
                assert_eq!(
                    refreshed
                        .next_delay(&profile, &sub.provider_urls, 160)
                        .unwrap(),
                    Some(60)
                );
            } else {
                assert!(result.is_err());
            }
        }
    }
    #[tokio::test]
    async fn local_download_and_redirect_rejection() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/private", server.local_addr().unwrap());
        let p = profile(&url, "domain");
        let sub: Subscription =
            serde_json::from_value(serde_json::json!({"name":"test","url":url,"interval_secs":60}))
                .unwrap();
        let denied = fetch(&sub, &p, &[format!("{url}-other")]).await.unwrap();
        assert!(denied.0.is_empty());
        for response in [
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\npayload: [example.com]",
            "HTTP/1.1 302 Found\r\nLocation: /private\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n",
        ] {
            let serve = async {
                let (mut stream, _) = server.accept().await.unwrap();
                let mut buf = [0; 2048];
                assert!(stream.read(&mut buf).await.unwrap() > 0);
                stream.write_all(response.as_bytes()).await.unwrap();
            };
            let (_, result) = tokio::join!(serve, fetch(&sub, &p, std::slice::from_ref(&url)));
            assert_eq!(result.is_ok(), response.contains("payload"));
        }
    }
}
