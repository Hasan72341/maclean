use crate::date::Date;
use crate::fastwalk;
use crate::file_sizer;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersionItem {
    pub file_path: String,
    pub version_path: String,
    pub modified: Date,
    pub bytes: i64,
    pub selected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersionFile {
    pub path: String,
    pub app: String,
    pub bytes: i64,
    pub versions: Vec<DocumentVersionItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersionsReport {
    pub files: Vec<DocumentVersionFile>,
    pub total_bytes: i64,
    pub selected_bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl DocumentVersionsReport {
    pub fn empty() -> DocumentVersionsReport {
        DocumentVersionsReport::default()
    }
}

#[link(name = "objc")]
#[link(name = "Foundation", kind = "framework")]
extern "C" {
    pub(crate) fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    pub(crate) fn objc_msgSend();
    pub(crate) fn objc_autoreleasePoolPush() -> *mut c_void;
    pub(crate) fn objc_autoreleasePoolPop(pool: *mut c_void);
}

type SendId = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type SendIdId = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
type SendUsize = unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize;
type SendIdUsize = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
type SendF64 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> f64;
type SendBoolErr = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i8;
type SendCString = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *const c_char;

pub(crate) fn selector(name: &str) -> *mut c_void {
    let text = CString::new(name).unwrap();
    unsafe { sel_registerName(text.as_ptr()) }
}

unsafe fn send_id(receiver: *mut c_void, name: &str) -> *mut c_void {
    let function: SendId = std::mem::transmute(objc_msgSend as *const ());
    function(receiver, selector(name))
}

unsafe fn send_id_arg(receiver: *mut c_void, name: &str, argument: *mut c_void) -> *mut c_void {
    let function: SendIdId = std::mem::transmute(objc_msgSend as *const ());
    function(receiver, selector(name), argument)
}

unsafe fn send_usize(receiver: *mut c_void, name: &str) -> usize {
    let function: SendUsize = std::mem::transmute(objc_msgSend as *const ());
    function(receiver, selector(name))
}

unsafe fn send_f64(receiver: *mut c_void, name: &str) -> f64 {
    let function: SendF64 = std::mem::transmute(objc_msgSend as *const ());
    function(receiver, selector(name))
}

unsafe fn send_bool_error(receiver: *mut c_void, name: &str) -> bool {
    let function: SendBoolErr = std::mem::transmute(objc_msgSend as *const ());
    let mut error: *mut c_void = std::ptr::null_mut();
    function(receiver, selector(name), &mut error) != 0
}

unsafe fn ns_string(text: &str) -> *mut c_void {
    let class = objc_getClass(c"NSString".as_ptr());
    let value = CString::new(text).unwrap_or_default();
    send_id_arg(class, "stringWithUTF8String:", value.as_ptr() as *mut c_void)
}

unsafe fn ns_url(path: &Path) -> *mut c_void {
    let class = objc_getClass(c"NSURL".as_ptr());
    let text = ns_string(&path.to_string_lossy());
    send_id_arg(class, "fileURLWithPath:", text)
}

unsafe fn string_from_ns(value: *mut c_void) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let function: SendCString = std::mem::transmute(objc_msgSend as *const ());
    let pointer = function(value, selector("UTF8String"));
    if pointer.is_null() {
        return None;
    }
    std::ffi::CStr::from_ptr(pointer)
        .to_str()
        .ok()
        .map(|text| text.to_string())
}

#[derive(Clone, Debug)]
pub struct FileVersion {
    pub url_path: String,
    pub modified: Date,
}

unsafe fn with_version_objects<T>(
    path: &Path,
    callback: impl FnOnce(&[*mut c_void]) -> T,
) -> Option<T> {
    let pool = objc_autoreleasePoolPush();
    let class = objc_getClass(c"NSFileVersion".as_ptr());
    let url = ns_url(path);
    let versions = send_id_arg(class, "otherVersionsOfItemAtURL:", url);
    if versions.is_null() {
        objc_autoreleasePoolPop(pool);
        return None;
    }
    let count = send_usize(versions, "count");
    let object_at: SendIdUsize = std::mem::transmute(objc_msgSend as *const ());
    let mut objects = Vec::with_capacity(count);
    for index in 0..count {
        let version = object_at(versions, selector("objectAtIndex:"), index);
        if !version.is_null() {
            objects.push(version);
        }
    }
    let result = callback(&objects);
    objc_autoreleasePoolPop(pool);
    Some(result)
}

fn others(path: &Path) -> Vec<FileVersion> {
    unsafe {
        with_version_objects(path, |objects| {
            let mut out = Vec::new();
            for version in objects {
                let version = *version;
                let version_url = send_id(version, "URL");
                let Some(url_path) = string_from_ns(send_id(version_url, "path")) else {
                    continue;
                };
                let modified = send_id(version, "modificationDate");
                if modified.is_null() {
                    continue;
                }
                let seconds = send_f64(modified, "timeIntervalSince1970");
                let secs = seconds.floor();
                let nanos = ((seconds - secs) * 1_000_000_000.0).round() as u32;
                out.push(FileVersion {
                    url_path,
                    modified: Date {
                        secs: secs as i64,
                        nanos: nanos.min(999_999_999),
                    },
                });
            }
            out
        })
        .unwrap_or_default()
    }
}

fn remove_version(path: &Path, target: &str) -> bool {
    unsafe {
        with_version_objects(path, |objects| {
            for version in objects {
                let version = *version;
                let version_url = send_id(version, "URL");
                let Some(url_path) = string_from_ns(send_id(version_url, "path")) else {
                    continue;
                };
                if url_path == target {
                    return send_bool_error(version, "removeAndReturnError:");
                }
            }
            false
        })
        .unwrap_or(false)
    }
}

const DEFAULT_EXTENSIONS: [&str; 10] = [
    "pages",
    "sffpages",
    "pages-tef",
    "key",
    "sffkey",
    "key-tef",
    "numbers",
    "sffnumbers",
    "numbers-tef",
    "sketch",
];

fn is_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .map(|value| DEFAULT_EXTENSIONS.contains(&value.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_package(name: &str) -> bool {
    let extension = Path::new(name)
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    [
        "app", "bundle", "framework", "plugin", "appex", "xpc", "photoslibrary", "musiclibrary",
        "kext", "rtfd", "playground", "scptd", "pages", "key", "numbers",
    ]
    .contains(&extension.as_str())
}

fn application_name(path: &Path) -> String {
    match path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .as_str()
    {
        "pages" | "sffpages" | "pages-tef" => "Pages".to_string(),
        "numbers" | "sffnumbers" | "numbers-tef" => "Numbers".to_string(),
        "key" | "sffkey" | "key-tef" => "Keynote".to_string(),
        "sketch" => "Sketch".to_string(),
        _ => "Documents".to_string(),
    }
}

pub fn selected_indexes(dates: &[Date], window: f64) -> Vec<usize> {
    if dates.len() <= 1 {
        return Vec::new();
    }
    let mut selected = Vec::new();
    for index in 1..(dates.len() - 1) {
        let earlier = dates[index - 1];
        let later = dates[index];
        let difference = (later.secs - earlier.secs) as f64
            + (later.nanos as f64 - earlier.nanos as f64) / 1_000_000_000.0;
        if difference.abs() < window {
            selected.push(index);
        }
    }
    selected
}

fn walk(
    directory: &Path,
    scanned: &mut usize,
    max_files: usize,
    window: f64,
    files: &mut Vec<DocumentVersionFile>,
) {
    for entry in fastwalk::read_dir(directory) {
        if *scanned >= max_files {
            return;
        }
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = directory.join(&entry.name);
        if is_extension(&entry.name) {
            *scanned += 1;
            let versions = others(&path);
            if !versions.is_empty() {
                let mut dated = versions;
                dated.sort_by(|lhs, rhs| {
                    lhs.modified
                        .cmp(&rhs.modified)
                        .then_with(|| lhs.url_path.cmp(&rhs.url_path))
                });
                let dates: Vec<Date> = dated.iter().map(|version| version.modified).collect();
                let selected = selected_indexes(&dates, window);
                let items: Vec<DocumentVersionItem> = dated
                    .iter()
                    .enumerate()
                    .map(|(index, version)| DocumentVersionItem {
                        file_path: path.to_string_lossy().into_owned(),
                        version_path: version.url_path.clone(),
                        modified: version.modified,
                        bytes: file_sizer::measure(Path::new(&version.url_path)).bytes,
                        selected: selected.contains(&index),
                    })
                    .collect();
                let total: i64 = items.iter().map(|item| item.bytes).sum();
                files.push(DocumentVersionFile {
                    path: path.to_string_lossy().into_owned(),
                    app: application_name(&path),
                    bytes: total,
                    versions: items,
                });
            }
        }
        if entry.is_dir && !is_package(&entry.name) {
            walk(&path, scanned, max_files, window, files);
        }
    }
}

pub fn scan(
    home: &Path,
    roots: Option<&[PathBuf]>,
    selection_window: f64,
    max_files: usize,
) -> DocumentVersionsReport {
    let search_roots: Vec<PathBuf> = match roots {
        Some(roots) => roots.to_vec(),
        None => [
            home.join("Documents"),
            home.join("Desktop"),
            home.join("Downloads"),
            home.join("Library/Mobile Documents"),
        ]
        .into_iter()
        .filter(|path| path.exists())
        .collect(),
    };

    let mut files: Vec<DocumentVersionFile> = Vec::new();
    let mut scanned = 0usize;
    for root in &search_roots {
        if scanned >= max_files {
            break;
        }
        walk(root, &mut scanned, max_files, selection_window, &mut files);
    }

    files.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    let total_bytes = files.iter().map(|file| file.bytes).sum();
    let selected_bytes = files
        .iter()
        .map(|file| {
            file.versions
                .iter()
                .filter(|version| version.selected)
                .map(|version| version.bytes)
                .sum::<i64>()
        })
        .sum();
    DocumentVersionsReport {
        files,
        total_bytes,
        selected_bytes,
        error: if search_roots.is_empty() {
            Some("No document search roots were accessible.".to_string())
        } else {
            None
        },
    }
}

pub fn clean(report: &DocumentVersionsReport, apply: bool) -> crate::deep_cleaner::DeepCleanResult {
    let mut result = crate::deep_cleaner::DeepCleanResult::default();
    for file in &report.files {
        let versions = others(Path::new(&file.path));
        if versions.is_empty() {
            result.failed.push(crate::deep_cleaner::DeepCleanFailure {
                path: file.path.clone(),
                reason: "could not read versions".to_string(),
            });
            continue;
        }
        for item in file.versions.iter().filter(|item| item.selected) {
            if !versions
                .iter()
                .any(|version| version.url_path == item.version_path)
            {
                result
                    .failed
                    .push(crate::deep_cleaner::DeepCleanFailure {
                        path: item.version_path.clone(),
                        reason: "version disappeared".to_string(),
                    });
                continue;
            }
            result.planned.push(item.version_path.clone());
            if !apply {
                continue;
            }
            if remove_version(Path::new(&file.path), &item.version_path) {
                result.deleted.push(item.version_path.clone());
            } else {
                result
                    .failed
                    .push(crate::deep_cleaner::DeepCleanFailure {
                        path: item.version_path.clone(),
                        reason: "could not remove version".to_string(),
                    });
            }
        }
    }
    result
}
