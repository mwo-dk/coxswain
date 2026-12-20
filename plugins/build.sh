#!/usr/bin/env bash
# Builds the sample plugin's component and prints its path; coxswain-core's plugin tests read it
# from COXSWAIN_SAMPLE_PLUGIN. Also makes the package target/sample-plugin/ (plugin.toml beside
# sample.wasm, and its web/ folder), which `coxswain --plugin install` and `--plugin test` take. Needs the
# wasm32-unknown-unknown target (CI adds it).
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --locked --release -p coxswain-sample-plugin --target wasm32-unknown-unknown >&2
cargo run --locked --release -p componentize -- \
  "$target/wasm32-unknown-unknown/release/coxswain_sample_plugin.wasm" "$target/sample.wasm" >&2
mkdir -p "$target/sample-plugin"
cp sample/plugin.toml "$target/sample.wasm" "$target/sample-plugin/"
rm -rf "$target/sample-plugin/web" && cp -r sample/web "$target/sample-plugin/"
# A path Rust can open on Windows too (Git Bash spells it /d/...).
if command -v cygpath >/dev/null; then cygpath -m "$target/sample.wasm"; else echo "$target/sample.wasm"; fi
