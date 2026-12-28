//! WolfGPU's first driver for a physical GPU family: the 2D engine of ATI's
//! Rage 128 Pro and Radeon RV100 (ADR-0466), whose registers the free r128
//! and radeon drivers document.
//!
//! The engine fills and copies rectangles inside the card's own memory, told
//! to through its registers alone: the card is never given an address of
//! system memory, so nothing here needs or uses DMA. Every rectangle is
//! checked against that memory before a register is written, every wait has
//! an end, and the engine is used only after it has filled and copied a few
//! pixels in front of the CPU's eyes. When it stops answering it is reset
//! and proven again; when that fails too it is given up for good, and the
//! caller draws with the CPU as it would without one.
//!
//! The registers are reached through [`Card`], so all of it runs against a
//! model of the card on the host.

/// The card, as the kernel mapped it.
pub trait Card {
    fn read(&mut self, register: u16) -> u32;
    fn write(&mut self, register: u16, value: u32);
    /// A pixel of its memory, by its place in 32-bit words.
    fn peek(&mut self, word: usize) -> u32;
    fn poke(&mut self, word: usize, value: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Rage128,
    Rv100,
}

impl Family {
    pub fn find(vendor: u16, device: u16) -> Option<Self> {
        match (vendor, device) {
            (0x1002, 0x5046) => Some(Self::Rage128),
            (0x1002, 0x5159) => Some(Self::Rv100),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rage128 => "rage128",
            Self::Rv100 => "rv100",
        }
    }

    /// Rows begin at multiples of this many bytes.
    const fn row_unit(self) -> u32 {
        // The Rage's pitch counts 8 pixels, its offsets 32 bytes; the
        // Radeon's pitch counts 64 bytes, its offsets 1 KiB.
        match self {
            Self::Rage128 => 32,
            Self::Rv100 => 64,
        }
    }

    const fn offset_unit(self) -> u64 {
        match self {
            Self::Rage128 => 32,
            Self::Rv100 => 1024,
        }
    }

    /// The widest surface, in pixels.
    pub const fn widest(self) -> u16 {
        (self.longest_row() / 4) as u16
    }

    const fn longest_row(self) -> u32 {
        match self {
            Self::Rage128 => 0x3ff * 32,
            Self::Rv100 => 0xff * 64,
        }
    }

    /// The register that tells how busy the engine is.
    const fn status(self) -> u16 {
        match self {
            Self::Rage128 => 0x1740,
            Self::Rv100 => 0x0e40,
        }
    }

