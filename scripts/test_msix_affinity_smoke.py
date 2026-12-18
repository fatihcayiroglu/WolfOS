#!/usr/bin/env python3
"""Adversarial checks: the MSI-X affinity proof must never be fake-green."""
import unittest

from msix_affinity_smoke import check_evidence, cpu_loads, plan_rebalance


def smp(cpus=4):
    return f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={cpus - 1}"


def begin(cpus=4, ivar="0xba98"):
    return (
        "WOLFOS_MSIX_AFFINITY_BEGIN bdf=00:02.0 cap=0xa0 table_size=5 "
        f"vectors=0x51,0x52,0x53,0x54 cpus={cpus} aps={cpus - 1} ivar={ivar} "
        "hz=1000 raises=4 rounds=4"
    )


def home(entry, aps):
    return entry % aps + 1


def placed(entry, aps, per_raise=2, dest=None, messages=None, vector=None):
    dest = home(entry, aps) if dest is None else dest
    messages = 4 * per_raise if messages is None else messages
    vector = 0x51 + entry if vector is None else vector
    return (
        f"WOLFOS_MSIX_AFFINITY_PLACED entry={entry} vector={vector:#x} "
        f"dest={dest} raises=4 messages={messages}"
    )


def round_line(number, aps, per_raise=2, counts=None, overlap=None, want=None):
    want = min(aps, 4) if want is None else want
    overlap = want if overlap is None else overlap
    counts = [per_raise] * 4 if counts is None else counts
    return (
        f"WOLFOS_MSIX_AFFINITY_ROUND round={number} "
        f"messages={','.join(map(str, counts))} overlap={overlap} want={want}"
    )


def migrate(aps, source=None, target=None, stale=0, migrated=1, pending_seen=1):
    source = home(0, aps) if source is None else source
    target = home(1, aps) if target is None else target
    return (
        f"WOLFOS_MSIX_AFFINITY_MIGRATE entry=0 vector=0x51 from={source} "
        f"to={target} masked_quiet=1 pending_seen={pending_seen} "
        f"migrated={migrated} stale={stale} pending_cleared=1 after_mask=0"
    )


def live_path(aps):
    """(from, to) xAPIC IDs of each live move, starting where the masked
    migration left entry 0."""
    position = 1 % aps
    path = []
    for _ in range(2 * aps):
        source = position + 1
        position = (position + 1) % aps
        path.append((source, position + 1))
    return path


def live_move(number, source, target, old=1, new=1, draining=0):
    return (
        f"WOLFOS_MSIX_LIVE_MOVE move={number} from={source} to={target} "
        f"on_old={old} on_new={new} draining={draining} cleanup=1"
    )


def live_moves(aps, per_raise=2):
    return [
        live_move(number, source, target, 1, per_raise - 1)
        for number, (source, target) in enumerate(live_path(aps))
    ]


def live_ok(aps, per_raise=2, moves=None, messages=None, old=None, new=None,
            draining=0, cleanups=None, stray=0):
    moves = 2 * aps if moves is None else moves
    count = 2 * aps
    messages = count * per_raise if messages is None else messages
    old = count if old is None else old
    new = count * (per_raise - 1) if new is None else new
    cleanups = moves if cleanups is None else cleanups
    return (
        f"WOLFOS_MSIX_LIVE_OK entry=0 vector=0x51 moves={moves} "
        f"per_raise={per_raise} messages={messages} on_old={old} on_new={new} "
        f"draining={draining} stray={stray} cleanups={cleanups} after_mask=0"
    )


WEIGHTS = (4, 3, 2, 1)


def balance_epochs(aps, per_raise=2):
    """The epoch lines a correct run prints: all entries start on AP 1."""
    positions = [0] * 4
    counts = [weight * per_raise for weight in WEIGHTS]
    lines = []
    for epoch in range(8):
        loads = cpu_loads(counts, positions, aps)
        plan = plan_rebalance(counts, positions, loads)
        if plan is None:
            move = "none"
        else:
            entry, to = plan
            move = f"{entry}:{positions[entry] + 1}->{to + 1}"
        lines.append(
            f"WOLFOS_MSIX_BALANCE_EPOCH epoch={epoch} "
            f"counts={','.join(map(str, counts))} "
            f"loads={','.join(map(str, loads))} peak={max(loads)} move={move}"
        )
        if plan is None:
            break
        positions[plan[0]] = plan[1]
    return lines


