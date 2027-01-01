#!/usr/bin/env bash
# One local code-signing identity for MacLean, created once and reused for every
# install and update.
#
# An ad-hoc signature (codesign --sign -) has the build's hash as its designated
# requirement, so every build looks like a different app to macOS and the user has
# to grant Full Disk Access and other permissions again. With a certificate the
# requirement is
#     identifier "<bundle id>" and certificate leaf = H"<sha1>"
# which is identical across builds, so permissions persist.
#
#   scripts/local-sign.sh sign <App.app>      create the identity if needed, sign
#                                             the bundle inside-out, print the
#                                             designated requirement
#   scripts/local-sign.sh identity            print the identity's SHA-1 (create
#                                             it if missing)
#   scripts/local-sign.sh requirement <path>  print a signed item's requirement
#   scripts/local-sign.sh adhoc <path>        exit 0 when <path> is signed ad hoc
#
# The identity lives in its own keychain under
#   ~/Library/Application Support/MacLean/signing/
# (override the directory with MACLEAN_SIGN_DIR). The login keychain, the default
# keychain and the keychain search list are never touched, and the certificate
# does not have to be trusted: codesign is given the keychain explicitly, and
# where that is not enough (macOS 15 and 26) a search list of its own.
#
# Everything between the `shared` markers below is the single implementation:
# scripts/sync-local-sign.sh copies exactly that block into install.sh (which is
# run via `curl | bash` and cannot fetch a sibling script), so the two never
# drift. package-app.sh, package-cli.sh and the in-app updater run this script
# itself (a copy of it is packaged into Contents/Resources).
#
# Exit codes: 0 signed with the identity, 1 could not. Callers fall back to an
# ad-hoc signature so an install or build never fails because of signing.

# >>> shared (generated into install.sh by scripts/sync-local-sign.sh)
MACLEAN_CERT_CN="MacLean Local Signing"
MACLEAN_SIGN_DIR="${MACLEAN_SIGN_DIR:-$HOME/Library/Application Support/MacLean/signing}"
MACLEAN_KEYCHAIN="$MACLEAN_SIGN_DIR/maclean-signing.keychain-db"
MACLEAN_KEYCHAIN_PASSWORD="$MACLEAN_SIGN_DIR/keychain-password"

# Output goes to stderr: callers keep stdout for the values they need.
maclean_sign_say() { printf '%s\n' "$*" >&2; }

# SHA-1 fingerprint of the signing certificate, or nothing.
maclean_identity_sha() {
  security find-certificate -a -c "$MACLEAN_CERT_CN" -Z "$MACLEAN_KEYCHAIN" 2>/dev/null |
    awk '/^SHA-1 hash:/ { print tolower($3); exit }'
}

maclean_is_macho() {
  [[ -f "$1" ]] && file -b "$1" 2>/dev/null | grep -q 'Mach-O'
}

# Signs with the identity: maclean_codesign <sha> [codesign options] <path>.
# macOS 15 and 26 only find an identity in a keychain that is on the search list,
# even when `--keychain` names it. The list is read from the home folder, so
# codesign gets one of its own there and the user's list stays as it is.
maclean_codesign() {
  local sha="$1" home="$MACLEAN_SIGN_DIR/home"
  shift
  codesign --force --keychain "$MACLEAN_KEYCHAIN" --sign "$sha" "$@" >/dev/null 2>&1 && return 0
  mkdir -p "$home/Library/Preferences" &&
    HOME="$home" security list-keychains -d user -s "$MACLEAN_KEYCHAIN" >/dev/null 2>&1 || return 1
  HOME="$home" codesign --force --keychain "$MACLEAN_KEYCHAIN" --sign "$sha" "$@" >/dev/null 2>&1
}

# Succeeds when the keychain holds a certificate whose private key codesign can
# actually use. The certificate is untrusted on purpose, so `find-identity -v`
# reports nothing; a throwaway copy is signed instead to be sure.
maclean_identity_works() {
  local password sha probe status
  [[ -f "$MACLEAN_KEYCHAIN" && -r "$MACLEAN_KEYCHAIN_PASSWORD" ]] || return 1
  password="$(cat "$MACLEAN_KEYCHAIN_PASSWORD" 2>/dev/null)" || return 1
  [[ -n "$password" ]] || return 1
  security unlock-keychain -p "$password" "$MACLEAN_KEYCHAIN" >/dev/null 2>&1 || return 1
  sha="$(maclean_identity_sha)"
  [[ -n "$sha" ]] || return 1
  probe="$(mktemp "${TMPDIR:-/tmp}/maclean-sign-probe.XXXXXX")" || return 1
  if cp /bin/echo "$probe" 2>/dev/null &&
     maclean_codesign "$sha" "$probe" >/dev/null 2>&1; then
    status=0
  else
    status=1
  fi
  rm -f "$probe"
  return "$status"
}

