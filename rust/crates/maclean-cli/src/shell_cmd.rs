//! `maclean shell` — put `maclean` on the PATH and turn on shell completion.
use super::{print_json, CliError, ParsedArgs};
use serde::Serialize;
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HELP: &str = "\
maclean shell — use maclean from Terminal

USAGE
  maclean shell [--json]
  maclean shell --link [--dir <dir>] --apply --yes [--json]
  maclean shell --unlink --apply --yes [--json]
  maclean shell --completion [bash|zsh|fish] --apply --yes [--json]
  maclean shell --remove-completion [bash|zsh|fish] --apply --yes [--json]

  --link makes <dir>/maclean point at this copy of maclean (default: a folder
  already on your PATH), with `mc` beside it as a short alias. The alias is
  skipped when another program called mc (Midnight Commander, the MinIO
  client) is already installed. A folder you can't write to, like
  /usr/local/bin, needs sudo. Only links that point into MacLean are ever
  replaced or removed; --unlink removes both.
  --completion adds one marked block to your shell's startup file (a file in
  ~/.config/fish/completions for fish); --remove-completion takes it out.";

/// The names MacLean is linked under: the command, then the short alias.
pub const NAMES: [&str; 2] = ["maclean", ALIAS];
pub const ALIAS: &str = "mc";

const BEGIN: &str = "# >>> maclean completion >>>";
const END: &str = "# <<< maclean completion <<<";

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    pub path: String,
    pub target: String,
    /// Points into MacLean: safe to replace or remove.
    pub ours: bool,
    /// Points at this very copy.
    pub current: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShellStatus {
    binary: String,
    shell: String,
    links: Vec<LinkInfo>,
    /// The `maclean` a new Terminal window runs, if any.
    on_path: Option<String>,
    on_path_is_current: bool,
    recommended_dir: String,
    recommended_needs_admin: bool,
    completion_file: String,
    completion_installed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellChange {
    pub action: String,
    pub path: String,
    pub changed: bool,
    pub message: String,
}

pub fn run(args: &ParsedArgs, home: &Path) -> Result<i32, CliError> {
    if args.has("--help") || args.has("-h") {
        println!("{}", HELP);
        return Ok(0);
    }
    let binary = current_binary();
    let changing = args.has("--link") || args.has("--unlink") || args.has("--completion") || args.has("--remove-completion");
    if changing && !(args.has("--apply") && args.has("--yes")) {
        return Err(CliError::new("this changes files: pass --apply --yes", 2));
    }
    let shell = args
        .positionals
        .first()
        .cloned()
        .or_else(|| args.last_value("--shell").map(str::to_string))
        .unwrap_or_else(login_shell);
    let shell = match shell.as_str() {
        "zsh" | "bash" | "fish" => shell,
        other => return Err(CliError::new(format!("unknown shell '{}'. Use bash, zsh or fish.", other), 2)),
    };

    let change = if args.has("--link") {
        let path_dirs = shell_path_dirs(home);
        let dir = match args.last_value("--dir") {
            Some(dir) => PathBuf::from(dir),
            None => recommended_dir(home, &path_dirs).0,
        };
        Some(link(&dir, &binary, &path_dirs).map_err(|error| CliError::new(error, 1))?)
    } else if args.has("--unlink") {
        Some(unlink(&candidate_dirs(home)).map_err(|error| CliError::new(error, 1))?)
    } else if args.has("--completion") {
        Some(add_completion(&shell, home).map_err(|error| CliError::new(error, 1))?)
    } else if args.has("--remove-completion") {
        Some(remove_completion(&shell, home).map_err(|error| CliError::new(error, 1))?)
    } else {
        None
    };

    if let Some(change) = change {
        if args.has("--json") {
            print_json(&change)?;
        } else {
            println!("{}", change.message);
        }
        return Ok(0);
    }

    let path_dirs = shell_path_dirs(home);
    let on_path = path_dirs.iter().map(|dir| dir.join("maclean")).find(|path| is_executable(path));
    let (dir, needs_admin) = recommended_dir(home, &path_dirs);
    let status = ShellStatus {
        binary: binary.to_string_lossy().into_owned(),
        links: links(&candidate_dirs(home), &binary),
        on_path_is_current: on_path
            .as_ref()
            .and_then(|path| fs::canonicalize(path).ok())
            .is_some_and(|resolved| resolved == binary),
        on_path: on_path.map(|path| path.to_string_lossy().into_owned()),
        recommended_dir: dir.to_string_lossy().into_owned(),
        recommended_needs_admin: needs_admin,
        completion_file: completion_file(&shell, home).to_string_lossy().into_owned(),
        completion_installed: completion_installed(&shell, home),
        shell,
    };
    if args.has("--json") {
        print_json(&status)?;
        return Ok(0);
    }
    println!("maclean   {}", status.binary);
    match &status.on_path {
        Some(path) if status.on_path_is_current => println!("on PATH   {}", path),
        Some(path) => println!("on PATH   {} (another copy)", path),
        None => println!(
            "on PATH   no. Run: {}maclean shell --link --apply --yes",
            if needs_admin { "sudo " } else { "" }
        ),
    }
    println!(
        "completion {} ({})",
        if status.completion_installed { "on" } else { "off" },
        status.completion_file
    );
    Ok(0)
}

/// This executable, with symlinks resolved, so links point at the app bundle.
fn current_binary() -> PathBuf {
    std::env::current_exe()
        .and_then(fs::canonicalize)
        .unwrap_or_else(|_| PathBuf::from("maclean"))
}

fn login_shell() -> String {
    let shell = std::env::var("SHELL").unwrap_or_default();
    Path::new(&shell)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| matches!(name.as_str(), "zsh" | "bash" | "fish"))
        .unwrap_or_else(|| "zsh".to_string())
}

