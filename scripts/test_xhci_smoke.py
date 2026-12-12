#!/usr/bin/env python3
import unittest

from xhci_smoke import check_evidence, qemu_command
from pathlib import Path


def log(vendor="0x000d", caps=None, protocols="usb3=1-4 usb2=5-8 legacy_support=0 bios_handoff=0",
        pagesize=4096, max_slots=8, noop=20, cmd_wraps=3, ev_wraps=1, slot=1, enable_cc=1,
        disable_cc=1, not_enabled_cc=11, ports=((5, 0, 5), (7, 0, 7)), protocol="2",
        speed="high", link_after=0, connected=2, events=25, extra="", boot=True, swap=False):
    caps = caps or ("version=0x0100 caplength=0x40 slots=64 interrupters=16 ports=8 erst_max=1 "
                    "scratchpad=0 ac64=1 context_bytes=32 runtime=0x1000 doorbell=0x2000")
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        f"WOLFOS_XHCI_BEGIN bdf=00:02.0 vendor=0x1b36 device={vendor} bar0=0xfebf0000 "
        "bus_master_was_on=1",
        f"WOLFOS_XHCI_CAPS {caps}",
        f"WOLFOS_XHCI_PROTOCOLS {protocols}",
        f"WOLFOS_XHCI_RESET was_running=1 halted=1 reset=1 cnr=0 pagesize={pagesize} "
        f"max_slots_enabled={max_slots}",
        f"WOLFOS_XHCI_COMMANDS noop={noop} command_ring_entries=8 command_wraps={cmd_wraps} "
        f"event_ring_entries=16 event_wraps={ev_wraps} enabled_slot={slot} "
        f"enable_slot_cc={enable_cc} disable_slot_cc={disable_cc} not_enabled_slot=2 "
        f"not_enabled_cc={not_enabled_cc}",
    ]
    for port, before, event in ports:
        lines.append(
            f"WOLFOS_XHCI_PORT port={port} protocol=usb{protocol} speed={speed} "
            f"enabled_before={before} reset=1 event_port={event} enabled_after=1 "
            f"link_after={link_after}"
        )
    lines.append(
        f"WOLFOS_XHCI_OK ports_connected={connected} events={events} stopped=1 "
        "registers_cleared=1 bus_master_left=0 frames_returned=1 unmapped=1"
    )
    if swap:
        lines[2], lines[3] = lines[3], lines[2]
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output))

    def test_good_log(self):
        self.assertIsNone(check_evidence(log()))
        self.assertIsNone(check_evidence(log().replace("was_running=1", "was_running=0")))

    def test_wrong_device_or_capabilities(self):
        self.rejected(log(vendor="0x0010"))
        self.rejected(log(caps="version=0x0100 caplength=0x40 slots=64 interrupters=16 ports=8 "
                               "erst_max=1 scratchpad=2 ac64=1 context_bytes=32 runtime=0x1000 "
                               "doorbell=0x2000"))
        self.rejected(log(protocols="usb3=5-8 usb2=1-4 legacy_support=0 bios_handoff=0"))
        self.rejected(log(protocols="usb3=1-4 usb2=none legacy_support=0 bios_handoff=0"))
        self.rejected(log(pagesize=0))
        self.rejected(log(max_slots=64))

    def test_commands_and_rings(self):
        self.rejected(log(noop=19))
        self.rejected(log(cmd_wraps=2))
        self.rejected(log(ev_wraps=0))
        self.rejected(log(events=24))
        self.rejected(log(slot=2))
        self.rejected(log(enable_cc=9))
        self.rejected(log(disable_cc=11))
        # The never-enabled slot must be refused, and refused for that reason.
        self.rejected(log(not_enabled_cc=1))
        self.rejected(log(not_enabled_cc=5))

    def test_ports(self):
        self.rejected(log(ports=((5, 0, 5),), connected=1, events=24))
        self.rejected(log(ports=((5, 0, 5), (6, 0, 6))))
        self.rejected(log(ports=((5, 1, 5), (7, 0, 7))))
        self.rejected(log(ports=((5, 0, 7), (7, 0, 5))))
        self.rejected(log(ports=((5, 0, 5), (7, 0, 0))))
        self.rejected(log(protocol="3"))
        self.rejected(log(speed="full"))
        self.rejected(log(link_after=7))
        self.rejected(log(connected=3))

    def test_forbidden_order_and_boot(self):
        self.rejected(log(extra="WOLFOS_XHCI_ERROR reason=event_timeout"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log(swap=True))
        self.rejected(log() + log())
        self.rejected(log().replace(" registers_cleared=1", " registers_cleared=0"))
        self.rejected(log().replace(" frames_returned=1", " frames_returned=0"))

    def test_qemu_command_attaches_both_devices_to_the_controller(self):
        cmd = qemu_command(Path("/tmp/x.iso"), Path("/tmp/s.log"))
        joined = " ".join(cmd)
        self.assertIn("-device qemu-xhci,id=xhci", joined)
        self.assertIn("-device usb-kbd,bus=xhci.0,port=1", joined)
        self.assertIn("-device usb-tablet,bus=xhci.0,port=3", joined)
        self.assertNotIn("intel-iommu", joined)


if __name__ == "__main__":
    unittest.main()
