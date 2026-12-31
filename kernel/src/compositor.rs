//! WolfDisplay reference compositor.
//!
//! Stacks up to `N` windows, bottom to top, over a background colour and
//! repaints only what changed. Each window is a premultiplied 0xAARRGGBB
//! image copied 1:1, pixel for pixel what the WolfGFX reference
//! rasterizer draws for the same quad (the host tests compare the two):
//! opaque windows replace what is under them, the others are blended with
//! source-over. A window that is opaque and covers the whole repaint area
//! hides everything under it, so those windows are skipped.
//!
//! The contract the tests hold it to: after any sequence of changes,
//! repainting only the damaged area gives exactly the same pixels as
//! repainting the whole screen.
//!
//! This is a CPU reference for the desktop, not a GPU path or a window
//! system: there is no client protocol here. Windows added with
//! `add_editable` can be redrawn in place with `edit`.

#[cfg(test)]
#[path = "gfx_raster.rs"]
pub mod gfx_raster;
#[cfg(not(test))]
use crate::gfx_raster;

use gfx_raster::Rect;
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::paint::detailed;
#[cfg(not(wolfos_desktop))]
use gfx_raster::{Blend, Image, Surface};

/// The largest screen, across and down: room for two of the desktop's widest
/// canvases side by side. [`Compositor::compose`] draws only on what the
/// rasterizer takes, which is less; painted windows need no rasterizer.
pub const MAX_SPAN: u32 = 1 << 15;
/// No corner of a window with a margin is rounder than this.
#[cfg(any(test, wolfos_desktop))]
pub const CORNER: i64 = 10;
/// Window positions stay within this many pixels of the screen origin, so
/// that no corner overflows.
pub const MAX_OFFSET: i32 = MAX_SPAN as i32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidScreen,
    InvalidImage,
    Position,
    ZeroId,
    DuplicateId,
    UnknownId,
    Full,
    /// The window was added read-only. Only the flavors that edit or
    /// resize windows report it.
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke", wolfos_desktop))]
    NotEditable,
    #[cfg(not(wolfos_desktop))]
    WrongTarget,
    #[cfg(not(wolfos_desktop))]
    Draw(gfx_raster::Error),
    /// A hidden window can't take the focus.
    #[cfg(any(test, wolfos_desktop))]
    Hidden,
}

/// A window's image: lent for the compositor's lifetime, either read-only
/// or handed over so its owner can change it through [`Compositor::edit`].
enum Pixels<'a> {
    #[cfg(any(test, feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
    Shared(&'a [u32]),
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke", wolfos_desktop))]
    Editable(&'a mut [u32]),
    /// No image: whoever shows the desktop draws the window at the screen's
    /// own resolution (ADR-0445). Always opaque.
    #[cfg(any(test, wolfos_desktop))]
    Painted,
}

impl Pixels<'_> {
    fn get(&self) -> &[u32] {
        match self {
            #[cfg(any(test, feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
            Pixels::Shared(pixels) => pixels,
            #[cfg(any(test, feature = "ps2-desktop-terminal-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke", wolfos_desktop))]
            Pixels::Editable(pixels) => pixels,
            #[cfg(any(test, wolfos_desktop))]
            Pixels::Painted => &[],
        }
    }

    /// The image, if its owner handed it over to be changed.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    fn editable(&mut self) -> Option<&mut [u32]> {
        match self {
            #[cfg(any(test, feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
            Pixels::Shared(_) => None,
            Pixels::Editable(pixels) => Some(pixels),
            #[cfg(any(test, wolfos_desktop))]
            Pixels::Painted => None,
        }
    }
}

struct Window<'a> {
    id: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    pixels: Pixels<'a>,
    /// The image's pixels to a hundred units of the window (ADR-0457).
    #[cfg(any(test, wolfos_desktop))]
    detail: u16,
    /// How far its shadow reaches past it.
    #[cfg(any(test, wolfos_desktop))]
    margin: u32,
    /// It is only seen: the pointer goes through it.
    #[cfg(any(test, wolfos_desktop))]
    airy: bool,
    opaque: bool,
    /// A hidden window keeps its place in the stack and its image but is
    /// neither drawn nor hit.
    hidden: bool,
}

/// Screen-space area, which may hang off any edge of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Area {
    fn of(window: &Window<'_>) -> Self {
        Self {
            x0: window.x as i64,
            y0: window.y as i64,
            x1: window.x as i64 + window.width as i64,
            y1: window.y as i64 + window.height as i64,
        }
    }

    /// What a window that is there, comes or goes changes: with its shadow.
    fn seen(window: &Window<'_>) -> Self {
        #[cfg(any(test, wolfos_desktop))]
        return Self::of(window).grown(window.margin.into());
        #[cfg(not(any(test, wolfos_desktop)))]
        Self::of(window)
    }

    /// This and as much around it.
    #[cfg(any(test, wolfos_desktop))]
    fn grown(self, by: i64) -> Self {
        Self { x0: self.x0 - by, y0: self.y0 - by, x1: self.x1 + by, y1: self.y1 + by }
    }

    fn empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    fn union(self, other: Self) -> Self {
        if self.empty() {
            return other;
        }
        if other.empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[cfg(not(wolfos_desktop))]
    fn contains(self, other: Self) -> bool {
        self.x0 <= other.x0 && self.y0 <= other.y0 && self.x1 >= other.x1 && self.y1 >= other.y1
    }

    #[cfg(any(test, wolfos_desktop))]
    fn from(r: Rect) -> Self {
        let (x0, y0) = (i64::from(r.x), i64::from(r.y));
        Self { x0, y0, x1: x0 + i64::from(r.width), y1: y0 + i64::from(r.height) }
    }

    #[cfg(any(test, wolfos_desktop))]
    fn by(self, (dx, dy): (i64, i64)) -> Self {
        Self { x0: self.x0 + dx, y0: self.y0 + dy, x1: self.x1 + dx, y1: self.y1 + dy }
    }

    /// This without what `hole` covers.
    #[cfg(any(test, wolfos_desktop))]
    fn without(self, hole: Self) -> [Self; 4] {
        let hole = hole.intersect(self);
        if hole.empty() {
            let none = Self { x0: 0, y0: 0, x1: 0, y1: 0 };
            return [self, none, none, none];
        }
        [
            Self { y1: hole.y0, ..self }, Self { y0: hole.y1, ..self },
            Self { x1: hole.x0, y0: hole.y0, y1: hole.y1, ..self }, Self { x0: hole.x1, y0: hole.y0, y1: hole.y1, ..self },
        ]
    }

    fn rect(self) -> Rect {
        Rect {
            x: self.x0 as u32,
            y: self.y0 as u32,
            width: (self.x1 - self.x0) as u32,
            height: (self.y1 - self.y0) as u32,
        }
    }
}

/// A window that moved with its pixels (ADR-0466): what shows at `from` now
/// belongs `by` further on. Whoever can't move pixels paints it there.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slide {
    pub from: Rect,
    pub by: (i32, i32),
}

#[cfg(any(test, wolfos_desktop))]
impl Slide {
    /// Where it belongs, as far as that is on the screen.
    pub fn to(&self, (width, height): (u32, u32)) -> Option<Rect> {
        let screen = Area { x0: 0, y0: 0, x1: width.into(), y1: height.into() };
        let to = Area::from(self.from).by((self.by.0.into(), self.by.1.into())).intersect(screen);
        (!to.empty()).then(|| to.rect())
    }
}

/// The parts of the screen that changed: a few areas, so that two small
/// changes far apart don't repaint everything between them. They are painted
/// after `slide`, whose own pixels they need not cover.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug)]
pub struct Changes {
    areas: [Rect; Changes::MOST],
    count: usize,
    pub slide: Option<Slide>,
}

#[cfg(any(test, wolfos_desktop))]
impl Changes {
    const MOST: usize = 16;
    const NONE: Self = Self { areas: [Rect { x: 0, y: 0, width: 0, height: 0 }; Self::MOST], count: 0, slide: None };

    pub fn iter(&self) -> impl Iterator<Item = Rect> + '_ {
        self.areas[..self.count].iter().copied()
    }

    /// The smallest area of the `width` by `height` screen around all of
    /// them and what moved.
    pub fn bounds(&self, screen: (u32, u32)) -> Option<Rect> {
        self.iter().chain(self.slide.and_then(|slide| slide.to(screen))).reduce(around)
    }

    fn add(&mut self, mut new: Rect) {
        if new.width == 0 || new.height == 0 {
            return;
        }
        let size = |r: Rect| u64::from(r.width) * u64::from(r.height);
        loop {
            // What is repainted besides the two when they become one.
            let waste = |old: Rect| size(around(old, new)).saturating_sub(size(old) + size(new));
            let Some(at) = (0..self.count).min_by_key(|&n| waste(self.areas[n])) else { break };
            if waste(self.areas[at]) != 0 && self.count < Self::MOST {
                break;
            }
            new = around(self.areas[at], new);
            self.count -= 1;
            self.areas[at] = self.areas[self.count];
        }
        self.areas[self.count] = new;
        self.count += 1;
    }
}

#[cfg(any(test, wolfos_desktop))]
fn around(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let (right, bottom) = ((a.x + a.width).max(b.x + b.width), (a.y + a.height).max(b.y + b.height));
    Rect { x, y, width: right - x, height: bottom - y }
}

/// What one repaint did.
#[cfg(not(wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repaint {
    /// The repainted area: the one to send on to scanout.
    pub area: Rect,
    pub windows_drawn: u32,
    /// Windows inside the area that an opaque window above hid entirely.
    pub windows_skipped: u32,
    pub pixels_written: u64,
}

