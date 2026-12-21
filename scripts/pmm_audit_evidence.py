"""Independently verify exact boot-time PMM bitmap reconciliation evidence."""
from __future__ import annotations
import re

N = r"([0-9]{1,20})"
MAX_U64 = (1 << 64) - 1
INITIAL = re.compile(
    r"WOLFOS_PMM_OK regions=" + N + r" total_frames=" + N
    + r" free_frames=" + N + r" metadata_frames=" + N + r" bitmap_bytes=" + N
)
AUDIT = re.compile(
    r"WOLFOS_PMM_AUDIT_OK total_frames=" + N + r" metadata_frames=" + N
    + r" allocated_frames=" + N + r" free_frames=" + N
    + r" marked_frames=" + N + r" bitmap_bytes=" + N
)


def _unique(lines: list[str], prefix: str, pattern: re.Pattern[str]):
    candidates = [(index, line) for index, line in enumerate(lines) if line.startswith(prefix)]
    if len(candidates) != 1:
        return None
    index, line = candidates[0]
    match = pattern.fullmatch(line)
    if match is None:
        return None
    values = tuple(map(int, match.groups()))
    if any(value > MAX_U64 for value in values):
        return None
    return index, values


def validate_pmm_audit(output: str) -> str | None:
    lines = output.splitlines()
    if any(line.startswith("WOLFOS_PMM_AUDIT_FAIL") for line in lines):
        return "kernel rejected allocator bitmap"
    initial = _unique(lines, "WOLFOS_PMM_OK ", INITIAL)
    audit = _unique(lines, "WOLFOS_PMM_AUDIT_OK ", AUDIT)
    boot = [i for i, line in enumerate(lines) if line == "WOLFOS_BOOT_OK"]
    if initial is None or audit is None or len(boot) != 1:
        return "missing, malformed, or duplicate PMM/boot records"
    if not initial[0] < audit[0] < boot[0]:
        return "PMM reconciliation must occur between initialization and boot success"
    regions, itotal, ifree, imeta, ibytes = initial[1]
    total, meta, allocated, free, marked, size = audit[1]
    if not 1 <= regions <= 256 or not 1 <= total <= MAX_U64 - 7:
        return "invalid memory layout"
    if (total, meta, size) != (itotal, imeta, ibytes):
        return "bitmap layout changed after initialization"
    if size != (total + 7) // 8 or meta != (size + 4095) // 4096:
        return "invalid bitmap metadata sizing"
    if ifree + meta != total:
        return "initial reservation does not conserve frames"
    if marked != meta + allocated or marked + free != total:
        return "bitmap population disagrees with accounting"
    return None
