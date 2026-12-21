#!/usr/bin/env python3
"""Boot a VM ISO and assert observable early kernel milestones."""
from __future__ import annotations
import pathlib
import subprocess
import sys
import tempfile
from display_driver_evidence import validate_display_evidence
from pmm_audit_evidence import validate_pmm_audit
from acpi_fadt_evidence import validate_fadt_evidence
from hhdm_stack_alias_evidence import validate_hhdm_stack_alias_evidence
from driver_admission_evidence import validate_admission_evidence

# q35 host bridge and the -vga std adapter: both must reach the admission pass.
ADMISSION_REQUIRED_IDS = ("8086:29c0", "1234:1111")

MARKERS = (
    "WOLFOS: Rust kernel entered",
    "WOLFOS_LIMINE_OK",
    "WOLFOS_CPU_OK",
    "WOLFOS_GDT_OK",
    "WOLFOS_IDT_OK",
    "WOLFOS_BSP_IST_GUARD guarded=1 first_refusal=none ist_kib=20 guard_kib=4 hhdm_alias=unguarded",
    "WOLFOS_BSP_STACK_GUARD guarded=1 first_refusal=none stack_kib=128 guard_kib=4 hhdm_alias=unguarded",
    "WOLFOS_EXCEPTION_BP vector=3",
    "WOLFOS_BREAKPOINT_RETURN_OK",
    "WOLFOS_MEMMAP_OK",
    "WOLFOS_PMM_OK",
    "WOLFOS_PMM_TEST_OK iterations=10000 unique=128",
    "WOLFOS_PMM_DYNAMIC_OK",
    "WOLFOS_GPU_DETECTED",
    "WOLFOS_GPU_MODEL",
    "WOLFOS_PCI_OK",
    "WOLFOS_PCI_TEST_OK",
    "WOLFOS_ACPI_RSDP_OK",
    "WOLFOS_ACPI_ROOT_OK",
    "WOLFOS_ACPI_MADT_OK",
    "WOLFOS_IOMMU_DETECT backend=unavailable declared=0 verified=0 rejected=0 firmware_enabled=0 ready=0 reason=no_iommu_units iommu_enabled=0 dma=0",
    "WOLFOS_IOAPIC_OVERRIDE source=0 gsi=2 polarity=bus trigger=bus",
    "WOLFOS_IOAPIC_OVERRIDE source=9 gsi=9 polarity=high trigger=level",
    "WOLFOS_IOAPIC_UNIT_OK index=0 id=0 register_id=0 base=0xfec00000 gsi_base=0 version=0x20 entries=24 masked=24 uc=1 unmapped=1 routing=0",
    "WOLFOS_IOAPIC_TOPOLOGY declared=1 verified=1 rejected=0 gsis=24 masked=24 firmware_unmasked=0 overrides=5 legacy_routed=15 legacy_aliased=1 ready=1 reason=ok routing=0",
    "WOLFOS_PAGING_MAP_OK",
    "WOLFOS_PAGING_UNMAP_OK",
    "WOLFOS_FB_TEXT_OK glyph_pixels=",
    "WOLFOS_FB_CONSOLE_OK cols=",
    "WOLFOS_FRAMEBUFFER_OK",
    "WOLFOS_SMP_APS_OK total=1",
    "WOLFOS_LAPIC_MMIO_OK",
    "WOLFOS_LAPIC_ID_OK cpus=1 verified=1",
    "WOLFOS_SMP_CTX_OK cpus=1 active=1 threads=2 switches=12 yields=3 blocked=1 woken=1 finished=2 stack_kib=8 bank_kib=4096",
    "WOLFOS_AP_STACK_GUARD slots=0 guarded=0 refused=0 first_refusal=none guard_kib=4 hhdm_alias=unguarded",
    "WOLFOS_AP_IST_GUARD slots=0 guarded=0 refused=0 first_refusal=none ist_kib=20 guard_kib=4 hhdm_alias=unguarded",
    "WOLFOS_SMP_STACK_OK total=1 switched=0 stack_kib=32",
    "WOLFOS_SMP_WORK_OK total=1 workers=0 rounds=32768",
    "WOLFOS_SCHED_OK tasks=512 cpus=1 active=1 bsp_jobs=512 ap_jobs=0",
    "WOLFOS_THREADS_OK threads=256 cpus=1 active=1 yielded=512 blocked=256 woken=256 finished=256",
    "WOLFOS_CONTEXT_OK tasks=2 switches=7 events=6 stacks_kib=16",
    "WOLFOS_KTHREAD_OK threads=3 dispatches=9 switches=18 yields=5 blocked=1 woken=1 finished=3 stack_kib=16",
    "WOLFOS_CTX_BATCH_OK threads=256 dispatches=1024 switches=2048 yields=767 blocked=1 woken=1 finished=256 stack_kib=16 bank_kib=4096",
    "WOLFOS_SMP_AP_IDT_OK total=1 ap_idts=0 ap_bp_returns=0",
    "WOLFOS_SMP_PERCPU_OK total=1 ap_tables=0",
    "WOLFOS_BOOT_OK",
)

