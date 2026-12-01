use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalOutcome {
    Trashed,
    Deleted,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashMove {
    /// Where the item was before it was moved to the Trash.
    pub from: String,
    /// Where it is now, inside a Trash directory.
    pub to: String,
}

#[derive(Clone, Debug)]
pub struct RemovalDetail {
    pub outcome: RemovalOutcome,
    pub trash_move: Option<TrashMove>,
}

/// The app's preference domain; its Settings → General "Default removal"
/// writes `maclean.removal` there.
const PREFERENCES: &str = "Library/Preferences/xyz.nyora.maclean.plist";
pub const PREFERENCE_KEY: &str = "maclean.removal";
const LEGACY_PREFERENCE_KEY: &str = "maclean.permanentDelete";
const UPDATE_NOTIFICATION_KEY: &str = "update.notified";

/// Whether removals skip the Trash when a command does not say. Deleting is
/// the default; "Move to Trash" in MacLean's Settings turns it off.
///
/// `MACLEAN_REMOVAL=trash|delete` wins over the saved setting: the app sets
/// it on every engine run, so a choice just made is never read stale. Next
/// comes Mole's `MOLE_DELETE_MODE=permanent|trash`, then the saved setting.
pub fn preferred_permanent() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let environment = std::env::var("MACLEAN_REMOVAL").ok().or_else(|| {
        mole_delete_mode()
            .ok()
            .flatten()
            .map(|permanent| if permanent { "delete" } else { "trash" }.to_string())
    });
    permanent_from(environment.as_deref(), &home.join(PREFERENCES))
}

/// Mole's `MOLE_DELETE_MODE`: Some(true) for "permanent", Some(false) for
/// "trash", None when unset. Any other value is an error, as in Mole.
pub fn mole_delete_mode() -> Result<Option<bool>, String> {
    match std::env::var("MOLE_DELETE_MODE") {
        Err(_) => Ok(None),
        Ok(value) => match value.trim() {
            "" => Ok(None),
            "permanent" => Ok(Some(true)),
            "trash" => Ok(Some(false)),
            other => Err(format!(
                "invalid MOLE_DELETE_MODE: {} (expected \"permanent\" or \"trash\")",
                other
            )),
        },
    }
}

pub fn permanent_from(environment: Option<&str>, preferences: &Path) -> bool {
    match environment.map(str::trim) {
        Some("trash") => return false,
        Some("delete") => return true,
        _ => {}
    }
    let Some(dictionary) = crate::plist_reader::dictionary(preferences) else {
        return true;
    };
    if let Some(selection) = crate::plist_reader::string(PREFERENCE_KEY, &dictionary) {
        return selection != "trash";
    }
    if let Some(permanent) = dictionary.get(LEGACY_PREFERENCE_KEY).and_then(plist::Value::as_boolean) {
        return permanent;
    }
    crate::plist_reader::string(UPDATE_NOTIFICATION_KEY, &dictionary).is_none()
}

pub fn remove(path: &Path, permanent: bool, home: &Path) -> io::Result<RemovalOutcome> {
    Ok(remove_detailed(path, permanent, home)?.outcome)
}

/// How long one item may take to remove before MacLean stops waiting:
/// `MACLEAN_REMOVAL_TIMEOUT` seconds, or five minutes. A large local folder
/// is removed well within it; a network disk that stopped answering is not.
pub fn removal_limit() -> std::time::Duration {
    let seconds = std::env::var("MACLEAN_REMOVAL_TIMEOUT")
        .ok()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .unwrap_or(300.0);
    std::time::Duration::from_secs_f64(seconds)
}

/// Runs `work` and waits for it at most `limit`. A removal blocked in the
/// file system cannot be cancelled, so past the limit it is left to finish
/// or fail on its own while the caller moves on and reports it.
pub fn within<T: Send + 'static>(
    limit: std::time::Duration,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("maclean-removal".to_string()).spawn(move || {
        let _ = sender.send(work());
    });
    if let Err(error) = spawned {
        return Err(error);
    }
    match receiver.recv_timeout(limit) {
        Ok(result) => result,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "still not removed after {}, so MacLean stopped waiting (the disk may not be responding); it may be partly removed",
                if limit.as_secs() >= 1 { format!("{} s", limit.as_secs()) } else { format!("{} ms", limit.as_millis()) }
            ),
        )),
    }
}

