# ADR-0112: Fail-closed driver trust and IOMMU foundations

Status: policy, package-integrity and signature-verification foundations
implemented; ACPI discovery only; no native driver is authorized or bound.

## Decision

- Select drivers only by a unique exact PCI identity tuple: vendor/device,
  subsystem vendor/device, revision, class, subclass and programming
  interface. The production trusted-driver registry is empty.
- Compute manifest and complete-image SHA-256 directly from package bytes with
  the RustCrypto `sha2` implementation. Verify detached Ed25519 signatures
  with `ed25519-dalek` strict verification and a unique matching key ID. A
  duplicate PCI identity or signing-key ID fails selection. The
  fixed-width canonical manifest encoding includes the signing key ID,
  release sequence and pinned image digest but excludes its own digest. The
  production key registry is empty and neither verifier is wired into the
  boot path. Release sequence is signed but persistent anti-rollback is not
  implemented and therefore cannot satisfy the authorization gate; digest
  equality alone is not a signature check.
- The upstream Quarkslab dalek audit included only marginal coverage of
  `ed25519-dalek` and predates the pinned release. It is not evidence that
  version 2.2.0 was fully audited; keep production signing keys empty pending
  version-specific dependency review.
- Deny native driver binding unless exact registry selection, manifest and
  image integrity, signature verification, anti-rollback state, exclusive
  resources and all DMA isolation gates are evidenced. The boot path still
  reports native binding and DMA disabled, independent of PCI discovery. Gate
  evidence fields are private and have no production constructor until their
  verifier/backends exist.
- Package admission now requires the exact PCI identity, a compatible loader
  ABI, pinned hashes over the supplied manifest and image bytes, and a valid
  Ed25519 signature. It carries those same immutable bytes into later
  admission stages. Release-sequence authorization still requires authenticated
  persistent state, and hardware binding still requires isolation evidence.
- Stage each new authorized release in the inactive of two record slots and
  read it back before committing the authenticated anchor. The anchor binds
  the stable driver ID, generation and record digest. On restart, only the
  anchored slot may be used. The same sequence is accepted only for the same
  signed manifest. A missing, torn or inconsistent anchor fails closed.
