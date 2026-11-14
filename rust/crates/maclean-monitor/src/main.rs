use maclean_core::monitor_engine::MonitorEngine;
use maclean_core::monitor_protocol;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|argument| argument == "--help") {
        println!(
            "maclean-monitor — real-time macOS scanner

USAGE
  maclean-monitor [--foreground] [--corpus <path|url>] [--watch <dir>]...
                  [--state-dir <dir>]

Without --foreground it registers the XPC Mach service
{}; launchd must start it.",
            monitor_protocol::MACH_SERVICE_NAME
        );
        return;
    }

    let mut corpus_source = monitor_protocol::CORPUS_URL.to_string();
    let mut watch_paths: Vec<PathBuf> = Vec::new();
    let mut state_directory = monitor_protocol::support_directory();
    let mut foreground = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--foreground" => foreground = true,
            "--corpus" => {
                index += 1;
                if index < arguments.len() {
                    corpus_source = arguments[index].clone();
                }
            }
            "--watch" => {
                index += 1;
                if index < arguments.len() {
                    watch_paths.push(expand_tilde(&arguments[index]));
                }
            }
            "--state-dir" => {
                index += 1;
                if index < arguments.len() {
                    state_directory = expand_tilde(&arguments[index]);
                }
            }
            _ => {}
        }
        index += 1;
    }
    if watch_paths.is_empty() {
        watch_paths = monitor_protocol::default_watch_paths();
    }

    let engine = MonitorEngine::new(corpus_source, watch_paths, state_directory);
    if !foreground {
        eprintln!(
            "maclean-monitor: the XPC service is unavailable in this build; watching in the foreground"
        );
    }
    match engine.start() {
        Ok(message) => eprintln!("{}", message),
        Err(message) => eprintln!("{}", message),
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        return PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest);
    }
    if path == "~" {
        return PathBuf::from(std::env::var("HOME").unwrap_or_default());
    }
    PathBuf::from(path)
}
