use crate::plist_reader;
use crate::process_runner;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        c_string: *const std::ffi::c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFURLGetFileSystemRepresentation(
        url: *const c_void,
        resolve_against_base: u8,
        buffer: *mut std::ffi::c_char,
        max_length: isize,
    ) -> u8;
    fn CFRelease(value: *const c_void);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn LSCopyApplicationURLsForBundleIdentifier(
        bundle_identifier: *const c_void,
        error: *mut *const c_void,
    ) -> *const c_void;
}

/// What this Mac itself says is installed, independent of where apps live,
/// whether Spotlight is enabled, or which macOS version is running.
pub struct SystemRegistry {
    registered: Mutex<HashMap<String, bool>>,
    labels: Mutex<Option<HashSet<String>>>,
    namespaces: Mutex<Option<HashSet<String>>>,
}

impl Default for SystemRegistry {
    fn default() -> Self {
        SystemRegistry::new()
    }
}

impl SystemRegistry {
    pub fn new() -> SystemRegistry {
        SystemRegistry {
            registered: Mutex::new(HashMap::new()),
            labels: Mutex::new(None),
            namespaces: Mutex::new(None),
        }
    }

    pub fn shared() -> &'static SystemRegistry {
        static SHARED: OnceLock<SystemRegistry> = OnceLock::new();
        SHARED.get_or_init(SystemRegistry::new)
    }

    /// Is an app with this bundle ID registered with Launch Services and still
    /// on disk outside the Trash?
    pub fn is_registered_app(&self, bundle_id: &str) -> bool {
        let key = bundle_id.to_lowercase();
        if let Some(hit) = self.registered.lock().unwrap().get(&key) {
            return *hit;
        }
        let found = launch_services_lookup(bundle_id);
        self.registered.lock().unwrap().insert(key, found);
        found
    }

    /// Labels of launchd jobs that are loaded now, or whose plist points at a
    /// program that still exists.
    pub fn live_launch_labels(&self, home: &Path) -> HashSet<String> {
        if let Some(cached) = self.labels.lock().unwrap().as_ref() {
            return cached.clone();
        }
        let mut out: HashSet<String> = HashSet::new();
        let listed = process_runner::run(
            "/bin/launchctl",
            &["list".to_string()],
            crate::timeouts::short_query(Duration::from_secs(10)),
        );
        if listed.status == 0 {
            for line in listed.stdout.split('\n').skip(1) {
                if let Some(label) = line.split('\t').next_back() {
                    if label.contains('.') {
                        out.insert(label.to_string());
                    }
                }
            }
        }

        let dirs = [
            home.join("Library/LaunchAgents")
                .to_string_lossy()
                .into_owned(),
            "/Library/LaunchAgents".to_string(),
            "/Library/LaunchDaemons".to_string(),
        ];
        for dir in dirs {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".plist") {
                    continue;
                }
                let plist =
                    plist_reader::dictionary(&PathBuf::from(&dir).join(&name)).unwrap_or_default();
                let Some(label) = plist_reader::string("Label", &plist) else {
                    continue;
                };
                let program = plist_reader::string("Program", &plist).or_else(|| {
                    plist_reader::strings("ProgramArguments", &plist)
                        .into_iter()
                        .next()
                });
                if let Some(program) = program {
                    if Path::new(&program).exists() {
                        out.insert(label);
                    }
                }
            }
        }

        *self.labels.lock().unwrap() = Some(out.clone());
        out
    }

    /// Reverse-DNS namespaces (`org.cups`, `com.openssh`) used by services that
    /// ship with macOS itself, read from the sealed system's launchd folders.
    pub fn os_namespaces(&self) -> HashSet<String> {
        if let Some(cached) = self.namespaces.lock().unwrap().as_ref() {
            return cached.clone();
        }
        let mut out: HashSet<String> = HashSet::new();
        for dir in [
            "/System/Library/LaunchDaemons",
            "/System/Library/LaunchAgents",
        ] {
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".plist") {
                    continue;
                }
                let stem = &name[..name.len() - 6];
                let lower = stem.to_lowercase();
                let parts: Vec<&str> = lower.split('.').collect();
                if parts.len() >= 3 {
                    out.insert(parts[..2].join("."));
                }
            }
        }
        out.remove("com.apple");
        *self.namespaces.lock().unwrap() = Some(out.clone());
        out
    }

    /// Whether Spotlight indexing is on for the boot volume.
    pub fn spotlight_enabled() -> bool {
        let result = process_runner::run(
            "/usr/bin/mdutil",
            &["-s".to_string(), "/".to_string()],
            Duration::from_secs(5),
        );
        result.status == 0 && result.stdout.to_lowercase().contains("enabled")
    }

    /// Folders that hold apps on this Mac: the standard ones plus an
    /// `Applications` folder at the root of every mounted volume.
    pub fn application_roots(home: &Path) -> Vec<String> {
        let mut roots = vec![
            "/Applications".to_string(),
            home.join("Applications").to_string_lossy().into_owned(),
            "/System/Applications".to_string(),
            "/System/Library/CoreServices".to_string(),
            "/Library/Application Support".to_string(),
            home.join("Library/Application Support")
                .to_string_lossy()
                .into_owned(),
        ];
        if let Ok(volumes) = fs::read_dir("/Volumes") {
            for volume in volumes.flatten() {
                let path = format!(
                    "/Volumes/{}/Applications",
                    volume.file_name().to_string_lossy()
                );
                if Path::new(&path).exists() {
                    roots.push(path);
                }
            }
        }
        roots
    }
}

fn launch_services_lookup(bundle_id: &str) -> bool {
    let Ok(c_string) = CString::new(bundle_id) else {
        return false;
    };
    unsafe {
        let identifier = CFStringCreateWithCString(
            std::ptr::null(),
            c_string.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );
        if identifier.is_null() {
            return false;
        }
        let urls = LSCopyApplicationURLsForBundleIdentifier(identifier, std::ptr::null_mut());
        CFRelease(identifier);
        if urls.is_null() {
            return false;
        }
        let count = CFArrayGetCount(urls);
        let mut found = false;
        for index in 0..count {
            let url = CFArrayGetValueAtIndex(urls, index);
            if url.is_null() {
                continue;
            }
            let mut buffer = [0 as std::ffi::c_char; 4096];
            let ok = CFURLGetFileSystemRepresentation(
                url,
                1,
                buffer.as_mut_ptr(),
                buffer.len() as isize,
            );
            if ok == 0 {
                continue;
            }
            let path = CStr::from_ptr(buffer.as_ptr())
                .to_string_lossy()
                .into_owned();
            if !path.contains("/.Trash/") && Path::new(&path).exists() {
                found = true;
                break;
            }
        }
        CFRelease(urls);
        found
    }
}
