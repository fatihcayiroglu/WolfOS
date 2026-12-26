# ADR-0417: WolfPkg application packages

WolfOS could run a built-in program, or copy one to `/apps` with
`install NAME`, but had no way to install, upgrade or remove a program
that came as a file, to know which version was installed, or to say who
published it. WolfPkg adds that for desktop programs.

## Decision

- Format (`kernel/src/wolfpkg.rs`): a fixed 168-byte header, then one
  ELF image of at most 32 KiB - 1 (the desktop's ELF buffer). The header
  holds the name (`[a-z][a-z0-9-]*`, up to 16 bytes), a packed version,
  the permissions requested (file read, network, microphone, camera, the
  domains of `app_permissions`), the payload length, the payload's
  SHA-256, and an optional Ed25519 public key and signature over the
  first 104 bytes. Every field is checked; unknown flags or permission
  bits, nonzero reserved bytes, a wrong length, a payload that is not an
  ELF or a hash mismatch refuse the package.
- Trust: the publisher is *verified* only when the key is in
  `TRUSTED_APP_KEYS` and the signature verifies under it (strict
  verification). That list is empty, like the image and driver keyrings,
  until a reviewed key is provisioned. A key nobody trusts proves
  nothing, so such a package is *unverified* whatever its signature.
- Policy: an unverified package installs only when the user adds
  `--unverified`, and it is granted no permission, whatever it asks for.
  A verified one is granted what it asks for. The grant is recorded; the
  launch path does not yet read it (see Limits).
- Installed state: `apps/packages.reg`, one strict text line per package
  (name, version, granted bits, publisher, SHA-256), sorted and parsed
  strictly; a damaged registry refuses every change.
- Transactions: install, upgrade and remove first stage the new image as
  `apps/NAME.elf.new` (read back and re-hashed) and the whole new
  registry as `apps/packages.new`, then commit: check every staged image
  against the new registry, remove images the new registry drops, move
  staged images into place, replace the registry. A crash leaves either no
  `packages.new` (the old state stands, staged images are removed on the
  next run) or a complete one (the commit is finished). The host test cuts
  power after every possible change of an upgrade and a removal and
  checks the volume is wholly old or wholly new each time.
- The same or an older version is refused (no downgrade). An
  `apps/NAME.elf` the registry does not own, such as one copied there by
  `install NAME`, is never replaced or removed.
- The terminal gets `pkg list`, `pkg info FILE`, `pkg install FILE
  [--unverified]` and `pkg remove NAME`; installed programs run with
  `run /apps/NAME.elf`. The build makes two unsigned example packages
  (hello 1.0.0, plot 1.2.0) shown read-only at `/system/packages`.

## Evidence

- 8 host tests with real SHA-256 and Ed25519 (`cargo test --bin
  wolfpkg-tests`): every header field, trusted versus untrusted versus
  forged signatures, install/upgrade/remove, foreign files left alone,
  damaged registries, crash at every step, the terminal output, and that
  the build's packages parse.
- `scripts/qemu_desktop_packages_smoke.py` on the offline normal desktop
  (QEMU, no network adapter): refusal without consent, install with no
  permissions, duplicate refusal, run from `/apps`, remove, the removed
  program no longer runs, and a user copy in `/apps` kept. It runs in the
  desktop-session P0 step.

## Limits

- No package is signed by a trusted publisher yet; key provisioning
  needs a reviewed decision, as for system images.
- The granted permissions are recorded but not yet enforced when the
  program starts: today's file-read enforcement (`app_permissions`)
  covers built-in programs. Binding a launched `/apps` program to its
  registry grant is the next step.
- One ELF per package, no dependencies, no resources, no network
  download. Packages come from the volume or the read-only system files.
- QEMU only; no physical-hardware claim.
