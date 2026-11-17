use crate::date::Date;
use crate::monitor_protocol;
use crate::safety;
use crate::uuid;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineRecord {
    pub id: String,
    pub date: Date,
    pub original_path: String,
    pub quarantined_path: String,
    pub reason: String,
}

#[derive(Debug)]
pub enum QuarantineError {
    Missing(String),
    Forbidden(String),
    SymbolicLink(String),
    Move(String),
}

impl fmt::Display for QuarantineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuarantineError::Missing(path) => write!(formatter, "{} no longer exists", path),
            QuarantineError::Forbidden(path) => write!(formatter, "refusing to quarantine {}", path),
            QuarantineError::SymbolicLink(path) => write!(formatter, "{} is a symbolic link", path),
            QuarantineError::Move(message) => write!(formatter, "could not quarantine file: {}", message),
        }
    }
}

impl std::error::Error for QuarantineError {}

pub fn root() -> PathBuf {
    monitor_protocol::support_directory().join("Quarantine")
}

const REFERENCE_OFFSET: f64 = 978_307_200.0;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRecord {
    id: String,
    date: f64,
    original_path: String,
    quarantined_path: String,
    reason: String,
}

fn copy_recursive(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(source, destination).map(|_| ())
    }
}

pub fn quarantine(
    path: &str,
    reason: &str,
    home: &Path,
    root_override: Option<&Path>,
) -> Result<QuarantineRecord, QuarantineError> {
    let source = PathBuf::from(path);
    if !source.exists() {
        return Err(QuarantineError::Missing(path.to_string()));
    }
    let metadata = fs::symlink_metadata(&source)
        .map_err(|_| QuarantineError::Missing(path.to_string()))?;
    if metadata.file_type().is_symlink() {
        return Err(QuarantineError::SymbolicLink(path.to_string()));
    }
    safety::validate(
        path,
        &[home.to_path_buf(), PathBuf::from("/Applications")],
        home,
        false,
    )
    .map_err(|_| QuarantineError::Forbidden(path.to_string()))?;

    let id = uuid::v4();
    let container = root_override
        .map(|value| value.to_path_buf())
        .unwrap_or_else(root)
        .join(&id);
    let outcome = (|| -> Result<QuarantineRecord, QuarantineError> {
        fs::create_dir_all(&container).map_err(|error| QuarantineError::Move(error.to_string()))?;
        let _ = fs::set_permissions(&container, fs::Permissions::from_mode(0o700));

        let name = source
            .file_name()
            .map(|value| value.to_os_string())
            .unwrap_or_else(|| "item".into());
        let destination = container.join(name);
        if fs::rename(&source, &destination).is_err() {
            copy_recursive(&source, &destination)
                .map_err(|error| QuarantineError::Move(error.to_string()))?;
            if metadata.is_dir() {
                fs::remove_dir_all(&source)
            } else {
                fs::remove_file(&source)
            }
            .map_err(|error| QuarantineError::Move(error.to_string()))?;
        }

        let record = QuarantineRecord {
            id: id.clone(),
            date: Date::now(),
            original_path: safety::resolve(path),
            quarantined_path: destination.to_string_lossy().into_owned(),
            reason: reason.to_string(),
        };
        let stored = StoredRecord {
            id: record.id.clone(),
            date: record.date.secs as f64 + record.date.nanos as f64 / 1_000_000_000.0
                - REFERENCE_OFFSET,
            original_path: record.original_path.clone(),
            quarantined_path: record.quarantined_path.clone(),
            reason: record.reason.clone(),
        };
        let data =
            serde_json::to_vec(&stored).map_err(|error| QuarantineError::Move(error.to_string()))?;
        let metadata_url = container.join("metadata.json");
        let temporary = container.join(".metadata.json.tmp");
        fs::write(&temporary, &data).map_err(|error| QuarantineError::Move(error.to_string()))?;
        fs::rename(&temporary, &metadata_url)
            .map_err(|error| QuarantineError::Move(error.to_string()))?;
        let _ = fs::set_permissions(&metadata_url, fs::Permissions::from_mode(0o600));
        Ok(record)
    })();
    outcome
}

