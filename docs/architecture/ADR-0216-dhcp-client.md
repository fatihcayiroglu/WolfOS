# ADR-0216: DHCP client for one IPv4 lease

Status: Proposed (draft PR; host tests and a QEMU proof flavor only; no
physical hardware evidence)

## Context

ADR-0214's virtio-net proof gave the guest 10.0.2.15 as a constant taken
from libslirp's defaults. A general-purpose system has to ask the network
for its address. DHCP is how almost every IPv4 network hands one out, and
QEMU's user networking runs a small DHCP server
(`refs/libslirp-v4.7.0/bootp.c`).

## Decision

`kernel/src/dhcp.rs` is a host-tested client for one lease on one
Ethernet interface, written like `net.rs`: caller-owned buffers, no
hardware access, no allocation.

- It sends a broadcast DHCPDISCOVER from 0.0.0.0:68 to
  255.255.255.255:67, takes the first offer it can use, broadcasts
  DHCPREQUEST naming the offered address (option 50) and the offering
  server (option 54), and is bound when that server answers DHCPACK for
  the same address with a lease time. DHCPNAK from that server ends the
  attempt; `discover` starts again.
- Messages follow the layout in `refs/libslirp-v4.7.0/bootp.h` and the
  Linux v6.12 client (`refs/linux-v6.12/net-ipv4-ipconfig.c`): the
  236-byte fixed part, the magic cookie, options. Requests are padded to
  300 bytes. No code is copied.
- A reply is refused, not guessed at, when it is shorter than the fixed
  part and cookie, lacks the cookie, has options that run past the end or
  never reach the end option, repeats an option the client reads, gives
  one the wrong length, or uses option overload (52). Replies for another
  transaction id or hardware address are ignored, and so is any reply not
  sent by the server's own address from port 67 to port 68, or not sent to
  the broadcast address or the offered address.

The virtio-net proof (both the polling and the MSI-X flavor) now starts
with no address. Its host answers nothing until the lease is bound, and
the proof refuses a lease that is not QEMU's (10.0.2.15 from 10.0.2.2,
router 10.0.2.2). It prints

    WOLFOS_VIRTIO_NET_DHCP xid=0x574f3456 address=10.0.2.15 server=10.0.2.2 netmask=255.255.255.0 router=10.0.2.2 dns=10.0.2.3 lease=86400 sent=2

before its OK line. The validator checks that line against libslirp's
defaults and checks QEMU's packet capture: the guest's first two frames
are its broadcast DISCOVER and REQUEST (with options 50 and 54), and one
OFFER then one ACK for 10.0.2.15 from 10.0.2.2 reach the guest.

## What this does not show

- No renewal, rebinding or lease expiry: the proof ends long before the
  24-hour lease would need renewing.
- No retransmission timing in the proof (libslirp answers at once). The
  client can resend the message it waits on; choosing when is left to a
  timer-driven caller.
- No address-conflict check (ARP probe) before using the address.
- No relay agents, option overload, BOOTP-only servers or several
  interfaces.
- QEMU's user-network DHCP server only. Nothing here is evidence about
  any other DHCP server or about physical network hardware.

## Alternatives

- Keep the constant address: works only on networks built to match it.
- Fall back to the constant when no lease comes: hides a broken exchange
  behind a passing proof, so the proof fails instead.
