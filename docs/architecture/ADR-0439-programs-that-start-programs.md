# ADR-0439: Programs that start programs

## Context

Only the person at the terminal could start a program, wait for it or end it.
A program could not run another one, so there could be no launcher, build tool
or test runner outside the kernel.

## Decision

- Three calls. SPAWN takes a command: a program and its arguments, each ended by
  a NUL. WAIT gives a child's pid and exit status, once, and may wait up to 10 s
  for it. KILL ends a child. Only a child's parent can wait for it or end it.
- A program starts what the person could start by name: a built-in program, or
  an installed one, `apps/NAME.elf`. Files elsewhere are refused with -EACCES. A
  program may write files in its own folder, and a program's name decides which
  folder it may write in, so starting its own files would let it into another
  program's folder.
- A child inherits no right: no microphone or network consent, no open file.
  It gets its parent's priority and CPUs, so starting a child wins no more of
  the CPU than the person allowed.
- A confined program (ADR-0417) starts none: a child would not be confined.
- A program has at most four children, counting ended ones it has not waited
  for, and SPAWN leaves two process slots to the person's own `run`.
- When a parent ends, its children go on, as with `run NAME &`.
- The rules are a pure model, `wolfos_model::process_calls`; the desktop serves
  the calls between slices like the others. C has `wolf_spawn`, `wolf_wait` and
  `wolf_kill`; Rust has `Child` and `wait_any`.

## Evidence

Host tests cover each rule. `make desktop-session-smoke` runs `family` in QEMU:
it starts eight programs, one of them installed, reads how each ended, ends five
of them, and is refused what the rules refuse. The log shows each child's
parent and that every frame came back.

## Limits

- A child's output goes to the terminal; a parent cannot read it. Programs that
  work together use ports and shared memory.
- There can be eight processes in all.
- QEMU evidence only.
