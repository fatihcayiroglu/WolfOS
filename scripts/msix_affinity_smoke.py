#!/usr/bin/env python3
"""Require MSI-X to give each vector of one PCI function its own AP, those
APs to handle their vectors at the same time, a vector moved while
masked to lose nothing and reach only its new AP, and a vector moved while
the device keeps raising it (live migration with a cleanup handshake on
the old AP) to lose nothing and never reach an AP after its release. A
balance phase then starts all four entries on one AP with uneven load and
must move them, live, exactly as irq_affinity::plan_rebalance decides
(recomputed here from the reported counts) until nothing improves.

The kernel borrows QEMU's e1000e: four MSI-X entries (vectors 0x51..0x54)
are aimed round-robin at the APs and IVAR sends the four queue causes to
them. Each cause is raised by a write to the Interrupt Cause Set register;
no DMA or traffic is involved. The BSP keeps IF=0 with its local APIC
enabled, so a misrouted message would stay requested there. Runs at 3 and
4 and 5 vCPUs (two, three and four APs).
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ENTRIES = 4
RAISES = 4
ROUNDS = 4
VECTORS = (0x51, 0x52, 0x53, 0x54)
BSP = 0
BEGIN = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_BEGIN bdf=00:([0-9a-f]{2})\.([0-7]) cap=0xa0 "
    r"table_size=5 vectors=0x51,0x52,0x53,0x54 cpus=([0-9]+) aps=([0-9]+) "
    r"ivar=(0x[0-9a-f]+) hz=1000 raises=4 rounds=4\r?$"
)
PLACED = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_PLACED entry=([0-9]+) vector=(0x[0-9a-f]+) "
    r"dest=([0-9]+) raises=4 messages=([0-9]+)\r?$"
)
ROUND = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_ROUND round=([0-9]+) "
    r"messages=([0-9]+),([0-9]+),([0-9]+),([0-9]+) overlap=([0-9]+) "
    r"want=([0-9]+)\r?$"
)
MIGRATE = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_MIGRATE entry=0 vector=0x51 from=([0-9]+) "
    r"to=([0-9]+) masked_quiet=1 pending_seen=1 migrated=1 stale=0 "
    r"pending_cleared=1 after_mask=0\r?$"
)
LIVE_MOVE = re.compile(
    r"(?m)^WOLFOS_MSIX_LIVE_MOVE move=([0-9]+) from=([0-9]+) to=([0-9]+) "
    r"on_old=([0-9]+) on_new=([0-9]+) draining=([0-9]+) cleanup=1\r?$"
)
LIVE_OK = re.compile(
    r"(?m)^WOLFOS_MSIX_LIVE_OK entry=0 vector=0x51 moves=([0-9]+) "
    r"per_raise=([0-9]+) messages=([0-9]+) on_old=([0-9]+) on_new=([0-9]+) "
    r"draining=([0-9]+) stray=0 cleanups=([0-9]+) after_mask=0\r?$"
)
BALANCE_EPOCH = re.compile(
    r"(?m)^WOLFOS_MSIX_BALANCE_EPOCH epoch=([0-9]+) "
    r"counts=([0-9]+),([0-9]+),([0-9]+),([0-9]+) loads=([0-9,]+) peak=([0-9]+) "
    r"move=(none|[0-3]:[0-9]+->[0-9]+)\r?$"
)
BALANCE_OK = re.compile(
    r"(?m)^WOLFOS_MSIX_BALANCE_OK epochs=([0-9]+) moves=([0-9]+) "
    r"first_peak=([0-9]+) last_peak=([0-9]+) stray=0 after_mask=0\r?$"
)
BALANCE_WEIGHTS = (4, 3, 2, 1)
BALANCE_EPOCHS = 8
ENTRY = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_ENTRY entry=([0-9]+) vector=(0x[0-9a-f]+) "
    r"home=([0-9]+) dest=([0-9]+) messages=([0-9]+) eoi=([0-9]+)\r?$"
)
OK = re.compile(
    r"(?m)^WOLFOS_MSIX_AFFINITY_OK bdf=00:([0-9a-f]{2})\.([0-7]) cap=0xa0 "
    r"table_bir=3 pba_bir=3 cpus=([0-9]+) aps=([0-9]+) entries=4 "
    r"distinct_cpus=([0-9]+) per_raise=([0-9]+) raises=4 rounds=4 "
    r"messages=([0-9]+) eoi=([0-9]+) concurrent_min=([0-9]+) migrated=1 "
    r"pending_seen=1 stale_after_migrate=0 after_mask=0 wrong_cpu=0 "
    r"unknown_cpu=0 spurious=0 unexpected_ipi=0 bsp_if=0 bsp_lapic_idle=1 "
    r"ap_lapic_idle=1 restored=1 pit=mode3_65536 live_moves=([0-9]+) "
    r"live_stray=0 balance_moves=([0-9]+)\r?$"
)
FORBIDDEN = (
    "WOLFOS_MSIX_AFFINITY_ERROR",
    "WOLFOS_MSIX_AFFINITY_TEST_FAILED",
    "WOLFOS_AP_IPI_ERROR",
    "WOLFOS_SMP_TEST_FAILED",
    # Every exception except the deliberate boot-time int3 (#BP) self-test.
    "WOLFOS_EXCEPTION_DE",
    "WOLFOS_EXCEPTION_UD",
    "WOLFOS_EXCEPTION_DF",
    "WOLFOS_EXCEPTION_GP",
    "WOLFOS_EXCEPTION_PF",
    "WOLFOS_PANIC",
)


def home(entry: int, aps: int) -> int:
    """xAPIC ID of entry's AP. On QEMU q35 AP n has index and ID n."""
    return entry % aps + 1


