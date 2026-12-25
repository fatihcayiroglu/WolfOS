#!/usr/bin/env python3
import unittest

from ahci_wolffs_smoke import FIRST, IMAGE_BYTES, MAGIC, SECOND, SECTOR, check_boot, check_image, contents


def log(boot=1, generation=4, files=3, checked=0, reads=16, writes=17, flushes=8, commands=None,
        vendor="0x8086", disk_port=0, serial="wolfos-ahci0", extra="", ok=True):
    if commands is None:
        commands = 1 + reads + writes + flushes
    lines = [
        f"WOLFOS_AHCI_BEGIN bdf=00:1f.2 vendor={vendor} device=0x2922 abar=0xfebd5000 bus_master_was_on=1",
        f"WOLFOS_AHCI_HBA version=0x00010000 ports=6 slots=32 s64a=1 implemented=0x3f disk_port={disk_port} "
        "atapi_ports=1",
        f'WOLFOS_AHCI_IDENTIFY serial="{serial}" model="QEMU HARDDISK" firmware="2.5+" sectors=2048 '
        "sector_bytes=512",
        f"WOLFOS_AHCI_WOLFFS boot={boot} generation={generation} files={files} checked={checked} reads={reads} "
        f"writes={writes} flushes={flushes} commands={commands} stopped=1",
    ]
    if extra:
        lines.append(extra)
    if ok:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


def image(files):
    disk = bytearray(IMAGE_BYTES)
    disk[:len(MAGIC)] = MAGIC
    at = 8 * SECTOR
    for _, size, seed in files:
        disk[at:at + size] = contents(size, seed)
        at += -(-size // SECTOR) * SECTOR
    return bytes(disk)


class BootTests(unittest.TestCase):
    def test_three_boots(self):
        self.assertEqual(check_boot(log(), 1, 0), (4, None))
        self.assertEqual(check_boot(log(boot=2, generation=10, checked=3), 2, 4), (10, None))
        self.assertEqual(check_boot(log(boot=3, generation=10, checked=3, writes=0, flushes=0), 3, 10), (10, None))

    def test_each_boot_must_do_its_part(self):
        for output, boot, last in (
            (log(boot=2), 1, 0),
            (log(checked=3), 1, 0),
            (log(files=2), 1, 0),
            (log(boot=2, generation=4, checked=3), 2, 4),
            (log(boot=2, generation=10, checked=3, writes=0), 2, 4),
            (log(boot=3, generation=11, checked=3, writes=0, flushes=0), 3, 10),
            (log(boot=3, generation=10, checked=3, writes=1, flushes=1), 3, 10),
            (log(commands=10), 1, 0),
            (log(vendor="0x1af4"), 1, 0),
            (log(disk_port=1), 1, 0),
            (log(serial="other"), 1, 0),
            (log(extra="WOLFOS_AHCI_COMMAND_REFUSED command=0x35 lba=9 is=0x40000001 tfd=0x0451 moved=0"), 1, 0),
            (log(ok=False), 1, 0),
            (log() + log(), 1, 0),
        ):
            self.assertIsNotNone(check_boot(output, boot, last)[1], msg=output)


class ImageTests(unittest.TestCase):
    def test_every_file_must_be_on_the_disk_in_whole_blocks(self):
        self.assertIsNone(check_image(image(FIRST), FIRST))
        self.assertIsNone(check_image(image(SECOND), SECOND))
        self.assertIsNotNone(check_image(image(FIRST), SECOND))
        self.assertIsNotNone(check_image(image(FIRST)[:-1], FIRST))
        blank = bytearray(image(FIRST))
        blank[:len(MAGIC)] = bytes(len(MAGIC))
        self.assertIsNotNone(check_image(bytes(blank), FIRST))
        # A file moved half a block is not in whole blocks.
        shifted = bytearray(IMAGE_BYTES)
        shifted[:len(MAGIC)] = MAGIC
        shifted[8 * SECTOR + 256:8 * SECTOR + 256 + 1500] = contents(1500, 2)
        self.assertIsNotNone(check_image(bytes(shifted), (("b", 1500, 2),)))


if __name__ == "__main__":
    unittest.main()
