//! P1 x86-64 GDT, TSS/IST, IDT and CPU exception diagnostics.
//! Boot CPU and parked APs have independent GDT/TSS and double-fault IST stacks.
//! External IRQs remain masked; an SMP scheduler and IPIs are not initialized.
//! A dedicated double-fault IST stack protects against common stack failures.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
use core::arch::asm;
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
use core::sync::atomic::AtomicU64;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
use x86_64::instructions::tables::load_tss;
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable};
use x86_64::structures::idt::{
    InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode,
};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::VirtAddr;

use crate::serial;
use crate::smp::MAX_BOOT_CPUS;

const DOUBLE_FAULT_IST_INDEX: u16 = 0;
pub const DOUBLE_FAULT_STACK_SIZE: usize = 4096 * 5;

pub const IST_GUARD_SIZE: usize = crate::ap_stack::GUARD_SIZE;

/// One #DF IST slot (ADR-0180): a page-aligned guard page, then the
/// stack. The guard is removed from the live kernel mapping before the
/// stack can be used, so a #DF handler that overflows faults on the
/// guard instead of writing into the slot below.
#[repr(C, align(4096))]
struct AlignedStack {
    guard: [u8; IST_GUARD_SIZE],
    stack: [u8; DOUBLE_FAULT_STACK_SIZE],
}

const _: () = {
    assert!(core::mem::size_of::<AlignedStack>() == IST_GUARD_SIZE + DOUBLE_FAULT_STACK_SIZE);
    assert!(core::mem::offset_of!(AlignedStack, stack) == IST_GUARD_SIZE);
    assert!(DOUBLE_FAULT_STACK_SIZE % IST_GUARD_SIZE == 0);
};

impl AlignedStack {
    const fn new() -> Self {
        Self { guard: [0; IST_GUARD_SIZE], stack: [0; DOUBLE_FAULT_STACK_SIZE] }
    }
}

// SAFETY: the stack is referenced only by its raw address. It is exclusively
// used by the CPU for double-fault handling; never read/written through Rust.
static mut DOUBLE_FAULT_STACK: AlignedStack = AlignedStack::new();

/// Lowest byte of the BSP's #DF IST stack (just above its guard page).
fn bsp_ist_bottom() -> usize {
    // SAFETY: address calculation only; no reference to the live stack.
    unsafe { core::ptr::addr_of_mut!(DOUBLE_FAULT_STACK.stack) }.cast::<u8>() as usize
}

fn bsp_ist_guard() -> usize {
    // SAFETY: address calculation only; the guard page is never accessed.
    unsafe { core::ptr::addr_of_mut!(DOUBLE_FAULT_STACK.guard) }.cast::<u8>() as usize
}

fn ap_ist_guard(index: usize) -> Option<usize> {
    if index >= MAX_BOOT_CPUS { return None; }
    // SAFETY: address calculation only; the guard page is never accessed.
    Some(unsafe { core::ptr::addr_of_mut!((*AP_IST_BANK.0.get())[index].guard) }.cast::<u8>() as usize)
}

fn ap_ist_bottom(index: usize) -> Option<usize> {
    ap_ist_guard(index)?.checked_add(IST_GUARD_SIZE)
}

/// The #DF IST stack of the BSP (`None`) or of AP slot `index`: its first
/// byte and size, for ADR-0198's HHDM alias.
pub(crate) fn ist_stack_range(index: Option<usize>) -> Option<(usize, usize)> {
    let bottom = match index {
        None => bsp_ist_bottom(),
        Some(index) => ap_ist_bottom(index)?,
    };
    Some((bottom, DOUBLE_FAULT_STACK_SIZE))
}

/// ADR-0180: remove the guard page under the BSP's #DF IST stack from
/// the active page tables and read back that it is gone and the stack's
/// first and last pages are still mapped. The HHDM alias of the same
/// frame stays mapped and is not guarded.
///
/// # Safety
/// BSP only, IF=0, before any AP is started, after `initialize`.
pub unsafe fn guard_bsp_ist(hhdm_offset: Option<u64>) -> Result<(), crate::ap_stack::GuardRefusal> {
    let offset = hhdm_offset.ok_or(crate::ap_stack::GuardRefusal::BadSlot)?;
    // SAFETY: forwarded contract; the guard page is BSS nothing uses.
    unsafe { crate::ap_stack::guard_below_stack(offset, bsp_ist_guard(), DOUBLE_FAULT_STACK_SIZE) }
}

/// ADR-0180: the same for each listed AP's #DF IST slot.
///
/// # Safety
/// BSP only, IF=0, before any AP is started.
pub unsafe fn guard_ap_ists(
    hhdm_offset: u64,
    slots: impl Iterator<Item = usize>,
) -> crate::ap_stack::GuardReport {
    let mut report = crate::ap_stack::GuardReport { slots: 0, guarded: 0, first_refusal: None };
    for index in slots {
        report.slots += 1;
        let result = match ap_ist_guard(index) {
            // SAFETY: forwarded contract; each guard page is BSS nothing uses.
            Some(guard) => unsafe {
                crate::ap_stack::guard_below_stack(hhdm_offset, guard, DOUBLE_FAULT_STACK_SIZE)
            },
            None => Err(crate::ap_stack::GuardRefusal::BadSlot),
        };
        match result {
            Ok(()) => report.guarded += 1,
            Err(refusal) => {
                report.first_refusal.get_or_insert(refusal);
            }
        }
    }
    report
}

/// One-time boot storage. No other CPU or interrupt handler may initialize it.
struct BootCell<T>(UnsafeCell<MaybeUninit<T>>);

// SAFETY: initialization occurs once on the boot CPU with interrupts disabled.
// No mutable references escape once the object has been installed in the CPU.
unsafe impl<T> Sync for BootCell<T> {}

