//! What surfaces show and how they lie over each other.

use alloc::{rc::Rc, vec, vec::Vec};
use core::cell::Cell;

use super::{
    DEEP, Desk, Done, NO_MEMORY, NO_REQUEST, Object, Server, Wrong,
    picture::{Change, Picture, Place, changes, near},
    place,
    shell::{Popup, Toplevel},
    wire::Words,
};

/// Memory the program shares, and how much of it is meant.
pub struct Pool<F> {
    pub file: F,
    pub size: Cell<u32>,
}

/// A picture in it.
pub struct Buffer<F> {
    pool: Rc<Pool<F>>,
    at: u32,
    width: i32,
    height: i32,
    row: u32,
    /// Whether it says how much is seen through it.
    alpha: bool,
}

/// No picture is wider or higher.
const LARGEST: i32 = 4096;

impl<F> Buffer<F> {
    pub fn new(pool: Rc<Pool<F>>, [at, width, height, row]: [i32; 4], alpha: bool) -> Option<Self> {
        if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) || row % 4 != 0 || row / 4 < width {
            return None;
        }
        let (at, row) = (u32::try_from(at).ok()?, row as u32);
        let end = row.checked_mul(height as u32)?.checked_add(at)?;
        (end <= pool.size.get()).then_some(Self { pool, at, width, height, row, alpha })
    }
    /// Pixels of a row from `x` on; false if they are not there.
    fn pixels<D: Desk<File = F>>(&self, desk: &D, x: i32, y: i32, to: &mut [u32], bytes: &mut Vec<u8>) -> bool {
        bytes.resize(to.len() * 4, 0);
        let at = u64::from(self.at) + u64::from(self.row) * y as u64 + x as u64 * 4;
        if !desk.read(&self.pool.file, at, bytes) {
            return false;
        }
        let solid = if self.alpha { 0 } else { 0xff00_0000 };
        for (to, from) in to.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *to = u32::from_le_bytes(*from) | solid;
        }
        true
    }
}

/// Where the pixel at `x`, `y` of what is shown is in a picture that is `turn`ed
/// so (`wl_output.transform`) and `width` by `height` large as it is.
fn turned(turn: u32, (width, height): (i32, i32), (x, y): (i32, i32)) -> (i32, i32) {
    // From how it is shown back to how it is stored.
    let wide = if turn & 1 == 0 { width } else { height };
    let x = if turn & 4 != 0 { wide - 1 - x } else { x };
    match turn & 3 {
        0 => (x, y),
        1 => (y, height - 1 - x),
        2 => (width - 1 - x, height - 1 - y),
        _ => (width - 1 - y, x),
    }
}

/// Which places take the pointer: the last that has it says so.
type Taking = Option<Rc<[(bool, Place)]>>;

/// What a program said about a surface since it was asked to show it.
pub struct State<F> {
    /// None in it: the surface shows nothing.
    buffer: Option<Option<(u32, Rc<Buffer<F>>)>>,
    /// What is new, on the surface and in the picture.
    damage: Place,
    in_picture: Place,
    callbacks: Vec<u32>,
    taking: Option<Taking>,
    scale: Option<i32>,
    turn: Option<u32>,
    /// How far the picture moves with it.
    offset: (i32, i32),
    pub geometry: Option<Place>,
}

impl<F> Default for State<F> {
    fn default() -> Self {
        Self { buffer: None, damage: Place::default(), in_picture: Place::default(), callbacks: Vec::new(), taking: None, scale: None, turn: None, offset: (0, 0), geometry: None }
    }
}

/// A surface that lies in another.
pub struct Within<F> {
    parent: u32,
    at: (i32, i32),
    next: Option<(i32, i32)>,
    /// It changes when its parent does; until then this is kept.
    together: bool,
    kept: State<F>,
}

pub enum Role<D: Desk> {
    None,
    Cursor,
    /// What goes with the pointer while something is dragged.
    Icon,
    Within(Within<D::File>),
    Toplevel(Toplevel<D::Window>),
    Popup(Popup),
}

