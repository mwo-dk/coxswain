#!/usr/bin/env bash
# Installs the packed plugin kits (packaging/kits.sh OUT) as an author would, in empty folders
# outside the repository with a home of their own, and builds the Python and JavaScript samples
# with them. Writes python-sample.wasm and js-sample.wasm to OUT; ci.yml has coxswain-core's plugin
# tests run those. Needs Python 3 with venv, Node.js, and `npm ci` done in plugins/ (jco comes from there, at
# the lock's versions).
#
#   plugins/kits-try.sh OUT
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(cd "$1" && pwd)
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
export HOME="$t/home"
unset PYTHONPATH XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME
mkdir "$HOME" "$t/py" "$t/js"

python3 -m venv "$t/py/.venv"
"$t/py/.venv/bin/pip" install --quiet --disable-pip-version-check --require-hashes -r "$here/sdk-python/requirements.txt"
"$t/py/.venv/bin/pip" install --quiet --disable-pip-version-check --no-index "$out"/pypi/*.whl
cp "$here"/samples/python/*.py "$t/py/"
(cd "$t/py" && export VIRTUAL_ENV="$t/py/.venv" && .venv/bin/componentize-py -q -w switcher-threads componentize app -o "$out/python-sample.wasm")
echo "Python kit: the sample is built with it"

cp -R "$here/samples/js/src" "$t/js/"
(cd "$t/js" && echo '{ "private": true, "type": "module" }' >package.json
  npm install --silent --ignore-scripts --no-audit --no-fund --offline "$out"/npm/*.tgz
  "$here/node_modules/.bin/jco" componentize src/plugin.js --bundle --wit node_modules/coxswain-plugin/wit \
    --world-name switcher-threads --disable http fetch-event -o "$out/js-sample.wasm" >/dev/null)
echo "JavaScript kit: the sample is built with it"
