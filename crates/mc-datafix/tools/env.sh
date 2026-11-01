# Sourced by the tool scripts: ROOT = repository root, RUN = scratch dir (gitignored).
TOOLS="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd -P)"
ROOT="$(cd "$TOOLS/../../.." && pwd -P)"
RUN="${DATAFIX_RUN:-$ROOT/run/datafix}"
VERSIONS="${DATAFIX_VERSIONS:-1.18.2 1.19.4 1.20.1 1.20.6 1.21.1 1.21.4 1.21.11 26.2}"
DIFFWORLD="${CARGO_TARGET_DIR:-$HOME/.cache/mcrs-target/datafix}/release/examples/diffworld"
mkdir -p "$RUN"
