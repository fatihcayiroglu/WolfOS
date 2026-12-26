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

use core::arch::{asm, global_asm};
use core::ptr::{addr_of, read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::instructions::port::Port;

use crate::acpi_power::{
    FACS_WAKING_VECTOR, FACS_X_WAKING_VECTOR, SCI_EN, SLP_EN, SleepTypes, WAK_STS,
    needs_acpi_enable, real_mode_waking_vector, sleep_command,
};
use crate::pci::{PciAddress, legacy_read_u32};
use crate::qemu_pci_write::{config_write_u16, config_write_u32};
use crate::{pmm, serial};

const PAGE: u64 = 4096;
/// Where the trampoline's data starts in its page; the code before it.
const DATA: u64 = 0x800;

// Offsets in the trampoline page, shared with the assembly below.
const GDT: u64 = DATA;
const GDTR: u64 = DATA + 0x20;
const FAR32: u64 = DATA + 0x30;
const FAR64: u64 = DATA + 0x38;
const TEMP_CR3: u64 = DATA + 0x40;
const WAKE_EFER: u64 = DATA + 0x48;
const RESUME_RIP: u64 = DATA + 0x50;
const HHDM_SELF: u64 = DATA + 0x58;
const SAVED_CR0: u64 = DATA + 0x60;
const SAVED_CR3: u64 = DATA + 0x68;
const SAVED_CR4: u64 = DATA + 0x70;
const SAVED_EFER: u64 = DATA + 0x78;
const SAVED_GDTR: u64 = DATA + 0x80;
const SAVED_IDTR: u64 = DATA + 0x90;
const SAVED_PAT: u64 = DATA + 0x100;
const SAVED_APIC_BASE: u64 = DATA + 0x128;
const RESUMED: u64 = DATA + 0x130;

/// Flat 32-bit code and data, and 64-bit code: selectors 0x08, 0x10, 0x18.
const TRAMPOLINE_GDT: [u64; 4] = [0, 0x00cf_9a00_0000_ffff, 0x00cf_9200_0000_ffff, 0x00af_9a00_0000_ffff];

const PRESENT_WRITABLE: u64 = 0b11;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
/// The pattern the RAM check page holds across the suspend.
const PATTERN: u64 = 0x574f_4c46_5333_0000;
const SLEEP_SPINS: u64 = 2_000_000_000;

// The real-mode waking trampoline. Firmware enters it at offset 0 with
// CS = page >> 4, IP = 0. It loads a flat GDT, enters protected mode,
// turns on PAE, the temporary page table and the saved EFER (LME, NXE),
// turns on paging and jumps to 64-bit code, which jumps to the kernel's
// resume code with RBX = the trampoline's physical address.
global_asm!(
    r#"
    .section .rodata.wolfos_s3_trampoline, "a"
    .balign 16
    .global wolfos_s3_tramp_start
    .global wolfos_s3_tramp_pm32
    .global wolfos_s3_tramp_lm64
    .global wolfos_s3_tramp_end
    .code16
wolfos_s3_tramp_start:
    cli
    cld
    movw %cs, %ax
    movw %ax, %ds
    xorl %ebx, %ebx
    movw %ax, %bx
    shll $4, %ebx
    lgdtl 0x820
    movl %cr0, %eax
    orl $1, %eax
    movl %eax, %cr0
    ljmpl *0x830
    .code32
wolfos_s3_tramp_pm32:
    movw $0x10, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw %ax, %fs
    movw %ax, %gs
    movl %cr4, %eax
    orl $0x20, %eax
    movl %eax, %cr4
    movl 0x840(%ebx), %eax
    movl %eax, %cr3
    movl $0xc0000080, %ecx
    movl 0x848(%ebx), %eax
    movl 0x84c(%ebx), %edx
    wrmsr
    movl %cr0, %eax
    orl $0x80000001, %eax
    movl %eax, %cr0
    ljmp *0x838(%ebx)
    .code64
wolfos_s3_tramp_lm64:
    movl %ebx, %ebx
    movq 0x850(%rbx), %rax
    jmpq *%rax
wolfos_s3_tramp_end:
    .text
    "#,
    options(att_syntax)
);

// Save the kernel's state into the trampoline page (RDI, through the
// HHDM), then call `enter` (RSI) with RDI, which suspends the machine.
// Returns what `enter` returns if the machine did not sleep; after a
// resume, `wolfos_s3_resume64` returns 0 from here instead.
global_asm!(
    r#"
    .global wolfos_s3_save_and_sleep
wolfos_s3_save_and_sleep:
    mov [rdi + 0x8b8], rbx
    mov [rdi + 0x8c0], rbp
    mov [rdi + 0x8c8], r12
    mov [rdi + 0x8d0], r13
    mov [rdi + 0x8d8], r14
    mov [rdi + 0x8e0], r15
    mov [rdi + 0x8b0], rsp
    mov rax, cr0
    mov [rdi + 0x860], rax
    mov rax, cr3
    mov [rdi + 0x868], rax
    mov rax, cr4
    mov [rdi + 0x870], rax
    sgdt [rdi + 0x880]
    sidt [rdi + 0x890]
    mov ax, cs
    mov [rdi + 0x8a0], ax
    mov ax, ss
    mov [rdi + 0x8a2], ax
    mov ax, ds
    mov [rdi + 0x8a4], ax
    mov ax, es
    mov [rdi + 0x8a6], ax
    mov ax, fs
    mov [rdi + 0x8a8], ax
    mov ax, gs
    mov [rdi + 0x8aa], ax
    str ax
    mov [rdi + 0x8ac], ax
    mov ecx, 0xc0000080
    rdmsr
    mov [rdi + 0x878], eax
    mov [rdi + 0x87c], edx
    mov ecx, 0xc0000100
    rdmsr
    mov [rdi + 0x8e8], eax
    mov [rdi + 0x8ec], edx
    mov ecx, 0xc0000101
    rdmsr
    mov [rdi + 0x8f0], eax
    mov [rdi + 0x8f4], edx
    mov ecx, 0xc0000102
    rdmsr
    mov [rdi + 0x8f8], eax
    mov [rdi + 0x8fc], edx
    mov ecx, 0x277
    rdmsr
    mov [rdi + 0x900], eax
    mov [rdi + 0x904], edx
    mov ecx, 0xc0000081
    rdmsr
    mov [rdi + 0x910], eax
    mov [rdi + 0x914], edx
    mov ecx, 0xc0000082
    rdmsr
    mov [rdi + 0x918], eax
    mov [rdi + 0x91c], edx
    mov ecx, 0xc0000084
    rdmsr
    mov [rdi + 0x920], eax
    mov [rdi + 0x924], edx
    mov ecx, 0x1b
    rdmsr
    mov [rdi + 0x928], eax
    mov [rdi + 0x92c], edx
    mov rax, cr4
    test eax, 0x40000
    jz 2f
    xor ecx, ecx
    xgetbv
    mov [rdi + 0x908], eax
    mov [rdi + 0x90c], edx
2:
    mov rbx, rdi
    sub rsp, 8
    call rsi
    add rsp, 8
    mov rbx, [rbx + 0x8b8]
    ret

// Entered from the trampoline on the temporary page table, RBX = the
// trampoline's physical address. The HHDM is in the copied upper half.
// FS and GS get the null selector: their saved selectors can name entries
// of the bootloader's GDT that the kernel's does not have, and long mode
// takes their bases from the MSRs restored below.
    .global wolfos_s3_resume64
wolfos_s3_resume64:
    mov rbx, [rbx + 0x858]
    mov rax, [rbx + 0x868]
    mov cr3, rax
    mov rax, [rbx + 0x870]
    mov cr4, rax
    mov rax, [rbx + 0x860]
    mov cr0, rax
    lgdt [rbx + 0x880]
    lidt [rbx + 0x890]
    mov rsp, [rbx + 0x8b0]
    mov ax, [rbx + 0x8a2]
    mov ss, ax
    mov ax, [rbx + 0x8a4]
    mov ds, ax
    mov ax, [rbx + 0x8a6]
    mov es, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    movzx ecx, word ptr [rbx + 0x8ac]
    test ecx, ecx
    jz 3f
    mov rax, [rbx + 0x882]
    mov edx, ecx
    and edx, 0xfff8
    and byte ptr [rax + rdx + 5], 0xfd
    ltr cx
3:
    mov ecx, 0x277
    mov eax, [rbx + 0x900]
    mov edx, [rbx + 0x904]
    wrmsr
    mov ecx, 0xc0000081
    mov eax, [rbx + 0x910]
    mov edx, [rbx + 0x914]
    wrmsr
    mov ecx, 0xc0000082
    mov eax, [rbx + 0x918]
    mov edx, [rbx + 0x91c]
    wrmsr
    mov ecx, 0xc0000084
    mov eax, [rbx + 0x920]
    mov edx, [rbx + 0x924]
    wrmsr
    mov ecx, 0xc0000100
    mov eax, [rbx + 0x8e8]
    mov edx, [rbx + 0x8ec]
    wrmsr
    mov ecx, 0xc0000101
    mov eax, [rbx + 0x8f0]
    mov edx, [rbx + 0x8f4]
    wrmsr
    mov ecx, 0xc0000102
    mov eax, [rbx + 0x8f8]
    mov edx, [rbx + 0x8fc]
    wrmsr
    mov ecx, 0x1b
    mov eax, [rbx + 0x928]
    mov edx, [rbx + 0x92c]
    wrmsr
    mov rax, cr4
    test eax, 0x40000
    jz 4f
    xor ecx, ecx
    mov eax, [rbx + 0x908]
    mov edx, [rbx + 0x90c]
    xsetbv
4:
    movzx eax, word ptr [rbx + 0x8a0]
    push rax
    lea rax, [rip + 5f]
    push rax
    retfq
5:
    mov qword ptr [rbx + 0x930], 1
    mov rbp, [rbx + 0x8c0]
    mov r12, [rbx + 0x8c8]
    mov r13, [rbx + 0x8d0]
    mov r14, [rbx + 0x8d8]
    mov r15, [rbx + 0x8e0]
    mov rbx, [rbx + 0x8b8]
    xor eax, eax
    ret
    "#
);

unsafe extern "C" {
    static wolfos_s3_tramp_start: u8;
    static wolfos_s3_tramp_pm32: u8;
    static wolfos_s3_tramp_lm64: u8;
    static wolfos_s3_tramp_end: u8;
    fn wolfos_s3_save_and_sleep(base: *mut u8, enter: extern "C" fn(*mut u8) -> u64) -> u64;
    fn wolfos_s3_resume64();
}

/// What `enter` needs, set before the save call: there is no other way to
/// hand it state through the assembly.
static PM1A_CNT: AtomicU64 = AtomicU64::new(0);
static PM1B_CNT: AtomicU64 = AtomicU64::new(0);
static PM1A_EVT: AtomicU64 = AtomicU64::new(0);
static SLP_TYPES: AtomicU64 = AtomicU64::new(0);

/// Why `enter` returned: the machine did not sleep.
const STILL_RUNNING: u64 = 1;

extern "C" fn enter(_base: *mut u8) -> u64 {
    let types = SLP_TYPES.load(Ordering::Relaxed);
    let mut pm1a = Port::<u16>::new(PM1A_CNT.load(Ordering::Relaxed) as u16);
    let pm1b = PM1B_CNT.load(Ordering::Relaxed);
    let mut status = Port::<u16>::new(PM1A_EVT.load(Ordering::Relaxed) as u16);
    // SAFETY: the FADT names these ports as the PM1 event and control
    // blocks. WAK_STS is cleared by writing 1, so the wake is seen anew;
    // the caches are written back as the ACPI specification asks before
    // S3; then sleep type, then the same value with SLP_EN, PM1b alongside.
    unsafe {
        status.write(WAK_STS);
        asm!("wbinvd", options(nostack, preserves_flags));
        if pm1b != 0 {
            let mut port = Port::<u16>::new(pm1b as u16);
            let b = port.read();
            port.write(sleep_command(b, (types >> 8) as u8) & !SLP_EN);
        }
        let a = pm1a.read();
        pm1a.write(sleep_command(a, types as u8) & !SLP_EN);
        if pm1b != 0 {
            let mut port = Port::<u16>::new(pm1b as u16);
            let b = port.read();
            port.write(sleep_command(b, (types >> 8) as u8));
        }
        pm1a.write(sleep_command(a, types as u8));
    }
    for _ in 0..SLEEP_SPINS {
        core::hint::spin_loop();
    }
    STILL_RUNNING
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_S3_FAIL reason={reason}\n"));
    false
}

fn read64(at: *const u8) -> u64 {
    // SAFETY: callers pass addresses inside the owned trampoline page.
    unsafe { read_volatile(at.cast::<u64>()) }
}

fn write64(at: *mut u8, value: u64) {
    // SAFETY: callers pass addresses inside the owned trampoline page.
    unsafe { write_volatile(at.cast::<u64>(), value) }
}

/// PCI configuration a machine reset clears and firmware does not restore.
const MAX_FUNCTIONS: usize = 32;
const BARS: [u8; 6] = [0x10, 0x14, 0x18, 0x1c, 0x20, 0x24];
const INTERRUPT_LINE: u8 = 0x3c;
const COMMAND: u8 = 0x04;
/// ICH9 LPC (D31:F0): the PM1 block's I/O base and its decode enable.
const ICH9_LPC: u32 = 0x2918_8086;
const LPC_PMBASE: u8 = 0x40;
const LPC_ACPI_CNTL: u8 = 0x44;

#[derive(Clone, Copy, Default)]
struct SavedFunction {
    address: Option<PciAddress>,
    bars: [u32; 6],
    interrupt_line: u32,
    command: u16,
    /// PMBASE and ACPI_CNTL, for the ICH9 LPC bridge only.
    lpc: Option<(u32, u32)>,
}

/// What `save_pci` kept, and how many bridges it left alone.
struct SavedPci {
    functions: [SavedFunction; MAX_FUNCTIONS],
    count: usize,
    bridges: usize,
}

fn save_pci() -> Result<SavedPci, &'static str> {
    let mut saved = SavedPci { functions: [SavedFunction::default(); MAX_FUNCTIONS], count: 0, bridges: 0 };
    for device in 0..32u8 {
        let first = PciAddress { bus: 0, device, function: 0 };
        if legacy_read_u32(first, 0) == u32::MAX {
            continue;
        }
        let multi = legacy_read_u32(first, 0x0c) >> 16 & 0x80 != 0;
        for function in 0..if multi { 8u8 } else { 1 } {
            let address = PciAddress { bus: 0, device, function };
            let id = legacy_read_u32(address, 0);
            if id == u32::MAX {
                continue;
            }
            if legacy_read_u32(address, 0x0c) >> 16 & 0x7f != 0 {
                saved.bridges += 1;
                continue;
            }
            if saved.count == MAX_FUNCTIONS {
                return Err("too_many_pci_functions");
            }
            let entry = &mut saved.functions[saved.count];
            entry.address = Some(address);
            for (slot, offset) in entry.bars.iter_mut().zip(BARS) {
                *slot = legacy_read_u32(address, offset);
            }
            entry.interrupt_line = legacy_read_u32(address, INTERRUPT_LINE);
            entry.command = legacy_read_u32(address, COMMAND) as u16;
            entry.lpc = (id == ICH9_LPC)
                .then(|| (legacy_read_u32(address, LPC_PMBASE), legacy_read_u32(address, LPC_ACPI_CNTL)));
            saved.count += 1;
        }
    }
    Ok(saved)
}

