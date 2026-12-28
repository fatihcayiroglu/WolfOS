# ADR-0475: Saved means on the disk

## Context

Since ADR-0471 a change is done for WolfFS before the disk has it. Windows
still said "Saved." at once, `halt` held the desktop until the disk was done or
had failed, and a program could not find out what of its files would stay.

## Decision

- **Three states.** The queue counts every flush WolfFS makes, and how many are
  on the disk: `Progress { given, kept, failed }`. Whoever saves remembers
  `given` and asks later whether that many stay.
- **WolfEditor** says "Saving: not on the disk yet.", then "Saved.". If the disk
  fails first the text counts as unsaved again: "NOT saved: the disk failed."
- **WolfFiles** shows "Disk, saving" or "Disk FAILED" in its first row, and
  behind "Copied." and the like that the disk is still writing. **WolfSettings**
  and the `disk` command say so too.
- **`disk sync`** and `disk check` no longer hold the desktop while they wait.
- **SYNC (88)** waits up to ten seconds for all saved before it. CLOSE still
  only promises a reader the old or the new file. Both SDKs have it; `today`
  uses it before it says that all is well.
- **Leaving.** `halt`, `poweroff`, `reboot` and the launcher's two entries wait
  while the desktop goes on. If the disk fails they say that the last changes
  are lost, and leave only when asked again.
- **`disk eject`** waits too, then lets go of the volume: nothing is written
  until the next start, so the disk can be taken out.

## Evidence

Host tests of each state and of leaving with a disk that is slow or fails.
`scripts/qemu_desktop_slow_disk_smoke.py`: with an IDE disk held to eight writes
a second `today` ends with 3 while its file waits and with 0 after `disk sync`;
`halt` stays until the last copy is on the image; and with a disk that refuses
writes it takes a second `halt`.

## Limits

- "On the disk" is the disk's word after a flush. One that lies about it can
  lose what it said it had.
- After `disk eject` the machine has no files until it starts again. The driver
  keeps the controller, so WolfDeviceManager still refuses to stop it.
- Programs that do not call SYNC say "saved" when CLOSE does.
