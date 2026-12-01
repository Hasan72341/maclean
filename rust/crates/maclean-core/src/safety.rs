use std::fmt;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SafetyError {
    ForbiddenPath(String),
    OutsideAllowedRoot(String),
    SymbolicLink(String),
    Missing(String),
    Changed(String),
}

impl fmt::Display for SafetyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SafetyError::ForbiddenPath(path) => {
                write!(formatter, "refusing to touch protected path {}", path)
            }
            SafetyError::OutsideAllowedRoot(path) => {
                write!(formatter, "{} is outside the rule's allowed roots", path)
            }
            SafetyError::SymbolicLink(path) => write!(formatter, "{} is a symbolic link", path),
            SafetyError::Missing(path) => write!(formatter, "{} no longer exists", path),
            SafetyError::Changed(path) => {
                write!(formatter, "{} changed since it was scanned", path)
            }
        }
    }
}

impl std::error::Error for SafetyError {}

/// Resolves a path with `realpath` when it exists, otherwise standardises it
/// lexically. This mirrors `PathCanon.resolve`.
pub fn resolve(path: &str) -> String {
    if path.is_empty() {
        return path.to_string();
    }
    if let Ok(resolved) = fs::canonicalize(path) {
        return resolved.to_string_lossy().into_owned();
    }
    standardized(path)
}

/// The folders a home is made of. None of them is ever offered for removal.
const HOME_FOLDERS: [&str; 13] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
    "Applications",
    "Developer",
    "Sites",
    ".Trash",
    "iCloud Drive (Archive)",
];

/// Why something the user picked from a list must not be removed, or `None`
/// when it may be. Both paths are resolved ones (see [`resolve`]).
///
/// What may go: things inside the home folder, /Applications, a mounted
/// volume or /Users/Shared. What may not: the home folder, the folders it is
/// made of, the folders directly in its Library, where a cloud provider
/// keeps its files, and a volume itself.
pub fn removal_refusal(resolved: &str, home: &str) -> Option<&'static str> {
    if resolved == "/" || resolved == home {
        return Some("the home folder itself");
    }
    let (parent, name) = match resolved.rfind('/') {
        Some(0) => ("/", &resolved[1..]),
        Some(index) => (&resolved[..index], &resolved[index + 1..]),
        None => ("", resolved),
    };
    if parent == home && HOME_FOLDERS.contains(&name) {
        return Some("a top-level home folder");
    }
    let library = format!("{}/Library", home);
    if parent == library {
        return Some("a top-level Library folder");
    }
    if parent == format!("{}/CloudStorage", library)
        || resolved == format!("{}/Mobile Documents/com~apple~CloudDocs", library)
    {
        return Some("a cloud provider root");
    }
    if parent == "/Volumes" {
        return Some("a volume root");
    }
    let inside = resolved.starts_with(&format!("{}/", home))
        || ["/Volumes/", "/Users/Shared/", "/Applications/"]
            .iter()
            .any(|root| resolved.starts_with(root));
    if !inside {
        return Some("outside the locations MacLean may remove");
    }
    None
}

/// Lexical standardisation: makes the path absolute, collapses `//`, `.` and
/// `..` without touching the filesystem.
pub fn standardized(path: &str) -> String {
    let absolute = if path.starts_with('/') {
        path.to_string()
    } else {
        let base = std::env::current_dir().unwrap_or_else(|_| Path::new("/").to_path_buf());
        format!("{}/{}", base.to_string_lossy(), path)
    };

    let mut components: Vec<String> = Vec::new();
    for component in Path::new(&absolute).components() {
        match component {
            Component::RootDir => components.clear(),
            Component::CurDir => {}
            Component::ParentDir => {
                components.pop();
            }
            Component::Normal(value) => components.push(value.to_string_lossy().into_owned()),
            Component::Prefix(_) => {}
        }
    }
    if components.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", components.join("/"))
    }
}

const FORBIDDEN_ROOTS: [&str; 15] = [
    "/",
    "/System",
    "/Library",
    "/Applications",
    "/Users",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/private",
    "/var",
    "/opt",
    "/Volumes",
    "/cores",
    "/dev",
];

pub fn validate(
    path: &str,
    roots: &[std::path::PathBuf],
    home: &Path,
    allow_root_itself: bool,
) -> Result<(), SafetyError> {
    if path.is_empty() || path == "/" || path.contains("/../") {
        return Err(SafetyError::ForbiddenPath(path.to_string()));
    }

    let canonical_path = resolve(path);
    let canonical_home = resolve(&standardized(&home.to_string_lossy()));

    let mut forbidden: Vec<String> = FORBIDDEN_ROOTS.iter().map(|p| resolve(p)).collect();
    forbidden.push(canonical_home);
    if forbidden.iter().any(|entry| entry == &canonical_path) {
        return Err(SafetyError::ForbiddenPath(path.to_string()));
    }

    let inside_allowed_root = roots.iter().any(|root| {
        let root_path = resolve(&standardized(&root.to_string_lossy()));
        if allow_root_itself && canonical_path == root_path {
            return true;
        }
        canonical_path.starts_with(&format!("{}/", root_path))
    });
    if !inside_allowed_root {
        return Err(SafetyError::OutsideAllowedRoot(path.to_string()));
    }

    if !Path::new(path).exists() {
        return Err(SafetyError::Missing(path.to_string()));
    }

    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(SafetyError::SymbolicLink(path.to_string()));
        }
    }

    Ok(())
}

