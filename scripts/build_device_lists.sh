#!/usr/bin/env bash
# Run after cargo leptos build. Only local device edits and an explicitly
# opened local list load this editor. Missing bundles use the full editor.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:-target/site/pkg}/device"
# Keep route solving out of the offline editor and account-copy checks.
# Only a user asking for current market trips downloads the second module.
cargo build --locked --target wasm32-unknown-unknown --profile wasm-release -p ultros-device-lists -p ultros-device-trips
for module in device_lists device_trips; do
  wasm-bindgen "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm-release/ultros_${module}.wasm" \
    --target web --no-typescript --remove-name-section --remove-producers-section --out-dir "$out" --out-name "$module"
  if command -v wasm-opt >/dev/null; then
    wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
      "$out/${module}_bg.wasm" -o "$out/${module}_bg.wasm"
  fi
done
cp ultros/static/workspace-device.js "$out/editor.js"
cp ultros/static/guest-list-store.mjs ultros/static/device-view.js ultros/static/device-crafting.js "$out/"
# The offline shell has no page router. Preserve one versioned cache entry
# with both the shared table rules and the local editor controls.
cat ultros/static/workspace.css ultros/static/workspace-local.css > "$out/workspace.css"
for file in "$out"/{device_lists.js,device_lists_bg.wasm,device_trips.js,device_trips_bg.wasm,guest-list-store.mjs,editor.js,device-view.js,device-crafting.js,workspace.css}; do
  gzip -9 -c "$file" > "$file.gz"
  if command -v brotli >/dev/null; then
    brotli -q 11 -c "$file" > "$file.br"
  else
    rm -f -- "$file.br"
  fi
done
