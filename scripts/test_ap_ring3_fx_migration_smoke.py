"""Demand exact per-process legacy FX values in addition to IRQ proof."""
import unittest
from ap_ring3_fx_migration_smoke import validate, expected_signature
from test_ap_ring3_timer_migration_smoke import log as timer_log
from ap_ring3_timer_migration_smoke import validate as validate_timer


def log(cpus=4):
    rows = timer_log(cpus).replace("WOLFOS_AP_RING3_TIMER_MIGRATE_OK", "WOLFOS_AP_RING3_FX_MIGRATE_OK").replace(
        "saved_rip=0x8000401064", "saved_rip=0x800040112b").replace(
        "saved_rip=0x800040106b", "saved_rip=0x8000401132").replace(
        "final_rip=0x8000401077", "final_rip=0x800040113e").splitlines()
    rows[4:4] = [
        "WOLFOS_AP_RING3_FX_MIGRATE_STATE slot=0 xmm=16 x87=8 fcw=0x37f fsw=0x0 ftw=0xff mxcsr=0x1f80 captured=0x2ab22b25187d32bd terminal=0x2ab22b25187d32bd restored=1 scrubbed=1 baseline=1",
        "WOLFOS_AP_RING3_FX_MIGRATE_STATE slot=1 xmm=16 x87=8 fcw=0x77f fsw=0x0 ftw=0xff mxcsr=0x3f80 captured=0x862215095fddd901 terminal=0x862215095fddd901 restored=1 scrubbed=1 baseline=1",
    ]
    return "\n".join(rows)


class FxMigrationProof(unittest.TestCase):
    def test_topology_and_independent_expected_digest(self):
        self.assertEqual(expected_signature(0), 0x2AB22B25187D32BD)
        self.assertEqual(expected_signature(1), 0x862215095FDDD901)
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))

    def test_old_mode_and_wrong_exit(self):
        self.assertFalse(validate(timer_log(), 33, 4))
        self.assertFalse(validate(log(), 0, 4))
        self.assertFalse(validate(log(), 33, 3))
        self.assertFalse(validate_timer(timer_log() + "\nWOLFOS_AP_RING3_FX_MIGRATE_STATE", 33, 4))

    def test_missing_duplicate_and_reordered_evidence(self):
        rows = log().splitlines()
        for i, row in enumerate(rows):
            self.assertFalse(validate("\n".join(rows[:i]+rows[i+1:]), 33, 4))
            self.assertFalse(validate(log()+"\n"+row, 33, 4))
        for i in range(len(rows)-1):
            changed=rows[:]
            changed[i],changed[i+1]=changed[i+1],changed[i]
            self.assertFalse(validate("\n".join(changed), 33, 4))

    def test_fx_count_controls_and_digest(self):
        for a,b in (
            ("xmm=16", "xmm=15"), ("x87=8", "x87=7"),
            ("fcw=0x77f", "fcw=0x37f"), ("fsw=0x0", "fsw=0x1"),
            ("ftw=0xff", "ftw=0xfe"), ("mxcsr=0x3f80", "mxcsr=0x1f80"),
            ("0x2ab22b25187d32bd", "0x862215095fddd901"),
            ("0x2ab22b25187d32bd", "0x1"), ("captured=0x2ab22b25187d32bd", "captured=0x2ab22b25187d32be"),
            ("terminal=0x862215095fddd901", "terminal=0x862215095fddd900"),
            ("restored=1 scrubbed=1 baseline=1", "restored=0 scrubbed=1 baseline=1"),
            ("scrubbed=1 baseline=1", "scrubbed=0 baseline=1"), ("baseline=1", "baseline=0"),
        ):
            with self.subTest(a=a,b=b):
                self.assertFalse(validate(log().replace(a,b), 33, 4))

    def test_irq_and_retirement_gates_remain(self):
        for a,b in (
            ("eoi=2", "eoi=1"), ("voluntary_migrations=0", "voluntary_migrations=1"),
            ("saved_rip=0x800040112b", "saved_rip=0x8000401064"),
            ("final_rip=0x800040113e", "final_rip=0x8000401077"),
            ("dst=2", "dst=1"), ("pinned=14", "pinned=13"), ("freed=14", "freed=13"),
        ):
            with self.subTest(a=a,b=b):
                self.assertFalse(validate(log().replace(a,b), 33, 4))

    def test_error_markers_fail(self):
        for marker in ("WOLFOS_AP_RING3_FX_MIGRATE_ERROR", "WOLFOS_AP_RING3_DUAL_ERROR", "WOLFOS_EXCEPTION_PF"):
            self.assertFalse(validate(log()+"\n"+marker, 33, 4))


if __name__ == "__main__":
    unittest.main()
