# ADR-0305: Bounded read-only WolfRecovery serial export

## Decision

Add `export NAME` and `previous export NAME` to Recovery. The latter
explicitly selects the distinct previous commit and never falls back to
the current one. A file of at most 65,536 bytes can be retrieved even when
`show` refuses it as binary or too large. No writes, repairs, driver state
changes, or disk-sized allocations are allowed.

WolfFS reads the selected file twice, verifying its committed CRC32 before
emitting any data and independently verifying the bytes as they stream.
Each export has a begin line with view, generation, byte count and CRC32;
data lines carry monotonic byte offsets and at most 32 hex-encoded bytes;
the end line repeats generation, byte count and CRC32. Data is provisional
until the end line. An I/O failure or a different CRC on the second pass
must not produce an end line. The current partition adapter refuses
writes as before.

## Receiver

Capture a single export in a serial log. From the host:

    python3 scripts/wolf_recovery_export.py serial.log recovered.bin

The decoder accepts raw Recovery lines or the smoke's
`WOLFOS_RECOVERY_OUT ` prefix. It rejects incomplete, aborted, malformed,
duplicate, out-of-order, oversized or CRC-mismatched frames. Only a fully
validated payload is written, and an existing output path is never
overwritten. Choose the output filename independently on the host.

## Scope and evidence

Host tests cover current and previous binary data, 512- and 4096-byte
blocks, the size limit, empty files, corruption before and during the
second pass, and receiver rejection cases. The NVMe QEMU boot-volume
smoke must match every line of a 5,000-byte current export, a 64-byte
previous export, a missing previous file, the exact two-pass reads,
zero refused writes, and an unchanged disk image.

CRC32 detects accidental corruption, not malicious substitution or
authentication. This is a small-file recovery channel, not a full backup
tool, cryptographic trust proof, restore procedure, or physical hardware
qualification. Logs may contain private recovered bytes; protect them.
