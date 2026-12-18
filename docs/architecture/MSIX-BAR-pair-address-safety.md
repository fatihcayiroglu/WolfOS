# MSI-X BAR pair and address arithmetic safety

Follow-up to the verified #551 integration chain. CI pending.

The two MSI-X BAR decoders previously treated any indicated dword as
a BAR low word. The high word of an assigned 64-bit memory BAR can
look like a separate assigned memory BAR; using it could produce a
window at the wrong physical address. Both decoders now share a
BAR-start walk from BAR0 and skip the high slot of each 64-bit pair.
No BAR configuration is written. Existing 32-bit-only and any-BAR
policies remain distinct. The shared window calculation checks both
the start and the final byte for u64 overflow before page calculation.

Regression tests cover every legal pair position, both window types,
both decoder policies, a high word resembling a 64-bit BAR followed
by a genuine BAR, an overflowing start and an overflowing final byte.
Valid existing controls remain. A last-byte address of u64::MAX is
arithmetically representable, but this is not physical address-width,
BAR aperture ownership or mapping authorization. Those independent
checks are still required before MMIO.

No production driver or DMA authorization changes. The verified #549
candidate is unchanged. Local Rust/QEMU execution unavailable;
exact-head full CI and human review are required.
