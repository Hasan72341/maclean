#!/usr/bin/env bash
# What MacLean costs while nothing happens: CPU (app plus the processes it
# starts) as a share of one core, and memory, for each state of its window.
#
#   scripts/bench-idle.sh                         dashboard, 30 s per state
#   scripts/bench-idle.sh 20                      20 s per state
#   SECTION=settings scripts/bench-idle.sh        another screen
#   STATES=visible,hidden scripts/bench-idle.sh   chosen states
#   LABEL=icon scripts/bench-idle.sh              menu bar item without a number
#
# States: visible (MacLean in front), background (on screen behind another
# app), label (window closed, only the menu bar number), hidden (Cmd-H), closed.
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

swift build -c release 2>&1 | grep -E "error|Build complete" | grep -v "^\[" | tail -3 || true
BIN_DIR="$(swift build -c release --show-bin-path)"
[[ -x "$BIN_DIR/MacLeanApp" ]] || { echo "missing build product: MacLeanApp" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
APP="$WORK/MacLeanIdleBench.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$WORK/out"
cp "$BIN_DIR/MacLeanApp" "$APP/Contents/MacOS/MacLeanApp"
if [[ -d "$BIN_DIR/maclean_MacLeanCore.bundle" ]]; then
  cp -R "$BIN_DIR/maclean_MacLeanCore.bundle" "$APP/Contents/Resources/"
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
if [[ -n "${LABEL:-}" ]]; then ARGS+=(--args -menubar.label "$LABEL"); fi

echo "Measuring $SECTION: $STATES, ${SECONDS_EACH}s each (about $(( COUNT * (SECONDS_EACH + 2) + WARMUP + 3 ))s)…"
open -g -n -W "$APP" "${ARGS[@]}"
if [[ -f "$WORK/out/idle.csv" ]]; then
  column -s, -t "$WORK/out/idle.csv"
else
  echo "no result: the app quit before it finished" >&2
  exit 1
fi
