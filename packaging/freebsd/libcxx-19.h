// Read first by every C++ file of the FreeBSD release build (release.yml's `freebsd` job): 14.5's
// headers (libc++ 21) then use nothing newer than libc++ 19, the oldest a supported FreeBSD has
// (15.1): an inline version where there is one, else the compiler stops. A 14.x with a newer
// libc++ needs its versions added here; the `freebsd-start` job fails until then.
#include <__config>
#undef _LIBCPP_INTRODUCED_IN_LLVM_20
#undef _LIBCPP_INTRODUCED_IN_LLVM_20_ATTRIBUTE
#undef _LIBCPP_INTRODUCED_IN_LLVM_21
#undef _LIBCPP_INTRODUCED_IN_LLVM_21_ATTRIBUTE
#define _LIBCPP_INTRODUCED_IN_LLVM_20 0
#define _LIBCPP_INTRODUCED_IN_LLVM_20_ATTRIBUTE __attribute__((unavailable))
#define _LIBCPP_INTRODUCED_IN_LLVM_21 0
#define _LIBCPP_INTRODUCED_IN_LLVM_21_ATTRIBUTE __attribute__((unavailable))
