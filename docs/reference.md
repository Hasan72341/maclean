# MacLean reference

[Back to the README](../README.md)

[Install and updates](#installing-and-updating) · [App guide](#swiftui-app) · [Commands](#commands) · [Mole compatibility](#cli-compared-with-mole) · [Architecture](#architecture)

## Installing and updating

```sh
curl -fsSL https://raw.githubusercontent.com/hasan72341/maclean/main/scripts/install.sh | bash
```

The release includes a Homebrew cask. From a checkout, use:

```sh
brew install --cask ./packaging/Casks/maclean.rb
```

MacLean requires Apple silicon and macOS 13 or newer. The installer:

1. downloads the Apple silicon build from the latest
   [Apple silicon update feed](../packaging/apple-silicon/latest.txt);
2. verifies its SHA-256;
3. signs it with a local code-signing identity (a self-signed certificate created
   once on your Mac), so no Apple Developer ID or notarization is needed and no
   Gatekeeper prompt appears (official releases can additionally be Developer
   ID-signed and notarized; the one-line installer still signs locally so it works
   without an Apple account);
4. installs it to `/Applications` (or `~/Applications`);
5. repoints the realtime agent at the new copy;
6. opens the app.

Running the same command again updates MacLean.

- Build on your own Mac instead: `curl -fsSL https://raw.githubusercontent.com/hasan72341/maclean/main/scripts/install.sh | bash -s -- --from-source`, or
  `git clone https://github.com/hasan72341/maclean && cd maclean && scripts/package-app.sh`
  (needs Xcode or the Command Line Tools; takes about 2 minutes).
- Uninstall: `curl -fsSL https://raw.githubusercontent.com/hasan72341/maclean/main/scripts/install.sh | bash -s -- --uninstall` removes MacLean and all its files (add `--keep-data` to keep settings and history).

The signature is made locally, but it is not ad hoc: the installer creates one
self-signed identity on first use and every later install and in-app update reuses it.
Its designated requirement (`identifier "xyz.nyora.maclean" and certificate leaf =
H"…"`) is the same for every build, so macOS sees the same app across updates and
Full Disk Access and other permissions persist. The identity lives in its own
keychain at `~/Library/Application Support/MacLean/signing/`; your login keychain and
the keychain search list are never touched (the keychain is passed to `codesign`
directly and the certificate does not need to be trusted).

The one exception is the first update from a build older than the local identity
(those were ad hoc signed, which macOS treats as a new app every time): that update
still loses permissions once, and the app says so. After that, updates keep them.

If creating or using the identity fails, the installer and updater fall back to the
old ad-hoc signature and say that permissions will need to be granted again, rather
than failing the install.

### When something can't be deleted

If a removal leaves items behind (root-owned leftovers, locked files), MacLean lists
them with the exact path and the reason. For each one you can:

1. **Try as Administrator.** macOS asks for your password once per session, or for
   Touch ID when it is enabled in Settings › Permissions Guide; every
   later administrator action reuses the grant. The items move to your Trash and are
   owned by you again, so the Trash can be emptied. Launch items are unloaded first.
2. **Remove it yourself.** If something still remains, use **Copy path**,
   **Show in Finder**, or the ready-made `sudo rm` commands.

MacLean never offers the administrator retry or the commands for paths it refuses
on purpose: macOS system files, protected folders such as `~/Documents`,
keychains, and symbolic links.

## Getting around

- **Search (⌘K)** finds any screen or tool by name, by its initials or by what
  it is for ("dns", "fda", "uninstall"), wherever it lives, and opens it. Before
  anything is typed it lists the screens you were on last.
- **The sidebar** lists the nine sections in groups: Free up space (Cleanup,
  Storage, Applications, Developer), This Mac (Monitor, Performance) and Safety
  (Protection, Privacy), with Settings and the free space at the bottom. ⌘1–⌘9
  open them from the top down. The app opens on Cleanup.
- **The tabs** under a screen's title are the main pages of that section. Pages
  that do not fit, and the less used ones, are in the More menu at the end.
- **Back and Forward** (⌘[ and ⌘], or a mouse's side buttons) return to
  wherever you were, in this section or another. A page keeps
  its scroll position when you come back to it. Esc and ⌘↑ go up within the
  section.

## Screen sizes and interface size

The window fits any screen, down to 760×520. The sidebar collapses to icons when
the window is narrow (⌃⌘S toggles it). To make everything larger or smaller, use
Settings › General › Interface size (85–130%) or ⌘+ / ⌘− / ⌘0.

## Full Disk Access

MacLean isn't in the Full Disk Access list until you add it, because macOS doesn't
let apps add themselves. Settings › Full Disk Access has a MacLean tile you can drag
into the list. It then re-checks by itself until access works.

## Updates

MacLean checks GitHub releases at launch and every 6 hours. You can turn this off
in Settings › About & Updates.

When a newer release is out, every running copy shows:

- an update popup in the window;
- a macOS notification with an **Update** button;
- an update row in the menu bar panel.

**Update** downloads the release with a progress bar and checks its SHA-256. It then
replaces the app and signs it with the same local identity the installer uses, so the
designated requirement does not change and permissions (Full Disk Access among them)
survive the update. Settings and history are kept.

To ship an update, bump `VERSION`, commit, and run `scripts/release.sh --publish`.
The text in `RELEASE_NOTES` (or `dist/NOTES.md`) shows in the popup.

Releases also carry `appcast.xml` in Sparkle 2 format (and the Homebrew cask),
alongside the `latest.txt` the built-in updater reads. A release can be signed
with a Developer ID and notarized in the same step:

```sh
MACLEAN_SIGN_IDENTITY="Developer ID Application: … (TEAMID)" \
MACLEAN_NOTARY_PROFILE=maclean-notary \
scripts/release.sh --publish
```

`scripts/developer-sign.sh` signs every nested Mach-O and the bundle with the
hardened runtime and `packaging/MacLean.entitlements`;
`scripts/notarize.sh` submits a zip with `notarytool`, staples the app and runs
`spctl`. Without those variables the release remains locally signed, exactly as
before. `MACLEAN_SPARKLE_ED_KEY=/path/to/Sparkle/bin/sign_update` adds the EdDSA
signature to the appcast.

## Building and releasing

| Command | What it does |
|---|---|
| `scripts/package-app.sh` | `dist/MacLean.app` for Apple silicon (arm64) |
| `scripts/release.sh [--publish]` | Apple silicon build, `.tar.xz` and `.zip`, source tarball, `latest.txt`, Sparkle `appcast.xml`, Homebrew `maclean.rb`. `--publish` pushes and creates the GitHub release `v<VERSION>` (needs `gh`) |
| `scripts/developer-sign.sh` | Developer ID + hardened runtime + entitlements; used by `release.sh` when `MACLEAN_SIGN_IDENTITY` is set |
| `scripts/notarize.sh` | `notarytool` submit, staple and `spctl`; used when `MACLEAN_NOTARY_PROFILE` is set |
| `swift scripts/make-icon.swift <dir>.iconset` | redraws the app icon (`packaging/AppIcon.icns`) |

The version comes from `VERSION`.

## Build

Requires an Apple silicon Mac, macOS 13 or newer, Swift 6, and Rust.

```sh
scripts/package-app.sh
open dist/MacLean.app
dist/maclean help
```

For the Rust command alone, run `scripts/build-rust.sh`.

## SwiftUI app

A native frontend lives in `Sources/MacLeanApp` with ~200 screens across nine
sections. Every section keeps its own stack of screens (breadcrumbs, Esc), the
window keeps a history across them (Back and Forward), a catalog of the screens
feeds the search and the tabs (`Foundation/NavCatalog.swift`), and every
screen calls MacLeanCore directly:

- **Monitor** — live CPU/per-core/memory/swap/disk I/O/network/battery graphs
  (2 s sampling by default), health score, processes with quit/force quit, volumes, system info
- **Cleanup** — Smart Scan with per-category progress,
  category → rule → item drill-down, selective cleaning, Trash bins, editable rules,
  custom rules, scan options, history, and Deep Clean (Mail Trash, Photos duplicates,
  document versions, deleted users, system caches)
- **Applications** — app detail, uninstall plans with leftovers, reset, unused/large/
  recent apps, vendors, orphaned leftovers, extensions, running apps, updates, and
  uninstall entry points: drag an `.app` onto the window, use the Finder Quick
  Action **Uninstall with MacLean**, or open `maclean://uninstall?path=…`. All
  three open the same full plan (every file, size and checkbox), and removals
  follow the removal setting below.
- **Developer** — one section for code work: Homebrew, project build files
  (`maclean purge`, with the folders it searches editable in the app and shared
  with `~/.config/mole/purge_paths`), developer caches (Xcode, package managers),
  AI tool data, and the command-line tool (put `maclean` on your PATH, turn tab
  completion on or off, see recent engine runs).
- **Homebrew** (in Developer) — formulae and casks with versions/outdated state, search and
  install, uninstall, upgrade all/one, services, taps and maintenance
  (`brew update`, `doctor`, `cleanup`). The SwiftUI screens call the same Rust
  `brew` JSON the CLI exposes; there is no second package manager or deletion
  path.
- **Privacy** — browser data per browser, recent items, TCC permissions by service
  and app, saved state, quarantine events, shell history, clipboard, Wi-Fi networks
- **Performance** — startup items/agents/daemons/login items with disable/remove,
  snapshots, memory, heavy consumers, and maintenance tasks with live output
- **Storage** — Space Lens drill-down, large & old files, duplicates, similar
  images, disk images, project build files, downloads, file types, cloud, mail attachments, empty folders
- **Protection** — scan profiles, findings, quarantine vault, realtime monitor and
  alerts, and the virus database
- **Settings** — appearance, monitoring, history, statistics, Full Disk Access,
  Command-Line Tool, app data, licenses

Removals always ask for confirmation, go through the engine's validating cleaners,
and are recorded in `~/Library/Application Support/MacLean/activity.json`. They
delete permanently by default; **Settings → General → Default removal → Move to
Trash** sends them to the Trash instead, in the app and the CLI alike.

UI smoke test (renders every section and argument-free screen to PNGs, then quits;
add `--env MACLEAN_SMOKE_SCAN=1` to also capture a read-only Smart Scan in progress,
`--env MACLEAN_SMOKE_LEFTOVERS=1` to create files of a made-up removed app and remove
them end to end from the Leftovers screens):

```sh
open -g -n --env MACLEAN_SMOKE_DIR=/tmp/maclean-smoke dist/MacLean.app
```

A smoke run stays out of your way: no Dock icon, never in front, its windows behind
the wallpaper. `--env MACLEAN_SMOKE_PRESS=cleanup,space` (or `screen` with
`MACLEAN_SMOKE_SECTION` and `MACLEAN_SMOKE_SCREEN`) presses every button of those
sections and lists the ones that do not react in `press.txt`. It lets go outside the
button, so nothing runs. On Project Build Files it also makes real clicks that open,
tick, untick and fold projects.

### Menu bar

MacLean puts an "m." mark in the menu bar. It keeps running after the main window
closes; clicking the Dock icon brings the window back. The panel shows:

- the health score;
- real-time protection status, with Turn On or Review alerts;
- live CPU, memory, disk-free and network tiles with graphs (click a tile to open its screen);
- the battery;
- one-click **Scan → Clean** for safe junk, **Free** memory (asks for the administrator
  password once per session, or Touch ID when enabled) and **Empty Trash**;
- the three busiest apps;
- **Sentinel**: clean leftovers when an app is moved to Trash (off by default;
  ask first, or automatically remove only the safe, auto-selected leftovers).

**Settings › Menu Bar & Background** controls how MacLean runs:

- keep running when the window is closed (off: closing the window quits);
- show in the Dock (off: a menu-bar-only app);
- open the window at launch (off: start quietly in the menu bar);
- open at login;
- which panel sections appear;
- notifications for new threats from the realtime agent, which are posted even
  while the window is closed;
- Sentinel: watch the Trash for apps and either notify you (then open App
  Leftovers) or clean the safe leftovers automatically.

Hiding both the Dock icon and the menu bar item is not allowed, so the app always stays
reachable. The gear button sets what appears next to the icon (icon only, CPU %, memory % or free
space), Open at login, and whether the item is shown at all. The icon turns into a red
shield when there are threat alerts. Smoke: `--env MACLEAN_SMOKE_MENU=1` renders the
panel in light and dark mode.

### Space Lens

**Storage › Space Lens** maps a disk or folder by size.

- **Engine** (`LensTree.swift`): one parallel walk builds the whole tree. Drilling into
  any folder afterwards is instant, with no rescan. Sizes are allocated bytes and match `du`.
  - Hard links count once and symlinks are not followed.
  - A scan of `/` skips `/System/Volumes`, `/Volumes`, other mounts and the virtual
    `/.nofollow` and `/.resolve` trees, and enters each folder (by file ID) only once, so
    APFS firmlinks and path aliases are not double-counted.
  - Each folder keeps its large entries and folds the long tail of tiny ones into a
    "N smaller items" entry, so memory stays small on million-file trees.
  - Every folder carries per-type totals (apps, video, audio, images, documents,
    archives, developer, other). The scan records the largest files and lists
    unreadable folders.
  - Progress is live and the scan can be cancelled.
  - About 30 s for 1.68 M files / 349 GB on this Mac (`du -sk` takes 47 s for the total
    alone). A full `/` scan: 2.63 M files / 451 GB in about 95 s, peak memory ~0.5 GB
    for the home folder. Totals can exceed the disk's used space because APFS clones
    are counted per file, as `du` does.
- **Full-disk scans as administrator**: scanning `/` asks for the administrator password
  once per session, or Touch ID when enabled in Settings › Permissions Guide, then the bundled CLI (`maclean lens / --archive F --progress-file P`)
  walks the disk as root and hands the map back. Live counters come from the progress file, and Cancel
  creates `P.cancel`, which stops the root scan. If the prompt is dismissed, the scan runs
  without elevation and says so. `MACLEAN_LENS_NO_ADMIN=1` disables this;
  `MACLEAN_LENS_ADMIN_DRYRUN=1` runs the same pipeline unelevated (tests).
- **Saved maps** (`LensArchive.swift`): every finished scan is saved to
  `~/Library/Caches/MacLean/Lens` (compact binary, ~55 MB for the home folder, newest 8
  kept) and saved again after removals. Opening a scanned place after relaunch loads the
  map in under half a second, with a "Saved map from … · Rescan now" banner; the start
  screen lists saved maps and shows their sizes on the place tiles.
- **UI**:
  - A start screen with disk usage and common places (plus external volumes and
    "Choose Folder…").
  - A live scan view showing files/s, size found, folders and the current path, with Cancel.
  - The explorer offers three interactive charts:
    - **Sunburst**: four rings deep; click the centre to go up.
    - **Bubbles**: packed circles with their children nested inside.
    - **Treemap**: squarified, two levels.
  - Hover shows details. The explorer also has a breadcrumb trail, a "what's inside"
    breakdown by type, and a selectable list with the selection dock.
  - Selection is whole-row: click anywhere on a selectable row to select or deselect it,
    shift-click to extend the range, and the checkbox and tint show the state. A lock marks
    a path the engine will not remove (those rows open instead). Double-click or the row's
    chevron opens a folder. Hovering a chart slice keeps it in the line beneath the chart,
    where Select picks it without aiming at the shape.
  - Sub-screens: **Largest files here**, **File types here** and **Smaller Items**, which
    lists and measures every entry folded into "N smaller items" so they can be
    selected and removed; the map's totals update in place.
  - Removals use the validating removal path, and the open tree is updated in place.
- CLI: `maclean lens <path> [--depth N] [--top N] [--verbose]` uses the same engine.
- Smoke: `--env MACLEAN_SMOKE_LENS=1` builds a test folder, scans it and checks totals,
  aggregation, kinds and the largest-files list. It captures all three charts, drills
  in, removes a folder, removes five grouped small files, then reloads the map from disk.
  `--env MACLEAN_SMOKE_LENS_DISK=1` scans `/` in the app and compares the total with the
  disk's allocated space.

### App leftovers

Leftover detection lives in the engine (`Leftovers.swift`) and is shared by the
uninstaller, the app's **Applications › Leftovers** screens and `maclean leftovers`.

- **Identity**: an app is described by its main bundle ID, the IDs of embedded login
  items, XPC services, extensions and helpers, its names/executable and its signing team.
- **Locations**: 23 places in `~/Library`: Application Support, Caches, Preferences and
  ByHost preferences, saved state, sandbox and group containers, application scripts,
  HTTP storage, WebKit, cookies, logs, crash/hang reports, the recent-documents list,
  Internet plug-ins, preference panes, Quick Look, Spotlight, services, screen savers,
  autosave, Sparkle update caches. For removed apps the search also covers
  `/Library/Application Support`, `Caches`, `Preferences`, `Logs`, launch agents and
  daemons (user and system) and `/Library/PrivilegedHelperTools`.
- **Matching** uses no list of known apps or suffixes. An entry belongs to the app when
  it is named after one of its IDs, or a longer ID (`<id>.ShipIt`, `<id>.<host-uuid>`)
  that the system does not have registered as a separate app. Launch Services is
  asked, so a sibling product (`com.vendor.app.lite`) installed anywhere is never touched.
  Name-only matches and group containers are listed but not pre-selected. A developer
  team's shared containers are never attributed to a single app. Launch items match on
  their label or a program path inside the app bundle.
- **Removed apps**: IDs that no installed app owns are grouped per app (helper IDs fold
  into the parent). "Installed" is decided by the Mac itself, so it works on any system:
  Launch Services registrations (any volume or folder), loaded launchd jobs and launch
  agents whose program still exists, an Applications walk (including subfolders and
  `/Volumes/*/Applications`), Spotlight's app list when indexing is on, iOS app wrappers,
  and macOS system apps. Code-host and framework namespaces (`com.github`, `com.electron`…)
  are never treated as one vendor. Each group gets a
  confidence level from where its files are, how long they have been idle, whether the
  app is sitting in the Trash, and whether another app from the same vendor is installed.
- **System-wide leftovers**: a launch agent/daemon counts only when the program it runs
  no longer exists, and a privileged helper only when no launch daemon references it.
  Services that ship with macOS (namespaces read from `/System/Library/Launch*`) and
  rotated log files are never reported. Items in `/Library` are flagged "needs
  administrator"; if the normal Trash move is refused, the result card offers the
  shared administrator grant (asked once per session; the exact Terminal commands are there too) to finish the job.
- **Removal** goes through `ArtifactCleaner` (root-scoped, identity-checked; deletes unless Settings say Move to Trash).
  Groups can be ignored, and the result card links to the Trash and cleanup history.

### System Settings links

Screens that correspond to a System Settings pane show a link in their header (Battery,
Network, Storage, Login Items, Extensions, Software Update, Spotlight, Time Machine, each
Privacy & Security permission…). App detail lists the app's privacy grants with a button
to the exact pane, plus Notifications, Login Items, Extensions, Full Disk Access and App
Management. Pane IDs are not hard-coded per macOS version: at launch MacLean reads
the Settings extensions shipped with the running macOS, uses a pane ID only if that
version declares it (falling back to the classic preference-pane ID, then to System
Settings itself), and appends a Privacy anchor only if the Privacy & Security
extension knows it. ⌘, opens MacLean's own settings; the **Go** menu jumps to sections and panes.

### Editable rules

Cleanup → Rules lets you switch any rule off, and edit a built-in rule's name, risk,
auto-select and excluded names (and the age limit of large-file rules). Locations of
built-in rules are fixed. **New Rule** adds a custom rule for a folder inside your
home folder, in one of three modes: each entry inside the folder, the folder as a
whole, or large files (report only). Every rule has a read-only **Test** that lists
what it would find right now, and drafts can be tested before saving.

Edits live in `~/Library/Application Support/MacLean/rules.json` (override with
`MACLEAN_RULES_FILE`) and are used by both the app and the CLI. They can be exported
and imported. Custom rules are validated by the engine: they must stay inside the
home folder, cannot target top-level folders such as Documents or Downloads, and can
never touch Keychains, Mail, Messages, Photos, iCloud Drive, cookies, SSH/GPG/AWS keys
or MacLean's own data. Custom rules never run as root.

Scan logs are written to `~/Library/Application Support/MacLean/scan-logs` (the 20
most recent are kept).

```sh
swift run MacLeanApp
# or
scripts/package-app.sh   # dist/MacLean.app
```

The GUI drives the bundled engine, the Rust CLI at
`Contents/Resources/bin/maclean`, and decodes its JSON; it does not scan,
measure or remove anything itself. `Contents/MacOS/maclean` is a link to that
binary. The app must ship it with the rules and YARA binaries in
`Contents/Resources`.

### Realtime XPC monitor

`maclean-monitor` is the Rust agent (`rust/crates/maclean-monitor`): a per-user
LaunchAgent that watches `~/Downloads`, `~/Desktop`, `~/Documents`,
`~/Library/Application Support`, `~/Library/LaunchAgents`, `/Library/LaunchAgents`,
`/Library/LaunchDaemons`, and `/Applications`. It uses Apple's native APIs
directly — FSEvents for changes (debounced in `monitor_engine.rs`) and libxpc for
its Mach service — then scans the changed files with the loaded corpus (including
YARA) and persists findings to
`~/Library/Application Support/MacLean/alerts.json`.

The GUI installs the agent with `launchctl bootstrap gui/$UID`; the agent owns a
Mach XPC service named `xyz.nyora.maclean.monitor` and answers JSON requests for
start/stop/status/alerts/scan/quarantine. The app talks to it through libxpc as
well, so no Objective-C XPC interface or privileged helper is involved. There is
**no privileged helper** and no root escalation.
The monitor defaults to `https://corpus.nyora.xyz/panther_corpus.sqlite`; the CLI
still requires an explicit `--corpus` so builds without that corpus remain
usable. Quarantine moves a file into
`~/Library/Application Support/MacLean/Quarantine/<uuid>/` with a JSON record.

You can run the agent in the foreground for debugging, or ask a running agent
over XPC:

```sh
scripts/build-rust.sh
dist/maclean-monitor --foreground --watch ~/Downloads \
  --corpus ~/corp/panther_corpus_plaintext.sqlite --state-dir /tmp/maclean-monitor
dist/maclean-monitor --probe status     # status|alerts|start|stop|scan|clearAlerts
```

The XPC service is only registered when launchd starts the agent. The GUI's
Realtime screen writes the LaunchAgent plist and starts it after confirmation.

**Sentinel.** The same agent has an independent FSEvents stream for `~/.Trash`
(the normal malware watch still excludes the Trash). When an app bundle lands
there and Sentinel is enabled, it records an `app-trashed` alert; the menu bar
and Settings › Menu Bar & Background can ask (a notification opens the App
Leftovers review) or auto-clean only the safe, auto-selected leftovers through
the existing `ArtifactCleaner`. The XPC command is `setSentinel`; the persisted
`sentinelEnabled` flag is returned by `status`. Sentinel is opt-in, works even
while realtime malware monitoring is stopped, and never invents a second
deletion path.

### Deep scan and protected stores

The **Cleanup → Deep Clean** screen and `maclean deep` combine the modules that macOS
protects:

- **TCC permissions** — reads `~/Library/Application Support/com.apple.TCC/TCC.db`
  (falling back to `/Library/Application Support/com.apple.TCC/TCC.db`) and lists
  service/client/auth state. `permissions --reset <service> --bundle <bundle>
  --apply --yes` uses Apple's `tccutil`; maclean never edits `TCC.db`.
- **Mail Trash** — finds `Deleted Messages`/`Trash` `.mbox` mailboxes and counts
  `.emlx` messages and bytes. `mail --trash --apply --yes` moves those messages to
  the macOS Trash; Mail may rebuild its index.
- **Photos duplicates** — hashes `.photoslibrary/originals` and reports exact
  duplicates plus optional dHash similar images. `photos --apply --yes` keeps the
  first file in each exact group and moves the rest to the macOS Trash; back up the
  library first and let Photos repair it.
- **Deleted users** — `.dmg` installers left in `/Users/DeletedUsers` (matching the
  original task, which does not scan whole deleted home directories).
- **Document versions** — `documentversions` and Deep Clean use the disassembly-confirmed
  Sketch and Apple iWork content types, `NSFileVersion`, and the original
  4-hour sibling-version selection window. Removal is per version through
  `NSFileVersion`, not container deletion.
- **System caches and logs** — sizes `/Library/Caches`, `/Library/Logs`,
  `/private/var/log`, `/private/var/db/diagnostics`, and `/private/var/db/uuidtext`.
- **Universal binaries** — enumerates app and nested Mach-O binaries, reads architectures via `lipo -archs`, and estimates thin savings. `system --thin <arch> --apply --yes` backs up each binary, thins it, and re-signs the app ad-hoc; it restores the backup if either step fails.
- **Unused translations** — lists each app's `Contents/Resources/*.lproj` folders for languages outside your preferred languages (System Settings › Language & Region), always keeping `Base` and the app's development region. `system --translations --apply --yes` moves them to the Trash (one "<App> translations" folder per app), then re-signs the outer bundle ad hoc with its entitlements and hardened runtime kept; `--restore` puts them back. Apple apps, Mac App Store apps, apps whose entitlements need their developer's signature, running apps and apps that would free under 256 KB are left alone. Apps owned by another user need `sudo` (the app asks for Touch ID once).

Root-only cleanup is explicit: `sudo maclean system --apply --yes --permanent
--include deleted-user --include system-cache`. Document versions are cleaned
with `maclean documentversions --apply --yes` or
`--include document-version`. Universal thinning can still break vendor
signatures, hardened-runtime entitlements, or app updates, even with a backup;
test the app afterward.

## Commands

| Command | What it does |
|---|---|
| `scan` | Read-only scan of all junk categories, or one with `--category` |
| `clean` | Remove scanned junk; dry run unless `--apply --yes` |
| `uninstall <app>` | Plan/remove an app bundle and its leftovers |
| `leftovers` | Read-only list of leftovers of removed apps, grouped with confidence |
| `privacy` | Browser history, cookies, autofill, sessions, recent items |
| `performance` | Startup items, local snapshots, memory; `--remove`, `--flush-dns` |
| `duplicates` | Exact duplicates by SHA-256, or `--similar-images` via dHash |
| `lens [path]` | Disk-usage tree from a full parallel scan (`--depth`, `--top`, `--verbose`) |
| `mail` | Mail attachments and Mail Downloads; `--trash` reports or moves Deleted Messages to Trash |
| `permissions` | TCC permission grants; `--reset <service> --bundle <bundle> --apply --yes` |
| `photos` | Exact/similar duplicate originals; `--apply --yes` moves exact extras to Trash |
| `system` | Deleted users, document versions, system caches/logs, universal binaries, unused translations; root cleanup, `--thin` and `--translations` |
| `documentversions` | Document versions via Spotlight discovery + NSFileVersion |
| `deep` | All protected-store modules in one report |
| `diskimages` | Old, large `.dmg`/`.iso`/`.sparseimage` files |
| `purge` | Rebuildable project folders: `node_modules`, Cargo `target`, SwiftPM `.build`, `.next`, `Pods`, Gradle `build`, virtualenvs…; `--paths` lists the folders searched, `--add-path`/`--remove-path <dir>` and `--reset-paths` edit them |
| `shell` | Terminal setup: status as JSON; `--link [--dir <dir>]` puts `maclean` on the PATH with `mc` beside it as a short alias (replaces only MacLean's own links; the alias is skipped when another program called `mc`, such as Midnight Commander or the MinIO client, is installed), `--unlink` removes both, `--completion [zsh\|bash\|fish]` / `--remove-completion` add or remove one marked block in the shell's startup file; changes need `--apply --yes` |
| `cloud` | Local Dropbox/OneDrive/Google Drive/iCloud usage and large files |
| `updates` | Pending macOS updates (`softwareupdate -l`) |
| `protection` | Security audit using the six `PANScanConfiguration`-equivalent profiles |
| `apps` | Installed applications and sizes; `--unused-days <n>` filters by last use |
| `brew` | Homebrew manager: `--installed`, `--outdated`, `--search <q>`, `--info <name>`, `--services`, `--taps`; mutations (`--install`, `--uninstall`, `--upgrade`, `--upgrade-all`, `--service-start/stop`, `--tap-add/remove`, `--cleanup`, `--update`, `--doctor`) require `--apply --yes`; JSON everywhere |
| `quarantine <path>` | Move a file into the MacLean quarantine with a metadata record |
| `rules` | Every rule with its state (`[off]`, `[edited]`, `[custom]`) |

Categories for `scan`/`clean`: `system`, `dev`, `browser`, `ai`, `updates`,
`trash`, `large`. `scan` and `clean` accept `--verbose` (rules, folders, skipped
entries, findings, timings on stderr) or `--trace` (also every measured path).

### Examples

```sh
maclean scan
maclean scan --category dev --min-size 50
maclean scan --json | jq '.items[0]'

maclean clean                          # dry run
maclean clean --apply --yes            # delete auto-selected items
maclean clean --apply --yes --to-trash # move them to the Trash instead
maclean clean --category system --apply --yes --permanent

maclean uninstall "Binary Ninja"       # dry run
maclean uninstall "Binary Ninja" --apply --yes
maclean uninstall "Binary Ninja" --apply --yes --force  # if it is still running

maclean privacy                        # list, changes nothing
maclean privacy --include-caution --apply --yes  # refuses if a browser is running
maclean privacy --include-caution --apply --yes --force

maclean performance
maclean performance --flush-dns --yes
maclean performance --remove ~/Library/LaunchAgents/com.example.plist --yes

maclean duplicates --path ~/Downloads --min-size 10
maclean duplicates --path ~/Pictures --similar-images

maclean lens ~/Library --depth 2 --top 10
maclean mail --include-caution --apply --yes
maclean diskimages --older-than 60 --min-size 200
maclean purge                          # dry run over ~/Projects, ~/Developer, ~/Code, ~/Desktop…
maclean purge --path ~/work --recent-days 30 --apply --yes
maclean cloud --min-size 500
maclean updates
maclean protection --profile protected
maclean protection --profile protected --clamav
maclean protection --profile protected --corpus ~/corp/panther_corpus_plaintext.sqlite
maclean protection --profile protected --no-bundled-rules
maclean protection --profile protected --yara-rules ~/yara-rules
maclean protection --profile protected \
  --corpus https://corpus.nyora.xyz/panther_corpus.sqlite --no-corpus-yara
maclean protection --profile protected-dirs --path ~/Downloads \
  --corpus ~/corp/panther_corpus_plaintext.sqlite
maclean protection --profile paranoid --path ~/Downloads \
  --yara-rules ~/.local/share/maclean/corpus/signature-base/yara

maclean apps --unused-days 180
maclean quarantine ~/Downloads/suspicious.bin --reason "realtime alert" --json

maclean permissions
maclean permissions --reset kTCCServiceCamera --bundle com.example.app --apply --yes
maclean photos --similar
maclean mail --trash
maclean system
maclean system --no-apps      # folders only, without reading every app
maclean deep --json
maclean mail --trash --apply --yes
maclean photos --apply --yes
maclean documentversions --apply --yes
sudo maclean system --apply --yes --permanent --include system-cache
maclean system --thin x86_64 --apply --yes
maclean system --translations                        # list unused app languages
maclean system --translations --keep fr --apply --yes # remove them, keeping French too
```

Exit codes: `0` success, `1` partial failure, `2` usage or safety refusal.

### Interactive menu

Run `maclean` with no arguments on a terminal. A welcome panel shows free disk
space, the macOS version and the chip, and a numbered menu sits below it. Use
the arrow keys or `j`/`k` to move, a digit to jump, Enter to pick and Esc to
leave. Nothing takes over the screen: menus, pickers and confirmations draw in
place below the output, and each result stays in your scrollback as a `⏺` line
with its details under `⎿`. Colours follow MacLean's palette (rose accent, sage
for done, sand for "review", brick for failures) and switch off for pipes and
`NO_COLOR`.

- **Clean** lists junk by category, biggest first.
- **Purge** lists build folders by Git repository, the way `mo purge` does.
  Folders that are in use, recently active, or not ignored by Git are shown in
  sand and left unpicked.
- **Developer** (`maclean dev` on a terminal) groups Xcode, Android, package
  manager and editor data by tool.
- **Swap** (`maclean swap`, and Performance → Free Up Swap in the app) shows
  the swap in use, the swap files in /System/Volumes/VM, and the apps whose
  memory is out of RAM, most first. `maclean swap --quit <name|pid> --yes`
  quits one the way its Quit menu does (`--force` is Force Quit), then shows
  the swap freed. MacLean never removes swap files: they belong to macOS,
  which frees swap once the memory is released. MacLean, the terminal running
  the command and macOS itself are never quit.
- **Analyze** (`maclean analyze [path]` on a terminal) opens a folder browser
  on the finished map. Each row shows a size, a bar, a share and the kind of
  item (Video, Disk image, Archive, Build output, App…), and a "Mostly" line
  says which kinds fill the folder. `→`/Enter opens a folder, `←` goes back,
  `o` shows the item in Finder, `r` maps the folder again (only what changed
  is read) and `q` finishes. Space marks items, and `d`
  deletes the marked items (or the one under the cursor) after a
  confirmation, or moves them to the Trash when that is the setting. Home folders such as Documents, and anything outside your
  home, /Applications, /Users/Shared and other disks, are refused. Sizes
  update without a rescan. Piped, or with `--no-input`, it prints the same
  map as a tree.
- **Status** shows a panel of meters for CPU, memory, swap, disk and battery,
  coloured by how full they are, then the busiest processes. With `--watch` on
  a terminal it redraws in place.
- **History** lists one line per session, then the most recent removals with
  home-relative paths.

**Scopes.** Shift+Tab switches what the menu works on, shown on the line
under it:

| Scope | Menu | Notes |
|---|---|---|
| ⏵ this folder | Purge, Junk, Analyze, Large files, Installer, Duplicates | Everything stays inside the folder you started `maclean` in. Junk means `.DS_Store`, `._` files, `Thumbs.db`, crash logs (`hs_err_pid*.log`, `core.<pid>`), package manager error logs, editor swap and backup files, and `.tmp` files. Files Git tracks are never listed. |
| ⏵⏵⏵ system | Clean, Analyze `/`, Optimize, Status, Touch ID, History | Clean lists system caches, system logs and downloaded macOS updates. sudo asks once, the first time you pick it. |
| ⏵⏵ user | The full menu | Your home folder and apps, as before. |

The menu starts in **this folder** when it opens in a folder inside your
home, other than the home itself and `~/Library`, or on an external disk.
Otherwise it starts in **user** and the cycle skips "this folder".
`maclean --scope folder|user|system` opens the menu in that scope.

The same scopes work in scripts with `--scope` on `clean`, `purge`,
`installer` and `analyze` (dry runs unless `--apply --yes`):

| | `--scope folder` | `--scope user` | `--scope system` |
|---|---|---|---|
| `clean` | Junk in the current folder (or `--path <dir>`) | Caches, logs and app data in your home | System caches and logs, through sudo |
| `purge` | Build folders in the folder | Build folders in your project folders | refused |
| `installer` | Installers in the folder | Installers in Downloads, Desktop and the rest | refused |
| `analyze` | The folder | Your home | `/` |

`maclean clean --path <dir>` and `maclean installer --path <dir>` still
work on their own.

In the pickers:

- Space toggles an item.
- `a` selects all and `i` inverts the selection.
- `g` toggles the whole project or group.
- `r` resets to the defaults.
- Enter moves on to a confirmation where **No is the default**.

Long lists, such as the Uninstall app list, scroll and filter as you type.
Slow scans show a spinner with the elapsed time.

Every removal goes through the same safety checks as `--apply --yes` and
follows the removal setting: deleted, or moved to the Trash. `maclean dev --no-input` prints the report without the picker.

### AI assistants (MCP)

`maclean mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on standard input and output, built into the same binary. It lets an assistant such as Claude Code or Claude Desktop ask the engine what takes space on the Mac and clean it up, with your confirmation for each removal. Each tool runs the engine's `--json` command, the same contract the app uses.

```sh
claude mcp add maclean -- maclean mcp                # scans and removals
claude mcp add maclean -- maclean mcp --read-only    # scans only
```

For Claude Desktop, add this to `claude_desktop_config.json` (use the full path if maclean is not on your PATH):

```json
{ "mcpServers": { "maclean": { "command": "/Applications/MacLean.app/Contents/Resources/bin/maclean", "args": ["mcp"] } } }
```

| Tools | What they do |
| --- | --- |
| `system_status`, `disk_usage` | Health, CPU, memory and disk; the biggest folders under a path |
| `scan_junk`, `scan_rules` | Caches, logs, browser and AI data, update leftovers, Trash, large files; the rules behind them |
| `project_build_files`, `developer_caches` | Build folders per project; Xcode, Android, package-manager, editor and Docker data |
| `folder_junk`, `large_files` | Junk inside one folder (`.DS_Store`, crash logs, editor leftovers); the biggest files under a folder |
| `list_apps`, `app_leftovers`, `uninstall_preview`, `installer_files`, `app_updates` | Apps, what removed apps left, what an uninstall would take, old installers, available updates |
| `homebrew`, `cleanup_history`, `find_duplicates` | Homebrew packages (read-only), past cleanups, identical files |
| `remove_junk`, `remove_build_files`, `remove_folder_junk`, `remove_large_files`, `remove_developer_caches`, `uninstall_app` | Remove what the scans listed, following the removal setting (left out with `--read-only`) |

The removal tools are safe by construction:
- They are left out entirely when the server is started with `--read-only`.
- Every call must pass `confirm: true`, which the assistant is told to set only after you have seen the paths.
- They take paths, not item descriptions. The server scans again and removes only items the engine itself lists at those paths.
- Removals follow MacLean's removal setting: deleted by default, moved to the Trash when Settings say so. The server never changes settings, installs software or asks for admin rights.

## Using a Panther corpus database

`--corpus <sqlite|url>` loads a **user-supplied** Panther-format rule database at
runtime, either from a local path or an HTTPS URL. The database is never bundled,
copied into the repository, or shipped; `.sqlite` files are gitignored. Use it
only if you are entitled to possess it.

Remote corpora are downloaded to `~/Library/Caches/maclean/corpus`, validated for
the SQLite header and a 64 MiB size cap, written atomically with `0600`
permissions, and cached for 24 hours. Use `--corpus-refresh` to bypass the cache
and re-download.

Schema `5.6.1` (2026-10-29) is supported:

- `MalwareRuleHash` / `_Extended` — size + SHA-256 matches (8,061 rules)
- `MalwareRulePath` / `_Extended` — exact path, or parent path + anchored name
  regex (3,708 rules; no globs in this corpus)
- `MalwareRuleLaunchAgent` / `_Extended` — anchored plist basename without
  `.plist`, plus optional contents regex (897 rules)
- `MalwareRuleTeamID` / `_Extended` — Mach-O code-signing Team ID, parsed from
  the embedded CodeDirectory (3,530 rules)
- `MalwareRuleSectionHash` + `MalwareRuleSectionHashData` / `_Extended` —
  SHA-256 of Mach-O sections (82 rules; `__TEXT,__text` and friends)
- `MalwareRuleYara` / `_Extended` — 2,691 YARA rules evaluated by the bundled
  engine, including per-file `file_path`, `file_name` and `file_extension`
  externals
- `MalwareRuleSafariExtension`, `MalwareRuleChromeExtension`,
  `MalwareRuleHomepage`, `MalwareRuleProfile` — browser/profile checks
- `ScanTargetPath` / `ScanExclusionPath` — 40 targets with risk scores, per-target
  depth limits, root requirements and exclusions
- `Metadata` — version and update date

Matching mirrors the decompiled providers: name regexes are anchored as
`^(pattern)$` and case-sensitive; launch-agent names are the plist basename with
`.plist` removed; contents regexes run with dot-matches-line-separators; a path
rule with no name regex matches the path exactly, while one with a name regex
requires the parent path to equal the rule path and the last component to match.
Team IDs are read from the CodeDirectory TeamIdentifier; section hashes are
computed over the exact section bytes. Extended tables are loaded only for
Paranoid (`extendedRulesUsageEnabled`).

### Bundled YARA engine

Release builds carry **YARA 4.5.4** in
`Sources/MacLeanCore/Resources/bin/` as Apple silicon (arm64) binaries with
only macOS system libraries as runtime dependencies:

- `yara` — the regular CLI, used for `--yara-rules`
- `yarac` — compiles multi-file/rule-directory inputs once before scanning
- `maclean-yara` — scans a file list in one process and sets
  `file_path`/`file_name`/`file_extension` per file, so path-based corpus rules
  work correctly
- `YARA-COPYING` — BSD-3-Clause attribution
- `OPENSSL-COPYING` — Apache-2.0 attribution for static OpenSSL
- `rules/signature-base-macos/` — 20 macOS-relevant signature-base rules under DRL 1.1, with `LICENSE` and `ATTRIBUTION.md`

No Homebrew, `yarac`, or system YARA is required at runtime. The engine is built
with the `macho` module, static OpenSSL 3.0.16, and a loop-nesting limit of 32 to
accommodate the corpus rules. Rebuild it with `scripts/vendor-yara.sh`.

Bundled open-source rules:

- The app ships 20 macOS-relevant **Neo23x0/signature-base** rule files in
  `Contents/Resources/maclean_MacLeanCore.bundle/Resources/rules/signature-base-macos`.
- Source commit: `36ab70428fc5b52701b7ee6107c853ff019ed759`; license: Detection
  Rule License 1.1 (`LICENSE` in that directory, attribution in `ATTRIBUTION.md`).
- `maclean protection` uses them by default; `--no-bundled-rules` disables them,
  and an explicit `--yara-rules <file|dir>` overrides the bundled set.
- The GUI Protection screen has a **Bundled rules** toggle.

Corpus YARA behavior:

- `protected` / `paranoid` and `protected-dirs` / `paranoid-dirs`: enabled by
  default (content scanning adds ~2.5 minutes over ~106k files on this machine).
- `fast` / `default` / `smart`: disabled; force with `--corpus-yara`.
- `--no-corpus-yara` disables it.
- The scanner skips the corpus database itself (and any SQLite file containing
  Panther's `MalwareRule` schema) so signatures cannot match their own source.

## Safety model

- **Read-only scanning.** `scan`, `privacy`, `performance`, `duplicates`,
  `lens`, `mail`, `diskimages`, `purge`, `cloud`, `updates` and `apps` do not modify
  anything without an explicit apply flag.
- **Apply needs confirmation.** Destructive actions require both `--apply` and
  `--yes` (or `--yes` alone for one-shot actions such as `--flush-dns`).
- **Delete by default, Trash as a setting.** Removed items are deleted
  permanently unless MacLean's Settings say Move to Trash
  (`defaults write xyz.nyora.maclean maclean.removal -string trash` does the
  same from Terminal). `--to-trash` and `--permanent` choose for one run. The
  app passes its setting to every engine run (`MACLEAN_REMOVAL`), so a choice
  just made is never read stale. Items already in a Trash are always deleted
  permanently. Unused translations always go to the Trash so `--restore` can
  put them back.
- **Root-scoped deletion.** Every scan rule and artifact carries an allowed
  root. A path must be strictly inside that root (or be the root itself for
  whole-directory rules), after `realpath(3)` canonicalization. Symlinks are
  refused.
- **Project build folders.** `purge` only lists a folder next to the file that
  creates it (`node_modules` beside `package.json`, `target` beside `Cargo.toml`,
  `.venv` containing `pyvenv.cfg`). Folders holding Git-tracked files and nested
  repositories are never listed. Projects active in the last 7 days
  (`--recent-days`), folders Git doesn't ignore, and virtualenvs need
  `--include-caution`. `/usr/bin/git` is only used when the Command Line Tools
  are installed, so a scan never triggers their install prompt.
- **Protected paths.** `/`, `/System`, `/Library`, `/Applications`, `/Users`,
  `/usr`, `/bin`, `/sbin`, `/etc`, `/private`, `/var`, `/opt`, `/Volumes`,
  `/cores`, `/dev` and the home directory itself are always refused.
- **Caution opt-in.** Privacy data, saved passwords, mail attachments, disk
  images, system-level leftovers, local models and similar images are marked
  `review` and require `--include-caution`.
- **No privilege escalation.** Root-only rules are skipped unless the process
  already runs as root. `maclean` never invokes `sudo`. The realtime monitor is a
  user LaunchAgent, not a privileged helper.
- **Quarantine is explicit.** The CLI and the GUI's alert action move the file
  into MacLean's quarantine (never silent deletion), write a metadata record, and
  refuse symbolic links and paths outside the home directory and `/Applications`.
- **Protected-store cleanup is explicit.** Mail Trash and Photos cleanup require
  `--apply --yes`; root stores require `sudo`, `--apply --yes --permanent`; universal
  thinning requires `--apply --yes`, keeps a backup, and restores it if re-signing
  fails.

## What is implemented

| Scanner | maclean implementation |
|---|---|
| `SystemJunkScanning` | user caches/logs, saved state, crash reports, Mail downloads, iOS backups, sandbox container caches/autosave, system caches/logs (root), Xcode DerivedData/Archives/DeviceSupport/previews/simulator caches/runtimes, Homebrew/npm/Gradle/Cargo/SwiftPM |
| `TrashJunkScanning` | `~/.Trash`, mounted-volume `.Trashes/<uid>` |
| `PrivacyScanning` | Chrome/Edge/Brave/Chromium/Arc history, cookies, autofill, saved passwords, sessions; Firefox history/cookies/autofill/passwords/sessions/downloads; Safari history/cookies/downloads/tabs/website data; macOS recent items |
| `UninstallerScanning` | app bundle + Application Support, caches, preferences, saved state, containers, app scripts, HTTP storage, WebKit, cookies, logs, group containers, launch agents/daemons, privileged helpers, package receipts; Finder Quick Action, drag/drop and `maclean://uninstall?path=…` use the same plan |
| `HomebrewAdapter` | Rust `brew` command family + SwiftUI Homebrew section: installed formulae/casks, search, install, uninstall/zap, outdated/upgrade, services, taps and maintenance; JSON on every action |
| `SpaceLensScanning` | `maclean lens` sized tree |
| `OrganizeScanning` | exact duplicates (SHA-256), similar images (dHash), large-file scan |
| `PerformanceScanning` | login items, launch agents/daemons, broken-program detection, local snapshots, memory stats, DNS flush, startup-item removal |
| `MailJunkScanning` | MailData attachments and Mail Downloads |
| `CloudStorageScanning` | local Dropbox/OneDrive/Google Drive/iCloud usage and large files |
| `UpdaterScanning` | pending macOS updates + Software Update/Sparkle/system update leftovers |
| `UnusedDiskImagesScanning` | old large disk images |
| `LocalModelScanning` | Ollama, Hugging Face, PyTorch, Whisper, LM Studio model caches |
| `AIToolScanning` | Cursor, Claude and ChatGPT caches; AI model inventory |
| `CleanMyDriveScanner` | volume Trash bins (no deep external-volume scan) |
| `PANScanConfiguration` / `ProtectionModule` | `protection`: six reference profiles (Fast, Default, Smart, Protected, Protected+Dirs, Paranoid), the 13-bit option set, enumeration limits, persistence/cron/profile/extension/process checks, security posture, mail attachments, external drives, bundled YARA engine, optional ClamAV scanning, and optional runtime-loading of a user-supplied Panther corpus (hash/path/launch-agent/extension/homepage/profile/TeamID/section/YARA rules) |
| `ProtectionModule` realtime path | `maclean-monitor`: FSEvents watcher, user LaunchAgent, Mach XPC service, corpus/YARA scanning of changed files, persisted alerts, GUI install/start/stop/alerts, quarantine action; independent Trash stream + `app-trashed` alerts for Sentinel |
| Quarantine | `maclean quarantine` + XPC quarantine action, metadata records, symlink/outside-home refusals |
| Uninstaller unused-apps view | `maclean apps --unused-days <n>` using Spotlight's `kMDItemLastUsedDate` |
| `CMDeletedUsersScanTask` | `system`: `.dmg` installers under `/Users/DeletedUsers`; root cleanup |
| `CMDocumentVersionsScanTask` | `documentversions`/`deep`: Spotlight-style candidate discovery, `NSFileVersion`, and the original 4-hour sibling selection window |
| `CMUniversalBinariesScanTask` | `system`: app and nested Mach-O binaries via `lipo -archs`; skips `/System` and `/Library/Apple` apps; estimated thin savings |
| Deep system caches | `system`: `/Library/Caches`, `/Library/Logs`, `/private/var/log`, `/private/var/db/diagnostics`, and `/private/var/db/uuidtext` |
| `MailJunkScanning` (Trash) | `mail --trash`: Deleted Messages/Trash `.mbox` counts and cleanup; extra module |
| Photos Organize scanning | `photos`/`deep`: exact SHA-256 and optional dHash duplicate originals in `.photoslibrary/originals` |
| Permissions kit | `permissions`: TCC `access` grants and `tccutil reset`; reads the user DB, then the system DB |

## Scripting

Every command is noninteractive and has a `--json` mode. Colour is off for
pipes and when `NO_COLOR` is set; mutations require `--apply --yes`. With
`--json`, failures are one JSON object on stderr and the process exits with the
documented code.

```sh
# one snapshot
maclean status --json | jq '{health: .healthScore, cpu: .cpu.usagePercent, free: .disks[0].availableBytes}'

# live NDJSON; each line is a status sample and .alerts lists newly-seen
# heavy processes (CPU >= 50% or memory >= 2 GiB)
maclean status --watch --json --interval 2 --count 10 | jq -c '.alerts[]?'

# preview and apply, both machine-readable
maclean scan --json | jq '.totalBytes'
maclean clean --category system --apply --yes --json

# uninstall preview, then apply
maclean uninstall "SomeApp" --json | jq '.result.totalBytes'
maclean uninstall "SomeApp" --apply --yes --json

# Homebrew: outdated packages as JSON, then upgrade one
maclean brew --installed --json | jq '.formulae[] | select(.outdated) | {name, version, latestVersion}'
maclean brew --upgrade wget --apply --yes --json
```

`status --watch` takes `--interval` (0.05-86400 seconds, default 2) and
`--count`; without `--json` it prints the normal status block each interval.
Each NDJSON line keeps the one-shot schema and adds `alerts` only when a new
heavy process appears. Exit codes: 0 success, 1 runtime failure, 2 usage;
Ctrl-C while watching ends with the usual 130. A non-TTY or `--json` invocation
with no command prints help instead of starting the TUI.

## CLI compared with Mole

[Mole](https://github.com/tw93/Mole) 1.75.0 is the upstream CLI whose command
surface and `~/.config/mole` file formats maclean follows. maclean is an
independent Rust implementation, not a fork: it keeps the compatible commands
and the same whitelist, `whitelist_optimize` and `purge_paths` files, then goes
further.

### Running as `mo`

The same binary behaves like Mole when it is run as `mo` or `mole`, and like
MacLean when run as `maclean` or `mc`. No `mo` link is made for you, so an
installed Mole keeps its name; to use MacLean in its place, link it yourself
(`ln -s "$(command -v maclean)" ~/.local/bin/mo`). Add `~/.local/bin` to your
PATH if your shell does not already search it.

| | `mo` / `mole` | `maclean` / `mc` |
|---|---|---|
| Removing | Commands act when run, as Mole's do; `--dry-run`, `-n` or `MOLE_DRY_RUN=1` previews | Preview unless `--apply --yes` |
| `clean` | Cleans the home folder, then asks before system caches with sudo (Enter continue, Space skip); `--dry-run` also writes `~/.config/mole/clean-list.txt` | Dry run; `--system` for system caches |
| `uninstall <app>` | Shows the files, asks once, moves to the Trash unless `--permanent` or `MOLE_DELETE_MODE=permanent` | Preview; deletes on apply unless Settings say Move to Trash |
| `purge`, `installer` | Open the picker on a terminal; `purge --yes` removes without asking | Lists; `--apply --yes` removes |
| `optimize` | Runs the tasks; as root (`sudo mo optimize`) also refreshes the DNS cache | Preview; `--flush-dns --yes` |
| `slim` | Asks once, then thins | Preview unless `--apply --yes` |
| Bad command lines | Mole's messages and exit status 1, unknown options refused | Exit status 2, unknown options ignored |
| `status --json`, `analyze --json`, `status --watch` | Mole's JSON fields (`health_score`, `per_core`, `gpu`, `thermal`, `sensors`, `bluetooth`, `network`, `network_history`, `scan_status`, `large_files`, the analyze overview's `insight` rows, …); `--watch` streams JSON lines | MacLean's JSON, with the same readings under `readings` |
| Logs | `~/Library/Logs/mole` | `~/Library/Logs/maclean`; `history` reads both |

MacLean's own commands and options (`scan`, `lens`, `protection`, `--json`
everywhere, `--scope`, …) work under both names.

**Settings both names read**, all in Mole's formats:

- `~/.config/mole` (or `$MOLE_CONFIG_DIR`): `whitelist`, `whitelist_optimize`
  (and the older `whitelist_checks`), `purge_paths` and `status_prefs`
  (`cpu_cores=2|4|8|0` per-core rows in `status`). `clean --whitelist` and
  `optimize --whitelist` open a checklist on a terminal and save these files
  as Mole does; with no saved whitelist, `mo` starts from Mole's optional
  defaults (Playwright, Gradle, Ollama, JetBrains, iCloud, Finder metadata, …),
  and Mole's built-in safety patterns (font and Spotlight caches, CloudKit,
  Poetry, renv, pnpm dlx, llama.cpp, …) always apply. `FINDER_METADATA`
  protects `.DS_Store` and `._` files.
