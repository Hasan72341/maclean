use crate::date::Date;
use crate::lens_tree::{LensFile, LensItem, LensKind, LensResult};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub root: String,
    /// Seconds since 2001-01-01, as Foundation's default date strategy encodes.
    pub scanned: f64,
    pub duration: f64,
    pub bytes: i64,
    pub files: i64,
    pub folders: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_total: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_available: Option<i64>,
    pub unreadable_samples: Vec<String>,
    pub largest: Vec<LensFile>,
    pub items: i64,
}

const MAGIC: [u8; 4] = [b'M', b'L', b'N', b'S'];
const VERSION: u8 = 1;
const REFERENCE_OFFSET: f64 = 978_307_200.0;

pub fn directory() -> PathBuf {
    if let Ok(custom) = std::env::var("MACLEAN_LENS_CACHE") {
        return PathBuf::from(custom);
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Caches/MacLean/Lens")
}

pub fn file_for(root: &str) -> PathBuf {
    let digest = Sha256::digest(root.as_bytes());
    let prefix: String = digest
        .iter()
        .take(10)
        .map(|byte| format!("{:02x}", byte))
        .collect();
    directory().join(format!("{}.mlens", prefix))
}

fn put_u16(buffer: &mut Vec<u8>, value: u16) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(buffer: &mut Vec<u8>, value: u32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(buffer: &mut Vec<u8>, value: u64) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn put_i64(buffer: &mut Vec<u8>, value: i64) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn encode_item(item: &LensItem, buffer: &mut Vec<u8>, count: &mut i64) {
    *count += 1;
    let mut flags = 0u8;
    if item.is_directory {
        flags |= 1;
    }
    if item.is_package {
        flags |= 2;
    }
    if item.is_aggregate {
        flags |= 4;
    }
    let has_kinds = !item.kind_bytes.is_empty();
    if has_kinds {
        flags |= 8;
    }
    buffer.push(flags);
    buffer.push(item.kind.raw_value() as u8);
    let mut name = item.name.as_bytes();
    if name.len() > u16::MAX as usize {
        name = &name[..u16::MAX as usize];
    }
    put_u16(buffer, name.len() as u16);
    buffer.extend_from_slice(name);
    put_i64(buffer, item.bytes);
    put_u32(buffer, item.files.clamp(0, u32::MAX as i64) as u32);
    put_u32(buffer, item.folders.clamp(0, u32::MAX as i64) as u32);
    let modified = item
        .modified
        .map(|date| date.secs as f64 + date.nanos as f64 / 1_000_000_000.0)
        .unwrap_or(f64::NAN);
    put_u64(buffer, modified.to_bits());
    put_u32(buffer, item.unreadable.clamp(0, u32::MAX as i64) as u32);
    put_u32(buffer, item.aggregate_count.min(u32::MAX as usize) as u32);
    if has_kinds {
        for kind in LensKind::ALL {
            put_i64(
                buffer,
                *item.kind_bytes.get(kind.raw_value()).unwrap_or(&0),
            );
        }
    }
    put_u32(buffer, item.children.len().min(u32::MAX as usize) as u32);
    for child in &item.children {
        encode_item(child, buffer, count);
    }
}

pub fn encode(result: &LensResult, scanned: Date) -> (Option<Vec<u8>>, PathBuf) {
    let mut body: Vec<u8> = Vec::with_capacity(1 << 20);
    let mut count = 0i64;
    encode_item(&result.root, &mut body, &mut count);
    let header = Header {
        root: result.root.path.clone(),
        scanned: scanned.secs as f64 + scanned.nanos as f64 / 1_000_000_000.0 - REFERENCE_OFFSET,
        duration: result.duration,
        bytes: result.root.bytes,
        files: result.root.files,
        folders: result.root.folders,
        volume_total: result.volume_total,
        volume_available: result.volume_available,
        unreadable_samples: result.unreadable_samples.clone(),
        largest: result.largest.clone(),
        items: count,
    };
    let url = file_for(&result.root.path);
    let Ok(json) = serde_json::to_vec(&header) else {
        return (None, url);
    };
    let mut out = Vec::with_capacity(9 + json.len() + body.len());
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&body);
    (Some(out), url)
}

pub fn store(data: &[u8], url: &Path, keep: usize) -> Option<PathBuf> {
    let directory = directory();
    fs::create_dir_all(&directory).ok()?;
    let temporary = directory.join(format!(".{}.tmp", std::process::id()));
    fs::write(&temporary, data).ok()?;
    fs::rename(&temporary, url).ok()?;
    prune(keep);
    Some(url.to_path_buf())
}

pub fn write(result: &LensResult, scanned: Date, keep: usize) -> Option<PathBuf> {
    let (data, url) = encode(result, scanned);
    store(&data?, &url, keep)
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl Reader<'_> {
    fn take_u8(&mut self) -> Option<u8> {
        if self.offset + 1 > self.data.len() {
            return None;
        }
        let value = self.data[self.offset];
        self.offset += 1;
        Some(value)
    }

    fn take_u16(&mut self) -> Option<u16> {
        if self.offset + 2 > self.data.len() {
            return None;
        }
        let mut bytes = [0u8; 2];
        bytes.copy_from_slice(&self.data[self.offset..self.offset + 2]);
        self.offset += 2;
        Some(u16::from_le_bytes(bytes))
    }

    fn take_u32(&mut self) -> Option<u32> {
        if self.offset + 4 > self.data.len() {
            return None;
        }
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&self.data[self.offset..self.offset + 4]);
        self.offset += 4;
        Some(u32::from_le_bytes(bytes))
    }

    fn take_u64(&mut self) -> Option<u64> {
        if self.offset + 8 > self.data.len() {
            return None;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.offset..self.offset + 8]);
        self.offset += 8;
        Some(u64::from_le_bytes(bytes))
    }

    fn take_i64(&mut self) -> Option<i64> {
        if self.offset + 8 > self.data.len() {
            return None;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.offset..self.offset + 8]);
        self.offset += 8;
        Some(i64::from_le_bytes(bytes))
    }

    fn item(&mut self, path: Option<&str>, parent_path: &str) -> Option<LensItem> {
        let flags = self.take_u8()?;
        let kind = LensKind::from_raw(self.take_u8()? as usize);
        let name_length = self.take_u16()? as usize;
        if self.offset + name_length > self.data.len() {
            return None;
        }
        let name = String::from_utf8_lossy(&self.data[self.offset..self.offset + name_length])
            .into_owned();
        self.offset += name_length;
        let bytes = self.take_i64()?;
        let files = self.take_u32()? as i64;
        let folders = self.take_u32()? as i64;
        let modified_bits = self.take_u64()?;
        let unreadable = self.take_u32()? as i64;
        let aggregate_count = self.take_u32()? as usize;
        let mut kind_bytes = Vec::new();
        if flags & 8 != 0 {
            for _ in LensKind::ALL {
                kind_bytes.push(self.take_i64()?);
            }
        }
        let child_count = self.take_u32()? as usize;
        let is_aggregate = flags & 4 != 0;
        let own_path = match path {
            Some(path) => path.to_string(),
            None => {
                if is_aggregate {
                    format!("{}/\u{2026}smaller-items", parent_path)
                } else if parent_path == "/" {
                    format!("/{}", name)
                } else {
                    format!("{}/{}", parent_path, name)
                }
            }
        };
        let mut children = Vec::with_capacity(child_count);
        for _ in 0..child_count {
            children.push(self.item(None, &own_path)?);
        }
        let modified = f64::from_bits(modified_bits);
        Some(LensItem {
            path: own_path,
            name,
            is_directory: flags & 1 != 0,
            is_package: flags & 2 != 0,
            is_aggregate,
            aggregate_count,
            kind,
            bytes,
            files,
            folders,
            modified: if modified.is_nan() {
                None
            } else {
                let secs = modified.floor();
                let nanos = ((modified - secs) * 1_000_000_000.0).round() as u32;
                Some(Date {
                    secs: secs as i64,
                    nanos: nanos.min(999_999_999),
                })
            },
            children,
            kind_bytes,
            unreadable,
        })
    }
}

