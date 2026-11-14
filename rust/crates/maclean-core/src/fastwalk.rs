use crate::date::Date;
use std::cell::RefCell;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct EntryInfo {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub alloc_size: i64,
    pub logical_size: i64,
    pub device: u64,
    pub inode: u64,
    pub link_count: u64,
    pub modified: Option<Date>,
    pub compressed: bool,
}

/// One directory entry as it appears in the `getattrlistbulk` buffer. `name`
/// borrows the reader's buffer, so it is only valid for the duration of the
/// visit callback.
pub struct RawEntry<'a> {
    pub name: &'a [u8],
    pub is_dir: bool,
    pub is_symlink: bool,
    pub alloc_size: i64,
    pub logical_size: i64,
    pub device: u64,
    pub inode: u64,
    pub link_count: u64,
    pub modified: Option<Date>,
    pub compressed: bool,
    pub entry_error: bool,
}

const ATTR_BIT_MAP_COUNT: u16 = 5;
const ATTR_CMN_NAME: u32 = 0x0000_0001;
const ATTR_CMN_DEVID: u32 = 0x0000_0002;
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
const ATTR_CMN_FLAGS: u32 = 0x0004_0000;
const ATTR_CMN_FILEID: u32 = 0x0200_0000;
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;
const ATTR_FILE_DATALENGTH: u32 = 0x0000_0200;
const UF_COMPRESSED: u32 = 0x0000_0020;

/// Attributes every walker needs: identity, type, name and timestamps.
pub const COMMON_MASK: u32 = ATTR_CMN_RETURNED_ATTRS
    | ATTR_CMN_NAME
    | ATTR_CMN_DEVID
    | ATTR_CMN_OBJTYPE
    | ATTR_CMN_MODTIME
    | ATTR_CMN_FLAGS
    | ATTR_CMN_FILEID
    | ATTR_CMN_ERROR;
pub const FILE_MASK: u32 = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH;

/// The lean set used by the lens walker: no logical size, because nothing in
/// the map reports it.
pub const LENS_FILE_MASK: u32 = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE;
pub const LENS_COMMON_MASK: u32 = ATTR_CMN_RETURNED_ATTRS
    | ATTR_CMN_NAME
    | ATTR_CMN_DEVID
    | ATTR_CMN_OBJTYPE
    | ATTR_CMN_MODTIME
    | ATTR_CMN_FLAGS
    | ATTR_CMN_FILEID;

pub const DEFAULT_BUFFER_SIZE: usize = 64 * 1024;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

impl AttrList {
    pub fn new(commonattr: u32, fileattr: u32) -> AttrList {
        AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr,
            volattr: 0,
            dirattr: 0,
            fileattr,
            forkattr: 0,
        }
    }
}

extern "C" {
    fn getattrlistbulk(
        dirfd: libc::c_int,
        alist: *mut AttrList,
        attribute_buffer: *mut libc::c_void,
        buffer_size: libc::size_t,
        options: u64,
    ) -> libc::c_int;
    fn getattrlist(
        path: *const libc::c_char,
        alist: *mut AttrList,
        attribute_buffer: *mut libc::c_void,
        buffer_size: libc::size_t,
        options: u64,
    ) -> libc::c_int;
}

/// Allocated size of one file as `URLResourceValues.totalFileAllocatedSize`
/// reports it.
pub fn single_alloc_size(path: &Path) -> Option<i64> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut list = AttrList::new(0, ATTR_FILE_ALLOCSIZE);
    let mut buffer = [0u8; 64];
    let result = unsafe {
        getattrlist(
            c_path.as_ptr(),
            &mut list,
            buffer.as_mut_ptr() as *mut libc::c_void,
            buffer.len(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    if read_u32(&buffer, 0) < 12 {
        return None;
    }
    Some(read_i64(&buffer, 4))
}

fn read_u32(buffer: &[u8], offset: usize) -> u32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buffer[offset..offset + 4]);
    u32::from_ne_bytes(bytes)
}

fn read_i32(buffer: &[u8], offset: usize) -> i32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&buffer[offset..offset + 4]);
    i32::from_ne_bytes(bytes)
}

fn read_u64(buffer: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&buffer[offset..offset + 8]);
    u64::from_ne_bytes(bytes)
}

fn read_i64(buffer: &[u8], offset: usize) -> i64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&buffer[offset..offset + 8]);
    i64::from_ne_bytes(bytes)
}

