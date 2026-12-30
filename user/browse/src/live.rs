//! Pages with scripts (ADR-0559): who may run them, what they are told, and
//! what is made of what they wish for.
//!
//! No site's scripts run until the person says so for that site. Then they
//! have the page and what its site allows; the window, the address and the
//! network stay this program's.
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::{format, rc::Rc, string::String, vec::Vec};
use core::cell::RefCell;

use wolfos::{println, Event, NewFile};
use wolfos_page::form;
use wolfos_page::html::Id;
use wolfos_page::layout::Show;
use wolfos_page::policy;
use wolfos_page::scripts::{Around, Kept, Key, Next, Outside, Place, Request, Scripts, Shown, Wish};
use wolfos_page::{data, text};
use wolfos_web::cookies::{Asked, Jar};
use wolfos_web::http::Address;

use crate::load::{self, Waits, STOPPED};
use crate::{Browser, Field, From, On, Page};

const ALLOWED: &str = "scripts";
const MOST_SITES: usize = 200;
const MOST_SCRIPT: usize = 2 << 20;
/// Times a page may lead on by itself before the person does something.
const MOST_LED: u32 = 6;

/// Sites whose scripts run, and whether that is kept. One without TLS is asked
/// for again with each window: anybody on the way could say what it runs.
pub struct Allowed(Vec<(String, bool)>);

impl Allowed {
    pub fn read() -> Self {
        let bytes = load::file("data/browse/scripts", 1 << 16).unwrap_or_default();
        let text = String::from_utf8(bytes).unwrap_or_default();
        Self(text.lines().filter(|line| line.starts_with("https://") && policy::origin(line) == *line).map(|line| (line.into(), true)).take(MOST_SITES).collect())
    }

    pub fn has(&self, site: &str) -> bool {
        !site.is_empty() && self.0.iter().any(|(known, _)| known == site)
    }

    pub fn sites(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(site, _)| &**site)
    }

    /// Allow a site's scripts or no more; whether that could be kept.
    pub fn turn(&mut self, site: &str) -> bool {
        if self.has(site) {
            self.0.retain(|(known, _)| known != site);
        } else {
            if self.0.len() >= MOST_SITES {
                self.0.remove(0);
            }
            self.0.push((site.into(), site.starts_with("https://")));
        }
        let mut text = String::new();
        for (site, _) in self.0.iter().filter(|(_, kept)| *kept) {
            text += site;
            text.push('\n');
        }
        NewFile::create(ALLOWED).and_then(|mut file| file.write(text.as_bytes()).and_then(|()| file.save())).is_ok()
    }
}

/// Whose scripts those of a page are: its server's, or the file alone.
pub fn site_of(from: &From) -> String {
    match from {
        From::Here => String::new(),
        From::Web(_) => policy::origin(&from.text()).into(),
        From::File(_) => from.text(),
    }
}

/// The time of day in milliseconds, finer than the clock's seconds.
#[derive(Clone, Copy)]
pub struct Clock(f64);

impl Clock {
    pub fn new() -> Self {
        Self(wolfos::time().unwrap_or(0) as f64 * 1000.0 - wolfos::ticks() as f64 * 10.0)
    }
    pub fn now(self) -> f64 {
        self.0 + wolfos::ticks() as f64 * 10.0
    }
}

struct Machine {
    waits: Rc<Waits>,
    jar: Rc<RefCell<Jar>>,
    clock: Clock,
    address: Option<Address>,
}

impl Outside for Machine {
    fn now(&self) -> f64 {
        self.clock.now()
    }
    fn goes_on(&self) -> bool {
        self.waits.wait(0).is_ok()
    }
    fn cookies(&self) -> String {
        self.address.as_ref().map(|address| self.jar.borrow().show(address, wolfos::time().unwrap_or(0))).unwrap_or_default()
    }
    fn set_cookie(&self, told: &str) {
        if let Some(address) = &self.address {
            self.jar.borrow_mut().take_from_script(told, address, wolfos::time().unwrap_or(0));
        }
    }
    fn random(&self) -> [u8; 16] {
        let mut bytes = [0; 16];
        // Without a source they are no secret, and nothing here takes them for one.
        let _ = wolfos::random(&mut bytes);
        bytes
    }
}

