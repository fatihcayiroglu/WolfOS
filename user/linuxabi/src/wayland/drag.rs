//! What a person drags from one place of a program to another (ADR-0579), and between it and
//! other windows of the desktop (ADR-0585). Within a window the program is asked by itself for
//! what it dragged. The desktop has a copy, if it is a text or files, but shows it to nobody
//! before it is let go over another window; there it is always copied.

use alloc::{rc::Rc, string::String, vec, vec::Vec};

use super::{Desk, Done, FILES, Message, OWN, Object, Server, TEXTS, keys::held, surface::Role, surface::Surface};

/// What may be done with it: `wl_data_device_manager.dnd_action`.
const COPY: u32 = 1;
const MOVE: u32 = 2;
const ASK: u32 = 4;
/// Before this version of the interface nobody chose, and all was copied.
const CHOICE: u32 = 3;

pub struct Drag {
    /// Who has it; none: the program needs nobody to tell it.
    source: Option<u32>,
    /// The picture that goes with the pointer.
    icon: Option<u32>,
    /// The window a button is held in, and where in it the pointer is.
    pub window: u32,
    at: (i32, i32),
    over: Option<u32>,
    /// What the program was told it can have there.
    offers: Vec<u32>,
    /// It wants it; what it would do, best the second; and what is to be done.
    accepted: bool,
    wanted: (u32, u32),
    action: u32,
    /// The button is up: it is the program's now.
    dropped: bool,
    /// It comes from another window: whether it is files; and what it is, once it is
    /// known.
    outside: Option<(bool, Option<Rc<str>>)>,
}

impl<D: Desk> Server<D> {
    fn dragged(&self) -> Option<&Drag> {
        self.drag.as_ref().filter(|drag| !drag.dropped)
    }
    pub(super) fn is_dragging(&self) -> bool {
        self.dragged().is_some()
    }
    fn version(&self, id: u32) -> u32 {
        self.objects.get(&id).map_or(0, |&(_, version)| version)
    }
    fn devices(&self) -> Vec<(u32, u32)> {
        self.all(|object| matches!(object, Object::DataDevice))
    }

    /// `wl_data_device.start_drag`
    pub(super) fn start_drag(&mut self, by: u32, source: u32, origin: u32, icon: u32) -> Done {
        let source = matches!(self.objects.get(&source), Some((Object::DataSource(..), _))).then_some(source);
        if icon != 0 {
            let role = &mut self.surface(icon)?.role;
            match role {
                Role::None | Role::Icon => *role = Role::Icon,
                _ => return Err((by, 0, "the surface is something else")),
            }
        }
        self.end_drag();
        // Only what the person holds is dragged, and from where they hold it.
        let window = self.root(origin).filter(|&window| self.buttons != 0 && self.over_surface.and_then(|over| self.root(over)) == Some(window));
        let (Some(window), Some((_, at))) = (window, self.pointer_at) else {
            if let Some(source) = source {
                self.send(Message::new(source, 2));
            }
            return Ok(());
        };
        self.over(None);
        self.drag = Some(Drag { source, icon: (icon != 0).then_some(icon), window, at, over: None, offers: Vec::new(), accepted: false, wanted: (0, 0), action: 0, dropped: false, outside: None });
        self.give_out(source, window);
        self.mark_icon();
        self.drag_to(at);
        Ok(())
    }

    /// Where the picture that goes with the pointer begins in its window.
    pub(super) fn icon_at(&self) -> Option<(u32, i32, i32)> {
        let drag = self.dragged()?;
        let (x, y) = self.surfaces.get(&drag.icon?)?.offset;
        Some((drag.window, drag.at.0.saturating_add(x), drag.at.1.saturating_add(y)))
    }
    /// The picture, if it goes over this window.
    pub(super) fn icon_over(&self, window: u32) -> Option<u32> {
        self.dragged().filter(|drag| drag.window == window)?.icon
    }
    /// What is where the picture is has to be drawn again.
    fn mark_icon(&mut self) {
        if let Some((window, x, y)) = self.icon_at()
            && let Some(icon) = self.icon_over(window)
        {
            let place = self.extent(icon).moved(x, y);
            self.mark_place(window, place);
        }
    }

