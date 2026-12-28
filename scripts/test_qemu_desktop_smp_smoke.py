"""The SMP smoke's log checks (ADR-0363 to ADR-0369), on made-up logs."""
import os
import threading
import unittest

from qemu_desktop_smp_smoke import STALLED, check, check_idle, check_keys, check_usage, key_bytes, plan, simd_move, typed, vcpu_seconds


def log(cpus: int, *, fpu: str = "xsave+avx", simd_exit: int = 0, recall: bool = True,
        pinned_end: int = 2, spread: bool = True, leak: bool = False, round_ok: bool = True,
        simd_moved: bool = True, pcid: bool = True, warm: int = 30, pin_recall: bool = True) -> list[str]:
    spins, pinned = plan(cpus)
    rows = [f"WOLFOS_SMP_DESKTOP_PREPARED ok={int(cpus > 1)} cpus={cpus} aps={cpus - 1}",
            f"WOLFOS_APP_FPU mode={fpu} xcr0=0x7 bytes=832",
            f"WOLFOS_APP_PCID cpuid_pcid={int(pcid)} cpuid_invpcid=0 enabled={int(pcid)} invpcid=0"]
    rows += [f"WOLFOS_SMP_DESKTOP_AP cpu={c} online=1" for c in range(1, cpus)]
    home = {}
    for pid in range(1, spins + 1):
        rows.append(f"WOLFOS_APP_SPAWN name=spin pid={pid} frames=7")
        home[pid] = (pid if spread else 1) if cpus > 1 else 0
    for pid in (spins + 1, spins + 2):
        rows.append(f"WOLFOS_APP_SPAWN name=simd pid={pid} frames=7")
    moved = simd_move(cpus)
    if moved:
        rows.append(f"WOLFOS_APP_AFFINITY pid={moved[0]} mask=0x1")
    if pinned:
        rows.append("WOLFOS_APP_AFFINITY pid=1 mask=0x4")
        if home[1] != 2:
            if pin_recall:
                rows.append(f"WOLFOS_APP_RECALL pid=1 cpu={home[1]} why=affinity")
                rows.append(f"WOLFOS_APP_RECALLED pid=1 cpu={home[1]}")
            rows.append(f"WOLFOS_APP_MIGRATE pid=1 from={home[1]} to={pinned_end}")
    for pid in (spins + 1, spins + 2):
        if moved and pid == moved[0] and simd_moved:
            rows.append(f"WOLFOS_APP_CPU name=simd pid={pid} cpu=0 ran={1 | 1 << (cpus - 1):#x} slices=26 migrations=1")
            rows.append(f"WOLFOS_APP_SHOOTDOWN pid={pid} targets={1 | 1 << (cpus - 1):#x} acked={1 | 1 << (cpus - 1):#x}")
        else:
            rows.append(f"WOLFOS_APP_CPU name=simd pid={pid} cpu=0 ran=0x1 slices=26 migrations=0")
        rows.append(f"WOLFOS_APP_EXIT name=simd pid={pid} exit={simd_exit} cpl3=1 own_cr3=1 preemptive=1 "
                    "syscalls=26 ticks=40 frames_freed=7 pmm_no_leak=1")
    for pid in range(1, spins + 1):
        cpu = pinned_end if pinned and pid == 1 else home[pid]
        ran = 1 << cpu | (1 << home[pid])
        if cpu and recall:
            rows.append(f"WOLFOS_APP_RECALL pid={pid} cpu={cpu} why=kill")
            rows.append(f"WOLFOS_APP_RECALLED pid={pid} cpu={cpu}")
        rows.append(f"WOLFOS_APP_CPU name=spin pid={pid} cpu={cpu} ran={ran:#x} slices=9 migrations={int(ran != 1 << cpu)}")
        if bin(ran).count("1") > 1:
            acked = ran if round_ok else 1 << cpu
            rows.append(f"WOLFOS_APP_SHOOTDOWN pid={pid} targets={ran:#x} acked={acked:#x}")
        rows.append(f"WOLFOS_APP_EXIT name=spin pid={pid} exit=-9 cpl3=1 own_cr3=1 preemptive=1 "
                    f"syscalls=0 ticks=99 frames_freed=7 pmm_no_leak={int(not leak)}")
    rows.append(f"WOLFOS_SMP_REPORT moves=1 recalls=1 rounds=1 acks=2 tlb={'pcid' if pcid else 'flush'} "
                f"warm={warm if pcid else 0} cold={4 if pcid else 0} fpu={fpu}")
    return rows


