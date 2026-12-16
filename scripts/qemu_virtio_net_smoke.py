#!/usr/bin/env python3
"""Require WolfOS's virtio-net path to move packets through QEMU's device.

The validator starts a UDP echo server on 127.0.0.1:47011, then boots the
virtio-net-smoke kernel with one modern (non-transitional) virtio-net-pci
device on QEMU's user-mode network and a packet capture of that network.
The kernel must find the device, negotiate VERSION_1 and MAC only, build
one receive and one transmit queue, ask the gateway's Ethernet address
with ARP, ping the gateway four times, and send 24 UDP datagrams to the
gateway's port 47011, which QEMU forwards to the echo server; the last
four go out before any answer is read. Every answer must come back. The
kernel then resets the device, clears bus mastering, unmaps its pages and
returns its frames.

After QEMU exits the validator checks, without trusting anything the
kernel printed, that the capture holds exactly the frames the kernel says
it sent and received, with valid IPv4, ICMP and UDP checksums, and that
the echo server received the 24 datagrams in order.

This shows the driver works with QEMU's model of the device. It says
nothing about physical network hardware.
"""
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading

GUEST_MAC = bytes.fromhex("525400123456")
GATEWAY_MAC = bytes.fromhex("52550a000202")
BROADCAST = b"\xff" * 6
GUEST_IP = bytes([10, 0, 2, 15])
GATEWAY_IP = bytes([10, 0, 2, 2])
ECHO_PORT = 47011
LOCAL_PORT = 40000
PING_ID = 0x574F
PINGS = 4
PING_DATA = b"WOLFOS-VIRTIO-NET-PING-0123456789"
DATAGRAMS = 24
BATCH = 4
QUEUE_SIZE = 8
VERSION_1 = 1 << 32
NET_MAC = 1 << 5
ACCESS_PLATFORM = 1 << 33

FORBIDDEN = (
    "WOLFOS_VIRTIO_NET_ERROR",
    "WOLFOS_VIRTIO_NET_TEST_FAILED",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)
BEGIN = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) vendor=(0x[0-9a-f]{4}) "
    r"device=(0x[0-9a-f]{4}) bar=([0-5]) base=(0x[0-9a-f]+) common=(0x[0-9a-f]+) "
    r"notify=(0x[0-9a-f]+) multiplier=([0-9]+) isr=(0x[0-9a-f]+) config=(0x[0-9a-f]+) "
    r"bus_master_was_on=([01])\r?$"
)
DEVICE = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_DEVICE mac=([0-9a-f:]{17}) features_offered=(0x[0-9a-f]{16}) "
    r"features_accepted=(0x[0-9a-f]{16}) num_queues=([0-9]+) rx_max=([0-9]+) "
    r"tx_max=([0-9]+) queue_size=([0-9]+)\r?$"
)
MSIX = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_MSIX table_size=([0-9]+) entries=2 rx_vector=0x46 tx_vector=0x47 "
    r"config_vector=none apic=([0-9]+) rx_messages=([0-9]+) tx_messages=([0-9]+) eoi=([0-9]+) "
    r"wakeups=([0-9]+) spurious=0 pending_after=0 lapic_idle=1 restored=1\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_VIRTIO_NET_OK gateway=([0-9a-f:]{17}) pings=([0-9]+) datagrams=([0-9]+) "
    r"replies=([0-9]+) batch=([0-9]+) rx_frames=([0-9]+) tx_frames=([0-9]+) "
    r"answered=([0-9]+) ignored=([0-9]+) dropped=([0-9]+) max_tx_in_flight=([0-9]+) "
    r"reset=1 bus_master_left=0 frames_returned=1 unmapped=1\r?$"
)


def request(number: int) -> bytes:
    return b"WOLFOS-NET-%02d" % number


def reply(number: int) -> bytes:
    return b"ECHO:" + request(number)


def mac_text(mac: bytes) -> str:
    return ":".join(f"{byte:02x}" for byte in mac)


def one(regex: re.Pattern, output: str, name: str):
    found = list(regex.finditer(output))
    if len(found) != 1:
        return None, f"want exactly one {name} line, found {len(found)}"
    return found[0], None


