//! A page's scripts (ADR-0559): what they see of the page, and what they want
//! of whoever shows it. `page.js` is their side of it; it asks [`World`].
//!
//! Scripts change the page itself while they run. Everything else (going
//! somewhere, asking a server, moving the page) they only wish for, and whoever
//! shows the page decides.
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use wolfos_script::heap::Value;
use wolfos_script::run::{Data, Engine, Got, Host, Stop};

use crate::css::{Css, Media, Wanted};
use crate::form::{self, Filled, Kind, Press};
use crate::html::{self, Document, Id, What, FRAGMENT};
use crate::layout::{Layout, Turned};
use crate::policy::{self, Policy};
use crate::style::{Display, Style};

/// The page's side, which the engine reads first.
const PAGE: &str = include_str!("page.js");
/// Bytes that a page's scripts and what they make may take.
const ROOM: usize = 6 << 20;
/// Milliseconds one script, or what it does at an event, may take.
const PATIENCE: f64 = 10_000.0;
/// More steps than that time is enough for.
const STEPS: u64 = 1 << 40;
const MOST_SCRIPTS: usize = 200;
const MOST_WISHES: usize = 200;
/// Requests that wait for an answer.
const MOST_ASKED: usize = 32;
/// Lines a page may write to the console, and their length.
const MOST_LINES: usize = 200;
const MOST_LINE: usize = 1000;
/// What one site may keep, and all together, in bytes.
const MOST_KEPT: usize = 256 * 1024;
const MOST_KEPT_ALL: usize = 1 << 20;
const MOST_SELECTORS: usize = 64;

/// What only the machine knows.
pub trait Outside {
    /// Milliseconds since 1970.
    fn now(&self) -> f64;
    /// Whether the person still waits.
    fn goes_on(&self) -> bool;
    fn cookies(&self) -> String;
    fn set_cookie(&self, told: &str);
    fn random(&self) -> [u8; 16];
}

/// What sites keep by name, by their origins.
#[derive(Debug, Default)]
pub struct Kept(BTreeMap<String, BTreeMap<String, String>>);

impl Kept {
    fn size(all: &BTreeMap<String, String>) -> usize {
        all.iter().map(|(name, value)| name.len() + value.len() + 64).sum()
    }

    fn keep(&mut self, origin: &str, name: &str, value: &str) -> bool {
        let old = self.0.get(origin).and_then(|all| all.get(name)).map_or(0, |old| name.len() + old.len() + 64);
        let more = name.len() + value.len() + 64;
        let own = self.0.get(origin).map_or(0, Self::size);
        if own - old + more > MOST_KEPT || self.0.values().map(Self::size).sum::<usize>() - old + more > MOST_KEPT_ALL {
            return false;
        }
        self.0.entry(origin.into()).or_default().insert(name.into(), value.into());
        true
    }

    pub fn is_empty(&self) -> bool {
        self.0.values().all(BTreeMap::is_empty)
    }

    /// Whose they are.
    pub fn sites(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter(|(_, all)| !all.is_empty()).map(|(origin, _)| &**origin)
    }

    pub fn forget(&mut self) {
        self.0.clear();
    }
}

/// The page as it is shown. Scripts have it while they run.
#[derive(Default)]
pub struct Shown {
    pub document: Document,
    pub filled: Filled,
    pub turned: Turned,
    pub styles: Vec<Style>,
    pub layout: Layout,
    /// The sizes of the pictures that came.
    pub pictures: BTreeMap<Id, (i32, i32)>,
}

/// The window around it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Around {
    pub media: Media,
    pub scroll: (i32, i32),
    /// Pixels to one of the page's.
    pub ratio: f64,
}

/// Where the page is from.
pub struct Place {
    pub address: String,
    /// What its own addresses are told from.
    pub base: String,
    pub language: &'static str,
}

impl Place {
    /// Be at another address, and what is beside it too unless the page says
    /// where that is; the old one.
    fn go(&mut self, to: &str) -> String {
        let whole = |address: &str| String::from(address.split('#').next().unwrap_or(""));
        if self.base == whole(&self.address) {
            self.base = whole(to);
        }
        core::mem::replace(&mut self.address, to.into())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub number: u32,
    pub to: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// Cookies go along, if it is the same site.
    pub cookies: bool,
}

/// What scripts want.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Go { to: String, replaces: bool },
    Reload,
    History(i32),
    /// Show this address for the page, of the same site.
    Rename(String, bool),
    Ask(Request),
    Send { form: Id, by: Option<Id> },
    /// Do what a click there does by itself.
    Press(Id),
    Focus(Option<Id>),
    Scroll(i32, i32),
    See(Id),
    Say(String),
    Open(String),
    Console(String),
}

/// What is next for a page's scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Bring the script that this part names, as the page writes it.
    Bring(Id, String),
    /// Something was done; ask again.
    More,
    Nothing,
}

