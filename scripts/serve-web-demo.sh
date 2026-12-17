#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../crates/voxid-gui"

if ! command -v trunk >/dev/null 2>&1; then
  echo "error: trunk is not installed (install with: cargo install trunk wasm-bindgen-cli)" >&2
  exit 1
fi

exec trunk serve --open "$@"
