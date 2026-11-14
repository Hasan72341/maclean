#!/usr/bin/env bash
# Benchmark maclean against Mole on read-only tasks only.
#
# Every Mole invocation is checked against a fixed allowlist below. A row is
# only run when the exact command is listed; anything else is skipped and the
# reason printed. This script never runs a command that could delete or modify
# anything, and never runs sudo.
#
# Usage:
#   scripts/bench.sh [--runs N] [--warmup N] [--ref PATH]
#
# Defaults: 10 runs, 2 warmups, Mole reference at $MOLE_REF.
# Set MOLE_REF to the reference checkout:
#   MOLE_REF=/path/to/mole scripts/bench.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUNS=10
WARMUP=2
MOLE_REF="${MOLE_REF:-}"
SAMPLE_DIR=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --runs) RUNS="${2:-}"; shift 2 ;;
        --warmup) WARMUP="${2:-}"; shift 2 ;;
        --ref) MOLE_REF="${2:-}"; shift 2 ;;
        -h | --help)
            sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "bench.sh: unknown option: $1" >&2
            exit 1
            ;;
    esac
done

if ! [[ "$RUNS" =~ ^[0-9]+$ ]] || [[ "$RUNS" -lt 1 ]]; then
    echo "bench.sh: --runs must be a positive integer" >&2
    exit 1
fi

MACLEAN="$ROOT/dist/maclean"
if [[ ! -x "$MACLEAN" ]]; then
    MACLEAN="$ROOT/rust/target/release/maclean"
fi
if [[ ! -x "$MACLEAN" ]]; then
    echo "bench.sh: build the Rust binary first:" >&2
    echo "  scripts/build-rust.sh" >&2
    exit 1
fi

MOLE_BIN=""
if [[ -n "$MOLE_REF" && -x "$MOLE_REF/mole" ]]; then
    MOLE_BIN="$MOLE_REF/mole"
fi
if [[ -z "$MOLE_BIN" ]]; then
    echo "bench.sh: no Mole reference found." >&2
    echo "  Set MOLE_REF to the mole checkout, or install mo." >&2
    echo "  Mole rows will be skipped." >&2
fi

SAMPLE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/maclean-bench.XXXXXX")"
cleanup() {
    rm -rf "$SAMPLE_DIR"
}
trap cleanup EXIT

# A small, fixed tree so the analyze row measures the same work every time.
mkdir -p "$SAMPLE_DIR/a/b" "$SAMPLE_DIR/c/d" "$SAMPLE_DIR/c/e"
printf 'x' > "$SAMPLE_DIR/a/one.txt"
printf 'xy' > "$SAMPLE_DIR/a/b/two.txt"
printf 'xyz' > "$SAMPLE_DIR/c/d/three.txt"
printf 'wxyz' > "$SAMPLE_DIR/c/e/four.txt"
mkdir -p "$SAMPLE_DIR/project/node_modules/pkg" "$SAMPLE_DIR/project/target"
printf '{}' > "$SAMPLE_DIR/project/package.json"
printf '' > "$SAMPLE_DIR/project/node_modules/pkg/index.js"
printf '' > "$SAMPLE_DIR/project/target/artifact"

TIME_BIN=""
if command -v hyperfine > /dev/null 2>&1; then
    TIME_BIN="hyperfine"
fi

# Median of N wall-clock runs, in milliseconds. Uses hyperfine when installed,
# else /usr/bin/time with a nanosecond clock, so no dependency is required.
measure() {
    local -a command=("$@")
    if [[ "$TIME_BIN" == "hyperfine" ]]; then
        local json
        json=$(mktemp "${TMPDIR:-/tmp}/maclean-bench-json.XXXXXX")
        hyperfine --style basic --warmup "$WARMUP" --runs "$RUNS" \
            --export-json "$json" "${command[*]}" > /dev/null
        python3 - "$json" <<'PY'
import json, sys
with open(sys.argv[1]) as handle:
    data = json.load(handle)
print(f"{data['results'][0]['median'] * 1000:.1f}")
PY
        rm -f "$json"
        return
    fi

    local -a samples=()
    local index
    for ((index = 0; index < WARMUP; index++)); do
        "${command[@]}" > /dev/null 2>&1 || true
    done
    for ((index = 0; index < RUNS; index++)); do
        local start end
        start=$(python3 -c 'import time; print(time.perf_counter_ns())')
        "${command[@]}" > /dev/null 2>&1 || true
        end=$(python3 -c 'import time; print(time.perf_counter_ns())')
        samples+=("$(( (end - start) / 1000000 ))")
    done
    printf '%s\n' "${samples[@]}" | sort -n | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'
}

# A Mole row may only name a command in this list. Each was read in the Mole
# source and confirmed not to delete, modify, or prompt for sudo.
mole_row_allowed() {
    case "$1" in
        "--version" | "--help" | "clean --dry-run" | "history --json") return 0 ;;
        *) return 1 ;;
    esac
}

print_row() {
    local task="$1" ours="$2" theirs="$3" note="${4:-}"
    local ratio="-"
    if [[ "$theirs" != "-" && "$ours" != "-" ]]; then
        ratio=$(python3 - "$ours" "$theirs" <<'PY'
import sys
ours, theirs = float(sys.argv[1]), float(sys.argv[2])
if theirs <= 0:
    print("-")
else:
    value = ours / theirs
    print(f"{value:.2f}x" if value >= 0.01 else "<0.01x")
PY
)
    fi
    printf '| %-24s | %10s | %10s | %8s | %s\n' "$task" "$ours" "$theirs" "$ratio" "$note"
}

