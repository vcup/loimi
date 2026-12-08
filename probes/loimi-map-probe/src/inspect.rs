use object::{Object as _, ObjectSection as _};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn inspect(path: &str, expect_sha256: Option<&str>) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    inspect_bytes(&bytes, path, expect_sha256)
}

pub fn inspect_bytes(
    bytes: &[u8],
    path: &str,
    expect_sha256: Option<&str>,
) -> Result<Value, String> {
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    if let Some(expected) = expect_sha256 {
        if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(
                "--expect-sha256 must contain exactly 64 hexadecimal characters".to_owned(),
            );
        }
        if !expected.eq_ignore_ascii_case(&sha256) {
            return Err(format!(
                "sha256 mismatch: expected {expected}, got {sha256}"
            ));
        }
    }
    let elf = object::read::File::parse(bytes).map_err(|error| format!("invalid ELF: {error}"))?;
    if !elf.is_64() || format!("{:?}", elf.architecture()) != "Bpf" {
        return Err("expected little-endian ELF64 BPF".to_owned());
    }
    let mut sections = Vec::new();
    for section in elf.sections() {
        if let Ok(name) = section.name() {
            sections.push(name.to_owned());
        }
    }
    for required in ["classifier", ".maps", ".BTF", ".BTF.ext", "license"] {
        if !sections.iter().any(|section| section == required) {
            return Err(format!("missing required ELF section {required}"));
        }
    }
    let license = elf
        .section_by_name("license")
        .and_then(|section| section.data().ok())
        .map(|data| {
            String::from_utf8_lossy(data)
                .trim_end_matches('\0')
                .to_owned()
        })
        .ok_or("missing license data")?;
    if license != "Dual BSD/GPL" {
        return Err(format!(
            "unexpected license {license:?}; expected Dual BSD/GPL"
        ));
    }
    let object = aya_obj::Object::parse(bytes)
        .map_err(|error| format!("invalid eBPF/BTF object: {error}"))?;
    if object.btf.is_none() || object.btf_ext.is_none() {
        return Err("BTF and BTF.ext must both parse".to_owned());
    }
    if object.programs.len() != 1 || !object.programs.contains_key("map_probe_ingress") {
        return Err("expected exactly the map_probe_ingress classifier".to_owned());
    }
    if !object.maps.keys().all(|name| {
        matches!(name.as_str(), "SLOT_COUNTER" | "ACTIVE_SLOT") || name.starts_with(".rodata")
    }) {
        return Err(format!(
            "unexpected map or data section in map-in-map object: {:?}",
            object.maps.keys().collect::<Vec<_>>()
        ));
    }
    let outer = object
        .maps
        .get("SLOT_COUNTER")
        .ok_or("missing SLOT_COUNTER")?;
    let inner = inner_template(outer)?;
    let active = object
        .maps
        .get("ACTIVE_SLOT")
        .ok_or("missing ACTIVE_SLOT")?;
    validate_map_set(outer, &inner, active)?;
    Ok(json!({
        "schema_version": 1, "status": "passed",
        "object": {"path": path, "bytes": bytes.len(), "sha256": sha256},
        "elf": {"class": "ELF64", "machine": "BPF"},
        "btf": {"present": true, "extensions_present": true},
        "maps": [
            {"name": "SLOT_COUNTER", "type": "array_of_maps", "key_size": 4,
             "value_size": 4, "max_entries": 2, "inner_template": {
                 "type": "percpu_array", "key_size": 4, "value_size": 8, "max_entries": 1}},
            {"name": "ACTIVE_SLOT", "type": "array", "key_size": 4,
             "value_size": 4, "max_entries": 1}
        ],
        "sections": sections, "license": license, "programs": ["map_probe_ingress"]
    }))
}

fn inner_template(outer: &aya_obj::Map) -> Result<aya_obj::Map, String> {
    outer
        .inner()
        .ok_or_else(|| "SLOT_COUNTER has no BTF inner map template".to_owned())
}

fn validate_inner_template(inner: &aya_obj::Map) -> Result<(), String> {
    use aya_obj::generated::bpf_map_type::BPF_MAP_TYPE_PERCPU_ARRAY;
    if inner.inner().is_some() {
        return Err("multi-level map-in-map templates are not supported".to_owned());
    }
    validate_shape(inner, BPF_MAP_TYPE_PERCPU_ARRAY, 4, 8, 1)
        .map_err(|error| format!("unexpected inner template: {error}"))
}