impl<T> BootCell<T> {
    const fn new() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    /// # Safety
    /// Call precisely once and only during serialized early boot. The
    /// returned address must outlive every CPU table reference to it.
    unsafe fn initialize(&'static self, value: T) -> &'static T {
        // SAFETY: one-time initialization under the boot-only contract.
        unsafe {
            (*self.0.get()).write(value);
            &*(*self.0.get()).as_ptr()
        }
    }

}

static TSS_STORAGE: BootCell<TaskStateSegment> = BootCell::new();
static GDT_STORAGE: BootCell<GlobalDescriptorTable> = BootCell::new();
static IDT_STORAGE: BootCell<InterruptDescriptorTable> = BootCell::new();
static IDT_READY: AtomicBool = AtomicBool::new(false);

/// 32-bit code in Ring 3, right after the 64-bit kind (`user_app::SHORT_CODE`):
/// for programs that load 32-bit programs of other systems (ADR-0545).
#[cfg(wolfos_desktop)]
fn short_code() -> Descriptor {
    Descriptor::UserSegment(x86_64::structures::gdt::DescriptorFlags::USER_CODE32.bits())
}

// P2 one-vCPU isolated QEMU preflight ONLY. No CPL3 switch is performed.
// The future TSS.RSP0 stack is not the double-fault IST stack.
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
const USER_RSP0_STACK_SIZE: usize = 16 * 1024;
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
const USER_RSP0_CANARY: u64 = 0x574f_4c46_5253_5030; // "WOLFRSP0"
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
#[repr(align(16))]
struct UserRsp0Stack([u8; USER_RSP0_STACK_SIZE]);
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
static mut BSP_USER_RSP0_STACK: UserRsp0Stack = UserRsp0Stack([0; USER_RSP0_STACK_SIZE]);
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
static USER_RSP0_EXPECTED: AtomicU64 = AtomicU64::new(0);
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
static USER_CS_EXPECTED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
static USER_DS_EXPECTED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
static USER_TSS_SELECTOR_EXPECTED: AtomicUsize = AtomicUsize::new(0);


/// AP stacks must be disjoint. Each processor owns exactly one distinct slot.
struct ApIstBank(UnsafeCell<[AlignedStack; MAX_BOOT_CPUS]>);

// SAFETY: only a uniquely assigned AP touches its IST slot. The BSP never
// mutates AP stack storage after releasing any AP.
unsafe impl Sync for ApIstBank {}

static AP_IST_BANK: ApIstBank =
    ApIstBank(UnsafeCell::new([const { AlignedStack::new() }; MAX_BOOT_CPUS]));
static AP_TSS: [BootCell<TaskStateSegment>; MAX_BOOT_CPUS] =
    [const { BootCell::new() }; MAX_BOOT_CPUS];
static AP_GDT: [BootCell<GlobalDescriptorTable>; MAX_BOOT_CPUS] =
    [const { BootCell::new() }; MAX_BOOT_CPUS];
static AP_IDT: [BootCell<InterruptDescriptorTable>; MAX_BOOT_CPUS] =
    [const { BootCell::new() }; MAX_BOOT_CPUS];
static AP_BREAKPOINTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "ap-ring3-hardware-smoke")]
static AP_RING3_RSP0_EXPECTED: [core::sync::atomic::AtomicU64; MAX_BOOT_CPUS] =
    [const { core::sync::atomic::AtomicU64::new(0) }; MAX_BOOT_CPUS];
#[cfg(feature = "ap-ring3-hardware-smoke")]
static AP_RING3_CS_EXPECTED: [AtomicUsize; MAX_BOOT_CPUS] =
    [const { AtomicUsize::new(0) }; MAX_BOOT_CPUS];
#[cfg(feature = "ap-ring3-hardware-smoke")]
static AP_RING3_DS_EXPECTED: [AtomicUsize; MAX_BOOT_CPUS] =
    [const { AtomicUsize::new(0) }; MAX_BOOT_CPUS];
#[cfg(feature = "ap-ring3-hardware-smoke")]
static AP_RING3_TR_EXPECTED: [AtomicUsize; MAX_BOOT_CPUS] =
    [const { AtomicUsize::new(0) }; MAX_BOOT_CPUS];


/// BSP-only observation of the number of APs that completed #BP handlers.
pub fn ap_breakpoint_count() -> usize {
    AP_BREAKPOINTS.load(Ordering::Acquire)
}

