//! What puts the desktop on its screens (ADR-0445).
//!
//! The desk says what changed; each screen that shows any of it has those
//! pixels painted at its own resolution, a small tile at a time, the pointer
//! over them, and then copied out. No buffer here is as large as a screen.
//! Where the adapter can (ADR-0466), a window that moves has its pixels moved
//! there, and what was painted is shown once in each of its refreshes. Boot
//! CPU only.

use core::cell::RefCell;
use core::mem::MaybeUninit;

use wolfos_model::comfort::{Edges, Filter, Ink};
use wolfos_model::power_policy::Light;
use wolfos_model::display_viewport::Area as PixelArea;
use wolfos_model::lens::{self, Glass, without};
use wolfos_model::paint::{self, Glyphs, Map, Painter};
use wolfos_model::screen_modes::SCREENS;
use wolfos_model::screen_setup::Turn;
use wolfos_model::{png, png_writer, screenshot};
use wolfos_model::typeset::Typesetter;

use crate::compositor::{Changes, Slide};
use crate::desktop_cursor::{self as cursor, Arrow};
use crate::desktop_screens::{Adapters, Frame};
use crate::serial;
use crate::wolfgpu_ati::Slid;
use crate::terminal_window::desk::{self, Desk, ScreenView};
use crate::user_app::{self, cycles};

/// A tile's pixels, and its width where the screen is wider: cache-sized
/// strips, so that a long change is painted a few rows of text at a time.
const TILE: usize = 1024 * 64;
const TILE_WIDTH: u32 = 1024;

/// All of it zero at boot, so it takes no room in the kernel's file.
struct Memory {
    tile: [u32; TILE],
    slots: [Option<paint::Slot>; paint::SLOTS],
    samples: [u16; paint::SAMPLES],
    pool: [u8; paint::POOL],
    arrows: [Arrow; SCREENS],
    large_arrows: [Arrow; SCREENS],
    type_setter: Typesetter,
    land: [paint::shape::Column; paint::shape::COLUMNS],
}

static mut MEMORY: Memory = Memory {
    tile: [0; TILE],
    slots: [None; paint::SLOTS],
    samples: [0; paint::SAMPLES],
    pool: [0; paint::POOL],
    arrows: [const { Arrow::new() }; SCREENS],
    large_arrows: [const { Arrow::new() }; SCREENS],
    type_setter: Typesetter::new(),
    land: [paint::shape::Column::NONE; paint::shape::COLUMNS],
};

/// What a PNG picture is packed in, for the widest one the viewer reads.
struct Packing {
    work: png_writer::Work,
    above: [u8; 3 * png::MAX_SIDE as usize],
}

static mut PACKING: Packing = Packing { work: png_writer::Work::EMPTY, above: [0; 3 * png::MAX_SIDE as usize] };

/// How often the desktop changed on the screens, and the cycles that took,
/// until the changes were painted.
static mut PAINTED: (u64, u64) = (0, 0);
/// The clock's ticks and the cycles when the desktop began to be shown.
static mut BEGAN: (u64, u64) = (0, 0);


/// The changes shown, and the microseconds that took: by the clock's ticks,
/// as many cycles as there were to each.
pub fn painted() -> (u64, u64) {
    // SAFETY: boot CPU only, as all of this file.
    let ((count, spent), (ticks, from)) = unsafe { (PAINTED, BEGAN) };
    let per_tick = cycles().saturating_sub(from) / user_app::ticks().saturating_sub(ticks).max(1);
    let micros = spent / (per_tick * u64::from(user_app::TICK_HZ) / 1_000_000).max(1);
    (count, micros)
}

/// One screen: where its pixels go and which part of the canvas it shows.
#[derive(Clone, Copy)]
struct Output {
    frame: Frame,
    on: ScreenView,
    /// Whether that is without the magnifier.
    plain: bool,
    /// The part of it under the magnifier's glass.
    glass: Option<Glass>,
}

impl Output {
    fn map(&self) -> Map {
        Map::new(self.on.view, self.on.left, self.on.top)
    }
}

fn glass_map(glass: &Glass) -> Map {
    Map::new(glass.view, glass.left, glass.top)
}

