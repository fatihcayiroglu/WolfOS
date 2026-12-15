# ADR-0167: Prove a DMA table maps exactly the claimed set

Status: Proposed (draft PR, stacked on ADR-0166)

## Context

The DMA validator (`driver_security/dma_validator.rs`) mints the
mappings gate of a `DmaProofBundle` only after each claimed mapping's
walk ends at exactly the leaf `map_page` writes (ADR-0135). That proves
claimed ⊆ installed. It could not prove that nothing else was installed:
`DmaPageTables` had no way to enumerate its leaves, so an unclaimed leaf,
for example one left behind by an earlier owner or written by a buggy
caller, still let the validator mint a bundle whose mapping count named
less access than the device actually had. The module recorded this as a
caller-level contract ("an omitted rogue leaf is otherwise undetectable
by this validator").

## Decision

1. `DmaPageTables::installed_exactly(device, claimed)` walks every entry
   reachable from the root, depth first, four levels. Each non-zero
   entry must be:
   - at levels 0 to 2, the canonical directory entry for this format
     and depth to a page of this table set that no other entry has
     reached (a reach bit per page; the root counts as reached), or
   - at level 3, exactly the leaf `map_page` writes for the claim at
     that IOVA (frame, permissions and format bits; nothing else).
   Every claim must be valid for this device and format, and the number
   of matched leaves must equal the number of claims, which also refuses
   two claims for one IOVA. Unreached pages of the set are not walked:
   the hardware cannot reach them through this root.
2. `mappings_audited` in the validator calls it after the per-claim
   checks, so both `validate_vtd` and `validate_amdvi` refuse when the
   table holds anything the claims do not name.
3. `DmaPageTables` refuses more than `MAX_DMA_TABLE_PAGES` (4096) pages
   at construction (`TableFull`), so the reach bitmap fits on the stack
   (512 bytes) and the walk is bounded by 4096 × 512 entries.

No encoding is new: the walk uses the existing `directory`,
`leaf_flags` and `leaf_value` encodings (VT-d second level; AMD-Vi
mode 4, AMD 48882 §2.2.3, as before).

## Evidence

- Host tests: 289 pass (3 new, plus new cases in both validator tests).
  Both formats: the claimed set passes in any order; each claim left out,
  a claim not installed, another frame or permission at a claimed IOVA,
  a duplicate claim, an unaligned claim, a claim without permissions and
  another device (with and without claims) refuse. Tampering refuses: an
  unclaimed copy of a leaf, an extra leaf bit, a non-present non-zero
  entry (claimed IOVA or not), a subtree reached twice from the root or
  from a middle table, a directory back to the root, a directory to an
  unused page of the set or to a page outside it, and two non-canonical
  directory entries. Cleared leaves may leave their directories behind.
  The validators refuse with an unclaimed leaf, accept when it is
  claimed, and accept again once it is removed. 4097 pages refuse;
  4096 construct.
- Mutations: 13 of 14 caught. The survivor sets the root's reach bit to
  0; a directory back to the root then refuses one level later, when the
  root is reached a second time.
- Kernel builds: 357 / 288 / 290 / 288 / 326 warnings, unchanged.
  `make test` passes.
- No QEMU change: the validator still has no production caller.

## Limits

- The audit proves the table structure handed in. That those pages are
  the frames the IOMMU actually walks (published root, pinned, not
  aliased) is still the live-table precondition in `dma_validator.rs`.
- Production DMA stays denied: AMD-Vi has no interrupt-remapping
  producer, and nothing calls the validator outside host tests.
- Host tests only; no emulator or physical-hardware evidence.
