#!/usr/bin/env bash
# Build everything the benchmark needs (release) and run one scenario.
#   tools/bench/run.sh bench/preliminary.toml [extra mcrs-bench run args...]
# Env:
#   MCRS_SOURCE=head (default) build mcrs from `git archive HEAD` (committed tree only, reproducible;
#               the shared working tree is edited concurrently by other agents) + this checkout's
#               mc-bench; MCRS_SOURCE=worktree builds the working tree as is.
#   BENCH_CPUS  CPU list for mcrs-bench and its bots (default 12-15)
#   BENCH_OUT   output directory (default bench-results)
#   CARGO_TARGET_DIR (default ~/.cache/mcrs-target/bench[-ws])
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCENARIO="$(realpath "${1:?usage: tools/bench/run.sh <scenario.toml> [args...]}")"
shift
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
cd "$ROOT"
[ -f server.jar ] || { echo "server.jar (official 26.3) must be at the repository root" >&2; exit 1; }
OUT="$(realpath -m "${BENCH_OUT:-$ROOT/bench-results}")"
mkdir -p "$OUT"
if [ "${MCRS_SOURCE:-head}" = head ]; then
  WS="$ROOT/run/bench/ws"
  rm -rf "$WS" && mkdir -p "$WS"
  git archive HEAD | tar -x -C "$WS"
  rm -rf "$WS/crates/mc-bench" "$WS/bench" && cp -r crates/mc-bench "$WS/crates/" && cp -r bench "$WS/"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/mcrs-target/bench-ws}"
  (cd "$WS" && cargo build --release -p mc-server -p mc-bench -p mc-worldgen-diff)
  SRC="git HEAD $(git rev-parse HEAD) (committed tree via git archive; uncommitted work in the shared checkout excluded)"
else
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/mcrs-target/bench}"
  # record exactly what is built: HEAD + the uncommitted diff of tracked files + untracked files
  mkdir -p "$OUT/raw"
  STAMP="$(date +%Y%m%d-%H%M%S)"
  DIFF="$OUT/raw/worktree-$STAMP.diff"
  { git diff HEAD --binary; git ls-files --others --exclude-standard -z crates tools bench | xargs -0 -r git diff --no-index --binary /dev/null 2>/dev/null; } > "$DIFF" || true
  cargo build --release -p mc-server -p mc-bench -p mc-worldgen-diff
  SRC="working tree on top of $(git rev-parse HEAD) with $(git status --porcelain | wc -l) uncommitted paths (diff sha256 $(sha256sum "$DIFF" | cut -c1-16), saved as bench-results/raw/$(basename "$DIFF")), built $(date -Is)"
fi
# Java helpers only for the workloads that use them (kernel: GenBench; correctness: extractor)
if grep -q '^\[kernel\]' "$SCENARIO"; then tools/bench/genbench.sh >/dev/null; fi
if grep -q '^\[correctness\]' "$SCENARIO"; then tools/java-extractor/build.sh >/dev/null; fi
exec taskset -c "${BENCH_CPUS:-12-15}" "$CARGO_TARGET_DIR/release/mcrs-bench" run "$SCENARIO" --out "$OUT" \
  --mcrs "$CARGO_TARGET_DIR/release/mcrs" --mcrs-source "$SRC" "$@"
