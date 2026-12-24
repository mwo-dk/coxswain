#!/usr/bin/env bash
# Builds the JavaScript sample's component with jco componentize (StarlingMonkey) and prints its
# path; coxswain-core's plugin tests read it from COXSWAIN_JS_PLUGIN. Also makes the package
# target/js-sample/ (plugin.toml beside js-sample.wasm, and its web/ folder). Needs Node.js and
# `npm ci` in plugins/.
# WASI's http and fetch-event are off: Coxswain's sealed WASI has no wasi:http, and refuses a
# component that imports it.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/../../target}"
mkdir -p "$target/js-sample"
# The contract and the world with `parallel`, as the SDK carries them (npm may keep the SDK in a node_modules further up).
wit=$(node --input-type=module -e 'import { fileURLToPath } from "node:url"; import { dirname } from "node:path"; console.log(dirname(fileURLToPath(import.meta.resolve("coxswain-plugin/wit/preview.wit"))))')
npx --no-install jco componentize src/plugin.js --bundle \
  --wit "$wit" --world-name switcher-threads \
  --disable http fetch-event -o "$target/js-sample/js-sample.wasm" >&2
cp plugin.toml "$target/js-sample/"
# The web view's folder, for a plugin that has one (`kinds` in plugin.toml names `web`).
rm -rf "$target/js-sample/web"
if [ -d web ]; then cp -r web "$target/js-sample/"; fi
# A path Rust can open on Windows too (Git Bash spells it /d/...).
if command -v cygpath >/dev/null; then cygpath -m "$target/js-sample/js-sample.wasm"; else echo "$target/js-sample/js-sample.wasm"; fi
