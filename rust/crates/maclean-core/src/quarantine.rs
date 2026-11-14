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
