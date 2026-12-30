#!/usr/bin/env python3
"""A Windows program uses the network from the real desktop (ADR-0519).

The desktop runs inside the sealed VT-d proof with QEMU's 82574L behind its
network service. `net.exe`, which knows only Winsock, is fetched over that
network by WolfOS's own `fetch`, copied to the Windows programs, and run:

- against this host's TCP and UDP, which give everything back in reverse once
  the program has said that it has no more; and then the host calls it. Both
  only once the user typed `net allow PID` and `net serve PID`;
- on a network made here, where names are looked up.

What the host received and got decides, not only what the program says. It
proves nothing about a physical 82574L.
"""
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading

from e1000e_desktop_smoke import Desktop, Host, check_output, echo, free_port, wait_until
from qemu_desktop_session_smoke import wait_spawn
from wolfos_lan import Lan

MUCH = bytes(n % 251 for n in range(70_000))
# What it sends on its streams, in order; one hears nothing and says nothing.
SENT = [MUCH, b"abc", b"", b"events", b"over lapped"]


class Backwards:
    """TCP and UDP servers that give everything back in reverse: the stream's
    only after its end."""

    def __init__(self):
        self.stream = socket.create_server(("127.0.0.1", 0))
        self.letters = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.letters.bind(("127.0.0.1", 0))
        self.ports = [sock.getsockname()[1] for sock in (self.stream, self.letters)]
        self.received, self.heard, self.stopping = [], [], threading.Event()
        self.threads = [threading.Thread(target=run) for run in (self.streams, self.datagrams)]

    def __enter__(self):
        for sock in (self.stream, self.letters):
            sock.settimeout(0.2)
        for thread in self.threads:
            thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        for thread in self.threads:
            thread.join(timeout=20)
        self.stream.close()
        self.letters.close()

    def streams(self):
        while not self.stopping.is_set():
            try:
                connection, _ = self.stream.accept()
            except TimeoutError:
                continue
            with connection:
                connection.settimeout(20)
                data = b""
                try:
                    while chunk := connection.recv(65536):
                        data += chunk
                    self.received.append(data)
                    connection.sendall(data[::-1])
                except OSError as error:
                    self.received.append(f"{type(error).__name__} after {len(data)}".encode())

    def datagrams(self):
        while not self.stopping.is_set():
            try:
                data, who = self.letters.recvfrom(4096)
            except TimeoutError:
                continue
            self.heard.append(data)
            self.letters.sendto(data[::-1], who)


def install(desktop: Desktop, where: str, size: int, to: str = "data/win/net.exe", by: str = "cp"):
    """Fetch the program, and put it where Windows programs are, or others."""
    pid = desktop.start(f"fetch {where}")
    desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={size}\r\n")
    desktop.ended("fetch", pid)
    desktop.enter(f"mkdir {to.rpartition('/')[0]}", "WOLFOS_DESKTOP_COMMAND name=mkdir")
    desktop.enter(f"{by} data/fetch/last {to}", f"WOLFOS_DESKTOP_COMMAND name={by}")


def call(port: int, data: bytes) -> bytes:
    """What the program answers; nothing if it does not listen yet."""
    got = b""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=20) as sock:
            sock.sendall(data)
            sock.shutdown(socket.SHUT_WR)
            while chunk := sock.recv(4096):
                got += chunk
    except (ConnectionResetError, BrokenPipeError):
        pass
    return got


def picture(desktop: Desktop, iso: Path):
    """What the program said is only on the screen."""
    if desktop.proc.poll() is None:
        desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".failed.ppm").resolve()))


def host_network(iso: Path, program: bytes, win: str) -> str | None:
    def give(connection, received):
        if received.endswith(b"\r\n\r\n"):
            connection.sendall(b"HTTP/1.0 200 OK\r\n\r\n" + program)
            connection.shutdown(socket.SHUT_WR)

    with tempfile.TemporaryDirectory(prefix="wolfos-windows-net-") as tmp, Host(give) as web, Backwards() as there:
        ports = free_port(), free_port(socket.SOCK_DGRAM)
        desktop = Desktop(iso, Path(tmp), ["-netdev", "user,id=n0,ipv6=off,"
                                           f"hostfwd=tcp:127.0.0.1:{ports[0]}-:8080,hostfwd=udp:127.0.0.1:{ports[1]}-:9"])
        try:
            desktop.ready()
            install(desktop, f"10.0.2.2:{web.port}/net.exe", len(program))
            pid = desktop.start(f"{win} net 10.0.2.2 {there.ports[0]} {there.ports[1]} {free_port()}", allow=False)
            desktop.enter(f"net allow {pid}", f"WOLFOS_NET_CONSENT pid={pid} allowed=1\r\n")
            wait_until(lambda: there.heard == [b"a letter", b"longer"], f"the letters never came: {there.received}", 60)
            desktop.let_serve(pid)
            calls = []
            wait_until(lambda: calls.append(call(ports[0], b"from the host")) or calls[-1] != b"", "it never answered a call")
            calls.append(call(ports[0], b"again"))
            wait_until(lambda: echo(ports[1], b"a letter from the host") == b"a letter from the host", "no letter came back")
            desktop.ended(win, pid)
            output = desktop.halt()
        except Exception:
            print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
            picture(desktop, iso)
            raise
        finally:
            desktop.stop()
    if problem := check_output(output, leases=1, links_lost=0):
        return problem
    if there.received != SENT:
        return f"the host received {[len(data) for data in there.received]} bytes, {there.received[1:]}"
    if [answer for answer in calls if answer] != [b"from the host", b"again"]:
        return f"the host's calls were answered {calls}"
    print(f"PASS: {win}: a Windows program called this host and was called: streams, events, letters", flush=True)
    return None


def own_network(iso: Path, program: bytes, win: str) -> str | None:
    with tempfile.TemporaryDirectory(prefix="wolfos-windows-lan-") as tmp:
        root = Path(tmp)
        with Lan(root, program) as lan:
            desktop = Desktop(iso, root, lan.netdev)
            try:
                desktop.ready()
                install(desktop, "wolfos.test/", len(program))
                desktop.ended(win, desktop.start(f"{win} net wolfos.test nobody.test"))
                output = desktop.halt()
            except Exception:
                print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
                print("\n".join(lan.log), file=sys.stderr)
                picture(desktop, iso)
                raise
            finally:
                desktop.stop()
    # Asked in the old way and in the new.
    problem = check_output(output, leases=1, links_lost=0) or lan.check(unknown=2)
    if not problem:
        print(f"PASS: {win}: it looked a name up, and heard that another does not exist", flush=True)
    return problem


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
        return 2
    try:
        # Once for 64-bit Windows and once for 32-bit.
        for win, programs in (("win", ""), ("win32", "x86")):
            program = (Path(sys.argv[2]) / programs / "net.exe").read_bytes()
            for run in (host_network, own_network):
                if problem := run(Path(sys.argv[1]), program, win):
                    print(f"FAIL: {win}: {problem}", file=sys.stderr)
                    return 1
    except (OSError, ValueError, TimeoutError, subprocess.SubprocessError) as error:
        print(f"FAIL: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