    const fn free_entries(self, status: u32) -> u32 {
        match self {
            Self::Rage128 => status & 0xfff,
            Self::Rv100 => status & 0x7f,
        }
    }
}

const GEN_INT_CNTL: u16 = 0x40;
const GEN_INT_STATUS: u16 = 0x44;
const CRTC_GEN_CNTL: u16 = 0x50;
const CRTC_EXT_CNTL: u16 = 0x54;
const GEN_RESET_CNTL: u16 = 0xf0;
/// The register that tells how much memory the card has, in bytes.
pub const MEMORY_BYTES: u16 = 0xf8;
const HOST_PATH_CNTL: u16 = 0x130;
const RAGE_CACHE: u16 = 0x184;
const CRTC_H_TOTAL_DISP: u16 = 0x200;
const CRTC_V_TOTAL_DISP: u16 = 0x208;
const CRTC_OFFSET: u16 = 0x224;
const CRTC_PITCH: u16 = 0x22c;
const SRC_PITCH_OFFSET: u16 = 0x1428;
const DST_PITCH_OFFSET: u16 = 0x142c;
const SRC_Y_X: u16 = 0x1434;
const DST_Y_X: u16 = 0x1438;
const DST_HEIGHT_WIDTH: u16 = 0x143c;
const DP_GUI_MASTER_CNTL: u16 = 0x146c;
const DP_BRUSH_FRGD_CLR: u16 = 0x147c;
const DP_CNTL: u16 = 0x16c0;
const DP_WRITE_MASK: u16 = 0x16cc;
const DEFAULT_SC_BOTTOM_RIGHT: u16 = 0x16e8;
const RADEON_CACHE: u16 = 0x342c;
/// The bytes of registers used here, for whoever maps them.
pub const REGISTERS: u64 = 0x4000;

const VBLANK: u32 = 1;
const EXTENDED: u32 = 1 << 24;
const CRTC_ON: u32 = 1 << 25;
const PIXELS_32: u32 = 6 << 8;
const DISPLAY_OFF: u32 = 1 << 10;
const CRT_ON: u32 = 1 << 15;
const BUSY: u32 = 1 << 31;
const HDP_RESET: u32 = 1 << 26;
/// Both rows given, 32-bit pixels, no scissors of its own, all bits written.
const MASTER: u32 = 0b11 | 6 << 8 | 3 << 12 | 1 << 28 | 1 << 30;
const COPY: u32 = MASTER | 0xf << 4 | 2 << 24 | 0xcc << 16;
const FILL: u32 = MASTER | 0xd << 4 | 0xf0 << 16;
const RIGHTWARDS: u32 = 1;
const DOWNWARDS: u32 = 2;

/// Reads of the status register before the engine counts as stuck: far more
/// than a copy of the largest screen takes.
const PATIENCE: u32 = 2_000_000;
/// The commands a rectangle takes, and so the queue room it needs.
const ENTRIES: u32 = 8;
/// The furthest coordinate and the largest side a command holds.
const MOST_SIDE: u32 = 0x3fff;
/// Kept free at the memory's end: the engine reads ahead of a row's end.
const TAIL: u64 = 64 * 1024;
/// Resets in the card's lifetime before it is given up.
const RESETS: u32 = 4;

/// Pixels in the card's memory: where the first is, in bytes, and how far
/// the rows are apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub offset: u64,
    /// In pixels.
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

impl Surface {
    pub const fn bytes(&self) -> u64 {
        self.stride as u64 * 4 * self.height as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not inside the surface, or the surface not inside the memory, or its
    /// rows not ones the engine can step over. Nothing was written.
    Bounds,
    /// The engine does not answer, or does not do as told.
    Engine,
}

/// What the engine has done, for the log and WolfMonitor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub fills: u64,
    pub copies: u64,
    pub pixels: u64,
    pub resets: u32,
}

pub struct Engine {
    family: Family,
    memory: u64,
    pub counts: Counts,
    /// Given up: never touched again.
    lost: bool,
}

impl Engine {
    /// The engine of a card whose memory BAR holds `aperture` bytes, once it
    /// has shown that it works in `scratch`: memory nothing else uses now.
    pub fn start(card: &mut impl Card, family: Family, aperture: u64, scratch: Surface) -> Result<Self, Refusal> {
        let memory = u64::from(card.read(MEMORY_BYTES)).min(aperture);
        let mut engine = Self { family, memory, counts: Counts::default(), lost: false };
        engine.check(&scratch)?;
        if scratch.width < PROOF.0 || scratch.height < PROOF.1 {
            return Err(Refusal::Bounds);
        }
        engine.prepare(card)?;
        if engine.prove(card, scratch) { Ok(engine) } else { Err(Refusal::Engine) }
    }

    pub const fn family(&self) -> Family {
        self.family
    }

    pub const fn memory(&self) -> u64 {
        self.memory
    }

    pub const fn lost(&self) -> bool {
        self.lost
    }

    /// Whether the engine can work on this surface.
    pub fn check(&self, surface: &Surface) -> Result<(), Refusal> {
        let row = u64::from(surface.stride) * 4;
        let good = surface.width != 0 && surface.height != 0 && surface.width <= surface.stride
            && surface.width <= MOST_SIDE && surface.height <= MOST_SIDE
            && row <= u64::from(self.family.longest_row()) && row.is_multiple_of(u64::from(self.family.row_unit()))
            && surface.offset.is_multiple_of(self.family.offset_unit())
            && surface.offset.checked_add(surface.bytes()).and_then(|end| end.checked_add(TAIL)).is_some_and(|end| end <= self.memory);
        if good { Ok(()) } else { Err(Refusal::Bounds) }
    }

