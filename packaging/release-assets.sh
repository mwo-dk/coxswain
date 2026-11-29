#!/usr/bin/env bash
# The files every release carries: what release.yml's build jobs make, job by job (a job of its
# own for each build, named as below). Before publishing, release.yml's `verify` job checks the
# draft against this list, and release-check.yml checks the published release: a file missing or
# one too many fails both, so a new build job needs its line here (and a place in verify's needs).
#
#   packaging/release-assets.sh v2.11.0          the list
#   packaging/release-assets.sh v2.11.0 --job J  the files build job J hands on (files-J)
#   packaging/release-assets.sh v2.11.0 <dir>    check the downloads in <dir>: exactly the list
#                                                (and SHA256SUMS, when there), each .sha256 and
#                                                SHA256SUMS matching, SHA256SUMS naming every file
set -euo pipefail
export LC_ALL=C
tag="$1" v="${1#v}"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "::error::Not a release tag: $tag"; exit 1; }

# Each line: the build job whose artifact (files-<job>) holds the files, then the files. A
# desktop installer's .sha256 is not in its job's artifact: verify writes it.
job() { j=$1; shift; for f in "$@"; do echo "$j $f"; done; }
archive() { job "$1" "$2" "$2.sha256"; }

expected() {
  # desktop-*: the Tauri bundler, one job per system
  job desktop-linux-x64 "Coxswain_${v}_amd64.deb" "Coxswain_${v}_amd64.AppImage" "Coxswain-${v}-1.x86_64.rpm"
  job desktop-linux-arm64 "Coxswain_${v}_arm64.deb" "Coxswain_${v}_aarch64.AppImage" "Coxswain-${v}-1.aarch64.rpm"
  job desktop-macos-arm64 "Coxswain_${v}_aarch64.dmg" "Coxswain_${v}_aarch64.app.tar.gz"
  job desktop-macos-x64 "Coxswain_${v}_x64.dmg" "Coxswain_${v}_x64.app.tar.gz"
  job desktop-windows-x64 "Coxswain_${v}_x64-setup.exe" "Coxswain_${v}_x64_en-US.msi"
  job desktop-windows-arm64 "Coxswain_${v}_arm64-setup.exe" "Coxswain_${v}_arm64_en-US.msi"
  # terminal-*: the terminal app, each archive with its .sha256
  for t in x86_64-unknown-linux-musl aarch64-unknown-linux-musl aarch64-apple-darwin x86_64-apple-darwin; do
    archive "terminal-$t" "coxswain-terminal-$tag-$t.tar.gz"
  done
  for t in x86_64-pc-windows-msvc aarch64-pc-windows-msvc; do
    archive "terminal-$t" "coxswain-terminal-$tag-$t.zip"
  done
  # freebsd and unix-*: the terminal app, and the desktop app but on illumos
  archive freebsd "coxswain-terminal-$tag-x86_64-unknown-freebsd.tar.gz"
  archive freebsd "coxswain-desktop-$tag-x86_64-unknown-freebsd.tar.gz"
  for s in netbsd openbsd illumos; do
    archive "unix-$s" "coxswain-terminal-$tag-x86_64-unknown-$s.tar.gz"
    [ "$s" = illumos ] || archive "unix-$s" "coxswain-desktop-$tag-x86_64-unknown-$s.tar.gz"
  done
  job boms "coxswain-$v.cbom.cdx.json" "coxswain-desktop-$v.sbom.cdx.json" "coxswain-terminal-$v.sbom.cdx.json" THIRD-PARTY-NOTICES.md
}
list() { expected | awk '{ print $2; if ($1 ~ /^desktop-/) print $2 ".sha256" }' | sort; }

if [ $# -lt 2 ]; then list; exit 0; fi
if [ "$2" = --job ]; then expected | awk -v j="$3" '$1 == j { print $2 }' | sort; exit 0; fi

cd "$2"
bad=0
fail() { echo "::error title=$tag is not complete::$*"; bad=1; }
have=$(ls -A | grep -vx SHA256SUMS | sort)
missing=$(comm -23 <(list) <(printf '%s\n' "$have") | xargs)
extra=$(comm -13 <(list) <(printf '%s\n' "$have") | xargs)
[ -z "$missing" ] || fail "missing: $missing"
[ -z "$extra" ] || fail "not expected: $extra"
for s in *.sha256; do
  [ -f "$s" ] || continue
  f="${s%.sha256}"
  [ -f "$f" ] || continue
  [ "$(awk '{print $1; exit}' "$s")" = "$(sha256sum "$f" | awk '{print $1}')" ] || fail "$s does not match $f"
done
for f in $have; do [ -s "$f" ] || fail "$f is empty"; done
if [ -f SHA256SUMS ]; then
  sha256sum --quiet -c SHA256SUMS || fail "SHA256SUMS does not match the files"
  unlisted=$(comm -23 <(printf '%s\n' "$have") <(awk '{sub(/^\*/, "", $2); print $2}' SHA256SUMS | sort) | xargs)
  [ -z "$unlisted" ] || fail "not in SHA256SUMS: $unlisted"
fi
[ "$bad" = 0 ] && echo "$tag: all $(list | wc -l) files, their checksums match."
exit "$bad"
