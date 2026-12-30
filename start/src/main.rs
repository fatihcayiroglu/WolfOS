//! WolfStart (ADR-0459): what Limine starts on an installed disk. It checks
//! both kernels there, picks one by the disk's record, counts a try of one
//! that has not proven itself yet, and hands the machine to it as Limine
//! would have.
//!
//! An update never replaces it, so a broken or foreign kernel cannot keep the
//! previous one from starting.
#![no_std]
#![no_main]

#[path = "../../kernel/src/ata_pio.rs"]
mod ata_pio;
mod controllers;
mod disk;
mod give;
mod port;
mod protocol;

use core::fmt::Write;
use core::panic::PanicInfo;

use protocol::{File, REQUESTS};
use wolfos_image::{Keys, Measure};
use wolfos_model::boot_slots::{self, ImageCheck, Manifest, Refusal, Slot};
use wolfos_model::framebuffer_text::Layout;
use wolfos_model::handoff::Image;
use wolfos_model::system_disk::{self, SECTOR};

/// `ata_pio` asks the kernel's clock. There is none here: its waits end by
/// counting reads.
mod user_app {
    pub const TICK_HZ: u32 = 100;
    pub fn ticks() -> u64 {
        0
    }
}

/// The keys, in a sector of the file of their own, where a running WolfOS
/// finds them.
#[repr(C, align(512))]
struct KeySector([u8; SECTOR]);
#[used]
static KEYS: KeySector = KeySector(*include_bytes!(concat!(env!("OUT_DIR"), "/keys.bin")));

/// A kernel Limine loaded, and the fonts beside it.
#[derive(Clone, Copy)]
struct Loaded {
    kernel: &'static File,
    fonts: Option<&'static File>,
}

/// Why nothing can be started.
type Stop = &'static str;

struct Check<'a> {
    keys: &'a Keys,
    records: &'a [u8],
    slots: [Option<Loaded>; 2],
}

impl ImageCheck for Check<'_> {
    fn accepts(&self, slot: Slot, manifest: &Manifest) -> bool {
        let (Some(loaded), Some(signature)) = (self.slots[slot.index()], system_disk::signature_in(self.records, slot)) else {
            say(format_args!("WOLFOS_START_REFUSED slot={} reason=not_loaded\n", slot.name()));
            return false;
        };
        let mut measure = Measure::new();
        measure.update(loaded.kernel.data());
        let accepted = wolfos_image::accept(self.keys.list(), manifest, signature, measure.finish());
        if let Err(why) = accepted {
            say(format_args!("WOLFOS_START_REFUSED slot={} reason={why:?}\n", slot.name()));
            return false;
        }
        if let Err(why) = Image::parse(loaded.kernel.data()) {
            say(format_args!("WOLFOS_START_REFUSED slot={} reason=image_{why:?}\n", slot.name()));
            return false;
        }
        true
    }
}

#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    port::serial_init();
    match start() {
        Ok(never) => match never {},
        Err(why) => stop(why),
    }
}

fn start() -> Result<core::convert::Infallible, Stop> {
    if !REQUESTS.supported() {
        return Err("LIMINE IS NOT THE VERSION IT CAME WITH");
    }
    // SAFETY: a static. Volatile, so that the list used is the one in the
    // file, where a running WolfOS reads it, and no copy in the code.
    let sector = unsafe { (&raw const KEYS.0).read_volatile() };
    let keys = Keys::parse(&sector).ok_or("ITS KEYS ARE DAMAGED")?;
    let file = REQUESTS.module("SLOTS.BIN").ok_or("BOOT/SLOTS.BIN IS MISSING")?;
    let records = file.data();
    let loaded = |kernel, fonts| Some(Loaded { kernel: REQUESTS.module(kernel)?, fonts: REQUESTS.module(fonts).filter(|file| !file.data().starts_with(system_disk::NOTHING)) });
    let check = Check {
        keys: &keys,
        records,
        slots: [loaded("WOLFOS-A", "WOLFFN-A.TTC"), loaded("WOLFOS-B", "WOLFFN-B.TTC")],
    };
    let (record, _) = system_disk::record_in(records).ok_or("BOTH COPIES OF ITS RECORD ARE DAMAGED")?;
    let previous = REQUESTS.word() == "previous";
    let choice = boot_slots::choose(&record, &check, previous, |next| match disk::save(file, next) {
        Ok(()) => true,
        Err(why) => {
            say(format_args!("WOLFOS_START_NOT_SAVED reason={why}\n"));
            false
        }
    })
    .map_err(|why| {
        say(format_args!("WOLFOS_START_NONE a={:?} b={:?}\n", why[0], why[1]));
        if why.contains(&Refusal::NotSaved) { "THE UPDATE CANNOT BE TRIED: THE DISK TAKES NO WRITES" } else { "NO KERNEL ON THIS DISK MAY START" }
    })?;
    say(format_args!(
        "WOLFOS_START slot={} trial={} keys={} asked={} refused={:?}\n",
        choice.slot.name(), u8::from(choice.trial), keys.list().len(), if previous { "previous" } else { "active" }, choice.refused,
    ));
    let chosen = check.slots[choice.slot.index()].ok_or("ITS KERNEL IS MISSING")?;
    let line = match (choice.slot, choice.trial) {
        (Slot::A, false) => c"slot=a",
        (Slot::A, true) => c"slot=a trial",
        (Slot::B, false) => c"slot=b",
        (Slot::B, true) => c"slot=b trial",
    };
    give::give(chosen.kernel, chosen.fonts, line)
}

fn say(text: core::fmt::Arguments<'_>) {
    let _ = port::Serial.write_fmt(text);
}

/// Say why on the screen and the serial port, and stay there.
fn stop(why: &str) -> ! {
    say(format_args!("WOLFOS_START_STOPPED {why}\n"));
    if let Some(screen) = REQUESTS.screen()
        && let Some(layout) = Layout::new(screen.width / SCALE, screen.height / SCALE, screen.width / SCALE * 4)
    {
        let lines = ["WOLFOS CANNOT START FROM THIS DISK.", why, "START FROM A WOLFOS CD OR USB STICK. YOUR FILES ARE STILL ON THE DISK."];
        for (row, line) in (2..).zip(lines) {
            layout.draw_text(12, row * 12, line, 0xffff_ffff, |offset, colour| {
                let at = offset as u64 / 4;
                screen.square(at % (screen.width / SCALE) * SCALE, at / (screen.width / SCALE) * SCALE, SCALE, colour);
            });
        }
    }
    port::halt()
}

/// Letters of 5 by 7 dots, each this many pixels wide and high.
const SCALE: u64 = 2;

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    say(format_args!("WOLFOS_START_PANIC {info}\n"));
    port::halt()
}
