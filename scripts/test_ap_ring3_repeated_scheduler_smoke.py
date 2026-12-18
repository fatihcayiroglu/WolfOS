"""Negative acceptance tests for every repeated scheduler evidence row."""
import unittest
from ap_ring3_repeated_scheduler_smoke import PREFIX, COUNTS, SCHED, gap, terminal, validate
from ap_ring3_fx_migration_smoke import expected_signature
from test_ap_ring3_dual_elf_smoke import log as dual_log
from test_ap_ring3_fx_migration_smoke import log as fx_log


def log(cpus=4):
    rows = dual_log(cpus).splitlines()
    roots = (0x26000, 0x36000)
    stacks = (0xffff800000004000, 0xffff800000008000)
    repeat = [gap(n) for n in range(1, 6)]
    for n in range(1, 6):
        for slot in range(2):
            src = slot ^ ((n-1) & 1)
            dst = src ^ 1
            repeat.append(PREFIX + f"SLICE round={n} slot={slot} src={src+1} dst={dst+1} "
                          f"root={roots[slot]:#x} src_rsp0={stacks[src]:#x} dst_rsp0={stacks[dst]:#x} "
                          f"sig={expected_signature(slot):#x} rip=0x8000401132 irq_flags=0x10246 resume_flags=0x246 "
                          "progress=1 eoi=1 claim=1 scrubbed=1")
    repeat += [terminal(0, 2), terminal(1, 1), SCHED]
    return "\n".join(rows[:2] + repeat + [
        row.replace("WOLFOS_AP_RING3_DUAL_", PREFIX).replace(" traps=2 restored=", " traps=7 restored=")
        .replace("first_traps=2 iret_returns=2", COUNTS) for row in rows[2:]
    ])


class RepeatedSchedulerProof(unittest.TestCase):
    def test_valid(self):
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))
        self.assertTrue(validate(log().replace("irq_flags=0x10246", "irq_flags=0x246"), 33, 4))

    def test_all_rows_required_ordered_and_unique(self):
        rows = log().splitlines()
        for i, row in enumerate(rows):
            self.assertFalse(validate("\n".join(rows[:i]+rows[i+1:]), 33, 4))
            self.assertFalse(validate(log()+"\n"+row, 33, 4))
            if i+1 < len(rows):
                changed = rows[:]
                changed[i], changed[i+1] = changed[i+1], changed[i]
                self.assertFalse(validate("\n".join(changed), 33, 4))

    def test_rejects_other_modes_and_failed_boot(self):
        for bad in (dual_log(), fx_log(), log()+"\nWOLFOS_AP_RING3_DUAL_ERROR",
                    log()+"\nWOLFOS_AP_RING3_REPEAT_ERROR", log()+"\nWOLFOS_EXCEPTION_PF"):
            self.assertFalse(validate(bad, 33, 4))
        self.assertFalse(validate(log(), 0, 4))
        self.assertFalse(validate(log(), 33, 3))

    def test_forged_proof(self):
        for old,new in (
            ("round=5", "round=4"), ("queued=2", "queued=1"), ("active=0", "active=1"),
            ("done=0", "done=1"), ("pinned=14", "pinned=13"), ("reap_refused=1", "reap_refused=0"),
            ("src=1 dst=2", "src=1 dst=1"), ("root=0x26000 src_rsp0", "root=0x36000 src_rsp0"),
            ("src_rsp0=0xffff800000004000", "src_rsp0=0xffff800000008000"),
            ("dst_rsp0=0xffff800000004000", "dst_rsp0=0xffff800000008000"),
            ("sig=0x2ab22b25187d32bd", "sig=0x862215095fddd901"),
            ("rip=0x8000401132", "rip=0x8000401145"), ("irq_flags=0x10246", "irq_flags=0x20246"),
            ("resume_flags=0x246", "resume_flags=0x10246"), ("progress=1", "progress=0"),
            ("eoi=1", "eoi=0"), ("claim=1", "claim=0"), ("scrubbed=1", "scrubbed=0"),
            ("stale_queued=10", "stale_queued=9"), ("stale_running=8", "stale_running=7"),
            ("queue_empty=1", "queue_empty=0"), ("voluntary=0", "voluntary=1"),
            ("timers=10", "timers=9"), ("migrations=10", "migrations=9"), ("eois=10", "eois=9"),
            ("slots_scrubbed=10", "slots_scrubbed=9"), ("slices=5", "slices=4"),
            ("gprs=15", "gprs=14"), ("xmm=16", "xmm=15"), ("x87=8", "x87=7"),
            ("baseline=1", "baseline=0"), ("TERMINAL slot=0 cpu=2", "TERMINAL slot=0 cpu=1"),
            ("traps=7", "traps=6"), ("timer_traps=10", "timer_traps=9"),
            ("migration_iret_returns=10", "migration_iret_returns=9"), ("freed=14", "freed=13"),
            ("pmm_no_leak=1", "pmm_no_leak=0"),
        ):
            with self.subTest(old=old):
                self.assertFalse(validate(log().replace(old,new), 33, 4))


if __name__ == "__main__":
    unittest.main()
