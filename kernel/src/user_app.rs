//! Ring 3 processes on the desktop (ADR-0340, ADR-0341).
//!
//! WolfShell's `run NAME` starts one of the programs that the build links
//! into the kernel image (user/apps/*.S) as a process. Each launch goes
//! through the same counted ELF launch transaction as the Ring 3 QEMU
//! acceptance flavors: strict ELF64 preflight, a fresh PMM lease sized by
//! the image, the payload staged into zeroed frames, page tables built and
//! audited, the kernel half grafted without user access, and an
//! `ActiveAddressSpace` owner published before its root is ever loaded.
//!
//! Up to `MAX` processes live at once, each in its own address space. The
//! desktop runs them on the boot CPU when it has no input to handle: one
//! time slice at a time, round robin. A slice ends at the next PIT tick
//! (100 Hz), so a program that never makes a system call is still
//! preempted; it also ends when the program yields, sleeps, exits or
//! faults at CPL3. Every slice loads the boot CR3 before the kernel goes
//! on, acknowledges the CPU as quiescent, and keeps a preempted program's
//! registers as a saved context registered with its owner. An ended or
//! killed process is retired and all its frames go back to the PMM.
//!
//! Programs read files of the desktop's volume with OPEN, READ and CLOSE,
//! and write in their own folder with CREATE and WRITE: the call stops
//! the slice and the desktop answers it between slices (`app_files`,
//! ADR-0343, ADR-0345).
//!
//! Slices go round the processes by weighted round robin: low, normal and
//! high priority run 1, 2 and 4 slices in a row (`run_queue`, ADR-0346).
//!
//! Limits: boot CPU only (no SMP placement yet), output is a byte stream
//! to the desktop.

use wolfos_model::{civil_time::{self, Wall}, packed, program_trap::{self, Answer, Own, Traps}};
use core::arch::global_asm;
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU64, AtomicU8, Ordering};
use x86_64::{
    instructions::segmentation::{Segment, DS, ES, FS, SS},
    registers::control::Cr3,
    structures::gdt::SegmentSelector,
};

use crate::{
    fpu_state, paging, pcid,
    address_space_retirement::{Phase, Ticket},
    ap_desktop, app_files, core_rest::{Step, Watch}, ipc_ports, shared_memory, smp_balance, user_heap, user_wide, win_calls,
    tlb_shootdown::{Round, ShootdownBarrier},
    desktop_shell::{Priority, ProcName},
    run_queue::RoundRobin,
    elf64_page_image::{self, PAGE_SIZE},
    elf_launch_transaction::{ElfLaunch, PayloadReady, Reserved, TablesReady},
    interrupts, kernel_half_shadow, legacy_pit, pmm,
    pmm_frame_batch::{FrameList, FrameSource},
    saved_context_retirement::ContextTicket,
    user_elf_launch_layout::{plan_bounded_with_budget, StaticLaunchLayout, MAX_BOUNDED_LOAD_PAGES, MAX_LEAVES, BOUNDED_TABLE_FRAMES},
    user_elf_page_tables::{LeafPages, OwnedLeafPage, TableBuffers},
    user_args, user_copy, user_trap::Fault,
    user_ring_entry::{self, Ring3Entry},
    user_syscall_abi::{self, InterruptReturn, Outcome, SavedGprs, UserSyscallFrame},
};

/// The programs that may have pages of their heap executable, never writable
/// at the same time, and say where they are to be: they load Windows' and
/// Linux' programs (ADR-0515, ADR-0541).
const LOADERS: [&str; 4] = ["win", "win32", "linux", "mac"];

/// Whether this is such a program as it came with the kernel; a file is not
/// for being called the same.
fn is_loader(name: &str, file: &[u8]) -> bool {
    LOADERS.contains(&name) && image(name) == Some(file)
}

/// Whose folder in `data` a program has as its own: its own name's, only that
/// the kernel's `win32` has the drive of `win`, whose programs start each other.
fn folder_of(name: ProcName, loader: bool) -> ProcName {
    if loader && name.as_str() == "win32" { ProcName::new("win") } else { name }
}

/// The programs the shell can start: name and a few words about it.
pub static PROGRAMS: [(&str, &str); 40] = [
    ("hello", "prints a greeting from Ring 3"),
    ("fault", "reads kernel memory and is stopped"),
    ("count", "counts to 5, sleeping between lines"),
    ("spin", "loops forever without system calls"),
    ("reader", "prints a file: reader [PATH]"),
    ("note", "saves its words in data/note"),
    ("paint", "draws in a window of its own"),
    ("heap", "maps, protects and unmaps memory"),
    ("pingd", "answers on the port named ping"),
    ("ping", "asks pingd for a pong"),
    ("cinfo", "the first program in C"),
    ("ls", "lists a folder: ls [PATH] (C)"),
    ("plot", "a live chart in a window (C)"),
    ("rinfo", "the system as a program sees it (Rust)"),
    ("board", "shares a page with whoever asks (C)"),
    ("peek", "reads board's page, read-only (Rust)"),
    ("cube", "a textured cube turning in 3D (Rust)"),
    ("simd", "checks its SSE and AVX registers stay its own"),
    ("gallery", "an image kept in WolfGPU, drawn three times (Rust)"),
    ("audiocheck", "reports WolfAudio status and exercises the consent boundary"),
    ("play", "plays a sound: play tone [HZ [MS]] | FILE.wav (C)"),
    ("record", "records from the microphone: record [MS] (C)"),
    ("fetch", "gets a page by HTTP: fetch HOST[:PORT][/PATH] (C)"),
    ("get", "gets a page by HTTPS or HTTP: get ADDRESS (Rust)"),
    ("store", "programs from publishers you trust: store (Rust)"),
    ("browse", "WolfBrowser, pages of the web: browse ADDRESS (Rust)"),
    ("print", "prints a PDF on a printer of the network: print FILE | print add NAME ADDRESS (Rust)"),
    ("ask", "sends a line and prints the answer: ask [-u] HOST PORT WORDS (Rust)"),
    ("serve", "is called by others: serve PORT FILE | serve -u PORT (Rust)"),
    ("today", "says the day and the time here: today [FILE to save it in] (C)"),
    ("family", "starts other programs, waits for them and ends one (Rust)"),
    ("disktest", "writes files, reads them back and checks them (C)"),
    ("calc", "a calculator: calc, calc SUM, calc 5 km in mi, calc -, calc graph sin x (Rust)"),
    ("view", "shows and changes pictures: view FILE|FOLDER (Rust)"),
    ("camera", "shows what a USB camera sees: camera [WxH] (Rust)"),
    ("media", "plays sounds: media FILE|FOLDER, with WAV, FLAC or MP3 (Rust)"),
    ("win", "runs a Windows program: win PROGRAM.exe [WORDS] (Rust)"),
    ("win32", "runs a program of 32-bit Windows, as win does: win32 PROGRAM.exe [WORDS] (Rust)"),
    ("linux", "runs a Linux program: linux PROGRAM [WORDS] (Rust)"),
    ("mac", "runs a program for macOS: mac PROGRAM [WORDS] (Rust)"),
];

/// Their ELF images, in the same order, packed (ADR-0562).
static PACKED: [&[u8]; PROGRAMS.len()] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-hello.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-fault.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-count.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-spin.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-reader.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-note.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-paint.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-heap.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-pingd.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-ping.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-cinfo.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-ls.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-plot.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-rinfo.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-board.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-peek.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-cube.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-simd.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-gallery.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-audiocheck.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-play.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-record.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-fetch.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-get.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-store.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-browse.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-print.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-ask.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-serve.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-today.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-family.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-disktest.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-calc.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-view.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-camera.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-media.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-win.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-win32.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-linux.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-app-mac.packed")),
];
/// Large parts of them, for those who ask (ADR-0575).
pub static PARTS: [&[u8]; wolfos_model::part_service::COUNT] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-part-plus.packed")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-part-plus32.packed")),
];
/// Where each is once it is unpacked, and after the last where they end.
const PLACES: [usize; PACKED.len() + 1] = {
    let mut places = [0; PACKED.len() + 1];
    let mut n = 0;
    while n < PACKED.len() {
        places[n + 1] = places[n] + packed::length(PACKED[n]);
        n += 1;
    }
    places
};
/// The images, each unpacked when it is first asked for and never changed again.
struct Images {
    room: UnsafeCell<[u8; PLACES[PACKED.len()]]>,
    states: [AtomicU8; PACKED.len()],
    /// What unpacking needs beside it, for one at a time.
    models: UnsafeCell<packed::Models>,
    in_use: AtomicBool,
}
// SAFETY: `get` gives a part of the room to one writer, and to readers only after
// that one is done.
unsafe impl Sync for Images {}
static IMAGES: Images = Images {
    room: UnsafeCell::new([0; PLACES[PACKED.len()]]),
    states: [const { AtomicU8::new(Images::PACKED) }; PACKED.len()],
    models: UnsafeCell::new(packed::Models::all(0)),
    in_use: AtomicBool::new(false),
};
impl Images {
    const PACKED: u8 = 0;
    const BUSY: u8 = 1;
    const READY: u8 = 2;

    fn get(&'static self, index: usize) -> Option<&'static [u8]> {
        let count = PLACES[index + 1] - PLACES[index];
        // SAFETY: inside the room, as `PLACES` ends where it does.
        let at = unsafe { self.room.get().cast::<u8>().add(PLACES[index]) };
        match self.states[index].compare_exchange(Self::PACKED, Self::BUSY, Ordering::Acquire, Ordering::Acquire) {
            Ok(_) => {
                if self.in_use.swap(true, Ordering::Acquire) {
                    self.states[index].store(Self::PACKED, Ordering::Release);
                    return None;
                }
                // SAFETY: only who made it busy has this part, until it is ready, and
                // only who set `in_use` has the models.
                let done = packed::unpack(PACKED[index], unsafe { core::slice::from_raw_parts_mut(at, count) }, unsafe { &mut *self.models.get() });
                self.in_use.store(false, Ordering::Release);
                done?;
                self.states[index].store(Self::READY, Ordering::Release);
            }
            Err(Self::READY) => {}
            Err(_) => return None,
        }
        // SAFETY: it is ready, and nobody writes there any more.
        Some(unsafe { core::slice::from_raw_parts(at, count) })
    }
}

/// Processes that can exist at once (ADR-0352): seven frames each at
/// launch, its heap's window (ADR-0438) as it asks for it.
pub const MAX: usize = 8;
/// The most frames one launch leases (ADR-0355): the root, PDPT, PD and
/// one to three page tables, up to `MAX_BOUNDED_LOAD_PAGES` LOAD pages and
/// the fresh stack page. A program's exact count comes from its ELF; the
/// built-in assembly programs (user/hello.ld) take seven.
pub const FRAMES: usize = BOUNDED_TABLE_FRAMES + MAX_LEAVES;
/// Table frames lead the lease: root, PDPT, PD, then the page tables.
const MIN_TABLES: usize = 4;
const ENTRIES: usize = 512;
const PAGE: u64 = 4096;
/// Free frames MEM_MAP leaves to the kernel and to programs that start: 4 MiB,
/// or a sixteenth of the machine's memory.
const fn kernel_reserve(frames: usize) -> usize {
    if frames / 16 > 1024 { frames / 16 } else { 1024 }
}
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
/// Initial RFLAGS: the reserved bit and IF, so the timer can preempt.
const USER_RFLAGS: u64 = 0x202;
/// Selector of the kernel data segment the GDT loads at boot.
const KERNEL_DATA: u16 = 0x10;
/// PIT rate: one tick is one time slice.
pub const TICK_HZ: u32 = 100;
/// The PIC master's remapped vector for IRQ0.
pub const TIMER_VECTOR: u8 = 0x20;
/// Bytes of output a process may have waiting for the desktop.
pub const OUTPUT: usize = 256;
/// Longest sleep one call may ask for, in ticks.
const MAX_SLEEP: u64 = 1000;

/// A call the desktop answers between slices (ADR-0343): the process
/// waits with its registers saved until `answer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub pid: u64,
    /// The program.
    pub name: ProcName,
    /// Whose folder is its own, in which it may write (ADR-0345): `folder_of`.
    pub folder: ProcName,
    pub number: u64,
    /// RDI, RSI, RDX.
    pub args: [u64; 3],
    /// The tick it was made at, for calls that may wait (ADR-0349).
    pub since: u64,
}

/// System calls beyond the base ABI (`user_syscall_abi`).
pub const SYS_YIELD: u64 = 20;
pub const SYS_GETPID: u64 = 21;
pub const SYS_SLEEP: u64 = 23;
/// CPU affinity (ADR-0365): AFFINITY_GET() is the caller's mask;
/// AFFINITY_SET(pid, mask) changes it, for the caller only (pid 0 or its
/// own); CPU() is the CPU the caller runs on.
pub const SYS_AFFINITY_GET: u64 = 60;
pub const SYS_AFFINITY_SET: u64 = 61;
pub const SYS_CPU: u64 = 62;
/// Seconds since 1970, in UTC or, with 1, local time (ADR-0433).
pub const SYS_TIME: u64 = 73;
/// No such device: TIME's answer without a clock.
const ENODEV: u64 = (-19i64) as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The program called EXIT_STATUS.
    Status(u32),
    /// The CPU raised this exception while the program ran at CPL3.
    Fault { vector: u8, error: u64, rip: u64 },
    /// Ended from the desktop (`kill`, WolfMonitor, Ctrl-C).
    Killed,
    /// A trap frame that did not belong to the running program.
    BadFrame,
    /// Its slice was on an AP that stopped answering (ADR-0367).
    CpuLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Full,
    NotReady,
    Image,
    NoSlot,
    Memory,
    Stage,
    Tables,
    Admission,
    Publish,
    NoSuchProcess,
    Args,
    /// A CPU mask that allows no CPU taking programs, or names one that is
    /// not there (ADR-0365).
    Affinity,
}

impl Error {
    pub fn reason(self) -> &'static str {
        match self {
            Error::Full => "too many processes",
            Error::NotReady => "the CPU is not set up for Ring 3",
            Error::Image => "the program image was refused",
            Error::NoSlot => "no free user address range",
            Error::Memory => "not enough free memory",
            Error::Stage => "the program could not be copied",
            Error::Tables => "its page tables failed the audit",
            Error::Admission => "the final image audit failed",
            Error::Publish => "its address space could not be published",
            Error::NoSuchProcess => "no such process",
            Error::Args => "too many or too long arguments",
            Error::Affinity => "that mask allows no CPU that runs programs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Until this tick.
    Sleeping(u64),
    Ended(Exit),
}

/// A process as the desktop sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub pid: u64,
    pub name: ProcName,
    pub state: State,
    /// Ticks it ran at CPL3.
    pub ticks: u64,
    pub syscalls: u64,
    pub frames: usize,
    /// Frames its launch leased: tables, LOAD pages and the stack.
    pub leased: usize,
    /// Frames its retirement returned to the PMM (ended processes).
    pub freed: usize,
    /// Heap frames, with their table, freed when it ended (ADR-0350).
    pub heap_freed: usize,
    /// Shared-region frames its end let go (ADR-0357): of regions no one
    /// could reach any more.
    pub shared_freed: usize,
    /// Slices it runs in a row each round (ADR-0346).
    pub priority: Priority,
    /// The CPU it runs on now: 0 the BSP, 1 and up an AP (ADR-0360). It
    /// may move between slices (ADR-0361).
    pub cpu: usize,
    /// Slices it ran.
    pub slices: u64,
    /// Times it moved to another CPU.
    pub migrations: u32,
    /// Once ended: each CPU that was ever given its root, bit per CPU.
    pub ran: u64,
    /// Once ended: the CPUs that acknowledged its retirement TLB round, or
    /// 0 when it ran on one CPU only and needed none.
    pub flushed: u64,
    /// The CPUs it may run on, bit per CPU (ADR-0365).
    pub affinity: u64,
}

