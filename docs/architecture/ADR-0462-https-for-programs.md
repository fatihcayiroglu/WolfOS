# ADR-0462: HTTPS for programs

## Context

Programs reached the network over plain TCP (ADR-0431): anyone on the way
could read and change what they sent. TLS needs three things WolfOS lacked: a
library too large for a program of 248 KiB (ADR-0441), random numbers for
keys, and the clock, which exists since ADR-0433.

## Decision

- **TLS runs in the program that uses it, in Ring 3.** The kernel carries
  bytes and never sees a key, a certificate or a protocol message. A mistake
  in that code reaches what its program may reach and no more.
- **No cryptography of our own.** The protocol is rustls 0.23.49, the ciphers
  are ring 0.17.14's, chains and names are checked by rustls-webpki 0.103.17,
  and the authorities are Mozilla's, from webpki-roots 1.0.12. Versions are
  exact and `Cargo.lock` holds their checksums; `docs/licenses` holds their
  licenses.
- `user/web` is the library: `tls` carries records between rustls and a
  connection, `http` speaks HTTP/1.1 over it. TLS 1.3 and 1.2 are offered.
  There is no way to turn a check off. A person may add authorities from a
  PEM file; Mozilla's stay.
- A page is whole only when its length, its last chunk or the server's own
  goodbye says so. A connection that merely stops is reported as cut off. An
  answer that can be read in two ways, two lengths or a length and chunks, is
  refused. An address moves from HTTP to HTTPS but never back.
- `get [--ca FILE] ADDRESS` is the program. It needs `net allow PID` like the
  others, and saves a page only once it is whole.
- **RANDOM (82)** fills up to 256 bytes from the kernel's generator, seeded
  and checked from the processor (ADR-0223, ADR-0224). Without a source it
  is -ENODEV and there is no connection: nothing weaker stands in.
- **Programs may take 510 pages**, just under 2 MiB. The launch no longer
  keeps lists of pages: it works each page out from the program headers it
  checked, and the frames' addresses are in a pool of their own instead of on
  the boot stack. Every check a launch made is still made, in the same order,
  and the audit reads back every page as before. The image a consent is
  bound to may be as large, still compared byte for byte.
- `get` is built by Cargo for `user/x86_64-wolfos.json`: the kernel's target
  has no vector registers, which ring needs and the kernel keeps for each
  program (ADR-0369). It is linked by the rules every program is, so it runs
  wherever the kernel places it. Cargo builds it once for all flavors.

## Evidence

- `cargo test -p wolfos-web`, against rustls servers over TCP: pages over both
  protocols, cut into odd pieces; servers with a wrong name, an unknown,
  self-made or forged authority, an expired or future certificate, one that
  is not for servers, and a chain through a certificate that may not vouch,
  each refused and told so; no clock; one bit changed at 27 places; pages cut
  short; and answers that are not HTTP or are ambiguous.
- `make e1000e-desktop-smoke` runs `get` in Ring 3 against OpenSSL on the
  host: 300000 bytes over TLS 1.3 and over TLS 1.2 with RSA, a page that
  moved from HTTP to HTTPS, and an untrusted, a misnamed, an expired and a
  TLS 1.1 server, none of which received a request.
- The launch host tests run with 510 pages; no kernel stack frame grew past
  the budget.

## Limits

- QEMU evidence behind VT-d only: normal boot still admits no Ethernet
  controller, and no server on the Internet was asked.
- Certificates are not checked for revocation, and there is no post-quantum
  key exchange: ring has none.
- One request a connection, HTTP/1.1 only, no compression, no resumed
  sessions.
