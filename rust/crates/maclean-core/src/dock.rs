//! Taking an uninstalled app out of the Dock. A Dock tile keeps pointing at
//! the app after it is gone, showing a question mark until removed by hand.
use plist::{Dictionary, Value};
use std::path::Path;
use std::time::Duration;

const DEFAULTS: &str = "/usr/bin/defaults";
const DOCK_PROGRAM: &str = "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock";
/// The Dock sections that hold app tiles.
const SECTIONS: [&str; 2] = ["persistent-apps", "recent-apps"];

/// `%20`-style escapes in a `file://` URL, decoded.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The app a tile opens, as a path without a trailing slash.
fn tile_path(tile: &Value) -> Option<String> {
    let url = tile
        .as_dictionary()?
        .get("tile-data")?
        .as_dictionary()?
        .get("file-data")?
        .as_dictionary()?
        .get("_CFURLString")?
        .as_string()?;
    let path = url.strip_prefix("file://").unwrap_or(url);
    let path = percent_decoded(path);
    Some(path.trim_end_matches('/').to_string())
}

/// Removes the tiles that open `app_path` from the Dock's preferences, and
/// returns how many. Every other tile and setting is kept as it was.
pub fn without_app(preferences: &mut Dictionary, app_path: &str) -> usize {
    let wanted = crate::safety::standardized(app_path).trim_end_matches('/').to_lowercase();
    let mut removed = 0;
    for section in SECTIONS {
        if let Some(Value::Array(tiles)) = preferences.get_mut(section) {
            let before = tiles.len();
            tiles.retain(|tile| tile_path(tile).map_or(true, |path| path.to_lowercase() != wanted));
            removed += before - tiles.len();
        }
    }
    removed
}

/// Takes `app_path` out of the person's Dock and restarts the Dock so it
/// shows. Nothing is written, and the Dock is not restarted, when the app has
/// no tile. Returns how many tiles were removed.
pub fn remove_app(app_path: &str) -> Result<usize, String> {
    if unsafe { libc::geteuid() } == 0 {
        return Ok(0);
    }
    let mut removed_total = 0;
    // A Dock that is still starting saves the tiles it loaded, which can
    // put a removed tile back: check after the restart, and try once more.
    for _ in 0..2 {
        wait_for_settled_dock();
        let mut preferences = read_preferences()?;
        let removed = without_app(&mut preferences, app_path);
        if removed == 0 {
            return Ok(removed_total);
        }
        removed_total = removed_total.max(removed);
        let mut xml: Vec<u8> = Vec::new();
        Value::Dictionary(preferences)
            .to_writer_xml(&mut xml)
            .map_err(|error| format!("could not write the Dock's settings: {}", error))?;
        import(&xml)?;
        restart_dock();
        std::thread::sleep(Duration::from_secs(2));
    }
    let mut preferences = read_preferences()?;
    if without_app(&mut preferences, app_path) == 0 {
        Ok(removed_total)
    } else {
        Err("the Dock put its tile back".to_string())
    }
}

/// A Dock that started moments ago saves the tiles it loaded once it is up,
/// over any change made meanwhile: give it a few seconds first.
fn wait_for_settled_dock() {
    const SETTLED: u64 = 5;
    for pid in crate::swap::all_pids() {
        if crate::swap::process_path(pid).as_deref() != Some(DOCK_PROGRAM) {
            continue;
        }
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) };
        if read != size {
            continue;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0);
        let age = now.saturating_sub(info.pbi_start_tvsec);
        if age < SETTLED {
            std::thread::sleep(Duration::from_secs(SETTLED - age));
        }
    }
}

fn read_preferences() -> Result<Dictionary, String> {
    let exported = crate::process_runner::run(
        DEFAULTS,
        &["export".into(), "com.apple.dock".into(), "-".into()],
        Duration::from_secs(15),
    );
    if exported.status != 0 {
        return Err(format!("could not read the Dock's settings: {}", exported.stderr.trim()));
    }
    match Value::from_reader_xml(exported.stdout.as_bytes()) {
        Ok(Value::Dictionary(preferences)) => Ok(preferences),
        _ => Err("could not read the Dock's settings".to_string()),
    }
}

fn import(xml: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut child = std::process::Command::new(DEFAULTS)
        .args(["import", "com.apple.dock", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not update the Dock: {}", error))?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(xml).map_err(|error| format!("could not update the Dock: {}", error))?;
    }
    let output = child.wait_with_output().map_err(|error| format!("could not update the Dock: {}", error))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("could not update the Dock: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }
}

/// The Dock reads its settings when it starts; macOS starts it again at once.
/// Found by its program path, so no other process named Dock is signalled.
fn restart_dock() {
    let uid = unsafe { libc::getuid() };
    for pid in crate::swap::all_pids() {
        if crate::swap::process_path(pid).as_deref() == Some(DOCK_PROGRAM) {
            let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<libc::proc_bsdshortinfo>() as i32;
            let read = unsafe {
                libc::proc_pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size)
            };
            if read == size && info.pbsi_uid == uid {
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
}

/// Whether `path` names an app bundle that is gone, so its tile may go.
pub fn app_gone(path: &str) -> bool {
    path.to_lowercase().ends_with(".app") && std::fs::symlink_metadata(Path::new(path)).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(url: &str) -> Value {
        let mut file_data = Dictionary::new();
        file_data.insert("_CFURLString".into(), Value::String(url.into()));
        let mut tile_data = Dictionary::new();
        tile_data.insert("file-data".into(), Value::Dictionary(file_data));
        tile_data.insert("file-label".into(), Value::String("x".into()));
        let mut tile = Dictionary::new();
        tile.insert("tile-data".into(), Value::Dictionary(tile_data));
        Value::Dictionary(tile)
    }

    /// Only the removed app's tiles go; the rest of the Dock stays as it was.
    #[test]
    fn only_the_apps_tiles_are_removed() {
        let mut preferences = Dictionary::new();
        preferences.insert(
            "persistent-apps".into(),
            Value::Array(vec![
                tile("file:///Applications/Some%20App.app/"),
                tile("file:///Applications/Other.app/"),
                tile("file:///Applications/Some%20App.app.backup/"),
            ]),
        );
        preferences.insert("recent-apps".into(), Value::Array(vec![tile("file:///Applications/Some%20App.app/")]));
        preferences.insert("tilesize".into(), Value::Integer(48.into()));
        assert_eq!(without_app(&mut preferences, "/Applications/Some App.app"), 2);
        let left: Vec<String> = preferences["persistent-apps"].as_array().unwrap().iter().filter_map(tile_path).collect();
        assert_eq!(left, vec!["/Applications/Other.app", "/Applications/Some App.app.backup"]);
        assert_eq!(preferences["tilesize"], Value::Integer(48.into()));
        assert_eq!(without_app(&mut preferences, "/Applications/Some App.app"), 0);
    }

    #[test]
    fn escapes_in_tile_urls_are_decoded() {
        assert_eq!(percent_decoded("/Applications/A%20B%2BC.app/"), "/Applications/A B+C.app/");
        assert_eq!(percent_decoded("/odd%2"), "/odd%2");
    }
}
