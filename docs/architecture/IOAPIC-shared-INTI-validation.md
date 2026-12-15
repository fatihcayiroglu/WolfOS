# Shared MADT INTI flag validation

Follow-up to #550; exact-head CI pending.

The integrated candidate retained two independent decoders. The
remapping path rejected reserved bits 15:4; the topology path masked
those bits away and could report a malformed override as valid.
Use one pure decoder in both paths. Preserve bus-conforming polarity
and trigger for topology diagnostics and resolve them to active high
and edge only in the ISA remapping wrapper. Keep existing topology
error variants: reserved high bits are InvalidEntry, and reserved
field encodings retain their dedicated errors.

Both wrapper tests enumerate all 65,536 possible u16 values with
independent expectations. A malformed MADT override test verifies
that reserved high bits record a declaration error and add no
override while retaining the declared I/O APIC for diagnostics.
No MMIO writes, production interrupt authorization, DMA enablement
or CI gate changes. No local Rust/QEMU toolchain; full CI required.
