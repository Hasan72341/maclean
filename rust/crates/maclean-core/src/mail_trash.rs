use crate::fastwalk;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailTrashMailbox {
    pub path: String,
    pub account: String,
    pub mailbox: String,
    pub message_count: i64,
    pub bytes: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailTrashReport {
    pub mailboxes: Vec<MailTrashMailbox>,
    pub total_bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl MailTrashReport {
    pub fn empty() -> MailTrashReport {
        MailTrashReport::default()
    }
}

fn account_name(mailbox: &Path) -> String {
    let components: Vec<String> = mailbox
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    for (index, component) in components.iter().enumerate() {
        let mut chars = component.chars();
        if chars.next() == Some('V') && chars.all(|ch| ch.is_ascii_digit()) {
            if index + 1 < components.len() {
                return components[index + 1].clone();
            }
            return "Mail".to_string();
        }
    }
    "Mail".to_string()
}

fn message_stats(mailbox: &Path) -> (i64, i64) {
    let mut count = 0i64;
    let mut bytes = 0i64;
    let mut stack: Vec<PathBuf> = vec![mailbox.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in fastwalk::read_dir(&directory) {
            if entry.is_symlink || entry.name.starts_with('.') {
                continue;
            }
            let path = directory.join(&entry.name);
            if entry.is_dir {
                stack.push(path);
                continue;
            }
            if path
                .extension()
                .map(|value| value.to_string_lossy().eq_ignore_ascii_case("emlx"))
                .unwrap_or(false)
            {
                count += 1;
                bytes += entry.logical_size;
            }
        }
    }
    (count, bytes)
}

fn collect_mailboxes(
    directory: &Path,
    include_junk: bool,
    out: &mut Vec<MailTrashMailbox>,
) {
    for entry in fastwalk::read_dir(directory) {
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = directory.join(&entry.name);
        if !entry.is_dir {
            continue;
        }
        let is_mbox = path
            .extension()
            .map(|value| value.to_string_lossy().eq_ignore_ascii_case("mbox"))
            .unwrap_or(false);
        if is_mbox {
            let name = path
                .file_stem()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let lower = name.to_lowercase();
            let is_trash = lower.contains("deleted messages") || lower.contains("trash");
            let is_junk = include_junk && lower.contains("junk");
            if is_trash || is_junk {
                let (count, bytes) = message_stats(&path);
                out.push(MailTrashMailbox {
                    path: path.to_string_lossy().into_owned(),
                    account: account_name(&path),
                    mailbox: name,
                    message_count: count,
                    bytes,
                });
                continue;
            }
        }
        collect_mailboxes(&path, include_junk, out);
    }
}

pub fn scan(home: &Path, include_junk: bool) -> MailTrashReport {
    let roots = [
        home.join("Library/Mail"),
        home.join("Library/Containers/com.apple.mail/Data/Library/Mail"),
    ];
    let mut mailboxes: Vec<MailTrashMailbox> = Vec::new();
    for root in roots {
        if !root.exists() {
            continue;
        }
        collect_mailboxes(&root, include_junk, &mut mailboxes);
    }
    mailboxes.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    let total_bytes = mailboxes.iter().map(|mailbox| mailbox.bytes).sum();
    MailTrashReport {
        mailboxes,
        total_bytes,
        error: None,
    }
}