# Lines that must never appear in a normal QEMU boot.
FORBIDDEN = (
    "WOLFOS_IOAPIC_UNIT_REJECT",
    "WOLFOS_IOAPIC_UNIT_REGS",
    "WOLFOS_IOAPIC_ERROR",
)

def main() -> int:
    if len(sys.argv) not in (2, 3) or (len(sys.argv) == 3 and sys.argv[2] != "--console-scroll"):
        print("usage: smoke.py path/to/wolfos-smoke.iso [--console-scroll]")
        return 2
    iso = pathlib.Path(sys.argv[1]).resolve()
    if not iso.is_file():
        print(f"ERROR: ISO not found: {iso}")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-smoke-") as tmp:
        log = pathlib.Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-vga", "std",
            "-cdrom", str(iso), "-boot", "d",
            "-serial", f"file:{log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            run = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=45, check=False)
        except subprocess.TimeoutExpired:
            print("FAIL: QEMU did not reach smoke-exit in 45 seconds")
            if log.exists():
                print(log.read_text(errors="replace"))
            return 1
        except FileNotFoundError:
            print("FAIL: qemu-system-x86_64 missing")
            return 2
        output = log.read_text(errors="replace") if log.exists() else ""
        print(output)
        markers = MARKERS + (("WOLFOS_FB_CONSOLE_SCROLL_OK rows=2 scrolls=1 pixels=verified",) if len(sys.argv) == 3 else ())
        missing = [marker for marker in markers if marker not in output]
        if missing:
            print(f"FAIL: missing boot markers: {missing}")
            print(run.stderr.decode(errors="replace"))
            return 1
        pmm_problem = validate_pmm_audit(output)
        if pmm_problem is not None:
            print(f"FAIL: allocator bitmap audit: {pmm_problem}")
            return 1
        fadt_problem = validate_fadt_evidence(output)
        if fadt_problem is not None:
            print(f"FAIL: FADT / PM timer evidence: {fadt_problem}")
            return 1
        alias_problem = validate_hhdm_stack_alias_evidence(output)
        if alias_problem is not None:
            print(f"FAIL: HHDM stack alias evidence: {alias_problem}")
            return 1
        present = [marker for marker in FORBIDDEN if marker in output]
        if present:
            print(f"FAIL: unexpected boot markers: {present}")
            return 1
        if not validate_display_evidence(output):
            print("FAIL: display policy evidence missing or invalid")
            return 1
        admission_problem = validate_admission_evidence(output, ADMISSION_REQUIRED_IDS)
        if admission_problem:
            print(f"FAIL: driver admission evidence: {admission_problem}")
            return 1
        if run.returncode != 33:
            print(f"FAIL: expected QEMU debug-exit 33, got {run.returncode}")
            print(run.stderr.decode(errors="replace"))
            return 1
        print("PASS: WolfOS kernel booted, read memory map, and accessed framebuffer")
        return 0

if __name__ == "__main__":
    sys.exit(main())
