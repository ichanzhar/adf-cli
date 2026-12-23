#!/usr/bin/env bash
# Download all sources once into vendor/ and build offline from then on.
# Cargo checks every file against the checksums in Cargo.lock.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p .cargo
cargo vendor --locked vendor > .cargo/config.toml
echo "Done. Commit vendor/ and .cargo/config.toml. Builds no longer use the network."
