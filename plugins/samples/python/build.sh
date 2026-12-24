#!/usr/bin/env bash
# Builds the Python sample's component with componentize-py (pinned in
# plugins/sdk-python/requirements.txt, installed into target/componentize-py/ by
# componentize-py.sh) and prints its path; coxswain-core's plugin tests read it from
# COXSWAIN_PYTHON_PLUGIN. Also makes the package target/python-sample/ (plugin.toml beside
# python-sample.wasm, and its web/ folder), which `coxswain --plugin install` and `--plugin test`
# take. Needs Python 3.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/../../target}"
sdk=../../sdk-python
work="$target/python-sample-build"
rm -rf "$work" && mkdir -p "$work/wit" "$target/python-sample"
cp ../../../crates/coxswain-core/wit/preview.wit ../../../crates/coxswain-core/wit/parallel.wit "$sdk/wit/world.wit" "$work/wit/"
# componentize-py generates the contract's bindings itself, and bundles the app, the SDK and
# the parts of Python's standard library they import.
"$sdk/componentize-py.sh" -q -d "$work/wit" -w switcher-threads componentize -p . -p "$sdk" app \
  -o "$target/python-sample/python-sample.wasm" >&2
cp plugin.toml "$target/python-sample/"
# The web view's folder, for a plugin that has one (`kinds` in plugin.toml names `web`).
rm -rf "$target/python-sample/web"
if [ -d web ]; then cp -r web "$target/python-sample/"; fi
# A path Rust can open on Windows too (Git Bash spells it /d/...).
if command -v cygpath >/dev/null; then cygpath -m "$target/python-sample/python-sample.wasm"; else echo "$target/python-sample/python-sample.wasm"; fi