def check_msix(msix) -> str | None:
    """The MSI-X line of the interrupt-driven flavor (ADR-0215)."""
    if int(msix.group(1)) < 2:
        return f"MSI-X table of {msix.group(1)} entries, need 2"
    rx, tx, eoi, wakeups = (int(msix.group(i)) for i in (3, 4, 5, 6))
    if rx == 0 or tx == 0:
        return "a queue never sent an MSI-X message"
    if eoi != rx + tx:
        return f"eoi={eoi}, want one per message ({rx + tx})"
    if not 1 <= wakeups <= rx + tx:
        return f"wakeups={wakeups} not earned by the {rx + tx} messages"
    return None


def check_evidence(output: str, msix: bool = False):
    """Returns (problem, counts) where counts are the kernel's rx/tx/answered."""
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}", None
    begin, problem = one(BEGIN, output, "BEGIN")
    if problem:
        return problem, None
    device, problem = one(DEVICE, output, "DEVICE")
    if problem:
        return problem, None
    ok, problem = one(OK, output, "OK")
    if problem:
        return problem, None
    lines = [begin, device, ok]
    if msix:
        interrupts, problem = one(MSIX, output, "MSIX")
        if problem:
            return problem, None
        problem = check_msix(interrupts)
        if problem:
            return problem, None
        lines.insert(2, interrupts)
    elif "WOLFOS_VIRTIO_NET_MSIX" in output:
        return "an MSI-X line from the polling flavor", None
    if (begin.group(3), begin.group(4)) != ("0x1af4", "0x1041"):
        return "the function is not a modern virtio-net device (1af4:1041)", None
    base = int(begin.group(6), 16)
    if base == 0 or base % 4096:
        return "the BAR is not an assigned page-aligned address", None
    offsets = [int(begin.group(i), 16) for i in (7, 8, 10, 11)]
    if len(set(offsets)) != 4:
        return "two structures share an offset", None
    if device.group(1) != mac_text(GUEST_MAC):
        return f"MAC {device.group(1)}, want {mac_text(GUEST_MAC)} from the QEMU command line", None
    offered, accepted = int(device.group(2), 16), int(device.group(3), 16)
    if offered & (VERSION_1 | NET_MAC) != VERSION_1 | NET_MAC:
        return "the device does not offer VERSION_1 and MAC", None
    if offered & ACCESS_PLATFORM:
        return "the device offers ACCESS_PLATFORM, which this proof must refuse", None
    if accepted != VERSION_1 | NET_MAC:
        return f"accepted features {device.group(3)}, want VERSION_1 and MAC only", None
    if int(device.group(4)) < 2:
        return "fewer than two queues", None
    if int(device.group(7)) != QUEUE_SIZE:
        return f"queue size {device.group(7)}, want {QUEUE_SIZE}", None
    if min(int(device.group(5)), int(device.group(6))) < QUEUE_SIZE:
        return "the device's queues are smaller than the proof's", None
    if ok.group(1) != mac_text(GATEWAY_MAC):
        return f"gateway {ok.group(1)}, want QEMU's {mac_text(GATEWAY_MAC)}", None
    if int(ok.group(2)) != PINGS:
        return f"{ok.group(2)} ping replies, want {PINGS}", None
    if (int(ok.group(3)), int(ok.group(4))) != (DATAGRAMS, DATAGRAMS):
        return f"{ok.group(4)} of {ok.group(3)} datagrams answered, want {DATAGRAMS}", None
    if int(ok.group(5)) != BATCH:
        return f"batch {ok.group(5)}, want {BATCH}", None
    rx, tx, answered = (int(ok.group(i)) for i in (6, 7, 8))
    if int(ok.group(10)) != 0:
        return f"{ok.group(10)} received frames dropped as malformed", None
    if tx != 1 + PINGS + DATAGRAMS + answered:
        return f"tx_frames={tx} does not match the ARP request, pings, datagrams and answers", None
    if rx < 1 + PINGS + DATAGRAMS:
        return f"rx_frames={rx}, fewer than the replies needed", None
    if rx < 3 * QUEUE_SIZE:
        return "the receive ring did not wrap", None
    if not 1 <= int(ok.group(11)) <= BATCH:
        return f"max_tx_in_flight={ok.group(11)} outside 1..{BATCH}", None
    order = [m.start() for m in lines]
    boot = output.find("WOLFOS_BOOT_OK")
    if order != sorted(order) or boot < order[-1]:
        return "lines out of order or WOLFOS_BOOT_OK missing after the proof", None
    return None, {"rx": rx, "tx": tx, "answered": answered}


