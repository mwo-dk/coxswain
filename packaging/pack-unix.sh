#!/bin/sh
# Pack Coxswain for FreeBSD, NetBSD, OpenBSD or illumos as a release does: the terminal app (the
# program, its manual page, the licence and notes, and the system's service file) in
# coxswain-terminal-<tag>-<target>.tar.gz, and when BIN-DIR has coxswain-gui the desktop app
# (the program, its desktop file and icon, the licence and notes) in
# coxswain-desktop-<tag>-<target>.tar.gz, each with its .sha256. The one place that says what
# those archives hold: used by release.yml's freebsd and unix-* jobs, and by the systems' CI,
# which installs the archive with install/install-unix.sh.
#
#   sh packaging/pack-unix.sh TAG TARGET BIN-DIR OUT-DIR [SERVICE-FILE]
set -eu
tag=$1 target=$2 bin=$3 out=$4 service=${5:-}
# <name>: <name>.tar.gz and its .sha256 in OUT-DIR, from the folder OUT-DIR/<name>.
pack() {
  (cd "$out" && tar czf "$1.tar.gz" "$1" && rm -rf "$1" && sha256sum "$1.tar.gz" > "$1.tar.gz.sha256")
}
# The licence and notes every archive carries (the notes when they are here: a release has them).
notes() {
  cp LICENSE README.md "$1/"
  if [ -f THIRD-PARTY-NOTICES.md ]; then cp THIRD-PARTY-NOTICES.md "$1/"; fi
}

name="coxswain-terminal-$tag-$target"
mkdir -p "$out/$name"
cp "$bin/coxswain" crates/coxswain/coxswain.1 "$out/$name/"
ln -sf coxswain "$out/$name/cox"
notes "$out/$name"
if [ -n "$service" ]; then cp "$service" "$out/$name/"; fi
pack "$name"

if [ -f "$bin/coxswain-gui" ]; then
  desk="coxswain-desktop-$tag-$target"
  mkdir -p "$out/$desk"
  cp "$bin/coxswain-gui" packaging/freebsd/coxswain.desktop "$out/$desk/"
  cp gui/src-tauri/icons/128x128.png "$out/$desk/coxswain.png"
  notes "$out/$desk"
  pack "$desk"
fi
ls -l "$out"