/// The screens the desktop is shown on.
pub struct Shown<'a> {
    adapters: &'a RefCell<Adapters>,
    outputs: [Option<Output>; SCREENS],
    /// Whose pixels were lost, and have to be painted again.
    broken: [bool; SCREENS],
    /// Dimmed and dark screens save power (ADR-0487).
    light: Light,
    /// The canvas the screens share.
    canvas: (u32, u32),
    /// The arrow's tip, in desktop units.
    pointer: (u32, u32),
    /// The arrow's size, in percent.
    size: u16,
    ink: Ink,
    /// What is done to the colours.
    filter: Filter,
    /// How letters are smoothed on a screen that is not turned.
    edges: Edges,
    /// Whether the arrow is drawn: only with a working mouse.
    pub arrow: bool,
    tile: &'static mut [u32],
    glyphs: &'static RefCell<Glyphs<'static>>,
    arrows: &'static mut [Arrow; SCREENS],
    /// The arrow in the glass.
    large_arrows: &'static mut [Arrow; SCREENS],
}

impl desk::Output for Shown<'_> {
    // Its own frame, so the session loop that calls it stays small.
    #[inline(never)]
    fn show(&mut self, desk: &Desk<'_>, changes: &Changes) {
        let start = cycles();
        // First, while the screens show what they did.
        let (_, (filter, edges)) = desk.looks();
        let filtered = (filter, edges) != (self.filter, self.edges);
        (self.filter, self.edges) = (filter, edges);
        let (any, panned) = self.follow(desk);
        let began = any.then(user_app::ticks);
        if let Some(slide) = changes.slide {
            self.slide(desk, slide, if any { [true; SCREENS] } else { panned });
        }
        self.move_arrow(desk);
        for change in changes.iter().filter(|_| !filtered) {
            self.repaint(desk, (change.x, change.y, change.width, change.height));
        }
        if filtered {
            // Every pixel is another.
            self.repaint(desk, (0, 0, self.canvas.0, self.canvas.1));
        }
        self.present(desk);
        // SAFETY: boot CPU only, as all of this file.
        unsafe {
            PAINTED = (PAINTED.0 + 1, PAINTED.1 + (cycles() - start));
        }
        // How long all of it took, where the screens changed, by a clock of
        // 100 ticks a second.
        if let Some(from) = began {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_DRAWN areas={} ms={}\n", changes.iter().count(), (user_app::ticks() - from) * 10));
        }
    }
}

/// The smoothed glyphs and the fonts, for the screens and for the programs'
/// windows: whoever draws borrows them for that long.
static mut GLYPHS: MaybeUninit<RefCell<Glyphs<'static>>> = MaybeUninit::uninit();

impl<'a> Shown<'a> {
    /// Nothing is shown until the desk says what to. Called once. `fonts`
    /// are for the characters without a design of WolfOS's own.
    pub fn new(adapters: &'a RefCell<Adapters>, fonts: Option<&'static [u8]>) -> Self {
        // SAFETY: boot CPU only, as all of this file.
        unsafe { BEGAN = (user_app::ticks(), cycles()) };
        // SAFETY: boot CPU only, called once; nothing else names MEMORY.
        let memory = unsafe { &mut *(&raw mut MEMORY) };
        let mut glyphs = Glyphs::new(&mut memory.slots, &mut memory.samples, &mut memory.pool);
        let count = fonts.map_or(0, |file| memory.type_setter.load(file));
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_FONTS count={count} bytes={}\n", fonts.map_or(0, <[u8]>::len)));
        glyphs.type_setter = Some(&mut memory.type_setter);
        glyphs.land = Some(&mut memory.land);
        // SAFETY: as above, for GLYPHS.
        let glyphs = unsafe { (*(&raw mut GLYPHS)).write(RefCell::new(glyphs)) };
        Self {
            adapters,
            outputs: [None; SCREENS],
            broken: [false; SCREENS],
            light: Light::On,
            canvas: (0, 0),
            pointer: (0, 0),
            size: 100,
            ink: Ink::White,
            filter: Filter::Plain,
            edges: Edges::Grey,
            arrow: false,
            tile: &mut memory.tile,
            glyphs,
            arrows: &mut memory.arrows,
            large_arrows: &mut memory.large_arrows,
        }
    }

    /// What programs' text is set with too.
    pub fn glyphs(&self) -> &'static RefCell<Glyphs<'static>> {
        self.glyphs
    }

