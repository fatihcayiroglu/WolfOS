//! Bringing pages here: over the network, while the window stays alive, and
//! from files.
use alloc::{collections::VecDeque, format, rc::Rc, string::String, sync::Arc, vec, vec::Vec};
use core::cell::{Cell, RefCell};

use wolfos::net::{self, State, Stream};
use wolfos::{Event, File, NewFile, Window, EV_BUTTON, EV_CLOSE, EV_KEY};
use wolfos_web::ClientConfig;
use wolfos_web::cookies::{same_site, Asked, Jar};
use wolfos_web::http::{Address, Answer, Error, Link};
use wolfos_web::tls::{Secure, Wire};

/// How often a page may say that it moved.
const MOVES: usize = 8;
/// How long a server may say nothing, in ticks.
const PATIENCE: u64 = 3000;
/// The largest file that is saved.
const MOST_SAVED: u64 = 64 << 20;
/// Folder of what is saved.
pub const SAVED: &str = "downloads";

const ETIMEDOUT: u64 = 110;
const ECANCELED: u64 = 125;
pub const STOPPED: &str = "stopped";

/// The window while a server is waited for: what the person does is kept for
/// later, but for stopping.
pub struct Waits {
    pub window: Window,
    pub events: RefCell<VecDeque<Event>>,
    /// The button that stops, in units: left, top, right, bottom.
    pub button: (i16, i16, i16, i16),
    pub loading: Cell<bool>,
    stop: Cell<bool>,
}

impl Waits {
    pub fn new(window: Window, button: (i16, i16, i16, i16)) -> Self {
        Self { window, events: RefCell::new(VecDeque::new()), button, loading: Cell::new(false), stop: Cell::new(false) }
    }

    pub fn begin(&self) {
        self.stop.set(false);
        self.loading.set(true);
    }

    pub fn end(&self) {
        self.loading.set(false);
    }

    /// See what the person does, waiting up to `ticks`.
    fn wait(&self, ticks: u64) -> Result<(), u64> {
        if self.stop.get() {
            return Err(ECANCELED);
        }
        match self.window.event(ticks) {
            Ok(None) => return Ok(()),
            Ok(Some(event)) => {
                let (left, top, right, bottom) = self.button;
                let on_button = (left..right).contains(&event.x) && (top..bottom).contains(&event.y);
                match event.kind {
                    EV_KEY if event.down && event.code == 0x29 => self.stop.set(true),
                    EV_BUTTON if event.down && on_button => self.stop.set(true),
                    kind => {
                        self.stop.set(kind == EV_CLOSE);
                        let mut events = self.events.borrow_mut();
                        if events.len() < 256 || kind == EV_CLOSE {
                            events.push_back(event);
                        }
                    }
                }
            }
            Err(_) => self.stop.set(true),
        }
        if self.stop.get() { Err(ECANCELED) } else { Ok(()) }
    }
}

/// A connection that keeps the window alive.
pub struct Pipe {
    stream: Stream,
    waits: Rc<Waits>,
}

impl Pipe {
    fn open(host: &str, port: u16, waits: &Rc<Waits>) -> Result<Self, u64> {
        let stream = Stream::connect(host, port)?;
        let until = wolfos::ticks() + PATIENCE;
        while stream.state()? == State::Connecting {
            waits.wait(1)?;
            if wolfos::ticks() > until {
                return Err(ETIMEDOUT);
            }
        }
        Ok(Self { stream, waits: waits.clone() })
    }
}

impl Wire for Pipe {
    fn read(&mut self, into: &mut [u8]) -> Result<usize, u64> {
        let until = wolfos::ticks() + PATIENCE;
        loop {
            if let Some(read) = self.stream.try_read(into)? {
                return Ok(read);
            }
            self.waits.wait(1)?;
            if wolfos::ticks() > until {
                return Err(ETIMEDOUT);
            }
        }
    }
    fn write(&mut self, data: &[u8]) -> Result<(), u64> {
        self.stream.write(data)
    }
}

/// Why something did not come, in few words.
fn short(why: Error) -> &'static str {
    match why {
        Error::Tls(_) => "the server did not prove its name",
        Error::Wire(ECANCELED) => STOPPED,
        Error::Wire(number) => net::error(number),
        Error::Address => "the address is not one",
        Error::NotHttp => "the answer is not HTTP",
        Error::CutOff => "the answer was cut off",
    }
}

fn wire(number: u64) -> &'static str {
    short(Error::Wire(number))
}

/// What is asked for.
#[derive(Clone, Copy)]
pub enum For<'a> {
    /// A page to look at.
    Page(Asked),
    /// Something the page at this address needs. Of another site it is asked for
    /// without cookies, and leaves none.
    Part(&'a Address),
}

impl For<'_> {
    /// How cookies go with a request for `address`, which began at `first`.
    fn cookies(self, first: &Address, address: &Address) -> Option<Asked> {
        match self {
            // Another site leads here.
            For::Page(Asked::Own) if !same_site(first, address) => Some(Asked::Link),
            For::Page(asked) => Some(asked),
            For::Part(page) => same_site(page, address).then_some(Asked::Own),
        }
    }
}

pub struct Net {
    pub waits: Rc<Waits>,
    pub config: Arc<ClientConfig>,
    /// All tabs' cookies, until the window closes.
    pub jar: RefCell<Jar>,
}

