use serde::Serialize;
use std::collections::HashMap;
use std::ffi::{CStr, CString, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_STATE_TIMEOUT: Duration = Duration::from_millis(500);
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(300);
/// A probe that ran out of time says nothing about the index. Retry once with
/// a budget that survives a loaded machine before calling the index unhealthy.
pub const DEFAULT_PROBE_RETRY_TIMEOUT: Duration = Duration::from_millis(1500);
pub const DEFAULT_QUERY_TIMEOUT: Duration = Duration::from_secs(2);

const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
const UTF8_ENCODING: u32 = 0x0800_0100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotlightState {
    Enabled,
    Disabled,
    Unknown,
}

impl SpotlightState {
    pub fn as_str(self) -> &'static str {
        match self {
            SpotlightState::Enabled => "enabled",
            SpotlightState::Disabled => "disabled",
            SpotlightState::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryMethod {
    Auto,
    MdQuery,
    Mdfind,
}

impl QueryMethod {
    pub fn parse(value: &str) -> Option<QueryMethod> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(QueryMethod::Auto),
            "mdquery" | "metadata" => Some(QueryMethod::MdQuery),
            "mdfind" => Some(QueryMethod::Mdfind),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SpotlightConfig {
    pub mdutil: PathBuf,
    pub mdfind: PathBuf,
    pub state_timeout: Duration,
    pub probe_timeout: Duration,
    pub probe_retry_timeout: Duration,
    pub query_timeout: Duration,
    pub method: QueryMethod,
}

impl Default for SpotlightConfig {
    fn default() -> SpotlightConfig {
        SpotlightConfig {
            mdutil: PathBuf::from("mdutil"),
            mdfind: PathBuf::from("mdfind"),
            state_timeout: DEFAULT_STATE_TIMEOUT,
            probe_timeout: DEFAULT_PROBE_TIMEOUT,
            probe_retry_timeout: DEFAULT_PROBE_RETRY_TIMEOUT,
            query_timeout: DEFAULT_QUERY_TIMEOUT,
            method: QueryMethod::Auto,
        }
    }
}

impl SpotlightConfig {
    /// Tests point the tool at fake `mdutil`/`mdfind` programs so they never
    /// depend on the real Spotlight state.
    pub fn from_env() -> SpotlightConfig {
        let mut config = SpotlightConfig::default();
        if let Ok(value) = std::env::var("MACLEAN_SPOTLIGHT_MDUTIL") {
            if !value.is_empty() {
                config.mdutil = PathBuf::from(value);
            }
        }
        if let Ok(value) = std::env::var("MACLEAN_SPOTLIGHT_MDFIND") {
            if !value.is_empty() {
                config.mdfind = PathBuf::from(value);
            }
        }
        if let Ok(value) = std::env::var("MACLEAN_SPOTLIGHT_METHOD") {
            if let Some(method) = QueryMethod::parse(&value) {
                config.method = method;
            }
        }
        config
    }
}

#[derive(Clone, Debug)]
pub enum RunError {
    TimedOut,
    Unavailable(String),
    Failed { status: Option<i32>, message: String },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::TimedOut => write!(formatter, "timed out"),
            RunError::Unavailable(message) => write!(formatter, "unavailable: {}", message),
            RunError::Failed { status, message } => {
                if message.is_empty() {
                    write!(formatter, "failed with status {:?}", status)
                } else {
                    write!(formatter, "failed with status {:?}: {}", status, message)
                }
            }
        }
    }
}

pub trait CommandRunner: Send + Sync {
    fn run(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunError>;
}

#[derive(Default)]
pub struct SystemRunner;

fn drain<R: Read>(mut reader: R) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if out.len() < MAX_OUTPUT_BYTES {
                    let room = MAX_OUTPUT_BYTES - out.len();
                    let take = count.min(room);
                    out.extend_from_slice(&buffer[..take]);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    out
}

impl CommandRunner for SystemRunner {
    fn run(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunError> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                RunError::Unavailable(format!("{}: {}", program.display(), error))
            })?;
        let mut out_handle = child.stdout.take().map(|pipe| std::thread::spawn(move || drain(pipe)));
        let mut err_handle = child.stderr.take().map(|pipe| std::thread::spawn(move || drain(pipe)));
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = out_handle.take() {
                        let _ = handle.join();
                    }
                    if let Some(handle) = err_handle.take() {
                        let _ = handle.join();
                    }
                    return Err(RunError::Unavailable(error.to_string()));
                }
            }
        };
        let stdout = out_handle
            .take()
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default();
        let stderr = err_handle
            .take()
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default();
        match status {
            Some(status) if status.success() => Ok(stdout),
            Some(status) => Err(RunError::Failed {
                status: status.code(),
                message: String::from_utf8_lossy(&stderr).trim().to_string(),
            }),
            None => Err(RunError::TimedOut),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthStatus {
    pub healthy: bool,
    /// The probe ran out of time. Unlike a disabled or unknown index this says
    /// nothing about whether Spotlight can answer the real query.
    pub timed_out: bool,
    pub elapsed_seconds: f64,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct SpotlightQuery {
    pub paths: Vec<PathBuf>,
    pub threshold: i64,
    pub method: &'static str,
    pub elapsed_seconds: f64,
    pub fallback_used: bool,
}

#[derive(Clone, Debug)]
pub enum QueryError {
    TimedOut,
    Failed(String),
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QueryError::TimedOut => write!(formatter, "query timed out"),
            QueryError::Failed(message) => write!(formatter, "query failed: {}", message),
        }
    }
}

