//! Process-context identifiers for desktop programs (ADR-0368).
//!
//! Without PCID every CR3 load drops every non-global translation, so a
//! program refills its TLB at the start of every slice. With PCID each
//! live program has its own identifier (1 to 4095; 0 is the kernel's boot
//! root) and the TLB keeps its translations, tagged with it, between its
//! slices. A program's next slice on a CPU loads CR3 with the no-flush
//! bit only while the translations that CPU may hold for it are still
//! right: `fresh_on` has a bit per CPU, and it is cleared whenever the
//! program's page tables change (every memory call), whenever the
//! kernel's own live mappings may have changed (`paging::live_maps`), and
//! for a program that just took an identifier another program had. A
//! slice on a CPU whose bit is clear loads CR3 without the no-flush bit,
//! which drops that identifier's translations there first.
//!
//! The boot root keeps identifier 0 and is always loaded without the
//! no-flush bit, as before. Ending a program still runs its TLB rounds
//! (ADR-0361): each CPU that ran it drops the translations of every
//! identifier before acknowledging, with INVPCID (all contexts, globals
//! kept) where the CPU has it, else by toggling CR4.PGE.
//!
//! Support comes from CPUID alone: PCID is leaf 1 ECX bit 17, INVPCID leaf
//! 7 EBX bit 10; CR4.PCIDE is bit 17; CR3's identifier is bits 11:0 and
//! its no-flush bit is 63 (Linux v6.12 `cpufeatures.h`,
//! `processor-flags.h` and `invpcid.h` in the project references).
//! Without PCID nothing changes.

/// The highest identifier.
pub const MAX_PCID: u16 = 4095;
pub const NOFLUSH: u64 = 1 << 63;
const ECX_PCID: u32 = 1 << 17;
const EBX_INVPCID: u32 = 1 << 10;

/// What the CPU reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub pcid: bool,
    pub invpcid: bool,
}

impl Support {
    pub fn from_cpuid(max_basic: u32, leaf1_ecx: u32, leaf7_ebx: u32) -> Support {
        let pcid = max_basic >= 1 && leaf1_ecx & ECX_PCID != 0;
        Support { pcid, invpcid: pcid && max_basic >= 7 && leaf7_ebx & EBX_INVPCID != 0 }
    }
}

/// Identifiers handed to live programs; each is free again only once its
/// program has ended.
pub struct Pool {
    used: [u64; 64],
    next: u16,
}

impl Pool {
    pub const fn new() -> Pool {
        // Identifier 0 is the boot root's, never handed out.
        let mut used = [0u64; 64];
        used[0] = 1;
        Pool { used, next: 1 }
    }

    /// A free identifier, the one after the last handed out first; none
    /// when every one is in use.
    pub fn take(&mut self) -> Option<u16> {
        for step in 0..MAX_PCID {
            let id = (self.next - 1 + step) % MAX_PCID + 1;
            let (word, bit) = (usize::from(id / 64), id % 64);
            if self.used[word] >> bit & 1 == 0 {
                self.used[word] |= 1 << bit;
                self.next = id % MAX_PCID + 1;
                return Some(id);
            }
        }
        None
    }

    pub fn give_back(&mut self, id: u16) {
        if (1..=MAX_PCID).contains(&id) {
            self.used[usize::from(id / 64)] &= !(1 << (id % 64));
        }
    }
}

/// One program's identifier and where its translations may be kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tlb {
    /// 0: none, every slice drops its translations as without PCID.
    pub pcid: u16,
    /// CPUs whose TLB holds only right translations for it.
    pub fresh_on: u64,
    /// The kernel mapping generation `fresh_on` holds for.
    pub generation: u64,
}

impl Tlb {
    /// A program that takes `pcid` (0 if none was free): no CPU has
    /// right translations for it yet.
    pub fn new(pcid: u16) -> Tlb {
        Tlb { pcid, fresh_on: 0, generation: 0 }
    }