    /// Show what was painted, on each screen that has it wait for a refresh.
    /// Whether something still waits for a refresh.
    pub fn present(&mut self, desk: &Desk<'_>) -> bool {
        let mut waits = false;
        for n in 0..SCREENS {
            if core::mem::take(&mut self.broken[n]) | !self.adapters.borrow_mut().present(n, user_app::ticks()) {
                self.paint_again(desk, n);
            }
            waits |= self.adapters.borrow().waits(n);
        }
        waits
    }

    /// Light the screens, dim them, or have them dark: then nothing is
    /// painted, and an adapter that can sends no picture.
    #[inline(never)]
    pub fn set_light(&mut self, desk: &Desk<'_>, light: Light) {
        if light == self.light {
            return;
        }
        self.light = light;
        self.adapters.borrow_mut().light(light != Light::Dark);
        for n in 0..SCREENS {
            if light != Light::Dark {
                self.paint_again(desk, n);
            } else if self.outputs[n].is_some() && let Some(frame) = { let frame = self.adapters.borrow().frame(n); frame } {
                frame.clear();
                self.adapters.borrow_mut().touch(n, PixelArea { x: 0, y: 0, width: frame.width, height: frame.height }, user_app::ticks());
            }
        }
        self.present(desk);
    }

    /// Whether the screens can be had to show something again after a sleep.
    #[cfg(protected_desktop)]
    pub fn returns(&self) -> bool {
        self.adapters.borrow().returns()
    }

    /// The machine slept: the adapters forgot what they showed. False if one
    /// does not show it again.
    #[cfg(protected_desktop)]
    #[inline(never)]
    pub fn wake(&mut self, desk: &Desk<'_>) -> bool {
        self.light = Light::On;
        let back = self.adapters.borrow_mut().wake();
        for n in 0..SCREENS {
            self.paint_again(desk, n);
        }
        self.move_arrow(desk);
        self.present(desk);
        back
    }

    /// Paint all of a screen, whose pixels were lost.
    #[inline(never)]
    fn paint_again(&mut self, desk: &Desk<'_>, n: usize) {
        let frame = self.adapters.borrow().frame(n);
        let (Some(output), Some(frame)) = (self.outputs[n].as_mut(), frame) else { return };
        output.frame = frame;
        let output = *output;
        if output.on.inset != (0, 0) {
            frame.clear();
            self.adapters.borrow_mut().touch(n, PixelArea { x: 0, y: 0, width: frame.width, height: frame.height }, user_app::ticks());
        }
        self.paint_plain(desk, n, &output, output.on.view.physical());
        if let Some(glass) = output.glass {
            self.paint_glass(desk, n, &output, glass.view.physical());
        }
    }

    /// Have a window's pixels where it moved to: moved by the screen's
    /// adapter if it can, painted there if not.
    #[inline(never)]
    fn slide(&mut self, desk: &Desk<'_>, slide: Slide, painted: [bool; SCREENS]) {
        let Some(to) = slide.to(desk.canvas()) else { return };
        let to = (to.x, to.y, to.width, to.height);
        for n in 0..SCREENS {
            let Some(output) = self.outputs[n] else { continue };
            let Some(area) = output.map().area(to.0 as i32, to.1 as i32, to.2, to.3) else { continue };
            // A painted screen shows the window where it is by now.
            let from = output.map().area(slide.from.x as i32, slide.from.y as i32, slide.from.width, slide.from.height);
            let moved = from.filter(|_| !painted[n]).and_then(|from| self.shift(n, &output, from, slide.by));
            for rest in without(area, moved) {
                self.paint_plain(desk, n, &output, rest);
            }
            if let Some(area) = output.glass.and_then(|glass| glass_map(&glass).area(to.0 as i32, to.1 as i32, to.2, to.3)) {
                self.paint_glass(desk, n, &output, area);
            }
            // The arrow went along, and what it stood on now may be gone.
            if moved.is_some() && let Some((x, y, width, height)) = self.arrow_area() {
                let by = slide.by;
                for (x, y) in [(x as i32, y as i32), (x as i32 + by.0, y as i32 + by.1)] {
                    if let Some(area) = output.map().area(x, y, width, height) {
                        self.paint_plain(desk, n, &output, area);
                    }
                }
            }
        }
    }

    /// Have a screen show another part of the canvas at the same scale, `by`
    /// units from the one it showed: what it still shows is moved by its
    /// adapter if that can, the arrow with it.
    #[inline(never)]
    fn pan(&mut self, desk: &Desk<'_>, n: usize, by: (i32, i32)) {
        let Some(output) = self.outputs[n] else { return };
        let all = output.on.view.physical();
        let moved = self.shift(n, &output, all, by);
        for rest in without(all, moved) {
            self.paint_plain(desk, n, &output, rest);
        }
    }

