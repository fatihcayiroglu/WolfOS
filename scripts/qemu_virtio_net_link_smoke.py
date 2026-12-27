#!/usr/bin/env python3
"""The virtio-net proof with its cable pulled and put back (ADR-0392).

The kernel runs the whole virtio-net proof, then says when it is ready for
the link to go down. This script then sets the NIC's link down through QMP
(`set_link`), as pulling the cable would; the kernel must see the device's
link status go down, and its pings must not reach the wire. When the kernel
says it is ready, the link comes back up; the kernel must see it, confirm
its DHCP lease with an INIT-REBOOT DHCPREQUEST (RFC 2131 3.2) before
trusting it again, and have a ping answered. QEMU's packet capture is
checked for all of it.
"""
from pathlib import Path
import json
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time

from qemu_virtio_net_smoke import (
    ACCESS_PLATFORM, DIRECT_PORT, DNS_PORT, FORBIDDEN, GATEWAY_IP, GUEST_IP, GUEST_MAC, NET_MAC, OK, PING_ID,
    DEVICE, EchoServer, TcpEchoServer, classify, dhcp_message, direct_answer, dns_response, frames_from_pcap,
    mac_text,
)

VERSION_1 = 1 << 32
NET_STATUS = 1 << 16
PINGS = 4
DOWN = (5, 6, 7)
AFTER = 8
LINK_OK = ("WOLFOS_VIRTIO_NET_LINK_OK down_seen=1 up_seen=1 sent_while_down=3 answered_while_down=0 "
           "lease_confirmed=1 address=10.0.2.15 answered_after=1")
STAGE = re.compile(r"WOLFOS_\w+_LINK stage=(down|up)")
STAGES = ["WOLFOS_VIRTIO_NET_LINK stage=down", "WOLFOS_VIRTIO_NET_LINK stage=up"]


def check_output(output: str, code: int) -> str | None:
    rows = [row.rstrip("\r") for row in output.splitlines()]
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    if code != 33:
        return f"QEMU exit {code}, expected 33"
    device = DEVICE.search(output)
    if device is None or int(device.group(3), 16) != VERSION_1 | NET_MAC | NET_STATUS:
        return "the driver did not accept exactly VERSION_1, MAC and STATUS"
    if int(device.group(2), 16) & ACCESS_PLATFORM:
        return "the device asked for ACCESS_PLATFORM"
    stages = [row for row in rows if row.startswith("WOLFOS_VIRTIO_NET_LINK ")]
    if stages != STAGES:
        return f"link stages {stages}"
    if rows.count(LINK_OK) != 1:
        return "the link summary is missing or wrong"
    ok = OK.search(output)
    if ok is None or int(ok.group(2)) != PINGS:
        return "the virtio-net proof did not finish with its own four pings"
    if not rows.index(STAGES[0]) < rows.index(STAGES[1]) < rows.index(LINK_OK) < rows.index(ok.group(0).rstrip("\r")):
        return "the link proof is out of order"
    return None


def check_capture(frames) -> str | None:
    """None when no ping went out while the link was down, the lease was
    confirmed by INIT-REBOOT and acknowledged, and the last ping was
    answered after that."""
    items = [classify(frame) for frame in frames]
    pings = [(i, item) for i, item in enumerate(items)
             if item and item[0] == "icmp" and item[4] == PING_ID]
    requests = {item[5]: i for i, item in pings if item[1] == 8 and item[2] == GUEST_IP}
    replies = {item[5]: i for i, item in pings if item[1] == 0 and item[3] == GUEST_IP}
    if any(sequence in requests or sequence in replies for sequence in DOWN):
        return f"pings sent while the link was down reached the wire: {sorted(set(DOWN) & (set(requests) | set(replies)))}"
    if PINGS not in replies or AFTER not in requests or AFTER not in replies:
        return "the pings before and after the link went down are not all answered"
    confirms = []
    for i, item in enumerate(items):
        message = dhcp_message(item)
        if message is None or i < replies[PINGS]:
            continue
        op, _, client, your, options, ciaddr = message
        if op == 1 and options.get(53) == b"\x03":
            confirms.append(("request", i, item, options, ciaddr, client))
        elif op == 2 and options.get(53) == b"\x05" and your == GUEST_IP:
            confirms.append(("ack", i))
    if [entry[0] for entry in confirms] != ["request", "ack"]:
        return f"after the link went down, DHCP was {[entry[0] for entry in confirms]}, not one request and its ack"
    _, at, item, options, ciaddr, client = confirms[0]
    if (item[1], item[2], ciaddr, client) != (bytes(4), b"\xff" * 4, bytes(4), GUEST_MAC):
        return "the confirmation is not broadcast from 0.0.0.0 with ciaddr empty"
    if options.get(50) != GUEST_IP or 54 in options:
        return "the confirmation does not ask for 10.0.2.15 without naming a server (INIT-REBOOT)"
    if not confirms[1][1] < requests[AFTER] < replies[AFTER]:
        return "the last ping went out before the lease was confirmed"
    return None


