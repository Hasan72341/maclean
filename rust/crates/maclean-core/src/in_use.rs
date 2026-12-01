//! What is in use right now: the apps the person has open and the files their
//! processes hold open. A clean takes one look just before it removes
//! anything, so a cache an app is writing, or a database it has open, is left
//! for a later clean instead of being pulled from under it.
use crate::plist_reader;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;

/// `proc_pidinfo` flavour listing a process's open files.
const PROC_PIDLISTFDS: i32 = 1;
/// `proc_pidfdinfo` flavour returning an open file's path.
const PROC_PIDFDVNODEPATHINFO: i32 = 2;
/// An open file that is a file or folder on disk.
const PROX_FDTYPE_VNODE: u32 = 1;
/// `struct vnode_fdinfowithpath`: file info (24 bytes), vnode info (152
/// bytes), then the path (MAXPATHLEN).
const VNODE_PATH_INFO_SIZE: usize = 1200;
const VNODE_PATH_OFFSET: usize = 176;

#[repr(C)]
#[derive(Clone, Copy)]
struct FdInfo {
    fd: i32,
    kind: u32,
}

/// The Library folders whose first level is named after the app that owns it.
const OWNED_FOLDERS: [&str; 9] = [
    "Caches",
    "Application Support",
    "Containers",
    "Group Containers",
    "HTTPStorages",
    "WebKit",
    "Saved Application State",
    "Logs",
    "Cookies",
];

/// A running app, by the names its folders in the Library may carry.
#[derive(Clone, Debug)]
struct RunningApp {
    name: String,
    keys: Vec<String>,
}

#[derive(Debug, Default)]
pub struct InUse {
    apps: Vec<RunningApp>,
    /// Open files, resolved and in lowercase, with the process holding each.
    open: Vec<(String, String)>,
    /// The file names of the person's running programs, in lowercase.
    programs: HashSet<String>,
    /// Each running program's path and arguments, in lowercase.
    commands: Vec<String>,
}

/// Library folders whose name matches no app that uses them, with the
/// programs or apps that do (as in `JunkRule::owners`).
const FOLDER_OWNERS: &[(&str, &[&str])] = &[
    ("larkshell", &["Feishu", "Lark"]),
    ("com.bytedance.macos.feishu", &["Feishu", "Lark"]),
    ("adobe", ADOBE_APPS),
    ("com.adobe.*", ADOBE_APPS),
    ("com.autodesk.*", AUTODESK),
    ("com.figma.agent", &["figma_agent", "Figma"]),
    ("com.google.googledrive", &["Google Drive"]),
    ("com.dropbox.*", &["Dropbox"]),
    ("com.getdropbox.dropbox", &["Dropbox"]),
    ("coresimulator", &["Simulator", "simctl", "launchd_sim", "xcodebuild"]),
];

/// Adobe's apps by program name. Creative Cloud's always-running parts
/// (Creative Cloud, CCXProcess, Core Sync, Adobe Desktop Service) are left
/// out, or the shared caches would never be cleaned.
const ADOBE_APPS: &[&str] = &[
    "Adobe Photoshop*",
    "Adobe Illustrator*",
    "Adobe InDesign*",
    "Adobe Premiere*",
    "After Effects",
    "Adobe After Effects*",
    "Adobe Lightroom*",
    "Adobe Bridge*",
    "Adobe Media Encoder*",
    "Adobe Audition*",
    "Adobe Animate*",
    "Adobe Dreamweaver*",
    "Adobe Character Animator*",
    "Adobe Prelude*",
    "Adobe Substance*",
    "Adobe XD",
    "AdobeAcrobat",
];

/// Autodesk's helpers outlive its windows and keep their caches open.
pub const AUTODESK: &[&str] = &[
    "AcCoreConsole",
    "ADPClientService",
    "streamer",
    "Fusion Client Downloader",
    "Fusion 360 Client Downloader",
    "cmdline~com.autodesk.",
    "cmdline~autodesk fusion",
    "cmdline~fusion 360",
    "cmdline~fusion360",
];

/// A program's path and arguments (`KERN_PROCARGS2`), joined by spaces.
fn command_line(pid: i32) -> Option<String> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 || size < 4 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buffer.as_mut_ptr() as *mut c_void, &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    buffer.truncate(size);
    let count = i32::from_ne_bytes(buffer[..4].try_into().ok()?).max(0) as usize;
    // The program's path, padding, then its arguments; the environment after.
    let mut parts = buffer[4..].split(|byte| *byte == 0).filter(|part| !part.is_empty());
    let mut words: Vec<String> = Vec::new();
    if let Some(path) = parts.next() {
        words.push(String::from_utf8_lossy(path).into_owned());
    }
    words.extend(parts.take(count).map(|part| String::from_utf8_lossy(part).into_owned()));
    Some(words.join(" "))
}

