//! WolfGPU on ATI's Rage 128 Pro and Radeon RV100 (ADR-0466): the desktop's
//! pixels in the card's memory, moved by its 2D engine and shown between
//! two refreshes. `wolfos_model::ati_2d` holds the engine; this maps the
//! card, keeps what waits to be shown and falls back to the CPU when the
//! engine fails.
//!
//! The card is never told an address of system memory, and its bus mastering
//! is switched off before anything else, so it cannot reach any. Only
//! QEMU's `ati-vga` has been tried: a real card is reported and left alone.
//! Boot CPU only.

use wolfos_model::ati_2d::{self, Card, Engine, Family, Rect, Surface};
use wolfos_model::display_viewport::Area;
use wolfos_model::screen_modes::MODES;
use wolfos_model::wolfgpu_backend::{self as backend, Caps, Isolation, Need, Report};

use crate::serial;

/// QEMU's subsystem IDs: the only such cards this has run on.
pub const TRIED: (u16, u16) = (0x1af4, 0x1100);
/// Areas waiting to be shown; more are joined.
const WAITING: usize = 16;
/// Without a refresh for this long the picture is shown anyway: the display
/// may be off, or keep no count.
const PATIENCE_TICKS: u64 = 5;

/// The card's registers and memory, where `desktop_screens` mapped them.
struct Mapped {
    registers: *mut u32,
    pixels: *mut u32,
    words: usize,
}

impl Card for Mapped {
    fn read(&mut self, register: u16) -> u32 {
        // SAFETY: the model names registers below `REGISTERS`, all mapped.
        unsafe { self.registers.add(usize::from(register) / 4).read_volatile() }
    }
    fn write(&mut self, register: u16, value: u32) {
        // SAFETY: as above.
        unsafe { self.registers.add(usize::from(register) / 4).write_volatile(value) };
    }
    fn peek(&mut self, word: usize) -> u32 {
        assert!(word < self.words);
        // SAFETY: inside the card's memory, all mapped.
        unsafe { self.pixels.add(word).read_volatile() }
    }
    fn poke(&mut self, word: usize, value: u32) {
        assert!(word < self.words);
        // SAFETY: as above.
        unsafe { self.pixels.add(word).write_volatile(value) };
    }
}

/// What the card did for the desktop.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shows {
    /// Pictures shown.
    pub shown: u64,
    /// Pictures shown without a refresh having been seen.
    pub untimed: u64,
    /// Windows whose pixels were moved.
    pub moved: u64,
}

pub struct Ati {
    card: Mapped,
    family: Family,
    memory: u64,
    /// Bit `n`: `MODES[n]` can be set.
    pub offered: u16,
    pub size: Option<(u32, u32)>,
    /// How large its screen says it is.
    pub millimetres: Option<(u32, u32)>,
    engine: Option<Engine>,
    /// What the display shows, and where the desktop is painted if there is
    /// room for that beside it.
    front: Surface,
    back: Option<Surface>,
    waiting: [Area; WAITING],
    count: usize,
    since: u64,
    shows: Shows,
}

impl Ati {
    /// The card whose registers and memory are mapped there, showing `size`
    /// from its memory's start in rows of `stride` pixels, if anything.
    ///
    /// # Safety
    /// `registers` maps `ati_2d::REGISTERS` bytes and `pixels` `bytes` of
    /// this card, for good and for no one else, and its PCI function can
    /// neither master the bus nor interrupt.
    #[inline(never)]
    pub unsafe fn new(family: Family, registers: *mut u32, pixels: *mut u32, bytes: u64, now: Option<((u32, u32), u32)>) -> Self {
        let offered = MODES.iter().enumerate()
            .filter(|&(_, &size)| ati_2d::holds(family, bytes, size, false))
            .fold(0, |bits, (n, _)| bits | 1 << n);
        let mut ati = Self {
            card: Mapped { registers, pixels, words: (bytes / 4) as usize },
            family, memory: bytes, offered,
            size: now.map(|(size, _)| size),
            millimetres: None,
            engine: None,
            front: Surface { offset: 0, stride: 0, width: 0, height: 0 },
            back: None,
            waiting: [Area { x: 0, y: 0, width: 0, height: 0 }; WAITING],
            count: 0, since: 0,
            shows: Shows::default(),
        };
        if let Some((size, stride)) = now {
            ati.lay_out(size, stride);
        }
        ati
    }

