//! `maclean mcp`: a Model Context Protocol server on standard input and
//! output, so an assistant (Claude Code, Claude Desktop, any MCP client) can
//! ask MacLean's engine what is taking space and, when allowed, clean it.
//!
//! Every tool runs this same binary with `--json`, the contract the app
//! uses, so the server adds no second engine and a crash in one call never
//! takes the server down. Messages are JSON-RPC 2.0, one per line.
//!
//! Safety, in layers:
//! - Removal tools need `confirm: true` in each call; `--read-only` leaves
//!   them out altogether.
//! - Removal tools take paths, never item descriptions: the server scans
//!   again and removes only the items the engine itself lists at those
//!   paths, so an assistant can never name something the engine would not.
//! - Removals follow MacLean's removal setting: deleted by default, moved to
//!   the Trash when Settings say so. Nothing here changes settings, installs
//!   software or asks for admin rights.
use super::{CliError, ParsedArgs};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub const HELP: &str = "\
maclean mcp — Model Context Protocol server for assistants

USAGE
  maclean mcp [--read-only]

  Speaks MCP (JSON-RPC 2.0, one message per line) on standard input and
  output. Scans: system status, junk and build-folder scans, disk usage,
  large files, junk inside one folder, developer caches, apps, leftovers,
  Homebrew and history.

  Removal tools (junk, folder junk, large files, project build folders,
  developer caches, uninstall)
  are on too. Each call must pass confirm: true, accepts only paths a fresh
  scan lists, and deletes them, or moves them to the Trash when MacLean's
  Settings say Move to Trash. --read-only leaves them out.

SETUP
  Claude Code:
    claude mcp add maclean -- maclean mcp
  Claude Desktop (claude_desktop_config.json):
    \"mcpServers\": { \"maclean\": { \"command\": \"/usr/local/bin/maclean\", \"args\": [\"mcp\"] } }
  Use the full path to the binary when maclean is not on PATH:
    /Applications/MacLean.app/Contents/Resources/bin/maclean";

/// Protocol versions this server speaks, newest first.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Longest tool result returned; larger results ask for a narrower call.
const MAX_TEXT: usize = 400_000;

const INSTRUCTIONS: &str = "MacLean is a macOS cleaner. Start with system_status or scan_junk / project_build_files / developer_caches / large_files to see what takes space; folder_junk cleans inside one folder the user names. Scans never change anything. Before calling a removal tool, show the user exactly which paths will go and get their approval, then pass confirm: true. Removed items are deleted permanently unless the user chose Move to Trash in MacLean's Settings; say which when you ask for approval. Prefer items the engine marks autoselect: true and risk \"safe\"; explain anything marked caution.";

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{HELP}");
        return Ok(0);
    }
    // --allow-changes was the opt-in before removals became the default;
    // it is still accepted and changes nothing.
    let server = Arc::new(Server { allow_changes: !args.has("--read-only") });
    let out = Arc::new(Mutex::new(io::stdout()));
    let mut workers = Vec::new();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(error) => {
                send(&out, &error_reply(Value::Null, -32700, &format!("parse error: {}", error)));
                continue;
            }
        };
        // Tool calls can take a minute; run them aside so pings and other
        // calls are answered meanwhile.
        if message.get("method").and_then(Value::as_str) == Some("tools/call") {
            let (server, out) = (Arc::clone(&server), Arc::clone(&out));
            workers.push(std::thread::spawn(move || {
                if let Some(reply) = server.handle(&message) {
                    send(&out, &reply);
                }
            }));
            workers.retain(|worker| !worker.is_finished());
        } else if let Some(reply) = server.handle(&message) {
            send(&out, &reply);
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
    Ok(0)
}

fn send(out: &Mutex<io::Stdout>, message: &Value) {
    if let Ok(mut out) = out.lock() {
        let _ = writeln!(out, "{}", message);
        let _ = out.flush();
    }
}

