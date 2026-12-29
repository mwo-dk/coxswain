#!/usr/bin/env python3
"""Every DLL a Windows program of ours loads at its start is one a clean Windows has.

    python3 tools/windows-imports.py Coxswain_X.Y.Z_x64-setup.exe coxswain-terminal-….zip coxswain.exe

A program that imports a DLL Windows does not bring does not start: the apps of 3.1.0 to 3.3.0
imported MSVCP140.dll, which comes with Microsoft's Visual C++ Redistributable (#2060). GitHub's
Windows machines have that runtime, so starting a program there does not show it; its import
table does. This reads it, delay-loaded DLLs too, on any system: from a program, and from every
program and DLL inside an installer (.msi, NSIS's setup.exe) or a .zip, which `7z` unpacks. A DLL
that is not in ON_WINDOWS fails, and so does an archive without a program of ours in it.
"""

import pathlib
import struct
import subprocess
import sys
import tempfile

# On every Windows 10 and 11 as installed, x64 and ARM (the UCRT, api-ms-win-crt-*, too). Before a
# name goes in here, see that it is in System32 of a Windows with nothing installed on it: not the
# Visual C++ runtime (vcruntime140, msvcp140, concrt140, vcomp140), nor Media Foundation (mf*.dll),
# which the N editions lack. Nor an API set (api-ms-win-core-*) Windows 10 has only in later versions.
ON_WINDOWS = set(
    """advapi32 api-ms-win-core-synch-l1-2-0 api-ms-win-core-winrt-error-l1-1-0 bcrypt bcryptprimitives cabinet combase comctl32 comdlg32 crypt32 d3d12 dwmapi dxgi
    gdi32 imm32 iphlpapi kernel32 msi msimg32 ntdll ole32 oleaut32 propsys rstrtmgr shell32 shlwapi
    user32 userenv version windowscodecs ws2_32 wsock32""".split()
)
UCRT = "api-ms-win-crt-"


def imports(data):
    """The DLL names in a PE file's import and delay-import tables; None when it is no PE file."""
    if data[:2] != b"MZ" or len(data) < 64:
        return None
    pe = struct.unpack_from("<I", data, 60)[0]
    if data[pe : pe + 4] != b"PE\0\0":
        return None
    count, opt_size = struct.unpack_from("<2xH12xH", data, pe + 4)
    opt = pe + 24
    # The data directories follow the optional header's fixed part, longer in a 64-bit file.
    directories = opt + {0x10B: 96, 0x20B: 112}[struct.unpack_from("<H", data, opt)[0]]
    entries = struct.unpack_from("<I", data, directories - 4)[0]
    sections = [struct.unpack_from("<8x4I", data, opt + opt_size + 40 * i) for i in range(count)]

    def at(rva):
        for size, start, raw_size, raw in sections:
            if start <= rva < start + max(size, raw_size):
                return rva - start + raw
        raise ValueError(f"address {rva:#x} is in no section")

    names = set()
    # Directory 1: 20 bytes a DLL, its name's address at 12. 13 (delayed): 32 bytes, at 4.
    for directory, size, name_at in ((1, 20, 12), (13, 32, 4)):
        if directory >= entries:
            continue
        table = struct.unpack_from("<I", data, directories + 8 * directory)[0]
        if not table:
            continue
        here = at(table)
        while name := struct.unpack_from("<I", data, here + name_at)[0]:
            start = at(name)
            names.add(data[start : data.index(b"\0", start)].decode("ascii"))
            here += size
    return names


def missing(names):
    """Those of `names` that a clean Windows does not have."""
    known = lambda n: n.removesuffix(".dll") in ON_WINDOWS or n.startswith(UCRT)
    return sorted(n for n in names if not known(n.lower()))


def programs(path):
    """(name, content) of `path`, or of it and every file inside when it is an installer or a .zip."""
    yield path.name, path.read_bytes()
    if path.suffix not in (".msi", ".zip") and not path.name.endswith("-setup.exe"):
        return
    with tempfile.TemporaryDirectory() as inside:
        unpack = ["7z", "x", "-y", "-bso0", f"-o{inside}", str(path.resolve())]
        subprocess.run(unpack, check=True)
        if path.suffix == ".msi":  # 7z goes straight to its app.cab: its tables too, for the DLLs it runs itself
            subprocess.run([*unpack, "-tCompound"], check=True)
        for f in sorted(pathlib.Path(inside).rglob("*")):
            if f.is_file():
                yield f"{path.name}: {f.relative_to(inside).as_posix()}", f.read_bytes()


def main(paths):
    if not paths:
        sys.exit(__doc__)
    bad = False
    for path in map(pathlib.Path, paths):
        ours = 0
        for name, data in programs(path):
            found = imports(data)
            if found is None:
                continue
            ours += b"mwo-dk/coxswain" in data
            lacking = missing(found)
            print(f"{name}: {len(found)} DLLs" + (f", not on a clean Windows: {', '.join(lacking)}" if lacking else ", all on every Windows"))
            if lacking:
                bad = True
                print(f"::error::{name} needs {', '.join(lacking)}, which a clean Windows does not have: it would not start there")
        if not ours:
            bad = True
            print(f"::error::{path.name}: no program of ours found in it")
    sys.exit(bad)


if __name__ == "__main__":
    main(sys.argv[1:])
