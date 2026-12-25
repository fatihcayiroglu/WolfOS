# ADR-0392: The network link goes down and comes back

## Context

The virtio-net proof (ADR-0386 and before it) leases an address by DHCP,
renews and rebinds it, and runs ARP, ICMP, UDP, TCP and DNS. It never saw
the link go away. A cable pulled and plugged back, a Wi-Fi network lost and
found, or a laptop docked elsewhere all look like this to a driver, and the
network behind the link may be another one afterwards.

## Decision

1. **The driver reads the link state.** The link flavor
   (`virtio-net-link-smoke`) requires `VIRTIO_NET_F_STATUS` and reads
   `status` (`VIRTIO_NET_S_LINK_UP`) from the device configuration until
   the configuration generation holds still (VirtIO 1.2 5.1.4).
2. **The DHCP client confirms a lease after the link returns.**
   `dhcp::Client::link_restored` sends an INIT-REBOOT DHCPREQUEST
   (RFC 2131 3.2, 4.3.2): broadcast from 0.0.0.0, `ciaddr` empty, the held
   address in option 50 and no server identifier. An acknowledgement for
   that address binds the lease again from then; a refusal gives the
   address up; unanswered, it is sent again with the usual backoff, and the
   address stays the client's only until the lease ends. Two host tests.
3. **`make virtio-net-link-smoke`** runs the whole virtio-net proof, then
   sets the NIC's link down through QMP when the kernel asks. The kernel
   must see the link go down; its three pings must not reach the wire
   (QEMU's packet capture shows none). When the link is up again, the
   kernel confirms the lease before it trusts it and has one more ping
   answered after the acknowledgement. The host checks all of it in the
   capture.

The other virtio-net flavors negotiate and do exactly what they did.

## Not done, and why

- **The normal boot runs no network driver**, as production DMA stays off
  (ADR-0391); the desktop is offline.
- **TCP across a link loss** is not exercised; a connection's own
  retransmission timers already carry it over a short outage.
- **Wi-Fi** needs a driver for real wireless hardware; none exists here.
- **Emulator only.**
