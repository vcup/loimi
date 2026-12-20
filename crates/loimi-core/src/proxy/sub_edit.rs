//! Restrict local edits to one named subscription. Keep the source outside its span intact.
use crate::Config;
use kdl::{KdlDocument, KdlNode};

const INVALID: &str = "invalid subscription change";

pub(super) fn edit(text: &str, name: &str, replacement: Option<&str>) -> Result<String, String> {
    let doc = KdlDocument::parse_v2(text).map_err(|_| INVALID)?;
    let proxy = doc.get("proxy").ok_or(INVALID)?;
    let children = proxy.children().ok_or(INVALID)?;
    let matches = |n: &KdlNode| {
        n.name().value() == "subscription" && n.get(0).and_then(|v| v.as_string()) == Some(name)
    };
    let mut candidates = children.nodes().iter().filter(|n| matches(n));
    let old = candidates.next();
    if candidates.next().is_some() {
        return Err(INVALID.into());
    }
    let mut output = text.to_owned();
    match replacement {
        Some(input) => {
            let parsed = KdlDocument::parse_v2(input).map_err(|_| INVALID)?;
            let [new] = parsed.nodes() else {
                return Err(INVALID.into());
            };
            if !matches(new) || new.children().is_none() {
                return Err(INVALID.into());
            }
            // Only splice the parsed node, excluding its outer whitespace and terminator.
            let body = &input[new.span().offset()..new.span().offset() + new.span().len()];
            if let Some(old) = old {
                let start = old.span().offset();
                let end = start + old.span().len();
                output.replace_range(start..end, body);
            } else {
                let close = proxy.span().offset() + proxy.span().len() - 1;
                if text.as_bytes().get(close) != Some(&b'}') {
                    return Err(INVALID.into());
                }
                let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let lead = if text[..close].ends_with('\n') {
                    ""
                } else {
                    newline
                };
                output.insert_str(close, &format!("{lead}    {body}{newline}"));
            }
        }
        None => {
            let old = old.ok_or(INVALID)?;
            let start = old.span().offset();
            let end = start + old.span().len();
            if text[end..].starts_with(';') {
                output.remove(end);
            }
            output.replace_range(start..end, "");
        }
    }
    verify_scope(text, &output, name, replacement.is_some())?;
    Ok(output)
}

/// Edit one named subscription in a store fragment. The store holds only
/// top-level `subscription` nodes (comments and whitespace are fine); the
/// same splice-and-reparse discipline as [`edit`] keeps every other node and
/// comment byte-identical.
pub(super) fn edit_store(
    text: &str,
    name: &str,
    replacement: Option<&str>,
) -> Result<String, String> {
    let doc = KdlDocument::parse_v2(text).map_err(|_| INVALID)?;
    let matches = |n: &KdlNode| {
        n.name().value() == "subscription" && n.get(0).and_then(|v| v.as_string()) == Some(name)
    };
    let mut candidates = doc.nodes().iter().filter(|n| matches(n));
    let old = candidates.next();
    if candidates.next().is_some() {
        return Err(INVALID.into());
    }
    let mut output = text.to_owned();
    match replacement {
        Some(input) => {
            let parsed = KdlDocument::parse_v2(input).map_err(|_| INVALID)?;
            let [new] = parsed.nodes() else {
                return Err(INVALID.into());
            };
            if !matches(new) || new.children().is_none() {
                return Err(INVALID.into());
            }
            let body = &input[new.span().offset()..new.span().offset() + new.span().len()];
            if let Some(old) = old {
                let start = old.span().offset();
                let end = start + old.span().len();
                output.replace_range(start..end, body);
            } else {
                let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
                let lead = if text.is_empty() || text.ends_with('\n') {
                    ""
                } else {
                    newline
                };
                output.push_str(&format!("{lead}{body}"));
            }
        }
        None => {
            let old = old.ok_or(INVALID)?;
            let start = old.span().offset();
            let end = start + old.span().len();
            if text[end..].starts_with(';') {
                output.remove(end);
            }
            output.replace_range(start..end, "");
        }
    }
    verify_store_scope(text, &output, name, replacement.is_some())?;
    Ok(output)
}

/// Compare the store before and after the splice with the target subscription
/// removed. Any change to a neighboring node (or to the target's position) is
/// a splice bug and is refused before anything is written.
fn verify_store_scope(before: &str, after: &str, name: &str, present: bool) -> Result<(), String> {
    // Compare the decoded subscriptions, not KDL nodes: node equality includes
    // trivia, and the splice legitimately changes the whitespace around a node.
    let without_target = |text: &str| -> Result<
        (Vec<super::subscription::Subscription>, Option<usize>),
        String,
    > {
        let wrapped = format!(
            "schema 1\nmanagement {{ listen \"127.0.0.1:1\"; token \"0123456789abcdef0123456789abcdef\"; }}\ndns {{ upstream \"192.0.2.1:53\"; }}\nlan {{ enabled #true; interface \"lan0\"; address \"192.168.1.1/24\"; pool-start \"192.168.1.5\"; pool-end \"192.168.1.50\"; lease-path \"/tmp/test.leases\"; }}\nproxy {{ default \"reject\"; {text} }}"
        );
        let mut config = Config::parse_kdl(&wrapped).map_err(|_| INVALID.to_owned())?;
        let subs = &mut config.proxy.as_mut().ok_or(INVALID)?.subscriptions;
        let position = subs.iter().position(|s| s.name == name);
        if let Some(index) = position {
            subs.remove(index);
        }
        Ok((subs.clone(), position))
    };
    let (original, old) = without_target(before)?;
    let (result, new) = without_target(after)?;
    if original != result
        || new.is_some() != present
        || (present && old.is_some() && old != new)
        || (!present && old.is_none())
    {
        return Err(INVALID.into());
    }
    Ok(())
}

