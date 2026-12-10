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

The initial #373 head omitted #366. Merge `8e83f5b` restores its exact commit
and both the AMD-Vi frame reclamation and host acceptance check. The repaired
tree showed `released=4 pmm_restored=1` during the local AMD-Vi QEMU boot.

The VT-d parser verifies one complete fault line. Its raw record and decoded
address, requester, reason and access type must agree. The requester must match
the programmed PCI function. The host suite covers mismatches, duplicated
markers and unrelated diagnostic text.

## Scope and next acceptance

- ACPI selection waits for the complete firmware directory. An empty or missing
  family leaves the backend unavailable. Competing families leave it ambiguous.
- The AMD-Vi legacy fault decoder is host-tested. Event-log collection and
  post-revocation runtime evidence are pending for AMD-Vi. Intel and AMD physical
  hardware acceptance and production DMA remain pending.
- Production driver binding still requires persistent release-sequence
  authorization backed by an authenticated monotonic platform provider. Signed
  package preflight is already in place.
- QEMU 10.0.13 TCG applies its fault classification when pushing the flags for
  external interrupts. The Ring3 guard rejects the resulting resume flag. The
  six affected fixtures pass on CI QEMU 8.2.2. Kernel flag checks remain intact.
- Windows `curve25519-dalek` compiler crash triage still needs the original
  compiler version and crash report. Linux CI provides ELF and QEMU evidence,
  and Linux kernel type-checking is a separate result.
- Integration preparation preserves the original branch history. Exact-head
  checks and human review remain prerequisites for integration.
