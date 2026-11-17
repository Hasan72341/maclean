use crate::date::Date;
use crate::lens_cache::Journal;
use crate::lens_tree::{LensFile, LensItem, LensKind, LensOptions, LensResult};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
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
    /// The limits the map was folded with. A different shape cannot be served.
    pub options: LensOptions,
    /// Journal point captured before the scan that produced this map.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal: Option<Journal>,
}

const MAGIC: [u8; 4] = [b'M', b'L', b'N', b'S'];
const VERSION: u8 = 2;
const REFERENCE_OFFSET: f64 = 978_307_200.0;
const MAX_HEADER: usize = 64 * 1024 * 1024;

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

fn put_i64(buffer: &mut Vec<u8>, value: i64) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn encode_kinds(item: &LensItem, buffer: &mut Vec<u8>) {
    let mut mask = 0u8;
    for index in 0..LensKind::ALL.len() {
        if item.kind_bytes.get(index).copied().unwrap_or(0) != 0 {
            mask |= 1 << index;
        }
    }
    buffer.push(mask);
    for index in 0..LensKind::ALL.len() {
        if mask & (1 << index) != 0 {
            put_i64(buffer, item.kind_bytes[index]);
        }
    }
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
    match item.modified {
        Some(date) => {
            put_i64(buffer, date.secs);
            put_u32(buffer, date.nanos);
        }
        None => {
            put_i64(buffer, i64::MIN);
            put_u32(buffer, 0);
        }
    }
    put_u32(buffer, item.unreadable.clamp(0, u32::MAX as i64) as u32);
    put_u32(buffer, item.aggregate_count.min(u32::MAX as usize) as u32);
    if has_kinds {
        encode_kinds(item, buffer);
    }
    put_u32(buffer, item.children.len().min(u32::MAX as usize) as u32);
    for child in &item.children {
        encode_item(child, buffer, count);
    }
}

fn header_of(
    result: &LensResult,
    scanned: Date,
    items: i64,
    journal: Option<Journal>,
    options: &LensOptions,
) -> Header {
    Header {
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
        items,
        options: options.clone(),
        journal,
    }
}

fn encode_with(
    result: &LensResult,
    scanned: Date,
    journal: Option<Journal>,
    options: &LensOptions,
) -> Option<Vec<u8>> {
    let mut body: Vec<u8> = Vec::with_capacity(1 << 20);
    let mut count = 0i64;
    encode_item(&result.root, &mut body, &mut count);
    let header = header_of(result, scanned, count, journal, options);
    let json = serde_json::to_vec(&header).ok()?;
    let mut out = Vec::with_capacity(9 + json.len() + body.len());
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&body);
    Some(out)
}

pub fn encode(result: &LensResult, scanned: Date) -> (Option<Vec<u8>>, PathBuf) {
    let options = LensOptions::default();
    (
        encode_with(result, scanned, None, &options),
        file_for(&result.root.path),
    )
}