    fn place(&self, surface: &Surface, rect: &Rect) -> Result<u32, Refusal> {
        self.check(surface)?;
        let inside = |from: u32, length: u32, all: u32| length != 0 && from.checked_add(length).is_some_and(|end| end <= all);
        if !inside(rect.x, rect.width, surface.width) || !inside(rect.y, rect.height, surface.height) {
            return Err(Refusal::Bounds);
        }
        let row = surface.stride * 4;
        Ok(match self.family {
            Family::Rage128 => (surface.offset / 32) as u32 | row / 32 << 21,
            Family::Rv100 => (surface.offset / 1024) as u32 | row / 64 << 22,
        })
    }

    fn room(&self, card: &mut impl Card, entries: u32) -> Result<(), Refusal> {
        for _ in 0..PATIENCE {
            let status = card.read(self.family.status());
            // All bits set is a card that is gone.
            if status != u32::MAX && self.family.free_entries(status) >= entries {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Refusal::Engine)
    }

    /// Wait until everything asked for is in memory, where the CPU sees it.
    pub fn finish(&mut self, card: &mut impl Card) -> Result<(), Refusal> {
        if self.lost {
            return Err(Refusal::Engine);
        }
        // The queue is empty when all of it is free, and then the engine
        // still has its last command to end.
        let status = self.family.status();
        let idle = |card: &mut dyn FnMut() -> u32| (0..PATIENCE).any(|_| {
            let now = card();
            core::hint::spin_loop();
            now != u32::MAX && now & BUSY == 0
        });
        self.room(card, 64)?;
        if !idle(&mut || card.read(status)) {
            return Err(Refusal::Engine);
        }
        let (cache, all) = match self.family {
            Family::Rage128 => (RAGE_CACHE, 0xff),
            Family::Rv100 => (RADEON_CACHE, 0xf),
        };
        let now = card.read(cache);
        card.write(cache, now | all);
        if idle(&mut || card.read(cache)) { Ok(()) } else { Err(Refusal::Engine) }
    }

    /// Have the engine see what the CPU wrote until now.
    pub fn publish(&self, card: &mut impl Card) {
        if self.lost {
            return;
        }
        // The Radeon keeps the host's writes in a small cache of its own.
        if self.family == Family::Rv100 {
            let path = card.read(HOST_PATH_CNTL);
            card.write(HOST_PATH_CNTL, path | HDP_RESET);
            card.read(HOST_PATH_CNTL);
            card.write(HOST_PATH_CNTL, path & !HDP_RESET);
        }
        // A read brings the writes before it to the card.
        card.read(self.family.status());
    }

    fn prepare(&self, card: &mut impl Card) -> Result<(), Refusal> {
        self.room(card, 2)?;
        card.write(DEFAULT_SC_BOTTOM_RIGHT, MOST_SIDE << 16 | MOST_SIDE);
        card.write(DP_WRITE_MASK, u32::MAX);
        Ok(())
    }

    pub fn fill(&mut self, card: &mut impl Card, to: &Surface, rect: Rect, colour: u32) -> Result<(), Refusal> {
        let place = self.place(to, &rect)?;
        if self.lost {
            return Err(Refusal::Engine);
        }
        self.room(card, ENTRIES)?;
        for (register, value) in [
            (DP_GUI_MASTER_CNTL, FILL), (DP_BRUSH_FRGD_CLR, colour), (DP_CNTL, RIGHTWARDS | DOWNWARDS),
            (DST_PITCH_OFFSET, place), (DST_Y_X, rect.y << 16 | rect.x), (DST_HEIGHT_WIDTH, rect.height << 16 | rect.width),
        ] {
            card.write(register, value);
        }
        self.counts.fills += 1;
        self.counts.pixels += u64::from(rect.width) * u64::from(rect.height);
        Ok(())
    }

    /// Copy `rect` of `from` to (`x`, `y`) of `to`. Within one surface the
    /// two may overlap.
    pub fn copy(&mut self, card: &mut impl Card, from: &Surface, rect: Rect, to: &Surface, (x, y): (u32, u32)) -> Result<(), Refusal> {
        let source = self.place(from, &rect)?;
        let place = self.place(to, &Rect { x, y, ..rect })?;
        let apart = from.offset + from.bytes() <= to.offset || to.offset + to.bytes() <= from.offset;
        if from != to && !apart {
            return Err(Refusal::Bounds);
        }
        if self.lost {
            return Err(Refusal::Engine);
        }
        // Begin at the edge the pixels move towards, so none is written
        // before it was read.
        let mut ways = RIGHTWARDS | DOWNWARDS;
        let (mut from_at, mut to_at) = ((rect.x, rect.y), (x, y));
        if from == to && x > rect.x {
            ways &= !RIGHTWARDS;
            (from_at.0, to_at.0) = (rect.x + rect.width - 1, x + rect.width - 1);
        }
        if from == to && y > rect.y {
            ways &= !DOWNWARDS;
            (from_at.1, to_at.1) = (rect.y + rect.height - 1, y + rect.height - 1);
        }
        self.room(card, ENTRIES)?;
        for (register, value) in [
            (DP_GUI_MASTER_CNTL, COPY), (DP_CNTL, ways), (SRC_PITCH_OFFSET, source), (DST_PITCH_OFFSET, place),
            (SRC_Y_X, from_at.1 << 16 | from_at.0), (DST_Y_X, to_at.1 << 16 | to_at.0),
            (DST_HEIGHT_WIDTH, rect.height << 16 | rect.width),
        ] {
            card.write(register, value);
        }
        self.counts.copies += 1;
        self.counts.pixels += u64::from(rect.width) * u64::from(rect.height);
        Ok(())
    }

    /// Fill and copy a few pixels, overlapping both ways, and look at them.
    fn prove(&mut self, card: &mut impl Card, on: Surface) -> bool {
        let before = self.counts;
        let right = self.prove_each(card, on).is_ok_and(|right| right);
        self.counts = Counts { resets: self.counts.resets, ..before };
        right
    }

    fn prove_each(&mut self, card: &mut impl Card, on: Surface) -> Result<bool, Refusal> {
        let (width, height) = PROOF;
        let at = |x: u32, y: u32| (on.offset / 4) as usize + (y * on.stride + x) as usize;
        let mut expected = [[0u32; PROOF.0 as usize]; PROOF.1 as usize];
        self.fill(card, &on, Rect { x: 0, y: 0, width, height }, 0xff12_3456)?;
        self.finish(card)?;
        for (y, row) in (0..).zip(&mut expected) {
            for (x, pixel) in (0..).zip(row) {
                if card.peek(at(x, y)) != 0xff12_3456 {
                    return Ok(false);
                }
                *pixel = (0xff00_0000 | x << 16 | y << 8) ^ 0x5a;
                card.poke(at(x, y), *pixel);
            }
        }
        self.publish(card);
        let size = (12, 9);
        for ((sx, sy), (dx, dy)) in [((0, 0), (3, 2)), ((4, 3), (1, 1)), ((2, 5), (4, 3)), ((4, 1), (0, 6))] {
            self.copy(card, &on, Rect { x: sx, y: sy, width: size.0, height: size.1 }, &on, (dx, dy))?;
            let was = expected;
            for y in 0..size.1 as usize {
                for x in 0..size.0 as usize {
                    expected[dy as usize + y][dx as usize + x] = was[sy as usize + y][sx as usize + x];
                }
            }
        }
        self.finish(card)?;
        Ok((0..).zip(&expected).all(|(y, row)| (0..).zip(row).all(|(x, &pixel)| card.peek(at(x, y)) == pixel)))
    }

    /// The engine stopped answering: reset it and have it prove itself in
    /// `scratch` again. False when it is given up.
    pub fn recover(&mut self, card: &mut impl Card, scratch: Surface) -> bool {
        if self.lost {
            return false;
        }
        self.counts.resets += 1;
        let again = self.counts.resets <= RESETS && self.check(&scratch).is_ok() && {
            let bits = match self.family {
                Family::Rage128 => 1,
                // The command processor's front end, the 2D and the
                // rendering engines and what is between them.
                Family::Rv100 => 0b111_1111,
            };
            let was = card.read(GEN_RESET_CNTL);
            card.write(GEN_RESET_CNTL, was | bits);
            card.read(GEN_RESET_CNTL);
            card.write(GEN_RESET_CNTL, was & !bits);
            card.read(GEN_RESET_CNTL);
            self.prepare(card).is_ok() && self.prove(card, scratch)
        };
        self.lost = !again;
        again
    }
}

/// The pixels a proof takes, across and down.
pub const PROOF: (u32, u32) = (16, 16);

/// Whether a card can hold and show a screen of this size: with `twice`, one
/// more of them beside it.
pub fn holds(family: Family, memory: u64, (width, height): (u32, u32), twice: bool) -> bool {
    let row = u64::from(width) * 4;
    width != 0 && height != 0 && width.is_multiple_of(8) && row.is_multiple_of(family.row_unit().into())
        && row <= family.longest_row().into()
        // The display's own counters: 11 bits of 8 pixels, 12 bits of rows.
        && width / 8 <= 0x7ff && height <= 0xfff
        && second(width, height) * (1 + u64::from(twice)) + TAIL <= memory
}

/// Where a second picture of this size begins behind the first.
pub const fn second(width: u32, height: u32) -> u64 {
    (width as u64 * 4 * height as u64).next_multiple_of(4096)
}

/// Show `size` from the memory's start in 32-bit pixels, and check that the
/// card holds what it was told. Only the picture's size is set, not the
/// clock of a real monitor's signal: this is for cards without one.
pub fn show(card: &mut impl Card, (width, height): (u32, u32)) -> bool {
    let general = card.read(CRTC_GEN_CNTL) & !(EXTENDED | CRTC_ON | 0x700);
    let (across, down, row) = ((width / 8 - 1) << 16 | (width / 8 + 19), (height - 1) << 16 | (height + 34), width / 8);
    card.write(CRTC_GEN_CNTL, general);
    for (register, value) in [(CRTC_H_TOTAL_DISP, across), (CRTC_V_TOTAL_DISP, down), (CRTC_OFFSET, 0), (CRTC_PITCH, row)] {
        card.write(register, value);
    }
    card.write(CRTC_GEN_CNTL, general | EXTENDED | CRTC_ON | PIXELS_32);
    let external = card.read(CRTC_EXT_CNTL);
    card.write(CRTC_EXT_CNTL, external & !DISPLAY_OFF | CRT_ON);
    shown(card) == Some((width, height))
}

/// The size [`show`] set, if it is still so.
pub fn shown(card: &mut impl Card) -> Option<(u32, u32)> {
    let general = card.read(CRTC_GEN_CNTL);
    let on = general & (EXTENDED | CRTC_ON | 0x700) == EXTENDED | CRTC_ON | PIXELS_32;
    let (width, height) = (((card.read(CRTC_H_TOTAL_DISP) >> 16) + 1) * 8, (card.read(CRTC_V_TOTAL_DISP) >> 16) + 1);
    (on && card.read(CRTC_OFFSET) == 0 && card.read(CRTC_PITCH) * 8 == width && card.read(CRTC_EXT_CNTL) & DISPLAY_OFF == 0)
        .then_some((width, height))
}

/// Show nothing.
pub fn blank(card: &mut impl Card) {
    let external = card.read(CRTC_EXT_CNTL);
    card.write(CRTC_EXT_CNTL, external | DISPLAY_OFF);
}

/// Have the card note each start of its vertical blank. It asks for an
/// interrupt with it, which the caller must have switched off in the card's
/// PCI command register.
pub fn watch_blank(card: &mut impl Card, on: bool) {
    card.write(GEN_INT_STATUS, VBLANK);
    let now = card.read(GEN_INT_CNTL);
    card.write(GEN_INT_CNTL, if on { now | VBLANK } else { now & !VBLANK });
}

/// Whether a vertical blank began since this was last true.
pub fn blanked(card: &mut impl Card) -> bool {
    let status = card.read(GEN_INT_STATUS);
    let began = status != u32::MAX && status & VBLANK != 0;
    if began {
        card.write(GEN_INT_STATUS, VBLANK);
    }
    began
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    const MEMORY: usize = 1 << 20;

    /// What a model of the card gets wrong.
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        /// The engine stops for good at this many commands.
        Hangs(u32),
        /// It stops, and a reset helps.
        HangsOnce(u32),
        /// It copies every overlap from the top left on.
        CopiesForwards,
        /// It ignores fills.
        NoFill,
        Gone,
    }