// Reparse both documents to catch changes to neighboring nodes caused by
// comments, terminators or continuations across the splice boundary.
fn verify_scope(before: &str, after: &str, name: &str, present: bool) -> Result<(), String> {
    let without_target = |text: &str| {
        let mut config = Config::parse_kdl(text).map_err(|_| INVALID)?;
        let subs = &mut config.proxy.as_mut().ok_or(INVALID)?.subscriptions;
        let pos = subs.iter().position(|s| s.name == name);
        if let Some(i) = pos {
            subs.remove(i);
        }
        Ok::<_, &str>((config, pos))
    };
    let (original, old) = without_target(before)?;
    let (result, new) = without_target(after)?;
    if original != result
        || new.is_some() != present
        || (present && old.is_some() && old != new)
        || (!present && old.is_none())
    {
        return Err(INVALID.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = r#"schema 1
management { listen "127.0.0.1:8000"; token "01234567890123456789012345678901"; }
dns { upstream "192.0.2.1:53"; }
lan { enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }
proxy { default "reject"; /* 留存 */ }
"#;
    const SUB: &str =
        r#"subscription "feed" { url "https://example.org/private"; interval-secs 600; }"#;
    #[test]
    fn crlf_and_adjacent_subscriptions() {
        let input = BASE
            .replace(
                "default",
                &format!("{}; default", SUB.replace("feed", "another")),
            )
            .replace('\n', "\r\n");
        let added = edit(&input, "feed", Some(SUB)).unwrap();
        assert!(added.contains(&format!("\r\n    {SUB}\r\n")));
        let after = edit(&added, "feed", None).unwrap();
        assert!(after.contains(&SUB.replace("feed", "another")));
    }
    #[test]
    fn scoped_edits() {
        let spaced = BASE.replace("default", &format!("{SUB}; /* keep */ default"));
        assert!(Config::parse_kdl(&spaced).is_ok());
        assert!(edit(&spaced, "feed", None).unwrap().contains("/* keep */"));
        let added = edit(BASE, "feed", Some(SUB)).unwrap();
        assert!(added.contains(SUB));
        let original = BASE.replace(
            "default",
            &format!(
                "// 前注释
{SUB}; /* 后注释 */ default"
            ),
        );
        let updated = edit(
            &original,
            "feed",
            Some(&format!(
                "{};
",
                SUB.replace("600", "700")
            )),
        )
        .unwrap();
        assert_eq!(updated, original.replace("600", "700"));
        assert_eq!(
            edit(&original, "feed", None).unwrap(),
            original.replace(&format!("{SUB};"), "")
        );
    }
    #[test]
    fn scope_guard_rejects_neighbor_changes() {
        let with = BASE.replace("default", &format!("{SUB};default"));
        for other in [
            with.replace("reject", "direct"),
            with.replace("192.0.2.1:53", "192.0.2.3:53"),
            BASE.into(),
        ] {
            assert_eq!(
                verify_scope(BASE, &other, "feed", true).unwrap_err(),
                INVALID
            );
        }
        assert_eq!(
            verify_scope(&with, &with, "feed", false).unwrap_err(),
            INVALID
        );
    }
    #[test]
    fn inline_comments_multiline_and_adjacent_terminators() {
        let another = SUB.replace("feed", "another");
        for nl in ["\n", "\r\n"] {
            let body = format!(
                r#"subscription "feed" {{{nl}    // url{nl}    url "https://example.org/private"{nl}    interval-secs 900{nl}}}"#
            );
            for sep in [
                ";".to_string(),
                format!("; // tail{nl}"),
                format!("// tail{nl}"),
            ] {
                let input = BASE
                    .replace('\n', nl)
                    .replace("default", &format!("{SUB}{sep}{another};default"));
                assert!(Config::parse_kdl(&input).is_ok(), "input {sep:?}");
                assert!(
                    Config::parse_kdl(&input.replace(SUB, &body)).is_ok(),
                    "desired {sep:?}"
                );
                let replaced = edit(&input, "feed", Some(&format!("{body}; // ignored"))).unwrap();
                assert_eq!(replaced, input.replace(SUB, &body));
                let removed = edit(&replaced, "feed", None).unwrap();
                assert_eq!(
                    removed,
                    input.replacen(
                        &format!("{SUB}{}", if sep.starts_with(';') { ";" } else { "" }),
                        "",
                        1
                    )
                );
            }
        }
    }
    #[test]
    fn reject_injection_and_broken_references() {
        for input in [
            format!(
                "{SUB}
rule {{ action direct; }}"
            ),
            SUB.replace("feed", "other"),
            SUB.replace("600", "0"),
            format!(
                "{SUB}
{SUB}"
            ),
            "private {".into(),
        ] {
            assert_eq!(edit(BASE, "feed", Some(&input)).unwrap_err(), INVALID);
        }
        assert_eq!(edit(BASE, "feed", None).unwrap_err(), INVALID);
        let bound = edit(BASE, "feed", Some(SUB))
            .unwrap()
            .replace("reject", "group:feed");
        assert_eq!(edit(&bound, "feed", None).unwrap_err(), INVALID);
    }
}
