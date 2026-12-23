#!/usr/bin/env bash
# Everything CI should run.
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/check-deps.sh
cargo clippy --locked --workspace --all-targets --features adf-cli/test-server -- -D warnings
cargo test --locked --release --workspace --features adf-cli/test-server
if command -v cargo-deny > /dev/null; then cargo deny --locked check; else echo "cargo-deny is not installed, skipped"; fi