pub struct Compositor<'a, const N: usize> {
    width: u32,
    height: u32,
    background: u32,
    /// Bottom to top; the first `count` entries are in use.
    stack: [Option<Window<'a>>; N],
    count: usize,
    damage: Area,
    /// The same, in parts.
    #[cfg(any(test, wolfos_desktop))]
    changes: Changes,
    /// Whose [`Slide`] is among them, and where that took it.
    #[cfg(any(test, wolfos_desktop))]
    sliding: Option<(u32, i32, i32)>,
    /// The window that receives keyboard input.
    focus: Option<u32>,
}

impl<'a, const N: usize> Compositor<'a, N> {
    /// An empty desktop. The whole screen starts damaged.
    pub fn new(width: u32, height: u32, background: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > MAX_SPAN || height > MAX_SPAN {
            return Err(Error::InvalidScreen);
        }
        let mut compositor = Self {
            width,
            height,
            background,
            stack: [const { None }; N],
            count: 0,
            focus: None,
            #[cfg(any(test, wolfos_desktop))]
            changes: Changes::NONE,
            #[cfg(any(test, wolfos_desktop))]
            sliding: None,
            damage: Area {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            },
        };
        compositor.damage(compositor.screen());
        Ok(compositor)
    }

    fn screen(&self) -> Area {
        Area {
            x0: 0,
            y0: 0,
            x1: self.width as i64,
            y1: self.height as i64,
        }
    }

    fn find(&self, id: u32) -> Result<usize, Error> {
        (0..self.count)
            .find(|&i| self.stack[i].as_ref().is_some_and(|w| w.id == id))
            .ok_or(Error::UnknownId)
    }

