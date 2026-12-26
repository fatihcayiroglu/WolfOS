# ADR-0406: Bounded DisplayID Type I EDID decoding

Close ADR-0404's live high-resolution EDID refusal. An EDID may contain
one CTA-861 revision-3 and one DisplayID 1.3 standalone extension, in
either order. Check complete EDID blocks, both outer and DisplayID
section checksums, exact section/data-block lengths, zero padding,
revision, timing flags, sync/blanking bounds and duplicate extension
types. Do not accept unknown data-block families, continuation sections,
interlaced/stereo DisplayID timings or reserved flags. Base-only EDID
still requires a detailed timing; only a fully parsed DisplayID supplies
one when the base clock/dimensions cannot represent it. Existing
independent GPU timing-evidence intersection remains mandatory.

Type I uses encoded-minus-one values: 24-bit 10 kHz pixel clock, and
16-bit active and blanking intervals; the sync offset's polarity bit is
not part of its width. See the upstream Type I decoding in
https://github.com/torvalds/linux/blob/v6.12/drivers/gpu/drm/drm_edid.c
and QEMU's generated large-screen EDID in
https://github.com/qemu/qemu/blob/v10.0.0/hw/display/edid-generate.c.
These are interoperability references, not imported implementations.

Local QEMU 10.0.13 evidence: five exact screendumps across both scanouts
each, including a live resize and restore, at 3840x2160, 5120x2880 and
7680x4320. 4K released 8,100 and 8K released 32,400 large-mode backing
pages only after a verified reset; the PMM audit balanced. Preserve the
old 1600x900 and QHD acceptance invocations, adding 4K and 8K to the
same future gate. 5K remains an optional probe. The virtual EDID's
reported refresh is not a physical timing or GPU bandwidth measurement.
No production DMA or physical GPU enablement.
