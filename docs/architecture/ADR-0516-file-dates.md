# ADR-0516: When a file was written

## Context

WolfFS has never kept dates. Windows build tools (ADR-0515) decide by them what
to build again; without them every build is a full one, or a wrong one. An entry
has 64 bytes and all are in use.

## Decision

- **Where.** The upper half of an entry's block count, which no file reaches
  (2 TiB at the smallest block): seconds since the start of 2000, 0 for unknown.
  A volume of 2^32 blocks or more gets no dates.
- **Older kernels** would call such an entry damaged. As when the directory grew
  (ADR-0220, ADR-0440), the first commit with a date is preceded by a copy of the
  committed state marked `DATED`, and the mark stays while an entry has a date.
  An older kernel then finds no slot it can read and refuses the volume; it never
  mounts an old state and commits over a newer one. An entry with a date on a
  volume without the mark is damage.
- **Only in `data/win/` for now.** A person may go back to the previous version of
  WolfOS (ADR-0409), which would refuse a volume with dates. So only what Windows
  programs keep is dated; once every version one can go back to reads dates,
  everything can be.
- Writing a file or making a folder dates it, moving keeps the date, a copy is
  new.
- `FILE_INFO` with bit 16 in the length writes a third word, the date in seconds
  since 1970 or 0. Without it nothing changes for programs.

## Evidence

- Host tests: dates kept over writing, moving and mounting; the mark set and taken
  back; power cut at every write of the first dated change with every kind of torn
  write; a date without the mark refused.

## Limits

- One second. A folder's date is when it was made, not when something in it
  changed.
- After a Windows program saved a file, WolfOS from before this cannot read the
  volume until everything in `data/win/` is removed.
