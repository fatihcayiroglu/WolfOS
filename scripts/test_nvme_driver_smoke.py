#!/usr/bin/env python3
import unittest

from nvme_driver_smoke import (
    IMAGE_BYTES, PAGE, TAG_FIRST, TAG_LAST, TAG_WRITE, check_evidence, check_image,
    make_image, pattern,
)


def log(vendor="0x1b36", device="0x0010", serial="wolfos-nvme0", model="QEMU NVMe Ctrl",
        blocks=2048, block_bytes=512, per_page=8, tail=2040, write=8, batch=4,
        status="0x80", ring=35, wraps=2, admin=6, io=45, extra="", boot=True):
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        f"WOLFOS_NVME_BEGIN bdf=00:04.0 vendor={vendor} device={device} bar0=0xfebd0000 "
        "bus_master_was_on=1",
        f'WOLFOS_NVME_IDENTIFY version=0x00010400 pci_vendor=0x1b36 subsystem_vendor=0x1af4 '
        f'serial="{serial}" model="{model}" firmware="8.2.2" namespaces=256 mdts=7',
        f"WOLFOS_NVME_NAMESPACE nsid=1 blocks={blocks} block_bytes={block_bytes} "
        f"blocks_per_page={per_page}",
        f"WOLFOS_NVME_OK controller_was_enabled=1 read_first=1 read_last=1 tail_lba={tail} "
        f"write_lba={write} flush=1 write_readback=1 batch_depth={batch} "
        f"out_of_range_status={status} out_of_range_dma=0 ring_reads={ring} io_wraps={wraps} "
        f"admin_commands={admin} io_commands={io} shutdown=1 disabled=1 bus_master_left=0 "
        "frames_returned=1 unmapped=1",
    ]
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
        self.assertIsNone(check_evidence(log(wraps=3)))

    def test_markers_and_repeats(self):
        self.rejected(log(extra="WOLFOS_NVME_ERROR reason=command_timeout"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log() + log())

    def test_device_identity(self):
        self.rejected(log(vendor="0x8086"))
        self.rejected(log(device="0x0011"))
        self.rejected(log(serial="other"))
        self.rejected(log(model="Fake Ctrl"))

    def test_namespace_and_lbas(self):
        self.rejected(log(blocks=4096))
        self.rejected(log(block_bytes=4096, per_page=8))
        self.rejected(log(tail=2032))
        self.rejected(log(write=16))
        self.assertIsNone(check_evidence(log(blocks=256, block_bytes=4096, per_page=1,
                                             tail=255, write=1)))

    def test_operations(self):
        self.rejected(log(batch=1))
        self.rejected(log(status="0x0"))
        self.rejected(log(ring=10))
        self.rejected(log(wraps=1))
        self.rejected(log(admin=5))
        self.rejected(log(io=44))


class ImageTests(unittest.TestCase):
    def test_pattern_matches_the_kernel(self):
        # nvme_layout::tests::pattern_is_tagged_seeded_and_distinct
        self.assertEqual(list(pattern(TAG_FIRST, 0)[24:28]), [81, 156, 15, 147])
        self.assertNotEqual(pattern(TAG_FIRST, 0)[24:], pattern(TAG_FIRST, 1)[24:])
        self.assertEqual(len(pattern(TAG_WRITE, 8)), PAGE)

    def test_image_layout(self):
        image = make_image()
        self.assertEqual(len(image), IMAGE_BYTES)
        self.assertEqual(image[:PAGE], pattern(TAG_FIRST, 0))
        self.assertEqual(image[-PAGE:], pattern(TAG_LAST, 2040))
        self.assertEqual(image[PAGE], 0xA5)

    def test_written_page_and_nothing_else(self):
        before = make_image()
        after = bytearray(before)
        after[PAGE:2 * PAGE] = pattern(TAG_WRITE, 8)
        self.assertIsNone(check_image(before, bytes(after), 8, 512))
        self.assertIsNotNone(check_image(before, before, 8, 512))
        stray = bytearray(after)
        stray[5 * PAGE] ^= 1
        self.assertIsNotNone(check_image(before, bytes(stray), 8, 512))
        self.assertIsNotNone(check_image(before, bytes(after[:-1]), 8, 512))


if __name__ == "__main__":
    unittest.main()
