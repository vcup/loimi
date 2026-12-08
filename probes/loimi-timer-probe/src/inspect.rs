use object::{Object as _, ObjectSection as _, ObjectSymbol as _};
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
    let sections: Vec<String> = elf
        .sections()
        .filter_map(|section| section.name().ok().map(str::to_owned))
        .collect();
    for required in [
        "classifier",
        ".text",
        ".maps",
        ".BTF",
        ".BTF.ext",
        "license",
    ] {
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
    if object.programs.len() != 1 || !object.programs.contains_key("timer_gate") {
        return Err("expected exactly the timer_gate classifier".to_owned());
    }
    if !object.maps.keys().all(|name| {
        matches!(name.as_str(), "TIMER_VALUE" | "CONTROL") || name.starts_with(".rodata")
    }) {
        return Err(format!(
            "unexpected map or data section in timer object: {:?}",
            object.maps.keys().collect::<Vec<_>>()
        ));
    }
    let timer = object
        .maps
        .get("TIMER_VALUE")
        .ok_or("missing TIMER_VALUE")?;
    let control = object.maps.get("CONTROL").ok_or("missing CONTROL")?;
    validate_map(timer, 4, 24, 1)?;
    validate_map(control, 4, 4, 1)?;
    let aya_obj::Map::Btf(timer) = timer else {
        return Err("TIMER_VALUE must carry BTF map definition".to_owned());
    };
    if timer.def.btf_value_type_id == 0 {
        return Err("TIMER_VALUE has no BTF value type".to_owned());
    }
    let btf = elf
        .section_by_name(".BTF")
        .and_then(|section| section.data().ok())
        .ok_or("missing .BTF data")?;
    let value_type = timer.def.btf_value_type_id as usize;
    // aya-obj reserves BTF id 0 in addition to the encoded void record.
    let layout = timer_layout(btf, value_type.saturating_sub(1))?;
    validate_timer_layout(layout)?;
    let callback = callback_json(&elf, btf, value_type.saturating_sub(1))?;

    Ok(json!({
        "schema_version": 1, "status": "passed",
        "object": {"path": path, "bytes": bytes.len(), "sha256": sha256},
        "elf": {"class": "ELF64", "machine": "BPF"},
        "btf": {"present": true, "extensions_present": true, "timer_value_type_id": value_type},
        "maps": [
            {"name": "TIMER_VALUE", "type": "array", "key_size": 4,
             "value_size": 24, "max_entries": 1, "timer_offset": layout.timer_offset,
             "timer_size": layout.timer_size, "ticks_offset": layout.ticks_offset,
             "ticks_type": "u64", "ticks_size": layout.ticks_size},
            {"name": "CONTROL", "type": "array", "key_size": 4,
             "value_size": 4, "max_entries": 1}
        ],
        "sections": sections, "license": license, "programs": ["timer_gate"], "callback": callback
    }))
}

fn validate_map(map: &aya_obj::Map, key: u32, value: u32, entries: u32) -> Result<(), String> {
    use aya_obj::generated::bpf_map_type::BPF_MAP_TYPE_ARRAY;
    if map.map_type() != BPF_MAP_TYPE_ARRAY as u32
        || map.key_size() != key
        || map.value_size() != value
        || map.max_entries() != entries
    {
        return Err(format!(
            "unexpected timer map: type={}, key={}, value={}, entries={}",
            map.map_type(),
            map.key_size(),
            map.value_size(),
            map.max_entries()
        ));
    }
    Ok(())
}

struct BtfType<'a> {
    kind: u32,
    vlen: u32,
    type_id: u32,
    name_offset: u32,
    payload: &'a [u8],
}

