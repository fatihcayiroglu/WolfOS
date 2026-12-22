//! Ring 3 applications on the desktop (ADR-0340).
//!
//! WolfShell's `run NAME` starts one of the programs that the build links
//! into the kernel image (user/apps/*.S). Each run goes through the same
//! counted ELF launch transaction as the Ring 3 QEMU acceptance flavors:
//! the strict ELF64 preflight, a fresh PMM lease sized by the image, the
//! payload staged into zeroed frames, page tables built and audited, the
//! kernel half grafted without user access, and an `ActiveAddressSpace`
//! owner that is published before its root is ever loaded into CR3.
//!
//! The program then runs at CPL3 on the BSP with interrupts off (RFLAGS is
//! exactly 0x2) and reaches the kernel only through the DPL3 INT 0x80 gate.
//! It ends with EXIT_STATUS, a CPU fault at CPL3, or when it exceeds its
//! system-call budget. Each end restores the boot CR3 first, then resumes
//! the kernel context saved by `wolfos_app_enter`, and only after that
//! retires the owner and returns every frame to the PMM. The caller gets
//! the exit, the program's output and proof that no frame was kept.
//!
//! Limits: one program at a time, no preemption (a program that loops
//! without system calls cannot be stopped), only the images built into
//! the kernel, and no file, window or input API yet.

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU64, Ordering};
use x86_64::{
    instructions::segmentation::{Segment, DS, ES, SS},
    registers::control::Cr3,
    structures::{gdt::SegmentSelector, idt::InterruptStackFrame},
};

use crate::{
    address_space_retirement::Phase,
    elf64_page_image::{self, PAGE_SIZE},
    elf_launch_transaction::{ElfLaunch, Reserved},
    interrupts, kernel_half_shadow, pmm,
    pmm_frame_batch::FrameSource,
    user_elf_launch_layout::plan_bounded_with_budget,
    user_elf_page_tables::{OwnedLeafPage, TableBuffers},
    user_ring_entry::{self, Ring3Entry},
    user_syscall_abi::{self, Outcome, UserSyscallFrame},
};

/// The programs the shell can start: name and a few words about it.
pub static PROGRAMS: [(&str, &str); 2] = [
    ("hello", "prints a greeting from Ring 3"),
    ("fault", "reads kernel memory and is stopped"),
];

/// Their ELF images, in the same order.
static IMAGES: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-hello.elf")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-fault.elf")),
];

/// Layout every built-in program uses (user/hello.ld): text and data
/// PT_LOADs in one page table, plus the fresh stack page.
const TABLES: usize = 4;
const LOADS: usize = 2;
const FRAMES: usize = TABLES + LOADS + 1;
const ENTRIES: usize = 512;
const PAGE: u64 = 4096;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
/// Initial RFLAGS: only the reserved bit, so IF=0 at CPL3.
const USER_RFLAGS: u64 = 0x2;
/// Selector of the kernel data segment the GDT loads at boot.
const KERNEL_DATA: u16 = 0x10;
/// System calls one run may make before it is stopped.
pub const SYSCALL_BUDGET: u32 = 4096;
/// Bytes of program output kept for the shell.
pub const OUTPUT: usize = crate::desktop_shell::RUN_OUTPUT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The program called EXIT_STATUS.
    Status(u32),
    /// The CPU raised this exception while the program ran at CPL3.
    Fault { vector: u8, error: u64, rip: u64 },
    /// The program used up its system-call budget.
    Budget,
    /// The trap frame did not belong to the running program.
    BadFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unknown,
    Busy,
    NotReady,
    Image,
    NoSlot,
    Memory,
    Stage,
    Tables,
    Admission,
    Publish,
    Retire,
    Leak,
}

impl Error {
    pub fn reason(self) -> &'static str {
        match self {
            Error::Unknown => "no such application",
            Error::Busy => "another application is running",
            Error::NotReady => "the CPU is not set up for Ring 3",
            Error::Image => "the program image was refused",
            Error::NoSlot => "no free user address range",
            Error::Memory => "not enough free memory",
            Error::Stage => "the program could not be copied",
            Error::Tables => "its page tables failed the audit",
            Error::Admission => "the final image audit failed",
            Error::Publish => "its address space could not be published",
            Error::Retire => "its address space could not be retired",
            Error::Leak => "memory was not returned",
        }
    }
}

