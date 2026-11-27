//! Administrator rights and the sudo_local / Touch ID configuration.
//!
//! Every command that needs root goes through this module. Rights are asked for
//! at most once per run: `sudo -v` runs once, a background thread keeps the
//! timestamp alive until the command ends, and nothing here ever reads, stores
//! or prints a password.

use maclean_core::process_runner::{self, ProcessResult};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub type Runner = dyn Fn(&str, &[String]) -> ProcessResult + Send + Sync;

pub const PAM_TID_LINE: &str = "auth       sufficient     pam_tid.so";
pub const DEFAULT_SUDO_LOCAL_HEADER: &str =
    "# sudo_local: local config file which survives system update and is included for sudo";

pub fn system_runner() -> Arc<Runner> {
    Arc::new(|program: &str, args: &[String]| {
        process_runner::run(program, args, Duration::from_secs(600))
    })
}

fn non_interactive(program: &str) -> Vec<String> {
    vec![program.to_string(), "-n".to_string(), "-v".to_string()]
}

/// Keeps a validated sudo timestamp alive for the life of the command.
///
/// It only ever runs `sudo -n -v`, so a lapsed timestamp makes it stop instead
/// of showing a password prompt behind the command's output.
struct Keepalive {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Keepalive {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct Auth {
    program: String,
    runner: Arc<Runner>,
    interval: Duration,
    established: bool,
    keepalive: Option<Keepalive>,
}

impl Default for Auth {
    fn default() -> Self {
        Auth::new()
    }
}

impl Auth {
    pub fn new() -> Auth {
        Auth {
            program: "sudo".to_string(),
            runner: system_runner(),
            interval: Duration::from_secs(50),
            established: false,
            keepalive: None,
        }
    }

    #[cfg(test)]
    pub fn with_runner(program: &str, runner: Arc<Runner>, interval: Duration) -> Auth {
        Auth {
            program: program.to_string(),
            runner,
            interval,
            established: false,
            keepalive: None,
        }
    }

    #[cfg(test)]
    pub fn established(&self) -> bool {
        self.established
    }

    /// True when `sudo -n` works, i.e. a valid timestamp is already cached.
    pub fn has_session(&self) -> bool {
        (self.runner)(&self.program, &non_interactive(&self.program)).status == 0
    }

    /// Validates rights once. A second call in the same run never prompts.
    pub fn establish(&mut self) -> Result<(), String> {
        if self.established {
            return Ok(());
        }
        if !self.has_session() {
            let result = (self.runner)(&self.program, &["-v".to_string()]);
            if result.status != 0 {
                let detail = result.stderr.trim();
                return Err(if detail.is_empty() {
                    "administrator rights were refused".to_string()
                } else {
                    format!("administrator rights were refused: {}", detail)
                });
            }
        }
        self.established = true;
        self.keepalive = Some(self.spawn_keepalive());
        Ok(())
    }

