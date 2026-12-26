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
  A verified one is granted what it asks for.
- Enforcement of file read: when a program is loaded from the volume, the
  desktop hashes its image. If that is the image of an installed package
  that was granted no file read, wherever the file now sits, the process
  is *confined*: OPEN and LIST work only inside its own folder
  `data/NAME/` and return -EACCES elsewhere, the boot files included.
  Writes were already limited to that folder (ADR-0345). A damaged
  registry confines. If `apps/NAME.elf` of an installed package is no
  longer that package's image, it does not start. Built-in programs and
  user files that are no package's image keep ADR-0345's rules.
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
  (hello 1.0.0 asking for nothing, reader 1.1.0 asking for file read)
  shown read-only at `/system/packages`.

## Evidence

- 9 host tests with real SHA-256 and Ed25519 (`cargo test --bin
  wolfpkg-tests`): every header field, trusted versus untrusted versus
  forged signatures, install/upgrade/remove, foreign files left alone,
  damaged registries, crash at every step, which images are confined,
  the terminal output, and that the build's packages parse. An
  `app_files` test checks a confined process opens and lists only its
  own folder and that the confinement ends with the process.
- `scripts/qemu_desktop_packages_smoke.py` on the offline normal desktop
  (QEMU, no network adapter): refusal without consent, install with no
  permissions, duplicate refusal, run from `/apps`, remove, the removed
  program no longer runs, and a user copy in `/apps` kept. The installed
  reader is confined: it cannot open `/system/readme.txt` (exit 1 after
  two calls), it reads its own `data/reader/readme.txt` and is then
  refused `docs/readme.txt` (exit 5 after 78 calls), while the built-in
  reader still reads the system readme (exit 0). It runs in the
  desktop-session P0 step.

## Limits

- No package is signed by a trusted publisher yet; key provisioning
  needs a reviewed decision, as for system images.
- Only file read is enforced. Network, microphone and camera have no
  Ring 3 device calls yet, so there is nothing to grant or refuse there.
- At most 16 confined programs run at once; a 17th does not start.
- One ELF per package, no dependencies, no resources, no network
  download. Packages come from the volume or the read-only system files.
- QEMU only; no physical-hardware claim.
