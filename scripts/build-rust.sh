#!/usr/bin/env bash
# Build the Apple silicon engine, monitor and administrator bridge into dist/.
#
# Usage:
#   scripts/build-rust.sh            build into dist/
#   scripts/build-rust.sh --debug    use the debug profile
#   scripts/build-rust.sh --check    report what would be built and exit
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$ROOT/rust/Cargo.toml"
DIST="$ROOT/dist"
PROFILE="release"
CHECK_ONLY=0

for arg in "$@"; do
    case "$arg" in
        --debug) PROFILE="debug" ;;
        --release) PROFILE="release" ;;
        --check) CHECK_ONLY=1 ;;
        -h | --help)
            sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "build-rust.sh: unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

if ! command -v cargo > /dev/null 2>&1; then
    echo "build-rust.sh: cargo is not installed (https://rustup.rs)" >&2
    exit 1
fi

TARGET="aarch64-apple-darwin"
echo "build-rust.sh: profile=${PROFILE} target=${TARGET}"

if [[ $CHECK_ONLY -eq 1 ]]; then
    exit 0
fi

FLAGS=()
if [[ "$PROFILE" == "release" ]]; then
    FLAGS=(--release)
fi
cargo build --manifest-path "$MANIFEST" --workspace --target "$TARGET" ${FLAGS[@]+"${FLAGS[@]}"}

mkdir -p "$DIST"
BIN_DIR="$ROOT/rust/target/$TARGET/$PROFILE"
for binary in maclean maclean-monitor libmaclean_admin.dylib; do
    install -m 755 "$BIN_DIR/$binary" "$DIST/$binary"
    echo "build-rust.sh: dist/$binary"
done
