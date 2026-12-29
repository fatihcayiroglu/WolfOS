# ADR-0529: Photographs turned, cut and kept

## Context

`view` (ADR-0444, ADR-0456) only showed pictures. A photograph taken with the
camera held upright lay on its side, nothing could be done to a picture, and
a folder was seen one picture at a time.

## Decision

- The camera's Exif note of how it was held is read and undone.
- `E` opens a second bar: turn left and right, mirror, cut, light, contrast,
  grey, undo and save. A cut is dragged with the pointer, or an arrow moves an
  edge in by a twentieth. Every button is reached with Tab and told to the
  screen reader.
- A change is a note of what to do (`picture_edit` in the model), not a new
  picture: the pixels are made from the file each time, for the part that is
  shown or for the copy, so nothing is lost by changing something twice. A
  picture whose rows are turned is read a band at a time.
- `S` writes a copy, `data/view/NAME-N`, the only folder the program may write
  in. The original is never touched. PNG and BMP become PNG; JPEG becomes JPEG,
  written by `jpeg_writer`: baseline, quality 92, less where the file would not
  fit into 4 MiB.
- Leaving a changed picture that was not saved asks once.
- `view FOLDER`, or `T`, shows all pictures of a folder small, and `P` one
  after the other, five seconds each.

## Evidence

Host tests: all eight ways to hold a picture against each other and against
the numbers of the Exif standard, damaged notes, views of turned and cut
pictures at several sizes against the same done at once, tones, drags. JPEG
files written are read back by the reader of ADR-0456, itself compared with
libjpeg-turbo, at several qualities, sizes and with hard edges, and refused
where they don't fit. `qemu_desktop_photos_smoke.py`, in
`make desktop-session-smoke`, compares every change with the emulated screen
pixel by pixel and reads the copies back from the disk.

## Limits

- A copy has no note of camera, place or time, and no transparency: that is
  on white.
- Turning a JPEG copy means writing it anew, with a little loss.
- One step of cutting at a time; no free angle, no brushes, no red eyes.
- The thumbnails are made anew each time a page is shown.
- The words are in English only: programs are not told the desktop's language.