/// What one finished run left behind.
pub struct Report {
    pub pid: u64,
    pub exit: Exit,
    pub syscalls: u32,
    pub frames: usize,
    pub truncated: bool,
    output: [u8; OUTPUT],
    len: usize,
}

impl Report {
    pub fn output(&self) -> &[u8] {
        &self.output[..self.len]
    }
}

/// State shared with the INT 0x80 and fault paths while a program runs.
struct Live {
    boot_cr3: u64,
    user_cr3: u64,
    user_cs: u64,
    user_ss: u64,
    /// Kernel stack pointer saved by wolfos_app_enter.
    resume: u64,
    exit: Option<Exit>,
    syscalls: u32,
    output: [u8; OUTPUT],
    len: usize,
    truncated: bool,
}

struct LiveCell(UnsafeCell<Live>);
// SAFETY: only the BSP touches it, with interrupts off, between the BUSY
// claim in run() and its release; the trap paths run in that window.
unsafe impl Sync for LiveCell {}

static LIVE: LiveCell = LiveCell(UnsafeCell::new(Live {
    boot_cr3: 0,
    user_cr3: 0,
    user_cs: 0,
    user_ss: 0,
    resume: 0,
    exit: None,
    syscalls: 0,
    output: [0; OUTPUT],
    len: 0,
    truncated: false,
}));
static BUSY: AtomicBool = AtomicBool::new(false);
/// True only while a program's CR3 is loaded and it may trap.
static RUNNING: AtomicBool = AtomicBool::new(false);
static NEXT_PID: AtomicU64 = AtomicU64::new(1);

global_asm!(
    ".section .text",
    // rdi: rip, cs, rflags, rsp, ss of the first user instruction.
    // rsi: where to store the kernel stack pointer for the way back.
    ".global wolfos_app_enter",
    ".type wolfos_app_enter, @function",
    "wolfos_app_enter:",
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov [rsi], rsp",
    "push qword ptr [rdi + 32]",
    "push qword ptr [rdi + 24]",
    "push qword ptr [rdi + 16]",
    "push qword ptr [rdi + 8]",
    "push qword ptr [rdi]",
    // No kernel value reaches the program in a register.
    "xor eax, eax",
    "xor ebx, ebx",
    "xor ecx, ecx",
    "xor edx, edx",
    "xor esi, esi",
    "xor edi, edi",
    "xor ebp, ebp",
    "xor r8d, r8d",
    "xor r9d, r9d",
    "xor r10d, r10d",
    "xor r11d, r11d",
    "xor r12d, r12d",
    "xor r13d, r13d",
    "xor r14d, r14d",
    "xor r15d, r15d",
    "iretq",
    ".size wolfos_app_enter, .-wolfos_app_enter",
    // rdi: the stack pointer wolfos_app_enter saved. Returns from that
    // call with its callee-saved registers restored.
    ".global wolfos_app_resume",
    ".type wolfos_app_resume, @function",
    "wolfos_app_resume:",
    "mov rsp, rdi",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
    ".size wolfos_app_resume, .-wolfos_app_resume",
);

unsafe extern "C" {
    fn wolfos_app_enter(frame: *const [u64; 5], resume: *mut u64);
    fn wolfos_app_resume(stack: u64) -> !;
}

// The INT 0x80 entry pushes exactly this frame (user_syscall_entry).
const _: () = assert!(core::mem::size_of::<UserSyscallFrame>() == user_syscall_abi::FRAME_BYTES);
const _: () = assert!(user_syscall_abi::GPR_BYTES == 15 * 8);

struct PmmSource;
impl FrameSource for PmmSource {
    fn allocate(&mut self) -> Option<u64> {
        pmm::allocate_frame()
    }
    fn release(&mut self, frame: u64) -> bool {
        pmm::free_frame(frame).is_ok()
    }
}

