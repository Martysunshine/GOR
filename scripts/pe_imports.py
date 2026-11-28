"""List the DLLs a Windows PE file imports (regular and delay-load). No dependencies.

    python -I scripts/pe_imports.py FILE.exe [FILE2.dll ...] [--json]

Exit code 0 on success, 1 if a file is not a readable PE.
"""
import json
import struct
import sys


def rva_to_off(sections, rva):
    for va, vsize, raw_off, raw_size in sections:
        if va <= rva < va + max(vsize, raw_size):
            return rva - va + raw_off
    raise ValueError("RVA 0x%x not in any section" % rva)


def cstr(data, off):
    end = data.index(b"\0", off)
    return data[off:end].decode("ascii", "replace")


def imports(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:2] != b"MZ":
        raise ValueError("not a PE file (no MZ)")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("not a PE file (no PE signature)")
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    dd = opt + (112 if magic == 0x20B else 96)  # data directories
    sec = opt + opt_size
    sections = []
    for i in range(nsec):
        o = sec + 40 * i
        vsize, va, raw_size, raw_off = struct.unpack_from("<IIII", data, o + 8)
        sections.append((va, vsize, raw_off, raw_size))

    def directory(idx):
        rva, size = struct.unpack_from("<II", data, dd + 8 * idx)
        return rva, size

    regular, delay = [], []
    rva, _ = directory(1)
    if rva:
        off = rva_to_off(sections, rva)
        while True:
            name_rva = struct.unpack_from("<I", data, off + 12)[0]
            if name_rva == 0:
                break
            regular.append(cstr(data, rva_to_off(sections, name_rva)))
            off += 20
    rva, _ = directory(13)
    if rva:
        off = rva_to_off(sections, rva)
        while True:
            attrs, name_rva = struct.unpack_from("<II", data, off)
            if name_rva == 0:
                break
            # attrs bit 0 set: RVAs; clear: virtual addresses (old). Only RVAs are produced today.
            delay.append(cstr(data, rva_to_off(sections, name_rva)))
            off += 32
    return {"file": path, "imports": sorted(set(regular), key=str.lower), "delay_imports": sorted(set(delay), key=str.lower)}


def main(argv):
    as_json = "--json" in argv
    files = [a for a in argv if not a.startswith("--")]
    if not files:
        print(__doc__)
        return 1
    out, rc = [], 0
    for p in files:
        try:
            out.append(imports(p))
        except Exception as e:  # noqa: BLE001
            print("error: %s: %s" % (p, e), file=sys.stderr)
            rc = 1
    if as_json:
        print(json.dumps(out, indent=1))
    else:
        for r in out:
            print(r["file"])
            for d in r["imports"]:
                print("  " + d)
            for d in r["delay_imports"]:
                print("  " + d + "  (delay-load)")
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