fn reply(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

struct Server {
    allow_changes: bool,
}

impl Server {
    /// The reply to one message; `None` for notifications.
    fn handle(&self, message: &Value) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let (Some(method), Some(id)) = (method, id) else {
            // Notifications (initialized, cancelled) and stray replies need no answer.
            return None;
        };
        Some(match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
                let version = PROTOCOLS.iter().find(|known| **known == asked).unwrap_or(&PROTOCOLS[0]);
                reply(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "maclean", "title": "MacLean", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": INSTRUCTIONS,
                    }),
                )
            }
            "ping" => reply(id, json!({})),
            "tools/list" => {
                let tools: Vec<Value> = catalog()
                    .into_iter()
                    .filter(|tool| self.allow_changes || !tool.changes)
                    .map(Tool::describe)
                    .collect();
                reply(id, json!({ "tools": tools }))
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let Some(tool) = catalog().into_iter().find(|tool| tool.name == name) else {
                    return Some(error_reply(id, -32602, &format!("unknown tool: {}", name)));
                };
                let outcome = if tool.changes && !self.allow_changes {
                    Err(format!(
                        "{} changes files, and this server was started with --read-only. Restart it without --read-only to allow removals.",
                        tool.name
                    ))
                } else {
                    call(tool.name, &arguments)
                };
                let (text, failed) = match outcome {
                    Ok(text) => (text, false),
                    Err(text) => (text, true),
                };
                reply(id, json!({ "content": [{ "type": "text", "text": text }], "isError": failed }))
            }
            _ => error_reply(id, -32601, &format!("method not found: {}", method)),
        })
    }
}

// MARK: - Tools

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    properties: Value,
    required: &'static [&'static str],
    /// Removes files: left out with --read-only.
    changes: bool,
}

impl Tool {
    fn describe(self) -> Value {
        let mut schema = json!({ "type": "object", "properties": self.properties, "additionalProperties": false });
        if !self.required.is_empty() {
            schema["required"] = json!(self.required);
        }
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": schema,
            "annotations": {
                "title": self.title,
                "readOnlyHint": !self.changes,
                "destructiveHint": self.changes,
                "idempotentHint": !self.changes,
                "openWorldHint": false,
            },
        })
    }
}

const CATEGORIES: [&str; 7] = ["system", "dev", "browser", "ai", "updates", "trash", "large"];

fn confirm_property() -> Value {
    json!({ "type": "boolean", "description": "Must be true. Set it only after the user has seen the exact paths and agreed." })
}

