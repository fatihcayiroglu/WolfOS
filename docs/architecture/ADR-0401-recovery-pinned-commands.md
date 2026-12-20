# ADR-0401: Pin recovery exports before reading the selected file

ADR-0400 verified catalog identities on the host after serial capture.
That could transfer a large file from a changed generation and only then
refuse it. An ordinary empty export also did not identify its path.

## Decision

Add `export-pinned GEN SIZE CRC INDEX "PATH"`, with the existing
`previous` prefix for explicit older-generation selection. GEN, SIZE
and INDEX are bounded unsigned decimal values; GEN is nonzero, CRC is
exactly eight lowercase hexadecimal digits. The index must be canonical
for the declared size. Preserve exact quoted path escaping and reject
malformed commands without touching the disk. Increase the bounded
console line capacity to fit the longest escaped WolfFS path plus all
pin fields.

The read-only adapter mounts only the requested generation, resolves the
exact file and compares generation, committed size and CRC from that
same mount before emitting a begin frame or reading any payload. A
mismatch is refused without a fallback, write or provisional frame.
Successful nonempty transfers retain the existing part framing and
whole-file host CRC requirement. Legacy non-pinned commands remain
available for manual use.

An empty file now has one canonical part: index 0, offset 0, length 0,
committed CRC 0. Its frame contains a begin, exact path and end (observed
CRC 0), but no data records. The mounted entry's empty checksum is
measured before emitting anything; a corrupt empty CRC is refused. The
receiver cannot regard an empty file as complete merely because it has
seen a header or path: the valid end is required. Ordinary empty
exports remain available but are not accepted for catalog-pinned
recovery. This supersedes the empty-file exception in ADR-0400.

## Host workflow

The catalog planner and resume commands generate pinned commands. A
catalog-bound receiver checks metadata at the header and path before
staging payload; it cannot publish an ordinary pathless empty export.
Resume can use the catalog to produce the first command even when a
capture ended before any full path. It reads logs without creating an
output and keeps previously accepted parts only in the replayed
evidence. Publication still requires a complete matching file and a
new explicit host destination, using the existing exclusive staged
publication procedure.

    python3 scripts/wolf_recovery_catalog.py plan current.log "empty.txt"
    python3 scripts/wolf_recovery_catalog.py resume current.log "archive.bin" part0.log
    python3 scripts/wolf_recovery_catalog.py recover current.log "archive.bin" part0.log part1.log --output restored.bin

No cryptographic authentication, volume GUID, immutable on-disk
snapshot or physical-hardware proof is implied by generation/size/CRC
matching. Identical metadata from a different volume remains possible.
Older kernels without export-pinned require the earlier host tool;
no automatic downgrade to an unpinned command is performed.

## Acceptance

Host Rust tests exercise 512/4096-byte media, stale generation, changed
size/CRC, unreadable payload, empty frames, extra indices, maximum
escaped paths and malformed metadata. The Python tests reject missing
empty trailers, path substitution, legacy pathless frames and early
metadata mismatches; resume is tested across torn frames and before a
path arrives. The NVMe QEMU fixture adds a real empty file to both
generations, tests mismatched pins and a deepest-path successful pin,
and requires exact 48-command transcript, 734 data reads and zero
writes. Existing nonempty export and resume evidence is retained.
Exact-head P0 and compiler-warning comparison are required before merge;
host Python tests are not a substitute for guest execution.
