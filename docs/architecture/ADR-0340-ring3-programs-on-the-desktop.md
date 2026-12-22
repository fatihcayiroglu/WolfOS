# ADR-0340: Ring 3 programs on the desktop

## Context

WolfOS has run ELF programs at CPL3 since the early P2 work: a strict
ELF64 preflight, a counted launch transaction (`ElfLaunch`) that leases
exactly the frames an image needs, stages its PT_LOAD pages, builds and
audits its page tables and publishes an `ActiveAddressSpace` owner before
any CPU loads the root, a kernel half grafted without user access, a DPL3
INT 0x80 gate with a full 15-register frame, CPL3 fault retirement and
leak-free reclamation (ADR-0025 to ADR-0062, ADR-0107 to ADR-0110,
ADR-0230 to ADR-0235). All of it lived only in separate QEMU acceptance
flavors that end the boot. The normal boot's desktop ran every
application inside the kernel, and its GDT had no user segments, its TSS
no RSP0 and its IDT no INT 0x80 gate.

Reviewed for this decision:

- The launch path (`elf64_preflight`, `elf64_page_image`,
  `user_elf_launch_layout`, `user_elf_page_tables`,
  `elf_launch_transaction`, `active_address_space`,
  `kernel_half_shadow`) is general enough for any static image with up to
  three PT_LOAD pages in one page directory. It is reused unchanged.
- The smoke runners themselves are terminal: every exit ends in
  `qemu_exit_success` or a halt, so the kernel never continued after a
  program. A desktop needs a way back.
- Preemption of Ring 3 exists only in the timer smokes; the desktop has
  no scheduler, so a program that never makes a system call cannot be
  stopped yet.
- Image trust: no signing key is configured (TRUSTED_IMAGE_KEYS is empty),
  so only images built with the kernel can be offered.

## Decision

- The normal boot (`wolfos_desktop`) now loads two user segments, a
  16 KiB TSS.RSP0 stack with its canary, and the DPL3 INT 0x80 gate
  (`user_syscall_entry`), exactly as the Ring 3 flavors do. Every other
  vector stays DPL0.
- `user_app` runs one program at a time on the boot CPU, interrupts off,
  with the counted launch transaction: plan, lease, zero, stage, build and
  audit the tables, audit every LOAD byte and the zeroed stack, graft and
  audit the kernel half, check the Ring 3 entry contract, publish the
  owner, reserve CPU 0, load CR3, confirm it and check the lease and the
  supervisor root. `wolfos_app_enter` saves the kernel's callee-saved
  registers and stack pointer, clears every GPR and IRETQs to CPL3 with
  RFLAGS = 0x2.
- A program ends by EXIT_STATUS, by a divide error, invalid opcode,
  general protection fault or page fault taken at CPL3, by a trap frame
  that is not its own, or by passing 4096 system calls. Each end loads the
  boot CR3 first and then `wolfos_app_resume` returns from
  `wolfos_app_enter`; SS, DS and ES are reloaded. Only then is the owner
  retired (begin, quiescent acknowledgement on the boot CR3, finish,
  phase Retired, no saved contexts) and reclaimed; the PMM count must
  equal its value before the launch, or the run reports a leak. A failed
  retirement keeps the frames rather than freeing frames in use.
- The ABI is the existing teaching ABI (`user_syscall_abi`): WOLFOS_ID,
  U32_ADD, PUTC of printable ASCII or newline, EXIT_ZERO and EXIT_STATUS.
  PUTC bytes go to a 256-byte buffer the shell prints after the run.
- Two programs are assembled and linked by build.rs in the normal flavor
  (user/apps/hello.S, user/apps/fault.S, linked with user/hello.ld):
  `hello` checks the ID and addition calls and prints a greeting from its
  own data page; `fault` prints a line and reads the first byte of the
  kernel half, which CPL3 cannot touch.
- WolfShell: `run` lists the programs, `run NAME` starts one (no prefix
  matches) and the prompt waits for the run; the shell then prints the
  output, how it ended (status, or the exception and RIP) and the pid,
  system calls and frames freed. WolfMonitor counts runs and shows the
  last one. The serial log gets `WOLFOS_APP_EXIT`, `WOLFOS_APP_FAULT` or
  `WOLFOS_APP_REFUSED`.
- The parts of the launch modules the desktop does not use (saved
  resumable contexts, cross-CPU TLB rounds, the one-PT/two-PT fixed
  planners, single-page materialisation, frame adoption, interruptible
  entry) are compiled only in the flavors that use them, so the normal
  build gains no unused code and no hidden warnings.

## Consequences

- WolfOS's normal boot runs real user programs at CPL3, isolated by their
  own page tables, and survives their faults. The QEMU desktop session
  smoke runs both programs and checks the exits, the fault and the frame
  accounting.
- Not yet: preemption or a watchdog for a program that loops without
  system calls, more than one program at a time, programs loaded from
  WolfFS or signed images, a file, window or input API, and SYSCALL/SYSRET.
  These are the next steps, in that order of priority.
- Evidence is from QEMU only; nothing here has run on physical hardware.