/// Every CPU the desktop can use: a new process's affinity.
pub const ALL_CPUS: u64 = (1 << ap_desktop::CPUS) - 1;

type Owner = crate::active_address_space::ActiveAddressSpace<'static, PmmSource, FRAMES, { ap_desktop::CPUS }>;

struct Proc {
    info: Info,
    owner: Option<Owner>,
    root: u64,
    /// Page tables at the head of its lease: four, or five with a second
    /// page table (ADR-0355).
    tables: usize,
    /// Pages it mapped at run time (ADR-0350).
    heap: user_heap::Heap,
    /// Where a program that loads others puts them (ADR-0541).
    low: user_heap::Low,
    /// And where it puts what they set addresses aside for (ADR-0574).
    wide: user_wide::Wide,
    /// The same behind the low window, whose table it uses.
    behind: user_wide::Wide,
    /// Its heap may have executable pages: `is_loader`.
    loader: bool,
    /// Registers to resume with; registered as a saved context while the
    /// process is preempted, yielding or sleeping.
    frame: UserSyscallFrame,
    context: Option<ContextTicket>,
    output: [u8; OUTPUT],
    len: usize,
    /// Output was dropped because the desktop had not taken it yet.
    dropped: bool,
    /// A call waiting for the desktop's answer.
    request: Option<Request>,
    /// Killed while it ran on an AP: it ends when that slice does.
    kill: bool,
    /// Not ordered on its AP before this tick: a call that changes its
    /// page tables (a shared-memory grant to it) waits for it to be off.
    hold_until: u64,
    /// The tick it last moved to another CPU.
    moved_at: u64,
    /// Ended after running on more than one CPU: its owner keeps every
    /// frame until each of them acknowledges this round (ADR-0361).
    retiring: Option<Retiring>,
    /// Its x87, SSE and AVX registers between slices (ADR-0369).
    fpu: fpu_state::Area,
    /// Its process-context identifier and where its translations are kept.
    tlb: pcid::Tlb,
    /// Its slice was on an AP that stopped answering (ADR-0367): it may
    /// still run there, so its slot, frames and identifier are kept for
    /// good; it was reported ended once.
    stranded: bool,
    reported: bool,
    /// A slice of it came back from an AP: logged once, so a test can
    /// act on a program known to be running on an AP.
    seen_on_ap: bool,
    /// What it handles itself (ADR-0514).
    /// What the processor it runs on answers by itself (ADR-0565).
    own: Own,
}

/// A retirement TLB round in progress: the barrier the CPUs acknowledge in
/// (it stays in the process's slot, which does not move, until the round
/// is complete) and the round the owner published.
struct Retiring {
    barrier: ShootdownBarrier<{ ap_desktop::CPUS }>,
    round: Round,
    /// Whether an acknowledgement was refused: the frames are then kept.
    failed: bool,
}

/// Why a slice ended, set by the trap that ended it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    Preempted,
    Yield,
    Sleep(u64),
    /// A call for the desktop (ADR-0343).
    Request,
    Exit(Exit),
    /// A fault, with the registers saved.
    Fault(Fault),
}

struct Table {
    slots: [Option<Proc>; MAX],
    /// Slot of the running process, while RUNNING.
    current: usize,
    /// Weighted round robin over the slots (ADR-0346).
    queue: RoundRobin,
    boot_cr3: u64,
    user_cs: u64,
    user_ss: u64,
    /// Kernel stack pointer saved by wolfos_app_enter.
    resume: u64,
    leave: Option<Leave>,
    /// The tick the running slice started at.
    entered: u64,
    /// The HHDM offset the launches used.
    hhdm: u64,
    /// Memory shared between processes (ADR-0357).
    regions: shared_memory::Regions,
    /// Each AP's round robin, and the slice it runs: the process's slot,
    /// its CPU ticket and the AP's busy ticks when the slice was ordered (ADR-0360).
    ap_queues: [RoundRobin; ap_desktop::MAX_APS],
    ap_current: [Option<(usize, Ticket, u64)>; ap_desktop::MAX_APS],
    /// Whether each AP was last logged online.
    ap_announced: [bool; ap_desktop::MAX_APS],
    /// The slot whose retirement round each AP is acknowledging.
    ap_flushing: [Option<usize>; ap_desktop::MAX_APS],
    /// Whether the slice each AP runs was already called back.
    ap_recalled: [bool; ap_desktop::MAX_APS],
    /// Each AP's heartbeat as last seen, and whether it was taken out of
    /// use for not answering (ADR-0367).
    watch: [Watch; ap_desktop::MAX_APS],
    quarantined: [bool; ap_desktop::MAX_APS],
    /// What the balancer measured (ADR-0364).
    balance: Balance,
    /// Moves, recalls, completed retirement TLB rounds and their
    /// acknowledgements so far (ADR-0366).
    stats: Stats,
    /// Identifiers of live programs (ADR-0368).
    pcids: pcid::Pool,
}

#[derive(Clone, Copy)]
struct Stats {
    moves: u64,
    recalls: u64,
    rounds: u64,
    acks: u64,
    /// Slices that kept their program's translations (PCID, ADR-0368),
    /// and those that dropped them first.
    warm: u64,
    cold: u64,
    /// APs taken out of use (ADR-0367).
    faults: u64,
}

struct TableCell(UnsafeCell<Table>);
// SAFETY: only the BSP touches it, with interrupts off; the trap paths run
// while RUNNING, inside step(), which is itself called with interrupts off.
// The interrupt windows in `settle` are not RUNNING: the clock, keyboard
// and mouse handlers then touch only their own atomics and queues.
unsafe impl Sync for TableCell {}

static TABLE: TableCell = TableCell(UnsafeCell::new(Table {
    slots: [const { None }; MAX],
    current: 0,
    queue: RoundRobin::new(),
    boot_cr3: 0,
    user_cs: 0,
    user_ss: 0,
    resume: 0,
    leave: None,
    entered: 0,
    hhdm: 0,
    regions: shared_memory::Regions::new(),
    ap_queues: [const { RoundRobin::new() }; ap_desktop::MAX_APS],
    ap_current: [None; ap_desktop::MAX_APS],
    ap_announced: [false; ap_desktop::MAX_APS],
    ap_flushing: [None; ap_desktop::MAX_APS],
    ap_recalled: [false; ap_desktop::MAX_APS],
    watch: [Watch::new(); ap_desktop::MAX_APS],
    quarantined: [false; ap_desktop::MAX_APS],
    balance: Balance::new(),
    stats: Stats { moves: 0, recalls: 0, rounds: 0, acks: 0, warm: 0, cold: 0, faults: 0 },
    pcids: pcid::Pool::new(),
}));
/// True only while a process's CR3 is loaded and it may trap.
static RUNNING: AtomicBool = AtomicBool::new(false);
static NEXT_PID: AtomicU64 = AtomicU64::new(1);
static TICKS: AtomicU64 = AtomicU64::new(0);

fn table() -> &'static mut Table {
    // SAFETY: see TableCell; callers hold interrupts off.
    unsafe { &mut *TABLE.0.get() }
}

global_asm!(
    ".section .text",
    // rdi: a UserSyscallFrame (15 GPRs, then RIP CS RFLAGS RSP SS).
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
    "push qword ptr [rdi + 152]",
    "push qword ptr [rdi + 144]",
    "push qword ptr [rdi + 136]",
    "push qword ptr [rdi + 128]",
    "push qword ptr [rdi + 120]",
    "mov r15, [rdi + 0]",
    "mov r14, [rdi + 8]",
    "mov r13, [rdi + 16]",
    "mov r12, [rdi + 24]",
    "mov r11, [rdi + 32]",
    "mov r10, [rdi + 40]",
    "mov r9, [rdi + 48]",
    "mov r8, [rdi + 56]",
    "mov rbp, [rdi + 64]",
    "mov rsi, [rdi + 80]",
    "mov rdx, [rdi + 88]",
    "mov rcx, [rdi + 96]",
    "mov rbx, [rdi + 104]",
    "mov rax, [rdi + 112]",
    "mov rdi, [rdi + 72]",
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
    // IRQ0 from either ring: the same 15-register frame as INT 0x80.
    ".global wolfos_app_irq0_entry",
    ".type wolfos_app_irq0_entry, @function",
    "wolfos_app_irq0_entry:",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rbp",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "and rsp, -16",
    "cld",
    "call wolfos_app_irq0_dispatch",
    "mov rsp, rax",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rbp",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "iretq",
    ".size wolfos_app_irq0_entry, .-wolfos_app_irq0_entry",
);

unsafe extern "C" {
    fn wolfos_app_enter(frame: *const UserSyscallFrame, resume: *mut u64);
    fn wolfos_app_resume(stack: u64) -> !;
    fn wolfos_app_irq0_entry();
}

// The entries push exactly this frame; wolfos_app_enter reads it.
const _: () = assert!(core::mem::size_of::<UserSyscallFrame>() == user_syscall_abi::FRAME_BYTES);
const _: () = assert!(user_syscall_abi::GPR_BYTES == 15 * 8);

/// Enter CPL3 with `frame`, saving the kernel stack pointer at `resume`;
/// returns when a trap resumes through `resume` (ADR-0360: the APs' slices
/// use the same entry as the BSP's).
///
/// # Safety
/// The current CR3 maps the program and the whole kernel; the frame is a
/// checked CPL3 frame; every way back calls `resume` with that pointer.
pub unsafe fn enter(frame: &UserSyscallFrame, resume: *mut u64) {
    // SAFETY: the caller's contract.
    unsafe { wolfos_app_enter(frame, resume) }
}

/// Come back from CPL3 to the `enter` that saved `stack`.
///
/// # Safety
/// `stack` is the value that `enter` saved on this CPU for the slice that
/// is ending, and the boot CR3 is loaded.
pub unsafe fn resume(stack: u64) -> ! {
    // SAFETY: the caller's contract.
    unsafe { wolfos_app_resume(stack) }
}

/// After a trap from CPL3: SS is null and DS and ES may be cleared.
pub fn kernel_segments() {
    // SAFETY: KERNEL_DATA is the kernel data descriptor in the BSP's GDT
    // and in each AP's, which are built in the same order.
    unsafe {
        let data = SegmentSelector(KERNEL_DATA);
        SS::set_reg(data);
        DS::set_reg(data);
        ES::set_reg(data);
    }
}

/// The IDT entry for IRQ0 on the desktop.
pub fn irq0_address() -> x86_64::VirtAddr {
    x86_64::VirtAddr::new(wolfos_app_irq0_entry as *const () as usize as u64)
}

/// How many leases can hold frames at once: one a slot of the table, and
/// the one a launch prepares.
const LISTS: usize = MAX + 1;
/// Each lease's frames (ADR-0462), outside the stack the launch runs on.
struct Lists(core::cell::UnsafeCell<[[u64; FRAMES]; LISTS]>);
// SAFETY: list `at` is reached only through the one `LeaseList` that took
// bit `at` of `LISTS_TAKEN`.
unsafe impl Sync for Lists {}
static LEASES: Lists = Lists(core::cell::UnsafeCell::new([[0; FRAMES]; LISTS]));
static LISTS_TAKEN: AtomicU64 = AtomicU64::new(0);

/// One list of `LEASES`, of which this uses `N`.
pub struct LeaseList<const N: usize>(usize);

impl<const N: usize> LeaseList<N> {
    const FITS: () = assert!(N <= FRAMES && LISTS <= 64);
    fn at(&self) -> *mut [u64; N] {
        // `N <= FRAMES`, checked when this is compiled.
        let () = Self::FITS;
        // SAFETY: `new` gives only places in the array.
        unsafe { (&raw mut (*LEASES.0.get())[self.0]).cast() }
    }
}

impl<const N: usize> FrameList<N> for LeaseList<N> {
    fn new() -> Option<Self> {
        let mut taken = LISTS_TAKEN.load(Ordering::Relaxed);
        loop {
            let at = (0..LISTS).find(|at| taken & 1 << at == 0)?;
            match LISTS_TAKEN.compare_exchange_weak(taken, taken | 1 << at, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => {
                    let mut list = Self(at);
                    list.get_mut().fill(0);
                    return Some(list);
                }
                Err(now) => taken = now,
            }
        }
    }
    fn get(&self) -> &[u64; N] {
        // SAFETY: this is the list's only owner, and it is borrowed.
        unsafe { &*self.at() }
    }
    fn get_mut(&mut self) -> &mut [u64; N] {
        // SAFETY: this is the list's only owner, and it is borrowed alone.
        unsafe { &mut *self.at() }
    }
}

impl<const N: usize> Drop for LeaseList<N> {
    fn drop(&mut self) {
        LISTS_TAKEN.fetch_and(!(1 << self.0), Ordering::Release);
    }
}

pub struct PmmSource;
impl FrameSource for PmmSource {
    type List<const N: usize> = LeaseList<N>;
    fn allocate(&mut self) -> Option<u64> {
        pmm::allocate_frame()
    }
    fn release(&mut self, frame: u64) -> bool {
        pmm::free_frame(frame).is_ok()
    }
}

/// Each owner holds its own borrow of the zero-sized PMM source.
fn source_owner() -> &'static mut PmmSource {
    // SAFETY: PmmSource has no bytes; a dangling, aligned pointer is a
    // valid unique reference to a zero-sized value.
    unsafe { &mut *core::ptr::NonNull::<PmmSource>::dangling().as_ptr() }
}

/// Start the 100 Hz PIT that ends each time slice. The caller unmasks
/// IRQ0 once the IDT holds `irq0_address`.
pub fn start_clock() {
    // Program registers are set up before the clock starts: each AP waits
    // for the first tick, then sets up the same mode (ADR-0369).
    let tlb = pcid::setup_bsp();
    crate::serial::write_fmt(format_args!(
        "WOLFOS_APP_PCID cpuid_pcid={} cpuid_invpcid={} enabled={} invpcid={}\n",
        u8::from(tlb.pcid), u8::from(tlb.invpcid), u8::from(pcid::enabled()), u8::from(pcid::invpcid()),
    ));
    let mode = fpu_state::setup_bsp();
    let (xcr0, bytes) = match mode {
        fpu_state::Mode::Xsave { xcr0, bytes } => (xcr0, bytes),
        fpu_state::Mode::Fxsr => (0, 512),
        fpu_state::Mode::Off => (0, 0),
    };
    crate::serial::write_fmt(format_args!("WOLFOS_APP_FPU mode={} xcr0={xcr0:#x} bytes={bytes}\n", mode.name()));
    legacy_pit::set(legacy_pit::MODE2_RATE, legacy_pit::divisor(TICK_HZ));
}

/// The time of day (ADR-0433): `civil_time::Wall`'s base, and the user's
/// time zone in minutes east of UTC.
static WALL: AtomicU64 = AtomicU64::new(0);
static ZONE: AtomicU64 = AtomicU64::new(0);

/// The clock chip says it is `unix` now.
pub fn set_wall(unix: u64) {
    let mut wall = Wall::with(WALL.load(Ordering::Relaxed));
    wall.follow(unix, ticks());
    WALL.store(wall.base(), Ordering::Relaxed);
}

/// Seconds since 1970 in UTC, if the machine has a clock.
pub fn wall() -> Option<u64> {
    wall_hundredths().map(|now| now / Wall::HZ)
}
/// The same in hundredths of a second.
fn wall_hundredths() -> Option<u64> {
    Wall::with(WALL.load(Ordering::Relaxed)).hundredths(ticks())
}

