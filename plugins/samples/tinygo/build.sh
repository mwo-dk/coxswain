#!/usr/bin/env bash
# Builds the TinyGo sample's component and prints its path; coxswain-core's plugin tests read it
# from COXSWAIN_TINYGO_PLUGIN. Also makes the package target/tinygo-sample/ (plugin.toml beside
# tinygo-sample.wasm, and its web/ folder). Needs Go, TinyGo (0.34 or later, for wasip2 components)
# and wasm-tools on PATH; the contract's Go bindings come with the SDK (plugins/sdk-go), the WASI's
# are generated here by wit-bindgen-go, a tool pinned in go.mod and go.sum.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/../../target}"
rm -rf wit/deps internal
mkdir -p wit/deps/cli wit/deps/coxswain
root="$(tinygo env TINYGOROOT)"
# TinyGo's own WASI 0.2.0, which its runtime is built against, and Coxswain's contract.
cp "$root"/lib/wasi-cli/wit/*.wit wit/deps/cli/
cp -r "$root"/lib/wasi-cli/wit/deps/* wit/deps/
cp ../../../crates/coxswain-core/wit/preview.wit ../../../crates/coxswain-core/wit/parallel.wit wit/deps/coxswain/
go tool wit-bindgen-go generate --world wasi -o internal ./wit >&2
mkdir -p "$target/tinygo-sample"
tinygo build -target=wasip2 --wit-package ./wit --wit-world sample -o "$target/tinygo-sample/tinygo-sample.wasm" . >&2
cp plugin.toml "$target/tinygo-sample/"
# The web view's folder, for a plugin that has one (`kinds` in plugin.toml names `web`).
rm -rf "$target/tinygo-sample/web"
if [ -d web ]; then cp -r web "$target/tinygo-sample/"; fi
# A path Rust can open on Windows too (Git Bash spells it /d/...).
if command -v cygpath >/dev/null; then cygpath -m "$target/tinygo-sample/tinygo-sample.wasm"; else echo "$target/tinygo-sample/tinygo-sample.wasm"; fi
