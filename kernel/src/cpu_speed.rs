//! The processors' speed and sleep (ADR-0488), as `wolfos_model::cpu_speed`
//! decides them.
//!
//! Each processor sets its own registers and reads its own counters. The BSP
//! hands an AP a wish in an atomic; the AP sees to it before it next runs or
//! sleeps. A sleeping one is not woken for it.
use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use wolfos_model::cpu_speed::{Leaves, Means, Registers, Speed, Wish, sleep_hint};
use wolfos_model::power_policy::Profile;

use crate::ap_desktop::{self, CPUS};
use crate::{msr, serial};

pub(crate) struct Own;

impl Registers for Own {
    fn read(&mut self, register: u32) -> Option<u64> {
        msr::read(register)
    }
    fn write(&mut self, register: u32, value: u64) -> bool {
        // SAFETY: the model writes the speed registers alone, on processors
        // whose CPUID tells of them, within the range they name.
        unsafe { msr::write(register, value) }
    }
}

struct Post {
    /// A `Wish`, packed.
    wish: AtomicU32,
    /// APERF and MPERF.
    ran: AtomicU64,
    base: AtomicU64,
}

static POSTS: [Post; CPUS] = [const { Post { wish: AtomicU32::new(0), ran: AtomicU64::new(0), base: AtomicU64::new(0) } }; CPUS];
/// The hint for MWAIT, 0 for HLT.
static HINT: AtomicU32 = AtomicU32::new(0);

pub(crate) fn leaves() -> Leaves {
    let first = __cpuid(0);
    let last = __cpuid(0x8000_0000).eax;
    let mut vendor = [0; 12];
    for (part, of) in vendor.chunks_exact_mut(4).zip([first.ebx, first.edx, first.ecx]) {
        part.copy_from_slice(&of.to_le_bytes());
    }
    let basic = |leaf: u32| if leaf <= first.eax { let r = __cpuid(leaf); [r.eax, r.ebx, r.ecx, r.edx] } else { [0; 4] };
    let more = |leaf: u32| if leaf <= last { let r = __cpuid(leaf); [r.eax, r.ebx, r.ecx, r.edx] } else { [0; 4] };
    let (one, five, six) = (basic(1), basic(5), basic(6));
    Leaves {
        vendor, leaf1: [one[0], one[2]], leaf5: [five[2], five[3]], leaf6: [six[0], six[2]], leaf16: basic(0x16)[0] & 0xffff,
        power: more(0x8000_0007)[3], extended: more(0x8000_0008)[1],
    }
}

/// One processor's own part of this.
pub struct Pace {
    cpu: usize,
    speed: Speed,
    wish: u32,
}

impl Pace {
    /// On the processor `cpu` itself.
    #[inline(never)]
    pub fn start(cpu: usize) -> Self {
        Self { cpu, speed: Speed::start(&leaves(), &mut Own), wish: 0 }
    }

    /// Do what was wished since the last time, and count.
    #[inline(never)]
    pub fn follow(&mut self) {
        let post = &POSTS[self.cpu];
        let wish = post.wish.load(Ordering::Acquire);
        if wish != self.wish {
            self.wish = wish;
            if let Some(wish) = Wish::unpack(wish) {
                self.speed.tell(wish, &mut Own);
            }
        }
        if let Some((ran, base)) = self.speed.counters(&mut Own) {
            post.ran.store(ran, Ordering::Relaxed);
            post.base.store(base, Ordering::Relaxed);
        }
    }
}

/// What `power` tells of the processors.
#[derive(Clone, Copy)]
pub struct Told {
    pub means: Means,
    pub ceiling: u8,
    pub mhz: [Option<u16>; CPUS],
    pub deep: bool,
}

/// The BSP's part and what it knows of all.
struct Paces {
    own: Pace,
    before: [(u64, u64); CPUS],
    busy: (u64, [u64; CPUS]),
    told: Told,
}

static mut PACES: Option<Paces> = None;

