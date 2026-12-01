#!/usr/bin/env bash
set -euo pipefail

# Builds an Apple silicon release and the files the installer, updater, Homebrew cask
# and Sparkle feed use:
#   dist/release/MacLean-<version>.tar.xz      the app (arm64)
#   dist/release/MacLean-<version>.zip         the same bundle for Sparkle
#   dist/release/maclean-src-<version>.tar.gz  source, for --from-source
#   dist/release/latest.txt                    version, download location, checksums
#   dist/release/appcast.xml                   Sparkle 2 appcast
#   dist/release/maclean.rb                    Homebrew cask
#
#   scripts/release.sh             build only
#   scripts/release.sh --publish   tag v<version> and publish a GitHub release (gh CLI)
#
# Developer ID signing and notarization (recommended):
#   MACLEAN_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" \
#   MACLEAN_NOTARY_PROFILE=maclean-notary scripts/release.sh
#
# Sparkle EdDSA signature (optional, for a Sparkle-based client):
#   MACLEAN_SPARKLE_ED_KEY=/path/to/Sparkle/bin/sign_update scripts/release.sh
#
# What's new: put it in RELEASE_NOTES (env) or dist/NOTES.md. It becomes the top
# of the GitHub release and is shown in every running copy's update popup.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
VERSION="$(cat VERSION)"
TAG="v$VERSION"
OUT="$ROOT/dist/release"
REPO="${MACLEAN_REPO:-hasan72341/maclean}"
DOWNLOAD_BASE="https://github.com/$REPO/releases/download/$TAG"

scripts/package-app.sh
APP="$ROOT/dist/MacLean.app"
if [[ -n "${MACLEAN_SIGN_IDENTITY:-}" ]]; then
  "$ROOT/scripts/developer-sign.sh" "$APP"
fi
if [[ -n "${MACLEAN_NOTARY_PROFILE:-}" ]]; then
  "$ROOT/scripts/notarize.sh" "$APP"
fi
rm -rf "$OUT" && mkdir -p "$OUT"

APP_PKG="MacLean-$VERSION.tar.xz"
SRC_TAR="maclean-src-$VERSION.tar.gz"
ZIP="MacLean-$VERSION.zip"
# xz: about a third of the size of a zip, and it unpacks in under a second.
COPYFILE_DISABLE=1 tar -C dist -cf - MacLean.app | xz -9e -T0 > "$OUT/$APP_PKG"
# Sparkle unarchives zips; the installer and cask use the smaller tar.xz.
ditto -c -k --keepParent "$APP" "$OUT/$ZIP"
if git rev-parse --git-dir >/dev/null 2>&1; then
  git archive --format=tar.gz --prefix= -o "$OUT/$SRC_TAR" HEAD
else
  COPYFILE_DISABLE=1 tar --exclude ./.build --exclude ./dist --exclude ./.swiftpm --exclude ./.git \
    -czf "$OUT/$SRC_TAR" -C "$ROOT" .
fi

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
APP_SHA="$(sha "$OUT/$APP_PKG")"
ZIP_SHA="$(sha "$OUT/$ZIP")"
ZIP_SIZE="$(stat -f%z "$OUT/$ZIP")"

cat > "$OUT/latest.txt" <<MANIFEST
version=$VERSION
download_base=$DOWNLOAD_BASE
app=$APP_PKG
app_sha256=$APP_SHA
app_size=$(stat -f%z "$OUT/$APP_PKG")
source=$SRC_TAR
source_sha256=$(sha "$OUT/$SRC_TAR")
date=$(date -u +%Y-%m-%dT%H:%M:%SZ)
MANIFEST

