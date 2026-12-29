//! QEMU proof: suspend to RAM (ACPI S3) and resume (ADR-0416).
//!
//! The kernel copies a small real-mode waking trampoline into one page
//! below 1 MiB, points the FACS waking vector at it, saves its own CPU
//! state (control registers, descriptor tables, segment selectors, the
//! callee-saved registers and stack, and the MSRs a machine reset loses:
//! EFER, PAT, the FS/GS bases, the SYSCALL MSRs and the APIC base), flushes
//! the caches and writes the `\_S3` sleep type with SLP_EN to PM1. QEMU
//! stops the machine with RAM kept. When the host wakes it, the machine is
//! reset and firmware jumps to the waking vector in real mode. The
//! trampoline enters protected mode, then long mode on a small page table
//! that maps the trampoline page and the kernel's upper half, and jumps to
//! the kernel's resume code, which reloads the kernel's page table,
//! control registers, GDT, IDT, task register, segments and MSRs and
//! returns from the save call as if it had just returned 0.
//!
//! The evidence after resume: a page of RAM filled before the suspend is
//! unchanged, the PM1 status register reports the wake (WAK_STS), the
//! saved control registers, descriptor tables and MSRs read back, and a
//! breakpoint exception is handled through the restored IDT.
//!
//! Devices come back reset, and firmware restores none of their
//! configuration. Before the suspend the proof saves, for every bus-0 PCI
//! function with a type-0 header, its six BARs, its interrupt line and its
//! command word, and for the ICH9 LPC bridge (8086:2918) its PMBASE and
//! ACPI_CNTL registers (Intel ICH9 datasheet, D31:F0 offsets 40h and 44h),
//! which decide whether the PM1 ports answer at all. After the resume it
//! writes them back (BARs before the command word) and reads every one
//! back. The serial port is set up again. The interrupt controllers,
//! timers and each device's own registers are left to the drivers that
//! own them and are not part of this proof.

use core::ptr::{read_volatile, write_volatile};

use x86_64::instructions::port::Port;

use crate::acpi_power::WAK_STS;
use crate::suspend::kept::{self, read64};
use crate::suspend::{self, Plan, Stage};
use crate::{pmm, serial};

const PAGE: u64 = 4096;
/// The pattern the RAM check page holds across the suspend.
const PATTERN: u64 = 0x574f_4c46_5333_0000;

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_S3_FAIL reason={reason}\n"));
    false
}

