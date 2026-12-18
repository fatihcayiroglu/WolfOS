# ADR-0219: deterministic QEMU DNS exchange
Status: proposed; exact-head CI required.

Extend both polling and MSI-X virtio-net proof flavors after their 24 UDP
echo replies with one DNS A/IN query for wolfos.test. The loopback test
listener already used by the smoke recognizes the exact query and responds
with a fixed RFC 1035 answer (192.0.2.42, TTL 60). A smoke-only constructor
uses its unprivileged port 47011; the normal constructor still uses 53.
No external network resolver, privileged socket, or production binding.
The fixed transaction ID and port are fixture values, not production entropy.
The guest validates the answer through dns_udp::Exchange; the independent
capture checker requires the exact query/reply, endpoints, UDP checksums,
one serial marker and updated counts while retaining all prior checks.
Two new checker tests include negative cases. Host/QEMU execution not
available locally; CI must establish whether the change works.
