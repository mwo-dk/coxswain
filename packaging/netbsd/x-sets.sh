#!/bin/sh
# The NetBSD image has no X: the base system's X sets named as arguments (xbase, xcomp: the
# libraries, headers and .pc files; xfont, xserver: Xvfb and its fonts), each checked against
# the release's SHA512, unpacked into /. Before pkgsrc's GTK and WebKitGTK, which link to them.
# Run as root in the machine (netbsd.yml, release.yml's unix-netbsd), through pkg-retry.sh.
#
#   sh packaging/netbsd/x-sets.sh xbase xcomp [xfont xserver]
set -eu
[ $# -gt 0 ] || { echo "x-sets.sh: name the sets" >&2; exit 2; }
u="https://archive.netbsd.org/pub/NetBSD-archive/NetBSD-$(uname -r)/amd64/binary/sets"
cd /var/tmp
ftp -V -o SHA512 "$u/SHA512"
for s in "$@"; do
  ftp -V -o "$s.tar.xz" "$u/$s.tar.xz"
  grep -F "($s.tar.xz)" SHA512 > "$s.sum"
  cksum -c "$s.sum"
  tar -xJpf "$s.tar.xz" -C /
  rm "$s".*
done
