# ADR-0363: Up to sixteen CPUs for desktop programs

## Context

The desktop ran programs on the boot processor (BSP) and at most three
application processors (APs) (ADR-0360): `MAX_APS` was 3, and WolfMonitor
showed four processors at most. Machines and emulators with 4, 8 or 16
CPUs left the rest parked.

## Decision

- **Fifteen APs.** `ap_desktop::MAX_APS` is 15, so `CPUS` is 16, the
  same as `desktop_shell::CORES` (a compile-time assertion keeps them
  equal). Every per-CPU structure is sized by it: mailboxes, RSP0 stacks,
  run queues, the current slice, flush and recall state, the watchdog and
  each program's `ran` mask. Limine CPUs beyond sixteen, or any AP whose
  checks fail, stay parked as before.
- **xAPIC only.** Limine's MP request is made without the x2APIC flag
  and an AP whose IA32_APIC_BASE reports x2APIC mode does not come
  online. With xAPIC, APIC ids up to 254 are addressed by the existing
  `ipi_layout` encoding; the sixteen CPUs QEMU's q35 gives use ids 0 to
  15. Machines that need x2APIC to address their CPUs keep the extra ones
  parked: a safe fallback, not support.
- **What is present.** `ap_desktop::present()` is the CPU count Limine
  gave; WolfMonitor and `smp` show only those.

## Evidence

`scripts/qemu_desktop_smp_smoke.py` (`make desktop-smp-smoke`) boots the
normal ISO with `-smp 1, 2, 4, 8, 16` and requires
`WOLFOS_SMP_DESKTOP_PREPARED ok=1 cpus=N aps=N-1` and every AP online,
programs spread over distinct APs and every frame returned. Emulator
evidence only (QEMU TCG); no physical-hardware run.

## Consequences

Left for later: x2APIC, and more than sixteen CPUs.
