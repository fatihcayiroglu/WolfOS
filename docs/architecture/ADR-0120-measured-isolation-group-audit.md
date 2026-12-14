# ADR-0120: Measured isolation-group audit replaces caller-supplied group counts

Status: Accepted (host-tested; no production caller)
Date: 2026-12-14
Builds on: ADR-0118 (validators consume sealed unit evidence), ADR-0119 (VT-d root-table ownership token)

## Context

After ADR-0118 the validators still minted `GroupIsolationProof` from
two caller-supplied numbers, `GateCounts.group_isolated` and
`group_checked`. Passing `1, 1` fabricated the isolation-group gate.
The ACPI resolvers `dmar_isolation_group` and `ivrs_isolation_group`
already enumerate the firmware's claim and say whether it is
complete, but they describe what firmware asserts, not what the PCI
hierarchy looks like or whether other group members can master the
bus.

## Decision

1. `GateCounts` loses `group_isolated` / `group_checked`. Both
   validators take a `FirmwareIsolationGroup` and a read-only
   `PciConfigRead`, and run `audit_group` themselves at validation
   time. `GroupIsolationProof` is minted only from the audit's
   member count; any refusal is `IsolationUnavailable`.
2. `FirmwareIsolationGroup` can only be built from the resolvers'
   output (`from_dmar`, `from_ivrs`). It is complete only for a DMAR
   endpoint claim or IVRS specific claim that the resolver marked
   complete, with valid device/function numbers. Include-all and
   type-0x01 claims are never complete, whatever their flag says.
3. The audit refuses unless:
   - the claim is complete, from the validator's backend, in the
     target's segment, has no duplicate members, and names the
     target (the domain lease owner);
   - the claiming unit (segment and register base) is covered by the
     sealed `OsEnabledUnits` token of that backend, and the token is
     still current. `OsEnabledUnits` now records each covered unit's
     register base so this binding is exact;
   - no PCI-to-PCI or CardBus bridge anywhere in the segment forwards
     a bus that holds a member. Conventional bridges alias requester
     IDs and PCIe switches without ACS route peer-to-peer traffic
     around the IOMMU. ACS path proof is not implemented, so every
     member behind any bridge refuses;
   - every member is present and has a type-0 header;
   - on a multi-function device every present sibling function is a
     member, and no non-zero function is listed on a single-function
     device;
   - every member other than the target reads the same command word
     twice with Bus Master Enable clear.
4. The audit only reads configuration space. `PciConfigRead` has no
   write method and the host fake counts zero writes.

## Limits (still blocking production DMA)

- The bus-master check is a point-in-time readback. Production wiring
  must also keep every other member quiesced, owned by the resource
  ledger, for the life of the bundle. That ledger rule does not exist.
- No production `PciConfigRead` implementation exists yet (legacy
  port I/O reaches segment 0 only; ECAM/MCFG is needed for others).
- Devices behind PCIe switches are refused until ACS is audited along
  the path.
- Interrupt-remapping counts remain caller-supplied (VT-d IR spec
  blocker, see WOLFOS-HANDOFF.md).
- No production caller of `validate_*` exists; DMA stays denied
  (`DmaIsolationEvidence::denies_all()` at `admit_discovered`).

QEMU's DMAR uses an include-all unit and its IVRS uses type-0x01
entries, so no QEMU machine produces a complete group today. QEMU
acceptance for this change is therefore the unchanged P0 smoke suite;
the discriminating evidence is the host tests.

## Verification

- Host suite: 143/143 (base 135), 30 repeats with 0 failures.
- 8 new `group_audit` tests cover: complete group mints; include-all,
  incomplete, invalid slot, duplicate and flagged-but-weaker claims;
  wrong backend, segment, unit base, stale or wrong-family token;
  members behind PCI and CardBus bridges, bridges on non-zero
  functions and exact window bounds; absent, bridge, CardBus and
  other non-endpoint members; missing multi-function siblings and
  inconsistent layouts; mastering, flipping and unstable peers.
- Validator tests now refuse a mastering sibling, an unrelated unit,
  the other backend's claim and a claim missing the owner's sibling,
  while the same tables still mint with the clean group.
- Mutation check: 26 mutants of the audit, constructors and the
  validator hook; 25 killed. The survivor is equivalent: removing the
  `complete` guard changes nothing because the constructors zero the
  member count of every incomplete group (the guard stays as defence
  in depth).
- Kernel builds (default, qemu-amdvi-smoke, qemu-iommu-smoke):
  0 errors, warnings unchanged (366/298/296). `make test` exits 0.