enum Step {
    Script(Id),
    State(&'static str),
}

struct World {
    outside: Rc<dyn Outside>,
    shown: Shown,
    around: Around,
    place: Place,
    policy: Policy,
    site: Rc<RefCell<Kept>>,
    tab: Rc<RefCell<Kept>>,
    until: f64,
    /// The page has to be laid out again, or only drawn.
    changed: bool,
    redrawn: bool,
    focused: Option<Id>,
    wishes: Vec<Wish>,
    /// Parts that are no more.
    gone: Vec<Id>,
    /// Outermost parts that were made since the last search: no script may have
    /// had the time to keep them.
    young: BTreeSet<Id>,
    /// Scripts that ran, or never will.
    ran: BTreeSet<Id>,
    /// What scripts say is wrong with a field.
    wrong: BTreeMap<Id, String>,
    selectors: BTreeMap<String, Option<Rc<Wanted>>>,
    /// Where all is, as far as it was asked since the page was laid out.
    places: Option<BTreeMap<Id, [i32; 4]>>,
    lines: usize,
    asked: usize,
}

struct Hold(Rc<RefCell<World>>);

impl Host for Hold {
    fn ask(&mut self, what: &str, given: &[Data]) -> Result<Data, String> {
        self.0.borrow_mut().ask(what, given)
    }
    fn goes_on(&mut self) -> bool {
        let world = self.0.borrow();
        world.outside.now() < world.until && world.outside.goes_on()
    }
    fn top(&self, part: u32) -> u32 {
        let world = self.0.borrow();
        if (part as usize) < world.shown.document.len() { world.shown.document.top(part) } else { part }
    }
    fn sweep(&mut self, tops: &BTreeSet<u32>) {
        self.0.borrow_mut().sweep(tops);
    }
}

fn number(value: impl Into<f64>) -> Data {
    Data::Number(value.into())
}
fn text(value: &str) -> Data {
    Data::Text(value.into())
}
fn ids(all: impl IntoIterator<Item = Id>) -> Data {
    Data::List(all.into_iter().map(number).collect())
}
fn id_or_none(id: Option<Id>) -> Data {
    id.map_or(Data::None, number)
}
fn pair(name: &str, value: &str) -> Data {
    Data::List([text(name), text(value)].into())
}

/// Whether an element is a script that this runs.
fn is_script(document: &Document, id: Id) -> bool {
    if document.name(id) != "script" {
        return false;
    }
    let kind = document.attribute(id, "type").unwrap_or("").trim().to_ascii_lowercase();
    kind.is_empty() || matches!(&*kind, "text/javascript" | "application/javascript" | "application/x-javascript" | "text/ecmascript" | "application/ecmascript" | "text/jscript")
}

fn short(text: &str) -> String {
    text.chars().take(MOST_LINE).collect()
}

impl World {
    fn wish(&mut self, wish: Wish) {
        if self.wishes.len() < MOST_WISHES {
            self.wishes.push(wish);
        }
    }

    fn origin(&self) -> String {
        match policy::origin(&self.place.address) {
            // Each file is a site of its own.
            "" => self.place.address.clone(),
            origin => origin.into(),
        }
    }

    fn sweep(&mut self, tops: &BTreeSet<Id>) {
        let young = core::mem::take(&mut self.young);
        if self.shown.document.is_empty() {
            return;
        }
        for id in self.shown.document.sweep(|top| tops.contains(&top) || young.contains(&top)) {
            self.shown.filled.drop(id);
            self.shown.turned.remove(&id);
            self.shown.pictures.remove(&id);
            self.wrong.remove(&id);
            self.ran.remove(&id);
            self.gone.push(id);
        }
    }

    fn select(&mut self, given: &str) -> Option<Rc<Wanted>> {
        if self.selectors.len() >= MOST_SELECTORS && !self.selectors.contains_key(given) {
            self.selectors.clear();
        }
        self.selectors.entry(given.into()).or_insert_with(|| Wanted::new(given).map(Rc::new)).clone()
    }

    fn rect(&mut self, id: Id) -> [i32; 4] {
        let (document, layout) = (&self.shown.document, &self.shown.layout);
        let places = self.places.get_or_insert_with(|| {
            let mut places: BTreeMap<Id, [i32; 4]> = BTreeMap::new();
            for piece in &layout.pieces {
                for id in core::iter::once(piece.node).chain(document.around(piece.node)) {
                    places.entry(id).and_modify(|[x, y, right, bottom]| {
                        (*x, *y, *right, *bottom) = ((*x).min(piece.x), (*y).min(piece.y), (*right).max(piece.x + piece.w), (*bottom).max(piece.y + piece.h));
                    }).or_insert([piece.x, piece.y, piece.x + piece.w, piece.y + piece.h]);
                }
            }
            places
        });
        match places.get(&id) {
            _ if id == Document::ROOT => [0, 0, layout.width, layout.height],
            Some([x, y, right, bottom]) => [*x, *y, right - x, bottom - y],
            None => [0; 4],
        }
    }

    /// The text as it is seen: a line for each block.
    fn words(&self, id: Id) -> String {
        let (document, mut all) = (&self.shown.document, String::new());
        let display = |id: Id| self.shown.styles.get(id as usize).map(|style| (style.display, style.is_inline()));
        for part in document.below(id) {
            match document.what(part) {
                What::Text(own) => {
                    let unseen = document.parent(part).is_some_and(|parent| matches!(document.name(parent), "script" | "style" | html::COMMENT) || display(parent).is_some_and(|(display, _)| display == Display::None));
                    if unseen {
                        continue;
                    }
                    let blank = own.starts_with([' ', '\n', '\t', '\r']);
                    let words = html::words(own);
                    if !all.is_empty() && !all.ends_with(['\n', ' ']) && (blank || words.is_empty()) {
                        all.push(' ');
                    }
                    all += &words;
                    if !words.is_empty() && own.ends_with([' ', '\n', '\t', '\r']) {
                        all.push(' ');
                    }
                }
                What::Element(element) => {
                    if (element.name == "br" || part != id && display(part).is_some_and(|(_, inline)| !inline)) && !all.is_empty() && !all.ends_with('\n') {
                        all.truncate(all.trim_end_matches(' ').len());
                        all.push('\n');
                    }
                }
            }
        }
        all.truncate(all.trim_end().len());
        all
    }