    /// Have a screen's adapter move pixels `by` units of the canvas: where
    /// they are then, if it could.
    fn shift(&mut self, n: usize, output: &Output, from: PixelArea, by: (i32, i32)) -> Option<PixelArea> {
        let ScreenView { view, turn, inset, .. } = output.on;
        // Only a move by whole pixels leaves each of them as it was.
        let whole = |by: i32| {
            let hundredths = i64::from(by) * i64::from(view.percent());
            (hundredths % 100 == 0).then_some((hundredths / 100) as i32)
        };
        let (dx, dy) = (whole(by.0)?, whole(by.1)?);
        if turn != Turn::None || inset != (0, 0) || output.glass.is_some() || self.light == Light::Dark {
            return None;
        }
        let (width, height) = (output.frame.width as i32, output.frame.height as i32);
        let (left, top) = ((from.x as i32 + dx).max(0), (from.y as i32 + dy).max(0));
        let (right, bottom) = (((from.x + from.width) as i32 + dx).min(width), ((from.y + from.height) as i32 + dy).min(height));
        if left >= right || top >= bottom {
            return None;
        }
        let to = PixelArea { x: left as u32, y: top as u32, width: (right - left) as u32, height: (bottom - top) as u32 };
        let from = PixelArea { x: (left - dx) as u32, y: (top - dy) as u32, ..to };
        let mut adapters = self.adapters.borrow_mut();
        match adapters.slide(n, from, (to.x, to.y)) {
            Ok(()) => {
                adapters.touch(n, to, user_app::ticks());
                Some(to)
            }
            Err(Slid::Not) => None,
            Err(Slid::Broken) => {
                self.broken[n] = true;
                None
            }
        }
    }

    /// Paint one area of the canvas wherever it is shown.
    fn repaint(&mut self, desk: &Desk<'_>, (x, y, width, height): cursor::Area) {
        for n in 0..SCREENS {
            let Some(output) = self.outputs[n] else { continue };
            if let Some(area) = output.map().area(x as i32, y as i32, width, height) {
                self.paint_plain(desk, n, &output, area);
            }
            if let Some(area) = output.glass.and_then(|glass| glass_map(&glass).area(x as i32, y as i32, width, height)) {
                self.paint_glass(desk, n, &output, area);
            }
        }
    }

    /// Paint pixels of a screen, but for those its glass covers.
    fn paint_plain(&mut self, desk: &Desk<'_>, n: usize, output: &Output, area: PixelArea) {
        if self.light == Light::Dark {
            return;
        }
        let map = output.map();
        let tip = self.arrow.then(|| (map.x(self.pointer.0 as i32), map.y(self.pointer.1 as i32)));
        for area in without(area, output.glass.map(|glass| glass.area)) {
            tiles(area, |tile| {
                let pixels = &mut self.tile[..(tile.width * tile.height) as usize];
                let glyphs = &mut *self.glyphs.borrow_mut();
                // Programs' windows are drawn with these too, for any screen.
                glyphs.edges = self.edges.turned(output.on.turn);
                if let Some(mut painter) = Painter::new(pixels, map, tile, glyphs) {
                    desk.paint(&mut painter);
                }
                glyphs.edges = Edges::Grey;
                if let Some(tip) = tip {
                    self.arrows[n].draw(pixels, (tile.x as i32, tile.y as i32), tile.width, tip);
                }
                self.filter.apply(pixels);
                shade(pixels, self.light);
                output.frame.copy(pixels, tile, output.on);
            });
            self.touched(n, output, area);
        }
    }

