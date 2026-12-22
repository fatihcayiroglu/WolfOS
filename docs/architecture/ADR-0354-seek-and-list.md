# ADR-0354: SEEK and LIST for desktop programs

## Context

A program could read a file only from the start to the end and could
not see what a folder holds (ADR-0343).

## Decision

- SEEK (26: descriptor, offset, whence) moves a reader's position from
  the start, from where it is or from the end, and answers the new
  position. A position outside the file is -EINVAL. A file being written
  has no position to move: -EBADF.
- LIST (27: path, length | first entry << 16, buffer) writes a folder's
  entries, a line each and a folder's with `/` after it, in the order
  WolfFiles shows them, from the entry asked for, as many whole lines as
  fit 256 bytes; it answers the bytes written, 0 at the end. `/` is the
  volume's root. A file is -EISDIR, a missing folder -ENOENT, and `.` or
  `..` -EINVAL, as for OPEN. A folder lists at most 32 entries, as in
  WolfFiles.
- Both are file calls the desktop answers between slices; reading stays
  allowed anywhere on the volume (ADR-0345).

## Consequences

Programs can find files and read any part of one. Listing more than 32
entries waits for WolfFiles' own limit to grow.
