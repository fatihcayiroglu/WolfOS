"""Demand authenticated source/destination, exact context and both reap gates."""
import unittest
from ap_ring3_context_migration_smoke import validate, GAP
from test_ap_ring3_dual_elf_smoke import log as dual_log


def log(cpus=4):
    rows = dual_log(cpus).replace("WOLFOS_AP_RING3_DUAL_OK", "WOLFOS_AP_RING3_MIGRATE_OK").splitlines()
    rows[2:2] = [
        GAP,
        "WOLFOS_AP_RING3_MIGRATE_CONTEXT slot=0 src=1 dst=2 root=0x26000 src_rsp0=0xffff800000004000 dst_rsp0=0xffff800000008000 gprs=15 flags=0x3 stack_word=0x51001110 saved_rip=0x8000401062 final_rip=0x800040106b user_rsp=0x8000403ff8 claims=1 resumed=1",
        "WOLFOS_AP_RING3_MIGRATE_CONTEXT slot=1 src=2 dst=1 root=0x36000 src_rsp0=0xffff800000008000 dst_rsp0=0xffff800000004000 gprs=15 flags=0x3 stack_word=0x51003310 saved_rip=0x8000401062 final_rip=0x800040106b user_rsp=0x8000403ff8 claims=1 resumed=1",
    ]
    return "\n".join(rows)


class MigrationProof(unittest.TestCase):
    def test_both_topologies(self):
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))

    def test_no_legacy_or_wrong_exit(self):
        self.assertFalse(validate(dual_log(), 33, 4))
        self.assertFalse(validate(log() + "\nWOLFOS_AP_RING3_DUAL_OK", 33, 4))
        self.assertFalse(validate(log(), 0, 4))
        self.assertFalse(validate(log(), 33, 3))

    def test_each_row_unique_required_and_ordered(self):
        rows = log().splitlines()
        for i, row in enumerate(rows):
            self.assertFalse(validate("\n".join(rows[:i] + rows[i+1:]), 33, 4))
            self.assertFalse(validate(log() + "\n" + row, 33, 4))
        for i in range(len(rows)-1):
            swapped = rows[:]
            swapped[i], swapped[i+1] = swapped[i+1], swapped[i]
            self.assertFalse(validate("\n".join(swapped), 33, 4))

    def test_ownership_and_context(self):
        for old, new in (
            ("src=1", "src=0"), ("dst=2", "dst=1"), ("dst=2", "dst=3"),
            ("slot=1 src=2", "slot=0 src=2"),
            ("root=0x26000 src", "root=0x36000 src"),
            ("dst_rsp0=0xffff800000008000", "dst_rsp0=0xffff800000004000"),
            ("src_rsp0=0xffff800000008000", "src_rsp0=0x8000"),
            ("gprs=15", "gprs=14"), ("flags=0x3", "flags=0x2"),
            ("stack_word=0x51001110", "stack_word=0x51003310"),
            ("saved_rip=0x8000401062", "saved_rip=0x8000401063"),
            ("final_rip=0x800040106b", "final_rip=0x8000401062"),
            ("user_rsp=0x8000403ff8", "user_rsp=0x8000404000"),
            ("claims=1", "claims=2"), ("resumed=1", "resumed=0"),
        ):
            with self.subTest(old=old, new=new):
                self.assertFalse(validate(log().replace(old, new), 33, 4))

    def test_gap_and_reap(self):
        for old, new in (
            ("detached=2", "detached=1"), ("active=0", "active=1"),
            ("claimed=0", "claimed=1"), ("done=0", "done=1"),
            ("pinned=14", "pinned=13"), ("reap_refused=1", "reap_refused=0"),
            ("held_refused=1", "held_refused=0"), ("freed=14", "freed=13"),
            ("double_free_denied=1", "double_free_denied=0"),
            ("0x35000,", "0x25000,"),
        ):
            with self.subTest(old=old, new=new):
                self.assertFalse(validate(log().replace(old, new), 33, 4))

    def test_any_error_marker_rejects(self):
        for marker in ("WOLFOS_AP_RING3_MIGRATE_ERROR", "WOLFOS_AP_RING3_DUAL_ERROR", "WOLFOS_EXCEPTION_PF"):
            self.assertFalse(validate(log() + "\n" + marker, 33, 4))


if __name__ == "__main__":
    unittest.main()