/// Start the named program and wait for it to end.
pub fn run(name: &str, hhdm: u64) -> Result<Report, Error> {
    let index = PROGRAMS.iter().position(|(known, _)| *known == name).ok_or(Error::Unknown)?;
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(Error::Busy);
    }
    let enabled = x86_64::instructions::interrupts::are_enabled();
    x86_64::instructions::interrupts::disable();
    let result = launch(IMAGES[index], hhdm);
    if enabled {
        x86_64::instructions::interrupts::enable();
    }
    BUSY.store(false, Ordering::Release);
    result
}

fn page<'a, T>(hhdm: u64, physical: u64) -> &'a mut T {
    // SAFETY: callers pass frames they own through the PMM lease; the HHDM
    // maps all of physical memory supervisor-only.
    unsafe { &mut *((hhdm + physical) as *mut T) }
}

fn launch(image: &'static [u8], hhdm: u64) -> Result<Report, Error> {
    if hhdm == 0 || !interrupts::verify_ring3_preconditions() {
        return Err(Error::NotReady);
    }
    let plan = plan_bounded_with_budget(image).map_err(|_| Error::Image)?;
    if !plan.frames.matches_exact_lease(TABLES, FRAMES) || plan.frames.load_frames != LOADS {
        return Err(Error::Image);
    }
    let (boot, _) = Cr3::read();
    let boot_cr3 = boot.start_address().as_u64();
    let source: &[u64; ENTRIES] = page(hhdm, boot_cr3);
    let slot = (1..256).find(|at| source[*at] == 0).ok_or(Error::NoSlot)?;
    let before = pmm::statistics().allocated_frames;

    let mut frames_source = PmmSource;
    let tx = ElfLaunch::<_, FRAMES, Reserved>::reserve(&mut frames_source, image, slot)
        .map_err(|_| Error::Memory)?;
    let mut frames = [0u64; FRAMES];
    frames.copy_from_slice(tx.leased_frames());
    for frame in frames {
        page::<[u8; PAGE_SIZE]>(hhdm, frame).fill(0);
    }

    let mut loads: [OwnedLeafPage<'_>; LOADS] = core::array::from_fn(|i| OwnedLeafPage {
        physical_frame: frames[TABLES + i],
        bytes: page(hhdm, frames[TABLES + i]),
    });
    let mut stack = OwnedLeafPage {
        physical_frame: frames[FRAMES - 1],
        bytes: page(hhdm, frames[FRAMES - 1]),
    };
    let tx = match tx.stage_payload(&mut loads, &mut stack) {
        Ok((tx, _)) => tx,
        Err((tx, _)) => return Err(rolled_back(tx.abort(), Error::Stage)),
    };
    let mut tables = TableBuffers {
        pml4: page(hhdm, frames[0]),
        pdpt: page(hhdm, frames[1]),
        pd: page(hhdm, frames[2]),
        pt0: page(hhdm, frames[3]),
        pt1: None,
    };
    let tx = match tx.build_tables(&mut tables) {
        Ok(tx) => tx,
        Err((tx, _)) => return Err(rolled_back(tx.abort(), Error::Tables)),
    };

    // Final admission: every LOAD byte, the zeroed stack, the user PML4
    // entry and a kernel half that CPL3 cannot touch.
    let layout = tx.recipe().launch().layout;
    let mut requests = [None; LOADS];
    for (i, request) in requests.iter_mut().enumerate() {
        *request = layout.leaves[i].and_then(|leaf| {
            let segment = layout.image.segments[leaf.source_segment?].as_ref()?;
            Some((segment, leaf.virtual_address))
        });
    }
    let root: &mut [u64; ENTRIES] = page(hhdm, frames[0]);
    let user_entry = frames[1] | PRESENT | WRITE | USER;
    if root[slot] == 0 {
        root[slot] = user_entry;
    }
    let admitted = match requests {
        [Some(text), Some(data)] => {
            let backings: [&[u8; PAGE_SIZE]; LOADS] =
                core::array::from_fn(|i| &*page::<[u8; PAGE_SIZE]>(hhdm, frames[TABLES + i]));
            elf64_page_image::audit_materialized_batch(image, [text, data], backings).is_ok()
        }
        _ => false,
    };
    let graft = kernel_half_shadow::graft_kernel_half(source, root, slot, user_entry, &frames);
    let admitted = admitted
        && elf64_page_image::audit_zeroed_stack(page(hhdm, frames[FRAMES - 1])).is_ok()
        && root[slot] == user_entry
        && matches!(graft, Ok(count) if count >= 1)
        && kernel_half_shadow::audit_kernel_half(source, root, slot, user_entry, &frames) == graft
        && root[256..].iter().all(|entry| entry & USER == 0)
        && root[..256].iter().filter(|entry| **entry != 0).count() == 1;
    let (user_cs, user_ss, rsp0) = interrupts::ring3_cpu_state();
    let rip = tx.recipe().entry();
    let user_top = tx.recipe().stack_page() + PAGE;
    let contract = user_ring_entry::validate(Ring3Entry {
        rip,
        user_rsp: user_top,
        kernel_rsp0: rsp0,
        user_cs,
        user_ss,
        rflags: USER_RFLAGS,
    });
    if !admitted || contract.is_err() {
        return Err(rolled_back(tx.abort(), Error::Admission));
    }

    let pid = NEXT_PID.fetch_add(1, Ordering::AcqRel);
    // SAFETY: every frame came from this lease, was zeroed, staged and
    // audited above; no CPU has loaded the root, PCID is off and the user
    // leaves are not global. Only this BSP path loads it, through the
    // owner's reservation below.
    let mut owner = match unsafe { tx.publish::<1>(pid, boot_cr3) } {
        Ok(owner) => owner,
        Err((tx, _)) => return Err(rolled_back(tx.abort(), Error::Publish)),
    };
    let Ok(ticket) = owner.reserve_cpu(0) else {
        return Err(Error::Publish);
    };

    // SAFETY: BUSY is held and interrupts are off; no trap path runs.
    let live = unsafe { &mut *LIVE.0.get() };
    *live = Live {
        boot_cr3,
        user_cr3: frames[0],
        user_cs: u64::from(user_cs),
        user_ss: u64::from(user_ss),
        resume: 0,
        exit: None,
        syscalls: 0,
        output: [0; OUTPUT],
        len: 0,
        truncated: false,
    };
    compiler_fence(Ordering::SeqCst);
    // SAFETY: the published root maps the kernel half exactly as the boot
    // root does, so this code, its stack and the RSP0 stack stay mapped.
    unsafe { load_cr3(frames[0]) };
    let (now, _) = Cr3::read();
    if now.start_address().as_u64() != frames[0]
        || owner.confirm_active(ticket, frames[0]).is_err()
        || !owner.matches_process_lease_counted(pid, frames[0], &frames)
        || !owner.matches_trusted_supervisor_root(boot_cr3)
        || owner.leased_frames() != frames
    {
        // SAFETY: the boot root maps everything the kernel uses.
        unsafe { load_cr3(boot_cr3) };
        return Err(Error::Publish);
    }

    let frame = [rip, u64::from(user_cs), USER_RFLAGS, user_top, u64::from(user_ss)];
    RUNNING.store(true, Ordering::Release);
    // SAFETY: the frame passed the Ring 3 entry contract; every way back
    // (INT 0x80 exit, a CPL3 fault, the budget) restores the boot CR3 and
    // resumes here through wolfos_app_resume.
    unsafe { wolfos_app_enter(&frame, &raw mut live.resume) };
    compiler_fence(Ordering::SeqCst);
    // A CPL3 trap leaves SS null and may clear DS/ES: load them again.
    // SAFETY: KERNEL_DATA is the boot GDT's kernel data descriptor.
    unsafe {
        let data = SegmentSelector(KERNEL_DATA);
        SS::set_reg(data);
        DS::set_reg(data);
        ES::set_reg(data);
    }

    let live = unsafe { &mut *LIVE.0.get() };
    let (now, _) = Cr3::read();
    let current = now.start_address().as_u64();
    if current != boot_cr3
        || owner.begin_retirement().is_err()
        || owner.acknowledge_quiescent(ticket, current).is_err()
        || owner.finish_retirement().is_err()
        || owner.snapshot().phase != Phase::Retired
        || owner.context_snapshot().pending != 0
    {
        // The owner keeps its frames: a leak, never a use after free.
        return Err(Error::Retire);
    }
    // SAFETY: the only CPU that loaded the root has restored the boot CR3,
    // which flushed the root's non-global translations; no saved context,
    // queue or device refers to these frames.
    let released = match unsafe { owner.reclaim() } {
        Ok(report) => report,
        Err(_) => return Err(Error::Retire),
    };
    if released.released != FRAMES || released.failed != 0
        || pmm::statistics().allocated_frames != before
    {
        return Err(Error::Leak);
    }
    Ok(Report {
        pid,
        exit: live.exit.unwrap_or(Exit::BadFrame),
        syscalls: live.syscalls,
        frames: FRAMES,
        truncated: live.truncated,
        output: live.output,
        len: live.len,
    })
}

