# ADR-0308: Resume segmented recovery from interrupted serial captures

## Problem

ADR-0307's strict receiver requires one complete ordered capture. A
serial disconnect after many completed parts should not require sending
all those parts again. Blindly concatenating a capture that ends inside a
line can join a truncated marker to a new response, however, and silently
accepting a failed part could mix generations or corrupt a recovered file.

## Decision

Retain the strict single-capture command and unchanged kernel protocol.
Add a host receiver mode that treats separately saved captures as
chronological attempts to recover one file:

    python3 scripts/wolf_recovery_parts.py first.log --inspect

Inspect re-reads the captures without creating an output or staging file,
reports the byte count accepted through complete per-part CRC checks,
counts recognized interrupted attempts, and prints the next zero-based
`export-part` command using the exact quoted path and original view.

If the connection ended inside any part, open a **new serial capture**,
reissue the indicated command and retain both files. A kernel ABORT is
also an explicit discard boundary; retry that part. Inspect additional
captures using repeatable `--log` flags:

    python3 scripts/wolf_recovery_parts.py first.log --inspect --log retry.log

When the complete file matches its committed CRC32:

    python3 scripts/wolf_recovery_parts.py first.log recovered.bin --resume --log retry.log

More than two captures are supported by repeating `--log` in chronological
order. Do not append new serial bytes directly after a torn line, reorder
captures, or resend an already completed part.

## Integrity rules

The assembler buffers at most one 64 KiB part and only advances the
accepted prefix after a complete END record and matching part CRC. In
resume mode any unterminated marker at physical EOF is provisional,
including syntactically plausible shortened decimal/hex fields and even
an END that lacks its delimiter. The incomplete part is discarded, not
committed. Newline-terminated malformed frames, CRC mismatches, duplicate
completed parts, gaps, unexpected lines and mismatched bounds remain fatal.
A stray ABORT outside a frame is fatal. Any fatal error poisons the
assembler: it cannot subsequently finish or be reused.

The first complete BEGIN pins the view, generation, committed byte count
and CRC; the first complete PATH pins the exact path, even if that attempt
later aborts. Any retry with different pinned identity fails closed. No
fallback to another generation is introduced. The final committed CRC32
is checked independently of the per-part checks before host publication.

Inspect and resume preserve **the captured log files**, not a persistent
part database or a previously staged output. Every invocation scans the
saved captures again, but the disk and serial channel do not need to send
already completed parts again. No partial target output is published:
the receiver retains ADR-0307's temporary-file, fsync and exclusive
hard-link publication behavior. A hard-link-capable destination
filesystem and sufficient staging space are still required.

## Evidence and limitations

Host tests cover cuts at different positions in every marker, including
a full marker without a newline, explicit ABORT and retry in one capture,
multi-log inspect and assemble, exact retry command, no-clobber output,
metadata/path pinning even after an interrupted first attempt, duplicate
parts, malformed complete lines and CRC mismatches. Even a recomputed
part CRC cannot hide a mismatch with the committed whole-file CRC.

The NVMe boot-volume smoke checks the original complete export and then
uses the actual captured QEMU serial records to simulate a capture cut in
part 1, inspect the accepted 65,536-byte prefix, retry the remaining part,
and reconstruct the same 70,003-byte file. This is a host receiver
interruption simulation using emulator-produced evidence, not a physical
UART disconnection test or real hardware qualification.

CRC32 is accidental-corruption detection, not cryptographic
authentication. Protect captures containing private bytes.
