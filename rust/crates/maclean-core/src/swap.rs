//! Swap: how much memory macOS has written out to disk, which apps hold the
//! memory that is out of RAM, and quitting them.
//!
//! Quitting is the only safe way to give swap back. The swap files in
//! /System/Volumes/VM belong to the kernel: removing one would lose the pages
//! stored in it and crash the apps they belong to. macOS frees swap as soon as
//! the memory in it is released, and deletes files it no longer needs itself.
//! `purge` does not help either: it empties file caches, not swap.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::document_versions::{objc_autoreleasePoolPop, objc_autoreleasePoolPush, objc_getClass, objc_msgSend, selector};

pub const SWAP_DIRECTORY: &str = "/System/Volumes/VM";

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapFile {
    pub path: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapUsage {
    /// Swap space set up now; macOS grows it a file at a time.
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// The swap files on disk: the space swap takes from the startup disk.
    pub files: Vec<SwapFile>,
    pub files_bytes: u64,
}

/// `vm.swapusage` and the swap files beside it.
pub fn usage() -> SwapUsage {
    let mut swap: libc::xsw_usage = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::xsw_usage>();
    let read = unsafe {
        libc::sysctlbyname(c"vm.swapusage".as_ptr(), &mut swap as *mut _ as *mut c_void, &mut size, std::ptr::null_mut(), 0)
    } == 0;
    let mut files: Vec<SwapFile> = std::fs::read_dir(SWAP_DIRECTORY)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("swapfile"))
                .filter_map(|entry| Some(SwapFile { path: entry.path().to_string_lossy().into_owned(), bytes: entry.metadata().ok()?.len() }))
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|lhs, rhs| lhs.path.cmp(&rhs.path));
    SwapUsage {
        total_bytes: if read { swap.xsu_total } else { 0 },
        used_bytes: if read { swap.xsu_used } else { 0 },
        files_bytes: files.iter().map(|file| file.bytes).sum(),
        files,
    }
}

/// An app, or a process outside any app, with memory out of RAM.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapHolder {
    pub name: String,
    /// The app bundle, or the executable for a process outside one.
    pub path: String,
    /// What quitting stops: the app's own process, or the process itself.
    /// None when only an app's helpers are running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    pub processes: usize,
    /// Its memory as Activity Monitor counts it (the physical footprint).
    pub memory_bytes: u64,
    /// The part of that memory not in RAM now: compressed, or written out to
    /// swap. Quitting gives it back.
    pub out_of_ram_bytes: u64,
    /// Why MacLean will not quit it; None when it may.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected: Option<String>,
}

struct Process {
    pid: i32,
    path: String,
    footprint: u64,
    resident: u64,
}

pub(crate) fn process_path(pid: i32) -> Option<String> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32) };
    (length > 0).then(|| String::from_utf8_lossy(&buffer[..length as usize]).into_owned())
}

fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (read == size).then_some(info)
}

pub(crate) fn all_pids() -> Vec<i32> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids = vec![0i32; count as usize + 64];
    let size = (pids.len() * std::mem::size_of::<i32>()) as i32;
    let found = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut c_void, size) };
    pids.truncate(found.max(0) as usize);
    pids.retain(|pid| *pid > 0);
    pids
}

/// The person's own processes with their memory. Other users' processes
/// cannot be read without administrator rights, and could not be quit anyway.
fn own_processes() -> Vec<Process> {
    all_pids()
        .into_iter()
        .filter_map(|pid| {
            let mut usage: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
            let read = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, &mut usage as *mut _ as *mut libc::rusage_info_t) };
            if read != 0 {
                return None;
            }
            Some(Process { pid, path: process_path(pid)?, footprint: usage.ri_phys_footprint, resident: usage.ri_resident_size })
        })
        .collect()
}

/// The outermost app bundle a path is inside, so a browser's helpers count
/// with the browser.
pub(crate) fn app_bundle(path: &str) -> Option<&str> {
    path.find(".app/").map(|end| &path[..end + 4])
}

/// A process's parent. The short BSD info is readable for any process, where
/// the full one is refused for root's, such as the `login` between a terminal
/// and its shell.
fn parent_of(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (read == size).then_some(info.pbsi_ppid as i32)
}

/// This process and the ones that started it (the terminal, the shell, the
/// MacLean app): quitting any of them would stop the request itself.
fn ancestry() -> Vec<i32> {
    let mut chain = vec![std::process::id() as i32];
    while let Some(parent) = parent_of(*chain.last().unwrap_or(&1)) {
        if parent <= 1 || chain.contains(&parent) || chain.len() > 64 {
            break;
        }
        chain.push(parent);
    }
    chain
}

