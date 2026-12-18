#!/usr/bin/env python3
"""Adversarial tests for the preemptive work-stealing scheduler validator."""
import unittest

from ap_sched_smoke import SLICES, TASKS, TOTAL, check_evidence


def plan(cpus):
    """A plausible run: the seeder ran its six seeding slices and some
    more; each thief stole and migrated at least one preempted task."""
    aps = list(range(1, cpus))
    thieves = aps[1:]
    per_thief = 6
    seeder = TOTAL - per_thief * len(thieves)
    cpu_rows = [dict(index=1, role="seeder", slices=seeder, irqs=seeder, steals=0,
                     migrations=0, empty=0)]
    for index in thieves:
        cpu_rows.append(dict(index=index, role="thief", slices=per_thief, irqs=per_thief,
                             steals=2, migrations=2, empty=0))
    task_rows = []
    for task in range(TASKS):
        if task < len(thieves):
            mask = (1 << 1) | (1 << thieves[task])
            hops = 1
        else:
            mask = 1 << 1
            hops = 0
        task_rows.append(dict(index=task, slices=SLICES, preempts=SLICES, mask=mask,
                              hops=hops, steps=1000 + task, digest=1, canary=1))
    return cpu_rows, task_rows


def log(cpus=4, cpu_rows=None, task_rows=None, ok_overrides=None, extra_before_ok=""):
    aps = cpus - 1
    thieves = aps - 1
    base_cpu, base_task = plan(cpus)
    cpu_rows = base_cpu if cpu_rows is None else cpu_rows
    task_rows = base_task if task_rows is None else task_rows
    lines = [
        "WOLFOS_BOOT_INFO start",
        f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={aps}",
        f"WOLFOS_AP_SCHED_BEGIN cpus={cpus} aps={aps} seeder=1 thieves={thieves} "
        "tasks=6 slices=6 vector=0xe4",
    ]
    for t in task_rows:
        lines.append(
            f"WOLFOS_AP_SCHED_TASK index={t['index']} slices={t['slices']} "
            f"preempts={t['preempts']} cpus={t['mask']:#x} hops={t['hops']} "
            f"steps={t['steps']} digest_ok={t['digest']} canary={t['canary']}"
        )
    for c in cpu_rows:
        lines.append(
            f"WOLFOS_AP_SCHED_CPU index={c['index']} apic={c.get('apic', c['index'])} "
            f"role={c['role']} slices={c['slices']} timer_irqs={c['irqs']} "
            f"steals={c['steals']} migrations={c['migrations']} empty={c['empty']}"
        )
    lines.append(
        "WOLFOS_AP_SCHED_WAKE task=0 blocked_after=1 blocked_cpu=1 wake_cpu=2 "
        f"resume_cpu=2 parked_timer_irqs=5 frozen_steps=10 final_steps={task_rows[0]['steps']}"
    )
    lines.append(f"WOLFOS_AP_SCHED_STALE rejected={TOTAL - TASKS}")
    if extra_before_ok:
        lines.append(extra_before_ok)
    ok = dict(
        cpus=cpus, aps=aps, thieves=thieves, slices=sum(c["slices"] for c in cpu_rows),
        timer_irqs=sum(c["irqs"] for c in cpu_rows), steals=sum(c["steals"] for c in cpu_rows),
        migrations=sum(c["migrations"] for c in cpu_rows),
        task_hops=sum(t["hops"] for t in task_rows),
        tasks_moved=sum(bin(t["mask"]).count("1") > 1 for t in task_rows),
        empty_slices=sum(c["empty"] for c in cpu_rows), pushes=TOTAL, tasks_ok=TASKS,
    )
    ok.update(ok_overrides or {})
    lines.append(
        f"WOLFOS_AP_SCHED_OK cpus={ok['cpus']} aps={ok['aps']} thieves={ok['thieves']} "
        f"tasks=6 slices={ok['slices']} timer_irqs={ok['timer_irqs']} steals={ok['steals']} "
        f"migrations={ok['migrations']} task_hops={ok['task_hops']} "
        f"tasks_moved={ok['tasks_moved']} empty_slices={ok['empty_slices']} "
        f"pushes={ok['pushes']} tasks_ok={ok['tasks_ok']} owner_conflicts=0 xmm_bad=0 "
        "cookie_bad=0 queues_empty=1 bsp_ran=0 bsp_if=0 unexpected_ipi=0 spurious=0"
    )
    lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class ApSchedEvidenceTests(unittest.TestCase):
    def test_genuine_three_four_and_five_cpu_evidence_is_accepted(self):
        for cpus in (3, 4, 5):
            self.assertIsNone(check_evidence(log(cpus), cpus), cpus)

    def test_two_cpus_cannot_prove_stealing(self):
        self.assertIsNotNone(check_evidence(log(4), 2))

    def test_forbidden_markers_fail(self):
        for marker in ("WOLFOS_AP_SCHED_ERROR reason=x", "WOLFOS_EXCEPTION_GP", "WOLFOS_PANIC"):
            self.assertIn("forbidden", check_evidence(log(4, extra_before_ok=marker), 4))

    def test_log_from_a_different_cpu_count_fails(self):
        self.assertIsNotNone(check_evidence(log(3), 4))
        self.assertIsNotNone(check_evidence(log(5), 4))

    def test_duplicate_or_missing_lines_fail(self):
        good = log(4)
        ok_line = next(line for line in good.splitlines() if line.startswith("WOLFOS_AP_SCHED_OK"))
        self.assertIsNotNone(check_evidence(good.replace(ok_line, ok_line + "\n" + ok_line), 4))
        task_line = next(line for line in good.splitlines() if line.startswith("WOLFOS_AP_SCHED_TASK"))
        self.assertIsNotNone(check_evidence(good.replace(task_line + "\n", ""), 4))
        cpu_line = next(line for line in good.splitlines() if line.startswith("WOLFOS_AP_SCHED_CPU"))
        self.assertIsNotNone(check_evidence(good.replace(cpu_line + "\n", ""), 4))
        self.assertIsNotNone(check_evidence(good.replace("WOLFOS_BOOT_OK", "WOLFOS_BOOT"), 4))

    def test_task_that_lost_state_or_slices_fails(self):
        for key, value in (("digest", 0), ("canary", 0), ("slices", 5), ("preempts", 5), ("steps", 0)):
            cpu_rows, task_rows = plan(4)
            task_rows[2][key] = value
            self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4), key)

    def test_stale_claim_evidence_is_required_exact_and_unique(self):
        good = log(4)
        marker = f"WOLFOS_AP_SCHED_STALE rejected={TOTAL - TASKS}"
        for changed in (
            good.replace(marker + "\n", ""),
            good.replace(marker, marker + "\n" + marker),
            good.replace(marker, f"WOLFOS_AP_SCHED_STALE rejected={TOTAL - TASKS - 1}"),
            good.replace(marker, f"WOLFOS_AP_SCHED_STALE rejected={TOTAL - TASKS + 1}"),
            good.replace(marker, "WOLFOS_AP_SCHED_STALE invalid"),
        ):
            self.assertIsNotNone(check_evidence(changed, 4))

    def test_wake_line_is_required_and_unique(self):
        good = log(4)
        wake = next(line for line in good.splitlines() if line.startswith("WOLFOS_AP_SCHED_WAKE"))
        self.assertIsNotNone(check_evidence(good.replace(wake + "\n", ""), 4))
        self.assertIsNotNone(check_evidence(good.replace(wake, wake + "\n" + wake), 4))
        self.assertIsNotNone(check_evidence(good.replace(wake, wake + "\nWOLFOS_AP_SCHED_WAKE malformed"), 4))
        self.assertIsNotNone(check_evidence(good.replace(wake + "\n", "") + wake + "\n", 4))

    def test_wake_proves_the_park_interval_and_cross_cpu_resume(self):
        good = log(4)
        for field, before, after in (
            ("blocked_after", 1, 2),
            ("blocked_cpu", 1, 2),
            ("wake_cpu", 2, 1),
            ("resume_cpu", 2, 1),
            ("resume_cpu", 2, 3),  # Valid AP absent from task 0's CPU mask.
            ("parked_timer_irqs", 5, 4),
            ("frozen_steps", 10, 1000),
            ("final_steps", 1000, 1001),
        ):
            with self.subTest(field=field, after=after):
                changed = good.replace(f"{field}={before}", f"{field}={after}")
                self.assertIsNotNone(check_evidence(changed, 4))

    def test_task_on_the_bsp_or_an_absent_cpu_fails(self):
        for mask in (0b11, 1 << 4, 0):
            cpu_rows, task_rows = plan(4)
            task_rows[0]["mask"] = mask
            self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4), mask)

    def test_task_on_two_cpus_needs_a_move(self):
        cpu_rows, task_rows = plan(4)
        task_rows[0]["hops"] = 0
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))

    def test_thief_that_never_moved_a_task_fails(self):
        for key in ("steals", "migrations"):
            cpu_rows, task_rows = plan(4)
            cpu_rows[1][key] = 0
            self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4), key)

    def test_timer_count_must_match_slices(self):
        cpu_rows, task_rows = plan(4)
        cpu_rows[0]["irqs"] += 1
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))

    def test_lost_or_extra_slices_fail(self):
        cpu_rows, task_rows = plan(4)
        cpu_rows[0]["slices"] -= 1
        cpu_rows[0]["irqs"] -= 1
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))

    def test_seeder_must_run_its_seeding_slices(self):
        cpu_rows, task_rows = plan(3)
        moved = cpu_rows[0]["slices"] - (TASKS - 1)
        cpu_rows[0]["slices"] = cpu_rows[0]["irqs"] = TASKS - 1
        cpu_rows[1]["slices"] += moved
        cpu_rows[1]["irqs"] += moved
        self.assertIsNotNone(check_evidence(log(3, cpu_rows, task_rows), 3))

    def test_wrong_roles_and_apic_ids_fail(self):
        cpu_rows, task_rows = plan(4)
        cpu_rows[1]["role"] = "seeder"
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))
        cpu_rows, task_rows = plan(4)
        cpu_rows[2]["apic"] = 7
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))

    def test_summary_must_match_the_detail_lines(self):
        for key, value in (("steals", 99), ("migrations", 99), ("task_hops", 0),
                           ("tasks_moved", 0), ("empty_slices", 3), ("pushes", 35),
                           ("tasks_ok", 5), ("slices", 35)):
            self.assertIsNotNone(check_evidence(log(4, ok_overrides={key: value}), 4), key)

    def test_no_task_on_several_cpus_fails(self):
        cpu_rows, task_rows = plan(4)
        for row in task_rows:
            row["mask"] = 1 << 1
            row["hops"] = 0
        self.assertIsNotNone(check_evidence(log(4, cpu_rows, task_rows), 4))

    def test_more_task_moves_than_migrations_fails(self):
        cpu_rows, task_rows = plan(3)
        task_rows[0]["hops"] = 9
        self.assertIsNotNone(check_evidence(log(3, cpu_rows, task_rows), 3))

    def test_lines_out_of_order_fail(self):
        good = log(4)
        lines = good.splitlines()
        begin = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_AP_SCHED_BEGIN"))
        ok = next(i for i, line in enumerate(lines) if line.startswith("WOLFOS_AP_SCHED_OK"))
        lines[begin], lines[ok] = lines[ok], lines[begin]
        self.assertIsNotNone(check_evidence("\n".join(lines) + "\n", 4))


if __name__ == "__main__":
    unittest.main()
