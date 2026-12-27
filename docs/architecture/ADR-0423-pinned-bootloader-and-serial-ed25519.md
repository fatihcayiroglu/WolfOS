# ADR-0423: Pinned bootloader fetch and serial Ed25519 arithmetic

## Decision

- Limine is fetched by commit id, not by branch name. The id addresses the
  content, so a second server cannot change what is built: the project's
  GitHub mirror is tried when codeberg.org drops a transfer or refuses the
  client. Three rounds, each command bounded to 180 s; a server without the
  pinned commit is skipped, and nothing is installed unless `HEAD` equals
  the pin. The pin is v10.8.5, the head of `v10.x-binary` on the mirror.
- `curve25519-dalek` moves from 4.1.3 to 4.1.4, which fixes invalid points
  from its AVX-512 IFMA backend, and is built with its `serial` backend.
  The kernel is a soft-float target and must not run vector code in the
  first place. The SIMD backend's per-function SSE/AVX2 features were also
  the source of the one future-incompatibility notice every build printed.
  The choice is in `.cargo/config.toml` under `[env]`, where the crate's
  build script reads it, so the kernel's own compiler flags are unchanged
  and the warning audit still compares like with like.

## Evidence

- Main P0 run 52111416890 failed on `ded46b30` after every host test had
  passed, when the Limine clone was cut off (`curl 92 HTTP/2 stream`).
- `scripts/test_fetch_limine.py` runs against real local repositories: the
  mirror is used, a dropped transfer is retried, other content is refused
  and leaves nothing behind, and a branch or short id is not a pin.
- The release kernel builds without any warning, the inherited notice
  included. The driver signature, package and update tests pass on the
  serial backend.

## Limitations

Signature checks are slower without SIMD; no boot path verifies enough
signatures for this to be measured yet. A new Limine release needs a
deliberate change of the pin.
