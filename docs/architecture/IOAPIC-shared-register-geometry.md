# Shared I/O APIC register geometry — #549 follow-up

Status: proposed; exact-head CI pending.

The integrated candidate contains two independent I/O APIC implementations.
`ioapic_layout` already rejects reported tables larger than 120 entries,
because IOREGSEL addresses 8-bit indices and redirection entries use two
registers starting at index 0x10. `ioapic_rte_registers` instead accepted
up to 256 entries, including selector 0x20f, which cannot be represented
by an 8-bit selector. Its callers are the QEMU-only read/write helpers
used by the VT-d and AMD-Vi I/O APIC remapping stages.

Share the existing verified register geometry and raw version-field
decoder between the two modules, preserving their public interfaces.
Reject every reported table above the addressable limit before calculating
any selector. The raw version decoder still reports all 256 possible
counts for diagnostics; it is not a validation function. The limit on
IRTE indices is independent and unchanged.

Tests: preserve all existing valid controls, replace the invalid
255/256 expectation with the correct 119/120 boundary and rejection
cases, and exhaustively check reported counts and pin indices 0..=256
plus extreme u32 values. The existing driver-security and I/O APIC
host test paths remain intact. No MMIO writes, feature gates or
production authorization behavior are added by this change.

Local Rust/QEMU execution unavailable; no pass claimed until CI reports
on the exact new commit. The integration candidate #549 remains frozen.