    pub fn family(&self) -> Family {
        self.family
    }

    pub fn memory(&self) -> u64 {
        self.memory
    }

    pub fn report(&self) -> Report {
        let (engine, beside) = self.works();
        let ati_2d::Counts { fills, copies, pixels, resets } = self.engine.as_ref().map(|engine| engine.counts).unwrap_or_default();
        let Shows { shown, untimed, moved } = self.shows;
        Report { name: self.family.name(), memory: self.memory, engine, beside, fills, copies, pixels, resets, shown, untimed, moved, ..Report::default() }
    }

    /// Whether the engine works, and whether the desktop is painted beside
    /// what is shown.
    pub fn works(&self) -> (bool, bool) {
        (self.engine.as_ref().is_some_and(|engine| !engine.lost()), self.back.is_some())
    }

    /// Give the memory its places for a screen of this size, and the engine
    /// a first try, or another one, in what is left.
    fn lay_out(&mut self, (width, height): (u32, u32), stride: u32) {
        self.front = Surface { offset: 0, stride, width, height };
        (self.back, self.count) = (None, 0);
        let scratch = self.scratch();
        if self.engine.is_none() {
            self.engine = Engine::start(&mut self.card, self.family, self.memory, scratch).ok();
        }
        // The pictures are the engine's to show if it is there and can, and
        // the CPU's if not. Programs' drawing is the CPU's: it can't draw.
        let machine = [(Caps::engine_2d(self.family.widest()), Isolation::Unproven), (Caps::SOFTWARE, Isolation::Unproven)];
        let there = &machine[usize::from(self.engine.as_ref().is_none_or(Engine::lost))..];
        let need = Need { draws: false, shaders: false, side: width.max(height).min(u16::MAX.into()) as u16 };
        let chosen = backend::choose(there, need).map(|n| there[n].0.kind) == Some(backend::Kind::Engine2d);
        let twice = Surface { offset: ati_2d::second(stride, height), ..self.front };
        if let Some(engine) = &self.engine
            && chosen && engine.check(&twice).is_ok()
        {
            self.back = Some(twice);
        }
        ati_2d::watch_blank(&mut self.card, self.back.is_some());
    }

    /// Memory that shows nowhere: the start of the second picture, or of
    /// what is behind the first.
    fn scratch(&self) -> Surface {
        Surface { offset: ati_2d::second(self.front.stride, self.front.height), stride: 64, width: 64, height: 16 }
    }

    /// Where the desktop is painted: the first pixel and the row's length.
    pub fn target(&self) -> (*mut u32, usize) {
        let surface = self.back.unwrap_or(self.front);
        // SAFETY: the surface was checked to lie in the mapped memory.
        (unsafe { self.card.pixels.add((surface.offset / 4) as usize) }, surface.stride as usize)
    }

    pub fn set(&mut self, size: Option<(u32, u32)>) -> bool {
        self.settle();
        let Some(size) = size else {
            ati_2d::blank(&mut self.card);
            (self.size, self.back, self.count) = (None, None, 0);
            return true;
        };
        if !ati_2d::holds(self.family, self.memory, size, false) {
            return false;
        }
        let before = self.size;
        let took = ati_2d::show(&mut self.card, size);
        // Back to what it showed; if it won't, it shows nothing usable.
        self.size = if took { Some(size) } else { before.filter(|&before| ati_2d::show(&mut self.card, before)) };
        if let Some(size) = self.size {
            self.lay_out(size, size.0);
            self.clear();
        }
        took
    }

