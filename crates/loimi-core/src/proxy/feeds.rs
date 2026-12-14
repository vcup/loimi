//! Import external subscriptions without exposing payloads in diagnostics.
use super::transport::{Node, Protocol};
use base64::{Engine, engine::general_purpose::*};
use reqwest::Url;
use serde::Deserialize;
use std::collections::HashMap;

fn decode(s: &str) -> Option<String> {
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|e| e.decode(s).ok())
        .and_then(|v| String::from_utf8(v).ok())
}
pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Node>, String> {
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "invalid feed encoding")?
        .trim_start_matches('\u{feff}')
        .trim();
    let decoded = if !raw.contains(':') {
        decode(&raw.split_ascii_whitespace().collect::<String>())
    } else {
        None
    };
    let text = decoded.as_deref().unwrap_or(raw).trim();
    if text.is_empty() {
        return Err("empty subscription".into());
    }
    let result: Option<Vec<Node>> = if ["ss://", "STATUS=", "shadowsocks="]
        .iter()
        .any(|s| text.starts_with(s))
    {
        let mut lines = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .peekable();
        lines.next_if(|s| s.starts_with("STATUS="));
        lines
            .take(1025)
            .map(|line| {
                if line.starts_with("ss://") {
                    sip(line)
                } else {
                    quantumult(line)
                }
            })
            .collect()
    } else if text.starts_with('{') && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok() {
        serde_json::from_str::<ObjectFeed>(text)
            .ok()
            .and_then(|feed| match feed {
                ObjectFeed::Sip008 {
                    version: 1,
                    servers,
                } => servers.into_iter().map(Server::into_node).collect(),
                ObjectFeed::Sip008 { .. } => None,
                ObjectFeed::Clash(c) => c.proxies.into_iter().map(Proxy::into_node).collect(),
            })
    } else {
        serde_yaml_ng::from_str::<Clash>(text)
            .ok()
            .and_then(|c| c.proxies.into_iter().map(Proxy::into_node).collect())
    };
    let nodes = result.ok_or("invalid or unsupported subscription format")?;
    super::subscription::validate_count(nodes.len())?;
    Ok(nodes)
}
fn node(
    name: String,
    host: String,
    port: u16,
    method: &str,
    password: String,
    obfs_host: Option<String>,
) -> Option<Node> {
    if method != "aes-128-gcm" {
        return None;
    }
    Some(Node {
        name,
        host,
        port,
        protocol: Protocol::Shadowsocks,
        password: Some(password),
        username: None,
        interface: None,
        resolver: None,
        denied: Default::default(),
        obfs_host,
        udp: None,
        tfo: None,
    })
}
#[derive(Deserialize)]
#[serde(untagged)]
enum ObjectFeed {
    Sip008 { version: u32, servers: Vec<Server> },
    Clash(Clash),
}
#[derive(Deserialize)]
struct Server {
    server: String,
    server_port: u16,
    method: String,
    password: String,
    #[serde(default)]
    remarks: String,
    #[serde(default)]
    plugin: String,
    #[serde(default)]
    plugin_opts: String,
}
impl Server {
    fn into_node(self) -> Option<Node> {
        let host = self.server.trim_matches(['[', ']']).to_owned();
        let name = if !self.remarks.trim().is_empty() {
            self.remarks
        } else if host.contains(':') {
            format!("[{host}]:{}", self.server_port)
        } else {
            format!("{host}:{}", self.server_port)
        };
        let obfs_host = match (self.plugin.as_str(), self.plugin_opts.as_str()) {
            ("", "") => None,
            (plugin, opts) => Some(plugin_host(plugin, opts)?),
        };
        node(
            name,
            host,
            self.server_port,
            &self.method,
            self.password,
            obfs_host,
        )
    }
}
fn plugin_host(plugin: &str, opts: &str) -> Option<String> {
    if !matches!(plugin, "simple-obfs" | "obfs-local") {
        return None;
    }
    let mut opts = fields(opts.split(';'))?;
    let host = obfs(&mut opts)??;
    opts.is_empty().then_some(host)
}
#[derive(Deserialize)]
struct Clash {
    proxies: Vec<Proxy>,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Proxy {
    name: String,
    server: String,
    port: u16,
    cipher: Option<String>,
    username: Option<String>,
    password: Option<String>,
    tls: Option<bool>,
    udp: Option<bool>,
    tfo: Option<bool>,
    r#type: String,
    plugin: Option<String>,
    plugin_opts: Option<Options>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    mode: String,
    host: String,
}
impl Proxy {
    fn into_node(self) -> Option<Node> {
        if self.tls == Some(true) {
            return None;
        }
        if matches!(self.r#type.as_str(), "http" | "socks5")
            && self.plugin.is_none()
            && self.plugin_opts.is_none()
            && self.cipher.is_none()
        {
            return Some(Node {
                name: self.name,
                host: self.server,
                port: self.port,
                protocol: if self.r#type == "http" {
                    Protocol::Http
                } else {
                    Protocol::Socks5
                },
                username: self.username,
                password: self.password,
                interface: None,
                resolver: None,
                denied: Default::default(),
                udp: self.udp,
                tfo: self.tfo,
                obfs_host: None,
            });
        }
        if self.r#type != "ss" || self.username.is_some() {
            return None;
        }
        let host = match (self.plugin.as_deref(), self.plugin_opts) {
            (None, None) => None,
            (Some("obfs"), Some(opts)) if opts.mode == "http" => Some(opts.host),
            _ => return None,
        };
        let mut n = node(
            self.name,
            self.server,
            self.port,
            &self.cipher?,
            self.password?,
            host,
        )?;
        n.udp = self.udp;
        n.tfo = self.tfo;
        Some(n)
    }
}
fn fields<'a>(items: impl Iterator<Item = &'a str>) -> Option<HashMap<&'a str, &'a str>> {
    let mut values = HashMap::new();
    for item in items {
        let (k, v) = item.trim().split_once('=')?;
        if values.insert(k.trim(), v.trim()).is_some() {
            return None;
        }
    }
    Some(values)
}
fn obfs(values: &mut HashMap<&str, &str>) -> Option<Option<String>> {
    match (values.remove("obfs"), values.remove("obfs-host")) {
        (None, None) => Some(None),
        (Some("http"), Some(h)) => Some(Some(h.into())),
        _ => None,
    }
}
fn quantumult(line: &str) -> Option<Node> {
    let mut f = fields(line.split(','))?;
    let (host, port) = f.remove("shadowsocks")?.rsplit_once(':')?;
    let mut n = node(
        f.remove("tag")?.into(),
        host.trim_matches(['[', ']']).into(),
        port.parse().ok()?,
        f.remove("method")?,
        f.remove("password")?.into(),
        obfs(&mut f)?,
    )?;
    n.udp = f.remove("udp-relay").map(str::parse).transpose().ok()?;
    n.tfo = f.remove("fast-open").map(str::parse).transpose().ok()?;
    f.is_empty().then_some(n)
}
fn percent(s: &str) -> Option<String> {
    percent_encoding::percent_decode_str(s)
        .decode_utf8()
        .ok()
        .map(|v| v.into_owned())
}
fn sip(line: &str) -> Option<Node> {
    let url = Url::parse(line).ok()?;
    if url.password().is_some() || !matches!(url.path(), "" | "/") {
        return None;
    }
    let auth = decode(&percent(url.username())?)?;
    let (method, password) = auth.split_once(':')?;
    let mut obfs_host = None;
    for (k, v) in url.query_pairs() {
        if k != "plugin" || obfs_host.is_some() {
            return None;
        }
        let (plugin, opts) = v.split_once(';')?;
        obfs_host = Some(plugin_host(plugin, opts)?);
    }
    let label = percent(url.fragment().unwrap_or_default())?;
    let name = if label.trim().is_empty() {
        format!("{}:{}", url.host_str()?, url.port()?)
    } else {
        label
    };
    node(
        name,
        url.host_str()?.trim_matches(['[', ']']).into(),
        url.port()?,
        method,
        password.into(),
        obfs_host,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sip008_equivalent_and_atomic() {
        use serde_json::json;
        let s = json!({"server":"example.org","server_port":443,"method":"aes-128-gcm","password":"hidden","remarks":"edge","plugin":"obfs-local","plugin_opts":"obfs=http;obfs-host=mask.example"});
        let run = |v: serde_json::Value| parse(v.to_string().as_bytes());
        let auth = URL_SAFE_NO_PAD.encode("aes-128-gcm:hidden");
        let uri = format!(
            "ss://{auth}@example.org:443/?plugin=obfs-local%3Bobfs%3Dhttp%3Bobfs-host%3Dmask.example#edge"
        );
        assert_eq!(
            run(json!({"version":1,"servers":[s]})).unwrap(),
            parse(uri.as_bytes()).unwrap()
        );
        let plain = json!({"server":"2001:db8::1","server_port":1080,"method":"aes-128-gcm","password":"hidden"});
        let nodes = run(json!({"version":1,"servers":[plain]})).unwrap();
        assert_eq!(nodes[0].name, "[2001:db8::1]:1080");
        assert!(nodes[0].obfs_host.is_none());
        for invalid in [
            json!({"version":2,"servers":[s]}),
            json!({"version":1,"servers":[]}),
            json!({"servers":[s]}),
        ] {
            assert!(run(invalid).is_err());
        }
        for (key, bad) in [
            ("method", json!("unsupported")),
            ("plugin", json!("other")),
            ("plugin_opts", json!("obfs=tls")),
            ("server_port", json!(65536)),
        ] {
            let mut broken = s.clone();
            broken[key] = bad;
            assert!(
                !run(json!({"version":1,"servers":[s,broken]}))
                    .unwrap_err()
                    .contains("hidden")
            );
        }
    }
    #[test]
    fn formats() {
        let auth = URL_SAFE_NO_PAD.encode("aes-128-gcm:example");
        let uri = format!(
            "ss://{auth}@example.org:443/?plugin=simple-obfs%3Bobfs%3Dhttp%3Bobfs-host%3Dmask.example#test%201"
        );
        let status = format!("STATUS=ok\n{uri}");
        let quantum = "shadowsocks=example.org:443,method=aes-128-gcm,password=example,obfs=http,obfs-host=mask.example,fast-open=false,udp-relay=true,tag=test 1";
        let yaml = "proxies:\n  - {name: test 1, type: ss, server: example.org, port: 443, cipher: aes-128-gcm, password: example, plugin: obfs, plugin-opts: {mode: http, host: mask.example}}";
        let expected = parse(yaml.as_bytes()).unwrap();
        assert_eq!(expected[0].name, "test 1");
        assert_eq!(expected[0].host, "example.org");
        assert_eq!(expected[0].obfs_host.as_deref(), Some("mask.example"));
        for bad in [
            yaml.replace("mode: http", "mode: http, unknown: true"),
            uri.replace("#test", "%3Bunknown%3Dtrue#test"),
            quantum.replace("tag=", "unknown=true,tag="),
        ] {
            assert!(parse(bad.as_bytes()).is_err());
        }
        for s in [&uri, &status, yaml] {
            for feed in [s.to_string(), STANDARD.encode(s)] {
                assert_eq!(parse(feed.as_bytes()).unwrap(), expected)
            }
        }
    }
    #[test]
    fn transport_options() {
        let yaml = "proxies: [{name: edge, type: ss, server: example.org, port: 443, cipher: aes-128-gcm, password: example, udp: false, tfo: true}]";
        let q = "shadowsocks=example.org:443,method=aes-128-gcm,password=example,fast-open=true,udp-relay=false,tag=edge";
        for text in [yaml, q] {
            let n = parse(text.as_bytes()).unwrap().remove(0);
            assert!(!n.supports_udp());
            assert_eq!(n.tfo, Some(true));
            assert!(parse(text.replace("false", "typo").as_bytes()).is_err());
        }
        let q = q.replace(
            "fast-open=true,udp-relay=false",
            "fast-open=false,udp-relay=true",
        );
        let n = parse(STANDARD.encode(q).as_bytes()).unwrap().remove(0);
        assert!(n.supports_udp());
        assert_eq!(n.tfo, Some(false));
    }
    #[test]
    fn unnamed_sip_uses_authority_without_credentials() {
        let auth = URL_SAFE_NO_PAD.encode("aes-128-gcm:example");
        for suffix in ["", "#", "#%20"] {
            let uri = format!("ss://{auth}@[2001:db8::1]:443{suffix}");
            assert_eq!(parse(uri.as_bytes()).unwrap()[0].name, "[2001:db8::1]:443");
        }
    }
    #[test]
    fn reject_invalid() {
        for input in [
            "STATUS=ok",
            "ss://broken",
            "proxies: []",
            "shadowsocks=invalid,password=hidden",
        ] {
            assert!(!parse(input.as_bytes()).unwrap_err().contains("hidden"));
        }
    }
}