fn own_uid(pid: i32) -> Option<u32> {
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (read == size).then_some(info.pbsi_uid)
}

/// The paths a process has open. Empty when it cannot be read.
fn open_files(pid: i32) -> Vec<String> {
    let needed = unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let slot = std::mem::size_of::<FdInfo>();
    let mut fds = vec![FdInfo { fd: 0, kind: 0 }; needed as usize / slot + 32];
    let read = unsafe { libc::proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds.as_mut_ptr() as *mut c_void, (fds.len() * slot) as i32) };
    if read <= 0 {
        return Vec::new();
    }
    fds.truncate(read as usize / slot);
    let mut buffer = vec![0u8; VNODE_PATH_INFO_SIZE];
    fds.iter()
        .filter(|fd| fd.kind == PROX_FDTYPE_VNODE)
        .filter_map(|fd| {
            let got = unsafe {
                libc::proc_pidfdinfo(pid, fd.fd, PROC_PIDFDVNODEPATHINFO, buffer.as_mut_ptr() as *mut c_void, VNODE_PATH_INFO_SIZE as i32)
            };
            if got as usize != VNODE_PATH_INFO_SIZE {
                return None;
            }
            let raw = &buffer[VNODE_PATH_OFFSET..];
            let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            (end > 0).then(|| String::from_utf8_lossy(&raw[..end]).into_owned())
        })
        .collect()
}

/// The names an app's Library folders go by: its bundle id, its name and
/// its bundle's name.
fn app_keys(bundle: &str) -> RunningApp {
    let plist = plist_reader::dictionary(&Path::new(bundle).join("Contents/Info.plist")).unwrap_or_default();
    let folder = Path::new(bundle)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut keys: Vec<String> = Vec::new();
    for key in [
        plist_reader::string("CFBundleIdentifier", &plist),
        plist_reader::string("CFBundleName", &plist),
        Some(folder.clone()),
    ]
    .into_iter()
    .flatten()
    {
        let key = key.to_lowercase();
        // A name of one or two letters would match unrelated folders.
        if key.len() > 2 && !keys.contains(&key) {
            keys.push(key);
        }
    }
    RunningApp {
        name: plist_reader::string("CFBundleName", &plist).unwrap_or(folder),
        keys,
    }
}

