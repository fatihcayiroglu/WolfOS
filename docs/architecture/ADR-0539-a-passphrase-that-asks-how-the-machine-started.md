# ADR-0539: A passphrase that asks how the machine started

## Context

A part of the key behind the passphrase can lie in the machine's TPM (ADR-0525).
That stops who has only the disk. It does not stop who changes the disk and
gives it back: another WolfStart or another bootloader configuration could
start a kernel that writes down the passphrase. The firmware measures what it
starts into the TPM, but Limine measures nothing, and its configuration changed
with every update.

## Decision

- **One measurement stands for all.** On a disk installed from now on, the
  bootloader's file for UEFI, `BOOTX64.EFI`, carries the BLAKE2b digest of its
  configuration, in the place Limine has for it. The configuration names
  WolfStart by its digest, and WolfStart with a key starts only signed kernels.
  So the firmware's measurement of that one file, PCR 4, is another one as soon
  as the configuration or WolfStart is, and Limine itself stops at a
  configuration that is not the one enrolled.
- **An update changes none of it.** The configuration names both kernels and
  their fonts without digests, which WolfStart checks from the record. A slot
  with nothing in it yet has files that say so. Only `disk trust`, which
  replaces WolfStart, writes a new configuration: the bootloader has two
  places, the new one is written and read back, and one sector switches both.
  After a power cut at any write the disk starts, the old way or the new.
- **`vault set start`** seals the TPM's part to PCRs 0, 2, 4 and 7 of the
  SHA-256 bank, and to the passphrase, by a policy session. After a start that
  measured something else the TPM gives nothing, whatever is typed; the desktop
  says so, and that it is no wrong passphrase.
- **It is refused where it would promise too much**: started from a CD, through
  a BIOS, from a disk installed before this, or with a WolfStart that starts
  kernels nobody signed, and if the firmware left PCR 4 empty.
- After new firmware or `disk trust` the recovery key opens (ADR-0528), and
  `vault set start` once more takes the machine as it is then. As after every new
  passphrase, the paper's key is void and `vault recovery` makes another.
- The menu's editor is off on such a disk.
- **WolfSettings** has the passphrase, the recovery key, the part in the TPM,
  sealed files (ADR-0534) and locking by itself as rows of their own. They do
  what `vault` does, by the same code, and what that would print is a notice.
  A passphrase that asks how the machine started stays one when it is changed.

## Evidence

Host tests cut the power at every write of an installation, an update and a new
WolfStart on such a disk, compare what the firmware would measure before and
after an update, and run the seal against a TPM in software that keeps PCRs and
sessions. `scripts/measured_start_smoke.py` (`make measured-start-smoke`) does
it under OVMF with swtpm and a key made for the run: set, opened at the next
start, and after an update of the kernel; not from the CD, not through the BIOS,
not after `disk trust`, each time until the recovery key; and with a changed
configuration the bootloader does not start at all.

## Limits

- It needs a key in `boot/image-keys.txt`, and none is provisioned.
- The files are still not signed for Secure Boot. Who changes them is not
  stopped from starting the machine, only from getting the key.
- An older kernel with a good signature opens too: the lowest version that may
  start is written on the disk, not in the TPM.
- What reads memory while the machine runs, or a TPM's wires, is not stopped.
- Disks installed earlier start and update as before, and have to be installed
  again for this.
- QEMU, OVMF and swtpm only: no physical TPM or firmware was tried.
