//! WolfVault's work in the kernel (ADR-0524): Argon2id over frames taken for
//! it, a few blocks at a time so that the desktop goes on, and X25519.

use curve25519_dalek::MontgomeryPoint;
use wolfos_model::argon2id::{Argon2id, Block, Memory, WORDS};
use wolfos_model::vault::{self, KEY, LONGEST, Record, SALT};

use crate::desktop_session::random;
use crate::terminal_window::desk::{Desk, DeskError};
use crate::{pmm, serial, user_app};

const FRAME: u64 = 4096;
/// Blocks in a run of frames that lie together: 1 MiB, which is found where
/// a record's whole memory in one piece might not be.
const RUN: u32 = 1024;
const RUN_FRAMES: usize = (RUN as u64 * 1024 / FRAME) as usize;
/// The most a record may ask for, as `Record::decode` has it.
const RUNS: usize = 256;
/// Ticks one turn may take.
const TURN: u64 = 2;
const STEP: u32 = 512;

/// Frames, seen through the HHDM.
struct Frames {
    hhdm: u64,
    runs: [u64; RUNS],
    count: usize,
}

impl Frames {
    /// Take the memory for so many blocks.
    fn take(&mut self, hhdm: u64, blocks: u32) -> bool {
        self.hhdm = hhdm;
        let wanted = blocks.div_ceil(RUN) as usize;
        while self.count < wanted {
            let Some(run) = (self.count < RUNS).then(|| pmm::allocate_run(RUN_FRAMES)).flatten() else {
                self.give_back();
                return false;
            };
            self.runs[self.count] = run;
            self.count += 1;
        }
        true
    }

    fn block(&self, at: u32) -> *mut Block {
        assert!(((at / RUN) as usize) < self.count);
        (self.hhdm + self.runs[(at / RUN) as usize] + u64::from(at % RUN) * size_of::<Block>() as u64) as *mut Block
    }

    /// Overwritten first: what is in it would spare somebody the work.
    fn give_back(&mut self) {
        for &run in &self.runs[..self.count] {
            // SAFETY: frames taken by `take`, mapped by the HHDM, nobody else's.
            let words = unsafe { core::slice::from_raw_parts_mut((self.hhdm + run) as *mut u64, RUN as usize * WORDS) };
            vault::wipe_words(words);
            for n in 0..RUN_FRAMES as u64 {
                if pmm::free_frame(run + n * FRAME).is_err() {
                    serial::write_line("WOLFOS_VAULT_ERROR reason=frame_not_returned");
                }
            }
        }
        self.count = 0;
    }
}

impl Memory for Frames {
    fn read(&self, at: u32, out: &mut Block) {
        // SAFETY: `block` saw that it is in a run of ours.
        unsafe { out.copy_from_slice(&*self.block(at)) }
    }
    fn write(&mut self, at: u32, block: &Block) {
        // SAFETY: as above, and nothing refers to it.
        unsafe { self.block(at).write(*block) }
    }
}

/// The passphrase being tried.
struct Trying {
    work: Argon2id,
    frames: Frames,
    /// What comes of it, but for the public key; none while nothing is tried.
    made: Option<Record>,
}
static mut TRYING: Trying = Trying { work: Argon2id::idle(), frames: Frames { hhdm: 0, runs: [0; RUNS], count: 0 }, made: None };
/// The private key for the machine that hibernated, from the passphrase that
/// was right until it was read.
static mut PRIVATE: [u8; KEY] = [0; KEY];

/// Do a little of what the desk wants tried. Boot CPU only, between two events.
#[inline(never)]
pub fn step(desk: &mut Desk<'_>, hhdm: u64) -> Result<(), DeskError> {
    // SAFETY: boot CPU only; nothing below comes back here.
    let trying = unsafe { &mut *(&raw mut TRYING) };
    let Some(made) = &mut trying.made else {
        return match desk.to_try().map(|wanted| begin(trying, hhdm, &wanted)) {
            Some(Err(why)) => desk.not_tried(why),
            Some(Ok(())) | None => Ok(()),
        };
    };
    let until = user_app::ticks() + TURN;
    while !trying.work.step(STEP, &mut trying.frames) {
        if user_app::ticks() >= until {
            return Ok(());
        }
    }
    let mut private = [0; KEY];
    trying.work.finish(&mut private);
    trying.frames.give_back();
    made.public = MontgomeryPoint::mul_base_clamped(private).to_bytes();
    let made = trying.made.take();
    if desk.comes_back() {
        // SAFETY: as above.
        unsafe { *(&raw mut PRIVATE) = private };
    }
    vault::wipe(&mut private);
    let Some(made) = made else { return Ok(()) };
    let purpose = desk.asks_for();
    let tried = desk.tried(made)?;
    serial::write_fmt(format_args!("WOLFOS_VAULT purpose={} result={}\n", purpose.map_or("none", |purpose| purpose.name()), tried.name()));
    Ok(())
}

fn begin(trying: &mut Trying, hhdm: u64, wanted: &vault::Work<'_>) -> Result<(), &'static str> {
    let (cost, salt) = match wanted.known {
        Some(known) => known,
        None => {
            let mut salt = [0; SALT];
            if !random(&mut salt) {
                return Err("this machine has no random numbers");
            }
            (Record::cost(pmm::statistics().total_frames as u64 * FRAME >> 20), salt)
        }
    };
    if !trying.frames.take(hhdm, cost.blocks) {
        return Err("not enough free memory to try it");
    }
    debug_assert!(wanted.phrase.len() <= LONGEST);
    if !trying.work.begin(wanted.phrase, &salt, KEY as u32, cost, &mut trying.frames) {
        trying.frames.give_back();
        return Err("the passphrase's record is damaged");
    }
    trying.made = Some(Record { cost, salt, public: [0; KEY] });
    Ok(())
}

/// A key made for one time: its public half, and the secret it shares with
/// who knows the passphrase of `record`. Its private half is gone after this.
#[cfg(protected_desktop)]
pub fn share(record: &Record) -> Result<([u8; KEY], [u8; KEY]), &'static str> {
    let mut once = [0; KEY];
    if !random(&mut once) {
        return Err("no_random_numbers");
    }
    let public = MontgomeryPoint::mul_base_clamped(once).to_bytes();
    let shared = MontgomeryPoint(record.public).mul_clamped(once).to_bytes();
    vault::wipe(&mut once);
    Ok((public, shared))
}

/// The same secret from the other side, with the passphrase that was typed.
/// That is forgotten.
#[cfg(protected_desktop)]
pub fn shared(once: [u8; KEY]) -> [u8; KEY] {
    // SAFETY: boot CPU only; no reference is held.
    let private = unsafe { &mut *(&raw mut PRIVATE) };
    let shared = MontgomeryPoint(once).mul_clamped(*private).to_bytes();
    vault::wipe(private);
    shared
}