impl Page {
    /// The page for its scripts, until [`Self::have`].
    fn lend(&mut self) -> Shown {
        let pictures = self.pictures.of.iter().filter_map(|(id, name)| Some((*id, self.pictures.all.get(name)?.as_ref()?.1))).collect();
        Shown {
            document: core::mem::take(&mut self.document),
            filled: core::mem::take(&mut self.filled),
            turned: core::mem::take(&mut self.turned),
            styles: core::mem::take(&mut self.styles),
            layout: core::mem::take(&mut self.layout),
            pictures,
        }
    }

    fn have(&mut self, shown: Shown) {
        (self.document, self.filled, self.turned, self.styles, self.layout) = (shown.document, shown.filled, shown.turned, shown.styles, shown.layout);
    }

    /// Whether scripts run in it.
    pub fn is_live(&self) -> bool {
        self.scripts.as_ref().is_some_and(|scripts| scripts.ended().is_none())
    }
}

impl Browser {
    pub fn runs_scripts(&self, from: &From) -> bool {
        self.allowed_sites.has(&site_of(from))
    }

    /// Run the scripts of the shown page's site from now on, or no more.
    pub fn turn_scripts(&mut self) {
        let site = site_of(&self.page.from);
        if site.is_empty() {
            return;
        }
        let kept = self.allowed_sites.turn(&site);
        let on = self.allowed_sites.has(&site);
        println!("browse: scripts of {} {}", site, if on { "run" } else { "do not run" });
        let address = self.address.clone();
        self.open(&address, None, true, Asked::Own);
        if !kept {
            self.say("could not be saved");
        }
    }

    fn around(&self) -> Around {
        Around { media: self.media(), scroll: self.scroll, ratio: f64::from(self.scale()) / 100.0 }
    }

    /// Begin with what the page that is now shown brings along.
    pub fn start_scripts(&mut self, name: &str) {
        if !self.page.live {
            return;
        }
        let mut address = self.page.from.text();
        if !name.is_empty() {
            address += "#";
            address += name;
        }
        let machine = Machine { waits: self.net.waits.clone(), jar: self.net.jar.clone(), clock: self.clock, address: if let From::Web(address) = &self.page.from { Some(address.clone()) } else { None } };
        let place = Place { address, base: self.page.base.text(), language: self.own("en") };
        let rules = core::mem::take(&mut self.page.rules);
        self.net.waits.fresh();
        match Scripts::new(Rc::new(machine), place, rules, self.around(), self.kept.clone(), self.tab_kept.clone()) {
            Some(scripts) => {
                self.page.scripts = Some(Box::new(scripts));
                self.with(|scripts, shown| scripts.begin(shown));
            }
            None => println!("browse: the site wants no scripts here"),
        }
    }

    /// Have the page's scripts do something. None if there are none.
    pub fn with<T>(&mut self, f: impl FnOnce(&mut Scripts, &mut Shown) -> T) -> Option<T> {
        if !self.page.is_live() {
            return None;
        }
        // They see where all is as it was changed last.
        self.freshen();
        let mut scripts = self.page.scripts.take()?;
        scripts.look(self.around());
        self.net.waits.fresh();
        let mut shown = self.page.lend();
        let said = f(&mut scripts, &mut shown);
        let (changed, redrawn) = scripts.changed(&shown.document);
        self.page.have(shown);
        for id in scripts.gone() {
            self.page.pictures.of.remove(&id);
            if self.on == On::Page(Some(id)) {
                self.on = On::Page(None);
            }
            self.over = self.over.filter(|over| *over != id);
            self.pressed = self.pressed.filter(|pressed| *pressed != id);
            self.down_on = self.down_on.filter(|down| *down != id);
            self.wrote = self.wrote.filter(|wrote| *wrote != id);
        }
        self.page.dirty |= changed;
        self.stale_page |= changed || redrawn;
        for wish in scripts.wishes() {
            match wish {
                Wish::Console(line) => println!("browse: page {}", line),
                Wish::Ask(request) => self.page.asks.push_back(request),
                wish => self.page.wishes.push_back(wish),
            }
        }
        if let Some(why) = scripts.ended() {
            println!("browse: scripts ended, {}", why);
            self.page.asks.clear();
            self.page.wishes.clear();
            self.say("the page's scripts were ended");
        }
        self.page.scripts = Some(scripts);
        // A script may have written where the person does.
        if redrawn && let On::Page(Some(id)) = self.on && self.page.writes(id) {
            let words = self.page.filled.words(&self.page.document, id);
            if words != self.field.text() {
                self.field = Field::new(&words);
            }
        }
        Some(said)
    }

