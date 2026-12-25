#!/usr/bin/env python3
import unittest

from xhci_storage_smoke import BLOCK, BLOCKS, TAG_FIRST, TAG_LAST, TAG_WRITE, block_pattern, check_evidence, check_image, make_image


def log(port=1, slot=1, speed="super", if_class="0x08", if_subclass="0x06", if_protocol="0x50", s_port=1,
        evaluated=0, dci_in=3, dci_out=4, max_packet=1024, vendor="QEMU", product="QEMU HARDDISK", removable=0,
        blocks=BLOCKS, block_bytes=BLOCK, tries=1, sense="0x00/0x00/0x00", commands=7, wraps=1,
        connected=1, extra="", boot=True):
    lines = [
        f"WOLFOS_XHCI_DEVICE port={port} slot={slot} address={slot} slot_state=addressed ep0=running speed={speed} "
        f"max_packet0=9 usb=0x0300 class=0x00 vendor=0x46f4 product=0x0001 release=0x0000 configurations=1 config=1 "
        f"interfaces=1 total=44 if_class={if_class} if_subclass={if_subclass} if_protocol={if_protocol} hid=0 "
        "endpoint=0x81 type=bulk ep_max_packet=1024 interval=0 transfers=4 disabled=1",
        f'WOLFOS_XHCI_STORAGE port={s_port} slot={slot} protocol=bulk-only ep0_evaluated={evaluated} dci_in={dci_in} '
        f'dci_out={dci_out} max_packet={max_packet} vendor="{vendor}" product="{product}" revision="2.5+" '
        f"removable={removable} blocks={blocks} block_bytes={block_bytes} unit_ready_tries={tries} sense={sense} "
        f"read_first=1 read_last=1 write_lba=1 write_readback=1 commands={commands} in_ring_wraps={wraps}",
        f"WOLFOS_XHCI_OK ports_connected={connected} events=99 stopped=1 registers_cleared=1 bus_master_left=0 "
        "frames_returned=1 unmapped=1",
    ]
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class EvidenceTests(unittest.TestCase):
    def rejected(self, **change):
        self.assertIsNotNone(check_evidence(log(**change)), msg=change)

    def test_the_log_qemu_gave(self):
        self.assertIsNone(check_evidence(log()))
        # A unit attention first: one REQUEST SENSE, then ready.
        self.assertIsNone(check_evidence(log(tries=2, sense="0x06/0x29/0x00", commands=9)))

    def test_the_device_and_its_endpoints(self):
        for change in ({"speed": "high"}, {"port": 5, "s_port": 5}, {"if_class": "0x03"}, {"if_protocol": "0x62"},
                       {"s_port": 2}, {"evaluated": 1}, {"dci_in": 4, "dci_out": 3}, {"max_packet": 512},
                       {"vendor": "WOLF"}, {"removable": 1}, {"blocks": 4096}, {"block_bytes": 4096},
                       {"tries": 4, "commands": 13}, {"sense": "0x06/0x29/0x00"}, {"commands": 8},
                       {"wraps": 0}, {"connected": 2}, {"extra": "WOLFOS_XHCI_ERROR reason=x"}, {"boot": False}):
            self.rejected(**change)

    def test_order(self):
        lines = log().splitlines()
        self.assertIsNotNone(check_evidence("\n".join([lines[1], lines[0]] + lines[2:]) + "\n"))


class ImageTests(unittest.TestCase):
    def test_only_the_second_block_may_change(self):
        before = make_image()
        self.assertEqual(before[:BLOCK], block_pattern(TAG_FIRST, 0))
        self.assertEqual(before[-BLOCK:], block_pattern(TAG_LAST, BLOCKS - 1))
        after = bytearray(before)
        after[BLOCK:2 * BLOCK] = block_pattern(TAG_WRITE, 1)
        self.assertIsNone(check_image(before, bytes(after)))
        self.assertIsNotNone(check_image(before, before))
        stray = bytearray(after)
        stray[5 * BLOCK] ^= 1
        self.assertIsNotNone(check_image(before, bytes(stray)))


if __name__ == "__main__":
    unittest.main()
