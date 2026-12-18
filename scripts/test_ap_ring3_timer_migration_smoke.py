"""Reject voluntary, malformed, aliased or unauthenticated IRQ migration."""
import unittest
from ap_ring3_timer_migration_smoke import validate, IRQ_SUMMARY, COUNTS, GAP
from test_ap_ring3_dual_elf_smoke import log as dual_log
from test_ap_ring3_context_migration_smoke import log as syscall_log


def log(cpus=4):
    rows = dual_log(cpus).replace("WOLFOS_AP_RING3_DUAL_GUEST", "WOLFOS_AP_RING3_TIMER_MIGRATE_GUEST").replace(
        "traps=2 restored=1", "traps=3 restored=1").replace("WOLFOS_AP_RING3_DUAL_OK", "WOLFOS_AP_RING3_TIMER_MIGRATE_OK").replace(
        "first_traps=2 iret_returns=2", COUNTS).splitlines()
    rows[2:2] = [
        IRQ_SUMMARY, GAP,
        "WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT slot=0 src=1 dst=2 root=0x26000 src_rsp0=0xffff800000004000 dst_rsp0=0xffff800000008000 gprs=15 irq_flags=0x10246 resume_flags=0x246 final_flags=0x203 stack_word=0x51001110 saved_rip=0x8000401064 final_rip=0x8000401077 user_rsp=0x8000403ff8 claims=1 resumed=1",
        "WOLFOS_AP_RING3_TIMER_MIGRATE_CONTEXT slot=1 src=2 dst=1 root=0x36000 src_rsp0=0xffff800000008000 dst_rsp0=0xffff800000004000 gprs=15 irq_flags=0x246 resume_flags=0x246 final_flags=0x203 stack_word=0x51003310 saved_rip=0x800040106b final_rip=0x8000401077 user_rsp=0x8000403ff8 claims=1 resumed=1",
    ]
    return "\n".join(rows)


class TimerMigrationProof(unittest.TestCase):
    def test_both_topologies_and_explained_rf(self):
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))
            self.assertTrue(validate(log(n).replace("irq_flags=0x10246", "irq_flags=0x246"), 33, n))
            self.assertTrue(validate(log(n).replace("irq_flags=0x10246 resume_flags=0x246",
                "irq_flags=0x203 resume_flags=0x203"), 33, n))

    def test_previous_modes_and_wrong_exit_never_pass(self):
        for s in (dual_log(), syscall_log(), log() + "\nWOLFOS_AP_RING3_MIGRATE_OK"):
            self.assertFalse(validate(s, 33, 4))
        self.assertFalse(validate(log(), 0, 4))
        self.assertFalse(validate(log(), 33, 3))

    def test_required_order_and_uniqueness(self):
        rows = log().splitlines()
        for i, row in enumerate(rows):
            self.assertFalse(validate("\n".join(rows[:i]+rows[i+1:]), 33, 4))
            self.assertFalse(validate(log()+"\n"+row, 33, 4))
        for i in range(len(rows)-1):
            changed=rows[:]
            changed[i],changed[i+1]=changed[i+1],changed[i]
            self.assertFalse(validate("\n".join(changed), 33, 4))

    def test_irq_and_reap_proofs(self):
        for a,b in (
            ("armed=2", "armed=1"), ("irq=2", "irq=1"),
            ("eoi=2", "eoi=1"), ("stopped=2", "stopped=1"),
            ("voluntary_migrations=0", "voluntary_migrations=1"),
            ("arm_traps=2", "arm_traps=1"), ("arm_iret_returns=2", "arm_iret_returns=1"),
            ("timer_traps=2", "timer_traps=1"), ("migration_iret_returns=2", "migration_iret_returns=1"),
            ("traps=3", "traps=2"), ("active=0", "active=1"),
            ("pinned=14", "pinned=13"), ("held_refused=1", "held_refused=0"),
            ("freed=14", "freed=13"), ("double_free_denied=1", "double_free_denied=0"),
        ):
            with self.subTest(a=a,b=b):
                self.assertFalse(validate(log().replace(a,b), 33, 4))

    def test_frame_and_destination_ownership(self):
        for a,b in (
            ("src=1", "src=0"), ("dst=2", "dst=1"), ("slot=1 src=2", "slot=0 src=2"),
            ("root=0x26000 src", "root=0x36000 src"),
            ("dst_rsp0=0xffff800000008000", "dst_rsp0=0xffff800000004000"),
            ("gprs=15", "gprs=14"), ("claims=1", "claims=2"), ("resumed=1", "resumed=0"),
            ("stack_word=0x51001110", "stack_word=0x51003310"),
            ("saved_rip=0x8000401064", "saved_rip=0x8000401077"),
            ("final_rip=0x8000401077", "final_rip=0x800040106b"),
            ("user_rsp=0x8000403ff8", "user_rsp=0x8000404000"),
            ("0x35000,", "0x25000,"),
        ):
            with self.subTest(a=a,b=b):
                self.assertFalse(validate(log().replace(a,b), 33, 4))

    def test_rf_normalization_only_and_branch_flags(self):
        for a,b in (
            ("irq_flags=0x10246", "irq_flags=0x12246"),
            ("resume_flags=0x246", "resume_flags=0x10246"),
            ("irq_flags=0x10246", "irq_flags=0x203"),
            ("irq_flags=0x246 resume_flags=0x246", "irq_flags=0x203 resume_flags=0x203"),
            ("final_flags=0x203", "final_flags=0x3"),
        ):
            with self.subTest(a=a,b=b):
                self.assertFalse(validate(log().replace(a,b), 33, 4))

    def test_error_markers_fail_closed(self):
        for marker in ("WOLFOS_AP_RING3_TIMER_MIGRATE_ERROR", "WOLFOS_AP_RING3_DUAL_ERROR", "WOLFOS_EXCEPTION_PF"):
            self.assertFalse(validate(log()+"\n"+marker, 33, 4))


if __name__ == "__main__":
    unittest.main()