pub struct Surface<D: Desk> {
    pub role: Role<D>,
    pub next: State<D::File>,
    picture: Option<Picture>,
    scale: i32,
    turn: u32,
    /// From the pointer, for an icon.
    pub offset: (i32, i32),
    taking: Taking,
    pub geometry: Option<Place>,
    /// Those that lie in it from below to above; 0 is this one itself.
    children: Vec<u32>,
    /// Its `xdg_surface`, and whether the program was told how large it is.
    pub xdg: Option<u32>,
    pub configured: bool,
}

impl<D: Desk> Default for Surface<D> {
    fn default() -> Self {
        Self { role: Role::None, next: State::default(), picture: None, scale: 1, turn: 0, offset: (0, 0), taking: None, geometry: None, children: vec![0], xdg: None, configured: false }
    }
}

impl<D: Desk> Surface<D> {
    pub fn window(&self) -> Option<&D::Window> {
        if let Role::Toplevel(top) = &self.role { top.window.as_ref() } else { None }
    }
    pub fn toplevel(&self) -> Option<u32> {
        if let Role::Toplevel(top) = &self.role { Some(top.object) } else { None }
    }
    pub fn is_shown(&self) -> bool {
        self.picture.is_some()
    }
    fn parent(&self) -> Option<u32> {
        match &self.role {
            Role::Within(within) => Some(within.parent),
            Role::Popup(popup) => popup.parent,
            _ => None,
        }
    }
    fn takes(&self, x: i32, y: i32) -> bool {
        self.picture.as_ref().is_some_and(|picture| picture.whole().has(x, y))
            && self.taking.as_ref().is_none_or(|all| all.iter().rev().find(|(_, place)| place.has(x, y)).is_some_and(|&(adds, _)| adds))
    }
}

impl<D: Desk> Server<D> {
    pub(super) fn surface_request(&mut self, id: u32, code: u16, words: &mut Words<'_>) -> Done {
        let short = |()| (id, NO_REQUEST, "the request is too short");
        match code {
            0 => {
                self.forget(id);
                self.gone(id);
            }
            1 => {
                let buffer = words.number().map_err(short)?;
                let (x, y) = (near(words.signed().map_err(short)?), near(words.signed().map_err(short)?));
                let buffer = match self.objects.get(&buffer) {
                    Some((Object::Buffer(picture), _)) => Some((buffer, picture.clone())),
                    None if buffer == 0 => None,
                    _ => return Err((1, super::NO_OBJECT, "that is no picture")),
                };
                let next = &mut self.surface(id)?.next;
                next.buffer = Some(buffer);
                next.offset = (x, y);
            }
            2 | 9 => {
                let place = place(words).map_err(short)?;
                let next = &mut self.surface(id)?.next;
                let damage = if code == 2 { &mut next.damage } else { &mut next.in_picture };
                *damage = damage.around(&place);
            }
            3 => {
                let callback = words.number().map_err(short)?;
                self.add(callback, Object::Callback, 1)?;
                self.surface(id)?.next.callbacks.push(callback);
            }
            // What can't be seen through is seen by looking at it.
            4 => {}
            5 => {
                let region = words.number().map_err(short)?;
                let taking = match self.objects.get(&region) {
                    Some((Object::Region(all), _)) => Some(all.as_slice().into()),
                    None if region == 0 => None,
                    _ => return Err((1, super::NO_OBJECT, "that is no region")),
                };
                self.surface(id)?.next.taking = Some(taking);
            }
            6 => return self.commit(id),
            7 => {
                let turn = words.number().map_err(short)?;
                if turn > 7 {
                    return Err((id, 1, "a picture can't be turned so"));
                }
                self.surface(id)?.next.turn = Some(turn);
            }
            8 => {
                let scale = words.signed().map_err(short)?;
                if !(1..=16).contains(&scale) {
                    return Err((id, 0, "a picture can't be so much larger"));
                }
                self.surface(id)?.next.scale = Some(scale);
            }
            _ => return Err((id, NO_REQUEST, "there is no such request")),
        }
        Ok(())
    }

