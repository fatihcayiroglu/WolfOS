"""ADR-0198: the HHDM stack-alias line a smoke boot must print.

The kernel makes the HHDM alias of every static kernel stack read-only:
the BSP stack (128 KiB, ADR-0145), the BSP #DF IST stack (20 KiB,
ADR-0180) and each of the 256 AP slots' kernel stack (32 KiB) and #DF IST
stack (20 KiB, ADR-0138). That is 514 stacks and
32 + 5 + 256 * 8 + 256 * 5 = 3365 pages, all of which must be reported
read-only with no refusal and with CR0.WP set.

How many 1 GiB and 2 MiB HHDM leaves had to be split depends on how the
bootloader built the HHDM, so those counts are only bounded: every 1 GiB
split is followed by at least one 2 MiB split (the alias must end as a
4 KiB leaf), and no page needs more than one of each.
"""
from __future__ import annotations

import re

PREFIX = "WOLFOS_HHDM_STACK_ALIAS "
LINE = re.compile(
    r"WOLFOS_HHDM_STACK_ALIAS cr0_wp=1 stacks=514 read_only_pages=3365 "
    r"split_1g=(\d+) split_2m=(\d+) first_refusal=none"
)
STACKS = 514
PAGES = 32 + 5 + 256 * 8 + 256 * 5


def validate_hhdm_stack_alias_evidence(output: str) -> str | None:
    """None when the line is present once and complete, else why not."""
    lines = [line.strip() for line in output.splitlines() if line.strip().startswith(PREFIX)]
    if len(lines) != 1:
        return f"expected exactly one {PREFIX.strip()} line, found {len(lines)}"
    match = LINE.fullmatch(lines[0])
    if match is None:
        return f"HHDM stack-alias line incomplete: {lines[0]!r}"
    split_1g, split_2m = (int(group) for group in match.groups())
    if split_1g > split_2m:
        return "a 1 GiB split left no 2 MiB split behind it"
    if split_2m > PAGES:
        return "more 2 MiB splits than protected pages"
    return None
