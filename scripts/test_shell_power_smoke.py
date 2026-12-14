"""Tests for the shell poweroff/reboot smoke validator."""
from __future__ import annotations

import unittest

from shell_power_smoke import CASES, validate

Q35_FADT = (
    "WOLFOS_ACPI_FADT_OK revision=3 pm1a_cnt=0x604 pm1b_cnt=0x0 smi_cmd=0xb2 acpi_enable=0x2 "
    "dsdt=0x7fe0040 reset_space=1 reset_address=0xcf9 reset_value=0xf"
)
PC_FADT = (
    "WOLFOS_ACPI_FADT_OK revision=1 pm1a_cnt=0x604 pm1b_cnt=0x0 smi_cmd=0xb2 acpi_enable=0xf1 "
    "dsdt=0x7fe0040 reset_space=255 reset_address=0x0 reset_value=0x0"
)
S5 = "WOLFOS_ACPI_S5_OK dsdt_bytes=8390 slp_typ_a=0 slp_typ_b=0"
READY = "WOLFOS_BOOT_OK\nWOLFOS_SHELL_READY serial=COM1 input=ASCII"
POWEROFF = "WOLFOS_ACPI_POWEROFF pm1a_before=0x0000 sci_en=1 os_enabled=1 pm1a_write=0x2001"
RESET_LINE = "WOLFOS_ACPI_RESET revision=3 space=1 address=0xcf9 value=0xf"
OFF = {"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-shutdown"}}
RST = {"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-reset"}}

Q35_OFF, Q35_RESET, PC_OFF, PC_RESET_OFF = CASES


def boot(fadt: str) -> list[str]:
    return [fadt, S5, READY]


def q35_off() -> str:
    return "\n".join(boot(Q35_FADT) + ["wolfos> poweroff", "WOLFOS_SHELL_POWEROFF", POWEROFF]) + "\n"


def q35_reset() -> str:
    return "\n".join(boot(Q35_FADT) + ["wolfos> reboot", "WOLFOS_SHELL_REBOOT", RESET_LINE]) + "\n"


def pc_reset_off() -> str:
    return "\n".join(boot(PC_FADT) + [
        "wolfos> reboot", "WOLFOS_SHELL_REBOOT",
        "WOLFOS_ACPI_RESET_UNAVAILABLE register=NoResetRegister",
        "WOLFOS_SHELL_REBOOT_FAIL reason=reset_register",
        "wolfos> poweroff", "WOLFOS_SHELL_POWEROFF", POWEROFF,
    ]) + "\n"


class ShellPowerTests(unittest.TestCase):
    def test_accepts_the_four_runs(self) -> None:
        self.assertIn("0x2001", validate(Q35_OFF, q35_off(), [OFF], 0, ""))
        self.assertIn("I/O port 0xcf9 value 0xf", validate(Q35_RESET, q35_reset(), [RST], 0, "CPU Reset (CPU 0)\n"))
        pc_off = q35_off().replace(Q35_FADT, PC_FADT)
        validate(PC_OFF, pc_off, [OFF], 0, "")
        validate(PC_RESET_OFF, pc_reset_off(), [OFF], 0, "")

    def test_stop_reason_must_match_the_command(self) -> None:
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(Q35_OFF, q35_off(), [RST], 0, "")
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(Q35_RESET, q35_reset(), [OFF], 0, "")
        host = {"event": "SHUTDOWN", "data": {"guest": False, "reason": "guest-shutdown"}}
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(Q35_OFF, q35_off(), [host], 0, "")
        with self.assertRaisesRegex(ValueError, "one QMP SHUTDOWN"):
            validate(Q35_OFF, q35_off(), [], 0, "")
        with self.assertRaisesRegex(ValueError, "one QMP SHUTDOWN"):
            validate(Q35_OFF, q35_off(), [OFF, OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "reset in place"):
            validate(Q35_OFF, q35_off(), [{"event": "RESET"}, OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "exited with"):
            validate(Q35_OFF, q35_off(), [OFF], 1, "")

    def test_reboot_must_not_be_a_triple_fault(self) -> None:
        with self.assertRaisesRegex(ValueError, "triple fault"):
            validate(Q35_RESET, q35_reset(), [RST], 0, "CPU Reset (CPU 0)\nTriple fault\n")

    def test_reset_write_must_be_the_fadt_register(self) -> None:
        other = q35_reset().replace(RESET_LINE, RESET_LINE.replace("value=0xf", "value=0x6"))
        with self.assertRaisesRegex(ValueError, "not the FADT's register"):
            validate(Q35_RESET, other, [RST], 0, "")
        missing = q35_reset().replace(RESET_LINE + "\n", "")
        with self.assertRaisesRegex(ValueError, "not the FADT's register"):
            validate(Q35_RESET, missing, [RST], 0, "")
        with self.assertRaisesRegex(ValueError, "continued after the reset"):
            validate(Q35_RESET, q35_reset() + "wolfos> \n", [RST], 0, "")
        failed = q35_reset().replace(RESET_LINE, "WOLFOS_SHELL_REBOOT_FAIL reason=still_running")
        with self.assertRaisesRegex(ValueError, "did not end the run"):
            validate(Q35_RESET, failed, [RST], 0, "")

    def test_no_reset_register_is_refused_and_the_shell_lives_on(self) -> None:
        wrote = pc_reset_off().replace("WOLFOS_SHELL_REBOOT_FAIL", RESET_LINE + "\nWOLFOS_SHELL_REBOOT_FAIL")
        with self.assertRaisesRegex(ValueError, "without a reset register"):
            validate(PC_RESET_OFF, wrote, [OFF], 0, "")
        silent = pc_reset_off().replace("WOLFOS_SHELL_REBOOT_FAIL reason=reset_register\n", "")
        with self.assertRaisesRegex(ValueError, "missing reboot refusal"):
            validate(PC_RESET_OFF, silent, [OFF], 0, "")
        no_prompt = pc_reset_off().replace("wolfos> poweroff", "poweroff")
        with self.assertRaisesRegex(ValueError, "return to the prompt"):
            validate(PC_RESET_OFF, no_prompt, [OFF], 0, "")

    def test_poweroff_needs_one_write_and_boot_time_tables(self) -> None:
        with self.assertRaisesRegex(ValueError, "one poweroff command"):
            validate(Q35_OFF, q35_off().replace(POWEROFF, ""), [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "continued after the PM1"):
            validate(Q35_OFF, q35_off() + "wolfos> \n", [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "POWEROFF_FAIL"):
            validate(Q35_OFF, q35_off() + "WOLFOS_SHELL_POWEROFF_FAIL reason=s5\n", [OFF], 0, "")
        late = "\n".join([READY, Q35_FADT, S5, "WOLFOS_SHELL_POWEROFF", POWEROFF]) + "\n"
        with self.assertRaisesRegex(ValueError, "after the shell started"):
            validate(Q35_OFF, late, [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "one S5 line"):
            validate(Q35_OFF, q35_off().replace(S5 + "\n", ""), [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "no FADT"):
            validate(Q35_OFF, q35_off().replace(Q35_FADT + "\n", ""), [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "never became ready"):
            validate(Q35_OFF, q35_off().replace("WOLFOS_SHELL_READY", "X"), [OFF], 0, "")
        with self.assertRaisesRegex(ValueError, "POWER_UNAVAILABLE"):
            validate(Q35_OFF, "WOLFOS_ACPI_POWER_UNAVAILABLE reason=no_fadt\n" + q35_off(), [OFF], 0, "")


if __name__ == "__main__":
    unittest.main()