    fn window(&self, index: usize) -> &Window<'a> {
        self.stack[index]
            .as_ref()
            .expect("entries below count are in use")
    }

    fn window_mut(&mut self, index: usize) -> &mut Window<'a> {
        self.stack[index]
            .as_mut()
            .expect("entries below count are in use")
    }

    fn damage(&mut self, area: Area) {
        let area = area.intersect(self.screen());
        self.damage = self.damage.union(area);
        #[cfg(any(test, wolfos_desktop))]
        if !area.empty() {
            self.changes.add(area.rect());
        }
    }

    /// Window ids from bottom to top.
    #[cfg(any(test, wolfos_desktop))]
    pub fn order(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.count).map(|i| self.window(i).id)
    }

    /// Put a new window on top. `pixels` holds `width * height` packed
    /// premultiplied pixels; `opaque` says every alpha is 255.
    #[cfg(any(test, feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
    pub fn add(
        &mut self,
        id: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: &'a [u32],
        opaque: bool,
    ) -> Result<(), Error> {
        self.insert(id, x, y, width, height, Pixels::Shared(pixels), opaque)
    }

    /// Like [`add`](Self::add), but the compositor holds the image
    /// mutably, so the owner can change it later with
    /// [`edit`](Self::edit) while the window is on screen.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn add_editable(
        &mut self,
        id: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: &'a mut [u32],
        opaque: bool,
    ) -> Result<(), Error> {
        self.insert(id, x, y, width, height, Pixels::Editable(pixels), opaque)
    }

    /// Put a new window on top that is drawn when it is shown.
    #[cfg(any(test, wolfos_desktop))]
    pub fn add_painted(&mut self, id: u32, x: i32, y: i32, width: u32, height: u32) -> Result<(), Error> {
        self.insert(id, x, y, width, height, Pixels::Painted, true)
    }

    fn insert(
        &mut self,
        id: u32,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: Pixels<'a>,
        opaque: bool,
    ) -> Result<(), Error> {
        if id == 0 {
            return Err(Error::ZeroId);
        }
        if self.find(id).is_ok() {
            return Err(Error::DuplicateId);
        }
        if self.count == N {
            return Err(Error::Full);
        }
        let image_ok = width > 0
            && height > 0
            && width <= MAX_SPAN / 2
            && height <= MAX_SPAN / 2
            && match &pixels {
                #[cfg(any(test, wolfos_desktop))]
                Pixels::Painted => true,
                _ => {
                    let size = width as usize * height as usize;
                    pixels.get().len() >= size && (!opaque || pixels.get()[..size].iter().all(|p| p >> 24 == 0xff))
                }
            };
        if !image_ok {
            return Err(Error::InvalidImage);
        }
        check_position(x, y)?;
        let window = Window {
            id,
            x,
            y,
            width,
            height,
            pixels,
            #[cfg(any(test, wolfos_desktop))]
            detail: 100,
            #[cfg(any(test, wolfos_desktop))]
            margin: 0,
            #[cfg(any(test, wolfos_desktop))]
            airy: false,
            opaque,
            hidden: false,
        };
        let area = Area::seen(&window);
        self.stack[self.count] = Some(window);
        self.count += 1;
        self.focus = Some(id);
        self.damage(area);
        Ok(())
    }

    #[cfg(test)]
    pub fn remove(&mut self, id: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        let area = Area::seen(self.window(index));
        self.stack[index..self.count].rotate_left(1);
        self.count -= 1;
        self.stack[self.count] = None;
        if self.focus == Some(id) {
            // Focus passes to the window now on top, if any.
            self.focus = self.count.checked_sub(1).map(|top| self.window(top).id);
        }
        self.damage(area);
        Ok(())
    }

    /// The pointer goes through a window that only shows something.
    #[cfg(any(test, wolfos_desktop))]
    pub fn let_through(&mut self, id: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        self.window_mut(index).airy = true;
        Ok(())
    }

    /// Hide or show a window. A hidden window loses the focus; showing
    /// one does not give it the focus.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_hidden(&mut self, id: u32, hidden: bool) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        if window.hidden == hidden {
            return Ok(());
        }
        window.hidden = hidden;
        let area = Area::seen(window);
        if hidden && self.focus == Some(id) {
            self.focus = None;
        }
        self.damage(area);
        Ok(())
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn hidden(&self, id: u32) -> Result<bool, Error> {
        Ok(self.window(self.find(id)?).hidden)
    }

    pub fn move_to(&mut self, id: u32, x: i32, y: i32) -> Result<(), Error> {
        let index = self.find(id)?;
        check_position(x, y)?;
        let window = self.window_mut(index);
        let old = Area::seen(window);
        window.x = x;
        window.y = y;
        let new = Area::seen(window);
        // Where a hidden one stands nobody sees.
        #[cfg(any(test, wolfos_desktop))]
        if window.hidden {
            return Ok(());
        }
        // Each part is clipped before they are joined, so a window coming
        // from far off screen doesn't stretch the damage across it.
        self.damage(old);
        self.damage(new);
        Ok(())
    }

    /// Move an opaque window by (`dx`, `dy`), and with it those of `within`
    /// that lie inside it, straight above it. Their pixels go along: only
    /// what that leaves behind, and what other windows hid or hide of them,
    /// counts as changed, besides the [`Slide`].
    #[cfg(any(test, wolfos_desktop))]
    pub fn slide(&mut self, id: u32, within: &[u32], (dx, dy): (i32, i32)) -> Result<(), Error> {
        let index = self.find(id)?;
        let (screen, before) = (self.screen(), Area::of(self.window(index)));
        let mut whole = !self.window(index).opaque;
        for &id in core::iter::once(&id).chain(within) {
            let window = self.window(self.find(id)?);
            whole |= Area::of(window).intersect(before) != Area::of(window) || window.hidden;
            let (Some(x), Some(y)) = (window.x.checked_add(dx), window.y.checked_add(dy)) else { return Err(Error::Position) };
            check_position(x, y)?;
        }
        if (dx, dy) == (0, 0) {
            return Ok(());
        }
        for &id in core::iter::once(&id).chain(within) {
            let index = self.find(id)?;
            let window = self.window_mut(index);
            (window.x, window.y) = (window.x + dx, window.y + dy);
        }
        let (step, after) = ((i64::from(dx), i64::from(dy)), Area::of(self.window(index)));
        // One window's pixels at a time: another's are painted after all.
        let earlier = self.changes.slide.take();
        let earlier_at = |slide: Slide| Area::from(slide.from).by((slide.by.0.into(), slide.by.1.into()));
        let (from, by) = match earlier {
            // The same window again before it was shown.
            Some(slide) if self.sliding == Some((id, before.x0 as i32, before.y0 as i32)) => {
                // What changed on a part that was off the screen meanwhile
                // was not kept.
                let at = earlier_at(slide);
                whole |= at.intersect(screen) != at;
                (Area::from(slide.from), (i64::from(slide.by.0) + step.0, i64::from(slide.by.1) + step.1))
            }
            other => {
                if let Some(slide) = other {
                    self.damage(earlier_at(slide));
                }
                (before.intersect(screen), step)
            }
        };
        if whole || from.empty() || from.by(by).intersect(screen).empty() {
            for &id in core::iter::once(&id).chain(within) {
                let area = Area::seen(self.window(self.find(id)?));
                self.damage(area.by((-step.0, -step.1)));
                self.damage(area);
            }
            return Ok(());
        }
        // What changed inside it goes along too.
        let changed = self.changes;
        for area in changed.iter() {
            self.damage(Area::from(area).intersect(before).by(step));
        }
        let to = from.by(by);
        for part in before.without(after).into_iter().chain(after.without(to.intersect(screen))) {
            self.damage(part);
        }
        for n in index + 1..self.count {
            let window = self.window(n);
            if window.hidden || within.contains(&window.id) {
                continue;
            }
            let over = Area::seen(window);
            self.damage(over.intersect(from).by(by));
            self.damage(over.intersect(after));
        }
        // Its shadow, and what is behind its corners, does not go along.
        let margin = i64::from(self.window(index).margin);
        if margin != 0 {
            for part in before.grown(margin).without(after).into_iter().chain(after.grown(margin).without(after.grown(-CORNER))) {
                self.damage(part);
            }
        }
        self.sliding = Some((id, after.x0 as i32, after.y0 as i32));
        self.changes.slide = Some(Slide { from: from.rect(), by: (by.0 as i32, by.1 as i32) });
        self.damage = self.damage.union(to.intersect(screen));
        Ok(())
    }

    /// Give an editable window a new size, keeping its top-left corner.
    /// `draw` gets the image at the new size (`width` pixels per row) and
    /// draws all of it. The buffer the window was added with must hold the
    /// new size; an opaque window that `draw` left translucent anywhere is
    /// blended from then on. The old and new areas are both repainted.
    #[cfg(test)]
    pub fn resize(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        draw: impl FnOnce(&mut [u32], u32),
    ) -> Result<(), Error> {
        self.resize_detailed(id, (width, height), self.detail(id)?, draw)
    }

    /// Like [`resize`](Self::resize), the image from now on with `detail`
    /// pixels to a hundred units.
    #[cfg(any(test, wolfos_desktop))]
    pub fn resize_detailed(
        &mut self,
        id: u32,
        (width, height): (u32, u32),
        detail: u16,
        draw: impl FnOnce(&mut [u32], u32),
    ) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        let row = detailed(width, detail);
        let size = row as usize * detailed(height, detail) as usize;
        let Some(pixels) = window.pixels.editable() else {
            return Err(Error::NotEditable);
        };
        if width == 0
            || height == 0
            || detail == 0
            || width > MAX_SPAN / 2
            || height > MAX_SPAN / 2
            || pixels.len() < size
        {
            return Err(Error::InvalidImage);
        }
        draw(&mut pixels[..size], row);
        let translucent = pixels[..size].iter().any(|p| p >> 24 != 0xff);
        let old = Area::of(window);
        window.width = width;
        window.height = height;
        window.detail = detail;
        if translucent {
            window.opaque = false;
        }
        let new = Area::of(window);
        self.damage(old);
        self.damage(new);
        Ok(())
    }

    /// Give a window another size and `detail`. With the same detail what it
    /// shows stays, from its top-left corner on; what is new is `clear`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn resize_kept(&mut self, id: u32, (width, height): (u32, u32), detail: u16, clear: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        let row = |units| detailed(units, detail) as usize;
        let ((from_w, from_h), (to_w, to_h)) = ((row(window.width), row(window.height)), (row(width), row(height)));
        let kept = if window.detail == detail { from_h.min(to_h) } else { 0 };
        if let Some(pixels) = window.pixels.editable()
            && pixels.len() >= to_w * to_h
        {
            // In place: longer rows from the last one up, shorter from the first
            // one down, so that none is written over before it is moved.
            let mut keep = |y: usize| {
                pixels.copy_within(y * from_w..y * from_w + from_w.min(to_w), y * to_w);
                pixels[y * to_w..(y + 1) * to_w].iter_mut().skip(from_w).for_each(|pixel| *pixel = clear);
            };
            if to_w > from_w { (0..kept).rev().for_each(&mut keep) } else { (0..kept).for_each(&mut keep) }
            pixels[kept * to_w..to_w * to_h].fill(clear);
        }
        self.resize_detailed(id, (width, height), detail, |_, _| {})
    }

    /// Give a window's image `detail` pixels to a hundred units. What it
    /// shows stays, coarser or in larger squares, until it is drawn again.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_detail(&mut self, id: u32, detail: u16) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        let sizes = |detail| (detailed(window.width, detail) as usize, detailed(window.height, detail) as usize);
        let ((from_w, from_h), (to_w, to_h)) = (sizes(window.detail), sizes(detail));
        let Some(pixels) = window.pixels.editable() else {
            return Err(Error::NotEditable);
        };
        if to_w == 0 || to_h == 0 || pixels.len() < to_w * to_h {
            return Err(Error::InvalidImage);
        }
        // In place: going up from the end and down from the start, a pixel is
        // read before anything is written over it.
        let mut copy = |at: usize| {
            let (x, y) = (at % to_w * from_w / to_w, at / to_w * from_h / to_h);
            pixels[at] = pixels[y * from_w + x];
        };
        if to_w * to_h > from_w * from_h {
            (0..to_w * to_h).rev().for_each(&mut copy);
        } else {
            (0..to_w * to_h).for_each(&mut copy);
        }
        window.detail = detail;
        let area = Area::of(window);
        self.damage(area);
        Ok(())
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn detail(&self, id: u32) -> Result<u16, Error> {
        Ok(self.window(self.find(id)?).detail)
    }

    /// A window's shadow reaches `margin` pixels past it, and its corners are
    /// round: what is behind them shows (ADR-0620).
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_margin(&mut self, id: u32, margin: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        if window.margin == margin {
            return Ok(());
        }
        let before = Area::seen(window);
        window.margin = margin;
        let (after, hidden) = (Area::seen(window), window.hidden);
        if !hidden {
            self.damage(before.union(after));
        }
        Ok(())
    }

    /// Give a painted window a new size, keeping its top-left corner.
    #[cfg(any(test, wolfos_desktop))]
    pub fn resize_painted(&mut self, id: u32, width: u32, height: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        if !matches!(window.pixels, Pixels::Painted) {
            return Err(Error::NotEditable);
        }
        if width == 0 || height == 0 || width > MAX_SPAN / 2 || height > MAX_SPAN / 2 {
            return Err(Error::InvalidImage);
        }
        let old = Area::seen(window);
        (window.width, window.height) = (width, height);
        let new = Area::seen(window);
        if window.hidden {
            return Ok(());
        }
        self.damage(old);
        self.damage(new);
        Ok(())
    }

    /// A window's own pixels, none for a painted one.
    #[cfg(any(test, wolfos_desktop))]
    pub fn pixels(&self, id: u32) -> Result<&[u32], Error> {
        Ok(self.window(self.find(id)?).pixels.get())
    }

    /// The windows shown, bottom to top: id, corner and size.
    #[cfg(any(test, wolfos_desktop))]
    pub fn shown(&self) -> impl DoubleEndedIterator<Item = (u32, i32, i32, u32, u32)> + '_ {
        (0..self.count).map(|i| self.window(i)).filter(|w| !w.hidden).map(|w| (w.id, w.x, w.y, w.width, w.height))
    }

    /// What shows where no window is.
    #[cfg(any(test, wolfos_desktop))]
    pub fn background(&self) -> u32 {
        self.background
    }

    /// What changed since this was last asked, for whoever shows it.
    #[cfg(any(test, wolfos_desktop))]
    pub fn take_changes(&mut self) -> Changes {
        self.damage = Area { x0: 0, y0: 0, x1: 0, y1: 0 };
        core::mem::replace(&mut self.changes, Changes::NONE)
    }

    /// Whether what changed and was not shown yet is where a window is,
    /// hidden or not.
    #[cfg(any(test, wolfos_desktop))]
    pub fn touched(&self, id: u32) -> Result<bool, Error> {
        let area = Area::of(self.window(self.find(id)?));
        Ok(self.changes.iter().any(|part| {
            let both = Area::from(part).intersect(area);
            both.x0 < both.x1 && both.y0 < both.y1
        }))
    }

    /// A window's top-left corner and size.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn bounds(&self, id: u32) -> Result<(i32, i32, u32, u32), Error> {
        let window = self.window(self.find(id)?);
        Ok((window.x, window.y, window.width, window.height))
    }

    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Show the windows on a screen of another size, repainted in full. They
    /// stay where they are.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_size(&mut self, width: u32, height: u32) -> Result<(), Error> {
        if width == 0 || height == 0 || width > MAX_SPAN || height > MAX_SPAN {
            return Err(Error::InvalidScreen);
        }
        (self.width, self.height) = (width, height);
        self.damage = Area { x0: 0, y0: 0, x1: 0, y1: 0 };
        self.changes = Changes::NONE;
        self.damage(self.screen());
        Ok(())
    }

    /// Bring a window to the top.
    pub fn raise(&mut self, id: u32) -> Result<(), Error> {
        let index = self.find(id)?;
        let area = Area::seen(self.window(index));
        self.stack[index..self.count].rotate_left(1);
        self.damage(area);
        Ok(())
    }

    /// Bring windows to the top, the last of them topmost, that stand above
    /// each other in this order already. Only where another one was over
    /// them, or over what their shadows fall on, does a pixel change.
    #[cfg(any(test, wolfos_desktop))]
    pub fn raise_all(&mut self, ids: &[u32]) -> Result<(), Error> {
        for &id in ids {
            self.find(id)?;
        }
        for &id in ids {
            let index = self.find(id)?;
            let area = Area::seen(self.window(index));
            let shown = !self.window(index).hidden;
            for above in index + 1..self.count {
                let other = self.window(above);
                if shown && !other.hidden && !ids.contains(&other.id) {
                    let over = area.intersect(Area::seen(other));
                    self.damage(over);
                }
            }
            self.stack[index..self.count].rotate_left(1);
        }
        Ok(())
    }

    /// The window's pixels in `part` (window coordinates) have changed.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn changed(&mut self, id: u32, part: Rect) -> Result<(), Error> {
        let window = self.window(self.find(id)?);
        let area = Area {
            x0: window.x as i64 + part.x as i64,
            y0: window.y as i64 + part.y as i64,
            x1: window.x as i64 + part.x as i64 + part.width as i64,
            y1: window.y as i64 + part.y as i64 + part.height as i64,
        };
        // It is painted when it is shown.
        #[cfg(any(test, wolfos_desktop))]
        if window.hidden {
            return Ok(());
        }
        // One that is another altogether may have another shadow.
        #[cfg(any(test, wolfos_desktop))]
        if area == Area::of(window) {
            self.damage(Area::seen(window));
            return Ok(());
        }
        self.damage(area.intersect(Area::of(window)));
        Ok(())
    }

    /// Change an editable window's image. `draw` gets the whole image
    /// (`width` pixels per row) and returns the part it changed, in window
    /// coordinates; only that part is repainted, so changes outside it stay
    /// off screen until the window is next damaged. If the change left a
    /// pixel inside that part translucent, the window stops counting as
    /// opaque and is blended from then on.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn edit(
        &mut self,
        id: u32,
        draw: impl FnOnce(&mut [u32], u32) -> Option<Rect>,
    ) -> Result<Option<Rect>, Error> {
        let index = self.find(id)?;
        let window = self.window_mut(index);
        let (width, height) = (window.width, window.height);
        #[cfg(any(test, wolfos_desktop))]
        let pixel = |unit: u32| detailed(unit, window.detail);
        #[cfg(not(any(test, wolfos_desktop)))]
        let pixel = |unit: u32| unit;
        let line = pixel(width) as usize;
        let Some(pixels) = window.pixels.editable() else {
            return Err(Error::NotEditable);
        };
        let size = line * pixel(height) as usize;
        let Some(part) = draw(&mut pixels[..size], line as u32) else {
            return Ok(None);
        };
        // Keep only what lies inside the window.
        let x0 = part.x.min(width);
        let y0 = part.y.min(height);
        let x1 = (part.x as u64 + part.width as u64).min(width as u64) as u32;
        let y1 = (part.y as u64 + part.height as u64).min(height as u64) as u32;
        if x0 >= x1 || y0 >= y1 {
            return Ok(None);
        }
        let part = Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        if window.opaque {
            let translucent = (pixel(y0) as usize..pixel(y1) as usize).any(|y| {
                let row = y * line;
                pixels[row + pixel(x0) as usize..row + pixel(x1) as usize]
                    .iter()
                    .any(|p| p >> 24 != 0xff)
            });
            if translucent {
                window.opaque = false;
            }
        }
        self.changed(id, part)?;
        Ok(Some(part))
    }

    /// The window that receives keyboard input.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn focused(&self) -> Option<u32> {
        self.focus
    }

    /// Give a window the keyboard and bring it to the top.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn focus(&mut self, id: u32) -> Result<(), Error> {
        #[cfg(any(test, wolfos_desktop))]
        if self.hidden(id)? {
            return Err(Error::Hidden);
        }
        self.raise(id)?;
        self.focus = Some(id);
        Ok(())
    }

    /// The same, painting only what others were over: the desktop's way.
    #[cfg(any(test, wolfos_desktop))]
    pub fn front(&mut self, id: u32) -> Result<(), Error> {
        if self.hidden(id)? {
            return Err(Error::Hidden);
        }
        self.raise_all(&[id])?;
        self.focus = Some(id);
        Ok(())
    }

    /// Give a window the keyboard where it stands.
    #[cfg(any(test, wolfos_desktop))]
    pub fn give_keys(&mut self, id: u32) -> Result<(), Error> {
        if self.hidden(id)? {
            return Err(Error::Hidden);
        }
        self.focus = Some(id);
        Ok(())
    }

    /// No window has the keyboard.
    #[cfg(any(test, wolfos_desktop))]
    pub fn unfocus(&mut self) {
        self.focus = None;
    }

    /// The top window whose pixel at screen point `(x, y)` is not fully
    /// transparent. Fully transparent pixels let the pointer through to
    /// what is under them.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn hit(&self, x: i32, y: i32) -> Option<u32> {
        (0..self.count)
            .rev()
            .map(|i| self.window(i))
            .filter(|window| !window.hidden)
            .find_map(|window| {
                #[cfg(any(test, wolfos_desktop))]
                if window.airy {
                    return None;
                }
                let (dx, dy) = (x as i64 - window.x as i64, y as i64 - window.y as i64);
                let inside = (0..window.width as i64).contains(&dx)
                    && (0..window.height as i64).contains(&dy);
                #[cfg(any(test, wolfos_desktop))]
                if matches!(window.pixels, Pixels::Painted) {
                    return inside.then_some(window.id);
                }
                #[cfg(any(test, wolfos_desktop))]
                let (dx, dy, width) = {
                    let first = |unit: i64| i64::from(detailed(unit as u32, window.detail));
                    let (last_x, last_y) = (first(window.width.into()) - 1, first(window.height.into()) - 1);
                    if inside { (first(dx).min(last_x), first(dy).min(last_y), last_x + 1) } else { (0, 0, 0) }
                };
                #[cfg(not(any(test, wolfos_desktop)))]
                let width = window.width as i64;
                let pixel = inside.then(|| window.pixels.get()[(dy * width + dx) as usize]);
                pixel.filter(|p| p >> 24 != 0).map(|_| window.id)
            })
    }

    /// A press at screen point `(x, y)`: the window hit gets the keyboard
    /// and comes to the top. A press on the background clears the focus.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn press(&mut self, x: i32, y: i32) -> Option<u32> {
        match self.hit(x, y) {
            Some(id) => {
                self.focus(id).expect("a window that was hit exists");
                Some(id)
            }
            None => {
                self.focus = None;
                None
            }
        }
    }

    /// Mark the whole screen for repainting.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn damage_all(&mut self) {
        self.damage(self.screen());
    }

    /// Repaint the damaged area of `target` and clear the damage. `None`
    /// when nothing had changed.
    #[cfg(not(wolfos_desktop))]
    pub fn compose(&mut self, target: &mut Surface<'_>) -> Result<Option<Repaint>, Error> {
        if target.width != self.width || target.height != self.height {
            return Err(Error::WrongTarget);
        }
        let area = self.damage.intersect(self.screen());
        if area.empty() {
            return Ok(None);
        }
        let needed = target.pitch as usize * (self.height as usize - 1) + self.width as usize;
        if target.pitch < self.width || target.color.len() < needed {
            return Err(Error::WrongTarget);
        }

        // The lowest window still visible: everything under an opaque
        // window that covers the whole area is hidden.
        let cover = (0..self.count).rev().find(|&i| {
            let window = self.window(i);
            !window.hidden && window.opaque && Area::of(&window).contains(area)
        });
        let lowest = cover.unwrap_or(0);
        let mut repaint = Repaint {
            area: area.rect(),
            windows_drawn: 0,
            windows_skipped: 0,
            pixels_written: 0,
        };
        if cover.is_none() {
            let pitch = target.pitch as usize;
            for y in area.y0 as usize..area.y1 as usize {
                target.color[y * pitch + area.x0 as usize..y * pitch + area.x1 as usize]
                    .fill(self.background);
            }
            repaint.pixels_written += ((area.x1 - area.x0) * (area.y1 - area.y0)) as u64;
        }
        for index in 0..self.count {
            let window = self.window(index);
            let visible = Area::of(window).intersect(area);
            if window.hidden || visible.empty() {
                continue;
            }
            if index < lowest {
                repaint.windows_skipped += 1;
                continue;
            }
            let written = draw_window(target, window, visible.rect()).map_err(Error::Draw)?;
            repaint.windows_drawn += 1;
            repaint.pixels_written += written;
        }
        self.damage = Area {
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
        };
        #[cfg(any(test, wolfos_desktop))]
        {
            self.changes = Changes::NONE;
        }
        Ok(Some(repaint))
    }
}

