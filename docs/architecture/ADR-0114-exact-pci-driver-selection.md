# ADR-0114: Exact PCI identity capture and fail-closed driver selection

Status: discovery-to-selection wiring implemented; production registry empty;
no driver is authorized or bound by selection.

## Decision

- PCI discovery records, for every display-class function, the complete
  selection-grade identity tuple: vendor/device (config offset 0x00),
  revision/class/subclass/programming-interface (offset 0x08) and
  subsystem vendor/device (offset 0x2C). Subsystem and revision were
  previously never captured, so the exact-tuple match required by ADR-0112
  could not be fed real discovery data. The subsystem read is one extra
  read-only config dword per display function; discovery still writes no
  device configuration register for identification.
- At most four identities are retained (`MAX_DISPLAY_IDENTITIES`) in the
  shared `DisplayIdentitySlots` store. Every display function is counted;
  identities beyond the bound are counted but not stored. The boot path
  reports `selection=incomplete_enumeration` BEFORE any per-device
  selection line, and every per-device line carries
  `enumeration=complete|incomplete`: a future loader must require
  `enumeration=complete` and must never key on a per-device `selected`
  from an incomplete enumeration. Completeness here proves only that the
  retention bound was not exceeded, not that discovery enumerated every
  function on the bus. Per-device selection is exact matching, so an
  incomplete enumeration never upgrades to a guess about unstored
  devices.
- `select_driver` in `driver_security` returns exactly one of
  `no_trusted_driver`, `ambiguous_registry` or `selected`. Selection
  requires a well-formed vendor ID and a unique match on the full tuple
  from an eligible entry. Eligible means the same entry rules
  `verify_package_integrity` enforces: non-zero driver ID, ABI version,
  signing-key ID and release sequence, a well-formed hardware vendor ID,
  non-zero image and manifest digests, and the pinned manifest digest
  equal to the manifest's own digest. Registry order never changes the
  result; duplicate eligible exact matches are ambiguous and fail closed.
- `authorize_selected_driver` builds the authorization evidence internally
  from a real unique selection plus caller-obtained integrity, signature,
  release-sequence, resource-ownership and DMA-isolation evidence. The
  exact-registry-match gate cannot be asserted independently of the
  registry, and its `SelectedDriver` result has private fields with
  accessors (mirroring `VerifiedDriverPackage`), so authorization cannot
  be fabricated by struct literal. The bare evidence booleans are a
  staging API only: a future loader caller must pass evidence bound to
  the selected entry (a `VerifiedDriverPackage` plus the persistent
  release anchor), never asserted flags. Authorization remains policy
  only: `native_binding_available()` stays false, the production
  trusted-driver and signing-key registries stay empty, and the boot path
  reports `native_binding=0` for every selection. The Limine framebuffer
  remains the only display backend.
- Known limitation: PCI configuration IDs are unauthenticated. A device
  can clone a trusted exact tuple, and two functions with identical
  tuples would both report `selected`. Against the empty registry with
  binding disabled this affects only log labels today; tuple matching
  alone must never become the binding authority without device
  authentication evidence.
- Vendor families (Intel 0x8086, AMD 0x1002, NVIDIA 0x10de) are classified
  for diagnostics by `display_driver_policy`, but no vendor device ID is
  claimed as supported by this decision. Host tests use exact-tuple
  fixtures per family; fixtures are not a support list and not evidence
  any physical GPU works.

## Evidence

- Host: `cargo test --bin driver-security-tests --target <rustc host>`
  (the form `make test` uses; `.cargo/config.toml` pins the freestanding
  default target, which has no std test harness) covers config-word
  decoding, per-family unique selection, all-eight-field near-miss
  rejection, ambiguity in both orders, scalar/digest/pin ineligible-entry
  invisibility, malformed-vendor matching entries, identity-slot
  retention overflow, and every authorization gate denying independently.
- Boot: QEMU `WOLFOS_GPU_IDENTITY` and `WOLFOS_DRIVER_SELECTION` serial
  lines show the captured tuple and `selection=no_trusted_driver
  native_binding=0` against the empty production registry. This is
  emulator evidence for discovery/selection plumbing only; it is not
  physical GPU, monitor, IOMMU or driver-binding evidence.

## Deferred

- Provisioned signing keys and trusted-driver entries, a persistent
  anti-rollback anchor provider, a DMA-isolation evidence producer from
  the detected IOMMU backend, and a signed loader lifecycle. Until those
  exist, selection can identify a candidate but nothing may bind.
- Raising the retained-identity bound is a policy decision tied to
  multi-monitor enumeration evidence, not a silent capacity bump.
