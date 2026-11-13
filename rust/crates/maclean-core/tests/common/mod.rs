#![allow(dead_code)]

use plist::{Dictionary, Value};
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Once;

/// Keeps tests independent from the real user's rules file.
pub fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let path =
            std::env::temp_dir().join(format!("maclean-test-rules-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);
        std::env::set_var("MACLEAN_RULES_FILE", path);
    });
}

pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
}

impl Sandbox {
    pub fn new() -> Sandbox {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = fs::canonicalize(dir.path()).expect("canonical tempdir");
        Sandbox { _dir: dir, home }
    }
}

pub fn write(home: &Path, relative: &str, bytes: usize) -> PathBuf {
    write_filled(home, relative, bytes, 0x41)
}

pub fn write_filled(home: &Path, relative: &str, bytes: usize, fill: u8) -> PathBuf {
    let path = home.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(&path, vec![fill; bytes]).expect("write file");
    path
}

pub fn plist(path: &Path, entries: &[(&str, &str)]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create plist parent");
    }
    let mut dict = Dictionary::new();
    for (key, value) in entries {
        dict.insert((*key).to_string(), Value::String((*value).to_string()));
    }
    Value::Dictionary(dict)
        .to_file_xml(path)
        .expect("write plist");
}

pub fn set_mtime(path: &Path, date: maclean_core::date::Date) {
    let times = [
        libc::timespec {
            tv_sec: date.secs as libc::time_t,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: date.secs as libc::time_t,
            tv_nsec: 0,
        },
    ];
    let c_path = CString::new(path.as_os_str().as_bytes()).expect("path");
    unsafe {
        libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0);
    }
}

pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}