fn check_position(x: i32, y: i32) -> Result<(), Error> {
    if (-MAX_OFFSET..=MAX_OFFSET).contains(&x) && (-MAX_OFFSET..=MAX_OFFSET).contains(&y) {
        Ok(())
    } else {
        Err(Error::Position)
    }
}

/// Draw the part of one window inside `scissor`; returns the pixels written.
#[cfg(not(wolfos_desktop))]
fn draw_window(target: &mut Surface<'_>, window: &Window<'_>, scissor: Rect) -> Result<u64, gfx_raster::Error> {
    let blend = if window.opaque { Blend::Replace } else { Blend::SourceOver };
    let image = Image {
        x: window.x,
        y: window.y,
        width: window.width,
        height: window.height,
        texels: window.pixels.get(),
    };
    gfx_raster::blit(target, scissor, blend, &image)
}

/// A fixed desktop used as cross-platform evidence: the host tests and the
/// emulator smoke both compose it and must both produce these numbers.
#[cfg(any(test, feature = "qemu-stdvga-compositor-smoke"))]
pub mod scene {
    use super::{Compositor, Error, gfx_raster};
    // Only the host tests repaint into a surface of their own.
    #[cfg(test)]
    use super::Repaint;
    #[cfg(test)]
    use gfx_raster::Surface;
    use gfx_raster::scene::Fnv;

    pub const WIDTH: u32 = 320;
    pub const HEIGHT: u32 = 200;
    pub const BACKGROUND: u32 = 0xff18_2430;

    /// id, x, y, width, height, opaque, seed. Bottom to top. The last one
    /// hangs off the right edge.
    pub const WINDOWS: [(u32, i32, i32, u32, u32, bool, u32); 4] = [
        (1, 12, 10, 150, 110, true, 0x1111),
        (2, 90, 50, 140, 100, false, 0x2222),
        (3, 200, 20, 90, 150, true, 0x3333),
        (4, 250, 120, 100, 60, false, 0x4444),
    ];
    pub const IMAGE_PIXELS: usize = 150 * 110 + 140 * 100 + 90 * 150 + 100 * 60;

