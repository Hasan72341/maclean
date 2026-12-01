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
    /// An iCloud item kept online only: nothing of it is on this disk.
    pub dataless: bool,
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
    /// The BSD flags as stored, when they were asked for.
    pub flags: u32,
    /// How many entries a directory holds, when that was asked for.
    pub entry_count: Option<u32>,
    /// Another volume is mounted on this directory, or will be on entering it.
    pub mount_point: bool,
}

impl RawEntry<'_> {
    /// A directory its parent's listing reports as holding nothing, and that
    /// is what it seems: not a firmlink (which reports nothing and leads to a
    /// full directory on another volume), not a placeholder still in the
    /// cloud, not a mount point.
    ///
    /// This is a hint, never proof: a directory an image is grafted onto
    /// reports nothing as well and carries no mark at all. `is_empty_dir`
    /// settles it.
    pub fn seems_empty(&self) -> bool {
        self.is_dir
            && self.entry_count == Some(0)
            && !self.mount_point
            && self.flags & (SF_FIRMLINK | SF_DATALESS) == 0
    }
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
const ATTR_CMN_USERACCESS: u32 = 0x0020_0000;
const ATTR_DIR_ENTRYCOUNT: u32 = 0x0000_0002;
const ATTR_DIR_MOUNTSTATUS: u32 = 0x0000_0004;
/// A volume is mounted here, or one will be when the directory is entered.
const DIR_MNTSTATUS_MOUNTED_OR_TRIGGER: u32 = 0x0000_0003;
const FSOPT_NOFOLLOW: u64 = 0x0000_0001;
const SF_FIRMLINK: u32 = 0x0080_0000;
const SF_DATALESS: u32 = 0x4000_0000;
const VDIR: u32 = 2;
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

/// What the lens walker asks about a directory in its parent's listing, so
/// that an empty one need not be opened at all.
pub const LENS_DIR_MASK: u32 = ATTR_DIR_ENTRYCOUNT | ATTR_DIR_MOUNTSTATUS;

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
        AttrList::with_dir(commonattr, 0, fileattr)
    }

    pub fn with_dir(commonattr: u32, dirattr: u32, fileattr: u32) -> AttrList {
        AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr,
            volattr: 0,
            dirattr,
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

const ATTR_CMN_CRTIME: u32 = 0x0000_0200;
const ATTR_CMN_ACCTIME: u32 = 0x0000_1000;
const ATTR_CMN_ADDEDTIME: u32 = 0x1000_0000;

/// When a file was made, last opened, and put in the folder it is in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FileTimes {
    pub created: Option<Date>,
    pub accessed: Option<Date>,
    /// Not every file system keeps this one.
    pub added: Option<Date>,
}

/// The times of one file that a directory listing does not carry. A link is
/// asked about itself, not about what it leads to.
pub fn file_times(path: &Path) -> FileTimes {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return FileTimes::default();
    };
    let wanted = ATTR_CMN_CRTIME | ATTR_CMN_ACCTIME | ATTR_CMN_ADDEDTIME;
    let mut list = AttrList::new(ATTR_CMN_RETURNED_ATTRS | wanted, 0);
    let mut buffer = [0u8; 96];
    let result = unsafe {
        getattrlist(
            c_path.as_ptr(),
            &mut list,
            buffer.as_mut_ptr() as *mut libc::c_void,
            buffer.len(),
            FSOPT_NOFOLLOW,
        )
    };
    if result != 0 {
        return FileTimes::default();
    }
    // The length, then which attributes came back, then those attributes in
    // the order of their bits.
    let length = (read_u32(&buffer, 0) as usize).min(buffer.len());
    if length < 24 {
        return FileTimes::default();
    }
    let returned = read_u32(&buffer, 4);
    let mut offset = 24;
    let mut times = FileTimes::default();
    for (bit, slot) in [
        (ATTR_CMN_CRTIME, &mut times.created),
        (ATTR_CMN_ACCTIME, &mut times.accessed),
        (ATTR_CMN_ADDEDTIME, &mut times.added),
    ] {
        if returned & bit == 0 {
            continue;
        }
        if offset + 16 > length {
            break;
        }
        let secs = read_i64(&buffer, offset);
        let nanos = read_i64(&buffer, offset + 8);
        offset += 16;
        if secs != 0 || nanos != 0 {
            *slot = Some(Date {
                secs,
                nanos: nanos.clamp(0, 999_999_999) as u32,
            });
        }
    }
    times
}

