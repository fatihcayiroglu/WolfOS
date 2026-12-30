# ADR-0557: Files in up to 64 pieces

Status: accepted.

## Context

A file could lie in 16 pieces of the disk (ADR-0210). On a disk that is nearly full and
was written on for long, a larger file was refused although there was room for it.

## Decision

- **64 pieces**: 21 extent records of three each behind the file's own. The records are
  the ones there were.
- Files in up to 16 pieces leave the volume as it was, and older kernels go on reading
  it. The first in more sets a mark in the superblock that they refuse, after the
  committed state was sealed with it, as for the marks of ADR-0516 and 0534: they mount
  the state before that change or nothing, never an older one.
- The mark goes with the first change after a mount that finds no such file.
- The longest free pieces are found in one look through the disk, where each piece took
  one before.
- A large file that is written a part at a time (ADR-0532) goes around the room the
  directory needs. It was refused where the longest free piece was the only one with
  that room.

## Evidence

- Host tests with the kernel's own code: a file grows to 64 pieces and is refused with
  nothing written at the next; the power cut at every write of the first change past 16,
  with what an older kernel would mount; the same file written a part at a time; a
  volume without its mark, or a file with a record more, is not mounted.

## Limits

- Nothing puts the pieces of a file together again.
- A commit on a disk of 512 byte blocks with its directory in pages may write up to
  180 KiB for the directory in the worst case, where it was 50.