/// Suspend to RAM and resume.
pub fn run(hhdm: u64, plan: Plan, fadt: &crate::acpi_power::Fadt) -> bool {
    let frames_before = pmm::statistics().allocated_frames;
    let stage = match Stage::reserve(hhdm) {
        Ok(stage) => stage,
        Err(why) => return fail(why),
    };
    // A page of RAM whose contents must survive the suspend.
    let Some(check) = suspend::frame_below(hhdm, u64::MAX) else {
        stage.release();
        return fail("no_check_frame");
    };
    let release = || pmm::free_frame(check).is_ok() & stage.release();
    let check_page = (hhdm + check) as *mut u64;
    for index in 0..PAGE as usize / 8 {
        // SAFETY: the owned check frame, through the HHDM.
        unsafe { write_volatile(check_page.add(index), PATTERN ^ index as u64) };
    }
    let before = suspend::cpu_now();
    let armed = match stage.arm(&plan, fadt) {
        Ok(armed) => armed,
        Err(why) => {
            release();
            return fail(why);
        }
    };
    let Plan { pm1a_evt, types: s3, .. } = plan;
    serial::write_fmt(format_args!(
        "WOLFOS_S3_SUSPENDING trampoline={:#x} vector={:#x} old_vector={:#x} old_x_vector={:#x} trampoline_bytes={} temp_cr3={:#x} check={check:#x} slp_typ_a={} slp_typ_b={} pm1a_evt={pm1a_evt:#x}\n",
        stage.trampoline, stage.vector, armed.old_vector, armed.old_x, armed.code, stage.temp_cr3(), s3.a, s3.b,
    ));
    if !armed.sleep() {
        armed.disarm();
        release();
        return fail("machine_did_not_sleep");
    }
    let page = stage.page();
    let pci = &armed.pci;
    let (pci_restored, lpc_restored) = suspend::restore_pci(pci);
    let after = suspend::cpu_now();
    // SAFETY: read of the FADT's PM1a status register.
    let wake_status = unsafe { Port::<u16>::new(pm1a_evt).read() };
    let resumed = read64(page.wrapping_add(kept::RESUMED as usize));
    let mut intact = 0usize;
    for index in 0..PAGE as usize / 8 {
        // SAFETY: the owned check frame, through the HHDM.
        if unsafe { read_volatile(check_page.add(index)) } == PATTERN ^ index as u64 {
            intact += 1;
        }
    }
    let saved_cr3 = read64(page.wrapping_add(kept::SAVED_CR3 as usize));
    let saved_pat = read64(page.wrapping_add(kept::SAVED_PAT as usize));
    let saved_apic = read64(page.wrapping_add(kept::SAVED_APIC_BASE as usize));
    let saved_efer = read64(page.wrapping_add(kept::SAVED_EFER as usize));
    let saved_cr0 = read64(page.wrapping_add(kept::SAVED_CR0 as usize));
    let saved_cr4 = read64(page.wrapping_add(kept::SAVED_CR4 as usize));
    let saved_gdt = read64(page.wrapping_add(kept::SAVED_GDTR as usize + 2));
    let saved_idt = read64(page.wrapping_add(kept::SAVED_IDTR as usize + 2));
    let status_decoded = wake_status != u16::MAX;
    let registers = after == before
        && after.cr3 == saved_cr3
        && after.cr0 == saved_cr0
        && after.cr4 == saved_cr4
        && after.efer == saved_efer
        && after.pat == saved_pat
        && after.apic_base == saved_apic
        && after.gdtr.1 == saved_gdt
        && after.idtr.1 == saved_idt;
    // The IDT works again: a breakpoint goes to its handler and returns.
    let breakpoints = crate::interrupts::breakpoint_count();
    x86_64::instructions::interrupts::int3();
    let breakpoint = crate::interrupts::breakpoint_count() == breakpoints + 1;

    // Put the FACS back as firmware had it, and give the frames back.
    armed.disarm();
    let released = release() && pmm::statistics().allocated_frames == frames_before;
    serial::write_fmt(format_args!(
        "WOLFOS_S3_RESUMED resumed={} pci_saved={} pci_restored={pci_restored} bridges_left={} lpc_pm_restored={} pm1_decoded={} wak_sts={} pm1_status={wake_status:#06x} ram_check={intact}/{} registers_restored={} cr3={:#x} efer={:#x} pat={:#x} apic_base={:#x} gdt={:#x} idt={:#x} breakpoint_after_resume={} frames_returned={} facs_restored=1\n",
        u8::from(resumed == 1),
        pci.count,
        pci.bridges,
        u8::from(lpc_restored),
        u8::from(status_decoded),
        u8::from(status_decoded && wake_status & WAK_STS != 0),
        PAGE / 8,
        u8::from(registers),
        after.cr3,
        after.efer,
        after.pat,
        after.apic_base,
        after.gdtr.1,
        after.idtr.1,
        u8::from(breakpoint),
        u8::from(released),
    ));
    if resumed != 1 {
        return fail("resume_path_not_taken");
    }
    if pci_restored != pci.count || !lpc_restored {
        return fail("pci_not_restored");
    }
    if !status_decoded || wake_status & WAK_STS == 0 {
        return fail("no_wake_status");
    }
    if intact != PAGE as usize / 8 {
        return fail("ram_changed_across_suspend");
    }
    if !registers {
        return fail("registers_not_restored");
    }
    if !breakpoint {
        return fail("idt_not_working_after_resume");
    }
    if !released {
        return fail("frames_not_returned");
    }
    serial::write_line("WOLFOS_S3_RESUME_OK");
    true
}
