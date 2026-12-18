//! ADR-0199 smoke: a supervisor write through the read-only HHDM alias of
//! a kernel stack page (ADR-0198) takes a page fault, and the frame keeps
//! its contents.
//!
//! The page is the lowest page of AP slot 0's kernel stack: no AP has
//! started when this runs, so nothing else uses it. A canary is written
//! through the stack's own (kernel-image) address and read back through
//! the alias, so the alias is shown to map the same frame. Then one write
//! of a different value goes through the alias. The #PF handler passes
//! only for one fault at exactly the alias address with the present,
//! write and supervisor error bits, and only if the frame still holds the
//! canary. Ends the QEMU run either way.

use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::registers::control::Cr3;
use x86_64::structures::idt::PageFaultErrorCode;
use x86_64::structures::paging::{OffsetPageTable, PageTable, Translate};
use x86_64::VirtAddr;

use crate::serial;

const CANARY: u64 = 0x5746_484c_4141_5331;

static ALIAS: AtomicU64 = AtomicU64::new(0);
static KERNEL: AtomicU64 = AtomicU64::new(0);
static FAULTS: AtomicU64 = AtomicU64::new(0);

fn fail(reason: &str) -> ! {
    serial::write_fmt(format_args!("WOLFOS_HHDM_ALIAS_FAULT_FAIL reason={}\n", reason));
    crate::halt_forever()
}

/// Never returns: it ends the run, from here or from the #PF handler.
/// Typed `()` only so the boot path after the call is not flagged as
/// unreachable in this build.
///
/// # Safety
/// BSP only, IF=0, after `hhdm_stack_alias::protect` and before any AP
/// is started.
pub unsafe fn run(hhdm: u64, protected: bool) {
    serial::write_line("WOLFOS_HHDM_ALIAS_FAULT_TEST_BEGIN slot=ap0 page=lowest");
    if !protected {
        fail("aliases_not_protected");
    }
    let Some((bottom, _)) = crate::ap_stack::stack_range(0) else { fail("no_slot") };
    let (root, _) = Cr3::read();
    let Ok(root_virtual) = VirtAddr::try_new(hhdm + root.start_address().as_u64()) else { fail("root") };
    // SAFETY: the HHDM maps the active PML4; this mapper only translates.
    let mapper = unsafe { OffsetPageTable::new(&mut *root_virtual.as_mut_ptr::<PageTable>(), VirtAddr::new(hhdm)) };
    let Some(frame) = mapper.translate_addr(VirtAddr::new(bottom as u64)) else { fail("stack_not_mapped") };
    let kernel = bottom as u64;
    let alias = hhdm + frame.as_u64();
    // SAFETY: the page belongs to AP slot 0's stack, which no CPU uses yet.
    unsafe { core::ptr::write_volatile(kernel as *mut u64, CANARY) };
    // SAFETY: the alias is mapped present (ADR-0198 read it back); a read is allowed.
    if unsafe { core::ptr::read_volatile(alias as *const u64) } != CANARY {
        fail("alias_is_not_the_stack_frame");
    }
    KERNEL.store(kernel, Ordering::SeqCst);
    ALIAS.store(alias, Ordering::SeqCst);
    // SAFETY: QEMU-only negative test. The write is expected to fault; if
    // it does not, it lands in an unused stack page and the test fails.
    unsafe {
        core::arch::asm!(
            "mov qword ptr [{alias}], {value}",
            alias = in(reg) alias,
            value = in(reg) !CANARY,
            options(nostack, preserves_flags),
        );
    }
    fail("no_fault")
}

/// Called from the #PF handler. Returns only when this fault is not the
/// smoke's; otherwise reports and ends the run.
pub fn on_page_fault(address: u64, code: PageFaultErrorCode) {
    let alias = ALIAS.load(Ordering::SeqCst);
    if alias == 0 || address != alias {
        return;
    }
    if FAULTS.fetch_add(1, Ordering::SeqCst) != 0 {
        fail("repeated_fault");
    }
    let wanted = PageFaultErrorCode::PROTECTION_VIOLATION | PageFaultErrorCode::CAUSED_BY_WRITE;
    if code != wanted {
        fail("error_code");
    }
    let kernel = KERNEL.load(Ordering::SeqCst);
    // SAFETY: the same unused stack page, read through its own address.
    if unsafe { core::ptr::read_volatile(kernel as *const u64) } != CANARY {
        fail("frame_changed");
    }
    serial::write_line(
        "WOLFOS_HHDM_ALIAS_FAULT_OK vector=14 present=1 write=1 supervisor=1 cr2=alias frame_unchanged=1",
    );
    serial::qemu_exit_success()
}