    fn spawn_keepalive(&self) -> Keepalive {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let runner = Arc::clone(&self.runner);
        let program = self.program.clone();
        let interval = self.interval;
        let handle = thread::spawn(move || {
            let tick = Duration::from_millis(250);
            let mut waited = Duration::from_secs(0);
            while !flag.load(Ordering::Relaxed) {
                thread::sleep(tick);
                waited += tick;
                if waited < interval {
                    continue;
                }
                waited = Duration::from_secs(0);
                if (runner)(&program, &non_interactive(&program)).status != 0 {
                    break;
                }
            }
        });
        Keepalive {
            stop,
            handle: Some(handle),
        }
    }
}

/// True when this process was started by our own elevation path.
pub fn is_elevated_child() -> bool {
    std::env::var("MACLEAN_ELEVATED").as_deref() == Ok("1")
}

/// Runs `maclean <argv>` once with root rights and returns its exit status.
///
/// The parent keeps the sudo timestamp alive until the child has finished, so
/// one prompt covers the whole command. Never call this from the child itself.
pub fn run_elevated(argv: &[String]) -> Result<i32, String> {
    if is_elevated_child() {
        return Err("already running with administrator rights".to_string());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut auth = Auth::new();
    auth.establish()?;

    let mut args: Vec<String> = vec![
        "-n".to_string(),
        "--".to_string(),
        executable.to_string_lossy().into_owned(),
    ];
    args.extend(argv.iter().cloned());
    let result = process_runner::run("sudo", &args, Duration::from_secs(3600));
    if result.status != 0 && !result.stderr.trim().is_empty() {
        eprint!("{}", result.stderr);
    }
    drop(auth);
    Ok(result.status)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PamPaths {
    pub sudo: PathBuf,
    pub sudo_local: PathBuf,
    pub template: PathBuf,
}

impl PamPaths {
    pub fn system() -> PamPaths {
        PamPaths {
            sudo: PathBuf::from("/etc/pam.d/sudo"),
            sudo_local: PathBuf::from("/etc/pam.d/sudo_local"),
            template: PathBuf::from("/etc/pam.d/sudo_local.template"),
        }
    }

    pub fn in_directory(directory: &Path) -> PamPaths {
        PamPaths {
            sudo: directory.join("sudo"),
            sudo_local: directory.join("sudo_local"),
            template: directory.join("sudo_local.template"),
        }
    }
}

/// A line enables Touch ID only when `pam_tid.so` appears before any comment.
pub fn pam_enables_touch_id(content: &str) -> bool {
    content.lines().any(|line| {
        let Some(index) = line.find("pam_tid.so") else {
            return false;
        };
        !line[..index].contains('#')
    })
}

pub fn read_optional(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TouchIdStatus {
    pub supported: bool,
    pub sudo_local_exists: bool,
    pub enabled_in_sudo_local: bool,
    pub enabled_in_sudo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Enable,
    Disable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub direction: Direction,
    pub path: PathBuf,
    pub line: String,
    /// None means the file is already in the requested state.
    pub content: Option<String>,
    pub backup: Option<PathBuf>,
}

impl Plan {
    pub fn already_in_state(&self) -> bool {
        self.content.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
}

pub struct TouchId<'a> {
    pub paths: PamPaths,
    pub privileged: &'a Privileged<'a>,
    pub supported: bool,
}

impl<'a> TouchId<'a> {
    pub fn status(&self) -> TouchIdStatus {
        let local = read_optional(&self.paths.sudo_local);
        let sudo = read_optional(&self.paths.sudo);
        TouchIdStatus {
            supported: self.supported,
            sudo_local_exists: self.paths.sudo_local.is_file(),
            enabled_in_sudo_local: local
                .as_deref()
                .map(pam_enables_touch_id)
                .unwrap_or(false),
            enabled_in_sudo: sudo.as_deref().map(pam_enables_touch_id).unwrap_or(false),
        }
    }

    /// Builds the change without touching anything.
    pub fn plan(&self, direction: Direction) -> Plan {
        let existing = read_optional(&self.paths.sudo_local);
        let current = existing.clone().unwrap_or_default();
        let enabled = pam_enables_touch_id(&current);
        let path = self.paths.sudo_local.clone();

        let unchanged = Plan {
            direction,
            path: path.clone(),
            line: PAM_TID_LINE.to_string(),
            content: None,
            backup: None,
        };

        match direction {
            Direction::Enable => {
                if enabled {
                    return unchanged;
                }
                let base = match existing {
                    Some(text) => ensure_trailing_newline(text),
                    None => self.initial_content(),
                };
                let content = match commented_tid_index(&base) {
                    Some(index) => {
                        let mut lines: Vec<String> =
                            base.lines().map(|line| line.to_string()).collect();
                        lines[index] = PAM_TID_LINE.to_string();
                        ensure_trailing_newline(lines.join("\n"))
                    }
                    None => format!("{}{}\n", base, PAM_TID_LINE),
                };
                Plan {
                    direction,
                    path: path.clone(),
                    line: PAM_TID_LINE.to_string(),
                    content: Some(content),
                    backup: self.backup_for(direction),
                }
            }
            Direction::Disable => {
                if !enabled {
                    return unchanged;
                }
                let content = remove_active_tid_lines(&current);
                Plan {
                    direction,
                    path: path.clone(),
                    line: PAM_TID_LINE.to_string(),
                    content: Some(content),
                    backup: self.backup_for(direction),
                }
            }
        }
    }

    fn backup_for(&self, direction: Direction) -> Option<PathBuf> {
        if direction != Direction::Enable || !self.paths.sudo_local.is_file() {
            return None;
        }
        let backup = self.paths.sudo_local.with_extension("maclean-backup");
        if backup.exists() {
            None
        } else {
            Some(backup)
        }
    }

    /// Seeds a missing file from the system template when it is readable.
    fn initial_content(&self) -> String {
        match read_optional(&self.paths.template) {
            Some(template) if !template.trim().is_empty() => ensure_trailing_newline(template),
            _ => format!("{}\n", DEFAULT_SUDO_LOCAL_HEADER),
        }
    }

    /// Writes the planned content. Only `sudo_local` is ever written.
    pub fn apply(&self, plan: &Plan) -> Result<Applied, String> {
        let Some(content) = plan.content.as_deref() else {
            return Ok(Applied {
                path: plan.path.clone(),
                backup: None,
            });
        };
        if plan.path != self.paths.sudo_local {
            return Err("refusing to write outside sudo_local".to_string());
        }

        if let Some(backup) = &plan.backup {
            let args = vec![
                "cp".to_string(),
                "-p".to_string(),
                plan.path.to_string_lossy().into_owned(),
                backup.to_string_lossy().into_owned(),
            ];
            let result = self.privileged.run(&args);
            if result.status != 0 {
                return Err(format!(
                    "could not back up {}: {}",
                    plan.path.to_string_lossy(),
                    result.stderr.trim()
                ));
            }
        }

        let staging = staging_file(content)?;
        let args = vec![
            "install".to_string(),
            "-m".to_string(),
            "444".to_string(),
            "-o".to_string(),
            "root".to_string(),
            "-g".to_string(),
            "wheel".to_string(),
            staging.to_string_lossy().into_owned(),
            plan.path.to_string_lossy().into_owned(),
        ];
        let result = self.privileged.run(&args);
        let _ = fs::remove_file(&staging);
        if result.status != 0 {
            return Err(format!(
                "could not write {}: {}",
                plan.path.to_string_lossy(),
                result.stderr.trim()
            ));
        }
        Ok(Applied {
            path: plan.path.clone(),
            backup: plan.backup.clone(),
        })
    }
}

/// A privileged command: program plus any fixed prefix, run through the runner.
pub struct Privileged<'a> {
    pub program: String,
    pub prefix: Vec<String>,
    pub runner: &'a Runner,
}

impl<'a> Privileged<'a> {
    pub fn sudo(runner: &'a Runner) -> Privileged<'a> {
        Privileged {
            program: "sudo".to_string(),
            prefix: vec!["-n".to_string()],
            runner,
        }
    }

    /// Runs each command directly. Used when the engine already runs as root,
    /// e.g. the app's administrator bridge executing `touchid enable`.
    pub fn direct(runner: &'a Runner) -> Privileged<'a> {
        Privileged {
            program: String::new(),
            prefix: Vec::new(),
            runner,
        }
    }

    pub fn run(&self, argv: &[String]) -> ProcessResult {
        if self.program.is_empty() {
            let Some(program) = argv.first() else {
                return ProcessResult {
                    status: -1,
                    stdout: String::new(),
                    stderr: "no command".to_string(),
                    timed_out: false,
                };
            };
            return (self.runner)(program, &argv[1..]);
        }
        let mut all = self.prefix.clone();
        all.extend(argv.iter().cloned());
        (self.runner)(&self.program, &all)
    }
}

fn staging_file(content: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "maclean-sudo-local-{}-{}",
        std::process::id(),
        sequence
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| error.to_string())?;
    file.write_all(content.as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(path)
}

fn ensure_trailing_newline(mut text: String) -> String {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn commented_tid_index(content: &str) -> Option<usize> {
    content.lines().position(|line| {
        line.find("pam_tid.so")
            .map(|index| line[..index].contains('#'))
            .unwrap_or(false)
    })
}

fn remove_active_tid_lines(content: &str) -> String {
    let kept: Vec<&str> = content
        .lines()
        .filter(|line| {
            let Some(index) = line.find("pam_tid.so") else {
                return true;
            };
            line[..index].contains('#')
        })
        .collect();
    ensure_trailing_newline(kept.join("\n"))
}

/// Whether this Mac can use Touch ID for sudo.
pub fn hardware_supports_touch_id(runner: &Runner) -> bool {
    let probe = (runner)("/usr/bin/bioutil", &["-r".to_string()]);
    if probe.status == 0 && probe.stdout.contains("Touch ID") {
        return true;
    }
    // Apple silicon Macs all ship a Touch ID sensor; Intel ones need the probe.
    let arch = (runner)(
        "/usr/bin/uname",
        &["-m".to_string()],
    );
    arch.status == 0 && arch.stdout.trim() == "arm64"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn fake_result(status: i32, stdout: &str) -> ProcessResult {
        ProcessResult {
            status,
            stdout: stdout.to_string(),
            stderr: String::new(),
            timed_out: false,
        }
    }

    struct Fake {
        calls: Mutex<Vec<Vec<String>>>,
        session: Mutex<bool>,
        status: i32,
    }

    impl Fake {
        fn new(session: bool, status: i32) -> Arc<Fake> {
            Arc::new(Fake {
                calls: Mutex::new(Vec::new()),
                session: Mutex::new(session),
                status,
            })
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    fn runner_for(fake: Arc<Fake>) -> Arc<Runner> {
        Arc::new(move |program: &str, args: &[String]| {
            let mut call = vec![program.to_string()];
            call.extend(args.iter().cloned());
            fake.calls.lock().unwrap().push(call);
            if args.iter().any(|arg| arg == "-n") {
                return if *fake.session.lock().unwrap() {
                    fake_result(0, "")
                } else {
                    fake_result(1, "")
                };
            }
            if args.iter().any(|arg| arg == "-v") {
                *fake.session.lock().unwrap() = true;
                return fake_result(fake.status, "");
            }
            fake_result(0, "")
        })
    }

    #[test]
    fn authenticates_at_most_once_per_run() {
        let fake = Fake::new(false, 0);
        let runner = runner_for(Arc::clone(&fake));
        let mut auth = Auth::with_runner("sudo", runner, Duration::from_millis(50));
        assert!(!auth.has_session());
        auth.establish().unwrap();
        assert!(auth.established());
        auth.establish().unwrap();
        let prompts = fake
            .calls()
            .iter()
            .filter(|call| call.iter().any(|arg| arg == "-v" && !call.contains(&"-n".to_string())))
            .count();
        assert_eq!(prompts, 1);
    }

    #[test]
    fn adopts_an_existing_session_without_prompting() {
        let fake = Fake::new(true, 0);
        let runner = runner_for(Arc::clone(&fake));
        let mut auth = Auth::with_runner("sudo", runner, Duration::from_millis(50));
        auth.establish().unwrap();
        let prompts = fake
            .calls()
            .iter()
            .filter(|call| !call.contains(&"-n".to_string()))
            .count();
        assert_eq!(prompts, 0);
    }

    #[test]
    fn refused_rights_are_reported_once() {
        let fake = Fake::new(false, 1);
        let runner = runner_for(Arc::clone(&fake));
        let mut auth = Auth::with_runner("sudo", runner, Duration::from_millis(50));
        assert!(auth.establish().is_err());
        assert!(!auth.established());
    }

    #[test]
    fn comments_do_not_enable_touch_id() {
        assert!(!pam_enables_touch_id("#auth sufficient pam_tid.so\n"));
        assert!(pam_enables_touch_id("auth sufficient pam_tid.so\n"));
        assert!(pam_enables_touch_id(
            "auth sufficient pam_smartcard.so\nauth sufficient pam_tid.so # local\n"
        ));
    }

    struct Pam {
        directory: tempfile::TempDir,
        calls: Mutex<Vec<Vec<String>>>,
        fail_install: bool,
    }

    impl Pam {
        fn new() -> Arc<Pam> {
            Arc::new(Pam {
                directory: tempfile::tempdir().unwrap(),
                calls: Mutex::new(Vec::new()),
                fail_install: false,
            })
        }

        fn paths(&self) -> PamPaths {
            PamPaths::in_directory(self.directory.path())
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    /// Emulates `sudo install`, so writes land in the temp directory and the
    /// real /etc/pam.d is never touched.
    fn pam_runner(pam: Arc<Pam>) -> Arc<Runner> {
        Arc::new(move |program: &str, args: &[String]| {
            let mut call = vec![program.to_string()];
            call.extend(args.iter().cloned());
            pam.calls.lock().unwrap().push(call);
            let after_prefix: Vec<&String> = args
                .iter()
                .skip_while(|value| value.starts_with('-'))
                .collect();
            if after_prefix.first().map(|value| *value == "cp").unwrap_or(false) {
                let parts: Vec<&&String> = after_prefix
                    .iter()
                    .skip(1)
                    .filter(|value| !value.starts_with('-'))
                    .collect();
                if parts.len() == 2 {
                    fs::copy(parts[0], parts[1]).unwrap();
                }
                return fake_result(0, "");
            }
            if after_prefix.first().map(|value| *value == "install").unwrap_or(false) {
                if pam.fail_install {
                    return fake_result(1, "");
                }
                let Some(destination) = args.last() else {
                    return fake_result(1, "");
                };
                let source = &args[args.len() - 2];
                // `install` replaces the destination, so read then write rather
                // than copy (which refuses an existing target).
                let bytes = fs::read(source).unwrap();
                fs::write(destination, bytes).unwrap();
                return fake_result(0, "");
            }
            fake_result(0, "")
        })
    }

    fn write(directory: &std::path::Path, name: &str, text: &str) {
        fs::write(directory.join(name), text).unwrap();
    }

    fn fixture() -> (Arc<Pam>, Arc<Runner>) {
        let pam = Pam::new();
        let runner = pam_runner(Arc::clone(&pam));
        (pam, runner)
    }

    #[test]
    fn status_reports_a_missing_file_without_writing() {
        let (pam, runner) = fixture();
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        let status = touchid.status();
        assert!(status.supported);
        assert!(!status.sudo_local_exists);
        assert!(!status.enabled_in_sudo_local);
        assert!(!status.enabled_in_sudo);
        assert!(pam.calls().is_empty());
    }

    #[test]
    fn enable_writes_only_sudo_local_and_keeps_a_backup() {
        let (pam, runner) = fixture();
        write(pam.directory.path(), "sudo_local", "auth sufficient pam_other.so\n");
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        let plan = touchid.plan(Direction::Enable);
        assert!(!plan.already_in_state());
        let backup = plan.backup.clone().expect("a backup is planned");
        touchid.apply(&plan).unwrap();

        let content = fs::read_to_string(pam.paths().sudo_local).unwrap();
        assert!(pam_enables_touch_id(&content));
        assert!(content.contains("pam_other.so"));
        assert!(backup.exists(), "the backup was not written");
        for call in pam.calls() {
            assert!(!call.iter().any(|value| value == "/etc/pam.d/sudo"));
        }
    }

    #[test]
    fn enable_is_idempotent() {
        let (pam, runner) = fixture();
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        touchid.apply(&touchid.plan(Direction::Enable)).unwrap();
        let before = fs::read_to_string(pam.paths().sudo_local).unwrap();
        let second = touchid.plan(Direction::Enable);
        assert!(second.already_in_state());
        let calls_before = pam.calls().len();
        touchid.apply(&second).unwrap();
        assert_eq!(pam.calls().len(), calls_before);
        let after = fs::read_to_string(pam.paths().sudo_local).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn enable_uncomments_an_existing_commented_line() {
        let (pam, runner) = fixture();
        write(
            pam.directory.path(),
            "sudo_local",
            "# sudo_local\nauth sufficient pam_other.so\n#auth       sufficient     pam_tid.so\n",
        );
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        touchid.apply(&touchid.plan(Direction::Enable)).unwrap();
        let content = fs::read_to_string(pam.paths().sudo_local).unwrap();
        assert!(pam_enables_touch_id(&content));
        assert_eq!(content.matches("pam_tid.so").count(), 1);
        assert!(content.contains("pam_other.so"));
    }

    #[test]
    fn disable_removes_only_the_active_line() {
        let (pam, runner) = fixture();
        write(
            pam.directory.path(),
            "sudo_local",
            "auth sufficient pam_other.so\nauth       sufficient     pam_tid.so\n",
        );
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        let plan = touchid.plan(Direction::Disable);
        assert!(!plan.already_in_state());
        touchid.apply(&plan).unwrap();
        let content = fs::read_to_string(pam.paths().sudo_local).unwrap();
        assert!(!pam_enables_touch_id(&content));
        assert!(content.contains("pam_other.so"));
    }

    #[test]
    fn disable_when_absent_is_a_no_op() {
        let (pam, runner) = fixture();
        write(pam.directory.path(), "sudo_local", "auth sufficient pam_other.so\n");
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        assert!(touchid.plan(Direction::Disable).already_in_state());
        assert!(pam.calls().is_empty());
    }

    #[test]
    fn a_missing_file_is_created_from_the_template() {
        let (pam, runner) = fixture();
        write(
            pam.directory.path(),
            "sudo_local.template",
            "# template comment\nauth sufficient pam_other.so\n",
        );
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        touchid.apply(&touchid.plan(Direction::Enable)).unwrap();
        let content = fs::read_to_string(pam.paths().sudo_local).unwrap();
        assert!(content.starts_with("# template comment"));
        assert!(content.contains("pam_other.so"));
        assert!(pam_enables_touch_id(&content));
    }

    #[test]
    fn a_failed_install_is_reported_and_changes_nothing() {
        let pam = Arc::new(Pam {
            directory: tempfile::tempdir().unwrap(),
            calls: Mutex::new(Vec::new()),
            fail_install: true,
        });
        let runner = pam_runner(Arc::clone(&pam));
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        let error = touchid.apply(&touchid.plan(Direction::Enable)).unwrap_err();
        assert!(error.contains("could not write"));
        assert!(!pam.paths().sudo_local.exists());
    }

    #[test]
    fn status_reports_the_legacy_location() {
        let (pam, runner) = fixture();
        write(pam.directory.path(), "sudo", "auth sufficient pam_tid.so\n");
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        let status = touchid.status();
        assert!(status.enabled_in_sudo);
        assert!(!status.enabled_in_sudo_local);
    }

    #[test]
    fn a_plan_never_targets_the_legacy_sudo_file() {
        let (pam, runner) = fixture();
        let privileged = Privileged::sudo(runner.as_ref());
        let touchid = TouchId {
            paths: pam.paths(),
            privileged: &privileged,
            supported: true,
        };
        for direction in [Direction::Enable, Direction::Disable] {
            let plan = touchid.plan(direction);
            assert_eq!(plan.path, pam.paths().sudo_local);
        }
    }
}
