#!/usr/bin/env bash
# Packs the Python and JavaScript plugin kits as they go to PyPI and npm (release.yml's `kits`
# job; ci.yml tries the same files with plugins/kits-try.sh): an sdist and a wheel made from it in
# OUT/pypi, npm's tarball in OUT/npm. Publishes nothing. Fails when a kit's version is not the
# app's, when its copy of the contract or the limits is old, or when a file holds anything but the
# kit's own files. Needs git, Python 3.11 or later with venv, and npm.
#
#   packaging/kits.sh OUT
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# = 1 ] || { echo "usage: kits.sh OUT" >&2; exit 64; }
mkdir -p "$1/pypi" "$1/npm"
out=$(cd "$1" && pwd)
[ -z "$(ls -A "$out/pypi" "$out/npm" | grep -v -e '^$' -e ':$')" ] || { echo "kits.sh: $out/pypi or $out/npm is not empty" >&2; exit 64; }
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
fail() { echo "::error title=Plugin kits::$1"; exit 1; }

app=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
py=$(sed -n 's/^version = "\(.*\)"$/\1/p' plugins/sdk-python/pyproject.toml)
js=$(python3 -c 'import json; print(json.load(open("plugins/sdk-js/package.json"))["version"])')
[ -n "$app" ] && [ "$app" = "$py" ] && [ "$app" = "$js" ] || fail "the versions differ: Coxswain $app, Python $py, JavaScript $js"

# Built from a copy, so the checkout stays as it is.
mkdir "$t/sdist" && cp -R plugins/sdk-python "$t/sdk-python"
python3 "$PWD/plugins/sdk-python/genlimits.py"
git diff --exit-code -- plugins/sdk-python || fail "the Python kit's contract or limits are old: run plugins/sdk-python/genlimits.py and commit"

python3 -m venv "$t/venv"
"$t/venv/bin/python" -m pip install --quiet --disable-pip-version-check --only-binary :all: --require-hashes -r plugins/sdk-python/build-requirements.txt
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
build() { (cd "$1" && "$t/venv/bin/python" -c 'import sys, setuptools.build_meta as b; getattr(b, sys.argv[1])(sys.argv[2])' "$2" "$out/pypi" >"$t/log" 2>&1) || { cat "$t/log"; fail "$2"; }; }
build "$t/sdk-python" build_sdist
tar xzf "$out/pypi/coxswain_plugin-$app.tar.gz" -C "$t/sdist"
build "$t/sdist/coxswain_plugin-$app" build_wheel
npm pack --silent --ignore-scripts --pack-destination "$out/npm" ./plugins/sdk-js >/dev/null

# What each may hold: the kit's own files in git, and what the format adds.
same() { diff <(sort "$t/want") <(sort "$t/have") || fail "$1 holds other files than it should (< missing, > too much)"; echo "$1: $(wc -l <"$t/have") files"; }
kit() { git ls-files "$1" | sed "s#^$1/##"; }
i="coxswain_plugin-$app.dist-info"
{ kit plugins/sdk-python | grep '^coxswain_plugin/'; printf '%s\n' "$i/METADATA" "$i/RECORD" "$i/WHEEL" "$i/licenses/LICENSE" "$i/top_level.txt"; } >"$t/want"
python3 -m zipfile -l "$out/pypi/coxswain_plugin-$app-py3-none-any.whl" | sed -n '2,$s/ .*//p' >"$t/have"
same "coxswain_plugin-$app-py3-none-any.whl"
{ kit plugins/sdk-python | grep -E '^(coxswain_plugin/|LICENSE$|README.md$|MANIFEST.in$|pyproject.toml$)'
  printf '%s\n' PKG-INFO setup.cfg coxswain_plugin.egg-info/{PKG-INFO,SOURCES.txt,dependency_links.txt,top_level.txt}; } >"$t/want"
tar tzf "$out/pypi/coxswain_plugin-$app.tar.gz" | grep -v '/$' | sed 's#^[^/]*/##' >"$t/have"
same "coxswain_plugin-$app.tar.gz"
kit plugins/sdk-js | grep -E '^(src|types|wit)/|^(LICENSE|README.md|package.json)$' >"$t/want"
tar tzf "$out/npm/coxswain-plugin-$app.tgz" | sed 's#^package/##' >"$t/have"
same "coxswain-plugin-$app.tgz"
