#!/bin/sh
# pkgin for a CI virtual machine, from NetBSD's own hosts over https: pkgin does not verify what it
# installs. The VM action's start-up hook writes a PKG_PATH with third parties' mirrors, some over
# http; it is replaced here, for this and every later pkg_add. pkgin's own repositories.conf is set
# to the same host before the first install. POSIX sh; run as root in the VM.
#
#   get-pkgin.sh [set]   the package set, such as 10.0_2026Q3 (default: the release's newest)
set -u
conf=${PKG_CONF:-/etc/pkg_install.conf}
repos=${PKG_REPOS:-/usr/pkg/etc/pkgin/repositories.conf}
for host in cdn.NetBSD.org ftp.NetBSD.org cdn.NetBSD.org ftp.NetBSD.org; do
  PKG_PATH=https://$host/pub/pkgsrc/packages/NetBSD/$(uname -p)/${1:-$(uname -r)}/All
  export PKG_PATH
  echo "PKG_PATH=$PKG_PATH" > "$conf"
  # Its status is not the test: pkgin may be there already.
  ${PKG_ADD:-/usr/sbin/pkg_add} pkgin
  if [ -f "$repos" ]; then
    sed -e "s#[a-z]*://[^/]*/pub/pkgsrc/#https://$host/pub/pkgsrc/#" -e "s#/[^/]*/All#/${1:-$(uname -r)}/All#" "$repos" > "$repos.new" && mv "$repos.new" "$repos"
    if grep -v -e '^#' -e '^[[:space:]]*$' -e "^https://$host/pub/pkgsrc/" "$repos"; then
      echo "::error::$repos names a repository that is not on NetBSD's hosts"
      exit 1
    fi
    exit 0
  fi
  echo "::warning::no pkgin from $host: trying again in ${PKG_WAIT:-30}s"
  sleep "${PKG_WAIT:-30}"
done
echo "::error::Could not install pkgin from NetBSD's hosts"
exit 1
