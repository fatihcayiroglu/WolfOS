"""Tests for the ACPI S3 suspend and resume smoke validator."""
from __future__ import annotations

import unittest

from acpi_s3_smoke import validate, validate_refusal

S3 = (
    "WOLFOS_ACPI_S3_OK slp_typ_a=1 slp_typ_b=1 facs=0x1ffe0000 facs_length=64 "
    "facs_version=0 waking_vector=0x0 pm1a_evt=0x600"
)


def suspending(trampoline: int = 0x70000, vector: int | None = None, temp_cr3: int = 0x71000) -> str:
    vector = trampoline if vector is None else vector
    return (
        f"WOLFOS_S3_SUSPENDING trampoline={trampoline:#x} vector={vector:#x} old_vector=0x0 "
        f"old_x_vector=0x0 trampoline_bytes=115 temp_cr3={temp_cr3:#x} check=0x75000 "
        "slp_typ_a=1 slp_typ_b=1 pm1a_evt=0x600"
    )


def resumed(**changes: object) -> str:
    fields = {
        "resumed": 1, "pci_saved": 6, "pci_restored": 6, "bridges_left": 0, "lpc_pm_restored": 1,
        "pm1_decoded": 1, "wak_sts": 1, "pm1_status": "0x8101", "ram_check": "512/512",
        "registers_restored": 1, "cr3": "0x1ff86000", "efer": "0xd00", "pat": "0x7040600070406",
        "apic_base": "0xfee00900", "gdt": "0xffffffff8062b008", "idt": "0xffffffff8062b050",
        "breakpoint_after_resume": 1, "frames_returned": 1, "facs_restored": 1,
    }
    fields.update(changes)
    return "WOLFOS_S3_RESUMED " + " ".join(f"{key}={value}" for key, value in fields.items())


BOOT_BP = "WOLFOS_EXCEPTION_BP vector=3"
POWEROFF = "WOLFOS_ACPI_POWEROFF pm1a_before=0x0000 sci_en=1 os_enabled=1 pm1a_write=0x2001"
EVENTS = [
    {"event": "SUSPEND"},
    {"event": "WAKEUP"},
    {"event": "SHUTDOWN", "data": {"guest": True, "reason": "guest-shutdown"}},
]


def output(*lines: str) -> str:
    return "\n".join(("WOLFOS_LIMINE_OK", BOOT_BP) + lines) + "\n"


def good(**changes: object) -> str:
    return output(S3, suspending(), BOOT_BP, resumed(**changes), "WOLFOS_S3_RESUME_OK", POWEROFF)


class AcpiS3Tests(unittest.TestCase):
    def test_accepts_a_full_suspend_resume_and_power_off(self) -> None:
        evidence = validate(good(), EVENTS, 0)
        self.assertEqual((evidence.trampoline, evidence.pci_functions, evidence.pm1_status), (0x70000, 6, 0x8101))

    def test_each_resume_check_must_hold(self) -> None:
        for field in ("resumed", "lpc_pm_restored", "pm1_decoded", "wak_sts", "registers_restored",
                      "breakpoint_after_resume", "frames_returned", "facs_restored"):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, field):
                validate(good(**{field: 0}), EVENTS, 0)

    def test_rejects_unrestored_pci_or_ram(self) -> None:
        with self.assertRaisesRegex(ValueError, "PCI functions restored 5/6"):
            validate(good(pci_restored=5), EVENTS, 0)
        with self.assertRaisesRegex(ValueError, "PCI functions restored 0/0"):
            validate(good(pci_saved=0, pci_restored=0), EVENTS, 0)
        with self.assertRaisesRegex(ValueError, "RAM check 511/512"):
            validate(good(ram_check="511/512"), EVENTS, 0)

    def test_rejects_an_all_ones_or_missing_wake_status(self) -> None:
        with self.assertRaisesRegex(ValueError, "0xffff"):
            validate(good(pm1_status="0xffff"), EVENTS, 0)
        with self.assertRaisesRegex(ValueError, "0x0101"):
            validate(good(pm1_status="0x0101"), EVENTS, 0)

    def test_rejects_a_bad_waking_vector(self) -> None:
        for line in (suspending(0x70800), suspending(0x100000), suspending(vector=0x71000),
                     suspending(temp_cr3=0x1_0000_0000)):
            text = output(S3, line, BOOT_BP, resumed(), "WOLFOS_S3_RESUME_OK", POWEROFF)
            with self.subTest(line=line), self.assertRaises(ValueError):
                validate(text, EVENTS, 0)

    def test_needs_the_breakpoint_after_the_suspend(self) -> None:
        text = output(S3, suspending(), resumed(), "WOLFOS_S3_RESUME_OK", POWEROFF)
        with self.assertRaisesRegex(ValueError, "breakpoint"):
            validate(text, EVENTS, 0)

    def test_needs_the_qmp_sleep_and_wake(self) -> None:
        for events in (EVENTS[1:], [EVENTS[0], EVENTS[2]], [EVENTS[1], EVENTS[0], EVENTS[2]]):
            with self.subTest(events=events), self.assertRaises(ValueError):
                validate(good(), events, 0)

    def test_needs_a_guest_shutdown_after_the_wake(self) -> None:
        reset = EVENTS + [{"event": "RESET"}]
        with self.assertRaisesRegex(ValueError, "reset"):
            validate(good(), reset, 0)
        other = EVENTS[:2] + [{"event": "SHUTDOWN", "data": {"guest": False, "reason": "host-qmp-quit"}}]
        with self.assertRaisesRegex(ValueError, "another reason"):
            validate(good(), other, 0)
        with self.assertRaisesRegex(ValueError, "exited with 1"):
            validate(good(), EVENTS, 1)

    def test_power_off_must_follow_the_confirmed_resume(self) -> None:
        early = output(S3, suspending(), BOOT_BP, resumed(), POWEROFF, "WOLFOS_S3_RESUME_OK")
        with self.assertRaises(ValueError):
            validate(early, EVENTS, 0)
        with self.assertRaisesRegex(ValueError, "failure line"):
            validate(good() + "WOLFOS_S3_FAIL reason=x\n", EVENTS, 0)

    def test_refusal_without_s3(self) -> None:
        text = output("WOLFOS_S3_FAIL reason=no_s3 error=NoS3")
        self.assertIn("no_s3", validate_refusal(text, []))
        with self.assertRaises(ValueError):
            validate_refusal(output("WOLFOS_S3_FAIL reason=no_facs"), [])
        with self.assertRaises(ValueError):
            validate_refusal(output(S3, "WOLFOS_S3_FAIL reason=no_s3"), [])
        with self.assertRaises(ValueError):
            validate_refusal(text, [{"event": "SUSPEND"}])


if __name__ == "__main__":
    unittest.main()