/// Rolling back an unpublished lease must free every frame.
fn rolled_back(report: crate::pmm_frame_batch::ReleaseReport, error: Error) -> Error {
    if report.released != FRAMES || report.failed != 0 { Error::Leak } else { error }
}

/// # Safety
/// `root` maps the running kernel, its stacks and the HHDM.
unsafe fn load_cr3(root: u64) {
    // SAFETY: the caller's contract.
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// End the running program: boot CR3 first, then back to run().
fn finish(exit: Exit) -> ! {
    // SAFETY: only reached from a trap taken while RUNNING, on the BSP
    // with interrupts off.
    let live = unsafe { &mut *LIVE.0.get() };
    live.exit = Some(exit);
    RUNNING.store(false, Ordering::Release);
    // SAFETY: the boot root maps the whole kernel.
    unsafe { load_cr3(live.boot_cr3) };
    compiler_fence(Ordering::SeqCst);
    // SAFETY: resume holds the stack pointer wolfos_app_enter saved; that
    // kernel stack was not used while the program ran (traps use RSP0).
    unsafe { wolfos_app_resume(live.resume) }
}

/// The INT 0x80 gate's Rust half (see user_syscall_entry).
#[unsafe(no_mangle)]
pub extern "C" fn wolfos_int80_syscall_dispatch(raw: *mut UserSyscallFrame) -> *mut UserSyscallFrame {
    if raw.is_null() || !RUNNING.load(Ordering::Acquire) {
        crate::serial::write_line("WOLFOS_APP_TRAP_ERROR reason=no_running_application");
        crate::halt_forever()
    }
    // SAFETY: the entry passes its own kernel-stack frame; RUNNING says a
    // program owns LIVE.
    let (frame, live) = unsafe { (&mut *raw, &mut *LIVE.0.get()) };
    let (root, _) = Cr3::read();
    let hardware = frame.hardware;
    if root.start_address().as_u64() != live.user_cr3
        || hardware.cs != live.user_cs
        || hardware.ss != live.user_ss
        || !(user_ring_entry::USER_MIN..user_ring_entry::USER_END).contains(&hardware.rip)
        || !user_syscall_abi::valid_user_rflags(hardware.rflags)
    {
        finish(Exit::BadFrame)
    }
    live.syscalls += 1;
    if live.syscalls > SYSCALL_BUDGET {
        finish(Exit::Budget)
    }
    let registers = &mut frame.registers;
    match user_syscall_abi::dispatch(registers.rax, registers.rdi, registers.rsi) {
        Outcome::Return(value) => registers.rax = value,
        Outcome::WriteByte(byte) => {
            if live.len < OUTPUT {
                live.output[live.len] = byte;
                live.len += 1;
            } else {
                live.truncated = true;
            }
            registers.rax = 0;
        }
        Outcome::ExitZero => finish(Exit::Status(0)),
        Outcome::ExitStatus(code) => finish(Exit::Status(code)),
    }
    raw
}

/// Called first by the exception handlers. A fault taken at CPL3 while a
/// program runs ends that program; any other fault returns to the
/// handler's usual report.
pub fn retire_on_user_fault(frame: &InterruptStackFrame, vector: u8, error: u64) {
    if frame.code_segment.0 & 3 == 3 && RUNNING.load(Ordering::Acquire) {
        finish(Exit::Fault { vector, error, rip: frame.instruction_pointer.as_u64() })
    }
}
