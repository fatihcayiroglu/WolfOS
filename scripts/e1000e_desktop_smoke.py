#!/usr/bin/env python3
"""Ring 3 programs use the network from the real desktop (ADR-0431).

The desktop runs inside the sealed VT-d proof with QEMU's 82574L behind its
network service. `fetch` and `ask` are typed in WolfTerminal over QMP, and
allowed by `net allow PID`, twice:

- on QEMU's user-mode network, against this host's own TCP: a page larger
  than every buffer on the way, the cable pulled in the middle of a
  connection, a refused port, consent taken back, and `halt` with a
  connection open;
- on a network made here (`wolfos_lan.py`), where names are looked up, with
  forged DNS answers first and segments lost.

What the host received and served decides, not only what the kernel says.
This proves nothing about a physical 82574L.
"""
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time

import vtd_driver_proof as vtd
from amdvi_driver_proof import Driver
from e1000e_smoke import FRAMES, REVOKED, check_driver
from qemu_desktop_session_smoke import Qmp, wait_for
from qemu_virtio_net_smoke import GUEST_MAC, mac_text
from qemu_wolfaudio_desktop_smoke import command
from wolfos_lan import Lan

DRIVER = re.compile(
    r"(?m)^WOLFOS_E1000E_IOMMU_DRIVER_OK controller_was_enabled=[01] mapped=(\d+) read_only=(\d+) "
    r"write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
)
PROOF = Driver("E1000E", "e1000e", FRAMES, REVOKED, DRIVER, check_driver)
COUNTS = re.compile(
    r"(?m)^WOLFOS_NET_DESKTOP_OK received=(\d+) sent=(\d+) dropped=(\d+) refused=(\d+) leases=(\d+) links_lost=(\d+)\r?$"
)
FORBIDDEN = ("WOLFOS_E1000E_ERROR", "WOLFOS_E1000E_IOMMU_TEST_FAILED", "WOLFOS_E1000E_TEST_FAILED",
             "WOLFOS_NET_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR", "WOLFOS_DESKTOP_UNAVAILABLE")
ONLINE = "WOLFOS_NET_ONLINE address=10.0.2.15 seconds="
PAGE = bytes(ord("a") + n % 26 for n in range(30000))


