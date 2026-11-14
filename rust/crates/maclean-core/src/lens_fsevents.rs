//! macOS FSEvents support for the lens repeat-scan cache.
//!
//! The system calls live in `lens_shim.c` so this crate keeps a single
//! declaration of each CoreServices symbol (`monitor_engine` already binds
//! them). Only what the cache needs: the journal marker, and the paths that
//! changed after a given id.

use crate::lens_cache::{Change, Changes, EventSource, HistoryError, Journal};
use std::ffi::{c_char, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

// FSEventStreamEventFlags values from FSEvents.h.
const MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
const ROOT_CHANGED: u32 = 0x0000_0020;
const MOUNT: u32 = 0x0000_0040;
const UNMOUNT: u32 = 0x0000_0080;

#[repr(C)]
struct Replay {
    paths: *mut *mut c_char,
    flags: *mut u32,
    count: usize,
    capacity: usize,
    unusable: i32,
    history_done: i32,
    since: u64,
}

extern "C" {
    fn lens_journal_marker(
        path: *const c_char,
        out: *mut c_char,
        size: usize,
        device: *mut u64,
        event_id: *mut u64,
    ) -> libc::c_int;
    fn lens_flush_events(path: *const c_char, settle_seconds: f64);
    fn lens_replay_changes(
        path: *const c_char,
        since: u64,
        settle_seconds: f64,
        out: *mut Replay,
    ) -> libc::c_int;
    fn lens_replay_count(replay: *const Replay) -> usize;
    fn lens_replay_path(replay: *const Replay, index: usize) -> *const c_char;
    fn lens_replay_flags(replay: *const Replay, index: usize) -> u32;
    fn lens_replay_free(replay: *mut Replay);
}

pub struct FsEvents;

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// FSEvents reports paths against the resolved root, so `/var/...` comes back
/// as `/private/var/...`. Watch the resolved path; the caller maps the results
/// back onto its own root spelling.
fn watch_path(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl EventSource for FsEvents {
    fn flush(&self, path: &Path) {
        if let Some(path) = c_path(&watch_path(path)) {
            unsafe { lens_flush_events(path.as_ptr(), 0.01) };
        }
    }

    fn journal(&self, path: &Path) -> Option<Journal> {
        let path = c_path(path)?;
        let mut buffer = [0 as c_char; 128];
        let mut device = 0u64;
        let mut event_id = 0u64;
        let ok = unsafe {
            lens_journal_marker(
                path.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut device,
                &mut event_id,
            )
        };
        if ok == 0 || event_id == 0 {
            return None;
        }
        let uuid = unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_str()
            .ok()?
            .to_string();
        Some(Journal {
            device,
            uuid,
            event_id,
        })
    }

    fn changes_since(&self, path: &Path, since: u64) -> Result<Changes, HistoryError> {
        let path = c_path(&watch_path(path)).ok_or(HistoryError::Unavailable)?;
        let mut replay = Replay {
            paths: ptr::null_mut(),
            flags: ptr::null_mut(),
            count: 0,
            capacity: 0,
            unusable: 0,
            history_done: 0,
            since,
        };
        let status = unsafe { lens_replay_changes(path.as_ptr(), since, 0.02, &mut replay) };
        if status != 0 {
            return Err(match status {
                -2 => HistoryError::Dropped,
                -3 => HistoryError::Timeout,
                _ => HistoryError::Unavailable,
            });
        }
        let count = unsafe { lens_replay_count(&replay) };
        let mut changes = Changes::default();
        for index in 0..count {
            let value = unsafe { lens_replay_path(&replay, index) };
            if value.is_null() {
                continue;
            }
            let Ok(text) = unsafe { CStr::from_ptr(value) }.to_str() else {
                continue;
            };
            let flags = unsafe { lens_replay_flags(&replay, index) };
            if flags & ROOT_CHANGED != 0 {
                changes.full = true;
            }
            let deep = flags & (MUST_SCAN_SUBDIRS | MOUNT | UNMOUNT) != 0;
            changes.paths.push(Change {
                path: text.to_string(),
                deep,
            });
        }
        unsafe { lens_replay_free(&mut replay) };
        Ok(changes)
    }
}
