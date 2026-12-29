# ADR-0534: Files only their person can read

## Context

A passphrase locked the desktop (ADR-0524) and sealed a session that
hibernated, but the files lay on the disk as they were: whoever took the disk
out read them, and with several people (ADR-0531) the owner read everybody's.

## Decision

- `vault files on` seals the files of whoever is here, `vault files off` opens
  them for good, `vault files` says how far that is. It is a person's own
  choice and needs a passphrase and a disk.
- WolfFS seals single entries. An entry carries the number of whose it is; its
  contents are turned block by block with AES-256-XTS (IEEE 1619) and the
  block's number, its name with four rounds of a Feistel network over AES-256.
  Its checksum is of what lies on the disk, so that `disk check` needs no key.
  While there is such an entry both superblocks carry a flag that older
  kernels, and WolfOS's recovery flavour, refuse.
- All of it happens where WolfFS reads and writes blocks and compares names.
  The shell, programs, packages and the trash did not change. Without the key
  a name reads `locked-…`, contents are refused, and nothing is written that
  would lie there to be read.
- The key is random. It is kept in `vault-SALT.fil`, and in a copy beside it,
  sealed for the X25519 pair of the passphrase: so the TPM's part (ADR-0525) and
  the recovery key (ADR-0528) hold for it too, and another passphrase needs only
  another such file, which is written before the settings name it. The
  passphrase's record is in it as well, for a `settings.conf` that is lost.
- Sealing goes on beside the person's work and never waits for the disk. A file
  is written anew and takes the old one's place in one transaction; then every
  block nobody uses is overwritten. A power cut loses nothing, and the next
  start goes on. What is damaged or has no room is left as it was, and counted.
- The first right passphrase after a start has the desktop begin again, so that
  everything reads its files with the key. Signing out wipes the key.
- `settings.conf`, `people.conf`, the passphrase's files and the names of the
  other people's folders stay readable: the door needs them. `vault remove` is
  refused while files are sealed.

## Evidence

Host tests: a power cut at each write of the sealing of a whole volume; 900
random operations with the same outcome sealed and not; what one person sealed
is closed to the owner; a file changed meanwhile, a damaged one and a full disk;
a changed or damaged key file; the vector of IEEE 1619 for the cipher. On QEMU
`scripts/qemu_desktop_seal_smoke.py` (in `make desktop-session-smoke`) cuts the
power during the work, finishes it at the next start, and finds no name and no
line of the files on the disk's image, also after another passphrase was chosen;
opened again every byte is what it was.

## Limits

- Sizes, dates, how many entries there are and which lie in one folder can be
  seen, and that a block changed or did not.
- Nobody is stopped from changing the disk: XTS and a checksum show damage, not
  a forger.
- A drive that moves blocks around by itself, as flash does, may keep old ones
  that were overwritten. Files sealed before they are first written are safe
  from that.
- The key is in memory while its person is signed in, also while the desktop is
  locked.
- Without the passphrase and without a recovery key the files are lost.
- The start itself is not measured: a changed kernel could ask for the
  passphrase.
