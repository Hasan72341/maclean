#!/usr/bin/env bash
# Benchmark for `maclean lens`.
#
#   scripts/bench-lens.sh [path] [repetitions]
#
# Times a read-only `maclean lens <path> --json` run and prints min/median
# wall clock, plus system time and peak RSS from /usr/bin/time. When the
# Rust CLI is built it compares against the Swift CLI in .build/release/maclean,
# and always prints `du -sk` for the same tree as an outside reference.
#
# Uses hyperfine when it is installed (and for the warm/cold comparison),
# otherwise plain repetitions. Nothing here writes outside a temp dir.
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

# One timed run: prints "<wall> <user> <sys> <maxrss_kb>".
timed() {
  local bin="$1" path="$2" out="$3"
  /usr/bin/time -l "$bin" lens "$path" --json >"$out" 2>"$out.time" || return 1
  local wall user sys rss
  wall=$(awk '/ real/ { print $1 }' "$out.time")
  user=$(awk '/ user/ { print $1 }' "$out.time")
  sys=$(awk '/ sys/ { print $1 }' "$out.time")
  rss=$(awk '/maximum resident set size/ { print $1 }' "$out.time")
  echo "$wall $user $sys $rss"
}

measure() {
  local bin="$1" path="$2" label="$3"
  local dir; dir=$(mktemp -d "${TMPDIR:-/tmp}/maclean-bench.XXXXXX")
  local walls="" first=""
  local wall user sys rss
  for _ in $(seq 1 "$REPEATS"); do
    read -r wall user sys rss < <(timed "$bin" "$path" "$dir/out.json") || {
      echo "$label: failed" >&2; rm -rf "$dir"; return 1; }
    walls="$walls$wall"$'\n'
    [ -z "$first" ] && first="$user $sys $rss"
    sleep 0.2
  done
  local best med
  read -r best med < <(printf '%s' "$walls" | stats)
  read -r first_user first_sys first_rss <<< "$first"
  echo "$label|$best|$med|$first_user|$first_sys|$first_rss"
  rm -rf "$dir"
}

if command -v hyperfine >/dev/null 2>&1; then
  echo "hyperfine $(hyperfine --version 2>/dev/null | awk '{print $2}')"
  hyperfine --warmup 1 --runs "$REPEATS" --style basic \
    --command-name rust "$RUST_BIN lens '$TARGET' --json > /dev/null"
  echo
fi

echo "lens $TARGET — $REPEATS runs"
printf '%-10s %8s %8s %8s %8s %10s\n' binary min-s median-s user-s sys-s peak-MB

rows=""
rows="$rows$(measure "$RUST_BIN" "$TARGET" "rust")"$'\n'
if [ -x "$SWIFT_BIN" ]; then
  rows="$rows$(measure "$SWIFT_BIN" "$TARGET" "swift")"$'\n'
else
  echo "note: no Swift CLI at .build/release/maclean, skipping the comparison" >&2
fi

printf '%s' "$rows" | while IFS='|' read -r label min med user sys rss; do
  [ -z "${label:-}" ] && continue
  printf '%-10s %8s %8s %8s %8s %10s\n' \
    "$label" "$min" "$med" "$user" "$sys" "$(human "${rss:-0}")"
done

# Total allocated size on disk for the same tree, as an outside check.
if command -v du >/dev/null 2>&1; then
  du_kb=$(du -sk "$TARGET" 2>/dev/null | awk '{print $1}')
  if [ -n "${du_kb:-}" ]; then
    echo
    printf 'du -sk: %s KiB (%s MiB)\n' "$du_kb" "$(human $((du_kb * 1024)))"
  fi
fi
