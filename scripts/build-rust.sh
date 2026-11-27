#!/usr/bin/env bash
# Build release binaries of maclean and maclean-monitor into dist/.
#
# When both arm64 and x86_64 macOS targets are installed, the binaries are
# built for each and merged with lipo, so dist/maclean runs natively on both
# Apple silicon and Intel Macs. Otherwise a native release build is used.
#
# Usage:
#   scripts/build-rust.sh            build into dist/
#   scripts/build-rust.sh --debug    use the debug profile (native only)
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

TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
AVAILABLE=()
for target in "${TARGETS[@]}"; do
    if rustc --print target-list | grep -qx "$target"; then
        if rustup target list --installed 2> /dev/null | grep -qx "$target"; then
            AVAILABLE+=("$target")
        fi
    fi
done

if [[ "$PROFILE" == "debug" ]]; then
    AVAILABLE=()
fi

plan="native"
if [[ ${#AVAILABLE[@]} -eq 2 ]]; then
    plan="universal (arm64 + x86_64)"
fi

echo "build-rust.sh: profile=${PROFILE} targets=${plan}"

if [[ $CHECK_ONLY -eq 1 ]]; then
    for target in "${AVAILABLE[@]}"; do
        echo "  ready: $target"
    done
    echo "  dist/$([ "$PROFILE" = "debug" ] && echo "debug" || echo "release")"
    exit 0
fi

mkdir -p "$DIST"
if [[ "$PROFILE" == "debug" ]]; then
    cargo build --manifest-path "$MANIFEST" --workspace
    BIN_DIR="$ROOT/rust/target/debug"
    for binary in maclean maclean-monitor; do
        install -m 755 "$BIN_DIR/$binary" "$DIST/$binary"
    done
    install -m 755 "$BIN_DIR/libmaclean_admin.dylib" "$DIST/libmaclean_admin.dylib"
else
    if [[ ${#AVAILABLE[@]} -eq 2 ]]; then
        for target in "${AVAILABLE[@]}"; do
            cargo build --manifest-path "$MANIFEST" --release --target "$target" \
                --bin maclean --bin maclean-monitor
            cargo build --manifest-path "$MANIFEST" --release --target "$target" -p maclean-admin
        done
        for binary in maclean maclean-monitor; do
            lipo -create \
                "$ROOT/rust/target/aarch64-apple-darwin/release/$binary" \
                "$ROOT/rust/target/x86_64-apple-darwin/release/$binary" \
                -output "$DIST/$binary"
        done
        lipo -create \
            "$ROOT/rust/target/aarch64-apple-darwin/release/libmaclean_admin.dylib" \
            "$ROOT/rust/target/x86_64-apple-darwin/release/libmaclean_admin.dylib" \
            -output "$DIST/libmaclean_admin.dylib"
    else
        cargo build --manifest-path "$MANIFEST" --release --bin maclean --bin maclean-monitor
        cargo build --manifest-path "$MANIFEST" --release -p maclean-admin
        for binary in maclean maclean-monitor; do
            install -m 755 "$ROOT/rust/target/release/$binary" "$DIST/$binary"
        done
        install -m 755 "$ROOT/rust/target/release/libmaclean_admin.dylib" "$DIST/libmaclean_admin.dylib"
    fi
fi

for binary in maclean maclean-monitor; do
    echo "build-rust.sh: dist/$binary"
    file "$DIST/$binary" | sed 's/^/  /'
done
echo "build-rust.sh: dist/libmaclean_admin.dylib"
file "$DIST/libmaclean_admin.dylib" | sed 's/^/  /'
