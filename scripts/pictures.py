"""PNG pictures of eight bits and three colours a pixel, for the smokes that
look at pictures (ADR-0456). A picture is (width, height, RGB bytes)."""
from __future__ import annotations

import struct
import zlib

SIGNATURE = b"\x89PNG\r\n\x1a\n"


def write_png(width: int, height: int, data: bytes) -> bytes:
    def chunk(name: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))

    if len(data) != width * height * 3:
        raise ValueError("not a picture of this size")
    rows = b"".join(b"\0" + data[y * width * 3:(y + 1) * width * 3] for y in range(height))
    head = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return SIGNATURE + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def read_png(file: bytes) -> tuple[int, int, bytes]:
    if not file.startswith(SIGNATURE):
        raise ValueError("not a PNG file")
    at, head, packed, ended = len(SIGNATURE), None, b"", False
    while at < len(file) and not ended:
        length, name = struct.unpack_from(">I4s", file, at)
        body = file[at + 8:at + 8 + length]
        if file[at + 8 + length:at + 12 + length] != struct.pack(">I", zlib.crc32(name + body)):
            raise ValueError(f"a wrong checksum in {name!r}")
        at += 12 + length
        head = struct.unpack(">IIBBBBB", body) if name == b"IHDR" else head
        packed += body if name == b"IDAT" else b""
        ended = name == b"IEND"
    if not ended or at != len(file) or head is None or head[2:] != (8, 2, 0, 0, 0):
        raise ValueError("cut short, or of another kind")
    width, height = head[:2]
    rows, pitch = zlib.decompress(packed), width * 3
    if len(rows) != (pitch + 1) * height:
        raise ValueError("rows are missing")
    out, above = bytearray(), bytes(pitch)
    for y in range(height):
        kind, line = rows[y * (pitch + 1)], bytearray(rows[y * (pitch + 1) + 1:(y + 1) * (pitch + 1)])
        if kind == 2:
            # Most rows of a desktop are the row above again.
            line = above if not any(line) else bytearray((a + b) & 255 for a, b in zip(line, above))
        elif kind != 0:
            for x in range(pitch):
                a, b, c = (line[x - 3], above[x], above[x - 3]) if x >= 3 else (0, above[x], 0)
                near = min((a, b, c), key=lambda v: abs(a + b - c - v))
                line[x] = (line[x] + {1: a, 3: (a + b) // 2, 4: near}[kind]) & 255
        out += line
        above = bytes(line)
    return width, height, bytes(out)