    /// Whether a field holds what its form asks for.
    fn is_valid(&self, id: Id) -> bool {
        let (document, filled) = (&self.shown.document, &self.shown.filled);
        if document.attribute(id, "disabled").is_some() {
            return true;
        }
        let missing = document.attribute(id, "required").is_some() && match Kind::of(document, id) {
            Kind::Line { .. } | Kind::Words => filled.words(document, id).is_empty(),
            Kind::Check => !filled.on(document, id),
            Kind::Choice => {
                let (name, form) = (document.attribute(id, "name"), form::form_of(document, id));
                !document.elements().any(|(other, element)| element.name == "input" && Kind::of(document, other) == Kind::Choice && element.attribute("name") == name && form::form_of(document, other) == form && filled.on(document, other))
            }
            Kind::List => form::options(document, id).get(filled.one(document, id)).is_none_or(|(value, ..)| value.is_empty()),
            _ => false,
        };
        !missing && self.wrong.get(&id).is_none_or(String::is_empty)
    }

    fn style(&self, id: Id) -> Vec<Data> {
        let Some(style) = self.shown.styles.get(id as usize) else { return Vec::new() };
        let colour = |colour: u32| format!("rgb({}, {}, {})", colour >> 16 & 255, colour >> 8 & 255, colour & 255);
        let display = match style.display {
            Display::None => "none",
            _ if style.is_inline() => "inline",
            _ => "block",
        };
        let flags = [("display", display), ("visibility", if style.hidden { "hidden" } else { "visible" }), ("font-weight", if style.bold { "700" } else { "400" }), ("font-style", if style.italic { "italic" } else { "normal" }),
            ("position", "static"), ("overflow", "visible"), ("opacity", "1"), ("transform", "none"), ("transition-duration", "0s"), ("animation-name", "none"), ("animation-duration", "0s")];
        let mut all: Vec<Data> = flags.iter().map(|(name, value)| pair(name, value)).collect();
        all.push(pair("color", &colour(style.colour)));
        all.push(pair("background-color", &style.ground.map_or_else(|| "rgba(0, 0, 0, 0)".into(), colour)));
        all.push(pair("font-size", &format!("{}px", style.font().size)));
        for (at, side) in ["top", "right", "bottom", "left"].iter().enumerate() {
            all.push(pair(&format!("padding-{side}"), &format!("{}px", style.padding[at].px)));
            all.push(pair(&format!("margin-{side}"), &format!("{}px", style.margin[at].map_or(0, |length| length.px))));
            all.push(pair(&format!("border-{side}-width"), &format!("{}px", style.border[at])));
        }
        all
    }

    fn ask(&mut self, what: &str, given: &[Data]) -> Result<Data, String> {
        let words = |at: usize| match given.get(at) {
            Some(Data::Text(text)) => text.as_str(),
            _ => "",
        };
        let amount = |at: usize| match given.get(at) {
            Some(Data::Number(value)) => *value,
            _ => -1.0,
        };
        let is_on = |at: usize| given.get(at) == Some(&Data::Bool(true));
        match what {
            "now" => return Ok(Data::Number(self.outside.now())),
            "address" => return Ok(text(&self.place.address)),
            "base" => return Ok(text(&self.place.base)),
            "language" => return Ok(text(self.place.language)),
            "secure" => return Ok(Data::Bool(!self.place.address.starts_with("http:"))),
            "hidden" => return Ok(Data::Bool(false)),
            "inline" => return Ok(Data::Bool(self.policy.runs_attributes())),
            "known" => return Ok(Data::Bool(html::known(words(0)).is_some())),
            "random" => return Ok(Data::Text(self.outside.random().iter().map(|b| format!("{b:02x}")).collect())),
            "cookies" => return Ok(Data::Text(self.outside.cookies())),
            "setCookie" => self.outside.set_cookie(words(0)),
            "window" => {
                let Around { media, scroll, ratio } = self.around;
                return Ok(Data::List([number(media.width), number(media.height), number(ratio), number(scroll.0), number(scroll.1)].into()));
            }
            "page" => return Ok(Data::List([number(self.shown.layout.width), number(self.shown.layout.height)].into())),
            "media" => return Ok(Data::Bool(Css::new(self.around.media).wants(words(0)))),
            "kept" | "keep" | "keptKeys" => {
                let (kept, origin) = (if words(0) == "site" { &self.site } else { &self.tab }, self.origin());
                let mut kept = kept.borrow_mut();
                return Ok(match (what, given.len()) {
                    ("kept", _) => kept.0.get(&origin).and_then(|all| all.get(words(1))).map_or(Data::None, |value| text(value)),
                    ("keptKeys", _) => Data::List(kept.0.get(&origin).into_iter().flat_map(BTreeMap::keys).map(|name| text(name)).collect()),
                    (_, 3) => Data::Bool(kept.keep(&origin, words(1), words(2))),
                    (_, 2) => {
                        if let Some(all) = kept.0.get_mut(&origin) {
                            all.remove(words(1));
                        }
                        Data::None
                    }
                    _ => {
                        kept.0.remove(&origin);
                        Data::None
                    }
                });
            }
            "console" | "unheard" => {
                let line = if what == "console" { format!("{}: {}", words(0), words(1)) } else { words(0).into() };
                if self.lines < MOST_LINES {
                    self.lines += 1;
                    self.wish(Wish::Console(short(&line)));
                }
            }
            "alert" => self.wish(Wish::Say(short(words(0)))),
            "go" => self.wish(Wish::Go { to: words(0).into(), replaces: is_on(1) }),
            "open" => self.wish(Wish::Open(words(0).into())),
            "reload" => self.wish(Wish::Reload),
            "history" => self.wish(Wish::History(amount(0) as i32)),
            "scroll" => {
                let room = |all: i32, seen: i32| f64::from((all - seen).max(0));
                let (Around { media, .. }, layout) = (self.around, &self.shown.layout);
                self.around.scroll = (amount(0).clamp(0.0, room(layout.width, media.width)) as i32, amount(1).clamp(0.0, room(layout.height, media.height)) as i32);
                self.wish(Wish::Scroll(self.around.scroll.0, self.around.scroll.1));
            }
            "rename" => {
                if policy::origin(words(0)) != policy::origin(&self.place.address) {
                    return Err("another site's address cannot be shown".into());
                }
                self.place.go(words(0));
                self.wish(Wish::Rename(words(0).into(), is_on(1)));
            }
            // One of the places the page was at.
            "went" => _ = self.place.go(words(0)),
            "fetch" => return Ok(self.fetch(given).map_or(Data::None, text)),
            "newElement" => {
                let made = self.shown.document.new_element(words(0));
                self.young.extend(made);
                return Ok(id_or_none(made));
            }
            "newText" => {
                let made = self.shown.document.new_text(words(0));
                self.young.extend(made);
                return Ok(id_or_none(made));
            }
            "read" => {
                let made = self.shown.document.read(words(0));
                self.young.extend(made);
                // What `innerHTML` brings is never run.
                if let Some(made) = made && !is_on(1) {
                    let document = &self.shown.document;
                    self.ran.extend(document.below(made).filter(|id| document.name(*id) == "script"));
                }
                return Ok(id_or_none(made));
            }
            "focused" => return Ok(id_or_none(self.focused)),
            "title" => return Ok(Data::Text(self.shown.document.title())),
            "at" => {
                let document = &self.shown.document;
                let at = self.shown.layout.at(amount(0) as i32, amount(1) as i32).map(|piece| piece.node);
                return Ok(id_or_none(at.and_then(|at| if document.element(at).is_some() { Some(at) } else { document.parent(at) })));
            }
            "byId" => {
                let document = &self.shown.document;
                return Ok(id_or_none(document.elements().find(|(_, element)| element.attribute("id") == Some(words(0))).map(|(id, _)| id)));
            }
            _ => return self.ask_part(what, given),
        }
        Ok(Data::None)
    }

