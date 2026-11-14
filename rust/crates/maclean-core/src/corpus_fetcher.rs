use crate::date::Date;
use crate::rules::expand_tilde;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAX_BYTES: i64 = 64 * 1024 * 1024;
pub const CACHE_LIFETIME: i64 = 24 * 60 * 60;

#[derive(Debug)]
pub enum CorpusFetchError {
    InvalidUrl,
    TimedOut,
    Network(String),
    Http(u16),
    TooLarge(i64),
    InvalidDatabase,
    Write(String),
}

impl fmt::Display for CorpusFetchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CorpusFetchError::InvalidUrl => write!(formatter, "invalid corpus URL"),
            CorpusFetchError::TimedOut => write!(formatter, "corpus download timed out"),
            CorpusFetchError::Network(message) => {
                write!(formatter, "corpus download failed: {}", message)
            }
            CorpusFetchError::Http(status) => {
                write!(formatter, "corpus server returned HTTP {}", status)
            }
            CorpusFetchError::TooLarge(size) => {
                write!(formatter, "corpus is too large ({} bytes)", size)
            }
            CorpusFetchError::InvalidDatabase => {
                write!(formatter, "downloaded file is not a SQLite database")
            }
            CorpusFetchError::Write(message) => {
                write!(formatter, "could not cache corpus: {}", message)
            }
        }
    }
}

impl std::error::Error for CorpusFetchError {}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheMetadata {
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(rename = "lastModified", skip_serializing_if = "Option::is_none")]
    last_modified: Option<String>,
    #[serde(rename = "downloadedAt")]
    downloaded_at: String,
    size: i64,
    sha256: String,
}

struct FetchResponse {
    status: u16,
    etag: Option<String>,
    last_modified: Option<String>,
    content_length: Option<i64>,
    data: Vec<u8>,
}

pub fn is_remote(source: &str) -> bool {
    let lower = source.to_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

pub fn cache_location(source: &str, cache_directory: Option<&Path>) -> Option<PathBuf> {
    if !is_remote(source) {
        return None;
    }
    let directory = cache_directory
        .map(Path::to_path_buf)
        .unwrap_or_else(default_cache_directory);
    Some(directory.join(format!("{}.sqlite", sha256_hex(source.as_bytes()))))
}

pub fn resolve(
    source: &str,
    cache_directory: Option<&Path>,
    refresh: bool,
) -> Result<PathBuf, CorpusFetchError> {
    if !is_remote(source) {
        return Ok(PathBuf::from(expand_tilde(source)));
    }
    if source.len() <= "https://".len() {
        return Err(CorpusFetchError::InvalidUrl);
    }

    let directory = cache_directory
        .map(Path::to_path_buf)
        .unwrap_or_else(default_cache_directory);
    let key = sha256_hex(source.as_bytes());
    let target = directory.join(format!("{}.sqlite", key));
    let metadata_path = directory.join(format!("{}.json", key));
    let metadata = read_metadata(&metadata_path);

    if !refresh {
        if let Some(metadata) = &metadata {
            if target.exists() {
                let age = Date::now().secs
                    - Date::parse_iso8601(&metadata.downloaded_at)
                        .map(|date| date.secs)
                        .unwrap_or(0);
                if age < CACHE_LIFETIME {
                    return Ok(target);
                }
            }
        }
    }

    let mut request = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(120))
        .build()
        .get(source)
        .set("User-Agent", "maclean/1.0")
        .set(
            "Accept",
            "application/x-sqlite3, application/octet-stream",
        );
    if target.exists() {
        if let Some(metadata) = &metadata {
            if let Some(etag) = &metadata.etag {
                request = request.set("If-None-Match", etag);
            }
            if let Some(last_modified) = &metadata.last_modified {
                request = request.set("If-Modified-Since", last_modified);
            }
        }
    }

    let outcome = (|| -> Result<PathBuf, CorpusFetchError> {
        let result = download(request)?;

        if result.status == 304 && target.exists() {
            let etag = result
                .etag
                .clone()
                .or_else(|| metadata.as_ref().and_then(|value| value.etag.clone()));
            let last_modified = result.last_modified.clone().or_else(|| {
                metadata
                    .as_ref()
                    .and_then(|value| value.last_modified.clone())
            });
            write_metadata(
                CacheMetadata {
                    url: source.to_string(),
                    etag,
                    last_modified,
                    downloaded_at: Date::now().iso8601(),
                    size: metadata.as_ref().map(|value| value.size).unwrap_or(0),
                    sha256: metadata
                        .as_ref()
                        .map(|value| value.sha256.clone())
                        .unwrap_or_default(),
                },
                &metadata_path,
            );
            return Ok(target.clone());
        }

        if result.status != 200 {
            return Err(CorpusFetchError::Http(result.status));
        }

        if let Some(length) = result.content_length {
            if length > MAX_BYTES {
                return Err(CorpusFetchError::TooLarge(length));
            }
        }
        if result.data.len() as i64 > MAX_BYTES {
            return Err(CorpusFetchError::TooLarge(result.data.len() as i64));
        }
        if !result.data.starts_with(b"SQLite format 3\0") {
            return Err(CorpusFetchError::InvalidDatabase);
        }

        ensure_directory(&directory)?;
        let temporary = directory.join(format!("{}.{}.tmp", key, crate::uuid::v4()));
        if let Err(error) = fs::write(&temporary, &result.data) {
            let _ = fs::remove_file(&temporary);
            return Err(CorpusFetchError::Write(error.to_string()));
        }
        let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
        if let Err(error) = fs::rename(&temporary, &target) {
            let _ = fs::remove_file(&temporary);
            return Err(CorpusFetchError::Write(error.to_string()));
        }

        write_metadata(
            CacheMetadata {
                url: source.to_string(),
                etag: result.etag,
                last_modified: result.last_modified,
                downloaded_at: Date::now().iso8601(),
                size: result.data.len() as i64,
                sha256: sha256_hex(&result.data),
            },
            &metadata_path,
        );
        Ok(target.clone())
    })();

    match outcome {
        Ok(path) => Ok(path),
        Err(error) => {
            if !refresh && target.exists() {
                Ok(target)
            } else {
                Err(error)
            }
        }
    }
}