/// Install private GDT, TSS, IST and IDT, and verify the AP's INT3 returns.
/// No external IRQs, task scheduling, serial output, PMM access or APIC.
/// Called exactly once on the unique AP owning index.
pub fn initialize_secondary(index: usize) -> bool {
    x86_64::instructions::interrupts::disable();
    if index >= MAX_BOOT_CPUS || !IDT_READY.load(Ordering::Acquire) {
        return false;
    }

    // SAFETY: index validated, each AP owns one slot and writes only its
    // private exception stack. Address belongs to permanent kernel BSS.
    let Some(stack_address) = ap_ist_bottom(index) else {
        return false;
    };
    let stack_top = stack_address + DOUBLE_FAULT_STACK_SIZE;
    let mut tss = TaskStateSegment::new();
    tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] =
        VirtAddr::new(stack_top as u64);
    // Every AP selected by a Ring3 fixture has its own statically pinned
    // RSP0 stack. Neither BSP nor another AP uses that stack.
    #[cfg(feature = "ap-ring3-hardware-smoke")]
    let ring3_target = crate::ap_ring3_hardware_smoke::is_target(index);
    #[cfg(feature = "ap-ring3-hardware-smoke")]
    if ring3_target {
        let Some((base, top)) = crate::ap_ring3_hardware_smoke::rsp0_bounds_for(index) else { return false; };
        if base < 0xffff_8000_0000_0000 || top & 15 != 0
            || !crate::ap_ring3_hardware_smoke::rsp0_guard_ok_for(index)
        { return false; }
        tss.privilege_stack_table[0] = VirtAddr::new(top);
        AP_RING3_RSP0_EXPECTED[index].store(top, Ordering::Release);
    }
    // A desktop AP runs programs (ADR-0360): its traps from CPL3 land on
    // its own stack.
    #[cfg(wolfos_desktop)]
    let desktop_rsp0 = crate::ap_desktop::rsp0_top(index);
    #[cfg(wolfos_desktop)]
    if let Some(top) = desktop_rsp0 {
        tss.privilege_stack_table[0] = VirtAddr::new(top);
    }
    // SAFETY: exactly one AP initializes the unique indexed TSS.
    let tss_ref = unsafe { AP_TSS[index].initialize(tss) };

    let mut gdt = GlobalDescriptorTable::new();
    let code = gdt.append(Descriptor::kernel_code_segment());
    let data = gdt.append(Descriptor::kernel_data_segment());
    let tss_selector = gdt.append(Descriptor::tss_segment(tss_ref));
    #[cfg(feature = "ap-ring3-hardware-smoke")]
    if ring3_target {
        let user_ds = gdt.append(Descriptor::user_data_segment());
        let user_cs = gdt.append(Descriptor::user_code_segment());
        AP_RING3_DS_EXPECTED[index].store(usize::from(user_ds.0 | 3), Ordering::Release);
        AP_RING3_CS_EXPECTED[index].store(usize::from(user_cs.0 | 3), Ordering::Release);
        AP_RING3_TR_EXPECTED[index].store(usize::from(tss_selector.0), Ordering::Release);
    }
    #[cfg(wolfos_desktop)]
    if desktop_rsp0.is_some() {
        // In the BSP's order, so a program's selectors mean the same here.
        let user_ds = gdt.append(Descriptor::user_data_segment());
        let user_cs = gdt.append(Descriptor::user_code_segment());
        gdt.append(short_code());
        crate::ap_desktop::record_selectors(index, user_cs.0 | 3, user_ds.0 | 3);
    }
    // SAFETY: each AP writes its private permanent GDT once.
    let gdt_ref = unsafe { AP_GDT[index].initialize(gdt) };
    gdt_ref.load();
    // SAFETY: segment selectors belong to this processor's loaded GDT.
    // TSS descriptor is unique, so the busy bit cannot race another CPU.
    unsafe {
        CS::set_reg(code);
        SS::set_reg(data);
        DS::set_reg(data);
        ES::set_reg(data);
        load_tss(tss_selector);
    }

    let mut idt = InterruptDescriptorTable::new();
    idt.divide_error.set_handler_fn(ap_divide_error);
    idt.breakpoint.set_handler_fn(ap_breakpoint);
    idt.invalid_opcode.set_handler_fn(ap_invalid_opcode);
    idt.general_protection_fault.set_handler_fn(ap_general_protection_fault);
    idt.page_fault.set_handler_fn(ap_page_fault);
    #[cfg(all(feature = "ap-ring3-hardware-smoke", not(feature = "ap-ring3-context-migration-smoke")))]
    if ring3_target {
        idt[0x80]
            .set_handler_fn(crate::ap_ring3_hardware_smoke::interrupt_80)
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    }
    #[cfg(feature = "ap-ring3-context-migration-smoke")]
    if ring3_target {
        // SAFETY: entry saves all 15 GPRs before dispatch and IRETQs
        // from the validated local TSS.RSP0 frame.
        unsafe { idt[0x80].set_handler_addr(crate::ap_ring3_hardware_smoke::migration_address())
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3); }
    }
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    if ring3_target {
        // SAFETY: this separate vector saves the same architectural
        // frame as INT80, but tags entry as a local hardware IRQ.
        unsafe { idt[crate::ap_ring3_hardware_smoke::TIMER_VECTOR]
            .set_handler_addr(crate::ap_ring3_hardware_smoke::timer_address()); }
        idt[0xff].set_handler_fn(crate::ap_ring3_hardware_smoke::timer_spurious);
    }
    // The isolated directed-IPI QEMU flavor installs two external vectors
    // only on secondary CPUs. Its handler EOIs the *receiving* local APIC.
    #[cfg(any(feature = "ap-ipi-smoke", feature = "tlb-shootdown-hardware-smoke", feature = "smp-retirement-ipi-hardware-smoke", feature = "user-elf-smp-ipi-retire-smoke", feature = "ap-local-timer-smoke",
               feature = "ap-smp-preempt-smoke", feature = "ap-remote-work-smoke",
               feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-runqueue-smoke",
           feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "hpet-ap-timer-smoke", feature = "nvme-msix-ap-smoke"))]
    {
        idt[crate::ap_ipi_smoke::VECTOR].set_handler_fn(crate::ap_ipi_smoke::irq);
        idt[crate::ap_ipi_smoke::SPURIOUS]
            .set_handler_fn(crate::ap_ipi_smoke::spurious);
    }
    // AP-targeted I/O APIC proof: only the APs ever take this vector.
    #[cfg(feature = "ioapic-ap-irq-smoke")]
    idt[crate::ioapic_ap_irq_smoke::VECTOR]
        .set_handler_fn(crate::ioapic_ap_irq_smoke::irq);
    // MSI-X affinity proof: one handler per MSI-X entry, on the APs only.
    #[cfg(feature = "msix-affinity-smoke")]
    for (vector, handler) in crate::msix_affinity_smoke::VECTORS
        .iter()
        .zip(crate::msix_affinity_smoke::HANDLERS)
    {
        idt[*vector].set_handler_fn(handler);
    }
    // HPET comparator proof: FSB messages aimed at the APs only.
    // NVMe MSI-X proof: admin and I/O completion vectors, on the APs only.
    #[cfg(feature = "nvme-msix-ap-smoke")]
    {
        idt[crate::nvme_msix_ap_smoke::ADMIN_VECTOR]
            .set_handler_fn(crate::nvme_msix_ap_smoke::admin_irq);
        idt[crate::nvme_msix_ap_smoke::IO_VECTOR]
            .set_handler_fn(crate::nvme_msix_ap_smoke::io_irq);
    }
    #[cfg(feature = "hpet-ap-timer-smoke")]
    idt[crate::hpet_ap_timer_smoke::VECTOR].set_handler_fn(crate::hpet_ap_timer_smoke::irq);
    #[cfg(feature = "ap-local-timer-smoke")]
    idt[crate::ap_local_timer_smoke::VECTOR]
        .set_handler_fn(crate::ap_local_timer_smoke::irq);
    // Only the QEMU per-AP preemption flavor uses a custom assembly
    // 15-GPR IRQ entry with a validated alternative per-AP task stack.
    #[cfg(feature = "ap-smp-preempt-smoke")]
    unsafe {
        idt[crate::ap_smp_preempt_smoke::VECTOR]
            .set_handler_addr(crate::ap_preempt_irq_entry::address());
    }
    // QEMU-only AP-local timer IRQ: interrupt *preempts* the shared task,
    // and the assembly dispatch can IRETQ to a separate local escape stack.
    #[cfg(feature = "ap-irq-migrate-smoke")]
    unsafe {
        idt[crate::ap_irq_migrate_smoke::TIMER_VECTOR]
            .set_handler_addr(crate::ap_irq_migrate_entry::irq_address());
    }
    // QEMU-only: the same escape-capable entry preempts the scheduler
    // proof's tasks on every AP.
    #[cfg(feature = "ap-sched-smoke")]
    unsafe {
        idt[crate::ap_sched_smoke::TIMER_VECTOR]
            .set_handler_addr(crate::ap_irq_migrate_entry::irq_address());
    }
    // A desktop AP's program entries (ADR-0360).
    #[cfg(wolfos_desktop)]
    if desktop_rsp0.is_some() {
        // SAFETY: these entries save the 15 GPRs over the CPU's frame and
        // restore them if they return through it; otherwise the slice
        // ends on this AP's own stack.
        unsafe {
            idt[0x80].set_handler_addr(crate::ap_desktop::int80_address())
                .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
            idt[crate::ap_desktop::TIMER_VECTOR].set_handler_addr(crate::ap_desktop::timer_address());
            idt[crate::ap_desktop::RECALL_VECTOR].set_handler_addr(crate::ap_desktop::recall_address());
        }
        idt[crate::ap_desktop::WAKE_VECTOR].set_handler_fn(crate::ap_desktop::wake);
        idt[crate::ap_desktop::SPURIOUS_VECTOR].set_handler_fn(crate::ap_desktop::spurious);
        crate::user_trap::install(&mut idt, true);
    }
    // SAFETY: AP owns a unique, permanently reserved double-fault IST.
    unsafe {
        idt.double_fault.set_handler_fn(ap_double_fault)
            .set_stack_index(DOUBLE_FAULT_IST_INDEX);
    }
    // SAFETY: each AP initializes and owns its own static IDT exactly once.
    let idt_ref = unsafe { AP_IDT[index].initialize(idt) };
    idt_ref.load();

    // No AP serial I/O: its own #BP handler records an atomic acknowledgment.
    x86_64::instructions::interrupts::int3();
    CS::get_reg().0 == code.0 && SS::get_reg().0 == data.0
}