    /// Lay the page out again if scripts changed it.
    pub fn freshen(&mut self) {
        if !core::mem::take(&mut self.page.dirty) {
            return;
        }
        let began = wolfos::ticks();
        self.page.gather_pictures();
        let mut page = core::mem::replace(&mut self.page, Page::empty());
        self.sheets(&mut page);
        self.page = page;
        let title = self.page.document.title();
        if title != self.page.title {
            self.page.title = title;
            self.name();
        }
        self.dress();
        // Of what a page does by itself no more than half the time goes here.
        let took = (wolfos::ticks() - began) as f64 * 10.0;
        self.rests_until = self.clock.now() + took;
    }

    /// Do what scripts wished for.
    pub fn grant(&mut self) {
        while let Some(wish) = self.page.wishes.pop_front() {
            match wish {
                Wish::Go { to, .. } | Wish::Open(to) if self.page.from.join(&to).is_none() => println!("browse: page leads nowhere {}", to),
                Wish::Go { to, .. } => {
                    if self.led >= MOST_LED {
                        self.say("the page leads on and on");
                        continue;
                    }
                    self.led += 1;
                    let same = !to.contains('#') && self.page.from.join(&to).as_ref() == Some(&self.page.from);
                    if same { self.open(&to, None, true, Asked::Own); } else { self.follow(&to, "", false, false) }
                }
                Wish::Reload => {
                    if self.led < MOST_LED {
                        self.led += 1;
                        let address = self.address.clone();
                        self.open(&address, None, true, Asked::Own);
                    }
                }
                Wish::History(by) => self.act(if by < 0 { On::Back } else { On::Forward }),
                Wish::Open(to) => {
                    // Only what a person did opens a tab, and only one.
                    if self.led == 0 {
                        self.led = 1;
                        self.follow(&to, "", false, true);
                    } else {
                        self.say("the page wanted to open another");
                    }
                }
                Wish::Rename(to, comes) => {
                    if !self.rename(&to) {
                    } else if !comes {
                        self.tab.rename(&to);
                    } else if let Ok(ticket) = self.tab.begin(&to) {
                        let _ = self.tab.finish(ticket, true);
                    }
                }
                Wish::Send { form, by } => {
                    let sent = form::send_form(&self.page.document, &self.page.filled, form, by);
                    self.send_to(sent);
                }
                Wish::Press(id) => self.press_plain(id, self.keys & 1 != 0),
                Wish::Focus(id) => self.focus(On::Page(id)),
                Wish::Scroll(x, y) => self.scroll_to((x, y)),
                Wish::See(id) => {
                    let place = self.page.layout.pieces.iter().filter(|piece| self.page.document.within(piece.node, id)).map(|piece| (piece.y, piece.h)).min();
                    if let Some((y, h)) = place {
                        self.see(y, h);
                    }
                }
                Wish::Say(words) => {
                    println!("browse: page says {}", words);
                    self.said = format!("{} {}", self.own("The page says:"), words.replace('\n', " "));
                    self.stale = true;
                }
                Wish::Console(_) | Wish::Ask(_) => {}
            }
        }
    }

    /// The page is at another address of its site.
    fn rename(&mut self, to: &str) -> bool {
        let whole = to.split('#').next().unwrap_or("");
        let Some(from) = From::parse(whole).filter(|from| site_of(from) == site_of(&self.page.from)) else { return false };
        if self.page.document.first("base").is_none() {
            self.page.base = from.clone();
        }
        self.address = from.text();
        self.page.from = from;
        if self.on != On::Address {
            self.field = Field::new(&self.address);
        }
        self.stale = true;
        true
    }

    /// Back or on, if that is a place the page itself was at.
    pub fn travel(&mut self, on: bool) -> bool {
        let Some(Some(to)) = self.with(|scripts, shown| scripts.travel(shown, if on { 1 } else { -1 })) else { return false };
        self.rename(&to);
        if let Some((_, name)) = to.split_once('#') {
            self.to_name(name);
        }
        true
    }

