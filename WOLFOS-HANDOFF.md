# WolfOS engineering handoff

## EVREN checkpoint

| Evidence | Commit | P0 run |
| --- | --- | --- |
| DMA mapping policy and AMD-Vi command completion | `f753825` | [48539020878](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48539020878) |
| AMD-Vi verified frame reclamation | `fd1a906` | [48539770348](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48539770348) |
| Unique driver and signing-key selection | `a241357` | [48540076911](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48540076911) |
| Pending DMA revocation | `9acd981` | [48540782796](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48540782796) |
| Exact VT-d leaf removal and IOTLB completion | `60f301f` | [48544538173](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48544538173) |
| Signed package and loader ABI preflight | `c06434d` | [48544554624](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48544554624) |
| Live VirtIO-GPU monitor identification | `a0b1425` | [48545282117](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48545282117) |
| Authorized VT-d copy and verified cleanup | `4fb1864` | [48545891812](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48545891812) |
| Initial combined PR #373 | `9152050` | [48583083183](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48583083183) |
| Initial Intel stale-rejection PR #374 | `0bc3c16` | [48599564790](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48599564790) |
| Repaired integration PR #373 | `8e83f5bcf4d5551238fc6e66238cb64197485c77` | [Passed 48601690331](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48601690331) |
| Bound VT-d fault evidence PR #374 | `39f599315216bb39c4b4f5c34d8fe4a22875cca4` | [Passed 48601842475](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48601842475) |
| ACPI detection and DMA ownership PR #375 | `d5652b003d7b3d214c8c280e72b4cf990cff27cc` | [Passed 48603684399](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48603684399) |
| Address-space retirement and PMM PR #376 | `7dc337625f68009d63af439df38f7ba341351770` | [Passed 48602873677](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48602873677) |
| CPUID brand decoding PR #356 | `69e8f8aa35b716949780b5734a76a5924901a7fe` | [Passed 48617618086](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48617618086) |

The initial #373 head omitted #366. Merge `8e83f5b` restores its exact commit
and both the AMD-Vi frame reclamation and host acceptance check. The repaired
tree showed `released=4 pmm_restored=1` during the local AMD-Vi QEMU boot.

The VT-d parser verifies one complete fault line. Its raw record and decoded
address, requester, reason and access type must agree. The requester must match
the programmed PCI function. The host suite covers mismatches, duplicated
markers and unrelated diagnostic text.

The local combined snapshot `25f07574bb6bcc0f41033a19284da8039194cb3a`
contains the exact #356, #358 and #373–#376 heads and EDID name commit
`7b0949a2d9175777fba2f1db1bab07106f1c13ce`. The host suite passed with
59 driver-security tests, 158 EDID tests, 13 VT-d parser tests and six CPU
identity tests. Separate freestanding type checks and ELF builds passed.
Normal boot, read-only VirtIO-GPU discovery, both IOMMU smokes, live EDID
and four-vCPU address-space retirement passed in QEMU 8.2.2 and 10.0.13.
The AP-local timer gate also passed on both versions. The Ring3 timer
preemption fixture passed on QEMU 8.2.2 with two involuntary switches between
independent user CR3s and no leaks.
The emulated Intel Nehalem and AMD Opteron G3 reported their expected vendor
and brand. The live VirtIO-GPU run returned the EDID name `QEMU Monitor`.

The integration candidates contain the original base and head commits for
the eight divergent PR edges. The maintained draft branches and mandatory
human review gate remain in effect.

## Isolation and driver release follow-up from d710e5c

- A failed DMA invalidation now quarantines its domain and retains its range.
  Late completions are rejected, including while a fresh revocation is
  outstanding. The 62-test host suite and the existing QEMU Intel VT-d and
  AMD-Vi smokes passed at this milestone.
- A package that passes signature verification can now stage and authorize a
  release through an authenticated two-slot storage interface. The 66-test
  host suite covers interrupted staging, lost commit responses, replayed
  storage and conflicting manifests at the same release sequence. The
  storage fault tests use a host model. Production still requires a
  provisioned TPM or equivalent anchor provider, secure image staging,
  and a signed loader.
- AMD-Vi permission evidence now requires one decoded record with the
  matching segment/BDF, domain, address, access and permission flag. The
  host test rejects mismatched fields and a non-present page whose access
  and permission flags are architecturally unknown.
- The exact #355 head `7224da12fa00afa8656b44ad104f39769497e7a9`
  is an ancestor of this candidate. The merge retains the IRQ-state
  preservation and retirement assertions. The sparse 65-GiB guest managed
  17,032,942 frames, allocated and reclaimed a frame at `0x1000000000`,
  and passed the strengthened serial evidence check.

The combined source at `3d04b28d72fda62052bf590dad3c88d912f5fe86` passed
the host suite with 67 driver-security tests, 158 EDID tests, 13 VT-d parser
tests and seven high-memory parser tests. The freestanding kernel type check
and built ELF boots passed. Exact-head WolfOS P0 passed all applicable steps.
[P0 run 48621757291](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48621757291)

QEMU 8.2.2 and 10.0.13 passed normal boot,
the 65-GiB PMM gate, Intel VT-d, AMD-Vi, live VirtIO-GPU EDID, four-vCPU
retirement and AP-local timer checks. Local QEMU 8.2.2 required tmpfs for
its sparse RAM backing file after the default container backing produced
a pre-boot bus error. Ring3 timer preemption passed on QEMU 8.2.2.

## Scope and next acceptance

- ACPI selection waits for the complete firmware directory. An empty or missing
  family leaves the backend unavailable. Competing families leave it ambiguous.
- The AMD-Vi legacy fault decoder is host-tested. Event-log collection and
  post-revocation runtime evidence are pending for AMD-Vi. Intel and AMD physical
  hardware acceptance and production DMA remain pending.
- DMA lease and completion evidence is scoped to a boot-unique ledger instance.
  Host regression checks reject evidence from a prior instance if the numeric
  hardware domain ID is reused.
- Production driver binding still requires persistent release-sequence
  authorization backed by an authenticated monotonic platform provider. Signed
  package preflight is already in place.
