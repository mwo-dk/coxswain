#!/bin/sh
# Bring sysutils/coxswain to version $1, in a FreeBSD VM: regenerate distinfo and
# Makefile.crates, build and check the package, copy the port back into packaging/freebsd, and
# write port.diff against the port as it is in the ports tree (empty when it is not there yet).
# release.yml runs it for each release; it works by hand the same way.
#
#   sh packaging/freebsd/update-port.sh v3.1.0            the release, from its tag
#   sh packaging/freebsd/update-port.sh v3.1.0 <commit>   before there is a tag (the Saturday
#       rehearsal): from GitHub's archive of that commit, its full hash. The port is then only
#       tried: its files are not copied back, and its diff is not one to file.
set -eu
v="${1#v}"
commit="${2:-}"
here=$(cd "$(dirname "$0")" && pwd)
out="$here/out"
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# step <what> <command…>: the command, its output shown as it comes. When it fails, an annotation
# names the step with its exit code, its last lines and what the kernel killed, since a build's
# own words for "out of memory" are only "signal: 9".
level=error
step() {
  what=$1; shift
  echo "=== update-port.sh: $what"
  rm -f "$tmp/rc"
  { rc=0; "$@" || rc=$?; echo "$rc" >"$tmp/rc"; } 2>&1 | tee "$tmp/log"
  rc=$(cat "$tmp/rc" 2>/dev/null || echo unknown)
  [ "$rc" != 0 ] || return 0
  {
    grep . "$tmp/log" | tail -n 15 | cut -c1-200 || true
    [ -s "$tmp/log" ] || echo "(it said nothing)"
    dmesg 2>/dev/null | grep 'was killed' | tail -n 3 || true
  } >"$tmp/said"
  echo "::$level title=FreeBSD port $v::$what failed (exit $rc). Its last lines:$(sed 's/%/%25/g; s/^/%0A/' "$tmp/said" | tr -d '\r\n')"
  return 1
}

# A step that fetches from far away: three tries, a minute apart. Only these are tried again: a
# build that failed would fail again, after another quarter of an hour.
fetched() {
  level=warning
  for _ in 1 2; do
    step "$@" && { level=error; return 0; }
    echo "trying again in ${PORT_WAIT:-60} s"; sleep "${PORT_WAIT:-60}"
  done
  level=error
  step "$@"
}

# The quarterly ports tree: with main, USES=cargo wants a newer lang/rust than the packages
# have for days after each Rust bump (the quarterly and the latest package sets both lag it)
# and builds Rust from source, for hours. The quarterly branch asks for the Rust of the
# quarter, which both package sets have. The port itself is submitted against main: the diff
# is made against it.
ports_tree() {
  branch="$(date +%Y)Q$(( ($(date +%m | sed 's/^0//') - 1) / 3 + 1 ))"
  echo "ports tree: $branch"
  git clone -q --depth 1 -b "$branch" https://git.FreeBSD.org/ports.git /usr/ports ||
    { echo "no $branch branch yet: main"; git clone -q --depth 1 https://git.FreeBSD.org/ports.git /usr/ports; }
}
[ -d /usr/ports/Mk ] || fetched "cloning the ports tree" ports_tree
# The + matters: a shallow main that moved since an earlier fetch is no fast-forward, and without
# it git refuses the update, with -q without a word (the 3.0.0 release's third try).
fetched "fetching the ports tree's main" git -C /usr/ports fetch -q --depth 1 origin +main:refs/remotes/origin/main
port=/usr/ports/sysutils/coxswain
in_tree=no
git -C /usr/ports cat-file -e origin/main:sysutils/coxswain/Makefile 2>/dev/null && in_tree=yes
echo "$in_tree" >"$out/in-tree"

rm -rf "$port"
cp -R "$here/sysutils/coxswain" "$port"
cd "$port"
sed -i '' "s/^DISTVERSION=.*/DISTVERSION=	$v/" Makefile
if [ -n "$commit" ]; then
  # In the Makefile, not on make's command line, which would reach the dependencies' ports too.
  awk -v c="$commit" '{ print } /^GH_ACCOUNT=/ { print "GH_TAGNAME=\t" c }' Makefile >"$tmp/Makefile"
  cp "$tmp/Makefile" Makefile
  grep -q "^GH_TAGNAME=" Makefile || { echo "::error::update-port.sh: no GH_ACCOUNT= line in the port's Makefile to put GH_TAGNAME after"; exit 1; }
fi
rm -f Makefile.crates distinfo
fetched "make makesum (the source)" make makesum BATCH=yes
crates() {
  make cargo-crates BATCH=yes >"$tmp/crates" || { cat "$tmp/crates"; return 1; }
  grep -v '^===>' "$tmp/crates" >Makefile.crates
}
step "make cargo-crates" crates
fetched "make makesum (the crates)" make makesum BATCH=yes
# Fail at once when the tree wants a Rust the packages do not have, instead of building it.
want=$(make -V BUILD_DEPENDS BATCH=yes | tr ' ' '\n' | sed -n 's/^rust>=\([0-9.]*\):lang\/rust$/\1/p')
have=$(pkg query %v rust)
if [ -n "$want" ] && [ "$(pkg version -t "$have" "$want")" = "<" ]; then
  echo "::error::The ports tree wants rust $want, the packages have $have: start the run again once the package is built"
  exit 1
fi
# The SQL option: on by default, and off leaves the feature out (docs/systems/freebsd.md).
sql_on() { f=$(make -V CARGO_FEATURES BATCH=yes); echo "CARGO_FEATURES: '$f'"; [ "$f" = sql ]; }
sql_off() { f=$(make -V CARGO_FEATURES BATCH=yes OPTIONS_UNSET=SQL); echo "CARGO_FEATURES: '$f'"; [ -z "$f" ]; }
step "the SQL option is on by default" sql_on
step "the SQL option off builds without it" sql_off
# cargo-crates extracted the sources: start clean.
step "make clean" make clean BATCH=yes
fetched "make depends" make depends BATCH=yes # built from their own sources, fetched here
step "make stage check-plist package" make stage check-plist package BATCH=yes
step "make clean" make clean BATCH=yes
step "git add" git -C /usr/ports add sysutils/coxswain
step "portlint" portlint -AC

[ -n "$commit" ] || cp Makefile Makefile.crates distinfo "$here/sysutils/coxswain/"
git -C /usr/ports diff --staged origin/main -- sysutils/coxswain >"$out/port.diff"
echo "sysutils/coxswain $v: built and checked${commit:+ from commit $commit}; in the ports tree: $in_tree"