def frames_from_pcap(data: bytes):
    if len(data) < 24:
        raise ValueError("capture shorter than its header")
    magic = struct.unpack_from("<I", data, 0)[0]
    if magic == 0xA1B2C3D4:
        endian = "<"
    elif magic == 0xD4C3B2A1:
        endian = ">"
    else:
        raise ValueError("not a pcap capture")
    if struct.unpack_from(endian + "I", data, 20)[0] != 1:
        raise ValueError("capture is not Ethernet")
    frames, at = [], 24
    while at < len(data):
        if at + 16 > len(data):
            raise ValueError("truncated record header")
        included, original = struct.unpack_from(endian + "II", data, at + 8)
        at += 16
        if included != original or at + included > len(data):
            raise ValueError("truncated frame in capture")
        frames.append(data[at:at + included])
        at += included
    return frames


def ones_complement(data: bytes) -> int:
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total >> 16:
        total = (total & 0xFFFF) + (total >> 16)
    return total


def parse_ipv4(frame: bytes):
    """(source, destination, protocol, payload) of a valid IPv4 frame, else None."""
    if len(frame) < 34 or frame[12:14] != b"\x08\x00":
        return None
    header = frame[14:34]
    if header[0] != 0x45 or ones_complement(header) != 0xFFFF:
        return None
    total = struct.unpack("!H", header[2:4])[0]
    if total < 20 or 14 + total > len(frame):
        return None
    return header[12:16], header[16:20], header[9], frame[34:14 + total]


def classify(frame: bytes):
    """A short description of a frame of this proof, or None."""
    if len(frame) < 14:
        return None
    if frame[12:14] == b"\x08\x06" and len(frame) >= 42:
        arp = frame[14:42]
        if arp[:6] != b"\x00\x01\x08\x00\x06\x04":
            return None
        op = struct.unpack("!H", arp[6:8])[0]
        return ("arp", op, arp[8:14], arp[14:18], arp[24:28])
    ip = parse_ipv4(frame)
    if ip is None:
        return None
    source, destination, protocol, payload = ip
    if protocol == 1:
        if len(payload) < 8 or ones_complement(payload) != 0xFFFF:
            return None
        kind, identifier, sequence = payload[0], *struct.unpack("!HH", payload[4:8])
        return ("icmp", kind, source, destination, identifier, sequence, payload[8:])
    if protocol == 17:
        if len(payload) < 8:
            return None
        sport, dport, length, checksum = struct.unpack("!HHHH", payload[:8])
        if length != len(payload):
            return None
        if checksum:
            pseudo = source + destination + struct.pack("!BBH", 0, 17, length)
            if ones_complement(pseudo + payload) != 0xFFFF:
                return None
        return ("udp", source, destination, sport, dport, payload[8:])
    return None