pub fn validate_identity(
    path: &str,
    device: Option<u64>,
    inode: Option<u64>,
) -> Result<(), SafetyError> {
    if device.is_none() && inode.is_none() {
        return Ok(());
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Err(SafetyError::Missing(path.to_string())),
    };
    if let Some(device) = device {
        if metadata.dev() != device {
            return Err(SafetyError::Changed(path.to_string()));
        }
    }
    if let Some(inode) = inode {
        if metadata.ino() != inode {
            return Err(SafetyError::Changed(path.to_string()));
        }
    }
    Ok(())
}


/// The account's home folder from the user database.
fn account_home(uid: libc::uid_t) -> Option<std::path::PathBuf> {
    let mut record: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let read = unsafe { libc::getpwuid_r(uid, &mut record, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if read != 0 || found.is_null() || record.pw_dir.is_null() {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(record.pw_dir) }.to_string_lossy().into_owned();
    Some(std::path::PathBuf::from(text))
}

/// A usable home folder: absolute and a real folder.
fn usable_home(path: &Path) -> bool {
    path.is_absolute() && path != Path::new("/") && path.is_dir()
}

/// Checks HOME before anything reads it. An empty, relative or missing HOME
/// would make the rule roots, the Trash and the logs relative to the current
/// folder. Then the account's home from the user database is used instead and
/// put back in HOME, so every later reader agrees. None when neither is a real
/// folder: the caller must refuse to run.
pub fn ensure_home() -> Option<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|home| usable_home(home)) {
        return Some(home);
    }
    let home = account_home(unsafe { libc::getuid() }).filter(|home| usable_home(home))?;
    std::env::set_var("HOME", &home);
    Some(home)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_bad_home_is_replaced_by_the_account_home() {
        assert!(!usable_home(Path::new("")));
        assert!(!usable_home(Path::new("relative/home")));
        assert!(!usable_home(Path::new("/")));
        let account = account_home(unsafe { libc::getuid() }).unwrap();
        assert!(usable_home(&account), "{:?}", account);
    }
    use super::*;

    #[test]
    fn what_a_home_is_made_of_is_never_offered_for_removal() {
        let home = "/Users/example";
        for path in [
            "/Users/example/Downloads/big.iso",
            "/Users/example/Library/Caches/com.example/blob",
            "/Users/example/Movies/film.mov",
            "/Applications/Old.app",
            "/Volumes/Data/film.mov",
            "/Users/Shared/thing",
            "/Users/example/Library/CloudStorage/Drive/file.bin",
        ] {
            assert_eq!(removal_refusal(path, home), None, "{}", path);
        }
        for (path, reason) in [
            ("/", "the home folder itself"),
            ("/Users/example", "the home folder itself"),
            ("/Users/example/Movies", "a top-level home folder"),
            ("/Users/example/.Trash", "a top-level home folder"),
            ("/Users/example/Library", "a top-level home folder"),
            ("/Users/example/Library/Caches", "a top-level Library folder"),
            ("/Users/example/Library/CloudStorage/Drive", "a cloud provider root"),
            (
                "/Users/example/Library/Mobile Documents/com~apple~CloudDocs",
                "a cloud provider root",
            ),
            ("/Volumes/Data", "a volume root"),
            ("/Users/other/file", "outside the locations MacLean may remove"),
            ("/Users/examples/file", "outside the locations MacLean may remove"),
            ("/System/Library/x", "outside the locations MacLean may remove"),
            ("/Applications", "outside the locations MacLean may remove"),
            ("/etc/hosts", "outside the locations MacLean may remove"),
        ] {
            assert_eq!(removal_refusal(path, home), Some(reason), "{}", path);
        }
    }
    use std::path::PathBuf;

    #[test]
    fn standardized_is_lexical() {
        assert_eq!(standardized("/var/folders/../x"), "/var/x");
        assert_eq!(standardized("/tmp//a/./b/"), "/tmp/a/b");
        assert_eq!(standardized("/.."), "/");
    }

    #[test]
    fn refuses_root_and_protected_paths() {
        let home = PathBuf::from("/Users/someone");
        assert!(validate("/", &[PathBuf::from("/")], &home, false).is_err());
        assert_eq!(
            validate("/etc/hosts", &[PathBuf::from("/tmp/allowed")], &home, false),
            Err(SafetyError::OutsideAllowedRoot("/etc/hosts".to_string()))
        );
        assert_eq!(
            validate("/private", &[PathBuf::from("/private")], &home, false),
            Err(SafetyError::ForbiddenPath("/private".to_string()))
        );
        assert_eq!(
            validate("/tmp/../etc", &[PathBuf::from("/etc")], &home, false),
            Err(SafetyError::ForbiddenPath("/tmp/../etc".to_string()))
        );
    }
}
