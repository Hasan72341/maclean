use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct MachOSectionDigest {
    pub segment: String,
    pub section: String,
    pub size: i64,
    pub hash: String,
}

#[derive(Clone, Debug)]
pub struct MachOInfo {
    pub is_mach_o: bool,
    pub team_id: Option<String>,
    pub sections: Vec<MachOSectionDigest>,
    pub slice_count: usize,
}

pub fn section_key(segment: &str, section: &str, size: i64) -> String {
    format!("{}\u{0}{}\u{0}{}", segment, section, size)
}

pub fn section_key_with_hash(segment: &str, section: &str, size: i64, hash: &str) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}",
        segment,
        section,
        size,
        hash.to_lowercase()
    )
}

#[derive(Clone, Copy)]
struct ThinLayout {
    is_64: bool,
    little_endian: bool,
}

struct FatLayout {
    count: usize,
    is_64: bool,
}

impl FatLayout {
    fn slice(&self, index: usize, data: &[u8]) -> Option<(usize, usize)> {
        let entry = 8 + index * if self.is_64 { 32 } else { 20 };
        let (offset, size) = if self.is_64 {
            (be64(data, entry + 8)?, be64(data, entry + 16)?)
        } else {
            (be32(data, entry + 8)? as u64, be32(data, entry + 12)? as u64)
        };
        if size == 0 {
            return None;
        }
        let start = usize::try_from(offset).ok()?;
        let length = usize::try_from(size).ok()?;
        if start.checked_add(length)? > data.len() {
            return None;
        }
        Some((start, length))
    }
}

fn thin_layout(data: &[u8], base: usize) -> Option<ThinLayout> {
    match le32(data, base)? {
        0xFEED_FACF => Some(ThinLayout {
            is_64: true,
            little_endian: true,
        }),
        0xFEED_FACE => Some(ThinLayout {
            is_64: false,
            little_endian: true,
        }),
        0xCFFA_EDFE => Some(ThinLayout {
            is_64: true,
            little_endian: false,
        }),
        0xCEFA_EDFE => Some(ThinLayout {
            is_64: false,
            little_endian: false,
        }),
        _ => None,
    }
}

fn fat_layout(data: &[u8]) -> Option<FatLayout> {
    let magic = be32(data, 0)?;
    if magic != 0xCAFE_BABE && magic != 0xCAFE_BABF {
        return None;
    }
    let count = be32(data, 4)?;
    if count == 0 || count >= 64 {
        return None;
    }
    Some(FatLayout {
        count: count as usize,
        is_64: magic == 0xCAFE_BABF,
    })
}

fn is_mach_o_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    matches!(
        magic,
        0xFEED_FACE
            | 0xFEED_FACF
            | 0xCEFA_EDFE
            | 0xCFFA_EDFE
            | 0xCAFE_BABE
            | 0xCAFE_BABF
    )
}

pub fn analyze(
    path: &Path,
    section_keys: Option<&HashSet<String>>,
    need_team_id: bool,
) -> Option<MachOInfo> {
    let mut head = [0u8; 4];
    {
        use std::io::Read;
        let mut file = fs::File::open(path).ok()?;
        file.read_exact(&mut head).ok()?;
    }
    if !is_mach_o_magic(&head) {
        return None;
    }
    let data = fs::read(path).ok()?;

    let mut team_id = None;
    let mut sections = Vec::new();
    let mut slice_count = 0;
    let mut seen: HashSet<MachOSectionDigest> = HashSet::new();

    if let Some(fat) = fat_layout(&data) {
        for index in 0..fat.count {
            let Some((offset, size)) = fat.slice(index, &data) else {
                continue;
            };
            slice_count += 1;
            parse_thin(
                &data,
                offset,
                size,
                need_team_id,
                section_keys,
                &mut team_id,
                &mut sections,
                &mut seen,
            );
        }
    } else if thin_layout(&data, 0).is_some() {
        slice_count = 1;
        parse_thin(
            &data,
            0,
            data.len(),
            need_team_id,
            section_keys,
            &mut team_id,
            &mut sections,
            &mut seen,
        );
    } else {
        return None;
    }

    Some(MachOInfo {
        is_mach_o: true,
        team_id,
        sections,
        slice_count,
    })
}

