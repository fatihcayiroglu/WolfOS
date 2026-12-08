# ADR-0112: Fail-closed driver trust and IOMMU foundations

Status: policy and ACPI discovery foundations implemented; no native driver
is authorized or bound.

## Decision

- Select drivers only by an exact PCI identity tuple: vendor/device,
  subsystem vendor/device, revision, class, subclass and programming
  interface. The production trusted-driver registry is empty.
- Compute manifest and complete-image SHA-256 directly from package bytes with
  the RustCrypto `sha2` implementation. The fixed-width canonical manifest
  encoding excludes its own digest and includes the expected image digest.
  Package verification is not wired into the boot path; digest equality alone
  is not a signature check.
- Deny native driver binding unless exact registry selection, manifest and
  image integrity, signature verification, exclusive resources and all DMA
  isolation gates are evidenced. The boot path still reports native binding
  and DMA disabled, independent of PCI discovery. Gate evidence fields are
  private and have no production constructor until their verifier/backends
  exist.
- Track MMIO, I/O-port, interrupt-vector and DMA-domain claims in a bounded
  exclusive ownership ledger. Reject invalid or overlapping ranges and stale
  release tokens. Callers must serialize ledger access.
- Parse and report validated ACPI DMAR/IVRS table structure boundaries and
  remapping-unit counts. Firmware table presence is discovery evidence only;
  it does not enable translation, interrupt remapping, or DMA.
- Journal successful initialization stages and return rollback actions in
  reverse order. A returned action list is not proof that hardware rollback
  completed.
- Keep monitor mode selection separate: the existing display policy supports
  automatic choices and exact manual resolution/refresh overrides from
  verified mode lists. No native driver currently supplies those lists.

## Explicitly disabled

No PCI bus mastering, native device binding, IOMMU register access, DMA mapping,
signature acceptance, dynamic loading, interrupt routing, BAR ownership claim
from the live PCI scanner, or driver hardware transaction is enabled here.
ACPI parsing and policy tests are host/pure-code evidence, not physical-device
isolation evidence.

## Adversarial acceptance

Host tests cover standard SHA-256 vectors, forged package bytes, near-match
PCI identities, changed manifest/image digests, each independently missing
authorization and IOMMU gate, overlapping and overflowing resources,
duplicate claims, stale leases, invalid interrupt vectors, unauthorized
initialization, duplicate init steps and reverse-order rollback. ACPI tests
cover bounded DMAR/IVRS records, invalid remapping bases, bad address width
and truncated records.

Before any driver can bind, add an audited signature/digest verifier, populate
the registry from reviewed signed manifests, implement platform-specific
IOMMU and interrupt-remapping setup, resolve isolation groups, prove all
resource claims against live PCI topology, and add hardware reset/quiescence
and completed rollback evidence. Keep DMA disabled until every gate passes.
