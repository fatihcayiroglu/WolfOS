#!/usr/bin/env python3
"""The store on the real desktop (ADR-0537).

A publisher made for this run signs packages and a catalog on this host, whose
OpenSSL serves them by HTTPS behind QEMU's 82574L; both the network and the
disk are inside the sealed VT-d proof. The person trusts the publisher and
opens `store`:

- a package is got, asked about and installed, upgraded from a newer catalog,
  and removed; one that the person refuses is not installed;
- a package that is not the one offered, a catalog older than one seen before
  and one that somebody else signed lead to no question at all.

What the host's server was asked for, the kernel's reports and the disk's image
decide. This proves nothing about physical devices or any real publisher."""
from __future__ import annotations

from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time

from https_desktop_smoke import certificates
from protected_desktop_smoke import NETWORK, UNIT_DEVICE, Desktop, nvme
from qemu_desktop_questions_smoke import key
from wolffs_image import Volume
import wolfos_sign
import wolfpkg

DISK_BYTES = 8 << 20
#: A program is anything with this beginning: none is started here.
PROGRAM = b"\x7fELF" + bytes(n * 7 % 251 for n in range(200_000))


class Shop:
    """The publisher's folder, served by HTTPS; `asked` has every path."""

    def __init__(self, root: Path):
        self.root, self.folder, self.asked = root, root / "served", []
        (self.folder / "shop").mkdir(parents=True)
        shop = self

        class Handler(SimpleHTTPRequestHandler):
            def do_GET(self):
                shop.asked.append(self.path)
                super().do_GET()

            def log_message(self, *_):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=str(self.folder)))
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(root / "good.pem", root / "good.key")
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.server.shutdown()
        self.thread.join(timeout=20)
        self.server.server_close()

    def offers(self, private: Path, serial: int, packages: dict[tuple[str, str], bytes]) -> None:
        """Serve these and a catalog of them."""
        folder = self.root / f"new{serial}"
        folder.mkdir()
        for (name, version), program in packages.items():
            (folder / f"{name}-{version}.wpkg").write_bytes(wolfpkg.pack(program, name, version, ["network"], private))
            (folder / f"{name}.txt").write_text(f"The program {name}\n{name} programı\n", encoding="utf-8")
        (folder / "catalog").write_bytes(wolfpkg.catalog(folder, serial, private))
        self.serve(folder)

    def serve(self, folder: Path) -> None:
        for file in folder.iterdir():
            shutil.copy(file, self.folder / "shop" / file.name)

    def wait(self, path: str, begun: int, seconds: float = 40) -> None:
        end = time.monotonic() + seconds
        while path not in self.asked[begun:]:
            if time.monotonic() > end:
                raise TimeoutError(f"{path} was not asked for: {self.asked[begun:]}")
            time.sleep(0.1)


def answer(desktop, yes: bool) -> None:
    key(desktop, "meta_l", "y")
    if yes:
        key(desktop, "left")
    key(desktop, "ret")