    /// Its page tables changed: every CPU drops its translations first.
    pub fn changed(&mut self) {
        self.fresh_on = 0;
    }

    /// The CR3 value for its next slice on `cpu` with root `root`, and
    /// whether that slice keeps translations (no-flush), given the
    /// kernel's mapping `generation` now. With PCID off, the root alone.
    pub fn enter(&mut self, root: u64, cpu: usize, enabled: bool, generation: u64) -> (u64, bool) {
        if !enabled || self.pcid == 0 || cpu >= 64 {
            return (root, false);
        }
        if self.generation != generation {
            self.generation = generation;
            self.fresh_on = 0;
        }
        let tagged = root | u64::from(self.pcid);
        if self.fresh_on >> cpu & 1 != 0 {
            (tagged | NOFLUSH, true)
        } else {
            self.fresh_on |= 1 << cpu;
            (tagged, false)
        }
    }
}

#[cfg(not(test))]
mod cpu {
    use super::*;
    use core::arch::asm;
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    use core::sync::atomic::{AtomicBool, Ordering};
    use x86_64::registers::control::{Cr3, Cr4, Cr4Flags};

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static INVPCID: AtomicBool = AtomicBool::new(false);
    static DECIDED: AtomicBool = AtomicBool::new(false);

    fn support() -> Support {
        let max_basic = __cpuid(0).eax;
        let ecx = if max_basic >= 1 { __cpuid(1).ecx } else { 0 };
        let ebx = if max_basic >= 7 { __cpuid_count(7, 0).ebx } else { 0 };
        Support::from_cpuid(max_basic, ecx, ebx)
    }

    pub fn enabled() -> bool {
        ENABLED.load(Ordering::Acquire)
    }

    pub fn invpcid() -> bool {
        INVPCID.load(Ordering::Relaxed)
    }

    /// BSP, once, before any AP takes programs: turn PCID on if the CPU
    /// has it and CR3 holds identifier 0 now (CR4.PCIDE may be set only
    /// then).
    pub fn setup_bsp() -> Support {
        let found = support();
        let (_, flags) = Cr3::read_raw();
        let on = found.pcid && flags == 0 && !Cr4::read().contains(Cr4Flags::PCID);
        if on {
            // SAFETY: the CPU reports PCID and CR3's identifier is 0.
            unsafe { Cr4::update(|f| f.insert(Cr4Flags::PCID)) };
        }
        INVPCID.store(on && found.invpcid, Ordering::Relaxed);
        ENABLED.store(on, Ordering::Release);
        DECIDED.store(true, Ordering::Release);
        found
    }

    /// An AP: follow the BSP. False if it cannot, and so must not run
    /// programs.
    pub fn setup_ap() -> bool {
        if !DECIDED.load(Ordering::Acquire) {
            return false;
        }
        if !enabled() {
            return true;
        }
        let found = support();
        let (_, flags) = Cr3::read_raw();
        if !found.pcid || found.invpcid != invpcid() || flags != 0 {
            return false;
        }
        // SAFETY: as on the BSP.
        unsafe { Cr4::update(|f| f.insert(Cr4Flags::PCID)) };
        true
    }

    /// Drop every non-global translation of every identifier on this
    /// CPU, for a TLB round's acknowledgement. Without PCID, a CR3 reload.
    pub fn flush_all() {
        if !enabled() {
            let (root, flags) = Cr3::read();
            // SAFETY: reloading the current root changes no mapping.
            unsafe { Cr3::write(root, flags) };
            return;
        }
        if invpcid() {
            let descriptor = [0u64; 2];
            // SAFETY: type 3 (all contexts, globals kept) needs no
            // identifier or address; the CPU reports INVPCID.
            unsafe { asm!("invpcid {}, [{}]", in(reg) 3u64, in(reg) descriptor.as_ptr(), options(nostack, preserves_flags)) };
        } else {
            // SAFETY: a change of CR4.PGE drops every translation of every
            // identifier, globals too; it is put back at once.
            unsafe {
                let cr4 = Cr4::read();
                Cr4::write(cr4 ^ Cr4Flags::PAGE_GLOBAL);
                Cr4::write(cr4);
            }
        }
    }
}

