//! PID-bound saved CPL3 trap frames, private CR3 ownership and RSP0 stacks.
//!
//! This is a *preflight/context storage* facility. It deliberately DOES NOT
//! write CR3, TSS.RSP0, switch xstate, execute IRETQ, or schedule userspace.
//! A later hardware gate must pin mappings and perform those operations.
//! Only a verified kernel trap (or explicit bootstrap) may supply a frame.
//! The stored whole 15-GPR + 5-word IRETQ frame can be passed to the
//! existing assembly entry once the independently audited handoff exists.
#[cfg(test)]
#[path = "user_syscall_abi.rs"]
mod standalone_abi;
#[cfg(test)]
use standalone_abi::{valid_user_rflags, UserSyscallFrame, FRAME_BYTES};
#[cfg(not(test))]
use crate::user_syscall_abi::{valid_user_rflags, UserSyscallFrame};
#[cfg(all(
    not(test),
    any(
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ),
))]
use crate::user_syscall_abi::FRAME_BYTES;
use wolfos_model::process_lifecycle::ProcessState;
use wolfos_model::process_table::ProcessTable;
// Only the process-table proof batches guarded admissions.
#[cfg(any(test, feature = "process-table-smoke"))]
use wolfos_model::process_table::GuardedBatchError;
#[cfg(any(
    test,
    feature = "p3-ring3-four-elf-preflight-smoke",
    feature = "smp-address-space-retirement-smoke",
))]
use wolfos_model::ring3_runqueue::{Handle as RunHandle, Ring3RunQueue, State as RunState};
#[cfg(test)]
use wolfos_model::ring3_runqueue::Error as RunError;

// Reuse the strict allocation-free ET_EXEC validator directly so this
// policy module remains independently rustc --test-able across QEMU flavors.
// The kernel shares its one copy; only the host test compiles a private one.
#[cfg(test)]
#[path = "elf64_preflight.rs"]
mod elf_preflight_for_admission;
#[cfg(all(not(test), feature = "process-table-smoke"))]
use crate::elf64_preflight as elf_preflight_for_admission;
#[cfg(any(test, feature = "process-table-smoke"))]
use elf_preflight_for_admission::ElfError;
// Only `admit_elf_batch` validates images: the same gates as it.
#[cfg(any(
    test,
    feature = "kernel-stack-lease-smoke",
    feature = "p2-handoff-preflight-smoke",
    feature = "p2-ring3-irq-ready-smoke",
    feature = "p2-ring3-timer-observe-smoke",
    feature = "p2-ring3-timer-preempt-smoke",
    feature = "p2-ring3-yield-smoke",
    feature = "process-table-smoke",
    feature = "user-context-smoke",
    feature = "user-fx-smoke",
))]
#[cfg(any(test, feature = "process-table-smoke", feature = "smp-address-space-retirement-smoke"))]
use elf_preflight_for_admission::{preflight as validate_elf, PAGE_BYTES};

/// No PID, PMM lease or saved IRET frame is published if the ELF-to-frame
/// validation fails, even for a late member of a multi-process batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "process-table-smoke"))]
pub enum ElfAdmissionError {
    Image { index: usize, reason: ElfError },
    EntryMismatch { index: usize },
    UnsafeUserStack { index: usize },
    Registry(GuardedBatchError<ContextError>),
}