impl InUse {
    /// A look at the person's processes now. None when the process list
    /// cannot be read: then nothing can be shown not to be in use.
    pub fn now() -> Option<InUse> {
        let uid = unsafe { libc::getuid() };
        let pids = crate::swap::all_pids();
        if pids.is_empty() {
            return None;
        }
        let mut bundles: HashMap<String, RunningApp> = HashMap::new();
        let mut open: Vec<(String, String)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut programs: HashSet<String> = HashSet::new();
        let mut commands: Vec<String> = Vec::new();
        for pid in pids {
            if own_uid(pid) != Some(uid) {
                continue;
            }
            let Some(path) = crate::swap::process_path(pid) else { continue };
            let program = Path::new(&path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            programs.insert(program.to_lowercase());
            commands.push(command_line(pid).unwrap_or_else(|| path.clone()).to_lowercase());
            if let Some(bundle) = crate::swap::app_bundle(&path) {
                if !bundles.contains_key(bundle) {
                    bundles.insert(bundle.to_string(), app_keys(bundle));
                }
            }
            // The program's own file is in use while it runs, though no
            // descriptor holds it.
            let own = crate::safety::resolve(&path).to_lowercase();
            if seen.insert(own.clone()) {
                open.push((own, program.clone()));
            }
            for file in open_files(pid) {
                let file = file.to_lowercase();
                if seen.insert(file.clone()) {
                    open.push((file, program.clone()));
                }
            }
        }
        Some(InUse { apps: bundles.into_values().collect(), open, programs, commands })
    }

    /// Why `path` must be left alone now, if it must: a process has a file
    /// in it open, or the app owning its Library folder is running.
    pub fn reason(&self, path: &str, home: &Path) -> Option<String> {
        let resolved = crate::safety::resolve(path).to_lowercase();
        let inside = format!("{}/", resolved.trim_end_matches('/'));
        if let Some((_, program)) = self.open.iter().find(|(file, _)| *file == resolved || file.starts_with(&inside)) {
            return Some(format!("in use by {}", program));
        }
        let owner = owner_key(&resolved, home)?;
        let pattern_matches = |pattern: &str| match pattern.strip_suffix('*') {
            Some(prefix) => owner.starts_with(prefix),
            None => owner == pattern,
        };
        if let Some((_, owners)) = FOLDER_OWNERS.iter().find(|(pattern, _)| pattern_matches(pattern)) {
            let owners: Vec<String> = owners.iter().map(|owner| owner.to_string()).collect();
            if let Some(running) = self.running_owner(&owners) {
                return Some(format!("{} is running", running));
            }
        }
        if let Some(reason) = self.profile_locked(&resolved, home) {
            return Some(reason);
        }
        self.apps
            .iter()
            .find(|app| app.keys.iter().any(|key| owner == *key || owner.starts_with(&format!("{}.", key))))
            .map(|app| format!("{} is running", app.name))
    }
}

impl InUse {
    /// Which of `owners` is running: a program by its file name, or an app by
    /// its bundle id or name. A name ending in `*` matches by prefix.
    pub fn running_owner(&self, owners: &[String]) -> Option<String> {
        owners.iter().find_map(|owner| {
            let owner_lower = owner.to_lowercase();
            let matches = |candidate: &str| match owner_lower.strip_suffix('*') {
                Some(prefix) => candidate.starts_with(prefix),
                None => candidate == owner_lower,
            };
            if let Some(text) = owner_lower.strip_prefix("cmdline~") {
                return self.commands.iter().any(|command| command.contains(text)).then(|| text.trim_matches('/').to_string());
            }
            if self.programs.iter().any(|program| matches(program)) {
                return Some(owner.trim_end_matches('*').to_string());
            }
            self.apps
                .iter()
                .find(|app| app.keys.iter().any(|key| matches(key)))
                .map(|app| app.name.clone())
        })
    }
}

impl InUse {
    /// A Chromium-based app keeps its cache in `~/Library/Caches/<Name>` and
    /// its profile in `~/Library/Application Support/<Name>`, which it locks
    /// with a `SingletonLock` link naming its process while it runs. The name
    /// often matches no app, so the lock tells.
    fn profile_locked(&self, resolved: &str, home: &Path) -> Option<String> {
        let library = crate::safety::resolve(&home.join("Library").to_string_lossy());
        let caches = format!("{}/caches/", library.to_lowercase());
        let name_lower = resolved.strip_prefix(&caches)?.split('/').next()?;
        if name_lower.contains('.') || name_lower.is_empty() {
            return None;
        }
        // The folder's own spelling, for the Application Support mirror.
        let caches_folder = Path::new(&library).join("Caches");
        let name = std::fs::read_dir(&caches_folder)
            .ok()?
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .find(|entry| entry.to_lowercase() == name_lower)?;
        let mirror = Path::new(&library).join("Application Support").join(&name);
        let mut folders = vec![mirror];
        for _ in 0..2 {
            let mut deeper = Vec::new();
            for folder in &folders {
                if let Some(state) = lock_state(&folder.join("SingletonLock")) {
                    return state.then(|| format!("{} is open (its profile is locked)", name));
                }
                if let Ok(entries) = std::fs::read_dir(folder) {
                    for entry in entries.flatten() {
                        if entry.file_type().map_or(false, |kind| kind.is_dir()) {
                            deeper.push(entry.path());
                        }
                    }
                }
            }
            folders = deeper;
        }
        for folder in &folders {
            if let Some(state) = lock_state(&folder.join("SingletonLock")) {
                return state.then(|| format!("{} is open (its profile is locked)", name));
            }
        }
        None
    }
}

/// Whether a `SingletonLock` link (`<host>-<pid>`) holds: None when there is
/// none, true while its process lives or when it cannot be read.
fn lock_state(lock: &Path) -> Option<bool> {
    let meta = std::fs::symlink_metadata(lock).ok()?;
    if !meta.file_type().is_symlink() {
        return Some(true);
    }
    let target = match std::fs::read_link(lock) {
        Ok(target) => target.to_string_lossy().into_owned(),
        Err(_) => return Some(true),
    };
    let Some(pid) = target.rsplit('-').next().and_then(|pid| pid.parse::<i32>().ok()) else { return Some(true) };
    if pid <= 0 {
        return Some(true);
    }
    let alive = unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    Some(alive)
}

/// The first folder below `~/Library/<owned folder>/` (Group Containers drop
/// their team prefix), in lowercase. None outside those folders.
fn owner_key(resolved: &str, home: &Path) -> Option<String> {
    let library = format!("{}/library/", crate::safety::resolve(&home.to_string_lossy()).to_lowercase());
    let rest = resolved.strip_prefix(&library)?;
    let (folder, rest) = rest.split_once('/')?;
    if !OWNED_FOLDERS.iter().any(|owned| owned.to_lowercase() == folder) {
        return None;
    }
    let first = rest.split('/').next().filter(|first| !first.is_empty())?;
    let first = first.trim_end_matches(".savedstate");
    let first = if folder == "group containers" {
        first.split_once('.').map(|(_, id)| id).unwrap_or(first)
    } else {
        first
    };
    Some(first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file this test holds open is reported as in use, with its folder;
    /// a file beside it is not.
    #[test]
    fn an_open_file_and_its_folder_are_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let folder = root.join("cache");
        std::fs::create_dir(&folder).unwrap();
        let held = folder.join("live.sqlite");
        std::fs::write(&held, b"db").unwrap();
        std::fs::write(root.join("idle"), b"x").unwrap();
        let _open = std::fs::File::open(&held).unwrap();
        let now = InUse::now().unwrap();
        let home = Path::new("/nonexistent-home");
        assert!(now.reason(&held.to_string_lossy(), home).unwrap().starts_with("in use by"));
        assert!(now.reason(&folder.to_string_lossy(), home).is_some());
        assert_eq!(now.reason(&root.join("idle").to_string_lossy(), home), None);
    }

    /// A running program's own file is in use, and so is its folder.
    #[test]
    fn a_running_programs_file_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let program = root.join("versions/9.9.9");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sleep", &program).unwrap();
        let mut child = std::process::Command::new(&program).arg("20").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let now = InUse::now().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let home = Path::new("/nonexistent-home");
        assert!(now.reason(&program.to_string_lossy(), home).unwrap().starts_with("in use by"));
    }