pub fn header_at(url: &Path) -> Option<Header> {
    let data = fs::read(url).ok()?;
    if data.len() < 9 || data[..4] != MAGIC || data[4] != VERSION {
        return None;
    }
    let length = u32::from_le_bytes([data[5], data[6], data[7], data[8]]) as usize;
    if data.len() < 9 + length {
        return None;
    }
    serde_json::from_slice(&data[9..9 + length]).ok()
}

pub fn saved() -> Vec<(PathBuf, Header)> {
    let entries = match fs::read_dir(directory()) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<(PathBuf, Header)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().map(|value| value == "mlens").unwrap_or(false))
        .filter_map(|path| header_at(&path).map(|header| (path, header)))
        .collect();
    out.sort_by(|lhs, rhs| {
        rhs.1
            .scanned
            .partial_cmp(&lhs.1.scanned)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| lhs.0.cmp(&rhs.0))
    });
    out
}

pub fn read(url: &Path) -> Option<(Header, LensResult)> {
    let data = fs::read(url).ok()?;
    if data.len() < 9 || data[..4] != MAGIC || data[4] != VERSION {
        return None;
    }
    let length = u32::from_le_bytes([data[5], data[6], data[7], data[8]]) as usize;
    if data.len() < 9 + length {
        return None;
    }
    let header: Header = serde_json::from_slice(&data[9..9 + length]).ok()?;
    let mut reader = Reader {
        data: &data,
        offset: 9 + length,
    };
    let root = reader.item(Some(&header.root), "")?;
    Some((
        header.clone(),
        LensResult {
            root,
            largest: header.largest,
            duration: header.duration,
            unreadable_samples: header.unreadable_samples,
            cancelled: false,
            volume_total: header.volume_total,
            volume_available: header.volume_available,
        },
    ))
}

pub fn delete(root: &str) {
    let _ = fs::remove_file(file_for(root));
}

pub fn prune(keep: usize) {
    for (path, _) in saved().into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}