/// A quarantined item and what is on disk for it now.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineEntry {
    pub record: QuarantineRecord,
    pub bytes: i64,
    /// The quarantined copy is still there.
    pub present: bool,
    /// Something is at the original location again.
    pub original_occupied: bool,
}

pub fn entries(root_override: Option<&Path>) -> Vec<QuarantineEntry> {
    records(root_override)
        .into_iter()
        .map(|record| {
            let quarantined = Path::new(&record.quarantined_path);
            let present = fs::symlink_metadata(quarantined).is_ok();
            QuarantineEntry {
                bytes: if present {
                    crate::file_sizer::measure(quarantined).bytes
                } else {
                    0
                },
                present,
                original_occupied: fs::symlink_metadata(&record.original_path).is_ok(),
                record,
            }
        })
        .collect()
}

/// The folder that holds one quarantined item, if the record really is one
/// of this quarantine's: its folder sits directly in the quarantine and is
/// named after the record.
fn container_of(record: &QuarantineRecord, root: &Path) -> Option<PathBuf> {
    let quarantined = PathBuf::from(safety::standardized(&record.quarantined_path));
    let container = quarantined.parent()?.to_path_buf();
    let inside = container.parent()? == Path::new(&safety::standardized(&root.to_string_lossy()));
    let named = container
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&record.id));
    (inside && named).then_some(container)
}

fn record_with(id: &str, root: &Path) -> Option<QuarantineRecord> {
    records(Some(root))
        .into_iter()
        .find(|record| record.id.eq_ignore_ascii_case(id))
}

/// Puts a quarantined item back where it was taken from.
pub fn restore(
    id: &str,
    home: &Path,
    root_override: Option<&Path>,
) -> Result<QuarantineRecord, String> {
    let root = root_override.map(Path::to_path_buf).unwrap_or_else(root);
    let Some(record) = record_with(id, &root) else {
        return Err("no such quarantined item".to_string());
    };
    let Some(container) = container_of(&record, &root) else {
        return Err("record is outside the quarantine folder".to_string());
    };
    let quarantined = PathBuf::from(&record.quarantined_path);
    if fs::symlink_metadata(&quarantined).is_err() {
        return Err("quarantined file is missing".to_string());
    }
    let original = PathBuf::from(&record.original_path);
    if fs::symlink_metadata(&original).is_ok() {
        return Err("a file already exists at the original location".to_string());
    }
    let allowed = [
        format!("{}/", safety::resolve(&home.to_string_lossy())),
        format!("{}/", home.to_string_lossy()),
        "/Applications/".to_string(),
    ];
    if !allowed
        .iter()
        .any(|prefix| record.original_path.starts_with(prefix.as_str()))
    {
        return Err("original location is outside home and /Applications".to_string());
    }
    if let Some(parent) = original.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if fs::rename(&quarantined, &original).is_err() {
        // Another volume: copy, and the quarantined copy goes with its folder.
        copy_recursive(&quarantined, &original).map_err(|error| error.to_string())?;
    }
    let _ = fs::remove_dir_all(&container);
    Ok(record)
}

/// Deletes a quarantined item for good. Returns the bytes it held.
pub fn delete(id: &str, root_override: Option<&Path>) -> Result<i64, String> {
    let root = root_override.map(Path::to_path_buf).unwrap_or_else(root);
    let Some(record) = record_with(id, &root) else {
        return Err("no such quarantined item".to_string());
    };
    let Some(container) = container_of(&record, &root) else {
        return Err("outside the quarantine folder".to_string());
    };
    let bytes = crate::file_sizer::measure(Path::new(&record.quarantined_path)).bytes;
    fs::remove_dir_all(&container).map_err(|error| error.to_string())?;
    Ok(bytes)
}

