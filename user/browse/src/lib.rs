//! WolfOS desktop application "browse" (ADR-0538), in Rust: WolfBrowser.
//!
//!     browse [--ca FILE] [ADDRESS|FILE]
//!
//! It shows pages of the web: text, links, tables, pictures and forms, over
//! TLS as `get` speaks it. A site's scripts run only once the person allows them
//! with Ctrl+J, for that site (ADR-0559). It tells servers nothing about the
//! person but what they send. A site's cookies go back to that site alone
//! and are forgotten with the window (ADR-0552). Bookmarks, saved files and
//! whose scripts run are in `data/browse`; what was visited is kept nowhere.
//!
//! Ctrl+L or F6 writes an address, Alt+Left and Alt+Right go back and on,
//! F5 loads again, Escape stops. Tab goes through links and fields, Enter
//! follows. Ctrl+F finds, F3 finds the next. Ctrl+D keeps a bookmark. Ctrl
//! with +, - and 0 makes the page larger, smaller and as it was.
//!
//! Ctrl+T opens a tab, Ctrl+W closes it, and the window with the last; Ctrl+Tab
//! or Ctrl+Page goes on to the next, with Shift or Page Up back, Ctrl with 1 to 9
//! to one. A link opens behind with Ctrl or the middle button. Ctrl+Shift+T
//! brings a closed one back, and Ctrl+Shift+Delete forgets all cookies.
//!
//! The mouse chooses words of a page, twice pressed a whole one, and Shift with
//! the arrows, Home or End goes on from there; so do Shift and the keys where
//! something is written. Ctrl+A chooses all, Ctrl+C copies, Ctrl+X cuts and
//! Ctrl+V pastes, on the desktop's clipboard (ADR-0553).
//! `--ca` names another authority for servers, as for `get`.
#![no_std]

extern crate alloc;
#[macro_use]
extern crate wolfos;

#[path = "../../win/src/font.rs"]
pub mod font;
#[path = "../../win/src/global.rs"]
pub mod global;
mod live;
mod load;
#[path = "../../wolfbrowser/navigation.rs"]
pub mod navigation;
mod paint;
#[path = "../../apps/picture.rs"]
mod picture;
#[path = "../../wolfbrowser/tabs.rs"]
pub mod tabs;

use wolfos::access::{Access, Role, CHECKED, DISABLED, LIVE, SELECTED};
use alloc::{boxed::Box, collections::{BTreeMap, VecDeque}, format, rc::Rc, string::String, vec::Vec};
use wolfos::look::{Look, Theme};
use wolfos::{ask, net, Event, Gfx, NewFile, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_POINTER, EV_RESIZE, EV_SCALE, EV_WHEEL};
use wolfos_model::{bmp, deflate, jpeg, png};
use wolfos_page::choose::{Chosen, Spot};
use wolfos_page::css::{Css, Media};
use wolfos_page::field::{Edit, Field};
use wolfos_page::form::{self, Filled, Kind, Press};
use wolfos_page::html::{Document, Id};
use wolfos_page::layout::{self, Around, Layout, Show, Turned};
use wolfos_page::policy::Policy;
use wolfos_page::scripts::{Scripts, Wish};
use wolfos_page::style::{styles, Base, Style};
use wolfos_page::{data, text};
use wolfos_web::cookies::{same_site, Asked};
use wolfos_web::http::{clean, Address};
use wolfos_web::tls::Trust;

use live::{Allowed, Clock, Store};
use load::{For, Net, Waits, STOPPED};
use navigation::TabNavigation;
use paint::{Hand, Measure, Painted, Place, Shrunk, Strip};
use picture::Picture;
use tabs::Tabs;

const SIZE: (u32, u32) = (640, 440);
/// A letter's width in what is around the page.
const LETTER: i32 = 6;
/// The tabs, and below them the bar with the address.
const TABS: i32 = 20;
const TOP: i32 = TABS + 28;
/// A tab's width, if there is room, and that of the button for a new one.
const TAB: i32 = 150;
const NEW: i32 = 22;
const BOTTOM: i32 = 16;
/// The bar at the right that says which part of the page is seen.
const SIDE: i32 = 8;
const BUTTON: i32 = 24;
/// The reload button, which stops while something comes.
const RELOAD: (i16, i16, i16, i16) = (54, TABS as i16 + 4, 78, TABS as i16 + 24);
const ADDRESS: i32 = 84;

const MOST_PAGE: usize = 4 << 20;
const MOST_SHEETS: usize = 24;
const MOST_SHEET: usize = 512 * 1024;
const MOST_PICTURE: usize = 4 << 20;
/// All pictures of a page.
const MOST_PICTURES: usize = 10 << 20;
const BOOKMARKS: &str = "bookmarks";
const MOST_BOOKMARKS: usize = 200;
const ZOOMS: [i32; 11] = [50, 67, 80, 90, 100, 110, 125, 150, 200, 300, 400];
const START: &str = "start:";
/// On that page alone: have all cookies forgotten.
const FORGET: &str = "start:forget";
/// The same for the scripts of the site behind it: run them no more.
const NO_SCRIPTS: &str = "start:no-scripts:";
/// What the pages of tabs that are not shown may weigh together. One that is over
/// it is brought again when it is looked at.
const MOST_BEHIND: usize = 9 << 20;
const MOST_CLOSED: usize = 10;
/// The longest text the desktop's clipboard takes.
const MOST_COPIED: usize = 32 * 1024;
const EAGAIN: u64 = 11;

static mut LIST: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();

/// The window's own words, for a desktop in Turkish (ADR-0533).
const TURKISH: &[(&str, &str)] = &[
    ("Back", "Geri"), ("Forward", "İleri"), ("Load again", "Yeniden yükle"), ("Stop", "Durdur"), ("Address", "Adres"),
    ("Bookmark", "Yer imi"), ("Start page", "Başlangıç sayfası"), ("Find", "Bul"), ("Page", "Sayfa"), ("Picture", "Resim"),
    ("ready", "hazır"), ("looking", "bakılıyor"), ("getting pictures", "resimler geliyor"), ("getting it", "indiriliyor"),
    ("stopped", "durduruldu"), ("saved as", "kaydedildi:"), ("bookmark kept", "yer imi eklendi"), ("bookmark removed", "yer imi kaldırıldı"),
    ("could not be saved", "kaydedilemedi"), ("there is no room", "yer yok"), ("not found on this page", "bu sayfada bulunamadı"),
    ("this address leads nowhere here", "bu adres burada bir yere götürmüyor"), ("the page is longer than what is shown", "sayfa gösterilenden uzun"),
    ("without its styles", "biçemleri olmadan"), ("scripts are not run", "betikler çalıştırılmaz"), ("en", "tr"),
    ("Scripts", "Betikler"), ("the page has scripts, Ctrl+J runs them", "sayfanın betikleri var, Ctrl+J çalıştırır"),
    ("the page's scripts were ended", "sayfanın betikleri sonlandırıldı"), ("the page leads on and on", "sayfa durmadan başka yere götürüyor"),
    ("the page wanted to save another file", "sayfa bir dosya daha kaydetmek istedi"), ("the page wanted to open another", "sayfa bir sekme daha açmak istedi"), ("The page says:", "Sayfa diyor ki:"),
    ("No site's scripts run. Ctrl+J runs those of the site that is shown.", "Hiçbir sitenin betikleri çalışmıyor. Ctrl+J gösterilen sitenin betiklerini çalıştırır."),
    ("The scripts of these sites run:", "Bu sitelerin betikleri çalışıyor:"), ("run no more", "artık çalıştırma"),
    ("the form would be readable on the way", "form yolda okunabilir olurdu"), ("others can read this page on the way", "bu sayfa yolda başkalarınca okunabilir"),
    ("Answer the question above first", "Önce yukarıdaki soruyu yanıtlayın"), ("you did not allow the network", "ağa izin vermediniz"),
    ("The page did not come", "Sayfa gelmedi"), ("Bookmarks", "Yer imleri"),
    ("Write an address above, or press Ctrl+L.", "Yukarıya bir adres yazın ya da Ctrl+L'ye basın."),
    ("No bookmarks yet. Ctrl+D keeps the page that is shown.", "Henüz yer imi yok. Ctrl+D gösterilen sayfayı ekler."),
    ("What you visit is kept nowhere.", "Gezdikleriniz hiçbir yere yazılmaz."),
    ("Cookies", "Çerezler"), ("No site has kept cookies.", "Hiçbir site çerez bırakmadı."),
    ("These sites have kept cookies, which only they get back, until this window is closed:", "Bu siteler çerez bıraktı; çerezler yalnızca onlara gider ve bu pencere kapanınca silinir:"),
    ("Forget them now", "Şimdi sil"), ("cookies forgotten", "çerezler silindi"), ("New tab", "Yeni sekme"), ("Close tab", "Sekmeyi kapat"), ("Tab", "Sekme"),
    ("opened in a tab behind", "arkada bir sekmede açıldı"), ("there are too many tabs", "çok fazla sekme var"), ("no tab was closed", "kapatılmış sekme yok"),
    ("the server did not prove its name", "sunucu adını kanıtlayamadı"), ("the answer is not HTTP", "yanıt HTTP değil"),
    ("the answer was cut off", "yanıt yarıda kesildi"), ("the address is not one", "adres geçersiz"),
    ("moved to where this will not follow", "izlenmeyecek bir yere taşınmış"), ("moved too often", "çok kez taşınmış"),
    ("it is larger than it may be", "olabileceğinden büyük"), ("no such file", "böyle bir dosya yok"), ("a folder", "bir klasör"),
    ("cannot be read", "okunamıyor"), ("no such host", "böyle bir sunucu yok"), ("no network device", "ağ aygıtı yok"),
    ("offline", "çevrimdışı"), ("host unreachable", "sunucuya ulaşılamıyor"), ("connection refused or reset", "bağlantı reddedildi ya da koptu"),
    ("no answer in time", "zamanında yanıt gelmedi"), ("not allowed", "izin yok"), ("failed", "başarısız"),
    ("copied", "kopyalandı"), ("this is too much to copy", "bu, kopyalamak için çok fazla"), ("passwords are not copied", "parolalar kopyalanmaz"),
    ("this does not fit here", "bu buraya sığmıyor"),
    ("too many connections, or the port is taken", "çok fazla bağlantı var"),
];

/// Where a page is from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum From {
    /// The browser's own.
    Here,
    Web(Address),
    File(String),
}

impl From {
    /// A whole address, as it is typed or kept.
    fn parse(text: &str) -> Option<Self> {
        if text.is_empty() || text == START {
            return Some(Self::Here);
        }
        if let Some(path) = text.strip_prefix("file:") {
            return Some(Self::File(path.trim_start_matches('/').into())).filter(|from| *from != Self::File(String::new()));
        }
        Address::parse(&clean(text)).map(Self::Web)
    }

    fn text(&self) -> String {
        match self {
            Self::Here => START.into(),
            Self::Web(address) => format!("{address}"),
            Self::File(path) => format!("file:{path}"),
        }
    }

