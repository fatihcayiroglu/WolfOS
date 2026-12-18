# ADR-0219: WolfFS keeps its directory in memory as its bytes on disk

Status: Proposed (draft PR; host tests only; nothing on disk changes)

## Context

A mounted WolfFS volume (ADR-0205 to ADR-0210) holds the committed
directory in memory, and every change works on a copy of it. That copy was
an array of `MAX_FILES` decoded `Entry` values. A decoded entry takes 120
bytes, nearly twice the 64 it takes on disk, because it carries both a
file's fields and an extent record's three runs side by side. So a
`Volume` took 7,736 bytes, and the kernel has no heap: the volume and its
copies live on the stack or in a static.

A write held more than that at once: the volume, the working copy, a second
copy for the placement it tries, and a third copy of the committed state
inside `commit`, which nothing needed: the encoder only reads it. That is
four arrays of 7,680 bytes, about 30 KiB, for a directory whose disk form
is 4 KiB.

Growing the directory past 64 entries is on the P3 list. With the old
in-memory form every doubling would cost about 7.7 KiB per copy. The memory
each entry costs has to come down first.

## Decision

- The directory in memory is a `Table`: `MAX_FILES` slots of the 64 bytes
  each entry has on disk. A `Volume` is now 4,152 bytes.
- An entry is decoded when it is read. `Entry::decode` keeps every check it
  made; mount still decodes every slot with it and refuses the volume on
  the first that fails, before any slot is trusted. Reads after mount use
  `Entry::parse`, which reads the same fields without repeating the checks.
  `decode` is now its checks followed by `parse`, so the two cannot drift
  apart in what they read.
- A slot is only ever given bytes `decode` accepted at mount, or bytes
  `encode` wrote from an entry a change built. A test shows every slot of a
  volume after files, a split file, a directory, a rename and a remove
  decodes to exactly what `get` returns and encodes back to the same bytes.
  A second test changes every byte of a valid file, directory, record and
  empty entry to nine values and checks that wherever `decode` accepts the
  result, `parse` reads the same entry.
- A commit writes the slots' bytes as they are. The superblock's count of
  used entries is taken from the bytes (`occupied`), which matches
  `Entry::occupied` for every entry that decodes.
- `commit` no longer copies the committed state to seal the volume; it
  reads the volume's own table. A write now holds the volume and two copies
  of 4 KiB each (a move of one into the other aside, as before).
- `Volume::files`, `entries`, `children` and `find` return entries by value
  instead of by reference. `Entry` is `Copy`. The callers that copied the
  result (two in `vfs_data`) now take it directly, and the one in
  `recovery_data` that passed it to `Volume::path` now passes a reference.

Nothing on disk changes. Every existing test passes unchanged in what it
asserts; tests that edit a directory by field now decode the table, edit,
and encode it back (`Table::decoded`, `Table::encoded`, test-only), so a
test can still write entries no commit would.

## What this does not show

- It does not raise `MAX_FILES`. That needs the seal against older kernels
  that ADR-0205 and ADR-0209 used for their layout changes, and is the next
  step.
- The kernel's actual stack use was not measured. The sizes above are
  `size_of` of the types and a count of the copies in the code.
- Reads decode an entry each time, where they used to read a field. The
  WolfFS host tests take about 6.6 s optimized, against 4.9 s before, and
  about 53 s unoptimized, against 36 s. No timing was taken in the kernel.
- Host tests only. The NVMe WolfFS QEMU smoke exercises the same code in
  CI; no physical hardware was used.

## Alternatives

- A smaller `Entry` with the same fields: a file's fields alone take 72
  bytes once aligned, and a record's runs need 48 more, so no layout of the
  decoded form reaches 64.
- Reading the directory from disk for every operation and holding none of
  it: bounded at one block, but every lookup and every allocation scan
  would read the device. That fits a much larger directory better than
  this one, and can follow once the directory can grow.