/// The time zone programs are told local time in.
pub fn set_zone(zone: i16) {
    ZONE.store(zone as u64, Ordering::Relaxed);
}

/// PIT ticks since `start_clock`.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

fn page<'a, T>(hhdm: u64, physical: u64) -> &'a mut T {
    // SAFETY: callers pass frames they own through the PMM lease; the HHDM
    // maps all of physical memory supervisor-only.
    unsafe { &mut *((hhdm + physical) as *mut T) }
}

/// A built-in program's ELF image.
pub fn image(name: &str) -> Option<&'static [u8]> {
    PROGRAMS.iter().position(|(known, _)| *known == name).and_then(|index| IMAGES.get(index))
}

/// Start `image` (a built-in program's, or an ELF file's bytes) as a new
/// process called `name`; it runs in later slices. The image is only
/// read during the launch, so it may be a reused buffer. `args` are its
/// arguments, each NUL-terminated (`user_args`, ADR-0344).
pub fn spawn(name: &str, image: &[u8], hhdm: u64, args: &[u8]) -> Result<u64, Error> {
    without_interrupts(|| {
        let t = table();
        let free = t.slots.iter().position(Option::is_none).ok_or(Error::Full)?;
        let mut proc = launch(ProcName::new(name), image, hhdm, args)?;
        let pid = proc.info.pid;
        proc.info.cpu = place(t);
        // No identifier free: its slices drop their translations, as
        // without PCID.
        let id = if pcid::enabled() { t.pcids.take().unwrap_or(0) } else { 0 };
        proc.tlb = pcid::Tlb::new(id);
        t.slots[free] = Some(proc);
        Ok(pid)
    })
}

/// The CPU a new process runs on (ADR-0360): the online AP with the
/// fewest live processes, the lowest on a tie; the BSP when no AP is
/// online, which keeps the desktop's own work there.
fn place(t: &mut Table) -> usize {
    let online: [bool; ap_desktop::CPUS] = core::array::from_fn(|cpu| cpu > 0 && ap_online(t, cpu));
    (1..ap_desktop::CPUS)
        .filter(|&cpu| online[cpu])
        .min_by_key(|&cpu| {
            t.slots.iter().flatten().filter(|p| p.info.cpu == cpu && !matches!(p.info.state, State::Ended(_))).count()
        })
        .unwrap_or(0)
}

/// Whether AP `cpu` takes programs. Its coming online is logged once,
/// when the desktop first sees it: at the latest before a program is
/// placed.
fn ap_online(t: &mut Table, cpu: usize) -> bool {
    let online = ap_desktop::online(cpu, t.user_cs, t.user_ss) && !t.quarantined[cpu - 1];
    if online && !t.ap_announced[cpu - 1] {
        t.ap_announced[cpu - 1] = true;
        crate::serial::write_fmt(format_args!("WOLFOS_SMP_DESKTOP_AP cpu={cpu} online=1\n"));
    }
    online
}

/// Call the slice of the process in slot `index` back from its AP at once
/// with an IPI (ADR-0362), once per slice; logged with `why`. Nothing if it
/// does not run on an AP now.
fn recall(index: usize, why: &str) {
    let t = table();
    for slot in 0..ap_desktop::MAX_APS {
        let cpu = slot + 1;
        if !matches!(t.ap_current[slot], Some((at, _, _)) if at == index) || t.ap_recalled[slot] {
            continue;
        }
        if ap_desktop::recall(cpu) {
            t.ap_recalled[slot] = true;
            t.stats.recalls += 1;
            let pid = t.slots[index].as_ref().map_or(0, |p| p.info.pid);
            crate::serial::write_fmt(format_args!("WOLFOS_APP_RECALL pid={pid} cpu={cpu} why={why}\n"));
        }
    }
}

/// Whether the process in slot `index` runs on an AP now.
fn on_ap(t: &Table, index: usize) -> bool {
    t.ap_current.iter().flatten().any(|(at, _, _)| *at == index)
}

fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    x86_64::instructions::interrupts::without_interrupts(f)
}

fn launch(name: ProcName, image: &[u8], hhdm: u64, args: &[u8]) -> Result<Proc, Error> {
    if hhdm == 0 || !interrupts::verify_ring3_preconditions() {
        return Err(Error::NotReady);
    }
    let (table_count, total) = counted(image)?;
    let (boot, _) = Cr3::read();
    let boot_cr3 = boot.start_address().as_u64();
    let source: &[u64; ENTRIES] = page(hhdm, boot_cr3);
    let slot = (1..256).find(|at| source[*at] == 0).ok_or(Error::NoSlot)?;
    let tx = prepare(image, hhdm, slot, table_count, total)?;
    let mut frames = [0u64; FRAMES];
    frames[..total].copy_from_slice(tx.leased_frames());
    let frames = &frames[..total];

    // Final admission: every LOAD byte, the zeroed stack, the user PML4
    // entry and a kernel half that CPL3 cannot touch.
    let root: &mut [u64; ENTRIES] = page(hhdm, frames[0]);
    let user_entry = frames[1] | PRESENT | WRITE | USER;
    if root[slot] == 0 {
        root[slot] = user_entry;
    }
    let admitted = loads_admitted(&tx.recipe().launch().layout, image, hhdm, &frames[table_count..total - 1]);
    let graft = kernel_half_shadow::graft_kernel_half(source, root, slot, user_entry, frames);
    let admitted = admitted
        && elf64_page_image::audit_zeroed_stack(page(hhdm, frames[total - 1])).is_ok()
        && root[slot] == user_entry
        && matches!(graft, Ok(count) if count >= 1)
        && kernel_half_shadow::audit_kernel_half(source, root, slot, user_entry, frames) == graft
        && root[256..].iter().all(|entry| entry & USER == 0)
        && root[..256].iter().filter(|entry| **entry != 0).count() == 1;
    // The audited zero stack page gets the name and arguments at its top.
    let start = if admitted {
        user_args::place(page(hhdm, frames[total - 1]), tx.recipe().stack_page(), name.as_str().as_bytes(), args)
    } else {
        None
    };
    let Some(start) = start else {
        let error = if admitted { Error::Args } else { Error::Admission };
        return Err(rolled_back(tx.abort(), total, error));
    };
    let (user_cs, user_ss, rsp0) = interrupts::ring3_cpu_state();
    let rip = tx.recipe().entry();
    let quota = user_heap::quota(pmm::statistics().total_frames);
    let contract = user_ring_entry::validate_interruptible(Ring3Entry {
        rip,
        user_rsp: start.rsp,
        kernel_rsp0: rsp0,
        user_cs,
        user_ss,
        rflags: USER_RFLAGS,
    });
    if contract.is_err() {
        return Err(rolled_back(tx.abort(), total, Error::Admission));
    }


    let pid = NEXT_PID.fetch_add(1, Ordering::AcqRel);
    // SAFETY: every frame came from this lease, was zeroed, staged and
    // audited above; no CPU has loaded the root, PCID is off and the user
    // leaves are not global. Only step() loads it, through the owner's
    // reservations.
    let owner = match unsafe { tx.publish::<{ ap_desktop::CPUS }>(pid, boot_cr3) } {
        Ok(owner) => owner,
        Err((tx, _)) => return Err(rolled_back(tx.abort(), total, Error::Publish)),
    };
    if !owner.matches_process_lease_counted(pid, frames[0], frames)
        || !owner.matches_trusted_supervisor_root(boot_cr3)
        || owner.leased_frames() != frames
    {
        // Published but wrong: keep the frames rather than guess.
        return Err(Error::Publish);
    }
    let t = table();
    t.boot_cr3 = boot_cr3;
    t.hhdm = hhdm;
    t.user_cs = u64::from(user_cs);
    t.user_ss = u64::from(user_ss);
    Ok(Proc {
        info: Info {
            pid,
            name,
            state: State::Ready,
            ticks: 0,
            syscalls: 0,
            frames: total,
            leased: total,
            freed: 0,
            heap_freed: 0,
            shared_freed: 0,
            cpu: 0,
            slices: 0,
            migrations: 0,
            ran: 0,
            flushed: 0,
            affinity: ALL_CPUS,
            priority: Priority::Normal,
        },
        owner: Some(owner),
        root: frames[0],
        tables: table_count,
        // The window hangs from the image's own page directory.
        heap: user_heap::Heap::new(frames[2], rip, quota),
        low: user_heap::Low::new(frames[0], quota),
        wide: user_wide::Wide::new(frames[0], quota),
        behind: user_wide::Wide::behind(quota),
        loader: is_loader(name.as_str(), image),
        frame: UserSyscallFrame {
            registers: SavedGprs { rdi: start.argc, rsi: start.argv, ..SavedGprs::default() },
            hardware: InterruptReturn {
                rip,
                cs: u64::from(user_cs),
                rflags: USER_RFLAGS,
                rsp: start.rsp,
                ss: u64::from(user_ss),
            },
        },
        context: None,
        output: [0; OUTPUT],
        len: 0,
        dropped: false,
        request: None,
        kill: false,
        hold_until: 0,
        moved_at: 0,
        retiring: None,
        fpu: fpu_state::Area::initial(),
        tlb: pcid::Tlb::new(0),
        stranded: false,
        reported: false,
        seen_on_ap: false,
        own: Own { short: is_loader(name.as_str(), image), ..Own::NONE },
    })
}

/// Rolling back an unpublished lease must free every frame.
type Launch<'a, Stage> = ElfLaunch<'static, 'a, PmmSource, FRAMES, Stage>;

/// The page tables and the frames in all that `image` takes. This and the
/// next three are functions of their own so that their plans and lists of
/// pages are not on the stack together (ADR-0441).
#[inline(never)]
fn counted(image: &[u8]) -> Result<(usize, usize), Error> {
    let frames = plan_bounded_with_budget(image).map_err(|_| Error::Image)?.frames;
    let (tables, loads, total) = (frames.table_frames, frames.load_frames, frames.total_frames);
    if !(MIN_TABLES..=BOUNDED_TABLE_FRAMES).contains(&tables)
        || !(1..=MAX_BOUNDED_LOAD_PAGES).contains(&loads)
        || total != tables + loads + 1
        || total > FRAMES
        || !frames.matches_exact_lease(tables, total)
    {
        return Err(Error::Image);
    }
    Ok((tables, total))
}

/// Lease the frames, clear them, and fill the pages and the page tables.
#[inline(never)]
fn prepare(image: &[u8], hhdm: u64, slot: usize, table_count: usize, total: usize) -> Result<Launch<'_, TablesReady>, Error> {
    let tx = ElfLaunch::<_, FRAMES, Reserved>::reserve(source_owner(), image, slot)
        .map_err(|_| Error::Memory)?;
    if tx.leased_frames().len() != total {
        return Err(rolled_back(tx.abort(), total, Error::Memory));
    }
    for &frame in tx.leased_frames() {
        page::<[u8; PAGE_SIZE]>(hhdm, frame).fill(0);
    }
    let mut frames = [0u64; BOUNDED_TABLE_FRAMES];
    frames[..table_count].copy_from_slice(&tx.leased_frames()[..table_count]);

    let tx = match stage(tx, hhdm, table_count) {
        Ok(tx) => tx,
        Err(tx) => return Err(rolled_back(tx.abort(), total, Error::Stage)),
    };
    let mut tables = TableBuffers {
        pml4: page(hhdm, frames[0]),
        pdpt: page(hhdm, frames[1]),
        pd: page(hhdm, frames[2]),
        pts: core::array::from_fn(|n| (3 + n < table_count).then(|| page(hhdm, frames[3 + n]))),
    };
    tx.build_tables(&mut tables).map_err(|(tx, _)| rolled_back(tx.abort(), total, Error::Tables))
}

/// A launch's LOAD pages in its lease's frames, through the HHDM.
struct LoadFrames<'a> {
    frames: &'a [u64],
    hhdm: u64,
}

impl elf64_page_image::Backings for LoadFrames<'_> {
    fn count(&self) -> usize {
        self.frames.len()
    }
    fn page_mut(&mut self, at: usize) -> &mut [u8; PAGE_SIZE] {
        page(self.hhdm, self.frames[at])
    }
}

impl LeafPages for LoadFrames<'_> {
    fn frame(&self, at: usize) -> u64 {
        self.frames[at]
    }
}

/// Each LOAD page, in the recipe's order, then the stack, last.
#[inline(never)]
fn stage<'a>(tx: Launch<'a, Reserved>, hhdm: u64, tables: usize) -> Result<Launch<'a, PayloadReady>, Launch<'a, Reserved>> {
    let mut frames = [0u64; FRAMES];
    let count = tx.leased_frames().len();
    frames[..count].copy_from_slice(tx.leased_frames());
    let frames = &frames[..count];
    let Some((&last, loads)) = frames.get(tables..).and_then(<[u64]>::split_last) else { return Err(tx) };
    let mut stack = OwnedLeafPage { physical_frame: last, bytes: page(hhdm, last) };
    match tx.stage_payload(&mut LoadFrames { frames: loads, hhdm }, &mut stack) {
        Ok((tx, _)) => Ok(tx),
        Err((tx, _)) => Err(tx),
    }
}

/// Whether every LOAD page in `frames` holds the image's bytes, all of them
/// and nothing else.
#[inline(never)]
fn loads_admitted(layout: &StaticLaunchLayout, image: &[u8], hhdm: u64, frames: &[u64]) -> bool {
    layout.load_pages() == frames.len()
        && elf64_page_image::audit_pages(
            image,
            frames.len(),
            |at| layout.load(at),
            |at| frames.get(at).map(|&frame| &*page::<[u8; PAGE_SIZE]>(hhdm, frame)),
        ) == Ok(frames.len())
}

fn rolled_back(report: crate::pmm_frame_batch::ReleaseReport, total: usize, error: Error) -> Error {
    if report.released != total || report.failed != 0 { Error::Memory } else { error }
}

