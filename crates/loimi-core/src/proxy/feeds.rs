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
/// Unwrap at most one subscription envelope before dispatching its format.
pub(super) fn text(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>, String> {
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "invalid feed encoding")?
        .trim_start_matches('\u{feff}')
        .trim();
    if !raw.contains(':')
        && let Some(decoded) = decode(&raw.split_ascii_whitespace().collect::<String>())
    {
        return Ok(decoded.into());
    }
    Ok(raw.into())
}
pub(super) fn content(raw: &str) -> &str {
    raw.trim_start_matches('\u{feff}').trim()
}
fn scheme(line: &str) -> Option<&str> {
    let (name, _) = line.split_once("://")?;
    (name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')))
    .then_some(name)
}

pub(super) fn node_list(text: &str) -> bool {
    known_prefix(text) || scheme(text.lines().next().unwrap_or_default()).is_some()
}

fn quantumult_prefix(text: &str) -> bool {
    text.strip_prefix("shadowsocks")
        .is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with('='))
}

fn known_prefix(text: &str) -> bool {
    quantumult_prefix(text)
        || [
            "ss://",
            "STATUS=",
            "http://",
            "https://",
            "socks4://",
            "socks4a://",
            "socks5://",
            "trojan://",
            "anytls://",
            "tuic://",
            "hy2://",
            "hysteria2://",
            "vless://",
            "vmess://",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix))
}
pub(super) fn primary(bytes: &[u8]) -> Result<Vec<Node>, String> {
    let raw = text(bytes)?;
    check_lists(content(&raw))?;
    let value: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(content(&raw)).map_err(|_| "invalid subscription profile")?;
    match value.get("proxies") {
        None => Ok(vec![]),
        Some(serde_yaml_ng::Value::Sequence(seq)) if seq.is_empty() => Ok(vec![]),
        _ => parse_text(content(&raw)),
    }
}
#[cfg(test)]
fn parse(bytes: &[u8]) -> Result<Vec<Node>, String> {
    parse_text(content(&text(bytes)?))
}
// Stop before decoding any entries beyond the per-subscription budget.
pub(super) fn bounded_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct List<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for List<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a bounded node list")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while items.len() < super::subscription::MAX_NODES {
                let Some(item) = seq.next_element()? else {
                    return Ok(items);
                };
                items.push(item);
            }
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::custom("subscription exceeds node limit"));
            }
            Ok(items)
        }
    }
    deserializer.deserialize_seq(List(std::marker::PhantomData))
}

// Preflight before untagged enum buffering or building a YAML mapping.
// IgnoredAny is zero-sized, so the bounded visitor retains no node payloads.
pub(super) fn check_lists(text: &str) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Lists {
        #[serde(rename = "proxies", default, deserialize_with = "bounded_list")]
        _proxies: Vec<serde::de::IgnoredAny>,
        #[serde(rename = "servers", default, deserialize_with = "bounded_list")]
        _servers: Vec<serde::de::IgnoredAny>,
    }
    serde_yaml_ng::from_str::<Lists>(text)
        .map(|_| ())
        .map_err(|err| {
            let msg = err.to_string();
            let reason = msg
                .strip_prefix("proxies: ")
                .or_else(|| msg.strip_prefix("servers: "))
                .unwrap_or(&msg);
            if reason.starts_with("subscription exceeds node limit") {
                "subscription exceeds node limit".into()
            } else {
                "invalid subscription profile".into()
            }
        })
}

