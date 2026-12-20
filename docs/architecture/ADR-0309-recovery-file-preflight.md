# ADR-0309: Inspect and verify one recovery file before transfer

## Decision

Use the exact quoted paths printed by `paths`:

    inspect-path "archive.bin"
    verify-path "archive.bin"
    previous inspect-path "archive.bin"
    previous verify-path "archive.bin"

Inspection reports the selected committed generation, byte size, committed
CRC32 and count of nonempty 64 KiB export parts. It reads volume metadata
but not file payloads; it explicitly says that the contents were not read.
An empty file has zero parts and can use the existing whole-file export.

Verification additionally reads the selected file's complete contents, one
disk block at a time, including fragmented extents. It compares the
observed CRC32 with the committed checksum; a mismatch reports damage,
while an I/O failure cannot produce a successful verification. It does
not read unrelated file contents, even when those files are unreadable.
Both commands use one mount per request, refuse absent files or directory
targets, and never write, repair or implicitly fall back to a previous
generation. The `previous` prefix explicitly selects the older valid commit.

CRC32 detects accidental corruption; it is not cryptographic authenticity.
A verification is evidence for that command, not a pinned snapshot or
permission to trust a later transfer. The existing whole-file and
segmented receivers must still check their own complete integrity evidence.

## Validation

Host coverage exercises metadata-only reads, empty files, CRC mismatches,
unreadable payloads, fragmented file reads and current/previous selection
on 512- and 4096-byte block devices, with no writes. Extend the NVMe QEMU
console fixture to 39 commands, including six new cases: large-file
metadata, verification of the deepest exact path, older-generation
metadata and large-file verification, a missing older file and malformed
path syntax. The exact transcript and expected data-read count (701)
must agree, with zero writes or refused writes. The Python evidence tests
reject changed metadata, generation, part counts or verification reports.