# Sparkle 2 appcast. The EdDSA signature is optional: without the Sparkle
# private key the feed is still valid for clients that do not pin a key.
ED_SIGNATURE=""
if [[ -n "${MACLEAN_SPARKLE_ED_KEY:-}" ]]; then
  if [[ ! -x "$MACLEAN_SPARKLE_ED_KEY" ]]; then
    echo "MACLEAN_SPARKLE_ED_KEY must point to the Sparkle sign_update tool." >&2
    exit 1
  fi
  signature_line="$("$MACLEAN_SPARKLE_ED_KEY" "$OUT/$ZIP")"
  signature="$(printf '%s\n' "$signature_line" | sed -n 's/.*sparkle:edSignature="\([^"]*\)".*/\1/p')"
  if [[ -n "$signature" ]]; then
    ED_SIGNATURE=" sparkle:edSignature=\"$signature\""
  fi
fi

cat > "$OUT/appcast.xml" <<APPCAST
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>MacLean</title>
    <link>https://github.com/$REPO</link>
    <description>MacLean updates</description>
    <language>en</language>
    <item>
      <title>MacLean $VERSION</title>
      <pubDate>$(date -u -R)</pubDate>
      <sparkle:version>$VERSION</sparkle:version>
      <sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>13.0</sparkle:minimumSystemVersion>
      <enclosure url="$DOWNLOAD_BASE/$ZIP" length="$ZIP_SIZE" type="application/octet-stream"$ED_SIGNATURE/>
    </item>
  </channel>
</rss>
APPCAST

# Homebrew cask. It installs the same tar.xz the installer verifies, and its
# uninstall/zap stanzas remove the monitor LaunchAgent and app data.
cat > "$OUT/maclean.rb" <<CASK
cask "maclean" do
  version "$VERSION"
  sha256 "$APP_SHA"

  url "$DOWNLOAD_BASE/$APP_PKG"
  name "MacLean"
  desc "Safe macOS cleaner, app uninstaller and Homebrew manager"
  homepage "https://github.com/$REPO"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "MacLean.app"

  uninstall launchctl: "xyz.nyora.maclean.monitor",
            quit:      "xyz.nyora.maclean",
            delete:    "~/Library/LaunchAgents/xyz.nyora.maclean.monitor.plist"

  zap trash: [
    "~/Library/Application Support/MacLean",
    "~/Library/Caches/xyz.nyora.maclean",
    "~/Library/Preferences/xyz.nyora.maclean.plist",
    "~/Library/Logs/MacLeanMonitor.err",
    "~/Library/Logs/MacLeanMonitor.out",
  ]
end
CASK

echo "Release $VERSION:"
ls -lh "$OUT" | awk 'NR > 1 { print "  " $5 "\t" $9 }'

if [[ "${1:-}" == "--publish" ]]; then
  [[ -z "$(git status --porcelain)" ]] || { echo "Commit your changes before publishing." >&2; exit 1; }
  git push origin HEAD
  whatsnew="${RELEASE_NOTES:-$(cat dist/NOTES.md 2>/dev/null || true)}"
  signed="signed locally"
  if [[ -n "${MACLEAN_SIGN_IDENTITY:-}" ]]; then
    signed="signed with a Developer ID and notarized"
  fi
  notes="${whatsnew:+$whatsnew

}Install or update:

\`\`\`sh
curl -fsSL https://raw.githubusercontent.com/$REPO/main/scripts/install.sh | bash
\`\`\`

Or with Homebrew:

\`\`\`sh
brew install --cask $REPO/maclean
\`\`\`

On Apple silicon, run the installer above once to upgrade from the Swift build. Later Rust builds check the Apple silicon feed in the app. The v0.3.7 update feed stays available for older installations. The release is $signed; the Homebrew cask and Sparkle appcast are attached to this release.

Apple silicon, macOS 13 or newer."
  retry() { for i in 1 2 3 4 5; do "$@" && return 0; echo "  retry $i" >&2; sleep 8; done; return 1; }
  # Draft first, upload each file with retries, manifest last, then publish:
  # installers never see a release with missing files.
  if ! gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
    retry gh release create "$TAG" --repo "$REPO" --draft --target "$(git rev-parse HEAD)" --title "MacLean $VERSION" --notes "$notes" >/dev/null
  fi
  for file in "$APP_PKG" "$SRC_TAR" "$ZIP" latest.txt appcast.xml maclean.rb; do
    retry gh release upload "$TAG" "$OUT/$file" --clobber --repo "$REPO"
  done
  # Legacy Swift clients use GitHub Latest and accept either architecture.
  retry gh release edit "$TAG" --repo "$REPO" --draft=false --latest=false >/dev/null
  echo "Copy $OUT/latest.txt to packaging/apple-silicon/latest.txt and $OUT/maclean.rb to packaging/Casks/maclean.rb, then commit and push to main to advance the Apple silicon feed."
  echo "Published $TAG. Install with:"
  echo "  curl -fsSL https://raw.githubusercontent.com/$REPO/main/scripts/install.sh | bash"
  echo "  brew install --cask $REPO/maclean"
fi
