// Read first by every C++ file of the FreeBSD release build (release.yml's `freebsd` job): 14.5's
// headers (libc++ 21) then call nothing newer than libc++ 19, the oldest a supported FreeBSD has (15.1).
#include <__config>
#undef _LIBCPP_INTRODUCED_IN_LLVM_20
#undef _LIBCPP_INTRODUCED_IN_LLVM_21
#define _LIBCPP_INTRODUCED_IN_LLVM_20 0
#define _LIBCPP_INTRODUCED_IN_LLVM_21 0
