# ADR-0546: Programs are packed inside the kernel

## Context

The programs WolfOS comes with are part of the kernel's file. With WolfDarwin
(ADR-0544) that file became larger than the 10 MiB a kernel has on an installed
disk (ADR-0437, ADR-0460), and `disk install` refused it. The place can not grow on
disks that are in use: the fonts begin right behind it.

## Decision

- `build.rs` packs each program, unpacks it again and compares. The kernel holds
  the packed ones. Nothing changes on a disk.
- `model/src/packed.rs` unpacks: repeats in the last 64 KiB and what is between them,
  in whole bytes, so that it takes no longer than copying a few times. It checks every
  count and place, though a signature is over all of the kernel.
- A program is unpacked when it is first asked for, into memory kept for it, and stays
  as it is from then on. So its bytes are the same for every start, for the list of
  files in `apps/`, and for the question whether a file is a program of the kernel.
- `kernel_empty_data.py` also fails when the kernel is larger than its place, and
  reads that from `system_disk.rs`.

## Evidence

- Host tests: what is packed comes back at every small length and at the edges of
  64 KiB; a damaged one is refused or ends, at every byte.
- `make desktop-session-smoke` installs to a disk, starts from it, and copies a program
  out of `apps/` that then runs.
- All programs with ADR-0545's have 8.6 MB, and 5.0 MB packed. The two largest take 3 ms
  each on the machine they were built on.

## Limits

- The memory for the unpacked programs is taken at the start, whether they are used
  or not.
- The room is still 10 MiB.
- DEFLATE would make them about a tenth smaller, and `model/src/deflate.rs` is slower.
  ADR-0562 packs them another way since, by more than a quarter smaller.
