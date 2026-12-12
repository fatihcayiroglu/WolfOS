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