/// Put back what `save_pci` kept: BARs and interrupt line, the LPC PM
/// registers, then the command word; then read every one back. Returns
/// (functions restored, LPC PM restored).
fn restore_pci(saved: &SavedPci) -> (usize, bool) {
    let mut restored = 0;
    let mut lpc_ok = false;
    for entry in &saved.functions[..saved.count] {
        let Some(address) = entry.address else { continue };
        for (value, offset) in entry.bars.iter().zip(BARS) {
            config_write_u32(address, offset, *value);
        }
        config_write_u32(address, INTERRUPT_LINE, entry.interrupt_line);
        if let Some((pmbase, acpi_cntl)) = entry.lpc {
            config_write_u32(address, LPC_PMBASE, pmbase);
            config_write_u32(address, LPC_ACPI_CNTL, acpi_cntl);
            lpc_ok = legacy_read_u32(address, LPC_PMBASE) == pmbase
                && legacy_read_u32(address, LPC_ACPI_CNTL) == acpi_cntl;
        }
        config_write_u16(address, COMMAND, entry.command);
        let back = entry.bars.iter().zip(BARS).all(|(value, offset)| legacy_read_u32(address, offset) == *value)
            && legacy_read_u32(address, INTERRUPT_LINE) == entry.interrupt_line
            && legacy_read_u32(address, COMMAND) as u16 == entry.command;
        restored += usize::from(back);
    }
    (restored, lpc_ok)
}