/// Real target AP's own TR + in-memory loaded TSS.RSP0 and user GDT selectors.
#[cfg(feature = "ap-ring3-hardware-smoke")]
pub(crate) fn ap_ring3_cpu_state(index: usize) -> Option<(u16, u16, u64)> {
    if index >= MAX_BOOT_CPUS
        || !crate::ap_ring3_hardware_smoke::is_target(index)
    { return None; }
    let mut actual_tr: u16;
    // SAFETY: STR only reads this local processor's task register.
    unsafe {
        core::arch::asm!("str {0:x}", out(reg) actual_tr,
                         options(nomem, nostack, preserves_flags));
    }
    // SAFETY: only this indexed AP initialized this forever-pinned static
    // TSS before publishing AP_READY; the TSS is now immutable.
    let tss = unsafe { (*AP_TSS[index].0.get()).assume_init_ref() };
    let actual_rsp0 = unsafe {
        core::ptr::addr_of!(tss.privilege_stack_table[0]).read_unaligned()
    }.as_u64();
    let expected_rsp0 = AP_RING3_RSP0_EXPECTED[index].load(Ordering::Acquire);
    let cs = AP_RING3_CS_EXPECTED[index].load(Ordering::Acquire) as u16;
    let ds = AP_RING3_DS_EXPECTED[index].load(Ordering::Acquire) as u16;
    let tr = AP_RING3_TR_EXPECTED[index].load(Ordering::Acquire) as u16;
    if expected_rsp0 == 0 || actual_rsp0 != expected_rsp0
        || actual_tr == 0 || actual_tr != tr
        || cs & 7 != 3 || ds & 7 != 3 || cs == ds
        || CS::get_reg().0 != 8
        || !crate::ap_ring3_hardware_smoke::rsp0_guard_ok_for(index)
    { return None; }
    Some((cs, ds, actual_rsp0))
}

