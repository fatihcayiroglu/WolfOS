#!/usr/bin/env python3
"""Adversarial tests for the HPET AP timer serial-log validator."""
import unittest

from hpet_ap_timer_smoke import check_evidence, expected_messages


def log(cpus=4, ticks=8, base="0xfed00000", block_id="0x8086a201", comparators=3,
        timer=2, period_fs=10000000, late=150, retarget=None, periodic_cpu=2,
        counts=None, messages=None, eoi=None, extra="", ok_base=None,
        cpu_lines=None):
    aps = cpus - 1
    want = expected_messages(aps, ticks)
    counts = dict(want) if counts is None else counts
    total = sum(want.values())
    messages = total if messages is None else messages
    eoi = messages if eoi is None else eoi
    retarget = (1, aps) if retarget is None else retarget
    lines = [
        "WOLFOS_BOOT_INFO start",
        f"WOLFOS_HPET_ACPI_OK base={base} block_id={block_id} "
        f"comparators={comparators} vendor=0x8086 sequence=0 min_tick=128",
        f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={aps}",
        f"WOLFOS_HPET_AP_TIMER_BEGIN base={base} timer={timer} comparators={comparators} "
        f"period_fs={period_fs} counter_was_running=0 vector=0x61 cpus={cpus} aps={aps} "
        "one_shot_us=2000 retarget_us=200000 period_us=1000 ticks=8",
    ]
    if cpu_lines is None:
        cpu_lines = [
            f"WOLFOS_HPET_AP_TIMER_CPU index={index} apic={index} messages={counts[index]}"
            for index in sorted(counts)
        ]
    lines += cpu_lines
    if extra:
        lines.append(extra)
    lines += [
        f"WOLFOS_HPET_AP_TIMER_OK base={ok_base or base} timer={timer} period_fs={period_fs} "
        f"cpus={cpus} aps={aps} vector=0x61 one_shot={aps} one_shot_max_late_us={late} "
        f"retarget_from={retarget[0]} retarget_to={retarget[1]} retarget_stale=0 "
        f"periodic_cpu={periodic_cpu} periodic_ticks={ticks} periodic_early=0 after_stop=0 "
        f"messages={messages} eoi={eoi} early=0 wrong_cpu=0 unknown_cpu=0 "
        "bad_counter_read=0 spurious=0 unexpected_ipi=0 bsp_if=0 bsp_lapic_idle=1 "
        "ap_lapic_idle=1 restored=1 mapping_kept=1",
        "WOLFOS_BOOT_OK",
    ]
    return "\n".join(lines) + "\n"


class Accepts(unittest.TestCase):
    def test_three_and_four_vcpus(self):
        for cpus in (3, 4):
            self.assertIsNone(check_evidence(log(cpus=cpus), cpus))

    def test_extra_periodic_ticks_counted_on_the_second_ap(self):
        self.assertIsNone(check_evidence(log(ticks=9), 4))

    def test_two_aps_share_retarget_and_periodic(self):
        self.assertEqual(expected_messages(2, 8), {1: 1, 2: 10})


class Rejects(unittest.TestCase):
    def assertRejected(self, output, cpus=4):
        self.assertIsNotNone(check_evidence(output, cpus))

    def test_one_ap(self):
        self.assertRejected(log(cpus=3), cpus=2)

    def test_error_and_exception_markers(self):
        for marker in ("WOLFOS_HPET_AP_TIMER_ERROR reason=x", "WOLFOS_EXCEPTION_GP",
                       "WOLFOS_PANIC"):
            self.assertRejected(log(extra=marker))

    def test_missing_or_repeated_lines(self):
        good = log()
        self.assertRejected(good.replace("WOLFOS_HPET_ACPI_OK", "WOLFOS_HPET_ACPI_XX"))
        ok = [line for line in good.splitlines() if line.startswith("WOLFOS_HPET_AP_TIMER_OK")][0]
        self.assertRejected(good + ok + "\n")
        self.assertRejected(good.replace("WOLFOS_BOOT_OK\n", ""))

    def test_block_not_from_acpi(self):
        self.assertRejected(log(ok_base="0xfed01000"))
        self.assertRejected(log(base="0xfed00400"))
        self.assertRejected(log(base="0x0"))

    def test_block_id_and_comparators_must_agree(self):
        self.assertRejected(log(comparators=4))
        self.assertRejected(log(block_id="0x0000a201"))

    def test_legacy_comparators_are_not_borrowed(self):
        self.assertRejected(log(timer=0))
        self.assertRejected(log(timer=1))
        self.assertRejected(log(timer=3))

    def test_bad_period(self):
        self.assertRejected(log(period_fs=0))
        self.assertRejected(log(period_fs=100000001))

    def test_late_one_shot(self):
        self.assertRejected(log(late=200001))

    def test_retarget_and_periodic_placement(self):
        self.assertRejected(log(retarget=(1, 1)))
        self.assertRejected(log(retarget=(2, 3)))
        self.assertRejected(log(periodic_cpu=1))

    def test_too_few_ticks(self):
        self.assertRejected(log(ticks=7))

    def test_more_ticks_than_the_kernel_logs(self):
        self.assertIsNone(check_evidence(log(ticks=508), 4))
        self.assertRejected(log(ticks=509))

    def test_message_on_the_wrong_ap(self):
        counts = expected_messages(3, 8)
        counts[1] += 1
        counts[3] -= 1
        self.assertRejected(log(counts=counts))

    def test_totals_and_eoi(self):
        self.assertRejected(log(messages=19))
        self.assertRejected(log(eoi=18))

    def test_per_ap_lines(self):
        line = "WOLFOS_HPET_AP_TIMER_CPU index={0} apic={1} messages={2}"
        self.assertRejected(log(cpu_lines=[line.format(1, 1, 1), line.format(2, 2, 9)]))
        self.assertRejected(log(cpu_lines=[line.format(1, 1, 1), line.format(2, 5, 9),
                                           line.format(3, 3, 2)]))
        self.assertRejected(log(cpu_lines=[line.format(1, 1, 1), line.format(1, 1, 1),
                                           line.format(3, 3, 2)]))

    def test_order(self):
        good = log()
        lines = good.splitlines()
        acpi = lines.pop(1)
        lines.insert(3, acpi)
        self.assertRejected("\n".join(lines) + "\n")


if __name__ == "__main__":
    unittest.main()
