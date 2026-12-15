# ADR-0169: Identify every audited table page with its physical frame

Status: Proposed (draft PR, stacked on ADR-0168)

## Context

The DMA validator audits table encodings through page objects in
memory the kernel can read, but each table type took its page object
and its claimed physical address independently. ADR-0168 bound the
root's claimed address to the one the IOMMU was given. Nothing showed
that a page object was the frame its address names: a caller could
audit one page while the IOMMU walked another, at every level.
`dma_validator.rs` left this to the caller as the live-table
precondition.

The kernel already maps all RAM through the bootloader's direct map
(HHDM), and the physical frame allocator (PMM) knows which frames it
has handed out. Every IOMMU table page in the kernel comes from the
PMM and is used through that map.

## Decision

1. `iommu_backend::TableFrameOracle::backs(virtual_address, physical)`
   is the authority on which frame backs a page object.
2. `VtdRootTable`, `VtdContextTable`, `AmdViDeviceTable` (every page)
   and `DmaPageTables` (every page, used or not) gain
   `frames_identified(oracle)`: true only when the oracle backs each
   page object with the physical address the table claims for it.
3. `validate_vtd` and `validate_amdvi` take the oracle and refuse
   unless every page they audit is identified: root, context and all
   second-level pages for VT-d; the device table and all I/O page-table
   pages for AMD-Vi.
4. The kernel's oracle is `pmm::KernelFrames`. It backs a page object
   only when the object sits at exactly the HHDM offset the PMM was
   initialised with plus the physical address, and that frame is
   managed, not allocator metadata, and currently allocated. The PMM
   now records its HHDM offset.
5. The VT-d QEMU smoke identifies its root, context and four
   second-level pages against the PMM before it publishes anything,
   then checks that the root page presented as the context's frame and
   a frame just given back to the PMM are both refused. It prints
   `WOLFOS_QEMU_IOMMU_FRAMES_IDENTIFIED`, and the checker requires that
   line once, with exact fields, before any hardware line, naming the
   root and context the smoke then programs.

No register is read or written; no encoding is new.

## Evidence

- Host tests: 291 pass (2 new, plus new cases in both validator
  tests). The tables are identified only with their own held frames;
  an unheld frame, another direct-map offset (including one that
  overflows), a table claiming its neighbour's frame and two pages with
  swapped addresses all refuse. The validators refuse when the root,
  the context, the device table or any page-table page is missing from
  the frame map, and when root and context are swapped.
- Mutations: 13 of 13 caught (the identity check itself, each table's
  method including partial page walks, and each validator check).
- `make test` passes, including 26 checker tests (1 new: missing,
  duplicated, late, wrong root or context, and every changed field
  refuse).
- Kernel builds: 357 / 288 / 290 / 288 / 326 warnings, unchanged.
- QEMU: the new smoke line is checked in CI only (no local QEMU here).
  That is emulator evidence, not physical hardware.

## Limits

- The PMM's check (`KernelFrames`) runs only in the kernel, so its
  evidence is the QEMU smoke, not host tests.
- Identified is not pinned: the PMM holds the frame now, and nothing
  stops its owner from freeing it while the table is live. Ownership
  of table frames for their lifetime is the next step.
- The oracle is a trait: any code in the kernel crate could implement
  a false one. The only implementation outside host tests is the PMM.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer, and nothing calls the validator outside host tests.
