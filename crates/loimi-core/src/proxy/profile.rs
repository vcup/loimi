//! Passive Clash configuration. Never execute providers or merge this into local policy.
use base64::{Engine, engine::general_purpose::*};
use serde::Serialize;
use serde_yaml_ng::{Mapping, Value};
use std::fmt;

/// Values, section names, and even mapping keys may contain secrets. Only the
/// summary is suitable for diagnostics. Node definitions live in the node catalog.
#[derive(Clone, Default, PartialEq)]
pub struct Profile(
    Mapping,
    pub(super) super::providers::Providers,
    pub(super) std::collections::BTreeMap<String, Vec<String>>,
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ProfileSummary {
    pub sections: usize,
    pub proxy_groups: usize,
    pub rules: usize,
    pub unavailable_process_rules: usize,
    pub proxy_providers: usize,
    pub rule_providers: usize,
    pub dns: bool,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.summary().fmt(f)
    }
}

impl Profile {
    /// Extract ancillary data from an already validated subscription. A plain
    /// node list or SIP008 document has no Clash sections.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        const INVALID: &str = "invalid subscription profile";
        let raw = std::str::from_utf8(bytes)
            .map_err(|_| INVALID)?
            .trim_start_matches('\u{feff}')
            .trim();
        let decoded = if !raw.contains(':') {
            let compact = raw.split_ascii_whitespace().collect::<String>();
            [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
                .iter()
                .find_map(|e| e.decode(&compact).ok())
                .and_then(|b| String::from_utf8(b).ok())
        } else {
            None
        };
        let text = decoded.as_deref().unwrap_or(raw).trim();
        if text.starts_with('[') || super::feeds::node_list(text) {
            return Ok(Self::default());
        }
        let mut fields: Mapping = serde_yaml_ng::from_str(text).map_err(|_| INVALID)?;
        if fields.remove("proxies").is_none() && fields.contains_key("servers") {
            return Ok(Self::default());
        }
        Ok(Self(fields, Default::default(), Default::default()))
    }

    /// Trusted callers only. Values may contain credentials and remote URLs.
    pub fn section(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Includes unknown sections and nested values. Do not log or publish.
    pub fn sections(&self) -> &Mapping {
        &self.0
    }

    pub fn summary(&self) -> ProfileSummary {
        let items = |name| {
            self.section(name)
                .and_then(Value::as_sequence)
                .map_or(0, Vec::len)
        };
        let providers = |name| {
            self.section(name)
                .and_then(Value::as_mapping)
                .map_or(0, Mapping::len)
        };
        ProfileSummary {
            sections: self.0.len(),
            proxy_groups: items("proxy-groups"),
            rules: items("rules"),
            unavailable_process_rules: self
                .section("rules")
                .and_then(Value::as_sequence)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|rule| {
                    rule.split_once(',')
                        .is_some_and(|(kind, _)| kind.trim() == "PROCESS-NAME")
                })
                .count(),
            proxy_providers: providers("proxy-providers"),
            rule_providers: providers("rule-providers"),
            dns: self.section("dns").is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_unknown_data_without_publishing_secrets() {
        let yaml = r#"proxies: [{name: confidential-node}]
proxy-groups: [{name: confidential-group, type: select}]
rules: ["DOMAIN,confidential.example,DIRECT", "MATCH,REJECT"]
dns: {enable: false}
proxy-providers: {confidential-source: {url: https://invalid.test/confidential}}
rule-providers: {confidential-rule: {type: http}}
confidential-key: [false, {nested: [3, null]}]
"#;
        let profile = Profile::parse(yaml.as_bytes()).unwrap();
        assert_eq!(
            profile,
            Profile::parse(URL_SAFE_NO_PAD.encode(yaml).as_bytes()).unwrap()
        );
        assert!(profile.section("proxies").is_none());
        assert_eq!(profile.sections()["confidential-key"][1]["nested"][0], 3);
        assert_eq!(profile.section("rules").unwrap()[1], "MATCH,REJECT");
        assert_eq!(
            profile.summary(),
            ProfileSummary {
                sections: 6,
                proxy_groups: 1,
                rules: 2,
                unavailable_process_rules: 0,
                proxy_providers: 1,
                rule_providers: 1,
                dns: true
            }
        );
        assert!(!format!("{profile:?}").contains("confidential"));
        assert!(
            !serde_json::to_string(&profile.summary())
                .unwrap()
                .contains("confidential")
        );
    }

    #[test]
    fn ignores_node_formats_and_redacts_parse_errors() {
        for input in [
            r#"{"servers":[],"version":1}"#,
            "[]",
            "ss://example",
            "shadowsocks=example",
            "STATUS=abc\nss://example",
        ] {
            assert_eq!(
                Profile::parse(input.as_bytes()).unwrap(),
                Profile::default()
            );
        }
        assert!(
            !Profile::parse(b"confidential: [")
                .unwrap_err()
                .contains("confidential")
        );
    }
}
