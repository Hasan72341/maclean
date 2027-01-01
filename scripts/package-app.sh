#!/usr/bin/env bash
set -euo pipefail

# Packages MacLean.app: the SwiftUI app, the Rust engine it drives (which is also
# the command-line tool), the realtime agent, the YARA engine and the app icon.
#
#   scripts/package-app.sh  Apple silicon (arm64), incremental

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
[[ "$(uname -sm)" == "Darwin arm64" ]] || { echo "Packaging MacLean requires Apple silicon and a native shell." >&2; exit 1; }
VERSION="$(cat "$ROOT/VERSION" 2>/dev/null || echo 0.0.0)"
start=$(date +%s)

# Keep the CLI's version in step with VERSION (only touch the file when it differs,
# so incremental builds stay incremental).
if ! grep -q "^let version = \"$VERSION\"" Sources/maclean/main.swift; then
  sed -i '' "s/^let version = \".*\"/let version = \"$VERSION\"/" Sources/maclean/main.swift
fi

# One build invocation for the Swift products (shares one module graph).
BUILD_LOG="$(mktemp -t maclean-build)"
if ! swift build -c release >"$BUILD_LOG" 2>&1; then
  cat "$BUILD_LOG" >&2
  rm -f "$BUILD_LOG"
  echo "release build failed; not packaging a stale app" >&2
  exit 1
fi
grep -E "Compiling|Build complete" "$BUILD_LOG" | tail -3 || true
rm -f "$BUILD_LOG"
BIN_DIR="$(swift build -c release --show-bin-path)"
for product in MacLeanApp maclean-monitor MacLeanFinder; do
  [[ -x "$BIN_DIR/$product" ]] || { echo "missing build product: $product" >&2; exit 1; }
done

APP="$ROOT/dist/MacLean.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN_DIR/MacLeanApp" "$BIN_DIR/maclean-monitor" "$APP/Contents/MacOS/"
# Debug symbols are not needed at runtime (keeps the download small).
strip -x "$APP/Contents/MacOS/"* 2>/dev/null || true

if [[ -d "$BIN_DIR/maclean_MacLeanCore.bundle" ]]; then
  cp -R "$BIN_DIR/maclean_MacLeanCore.bundle" "$APP/Contents/Resources/"
fi
# The interface typeface.
APP_BUNDLE="$BIN_DIR/maclean_MacLeanApp.bundle"
[[ -d "$APP_BUNDLE" ]] || { echo "missing app resources: $APP_BUNDLE" >&2; exit 1; }
cp -R "$APP_BUNDLE" "$APP/Contents/Resources/"
# The YARA engine lives once, in Resources/bin (the engine looks there first).
BUNDLE_BIN="$(find "$APP/Contents/Resources/maclean_MacLeanCore.bundle" -maxdepth 5 -type d -name bin | head -1)"
if [[ -n "$BUNDLE_BIN" && -d "$BUNDLE_BIN" ]]; then
  mv "$BUNDLE_BIN" "$APP/Contents/Resources/bin"
elif [[ -d "$ROOT/Sources/MacLeanCore/Resources/bin" ]]; then
  cp -R "$ROOT/Sources/MacLeanCore/Resources/bin" "$APP/Contents/Resources/bin"
fi

# The app runs this binary for scans, listings and removals. local-sign.sh signs
# every Mach-O file with the app's stable identifier.
"$ROOT/scripts/build-rust.sh"
RUST_BIN="$ROOT/dist/maclean"
[[ -x "$RUST_BIN" ]] || { echo "missing Rust backend: $RUST_BIN" >&2; exit 1; }
mkdir -p "$APP/Contents/Resources/bin"
cp "$RUST_BIN" "$APP/Contents/Resources/bin/maclean"
chmod 755 "$APP/Contents/Resources/bin/maclean"

# One shared administrator grant lives in this Rust library. The app opens it
# at runtime (AuthorizationExecuteWithPrivileges is unavailable to Swift), and
# local-sign.sh signs it with the rest of Resources/bin.
RUST_ADMIN="$ROOT/dist/libmaclean_admin.dylib"
[[ -f "$RUST_ADMIN" ]] || { echo "missing Rust administrator bridge: $RUST_ADMIN" >&2; exit 1; }
cp "$RUST_ADMIN" "$APP/Contents/Resources/bin/libmaclean_admin.dylib"
chmod 755 "$APP/Contents/Resources/bin/libmaclean_admin.dylib"

