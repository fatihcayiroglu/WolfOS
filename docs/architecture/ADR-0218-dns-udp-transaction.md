# DNS UDP transaction binding

Status: Proposed; stacked on #577.

A wire-format DNS parser alone does not bind the response to a network
transaction. dns_udp::Exchange writes a bounded IPv4/UDP request to the
selected server and accepts a response only while pending, with matching
source/destination IPv4 addresses and ports, a nonzero valid UDP checksum,
and an exact UDP/IP payload length. The existing DNS parser checks the ID
and question. Successful completion consumes the exchange. Refusals leave
it pending. Retransmission remains explicit; the caller supplies a fresh
unpredictable ID and source port, routes the packet and expires the exchange.

This deliberately refuses zero UDP checksums and non-host endpoints. It
is not DNS authentication and does not provide a resolver service, socket
multiplexing, timers, CNAME, caching, TCP fallback, or a QEMU DNS proof.
Six new host tests are wired into make test. Local execution unavailable;
exact-head CI and human review required. No production DMA changes.