def check_output(output: str, leases: int, links_lost: int) -> str | None:
    """The kernel's own account of one boot, or what is wrong with it."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    problem = vtd.check_evidence(PROOF, output)
    if problem:
        return problem
    found = COUNTS.findall(output)
    if len(found) != 1:
        return f"{len(found)} network summaries for one"
    if (int(found[0][4]), int(found[0][5])) != (leases, links_lost):
        return f"leases and lost links {found[0][4:]}, want {(leases, links_lost)}"
    if output.count("WOLFOS_NET_ONLINE ") != leases:
        return "the address changed an unexpected number of times"
    for row in re.findall(r"(?m)^WOLFOS_APP_EXIT .*$", output):
        if not row.rstrip("\r").endswith("pmm_no_leak=1"):
            return f"a program leaked frames: {row}"
    return None


class Desktop:
    """The booted desktop, typed at like a person would."""

    def __init__(self, iso: Path, root: Path, network: list[str]):
        control = root / "qmp.sock"
        args = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2", "-vga", "std", "-nic", "none",
                "-cpu", "qemu64,+rdrand,+rdseed,enforce",
                "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", "stdio", "-monitor", "none",
                "-display", "none", "-no-reboot", "-action", "panic=shutdown",
                "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on", *network,
                "-device", f"e1000e,netdev=n0,mac={mac_text(GUEST_MAC)},id=nic0",
                "-qmp", f"unix:{control},server=on,wait=off"]
        self.output = bytearray()
        self.deadline = time.monotonic() + 150
        self.proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                     stderr=subprocess.STDOUT, bufsize=0)
        try:
            self.qmp = Qmp(control, self.deadline)
        except Exception:
            self.stop()
            raise

    def stop(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=10)

    def wait(self, marker, start=0):
        wait_for(self.proc, self.output, marker.encode(), self.deadline, start=start)

    def enter(self, line, marker):
        start = len(self.output)
        command(self.qmp, line)
        self.wait(marker, start)
        return start

    def start(self, line, allow=True):
        """Start a program in the background; allow it the network."""
        name = line.split()[0]
        start = self.enter(f"run {line} &", f"WOLFOS_APP_SPAWN name={name} pid=")
        self.wait(" frames=", start)
        pid = int(re.search(rb"WOLFOS_APP_SPAWN name=\w+ pid=(\d+) frames=", self.output[start:])[1])
        if allow:
            self.enter(f"net allow {pid}", f"WOLFOS_NET_CONSENT pid={pid} allowed=1\r\n")
        return pid

    def ended(self, name, pid, status=0):
        marker = f"WOLFOS_APP_EXIT name={name} pid={pid} exit="
        self.wait(marker)
        at = self.output.index(marker.encode())
        self.wait("\r\n", at)
        row = self.output[at:].split(b"\r\n")[0].decode()
        if not row.startswith(f"{marker}{status} "):
            raise ValueError(f"want exit {status}: {row}")

    def ready(self):
        self.wait("WOLFOS_DESKTOP_READY ")
        self.wait("focus=terminal\r\n")
        self.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        self.wait(ONLINE)

    def halt(self):
        self.enter("halt", "WOLFOS_DESKTOP_HALT\r\n")
        self.wait("WOLFOS_E1000E_IOMMU_ISOLATION ")
        self.wait("after_permits=0\r\n")
        return self.output.decode(errors="replace")


class Host:
    """This host's servers: each connection is given to `serve`, and what
    came over it is kept."""

    def __init__(self, serve):
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.serve, self.received, self.stopping = serve, [], threading.Event()
        self.thread = threading.Thread(target=self.run)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join(timeout=20)
        self.sock.close()

    def run(self):
        while not self.stopping.is_set():
            try:
                connection, _ = self.sock.accept()
            except socket.timeout:
                continue
            with connection:
                connection.settimeout(15)
                entry = [b"", None]
                self.received.append(entry)
                try:
                    while chunk := connection.recv(4096):
                        entry[0] += chunk
                        self.serve(connection, entry[0])
                    entry[1] = "closed"
                except OSError as error:
                    entry[1] = type(error).__name__


def page(connection, received):
    """An HTTP/1.0 server for one page."""
    if received.endswith(b"\r\n\r\n"):
        connection.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n" + PAGE)
        connection.shutdown(socket.SHUT_WR)


def wait_until(done, what, seconds=20):
    end = time.monotonic() + seconds
    while not done():
        if time.monotonic() > end:
            raise TimeoutError(what)
        time.sleep(0.02)


def host_network(iso: Path) -> str | None:
    """The desktop against this host's TCP, through QEMU's NAT."""
    held = threading.Event()

    def answer(connection, received):
        if received == b"hold on\n":
            held.wait(30)
        if received.endswith(b"\n"):
            connection.sendall(b"heard " + received)

    with tempfile.TemporaryDirectory(prefix="wolfos-net-desktop-") as tmp, Host(page) as web, Host(answer) as line:
        desktop = Desktop(iso, Path(tmp), ["-netdev", "user,id=n0,ipv6=off"])
        try:
            desktop.ready()
            web_at, line_at = f"10.0.2.2:{web.port}", f"10.0.2.2 {line.port}"
            pid = desktop.start(f"fetch {web_at}/a/page")
            desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
            desktop.ended("fetch", pid)
            pid = desktop.start(f"ask {line_at} hello from ring 3")
            desktop.ended("ask", pid)
            print("PASS: host TCP: a 30000-byte page and a line and its answer", flush=True)

            # Nobody listens: refused, and said so.
            with socket.create_server(("127.0.0.1", 0)) as unused:
                port = unused.getsockname()[1]
            pid = desktop.start(f"ask 10.0.2.2 {port} anyone")
            desktop.ended("ask", pid, 4)

            # The cable is pulled while the program waits, and put back.
            pid = desktop.start(f"ask {line_at} hold on")
            wait_until(lambda: line.received[-1][0] == b"hold on\n", "the held line never came")
            desktop.qmp.execute("set_link", name="nic0", up=False)
            desktop.wait("WOLFOS_NET_LINK up=0\r\n")
            held.set()
            desktop.enter("net", "WOLFOS_DESKTOP_COMMAND name=net\r\n")
            other = desktop.start(f"ask {line_at} unplugged")
            desktop.ended("ask", other, 4)
            time.sleep(1)
            back = len(desktop.output)
            desktop.qmp.execute("set_link", name="nic0", up=True)
            desktop.wait("WOLFOS_NET_LINK up=1\r\n", back)
            desktop.ended("ask", pid)
            print("PASS: a pulled cable froze the connection and its answer came after", flush=True)

            # Consent taken back ends the connection at once.
            held.clear()
            before = len(line.received)
            pid = desktop.start(f"ask {line_at} hold on")
            wait_until(lambda: len(line.received) > before and line.received[-1][0] == b"hold on\n", "no second held line")
            desktop.enter(f"net deny {pid}", f"WOLFOS_NET_CONSENT pid={pid} allowed=0\r\n")
            desktop.ended("ask", pid, 6)
            held.set()
            wait_until(lambda: line.received[-1][1], "the host never saw the end")
            # A program nobody allowed gets nothing, and `halt` ends one
            # with a connection open.
            desktop.start(f"ask {line_at} quiet", allow=False)
            held.clear()
            before = len(line.received)
            pid = desktop.start(f"ask {line_at} hold on")
            wait_until(lambda: len(line.received) > before and line.received[-1][0] == b"hold on\n", "no third held line")
            output = desktop.halt()
            desktop.ended("ask", pid, -9)
        except Exception:
            print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
            raise
        finally:
            held.set()
            desktop.stop()
    problem = check_output(output, leases=1, links_lost=1)
    if problem:
        return problem
    asked = [request for request, _ in web.received]
    if asked != [b"GET /a/page HTTP/1.0\r\nHost: 10.0.2.2\r\n\r\n"]:
        return f"the page was asked for as {asked}"
    lines = [heard for heard, _ in line.received]
    if lines != [b"hello from ring 3\n", *[b"hold on\n"] * 3]:
        return f"the host heard {lines}"
    print("PASS: refusal, consent taken back and halt each ended their connection only", flush=True)
    return None


def own_network(iso: Path) -> str | None:
    """The desktop on a network made here: names, lies and losses."""
    with tempfile.TemporaryDirectory(prefix="wolfos-net-lan-") as tmp:
        root = Path(tmp)
        with Lan(root, PAGE) as lan:
            desktop = Desktop(iso, root, lan.netdev)
            try:
                desktop.ready()
                pid = desktop.start("fetch wolfos.test/")
                desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
                desktop.ended("fetch", pid)
                pid = desktop.start("ask nobody.test 7 hello")
                desktop.ended("ask", pid, 4)
                output = desktop.halt()
            except Exception:
                print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
                print("\n".join(lan.log), file=sys.stderr)
                raise
            finally:
                desktop.stop()
    problem = check_output(output, leases=1, links_lost=0) or lan.check()
    if not problem:
        print(f"PASS: own network: {lan.forged} forged DNS answers ignored, {lan.lost} lost segments sent again, "
              "a name that does not exist reported", flush=True)
    return problem


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: e1000e_desktop_smoke.py E1000E_DESKTOP_ISO")
        return 2
    for part in (host_network, own_network):
        problem = part(Path(sys.argv[1]))
        if problem:
            print(f"FAIL: {part.__name__}: {problem}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
