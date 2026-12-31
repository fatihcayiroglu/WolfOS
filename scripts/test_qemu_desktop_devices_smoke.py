import unittest

from protected_desktop_smoke import DEVICES
from qemu_desktop_devices_smoke import check_left_alone, check_used

OFF = "WOLFOS_ACPI_POWEROFF "


def log(devices):
    lines = ["WOLFOS_DEVICES_BEGIN unit=0xfed90000 version=0x10 cap=0xd2 ecap=0xf mgaw=48 fault_records=1 bus_masters_stopped=2 attached=0 te=1 ir=1"]
    for n, name in enumerate(devices):
        frames, *kinds = DEVICES[name]
        lines.append(f"WOLFOS_DEVICE_ATTACHED name={name} bdf=00:0{n + 1}.0 sid={8 * (n + 1):#06x} domain={n + 1} iova_base={0x40_0000_0000 + (n << 30):#x} "
                     f"mapped={frames} read_only={kinds[0]} write_only={kinds[1]} read_write={kinds[2]} isolation=111111 permits=1")
    lines += ["WOLFOS_DESKTOP_READY width=1280", "WOLFOS_DESKTOP_HALT"]
    for n, name in reversed(list(enumerate(devices))):
        lines.append(f"WOLFOS_DEVICE_CLOSED name={name} domain={n + 1} mappings_revoked={DEVICES[name][0]} detached=1 bus_master_left=0")
    mapped = sum(DEVICES[name][0] for name in devices)
    lines += [f"WOLFOS_DEVICES_OK served={len(devices)} iotlb_queued={2 * mapped} iotlb_register=0 iec_queued=1 iqa_latched=1 canary_intact=1 te=0 ir=0",
              "WOLFOS_DEVICES_RETURNED frames=1 unit_unmapped=1 page_tables_kept=4", OFF + "pm1a_before=0x0001"]
    return lines


class Devices(unittest.TestCase):
    ALL = ("nvme", "e1000e", "hda")

    def check(self, lines, devices=ALL):
        return check_used("\r\n".join(lines) + "\r\n", devices, OFF)

    def test_every_device_is_let_go_before_the_machine_is(self):
        good = log(self.ALL)
        self.assertIsNone(self.check(good))
        self.assertIsNone(self.check(log(("ahci",)), ("ahci",)))
        # Off before the devices were closed.
        self.assertEqual(self.check([*good[:5], good[-1], *good[5:-1]]), "evidence out of order")
        for gone in range(len(good)):
            self.assertIsNotNone(self.check(good[:gone] + good[gone + 1:]), good[gone])

    def test_an_amd_unit_has_lines_of_its_own(self):
        good = log(self.ALL)
        mapped = sum(DEVICES[name][0] for name in self.ALL)
        amd = ["WOLFOS_DEVICES_BEGIN unit=0xfed80000 family=amdvi efr=0x29d3 covered=256 blocked=256 bus_masters_stopped=2 attached=0 te=1 ir=1",
               *good[1:-3], f"WOLFOS_DEVICES_OK served=3 family=amdvi domain_flushes={2 * mapped} canary_intact=1 te=0 ir=0", *good[-2:]]
        check = lambda lines, amd: check_used("\r\n".join(lines) + "\r\n", self.ALL, OFF, amd=amd)
        self.assertIsNone(check(amd, True))
        self.assertIsNotNone(check(amd, False))
        self.assertIsNotNone(check(good, True))
        self.assertIn("mapping", check([line.replace(f"flushes={2 * mapped}", "flushes=1") for line in amd], True))

    def test_a_device_left_out_or_aimed_astray_is_no_normal_boot(self):
        good = log(self.ALL)
        for line in ("WOLFOS_DEVICE_LEFT_OUT name=hda reason=x", "WOLFOS_DEVICE_FAULT name=hda", "WOLFOS_DEVICE_OK name=hda unmapped_denied=1"):
            self.assertIn("forbidden", self.check([*good, line]))
        self.assertIn("mapping", self.check([line.replace("mappings_revoked=14", "mappings_revoked=13") for line in good]))
        self.assertIn("domain", self.check([line.replace("domain=2 iova", "domain=1 iova") for line in good]))

    def test_a_disk_left_out_is_never_attached(self):
        from qemu_desktop_devices_smoke import check_disk_left_out
        good = log(("e1000e", "hda"))
        left = "WOLFOS_DEVICE_LEFT_OUT name=nvme reason=root_port_without_acs"
        check = lambda lines, why="root_port_without_acs": check_disk_left_out("\r\n".join(lines) + "\r\n", why)
        self.assertIsNone(check([left, *good]))
        # Another device left out too (an empty SATA port) is no matter.
        self.assertIsNone(check([left, *good[:1], "WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk", *good[1:]]))
        self.assertIsNotNone(check(good))
        self.assertIsNotNone(check([left, *good], "several_of_this_kind"))
        self.assertEqual(check([*good[:1], left, *good[1:]]), "evidence out of order")
        nvme = log(("nvme",))
        self.assertIn("forbidden", check([left, *nvme]))

    def test_the_port_line_names_the_disk_below_it(self):
        from qemu_desktop_devices_smoke import BELOW
        line = "WOLFOS_DEVICE_BELOW_PORT name=nvme bdf=01:00.0 port=00:05.0 acs=turned_on\r\n"
        self.assertEqual(BELOW.findall(line), [("01", "05")])
        self.assertEqual(BELOW.findall(line.replace("turned_on", "already_on")), [])

    def test_quiet_line_counts_the_closed_bridges(self):
        from qemu_desktop_devices_smoke import QUIET
        self.assertEqual(QUIET.findall("x\r\nWOLFOS_DEVICES_QUIET bus_masters_stopped=7 bridges_closed=1\r\ny\r\n"), [("7", "1")])
        self.assertEqual(QUIET.findall("WOLFOS_DEVICES_QUIET bus_masters_stopped=7\r\n"), [])

    def test_a_machine_whose_devices_are_not_used_has_none_touched(self):
        good = "WOLFOS_DEVICES_NOT_USED reason=untried_hardware\r\nWOLFOS_DESKTOP_HALT\r\nWOLFOS_DEVICES_NONE\r\n"
        self.assertIsNone(check_left_alone(good, "untried_hardware"))
        self.assertIsNotNone(check_left_alone(good, "no_single_remapping_unit"))
        self.assertIsNotNone(check_left_alone(good + "WOLFOS_DISK_FOUND bus=nvme\r\n", "untried_hardware"))
        self.assertIsNotNone(check_left_alone(good.replace("WOLFOS_DESKTOP_HALT\r\n", ""), "untried_hardware"))


if __name__ == "__main__":
    unittest.main()
