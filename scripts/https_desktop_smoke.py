#!/usr/bin/env python3
"""A Ring 3 program speaks HTTPS from the real desktop (ADR-0462).

The desktop runs inside the sealed VT-d proof with QEMU's 82574L behind its
network service, and `get` is typed in WolfTerminal. It talks to this
host's OpenSSL, with an authority and certificates made for this run:

- a page over TLS 1.3 and one over TLS 1.2, larger than every buffer on the
  way, and one that moved from HTTP to HTTPS;
- servers that must be refused: one nobody trusted vouches for, one whose
  certificate is for another name, one whose certificate is over, one that
  knows only TLS 1.1;
- a page that was cut off, which must not take the last one's place.

What the host's servers saw decides, not only what the program says. It
proves nothing about a physical 82574L or any server on the Internet.
"""
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time

from e1000e_desktop_smoke import Desktop, Host, check_output

PAGE = bytes(ord("A") + n * 7 % 26 for n in range(300_000))


def openssl(*args, root: Path):
    subprocess.run(["openssl", *args], cwd=root, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def certificates(root: Path, also: str | None = None):
    """An authority, and certificates it vouches for; `else` is for the host `also`."""
    openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
            "-subj", "/CN=WolfOS test authority", "-keyout", "ca.key", "-out", "ca.pem", root=root)
    past = ["-not_before", "20200101000000Z", "-not_after", "20210101000000Z"]
    for name, who, key, dates in (
        ("good", "IP:10.0.2.2", ["ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"], []),
        ("rsa", "IP:10.0.2.2", ["rsa:2048"], []),
        ("other", "DNS:wolfos.test", ["ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"], []),
        ("over", "IP:10.0.2.2", ["ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"], past),
        *([("else", f"IP:{also}", ["ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"], [])] if also else []),
    ):
        (root / f"{name}.ext").write_text(f"subjectAltName={who}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n")
        openssl("req", "-newkey", *key, "-nodes", "-subj", f"/CN={name}", "-keyout", f"{name}.key",
                "-out", f"{name}.csr", root=root)
        # `x509` cannot set the dates before OpenSSL 3.4, `ca` can.
        (root / "ca.cnf").write_text(
            "[ca]\ndefault_ca=d\n[d]\ndatabase=index\nserial=serial\nnew_certs_dir=.\ndefault_md=sha256\n"
            "policy=p\nunique_subject=no\n[p]\ncommonName=supplied\n")
        (root / "index").touch()
        if not (root / "serial").exists():
            (root / "serial").write_text("01\n")
        days = ["-startdate", past[1], "-enddate", past[3]] if dates else ["-days", "2"]
        openssl("ca", "-batch", "-config", "ca.cnf", "-cert", "ca.pem", "-keyfile", "ca.key", "-in", f"{name}.csr",
                "-extfile", f"{name}.ext", "-out", f"{name}.pem", "-notext", *days, root=root)


class Tls:
    """One HTTPS server of this host's OpenSSL; `seen` says how each
    connection went: the protocol and the request, or why it failed."""

    def __init__(self, root: Path, name: str, oldest, newest, cut=False):
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(root / f"{name}.pem", root / f"{name}.key")
        self.context.set_alpn_protocols(["http/1.1"])
        self.context.minimum_version, self.context.maximum_version = oldest, newest
        self.cut, self.seen, self.stopping = cut, [], threading.Event()
        self.sock = socket.create_server(("127.0.0.1", 0))
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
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
            connection.settimeout(20)
            try:
                with self.context.wrap_socket(connection, server_side=True) as tls:
                    self.serve(tls)
            except OSError as error:
                self.seen.append(getattr(error, "reason", None) or type(error).__name__)
            finally:
                connection.close()

    def serve(self, tls):
        request = b""
        while not request.endswith(b"\r\n\r\n") and (chunk := tls.recv(4096)):
            request += chunk
        self.seen.append((tls.version(), tls.selected_alpn_protocol(), request))
        if self.cut:
            # No length, and the end is only the connection's.
            tls.sendall(b"HTTP/1.1 200 OK\r\n\r\n" + PAGE[:5000])
            socket.socket.shutdown(tls, socket.SHUT_WR)
            return
        chunks = b"".join(b"%x\r\n%s\r\n" % (len(part), part) for part in (PAGE[:70_000], PAGE[70_000:]))
        tls.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n" + chunks + b"0\r\n\r\n")
        tls.unwrap()