pub fn records(root_override: Option<&Path>) -> Vec<QuarantineRecord> {
    let directory = root_override
        .map(|value| value.to_path_buf())
        .unwrap_or_else(root);
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut out: Vec<QuarantineRecord> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path().join("metadata.json");
        let Ok(data) = fs::read(&path) else {
            continue;
        };
        let Ok(stored) = serde_json::from_slice::<StoredRecord>(&data) else {
            continue;
        };
        let seconds = stored.date + REFERENCE_OFFSET;
        let secs = seconds.floor();
        let nanos = ((seconds - secs) * 1_000_000_000.0).round() as u32;
        out.push(QuarantineRecord {
            id: stored.id,
            date: Date {
                secs: secs as i64,
                nanos: nanos.min(999_999_999),
            },
            original_path: stored.original_path,
            quarantined_path: stored.quarantined_path,
            reason: stored.reason,
        });
    }
    out.sort_by(|lhs, rhs| {
        rhs.date
            .cmp(&lhs.date)
            .then_with(|| lhs.id.cmp(&rhs.id))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarantined_file_is_put_back_or_deleted_and_nothing_else_is_touched() {
        let base = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(base.path()).unwrap().join("home");
        let store = fs::canonicalize(base.path()).unwrap().join("quarantine");
        fs::create_dir_all(home.join("Downloads")).unwrap();
        fs::write(home.join("Downloads/bad.bin"), vec![7u8; 3000]).unwrap();
        fs::write(home.join("Downloads/worse.bin"), vec![7u8; 2000]).unwrap();
        let bad = home.join("Downloads/bad.bin").to_string_lossy().into_owned();
        let worse = home.join("Downloads/worse.bin").to_string_lossy().into_owned();

        let first = quarantine(&bad, "test", &home, Some(&store)).unwrap();
        let second = quarantine(&worse, "test", &home, Some(&store)).unwrap();
        let listed = entries(Some(&store));
        assert_eq!(listed.len(), 2);
        assert!(listed
            .iter()
            .all(|entry| entry.present && !entry.original_occupied && entry.bytes >= 2000));

        // Something took the original place: the item stays quarantined.
        fs::write(&bad, b"new").unwrap();
        assert_eq!(
            restore(&first.id, &home, Some(&store)).unwrap_err(),
            "a file already exists at the original location"
        );
        fs::remove_file(&bad).unwrap();
        restore(&first.id.to_lowercase(), &home, Some(&store)).unwrap();
        assert_eq!(fs::read(&bad).unwrap().len(), 3000);
        assert_eq!(entries(Some(&store)).len(), 1);

        assert!(delete(&second.id, Some(&store)).unwrap() >= 2000);
        assert!(entries(Some(&store)).is_empty());
        assert!(!Path::new(&worse).exists());
        assert!(delete(&second.id, Some(&store)).is_err());
        assert!(restore("no-such-id", &home, Some(&store)).is_err());
        assert!(store.exists());
    }

    #[test]
    fn a_record_that_points_outside_the_quarantine_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(base.path()).unwrap();
        let store = root.join("quarantine");
        let victim = root.join("victim/file.bin");
        fs::create_dir_all(victim.parent().unwrap()).unwrap();
        fs::write(&victim, b"keep me").unwrap();
        // A forged record: its folder is in the quarantine, its file is not.
        let id = "11111111-2222-3333-4444-555555555555";
        fs::create_dir_all(store.join(id)).unwrap();
        let forged = format!(
            r#"{{"id":"{}","date":0,"originalPath":"{}/home/x","quarantinedPath":"{}","reason":"forged"}}"#,
            id,
            root.display(),
            victim.display()
        );
        fs::write(store.join(id).join("metadata.json"), forged).unwrap();
        assert_eq!(
            delete(id, Some(&store)).unwrap_err(),
            "outside the quarantine folder"
        );
        assert!(restore(id, &root.join("home"), Some(&store)).is_err());
        assert!(victim.exists());
    }
}