pub fn initialize() {
    // Interrupts remain off until an APIC/PIC routing/EOI design exists.
    x86_64::instructions::interrupts::disable();

    let stack_base = bsp_ist_bottom();
    let stack_top = stack_base + DOUBLE_FAULT_STACK_SIZE;
    let mut tss = TaskStateSegment::new();
    tss.interrupt_stack_table[DOUBLE_FAULT_IST_INDEX as usize] =
        VirtAddr::new(stack_top as u64);
    #[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
    {
        // SAFETY: takes the address only; no reference to the static is made.
        let rsp0_bottom = unsafe { &raw mut BSP_USER_RSP0_STACK.0 }.cast::<u8>() as usize;
        let rsp0_top = rsp0_bottom + USER_RSP0_STACK_SIZE;
        // This static, 16-byte aligned stack remains mapped supervisor-only
        // by the live boot tables. Interrupts stay OFF in this QEMU mode.
        // It is a future CPL3->CPL0 trap landing stack, NOT the IST stack.
        // SAFETY: serialized BSP boot before any other code touches this
        // permanently owned static storage.
        unsafe {
            (rsp0_bottom as *mut u64).write(USER_RSP0_CANARY);
            (rsp0_bottom as *mut u64).add(1).write(!USER_RSP0_CANARY);
        }
        tss.privilege_stack_table[0] = VirtAddr::new(rsp0_top as u64);
        USER_RSP0_EXPECTED.store(rsp0_top as u64, Ordering::Release);
    }

    // SAFETY: boot path is single-threaded and never calls initialize twice.
    let tss_ref = unsafe { TSS_STORAGE.initialize(tss) };

    let mut gdt = GlobalDescriptorTable::new();
    let kernel_cs = gdt.append(Descriptor::kernel_code_segment());
    let kernel_ds = gdt.append(Descriptor::kernel_data_segment());
    let tss_sel = gdt.append(Descriptor::tss_segment(tss_ref));
    #[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
    {
        // The kernel stays at CPL0. These are descriptors for a future
        // isolated IRETQ transition, not a change in current CS/SS.
        let user_ds = gdt.append(Descriptor::user_data_segment());
        let user_cs = gdt.append(Descriptor::user_code_segment());
        #[cfg(wolfos_desktop)]
        gdt.append(short_code());
        USER_CS_EXPECTED.store(usize::from(user_cs.0 | 3), Ordering::Release);
        USER_DS_EXPECTED.store(usize::from(user_ds.0 | 3), Ordering::Release);
        USER_TSS_SELECTOR_EXPECTED.store(usize::from(tss_sel.0), Ordering::Release);
    }
    // SAFETY: object has static backing and is immutable after loading.
    let gdt_ref = unsafe { GDT_STORAGE.initialize(gdt) };
    gdt_ref.load();
    // SAFETY: selectors are valid entries in the loaded, permanent GDT.
    unsafe {
        CS::set_reg(kernel_cs);
        SS::set_reg(kernel_ds);
        DS::set_reg(kernel_ds);
        ES::set_reg(kernel_ds);
        load_tss(tss_sel);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_GDT_OK tss=loaded ist=0 cs={:#x} ss={:#x}\n",
        CS::get_reg().0, SS::get_reg().0
    ));

    let mut idt = InterruptDescriptorTable::new();
    idt.divide_error.set_handler_fn(divide_error);
    #[cfg(wolfos_desktop)]
    idt.non_maskable_interrupt.set_handler_fn(broken_hardware);
    idt.breakpoint.set_handler_fn(breakpoint);
    idt.invalid_opcode.set_handler_fn(invalid_opcode);
    idt.general_protection_fault.set_handler_fn(general_protection_fault);
    idt.page_fault.set_handler_fn(page_fault);
    #[cfg(feature = "user-ring3-smoke")]
    {
        idt[0x80].set_handler_fn(crate::user_ring3_smoke::interrupt_80)
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    }
    #[cfg(feature = "user-ring3-isolation-smoke")]
    {
        idt[0x80].set_handler_fn(crate::user_ring3_isolation_smoke::interrupt_80)
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
        // #PF remains DPL0. Only the CPU may deliver the protected fault;
        // user code cannot request this vector as an arbitrary INT.
        idt.page_fault.set_handler_fn(crate::user_ring3_isolation_smoke::user_page_fault);
    }
    #[cfg(any(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
    unsafe {
        // This custom gate saves ALL 15 GPRs so the kernel can dispatch
        // RAX/RDI/RSI arguments and change saved RAX before real IRETQ.
        // Only installed in the separate single-BSP QEMU acceptance flavor.
        idt[0x80].set_handler_addr(crate::user_syscall_entry::address())
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    }
    // Desktop Ring 3 applications (ADR-0340) enter the kernel only through
    // this DPL3 software-interrupt gate; every other vector stays DPL0.
    #[cfg(wolfos_desktop)]
    // SAFETY: the entry saves all 15 GPRs and returns through IRETQ or
    // the user_app resume path; installed before any CPL3 transition.
    unsafe {
        idt[0x80].set_handler_addr(crate::user_syscall_entry::address())
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    }
    #[cfg(feature = "timer-smoke")]
    idt[crate::timer::TIMER_VECTOR].set_handler_fn(crate::timer::irq0);
    // The desktop's 100 Hz clock ends Ring 3 time slices (ADR-0341).
    #[cfg(wolfos_desktop)]
    // SAFETY: the entry saves all 15 GPRs and IRETQs, or ends the slice
    // through user_app's resume path when it interrupted CPL3.
    unsafe {
        idt[crate::user_app::TIMER_VECTOR].set_handler_addr(crate::user_app::irq0_address());
    }
    // The PS/2 IRQ experiments and the normal boot's desktop own PIC IRQ1;
    // the desktop owns IRQ12 for the mouse too.
    #[cfg(any(feature = "ps2-graphics-irq-smoke", feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
    idt[crate::ps2_irq::VECTOR].set_handler_fn(crate::ps2_irq::irq1);
    #[cfg(wolfos_desktop)]
    idt[crate::ps2_irq::AUX_VECTOR].set_handler_fn(crate::ps2_irq::irq12);
    #[cfg(wolfos_desktop)]
    crate::user_trap::install(&mut idt, false);
    // The other processors and its own timer wake it (ADR-0507).
    #[cfg(wolfos_desktop)]
    {
        idt[crate::ap_desktop::WAKE_VECTOR].set_handler_fn(crate::ap_desktop::wake);
        idt[crate::ap_desktop::SPURIOUS_VECTOR].set_handler_fn(crate::ap_desktop::spurious);
    }
    // And its devices (ADR-0508).
    #[cfg(protected_desktop)]
    {
        idt[crate::device_bell::VECTORS[0]].set_handler_fn(crate::device_bell::usb);
        idt[crate::device_bell::VECTORS[1]].set_handler_fn(crate::device_bell::network);
    }
    // The I/O APIC keyboard flavor enables the LAPIC, so it owns 0xff too.
    #[cfg(feature = "ps2-graphics-ioapic-smoke")]
    idt[crate::ps2_ioapic_route::SPURIOUS_VECTOR].set_handler_fn(crate::ps2_ioapic_route::spurious);
    #[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
               feature = "apic-preempt-smoke"))]
    // SAFETY: custom x86-64 long-mode interrupt-gate entry saves all GPRs
    // before calling the BSP-only Rust dispatch, then IRETQs to same task.
    // This IDT entry is installed before enabling any APIC smoke interrupts.
    unsafe {
        idt[crate::apic_timer_smoke::TIMER_VECTOR]
            .set_handler_addr(crate::apic_irq_entry::address());
    }
    #[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
               feature = "apic-preempt-smoke"))]
    idt[crate::apic_timer_smoke::SPURIOUS_VECTOR]
        .set_handler_fn(crate::apic_timer_smoke::spurious);
    // The VT-d (ADR-0124) and AMD-Vi (ADR-0178) MSI smokes take EDU
    // MSIs on this vector and software-enable the xAPIC with this
    // spurious vector only while that stage runs.
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    {
        idt[crate::qemu_lapic_msi::IR_MSI_VECTOR].set_handler_fn(crate::qemu_lapic_msi::ir_msi_irq);
        idt[crate::qemu_lapic_msi::IR_SPURIOUS_VECTOR].set_handler_fn(crate::qemu_lapic_msi::ir_spurious);
    }
    // Only the isolated I/O APIC routing proof owns this vector pair.
    #[cfg(feature = "ioapic-irq-smoke")]
    {
        idt[crate::ioapic_irq_smoke::VECTOR].set_handler_fn(crate::ioapic_irq_smoke::irq);
        idt[crate::ioapic_irq_smoke::SPURIOUS_VECTOR]
            .set_handler_fn(crate::ioapic_irq_smoke::spurious);
    }
    // The xHCI proof's MSI-X entry 0, aimed at the BSP while a line is typed.
    #[cfg(feature = "xhci-smoke")]
    {
        idt[crate::xhci_smoke::VECTOR].set_handler_fn(crate::xhci_smoke::msi);
        idt[crate::xhci_smoke::SPURIOUS_VECTOR].set_handler_fn(crate::xhci_smoke::spurious);
    }
    // The virtio-net MSI-X proof's receive and transmit entries (ADR-0215).
    #[cfg(feature = "virtio-net-msix-smoke")]
    {
        idt[crate::virtio_net_smoke::irq::RX_VECTOR].set_handler_fn(crate::virtio_net_smoke::irq::rx);
        idt[crate::virtio_net_smoke::irq::TX_VECTOR].set_handler_fn(crate::virtio_net_smoke::irq::tx);
        idt[crate::virtio_net_smoke::irq::SPURIOUS_VECTOR]
            .set_handler_fn(crate::virtio_net_smoke::irq::spurious);
    }
    // Only the isolated PCI MSI delivery proof owns this vector pair.
    #[cfg(feature = "edu-msi-smoke")]
    {
        idt[crate::edu_msi_smoke::VECTOR].set_handler_fn(crate::edu_msi_smoke::msi);
        idt[crate::edu_msi_smoke::SPURIOUS_VECTOR]
            .set_handler_fn(crate::edu_msi_smoke::spurious);
    }
    // Only the isolated VT-d interrupt-remapping proof owns these vectors.
    #[cfg(feature = "vtd-ir-smoke")]
    {
        idt[crate::vtd_ir_smoke::VECTOR_A].set_handler_fn(crate::vtd_ir_smoke::vector_a);
        idt[crate::vtd_ir_smoke::VECTOR_B].set_handler_fn(crate::vtd_ir_smoke::vector_b);
        idt[crate::vtd_ir_smoke::SPURIOUS_VECTOR]
            .set_handler_fn(crate::vtd_ir_smoke::spurious);
    }
    // SAFETY: TSS IST 0 has a statically allocated, distinct 20 KiB stack.
    unsafe {
        idt.double_fault.set_handler_fn(double_fault)
            .set_stack_index(DOUBLE_FAULT_IST_INDEX);
    }
    // SAFETY: table stays in permanent storage for the life of the kernel.
    let idt_ref = unsafe { IDT_STORAGE.initialize(idt) };
    idt_ref.load();
    IDT_READY.store(true, Ordering::Release);
    serial::write_line("WOLFOS_IDT_OK");

    // Breakpoint returns through IRETQ, proving the installed IDT can
    // deliver an exception and restore the interrupted execution context.
    x86_64::instructions::interrupts::int3();
    serial::write_line("WOLFOS_BREAKPOINT_RETURN_OK");
}

#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
pub fn verify_ring3_preconditions() -> bool {
    ring3_preflight_inner(false)
}

/// After a prior real CPL3->CPL0 INT80, x86-64 may leave the kernel's
/// SS selector NULL even though CPL remains zero and CS is still 0x8.
/// That is an architecturally valid long-mode interrupt-return state.
/// NEVER use this admission on the first kernel/user transition. The
/// caller must have already restored boot CR3 and reaped the previous PID.
#[cfg(feature = "user-process-smoke")]
pub fn verify_ring3_reentry_preconditions() -> bool {
    ring3_preflight_inner(true)
}

