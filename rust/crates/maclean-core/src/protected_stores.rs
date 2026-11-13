use crate::file_sizer;
use crate::process_runner::{self, ProcessResult};
use crate::safety;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectedStoreItem {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub bytes: i64,
    pub detail: String,
    pub requires_root: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UniversalBinaryItem {
    pub path: String,
    pub name: String,
    pub archs: Vec<String>,
    pub bytes: i64,
    pub estimated_savings: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectedStoreReport {
    #[serde(rename = "isRoot")]
    pub is_root: bool,
    pub deleted_users: Vec<ProtectedStoreItem>,
    pub document_versions: Vec<ProtectedStoreItem>,
    pub system_caches: Vec<ProtectedStoreItem>,
    pub universal_binaries: Vec<UniversalBinaryItem>,
    pub errors: Vec<String>,
}

impl ProtectedStoreReport {
    pub fn empty() -> ProtectedStoreReport {
        ProtectedStoreReport::default()
    }

    pub fn total_bytes(&self) -> i64 {
        self.deleted_users
            .iter()
            .map(|item| item.bytes)
            .sum::<i64>()
            + self
                .document_versions
                .iter()
                .map(|item| item.bytes)
                .sum::<i64>()
            + self
                .system_caches
                .iter()
                .map(|item| item.bytes)
                .sum::<i64>()
    }

    pub fn universal_bytes(&self) -> i64 {
        self.universal_binaries.iter().map(|item| item.bytes).sum()
    }

    pub fn universal_savings(&self) -> i64 {
        self.universal_binaries
            .iter()
            .map(|item| item.estimated_savings)
            .sum()
    }
}

pub fn default_system_cache_roots() -> Vec<PathBuf> {
    [
        "/Library/Caches",
        "/Library/Logs",
        "/private/var/log",
        "/private/var/db/diagnostics",
        "/private/var/db/uuidtext",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

pub struct ProtectedStoreScanOptions {
    pub deleted_users_root: PathBuf,
    pub document_versions_root: PathBuf,
    pub system_cache_roots: Vec<PathBuf>,
    pub application_roots: Option<Vec<PathBuf>>,
    pub home: PathBuf,
}

impl Default for ProtectedStoreScanOptions {
    fn default() -> ProtectedStoreScanOptions {
        ProtectedStoreScanOptions {
            deleted_users_root: PathBuf::from("/Users/DeletedUsers"),
            document_versions_root: PathBuf::from("/.DocumentRevisions-V100"),
            system_cache_roots: default_system_cache_roots(),
            application_roots: None,
            home: crate::rules::expand_tilde("~").into(),
        }
    }
}

pub fn scan(options: &ProtectedStoreScanOptions) -> ProtectedStoreReport {
    let mut errors: Vec<String> = Vec::new();

    let deleted = scan_deleted_user_installers(&options.deleted_users_root, &mut errors);
    let versions = scan_children(
        &options.document_versions_root,
        "document-version",
        "Document revision history",
        true,
        &mut errors,
    );
    let mut caches: Vec<ProtectedStoreItem> = Vec::new();
    for root in &options.system_cache_roots {
        caches.extend(scan_children(
            root,
            "system-cache",
            &root.to_string_lossy(),
            true,
            &mut errors,
        ));
    }
    let applications = options.application_roots.clone().unwrap_or_else(|| {
        vec![
            PathBuf::from("/Applications"),
            options.home.join("Applications"),
        ]
    });
    let universal = scan_universal_binaries(&applications, &mut errors);

    let mut report = ProtectedStoreReport {
        is_root: unsafe { libc::geteuid() } == 0,
        deleted_users: deleted,
        document_versions: versions,
        system_caches: caches,
        universal_binaries: universal,
        errors,
    };
    report
        .deleted_users
        .sort_by_key(|item| std::cmp::Reverse(item.bytes));
    report
        .document_versions
        .sort_by_key(|item| std::cmp::Reverse(item.bytes));
    report
        .system_caches
        .sort_by_key(|item| std::cmp::Reverse(item.bytes));
    report
        .universal_binaries
        .sort_by_key(|item| std::cmp::Reverse(item.estimated_savings));
    report
}

fn read_entries(dir: &Path, errors: &mut Vec<String>) -> Option<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(entries) => Some(entries.flatten().map(|entry| entry.path()).collect()),
        Err(error) => {
            errors.push(format!(
                "Could not read {}: {}. Root or Full Disk Access may be required.",
                dir.to_string_lossy(),
                error
            ));
            None
        }
    }
}

fn scan_deleted_user_installers(root: &Path, errors: &mut Vec<String>) -> Vec<ProtectedStoreItem> {
    if !root.exists() {
        return Vec::new();
    }
    let Some(entries) = read_entries(root, errors) else {
        return Vec::new();
    };

    entries
        .into_iter()
        .filter(|entry| {
            let name = entry
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let extension = entry
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if name.starts_with('.') || extension != "dmg" {
                return false;
            }
            match fs::symlink_metadata(entry) {
                Ok(metadata) => metadata.is_file() && !metadata.file_type().is_symlink(),
                Err(_) => false,
            }
        })
        .map(|entry| {
            let size = file_sizer::measure(&entry);
            ProtectedStoreItem {
                path: entry.to_string_lossy().into_owned(),
                name: entry
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                kind: "deleted-user".to_string(),
                bytes: size.bytes,
                detail: "Deleted-user installer".to_string(),
                requires_root: true,
                device: size.device,
                inode: size.inode,
            }
        })
        .collect()
}

fn scan_children(
    root: &Path,
    kind: &str,
    detail: &str,
    requires_root: bool,
    errors: &mut Vec<String>,
) -> Vec<ProtectedStoreItem> {
    if !root.exists() {
        return Vec::new();
    }
    let Some(entries) = read_entries(root, errors) else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for entry in entries
        .into_iter()
        .filter(|entry| {
            !entry
                .file_name()
                .map(|name| name.to_string_lossy().starts_with('.'))
                .unwrap_or(false)
        })
        .take(500)
    {
        let name = entry
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        match fs::symlink_metadata(&entry) {
            Ok(metadata) if metadata.file_type().is_symlink() => continue,
            Err(_) => continue,
            _ => {}
        }
        let size = file_sizer::measure(&entry);
        if size.bytes == 0 && !size.is_directory {
            continue;
        }
        items.push(ProtectedStoreItem {
            path: entry.to_string_lossy().into_owned(),
            name,
            kind: kind.to_string(),
            bytes: size.bytes,
            detail: detail.to_string(),
            requires_root,
            device: size.device,
            inode: size.inode,
        });
    }
    items
}

fn scan_universal_binaries(
    application_roots: &[PathBuf],
    errors: &mut Vec<String>,
) -> Vec<UniversalBinaryItem> {
    let _ = errors;
    let mut items = Vec::new();
    for applications in application_roots {
        let Ok(apps) = fs::read_dir(applications) else {
            continue;
        };
        for app_entry in apps.flatten() {
            let app = app_entry.path();
            if app.extension().map(|value| value != "app").unwrap_or(true) || is_hidden(&app) {
                continue;
            }
            if !should_scan_application(&app) {
                continue;
            }
            let contents = app.join("Contents");
            collect_macho_candidates(&contents, &app, &mut items);
        }
    }
    items
}

fn collect_macho_candidates(dir: &Path, app: &Path, items: &mut Vec<UniversalBinaryItem>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let candidate = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let metadata = match fs::symlink_metadata(&candidate) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_macho_candidates(&candidate, app, items);
            continue;
        }
        let path_text = candidate.to_string_lossy();
        if path_text == "/Contents"
            || candidate
                .extension()
                .map(|value| value == "lproj")
                .unwrap_or(false)
            || name == "CodeResources"
            || path_text.contains("/_CodeSignature/")
            || !is_macho(&candidate)
        {
            continue;
        }
        let Some(archs) = architectures(&candidate) else {
            continue;
        };
        if archs.len() <= 1 {
            continue;
        }
        let size = file_sizer::measure(&candidate);
        let estimated = std::cmp::max(0, size.bytes - size.bytes / archs.len() as i64);
        items.push(UniversalBinaryItem {
            path: candidate.to_string_lossy().into_owned(),
            name: app
                .file_stem()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default(),
            archs,
            bytes: size.bytes,
            estimated_savings: estimated,
            device: size.device,
            inode: size.inode,
        });
    }
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

fn should_scan_application(app: &Path) -> bool {
    let path = safety::resolve(&app.to_string_lossy());
    !(path.starts_with("/System/") || path.starts_with("/Library/Apple/"))
}

fn architectures(binary: &Path) -> Option<Vec<String>> {
    let result: ProcessResult = process_runner::run(
        "/usr/bin/lipo",
        &["-archs".to_string(), binary.to_string_lossy().into_owned()],
        Duration::from_secs(10),
    );
    if result.status != 0 {
        return None;
    }
    Some(
        result
            .stdout
            .split_whitespace()
            .filter(|value| !value.is_empty() && *value != "Non-fat")
            .map(|value| value.to_string())
            .collect(),
    )
}

fn is_macho(path: &Path) -> bool {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut data = [0u8; 4];
    if file.read_exact(&mut data).is_err() {
        return false;
    }
    let magic = u32::from_ne_bytes(data);
    matches!(
        magic,
        0xFEED_FACE
            | 0xCEFA_EDFE
            | 0xFEED_FACF
            | 0xCFFA_EDFE
            | 0xCAFE_BABE
            | 0xBEBA_FECA
            | 0xCAFE_BABF
            | 0xBFBA_FECA
    )
}
