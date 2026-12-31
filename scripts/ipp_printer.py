#!/usr/bin/env python3
"""A printer on this machine that speaks the Internet Printing Protocol (RFC 8010, RFC 8011),
as those of the network do that need no driver: for tests of printing (ADR-0586). It is
written apart from what WolfOS uses, and is strict. It keeps what it was given; no paper."""
from __future__ import annotations

from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import struct
import threading
import time

OPERATION, JOB, END, PRINTER = 1, 2, 3, 4
INTEGER, BOOLEAN, ENUM, RANGE = 0x21, 0x22, 0x23, 0x33
TEXT, NAME, KEYWORD, URI, CHARSET, LANGUAGE, FORMAT = 0x41, 0x42, 0x44, 0x45, 0x47, 0x48, 0x49
KINDS = ("application/pdf", "image/jpeg", "application/octet-stream")
# One, both sides; sheets.
SIDES = ("one-sided", "two-sided-long-edge", "two-sided-short-edge")
SHEETS = ("iso_a4_210x297mm", "na_letter_8.5x11in", "iso_a5_148x210mm")


def read(data: bytes) -> tuple[int, int, dict[int, dict[str, list]], bytes]:
    """What is asked, its number, the groups with their attributes, and the document."""
    major, _, code, number = struct.unpack(">BBHI", data[:8])
    if major not in (1, 2):
        raise ValueError(f"version {major}")
    groups: dict[int, dict[str, list]] = {}
    at, group, name = 8, None, None
    while (tag := data[at]) != END:
        at += 1
        if tag < 0x10:
            group, name = groups.setdefault(tag, {}), None
            continue
        size, = struct.unpack_from(">H", data, at)
        new = data[at + 2:at + 2 + size].decode("ascii")
        at += 2 + size
        size, = struct.unpack_from(">H", data, at)
        value = data[at + 2:at + 2 + size]
        if len(value) != size:
            raise ValueError("cut off")
        at += 2 + size
        if new:
            name = new
            if name in group:
                raise ValueError(f"{name} twice")
            group[name] = []
        if tag in (INTEGER, ENUM):
            value, = struct.unpack(">i", value)
        elif tag == BOOLEAN:
            value = value == b"\1"
        elif tag >= 0x40:
            value = value.decode("utf-8")
        group[name].append(value)
    return code, number, groups, data[at + 1:]


def write(status: int, number: int, groups: list[tuple[int, list[tuple[str, int, list]]]]) -> bytes:
    first = [("attributes-charset", CHARSET, ["utf-8"]), ("attributes-natural-language", LANGUAGE, ["en"])]
    out = struct.pack(">BBHI", 2, 0, status, number)
    for tag, attributes in [(OPERATION, first), *groups]:
        out += bytes([tag])
        for name, kind, values in attributes:
            for n, value in enumerate(values):
                if kind in (INTEGER, ENUM):
                    value = struct.pack(">i", value)
                elif kind == BOOLEAN:
                    value = bytes([value])
                elif kind == RANGE:
                    value = struct.pack(">ii", *value)
                else:
                    value = value.encode()
                word = name.encode() if n == 0 else b""
                out += bytes([kind]) + struct.pack(">H", len(word)) + word + struct.pack(">H", len(value)) + value
    return out + bytes([END])


@dataclass
class Job:
    number: int
    wishes: dict[str, list]
    about: dict[str, list]
    document: bytes = b""
    # It is given up instead of printed.
    broken: bool = False
    done: float = field(default_factory=lambda: time.monotonic() + 1)

    def state(self) -> int:
        return 5 if time.monotonic() < self.done else 8 if self.broken else 9