/// Frames this proof owns, given back at the end.
struct Owned {
    frames: [u64; 6],
    count: usize,
}

impl Owned {
    fn take(&mut self, frame: u64) {
        self.frames[self.count] = frame;
        self.count += 1;
    }

    fn release(&mut self) -> bool {
        let mut ok = true;
        for frame in &self.frames[..self.count] {
            ok &= pmm::free_frame(*frame).is_ok();
        }
        self.count = 0;
        ok
    }
}

/// One zeroed PMM frame below `limit`. Frames above it that the PMM hands
/// out on the way are given straight back.
fn frame_below(hhdm: u64, limit: u64) -> Option<u64> {
    let mut skipped = [0u64; 512];
    let mut count = 0;
    let mut found = None;
    while count < skipped.len() {
        let frame = pmm::allocate_frame()?;
        if frame < limit {
            found = Some(frame);
            break;
        }
        skipped[count] = frame;
        count += 1;
    }
    for frame in &skipped[..count] {
        let _ = pmm::free_frame(*frame);
    }
    let frame = found?;
    // SAFETY: a frame the PMM just gave out, mapped by the HHDM.
    unsafe { core::ptr::write_bytes((hhdm + frame) as *mut u8, 0, PAGE as usize) };
    Some(frame)
}

/// The control registers, descriptor tables and MSRs, as read now.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cpu {
    cr0: u64,
    cr3: u64,
    cr4: u64,
    efer: u64,
    pat: u64,
    apic_base: u64,
    gdtr: (u16, u64),
    idtr: (u16, u64),
}

