# ADR-0365: CPU affinity for desktop programs

## Context

A program ran wherever placement and the balancer put it; nothing let a
user or the program itself keep it to some CPUs.

## Decision

- **A mask per program.** `Info.affinity` holds a bit per CPU (bit 0 is
  the BSP); a new program may run on all of them (`ALL_CPUS`).
- **The scheduler obeys it.** Placement, the balancer and the next slice
  on each CPU (`step` on the BSP, `order_slot` on an AP) consider only
  CPUs the mask allows. A program whose CPU is no longer allowed is moved
  on the next pass to the least loaded allowed CPU; if it is running there
  it is called back first (`why=affinity`).
- **Who may set it.** From the desktop, `taskset PID MASK` (decimal or
  0x hex) and `KernelProcs::set_affinity`, logged as
  `WOLFOS_APP_AFFINITY pid= mask=`. A program may read and set only its
  own: `SYS_AFFINITY_GET` (60), `SYS_AFFINITY_SET` (61) with another pid
  returns EACCES, and a mask that allows no CPU that runs programs
  returns EINVAL. `SYS_CPU` (62) returns the CPU the call came from.
- **SDKs.** C: `wolf_affinity()`, `wolf_set_affinity(mask)`, `wolf_cpu()`;
  Rust: `affinity()`, `set_affinity(mask)`, `cpu()`; the assembly
  include names the three calls.

## Evidence

Shell and SDK host tests; in QEMU `taskset 1 0x4` on a running spin
calls it back from its AP by IPI, moves it to CPU 2, and it ends there;
`taskset` on a running simd moves it to the BSP in mid-run with its
registers intact.

## Consequences

The mask is a policy for the scheduler, not a security boundary: any
CPU may still serve the program's system calls through the BSP.
