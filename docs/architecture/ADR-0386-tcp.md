# ADR-0386: TCP

## Context

WolfOS's network path leased an address by DHCP, resolved names over DNS,
answered ARP and ping and exchanged UDP datagrams over virtio-net (ADR-0211
to ADR-0218). It had no TCP, and most of what a network is used for, from
HTTP to remote shells, runs over TCP.

## Decision

1. **`kernel/src/tcp.rs`, like `net`:** no hardware, no allocation and
   caller-owned buffers. It covers segment parsing with the pseudo-header
   checksum and strict options, segment writing, and one connection that
   WolfOS opens (RFC 9293's state machine from SYN-SENT to TIME-WAIT).
   Sequence arithmetic wraps. The MSS is the smaller of the two sides', and
   sending is limited by the peer's window and the MSS. Every byte is kept
   until it is acknowledged, and a timeout sends again from the oldest
   unacknowledged byte with the timeout doubling (RFC 6298 in outline),
   until a set number of tries. Data is taken in order only. A reset counts
   only at the next expected byte, and a SYN on an open connection gets an
   ACK (RFC 5961). 39 host tests.
2. **`net::Host` hands TCP segments up** unread, as it hands up UDP
   datagrams; `tcp` checks them.
3. **The virtio-net proof opens a connection** to the gateway's port 47012,
   which QEMU forwards to the validator's TCP echo server. Its local port
   and initial sequence number are drawn from the kernel's generator. It
   sends 3000 bytes, reads the same 3000 back, closes, and takes the
   server's close, in both the polled and the MSI-X flavors. The validator
   checks the capture itself: every segment's checksum, the guest's SYN
   with its MSS option at the sequence number the kernel named, the data in
   order, both FINs, and that the echo server got the 3000 bytes on one
   connection.

## Consequences

- Not yet: listening, simultaneous open, out-of-order reassembly, window
  scaling, SACK, timestamps and congestion control. TIME-WAIT is entered
  but the proof does not wait it out. Sockets for programs are later work.
- Emulator evidence: QEMU's user-mode network, not physical hardware.