pub struct Spotlight {
    runner: Arc<dyn CommandRunner>,
    config: SpotlightConfig,
    states: Mutex<HashMap<PathBuf, SpotlightState>>,
}

impl Spotlight {
    pub fn new(runner: Arc<dyn CommandRunner>, config: SpotlightConfig) -> Spotlight {
        Spotlight {
            runner,
            config,
            states: Mutex::new(HashMap::new()),
        }
    }

    pub fn system() -> Spotlight {
        Spotlight::new(Arc::new(SystemRunner), SpotlightConfig::from_env())
    }

    pub fn config(&self) -> &SpotlightConfig {
        &self.config
    }

    /// The mount point that owns `path`; `mdutil -s` only reports state there.
    pub fn mount_point(path: &Path) -> Option<PathBuf> {
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        let result = unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) };
        if result != 0 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        let bytes = unsafe { CStr::from_ptr(info.f_mntonname.as_ptr()) }.to_bytes();
        if bytes.is_empty() {
            return None;
        }
        Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }

    pub fn state_for(&self, root: &Path) -> SpotlightState {
        let Some(mount) = Self::mount_point(root) else {
            return SpotlightState::Unknown;
        };
        if let Some(state) = self
            .states
            .lock()
            .map(|states| states.get(&mount).copied())
            .unwrap_or(None)
        {
            return state;
        }
        let args = vec![
            "-s".to_string(),
            mount.to_string_lossy().into_owned(),
        ];
        let state = match self.runner.run(&self.config.mdutil, &args, self.config.state_timeout) {
            Ok(output) => parse_mdutil_status(&String::from_utf8_lossy(&output)),
            Err(_) => SpotlightState::Unknown,
        };
        if let Ok(mut states) = self.states.lock() {
            states.insert(mount, state);
        }
        state
    }

    pub fn probe(&self, root: &Path) -> HealthStatus {
        self.probe_with(root, self.config.probe_timeout)
    }

    /// A probe with an explicit budget. Callers retry a timed-out probe with
    /// the larger `probe_retry_timeout` instead of treating it as disabled.
    pub fn probe_with(&self, root: &Path, timeout: Duration) -> HealthStatus {
        let started = Instant::now();
        let name = match probe_name(root) {
            Ok(ProbeName::Empty) => {
                return HealthStatus {
                    healthy: true,
                    timed_out: false,
                    elapsed_seconds: started.elapsed().as_secs_f64(),
                    detail: "empty root".to_string(),
                }
            }
            Ok(ProbeName::Name(name)) => name,
            Ok(ProbeName::Unusable) => {
                return HealthStatus {
                    healthy: false,
                    timed_out: false,
                    elapsed_seconds: started.elapsed().as_secs_f64(),
                    detail: "no usable probe item in root".to_string(),
                }
            }
            Err(error) => {
                return HealthStatus {
                    healthy: false,
                    timed_out: false,
                    elapsed_seconds: started.elapsed().as_secs_f64(),
                    detail: format!("cannot read root: {}", error),
                }
            }
        };
        let query = format!("kMDItemFSName == \"{}\"", escape_query(&name));
        let args = vec![
            "-onlyin".to_string(),
            root.to_string_lossy().into_owned(),
            "-count".to_string(),
            query,
        ];
        let result = self.runner.run(&self.config.mdfind, &args, timeout);
        let elapsed_seconds = started.elapsed().as_secs_f64();
        match result {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output);
                match parse_count(&text) {
                    Some(count) if count > 0 => HealthStatus {
                        healthy: true,
                        timed_out: false,
                        elapsed_seconds,
                        detail: format!("probe item matched {} time(s)", count),
                    },
                    Some(_) => HealthStatus {
                        healthy: false,
                        timed_out: false,
                        elapsed_seconds,
                        detail: "probe item not found in the index".to_string(),
                    },
                    None => HealthStatus {
                        healthy: false,
                        timed_out: false,
                        elapsed_seconds,
                        detail: format!("unexpected probe output: {}", text.trim()),
                    },
                }
            }
            Err(RunError::TimedOut) => HealthStatus {
                healthy: false,
                timed_out: true,
                elapsed_seconds,
                detail: "probe timed out".to_string(),
            },
            Err(error) => HealthStatus {
                healthy: false,
                timed_out: false,
                elapsed_seconds,
                detail: format!("probe failed: {}", error),
            },
        }
    }

    pub fn query(&self, root: &Path, threshold: i64) -> Result<SpotlightQuery, QueryError> {
        match self.config.method {
            QueryMethod::Mdfind => self.query_mdfind(root, threshold, false),
            QueryMethod::MdQuery => self.query_mdquery(root, threshold, false),
            QueryMethod::Auto => match self.query_mdquery(root, threshold, false) {
                Ok(query) => Ok(query),
                Err(first) => match self.query_mdfind(root, threshold, true) {
                    Ok(query) => Ok(query),
                    // Both paths timed out: that is a slow index, not a
                    // failure, so the caller may raise the threshold.
                    Err(QueryError::TimedOut) if matches!(first, QueryError::TimedOut) => {
                        Err(QueryError::TimedOut)
                    }
                    Err(second) => {
                        Err(QueryError::Failed(format!("MDQuery: {}; mdfind: {}", first, second)))
                    }
                },
            },
        }
    }

    /// Counts matches without listing them. Cheap enough to pick a preview
    /// threshold before the real query runs.
    pub fn count(&self, root: &Path, threshold: i64) -> Result<i64, QueryError> {
        let query = format!("kMDItemFSSize > {}", threshold);
        let args = vec![
            "-onlyin".to_string(),
            root.to_string_lossy().into_owned(),
            "-count".to_string(),
            query,
        ];
        match self
            .runner
            .run(&self.config.mdfind, &args, self.config.probe_timeout)
        {
            Ok(output) => parse_count(&String::from_utf8_lossy(&output)).ok_or_else(|| {
                QueryError::Failed("unexpected count output".to_string())
            }),
            Err(RunError::TimedOut) => Err(QueryError::TimedOut),
            Err(error) => Err(QueryError::Failed(error.to_string())),
        }
    }

    fn query_mdquery(
        &self,
        root: &Path,
        threshold: i64,
        fallback_used: bool,
    ) -> Result<SpotlightQuery, QueryError> {
        let started = Instant::now();
        let paths = mdquery::query(root, threshold, self.config.query_timeout)?;
        Ok(SpotlightQuery {
            paths,
            threshold,
            method: "mdquery",
            elapsed_seconds: started.elapsed().as_secs_f64(),
            fallback_used,
        })
    }

    fn query_mdfind(
        &self,
        root: &Path,
        threshold: i64,
        fallback_used: bool,
    ) -> Result<SpotlightQuery, QueryError> {
        let started = Instant::now();
        let query = format!("kMDItemFSSize > {}", threshold);
        let args = vec![
            "-onlyin".to_string(),
            root.to_string_lossy().into_owned(),
            "-0".to_string(),
            query,
        ];
        match self.runner.run(&self.config.mdfind, &args, self.config.query_timeout) {
            Ok(output) => Ok(SpotlightQuery {
                paths: split_nul(&output),
                threshold,
                method: "mdfind",
                elapsed_seconds: started.elapsed().as_secs_f64(),
                fallback_used,
            }),
            Err(RunError::TimedOut) => Err(QueryError::TimedOut),
            Err(error) => Err(QueryError::Failed(error.to_string())),
        }
    }
}

