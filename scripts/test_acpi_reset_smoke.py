"""Tests for the ACPI reset-register smoke validator."""
from __future__ import annotations

import unittest

from acpi_reset_smoke import validate
from test_acpi_poweroff_smoke import BOOT, FADT, S5, SHUTDOWN, poweroff

RESET_LINE = "WOLFOS_ACPI_RESET revision=3 space=1 address=0xcf9 value=0x6 mark=1"
RETURNED = "WOLFOS_ACPI_RESET_RETURNED mark_cleared=1"
RESET = {"event": "RESET", "data": {"guest": True, "reason": "guest-reset"}}
CPU_LOG = "CPU Reset (CPU 0)\nEAX=00000000\nCPU Reset (CPU 0)\n"


ENTRY = "WOLFOS: Rust kernel entered\n"


def output(first: list[str], second: list[str]) -> str:
    return ENTRY + BOOT + "\n".join(first) + "\n" + ENTRY + BOOT + "\n".join(second) + "\n"


def good() -> str:
    return output([RESET_LINE], [RETURNED, FADT, S5, poweroff()])


class AcpiResetTests(unittest.TestCase):
    def test_accepts_reset_then_poweroff(self) -> None:
        evidence = validate(good(), [RESET, SHUTDOWN], 0, CPU_LOG)
        self.assertEqual((evidence.space, evidence.address, evidence.value), (1, 0xCF9, 6))
        self.assertEqual(evidence.poweroff.pm1a_write, 0x2001)
        self.assertEqual(evidence.resets, 1)
        # SeaBIOS's own hard reboot after a warm reset: a second guest reset.
        self.assertEqual(validate(good(), [RESET, RESET, SHUTDOWN], 0, CPU_LOG).resets, 2)
        # A PCI config reset register, matched against the second boot's FADT.
        fadt = FADT.replace("reset_space=1 reset_address=0xcf9", "reset_space=2 reset_address=0x1f00030044")
        line = "WOLFOS_ACPI_RESET revision=4 space=2 address=0x1f00030044 value=0x6 mark=1"
        out = output([line], [RETURNED, fadt, S5, poweroff()])
        self.assertEqual(validate(out, [RESET, SHUTDOWN], 0, CPU_LOG).space, 2)

    def test_rejects_a_triple_fault(self) -> None:
        with self.assertRaisesRegex(ValueError, "triple fault"):
            validate(good(), [RESET, SHUTDOWN], 0, CPU_LOG + "Triple fault\n")

    def test_needs_exactly_two_boots(self) -> None:
        one_boot = BOOT + RETURNED + "\n" + "\n".join([FADT, S5, poweroff()]) + "\n"
        with self.assertRaisesRegex(ValueError, "two boots"):
            validate(one_boot, [SHUTDOWN], 0, CPU_LOG)
        loop = output([RESET_LINE], [RESET_LINE]) + BOOT + RESET_LINE + "\n"
        with self.assertRaisesRegex(ValueError, "two boots"):
            validate(loop, [RESET, RESET, RESET], 0, CPU_LOG)

    def test_reset_line_belongs_to_the_first_boot(self) -> None:
        with self.assertRaisesRegex(ValueError, "one reset line"):
            validate(output([], [RESET_LINE, RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "continued after the reset"):
            validate(output([RESET_LINE, "WOLFOS_MORE"], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "continued after the reset"):
            validate(output([RESET_LINE, "garbage"], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "power-off path"):
            validate(output([FADT, RESET_LINE], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        for line in (S5, poweroff()):
            with self.assertRaisesRegex(ValueError, "power-off path"):
                validate(output([line, RESET_LINE], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)

    def test_pm_timer_report_is_not_the_power_off_path(self) -> None:
        # ADR-0191: every boot reports the FADT's PM timer before the reset.
        timer = ("WOLFOS_ACPI_FADT_OK revision=3 length=244 flags=0x84a5 hw_reduced=0 "
                 "pm_timer=io:0x608/4 timer_bits=24")
        evidence = validate(
            output([timer, RESET_LINE], [timer, RETURNED, FADT, S5, poweroff()]),
            [RESET, SHUTDOWN], 0, CPU_LOG,
        )
        self.assertEqual(evidence.resets, 1)

    def test_second_boot_must_see_and_clear_the_mark(self) -> None:
        with self.assertRaisesRegex(ValueError, "reset-returned"):
            validate(output([RESET_LINE], [FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        early = output([RETURNED, RESET_LINE], [FADT, S5, poweroff()])
        with self.assertRaisesRegex(ValueError, "reset-returned"):
            validate(early, [RESET, SHUTDOWN], 0, CPU_LOG)
        twice = output([RESET_LINE], [RETURNED, RETURNED, FADT, S5, poweroff()])
        with self.assertRaisesRegex(ValueError, "reset-returned"):
            validate(twice, [RESET, SHUTDOWN], 0, CPU_LOG)
        stuck = RETURNED.replace("=1", "=0")
        with self.assertRaisesRegex(ValueError, "not cleared"):
            validate(output([RESET_LINE], [stuck, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)

    def test_qmp_must_show_one_guest_reset_before_shutdown(self) -> None:
        with self.assertRaisesRegex(ValueError, "one or two QMP RESET"):
            validate(good(), [SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "one or two QMP RESET"):
            validate(good(), [RESET, RESET, RESET, SHUTDOWN], 0, CPU_LOG)
        host = {"event": "RESET", "data": {"guest": False, "reason": "host-qmp-system-reset"}}
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(good(), [host, SHUTDOWN], 0, CPU_LOG)
        for data in ({"guest": True, "reason": "guest-panic"}, {"guest": False, "reason": "guest-reset"}):
            with self.assertRaisesRegex(ValueError, "another reason"):
                validate(good(), [{"event": "RESET", "data": data}, SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "after SHUTDOWN"):
            validate(good(), [SHUTDOWN, RESET], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "after SHUTDOWN"):
            validate(good(), [RESET, SHUTDOWN, RESET], 0, CPU_LOG)
        host = {"event": "RESET", "data": {"guest": False, "reason": "host-qmp-system-reset"}}
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(good(), [RESET, host, SHUTDOWN], 0, CPU_LOG)

    def test_second_boot_must_power_off_cleanly(self) -> None:
        with self.assertRaisesRegex(ValueError, "one QMP SHUTDOWN"):
            validate(good(), [RESET], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "exited with"):
            validate(good(), [RESET, SHUTDOWN], 1, CPU_LOG)
        failed = output([RESET_LINE], [RETURNED, "WOLFOS_ACPI_POWEROFF_FAIL reason=s5"])
        with self.assertRaisesRegex(ValueError, "failure line"):
            validate(failed, [RESET, SHUTDOWN], 0, CPU_LOG)

    def test_reset_register_must_match_and_exist(self) -> None:
        other = RESET_LINE.replace("value=0x6", "value=0xe")
        with self.assertRaisesRegex(ValueError, "another reset register"):
            validate(output([other], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        pci = RESET_LINE.replace("space=1", "space=2")
        with self.assertRaisesRegex(ValueError, "another reset register"):
            validate(output([pci], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        old = RESET_LINE.replace("revision=3", "revision=1")
        with self.assertRaisesRegex(ValueError, "no reset register"):
            validate(output([old], [RETURNED, FADT, S5, poweroff()]), [RESET, SHUTDOWN], 0, CPU_LOG)
        with self.assertRaisesRegex(ValueError, "failure line"):
            validate(output(["WOLFOS_ACPI_RESET_FAIL reason=reset_register"], []), [], 0, CPU_LOG)


if __name__ == "__main__":
    unittest.main()
