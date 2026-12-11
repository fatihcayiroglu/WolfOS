"""Adversarial checks for the I/O APIC keyboard evidence in ps2_graphics_smoke.py."""
import unittest

from ps2_graphics_smoke import check_ioapic_evidence

ROUTE = "WOLFOS_PS2_IOAPIC_ROUTE_OK isa_irq=1 gsi=1 pin=1 vector=0x41 dest=0 pic=masked"
READY = "WOLFOS_PS2_IRQ_READY vector=65 queue=64"


def proof(keys=7, irqs=14, eois=14, spurious=0, pic="masked", lapic_idle=1, entry_idle=1):
    return (
        f"WOLFOS_PS2_IOAPIC_IRQ_OK keys={keys} irqs={irqs} eois={eois} spurious={spurious} "
        f"pic={pic} lapic_idle={lapic_idle} entry_idle={entry_idle}"
    )


def ps2(keys=7, irqs=14, eois=14, drops=0):
    return f"WOLFOS_PS2_IRQ_OK keys={keys} irqs={irqs} eois={eois} drops={drops} pixels=verified"


def log(*lines):
    return ("\r\n".join(lines) + "\r\n").encode()


GOOD = log("WOLFOS_BOOT_OK", ROUTE, READY, "WOLFOS_PS2_READY", proof(), ps2())


class IoApicKeyboardEvidence(unittest.TestCase):
    def test_complete_evidence_passes(self):
        self.assertIsNone(check_ioapic_evidence(GOOD))
        self.assertIsNone(check_ioapic_evidence(GOOD.replace(b"\r\n", b"\n")))

    def test_missing_or_duplicated_lines_fail(self):
        for lines in (
            (READY, proof(), ps2()),
            (ROUTE, READY, ps2()),
            (ROUTE, READY, proof()),
            (ROUTE, ROUTE, READY, proof(), ps2()),
            (ROUTE, READY, proof(), proof(), ps2()),
        ):
            self.assertIsNotNone(check_ioapic_evidence(log(*lines)), lines)

    def test_wrong_route_fails(self):
        for route in (
            ROUTE.replace("gsi=1", "gsi=2"),
            ROUTE.replace("pin=1", "pin=9"),
            ROUTE.replace("vector=0x41", "vector=0x21"),
            ROUTE.replace("pic=masked", "pic=live"),
            "x " + ROUTE,
        ):
            self.assertIsNotNone(check_ioapic_evidence(log(route, READY, proof(), ps2())), route)

    def test_pic_vector_ready_line_fails(self):
        pic_ready = READY.replace("vector=65", "vector=33")
        self.assertIsNotNone(check_ioapic_evidence(log(ROUTE, pic_ready, proof(), ps2())))

    def test_order_is_enforced(self):
        self.assertIsNotNone(check_ioapic_evidence(log(READY, ROUTE, proof(), ps2())))
        self.assertIsNotNone(check_ioapic_evidence(log(ROUTE, READY, ps2(), proof())))
        self.assertIsNotNone(check_ioapic_evidence(log(ROUTE, proof(), READY, ps2())))

    def test_weak_or_inconsistent_counts_fail(self):
        for p, q in (
            (proof(eois=13), ps2(eois=13)),
            (proof(irqs=6, eois=6), ps2(irqs=6, eois=6)),
            (proof(keys=6), ps2(keys=6)),
            (proof(irqs=15, eois=15), ps2()),
            (proof(), ps2(drops=1)),
        ):
            self.assertIsNotNone(check_ioapic_evidence(log(ROUTE, READY, p, q)), (p, q))

    def test_spurious_pic_or_idle_failures_fail(self):
        for p in (proof(spurious=1), proof(pic="live"), proof(lapic_idle=0), proof(entry_idle=0)):
            self.assertIsNotNone(check_ioapic_evidence(log(ROUTE, READY, p, ps2())), p)

    def test_forbidden_markers_fail(self):
        for marker in (
            "WOLFOS_PS2_IOAPIC_ERROR reason=pin_not_masked_on_entry",
            "WOLFOS_PS2_IOAPIC_TEST_FAILED stage=unmask",
            "WOLFOS_PS2_IRQ_FAILED missing_ack_or_dropped",
        ):
            self.assertIsNotNone(check_ioapic_evidence(GOOD + log(marker)), marker)


if __name__ == "__main__":
    unittest.main()
