//! Only locally authorized provider URLs can be downloaded.
use super::{profile::Profile, subscription::Subscription};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
fn authorized_specs(
    profile: &Profile,
    allowed: &[String],
) -> Result<BTreeMap<String, Spec>, String> {
    if allowed.is_empty() {
        return Ok(BTreeMap::new());
    }
    specs(profile, |_, url| allowed.iter().any(|item| item == url))
}
fn specs(
    profile: &Profile,
    include: impl Fn(Option<&str>, &str) -> bool,
) -> Result<BTreeMap<String, Spec>, String> {
    let mut out = BTreeMap::new();
    if let Some(section) = profile.section("rule-providers") {
        for (name, value) in section.as_mapping().ok_or(INVALID)? {
            let Some(url) = value.get("url").and_then(|url| url.as_str()) else {
                continue;
            };
            if !include(name.as_str(), url) {
                continue;
            }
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
    pub(super) fn bodies(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, r)| (name.as_str(), r.body.as_str()))
    }
    pub fn validate(&self, profile: &Profile, allowed: &[String]) -> Result<(), String> {
        let specs = authorized_specs(profile, allowed)?;
        if self.0.len() != specs.len() {
            return Err(INVALID.into());
        }
        let mut total = 0;
        for (name, resource) in &self.0 {
            let body = &resource.body;
            let spec = specs.get(name).ok_or(INVALID)?;
            check(spec)?;
            total += body.len();
            if body.len() > LIMIT || total > TOTAL {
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
        let specs = specs(profile, |name, _| {
            name.is_some_and(|name| self.0.contains_key(name))
        })?;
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
                    .take(50_001)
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
        for (name, spec) in authorized_specs(profile, allowed)? {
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
        let mut remaining = TOTAL;
        let mut pending = Vec::new();
        // Reserve retained bytes before issuing requests, regardless of name order.
        for (name, spec) in authorized_specs(profile, allowed)? {
            let url = check(&spec)?;
            if let Some(now) = now
                && self.delay(&name, &spec, now) != Some(0)
                && let Some(resource) = self.0.get(&name)
            {
                if resource.body.len() > LIMIT {
                    return Err(INVALID.into());
                }
                remaining = remaining.checked_sub(resource.body.len()).ok_or(INVALID)?;
                result.0.insert(name, resource.clone());
            } else {
                pending.push((name, url));
            }
        }
        for (name, url) in pending {
            let limit = remaining.min(LIMIT);
            if limit == 0 {
                return Err(INVALID.into());
            }
            let mut response = sub.http_get(&url).await.map_err(|_| INVALID)?;
            if response.status() != reqwest::StatusCode::OK
                || response.content_length().is_some_and(|n| n > limit as u64)
            {
                return Err(INVALID.into());
            }
            let mut data = Vec::new();
            while let Some(part) = response.chunk().await.map_err(|_| INVALID)? {
                if part.len() > limit - data.len() {
                    return Err(INVALID.into());
                }
                data.extend_from_slice(&part);
            }
            remaining -= data.len();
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
    #[tokio::test]
    async fn retained_rules_reduce_download_budget_before_reading_body() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
            time::{Duration, timeout},
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/rules", listener.local_addr().unwrap());
        let sub: Subscription=serde_json::from_value(serde_json::json!({"name":"feed","url":"https://example.invalid/feed","interval_secs":3600,"provider_urls":[url]})).unwrap();
        let mut yaml = String::from("rule-providers:\n");
        let mut old = Providers::default();
        for name in ["a", "b", "c", "d"] {
            let interval = if name == "a" { 60 } else { 0 };
            yaml.push_str(&format!("  {name}: {{type: http, url: {url}, behavior: domain, format: text, interval: {interval}}}\n"));
            let len = match name {
                "a" => 16,
                "b" => LIMIT - 16,
                _ => LIMIT,
            };
            old.0.insert(
                name.into(),
                Resource {
                    body: format!("a.test{}", " ".repeat(len - 6)),
                    fetched_at: 1,
                },
            );
        }
        let profile = Profile::parse(yaml.as_bytes()).unwrap();
        old.validate(&profile, &sub.provider_urls).unwrap();
        for (response, valid) in [
            ("Content-Length: 17\r\n\r\n", false),
            (
                "Transfer-Encoding: chunked\r\n\r\n10\r\nabcdefghijklmnop\r\n1\r\nq\r\n",
                false,
            ),
            ("Content-Length: 16\r\n\r\nabcdefghijklmnop", true),
        ] {
            let peer = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 1024];
                assert!(socket.read(&mut buf).await.unwrap() > 0);
                socket
                    .write_all(format!("HTTP/1.1 200 OK\r\n{response}").as_bytes())
                    .await
                    .unwrap();
                socket
            };
            let request = old.refresh_due(&sub, &profile, 61);
            let (_socket, result) = timeout(Duration::from_secs(2), async {
                tokio::join!(peer, request)
            })
            .await
            .expect("must stop reading once the remaining budget is exceeded");
            if valid {
                assert_eq!(result.unwrap().0["a"].body, "abcdefghijklmnop");
            } else {
                assert_eq!(result.err().as_deref(), Some(INVALID));
            }
            assert_eq!(old.0["a"].fetched_at, 1);
        }
    }
    #[test]
    fn only_authorized_rules_count_toward_provider_limit() {
        let url = "https://example.org/rules".to_owned();
        let other = "https://example.org/other".to_owned();
        let mut yaml = String::from("rule-providers:\n");
        for i in 0..33 {
            yaml.push_str(&format!(
                "  p{i}: {{type: http, url: {other}, behavior: domain}}\n"
            ));
        }
        let cached: Providers =
            serde_json::from_str(r#"{"test":"payload: [example.org]"}"#).unwrap();
        assert!(
            cached
                .validate(
                    &Profile::parse(yaml.as_bytes()).unwrap(),
                    std::slice::from_ref(&url)
                )
                .is_err()
        );
        yaml.push_str(&format!(
            "  test: {{type: http, url: {url}, behavior: domain, interval: 60}}\n"
        ));
        let p = Profile::parse(yaml.as_bytes()).unwrap();
        let allowed = std::slice::from_ref(&url);
        assert_eq!(cached.next_delay(&p, allowed, 100).unwrap(), Some(0));
        cached.validate(&p, allowed).unwrap();
        assert_eq!(cached.entries(&p).unwrap().len(), 1);
        assert!(cached.next_delay(&p, &[other], 100).is_err());
    }
    #[test]
    fn only_authorized_rules_require_valid_fields() {
        let url = "https://example.org/rules".to_owned();
        let p = Profile::parse(
            b"rule-providers:
  bad: {type: http, url: https://example.org/bad, behavior: domain, interval: []}
  test: {type: http, url: https://example.org/rules, behavior: domain, interval: 60}",
        )
        .unwrap();
        let cached: Providers =
            serde_json::from_str(r#"{"test":"payload: [example.org]"}"#).unwrap();
        let allowed = &[url];
        assert_eq!(cached.next_delay(&p, allowed, 100).unwrap(), Some(0));
        cached.validate(&p, allowed).unwrap();
        assert_eq!(cached.entries(&p).unwrap().len(), 1);
        assert!(
            cached
                .next_delay(&p, &["https://example.org/bad".into()], 100)
                .is_err()
        );
    }
    #[test]
    fn cached_rules_must_cover_exactly_the_authorized_declarations() {
        let p = Profile::parse(b"rule-providers:\n  a: {type: http, behavior: domain, url: https://example.org/a}\n  b: {type: http, behavior: domain, url: https://example.org/b}").unwrap();
        let grants = [
            "https://example.org/a".to_owned(),
            "https://example.org/b".to_owned(),
        ];
        let partial: Providers = serde_json::from_str(r#"{"a":"payload: [example.org]"}"#).unwrap();
        partial.validate(&p, &grants[..1]).unwrap();
        assert!(partial.validate(&p, &grants).is_err());
        assert!(partial.validate(&p, &grants[1..]).is_err());
        let empty = Providers::default();
        assert!(empty.validate(&p, &grants).is_err());
        empty.validate(&p, &[]).unwrap();
        empty
            .validate(&p, &["https://example.org/unused".into()])
            .unwrap();
        let inert = Profile::parse(b"rule-providers: invalid").unwrap();
        empty.validate(&inert, &[]).unwrap();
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
    async fn local_download_and_redirect_policy() {
        use tokio::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/private", server.local_addr().unwrap());
        let p = profile(&url, "domain");
        let sub: Subscription =
            serde_json::from_value(serde_json::json!({"name":"test","url":url,"interval_secs":60}))
                .unwrap();
        let denied = fetch(&sub, &p, &[format!("{url}-other")]).await.unwrap();
        assert!(denied.0.is_empty());

        let run = |responses: Vec<String>| async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/private", listener.local_addr().unwrap());
            let p = profile(&url, "domain");
            let sub: Subscription = serde_json::from_value(
                serde_json::json!({"name":"test","url":url,"interval_secs":60}),
            )
            .unwrap();
            let serving =
                crate::proxy::subscription::test_support::serve_http(&listener, responses);
            let (requests, result) =
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    tokio::join!(serving, fetch(&sub, &p, std::slice::from_ref(&url)))
                })
                .await
                .unwrap();
            (requests, result)
        };

        let payload = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\npayload: [example.com]";
        let (requests, result) = run(vec![payload.into()]).await;
        assert_eq!(result.unwrap().0["test"].body, "payload: [example.com]");
        assert_eq!(requests[0].lines().next(), Some("GET /private HTTP/1.1"));

        let (requests, result) = run(vec![
            "HTTP/1.1 302 Found\r\nLocation: /moved\r\nConnection: close\r\n\r\n".into(),
            payload.into(),
        ])
        .await;
        assert_eq!(result.unwrap().0["test"].body, "payload: [example.com]");
        assert_eq!(
            requests
                .iter()
                .map(|request| request.lines().next().unwrap())
                .collect::<Vec<_>>(),
            ["GET /private HTTP/1.1", "GET /moved HTTP/1.1"]
        );

        for location in [
            "file:///secret",
            "http://user:pass@127.0.0.1/secret",
            "http://127.0.0.1/secret#fragment",
            "//user:pass@127.0.0.1/secret",
        ] {
            let (requests, result) = run(vec![format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nConnection: close\r\n\r\n"
            )])
            .await;
            assert_eq!(result.err().as_deref(), Some(INVALID), "{location}");
            assert_eq!(requests.len(), 1, "{location}");
        }

        let (requests, result) = run(vec![
            "HTTP/1.1 302 Found\r\nLocation: /one\r\nLocation: /two\r\nConnection: close\r\n\r\n"
                .into(),
        ])
        .await;
        assert_eq!(result.err().as_deref(), Some(INVALID));
        assert_eq!(requests.len(), 1);

        let redirects: Vec<String> = (1..=4)
            .map(|next| {
                format!("HTTP/1.1 302 Found\r\nLocation: /hop{next}\r\nConnection: close\r\n\r\n")
            })
            .collect();
        let (requests, result) = run(redirects).await;
        assert_eq!(result.err().as_deref(), Some(INVALID));
        assert_eq!(requests.len(), 4);

        let (requests, result) = run(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n".into(),
        ])
        .await;
        assert_eq!(result.err().as_deref(), Some(INVALID));
        assert_eq!(requests.len(), 1);
    }
}
