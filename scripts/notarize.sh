#!/usr/bin/env bash
set -euo pipefail

# Notarizes and staples a Developer ID-signed MacLean.app.
#
# One-time setup (stores credentials in the login keychain):
#   xcrun notarytool store-credentials maclean-notary \
#     --apple-id "you@example.com" --team-id TEAMID --password "app-specific-password"
#
# Then:
#   MACLEAN_NOTARY_PROFILE=maclean-notary scripts/notarize.sh dist/MacLean.app
#
# release.sh runs this automatically when MACLEAN_NOTARY_PROFILE is set.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT/dist/MacLean.app}"
PROFILE="${MACLEAN_NOTARY_PROFILE:-}"

if [[ -z "$PROFILE" ]]; then
  echo "Set MACLEAN_NOTARY_PROFILE to a notarytool keychain profile." >&2
  echo "  xcrun notarytool store-credentials maclean-notary --apple-id … --team-id … --password …" >&2
  exit 2
fi
if [[ ! -d "$APP" ]]; then
  echo "Not an application bundle: $APP" >&2
  exit 2
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
ZIP="$WORK/MacLean.zip"
# notarytool wants a zip of the bundle; ditto keeps the bundle structure.
ditto -c -k --keepParent "$APP" "$ZIP"

xcrun notarytool submit "$ZIP" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$APP"
xcrun stapler validate "$APP"
spctl --assess --type execute -vv "$APP"

echo "Notarized and stapled: $APP"