    /// Whether the page has something to do now, or in how many ticks.
    pub fn next(&self) -> Option<u64> {
        let scripts = self.page.scripts.as_ref().filter(|_| self.page.is_live())?;
        if scripts.is_busy() || !self.page.asks.is_empty() {
            return Some(0);
        }
        let due = scripts.due()?.max(self.rests_until) - self.clock.now();
        Some(if due <= 0.0 { 0 } else { (due / 10.0) as u64 + 1 })
    }

    /// Do one thing the page's scripts wait for; whether there was any.
    pub fn go_on(&mut self) -> bool {
        if self.next() != Some(0) {
            return false;
        }
        let Some(scripts) = &self.page.scripts else { return false };
        if scripts.is_busy() {
            if let Some(Next::Bring(id, source)) = self.with(|scripts, shown| scripts.step(shown)) {
                self.bring_script(id, &source);
            }
            if self.page.scripts.as_ref().is_some_and(|scripts| !scripts.is_young()) && self.page.is_live() {
                println!("browse: scripts done");
            }
        } else if let Some(request) = self.page.asks.pop_front() {
            self.answer(&request);
        } else {
            self.with(|scripts, shown| scripts.wake(shown));
        }
        true
    }

    fn bring_script(&mut self, id: Id, source: &str) {
        let document = &self.page.document;
        let integrity = String::from(document.attribute(id, "integrity").unwrap_or(""));
        let to = if data::read(source).is_some() { Some(None) } else { self.page.base.join(source).filter(|to| self.page.from.may_use(to)).map(Some) };
        let name = match &to { Some(Some(to)) => to.text(), _ => source.get(..source.len().min(40)).unwrap_or("data").into() };
        let may = self.page.scripts.as_ref().is_some_and(|scripts| scripts.may_run(document, id, &name));
        let of = self.page.from.clone();
        self.net.waits.begin();
        self.stale = true;
        let _ = self.draw();
        let bytes = match to {
            _ if !may => Err("the site does not allow this address"),
            None => Err("the address is not one"),
            Some(None) => data::read(source).map(|(_, bytes)| bytes).ok_or("the address is not one"),
            Some(Some(to)) => self.part(&of, &to, MOST_SCRIPT),
        };
        self.net.waits.end();
        self.stale = true;
        let code = bytes.and_then(|bytes| if policy::is_whole(&integrity, &bytes) { Ok(text::decode(&bytes, Some("text/javascript; charset=utf-8"))) } else { Err("it is not what the page expects") });
        if let Err(why) = &code {
            println!("browse: script {} did not come, {}", name, why);
        }
        if code == Err(STOPPED) {
            self.say(STOPPED);
        }
        self.with(|scripts, shown| scripts.came(shown, id, &name, code.as_deref().ok()));
    }

    fn answer(&mut self, request: &Request) {
        self.net.waits.begin();
        self.stale = true;
        let _ = self.draw();
        let told = match self.allowed() {
            Ok(()) => {
                let page = self.page.from.text();
                let may = |to: &str| self.page.scripts.as_ref().is_some_and(|scripts| scripts.may_ask(to));
                self.net.script(&page, request, &may)
            }
            Err(why) => Err(why),
        };
        self.net.waits.end();
        self.stale = true;
        println!("browse: page asked {} {}, {}", request.method, request.to, match &told { Ok((status, ..)) => format!("{status}"), Err(why) => String::from(*why) });
        let told = told.map(|(status, address, headers, bytes)| (status, address, headers, text::decode(&bytes, Some("text/plain; charset=utf-8"))));
        self.with(|scripts, shown| scripts.answer(shown, request.number, told));
    }

    // What the person does.

    /// The part under a place of the window, and that place in what is seen of
    /// the page.
    fn part_at(&self, x: i32, y: i32) -> Option<(Id, (i32, i32))> {
        let (left, top) = self.under(x, y)?;
        let here = |x: i32, y: i32, w: i32, h: i32| (x..x + w).contains(&left) && (y..y + h).contains(&top);
        let piece = self.page.layout.at(left, top).or_else(|| self.page.layout.pieces.iter().rev().find(|piece| matches!(piece.show, Show::Fill(_)) && here(piece.x, piece.y, piece.w, piece.h)));
        let id = piece.map_or_else(|| self.page.document.first("body").unwrap_or(0), |piece| piece.node);
        Some((id, (left - self.scroll.0, top - self.scroll.1)))
    }