    /// Why a request is not made, if so.
    fn fetch(&mut self, given: &[Data]) -> Option<&'static str> {
        let [Data::Number(at), Data::Text(to), Data::Text(method), Data::List(headers), body, Data::Bool(cookies)] = given else { return Some("this is no request") };
        let headers: Vec<(String, String)> = headers.iter().filter_map(|header| match header {
            Data::List(pair) => match &**pair {
                [Data::Text(name), Data::Text(value)] => Some((name.clone(), value.clone())),
                _ => None,
            },
            _ => None,
        }).filter(|(name, value)| policy::may_set(name, value)).collect();
        let to = to.split('#').next().unwrap_or("");
        let secret = self.place.address.starts_with("https:");
        if policy::origin(to).is_empty() || secret && !to.starts_with("https:") {
            return Some("this address cannot be asked");
        }
        if !matches!(&**method, "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE") {
            return Some("this cannot be asked of a server");
        }
        if !self.policy.connects(&self.place.address, to) {
            return Some("the site does not allow this address");
        }
        if self.asked >= MOST_ASKED {
            return Some("too many requests at once");
        }
        self.asked += 1;
        let body = if let Data::Text(body) = body { Some(body.clone()) } else { None };
        self.wishes.push(Wish::Ask(Request { number: *at as u32, to: to.into(), method: method.clone(), headers, body, cookies: *cookies }));
        None
    }

