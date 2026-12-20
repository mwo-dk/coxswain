#!/usr/bin/env bash
# Runs the pinned componentize-py (requirements.txt) with these arguments. It is installed, checked
# against its hashes, into a virtual environment under the target folder
# (target/componentize-py/), made the first time; needs Python 3 with venv. A componentize-py
# already on PATH at the pinned version is used as it is.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
pin=$(sed -n 's/^componentize-py==\([^ ]*\).*/\1/p' "$here/requirements.txt")
if [ "$(componentize-py --version 2>/dev/null)" = "componentize-py $pin" ]; then
  exec componentize-py "$@"
fi
target="${CARGO_TARGET_DIR:-$here/../target}"
venv="$target/componentize-py"
bin="$venv/bin"
[ -d "$venv/Scripts" ] && bin="$venv/Scripts"
if [ "$("$bin/componentize-py" --version 2>/dev/null)" != "componentize-py $pin" ]; then
  py=$(command -v python3 || command -v python)
  # Made afresh: a folder left half there (a cache restored in part) would keep a broken pip.
  "$py" -m venv --clear "$venv" >&2
  bin="$venv/bin"
  [ -d "$venv/Scripts" ] && bin="$venv/Scripts"
  "$bin/python" -m pip install --quiet --disable-pip-version-check --require-hashes -r "$here/requirements.txt" >&2
fi
exec "$bin/componentize-py" "$@"