    /// The engine as the free drivers' sources describe it, working when the
    /// last register of a rectangle is written.
    struct Model {
        family: Family,
        registers: BTreeMap<u16, u32>,
        pixels: Vec<u32>,
        fault: Fault,
        done: u32,
        stuck: bool,
        writes: u32,
    }

    impl Model {
        fn new(family: Family, fault: Fault) -> Self {
            Self { family, registers: BTreeMap::new(), pixels: std::vec![0; MEMORY / 4], fault, done: 0, stuck: false, writes: 0 }
        }
        fn get(&self, register: u16) -> u32 {
            self.registers.get(&register).copied().unwrap_or(0)
        }
        fn surface(&self, value: u32) -> (usize, usize) {
            match self.family {
                Family::Rage128 => ((value & 0x1f_ffff) as usize * 8, (value >> 21 & 0x3ff) as usize * 8),
                Family::Rv100 => ((value & 0x3f_ffff) as usize * 256, (value >> 22 & 0xff) as usize * 16),
            }
        }
        fn run(&mut self) {
            self.done += 1;
            if matches!(self.fault, Fault::Hangs(n) | Fault::HangsOnce(n) if self.done > n) {
                self.stuck = true;
                return;
            }
            let (size, to, from) = (self.get(DST_HEIGHT_WIDTH), self.get(DST_Y_X), self.get(SRC_Y_X));
            let split = |v: u32| ((v & 0x3fff) as usize, (v >> 16 & 0x3fff) as usize);
            let ((width, height), (dx, dy), (sx, sy)) = (split(size), split(to), split(from));
            let (master, ways) = (self.get(DP_GUI_MASTER_CNTL), self.get(DP_CNTL));
            let (to, to_row) = self.surface(self.get(DST_PITCH_OFFSET));
            let (from, from_row) = self.surface(self.get(SRC_PITCH_OFFSET));
            assert_eq!(master >> 8 & 0xf, 6, "32-bit pixels");
            for j in 0..height {
                for i in 0..width {
                    let step = |at: usize, n: usize, on: bool| if on { at + n } else { at - n };
                    let (mut right, mut down) = (ways & 1 != 0, ways & 2 != 0);
                    let (mut dx, mut dy, mut sx, mut sy) = (dx, dy, sx, sy);
                    if self.fault == Fault::CopiesForwards {
                        if !right { dx -= width - 1; sx -= width - 1; }
                        if !down { dy -= height - 1; sy -= height - 1; }
                        (right, down) = (true, true);
                    }
                    let at = to + step(dy, j, down) * to_row + step(dx, i, right);
                    self.pixels[at] = match master >> 16 & 0xff {
                        0xcc => self.pixels[from + step(sy, j, down) * from_row + step(sx, i, right)],
                        0xf0 if self.fault == Fault::NoFill => continue,
                        0xf0 => self.get(DP_BRUSH_FRGD_CLR),
                        other => panic!("rop {other:#x}"),
                    };
                }
            }
        }
    }