    /// Something of one part, by its number.
    fn ask_part(&mut self, what: &str, given: &[Data]) -> Result<Data, String> {
        let count = self.shown.document.len();
        let part = |at: usize| match given.get(at) {
            Some(Data::Number(value)) if *value >= 0.0 && (*value as usize) < count => Some(*value as Id),
            _ => None,
        };
        let words = |at: usize| match given.get(at) {
            Some(Data::Text(text)) => text.as_str(),
            _ => "",
        };
        let is_on = |at: usize| given.get(at) == Some(&Data::Bool(true));
        if what == "select" {
            let Some(wanted) = self.select(words(1)) else { return Ok(Data::None) };
            let document = &self.shown.document;
            // From the document its outermost part counts too.
            let (from, skips) = part(0).map_or((Document::ROOT, 0), |from| (from, 1));
            let most = if is_on(2) { 1 } else { usize::MAX };
            return Ok(ids(document.below(from).skip(skips).filter(|id| document.element(*id).is_some_and(|element| !element.name.starts_with('#')) && wanted.fits(document, *id)).take(most)));
        }
        if what == "focus" {
            self.focused = part(0);
            self.wish(Wish::Focus(self.focused));
            return Ok(Data::None);
        }
        let Some(id) = part(0) else { return Err(format!("no part of the page for {what}")) };
        let shown = &mut self.shown;
        let (document, filled) = (&mut shown.document, &mut shown.filled);
        let is_element = |id: &Id| document.element(*id).is_some_and(|element| !element.name.starts_with('#'));
        Ok(match what {
            "name" => match document.name(id) { "" => Data::None, name => text(name) },
            "text" => Data::Text(document.text(id)),
            "words" => Data::Text(self.words(id)),
            "around" => id_or_none(match words(1) {
                "parent" => document.parent(id),
                "first" => document.children(id).next(),
                "last" => document.last(id),
                "next" => document.next(id),
                _ => document.before(id),
            }),
            "children" => ids(document.children(id).filter(|id| !is_on(1) || is_element(id))),
            "own" => ids(document.below(id).filter(is_element)),
            "named" => ids(document.below(id).skip(1).filter(|id| document.name(*id) == words(1))),
            "top" => number(document.top(id)),
            "within" => Data::Bool(part(1).is_some_and(|other| document.within(id, other))),
            // Whether it comes after the other in the page.
            "follows" => Data::Bool(document.below(document.top(id)).find(|at| *at == id || Some(*at) == part(1)) != Some(id)),
            "written" => {
                let mut all = String::new();
                document.written(id, is_on(1), &mut all);
                Data::Text(all)
            }
            "attribute" => document.attribute(id, words(1)).map_or(Data::None, text),
            "attributes" => Data::List(document.attributes(id).map(|(name, value)| pair(name, value)).collect()),
            "matches" => match self.select(words(1)) {
                Some(wanted) => Data::Bool(wanted.fits(&self.shown.document, id)),
                None => Data::None,
            },
            "rect" => Data::List(self.rect(id).into_iter().map(number).collect()),
            "style" => Data::List(self.style(id)),
            "picture" => shown.pictures.get(&id).map_or(Data::None, |(w, h)| Data::List([number(*w), number(*h)].into())),
            "form" => id_or_none(form::form_of(document, id)),
            "fields" => Data::List(form::fields(document, filled, id, None).iter().map(|(name, value)| pair(name, value)).collect()),
            "value" => match Kind::of(document, id) {
                Kind::Check | Kind::Choice => text(document.attribute(id, "value").unwrap_or("on")),
                _ => Data::Text(filled.words(document, id)),
            },
            "checked" => Data::Bool(filled.on(document, id)),
            "chosen" => number(filled.one(document, id) as u32),
            "valid" => Data::Bool(self.is_valid(id)),
            "wrongField" => {
                if let Some(Data::Text(why)) = given.get(1) {
                    self.wrong.insert(id, why.clone());
                }
                self.wrong.get(&id).map_or(Data::None, |why| text(why))
            }
            "press" => { self.wish(Wish::Press(id)); Data::None }
            "submit" => { self.wish(Wish::Send { form: id, by: part(1) }); Data::None }
            "see" => { self.wish(Wish::See(id)); Data::None }
            // What changes it.
            "copy" => {
                let copy = document.copy(id, is_on(1));
                self.young.extend(copy);
                id_or_none(copy)
            }
            "setAttribute" | "removeAttribute" | "write" | "put" | "take" => {
                let mut seen = document.top(id) == Document::ROOT;
                let done = match what {
                    "setAttribute" => document.set_attribute(id, words(1), words(2)),
                    "removeAttribute" => { document.remove_attribute(id, words(1)); true }
                    "write" => { document.write(id, words(1)); true }
                    "take" => { document.take(id); true }
                    _ => {
                        let Some(parent) = part(1) else { return Ok(Data::Bool(false)) };
                        seen |= document.top(parent) == Document::ROOT;
                        // A fragment gives what it holds.
                        let all: Vec<Id> = if document.name(id) == FRAGMENT { document.children(id).collect() } else { [id].into() };
                        // One before itself stays where it is.
                        let before = part(2).and_then(|before| if before == id { document.next(before) } else { Some(before) });
                        if all.contains(&Document::ROOT) { false } else { all.into_iter().all(|one| document.put(one, parent, before)) }
                    }
                };
                self.changed |= seen;
                Data::Bool(done)
            }
            "setValue" | "setChecked" | "choose" | "reset" => {
                match (what, Kind::of(document, id)) {
                    ("setValue", Kind::Line { .. }) if document.attribute(id, "type").is_none_or(|kind| !kind.eq_ignore_ascii_case("hidden")) => filled.write(id, words(1).replace(['\r', '\n'], "")),
                    ("setValue", Kind::Words) => filled.write(id, words(1).into()),
                    ("setValue", _) => {
                        // A button says it.
                        document.set_attribute(id, "value", words(1));
                        self.changed = true;
                    }
                    ("setChecked", _) => filled.set_on(document, id, is_on(1)),
                    ("choose", _) => {
                        if let Some(Data::Number(one)) = given.get(1) && *one >= 0.0 {
                            filled.choose(id, *one as usize);
                        }
                    }
                    _ => filled.reset(document, Some(id)),
                }
                self.redrawn = true;
                Data::None
            }
            _ => return Err(format!("nobody knows {what}")),
        })
    }
}

/// The scripts of one page.
pub struct Scripts {
    engine: Engine,
    world: Rc<RefCell<World>>,
    /// What is done before the page is whole.
    steps: VecDeque<Step>,
    /// A script that is waited for; nothing overtakes it.
    waits: Option<Id>,
    run: usize,
    /// When a timer is due.
    due: Option<f64>,
    ended: Option<String>,
}

impl Scripts {
    /// For a page that came with these `Content-Security-Policy` headers; none if
    /// it does not want scripts.
    pub fn new(outside: Rc<dyn Outside>, place: Place, policy: Policy, around: Around, site: Rc<RefCell<Kept>>, tab: Rc<RefCell<Kept>>) -> Option<Self> {
        if !policy.runs() {
            return None;
        }
        let world = Rc::new(RefCell::new(World {
            outside, shown: Shown::default(), around, place, policy, site, tab, until: f64::INFINITY, changed: false, redrawn: false, focused: None, wishes: Vec::new(), gone: Vec::new(),
            young: BTreeSet::new(), ran: BTreeSet::new(), wrong: BTreeMap::new(), selectors: BTreeMap::new(), places: None, lines: 0, asked: 0,
        }));
        let mut engine = Engine::new(ROOM);
        engine.host = Some(Box::new(Hold(world.clone())));
        engine.fuel = STEPS;
        let begun = engine.bring("page.js", PAGE);
        let ended = begun.err().map(|stop| engine.why(&stop));
        Some(Self { engine, world, steps: VecDeque::new(), waits: None, run: 0, due: None, ended })
    }

