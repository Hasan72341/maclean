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

pub fn remove(path: &Path, permanent: bool, home: &Path) -> io::Result<RemovalOutcome> {
    let path_text = path.to_string_lossy();
    if permanent || is_inside_trash(&path_text, home) {
        remove_item(path)?;
        return Ok(RemovalOutcome::Deleted);
    }
    trash_item(path, home)?;
    Ok(RemovalOutcome::Trashed)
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

/// Moves a file to the Trash of the volume it lives on, choosing a free name.
fn trash_item(path: &Path, home: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let home_device = fs::metadata(home).map(|m| m.dev()).unwrap_or(0);
    let trash = if metadata.dev() == home_device || home_device == 0 {
        home.join(".Trash")
    } else {
        volume_trash(path)
    };
    fs::create_dir_all(&trash)?;

    let name = path
        .file_name()
        .map(|value| value.to_os_string())
        .unwrap_or_else(|| "item".into());
    let mut destination = trash.join(&name);
    let mut attempt = 2;
    while fs::symlink_metadata(&destination).is_ok() {
        destination = trash.join(format!("{} {}", name.to_string_lossy(), attempt));
        attempt += 1;
        if attempt > 10_000 {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not find a free name in the Trash",
            ));
        }
    }

    match fs::rename(path, &destination) {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            let fallback = volume_trash(path);
            fs::create_dir_all(&fallback)?;
            let mut destination = fallback.join(&name);
            let mut attempt = 2;
            while fs::symlink_metadata(&destination).is_ok() {
                destination = fallback.join(format!("{} {}", name.to_string_lossy(), attempt));
                attempt += 1;
            }
            fs::rename(path, destination)
        }
        Err(error) => Err(error),
    }
}

fn volume_trash(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    let c_path = match CString::new(bytes) {
        Ok(value) => value,
        Err(_) => return PathBuf::from("/tmp"),
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let result = unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) };
    if result != 0 {
        return PathBuf::from("/tmp");
    }
    let info = unsafe { info.assume_init() };
    let mount = unsafe { std::ffi::CStr::from_ptr(info.f_mntonname.as_ptr()) };
    let uid = unsafe { libc::getuid() };
    PathBuf::from(mount.to_string_lossy().into_owned()).join(format!(".Trashes/{}", uid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_trash_paths() {
        let home = PathBuf::from("/Users/example");
        assert!(is_inside_trash("/Users/example/.Trash/old.bin", &home));
        assert!(is_inside_trash("/Volumes/Data/.Trashes/501/x", &home));
        assert!(!is_inside_trash("/Users/example/Downloads/x", &home));
    }
}