/// Opens a directory without following a symlink in the last path component.
pub fn open_dir(path: &Path) -> io::Result<libc::c_int> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// Opens a child directory relative to an already open parent.
pub fn open_dir_at(parent: libc::c_int, name: &[u8]) -> io::Result<libc::c_int> {
    let c_name = CString::new(name).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = unsafe {
        libc::openat(
            parent,
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

pub fn close(fd: libc::c_int) {
    unsafe {
        libc::close(fd);
    }
}

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Runs `visit` for every entry of the directory open at `fd`, using
/// `getattrlistbulk` with a reusable per-thread buffer. The callback sees a
/// borrowed name into that buffer and must not retain it. The buffer is moved
/// out of the thread-local slot for the duration of the call, so a callback may
/// itself list another directory.
pub fn visit_dir<F>(fd: libc::c_int, commonattr: u32, fileattr: u32, mut visit: F) -> io::Result<()>
where
    F: FnMut(RawEntry<'_>),
{
    let mut buffer = BUFFER.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    let outcome = visit_with_buffer(&mut buffer, fd, commonattr, fileattr, &mut visit);
    BUFFER.with(|cell| *cell.borrow_mut() = buffer);
    outcome
}

fn visit_with_buffer<F>(
    buffer: &mut Vec<u8>,
    fd: libc::c_int,
    commonattr: u32,
    fileattr: u32,
    visit: &mut F,
) -> io::Result<()>
where
    F: FnMut(RawEntry<'_>),
{
    if buffer.len() < DEFAULT_BUFFER_SIZE {
        buffer.resize(DEFAULT_BUFFER_SIZE, 0);
    }
    let mut list = AttrList::new(commonattr, fileattr);
    let size = buffer.len();
    loop {
        let count = unsafe {
            getattrlistbulk(
                fd,
                &mut list,
                buffer.as_mut_ptr() as *mut libc::c_void,
                size,
                0,
            )
        };
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(error);
        }
        if count == 0 {
            return Ok(());
        }
        let mut offset = 0usize;
        for _ in 0..count {
            if offset + 4 > size {
                break;
            }
            let length = read_u32(buffer, offset) as usize;
            if length < 4 || offset + length > size {
                break;
            }
            if let Some(entry) = entry_at(buffer, offset, length, commonattr, fileattr) {
                visit(entry);
            }
            offset += length;
            offset = (offset + 3) & !3;
        }
    }
}

fn entry_at<'a>(
    buffer: &'a [u8],
    start: usize,
    length: usize,
    commonattr: u32,
    fileattr: u32,
) -> Option<RawEntry<'a>> {
    let mut p = start + 4;
    let end = start + length;

    let mut has = commonattr;
    let mut file_has = fileattr;
    if p + 20 <= end {
        has = read_u32(buffer, p) & commonattr;
        file_has = read_u32(buffer, p + 12) & fileattr;
        p += 20;
    }

    let mut name = &buffer[0..0];
    if has & ATTR_CMN_NAME != 0 && p + 8 <= end {
        let reference = p;
        let data_offset = read_i32(buffer, p) as isize;
        let data_length = read_u32(buffer, p + 4) as usize;
        p += 8;
        let data_start = reference as isize + data_offset;
        if data_start >= 0 && data_length > 0 {
            let start = data_start as usize;
            let raw_end = (start + data_length).min(buffer.len());
            if start < raw_end {
                let mut raw = &buffer[start..raw_end];
                if let Some(last) = raw.last() {
                    if *last == 0 {
                        raw = &raw[..raw.len() - 1];
                    }
                }
                name = raw;
            }
        }
    }
    let mut device = 0u64;
    if has & ATTR_CMN_DEVID != 0 && p + 4 <= end {
        device = read_u32(buffer, p) as u64;
        p += 4;
    }
    let mut is_dir = false;
    let mut is_symlink = false;
    if has & ATTR_CMN_OBJTYPE != 0 && p + 4 <= end {
        let object_type = read_u32(buffer, p);
        is_dir = object_type == 2;
        is_symlink = object_type == 5;
        p += 4;
    }
    let mut modified = None;
    if has & ATTR_CMN_MODTIME != 0 && p + 16 <= end {
        let seconds = read_i64(buffer, p);
        let nanos = read_i64(buffer, p + 8);
        modified = Some(Date {
            secs: seconds,
            nanos: nanos.clamp(0, 999_999_999) as u32,
        });
        p += 16;
    }
    let mut flags = 0u32;
    if has & ATTR_CMN_FLAGS != 0 && p + 4 <= end {
        flags = read_u32(buffer, p);
        p += 4;
    }
    let mut inode = 0u64;
    if has & ATTR_CMN_FILEID != 0 && p + 8 <= end {
        inode = read_u64(buffer, p);
        p += 8;
    }
    let mut entry_error = false;
    if has & ATTR_CMN_ERROR != 0 && p + 4 <= end {
        entry_error = read_u32(buffer, p) != 0;
        p += 4;
    }
    let mut link_count = 1u64;
    if file_has & ATTR_FILE_LINKCOUNT != 0 && p + 4 <= end {
        link_count = read_u32(buffer, p) as u64;
        p += 4;
    }
    let mut alloc_size = 0i64;
    if file_has & ATTR_FILE_ALLOCSIZE != 0 && p + 8 <= end {
        alloc_size = read_i64(buffer, p);
        p += 8;
    }
    let mut logical_size = 0i64;
    if file_has & ATTR_FILE_DATALENGTH != 0 && p + 8 <= end {
        logical_size = read_i64(buffer, p);
    }
    if link_count == 0 {
        link_count = 1;
    }
    Some(RawEntry {
        name,
        is_dir,
        is_symlink,
        alloc_size,
        logical_size,
        device,
        inode,
        link_count,
        modified,
        compressed: flags & UF_COMPRESSED != 0,
        entry_error,
    })
}

/// Lists a directory with one `getattrlistbulk` syscall per batch, falling back
/// to `read_dir` plus `lstat` on filesystems that do not support it.
pub fn read_dir(path: &Path) -> Vec<EntryInfo> {
    read_dir_result(path).unwrap_or_default()
}

/// Like [`read_dir`], but reports a directory that cannot be read instead of
/// returning an empty list, so callers can tell "empty" from "unreadable".
pub fn read_dir_result(path: &Path) -> io::Result<Vec<EntryInfo>> {
    let fd = open_dir(path)?;
    let result = read_dir_bulk(fd);
    close(fd);
    match result {
        Ok(entries) => Ok(entries),
        Err(_) => read_dir_fallback(path),
    }
}

fn read_dir_bulk(fd: libc::c_int) -> io::Result<Vec<EntryInfo>> {
    let mut entries = Vec::new();
    visit_dir(fd, COMMON_MASK, FILE_MASK, |entry| {
        if entry.name.starts_with(b"._") {
            return;
        }
        entries.push(EntryInfo {
            name: String::from_utf8_lossy(entry.name).into_owned(),
            is_dir: entry.is_dir,
            is_symlink: entry.is_symlink,
            alloc_size: entry.alloc_size,
            logical_size: entry.logical_size,
            device: entry.device,
            inode: entry.inode,
            link_count: entry.link_count,
            modified: entry.modified,
            compressed: entry.compressed,
        });
    })?;
    Ok(entries)
}

fn read_dir_fallback(path: &Path) -> io::Result<Vec<EntryInfo>> {
    if fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(path)?;
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let file_type = metadata.file_type();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("._") {
            continue;
        }
        let compressed = std::os::macos::fs::MetadataExt::st_flags(&metadata) & UF_COMPRESSED != 0;
        out.push(EntryInfo {
            name,
            is_dir: file_type.is_dir(),
            is_symlink: file_type.is_symlink(),
            alloc_size: (metadata.blocks() as i64).saturating_mul(512),
            logical_size: metadata.len() as i64,
            device: metadata.dev(),
            inode: metadata.ino(),
            link_count: metadata.nlink(),
            modified: metadata.modified().ok().map(Date::from_system_time),
            compressed,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn lists_names_types_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file.bin");
        let mut handle = fs::File::create(&file).unwrap();
        handle.write_all(&[7u8; 8192]).unwrap();
        drop(handle);
        fs::create_dir(dir.path().join("sub")).unwrap();
        std::os::unix::fs::symlink(&file, dir.path().join("link")).unwrap();

        let entries = read_dir(dir.path());
        assert_eq!(entries.len(), 3);
        let file = entries.iter().find(|entry| entry.name == "file.bin").unwrap();
        assert!(!file.is_dir && !file.is_symlink);
        assert!(file.alloc_size >= 8192);
        assert_eq!(file.link_count, 1);
        let sub = entries.iter().find(|entry| entry.name == "sub").unwrap();
        assert!(sub.is_dir);
        let link = entries.iter().find(|entry| entry.name == "link").unwrap();
        assert!(link.is_symlink);
    }

    #[test]
    fn bulk_sizes_match_lstat_and_hard_links_report_counts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data.bin");
        let mut handle = fs::File::create(&file).unwrap();
        handle.write_all(&[3u8; 100_000]).unwrap();
        drop(handle);
        let link = dir.path().join("second.bin");
        fs::hard_link(&file, &link).unwrap();

        let entries = read_dir_result(dir.path()).unwrap();
        assert_eq!(entries.len(), 2);
        for entry in &entries {
            let metadata = fs::symlink_metadata(dir.path().join(&entry.name)).unwrap();
            assert_eq!(entry.alloc_size, (metadata.blocks() as i64) * 512);
            assert_eq!(entry.device, metadata.dev());
            assert_eq!(entry.inode, metadata.ino());
            assert_eq!(entry.link_count, metadata.nlink());
            assert_eq!(entry.link_count, 2);
        }
        assert_eq!(entries[0].logical_size, 100_000);
    }

    #[test]
    fn missing_directory_is_an_error_not_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_dir_result(&dir.path().join("nope")).is_err());
        assert!(read_dir_result(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn dot_underscore_entries_are_hidden() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("._resource"), b"x").unwrap();
        fs::write(dir.path().join("real"), b"x").unwrap();
        let entries = read_dir(dir.path());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "real");
    }
}
