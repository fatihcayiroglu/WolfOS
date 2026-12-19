# ADR-0306: Exact WolfFS paths in the Recovery console

## Problem

WolfFS permits eight path components of up to 32 printable ASCII bytes
each (263 bytes including the separating slashes). Recovery accepted
only 64 command bytes, and its ordinary show/export commands trimmed
whitespace around the path. In addition, the serial output adapter
could not print a complete deepest path. These limits made some valid
files impossible to retrieve even if their contents were intact.

## Decision

Keep the ordinary `files`, `show NAME` and `export NAME` commands
compatible for short ordinary names. Add:

- `paths`: list the selected generation's exact quoted file paths,
  each followed by its byte count.
- `show-path "PATH"`: show the small text file at the exact quoted
  path; preserve bytes including leading/trailing spaces.
- `export-path "PATH"`: export the selected file using the unchanged
  checked serial transfer protocol (64 KiB size limit).
- Prefix any of these with `previous` to select only the previous
  generation (no fallback or persistent selection).

Copy the quoted portion of a `paths` line into a command, retaining
quotes and escapes. Only double quote and backslash are escaped
(`\"` and `\\`); malformed escapes, unclosed quotes, controls,
empty paths and decoded paths over the WolfFS limit are refused.
No shell expansion or interpretation of path components is introduced.
The Recovery command limit is 558 bytes, enough even for every path
byte to be escaped. A bounded 622-byte serial output buffer can emit
the quoted path and size without truncation. Compile-time and
host tests bind the path bound to WolfFS's maximum.

No write, repair, boot-policy change, allocation or new data trust is
introduced. CRC32 remains an accidental corruption check and is not
authentication.

## Evidence required

- Host parser round-trips whitespace, quotes, backslashes and maximal
  paths; malformed syntax must not read a file or carry through a
  pending power confirmation. Legacy commands remain unchanged.
- Host WolfFS tests create a deepest path on both 512- and 4096-byte
  devices, then list, show and export it from both generations; a
  current-only file is not found in the previous view, and the disk
  remains byte-identical.
- The NVMe QEMU boot-volume smoke carries seven real directories and
  a full-length file path with quotes, backslashes and spaces in two
  separate, checksummed directory snapshots. It requires exact
  output from both path listings, a text read and a previous export
  using commands exceeding 500 bytes, refusal of malformed and
  overlong commands, exact read counts (four metadata blocks per
  valid data command) and zero writes to the unchanged disk.

This is bounded read-only recovery evidence, not hardware or production
backup qualification. Files larger than the serial export bound still
need a separate recovery workflow.