def cpu_loads(counts, targets, cpus):
    loads = [0] * cpus
    for count, target in zip(counts, targets):
        if target < cpus:
            loads[target] += count
    return loads


def plan_rebalance(counts, targets, loads):
    """Mirror of irq_affinity::plan_rebalance."""
    if len(counts) != len(targets) or len(loads) < 2:
        return None
    busiest = idlest = 0
    for cpu, load in enumerate(loads):
        if load > loads[busiest]:
            busiest = cpu
        if load < loads[idlest]:
            idlest = cpu
    if busiest == idlest:
        return None
    best = None
    for vector, (count, target) in enumerate(zip(counts, targets)):
        if target != busiest or count == 0:
            continue
        if loads[idlest] + count >= loads[busiest]:
            continue
        if best is None or count < counts[best]:
            best = vector
    return None if best is None else (best, idlest)


def check_balance(lines, summary, aps, per_raise):
    """Replay the balance phase; return (error, per-entry messages, moves)."""
    positions = [0] * ENTRIES
    counts_want = [weight * per_raise for weight in BALANCE_WEIGHTS]
    peaks = []
    moves = 0
    for number, line in enumerate(lines):
        epoch = int(line.group(1))
        counts = [int(line.group(k)) for k in range(2, 6)]
        loads = [int(value) for value in line.group(6).split(",") if value != ""]
        peak = int(line.group(7))
        move = line.group(8)
        if epoch != number:
            return f"balance epoch line {number} is numbered {epoch}", None, 0
        if counts != counts_want:
            return f"balance epoch {number} counts {counts}, want {counts_want}", None, 0
        want_loads = cpu_loads(counts, positions, aps)
        if loads != want_loads or peak != max(want_loads):
            return f"balance epoch {number} loads {loads}, want {want_loads}", None, 0
        peaks.append(peak)
        plan = plan_rebalance(counts, positions, want_loads)
        if plan is None:
            if move != "none" or number != len(lines) - 1:
                return f"balance epoch {number} moved with nothing to improve", None, 0
            continue
        entry, to = plan
        want_move = f"{entry}:{positions[entry] + 1}->{to + 1}"
        if move != want_move:
            return f"balance epoch {number} made {move}, planner says {want_move}", None, 0
        positions[entry] = to
        moves += 1
    if not lines or lines[-1].group(8) != "none":
        return "balance phase did not settle", None, 0
    if len(lines) > BALANCE_EPOCHS:
        return f"balance phase took {len(lines)} epochs", None, 0
    epochs, ok_moves, first, last = map(int, summary.groups())
    if (epochs, ok_moves, first, last) != (len(lines), moves, peaks[0], peaks[-1]):
        return "balance summary differs from the epoch lines", None, 0
    if moves == 0 or last >= first:
        return f"balance phase did not lower the peak ({first} -> {last})", None, 0
    messages = [len(lines) * weight * per_raise for weight in BALANCE_WEIGHTS]
    return None, messages, moves


def live_moves(aps: int) -> int:
    """Each AP is twice a source and twice a target."""
    return 2 * aps