maclean_identity_create() {
  local password sign_password work old
  mkdir -p "$MACLEAN_SIGN_DIR" || return 1
  chmod 700 "$MACLEAN_SIGN_DIR" 2>/dev/null || true
  if [[ -e "$MACLEAN_KEYCHAIN" ]]; then
    old="$MACLEAN_KEYCHAIN.unusable-$(date +%Y%m%d%H%M%S)"
    mv "$MACLEAN_KEYCHAIN" "$old" || return 1
    maclean_sign_say "The previous signing keychain did not work; moved it to $old"
  fi
  umask 077
  password="$(/usr/bin/openssl rand -hex 24)" || return 1
  sign_password="$(/usr/bin/openssl rand -hex 24)" || return 1
  printf '%s\n' "$password" > "$MACLEAN_KEYCHAIN_PASSWORD" &&
    chmod 600 "$MACLEAN_KEYCHAIN_PASSWORD" || return 1
  work="$(mktemp -d "${TMPDIR:-/tmp}/maclean-identity.XXXXXX")" || return 1
  (
    set -e
    cd "$work"
    cat > cn.cnf <<'CNF'
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = MacLean Local Signing
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
    /usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem \
      -days 3650 -config cn.cnf >/dev/null 2>&1
    /usr/bin/openssl pkcs12 -export -inkey key.pem -in cert.pem -out id.p12 \
      -passout "pass:$sign_password" -name "$MACLEAN_CERT_CN" >/dev/null 2>&1
    security create-keychain -p "$password" "$MACLEAN_KEYCHAIN"
    # No auto-lock: an update has to be able to sign with nobody at the keyboard.
    security set-keychain-settings "$MACLEAN_KEYCHAIN"
    security unlock-keychain -p "$password" "$MACLEAN_KEYCHAIN"
    security import id.p12 -k "$MACLEAN_KEYCHAIN" -P "$sign_password" -T /usr/bin/codesign >/dev/null
    # Let codesign use the key without asking for the keychain password.
    security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$MACLEAN_KEYCHAIN" >/dev/null
  ) || { rm -rf "$work"; return 1; }
  # The PEM and p12 intermediates are not needed once imported.
  rm -rf "$work"
  [[ -n "$(maclean_identity_sha)" ]]
}

# Creates the identity only when there is no working one. A working certificate is
# never replaced: a new certificate costs the user their permissions once.
maclean_identity() {
  if maclean_identity_works; then
    maclean_identity_sha
    return 0
  fi
  if [[ -f "$MACLEAN_KEYCHAIN" || -f "$MACLEAN_KEYCHAIN_PASSWORD" ]]; then
    maclean_sign_say "Recreating the MacLean signing identity: the existing keychain is missing or unusable."
    maclean_sign_say "macOS will ask for permissions one more time because of this."
  else
    maclean_sign_say "Creating the MacLean signing identity (once; later updates keep your permissions)."
  fi
  maclean_identity_create || return 1
  maclean_identity_sha
}

# macOS only registers sandboxed app extensions. Written to a file on demand so
# install.sh (run as `curl | bash`) needs nothing beside it.
maclean_appex_entitlements() {
  local file="${TMPDIR:-/tmp}/maclean-appex.entitlements"
  cat > "$file" <<'ENTITLEMENTS'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.app-sandbox</key>
  <true/>
</dict>
</plist>
ENTITLEMENTS
  printf '%s\n' "$file"
}

