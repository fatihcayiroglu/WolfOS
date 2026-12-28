# ADR-0463: IPv6, datagrams, and programs that are called

## Context

The network service (ADR-0431) spoke IPv4 only and opened TCP streams outward.
Its TCP took one segment after another: whatever overtook another was thrown
away, a loss cost a whole timeout, 4 KiB were on the way at most, and no one
could call a program. Many networks today give IPv6 only.

## Decision

- **IPv6 stands beside IPv4** in one stack (`net_stack`): `net6` does neighbour
  and router discovery, addresses from prefixes with duplicate detection,
  group reports, echo, and a path's packet size; `dhcp6` leases an address or
  only asks for name servers, as the router says. A name's IPv6 and IPv4
  addresses are asked for at once, IPv6 is tried first, and the next address
  after 3 s without an answer. Addresses made from prefixes come from random
  numbers, never from the hardware address, so that a machine cannot be
  followed from network to network.
- Discovery is believed only from this link (hop limit 255, a router only from
  its link-local address), a neighbour's answer only to a question, and a
  smaller packet size only with a piece of the connection it is about, never
  below 1280 bytes. Mapped IPv4 addresses, routing headers and fragments are
  refused.
- **TCP** keeps up to four pieces that came early, sends a lost segment again
  after three repeated answers, slows down as RFC 5681 and 6582 say, and
  measures its timeouts. 32 KiB may be on the way to a program.
- **Datagrams** are whole or not there: a buffer too small for the largest,
  1232 bytes, is refused, not filled with a part. A datagram handle hears its
  own host and port and nobody else.
- **To be called is a consent of its own.** `net allow PID` lets a program
  call; only `net serve PID` lets it listen, and then only for machines of
  the same network, which an address's own prefix decides. `net serve PID all`
  opens it to everybody. Nothing is saved, no system call grants either, and
  `net deny PID` ends every connection and listener at once. Nobody listens
  by default: a call to any other port is refused.
- A flood of half-open calls holds at most four places and never the last
  ones: programs' own connections go on. One program has at most six handles,
  all together twelve.
- System calls **83 to 87**: NET_DATAGRAM, NET_LISTEN, NET_ACCEPT, NET_SEND_TO
  and NET_RECEIVE_FROM. `serve` is a program that is called; `ask -u` sends a
  datagram.
- The 82574L now also takes multicast frames, which discovery needs. It stays
  out of promiscuous mode, and the stack drops groups it is not in.

## Evidence

Host tests: `net6`, `dhcp6`, `tcp` (with sixty random networks that lose,
double and reorder), `dns`, `net_stack`, `net_service`.
`scripts/e1000e_desktop_smoke.py` runs the real desktop in QEMU behind VT-d on
three networks: against this host's own TCP and UDP through QEMU's NAT, both
calling and called, four callers at once; on an IPv4 network with forged
answers and losses; and on an IPv6-only one (`wolfos_lan6.py`) with a router,
DHCPv6 and DNS, forged advertisements and answers, segments lost and
overtaken, a path narrower than the network, and a stranger who is let in
only after `net serve PID all`.

Measured in QEMU (TCG, two processors), a 300000-byte page by `fetch`, three
times, median: with 20 ms to the server and back 94 kB/s before and 711 kB/s
now; with one segment in fifty lost as well, 66 kB/s and 490 kB/s. Without a
delay both give about 3.5 MB/s: there the program's calls are the limit.

## Limits

- QEMU only. No physical Ethernet controller has been tried, and normal boot
  still admits none.
- The IPv6 peers are this project's own test network. The host that runs the
  tests has no IPv6, so no other system's IPv6 has been met yet.
- No window scaling or selective acknowledgement, no fragments, no
  multicast for programs, no temporary addresses that change daily.
- Consent is per program and direction, not per host or port.