    /// `wl_subcompositor.get_subsurface`
    pub(super) fn lay_within(&mut self, by: u32, id: u32, parent: u32) -> Done {
        if !matches!(self.surface(id)?.role, Role::None) {
            return Err((by, 0, "the surface is something else"));
        }
        self.surface(parent)?;
        // Neither within itself nor too deep, whatever lies in it already.
        let mut above = 1;
        let mut at = Some(parent);
        while let Some(surface) = at {
            above += 1;
            if surface == id || above > DEEP {
                return Err((by, 0, "surfaces lie too deep in each other"));
            }
            at = self.surfaces.get(&surface).and_then(Surface::parent);
        }
        if above + self.depth(id) > DEEP {
            return Err((by, 0, "surfaces lie too deep in each other"));
        }
        self.surface(id)?.role = Role::Within(Within { parent, at: (0, 0), next: None, together: true, kept: State::default() });
        self.surface(parent)?.children.push(id);
        Ok(())
    }
    fn depth(&self, id: u32) -> usize {
        let Some(surface) = self.surfaces.get(&id) else { return 0 };
        1 + surface.children.iter().filter(|&&child| child != 0).map(|&child| self.depth(child)).max().unwrap_or(0)
    }

    pub(super) fn subsurface_request(&mut self, id: u32, surface: u32, code: u16, words: &mut Words<'_>) -> Done {
        let short = |()| (id, NO_REQUEST, "the request is too short");
        if code == 0 {
            self.take_out(surface);
            self.gone(id);
            return Ok(());
        }
        let Some(Role::Within(within)) = self.surfaces.get_mut(&surface).map(|s| &mut s.role) else { return Ok(()) };
        let parent = within.parent;
        match code {
            1 => within.next = Some((near(words.signed().map_err(short)?), near(words.signed().map_err(short)?))),
            2 | 3 => {
                let sibling = words.number().map_err(short)?;
                let mark = if sibling == parent { 0 } else { sibling };
                let children = &mut self.surface(parent)?.children;
                if sibling == surface || !children.contains(&mark) {
                    return Err((id, 0, "that surface is not beside it"));
                }
                children.retain(|&child| child != surface);
                let at = children.iter().position(|&child| child == mark).unwrap_or(0);
                children.insert(at + usize::from(code == 2), surface);
                self.mark(parent);
            }
            4 => within.together = true,
            5 => {
                within.together = false;
                if !self.is_together(surface) {
                    let kept = self.kept(surface);
                    self.apply(surface, kept)?;
                }
            }
            _ => return Err((id, NO_REQUEST, "there is no such request")),
        }
        Ok(())
    }
    fn kept(&mut self, id: u32) -> State<D::File> {
        match self.surfaces.get_mut(&id).map(|s| &mut s.role) {
            Some(Role::Within(within)) => core::mem::take(&mut within.kept),
            _ => State::default(),
        }
    }
    /// Whether it only changes with its parent.
    fn is_together(&self, id: u32) -> bool {
        match self.surfaces.get(&id).map(|s| &s.role) {
            Some(Role::Within(within)) => within.together || self.is_together(within.parent),
            _ => false,
        }
    }