def check_capture(frames, counts, received):
    sent = [f for f in frames if f[6:12] == GUEST_MAC]
    # QEMU starts virtio-net promiscuous, so every frame the network
    # sends reaches the guest.
    delivered = [f for f in frames if f[6:12] != GUEST_MAC]
    if len(sent) != counts["tx"]:
        return f"capture holds {len(sent)} frames from the guest, the kernel sent {counts['tx']}"
    if len(delivered) != counts["rx"]:
        return f"capture holds {len(delivered)} frames to the guest, the kernel received {counts['rx']}"
    out = [classify(f) for f in sent]
    if any(item is None for item in out):
        return "a frame from the guest is malformed or has a bad checksum"
    first = out[0]
    if sent[0][0:6] != BROADCAST or first != ("arp", 1, GUEST_MAC, GUEST_IP, GATEWAY_IP):
        return "the guest's first frame is not its ARP request for the gateway"
    pings = [o for o in out if o[0] == "icmp" and o[1] == 8]
    want_pings = [("icmp", 8, GUEST_IP, GATEWAY_IP, PING_ID, n, PING_DATA) for n in range(1, PINGS + 1)]
    if pings != want_pings:
        return "the guest's echo requests are not the four expected"
    datagrams = [o for o in out if o[0] == "udp"]
    want = [("udp", GUEST_IP, GATEWAY_IP, LOCAL_PORT, ECHO_PORT, request(n)) for n in range(DATAGRAMS)]
    if datagrams != want:
        return "the guest's datagrams are not the 24 expected, in order"
    for frame, item in zip(sent, out):
        if item[0] in ("icmp", "udp") and frame[0:6] != GATEWAY_MAC:
            return "an IPv4 frame from the guest is not addressed to the gateway's MAC"
    answers = len(out) - 1 - PINGS - DATAGRAMS
    if answers != counts["answered"]:
        return f"{answers} answers from the guest in the capture, the kernel says {counts['answered']}"
    back = [classify(f) for f in delivered]
    if not any(b == ("arp", 2, GATEWAY_MAC, GATEWAY_IP, GUEST_IP) for b in back):
        return "no ARP reply from the gateway reached the guest"
    replies = [b for b in back if b and b[0] == "icmp" and b[1] == 0]
    if sorted(r[5] for r in replies if r[4] == PING_ID and r[6] == PING_DATA) != list(range(1, PINGS + 1)):
        return "the four echo replies did not reach the guest"
    echoes = sorted(b[5] for b in back if b and b[0] == "udp" and b[3:5] == (ECHO_PORT, LOCAL_PORT))
    if echoes != sorted(reply(n) for n in range(DATAGRAMS)):
        return "the 24 echo answers did not reach the guest"
    if received != [request(n) for n in range(DATAGRAMS)]:
        return f"the echo server received {len(received)} datagrams, not the 24 expected in order"
    return None


class EchoServer:
    def __init__(self):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", ECHO_PORT))
        self.sock.settimeout(0.2)
        self.received = []
        self.stopping = threading.Event()
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def serve(self):
        while not self.stopping.is_set():
            try:
                data, peer = self.sock.recvfrom(2048)
            except socket.timeout:
                continue
            self.received.append(data)
            self.sock.sendto(b"ECHO:" + data, peer)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join()
        self.sock.close()


def run(iso: Path, msix: bool = False) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-virtio-net-") as tmp:
        serial = Path(tmp) / "serial.log"
        capture = Path(tmp) / "net.pcap"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
            "-vga", "std", "-cdrom", str(iso.resolve()), "-boot", "d",
            "-serial", f"file:{serial}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-nic", "none",
            "-netdev", "user,id=n0,ipv6=off",
            "-device", f"virtio-net-pci,disable-legacy=on,netdev=n0,mac={mac_text(GUEST_MAC)}",
            "-object", f"filter-dump,id=d0,netdev=n0,file={capture}",
        ]
        try:
            with EchoServer() as server:
                result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
                received = list(server.received)
        except OSError as error:
            print(f"FAIL: could not start the echo server or QEMU: {error}")
            return False
        except subprocess.TimeoutExpired:
            print("FAIL: virtio-net smoke timed out")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem, counts = check_evidence(output, msix)
        if problem is None and result.returncode != 33:
            problem = f"QEMU exit {result.returncode}, expected 33"
        if problem is None:
            try:
                frames = frames_from_pcap(capture.read_bytes())
            except (OSError, ValueError) as error:
                problem = f"capture unreadable: {error}"
            else:
                problem = check_capture(frames, counts, received)
        if problem is not None:
            print(f"FAIL: {problem}")
            print(result.stderr.decode(errors="replace"))
            return False
        how = "driven by MSI-X messages, " if msix else ""
        print(
            f"PASS: WolfOS's virtio-net path, {how}negotiated VERSION_1 and MAC with QEMU's modern "
            "virtio-net device, learned the gateway by ARP, had 4 pings answered and 24 UDP "
            "datagrams echoed by the host, all confirmed in QEMU's packet capture, then reset "
            "the device and returned its frames"
        )
        return True


def main() -> int:
    args = sys.argv[1:]
    msix = args[:1] == ["--msix"]
    if msix:
        args = args[1:]
    if len(args) != 1 or not Path(args[0]).is_file():
        print("Usage: qemu_virtio_net_smoke.py [--msix] ISO")
        return 2
    return 0 if run(Path(args[0]), msix) else 1


if __name__ == "__main__":
    sys.exit(main())
