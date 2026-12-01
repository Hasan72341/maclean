# MacLean

An open-source Mac cleaner, app uninstaller, and disk browser. Use the SwiftUI app or run `maclean` in Terminal. Both use the same Rust engine.

[Install](#install) · [Screenshots](#screenshots) · [Terminal](#terminal) · [Mole compatibility](#mole-compatibility) · [Reference](docs/reference.md)

![MacLean dashboard with live CPU, memory, disk, network, and battery readings](docs/screenshots/dashboard.png)

## Install

**Apple silicon · macOS 13 or newer**

```sh
curl -fsSL https://raw.githubusercontent.com/hasan72341/maclean/main/scripts/install.sh | bash
```

Open MacLean and try **Cleanup → Smart Scan**. The scan previews what it finds before you choose what to remove. [Download MacLean 0.4.0](https://github.com/hasan72341/maclean/releases/tag/v0.4.0) · [Install and uninstall options](docs/reference.md#installing-and-updating)

**Upgrading from 0.3.x on Apple silicon?** Run the installer above once. MacLean 0.4.0 and later can update from the app. Older installations use the Swift update feed, which stays on 0.3.7.

## Screenshots

**See what can go.** Smart Scan groups caches, logs, and build artifacts by rule so you can see what will be removed. For a disk that fills up again, Space Lens lets you drill into the folders that account for it.

| Smart Scan | Space Lens |
| --- | --- |
| ![Smart Scan showing reclaimable space and the selected categories](docs/screenshots/smart-scan.png) | ![Space Lens showing folder sizes in a sunburst and a sortable list](docs/screenshots/space-lens.png) |

**Drag an app in to uninstall it.** Drop a `.app` from Finder onto the window or Dock icon. MacLean opens a review of the app and its related support files, preferences, caches, and launch items. You pick what goes.

![Uninstall review opened by dropping an example app onto MacLean](docs/screenshots/drag-to-uninstall.png)

- **Find duplicates.** Group identical files, compare similar images, or review duplicates in a Photos library.
- **Check Protection.** Run an on-demand scan, review findings, or enable the background monitor for folders you choose.
- **Manage what runs and what updates.** Inspect login items and launch agents, see live CPU and memory, and review Homebrew packages and app updates.

Press **⌘K** to jump straight to a tool. Search for “duplicates”, “startup”, or “full disk access”.

<details>
<summary>See the Protection screen</summary>

![Protection overview with scan profiles, findings, quarantine, and realtime monitoring](docs/screenshots/protection.png)

</details>

## Terminal

In MacLean, open **Settings → Command-Line Tool** to put `maclean` and `mc` on your PATH. Then run:

```sh
maclean                         # interactive menu
maclean clean --dry-run         # see what would be removed
maclean analyze ~/Downloads     # browse what's taking space
maclean status --watch          # live system readings
maclean scan --category dev --json
```

Run `maclean` from a project folder to work on that folder. **Shift+Tab** switches scope. In Analyze, use the arrow keys to drill down, **Space** to mark items, and **o** to reveal one in Finder.

Choose **Purge** to review rebuildable folders by project. **Developer** shows what Xcode, Android, and package managers are using.

![MacLean terminal menu with cleanup, uninstall, disk analysis, and status commands](docs/screenshots/terminal-menu.png)

<details>
<summary>See the terminal folder browser</summary>

![MacLean Analyze showing the largest folders in a sample project](docs/screenshots/terminal-analyze.png)

</details>

Native `maclean clean` previews by default. To apply the selected cleanup and move files to the Trash, use `maclean clean --apply --yes --to-trash`. For scripts, see the [command reference](docs/reference.md#commands) and [JSON examples](docs/reference.md#scripting).

## Mole compatibility

MacLean implements the [Mole](https://github.com/tw93/Mole) 1.75 command interface in Rust. It reads existing `~/.config/mole` whitelists, purge paths, and status preferences. Launch the same binary as `mo` or `mole` to use Mole-style flags, JSON, and removal behavior.

To try Mole mode alongside an existing installation, give the binary a temporary `mo` name:

```sh
mole_demo=$(mktemp -d)
ln -s "$(command -v maclean)" "$mole_demo/mo"
"$mole_demo/mo" clean --dry-run
"$mole_demo/mo" status --json
unlink "$mole_demo/mo"
rmdir "$mole_demo"
```

MacLean leaves an existing `mo` command alone. See the [compatibility table](docs/reference.md#running-as-mo) before switching scripts that modify files.

## Build from source

From a checkout containing the Rust build, with Swift 6 and Rust installed:

```sh
scripts/package-app.sh
open dist/MacLean.app
```

See the [build and release reference](docs/reference.md#building-and-releasing) or the [SwiftUI and Rust architecture](docs/reference.md#architecture).

## License

[MIT](LICENSE). If MacLean earns a spot on your Mac, [star the repo](https://github.com/hasan72341/maclean). If a scan misses something, [tell us what it missed](https://github.com/hasan72341/maclean/issues/new).