def balance_ok(aps, per_raise=2, epochs=None, moves=None, first=None, last=None):
    lines = balance_epochs(aps, per_raise)
    epochs = len(lines) if epochs is None else epochs
    moves = len(lines) - 1 if moves is None else moves
    first = 10 * per_raise if first is None else first
    last = int(lines[-1].split("peak=")[1].split()[0]) if last is None else last
    return (
        f"WOLFOS_MSIX_BALANCE_OK epochs={epochs} moves={moves} first_peak={first} "
        f"last_peak={last} stray=0 after_mask=0"
    )


def balance_messages(entry, aps, per_raise=2):
    return len(balance_epochs(aps, per_raise)) * WEIGHTS[entry] * per_raise


def entry_line(entry, aps, per_raise=2, messages=None, eoi=None, cpu=None):
    expected = 8 * per_raise + (1 + 2 * aps * per_raise if entry == 0 else 0)
    expected += balance_messages(entry, aps, per_raise)
    messages = expected if messages is None else messages
    eoi = messages if eoi is None else eoi
    dest = home(entry, aps)
    cpu = dest if cpu is None else cpu
    return (
        f"WOLFOS_MSIX_AFFINITY_ENTRY entry={entry} vector={0x51 + entry:#x} "
        f"home={cpu} dest={dest} messages={messages} eoi={eoi}"
    )


def ok(cpus=4, per_raise=2, messages=None, eoi=None, overlap=None, wrong=0, restored=1,
       moves=None, balance_moves=None):
    aps = cpus - 1
    distinct = min(aps, 4)
    overlap = distinct if overlap is None else overlap
    moves = 2 * aps if moves is None else moves
    balance = len(balance_epochs(aps, per_raise))
    if balance_moves is None:
        balance_moves = balance - 1
    if messages is None:
        messages = 32 * per_raise + 1 + 2 * aps * per_raise + balance * 10 * per_raise
    eoi = messages if eoi is None else eoi
    return (
        f"WOLFOS_MSIX_AFFINITY_OK bdf=00:02.0 cap=0xa0 table_bir=3 pba_bir=3 "
        f"cpus={cpus} aps={aps} entries=4 distinct_cpus={distinct} "
        f"per_raise={per_raise} raises=4 rounds=4 messages={messages} eoi={eoi} "
        f"concurrent_min={overlap} migrated=1 pending_seen=1 stale_after_migrate=0 "
        f"after_mask=0 wrong_cpu={wrong} unknown_cpu=0 spurious=0 unexpected_ipi=0 "
        f"bsp_if=0 bsp_lapic_idle=1 ap_lapic_idle=1 restored={restored} "
        f"pit=mode3_65536 live_moves={moves} live_stray=0 balance_moves={balance_moves}"
    )


def log(*lines):
    return "\n".join(lines) + "\n"


def good(cpus=4, per_raise=2):
    aps = cpus - 1
    return log(
        "WOLFOS_EXCEPTION_BP vector=3",
        smp(cpus),
        begin(cpus),
        *[placed(entry, aps, per_raise) for entry in range(4)],
        *[round_line(number, aps, per_raise) for number in range(4)],
        migrate(aps),
        *live_moves(aps, per_raise),
        live_ok(aps, per_raise),
        *balance_epochs(aps, per_raise),
        balance_ok(aps, per_raise),
        *[entry_line(entry, aps, per_raise) for entry in range(4)],
        ok(cpus, per_raise),
        "WOLFOS_BOOT_OK",
    )


