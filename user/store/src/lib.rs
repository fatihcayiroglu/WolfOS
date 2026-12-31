//! WolfOS desktop application "store" (ADR-0537), in Rust: what the
//! publishers the person trusts offer, to get, upgrade and remove.
//!
//!     store [--ca FILE | FILE.wpkg]
//!
//! With a package it asks for that one, which WolfFiles does for a double click on it
//! (ADR-0569); the catalogs are for whoever presses Look again.
//!
//! It reads whom the person trusts and what is installed, which WolfPkg keeps
//! in `/apps`, and gets each publisher's catalog. It can change none of that:
//! it brings a package into its own folder and asks, and the desktop shows
//! the person what the package is and installs it, or not (ADR-0536). A
//! server is not trusted to say what is offered, only the publisher's key.
//! `--ca` names another authority for servers, as for `get`.
//!
//! Tab and the arrows go through the buttons, Enter or Space presses one, R
//! looks again, Q or Escape leaves.
#![no_std]

#[macro_use]
extern crate wolfos;

use wolfos::access::{Access, Did, Focus, Role, DISABLED, LIVE};
use wolfos::alloc::{format, string::String, sync::Arc, vec, vec::Vec};
use wolfos::look::{Look, Theme};
use wolfos::net::{self, Stream};
use wolfos::{ask, File, Gfx, NewFile, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_RESIZE, EV_WHEEL};
use wolfos_web::ClientConfig;
use wolfos_web::catalog::{self, Installed, Item, Now, Publisher, Serials, version_text};
use wolfos_web::http::{Address, Answer, Error, Link};
use wolfos_web::tls::{Secure, Trust};

const SIZE: (u32, u32) = (520, 360);
/// A letter's width.
const LETTER: i32 = 6;
/// From the top: what goes on, and the list with its rows.
const LIST: i32 = 56;
const ROW: i32 = 38;
/// How often a page may say that it moved.
const MOVES: usize = 5;
/// The most of a file read whole: more than a package has (`wolfpkg::MAX_PACKAGE`).
const MOST_FILE: usize = 1025 * 1024;
const SEEN: &str = "seen";
const EACCES: u64 = 13;
const EAGAIN: u64 = 11;

static mut LIST_OF: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();

/// The window's own words, for a desktop in Turkish (ADR-0533).
const TURKISH: &[(&str, &str)] = &[
    ("Look again", "Yenile"), ("Get", "Edin"), ("Upgrade", "Yükselt"), ("Remove", "Kaldır"),
    ("from another", "başkasından"), ("of", "yayıncı:"), ("may use:", "izinleri:"), ("nothing", "yok"),
    ("files", "dosyalar"), ("network", "ağ"), ("microphone", "mikrofon"), ("camera", "kamera"), ("asks for each use", "her kullanımda sorar"),
    ("Choose a program", "Bir program seçin"), ("Nothing is offered", "Sunulan bir şey yok"),
    ("Answer the question above first", "Önce yukarıdaki soruyu yanıtlayın"),
    ("You trust no publisher with a catalog yet.", "Henüz kataloğu olan bir yayıncıya güvenmiyorsunuz."),
    ("A publisher gives you a file. In WolfTerminal: pkg trust FILE", "Yayıncı size bir dosya verir. WolfTerminal'de: pkg trust DOSYA"),
    ("may not use the network", "ağı kullanamaz"), ("looking", "bakılıyor"), ("getting it", "indiriliyor"),
    ("installed", "kuruldu"), ("removed", "kaldırıldı"), ("you did not allow it", "izin vermediniz"),
    ("the package is not what was offered", "paket sunulan paket değil"), ("is not from who you trust", "güvendiğiniz birinden değil"),
    ("is there already", "zaten var"), ("there is no room", "yer yok"), ("could not be done", "yapılamadı"), ("could not be saved", "kaydedilemedi"), ("could not be read", "okunamadı"), ("the package is not one", "bu bir paket değil"),
    ("the catalog is older than one seen before", "katalog daha önce görülenden eski"),
    ("the catalog is not from who you trust", "katalog güvendiğiniz kişiden değil"), ("that is no catalog", "bu bir katalog değil"),
    ("the server did not prove its name", "sunucu adını kanıtlayamadı"), ("no whole answer", "yanıt eksik"),
    ("the server has it not", "sunucuda yok"), ("the address is not one", "adres geçersiz"), ("it is larger than it may be", "olabileceğinden büyük"),
    ("no such host", "böyle bir sunucu yok"), ("no network device", "ağ aygıtı yok"), ("offline", "çevrimdışı"),
    ("host unreachable", "sunucuya ulaşılamıyor"), ("connection refused or reset", "bağlantı reddedildi ya da koptu"),
    ("no answer in time", "zamanında yanıt gelmedi"), ("not allowed", "izin yok"), ("failed", "başarısız"),
];
const MAY: [&str; 4] = ["files", "network", "microphone", "camera"];