/// Why a process must not be quit, or None. Apple's own apps in
/// /System/Applications (Activity Monitor, Mail, …) may be quit like any other;
/// the rest of macOS may not.
fn protection(path: &str, pid: i32, ancestry: &[i32]) -> Option<String> {
    if ancestry.contains(&pid) {
        return Some("runs this request".to_string());
    }
    if path.contains("/MacLean.app/") {
        return Some("MacLean itself".to_string());
    }
    let system = ["/usr/", "/bin/", "/sbin/", "/Library/Apple/"].iter().any(|prefix| path.starts_with(prefix))
        || (path.starts_with("/System/") && !path.contains("/Applications/"));
    system.then(|| "part of macOS".to_string())
}

/// Apps and processes by how much of their memory is out of RAM, most first.
pub fn holders(limit: usize) -> Vec<SwapHolder> {
    let ancestry = ancestry();
    let mut groups: HashMap<String, SwapHolder> = HashMap::new();
    for process in own_processes() {
        let bundle = app_bundle(&process.path).map(str::to_string);
        let key = bundle.clone().unwrap_or_else(|| format!("{}#{}", process.path, process.pid));
        let holder = groups.entry(key).or_insert_with(|| SwapHolder {
            name: Path::new(bundle.as_deref().unwrap_or(&process.path))
                .file_name()
                .map(|name| name.to_string_lossy().trim_end_matches(".app").to_string())
                .unwrap_or_default(),
            path: bundle.clone().unwrap_or_else(|| process.path.clone()),
            pid: None,
            ..SwapHolder::default()
        });
        holder.processes += 1;
        holder.memory_bytes += process.footprint;
        holder.out_of_ram_bytes += process.footprint.saturating_sub(process.resident);
        // The app's own process, not a helper: the one in Contents/MacOS.
        let main = match &bundle {
            Some(bundle) => process.path.starts_with(&format!("{}/Contents/MacOS/", bundle)),
            None => true,
        };
        if main && holder.pid.is_none() {
            holder.pid = Some(process.pid);
        }
        if holder.protected.is_none() {
            holder.protected = protection(&process.path, process.pid, &ancestry);
        }
    }
    let mut list: Vec<SwapHolder> = groups.into_values().filter(|holder| holder.out_of_ram_bytes >= 1_048_576).collect();
    list.sort_by(|lhs, rhs| rhs.out_of_ram_bytes.cmp(&lhs.out_of_ram_bytes).then_with(|| lhs.name.cmp(&rhs.name)));
    list.truncate(limit);
    list
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "result")]
pub enum QuitResult {
    /// It has exited.
    Quit,
    /// It was asked to quit but is still open, often asking to save a document.
    StillRunning,
    Refused { reason: String },
    NotFound,
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuitOutcome {
    pub pid: i32,
    pub name: String,
    #[serde(flatten)]
    pub result: QuitResult,
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 || *libc::__error() == libc::EPERM }
}

type SendIdI32 = unsafe extern "C" fn(*mut c_void, *mut c_void, i32) -> *mut c_void;
type SendBool = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i8;

/// Asks an app to quit as Quit in its menu does, so it can ask to save first;
/// `force` is Force Quit. AppKit is loaded here, not at launch, so the other
/// commands do not pay for it. None when the pid is not an app.
fn quit_app(pid: i32, force: bool) -> Option<bool> {
    unsafe {
        let appkit = libc::dlopen(c"/System/Library/Frameworks/AppKit.framework/AppKit".as_ptr(), libc::RTLD_LAZY);
        if appkit.is_null() {
            return None;
        }
        let pool = objc_autoreleasePoolPush();
        let class = objc_getClass(c"NSRunningApplication".as_ptr());
        let lookup: SendIdI32 = std::mem::transmute(objc_msgSend as *const ());
        let app = if class.is_null() { std::ptr::null_mut() } else { lookup(class, selector("runningApplicationWithProcessIdentifier:"), pid) };
        let sent = (!app.is_null()).then(|| {
            let send: SendBool = std::mem::transmute(objc_msgSend as *const ());
            send(app, selector(if force { "forceTerminate" } else { "terminate" })) != 0
        });
        objc_autoreleasePoolPop(pool);
        sent
    }
}

