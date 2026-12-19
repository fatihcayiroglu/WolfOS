# ADR-0304: Explicit previous-generation WolfRecovery commands

## Context

ADR-0303 added a checked, read-only WolfFS previous-generation mount.
No Recovery command called it, so a person could not use it even when
the older directory and file checksums remained valid.

## Decision

Expose three commands in the Recovery console:

- `previous files` lists paths and sizes from the distinct older valid
  superblock, identifying the volume generation even when empty.
- `previous show NAME` reads a checked small plain-text file from that
  generation. It identifies the exact generation before displaying
  contents. The same text, size and checksum restrictions as `show`
  apply.
- `previous check` verifies all previous-generation files, including
  large files, reporting checksums and read errors and the generation.

An explicit notice warns that the requested state is read-only and may
be out of date. The selection applies only to that command; ordinary
`files`, `show` and `check` retain their exact existing semantics.
There is no automatic fallback to the older or newer view. If there is
not a distinct previous superblock, say so rather than returning the
current data. A damaged previous directory is refused, and a previous
file whose data has been overwritten is never displayed without a valid
checksum. Nothing changes the boot decision, signed-image rules or
anti-rollback floor.

`DataView` is passed through `UserFiles` to each fresh mount. Both
views use the same bounded `Partition`, which rejects every write
and flush. The previous view additionally uses `Volume::mount_previous`
which rejects modifications through the filesystem itself. Previous
commands cannot initiate machine actions (even an attempted
`previous reboot` is only usage text); they cancel any pending power
confirmation like other console input.

## Verification plan

- Host tests construct real WolfFS generations using its own writer,
  then damage the newest directory and separately damage data in the
  older generation. Require exact content/generation, refusal of
  damaged data, no writes, in-partition reads, unchanged bytes, missing
  previous superblock refusal and ordinary-view independence.
- Parser tests require explicit selection and disallow actions under
  the previous prefix.
- Extend the existing QEMU NVMe boot-volume validator's synthetic
  disk with distinct valid generations. The older directory contains
  notes and photo but not the newly added backup. Type the commands
  over COM1, require the exact older-generation notice, list, note,
  missing-file response, check summary and then ordinary current list.
  Require the exact block-read count and byte-identical disk after boot.
  The validator rejects missing or forged older-generation evidence.
- Python validator tests independently decode both on-disk generations.
  The QEMU and Rust host gate results must come from the exact-head CI.

## Limits

No repair, rollback, restore-in-place, file export, copying data to
another disk or new boot privileges. QEMU uses a trusted constructed
two-generation disk; corruption cases are covered by the host tests,
not an additional real-device fault injection. No physical hardware
verification.