    impl Card for Model {
        fn read(&mut self, register: u16) -> u32 {
            if self.fault == Fault::Gone {
                return u32::MAX;
            }
            match register {
                MEMORY_BYTES => MEMORY as u32,
                0x1740 | 0x0e40 => if self.stuck { BUSY } else { 64 },
                _ => self.get(register),
            }
        }
        fn write(&mut self, register: u16, value: u32) {
            self.writes += 1;
            if register == GEN_INT_STATUS {
                let left = self.get(register) & !value;
                self.registers.insert(register, left);
                return;
            }
            if register == GEN_RESET_CNTL && value != 0 && matches!(self.fault, Fault::HangsOnce(_)) {
                (self.stuck, self.fault) = (false, Fault::None);
            }
            self.registers.insert(register, value);
            if register == DST_HEIGHT_WIDTH && !self.stuck {
                self.run();
            }
        }
        fn peek(&mut self, word: usize) -> u32 {
            self.pixels[word]
        }
        fn poke(&mut self, word: usize, value: u32) {
            self.pixels[word] = value;
        }
    }

    const SCRATCH: Surface = Surface { offset: 512 << 10, stride: 64, width: 64, height: 64 };
    const SCREEN: Surface = Surface { offset: 0, stride: 128, width: 120, height: 100 };

