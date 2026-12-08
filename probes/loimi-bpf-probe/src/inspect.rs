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
    let class = match elf.is_64() {
        true => "ELF64",
        false => "ELF32",
    };
    let machine = format!("{:?}", elf.architecture());
    if !elf.is_64() || machine != "Bpf" {
        return Err(format!(
            "expected little-endian ELF64 BPF, got {class} / {machine}"
        ));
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
    let license_section = elf
        .section_by_name("license")
        .ok_or("missing license section")?;
    let license = String::from_utf8_lossy(license_section.data().unwrap_or_default())
        .trim_end_matches('\0')
        .to_owned();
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
    if !object.programs.contains_key("probe_ingress") {
        return Err("missing probe_ingress classifier entry point".to_owned());
    }
    if object.maps.len() != 1 {
        return Err(format!(
            "expected exactly one map, found {}",
            object.maps.len()
        ));
    }
    let (name, map) = object.maps.iter().next().ok_or("missing PKT_COUNT map")?;
    if name != "PKT_COUNT"
        || map.map_type() != aya_obj::generated::bpf_map_type::BPF_MAP_TYPE_PERCPU_ARRAY as u32
        || map.max_entries() != 1
        || map.key_size() != 4
        || map.value_size() != 8
    {
        return Err(format!(
            "unexpected map definition: {name}, type={}, max_entries={}, key_size={}, value_size={}",
            map.map_type(),
            map.max_entries(),
            map.key_size(),
            map.value_size()
        ));
    }
    Ok(json!({
        "schema_version": 2,
        "status": "passed",
        "object": {"path": path, "bytes": bytes.len(), "sha256": sha256},
        "elf": {"class": class, "machine": "BPF"},
        "btf": {"present": true, "extensions_present": true, "core_relocations": object.has_btf_relocations()},
        "maps": [{"name": name, "type": "percpu_array", "max_entries": map.max_entries()}],
        "sections": sections,
        "license": license,
        "programs": ["probe_ingress"]
    }))
}