    /// After the first full repaint.
    pub const FIRST_FNV: u64 = 0x22d3_abdb_820e_071c;
    pub const FIRST_WRITTEN: u64 = 112_200;
    /// After moving window 2 and raising window 1, repainting only damage.
    pub const SECOND_FNV: u64 = 0x72e8_606c_5a01_82dc;
    pub const SECOND_WRITTEN: u64 = 72_060;
    pub const SECOND_DRAWN: u64 = 3;
    pub const SECOND_SKIPPED: u64 = 0;
    pub const SECOND_X: u64 = 12;
    pub const SECOND_Y: u64 = 10;
    pub const SECOND_W: u64 = 218;
    pub const SECOND_H: u64 = 170;

    fn mix(mut v: u32) -> u32 {
        v ^= v >> 16;
        v = v.wrapping_mul(0x7feb_352d);
        v ^= v >> 15;
        v = v.wrapping_mul(0x846c_a68b);
        v ^ (v >> 16)
    }

    /// Fill `images` with every window's premultiplied pixels, packed in
    /// `WINDOWS` order.
    pub fn paint(images: &mut [u32]) -> Result<(), Error> {
        if images.len() < IMAGE_PIXELS {
            return Err(Error::InvalidImage);
        }
        let mut at = 0;
        for (_, _, _, w, h, opaque, seed) in WINDOWS {
            for y in 0..h {
                for x in 0..w {
                    let raw = mix(seed ^ (y << 12) ^ x);
                    // Smooth bands so the picture is easy to read on screen.
                    let base =
                        0xff00_0000 | ((x * 255 / w) << 16) | ((y * 255 / h) << 8) | (raw & 0x3f);
                    let alpha = if opaque { 255 } else { 96 + (raw >> 24) % 128 };
                    let premul =
                        |shift: u32| gfx_raster::div255(((base >> shift) & 0xff) * alpha) << shift;
                    images[at] = (alpha << 24) | premul(16) | premul(8) | premul(0);
                    at += 1;
                }
            }
        }
        Ok(())
    }

