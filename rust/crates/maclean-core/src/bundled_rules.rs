use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const RULE_DIR: &str = "rules/signature-base-macos";

/// Resource directories searched for the bundled YARA binaries and rules.
///
/// `MACLEAN_RESOURCES` points at a `Resources` directory during development.
/// Otherwise the search mirrors the packaged layouts: next to the executable,
/// `../Resources` (a `.app` bundle's Contents/Resources), the SwiftPM
/// `maclean_MacLeanCore.bundle` forms inside those directories, and last the
/// source tree a development build sits in.
pub fn resource_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(value) = env::var("MACLEAN_RESOURCES") {
        if !value.is_empty() {
            roots.push(PathBuf::from(value));
        }
    }
    if let Ok(executable) = env::current_exe() {
        let directory = executable
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        roots.push(directory.clone());
        roots.push(directory.join("../Resources"));
        roots.push(directory.join("../../Resources"));
        // A build in the source tree (rust/target/<profile>/): the tree's own
        // resources.
        roots.push(directory.join("../../../Sources/MacLeanCore/Resources"));
    }
    roots
}

fn rule_directories(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    for root in roots {
        directories.push(root.join(RULE_DIR));
        directories.push(root.join("Resources").join(RULE_DIR));
        directories.push(
            root.join("maclean_MacLeanCore.bundle")
                .join("Resources")
                .join(RULE_DIR),
        );
        directories.push(
            root.join("maclean_MacLeanCore.bundle")
                .join("Contents")
                .join("Resources")
                .join(RULE_DIR),
        );
        directories.push(root.join("maclean_MacLeanCore.bundle").join(RULE_DIR));
    }
    directories
}

fn binary_paths(roots: &[PathBuf], name: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in roots {
        paths.push(root.join("bin").join(name));
        paths.push(root.join(name));
        paths.push(root.join("Resources").join("bin").join(name));
        paths.push(root.join("Resources").join(name));
        paths.push(
            root.join("maclean_MacLeanCore.bundle")
                .join("Resources")
                .join("bin")
                .join(name),
        );
        paths.push(
            root.join("maclean_MacLeanCore.bundle")
                .join("Contents")
                .join("Resources")
                .join("bin")
                .join(name),
        );
        paths.push(
            root.join("maclean_MacLeanCore.bundle")
                .join("bin")
                .join(name),
        );
    }
    for directory in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        paths.push(Path::new(directory).join(name));
    }
    paths
}

fn executable_at(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    if metadata.permissions().mode() & 0o111 != 0 {
        return Some(path.to_string_lossy().into_owned());
    }
    let mut permissions = metadata.permissions();
    permissions.set_mode(0o755);
    let _ = fs::set_permissions(path, permissions);
    let metadata = fs::metadata(path).ok()?;
    if metadata.permissions().mode() & 0o111 != 0 {
        Some(path.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Finds an executable by name using the same search order as `YaraEngine`.
pub fn binary(named: &str) -> Option<String> {
    binary_in_roots(named, &resource_roots())
}

pub fn binary_in_roots(named: &str, roots: &[PathBuf]) -> Option<String> {
    for candidate in binary_paths(roots, named) {
        if let Some(found) = executable_at(&candidate) {
            return Some(found);
        }
    }
    None
}

/// Rule files accepted by `YaraScanner::rule_files` for a single path.
pub fn rule_file_extension(path: &Path) -> Option<String> {
    path.extension()
        .map(|value| value.to_string_lossy().to_lowercase())
}

/// The bundled signature-base directory, or `None` when it is absent.
pub fn rules_directory() -> Option<PathBuf> {
    rules_directory_in_roots(&resource_roots())
}

pub fn rules_directory_in_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    for directory in rule_directories(roots) {
        if !directory.is_dir() {
            continue;
        }
        if !crate::yara::rule_files(&directory).is_empty() {
            return Some(directory);
        }
    }
    None
}

pub fn rule_count() -> usize {
    rules_directory()
        .map(|directory| crate::yara::rule_files(&directory).len())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository_resources() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Sources/MacLeanCore/Resources")
    }

    #[test]
    fn locates_bundled_binaries() {
        let roots = vec![repository_resources()];
        assert!(binary_in_roots("yara", &roots).is_some());
        assert!(binary_in_roots("maclean-yara", &roots).is_some());
    }

    #[test]
    fn locates_bundled_rules() {
        let roots = vec![repository_resources()];
        let directory = rules_directory_in_roots(&roots).expect("bundled rules");
        let files = crate::yara::rule_files(&directory);
        assert!(files.len() >= 20);
        assert!(files
            .iter()
            .any(|file| file.file_name().and_then(|name| name.to_str()) == Some("gen_osx_evilosx.yar")));
        assert!(directory.join("LICENSE").exists());
    }
}
