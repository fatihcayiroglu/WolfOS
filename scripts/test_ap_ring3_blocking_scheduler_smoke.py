"""Reject incomplete, reordered and forged blocked scheduler evidence."""
import unittest
from ap_ring3_blocking_scheduler_smoke import PREFIX, COUNTS, SCHED, waiting, wake, terminal, validate
from ap_ring3_fx_migration_smoke import expected_signature
from test_ap_ring3_dual_elf_smoke import log as dual_log
from test_ap_ring3_repeated_scheduler_smoke import log as repeat_log
from ap_ring3_repeated_scheduler_smoke import validate as validate_repeat


def log(cpus=4):
    rows = dual_log(cpus).splitlines()
    roots = (0x26000, 0x36000)
    stacks = (0xffff800000004000, 0xffff800000008000)
    evidence = [waiting(1, roots[0], stacks[0])]
    for n in range(1, 4):
        evidence.append(PREFIX + f"TICK round={n} cpu=2 root={roots[1]:#x} rsp0={stacks[1]:#x} "
                        f"sig={expected_signature(1):#x} rip=0x8000401132 irq_flags=0x10246 resume_flags=0x246 "
                        "progress=1 eoi=1 blocked=1 queued=1 idle_empty=1 active=0 pinned=14 reap_refused=1")
    evidence += [wake(1, 2), terminal(0, 2, roots[0], stacks[1]), terminal(1, 1, roots[1], stacks[0]), SCHED]
    return "\n".join(rows[:2] + evidence + [
        rows[2].replace("WOLFOS_AP_RING3_DUAL_", PREFIX),
        rows[3].replace("WOLFOS_AP_RING3_DUAL_", PREFIX).replace(" traps=2 restored=", " traps=5 restored="),
        rows[4].replace("WOLFOS_AP_RING3_DUAL_", PREFIX).replace("first_traps=2 iret_returns=2", COUNTS),
    ])


class BlockSchedulerProof(unittest.TestCase):
    def test_valid(self):
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))
        self.assertTrue(validate(log().replace("irq_flags=0x10246", "irq_flags=0x246"), 33, 4))

    def test_required_rows_ordered_unique(self):
        rows = log().splitlines()
        for i, row in enumerate(rows):
            self.assertFalse(validate("\n".join(rows[:i]+rows[i+1:]), 33, 4))
            self.assertFalse(validate(log()+"\n"+row, 33, 4))
            if i+1 < len(rows):
                altered = rows[:]
                altered[i], altered[i+1] = altered[i+1], altered[i]
                self.assertFalse(validate("\n".join(altered), 33, 4))

    def test_old_modes_and_error_markers(self):
        for bad in (dual_log(), repeat_log(), log()+"\nWOLFOS_AP_RING3_BLOCK_ERROR",
                    log()+"\nWOLFOS_AP_RING3_DUAL_ERROR", log()+"\nWOLFOS_EXCEPTION_GP"):
            self.assertFalse(validate(bad, 33, 4))
        self.assertFalse(validate_repeat(repeat_log()+"\n"+PREFIX+"WAIT", 33, 4))
        self.assertFalse(validate(log(), 0, 4))
        self.assertFalse(validate(log(), 33, 3))

    def test_forged_evidence(self):
        for old,new in (
            ("generation=1", "generation=2"), ("syscall=1", "syscall=0"), ("timer=0", "timer=1"),
            ("round=3", "round=2"), ("TICK round=1 cpu=2", "TICK round=1 cpu=1"),
            ("root=0x36000 rsp0=", "root=0x26000 rsp0="),
            ("rsp0=0xffff800000008000", "rsp0=0xffff800000004000"),
            ("sig=0x862215095fddd901", "sig=0x2ab22b25187d32bd"),
            ("rip=0x8000401132", "rip=0x8000401145"), ("irq_flags=0x10246", "irq_flags=0x20246"),
            ("resume_flags=0x246", "resume_flags=0x10246"), ("progress=1", "progress=0"),
            ("eoi=1", "eoi=0"), ("blocked=1", "blocked=0"), ("queued=1", "queued=2"),
            ("idle_empty=1", "idle_empty=0"), ("active=0", "active=1"), ("pinned=14", "pinned=13"),
            ("reap_refused=1", "reap_refused=0"), ("after_ticks=3", "after_ticks=2"),
            ("source=1 destination=2", "source=1 destination=1"),
            ("duplicate_denied=1", "duplicate_denied=0"), ("cancel_denied=1", "cancel_denied=0"),
            ("TERMINAL slot=0 cpu=2", "TERMINAL slot=0 cpu=1"), ("baseline=1", "baseline=0"),
            ("gprs=15", "gprs=14"), ("xmm=16", "xmm=15"), ("x87=8", "x87=7"),
            ("wakes=1", "wakes=2"), ("timers=3", "timers=2"), ("eois=3", "eois=2"),
            ("local_resumes=2", "local_resumes=1"), ("migrations=2", "migrations=1"),
            ("stale_claims=6", "stale_claims=5"), ("stale_wait_ops=2", "stale_wait_ops=1"),
            ("slots_scrubbed=4", "slots_scrubbed=3"), ("queue_empty=1", "queue_empty=0"),
            ("traps=5", "traps=4"), ("block_traps=1", "block_traps=0"),
            ("dispatch_iret_returns=4", "dispatch_iret_returns=3"), ("scrubbed=14", "scrubbed=13"),
            ("freed=14", "freed=13"), ("pmm_no_leak=1", "pmm_no_leak=0"),
        ):
            with self.subTest(old=old):
                self.assertFalse(validate(log().replace(old,new), 33, 4))


if __name__ == "__main__":
    unittest.main()