/// Whether `path` is a directory that can be listed and holds nothing, asked
/// of whatever the path leads to rather than of its entry in the parent. One
/// call, where finding the same out by listing takes an open, a read and a
/// close.
///
/// The difference matters: a directory that a volume is mounted on, that is a
/// firmlink, or that a disk image is grafted onto (Apple's downloaded assets
/// are) is empty as its parent stores it and full when it is opened. Asking
/// by path sees what opening would.
pub fn is_empty_dir(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let common = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_OBJTYPE | ATTR_CMN_USERACCESS;
    let mut list = AttrList::with_dir(common, ATTR_DIR_ENTRYCOUNT | ATTR_DIR_MOUNTSTATUS, 0);
    // Length, the five words saying what came back, then the four values.
    let mut buffer = [0u8; 4 + 20 + 16];
    let result = unsafe {
        getattrlist(
            c_path.as_ptr(),
            &mut list,
            buffer.as_mut_ptr() as *mut libc::c_void,
            buffer.len(),
            FSOPT_NOFOLLOW,
        )
    };
    if result != 0 || (read_u32(&buffer, 0) as usize) < buffer.len() {
        return false;
    }
    let returned_common = read_u32(&buffer, 4);
    let returned_dir = read_u32(&buffer, 12);
    if returned_common & common != common
        || returned_dir & (ATTR_DIR_ENTRYCOUNT | ATTR_DIR_MOUNTSTATUS)
            != (ATTR_DIR_ENTRYCOUNT | ATTR_DIR_MOUNTSTATUS)
    {
        return false;
    }
    let object_type = read_u32(&buffer, 24);
    let access = read_u32(&buffer, 28);
    let entries = read_u32(&buffer, 32);
    let mount = read_u32(&buffer, 36);
    object_type == VDIR
        && access & (libc::R_OK as u32) != 0
        && entries == 0
        && mount & DIR_MNTSTATUS_MOUNTED_OR_TRIGGER == 0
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
pub fn visit_dir<F>(fd: libc::c_int, commonattr: u32, fileattr: u32, visit: F) -> io::Result<()>
where
    F: FnMut(RawEntry<'_>),
{
    visit_dir_with(fd, commonattr, 0, fileattr, visit)
}

/// [`visit_dir`], also asking about each directory among the entries
/// (`dirattr`: [`LENS_DIR_MASK`], or nothing).
pub fn visit_dir_with<F>(
    fd: libc::c_int,
    commonattr: u32,
    dirattr: u32,
    fileattr: u32,
    mut visit: F,
) -> io::Result<()>
where
    F: FnMut(RawEntry<'_>),
{
    let mut buffer = BUFFER.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    let outcome = visit_with_buffer(&mut buffer, fd, commonattr, dirattr, fileattr, &mut visit);
    BUFFER.with(|cell| *cell.borrow_mut() = buffer);
    outcome
}

fn visit_with_buffer<F>(
    buffer: &mut Vec<u8>,
    fd: libc::c_int,
    commonattr: u32,
    dirattr: u32,
    fileattr: u32,
    visit: &mut F,
) -> io::Result<()>
where
    F: FnMut(RawEntry<'_>),
{
    if buffer.len() < DEFAULT_BUFFER_SIZE {
        buffer.resize(DEFAULT_BUFFER_SIZE, 0);
    }
    let mut list = AttrList::with_dir(commonattr, dirattr, fileattr);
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
            if let Some(entry) = entry_at(buffer, offset, length, commonattr, dirattr, fileattr) {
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
    dirattr: u32,
    fileattr: u32,
) -> Option<RawEntry<'a>> {
    let mut p = start + 4;
    let end = start + length;

    let mut has = commonattr;
    let mut dir_has = dirattr;
    let mut file_has = fileattr;
    if p + 20 <= end {
        has = read_u32(buffer, p) & commonattr;
        dir_has = read_u32(buffer, p + 8) & dirattr;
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
    // What is asked about directories comes before what is asked about
    // files, and an entry carries only the group that is its own.
    let mut entry_count = None;
    if dir_has & ATTR_DIR_ENTRYCOUNT != 0 && p + 4 <= end {
        if is_dir {
            entry_count = Some(read_u32(buffer, p));
        }
        p += 4;
    }
    let mut mount_point = false;
    if dir_has & ATTR_DIR_MOUNTSTATUS != 0 && p + 4 <= end {
        mount_point = is_dir && read_u32(buffer, p) & DIR_MNTSTATUS_MOUNTED_OR_TRIGGER != 0;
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
        flags,
        entry_count,
        mount_point,
    })
}

/// One entry of a [`Listing`].
#[derive(Clone, Copy, Debug)]
pub struct Listed {
    name: (u32, u32),
    pub is_dir: bool,
    pub is_symlink: bool,
    /// A directory its parent's listing takes for empty; see
    /// [`RawEntry::seems_empty`].
    pub seems_empty: bool,
    pub alloc_size: i64,
    pub device: u64,
    pub inode: u64,
    pub link_count: u64,
    pub modified: Option<Date>,
}

/// A directory's entries, held in two buffers that are used again for the
/// next directory, so that listing a million files allocates nothing for
/// their names.
#[derive(Default)]
pub struct Listing {
    names: Vec<u8>,
    entries: Vec<Listed>,
}

impl Listing {
    /// Replaces what is held with the entries of `path`, as [`read_dir`]
    /// would list them. After an error nothing is held.
    pub fn read(&mut self, path: &Path) -> io::Result<()> {
        self.clear();
        let fd = open_dir(path)?;
        let bulk = visit_dir_with(fd, COMMON_MASK, LENS_DIR_MASK, LENS_FILE_MASK, |entry| {
            if entry.name.starts_with(b"._") {
                return;
            }
            let seems_empty = entry.seems_empty();
            self.push(
                entry.name,
                Listed {
                    name: (0, 0),
                    is_dir: entry.is_dir,
                    is_symlink: entry.is_symlink,
                    seems_empty,
                    alloc_size: entry.alloc_size,
                    device: entry.device,
                    inode: entry.inode,
                    link_count: entry.link_count,
                    modified: entry.modified,
                },
            );
        });
        close(fd);
        if bulk.is_ok() {
            return Ok(());
        }
        self.clear();
        for entry in read_dir_fallback(path)? {
            self.push(
                entry.name.as_bytes(),
                Listed {
                    name: (0, 0),
                    is_dir: entry.is_dir,
                    is_symlink: entry.is_symlink,
                    seems_empty: false,
                    alloc_size: entry.alloc_size,
                    device: entry.device,
                    inode: entry.inode,
                    link_count: entry.link_count,
                    modified: entry.modified,
                },
            );
        }
        Ok(())
    }

    fn push(&mut self, name: &[u8], mut entry: Listed) {
        entry.name = (self.names.len() as u32, name.len() as u32);
        self.names.extend_from_slice(name);
        self.entries.push(entry);
    }

    fn clear(&mut self) {
        // One enormous directory should not keep its room for the rest of
        // the walk.
        if self.entries.capacity() > 65_536 {
            self.entries = Vec::new();
            self.names = Vec::new();
        }
        self.names.clear();
        self.entries.clear();
    }

    pub fn entries(&self) -> &[Listed] {
        &self.entries
    }

    /// The entry's name, as [`EntryInfo::name`] would hold it.
    pub fn name(&self, entry: &Listed) -> std::borrow::Cow<'_, str> {
        let (start, length) = (entry.name.0 as usize, entry.name.1 as usize);
        String::from_utf8_lossy(&self.names[start..start + length])
    }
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
            dataless: entry.flags & SF_DATALESS != 0,
        });
    })?;
    Ok(entries)
}

