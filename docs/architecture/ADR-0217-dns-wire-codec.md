# ADR-0217: Bounded DNS A/IN wire codec

Status: Proposed; host tests wired into make test, exact-head CI required.

RFC 1035 sections 4.1 and 4.2 (https://www.rfc-editor.org/rfc/rfc1035.html)
define the DNS message and classic 512-byte UDP limit. RFC 9267
(https://www.rfc-editor.org/rfc/rfc9267.html) discusses unsafe decompression
and record processing. The implementation is original Rust.

The codec writes one recursive A/IN question for an ASCII hostname (including
punycode already supplied by the caller), checks the transaction ID, question,
response flags and bounds, and returns the first directly matching A/IN
answer with its TTL only after all RR envelopes have been consumed.
Compression targets must be earlier observed name boundaries; a per-name
visited bitmap rejects loops. Unknown RDATA is opaque and pointers into it
are not supported. Additional and authority records never supply answers.
The codec rejects CNAME answers for the queried owner rather than following
them. It is not a complete DNS resolver.

No allocation, new dependencies, network I/O or hardware writes. Caller must
bind replies to the queried server and ports, select unpredictable IDs and
source ports, manage retry/timeout and apply TTL. No authentication, DNSSEC,
EDNS, TCP fallback, caching, IPv6, or CNAME chasing. No QEMU DNS proof yet.
No existing tests removed or changed. Eight unit tests cover query layout,
hostname boundaries, response matching, truncation, compression and record
selection. Local Rust execution unavailable; CI is not claimed until checked.