    #[test]
    fn library_folders_are_owned_by_their_first_level() {
        let home = Path::new("/Users/someone");
        assert_eq!(owner_key("/users/someone/library/caches/com.example.app/x", home).as_deref(), Some("com.example.app"));
        assert_eq!(
            owner_key("/users/someone/library/saved application state/com.example.app.savedstate", home).as_deref(),
            Some("com.example.app")
        );
        assert_eq!(owner_key("/users/someone/library/group containers/ABCDE12345.com.example.shared/c", home).as_deref(), Some("com.example.shared"));
        assert_eq!(owner_key("/users/someone/downloads/big.iso", home), None);
    }

    /// A running app's caches are kept, under its bundle id or its name, and
    /// so are the ones named after a longer id of the same app.
    #[test]
    fn a_running_apps_folders_are_kept() {
        let now = InUse {
            apps: vec![RunningApp { name: "Example".into(), keys: vec!["com.example.app".into(), "example".into()] }],
            open: Vec::new(),
            programs: ["examplehelper".to_string()].into_iter().collect(),
            commands: vec!["/usr/bin/java -cp x org.gradle.launcher.daemon.bootstrap.gradledaemon 8.5".to_string()],
        };
        assert_eq!(now.running_owner(&["cmdline~GradleDaemon".into()]).as_deref(), Some("gradledaemon"));
        assert_eq!(now.running_owner(&["cmdline~nothing-like-this".into()]), None);
        assert_eq!(now.running_owner(&["com.example.app".into()]).as_deref(), Some("Example"));
        assert_eq!(now.running_owner(&["ExampleHelper".into()]).as_deref(), Some("ExampleHelper"));
        assert_eq!(now.running_owner(&["example*".into()]).as_deref(), Some("example"));
        assert_eq!(now.running_owner(&["other".into()]), None);
        let home = Path::new("/Users/someone");
        assert_eq!(now.reason("/Users/someone/Library/Caches/com.example.app", home).as_deref(), Some("Example is running"));
        assert!(now.reason("/Users/someone/Library/Caches/com.example.app.helper", home).is_some());
        assert!(now.reason("/Users/someone/Library/Application Support/Example/Cache", home).is_some());
        assert_eq!(now.reason("/Users/someone/Library/Caches/com.example.application", home), None);
        assert_eq!(now.reason("/Users/someone/Library/Caches/com.other", home), None);
    }
}