/// Like [`remove`], but also returns where the item was moved to when it was
/// trashed, which is what `restore` needs to put it back. Waits at most
/// [`removal_limit`] for it.
pub fn remove_detailed(path: &Path, permanent: bool, home: &Path) -> io::Result<RemovalDetail> {
    let (path, home) = (path.to_path_buf(), home.to_path_buf());
    within(removal_limit(), move || remove_detailed_now(&path, permanent, &home))
}

fn remove_detailed_now(path: &Path, permanent: bool, home: &Path) -> io::Result<RemovalDetail> {
    let path_text = path.to_string_lossy();
    if permanent || is_inside_trash(&path_text, home) {
        remove_item(path)?;
        return Ok(RemovalDetail { outcome: RemovalOutcome::Deleted, trash_move: None });
    }
    let destination = trash_item(path, home)?;
    Ok(RemovalDetail {
        outcome: RemovalOutcome::Trashed,
        trash_move: Some(TrashMove {
            from: path.to_string_lossy().into_owned(),
            to: destination.to_string_lossy().into_owned(),
        }),
    })
}

/// Puts a trashed item back where it came from: `item` is the move as it was
/// recorded, `from` the original path and `to` its place in the Trash. Only
/// items inside a Trash going back outside one are accepted, and an existing
/// original is never overwritten.
pub fn restore(item: &TrashMove, home: &Path) -> io::Result<()> {
    let trashed = Path::new(&item.to);
    let original = Path::new(&item.from);
    if !is_inside_trash(&item.to, home) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the trashed item is not inside a Trash",
        ));
    }
    if is_inside_trash(&item.from, home) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the original path is inside the Trash",
        ));
    }
    if fs::symlink_metadata(trashed).is_err() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the trashed item no longer exists"));
    }
    if fs::symlink_metadata(original).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the original path already exists",
        ));
    }
    if let Some(parent) = original.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    rename_exclusive(trashed, original)
}

pub fn is_inside_trash(path: &str, home: &Path) -> bool {
    let trash = home.join(".Trash");
    if path.starts_with(&format!("{}/", trash.to_string_lossy())) {
        return true;
    }
    path.starts_with("/Volumes/") && path.contains("/.Trashes/")
}