/// Folders where a `maclean` link is looked for and may be made.
pub fn candidate_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/bin"),
        home.join("bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
}

/// The PATH a new Terminal window gets: the login shell's, else /etc/paths.
fn shell_path_dirs(home: &Path) -> Vec<PathBuf> {
    let shell = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let mut dirs: Vec<PathBuf> = run_with_timeout(&shell, &["-l", "-c", "printf %s \"$PATH\""], Duration::from_secs(4))
        .map(|path| path.split(':').filter(|part| !part.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default();
    if dirs.is_empty() {
        dirs = fs::read_to_string("/etc/paths")
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    dirs.into_iter()
        .map(|dir| PathBuf::from(super::config::expand_home(&dir.to_string_lossy(), home)))
        .collect()
}

fn run_with_timeout(program: &str, arguments: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    io::Read::read_to_string(child.stdout.as_mut()?, &mut text).ok()?;
    Some(text)
}

/// A folder on the PATH that can take a link without sudo, else /usr/local/bin,
/// which macOS puts on every PATH through /etc/paths.
pub fn recommended_dir(home: &Path, path_dirs: &[PathBuf]) -> (PathBuf, bool) {
    for dir in candidate_dirs(home) {
        if path_dirs.contains(&dir) && dir.starts_with(home) && writable(&dir) {
            return (dir, false);
        }
    }
    let system = PathBuf::from("/usr/local/bin");
    let needs_admin = !writable(&system);
    (system, needs_admin)
}

/// Writable, or creatable: the nearest folder that exists is writable.
fn writable(dir: &Path) -> bool {
    let mut probe = dir;
    loop {
        if probe.exists() {
            return access(probe, libc::W_OK);
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => return false,
        }
    }
}

fn access(path: &Path, mode: libc::c_int) -> bool {
    CString::new(path.to_string_lossy().as_bytes())
        .map(|path| unsafe { libc::access(path.as_ptr(), mode) } == 0)
        .unwrap_or(false)
}

fn is_executable(path: &Path) -> bool {
    path.is_file() && access(path, libc::X_OK)
}

/// A link is ours when it points at this copy or into any MacLean build.
fn is_ours(target: &Path, binary: &Path) -> bool {
    let text = target.to_string_lossy();
    target == binary || text.contains("MacLean.app/") || text.ends_with("/target/release/maclean")
}

pub fn links(dirs: &[PathBuf], binary: &Path) -> Vec<LinkInfo> {
    dirs.iter()
        .flat_map(|dir| NAMES.iter().map(move |name| dir.join(name)))
        .filter_map(|path| {
            let dir = path.parent()?.to_path_buf();
            let target = fs::read_link(&path).ok()?;
            let absolute = if target.is_absolute() { target.clone() } else { dir.join(&target) };
            let resolved = fs::canonicalize(&absolute).unwrap_or(absolute);
            Some(LinkInfo {
                path: path.to_string_lossy().into_owned(),
                target: target.to_string_lossy().into_owned(),
                ours: is_ours(&resolved, binary) || is_ours(&target, binary),
                current: resolved == binary,
            })
        })
        .collect()
}

/// Links `maclean` in `dir`, then the `mc` alias beside it unless another
/// program owns that name: in `dir` itself, or anywhere on `path_dirs`.
pub fn link(dir: &Path, binary: &Path, path_dirs: &[PathBuf]) -> Result<ShellChange, String> {
    let main = link_name(dir, "maclean", binary)?;
    let mut result = change("link", &dir.join("maclean"), main.0, main.1);
    let alias = dir.join(ALIAS);
    let taken = path_dirs
        .iter()
        .map(|other| other.join(ALIAS))
        .find(|other| *other != alias && is_executable(other) && !resolves_to_maclean(other, binary));
    let note = match taken {
        Some(other) => format!("{} is another program; the {} alias was not added.", other.display(), ALIAS),
        None => match link_name(dir, ALIAS, binary) {
            Ok((changed, message)) => {
                result.changed |= changed;
                message
            }
            Err(message) => format!("{} The {} alias was not added.", message, ALIAS),
        },
    };
    result.message = format!("{}\n{}", result.message, note);
    Ok(result)
}

/// One link, `dir/name` → `binary`. Err when the name is taken by something
/// that isn't MacLean's, which is then left alone.
fn link_name(dir: &Path, name: &str, binary: &Path) -> Result<(bool, String), String> {
    let path = dir.join(name);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        let target = fs::read_link(&path).ok();
        let ours = meta.file_type().is_symlink() && target.as_deref().is_some_and(|target| is_ours(target, binary));
        if !ours {
            return Err(format!("{} already exists and isn't MacLean's; leaving it alone.", path.display()));
        }
        if target.as_deref() == Some(binary) {
            return Ok((false, format!("{} already points at this MacLean.", path.display())));
        }
        fs::remove_file(&path).map_err(|error| denied(&path, error))?;
    }
    fs::create_dir_all(dir).map_err(|error| denied(dir, error))?;
    symlink(binary, &path).map_err(|error| denied(&path, error))?;
    Ok((true, format!("Linked {} → {}", path.display(), binary.display())))
}

fn resolves_to_maclean(path: &Path, binary: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|resolved| is_ours(&resolved, binary))
}

pub fn unlink(dirs: &[PathBuf]) -> Result<ShellChange, String> {
    unlink_from(dirs, &current_binary())
}

/// Removes every `maclean` and `mc` link in `dirs` that points into MacLean.
fn unlink_from(dirs: &[PathBuf], binary: &Path) -> Result<ShellChange, String> {
    let mut removed = Vec::new();
    for info in links(dirs, binary).into_iter().filter(|info| info.ours) {
        let path = PathBuf::from(&info.path);
        fs::remove_file(&path).map_err(|error| denied(&path, error))?;
        removed.push(info.path);
    }
    let message = if removed.is_empty() {
        "No MacLean links to remove.".to_string()
    } else {
        format!("Removed {}", removed.join(", "))
    };
    Ok(ShellChange {
        action: "unlink".into(),
        path: removed.join(":"),
        changed: !removed.is_empty(),
        message,
    })
}

fn denied(path: &Path, error: io::Error) -> String {
    if error.kind() == io::ErrorKind::PermissionDenied {
        format!("{}: permission denied (needs sudo)", path.display())
    } else {
        format!("{}: {}", path.display(), error)
    }
}

fn change(action: &str, path: &Path, changed: bool, message: String) -> ShellChange {
    ShellChange {
        action: action.into(),
        path: path.to_string_lossy().into_owned(),
        changed,
        message,
    }
}

/// Where completion is turned on for a shell.
pub fn completion_file(shell: &str, home: &Path) -> PathBuf {
    match shell {
        "fish" => home.join(".config/fish/completions/maclean.fish"),
        "bash" => {
            let profile = home.join(".bash_profile");
            let rc = home.join(".bashrc");
            if profile.exists() || !rc.exists() { profile } else { rc }
        }
        _ => std::env::var_os("ZDOTDIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.to_path_buf())
            .join(".zshrc"),
    }
}

fn block(shell: &str) -> String {
    let body = match shell {
        "fish" => "maclean completion fish | source".to_string(),
        "bash" => "if command -v maclean >/dev/null 2>&1; then\n  eval \"$(maclean completion bash 2>/dev/null)\"\nfi".to_string(),
        _ => "if command -v maclean >/dev/null 2>&1; then\n  (( $+functions[compdef] )) || { autoload -Uz compinit && compinit -i; }\n  eval \"$(maclean completion zsh 2>/dev/null)\"\nfi".to_string(),
    };
    format!("{}\n{}\n{}\n", BEGIN, body, END)
}

pub fn completion_installed(shell: &str, home: &Path) -> bool {
    fs::read_to_string(completion_file(shell, home)).is_ok_and(|text| text.contains(BEGIN))
}

pub fn add_completion(shell: &str, home: &Path) -> Result<ShellChange, String> {
    let file = completion_file(shell, home);
    let existing = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(denied(&file, error)),
    };
    if existing.contains(BEGIN) {
        return Ok(change("completion", &file, false, format!("Completion is already on in {}.", file.display())));
    }
    let mut text = existing;
    // A bash login shell reads only the first of .bash_profile, .bash_login
    // and .profile. Creating .bash_profile would silently stop ~/.profile
    // (where rustup, nix and others put PATH) from loading, so keep it.
    if shell == "bash"
        && text.is_empty()
        && !file.exists()
        && file.file_name().is_some_and(|name| name == ".bash_profile")
        && home.join(".profile").exists()
    {
        text.push_str("# Keeps ~/.profile loading now that this file exists.\n[ -f \"$HOME/.profile\" ] && . \"$HOME/.profile\"\n");
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&block(shell));
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| denied(parent, error))?;
    }
    // fs::write follows a symlinked dotfile instead of replacing it.
    fs::write(&file, text).map_err(|error| denied(&file, error))?;
    Ok(change("completion", &file, true, format!("Completion on: added to {}. Open a new Terminal window.", file.display())))
}