/// # Safety
/// `root` maps the running kernel, its stacks and the HHDM.
unsafe fn load_cr3(root: u64) {
    // SAFETY: the caller's contract.
    unsafe { core::arch::asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// Whether `proc` may run a slice at tick `now`.
fn ready(proc: &Proc, now: u64) -> bool {
    proc.request.is_none()
        && match proc.info.state {
            State::Ready => true,
            State::Sleeping(until) => until <= now,
            State::Ended(_) => false,
        }
}

/// When `step` and `run_aps` have something to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Demand {
    Now,
    /// At each tick: another CPU runs a program, or one waits for an answer.
    Tick,
    /// At this tick at the earliest; `u64::MAX` for none.
    At(u64),
}

/// The tick `run_aps` was last called at.
static PASSED: AtomicU64 = AtomicU64::new(0);

pub fn demand() -> Demand {
    let now = ticks();
    without_interrupts(|| {
        let t = table();
        let mut demand = Demand::At(u64::MAX);
        for slot in (0..ap_desktop::MAX_APS).filter(|&slot| !t.quarantined[slot]) {
            match ap_desktop::state(slot + 1) {
                ap_desktop::LOADED | ap_desktop::DONE | ap_desktop::FLUSHED => return Demand::Now,
                _ if t.ap_current[slot].is_some() || t.ap_flushing[slot].is_some() => demand = Demand::Tick,
                _ => {}
            }
        }
        // An AP out of use never gives back the slice or the TLB round it
        // holds: waiting for either would keep the BSP awake for good.
        let lost = |index| {
            (0..ap_desktop::MAX_APS).any(|slot| t.quarantined[slot] && t.ap_flushing[slot] == Some(index))
        };
        for (index, p) in t.slots.iter().enumerate() {
            let Some(p) = p else { continue };
            if p.retiring.is_some() {
                if !lost(index) && !t.ap_flushing.contains(&Some(index)) {
                    return Demand::Now;
                }
            } else if ready(p, now) {
                // A ready process of a busy AP waits for its turn there.
                if p.info.cpu == 0 || ap_desktop::state(p.info.cpu) == ap_desktop::IDLE {
                    return Demand::Now;
                }
                demand = Demand::Tick;
            } else {
                match (p.info.state, demand) {
                    (State::Ended(_), _) => {}
                    (State::Sleeping(until), Demand::At(at)) if p.request.is_none() && !p.kill => demand = Demand::At(at.min(until)),
                    _ => demand = Demand::Tick,
                }
            }
        }
        match demand {
            Demand::Tick if now > PASSED.load(Ordering::Relaxed) => Demand::Now,
            _ => demand,
        }
    })
}

/// Sleep until an interrupt, or an AP has something to do, or a while after
/// tick `until`. Interrupts are off before and on after.
pub fn rest(until: u64) {
    ap_desktop::rest(|| {
        if !crate::idle_clock::nap(until) {
            crate::cpu_speed::sleep();
        }
    });
    x86_64::instructions::interrupts::enable();
}

/// The clock went on by so many ticks without telling.
pub fn skip_ticks(skipped: u64) {
    TICKS.fetch_add(skipped, Ordering::Relaxed);
    ap_desktop::skip(skipped);
}

/// Run one time slice of the next runnable process. False if none is.
/// Interrupts are off on return.
pub fn step() -> bool {
    x86_64::instructions::interrupts::disable();
    let now = ticks();
    let t = table();
    let weights: [Option<u8>; MAX] = core::array::from_fn(|i| {
        t.slots[i]
            .as_ref()
            .filter(|p| p.info.cpu == 0 && p.info.affinity & 1 != 0 && ready(p, now))
            .map(|p| p.info.priority.weight())
    });
    let Some(index) = t.queue.pick(&weights) else {
        return false;
    };
    let boot = t.boot_cr3;
    let proc = t.slots[index].as_mut().expect("chosen slot holds a process");
    let Some(owner) = proc.owner.as_mut() else { return false };
    // A preempted program resumes through its registered saved context;
    // a new one takes a fresh reservation.
    let ticket = match proc.context.take() {
        Some(context) => match owner.reserve_saved_resume(context, 0) {
            // SAFETY: the saved frame is copied below and never resumed
            // again, so revoking its ticket first is exact.
            Ok(ticket) if unsafe { owner.revoke_saved_context(context) }.is_ok() => ticket,
            _ => return end(index, Exit::BadFrame),
        },
        None => match owner.reserve_cpu(0) {
            Ok(ticket) => ticket,
            Err(_) => return end(index, Exit::BadFrame),
        },
    };
    let frame = proc.frame;
    proc.info.state = State::Ready;
    proc.info.slices += 1;
    let root = proc.root;
    let (cr3, warm) = proc.tlb.enter(root, 0, pcid::enabled(), paging::live_maps());
    count_entry(t, cr3 != root, warm);
    t.current = index;
    t.leave = None;
    t.entered = ticks();
    compiler_fence(Ordering::SeqCst);
    // SAFETY: the published root maps the kernel half exactly as the boot
    // root does, so this code, its stack and the RSP0 stack stay mapped.
    // With PCID, `cr3` adds the program's identifier, and the no-flush bit
    // only while this CPU's translations for it are right.
    unsafe { load_cr3(cr3) };
    let (now_cr3, _) = Cr3::read();
    let owner = t.slots[index].as_mut().and_then(|p| p.owner.as_mut()).expect("owner");
    if now_cr3.start_address().as_u64() != root || owner.confirm_active(ticket, root).is_err() {
        // SAFETY: the boot root maps everything the kernel uses.
        unsafe { load_cr3(boot) };
        let _ = owner.acknowledge_quiescent(ticket, boot);
        return end(index, Exit::BadFrame);
    }
    // Its own registers, never the last program's (ADR-0369).
    if let Some(proc) = t.slots[index].as_ref() {
        fpu_state::restore(&proc.fpu);
        set_bases(Bases::NONE, Bases::of(&proc.own));
        if proc.loader {
            user_segments(proc.frame.hardware.ss, Bases::of(&proc.own));
        }
    }
    RUNNING.store(true, Ordering::Release);
    // SAFETY: the frame passed the Ring 3 entry contract at launch or was
    // saved from this process's own CPL3 trap; every way back loads the
    // boot CR3 and resumes here through wolfos_app_resume.
    unsafe { wolfos_app_enter(&frame, &raw mut t.resume) };
    compiler_fence(Ordering::SeqCst);
    // The kernel is soft-float: the registers still hold the program's.
    if let Some(proc) = table().slots[index].as_mut() {
        set_bases(Bases::of(&proc.own), Bases::NONE);
        fpu_state::save(&mut proc.fpu);
    }
    // A CPL3 trap leaves SS null and may clear DS/ES: load them again.
    // SAFETY: KERNEL_DATA is the boot GDT's kernel data descriptor.
    unsafe {
        let data = SegmentSelector(KERNEL_DATA);
        SS::set_reg(data);
        DS::set_reg(data);
        ES::set_reg(data);
    }
    let t = table();
    let mut leave = t.leave.take().unwrap_or(Leave::Exit(Exit::BadFrame));
    let hhdm = t.hhdm;
    let (now_cr3, _) = Cr3::read();
    let current = now_cr3.start_address().as_u64();
    let proc = t.slots[index].as_mut().expect("running slot holds a process");
    let owner = proc.owner.as_mut().expect("running process has an owner");
    if current != boot || owner.acknowledge_quiescent(ticket, current).is_err() {
        return end(index, Exit::BadFrame);
    }
    leave = handed(proc, hhdm, t.user_cs, leave);
    let owner = proc.owner.as_mut().expect("running process has an owner");
    match leave {
        Leave::Exit(exit) => return end(index, exit),
        Leave::Fault(_) => return end(index, Exit::BadFrame),
        Leave::Preempted | Leave::Yield | Leave::Sleep(_) | Leave::Request => match owner.register_saved_context(0) {
            Ok(context) => proc.context = Some(context),
            Err(_) => return end(index, Exit::BadFrame),
        },
    }
    if let Leave::Sleep(until) = leave {
        proc.info.state = State::Sleeping(until);
    }
    true
}

/// Serve the APs' slices (ADR-0360): let a loaded slice run once its
/// owner confirms the CPU, take back what a done slice brought, and order
/// the next slice on an idle AP. Called by the desktop between its own
/// work; never waits for an AP.
pub fn run_aps() {
    PASSED.store(ticks(), Ordering::Relaxed);
    without_interrupts(|| {
        watch_aps();
        advance_retirements();
        balance();
        // One budget for every AP's handovers in this pass, so that more
        // APs never keep interrupts off longer.
        let mut budget = SETTLE_SPINS;
        for slot in (0..ap_desktop::MAX_APS).filter(|&slot| !table().quarantined[slot]) {
            serve_ap(slot + 1, &mut budget);
        }
        keep_slices();
    })
}

/// Have no program run on any AP, and nothing asked of one, for the machine is
/// to sleep (ADR-0506): what they run comes back after its slice, and nothing is
/// ordered any more. False if that is not so within a second. Interrupts are
/// off on return.
#[cfg(protected_desktop)]
pub fn quiet_aps() -> bool {
    let until = ticks() + u64::from(TICK_HZ);
    loop {
        x86_64::instructions::interrupts::disable();
        watch_aps();
        advance_retirements();
        let mut quiet = true;
        for cpu in online_aps() {
            ap_desktop::keep(cpu, false);
            match ap_desktop::state(cpu) {
                ap_desktop::LOADED => confirm_on_ap(cpu),
                ap_desktop::DONE => {
                    done_on_ap(cpu);
                }
                _ => {}
            }
            let t = table();
            quiet &= ap_desktop::state(cpu) == ap_desktop::IDLE && t.ap_current[cpu - 1].is_none() && t.ap_flushing[cpu - 1].is_none();
        }
        if quiet || ticks() > until {
            return quiet;
        }
        x86_64::instructions::interrupts::enable();
        core::hint::spin_loop();
    }
}

/// The APs that wait for work, whether or not a program ever ran on them.
#[cfg(protected_desktop)]
pub fn online_aps() -> impl Iterator<Item = usize> {
    let lost = table().quarantined;
    (1..=ap_desktop::MAX_APS).filter(move |&cpu| ap_desktop::serves(cpu) && !lost[cpu - 1])
}

/// AP `cpu`, which ran nothing, did not come back from the machine's sleep.
#[cfg(protected_desktop)]
pub fn lose_ap(cpu: usize) {
    quarantine(cpu);
}

/// The boot CPU's time-stamp counter, less what it counted, or lost, while the
/// machine slept: it goes on with the clock's ticks.
pub fn cycles() -> u64 {
    // SAFETY: every x86-64 CPU has it.
    unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(SLEPT.load(Ordering::Relaxed))
}
static SLEPT: AtomicU64 = AtomicU64::new(0);

/// The machine slept since `cycles` said `before`.
#[cfg(protected_desktop)]
pub fn slept_since(before: u64) {
    SLEPT.fetch_add(cycles().wrapping_sub(before), Ordering::Relaxed);
}

/// Watch each AP's heartbeat (ADR-0367). An AP beats each time it looks
/// for work, at each slice and at each clock interrupt it takes from a
/// program, so one that runs a program beats at least every two ticks. If
/// it stands still its slice is called back. One without a program sleeps
/// (ADR-0461), so it is rung for a beat about once a second. An AP that
/// answers neither is taken out of use.
fn watch_aps() {
    let t = table();
    let now = ticks();
    for slot in 0..ap_desktop::MAX_APS {
        let cpu = slot + 1;
        if t.quarantined[slot] || !t.ap_announced[slot] {
            continue;
        }
        let running = ap_desktop::state(cpu) == ap_desktop::GO;
        match t.watch[slot].look(ap_desktop::beat(cpu), running, now) {
            Step::Nothing => {}
            Step::Ask => ap_desktop::ring(cpu),
            Step::Recall => {
                crate::serial::write_fmt(format_args!("WOLFOS_SMP_CORE_STALL cpu={cpu} state=running\n"));
                ap_desktop::recall(cpu);
            }
            Step::GiveUp => quarantine(cpu),
        }
    }
}

/// Take AP `cpu` out of use: nothing new goes to it, the programs placed
/// there that are between slices move to CPUs their affinity allows, and
/// the one whose slice it held is ended without freeing anything it
/// used, for that AP may still run it. A TLB round waiting for this AP
/// never completes: its program's frames are kept for good.
fn quarantine(cpu: usize) {
    let t = table();
    let slot = cpu - 1;
    t.quarantined[slot] = true;
    t.stats.faults += 1;
    ap_desktop::keep(cpu, false);
    let held = t.ap_current[slot].map(|(index, _, _)| index);
    let pid = held.and_then(|i| t.slots[i].as_ref()).map_or(0, |p| p.info.pid);
    crate::serial::write_fmt(format_args!(
        "WOLFOS_SMP_CORE_FAULT cpu={cpu} state={} pid={pid}\n",
        ap_desktop::state(cpu),
    ));
    if let Some(index) = held {
        if let Some(proc) = t.slots[index].as_mut() {
            proc.info.state = State::Ended(Exit::CpuLost);
            proc.stranded = true;
            // Its ticket stays reserved and its frames leased: the AP may
            // still be in its address space.
            if let Some(owner) = proc.owner.take() {
                proc.info.ran = owner.potential_tlb_users();
                core::mem::forget(owner);
            }
            proc.context = None;
            crate::serial::write_fmt(format_args!(
                "WOLFOS_APP_LEAKED pid={} frames={} why=cpu_fault\n",
                proc.info.pid, proc.info.frames,
            ));
        }
    }
    let now = ticks();
    let runnable = queues(t, now);
    for index in 0..MAX {
        let Some(p) = t.slots[index].as_ref() else { continue };
        if p.info.cpu != cpu || Some(index) == held || matches!(p.info.state, State::Ended(_)) {
            continue;
        }
        let affinity = p.info.affinity;
        if let Some(to) = least_loaded(t, affinity, &runnable) {
            move_to(index, to, now);
        }
    }
}

/// Let each AP's running slice go straight on when its time runs out, or
/// tell the program so if it shares its time out itself,
/// while nothing else needs that AP: no other process placed on it is
/// ready, no retirement round waits (rounds need it between slices), and
/// the slice was not called back. Otherwise it comes back to the BSP at
/// its next clock interrupt, as before.
fn keep_slices() {
    let t = table();
    let now = ticks();
    let rounds = t.slots.iter().flatten().any(|p| p.retiring.is_some());
    for slot in 0..ap_desktop::MAX_APS {
        let cpu = slot + 1;
        let alone = t.ap_current[slot].is_some_and(|(index, _, _)| {
            !t.ap_recalled[slot]
                && t.slots[index].as_ref().is_some_and(|p| !p.kill && p.request.is_none() && now >= p.hold_until)
                && !t.slots.iter().enumerate().any(|(i, p)| {
                    i != index && p.as_ref().is_some_and(|p| p.info.cpu == cpu && ready(p, now))
                })
        });
        ap_desktop::keep(cpu, alone && !rounds);
    }
}

/// Ticks a process stays where it was moved before it may move again.
const MOVE_TICKS: u64 = 50;
/// Ticks in one balancing window: each CPU's use and waiting are measured
/// over the last full one, and at most one process moves in each.
const WINDOW_TICKS: u64 = 25;

/// What the balancer measures (ADR-0364): per CPU, ticks spent running
/// programs and ticks ready programs spent waiting, over the window in
/// progress and the last full one.
struct Balance {
    window_start: u64,
    last_pass: u64,
    busy_start: [u64; ap_desktop::CPUS],
    waited: [u64; ap_desktop::CPUS],
    /// The last full window's use and waiting, in percent.
    busy: [u8; ap_desktop::CPUS],
    waiting: [u16; ap_desktop::CPUS],
    /// Whether this window has had its move.
    moved: bool,
}

impl Balance {
    const fn new() -> Self {
        Self {
            window_start: 0,
            last_pass: 0,
            busy_start: [0; ap_desktop::CPUS],
            waited: [0; ap_desktop::CPUS],
            busy: [0; ap_desktop::CPUS],
            waiting: [0; ap_desktop::CPUS],
            moved: false,
        }
    }
}

/// Each CPU's queue now: its programs that are ready or running.
fn queues(t: &Table, now: u64) -> [usize; ap_desktop::CPUS] {
    let mut runnable = [0usize; ap_desktop::CPUS];
    for (i, proc) in t.slots.iter().enumerate() {
        if let Some(p) = proc.as_ref().filter(|p| !matches!(p.info.state, State::Ended(_))) {
            if ready(p, now) || on_ap(t, i) {
                runnable[p.info.cpu] += 1;
            }
        }
    }
    runnable
}

/// Count the waiting since the last pass and close the window when it is
/// full: every ready program beyond the one a CPU runs waited.
fn measure(t: &mut Table, now: u64, runnable: &[usize; ap_desktop::CPUS]) {
    let elapsed = now.saturating_sub(t.balance.last_pass);
    t.balance.last_pass = now;
    for (cpu, &queue) in runnable.iter().enumerate() {
        t.balance.waited[cpu] += elapsed * queue.saturating_sub(1) as u64;
    }
    let window = now.saturating_sub(t.balance.window_start);
    if window < WINDOW_TICKS {
        return;
    }
    let (_, busy) = ap_desktop::usage();
    for cpu in 0..ap_desktop::CPUS {
        let ticks = busy[cpu].unwrap_or(0);
        let used = ticks.saturating_sub(t.balance.busy_start[cpu]);
        t.balance.busy[cpu] = (used * 100 / window).min(100) as u8;
        t.balance.waiting[cpu] = (t.balance.waited[cpu] * 100 / window).min(u64::from(u16::MAX)) as u16;
        t.balance.busy_start[cpu] = ticks;
        t.balance.waited[cpu] = 0;
    }
    t.balance.window_start = now;
    t.balance.moved = false;
}

/// Whether CPU `cpu` may run the process: its affinity allows it, and it
/// is the BSP or an online AP (ADR-0365).
fn allowed(t: &mut Table, affinity: u64, cpu: usize) -> bool {
    affinity >> cpu & 1 != 0 && (cpu == 0 || ap_online(t, cpu))
}

/// The CPU a process with `affinity` goes to: the allowed one with the
/// shortest queue, an AP before the BSP (it runs the desktop), the lowest
/// number on a tie. None if it allows no CPU that takes programs.
fn least_loaded(t: &mut Table, affinity: u64, runnable: &[usize; ap_desktop::CPUS]) -> Option<usize> {
    let allowed: [bool; ap_desktop::CPUS] = core::array::from_fn(|cpu| allowed(t, affinity, cpu));
    (1..ap_desktop::CPUS)
        .filter(|&cpu| allowed[cpu])
        .min_by_key(|&cpu| (runnable[cpu], cpu))
        .or(allowed[0].then_some(0))
}

/// Move one process between CPUs, as `smp_balance::plan` says (ADR-0364),
/// at most once a window: one that is between slices, has run at least one
/// where it is, has not moved in the last `MOVE_TICKS` and whose affinity
/// allows the new CPU. If only a running one could move, it is called back
/// (ADR-0362) and moves on a later pass. A process on a CPU its affinity no
/// longer allows moves first, whatever the plan (ADR-0365).
fn balance() {
    let t = table();
    let now = ticks();
    let runnable = queues(t, now);
    measure(t, now, &runnable);
    // Affinity first: a process its own CPU no longer allows.
    for i in 0..MAX {
        let Some(p) = t.slots[i].as_ref().filter(|p| !matches!(p.info.state, State::Ended(_)) && p.owner.is_some()) else {
            continue;
        };
        let (cpu, affinity) = (p.info.cpu, p.info.affinity);
        if allowed(t, affinity, cpu) {
            continue;
        }
        if on_ap(t, i) {
            recall(i, "affinity");
            continue;
        }
        if let Some(to) = least_loaded(t, affinity, &runnable) {
            move_to(i, to, now);
        }
    }
    if t.balance.moved {
        return;
    }
    let cpus: [smp_balance::Cpu; ap_desktop::CPUS] = core::array::from_fn(|cpu| smp_balance::Cpu {
        online: cpu == 0 || ap_online(t, cpu),
        runnable: runnable[cpu],
        busy: t.balance.busy[cpu],
        waiting: t.balance.waiting[cpu],
    });
    let Some(smp_balance::Move { from, to }) = smp_balance::plan(&cpus) else { return };
    let movable = |i: usize| {
        t.slots[i].as_ref().is_some_and(|p| {
            p.info.cpu == from
                && !matches!(p.info.state, State::Ended(_))
                && p.owner.is_some()
                && p.info.slices > 0
                && p.info.affinity >> to & 1 != 0
                && now >= p.moved_at + MOVE_TICKS
                && ready(p, now)
        })
    };
    if let Some(index) = (0..MAX).find(|&i| movable(i) && !on_ap(t, i)) {
        move_to(index, to, now);
        t.balance.moved = true;
    } else if let Some(index) = (0..MAX).find(|&i| movable(i) && on_ap(t, i)) {
        recall(index, "move");
    }
}

/// Move the process in `index`, which runs nowhere now, to CPU `to`: its
/// next slice reserves that CPU on its owner.
fn move_to(index: usize, to: usize, now: u64) {
    let Some(proc) = table().slots[index].as_mut() else { return };
    let from = proc.info.cpu;
    if from == to {
        return;
    }
    proc.info.cpu = to;
    proc.info.migrations += 1;
    proc.moved_at = now;
    table().stats.moves += 1;
    crate::serial::write_fmt(format_args!("WOLFOS_APP_MIGRATE pid={} from={from} to={to}\n", proc.info.pid));
}

fn serve_ap(cpu: usize, budget: &mut u32) {
    let t = table();
    match ap_desktop::state(cpu) {
        ap_desktop::LOADED => confirm_on_ap(cpu),
        // A system call served at once goes straight back to the same
        // process, a bounded number of times; anything else is ordered on
        // the next pass, after the desktop's calls are served, so a call
        // that waits for a process to be off its AP (a shared-memory grant
        // to it) is served while it is.
        ap_desktop::DONE => {
            let mut next = done_on_ap(cpu);
            for _ in 0..INLINE_ROUNDS {
                let Some(index) = next else { break };
                if !order_slot(cpu, index) || !settle(cpu, ap_desktop::LOADED, budget) {
                    break;
                }
                confirm_on_ap(cpu);
                if !settle(cpu, ap_desktop::DONE, budget) {
                    break;
                }
                next = done_on_ap(cpu);
            }
        }
        ap_desktop::IDLE => {
            let online = ap_online(t, cpu);
            // An AP never goes offline once online: a process on it moves
            // only when `balance` moves it, between its slices.
            // The AP loads the root at once: confirm it in the same pass.
            if online && order_on_ap(cpu) && settle(cpu, ap_desktop::LOADED, budget) {
                confirm_on_ap(cpu);
            }
        }
        _ => {}
    }
}

impl Table {
    fn slots_root(&self, index: usize) -> u64 {
        self.slots[index].as_ref().map_or(0, |p| p.root)
    }
}

/// System calls in a row served at once for one process on an AP before
/// the desktop's own work runs again.
const INLINE_ROUNDS: usize = 64;
/// How long, in all, the BSP waits for the APs in one pass.
const SETTLE_SPINS: u32 = 200_000;
/// Spins between two moments with interrupts on while the BSP waits
/// (ADR-0373). A spin count says nothing about time: under QEMU's TCG a
/// spin takes microseconds, and 200 000 of them with interrupts off kept
/// IRQ1 waiting long enough for the emulated PS/2 controller's 16-byte
/// queue to fill and drop keys.
const INTERRUPT_WINDOW: u32 = 1024;

/// Wait a moment for AP `cpu` to reach `state`, from `budget` spins.
/// False if it has not: the next pass picks it up. Every
/// `INTERRUPT_WINDOW` spins the clock and the PS/2 ports are served: their
/// handlers touch only their own counters and queues, never the table.
fn settle(cpu: usize, state: u8, budget: &mut u32) -> bool {
    while *budget > 0 {
        if ap_desktop::state(cpu) == state {
            return true;
        }
        *budget -= 1;
        if *budget % INTERRUPT_WINDOW == 0 {
            // `sti` holds interrupts for one more instruction: the pause
            // after it is where a pending IRQ is taken.
            x86_64::instructions::interrupts::enable();
            core::hint::spin_loop();
            x86_64::instructions::interrupts::disable();
        } else {
            core::hint::spin_loop();
        }
    }
    ap_desktop::state(cpu) == state
}

/// The AP loaded the root: let the slice run if it reports that root and
/// the owner confirms its ticket, else take it back.
fn confirm_on_ap(cpu: usize) {
    let t = table();
    let Some((index, ticket, _)) = t.ap_current[cpu - 1] else { return ap_desktop::release(cpu, false) };
    let loaded = ap_desktop::reported_cr3(cpu);
    let root = t.slots_root(index);
    let confirmed = t.slots[index]
        .as_mut()
        .and_then(|p| p.owner.as_mut())
        .is_some_and(|owner| loaded == root && owner.confirm_active(ticket, loaded).is_ok());
    ap_desktop::release(cpu, confirmed);
}

/// Order the next ready process placed on AP `cpu`. True if one was.
fn order_on_ap(cpu: usize) -> bool {
    let t = table();
    let slot = cpu - 1;
    if t.ap_current[slot].is_some() {
        return false;
    }
    let now = ticks();
    let weights: [Option<u8>; MAX] = core::array::from_fn(|i| {
        t.slots[i]
            .as_ref()
            .filter(|p| p.info.cpu == cpu && ready(p, now) && now >= p.hold_until)
            .map(|p| p.info.priority.weight())
    });
    let Some(index) = t.ap_queues[slot].pick(&weights) else { return false };
    order_slot(cpu, index)
}

/// Order a slice of the process in `index` on AP `cpu`. True if ordered.
fn order_slot(cpu: usize, index: usize) -> bool {
    let t = table();
    let slot = cpu - 1;
    if t.ap_current[slot].is_some() || ap_desktop::state(cpu) != ap_desktop::IDLE {
        return false;
    }
    // Held for a grant, or not allowed here any more (ADR-0365).
    let Some(proc) = t.slots[index].as_mut().filter(|p| ticks() >= p.hold_until && p.info.affinity >> cpu & 1 != 0)
    else {
        return false;
    };
    let Some(owner) = proc.owner.as_mut() else { return false };
    let ticket = match proc.context.take() {
        Some(context) => match owner.reserve_saved_resume(context, cpu) {
            // SAFETY: the saved frame is copied into the order and never
            // resumed again, so revoking its ticket first is exact.
            Ok(ticket) if unsafe { owner.revoke_saved_context(context) }.is_ok() => ticket,
            _ => {
                end(index, Exit::BadFrame);
                return false;
            }
        },
        None => match owner.reserve_cpu(cpu) {
            Ok(ticket) => ticket,
            Err(_) => {
                end(index, Exit::BadFrame);
                return false;
            }
        },
    };
    proc.info.state = State::Ready;
    proc.info.slices += 1;
    let (cr3, warm) = proc.tlb.enter(proc.root, cpu, pcid::enabled(), paging::live_maps());
    let tagged = cr3 != proc.root;
    if ap_desktop::order(cpu, cr3, &proc.frame, &proc.fpu, &proc.own) {
        count_entry(t, tagged, warm);
        t.ap_current[slot] = Some((index, ticket, ap_desktop::busy_ticks(cpu)));
        t.ap_recalled[slot] = false;
        true
    } else {
        // The mailbox was idle a moment ago; never leave a reservation.
        let boot = t.boot_cr3;
        let _ = proc.owner.as_mut().map(|o| o.acknowledge_quiescent(ticket, boot));
        end(index, Exit::BadFrame);
        false
    }
}

/// Count a slice's CR3 load with an identifier: kept translations or not.
fn count_entry(t: &mut Table, tagged: bool, warm: bool) {
    if tagged {
        if warm {
            t.stats.warm += 1;
        } else {
            t.stats.cold += 1;
        }
    }
}

/// The descriptor of 32-bit code is the one after that of 64-bit code.
pub const SHORT_CODE: u64 = 8;

/// Whether a program was in a kind of code it may have: 32-bit code only those
/// that load other systems' programs (ADR-0545).
fn code_fits(user_cs: u64, cs: u64, loader: bool) -> bool {
    cs == user_cs || loader && cs == user_cs + SHORT_CODE
}

/// Whether `frame`, brought back from CPL3, is one the program may resume.
fn user_frame(t: &Table, index: usize, frame: &UserSyscallFrame) -> bool {
    let hardware = frame.hardware;
    let loader = t.slots[index].as_ref().is_some_and(|proc| proc.loader);
    let valid = code_fits(t.user_cs, hardware.cs, loader)
        && hardware.ss == t.user_ss
        && (user_ring_entry::USER_MIN..user_ring_entry::USER_END).contains(&hardware.rip)
        && user_syscall_abi::program_rflags(hardware.rflags, loader)
        && hardware.rflags & 0x200 != 0;
    if !valid { log_bad_frame("ap-trap", frame); }
    valid
}

#[inline(never)]
fn log_bad_frame(stage: &str, frame: &UserSyscallFrame) {
    let h = frame.hardware;
    crate::serial::write_fmt(format_args!("WOLFOS_APP_BAD_FRAME stage={stage} cs={:#x} ss={:#x} rip={:#x} rsp={:#x} rflags={:#x}\n", h.cs, h.ss, h.rip, h.rsp, h.rflags));
}

/// Take AP `cpu`'s finished slice. The process's slot if it made a system
/// call that was served at once and may go straight on.
fn done_on_ap(cpu: usize) -> Option<usize> {
    let t = table();
    let slot = cpu - 1;
    let mut fpu = fpu_state::Area::initial();
    let (trap, mut frame, own) = ap_desktop::collect(cpu, &mut fpu)?;
    let (index, ticket, since) = t.ap_current[slot].take()?;
    let boot = t.boot_cr3;
    let back = ap_desktop::reported_cr3(cpu);
    let user_ok = matches!(trap, ap_desktop::Trap::Fault(_)) || user_frame(t, index, &frame);
    let hhdm = t.hhdm;
    let proc = t.slots[index].as_mut()?;
    proc.fpu = fpu;
    proc.info.syscalls += own.calls;
    proc.own = Own { calls: 0, ..own };
    // The ticks the AP spent at CPL3 for it, not the time to serve it.
    proc.info.ticks += ap_desktop::busy_ticks(cpu).saturating_sub(since);
    let quiet = proc.owner.as_mut().is_some_and(|owner| back == boot && owner.acknowledge_quiescent(ticket, back).is_ok());
    if !quiet {
        crate::serial::write_line("WOLFOS_APP_BAD_FRAME stage=ap-quiescent");
        end(index, Exit::BadFrame);
        return None;
    }
    // A recall IPI crossed a slice that ended another way first: the
    // slice is still back on this AP before the process moves or ends.
    if t.ap_recalled[slot] && !matches!(trap, ap_desktop::Trap::Recalled) {
        let by = match trap {
            ap_desktop::Trap::Syscall => "call",
            ap_desktop::Trap::Timer => "timer",
            ap_desktop::Trap::Fault(_) => "fault",
            ap_desktop::Trap::Refused => "refused",
            ap_desktop::Trap::Recalled => "recall",
        };
        crate::serial::write_fmt(format_args!("WOLFOS_APP_RECALL_CROSSED pid={} cpu={cpu} by={by}\n", proc.info.pid));
    }
    if !proc.seen_on_ap && !matches!(trap, ap_desktop::Trap::Refused) {
        proc.seen_on_ap = true;
        crate::serial::write_fmt(format_args!("WOLFOS_APP_ON_AP pid={} cpu={cpu}\n", proc.info.pid));
    }
    let mut inline = false;
    let why = match trap {
        // Nothing ran: the frame is as ordered, and runs next time.
        ap_desktop::Trap::Refused => Leave::Yield,
        _ if !user_ok => Leave::Exit(Exit::BadFrame),
        ap_desktop::Trap::Recalled => {
            // The AP took the recall IPI at CPL3 (ADR-0362).
            crate::serial::write_fmt(format_args!("WOLFOS_APP_RECALLED pid={} cpu={cpu}\n", proc.info.pid));
            proc.frame = frame;
            Leave::Preempted
        }
        // Out of time: preempted.
        ap_desktop::Trap::Timer => {
            proc.frame = frame;
            Leave::Preempted
        }
        ap_desktop::Trap::Fault(fault) => {
            proc.frame = frame;
            Leave::Fault(fault)
        }
        ap_desktop::Trap::Syscall => match serve_syscall(proc, &mut frame) {
            None => {
                proc.frame = frame;
                inline = true;
                Leave::Yield
            }
            Some(why) => why,
        },
    };
    if proc.kill {
        end(index, Exit::Killed);
        return None;
    }
    let why = handed(proc, hhdm, t.user_cs, why);
    let owner = proc.owner.as_mut()?;
    match why {
        Leave::Exit(exit) => {
            end(index, exit);
            None
        }
        Leave::Fault(_) => {
            end(index, Exit::BadFrame);
            None
        }
        Leave::Preempted | Leave::Yield | Leave::Sleep(_) | Leave::Request => match owner.register_saved_context(0) {
            Ok(context) => {
                proc.context = Some(context);
                if let Leave::Sleep(until) = why {
                    proc.info.state = State::Sleeping(until);
                }
                inline.then_some(index)
            }
            Err(_) => {
                end(index, Exit::BadFrame);
                None
            }
        },
    }
}

/// End the process in `index` (not running): revoke any saved context,
/// retire its owner and return its frames. One that ran on more than one
/// CPU first needs each of them to acknowledge a TLB round (ADR-0361): its
/// frames go back once they have, in `advance_retirements`. True: a slice
/// was used.
fn end(index: usize, exit: Exit) -> bool {
    let t = table();
    let Some(proc) = t.slots[index].as_mut() else { return true };
    if matches!(exit, Exit::BadFrame) { crate::serial::write_fmt(format_args!("WOLFOS_APP_BAD_FRAME stage=end pid={} cpu={}\n", proc.info.pid, proc.info.cpu)); }
    proc.info.state = State::Ended(exit);
    let Some(owner) = proc.owner.as_mut() else { return true };
    if let Some(context) = proc.context.take() {
        // SAFETY: the process is not running; its saved frame is dropped
        // with it and never resumed.
        let _ = unsafe { owner.revoke_saved_context(context) };
    }
    if owner.begin_retirement().is_err() {
        return leak(index);
    }
    let users = owner.potential_tlb_users();
    proc.info.ran = users;
    if users.count_ones() <= 1 {
        if owner.finish_retirement().is_err() {
            return leak(index);
        }
        reclaim_ended(index);
        return true;
    }
    // More than one CPU held its root: publish a round covering each.
    let Ok(mut barrier) = ShootdownBarrier::new(owner.generation()) else { return leak(index) };
    let Ok(round) = owner.begin_retirement_shootdown(&mut barrier, users) else { return leak(index) };
    proc.retiring = Some(Retiring { barrier, round, failed: false });
    // The BSP acknowledges its own share here and now.
    if users & 1 != 0 {
        flush_bsp(index);
    }
    advance_retirements();
    true
}

/// Keep the ended process's frames for good: a leak, never a use after
/// free. True, as `end`.
fn leak(index: usize) -> bool {
    if let Some(proc) = table().slots[index].as_mut() {
        proc.retiring = None;
        if let Some(owner) = proc.owner.take() {
            core::mem::forget(owner);
        }
    }
    true
}

/// Acknowledge the round of the process in `index` as the BSP, after a
/// local flush: rewriting the boot CR3 drops every non-global translation
/// (PCID is off).
fn flush_bsp(index: usize) {
    let t = table();
    let boot = t.boot_cr3;
    let Some(retiring) = t.slots[index].as_mut().and_then(|p| p.retiring.as_mut()) else { return };
    let (root, _) = Cr3::read();
    // The BSP runs no program now, so it is on the boot root; the flush
    // drops every identifier's translations, not only the boot root's.
    let flushed = root.start_address().as_u64() == boot && {
        pcid::flush_all();
        // SAFETY: this is the BSP (CPU 0), after the round was published
        // and the flush above.
        unsafe { retiring.barrier.acknowledge_after_local_flush(retiring.round, 0) }.is_ok()
    };
    retiring.failed |= !flushed;
}

/// Carry each retirement round on: ask idle APs it still waits for to
/// acknowledge it, and once it is complete, close the owner and return
/// the frames. A refused acknowledgement keeps the frames for good.
fn advance_retirements() {
    let t = table();
    for slot in 0..ap_desktop::MAX_APS {
        let cpu = slot + 1;
        // A quarantined AP may still write to the barrier it was given:
        // that barrier, and its program's slot, stay for good.
        if t.quarantined[slot] {
            continue;
        }
        if let Some(index) = t.ap_flushing[slot] {
            let Some(ok) = ap_desktop::flushed(cpu) else { continue };
            t.ap_flushing[slot] = None;
            if let Some(retiring) = t.slots[index].as_mut().and_then(|p| p.retiring.as_mut()) {
                retiring.failed |= !ok;
            }
        }
    }
    for index in 0..MAX {
        let Some(proc) = t.slots[index].as_mut() else { continue };
        let Some(retiring) = proc.retiring.as_mut() else { continue };
        // An AP may be writing to the barrier: leave it alone until that AP
        // answers. One AP acknowledges a round at a time.
        if t.ap_flushing.contains(&Some(index)) {
            continue;
        }
        if retiring.failed {
            leak(index);
            continue;
        }
        let snapshot = retiring.barrier.snapshot();
        let lost = (0..ap_desktop::MAX_APS).any(|slot| t.quarantined[slot] && snapshot.pending & 1 << (slot + 1) != 0);
        if lost && !retiring.barrier.completed(retiring.round) {
            // A CPU that may hold its translations will never acknowledge:
            // its frames are never freed.
            crate::serial::write_fmt(format_args!(
                "WOLFOS_APP_LEAKED pid={} frames={} why=cpu_fault\n",
                proc.info.pid, proc.info.frames,
            ));
            leak(index);
            continue;
        }
        if !retiring.barrier.completed(retiring.round) {
            for slot in 0..ap_desktop::MAX_APS {
                let cpu = slot + 1;
                let waits = snapshot.pending & 1 << cpu != 0;
                if !waits || t.ap_flushing[slot].is_some() || t.ap_current[slot].is_some() {
                    continue;
                }
                let barrier: *mut ShootdownBarrier<{ ap_desktop::CPUS }> = &mut retiring.barrier;
                // SAFETY: the barrier stays in this slot, which is freed only
                // once the round is over, and the BSP touches it again only
                // after the AP answers (`ap_flushing`).
                if unsafe { ap_desktop::request_flush(cpu, barrier, retiring.round) } {
                    t.ap_flushing[slot] = Some(index);
                    break;
                }
            }
            continue;
        }
        let Some(retiring) = proc.retiring.take() else { continue };
        let done = proc
            .owner
            .as_mut()
            .is_some_and(|owner| owner.finish_retirement_after_shootdown(&retiring.barrier, retiring.round).is_ok());
        if !done {
            leak(index);
            continue;
        }
        // Each CPU whose acknowledgement the round recorded.
        let snapshot = retiring.barrier.snapshot();
        proc.info.flushed = snapshot.targets & !snapshot.pending;
        t.stats.rounds += 1;
        t.stats.acks += u64::from(proc.info.flushed.count_ones());
        reclaim_ended(index);
    }
}

/// The ended process in `index` is Retired: return its heap, its shared
/// pages no one else can reach, and its lease.
fn reclaim_ended(index: usize) {
    let t = table();
    let Some(proc) = t.slots[index].as_mut() else { return };
    let Some(owner) = proc.owner.take() else { return };
    if owner.snapshot().phase != Phase::Retired || owner.context_snapshot().pending != 0 {
        // The owner keeps its frames: a leak, never a use after free.
        core::mem::forget(owner);
        return;
    }
    // Retired: no CPU can load the root, so the heap's pages and table go
    // back now, while the page directory they hang from is still owned.
    let frames = &mut HeapFrames { hhdm: t.hhdm };
    proc.info.heap_freed = proc.heap.release(frames) + proc.behind.release(frames) + proc.low.release(frames) + proc.wide.release(frames);
    // Its window no longer holds any shared page: its attachments and
    // grants go, and so does any region no one can reach now.
    proc.info.shared_freed = t.regions.ended(frames, proc.info.pid);
    // SAFETY: every CPU that loaded the root has restored the boot CR3 and
    // acknowledged it, and, when there was more than one, flushed again for
    // the published round; no saved context, queue or device refers to it.
    if let Ok(report) = unsafe { owner.reclaim() } {
        if report.failed == 0 {
            proc.info.freed = report.released;
        }
    }
}

/// How much of the CPU `pid` gets from now on.
pub fn set_priority(pid: u64, priority: Priority) -> Result<(), Error> {
    without_interrupts(|| {
        live(pid).ok_or(Error::NoSuchProcess)?.info.priority = priority;
        Ok(())
    })
}

/// What each CPU is doing and what moved between them (ADR-0366), for
/// `smp` and WolfMonitor.
pub fn smp_report() -> crate::desktop_shell::SmpReport {
    use crate::desktop_shell::{CoreReport, CoreState, SmpReport};
    without_interrupts(|| {
        let t = table();
        let runnable = queues(t, ticks());
        let present = ap_desktop::present();
        let cores = core::array::from_fn(|cpu| {
            let state = if cpu == 0 {
                CoreState::Boot
            } else if cpu >= present.min(ap_desktop::CPUS) {
                CoreState::Absent
            } else if t.quarantined[cpu - 1] {
                CoreState::Quarantined
            } else if ap_online(t, cpu) {
                CoreState::Online
            } else {
                CoreState::Parked
            };
            CoreReport {
                state,
                runnable: runnable[cpu].min(255) as u8,
                busy: t.balance.busy[cpu],
                waiting: t.balance.waiting[cpu],
            }
        });
        SmpReport {
            cores,
            moves: t.stats.moves,
            recalls: t.stats.recalls,
            rounds: t.stats.rounds,
            acks: t.stats.acks,
            tlb: match (pcid::enabled(), pcid::invpcid()) {
                (true, true) => "pcid+invpcid",
                (true, false) => "pcid",
                _ => "flush",
            },
            warm: t.stats.warm,
            cold: t.stats.cold,
            fpu: fpu_state::mode().map_or("off", fpu_state::Mode::name),
        }
    })
}

/// Which CPUs `pid` may run on from now on (ADR-0365), from the desktop.
/// If its CPU is not among them it moves on the next pass, called back
/// first if it is running.
pub fn set_affinity(pid: u64, mask: u64) -> Result<(), Error> {
    without_interrupts(|| {
        if !runnable_mask(mask) {
            return Err(Error::Affinity);
        }
        live(pid).ok_or(Error::NoSuchProcess)?.info.affinity = mask;
        Ok(())
    })
}

/// Whether `mask` names only CPUs the desktop has, and at least one of
/// them takes programs now: the BSP, or an online AP.
fn runnable_mask(mask: u64) -> bool {
    let t = table();
    mask != 0
        && mask & !ALL_CPUS == 0
        && (mask & 1 != 0 || (1..ap_desktop::CPUS).any(|cpu| mask >> cpu & 1 != 0 && ap_online(t, cpu)))
}

/// End a process from the desktop.
pub fn kill(pid: u64) -> Result<(), Error> {
    without_interrupts(|| {
        let t = table();
        let index = t.slots.iter().position(|slot| {
            slot.as_ref().is_some_and(|p| p.info.pid == pid && !matches!(p.info.state, State::Ended(_)))
        }).ok_or(Error::NoSuchProcess)?;
        if on_ap(t, index) {
            // It ends when its slice on the AP comes back, which the
            // recall IPI makes at once (ADR-0362), or at most a slice.
            if let Some(proc) = t.slots[index].as_mut() {
                proc.kill = true;
            }
            recall(index, "kill");
            return Ok(());
        }
        end(index, Exit::Killed);
        Ok(())
    })
}

/// Every call waiting for the desktop, one per process at most; a call
/// that waits for an event stays here until it is answered.
pub fn requests() -> [Option<Request>; MAX] {
    without_interrupts(|| {
        table().slots.each_ref().map(|slot| {
            slot.as_ref().and_then(|p| {
                p.request.filter(|_| !matches!(p.info.state, State::Ended(_)) && p.context.is_some())
            })
        })
    })
}

/// Answer `pid`'s waiting call with `value` in RAX; it runs again.
pub fn answer(pid: u64, value: u64) -> Result<(), Error> {
    without_interrupts(|| {
        let proc = live(pid).ok_or(Error::NoSuchProcess)?;
        proc.request.take().ok_or(Error::NoSuchProcess)?;
        proc.frame.registers.rax = value;
        Ok(())
    })
}

/// Processes that could be started now.
pub fn free_slots() -> usize {
    without_interrupts(|| table().slots.iter().filter(|slot| slot.is_none()).count())
}

/// `child` was started by `parent`: it gets as much of the CPU, on the same
/// CPUs, and the shared memory of its family (ADR-0542).
pub fn inherit(parent: u64, child: u64) -> Result<(), Error> {
    without_interrupts(|| {
        let (priority, affinity) = live(parent).map(|p| (p.info.priority, p.info.affinity)).ok_or(Error::NoSuchProcess)?;
        let info = &mut live(child).ok_or(Error::NoSuchProcess)?.info;
        (info.priority, info.affinity) = (priority, affinity);
        table().regions.started(parent, child);
        Ok(())
    })
}

/// Frames `pid`'s launch leased.
pub fn leased(pid: u64) -> Option<usize> {
    without_interrupts(|| live(pid).map(|p| p.info.leased))
}

/// A process that has not ended.
fn live(pid: u64) -> Option<&'static mut Proc> {
    table().slots.iter_mut().flatten().find(|p| p.info.pid == pid && !matches!(p.info.state, State::Ended(_)))
}