fn paces() -> &'static mut Option<Paces> {
    // SAFETY: BSP only, and no two at once: `start`, `step` and `told` don't
    // call each other and keep nothing of it.
    unsafe { &mut *(&raw mut PACES) }
}

/// On the BSP, before `step`.
#[inline(never)]
pub fn start() {
    let own = Pace::start(0);
    let speed = own.speed;
    serial::write_fmt(format_args!(
        "WOLFOS_CPU_SPEED means={} lowest={} highest={} base_mhz={} sleep={}\n",
        speed.means.name(), speed.lowest, speed.highest, speed.base_mhz,
        if sleep_hint(&leaves(), Profile::Saver).is_some() { "mwait" } else { "hlt" },
    ));
    let told = Told { means: speed.means, ceiling: 100, mhz: [None; CPUS], deep: false };
    *paces() = Some(Paces { own, before: [(0, 0); CPUS], busy: (0, [0; CPUS]), told });
}

/// Once a second on the BSP: every processor's wish, and how fast it was.
#[inline(never)]
pub fn step(ceiling: u8, profile: Profile) {
    let Some(paces) = paces() else { return };
    let hint = sleep_hint(&leaves(), profile);
    HINT.store(hint.unwrap_or(0), Ordering::Relaxed);
    (paces.told.ceiling, paces.told.deep) = (ceiling, hint.is_some());
    let (ticks, busy) = ap_desktop::usage();
    let passed = ticks.saturating_sub(paces.busy.0).max(1);
    let speed = paces.own.speed;
    for (cpu, busy) in busy.into_iter().enumerate() {
        let Some(busy) = busy else { continue };
        let share = (busy.saturating_sub(paces.busy.1[cpu]) * 100 / passed).min(100) as u8;
        paces.busy.1[cpu] = busy;
        // One that follows its work itself need not be told of it.
        let share = if speed.means.follows() { share } else { 100 };
        POSTS[cpu].wish.store(Wish { ceiling, profile, busy: share }.pack(), Ordering::Release);
        let now = (POSTS[cpu].ran.load(Ordering::Relaxed), POSTS[cpu].base.load(Ordering::Relaxed));
        // One that slept all the time has no speed to tell of.
        paces.told.mhz[cpu] = speed.mhz(paces.before[cpu], now).filter(|_| paces.before[cpu] != (0, 0));
        paces.before[cpu] = now;
    }
    paces.busy.0 = ticks;
    paces.own.follow();
    // It refused once: that is told, and it is left alone.
    if paces.told.means != paces.own.speed.means {
        paces.told.means = paces.own.speed.means;
        serial::write_fmt(format_args!("WOLFOS_CPU_SPEED_REFUSED now={}\n", paces.told.means.name()));
    }
}

/// On the BSP.
pub fn told() -> Option<Told> {
    paces().as_ref().map(|paces| paces.told)
}

/// Whether the local APIC's timer goes on while this processor sleeps: in
/// `hlt` it does, in a deeper state only if CPUID says so (ARAT).
pub fn timer_goes_on() -> bool {
    const ARAT: u32 = 1 << 2;
    HINT.load(Ordering::Relaxed) == 0 || __cpuid(0).eax >= 6 && __cpuid(6).eax & ARAT != 0
}

/// Sleep until an interrupt, which is taken on the way out. Interrupts are
/// off before and on after; `sti` lets none in before the sleep, so one that
/// came since the last look for work ends it at once.
pub fn sleep() {
    let hint = HINT.load(Ordering::Relaxed);
    // SAFETY: this processor's vectors return here, and the stack has no red
    // zone. MONITOR reads an address nobody writes, and MWAIT gets a hint its
    // CPUID leaf 5 told of; it is only not 0 where both exist.
    unsafe {
        if hint == 0 {
            asm!("sti", "hlt");
        } else {
            asm!("monitor", in("rax") &raw const HINT, in("ecx") 0, in("edx") 0);
            asm!("sti", "mwait", in("eax") hint, in("ecx") 0);
        }
    }
}
