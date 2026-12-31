//! `xdg_wm_base`: windows, and the menus that lie over them.

use alloc::{string::String, vec::Vec};

use super::{
    Desk, Done, NO_REQUEST, Object, Server,
    picture::{Picture, Place, near},
    place,
    surface::{Role, Surface},
    wire::{Message, Words},
};

/// The smallest window WolfOS has.
const SMALLEST: (i32, i32) = (64, 48);

pub struct Toplevel<W> {
    pub object: u32,
    version: u32,
    title: String,
    pub window: Option<W>,
    /// How large the window is.
    size: (i32, i32),
    active: bool,
    /// WolfOS had no window for it.
    refused: bool,
    /// The person made it another size, which the program was told with this
    /// number and has not heard yet.
    asked: Option<u32>,
    /// The size it was to have last.
    tried: Option<(i32, i32)>,
    /// What is in the window, what of that was sent, and where they differ.
    pub picture: Picture,
    pub shown: Picture,
    pub changed: Place,
}

pub struct Popup {
    object: u32,
    pub parent: Option<u32>,
    /// From the corner of its parent's window.
    pub place: Place,
    positioner: Positioner,
    grabs: bool,
}

/// Where a menu is to be: beside a place of its parent, and what to do if it
/// does not fit there.
#[derive(Clone, Copy, Default)]
pub struct Positioner {
    size: (i32, i32),
    beside: Place,
    anchor: u32,
    gravity: u32,
    adjust: u32,
    offset: (i32, i32),
}

/// Which way each of `anchor` and `gravity` points.
fn way(edge: u32) -> (i32, i32) {
    match edge {
        1 => (0, -1),
        2 => (0, 1),
        3 => (-1, 0),
        4 => (1, 0),
        5 => (-1, -1),
        6 => (-1, 1),
        7 => (1, -1),
        8 => (1, 1),
        _ => (0, 0),
    }
}

impl Positioner {
    /// The place within `room`, both from the parent's corner.
    fn place(&self, room: &Place) -> Place {
        let (anchor, gravity) = (way(self.anchor), way(self.gravity));
        let across = One { from: self.beside.left, to: self.beside.right, anchor: anchor.0, gravity: gravity.0, offset: self.offset.0, size: self.size.0 };
        let down = One { from: self.beside.top, to: self.beside.bottom, anchor: anchor.1, gravity: gravity.1, offset: self.offset.1, size: self.size.1 };
        let (x, width) = across.fit((room.left, room.right), self.adjust & 1 != 0, self.adjust & 4 != 0, self.adjust & 16 != 0);
        let (y, height) = down.fit((room.top, room.bottom), self.adjust & 2 != 0, self.adjust & 8 != 0, self.adjust & 32 != 0);
        Place::new(x, y, width, height)
    }
}

/// The same for one of both directions.
struct One {
    from: i32,
    to: i32,
    anchor: i32,
    gravity: i32,
    offset: i32,
    size: i32,
}

impl One {
    fn at(&self, turned: bool) -> i32 {
        let sign = if turned { -1 } else { 1 };
        let point = match self.anchor * sign {
            -1 => self.from,
            1 => self.to,
            _ => self.from + (self.to - self.from) / 2,
        };
        let point = point + self.offset * sign;
        match self.gravity * sign {
            -1 => point - self.size,
            1 => point,
            _ => point - self.size / 2,
        }
    }
    /// Where it begins and how large it is.
    fn fit(&self, (low, high): (i32, i32), slides: bool, turns: bool, shrinks: bool) -> (i32, i32) {
        let fits = |at: i32| at >= low && at + self.size <= high;
        let mut at = self.at(false);
        if fits(at) {
            return (at, self.size);
        }
        if turns && fits(self.at(true)) {
            return (self.at(true), self.size);
        }
        if slides {
            // Its beginning is what must be seen.
            at = at.min(high - self.size).max(low);
        }
        if shrinks && !fits(at) {
            let (begin, end) = (at.max(low), (at + self.size).min(high));
            if end > begin {
                return (begin, end - begin);
            }
        }
        (at, self.size)
    }
}