    /// Where a page from here leads with `to`. Pages of others never lead to
    /// files, nor to anything but the web.
    fn join(&self, to: &str) -> Option<Self> {
        let scheme = to.split(['/', '?', '#']).next().and_then(|start| start.split_once(':')).map(|(scheme, _)| scheme);
        let web = |scheme: &str| scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
        match (self, scheme) {
            (_, Some(scheme)) if web(scheme) => Address::parse(&clean(to)).map(Self::Web),
            (Self::Web(address), None) => address.join(&clean(to)).map(Self::Web),
            (Self::Here | Self::File(_), Some("file" | "start")) => Self::parse(to),
            (Self::File(path), None) => {
                let to = String::from_utf8(data::percent(to.split('?').next()?)).ok()?;
                let mut parts: Vec<&str> = if to.starts_with('/') { Vec::new() } else { path.split('/').collect() };
                parts.pop();
                for part in to.split('/').filter(|part| !part.is_empty() && *part != ".") {
                    if part == ".." { parts.pop(); } else { parts.push(part) }
                }
                Some(Self::File(if to.is_empty() { path.clone() } else { parts.join("/") }))
            }
            _ => None,
        }
    }

    /// Whether what a page needs may come from there: nothing that can be
    /// read on the way for one that cannot.
    fn may_use(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Web(own), Self::Web(other)) => other.secure || !own.secure,
            (Self::File(_), _) => true,
            _ => false,
        }
    }
}

/// A picture's bytes and its size, or none if it cannot be shown.
type Brought = Option<(Vec<u8>, (i32, i32))>;

struct Pictures {
    /// The address of each `img`.
    of: BTreeMap<Id, String>,
    all: BTreeMap<String, Brought>,
    bytes: usize,
    wanted: VecDeque<String>,
}

struct Page {
    from: From,
    /// What its own addresses are told from.
    base: From,
    document: Document,
    /// The sheets in order, and those that were brought.
    sheets: Vec<Sheet>,
    named: BTreeMap<String, Option<String>>,
    /// All of them, read for a window like this.
    css: Option<(Media, Css)>,
    styles: Vec<Style>,
    layout: Layout,
    pictures: Pictures,
    filled: Filled,
    turned: Turned,
    /// The links and fields, in the order they are seen, and where.
    stops: Vec<(Id, i32, i32)>,
    /// Whether its scripts are to run, what its site says of that, and they.
    live: bool,
    rules: Policy,
    scripts: Option<Box<Scripts>>,
    /// They changed it since it was laid out.
    dirty: bool,
    title: String,
    asks: live::Asks,
    wishes: VecDeque<Wish>,
}

#[derive(PartialEq)]
enum Sheet {
    Own(String),
    Named(String),
}

impl Around for Page {
    fn picture(&self, id: Id) -> Option<(i32, i32)> {
        self.pictures.all.get(self.pictures.of.get(&id)?)?.as_ref().map(|(_, size)| *size)
    }
    fn turned(&self, id: Id) -> bool {
        self.turned.contains(&id)
    }
}

/// What the keyboard is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum On {
    Back,
    Forward,
    Reload,
    Address,
    Scripts,
    Star,
    Home,
    Find,
    /// The page: a link or field of it, or it alone.
    Page(Option<Id>),
}
const BAR: [On; 7] = [On::Back, On::Forward, On::Reload, On::Address, On::Scripts, On::Star, On::Home];

/// A tab that is not shown.
#[derive(Default)]
struct Behind {
    title: String,
    /// None once it was given back, or if it never came.
    page: Option<Page>,
    /// Asked for once it is looked at.
    wanted: Option<(String, Asked)>,
    address: String,
    history: Option<TabNavigation>,
    left_at: VecDeque<(String, i32)>,
    scroll: (i32, i32),
    kept: Store,
}

/// Only closing the window ends it.
struct Closed;

struct Browser {
    net: Net,
    size: (i32, i32),
    percent: u16,
    look: Look,
    zoom: i32,
    keys: u8,
    /// The shown tab's own are below.
    tabs: Tabs<Behind>,
    /// The addresses of closed tabs, the last at the end.
    closed: Vec<String>,
    page: Page,
    tab: TabNavigation,
    /// What is shown or was asked for, if that did not come.
    address: String,
    bookmarks: Vec<(String, String)>,
    /// How far down pages were left.
    left_at: VecDeque<(String, i32)>,
    scroll: (i32, i32),
    on: On,
    field: Field,
    find: Option<Field>,
    found: Option<usize>,
    /// The words of the page that are chosen, and whether the button still is.
    chosen: Option<Chosen>,
    drags: bool,
    /// A link the button went down on, and the last press: when and where.
    pressed: Option<Id>,
    click: (u64, i32, i32),
    /// What the pointer is over.
    over: Option<Id>,
    said: String,
    strip: Option<Strip>,
    shrunk: Shrunk,
    /// The bar at the side is held.
    held: bool,
    clock: Clock,
    allowed_sites: Allowed,
    /// What scripts keep for their sites, and in this tab.
    kept: Store,
    tab_kept: Store,
    /// How often the page led on since the person did something.
    led: u32,
    /// Timers wait until then.
    rests_until: f64,
    /// Of a page with scripts: the part the button went down on, the field that
    /// was written in, where the pointer went, what it is over, and whether what
    /// is seen has moved.
    down_on: Option<Id>,
    wrote: Option<Id>,
    moves: Option<(i32, i32)>,
    hovers: Option<Id>,
    scrolled: bool,
    stale: bool,
    stale_page: bool,
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// As many letters as fit in `wide`.
fn cut(text: &str, wide: i32) -> &str {
    &text[..text.char_indices().nth((wide / LETTER).max(0) as usize).map_or(text.len(), |(at, _)| at)]
}

fn width(text: &str) -> i32 {
    text.chars().count() as i32 * LETTER
}

/// `text`, no longer than `most` bytes.
fn short(text: &str, most: usize) -> &str {
    &text[..(0..=most.min(text.len())).rfind(|&at| text.is_char_boundary(at)).unwrap_or(0)]
}

fn frame(list: &mut Gfx, (x, y, w, h): (i32, i32, i32, i32), colour: u32) {
    for (x, y, w, h) in [(x, y, w, 1), (x, y + h - 1, w, 1), (x, y, 1, h), (x + w - 1, y, 1, h)] {
        list.rect(x as i16, y as i16, w.max(0) as u16, h.max(0) as u16, colour);
    }
}

fn bookmarks() -> Vec<(String, String)> {
    let bytes = load::file("data/browse/bookmarks", 1 << 20).unwrap_or_default();
    let text = String::from_utf8(bytes).unwrap_or_default();
    text.lines().filter_map(|line| line.split_once('\t')).filter(|(address, _)| From::parse(address).is_some())
        .map(|(address, title)| (address.into(), title.into())).take(MOST_BOOKMARKS).collect()
}

impl Page {
    fn empty() -> Self {
        Self {
            from: From::Here, base: From::Here, document: Document::parse(""), sheets: Vec::new(), named: BTreeMap::new(), css: None, styles: Vec::new(), layout: Layout::default(),
            pictures: Pictures { of: BTreeMap::new(), all: BTreeMap::new(), bytes: 0, wanted: VecDeque::new() },
            filled: Filled::default(), turned: Turned::new(), stops: Vec::new(), live: false, rules: Policy::default(), scripts: None, dirty: false, title: String::new(),
            asks: VecDeque::new(), wishes: VecDeque::new(),
        }
    }

    fn new(from: From, html: &str) -> Self {
        Self::with(from, html, false)
    }

    /// A page whose scripts are to run, or not.
    fn with(from: From, html: &str, live: bool) -> Self {
        let document = if live { Document::parse_live(html) } else { Document::parse(html) };
        let base = document.first("base").and_then(|base| from.join(document.attribute(base, "href")?)).unwrap_or_else(|| from.clone());
        let mut page = Self { from, base, document, live, ..Self::empty() };
        page.title = page.document.title();
        page.gather_pictures();
        page
    }

    /// See which pictures it has now.
    fn gather_pictures(&mut self) {
        self.pictures.of.clear();
        for (id, element) in self.document.elements().filter(|(_, element)| element.name == "img") {
            let Some(source) = element.attribute("src").filter(|source| !source.is_empty()) else { continue };
            let name = if source.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("data:")) {
                String::from(source)
            } else {
                match self.base.join(source).filter(|to| self.from.may_use(to)) {
                    Some(to) => to.text(),
                    None => continue,
                }
            };
            self.pictures.of.insert(id, name.clone());
            if !self.pictures.all.contains_key(&name) && !self.pictures.wanted.contains(&name) {
                self.pictures.wanted.push_back(name);
            }
        }
    }

    /// See which sheets it has now, for such a window; how many cannot come.
    fn gather_sheets(&mut self, media: Media) -> usize {
        let (wants, mut lost, mut sheets) = (Css::new(media), 0, Vec::new());
        for (id, element) in self.document.elements() {
            if element.attribute("media").is_some_and(|media| !wants.wants(media)) {
                continue;
            }
            match &*element.name {
                "style" => sheets.push(Sheet::Own(self.document.text(id))),
                "link" if element.attribute("disabled").is_none() && element.attribute("rel").is_some_and(|rel| rel.split_ascii_whitespace().any(|word| word.eq_ignore_ascii_case("stylesheet"))
                    && !rel.to_ascii_lowercase().contains("alternate")) =>
                {
                    match element.attribute("href").and_then(|to| self.base.join(to)).filter(|to| self.from.may_use(to)) {
                        Some(to) => sheets.push(Sheet::Named(to.text())),
                        None => lost += 1,
                    }
                }
                _ => {}
            }
        }
        if sheets != self.sheets {
            (self.sheets, self.css) = (sheets, None);
        }
        lost
    }

    /// How all looks, in a window `width` wide.
    fn dress(&mut self, media: Media, base: &Base) {
        if self.css.as_ref().is_none_or(|(old, _)| *old != media) {
            let mut css = Css::new(media);
            for sheet in &self.sheets {
                match sheet {
                    Sheet::Own(text) => css.add(text),
                    Sheet::Named(name) => if let Some(Some(text)) = self.named.get(name) { css.add(text) },
                }
            }
            self.css = Some((media, css));
        }
        if let Some((_, css)) = &self.css {
            self.styles = styles(&self.document, css, base);
        }
    }

    fn lay(&mut self, width: i32, scale: i32) {
        self.layout = layout::layout(&self.document, &self.styles, &mut Measure { scale }, self, width);
        let mut stops: Vec<(Id, i32, i32)> = Vec::new();
        let mut seen = Turned::new();
        for piece in &self.layout.pieces {
            let stop = match piece.show {
                Show::Control(_) if self.document.attribute(piece.node, "disabled").is_none() => Some(piece.node),
                Show::Control(_) | Show::Fill(_) => None,
                _ => piece.link,
            };
            if let Some(id) = stop && seen.insert(id) {
                stops.push((id, piece.y, piece.h));
            }
        }
        self.stops = stops;
        if let Some(scripts) = &mut self.scripts {
            scripts.laid();
        }
    }