class SmpSmokeTests(unittest.TestCase):
    def test_every_cpu_count_passes_when_the_log_shows_it_all(self):
        for cpus in (1, 2, 4, 8, 16):
            with self.subTest(cpus=cpus):
                self.assertIn(f"{cpus} CPUs", check(log(cpus), cpus, "xsave+avx"))

    def test_spins_and_pinning_follow_the_cpu_count(self):
        self.assertEqual(plan(1), (1, False))
        self.assertEqual(plan(2), (1, False))
        self.assertEqual(plan(4), (3, True))
        self.assertEqual(plan(16), (5, True))

    def test_simd_that_saw_another_programs_registers_fails(self):
        with self.assertRaisesRegex(ValueError, "not initial"):
            check(log(4, simd_exit=3), 4, None)
        with self.assertRaisesRegex(ValueError, "changed"):
            check(log(4, simd_exit=4), 4, None)

    def test_a_kill_recall_must_be_taken_and_at_least_one_happen(self):
        with self.assertRaisesRegex(ValueError, "no kill called a running spin back"):
            check(log(4, recall=False), 4, None)
        rows = [r for r in log(4) if r != "WOLFOS_APP_RECALLED pid=3 cpu=3"]
        with self.assertRaisesRegex(ValueError, "was not taken there"):
            check(rows, 4, None)

    def test_the_fpu_mode_is_the_one_the_cpu_model_gives(self):
        with self.assertRaisesRegex(ValueError, "FPU mode fxsr"):
            check(log(2, fpu="fxsr"), 2, "xsave+avx")
        self.assertIn("FPU fxsr", check(log(2, fpu="fxsr"), 2, "fxsr"))

    def test_the_first_simd_must_move_from_an_ap_to_the_bsp(self):
        self.assertIn("moved to the BSP in mid-run", check(log(4), 4, None))
        with self.assertRaisesRegex(ValueError, "did not move from an AP"):
            check(log(4, simd_moved=False), 4, None)
        self.assertIsNone(simd_move(1))

    def test_pcid_must_keep_some_entries_when_on(self):
        self.assertIn("TLB pcid (30 slices kept", check(log(4), 4, None))
        self.assertIn("TLB flush", check(log(4, pcid=False), 4, None))
        with self.assertRaisesRegex(ValueError, "0 slices kept"):
            check(log(4, warm=0), 4, None)

    def test_the_running_spin_is_called_back_before_it_moves(self):
        with self.assertRaisesRegex(ValueError, "without a recall taken there first"):
            check(log(4, pin_recall=False), 4, None)

    def test_a_slice_that_ended_as_the_recall_arrived_counts_as_taken_back(self):
        rows = [r.replace("WOLFOS_APP_RECALLED pid=1 cpu=1", "WOLFOS_APP_RECALL_CROSSED pid=1 cpu=1 by=timer")
                for r in log(8)]
        self.assertIn("WOLFOS_APP_RECALL_CROSSED pid=1 cpu=1 by=timer", rows)
        self.assertTrue(check(rows, 8, None).startswith("8 CPUs"))
        # Crossed or taken, it must come back on the AP it was called from.
        rows = [r.replace("WOLFOS_APP_RECALLED pid=1 cpu=1", "WOLFOS_APP_RECALL_CROSSED pid=1 cpu=3 by=timer")
                for r in log(8)]
        with self.assertRaisesRegex(ValueError, "without a recall taken there first"):
            check(rows, 8, None)

    def test_a_crossed_kill_recall_is_not_counted_as_a_call_back_by_ipi(self):
        rows = [r.replace("WOLFOS_APP_RECALLED pid=3 cpu=3", "WOLFOS_APP_RECALL_CROSSED pid=3 cpu=3 by=timer")
                for r in log(4)]
        self.assertIn("2 kills called back by IPI", check(rows, 4, None))

    def test_the_pinned_spin_ends_on_its_cpu(self):
        with self.assertRaisesRegex(ValueError, "pinned spin ended on CPU 3"):
            check(log(4, pinned_end=3), 4, None)

    def test_spins_must_spread_over_the_aps(self):
        with self.assertRaisesRegex(ValueError, "ran on APs"):
            check(log(8, spread=False), 8, None)

    def test_leaks_and_missing_acknowledgements_fail(self):
        with self.assertRaisesRegex(ValueError, "left frames"):
            check(log(4, leak=True), 4, None)
        with self.assertRaisesRegex(ValueError, "TLB round"):
            check(log(4, round_ok=False), 4, None)

    def test_missing_aps_fail(self):
        rows = [r for r in log(8) if r != "WOLFOS_SMP_DESKTOP_AP cpu=7 online=1"]
        with self.assertRaisesRegex(ValueError, "APs online"):
            check(rows, 8, None)

    def test_a_core_that_spins_with_nothing_to_run_fails(self):
        asleep = [2.0, 0.2, 0.3, 0.1]
        self.assertEqual(check_idle([asleep, asleep], 4), "idle: first CPU at most 2.0%, others 0.3%")
        self.assertEqual(check_idle([[2.0], [3.0]], 1), "idle: first CPU at most 3.0%")
        spins = [1.0, 0.2, 99.0, 0.1]
        with self.assertRaisesRegex(ValueError, "CPU 2 used 99.0% .* before any program"):
            check_idle([spins, asleep], 4)
        with self.assertRaisesRegex(ValueError, "CPU 2 used 99.0% .* after the last program"):
            check_idle([asleep, spins], 4)
        with self.assertRaisesRegex(ValueError, "CPU 0 used 99.0%"):
            check_idle([[99.0, 0.1], [1.0, 0.1]], 2)

    def test_the_report_must_count_busy_and_sleeping_cores_right(self):
        def report(*cores: tuple[str, int, int]) -> list[str]:
            return [f"WOLFOS_SMP_CORE cpu={cpu} state={state} queue={queue} busy={busy} waiting=0"
                    for cpu, (state, queue, busy) in enumerate(cores)]
        boot, spin, free = ("boot", 0, 0), ("online", 1, 100), ("online", 0, 0)
        self.assertIn("1 busy APs", check_usage(report(boot, spin, free), 3))
        self.assertIn("1 busy APs", check_usage(report(boot, spin, ("fault", 0, 100)), 3))
        with self.assertRaisesRegex(ValueError, "CPU 1 0% busy with 1"):
            check_usage(report(boot, ("online", 1, 0), free), 3)
        with self.assertRaisesRegex(ValueError, "CPU 2 100% busy with 0"):
            check_usage(report(boot, spin, ("online", 0, 100)), 3)
        with self.assertRaisesRegex(ValueError, "of 3"):
            check_usage(report(boot, spin), 3)

    def test_both_idle_windows_must_cover_every_cpu(self):
        for windows in ([], [[1.0, 0.1]], [[1.0, 0.1], [1.0]]):
            with self.subTest(windows=windows), self.assertRaisesRegex(ValueError, "two idle windows"):
                check_idle(windows, 2)

    def test_only_the_stopped_ap_may_spin_and_only_once_it_stopped(self):
        asleep, spins = [1.0, 0.1, 0.1, 0.1], [1.0, 0.1, 0.1, 0.1]
        spins[STALLED] = 100.0
        self.assertIn("others 0.1%", check_idle([asleep, spins], 4, stall=True))
        with self.assertRaisesRegex(ValueError, f"CPU {STALLED} used"):
            check_idle([spins, asleep], 4, stall=True)
        other = [1.0, 0.1, 0.1, 100.0]
        with self.assertRaisesRegex(ValueError, "CPU 3 used"):
            check_idle([asleep, other], 4, stall=True)

    def test_thread_time_is_read_per_thread(self):
        me = threading.get_native_id()
        before = vcpu_seconds(os.getpid(), [me])[0]
        while vcpu_seconds(os.getpid(), [me])[0] < before + 0.05:
            pass

    def test_typing_uses_the_us_layout(self):
        self.assertEqual(typed("run spin &"), ["r", "u", "n", "spc", "s", "p", "i", "n", "spc", "shift-7", "ret"])
        with self.assertRaises(ValueError):
            typed("a|b")

    def test_key_bytes_count_make_and_break_codes(self):
        self.assertEqual([key_bytes(k) for k in typed("run spin &")], [2] * 9 + [4, 2])
        with self.assertRaisesRegex(ValueError, "no byte count"):
            key_bytes("up")

    @staticmethod
    def counts(irqs: int, eois: int | None = None, dropped: int = 0, lost: int = 0) -> list[str]:
        return [f"WOLFOS_DESKTOP_INPUT keyboard_irqs={irqs} keyboard_eois={irqs if eois is None else eois} "
                f"keyboard_dropped={dropped} keyboard_lost={lost} mouse_irqs=0 mouse_eois=0 mouse_dropped=0 "
                "mouse_lost=0 mouse_resync=0 mouse_overflow=0"]

    def test_every_key_byte_typed_must_arrive(self):
        self.assertEqual(check_keys(self.counts(344), 344), "all 344 key bytes arrived")
        # Three keys QEMU dropped: "taskset 6 0x1" ran as "taskset x1".
        with self.assertRaisesRegex(ValueError, "delivered 338 of the 344"):
            check_keys(self.counts(338), 344)
        with self.assertRaisesRegex(ValueError, "delivered 345 of the 344"):
            check_keys(self.counts(345), 344)
        with self.assertRaisesRegex(ValueError, "dropped=1"):
            check_keys(self.counts(344, dropped=1), 344)
        with self.assertRaisesRegex(ValueError, "lost=1"):
            check_keys(self.counts(344, lost=1), 344)
        with self.assertRaisesRegex(ValueError, "344/343"):
            check_keys(self.counts(344, eois=343), 344)
        with self.assertRaisesRegex(ValueError, "one input count line"):
            check_keys([], 344)


if __name__ == "__main__":
    unittest.main()