    /// The pointer is at a place of the window the button is held in.
    pub(super) fn drag_to(&mut self, at: (i32, i32)) {
        let Some(window) = self.dragged().map(|drag| drag.window) else { return };
        self.pointer_at = Some((window, at));
        self.mark_icon();
        if let Some(drag) = &mut self.drag {
            drag.at = at;
        }
        self.mark_icon();
        let found = self.surface_at(window, at);
        let (over, place) = (found.map(|(surface, _)| surface), found.map_or((0, 0), |(_, place)| place));
        let before = core::mem::replace(&mut self.pointer, place);
        if self.dragged().is_some_and(|drag| drag.over != over) {
            self.leave();
            if let Some(surface) = over {
                self.enter(surface, place);
            }
        } else if over.is_some() && before != place {
            let now = self.now;
            for (device, _) in self.devices() {
                self.send(Message::new(device, 3).number(now).place(place.0).place(place.1));
            }
        }
    }

    fn enter(&mut self, surface: u32, place: (i32, i32)) {
        let had = self.dragged().and_then(|drag| match (&drag.outside, self.objects.get(&drag.source.unwrap_or(0))) {
            (Some((true, _)), _) => Some((vec![FILES.into()], COPY)),
            (Some((false, _)), _) => Some((TEXTS.map(String::from).to_vec(), COPY)),
            (None, Some((Object::DataSource(kinds, actions), _))) => Some((kinds.clone(), *actions)),
            _ => None,
        });
        let serial = self.next_serial();
        for (device, version) in self.devices() {
            let mut offer = 0;
            if let Some((kinds, actions)) = &had {
                offer = self.own();
                self.objects.insert(offer, (Object::DragOffer, version));
                self.send(Message::new(device, 0).number(offer));
                for kind in kinds {
                    self.send(Message::new(offer, 0).text(kind));
                }
                if version >= CHOICE {
                    self.send(Message::new(offer, 1).number(*actions));
                }
                if let Some(drag) = &mut self.drag {
                    drag.offers.push(offer);
                }
            }
            self.send(Message::new(device, 1).number(serial).number(surface).place(place.0).place(place.1).number(offer));
        }
        if let Some(drag) = &mut self.drag {
            drag.over = Some(surface);
        }
        self.choose();
    }
    /// It is not over what it was over any more.
    fn leave(&mut self) {
        let Some(drag) = self.drag.as_mut().filter(|drag| !drag.dropped) else { return };
        drag.offers.clear();
        // Whoever waits for it reads its end.
        self.waits.clear();
        (drag.accepted, drag.wanted) = (false, (0, 0));
        if drag.over.take().is_some() {
            for (device, _) in self.devices() {
                self.send(Message::new(device, 2));
            }
        }
        self.choose();
    }

    /// What is done with it, of what both sides can: as the person says with Ctrl or
    /// Shift, else what the one who gets it likes best.
    pub(super) fn choose(&mut self) {
        let Some(Drag { source, offers, wanted, over, action, dropped, outside, .. }) = &self.drag else { return };
        let (source, offers, before) = (source.unwrap_or(0), offers.clone(), *action);
        let (actions, version) = match self.objects.get(&source) {
            _ if outside.is_some() => (COPY, 0),
            Some(&(Object::DataSource(_, actions), version)) => (actions, version),
            _ => return,
        };
        let old = offers.first().is_some_and(|&offer| self.version(offer) < CHOICE);
        let both = if over.is_none() { 0 } else if old { actions & COPY } else { actions & wanted.0 };
        let held = if self.keys.down & held::CONTROL != 0 {
            COPY
        } else if self.keys.down & held::SHIFT != 0 {
            MOVE
        } else {
            0
        };
        let action = match () {
            // Dropped, it is no more the person who chooses.
            () if both & held != 0 && !dropped => held,
            () if both & wanted.1 != 0 => wanted.1,
            () => both & both.wrapping_neg(),
        };
        if action == before {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.action = action;
        }
        if version >= CHOICE {
            self.send(Message::new(source, 5).number(action));
        }
        if !old {
            for offer in offers {
                self.send(Message::new(offer, 2).number(action));
            }
        }
    }