pub fn parse_mdutil_status(text: &str) -> SpotlightState {
    let lower = text.to_ascii_lowercase();
    if lower.contains("unknown indexing state") || lower.contains("error") {
        return SpotlightState::Unknown;
    }
    let mut state = SpotlightState::Unknown;
    for line in lower.lines() {
        let line = line.trim();
        if line.contains("indexing disabled")
            || line.contains("indexing and searching disabled")
            || line.contains("indexing is disabled")
        {
            state = SpotlightState::Disabled;
        } else if line.contains("indexing enabled")
            || line.contains("indexing and searching enabled")
            || line.contains("indexing is enabled")
            // macOS reports this on some data volumes whose index can still
            // answer queries; the health probe decides whether it is usable.
            || line.contains("index is read-only")
            || line.contains("index is read only")
        {
            state = SpotlightState::Enabled;
        }
    }
    state
}

enum ProbeName {
    Empty,
    Name(String),
    Unusable,
}

fn probe_name(root: &Path) -> std::io::Result<ProbeName> {
    let entries = std::fs::read_dir(root)?;
    let mut any = false;
    let mut fallback = None;
    for entry in entries.flatten() {
        any = true;
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        if text.starts_with("._") || text.contains('\n') || text.contains('\r') {
            continue;
        }
        if text.starts_with('.') {
            if fallback.is_none() {
                fallback = Some(text.to_string());
            }
            continue;
        }
        return Ok(ProbeName::Name(text.to_string()));
    }
    if !any {
        return Ok(ProbeName::Empty);
    }
    match fallback {
        Some(name) => Ok(ProbeName::Name(name)),
        None => Ok(ProbeName::Unusable),
    }
}

