# ADR-0531: Several people on one machine

## Context

The lock screen of ADR-0524 knows one passphrase. Whoever had it had every
file, so a machine could not be shared.

## Decision

- The first person is the owner and sees the whole WolfFS volume, as before.
  Anyone else has the folder `people/NAME`: it is the root of every path for
  them. This is done in one place, where WolfFS resolves a path, so the shell,
  WolfFiles, WolfEditor, programs, settings, packages, the trash and the parts
  of a passphrase's key are each person's own without knowing about it. What is
  outside has no name. A volume that is mounted anew is seen whole, and the
  owner alone is there then.
- `people.conf` keeps the owner's name and who was here last. Who there is, is
  what folders there are: at most seven besides the owner.
- `people add NAME` needs the owner to have a passphrase. Who comes for the
  first time chooses one before anything else is shown. While there are
  several people, `vault remove` is refused and every start and every
  sign-out asks, whatever `vault lock manual` says.
- `signout`, also in the launcher, waits for the disk, ends every program and
  the desktop, and makes a new desktop from its first state. The windows'
  memory, the clipboard and the editor's text are overwritten.
- Until somebody is let in, Up and Down choose another person. Once somebody
  is in, a locked desktop opens for them alone. Wrong passphrases make the same
  person wait, also after a look at somebody else's name.
- `people remove NAME` moves the folder to the owner's trash. Formatting,
  installing, updating, rolling back and ejecting the disk are the owner's. The
  log of a stop, which tells what everybody did, waits for the owner.

## Evidence

Host tests: nothing outside the root can be found, read, changed or listed, in
WolfFS and in WolfFiles; names, the file and the pause; the door's keys and the
first passphrase. `scripts/qemu_desktop_people_smoke.py` (in `make
desktop-session-smoke`) has two people use one disk over two starts on QEMU and
reads from the image what each could do.

## Limits

- The files are not encrypted: who takes the disk out reads all of them, and so
  does the owner.
- There is no share of the disk for each person: one can fill it for all.
- A person who deletes their own `settings.conf` has no passphrase then, and
  whoever comes next chooses one.
- One person is signed in at a time. A session that hibernated is that of who
  was signed in.
- Another person can still switch the machine off while a desktop is locked.