    /// Why the scripts of the page were stopped, if they were.
    pub fn ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }

    /// About how many bytes they take.
    pub fn weight(&self) -> usize {
        self.engine.heap.kept + self.engine.heap.taken
    }

    /// Have the engine do something with the page.
    fn task<T>(&mut self, shown: &mut Shown, f: impl FnOnce(&mut Engine) -> Got<T>) -> Option<T> {
        if self.ended.is_some() {
            return None;
        }
        {
            let mut world = self.world.borrow_mut();
            core::mem::swap(&mut world.shown, shown);
            world.until = world.outside.now() + PATIENCE;
        }
        self.engine.fuel = STEPS;
        let mut done = f(&mut self.engine);
        if let Err(Stop::Throw(error)) = &done {
            let error = error.clone();
            if let Err(stop @ Stop::End(_)) = tell(&mut self.engine, "failed", Vec::new(), Some(error)) {
                done = Err(stop);
            }
        }
        let mut ended = if let Err(Stop::End(why)) = &done { Some(String::from(*why)) } else { None };
        if ended.is_none() {
            // What waits for its turn, and when the next timer is due.
            match self.engine.settle().and_then(|()| tell(&mut self.engine, "next", Vec::new(), None)) {
                Ok(Value::Number(next)) => self.due = (next >= 0.0).then(|| self.world.borrow().outside.now() + next),
                Ok(_) => {}
                Err(stop) => ended = Some(self.engine.why(&stop)),
            }
        }
        core::mem::swap(&mut self.world.borrow_mut().shown, shown);
        let late = { let world = self.world.borrow(); world.outside.now() >= world.until };
        if late && ended.is_some() {
            ended = Some("the script took too long".into());
        }
        if ended.is_some() {
            self.steps.clear();
            (self.waits, self.due, self.ended) = (None, None, ended);
        }
        done.ok()
    }

    fn tell(&mut self, shown: &mut Shown, what: &str, given: Vec<Data>) -> Option<Data> {
        self.task(shown, |engine| {
            let said = tell(engine, what, given, None)?;
            engine.to_data(&said)
        })
    }

    /// The window, or what is seen of the page, is another.
    pub fn look(&mut self, around: Around) {
        self.world.borrow_mut().around = around;
    }

    /// The page was laid out again.
    pub fn laid(&mut self) {
        self.world.borrow_mut().places = None;
    }

    /// The page is there: see what there is to run.
    pub fn begin(&mut self, shown: &mut Shown) {
        let document = &shown.document;
        for (id, element) in document.elements() {
            if element.name == "meta" && element.attribute("http-equiv").is_some_and(|name| name.eq_ignore_ascii_case("content-security-policy")) {
                // It is for what comes after it; this takes it for all.
                self.world.borrow_mut().policy.add(document.attribute(id, "content").unwrap_or(""));
            }
        }
        let all: Vec<Id> = document.elements().filter(|(id, _)| is_script(document, *id)).map(|(id, _)| id).collect();
        let has = |id: Id, name: &str| document.attribute(id, name).is_some();
        let (late, now): (Vec<Id>, Vec<Id>) = all.into_iter().partition(|id| has(*id, "src") && (has(*id, "defer") || has(*id, "async")));
        let (free, deferred): (Vec<Id>, Vec<Id>) = late.into_iter().partition(|id| has(*id, "async"));
        self.world.borrow_mut().ran.extend(now.iter().chain(&deferred).chain(&free));
        self.steps.extend(now.into_iter().chain(deferred).map(Step::Script));
        self.steps.push_back(Step::State("interactive"));
        self.steps.extend(free.into_iter().map(Step::Script));
        self.steps.push_back(Step::State("complete"));
        self.tell(shown, "begin", Vec::new());
    }

    /// Whether something waits to be done with [`Self::step`].
    pub fn is_busy(&self) -> bool {
        self.waits.is_none() && !self.steps.is_empty()
    }

    /// Whether the page is not whole yet.
    pub fn is_young(&self) -> bool {
        self.waits.is_some() || !self.steps.is_empty()
    }

    /// Do the next thing of the page's beginning, or say what it takes.
    pub fn step(&mut self, shown: &mut Shown) -> Next {
        if self.waits.is_some() {
            return Next::Nothing;
        }
        match self.steps.pop_front() {
            None => Next::Nothing,
            Some(Step::State(state)) => {
                self.tell(shown, "state", [text(state)].into());
                Next::More
            }
            Some(Step::Script(id)) => {
                let document = &shown.document;
                if (id as usize) >= document.len() || !is_script(document, id) {
                    return Next::More;
                }
                if let Some(source) = document.attribute(id, "src") {
                    self.waits = Some(id);
                    return Next::Bring(id, source.trim().into());
                }
                let (code, nonce) = (document.text(id), document.attribute(id, "nonce").unwrap_or("").to_string());
                if self.world.borrow().policy.runs_inline(&nonce, &code) {
                    self.script(shown, id, "page", &code);
                } else {
                    self.world.borrow_mut().wish(Wish::Console("the site does not allow a script in its page".into()));
                }
                Next::More
            }
        }
    }

    /// Whether the page's site allows a script from `to`, a whole address.
    pub fn may_run(&self, document: &Document, id: Id, to: &str) -> bool {
        let world = self.world.borrow();
        // Those in the page itself were known before any ran.
        world.policy.runs_from(&world.place.address, to, document.attribute(id, "nonce").unwrap_or(""), !self.is_first(id))
    }

    /// Whether the page's site lets its scripts ask this address.
    pub fn may_ask(&self, to: &str) -> bool {
        let world = self.world.borrow();
        world.policy.connects(&world.place.address, to)
    }

    fn is_first(&self, id: Id) -> bool {
        self.steps.iter().any(|step| matches!(step, Step::State("complete"))) && self.waits == Some(id)
    }

    /// A script that was to be brought is here, or did not come.
    pub fn came(&mut self, shown: &mut Shown, id: Id, name: &str, code: Option<&str>) {
        self.waits = None;
        if let Some(code) = code {
            self.script(shown, id, name, code);
        }
        self.tell(shown, "event", [text(if code.is_some() { "load" } else { "error" }), number(id)].into());
    }

    fn script(&mut self, shown: &mut Shown, id: Id, name: &str, code: &str) {
        self.run += 1;
        if self.run > MOST_SCRIPTS {
            return;
        }
        self.task(shown, |engine| tell(engine, "running", [number(id)].into(), None));
        self.task(shown, |engine| engine.evaluate(name, code).map(drop));
        self.task(shown, |engine| tell(engine, "running", Vec::new(), None));
    }

    /// Scripts that scripts put into the page are to be run too.
    fn find_new(&mut self, document: &Document) {
        let mut world = self.world.borrow_mut();
        let new: Vec<Id> = document.elements().filter(|(id, element)| element.name == "script" && !world.ran.contains(id) && is_script(document, *id)
            && (element.attribute("src").is_some() || document.children(*id).next().is_some())).map(|(id, _)| id).collect();
        world.ran.extend(&new);
        drop(world);
        // Before what else is left of the page.
        new.into_iter().rev().for_each(|id| self.steps.push_front(Step::Script(id)));
    }

    /// What has changed since this was last asked: the page is another, and
    /// whether it only has to be drawn again.
    pub fn changed(&mut self, document: &Document) -> (bool, bool) {
        let (changed, redrawn) = {
            let mut world = self.world.borrow_mut();
            (core::mem::take(&mut world.changed), core::mem::take(&mut world.redrawn))
        };
        if changed && self.ended.is_none() {
            self.find_new(document);
        }
        (changed, redrawn)
    }

    pub fn wishes(&mut self) -> Vec<Wish> {
        core::mem::take(&mut self.world.borrow_mut().wishes)
    }

    /// Parts that are no more since this was last asked.
    pub fn gone(&mut self) -> Vec<Id> {
        core::mem::take(&mut self.world.borrow_mut().gone)
    }

    // What the person does. Each says whether what follows by itself goes on.

    /// A click on a part. `false` if a script had it, or what it does by itself is
    /// among the wishes.
    pub fn click(&mut self, shown: &mut Shown, id: Id, at: (i32, i32), control: bool, shift: bool) -> bool {
        let id = element_of(&shown.document, id);
        let more = Data::List([number(at.0), number(at.1), Data::Bool(control), Data::Bool(shift)].into());
        self.tell(shown, "click", [number(id), more].into()) != Some(Data::Bool(false))
    }

    /// `mousedown`, `pointermove` and the like, in the window's own places.
    pub fn mouse(&mut self, shown: &mut Shown, kind: &str, id: Option<Id>, at: (i32, i32), button: i32, buttons: i32) -> bool {
        let id = id.map(|id| element_of(&shown.document, id));
        self.tell(shown, "mouse", [text(kind), id_or_none(id), Data::List([number(at.0), number(at.1), number(button), number(buttons)].into())].into()) != Some(Data::Bool(false))
    }

    pub fn key(&mut self, shown: &mut Shown, id: Option<Id>, key: &Key) -> bool {
        let told = Data::List([text(&key.key), text(key.code), number(key.number), Data::Bool(key.control), Data::Bool(key.shift), Data::Bool(key.alt), Data::Bool(false)].into());
        self.tell(shown, "key", [text(if key.down { "keydown" } else { "keyup" }), id_or_none(id), told].into()) != Some(Data::Bool(false))
    }

    /// An event of a part, such as `input` or `change`.
    pub fn event(&mut self, shown: &mut Shown, kind: &str, id: Id) -> bool {
        self.tell(shown, "event", [text(kind), number(id)].into()) != Some(Data::Bool(false))
    }

    /// One of the window: `resize` or `scroll`.
    pub fn window(&mut self, shown: &mut Shown, kind: &str) {
        self.tell(shown, "event", [text(kind), text(if kind == "scroll" { "document" } else { "window" })].into());
    }

    /// The keyboard is on another part.
    pub fn focus(&mut self, shown: &mut Shown, id: Option<Id>) {
        let old = core::mem::replace(&mut self.world.borrow_mut().focused, id);
        if old == id {
            return;
        }
        for (part, kinds) in [(old, ["blur", "focusout"]), (id, ["focus", "focusin"])] {
            if let Some(part) = part.filter(|part| (*part as usize) < shown.document.len()) {
                kinds.iter().for_each(|kind| _ = self.event(shown, kind, part));
            }
        }
    }

    /// The person sends a form; what comes of it is among the wishes.
    pub fn submit(&mut self, shown: &mut Shown, by: Id) {
        if let Some(form) = form::form_of(&shown.document, by) {
            let button = Some(by).filter(|by| Kind::of(&shown.document, *by) == Kind::Button(Press::Send));
            self.tell(shown, "submit", [number(form), id_or_none(button)].into());
        }
    }

    /// A place in the page was gone to.
    pub fn renamed(&mut self, shown: &mut Shown, address: &str) {
        let old = self.world.borrow_mut().place.go(address);
        if old != address {
            self.tell(shown, "hash", [text(&old), text(address)].into());
        }
    }

    /// Go back (-1) or on (1) if that is a place this page was at; its address.
    pub fn travel(&mut self, shown: &mut Shown, by: i32) -> Option<String> {
        match self.tell(shown, "travel", [Data::Number(by.into())].into())? {
            Data::Text(address) => Some(address),
            _ => None,
        }
    }

    // Time and answers.

    /// When something is due, in milliseconds since 1970.
    pub fn due(&self) -> Option<f64> {
        self.due
    }

    /// Run the timers that are due.
    pub fn wake(&mut self, shown: &mut Shown) {
        self.tell(shown, "wake", Vec::new());
    }

    /// What a server answered, or why it did not: status, address, headers and
    /// text.
    pub fn answer(&mut self, shown: &mut Shown, number_: u32, answer: Result<(u16, String, Vec<(String, String)>, String), &str>) {
        {
            let mut world = self.world.borrow_mut();
            world.asked = world.asked.saturating_sub(1);
        }
        let given = match answer {
            Err(why) => [number(number_), text(why)].into(),
            Ok((status, address, headers, body)) => {
                let headers = headers.iter().map(|(name, value)| pair(name, value)).collect();
                [number(number_), Data::None, number(status), Data::Text(address), Data::List(headers), Data::Text(body)].into()
            }
        };
        self.tell(shown, "answer", given);
    }
}

