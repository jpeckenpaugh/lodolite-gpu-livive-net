#!/bin/sh
# Build and run the independent model-spin CPU oracle.
#
# Usage:
#   tools/spin-oracle/run.sh                      # gem frame 0
#   tools/spin-oracle/run.sh --model all --check  # all four models, all frames
#
# Exits nonzero when --check finds a pinned-hash mismatch.
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

cargo build --release --offline --manifest-path "$here/Cargo.toml"
exec "$here/target/release/spin-oracle" "$@"
