use crate::date::Date;
use std::ffi::CString;
use std::fs;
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
const ATTR_FILE_DATALENGTH: u32 = 0x0002_0000;
const UF_COMPRESSED: u32 = 0x0000_0020;

const COMMON_MASK: u32 = ATTR_CMN_RETURNED_ATTRS
    | ATTR_CMN_NAME
    | ATTR_CMN_DEVID
    | ATTR_CMN_OBJTYPE
    | ATTR_CMN_MODTIME
    | ATTR_CMN_FLAGS
    | ATTR_CMN_FILEID
    | ATTR_CMN_ERROR;
const FILE_MASK: u32 = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH;

#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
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
/// reports it. Bulk lookups differ for compressed files, so those ask again.
pub fn single_alloc_size(path: &Path) -> Option<i64> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut list = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_ALLOCSIZE,
        forkattr: 0,
    };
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
    let slice = &buffer[..];
    if read_u32(slice, 0) < 12 {
        return None;
    }
    Some(read_i64(slice, 4))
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

/// Lists a directory with one `getattrlistbulk` syscall per batch, falling back
/// to `read_dir` plus `lstat` on filesystems that do not support it.
pub fn read_dir(path: &Path) -> Vec<EntryInfo> {
    let mut entries = match read_dir_bulk(path) {
        Some(entries) => entries,
        None => read_dir_fallback(path),
    };
    for entry in entries.iter_mut() {
        if entry.compressed && !entry.is_dir && !entry.is_symlink {
            if let Some(size) = single_alloc_size(&path.join(&entry.name)) {
                entry.alloc_size = size;
            }
        }
    }
    entries
}

fn read_dir_bulk(path: &Path) -> Option<Vec<EntryInfo>> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return None;
    }

    let mut entries = Vec::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut list = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: COMMON_MASK,
        volattr: 0,
        dirattr: 0,
        fileattr: FILE_MASK,
        forkattr: 0,
    };

    loop {
        let count = unsafe {
            getattrlistbulk(
                fd,
                &mut list,
                buffer.as_mut_ptr() as *mut libc::c_void,
                buffer.len(),
                0,
            )
        };
        if count < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            unsafe {
                libc::close(fd);
            }
            return None;
        }
        if count == 0 {
            break;
        }

        let mut offset = 0usize;
        for _ in 0..count {
            if offset + 4 > buffer.len() {
                break;
            }
            let length = read_u32(&buffer, offset) as usize;
            if length < 4 || offset + length > buffer.len() {
                break;
            }
            let entry = entry_at(&buffer, offset, length);
            if !entry.name.starts_with("._") {
                entries.push(entry);
            }
            offset += length;
            offset = (offset + 3) & !3;
        }
    }

    unsafe {
        libc::close(fd);
    }
    Some(entries)
}

fn entry_at(buffer: &[u8], start: usize, length: usize) -> EntryInfo {
    let mut info = EntryInfo::default();
    let mut p = start + 4;
    let end = start + length;

    let mut has = COMMON_MASK;
    let mut file_has = FILE_MASK;
    if p + 20 <= end {
        has = read_u32(buffer, p);
        file_has = read_u32(buffer, p + 16);
        p += 20;
    }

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
                info.name = String::from_utf8_lossy(raw).into_owned();
            }
        }
    }
    if has & ATTR_CMN_DEVID != 0 && p + 4 <= end {
        info.device = read_u32(buffer, p) as u64;
        p += 4;
    }
    if has & ATTR_CMN_OBJTYPE != 0 && p + 4 <= end {
        let object_type = read_u32(buffer, p);
        info.is_dir = object_type == 2;
        info.is_symlink = object_type == 5;
        p += 4;
    }
    if has & ATTR_CMN_MODTIME != 0 && p + 16 <= end {
        let seconds = read_i64(buffer, p);
        info.modified = Some(Date::from_unix(seconds));
        p += 16;
    }
    let mut flags = 0u32;
    if has & ATTR_CMN_FLAGS != 0 && p + 4 <= end {
        flags = read_u32(buffer, p);
        p += 4;
    }
    if has & ATTR_CMN_FILEID != 0 && p + 8 <= end {
        info.inode = read_u64(buffer, p);
        p += 8;
    }
    if has & ATTR_CMN_ERROR != 0 && p + 4 <= end {
        p += 4;
    }
    let mut logical_size = 0i64;
    if file_has & ATTR_FILE_ALLOCSIZE != 0 && p + 8 <= end {
        info.alloc_size = read_i64(buffer, p);
        p += 8;
    }
    if file_has & ATTR_FILE_DATALENGTH != 0 && p + 8 <= end {
        logical_size = read_i64(buffer, p);
    }
    info.logical_size = logical_size;
    info.compressed = flags & UF_COMPRESSED != 0;
    if info.link_count == 0 {
        info.link_count = 1;
    }
    info
}

fn read_dir_fallback(path: &Path) -> Vec<EntryInfo> {
    if fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Vec::new();
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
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
    out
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
}
