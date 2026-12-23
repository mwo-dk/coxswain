#!/usr/bin/env bash
# Generates the contract's Python bindings (the modules `wit` and `componentize_py_types`) from
# Coxswain's one preview.wit into target/sdk-python-bindings/, and prints that folder: put it and
# this one on PYTHONPATH to run the SDK's tests or check a plugin's types outside the component.
# A component needs none of this: componentize-py generates the same bindings while it builds.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/../target}"
out="$target/sdk-python-bindings"
# The contract beside the output, not in it: the bindings' own package is called `wit` too.
rm -rf "$out" "$out-wit" && mkdir -p "$out-wit"
cp ../../crates/coxswain-core/wit/preview.wit ../../crates/coxswain-core/wit/parallel.wit wit/world.wit "$out-wit/"
./componentize-py.sh -q -d "$out-wit" -w previewer-threads bindings "$out" >&2
if command -v cygpath >/dev/null; then cygpath -m "$out"; else echo "$out"; fi