fn btf_type(btf: &[u8], index: usize) -> Result<BtfType<'_>, String> {
    if btf.len() < 24 || u16::from_le_bytes([btf[0], btf[1]]) != 0xeb9f {
        return Err("invalid .BTF header".to_owned());
    }
    let type_off = u32::from_le_bytes(btf[8..12].try_into().unwrap()) as usize;
    let type_len = u32::from_le_bytes(btf[12..16].try_into().unwrap()) as usize;
    let start = 24usize.checked_add(type_off).ok_or("BTF offset overflow")?;
    let end = start.checked_add(type_len).ok_or("BTF length overflow")?;
    let mut cursor = start;
    for _ in 0..index {
        if cursor.checked_add(12).is_none_or(|value| value > end) {
            return Err(format!(
                "BTF type index {index} outside data: cursor={cursor:#x}, end={end:#x}"
            ));
        }
        let record = cursor;
        let info = u32::from_le_bytes(btf[record + 4..record + 8].try_into().unwrap());
        let (kind, vlen) = ((info >> 24) & 0x1f, info & 0xffff);
        cursor = record + 12 + btf_payload_size(kind, vlen);
        if cursor > end {
            return Err("BTF type extends beyond data".to_owned());
        }
    }
    if cursor.checked_add(12).is_none_or(|value| value > end) {
        return Err(format!(
            "BTF type index {index} outside data: cursor={cursor:#x}, end={end:#x}"
        ));
    }
    let record = cursor;
    let info = u32::from_le_bytes(btf[record + 4..record + 8].try_into().unwrap());
    let (kind, vlen) = ((info >> 24) & 0x1f, info & 0xffff);
    let size = btf_payload_size(kind, vlen);
    let payload = btf
        .get(record + 12..record + 12 + size)
        .ok_or("BTF type extends beyond data")?;
    Ok(BtfType {
        kind,
        vlen,
        type_id: u32::from_le_bytes(btf[record + 8..record + 12].try_into().unwrap()),
        name_offset: u32::from_le_bytes(btf[record..record + 4].try_into().unwrap()),
        payload,
    })
}

fn btf_payload_size(kind: u32, vlen: u32) -> usize {
    match kind {
        1 => 4,
        3 => 12,
        4 | 5 | 15 | 19 => vlen as usize * 12,
        6 => vlen as usize * 8,
        13 => vlen as usize * 8,
        14 | 17 => 4,
        _ => 0,
    }
}

fn btf_name(btf: &[u8], name_offset: u32) -> Result<String, String> {
    let str_off = u32::from_le_bytes(btf[16..20].try_into().unwrap()) as usize;
    let str_len = u32::from_le_bytes(btf[20..24].try_into().unwrap()) as usize;
    let start = 24usize
        .checked_add(str_off)
        .and_then(|value| value.checked_add(name_offset as usize))
        .ok_or("BTF string offset overflow")?;
    let end = start
        .checked_add(str_len.saturating_sub(name_offset as usize))
        .ok_or("BTF string overflow")?;
    let data = btf.get(start..end).ok_or("BTF string outside data")?;
    let len = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    String::from_utf8(data[..len].to_vec()).map_err(|error| format!("invalid BTF string: {error}"))
}

#[derive(Clone, Copy, Debug)]
struct TimerLayout {
    total_size: u32,
    timer_offset: u32,
    timer_size: u32,
    ticks_offset: u32,
    ticks_size: u32,
}

fn timer_layout(btf: &[u8], index: usize) -> Result<TimerLayout, String> {
    let record = btf_type(btf, index)?;
    if record.kind != 4 || record.vlen < 2 {
        return Err(format!(
            "TIMER_VALUE BTF value must be a struct with timer and ticks: index={index}, kind={}, vlen={}",
            record.kind, record.vlen
        ));
    }
    let mut timer_offset = None;
    let mut timer_size = None;
    let mut ticks_offset = None;
    let mut ticks_size = None;
    for member in record.payload.as_chunks::<12>().0 {
        let name = btf_name(btf, u32::from_le_bytes(member[0..4].try_into().unwrap()))?;
        let member_type = u32::from_le_bytes(member[4..8].try_into().unwrap()) as usize;
        let member_type = member_type.saturating_sub(1);
        let raw_offset = u32::from_le_bytes(member[8..12].try_into().unwrap());
        if raw_offset % 8 != 0 {
            return Err("TIMER_VALUE members must be byte-aligned".to_owned());
        }
        let offset = raw_offset / 8;
        match name.as_str() {
            "timer" => {
                let timer_type = btf_type(btf, member_type)?;
                if timer_type.kind != 4 {
                    return Err(format!(
                        "TIMER_VALUE timer member must be a bpf_timer struct: type_index={member_type}, kind={}",
                        timer_type.kind
                    ));
                }
                timer_offset = Some(offset);
                timer_size = Some(timer_type.type_id);
            }
            "ticks" => {
                let ticks_type = btf_type(btf, member_type)?;
                let ticks_name = btf_name(btf, ticks_type.name_offset)?;
                validate_ticks_type(ticks_type.kind, ticks_type.type_id, &ticks_name)?;
                ticks_offset = Some(offset);
                ticks_size = Some(ticks_type.type_id);
            }
            _ => {}
        }
    }
    let (ticks_offset, ticks_size) = require_ticks_member(ticks_offset, ticks_size)?;
    let layout = TimerLayout {
        total_size: record.type_id,
        timer_offset: timer_offset.ok_or("TIMER_VALUE BTF struct has no timer member")?,
        timer_size: timer_size.ok_or("TIMER_VALUE BTF struct has no timer member")?,
        ticks_offset,
        ticks_size,
    };
    validate_timer_layout(layout)
}