    /// Paint pixels of a screen's glass, counted from its corner.
    #[inline(never)]
    fn paint_glass(&mut self, desk: &Desk<'_>, n: usize, output: &Output, area: PixelArea) {
        let Some(glass) = output.glass.filter(|_| self.light != Light::Dark) else { return };
        let map = glass_map(&glass);
        let tip = self.arrow.then(|| (map.x(self.pointer.0 as i32), map.y(self.pointer.1 as i32)));
        let (rim, colour) = (lens::rim(output.on.view.percent()), desk.rim_colour());
        let PixelArea { width, height, .. } = glass.area;
        tiles(area, |tile| {
            let pixels = &mut self.tile[..(tile.width * tile.height) as usize];
            let glyphs = &mut *self.glyphs.borrow_mut();
            glyphs.edges = self.edges.turned(output.on.turn);
            if let Some(mut painter) = Painter::new(pixels, map, tile, glyphs) {
                desk.paint(&mut painter);
            }
            glyphs.edges = Edges::Grey;
            if let Some(tip) = tip {
                self.large_arrows[n].draw(pixels, (tile.x as i32, tile.y as i32), tile.width, tip);
            }
            for (y, line) in (tile.y..).zip(pixels.chunks_exact_mut(tile.width as usize)) {
                let all = y < rim || y >= height - rim;
                for (x, pixel) in (tile.x..).zip(line) {
                    if all || x < rim || x >= width - rim {
                        *pixel = colour;
                    }
                }
            }
            self.filter.apply(pixels);
            shade(pixels, self.light);
            output.frame.copy(pixels, PixelArea { x: glass.area.x + tile.x, y: glass.area.y + tile.y, ..tile }, output.on);
        });
        self.touched(n, output, PixelArea { x: glass.area.x + area.x, y: glass.area.y + area.y, ..area });
    }

    /// These pixels of a screen's picture were painted.
    fn touched(&self, n: usize, output: &Output, area: PixelArea) {
        let area = output.on.turn.placed((output.frame.width, output.frame.height), output.on.inset, area);
        self.adapters.borrow_mut().touch(n, area, user_app::ticks());
    }

    /// Have each screen's glass where the desk says and paint what that
    /// changes.
    fn move_glass(&mut self, desk: &Desk<'_>) {
        for n in 0..SCREENS {
            let glass = desk.glass(n);
            let Some(output) = self.outputs[n].as_mut() else { continue };
            let before = core::mem::replace(&mut output.glass, glass);
            if before == glass {
                continue;
            }
            let output = *output;
            if let Some(glass) = glass {
                if before.map(|before| before.view.percent()) != Some(glass.view.percent()) {
                    self.shape_large(n);
                }
                self.paint_glass(desk, n, &output, glass.view.physical());
            }
            if let Some(before) = before {
                self.paint_plain(desk, n, &output, before.area);
            }
        }
    }

    fn shape_large(&mut self, n: usize) {
        if let Some(glass) = self.outputs[n].and_then(|output| output.glass) {
            self.large_arrows[n].shape(glass.view.percent(), self.size, self.ink);
        }
    }

