#!/usr/bin/env python3
"""WolfBrowser shows pages of an HTTPS server (ADR-0538).

On the protected desktop `browse` is used with the keyboard only, as a person
would. This host's OpenSSL serves pages made here, and what it was asked for
decides, with the pixels of QEMU's screen:

- a page with its sheet and picture: their colours are on the screen;
- a link is followed and gone back from; a form goes with the address and
  another as a body, with what was typed;
- the page tries what must not happen: a script, a cookie, a picture that
  could be read on the way, a file of the disk, a server whose certificate is
  another's. Nothing of it reaches a server;
- a file is saved whole, and a bookmark kept.

It proves nothing about servers on the Internet or how their pages look.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import zlib

from https_desktop_smoke import certificates
from protected_desktop_smoke import NETWORK, UNIT_DEVICE, Desktop, nvme
from qemu_desktop_questions_smoke import key
from wolffs_image import Volume

DISK_BYTES = 8 << 20
FILE = bytes(n * 11 % 253 for n in range(100_000))
#: Colours nothing else on the desktop has.
GROUND, BOX, PICTURE = (0x13, 0x57, 0x31), (0xE1, 0x2D, 0xC4), (0x2B, 0xD9, 0xE7)
TYPED = {" ": "spc", "/": "slash", ".": "dot", "-": "minus"}


def png(width: int, height: int, colour: tuple[int, int, int]) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")
    head = width.to_bytes(4, "big") + height.to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
    rows = (b"\0" + bytes(colour) * width) * height
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


class Site:
    """A server that keeps every request: method, path, headers and body."""

    def __init__(self, root: Path, certificate: str | None):
        self.pages: dict[str, tuple[str, bytes]] = {}
        self.seen: list[tuple[str, str, dict[str, str], bytes]] = []
        site = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def answer(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                site.seen.append((self.command, self.path, {name.lower(): value for name, value in self.headers.items()}, body))
                kind, page = site.pages.get(self.path.split("?")[0], ("", b""))
                self.send_response(200 if kind else 404)
                self.send_header("Content-Type", kind or "text/plain")
                self.send_header("Content-Length", str(len(page)))
                self.send_header("Set-Cookie", "who=you; Path=/")
                self.end_headers()
                self.wfile.write(page)

            do_GET = do_POST = answer

            def log_message(self, *_):
                pass

        class Quiet(ThreadingHTTPServer):
            def handle_error(self, *_):
                """A client that does not trust this server hangs up."""

        self.server = Quiet(("127.0.0.1", 0), Handler)
        if certificate:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(root / f"{certificate}.pem", root / f"{certificate}.key")
            self.server.socket = context.wrap_socket(self.server.socket, server_side=True, do_handshake_on_connect=False)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.thread.join(timeout=20)
        self.server.server_close()

    def paths(self) -> list[str]:
        return [f"{method} {path}" for method, path, *_ in self.seen]

    def wait(self, wanted: str, begun: int, seconds: float = 40) -> bytes:
        """The body of the request `wanted` among those since `begun`."""
        end = time.monotonic() + seconds
        while True:
            for method, path, _, body in self.seen[begun:]:
                if f"{method} {path}" == wanted:
                    return body
            if time.monotonic() > end:
                raise TimeoutError(f"{wanted} did not come: {self.paths()[begun:]}")
            time.sleep(0.1)


def pages(site: Site, plain: Site, other: Site) -> None:
    html = "text/html; charset=utf-8"
    site.pages = {
        "/": (html, f"""<!DOCTYPE html><title>First page</title><link rel=stylesheet href=look.css>
