# ADR-0562: Programs packed tighter

## Context

An installed disk has 10 MiB for a kernel (ADR-0437, ADR-0460), and that place can not
grow on disks in use. With WolfDarwin's windows (ADR-0560) 35 KB of it were left. The
programs inside, packed as ADR-0546 says, were 6.5 of the 10 MiB.

## Decision

- Programs are packed **as LZMA has it**, which its author gave to the public, in code of
  our own: `build/pack.rs` packs, only while WolfOS is built, and `model/src/packed.rs`
  unpacks, without unsafe code. It takes the place of ADR-0546's way of saying the same.
- **The packer looks for the cheapest way**: for each 4096 bytes it weighs letters, the
  last four places and new repeats by what their bits would cost then.
- **Calls and jumps say places, not distances**, while they are packed: then calls of one
  function are the same bytes each time.
- What a bit was likely to be needs 15 KiB while a program is unpacked. The kernel keeps
  that beside the images, not on its stack.
- All else of ADR-0546 stays: each program is unpacked when it is first asked for, once,
  and `build.rs` unpacks what it packed and compares.

## Evidence

- Host tests: what is packed comes back at every small length and at the edges of 64 KiB,
  also when it repeats from far back; a damaged one is refused or ends, at every byte.
- Python's `lzma` reads what the packer wrote, as an independent look.
- The programs have 11.4 MB, and 4.7 MB packed instead of 6.5 MB.

## Limits

- Unpacking takes about a twentieth of a second for each megabyte, once for each program
  after a start. The desktop waits for it.
- The room is still 10 MiB.