fn catalog() -> Vec<Tool> {
    vec![
        Tool {
            name: "system_status",
            title: "System status",
            description: "CPU, memory, disk, network, battery and health score of this Mac, sampled once.",
            properties: json!({}),
            required: &[],
            changes: false,
        },
        Tool {
            name: "scan_junk",
            title: "Scan for junk",
            description: "Lists caches, logs, browser data, AI model caches, update leftovers, Trash and large files that could be removed, with size, risk (safe or caution) and whether the engine would pick it by default (autoselect). Changes nothing.",
            properties: json!({
                "categories": { "type": "array", "items": { "type": "string", "enum": CATEGORIES }, "description": "Limit the scan to these categories (default: all)." },
                "min_size_mb": { "type": "integer", "minimum": 0, "description": "Leave out items smaller than this." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "disk_usage",
            title: "Disk usage",
            description: "The biggest folders and files under a folder (default: home), as a tree.",
            properties: json!({
                "path": { "type": "string", "description": "Folder to map (absolute, or starting with ~)." },
                "depth": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Levels to show (default 3)." },
                "top": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Entries per folder (default 20)." },
                "fast": { "type": "boolean", "description": "Approximate sizes from Spotlight, much quicker (default false)." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "project_build_files",
            title: "Project build folders",
            description: "Rebuildable folders in code projects (node_modules, target, .build, Pods, venv, __pycache__, dist and more), each with its project, size, last activity and whether Git ignores it. Folders with committed files are never listed. Changes nothing.",
            properties: json!({
                "paths": { "type": "array", "items": { "type": "string" }, "description": "Folders to search (default: ~/Projects, ~/Developer, ~/Desktop, ~/Documents and the configured purge paths)." },
                "recent_days": { "type": "integer", "minimum": 0, "description": "Projects active within this many days are listed but not picked (default 7)." },
                "min_size_mb": { "type": "integer", "minimum": 0 },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "folder_junk",
            title: "Junk in a folder",
            description: "Junk inside one folder: .DS_Store and AppleDouble (._) files, Windows Thumbs.db, crash logs (hs_err_pid, core.N), package-manager error logs, editor swap and backup files and temporary files. Files Git tracks are never listed. Changes nothing.",
            properties: json!({
                "path": { "type": "string", "description": "Folder to search (absolute, or starting with ~): inside the home folder but not ~/Library, or on an external disk." },
            }),
            required: &["path"],
            changes: false,
        },
        Tool {
            name: "large_files",
            title: "Large files",
            description: "The largest files under a folder (default: home, leaving out ~/Library), biggest first, with size and dates. Hidden files and the contents of apps and libraries are left out. Changes nothing.",
            properties: json!({
                "path": { "type": "string", "description": "Folder to search (absolute, or starting with ~)." },
                "min_size_mb": { "type": "integer", "minimum": 1, "description": "Smallest file listed (default 50)." },
                "top": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Files listed (default 50)." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "developer_caches",
            title: "Developer caches",
            description: "What Xcode (DerivedData, archives, simulators, device support), Android Studio (emulators, SDK images, Gradle), package managers (npm, pip, uv, Cargo, Go, CocoaPods, Maven…), editors (JetBrains, VS Code, Cursor) and Docker keep on disk, grouped per tool. Changes nothing.",
            properties: json!({
                "tool": { "type": "string", "enum": ["xcode", "android", "packages", "editors", "docker"], "description": "Only this tool." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "list_apps",
            title: "Installed apps",
            description: "Installed applications with size, version, App Store origin and last use.",
            properties: json!({
                "unused_days": { "type": "integer", "minimum": 1, "description": "Days without use after which an app counts as unused (default 90)." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "app_leftovers",
            title: "App leftovers",
            description: "Support files, caches and preferences left behind by apps that are no longer installed.",
            properties: json!({}),
            required: &[],
            changes: false,
        },
        Tool {
            name: "uninstall_preview",
            title: "Preview an uninstall",
            description: "What uninstalling an app would remove: the app and its support files, caches, preferences and launch items. Changes nothing.",
            properties: json!({
                "app": { "type": "string", "description": "App name (\"Slack\"), bundle ID or path to the .app." },
            }),
            required: &["app"],
            changes: false,
        },
        Tool {
            name: "installer_files",
            title: "Installer files",
            description: "Downloaded installers (.dmg, .pkg, .zip of apps) that can usually go once the app is installed. Changes nothing.",
            properties: json!({}),
            required: &[],
            changes: false,
        },
        Tool {
            name: "app_updates",
            title: "App updates",
            description: "Third-party apps with a newer version available (Sparkle, Homebrew casks, App Store).",
            properties: json!({}),
            required: &[],
            changes: false,
        },
        Tool {
            name: "homebrew",
            title: "Homebrew",
            description: "Homebrew packages: installed, outdated, services, taps, doctor, or search/info for a name. Read-only.",
            properties: json!({
                "view": { "type": "string", "enum": ["installed", "outdated", "services", "taps", "doctor", "search", "info"] },
                "query": { "type": "string", "description": "Package name for search or info." },
            }),
            required: &["view"],
            changes: false,
        },
        Tool {
            name: "cleanup_history",
            title: "Cleanup history",
            description: "Recent cleanups MacLean ran, from the app or the command line.",
            properties: json!({
                "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Entries to return (default 20)." },
            }),
            required: &[],
            changes: false,
        },
        Tool {
            name: "find_duplicates",
            title: "Find duplicates",
            description: "Identical files under the given folders, grouped, with the copy to keep. Changes nothing.",
            properties: json!({
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Folders to compare." },
                "min_size_mb": { "type": "integer", "minimum": 0, "description": "Ignore files smaller than this (default 1)." },
            }),
            required: &["paths"],
            changes: false,
        },
        Tool {
            name: "scan_rules",
            title: "Scan rules",
            description: "The rules the junk scan uses: what each looks for, where, and how risky it is.",
            properties: json!({}),
            required: &[],
            changes: false,
        },
        Tool {
            name: "remove_junk",
            title: "Remove junk",
            description: "Removes junk items (deleted, or moved to the Trash if MacLean's Settings say so). Pass paths exactly as scan_junk listed them; the server scans again and removes only items the scan still lists. Show the user the paths and sizes first.",
            properties: json!({
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "categories": { "type": "array", "items": { "type": "string", "enum": CATEGORIES }, "description": "Categories the paths came from, to make the check scan quicker." },
                "confirm": confirm_property(),
            }),
            required: &["paths", "confirm"],
            changes: true,
        },
        Tool {
            name: "remove_build_files",
            title: "Remove project build folders",
            description: "Removes project build folders (deleted, or moved to the Trash per MacLean's Settings). Pass paths exactly as project_build_files listed them (and the same search paths, if any); only folders a fresh scan still lists are removed.",
            properties: json!({
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "search_paths": { "type": "array", "items": { "type": "string" }, "description": "The paths given to project_build_files, if any." },
                "confirm": confirm_property(),
            }),
            required: &["paths", "confirm"],
            changes: true,
        },
        Tool {
            name: "remove_folder_junk",
            title: "Remove junk in a folder",
            description: "Removes junk files folder_junk listed (deleted, or moved to the Trash per MacLean's Settings). Pass the same path and the file paths exactly as listed; only files a fresh scan still lists are removed.",
            properties: json!({
                "path": { "type": "string", "description": "The folder given to folder_junk." },
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "confirm": confirm_property(),
            }),
            required: &["path", "paths", "confirm"],
            changes: true,
        },
        Tool {
            name: "remove_large_files",
            title: "Remove large files",
            description: "Removes files large_files listed (deleted, or moved to the Trash per MacLean's Settings). Pass the same path and min_size_mb; only files a fresh search still finds are removed. These are the user's own files: list each one and get a clear yes first.",
            properties: json!({
                "path": { "type": "string", "description": "The folder given to large_files, if any." },
                "min_size_mb": { "type": "integer", "minimum": 1 },
                "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "confirm": confirm_property(),
            }),
            required: &["paths", "confirm"],
            changes: true,
        },
        Tool {
            name: "remove_developer_caches",
            title: "Remove developer caches",
            description: "Removes developer cache items (deleted, or moved to the Trash per MacLean's Settings) and deletes simulators, by the paths and simulator UDIDs developer_caches listed. Items of a running tool (Gradle, a booted simulator, an emulator) are refused.",
            properties: json!({
                "paths": { "type": "array", "items": { "type": "string" } },
                "simulators": { "type": "array", "items": { "type": "string" }, "description": "Simulator UDIDs (the item's id)." },
                "confirm": confirm_property(),
            }),
            required: &["confirm"],
            changes: true,
        },
        Tool {
            name: "uninstall_app",
            title: "Uninstall an app",
            description: "Removes an app and its safe leftovers (deleted, or moved to the Trash per MacLean's Settings): what uninstall_preview listed. The app must not be running.",
            properties: json!({
                "app": { "type": "string", "description": "App name, bundle ID or path, as given to uninstall_preview." },
                "confirm": confirm_property(),
            }),
            required: &["app", "confirm"],
            changes: true,
        },
    ]
}

// MARK: - Arguments

/// A string argument. Leading dashes are refused, so no value can be read
/// by the engine as one of its own flags (`--apply`, `--permanent`…).
fn text(arguments: &Value, key: &str) -> Result<Option<String>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                return Err(format!("{} is empty", key));
            }
            if value.starts_with('-') {
                return Err(format!("{} must not start with '-'", key));
            }
            Ok(Some(value.to_string()))
        }
        Some(_) => Err(format!("{} must be a string", key)),
    }
}

fn texts(arguments: &Value, key: &str) -> Result<Vec<String>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| match value {
                Value::String(value) if value.starts_with('-') => Err(format!("{} entries must not start with '-'", key)),
                Value::String(value) if !value.trim().is_empty() => Ok(value.trim().to_string()),
                _ => Err(format!("{} must be a list of non-empty strings", key)),
            })
            .collect(),
        Some(_) => Err(format!("{} must be a list", key)),
    }
}

fn number(arguments: &Value, key: &str, min: i64, max: i64) -> Result<Option<i64>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(number) if (min..=max).contains(&number) => Ok(Some(number)),
            _ => Err(format!("{} must be a whole number from {} to {}", key, min, max)),
        },
    }
}

fn flag(arguments: &Value, key: &str) -> bool {
    arguments.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn categories(arguments: &Value) -> Result<Option<String>, String> {
    let list = texts(arguments, "categories")?;
    if let Some(unknown) = list.iter().find(|name| !CATEGORIES.contains(&name.as_str())) {
        return Err(format!("unknown category '{}': use {}", unknown, CATEGORIES.join(", ")));
    }
    Ok((!list.is_empty()).then(|| list.join(",")))
}

fn confirmed(arguments: &Value) -> Result<(), String> {
    if arguments.get("confirm").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err("Nothing was removed: confirm must be true. Show the user the exact paths and sizes, and call again with confirm: true once they agree.".to_string())
    }
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|value| value.to_string()).collect()
}

// MARK: - Calls

fn call(name: &str, arguments: &Value) -> Result<String, String> {
    let output = match name {
        "system_status" => engine(&args(&["status", "--json"]), None)?,
        "scan_junk" => {
            let mut argv = args(&["scan", "--json"]);
            if let Some(list) = categories(arguments)? {
                argv.extend(["--category".to_string(), list]);
            }
            if let Some(mb) = number(arguments, "min_size_mb", 0, 10_000_000)? {
                argv.extend(["--min-size".to_string(), mb.to_string()]);
            }
            engine(&argv, None)?
        }
        "disk_usage" => {
            let mut argv = args(&["lens"]);
            if let Some(path) = text(arguments, "path")? {
                argv.push(path);
            }
            argv.push("--json".to_string());
            argv.extend(["--depth".to_string(), number(arguments, "depth", 1, 6)?.unwrap_or(3).to_string()]);
            argv.extend(["--top".to_string(), number(arguments, "top", 1, 100)?.unwrap_or(20).to_string()]);
            if flag(arguments, "fast") {
                argv.push("--fast".to_string());
            }
            engine(&argv, None)?
        }
        "project_build_files" => engine(&purge_args(arguments, "paths")?, None)?,
        "folder_junk" => engine(&folder_junk_args(arguments)?, None)?,
        "large_files" => {
            let top = number(arguments, "top", 1, 500)?.unwrap_or(50) as usize;
            let mut files = large_files(arguments)?;
            let count = files.len();
            let total: i64 = files.iter().filter_map(|file| file.get("bytes").and_then(Value::as_i64)).sum();
            files.truncate(top);
            json!({ "count": count, "totalBytes": total, "files": files }).to_string()
        }
        "developer_caches" => {
            let mut argv = args(&["dev", "--json"]);
            if let Some(tool) = text(arguments, "tool")? {
                argv.extend(["--tool".to_string(), tool]);
            }
            engine(&argv, None)?
        }
        "list_apps" => {
            let mut argv = args(&["apps", "--json"]);
            if let Some(days) = number(arguments, "unused_days", 1, 100_000)? {
                argv.extend(["--unused-days".to_string(), days.to_string()]);
            }
            engine(&argv, None)?
        }
        "app_leftovers" => engine(&args(&["leftovers", "--json"]), None)?,
        "uninstall_preview" => {
            let app = text(arguments, "app")?.ok_or("app is required")?;
            engine(&["uninstall".to_string(), app, "--json".to_string()], None)?
        }
        "installer_files" => engine(&args(&["installer", "--dry-run", "--json"]), None)?,
        "app_updates" => engine(&args(&["app-updates", "--json"]), None)?,
        "homebrew" => {
            let view = text(arguments, "view")?.ok_or("view is required")?;
            let mut argv = vec!["brew".to_string()];
            match view.as_str() {
                "installed" | "outdated" | "services" | "taps" | "doctor" => argv.push(format!("--{}", view)),
                "search" | "info" => {
                    let query = text(arguments, "query")?.ok_or("query is required for search and info")?;
                    argv.extend([format!("--{}", view), query]);
                }
                other => return Err(format!("unknown view '{}'", other)),
            }
            argv.push("--json".to_string());
            engine(&argv, None)?
        }
        "cleanup_history" => {
            let limit = number(arguments, "limit", 1, 200)?.unwrap_or(20);
            engine(&["history".to_string(), "--json".to_string(), "--limit".to_string(), limit.to_string()], None)?
        }
        "find_duplicates" => {
            let paths = texts(arguments, "paths")?;
            if paths.is_empty() {
                return Err("paths is required".to_string());
            }
            let mut argv = args(&["duplicates", "--json"]);
            for path in paths {
                argv.extend(["--path".to_string(), path]);
            }
            let mb = number(arguments, "min_size_mb", 0, 10_000_000)?.unwrap_or(1);
            argv.extend(["--min-size".to_string(), mb.to_string()]);
            engine(&argv, None)?
        }
        "scan_rules" => engine(&args(&["rules", "--json"]), None)?,
        "remove_junk" => {
            confirmed(arguments)?;
            let wanted = texts(arguments, "paths")?;
            let mut argv = args(&["scan", "--json"]);
            if let Some(list) = categories(arguments)? {
                argv.extend(["--category".to_string(), list]);
            }
            let scan = engine(&argv, None)?;
            remove_listed(&scan, "items", "junk", &wanted)?
        }
        "remove_build_files" => {
            confirmed(arguments)?;
            let wanted = texts(arguments, "paths")?;
            let scan = engine(&purge_args(arguments, "search_paths")?, None)?;
            remove_listed(&scan, "artifacts", "artifact", &wanted)?
        }
        "remove_folder_junk" => {
            confirmed(arguments)?;
            let wanted = texts(arguments, "paths")?;
            let scan = engine(&folder_junk_args(arguments)?, None)?;
            remove_listed(&scan, "artifacts", "artifact", &wanted)?
        }
        "remove_large_files" => {
            confirmed(arguments)?;
            let wanted = texts(arguments, "paths")?;
            let found = large_files(arguments)?;
            let scan = json!({ "files": found }).to_string();
            remove_listed(&scan, "files", "files", &wanted)?
        }
        "remove_developer_caches" => {
            confirmed(arguments)?;
            let paths = texts(arguments, "paths")?;
            let simulators = texts(arguments, "simulators")?;
            if paths.is_empty() && simulators.is_empty() {
                return Err("give paths or simulators to remove".to_string());
            }
            let input = json!({ "paths": paths, "simulators": simulators }).to_string();
            engine(&args(&["dev", "--clean", "--apply", "--yes", "--json"]), Some(&input))?
        }
        "uninstall_app" => {
            confirmed(arguments)?;
            let app = text(arguments, "app")?.ok_or("app is required")?;
            engine(&["uninstall".to_string(), app, "--apply".to_string(), "--yes".to_string(), "--json".to_string()], None)?
        }
        other => return Err(format!("unknown tool: {}", other)),
    };
    Ok(limit_size(output))
}

fn folder_junk_args(arguments: &Value) -> Result<Vec<String>, String> {
    let path = text(arguments, "path")?.ok_or("path is required")?;
    Ok(vec!["clean".to_string(), "--path".to_string(), path, "--json".to_string()])
}

/// Every file `find --mode large` reports, biggest first.
fn large_files(arguments: &Value) -> Result<Vec<Value>, String> {
    let mb = number(arguments, "min_size_mb", 1, 10_000_000)?.unwrap_or(50);
    let mut argv = args(&["find", "--mode", "large"]);
    argv.extend(["--min-bytes".to_string(), (mb * 1_048_576).to_string()]);
    if let Some(path) = text(arguments, "path")? {
        argv.push(path);
    }
    let output = engine_raw(&argv)?;
    let mut files: Vec<Value> = output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line.get("event").and_then(Value::as_str) == Some("found"))
        .filter_map(|line| line.get("file").cloned())
        .filter(|file| file.get("isDirectory").and_then(Value::as_bool) != Some(true))
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.get("bytes").and_then(Value::as_i64).unwrap_or(0)));
    Ok(files)
}

fn purge_args(arguments: &Value, paths_key: &str) -> Result<Vec<String>, String> {
    let mut argv = args(&["purge", "--json"]);
    for path in texts(arguments, paths_key)? {
        argv.extend(["--path".to_string(), path]);
    }
    if let Some(days) = number(arguments, "recent_days", 0, 100_000)? {
        argv.extend(["--recent-days".to_string(), days.to_string()]);
    }
    if let Some(mb) = number(arguments, "min_size_mb", 0, 10_000_000)? {
        argv.extend(["--min-size".to_string(), mb.to_string()]);
    }
    Ok(argv)
}

/// Removes the items of a fresh scan (`list` in `scan`) whose paths were
/// asked for, through the same `remove-items` call the app makes. Paths the
/// scan no longer lists are reported, never removed.
fn remove_listed(scan: &str, list: &str, kind: &str, wanted: &[String]) -> Result<String, String> {
    if wanted.is_empty() {
        return Err("paths is required".to_string());
    }
    let scan: Value = serde_json::from_str(scan).map_err(|error| format!("could not read the scan: {}", error))?;
    let wanted_set: HashSet<&str> = wanted.iter().map(|path| path.trim_end_matches('/')).collect();
    let mut picked: Vec<Value> = Vec::new();
    let mut found: HashSet<String> = HashSet::new();
    for item in scan.get(list).and_then(Value::as_array).into_iter().flatten() {
        let Some(path) = item.get("path").and_then(Value::as_str) else { continue };
        if wanted_set.contains(path) && found.insert(path.to_string()) {
            picked.push(item.clone());
        }
    }
    let not_listed: Vec<&str> = wanted_set.iter().copied().filter(|path| !found.contains(*path)).collect();
    if picked.is_empty() {
        return Err(format!(
            "Nothing was removed: a fresh scan lists none of these paths: {}",
            not_listed.join(", ")
        ));
    }
    let permanent = maclean_core::removal::preferred_permanent();
    let input = if kind == "files" {
        let paths: Vec<&str> = picked.iter().filter_map(|item| item.get("path").and_then(Value::as_str)).collect();
        let bytes: Map<String, Value> = picked
            .iter()
            .filter_map(|item| Some((item.get("path")?.as_str()?.to_string(), item.get("bytes")?.clone())))
            .collect();
        json!({ "kind": kind, "paths": paths, "bytes": bytes, "permanent": permanent }).to_string()
    } else {
        json!({ "kind": kind, "items": picked, "permanent": permanent }).to_string()
    };
    let result = engine(&args(&["remove-items", "--apply", "--yes", "--json"]), Some(&input))?;
    let result: Value = serde_json::from_str(&result).unwrap_or(Value::String(result));
    let mut combined = Map::new();
    combined.insert("result".to_string(), result);
    combined.insert("notListed".to_string(), json!(not_listed));
    combined.insert("permanent".to_string(), json!(permanent));
    combined.insert(
        "note".to_string(),
        json!(if permanent {
            "Removed items were deleted permanently."
        } else {
            "Removed items are in the Trash and can be put back from there."
        }),
    );
    Ok(Value::Object(combined).to_string())
}

/// Runs this binary with `argv` and returns what it printed, for commands
/// that print a line of JSON at a time.
fn engine_raw(argv: &[String]) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| format!("could not find the maclean binary: {}", error))?;
    let output = Command::new(exe)
        .args(argv)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not start the engine: {}", error))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr.trim().trim_start_matches("maclean: ").trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Runs this binary with `argv`, optionally feeding `input` on standard
