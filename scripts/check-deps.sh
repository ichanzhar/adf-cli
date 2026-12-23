#!/usr/bin/env bash
# Fails when a crate is added, removed or updated without you approving it.
#   scripts/check-deps.sh            compare with deps.allow
#   scripts/check-deps.sh --accept   approve the current list
set -euo pipefail
cd "$(dirname "$0")/.."
list() {
  for t in aarch64-apple-darwin x86_64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
    cargo tree --locked --workspace --target "$t" -e normal,build --prefix none --format '{p}'
  done | sed 's/ (\*)$//' | grep -v ' (/' | grep . | LC_ALL=C sort -u
}
if [ "${1:-}" = "--accept" ]; then
  list > deps.allow
  echo "approved $(wc -l < deps.allow | tr -d ' ') crates"
elif list | diff deps.allow - ; then
  echo "dependencies unchanged: $(wc -l < deps.allow | tr -d ' ') crates"
else
  echo "Dependencies changed (< approved, > now). Review them, then run: scripts/check-deps.sh --accept" >&2
  exit 1
fi