    /// About how many bytes it takes.
    fn weight(&self) -> usize {
        self.document.len() * 400 + self.layout.pieces.len() * 100 + self.named.values().flatten().map(String::len).sum::<usize>() * 3 + self.pictures.bytes
            + self.scripts.as_ref().map_or(0, |scripts| scripts.weight())
    }

    /// Whether a person writes in a part of the page.
    fn writes(&self, id: Id) -> bool {
        self.control(id).is_some_and(|kind| matches!(kind, Kind::Line { .. } | Kind::Words))
    }

    fn control(&self, id: Id) -> Option<Kind> {
        matches!(self.document.name(id), "input" | "button" | "select" | "textarea").then(|| Kind::of(&self.document, id))
    }

    fn picture_of(&self, id: Id) -> Option<(&str, &[u8])> {
        let name = self.pictures.of.get(&id)?;
        self.pictures.all.get(name)?.as_ref().map(|(bytes, _)| (&**name, &**bytes))
    }
}

/// What came for an address.
enum Came {
    Page(Page),
    /// It is no page, and was kept as this file.
    Saved(String, u64),
}

impl Browser {
    fn own<'w>(&self, word: &'w str) -> &'w str {
        self.look.own(word, TURKISH)
    }

    fn say(&mut self, words: &str) {
        self.said = self.own(words).into();
        self.stale = true;
    }

    // Sizes.

    /// Pixels to a hundred of the page's own.
    fn scale(&self) -> i32 {
        (i32::from(self.percent) * self.zoom / 100).max(10)
    }

    /// What is seen of a page, in its own pixels.
    fn room(&self) -> (i32, i32) {
        ((self.size.0 - SIDE).max(1) * 100 / self.zoom, (self.size.1 - TOP - BOTTOM).max(1) * 100 / self.zoom)
    }

    fn base(&self) -> Base {
        let size = (16 * self.look.text / 100).clamp(8, 64);
        let own = self.page.from == From::Here;
        match self.look.theme {
            Theme::Strong => Base { ground: 0xff00_0000, text: 0xffff_ffff, link: 0xffff_ff00, size, colours: false },
            Theme::Dark if own => Base { size, ..Base::DARK },
            _ => Base { size, ..Base::LIGHT },
        }
    }

    fn media(&self) -> Media {
        let (width, height) = self.room();
        Media { width, height, dark: self.look.theme == Theme::Dark }
    }

    fn dress(&mut self) {
        let media = self.media();
        let base = self.base();
        self.page.dress(media, &base);
        self.lay();
    }

    fn lay(&mut self) {
        let (width, scale) = (self.room().0, self.scale());
        self.page.lay(width, scale);
        (self.found, self.chosen, self.drags) = (None, None, false);
        self.scroll_to(self.scroll);
        self.stale_page = true;
        self.stale = true;
    }

    fn scroll_to(&mut self, (x, y): (i32, i32)) {
        let (w, h) = self.room();
        let to = (x.clamp(0, (self.page.layout.width - w).max(0)), y.clamp(0, (self.page.layout.height - h).max(0)));
        self.stale_page |= to != self.scroll;
        self.stale |= to != self.scroll;
        self.scrolled |= to != self.scroll;
        self.scroll = to;
    }

    fn scroll_by(&mut self, x: i32, y: i32) {
        self.scroll_to((self.scroll.0.saturating_add(x), self.scroll.1.saturating_add(y)));
    }

    /// Bring a part of the page into sight.
    fn see(&mut self, y: i32, h: i32) {
        let room = self.room().1;
        if y < self.scroll.1 {
            self.scroll_to((self.scroll.0, y - 16));
        } else if y + h > self.scroll.1 + room {
            self.scroll_to((self.scroll.0, (y + h + 16 - room).min(y)));
        }
    }

    // Bringing pages.

    /// The person allows the network, or not, with the window alive.
    fn allowed(&mut self) -> Result<(), &'static str> {
        if net::status() & net::ALLOWED != 0 {
            return Ok(());
        }
        println!("browse: answer the question, or type net allow {}", wolfos::pid());
        self.say("Answer the question above first");
        loop {
            match ask::now(ask::NETWORK, "") {
                Err(EAGAIN) => {}
                Ok(()) => return Ok(()),
                Err(_) => return Err("you did not allow the network"),
            }
            self.draw().map_err(|_| STOPPED)?;
            match self.net.waits.window.event(10) {
                Ok(Some(event)) if event.kind == EV_CLOSE => {
                    self.net.waits.events.borrow_mut().push_back(event);
                    return Err(STOPPED);
                }
                Ok(Some(event)) if matches!(event.kind, EV_LOOK | EV_SCALE | EV_RESIZE) => drop(self.event(event)),
                Ok(_) => {}
                Err(_) => return Err(STOPPED),
            }
        }
    }

    /// The page at `to`. What is no page is kept as a file.
    fn bring(&mut self, to: &From, form: Option<&str>, asked: Asked) -> Result<Came, &'static str> {
        let mut rules = Policy::default();
        let (from, kind, bytes, over, status) = match to {
            From::Here => return Ok(Came::Page(Page::new(From::Here, &self.start_page()))),
            From::File(path) => {
                let kind = match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
                    "html" | "htm" | "xhtml" => "text/html",
                    "png" | "jpg" | "jpeg" | "bmp" => "image/*",
                    _ => "text/plain",
                };
                (to.clone(), String::from(kind), load::file(path, MOST_PAGE)?, false, 200)
            }
            From::Web(address) => {
                self.allowed()?;
                let (address, mut answer) = self.net.ask(address, form, For::Page(asked))?;
                let kind = String::from(answer.header("content-type").unwrap_or(""));
                let plain = kind.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                let attached = answer.header("content-disposition").is_some_and(|told| told.trim_start().get(..10).is_some_and(|start| start.eq_ignore_ascii_case("attachment")));
                let shown = plain.is_empty() || plain.starts_with("text/") || matches!(&*plain, "application/xhtml+xml" | "application/json" | "application/xml" | "application/javascript")
                    || matches!(&*plain, "image/png" | "image/jpeg" | "image/bmp");
                if attached || !shown {
                    if answer.status != 200 {
                        return Err("failed");
                    }
                    // One for what the person did, and no more by itself.
                    if self.led > 1 {
                        return Err("the page wanted to save another file");
                    }
                    self.say("getting it");
                    let _ = self.draw();
                    let (name, size) = self.net.save(&mut answer, &address)?;
                    answer.close();
                    return Ok(Came::Saved(name, size));
                }
                let status = answer.status;
                answer.headers("content-security-policy").for_each(|told| rules.add(told));
                let (bytes, over) = self.net.body(&mut answer, MOST_PAGE)?;
                answer.close();
                (From::Web(address), kind, bytes, over, status)
            }
        };
        let plain = kind.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let page = if plain.starts_with("image/") || (plain.is_empty() && Picture::parse(&bytes).is_ok()) {
            let mut page = Page::new(from.clone(), &format!("<body style='margin:0;text-align:center'><img src=\"{}\">", escaped(&from.text())));
            page.pictures.wanted.clear();
            let name = page.pictures.of.values().next().cloned().unwrap_or_default();
            page.pictures.all.insert(name, brought(bytes));
            page
        } else {
            let words = text::decode(&bytes, Some(&kind));
            drop(bytes);
            let html = matches!(&*plain, "text/html" | "application/xhtml+xml") || (plain.is_empty() && words.trim_start().starts_with('<'));
            if html {
                let live = self.runs_scripts(&from);
                Page { rules, ..Page::with(from, &words, live) }
            } else { Page::new(from, &format!("<body><pre style='white-space:pre-wrap'>{}", escaped(&words))) }
        };
        if over || page.document.cut {
            self.say("the page is longer than what is shown");
        }
        println!("browse: answer {}, {} parts", status, page.document.len());
        Ok(Came::Page(page))
    }

    /// The page's sheets, its own and those it names.
    fn sheets(&mut self, page: &mut Page) {
        let mut lost = page.gather_sheets(self.media());
        let missing: Vec<String> = page.sheets.iter().filter_map(|sheet| if let Sheet::Named(name) = sheet { Some(name) } else { None }).filter(|name| !page.named.contains_key(*name)).cloned().collect();
        for name in missing {
            if page.named.contains_key(&name) {
                continue;
            }
            let came = match From::parse(&name) {
                Some(from) if page.named.len() < MOST_SHEETS => self.part(&page.from, &from, MOST_SHEET),
                _ => Err("failed"),
            };
            lost += usize::from(came.is_err());
            let stopped = came == Err(STOPPED);
            page.named.insert(name, came.ok().map(|bytes| text::decode(&bytes, Some("text/css; charset=utf-8"))));
            page.css = None;
            if stopped {
                break;
            }
        }
        if lost > 0 {
            println!("browse: {} sheets did not come", lost);
        }
    }

    /// Something the page at `of` needs.
    fn part(&mut self, of: &From, from: &From, most: usize) -> Result<Vec<u8>, &'static str> {
        match from {
            From::Here => Err("failed"),
            From::File(path) => load::file(path, most),
            From::Web(address) => {
                self.allowed()?;
                let what = if let From::Web(page) = of { For::Part(page) } else { For::Page(Asked::Link) };
                let (_, mut answer) = self.net.ask(address, None, what)?;
                if answer.status != 200 {
                    return Err("failed");
                }
                let (bytes, over) = self.net.body(&mut answer, most)?;
                answer.close();
                if over { Err("it is larger than it may be") } else { Ok(bytes) }
            }
        }
    }

    /// Bring the next picture the page wants.
    fn picture(&mut self) {
        let Some(name) = self.page.pictures.wanted.pop_front() else { return };
        self.say("getting pictures");
        let _ = self.draw();
        self.net.waits.begin();
        let room = MOST_PICTURES.saturating_sub(self.page.pictures.bytes).min(MOST_PICTURE);
        let bytes = match data::read(&name) {
            Some((_, bytes)) => Ok(bytes),
            None => From::parse(&name).ok_or("the address is not one").and_then(|from| { let of = self.page.from.clone(); self.part(&of, &from, room) }),
        };
        self.net.waits.end();
        if bytes == Err(STOPPED) {
            self.page.pictures.wanted.clear();
            self.say(STOPPED);
        }
        let got = bytes.ok().and_then(brought);
        self.page.pictures.bytes += got.as_ref().map_or(0, |(bytes, _)| bytes.len());
        self.page.pictures.all.insert(name, got);
        if self.page.pictures.wanted.is_empty() {
            let came = self.page.pictures.all.values().flatten().count();
            println!("browse: {} pictures, {} not shown", came, self.page.pictures.all.len() - came);
            self.lay();
            if self.said == self.own("getting pictures") {
                self.say("ready");
            }
        }
    }

    // Going.

    /// Go to an address as it was typed or kept.
    fn go(&mut self, to: &str) {
        self.visit(to, None, None, Asked::Own);
    }

    fn visit(&mut self, to: &str, form: Option<&str>, step: Option<bool>, asked: Asked) {
        let ticket = match step {
            None => self.tab.begin(to),
            Some(false) => self.tab.back(),
            Some(true) => self.tab.forward(),
        };
        let Ok(ticket) = ticket else { return self.say("this address leads nowhere here") };
        let target = String::from(self.tab.target(ticket).unwrap_or(to));
        let done = step.is_some_and(|on| self.travel(on)) || self.open(&target, form, false, asked);
        let _ = self.tab.finish(ticket, done);
    }

    fn remember(&mut self) {
        let here = self.page.from.text();
        self.left_at.retain(|(page, _)| *page != here);
        self.left_at.push_back((here, self.scroll.1));
        if self.left_at.len() > navigation::MAX_HISTORY {
            self.left_at.pop_front();
        }
    }

    /// Show what is at `target`; whether it came.
    fn open(&mut self, target: &str, form: Option<&str>, again: bool, asked: Asked) -> bool {
        let (whole, name) = target.split_once('#').map_or((target, ""), |(whole, name)| (whole, name));
        let Some(to) = From::parse(whole) else {
            self.say("this address leads nowhere here");
            return false;
        };
        // A place in the page that is shown.
        if to == self.page.from && to != From::Here && form.is_none() && !again && self.address == to.text() {
            let there = self.to_name(name) || name.is_empty();
            let address = String::from(target);
            return self.with(|scripts, shown| scripts.renamed(shown, &address)).is_some() || there;
        }
        self.remember();
        (self.address, self.field) = (to.text(), Field::new(&to.text()));
        self.on = On::Page(None);
        self.over = None;
        self.say("looking");
        self.net.waits.begin();
        let _ = self.draw();
        let came = self.bring(&to, form, asked);
        let done = match came {
            Ok(Came::Page(mut page)) => {
                self.sheets(&mut page);
                if self.said == self.own("looking") {
                    self.say("ready");
                }
                self.show(page);
                let at = self.left_at.iter().find(|(page, _)| *page == self.page.from.text()).map(|(_, y)| *y);
                if !name.is_empty() {
                    self.to_name(name);
                } else if let Some(y) = at {
                    self.scroll_to((0, y));
                }
                self.start_scripts(name);
                if !self.page.live && self.page.from != From::Here && self.said == self.own("ready") && self.page.document.first("script").is_some() {
                    self.say("the page has scripts, Ctrl+J runs them");
                }
                true
            }
            Ok(Came::Saved(name, size)) => {
                println!("browse: saved {} {} bytes", name, size);
                self.said = format!("{} data/browse/{}/{name}", self.own("saved as"), load::SAVED);
                let here = self.page.from.text();
                (self.address, self.field) = (here.clone(), Field::new(&here));
                self.stale = true;
                false
            }
            Err(why) => {
                println!("browse: {}", why);
                if why != STOPPED || self.page.from == From::Here {
                    let html = format!("<title>{0}</title><h1>{0}</h1><p>{1}<p><code>{2}</code>", self.own("The page did not come"), escaped(self.own(why)), escaped(&self.address));
                    self.show(Page::new(From::Here, &html));
                }
                self.say(why);
                false
            }
        };
        self.net.waits.end();
        done
    }

    fn show(&mut self, page: Page) {
        // What was shown goes first: two may be too much.
        self.page = page;
        self.forget_places();
        self.shrunk.clear();
        self.scroll = (0, 0);
        if self.page.from != From::Here {
            (self.address, self.field) = (self.page.from.text(), Field::new(&self.page.from.text()));
        }
        self.name();
        self.dress();
        println!("browse: shown, {} by {}", self.page.layout.width, self.page.layout.height);
    }

    /// What was pointed at was of another page.
    fn forget_places(&mut self) {
        (self.chosen, self.drags, self.pressed) = (None, false, None);
        (self.down_on, self.wrote, self.moves, self.hovers, self.scrolled) = (None, None, None, None, false);
    }

    /// Call the window as the page.
    fn name(&self) {
        let title = self.page.document.title();
        let title = if title.is_empty() { String::from("WolfBrowser") } else { format!("{} - WolfBrowser", short(&title, 18)) };
        let _ = self.net.waits.window.title(&title);
    }

    /// Go to the part of the page called `name`.
    fn to_name(&mut self, name: &str) -> bool {
        let plain = String::from_utf8(data::percent(name)).unwrap_or_default();
        let Some(y) = self.page.layout.place(&self.page.document, &plain) else { return false };
        self.scroll_to((0, y));
        true
    }

    fn start_page(&self) -> String {
        let mut html = format!("<title>{}</title><style>body{{max-width:640px;margin:16px auto}}li{{margin:6px 0}}</style><h1>WolfBrowser</h1><p>{}<h2>{}</h2>",
            self.own("Start page"), self.own("Write an address above, or press Ctrl+L."), self.own("Bookmarks"));
        if self.bookmarks.is_empty() {
            html += &format!("<p>{}", self.own("No bookmarks yet. Ctrl+D keeps the page that is shown."));
        } else {
            html += "<ul>";
            for (address, title) in &self.bookmarks {
                html += &format!("<li><a href=\"{}\">{}</a>", escaped(address), escaped(if title.is_empty() { address } else { title }));
            }
            html += "</ul>";
        }
        html += &format!("<h2>{}</h2>", self.own("Cookies"));
        let jar = self.net.jar.borrow();
        let sites = jar.sites();
        if sites.is_empty() {
            html += &format!("<p>{}", self.own("No site has kept cookies."));
        } else {
            html += &format!("<p>{} <b>{}</b><p><a href=\"{FORGET}\">{}</a>", self.own("These sites have kept cookies, which only they get back, until this window is closed:"),
                escaped(&sites.join(", ")), self.own("Forget them now"));
        }
        html += &format!("<h2>{}</h2>", self.own("Scripts"));
        if self.allowed_sites.sites().next().is_none() {
            html += &format!("<p>{}", self.own("No site's scripts run. Ctrl+J runs those of the site that is shown."));
        } else {
            html += &format!("<p>{}<ul>", self.own("The scripts of these sites run:"));
            for site in self.allowed_sites.sites() {
                html += &format!("<li>{0} <a href=\"{NO_SCRIPTS}{0}\">{1}</a>", escaped(site), self.own("run no more"));
            }
            html += "</ul>";
        }
        html += &format!("<hr><p>{}", self.own("What you visit is kept nowhere."));
        html
    }

    fn is_kept(&self) -> bool {
        self.bookmarks.iter().any(|(address, _)| *address == self.address)
    }

    fn star(&mut self) {
        if self.page.from == From::Here {
            return;
        }
        let kept = self.is_kept();
        if kept {
            let address = self.address.clone();
            self.bookmarks.retain(|(other, _)| *other != address);
        } else {
            let title: String = self.page.document.title().chars().filter(|c| !c.is_control()).take(80).collect();
            self.bookmarks.insert(0, (self.address.clone(), title));
            self.bookmarks.truncate(MOST_BOOKMARKS);
        }
        let mut text = String::new();
        for (address, title) in &self.bookmarks {
            text += &format!("{address}\t{title}\n");
        }
        let saved = NewFile::create(BOOKMARKS).and_then(|mut file| file.write(text.as_bytes()).and_then(|()| file.save()));
        self.say(match (saved, kept) {
            (Err(_), _) => "could not be saved",
            (Ok(()), true) => "bookmark removed",
            (Ok(()), false) => "bookmark kept",
        });
    }

    // What the person does.

    /// Whether the page shown leads to one of its own site.
    fn leads(&self, to: &From, form: bool) -> Asked {
        match (&self.page.from, to) {
            (From::Web(from), From::Web(to)) if !same_site(from, to) => if form { Asked::Form } else { Asked::Link },
            _ => Asked::Own,
        }
    }

    /// Use a link or a field; a link `behind` in another tab. Scripts of the page
    /// are told first and may keep it from happening.
    fn press(&mut self, id: Id, behind: bool) {
        if !self.click(id, (0, 0)) {
            self.press_plain(id, behind);
        }
    }

    fn press_plain(&mut self, id: Id, behind: bool) {
        match (self.page.control(id), self.page.document.name(id)) {
            (Some(Kind::Button(Press::Send)), _) if !self.page.is_live() => self.send(id),
            (Some(Kind::Button(Press::Reset)), _) => {
                self.page.filled.reset(&self.page.document, form::form_of(&self.page.document, id));
                self.stale_page = true;
            }
            (Some(Kind::Check | Kind::Choice), _) => {
                self.page.filled.turn(&self.page.document, id);
                self.stale_page = true;
            }
            (Some(Kind::List), _) => {
                self.page.filled.step(&self.page.document, id, 1);
                self.stale_page = true;
                self.happens(id, &["input", "change"]);
            }
            (Some(_), _) => {}
            (None, "summary") => {
                if let Some(details) = self.page.document.parent(id) {
                    if self.page.is_live() {
                        // Scripts see it on the element.
                        if self.page.document.attribute(details, "open").is_some() {
                            self.page.document.remove_attribute(details, "open");
                        } else {
                            self.page.document.set_attribute(details, "open", "");
                        }
                        self.page.dirty = true;
                        return self.happens(details, &["toggle"]);
                    }
                    if !self.page.turned.remove(&details) {
                        self.page.turned.insert(details);
                    }
                    self.lay();
                }
            }
            (None, _) => {
                let href = String::from(self.page.document.attribute(id, "href").unwrap_or(""));
                let beside = self.page.document.attribute(id, "target").is_some_and(|target| target.eq_ignore_ascii_case("_blank"));
                let words = self.page.document.words(id);
                self.follow(&href, &words, behind, beside);
            }
        }
        self.stale = true;
    }

    /// Go where a link leads, or have another tab go there, called `words` until
    /// it was looked at.
    fn follow(&mut self, to: &str, words: &str, behind: bool, beside: bool) {
        if self.page.from == From::Here && to == FORGET {
            return self.forget();
        }
        if self.page.from == From::Here && let Some(site) = to.strip_prefix(NO_SCRIPTS) {
            if self.allowed_sites.has(site) && !self.allowed_sites.turn(site) {
                self.say("could not be saved");
            }
            self.open(START, None, true, Asked::Own);
            return;
        }
        let (whole, name) = to.split_once('#').map_or((to, None), |(whole, name)| (whole, Some(name)));
        let next = if whole.trim().is_empty() && to.contains('#') { Some(self.page.from.clone()) } else { self.page.base.join(whole) };
        match next {
            Some(next) => {
                let asked = self.leads(&next, false);
                let mut target = next.text();
                if let Some(name) = name {
                    target += "#";
                    target += &clean(name);
                }
                if !behind && !beside {
                    // The browser's own page has names too.
                    return self.visit(&target, None, None, asked);
                }
                let title = if words.trim().is_empty() { &target } else { words.trim() };
                match self.tabs.add(Behind { title: title.into(), address: target.clone(), wanted: Some((target, asked)), ..Behind::default() }) {
                    None => self.say("there are too many tabs"),
                    Some(n) if beside && !behind => self.turn_to(n),
                    Some(_) => self.say("opened in a tab behind"),
                }
            }
            None => self.say(if to.trim_start().get(..11).is_some_and(|start| start.eq_ignore_ascii_case("javascript:")) { "scripts are not run" } else { "this address leads nowhere here" }),
        }
    }

    fn forget(&mut self) {
        self.net.jar.borrow_mut().forget();
        self.forget_kept();
        if self.page.from == From::Here && self.address == START {
            self.open(START, None, true, Asked::Own);
        }
        println!("browse: cookies forgotten");
        self.say("cookies forgotten");
    }

    // Tabs.

    fn title(&self) -> String {
        let title = self.page.document.title();
        if !title.is_empty() { title } else if self.address == START { self.own("Start page").into() } else { self.address.clone() }
    }

    /// Put what is shown away as the tab it is.
    fn put_away(&mut self) {
        let title = self.title();
        self.page.layout = Layout::default();
        self.page.styles = Vec::new();
        self.page.stops = Vec::new();
        let came = !self.address.is_empty();
        let page = core::mem::replace(&mut self.page, Page::empty());
        *self.tabs.now() = Behind {
            title,
            page: came.then_some(page),
            wanted: None,
            address: core::mem::take(&mut self.address),
            history: TabNavigation::new().ok().map(|new| core::mem::replace(&mut self.tab, new)),
            left_at: core::mem::take(&mut self.left_at),
            scroll: core::mem::take(&mut self.scroll),
            kept: core::mem::take(&mut self.tab_kept),
        };
    }

    /// Show the tab that is now the shown one.
    fn take_out(&mut self) {
        let tab = core::mem::take(self.tabs.now());
        if let Some(history) = tab.history {
            self.tab = history;
        }
        self.left_at = tab.left_at;
        self.tab_kept = tab.kept;
        (self.address, self.field) = (tab.address.clone(), Field::new(&tab.address));
        self.on = On::Page(None);
        (self.over, self.found, self.held) = (None, None, false);
        self.forget_places();
        self.shrunk.clear();
        self.stale = true;
        match (tab.page, tab.wanted) {
            (Some(page), _) => {
                self.page = page;
                self.dress();
                self.scroll_to(tab.scroll);
                self.name();
                self.say("ready");
            }
            (None, Some((target, asked))) => self.visit(&target, None, None, asked),
            // It was given back: once more, where it was left.
            (None, None) => {
                self.left_at.retain(|(page, _)| *page != tab.address);
                self.left_at.push_back((tab.address.clone(), tab.scroll.1));
                let target = tab.address;
                self.open(&target, None, true, Asked::Own);
            }
        }
        let shown = self.tabs.at();
        println!("browse: tab {} of {}", shown + 1, self.tabs.len());
        // All together may be too much.
        let given = |tab: &Behind| tab.page.as_ref().map_or(0, Page::weight);
        self.tabs.make_room(MOST_BEHIND, given, |tab| tab.page.as_ref().is_some_and(|page| page.filled.is_written()), |tab| tab.page = None);
    }

    fn turn_to(&mut self, n: usize) {
        if n != self.tabs.at() && n < self.tabs.len() {
            self.put_away();
            self.tabs.show(n);
            self.take_out();
        }
    }

    /// A tab of the person's own, and the address to write.
    fn new_tab(&mut self, address: &str) {
        let tab = Behind { address: address.into(), wanted: Some((address.into(), Asked::Own)), ..Behind::default() };
        match self.tabs.add(tab) {
            Some(n) => {
                self.turn_to(n);
                if address == START {
                    self.focus(On::Address);
                }
            }
            None => self.say("there are too many tabs"),
        }
    }

    /// Close a tab, and the window with the last.
    fn close(&mut self, n: usize) -> Result<(), Closed> {
        let shown = n == self.tabs.at();
        if shown {
            self.put_away();
        }
        let Some(gone) = self.tabs.close(n) else { return Err(Closed) };
        if gone.address != START && !gone.address.is_empty() {
            self.closed.push(gone.address);
            if self.closed.len() > MOST_CLOSED {
                self.closed.remove(0);
            }
        }
        // Its page goes before another comes.
        drop(gone.page);
        if shown {
            self.take_out();
        }
        self.stale = true;
        Ok(())
    }

    /// The width of each tab, and where the button for a new one is.
    fn tab_width(&self) -> i32 {
        ((self.size.0 - NEW - 2) / self.tabs.len() as i32).clamp(1, TAB)
    }

    /// The tab at `x`, and whether it is where that is closed.
    fn tab_at(&self, x: i32) -> Option<(usize, bool)> {
        let wide = self.tab_width();
        let n = usize::try_from(x / wide).ok().filter(|n| x >= 0 && *n < self.tabs.len())?;
        Some((n, wide >= 40 && x % wide >= wide - 16))
    }

    fn send(&mut self, by: Id) {
        self.whole();
        if self.with(|scripts, shown| scripts.submit(shown, by)).is_some() {
            return;
        }
        if let Some(sent) = form::send(&self.page.document, &self.page.filled, by) {
            self.send_to(sent);
        }
    }

    fn send_to(&mut self, sent: form::Sent) {
        let to = if sent.to.is_empty() { Some(self.page.from.clone()) } else { self.page.base.join(&sent.to) };
        let secret = |from: &From| !matches!(from, From::Web(address) if !address.secure);
        match to {
            Some(to) if secret(&self.page.from) && !secret(&to) => self.say("the form would be readable on the way"),
            Some(to) => {
                let asked = self.leads(&to, sent.body.is_some());
                self.visit(&to.text(), sent.body.as_deref(), None, asked);
            }
            None => self.say("this address leads nowhere here"),
        }
    }

    fn focus(&mut self, on: On) {
        if on != self.on && matches!(self.on, On::Page(_)) {
            self.stale_page = true;
        }
        let old = core::mem::replace(&mut self.on, on);
        self.stale = true;
        if old != on && matches!((old, on), (On::Page(_), _) | (_, On::Page(_))) {
            self.whole();
            let now = if let On::Page(id) = on { id } else { None };
            self.with(|scripts, shown| scripts.focus(shown, now));
            // A script may have it elsewhere by now.
            if self.on != on {
                return;
            }
        }
        match on {
            On::Address => self.field = Field::chosen(&self.address),
            On::Page(Some(id)) => {
                self.stale_page = true;
                if self.page.writes(id) {
                    self.field = Field::new(&self.page.filled.words(&self.page.document, id));
                }
                if let Some(&(_, y, h)) = self.page.stops.iter().find(|(stop, ..)| *stop == id) {
                    self.see(y, h);
                }
            }
            _ => {}
        }
    }

    /// The next part with Tab, or the one before.
    fn step(&mut self, back: bool) {
        let bar = BAR.len();
        let all = bar + self.page.stops.len();
        let now = match self.on {
            On::Page(Some(id)) => self.page.stops.iter().position(|(stop, ..)| *stop == id).map(|n| bar + n),
            On::Page(None) | On::Find => None,
            on => BAR.iter().position(|part| *part == on),
        };
        let next = match now {
            Some(now) => (now + if back { all - 1 } else { 1 }) % all,
            // From the page itself, the first of it that is seen.
            None if back => bar - 1,
            None => bar + self.page.stops.iter().position(|(_, y, _)| *y >= self.scroll.1).unwrap_or(0),
        };
        match next.checked_sub(bar).map(|n| self.page.stops.get(n)) {
            None => self.focus(BAR[next]),
            Some(Some(&(id, ..))) => self.focus(On::Page(Some(id))),
            Some(None) => self.focus(BAR[0]),
        }
    }

    fn act(&mut self, on: On) {
        match on {
            On::Back => self.visit("", None, Some(false), Asked::Own),
            On::Forward => self.visit("", None, Some(true), Asked::Own),
            On::Reload => {
                let address = self.address.clone();
                self.open(&address, None, true, Asked::Own);
            }
            On::Scripts => self.turn_scripts(),
            On::Star => self.star(),
            On::Home => self.go(START),
            On::Address => {
                let to = String::from(self.field.text().trim());
                if !to.is_empty() {
                    self.go(&to);
                }
            }
            On::Find => self.find_next(),
            On::Page(Some(id)) => self.press(id, self.keys & 1 != 0),
            On::Page(None) => {}
        }
    }

    fn find_next(&mut self) {
        let Some(find) = &self.find else { return };
        if find.text().is_empty() {
            return;
        }
        let after = self.found.map_or_else(|| self.page.layout.pieces.iter().position(|piece| piece.y >= self.scroll.1).unwrap_or(0), |n| n + 1);
        self.found = layout::find(&self.page.layout, find.text(), after);
        self.stale_page = true;
        match self.found {
            Some(n) => {
                let piece = self.page.layout.pieces[n];
                self.see(piece.y, piece.h);
                self.say("ready");
            }
            None => self.say("not found on this page"),
        }
    }

    fn zoom(&mut self, by: isize) {
        let now = ZOOMS.iter().position(|zoom| *zoom >= self.zoom).unwrap_or(4);
        let next = if by == 0 { 100 } else { ZOOMS[now.saturating_add_signed(by).min(ZOOMS.len() - 1)] };
        if next != self.zoom {
            let down = self.scroll.1;
            self.zoom = next;
            self.shrunk.clear();
            self.dress();
            self.scroll_to((0, down));
            self.said = format!("% {next}");
        }
    }

    /// A key in something that is written in; whether it was for that.
    fn write(&mut self, event: &Event) -> bool {
        let choose = self.keys & 2 != 0;
        let Some(field) = self.written_in() else { return false };
        let edit = match event.code {
            0x2a => Some(Edit::Back),
            0x4c => Some(Edit::Delete),
            0x50 => Some(Edit::Left),
            0x4f => Some(Edit::Right),
            0x4a => Some(Edit::Home),
            0x4d => Some(Edit::End),
            _ => None,
        };
        let done = match edit {
            Some(edit) => {
                field.edit(edit, choose);
                true
            }
            None => core::str::from_utf8(&event.text[..usize::from(event.text_len).min(4)]).is_ok_and(|text| text != "\n" && text != "\r" && field.write(text)),
        };
        if done {
            self.written();
        }
        done
    }

    /// What is written in now.
    fn written_in(&mut self) -> Option<&mut Field> {
        match (self.on, &mut self.find) {
            (On::Address, _) => Some(&mut self.field),
            (On::Page(Some(id)), _) if self.page.writes(id) => Some(&mut self.field),
            (On::Find, Some(find)) => Some(find),
            _ => None,
        }
    }

    // Choosing, copying and pasting.

    fn choose(&mut self, chosen: Option<Chosen>) {
        let seen = |chosen: Option<Chosen>| chosen.filter(|chosen| !chosen.is_empty());
        self.stale_page |= seen(chosen) != seen(self.chosen);
        self.chosen = chosen;
    }

    fn choose_all(&mut self) {
        if let Some(field) = self.written_in() {
            field.all();
            (self.stale, self.stale_page) = (true, true);
        } else {
            self.choose(self.page.layout.everything());
        }
    }

    /// The place of the page's words nearest to one of the window.
    fn spot(&self, x: i32, y: i32) -> Option<Spot> {
        let at = (self.scroll.0 + x * 100 / self.zoom, self.scroll.1 + (y - TOP) * 100 / self.zoom);
        self.page.layout.spot(&mut Measure { scale: self.scale() }, at.0, at.1)
    }

    /// Choose up to the place at `x` and `y`, and show more of the page beyond
    /// its edge.
    fn drag(&mut self, x: i32, y: i32) {
        let row = 24 * 100 / self.zoom;
        self.scroll_by(0, if y < TOP { -row } else if y >= self.size.1 - BOTTOM { row } else { 0 });
        let to = self.spot(x, y.clamp(TOP, self.size.1 - BOTTOM - 1));
        if let (Some(chosen), Some(to)) = (self.chosen, to) {
            self.choose(Some(Chosen { to, ..chosen }));
        }
    }

    /// The button went down on the page's words: a second time soon after chooses
    /// a word, and with Shift what is chosen reaches here.
    fn choose_from(&mut self, link: Option<Id>, x: i32, y: i32) {
        let (now, (then, old_x, old_y)) = (wolfos::ticks(), self.click);
        self.click = (now, x, y);
        let Some(spot) = self.spot(x, y) else { return };
        let twice = link.is_none() && now - then < 50 && (x - old_x).abs() < 4 && (y - old_y).abs() < 4;
        self.pressed = link;
        match self.chosen {
            Some(chosen) if self.keys & 2 != 0 => {
                self.pressed = None;
                self.choose(Some(Chosen { to: spot, ..chosen }));
            }
            _ if twice => self.choose(self.page.layout.word(spot)),
            _ => {
                self.choose(Some(Chosen { from: spot, to: spot }));
                self.drags = true;
            }
        }
    }

    /// The other end of what is chosen goes on with the keys.
    fn reach(&mut self, code: u16) {
        let Some(chosen) = self.chosen else { return };
        let (layout, mut letters) = (&self.page.layout, Measure { scale: self.scale() });
        let place = layout.seen(&mut letters, chosen.to);
        let to = match (code, place) {
            (0x4f | 0x50, _) => layout.beside(chosen.to, code == 0x4f),
            (0x4a, _) => layout.everything().map(|all| all.from),
            (0x4d, _) => layout.everything().map(|all| all.to),
            // The line below, or the one above, is the first that is another.
            (_, Some((x, y, h))) => (1..16).map(|n| if code == 0x51 { y + h + n * h / 2 } else { y - n * h / 2 })
                .find_map(|at| {
                    let spot = layout.spot(&mut letters, x, at)?;
                    let (_, other, _) = layout.seen(&mut letters, spot)?;
                    (if code == 0x51 { other > y } else { other < y }).then_some(spot)
                }),
            _ => None,
        };
        if let Some(to) = to {
            self.choose(Some(Chosen { to, ..chosen }));
            if let Some((_, y, h)) = self.page.layout.seen(&mut letters, to) {
                self.see(y, h);
            }
        }
    }

    /// Put what is chosen on the desktop's clipboard, and take it out of where it
    /// is written.
    fn copy(&mut self, cut: bool) {
        let secret = matches!(self.on, On::Page(Some(id)) if self.page.control(id) == Some(Kind::Line { secret: true }));
        let words = match self.written_in() {
            // What is not seen is not given away either.
            Some(_) if secret => return self.say("passwords are not copied"),
            Some(field) if field.words().is_empty() => return,
            Some(field) => Some(String::from(field.words())),
            None => match self.chosen.filter(|chosen| !cut && !chosen.is_empty()) {
                Some(chosen) => self.page.layout.words(&self.page.document, &self.page.styles, &chosen, MOST_COPIED),
                None => return,
            },
        };
        let copied = words.filter(|words| words.len() <= MOST_COPIED).is_some_and(|words| self.net.waits.window.copy(&words).is_ok());
        if copied && cut && self.written_in().is_some_and(Field::cut) {
            self.written();
        }
        self.say(if copied { "copied" } else { "this is too much to copy" });
    }

    fn paste(&mut self) {
        let mut bytes = Vec::new();
        if self.net.waits.window.paste(|part| bytes.extend_from_slice(part)).is_err() || bytes.is_empty() {
            return;
        }
        let lines = matches!(self.on, On::Page(Some(id)) if self.page.control(id) == Some(Kind::Words));
        let text = String::from_utf8_lossy(&bytes);
        let text = if lines { &*text } else { text.trim_end_matches('\n') };
        let text: String = text.chars().map(|c| if c == '\t' || c == '\n' && !lines { ' ' } else { c }).collect();
        match self.written_in().map(|field| field.write(&text)) {
            Some(true) => self.written(),
            Some(false) => self.say("this does not fit here"),
            None => {}
        }
    }

    fn written(&mut self) {
        self.stale = true;
        if let On::Page(Some(id)) = self.on {
            self.page.filled.write(id, self.field.text().into());
            self.stale_page = true;
            self.wrote = Some(id);
            self.happens(id, &["input"]);
        }
    }

    fn key(&mut self, event: Event) {
        let bit = match event.code { 0xe0 | 0xe4 => 1, 0xe1 | 0xe5 => 2, 0xe2 => 4, 0xe6 => 8, _ => 0 };
        if bit != 0 {
            self.keys = if event.down { self.keys | bit } else { self.keys & !bit };
            return;
        }
        if !event.down {
            self.told_key(&event);
            return;
        }
        let (control, shift, alt) = (self.keys & 1 != 0, self.keys & 2 != 0, self.keys & 4 != 0);
        let row = 40 * 100 / self.zoom.max(1);
        let sheet = (self.room().1 - 24).max(24);
        match event.code {
            0x17 if control && shift => {
                return match self.closed.pop() {
                    Some(address) => self.new_tab(&address),
                    None => self.say("no tab was closed"),
                };
            }
            0x17 if control => return self.new_tab(START),
            0x2b if control => return self.turn_to(self.tabs.beside(shift)),
            0x4b | 0x4e if control => return self.turn_to(self.tabs.beside(event.code == 0x4b)),
            0x4c if control && shift => return self.forget(),
            // The ninth is the last, however many there are.
            0x26 if control => return self.turn_to(self.tabs.len() - 1),
            0x1e..=0x25 if control => return self.turn_to(usize::from(event.code) - 0x1e),
            0x0f if control => return self.focus(On::Address),
            0x3f => return self.focus(On::Address),
            0x15 if control => return self.act(On::Reload),
            0x3e => return self.act(On::Reload),
            0x07 if control => return self.star(),
            0x0d if control => return self.act(On::Scripts),
            0x09 if control => {
                self.find.get_or_insert_default().all();
                return self.focus(On::Find);
            }
            0x3c => return self.find_next(),
            0x2e | 0x57 if control => return self.zoom(1),
            0x2d | 0x56 if control => return self.zoom(-1),
            0x27 | 0x62 if control => return self.zoom(0),
            0x50 if alt => return self.act(On::Back),
            0x4f if alt => return self.act(On::Forward),
            0x2b => return if self.told_key(&event) { self.step(shift) },
            0x29 => {
                self.told_key(&event);
                if self.find.take().is_some() {
                    self.found = None;
                    self.stale_page = true;
                }
                self.field = Field::new(&self.address);
                self.choose(None);
                return self.focus(On::Page(None));
            }
            0x04 if control => return self.choose_all(),
            0x06 | 0x49 if control => return self.copy(false),
            0x1b if control => return self.copy(true),
            0x4c if shift => return self.copy(true),
            0x19 if control => return self.paste(),
            0x49 if shift => return self.paste(),
            _ if control && !matches!(event.code, 0x28 | 0x58) => return,
            _ => {}
        }
        if !self.told_key(&event) {
            return;
        }
        // Enter: a line sends its form, more lines take it.
        if matches!(event.code, 0x28 | 0x58) {
            return match self.on {
                On::Page(Some(id)) if self.page.writes(id) => {
                    if self.page.control(id) == Some(Kind::Words) {
                        self.field.write("\n");
                        self.written();
                    } else {
                        self.send(id);
                    }
                }
                on => self.act(on),
            };
        }
        if self.write(&event) {
            return;
        }
        if let On::Page(Some(id)) = self.on {
            match (self.page.control(id), event.code) {
                (Some(Kind::List), 0x51 | 0x52) => {
                    self.page.filled.step(&self.page.document, id, if event.code == 0x51 { 1 } else { -1 });
                    self.stale_page = true;
                    self.stale = true;
                    return self.happens(id, &["input", "change"]);
                }
                (Some(_), 0x2c) => return self.press(id, false),
                _ => {}
            }
        }
        if shift && matches!(self.on, On::Page(_)) && self.chosen.is_some() && matches!(event.code, 0x4a | 0x4d | 0x4f..=0x52) {
            return self.reach(event.code);
        }
        match (self.on, event.code) {
            (On::Back | On::Forward | On::Reload | On::Scripts | On::Star | On::Home, 0x2c) => self.act(self.on),
            (On::Address | On::Find, _) => {}
            (_, 0x51) => self.scroll_by(0, row),
            (_, 0x52) => self.scroll_by(0, -row),
            (_, 0x4f) => self.scroll_by(row, 0),
            (_, 0x50) => self.scroll_by(-row, 0),
            (_, 0x4e) => self.scroll_by(0, sheet),
            (_, 0x2c) => self.scroll_by(0, if shift { -sheet } else { sheet }),
            (_, 0x4b) => self.scroll_by(0, -sheet),
            (_, 0x4a) => self.scroll_to((0, 0)),
            (_, 0x4d) => self.scroll_to((0, i32::MAX)),
            (_, 0x2a) => self.act(On::Back),
            _ => {}
        }
    }

    /// The place of the page under one of the window.
    fn under(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        ((0..self.size.0 - SIDE).contains(&x) && (TOP..self.size.1 - BOTTOM).contains(&y))
            .then(|| (self.scroll.0 + x * 100 / self.zoom, self.scroll.1 + (y - TOP) * 100 / self.zoom))
    }

    fn stop_at(&self, x: i32, y: i32) -> Option<Id> {
        let (x, y) = self.under(x, y)?;
        let piece = self.page.layout.at(x, y)?;
        let id = if matches!(piece.show, Show::Control(_)) { Some(piece.node) } else { piece.link };
        id.filter(|id| self.page.stops.iter().any(|(stop, ..)| stop == id))
    }

    /// The parts of the bar at the top: left and width.
    fn bar(on: On, width: i32) -> (i32, i32) {
        match on {
            On::Back => (2, BUTTON),
            On::Forward => (28, BUTTON),
            On::Reload => (RELOAD.0.into(), BUTTON),
            On::Scripts => (width - 3 * BUTTON - 6, BUTTON),
            On::Star => (width - 2 * BUTTON - 4, BUTTON),
            On::Home => (width - BUTTON - 2, BUTTON),
            _ => (ADDRESS, (width - ADDRESS - 3 * BUTTON - 12).max(20)),
        }
    }

    fn slide(&mut self, y: i32) {
        let room = (self.size.1 - TOP - BOTTOM).max(1);
        let (seen, all) = (self.room().1, self.page.layout.height.max(1));
        let to = i64::from(y - TOP) * i64::from(all) / i64::from(room) - i64::from(seen / 2);
        self.scroll_to((self.scroll.0, to.clamp(0, i64::from(all)) as i32));
    }

    fn event(&mut self, event: Event) -> Result<(), Closed> {
        let (x, y) = (i32::from(event.x), i32::from(event.y));
        if matches!(event.kind, EV_BUTTON | EV_KEY) {
            self.led = 0;
        }
        match event.kind {
            EV_CLOSE => return Err(Closed),
            EV_LOOK => {
                let look = event.look().unwrap_or(self.look);
                if look != self.look {
                    self.look = look;
                    if self.page.from == From::Here && self.address == START {
                        self.page = Page::new(From::Here, &self.start_page());
                        self.page.gather_sheets(self.media());
                    }
                    self.said = self.own("ready").into();
                    self.dress();
                }
            }
            EV_RESIZE | EV_SCALE => {
                if event.kind == EV_RESIZE {
                    self.size = (x.clamp(1, 1024), y.clamp(1, 768));
                } else {
                    self.percent = event.x.max(1) as u16;
                }
                self.strip = None;
                self.shrunk.clear();
                self.dress();
                self.with(|scripts, shown| scripts.window(shown, "resize"));
            }
            EV_WHEEL => {
                let by = i32::from(event.wheel()) * 60 * 100 / self.zoom;
                if self.keys & 2 != 0 { self.scroll_by(by, 0) } else { self.scroll_by(0, by) }
            }
            EV_POINTER => {
                if self.held {
                    self.slide(y);
                } else if self.drags {
                    self.drag(x, y);
                }
                let over = self.stop_at(x, y);
                if over != self.over {
                    (self.over, self.stale) = (over, true);
                }
                self.moves = Some((x, y));
            }
            EV_BUTTON if event.code == 0 => {
                if !event.down && !(self.down_on.is_some() && self.button(false, x, y)) {
                    self.drags = false;
                    // A link is followed where it was let go, unless its words were chosen.
                    let link = self.pressed.take().filter(|link| self.stop_at(x, y) == Some(*link));
                    if let Some(id) = link.filter(|_| self.chosen.is_none_or(|chosen| chosen.is_empty())) {
                        self.press(id, self.keys & 1 != 0);
                    }
                }
                self.held = event.down && x >= self.size.0 - SIDE && (TOP..self.size.1 - BOTTOM).contains(&y);
                if self.held {
                    self.slide(y);
                } else if event.down && y < TABS {
                    match self.tab_at(x) {
                        Some((n, true)) => return self.close(n),
                        Some((n, false)) => self.turn_to(n),
                        None if x < self.tab_width() * self.tabs.len() as i32 + NEW => self.new_tab(START),
                        None => {}
                    }
                } else if event.down && y < TOP {
                    let on = BAR.into_iter().find(|on| { let (left, wide) = Self::bar(*on, self.size.0); (left..left + wide).contains(&x) });
                    if let Some(on) = on {
                        self.focus(on);
                        if on != On::Address {
                            self.act(on);
                        }
                    }
                } else if event.down && y >= self.size.1 - BOTTOM && self.find.is_some() {
                    self.focus(On::Find);
                } else if event.down && !self.button(true, x, y) {
                    let stop = self.stop_at(x, y);
                    self.focus(On::Page(stop));
                    match stop {
                        Some(id) if self.page.control(id).is_some() => self.press(id, self.keys & 1 != 0),
                        _ => self.choose_from(stop, x, y),
                    }
                }
            }
            // The middle button: a link behind, or a tab closed.
            EV_BUTTON if event.code == 2 && event.down => {
                if y < TABS {
                    if let Some((n, _)) = self.tab_at(x) {
                        return self.close(n);
                    }
                } else if let Some(id) = self.stop_at(x, y).filter(|id| self.page.control(*id).is_none()) {
                    self.press(id, true);
                }
            }
            EV_KEY if event.down && self.keys & 1 != 0 && event.code == 0x1a => return self.close(self.tabs.at()),
            EV_KEY if event.down && self.keys & 1 != 0 && event.code == 0x14 => return Err(Closed),
            EV_KEY => self.key(event),
            _ => {}
        }
        Ok(())
    }

    // Showing.

    /// What the bar at the bottom says.
    fn status(&self) -> String {
        if let Some(id) = self.over && let Some(href) = self.page.document.attribute(id, "href") {
            return self.page.base.join(href).map_or_else(|| href.into(), |to| to.text());
        }
        if self.said == self.own("ready") && matches!(&self.page.from, From::Web(address) if !address.secure) {
            return self.own("others can read this page on the way").into();
        }
        self.said.clone()
    }

    fn draw(&mut self) -> Result<(), u64> {
        // SAFETY: the program has one thread; only this refers to them.
        let (list, access) = unsafe { (&mut *(&raw mut LIST), &mut *(&raw mut ACCESS)) };
        if core::mem::take(&mut self.stale_page) {
            let place = Place { top: TOP as u32, width: (self.size.0 - SIDE).max(1) as u32, height: (self.size.1 - TOP - BOTTOM).max(1) as u32, percent: self.percent };
            let mut strip = self.strip.take().filter(|strip| strip.place == place).or_else(|| Strip::new(place)).ok_or(28u64)?;
            let (on, scale) = (match self.on { On::Page(on) => on, _ => None }, self.scale());
            let colours = self.look.colours();
            let hand = Hand { on, at: self.field.at(), part: self.field.part(), chosen: self.chosen, found: self.found, filled: &self.page.filled, accent: colours.accent, on_accent: colours.on_accent };
            let page = &self.page;
            let painted = Painted { document: &page.document, styles: &page.styles, layout: &page.layout, picture: &|id| page.picture_of(id) };
            painted.draw(&self.net.waits.window, list, &mut strip, &mut self.shrunk, &hand, self.scroll, scale)?;
            self.strip = Some(strip);
            self.stale = true;
        }
        if core::mem::take(&mut self.stale) {
            self.bars(list, access)?;
        }
        Ok(())
    }

    fn bars(&mut self, list: &mut Gfx, access: &mut Access) -> Result<(), u64> {
        let colours = self.look.colours();
        let (w, h) = self.size;
        let window = &self.net.waits.window;
        let loading = self.net.waits.loading.get();
        list.reset().rect(0, 0, w as u16, TOP as u16, colours.ground);
        access.reset();
        // The tabs, and a button for another.
        let wide = self.tab_width();
        for n in 0..self.tabs.len() {
            let shown = n == self.tabs.at();
            let own = if shown { Some(self.title()) } else { None };
            let title = own.as_deref().or_else(|| self.tabs.get(n).map(|tab| &*tab.title)).unwrap_or("");
            let left = n as i32 * wide;
            let strong = self.look.theme == Theme::Strong;
            list.rect(left as i16 + 1, 2, (wide - 2).max(1) as u16, TABS as u16 - 2, if shown { colours.field } else if strong { colours.ground } else { colours.button });
            if shown {
                list.rect(left as i16 + 1, 2, (wide - 2).max(1) as u16, 2, colours.accent);
            }
            let ends = if wide >= 40 { 16 } else { 0 };
            list.text(left as i16 + 6, 8, if shown { colours.text } else { colours.dim }, 1, cut(title, wide - ends - 10));
            if ends != 0 {
                list.text((left + wide - 13) as i16, 8, colours.dim, 1, "x");
            }
            if let Some(part) = access.add(Role::Item, self.own("Tab"), short(title, 90), (left, 2, wide, TABS - 2)) {
                access.state(part, if shown { SELECTED } else { 0 });
            }
        }
        let left = wide * self.tabs.len() as i32;
        list.rect(left as i16 + 1, 2, NEW as u16 - 2, TABS as u16 - 2, if self.look.theme == Theme::Strong { colours.ground } else { colours.button });
        list.text((left + (NEW - LETTER) / 2) as i16, 8, colours.text, 1, "+");
        access.add(Role::Button, self.own("New tab"), "", (left, 2, NEW, TABS - 2));
        let mut on_part = None;
        let mut label = |list: &mut Gfx, on: On, sign: &str, name: &str, off: bool| {
            let (x, wide) = Self::bar(on, w);
            list.rect(x as i16, TABS as i16 + 4, wide as u16, 20, if self.look.theme == Theme::Strong { colours.ground } else { colours.button });
            list.text((x + (wide - width(sign)) / 2) as i16, TABS as i16 + 10, if off { colours.dim } else { colours.text }, 1, sign);
            let part = access.add(Role::Button, name, "", (x, TABS + 4, wide, 20));
            if let Some(part) = part {
                access.state(part, if off { DISABLED } else { 0 });
            }
            if self.on == on {
                on_part = part;
                frame(list, (x - 1, TABS + 3, wide + 2, 22), colours.accent);
            }
        };
        label(list, On::Back, "<", self.own("Back"), !self.tab.can_back());
        label(list, On::Forward, ">", self.own("Forward"), !self.tab.can_forward());
        label(list, On::Reload, if loading { "x" } else { "o" }, self.own(if loading { "Stop" } else { "Load again" }), false);
        // The address, or what is written there.
        let writes = self.on == On::Address;
        let (x, wide) = Self::bar(On::Address, w);
        list.rect(x as i16, TABS as i16 + 4, wide as u16, 20, colours.field);
        frame(list, (x, TABS + 4, wide, 20), if writes { colours.accent } else { colours.dim });
        let text = if writes { self.field.text() } else { &self.address };
        let room = (wide - 10) / LETTER;
        let at = text.get(..self.field.at()).map_or(0, |before| before.chars().count() as i32);
        let skip = if writes { (at - room + 1).max(0) } else { 0 };
        let from = text.char_indices().nth(skip as usize).map_or(text.len(), |(at, _)| at);
        let seen = cut(&text[from..], room * LETTER);
        let part = if writes { self.field.part() } else { 0..0 };
        list.text(x as i16 + 5, TABS as i16 + 10, colours.text, 1, seen);
        if !part.is_empty() {
            // What is chosen, as far as it is seen.
            let (first, last) = (part.start.clamp(from, from + seen.len()), part.end.clamp(from, from + seen.len()));
            let left = x + 5 + width(&text[from..first]);
            list.rect(left as i16, TABS as i16 + 8, width(&text[first..last]) as u16, 12, colours.accent);
            list.text(left as i16, TABS as i16 + 10, colours.on_accent, 1, &text[first..last]);
        } else if writes {
            list.rect((x + 5 + (at - skip) * LETTER) as i16, TABS as i16 + 8, 1, 12, colours.text);
        }
        if let Some(part) = access.add(Role::Edit, self.own("Address"), short(text, 200), (x, TABS + 4, wide, 20)) {
            access.cursor(part, at.min(200) as usize);
            on_part = if writes { Some(part) } else { on_part };
        }
        let live = self.runs_scripts(&self.page.from);
        for (on, sign, name, state) in [(On::Scripts, "js", "Scripts", live), (On::Star, if self.is_kept() { "*" } else { "+" }, "Bookmark", self.is_kept()), (On::Home, "=", "Start page", false)] {
            let (x, wide) = Self::bar(on, w);
            list.rect(x as i16, TABS as i16 + 4, wide as u16, 20, if state { colours.accent } else if self.look.theme == Theme::Strong { colours.ground } else { colours.button });
            list.text((x + (wide - width(sign)) / 2) as i16, TABS as i16 + 10, if state { colours.on_accent } else { colours.text }, 1, sign);
            let part = access.add(Role::Button, self.own(name), "", (x, TABS + 4, wide, 20));
            if let Some(part) = part {
                access.state(part, if state { CHECKED } else { 0 });
            }
            if self.on == on {
                on_part = part;
                frame(list, (x - 1, TABS + 3, wide + 2, 22), colours.text);
            }
        }
        // Which part of the page is seen.
        let (room, seen, all) = ((h - TOP - BOTTOM).max(1), self.room().1, self.page.layout.height.max(1));
        list.rect((w - SIDE) as i16, TOP as i16, SIDE as u16, room as u16, colours.field);
        if all > seen {
            let part = |v: i32| (i64::from(v) * i64::from(room) / i64::from(all)) as i32;
            list.rect((w - SIDE + 1) as i16, (TOP + part(self.scroll.1).min(room - 12)) as i16, SIDE as u16 - 2, part(seen).max(12) as u16, colours.dim);
        }
        // What goes on, or what is looked for.
        let bottom = h - BOTTOM;
        list.rect(0, bottom as i16, w as u16, BOTTOM as u16, colours.ground);
        let said = self.status();
        let mut left = 6;
        if let Some(find) = &self.find {
            let name = self.own("Find");
            let written = format!("{name}: {}", find.text());
            let written = cut(&written, w / 2);
            list.text(6, bottom as i16 + 4, colours.text, 1, written);
            if self.on == On::Find {
                let at = width(name) + 12 + find.text().get(..find.at()).map_or(0, width);
                list.rect((6 + at).min(w / 2) as i16, bottom as i16 + 2, 1, 12, colours.text);
                frame(list, (0, bottom, w / 2 + 8, BOTTOM), colours.accent);
            }
            if let Some(part) = access.add(Role::Edit, name, short(find.text(), 100), (0, bottom, w / 2, BOTTOM)) {
                on_part = if self.on == On::Find { Some(part) } else { on_part };
            }
            left = w / 2 + 14;
        }
        list.text(left as i16, bottom as i16 + 4, colours.dim, 1, cut(&said, w - left - 6));
        if let Some(part) = access.add(Role::Label, "WolfBrowser", short(&said, 120), (left, bottom, w - left, BOTTOM)) {
            access.state(part, LIVE);
        }
        let on_part = self.tell(access).or(on_part);
        let _ = window.describe(access, on_part);
        window.draw(list).map(|_| ())
    }

    /// What is seen of the page, for the screen reader; the part the
    /// keyboard is on.
    fn tell(&self, access: &mut Access) -> Option<usize> {
        let (page, room) = (&self.page, self.room().1);
        let (left, top) = self.scroll;
        let seen = page.layout.pieces.iter().filter(|piece| piece.y + piece.h > top && piece.y < top + room && !matches!(piece.show, Show::Fill(_)));
        let mut told: Vec<(Option<Id>, Role, String, String, (i32, i32, i32, i32), u8)> = Vec::new();
        for piece in seen {
            let place = |v: i32| v * self.zoom / 100;
            let (x, y) = (place(piece.x - left), (place(piece.y - top) + TOP).max(TOP));
            let box4 = (x, y, place(piece.w).max(1), place(piece.h).min(self.size.1 - BOTTOM - y).max(1));
            match piece.show {
                Show::Control(_) => {
                    let (id, filled) = (piece.node, &page.filled);
                    let name = ["aria-label", "placeholder", "title", "name"].iter().find_map(|name| page.document.attribute(id, name)).unwrap_or("");
                    let named = page.document.attribute(id, "id").and_then(|own| page.document.elements()
                        .find(|(_, element)| element.name == "label" && element.attribute("for") == Some(own))).map(|(label, _)| page.document.words(label));
                    let name = named.unwrap_or_else(|| name.into());
                    let on = if filled.on(&page.document, id) { CHECKED } else { 0 };
                    let (role, name, value, state) = match Kind::of(&page.document, id) {
                        Kind::Line { secret: true } => (Role::Password, name, String::new(), 0),
                        Kind::Line { .. } | Kind::Words => (Role::Edit, name, filled.words(&page.document, id), 0),
                        Kind::Check | Kind::Choice => (Role::Check, name, String::new(), on),
                        Kind::List => (Role::List, name, form::options(&page.document, id).into_iter().nth(filled.one(&page.document, id)).map_or_else(String::new, |(_, label, _)| label), 0),
                        Kind::Button(_) => (Role::Button, paint::button(&page.document, id), String::new(), 0),
                        Kind::Other => (Role::Edit, name, String::new(), DISABLED),
                    };
                    told.push((Some(id), role, name, value, box4, state));
                }
                Show::Picture if piece.link.is_none() => {
                    let words = page.document.attribute(piece.node, "alt").unwrap_or("");
                    if !words.is_empty() {
                        told.push((None, Role::Picture, words.into(), String::new(), box4, 0));
                    }
                }
                _ => {
                    let words = page.layout.text(piece);
                    let heading = || page.document.around(piece.node).any(|id| matches!(page.document.name(id), "h1" | "h2" | "h3" | "h4" | "h5" | "h6"));
                    let role = if piece.link.is_some() { Role::Button } else if heading() { Role::Heading } else { Role::Label };
                    // A link's words, and a line's, are one part.
                    if let Some((link, was, name, _, place, _)) = told.last_mut()
                        && *link == piece.link && *was == role && (link.is_some() || place.1 == box4.1) && !matches!(was, Role::Edit)
                    {
                        name.push(' ');
                        name.push_str(words);
                        place.2 = (box4.0 + box4.2 - place.0).max(place.2);
                        continue;
                    }
                    told.push((piece.link, role, words.into(), String::new(), box4, 0));
                }
            }
        }
        let mut focus = None;
        for (id, role, name, value, place, state) in told {
            let Some(part) = access.add(role, short(&name, 90), short(&value, 90), place) else { break };
            access.state(part, state);
            if id.is_some() && self.on == On::Page(id) {
                focus = Some(part);
            }
        }
        focus
    }

    fn run(&mut self, first: &str) -> Result<(), Closed> {
        self.go(first);
        loop {
            // What scripts did and want comes before the person sees it.
            self.grant();
            if core::mem::take(&mut self.scrolled) {
                self.with(|scripts, shown| scripts.window(shown, "scroll"));
            }
            self.moved();
            self.freshen();
            self.draw().map_err(|_| Closed)?;
            let queued = self.net.waits.events.borrow_mut().pop_front();
            let waits = if !self.page.wishes.is_empty() || !self.page.pictures.wanted.is_empty() { 0 } else { self.next().unwrap_or(1000).min(1000) };
            let event = match queued {
                Some(event) => Some(event),
                None => self.net.waits.window.event(waits).map_err(|_| Closed)?,
            };
            match event {
                Some(event) => {
                    self.event(event)?;
                    // Of many moves only the last is drawn.
                    while let Ok(Some(event)) = self.net.waits.window.event(0) {
                        self.grant();
                        self.event(event)?;
                    }
                }
                // A page's scripts before its pictures.
                None if self.go_on() => {}
                None if !self.page.pictures.wanted.is_empty() => self.picture(),
                None => {}
            }
        }
    }
}

