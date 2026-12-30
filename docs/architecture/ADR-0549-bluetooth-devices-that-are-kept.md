# ADR-0549: Bluetooth devices that are kept

Status: accepted.

## Context

A paired keyboard was known until the restart (ADR-0484): who has the key of a
pairing can type on this machine and read what is typed, and there was no sealed
storage. WolfVault (ADR-0524) has one now.

## Decision

- **With a passphrase** the devices a person paired are kept in
  `vault-SALT.blu` beside the passphrase's other files. Without one nothing is
  written, and `bluetooth` says so.
- **The file's key comes from the private half** that the passphrase gives, the
  TPM's part and the recovery key included. That half is nowhere on the disk.
  So nobody without the passphrase can read the file, and nobody can put one
  there with a keyboard of their own in it: a file that was changed is not used.
  Sealing for the public half, as for hibernation, would not have stopped that.
- **`bond_seal` in the model** has the form: BLAKE2b as in the rest of the vault,
  a new random number for each writing, one length for any number of devices.
- **Nothing is called before the passphrase.** Then the devices come back by
  themselves over links encrypted with their own keys. A desktop that was only
  locked still has them.
- **They are the person's.** When someone else signs in, devices that are there
  go on until the restart, since the next passphrase has to be typed on
  something, but they do not come into the other person's file.
- **Each device keeps the address it knows this computer by**, as that is new
  with each start for whoever is paired then.
- Another passphrase writes another file before the old one is removed. No
  passphrase any more removes it.

## Evidence

- Model tests: every changed byte of the file, another person's key, a full
  table, and a device taken back by a start with another address.
- `make desktop-bluetooth-smoke`: a keyboard and a mouse are paired, a passphrase
  is chosen, and the machine starts again from the disk. Their keys are nowhere
  on its image. Nothing is called before the passphrase; after it both come back
  without pairing. A file with one bit changed is not used.

## Limits

- The passphrase after a start has to be typed on another keyboard, by USB or
  built in.
- Who has the disk can put an older file of the same passphrase back, and so a
  device that was forgotten since.
- The keys are in memory while the person is signed in, also when the desktop
  is locked.
- No physical device was tried.
