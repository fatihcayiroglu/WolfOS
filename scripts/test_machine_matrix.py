"""Host tests for the machine matrix and the live USB smoke (ADR-0600)."""
import struct
import unittest

import live_usb_smoke
import machine_matrix


class ForeignDisk(unittest.TestCase):
    def test_looks_like_a_gpt_disk_with_ntfs(self):
        disk = live_usb_smoke.foreign_disk(1)
        self.assertEqual(len(disk), live_usb_smoke.DISK_BYTES)
        self.assertEqual(disk[450], 0xEE)
        self.assertEqual(disk[510:512], b"\x55\xaa")
        self.assertEqual(disk[512:520], b"EFI PART")
        self.assertEqual(disk[(1 << 20) + 3:(1 << 20) + 11], b"NTFS    ")
        self.assertEqual(struct.unpack("<I", disk[458:462])[0], len(disk) // 512 - 1)

    def test_two_disks_differ_and_repeat(self):
        self.assertNotEqual(live_usb_smoke.foreign_disk(1), live_usb_smoke.foreign_disk(2))
        self.assertEqual(live_usb_smoke.foreign_disk(3), live_usb_smoke.foreign_disk(3))


class Controllers(unittest.TestCase):
    ATTACHED = ("WOLFOS_DEVICE_ATTACHED name=nvme bdf=00:04.0 sid=0x0020\n"
                "WOLFOS_DEVICE_ATTACHED name=xhci bdf=00:02.0 sid=0x0010\n")

    def test_with_the_unit_the_disk_and_the_usb_host_are_driven(self):
        self.assertIsNone(live_usb_smoke.controllers_wrong(True, self.ATTACHED))
        self.assertIn("attached", live_usb_smoke.controllers_wrong(True, self.ATTACHED.splitlines()[0]))

    def test_without_the_unit_nothing_is_driven(self):
        self.assertIsNone(live_usb_smoke.controllers_wrong(False, "WOLFOS_DEVICES_NOT_USED reason=x\n"))
        self.assertIsNotNone(live_usb_smoke.controllers_wrong(False, ""))
        self.assertIsNotNone(live_usb_smoke.controllers_wrong(False, "WOLFOS_DEVICES_NOT_USED\n" + self.ATTACHED))


class Matrix(unittest.TestCase):
    def test_machine_line(self):
        line = ('WOLFOS_MACHINE firmware=uefi cpu=intel hypervisor=vmware keyboard=ps2 pointer=ps2 '
                'iommu=none_in_virtual_machine iommu_detail=vmware maker="VMware, Inc." product="VMware7,1"')
        match = machine_matrix.MACHINE.match(line)
        self.assertIsNotNone(match)
        self.assertEqual(match.group(8), "VMware, Inc.")
        self.assertIsNone(machine_matrix.MACHINE.match(line.replace("keyboard=ps2", "keyboard=")))

    def test_build_line(self):
        match = machine_matrix.BUILD.match("WOLFOS_BUILD commit=22a874444b14+changes clock=none disks=ram_or_legacy_ide")
        self.assertEqual(match.groups(), ("22a874444b14+changes", "none", "ram_or_legacy_ide"))
        self.assertEqual(machine_matrix.BUILD.match("WOLFOS_BUILD commit=unknown clock=hpet disks=live")[2], "hpet")
        self.assertIsNone(machine_matrix.BUILD.match("WOLFOS_BUILD commit=abc clock= disks=live"))

    def test_every_machine_has_a_name_and_a_known_expectation(self):
        names = [m.name for m in machine_matrix.MACHINES]
        self.assertEqual(len(names), len(set(names)))
        for machine in machine_matrix.MACHINES:
            self.assertIn(machine.keyboard, ("ps2", "usb", "none"))
            self.assertIn(machine.iommu, ("usable", "none_in_virtual_machine", "off_or_absent", "not_supported"))
            # Only a machine with a unit may expect controllers to be driven.
            self.assertTrue(machine.iommu == "usable" or not machine.attached)

    def test_laptop_dmar_structures_fill_the_body(self):
        body = machine_matrix.laptop_dmar()
        at, kinds = 12, []
        while at < len(body):
            kind, length = struct.unpack_from("<HH", body, at)
            kinds.append(kind)
            self.assertGreaterEqual(length, 16)
            at += length
        self.assertEqual(at, len(body))
        self.assertEqual(kinds, [0, 0, 1, 1])

    def test_table_says_what_it_is_not(self):
        row = {"stands_for": "VMware", "firmware": "bios", "display": "1024x768", "keyboard": "ps2",
               "pointer": "ps2", "iommu": "none_in_virtual_machine", "iommu_detail": "qemu-tcg",
               "attached": [], "terminal": True, "poweroff": True}
        table = machine_matrix.table([row])
        self.assertIn("QEMU, not the real one", table)
        self.assertIn("| VMware | bios | 1024x768 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |", table)


if __name__ == "__main__":
    unittest.main()
