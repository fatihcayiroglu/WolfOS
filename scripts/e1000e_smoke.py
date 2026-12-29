#!/usr/bin/env python3
"""WolfOS's Intel 82574L Ethernet driver on QEMU's e1000e (ADR-0428).

The driver runs behind Intel VT-d and behind AMD-Vi, never untranslated. On
each the whole network session of the virtio-net proof runs over it, checked
against QEMU's packet capture and the servers' logs, and then its cable is
pulled and put back. Afterwards one received frame at a time is aimed at an
allowed page, at a physical address outside the domain and at a page just
revoked: the unit must refuse the last two, and the driver must go on.

This says nothing about a physical 82574L.
"""
from pathlib import Path
import re
import sys

import amdvi_driver_proof as amdvi
import vtd_driver_proof as vtd
import qemu_virtio_net_link_smoke as link
import qemu_virtio_net_smoke as net

FRAMES, REVOKED = 14, 13
RX_DESCRIPTORS = 16
# One answer each at both probe pages, then outside the domain, at the
# allowed page again and at the revoked one.
PROBE_PINGS = list(range(101, 106))
MACHINES = {
    "vtd": ["-smp", "2", "-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"],
    # The EDU revocation proof runs on the AMD-Vi unit first (ADR-0399).
    "amdvi": ["-smp", "1", "-device", "amd-iommu,intremap=on", "-device", "edu"],
}
DRIVER = re.compile(
    r"(?m)^WOLFOS_E1000E_IOMMU_DRIVER_OK controller_was_enabled=[01] mapped=(\d+) read_only=(\d+) "
    r"write_only=(\d+) read_write=(\d+) faults_during_io=0\r?$"
)
DEVICE = re.compile(
    r"(?m)^WOLFOS_E1000E_DEVICE mac=([0-9a-f:]{17}) speed=(\d+) full_duplex=([01]) rx_descriptors=(\d+) "
    r"tx_descriptors=(\d+)\r?$"
)
SESSION = net.session_patterns("E1000E", "")
STAGES = [row.replace("VIRTIO_NET", "E1000E") for row in link.STAGES]
LINK_OK = link.LINK_OK.replace("VIRTIO_NET", "E1000E")
FORBIDDEN = ("WOLFOS_E1000E_ERROR", "WOLFOS_E1000E_TEST_FAILED", "WOLFOS_E1000E_PROGRESS")


def check_driver(line):
    want = (FRAMES, 2, 10, 2)
    return None if tuple(map(int, line.groups())) == want else f"mapped frames {line.groups()}, want {want}"


PROOF = amdvi.Driver("E1000E", "e1000e", FRAMES, REVOKED, DRIVER, check_driver)
UNITS = {"vtd": vtd.check_evidence, "amdvi": amdvi.check_evidence}


def check_output(unit: str, output: str, code):
    """(problem, the session's counts) of one boot."""
    if code != 33:
        return f"QEMU exit {code}, expected 33", None
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}", None
    problem = UNITS[unit](PROOF, output)
    if problem:
        return problem, None
    device, problem = amdvi.one(DEVICE, output, "DEVICE")
    if problem:
        return problem, None
    want = (net.mac_text(net.GUEST_MAC), "1000", "1", str(RX_DESCRIPTORS), "8")
    if device.groups() != want:
        return f"device {device.groups()}, want {want}", None
    problem, found, counts = net.check_session(output, SESSION, flapped=True)
    if problem:
        return problem, None
    if counts["rx"] <= 2 * RX_DESCRIPTORS:
        return "the receive ring did not wrap twice", None
    rows = [row.rstrip("\r") for row in output.splitlines()]
    if [row for row in rows if row.startswith("WOLFOS_E1000E_LINK ")] != STAGES or rows.count(LINK_OK) != 1:
        return "the link's stages or summary are missing or wrong", None
    order = [found["entropy"].start(), output.index(LINK_OK), device.start(),
             *(found[name].start() for name in ("dhcp", "timed", "dns", "tcp", "ok")), DRIVER.search(output).start()]
    if order != sorted(order):
        return "lines out of order", None
    return None, counts


def check_wire(run, counts) -> str | None:
    """The session as the virtio-net proof checks it, then the link's return,
    the guest's word of its address to the gateway, sent unasked before the
    probes (ADR-0509), and the probes, and nothing else."""
    problem = link.check_capture(run.frames)
    if problem:
        return problem
    items = [net.classify(frame) for frame in run.frames]
    confirm = next(i for i, item in enumerate(items) if (message := net.dhcp_message(item)) is not None
                   and message[0] == 1 and 50 in message[4] and 54 not in message[4])
    # Three pings never reached the wire; the confirmation, its answer, the
    # last ping and its answer come after the session.
    counts = {**counts, "tx": counts["tx"] - 5, "rx": counts["rx"] - 2}
    problem = net.check_capture(run.frames[:confirm], counts, run.received, run.queries, run.tcp_received)
    if problem:
        return problem
    after = [(item[0], item[1], item[5]) if item and item[0] == "icmp" else item for item in items[confirm + 2:]]
    want = [("icmp", kind, sequence) for sequence in [link.AFTER, *PROBE_PINGS] for kind in (8, 0)]
    want.insert(2, ("arp", 2, net.GUEST_MAC, net.GUEST_IP, net.GATEWAY_IP))
    if after != want:
        return f"after the lease was confirmed the wire held {after}, want {want}"
    expected = [item[5] for item in net.timed_packets(counts["dns_id"], counts["dns_port"]) if item[1] == net.GUEST_IP]
    return None if run.direct == expected else "the direct DNS listener did not receive its five requests"


def main() -> int:
    isos = dict(zip(MACHINES, map(Path, sys.argv[1:])))
    if len(sys.argv) != 3 or not all(iso.is_file() for iso in isos.values()):
        print("Usage: e1000e_smoke.py VTD_ISO AMDVI_ISO")
        return 2
    # One at a time: the servers' ports are fixed.
    for unit, iso in isos.items():
        run = link.boot(iso, MACHINES[unit], "e1000e")
        print(run.output)
        problem, counts = check_output(unit, run.output, run.code)
        problem = problem or check_wire(run, counts)
        if problem:
            print(f"FAIL: {unit}: {problem}")
            return 1
        print(f"PASS: {unit}: the 82574L driver ran the whole network session translated, saw its link pulled and "
              "put back, and could not write outside its domain or to a revoked page")
    return 0


if __name__ == "__main__":
    sys.exit(main())