- `MOLE_DRY_RUN=1`, `MO_DEBUG=1`, `MOLE_DELETE_MODE=permanent|trash` (an
  invalid value is an error), `MO_NO_OPLOG=1`, `OPERATIONS_LOG_FILE`,
  `MOLE_DELETE_LOG`, `MO_ANALYZE_PATH`, and the `MOLE_TIMEOUT_QUICK_DETECT_SEC`,
  `_SHORT_QUERY_SEC`, `_MEDIUM_PROBE_SEC`, `_PKG_LIST_SEC`, `_PKG_CLEANUP_SEC`
  and `_HINT_SCAN_SEC` limits. `MOLE_TIMEOUT_DISK_VERIFY_SEC` bounds the search
  for installed apps when finding leftovers and the opt-in disk check
  (`MOLE_ENABLE_DISK_VERIFY=1` adds `diskutil verifyVolume /` to `optimize`);
  `MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC` bounds the scan of the Cloud & Office
  caches (Dropbox, Google Drive, OneDrive, Box, Word, Excel, PowerPoint,
  Outlook, iWork, WPS, Thunderbird, Mail), which `clean` lists as their own
  group; what the budget leaves unmeasured waits for the next clean.
- Mole's options: `clean --external /Volumes/<disk>` (Finder metadata on a
  mounted external disk, with Mole's volume checks), `uninstall --with-data` /
  `--keep-data`, `status --proc-cpu-threshold/--proc-cpu-window/--proc-cpu-alerts`
  and Go-style intervals (`1s`, `500ms`), `-V`, `completion` with no shell
  (turns completion on; `--dry-run` previews), `purge --paths` opening
  `$EDITOR` under `mo`, and `update [--force|-f] [--nightly]` / `remove`, which
  run MacLean's installer (MacLean publishes releases only, so `--nightly`
  builds the newest release on this Mac).

