# Other people's work in WolfOS programs

`get`, the program that speaks HTTPS (ADR-0462), is linked with these
crates, unchanged, at the versions `Cargo.lock` names. Their licenses are in
this folder under each crate's name. `win` (ADR-0515) is linked with `libm`.

| Crate | What it does | License |
|---|---|---|
| rustls | TLS 1.3 and 1.2 | MIT, Apache-2.0 or ISC |
| ring | ciphers, signatures, key exchange | Apache-2.0 and ISC, with parts of BoringSSL |
| rustls-webpki, untrusted | certificate chains and names | ISC |
| webpki-roots | Mozilla's list of certificate authorities | CDLA-Permissive-2.0 |
| subtle | comparisons that take the same time | BSD-3-Clause |
| rustls-pki-types, zeroize, once_cell, cfg-if, getrandom | small helpers | MIT or Apache-2.0 |
| libm | functions of numbers with a point | MIT |

`linux` (ADR-0571) is linked with these to unpack packages of Debian.

| Crate | What it does | License |
|---|---|---|
| ruzstd | zstd | MIT |
| twox-hash | zstd's checksum | MIT |
| lzma-rust2 | LZMA2, which .xz files are packed with | Apache-2.0 |

`browse` (ADR-0552) has hashes of the rules of the Public Suffix List
(https://publicsuffix.org), version 2025-04-07, which is under the Mozilla Public
License 2.0 (https://mozilla.org/MPL/2.0/). `scripts/build_public_suffixes.py`
makes them from the list.
