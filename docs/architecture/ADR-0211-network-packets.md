# ADR-0211: Network packets: Ethernet, ARP, IPv4, ICMP echo and UDP

Status: Proposed (draft PR; host tests only; no network driver, no QEMU or
physical hardware evidence)

## Context

WolfOS has no networking at all: no network driver and no code that reads
or writes a packet. The roadmap asks for networking (P1, P5). A driver
alone is not useful without a layer that can read what it receives and
write what it must send, and that layer can be built and checked on the
host before any device is touched.

## Decision

`kernel/src/net.rs` reads and writes Ethernet II frames, ARP for IPv4 over
Ethernet, IPv4 headers, ICMP echo messages and UDP datagrams in buffers
the caller owns. It allocates nothing and touches no hardware. Field
layouts and constants follow the Linux v6.12 UAPI headers kept in
`refs/linux-v6.12` (`uapi-if_ether.h`, `uapi-if_arp.h`, `uapi-ip.h`,
`uapi-icmp.h`, `uapi-udp.h`, `uapi-in.h`, `net-ip.h`); the checksum is the
Internet checksum as `lib-checksum.c` computes it. No code is copied.

Readers refuse rather than guess:

- Ethernet: shorter than the header, longer than 1514 bytes, an 802.3
  length instead of an EtherType, or a VLAN tag.
- ARP: anything but Ethernet hardware and IPv4 protocol addresses of
  lengths 6 and 4, or an opcode other than request and reply.
- IPv4: a version other than 4, a header under 20 bytes, a total length
  shorter than the header or longer than the bytes received, a bad header
  checksum, and any fragment. Options inside the header are skipped, and
  Ethernet padding after the total length is dropped.
- ICMP: only echo request and reply with code 0 and a correct checksum.
- UDP: a length under 8 or past the IP payload, or a non-zero checksum
  that does not match the pseudo-header and datagram.

`Host` holds one IPv4 address on one Ethernet interface. It answers ARP
requests for its address, answers ICMP echo requests sent to its address,
and hands UDP datagrams sent to its address to the caller. It learns
ARP bindings by RFC 826's merge rule into a table of eight, replacing the
least recently learned. It never answers or learns from a group Ethernet
source, an unspecified, broadcast or multicast IPv4 source, or an ARP
sender claiming the host's own address, and never answers a packet whose
IPv4 destination is not its own address, which rules out answering a
broadcast ping.

The module is compiled only for host tests until a network driver uses
it; it builds for `x86_64-unknown-none` without warnings.

## Evidence

- 20 host tests in `make test`, including the RFC 1071 checksum example
  split at every one and two boundaries, a captured IPv4 header with a
  known checksum, a UDP checksum worked out by hand word by word, every
  16-bit payload checked for the zero-checksum rule, and edits of each
  refused field.
- 51 hand-made mutants of the module: 50 are caught. The one left raises
  the point at which the running sum is folded; it gives the same result,
  because the fold only keeps the sum from overflowing.

## Not yet

- No network driver. The next step is a virtio-net driver in QEMU, from
  the virtio headers now kept in `refs/linux-v6.12` and QEMU's
  `virtio-net.c`, and a smoke that pings WolfOS from the host. No claim of
  network support follows from this module alone.
- No IPv4 reassembly, routing, TCP, DHCP or IPv6.
