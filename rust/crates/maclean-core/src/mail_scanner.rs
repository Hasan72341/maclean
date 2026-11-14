use crate::artifact::{Artifact, ArtifactBuilder};
use crate::fastwalk;
use crate::models::Risk;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn account_name(path: &Path, mail_root: &Path) -> String {
    let components: Vec<String> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    if let Some(index) = components
        .iter()
        .position(|component| component.starts_with('V') && component.chars().count() <= 3)
    {
        if index + 1 < components.len() {
            let next = &components[index + 1];
            if !next.is_empty() {
                return next.clone();
            }
        }
    }
    mail_root
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn find_attachments(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = fastwalk::read_dir(root);
    for entry in &entries {
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = root.join(&entry.name);
        if entry.is_dir {
            if entry.name == "Attachments" && path.to_string_lossy().contains("MailData") {
                out.push(path);
                continue;
            }
            find_attachments(&path, out);
        }
    }
}

pub fn scan(home: &Path) -> Vec<Artifact> {
    let mut artifacts: Vec<Artifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mail_roots = [
        home.join("Library/Mail"),
        home.join("Library/Containers/com.apple.mail/Data/Library/Mail"),
    ];

    let mut add = |path: &Path, root: &Path, group: &str, detail: &str| {
        let path_text = path.to_string_lossy().into_owned();
        if !seen.insert(path_text.clone()) {
            return;
        }
        if let Some(artifact) = ArtifactBuilder::make(
            &path_text,
            &root.to_string_lossy(),
            group,
            detail,
            Risk::Caution,
            false,
        ) {
            artifacts.push(artifact);
        }
    };

    for mail_root in mail_roots {
        if !mail_root.exists() {
            continue;
        }
        let mut attachments: Vec<PathBuf> = Vec::new();
        find_attachments(&mail_root, &mut attachments);
        for directory in attachments {
            let account = account_name(&directory, &mail_root);
            if let Ok(entries) = std::fs::read_dir(&directory) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("._") {
                        continue;
                    }
                    add(
                        &entry.path(),
                        &directory,
                        "Mail attachments",
                        &account,
                    );
                }
            }
        }
    }

    let downloads = home.join("Library/Containers/com.apple.mail/Data/Library/Mail Downloads");
    if let Ok(entries) = std::fs::read_dir(&downloads) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("._") {
                continue;
            }
            add(&entry.path(), &downloads, "Mail downloads", "Mail");
        }
    }

    artifacts.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    artifacts
}
