"""Checks a Mac program built on Linux, since Linux can't run it (used by build-macos.sh):
    python3 tools/macho-check.py mac/dubplate

For each part of a universal program (Intel, Apple silicon) it prints the oldest macOS it runs on
and the libraries it loads, and recomputes its code signature. It fails when the Apple silicon part
has no valid signature (macOS won't run it then), a library isn't one that comes with macOS, a part
is missing, or a part needs a newer macOS than MIN_MACOS.
"""
import hashlib
import struct
import sys

MIN_MACOS = (11, 0)
CPU = {0x01000007: "x86_64", 0x0100000C: "arm64"}
problems = []


def ver(v):
    return (v >> 16, (v >> 8) & 0xFF)


def check_signature(b, dataoff, datasize):
    """'' when the signature's page hashes match the program, else what's wrong."""
    blob = b[dataoff:dataoff + datasize]
    magic, _length, count = struct.unpack_from(">III", blob, 0)
    if magic != 0xFADE0CC0:
        return "not a signature"
    for i in range(count):
        kind, at = struct.unpack_from(">II", blob, 12 + 8 * i)
        if kind != 0:   # 0 = the code directory
            continue
        (cmagic, _l, _v, _flags, hash_off, _ident, _special, pages, limit, hsize, htype, _p,
         page_log) = struct.unpack_from(">IIIIIIIIIBBBB", blob, at)
        if cmagic != 0xFADE0C02 or htype not in (1, 2):
            return "unknown code directory"
        page = 1 << page_log
        for p in range(pages):
            want = blob[at + hash_off + p * hsize: at + hash_off + (p + 1) * hsize]
            got = hashlib.new("sha1" if htype == 1 else "sha256",
                              b[p * page: min((p + 1) * page, limit)]).digest()[:hsize]
            if want != got:
                return f"page {p} doesn't match its hash"
        return ""
    return "no code directory"


def check_part(b, arch):
    magic, _cpu, _sub, _type, ncmds = struct.unpack_from("<IiiII", b, 0)
    if magic != 0xFEEDFACF:
        problems.append(f"{arch}: not a 64-bit Mac program")
        return
    at, libs, minos, sig = 32, [], None, None
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", b, at)
        if cmd in (0xC, 0x80000018, 0x8000001F):                 # libraries it loads
            name_at = struct.unpack_from("<I", b, at + 8)[0]
            libs.append(b[at + name_at: at + size].split(b"\0")[0].decode())
        elif cmd == 0x32:                                         # build version
            minos = ver(struct.unpack_from("<I", b, at + 12)[0])
        elif cmd == 0x24:                                         # older form of the same
            minos = ver(struct.unpack_from("<I", b, at + 8)[0])
        elif cmd == 0x1D:                                         # code signature
            sig = struct.unpack_from("<II", b, at + 8)
        at += size
    why = check_signature(b, *sig) if sig else "none"
    print(f"{arch}: runs on macOS {'%d.%d' % minos if minos else '?'} and newer; "
          f"signature {'OK (ad-hoc)' if not why else why}")
    for lib in libs:
        print(f"    loads {lib}")
        if not lib.startswith(("/usr/lib/", "/System/Library/")):
            problems.append(f"{arch}: loads {lib}, which doesn't come with macOS")
    if not minos or minos > MIN_MACOS:
        problems.append(f"{arch}: needs macOS {minos}, more than {MIN_MACOS}")
    if arch == "arm64" and why:
        problems.append(f"arm64: signature {why}: Apple silicon Macs won't run it")


data = open(sys.argv[1], "rb").read()
if struct.unpack_from(">I", data, 0)[0] == 0xCAFEBABE:        # universal: several parts
    seen = []
    for i in range(struct.unpack_from(">I", data, 4)[0]):
        cpu, _sub, off, size, _align = struct.unpack_from(">iiIII", data, 8 + 20 * i)
        seen.append(CPU.get(cpu, hex(cpu)))
        check_part(data[off:off + size], seen[-1])
    for arch in CPU.values():
        if arch not in seen:
            problems.append(f"no {arch} part")
else:
    problems.append("not a universal program")
    check_part(data, "thin")
for p in problems:
    print("PROBLEM:", p)
print("Mac program check passed" if not problems else "Mac program check FAILED")
sys.exit(1 if problems else 0)
