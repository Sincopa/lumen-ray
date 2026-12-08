"""Write the bundled geosite.dat: the upstream release without the categories
Lumen never stores (see OVERSIZED in src-tauri/src/xray/geo_compact.rs).

    python -I src-tauri/build/strip-geosite.py <upstream geosite.dat> <output>

Every other category keeps its bytes, exactly as geo_compact::strip_oversized
writes it after an update.
"""
import sys

OVERSIZED = {b"RU-BLOCKED-ALL", b"ANTIFILTER-DOWNLOAD"}


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, at


def length_delimited(data, at):
    """Field number, payload and the end of the field starting at `at`."""
    key, at = varint(data, at)
    if key & 7 != 2:
        raise ValueError("unexpected wire type")
    length, at = varint(data, at)
    return key >> 3, data[at : at + length], at + length


def code(entry):
    at = 0
    while at < len(entry):
        key, at = varint(entry, at)
        kind = key & 7
        if kind == 0:
            _, at = varint(entry, at)
            continue
        if kind != 2:
            raise ValueError("unexpected wire type")
        length, at = varint(entry, at)
        if key >> 3 == 1:
            return bytes(entry[at : at + length])
        at += length
    raise ValueError("category without a code")


def main(source, target):
    data = open(source, "rb").read()
    out = bytearray()
    at = 0
    while at < len(data):
        start = at
        number, entry, at = length_delimited(data, at)
        if number != 1:
            raise ValueError("unexpected top-level field")
        if code(entry).upper() not in OVERSIZED:
            out += data[start:at]
    open(target, "wb").write(out)
    print(f"{len(data)} -> {len(out)} bytes")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