#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))]
fn ring3_preflight_inner(after_user_trap: bool) -> bool {
    // Only after interrupts::initialize(), before SMP startup. Read actual
    // hardware task register and actual packed TSS privilege_stack_table.
    // Unlike a value cached in an atomic, TR and the TSS field attest that
    // the CPU has a loaded selector pointing to initialized RSP0 storage.
    let mut tr: u16;
    // SAFETY: non-mutating x86-64 STR reads the loaded task register.
    unsafe { asm!("str {0:x}", out(reg) tr, options(nomem, nostack, preserves_flags)); }

    let expected_rsp0 = USER_RSP0_EXPECTED.load(Ordering::Acquire);
    let user_cs = USER_CS_EXPECTED.load(Ordering::Acquire) as u16;
    let user_ds = USER_DS_EXPECTED.load(Ordering::Acquire) as u16;
    let expected_tr = USER_TSS_SELECTOR_EXPECTED.load(Ordering::Acquire) as u16;
    // SAFETY: takes the address only; no reference to the static is made.
    let base = unsafe { &raw const BSP_USER_RSP0_STACK.0 }.cast::<u8>() as usize;
    let top = base + USER_RSP0_STACK_SIZE;
    // SAFETY: initialized exactly once in initialize() on BSP. No other
    // thread mutates TSS after its task register is loaded; it is borrowed
    // read-only for this serialized smoke.
    let tss = unsafe { (*TSS_STORAGE.0.get()).assume_init_ref() };
    let actual_rsp0 = unsafe {
        core::ptr::addr_of!(tss.privilege_stack_table[0]).read_unaligned()
    }.as_u64();
    // SAFETY: static storage has never been used as the CPU entry stack
    // because this smoke does NOT switch to CPL3.
    let (low, next) = unsafe {
        ((base as *const u64).read(), (base as *const u64).add(1).read())
    };

    let contract = crate::user_ring_entry::validate(crate::user_ring_entry::Ring3Entry {
        rip: 0x401100,
        user_rsp: 0x405000,
        kernel_rsp0: actual_rsp0,
        user_cs, user_ss: user_ds,
        rflags: 0x2, // IF=0; no privilege transition is executed here.
    });
    let good = expected_rsp0 != 0 && expected_rsp0 == top as u64
        && expected_rsp0 == actual_rsp0
        && tr == expected_tr && tr != 0
        && CS::get_reg().0 == 0x8
        && (SS::get_reg().0 == 0x10 || (after_user_trap && SS::get_reg().0 == 0))
        && user_cs & 7 == 3 && user_ds & 7 == 3 && user_cs != user_ds
        && low == USER_RSP0_CANARY && next == !USER_RSP0_CANARY
        && contract.is_ok()
        && stack_top_check(base, top);
    if !good {
        serial::write_fmt(format_args!(
            "WOLFOS_RING_PREP_ERROR tr={:#x}/{:#x} rsp0={:#x}/{:#x} cs={:#x} ds={:#x} current_ss={:#x} reentry={} canary={} contract={:?}\n",
            tr, expected_tr, actual_rsp0, expected_rsp0, user_cs, user_ds,
            SS::get_reg().0, after_user_trap,
            low == USER_RSP0_CANARY && next == !USER_RSP0_CANARY, contract,
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_RING_PREP_OK tr={:#x} user_cs={:#x} user_ds={:#x} rsp0_aligned=1 rsp0_stack_kib=16 ist_disjoint=1 guards=1 cpl=0 ring3=0\n",
        tr, user_cs, user_ds,
    ));
    true
}

/// BSP-only QEMU test gate: rewrite the ACTUAL loaded TSS.RSP0 field.
/// It is not used as an interrupt landing stack in this feature: CPL=0
/// throughout, IF=0, no AP user task and no Ring3 IRETQ may execute.
/// The upper-canonical guard-mapped destination must be independently
/// verified/pinned by the caller before changing this entry.
///
/// # Safety
/// Single BSP, IF=0, initialized TSS, no concurrent CPU/interrupt reader,
/// next RSP0 is a live 16-KiB supervisor stack top mapped in active CR3.
#[cfg(any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")))))]
pub unsafe fn test_handoff_rsp0(next: u64) -> bool {
    if next < 0xffff_8000_0000_0000 || next & 15 != 0
        || x86_64::instructions::interrupts::are_enabled() {
        return false
    }
    let ptr = unsafe { (*TSS_STORAGE.0.get()).as_mut_ptr() };
    let field = unsafe {
        core::ptr::addr_of_mut!((*ptr).privilege_stack_table[0])
    };
    unsafe {field.write_unaligned(VirtAddr::new(next));}
    unsafe {field.read_unaligned().as_u64()==next}
}

/// Read the actual loaded supervisor RSP0, not a cached metadata value.
#[cfg(any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")))))]
pub fn test_actual_rsp0() -> u64 {
    let ptr=unsafe{(*TSS_STORAGE.0.get()).as_ptr()};
    let field=unsafe{core::ptr::addr_of!((*ptr).privilege_stack_table[0])};
    unsafe{field.read_unaligned().as_u64()}
}

/// Read back selector + stack metadata after verify_ring3_preconditions().
#[cfg(any(wolfos_desktop, any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
pub fn ring3_cpu_state() -> (u16, u16, u64) {
    (USER_CS_EXPECTED.load(Ordering::Acquire) as u16,
     USER_DS_EXPECTED.load(Ordering::Acquire) as u16,
     USER_RSP0_EXPECTED.load(Ordering::Acquire))
}

#[cfg(any(wolfos_desktop, any(feature = "user-ring-prep-smoke", any(feature = "p2-handoff-preflight-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))), feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))]
fn stack_top_check(base: usize, top: usize) -> bool {
    base != 0 && base % 16 == 0 && top % 16 == 0
        && top > base && top - base == USER_RSP0_STACK_SIZE
        && {
            let ist = bsp_ist_guard();
            let ist_end = bsp_ist_bottom() + DOUBLE_FAULT_STACK_SIZE;
            top <= ist || base >= ist_end
        }
}

/// BSP breakpoints handled, for proofs that the IDT works (ADR-0416).
static BREAKPOINTS: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "acpi-s3-smoke")]
pub fn breakpoint_count() -> usize {
    BREAKPOINTS.load(Ordering::Acquire)
}

extern "x86-interrupt" fn breakpoint(_frame: InterruptStackFrame) {
    BREAKPOINTS.fetch_add(1, Ordering::Release);
    serial::write_line("WOLFOS_EXCEPTION_BP vector=3");
}

/// What the hardware can't put right: memory or a bus that failed, mostly.
#[cfg(wolfos_desktop)]
extern "x86-interrupt" fn broken_hardware(frame: InterruptStackFrame) {
    serial::write_fmt(format_args!("WOLFOS_EXCEPTION_NMI vector=2 rip={:?}\n", frame.instruction_pointer));
    crate::halt_forever();
}

pub extern "x86-interrupt" fn divide_error(frame: InterruptStackFrame) {
    serial::write_fmt(format_args!("WOLFOS_EXCEPTION_DE vector=0 rip={:?}\n", frame.instruction_pointer));
    crate::halt_forever();
}