# Signs every nested executable, then the bundle, with stable identifiers so each
# helper's designated requirement is stable too. The bundle's own main executable
# is sealed by the bundle signing and gets the bundle id as its identifier.
maclean_sign_app() {
  local app="$1" sha bundle_id main helper dir file status=0 appex appex_id
  [[ -d "$app" ]] || { maclean_sign_say "Not a bundle: $app"; return 1; }
  sha="$(maclean_identity)" || { maclean_sign_say "Could not create the signing identity."; return 1; }
  bundle_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null || true)"
  [[ -n "$bundle_id" ]] || bundle_id="xyz.nyora.maclean"
  main="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist" 2>/dev/null || true)"
  [[ -n "$main" ]] || main="MacLeanApp"
  for dir in "$app/Contents/Resources/bin" "$app/Contents/MacOS"; do
    [[ -d "$dir" ]] || continue
    while IFS= read -r -d '' file; do
      maclean_is_macho "$file" || continue
      [[ "$(basename "$file")" == "$main" ]] && continue
      helper="$bundle_id.helper.$(basename "$file")"
      if ! maclean_codesign "$sha" --identifier "$helper" "$file" >/dev/null 2>&1; then
        maclean_sign_say "Could not sign $file"
        status=1
      fi
    done < <(find "$dir" -type f -print0 2>/dev/null)
  done
  # Finder Sync (and any future) appex bundles must be signed before the app
  # that seals Contents/PlugIns.
  for appex in "$app"/Contents/PlugIns/*.appex; do
    [[ -d "$appex" ]] || continue
    appex_id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$appex/Contents/Info.plist" 2>/dev/null || true)"
    [[ -n "$appex_id" ]] || appex_id="$bundle_id.extension"
    while IFS= read -r -d '' file; do
      maclean_is_macho "$file" || continue
      helper="$appex_id.helper.$(basename "$file")"
      if ! maclean_codesign "$sha" --identifier "$helper" "$file" >/dev/null 2>&1; then
        maclean_sign_say "Could not sign $file"
        status=1
      fi
    done < <(find "$appex/Contents" -type f -print0 2>/dev/null)
    if ! maclean_codesign "$sha" --identifier "$appex_id" \
         --entitlements "$(maclean_appex_entitlements)" "$appex" >/dev/null 2>&1; then
      maclean_sign_say "Could not sign $appex"
      status=1
    fi
  done
  if ! maclean_codesign "$sha" --identifier "$bundle_id" "$app" >/dev/null 2>&1; then
    maclean_sign_say "Could not sign $app"
    return 1
  fi
  (( status == 0 )) || return 1
  maclean_designated_requirement "$app"
}

maclean_designated_requirement() {
  local path="$1" line
  [[ -e "$path" ]] || { maclean_sign_say "No such file: $path"; return 1; }
  line="$(codesign -d -r- "$path" 2>&1 >/dev/null | grep -m1 '^designated =>' || true)"
  [[ -n "$line" ]] && printf '%s\n' "$line" >&2
  return 0
}

# 0 when the item is signed ad hoc (no certificate), which is what the installer
# and the updater check to tell the user this is the last migration.
maclean_is_adhoc() {
  local out
  out="$(codesign -d --verbose=4 "$1" 2>&1 || true)"
  grep -q '^Identifier=' <<<"$out" || return 1
  grep -q 'flags=.*adhoc' <<<"$out"
}

# Removes the identity (uninstall). Only touched when the keychain can be unlocked
# first, so deleting it never raises a password prompt; the files go either way.
maclean_identity_remove() {
  local password
  [[ -e "$MACLEAN_KEYCHAIN" || -d "$MACLEAN_SIGN_DIR" ]] || return 0
  if [[ -e "$MACLEAN_KEYCHAIN" && -r "$MACLEAN_KEYCHAIN_PASSWORD" ]]; then
    password="$(cat "$MACLEAN_KEYCHAIN_PASSWORD" 2>/dev/null || true)"
    if [[ -n "$password" ]] &&
       security unlock-keychain -p "$password" "$MACLEAN_KEYCHAIN" >/dev/null 2>&1; then
      security delete-keychain "$MACLEAN_KEYCHAIN" >/dev/null 2>&1
    fi
  fi
  rm -rf "$MACLEAN_SIGN_DIR"
  return 0
}

# Signs <app> with the identity; falls back to the old ad-hoc signature (and says
# what that costs) so a build or install never fails because of signing. Sets
# MACLEAN_SIGNED_WITH_IDENTITY to 1 or 0 and always succeeds.
maclean_sign_app_or_adhoc() {
  local app="$1"
  # shellcheck disable=SC2034 # read by the caller
  if maclean_sign_app "$app"; then
    MACLEAN_SIGNED_WITH_IDENTITY=1
    return 0
  fi
  # shellcheck disable=SC2034 # read by the caller
  MACLEAN_SIGNED_WITH_IDENTITY=0
  maclean_sign_say "Local signing did not work; signed the app ad hoc instead."
  maclean_sign_say "macOS will treat this install as a new app, so permissions must be granted again."
  find "$app/Contents/Resources/bin" "$app/Contents/MacOS" -type f -perm +111 \
    -exec codesign --force --sign - {} \; >/dev/null 2>&1
  local appex
  for appex in "$app"/Contents/PlugIns/*.appex; do
    [[ -d "$appex" ]] || continue
    codesign --force --sign - --entitlements "$(maclean_appex_entitlements)" "$appex" >/dev/null 2>&1
  done
  codesign --force --sign - "$app" >/dev/null 2>&1
  return 0
}
# <<< shared

maclean_local_sign_main() {
  case "${1:-}" in
    sign)
      [[ $# -eq 2 ]] || { maclean_sign_say "usage: $0 sign <App.app>"; return 2; }
      maclean_sign_app "$2"
      ;;
    identity)
      maclean_identity
      ;;
    requirement)
      [[ $# -eq 2 ]] || { maclean_sign_say "usage: $0 requirement <path>"; return 2; }
      maclean_designated_requirement "$2"
      ;;
    adhoc)
      [[ $# -eq 2 ]] || { maclean_sign_say "usage: $0 adhoc <path>"; return 2; }
      maclean_is_adhoc "$2"
      ;;
    remove)
      maclean_identity_remove
      ;;
    *)
      maclean_sign_say "usage: $0 <sign|identity|requirement|adhoc|remove> [path]"
      return 2
      ;;
  esac
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  set -euo pipefail
  maclean_local_sign_main "$@"
fi