fn rdmsr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: architectural MSRs present on every x86-64 CPU WolfOS runs on.
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nostack, preserves_flags)) };
    (u64::from(high) << 32) | u64::from(low)
}

fn cpu_now() -> Cpu {
    let (cr0, cr3, cr4): (u64, u64, u64);
    let mut gdtr = [0u8; 10];
    let mut idtr = [0u8; 10];
    // SAFETY: reading control registers and descriptor-table registers.
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        asm!("mov {}, cr3", out(reg) cr3, options(nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags));
        asm!("sgdt [{}]", in(reg) gdtr.as_mut_ptr(), options(nostack, preserves_flags));
        asm!("sidt [{}]", in(reg) idtr.as_mut_ptr(), options(nostack, preserves_flags));
    }
    let table = |raw: [u8; 10]| {
        (u16::from_le_bytes([raw[0], raw[1]]), u64::from_le_bytes(raw[2..10].try_into().unwrap()))
    };
    Cpu {
        cr0,
        cr3,
        cr4,
        efer: rdmsr(0xc000_0080),
        pat: rdmsr(0x277),
        apic_base: rdmsr(0x1b),
        gdtr: table(gdtr),
        idtr: table(idtr),
    }
}

/// Suspend to RAM and resume. `facs` is the FACS's physical address, read
/// and written through the HHDM; `pm1a_evt`, `pm1a_cnt` and `pm1b_cnt`
/// are the FADT's PM1 ports; `s3` the `\_S3` sleep types.
pub fn run(hhdm: u64, facs: u64, pm1a_evt: u16, fadt: &crate::acpi_power::Fadt, s3: SleepTypes) -> bool {
    if x86_64::instructions::interrupts::are_enabled() {
        return fail("interrupts_enabled");
    }
    let start = addr_of!(wolfos_s3_tramp_start) as u64;
    let code = addr_of!(wolfos_s3_tramp_end) as u64 - start;
    let pm32 = addr_of!(wolfos_s3_tramp_pm32) as u64 - start;
    let lm64 = addr_of!(wolfos_s3_tramp_lm64) as u64 - start;
    if code > DATA {
        return fail("trampoline_too_large");
    }
    let frames_before = pmm::statistics().allocated_frames;
    let mut owned = Owned { frames: [0; 6], count: 0 };
    let Some(trampoline) = frame_below(hhdm, 0x10_0000) else {
        return fail("no_frame_below_1mib");
    };
    owned.take(trampoline);
    let Some(vector) = real_mode_waking_vector(trampoline) else {
        owned.release();
        return fail("trampoline_not_below_1mib");
    };
    // The temporary page table: PML4, PDPT, PD and PT, all below 4 GiB
    // because the trampoline loads CR3 in 32-bit mode; and a page of RAM
    // whose contents must survive the suspend.
    let mut table = [0u64; 4];
    for slot in &mut table {
        let Some(frame) = frame_below(hhdm, 1 << 32) else {
            owned.release();
            return fail("no_table_frame_below_4gib");
        };
        owned.take(frame);
        *slot = frame;
    }
    let [pml4, pdpt, pd, pt] = table;
    let Some(check) = frame_below(hhdm, u64::MAX) else {
        owned.release();
        return fail("no_check_frame");
    };
    owned.take(check);
    let check_page = (hhdm + check) as *mut u64;
    for index in 0..PAGE as usize / 8 {
        // SAFETY: the owned check frame, through the HHDM.
        unsafe { write_volatile(check_page.add(index), PATTERN ^ index as u64) };
    }

    let page = (hhdm + trampoline) as *mut u8;
    // SAFETY: the trampoline blob is `code` bytes of read-only kernel
    // data; the destination is the owned, zeroed trampoline frame.
    unsafe { core::ptr::copy_nonoverlapping(start as *const u8, page, code as usize) };
    for (index, entry) in TRAMPOLINE_GDT.iter().enumerate() {
        write64(page.wrapping_add((GDT + index as u64 * 8) as usize), *entry);
    }
    // GDTR: limit, then a 32-bit base (the 16-bit `lgdtl` loads six bytes).
    // SAFETY: inside the owned page.
    unsafe {
        write_volatile(page.wrapping_add(GDTR as usize).cast::<u16>(), (TRAMPOLINE_GDT.len() * 8 - 1) as u16);
        write_volatile(page.wrapping_add(GDTR as usize + 2).cast::<u32>(), (trampoline + GDT) as u32);
        write_volatile(page.wrapping_add(FAR32 as usize).cast::<u32>(), (trampoline + pm32) as u32);
        write_volatile(page.wrapping_add(FAR32 as usize + 4).cast::<u16>(), 0x08);
        write_volatile(page.wrapping_add(FAR64 as usize).cast::<u32>(), (trampoline + lm64) as u32);
        write_volatile(page.wrapping_add(FAR64 as usize + 4).cast::<u16>(), 0x18);
    }
    write64(page.wrapping_add(TEMP_CR3 as usize), pml4);
    write64(page.wrapping_add(RESUME_RIP as usize), wolfos_s3_resume64 as *const () as u64);
    write64(page.wrapping_add(HHDM_SELF as usize), hhdm + trampoline);

    // The temporary page table maps the trampoline page at its physical
    // address and shares the kernel's upper half (its code, stack and the
    // HHDM). Nothing else in the lower half is mapped.
    let before = cpu_now();
    // The trampoline turns long mode on with the kernel's EFER (LME, NXE).
    write64(page.wrapping_add(WAKE_EFER as usize), before.efer);
    let kernel_pml4 = (hhdm + (before.cr3 & ADDRESS)) as *const u64;
    let entry = |table: u64, index: u64| (hhdm + table + index * 8) as *mut u64;
    // SAFETY: the four owned, zeroed table frames and the live kernel PML4,
    // read only, all through the HHDM.
    unsafe {
        for index in 256..512 {
            write_volatile(entry(pml4, index), read_volatile(kernel_pml4.add(index as usize)));
        }
        write_volatile(entry(pml4, 0), pdpt | PRESENT_WRITABLE);
        write_volatile(entry(pdpt, 0), pd | PRESENT_WRITABLE);
        write_volatile(entry(pd, 0), pt | PRESENT_WRITABLE);
        write_volatile(entry(pt, trampoline >> 12), trampoline | PRESENT_WRITABLE);
    }

    // Point the FACS at the trampoline, in real mode: the 64-bit vector,
    // which firmware would prefer, is cleared.
    let facs_page = (hhdm + facs) as *mut u8;
    // SAFETY: the FACS was found and checked by the caller; the OS owns its
    // waking vectors.
    let (old_vector, old_x) = unsafe {
        let old = read_volatile(facs_page.add(FACS_WAKING_VECTOR).cast::<u32>());
        let old_x = read_volatile(facs_page.add(FACS_X_WAKING_VECTOR).cast::<u64>());
        write_volatile(facs_page.add(FACS_WAKING_VECTOR).cast::<u32>(), vector);
        write_volatile(facs_page.add(FACS_X_WAKING_VECTOR).cast::<u64>(), 0);
        (old, old_x)
    };
    PM1A_CNT.store(u64::from(fadt.pm1a_cnt), Ordering::Relaxed);
    PM1B_CNT.store(u64::from(fadt.pm1b_cnt.unwrap_or(0)), Ordering::Relaxed);
    PM1A_EVT.store(u64::from(pm1a_evt), Ordering::Relaxed);
    SLP_TYPES.store(u64::from(s3.a) | u64::from(s3.b) << 8, Ordering::Relaxed);

    let pci = match save_pci() {
        Ok(pci) => pci,
        Err(reason) => {
            owned.release();
            return fail(reason);
        }
    };
    if !pci.functions[..pci.count].iter().any(|entry| entry.lpc.is_some()) {
        owned.release();
        return fail("no_ich9_lpc_for_pm1");
    }

    // Firmware must have handed ACPI to the OS before a sleep state is
    // entered, as for S5.
    let mut pm1a = Port::<u16>::new(fadt.pm1a_cnt);
    // SAFETY: read of the FADT's PM1a control block.
    let current = unsafe { pm1a.read() };
    if needs_acpi_enable(fadt, current) {
        // SAFETY: the documented hand-over through the FADT's SMI command.
        unsafe { Port::<u8>::new(fadt.smi_cmd as u16).write(fadt.acpi_enable) };
        let mut tries = 0u32;
        // SAFETY: read-only polling of PM1a control.
        while unsafe { pm1a.read() } & SCI_EN == 0 {
            tries += 1;
            if tries > 3_000_000 {
                owned.release();
                return fail("sci_en_timeout");
            }
            core::hint::spin_loop();
        }
    }

    serial::write_fmt(format_args!(
        "WOLFOS_S3_SUSPENDING trampoline={trampoline:#x} vector={vector:#x} old_vector={old_vector:#x} old_x_vector={old_x:#x} trampoline_bytes={code} temp_cr3={pml4:#x} check={check:#x} slp_typ_a={} slp_typ_b={} pm1a_evt={pm1a_evt:#x}\n",
        s3.a, s3.b,
    ));
    // SAFETY: the trampoline page holds the code and data above, the FACS
    // points at it and the temporary page table maps it; `enter` only
    // writes PM1. On resume the kernel's state comes back from the page.
    let outcome = unsafe { wolfos_s3_save_and_sleep(page, enter) };

    // Here either after a resume (0) or because the machine stayed up.
    serial::init();
    if outcome != 0 {
        owned.release();
        return fail("machine_did_not_sleep");
    }
    let (pci_restored, lpc_restored) = restore_pci(&pci);
    let after = cpu_now();
    // SAFETY: read of the FADT's PM1a status register.
    let wake_status = unsafe { Port::<u16>::new(pm1a_evt).read() };
    let resumed = read64(page.wrapping_add(RESUMED as usize));
    let mut intact = 0usize;
    for index in 0..PAGE as usize / 8 {
        // SAFETY: the owned check frame, through the HHDM.
        if unsafe { read_volatile(check_page.add(index)) } == PATTERN ^ index as u64 {
            intact += 1;
        }
    }
    let saved_cr3 = read64(page.wrapping_add(SAVED_CR3 as usize));
    let saved_pat = read64(page.wrapping_add(SAVED_PAT as usize));
    let saved_apic = read64(page.wrapping_add(SAVED_APIC_BASE as usize));
    let saved_efer = read64(page.wrapping_add(SAVED_EFER as usize));
    let saved_cr0 = read64(page.wrapping_add(SAVED_CR0 as usize));
    let saved_cr4 = read64(page.wrapping_add(SAVED_CR4 as usize));
    let saved_gdt = read64(page.wrapping_add(SAVED_GDTR as usize + 2));
    let saved_idt = read64(page.wrapping_add(SAVED_IDTR as usize + 2));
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
    // SAFETY: as above.
    unsafe {
        write_volatile(facs_page.add(FACS_WAKING_VECTOR).cast::<u32>(), old_vector);
        write_volatile(facs_page.add(FACS_X_WAKING_VECTOR).cast::<u64>(), old_x);
    }
    let released = owned.release() && pmm::statistics().allocated_frames == frames_before;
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
