#!/usr/bin/env bash
# Benchmark for `maclean lens`.
#
#   scripts/bench-lens.sh [path] [repetitions]
#
# Times read-only `maclean lens <path> --json` runs and prints min/median
# wall clock, plus system time, peak RSS and the time at which 90% of the bytes
# were accounted for (from `--trace`). The Rust runs use a cache directory
# created under a temp dir, so the first run is cold and the rest exercise the
# repeat-scan cache; the Swift CLI has no cache. When the Rust CLI is built it
# compares against the Swift CLI in .build/release/maclean, and always prints
# `du -sk` for the same tree as an outside reference.
#
# Uses hyperfine when it is installed, otherwise plain repetitions. Nothing
# here writes outside a temp dir.
set -u

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${1:-$HOME}"
REPEATS="${2:-5}"
RUST_BIN="$ROOT_DIR/rust/target/release/maclean"
SWIFT_BIN="$ROOT_DIR/.build/release/maclean"

if [ ! -x "$RUST_BIN" ]; then
  echo "missing $RUST_BIN — run: cargo build --release --manifest-path rust/Cargo.toml" >&2
  exit 1
fi

human() { awk -v b="$1" 'BEGIN { printf "%.1f", b / 1048576 }'; }

# min/median of the samples on stdin, in seconds.
stats() {
  sort -n | awk '
    { v[NR] = $1 }
    END {
      if (NR == 0) { print "n/a"; exit }
      median = (NR % 2) ? v[(NR + 1) / 2] : (v[NR / 2] + v[NR / 2 + 1]) / 2
      printf "%.2f %.2f", v[1], median
    }'
}

# One timed run: prints "<wall> <user> <sys> <maxrss_kb> <ninety>".
timed() {
  local bin="$1" path="$2" out="$3" cache="$4"
  shift 4
  local args=(lens "$path" --json "$@")
  [ -n "$cache" ] && args+=(--cache-dir "$cache")
  /usr/bin/time -l "$bin" "${args[@]}" >"$out" 2>"$out.time" || return 1
  local wall user sys rss ninety
  wall=$(awk '/ real/ { print $1 }' "$out.time")
  user=$(awk '/ user/ { print $1 }' "$out.time")
  sys=$(awk '/ sys/ { print $1 }' "$out.time")
  rss=$(awk '/maximum resident set size/ { print $1 }' "$out.time")
  ninety=$(awk '/^bench: / { for (i = 1; i <= NF; i++) if ($i ~ /^ninety=/) { sub(/^ninety=/, "", $i); print $i } }' "$out.time" | tail -n 1)
  echo "$wall $user $sys $rss ${ninety:--}"
}

measure() {
  local bin="$1" path="$2" label="$3" use_cache="$4"
  shift 4
  local dir; dir=$(mktemp -d "${TMPDIR:-/tmp}/maclean-bench.XXXXXX")
  local cache=""
  [ "$use_cache" = 1 ] && cache="$dir/cache"
  local walls="" first=""
  local wall user sys rss ninety
  for _ in $(seq 1 "$REPEATS"); do
    read -r wall user sys rss ninety < <(timed "$bin" "$path" "$dir/out.json" "$cache" "$@") || {
      echo "$label: failed" >&2; rm -rf "$dir"; return 1; }
    walls="$walls$wall"$'\n'
    [ -z "$first" ] && first="$user $sys $rss ${ninety:--}"
    sleep 0.2
  done
  local best med
  read -r best med < <(printf '%s' "$walls" | stats)
  local first_user first_sys first_rss first_ninety
  read -r first_user first_sys first_rss first_ninety <<< "$first"
  echo "$label|$best|$med|$first_user|$first_sys|$first_ninety|$first_rss"
  rm -rf "$dir"
}

if command -v hyperfine >/dev/null 2>&1; then
  echo "hyperfine $(hyperfine --version 2>/dev/null | awk '{print $2}')"
  hf_cache=$(mktemp -d "${TMPDIR:-/tmp}/maclean-hf.XXXXXX")
  hyperfine --warmup 1 --runs "$REPEATS" --style basic \
    --command-name rust "$RUST_BIN lens '$TARGET' --mode full --json --cache-dir '$hf_cache' > /dev/null"
  rm -rf "$hf_cache"
  echo
fi

echo "lens $TARGET — $REPEATS runs"
printf '%-10s %8s %8s %8s %8s %8s %10s\n' binary min-s median-s user-s sys-s 90%-s peak-MB

rows=""
rows="$rows$(measure "$RUST_BIN" "$TARGET" "rust" 1 --mode full --trace)"$'\n'
if [ -x "$SWIFT_BIN" ]; then
  rows="$rows$(measure "$SWIFT_BIN" "$TARGET" "swift" 0)"$'\n'
else
  echo "note: no Swift CLI at .build/release/maclean, skipping the comparison" >&2
fi

printf '%s' "$rows" | while IFS='|' read -r label min med user sys ninety rss; do
  [ -z "${label:-}" ] && continue
  printf '%-10s %8s %8s %8s %8s %8s %10s\n' \
    "$label" "$min" "$med" "$user" "$sys" "${ninety:-—}" "$(human "${rss:-0}")"
done

# Total allocated size on disk for the same tree, as an outside check.
if command -v du >/dev/null 2>&1; then
  du_kb=$(du -sk "$TARGET" 2>/dev/null | awk '{print $1}')
  if [ -n "${du_kb:-}" ]; then
    echo
    printf 'du -sk: %s KiB (%s MiB)\n' "$du_kb" "$(human $((du_kb * 1024)))"
  fi
fi
