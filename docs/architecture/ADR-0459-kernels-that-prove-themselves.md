# ADR-0459: Kernels that are signed and have to prove themselves

## Context

ADR-0437 let Limine check a digest of each kernel. That finds damage, but a
damaged kernel left the person at a menu, one that crashed was left by hand,
and nothing said who made a kernel. The signed A/B slots of ADR-0409 had no
first stage to check them.

## Decision

- **WolfStart** (`start/`) is that stage. Limine starts it by its digest and
  loads both kernels and a small record beside it. WolfStart measures the
  kernels, checks the record and any signature, picks a slot, and hands over
  the machine as Limine would have. An update never replaces WolfStart, so a
  bad kernel cannot keep the previous one from starting.
- **A trial.** `disk update` marks the new kernel as on trial, with three
  tries. WolfStart writes each try to the disk before it starts the kernel. Out
  of tries, the slot is given up and the previous kernel starts. If the disk
  takes no writes, a kernel on trial is not started at all.
- **Proof.** The desktop confirms its kernel after it has run for 30 seconds,
  or when the person ends the session from it. A kernel on trial that panics,
  faults or gives up before then restarts the machine by itself.
- **Signatures.** `scripts/wolfos_sign.py` makes an Ed25519 key and signs a
  kernel's SHA-256, size and security version, in the format of ADR-0409. The
  public halves are listed in `boot/image-keys.txt` and built into WolfStart.
  With a key there, WolfStart starts only kernels one of them signed.
- **No going back below a fix.** A confirmed signed kernel raises the record's
  lowest security version. Rolling back within a version stays possible.
- `disk trust`, typed in a WolfOS started from a medium, gives the disk that
  medium's WolfStart and so its keys, if they accept the kernel in use. That
  is also how a key is replaced. `disk update` and `disk install` refuse a
  kernel the disk would not start before they write anything.
- A disk from before this ADR still starts and is converted by its next
  update.

No key is provisioned. The owner makes one on a machine of their own; none is
made in CI, and a published test key in the list fails a test. Until then
WolfStart checks for damage, as before, and falls back by itself.

## Making a key

```bash
python3 scripts/wolfos_sign.py keygen --passphrase private.pem
```

```bash
python3 scripts/wolfos_sign.py key --number 1 private.pem >> boot/image-keys.txt
```

```bash
make iso IMAGE_KEY=private.pem IMAGE_KEY_NUMBER=1
```

## Evidence

Host tests cut the power at every write of an update, a rollback, a conversion
and a new WolfStart; every bit of a manifest and its signature is flipped and
refused. `make desktop-session-smoke` on QEMU installs, updates, confirms and
rolls back through WolfStart. It damages the new kernel, makes it crash at its
first instruction, and starts it on a machine where no desktop can run: each
time the previous one starts by itself, after three tries where it was tried.
A controller without writes, a key made for the run, an unsigned update, and a
kernel changed together with its record are tried there too.

## Limits

- Limine and WolfStart are not signed: whoever can write the disk can replace
  them. That needs Secure Boot, with a key the firmware knows.
- The CD starts its kernel directly, as before.
- A kernel that hangs without a panic is left by switching the machine off;
  that uses up a try. There is no hardware watchdog.
- WolfStart writes through the legacy IDE ports only, like the normal desktop.
- Confirmed means that the desktop ran, not that every device works.
- No physical disk or firmware was tried.