/// Why something was not done; or the person closed the window.
enum No {
    Because(&'static str),
    Leave,
}

impl From<&'static str> for No {
    fn from(why: &'static str) -> Self {
        No::Because(why)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Do {
    Leave,
    Again,
    /// What the button of this offer says.
    Act(usize),
}

struct Offer {
    item: Item,
    /// Whose it is, among the publishers.
    by: usize,
    now: Now,
}

struct Store {
    window: Window,
    size: (u32, u32),
    look: Look,
    focus: Focus,
    /// The first offer that is seen.
    top: usize,
    publishers: Vec<Publisher>,
    offers: Vec<Offer>,
    config: Arc<ClientConfig>,
    /// What was done last: to what, and how it went.
    about: String,
    said: &'static str,
    stale: bool,
    busy: bool,
}

fn read(path: &str) -> Result<Vec<u8>, u64> {
    let mut file = File::open(path)?;
    let (mut whole, mut part) = (Vec::new(), [0; 1024]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(whole),
            _ if whole.len() >= MOST_FILE => return Err(27),
            n => whole.extend_from_slice(&part[..n]),
        }
    }
}

fn text(path: &str) -> String {
    read(path).ok().and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default()
}

/// Kept whole or not at all.
fn save(name: &str, bytes: &[u8]) -> Result<(), u64> {
    let mut file = NewFile::create(name)?;
    file.write(bytes)?;
    file.save()
}

fn installed() -> Vec<Installed> {
    catalog::installed(&text("apps/packages.reg"))
}

fn short(why: Error) -> &'static str {
    match why {
        Error::Tls(_) => "the server did not prove its name",
        Error::Wire(number) => net::error(number),
        Error::Address => "the address is not one",
        _ => "no whole answer",
    }
}

