use crate::corpus_fetcher;
use crate::corpus_scanner::CorpusScanner;
use crate::date::Date;
use crate::monitor_protocol::{MonitorAlert, MonitorStatus, Severity, MACH_SERVICE_NAME};
use crate::panther_corpus::PantherCorpus;
use crate::protection_config::ScanConfiguration;
use crate::protection_scanner::Severity as ProtectionSeverity;
use crate::quarantine::{self, QuarantineRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REFERENCE_OFFSET: f64 = 978_307_200.0;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAlert {
    id: String,
    date: f64,
    path: String,
    title: String,
    detail: String,
    severity: Severity,
    kind: String,
}

fn encode_date(date: Date) -> f64 {
    date.secs as f64 + date.nanos as f64 / 1_000_000_000.0 - REFERENCE_OFFSET
}

fn decode_date(value: f64) -> Date {
    let seconds = value + REFERENCE_OFFSET;
    let secs = seconds.floor();
    let nanos = ((seconds - secs) * 1_000_000_000.0).round() as u32;
    Date {
        secs: secs as i64,
        nanos: nanos.min(999_999_999),
    }
}

pub struct MonitorEngine {
    corpus_source: String,
    watch_paths: Vec<PathBuf>,
    state_directory: PathBuf,
    alerts_url: PathBuf,
    log_url: PathBuf,
    alerts: Mutex<Vec<MonitorAlert>>,
    alert_keys: Mutex<HashSet<String>>,
    pending: Mutex<Vec<String>>,
    last_event: Mutex<Instant>,
    corpus: Mutex<Option<Arc<PantherCorpus>>>,
    last_scan: Mutex<Option<Date>>,
    error_message: Mutex<Option<String>>,
    running: AtomicBool,
    stop: AtomicBool,
    stream: Mutex<*mut c_void>,
}

unsafe impl Send for MonitorEngine {}
unsafe impl Sync for MonitorEngine {}

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const *const c_void,
        count: isize,
        callbacks: *const c_void,
    ) -> *const c_void;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> bool;
    fn CFRelease(value: *const c_void);
    static kCFTypeArrayCallBacks: u8;

    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: FSEventStreamCallback,
        context: *mut FSEventStreamContext,
        paths_to_watch: *const c_void,
        since_when: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> bool;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
}

#[repr(C)]
struct FSEventStreamContext {
    version: i64,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type FSEventStreamCallback = extern "C" fn(
    stream: *mut c_void,
    info: *mut c_void,
    num_events: usize,
    event_paths: *mut c_void,
    event_flags: *const u32,
    event_ids: *const u64,
);

const FLAG_USE_CF_TYPES: u32 = 0x0000_0001;
const FLAG_FILE_EVENTS: u32 = 0x0000_0010;
const FLAG_WATCH_ROOT: u32 = 0x0000_0100;
const EVENT_ID_SINCE_NOW: u64 = u64::MAX;
const UTF8: u32 = 0x0800_0100;

extern "C" fn fsevents_callback(
    _stream: *mut c_void,
    info: *mut c_void,
    _num_events: usize,
    event_paths: *mut c_void,
    _event_flags: *const u32,
    _event_ids: *const u64,
) {
    if info.is_null() || event_paths.is_null() {
        return;
    }
    let engine = unsafe { &*(info as *const MonitorEngine) };
    let mut paths = Vec::new();
    unsafe {
        let count = CFArrayGetCount(event_paths);
        for index in 0..count {
            let value = CFArrayGetValueAtIndex(event_paths, index);
            if value.is_null() {
                continue;
            }
            let mut buffer = vec![0i8; 4096];
            if CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) {
                let text = std::ffi::CStr::from_ptr(buffer.as_ptr())
                    .to_string_lossy()
                    .into_owned();
                paths.push(text);
            }
        }
    }
    engine.ingest(paths);
}

impl MonitorEngine {
    pub fn new(corpus_source: String, watch_paths: Vec<PathBuf>, state_directory: PathBuf) -> Arc<MonitorEngine> {
        let alerts_url = state_directory.join("alerts.json");
        let log_url = state_directory.join("monitor.log");
        let engine = Arc::new(MonitorEngine {
            corpus_source,
            watch_paths,
            state_directory,
            alerts_url,
            log_url,
            alerts: Mutex::new(Vec::new()),
            alert_keys: Mutex::new(HashSet::new()),
            pending: Mutex::new(Vec::new()),
            last_event: Mutex::new(Instant::now()),
            corpus: Mutex::new(None),
            last_scan: Mutex::new(None),
            error_message: Mutex::new(None),
            running: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            stream: Mutex::new(std::ptr::null_mut()),
        });
        engine.load_alerts();
        engine.start_worker();
        engine
    }