    /// Follow a change of a screen or of an interface scale, before
    /// anything laid out for it is shown. Whether there was any, and which
    /// screens now show another part at the same scale, already painted.
    fn follow(&mut self, desk: &Desk<'_>) -> (bool, [bool; SCREENS]) {
        let mut pans = [None; SCREENS];
        let adapters = self.adapters.borrow();
        let views: [_; SCREENS] = core::array::from_fn(|n| desk.seen_view(n));
        let (mut any, mut cleared) = (false, [false; SCREENS]);
        let ((size, ink), _) = desk.looks();
        if (size, ink) != (self.size, self.ink) {
            (self.size, self.ink) = (size, ink);
            for (output, arrow) in self.outputs.iter().zip(self.arrows.iter_mut()) {
                if let Some(output) = output {
                    arrow.shape(output.on.view.percent(), size, ink);
                }
            }
            (0..SCREENS).for_each(|n| self.shape_large(n));
            any = true;
        }
        for (n, (view, output)) in views.into_iter().zip(self.outputs.iter_mut()).enumerate() {
            let now = view.zip(adapters.frame(n)).map(|(on, frame)| Output { frame, on, plain: desk.screen_view(n) == Some(on), glass: None });
            let same = match (&now, &*output) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.on == b.on && a.frame.pixels == b.frame.pixels
                        && (a.frame.width, a.frame.height) == (b.frame.width, b.frame.height)
                }
                _ => false,
            };
            if same {
                continue;
            }
            // The magnifier alone changes what of the canvas is seen, not
            // how the screen stands.
            if let (Some(now), Some(before)) = (&now, output.as_mut())
                && !(now.plain && before.plain)
                && (now.on.turn, now.on.inset) == (before.on.turn, before.on.inset)
                && now.frame.pixels == before.frame.pixels
                && (now.frame.width, now.frame.height) == (before.frame.width, before.frame.height)
            {
                if now.on.view.percent() == before.on.view.percent() {
                    pans[n] = Some((before.on.left - now.on.left, before.on.top - now.on.top));
                } else {
                    self.arrows[n].shape(now.on.view.percent(), size, ink);
                }
                *before = *now;
                continue;
            }
            any = true;
            *output = now;
            let Some(Output { frame, on: ScreenView { view, left, top, turn, inset }, .. }) = now else {
                serial::write_fmt(format_args!("WOLFOS_DESKTOP_SCREEN screen={} size=off\n", n + 1));
                continue;
            };
            if inset != (0, 0) {
                frame.clear();
                cleared[n] = true;
            }
            self.arrows[n].shape(view.percent(), size, ink);
            let (width, height) = view.logical_size();
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_SCREEN screen={} size={}x{} logical={width}x{height} left={left} percent={}{}\n",
                n + 1, frame.width, frame.height, view.percent(), Stands(top, turn, inset),
            ));
            if n == 0 {
                let (tx, ty, _, _) = desk.window(desk::TERMINAL_ID).unwrap_or((0, 0, 0, 0));
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_SCALE percent={} logical={width}x{height} shown={} terminal={tx},{ty}\n",
                    desk.scale(), view.percent(),
                ));
            }
        }
        drop(adapters);
        for n in (0..SCREENS).filter(|&n| cleared[n]) {
            let mut adapters = self.adapters.borrow_mut();
            if let Some(Frame { width, height, .. }) = adapters.frame(n) {
                adapters.touch(n, PixelArea { x: 0, y: 0, width, height }, user_app::ticks());
            }
        }
        if any {
            self.canvas = desk.canvas();
            let (x, y) = desk.pointer_at();
            self.pointer = (x as u32, y as u32);
        }
        for (n, by) in pans.into_iter().enumerate() {
            if let Some(by) = by {
                self.pan(desk, n, by);
            }
        }
        (any, pans.map(|pan| pan.is_some()))
    }

    fn arrow_area(&self) -> Option<cursor::Area> {
        let (width, height) = self.canvas;
        self.arrow.then(|| cursor::area(self.pointer.0, self.pointer.1, width, height, self.size)).flatten()
            .map(|area| cursor::reach(area, width, height))
    }

    /// Put the arrow where the desk has the pointer, repainting where it was
    /// and where it is.
    #[inline(never)]
    pub fn move_arrow(&mut self, desk: &Desk<'_>) {
        let (x, y) = desk.pointer_at();
        let to = (x as u32, y as u32);
        if !self.arrow || to == self.pointer {
            self.move_glass(desk);
            return;
        }
        let before = self.arrow_area();
        self.pointer = to;
        let after = self.arrow_area();
        self.move_glass(desk);
        match (before, after) {
            (Some(a), Some(b)) if cursor::overlap(a, b) => self.repaint(desk, cursor::union(a, b)),
            _ => {
                for area in [before, after].into_iter().flatten() {
                    self.repaint(desk, area);
                }
            }
        }
    }

    /// Write the pixels of `area` of a screen that shows the canvas as `map`
    /// says into `out`, without the pointer: the picture's size and the
    /// file's length, or none if it does not fit.
    #[inline(never)]
    pub fn picture(&mut self, desk: &Desk<'_>, (map, area): (Map, PixelArea), bmp: bool, out: &mut [u8]) -> Option<(u32, u32, usize)> {
        let PixelArea { width, height, .. } = area;
        if bmp {
            let plan = screenshot::plan(width, height, out.len())?;
            screenshot::start(&plan, out)?;
            self.lines(desk, map, area, |y, line| screenshot::row(&plan, y, line, out).is_some())?;
            return Some((plan.width, plan.height, plan.bytes));
        }
        // SAFETY: boot CPU only, and nothing else names PACKING.
        let Packing { work, above } = unsafe { &mut *(&raw mut PACKING) };
        let mut writer = png_writer::Writer::new(width, height, work, above, out)?;
        self.lines(desk, map, area, |_, line| writer.row(line))?;
        Some((width, height, writer.finish()?))
    }

    /// Paint `area` strip by strip and give each of its rows to `each`,
    /// until that is false: then none.
    fn lines(&mut self, desk: &Desk<'_>, map: Map, area: PixelArea, mut each: impl FnMut(u32, &[u32]) -> bool) -> Option<()> {
        let rows = (TILE as u32).checked_div(area.width)?.max(1);
        for y in (0..area.height).step_by(rows as usize) {
            let strip = PixelArea { y: area.y + y, height: rows.min(area.height - y), ..area };
            let pixels = self.tile.get_mut(..(area.width * strip.height) as usize)?;
            desk.paint(&mut Painter::new(pixels, map, strip, &mut self.glyphs.borrow_mut())?);
            for (row, line) in (y..).zip(pixels.chunks_exact(area.width as usize)) {
                each(row, line).then_some(())?;
            }
        }
        Some(())
    }
}