fn require_ticks_member(offset: Option<u32>, size: Option<u32>) -> Result<(u32, u32), String> {
    Ok((
        offset.ok_or("TIMER_VALUE BTF struct has no ticks member")?,
        size.ok_or("TIMER_VALUE BTF struct has no ticks member")?,
    ))
}

fn validate_timer_layout(layout: TimerLayout) -> Result<TimerLayout, String> {
    if layout.total_size != 24 {
        return Err(format!(
            "TIMER_VALUE total BTF size must be 24, got {}",
            layout.total_size
        ));
    }
    if layout.timer_offset != 0 {
        return Err(format!(
            "timer BTF offset must be 0, got {}",
            layout.timer_offset
        ));
    }
    if layout.timer_size != 16 {
        return Err(format!(
            "bpf_timer BTF size must be 16, got {}",
            layout.timer_size
        ));
    }
    if layout.ticks_offset != 16 {
        return Err(format!(
            "ticks BTF offset must be 16, got {}",
            layout.ticks_offset
        ));
    }
    if layout.ticks_size != 8 {
        return Err(format!(
            "ticks BTF size must be 8, got {}",
            layout.ticks_size
        ));
    }
    Ok(layout)
}

fn validate_ticks_type(kind: u32, size: u32, name: &str) -> Result<(), String> {
    if kind != 1 || size != 8 || name != "u64" {
        return Err(format!(
            "ticks BTF type must be u64 INT size8, got kind={kind}, size={size}, name={name}"
        ));
    }
    Ok(())
}

fn callback_json(
    elf: &object::read::File<'_>,
    btf: &[u8],
    timer_value_raw_index: usize,
) -> Result<Value, String> {
    let mut found = None;
    for symbol in elf.symbols() {
        if symbol
            .name()
            .ok()
            .is_some_and(|name| name.ends_with("timer_callback"))
        {
            found = Some(symbol);
            break;
        }
    }
    let symbol = found.ok_or("missing local timer_callback symbol")?;
    if symbol.kind() != object::SymbolKind::Text || !symbol.is_definition() {
        return Err("timer_callback must be a defined text symbol".to_owned());
    }
    validate_callback_binding(symbol.is_local())?;
    let type_index = (0..512)
        .find_map(|index| {
            let record = btf_type(btf, index).ok()?;
            if record.kind != 12 {
                return None;
            }
            (btf_name(btf, record.name_offset).ok()? == "timer_callback").then_some(index)
        })
        .ok_or("missing timer_callback BTF FUNC")?;
    let function = btf_type(btf, type_index)?;
    // Encoded BTF references include the reserved void id; raw records do not.
    let function_type = (function.type_id as usize).saturating_sub(1);
    let prototype = btf_type(btf, function_type)?;
    if prototype.kind != 13 || prototype.vlen != 3 {
        return Err(format!(
            "timer_callback must have exactly three arguments: func_index={type_index}, proto_index={function_type}, kind={}, vlen={}",
            prototype.kind, prototype.vlen
        ));
    }
    validate_callback_types(btf, &prototype, timer_value_raw_index)?;
    let text = elf
        .section_by_name(".text")
        .and_then(|section| section.data().ok())
        .ok_or("missing .text data")?;
    let offset = symbol.address() as usize;
    let size = symbol.size() as usize;
    let code = text
        .get(offset..offset + size)
        .ok_or("callback outside .text")?;
    validate_callback_instructions(code)?;
    Ok(
        json!({"name": "timer_callback", "binding": "local", "kind": "func",
        "arguments": 3, "return_type": "i32",
        "parameter_types": ["c_void_ptr", "u32_ptr", "timer_value_ptr"],
        "returns_zero": true, "self_rearms": true}),
    )
}