# The realtime agent is the Rust monitor too: it owns the XPC Mach service and
# watches through FSEvents. Replaces the Swift monitor copied above.
RUST_MONITOR="$ROOT/dist/maclean-monitor"
[[ -x "$RUST_MONITOR" ]] || { echo "missing Rust monitor: $RUST_MONITOR" >&2; exit 1; }
cp "$RUST_MONITOR" "$APP/Contents/MacOS/maclean-monitor"
chmod 755 "$APP/Contents/MacOS/maclean-monitor"
# The command-line tool is that same binary. Earlier versions kept a separate
# one at Contents/MacOS/maclean and links into the app point there, so the
# path stays, as a link to the engine.
ln -s ../Resources/bin/maclean "$APP/Contents/MacOS/maclean"

[[ -f "$ROOT/packaging/AppIcon.icns" ]] && cp "$ROOT/packaging/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>xyz.nyora.maclean</string>
  <key>CFBundleName</key><string>MacLean</string>
  <key>CFBundleDisplayName</key><string>MacLean</string>
  <key>CFBundleExecutable</key><string>MacLeanApp</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key><string>xyz.nyora.maclean</string>
      <key>CFBundleURLSchemes</key>
      <array><string>maclean</string></array>
    </dict>
  </array>
  <!-- An app dragged onto MacLean's icon, in the Dock or in Finder, opens its uninstall review. -->
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Application</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array><string>com.apple.application-bundle</string></array>
    </dict>
  </array>
  <key>NSServices</key>
  <array>
    <dict>
      <key>NSMenuItem</key>
      <dict><key>default</key><string>Uninstall with MacLean</string></dict>
      <key>NSMessage</key><string>uninstallFromFinder</string>
      <key>NSPortName</key><string>MacLean</string>
      <key>NSSendFileTypes</key>
      <array><string>com.apple.application-bundle</string></array>
      <key>NSRequiredContext</key>
      <dict><key>NSApplicationIdentifier</key><string>com.apple.finder</string></dict>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Finder Sync extension: a separate appex inside Contents/PlugIns. The appex
# opens the same `maclean://uninstall` route the NSServices Quick Action uses.
APPEX="$APP/Contents/PlugIns/MacLeanFinder.appex"
mkdir -p "$APPEX/Contents/MacOS"
cp "$BIN_DIR/MacLeanFinder" "$APPEX/Contents/MacOS/MacLeanFinder"
chmod 755 "$APPEX/Contents/MacOS/MacLeanFinder"
strip -x "$APPEX/Contents/MacOS/MacLeanFinder" 2>/dev/null || true

cat > "$APPEX/Contents/Info.plist" <<APPEX_PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>xyz.nyora.maclean.finder</string>
  <key>CFBundleName</key><string>MacLean Finder</string>
  <key>CFBundleDisplayName</key><string>MacLean Finder</string>
  <key>CFBundleExecutable</key><string>MacLeanFinder</string>
  <key>CFBundlePackageType</key><string>XPC!</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSExtension</key>
  <dict>
    <key>NSExtensionPointIdentifier</key><string>com.apple.FinderSync</string>
    <key>NSExtensionPrincipalClass</key><string>MacLeanFinder.FinderSync</string>
  </dict>
</dict>
</plist>
APPEX_PLIST

# The signing logic itself ships inside the app so the in-app updater can sign the
# replacement with the same identity (scripts/local-sign.sh is the one copy).
cp "$ROOT/scripts/local-sign.sh" "$APP/Contents/Resources/local-sign.sh"
chmod 755 "$APP/Contents/Resources/local-sign.sh"

# Local signing identity (created once per Mac, reused by installs and updates) so
# the designated requirement stays the same across builds and macOS keeps the
# app's permissions. Falls back to an ad-hoc signature if that is not possible.
# shellcheck source=scripts/local-sign.sh
. "$ROOT/scripts/local-sign.sh"
while IFS= read -r -d '' binary; do
  maclean_is_macho "$binary" || continue
  [[ "$(lipo -archs "$binary")" == "arm64" ]] || {
    echo "expected an arm64-only binary: ${binary#"$APP"/}" >&2
    exit 1
  }
done < <(find "$APP" -type f -print0)
maclean_sign_app_or_adhoc "$APP"

echo "Packaged $APP  (v$VERSION, $(du -sh "$APP" | cut -f1), $(lipo -archs "$APP/Contents/MacOS/MacLeanApp"), $(( $(date +%s) - start ))s)"