def shopping(desktop, shop: Shop, keys: dict[str, Path]) -> None:
    def since(marker: str, begun: int) -> None:
        desktop.wait(marker, begun)

    def again() -> None:
        """Look again; the button of the first offer has the keyboard then."""
        begun, asked = len(desktop.output), len(shop.asked)
        key(desktop, "r")
        shop.wait("/shop/catalog", asked)
        since(f"WOLFOS_APP_SAVED pid={pid} path=data/store/seen bytes=", begun)
        time.sleep(1)

    def get(name: str, version: str, yes: bool) -> int:
        begun, asked = len(desktop.output), len(shop.asked)
        key(desktop, "ret")
        shop.wait(f"/shop/{name}-{version}.wpkg", asked)
        since(f"WOLFOS_ASK pid={pid} program=store kind=Install name={name}\r\n", begun)
        answer(desktop, yes)
        since(f"WOLFOS_ANSWER pid={pid} kind=Install yes={int(yes)} value={0 if yes else -13}\r\n", begun)
        # What it brought is not kept.
        since(f"WOLFOS_APP_CHANGED pid={pid} did=removed path=data/store/{name}.wpkg\r\n", begun)
        time.sleep(1)
        return begun

    desktop.wait("WOLFOS_NET_ONLINE ")
    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    desktop.enter("pkg trust ada", "WOLFOS_DESKTOP_COMMAND name=pkg\r\n")
    begun = len(desktop.output)
    desktop.enter("run store --ca ca.pem &", "WOLFOS_APP_SPAWN name=store pid=")
    # The number may come a moment later.
    desktop.wait("\r\n", desktop.output.index(b"WOLFOS_APP_SPAWN name=store pid=", begun))
    pid = int(desktop.text()[begun:].split("WOLFOS_APP_SPAWN name=store pid=")[1].split()[0])
    since(f"WOLFOS_ASK pid={pid} program=store kind=Network name=-\r\n", begun)
    answer(desktop, True)
    since(f"WOLFOS_APP_SAVED pid={pid} path=data/store/seen bytes=", begun)
    time.sleep(1)
    desktop.picture("offers")

    get("graph", "1.2.3", False)
    begun = get("graph", "1.2.3", True)
    since("WOLFOS_PKG op=install name=graph version=1.2.3 publisher=chosen granted=0x2 previous=0x0\r\n", begun)
    desktop.picture("installed")
    print("PASS: a package is got by HTTPS, and installed when the person allows it", flush=True)

    shop.offers(keys["ada"], 2, {("graph", "1.3.0"): PROGRAM[:-1], ("quiet", "1.0.0"): PROGRAM})
    again()
    begun = get("graph", "1.3.0", True)
    since("WOLFOS_PKG op=install name=graph version=1.3.0 publisher=chosen granted=0x2 previous=0x10203\r\n", begun)

    # As long and as well signed as the one offered, but not that one.
    (shop.folder / "shop/quiet-1.0.0.wpkg").write_bytes(wolfpkg.pack(PROGRAM[:-1] + b"!", "quiet", "1.0.0", [], keys["ada"]))
    begun, asked = len(desktop.output), len(shop.asked)
    key(desktop, "down")
    key(desktop, "ret")
    shop.wait("/shop/quiet-1.0.0.wpkg", asked)
    time.sleep(2)
    # An older catalog, and one that eve signed: nothing is offered.
    for serial, who in ((1, None), (9, "eve")):
        if who:
            shop.offers(keys[who], serial, {("quiet", "2.0.0"): PROGRAM})
        else:
            shop.serve(shop.root / f"new{serial}")
        again()
        asked = len(shop.asked)
        key(desktop, "down")
        key(desktop, "ret")
        time.sleep(2)
        # The keyboard is on the button that looks again.
        if set(shop.asked[asked:]) - {"/shop/catalog"}:
            raise ValueError(f"something of catalog {serial} was got: {shop.asked[asked:]}")
    if "WOLFOS_ASK " in desktop.text()[begun:] or "quiet.wpkg" in desktop.text()[begun:]:
        raise ValueError("the person was asked about what is not the publisher's")
    print("PASS: a changed package, an old catalog and somebody else's are passed over", flush=True)

    shop.serve(shop.root / "new2")
    again()
    begun = len(desktop.output)
    key(desktop, "ret")
    since(f"WOLFOS_ASK pid={pid} program=store kind=Remove name=graph\r\n", begun)
    answer(desktop, True)
    since("WOLFOS_PKG op=remove name=graph version=1.3.0 publisher=chosen granted=0x2 previous=0x10300\r\n", begun)
    time.sleep(1)
    get("graph", "1.3.0", True)
    key(desktop, "esc")
    desktop.wait(f"WOLFOS_APP_EXIT name=store pid={pid} exit=0 ")
    desktop.halt()


class Pictured(Desktop):
    pictures: Path | None = None

    def picture(self, name: str) -> None:
        if self.pictures:
            self.qmp.execute("screendump", filename=str(self.pictures / f"{name}.ppm"))


def proof(iso: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-store-") as folder:
        root = Path(folder)
        certificates(root)
        disk = root / "disk.img"
        disk.write_bytes(bytes(DISK_BYTES))
        volume = Volume(disk, root)
        volume.format()
        keys = {}
        for who in ("ada", "eve"):
            keys[who] = root / f"{who}.pem"
            wolfos_sign.keygen(keys[who], False)
        with Shop(root) as shop:
            shop.offers(keys["ada"], 1, {("graph", "1.2.3"): PROGRAM, ("quiet", "1.0.0"): PROGRAM})
            volume.put("ca.pem", (root / "ca.pem").read_bytes())
            volume.put("ada", wolfpkg.publisher(keys["ada"], "ada", f"https://10.0.2.2:{shop.port}/shop/"))
            desktop = Pictured(iso, root, [*UNIT_DEVICE, *nvme(disk), *NETWORK])
            try:
                shopping(desktop, shop, keys)
                if "WOLFOS_DESKTOP_ERROR" in desktop.text() or "WOLFOS_APP_FAULT" in desktop.text():
                    raise ValueError("the desktop or a program reported an error")
            except BaseException:
                print(desktop.text()[-6000:], shop.asked, file=sys.stderr)
                raise
            finally:
                desktop.stop()
        if volume.get("apps/graph.elf") != PROGRAM[:-1]:
            raise ValueError("what is installed is not what was offered")
        print("PASS: packages are upgraded and removed from the store, and the disk has the last one whole", flush=True)


def main() -> int:
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file():
        print("usage: store_desktop_smoke.py ISO [FOLDER for pictures]")
        return 2
    Pictured.pictures = Path(sys.argv[2]) if len(sys.argv) == 3 else None
    try:
        proof(Path(sys.argv[1]))
    except (RuntimeError, TimeoutError, OSError, ValueError, wolfos_sign.SignError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
