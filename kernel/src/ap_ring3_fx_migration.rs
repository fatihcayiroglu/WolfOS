//! Legacy architectural x87/SSE state for the two-AP timer fixture.
//! This is a bounded FXSAVE64 contract, not AVX/XSAVE or arbitrary tasks.
//! The assembly entry saves into a zeroed, aligned local RSP0 scratch
//! before calling Rust. Destination replaces the scratch before FXRSTOR64.
use super::*;
#[cfg(all(feature = "ap-ring3-fx-migration-smoke", not(feature = "ap-ring3-repeated-scheduler-smoke")))]
use core::sync::atomic::AtomicU64;

pub(super) const BYTES: usize = 512;
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub(super) struct Image(pub(super) [u8; BYTES]);
const _: () = assert!(core::mem::size_of::<Image>() == BYTES && core::mem::align_of::<Image>() == 16);
struct Bank(UnsafeCell<[Image; GUESTS]>);
// SAFETY: source writes once before DETACHED publishes, destination
// reads and scrubs exactly once after acquiring its peer; BSP reads
// only after DONE. AP baseline slots have a single AP owner forever.
unsafe impl Sync for Bank {}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static SAVED_FX: Bank = Bank(UnsafeCell::new([Image([0; BYTES]); GUESTS]));
static KERNEL_FX: Bank = Bank(UnsafeCell::new([Image([0; BYTES]); GUESTS]));
static PREPARED_FX: AtomicUsize = AtomicUsize::new(0);
static ARM_VALID: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static CAPTURED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static RESTORED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static TERMINAL: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static SCRUBBED: AtomicUsize = AtomicUsize::new(0);
static BASELINE: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static CAPTURE_SIG: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static FINAL_SIG: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];