class Qmp:
    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(30)
        self.sock.connect(str(path))
        self.reader = self.sock.makefile("rb")
        self.reader.readline()
        self.run("qmp_capabilities")

    def run(self, command: str, **arguments) -> None:
        name = command
        message = {"execute": name, "arguments": arguments} if arguments else {"execute": name}
        self.sock.sendall((json.dumps(message) + "\n").encode())
        while True:
            line = self.reader.readline()
            if not line:
                raise ConnectionError(f"QMP closed during {name}")
            reply = json.loads(line)
            if "error" in reply:
                raise ConnectionError(f"QMP {name}: {reply['error']}")
            if "return" in reply:
                return


class Run:
    """What one boot of a NIC proof with its cable pulled gave."""
    output, code, frames = "", None, ()
    received, queries, direct, tcp_received = (), (), (), ()


def boot(iso: Path, machine: list[str], nic: str) -> Run:
    """Boot `iso` with the network device `nic` and the servers its session
    talks to, and move the link when the kernel says so."""
    run = Run()
    with tempfile.TemporaryDirectory(prefix="wolfos-net-link-") as tmp:
        control = Path(tmp) / "qmp.sock"
        capture = Path(tmp) / "net.pcap"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", *machine,
            "-cpu", "qemu64,+rdrand,+rdseed,enforce",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", "stdio", "-monitor", "none", "-display", "none", "-no-reboot",
            "-qmp", f"unix:{control},server=on,wait=off",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-nic", "none",
            "-netdev", "user,id=n0,ipv6=off",
            "-device", f"{nic},netdev=n0,mac={mac_text(GUEST_MAC)},id=nic0",
            "-object", f"filter-dump,id=d0,netdev=n0,file={capture}",
        ]

        def respond(data):
            # As the virtio-net proof's direct DNS listener answers.
            if len(direct.received) == 5:
                time.sleep(0.02)
            return direct_answer(data) if len(direct.received) in (2, 5) else None

        output = bytearray()
        try:
            with (EchoServer() as echo, EchoServer(DNS_PORT, dns_response) as resolver,
                  EchoServer(DIRECT_PORT, respond) as direct, TcpEchoServer() as tcp_server,
                  open(Path(tmp) / "qemu.err", "wb") as errors):
                qemu = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors)
                # A kernel that hangs silently ends here, not in `read`.
                watchdog = threading.Timer(120, qemu.kill)
                watchdog.start()
                try:
                    for _ in range(100):
                        if control.exists():
                            break
                        time.sleep(0.1)
                    qmp = Qmp(control)
                    for line in qemu.stdout:
                        output += line
                        text = line.decode(errors="replace").strip()
                        if (stage := STAGE.fullmatch(text)):
                            qmp.run("set_link", name="nic0", up=stage[1] == "up")
                    run.code = qemu.wait(timeout=30)
                finally:
                    watchdog.cancel()
                    if qemu.poll() is None:
                        qemu.kill()
                        qemu.wait()
                run.received, run.queries = list(echo.received), list(resolver.received)
                run.direct, run.tcp_received = list(direct.received), list(tcp_server.received)
            run.frames = frames_from_pcap(capture.read_bytes())
        except (OSError, ValueError, subprocess.TimeoutExpired) as error:
            output += f"\nboot: {error}\n".encode()
            run.code = None
        run.output = output.decode(errors="replace")
    return run


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_virtio_net_link_smoke.py ISO")
        return 2
    run = boot(Path(sys.argv[1]), ["-smp", "2"], "virtio-net-pci,disable-legacy=on")
    print(run.output)
    problem = check_output(run.output, run.code) or check_capture(run.frames)
    if problem:
        print(f"FAIL: {problem}")
        return 1
    print("PASS: the virtio-net driver saw QEMU pull its link and put it back; no ping reached the wire while "
          "it was down, and once it was up the lease was confirmed by INIT-REBOOT before a ping was answered")
    return 0


if __name__ == "__main__":
    sys.exit(main())
