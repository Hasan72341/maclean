use maclean_core::monitor_engine::MonitorEngine;
use maclean_core::monitor_protocol;
use maclean_core::monitor_xpc;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|argument| argument == "--help") {
        println!(
            "maclean-monitor — real-time macOS scanner

USAGE
  maclean-monitor [--foreground] [--corpus <path|url>] [--watch <dir>]...
                  [--state-dir <dir>]
  maclean-monitor --probe [status|alerts|start|stop|scan|clearAlerts|sentinel-on|sentinel-off]

Without --foreground it registers the XPC Mach service
{}; launchd must start it. --probe asks a running agent and prints its answer.",
            monitor_protocol::MACH_SERVICE_NAME
        );
        return;
    }

    if let Some(index) = arguments.iter().position(|argument| argument == "--probe") {
        let command = arguments.get(index + 1).cloned().unwrap_or_else(|| "status".to_string());
        let request = match command.as_str() {
            "sentinel-on" => serde_json::json!({ "command": "setSentinel", "sentinel": true }),
            "sentinel-off" => serde_json::json!({ "command": "setSentinel", "sentinel": false }),
            _ => serde_json::json!({ "command": command }),
        };
        match monitor_xpc::probe(&request) {
            Ok(answer) => println!("{}", answer),
            Err(error) => {
                eprintln!("maclean-monitor: {}", error);
                std::process::exit(1);
            }
        }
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

    if foreground {
        match engine.start() {
            Ok(message) => eprintln!("{}", message),
            Err(message) => eprintln!("{}", message),
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }

    // launchd starts the agent; it owns the Mach service and answers the app.
    resume_if_enabled(&engine);
    monitor_xpc::serve(engine);
}

/// If the user left monitoring on, pick it up again. A corpus download that is
/// still in flight is retried, as the agent may start before the network is up.
fn resume_if_enabled(engine: &Arc<MonitorEngine>) {
    if !engine.was_enabled() {
        return;
    }
    let engine = Arc::clone(engine);
    std::thread::spawn(move || {
        for _ in 0..20 {
            match engine.start() {
                Ok(_) => return,
                Err(error) if error.starts_with("Could not load corpus") => {
                    std::thread::sleep(Duration::from_secs(30));
                }
                Err(_) => return,
            }
        }
    });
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
