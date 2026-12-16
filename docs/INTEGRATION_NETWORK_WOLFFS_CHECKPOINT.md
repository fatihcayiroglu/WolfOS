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