pub extern "x86-interrupt" fn invalid_opcode(frame: InterruptStackFrame) {
    #[cfg(feature = "user-invalid-opcode-retire-smoke")]
    crate::user_elf_run_smoke::retire_user_invalid_opcode(&frame);
    #[cfg(not(feature = "user-invalid-opcode-retire-smoke"))]
    {
        serial::write_fmt(format_args!("WOLFOS_EXCEPTION_UD vector=6 rip={:?}\n", frame.instruction_pointer));
        #[cfg(feature = "exception-smoke")]
        serial::qemu_exit_success();
        #[cfg(not(feature = "exception-smoke"))]
        crate::halt_forever();
    }
}

pub extern "x86-interrupt" fn general_protection_fault(
    #[cfg_attr(not(any(wolfos_desktop, feature = "exception-smoke")), expect(unused_mut, reason = "changed only where registers may be missing"))]
    mut frame: InterruptStackFrame,
    code: u64,
) {
    #[cfg(any(wolfos_desktop, feature = "exception-smoke"))]
    if crate::msr::refused(&mut frame) {
        return;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_EXCEPTION_GP vector=13 error={:#x} rip={:?}\n",
        code, frame.instruction_pointer
    ));
    crate::halt_forever();
}

pub extern "x86-interrupt" fn page_fault(frame: InterruptStackFrame, code: PageFaultErrorCode) {
    #[cfg(feature = "user-page-fault-retire-smoke")]
    crate::user_elf_run_smoke::retire_user_page_fault(&frame, code);
    #[cfg(not(feature = "user-page-fault-retire-smoke"))]
    {
        let address = x86_64::registers::control::Cr2::read();
        serial::write_fmt(format_args!(
            "WOLFOS_EXCEPTION_PF vector=14 address={:?} flags={:?} rip={:?}\n",
            address, code, frame.instruction_pointer
        ));
        #[cfg(any(feature = "kernel-stack-guard-fault-smoke",
                  feature = "kernel-stack-guard-upper-fault-smoke"))]
        if matches!(address, Ok(address) if
            crate::kernel_stack_guard_smoke::expected_fault(
                address.as_u64(), code.bits(), frame.instruction_pointer.as_u64())
        ) {
            serial::write_fmt(format_args!(
                "WOLFOS_STACK_GUARD_HARDWARE_OK side={} nonpresent=1 supervisor=1 read=1\n",
                if cfg!(feature="kernel-stack-guard-upper-fault-smoke") { "upper" }
                else { "lower" }
            ));
            serial::qemu_exit_success();
        }
        #[cfg(any(feature = "high-half-stack-arena-lower-fault-smoke",
                  feature = "high-half-stack-arena-upper-fault-smoke"))]
        if matches!(address, Ok(v) if
            crate::high_half_stack_arena_smoke::expected_fault(
                v.as_u64(), code.bits(), frame.instruction_pointer.as_u64())
        ) {
            serial::write_fmt(format_args!(
                "WOLFOS_HIGH_STACK_ARENA_HARDWARE_OK side={} nonpresent=1 supervisor=1 read=1\n",
                if cfg!(feature="high-half-stack-arena-upper-fault-smoke") {
                    "pid2_upper"
                } else { "pid1_lower" }
            ));
            serial::qemu_exit_success();
        }
        #[cfg(feature = "hhdm-alias-fault-smoke")]
        if let Ok(fault_address) = address {
            crate::hhdm_alias_fault_smoke::on_page_fault(fault_address.as_u64(), code);
        }
        #[cfg(feature = "paging-fault-smoke")]
        if matches!(address, Ok(fault_address) if fault_address.as_u64() == crate::paging::TEST_VIRTUAL_ADDRESS)
            && !code.contains(PageFaultErrorCode::PROTECTION_VIOLATION)
        {
            serial::write_line("WOLFOS_PAGING_FAULT_OK");
            serial::qemu_exit_success();
        }
        crate::halt_forever();
    }
}

extern "x86-interrupt" fn double_fault(frame: InterruptStackFrame, code: u64) -> ! {
    #[cfg(feature = "bsp-stack-guard-overflow-smoke")]
    if crate::bsp_stack::overflow::armed() {
        bsp_stack_overflow_report(&frame, code);
    }
    #[cfg(feature = "bsp-ist-guard-overflow-smoke")]
    if crate::bsp_stack::overflow::armed() {
        bsp_ist_overflow(&frame, code);
    }
    serial::write_fmt(format_args!(
        "WOLFOS_EXCEPTION_DF vector=8 error={:#x} rip={:?}\n",
        code, frame.instruction_pointer
    ));
    crate::halt_forever()
}

/// ADR-0145 smoke: pass only for one #DF with error 0, CR2 inside the BSP
/// guard page, the saved RSP at the stack bottom, and this handler on the
/// BSP IST stack. Ends the QEMU run either way.
#[cfg(feature = "bsp-stack-guard-overflow-smoke")]
fn bsp_stack_overflow_report(frame: &InterruptStackFrame, code: u64) -> ! {
    let fail = |reason: &str| -> ! {
        serial::write_fmt(format_args!("WOLFOS_BSP_STACK_OVERFLOW_FAIL reason={}\n", reason));
        crate::halt_forever()
    };
    if crate::bsp_stack::overflow::count_fault() != 0 { fail("repeated_double_fault") }
    let cr2 = x86_64::registers::control::Cr2::read_raw();
    let handler_rsp: u64;
    // SAFETY: reading RSP changes no processor or memory state.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) handler_rsp, options(nomem, nostack, preserves_flags)); }
    let (guard, bottom) = crate::bsp_stack::overflow::guard_range();
    let saved_rsp = frame.stack_pointer.as_u64();
    let ist_start = bsp_ist_bottom() as u64;
    let ist_end = ist_start + DOUBLE_FAULT_STACK_SIZE as u64;
    if code != 0 { fail("error_code") }
    if !(guard <= cr2 && cr2 < bottom) { fail("cr2_outside_guard") }
    if !(bottom <= saved_rsp && saved_rsp <= bottom + 16) { fail("saved_rsp_not_at_bottom") }
    if !(ist_start < handler_rsp && handler_rsp < ist_end) { fail("handler_not_on_ist") }
    serial::write_fmt(format_args!(
        "WOLFOS_BSP_STACK_OVERFLOW_OK vector=8 error=0 cr2_guard_offset={:#x} saved_rsp_bottom_offset={:#x} handler_on_ist=1\n",
        cr2 - guard, saved_rsp - bottom
    ));
    serial::qemu_exit_success()
}

#[cfg(feature = "bsp-ist-guard-overflow-smoke")]
static BSP_IST_GUARDED: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "bsp-ist-guard-overflow-smoke")]
pub fn record_bsp_ist_guard(guarded: bool) {
    BSP_IST_GUARDED.store(guarded, Ordering::Release);
}

#[cfg(feature = "bsp-ist-guard-overflow-smoke")]
pub fn bsp_ist_guarded() -> bool {
    BSP_IST_GUARDED.load(Ordering::Acquire)
}

