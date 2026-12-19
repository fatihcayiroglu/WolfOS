# ADR-0307: Segmented recovery export for files beyond 64 KiB

## Context and decision

The existing whole-file export deliberately reads and verifies a file of at
most 64 KiB twice. Larger binary files therefore have no usable serial
recovery command. Raising that cap would create a potentially long,
uninterruptible console operation and require more receiver memory.

Keep the old whole-file protocol unchanged. Add the explicit command
`export-part INDEX "PATH"` and its `previous` form. Index starts at zero.
Use the exact quoted path from `paths`. Each part covers the canonical
range starting at INDEX * 65536, of length min(65536, remaining bytes).
Empty files use whole-file export. An out-of-range index, overflow, invalid
syntax or absent file yields no part frame. The command limit increases
to 582 bytes so even a maximal escaped path plus a decimal index fits.

WolfFS reads only the blocks intersecting that range, including across
fragmented runs. It reports the CRC32 of the bytes actually read, and
does not claim the part alone matches the committed whole-file CRC.
The read-only adapter mounts the selected generation afresh; no filesystem
or boot-policy writes occur. Every successful frame contains:

- BEGIN: view, generation, committed size and CRC32, part index, offset
  and length;
- PATH: the exact path as lowercase ASCII hex;
- DATA: ordered absolute offsets and at most 32 bytes per line;
- END: part index, exclusive ending offset and the observed part CRC32.

Data is provisional. An I/O or framing failure after BEGIN emits ABORT,
not END. The kernel needs only the block scratch buffer. Unlike whole-file
export, a part does not require rescanning the entire file, so total
payload reads across an ordered series scale linearly with file size.

## Host receiver

Capture all consecutive parts for the **same file and generation** in one
serial log, starting with index 0. The size in BEGIN tells how many parts
are needed. On the host, run:

    python3 scripts/wolf_recovery_parts.py serial.log recovered.bin

The receiver streams to a temporary file in the output directory and
validates strict part order, offsets, lengths, path, view, generation,
committed size and CRC identity, per-part CRC32, and finally the complete
file's byte count and committed CRC32. Missing, duplicated, mixed,
aborted, or invalid parts fail closed. Only then does it fsync and
publish via an exclusive hard link; existing destination files are
never overwritten. A destination filesystem without hard-link support
fails closed. Temporary stages are cleaned on handled failure. Enough
host disk space for the staged file is required. An abrupt host crash can
leave a hidden stage, but never publishes an unverified file.

## Evidence and limits

Host tests exercise partial and full CRCs, order, mixed generations/paths,
malformed/truncated frames, corruption including a valid part CRC with an
incorrect full-file CRC, and atomic no-clobber output. The WolfFS tests
cover a range spanning fragmented runs, invalid bounds, both block sizes,
current/previous generations, exact per-part read counts, and I/O failure.

The NVMe boot-volume smoke uses a 70,003-byte archive present in both
generations, confirms the old whole-file export refuses it, and reconstructs
it from two previous-generation parts using the host receiver on the actual
serial transcript. It requires an out-of-range refusal, exact 543 data
reads, zero writes, and identical original disk bytes.

CRC32 detects accidental corruption; it is not cryptographic
authentication. The receiver is not a signed backup, restore procedure or
physical hardware qualification. Logs contain recovered private data.