    fn start(family: Family, fault: Fault) -> (Model, Result<Engine, Refusal>) {
        let mut card = Model::new(family, fault);
        let engine = Engine::start(&mut card, family, MEMORY as u64, SCRATCH);
        (card, engine)
    }

    #[test]
    fn both_families_fill_and_copy_as_a_cpu_would() {
        for family in [Family::Rage128, Family::Rv100] {
            let (mut card, engine) = start(family, Fault::None);
            let mut engine = engine.unwrap();
            assert_eq!(engine.counts, Counts::default());
            for (n, pixel) in card.pixels.iter_mut().enumerate() {
                *pixel = n as u32;
            }
            let mut expected = card.pixels.clone();
            let mut at = 7u32;
            let mut some = |below: u32| {
                at = at.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (at >> 8) % below
            };
            for n in 0..300 {
                let (width, height) = (1 + some(60), 1 + some(50));
                let rect = Rect { x: some(121 - width), y: some(101 - height), width, height };
                if n % 3 == 0 {
                    engine.fill(&mut card, &SCREEN, rect, n).unwrap();
                    for y in rect.y..rect.y + height {
                        for x in rect.x..rect.x + width {
                            expected[(y * 128 + x) as usize] = n;
                        }
                    }
                } else {
                    let (x, y) = (some(121 - width), some(101 - height));
                    engine.copy(&mut card, &SCREEN, rect, &SCREEN, (x, y)).unwrap();
                    let was = expected.clone();
                    for j in 0..height {
                        for i in 0..width {
                            expected[((y + j) * 128 + x + i) as usize] = was[((rect.y + j) * 128 + rect.x + i) as usize];
                        }
                    }
                }
                engine.finish(&mut card).unwrap();
                assert!(card.pixels == expected, "{family:?} step {n}");
            }
            assert_eq!((engine.counts.fills, engine.counts.copies), (100, 200));
        }
    }