fn validate_callback_binding(is_local: bool) -> Result<(), String> {
    if is_local {
        Ok(())
    } else {
        Err("timer_callback must have local ELF binding".to_owned())
    }
}

fn validate_callback_instructions(code: &[u8]) -> Result<(), String> {
    if code.len() < 16 || !code.len().is_multiple_of(8) {
        return Err("invalid timer_callback instruction bytes".to_owned());
    }
    let instructions = code.as_chunks::<8>().0;
    let self_rearms = instructions.iter().any(|instruction| {
        instruction[0] == 0x85 && i32::from_le_bytes(instruction[4..8].try_into().unwrap()) == 171
    });
    let exit = instructions[instructions.len() - 1];
    let zero = instructions[instructions.len() - 2];
    if zero[0] != 0xb7
        || zero[1] != 0
        || zero[4..8] != [0, 0, 0, 0]
        || exit[0] != 0x95
        || exit[1] != 0
    {
        return Err("timer_callback must return zero".to_owned());
    }
    if !self_rearms {
        return Err("timer_callback must rearm the oneshot timer".to_owned());
    }
    Ok(())
}

fn validate_callback_value_binding(
    actual_raw_index: usize,
    expected_raw_index: usize,
    kind: u32,
    size: u32,
) -> Result<(), String> {
    if actual_raw_index != expected_raw_index || kind != 4 || size != 24 {
        return Err(format!(
            "timer_callback value pointer must bind TIMER_VALUE BTF type {expected_raw_index} with 24-byte struct layout, got index={actual_raw_index}, kind={kind}, size={size}"
        ));
    }
    Ok(())
}