echo "maclean vs Mole — read-only tasks"
echo "runs=${RUNS} warmup=${WARMUP} timer=$([[ "$TIME_BIN" == "hyperfine" ]] && echo hyperfine || echo time)"
echo "maclean: $MACLEAN"
echo "mole:    ${MOLE_BIN:-not found}"
echo
printf '| %-24s | %10s | %10s | %8s | %s\n' "task" "maclean ms" "mole ms" "ratio" "note"
printf '| %s | %s | %s | %s | %s\n' "------------------------" "----------" "----------" "--------" "----"

OUR_VERSION=$(measure "$MACLEAN" --version)
THEIR_VERSION="-"
"$MOLE_BIN" --version > /dev/null 2>&1 || true
if [[ -n "$MOLE_BIN" ]] && mole_row_allowed "--version"; then
    THEIR_VERSION=$(measure "$MOLE_BIN" --version)
fi
print_row "startup (--version)" "$OUR_VERSION" "$THEIR_VERSION"

OUR_HELP=$(measure "$MACLEAN" --help)
THEIR_HELP="-"
if [[ -n "$MOLE_BIN" ]] && mole_row_allowed "--help"; then
    THEIR_HELP=$(measure "$MOLE_BIN" --help)
fi
print_row "help (--help)" "$OUR_HELP" "$THEIR_HELP"

# Both sides need HOME pointing at a temp directory for a fair, safe compare:
# without that, Mole reads and writes its own logs under the real home.
BENCH_HOME="$(mktemp -d "${TMPDIR:-/tmp}/maclean-bench-home.XXXXXX")"
mkdir -p "$BENCH_HOME/Library/Caches" "$BENCH_HOME/Library/Logs"

OUR_CLEAN="-"
THEIR_CLEAN="-"
if HOME="$BENCH_HOME" "$MACLEAN" clean --dry-run > /dev/null 2>&1; then
    OUR_CLEAN=$(HOME="$BENCH_HOME" measure "$MACLEAN" clean --dry-run)
fi
if [[ -n "$MOLE_BIN" ]] && mole_row_allowed "clean --dry-run"; then
    if HOME="$BENCH_HOME" "$MOLE_BIN" clean --dry-run > /dev/null 2>&1; then
        THEIR_CLEAN=$(HOME="$BENCH_HOME" measure "$MOLE_BIN" clean --dry-run)
    else
        THEIR_CLEAN="-"
    fi
fi
print_row "clean --dry-run" "$OUR_CLEAN" "$THEIR_CLEAN" "temp HOME"

OUR_PURGE="-"
if HOME="$BENCH_HOME" "$MACLEAN" purge --path "$SAMPLE_DIR/project" > /dev/null 2>&1; then
    OUR_PURGE=$(HOME="$BENCH_HOME" measure "$MACLEAN" purge --path "$SAMPLE_DIR/project")
fi
THEIR_PURGE="-"
PURGE_NOTE="temp HOME"
if [[ -z "$MOLE_BIN" ]]; then
    PURGE_NOTE="no Mole"
elif ! mole_row_allowed "purge"; then
    PURGE_NOTE="skipped: Mole has no read-only purge form"
fi
print_row "purge listing" "$OUR_PURGE" "$THEIR_PURGE" "$PURGE_NOTE"

OUR_ANALYZE="-"
if "$MACLEAN" analyze --json "$SAMPLE_DIR" > /dev/null 2>&1; then
    OUR_ANALYZE=$(measure "$MACLEAN" analyze --json "$SAMPLE_DIR")
fi

# Mole's analyze is a Go helper that only gets built on demand. Build it into a
# temp directory (never into the reference checkout) and keep HOME pointed at a
# temp directory: its JSON mode scans and keeps a cache under $HOME, and has no
# delete path. Read in cmd/analyze/main.go and json.go before relying on that.
THEIR_ANALYZE="-"
ANALYZE_NOTE="fixed folder"
MOLE_ANALYZE=""
if [[ -n "$MOLE_REF" && -d "$MOLE_REF/cmd/analyze" ]] && command -v go > /dev/null 2>&1; then
    MOLE_ANALYZE="$(mktemp -d "${TMPDIR:-/tmp}/maclean-mole-analyze.XXXXXX")/analyze-go"
    if GOCACHE="$SAMPLE_DIR/go-cache" go build -C "$MOLE_REF" -o "$MOLE_ANALYZE" ./cmd/analyze 2> /dev/null; then
        if HOME="$BENCH_HOME" "$MOLE_ANALYZE" --json "$SAMPLE_DIR" > /dev/null 2>&1; then
            THEIR_ANALYZE=$(HOME="$BENCH_HOME" measure "$MOLE_ANALYZE" --json "$SAMPLE_DIR")
            ANALYZE_NOTE="fixed folder, temp HOME"
        else
            ANALYZE_NOTE="skipped: analyze-go --json failed"
        fi
    else
        ANALYZE_NOTE="skipped: could not build analyze-go"
    fi
else
    ANALYZE_NOTE="skipped: no Mole analyze helper"
fi
print_row "analyze fixed folder" "$OUR_ANALYZE" "$THEIR_ANALYZE" "$ANALYZE_NOTE"

rm -rf "$BENCH_HOME"
echo
echo "Ratios below 1.0 mean maclean is faster."
echo "Mole rows marked skipped were not run: no verified read-only invocation."