pub const KSTACK_BYTES: u64 = 16 * 1024;
const USER_MIN: u64 = 0x10000;
const USER_END: u64 = 0x0000_8000_0000_0000;
const KERNEL_START: u64 = 0xffff_8000_0000_0000;
#[cfg(any(
    test,
    feature = "kernel-stack-lease-smoke",
    feature = "p2-handoff-preflight-smoke",
    feature = "p3-ring3-four-elf-preflight-smoke",
    feature = "process-table-smoke",
    feature = "user-context-smoke",
))]
const PHYS_END: u64 = 1 << 52;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextError {
    InvalidPid,
    NotResident,
    WrongState,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    BadCr3,
    BadUserPointer,
    BadSelectors,
    BadFlags,
    BadKernelStack,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    KernelStackOverlap,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    FrameOutsideKernelStack,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    AlreadyPrepared,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    Full,
    NotPrepared,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "user-context-smoke"))]
    OnlyOnePrepared,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "user-context-smoke"))]
    ActiveUserCr3,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "smp-address-space-retirement-smoke", feature = "user-context-smoke"))]
    StaleProcess,
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    NotRetired,
    #[cfg(any(test, feature = "p3-ring3-four-elf-preflight-smoke", feature = "smp-address-space-retirement-smoke"))]
    SchedulerMismatch,
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    NotHardwareTrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOrigin {
    /// Kernel-created initial frame, NOT captured from actual user execution.
    #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
    Bootstrap,
    /// Real, checked TSS.RSP0 interrupt stack copy; PID is RUNNING under CR3.
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    HardwareTrap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelStack {
    pub bottom: u64,
    pub top: u64,
}

impl KernelStack {
    pub fn valid(self) -> bool {
        self.bottom >= KERNEL_START
            && self.bottom & 15 == 0 && self.top & 15 == 0
            && self.bottom.checked_add(KSTACK_BYTES) == Some(self.top)
    }
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn overlaps(self, other: Self) -> bool {
        self.bottom < other.top && other.bottom < self.top
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredUserFrame {
    pub pid: u64,
    pub cr3_root: u64,
    pub kernel_stack: KernelStack,
    pub frame: UserSyscallFrame,
    pub origin: FrameOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    test,
    feature = "kernel-stack-lease-smoke",
    feature = "p2-handoff-preflight-smoke",
    feature = "p3-ring3-four-elf-preflight-smoke",
    feature = "user-context-smoke",
))]
pub struct ResumePlan {
    pub pid: u64,
    pub cr3_root: u64,
    pub rsp0: u64,
    pub frame: UserSyscallFrame,
    pub origin: FrameOrigin,
}

/// Fixed table stores whole register/IRET frames, never pointers into a
/// previous trap stack. This prevents a later interrupt stack overwrite
/// from changing the stored return frame. The caller still must validate
/// all mapped pages and active hardware state immediately before IRETQ.
pub struct UserContextBank<const SLOTS: usize> {
    entries: [Option<StoredUserFrame>; SLOTS],
}

impl<const SLOTS: usize> UserContextBank<SLOTS> {
    pub const fn new() -> Self { Self { entries: [None; SLOTS] } }

    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn count(&self) -> usize {
        self.entries.iter().filter(|x| x.is_some()).count()
    }

    pub fn snapshot(&self, pid: u64) -> Option<StoredUserFrame> {
        self.entries.iter().flatten().copied().find(|x| x.pid == pid)
    }

    fn validate_frame(frame: &UserSyscallFrame, origin: FrameOrigin) -> Result<(), ContextError> {
        if !(USER_MIN..USER_END).contains(&frame.hardware.rip)
            || !(USER_MIN..USER_END).contains(&frame.hardware.rsp)
        { return Err(ContextError::BadUserPointer) }
        let cs = frame.hardware.cs;
        let ss = frame.hardware.ss;
        if cs > u16::MAX as u64 || ss > u16::MAX as u64
            || cs & 7 != 3 || ss & 7 != 3
            || cs & !7 == 0 || ss & !7 == 0
            || cs & 4 != 0 || ss & 4 != 0
            || cs >> 3 == ss >> 3
        { return Err(ContextError::BadSelectors) }
        // Bootstrap frames keep IF masked. An independently authenticated
        // hardware IRQ can save IF=1; permitting that bit must NEVER make
        // IOPL, TF, DF, AC, VM or any reserved RFLAGS bit acceptable.
        let allowed = match origin {
            #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
            FrameOrigin::Bootstrap => valid_user_rflags(frame.hardware.rflags),
            #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
            FrameOrigin::HardwareTrap =>
                valid_user_rflags(frame.hardware.rflags & !(1 << 9)),
        };
        if !allowed { return Err(ContextError::BadFlags) }
        Ok(())
    }

    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    fn insert<const N: usize>(
        &mut self, table: &ProcessTable<SLOTS, N>,
        pid: u64, root: u64, stack: KernelStack, frame: UserSyscallFrame,
        origin: FrameOrigin, trap_at: Option<u64>,
    ) -> Result<(), ContextError> {
        if pid == 0 { return Err(ContextError::InvalidPid) }
        let process = table.snapshot(pid).ok_or(ContextError::NotResident)?;
        if process.cr3_root != root || root == 0 || root & 4095 != 0
            || root >= PHYS_END
        { return Err(ContextError::BadCr3) }
        if process.state != (match origin {
            #[cfg(any(test, feature = "kernel-stack-lease-smoke", feature = "p2-handoff-preflight-smoke", feature = "p3-ring3-four-elf-preflight-smoke", feature = "process-table-smoke", feature = "user-context-smoke"))]
            FrameOrigin::Bootstrap => ProcessState::Ready,
            #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
            FrameOrigin::HardwareTrap => ProcessState::Running,
        }) { return Err(ContextError::WrongState) }
        if !stack.valid() { return Err(ContextError::BadKernelStack) }
        Self::validate_frame(&frame, origin)?;
        if let Some(at) = trap_at {
            if at & 7 != 0 || at < stack.bottom
                || at.checked_add(FRAME_BYTES as u64)
                    .is_none_or(|end| end > stack.top)
            { return Err(ContextError::FrameOutsideKernelStack) }
        } else if origin != FrameOrigin::Bootstrap {
            return Err(ContextError::FrameOutsideKernelStack)
        }
        // Duplicate PIDs and overlapping per-process kernel RSP0 stacks
        // are rejected independently of private userspace PMM ownership.
        if self.snapshot(pid).is_some() {
            return Err(ContextError::AlreadyPrepared)
        }
        if self.entries.iter().flatten().any(|x| x.kernel_stack.overlaps(stack)) {
            return Err(ContextError::KernelStackOverlap)
        }
        let slot = self.entries.iter().position(Option::is_none)
            .ok_or(ContextError::Full)?;
        self.entries[slot] = Some(StoredUserFrame {
            pid, cr3_root: root, kernel_stack: stack, frame, origin,
        });
        Ok(())
    }

    /// Seed initial IRETQ-like frame from an audited loader plan. The caller
    /// must ensure lower-half RIP/RSP are backed by this process's own pages;
    /// this metadata check by itself does NOT prove a page is mapped.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn prepare_bootstrap<const N: usize>(
        &mut self, table: &ProcessTable<SLOTS,N>,
        pid: u64, root: u64, stack: KernelStack, frame: UserSyscallFrame,
    ) -> Result<(), ContextError> {
        self.insert(table, pid, root, stack, frame, FrameOrigin::Bootstrap, None)
    }

    /// Atomically seed multiple audited bootstrap contexts. A late invalid
    /// PID, root, stack overlap or user frame must never publish the earlier
    /// members of this batch or replace any previously stored context.
    ///
    /// Validation is shared with prepare_bootstrap(), including cross-batch
    /// kernel RSP0 stack exclusivity. Physical PMM stack allocations, ELF
    /// mappings, queue admission and real CPU state remain caller-owned.
    /// Staging only copies a bounded fixed-size no-heap context bank.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    #[cfg(any(test, feature = "process-table-smoke", feature = "smp-address-space-retirement-smoke"))]
    pub fn prepare_bootstrap_batch<const N: usize, const COUNT: usize>(
        &mut self,
        table: &ProcessTable<SLOTS, N>,
        requests: [(u64, u64, KernelStack, UserSyscallFrame); COUNT],
    ) -> Result<(), ContextError> {
        let mut staged = Self { entries: self.entries };
        for (pid, root, stack, frame) in requests {
            staged.prepare_bootstrap(table, pid, root, stack, frame)?;
        }
        *self = staged;
        Ok(())
    }

    /// Joint all-or-nothing admission of both NEW PID/PMM ownership and
    /// the initial saved CPL3 frame + private RSP0 stack for every owner.
    /// Candidate frames and kernel stacks are already allocated by the
    /// trusted caller; they remain caller-owned if ANY validation fails.
    ///
    /// Neither registry is published until both bounded validations pass.
    /// This cannot install page tables, enter userspace, dispatch a timer,
    /// enable IRQs or prove the backing of the selected ELF RIP and RSP.
    /// Invoke with local IRQs masked and externally serialized ledgers.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p2-ring3-irq-ready-smoke",
        feature = "p2-ring3-timer-observe-smoke",
        feature = "p2-ring3-timer-preempt-smoke",
        feature = "p2-ring3-yield-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
        feature = "user-fx-smoke",
    ))]
    #[cfg(any(test, feature = "process-table-smoke", feature = "smp-address-space-retirement-smoke"))]
    pub fn admit_bootstrap_batch<const N: usize, const COUNT: usize>(
        &mut self,
        table: &mut ProcessTable<SLOTS, N>,
        requests: [([u64; N], KernelStack, UserSyscallFrame); COUNT],
    ) -> Result<[u64; COUNT], GuardedBatchError<ContextError>> {
        let mut staged_bank = Self { entries: self.entries };
        let leases = core::array::from_fn(|i| {
            let owned = requests[i].0;
            (owned.first().copied().unwrap_or(0), owned)
        });
        let pids = table.reserve_batch_checked(leases, |candidate, minted| {
            let frames: [_; COUNT] = core::array::from_fn(|i| {
                (minted[i], requests[i].0.first().copied().unwrap_or(0),
                 requests[i].1, requests[i].2)
            });
            staged_bank.prepare_bootstrap_batch(candidate, frames)
        })?;
        // No remaining fallible operations: both ledgers publish together
        // in this trusted single-threaded/IRQ-disabled metadata phase.
        *self = staged_bank;
        Ok(pids)
    }

    /// Validate each exact ELF64 ET_EXEC byte image BEFORE jointly
    /// publishing fresh PID/PMM leases and saved bootstrap CPU contexts.
    ///
    /// Every RIP must match that image's strictly preflighted file-backed
    /// executable entry. The proposed aligned user RSP must address a
    /// separate lower-half stack page, not any PT_LOAD page of that ELF.
    /// The trusted loader MUST independently allocate/map/pin those pages
    /// and revalidate the bytes before making an actual hardware handoff.
    /// No mapping, physical PMM free, ELF execution, FX save or IRET occurs.
    ///
    /// A bad later ELF/entry/stack leaves BOTH registries unmodified;
    /// registry validation itself is performed by the same joint atomic
    /// transaction used for arbitrary bootstrap admission.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p2-ring3-irq-ready-smoke",
        feature = "p2-ring3-timer-observe-smoke",
        feature = "p2-ring3-timer-preempt-smoke",
        feature = "p2-ring3-yield-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
        feature = "user-fx-smoke",
    ))]
    #[cfg(any(test, feature = "process-table-smoke", feature = "smp-address-space-retirement-smoke"))]
    pub fn admit_elf_batch<const N: usize, const COUNT: usize>(
        &mut self,
        table: &mut ProcessTable<SLOTS, N>,
        requests: [(&[u8], [u64; N], KernelStack, UserSyscallFrame); COUNT],
    ) -> Result<[u64; COUNT], ElfAdmissionError> {
        for (index, (image, _, _, frame)) in requests.iter().enumerate() {
            let plan = validate_elf(image).map_err(|reason|
                ElfAdmissionError::Image { index, reason }
            )?;
            if frame.hardware.rip != plan.entry {
                return Err(ElfAdmissionError::EntryMismatch { index });
            }
            // On x86-64 the first push touches RSP-1. Reject a stack in
            // the mapped image, including BSS and shared text-page tails.
            let Some(last_byte) = frame.hardware.rsp.checked_sub(1) else {
                return Err(ElfAdmissionError::UnsafeUserStack { index });
            };
            let page = last_byte & !(PAGE_BYTES - 1);
            if frame.hardware.rsp & 15 != 0
                || page < USER_MIN || page >= USER_END
                || plan.segments.iter().flatten().any(|seg|
                    page < seg.page_end && seg.page_start < page + PAGE_BYTES
                )
            {
                return Err(ElfAdmissionError::UnsafeUserStack { index });
            }
        }
        let contexts = core::array::from_fn(|i| {
            (requests[i].1, requests[i].2, requests[i].3)
        });
        self.admit_bootstrap_batch(table, contexts)
            .map_err(ElfAdmissionError::Registry)
    }

    /// Snapshot the entire hardware trap, but only from a live PID whose
    /// actual CR3 is independently checked by the caller at the trap site.
    /// This DOES NOT suspend the process or switch the CPU.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    pub fn capture_trap<const N: usize>(
        &mut self, table: &ProcessTable<SLOTS,N>,
        pid: u64, actual_cr3: u64, stack: KernelStack, trap_at: u64,
        frame: UserSyscallFrame,
    ) -> Result<(), ContextError> {
        self.insert(table, pid, actual_cr3, stack, frame,
                    FrameOrigin::HardwareTrap, Some(trap_at))
    }

    /// Replace a previously seeded/saved PID context with a *copied* real
    /// CPL3 IRQ/trap frame. The caller MUST independently establish that
    /// the active CR3, live CPL3 trap provenance, TSS.RSP0, CPU/FX owner and
    /// interrupt lifecycle all belong to this PID, with interrupts masked.
    ///
    /// This does no MMIO, switching, IRETQ or FPU bookkeeping. It does not
    /// infer CPU provenance from a caller-supplied pointer. The exact
    /// top-of-RSP0 frame address and the entire safe IF-enabled user IRET
    /// frame are checked BEFORE replacing the existing record. The original
    /// PID, CR3 lease and private kernel stack remain immutable.
    /// A failed update leaves the stored frame and origin unchanged.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    pub fn refresh_authenticated_trap<const N: usize>(
        &mut self, table: &ProcessTable<SLOTS,N>,
        pid: u64, actual_cr3: u64, stack: KernelStack, trap_at: u64,
        frame: UserSyscallFrame,
    ) -> Result<(), ContextError> {
        if pid == 0 { return Err(ContextError::InvalidPid) }
        let process = table.snapshot(pid).ok_or(ContextError::NotResident)?;
        if process.state != ProcessState::Running {
            return Err(ContextError::WrongState)
        }
        if actual_cr3 == 0 || actual_cr3 & 4095 != 0
            || actual_cr3 >= PHYS_END || process.cr3_root != actual_cr3
        { return Err(ContextError::BadCr3) }
        let index = self.entries.iter().position(|e|
            e.is_some_and(|stored| stored.pid == pid))
            .ok_or(ContextError::NotPrepared)?;
        let stored = self.entries[index].unwrap();
        if stored.cr3_root != process.cr3_root {
            return Err(ContextError::StaleProcess)
        }
        if !stack.valid() || stack != stored.kernel_stack {
            return Err(ContextError::BadKernelStack)
        }
        if stack.top.checked_sub(FRAME_BYTES as u64) != Some(trap_at)
            || trap_at & 7 != 0
        { return Err(ContextError::FrameOutsideKernelStack) }
        // Real IF-enabled Ring3 task preemption. Bootstrap metadata may
        // be IF-masked, but a supposedly timer-interrupted CPL3 frame may
        // not silently disable interrupts upon its later restoration.
        if frame.hardware.rflags & (1 << 9) == 0 {
            return Err(ContextError::BadFlags)
        }
        Self::validate_frame(&frame, FrameOrigin::HardwareTrap)?;
        self.entries[index] = Some(StoredUserFrame {
            frame, origin: FrameOrigin::HardwareTrap, ..stored
        });
        Ok(())
    }

    /// Return next *metadata* candidate in PID order. The supplied boot CR3
    /// MUST be read from actual hardware on a disjoint supervisor stack.
    /// Does not mutate process state or activate any context. It refuses a
    /// still-live user CR3 to avoid authorizing an unsafe return.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn plan_next<const N: usize>(
        &self, table: &ProcessTable<SLOTS,N>, current_pid: u64,
        actual_kernel_cr3: u64,
    ) -> Result<ResumePlan, ContextError> {
        if actual_kernel_cr3 == 0 || actual_kernel_cr3 & 4095 != 0
            || actual_kernel_cr3 >= PHYS_END
        { return Err(ContextError::BadCr3) }
        // Check every live PID in the ownership registry, not just
        // prepared frames: an unprepared READY process also owns its CR3.
        if table.owns_live_cr3(actual_kernel_cr3) {
            return Err(ContextError::ActiveUserCr3)
        }
        if self.snapshot(current_pid).is_none() {
            return Err(ContextError::NotPrepared)
        }
        let mut eligible = 0;
        let mut best_above: Option<StoredUserFrame> = None;
        let mut best_any: Option<StoredUserFrame> = None;
        for ctx in self.entries.iter().flatten().copied() {
            let process = table.snapshot(ctx.pid).ok_or(ContextError::StaleProcess)?;
            if process.cr3_root != ctx.cr3_root { return Err(ContextError::StaleProcess) }
            if process.cr3_root == actual_kernel_cr3 {
                return Err(ContextError::ActiveUserCr3)
            }
            // A BLOCKED PID stays resident and owns its CR3, frames and
            // saved context. Audit that context, but never select it until
            // an independently authorized wake changes its state to READY.
            if !matches!(process.state,
                ProcessState::Ready | ProcessState::Running | ProcessState::Blocked) {
                return Err(ContextError::WrongState)
            }
            if !ctx.kernel_stack.valid() { return Err(ContextError::BadKernelStack) }
            Self::validate_frame(&ctx.frame, ctx.origin)?;
            if process.state == ProcessState::Blocked {
                if ctx.pid == current_pid { return Err(ContextError::WrongState) }
                continue;
            }
            if ctx.pid != current_pid {
                eligible += 1;
                if best_any.is_none_or(|old| ctx.pid < old.pid) { best_any = Some(ctx); }
                if ctx.pid > current_pid
                    && best_above.is_none_or(|old| ctx.pid < old.pid) {
                    best_above = Some(ctx);
                }
            }
        }
        if eligible == 0 { return Err(ContextError::OnlyOnePrepared) }
        let next = best_above.or(best_any).ok_or(ContextError::OnlyOnePrepared)?;
        Ok(ResumePlan { pid: next.pid, cr3_root: next.cr3_root,
            rsp0: next.kernel_stack.top, frame: next.frame, origin: next.origin })
    }

    /// Plan an explicitly selected READY PID from a trusted scheduler policy.
    /// This is metadata only: it does NOT prove a timer IRQ, load CR3, switch
    /// TSS/FX state, or execute IRETQ. The caller must independently check the
    /// scheduler's generation-safe handle and authenticate both trap frames.
    ///
    /// Validate the *whole* resident bank first (including a stale unrelated
    /// context), then refuse the current PID or any non-READY destination.
    /// A policy may choose a different READY PID than the PID-order fallback.
    #[cfg(any(test, feature = "p3-ring3-four-elf-preflight-smoke"))]
    pub fn plan_selected<const N: usize>(
        &self, table: &ProcessTable<SLOTS,N>,
        current_pid: u64, selected_pid: u64, actual_kernel_cr3: u64,
    ) -> Result<ResumePlan, ContextError> {
        if selected_pid == 0 || selected_pid == current_pid {
            return Err(ContextError::InvalidPid)
        }
        // plan_next audits every prepared context and verifies that the
        // supplied supervisor root is not owned by ANY live user process.
        let _ = self.plan_next(table, current_pid, actual_kernel_cr3)?;
        let selected = self.snapshot(selected_pid).ok_or(ContextError::NotPrepared)?;
        let process = table.snapshot(selected_pid).ok_or(ContextError::StaleProcess)?;
        if process.state != ProcessState::Ready {
            return Err(ContextError::WrongState)
        }
        Ok(ResumePlan {
            pid: selected.pid, cr3_root: selected.cr3_root,
            rsp0: selected.kernel_stack.top, frame: selected.frame,
            origin: selected.origin,
        })
    }

    /// Ensure READY/RUNNING/BLOCKED scheduler slots agree with the entire
    /// surviving process registry and have matching saved CR3 ownership.
    /// This shared audit is policy-only: it cannot authenticate a hardware
    /// trap, detect a physical IRQ or prove a saved FPU image.
    #[cfg(any(test, feature = "p3-ring3-four-elf-preflight-smoke"))]
    fn audit_live_queue_members<const N: usize>(
        &self, table: &ProcessTable<SLOTS, N>,
        queue: &Ring3RunQueue<SLOTS>,
    ) -> Result<(), ContextError> {
        for slot in queue.slots() {
            let expected = match slot.state {
                RunState::Ready | RunState::Running => ProcessState::Ready,
                RunState::Blocked => ProcessState::Blocked,
                RunState::Empty | RunState::Exited => continue,
            };
            let process = table.snapshot(slot.handle.pid).ok_or(ContextError::StaleProcess)?;
            if process.state != expected { return Err(ContextError::WrongState) }
            let stored = self.snapshot(slot.handle.pid).ok_or(ContextError::NotPrepared)?;
            if stored.cr3_root != process.cr3_root {
                return Err(ContextError::StaleProcess)
            }
            if !stored.kernel_stack.valid() { return Err(ContextError::BadKernelStack) }
            Self::validate_frame(&stored.frame, stored.origin)?;
        }
        Ok(())
    }

    /// Audit one exact generation-tagged READY/BLOCKED runqueue entry
    /// against the matching live process registry and a previously saved
    /// genuine CPL3 trap *record*. Bootstrap-only frames cannot be treated
    /// as suspended contexts. No frame, registry or queue state is changed.
    ///
    /// This validates stored metadata, including safe IF-enabled IRET flags,
    /// but cannot itself prove CPU-local trap provenance, FXSAVE ownership,
    /// locked scheduling, mapped user pages, or that the caller really saved
    /// the frame from Ring3. Those proofs belong to the trusted trap path.
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    pub fn verify_saved_binding<const N: usize>(
        &self,
        table: &ProcessTable<SLOTS, N>,
        queue: &Ring3RunQueue<SLOTS>,
        handle: RunHandle,
    ) -> Result<(), ContextError> {
        if handle.pid == 0 { return Err(ContextError::InvalidPid) }
        let state = queue.slots().iter()
            .find(|slot| slot.state != RunState::Empty && slot.handle == handle)
            .map(|slot| slot.state).ok_or(ContextError::SchedulerMismatch)?;
        let expected = match state {
            RunState::Ready => ProcessState::Ready,
            RunState::Blocked => ProcessState::Blocked,
            _ => return Err(ContextError::WrongState),
        };
        let process = table.snapshot(handle.pid).ok_or(ContextError::NotResident)?;
        if process.state != expected { return Err(ContextError::WrongState) }
        let saved = self.snapshot(handle.pid).ok_or(ContextError::NotPrepared)?;
        if saved.pid != handle.pid || saved.cr3_root != process.cr3_root {
            return Err(ContextError::StaleProcess);
        }
        if !saved.kernel_stack.valid() { return Err(ContextError::BadKernelStack) }
        if saved.origin != FrameOrigin::HardwareTrap {
            return Err(ContextError::NotHardwareTrap);
        }
        if saved.frame.hardware.rflags & (1 << 9) == 0 {
            return Err(ContextError::BadFlags);
        }
        Self::validate_frame(&saved.frame, FrameOrigin::HardwareTrap)
    }

    /// Validate a scheduler-selected post-park handoff before any hardware
    /// IRETQ/CR3/TSS/FX action. The *trusted trap handler* must have already
    /// authenticated IRQ/syscall provenance, saved GPR/FX state, and parked
    /// the source in the process registry. No hardware state is changed here.
    ///
    /// Require the last actual timer/yield policy decision to identify the
    /// exact source and destination (a newly woken READY PID is insufficient).
    /// This still does NOT authenticate real IRQ/syscall provenance.
    /// Require exact generation-safe source/destination queue handles and
    /// one policy RUNNING target, then audit every READY/RUNNING/BLOCKED
    /// queue member against resident PID/context ownership. EXITED queue
    /// tombstones need no live process record. This never attributes an IRQ.
    #[cfg(any(test, feature = "p3-ring3-four-elf-preflight-smoke"))]
    pub fn plan_queue_handoff<const N: usize>(
        &self, table: &ProcessTable<SLOTS, N>,
        queue: &Ring3RunQueue<SLOTS>,
        from: RunHandle, to: RunHandle, actual_kernel_cr3: u64,
    ) -> Result<ResumePlan, ContextError> {
        if from.pid == 0 || to.pid == 0 || from == to {
            return Err(ContextError::SchedulerMismatch)
        }
        let slots = queue.slots();
        if queue.running() != Some(to)
            || queue.last_policy_handoff() != Some((from, to))
            || !slots.iter().any(|s| s.handle == from && s.state == RunState::Ready)
            || !slots.iter().any(|s| s.handle == to && s.state == RunState::Running)
        { return Err(ContextError::SchedulerMismatch) }
        // All user contexts must be parked before privileged-state
        // restoration. A RUNNING registry owner hidden behind an EXITED
        // policy tombstone must not authorize a second CPU owner.
        if table.running() != 0 {
            return Err(ContextError::WrongState)
        }

        // BLOCKED slots are still live owners. A one-sided block/wake,
        // missing saved context or stale CR3 must invalidate the whole plan.
        self.audit_live_queue_members(table, queue)?;
        self.plan_selected(table, from.pid, to.pid, actual_kernel_cr3)
    }

    /// Plan the *destination* of an already authenticated BLOCK trap when
    /// the source is BLOCKED and the queue has dispatched a READY peer.
    ///
    /// A BLOCK event is NOT a timer/yield handoff. It must not increase
    /// timer_switches or fabricate IRQ proof. The caller must independently
    /// authenticate the actual CPL3 trap, saved GPR/IRET and FPU state,
    /// read the active kernel CR3 and ensure that the source has been
    /// parked/blocked BEFORE using this read-only metadata authorization.
    /// The output is not itself permission to perform a hardware IRETQ.
    #[cfg(any(test, feature = "p3-ring3-four-elf-preflight-smoke"))]
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "process-table-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn plan_blocked_handoff<const N: usize>(
        &self, table: &ProcessTable<SLOTS, N>,
        queue: &Ring3RunQueue<SLOTS>,
        blocked: RunHandle, selected: RunHandle, actual_kernel_cr3: u64,
    ) -> Result<ResumePlan, ContextError> {
        if blocked.pid == 0 || selected.pid == 0 || blocked == selected {
            return Err(ContextError::SchedulerMismatch)
        }
        let slots = queue.slots();
        if queue.running() != Some(selected)
            || queue.last_block_handoff() != Some((blocked, selected))
            || !slots.iter().any(|s|
                s.handle == blocked && s.state == RunState::Blocked)
            || !slots.iter().any(|s|
                s.handle == selected && s.state == RunState::Running)
        { return Err(ContextError::SchedulerMismatch) }
        if table.running() != 0 { return Err(ContextError::WrongState) }
        if actual_kernel_cr3 == 0 || actual_kernel_cr3 & 4095 != 0
            || actual_kernel_cr3 >= PHYS_END
        { return Err(ContextError::BadCr3) }
        if table.owns_live_cr3(actual_kernel_cr3) {
            return Err(ContextError::ActiveUserCr3)
        }
        // Unlike timer/yield, the source is BLOCKED. Calling plan_selected
        // would reject this source in plan_next; audit the complete saved
        // context bank without making the BLOCKED PID runnable.
        self.audit_live_queue_members(table, queue)?;
        for ctx in self.entries.iter().flatten() {
            let process = table.snapshot(ctx.pid).ok_or(ContextError::StaleProcess)?;
            if process.cr3_root != ctx.cr3_root {
                return Err(ContextError::StaleProcess)
            }
            if !matches!(process.state, ProcessState::Ready | ProcessState::Blocked) {
                return Err(ContextError::WrongState)
            }
            if !ctx.kernel_stack.valid() { return Err(ContextError::BadKernelStack) }
            Self::validate_frame(&ctx.frame, ctx.origin)?;
        }
        let target = self.snapshot(selected.pid).ok_or(ContextError::NotPrepared)?;
        Ok(ResumePlan {
            pid: target.pid, cr3_root: target.cr3_root,
            rsp0: target.kernel_stack.top, frame: target.frame,
            origin: target.origin,
        })
    }

    /// A context can be removed only after ProcessTable has revoked that
    /// PID via cancellation/reaping; never free a saved live trap frame.
    #[cfg(any(
        test,
        feature = "kernel-stack-lease-smoke",
        feature = "p2-handoff-preflight-smoke",
        feature = "p3-ring3-four-elf-preflight-smoke",
        feature = "process-table-smoke",
        feature = "user-context-smoke",
    ))]
    pub fn retire<const N: usize>(
        &mut self, table: &ProcessTable<SLOTS,N>, pid: u64,
    ) -> Result<(), ContextError> {
        let index = self.entries.iter().position(|e| e.is_some_and(|x| x.pid == pid))
            .ok_or(ContextError::NotPrepared)?;
        if table.snapshot(pid).is_some() { return Err(ContextError::NotRetired) }
        self.entries[index] = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(start: u64) -> [u64;7] {
        core::array::from_fn(|i| start + (i as u64) * 4096)
    }
    fn stack(at: u64) -> KernelStack {
        KernelStack { bottom: at, top: at + KSTACK_BYTES }
    }
    fn frame(rip: u64, marker: u64) -> UserSyscallFrame {
        let mut x = UserSyscallFrame::default();
        x.hardware.rip = rip;
        x.hardware.rsp = 0x405000;
        x.hardware.cs = 0x2b;
        x.hardware.ss = 0x23;
        x.hardware.rflags = 0x2;
        x.registers.rax = marker;
        x.registers.r12 = marker.wrapping_mul(3);
        x
    }
    fn two() -> (ProcessTable<2,7>,UserContextBank<2>) {
        let mut t = ProcessTable::new();
        t.reserve(0x1000,frames(0x1000)).unwrap();
        t.reserve(0x10000,frames(0x10000)).unwrap();
        (t,UserContextBank::new())
    }



    #[test]
    fn multi_pid_batch_then_bootstrap_failure_requires_exact_owned_rollback() {
        // Integrate the two bounded transaction layers without claiming
        // they form one global transaction. The trusted caller must release
        // process-table leases after a rejected *context* preparation.
        let mut table = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let owned = roots.map(frames);
        let pids = table.reserve_batch([
            (roots[0], owned[0]), (roots[1], owned[1]),
            (roots[2], owned[2]), (roots[3], owned[3]),
        ]).unwrap();
        assert_eq!(pids, [1, 2, 3, 4]);
        assert_eq!(table.occupied(), 4);
        assert_eq!(table.running(), 0);
        let bottom = 0xffff_8000_0a00_0000;
        let stacks = core::array::from_fn::<_, 4, _>(|i|
            stack(bottom + i as u64 * 0x10000)
        );
        let mut bad = frame(0x404000, pids[3]);
        bad.hardware.rflags = 0x202;
        assert_eq!(bank.prepare_bootstrap_batch(&table, [
            (pids[0], roots[0], stacks[0], frame(0x401000, pids[0])),
            (pids[1], roots[1], stacks[1], frame(0x402000, pids[1])),
            (pids[2], roots[2], stacks[2], frame(0x403000, pids[2])),
            (pids[3], roots[3], stacks[3], bad),
        ]), Err(ContextError::BadFlags));
        assert_eq!(bank.count(), 0,
            "a late malformed frame may not publish earlier PID contexts");
        assert_eq!(table.occupied(), 4,
            "a separate context failure must NOT silently lose PMM ownership");
        // Explicit caller compensation releases exact PMM lease metadata,
        // with no actual frees or CR3 activation performed by either ledger.
        for i in [3, 1, 0, 2] {
            assert_eq!(table.cancel_ready(pids[i], 0x90000), Ok(owned[i]));
            assert_eq!(table.snapshot(pids[i]), None);
        }
        assert_eq!(table.occupied(), 0);
        assert_eq!(bank.count(), 0);
        assert_eq!(table.reserve_batch([(roots[0], owned[0])]), Ok([5]),
            "failed bootstrap must not resurrect stale PID generations");
        assert_eq!(table.cancel_ready(5, 0x90000), Ok(owned[0]));
    }

    fn staged_et_exec(entry: u64) -> [u8; 512] {
        let mut data = [0u8; 512];
        data[..4].copy_from_slice(b"\x7fELF");
        data[4..7].copy_from_slice(&[2, 1, 1]);
        data[16..18].copy_from_slice(&2u16.to_le_bytes());
        data[18..20].copy_from_slice(&62u16.to_le_bytes());
        data[20..24].copy_from_slice(&1u32.to_le_bytes());
        data[24..32].copy_from_slice(&entry.to_le_bytes());
        data[32..40].copy_from_slice(&64u64.to_le_bytes());
        data[52..54].copy_from_slice(&64u16.to_le_bytes());
        data[54..56].copy_from_slice(&56u16.to_le_bytes());
        data[56..58].copy_from_slice(&1u16.to_le_bytes());
        data[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        data[68..72].copy_from_slice(&5u32.to_le_bytes()); // R|X
        data[72..80].copy_from_slice(&0x100u64.to_le_bytes());
        data[80..88].copy_from_slice(&entry.to_le_bytes());
        data[96..104].copy_from_slice(&8u64.to_le_bytes());
        data[104..112].copy_from_slice(&0x900u64.to_le_bytes());
        data[112..120].copy_from_slice(&4096u64.to_le_bytes());
        data[0x100] = 0x90;
        data
    }

    #[test]
    fn elf64_gate_refuses_late_corrupt_image_entry_and_colliding_user_stack_atomically() {
        let a = staged_et_exec(0x401100);
        let b = staged_et_exec(0x501100);
        let mut bad = staged_et_exec(0x601100);
        let mut table = ProcessTable::<3, 7>::new();
        let mut bank = UserContextBank::<3>::new();
        let owned = [frames(0x10000), frames(0x20000), frames(0x30000)];
        let stacks = [
            stack(0xffff_8000_0d00_0000),
            stack(0xffff_8000_0d01_0000),
            stack(0xffff_8000_0d02_0000),
        ];
        let entries = [
            frame(0x401100, 1), frame(0x501100, 2), frame(0x601100, 3),
        ];
        // Malformed late ET_EXEC is rejected before ANY process generation
        // or saved bootstrap context can be published.
        bad[68..72].copy_from_slice(&7u32.to_le_bytes()); // W+X
        assert_eq!(bank.admit_elf_batch(&mut table, [
            (&a, owned[0], stacks[0], entries[0]),
            (&b, owned[1], stacks[1], entries[1]),
            (&bad, owned[2], stacks[2], entries[2]),
        ]), Err(ElfAdmissionError::Image {
            index: 2, reason: ElfError::InvalidPermissions,
        }));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        let mut wrong_entry = entries[1];
        wrong_entry.hardware.rip += 1;
        assert_eq!(bank.admit_elf_batch(&mut table, [
            (&a, owned[0], stacks[0], entries[0]),
            (&b, owned[1], stacks[1], wrong_entry),
        ]), Err(ElfAdmissionError::EntryMismatch { index: 1 }));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        let mut stack_in_text = entries[1];
        stack_in_text.hardware.rsp = 0x501180;
        assert_eq!(bank.admit_elf_batch(&mut table, [
            (&a, owned[0], stacks[0], entries[0]),
            (&b, owned[1], stacks[1], stack_in_text),
        ]), Err(ElfAdmissionError::UnsafeUserStack { index: 1 }));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        // ET_EXEC validation can succeed but late registry validation must
        // still roll back BOTH ledgers, including all minted PID numbers.
        let mut bad_flags = entries[1];
        bad_flags.hardware.rflags = 0x202;
        assert_eq!(bank.admit_elf_batch(&mut table, [
            (&a, owned[0], stacks[0], entries[0]),
            (&b, owned[1], stacks[1], bad_flags),
        ]), Err(ElfAdmissionError::Registry(
            GuardedBatchError::Validate(ContextError::BadFlags)
        )));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        let minted = bank.admit_elf_batch(&mut table, [
            (&a, owned[0], stacks[0], entries[0]),
            (&b, owned[1], stacks[1], entries[1]),
        ]).unwrap();
        assert_eq!(minted, [1, 2]);
        assert_eq!(table.occupied(), 2);
        assert_eq!(bank.count(), 2);
        for i in 0..2 {
            assert_eq!(table.snapshot(minted[i]).unwrap().frames, owned[i]);
            assert_eq!(bank.snapshot(minted[i]).unwrap().frame, entries[i]);
        }
        let frozen = (table.snapshot(1), table.snapshot(2),
                      bank.snapshot(1), bank.snapshot(2));
        let mut text_overwrite = entries[2];
        text_overwrite.hardware.rsp = 0x601120;
        assert_eq!(bank.admit_elf_batch(&mut table, [
            (&bad, owned[2], stacks[2], text_overwrite),
        ]), Err(ElfAdmissionError::Image {
            index: 0, reason: ElfError::InvalidPermissions,
        }));
        assert_eq!((table.snapshot(1), table.snapshot(2),
                    bank.snapshot(1), bank.snapshot(2)), frozen);
        for i in [1usize, 0] {
            assert_eq!(table.cancel_ready(minted[i], 0x90000), Ok(owned[i]));
            bank.retire(&table, minted[i]).unwrap();
        }
        assert_eq!((table.occupied(), bank.count()), (0, 0));
        assert_eq!(bank.admit_elf_batch::<7, 0>(&mut table, []), Ok([]));
    }

    #[test]
    fn joint_admission_is_all_or_nothing_across_pid_pmm_and_user_cpu_contexts() {
        let mut table = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let leases = [
            frames(0x10000), frames(0x20000),
            frames(0x30000), frames(0x40000),
        ];
        let k = [
            stack(0xffff_8000_0c00_0000), stack(0xffff_8000_0c01_0000),
            stack(0xffff_8000_0c02_0000), stack(0xffff_8000_0c03_0000),
        ];
        let good = [frame(0x401000, 1), frame(0x402000, 2),
                    frame(0x403000, 3), frame(0x404000, 4)];
        let mut wrong_flags = good[2];
        wrong_flags.hardware.rflags = 0x202;
        assert_eq!(bank.admit_bootstrap_batch(&mut table, [
            (leases[0], k[0], good[0]),
            (leases[1], k[1], good[1]),
            (leases[2], k[2], wrong_flags),
        ]), Err(GuardedBatchError::Validate(ContextError::BadFlags)));
        assert_eq!((table.occupied(), table.running(), bank.count()), (0, 0, 0));
        assert_eq!(table.snapshot(1), None);

        let mut alias = leases[1];
        alias[5] = leases[0][3];
        assert_eq!(bank.admit_bootstrap_batch(&mut table, [
            (leases[0], k[0], good[0]),
            (alias, k[1], good[1]),
        ]), Err(GuardedBatchError::Table(
            wolfos_model::process_table::TableError::PhysicalAlias,
        )));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        // An RSP0 overlap after the first staged PID is valid must NOT
        // spend PID 1, nor commit that PID's address space or trap frame.
        assert_eq!(bank.admit_bootstrap_batch(&mut table, [
            (leases[0], k[0], good[0]),
            (leases[1], k[0], good[1]),
        ]), Err(GuardedBatchError::Validate(
            ContextError::KernelStackOverlap,
        )));
        assert_eq!((table.occupied(), bank.count()), (0, 0));

        let minted = bank.admit_bootstrap_batch(&mut table, [
            (leases[0], k[0], good[0]),
            (leases[1], k[1], good[1]),
            (leases[2], k[2], good[2]),
        ]).unwrap();
        assert_eq!(minted, [1, 2, 3],
            "failed joint transactions must not burn PID generations");
        assert_eq!((table.occupied(), table.running(), bank.count()), (3, 0, 3));
        for i in 0..3 {
            let rec = table.snapshot(minted[i]).unwrap();
            let ctx = bank.snapshot(minted[i]).unwrap();
            assert_eq!(rec.frames, leases[i]);
            assert_eq!(rec.cr3_root, ctx.cr3_root);
            assert_eq!(ctx.kernel_stack, k[i]);
            assert_eq!(ctx.frame, good[i]);
            assert_eq!(ctx.origin, FrameOrigin::Bootstrap);
        }
        let unchanged = minted.map(|pid| (table.snapshot(pid), bank.snapshot(pid)));
        assert_eq!(bank.admit_bootstrap_batch(&mut table, [
            (leases[3], k[1], good[3]),
        ]), Err(GuardedBatchError::Validate(ContextError::KernelStackOverlap)));
        assert_eq!(bank.count(), 3);
        assert_eq!(table.snapshot(4), None);
        assert_eq!(minted.map(|pid| (table.snapshot(pid), bank.snapshot(pid))), unchanged);

        assert_eq!(bank.admit_bootstrap_batch::<7, 0>(&mut table, []), Ok([]));
        for i in [2, 0, 1] {
            assert_eq!(table.cancel_ready(minted[i], 0x90000), Ok(leases[i]));
            bank.retire(&table, minted[i]).unwrap();
        }
        assert_eq!((table.occupied(), bank.count()), (0, 0));
        let final_pid = bank.admit_bootstrap_batch(&mut table, [
            (leases[3], k[3], good[3]),
        ]).unwrap();
        assert_eq!(final_pid, [4]);
        assert_eq!(table.cancel_ready(final_pid[0], 0x90000), Ok(leases[3]));
        bank.retire(&table, final_pid[0]).unwrap();
        assert_eq!((table.occupied(), bank.count()), (0, 0));
    }

    #[test]
    fn atomic_bootstrap_batch_rejects_late_invalid_context_without_partial_publish() {
        let mut table = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let pids = core::array::from_fn::<_, 4, _>(|i| {
            table.reserve(roots[i], frames(roots[i])).unwrap()
        });
        let base = 0xffff_8000_0800_0000;
        let stacks = core::array::from_fn::<_, 4, _>(|i|
            stack(base + (i as u64) * 0x10000)
        );
        bank.prepare_bootstrap(
            &table, pids[0], roots[0], stacks[0], frame(0x401000, 1),
        ).unwrap();
        let retained = bank.snapshot(pids[0]);
        assert_eq!(bank.count(), 1);

        // Two proposed contexts share a kernel RSP0 stack. The first
        // candidate is valid but must NOT become visible after rejection.
        assert_eq!(
            bank.prepare_bootstrap_batch(&table, [
                (pids[1], roots[1], stacks[1], frame(0x402000, 2)),
                (pids[2], roots[2], stacks[1], frame(0x403000, 3)),
            ]),
            Err(ContextError::KernelStackOverlap),
        );
        assert_eq!(bank.count(), 1);
        assert_eq!(bank.snapshot(pids[0]), retained);
        assert_eq!(bank.snapshot(pids[1]), None);
        assert_eq!(bank.snapshot(pids[2]), None);

        // Reject a late invalid user RFLAGS even though earlier pending
        // contexts are individually valid. No GPR/IRET state leaks.
        let mut bad = frame(0x404000, 4);
        bad.hardware.rflags = 0x202;
        assert_eq!(
            bank.prepare_bootstrap_batch(&table, [
                (pids[1], roots[1], stacks[1], frame(0x402000, 2)),
                (pids[2], roots[2], stacks[2], frame(0x403000, 3)),
                (pids[3], roots[3], stacks[3], bad),
            ]),
            Err(ContextError::BadFlags),
        );
        assert_eq!(bank.count(), 1);
        assert_eq!(bank.snapshot(pids[0]), retained);
        for pid in pids[1..].iter().copied() {
            assert_eq!(bank.snapshot(pid), None);
        }

        // A root borrowed from a different resident owner cannot publish
        // a context, and a second batch member cannot reuse a staged PID.
        assert_eq!(
            bank.prepare_bootstrap_batch(&table, [
                (pids[1], roots[1], stacks[1], frame(0x402000, 2)),
                (pids[2], roots[1], stacks[2], frame(0x403000, 3)),
            ]),
            Err(ContextError::BadCr3),
        );
        assert_eq!(
            bank.prepare_bootstrap_batch(&table, [
                (pids[1], roots[1], stacks[1], frame(0x402000, 2)),
                (pids[1], roots[1], stacks[1], frame(0x402800, 2)),
            ]),
            Err(ContextError::AlreadyPrepared),
        );
        assert_eq!(bank.count(), 1);

        // A correct batch commits all three separately owned private
        // RSP0 stacks, full user GPR/IRET frames, and immutable CR3 roots.
        bank.prepare_bootstrap_batch(&table, [
            (pids[1], roots[1], stacks[1], frame(0x402000, 2)),
            (pids[2], roots[2], stacks[2], frame(0x403000, 3)),
            (pids[3], roots[3], stacks[3], frame(0x404000, 4)),
        ]).unwrap();
        assert_eq!(bank.count(), 4);
        for i in 0..4 {
            let stored = bank.snapshot(pids[i]).unwrap();
            assert_eq!(stored.cr3_root, roots[i]);
            assert_eq!(stored.kernel_stack, stacks[i]);
            assert_eq!(stored.frame.registers.rax, pids[i]);
            assert_eq!(stored.frame.registers.r12, pids[i] * 3);
            assert_eq!(stored.origin, FrameOrigin::Bootstrap);
        }
        assert_eq!(bank.prepare_bootstrap_batch::<7, 0>(&table, []), Ok(()));
        assert_eq!(bank.count(), 4);
        assert_eq!(table.occupied(), 4);
        assert_eq!(table.running(), 0);
    }

    #[test]
    fn four_policy_handoffs_bind_generation_cr3_rsp0_and_full_gprs() {
        let mut table = ProcessTable::<4, 7>::new();
        let mut contexts = UserContextBank::<4>::new();
        let mut queue = Ring3RunQueue::<4>::new();
        let mut handles = [RunHandle { pid: 0, generation: 0 }; 4];
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let bottom = 0xffff_8000_0300_0000;
        for i in 0..4 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            handles[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 200 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(handles[0]));
        for turn in 0..32 {
            let from = handles[turn % 4];
            let to = if turn % 2 == 0 {
                queue.timer_tick(from).unwrap()
            } else {
                queue.voluntary_yield(from).unwrap()
            };
            assert_eq!(to, handles[(turn + 1) % 4]);
            let planned = contexts.plan_queue_handoff(
                &table, &queue, from, to, 0x90000,
            ).unwrap();
            assert_eq!(planned.pid, to.pid);
            assert_eq!(planned.cr3_root, roots[(to.pid - 1) as usize]);
            assert_eq!(planned.rsp0,
                bottom + (to.pid - 1) * 0x10000 + KSTACK_BYTES);
            assert_eq!(planned.frame.registers.rax, 200 + to.pid);
            assert_eq!(planned.frame.registers.r12, (200 + to.pid) * 3);
            assert_eq!(planned.origin, FrameOrigin::Bootstrap);
        }
        assert_eq!(queue.timer_switches(), 16,
                   "voluntary syscall yields cannot forge timer switches");
        assert_eq!(table.running(), 0,
                   "policy-only planning cannot start actual user processes");
        assert_eq!(contexts.count(), 4);
    }


    #[test]
    fn every_context_handoff_refuses_supervisor_cr3_on_nonroot_user_lease_frames() {
        // Four valid independent user address spaces: the supervisor root
        // may not alias ANY page still leased to ANY resident user, even
        // when it is not a user's PML4 page-table root.
        let mut table = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let mut queue = Ring3RunQueue::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let mut handles = [RunHandle { pid: 0, generation: 0 }; 4];
        for i in 0..4 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            handles[i] = queue.admit(pid).unwrap();
            bank.prepare_bootstrap(
                &table, pid, roots[i],
                stack(0xffff_8000_0700_0000 + i as u64 * 0x10000),
                frame(0x401000 + i as u64 * 0x1000, pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(handles[0]));
        assert_eq!(queue.timer_tick(handles[0]), Ok(handles[1]));
        assert_eq!(bank.plan_queue_handoff(
            &table, &queue, handles[0], handles[1], 0x90000,
        ).unwrap().pid, handles[1].pid);
        let stored = handles.map(|handle| bank.snapshot(handle.pid));

        for leased in [0x11000, 0x26000, 0x33000, 0x45000] {
            assert!(table.owns_live_cr3(leased));
            assert_eq!(bank.plan_next(&table, handles[0].pid, leased),
                Err(ContextError::ActiveUserCr3));
            assert_eq!(bank.plan_selected(
                &table, handles[0].pid, handles[1].pid, leased,
            ), Err(ContextError::ActiveUserCr3));
            assert_eq!(bank.plan_queue_handoff(
                &table, &queue, handles[0], handles[1], leased,
            ), Err(ContextError::ActiveUserCr3));
            assert_eq!(handles.map(|handle| bank.snapshot(handle.pid)), stored);
            assert_eq!(queue.running(), Some(handles[1]));
            assert_eq!(queue.timer_switches(), 1);
        }

        // An authenticated source BLOCK transition has different policy
        // provenance from a timer switch; it must enforce the same CR3
        // lease exclusion before authorizing its READY destination.
        table.mark_running(handles[1].pid, roots[1]).unwrap();
        table.block_running(handles[1].pid, roots[1]).unwrap();
        assert_eq!(queue.block_current(handles[1]), Ok(Some(handles[2])));
        assert_eq!(table.running(), 0);
        for leased in [0x11000, 0x26000, 0x33000, 0x45000] {
            assert_eq!(bank.plan_blocked_handoff(
                &table, &queue, handles[1], handles[2], leased,
            ), Err(ContextError::ActiveUserCr3));
            assert_eq!(handles.map(|handle| bank.snapshot(handle.pid)), stored);
        }
        assert_eq!(bank.plan_blocked_handoff(
            &table, &queue, handles[1], handles[2], 0x90000,
        ).unwrap().pid, handles[2].pid);
        assert_eq!(queue.timer_switches(), 1,
            "BLOCK handoff must not invent a second timer IRQ");
        assert_eq!(table.occupied(), 4);
    }

    #[test]
    fn wrong_generation_target_or_blocked_source_never_gets_a_resume_plan() {
        let mut table = ProcessTable::<4, 7>::new();
        let mut contexts = UserContextBank::<4>::new();
        let mut queue = Ring3RunQueue::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let mut h = [RunHandle { pid: 0, generation: 0 }; 4];
        for i in 0..4 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(0xffff_8000_0400_0000 + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, pid),
            ).unwrap();
        }
        queue.start_next().unwrap();
        assert_eq!(queue.timer_tick(h[0]), Ok(h[1]));
        let good = contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000);
        assert_eq!(good.unwrap().pid, 2);
        let forged_from = RunHandle { generation: h[0].generation + 1, ..h[0] };
        let forged_to = RunHandle { generation: h[1].generation + 1, ..h[1] };
        for (from, to) in [(forged_from, h[1]), (h[0], forged_to),
                           (h[0], h[2]), (h[1], h[1])] {
            assert_eq!(
                contexts.plan_queue_handoff(&table, &queue, from, to, 0x90000),
                Err(ContextError::SchedulerMismatch)
            );
        }
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], roots[2]),
            Err(ContextError::ActiveUserCr3));
        table.mark_running(h[2].pid, roots[2]).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::WrongState));
        table.park_running(h[2].pid, roots[2]).unwrap();
        table.cancel_ready(h[2].pid, 0x90000).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::StaleProcess));
        assert_eq!(queue.running(), Some(h[1]));
        assert_eq!(queue.timer_switches(), 1);
    }

    #[test]
    fn absent_unrelated_context_and_blocked_source_fail_closed() {
        let mut table = ProcessTable::<4, 7>::new();
        let mut contexts = UserContextBank::<4>::new();
        let mut queue = Ring3RunQueue::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let mut h = [RunHandle { pid: 0, generation: 0 }; 4];
        for i in 0..4 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            if i != 3 {
                contexts.prepare_bootstrap(
                    &table, pid, roots[i],
                    stack(0xffff_8000_0500_0000 + (i as u64) * 0x10000),
                    frame(0x401000 + (i as u64) * 0x1000, pid),
                ).unwrap();
            }
        }
        queue.start_next().unwrap();
        assert_eq!(queue.timer_tick(h[0]), Ok(h[1]));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::NotPrepared),
            "a missing fourth READY context invalidates the full ledger");
        contexts.prepare_bootstrap(
            &table, h[3].pid, roots[3],
            stack(0xffff_8000_0503_0000),
            frame(0x404000, 4),
        ).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000)
            .unwrap().pid, h[1].pid);
        // A successful cancel invalidates an earlier timer decision.
        queue.cancel(h[3]).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::SchedulerMismatch));
        // A RUNNING table process hidden behind an EXITED queue tombstone
        // must still reject a FRESH selection, not just stale evidence.
        table.mark_running(h[3].pid, roots[3]).unwrap();
        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::WrongState));
        table.park_running(h[3].pid, roots[3]).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap().pid, h[2].pid);
        // h2 becomes BLOCKED and h0 becomes RUNNING. BLOCK is not
        // a timer/yield handoff, even when another PID is runnable.
        assert_eq!(queue.block_current(h[2]), Ok(Some(h[0])));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[2], h[0], 0x90000),
            Err(ContextError::SchedulerMismatch));
    }

    #[test]
    fn four_private_contexts_follow_explicit_non_pid_order_selection() {
        let mut t = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        let bottom = 0xffff_8000_0100_0000;
        for i in 0..4 {
            let pid = t.reserve(roots[i], frames(roots[i])).unwrap();
            assert_eq!(pid, (i + 1) as u64);
            bank.prepare_bootstrap(&t, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 100 + pid)).unwrap();
        }
        // Deliberately NOT the PID-order sequence used by plan_next.
        for (from, to) in [(1, 4), (4, 2), (2, 3), (3, 1)] {
            let selected = bank.plan_selected(&t, from, to, 0x90000).unwrap();
            assert_eq!(selected.pid, to);
            assert_eq!(selected.cr3_root, roots[(to - 1) as usize]);
            assert_eq!(selected.rsp0,
                bottom + ((to - 1) as u64) * 0x10000 + KSTACK_BYTES);
            assert_eq!(selected.frame.registers.rax, 100 + to);
            assert_eq!(selected.frame.registers.r12, (100 + to) * 3);
            assert_eq!(selected.origin, FrameOrigin::Bootstrap);
        }
        assert_eq!(bank.count(), 4);
        assert_eq!(t.occupied(), 4);
        assert_eq!(t.running(), 0);
    }

    #[test]
    fn selected_context_refuses_running_stale_and_unprepared_targets() {
        let mut t = ProcessTable::<4, 7>::new();
        let mut bank = UserContextBank::<4>::new();
        let roots = [0x10000, 0x20000, 0x30000, 0x40000];
        for i in 0..4 {
            let pid = t.reserve(roots[i], frames(roots[i])).unwrap();
            bank.prepare_bootstrap(&t, pid, roots[i],
                stack(0xffff_8000_0200_0000 + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, pid)).unwrap();
        }
        let first = bank.snapshot(1).unwrap();
        assert_eq!(bank.plan_selected(&t, 1, 1, 0x90000),
            Err(ContextError::InvalidPid));
        assert_eq!(bank.plan_selected(&t, 1, 0, 0x90000),
            Err(ContextError::InvalidPid));
        assert_eq!(bank.plan_selected(&t, 1, 99, 0x90000),
            Err(ContextError::NotPrepared));
        assert_eq!(bank.plan_selected(&t, 1, 2, roots[2]),
            Err(ContextError::ActiveUserCr3));
        assert_eq!(bank.plan_selected(&t, 99, 2, 0x90000),
            Err(ContextError::NotPrepared));
        t.mark_running(4, roots[3]).unwrap();
        assert_eq!(bank.plan_selected(&t, 1, 4, 0x90000),
            Err(ContextError::WrongState));
        t.park_running(4, roots[3]).unwrap();
        t.cancel_ready(3, 0x90000).unwrap();
        // A revoked unrelated PID invalidates the *whole* context bank.
        assert_eq!(bank.plan_selected(&t, 1, 2, 0x90000),
            Err(ContextError::StaleProcess));
        bank.retire(&t, 3).unwrap();
        assert_eq!(bank.plan_selected(&t, 1, 3, 0x90000),
            Err(ContextError::NotPrepared));
        assert_eq!(bank.plan_selected(&t, 1, 2, 0x90000).unwrap().pid, 2);
        assert_eq!(bank.snapshot(1), Some(first));
        assert_eq!(bank.count(), 3);
    }

    #[test]
    fn whole_frames_survive_interleaved_selection_and_pid_revocation() {
        let (mut t, mut bank) = two();
        let a = frame(0x401000, 11);
        let b = frame(0x402000, 22);
        bank.prepare_bootstrap(&t, 1, 0x1000, stack(0xffff_8000_0010_0000), a).unwrap();
        bank.prepare_bootstrap(&t, 2, 0x10000, stack(0xffff_8000_0011_0000), b).unwrap();
        for i in 0..128 {
            let from = if i % 2 == 0 { 1 } else { 2 };
            let planned = bank.plan_next(&t, from, 0x90000).unwrap();
            assert_eq!(planned.pid, if from == 1 { 2 } else { 1 });
            assert_eq!(planned.frame, if from == 1 { b } else { a });
            assert_eq!(planned.origin, FrameOrigin::Bootstrap);
        }
        assert_eq!(bank.retire(&t,1),Err(ContextError::NotRetired));
        t.cancel_ready(1,0x90000).unwrap();
        assert_eq!(bank.plan_next(&t,2,0x90000),Err(ContextError::StaleProcess));
        bank.retire(&t,1).unwrap();
        let pid3 = t.reserve(0x20000,frames(0x20000)).unwrap();
        assert_eq!(pid3,3);
        let c = frame(0x403000,33);
        bank.prepare_bootstrap(&t,3,0x20000,stack(0xffff_8000_0010_0000),c).unwrap();
        assert_eq!(bank.plan_next(&t,2,0x90000).unwrap().pid,3);
    }

    #[test]
    fn fails_closed_on_aliasing_kernel_stacks_invalid_frames_and_roots() {
        let (t, mut bank) = two();
        let bottom = 0xffff_8000_0010_0000;
        let clean = frame(0x401000,1);
        bank.prepare_bootstrap(&t,1,0x1000,stack(bottom),clean).unwrap();
        assert_eq!(bank.prepare_bootstrap(&t,2,0x10000,stack(bottom + 0x2000),clean),
            Err(ContextError::KernelStackOverlap));
        assert_eq!(bank.prepare_bootstrap(&t,2,0x1000,stack(bottom + 0x10000),clean),
            Err(ContextError::BadCr3));
        let mut bad = clean;
        bad.hardware.cs = 8;
        assert_eq!(bank.prepare_bootstrap(&t,2,0x10000,stack(bottom + 0x10000),bad),
            Err(ContextError::BadSelectors));
        bad = clean; bad.hardware.rflags = 0x202;
        assert_eq!(bank.prepare_bootstrap(&t,2,0x10000,stack(bottom + 0x10000),bad),
            Err(ContextError::BadFlags));
        bad = clean; bad.hardware.rip = u64::MAX;
        assert_eq!(bank.prepare_bootstrap(&t,2,0x10000,stack(bottom + 0x10000),bad),
            Err(ContextError::BadUserPointer));
        assert_eq!(bank.plan_next(&t,1,0x10000),Err(ContextError::ActiveUserCr3));
        assert_eq!(bank.count(),1);
    }

    #[test]
    fn hardware_capture_requires_running_pid_and_in_stack_iret_frame() {
        let (mut t,mut bank) = two();
        let x = frame(0x401080,73);
        let k = stack(0xffff_8000_0010_0000);
        assert_eq!(bank.capture_trap(&t,1,0x1000,k,k.top - 256,x),
            Err(ContextError::WrongState));
        t.mark_running(1,0x1000).unwrap();
        assert_eq!(bank.capture_trap(&t,1,0x10000,k,k.top - 256,x),
            Err(ContextError::BadCr3));
        assert_eq!(bank.capture_trap(&t,1,0x1000,k,k.bottom,x),
            Ok(()));
        assert_eq!(bank.snapshot(1).unwrap().frame.registers.r12,219);
        assert_eq!(bank.capture_trap(&t,1,0x1000,k,k.top - 16,x),
            Err(ContextError::FrameOutsideKernelStack));
        assert_eq!(bank.count(),1);
    }

    #[test]
    fn refresh_running_trap_keeps_pid_cr3_stack_and_updates_all_registers() {
        let (mut table,mut bank) = two();
        let a = stack(0xffff_8000_0110_0000);
        let b = stack(0xffff_8000_0111_0000);
        let boot = frame(0x401000, 11);
        let other = frame(0x402000, 22);
        bank.prepare_bootstrap(&table,1,0x1000,a,boot).unwrap();
        bank.prepare_bootstrap(&table,2,0x10000,b,other).unwrap();
        table.mark_running(1,0x1000).unwrap();

        let mut captured = frame(0x401080, 67);
        captured.hardware.rflags = 0x202;
        captured.registers.r15 = 0xabc0_0015;
        captured.registers.r14 = 0xabc0_0014;
        captured.registers.r13 = 0xabc0_0013;
        captured.registers.rdx = 0xabc0_0003;
        captured.registers.rbx = 0xabc0_0002;
        bank.refresh_authenticated_trap(
            &table,1,0x1000,a,a.top-FRAME_BYTES as u64,captured
        ).unwrap();
        let stored = bank.snapshot(1).unwrap();
        assert_eq!(stored.pid,1);
        assert_eq!(stored.cr3_root,0x1000);
        assert_eq!(stored.kernel_stack,a);
        assert_eq!(stored.origin,FrameOrigin::HardwareTrap);
        assert_eq!(stored.frame,captured);
        assert_eq!(bank.snapshot(2).unwrap().frame,other);
        assert_eq!(bank.count(),2);

        table.park_running(1,0x1000).unwrap();
        let plan = bank.plan_next(&table,2,0x90000).unwrap();
        assert_eq!(plan.pid,1);
        assert_eq!(plan.origin,FrameOrigin::HardwareTrap);
        assert_eq!(plan.rsp0,a.top);
        assert_eq!(plan.frame,captured);
        table.mark_running(1,0x1000).unwrap();
        captured.hardware.rip=0x4010a0;
        captured.registers.r15=0xffff_f00d;
        captured.registers.rax=0x45;
        bank.refresh_authenticated_trap(
            &table,1,0x1000,a,a.top-FRAME_BYTES as u64,captured
        ).unwrap();
        assert_eq!(bank.snapshot(1).unwrap().frame,captured);
        assert_eq!(bank.snapshot(2).unwrap().frame,other);
        assert_eq!(bank.count(),2);
    }

    #[test]
    fn forged_or_late_trap_refresh_is_transactional() {
        let (mut table,mut bank) = two();
        let a=stack(0xffff_8000_0120_0000);
        let b=stack(0xffff_8000_0121_0000);
        bank.prepare_bootstrap(&table,1,0x1000,a,frame(0x401000,1)).unwrap();
        bank.prepare_bootstrap(&table,2,0x10000,b,frame(0x402000,2)).unwrap();
        let mut captured=frame(0x401080,73);
        captured.hardware.rflags=0x202;
        let at=a.top-FRAME_BYTES as u64;
        let before=bank.snapshot(1).unwrap();
        let other=bank.snapshot(2).unwrap();

        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,captured),
            Err(ContextError::WrongState));
        table.mark_running(1,0x1000).unwrap();
        assert_eq!(bank.refresh_authenticated_trap(&table,0,0x1000,a,at,captured),
            Err(ContextError::InvalidPid));
        assert_eq!(bank.refresh_authenticated_trap(&table,99,0x1000,a,at,captured),
            Err(ContextError::NotResident));
        assert_eq!(bank.refresh_authenticated_trap(&table,2,0x10000,b,
            b.top-FRAME_BYTES as u64,captured),Err(ContextError::WrongState));
        for root in [0,0x10000,0x1001,1<<52] {
            assert_eq!(bank.refresh_authenticated_trap(&table,1,root,a,at,captured),
                Err(ContextError::BadCr3));
        }
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,b,
            b.top-FRAME_BYTES as u64,captured),Err(ContextError::BadKernelStack));
        for addr in [a.bottom,at-8,at+8,a.top] {
            assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,addr,captured),
                Err(ContextError::FrameOutsideKernelStack));
        }
        let mut bad=captured;
        bad.hardware.rflags=2;
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,bad),
            Err(ContextError::BadFlags));
        bad=captured;bad.hardware.rflags|=1<<12;
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,bad),
            Err(ContextError::BadFlags));
        bad=captured;bad.hardware.cs=8;
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,bad),
            Err(ContextError::BadSelectors));
        bad=captured;bad.hardware.rsp=u64::MAX;
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,bad),
            Err(ContextError::BadUserPointer));
        assert_eq!(bank.snapshot(1),Some(before),
            "no rejected capture may change any stored GPR or frame origin");
        assert_eq!(bank.snapshot(2),Some(other));

        table.block_running(1,0x1000).unwrap();
        assert_eq!(bank.refresh_authenticated_trap(&table,1,0x1000,a,at,captured),
            Err(ContextError::WrongState));
        assert_eq!(bank.snapshot(1),Some(before));
        assert_eq!(bank.count(),2);
    }

    #[test]
    fn blocked_then_woken_pid_resumes_the_saved_irq_frame_not_bootstrap() {
        let mut table=ProcessTable::<3,7>::new();
        let mut bank=UserContextBank::<3>::new();
        let mut queue=Ring3RunQueue::<3>::new();
        let roots=[0x10000,0x20000,0x30000];
        let bottom=0xffff_8000_0d00_0000;
        let mut h=[RunHandle{pid:0,generation:0};3];
        for i in 0..3 {
            let pid=table.reserve(roots[i],frames(roots[i])).unwrap();
            h[i]=queue.admit(pid).unwrap();
            bank.prepare_bootstrap(&table,pid,roots[i],
                stack(bottom+(i as u64)*0x10000),
                frame(0x401000+(i as u64)*0x1000,100+pid)).unwrap();
        }
        assert_eq!(queue.start_next(),Ok(h[0]));
        table.mark_running(h[0].pid,roots[0]).unwrap();
        let a=stack(bottom);
        let mut captured=frame(0x4010f0,765);
        captured.hardware.rflags=0x202;
        captured.registers.r15=0x150015;
        captured.registers.r12=0x120012;
        bank.refresh_authenticated_trap(
            &table,h[0].pid,roots[0],a,a.top-FRAME_BYTES as u64,captured
        ).unwrap();
        table.block_running(h[0].pid,roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]),Ok(Some(h[1])));
        assert_eq!(bank.plan_blocked_handoff(
            &table,&queue,h[0],h[1],0x90000).unwrap().pid,h[1].pid);
        assert_eq!(bank.snapshot(h[0].pid).unwrap().origin,FrameOrigin::HardwareTrap);
        assert_eq!(table.snapshot(h[0].pid).unwrap().frames,frames(roots[0]));

        table.wake_blocked(h[0].pid,0x90000).unwrap();
        queue.wake(h[0]).unwrap();
        assert_eq!(queue.timer_tick(h[1]),Ok(h[2]));
        assert_eq!(queue.timer_tick(h[2]),Ok(h[0]));
        let resumed=bank.plan_queue_handoff(
            &table,&queue,h[2],h[0],0x90000).unwrap();
        assert_eq!(resumed.origin,FrameOrigin::HardwareTrap);
        assert_eq!(resumed.frame,captured);
        assert_eq!(resumed.cr3_root,roots[0]);
        assert_eq!(resumed.rsp0,a.top);
        assert_eq!(bank.count(),3);
        assert_eq!(table.occupied(),3);
        assert_eq!(table.running(),0,"policy-only metadata, no real IRQ proof");
        assert_eq!(queue.timer_switches(),2);
    }

    #[test]
    fn event_bound_block_wake_resumes_the_authenticated_ring3_frame_only_after_signal() {
        let mut table = ProcessTable::<2, 7>::new();
        let mut bank = UserContextBank::<2>::new();
        let mut queue = Ring3RunQueue::<2>::new();
        let roots = [0x10000, 0x20000];
        let stacks = [stack(0xffff_8000_0f00_0000), stack(0xffff_8000_0f01_0000)];
        let mut handles = [RunHandle { pid: 0, generation: 0 }; 2];
        for i in 0..2 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            handles[i] = queue.admit(pid).unwrap();
            bank.prepare_bootstrap(&table, pid, roots[i], stacks[i],
                frame(0x401000 + (i as u64) * 0x1000, pid)).unwrap();
        }
        let source = handles[0];
        let peer = handles[1];
        assert_eq!(queue.start_next(), Ok(source));
        table.mark_running(source.pid, roots[0]).unwrap();

        let mut saved_irq = frame(0x401080, 0xabc);
        saved_irq.hardware.rflags = 0x202;
        saved_irq.registers.r12 = 0xabcd;
        saved_irq.registers.r15 = 0x1515;
        bank.refresh_authenticated_trap(&table, source.pid, roots[0],
            stacks[0], stacks[0].top - FRAME_BYTES as u64, saved_irq).unwrap();
        table.block_running(source.pid, roots[0]).unwrap();
        let (next, wait_ticket) = queue.block_current_for_event(source, 0x707).unwrap();
        assert_eq!(next, Some(peer));
        assert_eq!(bank.plan_blocked_handoff(&table, &queue,
            source, peer, 0x90000).unwrap().pid, peer.pid);

        let captured = bank.snapshot(source.pid).unwrap();
        assert_eq!(queue.wake(source), Err(RunError::WrongEvent));
        assert_eq!(queue.wake_for_event(wait_ticket, 0x708),
            Err(RunError::WrongEvent));
        assert_eq!(bank.snapshot(source.pid), Some(captured));
        assert_eq!(table.snapshot(source.pid).unwrap().state, ProcessState::Blocked);
        assert_eq!(queue.timer_switches(), 0);

        // A registry-only wake cannot authorize a resume while the
        // generation-safe event-bound scheduler still says BLOCKED.
        table.wake_blocked(source.pid, 0x90000).unwrap();
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, source, peer, 0x90000),
            Err(ContextError::WrongState));
        queue.wake_for_event(wait_ticket, 0x707).unwrap();
        assert_eq!(queue.timer_switches(), 0, "wake must not fabricate an IRQ");
        assert_eq!(queue.timer_tick(peer), Ok(source));
        let plan = bank.plan_queue_handoff(&table, &queue, peer, source, 0x90000)
            .unwrap();
        assert_eq!(plan.origin, FrameOrigin::HardwareTrap);
        assert_eq!(plan.frame, saved_irq);
        assert_eq!(plan.cr3_root, roots[0]);
        assert_eq!(plan.rsp0, stacks[0].top);
        assert_eq!(bank.snapshot(source.pid), Some(captured));
        assert_eq!(table.snapshot(source.pid).unwrap().frames, frames(roots[0]));
        assert_eq!(queue.timer_switches(), 1,
            "only the caller-authenticated later timer decision counts");
    }

    #[test]
    fn woken_ready_pid_cannot_forge_the_source_of_a_resume_plan() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut contexts = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let bottom = 0xffff_8000_0600_0000;
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 400 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(h[0]));
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::SchedulerMismatch),
            "BLOCK does not authorize a hardware timer/yield transition");
        queue.wake(h[0]).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::SchedulerMismatch),
            "READY after wake cannot masquerade as the interrupted PID");

        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[0], h[2], 0x90000),
            Err(ContextError::SchedulerMismatch),
            "an unrelated READY source cannot borrow another PID's IRQ");
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap().pid, h[2].pid);
        assert_eq!(queue.timer_tick(h[2]), Ok(h[0]));
        let resumed = contexts.plan_queue_handoff(
            &table, &queue, h[2], h[0], 0x90000,
        ).unwrap();
        assert_eq!(resumed.pid, h[0].pid);
        assert_eq!(resumed.cr3_root, roots[0]);
        assert_eq!(resumed.rsp0, bottom + KSTACK_BYTES);
        assert_eq!(resumed.frame.registers.rax, 400 + h[0].pid);
        assert_eq!(resumed.frame.registers.r12, (400 + h[0].pid) * 3);
        assert_eq!(resumed.origin, FrameOrigin::Bootstrap);
        assert_eq!(queue.timer_switches(), 2);
        assert_eq!(table.running(), 0, "this is metadata only, not an IRQ proof");
    }

    #[test]
    fn blocked_registry_pid_is_ineligible_until_wake_without_losing_ownership() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut contexts = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let bottom = 0xffff_8000_0700_0000;
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 500 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(h[0]));
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert_eq!(table.running(), 0);
        assert_eq!(table.occupied(), 3);
        assert_eq!(table.snapshot(h[0].pid).unwrap().frames, frames(roots[0]));
        assert_eq!(queue.last_policy_handoff(), None);
        assert_eq!(contexts.plan_next(&table, h[1].pid, 0x90000)
            .unwrap().pid, h[2].pid);
        assert_eq!(contexts.plan_next(&table, h[0].pid, 0x90000),
            Err(ContextError::WrongState),
            "a BLOCKED PID cannot masquerade as the running source");
        assert_eq!(contexts.plan_selected(&table, h[1].pid, h[0].pid, 0x90000),
            Err(ContextError::WrongState),
            "a BLOCKED process still owns its context but cannot resume");

        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap().pid, h[2].pid);
        table.wake_blocked(h[0].pid, 0x90000).unwrap();
        queue.wake(h[0]).unwrap();
        assert_eq!(queue.timer_tick(h[2]), Ok(h[0]));
        let resumed = contexts.plan_queue_handoff(
            &table, &queue, h[2], h[0], 0x90000,
        ).unwrap();
        assert_eq!(resumed.pid, h[0].pid);
        assert_eq!(resumed.cr3_root, roots[0]);
        assert_eq!(resumed.rsp0, bottom + KSTACK_BYTES);
        assert_eq!(resumed.frame.registers.rax, 500 + h[0].pid);
        assert_eq!(resumed.frame.registers.r12, (500 + h[0].pid) * 3);
        assert_eq!(resumed.origin, FrameOrigin::Bootstrap);
        assert_eq!(contexts.count(), 3, "block/wake never reaps a user context");
        assert_eq!(table.occupied(), 3, "block/wake never releases user PMM frames");
        assert_eq!(table.running(), 0, "policy-only: no hardware IRQ is claimed");
    }

    #[test]
    fn split_block_wake_between_queue_and_registry_fails_closed() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut contexts = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let bottom = 0xffff_8000_0800_0000;
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 600 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(h[0]));
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        let plan = contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap();
        assert_eq!(plan.pid, h[2].pid);

        // Registry wakes the PID, but the scheduler still says BLOCKED.
        table.wake_blocked(h[0].pid, 0x90000).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::WrongState));
        assert_eq!(queue.running(), Some(h[2]));
        assert_eq!(queue.timer_switches(), 1);
        queue.wake(h[0]).unwrap();
        // Both ledgers now agree, but the previous timer decision is stale.
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::SchedulerMismatch));

        // The other ordering must also fail: scheduler wakes first.
        assert_eq!(queue.timer_tick(h[2]), Ok(h[0]));
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        queue.wake(h[0]).unwrap();
        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::WrongState));
        assert_eq!(table.snapshot(h[0].pid).unwrap().frames, frames(roots[0]));
        table.wake_blocked(h[0].pid, 0x90000).unwrap();
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap().pid, h[2].pid);
        assert_eq!(contexts.count(), 3);
        assert_eq!(table.occupied(), 3);
        assert_eq!(table.running(), 0);
        assert_eq!(queue.timer_switches(), 3);
    }

    #[test]
    fn blocked_queue_member_needs_matching_saved_context_and_cr3() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut contexts = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(0xffff_8000_0900_0000 + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, pid),
            ).unwrap();
        }
        queue.start_next().unwrap();
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        let good = contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap();
        assert_eq!(good.pid, h[2].pid);

        let saved = contexts.entries[0];
        contexts.entries[0] = None;
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::NotPrepared));
        contexts.entries[0] = saved;
        contexts.entries[0].as_mut().unwrap().cr3_root = roots[1];
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::StaleProcess));
        contexts.entries[0] = saved;
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Ok(good));
        assert_eq!(queue.timer_switches(), 1);
        assert_eq!(table.occupied(), 3);
    }

    #[test]
    fn wake_after_timer_selection_requires_a_fresh_policy_handoff() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut contexts = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let bottom = 0xffff_8000_0a00_0000;
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            contexts.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 700 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(h[0]));
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));

        assert_eq!(queue.timer_tick(h[1]), Ok(h[2]));
        assert_eq!(queue.last_policy_handoff(), Some((h[1], h[2])));
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000)
            .unwrap().pid, h[2].pid);

        // Both ledgers match again after this wake. That alone must not
        // authorize replay of an OLD timer decision taken before the wake.
        table.wake_blocked(h[0].pid, 0x90000).unwrap();
        queue.wake(h[0]).unwrap();
        assert_eq!(queue.last_policy_handoff(), None);
        assert_eq!(contexts.plan_queue_handoff(&table, &queue, h[1], h[2], 0x90000),
            Err(ContextError::SchedulerMismatch));
        assert_eq!(queue.running(), Some(h[2]));
        assert_eq!(table.running(), 0);
        assert_eq!(table.occupied(), 3);

        assert_eq!(queue.timer_tick(h[2]), Ok(h[0]));
        let plan = contexts.plan_queue_handoff(&table, &queue, h[2], h[0], 0x90000)
            .unwrap();
        assert_eq!(plan.pid, h[0].pid);
        assert_eq!(plan.cr3_root, roots[0]);
        assert_eq!(plan.rsp0, bottom + KSTACK_BYTES);
        assert_eq!(plan.frame.registers.rax, 700 + h[0].pid);
        assert_eq!(plan.frame.registers.r12, (700 + h[0].pid) * 3);
        assert_eq!(plan.origin, FrameOrigin::Bootstrap);
        assert_eq!(queue.timer_switches(), 2,
            "wake cannot be counted as a hardware-origin switch");
        assert_eq!(contexts.count(), 3, "no context was released by wake");
    }

    #[test]
    fn blocked_handoff_plans_only_exact_source_target_and_keeps_owned_frames() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut bank = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let bottom = 0xffff_8000_0b00_0000;
        let mut h = [RunHandle { pid: 0, generation: 0 }; 3];
        for i in 0..3 {
            let pid = table.reserve(roots[i], frames(roots[i])).unwrap();
            h[i] = queue.admit(pid).unwrap();
            bank.prepare_bootstrap(
                &table, pid, roots[i],
                stack(bottom + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, 900 + pid),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(h[0]));
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert_eq!(queue.last_policy_handoff(), None);
        assert_eq!(queue.last_block_handoff(), Some((h[0], h[1])));

        let plan = bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000)
            .unwrap();
        assert_eq!(plan.pid, h[1].pid);
        assert_eq!(plan.cr3_root, roots[1]);
        assert_eq!(plan.rsp0, bottom + 0x10000 + KSTACK_BYTES);
        assert_eq!(plan.frame.registers.rax, 900 + h[1].pid);
        assert_eq!(plan.frame.registers.r12, (900 + h[1].pid) * 3);
        assert_eq!(plan.origin, FrameOrigin::Bootstrap);
        assert_eq!(table.snapshot(h[0].pid).unwrap().frames, frames(roots[0]));
        assert_eq!(table.occupied(), 3);
        assert_eq!(table.running(), 0);
        assert_eq!(queue.timer_switches(), 0);

        let stale = RunHandle { generation: h[0].generation + 1, ..h[0] };
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, stale, h[1], 0x90000),
            Err(ContextError::SchedulerMismatch));
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[2], 0x90000),
            Err(ContextError::SchedulerMismatch));
        // Any live userspace CR3 is unsafe as the purported supervisor CR3:
        // this includes the BLOCKED source, selected target and third READY PID.
        let snapshots_before = [
            bank.snapshot(h[0].pid), bank.snapshot(h[1].pid), bank.snapshot(h[2].pid),
        ];
        for user_cr3 in roots {
            assert_eq!(bank.plan_blocked_handoff(
                &table, &queue, h[0], h[1], user_cr3),
                Err(ContextError::ActiveUserCr3),
                "live user CR3 {user_cr3:#x} cannot authorize block handoff");
            assert_eq!([
                bank.snapshot(h[0].pid), bank.snapshot(h[1].pid), bank.snapshot(h[2].pid),
            ], snapshots_before, "rejected CR3 cannot mutate saved user frames");
            assert_eq!(queue.timer_switches(), 0);
            assert_eq!(table.running(), 0);
        }
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0),
            Err(ContextError::BadCr3));
        let saved = bank.entries[0];
        bank.entries[0] = None;
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::NotPrepared));
        bank.entries[0] = saved;
        bank.entries[0].as_mut().unwrap().cr3_root = roots[2];
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::StaleProcess));
        bank.entries[0] = saved;
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Ok(plan));

        table.wake_blocked(h[0].pid, 0x90000).unwrap();
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::WrongState),
            "a registry-only wake invalidates the block handoff");
        queue.wake(h[0]).unwrap();
        assert_eq!(queue.last_block_handoff(), None);
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::SchedulerMismatch));
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(table.snapshot(h[0].pid).unwrap().frames, frames(roots[0]));
    }

    #[test]
    fn blocked_handoff_rejects_unprepared_ready_and_exited_user_roots() {
        let mut table = ProcessTable::<3, 7>::new();
        let mut bank = UserContextBank::<3>::new();
        let mut queue = Ring3RunQueue::<3>::new();
        let roots = [0x10000, 0x20000, 0x30000];
        let pids = roots.map(|root| table.reserve(root, frames(root)).unwrap());
        let source = queue.admit(pids[0]).unwrap();
        let target = queue.admit(pids[1]).unwrap();

        for i in 0..2 {
            bank.prepare_bootstrap(
                &table, pids[i], roots[i],
                stack(0xffff_8000_0e00_0000 + (i as u64) * 0x10000),
                frame(0x401000 + (i as u64) * 0x1000, pids[i]),
            ).unwrap();
        }
        assert_eq!(queue.start_next(), Ok(source));
        table.mark_running(pids[0], roots[0]).unwrap();
        table.block_running(pids[0], roots[0]).unwrap();
        assert_eq!(queue.block_current(source), Ok(Some(target)));
        assert_eq!(bank.snapshot(pids[2]), None,
            "a resident process can own CR3 before it has a saved context");
        let saved = [bank.snapshot(pids[0]), bank.snapshot(pids[1])];
        let authorized = bank.plan_blocked_handoff(
            &table, &queue, source, target, 0x90000).unwrap();
        assert_eq!(authorized.pid, pids[1]);

        // A third READY user CR3 is live even without a bank/queue entry.
        assert_eq!(bank.plan_blocked_handoff(
            &table, &queue, source, target, roots[2]),
            Err(ContextError::ActiveUserCr3));

        // EXIT does not release the CR3 until verified reaping: refuse it too.
        table.mark_running(pids[2], roots[2]).unwrap();
        table.exit_zero(pids[2], roots[2]).unwrap();
        assert_eq!(table.snapshot(pids[2]).unwrap().state, ProcessState::Exited);
        assert!(table.owns_live_cr3(roots[2]));
        assert_eq!(bank.plan_blocked_handoff(
            &table, &queue, source, target, roots[2]),
            Err(ContextError::ActiveUserCr3));
        assert_eq!([bank.snapshot(pids[0]), bank.snapshot(pids[1])], saved);
        assert_eq!(table.snapshot(pids[2]).unwrap().frames, frames(roots[2]));
        assert_eq!(table.running(), 0);
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(bank.plan_blocked_handoff(
            &table, &queue, source, target, 0x90000), Ok(authorized));
    }

    #[test]
    fn blocked_handoff_is_not_replayable_after_a_timer_tick() {
        let mut table = ProcessTable::<2, 7>::new();
        let mut bank = UserContextBank::<2>::new();
        let mut queue = Ring3RunQueue::<2>::new();
        let roots = [0x10000, 0x20000];
        let h = roots.map(|root| {
            let pid = table.reserve(root, frames(root)).unwrap();
            let handle = queue.admit(pid).unwrap();
            bank.prepare_bootstrap(&table, pid, root,
                stack(0xffff_8000_0c00_0000 + (pid - 1) * 0x10000),
                frame(0x401000 + pid * 0x1000, pid)).unwrap();
            handle
        });
        queue.start_next().unwrap();
        table.mark_running(h[0].pid, roots[0]).unwrap();
        table.block_running(h[0].pid, roots[0]).unwrap();
        assert_eq!(queue.block_current(h[0]), Ok(Some(h[1])));
        assert!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000).is_ok());
        assert_eq!(queue.timer_tick(h[1]), Ok(h[1]));
        assert_eq!(queue.last_block_handoff(), None);
        assert_eq!(bank.plan_blocked_handoff(&table, &queue, h[0], h[1], 0x90000),
            Err(ContextError::SchedulerMismatch));
        assert_eq!(queue.timer_switches(), 0);
    }

    #[test]
    fn authenticated_irq_rejects_forbidden_rflags_without_mutation() {
        let (mut table, mut bank) = two();
        let owned_stack = stack(0xffff_8000_0010_0000);
        bank.prepare_bootstrap(&table, 1, 0x1000, owned_stack,
            frame(0x401000, 1)).unwrap();
        table.mark_running(1, 0x1000).unwrap();
        let trap_at = owned_stack.top - FRAME_BYTES as u64;
        let mut valid = frame(0x401000, 1);
        valid.hardware.rflags = 0x202;
        bank.refresh_authenticated_trap(
            &table, 1, 0x1000, owned_stack, trap_at, valid).unwrap();
        let before = bank.snapshot(1).unwrap();
        for bit in [8, 10, 12, 13, 14, 16, 17, 18, 19, 20, 21, 22, 63] {
            let mut forged = valid;
            forged.hardware.rflags |= 1u64 << bit;
            assert_eq!(bank.refresh_authenticated_trap(
                &table, 1, 0x1000, owned_stack, trap_at, forged),
                Err(ContextError::BadFlags), "forbidden RFLAGS bit {bit}");
            assert_eq!(bank.snapshot(1), Some(before));
        }
        let mut missing_if = valid;
        missing_if.hardware.rflags &= !(1 << 9);
        assert_eq!(bank.refresh_authenticated_trap(
            &table, 1, 0x1000, owned_stack, trap_at, missing_if),
            Err(ContextError::BadFlags));
        assert_eq!(bank.snapshot(1), Some(before));
    }

    #[test]
    fn authenticated_irq_rflags_exhaustive_bit_policy_is_transactional() {
        let (mut table, mut bank) = two();
        let owned_stack = stack(0xffff_8000_0010_0000);
        bank.prepare_bootstrap(&table, 1, 0x1000, owned_stack,
            frame(0x401000, 1)).unwrap();
        table.mark_running(1, 0x1000).unwrap();
        let trap_at = owned_stack.top - FRAME_BYTES as u64;
        let mut valid = frame(0x401000, 1);
        valid.hardware.rflags = 0x202;
        bank.refresh_authenticated_trap(
            &table, 1, 0x1000, owned_stack, trap_at, valid).unwrap();
        let baseline = bank.snapshot(1).unwrap();
        const OPTIONAL: [u32; 6] = [0, 2, 4, 6, 7, 11];
        for bit in OPTIONAL {
            let mut candidate = valid;
            candidate.hardware.rflags |= 1u64 << bit;
            bank.refresh_authenticated_trap(
                &table, 1, 0x1000, owned_stack, trap_at, candidate).unwrap();
        }
        // Arithmetic status flags may coexist after ordinary user instructions.
        let mut all_arithmetic = valid;
        for bit in OPTIONAL {
            all_arithmetic.hardware.rflags |= 1u64 << bit;
        }
        bank.refresh_authenticated_trap(
            &table, 1, 0x1000, owned_stack, trap_at, all_arithmetic).unwrap();
        assert_eq!(bank.snapshot(1).unwrap().frame.hardware.rflags,
            all_arithmetic.hardware.rflags);
        bank.refresh_authenticated_trap(
            &table, 1, 0x1000, owned_stack, trap_at, valid).unwrap();
        assert_eq!(bank.snapshot(1), Some(baseline));
        for bit in 0..64u32 {
            if bit == 1 || bit == 9 || OPTIONAL.contains(&bit) { continue; }
            let mut forged = valid;
            forged.hardware.rflags |= 1u64 << bit;
            forged.registers.rax = 0xdead_beef;
            assert_eq!(bank.refresh_authenticated_trap(
                &table, 1, 0x1000, owned_stack, trap_at, forged),
                Err(ContextError::BadFlags), "RFLAGS bit {bit}");
            assert_eq!(bank.snapshot(1), Some(baseline));
        }
        for bit in [1u32, 9] {
            let mut forged = valid;
            forged.hardware.rflags &= !(1u64 << bit);
            assert_eq!(bank.refresh_authenticated_trap(
                &table, 1, 0x1000, owned_stack, trap_at, forged),
                Err(ContextError::BadFlags), "required RFLAGS bit {bit}");
            assert_eq!(bank.snapshot(1), Some(baseline));
        }
    }

    #[test]
    fn empty_banks_and_unavailable_next_fail_closed() {
        let (t,mut bank) = two();
        assert_eq!(bank.plan_next(&t,1,0x90000),Err(ContextError::NotPrepared));
        bank.prepare_bootstrap(&t,1,0x1000,stack(0xffff_8000_0010_0000),
            frame(0x401000,1)).unwrap();
        assert_eq!(bank.plan_next(&t,1,0x90000),Err(ContextError::OnlyOnePrepared));
        assert_eq!(bank.prepare_bootstrap(&t,1,0x1000,stack(0xffff_8000_0012_0000),
            frame(0x401000,1)),Err(ContextError::AlreadyPrepared));
        assert_eq!(bank.count(),1);
    }

    #[test]
    fn saved_binding_requires_previously_captured_if_enabled_trap_and_exact_registry_state() {
        let mut table = ProcessTable::<1, 7>::new();
        let pid = table.reserve(0x1000, frames(0x1000)).unwrap();
        let mut bank = UserContextBank::<1>::new();
        let mut queue = Ring3RunQueue::<1>::new();
        let handle = queue.admit(pid).unwrap();
        let kstack = stack(0xffff_8000_0d50_0000);
        bank.prepare_bootstrap(&table, pid, 0x1000, kstack, frame(0x401000, pid)).unwrap();
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle),
                   Err(ContextError::NotHardwareTrap));
        assert_eq!(queue.start_next(), Ok(handle));
        table.mark_running(pid, 0x1000).unwrap();
        let mut trap = frame(0x401200, 0x7711);
        trap.hardware.rflags = 0x202;
        trap.registers.r15 = 0x44;
        bank.refresh_authenticated_trap(
            &table, pid, 0x1000, kstack, kstack.top - FRAME_BYTES as u64, trap
        ).unwrap();
        table.block_running(pid, 0x1000).unwrap();
        assert_eq!(queue.block_current(handle), Ok(None));
        let saved_before = bank.snapshot(pid);
        let queue_before = queue;
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle), Ok(()));
        let stale = RunHandle { pid, generation: handle.generation + 1 };
        assert_eq!(bank.verify_saved_binding(&table, &queue, stale),
                   Err(ContextError::SchedulerMismatch));
        assert_eq!(bank.snapshot(pid), saved_before);
        assert_eq!(queue, queue_before);
        table.wake_blocked(pid, 0x9000).unwrap();
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle),
                   Err(ContextError::WrongState));
        queue.wake(handle).unwrap();
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle), Ok(()));
        assert_eq!(bank.snapshot(pid).unwrap().frame, trap);
    }

    #[test]
    fn saved_binding_rejects_if_masked_hardware_trap_and_missing_record() {
        let mut table = ProcessTable::<1, 7>::new();
        let pid = table.reserve(0x1000, frames(0x1000)).unwrap();
        let mut bank = UserContextBank::<1>::new();
        let mut queue = Ring3RunQueue::<1>::new();
        let handle = queue.admit(pid).unwrap();
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle),
                   Err(ContextError::NotPrepared));
        assert_eq!(queue.start_next(), Ok(handle));
        table.mark_running(pid, 0x1000).unwrap();
        let kstack = stack(0xffff_8000_0d60_0000);
        let mut masked = frame(0x401320, 0x55);
        masked.hardware.rflags = 0x2;
        // Older capture_trap admits a copied CPL3 trap with IF masked.
        // Such a record may exist but is NOT an IF-enabled scheduler resume.
        bank.capture_trap(
            &table, pid, 0x1000, kstack, kstack.top - FRAME_BYTES as u64, masked
        ).unwrap();
        table.block_running(pid, 0x1000).unwrap();
        assert_eq!(queue.block_current(handle), Ok(None));
        let saved_before = bank.snapshot(pid);
        assert_eq!(bank.verify_saved_binding(&table, &queue, handle),
                   Err(ContextError::BadFlags));
        assert_eq!(bank.snapshot(pid), saved_before);
        assert_eq!(queue.running(), None);
    }
}
