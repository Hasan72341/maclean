#!/usr/bin/env bash
# What MacLean costs while nothing happens: CPU (app plus the processes it
# starts) as a share of one core, and memory, for each state of its window.
#
#   scripts/bench-idle.sh                         dashboard, 30 s per state
#   scripts/bench-idle.sh 20                      20 s per state
#   SECTION=settings scripts/bench-idle.sh        another screen
#   SCREEN=cpu scripts/bench-idle.sh              a Monitor screen: health cpu cores core
#                                                 load topcpu memory pressure topmemory
#                                                 processes process users disk diskio volumes
#                                                 volume network interface battery thermal
#                                                 assertions system activity sampling
#   BIN=/some/dir scripts/bench-idle.sh           measure the build in that directory
#                                                 instead of building this checkout
#   STATES=visible,hidden scripts/bench-idle.sh   chosen states
#   LABEL=Icon scripts/bench-idle.sh              menu bar item without a number
#                                               (also "CPU %", "Memory %", "Free space")
#   LIVE=swiftui scripts/bench-idle.sh            live parts drawn by SwiftUI, not Metal
#   SHOT=/some/dir scripts/bench-idle.sh          also save pictures of the screen there
#   SIZE=1240x1400 scripts/bench-idle.sh          window size for the run
#   INTERVAL=1 scripts/bench-idle.sh              sampling interval in seconds
#   SCREEN=cpu+cores scripts/bench-idle.sh        screens opened one on another; a screen
#                                                 can also be named by its title, without
#                                                 spaces: SECTION=performance SCREEN=flushdnscache
#   SEARCH=tra SHOT=/some/dir scripts/bench-idle.sh   the search panel open with that typed
#   NAVCHECK=1 scripts/bench-idle.sh              no measuring: go around the app (Go menu
#                                                 keys, search, a click, the mouse's back
#                                                 button) and print where each step led
#
# States: visible (MacLean in front), resize (in front, the window resized
# thirty times a second), background (on screen behind another app), label
# (window closed, only the menu bar number), panel (window closed, the menu bar
# panel open), hidden (Cmd-H), minimized, closed, shown (the window back after
# one of the last three, with no sample sent to draw it).
#
# It runs a private copy of the release build under its own bundle identifier,
# opened in the background, so the installed MacLean and its settings are left
# alone (the copy does read the same activity history in Application Support).
# A window appears behind your other windows for the length of the run; leave
# it alone, since clicking or scrolling it is work the run then measures. The
# measuring itself is the idle mode of the smoke harness
# (Sources/MacLeanApp/Foundation/SmokeTest.swift). The copy keeps a small
# settings file of its own: `defaults delete xyz.nyora.maclean.idlebench`.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
SECONDS_EACH="${1:-30}"
STATES="${STATES:-visible,background,label,hidden,closed}"
SECTION="${SECTION:-dashboard}"
WARMUP="${WARMUP:-12}"

if [[ -n "${BIN:-}" ]]; then
  BIN_DIR="$BIN"
else
  swift build -c release 2>&1 | grep -E "error|Build complete" | grep -v "^\[" | tail -3 || true
  BIN_DIR="$(swift build -c release --show-bin-path)"
fi
[[ -x "$BIN_DIR/MacLeanApp" ]] || { echo "missing build product: MacLeanApp" >&2; exit 1; }

WORK="$(mktemp -d)"
# Also when cut short: a closed pipe or an interrupt does not reach EXIT.
trap 'rm -rf "$WORK"' EXIT
trap 'exit 130' INT TERM HUP PIPE
APP="$WORK/MacLeanIdleBench.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$WORK/out"
cp "$BIN_DIR/MacLeanApp" "$APP/Contents/MacOS/MacLeanApp"
if [[ -d "$BIN_DIR/maclean_MacLeanCore.bundle" ]]; then
  cp -R "$BIN_DIR/maclean_MacLeanCore.bundle" "$APP/Contents/Resources/"