/// A picture that came, if it is one.
fn brought(bytes: Vec<u8>) -> Brought {
    let (w, h) = Picture::parse(&bytes).ok()?.size();
    Some((bytes, (w as i32, h as i32)))
}

fn main(args: wolfos::Args) -> i32 {
    let (authorities, first) = match (args.get(1), args.len()) {
        (Some("--ca"), 3 | 4) => (args.get(2), args.get(3)),
        (Some(first), 2) if !first.starts_with('-') => (None, Some(first)),
        (None, _) => (None, None),
        _ => {
            println!("browse: browse [--ca FILE] [ADDRESS|FILE]");
            return 2;
        }
    };
    let mut trust = Trust::web();
    if let Some(path) = authorities
        && load::file(path, 1 << 20).ok().and_then(|pem| trust.also(&pem).ok()).is_none()
    {
        println!("browse: no certificate authority in {}", path);
        return 2;
    }
    let config = match trust.config() {
        Ok(config) => config,
        Err(why) => {
            println!("browse: {}", why);
            return 5;
        }
    };
    let Ok(window) = Window::new(SIZE.0, SIZE.1, "WolfBrowser") else {
        println!("browse: no window is free");
        return 3;
    };
    let Ok(tab) = TabNavigation::new() else { return 1 };
    // A file that is there is meant before a host of its name.
    let first = match first {
        Some(first) if wolfos::file_info(first).is_ok_and(|info| !info.folder) => format!("file:{first}"),
        Some(first) => first.into(),
        None => START.into(),
    };
    let mut browser = Browser {
        net: Net { waits: Rc::new(Waits::new(window, RELOAD)), config, jar: Rc::default() }, size: (SIZE.0 as i32, SIZE.1 as i32), percent: 100, look: Look::default(), zoom: 100, keys: 0,
        tabs: Tabs::new(Behind::default()), closed: Vec::new(), page: Page::empty(), tab, address: String::new(), bookmarks: bookmarks(), left_at: VecDeque::new(), scroll: (0, 0), on: On::Page(None), field: Field::default(), chosen: None, drags: false, pressed: None, click: (0, 0, 0),
        find: None, found: None, over: None, said: String::new(), strip: None, shrunk: Shrunk::default(), held: false, stale: true, stale_page: false, clock: Clock::new(), allowed_sites: Allowed::read(), kept: Store::default(), tab_kept: Store::default(), led: 0, rests_until: 0.0,
        down_on: None, wrote: None, moves: None, hovers: None, scrolled: false,
    };
    let _ = browser.run(&first);
    0
}

// Scripts nest: the stack of a program that shows pages is larger.
entry!(main, 128);