/// Have `page.js` do something.
fn tell(engine: &mut Engine, what: &str, given: Vec<Data>, value: Option<Value>) -> Got<Value> {
    let Some(page) = engine.kept.last().cloned() else { return Ok(Value::Undefined) };
    let what = engine.data(Data::Text(what.into()));
    let mut all: Vec<Value> = [what].into();
    all.extend(given.into_iter().map(|data| engine.data(data)));
    all.extend(value);
    engine.call(&page, Value::Undefined, all)
}

fn element_of(document: &Document, id: Id) -> Id {
    if document.element(id).is_some() { id } else { document.parent(id).unwrap_or(Document::ROOT) }
}

/// A key as scripts know it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub key: String,
    pub code: &'static str,
    pub number: u32,
    pub down: bool,
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}

const LETTERS: [&str; 26] = ["KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ"];
const DIGITS: [&str; 10] = ["Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Digit0"];
const MARKS: [(&str, u32); 12] = [("Minus", 189), ("Equal", 187), ("BracketLeft", 219), ("BracketRight", 221), ("Backslash", 220), ("Backslash", 220), ("Semicolon", 186), ("Quote", 222), ("Backquote", 192), ("Comma", 188), ("Period", 190), ("Slash", 191)];
const FUNCTIONS: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];

impl Key {
    /// Of a keyboard's number for a key, and what it writes.
    pub fn new(code: u16, writes: &str, down: bool, (control, shift, alt): (bool, bool, bool)) -> Option<Self> {
        let named = |name: &'static str, number: u32| (Some(name), name, number);
        let (key, name, number): (Option<&str>, &'static str, u32) = match code {
            0x04..=0x1d => (None, LETTERS[usize::from(code) - 4], 65 + u32::from(code) - 4),
            0x1e..=0x27 => (None, DIGITS[usize::from(code) - 0x1e], if code == 0x27 { 48 } else { 49 + u32::from(code) - 0x1e }),
            0x28 => named("Enter", 13),
            0x58 => (Some("Enter"), "NumpadEnter", 13),
            0x29 => named("Escape", 27),
            0x2a => named("Backspace", 8),
            0x2b => named("Tab", 9),
            0x2c => (Some(" "), "Space", 32),
            0x2d..=0x38 => { let (name, number) = MARKS[usize::from(code) - 0x2d]; (None, name, number) }
            0x3a..=0x45 => named(FUNCTIONS[usize::from(code) - 0x3a], 112 + u32::from(code) - 0x3a),
            0x4a => named("Home", 36),
            0x4b => named("PageUp", 33),
            0x4c => named("Delete", 46),
            0x4d => named("End", 35),
            0x4e => named("PageDown", 34),
            0x4f => named("ArrowRight", 39),
            0x50 => named("ArrowLeft", 37),
            0x51 => named("ArrowDown", 40),
            0x52 => named("ArrowUp", 38),
            0xe0 | 0xe4 => (Some("Control"), if code == 0xe0 { "ControlLeft" } else { "ControlRight" }, 17),
            0xe1 | 0xe5 => (Some("Shift"), if code == 0xe1 { "ShiftLeft" } else { "ShiftRight" }, 16),
            0xe2 | 0xe6 => (Some("Alt"), if code == 0xe2 { "AltLeft" } else { "AltRight" }, 18),
            _ if !writes.is_empty() => (None, "Unidentified", 0),
            _ => return None,
        };
        let key = match key {
            Some(key) => key.into(),
            None if !writes.is_empty() => writes.into(),
            // One that writes nothing with Ctrl is still that letter.
            None => match name.strip_prefix("Key").or(name.strip_prefix("Digit")) {
                Some(letter) => if shift { letter.into() } else { letter.to_ascii_lowercase() },
                None => "Unidentified".into(),
            },
        };
        Some(Self { key, code: name, number, down, control, shift, alt })
    }
}

#[cfg(test)]
mod tests;
