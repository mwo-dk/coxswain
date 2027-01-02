# Sourced by the CI jobs that compile in a FreeBSD VM, as root, before anything is built.
#
# FreeBSD kills the largest process, rustc, not only when memory runs out but also when the disk is
# too slow: when a page was waited for 3 times 10 seconds, or 12 turns in a row freed none, as files
# just written still wait for the disk. The likely reason why rustc was killed in a VM with 12 GB,
# where it ran alone and needs at most 5 GB (measured). Now it waits for the disk.
sysctl vm.pfault_oom_attempts=-1 vm.pageout_oom_seq=120
# A failed job says what the kernel killed, and why.
killed() {
  rc=$?
  [ "$rc" = 0 ] && return
  echo "== exit status $rc; killed by the kernel:"
  dmesg | grep "was killed" || echo none
  swapinfo -h
}
trap killed EXIT