<script>document.location='/script-ran'</script><noscript><p>no scripts here</noscript>
<h1>Kurtlar</h1><div class=box>&nbsp;</div><p><img src="wolf.png" width=120 height=60>
<img src="http://10.0.2.2:{plain.port}/spy.png"><img src="file:ca.pem"><iframe src="/framed"></iframe>
<p><a href="two?a=1#part">second</a>
<form action=find><input name=q><input type=hidden name=h value="ş&"></form>
<form action=post method=post><input name=t value=old><button>Go</button></form>
<p><a href="get-it">save</a> <a href="https://10.0.2.2:{other.port}/other">other</a> <a href="file:ca.pem">file</a>""".encode()),
        "/look.css": ("text/css", b"body{background:#135731;color:#fff}.box{background:#e12dc4;width:200px;height:50px}@import url(/imported.css);"),
        "/wolf.png": ("image/png", png(12, 6, PICTURE)),
        "/two": (html, "<title>Second</title><h1>İki</h1><p id=part>two".encode()),
        "/find": (html, b"<title>Found</title>found"),
        "/post": (html, b"<title>Posted</title>posted"),
        "/get-it": ("application/octet-stream", FILE),
    }


class Seen(Desktop):
    pictures: Path | None = None

    def screen(self, folder: Path, name: str) -> dict[tuple[int, int, int], int]:
        """How often each colour is on the screen."""
        path = (self.pictures or folder) / f"{name}.ppm"
        self.qmp.execute("screendump", filename=str(path))
        end = time.monotonic() + 10
        while time.monotonic() < end:
            data = path.read_bytes() if path.exists() else b""
            parts = data.split(b"\n", 3)
            if len(parts) == 4 and parts[0] == b"P6":
                width, height = map(int, parts[1].split())
                if len(parts[3]) == width * height * 3:
                    break
            time.sleep(0.1)
        else:
            raise TimeoutError("the picture of the screen did not come")
        counts: dict[tuple[int, int, int], int] = {}
        for at in range(0, len(parts[3]), 3):
            colour = tuple(parts[3][at:at + 3])
            counts[colour] = counts.get(colour, 0) + 1
        return counts

    def write(self, text: str) -> None:
        for letter in text:
            key(self, TYPED.get(letter, letter))


def browsing(desktop: Seen, root: Path, site: Site, other: Site) -> None:
    desktop.wait("WOLFOS_NET_ONLINE ")
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    begun = len(desktop.output)
    desktop.enter(f"run browse --ca ca.pem 10.0.2.2:{site.port}/ &", "WOLFOS_APP_SPAWN name=browse pid=")
    # The number may come a moment later.
    desktop.wait("\r\n", desktop.output.index(b"WOLFOS_APP_SPAWN name=browse pid=", begun))
    pid = int(desktop.text()[begun:].split("WOLFOS_APP_SPAWN name=browse pid=")[1].split()[0])
    desktop.wait(f"WOLFOS_ASK pid={pid} program=browse kind=Network name=-\r\n", begun)
    if site.seen:
        raise ValueError("a page was asked for before the person answered")
    key(desktop, "meta_l", "y")
    key(desktop, "left")
    key(desktop, "ret")
    for path in ("/", "/look.css", "/wolf.png"):
        site.wait(f"GET {path}", 0)
    time.sleep(3)
    colours = desktop.screen(root, "first")
    for name, colour, least in (("ground", GROUND, 60_000), ("box", BOX, 9_000), ("picture", PICTURE, 6_500)):
        if colours.get(colour, 0) < least:
            raise ValueError(f"the {name}'s colour is on {colours.get(colour, 0)} pixels")
    print("PASS: a page, its sheet and its picture come over HTTPS and are on the screen", flush=True)

    begun = len(site.seen)
    key(desktop, "home")
    key(desktop, "tab")
    key(desktop, "ret")
    site.wait("GET /two?a=1", begun)
    time.sleep(2)
    desktop.screen(root, "second")
    begun = len(site.seen)
    key(desktop, "alt", "left")
    site.wait("GET /wolf.png", begun)
    time.sleep(2)
    begun = len(site.seen)
    key(desktop, "home")
    key(desktop, "tab")
    key(desktop, "tab")
    desktop.write("gri kurt")
    desktop.screen(root, "form")
    key(desktop, "ret")
    site.wait("GET /find?q=gri+kurt&h=%C5%9F%26", begun)
    time.sleep(2)
    begun = len(site.seen)
    key(desktop, "alt", "left")
    site.wait("GET /wolf.png", begun)
    time.sleep(2)
    begun = len(site.seen)
    key(desktop, "home")
    for _ in range(3):
        key(desktop, "tab")
    desktop.write("er")
    key(desktop, "tab")
    key(desktop, "spc")
    body = site.wait("POST /post", begun)
    if body != b"t=older":
        raise ValueError(f"the form was sent as {body}")
    print("PASS: links, the way back and both kinds of forms work with the keyboard", flush=True)

    time.sleep(2)
    begun = len(site.seen)
    key(desktop, "alt", "left")
    site.wait("GET /wolf.png", begun)
    time.sleep(2)
    begun = len(desktop.output)
    key(desktop, "ctrl", "d")
    desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/browse/bookmarks bytes=", begun)
    key(desktop, "home")
    for _ in range(5):
        key(desktop, "tab")
    key(desktop, "ret")
    desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/browse/downloads/get-it bytes={len(FILE)}\r\n", begun)
    time.sleep(1)
    # Those that must not be followed: the page stays.
    asked = len(site.seen)
    key(desktop, "home")
    for _ in range(6):
        key(desktop, "tab")
    key(desktop, "ret")
    time.sleep(5)
    desktop.screen(root, "refused")
    if other.seen:
        raise ValueError(f"a server that did not prove its name was asked: {other.paths()}")
    if len(site.seen) != asked:
        raise ValueError(f"asked again: {site.paths()[asked:]}")
    print("PASS: a file is saved, a bookmark kept, and a server with another's certificate gets nothing", flush=True)

    key(desktop, "ctrl", "w")
    desktop.wait(f"WOLFOS_APP_EXIT name=browse pid={pid} exit=0 ")
    desktop.halt()


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-browser-") as folder:
        root = Path(folder)
        certificates(root)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.put("ca.pem", (root / "ca.pem").read_bytes())
        with Site(root, "good") as site, Site(root, None) as plain, Site(root, "other") as other:
            pages(site, plain, other)
            desktop = Seen(iso, root, [*UNIT_DEVICE, *nvme(disk), *NETWORK])
            try:
                browsing(desktop, root, site, other)
                if "WOLFOS_DESKTOP_ERROR" in desktop.text() or "WOLFOS_APP_FAULT" in desktop.text():
                    raise ValueError("the desktop or a program reported an error")
            except BaseException:
                print(desktop.text()[-6000:], site.paths(), file=sys.stderr)
                raise
            finally:
                desktop.stop()
            if plain.seen:
                raise ValueError(f"something was asked for that can be read on the way: {plain.paths()}")
            known = {"/", "/look.css", "/wolf.png", "/two", "/find", "/post", "/get-it"}
            if strange := {path.split("?")[0] for _, path, *_ in site.seen} - known:
                raise ValueError(f"nobody asked for {strange}")
            if any("cookie" in headers or "referer" in headers for _, _, headers, _ in site.seen):
                raise ValueError("a server was told more than it was asked for")
        if volume.get("data/browse/downloads/get-it") != FILE:
            raise ValueError("the saved file is not the one served")
        if volume.get("data/browse/bookmarks") != f"https://10.0.2.2:{site.port}/\tFirst page\n".encode():
            raise ValueError("the bookmark is not the page's")
        print("PASS: no script ran, no cookie went back, and nothing was asked for that can be read on the way", flush=True)


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("usage: browser_desktop_smoke.py PROTECTED_DESKTOP_ISO [FOLDER for pictures]")
        return 2
    Seen.pictures = Path(sys.argv[2]) if len(sys.argv) == 3 else None
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
