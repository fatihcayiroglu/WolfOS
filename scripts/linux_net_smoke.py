#!/usr/bin/env python3
"""A Linux program uses the network from the real desktop (ADR-0543).

The desktop runs inside the sealed VT-d proof with QEMU's 82574L behind its
network service. `call` knows only Linux' sockets. It and the GNU C library are
fetched over that network by WolfOS's own `fetch`, copied to where Linux programs
have them, and it is run:

- against this host's TCP and UDP, which give everything back in reverse; and
  then the host calls it. Both only once the user typed `net allow PID` and `net
  serve PID`;
- on a network made here, where the C library looks names up by its own letters,
  which WolfLinux answers.

What the host received and got decides, not only what the program says. It
proves nothing about a physical 82574L.
"""
from pathlib import Path
import socket
import subprocess
import sys
import tempfile

from e1000e_desktop_smoke import Desktop, Host, check_output, echo, free_port, wait_until
from linux_programs import LOADER
from windows_net_smoke import MUCH, Backwards, call, install, picture
from wolfos_lan import Lan

Pages = dict[str, tuple[bytes, str]]


def fetched(desktop: Desktop, where: str, pages: Pages):
    for folder in ("data", "data/linux", "data/linux/lib"):
        desktop.enter(f"mkdir {folder}", "WOLFOS_DESKTOP_COMMAND name=mkdir")
    for page, (content, to) in pages.items():
        # Without a disk there is no room for the C library twice.
        install(desktop, where + page, len(content), to, "mv")


def host_network(iso: Path, pages: Pages) -> str | None:
    def give(connection, received):
        if received.endswith(b"\r\n\r\n"):
            connection.sendall(b"HTTP/1.0 200 OK\r\n\r\n" + pages[received.split()[1].decode()][0])
            connection.shutdown(socket.SHUT_WR)

    with tempfile.TemporaryDirectory(prefix="wolfos-linux-net-") as tmp, Host(give) as web, Backwards() as there:
        ports = free_port(), free_port(socket.SOCK_DGRAM)
        desktop = Desktop(iso, Path(tmp), ["-netdev", "user,id=n0,ipv6=off,"
                                           f"hostfwd=tcp:127.0.0.1:{ports[0]}-:8080,hostfwd=udp:127.0.0.1:{ports[1]}-:9"])
        try:
            desktop.ready()
            fetched(desktop, f"10.0.2.2:{web.port}", pages)
            words = f"linux call 10.0.2.2 {there.ports[0]} {there.ports[1]} {free_port()}"
            # Who is told no gets nothing.
            pid = desktop.start(words, allow=False)
            desktop.enter("net app linux block", "WOLFOS_NET_POLICY network=on apps=1 rules=0 readable=1\r\n")
            desktop.kill("linux", pid)
            pid = desktop.start(words, allow=False)
            desktop.wait(f"WOLFOS_ASK_REFUSED pid={pid} program=linux kind=Network\r\n")
            desktop.wait(f"WOLFOS_APP_EXIT name=linux pid={pid} ")
            if there.received or there.heard:
                raise ValueError(f"a program that may not came through: {there.received} {there.heard}")
            desktop.enter("net app linux ask", "WOLFOS_NET_POLICY network=on apps=0 rules=0 readable=1\r\n")
            pid = desktop.start(words, allow=False)
            desktop.enter(f"net allow {pid}", f"WOLFOS_NET_CONSENT pid={pid} allowed=1\r\n")
            wait_until(lambda: there.heard == [b"a letter", b"longer"], f"the letters never came: {there.received}", 60)
            desktop.let_serve(pid)
            calls = []
            wait_until(lambda: calls.append(call(ports[0], b"from the host")) or calls[-1] != b"", "it never answered a call")
            calls.append(call(ports[0], b"again"))
            wait_until(lambda: echo(ports[1], b"a letter from the host") == b"a letter from the host", "no letter came back")
            desktop.ended("linux", pid, 45)
            output = desktop.halt()
        except Exception:
            print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
            picture(desktop, iso)
            raise
        finally:
            desktop.stop()
    if problem := check_output(output, leases=1, links_lost=0):
        return problem
    if there.received != [MUCH, b"events"]:
        return f"the host received {[len(data) for data in there.received]} bytes, {there.received[1:]}"
    if [answer for answer in calls if answer] != [b"from the host", b"again"]:
        return f"the host's calls were answered {calls}"
    print("PASS: a Linux program called this host and was called, once it was allowed: streams, epoll, letters", flush=True)
    return None


def own_network(iso: Path, pages: Pages) -> str | None:
    with tempfile.TemporaryDirectory(prefix="wolfos-linux-lan-") as tmp:
        root = Path(tmp)
        with Lan(root, b"Wolf" * 5000, {page: content for page, (content, _) in pages.items()}) as lan:
            desktop = Desktop(iso, root, lan.netdev)
            try:
                desktop.ready()
                fetched(desktop, "wolfos.test", pages)
                desktop.ended("linux", desktop.start("linux call wolfos.test nobody.test"), 46)
                output = desktop.halt()
            except Exception:
                print(desktop.output.decode(errors="replace")[-8000:], file=sys.stderr)
                print("\n".join(lan.log), file=sys.stderr)
                picture(desktop, iso)
                raise
            finally:
                desktop.stop()
    problem = check_output(output, leases=1, links_lost=0) or lan.check(asked=(*pages, "/"))
    if not problem:
        print("PASS: the C library looked a name up, and heard that another does not exist", flush=True)
    return problem


def main() -> int:
    if len(sys.argv) != 3:
        print(f"usage: {sys.argv[0]} ISO PROGRAMS", file=sys.stderr)
        return 2
    try:
        programs = Path(sys.argv[2])
        loader = Path(LOADER).name
        pages = {
            "/call": ((programs / "call").read_bytes(), "data/linux/bin/call"),
            "/libc": ((programs / "lib/libc.so.6").read_bytes(), "data/linux/lib/x86_64-linux-gnu/libc.so.6"),
            "/loader": ((programs / "lib" / loader).read_bytes(), f"data/linux/lib64/{loader}"),
        }
        for run in (host_network, own_network):
            if problem := run(Path(sys.argv[1]), pages):
                print(f"FAIL: {problem}", file=sys.stderr)
                return 1
    except (OSError, ValueError, TimeoutError, subprocess.SubprocessError) as error:
        print(f"FAIL: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
