//! macOS FSEvents support for the lens repeat-scan cache.
//!
//! The system calls live in `lens_shim.c` so this crate keeps a single
//! declaration of each CoreServices symbol (`monitor_engine` already binds
//! them). Only what the cache needs: the volume UUID, the last recorded event
//! id, and the paths that changed after a given id.

use crate::lens_cache::EventSource;
use std::ffi::{c_char, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

#[repr(C)]
struct Replay {
    paths: *mut *mut c_char,
    count: usize,
    capacity: usize,
    unusable: i32,
    history_done: i32,
}

extern "C" {
    fn lens_volume_uuid(path: *const c_char, out: *mut c_char, size: usize) -> libc::c_int;
    fn lens_last_event_id(path: *const c_char) -> u64;
    fn lens_replay_changes(path: *const c_char, since: u64, out: *mut Replay) -> libc::c_int;
    fn lens_replay_count(replay: *const Replay) -> usize;
    fn lens_replay_path(replay: *const Replay, index: usize) -> *const c_char;
    fn lens_replay_free(replay: *mut Replay);
}

pub struct FsEvents;

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

impl EventSource for FsEvents {
    fn volume_uuid(&self, path: &Path) -> Option<String> {
        let path = c_path(path)?;
        let mut buffer = [0 as c_char; 128];
        let ok = unsafe { lens_volume_uuid(path.as_ptr(), buffer.as_mut_ptr(), buffer.len()) };
        if ok == 0 {
            return None;
        }
        unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_str()
            .ok()
            .map(|text| text.to_string())
    }

    fn current_event_id(&self, path: &Path) -> Option<u64> {
        let path = c_path(path)?;
        let id = unsafe { lens_last_event_id(path.as_ptr()) };
        (id != 0).then_some(id)
    }

    fn changes_since(&self, path: &Path, since: u64) -> Option<Vec<String>> {
        let path = c_path(path)?;
        let mut replay = Replay {
            paths: ptr::null_mut(),
            count: 0,
            capacity: 0,
            unusable: 0,
            history_done: 0,
        };
        let status = unsafe { lens_replay_changes(path.as_ptr(), since, &mut replay) };
        if status != 0 {
            return None;
        }
        let count = unsafe { lens_replay_count(&replay) };
        let mut paths = Vec::with_capacity(count);
        for index in 0..count {
            let value = unsafe { lens_replay_path(&replay, index) };
            if !value.is_null() {
                if let Ok(text) = unsafe { CStr::from_ptr(value) }.to_str() {
                    paths.push(text.to_string());
                }
            }
        }
        unsafe { lens_replay_free(&mut replay) };
        Some(paths)
    }
}