fn escape_query(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character == '\\' || character == '"' {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn parse_count(text: &str) -> Option<i64> {
    text.lines()
        .find_map(|line| line.trim().parse::<i64>().ok())
}

fn split_nul(bytes: &[u8]) -> Vec<PathBuf> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| PathBuf::from(OsString::from_vec(part.to_vec())))
        .collect()
}

mod mdquery {
    use super::{QueryError, UTF8_ENCODING};
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::sync::{Mutex, MutexGuard};
    use std::time::Duration;

    type CFTypeRef = *const std::ffi::c_void;
    type CFStringRef = *const std::ffi::c_void;
    type CFArrayRef = *const std::ffi::c_void;
    type CFAllocatorRef = *const std::ffi::c_void;
    type MDQueryRef = *mut std::ffi::c_void;
    type MDItemRef = *const std::ffi::c_void;
    type CFIndex = isize;
    type Boolean = u8;

    const SYNCHRONOUS: u64 = 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(
            allocator: CFAllocatorRef,
            bytes: *const u8,
            length: CFIndex,
            encoding: u32,
            external: Boolean,
        ) -> CFStringRef;
        fn CFStringGetLength(string: CFStringRef) -> CFIndex;
        fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
        fn CFStringGetCString(
            string: CFStringRef,
            buffer: *mut std::ffi::c_char,
            buffer_size: CFIndex,
            encoding: u32,
        ) -> bool;
        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const CFTypeRef,
            count: CFIndex,
            callbacks: *const std::ffi::c_void,
        ) -> CFArrayRef;
        fn CFRelease(value: CFTypeRef);
        static kCFTypeArrayCallBacks: u8;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn MDQueryCreate(
            allocator: CFAllocatorRef,
            query: CFStringRef,
            value_list: CFArrayRef,
            sorting: CFArrayRef,
        ) -> MDQueryRef;
        fn MDQuerySetSearchScope(query: MDQueryRef, scope: CFArrayRef, options: u32);
        fn MDQueryExecute(query: MDQueryRef, flags: u64) -> Boolean;
        fn MDQueryGetResultCount(query: MDQueryRef) -> CFIndex;
        fn MDQueryGetResultAtIndex(query: MDQueryRef, index: CFIndex) -> *const std::ffi::c_void;
        fn MDQueryStop(query: MDQueryRef);
        fn MDItemCopyAttribute(item: MDItemRef, name: CFStringRef) -> CFTypeRef;
        static kMDItemPath: CFStringRef;
    }

    #[derive(Default)]
    struct Slot {
        pointer: usize,
        cancelled: bool,
    }

    fn lock(slot: &Mutex<Slot>) -> MutexGuard<'_, Slot> {
        match slot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn query(
        root: &Path,
        threshold: i64,
        timeout: Duration,
    ) -> Result<Vec<PathBuf>, QueryError> {
        let slot = std::sync::Arc::new(Mutex::new(Slot::default()));
        let worker_slot = std::sync::Arc::clone(&slot);
        let root = root.to_path_buf();
        let (sender, receiver) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("mdquery".to_string())
            .spawn(move || {
                let result = unsafe { run(&root, threshold, &worker_slot) };
                let _ = sender.send(result);
            })
            .map_err(|error| QueryError::Failed(error.to_string()))?;
        match receiver.recv_timeout(timeout) {
            Ok(result) => {
                let _ = handle.join();
                result
            }
            Err(_) => {
                let mut state = lock(&slot);
                state.cancelled = true;
                if state.pointer != 0 {
                    unsafe { MDQueryStop(state.pointer as MDQueryRef) };
                }
                Err(QueryError::TimedOut)
            }
        }
    }

    unsafe fn cf_string(bytes: &[u8]) -> CFStringRef {
        CFStringCreateWithBytes(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as CFIndex,
            UTF8_ENCODING,
            0,
        )
    }

    unsafe fn run(
        root: &Path,
        threshold: i64,
        slot: &Mutex<Slot>,
    ) -> Result<Vec<PathBuf>, QueryError> {
        let query_text = format!("kMDItemFSSize > {}", threshold);
        let query_string = cf_string(query_text.as_bytes());
        if query_string.is_null() {
            return Err(QueryError::Failed("CFStringCreateWithBytes failed".to_string()));
        }
        let query = MDQueryCreate(std::ptr::null(), query_string, std::ptr::null(), std::ptr::null());
        CFRelease(query_string);
        if query.is_null() {
            return Err(QueryError::Failed("MDQueryCreate failed".to_string()));
        }

        let scope_string = cf_string(root.as_os_str().as_bytes());
        if scope_string.is_null() {
            CFRelease(query);
            return Err(QueryError::Failed("CFStringCreateWithBytes failed".to_string()));
        }
        let values = [scope_string as CFTypeRef];
        let scope = CFArrayCreate(
            std::ptr::null(),
            values.as_ptr(),
            1,
            &kCFTypeArrayCallBacks as *const u8 as *const std::ffi::c_void,
        );
        CFRelease(scope_string);
        if scope.is_null() {
            CFRelease(query);
            return Err(QueryError::Failed("CFArrayCreate failed".to_string()));
        }
        MDQuerySetSearchScope(query, scope, 0);
        CFRelease(scope);

        {
            let mut state = lock(slot);
            if state.cancelled {
                drop(state);
                CFRelease(query);
                return Err(QueryError::TimedOut);
            }
            state.pointer = query as usize;
        }

        let executed = MDQueryExecute(query, SYNCHRONOUS) != 0;
        let mut paths = Vec::new();
        if executed {
            let count = MDQueryGetResultCount(query);
            for index in 0..count {
                let item = MDQueryGetResultAtIndex(query, index) as MDItemRef;
                if item.is_null() {
                    continue;
                }
                let attribute = MDItemCopyAttribute(item, kMDItemPath);
                if attribute.is_null() {
                    continue;
                }
                let length = CFStringGetLength(attribute);
                let capacity = CFStringGetMaximumSizeForEncoding(length, UTF8_ENCODING) + 1;
                if capacity > 0 {
                    let mut buffer = vec![0u8; capacity as usize];
                    if CFStringGetCString(
                        attribute,
                        buffer.as_mut_ptr() as *mut std::ffi::c_char,
                        capacity,
                        UTF8_ENCODING,
                    ) {
                        let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
                        if end > 0 {
                            paths.push(PathBuf::from(OsString::from_vec(buffer[..end].to_vec())));
                        }
                    }
                }
                CFRelease(attribute);
            }
        }

        {
            let mut state = lock(slot);
            state.pointer = 0;
        }
        CFRelease(query);
        if executed {
            Ok(paths)
        } else {
            Err(QueryError::Failed("MDQueryExecute failed".to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeRunner {
        state: String,
        count: String,
        paths: Vec<u8>,
        delay: Duration,
        calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl FakeRunner {
        fn new(state: &str, count: &str, delay: Duration) -> FakeRunner {
            FakeRunner {
                state: state.to_string(),
                count: count.to_string(),
                paths: Vec::new(),
                delay,
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn with_paths(mut self, paths: &[&Path]) -> FakeRunner {
            for path in paths {
                self.paths.extend_from_slice(path.as_os_str().as_bytes());
                self.paths.push(0);
            }
            self
        }

        fn record_calls(self, calls: Arc<Mutex<Vec<Vec<String>>>>) -> FakeRunner {
            FakeRunner { calls, ..self }
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(
            &self,
            program: &Path,
            args: &[String],
            timeout: Duration,
        ) -> Result<Vec<u8>, RunError> {
            if let Ok(mut calls) = self.calls.lock() {
                let mut entry = vec![program.to_string_lossy().into_owned()];
                entry.extend(args.iter().cloned());
                calls.push(entry);
            }
            if !self.delay.is_zero() {
                if self.delay > timeout {
                    std::thread::sleep(timeout);
                    return Err(RunError::TimedOut);
                }
                std::thread::sleep(self.delay);
            }
            if program.to_string_lossy().contains("mdutil") {
                return Ok(self.state.clone().into_bytes());
            }
            if args.iter().any(|arg| arg == "-count") {
                return Ok(self.count.clone().into_bytes());
            }
            Ok(self.paths.clone())
        }
    }

    #[test]
    fn parses_every_mdutil_output_form() {
        let cases = [
            ("Indexing enabled.", SpotlightState::Enabled),
            ("Indexing enabled. ", SpotlightState::Enabled),
            ("Indexing disabled.", SpotlightState::Disabled),
            ("Indexing and searching enabled.", SpotlightState::Enabled),
            ("Indexing and searching disabled.", SpotlightState::Disabled),
            ("Indexing is enabled.", SpotlightState::Enabled),
            ("Indexing is disabled.", SpotlightState::Disabled),
            ("Error: unknown indexing state.", SpotlightState::Unknown),
            ("Error: could not find volume.", SpotlightState::Unknown),
            ("", SpotlightState::Unknown),
            ("garbage", SpotlightState::Unknown),
            (
                "/System/Volumes/Data:\n\tIndexing enabled. \n",
                SpotlightState::Enabled,
            ),
            (
                "/System/Volumes/Data:\n\tIndex is read-only.\n",
                SpotlightState::Enabled,
            ),
            (
                "/Users/alice:\n\tError: unknown indexing state.\n",
                SpotlightState::Unknown,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_mdutil_status(text), expected, "input {:?}", text);
        }
    }

    #[test]
    fn probe_times_out() {
        let runner = FakeRunner::new("", "1", Duration::from_millis(400));
        let spotlight = Spotlight::new(
            Arc::new(runner),
            SpotlightConfig {
                probe_timeout: Duration::from_millis(50),
                ..SpotlightConfig::default()
            },
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("item.bin"), b"x").unwrap();
        let health = spotlight.probe(dir.path());
        assert!(!health.healthy);
        assert!(health.timed_out);
        assert!(health.elapsed_seconds < 0.35);
        assert!(health.detail.contains("timed out"));

        // A timeout is not an unhealthy index: a larger budget answers.
        let retried = spotlight.probe_with(dir.path(), Duration::from_millis(800));
        assert!(retried.healthy);
        assert!(!retried.timed_out);
    }

    #[test]
    fn probe_needs_a_positive_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("item.bin"), b"x").unwrap();
        let zero = Spotlight::new(
            Arc::new(FakeRunner::new("", "0", Duration::ZERO)),
            SpotlightConfig::default(),
        );
        assert!(!zero.probe(dir.path()).healthy);
        let one = Spotlight::new(
            Arc::new(FakeRunner::new("", "1", Duration::ZERO)),
            SpotlightConfig::default(),
        );
        assert!(one.probe(dir.path()).healthy);
    }

    #[test]
    fn probe_of_an_empty_root_is_healthy() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(FakeRunner::new("", "0", Duration::ZERO));
        let spotlight = Spotlight::new(runner, SpotlightConfig::default());
        assert!(spotlight.probe(dir.path()).healthy);
    }

    #[test]
    fn query_parses_nul_separated_paths() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a b");
        let second = dir.path().join("line\nbreak");
        std::fs::write(&first, b"x").unwrap();
        std::fs::write(&second, b"x").unwrap();
        let runner = Arc::new(FakeRunner::new("", "1", Duration::ZERO).with_paths(&[&first, &second]));
        let spotlight = Spotlight::new(
            runner,
            SpotlightConfig {
                method: QueryMethod::Mdfind,
                ..SpotlightConfig::default()
            },
        );
        let query = spotlight.query(dir.path(), 1_000_000).unwrap();
        assert_eq!(query.paths, vec![first, second]);
        assert_eq!(query.method, "mdfind");
        assert_eq!(query.threshold, 1_000_000);
    }

    #[test]
    fn state_is_cached_per_mount() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let runner = FakeRunner::new("Indexing enabled.", "", Duration::ZERO)
            .record_calls(Arc::clone(&calls));
        let spotlight = Spotlight::new(Arc::new(runner), SpotlightConfig::default());
        assert_eq!(spotlight.state_for(dir.path()), SpotlightState::Enabled);
        assert_eq!(spotlight.state_for(dir.path()), SpotlightState::Enabled);
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0], "mdutil");
        assert_eq!(calls[0][1], "-s");
    }
}