    pub fn corpus_source(&self) -> &str {
        &self.corpus_source
    }

    fn load_corpus(&self) -> Result<PantherCorpus, String> {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let resolved = corpus_fetcher::resolve(&self.corpus_source, None, false)
            .map_err(|error| error.to_string())?;
        PantherCorpus::load(&resolved.to_string_lossy(), &home, false)
            .map_err(|error| error.to_string())
    }

    pub fn watch_paths(&self) -> &[PathBuf] {
        &self.watch_paths
    }

    fn start_worker(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        std::thread::spawn(move || loop {
            if engine.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
            let pending = match engine.pending.lock() {
                Ok(pending) => pending.len(),
                Err(_) => 0,
            };
            if pending == 0 {
                continue;
            }
            let quiet = match engine.last_event.lock() {
                Ok(last) => last.elapsed() >= Duration::from_millis(1500),
                Err(_) => false,
            };
            if quiet {
                engine.flush();
            }
        });
    }

    fn log_line(&self, message: &str) {
        let _ = self.ensure_state_directory();
        let line = format!("{} {}\n", Date::now().iso8601(), message);
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_url)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(line.as_bytes())
            });
        let _ = fs::set_permissions(&self.log_url, fs::Permissions::from_mode(0o600));
    }

    pub fn log(&self, message: &str) {
        self.log_line(message);
    }

    fn ensure_state_directory(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.state_directory)?;
        let _ = fs::set_permissions(&self.state_directory, fs::Permissions::from_mode(0o700));
        Ok(())
    }

    fn enabled_url(&self) -> PathBuf {
        self.state_directory.join("monitor-enabled")
    }

    pub fn was_enabled(&self) -> bool {
        self.enabled_url().exists()
    }

    fn set_enabled(&self, enabled: bool) {
        if enabled {
            let _ = fs::File::create(self.enabled_url());
        } else {
            let _ = fs::remove_file(self.enabled_url());
        }
    }

    pub fn start(&self) -> Result<String, String> {
        if self.running.load(Ordering::Relaxed) {
            return Ok("Monitoring is already running.".to_string());
        }
        if self.ensure_state_directory().is_err() {
            return Err("Could not create the state directory.".to_string());
        }
        match self.load_corpus() {
            Ok(corpus) => {
                if let Ok(mut slot) = self.corpus.lock() {
                    *slot = Some(Arc::new(corpus));
                }
                if let Ok(mut slot) = self.error_message.lock() {
                    *slot = None;
                }
            }
            Err(error) => {
                let message = format!("Could not load corpus: {}", error);
                if let Ok(mut slot) = self.error_message.lock() {
                    *slot = Some(message.clone());
                }
                return Err(message);
            }
        }
        if !self.start_stream() {
            let message = "Could not start the file watcher.".to_string();
            if let Ok(mut slot) = self.error_message.lock() {
                *slot = Some(message.clone());
            }
            self.log("failed to start FSEvents");
            return Err(message);
        }
        self.running.store(true, Ordering::Relaxed);
        self.set_enabled(true);
        let names: Vec<String> = self
            .watch_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        self.log(&format!("monitoring {}", names.join(", ")));
        Ok(format!("Monitoring {} locations.", self.watch_paths.len()))
    }

    pub fn stop(&self) {
        self.stop_stream();
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        self.running.store(false, Ordering::Relaxed);
        self.set_enabled(false);
        self.log("monitoring stopped");
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop_stream();
    }

    fn start_stream(&self) -> bool {
        if let Ok(stream) = self.stream.lock() {
            if !stream.is_null() {
                return true;
            }
        }
        let existing: Vec<&PathBuf> = self
            .watch_paths
            .iter()
            .filter(|path| path.exists())
            .collect();
        if existing.is_empty() {
            return false;
        }

        unsafe {
            let label = CString::new(MACH_SERVICE_NAME).unwrap_or_default();
            let queue = dispatch_queue_create(label.as_ptr(), std::ptr::null());
            if queue.is_null() {
                return false;
            }

            let mut strings = Vec::new();
            for path in &existing {
                let text = CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default();
                let value = CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8);
                if !value.is_null() {
                    strings.push(value);
                }
            }
            let array = CFArrayCreate(
                std::ptr::null(),
                strings.as_ptr(),
                strings.len() as isize,
                &kCFTypeArrayCallBacks as *const u8 as *const c_void,
            );
            for value in &strings {
                CFRelease(*value);
            }
            if array.is_null() {
                return false;
            }

            let mut context = FSEventStreamContext {
                version: 0,
                info: self as *const MonitorEngine as *mut c_void,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_description: std::ptr::null(),
            };
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                fsevents_callback,
                &mut context,
                array,
                EVENT_ID_SINCE_NOW,
                1.0,
                FLAG_USE_CF_TYPES | FLAG_FILE_EVENTS | FLAG_WATCH_ROOT,
            );
            CFRelease(array);
            if stream.is_null() {
                return false;
            }
            FSEventStreamSetDispatchQueue(stream, queue);
            let started = FSEventStreamStart(stream);
            if !started {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                return false;
            }
            if let Ok(mut slot) = self.stream.lock() {
                *slot = stream;
            }
        }
        true
    }

    fn stop_stream(&self) {
        unsafe {
            let stream = self
                .stream
                .lock()
                .map(|mut slot| std::mem::replace(&mut *slot, std::ptr::null_mut()))
                .unwrap_or(std::ptr::null_mut());
            if !stream.is_null() {
                FSEventStreamStop(stream);
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
            }
        }
    }

    fn ingest(&self, paths: Vec<String>) {
        if !self.running.load(Ordering::Relaxed) {
            return;
        }
        let mut accepted = Vec::new();
        for path in paths {
            if !self.should_ignore(&path) {
                accepted.push(path);
            }
        }
        if accepted.is_empty() {
            return;
        }
        if let Ok(mut pending) = self.pending.lock() {
            for path in accepted {
                if !pending.contains(&path) {
                    pending.push(path);
                }
                if pending.len() >= 500 {
                    break;
                }
            }
        }
        if let Ok(mut last) = self.last_event.lock() {
            *last = Instant::now();
        }
    }

    fn should_ignore(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        let state = self.state_directory.to_string_lossy().to_lowercase();
        lower.starts_with(&state)
            || lower.contains("/library/caches/maclean/")
            || lower.contains("/.trash/")
            || lower.contains("/application support/maclean/")
    }

    fn flush(&self) {
        if !self.running.load(Ordering::Relaxed) {
            if let Ok(mut pending) = self.pending.lock() {
                pending.clear();
            }
            return;
        }
        let paths = match self.pending.lock() {
            Ok(mut pending) => std::mem::take(&mut *pending),
            Err(_) => Vec::new(),
        };
        if paths.is_empty() {
            return;
        }
        self.log(&format!("queued {} changed paths", paths.len()));
        self.scan_batch(&paths);
    }

    fn scan_batch(&self, paths: &[String]) {
        let corpus = match self.corpus.lock() {
            Ok(slot) => slot.clone(),
            Err(_) => None,
        };
        let Some(corpus) = corpus else {
            self.log("scan skipped: corpus not loaded");
            return;
        };

        let urls: Vec<PathBuf> = paths
            .iter()
            .filter(|path| Path::new(path).exists())
            .map(PathBuf::from)
            .collect();
        if urls.is_empty() {
            return;
        }

        let url_strings: Vec<String> = urls
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let mut configuration = ScanConfiguration::protected_with_directories(&url_strings);
        configuration.max_enumeration_depth = 2;
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let result = CorpusScanner::new(&corpus, &configuration, &home, Some(true), None)
            .scan(&urls);
        let date = Date::now();
        if let Ok(mut slot) = self.last_scan.lock() {
            *slot = Some(date);
        }
        self.log(&format!(
            "scanned {} paths, {} findings",
            urls.len(),
            result.findings.len()
        ));

        let mut added = false;
        if let Ok(mut keys) = self.alert_keys.lock() {
            if let Ok(mut alerts) = self.alerts.lock() {
                for finding in &result.findings {
                    let key = format!("{}|{}|{}", finding.path, finding.kind, finding.title);
                    if !keys.insert(key) {
                        continue;
                    }
                    alerts.push(MonitorAlert {
                        id: crate::uuid::v4(),
                        date,
                        path: finding.path.clone(),
                        title: finding.title.clone(),
                        detail: finding.detail.clone(),
                        severity: match finding.severity {
                            ProtectionSeverity::Info => Severity::Info,
                            ProtectionSeverity::Low => Severity::Low,
                            ProtectionSeverity::Medium => Severity::Medium,
                            ProtectionSeverity::High => Severity::High,
                        },
                        kind: finding.kind.clone(),
                    });
                    added = true;
                }

                alerts.sort_by_key(|alert| std::cmp::Reverse(alert.date));
                if alerts.len() > 500 {
                    alerts.truncate(500);
                    *keys = alerts
                        .iter()
                        .map(|alert| format!("{}|{}|{}", alert.path, alert.kind, alert.title))
                        .collect();
                }
            }
        }

        if added {
            self.save_alerts();
        }
    }

    pub fn status(&self) -> MonitorStatus {
        MonitorStatus {
            running: self.running.load(Ordering::Relaxed),
            watched_paths: self
                .watch_paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            alert_count: self.alerts.lock().map(|alerts| alerts.len() as i64).unwrap_or(0),
            corpus_version: self
                .corpus
                .lock()
                .ok()
                .and_then(|corpus| {
                    corpus
                        .as_ref()
                        .and_then(|corpus| corpus.info.version.clone())
                }),
            last_scan: self.last_scan.lock().ok().and_then(|value| *value),
            error: self
                .error_message
                .lock()
                .ok()
                .and_then(|value| value.clone()),
        }
    }

    pub fn alerts(&self) -> Vec<MonitorAlert> {
        self.alerts
            .lock()
            .map(|alerts| alerts.clone())
            .unwrap_or_default()
    }

    /// Scans the given paths now and answers the alerts there are afterwards,
    /// which is what the GUI's "Scan watched places" action asks for.
    pub fn scan_paths(&self, paths: &[String]) -> Vec<MonitorAlert> {
        self.scan_batch(paths);
        self.alerts()
    }

    pub fn clear_alerts(&self) {
        if let Ok(mut alerts) = self.alerts.lock() {
            alerts.clear();
        }
        if let Ok(mut keys) = self.alert_keys.lock() {
            keys.clear();
        }
        self.save_alerts();
    }

    pub fn quarantine(&self, path: &str, reason: &str) -> Result<QuarantineRecord, String> {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        match quarantine::quarantine(path, reason, &home, None) {
            Ok(record) => {
                if let Ok(mut alerts) = self.alerts.lock() {
                    alerts.retain(|alert| alert.path != path);
                }
                let snapshot = self
                    .alerts
                    .lock()
                    .map(|alerts| alerts.clone())
                    .unwrap_or_default();
                if let Ok(mut keys) = self.alert_keys.lock() {
                    *keys = snapshot
                        .iter()
                        .map(|alert| format!("{}|{}|{}", alert.path, alert.kind, alert.title))
                        .collect();
                }
                self.save_alerts();
                Ok(record)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    fn load_alerts(&self) {
        let Ok(data) = fs::read(&self.alerts_url) else {
            return;
        };
        let Ok(stored) = serde_json::from_slice::<Vec<StoredAlert>>(&data) else {
            return;
        };
        let mut alerts: Vec<MonitorAlert> = stored
            .into_iter()
            .map(|alert| MonitorAlert {
                id: alert.id,
                date: decode_date(alert.date),
                path: alert.path,
                title: alert.title,
                detail: alert.detail,
                severity: alert.severity,
                kind: alert.kind,
            })
            .collect();
        alerts.sort_by(|lhs, rhs| {
            rhs.date
                .cmp(&lhs.date)
                .then_with(|| lhs.id.cmp(&rhs.id))
        });
        if let Ok(mut slot) = self.alerts.lock() {
            *slot = alerts.clone();
        }
        if let Ok(mut keys) = self.alert_keys.lock() {
            *keys = alerts
                .iter()
                .map(|alert| format!("{}|{}|{}", alert.path, alert.kind, alert.title))
                .collect();
        }
    }

    fn save_alerts(&self) {
        let _ = self.ensure_state_directory();
        let stored: Vec<StoredAlert> = match self.alerts.lock() {
            Ok(alerts) => alerts
                .iter()
                .map(|alert| StoredAlert {
                    id: alert.id.clone(),
                    date: encode_date(alert.date),
                    path: alert.path.clone(),
                    title: alert.title.clone(),
                    detail: alert.detail.clone(),
                    severity: alert.severity,
                    kind: alert.kind.clone(),
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        let Ok(data) = serde_json::to_vec(&stored) else {
            return;
        };
        let temporary = self.alerts_url.with_extension("json.tmp");
        if fs::write(&temporary, data).is_ok() {
            let _ = fs::rename(&temporary, &self.alerts_url);
            let _ = fs::set_permissions(&self.alerts_url, fs::Permissions::from_mode(0o600));
        }
    }
}
