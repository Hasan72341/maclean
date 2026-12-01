use crate::process_runner;
use crate::process_runner::ProcessResult;
use crate::rule_book::RuleBook;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// A retry with administrator rights may succeed.
    Elevate,
    /// MacLean refuses this path on purpose; the reason says why.
    Refused(String),
    /// Already gone (removed by something else).
    Gone,
    /// Not a file path (a process, a service name…).
    NotAPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemResult {
    pub path: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub results: Vec<ItemResult>,
    pub cancelled: bool,
    pub error: Option<String>,
}

impl Outcome {
    pub fn removed(&self) -> Vec<&str> {
        self.results
            .iter()
            .filter(|result| result.ok)
            .map(|result| result.path.as_str())
            .collect()
    }

    pub fn failed(&self) -> Vec<&ItemResult> {
        self.results.iter().filter(|result| !result.ok).collect()
    }
}

/// System locations root may never touch from MacLean (SIP-protected or vital).
const SYSTEM_DENIED: [&str; 11] = [
    "/System",
    "/bin",
    "/sbin",
    "/usr",
    "/private/var/db",
    "/private/etc",
    "/etc",
    "/dev",
    "/cores",
    "/Volumes",
    "/private/var/vm",
];

/// …except these subtrees.
const SYSTEM_ALLOWED: [&str; 3] = [
    "/usr/local",
    "/private/var/db/receipts",
    "/private/var/folders",
];

/// Folders that must never be removed themselves (their contents may be).
const KEEP_FOLDERS: [&str; 21] = [
    "/",
    "/Applications",
    "/Library",
    "/Users",
    "/private",
    "/private/var",
    "/private/tmp",
    "/tmp",
    "/var",
    "/Library/Application Support",
    "/Library/Caches",
    "/Library/Preferences",
    "/Library/Logs",
    "/Library/LaunchAgents",
    "/Library/LaunchDaemons",
    "/Library/PrivilegedHelperTools",
    "/Library/Extensions",
    "/usr/local",
    "/usr/local/bin",
    "/usr/local/lib",
    "/private/var/folders",
];

/// Reasons that mean MacLean's own safety rules refused the item.
const POLICY_MARKERS: [&str; 13] = [
    "refused:",
    "refusing",
    "outside the locations",
    "not a known",
    "quit it first",
    "outside the quarantine",
    "is running",
    // Left on purpose while in use, or not reached after a stop: root
    // would remove it just the same, so it is not offered.
    "left for a later clean",
    crate::interrupt::NOT_REACHED,
    "could not be stopped, so it was kept",
    // A container macOS protects is not released to root either.
    "kept by macos",
    "the version in use or one of the newest",
    "no longer meets its rule's condition",
];

/// Where a path really is: its folder with every symlink resolved, then its
/// own name. Judging the text alone would let a symlinked parent, or a path
/// typed in another case, lead root somewhere the checks never looked.
fn real_location(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    let parent = fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?).to_string_lossy().into_owned())
}

/// Whether the person running MacLean can change this folder: rename what is
/// in it, or put something else in its place. Root never deletes below such a
/// folder, because what the path names could be swapped between the check and
/// the deletion.
fn changeable_by(folder: &str, uid: u32) -> bool {
    let Ok(metadata) = fs::metadata(folder) else { return true };
    let mode = metadata.mode();
    let sticky = mode & libc::S_ISVTX as u32 != 0;
    (metadata.uid() == uid && mode & 0o200 != 0)
        || (mode & 0o002 != 0 && !sticky)
        || (mode & 0o020 != 0 && in_group(uid, metadata.gid()))
}

