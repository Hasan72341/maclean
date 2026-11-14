#!/usr/bin/env bash
# Benchmarks the three lens modes on one read-only path.
# Timings come from the tool's own --trace markers, so they include detection,
# query, measurement and the walk without counting shell or wrapper overhead.
set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
BIN=${MACLEAN_BIN:-"$REPO_DIR/rust/target/release/maclean"}
RUNS=${RUNS:-3}
TARGET=${1:-"$HOME"}

if [[ ! -x "$BIN" ]]; then
  echo "maclean binary not found: $BIN" >&2
  echo "build it with: (cd \"$REPO_DIR/rust\" && cargo build --release)" >&2
  exit 1
fi
if [[ ! -e "$TARGET" ]]; then
  echo "path not found: $TARGET" >&2
  exit 1
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/maclean-lens-bench.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

min_of() {
  local values=("$@")
  if [[ ${#values[@]} -eq 0 ]]; then
    printf '%s' "-"
    return
  fi
  printf '%s\n' "${values[@]}" | sort -n | head -n 1
}

median_of() {
  local values=("$@")
  if [[ ${#values[@]} -eq 0 ]]; then
    printf '%s' "-"
    return
  fi
  printf '%s\n' "${values[@]}" | sort -n | awk '
    { value[NR] = $1 }
    END {
      if (NR % 2 == 1) {
        printf "%.3f", value[(NR + 1) / 2]
      } else {
        printf "%.3f", (value[NR / 2] + value[NR / 2 + 1]) / 2
      }
    }'
}

run_mode() {
  local name=$1
  shift
  local -a previews=()
  local -a exacts=()
  local run log preview exact preview_stats exact_stats
  for ((run = 1; run <= RUNS; run++)); do
    log="$tmp/${name}_${run}.log"
    if ! "$@" >/dev/null 2>"$log"; then
      echo "  $name run $run failed (the path may not be indexed)" >&2
      continue
    fi
    preview=$(sed -n 's/.*bench: preview=\([^ ]*\) exact=.*/\1/p' "$log" | tail -n 1)
    exact=$(sed -n 's/.*bench: preview=[^ ]* exact=\([^ ]*\).*/\1/p' "$log" | tail -n 1)
    if [[ -n "$preview" && "$preview" != "-" ]]; then
      previews+=("$preview")
    fi
    if [[ -n "$exact" && "$exact" != "-" ]]; then
      exacts+=("$exact")
    fi
  done
  if [[ ${#previews[@]} -eq 0 ]]; then
    preview_stats="-"
  else
    preview_stats="$(min_of "${previews[@]}") / $(median_of "${previews[@]}")"
  fi
  if [[ ${#exacts[@]} -eq 0 ]]; then
    exact_stats="-"
  else
    exact_stats="$(min_of "${exacts[@]}") / $(median_of "${exacts[@]}")"
  fi
  printf '%-14s %-22s %-22s\n' "$name" "$preview_stats" "$exact_stats"
}

printf 'lens hybrid benchmark\n'
printf '  path   %s\n' "$TARGET"
printf '  binary %s\n' "$BIN"
printf '  runs   %s\n\n' "$RUNS"
printf '%-14s %-22s %-22s\n' "mode" "preview min/median (s)" "exact min/median (s)"
run_mode "preview-only" "$BIN" lens "$TARGET" --preview --trace
run_mode "walk-only" "$BIN" lens "$TARGET" --spotlight off --trace --json
run_mode "hybrid" "$BIN" lens "$TARGET" --spotlight auto --trace --stream

if command -v hyperfine >/dev/null 2>&1; then
  printf '\nhyperfine wall time (min/median, seconds)\n'
  for mode in preview-only walk-only hybrid; do
    case "$mode" in
      preview-only) hf_command=$(printf '%q ' "$BIN" lens "$TARGET" --preview --trace) ;;
      walk-only) hf_command=$(printf '%q ' "$BIN" lens "$TARGET" --spotlight off --trace --json) ;;
      hybrid) hf_command=$(printf '%q ' "$BIN" lens "$TARGET" --spotlight auto --trace --stream) ;;
    esac
    hf_command+=">/dev/null 2>/dev/null"
    if hyperfine --warmup 0 --runs "$RUNS" --export-json "$tmp/hyperfine.json" "$hf_command" >/dev/null; then
      python3 - "$mode" "$tmp/hyperfine.json" <<'PY'
import json
import sys
mode, path = sys.argv[1], sys.argv[2]
result = json.load(open(path))["results"][0]
print(f"{mode:<14} {result['min']:.3f} / {result['median']:.3f}")
PY
    fi
  done
fi