- QEMU 10.0.13 TCG applies its fault classification when pushing the flags for
  external interrupts. The Ring3 guard rejects the resulting resume flag. The
  six affected fixtures pass on CI QEMU 8.2.2. Kernel flag checks remain intact.
  QEMU's upstream master snapshot still contains the unguarded classifier
  call in the protected and long-mode interrupt paths. [Upstream source](https://github.com/qemu/qemu/blob/7223ad1c9ba358d5ead37c5b536061dfe2b3257c/target/i386/tcg/seg_helper.c)
- Windows `curve25519-dalek` compiler crash triage still needs the original
  compiler version and crash report. Linux used rustc `4d56d8a17` with LLVM
  `23.1.7`. The freestanding AMD64 target emitted the compiler's future
  incompatibility lint for target features in the Dalek SIMD backend and still
  built the ELF. [Rust tracking issue](https://github.com/rust-lang/rust/issues/117938)
- Integration preparation preserves the original branch history. Exact-head
  checks and human review remain prerequisites for integration.

## FCC exact-PCI selection, multi-scanout, typed authorization (PRs #390/#391 + stacked)

- Draft PR #390 (`feat/fcc-exact-pci-driver-selection`, base
  `integration/evren-convergence` @ `357ffaf`): captures the complete PCI
  identity tuple and adds fail-closed `select_driver` /
  `authorize_selected_driver` + `DisplayIdentitySlots`; ADR-0114. P0 CI
  passed on `e4ee09e`, run 48842999067.
- Draft PR #391 (`feat/fcc-virtio-multi-scanout-contract`, stacked on
  #390): all-sixteen-scanout `validate_all`/`validate_index_fenced_all`
  for the VirtIO-GPU display-info contract (host-tested; live path still
  scanout 0 pending QEMU proof). P0 passed on `915c857`, run 48851634523.
- Branch `feat/fcc-typed-driver-authorization` (based on `e4ee09e`):
  replaces #390's boolean authorization parameters with typed evidence
  bound to package/device/BDF/domain/release — `DeviceBinding` over a
  `DiscoveredDevice` discovery record, `ReleaseAuthorization` with
  anchor-generation freshness, ledger-instance-stamped leases, full
  registry-manifest equality, `DmaProofBundle` domain backed by a live
  `DmaDomain` lease. `iommu_detect::detect` returns counters;
  `from_detection_facts` yields denying evidence + first missing gate
  from real detection state (firmware-enabled never counts). PCI header
  type (`pci_header_type`, host-tested) gates subsystem 0x2C reads;
  non-type-0 functions count as skipped. ADR-0115 (0114 on #390 branch).
  Host: 92/92 driver-security tests. ECC rust+security reviews: no
  Critical/High on final tree; the proof-bundle producer seam is
  caller-counted until the hardware validator stage exists — do not
  wire a loader to bundles from any other source. Human review gates all.
  Follow-up (2026-12-12): construction sealed — `DmaProofBundle` now
  lives in the private `dma_proof` submodule with `pub(super)` gate
  tokens; domain/segment/ledger-instance/lease-generation are derived
  from a live ledger claim at collect time and re-verified live at
  authorization (stale bundles die on domain re-claim). ECC rust +
  security re-reviews on the sealing diff: no Critical/High (one HIGH
  claim on `from_validated_runtime` triaged as not a bypass —
  `AuthorizationEvidence` fields are private with no constructor).
  Follow-up (2026-12-13, stacked on #394): exact-encoding audit
  readbacks in `iommu_backend` — `contains_second_level` (VT-d
  context), `contains_translation` (AMD-Vi DTE, promoted from
  cfg(test) with alignment/domain guards after a host test caught
  unaligned-root aliasing through the DTE_VALID bit),
  `contains_mapping` (both DMA table formats) — wired into both
  QEMU IOMMU smokes before hardware use. Host: 94/94 driver-security
  bin tests; both smoke feature builds check clean; live QEMU
  evidence pending slice-PR CI. Still deferred: OS unit/int-remap
  enablement readbacks, group isolation audit, in-subtree validator.
  Follow-up (2026-12-13, stacked on audit slice): in-subtree
  validator `driver_security::dma_validator` —
  `validate_vtd`/`validate_amdvi` audit root→context binding,
  context/DTE entry and every claimed mapping over live table
  structures and mint sealed tokens from the readbacks (tables
  2/2 VT-d, 1/1 AMD-Vi; mappings = audited count); unit/int-remap/
  group arrive as caller `GateCounts` (residual contract, no honest
  producer yet). Host: 96/96; kernel default + both smoke feature
  checks clean, no new warnings. No production caller; DMA denied.
  Follow-up (2026-12-13, stacked on validator): unit-state readback
  decoders — `VtdUnitState` (GSTS TE/RTPS present state) and
  `AmdViUnitState::event_log_enabled` (CONTROL bit 2), host-tested
  with literal-bit and bit-independence cases. Present state only:
  firmware may have enabled first, so honest `GateCounts` still
  require a future enable-and-observe-transition producer.
  Follow-up (2026-12-13, stacked on unit-state): DMAR isolation
  group audit — `acpi_tables::dmar_isolation_group` resolves the
  claiming unit per segment (single-hop endpoint scopes only;
  sub-hierarchy presence blocks weaker outcomes as unresolvable
  from ACPI; include-all last; cross-unit contradictions return
  the new `AmbiguousDmarClaim`; malformed scopes fail closed)
  and enumerates single-hop endpoint members (deduped, cap 64
  binds the winner only) with a `group_complete` flag.
  Host: 100/100. ACPI membership only — per-member hardware
  audits remain the deferred `GateCounts` half. PR #453 CI SUCCESS.
  Follow-up (2026-12-13, stacked on DMAR): IVRS isolation group —
  `acpi_tables::ivrs_isolation_group` (per-segment Specific > All,
  cross-block contradictions return new `AmbiguousIvrsClaim`,
  malformed entries fail closed anywhere, winning enumeration
  cap 64 with completeness flag) over a shared entry scan;
  `contains_device` refactored onto it unchanged in behavior.
  Host: 102/102. PR #454 (DMAR) CI SUCCESS.
  Follow-up (2026-12-13, stacked on IVRS): OS-enablement
  transition counters — `count_vtd_os_enabled` /
  `count_amdvi_os_enabled` pair before/after unit snapshots by
  (segment, register_base) and count only disabled→enabled
  transitions (firmware-on never counts; reverse/unpaired/
  duplicate keys fail closed). Host: 105/105. Runtime enable
  writes + QEMU proof remain the deferred producer half.
  Follow-up (2026-12-13, stacked on transition counters): runtime
  enable operations — `enable_vtd_unit_os` / `enable_amdvi_unit_os`
  (identity-bound accessor, fresh disabled readback required,
  firmware-pre-enabled refuses without writing, GCMD TE / CONTROL
  write preserving other live bits, bounded readback poll with
  RTPS/event-log regression and EFR drift checks) and the
  `GateCounts` units producers `enable_vtd_units_os` /
  `enable_amdvi_units_os` (completeness derived from
  `DeclaredUnits` itself — overflow/conflicting repeats refused,
  base-alone dedupe — preflight before any write, fresh snapshot
  before each write, final sweep, sealed `OsEnabledUnits` token;
  partial failure returns no token). Both QEMU smokes enable
  through the single-unit operations. Host tests + exact-head CI
  evidence on the PR.
  Remaining deferred: interrupt-remapping enable readback,
  per-member group hardware audits, boot-path wiring. No
  production caller; DMA denied. PR #456 CI SUCCESS.
  Follow-up (2026-12-13, stacked on runtime enable): AMD-Vi smoke
  ordering correction — the enable previously ran before the
  base-verification result was evaluated (regression from the
  producer wiring); bases are now published and verified by
  `publish_and_verify_amdvi_bases` into a sealed token, and
  `enable_amdvi_unit_os_after_bases_verified` re-reads them and
  refuses with zero CONTROL writes on any mismatch, with a host
  regression test asserting zero CONTROL reads/writes. Smoke
  cleanup now bounded-polls STATUS running bits clear before
  declaring the unit stopped. Parent PR #457 CI SUCCESS; this
  correction's exact-head CI pending at commit time.
  Follow-up (2026-12-13, stacked on ordering correction):
  AMD-Vi bases-token binding — `AmdViBasesVerified` now binds
  register_base + segment + publication generation (per-unit
  generation slots; supersede/revoke via
  `revoke_amdvi_bases_verified`), publish refuses while the unit
  translates or its command/event engines run (quiescence checked
  before and after the base writes, heads/tails zero), and the
  gated enable rejects cross-unit,
  stale, and revoked tokens with zero CONTROL writes. Host
  regression scenarios cover each refusal. Parent PR #458 CI
  SUCCESS.
  Follow-up (2026-12-13): ADR-0116 records QEMU-header-verified
  VT-d IR definitions (IRTA fixed 0xB8; GCMD IRE/SIRTP bits
  25/24; GSTS IRES/IRTPS bits 25/24; ECAP IR bit 3; no ECAP IRTA
  offset field) with spec references. The earlier 0xF00 candidate
  is rejected — no speculative register writes. IRTE layout and
  IRTA size semantics remain pending spec extraction; AMD IR
  definitions unverified (EFR `0x29d3` recorded as data only).

  Follow-up (2026-12-14, cloud session, branch
  feat/amdvi-exclusive-ownership stacked on #459, ADR-0117):
  AMD-Vi publish/enable/revoke/shutdown now require a unique
  `AmdViUnitOwner` (claim refuses `UnitBusy`, never waits);
  tokens carry the owner epoch; generations and epochs never
  wrap (terminal `u64::MAX`, refused mint kills the limit
  token); a dropped owner with possibly-live frames poisons the
  unit; frames are released only on the readback-only
  `verify_amdvi_unit_shutdown` proof; `enable_amdvi_units_os`
  consumes aligned owners+tokens; ungated AMD/VT-d enables are
  `cfg(test)` (VT-d single-unit also `qemu-iommu-smoke`). Host
  129/129. Next: VT-d root-table token, then VT-d IR per
  ADR-0116 (IRTE layout / IRTA size still pending spec
  extraction).

  Follow-up (2026-12-14, cloud session): #465
  (feat/dma-units-token, ADR-0118) removes the caller-supplied
  units pair from `GateCounts`; `validate_*` take the sealed
  `OsEnabledUnits` and refuse wrong family, uncovered segment or
  stale tokens. #466 (feat/vtd-root-token, ADR-0119) adds the
  VT-d owner + root-table token (`publish_and_verify_vtd_root_table`
  requires GSTS == 0, observes SRTP, reads RTADDR back, runs a
  global context-cache invalidation), gated VT-d enables, a VT-d
  shutdown proof, and per-family `UnitOwnershipTable`s; the VT-d
  smoke now ends with `WOLFOS_QEMU_IOMMU_SHUTDOWN_VERIFIED`.
  Blocked from the cloud session: the Intel VT-d specification
  host is refused by the session proxy and GitHub raw fetches
  were rate-limited, so IRTE layout, IRTA size and the GCMD
  persistent-bit mask stay unverified; publish/enable refuse any
  GSTS bit besides RTPS instead of guessing that mask. Next
  without the spec: IR/group-count producers stay open; P2
  topology/alias audits.

  Follow-up (2026-12-14, cloud session, later): #467
  (feat/dma-group-audit, ADR-0120) replaces caller-supplied group
  counts with a measured audit of complete DMAR/IVRS claims
  against read-only PCI config reads (bridges, multi-function
  siblings, bus-master state). #468 (feat/dma-group-quiesce,
  ADR-0121) requires the domain owner to hold every group peer as
  `QuiescedFunction` in the resource ledger. The VT-d IR blocker
  is lifted: QEMU's VT-d sources (master and the CI version
  v8.2.2) were fetched and saved with SHA-256 sums under
  `wolfos/refs`, and #469 (feat/vtd-ir-encodings, ADR-0122) adds
  the verified pure encodings (`kernel/src/vtd_ir.rs`): GCMD
  level/one-shot handling, IRTA, IRTE, remappable MSI, IQA/IQT,
  IEC and wait descriptors. Next: the runtime IR producer with
  readback at each step and QEMU evidence (see PROGRESS.md
  checkpoint 81). AMD-Vi IR stays unencoded.

  Follow-up (2026-12-14, cloud session, later still):
  feat/vtd-ir-runtime (ADR-0123, stacked on #469) adds the
  owner-bound VT-d IR producer (`kernel/src/vtd_ir_runtime.rs`):
  empty 256-entry table, QI enable, IRTA + SIRTP/IRTPS, global IEC
  through the queue with wait status, IRE/IRES, exact GSTS checks
  at each step, a generation-bound `VtdIrEnabled` token, and a
  verified shutdown that is also the rollback. The QEMU IOMMU smoke
  now requires four `WOLFOS_QEMU_IOMMU_IR_*` lines. No production
  caller and no present IRTE yet. Next: one present IRTE for the
  EDU MSI with not-present and source-id negatives (PROGRESS.md
  checkpoint 82).

  Follow-up (2026-12-14, cloud session): feat/vtd-ir-msi-remap
  (ADR-0124, stacked on #470) adds `install_vtd_irte` /
  `remove_vtd_irte` and a QEMU stage where EDU's remappable MSI
  reaches the BSP through IRTE 7, then is blocked with reason 0x22
  (not present) and 0x26 (wrong requester-id). MSI config writes are
  in the smoke-only `qemu_edu_msi.rs`. Next: sealed IR evidence in
  the production validators in place of caller gate counts
  (PROGRESS.md checkpoint 83).

  Follow-up (2026-12-14, cloud session): #471's first QEMU run
  stopped because the DMA-isolation stage left its fault record
  pending; that stage now clears it (`fault_cleared=1`). Then
  feat/vtd-ir-sealed-evidence (ADR-0125, stacked on #471) replaces
  `GateCounts` with `OsRemappedInterrupts`, minted only from live
  owners, live `VtdIrEnabled` tokens and a register re-check, and
  moves the IR generation into the ownership table so a token dies
  with its unit's shutdown even at the generation limit. AMD-Vi DMA
  stays denied (no IR producer). Next: a production caller that
  mints the evidence, and AMD-Vi IR only from verified sources
  (PROGRESS.md checkpoint 84).

  Follow-up (2026-12-14, cloud session): feat/pcie-acs-path
  (ADR-0126, stacked on #472) adds the pure PCIe capability walk and
  ACS path policy the group audit needs before it can accept devices
  behind a PCIe switch. Not wired: no ECAM reader yet, so devices
  behind any bridge still refuse. Next: MCFG parser and a read-only
  ECAM window (PROGRESS.md checkpoint 85).

  Follow-up (2026-12-14, cloud session): feat/acpi-mcfg-ecam
  (ADR-0127, stacked on #473) parses MCFG at boot and reports the
  ECAM regions without mapping anything; the q35 smoke requires the
  report. Next: the read-only ECAM window (PROGRESS.md checkpoint 86).
- feat/ecam-readonly-window (ADR-0128, stacked on #474) adds
  `ecam_window::with_function`: one function's ECAM page mapped
  read-only, UC and NX at a dedicated slot, read through
  `pcie_acs::ExtConfigRead`, then unmapped. The boot ACPI walk reads
  00:00.0 through it and through 0xCF8; the q35 smoke requires them
  to agree. Next: bridge walk and ACS audit wiring.
- feat/acs-path-group-audit (ADR-0129, stacked on #475) lets the
  group audit accept members behind bridges only through a proven
  chain of ACS-enabled PCIe ports, checked one port at a time
  (`PathOrder`, `PciConfigRead::with_port`), and requires every
  function on such a member's bus to be a member. Next: a kernel
  `PciConfigRead` over CF8 + the ECAM window, and a q35 smoke with a
  pcie-root-port.
- feat/pcie-port-acs-report (ADR-0130, stacked on #476) reports each
  bridge's PCIe role and ACS state through the ECAM window, and adds
  `make pcie-acs-smoke` (q35 with two root ports, one disable-acs=on)
  to CI. QEMU leaves ACS control at 0, so both ports would refuse in
  the audit; nothing writes ACS.
- feat/mcfg-mmio-ownership (ADR-0131, stacked on the ACS report)
  refuses every ECAM read when an MCFG region overlaps the local APIC,
  an I/O APIC or a declared IOMMU unit (64 KiB assumed), or when any
  of those owners could not be listed. Prints one
  `WOLFOS_ACPI_MCFG_OWNERSHIP` line; both q35 validators require
  `status=clear` before the probe. HPET and TPM MMIO are not covered.
- feat/kernel-pci-config-read (ADR-0132, stacked on #478) adds the
  kernel's read-only `PciConfigRead` (legacy CF8 + ECAM window) and a
  boot report running the path check for each endpoint behind a
  bridge (`WOLFOS_PCIE_PATH ... dma=0`). The ACS smoke adds one EDU
  behind each root port; both must be refused for their port's reason.
  Diagnostics only: no claim, no count, no DMA.
- feat/phantom-function-alias (ADR-0133, stacked on the kernel reader)
  makes the group audit read every member's PCI Express Device Control
  through legacy config reads and refuse the group when Phantom
  Functions Enable is set (`PhantomFunctionsEnabled`) or the capability
  list cannot be walked. Host tests only; nothing writes Device Control.
- feat/sealed-gate-tokens (ADR-0134, stacked on the phantom change)
  makes the count-based gate-token constructors host-test only. Units
  and interrupt remapping mint from their sealed tokens (current only),
  and the group gate mints from the `AuditedGroup` that `audit_group`
  now returns. Tables and mappings still mint from counts measured in
  `dma_validator` (recorded residual).
- feat/sealed-table-audits (ADR-0135, stacked on sealed gate tokens)
  closes that residual: tables and mappings mint only from
  `TableAudit` / `MappingAudit`, built only inside `dma_validator`
  after the `contains_*` readbacks pass. No gate takes a bare count in
  a kernel build any more.
- feat/hpet-mmio-ownership (ADR-0136, stacked on sealed table audits)
  adds every ACPI HPET block, plus the kernel clock's fixed HPET block,
  to the windows that ECAM must not alias. The ownership line gains
  `hpet_blocks=N`, and the q35 validators require `hpet_blocks=1`,
  `windows = 3 + iommu_units`. TPM MMIO is still not covered.
- feat/phantom-path-report (ADR-0137, stacked on HPET ownership) prints
  each endpoint's Phantom Functions state on its `WOLFOS_PCIE_PATH`
  line and adds a virtio-rng-pci endpoint behind a third q35 root port,
  so QEMU shows a PCI Express Device Control read (`phantom=disabled`).
- feat/ap-stack-guard-pages (ADR-0138, stacked on the phantom path
  report) puts a 4 KiB guard page under every AP stack and unmaps it
  from the live kernel mapping before any AP starts. Boot line
  `WOLFOS_AP_STACK_GUARD`; topology smoke requires 3 of 3 guarded. The
  HHDM alias stays unguarded; no deliberate-overflow smoke yet.
- feat/ap-stack-overflow-smoke (ADR-0139, stacked on the guard pages)
  adds `make ap-stack-guard-overflow-smoke`: the first AP pushes past its
  stack bottom, takes #DF on its own IST, and the BSP checks CR2 is in
  that AP's guard (`WOLFOS_AP_STACK_OVERFLOW_OK`). QEMU only.
- feat/sealed-invalidation-evidence (ADR-0140, stacked on the overflow
  smoke) removes caller-asserted invalidation completion:
  `record_invalidation_complete` takes a sealed `VtdDomainIotlbFlushed`
  minted only by `flush_vtd_domain_iotlb` for that exact request. VT-d
  smoke line `WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE`. No AMD-Vi producer yet;
  no drain bits.
- feat/dma-domain-unit-binding (ADR-0141, stacked on ADR-0140) binds each
  `DmaDomain` to its device's IOMMU unit base; the flush and the ledger
  both refuse another unit. Smoke evidence line gains `unit=…`, checked
  against the detected VT-d base. The base is not yet a sealed DMAR claim.
- feat/domain-id-lifecycle (ADR-0142, stacked on ADR-0141) adds
  `DomainIdAllocator`: `DmaDomain::new` takes a `DomainIdLease`, and an id
  returns only via `DmaDomain::retire` with no mapping outstanding. Smoke
  line `WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED`.
- feat/firmware-resolved-endpoint (ADR-0143, stacked on ADR-0142):
  `DmaDomain::new` takes a `TranslatedEndpoint`, minted only by
  `acpi_tables::dmar_translated_endpoint` (fail-closed on ambiguity,
  `UnclaimedDevice` for no claim), and refuses a lease from another unit.
  The VT-d smoke now resolves its EDU endpoint through that resolver
  instead of a hand-rolled scope check. Smoke line
  `WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED`. Open: `DmarUnit`/`Sdt` are still
  constructible in-crate; no IVRS (AMD-Vi) resolver yet.
- feat/ivrs-resolved-endpoint (ADR-0144, stacked on ADR-0143) adds
  `ivrs_translated_endpoint` (claims `IvrsSpecific`/`IvrsAll`) and makes
  the AMD-Vi smoke pick its unit from it, specific claims only. Smoke line
  `WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED`. The AMD-Vi smoke still builds no
  `DmaDomain`.
- feat/bsp-stack-guard (ADR-0145, stacked on ADR-0144): after
  `interrupts::initialize`, kmain guards a 128 KiB BSS stack and moves the
  BSP onto it (`kmain_on_guarded_stack`). Boot line
  `WOLFOS_BSP_STACK_GUARD`; new smoke `make bsp-stack-guard-overflow-smoke`
  proves a BSP overflow takes #DF on the IST stack.
- feat/driver-lifecycle-supervisor (ADR-0146, stacked on ADR-0145):
  `driver_security::driver_lifecycle::DriverInstance` drives load, run,
  unload and crash recovery (reverse teardown, ledger must be empty, fault
  back-off, quarantine after 3 faults in a window, new epoch per restart).
  Host tests only; no loader uses it yet.
- feat/tpm-fifo-ownership (ADR-0147, stacked on ADR-0146): the TPM2
  table's FIFO localities (or CRB control area) join the ECAM ownership
  set (`tpm=` on the ownership line); `qemu-tpm-tis-smoke` reads locality
  0 identity read-only under QEMU tpm-tis + swtpm. No locality request,
  no TPM writes. Emulator evidence only.
- feat/tpm-tis-command (ADR-0148, stacked on ADR-0147): `tpm_tis.rs`
  TIS FIFO transport (locality request/release, send/receive) and
  TPM2_GetRandom / TPM2_Startup(CLEAR) from Linux v6.12 encodings;
  `qemu-tpm-tis-smoke` now prints `WOLFOS_TPM_TIS_COMMAND`. Next: NV
  counter with a password session.
- feat/tpm-nv-counter (ADR-0149, stacked on ADR-0148): `tpm_nv.rs`
  defines/finds/reads/increments NV counter 0x01010057 (libtpms v0.9.6
  encodings) and `admit_security_version` refuses older or unanchored
  images. CI boots twice on one swtpm state: the counter persists and
  counts on. Not yet wired to image admission.
- feat/sealed-firmware-records (ADR-0150, stacked on ADR-0149): fields of
  `Sdt`, `DmarUnit` and `IvrsHardwareBlock` are private with `const fn`
  getters, so these records can only come from the parsers (struct
  literal outside the module fails with E0451). Derived claim/group
  records are still public; sealing them is the next step.
- feat/sealed-isolation-groups (ADR-0151, stacked on ADR-0150): `DmarClaim`,
  `IvrsClaim`, `DmarIsolationGroup`, `IvrsIsolationGroup` fields private
  with getters; host fixtures use `#[cfg(test)] for_test` constructors,
  so kernel code can only get a group from the resolvers.
- feat/amdvi-domain-invalidation (ADR-0152, stacked on ADR-0151): sealed
  `AmdViDomainInvalidated` from `invalidate_amdvi_domain` (domain flush +
  completion wait, refuses before any write on a stale token, wrong ring,
  undrained ring or bad completion address); `DmaDomain` is family-bound
  and refuses cross-family evidence; the AMD-Vi QEMU proof publishes and
  revokes through the ledger.
- feat/dma-tables-before-invalidation (ADR-0153, stacked on ADR-0152):
  `DmaPageTables::apply(request)` mints sealed `DmaTablesApplied`; both
  invalidation producers consume it, so a flush can only follow the table
  change it publishes or revokes. Requests carry their IOMMU family.
- feat/invalidation-live-translation (ADR-0154, stacked on ADR-0153): the
  AMD-Vi producer needs the device table at the verified base whose entry
  routes the domain to the applied tables; the VT-d producer needs the
  verified root table, the context table it names for the bus, and a
  context entry routing the domain to the applied tables.
- feat/vtd-iotlb-drain (ADR-0155, stacked on ADR-0154): the VT-d domain
  flush sets DR/DW when CAP.DRD/DWD say the unit can drain; evidence
  records it; the VT-d smoke requires publish_drain=rw revoke_drain=rw.

## Local toolchain findings (2026-12-11, this machine)

- feat/domain-id-reuse-flush (ADR-0156, stacked on ADR-0155):
  `DomainIdAllocator::release` now needs sealed detach evidence for the
  exact retirement. VT-d `detach_vtd_domain` clears the context entry,
  then global context-cache and domain IOTLB invalidation; AMD-Vi
  `detach_amdvi_domain` writes the V|TV blocking DTE, then
  INVALIDATE_DEVTAB_ENTRY, domain INVALIDATE_IOMMU_PAGES and
  COMPLETION_WAIT. The VT-d QEMU proof releases the id only after a
  detach whose next EDU read faults as context-not-present (reason 2).
  AMD-Vi detach is host-tested only.
- feat/amdvi-detach-smoke (ADR-0157, stacked on ADR-0156): the AMD-Vi
  QEMU proof keeps its domain-id allocator, retires the revoked domain,
  detaches the EDU with `detach_amdvi_domain`, shows a write to the
  still-mapped observer IOVA is denied, then releases and reuses the id.
  New serial lines DOMAIN_DETACHED and DOMAIN_RETIRED are required in
  order by `scripts/qemu_amdvi_smoke.py`. Read denial is host-tested only.
- feat/driver-dma-release-receipt (ADR-0158, stacked on ADR-0157): the
  driver supervisor no longer accepts a bare DMA step. It records the
  attached domain's `DetachTarget` (same PCI function only) and completes
  the DMA teardown step only with the allocator's sealed
  `DomainIdReleased` receipt for that domain and epoch. Host-tested only.
- feat/driver-admission-token (ADR-0159, stacked on ADR-0158): the driver
  supervisor loads and restarts only from a sealed `DriverAdmission`
  minted by `admit_selected_driver` (same gates as
  `authorize_selected_driver`). A restart needs a fresh admission for the
  same PCI function and driver. Host-tested only; production mints none.
- feat/driver-admitted-domain (ADR-0160, stacked on ADR-0159): the
  admission carries its DMA proof bundle's domain id and the supervisor
  attaches only that id for the epoch (`DmaDomainNotAdmitted`).
  Host-tested only. Open: bind the admission to the IOMMU unit too.
- feat/driver-admitted-unit (ADR-0161, stacked on ADR-0160): the group
  audit and its proof keep the translating unit's register base, the
  admission carries it, and the supervisor attaches only a domain behind
  that unit. Closes ADR-0160's open item. Host-tested only.
- feat/driver-admission-freshness (ADR-0162, stacked on ADR-0161): the
  admission records its release anchor generation, and `load`/`restart`
  take the release store and refuse if the anchor moved since minting
  (`RollbackUnverified`). Host-tested only; no production store yet.
- feat/tpm-crb-transport (ADR-0163, stacked on ADR-0162): pure TPM 2.0
  CRB transport (`tpm_crb.rs`) implementing `Exchange`; buffers must lie
  inside the owned locality-0 page. New QEMU flavour `qemu-tpm-crb-smoke`
  runs GetRandom and the NV anti-rollback counter over CRB across two
  boots. Emulator evidence only.
- feat/vtd-queued-iotlb-flush (ADR-0164, stacked on ADR-0163): VT-d
  translation can be enabled with interrupt remapping live
  (`enable_vtd_translation_under_ir`), and a domain IOTLB flush goes
  through the invalidation queue (`flush_vtd_domain_iotlb_queued`,
  evidence `queued() == true`) where register invalidation is ignored.
  Host-test evidence only; no kernel caller yet.
- feat/vtd-queued-detach (ADR-0165, stacked on ADR-0164): retired VT-d
  domain detach through the queue (`detach_vtd_domain_queued`: entry
  cleared, then global CC + wait, then domain IOTLB + wait), so a domain
  id can be freed on a unit with QI on. Register detach unchanged.
  Host-test evidence only; no kernel caller yet.
- feat/vtd-ir-translation-smoke (ADR-0166, stacked on ADR-0165): queued
  attach (`attach_vtd_domain_queued`), TE off with IR kept
  (`disable_vtd_translation_under_ir`), root shutdown tolerating latched
  IRTPS once IR is verified down. The VT-d QEMU smoke now runs IR before
  the root shutdown and, inside it, a whole EDU domain lifecycle through
  the queue (attach, translate, copy, revoke + stale fault, detach +
  context-not-present fault, id release). CI QEMU run is the emulator
  evidence.
- feat/dma-exact-mapping-audit (ADR-0167, stacked on ADR-0166):
  `DmaPageTables::installed_exactly` walks the whole table and refuses
  any leaf or structure the claims do not account for; the DMA
  validator now proves installed = claimed, not only claimed ⊆
  installed. Tables refuse more than 4096 pages. Host tests only.
- feat/dma-published-root (ADR-0168, stacked on ADR-0167): the units
  token records each unit's verified translation root (VT-d root table,
  AMD-Vi device table base); the DMA validator refuses unless the root
  it audited is the one published on the translating unit. Lower-level
  page identity is still a caller precondition. Host tests only.
- feat/dma-table-frame-identity (ADR-0169, stacked on ADR-0168): every
  table page the DMA validator audits must be identified by a
  `TableFrameOracle` (page object at HHDM + its physical address, frame
  held); the kernel oracle is the PMM (`pmm::KernelFrames`). The VT-d
  QEMU smoke prints and the checker requires
  `WOLFOS_QEMU_IOMMU_FRAMES_IDENTIFIED`. Pinning is still the caller's.
- feat/dma-pinned-table-frames (ADR-0170, stacked on ADR-0169):
  `PinnedTableFrames<N>` holds a domain's table pages from a
  `TablePageSource` (kernel: `pmm::KernelFrames`) and frees them only
  with that domain's `DomainIdReleased` receipt; dropped without it, the
  frames stay out of the allocator. The VT-d under-IR smoke stage uses
  it and reports `table_frames_released=4`.
- feat/dma-validator-pinned-tables (ADR-0171, stacked on ADR-0170):
  `DmaPageTables::pinned` builds tables over a pinned set and records
  its domain; `validate_vtd`/`validate_amdvi` refuse unless the tables
  are pinned for exactly the claim's domain id, owner, audited unit
  and backend. The VT-d under-IR smoke builds its tables that way.
- feat/dma-first-stage-pinned (ADR-0172, stacked on ADR-0171): the
  first VT-d smoke stage creates its domain before its tables, pins its
  four second-level frames for it, and frees them only with the
  domain's release receipt after detach; `DOMAIN_RETIRED` gains
  `table_frames_released=4`.
- feat/vtd-device-context-invalidation (ADR-0173, stacked on ADR-0172):
  both VT-d detach paths invalidate only the detached device's context
  cache (CCMD device-selective / QI descriptor granularity 11b with
  source id and domain id); CAIG 00b still refuses; the detach lines
  report `context_cache=device` under QEMU.
- `feat/amdvi-ir-encodings` (ADR-0174): AMD-Vi interrupt-remapping encodings (DTE quadword 2, legacy IRTE, remappable MSI, INVALIDATE_INTERRUPT_TABLE) taken only where QEMU 8.2.2 and Linux 6.12 agree; AMD spec still unreachable. Records that blocked DTEs (IV=0) do not yet contain MSIs; the producer is next.
- `feat/amdvi-default-deny-dte` (ADR-0175): AMD-Vi device tables start with the blocking entry (V|TV, no IR/IW) in every slot instead of zero (V=0 is passed through untranslated); install needs an exactly blocked slot; `default_deny_audit` checks every slot and `validate_amdvi` requires it; the AMD-Vi smoke prints and the checker requires `WOLFOS_QEMU_AMDVI_DEFAULT_DENY`.
- `feat/ivrs-special-devices` (ADR-0176): IVRS special entries (0x48: I/O APIC/HPET handle, requester ID, variety) are parsed and the MADT keeps I/O APIC IDs; every MADT I/O APIC must have an IVRS source and one must be the southbridge 00:14.0 (Linux `check_ioapic_information`, stricter); the boot walk prints `WOLFOS_ACPI_IVRS_SPECIAL` and `WOLFOS_ACPI_IVRS_IOAPIC_SOURCES` (report only, intremap=0) and the AMD-Vi checker requires QEMU's pair. Prerequisite for blocking MSIs from blocked devices.
- `feat/amdvi-dte-interrupt-table` (ADR-0177): `AmdViDeviceTable::{set_interrupt_table, interrupt_table, clear_interrupt_table}` write and read DTE word 2 (IV, IntCtl remap, root, length); attach and detach keep word 2 (as Linux `clear_dte_entry` does) so blocking DMA never reopens untranslated MSIs; every audit accepts only zero or that exact word. Host-only; no runtime writer yet.
- `feat/amdvi-msi-blocking-smoke` (ADR-0178): shared `qemu_lapic_msi` harness for both IOMMU smokes; `AmdViCommandBuffer::invalidate_interrupt_table`; the AMD-Vi smoke (11 frames) shows the EDU MSI untranslated with IV=0, delivered through IRTE 0x62 to vector 0x61 after DTE and interrupt-table invalidations with completion waits, then blocked once the IRTE is invalid, and restores everything. QEMU evidence from CI only.
- `feat/amdvi-default-interrupt-block` (ADR-0179): one shared all-zero 512-entry interrupt table on every covered AMD-Vi DTE except the IVRS I/O APIC requester ids (`block_interrupts`, `replace_interrupt_table`, `interrupt_audit`); the AMD-Vi smoke (12 frames) installs it before enable, shows the EDU MSI dropped by it, then remapped and blocked as in ADR-0178, and moves the EDU back on teardown. I/O APIC remapping not done. QEMU evidence from CI only.
- `feat/ist-stack-guard-pages` (ADR-0180): 4 KiB non-present guard pages under the BSP and every AP #DF IST stack, boot lines `WOLFOS_BSP_IST_GUARD` / `WOLFOS_AP_IST_GUARD`, and `make bsp-ist-guard-overflow-smoke`, where the #DF handler overflows its own IST into the guard and takes a second #DF. QEMU evidence only.
- `feat/dma-fault-attribution` (ADR-0181): `drain_amdvi_dma_faults` mints sealed `AmdViLoggedFault` records only from the owner's published event log; `DriverInstance::stop` refuses a bare DMA fault and `dma_fault` / `attribute_dma_fault` stop only the instance whose unit, domain id and PCI function the record names. QEMU line `WOLFOS_QEMU_AMDVI_FAULT_DRAIN` (faults=0 expected on QEMU 8.2.2).
- `feat/vtd-fault-attribution` (ADR-0182): `drain_vtd_dma_faults` mints sealed `VtdLoggedFault` records from the owned unit's primary fault records (FRI with wrap, PASID records counted apart, PFO cleared); `LoggedDmaFault` lets `dma_fault` / `attribute_dma_fault` take either family, matching unit, PCI function and, for AMD-Vi, domain id. The VT-d smoke consumes its real stale-read record through it: QEMU line `WOLFOS_QEMU_IOMMU_FAULT_DRAIN`.
- `feat/ap-ist-guard-overflow` (ADR-0183): feature `ap-ist-guard-overflow-smoke` (on top of `ap-stack-guard-overflow-smoke`): the AP #DF handler pushes into its own IST guard and takes #DF again on a fresh IST top; the BSP checks both faults. QEMU line `WOLFOS_AP_IST_OVERFLOW_OK`, `make ap-ist-guard-overflow-smoke`.
- `feat/driver-measured-faults` (ADR-0184): `stop` refuses bare `WatchdogExpired` / `InterruptStorm` (`FaultNeedsMeasurement`); `mark_running(now)` arms a watchdog renewed by `heartbeat(epoch, now)` and checked by `check_watchdog(now)`; `interrupt(epoch, now)` stops for a storm past `STORM_MAX_INTERRUPTS` in one `STORM_WINDOW_TICKS` window. Host tests only.
- `feat/bus-master-readback` (ADR-0185): the bus-master init and teardown steps refuse bare reports (`BusMasterNeedsReadback`). `confirm_bus_master_enabled` / `confirm_bus_master_disabled` read the instance's own function's command register through the read-only `PciConfigRead`: two agreeing reads of a present function, with bit 2 set on init and clear on teardown, or the step stays open. Host tests only.
- `feat/interrupt-mask-readback` (ADR-0186): the interrupts-masked init and teardown steps refuse bare reports (`InterruptMaskNeedsReadback`). `confirm_interrupts_masked` records the first init step or the last teardown step only when the function reads back with INTx disabled, every MSI disabled and every MSI-X disabled or function-masked (`interrupt_mask_state`, stable command word, bounded capability walk). Host tests only.
- `feat/handler-vector-lease` (ADR-0187): the handler init/teardown steps refuse bare reports (`HandlerNeedsVectorLease`). `record_handler_installed(ledger, lease)` needs this function's live `Interrupt` lease (`ResourceLedger::vector_of`); `confirm_handler_removed(config, ledger)` needs a masked readback and the lease released in the same ledger; `attribute_interrupt(instances, ledger, vector, now)` counts storms by vector. Host tests only.
- `feat/ioapic-remap` (ADR-0188, draft, stacked on ADR-0187): the AMD-Vi QEMU smoke now routes COM1 (ISA IRQ 4) through the MADT, moves the I/O APIC id (devid 0xa0) to its own remapping table, proves one interrupt delivered at 0x61 and one dropped with the IRTE invalid, then restores IV=0 and the masked entry. QEMU CI evidence only; steady state unchanged; production DMA stays denied.
- `feat/device-quiesce-readback` (ADR-0189, draft, stacked on ADR-0188): the device-quiesced init/teardown step is recorded only by `confirm_device_quiesced`, which reads Bus Master Enable clear (twice, before and after), every interrupt source masked and, on PCI Express, Device Status Transactions Pending clear. Host tests only. Only "registers configured" remains a caller report.
- `feat/vtd-ioapic-remap` (ADR-0190, draft, stacked on ADR-0189): the I/O APIC's source-id is read from its DMAR device scope (`dmar_ioapic_scopes`, refusing duplicates, bridged paths and lost scopes), `ioapic_rte::vtd_remapped_rte` builds the VT-d remappable entry as Linux does, and the QEMU VT-d smoke routes COM1's IRQ through an IRTE for that source-id, then shows it blocked with a not-present fault once the IRTE is removed. QEMU skips source-id checks for I/O APIC writes, so none is claimed. The I/O APIC/UART helpers are shared with the AMD-Vi stage in `qemu_ioapic_uart`. Emulator evidence only.
- `feat/acpi-fadt-pm-timer` (ADR-0191): FADT PM timer decoder only (`acpi_tables::fadt`; PM1/reset/DSDT stay with #461/#462), read-only PM timer liveness check at boot (rate unverified); smoke.py requires the q35 values. Fold into `acpi_power::Fadt` when both land.
- `feat/driver-register-readback` (ADR-0192): `RegistersConfigured` needs `confirm_registers`, a read-only readback through the function's own decoding memory BAR (lease must match a decoded BAR base; offsets bounded by lease length and BAR alignment, no BAR sizing writes). QEMU EDU smoke stage in `qemu-iommu-smoke` (`WOLFOS_REGISTER_READBACK ... reader=bar_window`) reads through ADR-0193's `bar_window::KernelMmioRead` (one RO/UC/NX page per read at slot 0x0000_4000_0040_0000). No production caller yet.
- `feat/driver-function-presence` (ADR-0194, stacked on `feat/driver-register-readback`): `DriverAdmission` carries its bound identity tuple; `DriverInstance::check_presence` re-reads the function's identification, class, header and subsystem dwords and stops a loading or running driver with the measured `FunctionLost` fault when the function is absent or replaced (`stop` refuses it from callers). The qemu-iommu-smoke prints `WOLFOS_FUNCTION_PRESENCE` against QEMU 8.2.2's documented edu tuple. Not covered: hot removal itself and physical hardware; a removed function stays Stopping (fail-closed).
- `feat/confirm-admitted-identity` (ADR-0195, stacked on `feat/driver-function-presence`): every init/teardown step readback first checks the function at the admitted address still has the admitted identity, else `FunctionNotAdmitted` and nothing recorded; a replacement can no longer clear the bus-master teardown step. Host only.
- `feat/removed-function-teardown` (ADR-0196, stacked on `feat/confirm-admitted-identity`): `confirm_removed` completes a lost function's teardown steps only when it reads all ones and the slot of the one port above its bus reports no card (Presence Detect State, read only), before and after; the handler step still needs its vector released and the DMA step its sealed receipt. Host only.
- `feat/bracketed-step-readback` (ADR-0197, stacked on `feat/removed-function-teardown`): every step readback runs between two admitted-identity checks (`read_admitted`), so a function replaced while a step reads it records nothing; the first check still precedes any BAR read. Host only.
- `feat/hhdm-stack-alias` (ADR-0198): the HHDM aliases of the BSP stack, the BSP #DF IST stack and every AP slot's kernel and #DF IST stack (514 stacks, 3365 pages) are split to 4 KiB and made read-only before AP start, with CR0.WP required; `smoke.py` requires `WOLFOS_HHDM_STACK_ALIAS cr0_wp=1 stacks=514 read_only_pages=3365 ... first_refusal=none`. Host-tested; QEMU from CI; no write-through-alias #PF smoke yet.
- `feat/hhdm-alias-fault-smoke` (ADR-0199): `make hhdm-alias-fault-smoke` writes through the read-only HHDM alias of AP slot 0's lowest stack page after ADR-0198 runs and passes only on one supervisor write-protection #PF at that address with the frame unchanged. QEMU only.
- The `curve25519-dalek` 4.1.3 SIMD-backend LLVM crash
  (`Do not know how to split the result of this operator!`) reproduces in
  codegen for `x86_64-unknown-none` on BOTH rustc 1.102.0-nightly
  `522d96a57` and stable 1.100.1 (supersedes the "still needs triage"
  note above: crash report captured locally). Target-feature flags do
  not select the backend; dalek's build script defaults x86_64-64 to
  `simd` and honors env `CARGO_CFG_CURVE25519_DALEK_BACKEND=serial|fiat`.
  Verified workaround: `cargo clean -p curve25519-dalek` first (build
  script declares no rerun-if-env-changed, stale cfg survives otherwise)
  then build with `CARGO_CFG_CURVE25519_DALEK_BACKEND=serial` — full
  kernel binary builds/links on this nightly. CI's older Linux rustc
  builds simd fine; no repo config changed for this local workaround.
- `rust-analyzer` is not shipped in the nightly toolchain (rustup proxy
  errors `Unknown binary 'rust-analyzer.exe'`). Installed via rustup:
  `rustup toolchain install stable --profile minimal` +
  `rustup component add --toolchain stable rust-analyzer` → RA 1.100.1
  at `~/.rustup/toolchains/stable-x86_64-pc-windows-msvc/bin/rust-analyzer.exe`;
  invoke as `rustup run stable rust-analyzer`. `rust-src` is installed
  for nightly; repo `rust-toolchain.toml` pins nightly for cargo. RA
  still needs a per-machine host-target override for the std test bin
  (`.cargo/config.toml` pins `x86_64-unknown-none`); prefer user-level
  `rust-analyzer.cargo.target` over committing a machine-specific value.
## FCC exact-PCI driver selection (PR #390) and multi-scanout contract

- Draft PR #390 (`feat/fcc-exact-pci-driver-selection`, base
  `integration/evren-convergence` @ `357ffaf`) captures the complete PCI
  identity tuple (subsystem/revision were previously never read) and adds
  fail-closed `select_driver`/`authorize_selected_driver` plus the shared
  `DisplayIdentitySlots` retention store; see ADR-0114. P0 CI passed on
  head `e4ee09e` in run 48842999067 (build-and-boot). Production registries
  stay empty and `native_binding=0`; selection binds nothing. Mandatory
  human review still gates any merge.
- Stacked follow-up `feat/fcc-virtio-multi-scanout-contract` adds
  all-sixteen-scanout `validate_all`/`validate_index_fenced_all` to the
  VirtIO-GPU display-info contract (host-tested; live path still consumes
  scanout 0 pending QEMU multi-scanout proof). Do not duplicate either
  slice; coordinate through the remote branches.
- Draft PR #394 (`feat/fcc-typed-driver-authorization`, base #390):
  typed authorization + DMA evidence from detection facts + PCI
  header-type gate (ADR-0115). P0 passed on `144bdc1`, run 48874956233.
- Branch `feat/fcc-virtio-live-multiscanout` (base #391 `915c857`):
  live GET_DISPLAY_INFO + fenced readback now validate all 16 scanouts
  and consume `primary()` (`WOLFOS_VIRTIO_GPU_SCANOUTS_OK enabled=N`).
  Existing QEMU smokes in CI are the acceptance path for real QEMU
  responses; a true 2-head QEMU proof is still pending (QEMU multi-head
  property not yet verified locally — do not claim it).
  typed authorization + DMA evidence + PCI header gate (ADR-0115 on that
  branch). P0 passed on `144bdc1`, run 48874956233.
- Draft PR #397 (`feat/fcc-virtio-live-multiscanout`, base #391): live
  all-scanout validation wiring. P0 passed on `921411c`, run 48881044093.
- Draft PR #399 (this branch `feat/fcc-edid-vic-expansion`, base #391):
  eight more CTA VICs with exact refresh (160/160 EDID host tests).
- Next in queue: native backend work. QEMU has no Intel/AMD/NVIDIA GPU
  device models, so the only additional CI-verifiable emulated backend
  is QXL (1b36:0100, today identity-only). Research exact QXLRom/QXLModes
  layout from QEMU source before any code; do not write register
  sequences from memory. True 2-head VirtIO proof also still pending.
- PR #400 QXL ROM contract: producer-semantics fixes landed (`ab0256b`:
  offset-4 is channel id not revision, current mode resolves by index,
  x_mili are truncated-mm sizes); CI passed on that head, run 48902541532.
- PR #402 (`feat/fcc-qxl-rom-bar`, base #400): live ROM BAR2 sizing
  stage (mem32, 4096..8192 pinned, exact restore) + QEMU smoke/CI step.
  Next QXL stage: transient-map ROM BAR (follow
  `virtio_gpu_common_mmio::verify` mapping pattern, do NOT assume HHDM
  covers the MMIO aperture), copy bounded bytes, run
  `qxl_rom_contract::parse_rom_modes`, log enumerated modes; only then
  consider mode application on a later stage.
- PR #401 multi-connector manager (`186b11b` incl. scanout-binding fix):
  P0 passed, run 48896527585.
- PR #402 QXL ROM BAR (`6a8d025`): first CI run exposed CI QEMU lacking
  the modular `qxl-vga` device; wrong package guess
  `qemu-system-modules-x86` failed apt (does not exist on noble);
  correct noble package is `qemu-system-modules-spice`
  (packages.ubuntu.com content search), installed by `b554f9e`.
  CI rerun after `b554f9e` is the exact-head evidence to check.
- PR #403 (`feat/fcc-qxl-rom-live`, base #402): stage-2 live ROM read —
  transient UC mapping at slot 0xd000, volatile copy, contract parse,
  `WOLFOS_QXL_ROM_MODES_OK`. ECC rust review clean (LOWs fixed).
- Next QXL stages, in order: (a) confirm stage-2 boot evidence in CI;
  (b) research QXL I/O-port mode-set protocol from QEMU `qxl.c`
  (`io_port_to_string` offsets: SET_MODE etc.) before any write code;
  (c) primary surface creation + command ring is a separate large
  stage — do not rush it blind. Intel/AMD/NVIDIA native backends
  remain blocked on hardware evidence: QEMU has no such device
  models, and register sequences must not be written from memory.