impl Net {
    /// Ask for `address`, or send it a form. Where it moved to is followed,
    /// but never to where it can be read on the way.
    pub fn ask(&self, address: &Address, form: Option<&str>, mut what: For<'_>) -> Result<(Address, Answer<Pipe>), &'static str> {
        let (first, mut address, mut form) = (address, address.clone(), form);
        for _ in 0..=MOVES {
            let pipe = Pipe::open(&address.host, address.port, &self.waits).map_err(wire)?;
            let link = if address.secure {
                Link::Secure(Secure::open(pipe, &address.host, self.config.clone()).map_err(|why| short(why.into()))?)
            } else {
                Link::Plain(pipe)
            };
            let (asked, now) = (what.cookies(first, &address), wolfos::time().unwrap_or(0));
            let cookies = asked.and_then(|asked| self.jar.borrow().give(&address, asked, now));
            let answer = Answer::ask(link, &address, form, cookies.as_deref()).map_err(short)?;
            if asked.is_some() {
                let mut jar = self.jar.borrow_mut();
                answer.headers("set-cookie").for_each(|told| jar.take(told, &address, now));
            }
            if !matches!(answer.status, 301 | 302 | 303 | 307 | 308) {
                return Ok((address, answer));
            }
            // What was sent once is not sent on to others.
            if answer.status < 307 {
                form = None;
                if let For::Page(Asked::Form) = what {
                    what = For::Page(Asked::Link);
                }
            }
            let next = answer.header("location").map(wolfos_web::http::clean).and_then(|to| address.follow(&to));
            let next = next.ok_or("moved to where this will not follow")?;
            if form.is_some() && (&next.host, next.port, next.secure) != (&address.host, address.port, address.secure) {
                return Err("moved to where this will not follow");
            }
            answer.close();
            address = next;
        }
        Err("moved too often")
    }

    /// All of an answer; only its beginning if it is longer than `most`, and
    /// whether it was.
    pub fn body(&self, answer: &mut Answer<Pipe>, most: usize) -> Result<(Vec<u8>, bool), &'static str> {
        let (mut whole, mut part) = (Vec::new(), vec![0; 16 * 1024]);
        loop {
            match answer.read(&mut part).map_err(short)? {
                0 => return Ok((whole, false)),
                n if whole.len() + n > most => {
                    whole.extend_from_slice(&part[..most - whole.len()]);
                    return Ok((whole, true));
                }
                n => whole.extend_from_slice(&part[..n]),
            }
            self.waits.wait(0).map_err(wire)?;
        }
    }

    /// Keep an answer as a file: its name and how long it is.
    pub fn save(&self, answer: &mut Answer<Pipe>, address: &Address) -> Result<(String, u64), &'static str> {
        let named = answer.header("content-disposition").and_then(|told| told.split(';').find_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            name.eq_ignore_ascii_case("filename").then(|| value.trim_matches('"'))
        }));
        let path = address.path.split('?').next().unwrap_or("");
        let name = free_name(named.unwrap_or(path));
        let _ = wolfos::make_folder(SAVED);
        let failed = |why: u64| if why == 28 { "there is no room" } else { "could not be saved" };
        let mut file = NewFile::create(&format!("{SAVED}/{name}")).map_err(failed)?;
        let (mut size, mut part) = (0, vec![0; 16 * 1024]);
        loop {
            // A file that is not whole is not kept.
            let read = answer.read(&mut part).map_err(short)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            if size > MOST_SAVED {
                return Err("it is larger than it may be");
            }
            file.write(&part[..read]).map_err(failed)?;
            self.waits.wait(0).map_err(wire)?;
        }
        file.save().map_err(failed)?;
        Ok((name, size))
    }
}

/// A name for a file from one a server told, of plain letters, that no file
/// has yet.
fn free_name(told: &str) -> String {
    let told = String::from_utf8(wolfos_page::data::percent(told)).unwrap_or_default();
    let last = told.rsplit(['/', '\\']).next().unwrap_or("");
    let plain: String = last.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect();
    let plain = plain.trim_matches(['.', '-']);
    let (stem, end) = match plain.rsplit_once('.') {
        Some((stem, end)) if !stem.is_empty() && end.len() <= 5 => (stem, end),
        _ => (plain, ""),
    };
    let stem = if stem.is_empty() { "file" } else { &stem[..stem.len().min(20)] };
    let dot = if end.is_empty() { "" } else { "." };
    let mut name = format!("{stem}{dot}{end}");
    for n in 2..100 {
        if wolfos::file_info(&format!("data/browse/{SAVED}/{name}")).is_err() {
            break;
        }
        name = format!("{stem}-{n}{dot}{end}");
    }
    name
}

/// A file no longer than `most`.
pub fn file(path: &str, most: usize) -> Result<Vec<u8>, &'static str> {
    let info = wolfos::file_info(path).map_err(|_| "no such file")?;
    if info.folder {
        return Err("a folder");
    }
    if info.size > most as u64 {
        return Err("it is larger than it may be");
    }
    let mut file = File::open(path).map_err(|_| "cannot be read")?;
    let (mut whole, mut part) = (Vec::new(), vec![0; 4096]);
    loop {
        match file.read(&mut part).map_err(|_| "cannot be read")? {
            0 => return Ok(whole),
            n => whole.extend_from_slice(&part[..n]),
        }
    }
}