fn remove_item(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Rename without replacing an entry created by another process in the meantime.
fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source contains a NUL byte"))?;
    let destination = CString::new(destination.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "destination contains a NUL byte"))?;
    let result = unsafe {
        libc::renameatx_np(libc::AT_FDCWD, source.as_ptr(), libc::AT_FDCWD, destination.as_ptr(), libc::RENAME_EXCL)
    };
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn move_into_trash(path: &Path, trash: &Path) -> io::Result<PathBuf> {
    if fs::symlink_metadata(trash).map(|metadata| metadata.file_type().is_symlink()).unwrap_or(false) {
        return Err(io::Error::new(io::ErrorKind::Other, format!("{} is a link, so nothing is moved through it", trash.display())));
    }
    fs::create_dir_all(trash)?;
    let name = path.file_name().unwrap_or_else(|| std::ffi::OsStr::new("item"));
    for attempt in 1..=10_000 {
        let destination = if attempt == 1 {
            trash.join(name)
        } else {
            trash.join(format!("{} {}", name.to_string_lossy(), attempt))
        };
        match rename_exclusive(path, &destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not find a free name in the Trash"))
}

/// Moves a file to the Trash of the volume it lives on, choosing a free name.
/// Returns where it landed.
fn trash_item(path: &Path, home: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    let home_device = fs::metadata(home).map(|m| m.dev()).unwrap_or(0);
    let trash = if metadata.dev() == home_device || home_device == 0 {
        home.join(".Trash")
    } else {
        volume_trash(path)?
    };
    match move_into_trash(path, &trash) {
        Ok(destination) => Ok(destination),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            let fallback = volume_trash(path)?;
            move_into_trash(path, &fallback)
        }
        Err(error) => Err(error),
    }
}

/// The Trash of the volume `path` is on. An error when the volume cannot be
/// read: the item then stays where it is rather than going somewhere else.
fn volume_trash(path: &Path) -> io::Result<PathBuf> {
    let bytes = path.as_os_str().as_bytes();
    let c_path = CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the path has a NUL byte"))?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let result = unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    let mount = unsafe { std::ffi::CStr::from_ptr(info.f_mntonname.as_ptr()) };
    let uid = unsafe { libc::getuid() };
    Ok(PathBuf::from(mount.to_string_lossy().into_owned()).join(format!(".Trashes/{}", uid)))
}

#[cfg(test)]
mod preference_tests {
    use super::*;

    #[test]
    fn deleting_is_the_default_and_the_trash_is_a_setting() {
        let dir = tempfile::tempdir().unwrap();
        let plist = dir.path().join("prefs.plist");
        assert!(permanent_from(None, &plist), "no setting saved: delete");
        let mut dictionary = plist::Dictionary::new();
        dictionary.insert(PREFERENCE_KEY.to_string(), plist::Value::String("trash".to_string()));
        plist::Value::Dictionary(dictionary.clone()).to_file_binary(&plist).unwrap();
        assert!(!permanent_from(None, &plist), "Settings chose the Trash");
        assert!(permanent_from(Some("delete"), &plist), "the app's run setting wins");
        dictionary.insert(PREFERENCE_KEY.to_string(), plist::Value::String("delete".to_string()));
        plist::Value::Dictionary(dictionary).to_file_binary(&plist).unwrap();
        assert!(!permanent_from(Some("trash"), &plist));
        assert!(permanent_from(Some("nonsense"), &plist));
    }
}

#[cfg(test)]
mod tests {

    /// A removal that does not finish in time is reported, not waited for.
    #[test]
    fn a_removal_past_its_limit_is_reported_and_not_waited_for() {
        let started = std::time::Instant::now();
        let slow = within(std::time::Duration::from_millis(200), || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            Ok(())
        });
        assert_eq!(slow.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(within(std::time::Duration::from_secs(5), || Ok(7)).unwrap(), 7);
    }
    use super::*;

    #[test]
    fn recognizes_trash_paths() {
        let home = PathBuf::from("/Users/example");
        assert!(is_inside_trash("/Users/example/.Trash/old.bin", &home));
        assert!(is_inside_trash("/Volumes/Data/.Trashes/501/x", &home));
        assert!(!is_inside_trash("/Users/example/Downloads/x", &home));
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn concurrent_trash_moves_keep_every_file() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let count = 32;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(count));
        let mut workers = Vec::new();
        for i in 0..count {
            let folder = home.join(format!("source-{i}"));
            fs::create_dir(&folder).unwrap();
            let file = folder.join("same-name.txt");
            fs::write(&file, format!("file-{i}")).unwrap();
            let barrier = barrier.clone();
            let home = home.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                remove_detailed(&file, false, &home).unwrap().trash_move.unwrap()
            }));
        }
        let moves: Vec<_> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
        let unique: std::collections::HashSet<_> = moves.iter().map(|item| &item.to).collect();
        assert_eq!(unique.len(), count);
        let contents: std::collections::HashSet<_> = moves.iter()
            .map(|item| fs::read_to_string(&item.to).unwrap()).collect();
        assert_eq!(contents.len(), count);
    }

    #[test]
    fn a_recorded_trash_move_can_be_undone_once() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let original = home.join("Library/Application Support/Example/data.txt");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::write(&original, b"keep me").unwrap();

        let detail = remove_detailed(&original, false, &home).unwrap();
        let moved = detail.trash_move.expect("trashed, not deleted");
        assert_eq!(moved.from, original.to_string_lossy());
        assert!(is_inside_trash(&moved.to, &home));
        assert!(!original.exists());

        restore(&moved, &home).unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"keep me");
        assert!(!Path::new(&moved.to).exists());
        assert!(restore(&moved, &home).is_err(), "a second undo finds nothing to put back");
    }

    #[test]
    fn restore_never_overwrites_or_pulls_from_outside_the_trash() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let original = home.join("Documents/report.txt");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::write(&original, b"v1").unwrap();
        let moved = remove_detailed(&original, false, &home).unwrap().trash_move.unwrap();
        fs::write(&original, b"v2").unwrap();
        assert!(restore(&moved, &home).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"v2");

        let outside = TrashMove {
            from: home.join("Documents/other.txt").to_string_lossy().into_owned(),
            to: original.to_string_lossy().into_owned(),
        };
        assert!(restore(&outside, &home).is_err());
        assert!(original.exists());
    }
}