fi
if [[ -d "$BIN_DIR/maclean_MacLeanApp.bundle" ]]; then
  cp -R "$BIN_DIR/maclean_MacLeanApp.bundle" "$APP/Contents/Resources/"
fi
# The engine, so screens that ask it (Thermal, System Info) show real readings.
ENGINE="$(cd "$(dirname "$0")/.." && pwd)/rust/target/release/maclean"
if [[ -x "$ENGINE" ]]; then
  mkdir -p "$APP/Contents/Resources/bin"
  cp "$ENGINE" "$APP/Contents/Resources/bin/maclean"
fi
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>xyz.nyora.maclean.idlebench</string>
<key>CFBundleName</key><string>MacLeanIdleBench</string>
<key>CFBundleExecutable</key><string>MacLeanApp</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.0.0</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST

# One duration per state.
COUNT="$(awk -F, '{ print NF }' <<<"$STATES")"
DURATIONS="$(printf "%s," $(for _ in $(seq "$COUNT"); do echo "$SECONDS_EACH"; done))"
ARGS=(
  --env "MACLEAN_SMOKE_DIR=$WORK/out"
  --env "MACLEAN_SMOKE_IDLE=${DURATIONS%,}"
  --env "MACLEAN_SMOKE_STATES=$STATES"
  --env "MACLEAN_SMOKE_SECTION=$SECTION"
  --env "MACLEAN_SMOKE_WARMUP=$WARMUP"
)
if [[ -n "${LIVE:-}" ]]; then ARGS+=(--env "MACLEAN_LIVE=$LIVE"); fi
if [[ -n "${SCREEN:-}" ]]; then ARGS+=(--env "MACLEAN_SMOKE_SCREEN=$SCREEN"); fi
if [[ -n "${SEARCH+x}" ]]; then ARGS+=(--env "MACLEAN_SMOKE_SEARCH=$SEARCH"); fi
if [[ -n "${NAVCHECK:-}" ]]; then ARGS+=(--env "MACLEAN_SMOKE_NAVCHECK=1"); fi
if [[ -n "${SIZE:-}" ]]; then ARGS+=(--env "MACLEAN_SMOKE_SIZE=$SIZE"); fi
if [[ -n "${SHOT:-}" ]]; then ARGS+=(--env "MACLEAN_SMOKE_SHOT=1"); fi
# Settings for the copy, passed as launch arguments so nothing is stored.
DEFAULTS=()
if [[ -n "${LABEL:-}" ]]; then DEFAULTS+=(-menubar.label "$LABEL"); fi
if [[ -n "${INTERVAL:-}" ]]; then DEFAULTS+=(-maclean.monitorInterval "$INTERVAL"); fi
if [[ ${#DEFAULTS[@]} -gt 0 ]]; then ARGS+=(--args "${DEFAULTS[@]}"); fi

echo "Measuring $SECTION: $STATES, ${SECONDS_EACH}s each (about $(( COUNT * (SECONDS_EACH + 2) + WARMUP + 3 ))s)…"
open -g -n -W "$APP" "${ARGS[@]}"
if [[ -n "${SHOT:-}" ]]; then
  mkdir -p "$SHOT"
  cp "$WORK"/out/*.png "$SHOT"/ 2>/dev/null || true
fi
if [[ -n "${NAVCHECK:-}" && -f "$WORK/out/navcheck.txt" ]]; then
  cat "$WORK/out/navcheck.txt"
  grep -q "^navigation: all" "$WORK/out/navcheck.txt"
  exit $?
fi
if [[ -f "$WORK/out/idle.csv" ]]; then
  column -s, -t "$WORK/out/idle.csv"
  if [[ -n "${SHOW_WINDOWS:-}" ]]; then cat "$WORK/out/idle-windows.txt"; fi
else
  echo "no result: the app quit before it finished" >&2
  exit 1
fi
