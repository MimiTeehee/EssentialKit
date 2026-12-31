//! Best-effort read-only extraction of VST plugin names, preset names, and
//! Kontakt library names from FL Studio Fruity Wrapper (`ev=213`) state chunks.
//!
//! Every slice, length, and decompression pass is strictly bounded so damaged
//! or adversarial chunks never panic or exhaust memory.

use std::{
    collections::HashMap,
    io::Read,
    path::Path,
    sync::OnceLock,
};

use flate2::read::{DeflateDecoder, ZlibDecoder};

/// Metadata extracted from a plugin's saved `ev=213` state chunk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VstInfo {
    pub plugin_name: Option<String>,
    pub dll_path: Option<String>,
    pub vendor: Option<String>,
    pub preset_name: Option<String>,
    pub library_name: Option<String>,
}

/// Inspects a Fruity Wrapper `ev=213` state chunk (version `u32`, then
/// `(id: u32, length: u64, bytes)` records).
pub fn inspect_wrapper_state(state: &[u8]) -> VstInfo {
    const CHUNK_STATE: u32 = 53;
    const CHUNK_NAME: u32 = 54;
    const CHUNK_PATH: u32 = 55;
    const CHUNK_VENDOR: u32 = 56;

    let mut info = VstInfo::default();
    let mut state_blob: Option<&[u8]> = None;

    let Some(mut rest) = state.get(4..) else {
        return info;
    };
    while let Some((head, tail)) = rest.split_first_chunk::<12>() {
        let id = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let len_u64 = u64::from_le_bytes([
            head[4], head[5], head[6], head[7], head[8], head[9], head[10], head[11],
        ]);
        let Ok(len) = usize::try_from(len_u64) else {
            break;
        };
        let Some((value, after)) = tail.split_at_checked(len) else {
            break;
        };
        match id {
            CHUNK_NAME => info.plugin_name = clean_text(decode_string(value.get(..512).unwrap_or(value))),
            CHUNK_PATH => info.dll_path = clean_text(decode_string(value.get(..1024).unwrap_or(value))),
            CHUNK_VENDOR => info.vendor = clean_text(decode_string(value.get(..512).unwrap_or(value))),
            CHUNK_STATE => state_blob = Some(value),
            _ => {}
        }
        rest = after;
    }

    if let Some(blob) = state_blob {
        extract_state_details(&mut info, blob);
    }
    info
}

/// Best-effort preset extraction for native FL Studio generators (when `ev=213`
/// does not belong to Fruity Wrapper).
pub fn inspect_native_state(plugin_name: &str, state: &[u8]) -> Option<String> {
    if state.is_empty() || state.len() > 2 * 1024 * 1024 {
        return None;
    }
    let lower = plugin_name.to_ascii_lowercase();
    if lower.contains("fl keys") {
        // FL Keys stores the active preset name as printable ASCII near the start.
        return first_printable_ascii(state.get(..256).unwrap_or(state), 3, 48);
    }
    None
}