pub(crate) fn prepare_fx_cpu(cpu: usize) -> bool {
    if !local_ok() || cpu >= GUESTS { return false; }
    let cpuid = __cpuid(1);
    let required = (1 << 0) | (1 << 24) | (1 << 25) | (1 << 26);
    if cpuid.edx & required != required || PREPARED_FX.load(Ordering::Acquire) & (1 << cpu) != 0 {
        return false;
    }
    let cr0: u64;
    let cr4: u64;
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags));
    }
    // Do not silently disable an existing XSAVE/AVX configuration or
    // claim it is copied by a legacy FXSAVE image.
    if cr4 & (1 << 18) != 0 { return false; }
    unsafe {
        asm!("mov cr0, {}", in(reg) ((cr0 | (1 << 1) | (1 << 5)) & !((1 << 2) | (1 << 3))), options(nostack));
        asm!("mov cr4, {}", in(reg) (cr4 | (1 << 9) | (1 << 10)), options(nostack));
        // Save the genuine AP baseline before the first user FNINIT.
        let image = core::ptr::addr_of_mut!((*KERNEL_FX.0.get())[cpu]);
        asm!("fxsave64 [{}]", in(reg) image, options(nostack));
    }
    PREPARED_FX.fetch_or(1 << cpu, Ordering::AcqRel) & (1 << cpu) == 0
}
impl Image {
    fn u16(&self, at: usize) -> u16 { u16::from_le_bytes(self.0[at..at+2].try_into().unwrap()) }
    fn u32(&self, at: usize) -> u32 { u32::from_le_bytes(self.0[at..at+4].try_into().unwrap()) }
    fn u64(&self, at: usize) -> u64 { u64::from_le_bytes(self.0[at..at+8].try_into().unwrap()) }
    pub(super) fn expected(&self, slot: usize) -> bool {
        let t = tag(slot);
        if self.u16(0) != fcw(slot) || self.u16(2) != 0 || self.0[4] != 0xff
            || self.u32(24) != mxcsr(slot) || self.u32(28) == 0
            || self.u32(24) & !self.u32(28) != 0
        { return false; }
        // Eight pushes from TOP=0 leave TOP=0, with last value at ST0.
        for i in 0..8 {
            let at = 32 + 16*i;
            if self.u64(at) != 0x8000_0000_0000_0000 + t + (8-i) as u64
                || self.u16(at+8) != 0x3fff { return false; }
        }
        for i in 0..16 {
            let at = 160 + 16*i;
            if self.u64(at) != 0x1122_3344_0000_0000 + t + (i+1) as u64
                || self.u64(at+8) != 0x99aa_bbcc_0000_0000 + t + (i+1) as u64
            { return false; }
        }
        true
    }
    // Digest meaningful checked legacy fields only: padding, reserved
    // bytes, x87 FIP/FDP/FOP and mask are not portable acceptance data.
    pub(super) fn signature(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut add = |b: &[u8]| for &v in b { h = (h ^ u64::from(v)).wrapping_mul(0x100_0000_01b3); };
        add(&self.0[..5]);
        add(&self.0[24..28]);
        for i in 0..8 { add(&self.0[32+16*i..42+16*i]); }
        add(&self.0[160..416]);
        h
    }
}
fn fcw(slot: usize) -> u16 { if slot == 0 { 0x037f } else { 0x077f } }
fn mxcsr(slot: usize) -> u32 { if slot == 0 { 0x1f80 } else { 0x3f80 } }
pub(super) fn valid_pointer(raw: *mut KernelTrapFrame, scratch: *mut Image) -> bool {
    (scratch as usize) & 15 == 0 && (scratch as usize).checked_add(BYTES) == Some(raw as usize)
}
pub(super) fn arm_ok(slot: usize, scratch: &Image) -> bool {
    PREPARED_FX.load(Ordering::Acquire) & (1 << slot) != 0 && scratch.expected(slot)
        && ARM_VALID.fetch_or(1 << slot, Ordering::AcqRel) & (1 << slot) == 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn capture(slot: usize, scratch: &Image) -> bool {
    let bit = 1 << slot;
    if ARM_VALID.load(Ordering::Acquire) & bit == 0 || CAPTURED.load(Ordering::Acquire) & bit != 0
        || !scratch.expected(slot) { return false; }
    unsafe { core::ptr::copy_nonoverlapping(scratch, core::ptr::addr_of_mut!((*SAVED_FX.0.get())[slot]), 1); }
    CAPTURE_SIG[slot].store(scratch.signature(), Ordering::Relaxed);
    CAPTURED.fetch_or(bit, Ordering::AcqRel) & bit == 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn restore(slot: usize, scratch: &mut Image) -> bool {
    let bit = 1 << slot;
    if CAPTURED.load(Ordering::Acquire) != BOTH || RESTORED.load(Ordering::Acquire) & bit != 0 { return false; }
    // Source has departed and destination has exclusive one-use claim.
    let source = unsafe { core::ptr::addr_of_mut!((*SAVED_FX.0.get())[slot]) };
    let image = unsafe { &*source };
    if !image.expected(slot) || image.signature() != CAPTURE_SIG[slot].load(Ordering::Acquire) { return false; }
    unsafe { core::ptr::copy_nonoverlapping(source, scratch, 1); }
    // Erase the transfer slot while exclusively owned by destination.
    unsafe {
        for i in 0..BYTES { source.cast::<u8>().add(i).write_volatile(0); }
        if (0..BYTES).any(|i| source.cast::<u8>().add(i).read_volatile() != 0) { return false; }
    }
    SCRUBBED.fetch_or(bit, Ordering::AcqRel) & bit == 0
        && RESTORED.fetch_or(bit, Ordering::AcqRel) & bit == 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn terminal(slot: usize, scratch: &Image) -> bool {
    let bit = 1 << slot;
    if RESTORED.load(Ordering::Acquire) & bit == 0 || !scratch.expected(slot)
        || scratch.signature() != CAPTURE_SIG[slot].load(Ordering::Acquire) { return false; }
    FINAL_SIG[slot].store(scratch.signature(), Ordering::Relaxed);
    TERMINAL.fetch_or(bit, Ordering::AcqRel) & bit == 0
}
pub(super) fn restore_kernel(cpu: usize, scratch: &mut Image) -> bool {
    if PREPARED_FX.load(Ordering::Acquire) & (1 << cpu) == 0 { return false; }
    // Terminal IRQ never returns. Restore this AP's pre-guest FX state
    // and clear the actual interrupt scratch. No further SIMD work.
    for b in &mut scratch.0 { unsafe { core::ptr::write_volatile(b, 0); } }
    if scratch.0.iter().any(|&v| v != 0) { return false; }
    unsafe {
        let image = core::ptr::addr_of!((*KERNEL_FX.0.get())[cpu]);
        asm!("fxrstor64 [{}]", in(reg) image, options(nostack));
        asm!("fxsave64 [{}]", in(reg) &mut *scratch, options(nostack));
        let initial = &*image;
        let top = usize::from((initial.u16(2) >> 11) & 7);
        if scratch.0[..5] != initial.0[..5] || scratch.u32(24) != initial.u32(24)
            || scratch.0[160..416] != initial.0[160..416]
            || (0..8).any(|i| initial.0[4] & (1 << ((top+i)&7)) != 0
                && scratch.0[32+16*i..42+16*i] != initial.0[32+16*i..42+16*i])
        { return false; }
        for b in &mut scratch.0 { core::ptr::write_volatile(b, 0); }
    }
    if scratch.0.iter().any(|&v| v != 0) { return false; }
    BASELINE.fetch_or(1 << cpu, Ordering::AcqRel) & (1 << cpu) == 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn gap_ok() -> bool {
    [PREPARED_FX.load(Ordering::Acquire), ARM_VALID.load(Ordering::Acquire),
        CAPTURED.load(Ordering::Acquire)] == [BOTH; 3]
        && RESTORED.load(Ordering::Acquire) == 0 && TERMINAL.load(Ordering::Acquire) == 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-fx-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn verify_log() -> bool {
    if [PREPARED_FX.load(Ordering::Acquire), ARM_VALID.load(Ordering::Acquire), CAPTURED.load(Ordering::Acquire),
        RESTORED.load(Ordering::Acquire), TERMINAL.load(Ordering::Acquire), SCRUBBED.load(Ordering::Acquire),
        BASELINE.load(Ordering::Acquire)] != [BOTH; 7] { return false; }
    let c = [CAPTURE_SIG[0].load(Ordering::Acquire), CAPTURE_SIG[1].load(Ordering::Acquire)];
    let f = [FINAL_SIG[0].load(Ordering::Acquire), FINAL_SIG[1].load(Ordering::Acquire)];
    if c != f || c[0] == 0 || c[1] == 0 || c[0] == c[1] { return false; }
    for s in 0..GUESTS {
        serial::write_fmt(format_args!(
            "WOLFOS_AP_RING3_FX_MIGRATE_STATE slot={} xmm=16 x87=8 fcw={:#x} fsw=0x0 ftw=0xff mxcsr={:#x} captured={:#x} terminal={:#x} restored=1 scrubbed=1 baseline=1\n",
            s,fcw(s),mxcsr(s),c[s],f[s]));
    }
    true
}