pub fn remove_completion(shell: &str, home: &Path) -> Result<ShellChange, String> {
    let file = completion_file(shell, home);
    let Ok(text) = fs::read_to_string(&file) else {
        return Ok(change("removeCompletion", &file, false, "Completion was not on.".into()));
    };
    let Some(start) = text.find(BEGIN) else {
        return Ok(change("removeCompletion", &file, false, "Completion was not on.".into()));
    };
    // Without the end marker the block's extent is unknown: removing "to the
    // end of the file" could take the user's own lines with it.
    let Some(end) = text[start..].find(END).map(|offset| start + offset + END.len()) else {
        return Err(format!(
            "The MacLean completion block in {} has no end marker ({}), so it was left as is. Remove the lines by hand.",
            file.display(),
            END
        ));
    };
    let mut before = text[..start].to_string();
    let mut after = text[end..].trim_start_matches('\n').to_string();
    while before.ends_with("\n\n") {
        before.pop();
    }
    if before.is_empty() {
        after = after.trim_start().to_string();
    }
    let rest = before + &after;
    if shell == "fish" && rest.trim().is_empty() {
        fs::remove_file(&file).map_err(|error| denied(&file, error))?;
    } else {
        fs::write(&file, rest).map_err(|error| denied(&file, error))?;
    }
    Ok(change("removeCompletion", &file, true, format!("Completion off: removed from {}.", file.display())))
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    #[test]
    fn a_block_without_its_end_marker_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let rc = home.path().join(".zshrc");
        let text = format!("export A=1\n{}\neval stuff\nexport KEEP=me\n", BEGIN);
        std::env::remove_var("ZDOTDIR");
        fs::write(&rc, &text).unwrap();
        assert!(remove_completion("zsh", home.path()).is_err());
        assert_eq!(fs::read_to_string(&rc).unwrap(), text);
    }

    #[test]
    fn a_new_bash_profile_keeps_profile_loading() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join(".profile"), "export PATH=$HOME/.cargo/bin:$PATH\n").unwrap();
        let change = add_completion("bash", home.path()).unwrap();
        assert!(change.changed);
        let written = fs::read_to_string(home.path().join(".bash_profile")).unwrap();
        assert!(written.starts_with("# Keeps ~/.profile loading"), "{written}");
        assert!(written.contains(BEGIN));
        assert!(remove_completion("bash", home.path()).unwrap().changed);
        let after = fs::read_to_string(home.path().join(".bash_profile")).unwrap();
        assert!(after.contains(". \"$HOME/.profile\"") && !after.contains(BEGIN), "{after}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_block_is_added_once_and_removed_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let rc = home.path().join(".bash_profile");
        fs::write(&rc, "export A=1").unwrap();
        assert!(add_completion("bash", home.path()).unwrap().changed);
        assert!(!add_completion("bash", home.path()).unwrap().changed, "not twice");
        let text = fs::read_to_string(&rc).unwrap();
        assert!(text.starts_with("export A=1\n\n# >>> maclean completion >>>"));
        assert_eq!(text.matches(BEGIN).count(), 1);
        assert!(completion_installed("bash", home.path()));
        assert!(remove_completion("bash", home.path()).unwrap().changed);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "export A=1\n");
        assert!(!completion_installed("bash", home.path()));
    }

    #[test]
    fn zsh_block_loads_compinit_only_when_missing() {
        let home = tempfile::tempdir().unwrap();
        add_completion("zsh", home.path()).unwrap();
        let text = fs::read_to_string(completion_file("zsh", home.path())).unwrap();
        assert!(text.contains("(( $+functions[compdef] )) ||"));
        assert!(text.contains("maclean completion zsh"));
    }

    #[test]
    fn fish_gets_its_own_file_which_goes_away_again() {
        let home = tempfile::tempdir().unwrap();
        add_completion("fish", home.path()).unwrap();
        let file = home.path().join(".config/fish/completions/maclean.fish");
        assert!(fs::read_to_string(&file).unwrap().contains("maclean completion fish | source"));
        remove_completion("fish", home.path()).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn links_replace_only_maclean_links() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let app = root.join("MacLean.app/Contents/Resources/bin");
        fs::create_dir_all(&app).unwrap();
        let binary = app.join("maclean");
        fs::write(&binary, "").unwrap();
        let old = root.join("Old/MacLean.app/Contents/Resources/bin/maclean");
        let bin = root.join("bin");

        let made = link(&bin, &binary, &[]).unwrap();
        assert!(made.changed);
        assert_eq!(fs::read_link(bin.join("maclean")).unwrap(), binary);
        assert!(!link(&bin, &binary, &[]).unwrap().changed, "already right");

        fs::remove_file(bin.join("maclean")).unwrap();
        symlink(&old, bin.join("maclean")).unwrap();
        assert!(link(&bin, &binary, &[]).unwrap().changed, "an older MacLean link is replaced");

        let found = links(&[bin.clone()], &binary);
        assert_eq!(found.len(), 2, "maclean and the mc alias");
        assert!(found.iter().all(|info| info.ours && info.current));

        fs::remove_file(bin.join("maclean")).unwrap();
        fs::write(bin.join("maclean"), "#!/bin/sh\n").unwrap();
        assert!(link(&bin, &binary, &[]).is_err(), "someone else's file stays");
        assert_eq!(fs::read_to_string(bin.join("maclean")).unwrap(), "#!/bin/sh\n");
    }

    #[test]
    fn mc_is_linked_beside_maclean_unless_another_mc_exists() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let app = root.join("MacLean.app/Contents/Resources/bin");
        fs::create_dir_all(&app).unwrap();
        let binary = app.join("maclean");
        fs::write(&binary, "").unwrap();
        let bin = root.join("bin");

        link(&bin, &binary, &[bin.clone()]).unwrap();
        assert_eq!(fs::read_link(bin.join("mc")).unwrap(), binary);
        assert_eq!(links(&[bin.clone()], &binary).len(), 2);
        unlink_from(&[bin.clone()], &binary).unwrap();
        assert!(fs::symlink_metadata(bin.join("mc")).is_err() && fs::symlink_metadata(bin.join("maclean")).is_err());

        // Midnight Commander elsewhere on the PATH keeps its name.
        let brew = root.join("brew");
        fs::create_dir_all(&brew).unwrap();
        fs::write(brew.join("mc"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(brew.join("mc"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let made = link(&bin, &binary, &[brew.clone(), bin.clone()]).unwrap();
        assert!(fs::symlink_metadata(bin.join("mc")).is_err());
        assert!(made.message.contains("not added"), "{}", made.message);

        // An mc file in the same folder is left alone, and maclean still links.
        fs::remove_file(bin.join("maclean")).unwrap();
        fs::write(bin.join("mc"), "mine").unwrap();
        let made = link(&bin, &binary, &[bin.clone()]).unwrap();
        assert_eq!(fs::read_to_string(bin.join("mc")).unwrap(), "mine");
        assert!(made.changed && fs::read_link(bin.join("maclean")).is_ok());
    }

    #[test]
    fn a_home_folder_on_the_path_is_preferred() {
        let home = tempfile::tempdir().unwrap();
        let local = home.path().join(".local/bin");
        fs::create_dir_all(&local).unwrap();
        let (dir, admin) = recommended_dir(home.path(), &[PathBuf::from("/usr/bin"), local.clone()]);
        assert_eq!(dir, local);
        assert!(!admin);
        let (dir, _) = recommended_dir(home.path(), &[PathBuf::from("/usr/bin")]);
        assert_eq!(dir, PathBuf::from("/usr/local/bin"), "not on the PATH: the system folder");
    }
}