pub(crate) fn read_dir_fallback(path: &Path) -> io::Result<Vec<EntryInfo>> {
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
        let flags = std::os::macos::fs::MetadataExt::st_flags(&metadata);
        let compressed = flags & UF_COMPRESSED != 0;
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
            dataless: flags & SF_DATALESS != 0,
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

    /// Lists `dir` the way the lens walker does and returns, for each
    /// directory in it, whether the listing takes it for empty.
    fn seeming_empty(dir: &Path) -> Vec<(String, bool, Option<u32>)> {
        let fd = open_dir(dir).unwrap();
        let mut seen = Vec::new();
        visit_dir_with(fd, COMMON_MASK, LENS_DIR_MASK, LENS_FILE_MASK, |entry| {
            if entry.is_dir {
                seen.push((
                    String::from_utf8_lossy(entry.name).into_owned(),
                    entry.seems_empty(),
                    entry.entry_count,
                ));
            } else {
                assert_eq!(entry.entry_count, None, "a file has no entry count");
                assert!(!entry.seems_empty());
            }
        })
        .unwrap();
        close(fd);
        seen.sort();
        seen
    }

    #[test]
    fn a_listing_says_how_many_entries_each_directory_holds() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        fs::create_dir_all(dir.path().join("full/inner")).unwrap();
        fs::write(dir.path().join("full/a"), b"x").unwrap();
        fs::write(dir.path().join("full/b"), b"x").unwrap();
        fs::write(dir.path().join("file"), vec![1u8; 5000]).unwrap();
        assert_eq!(
            seeming_empty(dir.path()),
            vec![
                ("empty".to_string(), true, Some(0)),
                ("full".to_string(), false, Some(3)),
            ]
        );
    }

    #[test]
    fn asking_about_directories_leaves_what_is_read_about_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data.bin"), vec![3u8; 100_000]).unwrap();
        fs::hard_link(dir.path().join("data.bin"), dir.path().join("again.bin")).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        let fd = open_dir(dir.path()).unwrap();
        let mut files = Vec::new();
        visit_dir_with(fd, COMMON_MASK, LENS_DIR_MASK, FILE_MASK, |entry| {
            if !entry.is_dir {
                files.push((entry.alloc_size, entry.logical_size, entry.link_count, entry.inode));
            }
        })
        .unwrap();
        close(fd);
        assert_eq!(files.len(), 2);
        for (alloc, logical, links, inode) in files {
            let metadata = fs::symlink_metadata(dir.path().join("data.bin")).unwrap();
            assert_eq!(alloc, (metadata.blocks() as i64) * 512);
            assert_eq!(logical, 100_000);
            assert_eq!(links, 2);
            assert_eq!(inode, metadata.ino());
        }
    }

    #[test]
    fn only_a_readable_directory_with_nothing_in_it_is_empty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(is_empty_dir(&empty));

        let full = dir.path().join("full");
        fs::create_dir(&full).unwrap();
        fs::write(full.join("a"), b"x").unwrap();
        assert!(!is_empty_dir(&full));
        fs::remove_file(full.join("a")).unwrap();
        assert!(is_empty_dir(&full), "emptied since");

        let file = dir.path().join("file");
        fs::write(&file, b"x").unwrap();
        assert!(!is_empty_dir(&file));
        assert!(!is_empty_dir(&dir.path().join("missing")));

        // A link to an empty directory is a link, not a directory.
        std::os::unix::fs::symlink(&empty, dir.path().join("link")).unwrap();
        assert!(!is_empty_dir(&dir.path().join("link")));

        // One that may not be listed is for the walker to report as such.
        if unsafe { libc::geteuid() } != 0 {
            let locked = dir.path().join("locked");
            fs::create_dir(&locked).unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            assert!(!is_empty_dir(&locked));
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn a_firmlink_or_a_mount_point_never_seems_empty() {
        // The system volume keeps empty directories where the data volume's
        // /Users, /Applications and others show through, and /dev is a mount.
        let root = seeming_empty(Path::new("/"));
        for name in ["Users", "Applications", "Library", "dev"] {
            if let Some((_, seems, _)) = root.iter().find(|(entry, _, _)| entry == name) {
                assert!(!seems, "/{name} is taken for empty");
            }
        }
        assert!(!is_empty_dir(Path::new("/Users")));
        assert!(!is_empty_dir(Path::new("/dev")));
    }

    #[test]
    fn a_listing_holds_what_read_dir_returns_and_is_used_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data.bin"), vec![3u8; 100_000]).unwrap();
        fs::write(dir.path().join("._hidden"), b"x").unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        fs::create_dir(dir.path().join("full")).unwrap();
        fs::write(dir.path().join("full/a"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("full"), dir.path().join("link")).unwrap();

        let mut listing = Listing::default();
        listing.read(dir.path()).unwrap();
        let mut held: Vec<(String, bool, bool, bool, i64, u64, u64)> = listing
            .entries()
            .iter()
            .map(|entry| {
                (
                    listing.name(entry).into_owned(),
                    entry.is_dir,
                    entry.is_symlink,
                    entry.seems_empty,
                    entry.alloc_size,
                    entry.inode,
                    entry.link_count,
                )
            })
            .collect();
        held.sort();
        let mut expected: Vec<(String, bool, bool, bool, i64, u64, u64)> = read_dir(dir.path())
            .into_iter()
            .map(|entry| {
                let empty = entry.name == "empty";
                (entry.name, entry.is_dir, entry.is_symlink, empty, entry.alloc_size, entry.inode, entry.link_count)
            })
            .collect();
        expected.sort();
        assert_eq!(held, expected);
        assert_eq!(held.len(), 4, "the ._ file is left out");

        listing.read(&dir.path().join("full")).unwrap();
        assert_eq!(listing.entries().len(), 1);
        assert_eq!(listing.name(&listing.entries()[0]), "a");
        assert!(listing.read(&dir.path().join("missing")).is_err());
        assert!(listing.entries().is_empty(), "nothing is held after an error");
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
