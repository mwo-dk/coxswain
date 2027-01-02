#!/usr/bin/env bash
# Where a plugin kit stands on its registry, from what anyone can read there; no token.
#
#   packaging/kits-state.sh pypi|npm X.Y.Z             prints one word:
#     published  X.Y.Z is there, whole
#     missing    X.Y.Z is not there, and a release has published there before
#     unproven   npm has the package, but no version that a release published: the trusted
#                publisher on npmjs.com is missing, expired or not used yet
#     absent     the registry does not know the package: it was never set up
#   packaging/kits-state.sh pypi|npm X.Y.Z preflight   says it in words; never fails
#   packaging/kits-state.sh pypi|npm X.Y.Z check       after a release: fails only for `missing`
#                (and when the registry cannot be read). Until the owner has set the registry up
#                it warns, so the kits never turn a release red before that.
#
# What the owner sets up, once: packaging/README.md, "PyPI and npm".
set -euo pipefail
reg=${1:?pypi or npm} ver=${2:?a version} mode=${3:-state}
case "$reg" in
  pypi) name=PyPI url=${KITS_PYPI:-https://pypi.org}/simple/coxswain-plugin/ accept=application/vnd.pypi.simple.v1+json ;;
  npm) name=npm url=${KITS_NPM:-https://registry.npmjs.org}/coxswain-plugin accept=application/json ;;
  *) echo "kits-state.sh: pypi or npm, not $reg" >&2; exit 64 ;;
esac
body=$(mktemp)
trap 'rm -f "$body"' EXIT
code=$(curl -sS --max-time 60 --retry "${KITS_RETRY:-4}" -A "coxswain release (github.com/mwo-dk/coxswain)" -H "Accept: $accept" -o "$body" -w '%{http_code}' "$url") || code=none
case "$code" in
  404) state=absent ;;
  # A project on PyPI is made by the first release that publishes there, even one that fails then.
  200) if [ "$reg" = pypi ]; then
         state=$(jq -r --arg v "$ver" '[.files[].filename] as $f | if all("coxswain_plugin-\($v)-py3-none-any.whl", "coxswain_plugin-\($v).tar.gz"; IN($f[])) then "published" else "missing" end' "$body")
       else # A version that a workflow published carries attestations.
         state=$(jq -r --arg v "$ver" 'if .versions[$v] then "published" elif any(.versions[]?; .dist.attestations) then "missing" else "unproven" end' "$body")
       fi ;;
  *) state=unknown ;;
esac

how="See packaging/README.md, \"PyPI and npm\"."
case "$mode:$state" in
  state:unknown) echo "kits-state.sh: $name did not answer (HTTP $code)" >&2; exit 1 ;;
  state:*) echo "$state" ;;
  *:published) echo "coxswain-plugin $ver is on $name" ;;
  preflight:missing) echo "$name is set up: this release publishes coxswain-plugin $ver there" ;;
  check:missing) echo "::error title=$name::coxswain-plugin $ver is not on $name, where earlier releases are. $how"; exit 1 ;;
  preflight:unknown) echo "::warning title=$name::$name did not answer (HTTP $code), so it is not known whether the plugin kit can be published there. The release goes on." ;;
  check:unknown) echo "::error title=$name::$name did not answer (HTTP $code)"; exit 1 ;;
  preflight:absent | preflight:unproven)
    if [ "$reg" = pypi ]; then now="PyPI has no project coxswain-plugin yet. If its pending publisher is registered, this release makes the project; if not, it says so and goes on."
    elif [ "$state" = absent ]; then now="npm has no package coxswain-plugin yet, and a release cannot make it: its first version is published by hand."
    else now="npm has coxswain-plugin, but no release has published it yet. If its trusted publisher was added in the last two days, this release does; if not, it says so and goes on."; fi
    echo "::warning title=$name is not set up yet::$now Nothing else waits for it. $how" ;;
  check:*) echo "::warning title=$name is not set up yet::coxswain-plugin $ver (the plugin kit) is not on $name. The release is complete without it. $how" ;;
  *) echo "kits-state.sh: preflight or check, not $mode" >&2; exit 64 ;;
esac
