//! Caches a tool cleans better than deleting files does: the tool knows
//! which entries are still referenced (pnpm's store, Nix's store), which are
//! read-only (Go's modules), or lives in a virtual machine (Docker's build
//! cache). A rule naming a tool lists the tool's own folder, sized by what the
//! tool would free, and the clean runs the tool instead of removing anything.
use crate::file_sizer::SizeInfo;
use crate::process_runner::{run_with_env, ProcessResult};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const QUICK: Duration = Duration::from_secs(10);

/// The tools, by rule id.
pub const TOOLS: [&str; 10] = [
    "tool-tart", "tool-conda", "tool-docker", "tool-nix", "tool-pnpm-store", "tool-go-modules", "tool-go-build", "tool-uv",
    "tool-bun", "tool-pip",
];

/// An executable named `name`, where installers put it, then on PATH. The
/// macOS stubs in /usr/bin that only offer to install developer tools are
/// never used.
fn program(name: &str, home: &Path, extra: &[&str]) -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = extra.iter().map(|place| home.join(place)).collect();
    for folder in ["/opt/homebrew/bin", "/usr/local/bin"] {
        places.push(Path::new(folder).join(name));
    }
    for folder in [".local/bin", ".cargo/bin", ".bun/bin", "Library/pnpm", "go/bin"] {
        places.push(home.join(folder).join(name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for folder in std::env::split_paths(&path) {
            if folder.starts_with("/usr/bin") || folder.starts_with("/bin") {
                continue;
            }
            places.push(folder.join(name));
        }
    }
    places.into_iter().find(|place| {
        fs::metadata(place).map_or(false, |meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

fn call(program: &Path, args: &[&str], env: &[(&str, &str)], timeout: Duration) -> ProcessResult {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    run_with_env(&program.to_string_lossy(), &args, env, timeout)
}

fn first_line(result: &ProcessResult) -> Option<String> {
    (result.status == 0 && !result.timed_out)
        .then(|| result.stdout.lines().next().unwrap_or("").trim().to_string())
        .filter(|line| !line.is_empty())
}

/// A folder a tool named as its cache: an existing folder inside the home
/// folder, never the home folder itself or a folder that holds more than the
/// tool's cache.
fn safe_root(path: &str, home: &Path) -> Option<PathBuf> {
    let path = Path::new(path.trim());
    if !path.is_absolute() {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let resolved = fs::canonicalize(path).ok()?;
    let home = fs::canonicalize(home).ok()?;
    let refused = ["", "Library", "Library/Caches", ".cache", "go", "Documents", "Desktop", "Downloads"];
    if !resolved.starts_with(&home) || refused.iter().any(|folder| resolved == home.join(folder)) {
        return None;
    }
    // The folder itself, never a way to it through a link.
    Some(resolved)
}

/// Where each tool keeps what it cleans; empty when the tool is not there or
/// will not say.
pub fn roots(id: &str, home: &Path, include_system_paths: bool) -> Vec<PathBuf> {
    let found = |name: &str, extra: &[&str]| program(name, home, extra);
    let existing = |path: PathBuf| fs::symlink_metadata(&path).map_or(false, |meta| meta.is_dir()).then_some(path);
    let root = match id {
        "tool-tart" => found("tart", &[]).and_then(|_| existing(home.join(".tart/cache"))),
        "tool-conda" => return conda(home).map(|(_, roots)| roots).unwrap_or_default(),
        "tool-docker" => docker(home).and_then(|_| existing(home.join(".docker/buildx"))),
        "tool-nix" => (include_system_paths && nix_store(home).is_some()).then(|| PathBuf::from("/nix/store")).and_then(existing),
        "tool-pnpm-store" => found("pnpm", &[]).and_then(|pnpm| {
            let out = call(&pnpm, &["store", "path"], &[("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0")], QUICK);
            first_line(&out).and_then(|path| safe_root(&path, home))
        }),
        "tool-go-modules" | "tool-go-build" => found("go", &[]).and_then(|go| {
            let variable = if id == "tool-go-modules" { "GOMODCACHE" } else { "GOCACHE" };
            first_line(&call(&go, &["env", variable], &[], QUICK)).and_then(|path| safe_root(&path, home))
        }),
        "tool-uv" => found("uv", &[]).and_then(|uv| first_line(&call(&uv, &["cache", "dir"], &[], QUICK)).and_then(|path| safe_root(&path, home))),
        "tool-bun" => found("bun", &[]).and_then(|bun| first_line(&call(&bun, &["pm", "cache"], &[], QUICK)).and_then(|path| safe_root(&path, home))),
        "tool-pip" => found("pip3", &[]).and_then(|pip| first_line(&call(&pip, &["cache", "dir"], &[], QUICK)).and_then(|path| safe_root(&path, home))),
        _ => None,
    };
    root.into_iter().collect()
}

fn conda(home: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let conda = program("conda", home, &["miniconda3/bin/conda", "anaconda3/bin/conda", "miniforge3/bin/conda", "mambaforge/bin/conda"])?;
    let info = call(&conda, &["info", "--json"], &[], Duration::from_secs(30));
    if info.status != 0 || info.timed_out {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(&info.stdout).ok()?;
    let dirs = value.get("pkgs_dirs")?.as_array()?;
    let mut roots = Vec::new();
    for dir in dirs {
        let dir = dir.as_str()?;
        if fs::metadata(dir).is_err() {
            continue;
        }
        // Any folder that is not plainly a package cache stops it all.
        let root = safe_root(dir, home)?;
        if root.file_name().map_or(true, |name| name != "pkgs") {
            return None;
        }
        roots.push(root);
    }
    Some((conda, roots))
}

/// Docker, when its endpoint is this Mac and the engine answers.
fn docker(home: &Path) -> Option<PathBuf> {
    let docker = program("docker", home, &["/Applications/Docker.app/Contents/Resources/bin/docker"])
        .or_else(|| Some(PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker")).filter(|path| path.is_file()))?;
    let host = first_line(&call(&docker, &["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], &[], QUICK))?;
    if !host.starts_with("unix://") {
        return None;
    }
    first_line(&call(&docker, &["info", "--format", "{{.ServerVersion}}"], &[], QUICK))?;
    Some(docker)
}

fn nix_store(home: &Path) -> Option<PathBuf> {
    program("nix-store", home, &[]).or_else(|| {
        Some(PathBuf::from("/nix/var/nix/profiles/default/bin/nix-store")).filter(|path| path.is_file())
    })
}

/// `1.2GB`, `350.5MB`, `12kB`, `0B` as bytes.
pub fn parse_size(text: &str) -> Option<i64> {
    let text = text.trim();
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let scale = match unit.trim().to_lowercase().as_str() {
        "b" => 1.0,
        "kb" | "kib" => 1e3,
        "mb" | "mib" => 1e6,
        "gb" | "gib" => 1e9,
        "tb" | "tib" => 1e12,
        _ => return None,
    };
    Some((number * scale) as i64)
}

/// The bytes under `root` that pass `count`, never through links, giving up
/// after `limit`.
fn walk_bytes(root: &Path, limit: Duration, count: &dyn Fn(&fs::Metadata) -> bool) -> (i64, i64) {
    let deadline = Instant::now() + limit;
    let mut stack = vec![root.to_path_buf()];
    let (mut bytes, mut files) = (0i64, 0i64);
    while let Some(folder) = stack.pop() {
        if Instant::now() > deadline {
            break;
        }
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if count(&meta) {
                bytes += meta.blocks() as i64 * 512;
                files += 1;
            }
        }
    }
    (bytes, files)
}

fn sized(root: &Path, bytes: i64, files: i64) -> SizeInfo {
    let meta = fs::symlink_metadata(root).ok();
    SizeInfo {
        bytes,
        files,
        is_directory: true,
        modified: None,
        is_symbolic_link: false,
        device: meta.as_ref().map(|meta| meta.dev()),
        inode: meta.as_ref().map(|meta| meta.ino()),
        unreadable: 0,
    }
}

/// What running the tool would free, when that differs from the folder's
/// size. None: the whole folder goes, so its size is the answer.
pub fn estimate(id: &str, root: &Path, home: &Path) -> Option<SizeInfo> {
    let limit = Duration::from_secs(60);
    match id {
        "tool-tart" => {
            let cutoff = std::time::SystemTime::now() - Duration::from_secs(30 * 86_400);
            let (bytes, files) = walk_bytes(root, limit, &|meta| meta.accessed().or_else(|_| meta.modified()).map_or(false, |time| time < cutoff));
            Some(sized(root, bytes, files))
        }
        // Packages pnpm linked into no project have one link left.
        "tool-pnpm-store" => {
            let (bytes, files) = walk_bytes(root, limit, &|meta| meta.nlink() == 1);
            Some(sized(root, bytes, files))
        }
        // Downloaded archives and the index cache; extracted packages stay.
        "tool-conda" => {
            let mut bytes = 0;
            let mut files = 0;
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let Ok(meta) = entry.metadata() else { continue };
                    if meta.is_file() && (name.ends_with(".tar.bz2") || name.ends_with(".conda")) {
                        bytes += meta.blocks() as i64 * 512;
                        files += 1;
                    }
                }
            }
            let (cache_bytes, cache_files) = walk_bytes(&root.join("cache"), limit, &|_| true);
            Some(sized(root, bytes + cache_bytes, files + cache_files))
        }
        "tool-docker" => {
            let docker = docker(home)?;
            let mut bytes = 0;
            let du = call(&docker, &["builder", "du", "--filter", "until=168h"], &[], Duration::from_secs(30));
            if let Some(line) = du.stdout.lines().find(|line| line.trim_start().starts_with("Reclaimable:")) {
                bytes += parse_size(line.trim_start().trim_start_matches("Reclaimable:")).unwrap_or(0);
            }
            let dangling = call(&docker, &["image", "ls", "--filter", "dangling=true", "--format", "{{.Size}}"], &[], Duration::from_secs(30));
            bytes += dangling.stdout.lines().filter_map(parse_size).sum::<i64>();
            Some(sized(root, bytes, i64::from(bytes > 0)))
        }
        // The store paths nothing refers to any more.
        "tool-nix" => {
            let nix = nix_store(home)?;
            let dead = call(&nix, &["--gc", "--print-dead"], &[], Duration::from_secs(120));
            if dead.status != 0 || dead.timed_out {
                return Some(sized(root, 0, 0));
            }
            let deadline = Instant::now() + limit;
            let mut bytes = 0;
            let mut files = 0;
            for path in dead.stdout.lines().map(str::trim).filter(|line| line.starts_with("/nix/store/")) {
                if Instant::now() > deadline {
                    break;
                }
                let (path_bytes, path_files) = walk_bytes(Path::new(path), Duration::from_secs(5), &|_| true);
                bytes += path_bytes + fs::symlink_metadata(path).map_or(0, |meta| if meta.is_file() { meta.blocks() as i64 * 512 } else { 0 });
                files += path_files.max(1);
            }
            Some(sized(root, bytes, files))
        }
        _ => None,
    }
}

/// Runs the tool for rule `id`. Returns what it reported freeing, when it
/// says.
pub fn run(id: &str, root: &Path, home: &Path) -> Result<Option<i64>, String> {
    let long = Duration::from_secs(1800);
    let no_prompt = [("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0")];
    let missing = || "the tool is no longer there".to_string();
    let (result, name) = match id {
        "tool-tart" => (call(&program("tart", home, &[]).ok_or_else(missing)?, &["prune", "--entries", "caches", "--older-than", "30"], &[], long), "tart"),
        "tool-conda" => {
            let (conda, _) = conda(home).ok_or_else(missing)?;
            (call(&conda, &["clean", "--yes", "--index-cache", "--tarballs", "--logfiles"], &[], long), "conda")
        }
        "tool-docker" => {
            let docker = docker(home).ok_or_else(|| "Docker is not running here".to_string())?;
            let pruned = call(&docker, &["builder", "prune", "-f", "--filter", "until=168h"], &[], long);
            if pruned.status != 0 || pruned.timed_out {
                return Err(failure("docker builder prune", &pruned));
            }
            let images = call(&docker, &["image", "prune", "-f"], &[], long);
            if images.status != 0 || images.timed_out {
                return Err(failure("docker image prune", &images));
            }
            let reclaimed = [&pruned.stdout, &images.stdout]
                .iter()
                .flat_map(|out| out.lines())
                .filter_map(|line| line.split_once("reclaimed space:").map(|(_, size)| size.to_string()))
                .filter_map(|size| parse_size(&size))
                .sum::<i64>();
            return Ok(Some(reclaimed));
        }
        "tool-nix" => (call(&nix_store(home).ok_or_else(missing)?, &["--gc"], &[], long), "nix-store --gc"),
        "tool-pnpm-store" => (call(&program("pnpm", home, &[]).ok_or_else(missing)?, &["store", "prune"], &no_prompt, long), "pnpm store prune"),
        // Go cleans exactly the folder that was checked, whatever the
        // person's own GOFLAGS say.
        "tool-go-modules" | "tool-go-build" => {
            let go = program("go", home, &[]).ok_or_else(missing)?;
            let root = root.to_string_lossy();
            let (variable, flag, name) = if id == "tool-go-modules" {
                ("GOMODCACHE", "-modcache", "go clean -modcache")
            } else {
                ("GOCACHE", "-cache", "go clean -cache")
            };
            (call(&go, &["clean", flag], &[("GOFLAGS", "-modcacherw"), (variable, &root)], long), name)
        }
        "tool-uv" => (call(&program("uv", home, &[]).ok_or_else(missing)?, &["cache", "prune"], &[("UV_LOCK_TIMEOUT", "5")], long), "uv cache prune"),
        "tool-bun" => (call(&program("bun", home, &[]).ok_or_else(missing)?, &["pm", "cache", "rm"], &[], long), "bun pm cache rm"),
        "tool-pip" => (call(&program("pip3", home, &[]).ok_or_else(missing)?, &["cache", "purge"], &[], long), "pip3 cache purge"),
        _ => return Err(format!("unknown tool {}", id)),
    };
    if result.status != 0 || result.timed_out {
        return Err(failure(name, &result));
    }
    Ok(None)
}

fn failure(name: &str, result: &ProcessResult) -> String {
    if result.timed_out {
        return format!("{} took too long and was stopped", name);
    }
    let detail = result.stderr.lines().chain(result.stdout.lines()).map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    format!("{} failed (exit {}){}{}", name, result.status, if detail.is_empty() { "" } else { ": " }, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_from_tool_output_are_read() {
        assert_eq!(parse_size("1.5GB"), Some(1_500_000_000));
        assert_eq!(parse_size(" 350MB"), Some(350_000_000));
        assert_eq!(parse_size("12kB"), Some(12_000));
        assert_eq!(parse_size("0B"), Some(0));
        assert_eq!(parse_size("lots"), None);
    }

    /// A tool's answer is used only when it is a plain cache folder inside
    /// the home folder.
    #[test]
    fn a_tool_cannot_name_the_home_folder_or_a_place_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(home.join(".cache/uv")).unwrap();
        fs::create_dir_all(home.join("Library/Caches")).unwrap();
        assert!(safe_root(&home.join(".cache/uv").to_string_lossy(), &home).is_some());
        for refused in [home.clone(), home.join(".cache"), home.join("Library/Caches"), PathBuf::from("/tmp")] {
            assert!(safe_root(&refused.to_string_lossy(), &home).is_none(), "{}", refused.display());
        }
        assert!(safe_root("relative/path", &home).is_none());
    }
}