| Area | Mole 1.75 (`mo`) | MacLean |
|---|---|---|
| Distribution | Homebrew or script; standalone CLI; `mo update` / `mo remove` | Homebrew cask, one-line installer or source; built-in updater, Sparkle appcast and a Developer ID/notarized release option; `update` / `remove` run the installer |
| Commands | `clean`, `uninstall`, `optimize`, `analyze`, `status`, `purge`, `installer`, `slim`, `touchid`, `completion`, `history`, `update`, `remove` | All of Mole's, with Mole's behaviour under `mo`; plus `scan`, `clean`, `leftovers`, `privacy`, `performance`, `duplicates`, `lens`, `mail`, `permissions`, `photos`, `system`, `deep`, `documentversions`, `diskimages`, `cloud`, `updates`, `protection`, `apps`, `quarantine`, `rules` |
| Interaction | Separate rich terminal TUIs for clean, uninstall, analyze, purge and status | Inline interactive menu and pickers (welcome panel, grouped multi-select for clean, purge by project, developer tools, filterable uninstall list, confirm defaulting to No); noninteractive CLI/JSON and the SwiftUI app remain the primary workflows |
| Clean | Interactive category/whitelist selection; `clean` deletes permanently | `scan` is read-only; `clean` is a dry run unless `--apply --yes`; configurable Trash mode; categories, min-size, caution; JSON |
| Uninstall | Interactive app picker with personal-data preview; `--keep-data` / `--with-data` | `uninstall <app>`, `--list`, `--with-data`, `--keep-data`, `--force`, JSON; the app has App Leftovers |
| Analyze | Interactive TUI with Finder preview; JSON; external volumes | `lens` / `analyze` fast/full, depth/top, repeat cache, JSON; the app has Space Lens |
| Status | Live `status --watch`, NDJSON, process alerts and zombie diagnostics | `status --watch --json` NDJSON with interval/count and newly-seen heavy-process alerts; one-shot `status --json`; app realtime XPC monitor and menu bar |
| Optimize / purge | `optimize`, interactive `purge`, whitelist and paths | Mole-compatible `optimize`; `purge` with paths, recent-days, min-size, dry-run and JSON |
| Output | JSON for analyze, status, history and `uninstall --list` | `--json` on every command, including `touchid`, `help`, `version` and `completion`; the bare no-argument menu/help is text unless `--json` is passed |
| Safety | Validates paths; `clean`, `purge` and `installer` delete permanently | Read-only `scan`; configurable Trash mode; explicit `--apply --yes`; symlink/protected-path refusals; Touch ID |
| Beyond Mole | — | Duplicates and similar images, privacy/TCC, permissions, Photos, Mail, system/deep, document versions, disk images, cloud, updates, YARA/corpus protection, quarantine, rules, realtime monitor, SwiftUI app |
| License / platforms | GPL-3.0; macOS 12+, Windows and Linux branches | MIT; macOS only |