/// Copy between the desktop and the memory of `pid`, which waits on a
/// call. Every page-table entry and byte is reached through the HHDM and
/// only in the process's own leased frames: its four tables for the walk,
/// its text, data and stack pages for the bytes (ADR-0343).
pub fn user_memory(pid: u64, f: impl FnOnce(&mut dyn app_files::UserMemory) -> u64) -> u64 {
    without_interrupts(|| {
        let hhdm = table().hhdm;
        let Some(proc) = live(pid).filter(|p| p.request.is_some()) else { return app_files::EFAULT };
        with_memory(proc, hhdm, f).unwrap_or(app_files::EFAULT)
    })
}

/// The memory of a process that does not run now, or runs on this CPU and
/// just made a call.
fn with_memory<R>(proc: &Proc, hhdm: u64, f: impl FnOnce(&mut dyn app_files::UserMemory) -> R) -> Option<R> {
    let leased = proc.owner.as_ref()?.leased_frames();
    if leased.len() != proc.info.leased || leased.len() > FRAMES || leased[0] != proc.root || hhdm == 0 {
        return None;
    }
    Some(f(&mut UserPages { root: proc.root, frames: leased, tables: proc.tables, hhdm, heap: &proc.heap, low: &proc.low, wide: [&proc.wide, &proc.behind], heap_frame: Cell::new(0) }))
}

