//! Exercise published examples through the same parser as `loimi config check`.
use loimi_core::config::Config;

fn examples(markdown: &str) -> impl Iterator<Item = &str> {
    markdown
        .split("```kdl\n")
        .skip(1)
        .map(|block| block.split_once("\n```").expect("unclosed KDL fence").0)
}

fn check(label: &str, text: &str) {
    let config = Config::parse_kdl(text).unwrap_or_else(|error| panic!("{label}: {error}"));
    let canonical = config.to_kdl().unwrap();
    let reloaded = Config::parse_kdl(&canonical).unwrap();
    assert_eq!(config, reloaded, "{label}");
    assert_eq!(canonical, reloaded.to_kdl().unwrap(), "{label}");
}

#[test]
fn published_examples_round_trip() {
    let guide = include_str!("../../../docs/product/configuration.md");
    check("manual", examples(guide).next().unwrap());
    let quickstart = include_str!("../../../docs/product/gateway-quickstart.md");
    let blocks: Vec<_> = examples(quickstart).collect();
    let [base, wan, dhcp, lan, multi, zone] = blocks.as_slice() else {
        panic!("update the example combinations when adding or removing KDL blocks");
    };
    check("management", base);
    check("static gateway", &format!("{base}\n{wan}\n{lan}"));
    check("DHCP gateway", &format!("{base}\n{dhcp}\n{lan}"));
    let management = base.split_once("\ndns {").unwrap().0;
    check("multiple uplinks", &format!("{management}\n{multi}"));
    check("local zone", &format!("{management}\ndns {{\n{zone}\n}}"));
}

#[test]
fn published_schema_tracks_registry() {
    let reference = include_str!("../../../docs/product/config-schema.md");
    let rows: Vec<_> = reference.lines().filter(|s| s.starts_with("| `")).collect();
    let registry = Config::kdl_reference();
    assert_eq!(rows.len(), registry.lines().count());
    for (row, field) in rows.iter().zip(registry.lines()) {
        let path = field.split_whitespace().next().unwrap();
        assert!(row.starts_with(&format!("| `{path}` |")), "{field}");
    }
}