/// As many letters as fit in `wide`.
fn cut(text: &str, wide: i32) -> &str {
    let end = text.char_indices().nth((wide / LETTER).max(0) as usize).map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn width(text: &str) -> i32 {
    text.chars().count() as i32 * LETTER
}

/// A line around a place.
fn frame(list: &mut Gfx, (x, y, w, h): (i32, i32, i32, i32), colour: u32) {
    let (x0, y0, x1, y1) = (x as i16, y as i16, (x + w - 1) as i16, (y + h - 1) as i16);
    list.line(x0, y0, x1, y0, colour).line(x1, y0, x1, y1, colour).line(x1, y1, x0, y1, colour).line(x0, y1, x0, y0, colour);
}

impl Store {
    fn own<'w>(&self, word: &'w str) -> &'w str {
        self.look.own(word, TURKISH)
    }

    fn rows(&self) -> usize {
        ((self.size.1 as i32 - LIST) / ROW).max(1) as usize
    }

    fn say(&mut self, about: &str, said: &'static str) {
        if !about.is_empty() {
            println!("store: {about}: {said}");
        }
        (self.about, self.said, self.stale) = (about.into(), said, true);
    }

    fn label(&self, now: Now) -> &'static str {
        match now {
            Now::New => "Get",
            Now::Older(_) => "Upgrade",
            Now::Here => "Remove",
            Now::Others => "from another",
        }
    }

    fn may(&self, may: u32) -> String {
        let mut words = String::new();
        for (_, word) in MAY.iter().enumerate().filter(|(bit, _)| may & 1 << bit != 0) {
            if !words.is_empty() {
                words += ", ";
            }
            words += self.own(word);
        }
        if words.is_empty() { self.own("nothing").into() } else { words }
    }

    fn draw(&mut self) -> Result<(), u64> {
        // SAFETY: the program has one thread; only this refers to them.
        let (list, access) = unsafe { (&mut *(&raw mut LIST_OF), &mut *(&raw mut ACCESS)) };
        let colours = self.look.colours();
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        // Black buttons on black would not be seen.
        let plain = if self.look.theme == Theme::Strong { (colours.text, colours.ground) } else { (colours.button, colours.text) };
        list.reset().clear(colours.ground);
        access.reset();
        let again = self.own("Look again");
        let wide = width(again) + 18;
        let said = match (self.about.is_empty(), self.said) {
            (true, said) => String::from(self.own(said)),
            (false, said) => format!("{}: {}", self.about, self.own(said)),
        };
        list.text(8, 8, colours.text, 2, "WolfStore");
        list.text(8, 34, if self.busy { colours.accent } else { colours.dim }, 1, cut(&said, w - 16));
        if let Some(part) = access.add(Role::Label, "WolfStore", &said, (8, 8, w - wide - 24, 36)) {
            access.state(part, LIVE);
        }
        let mut button = |list: &mut Gfx, (label, told): (&str, &str), (x, y, wide): (i32, i32, i32), (ground, ink), off: bool| {
            if ground != 0 {
                list.rect(x as i16, y as i16, wide as u16, 20, ground);
            }
            list.text((x + (wide - width(label)) / 2) as i16, y as i16 + 6, ink, 1, label);
            let Some(part) = access.add(Role::Button, label, told, (x, y, wide, 20)) else { return };
            access.state(part, if off { DISABLED } else { 0 });
            if self.focus.on == part {
                frame(list, (x - 2, y - 2, wide + 4, 24), colours.text);
            }
        };
        button(list, (again, ""), (w - wide - 8, 8, wide), plain, self.busy);
        list.rect(0, LIST as i16 - 4, w as u16, (h - LIST + 4).max(0) as u16, colours.field);
        if self.publishers.is_empty() {
            for (n, line) in ["You trust no publisher with a catalog yet.", "A publisher gives you a file. In WolfTerminal: pkg trust FILE"].into_iter().enumerate() {
                list.text(8, (LIST + 8 + n as i32 * 16) as i16, colours.text, 1, cut(self.own(line), w - 16));
            }
        }
        for (row, offer) in self.offers.iter().skip(self.top).take(self.rows()).enumerate() {
            if list.left() < 1024 {
                self.window.draw(list)?;
                list.reset();
            }
            let (y, item) = (LIST + row as i32 * ROW, &offer.item);
            let label = self.own(self.label(offer.now));
            let wide = width(label) + 18;
            let room = w - wide - 32;
            let version = match offer.now {
                Now::Older(was) => format!("{} -> {}", version_text(was), version_text(item.version)),
                _ => version_text(item.version),
            };
            let words = if self.look.language == wolfos::look::Language::Turkish && !item.turkish.is_empty() { &item.turkish } else { &item.words };
            let by = format!("{version}, {} {}, {} {}", self.own("of"), self.publishers[offer.by].name, self.own("may use:"), self.may(item.may));
            list.text(8, y as i16 + 4, colours.text, 1, cut(&item.name, room));
            list.text(8 + (width(&item.name) + 10) as i16, y as i16 + 4, colours.dim, 1, cut(&by, room - width(&item.name) - 10));
            list.text(8, y as i16 + 18, colours.text, 1, cut(words, room));
            let ink = match offer.now {
                Now::Others => (0, colours.dim),
                Now::New | Now::Older(_) => (colours.accent, colours.on_accent),
                Now::Here => plain,
            };
            let told = format!("{} {by}. {words}", item.name);
            button(list, (label, cut(&told, 120 * LETTER)), (w - wide - 12, y + 6, wide), ink, self.busy || offer.now == Now::Others);
        }
        self.stale = false;
        let _ = self.window.describe(access, Some(self.focus.on));
        self.window.draw(list).map(|_| ())
    }

    /// The parts of the window that can be used, in the order they are told.
    fn part(&self, part: usize) -> Option<Do> {
        match part {
            0 => None,
            1 => Some(Do::Again),
            _ => Some(self.top + part - 2).filter(|&n| n < self.offers.len()).map(Do::Act),
        }
    }

    /// Draw what is new, wait up to `ticks` for something, and what the
    /// person wants by it.
    fn turn(&mut self, ticks: u64) -> Result<Option<Do>, No> {
        if self.stale {
            self.draw().map_err(|_| No::Leave)?;
        }
        let Some(event) = self.window.event(ticks).map_err(|_| No::Leave)? else { return Ok(None) };
        // SAFETY: the program has one thread; only this refers to it.
        let access = unsafe { &*(&raw const ACCESS) };
        let last = self.offers.len().saturating_sub(self.rows());
        let does = match event.kind {
            EV_CLOSE => Some(Do::Leave),
            EV_LOOK => {
                self.look = event.look().unwrap_or(self.look);
                let _ = self.window.title("WolfStore");
                self.stale = true;
                None
            }
            EV_RESIZE => {
                self.size = (event.x as u32, event.y as u32);
                self.top = self.top.min(self.offers.len().saturating_sub(self.rows()));
                self.stale = true;
                None
            }
            EV_WHEEL => {
                self.top = self.top.saturating_add_signed(event.wheel().into()).min(last);
                self.stale = true;
                None
            }
            EV_BUTTON if event.down && event.code == 0 => {
                let part = access.at(event.x.into(), event.y.into()).filter(|&part| access.takes_focus(part));
                if let Some(part) = part {
                    (self.focus.on, self.stale) = (part, true);
                }
                part.and_then(|part| self.part(part))
            }
            EV_KEY => {
                // Below the last one seen, and above the first, are more.
                let seen = 1 + self.rows().min(self.offers.len() - self.top);
                if event.down && event.code == 0x51 && self.focus.on == seen && self.top < last {
                    (self.top, self.stale) = (self.top + 1, true);
                    return Ok(None);
                }
                if event.down && event.code == 0x52 && self.focus.on == 2 && self.top > 0 {
                    (self.top, self.stale) = (self.top - 1, true);
                    return Ok(None);
                }
                match self.focus.key(event.code, event.down, access) {
                    Did::Pressed(part) => self.part(part),
                    Did::Moved => {
                        self.stale = true;
                        None
                    }
                    Did::Nothing if !event.down => None,
                    Did::Nothing => match (event.code, event.text_len, event.text[0].to_ascii_lowercase()) {
                        (0x29, ..) | (_, 1, b'q') => Some(Do::Leave),
                        (_, 1, b'r') => Some(Do::Again),
                        _ => None,
                    },
                }
            }
            _ => None,
        };
        match does {
            Some(Do::Leave) => Err(No::Leave),
            // One thing at a time.
            does => Ok(does.filter(|_| !self.busy)),
        }
    }

    /// Have the person answer, with the window alive meanwhile.
    fn asks(&mut self, kind: u64, name: &str) -> Result<(), No> {
        let mut told = false;
        loop {
            match ask::now(kind, name) {
                Err(EAGAIN) => {}
                Ok(()) => return Ok(()),
                Err(why) => return Err(No::Because(match why {
                    EACCES => "you did not allow it",
                    1 => "is not from who you trust",
                    17 => "is there already",
                    28 => "there is no room",
                    _ => "could not be done",
                })),
            }
            if !told {
                told = true;
                self.said = "Answer the question above first";
                self.stale = true;
            }
            self.turn(10)?;
        }
    }

    /// All of the page at `address`, which is no longer than `most`.
    fn page(&mut self, address: &str, most: usize) -> Result<Vec<u8>, No> {
        let mut address = Address::parse(address).ok_or("the address is not one")?;
        for _ in 0..=MOVES {
            let stream = Stream::open(&address.host, address.port).map_err(net::error)?;
            let link = if address.secure {
                Link::Secure(Secure::open(stream, &address.host, self.config.clone()).map_err(|why| short(why.into()))?)
            } else {
                Link::Plain(stream)
            };
            let mut answer = Answer::get(link, &address).map_err(short)?;
            match answer.status {
                200 => {}
                301 | 302 | 303 | 307 | 308 => {
                    address = answer.header("location").and_then(|to| address.follow(to)).ok_or("the server has it not")?;
                    answer.close();
                    continue;
                }
                _ => return Err("the server has it not".into()),
            }
            let (mut whole, mut part) = (Vec::new(), vec![0; 16 * 1024]);
            loop {
                match answer.read(&mut part).map_err(short)? {
                    0 => break,
                    n if whole.len() + n > most => return Err("it is larger than it may be".into()),
                    n => whole.extend_from_slice(&part[..n]),
                }
                self.turn(0)?;
            }
            answer.close();
            return Ok(whole);
        }
        Err("the server has it not".into())
    }

    /// The catalog of publisher `by`.
    fn offered(&mut self, by: usize, seen: &mut Serials) -> Result<(), No> {
        let Publisher { key, address, .. } = self.publishers[by].clone();
        let bytes = self.page(&format!("{}/catalog", address.trim_end_matches('/')), catalog::MOST)?;
        let found = catalog::read(&bytes, &key).map_err(|why| match why {
            catalog::Error::Form => "that is no catalog",
            catalog::Error::Signature => "the catalog is not from who you trust",
        })?;
        // One that was right once but has been replaced hides what is new.
        if !seen.takes(&key, found.serial) {
            return Err("the catalog is older than one seen before".into());
        }
        println!("store: {}: catalog {} offers {}", self.publishers[by].name, found.serial, found.items.len());
        let there = installed();
        self.offers.extend(found.items.into_iter().map(|item| Offer { now: catalog::now(&item, &key, &there), item, by }));
        Ok(())
    }

    fn look_again(&mut self) -> Result<(), No> {
        (self.top, self.focus.on) = (0, 1);
        self.offers.clear();
        self.publishers = catalog::publishers(&text("apps/publishers.reg"));
        self.publishers.retain(|publisher| !publisher.address.is_empty());
        self.say("", "Choose a program");
        if self.publishers.is_empty() {
            println!("store: no publisher with a catalog is trusted");
            return Ok(());
        }
        if net::status() & net::ALLOWED == 0 {
            println!("store: answer the question, or type net allow {}", wolfos::pid());
            match self.asks(ask::NETWORK, "") {
                Err(No::Because(_)) => {
                    self.say("store", "may not use the network");
                    return Ok(());
                }
                other => other?,
            }
        }
        let mut seen = Serials::parse(&text("data/store/seen"));
        let mut wrong = false;
        for by in 0..self.publishers.len() {
            let name = self.publishers[by].name.clone();
            if !wrong {
                (self.about, self.said, self.stale) = (name.clone(), "looking", true);
            }
            self.turn(0)?;
            match self.offered(by, &mut seen) {
                Err(No::Because(why)) => {
                    self.say(&name, why);
                    wrong = true;
                }
                other => other?,
            }
        }
        if save(SEEN, seen.write().as_bytes()).is_err() {
            self.say("store", "could not be saved");
        } else if !wrong {
            self.say("", if self.offers.is_empty() { "Nothing is offered" } else { "Choose a program" });
        }
        if !self.offers.is_empty() {
            self.focus.on = 2;
        }
        Ok(())
    }

    /// Bring the package and have the person say whether to install it.
    fn bring(&mut self, item: &Item, by: usize) -> Result<(), No> {
        self.say(&item.name, "getting it");
        let address = format!("{}/{}-{}.wpkg", self.publishers[by].address.trim_end_matches('/'), item.name, version_text(item.version));
        let package = self.page(&address, item.size)?;
        if !item.is(&package) {
            return Err("the package is not what was offered".into());
        }
        self.hand_over(&item.name, &package)
    }

    /// The desktop reads the package from this program's own folder, and asks.
    fn hand_over(&mut self, name: &str, package: &[u8]) -> Result<(), No> {
        let name = format!("{name}.wpkg");
        save(&name, package).map_err(|why| if why == 28 { "there is no room" } else { "could not be saved" })?;
        let done = self.asks(ask::INSTALL, &name);
        let _ = wolfos::remove(&name);
        done
    }

    fn given(&mut self, path: &str) -> Result<(), No> {
        let file = path.rsplit('/').next().unwrap_or_default();
        let done = match read(path) {
            // Its own name is in it, and the desktop shows that one.
            Ok(package) => {
                self.say(file, "Answer the question above first");
                self.hand_over("given", &package)
            }
            Err(27) => Err("the package is not one".into()),
            Err(_) => Err("could not be read".into()),
        };
        let said = match done {
            Ok(()) => "installed",
            Err(No::Because(why)) => why,
            Err(No::Leave) => return Err(No::Leave),
        };
        self.say(file, said);
        Ok(())
    }

    fn act(&mut self, n: usize) -> Result<(), No> {
        let Some(offer) = self.offers.get(n) else { return Ok(()) };
        let (item, by, now) = (offer.item.clone(), offer.by, offer.now);
        let (done, went) = match now {
            Now::Others => return Ok(()),
            Now::Here => {
                self.about = item.name.clone();
                (self.asks(ask::REMOVE, &item.name), "removed")
            }
            Now::New | Now::Older(_) => (self.bring(&item, by), "installed"),
        };
        match done {
            Ok(()) => self.say(&item.name, went),
            Err(No::Because(why)) => self.say(&item.name, why),
            Err(No::Leave) => return Err(No::Leave),
        }
        let there = installed();
        for offer in &mut self.offers {
            offer.now = catalog::now(&offer.item, &self.publishers[offer.by].key, &there);
        }
        Ok(())
    }

    /// With the package in `file`, or with what is offered.
    fn run(&mut self, file: Option<&str>) -> Result<(), No> {
        let mut next = Some(Do::Again);
        if let Some(path) = file {
            self.given(path)?;
            self.busy = false;
            next = self.turn(1000)?;
        }
        loop {
            self.busy = true;
            match next {
                Some(Do::Again) => self.look_again()?,
                Some(Do::Act(n)) => self.act(n)?,
                _ => {}
            }
            self.busy = false;
            self.stale |= next.is_some();
            next = self.turn(1000)?;
        }
    }
}

fn main(args: wolfos::Args) -> i32 {
    let (authorities, file) = match (args.get(1), args.get(2), args.len()) {
        (None, ..) => (None, None),
        (Some("--ca"), Some(path), 3) => (Some(path), None),
        (Some(path), None, 2) if !path.starts_with('-') => (None, Some(path)),
        _ => {
            println!("store: store [--ca FILE | FILE.wpkg]");
            return 2;
        }
    };
    let mut trust = Trust::web();
    if let Some(path) = authorities
        && read(path).ok().and_then(|pem| trust.also(&pem).ok()).is_none()
    {
        println!("store: no certificate authority in {}", path);
        return 2;
    }
    let config = match trust.config() {
        Ok(config) => config,
        Err(why) => {
            println!("store: {}", why);
            return 5;
        }
    };
    let Ok(window) = Window::new(SIZE.0, SIZE.1, "WolfStore") else {
        println!("store: no window is free");
        return 3;
    };
    let mut store = Store {
        window, size: SIZE, look: Look::default(), focus: Focus::new(), top: 0, publishers: Vec::new(), offers: Vec::new(), config,
        about: String::new(), said: "looking", stale: true, busy: true,
    };
    // Only closing it ends it.
    let _ = store.run(file);
    0
}

entry!(main);