    /// The button is up.
    pub(super) fn drop_it(&mut self) {
        let Some(drag) = self.dragged() else { return };
        let (source, wanted) = (drag.source, drag.over.is_some() && (drag.source.is_none() && drag.outside.is_none() || drag.accepted && drag.action != 0));
        if !wanted {
            return self.end_drag();
        }
        self.mark_icon();
        for (device, _) in self.devices() {
            self.send(Message::new(device, 4));
        }
        if let Some(source) = source
            && self.version(source) >= CHOICE
        {
            self.send(Message::new(source, 3));
        }
        self.drag = self.drag.take().filter(|drag| source.is_some() || drag.outside.is_some()).map(|drag| Drag { dropped: true, ..drag });
    }

    /// Nothing came of it.
    pub(super) fn end_drag(&mut self) {
        self.mark_icon();
        self.leave();
        if let Some(source) = self.drag.take().and_then(|drag| drag.source)
            && self.objects.contains_key(&source)
        {
            self.send(Message::new(source, 2));
        }
    }
    /// A surface is gone, or a window.
    pub(super) fn drag_without(&mut self, id: u32) {
        if let Some(drag) = self.drag.as_mut().filter(|drag| drag.icon == Some(id)) {
            drag.icon = None;
            let window = drag.window;
            self.mark(window);
        }
        let Some(drag) = &self.drag else { return };
        if drag.dropped {
            return;
        }
        if drag.window == id {
            self.buttons = 0;
            self.end_drag();
        } else if drag.over == Some(id) {
            self.leave();
        }
    }
    /// The program does not have it any more.
    pub(super) fn drag_from_nowhere(&mut self, source: u32) {
        if self.drag.as_ref().is_some_and(|drag| drag.source == Some(source)) {
            self.mark_icon();
            self.leave();
            self.drag = None;
        }
    }

    // What the one who gets it says: `wl_data_offer`.