#[allow(clippy::too_many_arguments)]
fn parse_thin(
    data: &[u8],
    base: usize,
    length: usize,
    need_team_id: bool,
    section_keys: Option<&HashSet<String>>,
    team_id: &mut Option<String>,
    sections: &mut Vec<MachOSectionDigest>,
    seen: &mut HashSet<MachOSectionDigest>,
) {
    let Some(layout) = thin_layout(data, base) else {
        return;
    };
    let le = layout.little_endian;
    let end = base + length;

    let (Some(ncmds), Some(sizeofcmds)) = (u32_at(data, base + 16, le), u32_at(data, base + 20, le))
    else {
        return;
    };
    if ncmds == 0 || ncmds >= 20_000 || sizeofcmds as usize > length {
        return;
    }

    let mut cursor = base + if layout.is_64 { 32 } else { 28 };
    let commands_end = end.min(cursor.saturating_add(sizeofcmds as usize));
    let mut code_signature: Option<(usize, usize)> = None;

    for _ in 0..ncmds {
        if cursor + 8 > commands_end {
            return;
        }
        let (Some(cmd), Some(cmdsize)) = (
            u32_at(data, cursor, le),
            u32_at(data, cursor + 4, le),
        ) else {
            return;
        };
        if cmdsize < 8 || cursor + cmdsize as usize > commands_end {
            return;
        }

        match cmd {
            0x19 => parse_segment_64(
                data,
                cursor,
                base,
                end,
                le,
                section_keys,
                sections,
                seen,
            ),
            0x01 => parse_segment_32(
                data,
                cursor,
                base,
                end,
                le,
                section_keys,
                sections,
                seen,
            ),
            0x1d => {
                if let (Some(offset), Some(size)) = (
                    u32_at(data, cursor + 8, le),
                    u32_at(data, cursor + 12, le),
                ) {
                    if size > 0 {
                        code_signature = Some((offset as usize, size as usize));
                    }
                }
            }
            _ => {}
        }
        cursor += cmdsize as usize;
    }

    if need_team_id && team_id.is_none() {
        if let Some((offset, size)) = code_signature {
            *team_id = parse_team_id(data, base, offset, size, end);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_segment_64(
    data: &[u8],
    command: usize,
    base: usize,
    end: usize,
    le: bool,
    section_keys: Option<&HashSet<String>>,
    sections: &mut Vec<MachOSectionDigest>,
    seen: &mut HashSet<MachOSectionDigest>,
) {
    let Some(nsects) = u32_at(data, command + 64, le) else {
        return;
    };
    if nsects >= 10_000 {
        return;
    }
    let mut section = command + 72;
    for _ in 0..nsects {
        if section + 80 > end {
            return;
        }
        let sect_name = fixed_string(data, section, 16);
        let seg_name = fixed_string(data, section + 16, 16);
        let (Some(size), Some(offset)) = (
            u64_at(data, section + 40, le),
            u32_at(data, section + 48, le),
        ) else {
            section += 80;
            continue;
        };
        append_section(
            data,
            base,
            end,
            &seg_name,
            &sect_name,
            size as i64,
            offset as usize,
            section_keys,
            sections,
            seen,
        );
        section += 80;
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_segment_32(
    data: &[u8],
    command: usize,
    base: usize,
    end: usize,
    le: bool,
    section_keys: Option<&HashSet<String>>,
    sections: &mut Vec<MachOSectionDigest>,
    seen: &mut HashSet<MachOSectionDigest>,
) {
    let Some(nsects) = u32_at(data, command + 48, le) else {
        return;
    };
    if nsects >= 10_000 {
        return;
    }
    let mut section = command + 56;
    for _ in 0..nsects {
        if section + 68 > end {
            return;
        }
        let sect_name = fixed_string(data, section, 16);
        let seg_name = fixed_string(data, section + 16, 16);
        let (Some(size), Some(offset)) = (
            u32_at(data, section + 36, le),
            u32_at(data, section + 40, le),
        ) else {
            section += 68;
            continue;
        };
        append_section(
            data,
            base,
            end,
            &seg_name,
            &sect_name,
            size as i64,
            offset as usize,
            section_keys,
            sections,
            seen,
        );
        section += 68;
    }
}

#[allow(clippy::too_many_arguments)]
fn append_section(
    data: &[u8],
    base: usize,
    end: usize,
    segment: &str,
    section: &str,
    size: i64,
    offset: usize,
    section_keys: Option<&HashSet<String>>,
    sections: &mut Vec<MachOSectionDigest>,
    seen: &mut HashSet<MachOSectionDigest>,
) {
    if size <= 0 {
        return;
    }
    if let Some(keys) = section_keys {
        if !keys.contains(&section_key(segment, section, size)) {
            return;
        }
    }
    let slice_length = end.saturating_sub(base);
    if offset > slice_length || size as u64 > (slice_length - offset) as u64 {
        return;
    }
    let start = base + offset;
    let count = size as usize;
    let Some(finish) = start.checked_add(count) else {
        return;
    };
    if finish > data.len() {
        return;
    }

    let digest = Sha256::digest(&data[start..finish]);
    let mut hash = String::with_capacity(64);
    for byte in digest {
        hash.push_str(&format!("{:02x}", byte));
    }
    let item = MachOSectionDigest {
        segment: segment.to_string(),
        section: section.to_string(),
        size,
        hash,
    };
    if seen.insert(item.clone()) {
        sections.push(item);
    }
}

fn parse_team_id(
    data: &[u8],
    base: usize,
    offset: usize,
    size: usize,
    slice_end: usize,
) -> Option<String> {
    let start = base + offset;
    let end = (start + size).min(slice_end);
    if end > data.len() || start + 12 > end {
        return None;
    }
    let magic = be32(data, start)?;
    if magic != 0xFADE_0CC0 {
        return None;
    }
    let count = be32(data, start + 8)?;
    if count == 0 || count >= 64 {
        return None;
    }

    for index in 0..count as usize {
        let entry = start + 12 + index * 8;
        if entry + 8 > end {
            continue;
        }
        let (Some(kind), Some(blob_offset)) = (be32(data, entry), be32(data, entry + 4)) else {
            continue;
        };
        if kind != 0 {
            continue;
        }
        let blob = start + blob_offset as usize;
        if blob + 52 > end {
            continue;
        }
        if be32(data, blob)? != 0xFADE_0C02 {
            continue;
        }
        let version = be32(data, blob + 8)?;
        if version < 0x20200 {
            continue;
        }
        let team_offset = be32(data, blob + 48)?;
        if team_offset == 0 {
            continue;
        }
        let team_start = blob + team_offset as usize;
        if team_start >= end {
            continue;
        }
        let max_length = 64.min(end - team_start);
        let mut bytes = Vec::new();
        for index in 0..max_length {
            let byte = data[team_start + index];
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        if bytes.is_empty() {
            continue;
        }
        let team = String::from_utf8_lossy(&bytes).into_owned();
        if team.chars().all(|ch| ch.is_alphanumeric()) {
            return Some(team);
        }
    }
    None
}

fn fixed_string(data: &[u8], offset: usize, length: usize) -> String {
    if offset + length > data.len() {
        return String::new();
    }
    let mut bytes = Vec::new();
    for index in 0..length {
        let byte = data[offset + index];
        if byte == 0 {
            break;
        }
        bytes.push(byte);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn le32(data: &[u8], offset: usize) -> Option<u32> {
    let slice = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn be32(data: &[u8], offset: usize) -> Option<u32> {
    let slice = data.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn u32_at(data: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    if little_endian {
        le32(data, offset)
    } else {
        be32(data, offset)
    }
}

fn u64_at(data: &[u8], offset: usize, little_endian: bool) -> Option<u64> {
    let slice = data.get(offset..offset + 8)?;
    let bytes: [u8; 8] = slice.try_into().ok()?;
    Some(if little_endian {
        u64::from_le_bytes(bytes)
    } else {
        u64::from_be_bytes(bytes)
    })
}

fn be64(data: &[u8], offset: usize) -> Option<u64> {
    let slice = data.get(offset..offset + 8)?;
    let bytes: [u8; 8] = slice.try_into().ok()?;
    Some(u64::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_universal_system_binary() {
        let path = Path::new("/usr/bin/true");
        if !path.exists() {
            return;
        }
        let info = analyze(path, None, true).expect("mach-o");
        assert!(info.is_mach_o);
        assert!(info.slice_count > 0);
        assert!(info
            .sections
            .iter()
            .any(|section| section.segment == "__TEXT" && section.section == "__text"));
        assert!(info.sections.iter().all(|section| section.hash.len() == 64));
    }

    #[test]
    fn parses_team_identifier_from_signed_application() {
        let path = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
        if !path.exists() {
            return;
        }
        let info = analyze(path, Some(&HashSet::new()), true).expect("mach-o");
        assert!(info.team_id.is_some());
    }

    #[test]
    fn non_macho_file_returns_none() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.txt");
        fs::write(&path, b"not a mach-o").unwrap();
        assert!(analyze(&path, None, true).is_none());
    }

    #[test]
    fn section_keys_join_with_nul() {
        assert_eq!(
            section_key("__TEXT", "__text", 42),
            format!("__TEXT\0__text\0{}", 42)
        );
        assert_eq!(
            section_key_with_hash("__TEXT", "__text", 42, "AB"),
            format!("__TEXT\0__text\0{}\0ab", 42)
        );
    }
}
