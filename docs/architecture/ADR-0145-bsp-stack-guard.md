# ADR-0145: A guarded WolfOS stack for the bootstrap processor

Status: Proposed (draft PR, stacked on ADR-0144)

## Context

ADR-0138 and ADR-0139 put a guard page under every AP stack and proved
in QEMU that an AP overflow faults into it. The BSP still ran all of
`kmain` on the Limine bootstrap stack, which has no guard: an overflow
there writes silently into whatever lies below.

## Decision

- `bsp_stack` owns a 128 KiB stack in kernel BSS, directly above a
  page-aligned 4 KiB guard page (compile-time layout asserts, as for the
  AP slots). Limine's default BSP stack is 64 KiB, so the new stack is
  not smaller.
- In `kmain`, right after `interrupts::initialize` (IDT and the #DF IST
  stack live, IF=0, no AP started), the BSP removes the guard page's
  4 KiB leaf from the active page tables with the same checked code the
  AP guards use (`ap_stack::guard_below_stack`; huge leaves are refused,
  not split; a readback confirms the guard is gone and the stack still
  maps), writes a canary at the stack bottom, and moves onto the stack
  through a never-returning switch into `kmain_on_guarded_stack`.
- The rest of `kmain` runs there. It first checks RSP is inside the new
  stack and the canary is intact, then prints
  `WOLFOS_BSP_STACK_GUARD guarded=1 first_refusal=none stack_kib=128
  guard_kib=4 hhdm_alias=unguarded`, which the default smoke requires.
  If the guard is refused, the BSP still moves to the larger stack and
  the line says why.
- New smoke `bsp-stack-guard-overflow-smoke`: the BSP pushes from 16
  bytes above its stack bottom. The #PF frame cannot be pushed onto the
  guard, so the CPU raises #DF on the IST stack. The handler checks
  error code 0, CR2 inside the guard, the saved RSP within 16 bytes of
  the bottom and its own RSP inside the IST stack, prints
  `WOLFOS_BSP_STACK_OVERFLOW_OK …` and exits QEMU. The script requires
  exactly one such line after the guard line, exit code 33, and no
  failure, #DF-log or panic line.

## Evidence

- Kernel builds: warnings unchanged for default (363), VT-d smoke (294),
  AMD-Vi smoke (296), AP overflow smoke (294), exception smoke (295) and
  P2 handoff smoke (376); the new smoke flavour builds.
- `make test` passes, including the new script tests; dropping the
  script's ordering check or its push-alignment check fails a test.
- Host tests: 207 pass. The QEMU proof is the CI run on the PR.

## Limits

- The Limine HHDM alias of the same physical frames stays mapped and
  writable; only the address the BSP uses as RSP is guarded.
- Code before the switch (serial init, CPU identity, IDT setup, the
  exception and ring-prep smokes) still runs on the Limine stack.
- QEMU only; no physical-hardware claim.