struct UserPages<'h> {
    root: u64,
    /// The lease, and how many of it are page tables.
    frames: &'h [u64],
    tables: usize,
    hhdm: u64,
    /// The heap's tables and pages are the process's own too.
    heap: &'h user_heap::Heap,
    low: &'h user_heap::Low,
    wide: [&'h user_wide::Wide; 2],
    /// The frame recorded for the last entry read, if it was a heap
    /// table's: the only heap frame a copy may touch next. Otherwise 0.
    heap_frame: Cell<u64>,
}

/// Frames and page tables for a heap, through the PMM and the HHDM.
struct HeapFrames {
    hhdm: u64,
}

impl user_heap::Frames for HeapFrames {
    fn allocate(&mut self) -> Option<u64> {
        let frame = pmm::allocate_frame()?;
        page::<[u8; PAGE_SIZE]>(self.hhdm, frame).fill(0);
        Some(frame)
    }
    fn free(&mut self, frame: u64) {
        // A frame the PMM refuses stays out of use: a leak, never a reuse.
        let _ = pmm::free_frame(frame);
    }
    fn read(&mut self, table: u64, index: usize) -> u64 {
        page::<[u64; ENTRIES]>(self.hhdm, table)[index]
    }
    fn write(&mut self, table: u64, index: usize, entry: u64) {
        page::<[u64; ENTRIES]>(self.hhdm, table)[index] = entry;
    }
}