class Printer:
    """`with Printer() as printer:` it listens at `printer.port`; `printer.jobs` it was given."""

    def __init__(self, model: str = "Wolf TestJet 5"):
        self.model, self.jobs, self.wrong, self.gives_up = model, [], [], False
        printer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                try:
                    if self.path != "/ipp/print" or self.headers["Content-Type"] != "application/ipp" or not self.headers["Host"]:
                        raise ValueError(f"asked for {self.path} as {self.headers['Content-Type']}")
                    answer = printer.answer(*read(self.whole()))
                except Exception as error:
                    printer.wrong.append(repr(error))
                    self.send_error(400)
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/ipp")
                self.send_header("Content-Length", str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)

            def whole(self) -> bytes:
                if self.headers["Transfer-Encoding"] != "chunked":
                    return self.rfile.read(int(self.headers["Content-Length"]))
                parts = []
                while size := int(self.rfile.readline().strip(), 16):
                    parts.append(self.rfile.read(size))
                    if self.rfile.readline() != b"\r\n":
                        raise ValueError("a piece is longer than it says")
                if self.rfile.readline() != b"\r\n":
                    raise ValueError("the pieces do not end")
                return b"".join(parts)

            def log_message(self, *_: object) -> None:
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]

    def __enter__(self) -> Printer:
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self

    def __exit__(self, *_: object) -> None:
        self.server.shutdown()
        self.server.server_close()

    def about(self) -> list[tuple[str, int, list]]:
        return [
            ("printer-name", NAME, ["test"]),
            ("printer-make-and-model", TEXT, [self.model]),
            ("printer-state", ENUM, [3]),
            ("printer-state-reasons", KEYWORD, ["none"]),
            ("printer-is-accepting-jobs", BOOLEAN, [True]),
            ("ipp-versions-supported", KEYWORD, ["1.1", "2.0"]),
            ("operations-supported", ENUM, [2, 4, 5, 6, 8, 9, 10, 11]),
            ("document-format-supported", FORMAT, list(KINDS)),
            ("document-format-default", FORMAT, ["application/octet-stream"]),
            ("media-supported", KEYWORD, list(SHEETS)),
            ("media-default", KEYWORD, [SHEETS[0]]),
            ("media-left-margin-supported", INTEGER, [423]),
            ("sides-supported", KEYWORD, list(SIDES)),
            ("sides-default", KEYWORD, [SIDES[0]]),
            ("color-supported", BOOLEAN, [True]),
            ("print-color-mode-supported", KEYWORD, ["color", "monochrome"]),
            ("print-color-mode-default", KEYWORD, ["color"]),
            ("copies-supported", RANGE, [(1, 99)]),
            ("copies-default", INTEGER, [1]),
        ]

    def answer(self, code: int, number: int, groups: dict[int, dict[str, list]], document: bytes) -> bytes:
        first = groups[OPERATION]
        if list(first)[:3] != ["attributes-charset", "attributes-natural-language", "printer-uri"]:
            raise ValueError(f"begins with {list(first)[:3]}")
        if code == 0xb:
            return write(0, number, [(PRINTER, self.about())])
        if code == 4:
            return write(0, number, [])
        if code in (2, 5):
            job = Job(len(self.jobs) + 101, groups.get(JOB, {}), first, broken=self.gives_up)
            if code == 2:
                if first.get("document-format", [KINDS[-1]])[0] not in KINDS:
                    return write(0x40a, number, [])
                job.document = document
            else:
                job.done = float("inf")
            self.jobs.append(job)
        elif code in (6, 8, 9):
            found = [job for job in self.jobs if [job.number] == first.get("job-id")]
            if not found:
                return write(0x406, number, [])
            job, = found
            if code == 6:
                job.document += document
                job.about |= first
                if first["last-document"] == [True]:
                    job.done = time.monotonic() + 1
        elif code == 10:
            return write(0, number, [])
        else:
            return write(0x501, number, [])
        told = [("job-id", INTEGER, [job.number]), ("job-uri", URI, [f"ipp://test/{job.number}"]), ("job-state", ENUM, [job.state()]),
                ("job-state-reasons", KEYWORD, ["document-format-error" if job.state() == 8 else "none"])]
        return write(0, number, [(JOB, told)])