    /// The desktop in its first state.
    pub fn build(images: &[u32]) -> Result<Compositor<'_, 4>, Error> {
        let mut compositor = Compositor::new(WIDTH, HEIGHT, BACKGROUND)?;
        let mut at = 0;
        for (id, x, y, w, h, opaque, _) in WINDOWS {
            let len = (w * h) as usize;
            compositor.add(id, x, y, w, h, &images[at..at + len], opaque)?;
            at += len;
        }
        Ok(compositor)
    }

    /// The change between the two checkpoints.
    pub fn step(compositor: &mut Compositor<'_, 4>) -> Result<(), Error> {
        compositor.move_to(2, 40, 80)?;
        compositor.raise(1)
    }

    /// Both checkpoints, composed into `target`.
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn run(images: &[u32], target: &mut Surface<'_>) -> Result<(Repaint, Repaint), Error> {
        let mut compositor = build(images)?;
        let first = compositor.compose(target)?.ok_or(Error::WrongTarget)?;
        step(&mut compositor)?;
        let second = compositor.compose(target)?.ok_or(Error::WrongTarget)?;
        Ok((first, second))
    }

    /// FNV-1a 64 of the `WIDTH` x `HEIGHT` image in `rows`, row by row.
    pub fn fnv(mut row: impl FnMut(u32, &mut Fnv)) -> u64 {
        let mut hash = Fnv::new();
        for y in 0..HEIGHT {
            row(y, &mut hash);
        }
        hash.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gfx_raster::over;

    const W: u32 = 64;
    const H: u32 = 48;
    const BG: u32 = 0xff20_3040;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() % (hi - lo + 1) as u64) as i32
        }
    }

    /// Premultiplied pixels: alpha 255 when `opaque`, otherwise anything.
    fn image(seed: u64, len: usize, opaque: bool) -> Vec<u32> {
        let mut rng = Rng(seed | 1);
        (0..len)
            .map(|_| {
                let raw = rng.next() as u32;
                let alpha = if opaque { 255 } else { raw >> 24 };
                let premul =
                    |shift: u32| gfx_raster::div255(((raw >> shift) & 0xff) * alpha) << shift;
                (alpha << 24) | premul(16) | premul(8) | premul(0)
            })
            .collect()
    }

    fn compose_into(c: &mut Compositor<'_, 6>, buffer: &mut [u32]) -> Option<Repaint> {
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: buffer,
            depth: None,
        };
        c.compose(&mut target).unwrap()
    }

    #[test]
    fn a_window_of_another_size_keeps_what_it_shows() {
        const CLEAR: u32 = 0xff00_0001;
        let mark = |x: usize, y: usize| 0xff00_0000 | (x as u32 + 1) << 8 | (y as u32 + 1) << 16;
        for detail in [100u16, 200] {
            for (to_w, to_h) in [(9, 7), (3, 9), (9, 2), (2, 3), (5, 8), (8, 4)] {
                let row = |units: u32| (units * u32::from(detail) / 100) as usize;
                let mut pixels = vec![0xff77_7777u32; 400];
                let mut wm = Compositor::<2>::new(32, 32, 0xff00_0000).unwrap();
                wm.add_editable(1, 0, 0, 5, 4, &mut pixels, true).unwrap();
                wm.set_detail(1, detail).unwrap();
                wm.edit(1, |pixels, wide| {
                    for (at, pixel) in pixels.iter_mut().enumerate().take(row(5) * row(4)) {
                        *pixel = mark(at % wide as usize, at / wide as usize);
                    }
                    None
                })
                .unwrap();
                wm.resize_kept(1, (to_w, to_h), detail, CLEAR).unwrap();
                assert_eq!(wm.bounds(1), Ok((0, 0, to_w, to_h)));
                for (at, &pixel) in wm.pixels(1).unwrap().iter().enumerate().take(row(to_w) * row(to_h)) {
                    let (x, y) = (at % row(to_w), at / row(to_w));
                    assert_eq!(pixel, if x < row(5) && y < row(4) { mark(x, y) } else { CLEAR }, "{to_w}x{to_h} at {x}, {y}");
                }
                // What has other pixels to a unit is drawn anew.
                wm.resize_kept(1, (4, 4), 300, CLEAR).unwrap();
                assert!(wm.pixels(1).unwrap()[..12 * 12].iter().all(|&pixel| pixel == CLEAR));
                // One there is no room for changes nothing.
                assert_eq!(wm.resize_kept(1, (30, 30), 100, 0), Err(Error::InvalidImage));
                assert!(wm.pixels(1).unwrap()[..12 * 12].iter().all(|&pixel| pixel == CLEAR));
            }
        }
    }

    #[test]
    fn hidden_windows_are_neither_drawn_nor_hit_nor_focused() {
        let red = vec![0xffff_0000u32; 16 * 16];
        let blue = vec![0xff00_00ffu32; 16 * 16];
        let mut c = Compositor::<4>::new(32, 32, 0xff00_0000).unwrap();
        c.add(1, 0, 0, 16, 16, &red, true).unwrap();
        c.add(2, 8, 8, 16, 16, &blue, true).unwrap();
        let mut screen = vec![0u32; 32 * 32];
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        c.compose(&mut target).unwrap();
        assert_eq!(c.hit(10, 10), Some(2));
        assert_eq!(c.focused(), Some(2));
        // Hiding repaints its area and gives up the focus.
        c.set_hidden(2, true).unwrap();
        assert!(c.hidden(2).unwrap());
        assert_eq!(c.focused(), None);
        assert_eq!(c.hit(10, 10), Some(1));
        assert_eq!(c.hit(20, 20), None);
        assert_eq!(c.focus(2), Err(Error::Hidden));
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!((repaint.area.x, repaint.area.y, repaint.area.width, repaint.area.height), (8, 8, 16, 16));
        assert_eq!(repaint.windows_drawn, 1);
        assert_eq!(screen[10 * 32 + 10], 0xffff_0000);
        assert_eq!(screen[20 * 32 + 20], 0xff00_0000);
        // Hiding twice changes nothing; showing brings it back where it was.
        c.set_hidden(2, true).unwrap();
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        assert_eq!(c.compose(&mut target).unwrap(), None);
        c.set_hidden(2, false).unwrap();
        assert_eq!(c.focused(), None);
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        c.compose(&mut target).unwrap();
        assert_eq!(screen[20 * 32 + 20], 0xff00_00ff);
        c.focus(2).unwrap();
        assert_eq!(c.set_hidden(9, true), Err(Error::UnknownId));
        // A hidden opaque window doesn't hide what is under it.
        c.set_hidden(2, true).unwrap();
        c.damage_all();
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!((repaint.windows_drawn, repaint.windows_skipped), (1, 0));
    }

    #[test]
    fn resizing_redraws_the_old_and_new_areas_and_checks_the_buffer() {
        let red = vec![0xffff_0000u32; 16 * 16];
        let mut green = vec![0u32; 24 * 20];
        green[..8 * 8].fill(0xff00_ff00);
        let mut c = Compositor::<4>::new(32, 32, 0xff00_0000).unwrap();
        c.add(1, 0, 0, 16, 16, &red, true).unwrap();
        c.add_editable(2, 4, 4, 8, 8, &mut green, true).unwrap();
        let mut screen = vec![0u32; 32 * 32];
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        c.compose(&mut target).unwrap();
        // Growing: the new size draws with its own row pitch.
        c.resize(2, 20, 12, |pixels, width| {
            assert_eq!((pixels.len(), width), (20 * 12, 20));
            pixels.fill(0xff00_00ff);
        })
        .unwrap();
        assert_eq!(c.bounds(2), Ok((4, 4, 20, 12)));
        assert_eq!(c.hit(22, 14), Some(2));
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!((repaint.area.x, repaint.area.y, repaint.area.width, repaint.area.height), (4, 4, 20, 12));
        assert_eq!(screen[15 * 32 + 23], 0xff00_00ff);
        // Shrinking repaints what the window no longer covers.
        c.resize(2, 6, 6, |pixels, _| pixels.fill(0xff00_ff00)).unwrap();
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!((repaint.area.width, repaint.area.height), (20, 12));
        assert_eq!(screen[15 * 32 + 23], 0xff00_0000);
        assert_eq!(screen[14 * 32 + 14], 0xffff_0000);
        assert_eq!(screen[5 * 32 + 5], 0xff00_ff00);
        // Larger than the buffer, empty, unknown or shared: refused, unchanged.
        assert_eq!(c.resize(2, 25, 20, |_, _| unreachable!()), Err(Error::InvalidImage));
        assert_eq!(c.resize(2, 0, 4, |_, _| unreachable!()), Err(Error::InvalidImage));
        assert_eq!(c.resize(9, 4, 4, |_, _| unreachable!()), Err(Error::UnknownId));
        assert_eq!(c.resize(1, 4, 4, |_, _| unreachable!()), Err(Error::NotEditable));
        assert_eq!(c.bounds(2), Ok((4, 4, 6, 6)));
        // Left translucent, it is blended, not copied.
        c.resize(2, 6, 6, |pixels, _| pixels.fill(0)).unwrap();
        let mut target = Surface { width: 32, height: 32, pitch: 32, color: &mut screen, depth: None };
        c.compose(&mut target).unwrap();
        assert_eq!(screen[5 * 32 + 5], 0xffff_0000);
    }

    #[test]
    fn one_opaque_window_is_copied_over_the_background() {
        let pixels = image(7, 10 * 6, true);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        c.add(1, 5, 9, 10, 6, &pixels, true).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        let repaint = compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            repaint.area,
            Rect {
                x: 0,
                y: 0,
                width: W,
                height: H
            }
        );
        for y in 0..H as usize {
            for x in 0..W as usize {
                let inside = (5..15).contains(&x) && (9..15).contains(&y);
                let want = if inside {
                    pixels[(y - 9) * 10 + x - 5]
                } else {
                    BG
                };
                assert_eq!(screen[y * W as usize + x], want, "{x},{y}");
            }
        }
        // Nothing changed since: nothing to do.
        assert_eq!(compose_into(&mut c, &mut screen), None);
    }

    #[test]
    fn translucent_windows_blend_in_stacking_order() {
        let low = image(11, 20 * 20, false);
        let high = image(12, 20 * 20, false);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        c.add(1, 0, 0, 20, 20, &low, false).unwrap();
        c.add(2, 10, 10, 20, 20, &high, false).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        compose_into(&mut c, &mut screen).unwrap();
        let at = |screen: &[u32], x: usize, y: usize| screen[y * W as usize + x];
        assert_eq!(at(&screen, 3, 4), over(low[4 * 20 + 3], BG));
        assert_eq!(
            at(&screen, 15, 12),
            over(high[2 * 20 + 5], over(low[12 * 20 + 15], BG))
        );
        assert_eq!(at(&screen, 25, 25), over(high[15 * 20 + 15], BG));
        assert_eq!(at(&screen, 40, 40), BG);
        c.raise(1).unwrap();
        compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            at(&screen, 15, 12),
            over(low[12 * 20 + 15], over(high[2 * 20 + 5], BG))
        );
        assert_eq!(c.order().collect::<Vec<_>>(), [2, 1]);
    }

    /// The whole screen drawn anew.
    fn fresh(c: &Compositor<'_, 6>) -> Vec<u32> {
        let mut fresh = Compositor::<6>::new(W, H, BG).unwrap();
        for index in 0..c.count {
            let w = c.window(index);
            if !w.hidden {
                fresh.add(w.id, w.x, w.y, w.width, w.height, w.pixels.get(), w.opaque).unwrap();
            }
        }
        let mut whole = vec![0u32; (W * H) as usize];
        compose_into(&mut fresh, &mut whole);
        whole
    }

    /// The same with a shadow around each window that has a margin, and what
    /// is behind it seen at its corners.
    fn dressed(c: &Compositor<'_, 6>) -> Vec<u32> {
        let mut whole = vec![BG; (W * H) as usize];
        for w in (0..c.count).map(|index| c.window(index)).filter(|w| !w.hidden) {
            let own = Area::of(w);
            let around = own.grown(w.margin.into());
            for y in around.y0.max(0)..around.y1.min(H.into()) {
                for x in around.x0.max(0)..around.x1.min(W.into()) {
                    let pixel = &mut whole[(y * i64::from(W) + x) as usize];
                    let (left, top) = (x - own.x0, y - own.y0);
                    let near = |at: i64, all: u32| at < 0 || at >= i64::from(all);
                    let cut = |at: i64, all: u32| at.min(i64::from(all) - 1 - at);
                    let corner = w.margin != 0 && cut(left, w.width) + cut(top, w.height) < 4;
                    if near(left, w.width) || near(top, w.height) || corner {
                        *pixel = *pixel >> 1 & 0x7f7f_7f7f;
                    } else {
                        *pixel = w.pixels.get()[(top * i64::from(w.width) + left) as usize];
                    }
                }
            }
        }
        whole
    }

    #[test]
    fn moving_a_windows_pixels_and_repainting_the_rest_matches_repainting_everything() {
        assert!(moved(0, fresh) > 100_000);
        assert!(moved(3, dressed) > 100_000);
    }

    /// How many pixels were moved and not painted, when each repaint gives
    /// what `fresh` says all of it is.
    fn moved(margin: u32, fresh: fn(&Compositor<'_, 6>) -> Vec<u32>) -> u64 {
        let images: Vec<(Vec<u32>, u32, u32)> = (0..6)
            .map(|i| {
                let (w, h) = (24 + 3 * i as u32, 30 - 2 * i as u32);
                (image(100 + i, (w * h) as usize, true), w, h)
            })
            .collect();
        let other = image(9, 24 * 30, true);
        let mut rng = Rng(0x51de_0001);
        let (mut slides, mut spared) = (0, 0u64);
        for _ in 0..400 {
            let mut c = Compositor::<6>::new(W, H, BG).unwrap();
            for id in 1..=4 {
                let (pixels, w, h) = &images[id];
                c.add(id as u32, rng.range(-10, W as i32), rng.range(-10, H as i32), *w, *h, pixels, true).unwrap();
            }
            // Two windows inside the first, as an application's in its frame.
            let (x, y, ..) = c.bounds(1).unwrap();
            c.raise(1).unwrap();
            c.add(5, x + 2, y + 3, 10, 12, &other, true).unwrap();
            for id in 1..=4 {
                c.set_margin(id, margin).unwrap();
            }
            let mut shown = fresh(&c);
            c.take_changes();
            for _ in 0..12 {
                for _ in 0..rng.range(1, 4) {
                    let id = rng.range(1, 4) as u32;
                    let by = (rng.range(-9, 9), rng.range(-9, 9));
                    let within: &[u32] = if id == 1 { &[5] } else { &[] };
                    let _ = match rng.range(0, 9) {
                        0 => c.move_to(id, rng.range(-20, W as i32), rng.range(-20, H as i32)),
                        1 if id == 1 => c.raise_all(&[1, 5]),
                        1 => c.raise_all(&[id]),
                        2 => c.set_hidden(id, rng.range(0, 1) == 0),
                        _ => c.slide(id, within, by),
                    };
                }
                let changes = c.take_changes();
                if let Some(Slide { from, by }) = changes.slide {
                    slides += 1;
                    spared += u64::from(from.width) * u64::from(from.height);
                    let was = shown.clone();
                    for y in from.y..from.y + from.height {
                        for x in from.x..from.x + from.width {
                            let (tx, ty) = (x as i32 + by.0, y as i32 + by.1);
                            if (0..W as i32).contains(&tx) && (0..H as i32).contains(&ty) {
                                shown[(ty as u32 * W + tx as u32) as usize] = was[(y * W + x) as usize];
                            }
                        }
                    }
                }
                let whole = fresh(&c);
                for area in changes.iter() {
                    for y in area.y..area.y + area.height {
                        let row = (y * W + area.x) as usize..(y * W + area.x + area.width) as usize;
                        shown[row.clone()].copy_from_slice(&whole[row]);
                    }
                }
                assert!(shown == whole);
            }
        }
        assert!(slides > 1000, "{slides}");
        spared
    }

    #[test]
    fn repainting_only_damage_matches_repainting_everything() {
        let images: Vec<(Vec<u32>, u32, u32, bool)> = (0..8)
            .map(|i| {
                let (w, h) = (6 + 3 * i as u32, 30 - 2 * i as u32);
                let opaque = i % 3 == 0;
                (image(100 + i, (w * h) as usize, opaque), w, h, opaque)
            })
            .collect();
        let mut rng = Rng(0xc0ff_ee00_1234);
        let mut skipped = 0;
        for _ in 0..150 {
            let mut c = Compositor::<6>::new(W, H, BG).unwrap();
            let mut incremental = vec![0u32; (W * H) as usize];
            compose_into(&mut c, &mut incremental);
            for _ in 0..25 {
                let id = rng.range(1, 8) as u32;
                let (pixels, w, h, opaque) = &images[id as usize - 1];
                let (x, y) = (rng.range(-20, W as i32 + 5), rng.range(-20, H as i32 + 5));
                // Refused operations are part of the sequence too.
                let _ = match rng.range(0, 4) {
                    0 => c.add(id, x, y, *w, *h, pixels, *opaque),
                    1 => c.move_to(id, x, y),
                    2 => c.raise(id),
                    3 => c.remove(id),
                    _ => c.changed(
                        id,
                        Rect {
                            x: 1,
                            y: 2,
                            width: 3,
                            height: 4,
                        },
                    ),
                };
                if let Some(repaint) = compose_into(&mut c, &mut incremental) {
                    skipped += repaint.windows_skipped;
                }
                let mut fresh = Compositor::<6>::new(W, H, BG).unwrap();
                let mut whole = vec![0u32; (W * H) as usize];
                for index in 0..c.count {
                    let window = c.window(index);
                    fresh
                        .add(
                            window.id,
                            window.x,
                            window.y,
                            window.width,
                            window.height,
                            window.pixels.get(),
                            window.opaque,
                        )
                        .unwrap();
                }
                compose_into(&mut fresh, &mut whole);
                assert_eq!(incremental, whole);
            }
        }
        // The hidden-window shortcut was taken, and changed nothing.
        assert!(skipped > 50, "{skipped}");
    }

    #[test]
    fn edits_repaint_exactly_what_changed() {
        let mut rng = Rng(0x0ed1_7000_0001);
        let shared = image(41, 20 * 14, true);
        for round in 0..120 {
            let mut a = image(42 + 2 * round, 24 * 16, true);
            let mut b = image(43 + 2 * round, 18 * 22, false);
            let mut c = Compositor::<6>::new(W, H, BG).unwrap();
            c.add(1, 3, 4, 20, 14, &shared, true).unwrap();
            c.add_editable(2, 10, 8, 24, 16, &mut a, true).unwrap();
            c.add_editable(3, 30, 2, 18, 22, &mut b, false).unwrap();
            let mut incremental = vec![0u32; (W * H) as usize];
            compose_into(&mut c, &mut incremental);
            for _ in 0..30 {
                let id = rng.range(1, 4) as u32;
                let (x, y) = (rng.range(-20, W as i32 + 5), rng.range(-20, H as i32 + 5));
                let _ = match rng.range(0, 5) {
                    0 => c.move_to(id, x, y),
                    1 => c.raise(id),
                    _ => {
                        // An honest edit: change pixels only inside the part
                        // it reports, which may hang off the window.
                        let part = Rect {
                            x: rng.range(0, 30) as u32,
                            y: rng.range(0, 30) as u32,
                            width: rng.range(0, 12) as u32,
                            height: rng.range(0, 12) as u32,
                        };
                        let fill = image(rng.next(), 12 * 12, rng.range(0, 3) != 0);
                        c.edit(id, |pixels, width| {
                            let height = pixels.len() as u32 / width;
                            for y in part.y..(part.y + part.height).min(height) {
                                for x in part.x..(part.x + part.width).min(width) {
                                    pixels[(y * width + x) as usize] =
                                        fill[((y - part.y) * 12 + x - part.x) as usize];
                                }
                            }
                            Some(part)
                        })
                        .map(|_| ())
                    }
                };
                compose_into(&mut c, &mut incremental);
                let mut fresh = Compositor::<6>::new(W, H, BG).unwrap();
                let mut whole = vec![0u32; (W * H) as usize];
                for index in 0..c.count {
                    let window = c.window(index);
                    fresh
                        .add(
                            window.id,
                            window.x,
                            window.y,
                            window.width,
                            window.height,
                            window.pixels.get(),
                            window.opaque,
                        )
                        .unwrap();
                }
                compose_into(&mut fresh, &mut whole);
                assert_eq!(incremental, whole);
            }
        }
    }

    #[test]
    fn edit_rules() {
        let shared = image(51, 8 * 8, true);
        let mut own = image(52, 8 * 8, true);
        let under = image(53, 40 * 40, true);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        c.add(1, 0, 0, 40, 40, &under, true).unwrap();
        c.add(2, 50, 50, 8, 8, &shared, true).unwrap();
        c.add_editable(3, 10, 10, 8, 8, &mut own, true).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        compose_into(&mut c, &mut screen);
        assert_eq!(c.edit(2, |_, _| None), Err(Error::NotEditable));
        assert_eq!(c.edit(9, |_, _| None), Err(Error::UnknownId));
        // Nothing changed: nothing to repaint.
        assert_eq!(c.edit(3, |_, _| None), Ok(None));
        assert!(compose_into(&mut c, &mut screen).is_none());
        // A part hanging off the window is clipped to it.
        let part = Rect {
            x: 6,
            y: 5,
            width: 100,
            height: 100,
        };
        let clipped = Rect {
            x: 6,
            y: 5,
            width: 2,
            height: 3,
        };
        assert_eq!(c.edit(3, |_, _| Some(part)), Ok(Some(clipped)));
        let repaint = compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            repaint.area,
            Rect {
                x: 16,
                y: 15,
                width: 2,
                height: 3
            }
        );
        let outside = Rect {
            x: 8,
            y: 0,
            width: 4,
            height: 4,
        };
        assert_eq!(c.edit(3, |_, _| Some(outside)), Ok(None));
        // An edit that makes a pixel translucent lets the window under show
        // through, and the window stops hiding what is under it.
        let below = screen[(12 * W + 12) as usize];
        c.edit(3, |pixels, width| {
            // The hole is in the part's last row.
            pixels[(2 * width + 2) as usize] = 0;
            Some(Rect {
                x: 1,
                y: 1,
                width: 2,
                height: 2,
            })
        })
        .unwrap();
        compose_into(&mut c, &mut screen);
        assert_eq!(screen[(12 * W + 12) as usize], under[12 * 40 + 12]);
        assert_ne!(below, under[12 * 40 + 12]);
        assert!(!c.window(c.find(3).unwrap()).opaque);
        // The hole lets the pointer through, too.
        assert_eq!(c.hit(12, 12), Some(1));
        assert_eq!(c.hit(13, 12), Some(3));
    }

    #[test]
    fn a_covering_opaque_window_hides_what_is_under_it() {
        let under = image(21, 10 * 10, false);
        let cover = image(22, 30 * 30, true);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        c.add(1, 10, 10, 10, 10, &under, false).unwrap();
        c.add(2, 5, 5, 30, 30, &cover, true).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        compose_into(&mut c, &mut screen);
        c.changed(
            2,
            Rect {
                x: 6,
                y: 6,
                width: 12,
                height: 12,
            },
        )
        .unwrap();
        let repaint = compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            repaint.area,
            Rect {
                x: 11,
                y: 11,
                width: 12,
                height: 12
            }
        );
        assert_eq!((repaint.windows_drawn, repaint.windows_skipped), (1, 1));
        assert_eq!(repaint.pixels_written, 144);
    }

    #[test]
    fn refused_changes_leave_the_desktop_as_it_was() {
        let pixels = image(31, 8 * 8, false);
        let opaque = image(32, 8 * 8, true);
        let mut c = Compositor::<2>::new(W, H, BG).unwrap();
        c.add(1, 0, 0, 8, 8, &pixels, false).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut screen,
            depth: None,
        };
        c.compose(&mut target).unwrap();

        assert_eq!(c.add(0, 0, 0, 8, 8, &pixels, false), Err(Error::ZeroId));
        assert_eq!(
            c.add(1, 0, 0, 8, 8, &pixels, false),
            Err(Error::DuplicateId)
        );
        assert_eq!(
            c.add(2, 0, 0, 8, 9, &pixels, false),
            Err(Error::InvalidImage)
        );
        assert_eq!(
            c.add(2, 0, 0, 0, 8, &pixels, false),
            Err(Error::InvalidImage)
        );
        // Claimed opaque, but has translucent pixels.
        assert_eq!(
            c.add(2, 0, 0, 8, 8, &pixels, true),
            Err(Error::InvalidImage)
        );
        assert_eq!(
            c.add(2, MAX_OFFSET + 1, 0, 8, 8, &opaque, true),
            Err(Error::Position)
        );
        assert_eq!(c.move_to(1, 0, -MAX_OFFSET - 1), Err(Error::Position));
        assert_eq!(c.move_to(9, 0, 0), Err(Error::UnknownId));
        assert_eq!(c.raise(9), Err(Error::UnknownId));
        assert_eq!(c.remove(9), Err(Error::UnknownId));
        c.add(2, 0, 0, 8, 8, &opaque, true).unwrap();
        assert_eq!(c.add(3, 0, 0, 8, 8, &opaque, true), Err(Error::Full));
        assert_eq!(c.order().collect::<Vec<_>>(), [1, 2]);

        let mut short = vec![0u32; (W * H - 1) as usize];
        let mut bad = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut short,
            depth: None,
        };
        assert_eq!(c.compose(&mut bad), Err(Error::WrongTarget));
        let mut other = vec![0u32; (W * H) as usize];
        let mut small = Surface {
            width: W - 1,
            height: H,
            pitch: W,
            color: &mut other,
            depth: None,
        };
        assert_eq!(c.compose(&mut small), Err(Error::WrongTarget));
        assert!(short.iter().chain(other.iter()).all(|&p| p == 0));
        assert!(Compositor::<2>::new(0, H, BG).is_err());
        assert!(Compositor::<2>::new(W, MAX_SPAN + 1, BG).is_err());
    }

    #[test]
    fn windows_off_screen_damage_only_what_is_visible() {
        let pixels = image(41, 16 * 16, true);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        compose_into(&mut c, &mut screen);
        c.add(1, -100, -100, 16, 16, &pixels, true).unwrap();
        assert_eq!(compose_into(&mut c, &mut screen), None);
        c.move_to(1, W as i32 - 4, H as i32 - 3).unwrap();
        let repaint = compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            repaint.area,
            Rect {
                x: W - 4,
                y: H - 3,
                width: 4,
                height: 3
            }
        );
        assert_eq!(
            screen[(H as usize - 1) * W as usize + W as usize - 1],
            pixels[2 * 16 + 3]
        );
    }

    fn pack_fnv(screen: &[u32]) -> u64 {
        scene::fnv(|y, hash| {
            let row = &screen[(y * scene::WIDTH) as usize..((y + 1) * scene::WIDTH) as usize];
            row.iter().for_each(|p| hash.bytes(&p.to_le_bytes()));
        })
    }

    #[test]
    fn the_reference_desktop_has_its_published_numbers() {
        let mut images = vec![0u32; scene::IMAGE_PIXELS];
        scene::paint(&mut images).unwrap();
        let pixels = (scene::WIDTH * scene::HEIGHT) as usize;
        let mut screen = vec![0x0bad_f00du32; pixels];
        let mut target = Surface {
            width: scene::WIDTH,
            height: scene::HEIGHT,
            pitch: scene::WIDTH,
            color: &mut screen,
            depth: None,
        };
        let mut c = scene::build(&images).unwrap();
        let first = c.compose(&mut target).unwrap().unwrap();
        let first_fnv = pack_fnv(target.color);
        scene::step(&mut c).unwrap();
        let second = c.compose(&mut target).unwrap().unwrap();
        let second_fnv = pack_fnv(target.color);
        println!("first {first:?} {first_fnv:#018x}");
        println!("second {second:?} {second_fnv:#018x}");

        assert_eq!(
            (first_fnv, first.pixels_written),
            (scene::FIRST_FNV, scene::FIRST_WRITTEN)
        );
        let area = second.area;
        assert_eq!(
            [area.x, area.y, area.width, area.height].map(u64::from),
            [
                scene::SECOND_X,
                scene::SECOND_Y,
                scene::SECOND_W,
                scene::SECOND_H
            ]
        );
        assert_eq!(
            (
                second_fnv,
                second.pixels_written,
                second.windows_drawn as u64,
                second.windows_skipped as u64
            ),
            (
                scene::SECOND_FNV,
                scene::SECOND_WRITTEN,
                scene::SECOND_DRAWN,
                scene::SECOND_SKIPPED
            )
        );
        // The second checkpoint is the full picture of the final state.
        let mut fresh = vec![0u32; pixels];
        let mut whole = Surface {
            width: scene::WIDTH,
            height: scene::HEIGHT,
            pitch: scene::WIDTH,
            color: &mut fresh,
            depth: None,
        };
        let mut again = scene::build(&images).unwrap();
        scene::step(&mut again).unwrap();
        again.compose(&mut whole).unwrap().unwrap();
        assert_eq!(fresh, screen);
        // And run() gives the same, into a padded pitch.
        let pitch = scene::WIDTH + 7;
        let mut padded = vec![0x5555_5555u32; (pitch * scene::HEIGHT) as usize];
        let mut wide = Surface {
            width: scene::WIDTH,
            height: scene::HEIGHT,
            pitch,
            color: &mut padded,
            depth: None,
        };
        assert_eq!(scene::run(&images, &mut wide).unwrap(), (first, second));
        let wide_fnv = scene::fnv(|y, hash| {
            let start = (y * pitch) as usize;
            padded[start..start + scene::WIDTH as usize]
                .iter()
                .for_each(|p| hash.bytes(&p.to_le_bytes()));
        });
        assert_eq!(wide_fnv, scene::SECOND_FNV);
        assert!((0..scene::HEIGHT).all(|y| {
            padded[(y * pitch + scene::WIDTH) as usize..((y + 1) * pitch) as usize]
                .iter()
                .all(|&p| p == 0x5555_5555)
        }));
        // Window 4 is translucent and blends over opaque window 3.
        let (third, fourth) = (150 * 110 + 140 * 100, 150 * 110 + 140 * 100 + 90 * 150);
        assert_eq!(
            screen[(130 * scene::WIDTH + 260) as usize],
            gfx_raster::over(
                images[fourth + 10 * 100 + 10],
                images[third + 110 * 90 + 60]
            )
        );
        assert_ne!(images[fourth + 10 * 100 + 10] >> 24, 0xff);
        assert!(scene::paint(&mut images[..scene::IMAGE_PIXELS - 1]).is_err());
    }

    #[test]
    fn the_pointer_hits_the_top_visible_pixel() {
        let mut low = image(51, 20 * 20, true);
        let mut high = image(52, 20 * 20, false);
        // A fully transparent hole in the upper window at its (2, 3).
        high[3 * 20 + 2] = 0;
        low[0] = 0xff00_0000;
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        c.add(1, 0, 0, 20, 20, &low, true).unwrap();
        c.add(2, 10, 10, 20, 20, &high, false).unwrap();
        assert_eq!(c.hit(5, 5), Some(1));
        assert_eq!(c.hit(15, 15), Some(2));
        assert_eq!(c.hit(12, 13), Some(1), "through the hole");
        assert_eq!(c.hit(25, 25), Some(2));
        assert_eq!(c.hit(40, 40), None);
        assert_eq!(c.hit(-1, 0), None);
        assert_eq!(c.hit(i32::MIN, i32::MAX), None);
        // Partly transparent still counts as a hit.
        assert_ne!(high[5 * 20 + 5] >> 24, 0xff);
        assert_eq!(c.hit(15, 15), Some(2));
    }

    #[test]
    fn a_finer_image_covers_the_same_window() {
        // A window of 10 x 6 units over another, both of colours only.
        let mut under = vec![0xff00_00ff; 40 * 40];
        let mut over = vec![0; 40 * 24];
        let mut wm = Compositor::<4>::new(60, 40, 0xff00_0000).unwrap();
        wm.add_editable(1, 0, 0, 40, 40, &mut under, true).unwrap();
        over.fill(0xff11_1111);
        wm.add_editable(2, 5, 5, 10, 6, &mut over, true).unwrap();
        let paint = |pixels: &mut [u32], _| (0..).zip(pixels).for_each(|(n, px)| *px = 0xff00_0000 | n);
        wm.resize(2, 10, 6, paint).unwrap();
        for detail in [100, 125, 150, 400, 250, 100, 75, 100] {
            let before: Vec<u32> = wm.pixels(2).unwrap().to_vec();
            let (w0, h0) = (detailed(10, wm.detail(2).unwrap()), detailed(6, wm.detail(2).unwrap()));
            wm.set_detail(2, detail).unwrap();
            let (w, h) = (detailed(10, detail), detailed(6, detail));
            for y in 0..h {
                for x in 0..w {
                    let from = (y * h0 / h) * w0 + x * w0 / w;
                    assert_eq!(wm.pixels(2).unwrap()[(y * w + x) as usize], before[from as usize], "{detail} {x},{y}");
                }
            }
            assert_eq!(wm.hit(5, 5), Some(2));
            assert_eq!(wm.hit(14, 10), Some(2));
            assert_eq!(wm.hit(15, 10), Some(1));
            // A change is told in units, of an image in its own pixels.
            let changed = wm.edit(2, |pixels, row| {
                assert_eq!((row, pixels.len() as u32), (w, w * h));
                Some(Rect { x: 8, y: 0, width: 9, height: 2 })
            });
            assert_eq!(changed, Ok(Some(Rect { x: 8, y: 0, width: 2, height: 2 })));
        }
        // No room for more, and no size at all, change nothing.
        assert_eq!(wm.set_detail(2, 401), Err(Error::InvalidImage));
        assert_eq!(wm.set_detail(2, 0), Err(Error::InvalidImage));
        assert_eq!(wm.detail(2), Ok(100));
        // A clear pixel lets the pointer through, a whole unit of it.
        wm.set_detail(2, 200).unwrap();
        wm.edit(2, |pixels, row| {
            for at in [0, 1, row as usize, row as usize + 1] {
                pixels[at] = 0;
            }
            Some(Rect { x: 0, y: 0, width: 1, height: 1 })
        }).unwrap();
        assert_eq!((wm.hit(5, 5), wm.hit(6, 5)), (Some(1), Some(2)));
    }

    #[test]
    fn a_press_focuses_and_raises_and_focus_follows_removal() {
        let a = image(61, 10 * 10, true);
        let b = image(62, 10 * 10, true);
        let d = image(63, 10 * 10, true);
        let mut c = Compositor::<6>::new(W, H, BG).unwrap();
        let mut screen = vec![0u32; (W * H) as usize];
        c.add(1, 0, 0, 10, 10, &a, true).unwrap();
        c.add(2, 5, 5, 10, 10, &b, true).unwrap();
        c.add(3, 40, 30, 10, 10, &d, true).unwrap();
        assert_eq!(c.focused(), Some(3));
        compose_into(&mut c, &mut screen);

        assert_eq!(c.press(2, 2), Some(1));
        assert_eq!(
            (c.focused(), c.order().collect::<Vec<_>>()),
            (Some(1), vec![2, 3, 1])
        );
        // Raising repaints window 1, which now covers window 2's corner.
        let repaint = compose_into(&mut c, &mut screen).unwrap();
        assert_eq!(
            repaint.area,
            Rect {
                x: 0,
                y: 0,
                width: 10,
                height: 10
            }
        );
        assert_eq!(screen[(7 * W + 7) as usize], a[7 * 10 + 7]);

        assert_eq!(c.press(60, 2), None);
        assert_eq!(c.focused(), None);
        c.focus(2).unwrap();
        assert_eq!(c.focus(9), Err(Error::UnknownId));
        assert_eq!(c.focused(), Some(2));
        c.remove(2).unwrap();
        assert_eq!(c.focused(), Some(1));
        c.remove(3).unwrap();
        assert_eq!(c.focused(), Some(1));
        c.remove(1).unwrap();
        assert_eq!(c.focused(), None);
    }
}
