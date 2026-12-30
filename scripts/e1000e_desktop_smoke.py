#!/usr/bin/env python3
"""Ring 3 programs use the network from the real desktop (ADR-0431).

The desktop runs inside the sealed VT-d proof with QEMU's 82574L behind its
network service. `fetch` and `ask` are typed in WolfTerminal over QMP, and
allowed by `net allow PID`, twice:

- on QEMU's user-mode network, against this host's own TCP: a page larger
  than every buffer on the way, the cable pulled in the middle of a
  connection, a refused port, consent taken back, and `halt` with a
  connection open;
  Then the host calls the guest: `serve` gives a page to several at once and
  sends datagrams back, only once the user typed `net serve PID`;
- on a network made here (`wolfos_lan.py`), where names are looked up, with
  forged DNS answers first and segments lost;
- on one that speaks only IPv6 (`wolfos_lan6.py`), with both ways round.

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
from qemu_desktop_session_smoke import Qmp, wait_for, wait_spawn
from qemu_virtio_net_smoke import GUEST_MAC, mac_text
from qemu_wolfaudio_desktop_smoke import command
from wolfos_lan import Lan
from wolfos_lan6 import NARROW, NEIGHBOUR, STRANGER, Lan6, ip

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
ONLINE6 = "WOLFOS_NET_ONLINE6 address=2001:db8:1:"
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

    def serve(self, line, everybody=False):
        """Start a program that is called, and let this network call it."""
        pid = self.start(line, allow=False)
        self.let_serve(pid, everybody)
        return pid

    def let_serve(self, pid, everybody=False):
        words, who = (" all", "all") if everybody else ("", "network")
        self.enter(f"net serve {pid}{words}", f"WOLFOS_NET_CONSENT pid={pid} serves={who}\r\n")

    def kill(self, name, pid):
        self.enter(f"kill {pid}", f"WOLFOS_APP_EXIT name={name} pid={pid} exit=")

    def start(self, line, allow=True):
        """Start a program in the background; allow it the network."""
        name = line.split()[0]
        start = self.enter(f"run {line} &", f"WOLFOS_APP_SPAWN name={name} pid=")
        pid = wait_spawn(self.proc, self.output, name, self.deadline, start)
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

    def ready(self, online=ONLINE):
        self.wait("WOLFOS_DESKTOP_READY ")
        self.wait("focus=terminal\r\n")
        self.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        self.wait(online)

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


def free_port(kind=socket.SOCK_STREAM) -> int:
    with socket.socket(socket.AF_INET, kind) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def get(port: int) -> bytes:
    """What the guest's server gives this host's own TCP; nothing if it
    refuses."""
    data = b""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=10) as sock:
            sock.sendall(b"GET /anything HTTP/1.0\r\n\r\n")
            while chunk := sock.recv(65536):
                data += chunk
    except ConnectionResetError:
        pass
    return data


def echo(port: int, data: bytes) -> bytes | None:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(1)
        sock.sendto(data, ("127.0.0.1", port))
        try:
            return sock.recv(4096)
        except TimeoutError:
            return None


def served(page: bytes) -> bytes:
    return b"HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\n\r\n" + page


def called(desktop: Desktop, web: int, letters: int):
    """This host calls the guest, through QEMU's NAT."""
    # Allowed to connect is not allowed to be called.
    pid = desktop.start("serve 8080 data/fetch/last")
    if get(web):
        raise ValueError("a program served without consent")
    desktop.let_serve(pid)
    wait_until(lambda: get(web) == served(PAGE), "the guest never gave its page")
    answers = [None] * 4
    def one(n):
        answers[n] = get(web)
    threads = [threading.Thread(target=one, args=(n,)) for n in range(4)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    if answers != [served(PAGE)] * 4:
        raise ValueError(f"four callers at once got {[len(answer) for answer in answers]} bytes")
    # A second program cannot have the same port, and ends by itself.
    other = desktop.serve("serve 8080 data/fetch/last")
    desktop.ended("serve", other, 4)
    desktop.kill("serve", pid)
    if get(web):
        raise ValueError("a program that ended still serves")
    pid = desktop.serve("serve -u 9")
    data = bytes(range(256)) * 4
    wait_until(lambda: echo(letters, data) == data, "no datagram came back")
    desktop.enter(f"net deny {pid}", f"WOLFOS_NET_CONSENT pid={pid} allowed=0\r\n")
    desktop.ended("serve", pid, 4)
    if echo(letters, data):
        raise ValueError("a datagram came back after consent was taken")
    print("PASS: the guest was called: five pages, four at once, and datagrams, only with consent", flush=True)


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
        ports = free_port(), free_port(socket.SOCK_DGRAM)
        desktop = Desktop(iso, Path(tmp), ["-netdev", "user,id=n0,ipv6=off,"
                                           f"hostfwd=tcp:127.0.0.1:{ports[0]}-:8080,hostfwd=udp:127.0.0.1:{ports[1]}-:9"])
        try:
            desktop.ready()
            web_at, line_at = f"10.0.2.2:{web.port}", f"10.0.2.2 {line.port}"
            pid = desktop.start(f"fetch {web_at}/a/page")
            desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
            desktop.ended("fetch", pid)
            pid = desktop.start(f"ask {line_at} hello from ring 3")
            desktop.ended("ask", pid)
            print("PASS: host TCP: a 30000-byte page and a line and its answer", flush=True)
            called(desktop, *ports)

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


def policy(iso: Path) -> str | None:
    """What the user decides for good: access without asking, rules, the
    switch (ADR-0464)."""
    held = threading.Event()

    def answer(connection, received):
        if received == b"hold on\n":
            held.wait(30)
        if received.endswith(b"\n"):
            connection.sendall(b"heard " + received)

    with tempfile.TemporaryDirectory(prefix="wolfos-net-policy-") as tmp, Host(answer) as line, Host(answer) as other:
        desktop = Desktop(iso, Path(tmp), ["-netdev", "user,id=n0,ipv6=off"])
        at, elsewhere = f"10.0.2.2 {line.port}", f"10.0.2.2 {other.port}"

        def decide(words, network="on", apps=1, rules=0):
            desktop.enter(f"net {words}", f"WOLFOS_NET_POLICY network={network} apps={apps} rules={rules} readable=1\r\n")

        def ask(where, words, status):
            desktop.ended("ask", desktop.start(f"ask {where} {words}", allow=False), status)

        try:
            desktop.wait("WOLFOS_NET_POLICY network=on apps=0 rules=0 readable=1\r\n")
            desktop.ready()
            decide("app ask allow")
            ask(at, "no question", 0)
            # A rule ends the open connection it refuses, and only that one.
            pids = []
            for where, host in ((at, line), (elsewhere, other)):
                pids.append(desktop.start(f"ask {where} hold on", allow=False))
                wait_until(lambda: host.received and host.received[-1][0] == b"hold on\n", "the held line never came")
            decide(f"rule block out 10.0.2.0/24 {line.port}", rules=1)
            desktop.ended("ask", pids[0], 6)
            held.set()
            desktop.ended("ask", pids[1])
            wait_until(lambda: line.received[-1][1], "the host never saw the end")
            ask(at, "refused", 4)
            ask(elsewhere, "still", 0)
            # The first rule that fits decides; a rule about another program
            # is not about this one.
            decide("rule remove 1")
            decide("rule block any for fetch", rules=1)
            ask(at, "again", 0)
            print("PASS: a program allowed for good asked nobody; a rule ended its connection and no other", flush=True)
            # Off: nothing goes out, and what runs is told.
            decide("off", network="off", rules=1)
            desktop.wait("WOLFOS_NET_LINK up=0\r\n")
            ask(at, "silence", 4)
            back = len(desktop.output)
            decide("on", rules=1)
            desktop.wait("WOLFOS_NET_LINK up=1\r\n", back)
            ask(at, "back", 0)
            # Blocked for good: its question is answered with no before
            # anybody sees it (ADR-0536), and there is not even consent for
            # one run of what goes on running.
            decide("app ask block", rules=1)
            pid = desktop.start(f"ask {at} blocked", allow=False)
            desktop.wait(f"WOLFOS_ASK_REFUSED pid={pid} program=ask kind=Network\r\n")
            desktop.ended("ask", pid, 3)
            desktop.enter("net app spin block", "WOLFOS_NET_POLICY network=on apps=2 rules=1 readable=1\r\n")
            pid = desktop.start("spin", allow=False)
            desktop.enter(f"net allow {pid}", f"WOLFOS_NET_CONSENT_REFUSED pid={pid} reason=blocked\r\n")
            desktop.kill("spin", pid)
            output = desktop.halt()
        except Exception:
            print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
            raise
        finally:
            held.set()
            desktop.stop()
    problem = check_output(output, leases=1, links_lost=1)
    if problem:
        return problem
    heard = [heard for heard, _ in line.received]
    if heard != [b"no question\n", b"hold on\n", b"again\n", b"back\n"]:
        return f"the host heard {heard}"
    if [heard for heard, _ in other.received] != [b"hold on\n", b"still\n"]:
        return f"the other server heard {other.received}"
    print("PASS: switched off nothing went out; a blocked program got no consent", flush=True)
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


def six_network(iso: Path) -> str | None:
    """The desktop where only IPv6 is spoken, calling and called."""
    with tempfile.TemporaryDirectory(prefix="wolfos-net-lan6-") as tmp:
        root = Path(tmp)
        with Lan6(root, PAGE) as lan:
            desktop = Desktop(iso, root, lan.netdev)
            try:
                desktop.ready(ONLINE6)
                at = desktop.output.index(ONLINE6.encode())
                desktop.wait("\n", at)
                guest = ip(desktop.output[at:].split()[1].split(b"=")[1].decode())
                pid = desktop.start("fetch wolfos.test/")
                desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
                desktop.ended("fetch", pid)
                desktop.ended("ask", desktop.start("ask -u echo.test 7 hello"))
                desktop.ended("ask", desktop.start("ask nobody.test 7 hello"), 4)
                desktop.enter("net", "WOLFOS_DESKTOP_COMMAND name=net\r\n")
                print("PASS: IPv6: a page and a datagram's answer, by name", flush=True)
                lan.look_for(guest)
                lan.ping(guest)
                wait_until(lambda: guest in lan.found and lan.pongs, "the guest was not found, or gave no echo")
                # This network calls; then a stranger, in vain; then all may.
                pid = desktop.serve("serve 80 data/fetch/last")
                want = served(PAGE)
                wait_until(lambda: call(lan, NEIGHBOUR, guest) == want, "the neighbour never had its page")
                if call(lan, STRANGER, guest):
                    return "a stranger was let in"
                desktop.kill("serve", pid)
                pid = desktop.serve("serve 80 data/fetch/last", everybody=True)
                wait_until(lambda: call(lan, STRANGER, guest) == want, "the stranger never had its page")
                last = [caller for caller in lan.callers.values() if caller.finished][-1]
                if max(last.sizes) > NARROW - 60:
                    return f"segments of {max(last.sizes)} bytes on a path of {NARROW}"
                desktop.kill("serve", pid)
                pid = desktop.serve("serve -u 9")
                def answered():
                    lan.letter(STRANGER, guest, 9, b"stranger")
                    lan.letter(NEIGHBOUR, guest, 9, b"neighbour")
                    time.sleep(0.2)
                    return lan.letters
                wait_until(answered, "no datagram came back")
                if {(target, data) for _, target, data in lan.letters} != {((NEIGHBOUR, 4000), b"neighbour")}:
                    return f"datagrams came back as {lan.letters}"
                output = desktop.halt()
            except Exception:
                print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
                print("\n".join(lan.log[-200:]), lan.problems, file=sys.stderr)
                raise
            finally:
                desktop.stop()
    problem = check_output(output, leases=0, links_lost=0) or lan.check()
    if not problem:
        print(f"PASS: IPv6: called by its network, and by all once allowed; {lan.forged} forgeries ignored, "
              f"{lan.lost} segments lost, {lan.overtaken} overtaken, {lan.narrowed} too big for the path", flush=True)
    return problem


CALLS = iter(range(40000, 60000))


def call(lan: Lan6, source: bytes, guest: bytes) -> bytes:
    """What the guest's server gives a machine of that network."""
    caller = lan.call(source, next(CALLS), 80, guest)
    begun = time.monotonic()
    # Two seconds for a first answer, and fifteen for the page.
    while not (caller.finished or caller.refused) and time.monotonic() - begun < (2 if caller.start is None else 15):
        time.sleep(0.02)
    return caller.answer if caller.finished else b""


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: e1000e_desktop_smoke.py E1000E_DESKTOP_ISO")
        return 2
    for part in (host_network, own_network, six_network, policy):
        problem = part(Path(sys.argv[1]))
        if problem:
            print(f"FAIL: {part.__name__}: {problem}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
