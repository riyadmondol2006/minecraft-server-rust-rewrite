#!/usr/bin/env bash
# Generate the Java reference once, then run a supplied Rust dump executable with
# the identical arguments. The executable must implement the documented oracle CLI.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [[ $# -lt 1 ]]; then echo 'usage: tools/difftest.sh RUST_DUMP_EXECUTABLE [worldgen options excluding --out]' >&2; exit 2; fi
RUST_DUMP="$(realpath "$1")"; shift
WORK="$(mktemp -d "$ROOT/run/extractor/difftest.XXXXXXXX")"
"$ROOT/tools/java-extractor/run.sh" worldgen "$@" --out "$WORK/java"
"$RUST_DUMP" worldgen "$@" --out "$WORK/rust"
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/mcrs-target/extractor}" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
cargo run --manifest-path "$ROOT/crates/mc-worldgen-diff/Cargo.toml" -- "$WORK/java" "$WORK/rust"
