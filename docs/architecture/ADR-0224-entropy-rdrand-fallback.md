# ADR-0224: Fall back from RDSEED to RDRAND when RDSEED runs dry

Status: Proposed (draft PR; host tests and a QEMU proof flavor only; no
physical hardware evidence)

## Context

ADR-0223 seeds the kernel's generator from RDSEED where the CPU has it.
RDSEED can fail to deliver a value (carry clear) when many draws compete
for the hardware's conditioner, as on a busy multi-core machine. ADR-0223
tried 64 times and then gave up, so a CPU that has both instructions could
fail to seed even though RDRAND, fed by the same hardware, had values.

## Decision

- `Cpu::choose` keeps RDSEED as the primary source and, when CPUID also
  reports RDRAND, records RDRAND as the fallback. A CPU with only one of
  the two has no fallback.
- A draw tries the primary its bounded number of times (64 for RDSEED).
  Only if that delivered nothing, it tries the fallback its own bounded
  number of times (10). Each value taken from the fallback is counted.
- Fallback values go through the same health checks as any other draw,
  and are credited the same 32 bits. Nothing outside the CPU's generator
  stands in.
- The virtio-net proof's line becomes `WOLFOS_ENTROPY source=… fallback=…
  self_test=8 seeded_bits=256 fallbacks=N`. The validator requires the
  line to be consistent: RDRAND has no fallback, no fallback draws without
  a fallback, and at most the 16 draws seeding takes. The polling flavor
  (QEMU offers both) must report `source=rdseed fallback=rdrand`; the MSI-X
  flavor (RDRAND alone) must report `source=rdrand fallback=none
  fallbacks=0`. Under TCG, QEMU's RDSEED and RDRAND always deliver, so the
  validator also requires `fallbacks=0` in the polling flavor: a draw taken
  from RDRAND there means the RDSEED path is broken.
- `draw_with`, which executes the instruction, is `unsafe` with the
  contract that CPUID reported it; only `Cpu`, built from CPUID, calls it.

## Evidence

- Host: 13 tests in `entropy.rs`. The new ones cover the choice of primary
  and fallback for each CPUID combination; which instructions a `Cpu` asks,
  in which order, when the primary runs dry and when there is no fallback;
  and `prefer`: the fallback is
  not asked when the primary delivers, its values are counted, nothing is
  counted when both are dry, and a fallback value that repeats the last
  primary value fails the source.
- Validator: 23 tests, with the entropy-line test extended to the new
  fields and their consistency rules.
- QEMU: under TCG, RDSEED never runs dry, so CI shows the fallback named
  and requires `fallbacks=0`. The fallback path itself is shown only by the
  host tests. No physical hardware was used.
- Independent review: no bugs. Its findings (CI accepting fallback draws
  in the polling flavor, `draw_with` safe by convention only, the wiring
  in `Cpu::draw` untested, a missing trade-off below) are addressed.

## Consequences

- A busy machine with both instructions seeds where it used to stop.
- The trade-off: an RDSEED that never delivers no longer stops seeding.
  The generator is then seeded from RDRAND alone, and the only sign is
  `fallbacks=16` on the line.
- The count on the line says how many seeding draws came from RDRAND, so a
  log shows when RDSEED was short.