/// Live processes' windows, for a grant taken back (ADR-0357).
struct Spaces<'a>(&'a mut [Option<Proc>; MAX]);

impl shared_memory::Spaces for Spaces<'_> {
    fn heap(&mut self, pid: u64, address: u64) -> Option<&mut user_heap::Heap> {
        self.0
            .iter_mut()
            .flatten()
            .find(|p| p.info.pid == pid && p.owner.is_some() && !matches!(p.info.state, State::Ended(_)))
            .map(|p| if p.loader && user_heap::Low::holds(address) { p.low.heap() } else { &mut p.heap })
    }
}

/// What every live process holds: its lease and its window.
fn recount(slots: &mut [Option<Proc>; MAX]) {
    for p in slots.iter_mut().flatten().filter(|p| !matches!(p.info.state, State::Ended(_))) {
        p.info.frames = p.info.leased + p.heap.held() + p.low.held() + p.wide.held() + p.behind.held();
    }
}

/// Serve `pid`'s waiting shared-memory call (ADR-0357): SHM_CREATE(count),
/// SHM_GRANT(region, pid, prot), SHM_ATTACH(region, prot[, address in the low
/// window of a program that loads others]) or
/// SHM_DETACH(address). No process is running while the desktop serves
/// calls, so a changed window is seen from its process's next slice on:
/// that CR3 load drops its translations (with PCID, `memory_call` marks
/// them stale everywhere first).
fn shared_call(pid: u64, number: u64, args: [u64; 3]) -> Option<u64> {
    let t = table();
    let Some(index) = t.slots.iter().position(|p| {
        p.as_ref().is_some_and(|p| {
            p.info.pid == pid && p.request.is_some() && p.owner.is_some() && !matches!(p.info.state, State::Ended(_))
        })
    }) else {
        return Some(app_files::EFAULT);
    };
    if t.hhdm == 0 {
        return Some(app_files::EFAULT);
    }
    let frames = &mut HeapFrames { hhdm: t.hhdm };
    let [a, b, c] = args;
    let result = match number {
        shared_memory::SYS_SHM_CREATE if b == 0 && c == 0 => t.regions.create(frames, pid, a),
        shared_memory::SYS_SHM_GRANT => {
            // A grant taken back changes the grantee's page tables: never
            // while it runs on an AP (ADR-0360). The call waits a slice.
            // It is not ordered again until the call is served.
            let now = ticks();
            let mut busy = false;
            for (i, p) in t.slots.iter_mut().enumerate() {
                if let Some(p) = p.as_mut().filter(|p| p.info.pid == b) {
                    p.hold_until = now + 2;
                    busy = t.ap_current.iter().flatten().any(|(at, _, _)| *at == i);
                }
            }
            if busy {
                let grantee = t.slots.iter().position(|p| p.as_ref().is_some_and(|p| p.info.pid == b));
                if let Some(index) = grantee {
                    recall(index, "grant");
                }
                return None;
            }
            t.regions.grant(frames, &mut Spaces(&mut t.slots), pid, a, b, c).map(|()| 0)
        }
        shared_memory::SYS_SHM_ATTACH | shared_memory::SYS_SHM_DETACH => match t.slots[index].as_mut() {
            Some(proc) if number == shared_memory::SYS_SHM_ATTACH && c == 0 => {
                t.regions.attach(frames, &mut proc.heap, pid, a, b)
            }
            Some(proc) if number == shared_memory::SYS_SHM_ATTACH && proc.loader => {
                proc.low.heap().count_beside(proc.heap.mapped() + proc.wide.held() + proc.behind.held());
                t.regions.attach_by(frames, pid, a, b, |frames, shared| proc.low.attach_at(frames, c, shared, b))
            }
            Some(proc) if b == 0 && c == 0 && proc.loader && user_heap::Low::holds(a) => {
                t.regions.detach(frames, proc.low.heap(), pid, a).map(|_| 0)
            }
            Some(proc) if b == 0 && c == 0 => t.regions.detach(frames, &mut proc.heap, pid, a).map(|_| 0),
            _ => Err(shared_memory::Fail::Invalid),
        },
        _ => Err(shared_memory::Fail::Invalid),
    };
    recount(&mut t.slots);
    Some(match result {
        Ok(value) => value,
        Err(shared_memory::Fail::Invalid) => app_files::EINVAL,
        Err(shared_memory::Fail::Denied) => app_files::EACCES,
        Err(shared_memory::Fail::NoMemory) => app_files::ENOMEM,
        Err(shared_memory::Fail::Busy) => ipc_ports::EEXIST,
    })
}

/// Serve `pid`'s waiting heap call (ADR-0350): MEM_MAP(count, prot),
/// MEM_UNMAP(addr, count) or MEM_PROTECT(addr, count, prot), or a shared
/// memory call (ADR-0357); MEM_LIMIT changes nothing. The process is not running, so the change is
/// seen from its next slice on: that CR3 load drops its translations.
/// None: the call waits, to be served again later.
pub fn memory_call(pid: u64, number: u64, args: [u64; 3]) -> Option<u64> {
    without_interrupts(|| {
        let answer = if shared_memory::is_shared_call(number) {
            shared_call(pid, number, args)
        } else {
            Some(heap_call(pid, number, args))
        };
        // Page tables may have changed, the caller's or a grantee's: every
        // CPU drops what it kept for them before their next slice (PCID,
        // ADR-0368). None of them runs now.
        for proc in table().slots.iter_mut().flatten() {
            proc.tlb.changed();
        }
        answer
    })
}

fn heap_call(pid: u64, number: u64, args: [u64; 3]) -> u64 {
    {
        let hhdm = table().hhdm;
        let Some(proc) = live(pid).filter(|p| p.request.is_some() && p.owner.is_some()) else {
            return app_files::EFAULT;
        };
        if hhdm == 0 {
            return app_files::EFAULT;
        }
        let frames = &mut HeapFrames { hhdm };
        let [a, b, c] = args;
        // All windows' pages count against one limit.
        let (heap, low, wide, behind) = (proc.heap.mapped(), proc.low.heap().mapped(), proc.wide.held(), proc.behind.held());
        proc.heap.count_beside(low + wide + behind);
        proc.low.heap().count_beside(heap + wide + behind);
        proc.wide.count_beside(heap + low + behind);
        proc.behind.count_beside(heap + low + wide);
        let memory = pmm::statistics();
        let is_low = proc.loader && a != 0 && user_heap::Low::holds(a);
        // Where the call is about: MEM_MAP says it last.
        let place = if number == user_heap::SYS_MEM_MAP { c } else { a };
        let is_behind = proc.loader && user_wide::Wide::is_behind(place);
        let wide = match (proc.loader && user_wide::Wide::holds(place), is_behind) {
            (true, _) => Some(&mut proc.wide),
            (_, true) => Some(&mut proc.behind),
            _ => None,
        };
        let result = match number {
            // The kernel keeps some memory for itself: a program that maps
            // all it can doesn't stop the next one from starting.
            user_heap::SYS_MEM_MAP
                if memory.free_frames() < (a.min(user_heap::MAX_MAP as u64) as usize) + kernel_reserve(memory.total_frames) =>
            {
                Err(user_heap::Fail::NoMemory)
            }
            _ if let Some(wide) = wide => match number {
                user_heap::SYS_MEM_MAP if is_behind => proc.low.table(frames).and_then(|table| {
                    wide.lend(table);
                    wide.map_at(frames, c, a, b)
                }),
                user_heap::SYS_MEM_MAP => wide.map_at(frames, c, a, b),
                user_heap::SYS_MEM_UNMAP if c == 0 => wide.unmap(frames, a, b).map(|()| 0),
                user_heap::SYS_MEM_PROTECT => wide.protect(frames, a, b, c).map(|()| 0),
                _ => Err(user_heap::Fail::Invalid),
            },
            user_heap::SYS_MEM_MAP if c == 0 => proc.heap.map(frames, a, b),
            user_heap::SYS_MEM_MAP if proc.loader => proc.low.map_at(frames, c, a, b),
            user_heap::SYS_MEM_UNMAP if c == 0 && is_low => proc.low.heap().unmap(frames, a, b).map(|()| 0),
            user_heap::SYS_MEM_PROTECT if is_low => proc.low.heap().protect(frames, a, b, c, true).map(|()| 0),
            user_heap::SYS_MEM_UNMAP if c == 0 => proc.heap.unmap(frames, a, b).map(|()| 0),
            user_heap::SYS_MEM_PROTECT => proc.heap.protect(frames, a, b, c, proc.loader).map(|()| 0),
            user_heap::SYS_MEM_LIMIT if args == [0; 3] => Ok(proc.heap.quota() as u64),
            _ => Err(user_heap::Fail::Invalid),
        };
        proc.info.frames = proc.info.leased + proc.heap.held() + proc.low.held() + proc.wide.held() + proc.behind.held();
        match result {
            Ok(value) => value,
            Err(user_heap::Fail::Invalid) => app_files::EINVAL,
            Err(user_heap::Fail::NoMemory | user_heap::Fail::Busy) => app_files::ENOMEM,
        }
    }
}

impl UserPages<'_> {
    fn table_entry(&self, physical: u64) -> Option<u64> {
        let frame = physical & !(PAGE - 1);
        if physical & 7 != 0 {
            return None;
        }
        let record = self.heap.record_of(physical).or_else(|| self.low.record_of(physical));
        if record.is_none() && !self.frames[..self.tables].contains(&frame) && !self.low.is_table(frame) {
            return None;
        }
        self.heap_frame.set(record.map_or(0, |(record, index)| user_heap::recorded(page::<[u64; ENTRIES]>(self.hhdm, record)[index])));
        // SAFETY: an entry inside one of the process's own page tables,
        // mapped by the HHDM; it waits on a call, so nothing changes them.
        Some(unsafe { core::ptr::read_volatile((self.hhdm + physical) as *const u64) })
    }

    fn data(&self, physical: u64) -> Option<*mut u8> {
        let frame = physical & !(PAGE - 1);
        (self.frames[self.tables..].contains(&frame) || (frame != 0 && self.heap_frame.get() == frame))
            .then_some((self.hhdm + physical) as *mut u8)
    }

    fn locate(&self, addr: u64, len: usize, access: user_copy::Access) -> Option<[Option<(*mut u8, usize)>; 2]> {
        if user_wide::Wide::holds(addr) || user_wide::Wide::is_behind(addr) {
            return self.locate_wide(addr, len, access == user_copy::Access::Write);
        }
        user_copy::locate(self.root, addr, len, access, |entry| self.table_entry(entry), |byte| self.data(byte)).ok()
    }
}

impl UserPages<'_> {
    /// As [`Self::locate`] in the wide window, by its own records (ADR-0574).
    fn locate_wide(&self, addr: u64, len: usize, writes: bool) -> Option<[Option<(*mut u8, usize)>; 2]> {
        if len > user_copy::MAX_LOCATED {
            return None;
        }
        let part = |addr: u64, len: usize| {
            let wide = self.wide[usize::from(user_wide::Wide::is_behind(addr))];
            let frame = wide.frame(&mut HeapFrames { hhdm: self.hhdm }, addr, writes)?;
            Some(((self.hhdm + frame + addr % PAGE) as *mut u8, len))
        };
        let first = len.min(PAGE_SIZE - (addr % PAGE) as usize);
        let mut parts = [None; 2];
        if first != 0 {
            parts[0] = Some(part(addr, first)?);
        }
        if first != len {
            parts[1] = Some(part(addr + first as u64, len - first)?);
        }
        Some(parts)
    }
}

impl app_files::UserMemory for UserPages<'_> {
    fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool {
        let Some(parts) = self.locate(addr, dst.len(), user_copy::Access::Read) else { return false };
        let mut at = 0;
        for (from, len) in parts.into_iter().flatten() {
            for (n, byte) in dst[at..at + len].iter_mut().enumerate() {
                // SAFETY: `len` bytes from `from` lie in one of the
                // process's own leaf frames.
                *byte = unsafe { core::ptr::read_volatile(from.add(n)) };
            }
            at += len;
        }
        true
    }

    fn write(&mut self, addr: u64, src: &[u8]) -> bool {
        let Some(parts) = self.locate(addr, src.len(), user_copy::Access::Write) else { return false };
        let mut at = 0;
        for (to, len) in parts.into_iter().flatten() {
            for (n, byte) in src[at..at + len].iter().enumerate() {
                // SAFETY: as in `read`, and the walk found the page
                // user-writable.
                unsafe { core::ptr::write_volatile(to.add(n), *byte) };
            }
            at += len;
        }
        true
    }
}

/// The memory of `pid`, which waits on a call, found anew for each copy:
/// unlike in `user_memory`, interrupts stay on between copies, for a call
/// that reads or writes a disk meanwhile (ADR-0440).
pub struct WaitingMemory(pub u64);

impl app_files::UserMemory for WaitingMemory {
    fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool {
        user_memory(self.0, |memory| u64::from(memory.read(addr, dst))) == 1
    }
    fn write(&mut self, addr: u64, src: &[u8]) -> bool {
        user_memory(self.0, |memory| u64::from(memory.write(addr, src))) == 1
    }
}

/// Every process, in slot order.
pub fn each(mut f: impl FnMut(&Info)) {
    without_interrupts(|| {
        for proc in table().slots.iter().flatten() {
            f(&proc.info);
        }
    })
}

