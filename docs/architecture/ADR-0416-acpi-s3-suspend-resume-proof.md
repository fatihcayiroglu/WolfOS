# ADR-0416: ACPI S3 suspend and resume proof

WolfOS could power off (S5, ADR-0191 FADT parsing) and reset, but could not
sleep. This ADR adds the S3 path as a QEMU-only proof flavor
(`acpi-s3-smoke`), not as a production suspend feature.

## Decision

- `acpi_power.rs` reads the DSDT `\_S3` package with the same bounded
  reader as `\_S5` (now a shared `find_sleep_state`), the FADT
  FIRMWARE_CTRL/X_FIRMWARE_CTRL and PM1a event block, and the FACS
  (signature, length >= 64, version, waking vectors). Field offsets come
  from the ACPI specification's FADT and FACS tables. The X FACS address
  wins when both are set, as the specification says. The real-mode waking
  vector must be a nonzero page below 1 MiB.
- `acpi_s3_smoke.rs` takes a trampoline frame below 1 MiB and page tables
  below 4 GiB, writes a real-mode trampoline (16-bit to 32-bit PAE to
  64-bit long mode) and points the FACS waking vector at it (the 64-bit X
  vector is cleared so firmware uses the real-mode one). It saves CR0, CR3,
  CR4, EFER, PAT, XCR0, STAR/LSTAR/SFMASK, FS/GS/KernelGS bases, the APIC
  base, GDTR, IDTR, selectors and the callee-saved registers, clears
  WAK_STS, flushes caches, and writes SLP_TYP then SLP_EN.
- On wake it restores those registers, reloads the TSS (clearing its busy
  bit) and returns into the saved stack. FS and GS are loaded with the
  null selector; their bases come from the restored MSRs.
- Devices come back reset and firmware restores none of their
  configuration. The proof saves, for every bus-0 type-0 PCI function, its
  BARs, interrupt line and command word, and for the ICH9 LPC bridge
  (8086:2918) PMBASE and ACPI_CNTL (ICH9 datasheet, D31:F0 40h and 44h).
  Without them the PM1 block does not decode after wake and reads all
  ones. They are written back (BARs before the command word) and read
  back. Bridges are counted and left alone.
- The proof then checks: it resumed on its saved stack, the PCI and LPC
  values read back, the PM1 status decodes and shows WAK_STS, a 512-word
  RAM pattern is intact, every saved register equals its value before
  the sleep, and a breakpoint is handled through the restored IDT. It
  restores the FACS vector, releases its frames and powers off through S5.
- `scripts/acpi_s3_smoke.py` boots q35 with `ICH9-LPC.disable_s3=0`, wakes
  the VM over QMP only after QEMU reports SUSPEND, and requires one
  SUSPEND, one WAKEUP, one guest-shutdown, no RESET and exit code 0. A
  second boot with `disable_s3=1` has no `\_S3`; the kernel must refuse
  with `no_s3` and never write a sleep command. 10 validator tests cover
  each check failing, a bad vector, all-ones PM1 status and event order.

## Limits

- QEMU emulation only (CI QEMU 8.2.2, q35, one CPU). Not tested on physical
  hardware; not a supported suspend feature.
- Only the BSP sleeps, with interrupts disabled. Application processors,
  the local APIC and I/O APIC, timers, and each device's own registers
  (NVMe, xHCI, display, network) are not restored here. A production
  suspend needs each driver to quiesce before and re-initialize after,
  with its own evidence.
- The PCI restore covers bus 0 only and the ICH9 LPC PM registers only;
  PIIX4 (`pc`) and other chipsets are refused (`no_ich9_lpc_for_pm1`)
  rather than guessed.
- S4 (hibernate) is not covered.
