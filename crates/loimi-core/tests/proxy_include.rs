use loimi_core::Config;
use std::fs;
const MAIN: &str = r#"schema 1
management { listen "127.0.0.1:8787"; token "0123456789abcdef0123456789abcdef"; }
dns { upstream "192.0.2.1:53"; }
lan { enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }
proxy {
    include "nodes.kdl"
    default "node:edge"
}
"#;
const NODE: &str = r#"node "edge" { protocol "http"; host "192.0.2.1"; port 3128; }"#;

#[test]
fn aggregate_limit_and_fragment_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.kdl");
    let fragment = dir.path().join("nodes.kdl");
    fs::write(&fragment, NODE).unwrap();
    let mut text = format!("{MAIN}//");
    text.push_str(&"x".repeat(4 * 1024 * 1024 - text.len() - NODE.len()));
    fs::write(&main, &text).unwrap();
    Config::load(&main).unwrap();
    fs::write(&fragment, format!("{NODE} ")).unwrap();
    assert!(Config::load(&main).is_err());
    fs::write(&main, MAIN).unwrap();
    fs::set_permissions(&fragment, fs::Permissions::from_mode(0o660)).unwrap();
    assert!(Config::load(&main).is_err());
    fs::set_permissions(&fragment, fs::Permissions::from_mode(0o600)).unwrap();
    Config::load(&main).unwrap();
    fs::hard_link(&fragment, dir.path().join("alias.kdl")).unwrap();
    assert!(Config::load(&main).is_err());
}

#[test]
fn fragment_limits() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.kdl");
    let mut includes = String::new();
    for i in 0..33 {
        fs::write(
            dir.path().join(format!("{i}.kdl")),
            if i == 0 { NODE } else { "// empty" },
        )
        .unwrap();
        includes.push_str(&format!(r#"include "{i}.kdl"; "#));
        if i >= 31 {
            fs::write(&main, MAIN.replace(r#"include "nodes.kdl""#, &includes)).unwrap();
            assert_eq!(Config::load(&main).is_ok(), i == 31);
        }
    }
    fs::write(&main, MAIN).unwrap();
    let path = dir.path().join("nodes.kdl");
    let mut padded = format!("{NODE} //");
    padded.push_str(&"x".repeat(1024 * 1024 - padded.len()));
    fs::write(&path, &padded).unwrap();
    Config::load(&main).unwrap();
    padded.push('x');
    fs::write(&path, padded).unwrap();
    assert!(Config::load(&main).is_err());
}

#[test]
fn single_file_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("single.kdl");
    let link = dir.path().join("active.kdl");
    let inline = MAIN.replace(r#"include "nodes.kdl""#, NODE);
    fs::write(&path, &inline).unwrap();
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert_eq!(Config::load(link).unwrap(), Config::parse(&inline).unwrap());
}

#[test]
fn local_proxy_fragment() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.kdl");
    let fragment = dir.path().join("nodes.kdl");
    fs::write(&main, MAIN).unwrap();
    fs::write(&fragment, NODE).unwrap();
    assert!(Config::parse(MAIN).is_err());
    let inline = MAIN.replace(r#"include "nodes.kdl""#, NODE);
    assert_eq!(
        Config::load(&main).unwrap(),
        Config::parse(&inline).unwrap()
    );
    fs::write(&fragment, format!("{NODE}\n{NODE}")).unwrap();
    assert!(Config::load(&main).is_err());
    fs::write(&fragment, MAIN).unwrap();
    assert!(Config::load(&main).is_err());
    let other = dir.path().join("other.kdl");
    fs::write(&other, NODE).unwrap();
    fs::remove_file(&fragment).unwrap();
    std::os::unix::fs::symlink(&other, &fragment).unwrap();
    assert!(Config::load(&main).is_err());
}

#[test]
fn fragment_order_and_scope() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.kdl");
    let directive = r#"include "nodes.kdl""#;
    let rule = r#"rule { port "80"; action "node:edge"; }"#;
    let text = MAIN.replace(
        directive,
        r#"include "nodes.kdl"
    include "rules.kdl"
    rule { port "80"; action "reject"; }"#,
    );
    fs::write(&main, &text).unwrap();
    fs::write(dir.path().join("nodes.kdl"), NODE).unwrap();
    fs::write(dir.path().join("rules.kdl"), rule).unwrap();
    let inline = text
        .replace(directive, NODE)
        .replace(r#"include "rules.kdl""#, rule);
    assert_eq!(
        Config::load(&main).unwrap(),
        Config::parse(&inline).unwrap()
    );
    for name in [
        "../nodes.kdl",
        "./nodes.kdl",
        "/nodes.kdl",
        "https://private.test/nodes.kdl",
    ] {
        fs::write(&main, MAIN.replace("nodes.kdl", name)).unwrap();
        let error = Config::load(&main).unwrap_err();
        assert!(!error.message().contains(name));
    }
    fs::write(&main, MAIN).unwrap();
    fs::write(dir.path().join("nodes.kdl"), r#"include "second.kdl""#).unwrap();
    fs::write(dir.path().join("second.kdl"), NODE).unwrap();
    assert!(Config::load(&main).is_err());
}
