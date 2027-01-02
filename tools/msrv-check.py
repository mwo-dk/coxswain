#!/usr/bin/env python3
"""Fail when a system cannot build the locked dependencies with the Rust it packages.

Pull requests do not run the BSD machines, and those take Rust from their own packages
(OpenBSD has no rustup), which can be older than what a fresh dependency needs. The update
would otherwise show up only in the nightly run or the release. Only what each system builds
is checked, so nothing is held back on the others.

    python3 tools/msrv-check.py          the locked dependencies' own `rust-version`
    python3 tools/msrv-check.py --code   our code too: both apps and their tests are type-checked
                                         for each system with its Rust, on any machine with rustup and
                                         GTK's development files (gui/dist must exist, if empty)
"""
import json
import os
import subprocess
import sys

# The Rust each system's packages give the VM workflows (pkg_add / pkgin rust). Raise a line
# when that system's packages move on; FreeBSD and illumos package the current release.
PACKAGED_RUST = {
    "x86_64-unknown-openbsd": "1.94",  # OpenBSD 7.9
    "x86_64-unknown-netbsd": "1.96",   # NetBSD 10.1
}


def version(v):
    parts = [int(p) for p in v.split(".")[:3]]
    return tuple(parts + [0] * (3 - len(parts)))


def too_new(target, rust):
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        check=True, capture_output=True, text=True).stdout)
    built = {n["id"] for n in meta["resolve"]["nodes"]}
    return sorted(
        f'{p["name"]} {p["version"]} needs Rust {p["rust_version"]}'
        for p in meta["packages"]
        if p["id"] in built and p.get("rust_version") and version(p["rust_version"]) > version(rust))


# What the systems' workflows build (openbsd.yml, netbsd.yml): the tests, then with SQL and
# plugins. Last the apps as shipped, without the tests, whose features (`test-home`) leave code out.
APPS = ["-p", "coxswain-core", "-p", "coxswain", "-p", "coxswain-gui"]
FEATURES = ["-F", "coxswain/sql,coxswain-gui/sql,coxswain/plugins,coxswain-gui/plugins"]
BUILDS = [["--all-targets"], ["--all-targets", *FEATURES], FEATURES]

# Stands in for the system's C compiler and `ar`, whose headers are not here. A type check links
# nothing, but rustc wants each static library to exist: an empty one.
NO_C = """#!/bin/sh
for a; do case $a in *.a) printf '!<arch>\\n' > "$a" ;; esac; done
"""


def code(target, rust, no_c):
    """Whether our code type-checks for the system with its Rust.

    For the system itself, not this machine: that covers its own `cfg` code, and leaves out
    dependencies only other systems build, which may need a newer Rust. OpenBSD has no compiled
    standard library in rustup, so it is checked from source (`-Zbuild-std`); RUSTC_BOOTSTRAP
    allows that flag, and a language feature that is not stable in this Rust still fails.
    """
    subprocess.run(["rustup", "toolchain", "install", rust, "--profile", "minimal",
                    "--component", "rust-src", "--no-self-update"], check=True)
    name = target.replace("-", "_")
    env = dict(os.environ, RUSTC_BOOTSTRAP="1", PKG_CONFIG_ALLOW_CROSS="1",
               **{f"{tool}_{name}": no_c for tool in ("CC", "CXX", "AR")})
    return all([subprocess.run(
        ["cargo", f"+{rust}", "check", *APPS, "--locked", "--target", target, "-Zbuild-std",
         *build], env=env).returncode == 0 for build in BUILDS])


def check_code():
    # The same path every time: cargo builds C dependencies again when it changes.
    no_c = os.path.abspath("target/no-c")
    os.makedirs("target", exist_ok=True)
    with open(no_c, "w") as f:
        f.write(NO_C)
    os.chmod(no_c, 0o755)
    bad = [f"{target} (Rust {rust})" for target, rust in PACKAGED_RUST.items()
           if not code(target, rust, no_c)]
    if bad:
        print(f"Our code does not build for {', '.join(bad)}: the errors are above. Write it"
              " without what is newer than that Rust.")
    return 1 if bad else 0


def main():
    if sys.argv[1:] == ["--code"]:
        return check_code()
    if sys.argv[1:]:
        sys.exit("usage: msrv-check.py [--code]")
    failed = False
    for target, rust in PACKAGED_RUST.items():
        bad = too_new(target, rust)
        if bad:
            failed = True
            print(f"{target} packages Rust {rust}, which cannot build:")
            print("\n".join(f"  {b}" for b in bad))
        else:
            print(f"{target}: every dependency builds with Rust {rust}.")
    if failed:
        print("Keep the older version (cargo update <name> --precise <version>) until that system"
              " packages a newer Rust, then raise its line in tools/msrv-check.py.")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
