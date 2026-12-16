#!/usr/bin/env python3
import unittest

from nvme_msix_ap_smoke import check_evidence, last_phase, last_slow_wait

PHASES = ("enable", "bring_up", "affinity", "batch", "migration", "out_of_range",
          "shut_down", "admin_messages", "acknowledged", "teardown")


def log(cpus=3, admin_cpu=1, io_cpu=2, moved_cpu=None, admin=6, admin_messages=6,
        before=13, after=41, completions=None, messages=None, empty=0, wraps=None,
        tail=2040, write=8, eoi=None, table_bir=0, table_size=65, begin_bdf="04.0",
        extra="", boot=True, phases=PHASES):
    if moved_cpu is None:
        moved_cpu = admin_cpu if cpus == 3 else 3
    if completions is None:
        completions = before + after
    if messages is None:
        messages = completions + empty
    if wraps is None:
        wraps = completions // 16
    if eoi is None:
        eoi = admin_messages + messages
    lines = [
        f"WOLFOS_SMP_OK cpus={cpus}",
        f"WOLFOS_NVME_MSIX_BEGIN bdf=00:{begin_bdf} cap=0x80 table_size={table_size} "
        f"table_bir={table_bir} pba_bir=0 admin_cpu={admin_cpu} io_cpu={io_cpu} "
        f"moved_cpu={moved_cpu}",
        *(f"WOLFOS_NVME_MSIX_PHASE name={name}" for name in phases),
        f"WOLFOS_NVME_MSIX_OK bdf=00:04.0 cap=0x80 cpus={cpus} aps={cpus - 1} "
        f"controller_was_enabled=1 admin_cpu={admin_cpu} io_cpu={io_cpu} moved_cpu={moved_cpu} "
        f"admin_commands={admin} admin_messages={admin_messages} io_completions={completions} "
        f"io_before_move={before} io_after_move={after} io_messages={messages} "
        f"empty_messages={empty} batch=4 pending_seen=1 migrated=1 stale_after_migrate=0 "
        f"io_wraps={wraps} tail_lba={tail} write_lba={write} out_of_range=1 eoi={eoi} "
        "wrong_cpu=0 unknown_cpu=0 stray=0 contended=0 foreign=0 spurious=0 unexpected_ipi=0 "
        "ap_lapic_idle=1 bsp_if=0 restored=1 bus_master_left=0 frames_returned=1 unmapped=1",
    ]
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


class EvidenceTests(unittest.TestCase):
    def rejected(self, output, cpus=3):
        self.assertIsNotNone(check_evidence(output, cpus))

    def test_good_logs(self):
        self.assertIsNone(check_evidence(log(), 3))
        self.assertIsNone(check_evidence(log(cpus=4), 4))
        # The batch may share messages, and QEMU may notify for entries a
        # running handler already took.
        self.assertIsNone(check_evidence(log(messages=51 + 2, empty=2), 3))
        # A draining handler took a lone command's completion before its
        # own message came, as in CI run 48945373707.
        self.assertIsNone(check_evidence(log(messages=51, empty=1), 3))

    def test_rejects_failures_and_missing_boot(self):
        self.rejected(log(extra="WOLFOS_NVME_MSIX_ERROR reason=interrupt_completion_timeout"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log() + log())

    def test_rejects_wrong_cpu_counts_and_placement(self):
        self.rejected(log(), cpus=4)
        self.rejected(log(io_cpu=1))
        self.rejected(log(moved_cpu=2))
        self.rejected(log(cpus=4, moved_cpu=1), cpus=4)
        self.rejected(log(cpus=3, moved_cpu=3))

    def test_rejects_admin_message_mismatch(self):
        self.rejected(log(admin_messages=5))
        self.rejected(log(admin=7, admin_messages=7))

    def test_rejects_lost_or_extra_completions(self):
        self.rejected(log(before=12))
        self.rejected(log(after=40))
        self.rejected(log(completions=53))
        # Fewer working messages than the batch can explain.
        self.rejected(log(messages=50))
        self.rejected(log(messages=50, empty=1))
        self.rejected(log(messages=54, empty=54))
        self.rejected(log(messages=55))

    def test_rejects_wrong_wraps_eoi_lbas_and_layout(self):
        self.rejected(log(wraps=2))
        self.rejected(log(eoi=59))
        self.rejected(log(tail=2032))
        self.rejected(log(write=16))
        self.rejected(log(table_bir=4))
        self.rejected(log(table_size=1))
        self.rejected(log(begin_bdf="05.0"))


class PhaseTests(unittest.TestCase):
    def test_phase_lines_neither_pass_nor_fail_a_run(self):
        self.assertIsNone(check_evidence(log(phases=()), 3))
        self.assertIsNone(check_evidence(log(), 3))

    def test_last_phase_names_where_a_cut_short_run_stopped(self):
        cut = log().split("WOLFOS_NVME_MSIX_PHASE name=batch")[0]
        cut += "WOLFOS_NVME_MSIX_PHASE name=batch\n"
        self.assertEqual(last_phase(cut), "batch")
        self.assertIsNone(last_phase("WOLFOS_NVME_MSIX_BEGIN bdf=00:03.0\n"))

    def test_a_run_cut_short_after_shut_down_names_the_wait(self):
        for wait in ("admin_messages", "acknowledged"):
            cut = log().split(f"WOLFOS_NVME_MSIX_PHASE name={wait}")[0]
            cut += f"WOLFOS_NVME_MSIX_PHASE name={wait}\n"
            self.assertEqual(last_phase(cut), wait)
            self.assertIsNotNone(check_evidence(cut, 3))

    def test_a_slow_wait_line_is_reported_and_changes_no_verdict(self):
        slow = ("WOLFOS_NVME_MSIX_SLOW_WAIT name=admin_messages expected=6 admin_messages=5 "
                "io_messages=51 eois=56 per_cpu=1:5/0,2:0/13,3:0/38")
        cut = log().split("WOLFOS_NVME_MSIX_PHASE name=acknowledged")[0] + slow + "\n"
        self.assertEqual(last_slow_wait(cut), slow.split(" ", 1)[1])
        self.assertEqual(last_phase(cut), "admin_messages")
        self.assertIsNotNone(check_evidence(cut, 4))
        self.assertIsNone(last_slow_wait(log()))
        # A wait that ran long but finished: the run passes on its evidence.
        passing = log(cpus=4).replace("WOLFOS_NVME_MSIX_PHASE name=acknowledged",
                                      slow + "\nWOLFOS_NVME_MSIX_PHASE name=acknowledged")
        self.assertEqual(check_evidence(passing, 4), check_evidence(log(cpus=4), 4))


if __name__ == "__main__":
    unittest.main()
