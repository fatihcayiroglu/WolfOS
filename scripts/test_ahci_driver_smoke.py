#!/usr/bin/env python3
import unittest

from ahci_driver_smoke import (
    COMMANDS, IMAGE_BYTES, PAGE, SECTORS, TAG_FIRST, TAG_LAST, TAG_WRITE, check_evidence, check_image,
    make_image,
)
from nvme_driver_smoke import pattern


def log(bdf="00:1f.2", vendor="0x8086", device="0x2922", abar="0xfebd5000", version="0x00010000",
        ports=6, slots=32, implemented="0x3f", disk_port=0, atapi=1, serial="wolfos-ahci0",
        model="QEMU HARDDISK", sectors=2048, sector_bytes=512, tail=2040, write=8, batch=4,
        status="0x41", error="0x04", reads=35, used=16, commands=46, extra="", boot=True):
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        f"WOLFOS_AHCI_BEGIN bdf={bdf} vendor={vendor} device={device} abar={abar} bus_master_was_on=1",
        f"WOLFOS_AHCI_HBA version={version} ports={ports} slots={slots} s64a=1 implemented={implemented} "
        f"disk_port={disk_port} atapi_ports={atapi}",
        f'WOLFOS_AHCI_IDENTIFY serial="{serial}" model="{model}" firmware="2.5+" sectors={sectors} '
        f"sector_bytes={sector_bytes}",
        f"WOLFOS_AHCI_OK hba_reset=1 read_first=1 read_last=1 tail_lba={tail} write_lba={write} flush=1 "
        f"write_readback=1 batch_depth={batch} out_of_range_status={status} out_of_range_error={error} "
        f"out_of_range_dma=0 recovered=1 slot_reads={reads} slots_used={used} commands={commands} stopped=1 "
        "bus_master_left=0 frames_returned=1 unmapped=1",
    ]
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output))

    def test_the_log_qemu_gave(self):
        self.assertIsNone(check_evidence(log()))
        self.assertEqual(COMMANDS, 46)
        # IDNF is as much a refusal as ABRT.
        self.assertIsNone(check_evidence(log(status="0x51", error="0x10")))

    def test_markers_repeats_and_order(self):
        self.rejected(log(extra="WOLFOS_AHCI_ERROR reason=no_sata_disk"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log() + log())
        good = log().splitlines()
        self.rejected("\n".join([good[0], good[2], good[1]] + good[3:]) + "\n")

    def test_the_controller_and_its_ports(self):
        for change in ({"bdf": "00:03.0"}, {"vendor": "0x1af4"}, {"device": "0x2829"},
                       {"abar": "0xfebd5800"}, {"abar": "0x0"}, {"version": "0x00000905"},
                       {"ports": 4}, {"implemented": "0x1f"}, {"slots": 16},
                       {"disk_port": 2}, {"atapi": 0}):
            self.rejected(log(**change))

    def test_the_disk(self):
        for change in ({"serial": "other"}, {"model": "QEMU DVD-ROM"}, {"sectors": 4096},
                       {"sector_bytes": 4096}, {"tail": 2032}, {"write": 16}):
            self.rejected(log(**change))

    def test_the_work_done(self):
        for change in ({"batch": 1}, {"status": "0x40"}, {"error": "0x00"}, {"reads": 34},
                       {"used": 8}, {"commands": 45}):
            self.rejected(log(**change))


class ImageTests(unittest.TestCase):
    def test_the_image_holds_both_patterns(self):
        image = make_image()
        self.assertEqual(len(image), IMAGE_BYTES)
        self.assertEqual(image[:PAGE], pattern(TAG_FIRST, 0))
        self.assertEqual(image[-PAGE:], pattern(TAG_LAST, SECTORS - 8))
        self.assertTrue(all(b == 0xA5 for b in image[PAGE:-PAGE]))

    def test_only_the_written_page_may_change(self):
        before = make_image()
        after = bytearray(before)
        after[8 * 512:8 * 512 + PAGE] = pattern(TAG_WRITE, 8)
        self.assertIsNone(check_image(before, bytes(after), 8))
        self.assertIsNotNone(check_image(before, before, 8))
        stray = bytearray(after)
        stray[-1] ^= 1
        self.assertIsNotNone(check_image(before, bytes(stray), 8))
        self.assertIsNotNone(check_image(before, bytes(after[:-1]), 8))


if __name__ == "__main__":
    unittest.main()
