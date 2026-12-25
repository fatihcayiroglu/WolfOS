# ADR-0398: USB hubs in the xHCI driver

## Context

The xHCI driver enumerated only devices on root hub ports. A keyboard or a
disk behind a hub, the usual case on real machines and docks, was not
found.

## Decision

1. **Hub class driver** (`configure_hub`, USB 2.0 11.24, xHCI 4.3.5 and
   6.2.2). A device whose first interface is class 9 is a hub: its hub
   descriptor is read; Configure Endpoint adds its status-change interrupt
   IN endpoint with the slot context marked as a hub with its port count;
   SET_CONFIGURATION follows; every port is powered and, after the power-on
   time, the status-change endpoint's report names the ports that changed.
   Each connected port is reset (SET_FEATURE PORT_RESET, polled until
   C_PORT_RESET with reset clear), its change bits cleared, and it must be
   enabled. Its speed comes from the port status.
2. **Routing.** A device behind a hub is addressed through the hub's root
   port with its route string (xHCI 8.9, `child_route`), set in every input
   context it gets (`route_context`): Address Device and Configure
   Endpoint for HID and storage alike. It is enumerated by the same code as
   a device on a root port, after the hub.
3. **Limits.** A full- or low-speed device behind a high-speed hub needs the
   hub's transaction translator in its slot context; that is refused
   (`transaction_translator_unsupported`) until it is written. Hubs behind
   hubs follow the same route rules but are untested. Endpoint 0's ring is
   now its whole page (256 entries) so a hub's requests fit.
4. **QEMU proof** (`xhci-hub-smoke`, the xhci-smoke kernel). QEMU's usb-hub
   (eight ports, full speed) on the first USB 2 root port, the USB keyboard
   on its first port, the tablet on a root port. The hub is configured, its
   status-change report names port 1, the port is reset and enabled at full
   speed, and the keyboard, reached by route 0x1, passes the whole keyboard
   proof: a key from QEMU's monitor and a typed line read back as "help" by
   interrupt. The tablet still works.

## Not covered

High-speed hubs and their transaction translators, USB 3 hubs, hub
hotplug through the status-change endpoint after start-up, and real hubs.
