#!/bin/sh
# Compiles the three published crates with the versions `cargo install coxswain` without --locked
# takes: packed, unpacked outside the checkout, no lock file, so Cargo takes the newest version each
# requirement allows. It fails when a library's new version no longer compiles with ours: hold that
# library in Cargo.toml (`~2.3`) with a word on what lifts it. fresh-build.yml runs it weekly.
# `cargo check`, so nothing is linked, and for this machine's system only. Without --features sql:
# DuckDB takes long to compile, and its crate is held at one exact version (what builds it is not).
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$root"
# The checkout's own target folder, whichever its settings name: they do not reach $tmp.
CARGO_TARGET_DIR=$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
export CARGO_TARGET_DIR
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
cargo package --no-verify --allow-dirty -p coxswain-core -p coxswain
cargo package --no-verify --allow-dirty --manifest-path plugins/Cargo.toml -p coxswain-plugin --target-dir "$CARGO_TARGET_DIR"
for c in coxswain-core coxswain coxswain-plugin; do
  tar xzf "$CARGO_TARGET_DIR/package/$c-$version.crate" -C "$tmp"
  rm -f "$tmp/$c-$version/Cargo.lock"
done
cd "$tmp"
# This checkout's coxswain-core, not the published one.
core="patch.crates-io.coxswain-core.path=\"$tmp/coxswain-core-$version\""
app="coxswain-$version/Cargo.toml"
cargo check --config "$core" --manifest-path "$app"
cargo check --config "$core" --manifest-path "$app" --no-default-features
cargo check --config "$core" --manifest-path "$app" --features plugins
cargo check --manifest-path "coxswain-plugin-$version/Cargo.toml" --target wasm32-unknown-unknown
