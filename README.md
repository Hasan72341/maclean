<div align="center">

# MacLean: free, open-source Mac cleaner

### Your Mac isn't full. It's full of junk.

Old `node_modules`. Xcode DerivedData. Caches from apps you deleted last year.<br>
MacLean finds it, tells you what it is, and removes only what you pick.

[![Latest release](https://img.shields.io/github/v/release/hasan72341/maclean?include_prereleases&sort=semver&label=release&color=ef4444)](https://github.com/hasan72341/maclean/releases/tag/v0.5.0)
[![License: MIT](https://img.shields.io/badge/license-MIT-22c55e)](LICENSE)
![macOS 13 or newer](https://img.shields.io/badge/macOS-13%2B-3b82f6)
![Apple silicon](https://img.shields.io/badge/Apple%20silicon-M1%20and%20newer-3b82f6)
[![GitHub stars](https://img.shields.io/github/stars/hasan72341/maclean?style=flat&color=3b82f6)](https://github.com/hasan72341/maclean)

[**Install**](#install) · [Features](#what-it-does) · [Screenshots](#see-it) · [Terminal](#terminal) · [AI assistants](#let-your-ai-assistant-clean-your-mac) · [FAQ](#faq) · [Reference](docs/reference.md)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/cleanup-light.png">
  <img src="docs/screenshots/cleanup.png" alt="MacLean, a free Mac cleaner, showing how much disk space can be freed on a developer's Mac">
</picture>

</div>

**No subscription. No account. No telemetry.** One app that does the work of a Mac cleaner, app uninstaller, disk space analyzer, malware scanner and system monitor, with a full command line too.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/hasan72341/maclean/main/scripts/install.sh | bash
```

Apple silicon, macOS 13 or newer. Open MacLean, press **Scan this Mac**, and look before anything goes. [Download MacLean 0.5.0](https://github.com/hasan72341/maclean/releases/tag/v0.5.0) · [Other ways to install, and how to uninstall](docs/reference.md#installing-and-updating)

**Already have it?** MacLean 0.4.0 and newer update themselves from inside the app. On 0.3.x, run the command above once.

## What it does

| | |
| --- | --- |
| **Cleans junk** | 185 readable rules for caches, logs, browser data, AI tool data and update leftovers. Edit them, turn them off or write your own. |
| **Clears developer build files** | `node_modules`, Xcode DerivedData, Cargo `target`, SwiftPM `.build`, `.next`, Pods, Gradle and virtualenvs, grouped by project. |
| **Shows what fills your disk** | Space Lens draws a map of any folder. Also finds duplicates, similar photos, and large and old files. |
| **Uninstalls apps completely** | Drag an app in. MacLean lists its caches, settings and launch items too, and you pick what goes. |
| **Goes deeper** | Deep Clean checks Mail trash, duplicate photos, old document versions, deleted users and system caches. |
| **Checks for malware** | On-demand scans with YARA, a quarantine, and a background monitor for the folders you choose. |
| **Watches your Mac** | Live CPU, memory, disk, network and battery, in the app and in the menu bar. |
| **Runs Homebrew** | Search, install, upgrade and remove formulae and casks. |

## See it

**Every old project, and what it still costs you.** Build folders can be made again, so they are often the quickest way to free up disk space on a Mac.

![Project build files such as node_modules, Cargo target and .venv grouped by project with their sizes](docs/screenshots/build-files.png)

**Find the folder that ate your disk.** Click a slice to go in.

![Space Lens, a disk space analyzer for Mac, showing folder sizes as a sunburst map](docs/screenshots/space-lens.png)

**Dragging an app to the Trash leaves files behind.** Drag it into MacLean instead.

![Mac app uninstaller listing an app together with its caches, settings and support files](docs/screenshots/uninstall.png)

<details>
<summary><b>More screenshots:</b> Deep Clean, Monitor, Protection, menu bar</summary>

![Deep Clean checking Mail trash, duplicate photos, document versions and system caches](docs/screenshots/deep-clean.png)

![Mac system monitor with live CPU, memory, disk and network readings](docs/screenshots/monitor.png)

![Protection page with malware scan profiles, findings and the background monitor](docs/screenshots/protection.png)

<img src="docs/screenshots/menu-bar.png" width="360" alt="MacLean in the Mac menu bar with live readings and one-click scan">

</details>

Press **⌘K** anywhere to jump to a tool: try “duplicates”, “startup” or “full disk access”.

## Is it safe?

A cleaner should be boring. MacLean is built to be.

- **You see every path first.** Nothing is removed before you confirm it.
- **Every item has a reason.** It comes from a named rule you can open and read.
- **Safe and caution are separate.** Caution items are never picked for you.
- **The engine checks again** before each removal and refuses protected locations.

Removals are permanent by default. To keep a way back, choose **Settings → General → Default removal → Move to Trash**. [Read the full safety model](docs/reference.md#safety-model).

## Let your AI assistant clean your Mac

MacLean has a built-in [MCP](https://modelcontextprotocol.io) server, so an assistant that supports it can find out what fills your disk and, if you allow it, clear it.

```sh
maclean mcp --read-only    # it can look
maclean mcp                # it can also remove what you confirm
```

[Set it up](docs/reference.md#ai-assistants-mcp)

## Terminal

Everything works without the app too. Both use the same Rust engine.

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

## FAQ

<details open>
<summary><b>Is MacLean a free alternative to CleanMyMac?</b></summary>

Yes. It covers the same everyday jobs: junk cleanup, full app uninstalls, a disk map, malware scans and a live monitor. It is free and the source is open. MacLean is an independent project and has no connection to CleanMyMac or MacPaw.

</details>

<details>
<summary><b>How do I free up disk space on a Mac fast?</b></summary>

Run a scan in **Cleanup** and remove the safe items. Then open **Developer → Project Build Files** if you write code, or **Storage → Space Lens** to find the biggest folders.

</details>

<details>
<summary><b>Can it clear “System Data”?</b></summary>

Partly. macOS counts many things as System Data. MacLean can clear the caches, logs, developer files and old update files among them. It leaves alone what macOS needs.

</details>

<details>
<summary><b>Is it safe to delete node_modules and DerivedData?</b></summary>

Yes, both are made again: `node_modules` by your package manager, DerivedData by the next Xcode build. That build takes longer. MacLean leaves recently used projects unselected and never lists folders that Git tracks.

</details>

<details>
<summary><b>Does MacLean send my data anywhere?</b></summary>

There is no analytics or tracking in it. It goes online to check for updates and app versions, to run Homebrew when you ask, and to fetch malware rules for the background monitor.

</details>

<details>
<summary><b>Does it run on Intel Macs?</b></summary>

Version 0.4.0 and newer need Apple silicon. [MacLean 0.3.7](https://github.com/hasan72341/maclean/releases/tag/v0.3.7) is the last one for Intel.

</details>

## Build from source

From a checkout containing the Rust build, with Swift 6 and Rust installed:

```sh
scripts/package-app.sh
open dist/MacLean.app
```

See the [build and release reference](docs/reference.md#building-and-releasing) or the [SwiftUI and Rust architecture](docs/reference.md#architecture).

## Help it grow

If MacLean gave you space back, [give it a star](https://github.com/hasan72341/maclean). It helps other people with a full disk find it. If a scan missed something, [say what it missed](https://github.com/hasan72341/maclean/issues/new).

## License

[MIT](LICENSE)