#[cfg(not(test))]
pub use cpu::{enabled, flush_all, invpcid, setup_ap, setup_bsp};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_comes_from_cpuid_only() {
        assert_eq!(Support::from_cpuid(0xd, 1 << 17, 1 << 10), Support { pcid: true, invpcid: true });
        assert_eq!(Support::from_cpuid(0xd, 1 << 17, 0), Support { pcid: true, invpcid: false });
        assert_eq!(Support::from_cpuid(0xd, 0, 1 << 10), Support::default());
        assert_eq!(Support::from_cpuid(6, 1 << 17, 1 << 10), Support { pcid: true, invpcid: false });
        assert_eq!(Support::from_cpuid(0, u32::MAX, u32::MAX), Support::default());
    }

    #[test]
    fn identifiers_are_unique_while_live_and_reused_only_after_release() {
        let mut pool = Pool::new();
        let a = pool.take().unwrap();
        let b = pool.take().unwrap();
        assert_ne!(a, 0);
        assert_ne!(a, b);
        pool.give_back(a);
        // Next-fit: the freed one comes back only after the rest.
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = pool.take() {
            assert!((1..=MAX_PCID).contains(&id));
            assert!(seen.insert(id), "{id} handed out twice");
        }
        assert_eq!(seen.len(), usize::from(MAX_PCID) - 1);
        assert!(seen.contains(&a) && !seen.contains(&b));
        pool.give_back(b);
        assert_eq!(pool.take(), Some(b));
        pool.give_back(0);
        assert_eq!(pool.take(), None);
    }

    #[test]
    fn a_slice_keeps_translations_only_where_they_are_right() {
        let root = 0x1234_5000;
        let mut tlb = Tlb::new(7);
        // First slice on CPU 2: drops identifier 7 there first.
        assert_eq!(tlb.enter(root, 2, true, 5), (root | 7, false));
        // Again on CPU 2: keeps them; on CPU 3: drops first.
        assert_eq!(tlb.enter(root, 2, true, 5), (root | 7 | NOFLUSH, true));
        assert_eq!(tlb.enter(root, 3, true, 5), (root | 7, false));
        assert_eq!(tlb.enter(root, 3, true, 5), (root | 7 | NOFLUSH, true));
        // Its page tables change: everywhere drops again.
        tlb.changed();
        assert_eq!(tlb.enter(root, 2, true, 5), (root | 7, false));
        assert_eq!(tlb.enter(root, 3, true, 5), (root | 7, false));
        // The kernel's mappings may have changed: the same.
        assert_eq!(tlb.enter(root, 2, true, 6), (root | 7, false));
        assert_eq!(tlb.enter(root, 2, true, 6), (root | 7 | NOFLUSH, true));
    }

    #[test]
    fn without_pcid_or_an_identifier_every_slice_is_as_before() {
        let root = 0x9000;
        let mut tlb = Tlb::new(7);
        assert_eq!(tlb.enter(root, 1, false, 0), (root, false));
        assert_eq!(tlb.enter(root, 1, false, 0), (root, false));
        let mut none = Tlb::new(0);
        assert_eq!(none.enter(root, 1, true, 0), (root, false));
        assert_eq!(none.enter(root, 1, true, 0), (root, false));
        assert_eq!(tlb.enter(root, 64, true, 0), (root, false));
    }

    #[test]
    fn a_reused_identifier_starts_cold_everywhere() {
        let root = 0x5000;
        let mut first = Tlb::new(9);
        first.enter(root, 1, true, 0);
        assert!(first.enter(root, 1, true, 0).1);
        // The program ends; another takes identifier 9.
        let mut second = Tlb::new(9);
        assert_eq!(second.enter(0x6000, 1, true, 0), (0x6000 | 9, false));
    }
}
