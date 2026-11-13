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

#[cfg(test)]
mod tests {
    use super::*;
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