fn validate_map_set(
    outer: &aya_obj::Map,
    inner: &aya_obj::Map,
    active: &aya_obj::Map,
) -> Result<(), String> {
    use aya_obj::generated::bpf_map_type::{BPF_MAP_TYPE_ARRAY, BPF_MAP_TYPE_ARRAY_OF_MAPS};
    validate_shape(outer, BPF_MAP_TYPE_ARRAY_OF_MAPS, 4, 4, 2)?;
    validate_shape(active, BPF_MAP_TYPE_ARRAY, 4, 4, 1)?;
    validate_inner_template(inner)
}

fn validate_shape(
    map: &aya_obj::Map,
    map_type: aya_obj::generated::bpf_map_type,
    key_size: u32,
    value_size: u32,
    max_entries: u32,
) -> Result<(), String> {
    if map.map_type() != map_type as u32
        || map.key_size() != key_size
        || map.value_size() != value_size
        || map.max_entries() != max_entries
    {
        return Err(format!(
            "unexpected map-in-map template definition: type={}, key={}, value={}, entries={}",
            map.map_type(),
            map.key_size(),
            map.value_size(),
            map.max_entries()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aya_obj::{
        EbpfSectionKind,
        generated::bpf_map_type::{
            BPF_MAP_TYPE_ARRAY, BPF_MAP_TYPE_ARRAY_OF_MAPS, BPF_MAP_TYPE_PERCPU_ARRAY,
        },
        maps::{LegacyMap, PinningType, bpf_map_def},
    };

    fn definition(map_type: u32, key_size: u32, value_size: u32, max_entries: u32) -> bpf_map_def {
        bpf_map_def {
            map_type,
            key_size,
            value_size,
            max_entries,
            map_flags: 0,
            id: 0,
            pinning: PinningType::None,
        }
    }

    fn map(def: bpf_map_def, inner_def: Option<bpf_map_def>) -> aya_obj::Map {
        aya_obj::Map::Legacy(LegacyMap {
            def,
            inner_def,
            section_index: 0,
            section_kind: EbpfSectionKind::Undefined,
            symbol_index: None,
            data: Vec::new(),
        })
    }

    fn valid_maps() -> (aya_obj::Map, aya_obj::Map, aya_obj::Map) {
        let inner_def = definition(BPF_MAP_TYPE_PERCPU_ARRAY as u32, 4, 8, 1);
        let outer = map(
            definition(BPF_MAP_TYPE_ARRAY_OF_MAPS as u32, 4, 4, 2),
            Some(inner_def),
        );
        let inner = map(inner_def, None);
        let active = map(definition(BPF_MAP_TYPE_ARRAY as u32, 4, 4, 1), None);
        (outer, inner, active)
    }

    #[test]
    fn validates_the_btf_inner_template_shape() {
        let (outer, inner, active) = valid_maps();
        assert_eq!(inner_template(&outer).unwrap().value_size(), 8);
        assert!(validate_map_set(&outer, &inner, &active).is_ok());
    }

    #[test]
    fn rejects_missing_inner_template() {
        let (_, _, _) = valid_maps();
        let outer = map(definition(BPF_MAP_TYPE_ARRAY_OF_MAPS as u32, 4, 4, 2), None);
        let error = inner_template(&outer).unwrap_err();
        assert!(error.contains("no BTF inner map template"));
    }

    #[test]
    fn rejects_wrong_inner_type_and_dimensions() {
        let (outer, _, active) = valid_maps();
        for def in [
            definition(BPF_MAP_TYPE_ARRAY as u32, 4, 8, 1),
            definition(BPF_MAP_TYPE_PERCPU_ARRAY as u32, 4, 4, 1),
            definition(BPF_MAP_TYPE_PERCPU_ARRAY as u32, 4, 8, 2),
        ] {
            let error = validate_map_set(&outer, &map(def, None), &active).unwrap_err();
            assert!(error.contains("inner template"));
        }
    }

    #[test]
    fn rejects_multi_level_inner_template() {
        let (_, inner, _) = valid_maps();
        let nested = map(
            definition(BPF_MAP_TYPE_PERCPU_ARRAY as u32, 4, 8, 1),
            Some(definition(BPF_MAP_TYPE_PERCPU_ARRAY as u32, 4, 8, 1)),
        );
        assert!(validate_inner_template(&inner).is_ok());
        assert!(
            validate_inner_template(&nested)
                .unwrap_err()
                .contains("multi-level")
        );
    }
}