**Mole is ahead in:** richer interactive TUIs (clean, uninstall, analyze,
purge, status), zombie diagnostics, AI-agent integrations, cross-platform
branches, and a much longer track record.

`status` reads, without administrator rights: CPU and GPU temperature (the
SMC's core and GPU sensors, which Mole leaves at 0), every HID temperature
sensor, fans, the Mac's power draw and the adapter's, GPU use, speed and
address per network interface, disk read and write speed, SMART status, the
system proxy, Bluetooth devices with their batteries, battery health and
cycles, the Trash size, and the model, chip and display refresh rate. The
slow ones (System Information, SMART) are kept in
`~/Library/Caches/maclean/status-readings.json` for a minute to a day. The
app's Thermal and System Info screens show the same readings when they open.

**maclean is ahead in:** scriptable `status --watch --json` NDJSON with
heavy-process alerts, automation (JSON
across the CLI), read-only scanning, Trash-first cleaning, explicit
dangerous-category confirmation, the breadth of scanners outside cleanup
(privacy, permissions, Photos, Mail, system/deep, protection), the native
app, menu bar and realtime monitor, the Homebrew manager, the drag/drop +
Finder Quick Action + `maclean://` uninstall entry points, and Sentinel.

### Read-only benchmark

`scripts/bench.sh` measures the same commands on both binaries with a Mole
checkout (`MOLE_REF=/path/to/Mole scripts/bench.sh`). It only runs the fixed
read-only allowlist; it never runs a delete command or `sudo`.

| task | maclean | Mole 1.75 | note |
|---|---|---|---|
| startup (`--version`) | 22 ms | 135 ms | maclean 6.1x faster |
| help (`--help`) | 20 ms | 117 ms | maclean 5.9x faster |
| analyze, fixed 4-file tree | 68 ms | 56 ms | Mole 1.2x faster |
| clean `--dry-run` | 20 ms | 13,070 ms | not like-for-like: both used an empty temp HOME; maclean had nothing to list, Mole still probes system-wide caches |
| purge listing | 20 ms | skipped | Mole has no verified read-only purge form |

5 runs and 1 warmup, medians, on the development Mac (the machine was also
running another CPU-heavy project). Treat these as a smoke test, not a universal speed
claim; the script is the source of truth.

## What is out of scope

Literal full parity is not achievable or appropriate for this project:

- **First-run onboarding and licensing.** The SwiftUI app has the dashboard,
  menu bar, realtime monitor and health views; there is no first-run licensing
  flow.
- **MAS receipts, telemetry, analytics.**
- **Persistent privileged helper.** The realtime monitor is a user LaunchAgent
  with a Mach XPC service. Root tasks use `sudo` in the CLI, or the app's
  administrator/Touch ID bridge; maclean never installs a root helper or launch
  daemon.
- **Bundled malware signatures (`PANEngine`, YARA rules, `PANMalwareDatabase`).** No
  corpus or signature data is bundled. `maclean protection` implements the
  engine's configuration model and local heuristic checks, ships the open-source
  YARA engine for user/corpus rules, can use ClamAV through `clamscan`, and can
  load a **user-supplied** Panther-format SQLite corpus at runtime. Copying a
  corpus into the repository is not legal unless you have the rights to do so.
- **Gmail / Google Drive / Dropbox / OneDrive APIs.** Cloud cleanup that acts on
  server-side data requires each provider's OAuth app and credentials. maclean
  inventories and cleans only local copies and caches.
- **Third-party app-update feeds (Sparkle/MAS).** MacLean checks its own releases
  (built-in updater and a Sparkle 2 `appcast.xml`); it does not scan other
  vendors' Sparkle feeds or Mac App Store receipts.
- **Mail Trash and Photos library deletion.** Both are protected stores; maclean
  supports explicit `--apply --yes` cleanup that moves files to the macOS Trash,
  but raw deletion can corrupt Mail's index or the Photos library database. Back
  up the Photos library and expect Mail to rebuild its index.
- **Direct TCC database edits.** maclean lists TCC grants and resets them through
  Apple's `tccutil`; it never edits `TCC.db`.
- **Root/volume-only cleanup.** Deleted-user homes, document versions, and system
  caches/logs require `sudo` and `--apply --yes --permanent`. Universal thinning
  requires `--apply --yes`, keeps a backup, and re-signs ad-hoc; it can still break
  vendor signatures, entitlements, or app updates.

## Open-source detection corpora

`maclean` ships the bundled signature-base macOS subset described above. The
`protection` command can also use these open-source corpora, installed and
updated by you:

| Corpus | License | Coverage | How to use |
|---|---|---|---|
| **ClamAV** + official CVDs | Engine GPL-2.0; database distributed free by Cisco Talos (update with `freshclam`) | General malware incl. macOS families | `brew install clamav && freshclam`; `maclean protection --clamav --path ~/Downloads` |
| **YARA Forge Core** | Tooling GPL-3.0; each rule keeps its source license | Curated weekly package from 45+ repos, high accuracy/low FP | Download a release package, unzip, pass the rules directory/file to `--yara-rules` |
| **Neo23x0/signature-base** | Detection Rule License 1.1 (attribution) | ~15 macOS-specific rules plus broad cross-platform coverage | `git clone https://github.com/Neo23x0/signature-base`; pass `signature-base/yara` as `--yara-rules` |
| **Yara-Rules/rules** | GPL-2.0 | Older, small macOS set; general malware | Pass the directory/file at runtime; GPL applies to the rules |
| **bartblaze/Yara-rules** | TLP:CLEAR, retain metadata | Broad general rules, almost no macOS-specific entries | Pass the directory at runtime |
| **Elastic protections-artifacts** | Elastic License 2.0 — source-available, **not OSI/OSS** | Strong cross-platform and macOS YARA rules | Only if you comply with the Elastic license; do not redistribute as OSS |
| **Loki-RS** | GPL-3.0 | Scanner, not a corpus; uses YARA Forge | Alternative engine if you want TUI/JSONL reports |

Rules are compiled by the bundled YARA engine. Findings carry the rule
identifier; corpus findings also map back to the malware family and rule ID.
The CLI never downloads or bundles a corpus implicitly. The GUI Protection screen
and the realtime monitor default to the Nyora Panther corpus URL above; no corpus
is committed to the repository. Check each corpus's license before redistributing
results or rules.

Open-source rule compatibility:

- Rules using `filename`, `filepath`, `filetype`, `extension`, and `owner`
  externals are supported alongside `file_path`, `file_name`, and
  `file_extension`; the bundled helper applies them per file.
- The vendored engine now statically links OpenSSL 3.0.16, so PE certificate
  fields such as `pe.number_of_signatures` and `pe.signatures` compile.
- Signature-base (748 files, 5,942 rules) compiles and scans; about 17–20 files
  are macOS-oriented.
- YARA Forge Core (one package, 5,123 rules) compiles and scans, but is mostly
  PE/Windows and is not a substitute for macOS-specific coverage.

The YARA **engine** is bundled with the app; the corpora above are not. If you
package a `.app`, ship `maclean_MacLeanCore.bundle` (or at least
`Contents/Resources/bin`) alongside the executable.

## Packaging

```sh
scripts/package-app.sh   # SwiftUI app + CLI + YARA -> dist/MacLean.app
scripts/package-cli.sh   # CLI-only app -> dist/MacLeanCLI.app
scripts/local-sign.sh    # the local signing identity shared by all of the above
```

`scripts/local-sign.sh sign <App.app>` creates the identity if it does not exist,
signs every nested executable and then the bundle with stable identifiers, and
prints the designated requirement. `install.sh` (run as `curl | bash`, so it cannot
source a sibling script) carries the same function block; `scripts/sync-local-sign.sh`
regenerates it from `local-sign.sh` and `--check` fails when the two have drifted.
`MACLEAN_SIGN_DIR` overrides where the keychain lives, which is how the tests keep
state out of `~/Library/Application Support`.

`package-app.sh` builds the GUI, CLI, and monitor, places them next to each other
in `Contents/MacOS`, copies the bundled `yara`/`yarac`/`maclean-yara` engines and
the SwiftPM resource bundle into `Contents/Resources`, writes the Info.plist, and
signs the app with the local identity (created once per Mac; `scripts/local-sign.sh`),
falling back to an ad-hoc signature if that is not possible. The GUI installs the
monitor LaunchAgent when you confirm it in the Realtime screen.

For distribution, set `MACLEAN_SIGN_IDENTITY` and `MACLEAN_NOTARY_PROFILE` when
running `scripts/release.sh`: `scripts/developer-sign.sh` re-signs every nested
Mach-O and the bundle with the Developer ID, hardened runtime and
`packaging/MacLean.entitlements`, then `scripts/notarize.sh` submits the app with
`notarytool`, staples the ticket and checks it with `spctl`. The release also
produces `appcast.xml` and the Homebrew `maclean.rb` cask. Without an Apple
account the one-line installer still signs locally, so it keeps working.

Do not distribute a bare `maclean` binary without the resource bundle, or YARA
support will fall back to a system installation.

## Architecture

```
rust/crates/maclean-core/src/brew.rs        Homebrew execution, JSON parsers and actions
rust/crates/maclean-cli/src/brew_cmd.rs     `maclean brew … --json` command family
rust/crates/maclean-core/src/monitor_engine.rs  FSEvents watcher; independent ~/.Trash stream for Sentinel
rust/crates/maclean-core/src/monitor_xpc.rs     setSentinel + sentinelEnabled over XPC
Sources/MacLeanApp/Modules/Homebrew/        HomebrewStore and SwiftUI section
Sources/MacLeanApp/Foundation/RustBackendBrew.swift
Sources/MacLeanApp/Foundation/Sentinel.swift  auto-clean leftover handler
Sources/MacLeanApp/MacLeanApp.swift         maclean:// URL handler + Finder Quick Action
Sources/MacLeanApp/Foundation/Shell.swift   drop target
Sources/MacLeanApp/Foundation/MenuBar.swift Sentinel toggle + notification routing
Sources/MacLeanApp/Modules/Apps/AppsUninstallScreens.swift  shared full plan used by drop/Finder/URL

Sources/MacLeanCore
  Models.swift        Categories, risk, JunkItem, ScanReport
  Rules.swift         Declarative rule table and root resolution
  Scanner.swift       Rule-driven scan, dedupe, symlink skipping
  FileSizer.swift     Allocated-size and file-count measurement
  Safety.swift        realpath-based deletion boundary checks
  Cleaner.swift       Rule selection and Trash/permanent removal
  Artifact.swift      Specialized scan results + root-scoped cleaner
  Uninstaller.swift   App bundle + uninstall plan
  Leftovers.swift     App identity, leftover matching, removed-app groups
  Privacy.swift       Browser and recent-item artifacts
  Performance.swift   Launch items, snapshots, memory, DNS
  Duplicates.swift    SHA-256 duplicate groups + dHash similar images
  Lens.swift          Sized directory tree
  MailScanner.swift   Mail attachments
  DiskImages.swift    Old disk images
  ProjectArtifacts.swift  Rebuildable project build folders (purge)
  Cloud.swift         Local cloud-folder inventory
  Updates.swift       softwareupdate wrapper
  ProtectionConfig.swift  PANScanConfiguration-equivalent profiles and options
  ProtectionScanner.swift Heuristic persistence/security audit
  Yara.swift          User-supplied YARA rules (uses bundled engine)
  YaraEngine.swift    Resolves bundled yara / maclean-yara before PATH
  CorpusYara.swift    Exports and runs the corpus's 2,691 YARA rules
  ClamAV.swift        Optional ClamAV engine + CVD database via `clamscan`
  PantherCorpus.swift Runtime loader for a user-supplied Panther SQLite corpus
  CorpusScanner.swift Indexed corpus matching (hash/path/launch/extensions/team/sections/YARA)
  MachOAnalyzer.swift Mach-O section hashing and code-signing Team ID parsing
  Resources/bin/      Bundled arm64 `yara`, `yarac`, and `maclean-yara` binaries
  AppCatalog.swift    Installed application inventory and unused-app lookup
  BundledRules.swift  Resolves the bundled signature-base macOS rule set
  MonitorProtocol.swift  XPC protocol, alert/status models, monitor defaults
  Quarantine.swift    Quarantine records and safe file moves
  Permissions.swift   TCC access listing and tccutil reset
  MailTrash.swift     Deleted Messages / Trash mailbox report
  Photos.swift        Photos originals duplicate report
  DocumentVersions.swift Spotlight-style versions, 4-hour selection, NSFileVersion cleanup
  ProtectedStores.swift Deleted users, document versions, system caches, universal binaries
  DeepScan.swift      Aggregated deep report
  DeepCleaner.swift   Mail Trash, Photos duplicate, and root-store cleanup
  UniversalThinner.swift  Backup, lipo -thin, and ad-hoc re-sign
Sources/maclean
  main.swift          Argument parsing, scan/clean/apps/rules/quarantine
  AdvancedCommands.swift  Specialized commands and JSON output
Sources/maclean-monitor
  main.swift          XPC listener/service and foreground mode
  MonitorEngine.swift FSEvents watcher, debounce, corpus scan, alerts, quarantine
Sources/MacLeanApp
  MacLeanApp.swift    SwiftUI entry point, CLI runner, JSON models
  AppModel.swift      UI state and command orchestration
  ContentView.swift   Sidebar, cards, rows, status bar
  SmartScanView.swift Smart Scan and Junk screens
  UninstallerView.swift
  FeatureViews.swift  Privacy, Performance, Protection, Settings
  RealtimeView.swift  Monitor status, alerts, install/start/stop, quarantine
  DeepView.swift      Permissions, Photos, Mail Trash, protected stores
  MonitorClient.swift NSXPCConnection client and LaunchAgent installer
```

## Development

```sh
swift test
swift build -c release
```

Tests use temporary home directories (created, then canonicalized with
`realpath`) and never touch your real caches, Trash, launch agents, or privacy
data. They cover rule scanning, size measurement, symlink handling, selection
policy, safety refusals, whole-root deletion, uninstaller leftovers, privacy
discovery, startup-item parsing, duplicates, lens sizing, disk images, mail
attachments, cloud inventory, app metadata, canonical path handling, the six
protection profiles, option-bit layout, protection detectors, corpus loading,
corpus hash/path/launch-agent/extension/TeamID/section/YARA matching, explicit
single-file corpus targets, quarantine moves and refusals, TCC parsing, Mail
Trash discovery and cleanup, Photos duplicate detection and cleanup,
document-version discovery/selection/cleanup, protected-store sizing and cleanup,
universal binary detection and thinning, and the bundled YARA helper.

## License

[MIT](../LICENSE).
