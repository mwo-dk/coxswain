# shellcheck shell=sh
# Sourced (`. packaging/bsd-data-limit.sh`) before a big link in a NetBSD or OpenBSD virtual
# machine: a process may use only part of the memory by default (its login class), and LLVM ran
# out in the 22 Nov rehearsal, then at the 4 GB hard limit on 24 Nov, and ld linking the SQL
# programs was killed (#1563). The builds run as root, which may raise the hard limit too.
# Sourced, not run: a limit set in a child shell would end with it.
ulimit -H -d unlimited 2>/dev/null || true
ulimit -d "$(ulimit -H -d)" 2>/dev/null || true
echo "data limit: $(ulimit -d) (hard $(ulimit -H -d))"