/// ADR-0180 smoke. First #DF (the BSP stack overflowed into its guard,
/// as in ADR-0145): check it, then push from just above the IST stack
/// bottom into the IST guard page. The #PF for that push cannot be
/// delivered on the same stack, so the CPU takes #DF again, on a fresh
/// IST top. Second #DF: pass only for error 0, CR2 inside the IST
/// guard, the saved RSP at the IST bottom and this handler on the IST
/// stack. Ends the QEMU run either way.
#[cfg(feature = "bsp-ist-guard-overflow-smoke")]
fn bsp_ist_overflow(frame: &InterruptStackFrame, code: u64) -> ! {
    let fail = |reason: &str| -> ! {
        serial::write_fmt(format_args!("WOLFOS_BSP_IST_OVERFLOW_FAIL reason={}\n", reason));
        crate::halt_forever()
    };
    let cr2 = x86_64::registers::control::Cr2::read_raw();
    let handler_rsp: u64;
    // SAFETY: reading RSP changes no processor or memory state.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) handler_rsp, options(nomem, nostack, preserves_flags)); }
    let ist_guard = bsp_ist_guard() as u64;
    let ist_bottom = bsp_ist_bottom() as u64;
    let ist_top = ist_bottom + DOUBLE_FAULT_STACK_SIZE as u64;
    let saved_rsp = frame.stack_pointer.as_u64();
    if code != 0 { fail("error_code") }
    if !(ist_bottom < handler_rsp && handler_rsp < ist_top) { fail("handler_not_on_ist") }
    match crate::bsp_stack::overflow::count_fault() {
        0 => {
            let (guard, bottom) = crate::bsp_stack::overflow::guard_range();
            if !(guard <= cr2 && cr2 < bottom) { fail("first_cr2_outside_stack_guard") }
            let start = ist_bottom + 16;
            // SAFETY: the handler abandons this frame for good; the second
            // #DF, delivered on the IST top, ends the run. Only the two
            // words above the IST bottom are written before the third push
            // hits the non-present IST guard.
            unsafe {
                core::arch::asm!(
                    "mov rsp, {start}",
                    "2:",
                    "push rax",
                    "jmp 2b",
                    start = in(reg) start,
                    options(noreturn)
                );
            }
        }
        1 => {
            if !(ist_guard <= cr2 && cr2 < ist_bottom) { fail("cr2_outside_ist_guard") }
            if !(ist_bottom <= saved_rsp && saved_rsp <= ist_bottom + 16) { fail("saved_rsp_not_at_ist_bottom") }
            serial::write_fmt(format_args!(
                "WOLFOS_BSP_IST_OVERFLOW_OK vector=8 error=0 cr2_ist_guard_offset={:#x} saved_rsp_ist_bottom_offset={:#x} handler_on_fresh_ist=1 double_faults=2\n",
                cr2 - ist_guard, saved_rsp - ist_bottom
            ));
            serial::qemu_exit_success()
        }
        _ => fail("repeated_double_fault"),
    }
}

#[cfg(feature = "exception-smoke")]
pub fn trigger_invalid_opcode() -> ! {
    serial::write_line("WOLFOS_EXCEPTION_TEST_BEGIN vector=6");
    // SAFETY: only the isolated QEMU exception smoke test enables this.
    unsafe { core::arch::asm!("ud2", options(noreturn)); }
}


// Secondary processors must not use BSP's non-reentrant serial fault logger.
// These AP handlers either acknowledge INT3 or fail-stop without unwinding.
extern "x86-interrupt" fn ap_breakpoint(_frame: InterruptStackFrame) {
    AP_BREAKPOINTS.fetch_add(1, Ordering::Release);
}

pub extern "x86-interrupt" fn ap_divide_error(_frame: InterruptStackFrame) {
    crate::halt_forever();
}

pub extern "x86-interrupt" fn ap_invalid_opcode(_frame: InterruptStackFrame) {
    crate::halt_forever();
}

pub extern "x86-interrupt" fn ap_general_protection_fault(
    #[cfg_attr(not(wolfos_desktop), expect(unused_mut, reason = "changed only where registers may be missing"))]
    mut frame: InterruptStackFrame,
    _code: u64,
) {
    #[cfg(wolfos_desktop)]
    if crate::msr::refused(&mut frame) {
        return;
    }
    #[cfg(not(wolfos_desktop))]
    let _ = frame;
    crate::halt_forever();
}

pub extern "x86-interrupt" fn ap_page_fault(
    _frame: InterruptStackFrame, _code: PageFaultErrorCode
) {
    crate::halt_forever();
}

extern "x86-interrupt" fn ap_double_fault(
    _frame: InterruptStackFrame, _code: u64
) -> ! {
    #[cfg(feature = "ap-stack-guard-overflow-smoke")]
    {
        let cr2 = x86_64::registers::control::Cr2::read_raw();
        let handler_rsp: u64;
        // SAFETY: reading RSP changes no processor or memory state.
        unsafe { core::arch::asm!("mov {}, rsp", out(reg) handler_rsp, options(nomem, nostack, preserves_flags)); }
        let before = crate::ap_stack::overflow::record(cr2, _frame.stack_pointer.as_u64(), handler_rsp, _code);
        // ADR-0183: the first #DF (boot stack into its guard) now overflows
        // this AP's own IST stack into the IST guard. The second #DF is
        // delivered on a fresh IST top; the BSP checks what it recorded.
        #[cfg(feature = "ap-ist-guard-overflow-smoke")]
        if before == 0 {
            let start = crate::ap_stack::overflow::target()
                .and_then(ap_ist_bottom)
                .map(|bottom| bottom as u64 + 16);
            if let Some(start) = start {
                // SAFETY: QEMU-only negative test on this AP's own IST
                // stack. This handler's frame is abandoned for good; only
                // the two words above the IST bottom are written before
                // the third push hits the non-present IST guard.
                unsafe {
                    core::arch::asm!(
                        "mov rsp, {start}",
                        "2:",
                        "push rax",
                        "jmp 2b",
                        start = in(reg) start,
                        options(noreturn)
                    );
                }
            }
        }
        #[cfg(not(feature = "ap-ist-guard-overflow-smoke"))]
        let _ = before;
    }
    crate::halt_forever()
}

/// The double-fault IST stack range [start, end) of an AP slot.
#[cfg(feature = "ap-stack-guard-overflow-smoke")]
pub fn ap_ist_range(index: usize) -> Option<(u64, u64)> {
    if index >= MAX_BOOT_CPUS { return None; }
    let start = ap_ist_bottom(index)? as u64;
    Some((start, start + DOUBLE_FAULT_STACK_SIZE as u64))
}

/// The IST guard page range [guard, IST bottom) of an AP slot (ADR-0183).
#[cfg(feature = "ap-ist-guard-overflow-smoke")]
pub fn ap_ist_guard_range(index: usize) -> Option<(u64, u64)> {
    Some((ap_ist_guard(index)? as u64, ap_ist_bottom(index)? as u64))
}