fn extract_state_details(info: &mut VstInfo, blob: &[u8]) {
    let lower = info.plugin_name.as_deref().unwrap_or("").to_ascii_lowercase();
    let vendor_lower = info.vendor.as_deref().unwrap_or("").to_ascii_lowercase();
    // FL Wrapper prepends a 21-byte header before the raw VST2/VST3 chunk payload.
    let body = if blob.len() > 21 && blob.starts_with(&[0xF7, 0xFF, 0xFF, 0xFF]) {
        &blob[21..]
    } else {
        blob
    };

    if lower.contains("massive") {
        let (preset, lib) = inspect_massive_state(blob);
        if info.preset_name.is_none() {
            info.preset_name = preset;
        }
        if info.library_name.is_none() {
            info.library_name = lib;
        }
        if info.preset_name.is_some() || info.library_name.is_some() {
            return;
        }
    }

    if lower.contains("kontakt")
        || (vendor_lower.contains("native instruments") && body.windows(4).any(|w| w == b"DSIN"))
    {
        let (lib, preset) = inspect_kontakt_state(blob);
        if info.library_name.is_none() {
            info.library_name = lib;
        }
        if info.preset_name.is_none() {
            info.preset_name = preset;
        }
        return;
    }

    if is_roland_plugin(&lower, &vendor_lower) {
        if let Some(name) = extract_roland_preset(&lower, body) {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("ample") || vendor_lower.contains("ample sound") {
        if let Some(name) = extract_xml_tag_attr(body, "_STATE", "Name")
            .or_else(|| extract_xml_attr(body, "Name"))
        {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("labs") || lower.contains("originals") || vendor_lower.contains("spitfire") {
        if let Some(meta) = slice_between_bytes(body, b"<META", b">") {
            let meta_s = String::from_utf8_lossy(meta);
            let name = find_attr(&meta_s, "name");
            let family = find_attr(&meta_s, "family");
            info.preset_name = name.clone();
            if let Some(fam) = family
                && name.as_deref() != Some(fam.as_str())
            {
                info.library_name = Some(fam);
            }
            if info.preset_name.is_some() || info.library_name.is_some() {
                return;
            }
        }
    }

    if lower.contains("omnisphere")
        || lower.contains("keyscape")
        || lower.contains("trilian")
        || vendor_lower.contains("spectrasonics")
    {
        if let Some((preset, lib)) = extract_spectrasonics_entry(body) {
            info.preset_name = Some(preset);
            info.library_name = lib;
            return;
        }
    }

    if lower.contains("electrax") || lower.contains("electra2") || lower.contains("electra") {
        if body.first() == Some(&0x01)
            && let Some(raw_name) = c_string_ascii(body.get(1..65).unwrap_or(&[]))
        {
            let cleaned = strip_electra_bank_digit(&raw_name);
            if !cleaned.is_empty() {
                info.preset_name = Some(cleaned);
                return;
            }
        }
    }

    if lower.contains("purity") {
        if let Some(raw_name) = c_string_ascii(body.get(5..64).unwrap_or(&[])) {
            info.preset_name = Some(raw_name);
            return;
        }
    }

    if lower.contains("xpand") {
        if let Some(pos) = find_bytes(body, b"WSL1(")
            && let Some(tail) = body.get(pos + 5..)
            && let Some(desc) = first_printable_ascii(tail.get(..160).unwrap_or(tail), 4, 80)
        {
            info.preset_name = Some(desc);
            return;
        }
    }

    if lower.contains("serum") || vendor_lower.contains("xfer") {
        if find_bytes(body.get(..4096).unwrap_or(body), b"XferJson").is_some()
            || find_bytes(body.get(..4096).unwrap_or(body), b"\x28\xb5\x2f\xfd").is_some()
        {
            if let Some((preset, lib)) = extract_serum2_preset(body) {
                info.preset_name = Some(preset);
                if info.library_name.is_none() {
                    info.library_name = lib;
                }
                return;
            }
        } else if body.first() == Some(&0x78)
            && let Some(preset) = extract_serum1_preset(body)
        {
            info.preset_name = Some(preset);
            return;
        }
    }

    if lower.contains("sylenth") {
        if let Some(name) = extract_sylenth_preset(body) {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("triton") || body.starts_with(br#"{"version":"#) {
        if let Some((preset, cat)) = extract_triton_preset(body) {
            info.preset_name = Some(preset);
            if info.library_name.is_none() {
                info.library_name = cat;
            }
            return;
        }
    }

    if is_arturia_plugin(&lower, &vendor_lower) {
        if let Some((preset, lib)) = extract_arturia_preset(body) {
            info.preset_name = Some(preset);
            if info.library_name.is_none() {
                info.library_name = lib;
            }
            return;
        }
    }

    if lower.contains("pianoteq") || vendor_lower.contains("modartt") {
        if let Some(name) = extract_pianoteq_preset(body) {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("spire") {
        if let Some(name) = extract_spire_preset(body) {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("surge") {
        if let Some((preset, cat)) = extract_surge_preset(body) {
            info.preset_name = Some(preset);
            if info.library_name.is_none() {
                info.library_name = cat;
            }
            return;
        }
    }

    if lower.contains("fm tines") || vendor_lower.contains("gospel") {
        if let Some(name) = extract_fm_tines_preset(body) {
            info.preset_name = Some(name);
            return;
        }
    }

    if lower.contains("lounge lizard") {
        if let Some((preset, bank)) = extract_lounge_lizard_preset(body) {
            info.preset_name = Some(preset);
            if info.library_name.is_none() {
                info.library_name = bank;
            }
            return;
        }
    }

    if lower.contains("twin") || vendor_lower.contains("fabfilter") {
        if let Some(name) = extract_fabfilter_preset(body) {
            info.preset_name = Some(name);
            return;
        }
    }

    // Generic XML preset attribute fallback (bounded to first 128 KiB).
    let scan = body.get(..128 * 1024).unwrap_or(body);
    for attr in ["presetName", "PresetName", "patchName", "PatchName", "ProgramName"] {
        if let Some(val) = extract_xml_attr(scan, attr) {
            info.preset_name = Some(val);
            return;
        }
    }
}

fn is_roland_plugin(lower: &str, vendor_lower: &str) -> bool {
    vendor_lower.contains("roland")
        || [
            "xv-5080",
            "xv5080",
            "jv-1080",
            "jv1080",
            "srx",
            "zenology",
            "jd-800",
            "jd800",
            "d-50",
            "d50",
            "juno",
            "jupiter",
            "jx-3p",
            "system-8",
            "system-1",
            "promars",
            "sh-101",
            "sh-2",
            "sound canvas",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn extract_roland_preset(lower: &str, body: &[u8]) -> Option<String> {
    if lower.contains("xv-5080")
        || lower.contains("xv5080")
        || lower.contains("jv-1080")
        || lower.contains("jv1080")
        || lower.contains("srx")
    {
        if let Some(name) = extract_roland_xv_name(body) {
            return Some(name);
        }
    }
    if lower.contains("zenology") || lower.contains("jd-800") || lower.contains("jd800") {
        if let Some(name) = extract_roland_zcore_name(body) {
            return Some(name);
        }
    }
    if lower.contains("d-50") || lower.contains("d50") {
        if let Some(name) = extract_roland_d50_name(body) {
            return Some(name);
        }
    }
    // Generic Roland fallback across all three formats
    extract_roland_xv_name(body)
        .or_else(|| extract_roland_zcore_name(body))
        .or_else(|| extract_roland_d50_name(body))
}

/// XV-5080 / JV-1080 / all SRX (VST2 & VST3):
/// Big-endian `(addr: u32, val: u32)` pairs. Addresses `0x03e0_0000/2/4/6` pack
/// two 7-bit ASCII chars per 14-bit value, and `0x03e0_0008..=0x03e0_000b` store one
/// 7-bit ASCII char each.
fn extract_roland_xv_name(body: &[u8]) -> Option<String> {
    let scan = body.get(..256 * 1024).unwrap_or(body);
    for off in [0usize, 4usize] {
        let mut pairs: [Option<u32>; 8] = [None; 8];
        let mut pos = off;
        while let Some(chunk) = scan.get(pos..pos + 8) {
            let a = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let v = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            match a {
                0x03e0_0000 => pairs[0] = Some(v),
                0x03e0_0002 => pairs[1] = Some(v),
                0x03e0_0004 => pairs[2] = Some(v),
                0x03e0_0006 => pairs[3] = Some(v),
                0x03e0_0008 => pairs[4] = Some(v),
                0x03e0_0009 => pairs[5] = Some(v),
                0x03e0_000a => pairs[6] = Some(v),
                0x03e0_000b => pairs[7] = Some(v),
                _ => {}
            }
            pos += 8;
        }
        if pairs[0].is_some() {
            let mut out = String::with_capacity(12);
            for slot in &pairs[..4] {
                if let Some(v) = slot {
                    for b in [((v >> 7) & 0x7F) as u8, (v & 0x7F) as u8] {
                        if (0x20..=0x7E).contains(&b) {
                            out.push(b as char);
                        }
                    }
                }
            }
            for slot in &pairs[4..] {
                if let Some(v) = slot {
                    let b = (v & 0x7F) as u8;
                    if (0x20..=0x7E).contains(&b) {
                        out.push(b as char);
                    }
                }
            }
            if let Some(name) = clean_text(out) {
                return Some(name);
            }
        }
    }
    None
}

/// ZENOLOGY / JD-800 (Z-Core VST3):
/// Big-endian `(addr: u32, val: u32)` pairs in the first 8 KiB, with 16 ASCII chars
/// stored one per address from `0x0000_1130..=0x0000_116c` (step 4).
fn extract_roland_zcore_name(body: &[u8]) -> Option<String> {
    let scan = body.get(..8 * 1024).unwrap_or(body);
    for off in [0usize, 4usize] {
        let mut chars: [Option<u8>; 16] = [None; 16];
        let mut found = 0usize;
        let mut pos = off;
        while let Some(chunk) = scan.get(pos..pos + 8) {
            let a = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let v = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            if (0x0000_1130..=0x0000_116c).contains(&a) && (a - 0x0000_1130).is_multiple_of(4) {
                let idx = ((a - 0x0000_1130) / 4) as usize;
                let b = (v & 0x7F) as u8;
                if idx < 16 && (0x20..=0x7E).contains(&b) {
                    chars[idx] = Some(b);
                    found += 1;
                }
            }
            pos += 8;
        }
        if found >= 4 {
            let mut out = String::with_capacity(16);
            for b in chars.into_iter().flatten() {
                out.push(b as char);
            }
            if let Some(name) = clean_text(out)
                && name.bytes().any(|b| b.is_ascii_alphabetic())
            {
                return Some(name);
            }
        }
    }
    None
}

/// D-50 (VST2 & VST3):
/// Patch name at `0x0180..=0x018f` (`0x180/2/4/6/8/a` 14-bit 2 chars each, `0x18c/0x18f`
/// 21-bit 3 chars each). Falls back to Upper Tone name at `0x0080..=0x0089` when missing
/// or `"Initial"`.
fn extract_roland_d50_name(body: &[u8]) -> Option<String> {
    let scan = body.get(..16 * 1024).unwrap_or(body);
    for off in [0usize, 4usize] {
        let mut patch_pairs: [Option<u32>; 8] = [None; 8];
        let mut tone_chars: [Option<u8>; 10] = [None; 10];
        let mut has_patch = false;
        let mut has_tone = 0usize;
        let mut pos = off;
        while let Some(chunk) = scan.get(pos..pos + 8) {
            let a = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let v = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            match a {
                0x180 => {
                    patch_pairs[0] = Some(v);
                    has_patch = true;
                }
                0x182 => patch_pairs[1] = Some(v),
                0x184 => patch_pairs[2] = Some(v),
                0x186 => patch_pairs[3] = Some(v),
                0x188 => patch_pairs[4] = Some(v),
                0x18a => patch_pairs[5] = Some(v),
                0x18c => patch_pairs[6] = Some(v),
                0x18f => patch_pairs[7] = Some(v),
                0x80..=0x89 => {
                    let b = (v & 0x7F) as u8;
                    if (0x20..=0x7E).contains(&b) {
                        tone_chars[(a - 0x80) as usize] = Some(b);
                        has_tone += 1;
                    }
                }
                _ => {}
            }
            pos += 8;
        }
        if has_patch {
            let mut out = String::with_capacity(18);
            for slot in &patch_pairs[..6] {
                if let Some(v) = slot {
                    for b in [((v >> 7) & 0x7F) as u8, (v & 0x7F) as u8] {
                        if (0x20..=0x7E).contains(&b) {
                            out.push(b as char);
                        }
                    }
                }
            }
            for slot in &patch_pairs[6..] {
                if let Some(v) = slot {
                    for b in [((v >> 14) & 0x7F) as u8, ((v >> 7) & 0x7F) as u8, (v & 0x7F) as u8] {
                        if (0x20..=0x7E).contains(&b) {
                            out.push(b as char);
                        }
                    }
                }
            }
            if let Some(name) = clean_text(out)
                && !name.eq_ignore_ascii_case("initial")
                && name.bytes().any(|b| b.is_ascii_alphabetic())
            {
                return Some(name);
            }
        }
        if has_tone >= 3 {
            let mut out = String::with_capacity(10);
            for b in tone_chars.into_iter().flatten() {
                out.push(b as char);
            }
            if let Some(name) = clean_text(out)
                && !name.eq_ignore_ascii_case("initial")
                && name.bytes().any(|b| b.is_ascii_alphabetic())
            {
                return Some(name);
            }
        }
    }
    None
}

fn inspect_massive_state(blob: &[u8]) -> (Option<String>, Option<String>) {
    let mut preset: Option<String> = None;
    let mut category: Option<String> = None;
    let scan = blob.get(..512 * 1024).unwrap_or(blob);

    let mut i = 0usize;
    while i + 4 <= scan.len() {
        let Some(tail) = scan.get(i..) else { break };
        let Some(rel) = find_bytes(tail, b"DSIN") else { break };
        let d = i + rel;
        i = d + 4;
        if d < 8 || d + 12 > scan.len() {
            continue;
        }
        let Some(sz_bytes) = scan.get(d - 8..d) else { continue };
        let Some(typ_bytes) = scan.get(d + 4..d + 8) else { continue };
        let sz = u64::from_le_bytes(sz_bytes.try_into().unwrap_or([0; 8]));
        let typ = u32::from_le_bytes(typ_bytes.try_into().unwrap_or([0; 4]));
        if !(20..=4096).contains(&sz) || typ != 0x6C {
            continue;
        }
        let end = (d - 8).saturating_add(sz as usize).min(scan.len());
        let Some(payload) = scan.get(d + 12..end) else { continue };
        let mut descr: Vec<String> = Vec::new();
        for s in utf16le_strings(payload, 3, 80) {
            let t = s.trim();
            if t.starts_with("\\@") {
                break;
            }
            if t.is_empty()
                || t.eq_ignore_ascii_case("untitled")
                || t.eq_ignore_ascii_case("massive")
                || t.eq_ignore_ascii_case("native instruments")
                || is_version_string(t)
            {
                continue;
            }
            if preset.is_none() {
                preset = Some(t.to_owned());
            } else {
                descr.push(t.to_owned());
            }
        }
        if category.is_none() {
            category = descr.into_iter().last();
        }
        if preset.is_some() {
            break;
        }
    }
    (preset, category)
}

fn inspect_kontakt_state(blob: &[u8]) -> (Option<String>, Option<String>) {
    let mut snpid: Option<String> = None;
    let mut preset: Option<String> = None;
    // Bound Kontakt scanning to the first 2 MiB so huge 50-69 MiB chunks never stall.
    let scan = blob.get(..2 * 1024 * 1024).unwrap_or(blob);

    // Walk `DSIN` blocks: `[size: u64] "DSIN" [type: u32] [ver: u32]`
    let mut i = 0usize;
    while i + 4 <= scan.len() {
        let Some(tail) = scan.get(i..) else {
            break;
        };
        let Some(rel) = find_bytes(tail, b"DSIN") else {
            break;
        };
        let d = i + rel;
        i = d + 4;
        if d < 8 || d + 12 > scan.len() {
            continue;
        }
        let Some(sz_bytes) = scan.get(d - 8..d) else { continue };
        let Some(typ_bytes) = scan.get(d + 4..d + 8) else { continue };
        let sz = u64::from_le_bytes(sz_bytes.try_into().unwrap_or([0; 8]));
        let typ = u32::from_le_bytes(typ_bytes.try_into().unwrap_or([0; 4]));
        // Require a valid header+body size so false-positive `sz = 1` blocks never panic.
        if !(20..=4096).contains(&sz) {
            continue;
        }
        let end = (d - 8).saturating_add(sz as usize).min(scan.len());
        let Some(payload) = scan.get(d + 12..end) else {
            continue;
        };
        if (typ == 0x65 || typ == 0x6A) && snpid.is_none() {
            for s in utf16le_strings(payload, 3, 8) {
                let t = s.trim();
                if is_valid_snpid(t) {
                    snpid = Some(t.to_ascii_uppercase());
                    break;
                }
            }
        } else if typ == 0x6C && preset.is_none() {
            for s in utf16le_strings(payload, 3, 80) {
                let t = s.trim();
                if !t.is_empty()
                    && !t.starts_with("\\@")
                    && !t.eq_ignore_ascii_case("new (default)")
                    && !is_version_string(t)
                {
                    preset = Some(t.to_owned());
                    break;
                }
            }
        }
    }

    let mut library = snpid.as_deref().and_then(resolve_kontakt_snpid);

    // Fallback for unregistered/third-party Kontakt `.nki` / `.nkm` libraries when SNPID is absent.
    let nki_scan = scan.get(..256 * 1024).unwrap_or(scan);
    if library.is_none() {
        for s in utf16le_strings(nki_scan, 6, 160) {
            if let Some(stem) = extract_nki_stem(&s) {
                library = Some(stem);
                break;
            }
        }
    }
    if library.is_none() {
        for s in ascii_strings(nki_scan, 6, 160) {
            if let Some(stem) = extract_nki_stem(&s) {
                library = Some(stem);
                break;
            }
        }
    }

    (library, preset)
}

fn is_valid_snpid(s: &str) -> bool {
    s.len() == 3
        && !s.eq_ignore_ascii_case("000")
        && s.bytes().all(|b| b.is_ascii_alphanumeric())
        && s.bytes().any(|b| b.is_ascii_alphabetic() || b.is_ascii_digit())
}

fn is_version_string(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(first) = parts.next() else { return false };
    !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit())
        && parts.clone().count() >= 1
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn extract_nki_stem(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    let end = lower.find(".nki").or_else(|| lower.find(".nkm"))?;
    let before = &s[..end];
    let stem = before.rsplit(['\\', '/']).next().unwrap_or(before).trim();
    (!stem.is_empty() && stem.len() <= 80 && stem.chars().all(|c| !c.is_control()))
        .then(|| stem.to_owned())
}

/// Resolves a 3-character Native Instruments Kontakt SNPID code to its library name.
/// Checks local `Service Center/*.xml` (including `NativeAccess.xml`), Windows Registry,
/// and a built-in table of well-known Kontakt libraries.
pub fn resolve_kontakt_snpid(code: &str) -> Option<String> {
    let upper = code.trim().to_ascii_uppercase();
    if upper.is_empty() || upper == "000" {
        return None;
    }
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    let map = MAP.get_or_init(load_snpid_map);
    map.get(&upper).cloned()
}

fn load_snpid_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for &(code, name) in BUILTIN_KONTAKT_SNPIDS {
        map.insert(code.to_owned(), name.to_owned());
    }
    #[cfg(windows)]
    {
        load_ni_service_center_xmls(
            Path::new(r"C:\Program Files\Common Files\Native Instruments\Service Center"),
            &mut map,
        );
        load_ni_registry_snpids(&mut map);
    }
    map
}

#[cfg(windows)]
fn load_ni_service_center_xmls(dir: &Path, map: &mut HashMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        parse_product_hints_xml(&text, map);
    }
}

/// Parses `<Product>...<Name>...</Name>...<SNPID>...</SNPID>...</Product>` blocks
/// without requiring a full XML parser dependency.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_product_hints_xml(xml: &str, map: &mut HashMap<String, String>) {
    let mut rest = xml;
    while let Some(start) = rest.find("<Product") {
        rest = &rest[start..];
        let Some(tag_end) = rest.find('>') else { break };
        rest = &rest[tag_end + 1..];
        let Some(end) = rest.find("</Product>") else { break };
        let block = &rest[..end];
        rest = &rest[end + "</Product>".len()..];
        if let (Some(name), Some(snpid)) =
            (extract_xml_elem_text(block, "Name"), extract_xml_elem_text(block, "SNPID"))
        {
            let code = snpid.trim().to_ascii_uppercase();
            if code.len() == 3 && !name.trim().is_empty() {
                map.insert(code, name.trim().to_owned());
            }
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn extract_xml_elem_text<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = block.find(&open)? + open.len();
    let e = block[s..].find(&close)?;
    Some(&block[s..s + e])
}

#[cfg(windows)]
fn load_ni_registry_snpids(map: &mut HashMap<String, String>) {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW,
        RegOpenKeyExW, RegQueryValueExW,
    };

    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let val_snpid = to_wide("SNPID");

    for (root, base) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Native Instruments"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Native Instruments"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Native Instruments"),
    ] {
        let base_w = to_wide(base);
        unsafe {
            let mut hbase = std::ptr::null_mut();
            if RegOpenKeyExW(root, base_w.as_ptr(), 0, KEY_READ, &mut hbase) != 0 {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                let res = RegEnumKeyExW(
                    hbase,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                if res != 0 {
                    break;
                }
                idx += 1;
                let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let sub_w = to_wide(&sub_name);
                let mut hsub = std::ptr::null_mut();
                if RegOpenKeyExW(hbase, sub_w.as_ptr(), 0, KEY_READ, &mut hsub) == 0 {
                    let mut size = 0u32;
                    let mut typ = 0u32;
                    if RegQueryValueExW(
                        hsub,
                        val_snpid.as_ptr(),
                        std::ptr::null_mut(),
                        &mut typ,
                        std::ptr::null_mut(),
                        &mut size,
                    ) == 0
                        && (2..=64).contains(&size)
                    {
                        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
                        if RegQueryValueExW(
                            hsub,
                            val_snpid.as_ptr(),
                            std::ptr::null_mut(),
                            &mut typ,
                            buf.as_mut_ptr().cast(),
                            &mut size,
                        ) == 0
                        {
                            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                            let code = String::from_utf16_lossy(&buf[..end]).trim().to_ascii_uppercase();
                            if code.len() == 3 && !sub_name.trim().is_empty() {
                                map.entry(code).or_insert_with(|| sub_name.trim().to_owned());
                            }
                        }
                    }
                    RegCloseKey(hsub);
                }
            }
            RegCloseKey(hbase);
        }
    }
}

fn is_generic_patch_name(name: &str) -> bool {
    let t = name.trim().to_ascii_lowercase();
    let stripped: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    t.is_empty()
        || t == "default"
        || t == "empty"
        || t == "init"
        || stripped == "init"
        || stripped == "default"
}

fn extract_spectrasonics_entry(body: &[u8]) -> Option<(String, Option<String>)> {
    // Scan up to 1 MiB so ~355 KiB Omnisphere/Trilian chunks reach `origPatchName`.
    let text = String::from_utf8_lossy(body.get(..1024 * 1024).unwrap_or(body));

    // 1. Prefer `origPatchName` (+ nearby `origLibName`).
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("origPatchName=\"") {
        let start = pos + "origPatchName=\"".len();
        let Some(end_rel) = rest[start..].find('"') else { break };
        if let Some(name) = clean_text(rest[start..start + end_rel].to_owned())
            && !is_generic_patch_name(&name)
        {
            let ctx_start = pos.saturating_sub(256);
            let ctx_end = (start + end_rel + 128).min(rest.len());
            let lib = find_attr(&rest[ctx_start..ctx_end], "origLibName")
                .filter(|l| !is_generic_patch_name(l));
            return Some((name, lib));
        }
        rest = &rest[start + end_rel + 1..];
    }

    // 2. Fall back to `PatchName="..."`.
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("PatchName=\"") {
        let start = pos + "PatchName=\"".len();
        let Some(end_rel) = rest[start..].find('"') else { break };
        if let Some(name) = clean_text(rest[start..start + end_rel].to_owned())
            && !is_generic_patch_name(&name)
        {
            let ctx_start = pos.saturating_sub(256);
            let lib = find_attr(&rest[ctx_start..pos], "library")
                .or_else(|| find_attr(&rest[ctx_start..pos], "origLibName"))
                .filter(|l| !is_generic_patch_name(l));
            return Some((name, lib));
        }
        rest = &rest[start + end_rel + 1..];
    }

    // 3. Final fallback: `<ENTRYDESCR name="..." library="...">`.
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find("<ENTRYDESCR") {
        rest = &rest[pos + "<ENTRYDESCR".len()..];
        let Some(end) = rest.find('>') else { break };
        let attrs = &rest[..end];
        rest = &rest[end + 1..];
        if let Some(name) = find_attr(attrs, "name")
            && !is_generic_patch_name(&name)
        {
            let lib = find_attr(attrs, "library").filter(|l| !is_generic_patch_name(l));
            return Some((name, lib));
        }
    }
    None
}

/// Sylenth1 VST2 (compressed or uncompressed) & VST3 (`1lys` at offset ~268).
fn extract_sylenth_preset(body: &[u8]) -> Option<String> {
    let head = body.get(..4096).unwrap_or(body);
    let pos = find_bytes(head, b"1lys")?;
    let syl = body.get(pos..)?;
    if syl.len() < 20 {
        return None;
    }

    let decompressed: Vec<u8>;
    let bank: &[u8] = if syl.get(8) == Some(&0x78) {
        let mut out = Vec::new();
        let mut dec = ZlibDecoder::new(syl.get(8..)?).take(1024 * 1024);
        if dec.read_to_end(&mut out).is_err() && out.len() < 1024 {
            return None;
        }
        if out.starts_with(b"1lys") {
            decompressed = out;
            &decompressed
        } else {
            return None;
        }
    } else {
        syl
    };

    if bank.len() < 20 || !bank.starts_with(b"1lys") {
        return None;
    }
    let n_presets = u32::from_le_bytes([bank[8], bank[9], bank[10], bank[11]]) as usize;
    let n_params = u32::from_le_bytes([bank[12], bank[13], bank[14], bank[15]]) as usize;
    let active = u32::from_le_bytes([bank[16], bank[17], bank[18], bank[19]]) as usize;
    if !(1..=1024).contains(&n_presets) || active >= n_presets || !(100..=512).contains(&n_params) {
        return None;
    }
    let base = 20usize.checked_add(n_params.checked_mul(4)?)?;
    let stride = n_params.checked_mul(4)?.checked_add(36)?;
    let off = base.checked_add(active.checked_mul(stride)?)?;
    let name = c_string_ascii(bank.get(off..off.checked_add(32)?)?)?;
    (!is_generic_patch_name(&name)).then_some(name)
}

/// Serum 1: raw zlib stream containing the active preset name at offset `18802..18848`.
fn extract_serum1_preset(body: &[u8]) -> Option<String> {
    let mut out = Vec::new();
    let mut dec = ZlibDecoder::new(body).take(64 * 1024);
    let _ = dec.read_to_end(&mut out);
    let name = c_string_ascii(out.get(18802..18848)?)?;
    (!is_generic_patch_name(&name)).then_some(name)
}

/// Serum 2: `XferJson` headers followed by ZSTD-compressed CBOR frames.
fn extract_serum2_preset(body: &[u8]) -> Option<(String, Option<String>)> {
    let scan = body.get(..1024 * 1024).unwrap_or(body);
    let mut offset = 0usize;
    let mut attempts = 0usize;
    while offset + 4 <= scan.len() && attempts < 4 {
        let Some(rel) = find_bytes(&scan[offset..], b"\x28\xb5\x2f\xfd") else {
            break;
        };
        let start = offset + rel;
        offset = start + 4;
        attempts += 1;

        let Ok(mut decoder) = ruzstd::decoding::StreamingDecoder::new(&scan[start..]) else {
            continue;
        };
        let mut out = Vec::new();
        let _ = Read::by_ref(&mut decoder).take(512 * 1024).read_to_end(&mut out);
        if out.is_empty() {
            continue;
        }
        let raw_preset = cbor_text_after(&out, b"presetName");
        let sel_path = cbor_text_after(&out, b"selectedPresetPath");
        let mut preset = raw_preset.filter(|p| !is_generic_patch_name(p));
        let mut lib: Option<String> = None;
        if let Some(ref p) = sel_path {
            let parts: Vec<&str> = p.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
            if preset.is_none()
                && let Some(file) = parts.last()
            {
                let stem = file.rsplit_once('.').map_or(*file, |(st, _)| st);
                if let Some(clean) = clean_text(stem.to_owned())
                    && !is_generic_patch_name(&clean)
                {
                    preset = Some(clean);
                }
            }
            if parts.len() >= 2 {
                let parent = parts[parts.len() - 2].trim();
                let pl = parent.to_ascii_lowercase();
                if !matches!(pl.as_str(), "presets" | "factory" | "user" | "serum 2 presets" | "xfer")
                    && !parent.is_empty()
                {
                    lib = clean_text(parent.to_owned());
                }
            }
        }
        if let Some(name) = preset {
            return Some((name, lib));
        }
    }
    None
}

/// Reads the CBOR UTF-8 text string (major type 3) immediately following `key`.
fn cbor_text_after(buf: &[u8], key: &[u8]) -> Option<String> {
    let mut off = 0usize;
    while off < buf.len() {
        let rel = find_bytes(&buf[off..], key)?;
        let val_pos = off + rel + key.len();
        off = val_pos;
        let &hdr = buf.get(val_pos)?;
        let (len, data_start) = match hdr {
            0x60..=0x77 => (usize::from(hdr - 0x60), val_pos + 1),
            0x78 => (usize::from(*buf.get(val_pos + 1)?), val_pos + 2),
            0x79 => {
                let hi = usize::from(*buf.get(val_pos + 1)?);
                let lo = usize::from(*buf.get(val_pos + 2)?);
                ((hi << 8) | lo, val_pos + 3)
            }
            _ => continue,
        };
        if len == 0 || len > 512 {
            continue;
        }
        let bytes = buf.get(data_start..data_start.checked_add(len)?)?;
        let text = std::str::from_utf8(bytes).ok()?;
        if let Some(clean) = clean_text(text.to_owned()) {
            return Some(clean);
        }
    }
    None
}

/// KORG TRITON Extreme: JSON header starting with `{"version": ... "general_program_information": ...}`.
fn extract_triton_preset(body: &[u8]) -> Option<(String, Option<String>)> {
    let head = String::from_utf8_lossy(body.get(..2048).unwrap_or(body));
    let start = head.find("\"general_program_information\"")?;
    let obj = &head[start..];
    let name = find_json_string(obj, "name")?;
    let category = find_json_string(obj, "category");
    (!is_generic_patch_name(&name)).then_some((name, category))
}

fn find_json_string(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = text.find(&needle)? + needle.len();
    let after = text[pos..].trim_start();
    let after = after.strip_prefix(':')?.trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    clean_text(after[..end].to_owned())
}

fn is_arturia_plugin(lower: &str, vendor_lower: &str) -> bool {
    vendor_lower.contains("arturia")
        || [
            "analog lab",
            "piano v",
            "stage-73",
            "stage 73",
            "pigments",
            "prophet",
            "dx7",
            "jun-6",
            "jup-8",
            "cs-80",
            "mini v",
            "wurli v",
            "b-3 v",
            "clavinet v",
            "mellotron v",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Reads one Boost text-archive length-prefixed string (`<len> <exact_bytes>`).
fn read_boost_str(bytes: &[u8], pos: &mut usize) -> Option<String> {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    let len_start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == len_start {
        return None;
    }
    let len_str = std::str::from_utf8(&bytes[len_start..*pos]).ok()?;
    let len: usize = len_str.parse().ok()?;
    if len > 512 {
        return None;
    }
    if len == 0 {
        return Some(String::new());
    }
    // Single space delimiter between length and string payload.
    if bytes.get(*pos) != Some(&b' ') {
        return None;
    }
    *pos += 1;
    let slice = bytes.get(*pos..(*pos).checked_add(len)?)?;
    *pos += len;
    Some(String::from_utf8_lossy(slice).trim().to_owned())
}

fn skip_boost_token(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    while *pos < bytes.len() && !bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

/// Arturia Boost text archive: `22 serialization::archive 10 0 7 0 7 <len> <name> <len> <bank> <id> <len> <author> <len> <cat> ...`
fn extract_arturia_preset(body: &[u8]) -> Option<(String, Option<String>)> {
    let scan = body.get(..8192).unwrap_or(body);
    let marker = b"22 serialization::archive ";
    let mpos = find_bytes(scan, marker)?;
    let bytes = &scan[mpos + marker.len()..];
    let mut pos = 0usize;
    for _ in 0..5 {
        skip_boost_token(bytes, &mut pos);
    }
    let preset = read_boost_str(bytes, &mut pos)?;
    if preset.is_empty() || is_generic_patch_name(&preset) {
        return None;
    }
    let _bank = read_boost_str(bytes, &mut pos);
    skip_boost_token(bytes, &mut pos);
    let _author = read_boost_str(bytes, &mut pos);
    let cat = read_boost_str(bytes, &mut pos)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"));

    let tail = bytes.get(..4096).unwrap_or(bytes);
    let find_kv = |key: &[u8]| -> Option<String> {
        let kp = find_bytes(tail, key)?;
        let mut p = kp + key.len();
        read_boost_str(tail, &mut p)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
    };
    let lib = find_kv(b" 4 Type ").or_else(|| find_kv(b" 7 Subtype ")).or(cat);
    clean_text(preset).map(|name| (name, lib.and_then(clean_text)))
}

/// Modartt Pianoteq 6/7/8/9: `"tdtM" [u32] [name_len: u32 LE] [name]`.
fn extract_pianoteq_preset(body: &[u8]) -> Option<String> {
    let scan = body.get(..4096).unwrap_or(body);
    let pos = find_bytes(scan, b"tdtM")?;
    let len_bytes = scan.get(pos + 8..pos + 12)?;
    let name_len =
        u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
    if !(1..=128).contains(&name_len) {
        return None;
    }
    let raw = scan.get(pos + 12..pos + 12 + name_len)?;
    let name = clean_text(String::from_utf8_lossy(raw).into_owned())?;
    (!is_generic_patch_name(&name)).then_some(name)
}

/// Spire 1.5.x: base64-encoded raw DEFLATE JSON containing `"sel_preset":{"name":"..."}`.
fn extract_spire_preset(body: &[u8]) -> Option<String> {
    if !(256..=65536).contains(&body.len()) {
        return None;
    }
    if !body.iter().all(|&b| {
        b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'\r' | b'\n' | b' ' | b'\t')
    }) {
        return None;
    }
    let raw = decode_base64(body)?;
    let mut out = Vec::new();
    let mut dec = DeflateDecoder::new(raw.as_slice()).take(64 * 1024);
    let _ = dec.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out);
    let sp = text.find("\"sel_preset\"")?;
    let name = find_json_string(&text[sp..], "name")?;
    (!is_generic_patch_name(&name)).then_some(name)
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut quad = [0u8; 4];
    let mut qlen = 0usize;
    let mut pad = 0usize;
    for &b in input {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            quad[qlen] = 0;
            qlen += 1;
            pad += 1;
        } else {
            if pad > 0 {
                return None;
            }
            quad[qlen] = val(b)?;
            qlen += 1;
        }
        if qlen == 4 {
            out.push((quad[0] << 2) | (quad[1] >> 4));
            if pad < 2 {
                out.push((quad[1] << 4) | (quad[2] >> 2));
            }
            if pad < 1 {
                out.push((quad[2] << 6) | quad[3]);
            }
            qlen = 0;
            pad = 0;
        }
    }
    (qlen == 0).then_some(out)
}

/// Surge / Surge XT: `<meta name="..." category="...">`.
fn extract_surge_preset(body: &[u8]) -> Option<(String, Option<String>)> {
    let scan = body.get(..4096).unwrap_or(body);
    let meta = slice_between_bytes(scan, b"<meta ", b">")?;
    let s = String::from_utf8_lossy(meta);
    let name = find_attr(&s, "name")?;
    let cat = find_attr(&s, "category").filter(|c| !is_generic_patch_name(c));
    (!is_generic_patch_name(&name)).then_some((name, cat))
}

/// Gospel Musicians FM TiNES 2: `<PRESET ... name="...">`.
fn extract_fm_tines_preset(body: &[u8]) -> Option<String> {
    let scan = body.get(..4096).unwrap_or(body);
    let tag = slice_between_bytes(scan, b"<PRESET ", b">")?;
    let s = String::from_utf8_lossy(tag);
    let name = find_attr(&s, "name")?;
    (!is_generic_patch_name(&name)).then_some(name)
}

/// AAS Lounge Lizard EP-4: Lua-style `programName = "..."` and `bankName = "..."`.
fn extract_lounge_lizard_preset(body: &[u8]) -> Option<(String, Option<String>)> {
    let text = String::from_utf8_lossy(body.get(..16 * 1024).unwrap_or(body));
    let find_lua = |key: &str| -> Option<String> {
        let needle = format!("{key} = \"");
        let start = text.find(&needle)? + needle.len();
        let end = text[start..].find('"')?;
        clean_text(text[start..start + end].to_owned())
    };
    let name = find_lua("programName")?;
    let bank = find_lua("bankName");
    (!is_generic_patch_name(&name)).then_some((name, bank))
}

/// FabFilter Twin 2/3: `"FabF" [u32] [name_len: u32 LE] [name]`.
fn extract_fabfilter_preset(body: &[u8]) -> Option<String> {
    let scan = body.get(..4096).unwrap_or(body);
    let pos = find_bytes(scan, b"FabF")?;
    let len_bytes = scan.get(pos + 8..pos + 12)?;
    let name_len =
        u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
    if !(1..=128).contains(&name_len) {
        return None;
    }
    let raw = scan.get(pos + 12..pos + 12 + name_len)?;
    let name = clean_text(String::from_utf8_lossy(raw).into_owned())?;
    (!is_generic_patch_name(&name)).then_some(name)
}

fn extract_xml_tag_attr(body: &[u8], tag_suffix: &str, attr: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body.get(..64 * 1024).unwrap_or(body));
    let mut rest = text.as_ref();
    while let Some(pos) = rest.find(tag_suffix) {
        let after = &rest[pos + tag_suffix.len()..];
        let end = after.find('>').unwrap_or(after.len().min(512));
        if let Some(val) = find_attr(&after[..end], attr) {
            return Some(val);
        }
        rest = after;
    }
    None
}

fn extract_xml_attr(body: &[u8], attr: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body.get(..64 * 1024).unwrap_or(body));
    find_attr(&text, attr)
}

fn find_attr(text: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = text.find(&needle)? + needle.len();
    let end = text[start..].find('"')?;
    let val = text[start..start + end].trim();
    clean_text(val.to_owned())
}

fn strip_electra_bank_digit(name: &str) -> String {
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_digit() && bytes[1].is_ascii_uppercase() {
        name[1..].trim().to_owned()
    } else {
        name.trim().to_owned()
    }
}

fn slice_between_bytes<'a>(haystack: &'a [u8], open: &[u8], close: &[u8]) -> Option<&'a [u8]> {
    let s = find_bytes(haystack, open)? + open.len();
    let e = find_bytes(&haystack[s..], close)?;
    Some(&haystack[s..s + e])
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn decode_string(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw.len().is_multiple_of(2) {
        let odd_zeros = raw.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
        if odd_zeros > raw.len() / 4 {
            let units: Vec<u16> =
                raw.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
            return String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned();
        }
    }
    String::from_utf8_lossy(raw).trim_end_matches('\0').to_owned()
}

fn clean_text(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty() && t.len() <= 128 && !t.chars().any(char::is_control)).then(|| t.to_owned())
}

fn c_string_ascii(slice: &[u8]) -> Option<String> {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let bytes = &slice[..end];
    if bytes.len() < 2 || !bytes.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
        return None;
    }
    let s = std::str::from_utf8(bytes).ok()?.trim();
    (!s.is_empty() && s.bytes().any(|b| b.is_ascii_alphabetic())).then(|| s.to_owned())
}

fn first_printable_ascii(slice: &[u8], min_len: usize, max_len: usize) -> Option<String> {
    ascii_strings(slice, min_len, max_len)
        .into_iter()
        .find(|s| s.bytes().filter(|b| b.is_ascii_alphabetic()).count() >= 3)
}

fn ascii_strings(slice: &[u8], min_len: usize, max_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for &b in slice {
        if (0x20..=0x7E).contains(&b) {
            cur.push(b);
        } else {
            if cur.len() >= min_len && cur.len() <= max_len {
                if let Ok(s) = std::str::from_utf8(&cur) {
                    out.push(s.to_owned());
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= min_len && cur.len() <= max_len
        && let Ok(s) = std::str::from_utf8(&cur)
    {
        out.push(s.to_owned());
    }
    out
}

fn utf16le_strings(slice: &[u8], min_len: usize, max_len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0usize;
    while i + 1 < slice.len() {
        let lo = slice[i];
        let hi = slice[i + 1];
        if hi == 0 && (0x20..=0x7E).contains(&lo) {
            cur.push(lo as char);
            i += 2;
        } else {
            if cur.len() >= min_len && cur.len() <= max_len {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            i += if hi == 0 { 2 } else { 1 };
        }
    }
    if cur.len() >= min_len && cur.len() <= max_len {
        out.push(cur);
    }
    out
}

/// Curated fallback table of common Native Instruments & third-party Kontakt SNPIDs
/// for machines without `NativeAccess.xml`.
const BUILTIN_KONTAKT_SNPIDS: &[(&str, &str)] = &[
    ("SS1", "Symphony Series Percussion"),
    ("K07", "Noire"),
    ("K05", "Mallet Flux"),
    ("080", "Super Audio Cart"),
    ("K01", "Una Corda"),
    ("K02", "The Grandeur"),
    ("K03", "The Maverick"),
    ("K04", "The Gentleman"),
    ("K06", "Noire"),
    ("K08", "Straylight"),
    ("K09", "Modular Icons"),
    ("K10", "Pharlight"),
    ("315", "The Giant"),
    ("312", "Alicia's Keys"),
    ("300", "Kontakt Factory Library"),
    ("302", "Kontakt Factory Selection"),
    ("711", "SOStrings"),
    ("712", "SOWoodwinds"),
    ("713", "SOBrass"),
    ("714", "SOPercussion"),
    ("R83", "Hemisphere Guitars"),
    ("Y37", "Mood Guitars"),
    ("S87", "Pathfinder Violin"),
    ("S65", "Drum Daddy - Producer Kit"),
    ("V58", "Hammersmith Free"),
    ("082", "KWAYA"),
    ("Y59", "Vocal Colors Bronte"),
    ("Q64", "Spitfire Studio Woodwinds"),
    ("331", "Session Strings"),
    ("332", "Session Strings Pro"),
    ("333", "Session Horns"),
    ("334", "Session Horns Pro"),
    ("362", "Session Guitarist - Strummed Acoustic"),
    ("363", "Session Guitarist - Strummed Acoustic 2"),
    ("364", "Session Guitarist - Electric Sunburst"),
    ("365", "Session Guitarist - Picked Acoustic"),
    ("366", "Session Guitarist - Electric Vintage"),
    ("367", "Session Guitarist - Electric Mint"),
    ("308", "Scarbee Mark I"),
    ("309", "Scarbee A-200"),
    ("310", "Scarbee Clavinet/Pianet"),
    ("311", "Scarbee Rickenbacker Bass"),
    ("304", "Scarbee Pre-Bass"),
    ("305", "Scarbee Jay-Bass"),
    ("306", "Scarbee MM-Bass"),
    ("321", "Abbey Road 60s Drummer"),
    ("322", "Abbey Road 70s Drummer"),
    ("323", "Abbey Road 80s Drummer"),
    ("324", "Abbey Road Modern Drummer"),
    ("325", "Studio Drummer"),
    ("344", "Damage"),
    ("345", "Action Strikes"),
    ("346", "Action Strings"),
    ("347", "Emotive Strings"),
    ("348", "Rise & Hit"),
    ("350", "Cuba"),
    ("351", "West Africa"),
    ("352", "India"),
    ("353", "Middle East"),
    ("354", "East Asia"),
    ("380", "Thrill"),
    ("381", "Mysteria"),
    ("382", "Vocalise"),
    ("383", "Exhale"),
    ("384", "Substance Bass"),
    ("385", "Analog Strings"),
    ("386", "Analog Brass & Winds"),
    ("387", "Rev"),
    ("388", "Signal"),
    ("389", "Arcade"),
    ("390", "Shreddage 3 Stratus"),
    ("391", "Shreddage 3 Hydra"),
    ("392", "Shreddage 3 Serpent"),
    ("393", "Shreddage 3 Rogue"),
    ("394", "Shreddage 3 Jupiter"),
    ("395", "Shreddage 3 Precision"),
    ("396", "Shreddage 3 Abyss"),
    ("397", "Shreddage 3 Archtop"),
    ("398", "Vintage Organs"),
    ("399", "New York Concert Grand"),
    ("400", "Berlin Concert Grand"),
    ("401", "Vienna Concert Grand"),
    ("402", "Upright Piano"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap_chunk(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + payload.len());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn build_wrapper(chunks: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = vec![1, 0, 0, 0];
        for &(id, data) in chunks {
            out.extend(wrap_chunk(id, data));
        }
        out
    }

    fn fl_vst_blob(body: &[u8]) -> Vec<u8> {
        let mut blob = vec![0xF7, 0xFF, 0xFF, 0xFF, 0x0D, 0xFE, 0xFF, 0xFF, 0xFF];
        blob.extend_from_slice(&(body.len() as u32).to_le_bytes());
        blob.extend_from_slice(&[0; 8]);
        blob.extend_from_slice(body);
        blob
    }

    #[test]
    fn extracts_ample_guitar_labs_omnisphere_electrax_purity_presets() {
        let ample = fl_vst_blob(br#"VC2!<?xml version="1.0"?><AEG_STATE Name="Emotional Progression Em2" Ver="3.3.0"/>"#);
        let w = build_wrapper(&[(54, b"Ample Guitar SC"), (56, b"Ample Sound"), (53, &ample)]);
        let info = inspect_wrapper_state(&w);
        assert_eq!(info.plugin_name.as_deref(), Some("Ample Guitar SC"));
        assert_eq!(info.preset_name.as_deref(), Some("Emotional Progression Em2"));

        let labs = fl_vst_blob(br#"<Labs><META family="Soft Piano" name="Soft Piano" tags="Piano"/></Labs>"#);
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"LABS"), (53, &labs)]));
        assert_eq!(info.preset_name.as_deref(), Some("Soft Piano"));

        let omni = fl_vst_blob(
            br#"<SynthMaster><ENTRYDESCR name="Default" library="Omnisphere Library"/><ENTRYDESCR name="Age of Illumination Bass" library="Omnisphere Library"/></SynthMaster>"#,
        );
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"Omnisphere"), (53, &omni)]));
        assert_eq!(info.preset_name.as_deref(), Some("Age of Illumination Bass"));
        assert_eq!(info.library_name.as_deref(), Some("Omnisphere Library"));

        let mut elec_body = vec![0x01];
        elec_body.extend_from_slice(b"0Sparkling Bells BT\0\0\0\0");
        elec_body.resize(65, 0);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"ElectraX"),
            (53, &fl_vst_blob(&elec_body)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Sparkling Bells BT"));

        let mut purity_body = vec![0x4C, 0x02, 0x00, 0x00, 0x00];
        purity_body.extend_from_slice(b"Air in Dimension\0");
        purity_body.resize(64, 0);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Purity"),
            (53, &fl_vst_blob(&purity_body)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Air in Dimension"));
    }

    #[test]
    fn extracts_kontakt_snpid_and_resolves_library() {
        // Construct a minimal DSIN 0x6A block holding UTF-16LE SNPID "K07" (Noire).
        let u16_snpid: Vec<u8> = "K07".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let sz = (8 + 12 + u16_snpid.len()) as u64;
        let mut dsin = Vec::new();
        dsin.extend_from_slice(&sz.to_le_bytes());
        dsin.extend_from_slice(b"DSIN");
        dsin.extend_from_slice(&0x6Au32.to_le_bytes());
        dsin.extend_from_slice(&1u32.to_le_bytes());
        dsin.extend_from_slice(&u16_snpid);

        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Kontakt"),
            (56, b"Native Instruments GmbH"),
            (53, &fl_vst_blob(&dsin)),
        ]));
        assert_eq!(info.library_name.as_deref(), Some("Noire"));
    }

    #[test]
    fn kontakt_bad_dsin_size_never_panics() {
        let mut dsin = Vec::new();
        dsin.extend_from_slice(&1u64.to_le_bytes()); // real-world corrupt/sentinel size
        dsin.extend_from_slice(b"DSIN");
        dsin.extend_from_slice(&0x6Au32.to_le_bytes());
        dsin.extend_from_slice(&1u32.to_le_bytes());
        dsin.extend_from_slice(&[0u8; 32]);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Kontakt"),
            (56, b"Native Instruments GmbH"),
            (53, &fl_vst_blob(&dsin)),
        ]));
        assert_eq!(info.library_name, None);
    }

    #[test]
    fn extracts_roland_xv_zcore_and_d50_presets() {
        let be_pair = |buf: &mut Vec<u8>, a: u32, v: u32| {
            buf.extend_from_slice(&a.to_be_bytes());
            buf.extend_from_slice(&v.to_be_bytes());
        };
        let pack2 = |a: u8, b: u8| (u32::from(a) << 7) | u32::from(b);

        // XV-5080 / SRX: "Flyin' High "
        let mut xv = Vec::new();
        for (i, ch) in [(0, (b'F', b'l')), (2, (b'y', b'i')), (4, (b'n', b'\'')), (6, (b' ', b'H'))] {
            be_pair(&mut xv, 0x03e0_0000 + i, pack2(ch.0, ch.1));
        }
        for (i, ch) in [b'i', b'g', b'h', b' '].into_iter().enumerate() {
            be_pair(&mut xv, 0x03e0_0008 + i as u32, u32::from(ch));
        }
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"XV-5080(VST3 64bit)"),
            (56, b"Roland Cloud"),
            (53, &fl_vst_blob(&xv)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Flyin' High"));

        // ZENOLOGY / JD-800: "AX Alto Sax     "
        let mut zen = vec![0u8; 64];
        for (i, b) in b"AX Alto Sax     ".iter().enumerate() {
            be_pair(&mut zen, 0x0000_1130 + (i as u32) * 4, u32::from(*b));
        }
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"ZENOLOGY"),
            (56, b"Roland Cloud"),
            (53, &fl_vst_blob(&zen)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("AX Alto Sax"));

        // D-50 patch name + tone fallback
        let mut d50 = Vec::new();
        for (a, pair) in [
            (0x180, (b'D', b'-')),
            (0x182, (b'5', b'0')),
            (0x184, (b' ', b'A')),
            (0x186, (b't', b' ')),
            (0x188, (b'N', b'i')),
            (0x18a, (b'g', b'h')),
        ] {
            be_pair(&mut d50, a, pack2(pair.0, pair.1));
        }
        be_pair(&mut d50, 0x18c, (u32::from(b't') << 14) | (u32::from(b' ') << 7) | u32::from(b' '));
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"D-50(VST3 64bit)"),
            (56, b"Roland Cloud"),
            (53, &fl_vst_blob(&d50)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("D-50 At Night"));

        let mut d50_init = Vec::new();
        for (i, b) in b"Music box ".iter().enumerate() {
            be_pair(&mut d50_init, 0x80 + i as u32, u32::from(*b));
        }
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"D-50"),
            (56, b"Roland Cloud"),
            (53, &fl_vst_blob(&d50_init)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Music box"));
    }

    #[test]
    fn extracts_sylenth_omnisphere_serum_triton_arturia_pianoteq_spire_surge_tines_lounge_twin_massive() {
        use std::io::Write;

        // Sylenth1 uncompressed VST2 bank
        let build_sylenth_bank = |active: u32, name: &[u8]| {
            let n_presets = 2u32;
            let n_params = 100u32;
            let base = 20 + (n_params as usize) * 4;
            let stride = (n_params as usize) * 4 + 36;
            let mut bank = vec![0u8; base + (n_presets as usize) * stride];
            bank[..4].copy_from_slice(b"1lys");
            bank[8..12].copy_from_slice(&n_presets.to_le_bytes());
            bank[12..16].copy_from_slice(&n_params.to_le_bytes());
            bank[16..20].copy_from_slice(&active.to_le_bytes());
            let off = base + (active as usize) * stride;
            bank[off..off + name.len()].copy_from_slice(name);
            bank
        };
        let syl_raw = build_sylenth_bank(1, b"LD Hands up Detroit");
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Sylenth1"),
            (53, &fl_vst_blob(&syl_raw)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("LD Hands up Detroit"));

        // Sylenth1 compressed inside VST3 wrapper offset
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&syl_raw).unwrap();
        let compressed = enc.finish().unwrap();
        let mut syl_vst3 = vec![0u8; 268];
        syl_vst3.extend_from_slice(b"1lys\xe5\x0b\x00\x00");
        syl_vst3.extend_from_slice(&compressed);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Sylenth1"),
            (53, &fl_vst_blob(&syl_vst3)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("LD Hands up Detroit"));

        // Omnisphere origLibName + origPatchName past default ENTRYDESCR
        let omni = fl_vst_blob(
            br#"<SynthMaster><ENTRYDESCR name="Default" library="Omnisphere Library"/><SynthSubEngine origLibName="Atmosphere Library" origPatchName="Sore Throat"/></SynthMaster>"#,
        );
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"Omnisphere"), (53, &omni)]));
        assert_eq!(info.preset_name.as_deref(), Some("Sore Throat"));
        assert_eq!(info.library_name.as_deref(), Some("Atmosphere Library"));

        // Keyscape PatchName
        let ks = fl_vst_blob(
            br#"<SynthMaster><ENTRYDESCR name="default" library=""/><Patch PatchName="LA Custom C7 - Studio"/></SynthMaster>"#,
        );
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"Keyscape"), (53, &ks)]));
        assert_eq!(info.preset_name.as_deref(), Some("LA Custom C7 - Studio"));

        // Serum 1 zlib preset name @ 18802
        let mut s1 = vec![0u8; 18900];
        let s1_name = b"Bell - M3h";
        s1[18802..18802 + s1_name.len()].copy_from_slice(s1_name);
        let mut s1_enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        s1_enc.write_all(&s1).unwrap();
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Serum"),
            (53, &fl_vst_blob(&s1_enc.finish().unwrap())),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Bell - M3h"));

        // Serum 2 CBOR helper
        let mut cbor = Vec::new();
        cbor.extend_from_slice(b"presetName");
        cbor.push(0x60 + b"SY - Dotted Flicker".len() as u8);
        cbor.extend_from_slice(b"SY - Dotted Flicker");
        cbor.extend_from_slice(b"selectedPresetPath");
        let sp = b"C:\\Xfer\\Serum 2 Presets\\Presets\\Factory\\Synth\\SY - Dotted Flicker.SerumPreset";
        cbor.push(0x78);
        cbor.push(sp.len() as u8);
        cbor.extend_from_slice(sp);
        assert_eq!(cbor_text_after(&cbor, b"presetName").as_deref(), Some("SY - Dotted Flicker"));
        assert_eq!(
            cbor_text_after(&cbor, b"selectedPresetPath").as_deref(),
            Some("C:\\Xfer\\Serum 2 Presets\\Presets\\Factory\\Synth\\SY - Dotted Flicker.SerumPreset")
        );

        // KORG TRITON Extreme JSON header
        let triton = fl_vst_blob(
            br#"{"version": 1280, "general_program_information": {"name": "BD Grand Concert", "category": "Keyboard        "}}"#,
        );
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"TRITON Extreme"), (53, &triton)]));
        assert_eq!(info.preset_name.as_deref(), Some("BD Grand Concert"));
        assert_eq!(info.library_name.as_deref(), Some("Keyboard"));

        // Arturia Boost text archive
        let arturia = fl_vst_blob(
            b"22 serialization::archive 10 0 7 0 7 13 Dream Strings 7 Factory 60 14 Paul Schilling 7 Strings 0 0 4 Type 11 Grand Piano",
        );
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Analog Lab V"),
            (56, b"Arturia"),
            (53, &arturia),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Dream Strings"));
        assert_eq!(info.library_name.as_deref(), Some("Grand Piano"));

        // Pianoteq tdtM
        let pt_name = b"Concert Harp Recording";
        let mut pt = b"tdtM\x00\x00\x00\x00".to_vec();
        pt.extend_from_slice(&(pt_name.len() as u32).to_le_bytes());
        pt.extend_from_slice(pt_name);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Pianoteq 6"),
            (56, b"Modartt"),
            (53, &fl_vst_blob(&pt)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Concert Harp Recording"));

        // Spire 1.5 base64 + raw deflate JSON
        let mut sp_json = br#"{"preset":{"sel_preset":{"name":"71. PL Expectation"}}}"#.to_vec();
        sp_json.resize(300, b' ');
        let mut def_enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        def_enc.write_all(&sp_json).unwrap();
        let def_bytes = def_enc.finish().unwrap();
        let b64 = encode_base64_for_test(&def_bytes);
        let mut spire_pad = b64;
        while spire_pad.len() < 260 {
            spire_pad.push(b'\n');
        }
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Spire_x64_v1.5.8"),
            (53, &fl_vst_blob(&spire_pad)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("71. PL Expectation"));

        // Surge
        let surge = fl_vst_blob(br#"sub3<patch><meta name="Fairy" category="Monosynth (smooth)"/></patch>"#);
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"Surge"), (53, &surge)]));
        assert_eq!(info.preset_name.as_deref(), Some("Fairy"));
        assert_eq!(info.library_name.as_deref(), Some("Monosynth (smooth)"));

        // FM TiNES 2
        let tines = fl_vst_blob(br#"<STATE><PRESET name="Classic Fantasia Stack"/></STATE>"#);
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"FM TiNES 2"), (53, &tines)]));
        assert_eq!(info.preset_name.as_deref(), Some("Classic Fantasia Stack"));

        // Lounge Lizard EP-4
        let ll = fl_vst_blob(b"{\n\tbankName = \"1 - Tine-based\",\n\tprogramName = \"BFly 1\"\n}");
        let info = inspect_wrapper_state(&build_wrapper(&[(54, b"Lounge Lizard EP-4"), (53, &ll)]));
        assert_eq!(info.preset_name.as_deref(), Some("BFly 1"));
        assert_eq!(info.library_name.as_deref(), Some("1 - Tine-based"));

        // FabFilter Twin 2
        let ff_name = b"Mild Talkbox Rhodes PS";
        let mut ff = b"FabF\x02\x00\x00\x00".to_vec();
        ff.extend_from_slice(&(ff_name.len() as u32).to_le_bytes());
        ff.extend_from_slice(ff_name);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"FabFilter Twin 2"),
            (53, &fl_vst_blob(&ff)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("Mild Talkbox Rhodes PS"));

        // Massive (must NOT hit Kontakt branch)
        let mut m_pay = Vec::new();
        for s in ["80 Poly", "Native Instruments", "Massive", "Sync Lead", "\\@color"] {
            m_pay.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            m_pay.extend_from_slice(&[0, 0]);
        }
        let sz = (8 + 12 + m_pay.len()) as u64;
        let mut m_dsin = Vec::new();
        m_dsin.extend_from_slice(&sz.to_le_bytes());
        m_dsin.extend_from_slice(b"DSIN");
        m_dsin.extend_from_slice(&0x6Cu32.to_le_bytes());
        m_dsin.extend_from_slice(&1u32.to_le_bytes());
        m_dsin.extend_from_slice(&m_pay);
        let info = inspect_wrapper_state(&build_wrapper(&[
            (54, b"Massive"),
            (56, b"Native Instruments"),
            (53, &fl_vst_blob(&m_dsin)),
        ]));
        assert_eq!(info.preset_name.as_deref(), Some("80 Poly"));
        assert_eq!(info.library_name.as_deref(), Some("Sync Lead"));
    }

    fn encode_base64_for_test(input: &[u8]) -> Vec<u8> {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(T[(b0 >> 2) as usize]);
            out.push(T[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]);
            out.push(if chunk.len() > 1 { T[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] } else { b'=' });
            out.push(if chunk.len() > 2 { T[(b2 & 0x3F) as usize] } else { b'=' });
        }
        out
    }

    #[test]
    fn parses_product_hints_xml_and_handles_truncated_chunks() {
        let mut map = HashMap::new();
        parse_product_hints_xml(
            r#"<ProductHints><Product><Name>Noire</Name><SNPID>k07</SNPID></Product></ProductHints>"#,
            &mut map,
        );
        assert_eq!(map.get("K07").map(String::as_str), Some("Noire"));

        for len in 0..24 {
            let buf = vec![0xFFu8; len];
            let _ = inspect_wrapper_state(&buf);
        }
    }
}
