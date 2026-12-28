# ADR-0437: WolfOS on a disk of its own, with updates and rollback

## Decision

- `disk install` in WolfTerminal makes a blank disk start WolfOS by itself,
  through a BIOS or UEFI, with the person's WolfFS volume beside it. Until now
  WolfOS started from its CD image only. `disk format`, which makes the whole
  disk a volume, stays as it was.
- The disk has a GPT with three partitions at fixed places: BIOS boot, a 64 MiB
  FAT32 EFI system partition, and WolfOS data. The FAT32 volume is computed from
  a few numbers, so the kernel has no general FAT writer. The table reader is
  the one the A/B boot volume uses, moved to `wolfos_model::gpt`.
- Limine loads the files for this with the kernel, from the medium that
  started it. None is required: without them only `disk install` is refused.
- Two slots hold a kernel each. `disk update`, typed in a WolfOS started from a
  newer medium, writes that kernel to the slot not in use, reads it back, and
  then changes one sector that says which configuration counts. The old kernel
  stays as the menu's second entry, and `disk rollback` returns to it.
- Each entry carries the kernel's BLAKE2b digest. Limine checks it and refuses
  a damaged kernel, which leaves the menu and the previous version. `disk check`
  reads both kernels too.
- Only a blank disk is installed on: its first 64 blocks are zero. The boot
  sector is written last, so an installation cut short leaves a disk that starts
  nothing and can be installed on again.
- Start-up files that differ from what WolfOS writes are never changed: update
  and rollback are refused, and the person's files stay in use.

The signed A/B slots of ADR-0409 and ADR-0411 are not used here. They need a
first stage that checks signatures before the kernel, and no key is trusted yet.

## Evidence

Host tests read the volume back with a FAT32 reader of their own. They cut the
power at every write of an update, a rollback and the publishing of an
installation, with different cached writes lost: the first kernel offered is
always the old or the new one, whole. `make desktop-session-smoke` installs on
QEMU from the CD, starts from the disk alone, updates, rolls back, and starts
the previous kernel from the menu after one byte of the new one was changed.
The same disk was started through UEFI (OVMF) by hand with `--bios`, which the
CI machine does not have, and `fsck.vfat` finds nothing wrong with its volume.

## Limits

The first two are lifted by ADR-0459.

- The digest finds damage. It does not prove who made a kernel: an update
  trusts the medium the person started from, as an installation does.
- A kernel that starts but does not work is left by hand, from the menu or with
  `disk rollback`; nothing falls back by itself.
- An update replaces the kernel, not Limine's own files.
- Normal boot drives legacy IDE disks by port I/O only, up to 128 GiB; on a
  larger one the backup table is not at the disk's end. Nothing is copied from
  another disk or volume, and no other system can share the disk.
- No physical disk or firmware was tried.