class MsixAffinityEvidenceTests(unittest.TestCase):
    def test_genuine_three_four_and_five_cpu_evidence_is_accepted(self):
        self.assertIsNone(check_evidence(good(3), 3))
        self.assertIsNone(check_evidence(good(4), 4))
        self.assertIsNone(check_evidence(good(5), 5))

    def test_five_cpus_need_four_distinct_aps_at_once(self):
        # With four APs every entry has its own AP, so a round where only
        # three were inside together is not the claimed concurrency.
        output = good(5).replace("overlap=4 want=4", "overlap=3 want=4", 1)
        self.assertIsNotNone(check_evidence(output, 5))
        output = good(5).replace("dest=4 ", "dest=1 ", 1)
        self.assertIsNotNone(check_evidence(output, 5))

    def test_one_message_per_raise_is_accepted(self):
        self.assertIsNone(check_evidence(good(4, per_raise=1), 4))

    def test_fewer_than_two_aps_is_refused(self):
        self.assertIn("two APs", check_evidence(good(4), 2))

    def test_cpu_count_mismatch_is_refused(self):
        self.assertIsNotNone(check_evidence(good(4), 3))

    def test_error_markers_are_refused(self):
        for marker in ("WOLFOS_MSIX_AFFINITY_ERROR reason=x", "WOLFOS_PANIC",
                       "WOLFOS_EXCEPTION_GP", "WOLFOS_MSIX_AFFINITY_TEST_FAILED"):
            self.assertIn("forbidden", check_evidence(good() + marker + "\n", 4))

    def test_missing_or_duplicated_lines_are_refused(self):
        text = good()
        for line in text.splitlines():
            if line.startswith(("WOLFOS_MSIX", "WOLFOS_SMP", "WOLFOS_BOOT_OK")):
                self.assertIsNotNone(check_evidence(text.replace(line + "\n", ""), 4), line)
                if line != "WOLFOS_BOOT_OK":
                    self.assertIsNotNone(check_evidence(text + line + "\n", 4), line)

    def test_entry_aimed_at_the_wrong_ap_or_the_bsp_is_refused(self):
        aps = 3
        for dest in (0, 2):
            text = good().replace(placed(0, aps), placed(0, aps, dest=dest))
            self.assertIn("aimed", check_evidence(text, 4))

    def test_wrong_message_count_in_affinity_phase_is_refused(self):
        text = good().replace(placed(2, 3), placed(2, 3, messages=7))
        self.assertIn("messages", check_evidence(text, 4))

    def test_inconsistent_or_missing_round_messages_are_refused(self):
        for counts in ([2, 2, 2, 1], [2, 0, 2, 2], [2, 2, 3, 2]):
            text = good().replace(round_line(1, 3), round_line(1, 3, counts=counts))
            self.assertIn("message counts", check_evidence(text, 4))

    def test_missing_concurrency_is_refused(self):
        text = good().replace(round_line(3, 3), round_line(3, 3, overlap=1))
        self.assertIn("overlap", check_evidence(text, 4))
        text = good().replace(round_line(0, 3), round_line(0, 3, overlap=2, want=2))
        self.assertIn("overlap", check_evidence(text, 4))
        self.assertIn("overlap", check_evidence(good().replace(ok(), ok(overlap=2)), 4))

    def test_failed_migration_is_refused(self):
        for line in (migrate(3, stale=1), migrate(3, migrated=0),
                     migrate(3, pending_seen=0), migrate(3, target=1),
                     migrate(3, source=2)):
            self.assertIsNotNone(check_evidence(good().replace(migrate(3), line), 4), line)

    def test_per_raise_outside_one_or_two_is_refused(self):
        for per_raise in (0, 3):
            self.assertIsNotNone(check_evidence(good(4, per_raise=per_raise), 4))

    def test_wrong_totals_or_eoi_are_refused(self):
        bad = good().replace(entry_line(1, 3), entry_line(1, 3, messages=17))
        self.assertIn("messages", check_evidence(bad, 4))
        bad = good().replace(entry_line(2, 3), entry_line(2, 3, eoi=15))
        self.assertIn("EOI", check_evidence(bad, 4))
        bad = good().replace(entry_line(3, 3), entry_line(3, 3, cpu=2))
        self.assertIn("home", check_evidence(bad, 4))
        bad = good().replace(ok(), ok(messages=78))
        self.assertIn("totals", check_evidence(bad, 4))

    def test_summary_flags_must_be_clean(self):
        for line in (ok(wrong=1), ok(restored=0)):
            self.assertIsNotNone(check_evidence(good().replace(ok(), line), 4))

    def test_ivar_must_route_queues_to_entries(self):
        text = good().replace(begin(), begin(ivar="0x9a8b"))
        self.assertIn("IVAR", check_evidence(text, 4))
        self.assertIsNone(check_evidence(good().replace(begin(), begin(ivar="0x8001ba98")), 4))

    def test_live_moves_must_follow_the_ap_ring(self):
        aps = 3
        path = live_path(aps)
        self.assertEqual(path[0], (2, 3))
        self.assertEqual(len(path), 6)
        for source, target in ((2, 2), (1, 3), (2, 1)):
            bad = good().replace(live_move(0, *path[0]), live_move(0, source, target))
            self.assertIn("live move 0", check_evidence(bad, 4))
        bad = good().replace(live_move(2, *path[2]), live_move(3, *path[2]))
        self.assertIsNotNone(check_evidence(bad, 4))

    def test_live_move_must_deliver_exactly_one_raise_on_old_or_new_ap(self):
        path = live_path(3)
        for old, new in ((0, 0), (1, 0), (2, 1), (0, 3)):
            bad = good().replace(live_move(1, *path[1]), live_move(1, *path[1], old, new))
            self.assertIn("live move 1", check_evidence(bad, 4), (old, new))
        # Both messages on the new AP, or both on the old one, are fine.
        for old, new in ((0, 2), (2, 0)):
            fine = good().replace(live_move(1, *path[1]), live_move(1, *path[1], old, new))
            fine = fine.replace(live_ok(3), live_ok(3, old=6 - 1 + old, new=6 - 1 + new))
            self.assertIsNone(check_evidence(fine, 4), (old, new))

    def test_draining_count_cannot_exceed_old_ap_arrivals(self):
        path = live_path(3)
        bad = good().replace(live_move(4, *path[4]), live_move(4, *path[4], draining=2))
        bad = bad.replace(live_ok(3), live_ok(3, draining=2))
        self.assertIn("draining", check_evidence(bad, 4))
        fine = good().replace(live_move(4, *path[4]), live_move(4, *path[4], draining=1))
        fine = fine.replace(live_ok(3), live_ok(3, draining=1))
        self.assertIsNone(check_evidence(fine, 4))

    def test_live_summary_must_match_moves_and_be_clean(self):
        for line in (live_ok(3, moves=5), live_ok(3, cleanups=5), live_ok(3, messages=11),
                     live_ok(3, old=5), live_ok(3, draining=1), live_ok(3, stray=1),
                     live_ok(3, per_raise=1)):
            self.assertIsNotNone(check_evidence(good().replace(live_ok(3), line), 4), line)
        self.assertIsNotNone(check_evidence(good().replace(ok(), ok(moves=4)), 4))

    def test_live_evidence_out_of_order_is_refused(self):
        text = good()
        moved = text.replace(live_ok(3) + "\n", "")
        moved = moved.replace(migrate(3) + "\n", migrate(3) + "\n" + live_ok(3) + "\n")
        self.assertIn("order", check_evidence(moved, 4))

    def test_balance_plan_matches_a_hand_worked_three_ap_run(self):
        # Loads 20/0/0 on three APs; the planner moves entries 3, 2, 1 off
        # AP 1 and stops at 8/8/4. Worked out by hand, not by the mirror.
        lines = balance_epochs(3)
        self.assertEqual(len(lines), 4)
        self.assertIn("loads=20,0,0 peak=20 move=3:1->2", lines[0])
        self.assertIn("loads=18,2,0 peak=18 move=2:1->3", lines[1])
        self.assertIn("loads=14,2,4 peak=14 move=1:1->2", lines[2])
        self.assertIn("loads=8,8,4 peak=8 move=none", lines[3])

    def test_balance_moves_must_follow_the_planner(self):
        lines = balance_epochs(3)
        for old, new in (("move=3:1->2", "move=2:1->2"), ("move=3:1->2", "move=3:1->3"),
                         ("move=2:1->3", "move=none")):
            target = next(line for line in lines if old in line)
            bad = good().replace(target, target.replace(old, new))
            self.assertIsNotNone(check_evidence(bad, 4), new)

    def test_balance_counts_and_loads_must_be_exact(self):
        line = balance_epochs(3)[1]
        for old, new in (("counts=8,6,4,2", "counts=8,6,4,1"), ("loads=18,2,0", "loads=18,0,2"),
                         ("peak=18", "peak=17")):
            bad = good().replace(line, line.replace(old, new))
            self.assertIn("balance epoch 1", check_evidence(bad, 4), new)

    def test_balance_must_settle_and_summarise_truthfully(self):
        last = balance_epochs(3)[-1]
        self.assertIsNotNone(check_evidence(good().replace(last + "\n", ""), 4))
        for line in (balance_ok(3, epochs=3), balance_ok(3, moves=2), balance_ok(3, first=18),
                     balance_ok(3, last=20)):
            self.assertIsNotNone(check_evidence(good().replace(balance_ok(3), line), 4), line)
        self.assertIsNotNone(check_evidence(good().replace(ok(), ok(balance_moves=2)), 4))
        extra = good().replace(last, last + "\n" + last.replace("epoch=3", "epoch=4"))
        self.assertIsNotNone(check_evidence(extra, 4))

    def test_balance_totals_feed_the_entry_lines(self):
        bad = good().replace(entry_line(3, 3), entry_line(3, 3, messages=16))
        self.assertIn("messages", check_evidence(bad, 4))

    def test_out_of_order_evidence_is_refused(self):
        text = good()
        moved = text.replace(migrate(3) + "\n", "")
        moved = moved.replace(begin() + "\n", begin() + "\n" + migrate(3) + "\n")
        self.assertIn("order", check_evidence(moved, 4))
        late = text.replace("WOLFOS_BOOT_OK\n", "")
        late = late.replace(smp() + "\n", smp() + "\nWOLFOS_BOOT_OK\n")
        self.assertIsNotNone(check_evidence(late, 4))


if __name__ == "__main__":
    unittest.main()
