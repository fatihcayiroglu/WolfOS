#!/usr/bin/env python3
"""Adversarial tests for the work-stealing serial-log validator."""
import unittest

from ap_steal_smoke import JOBS, check_evidence


def split(cpus):
    """A plausible division of the jobs: the owner keeps some, each thief
    steals the rest in near-equal parts."""
    thieves = cpus - 2
    owner = 60
    rest = JOBS - owner
    shares = [rest // thieves] * thieves
    shares[0] += rest - sum(shares)
    return owner, shares


def log(cpus=4, owner=None, shares=None, retries=None, refused=None, full=3,
        extra_before_ok="", once=JOBS, results=JOBS):
    aps = cpus - 1
    thieves = aps - 1
    base_owner, base_shares = split(cpus)
    owner = base_owner if owner is None else owner
    shares = base_shares if shares is None else shares
    retries = retries if retries is not None else [0] + [2] * thieves
    refused = 2 + 2 * thieves if refused is None else refused
    lines = [
        "WOLFOS_BOOT_INFO start",
        f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={aps}",
        f"WOLFOS_AP_STEAL_BEGIN cpus={cpus} aps={aps} owner=1 thieves={thieves} "
        "jobs=192 capacity=64 pushes_per_pop=4",
        f"WOLFOS_AP_STEAL_CPU index=1 apic=1 role=owner executed={owner} steals=0 "
        f"retries={retries[0]}",
    ]
    for number, share in enumerate(shares):
        index = number + 2
        lines.append(
            f"WOLFOS_AP_STEAL_CPU index={index} apic={index} role=thief "
            f"executed={share} steals={share} retries={retries[index - 1]}"
        )
    if extra_before_ok:
        lines.append(extra_before_ok)
    executed = owner + sum(shares)
    lines.append(
        f"WOLFOS_AP_STEAL_OK cpus={cpus} aps={aps} owner=1 thieves={thieves} "
        f"jobs=192 capacity=64 executed={executed} owner_ran={owner} "
        f"stolen={sum(shares)} exactly_once={once} results_ok={results} "
        f"full_pushes={full} retries={sum(retries)} wrong_cpu_refused={refused} "
        "deque_empty=1 bsp_ran=0 bsp_if=0 unexpected_ipi=0 spurious=0"
    )
    lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class ApStealEvidenceTests(unittest.TestCase):
    def test_genuine_three_four_and_five_cpu_evidence_is_accepted(self):
        for cpus in (3, 4, 5):
            self.assertIsNone(check_evidence(log(cpus), cpus), cpus)

    def test_needs_a_thief(self):
        self.assertIn("thief", check_evidence(log(4), 2))

    def test_cpu_count_mismatch_is_refused(self):
        self.assertIsNotNone(check_evidence(log(4), 5))
        self.assertIsNotNone(check_evidence(log(5), 4))

    def test_error_markers_are_refused(self):
        for marker in ("WOLFOS_AP_STEAL_ERROR reason=x", "WOLFOS_EXCEPTION_GP",
                       "WOLFOS_PANIC", "WOLFOS_AP_STEAL_TEST_FAILED"):
            self.assertIsNotNone(check_evidence(log(extra_before_ok=marker), 4), marker)

    def test_a_thief_that_stole_nothing_is_refused(self):
        self.assertIn("thief 3", check_evidence(log(4, owner=60 + 66, shares=[66, 0]), 4))

    def test_owner_that_ran_nothing_or_stole_is_refused(self):
        self.assertIsNotNone(check_evidence(log(4, owner=0, shares=[96, 96]), 4))
        output = log(4).replace("role=owner executed=60 steals=0", "role=owner executed=60 steals=1")
        self.assertIsNotNone(check_evidence(output, 4))

    def test_lost_or_duplicated_jobs_are_refused(self):
        self.assertIsNotNone(check_evidence(log(4, owner=59), 4))
        self.assertIsNotNone(check_evidence(log(4, owner=61), 4))
        self.assertIsNotNone(check_evidence(log(4, once=191), 4))
        self.assertIsNotNone(check_evidence(log(4, results=191), 4))

    def test_thief_executions_must_equal_its_steals(self):
        output = log(4).replace("index=2 apic=2 role=thief executed=66 steals=66",
                                "index=2 apic=2 role=thief executed=66 steals=65")
        self.assertIsNotNone(check_evidence(output, 4))

    def test_summary_must_match_the_per_ap_lines(self):
        output = log(4).replace("stolen=132", "stolen=131").replace("owner_ran=60", "owner_ran=61")
        self.assertIsNotNone(check_evidence(output, 4))
        self.assertIsNotNone(check_evidence(log(4).replace("retries=4 wrong", "retries=5 wrong"), 4))

    def test_wrong_cpu_refusals_must_cover_bsp_and_each_thief(self):
        self.assertIsNotNone(check_evidence(log(4, refused=5), 4))

    def test_missing_duplicated_or_malformed_lines_are_refused(self):
        good = log(4)
        lines = good.splitlines()
        for drop in range(1, len(lines)):
            output = "\n".join(lines[:drop] + lines[drop + 1:]) + "\n"
            self.assertIsNotNone(check_evidence(output, 4), lines[drop])
        for duplicate in range(1, len(lines) - 1):
            output = "\n".join(lines[:duplicate + 1] + [lines[duplicate]]
                               + lines[duplicate + 1:]) + "\n"
            self.assertIsNotNone(check_evidence(output, 4), lines[duplicate])
        self.assertIsNotNone(check_evidence(good.replace("deque_empty=1", "deque_empty=0"), 4))
        self.assertIsNotNone(check_evidence(good.replace("bsp_ran=0", "bsp_ran=1"), 4))

    def test_wrong_cpu_identity_is_refused(self):
        self.assertIsNotNone(check_evidence(log(4).replace("index=2 apic=2", "index=2 apic=0"), 4))
        self.assertIsNotNone(check_evidence(log(4).replace("index=3 apic=3", "index=0 apic=0"), 4))

    def test_out_of_order_evidence_is_refused(self):
        lines = log(4).splitlines()
        ok = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_AP_STEAL_OK"))
        moved = lines[:2] + [lines[ok]] + lines[2:ok] + lines[ok + 1:]
        self.assertIsNotNone(check_evidence("\n".join(moved) + "\n", 4))


if __name__ == "__main__":
    unittest.main()
