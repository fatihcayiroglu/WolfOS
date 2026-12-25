#!/usr/bin/env python3
import unittest

from xhci_hotplug_smoke import check_hotplug

# The lines QEMU 8.2 gave.
REAL = [
    'WOLFOS_XHCI_BEGIN bdf=00:03.0 vendor=0x1b36 device=0x000d bar0=0xfebd4000 bus_master_was_on=1',
    'WOLFOS_XHCI_HOTPLUG stage=detach port=1',
    'WOLFOS_XHCI_HOTPLUG stage=attach port=1',
    'WOLFOS_XHCI_STORAGE port=1 slot=1 protocol=bulk-only ep0_evaluated=0 dci_in=3 dci_out=4 max_packet=1024 vendor="QEMU" product="QEMU HARDDISK" revision="2.5+" removable=0 blocks=2048 block_bytes=512 unit_ready_tries=2 sense=0x06/0x29/0x00 read_first=1 read_last=1 write_lba=1 write_readback=1 commands=9 in_ring_wraps=2',
    'WOLFOS_XHCI_HOTPLUG_OK port=1 detached=1 attached=1 speed=super first_slot=1 slot=1 reenumerated=1 storage=1',
    'WOLFOS_XHCI_CAPS version=0x0100 caplength=0x40 slots=64 interrupters=16 ports=8 erst_max=1 scratchpad=0 ac64=1 context_bytes=32 runtime=0x1000 doorbell=0x2000',
    'WOLFOS_XHCI_PROTOCOLS usb3=1-4 usb2=5-8 legacy_support=0 bios_handoff=0',
    'WOLFOS_XHCI_RESET was_running=1 halted=1 reset=1 cnr=0 pagesize=4096 max_slots_enabled=8',
    'WOLFOS_XHCI_COMMANDS noop=20 command_ring_entries=8 command_wraps=3 event_ring_entries=16 event_wraps=1 enabled_slot=1 enable_slot_cc=1 disable_slot_cc=1 not_enabled_slot=2 not_enabled_cc=11',
    'WOLFOS_XHCI_PORT port=1 protocol=usb3 speed=super enabled_before=1 reset=0 event_port=0 enabled_after=1 link_after=0',
    'WOLFOS_XHCI_DEVICE port=1 slot=1 address=1 slot_state=addressed ep0=running speed=super max_packet0=9 usb=0x0300 class=0x00 vendor=0x46f4 product=0x0001 release=0x0000 configurations=1 config=1 interfaces=1 total=44 if_class=0x08 if_subclass=0x06 if_protocol=0x50 hid=0 endpoint=0x81 type=bulk ep_max_packet=1024 interval=0 transfers=4 disabled=1',
    'WOLFOS_XHCI_STORAGE port=1 slot=1 protocol=bulk-only ep0_evaluated=0 dci_in=3 dci_out=4 max_packet=1024 vendor="QEMU" product="QEMU HARDDISK" revision="2.5+" removable=0 blocks=2048 block_bytes=512 unit_ready_tries=1 sense=0x00/0x00/0x00 read_first=1 read_last=1 write_lba=1 write_readback=1 commands=7 in_ring_wraps=1',
    'WOLFOS_XHCI_OK ports_connected=1 events=23 stopped=1 registers_cleared=1 bus_master_left=0 frames_returned=1 unmapped=1',
    'WOLFOS_BOOT_OK',
]


def log(change=None, drop=None):
    lines = list(REAL)
    if change:
        lines = [line.replace(*change) for line in lines]
    if drop:
        lines = [line for line in lines if not line.startswith(drop)]
    return "\n".join(lines) + "\n"


class HotplugTests(unittest.TestCase):
    def test_the_real_log(self):
        self.assertIsNone(check_hotplug(log()))

    def test_both_events_and_the_second_configuration_are_required(self):
        for drop in ("WOLFOS_XHCI_HOTPLUG stage=detach", "WOLFOS_XHCI_HOTPLUG stage=attach", "WOLFOS_XHCI_HOTPLUG_OK",
                     "WOLFOS_BOOT_OK"):
            self.assertIsNotNone(check_hotplug(log(drop=drop)), msg=drop)
        for change in (("detached=1", "detached=0"), ("reenumerated=1", "reenumerated=0"),
                       ("speed=super first", "speed=high first"), ("blocks=2048", "blocks=4096"),
                       ("unit_ready_tries=2", "unit_ready_tries=1")):
            self.assertIsNotNone(check_hotplug(log(change)), msg=change)
        swapped = list(REAL)
        d = next(i for i, l in enumerate(swapped) if l.endswith("stage=detach port=1"))
        swapped[d], swapped[d + 1] = swapped[d + 1], swapped[d]
        self.assertIsNotNone(check_hotplug("\n".join(swapped) + "\n"))


if __name__ == "__main__":
    unittest.main()