    /// Whether this is of what is dragged now.
    fn is_offer(&self, offer: u32) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.offers.contains(&offer))
    }
    pub(super) fn accept(&mut self, offer: u32, kind: Option<String>) {
        if !self.is_offer(offer) {
            return;
        }
        let Some(drag) = &mut self.drag else { return };
        drag.accepted = kind.is_some();
        if let Some(source) = drag.source {
            let message = Message::new(source, 0);
            self.send(match kind {
                Some(kind) => message.text(&kind),
                None => message.number(0),
            });
        }
    }
    /// It is given what it asked for by the program itself.
    pub(super) fn pass(&mut self, offer: u32, kind: &str, file: D::File) {
        if self.is_offer(offer)
            && let Some((_, known)) = self.drag.as_ref().and_then(|drag| drag.outside.as_ref())
        {
            match known {
                Some(text) => self.pushes.push((file, text.clone(), 0)),
                None if self.waits.len() < 64 => self.waits.push(file),
                None => {}
            }
            return;
        }
        if self.is_offer(offer)
            && let Some(source) = self.drag.as_ref().and_then(|drag| drag.source)
        {
            self.output.put_with(Message::new(source, 1).text(kind), file);
        }
    }
    pub(super) fn want(&mut self, offer: u32, actions: u32, best: u32) -> Done {
        if actions & !(COPY | MOVE | ASK) != 0 || best & !actions != 0 || best.count_ones() > 1 {
            return Err((offer, 1, "that can't be done with it"));
        }
        if self.is_offer(offer) {
            if let Some(drag) = &mut self.drag {
                drag.wanted = (actions, best);
            }
            self.choose();
        }
        Ok(())
    }
    /// It has it, or, if it is not `done`, wants it no more.
    pub(super) fn finish(&mut self, offer: u32, done: bool) {
        if !self.is_offer(offer) || !self.drag.as_ref().is_some_and(|drag| drag.dropped) {
            return;
        }
        if let Some(source) = self.drag.take().and_then(|drag| drag.source)
            && self.version(source) >= CHOICE
        {
            self.send(Message::new(source, if done { 4 } else { 2 }));
        }
    }

    // Other windows.

    /// Whether something is dragged in this window.
    pub(super) fn drags_in(&self, window: u32) -> bool {
        self.dragged().is_some_and(|drag| drag.window == window)
    }

    /// Ask the program for what it drags, for the desktop: files or a text, if it may be
    /// copied.
    fn give_out(&mut self, source: Option<u32>, window: u32) {
        let Some(source) = source else { return };
        let Some((Object::DataSource(kinds, actions), _)) = self.objects.get(&source) else { return };
        let Some(kind) = [FILES].into_iter().chain(TEXTS).find(|wanted| actions & COPY != 0 && kinds.iter().any(|kind| kind == wanted)) else { return };
        let (reader, file) = self.desk.pipe();
        self.output.put_with(Message::new(source, 1).text(kind), file);
        self.pulls_drag = Some((reader, Vec::new(), kind == FILES, window));
    }
    pub(super) fn pull_drag(&mut self) {
        let Some((mut reader, mut bytes, files, window)) = self.pulls_drag.take().filter(|pull| self.drags_in(pull.3)) else { return };
        let whole = self.desk.pull(&mut reader, &mut bytes);
        if bytes.len() > super::COPIED {
            return;
        }
        if !whole {
            self.pulls_drag = Some((reader, bytes, files, window));
        } else if let Ok(text) = String::from_utf8(bytes)
            && let Some(window) = self.surfaces.get(&window).and_then(Surface::window)
        {
            self.desk.drag(window, files, &text);
        }
    }

    /// Something of another window is at a place of this one.
    pub(super) fn drag_from_elsewhere(&mut self, window: u32, files: bool, at: (i32, i32)) {
        let same = self.dragged().is_some_and(|drag| drag.window == window && drag.outside.as_ref().is_some_and(|outside| outside.0 == files));
        if !same {
            self.end_drag();
            self.over(None);
            self.drag = Some(Drag { source: None, icon: None, window, at, over: None, offers: Vec::new(), accepted: false, wanted: (0, 0), action: 0, dropped: false, outside: Some((files, None)) });
        }
        self.drag_to(at);
    }
    pub(super) fn drag_went(&mut self, window: u32) {
        if self.dragged().is_some_and(|drag| drag.window == window && drag.outside.is_some()) {
            self.end_drag();
        }
    }
    /// It was let go here, and can be read.
    pub(super) fn drop_from_elsewhere(&mut self, window: u32, files: bool) {
        let text = self.surfaces.get(&window).and_then(Surface::window).and_then(|window| self.desk.dropped(window, files));
        let Some(text) = text.map(Rc::<str>::from) else { return self.end_drag() };
        if let Some(Drag { outside: Some(outside), .. }) = &mut self.drag {
            outside.1 = Some(text.clone());
        }
        let waits = core::mem::take(&mut self.waits);
        self.pushes.extend(waits.into_iter().map(|file| (file, text.clone(), 0)));
        self.drop_it();
    }
    /// What was dragged out of this window is with another, as a copy; if not, the program
    /// learns that in its own window.
    pub(super) fn drag_ended(&mut self, window: u32, given: bool) {
        if !given || !self.dragged().is_some_and(|drag| drag.window == window && drag.source.is_some()) {
            return;
        }
        self.mark_icon();
        self.leave();
        let Some(source) = self.drag.take().and_then(|drag| drag.source) else { return };
        if self.version(source) < CHOICE {
            return self.send(Message::new(source, 2));
        }
        self.send(Message::new(source, 5).number(COPY));
        self.send(Message::new(source, 3));
        self.send(Message::new(source, 4));
    }

    /// A number for an object the server makes.
    pub(super) fn own(&mut self) -> u32 {
        let id = self.own;
        // It is a long time until they are used up; the first are gone then.
        self.own = if id == u32::MAX { OWN } else { id + 1 };
        id
    }
}
