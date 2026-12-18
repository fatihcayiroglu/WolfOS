# ADR-0217: DNS stub resolver for one A query

Status: Proposed (draft PR; host tests and a QEMU proof flavor only; no
physical hardware evidence)

## Context

ADR-0216 gives the guest its address and its DNS server from DHCP. A
general-purpose system names hosts, so it has to turn a name into an
address. The smallest useful piece is a stub resolver: ask one recursive
server for the A records of one name and read the answer safely.

## Decision

`kernel/src/dns.rs` is a host-tested stub resolver, written like `net.rs`
and `dhcp.rs`: caller-owned buffers, no hardware access, no allocation.

- `query` writes one recursive query (RD set, one question, type A,
  class IN). Names are letters, digits and inner hyphens, at most 63
  bytes a label and 255 bytes on the wire, with one optional trailing dot.
- `Answer::parse` reads the response to that query. It is refused, not
  guessed at, when the id differs, it is not a standard-query response,
  TC is set, the response code is an error (NXDOMAIN reported apart from
  other failures), the question is not the one asked, a record runs past
  the message, or a name uses a label type other than plain labels and
  pointers.
- Every compression pointer must point before every place the name has
  already been read from. A name is therefore read in a bounded number of
  steps whatever the message holds; pointer loops and forward pointers
  are errors.
- The answer section is followed from the asked name through at most
  eight CNAME records. Up to four A records for the final name are kept
  (`more` says when there were others), records of other names, types or
  classes are skipped, and the TTL kept is the smallest of the records
  used. A CNAME after an A record, or a CNAME with data past its name, is
  an error.
- The layout and numbers follow FreeBSD 14.1's `arpa/nameser.h` and
  `ns_parse.c` (`refs/freebsd-14.1/`). No code is copied.

The host tests include every truncation of a good answer (each must be
`Truncated`, never a panic) and 20,000 random mutations of one (none may
panic). All 36 hand-written mutants of the parser are killed by the tests.

The virtio-net proof (both flavors), after its DHCP lease, ARP, pings and
UDP echoes, asks for `wolfos.test` and requires one address, 192.0.2.10,
reached through one CNAME. It prints

    WOLFOS_VIRTIO_NET_DNS id=0x5744 name=wolfos.test server=10.0.2.2:47053 address=192.0.2.10 addresses=1 aliases=1 ttl=60

before its OK line. The query goes to the gateway on UDP port 47053, which
QEMU forwards to the host's loopback like the echo datagrams. There the
validator runs a responder that answers only that query, with a CNAME to
`host.wolfos.test` and one A record, both using compression pointers. The
validator checks the line, that the responder received exactly the one
expected query, and that QEMU's packet capture holds that query from the
guest and that answer to it.

## What this does not show

- Not QEMU's own DNS forwarder (10.0.2.3): that answers from the CI
  machine's resolver and the internet, so it would not give a fixed,
  checkable answer. The responder is the validator's.
- No retransmission, timeouts, several servers, search domains, caching,
  TCP fallback for truncated answers, IPv6 (AAAA) or DNSSEC.
- No randomized query ids or source ports. A resolver that talks to
  untrusted networks needs both against spoofed answers; this proof uses
  fixed ones so the validator can check them.
- QEMU user networking only. Nothing here is evidence about any other DNS
  server or about physical network hardware.

## Alternatives

- Use QEMU's forwarder at 10.0.2.3: depends on the CI host's network and
  resolver, so a pass or failure would not be about WolfOS.
- Parse names recursively without the backwards-pointer rule: simpler,
  but a crafted message could loop or recurse without bound.
