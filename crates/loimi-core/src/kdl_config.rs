mod fragment;
use crate::{Config, Error};
use Kind::*;
pub(crate) use fragment::{load_local, load_local_unvalidated, load_path_unvalidated};
use kdl::{KdlDocument, KdlValue};
use serde_json::{Map, Value};
use std::collections::HashMap;
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Block,
    Name,
    Domain,
    Id,
    Text,
    Secret,
    Socket,
    Socket4,
    Ip,
    V4,
    Bool,
    U8,
    U16,
    U32,
    U64,
    Order,
    Mode,
}
struct Field {
    parent: &'static str,
    name: &'static str,
    key: &'static str,
    kind: Kind,
    many: bool,
    required: bool,
}
impl Field {
    const fn new(
        parent: &'static str,
        name: &'static str,
        key: &'static str,
        kind: Kind,
        many: bool,
        required: bool,
    ) -> Self {
        Self {
            parent,
            name,
            key,
            kind,
            many,
            required,
        }
    }
    fn identity(&self) -> Option<&'static str> {
        match self.kind {
            Name => Some("name"),
            Id => Some("id"),
            Domain => Some("domain"),
            _ => None,
        }
    }
    fn block(&self) -> bool {
        self.kind == Block || self.identity().is_some()
    }
}
const FIELDS: &[Field] = &[
    Field::new("root", "schema", "version", U32, false, true),
    Field::new("root", "management", "management", Block, false, true),
    Field::new("root", "dns", "dns", Block, false, false),
    Field::new("root", "network", "network", Block, false, false),
    Field::new("root", "lan", "lan", Block, false, false),
    Field::new("root", "wan", "wan", Block, false, false),
    Field::new("root", "uplink", "uplinks", Id, true, false),
    Field::new("root", "proxy", "proxy", Block, false, false),
    Field::new(
        "proxy",
        "fake-ip-range",
        "fake_ip_range",
        Text,
        false,
        false,
    ),
    Field::new(
        "proxy",
        "fake-ip-filter",
        "fake_ip_filter",
        Text,
        true,
        false,
    ),
    Field::new(
        "proxy",
        "fake-ip-filter-mode",
        "fake_ip_filter_mode",
        Text,
        false,
        false,
    ),
    Field::new("proxy", "deny-target", "deny_target", Text, true, false),
    Field::new("proxy", "deny-endpoint", "deny_endpoint", Text, true, false),
    Field::new("proxy", "geoip", "geoip", Text, false, false),
    Field::new("proxy", "geosite", "geosite", Text, false, false),
    Field::new("proxy", "probe-http", "probe_http", Socket, true, false),
    Field::new(
        "proxy",
        "manage-subscriptions",
        "manage_subscriptions",
        Bool,
        false,
        false,
    ),
    Field::new(
        "proxy",
        "subscription-store",
        "subscription_store",
        Text,
        false,
        false,
    ),
    Field::new("proxy", "probe-dns", "probe_dns", Socket, true, false),
    Field::new(
        "proxy",
        "borrow-dns-health",
        "borrow_dns_health",
        Bool,
        false,
        false,
    ),
    Field::new(
        "proxy",
        "strict-affinity-secs",
        "strict_affinity_secs",
        U64,
        false,
        false,
    ),
    Field::new("node", "udp", "udp", Bool, false, false),
    Field::new("node", "mptcp", "mptcp", Bool, false, false),
    Field::new(
        "subscription",
        "allow-mptcp",
        "allow_mptcp",
        Bool,
        false,
        false,
    ),
    Field::new("node", "tfo", "tfo", Bool, false, false),
    Field::new("proxy", "chain", "chains", Name, true, false),
    Field::new("chain", "hop", "hops", Text, true, true),
    Field::new("proxy", "node", "nodes", Name, true, false),
    Field::new("node", "protocol", "protocol", Text, false, true),
    Field::new("node", "vmess-masking", "vmess_masking", Bool, false, false),
    Field::new("node", "vmess-padding", "vmess_padding", Bool, false, false),
    Field::new("node", "alpn", "alpn", Text, true, false),
    Field::new("node", "sni", "sni", Text, false, false),
    Field::new("node", "cipher", "cipher", Text, false, false),
    Field::new("node", "tls", "tls", Bool, false, false),
    Field::new("node", "http-upgrade", "http_upgrade", Bool, false, false),
    Field::new("node", "grpc-service", "grpc_service", Text, false, false),
    Field::new("node", "ws-host", "ws_host", Text, false, false),
    Field::new("node", "ws-path", "ws_path", Text, false, false),
    Field::new("node", "host", "host", Text, false, true),
    Field::new("node", "port", "port", U16, false, true),
    Field::new("node", "username", "username", Secret, false, false),
    Field::new("node", "password", "password", Secret, false, false),
    Field::new("node", "obfs-host", "obfs_host", Text, false, false),
    Field::new("node", "interface", "interface", Text, false, false),
    Field::new("node", "resolver", "resolver", Socket, false, false),
    Field::new("proxy", "subscription", "subscriptions", Name, true, false),
    Field::new("subscription", "url", "url", Secret, false, true),
    Field::new("subscription", "policy", "policy", Text, false, false),
    Field::new(
        "subscription",
        "node-resolver",
        "node_resolvers",
        Text,
        true,
        false,
    ),
    Field::new(
        "subscription",
        "node-provider-url",
        "node_provider_urls",
        Text,
        true,
        false,
    ),
    Field::new(
        "subscription",
        "enforce-account",
        "enforce_account",
        Bool,
        false,
        false,
    ),
    Field::new(
        "subscription",
        "use-update-interval",
        "use_update_interval",
        Bool,
        false,
        false,
    ),
    Field::new(
        "subscription",
        "import-dns",
        "import_dns",
        Bool,
        false,
        false,
    ),
    Field::new(
        "subscription",
        "provider-url",
        "provider_urls",
        Secret,
        true,
        false,
    ),
    Field::new(
        "subscription",
        "allow-direct",
        "allow_direct",
        Bool,
        false,
        false,
    ),
    Field::new("subscription", "interface", "interface", Text, false, false),
    Field::new("subscription", "resolver", "resolver", Socket, false, false),
    Field::new(
        "subscription",
        "interval-secs",
        "interval_secs",
        U64,
        false,
        true,
    ),
    Field::new("proxy", "group", "groups", Name, true, false),
    Field::new("group", "strategy", "strategy", Text, false, true),
    Field::new("group", "member", "members", Text, true, true),
    Field::new("proxy", "rule", "rules", Block, true, false),
    Field::new("rule", "source", "source", Text, false, false),
    Field::new("rule", "destination", "destination", Text, false, false),
    Field::new("rule", "network", "network", Text, false, false),
    Field::new("rule", "dscp", "dscp", U8, false, false),
    Field::new("rule", "source-port", "source_port", Text, false, false),
    Field::new(
        "rule",
        "exclude-source-port",
        "exclude_source_ports",
        Text,
        true,
        false,
    ),
    Field::new("rule", "port", "port", Text, false, false),
    Field::new("rule", "exclude-port", "exclude_ports", Text, true, false),
    Field::new(
        "rule",
        "exclude-source",
        "exclude_sources",
        Text,
        true,
        false,
    ),
    Field::new(
        "rule",
        "exclude-destination",
        "exclude_destinations",
        Text,
        true,
        false,
    ),
    Field::new("rule", "domain", "domain", Text, false, false),
    Field::new("rule", "domain-suffix", "domain_suffix", Text, false, false),
    Field::new("rule", "action", "action", Text, false, true),
    Field::new("proxy", "tcx-order", "tcx_order", Order, false, false),
    Field::new("proxy", "default", "default", Text, false, true),
    Field::new("management", "listen", "listen", Socket, false, true),
    Field::new("management", "token", "token", Secret, false, true),
    Field::new(
        "management",
        "allow-remote",
        "allow_remote",
        Bool,
        false,
        false,
    ),
    Field::new("management", "state-dir", "state_dir", Text, false, false),
    Field::new("management", "public-url", "public_url", Text, false, false),
    Field::new("management", "tls", "tls", Block, false, false),
    Field::new(
        "management/tls",
        "cert-file",
        "cert_file",
        Text,
        false,
        false,
    ),
    Field::new("management/tls", "key-file", "key_file", Text, false, false),
    Field::new(
        "management/tls",
        "server-name",
        "server_name",
        Text,
        false,
        false,
    ),
    Field::new("management/tls", "ca-file", "ca_file", Text, false, false),
    Field::new("network", "state-path", "state_path", Text, false, false),
    Field::new("dns", "upstream", "upstreams", Socket, true, false),
    Field::new("dns", "tls", "tls", Block, true, false),
    Field::new("tls", "address", "address", Socket, false, true),
    Field::new("tls", "server-name", "server_name", Text, false, true),
    Field::new("tls", "ca-file", "ca_file", Text, false, false),
    Field::new("dns", "timeout-ms", "timeout_ms", U64, false, false),
    Field::new("dns", "cache-entries", "cache_entries", U64, false, false),
    Field::new("dns", "max-reply-ttl", "max_reply_ttl", U32, false, false),
    Field::new("dns", "fixed-ttl", "fixed_ttl", Block, true, false),
    Field::new(
        "fixed-ttl",
        "domain-suffix",
        "domain_suffix",
        Text,
        false,
        true,
    ),
    Field::new("fixed-ttl", "seconds", "seconds", U32, false, true),
    Field::new(
        "dns",
        "stale-if-timeout",
        "stale_if_timeout",
        U32,
        false,
        false,
    ),
    Field::new(
        "dns",
        "dnssec-trust-anchor",
        "dnssec_trust_anchor",
        Text,
        false,
        false,
    ),
    Field::new("dns", "lease-domain", "lease_domain", Text, false, false),
    Field::new("dns", "route", "routes", Domain, true, false),
    Field::new("dns", "response", "responses", Block, true, false),
    Field::new(
        "response",
        "domain-suffix",
        "domain_suffix",
        Text,
        false,
        false,
    ),
    Field::new("response", "cidr", "cidr", Text, false, true),
    Field::new("response", "action", "action", Text, false, true),
    Field::new("dns", "zone", "zones", Name, true, false),
    Field::new("route", "upstream", "upstreams", Socket, true, true),
    Field::new("zone", "client", "clients", Text, true, false),
    Field::new("zone", "allow-transfer", "allow_transfer", Ip, true, false),
    Field::new("zone", "ttl", "ttl", U32, false, false),
    Field::new("zone", "serial", "serial", U32, false, false),
    Field::new("zone", "record", "records", Name, true, false),
    Field::new("record", "type", "type", Text, false, true),
    Field::new("record", "value", "value", Text, false, true),
    Field::new("lan", "enabled", "enabled", Bool, false, false),
    Field::new("lan", "interface", "interface", Text, false, false),
    Field::new("lan", "address", "address", Text, false, false),
    Field::new("lan", "pool-start", "pool_start", Text, false, false),
    Field::new("lan", "pool-end", "pool_end", Text, false, false),
    Field::new("lan", "lease-path", "lease_path", Text, false, false),
    Field::new(
        "lan",
        "forwarding-state-path",
        "forwarding_state_path",
        Text,
        false,
        false,
    ),
    Field::new("lan", "lease-seconds", "lease_seconds", U64, false, false),
    Field::new("lan", "offer-seconds", "offer_seconds", U64, false, false),
    Field::new(
        "lan",
        "quarantine-seconds",
        "quarantine_seconds",
        U64,
        false,
        false,
    ),
    Field::new("lan", "dns-listen", "dns_listen", Socket, false, false),
    Field::new("lan", "dns-upstream", "dns_upstreams", Socket, true, false),
    Field::new("lan", "dns-timeout-ms", "dns_timeout_ms", U64, false, false),
    Field::new("lan", "masquerade", "masquerade", Bool, false, false),
    Field::new("lan", "tcx-order", "tcx_order", Order, false, false),
    Field::new(
        "lan",
        "source-validation",
        "source_validation",
        Text,
        false,
        false,
    ),
    Field::new("lan", "wan-interface", "wan_interface", Text, true, false),
    Field::new("wan", "interface", "interface", Text, false, true),
    Field::new("wan", "mode", "mode", Mode, false, false),
    Field::new("wan", "ipv6", "ipv6", Bool, false, false),
    Field::new("wan", "device", "device", Text, false, false),
    Field::new("wan", "username", "username", Secret, false, false),
    Field::new("wan", "password", "password", Secret, false, false),
    Field::new("wan", "address", "address", Text, false, false),
    Field::new("wan", "gateway", "gateway", V4, false, false),
    Field::new("uplink", "priority", "priority", U32, false, true),
    Field::new("uplink", "weight", "weight", U16, false, false),
    Field::new("uplink", "prefer-client", "prefer_clients", V4, true, false),
    Field::new(
        "uplink",
        "dns-upstream",
        "dns_upstreams",
        Socket,
        true,
        false,
    ),
    Field::new(
        "uplink",
        "maintenance-line",
        "maintenance_line",
        U32,
        false,
        false,
    ),
    Field::new("uplink", "probe", "probe", Block, false, false),
    Field::new("uplink", "quota", "quota", Block, false, false),
    Field::new("uplink", "wan", "wan", Block, false, true),
    Field::new("probe", "tcp", "tcp", Socket4, false, true),
    Field::new("probe", "failures", "failures", U8, false, true),
    Field::new("quota", "sim", "sim", U32, false, true),
    Field::new("quota", "outlet", "outlet", U32, false, true),
    Field::new("quota", "group", "group", U32, false, true),
    Field::new("quota", "interface", "interface", Text, false, false),
];
fn fields(parent: &str) -> impl Iterator<Item = &'static Field> {
    FIELDS.iter().filter(move |f| f.parent == parent)
}
/// Child namespace for a node. Two blocks named `tls` exist (DNS transport and
/// management listener), so the management one lives under its own namespace
/// and the schema reference prints it as `management/tls/...`.
fn child_parent<'a>(parent: &str, name: &'a str) -> &'a str {
    match (parent, name) {
        ("management", "tls") => "management/tls",
        _ => name,
    }
}
fn err(src: &str, pos: usize, path: &str, msg: &str) -> Error {
    let prefix = src.get(..pos).unwrap_or_default();
    let line = prefix.matches('\n').count() + 1;
    let col = prefix
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    Error::new(
        "config_parse",
        format!("{path} at line {line}, column {col}: {msg}"),
    )
}
fn scalar(kind: Kind, v: &KdlValue) -> Option<Value> {
    match v {
        KdlValue::String(s)
            if match kind {
                Text | Secret | Id | Name | Domain => true,
                Socket => s.parse::<std::net::SocketAddr>().is_ok(),
                Socket4 => s.parse::<std::net::SocketAddrV4>().is_ok(),
                Ip => s.parse::<std::net::IpAddr>().is_ok(),
                V4 => s.parse::<std::net::Ipv4Addr>().is_ok(),
                Order => matches!(s.as_str(), "first" | "last"),
                Mode => matches!(s.as_str(), "static" | "dhcp" | "pppoe"),
                _ => false,
            } =>
        {
            Some(Value::from(s.clone()))
        }
        KdlValue::Bool(b) if kind == Bool => Some((*b).into()),
        KdlValue::Integer(i) => {
            let n = u64::try_from(*i).ok()?;
            let max = match kind {
                U8 => u8::MAX as u64,
                U16 => u16::MAX as u64,
                U32 => u32::MAX as u64,
                U64 => u64::MAX,
                _ => return None,
            };
            (n <= max).then(|| n.into())
        }
        _ => None,
    }
}
fn decode(src: &str, doc: &KdlDocument, parent: &str, path: &str) -> Result<Value, Error> {
    let mut obj = Map::new();
    let mut seen = HashMap::new();
    for node in doc.nodes() {
        let pos = node.span().offset();
        let name = node.name().value();
        let f = fields(parent).find(|f| f.name == name).ok_or_else(|| {
            err(
                src,
                pos,
                path,
                &format!(
                    "unknown node; expected {}",
                    fields(parent)
                        .map(|f| f.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
        let here = format!("{path}/{name}");
        let bad = |msg: &str| err(src, pos, &here, msg);
        if !f.many
            && let Some(first) = seen.insert(name, pos)
        {
            return Err(bad(&format!(
                "duplicate; first {}",
                err(src, first, &here, "definition").message()
            )));
        }
        if node.ty().is_some()
            || node
                .entries()
                .iter()
                .any(|e| e.ty().is_some() || e.name().is_some())
            || node.entries().len() != usize::from(f.kind != Block)
            || node.children().is_some() != f.block()
        {
            return Err(bad("invalid arguments, properties, annotation or children"));
        }
        let mut v = if let Some(children) = node.children() {
            decode(src, children, child_parent(parent, name), &here)?
        } else {
            Value::Null
        };
        if let Some(entry) = node.entries().first() {
            let arg = scalar(f.kind, entry.value())
                .ok_or_else(|| bad(&format!("expected {:?}", f.kind)))?;
            if let Some(id) = f.identity() {
                v[id] = arg;
            } else {
                v = arg;
            }
        }
        if f.many {
            obj.entry(f.key)
                .or_insert_with(|| Value::Array(vec![]))
                .as_array_mut()
                .unwrap()
                .push(v);
        } else {
            obj.insert(f.key.into(), v);
        }
    }
    for f in fields(parent) {
        if f.required && !obj.contains_key(f.key) {
            return Err(err(
                src,
                doc.span().offset(),
                path,
                &format!("missing {}", f.name),
            ));
        }
    }
    Ok(Value::Object(obj))
}
fn emit(out: &mut String, parent: &str, obj: &Value, depth: usize) {
    for f in fields(parent) {
        let val = &obj[f.key];
        if val.is_null() {
            continue;
        }
        let values = val
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(val));
        for v in values {
            out.push_str(&"    ".repeat(depth));
            out.push_str(f.name);
            if f.kind != Block {
                let arg = f.identity().map(|id| &v[id]).unwrap_or(v);
                out.push(' ');
                match arg {
                    Value::String(s) => {
                        out.push('"');
                        for c in s.chars() {
                            match c {
                                '"' | '\\' => {
                                    out.push('\\');
                                    out.push(c);
                                }
                                '\n' => out.push_str("\\n"),
                                '\r' => out.push_str("\\r"),
                                '\t' => out.push_str("\\t"),
                                c if c.is_control()
                                    || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'|'\u{200e}'|'\u{200f}'|'\u{061c}') =>
                                {
                                    out.push_str(&format!("\\u{{{:x}}}", c as u32))
                                }
                                _ => out.push(c),
                            }
                        }
                        out.push('"');
                    }
                    Value::Bool(b) => out.push_str(if *b { "#true" } else { "#false" }),
                    _ => out.push_str(&arg.to_string()),
                }
            }
            if f.block() {
                out.push_str(" {\n");
                emit(out, child_parent(parent, f.name), v, depth + 1);
                out.push_str(&"    ".repeat(depth));
                out.push('}');
            }
            out.push('\n');
        }
    }
}
impl Config {
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_kdl(text)
    }
    pub fn parse_kdl(text: &str) -> Result<Self, Error> {
        Self::decode_document(text, &Self::parse_document(text)?)
    }
    fn parse_document(text: &str) -> Result<KdlDocument, Error> {
        KdlDocument::parse_v2(text).map_err(|e| {
            // Recovery may report the opening brace before the offending child.
            // Keep only coordinates, never parser messages or source snippets.
            let mut positions = e.diagnostics.iter().map(|d| d.span.offset());
            let first = positions.next().unwrap_or(0);
            let mut message = String::from("invalid KDL v2 syntax");
            for offset in positions.take(7) {
                let location = err(text, offset, "root", "syntax error");
                message.push_str("; ");
                message.push_str(location.message());
            }
            err(text, first, "root", &message)
        })
    }
    fn decode_document(text: &str, doc: &KdlDocument) -> Result<Self, Error> {
        Self::decode_document_with(text, doc, true)
    }
    /// Decode with or without `validate`. The subscription store merge needs
    /// the main configuration before validation: a rule in the main file may
    /// name a `group:<subscription>` that only the store supplies, and
    /// validating the main file alone would reject a configuration that is
    /// valid once merged.
    fn decode_document_with(text: &str, doc: &KdlDocument, validate: bool) -> Result<Self, Error> {
        if doc.nodes().first().map(|n| n.name().value()) != Some("schema") {
            return Err(err(text, 0, "schema", "expected schema 1 first"));
        }
        let config: Self = serde_json::from_value(decode(text, doc, "root", "root")?)
            .map_err(|_| err(text, 0, "root", "missing or invalid field"))?;
        if validate {
            config.validate()?;
        }
        Ok(config)
    }
    pub fn to_kdl(&self) -> Result<String, Error> {
        self.validate()?;
        let value = serde_json::to_value(self)
            .map_err(|_| Error::new("config_encode", "invalid configuration value"))?;
        let mut out = String::new();
        emit(&mut out, "root", &value, 0);
        Ok(out)
    }
    pub fn kdl_reference() -> String {
        FIELDS
            .iter()
            .map(|f| {
                format!(
                    "{}/{} {:?} {}\n",
                    f.parent,
                    f.name,
                    f.kind,
                    if f.many && f.required {
                        "+"
                    } else if f.many {
                        "*"
                    } else if f.required {
                        "1"
                    } else {
                        "?"
                    }
                )
            })
            .collect()
    }
}