    #[test]
    fn nothing_is_told_to_the_card_about_pixels_it_has_not_got() {
        for family in [Family::Rage128, Family::Rv100] {
            let (mut card, engine) = start(family, Fault::None);
            let mut engine = engine.unwrap();
            let before = card.writes;
            let whole = Rect { x: 0, y: 0, width: 120, height: 100 };
            for rect in [
                Rect { x: 1, ..whole }, Rect { y: 1, ..whole }, Rect { width: 0, ..whole }, Rect { height: 0, ..whole },
                Rect { x: u32::MAX, ..whole }, Rect { y: u32::MAX, width: 1, height: 1, x: 0 }, Rect { width: u32::MAX, ..whole },
            ] {
                assert_eq!(engine.fill(&mut card, &SCREEN, rect, 0), Err(Refusal::Bounds));
                assert_eq!(engine.copy(&mut card, &SCREEN, rect, &SCREEN, (0, 0)), Err(Refusal::Bounds));
            }
            assert_eq!(engine.copy(&mut card, &SCREEN, whole, &SCREEN, (1, 0)), Err(Refusal::Bounds));
            for bad in [
                Surface { offset: MEMORY as u64 - 4096, ..SCREEN }, Surface { offset: u64::MAX & !1023, ..SCREEN },
                Surface { offset: 4, ..SCREEN }, Surface { stride: 125, ..SCREEN }, Surface { stride: 112, ..SCREEN },
                Surface { stride: 16384, height: 1, ..SCREEN }, Surface { width: 0, ..SCREEN }, Surface { height: 0x4000, ..SCREEN },
            ] {
                assert_eq!(engine.fill(&mut card, &bad, Rect { x: 0, y: 0, width: 1, height: 1 }, 0), Err(Refusal::Bounds), "{bad:?}");
            }
            // Two that overlap without being the same have no safe order.
            let half = Surface { offset: 1024, ..SCREEN };
            assert_eq!(engine.copy(&mut card, &SCREEN, whole, &half, (0, 0)), Err(Refusal::Bounds));
            assert_eq!(card.writes, before);
        }
    }