// Diagnostics only. Never construct a candidate from recovered entries.
pub(super) fn inspect_entries(
    bytes: &[u8],
    primary: bool,
    mut record: impl FnMut(Option<Node>) -> Option<()>,
) -> Option<()> {
    let raw = text(bytes).ok()?;
    let text = content(&raw);
    if node_list(text) {
        return links(text).try_for_each(|node| record(node.ok()));
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry<T> {
        Valid(T),
        Invalid(serde::de::IgnoredAny),
    }
    if text.starts_with('[') {
        let mut input = serde_json::Deserializer::from_str(text);
        for entry in bounded_list::<_, Entry<Box<Node>>>(&mut input).ok()? {
            record(match entry {
                Entry::Valid(node) => Some(*node),
                Entry::Invalid(_) => None,
            })?;
        }
        input.end().ok()?;
        return Some(());
    }
    check_lists(text).ok()?;
    let mut map: serde_yaml_ng::Mapping = serde_yaml_ng::from_str(text).ok()?;
    if map.contains_key("servers") {
        if map.contains_key("proxies") || map.get("version")?.as_u64()? != 1 {
            return None;
        }
        #[derive(Deserialize)]
        struct Sip {
            #[serde(deserialize_with = "bounded_list")]
            servers: Vec<Entry<Server>>,
        }
        for entry in serde_json::from_str::<Sip>(text).ok()?.servers {
            record(match entry {
                Entry::Valid(server) => server.into_node(),
                Entry::Invalid(_) => None,
            })?;
        }
        return Some(());
    }
    if primary && !map.contains_key("proxies") {
        return Some(());
    }
    let fingerprint = match map.get("global-client-fingerprint") {
        None | Some(serde_yaml_ng::Value::Null) => false,
        Some(value) => !value.as_str()?.is_empty(),
    };
    let serde_yaml_ng::Value::Sequence(entries) = map.remove("proxies")? else {
        return None;
    };
    for entry in entries {
        record(
            serde_yaml_ng::from_value::<Proxy>(entry)
                .ok()
                .filter(|p| !fingerprint || !p.requires_fingerprint())
                .and_then(Proxy::into_node),
        )?;
    }
    Some(())
}

fn links(text: &str) -> impl Iterator<Item = Result<Node, &'static str>> + '_ {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .peekable();
    lines.next_if(|s| s.starts_with("STATUS="));
    lines.take(1025).map(|line| {
        if line.starts_with("ss://") {
            let url = Url::parse(line).map_err(|_| "invalid subscription node")?;
            if url.query_pairs().any(|(key, value)| {
                let name = value.split(';').next().unwrap_or_default();
                key == "plugin" && !name.is_empty() && !known_plugin(name)
            }) {
                return Err("unsupported subscription plugin");
            }
            sip(&url)
        } else if let Some(encoded) = line.strip_prefix("vmess://") {
            vmess(encoded)
        } else if quantumult_prefix(line) {
            quantumult(line)
        } else {
            uri(line)
        }
        .ok_or_else(|| {
            if scheme(line).is_some() && !known_prefix(line) {
                "unsupported subscription protocol"
            } else {
                "invalid subscription node"
            }
        })
    })
}

pub(super) fn parse_text(text: &str) -> Result<Vec<Node>, String> {
    if text.is_empty() {
        return Err("empty subscription".into());
    }
    if !node_list(text) {
        check_lists(text)?;
    }
    let format_error = "invalid or unsupported subscription format";
    let nodes: Vec<Node> = if node_list(text) {
        links(text).collect::<Result<_, _>>()?
    } else if text.starts_with('{') && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok() {
        match serde_json::from_str::<ObjectFeed>(text).map_err(|_| format_error)? {
            ObjectFeed::Sip008 {
                version: 1,
                servers,
            } => servers
                .into_iter()
                .map(|server| {
                    if !server.plugin.is_empty() && !known_plugin(&server.plugin) {
                        return Err("unsupported subscription plugin");
                    }
                    server.into_node().ok_or("invalid subscription node")
                })
                .collect::<Result<_, _>>()?,
            ObjectFeed::Sip008 { .. } => return Err(format_error.into()),
            ObjectFeed::Clash(c) => c.into_nodes()?,
        }
    } else {
        serde_yaml_ng::from_str::<Clash>(text)
            .map_err(|_| format_error)?
            .into_nodes()?
    };
    super::subscription::validate_count(nodes.len())?;
    for node in nodes.iter().filter(|node| {
        !node.alpn.is_empty() || node.protocol == Protocol::Vmess || node.grpc_service.is_some()
    }) {
        node.validate().map_err(|_| "invalid subscription node")?;
    }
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
    match method {
        "aes-128-gcm" | "aes-256-gcm" | "chacha20-ietf-poly1305" => {}
        "2022-blake3-aes-128-gcm" | "2022-blake3-aes-256-gcm" | "2022-blake3-chacha20-poly1305"
            if obfs_host.is_none() => {}
        _ => return None,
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
        alpn: Vec::new(),
        vmess_masking: None,
        vmess_padding: None,
        grpc_service: None,
        http_upgrade: None,
        ws_host: None,
        ws_path: None,
        account: None,
        hops: vec![],
        alternate_resolvers: vec![],
        endpoint_cache: Default::default(),
        denied: Default::default(),
        obfs_host,
        cipher: Some(method.into()),
        sni: None,
        tls: None,
        udp: None,
        mptcp: None,
        tfo: None,
    })
}
#[derive(Deserialize)]
#[serde(untagged)]
enum ObjectFeed {
    Sip008 {
        version: u32,
        #[serde(deserialize_with = "bounded_list")]
        servers: Vec<Server>,
    },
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
fn known_plugin(plugin: &str) -> bool {
    matches!(plugin, "simple-obfs" | "obfs-local")
}
fn plugin_host(plugin: &str, opts: &str) -> Option<String> {
    if !known_plugin(plugin) {
        return None;
    }
    let mut opts = fields(opts.split(';'))?;
    let host = obfs(&mut opts)??;
    opts.is_empty().then_some(host)
}
#[derive(Deserialize)]
struct Clash {
    #[serde(deserialize_with = "bounded_list")]
    proxies: Vec<Proxy>,
    #[serde(rename = "global-client-fingerprint")]
    fingerprint: Option<String>,
}
impl Proxy {
    fn requires_fingerprint(&self) -> bool {
        matches!(self.r#type.as_str(), "tuic" | "hysteria2" | "hy2")
            || (self.r#type == "vmess" && self.tls == Some(true))
    }
}
impl Clash {
    fn into_nodes(self) -> Result<Vec<Node>, &'static str> {
        if self.fingerprint.is_some_and(|v| !v.is_empty())
            && self.proxies.iter().any(Proxy::requires_fingerprint)
        {
            return Err("invalid subscription node");
        }
        self.proxies
            .into_iter()
            .map(|proxy| {
                if !matches!(
                    proxy.r#type.as_str(),
                    "ss" | "http"
                        | "https"
                        | "socks4"
                        | "socks4a"
                        | "socks5"
                        | "trojan"
                        | "tuic"
                        | "hysteria2"
                        | "hy2"
                        | "anytls"
                        | "vmess"
                        | "vless"
                ) {
                    return Err("unsupported subscription protocol");
                }
                if proxy.r#type == "ss"
                    && proxy.plugin.as_deref().is_some_and(|name| name != "obfs")
                {
                    return Err("unsupported subscription plugin");
                }
                proxy.into_node().ok_or("invalid subscription node")
            })
            .collect()
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Proxy {
    name: String,
    server: String,
    port: u16,
    cipher: Option<String>,
    #[serde(alias = "alterId")]
    alter_id: Option<Number>,
    #[serde(default, deserialize_with = "provided")]
    global_padding: Option<bool>,
    version: Option<Number>,
    #[serde(default, deserialize_with = "provided")]
    alpn: Option<Vec<String>>,
    udp_relay_mode: Option<String>,
    username: Option<String>,
    password: Option<String>,
    tls: Option<bool>,
    #[serde(alias = "servername")]
    sni: Option<String>,
    uuid: Option<String>,
    network: Option<String>,
    grpc_opts: Option<GrpcOptions>,
    ws_opts: Option<WsOptions>,
    skip_cert_verify: Option<bool>,
    udp: Option<bool>,
    #[serde(default, deserialize_with = "provided")]
    mptcp: Option<bool>,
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
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrpcOptions {
    #[serde(rename = "grpc-service-name")]
    service: String,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WsOptions {
    #[serde(rename = "v2ray-http-upgrade")]
    upgrade: Option<bool>,
    path: Option<String>,
    #[serde(default)]
    headers: WsHeaders,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WsHeaders {
    #[serde(alias = "Host")]
    host: Option<String>,
}
fn provided<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
fn alpn_list(value: String) -> Vec<String> {
    value.split(',').map(str::to_owned).collect()
}
impl Proxy {
    fn into_node(mut self) -> Option<Node> {
        if self
            .alpn
            .as_ref()
            .is_some_and(|a| a.is_empty() || a.iter().any(String::is_empty))
        {
            return None;
        }
        if matches!(self.r#type.as_str(), "hysteria2" | "hy2") {
            if self.version.is_some()
                || self.alpn.take().is_some_and(|a| a != ["h3"])
                || self.udp_relay_mode.is_some()
                || self.network.is_some()
                || self.username.is_some()
                || self.tfo == Some(true)
                || self
                    .password
                    .as_ref()
                    .is_none_or(|p| p.is_empty() || p.contains(char::is_control))
            {
                return None;
            }
        } else if self.r#type == "tuic" {
            if self.version.is_some_and(|v| v.value() != Some(5))
                || self.alpn.take().is_some_and(|a| a != ["h3"])
                || self.udp_relay_mode.is_some_and(|mode| mode != "native")
                || self.network.is_some()
                || self.username.is_some()
                || self.tfo == Some(true)
                || self.password.as_ref().is_none_or(String::is_empty)
            {
                return None;
            }
            super::vless::uuid(self.uuid.as_deref()?)?;
            self.username = self.uuid.take();
        } else if self.version.is_some()
            || (self.r#type == "ss" && self.alpn.is_some())
            || self.udp_relay_mode.is_some()
        {
            return None;
        }
        let grpc = self.network.as_deref() == Some("grpc");
        if grpc != self.grpc_opts.is_some()
            || (grpc
                && (self.ws_opts.is_some()
                    || !matches!(self.r#type.as_str(), "vless" | "vmess" | "trojan")))
        {
            return None;
        }
        let grpc_service = self.grpc_opts.map(|o| o.service);
        if grpc_service.as_ref().is_some_and(|s| {
            s.trim().is_empty() || s.starts_with('/') || s.contains(char::is_control)
        }) {
            return None;
        }
        let upgrade = self.network.as_deref() == Some("httpupgrade")
            || self
                .ws_opts
                .as_ref()
                .is_some_and(|opts| opts.upgrade == Some(true));
        let ws = upgrade || self.network.as_deref() == Some("ws");
        if upgrade
            && (self.network.as_deref() == Some("tcp")
                || self.network.is_none()
                || self.ws_opts.as_ref().is_some_and(|o| {
                    o.upgrade == Some(false)
                        || o.path
                            .as_deref()
                            .and_then(|p| p.split_once('?'))
                            .is_some_and(|(_, q)| {
                                q.split('&').any(|v| v.split('=').next() == Some("ed"))
                            })
                }))
        {
            return None;
        }
        let vmess = self.r#type == "vmess";
        if !vmess && self.global_padding.is_some() {
            return None;
        }
        if self
            .alter_id
            .is_some_and(|id| !vmess || id.value() != Some(0))
            || self.skip_cert_verify == Some(true)
            || (ws && !matches!(self.r#type.as_str(), "vless" | "trojan" | "vmess"))
            || (!ws && self.ws_opts.is_some())
            || self
                .network
                .as_deref()
                .is_some_and(|s| !matches!(s, "tcp" | "ws" | "httpupgrade" | "grpc"))
        {
            return None;
        }
        if self.r#type != "ss" {
            if self.plugin.is_some()
                || self.plugin_opts.is_some()
                || (!vmess && self.cipher.is_some())
            {
                return None;
            }
            let protocol = match self.r#type.as_str() {
                "http" if self.tls == Some(true) => Protocol::Https,
                "http" => Protocol::Http,
                "https" => Protocol::Https,
                "socks4" => Protocol::Socks4,
                "socks4a" => Protocol::Socks4a,
                "socks5" => Protocol::Socks5,
                "trojan" => Protocol::Trojan,
                "tuic" => Protocol::Tuic,
                "hysteria2" | "hy2" => Protocol::Hysteria2,
                "anytls"
                    if self.username.is_none()
                        && self.password.as_ref().is_some_and(|p| !p.is_empty()) =>
                {
                    Protocol::Anytls
                }
                "vmess"
                    if self.username.is_none()
                        && self.uuid.as_deref().and_then(super::vless::uuid).is_some() =>
                {
                    Protocol::Vmess
                }
                "vless" => Protocol::Vless,
                _ => return None,
            };
            let encrypted = match protocol {
                Protocol::Https
                | Protocol::Trojan
                | Protocol::Anytls
                | Protocol::Tuic
                | Protocol::Hysteria2
                    if self.tls != Some(false) =>
                {
                    true
                }
                Protocol::Vmess | Protocol::Vless => self.tls.unwrap_or(false),
                Protocol::Http | Protocol::Socks4 | Protocol::Socks4a | Protocol::Socks5
                    if self.tls != Some(true) =>
                {
                    false
                }
                _ => return None,
            };
            if !encrypted && self.sni.is_some() {
                return None;
            }
            let password = match (protocol, self.uuid, self.password) {
                (Protocol::Vmess | Protocol::Vless, Some(id), None) => Some(id),
                (Protocol::Vmess | Protocol::Vless, _, _) => return None,
                (_, None, p) => p,
                _ => return None,
            };
            let cipher = if vmess {
                Some(match self.cipher.as_deref() {
                    None | Some("auto" | "aes-128-gcm") => "aes-128-gcm".into(),
                    Some("chacha20-poly1305") => "chacha20-poly1305".into(),
                    _ => return None,
                })
            } else {
                None
            };
            let opts = self.ws_opts.unwrap_or_default();
            return Some(Node {
                name: self.name,
                host: self.server,
                port: self.port,
                protocol,
                username: self.username,
                password,
                interface: None,
                resolver: None,
                alpn: self.alpn.unwrap_or_default(),
                vmess_masking: self.global_padding,
                vmess_padding: self.global_padding,
                grpc_service,
                http_upgrade: upgrade.then_some(true),
                ws_host: opts.headers.host,
                ws_path: ws.then(|| opts.path.unwrap_or_else(|| "/".into())),
                account: None,
                hops: vec![],
                alternate_resolvers: vec![],
                endpoint_cache: Default::default(),
                denied: Default::default(),
                udp: self.udp,
                mptcp: self.mptcp,
                tfo: self.tfo,
                obfs_host: None,
                cipher,
                tls: (vmess || protocol == Protocol::Vless).then_some(encrypted),
                sni: self.sni,
            });
        }
        if self.tls == Some(true)
            || self.sni.is_some()
            || self.uuid.is_some()
            || self.username.is_some()
        {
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
        n.mptcp = self.mptcp;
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VmessLink {
    add: String,
    port: Number,
    id: String,
    v: Option<Number>,
    aid: Option<Number>,
    ps: Option<String>,
    scy: Option<String>,
    net: Option<String>,
    r#type: Option<String>,
    tls: Option<String>,
    sni: Option<String>,
    host: Option<String>,
    path: Option<String>,
    fp: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    alpn: Option<String>,
    udp: Option<bool>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    Integer(u16),
    Text(String),
}
impl Number {
    fn value(self) -> Option<u16> {
        match self {
            Self::Integer(v) => Some(v),
            Self::Text(v) => v.parse().ok(),
        }
    }
}
fn vmess(encoded: &str) -> Option<Node> {
    let v: VmessLink = serde_json::from_str(&decode(encoded)?).ok()?;
    let grpc = v.net.as_deref() == Some("grpc");
    if v.v.is_some_and(|n| n.value() != Some(2))
        || v.aid.is_some_and(|n| n.value() != Some(0))
        || !(matches!(v.r#type.as_deref(), None | Some("" | "none"))
            || grpc && v.r#type.as_deref() == Some("gun"))
        || v.fp.is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    let port = v.port.value()?;
    let tls = match v.tls.as_deref() {
        None | Some("" | "none") => false,
        Some("tls") => true,
        _ => return None,
    };
    let host = v.host.filter(|s| !s.is_empty());
    let mut path = v.path.filter(|s| !s.is_empty());
    let grpc_opts = if grpc {
        Some(GrpcOptions {
            service: path.take()?,
        })
    } else {
        None
    };
    let ws_opts = if matches!(v.net.as_deref(), Some("ws" | "httpupgrade")) {
        Some(WsOptions {
            upgrade: None,
            headers: WsHeaders { host },
            path,
        })
    } else if host.is_some() || path.is_some() {
        return None;
    } else {
        None
    };
    Proxy {
        name: v
            .ps
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("{}:{port}", v.add)),
        server: if let Some(rest) = v.add.strip_prefix('[') {
            rest.strip_suffix(']')?
                .parse::<std::net::Ipv6Addr>()
                .ok()?
                .to_string()
        } else {
            v.add
        },
        port,
        uuid: Some(v.id),
        username: None,
        password: None,
        tls: Some(tls),
        sni: v.sni.filter(|s| !s.is_empty()),
        network: v.net,
        grpc_opts,
        ws_opts,
        skip_cert_verify: None,
        udp: v.udp,
        mptcp: None,
        tfo: None,
        r#type: "vmess".into(),
        cipher: v.scy,
        alter_id: None,
        global_padding: None,
        version: None,
        alpn: v.alpn.map(alpn_list),
        udp_relay_mode: None,
        plugin: None,
        plugin_opts: None,
    }
    .into_node()
}
fn uri(line: &str) -> Option<Node> {
    let url = Url::parse(line).ok()?;
    if !matches!(url.path(), "" | "/") {
        return None;
    }
    let mut args = HashMap::new();
    for (k, v) in url.query_pairs() {
        if args.insert(k.into_owned(), v.into_owned()).is_some() {
            return None;
        }
    }
    let hy = matches!(url.scheme(), "hy2" | "hysteria2");
    let port = url.port_or_known_default().or(hy.then_some(443))?;
    let label = percent(url.fragment().unwrap_or_default())?;
    let name = if label.trim().is_empty() {
        format!("{}:{port}", url.host_str()?)
    } else {
        label
    };
    let mut username = if url.username().is_empty() {
        None
    } else {
        Some(percent(url.username())?)
    };
    let mut password = match url.password() {
        Some(p) => Some(percent(p)?),
        None => None,
    };
    let mut uuid = None;
    let mut tls = None;
    if matches!(url.scheme(), "trojan" | "vless" | "anytls") {
        if password.is_some() {
            return None;
        }
        tls = match args.remove("security").as_deref() {
            Some("tls") => Some(true),
            Some("none") => Some(false),
            None => None,
            _ => return None,
        };
        if matches!(url.scheme(), "trojan" | "anytls") {
            password = Some(username.take()?);
        } else {
            if args.remove("encryption").is_some_and(|v| v != "none") {
                return None;
            }
            uuid = Some(username.take()?);
        }
    }
    let mut version = None;
    let alpn = args.remove("alpn").map(alpn_list);
    let mut udp_relay_mode = None;
    if hy {
        let auth = username.take()?;
        password = Some(match password {
            Some(p) => format!("{auth}:{p}"),
            None => auth,
        });
        if args
            .remove("insecure")
            .is_some_and(|s| s != "0" && s != "false")
        {
            return None;
        }
    } else if url.scheme() == "tuic" {
        uuid = username.take();
        version = args.remove("version").map(Number::Text);
        udp_relay_mode = args
            .remove("udp_relay_mode")
            .or_else(|| args.remove("udp-relay-mode"));
        if args
            .remove("allow_insecure")
            .is_some_and(|v| v != "0" && v != "false")
        {
            return None;
        }
    }
    let grpc_opts = if args.get("type").is_some_and(|v| v == "grpc") {
        if args.remove("mode").is_some_and(|s| s != "gun") {
            return None;
        }
        Some(GrpcOptions {
            service: args.remove("serviceName")?,
        })
    } else {
        None
    };
    let http_or_socks = matches!(
        url.scheme(),
        "http" | "https" | "socks4" | "socks4a" | "socks5"
    );
    let (tfo, mptcp) = if http_or_socks {
        (
            args.remove("tfo").map(|s| s.parse()).transpose().ok()?,
            args.remove("mptcp").map(|s| s.parse()).transpose().ok()?,
        )
    } else {
        (None, None)
    };
    let proxy = Proxy {
        grpc_opts,
        version,
        alpn,
        udp_relay_mode,
        name,
        server: url.host_str()?.trim_matches(['[', ']']).into(),
        port,
        username,
        password,
        uuid,
        alter_id: None,
        global_padding: None,
        tls,
        sni: args.remove("sni"),
        ws_opts: (args
            .get("type")
            .is_some_and(|s| matches!(s.as_str(), "ws" | "httpupgrade")))
        .then(|| WsOptions {
            upgrade: None,
            path: args.remove("path"),
            headers: WsHeaders {
                host: args.remove("host"),
            },
        }),
        network: args.remove("type"),
        r#type: url.scheme().into(),
        cipher: None,
        skip_cert_verify: None,
        plugin: None,
        plugin_opts: None,
        udp: if http_or_socks || hy || matches!(url.scheme(), "anytls" | "tuic") {
            args.remove("udp").map(|s| s.parse()).transpose().ok()?
        } else {
            None
        },
        mptcp,
        tfo,
    };
    if !args.is_empty() {
        return None;
    }
    proxy.into_node()
}
fn sip(url: &Url) -> Option<Node> {
    if !matches!(url.path(), "" | "/") {
        return None;
    }
    let user = percent(url.username())?;
    let auth = if let Some(password) = url.password() {
        if !user.starts_with("2022-") || user.contains(':') {
            return None;
        }
        format!("{user}:{}", percent(password)?)
    } else {
        decode(&user)?
    };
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
    fn structured_node_errors_are_specific_and_atomic() {
        let valid = serde_json::json!({"type":"ss","name":"edge","server":"h.test","port":443,"cipher":"aes-128-gcm","password":"example"});
        for (field, value, reason) in [
            ("type", "future-proxy", "unsupported subscription protocol"),
            ("plugin", "unknown", "unsupported subscription plugin"),
            ("plugin", "obfs", "invalid subscription node"),
        ] {
            let mut bad = valid.clone();
            bad[field] = value.into();
            let doc = serde_json::json!({"proxies":[valid,bad]});
            for text in [doc.to_string(), serde_yaml_ng::to_string(&doc).unwrap()] {
                assert_eq!(parse_text(&text).unwrap_err(), reason);
            }
        }
        for (plugin, reason) in [
            ("unknown", "unsupported subscription plugin"),
            ("obfs-local", "invalid subscription node"),
        ] {
            let doc = serde_json::json!({"version":1,"servers":[{"server":"h.test","server_port":443,"method":"aes-128-gcm","password":"example","plugin":plugin,"plugin_opts":"bad"}]});
            assert_eq!(parse_text(&doc.to_string()).unwrap_err(), reason);
        }
    }
    #[test]
    fn ss2022_feed_equivalence() {
        for (method, len) in [
            ("2022-blake3-aes-128-gcm", 16),
            ("2022-blake3-aes-256-gcm", 32),
            ("2022-blake3-chacha20-poly1305", 32),
        ] {
            let key = STANDARD.encode(vec![0xfb; len]);
            let yaml = format!(
                "proxies: [{{name: edge, type: ss, server: h.test, port: 443, cipher: {method}, password: '{key}'}}]"
            );
            let sip = serde_json::json!({"version":1,"servers":[{"remarks":"edge","server":"h.test","server_port":443,"method":method,"password":key}]});
            let escaped = key
                .replace('+', "%2B")
                .replace('/', "%2F")
                .replace('=', "%3D");
            let auth = URL_SAFE_NO_PAD.encode(format!("{method}:{key}"));
            let nodes = parse(yaml.as_bytes()).unwrap();
            assert_eq!(nodes[0].password.as_deref(), Some(key.as_str()));
            assert_eq!(nodes, parse(sip.to_string().as_bytes()).unwrap());
            for userinfo in [format!("{method}:{escaped}"), auth] {
                let url = format!("ss://{userinfo}@h.test:443/");
                assert_eq!(nodes, parse(format!("{url}#edge").as_bytes()).unwrap());
                assert!(
                    parse(
                        format!("{url}?plugin=obfs-local%3Bobfs%3Dhttp%3Bobfs-host%3Dmask.test")
                            .as_bytes()
                    )
                    .is_err()
                );
            }
            nodes[0].validate().unwrap();
        }
    }
    #[test]
    fn ordered_alpn_and_transport_constraints() {
        let yaml = "proxies: [{name: edge, type: trojan, server: h.test, port: 443, password: demo, alpn: [h2, http/1.1]}]";
        let nodes = parse(yaml.as_bytes()).unwrap();
        assert_eq!(nodes[0].alpn, ["h2", "http/1.1"]);
        assert_eq!(
            nodes,
            parse(b"trojan://demo@h.test:443?alpn=h2%2Chttp%2F1.1#edge").unwrap()
        );
        for bad in ["[]", "null", "[h2, '']"] {
            assert!(parse(yaml.replace("[h2, http/1.1]", bad).as_bytes()).is_err());
        }
        for args in [
            "alpn=",
            "alpn=h2,",
            "type=ws&alpn=h2",
            "type=httpupgrade&alpn=h2",
            "type=grpc&serviceName=test&alpn=http/1.1",
        ] {
            assert!(parse(format!("trojan://demo@h.test:443?{args}").as_bytes()).is_err());
        }
        for args in [
            "type=ws&alpn=http/1.1",
            "type=httpupgrade&alpn=http/1.1",
            "type=grpc&serviceName=test&alpn=h2",
        ] {
            assert!(parse(format!("trojan://demo@h.test:443?{args}").as_bytes()).is_ok());
        }
        assert!(parse(b"https://h.test:443?alpn=h2").is_err());
        assert!(
            parse(b"hy2://demo@h.test:443?alpn=h3").unwrap()[0]
                .alpn
                .is_empty()
        );
        let mut payload = serde_json::json!({"add":"h.test","port":443,"id":"c4ea0111-336e-4441-8cf0-314a45ac7b91","tls":"tls","alpn":"http/1.1,h2"});
        let link = |p: &serde_json::Value| format!("vmess://{}", STANDARD.encode(p.to_string()));
        assert_eq!(
            parse(link(&payload).as_bytes()).unwrap()[0].alpn,
            ["http/1.1", "h2"]
        );
        payload["alpn"] = serde_json::json!("");
        assert!(parse(link(&payload).as_bytes()).is_err());
    }
    #[test]
    fn grpc_single_stream_links_and_clash() {
        let id = "c4ea0111-336e-4441-8cf0-314a45ac7b91";
        for protocol in ["vless", "trojan", "vmess"] {
            let field = if protocol == "trojan" {
                "password"
            } else {
                "uuid"
            };
            let yaml = format!(
                "proxies: [{{name: edge, type: {protocol}, {field}: {id}, server: h.test, port: 443, tls: true, network: grpc, grpc-opts: {{grpc-service-name: test.Service}}}}]"
            );
            let link = if protocol == "vmess" {
                let p = serde_json::json!({"v":"2","ps":"edge","add":"h.test","port":"443","id":id,"aid":"0","net":"grpc","type":"gun","path":"test.Service","tls":"tls"});
                format!("vmess://{}", STANDARD.encode(p.to_string()))
            } else {
                format!(
                    "{protocol}://{id}@h.test:443?security=tls&type=grpc&mode=gun&serviceName=test.Service#edge"
                )
            };
            let nodes = parse(yaml.as_bytes()).unwrap();
            assert_eq!(nodes, parse(link.as_bytes()).unwrap());
            assert_eq!(nodes[0].grpc_service.as_deref(), Some("test.Service"));
            assert!(nodes[0].ws_path.is_none());
            nodes[0].validate().unwrap();
            for bad in ["/test", "''", "test, mode: multi"] {
                assert!(parse(yaml.replace("test.Service", bad).as_bytes()).is_err());
            }
        }
        for arg in [
            "serviceName=x&mode=multi",
            "serviceName=%2Ffoo",
            "serviceName=test%2Fother",
            "serviceName=x&authority=other.test",
            "mode=gun",
        ] {
            assert!(parse(format!("trojan://demo@h.test:443?type=grpc&{arg}").as_bytes()).is_err());
        }
    }
    #[test]
    fn http_upgrade_links_and_clash() {
        let id = "c4ea0111-336e-4441-8cf0-314a45ac7b91";
        for protocol in ["vless", "trojan", "vmess"] {
            let field = if protocol == "trojan" {
                "password"
            } else {
                "uuid"
            };
            let yaml = format!(
                "proxies: [{{name: edge, type: {protocol}, {field}: {id}, server: h.test, port: 443, tls: true, network: ws, ws-opts: {{v2ray-http-upgrade: true, path: /route, headers: {{Host: front.test}}}}}}]"
            );
            let link = if protocol == "vmess" {
                let p = serde_json::json!({"v":"2","ps":"edge","add":"h.test","port":"443","id":id,"aid":"0","net":"httpupgrade","host":"front.test","path":"/route","tls":"tls"});
                format!("vmess://{}", STANDARD.encode(p.to_string()))
            } else {
                format!(
                    "{protocol}://{id}@h.test:443?security=tls&type=httpupgrade&host=front.test&path=%2Froute#edge"
                )
            };
            let nodes = parse(yaml.as_bytes()).unwrap();
            assert_eq!(nodes, parse(link.as_bytes()).unwrap());
            assert_eq!(nodes[0].http_upgrade, Some(true));
            assert_eq!(nodes[0].ws_path.as_deref(), Some("/route"));
            nodes[0].validate().unwrap();
            for invalid in [
                "max-early-data: 1",
                "v2ray-http-upgrade-fast-open: true",
                "early-data-header-name: x",
            ] {
                assert!(parse(yaml.replace("path: /route", invalid).as_bytes()).is_err());
            }
        }
        for extra in ["ed=1", "path=%2Froute%3Fed%3D1", "headerType=http"] {
            assert!(
                parse(format!("trojan://secret@h.test:443?type=httpupgrade&{extra}").as_bytes())
                    .is_err()
            );
        }
    }
    #[test]
    fn websocket_feed_equivalence() {
        let yaml=b"proxies: [{name: edge, type: trojan, password: demo, server: h.test, port: 443, network: ws, ws-opts: {path: /route, headers: {Host: front.test}}}]";
        let link = b"trojan://demo@h.test:443?type=ws&path=%2Froute&host=front.test#edge";
        let nodes = parse(yaml).unwrap();
        assert_eq!(nodes, parse(link).unwrap());
        assert_eq!(nodes[0].ws_path.as_deref(), Some("/route"));
        assert_eq!(nodes[0].ws_host.as_deref(), Some("front.test"));
        nodes[0].validate().unwrap();
        assert!(parse(b"trojan://demo@h.test:443?type=tcp&path=%2Froute").is_err());
    }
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
    fn clash_mptcp_requires_a_boolean() {
        for options in [
            "type: ss, cipher: aes-128-gcm, password: demo",
            "type: socks5",
        ] {
            let feed = |suffix: &str| {
                format!("proxies: [{{name: edge, server: h.test, port: 443, {options}{suffix}}}]")
            };
            for (suffix, expected) in [
                ("", None),
                (", mptcp: true", Some(true)),
                (", mptcp: false", Some(false)),
            ] {
                assert_eq!(parse(feed(suffix).as_bytes()).unwrap()[0].mptcp, expected);
            }
            for suffix in [", mptcp: null", ", mptcp: 1", ", mptcp: 'true'"] {
                assert!(parse(feed(suffix).as_bytes()).is_err());
            }
        }
    }
    #[test]
    fn transport_options() {
        let yaml = "proxies: [{name: edge, type: ss, server: example.org, port: 443, cipher: aes-128-gcm, password: example, udp: false, tfo: true}]";
        let q = "shadowsocks=example.org:443,method=aes-128-gcm,password=example,fast-open=true,udp-relay=false,tag=edge";
        let spaced = q.replacen("shadowsocks=", "shadowsocks = ", 1);
        for text in [
            spaced.clone(),
            STANDARD.encode(&spaced),
            format!("STATUS=ok\n{spaced}"),
        ] {
            assert_eq!(
                parse(text.as_bytes()).unwrap(),
                parse(q.as_bytes()).unwrap()
            );
        }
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
    fn uri_transport_flags_match_clash() {
        for scheme in ["http", "https", "socks4", "socks4a", "socks5"] {
            let uri = format!("{scheme}://h.test:1080?");
            for flag in [true, false] {
                let line = format!("{uri}udp={flag}&tfo={flag}&mptcp={flag}#edge");
                let yaml = format!(
                    "proxies: [{{name: edge, type: {scheme}, server: h.test, port: 1080, udp: {flag}, tfo: {flag}, mptcp: {flag}}}]"
                );
                let nodes = parse(line.as_bytes()).unwrap();
                assert_eq!(nodes, parse(yaml.as_bytes()).unwrap());
                assert_eq!(nodes[0].supports_udp(), scheme == "socks5" && flag);
            }
            for query in [
                "udp=True",
                "tfo=1",
                "mptcp=",
                "udp=true&udp=false",
                "unknown=true",
            ] {
                assert!(parse(format!("{uri}{query}").as_bytes()).is_err());
            }
        }
    }
    #[test]
    fn uri_and_clash_proxy_credentials_match() {
        for (scheme, port, auth, fields) in [
            ("http", 80, "u:p%40ss", ", password: p@ss"),
            ("https", 443, "u:p%40ss", ", password: p@ss"),
            ("socks4", 1080, "u", ""),
            ("socks4a", 1080, "u", ""),
            ("socks5", 1080, "u:p%40ss", ", password: p@ss"),
        ] {
            let suffix = if port == 1080 { ":1080" } else { "" };
            let uri = format!("{scheme}://{auth}@h.test{suffix}#edge");
            let yaml = format!(
                "proxies: [{{name: edge, type: {scheme}, server: h.test, port: {port}, username: u{fields}}}]"
            );
            let parsed = parse(uri.as_bytes()).unwrap();
            parsed[0].validate().unwrap();
            assert_eq!(parsed, parse(yaml.as_bytes()).unwrap(), "{scheme}");
        }
    }
    #[test]
    fn protocol_lists() {
        let uri = "http://u:p@h.test#h
https://h.test?sni=s.test
socks4://u@h.test:1080
socks4a://h.test:1080
socks5://h.test:1080
trojan://hidden%40pw@h.test:443?security=tls&sni=s.test
vless://c4ea0111-336e-4441-8cf0-314a45ac7b91@h.test:443?type=tcp&security=tls&encryption=none&sni=s.test";
        let nodes = parse(uri.as_bytes()).unwrap();
        for n in &nodes {
            n.validate().unwrap();
        }
        assert_eq!(
            nodes.iter().map(|n| n.protocol).collect::<Vec<_>>(),
            [
                Protocol::Http,
                Protocol::Https,
                Protocol::Socks4,
                Protocol::Socks4a,
                Protocol::Socks5,
                Protocol::Trojan,
                Protocol::Vless
            ]
        );
        assert_eq!(nodes[0].port, 80);
        assert_eq!(nodes[1].port, 443);
        assert_eq!(nodes[5].password.as_deref(), Some("hidden@pw"));
        assert_eq!(nodes[6].tls, Some(true));
        assert_eq!(nodes[6].sni.as_deref(), Some("s.test"));
        let yaml = "proxies:
  - {name: h.test:443, type: http, tls: true, sni: s.test, server: h.test, port: 443}
  - {name: h.test:443, type: vless, tls: true, servername: s.test, server: h.test, port: 443, uuid: c4ea0111-336e-4441-8cf0-314a45ac7b91}";
        assert_eq!(
            parse(yaml.as_bytes()).unwrap(),
            [nodes[1].clone(), nodes[6].clone()]
        );
        for method in ["aes-256-gcm", "chacha20-ietf-poly1305"] {
            let auth = URL_SAFE_NO_PAD.encode(format!("{method}:hidden"));
            let uri = format!("ss://{auth}@h.test:443");
            assert_eq!(
                parse(uri.as_bytes()).unwrap()[0].cipher.as_deref(),
                Some(method)
            );
        }
    }
    #[test]
    fn rejects_insecure_fallback() {
        for s in [
            "trojan://hidden@h.test:443?security=none",
            "https://h.test?allowInsecure=1",
            "vless://hidden@h.test:443?security=reality",
            "vless://hidden@h.test:443?security=tls&security=none",
            "vless://hidden@h.test:443?type=unknown",
            "proxies: [{name: h, type: socks5, server: h.test, port: 443, tls: true}]",
            "proxies: [{name: h, type: http, tls: true, skip-cert-verify: true, server: h.test, port: 443}]",
            "proxies: [{name: h, type: vless, server: h.test, port: 443, uuid: hidden, flow: unsupported}]",
        ] {
            assert!(!parse(s.as_bytes()).unwrap_err().contains("hidden"));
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
    #[test]
    fn vmess_global_padding_enables_masking() {
        let yaml = "proxies: [{name: edge, type: vmess, server: h.test, port: 443, uuid: c4ea0111-336e-4441-8cf0-314a45ac7b91}]";
        for (suffix, expected) in [
            ("", None),
            (", global-padding: false", Some(false)),
            (", global-padding: true", Some(true)),
        ] {
            let nodes = parse(yaml.replace("}]", &format!("{suffix}}}]")).as_bytes()).unwrap();
            assert_eq!(nodes[0].vmess_padding, expected);
            assert_eq!(nodes[0].vmess_masking, expected);
        }
        for bad in ["null", "invalid"] {
            assert!(
                parse(
                    yaml.replace("}]", &format!(", global-padding: {bad}}}]"))
                        .as_bytes()
                )
                .is_err()
            );
        }
        assert!(parse(b"proxies: [{name: edge, type: trojan, server: h.test, port: 443, password: demo, global-padding: true}]").is_err());
    }
    #[test]
    fn vmess_aead_links_and_clash_agree() {
        use serde_json::json;
        let id = "c4ea0111-336e-4441-8cf0-314a45ac7b91";
        let yaml = format!(
            "proxies: [{{name: edge, type: vmess, server: h.test, port: 443, uuid: {id}, alterId: 0, cipher: aes-128-gcm, tls: true, servername: s.test, udp: true, network: ws, ws-opts: {{path: /route, headers: {{Host: front.test}}}}}}]"
        );
        let payload = json!({"v":"2","ps":"edge","add":"h.test","port":"443","id":id,"aid":"0","scy":"auto","net":"ws","type":"none","host":"front.test","path":"/route","tls":"tls","sni":"s.test","udp":true});
        let link = |p: &serde_json::Value| format!("vmess://{}", STANDARD.encode(p.to_string()));
        let nodes = parse(yaml.as_bytes()).unwrap();
        assert_eq!(nodes, parse(link(&payload).as_bytes()).unwrap());
        assert!(parse(format!("global-client-fingerprint: chrome\n{yaml}").as_bytes()).is_err());
        assert!(parse(yaml.replace("network: ws", "network: grpc").as_bytes()).is_err());
        assert!(parse(yaml.replace("/route", "malformed").as_bytes()).is_err());
        let node = &nodes[0];
        assert_eq!(node.protocol, Protocol::Vmess);
        let mut ipv6 = payload.clone();
        ipv6["add"] = json!("[2001:db8::1]");
        assert_eq!(
            parse(link(&ipv6).as_bytes()).unwrap()[0].host,
            "2001:db8::1"
        );
        assert_eq!(node.password.as_deref(), Some(id));
        assert_eq!(node.cipher.as_deref(), Some("aes-128-gcm"));
        for method in ["auto", "chacha20-poly1305", "none", "zero"] {
            let mut variant = payload.clone();
            variant["scy"] = json!(method);
            let clash = parse(yaml.replace("aes-128-gcm", method).as_bytes());
            let uri = parse(link(&variant).as_bytes());
            if matches!(method, "none" | "zero") {
                assert!(clash.is_err() && uri.is_err());
                continue;
            }
            let expected = if method == "auto" {
                "aes-128-gcm"
            } else {
                method
            };
            let parsed = clash.unwrap();
            assert_eq!(parsed, uri.unwrap());
            assert_eq!(parsed[0].cipher.as_deref(), Some(expected));
        }
        assert!(node.supports_udp());
        node.validate().unwrap();
        for bad in [
            "alterId: 1",
            "alterId: 0, skip-cert-verify: true",
            "alterId: 0, username: demo",
            "client-fingerprint: chrome",
            "fingerprint: abc",
            "alpn: [h2]",
            "reality-opts: {}",
            "grpc-opts: {}",
        ] {
            assert!(parse(yaml.replace("alterId: 0", bad).as_bytes()).is_err());
        }
        for (key, val) in [
            ("aid", json!(1)),
            ("scy", json!("none")),
            ("add", json!("[h.test")),
            ("net", json!("grpc")),
            ("net", json!("tcp")),
            ("alpn", json!("h2")),
            ("sni", json!("bad host")),
            ("path", json!("bad-path")),
            ("fingerprint", json!("sha256")),
            ("tls", json!("reality")),
            ("fp", json!("chrome")),
            ("allowInsecure", json!(true)),
            ("id", json!("invalid")),
        ] {
            let mut bad = payload.clone();
            bad[key] = val;
            assert!(parse(link(&bad).as_bytes()).is_err());
        }
    }
    #[test]
    fn hysteria2_import() {
        let yaml=b"proxies: [{name: edge, type: hysteria2, server: h.test, port: 443, password: 'user:p@ss', sni: s.test, alpn: [h3], udp: false}]";
        let nodes = parse(yaml).unwrap();
        assert_eq!(nodes[0].protocol, Protocol::Hysteria2);
        nodes[0].validate().unwrap();
        assert!(!nodes[0].supports_udp());
        for uri in [
            "hy2://user:p%40ss@h.test",
            "hysteria2://user%3Ap%40ss@h.test:443/",
        ] {
            let link = format!("{uri}?sni=s.test&insecure=0&udp=false#edge");
            assert_eq!(nodes, parse(link.as_bytes()).unwrap());
        }
        for option in [
            "insecure=1",
            "pinSHA256=abc",
            "obfs=salamander",
            "alpn=h2",
            "mport=1-10",
        ] {
            assert!(parse(format!("hy2://demo@h.test:443?{option}").as_bytes()).is_err())
        }
        for option in [
            "skip-cert-verify: true",
            "obfs: salamander",
            "ports: 443-445",
            "tls: false",
            "username: x",
        ] {
            assert!(parse(format!("proxies: [{{type: hysteria2, name: n, server: h.test, port: 443, password: demo, {option}}}]").as_bytes()).is_err());
        }
    }
    #[test]
    fn tuic_v5_native_only() {
        let id = "c4ea0111-336e-4441-8cf0-314a45ac7b91";
        let yaml = format!(
            "proxies: [{{name: edge, type: tuic, server: h.test, port: 443, uuid: {id}, password: demo@pw, sni: s.test, version: 5, udp-relay-mode: native, alpn: [h3]}}]"
        );
        let base = format!("tuic://{id}:demo%40pw@h.test:443");
        let link = format!("{base}?version=5&alpn=h3&udp_relay_mode=native&sni=s.test#edge");
        let nodes = parse(yaml.as_bytes()).unwrap();
        assert_eq!(nodes, parse(link.as_bytes()).unwrap());
        let n = &nodes[0];
        assert_eq!(n.protocol, Protocol::Tuic);
        assert_eq!(n.username.as_deref(), Some(id));
        assert_eq!(n.password.as_deref(), Some("demo@pw"));
        assert!(n.supports_udp());
        n.validate().unwrap();
        assert!(!parse(format!("{base}?udp=false").as_bytes()).unwrap()[0].supports_udp());
        for option in [
            "version: 4",
            "token: demo",
            "skip-cert-verify: true",
            "tls: false",
            "disable-sni: true",
        ] {
            assert!(parse(yaml.replace("version: 5", option).as_bytes()).is_err());
        }
        for option in [
            "version=4",
            "udp_relay_mode=quic",
            "allow_insecure=1",
            "alpn=h2",
            "token=x",
            "insecure=true",
        ] {
            assert!(parse(format!("{base}?{option}").as_bytes()).is_err());
        }
        for bad in ["tuic://token@h.test:443", "tuic://user:secret@h.test:443"] {
            assert!(parse(bad.as_bytes()).is_err());
        }
    }
    #[test]
    fn anytls_import_requires_authenticated_tls() {
        let yaml = "proxies: [{name: edge, type: anytls, server: h.test, port: 443, password: demo@pw, sni: s.test}]";
        let link = "anytls://demo%40pw@h.test:443?security=tls&sni=s.test#edge";
        let nodes = parse(yaml.as_bytes()).unwrap();
        assert_eq!(nodes, parse(link.as_bytes()).unwrap());
        let n = &nodes[0];
        assert_eq!(n.protocol, Protocol::Anytls);
        assert_eq!(n.password.as_deref(), Some("demo@pw"));
        assert_eq!(n.udp, None);
        n.validate().unwrap();
        for enabled in [false, true] {
            let y = yaml.replace("sni: s.test", &format!("sni: s.test, udp: {enabled}"));
            let u = link.replace("#edge", &format!("&udp={enabled}#edge"));
            let parsed = parse(y.as_bytes()).unwrap();
            assert_eq!(parsed, parse(u.as_bytes()).unwrap());
            assert_eq!(parsed[0].udp, Some(enabled));
            assert_eq!(parsed[0].supports_udp(), enabled);
            parsed[0].validate().unwrap();
        }
        assert!(parse(b"anytls://demo@h.test:443").is_ok());
        for option in [
            "tls: false",
            "udp: invalid",
            "network: ws",
            "skip-cert-verify: true",
            "client-fingerprint: chrome",
            "username: other",
        ] {
            let bad = yaml.replace("sni: s.test", option);
            assert!(parse(bad.as_bytes()).is_err());
        }
        for link in [
            "anytls://h.test:443",
            "anytls://demo@h.test:443?udp=invalid",
            "anytls://user:pw@h.test:443",
            "anytls://demo@h.test:443?security=none",
            "anytls://demo@h.test:443?insecure=1",
            "anytls://demo@h.test:443?type=ws",
        ] {
            assert!(parse(link.as_bytes()).is_err());
        }
    }
}