    /// A surface lies in no other any more.
    fn take_out(&mut self, id: u32) {
        let Some(parent) = self.surfaces.get(&id).and_then(|s| if let Role::Within(within) = &s.role { Some(within.parent) } else { None }) else { return };
        self.mark(parent);
        if let Some(parent) = self.surfaces.get_mut(&parent) {
            parent.children.retain(|&child| child != id);
        }
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.role = Role::None;
        }
    }

    /// A surface is no more.
    fn forget(&mut self, id: u32) {
        self.take_out(id);
        self.end_role(id);
        let Some(surface) = self.surfaces.remove(&id) else { return };
        for child in surface.children.into_iter().filter(|&child| child != 0) {
            if let Some(child) = self.surfaces.get_mut(&child) {
                child.role = Role::None;
            }
        }
        for popup in self.surfaces.values_mut() {
            if let Role::Popup(popup) = &mut popup.role
                && popup.parent == Some(id)
            {
                popup.parent = None;
            }
        }
        self.unseen(id);
    }
    /// It is not to be seen any more: neither pointer nor keyboard is there.
    pub(super) fn unseen(&mut self, id: u32) {
        self.drag_without(id);
        if self.over_surface == Some(id) {
            self.over_surface = None;
            self.buttons = 0;
        }
        if self.focus == Some(id) {
            self.focus = None;
        }
    }

    // What the program wants to be seen.

    fn commit(&mut self, id: u32) -> Done {
        let state = core::mem::take(&mut self.surface(id)?.next);
        if self.is_together(id) {
            if let Some(Role::Within(within)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) {
                let kept = &mut within.kept;
                let old = if state.buffer.is_some() { kept.buffer.take().flatten() } else { None };
                kept.buffer = state.buffer.or_else(|| kept.buffer.take());
                kept.damage = kept.damage.around(&state.damage);
                kept.in_picture = kept.in_picture.around(&state.in_picture);
                kept.callbacks.extend(state.callbacks);
                kept.taking = state.taking.or_else(|| kept.taking.take());
                kept.scale = state.scale.or(kept.scale);
                kept.turn = state.turn.or(kept.turn);
                if let Some(old) = old {
                    self.release(&old);
                }
            }
            return Ok(());
        }
        self.apply(id, state)?;
        self.shell_commit(id)
    }

    fn release(&mut self, (id, buffer): &(u32, Rc<Buffer<D::File>>)) {
        if matches!(self.objects.get(id), Some((Object::Buffer(now), _)) if Rc::ptr_eq(now, buffer)) {
            self.send(super::Message::new(*id, 0));
        }
    }

    fn apply(&mut self, id: u32, state: State<D::File>) -> Done {
        let Some(surface) = self.surfaces.get_mut(&id) else { return Ok(()) };
        surface.scale = state.scale.unwrap_or(surface.scale);
        surface.turn = state.turn.unwrap_or(surface.turn);
        let shifted = matches!(surface.role, Role::Icon) && state.offset != (0, 0);
        surface.offset = (near(surface.offset.0.saturating_add(state.offset.0)), near(surface.offset.1.saturating_add(state.offset.1)));
        surface.taking = state.taking.unwrap_or_else(|| surface.taking.take());
        let before = surface.picture.as_ref().map(Picture::whole);
        let moved = state.geometry.is_some_and(|new| surface.geometry.replace(new) != Some(new));
        let mut area = Place::default();
        match state.buffer {
            Some(Some(attached)) => {
                area = Self::copy(&self.desk, surface, &attached.1, &state.damage, &state.in_picture)?;
                self.release(&attached);
            }
            Some(None) => surface.picture = None,
            None => {}
        }
        self.frames.extend(state.callbacks);
        let Some(surface) = self.surfaces.get(&id) else { return Ok(()) };
        if moved || shifted || before != surface.picture.as_ref().map(Picture::whole) {
            self.mark(id);
        } else if !area.is_empty()
            && let Some((top, x, y)) = self.origin(id)
        {
            self.mark_place(top, area.moved(x, y));
        }
        for child in self.surfaces.get(&id).map(|s| s.children.clone()).unwrap_or_default() {
            let Some(Role::Within(within)) = self.surfaces.get_mut(&child).map(|s| &mut s.role) else { continue };
            let next = within.next.take().filter(|next| *next != within.at);
            if let Some(next) = next {
                within.at = next;
                self.mark(id);
            }
            if self.is_together(child) {
                let kept = self.kept(child);
                self.apply(child, kept)?;
            }
        }
        Ok(())
    }

    /// Have the surface show what is new in a picture: where that is.
    fn copy(desk: &D, surface: &mut Surface<D>, buffer: &Buffer<D::File>, damage: &Place, in_picture: &Place) -> Result<Place, Wrong> {
        let (width, height) = if surface.turn & 1 == 0 { (buffer.width, buffer.height) } else { (buffer.height, buffer.width) };
        let (width, height) = ((width / surface.scale).max(1), (height / surface.scale).max(1));
        let plain = surface.turn == 0 && surface.scale == 1;
        let area = match &surface.picture {
            Some(picture) if (picture.width, picture.height) == (width, height) => {
                if plain { damage.around(in_picture) } else { picture.whole() }
            }
            _ => {
                surface.picture = Some(Picture::new(width, height).ok_or((1, NO_MEMORY, "there is no memory for the picture"))?);
                Place::new(0, 0, width, height)
            }
        };
        let Some(picture) = &mut surface.picture else { return Ok(Place::default()) };
        let area = area.common(&picture.whole());
        let lost = (1, NO_MEMORY, "the picture is not in its pool any more");
        let mut bytes = Vec::new();
        if plain {
            for y in area.top..area.bottom {
                if !buffer.pixels(desk, area.left, y, picture.row_mut(y, area.left, area.right), &mut bytes) {
                    return Err(lost);
                }
            }
            return Ok(area);
        }
        let mut stored = Picture::new(buffer.width, buffer.height).ok_or((1, NO_MEMORY, "there is no memory for the picture"))?;
        for y in 0..buffer.height {
            if !buffer.pixels(desk, 0, y, stored.row_mut(y, 0, buffer.width), &mut bytes) {
                return Err(lost);
            }
        }
        for y in area.top..area.bottom {
            for (x, to) in (area.left..area.right).zip(picture.row_mut(y, area.left, area.right)) {
                let (x, y) = turned(surface.turn, (buffer.width, buffer.height), (x * surface.scale, y * surface.scale));
                *to = stored.pixels[(y * buffer.width + x) as usize];
            }
        }
        Ok(area)
    }

    // Where they are.

    /// The window a surface is in: its toplevel's surface.
    pub(super) fn root(&self, id: u32) -> Option<u32> {
        let mut at = id;
        loop {
            let surface = self.surfaces.get(&at)?;
            match surface.role {
                Role::Toplevel(_) => return Some(at),
                Role::Icon => return self.icon_at().map(|(window, ..)| window),
                _ => {}
            }
            at = surface.parent()?;
        }
    }
    /// What it shows with all that lies in it.
    pub(super) fn extent(&self, id: u32) -> Place {
        let Some(surface) = self.surfaces.get(&id) else { return Place::default() };
        let Some(picture) = &surface.picture else { return Place::default() };
        surface.children.iter().fold(picture.whole(), |all, child| match self.surfaces.get(child).map(|s| &s.role) {
            Some(Role::Within(within)) => all.around(&self.extent(*child).moved(within.at.0, within.at.1)),
            _ => all,
        })
    }
    /// The part of it that is the window, without its shadow.
    pub(super) fn window_of(&self, id: u32) -> Place {
        let whole = self.extent(id);
        self.surfaces.get(&id).and_then(|s| s.geometry).map(|place| place.common(&whole)).filter(|place| !place.is_empty()).unwrap_or(whole)
    }
    /// In which window a surface is, and where its corner is there.
    pub(super) fn origin(&self, id: u32) -> Option<(u32, i32, i32)> {
        let surface = self.surfaces.get(&id)?;
        match &surface.role {
            Role::Toplevel(_) => {
                let window = self.window_of(id);
                Some((id, -window.left, -window.top))
            }
            Role::Within(within) => self.origin(within.parent).map(|(top, x, y)| (top, x + within.at.0, y + within.at.1)),
            Role::Popup(popup) => {
                let parent = popup.parent?;
                let ((top, x, y), base, own) = (self.origin(parent)?, self.window_of(parent), self.window_of(id));
                Some((top, x + base.left + popup.place.left - own.left, y + base.top + popup.place.top - own.top))
            }
            Role::Icon => self.icon_at(),
            _ => None,
        }
    }
    /// It and what lies in it, from below to above, with their corners.
    fn tree(&self, id: u32, x: i32, y: i32, out: &mut Vec<(u32, i32, i32)>) {
        let Some(surface) = self.surfaces.get(&id).filter(|s| s.is_shown()) else { return };
        for &child in &surface.children {
            if child == 0 {
                out.push((id, x, y));
            } else if let Some(Role::Within(within)) = self.surfaces.get(&child).map(|s| &s.role) {
                self.tree(child, x + within.at.0, y + within.at.1, out);
            }
        }
    }
    /// All that is seen in a window.
    fn layers(&self, window: u32) -> Vec<(u32, i32, i32)> {
        let mut out = Vec::new();
        for id in core::iter::once(window).chain(self.popups.iter().copied()) {
            if let Some((top, x, y)) = self.origin(id)
                && top == window
            {
                self.tree(id, x, y, &mut out);
            }
        }
        out
    }
    /// Who has the pointer at a place of a window, and where in it that is.
    pub(super) fn surface_at(&self, window: u32, at: (i32, i32)) -> Option<(u32, (i32, i32))> {
        self.layers(window).into_iter().rev().map(|(id, x, y)| (id, (at.0 - x, at.1 - y))).find(|&(id, (x, y))| self.surfaces.get(&id).is_some_and(|s| s.takes(x, y)))
    }

    // Showing it.

    /// Everything in the window of a surface is to be drawn again.
    pub(super) fn mark(&mut self, id: u32) {
        if let Some(top) = self.root(id) {
            self.mark_place(top, Place::new(0, 0, self.screen.0, self.screen.1));
        }
    }
    pub(super) fn mark_place(&mut self, top: u32, place: Place) {
        if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&top).map(|s| &mut s.role) {
            top.changed = top.changed.around(&place);
        }
    }

    /// A window has to be painted.
    pub(super) fn is_changed(&self) -> bool {
        self.surfaces.values().any(|s| s.window().is_some() && matches!(&s.role, Role::Toplevel(top) if !top.changed.is_empty()))
    }

    pub(super) fn paint(&mut self) {
        // What is under the pointer may be another now.
        if let Some((window, at)) = self.pointer_at.filter(|_| self.buttons == 0) {
            self.moves(window, at);
        }
        let windows: Vec<u32> = self.surfaces.iter().filter(|(_, s)| s.window().is_some()).map(|(&id, _)| id).collect();
        for id in windows {
            let mut layers = self.layers(id);
            if let (Some(icon), Some((_, x, y))) = (self.icon_over(id), self.icon_at()) {
                self.tree(icon, x, y, &mut layers);
            }
            let mut pictures = match self.surfaces.get_mut(&id).map(|s| &mut s.role) {
                Some(Role::Toplevel(top)) if !top.changed.is_empty() => (core::mem::take(&mut top.picture), core::mem::take(&mut top.shown), core::mem::take(&mut top.changed)),
                _ => continue,
            };
            let (picture, shown, changed) = &mut pictures;
            picture.fill(changed, 0xff00_0000);
            for (layer, x, y) in layers {
                if let Some(above) = self.surfaces.get(&layer).and_then(|s| s.picture.as_ref()) {
                    picture.lay(above, x, y, changed);
                }
            }
            if let Some(window) = self.surfaces.get(&id).and_then(Surface::window) {
                let desk = &mut self.desk;
                changes(shown, picture, changed, |change| match change {
                    Change::Plain(place, colour) => desk.plain(window, &place, colour),
                    Change::Pixels(place, pixels) => desk.pixels(window, &place, pixels),
                });
                desk.show(window);
            }
            if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) {
                (top.picture, top.shown) = (pictures.0, pictures.1);
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::turned;

    #[test]
    fn a_turned_picture_is_seen_upright() {
        // Stored 3 wide and 2 high: every pixel is used once.
        for turn in 0..8 {
            let (wide, high) = if turn & 1 == 0 { (3, 2) } else { (2, 3) };
            let mut all: Vec<_> = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).map(|at| turned(turn, (3, 2), at)).collect();
            all.sort_unstable();
            assert_eq!(all, [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1)], "{turn}");
        }
        assert_eq!(turned(2, (3, 2), (0, 0)), (2, 1));
        assert_eq!(turned(4, (3, 2), (0, 0)), (2, 0));
        // The program turned it a quarter against the clock: what is seen first
        // is at the bottom left of what it stored.
        assert_eq!(turned(1, (3, 2), (0, 0)), (0, 1));
        assert_eq!(turned(3, (3, 2), (0, 0)), (2, 0));
    }
}
