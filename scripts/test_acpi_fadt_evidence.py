import unittest

from acpi_fadt_evidence import validate_fadt_evidence

GOOD = "\n".join((
    "WOLFOS_ACPI_MADT_OK enabled_cpus=1 lapic=1 x2apic=0 ioapic=1 online_capable=0 entries=8 lapic_phys=0xfee00000",
    "WOLFOS_ACPI_FADT_OK revision=3 length=244 flags=0x84a5 hw_reduced=0 pm_timer=io:0x608/4 timer_bits=24",
    "WOLFOS_ACPI_PM_TIMER_OK port=0x608 bits=24 advanced=1 forward=1 reads=4 rate=unverified writes=0",
))


class FadtEvidence(unittest.TestCase):
    def test_qemu_q35_lines_pass(self):
        self.assertIsNone(validate_fadt_evidence(GOOD))

    def assertRefused(self, output):
        self.assertIsNotNone(validate_fadt_evidence(output))

    def test_each_line_is_required_once(self):
        lines = GOOD.splitlines()
        for i in range(len(lines)):
            self.assertRefused("\n".join(lines[:i] + lines[i + 1:]))
            self.assertRefused("\n".join(lines + [lines[i]]))

    def test_order_is_required(self):
        lines = GOOD.splitlines()
        self.assertRefused("\n".join([lines[0], lines[2], lines[1]]))
        self.assertRefused("\n".join([lines[1], lines[0], lines[2]]))

    def test_fadt_values_are_exact(self):
        for old, new in (
            ("revision=3", "revision=2"), ("length=244", "length=276"), ("flags=0x84a5", "flags=0x84a4"),
            ("hw_reduced=0", "hw_reduced=1"), ("timer_bits=24", "timer_bits=32"),
            ("pm_timer=io:0x608/4", "pm_timer=memory:0x608/4"), ("0x608/4", "0x608/3"),
        ):
            self.assertRefused(GOOD.replace(old, new, 1))

    def test_timer_must_sit_at_an_aligned_pm_base_plus_8(self):
        for port in ("0x8", "0x648", "0x60c", "0x600"):
            self.assertRefused(GOOD.replace("0x608", port))

    def test_moved_but_aligned_base_passes(self):
        self.assertIsNone(validate_fadt_evidence(GOOD.replace("0x608", "0xb008")))

    def test_timer_line_is_exact(self):
        for old, new in (
            ("port=0x608", "port=0x688"), ("rate=unverified", "rate=ok"), ("writes=0", "writes=1"),
            ("reads=4", "reads=1"), ("reads=4", "reads=2000001"), ("bits=24", "bits=32"),
            ("forward=1", "forward=0"), ("advanced=1", "advanced=0"),
        ):
            self.assertRefused(GOOD.replace(old, new, 1))

    def test_failure_lines_are_refused(self):
        for extra in (
            "WOLFOS_ACPI_FADT status=duplicate pm_timer=0",
            "WOLFOS_ACPI_PM_TIMER status=absent read=0",
            "WOLFOS_ACPI_PM_TIMER_ERROR port=0x608 stopped=1",
        ):
            self.assertRefused(GOOD + "\n" + extra)


if __name__ == "__main__":
    unittest.main()
