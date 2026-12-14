"""Tests for the ACPI S5 power-off smoke validator."""
from __future__ import annotations

import unittest

from acpi_poweroff_smoke import sleep_command, validate

BOOT = """WOLFOS_LIMINE_OK
WOLFOS_ACPI_ROOT_OK kind=RSDT entries=5
WOLFOS_ACPI_MADT_OK enabled_cpus=1 lapic=1 x2apic=0 ioapic=1 online_capable=0 entries=6 lapic_phys=0xfee00000
"""
FADT = (
    "WOLFOS_ACPI_FADT_OK revision=3 pm1a_cnt=0x604 pm1b_cnt=0x0 smi_cmd=0xb2 "
    "acpi_enable=0x2 dsdt=0x7fe0040 reset_space=1 reset_address=0xcf9 reset_value=0x6"
)
S5 = "WOLFOS_ACPI_S5_OK dsdt_bytes=8320 slp_typ_a=0 slp_typ_b=0"


def poweroff(before: int = 0x0000, sci_en: int = 1, os_enabled: int = 1, write: int | None = None) -> str:
    if write is None:
        write = sleep_command(before | 1, 0)
    return (
        f"WOLFOS_ACPI_POWEROFF pm1a_before={before:#06x} sci_en={sci_en} "
        f"os_enabled={os_enabled} pm1a_write={write:#06x}"
    )


SHUTDOWN = {"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-shutdown"}}


def output(*lines: str) -> str:
    return BOOT + "\n".join(lines) + "\n"


class AcpiPoweroffTests(unittest.TestCase):
    def good(self) -> str:
        return output(FADT, S5, poweroff())

    def test_accepts_a_guest_shutdown(self) -> None:
        evidence = validate(self.good(), [SHUTDOWN], 0)
        self.assertEqual(evidence.pm1a_cnt, 0x604)
        self.assertEqual(evidence.pm1a_write, 0x2001)
        self.assertEqual(evidence.os_enabled, 1)
        self.assertEqual((evidence.reset_space, evidence.reset_address, evidence.reset_value), (1, 0xCF9, 6))
        # Firmware that already handed ACPI over needs no enable.
        validate(output(FADT, S5, poweroff(before=1, os_enabled=0)), [SHUTDOWN], 0)
        # Another sleep type, kept bits.
        s5 = S5.replace("slp_typ_a=0", "slp_typ_a=5")
        line = poweroff(before=0x8003, os_enabled=0, write=sleep_command(0x8003, 5))
        self.assertEqual(validate(output(FADT, s5, line), [SHUTDOWN], 0).pm1a_write, 0xB403)

    def test_rejects_other_ways_of_stopping(self) -> None:
        reset = {"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-reset"}}
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(self.good(), [reset], 0)
        host = {"event": "SHUTDOWN", "data": {"guest": False, "reason": "host-qmp-quit"}}
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(self.good(), [host], 0)
        with self.assertRaisesRegex(ValueError, "one QMP SHUTDOWN"):
            validate(self.good(), [], 0)
        with self.assertRaisesRegex(ValueError, "one QMP SHUTDOWN"):
            validate(self.good(), [SHUTDOWN, SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "reset or panicked"):
            validate(self.good(), [{"event": "RESET"}, SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "exited with 1"):
            validate(self.good(), [SHUTDOWN], 1)

    def test_rejects_missing_or_extra_lines(self) -> None:
        for lines in ((S5, poweroff()), (FADT, poweroff()), (FADT, S5)):
            with self.assertRaises(ValueError):
                validate(output(*lines), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "exactly one"):
            validate(output(FADT, FADT, S5, poweroff()), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "continued"):
            validate(output(FADT, S5, poweroff(), "WOLFOS_BOOT_OK"), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "before the FADT"):
            validate(output(S5, FADT, poweroff()), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "failure line"):
            validate(output(FADT, S5, "WOLFOS_ACPI_POWEROFF_FAIL reason=s5", poweroff()), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "missing WOLFOS_ACPI_MADT_OK"):
            validate("WOLFOS_LIMINE_OK\nWOLFOS_ACPI_ROOT_OK kind=RSDT entries=5\n" + "\n".join((FADT, S5, poweroff())), [SHUTDOWN], 0)

    def test_rejects_inconsistent_values(self) -> None:
        with self.assertRaisesRegex(ValueError, "SCI_EN was not set"):
            validate(output(FADT, S5, poweroff(sci_en=0)), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "already set"):
            validate(output(FADT, S5, poweroff(before=1, os_enabled=1)), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "no ACPI enable"):
            validate(output(FADT, S5, poweroff(before=0, os_enabled=0)), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "not SLP_TYP"):
            validate(output(FADT, S5, poweroff(write=0x0001)), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "not SLP_TYP"):
            validate(output(FADT, S5, poweroff(write=sleep_command(1, 1))), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "no PM1a"):
            validate(output(FADT.replace("pm1a_cnt=0x604", "pm1a_cnt=0x0"), S5, poweroff()), [SHUTDOWN], 0)
        with self.assertRaisesRegex(ValueError, "no AML"):
            validate(output(FADT, S5.replace("8320", "36"), poweroff()), [SHUTDOWN], 0)

    def test_sleep_command_matches_the_kernel(self) -> None:
        # Same cases as acpi_power.rs sleep_command_keeps_other_bits.
        self.assertEqual(sleep_command(1, 0), 1 | 1 << 13)
        self.assertEqual(sleep_command(1, 5), 1 | 5 << 10 | 1 << 13)
        current = 1 | 1 << 1 | 7 << 10 | 1 << 13 | 1 << 15
        self.assertEqual(sleep_command(current, 2), 1 | 1 << 1 | 2 << 10 | 1 << 13 | 1 << 15)
        self.assertEqual(sleep_command(0, 0xFF), 7 << 10 | 1 << 13)


if __name__ == "__main__":
    unittest.main()