/// What `drain` hands the desktop.
pub enum Drained<'a> {
    /// Output process `.0` wrote, and whether bytes were dropped.
    Output(u64, &'a [u8], bool),
    /// A process ended; its slot is free afterwards.
    Ended(&'a Info),
}

/// Hand what `pid` wrote byte by byte to `f`, before something it writes at once.
pub fn drain_output(pid: u64, f: impl FnOnce(&[u8], bool)) {
    without_interrupts(|| {
        if let Some(proc) = live(pid).filter(|proc| proc.len > 0 || proc.dropped) {
            f(&proc.output[..proc.len], proc.dropped);
            (proc.len, proc.dropped) = (0, false);
        }
    })
}

/// Hand each process's waiting output, then each ended process (once),
/// to `f`.
pub fn drain(mut f: impl FnMut(Drained<'_>)) {
    without_interrupts(|| {
        let t = table();
        for slot in t.slots.iter_mut() {
            if let Some(proc) = slot {
                if proc.len > 0 || proc.dropped {
                    f(Drained::Output(proc.info.pid, &proc.output[..proc.len], proc.dropped));
                    proc.len = 0;
                    proc.dropped = false;
                }
                // Reported once its frames are back, or kept for good.
                if proc.stranded {
                    // Reported once; its slot is never reused.
                    if !proc.reported {
                        proc.reported = true;
                        f(Drained::Ended(&proc.info));
                    }
                    continue;
                }
                if matches!(proc.info.state, State::Ended(_)) && proc.retiring.is_none() {
                    f(Drained::Ended(&proc.info));
                    // Its identifier is free again: the next program to
                    // take it starts cold on every CPU.
                    t.pcids.give_back(proc.tlb.pcid);
                    *slot = None;
                }
            }
        }
    })
}

/// A slice ended: hand the program its fault, or its lost turn, if it asked for
/// that (ADR-0514). Why it ended then: a fault nobody handles ends it.
fn handed(proc: &mut Proc, hhdm: u64, cs: u64, why: Leave) -> Leave {
    let fault = match why {
        Leave::Fault(fault) => fault,
        Leave::Preempted => Fault::default(),
        _ => return why,
    };
    let vector = if why == Leave::Preempted { program_trap::VECTOR_CLOCK } else { u64::from(fault.vector) };
    let rip = proc.frame.hardware.rip;
    if let Some(state) = hand(proc, hhdm, &state_of(&proc.frame, cs), (vector, fault.error, fault.address)) {
        go_on(&mut proc.frame, cs, &state);
        Leave::Preempted
    } else if why == Leave::Preempted {
        why
    } else {
        Leave::Exit(Exit::Fault { vector: fault.vector, error: fault.error, rip })
    }
}

/// A trap with this vector, error code and address: what `proc` goes on with if
/// it handles that.
fn hand(proc: &mut Proc, hhdm: u64, state: &program_trap::State, trap: (u64, u64, u64)) -> Option<program_trap::State> {
    let mut own = proc.own;
    let next = own.hand(state, trap, |at, record| with_memory(proc, hhdm, |memory| memory.write(at, record)) == Some(true));
    proc.own = own;
    next
}

/// What a trap's frame says of the program.
pub fn state_of(frame: &UserSyscallFrame, cs: u64) -> program_trap::State {
    program_trap::State {
        registers: gprs(&frame.registers),
        rip: frame.hardware.rip,
        rflags: frame.hardware.rflags,
        rsp: frame.hardware.rsp,
        short: frame.hardware.cs == cs + SHORT_CODE,
    }
}

/// Have a program go on with what its call was answered.
pub fn answered(frame: &mut UserSyscallFrame, cs: u64, answer: Answer) {
    match answer {
        Answer::Value(value) => frame.registers.rax = value,
        Answer::GoOn(state) => go_on(frame, cs, &state),
        Answer::Invalid => frame.registers.rax = user_syscall_abi::EINVAL,
    }
}

/// The registers in the order a trap record has them.
fn gprs(r: &SavedGprs) -> [u64; program_trap::REGISTERS] {
    [r.r15, r.r14, r.r13, r.r12, r.r11, r.r10, r.r9, r.r8, r.rbp, r.rdi, r.rsi, r.rdx, r.rcx, r.rbx, r.rax]
}

/// Have a program go on with `state`; its segments stay the kernel's to say.
pub fn go_on(frame: &mut UserSyscallFrame, cs: u64, state: &program_trap::State) {
    let [r15, r14, r13, r12, r11, r10, r9, r8, rbp, rdi, rsi, rdx, rcx, rbx, rax] = state.registers;
    frame.registers = SavedGprs { r15, r14, r13, r12, r11, r10, r9, r8, rbp, rdi, rsi, rdx, rcx, rbx, rax };
    (frame.hardware.rip, frame.hardware.rflags, frame.hardware.rsp) = (state.rip, state.rflags, state.rsp);
    frame.hardware.cs = if state.short { cs + SHORT_CODE } else { cs };
}

/// Where a program's FS and GS begin, 0 for nowhere: Linux' programs have what
/// belongs to a thread at the one, Windows' at the other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Bases {
    pub fs: u64,
    pub gs: u64,
}

impl Bases {
    pub const NONE: Self = Self { fs: 0, gs: 0 };

    pub fn of(own: &Own) -> Self {
        Self { fs: own.fs, gs: own.gs }
    }
}

/// This CPU's bases go from one program's to the next; the kernel uses none,
/// and leaves 0 behind.
pub fn set_bases(from: Bases, to: Bases) {
    const FS_BASE: u32 = 0xc000_0100;
    const GS_BASE: u32 = 0xc000_0101;
    for (register, from, to) in [(FS_BASE, from.fs, to.fs), (GS_BASE, from.gs, to.gs)] {
        if from != to {
            // SAFETY: every x86-64 CPU has the registers, and `to` is 0 or an
            // address of the lower half, so the write can't fault.
            unsafe { core::arch::asm!("wrmsr", in("ecx") register, in("eax") to as u32, in("edx") (to >> 32) as u32, options(nostack, preserves_flags)) };
        }
    }
}

/// The segments of a program that may have 32-bit code (ADR-0545), which looks
/// at them where 64-bit code does not. The kernel does neither; it loads its own
/// again after the slice. To load FS clears where it begins.
pub fn user_segments(ss: u64, bases: Bases) {
    let data = SegmentSelector(ss as u16);
    // SAFETY: every way here has the data descriptor of Ring 3 in `ss`.
    unsafe {
        DS::set_reg(data);
        ES::set_reg(data);
        FS::set_reg(data);
    }
    set_bases(Bases { fs: !bases.fs, ..bases }, bases);
}

/// End the running slice: boot CR3 first, then back to step().
fn leave(why: Leave) -> ! {
    let t = table();
    t.leave = Some(why);
    RUNNING.store(false, Ordering::Release);
    // SAFETY: the boot root maps the whole kernel.
    unsafe { load_cr3(t.boot_cr3) };
    compiler_fence(Ordering::SeqCst);
    // SAFETY: resume holds the stack pointer wolfos_app_enter saved; that
    // kernel stack was not used while the program ran (traps use RSP0).
    unsafe { wolfos_app_resume(t.resume) }
}

/// The running process, checked against its own trap frame.
fn running(frame: &UserSyscallFrame) -> Option<&'static mut Proc> {
    let t = table();
    let hardware = frame.hardware;
    let (root, _) = Cr3::read();
    let proc = t.slots[t.current].as_mut()?;
    let valid = root.start_address().as_u64() == proc.root
        && code_fits(t.user_cs, hardware.cs, proc.loader)
        && hardware.ss == t.user_ss
        && (user_ring_entry::USER_MIN..user_ring_entry::USER_END).contains(&hardware.rip)
        && user_syscall_abi::program_rflags(hardware.rflags, proc.loader)
        && hardware.rflags & 0x200 != 0;
    if !valid { log_bad_frame("bsp-trap", frame); }
    valid.then_some(proc)
}

/// The INT 0x80 gate's Rust half (see user_syscall_entry).
#[unsafe(no_mangle)]
pub extern "C" fn wolfos_int80_syscall_dispatch(raw: *mut UserSyscallFrame) -> *mut UserSyscallFrame {
    if raw.is_null() || !RUNNING.load(Ordering::Acquire) {
        crate::serial::write_line("WOLFOS_APP_TRAP_ERROR reason=no_running_process");
        crate::halt_forever()
    }
    // SAFETY: the entry passes its own kernel-stack frame.
    let frame = unsafe { &mut *raw };
    let Some(proc) = running(frame) else { leave(Leave::Exit(Exit::BadFrame)) };
    let before = Bases::of(&proc.own);
    let done = serve_syscall(proc, frame);
    set_bases(before, Bases::of(&proc.own));
    match done {
        None => raw,
        Some(why) => leave(why),
    }
}

/// A system call `proc` made with `frame`: None if it goes on at once
/// (RAX holds the result), or why its slice ends. Shared by the BSP's
/// INT 0x80 gate and the slices that come back from an AP (ADR-0360).
fn serve_syscall(proc: &mut Proc, frame: &mut UserSyscallFrame) -> Option<Leave> {
    proc.info.syscalls += 1;
    let registers = &mut frame.registers;
    let (number, arg0, arg1) = (registers.rax, registers.rdi, registers.rsi);
    let mut own = proc.own;
    let answer = own.answer(number, [arg0, arg1, registers.rdx], ticks(), |at, bytes| {
        with_memory(proc, table().hhdm, |memory| memory.read(at, bytes)) == Some(true)
    });
    if let Some(answer) = answer {
        proc.own = Own { calls: 0, ..own };
        answered(frame, table().user_cs, answer);
        return None;
    }
    match number {
        SYS_YIELD | SYS_SLEEP => {
            let ticks = if number == SYS_SLEEP { arg0 } else { 0 };
            if arg1 != 0 || (number == SYS_YIELD && arg0 != 0) || ticks > MAX_SLEEP
                || (number == SYS_SLEEP && ticks == 0)
            {
                registers.rax = user_syscall_abi::EINVAL;
                return None;
            }
            registers.rax = 0;
            proc.frame = *frame;
            return Some(if number == SYS_SLEEP { Leave::Sleep(self::ticks() + ticks) } else { Leave::Yield });
        }
        app_files::SYS_OPEN | app_files::SYS_READ | app_files::SYS_CLOSE | app_files::SYS_CREATE | app_files::SYS_WRITE
        | app_files::SYS_SEEK | app_files::SYS_LIST
        | app_files::SYS_REMOVE..=app_files::SYS_FILE_INFO | app_files::SYS_SYNC | app_files::SYS_VOLUME_ROOM
        | win_calls::SYS_WIN_CREATE..=win_calls::SYS_WIN_NOTICE
        | win_calls::SYS_WIN_ACCESS
        | win_calls::SYS_CLIP_SET..=win_calls::SYS_CLIP_GET
        | user_heap::SYS_MEM_MAP..=user_heap::SYS_MEM_PROTECT
        | user_heap::SYS_MEM_LIMIT
        | shared_memory::SYS_SHM_CREATE..=shared_memory::SYS_SHM_DETACH
        | ipc_ports::SYS_PORT_CREATE..=ipc_ports::SYS_PORT_CLOSE
        | wolfos_model::audio_service::SYS_AUDIO_STATUS..=wolfos_model::audio_service::SYS_AUDIO_CLOSE
        | win_calls::SYS_WIN_TITLE..=win_calls::SYS_WIN_SIZE
        | win_calls::SYS_WIN_MOST
        | win_calls::SYS_DRAG..=win_calls::SYS_DROPPED
        | wolfos_model::rest::SYS_REST
        | wolfos_model::random_service::SYS_RANDOM
        | wolfos_model::font_service::SYS_FONTS
        | wolfos_model::part_service::SYS_PART
        | wolfos_model::questions::SYS_ASK
        | wolfos_model::console_input::SYS_TERM_READ..=wolfos_model::console_input::SYS_TERM_WRITE
        | wolfos_model::camera_service::SYS_CAMERA_STATUS..=wolfos_model::camera_service::SYS_CAMERA_CLOSE
        | wolfos_model::net_service::SYS_NET_STATUS..=wolfos_model::net_service::SYS_NET_CLOSE
        | wolfos_model::net_service::SYS_NET_DATAGRAM..=wolfos_model::net_service::SYS_NET_RECEIVE_FROM
        | wolfos_model::process_calls::SYS_SPAWN..=wolfos_model::process_calls::SYS_KILL => {
            let request = Request {
                pid: proc.info.pid,
                name: proc.info.name,
                folder: folder_of(proc.info.name, proc.loader),
                number,
                args: [arg0, arg1, registers.rdx],
                since: ticks(),
            };
            proc.request = Some(request);
            proc.frame = *frame;
            return Some(Leave::Request);
        }
        SYS_AFFINITY_GET | SYS_CPU => {
            registers.rax = if arg0 != 0 || arg1 != 0 {
                user_syscall_abi::EINVAL
            } else if number == SYS_CPU {
                proc.info.cpu as u64
            } else {
                proc.info.affinity
            };
            return None;
        }
        SYS_AFFINITY_SET => {
            // A program sets its own affinity only; the desktop sets any.
            registers.rax = if arg0 != 0 && arg0 != proc.info.pid {
                app_files::EACCES
            } else if registers.rdx != 0 || !runnable_mask(arg1) {
                user_syscall_abi::EINVAL
            } else {
                proc.info.affinity = arg1;
                0
            };
            return None;
        }
        program_trap::SYS_TRAPS => {
            let gs = registers.rdx;
            let Some(traps) = Traps::ask(arg0, arg1).filter(|_| program_trap::base_fits(gs)) else {
                registers.rax = user_syscall_abi::EINVAL;
                return None;
            };
            proc.own.traps.replace(traps);
            proc.own.gs = gs;
            registers.rax = 0;
            proc.frame = *frame;
            return Some(Leave::Yield);
        }
        SYS_TIME => {
            registers.rax = match (arg0, arg1, wall_hundredths()) {
                (0, 0, Some(now)) => now / Wall::HZ,
                (1, 0, Some(now)) => civil_time::local(now / Wall::HZ, ZONE.load(Ordering::Relaxed) as i16),
                (2, 0, Some(now)) => now,
                (0..=2, 0, None) => ENODEV,
                _ => user_syscall_abi::EINVAL,
            };
            return None;
        }
        SYS_GETPID => {
            registers.rax = if arg0 != 0 || arg1 != 0 { user_syscall_abi::EINVAL } else { proc.info.pid };
            return None;
        }
        _ => {}
    }
    match user_syscall_abi::dispatch(number, arg0, arg1) {
        Outcome::Return(value) => registers.rax = value,
        Outcome::WriteByte(byte) => {
            if proc.len < OUTPUT {
                proc.output[proc.len] = byte;
                proc.len += 1;
            } else {
                proc.dropped = true;
            }
            registers.rax = 0;
        }
        Outcome::ExitZero => return Some(Leave::Exit(Exit::Status(0))),
        Outcome::ExitStatus(code) => return Some(Leave::Exit(Exit::Status(code))),
    }
    None
}

/// IRQ0: count the tick; a tick taken at CPL3 ends the slice.
#[unsafe(no_mangle)]
pub extern "C" fn wolfos_app_irq0_dispatch(raw: *mut UserSyscallFrame) -> *mut UserSyscallFrame {
    TICKS.fetch_add(1, Ordering::Relaxed);
    ap_desktop::sample(RUNNING.load(Ordering::Acquire));
    // SAFETY: the PIC master's command port; non-specific EOI for IRQ0.
    unsafe { core::arch::asm!("out 0x20, al", in("al") 0x20u8, options(nomem, nostack, preserves_flags)) };
    // SAFETY: the entry passes its own kernel-stack frame.
    let frame = unsafe { &mut *raw };
    if frame.hardware.cs & 3 == 3 && RUNNING.load(Ordering::Acquire) {
        // This is the CPU's real asynchronous interrupt frame, not an
        // INT80 frame. Never return to CPL3 with a transient RF set.
        let t = table();
        let loader = t.slots[t.current].as_ref().is_some_and(|proc| proc.loader);
        let Some(flags) = user_syscall_abi::program_irq_rflags(frame.hardware.rflags, loader) else {
            log_bad_frame("bsp-irq-flags", frame);
            leave(Leave::Exit(Exit::BadFrame))
        };
        frame.hardware.rflags = flags;
        let Some(proc) = running(frame) else { leave(Leave::Exit(Exit::BadFrame)) };
        proc.info.ticks += 1;
        // A tick that was already pending when the slice began does not
        // end it: every slice runs for at least one whole tick.
        if ticks() >= table().entered + 2 {
            proc.frame = *frame;
            leave(Leave::Preempted)
        }
    }
    raw
}

/// A fault taken at CPL3 on the BSP while a process runs: the process goes on
/// at once if it handles that, or its slice ends. False if no process runs.
pub fn user_fault(frame: &mut UserSyscallFrame, fault: Fault) -> bool {
    if frame.hardware.cs & 3 == 3 && RUNNING.load(Ordering::Acquire) {
        let t = table();
        if let Some(proc) = t.slots[t.current].as_mut() {
            if !proc.kill
                && frame.hardware.ss == t.user_ss
                && let Some(state) = hand(proc, t.hhdm, &state_of(frame, t.user_cs), (fault.vector.into(), fault.error, fault.address))
            {
                go_on(frame, t.user_cs, &state);
                if proc.loader {
                    user_segments(t.user_ss, Bases::of(&proc.own));
                }
                return true;
            }
            proc.frame = *frame;
        }
        leave(Leave::Fault(fault))
    }
    false
}
