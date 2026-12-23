#!/usr/bin/env bash
# Build adf and copy it to ~/.local/bin (or $1).
set -euo pipefail
cd "$(dirname "$0")/.."
dest="${1:-$HOME/.local/bin}"
scripts/check-deps.sh
cargo build --locked --release -p adf-cli
bin=target/release/adf
mkdir -p "$dest"
install -m 755 "$bin" "$dest/adf"
echo "installed $dest/adf"
case ":$PATH:" in *":$dest:"*) ;; *) echo "Add $dest to your PATH." ;; esac