    /// The pointer went to where it was last.
    pub fn moved(&mut self) {
        let Some((x, y)) = self.moves.take() else { return };
        if !self.page.is_live() {
            return;
        }
        let Some((id, at)) = self.part_at(x, y) else { return };
        let old = self.hovers.replace(id);
        let buttons = i32::from(self.down_on.is_some());
        self.with(|scripts, shown| {
            if old != Some(id) {
                if let Some(old) = old.filter(|old| (*old as usize) < shown.document.len()) {
                    scripts.mouse(shown, "mouseout", Some(old), at, 0, buttons);
                }
                scripts.mouse(shown, "mouseover", Some(id), at, 0, buttons);
            }
            scripts.mouse(shown, "pointermove", Some(id), at, 0, buttons);
            scripts.mouse(shown, "mousemove", Some(id), at, 0, buttons)
        });
    }

    /// The button went down or up on a page with scripts; whether that was all.
    pub fn button(&mut self, down: bool, x: i32, y: i32) -> bool {
        if !self.page.is_live() {
            return false;
        }
        if down {
            let Some((id, at)) = self.part_at(x, y) else { return false };
            self.down_on = Some(id);
            let goes_on = self.with(|scripts, shown| scripts.mouse(shown, "pointerdown", Some(id), at, 0, 1) & scripts.mouse(shown, "mousedown", Some(id), at, 0, 1));
            if goes_on != Some(false) {
                let stop = self.stop_at(x, y);
                self.focus(On::Page(stop));
                if stop.is_none_or(|id| self.page.control(id).is_none()) {
                    self.choose_from(None, x, y);
                }
            }
            return true;
        }
        self.drags = false;
        let Some(began) = self.down_on.take() else { return false };
        let Some((id, at)) = self.part_at(x, y) else { return true };
        self.with(|scripts, shown| scripts.mouse(shown, "pointerup", Some(id), at, 0, 0) & scripts.mouse(shown, "mouseup", Some(id), at, 0, 0));
        let document = &self.page.document;
        let count = document.len();
        // In what both places have in common, unless words were chosen.
        let both = if (began as usize) < count && (id as usize) < count { core::iter::once(id).chain(document.around(id)).find(|id| document.within(began, *id)) } else { None };
        if let Some(id) = both.filter(|_| self.chosen.is_none_or(|chosen| chosen.is_empty())) {
            self.click(id, at);
        }
        true
    }

    /// A click, or what the keyboard does for one; whether scripts have it.
    pub fn click(&mut self, id: Id, at: (i32, i32)) -> bool {
        let (control, shift) = (self.keys & 1 != 0, self.keys & 2 != 0);
        self.with(|scripts, shown| scripts.click(shown, id, at, control, shift)).is_some()
    }

    /// Whether a key goes on to what it does by itself.
    pub fn told_key(&mut self, event: &Event) -> bool {
        let On::Page(id) = self.on else { return true };
        if !self.page.is_live() {
            return true;
        }
        let writes = core::str::from_utf8(&event.text[..usize::from(event.text_len).min(4)]).unwrap_or("");
        let Some(key) = Key::new(event.code, writes, event.down, (self.keys & 1 != 0, self.keys & 2 != 0, self.keys & 4 != 0)) else { return true };
        self.with(|scripts, shown| scripts.key(shown, id, &key)) != Some(false)
    }

    /// Something a script may wait for happened to a field.
    pub fn happens(&mut self, id: Id, kinds: &[&str]) {
        self.with(|scripts, shown| kinds.iter().for_each(|kind| _ = scripts.event(shown, kind, id)));
    }

    /// What was written in a field is whole.
    pub fn whole(&mut self) {
        if let Some(id) = self.wrote.take() {
            self.happens(id, &["change"]);
        }
    }

    /// Whoever asks for these sites' own things now finds none.
    pub fn forget_kept(&mut self) {
        self.kept.borrow_mut().forget();
        self.tab_kept.borrow_mut().forget();
    }
}

pub type Store = Rc<RefCell<Kept>>;
pub type Asks = VecDeque<Request>;