fn validate_callback_types(
    btf: &[u8],
    prototype: &BtfType<'_>,
    timer_value_raw_index: usize,
) -> Result<(), String> {
    let return_type = btf_type(btf, (prototype.type_id as usize).saturating_sub(1))?;
    if return_type.kind != 1
        || return_type.type_id != 4
        || return_type.payload.last().copied().unwrap_or(0) & 1 != 1
    {
        return Err(format!(
            "timer_callback return type must be signed 32-bit int: kind={}, size={}, encoding={:#x}",
            return_type.kind,
            return_type.type_id,
            return_type.payload.first().copied().unwrap_or(0)
        ));
    }
    let params = prototype.payload.as_chunks::<8>().0;
    let expected = ["c_void", "u32", "TimerValue"];
    for (index, (param, expected_name)) in params.iter().zip(expected).enumerate() {
        let pointer_index = u32::from_le_bytes(param[4..8].try_into().unwrap()) as usize;
        let pointer = btf_type(btf, pointer_index.saturating_sub(1))?;
        if pointer.kind != 2 {
            return Err(format!("timer_callback argument {index} must be a pointer"));
        }
        let target = btf_type(btf, (pointer.type_id as usize).saturating_sub(1))?;
        let name = btf_name(btf, target.name_offset)?;
        if name != expected_name {
            return Err(format!(
                "timer_callback argument {index} must point to {expected_name}, got {name}"
            ));
        }
        if index == 2 {
            let target_raw_index = (pointer.type_id as usize).saturating_sub(1);
            validate_callback_value_binding(
                target_raw_index,
                timer_value_raw_index,
                target.kind,
                target.type_id,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instruction(opcode: u8, destination: u8, immediate: i32) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes[0] = opcode;
        bytes[1] = destination;
        bytes[4..8].copy_from_slice(&immediate.to_le_bytes());
        bytes
    }

    #[test]
    fn callback_instruction_validator_accepts_zero_return_and_rearm() {
        let mut code = instruction(0x85, 0, 171).to_vec();
        code.extend(instruction(0xb7, 0, 0));
        code.extend(instruction(0x95, 0, 0));
        assert!(validate_callback_instructions(&code).is_ok());
    }

    #[test]
    fn callback_instruction_validator_rejects_missing_rearm() {
        let code = [instruction(0xb7, 0, 0), instruction(0x95, 0, 0)].concat();
        assert!(
            validate_callback_instructions(&code)
                .unwrap_err()
                .contains("rearm")
        );
    }

    #[test]
    fn callback_instruction_validator_rejects_nonzero_return() {
        let mut code = instruction(0x85, 0, 171).to_vec();
        code.extend(instruction(0xb7, 0, 7));
        code.extend(instruction(0x95, 0, 0));
        assert!(
            validate_callback_instructions(&code)
                .unwrap_err()
                .contains("return zero")
        );
    }

    #[test]
    fn callback_binding_validator_rejects_global_symbol() {
        assert!(validate_callback_binding(true).is_ok());
        assert!(
            validate_callback_binding(false)
                .unwrap_err()
                .contains("local")
        );
    }

    #[test]
    fn timer_layout_rejects_struct_without_timer_member() {
        let strings = b"\0Value\0ticks\0u64\0";
        let mut types = Vec::new();
        types.extend_from_slice(&[0; 12]);
        let mut header = [0u8; 12];
        header[0..4].copy_from_slice(&1u32.to_le_bytes());
        header[4..8].copy_from_slice(&((4u32 << 24) | 2).to_le_bytes());
        header[8..12].copy_from_slice(&24u32.to_le_bytes());
        types.extend_from_slice(&header);
        let mut member = [0u8; 12];
        member[0..4].copy_from_slice(&7u32.to_le_bytes());
        member[4..8].copy_from_slice(&3u32.to_le_bytes());
        member[8..12].copy_from_slice(&128u32.to_le_bytes());
        types.extend_from_slice(&member);
        types.extend_from_slice(&member);
        let mut integer = [0u8; 16];
        integer[0..4].copy_from_slice(&13u32.to_le_bytes());
        integer[4..8].copy_from_slice(&(1u32 << 24).to_le_bytes());
        integer[8..12].copy_from_slice(&8u32.to_le_bytes());
        integer[12..16].copy_from_slice(&[0, 0, 64, 0]);
        types.extend_from_slice(&integer[..12]);
        types.extend_from_slice(&integer[12..16]);
        let mut btf = Vec::new();
        btf.extend_from_slice(&0xeb9fu16.to_le_bytes());
        btf.extend_from_slice(&[1, 0]);
        btf.extend_from_slice(&24u32.to_le_bytes());
        btf.extend_from_slice(&0u32.to_le_bytes());
        btf.extend_from_slice(&(types.len() as u32).to_le_bytes());
        btf.extend_from_slice(&(types.len() as u32).to_le_bytes());
        btf.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        btf.extend_from_slice(&types);
        btf.extend_from_slice(strings);
        let error = timer_layout(&btf, 1).unwrap_err();
        assert!(error.contains("no timer member"), "{error}");
    }

    #[test]
    fn timer_layout_validator_rejects_missing_or_wrong_sized_timer() {
        let valid = TimerLayout {
            total_size: 24,
            timer_offset: 0,
            timer_size: 16,
            ticks_offset: 16,
            ticks_size: 8,
        };
        assert!(validate_timer_layout(valid).is_ok());
        for invalid in [
            TimerLayout {
                total_size: 16,
                ..valid
            },
            TimerLayout {
                timer_offset: 8,
                ..valid
            },
            TimerLayout {
                timer_size: 8,
                ..valid
            },
            TimerLayout {
                ticks_offset: 8,
                ..valid
            },
            TimerLayout {
                ticks_size: 4,
                ..valid
            },
        ] {
            assert!(validate_timer_layout(invalid).is_err());
        }
    }

    #[test]
    fn ticks_member_validator_rejects_missing_member() {
        assert!(require_ticks_member(None, None).is_err());
        assert!(require_ticks_member(Some(16), None).is_err());
        assert_eq!(require_ticks_member(Some(16), Some(8)).unwrap(), (16, 8));
    }

    #[test]
    fn ticks_type_validator_rejects_wrong_type_and_size() {
        assert!(validate_ticks_type(1, 8, "u64").is_ok());
        assert!(validate_ticks_type(1, 4, "u64").is_err());
        assert!(validate_ticks_type(2, 8, "u64").is_err());
        assert!(validate_ticks_type(1, 8, "u32").is_err());
    }

    #[test]
    fn callback_value_binding_rejects_wrong_map_type_or_layout() {
        assert!(validate_callback_value_binding(13, 13, 4, 24).is_ok());
        assert!(validate_callback_value_binding(12, 13, 4, 24).is_err());
        assert!(validate_callback_value_binding(13, 13, 1, 24).is_err());
        assert!(validate_callback_value_binding(13, 13, 4, 16).is_err());
    }
}
