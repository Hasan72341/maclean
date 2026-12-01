use crate::deep_cleaner::DeepCleanFailure;
use crate::monitor_protocol;
use crate::process_runner;
use crate::protected_stores::ProtectedStoreReport;
use crate::safety;
use crate::uuid;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UniversalThinResult {
    pub planned: Vec<String>,
    pub thinned: Vec<String>,
    pub failed: Vec<DeepCleanFailure>,
    /// Binaries of apps that cannot run re-signed: left alone on purpose,
    /// not a failure.
    #[serde(default)]
    pub skipped: Vec<DeepCleanFailure>,
    pub backups: Vec<String>,
}

pub fn default_backup_root() -> PathBuf {
    monitor_protocol::support_directory().join("UniversalBackups")
}

fn is_symbolic_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(true)
}

/// Stage a complete replacement next to the binary, then swap it in atomically.
/// A failed copy must never truncate or unlink the existing binary.
fn replace_binary(source: &Path, binary: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let parent = binary.parent().ok_or_else(|| "binary has no parent folder".to_string())?;
    let staged = parent.join(format!(".maclean-{}", uuid::v4()));
    let result = (|| -> Result<(), String> {
        let mut input = fs::File::open(source).map_err(|error| error.to_string())?;
        let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&staged)
            .map_err(|error| error.to_string())?;
        std::io::copy(&mut input, &mut output).map_err(|error| error.to_string())?;
        output.set_permissions(fs::Permissions::from_mode(mode)).map_err(|error| error.to_string())?;
        fs::rename(&staged, binary).map_err(|error| error.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

pub fn thin(
    report: &ProtectedStoreReport,
    architecture: &str,
    apply: bool,
    resign: bool,
    backup_root: &Path,
) -> UniversalThinResult {
    let mut result = UniversalThinResult::default();
    // Thinning rewrites the binary and breaks the developer's signature,
    // so apps that cannot run re-signed are refused, whatever the caller
    // asked for. One check per app, however many binaries it has.
    let mut blockers: std::collections::HashMap<String, Option<&'static str>> = std::collections::HashMap::new();
    for item in &report.universal_binaries {
        if item.archs.len() <= 1 || !item.archs.iter().any(|arch| arch == architecture) {
            continue;
        }
        let path = safety::resolve(&item.path);
        let Some(content_index) = path.find("/Contents/") else {
            result.failed.push(DeepCleanFailure {
                path: item.path.clone(),
                reason: "not inside an app bundle".to_string(),
            });
            continue;
        };
        let app_path = &path[..content_index];
        let blocker = *blockers
            .entry(app_path.to_string())
            .or_insert_with(|| crate::translations::resign_blocker(Path::new(app_path)));
        if let Some(reason) = blocker {
            result.skipped.push(DeepCleanFailure {
                path: item.path.clone(),
                reason: reason.to_string(),
            });
            continue;
        }
        let binary = Path::new(&path);
        if is_symbolic_link(binary) {
            result.failed.push(DeepCleanFailure {
                path: item.path.clone(),
                reason: "not a regular writable binary".to_string(),
            });
            continue;
        }
        let Ok(metadata) = fs::metadata(binary) else {
            result.failed.push(DeepCleanFailure {
                path: item.path.clone(),
                reason: "not a regular writable binary".to_string(),
            });
            continue;
        };
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();

        result.planned.push(path.clone());
        if !apply {
            continue;
        }

        let container = backup_root.join(uuid::v4());
        let file_name = binary
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let backup = container.join(&file_name);
        let thin = container.join(format!("thin-{}", file_name));

        let mut replaced = false;
        let outcome = (|| -> Result<(), String> {
            fs::create_dir_all(&container).map_err(|error| error.to_string())?;
            let _ = fs::set_permissions(&container, fs::Permissions::from_mode(0o700));
            fs::copy(binary, &backup).map_err(|error| error.to_string())?;
            result.backups.push(backup.to_string_lossy().into_owned());

            let lipo = process_runner::run(
                "/usr/bin/lipo",
                &[
                    "-thin".to_string(),
                    architecture.to_string(),
                    path.clone(),
                    "-output".to_string(),
                    thin.to_string_lossy().into_owned(),
                ],
                Duration::from_secs(60),
            );
            if lipo.status != 0 {
                return Err(format!("lipo failed: {}", lipo.stderr));
            }
            replace_binary(&thin, binary, mode)?;
            replaced = true;

            if resign {
                let codesign = process_runner::run(
                    "/usr/bin/codesign",
                    &[
                        "--force".to_string(),
                        "--deep".to_string(),
                        "--sign".to_string(),
                        "-".to_string(),
                        app_path.to_string(),
                    ],
                    Duration::from_secs(120),
                );
                if codesign.status != 0 {
                    return Err(format!("codesign failed: {}", codesign.stderr));
                }
            }
            result.thinned.push(path.clone());
            let _ = fs::remove_file(&thin);
            Ok(())
        })();

        if let Err(mut reason) = outcome {
            if replaced {
                if let Err(restore_error) = replace_binary(&backup, binary, mode) {
                    reason = format!("{}; could not restore the original: {}. Backup kept at {}", reason, restore_error, backup.display());
                }
            }
            result.failed.push(DeepCleanFailure {
                path: path.clone(),
                reason,
            });
        }
    }
    result
}
