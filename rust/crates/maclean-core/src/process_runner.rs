use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct ProcessResult {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn output_paths() -> (PathBuf, PathBuf) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let unique = format!(
        "maclean-process-{}-{}-{}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let base = std::env::temp_dir().join(unique);
    let mut out = base.clone().into_os_string();
    out.push(".out");
    let mut err = base.into_os_string();
    err.push(".err");
    (PathBuf::from(out), PathBuf::from(err))
}

fn create_output(path: &PathBuf) -> Option<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .ok()
}

fn read_text(path: &PathBuf) -> String {
    let mut data = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let _ = file.read_to_end(&mut data);
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn status_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

/// How long `stop` waits after each signal.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Polls for the child's exit for up to `grace`.
fn exited_within(child: &mut std::process::Child, grace: Duration) -> Option<Option<ExitStatus>> {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(Some(status)),
            Err(_) => return Some(None),
            Ok(None) if Instant::now() >= deadline => return None,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// SIGTERM, then SIGKILL. Both waits are bounded: a process stuck in the
/// kernel (diskutil on a damaged APFS volume) ignores even SIGKILL until the
/// kernel lets it go, and waiting for it then would hang the caller with no
/// limit at all. Such a child is reaped by a background thread instead.
fn stop(mut child: std::process::Child) -> Option<ExitStatus> {
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    if let Some(status) = exited_within(&mut child, STOP_GRACE) {
        return status;
    }
    let _ = child.kill();
    if let Some(status) = exited_within(&mut child, STOP_GRACE) {
        return status;
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    None
}

/// Runs an executable with a timeout, capturing output the same way the Swift
/// backend does: output goes to private temporary files, the child gets SIGTERM
/// when the deadline passes, and the files are removed afterwards.
pub fn run(executable: &str, arguments: &[String], timeout: Duration) -> ProcessResult {
    run_with_env(executable, arguments, &[], timeout)
}

/// `run`, with variables for the child. Homebrew needs its own environment
/// (no auto-update, no analytics, plain output) while the rest of the app
/// should inherit the caller's environment.
pub fn run_with_env(
    executable: &str,
    arguments: &[String],
    environment: &[(&str, &str)],
    timeout: Duration,
) -> ProcessResult {
    let (stdout_path, stderr_path) = output_paths();
    let (stdout_file, stderr_file) =
        match (create_output(&stdout_path), create_output(&stderr_path)) {
            (Some(out), Some(err)) => (out, err),
            _ => {
                return ProcessResult {
                    status: -1,
                    stdout: String::new(),
                    stderr: "could not create process output files".to_string(),
                    timed_out: false,
                }
            }
        };

    let mut command = Command::new(executable);
    command.args(arguments);
    for (key, value) in environment {
        command.env(key, value);
    }
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn();

    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_file(&stdout_path);
            let _ = fs::remove_file(&stderr_path);
            return ProcessResult {
                status: -1,
                stdout: String::new(),
                stderr: error.to_string(),
                timed_out: false,
            };
        }
    };

    let deadline = Instant::now() + timeout;
    let mut finished: Option<ExitStatus> = None;
    let mut timed_out = false;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                finished = Some(status);
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }

    if finished.is_none() {
        finished = stop(child);
        timed_out = true;
    }

    let status = match finished {
        Some(status) if !(timed_out && status.signal().is_some()) => status_code(status),
        _ => -1,
    };

    let stdout = read_text(&stdout_path);
    let stderr = read_text(&stderr_path);
    let _ = fs::remove_file(&stdout_path);
    let _ = fs::remove_file(&stderr_path);

    ProcessResult {
        status,
        stdout,
        stderr,
        timed_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child that ignores SIGTERM is killed, and the caller gets its
    /// timeout back within the limit plus the two grace periods.
    #[test]
    fn a_child_that_ignores_sigterm_is_stopped_in_bounded_time() {
        let started = Instant::now();
        let result = run("/bin/sh", &["-c".to_string(), "trap '' TERM; exec /bin/sleep 30".to_string()], Duration::from_millis(200));
        assert!(result.timed_out);
        assert_eq!(result.status, -1);
        assert!(started.elapsed() < Duration::from_millis(200) + STOP_GRACE * 2 + Duration::from_secs(1), "{:?}", started.elapsed());
    }
}
