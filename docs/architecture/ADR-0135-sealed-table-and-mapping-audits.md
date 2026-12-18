# ADR-0135: Seal the tables and mappings gates behind audit tokens

## Status

Accepted. This tightens the code that mints DMA evidence and adds no
new runtime path. Production DMA stays denied.

## Context

ADR-0134 left two gates, tables and mappings, minted from counts
(`from_audited(u32)`). The counts were measured in `dma_validator`.
However, any code in the `driver_security` subtree could call the
constructor with any number.

## Decision

- `dma_validator` defines `TableAudit` and `MappingAudit`. Their fields
  are private, so only that module can build them, and it does so only
  after the readbacks have passed. Table audits are built after
  `contains_context_table` / `contains_second_level` (VT-d, two
  structures) or `contains_translation` (AMD-Vi, one structure).
  Mapping audits are built by `mappings_audited` after every claimed
  IOVA audits to its exact leaf, with duplicate IOVAs refused.
- `TablesValidated::from_audit` and `MappingsValidated::from_audit` are
  the only kernel constructors. The count constructors remain
  host-test only, and so does a `test_fixture` on each audit type.

## Consequences

- In a kernel build, none of the five gates can be minted from a bare
  count. Units and interrupt remapping come from runtime tokens, the
  group from `audit_group`, and tables and mappings from the
  validator's audits.
- What these audits prove is unchanged. They show that the claimed
  encodings are present in the tables handed in. They do not show that
  those tables are the ones published to the IOMMU registers. They do
  not show that no extra mapping exists. The "Live-table precondition"
  and "Completeness contract" sections in `dma_validator` still apply.