- A storage provider must guarantee durable slot writes, an atomic anchor
  comparison and advance, and serialized authorization and activation. A
  TPM 2.0 NV counter can prevent generation rollback, but a standalone
  counter increment plus an independent digest write leaves a power-loss gap.
  Evaluate a protected NV index or policy-controlled extend chain that binds
  the entire anchor and denies replacement outside provisioning and recovery.
  TPM 2.0 Part 3 sections 31.8–31.9 also distinguish orderly counters, which
  can jump at startup after power loss, from an extend index, which binds
  the prior index value and the new data into one digest. Neither operation
  alone supplies the complete driver anchor provider contract.
  Actual TPM transport, key provisioning, secure image staging and physical
  power-loss testing remain open. [TCG TPM 2.0 revision 1.85, Part 3](https://cdn.trustedcomputinggroup.org/production/Trusted_Platform_Module_2_0_Library_Part_3_Commands_Version_185_pub_87a5c10230.pdf)
- Track MMIO, I/O-port, interrupt-vector and DMA-domain claims in a bounded
  exclusive ownership ledger. Bind each DMA domain claim to one exact PCI
  segment/BDF and reject cross-device reuse, a second domain for one device,
  segment mismatches, invalid or overlapping ranges and stale release tokens.
  This is bookkeeping only; callers must serialize access and hardware group
  topology must still be resolved before isolation can be evidenced.
- Parse and report validated ACPI DMAR/IVRS table structure boundaries and
  remapping-unit counts. Firmware table presence is discovery evidence only;
  it does not enable translation, interrupt remapping, or DMA.
- Select a backend family after validating the complete ACPI directory.
  A single DMAR or IVRS table with units selects Intel VT-d or AMD-Vi.
  Missing or empty tables leave selection unavailable. Competing table
  families leave selection ambiguous. Emulator probes also require an exact
  endpoint scope. Boot discovery grants no register or DMA authority.
- Journal successful initialization stages and return a reverse-order rollback
  plan. The plan advances only when the caller records the current action as
  completed; these acknowledgements are policy evidence, not proof that
  hardware rollback completed.
- Keep monitor mode selection separate: the existing display policy supports
  automatic choices and exact manual resolution/refresh overrides from
  verified mode lists. No native driver currently supplies those lists.

## Explicitly disabled

No PCI bus mastering, native device binding, IOMMU MMIO mapping or production
register access, DMA mapping, production signature acceptance, dynamic loading,
interrupt routing, BAR ownership claim from the live PCI scanner, or driver
hardware transaction is enabled here.
ACPI parsing and policy tests are host/pure-code evidence, not physical-device
isolation evidence.

The bounded DMA mapping policy keeps mappings inactive until a caller records
publication invalidation completion. Unmapping revokes policy access
immediately, including cancellation while publication is pending. The slot
and address ranges remain reserved until revocation completion is recorded.
A quarantined device rejects pending publication and still allows revocation.
An exact failed invalidation report permanently quarantines its software
domain and retains the affected range. A revocation retry has a new attempt
identifier. Completions from a failed attempt cannot release the range. The
existing VT-d emulator probe records backend failures and leaves its target
frame reserved on failure.
Mapping leases and completion requests carry a unique ledger instance ID.
Recreating a ledger for the same PCI function and numerical domain ID does
not authorize previous requests. Hardware ID reuse still requires verified
invalidation and quiescence before releasing the prior owner's resources.
This does not allocate translation tables, issue Intel VT-d or
AMD-Vi commands, pin or validate physical frames, or verify a hardware flush.
It is not isolation evidence and must not be used to enable bus mastering.
DMAR discovery now exposes bounded remapping-unit bases, segments, and validated
PCI scope paths; IVRS discovery exposes bounded hardware-block header fields.
These are firmware descriptions only: PCI topology resolution, capability
register validation, translation setup, and hardware invalidation remain absent.

The IOMMU backend foundation validates Intel VT-d version/CAP/ECAP snapshots and
AMD-Vi register-window/version snapshots, and can prepare bounded Intel root,
context, and per-device four-level translation tables from caller-owned frames.
AMD-Vi preparation now includes a physically contiguous, bounded device table
with exact-segment 32-byte DTE construction and a one-page command-ring producer
for device-table invalidation and completion-wait descriptors. The command ring
only prepares entries and checks available space against a caller-supplied
hardware head; it does not publish a tail, access registers, or prove completion.
IVRS inspection decodes bounded select/all/range and alias entries for an exact
requester-ID membership check, rejects malformed or unsupported entries, and
uses the distinct fixed-header lengths for IVHD types 10h, 11h, and 40h.
The opt-in QEMU AMD-Vi flavor scopes the emulated EDU BDF through IVRS, maps
the reported register aperture UC/NX, prepares an isolated EDU DTE and empty
four-level root, submits a device-table invalidation and completion-wait
descriptor, verifies the hardware command head and completion word, and restores
the original disabled control, table-base, head and tail registers. The probe
checks the live direct-map address of each command and table frame. It returns
all four frames to the PMM only after verified register restoration and checks
that the allocation count returns to its starting value. Failed restoration
keeps the frames reserved and fails the boot probe. It never enables PCI bus
mastering or issues device DMA. This feature provides emulator evidence only.

The command-buffer base encodes `log2(number of 16-byte entries)` in bits
59:56. The 4-KiB ring uses an encoding of 8. An earlier low-bit encoding left
QEMU 8.2.2 with a one-entry ring and an unreachable tail at the first
invalidation, matching the timeout in [P0 run 48534853181](https://github.com/fatihcayiroglu/WolfOS/actions/runs/48534853181).
The corrected probe passed locally on QEMU 10.0.13. Both command submissions
completed, the head reached `0x20`, the completion word matched, and the
registers and UC/NX mapping were restored. `make qemu-amdvi-smoke` saves the
guest serial log in `out/wolfos-qemu-amdvi.serial.log` for both outcomes.

It also provides an exclusive, bounded volatile MMIO window over a mapping
installed by a caller. The wrapper validates page alignment, mapping length,
register alignment, and every access boundary; its unsafe constructor requires
a live supervisor-only, non-executable UC mapping with no cacheable or writable
aliases. No production path constructs this window or installs an IOMMU MMIO
mapping. Host tests use aligned RAM as a register mock and are simulated access
tests, not QEMU or physical-device evidence. None of these routines proves that
supplied table addresses match pinned frames, publishes a root pointer, or
issues or verifies invalidations. Fault reports can permanently block further
software mappings for an exact PCI function, but hardware fault records are not
parsed and this policy does not quiesce or reset the device. Production DMA,
bus mastering, and driver binding therefore remain disabled.

The opt-in `qemu-iommu-smoke` flavor uses a QEMU-only EDU PCI device and one
segment-0 Intel DMAR unit whose PCI scopes are checked against the exact EDU
BDF. It installs temporary supervisor-only UC/NX pages for the VT-d and EDU
register windows, reads real emulated version/CAP/ECAP values, and verifies
both mappings are removed. PMM-backed root/context/empty second-level pages
are programmed through RTADDR/SRTP; RTPS, root-address readback, global
context-cache invalidation and ICC completion are checked. It clears and verifies bus mastering on the exact emulated
QEMU standard VGA and ICH9 AHCI functions, then requires all remaining PCI
bus-master bits to be clear before enabling translation. With EDU bus mastering
disabled, the probe installs one PMM-backed read/write leaf and verifies a
domain-selective IOTLB completion before making the policy mapping active.
With both accesses checked against the mapping policy, EDU copies a fixed
16-byte fixture to a separate offset in the same pinned frame through its
local buffer. The guest verifies the bytes, both device completions and
bus-master disable. It clears the exact leaf and verifies another
domain-selective completion before releasing the frame after translation
stops. While translation remains enabled, the probe then retries the exact
previously authorized transfer pair after the revocation: both the stale
read and the stale write must be rejected by the IOMMU hardware itself.
The source and copy regions are inverted first, so a surviving stale read
would load inverted bytes into the EDU buffer and a surviving stale write
would overwrite the inverted copy region with the retained buffer bytes.
The proof requires a real FSTS primary-fault-pending state without
overflow, a present FRCD fault record with the revoked IOVA, the denied-read
reason and read request type, an unchanged inverted copy region, and an
architectural write-one-to-clear of the FRCD Fault bit that returns the
fault status to a clean baseline for the later denied-request stage. The separate denied-request stage enables bus
mastering only for EDU and issues one read from an unmapped IOVA. It
requires the real FSTS/FRCD record to match the EDU SID, IOVA and denied-read
reason for the attempted DMA read, then disables EDU bus mastering before
translation and verifies both are off. A zero-budget timeout is injected with
translation and EDU bus mastering active but before submitting DMA; recovery
verifies bus-master disable precedes translation disable. The bounded hardware
timeout path uses the same fail-closed cleanup, but an emulator-induced
non-completing command is not claimed. This is QEMU device-model evidence, not
physical-device evidence and cannot authorize production DMA.

## Adversarial acceptance

The VT-d host runner requires one complete stale-fault line before cleanup
and programming completion. It checks the address, presence, access type,
requester and reason together. The requester must agree with the programmed
PCI function and the requester encoded in the raw fault record. Duplicated,
embedded or mismatched fields fail the gate.

Host tests cover standard SHA-256 and RFC 8032 Ed25519 vectors, unknown keys,
forged signatures and package bytes, near-match PCI identities, changed
manifest/image digests, each independently missing authorization,
anti-rollback and IOMMU gates, overlapping and overflowing resources,
duplicate claims, stale leases,
invalid interrupt vectors, unauthorized initialization, duplicate init steps
and reverse-order rollback. ACPI tests cover bounded DMAR/IVRS records,
invalid remapping bases, bad address width and truncated records.
AMD-Vi event decoding has host coverage for legacy memory page faults. It
returns requester identity, domain and address from one record. AMD defines
the access and permission bits for present pages, so the decoder reports both
as unknown for a non-present entry. Event collection and post-revocation
AMD-Vi runtime evidence remain open.

Before any driver can bind, provision reviewed signing public keys, populate
the registry from reviewed signed manifests, add persistent anti-rollback
state, implement platform-specific IOMMU and interrupt-remapping setup,
resolve isolation groups, prove all resource claims against live PCI
topology, and add hardware reset/quiescence and completed rollback evidence.
Keep DMA disabled until every gate passes.