/// input, and returns its JSON output, compacted.
fn engine(argv: &[String], input: Option<&str>) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| format!("could not find the maclean binary: {}", error))?;
    let mut child = Command::new(exe)
        .args(argv)
        .env("NO_COLOR", "1")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start the engine: {}", error))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(input.as_bytes())
            .map_err(|error| format!("could not send the request: {}", error))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("the engine failed: {}", error))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    match serde_json::from_str::<Value>(&stdout) {
        // A non-zero exit with a JSON body (some items failed) is still a
        // result: the body says what failed.
        Ok(value) => Ok(value.to_string()),
        Err(_) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = stderr.trim().trim_start_matches("maclean: ").trim();
            Err(if message.is_empty() {
                format!("maclean {} exited with status {}", argv.first().map(String::as_str).unwrap_or(""), output.status.code().unwrap_or(-1))
            } else {
                message.to_string()
            })
        }
    }
}

fn limit_size(text: String) -> String {
    if text.len() <= MAX_TEXT {
        return text;
    }
    let mut cut = MAX_TEXT;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}\n\n[Cut at {} of {} bytes. Narrow the call: fewer categories, a larger min_size_mb, a smaller depth or top, or a narrower path.]",
        &text[..cut],
        MAX_TEXT,
        text.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(allow_changes: bool) -> Server {
        Server { allow_changes }
    }

    fn request(id: i64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[test]
    fn initialize_negotiates_a_known_version() {
        let reply = server(false).handle(&request(1, "initialize", json!({ "protocolVersion": "2025-03-26" }))).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(reply["result"]["serverInfo"]["name"], "maclean");
        let reply = server(false).handle(&request(2, "initialize", json!({ "protocolVersion": "1999-01-01" }))).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], PROTOCOLS[0]);
    }

    #[test]
    fn notifications_get_no_reply() {
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(server(false).handle(&note).is_none());
    }

    #[test]
    fn read_only_leaves_removals_out() {
        let names = |allow: bool| -> Vec<String> {
            let reply = server(allow).handle(&request(1, "tools/list", json!({}))).unwrap();
            reply["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap().to_string()).collect()
        };
        let read_only = names(false);
        assert!(read_only.contains(&"scan_junk".to_string()));
        assert!(!read_only.iter().any(|name| name.starts_with("remove_") || name == "uninstall_app"));
        let all = names(true);
        assert!(all.contains(&"remove_junk".to_string()) && all.contains(&"uninstall_app".to_string()));
        for name in ["folder_junk", "large_files"] {
            assert!(read_only.contains(&name.to_string()), "{} is a scan", name);
        }
        for name in ["remove_folder_junk", "remove_large_files"] {
            assert!(all.contains(&name.to_string()) && !read_only.contains(&name.to_string()), "{} changes files", name);
        }

        let refused = server(false)
            .handle(&request(3, "tools/call", json!({ "name": "remove_junk", "arguments": { "paths": ["/tmp/x"], "confirm": true } })))
            .unwrap();
        assert_eq!(refused["result"]["isError"], true);
        assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("--read-only"));
    }

    #[test]
    fn removals_need_confirm() {
        let reply = server(true)
            .handle(&request(4, "tools/call", json!({ "name": "remove_junk", "arguments": { "paths": ["/tmp/x"] } })))
            .unwrap();
        assert_eq!(reply["result"]["isError"], true);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("confirm must be true"));
    }

    #[test]
    fn values_cannot_smuggle_flags() {
        assert!(text(&json!({ "app": "--apply" }), "app").is_err());
        assert!(texts(&json!({ "paths": ["/ok", "--permanent"] }), "paths").is_err());
        assert!(categories(&json!({ "categories": ["system", "everything"] })).is_err());
        assert_eq!(categories(&json!({ "categories": ["system", "dev"] })).unwrap().as_deref(), Some("system,dev"));
    }

    #[test]
    fn every_tool_has_an_object_schema() {
        for tool in catalog() {
            let described = tool.describe();
            assert_eq!(described["inputSchema"]["type"], "object", "{}", described["name"]);
            assert_eq!(described["annotations"]["readOnlyHint"], !described["annotations"]["destructiveHint"].as_bool().unwrap());
        }
    }

    #[test]
    fn unknown_methods_and_tools_are_errors() {
        let reply = server(false).handle(&request(5, "resources/list", json!({}))).unwrap();
        assert_eq!(reply["error"]["code"], -32601);
        let reply = server(false).handle(&request(6, "tools/call", json!({ "name": "nope" }))).unwrap();
        assert_eq!(reply["error"]["code"], -32602);
    }

    #[test]
    fn only_paths_a_fresh_scan_lists_are_removed() {
        let scan = json!({ "items": [{ "path": "/a" }, { "path": "/b" }] }).to_string();
        let error = remove_listed(&scan, "items", "junk", &["/nope".to_string()]).unwrap_err();
        assert!(error.contains("Nothing was removed"), "{error}");
    }
}