/// A map folded with `options`, with no journal point: one that can be read
/// and shown, and that a later scan replaces instead of bringing up to date.
pub fn encode_shaped(result: &LensResult, scanned: Date, options: &LensOptions) -> Option<Vec<u8>> {
    encode_with(result, scanned, None, options)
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

/// Writes a snapshot that a later run may serve, tied to the journal point
/// captured at the start of this run.
pub fn write_snapshot(
    result: &LensResult,
    scanned: Date,
    keep: usize,
    journal: &Journal,
    options: &LensOptions,
) -> Option<PathBuf> {
    let data = encode_with(result, scanned, Some(journal.clone()), options)?;
    store(&data, &file_for(&result.root.path), keep)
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

    fn take_i64(&mut self) -> Option<i64> {
        if self.offset + 8 > self.data.len() {
            return None;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.offset..self.offset + 8]);
        self.offset += 8;
        Some(i64::from_le_bytes(bytes))
    }

    fn take_name(&mut self) -> Option<String> {
        let length = self.take_u16()? as usize;
        if self.offset + length > self.data.len() {
            return None;
        }
        let name =
            String::from_utf8_lossy(&self.data[self.offset..self.offset + length]).into_owned();
        self.offset += length;
        Some(name)
    }

    fn take_kinds(&mut self) -> Option<Vec<i64>> {
        let mask = self.take_u8()?;
        let mut kinds = vec![0i64; LensKind::ALL.len()];
        for (index, value) in kinds.iter_mut().enumerate() {
            if mask & (1 << index) != 0 {
                *value = self.take_i64()?;
            }
        }
        Some(kinds)
    }

    fn skip_children(&mut self, count: u32) -> Option<()> {
        for _ in 0..count {
            let flags = self.take_u8()?;
            self.take_u8()?;
            self.take_name()?;
            self.take_i64()?;
            self.take_u32()?;
            self.take_u32()?;
            self.take_i64()?;
            self.take_u32()?;
            self.take_u32()?;
            self.take_u32()?;
            if flags & 8 != 0 {
                self.take_kinds()?;
            }
            let children = self.take_u32()?;
            self.skip_children(children)?;
        }
        Some(())
    }

    /// Reads one node. `remaining` is how many more levels are wanted; zero
    /// skips the children without building them.
    fn item(&mut self, path: Option<&str>, parent_path: &str, remaining: i64) -> Option<LensItem> {
        let flags = self.take_u8()?;
        let kind = LensKind::from_raw(self.take_u8()? as usize);
        let name = self.take_name()?;
        let bytes = self.take_i64()?;
        let files = self.take_u32()? as i64;
        let folders = self.take_u32()? as i64;
        let modified_secs = self.take_i64()?;
        let modified_nanos = self.take_u32()?;
        let unreadable = self.take_u32()? as i64;
        let aggregate_count = self.take_u32()? as usize;
        let kind_bytes = if flags & 8 != 0 {
            self.take_kinds()?
        } else {
            Vec::new()
        };
        let child_count = self.take_u32()?;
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
        let mut children = Vec::new();
        if remaining <= 0 {
            self.skip_children(child_count)?;
        } else {
            children.reserve(child_count as usize);
            for _ in 0..child_count {
                children.push(self.item(None, &own_path, remaining - 1)?);
            }
        }
        let modified = if modified_secs == i64::MIN {
            None
        } else {
            Some(Date {
                secs: modified_secs,
                nanos: modified_nanos.min(999_999_999),
            })
        };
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
            modified,
            children,
            kind_bytes,
            unreadable,
        })
    }
}

pub fn header_at(url: &Path) -> Option<Header> {
    let mut file = File::open(url).ok()?;
    let header = read_header(&mut file)?;
    Some(header)
}

fn read_header(file: &mut File) -> Option<Header> {
    let mut prefix = [0u8; 9];
    file.read_exact(&mut prefix).ok()?;
    if prefix[..4] != MAGIC || prefix[4] != VERSION {
        return None;
    }
    let length = u32::from_le_bytes([prefix[5], prefix[6], prefix[7], prefix[8]]) as usize;
    if length > MAX_HEADER {
        return None;
    }
    let mut json = vec![0u8; length];
    file.read_exact(&mut json).ok()?;
    serde_json::from_slice(&json).ok()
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

/// Loads a map, keeping at most `depth` levels of children. Reading deeper
/// nodes would cost memory the caller never renders; they stay on disk and are
/// read on demand by a later deeper request.
pub fn read_depth(url: &Path, depth: i64) -> Option<LensResult> {
    let data = fs::read(url).ok()?;
    if data.len() < 9 || data[..4] != MAGIC || data[4] != VERSION {
        return None;
    }
    let length = u32::from_le_bytes([data[5], data[6], data[7], data[8]]) as usize;
    if length > MAX_HEADER || data.len() < 9 + length {
        return None;
    }
    let header: Header = serde_json::from_slice(&data[9..9 + length]).ok()?;
    let mut reader = Reader {
        data: &data,
        offset: 9 + length,
    };
    let root = reader.item(Some(&header.root), "", depth)?;
    Some(LensResult {
        root,
        largest: header.largest,
        duration: header.duration,
        unreadable_samples: header.unreadable_samples,
        cancelled: false,
        volume_total: header.volume_total,
        volume_available: header.volume_available,
    })
}

pub fn read(url: &Path) -> Option<LensResult> {
    read_depth(url, i64::MAX)
}

pub fn delete(root: &str) {
    let _ = fs::remove_file(file_for(root));
}

/// Removes every lens snapshot in the cache directory. Returns how many files
/// were deleted.
pub fn clear() -> usize {
    let directory = directory();
    let Ok(entries) = fs::read_dir(&directory) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_snapshot = path.extension().map(|value| value == "mlens").unwrap_or(false);
        let is_marker = path.to_string_lossy().ends_with(".mlens.marker");
        if (is_snapshot || is_marker) && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn prune(keep: usize) {
    for (path, _) in saved().into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}