impl<D: Desk> Server<D> {
    pub(super) fn shell_request(&mut self, id: u32, code: u16, words: &mut Words<'_>) -> Done {
        let short = |()| (id, NO_REQUEST, "the request is too short");
        let unknown = Err((id, NO_REQUEST, "there is no such request"));
        let Some((object, version)) = self.objects.get(&id).cloned() else { return Ok(()) };
        let mut number = || words.number().map_err(short);
        match (object, code) {
            (Object::WmBase | Object::Positioner(_), 0) => self.gone(id),
            (Object::WmBase, 1) => {
                let new = number()?;
                self.add(new, Object::Positioner(Positioner::default()), version)?;
            }
            (Object::WmBase, 2) => {
                let (new, surface) = (number()?, number()?);
                if self.surface(surface)?.xdg.is_some() || !matches!(self.surface(surface)?.role, Role::None) {
                    return Err((id, 0, "the surface is something else"));
                }
                self.add(new, Object::XdgSurface(surface), version)?;
                self.surface(surface)?.xdg = Some(new);
            }
            // `pong`: nobody asked.
            (Object::WmBase, 3) => {}
            (Object::Positioner(mut positioner), _) => {
                match code {
                    1 => positioner.size = (near(words.signed().map_err(short)?), near(words.signed().map_err(short)?)),
                    2 => positioner.beside = place(words).map_err(short)?,
                    3 => positioner.anchor = number()?,
                    4 => positioner.gravity = number()?,
                    5 => positioner.adjust = number()?,
                    6 => positioner.offset = (near(words.signed().map_err(short)?), near(words.signed().map_err(short)?)),
                    // Its parent moves only with it.
                    7..=9 => {}
                    _ => return unknown,
                }
                if code == 1 && (positioner.size.0 <= 0 || positioner.size.1 <= 0) {
                    return Err((id, 0, "a menu of no size"));
                }
                self.objects.insert(id, (Object::Positioner(positioner), version));
            }
            (Object::XdgSurface(surface), 0) => {
                if let Some(surface) = self.surfaces.get_mut(&surface) {
                    surface.xdg = None;
                }
                self.gone(id);
            }
            (Object::XdgSurface(surface), 1) => {
                let new = number()?;
                if !matches!(self.surface(surface)?.role, Role::None) {
                    return Err((id, 2, "the surface is a window already"));
                }
                self.add(new, Object::Toplevel(surface), version)?;
                self.surface(surface)?.role = Role::Toplevel(Toplevel {
                    object: new,
                    version,
                    title: String::new(),
                    window: None,
                    size: (0, 0),
                    active: false,
                    refused: false,
                    asked: None,
                    tried: None,
                    picture: Picture::default(),
                    shown: Picture::default(),
                    changed: Place::default(),
                });
            }
            (Object::XdgSurface(surface), 2) => {
                let [new, parent, positioner] = [number()?, number()?, number()?];
                let parent = match self.objects.get(&parent) {
                    Some((Object::XdgSurface(parent), _)) if *parent != surface => *parent,
                    _ => return Err((id, 3, "a menu of nothing")),
                };
                let Some((Object::Positioner(positioner), _)) = self.objects.get(&positioner).cloned() else { return Err((id, 5, "a menu without a place")) };
                if !matches!(self.surface(surface)?.role, Role::None) || positioner.size == (0, 0) {
                    return Err((id, 5, "a menu without a place"));
                }
                // Each menu may have another, but not without an end.
                let mut deep = 0;
                let mut at = Some(parent);
                while let Some(Role::Popup(popup)) = at.and_then(|at| self.surfaces.get(&at)).map(|s| &s.role) {
                    deep += 1;
                    at = popup.parent;
                }
                if deep >= super::DEEP || at == Some(surface) {
                    return Err((id, 3, "too many menus in each other"));
                }
                self.add(new, Object::Popup(surface), version)?;
                self.surface(surface)?.role = Role::Popup(Popup { object: new, parent: Some(parent), place: Place::default(), positioner, grabs: false });
                self.popups.push(surface);
            }
            (Object::XdgSurface(surface), 3) => {
                let place = place(words).map_err(short)?;
                if place.is_empty() {
                    return Err((id, 3, "a window of no size"));
                }
                self.surface(surface)?.next.geometry = Some(place);
            }
            (Object::XdgSurface(surface), 4) => {
                let serial = number()?;
                if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&surface).map(|s| &mut s.role)
                    && top.asked.is_some_and(|asked| serial.wrapping_sub(asked) < 1 << 31)
                {
                    top.asked = None;
                }
            }
            (Object::Toplevel(surface) | Object::Popup(surface), 0) => {
                self.end_role(surface);
                self.gone(id);
            }
            (Object::Toplevel(surface), 2) => {
                let title = words.text().map_err(short)?.unwrap_or_default();
                if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&surface).map(|s| &mut s.role) {
                    if let Some(window) = &top.window {
                        self.desk.title(window, &title);
                    }
                    top.title = title;
                }
            }
            // Its parent, its name, its menu, moving it and changing its size with
            // the pointer: that is done at the frame WolfOS gives it. How small and
            // large it may be: it is asked, and may answer with another size.
            (Object::Toplevel(_), 1 | 3..=8 | 13) => {}
            // Large ones are the person's to make; it is told how large it is.
            (Object::Toplevel(surface), 9..=12) => {
                if self.surface(surface)?.configured {
                    self.configure(surface);
                }
            }
            (Object::Popup(surface), 1) => {
                if let Role::Popup(popup) = &mut self.surface(surface)?.role {
                    popup.grabs = true;
                }
            }
            (Object::Popup(surface), 2) => {
                let (positioner, token) = (number()?, number()?);
                let Some((Object::Positioner(new), _)) = self.objects.get(&positioner).cloned() else { return Err((id, 1, "that is no place")) };
                if let Role::Popup(popup) = &mut self.surface(surface)?.role {
                    popup.positioner = new;
                }
                self.send(Message::new(id, 2).number(token));
                self.configure(surface);
            }
            _ => return unknown,
        }
        Ok(())
    }

    /// Tell the program how large its window is, or where its menu.
    fn configure(&mut self, id: u32) {
        let Some(surface) = self.surfaces.get(&id) else { return };
        let Some(xdg) = surface.xdg else { return };
        match &surface.role {
            Role::Toplevel(top) => {
                let (width, height) = if top.window.is_some() { top.size } else { (0, 0) };
                // `activated`
                let states: &[u32] = if top.active { &[4] } else { &[] };
                let (object, version) = (top.object, top.version);
                if version >= 4 {
                    self.send(Message::new(object, 2).signed(self.screen.0).signed(self.screen.1));
                }
                self.send(Message::new(object, 0).signed(width).signed(height).numbers(states));
            }
            Role::Popup(popup) => {
                let (object, positioner) = (popup.object, popup.positioner);
                // All of the window it is in, from the corner of its parent.
                let parent = popup.parent.and_then(|parent| Some((self.origin(parent)?, self.window_of(parent))));
                let room = parent.and_then(|((top, x, y), base)| {
                    let Some(Role::Toplevel(top)) = self.surfaces.get(&top).map(|s| &s.role) else { return None };
                    Some(Place::new(0, 0, top.size.0, top.size.1).moved(-(x + base.left), -(y + base.top)))
                });
                let place = positioner.place(&room.unwrap_or(Place::new(0, 0, self.screen.0, self.screen.1)));
                if let Some(Role::Popup(popup)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) {
                    popup.place = place;
                }
                self.mark(id);
                self.send(Message::new(object, 0).signed(place.left).signed(place.top).signed(place.width()).signed(place.height()));
            }
            _ => return,
        }
        let serial = self.next_serial();
        self.send(Message::new(xdg, 0).number(serial));
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.configured = true;
            if let Role::Toplevel(top) = &mut surface.role
                && top.asked.is_some()
            {
                top.asked = Some(serial);
            }
        }
    }

    /// A surface was shown anew: have a window for it, as large as it is.
    pub(super) fn shell_commit(&mut self, id: u32) -> Done {
        let Some(surface) = self.surfaces.get(&id) else { return Ok(()) };
        if matches!(surface.role, Role::None | Role::Cursor | Role::Icon | Role::Within(_)) {
            return Ok(());
        }
        if !surface.is_shown() {
            // Before the first picture, or when there is to be none any more.
            let had = matches!(&surface.role, Role::Toplevel(top) if top.window.is_some());
            if had {
                self.close(id);
            } else if !surface.configured {
                self.configure(id);
            }
            return Ok(());
        }
        if !surface.configured {
            return Err((surface.xdg.unwrap_or(1), 3, "a picture before the program was told its size"));
        }
        let place = self.window_of(id);
        let wanted = (place.width().clamp(SMALLEST.0, self.screen.0), place.height().clamp(SMALLEST.1, self.screen.1));
        let grabs = matches!(&surface.role, Role::Popup(popup) if popup.grabs);
        if grabs && self.root(id).is_some_and(|top| self.focus.is_some_and(|focus| self.root(focus) == Some(top))) {
            self.focus_on(Some(id));
        }
        let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) else { return Ok(()) };
        match &top.window {
            Some(window) => {
                if top.size != wanted && top.asked.is_none() && top.tried != Some(wanted) {
                    self.desk.resize(window, wanted);
                    top.tried = Some(wanted);
                    return self.sized(id, wanted);
                }
            }
            None if top.refused => {}
            None => {
                top.window = self.desk.open(if top.title.is_empty() { "Linux" } else { &top.title }, wanted);
                if top.window.is_none() {
                    // As if the person did not want it.
                    top.refused = true;
                    let object = top.object;
                    self.send(Message::new(object, 1));
                    return Ok(());
                }
                return self.sized(id, wanted);
            }
        }
        Ok(())
    }

    /// The window is empty, and so large.
    fn sized(&mut self, id: u32, size: (i32, i32)) -> Done {
        if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) {
            let new = || Picture::new(size.0, size.1).ok_or((1, super::NO_MEMORY, "there is no memory for the window"));
            // Both go before others come.
            (top.picture, top.shown) = (Picture::default(), Picture::default());
            (top.picture, top.shown) = (new()?, new()?);
            top.size = size;
        }
        self.mark(id);
        Ok(())
    }

    /// The window has another size, by the person or as the program wanted.
    pub(super) fn resized(&mut self, id: u32, size: (i32, i32)) {
        let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&id).map(|s| &mut s.role) else { return };
        if top.size == size {
            top.tried = None;
            return;
        }
        let size = (size.0.clamp(1, self.screen.0), size.1.clamp(1, self.screen.1));
        top.asked = Some(0);
        if self.sized(id, size).is_err() {
            // It can't be shown: as if it were closed.
            self.over = true;
            return;
        }
        self.configure(id);
    }

    pub(super) fn set_active(&mut self, id: u32, on: bool) {
        if let Some(Role::Toplevel(top)) = self.surfaces.get_mut(&id).map(|s| &mut s.role)
            && core::mem::replace(&mut top.active, on) != on
        {
            self.configure(id);
        }
    }

    /// The menus of a window are not wanted any more.
    pub(super) fn dismiss(&mut self, window: u32) {
        // The last first, as programs take them away.
        let popups: Vec<u32> = self.popups.iter().rev().copied().filter(|&id| self.root(id) == Some(window)).collect();
        for id in popups {
            if let Some(Role::Popup(popup)) = self.surfaces.get(&id).map(|s| &s.role)
                && popup.grabs
            {
                let object = popup.object;
                self.send(Message::new(object, 1));
            }
        }
    }

    /// The window goes; the program may have another for the same surface.
    fn close(&mut self, id: u32) {
        self.drag_without(id);
        if self.focus.and_then(|focus| self.root(focus)) == Some(id) {
            self.focus = None;
        }
        if self.over_surface.and_then(|over| self.root(over)) == Some(id) {
            self.over_surface = None;
            self.buttons = 0;
        }
        if self.pointer_at.is_some_and(|(window, _)| window == id) {
            self.pointer_at = None;
        }
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.configured = false;
            if let Role::Toplevel(top) = &mut surface.role {
                top.window = None;
                (top.picture, top.shown) = (Picture::default(), Picture::default());
                (top.active, top.asked, top.tried) = (false, None, None);
            }
        }
    }

    /// A surface is no window or menu any more.
    pub(super) fn end_role(&mut self, id: u32) {
        match self.surfaces.get(&id).map(|s| &s.role) {
            Some(Role::Toplevel(_)) => self.close(id),
            Some(Role::Popup(popup)) => {
                let parent = popup.parent;
                self.mark(id);
                self.popups.retain(|&popup| popup != id);
                if self.focus == Some(id) {
                    self.focus_on(parent.filter(|parent| self.surfaces.get(parent).is_some_and(Surface::is_shown)));
                }
                self.unseen(id);
            }
            _ => return,
        }
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.role = Role::None;
            surface.configured = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Place = Place { left: 0, top: 0, right: 300, bottom: 200 };

    #[test]
    fn a_menu_opens_below_and_turns_over_or_slides_if_it_has_to() {
        // Below the left edge of a button, growing right and down.
        let menu = Positioner { size: (100, 80), beside: Place::new(10, 20, 50, 20), anchor: 6, gravity: 8, adjust: 0, offset: (0, 0) };
        assert_eq!(menu.place(&ROOM), Place::new(10, 40, 100, 80));
        let low = Positioner { beside: Place::new(250, 170, 40, 20), ..menu };
        assert_eq!(low.place(&ROOM), Place::new(250, 190, 100, 80));
        // Turned over it is above the button; it slides to the left.
        let fits = Positioner { adjust: 1 | 8, ..low };
        assert_eq!(fits.place(&ROOM), Place::new(200, 90, 100, 80));
        let small = Positioner { adjust: 16 | 32, ..low };
        assert_eq!(small.place(&ROOM), Place::new(250, 190, 50, 10));
        // One that is too large begins where it can be seen.
        let large = Positioner { size: (500, 500), adjust: 3, ..menu };
        assert_eq!(large.place(&ROOM), Place::new(0, 0, 500, 500));
        let middle = Positioner { anchor: 0, gravity: 0, offset: (5, -5), ..menu };
        assert_eq!(middle.place(&ROOM), Place::new(35 + 5 - 50, 30 - 5 - 40, 100, 80));
    }
}
