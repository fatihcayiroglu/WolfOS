# Integration checkpoint: WolfFS, networking, xHCI and shared mapping

Frozen baseline #549 remains unchanged. This draft integrates independently
green heads #574 (48e0a541f13f5622f59d99742dce07d18bec0082, CI 49816985967), #567 (22f317352ba37a2af2b17b3fb3c6aff69c3a49f4, CI 49801428806),
#563 (22ae94f5bb0ac35a71c67daa8eaa39b0e48c9231, CI 49786133737), #565 (4a3369f59e972ce04ecadb07aca0a1b816861de1, CI 49792559944)
and #572 (8b3d2cfa6b762f11b3fd54ea0bea38478f29746e, CI 49809056276).

Complete recursive trees compared against #562, or #571 for #572.
All nonoverlapping changes retain their original blob SHA.
Four overlapping files are explicitly composed: interrupts.rs retains
network MSI-X registrations with #565's CR2 import correction;
bsp_lapic_slot.rs preserves the network feature gate and delegates to
#572's mapper; paging.rs preserves #565's import correction and adds
#572's helper; xhci_smoke.rs retains #563's deferred requeue and
delegates mapping to #572's helper.

No intentionally removed tests, no production DMA enablement or
new keys. Exact-head combined CI and human review required.
Local Rust/QEMU execution unavailable. No physical hardware validation.
Fragmented-file writes still need a QEMU proof; TCP, DNS, DHCP renewal
remain open. Main and #549 unchanged.

## Follow-up integrating #594, #582 and #588

The notes above describe the earlier checkpoint. The combined QEMU network
proof now exercises lease renewal and rebinding, plus two DNS paths:

* The CNAME resolver remains in dns.rs. The independent direct A/IN codec
  from #582 lives in dns_wire.rs and is used by dns_udp.rs. The earlier
  DNS ADRs and the CNAME ADR use overlapping numbers, so refer to their
  filenames when distinguishing the two implementations.
* The loopback responder on port 47054 drops the first request, answers the
  retry, ignores both requests for a second transaction and sends a late
  reply to a cancelled third transaction. The host checks the ordered
  packet capture and the server transcript. Port 47053 still checks CNAME.
* The guest uses HPET milliseconds for DNS deadlines and to age learned ARP
  entries. Advance the neighbour clock before processing traffic or using
  cached results. Entries expire after 60 seconds without an ARP refresh.
  The smoke proof uses distinct ports derived from its random starting port.
  Its synthetic DHCP lease clock remains independent of HPET.

Run make test, make smoke, make virtio-net-smoke, make virtio-net-msix-smoke,
make ap-sched-smoke and make nvme-wolffs-smoke. These are VM and host
checks only. They do not establish physical NIC or SMP support.