/// What is out of the ordinary in how a screen stands, for the log.
struct Stands(i32, Turn, (u32, u32));

impl core::fmt::Display for Stands {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 != 0 {
            write!(f, " top={}", self.0)?;
        }
        if self.1 != Turn::None {
            write!(f, " turn={}", self.1.name())?;
        }
        if self.2 != (0, 0) {
            write!(f, " inset={}x{}", self.2.0, self.2.1)?;
        }
        Ok(())
    }
}

/// A dimmed screen shows a quarter of the light.
fn shade(pixels: &mut [u32], light: Light) {
    if light == Light::Dim {
        for pixel in pixels {
            *pixel = *pixel >> 2 & 0x3f3f3f;
        }
    }
}

/// The tiles `area` is painted in.
fn tiles(area: PixelArea, mut each: impl FnMut(PixelArea)) {
    let height = (TILE / TILE_WIDTH as usize) as u32;
    for y in (area.y..area.y + area.height).step_by(height as usize) {
        for x in (area.x..area.x + area.width).step_by(TILE_WIDTH as usize) {
            each(PixelArea {
                x, y, width: TILE_WIDTH.min(area.x + area.width - x), height: height.min(area.y + area.height - y),
            });
            // A whole screen may take longer than what a sound device holds.
            #[cfg(desktop_device)]
            crate::desktop_session::keep_sounding();
        }
    }
}

impl Frame {
    /// Blacken what a smaller picture leaves around it.
    fn clear(&self) {
        for row in 0..self.height as usize {
            for column in 0..self.width as usize {
                // SAFETY: within the frame, whose address and extent were
                // checked when it was mapped.
                unsafe { self.pixels.add(row * self.stride + column).write_volatile(0) };
            }
        }
    }

    /// Put a tile's pixels on the screen, which may stand turned.
    fn copy(&self, pixels: &[u32], tile: PixelArea, on: ScreenView) {
        let (width, height) = on.turn.facing((self.width, self.height));
        let (right, bottom) = (on.inset.0 + tile.x + tile.width, on.inset.1 + tile.y + tile.height);
        if right > width || bottom > height {
            return;
        }
        if on.turn != Turn::None || on.inset != (0, 0) {
            let steps = on.turn.steps((self.width, self.height), self.stride, on.inset);
            let mut line = steps.start as isize + tile.x as isize * steps.across + tile.y as isize * steps.down;
            let order = self.order;
            for row in pixels.chunks_exact(tile.width as usize) {
                let mut at = line;
                for &pixel in row {
                    // SAFETY: the tile lies within the turned screen, checked
                    // above, and `steps` keeps such places within the frame.
                    unsafe { self.pixels.offset(at).write_volatile(order.put(pixel)) };
                    at += steps.across;
                }
                line += steps.down;
            }
            return;
        }
        let order = self.order;
        for (row, line) in pixels.chunks_exact(tile.width as usize).enumerate() {
            // SAFETY: the frame's address and extent were checked when it was
            // mapped, and the tile lies within it.
            let mut to = unsafe { self.pixels.add((tile.y as usize + row) * self.stride + tile.x as usize) };
            // Two at a time where the address allows it: each store may be a
            // transfer to the adapter of its own.
            let (first, rest) = line.split_at(usize::from(to as usize % 8 != 0).min(line.len()));
            let pairs = rest.chunks_exact(2);
            let last = pairs.remainder();
            // SAFETY: as many pixels as `line` holds, from the same place.
            unsafe {
                for &pixel in first {
                    to.write_volatile(order.put(pixel));
                    to = to.add(1);
                }
                for pair in pairs {
                    to.cast::<u64>().write_volatile(u64::from(order.put(pair[0])) | u64::from(order.put(pair[1])) << 32);
                    to = to.add(2);
                }
                for &pixel in last {
                    to.write_volatile(order.put(pixel));
                }
            }
        }
    }
}