def check_evidence(output: str, cpus: int) -> str | None:
    """Return why the serial log is not a genuine MSI-X affinity proof, or None."""
    aps = cpus - 1
    if aps < 2:
        return "the MSI-X affinity proof needs at least two APs"
    for marker in FORBIDDEN:
        if marker in output:
            return f"forbidden marker {marker}"
    for name, pattern, marker in (
        ("begin", BEGIN, "WOLFOS_MSIX_AFFINITY_BEGIN"),
        ("migrate", MIGRATE, "WOLFOS_MSIX_AFFINITY_MIGRATE"),
        ("live summary", LIVE_OK, "WOLFOS_MSIX_LIVE_OK"),
        ("balance summary", BALANCE_OK, "WOLFOS_MSIX_BALANCE_OK"),
        ("ok", OK, "WOLFOS_MSIX_AFFINITY_OK"),
    ):
        # Count bare markers too, so an extra malformed copy cannot hide.
        if output.count(marker) != 1 or pattern.search(output) is None:
            return f"expected exactly one well-formed {name} line"
    groups = {}
    epochs = list(BALANCE_EPOCH.finditer(output))
    if output.count("WOLFOS_MSIX_BALANCE_EPOCH") != len(epochs) or not epochs:
        return "expected well-formed balance epoch lines"
    groups["balance epoch"] = epochs
    for name, pattern, marker, count in (
        ("placed", PLACED, "WOLFOS_MSIX_AFFINITY_PLACED", ENTRIES),
        ("round", ROUND, "WOLFOS_MSIX_AFFINITY_ROUND", ROUNDS),
        ("live move", LIVE_MOVE, "WOLFOS_MSIX_LIVE_MOVE", live_moves(aps)),
        ("entry", ENTRY, "WOLFOS_MSIX_AFFINITY_ENTRY", ENTRIES),
    ):
        lines = list(pattern.finditer(output))
        if output.count(marker) != len(lines) or len(lines) != count:
            return f"expected exactly {count} well-formed {name} lines"
        groups[name] = lines
    begin = BEGIN.search(output)
    migrate = MIGRATE.search(output)
    live = LIVE_OK.search(output)
    balanced = BALANCE_OK.search(output)
    ok = OK.search(output)
    smp_marker = f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic={BSP} "
    if output.count("WOLFOS_SMP_APS_OK") != 1 or output.count(smp_marker) != 1:
        return f"expected exactly one AP boot line for {cpus} CPUs with BSP {BSP}"
    order = (
        [output.find(smp_marker), begin.start()]
        + [line.start() for line in groups["placed"]]
        + [line.start() for line in groups["round"]]
        + [migrate.start()]
        + [line.start() for line in groups["live move"]]
        + [live.start()]
        + [line.start() for line in groups["balance epoch"]]
        + [balanced.start()]
        + [line.start() for line in groups["entry"]]
        + [ok.start()]
    )
    if order != sorted(order):
        return "proof evidence out of order"
    if output.find("WOLFOS_BOOT_OK", ok.end()) < 0:
        return "boot did not finish after the MSI-X proof"
    if begin.group(1, 2) != ok.group(1, 2):
        return "begin and summary name different functions"
    if int(begin.group(3)) != cpus or int(begin.group(4)) != aps:
        return f"proof ran with {begin.group(3)} CPUs, QEMU had {cpus}"
    if int(begin.group(5), 16) & 0xFFFF != 0xBA98:
        return "IVAR does not send the four queue causes to entries 0..3"

    distinct = min(aps, ENTRIES)
    per_raise = int(ok.group(6))
    if per_raise not in (1, 2):
        return f"{per_raise} messages per raise is neither one nor two"
    for entry, line in enumerate(groups["placed"]):
        index, vector, dest, messages = line.groups()
        if int(index) != entry or int(vector, 16) != VECTORS[entry]:
            return f"placement line {entry} names entry {index} vector {vector}"
        if int(dest) != home(entry, aps) or int(dest) == BSP:
            return f"entry {entry} was aimed at {dest}, not AP {home(entry, aps)}"
        if int(messages) != RAISES * per_raise:
            return f"entry {entry} took {messages} messages for {RAISES} raises"
    for number, line in enumerate(groups["round"]):
        values = list(map(int, line.groups()))
        if values[0] != number:
            return f"round line {number} is numbered {values[0]}"
        if values[1:5] != [per_raise] * ENTRIES:
            return f"round {number} message counts {values[1:5]} differ from {per_raise}"
        if values[5] != distinct or values[6] != distinct:
            return f"round {number} overlap {values[5]} of {values[6]}, want {distinct}"
    source, target = map(int, migrate.groups())
    if source != home(0, aps) or target != home(1, aps) or source == target:
        return f"entry 0 moved from {source} to {target}"
    # Live moves start where the masked migration left entry 0 and go
    # round the APs in order; every raise lands only on the old or new AP.
    moves = live_moves(aps)
    position = 1 % aps
    on_old = on_new = draining = 0
    for number, line in enumerate(groups["live move"]):
        step, source, target, old, new, drain = map(int, line.groups())
        want_from = position + 1
        position = (position + 1) % aps
        want_to = position + 1
        if step != number or source != want_from or target != want_to:
            return f"live move {number} went {source}->{target}, want {want_from}->{want_to}"
        if old + new != per_raise:
            return f"live move {number} delivered {old}+{new} messages for one raise"
        if drain > old:
            return f"live move {number} counted {drain} draining arrivals of {old} on the old AP"
        on_old += old
        on_new += new
        draining += drain
    (l_moves, l_per_raise, l_messages, l_old, l_new, l_drain, l_cleanups) = map(int, live.groups())
    if l_moves != moves or l_cleanups != moves or l_per_raise != per_raise:
        return f"live summary {l_moves} moves, {l_cleanups} cleanups; want {moves}"
    if (l_messages, l_old, l_new, l_drain) != (moves * per_raise, on_old, on_new, draining):
        return "live summary differs from the move lines"
    problem, balance_messages, balance_moves = check_balance(
        groups["balance epoch"], balanced, aps, per_raise
    )
    if problem is not None:
        return problem
    total = 0
    for entry, line in enumerate(groups["entry"]):
        index, vector, cpu, dest, messages, eoi = line.groups()
        expected = (RAISES + ROUNDS) * per_raise + (1 + moves * per_raise if entry == 0 else 0)
        expected += balance_messages[entry]
        if int(index) != entry or int(vector, 16) != VECTORS[entry]:
            return f"total line {entry} names entry {index} vector {vector}"
        if int(cpu) != int(dest) or int(dest) != home(entry, aps):
            return f"entry {entry} home {cpu}/{dest} is not AP {home(entry, aps)}"
        if int(messages) != expected or int(eoi) != int(messages):
            return f"entry {entry} took {messages} messages, {eoi} EOIs; want {expected}"
        total += expected
    (ok_cpus, ok_aps, ok_distinct, _, messages, eoi, overlap, ok_moves, ok_balance) = map(
        int, ok.group(3, 4, 5, 6, 7, 8, 9, 10, 11)
    )
    if ok_moves != moves:
        return f"summary names {ok_moves} live moves, want {moves}"
    if ok_balance != balance_moves:
        return f"summary names {ok_balance} balance moves, want {balance_moves}"
    if ok_cpus != cpus or ok_aps != aps:
        return "summary CPU or AP count mismatch"
    if ok_distinct != distinct or overlap != distinct:
        return f"summary overlap {overlap} of {ok_distinct}, want {distinct}"
    if messages != total or eoi != total:
        return "summary totals differ from the per-entry lines"
    return None


