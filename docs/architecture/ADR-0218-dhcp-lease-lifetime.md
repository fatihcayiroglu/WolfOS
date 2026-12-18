# ADR-0218: DHCP retransmission, renewal and rebinding

Status: Proposed (draft PR; host tests and a QEMU proof flavor only; no
physical hardware evidence)

## Context

ADR-0216's client leases an address once. It never sends again on its
own: a lost DISCOVER or REQUEST stalls it, and a lease that runs out is
still used. A general-purpose system stays up for longer than one lease,
so the client has to resend what goes unanswered and keep its lease alive.

## Decision

`kernel/src/dhcp.rs` keeps its shape (caller-owned buffers, no hardware
access, no allocation) and gains a clock the caller drives.

- `Client::poll(now, random, out)` takes the time in seconds and a value
  the caller cannot predict, and writes whatever is due. `discover` and
  `handle` take the time too, so an exchange or a lease starts when it
  really did even if the caller never polled first. The clock never goes
  back: an earlier time is taken as no time passing, and sums saturate
  rather than wrap. `Client::deadline()` says when `poll` next has
  something to do.
- Waits follow FreeBSD 14.1's dhclient (`refs/freebsd-14.1/`,
  `sbin-dhclient-dhclient.c` and the defaults in `sbin-dhclient-clparse.c`):
  each exchange's first wait is exactly 3 seconds (dhclient already adds
  a random 0 to 5 to that first one; WolfOS does not, so `discover` and
  `handle` need no random value); every later wait adds a random
  amount up to twice the last one; a wait past 15 seconds is drawn again
  from 7 to 21. A REQUEST for an offer that goes unanswered for more than
  10 seconds starts over with DISCOVER.
- The lease records T1 and T2 from options 58 and 59, bounded as
  dhclient bounds them: the lease is at least 60 seconds, T1 at most half
  of it, T2 at most `T1 / 4 * 7`. A time the server does not name is
  that bound. Nothing happens before T1 even when a server names an
  earlier T2; the request sent at T1 is then broadcast, as dhclient's is.
- At T1 the client renews: a DHCPREQUEST sent by unicast to the granting
  server's IP and Ethernet addresses (the latter taken from its
  acknowledgement), from the leased address, which it names in `ciaddr`
  and not in options 50 or 54. Only that server's acknowledgement for the
  same address extends the lease; its NAK refuses it.
- After T2 the client rebinds: the same request broadcast, from the
  leased address. Any server's acknowledgement for the same address
  extends the lease, and that server is the one asked next time. Any
  server's NAK refuses it.
- While renewing or rebinding no wait runs more than one second past the
  lease's end. After the end, `poll` reports `Expired` and the client is idle: the address is
  no longer its own.
- No code is copied from the references. Where dhclient differs between
  its DISCOVER and REQUEST backoff (the REQUEST one draws its last wait
  modulo the grown wait, which has no upper bound), WolfOS uses the
  DISCOVER form for both.

The host tests drive the clock directly: resends and their growth, the
10-second limit on a REQUEST, T1 and T2 bounds, renewal by unicast,
rebinding by broadcast and the change of server it allows, expiry, NAKs
while renewing and rebinding, a late-starting clock, a clock near its
maximum, and the time options' parsing. All 55 hand-written mutants of the
new code are killed by them (the mutation script is kept with the
project's working notes, not in this repository).

The virtio-net proof (both flavors) now renews and rebinds its lease with
QEMU's DHCP server before its ARP step. It does not wait twelve hours: it
hands the client T1 (43200 with QEMU's 24-hour lease), and then the
renewed lease's T2 plus one second (118801). The DHCP line becomes

    WOLFOS_VIRTIO_NET_DHCP xid=... address=10.0.2.15 server=10.0.2.2 netmask=255.255.255.0 router=10.0.2.2 dns=10.0.2.3 lease=86400 t1=43200 t2=75600 renewed_at=43200 rebound_at=118801 extended=2 sent=4

and the validator requires, from QEMU's packet capture, the guest's four
DHCP messages addressed as above (the renewal to the gateway's MAC and
10.0.2.2, the rebinding to broadcast, both from 10.0.2.15 with `ciaddr`
set and no options 50 or 54) and QEMU's OFFER followed by three ACKs,
each answer before the guest's next DHCP message.

## What this does not show

- No resend is exercised in QEMU: QEMU answers every message, and the
  proof's clock does not move while it waits. Resends, the 10-second
  limit, NAKs and expiry are host-tested only.
- The clock is the caller's. No kernel timer drives `poll` yet; a network
  service that does is later work.
- `random` comes from the caller; the proof passes 0. The transaction id
  is still fixed per interface.
- No ARP probe of an offered address, no DHCPDECLINE or DHCPRELEASE, no
  INIT-REBOOT with a remembered lease, no relay agents, and nothing about
  physical network hardware.

## Alternatives

- Real waiting in the proof: QEMU's lease is a day long, so the proof
  could not reach T1 within CI's time limit, and a shorter lease is not
  configurable in QEMU's user-mode network.
- A timer callback inside the client: it would tie the host-tested code
  to a kernel timer before one exists; a caller-driven clock keeps it
  testable on the host.