/// Whether a user belongs to a group, from the account database.
fn in_group(uid: u32, gid: u32) -> bool {
    let mut record: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let read = unsafe { libc::getpwuid_r(uid, &mut record, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if read != 0 || found.is_null() {
        return false;
    }
    if record.pw_gid == gid {
        return true;
    }
    let mut groups = vec![0 as libc::c_int; 256];
    let mut count = groups.len() as libc::c_int;
    unsafe { libc::getgrouplist(record.pw_name, record.pw_gid as libc::c_int, groups.as_mut_ptr(), &mut count) };
    groups.iter().take(count.max(0) as usize).any(|group| *group as u32 == gid)
}

/// Whether root may retry removing `path`. `home` is the invoking user's home;
/// `permanent` says the retry would delete rather than move to the Trash.
pub fn verdict(path: &str, reason: &str, home: &str, permanent: bool) -> Verdict {
    if !path.starts_with('/') {
        return Verdict::NotAPath;
    }
    let lower_reason = reason.to_lowercase();
    if let Some(marker) = POLICY_MARKERS
        .iter()
        .find(|marker| lower_reason.contains(*marker))
    {
        return Verdict::Refused(match *marker {
            "quit it first" | "is running" => "the app is running — quit it first".to_string(),
            "left for a later clean" => "it is in use — try again once the app using it has quit".to_string(),
            crate::interrupt::NOT_REACHED => "the removal was stopped before it — run it again".to_string(),
            "could not be stopped, so it was kept" => "its launch agent is still running".to_string(),
            "kept by macos" => "macOS protects it — give MacLean Full Disk Access, then remove it again".to_string(),
            "the version in use or one of the newest" => "it is now the version in use".to_string(),
            "no longer meets its rule's condition" => "it no longer meets its rule's condition".to_string(),
            _ => "refused by MacLean's safety rules".to_string(),
        });
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Verdict::Gone,
        // Unreadable is not absent: it may well still be there.
        Err(_) => return Verdict::Refused("it could not be checked".to_string()),
    };
    let mode = metadata.mode();
    if (mode & libc::S_IFMT as u32) == libc::S_IFLNK as u32 {
        return Verdict::Refused("symbolic link".to_string());
    }
    let clean = crate::safety::standardized(path);
    if clean.contains("/../") {
        return Verdict::Refused("unusual path".to_string());
    }
    let Some(real) = real_location(&clean) else {
        return Verdict::Refused("its folder could not be checked".to_string());
    };
    // APFS ignores case unless formatted otherwise, so /library is /Library.
    let resolved = real.to_lowercase();
    let home_real = fs::canonicalize(home).map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|_| home.to_string());
    let home_lower = home_real.to_lowercase();
    let is_or_under = |base: &str| {
        let base = base.to_lowercase();
        resolved == base || resolved.starts_with(&format!("{}/", base))
    };
    if KEEP_FOLDERS.iter().any(|folder| folder.to_lowercase() == resolved) {
        return Verdict::Refused("a system folder".to_string());
    }
    if SYSTEM_DENIED.iter().any(|denied| is_or_under(denied)) && !SYSTEM_ALLOWED.iter().any(|allowed| is_or_under(allowed)) {
        return Verdict::Refused("protected by macOS".to_string());
    }
    if resolved == "/users" || (resolved.starts_with("/users/") && resolved.split('/').filter(|part| !part.is_empty()).count() <= 2) {
        return Verdict::Refused("a home folder".to_string());
    }
    if resolved.starts_with(&format!("{}/", home_lower)) || resolved == home_lower {
        let relative = if resolved == home_lower { String::new() } else { resolved[home_lower.len() + 1..].to_string() };
        if RuleBook::PROTECTED_EXACT.iter().any(|exact| exact.to_lowercase() == relative) {
            return Verdict::Refused("a protected folder in your home".to_string());
        }
        if RuleBook::PROTECTED_PREFIXES.iter().any(|prefix| {
            let prefix = prefix.to_lowercase();
            relative == prefix || relative.starts_with(&format!("{}/", prefix))
        }) && !relative.starts_with("library/preferences/")
        {
            return Verdict::Refused("protected personal data".to_string());
        }
    }
    if permanent {
        let owner = fs::metadata(&home_real).map(|metadata| metadata.uid()).unwrap_or_else(|_| unsafe { libc::getuid() });
        let parent = std::path::Path::new(&real).parent().map(|parent| parent.to_string_lossy().into_owned()).unwrap_or_default();
        if changeable_by(&parent, owner) {
            return Verdict::Refused(
                "it is in a folder you can change, so it is not deleted as administrator; move it to the Trash instead".to_string(),
            );
        }
    }
    Verdict::Elevate
}

const SCRIPT: &str = r#"#!/bin/bash
LIST="$1"; TRASH="$2"; OWNER="$3"; MODE="$4"; STAMP="$(date +%s)"
while IFS= read -r -d '' p; do
  if [ ! -e "$p" ] && [ ! -L "$p" ]; then printf 'OK\t%s\talready gone\n' "$p"; continue; fi
  if [ -L "$p" ]; then printf 'FAIL\t%s\tsymbolic link\n' "$p"; continue; fi
  case "$p" in
    /Library/LaunchDaemons/*.plist) launchctl bootout system "$p" >/dev/null 2>&1 ;;
    /Library/LaunchAgents/*.plist) launchctl bootout "gui/${OWNER%%:*}" "$p" >/dev/null 2>&1 ;;
  esac
  if [ "$MODE" = "delete" ]; then
    if err=$(rm -rf "$p" 2>&1) && [ ! -e "$p" ]; then
      printf 'OK\t%s\tdeleted\n' "$p"
    else
      msg="${err##*: }"
      printf 'FAIL\t%s\t%s\n' "$p" "$(printf '%s' "$msg" | tr '\n\t' '  ')"
    fi
    continue
  fi
  dest="$TRASH/$(basename "$p")"
  [ -e "$dest" ] && dest="$TRASH/$STAMP-$(basename "$p")"
  # Trash was asked for: when the move fails the item stays, never deleted.
  if err=$(mv "$p" "$dest" 2>&1); then
    chown -R "$OWNER" "$dest" 2>/dev/null
    printf 'OK\t%s\tmoved to Trash\n' "$p"
  else
    msg="${err##*: }"
    printf 'FAIL\t%s\t%s\n' "$p" "$(printf '%s; left in place' "$msg" | tr '\n\t' '  ')"
  fi
done < "$LIST"
"#;

/// A new, private folder for one run's script and path list. Created here
/// and never reused: the clock alone can give two runs the same name, and a
/// folder already there may be someone else's, so creating one that exists
/// fails and the next name is tried.
fn unique_work_directory() -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut last = String::new();
    for _ in 0..16 {
        let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let work = std::env::temp_dir().join(format!("maclean-admin-{}-{}-{}", std::process::id(), nanos, count));
        match fs::DirBuilder::new().mode(0o700).create(&work) {
            Ok(()) => return Ok(work),
            Err(error) => last = format!("could not create {}: {}", work.to_string_lossy(), error),
        }
    }
    Err(last)
}

/// Runs the removal, as the user or behind the macOS administrator prompt.
/// `owner` is the invoking user's `uid:gid`, so an already-root engine still
/// moves items into that user's Trash and hands them back owned by them.
/// Removes `paths` with root rights: deleted when `permanent`, otherwise
/// moved into the user's Trash and given back to `owner`.
pub fn run(paths: &[String], elevated: bool, home: &str, owner: &str, permanent: bool) -> Outcome {
    let work = match unique_work_directory() {
        Ok(work) => work,
        Err(error) => return Outcome { results: Vec::new(), cancelled: false, error: Some(error) },
    };

    let list = work.join("paths");
    let script_url = work.join("remove.sh");

    let mut data: Vec<u8> = Vec::new();
    for path in paths {
        data.extend_from_slice(path.as_bytes());
        data.push(0);
    }

    let writable = fs::write(&list, &data).is_ok()
        && fs::write(&script_url, SCRIPT).is_ok()
        && fs::set_permissions(&script_url, fs::Permissions::from_mode(0o700)).is_ok();
    if !writable {
        let _ = fs::remove_dir_all(&work);
        return Outcome {
            results: Vec::new(),
            cancelled: false,
            error: Some(format!("could not write {}", work.to_string_lossy())),
        };
    }

    let trash = format!("{}/.Trash", home);
    let owner = owner.to_string();
    let command = [
        "/bin/bash".to_string(),
        script_url.to_string_lossy().into_owned(),
        list.to_string_lossy().into_owned(),
        trash,
        owner,
        if permanent { "delete".to_string() } else { "trash".to_string() },
    ]
    .iter()
    .map(|value| quote(value))
    .collect::<Vec<String>>()
    .join(" ");

    let result: ProcessResult = if elevated {
        let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
        process_runner::run(
            "/usr/bin/osascript",
            &[
                "-e".to_string(),
                format!(
                    "do shell script \"{}\" with administrator privileges",
                    escaped
                ),
            ],
            Duration::from_secs(600),
        )
    } else {
        process_runner::run(
            "/bin/bash",
            &["-c".to_string(), command],
            Duration::from_secs(600),
        )
    };

    let _ = fs::remove_dir_all(&work);

    if result.status != 0 && result.stdout.is_empty() {
        let cancelled = result.stderr.contains("-128")
            || result.stderr.to_lowercase().contains("user canceled");
        return Outcome {
            results: Vec::new(),
            cancelled,
            error: if cancelled {
                None
            } else {
                Some(result.stderr.trim().to_string())
            },
        };
    }

    // osascript returns the script's output with \r line endings.
    let mut results = parse(&result.stdout);
    let reported: std::collections::HashSet<String> =
        results.iter().map(|entry| entry.path.clone()).collect();
    for path in paths {
        if !reported.contains(path) {
            results.push(ItemResult {
                path: path.clone(),
                ok: false,
                message: "no result reported".to_string(),
            });
        }
    }
    Outcome {
        results,
        cancelled: false,
        error: None,
    }
}

pub fn parse(output: &str) -> Vec<ItemResult> {
    output
        .replace('\r', "\n")
        .split('\n')
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            if parts.len() < 2 || (parts[0] != "OK" && parts[0] != "FAIL") {
                return None;
            }
            Some(ItemResult {
                path: parts[1].to_string(),
                ok: parts[0] == "OK",
                message: parts
                    .get(2)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Commands a person can paste into Terminal to remove the items themselves.
pub fn terminal_commands(paths: &[String]) -> String {
    paths
        .iter()
        .map(|path| format!("sudo rm -rf {}", quote(path)))
        .collect::<Vec<String>>()
        .join("\n")
}

/// Finder's Locked option (the user-immutable flag). MacLean leaves it alone:
/// clearing it would undo a protection the person chose.
fn is_locked(path: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(path) else { return false };
    let mut info: libc::stat = unsafe { std::mem::zeroed() };
    unsafe { libc::lstat(name.as_ptr(), &mut info) == 0 && info.st_flags & libc::UF_IMMUTABLE != 0 }
}

/// A plain-language hint for an error that even root could not overcome.
pub fn hint(message: &str, path: &str) -> Option<String> {
    let lower = message.to_lowercase();
    if lower.contains("operation not permitted") && is_locked(path) {
        return Some("It is locked (Finder's Locked option). Unlock it in Get Info, then try again.".to_string());
    }
    if lower.contains("operation not permitted") {
        if path.starts_with("/System")
            || path.starts_with("/usr/")
            || path.starts_with("/bin")
            || path.starts_with("/sbin")
        {
            return Some(
                "Protected by System Integrity Protection; macOS does not allow removing it."
                    .to_string(),
            );
        }
        return Some(
            "macOS privacy protection blocked it. Give MacLean Full Disk Access (System Settings › Privacy & Security), or quit the app that owns it, then try again."
                .to_string(),
        );
    }
    if lower.contains("resource busy") || lower.contains("in use") {
        return Some("The file is in use. Quit the app using it and try again.".to_string());
    }
    if lower.contains("read-only file system") {
        return Some(
            "It is on a read-only volume (for example the sealed system volume or a disk image)."
                .to_string(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osascript_output() {
        let results = parse("OK\t/tmp/a\tmoved to Trash\rFAIL\t/tmp/b\tsymbolic link\r");
        assert_eq!(results.len(), 2);
        assert!(results[0].ok);
        assert_eq!(results[0].message, "moved to Trash");
        assert!(!results[1].ok);
    }

    #[test]
    fn the_script_deletes_or_trashes_as_asked() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".Trash")).unwrap();
        let gone = root.join("gone folder");
        std::fs::create_dir_all(gone.join("inside")).unwrap();
        std::fs::write(gone.join("inside/file"), b"x").unwrap();
        let kept = root.join("kept.bin");
        std::fs::write(&kept, b"y").unwrap();
        let owner = format!("{}:{}", unsafe { libc::getuid() }, unsafe { libc::getgid() });
        let home_text = home.to_string_lossy().into_owned();

        let deleted = run(&[gone.to_string_lossy().into_owned()], false, &home_text, &owner, true);
        assert_eq!(deleted.removed().len(), 1, "{:?}", deleted.results);
        assert!(!gone.exists());
        assert_eq!(std::fs::read_dir(home.join(".Trash")).unwrap().count(), 0, "deleted, not trashed");

        let trashed = run(&[kept.to_string_lossy().into_owned()], false, &home_text, &owner, false);
        assert_eq!(trashed.removed().len(), 1, "{:?}", trashed.results);
        assert!(home.join(".Trash/kept.bin").exists());
    }

    #[test]
    fn quotes_single_quotes() {
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }

    /// Runs at the same moment each get their own folder, never a shared one.
    #[test]
    fn simultaneous_runs_never_share_a_work_folder() {
        let folders: Vec<PathBuf> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16).map(|_| scope.spawn(|| unique_work_directory().unwrap())).collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect()
        });
        let distinct: std::collections::HashSet<&PathBuf> = folders.iter().collect();
        for folder in &folders {
            let _ = fs::remove_dir(folder);
        }
        assert_eq!(distinct.len(), folders.len());
    }

    /// What was left on purpose is never offered as a retry with root.
    #[test]
    fn items_left_on_purpose_are_not_retried_as_administrator() {
        for (reason, why) in [
            ("in use by sqlite3; left for a later clean", "in use"),
            ("Example is running; left for a later clean", "quit it first"),
            (crate::interrupt::NOT_REACHED, "stopped"),
            ("launch agent x could not be stopped, so it was kept: busy", "launch agent"),
            (crate::artifact::PROTECTED_CONTAINER, "Full Disk Access"),
            (crate::cleaner::KEPT_VERSION, "version in use"),
            (crate::cleaner::CONDITION_CHANGED, "condition"),
        ] {
            assert!(matches!(verdict("/tmp", reason, "/Users/someone", false), Verdict::Refused(text) if text.contains(why)), "{}", reason);
        }
    }

    #[test]
    fn refuses_system_folders() {
        assert_eq!(
            verdict("/System", "", "/Users/someone", false),
            Verdict::Refused("protected by macOS".to_string())
        );
        assert_eq!(verdict("relative", "", "/Users/someone", false), Verdict::NotAPath);
    }

    /// The checks judge where a path really is: another case, or a symlinked
    /// parent folder, does not get past them.
    #[test]
    fn case_aliases_and_symlinked_parents_are_judged_by_the_real_path() {
        assert_eq!(verdict("/library/caches", "", "/Users/someone", false), Verdict::Refused("a system folder".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/System", &link).unwrap();
        let through = link.join("Library").to_string_lossy().into_owned();
        assert_eq!(verdict(&through, "", "/Users/someone", false), Verdict::Refused("protected by macOS".to_string()));
    }

    /// A path that cannot be read is not reported as already gone.
    #[test]
    fn an_unreadable_path_is_refused_not_gone() {
        let dir = tempfile::tempdir().unwrap();
        let closed = dir.path().join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("item"), b"x").unwrap();
        std::fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let item = closed.join("item").to_string_lossy().into_owned();
        let judged = verdict(&item, "", "/Users/someone", false);
        std::fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(judged, Verdict::Refused("it could not be checked".to_string()));
        assert_eq!(verdict(&dir.path().join("missing").to_string_lossy(), "", "/Users/someone", false), Verdict::Gone);
    }

    /// Root deletes nothing below a folder the person can change; a move to
    /// the Trash there is still offered.
    #[test]
    fn no_permanent_root_deletion_below_a_folder_the_person_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let item = dir.path().join("item");
        std::fs::write(&item, b"x").unwrap();
        let item = item.to_string_lossy().into_owned();
        let home = std::env::var("HOME").unwrap();
        assert!(matches!(verdict(&item, "", &home, true), Verdict::Refused(why) if why.contains("folder you can change")));
        assert_eq!(verdict(&item, "", &home, false), Verdict::Elevate);
    }

    /// When the move to the Trash fails the item stays; it is never deleted instead.
    #[test]
    fn a_failed_move_to_the_trash_leaves_the_item() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home-without-trash");
        let item = root.join("keep.bin");
        std::fs::write(&item, b"y").unwrap();
        let owner = format!("{}:{}", unsafe { libc::getuid() }, unsafe { libc::getgid() });
        let outcome = run(&[item.to_string_lossy().into_owned()], false, &home.to_string_lossy(), &owner, false);
        assert!(outcome.removed().is_empty(), "{:?}", outcome.results);
        assert!(outcome.results[0].message.contains("left in place"), "{:?}", outcome.results);
        assert!(item.exists());
    }

    /// Finder's Locked option is left on: the item is not removed, and stays locked.
    #[test]
    fn a_locked_item_stays_locked_and_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let item = root.join("locked.txt");
        std::fs::write(&item, b"z").unwrap();
        let name = std::ffi::CString::new(item.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chflags(name.as_ptr(), libc::UF_IMMUTABLE as _) }, 0);
        let owner = format!("{}:{}", unsafe { libc::getuid() }, unsafe { libc::getgid() });
        let outcome = run(&[item.to_string_lossy().into_owned()], false, &root.to_string_lossy(), &owner, true);
        let locked = is_locked(&item.to_string_lossy());
        let said = hint("Operation not permitted", &item.to_string_lossy()).unwrap_or_default();
        unsafe { libc::chflags(name.as_ptr(), 0) };
        assert!(outcome.removed().is_empty(), "{:?}", outcome.results);
        assert!(item.exists() && locked);
        assert!(said.contains("Locked"), "{}", said);
    }
}
