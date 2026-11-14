use crate::duplicates::{self, DuplicateGroup, SimilarImageGroup};
use crate::file_sizer;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotosLibraryInfo {
    pub path: String,
    pub original_files: i64,
    pub bytes: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotosDuplicateReport {
    pub libraries: Vec<PhotosLibraryInfo>,
    pub exact_groups: Vec<DuplicateGroup>,
    pub similar_groups: Vec<SimilarImageGroup>,
    pub wasted_bytes: i64,
    pub similar_bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PhotosDuplicateReport {
    pub fn empty() -> PhotosDuplicateReport {
        PhotosDuplicateReport::default()
    }
}

pub fn discover_libraries(home: &Path) -> Vec<PathBuf> {
    let pictures = home.join("Pictures");
    let Ok(entries) = std::fs::read_dir(&pictures) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            !path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with("._"))
                .unwrap_or(false)
                && path
                    .extension()
                    .map(|value| value.to_string_lossy().eq_ignore_ascii_case("photoslibrary"))
                    .unwrap_or(false)
                && path.is_dir()
        })
        .collect()
}

pub fn scan(
    home: &Path,
    libraries: Option<&[PathBuf]>,
    include_similar: bool,
    max_distance: u32,
) -> PhotosDuplicateReport {
    let library_urls: Vec<PathBuf> = match libraries {
        Some(libraries) => libraries.to_vec(),
        None => discover_libraries(home),
    };
    let mut infos: Vec<PhotosLibraryInfo> = Vec::new();
    let mut exact: Vec<DuplicateGroup> = Vec::new();
    let mut similar: Vec<SimilarImageGroup> = Vec::new();
    let mut originals_directories: Vec<PathBuf> = Vec::new();

    for library in &library_urls {
        let originals = library.join("originals");
        if !originals.exists() {
            continue;
        }
        let size = file_sizer::measure(&originals);
        infos.push(PhotosLibraryInfo {
            path: library.to_string_lossy().into_owned(),
            original_files: size.files,
            bytes: size.bytes,
        });
        originals_directories.push(originals);
    }

    for originals in &originals_directories {
        exact.extend(duplicates::scan(std::slice::from_ref(originals), 1));
        if include_similar {
            similar.extend(duplicates::scan_similar_images(
                std::slice::from_ref(originals),
                max_distance,
                1,
                8000,
            ));
        }
    }

    exact.sort_by(|lhs, rhs| {
        rhs.wasted_bytes()
            .cmp(&lhs.wasted_bytes())
            .then_with(|| lhs.hash.cmp(&rhs.hash))
    });
    similar.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.paths.first().cmp(&rhs.paths.first()))
    });
    let wasted_bytes = exact.iter().map(|group| group.wasted_bytes()).sum();
    let similar_bytes = similar.iter().map(|group| group.bytes).sum();
    PhotosDuplicateReport {
        error: if originals_directories.is_empty() {
            Some("No Photos library originals were accessible.".to_string())
        } else {
            None
        },
        libraries: infos,
        exact_groups: exact,
        similar_groups: similar,
        wasted_bytes,
        similar_bytes,
    }
}
