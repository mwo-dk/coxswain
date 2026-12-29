#!/bin/sh
# Builds the three published crates as `cargo install coxswain` without --locked does: packed,
# unpacked outside the checkout, no lock file, so Cargo takes the newest version each requirement
# allows. It fails when a library's new version no longer builds with ours: hold that library in
# Cargo.toml (`~2.3`) with a word on what lifts it. fresh-build.yml runs it weekly.
# Without --features sql: DuckDB's crate is held at one exact version.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
cd "$root"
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
