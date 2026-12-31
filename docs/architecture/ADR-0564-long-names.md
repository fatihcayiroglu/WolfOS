# ADR-0564: Names of 255 bytes, paths of 32 names

Status: accepted.

## Context

A name on WolfFS had at most 32 bytes and a path eight names. Most files of published
programs for Linux, Windows and macOS have longer names or lie deeper: they could not be
put on the volume under the name they are looked for.

## Decision

- **A name has up to 255 bytes, a path up to 32 names and 1023 bytes**, as programs for
  other systems expect. A folder is not moved to where what is in it would have a longer
  path. Only the text counts: it is still one spelling, without marks that hide.
- **The entry stays as it is.** It has the first 32 bytes of its name. The rest is in up
  to four name records, slots of the directory of a kind of their own, of 56 bytes each.
  The entry says where the first is, each record where the next is and whose it is. A name
  is read without a look through the directory, and one of up to 32 bytes costs nothing.
- **What does not hold together is not mounted**: a record that belongs to nobody or to
  another, one too many or too few, text behind the end, a name that is none.
- **Older kernels refuse it.** The first long name, or the first path of more than eight
  names, sets a mark in the superblock, after the committed state was sealed with it, as
  in ADR-0557: they mount the state before that change or nothing. The mark goes with the
  first change after a mount that finds neither.
- **Sealed names stay sealed** (ADR-0534). The first 32 bytes are sealed with a checksum
  of the rest mixed in, and the rest with a stream made from the sealed first part and the
  folder. So two names that differ anywhere look different everywhere, nothing of either
  is readable, and the same name in the same folder is found again. How long a name is can
  be told to 56 bytes, as a file's size can.
- **LIST has a wide buffer.** Programs that were there give 256 bytes, which a name of 255
  with its line's end does not fit: they are told -EFBIG for it, and get everything else.
  With a flag the buffer has 1024 bytes, and the SDKs use that.
- WolfFiles, WolfEditor, recovery, `/data` for services and the four compatibility layers
  take their limits from the same place. `NAME_MAX` and what `statfs` says is 255 now.

## Evidence

- Host tests with the kernel's own code: every length from 1 to 255 written, renamed,
  found, listed, read after a new mount and removed; the power cut at every write of the
  first long name, long folder, deep folder and move to a deep place, with what an older
  kernel would mount; a full directory; fifteen ways in which records don't hold together;
  900 random changes of a sealed volume beside an open one, long names among them.
- The checks for Linux, Windows and macOS make, list and remove long names; the one for
  Linux gives the same answers on Linux itself.

## Limits

- A long name takes up to four more of the volume's 16384 slots.
- A volume of 512 byte blocks writes the directory's pages a name's records are in: up to
  ten more in the worst case.
- Windows programs that ask with `MAX_PATH` see 260 letters, as on Windows.
- QEMU and host evidence only.