class Ancient:
    """OpenSSL's own server, which knows TLS 1.1 and nothing newer."""

    def __init__(self, root: Path, name: str):
        with socket.create_server(("127.0.0.1", 0)) as free:
            self.port = free.getsockname()[1]
        self.args = ["openssl", "s_server", "-accept", f"127.0.0.1:{self.port}", "-tls1_1", "-cipher", "ALL:@SECLEVEL=0",
                     "-cert", str(root / f"{name}.pem"), "-key", str(root / f"{name}.key"), "-www"]
        self.seen = ""

    def __enter__(self):
        self.proc = subprocess.Popen(self.args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        # A server that was never up would also be refused: ask it first.
        end = time.monotonic() + 10
        while (known := self.ask("-tls1_1")) != "TLSv1.1":
            if time.monotonic() > end:
                self.proc.kill()
                raise RuntimeError(f"the TLS 1.1 server speaks {known}")
            time.sleep(0.1)
        return self

    def ask(self, version):
        out = subprocess.run(["openssl", "s_client", "-connect", f"127.0.0.1:{self.port}", version, "-cipher", "ALL:@SECLEVEL=0"],
                             input="", capture_output=True, text=True).stdout
        found = re.search(r"Protocol *: (\S+)", out)
        return found and found[1]

    def __exit__(self, *_):
        self.proc.terminate()
        self.seen = self.proc.communicate(timeout=10)[0]


def run(iso: Path) -> str | None:
    tls12, tls13 = ssl.TLSVersion.TLSv1_2, ssl.TLSVersion.TLSv1_3
    with tempfile.TemporaryDirectory(prefix="wolfos-https-") as tmp:
        root = Path(tmp)
        certificates(root)
        authority = (root / "ca.pem").read_bytes()

        def open_page(connection, received):
            """The authority's certificate, and the page that moved."""
            if received.endswith(b"\r\n\r\n"):
                if received.startswith(b"GET /moved "):
                    connection.sendall(b"HTTP/1.1 301 Moved\r\nLocation: https://10.0.2.2:%d/new?a=1\r\n"
                                       b"Content-Length: 0\r\n\r\n" % new.port)
                else:
                    connection.sendall(b"HTTP/1.0 200 OK\r\n\r\n" + authority)
                connection.shutdown(socket.SHUT_WR)

        with Host(open_page) as web, Tls(root, "good", tls12, tls13) as new, Tls(root, "rsa", tls12, tls12) as old, \
                Tls(root, "other", tls12, tls13) as other, Tls(root, "over", tls12, tls13) as over, \
                Ancient(root, "good") as ancient, \
                Tls(root, "good", tls13, tls13, cut=True) as cut:
            desktop = Desktop(iso, root, ["-netdev", "user,id=n0,ipv6=off"])
            try:
                desktop.ready()
                pid = desktop.start(f"fetch 10.0.2.2:{web.port}/ca")
                desktop.ended("fetch", pid)

                def get(line, status, saved=False):
                    begun = time.monotonic()
                    pid = desktop.start(f"get {line}")
                    if saved:
                        desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/get/new bytes={len(PAGE)}\r\n")
                    desktop.ended("get", pid, status)
                    return time.monotonic() - begun

                ca = "--ca data/fetch/last"
                took = get(f"{ca} 10.0.2.2:{new.port}/a", 0, saved=True)
                print(f"PASS: {len(PAGE)} bytes over TLS 1.3 in {took:.1f} s with the consent typed", flush=True)
                get(f"{ca} 10.0.2.2:{old.port}/b", 0, saved=True)
                get(f"{ca} http://10.0.2.2:{web.port}/moved", 0, saved=True)
                print("PASS: TLS 1.2 with RSA, and a page that moved from HTTP to HTTPS", flush=True)
                get(f"10.0.2.2:{new.port}/untrusted", 5)
                get(f"{ca} 10.0.2.2:{other.port}/name", 5)
                get(f"{ca} 10.0.2.2:{over.port}/over", 5)
                get(f"{ca} 10.0.2.2:{ancient.port}/old", 5)
                get(f"{ca} 10.0.2.2:{cut.port}/cut", 6)
                output = desktop.halt()
            except Exception:
                print(desktop.output.decode(errors="replace")[-6000:], file=sys.stderr)
                for name, server in (("new", new), ("old", old), ("other", other), ("over", over), ("ancient", ancient), ("cut", cut)):
                    print(name, server.seen, file=sys.stderr)
                raise
            finally:
                desktop.stop()
    problem = check_output(output, leases=1, links_lost=0)
    if problem:
        return problem
    if "WOLFOS_ENTROPY source=" not in output:
        return "keys were made without the processor's random numbers"

    def saw(server):
        """The protocol and the first line asked for, or why it failed."""
        return [(entry[0], entry[1], entry[2].split(b"\r\n")[0].decode()) if isinstance(entry, tuple) else entry
                for entry in server.seen]

    web11 = "http/1.1"
    wanted = (
        ("TLS 1.3", new, [("TLSv1.3", web11, "GET /a HTTP/1.1"), ("TLSv1.3", web11, "GET /new?a=1 HTTP/1.1"),
                          "TLSV1_ALERT_UNKNOWN_CA"]),
        ("TLS 1.2", old, [("TLSv1.2", web11, "GET /b HTTP/1.1")]),
        ("misnamed", other, ["SSLV3_ALERT_BAD_CERTIFICATE"]),
        ("expired", over, ["SSLV3_ALERT_CERTIFICATE_EXPIRED"]),
        ("cutting", cut, [("TLSv1.3", web11, "GET /cut HTTP/1.1")]),
    )
    for name, server, want in wanted:
        if saw(server) != want:
            return f"the {name} server saw {saw(server)}"
    if "unsupported protocol" not in ancient.seen:
        return f"the TLS 1.1 server said {ancient.seen[-800:]}"
    print("PASS: no request reached an untrusted, misnamed, expired or TLS 1.1 server, and a cut page was refused", flush=True)
    return None


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("usage: https_desktop_smoke.py E1000E_DESKTOP_ISO")
        return 2
    problem = run(Path(sys.argv[1]))
    if problem:
        print(f"FAIL: {problem}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