/// Quits what holds the memory: an app through AppKit, any other process with
/// SIGTERM (SIGKILL when forced). It waits up to `wait` for it to exit.
pub fn quit(pid: i32, force: bool, wait: Duration) -> QuitOutcome {
    let Some(path) = process_path(pid) else {
        return QuitOutcome { pid, name: String::new(), result: QuitResult::NotFound };
    };
    let name = Path::new(app_bundle(&path).unwrap_or(&path))
        .file_name()
        .map(|name| name.to_string_lossy().trim_end_matches(".app").to_string())
        .unwrap_or_default();
    let outcome = |result| QuitOutcome { pid, name: name.clone(), result };
    if bsd_info(pid).map_or(true, |info| info.pbi_uid != unsafe { libc::getuid() }) {
        return outcome(QuitResult::Refused { reason: "belongs to another user".to_string() });
    }
    if let Some(reason) = protection(&path, pid, &ancestry()) {
        return outcome(QuitResult::Refused { reason });
    }
    let sent = match quit_app(pid, force) {
        Some(sent) => sent,
        None => unsafe { libc::kill(pid, if force { libc::SIGKILL } else { libc::SIGTERM }) == 0 },
    };
    if !sent {
        return outcome(QuitResult::Failed { reason: "the request to quit was not accepted".to_string() });
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if !alive(pid) {
            return outcome(QuitResult::Quit);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    outcome(if alive(pid) { QuitResult::StillRunning } else { QuitResult::Quit })
}

/// The name a holder is shown under, for matching `--quit Name`.
pub fn matches(holder: &SwapHolder, wanted: &str) -> bool {
    holder.name.eq_ignore_ascii_case(wanted) || holder.pid.map_or(false, |pid| pid.to_string() == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_group_by_their_outermost_bundle() {
        assert_eq!(app_bundle("/Applications/Google Chrome.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper"), Some("/Applications/Google Chrome.app"));
        assert_eq!(app_bundle("/opt/homebrew/bin/node"), None);
    }

    #[test]
    fn macos_is_protected_but_apples_apps_are_not() {
        let none: [i32; 0] = [];
        assert!(ancestry().len() >= 2, "{:?}", ancestry());
        assert_eq!(protection("/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder", 10, &none).as_deref(), Some("part of macOS"));
        assert_eq!(protection("/usr/sbin/cfprefsd", 10, &none).as_deref(), Some("part of macOS"));
        assert_eq!(protection("/System/Applications/Utilities/Activity Monitor.app/Contents/MacOS/Activity Monitor", 10, &none), None);
        assert_eq!(protection("/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari", 10, &none), None);
        assert_eq!(protection("/Applications/MacLean.app/Contents/MacOS/MacLeanApp", 10, &none).as_deref(), Some("MacLean itself"));
        assert_eq!(protection("/Applications/Slack.app/Contents/MacOS/Slack", 10, &[10]).as_deref(), Some("runs this request"));
        assert_eq!(protection("/Applications/Slack.app/Contents/MacOS/Slack", 10, &none), None);
    }

    #[test]
    fn this_process_and_its_parents_cannot_be_quit() {
        let me = std::process::id() as i32;
        let outcome = quit(me, false, Duration::from_millis(10));
        assert!(matches!(outcome.result, QuitResult::Refused { .. }), "{:?}", outcome);
        assert!(alive(me));
    }

    /// A process of the person's own outside any app is stopped with SIGTERM.
    #[test]
    fn a_plain_process_is_quit_with_sigterm() {
        let folder = std::env::temp_dir().join(format!("maclean-swap-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let sleeper = folder.join("sleep");
        std::fs::copy("/bin/sleep", &sleeper).unwrap();
        let mut child = std::process::Command::new(&sleeper).arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let reaper = std::thread::spawn(move || child.wait());
        let outcome = quit(pid, false, Duration::from_secs(5));
        let _ = reaper.join();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(outcome.result, QuitResult::Quit, "{:?}", outcome);
        assert_eq!(outcome.name, "sleep");
    }

    #[test]
    fn live_usage_and_holders_are_plausible() {
        let usage = usage();
        assert!(usage.used_bytes <= usage.total_bytes);
        let holders = holders(50);
        assert!(holders.windows(2).all(|pair| pair[0].out_of_ram_bytes >= pair[1].out_of_ram_bytes));
        assert!(holders.iter().all(|holder| holder.out_of_ram_bytes <= holder.memory_bytes));
    }
}