fn download(request: ureq::Request) -> Result<FetchResponse, CorpusFetchError> {
    match request.call() {
        Ok(response) => {
            let status = response.status();
            let etag = response.header("ETag").map(str::to_string);
            let last_modified = response.header("Last-Modified").map(str::to_string);
            let content_length = response
                .header("Content-Length")
                .and_then(|value| value.parse::<i64>().ok());
            let mut data = Vec::new();
            response
                .into_reader()
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut data)
                .map_err(|error| CorpusFetchError::Network(error.to_string()))?;
            Ok(FetchResponse {
                status,
                etag,
                last_modified,
                content_length,
                data,
            })
        }
        Err(ureq::Error::Status(status, response)) => {
            let etag = response.header("ETag").map(str::to_string);
            let last_modified = response.header("Last-Modified").map(str::to_string);
            let content_length = response
                .header("Content-Length")
                .and_then(|value| value.parse::<i64>().ok());
            let mut data = Vec::new();
            let _ = response
                .into_reader()
                .take(64 * 1024)
                .read_to_end(&mut data);
            Ok(FetchResponse {
                status,
                etag,
                last_modified,
                content_length,
                data,
            })
        }
        Err(ureq::Error::Transport(error)) => {
            let message = error.to_string();
            if message.to_lowercase().contains("timed out")
                || message.to_lowercase().contains("timeout")
            {
                Err(CorpusFetchError::TimedOut)
            } else {
                Err(CorpusFetchError::Network(message))
            }
        }
    }
}

fn default_cache_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Caches/maclean/corpus")
}

fn ensure_directory(directory: &Path) -> Result<(), CorpusFetchError> {
    fs::create_dir_all(directory)
        .map_err(|error| CorpusFetchError::Write(error.to_string()))?;
    let _ = fs::set_permissions(directory, fs::Permissions::from_mode(0o700));
    Ok(())
}

fn read_metadata(path: &Path) -> Option<CacheMetadata> {
    let data = fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

fn write_metadata(metadata: CacheMetadata, path: &Path) {
    let Ok(data) = serde_json::to_vec(&metadata) else {
        return;
    };
    if fs::write(path, data).is_ok() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{:02x}", byte));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_remote_sources() {
        assert!(is_remote("https://corpus.nyora.xyz/panther_corpus.sqlite"));
        assert!(is_remote("http://localhost:8080/corpus.sqlite"));
        assert!(!is_remote("/Users/example/corpus.sqlite"));
        assert!(!is_remote("~/corpus.sqlite"));
    }

    #[test]
    fn cache_location_is_stable_and_remote_only() {
        let directory = PathBuf::from("/tmp/maclean-cache-test");
        let first = cache_location(
            "https://corpus.nyora.xyz/panther_corpus.sqlite",
            Some(&directory),
        );
        let second = cache_location(
            "https://corpus.nyora.xyz/panther_corpus.sqlite",
            Some(&directory),
        );
        assert_eq!(first, second);
        assert_eq!(
            first.as_ref().and_then(|path| path.extension()),
            Some(std::ffi::OsStr::new("sqlite"))
        );
        assert_eq!(
            cache_location("/tmp/local.sqlite", Some(&directory)),
            None
        );
    }

    #[test]
    fn local_path_passes_through() {
        let resolved = resolve("/tmp/example-corpus.sqlite", None, false).unwrap();
        assert_eq!(resolved, PathBuf::from("/tmp/example-corpus.sqlite"));
    }
}
