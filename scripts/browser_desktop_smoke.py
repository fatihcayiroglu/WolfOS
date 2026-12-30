#!/usr/bin/env python3
"""WolfBrowser shows pages of HTTPS servers (ADR-0538, ADR-0552).

On the protected desktop `browse` is used with the keyboard only, as a person
would. This host's OpenSSL serves pages made here, and what it was asked for
decides, with the pixels of QEMU's screen:

- a page with its sheet and picture: their colours are on the screen;
- a link is followed to a page whose sheet would take the whole stack or
  forever, and gone back from; a form goes with the address and
  another as a body, with what was typed;
- the page tries what must not happen: a script, a picture that
  could be read on the way, a file of the disk, a server whose certificate is
  another's. Nothing of it reaches a server;
- a file is saved whole, and a bookmark kept;
- a cookie goes back to its own site, a page of another site has it neither for
  its pictures nor, if it is strict, for its links, and all can be forgotten;
- tabs open, wait until they are looked at, keep their page and come back.

It proves nothing about servers on the Internet or how their pages look.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import socket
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
TYPED = {" ": "spc", "/": "slash", ".": "dot", "-": "minus", ":": "shift semicolon"}


def png(width: int, height: int, colour: tuple[int, int, int]) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")
    head = width.to_bytes(4, "big") + height.to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
    rows = (b"\0" + bytes(colour) * width) * height
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


class Site:
    """A server that keeps every request: method, path, headers and body."""

    def __init__(self, root: Path, certificate: str | None, host: str = "127.0.0.1"):
        self.cookies: dict[str, list[str]] = {}
        self.headers: dict[str, list[tuple[str, str]]] = {}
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
                for cookie in ["who=you; Path=/", *site.cookies.get(self.path, [])]:
                    self.send_header("Set-Cookie", cookie)
                for name, value in site.headers.get(self.path, []):
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(page)

            do_GET = do_POST = do_PUT = do_OPTIONS = answer

            def log_message(self, *_):
                pass

        class Quiet(ThreadingHTTPServer):
            def handle_error(self, *_):
                """A client that does not trust this server hangs up."""

        self.server = Quiet((host, 0), Handler)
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


    def cookie(self, wanted: str, begun: int) -> str | None:
        """What came with the first `wanted` since `begun`."""
        self.wait(wanted, begun)
        return next(headers.get("cookie") for method, path, headers, _ in self.seen[begun:] if f"{method} {path}" == wanted)


def own_address() -> str:
    """This machine's address in its network: another host to the guest."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as one:
        # Nothing is sent.
        one.connect(("192.0.2.1", 9))
        address = one.getsockname()[0]
    if address.startswith("127."):
        raise ValueError("this machine has no address but its own")
    return address