    #[test]
    fn an_engine_that_does_not_do_as_told_is_never_used() {
        for family in [Family::Rage128, Family::Rv100] {
            for fault in [Fault::Hangs(0), Fault::Hangs(3), Fault::CopiesForwards, Fault::NoFill] {
                assert_eq!(start(family, fault).1.err(), Some(Refusal::Engine));
            }
            // A card that is gone says it has 4 GiB; its BAR says otherwise.
            assert_eq!(start(family, Fault::Gone).1.err(), Some(Refusal::Engine));
        }
    }

    #[test]
    fn a_stuck_engine_is_reset_and_one_that_stays_stuck_given_up() {
        for family in [Family::Rage128, Family::Rv100] {
            let one = Rect { x: 0, y: 0, width: 1, height: 1 };
            // The proof takes five commands.
            let (mut card, engine) = start(family, Fault::HangsOnce(5));
            let mut engine = engine.unwrap();
            engine.fill(&mut card, &SCREEN, one, 1).unwrap();
            assert_eq!(engine.finish(&mut card), Err(Refusal::Engine));
            assert!(engine.recover(&mut card, SCRATCH));
            engine.fill(&mut card, &SCREEN, one, 2).unwrap();
            engine.finish(&mut card).unwrap();
            assert_eq!((card.pixels[0], engine.counts.resets, engine.lost()), (2, 1, false));

            let (mut card, engine) = start(family, Fault::Hangs(5));
            let mut engine = engine.unwrap();
            engine.fill(&mut card, &SCREEN, one, 1).unwrap();
            assert!(!engine.recover(&mut card, SCRATCH) && engine.lost());
            let before = card.writes;
            assert_eq!(engine.fill(&mut card, &SCREEN, one, 1), Err(Refusal::Engine));
            assert_eq!(engine.copy(&mut card, &SCREEN, one, &SCREEN, (1, 1)), Err(Refusal::Engine));
            assert_eq!(engine.finish(&mut card), Err(Refusal::Engine));
            assert!(!engine.recover(&mut card, SCRATCH));
            assert_eq!(card.writes, before);
        }
    }

    #[test]
    fn sizes_are_those_the_card_can_count_and_hold() {
        use Family::*;
        let mib = |n: u64| n << 20;
        assert!(holds(Rage128, mib(16), (1280, 800), true));
        assert!(holds(Rage128, mib(16), (2560, 1440), false) && !holds(Rage128, mib(16), (2560, 1440), true));
        // 31.6 MiB: once in 32, twice in 64, and not in less.
        assert!(holds(Rage128, mib(64), (3840, 2160), true) && !holds(Rage128, mib(63), (3840, 2160), true));
        assert!(holds(Rage128, mib(32), (3840, 2160), false) && !holds(Rage128, mib(31), (3840, 2160), false));
        assert!(holds(Rage128, mib(128), (5120, 2880), true) && !holds(Rv100, mib(128), (5120, 2880), true));
        // 4320 rows are more than its counter holds.
        assert!(!holds(Rage128, mib(1024), (7680, 4320), false));
        assert!(!holds(Rage128, mib(16), (1366, 768), false));
        assert!(!holds(Rage128, mib(16), (0, 768), false));
    }

    #[test]
    fn a_size_is_set_read_back_and_switched_off() {
        let mut card = Model::new(Family::Rv100, Fault::None);
        assert_eq!(shown(&mut card), None);
        for size in [(640, 480), (1920, 1080), (3840, 2160)] {
            assert!(show(&mut card, size));
            assert_eq!(shown(&mut card), Some(size));
        }
        blank(&mut card);
        assert_eq!(shown(&mut card), None);
        assert!(show(&mut card, (800, 600)));
        assert!(!show(&mut Model::new(Family::Rv100, Fault::Gone), (800, 600)));
    }

    #[test]
    fn each_blank_is_seen_once() {
        let mut card = Model::new(Family::Rage128, Fault::None);
        watch_blank(&mut card, true);
        assert_eq!(card.get(GEN_INT_CNTL), 1);
        assert!(!blanked(&mut card));
        card.registers.insert(GEN_INT_STATUS, 1);
        assert!(blanked(&mut card) && !blanked(&mut card));
        watch_blank(&mut card, false);
        assert_eq!(card.get(GEN_INT_CNTL), 0);
        assert!(!blanked(&mut Model::new(Family::Rage128, Fault::Gone)));
    }
}
