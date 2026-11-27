#!/usr/bin/env bash
set -euo pipefail

# Signs a MacLean.app with a Developer ID Application identity and the hardened
# runtime. package-app.sh has already signed every Mach-O with the local
# identity; this replaces that signature for a release.
#
#   MACLEAN_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" \
#     scripts/developer-sign.sh dist/MacLean.app
#
# Then notarize with scripts/notarize.sh (or let release.sh do both).

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT/dist/MacLean.app}"
IDENTITY="${MACLEAN_SIGN_IDENTITY:-}"
ENTITLEMENTS="${MACLEAN_ENTITLEMENTS:-$ROOT/packaging/MacLean.entitlements}"

if [[ -z "$IDENTITY" ]]; then
  echo "Set MACLEAN_SIGN_IDENTITY to a Developer ID Application identity." >&2
  echo "  security find-identity -v -p codesigning" >&2
  exit 2
fi
if [[ ! -d "$APP" ]]; then
  echo "Not an application bundle: $APP" >&2
  exit 2
fi
if [[ ! -f "$ENTITLEMENTS" ]]; then
  echo "Missing entitlements: $ENTITLEMENTS" >&2
  exit 2
fi

is_macho() {
  [[ -f "$1" ]] && file -b "$1" 2>/dev/null | grep -q 'Mach-O'
}

# Inside-out: every nested executable first, then the bundle. `--deep` is not
# used for signing, only for verification, so a missing nested binary is noticed.
while IFS= read -r -d '' file; do
  is_macho "$file" || continue
  codesign --force --options runtime --timestamp --sign "$IDENTITY" "$file"
done < <(find "$APP/Contents/MacOS" "$APP/Contents/Resources/bin" -type f -print0 2>/dev/null)

codesign --force --options runtime --timestamp \
  --entitlements "$ENTITLEMENTS" \
  --identifier "xyz.nyora.maclean" \
  --sign "$IDENTITY" "$APP"

codesign --verify --deep --strict --verbose=2 "$APP"

echo "Developer ID signed: $APP"
echo "Identity: $IDENTITY"