def pages(site: Site, plain: Site, other: Site, others: str, elsewhere: Site) -> None:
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
        # Sums that once took the whole stack, and variables of nothing that took forever.
        "/two": (html, f"""<title>Second</title><style>b{{width:calc({"1*" * 1000}1px);height:{"calc(" * 1000}1px{")" * 1000};
--v0:;{"".join(f"--v{n}:{f'var(--v{n - 1})' * 200};" for n in range(1, 6))}color:var(--v5) red}}</style><h1>İki</h1><p id=part><b>two</b>
<a href="https://{others}:{elsewhere.port}/else">else</a>""".encode()),
        "/find": (html, b"<title>Found</title>found"),
        "/post": (html, b"<title>Posted</title>posted"),
        "/get-it": ("application/octet-stream", FILE),
        "/back": (html, b"<title>Back</title>back"),
        "/third.png": ("image/png", png(12, 6, PICTURE)),
    }
    site.cookies = {"/two": ["strict=1; SameSite=Strict; Secure"]}
    elsewhere.pages = {
        "/else": (html, f"""<title>Elsewhere</title><img src="https://10.0.2.2:{site.port}/third.png">
<a href="https://10.0.2.2:{site.port}/back">back</a> <a href="/new" target=_blank>new</a>""".encode()),
        "/new": (html, b"<title>New</title>new"),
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

    def go(self, x: int, y: int) -> None:
        """The pointer to a place, from the corner: relative motion has no other."""
        for step in [(-100, -100)] * 14 + [(x // 10, y // 10)] * 10 + [(x % 10, y % 10)]:
            self.qmp.execute("input-send-event", events=[
                {"type": "rel", "data": {"axis": axis, "value": value}} for axis, value in zip("xy", step)])
            time.sleep(0.02)
        time.sleep(0.3)

    def button(self, *downs: bool) -> None:
        for down in downs:
            self.qmp.execute("input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
            time.sleep(0.08)

    def write(self, text: str) -> None:
        for letter in text:
            key(self, *TYPED.get(letter, letter).split())


def browsing(desktop: Seen, root: Path, site: Site, other: Site, elsewhere: Site) -> None:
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
    # Words of the page and its address into a field (ADR-0553): the heading's by
    # pressing on it twice, then a part of it with the mouse.
    def field(asked: str, *how: str) -> None:
        begun = len(site.seen)
        key(desktop, "home")
        key(desktop, "tab")
        key(desktop, "tab")
        for keys in how:
            key(desktop, *keys.split())
        key(desktop, "ret")
        site.wait(f"GET /find?q={asked}&h=%C5%9F%26", begun)
        time.sleep(2)
        begun = len(site.seen)
        key(desktop, "alt", "left")
        site.wait("GET /wolf.png", begun)
        time.sleep(2)

    desktop.go(120, 228)
    desktop.button(True, False, True, False)
    time.sleep(1)
    desktop.screen(root, "chosen")
    key(desktop, "ctrl", "c")
    field("Kurtlar", "ctrl v")
    # What is chosen and not copied changes nothing on the clipboard.
    desktop.go(70, 228)
    desktop.button(True)
    desktop.go(136, 228)
    desktop.button(False)
    field("Kurtlar+Kurtlar", "ctrl v", "spc", "ctrl v")
    desktop.go(70, 228)
    desktop.button(True)
    desktop.go(136, 228)
    desktop.button(False)
    key(desktop, "shift", "left")
    key(desktop, "ctrl", "insert")
    field("Ku", "shift insert")
    key(desktop, "ctrl", "l")
    key(desktop, "ctrl", "c")
    key(desktop, "esc")
    field(f"https%3A%2F%2F10.0.2.2%3A{site.port}%2F", "ctrl v")
    print("PASS: words of a page and its address are copied and pasted with the mouse and the keys", flush=True)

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

    def cookie(server: Site, wanted: str, begun: int, want: str | None) -> None:
        got = server.cookie(wanted, begun)
        if got != want:
            raise ValueError(f"{wanted} came with the cookies {got}, not {want}")
        time.sleep(2)

    def link(number: int, *how: str) -> None:
        key(desktop, "home")
        for _ in range(number):
            key(desktop, "tab")
        key(desktop, *how, "ret")

    # A tab of its own for an address that is written.
    begun = len(site.seen)
    key(desktop, "ctrl", "t")
    time.sleep(1)
    desktop.write(f"10.0.2.2:{site.port}/two")
    key(desktop, "ret")
    cookie(site, "GET /two", begun, "who=you")
    begun = len(site.seen)
    link(1)
    cookie(elsewhere, "GET /else", 0, None)
    cookie(site, "GET /third.png", begun, None)
    # Behind: it is not asked for before it is looked at.
    link(1, "ctrl")
    time.sleep(3)
    if any(path == "/back" for _, path, *_ in site.seen):
        raise ValueError("a tab behind was asked for")
    desktop.screen(root, "behind")
    key(desktop, "ctrl", "tab")
    cookie(site, "GET /back", begun, "who=you")
    print("PASS: a cookie goes back to its site, and what another site's page leads to has less of them", flush=True)

    key(desktop, "ctrl", "shift", "tab")
    link(2)
    cookie(elsewhere, "GET /new", 0, "who=you")
    desktop.screen(root, "tabs")
    asked = len(site.seen), len(elsewhere.seen)
    key(desktop, "ctrl", "w")
    key(desktop, "ctrl", "2")
    time.sleep(3)
    if (len(site.seen), len(elsewhere.seen)) != asked:
        raise ValueError("a page that was only behind was asked for again")
    key(desktop, "ctrl", "shift", "t")
    cookie(elsewhere, "GET /new", asked[1], "who=you")
    begun = len(elsewhere.seen)
    key(desktop, "ctrl", "shift", "delete")
    key(desktop, "f5")
    cookie(elsewhere, "GET /new", begun, None)
    print("PASS: tabs open, keep their pages and come back, and the cookies are forgotten when the person says so", flush=True)

    # The first, /else, /back and /new: the last closes the window.
    for _ in range(4):
        if f"WOLFOS_APP_EXIT name=browse pid={pid} " in desktop.text():
            raise ValueError("the window closed before its last tab")
        key(desktop, "ctrl", "w")
        time.sleep(1)
    desktop.wait(f"WOLFOS_APP_EXIT name=browse pid={pid} exit=0 ")
    desktop.halt()


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-browser-") as folder:
        root = Path(folder)
        here = own_address()
        certificates(root, here)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        volume.put("ca.pem", (root / "ca.pem").read_bytes())
        with Site(root, "good") as site, Site(root, None) as plain, Site(root, "other") as other, Site(root, "else", here) as elsewhere:
            pages(site, plain, other, here, elsewhere)
            desktop = Seen(iso, root, [*UNIT_DEVICE, *nvme(disk), *NETWORK])
            try:
                browsing(desktop, root, site, other, elsewhere)
                if "WOLFOS_DESKTOP_ERROR" in desktop.text() or "WOLFOS_APP_FAULT" in desktop.text():
                    raise ValueError("the desktop or a program reported an error")
            except BaseException:
                print(desktop.text()[-6000:], site.paths(), file=sys.stderr)
                raise
            finally:
                desktop.stop()
            if plain.seen:
                raise ValueError(f"something was asked for that can be read on the way: {plain.paths()}")
            known = {"/", "/look.css", "/wolf.png", "/two", "/find", "/post", "/get-it", "/back", "/third.png"}
            if strange := {path.split("?")[0] for _, path, *_ in site.seen} - known:
                raise ValueError(f"nobody asked for {strange}")
            if any("referer" in headers for server in (site, elsewhere) for _, _, headers, _ in server.seen):
                raise ValueError("a server was told more than it was asked for")
            # Whatever the site asked for itself has its cookie from the first answer on.
            first, *rest = [(path, headers.get("cookie")) for _, path, headers, _ in site.seen if path not in ("/third.png", "/back")]
            if first != ("/", None) or any(not told or told.split("; ")[0] != "who=you" for _, told in rest):
                raise ValueError(f"the site's cookies: {first} {rest}")
        if volume.get("data/browse/downloads/get-it") != FILE:
            raise ValueError("the saved file is not the one served")
        if volume.get("data/browse/bookmarks") != f"https://10.0.2.2:{site.port}/\tFirst page\n".encode():
            raise ValueError("the bookmark is not the page's")
        print("PASS: no script ran, and nothing was asked for that can be read on the way", flush=True)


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