def run_once(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-msix-affinity-") as tmp:
        serial = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M",
            "-smp", str(cpus), "-vga", "std", "-cdrom", str(iso.resolve()),
            "-boot", "d", "-serial", f"file:{serial}", "-display", "none",
            "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
            # Exactly one e1000e, with no option ROM and no network backend:
            # it is only an MSI-X interrupt source here.
            "-nic", "none", "-device", "e1000e,romfile=",
        ]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60, check=False)
        except subprocess.TimeoutExpired:
            print(f"FAIL: MSI-X affinity smoke timed out at {cpus} vCPUs")
            if serial.exists():
                print(serial.read_text(errors="replace"))
            return False
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return False
        output = serial.read_text(errors="replace") if serial.exists() else ""
        print(output)
        problem = check_evidence(output, cpus)
        if problem is None and run.returncode != 33:
            problem = f"QEMU exit {run.returncode}, expected 33"
        if problem is not None:
            print(f"FAIL ({cpus} vCPUs): {problem}")
            print(run.stderr.decode(errors="replace"))
            return False
        print(
            f"PASS ({cpus} vCPUs): e1000e MSI-X entries 0..3 each reached only their "
            f"chosen AP, {min(cpus - 1, ENTRIES)} APs handled them at once, and a masked "
            "entry moved to another AP delivered its pending message there only, and "
            f"{live_moves(cpus - 1)} live moves lost nothing and never reached a released AP; "
            "load rebalancing settled as planned"
        )
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: msix_affinity_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run_once(iso, cpus) for cpus in (3, 4, 5)]) else 1


if __name__ == "__main__":
    sys.exit(main())