    /// Black all over, so that nothing of another size's picture is seen.
    fn clear(&mut self) {
        for surface in [Some(self.front), self.back].into_iter().flatten() {
            let all = Rect { x: 0, y: 0, width: surface.width, height: surface.height };
            let filled = self.engine.as_mut().is_some_and(|engine| engine.fill(&mut self.card, &surface, all, 0).is_ok());
            if !filled {
                let first = (surface.offset / 4) as usize;
                (first..first + (surface.bytes() / 4) as usize).for_each(|word| self.card.poke(word, 0));
            }
        }
        self.settle();
    }

    /// Wait for the engine, and give up on it if it doesn't come back.
    /// False when what it was told may not have been done.
    fn settle(&mut self) -> bool {
        let scratch = self.scratch();
        let Some(engine) = &mut self.engine else { return false };
        if engine.lost() {
            return false;
        }
        if engine.finish(&mut self.card).is_ok() {
            return true;
        }
        let again = engine.recover(&mut self.card, scratch);
        serial::write_fmt(format_args!(
            "WOLFOS_GPU_RESET family={} resets={} recovered={}\n", self.family.name(), engine.counts.resets, u8::from(again),
        ));
        if !again {
            (self.back, self.count) = (None, 0);
        }
        false
    }

    /// Move pixels already painted. False when they have to be painted
    /// again, all of the screen then: see [`Self::target`] first.
    pub fn slide(&mut self, from: Area, to: (u32, u32)) -> Result<(), Slid> {
        let on = self.back.unwrap_or(self.front);
        let Some(engine) = self.engine.as_mut().filter(|engine| !engine.lost()) else { return Err(Slid::Not) };
        engine.publish(&mut self.card);
        let rect = Rect { x: from.x, y: from.y, width: from.width, height: from.height };
        match engine.copy(&mut self.card, &on, rect, &on, to) {
            Err(ati_2d::Refusal::Bounds) => return Err(Slid::Not),
            Err(ati_2d::Refusal::Engine) => {
                self.settle();
                return Err(Slid::Broken);
            }
            Ok(()) => {}
        }
        if !self.settle() {
            return Err(Slid::Broken);
        }
        self.shows.moved += 1;
        Ok(())
    }

    /// These pixels of the painted picture are to be shown.
    pub fn touch(&mut self, area: Area, now: u64) {
        if self.back.is_none() || area.width == 0 || area.height == 0 {
            return;
        }
        if self.count == 0 {
            self.since = now;
        }
        let around = |a: Area, b: Area| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
            Area { x, y, width: right - x, height: bottom - y }
        };
        let size = |a: Area| u64::from(a.width) * u64::from(a.height);
        let waste = |old: Area| size(around(old, area)).saturating_sub(size(old) + size(area));
        match (0..self.count).min_by_key(|&n| waste(self.waiting[n])) {
            Some(n) if waste(self.waiting[n]) == 0 || self.count == WAITING => self.waiting[n] = around(self.waiting[n], area),
            _ => {
                self.waiting[self.count] = area;
                self.count += 1;
            }
        }
    }

    /// Show what waits, once in each of the display's refreshes. False when
    /// the engine broke, and all of the screen has to be painted again.
    pub fn present(&mut self, now: u64) -> bool {
        let Some(back) = self.back.filter(|_| self.count != 0) else { return true };
        let timed = ati_2d::blanked(&mut self.card);
        if !timed && now < self.since + PATIENCE_TICKS {
            return true;
        }
        let Some(engine) = &mut self.engine else { return true };
        engine.publish(&mut self.card);
        for area in &self.waiting[..self.count] {
            let rect = Rect { x: area.x, y: area.y, width: area.width, height: area.height };
            if engine.copy(&mut self.card, &back, rect, &self.front, (area.x, area.y)).is_err() {
                break;
            }
        }
        self.count = 0;
        self.shows.shown += 1;
        self.shows.untimed += u64::from(!timed);
        self.settle()
    }

    /// Whether anything waits to be shown.
    pub fn waits(&self) -> bool {
        self.count != 0
    }
}

/// Why pixels were not moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slid {
    /// Nothing was touched.
    Not,
    /// The engine broke: what is painted may be anything.
    Broken,
}
