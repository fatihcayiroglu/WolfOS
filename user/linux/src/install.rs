//! Packages of Debian (ADR-0571) and Fedora (ADR-0577): a window that says what one is and asks whether to
//! install it, and the same from the terminal's words. What is right about a package and
//! where its files go is `wolfos_linuxabi::install`'s.

use alloc::{collections::BTreeSet, format, rc::Rc, string::String, vec, vec::Vec};
use wolfos::{
    EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_RESIZE, Gfx, NewFile, Window,
    access::{Access, Did, Focus, LIVE, Role},
    look::{Look, Theme},
};
use wolfos_linuxabi::{
    errno::EIO,
    install::{self, Installed, Kind, No, Package, Root},
    libraries, menu, path, record, rpm,
};

use crate::{
    files::{self, Body},
    global::Global,
};

const SIZE: (u32, u32) = (460, 300);
const LETTER: i32 = 6;
const ROW: i32 = 14;
/// From the top: the title, how far it is, and the text.
const BAR: i32 = 50;
const TEXT: i32 = 66;
const FOOT: i32 = 36;

const TURKISH: &[(&str, &str)] = &[
    ("Install a Linux package", "Linux paketi kur"), ("Install", "Kur"), ("Cancel", "Vazgeç"), ("Close", "Kapat"),
    ("Reading", "Okunuyor"), ("Install this?", "Bu kurulsun mu?"), ("Installing", "Kuruluyor"), ("Installed", "Kuruldu"), ("Not installed", "Kurulmadı"),
    ("Not all of it is installed", "Tamamı kurulamadı"),
    ("Anybody may have made it. Its programs can use only WolfLinux' own files.", "Herkes yapmış olabilir. Programları yalnızca WolfLinux'un dosyalarını kullanabilir."),
    ("Its own scripts for installing are not run.", "Kendi kurulum betikleri çalıştırılmaz."),
    ("installed now:", "şu an kurulu:"),
    ("You changed this file; the new one is beside it:", "Bu dosyayı değiştirmiştiniz; yenisi yanında:"),
    ("It is not a whole package", "Bu eksiksiz bir paket değil"), ("It is for another processor:", "Başka bir işlemci için:"),
    ("It needs what is not there; install these with it:", "Gerekli olanlar yok; bunları da birlikte kurun:"),
    ("It cannot be beside another package:", "Başka bir paketle birlikte olamaz:"), ("Another package has this file:", "Bu dosya başka bir paketin:"),
    ("Something else is in its place:", "Yerinde başka bir şey var:"), ("Others need it:", "Başkaları ona gerek duyuyor:"),
    ("No such package is installed:", "Böyle bir paket kurulu değil:"), ("There is no room", "Yer yok"), ("It could not be written:", "Yazılamadı:"),
];

/// The files of `/` for a package.
#[derive(Default)]
struct Files {
    /// The one that is written, and whether a link was there.
    open: Option<(NewFile, String, bool)>,
}

impl Root for Files {
    fn kind(&mut self, path: &str) -> Option<Kind> {
        let about = files::found(path, false).ok()?;
        Some(match about.mode & 0o170_000 {
            record::FOLDER => Kind::Folder,
            record::LINK => Kind::Link(files::found(path, true).is_ok_and(|to| to.mode & 0o170_000 == record::FOLDER)),
            _ => Kind::File,
        })
    }
    fn real(&mut self, path: &str, last: bool) -> Result<String, u64> {
        files::follow("/", path, last)
    }
    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        // A library, or the list of all packages: larger than what a program is told.
        const MOST: u64 = 64 << 20;
        let body = body(path)?;
        let mut bytes = vec![0; Some(body.size()).filter(|&size| size <= MOST)? as usize];
        (body.read(0, &mut bytes) == Ok(bytes.len())).then_some(bytes)
    }
    fn head(&mut self, path: &str, to: &mut [u8]) -> bool {
        body(path).is_some_and(|body| body.size() >= to.len() as u64 && body.read_all(0, to).is_ok())
    }
    fn names(&mut self, folder: &str) -> Vec<String> {
        // A link is a file of its own there; once a file goes before it, both may be.
        let own = |(name, is_folder): (String, bool)| match name.strip_suffix(path::LINK) {
            Some(link) if !is_folder => link.into(),
            _ => name,
        };
        files::entries(folder).unwrap_or_default().into_iter().map(own).collect::<BTreeSet<String>>().into_iter().collect()
    }
    fn begin(&mut self, path: &str) -> Result<(), u64> {
        let was_link = files::link(path).is_some();
        self.open = Some((files::begin(path)?, path.into(), was_link));
        Ok(())
    }
    fn more(&mut self, bytes: &[u8]) -> Result<(), u64> {
        self.open.as_mut().ok_or(EIO)?.0.write(bytes)
    }
    fn end(&mut self) -> Result<(), u64> {
        let (file, path, was_link) = self.open.take().ok_or(EIO)?;
        file.save()?;
        // The file goes before the link that was there.
        if was_link { files::drop_link(&path) } else { Ok(()) }
    }
    fn copy(&mut self, from: &str, to: &str) -> Result<(), u64> {
        let source = body(from).ok_or(EIO)?;
        let (mut at, mut piece) = (0, vec![0; 64 * 1024]);
        self.begin(to)?;
        while at < source.size() {
            let count = source.read(at, &mut piece)?;
            if count == 0 {
                return Err(EIO);
            }
            self.more(&piece[..count])?;
            at += count as u64;
        }
        self.end()
    }
    fn link(&mut self, to: &str, path: &str) -> Result<(), u64> {
        files::link_to(to, path)
    }
    fn folder(&mut self, path: &str) -> Result<(), u64> {
        files::make_folder(path)
    }
    fn remove(&mut self, path: &str) -> Result<(), u64> {
        files::remove(path, files::is_folder(path))
    }
    fn free(&mut self) -> u64 {
        // Without a disk nothing says how much there is.
        wolfos::volume_room().map_or(u64::MAX, |(_, free)| free << 10)
    }
}

fn body(full: &str) -> Option<Rc<Body>> {
    match files::open(full, files::How::default()).ok()? {
        files::What::File(body) => Some(body),
        _ => None,
    }
}
/// Whether this file is such a package.
pub fn is_package(full: &str) -> bool {
    let mut begin = [0; 21];
    body(full).is_some_and(|body| body.read_all(0, &mut begin).is_ok()) && (&begin == b"!<arch>\ndebian-binary" || rpm::is_rpm(&begin))
}
/// Those in a folder, by their names.
pub fn packages(folder: &str) -> Vec<String> {
    let mut all: Vec<String> = files::entries(folder).unwrap_or_default().into_iter().filter(|(name, is_folder)| !is_folder && (name.ends_with(".deb") || name.ends_with(".rpm"))).map(|(name, _)| format!("{}/{name}", folder.trim_end_matches('/'))).collect();
    all.sort();
    all
}

/// Why not, in a few words, and of what.
fn why(no: &No) -> (&'static str, Vec<String>) {
    match no {
        No::Damaged => ("It is not a whole package", Vec::new()),
        No::Machine(machine) => ("It is for another processor:", vec![machine.clone()]),
        No::Missing(all) => ("It needs what is not there; install these with it:", all.clone()),
        No::Against(what) => ("It cannot be beside another package:", vec![what.clone()]),
        No::Theirs(path, name) => ("Another package has this file:", vec![format!("{path} ({name})")]),
        No::InTheWay(path) => ("Something else is in its place:", vec![path.clone()]),
        No::Needed(all) => ("Others need it:", all.clone()),
        No::NotThere(name) => ("No such package is installed:", vec![name.clone()]),
        No::Room => ("There is no room", Vec::new()),
        No::Failed(path, errno) => ("It could not be written:", vec![format!("{path} ({errno})")]),
    }
}
fn complain(no: &No) {
    let (what, of) = why(no);
    println!("linux: {what} {}", of.join(", "));
}

/// The desktop's menu and the list of libraries, as they are now.
fn renew(root: &mut Files) {
    menu::renew(root);
    if let Err(errno) = libraries::renew(root) {
        println!("linux: /etc/ld.so.cache is not written: error {errno}");
    }
}
/// `--packages`: what is installed.
pub fn list() -> i32 {
    for (name, version, is_whole) in Installed::read(&mut Files::default()).all() {
        println!("{name} {version}{}", if is_whole { "" } else { " (not whole)" });
    }
    0
}
/// `--remove NAMES`
pub fn remove(names: &[String]) -> i32 {
    let mut root = Files::default();
    let mut installed = Installed::read(&mut root);
    for name in names {
        match install::remove(&mut root, &mut installed, name) {
            Ok(notes) => {
                println!("linux: {name} is removed");
                for path in notes.kept {
                    println!("linux: {path} stays, as you changed it");
                }
            }
            Err(no) => {
                complain(&no);
                renew(&mut root);
                return 1;
            }
        }
    }
    renew(&mut root);
    0
}
/// What starts the program that the desktop's menu shows by this name.
pub fn from_menu(name: &str) -> Option<Vec<String>> {
    menu::started_by(&mut Files::default(), name)
}

static DRAWN: Global<(Gfx, Access)> = Global::new((Gfx::new(), Access::new()));

struct Asking {
    window: Window,
    size: (u32, u32),
    look: Look,
    focus: Focus,
    says: &'static str,
    lines: Vec<String>,
    /// How far it is, of a thousand.
    far: Option<u32>,
    asks: bool,
    stale: bool,
}
#[derive(PartialEq)]
enum Said {
    Yes,
    No,
}

/// Lines no longer than fit.
fn broken(text: &str, letters: usize) -> Vec<String> {
    let (mut all, mut now) = (Vec::new(), String::new());
    for (n, word) in text.split(' ').enumerate() {
        if n > 0 && now.chars().count() + word.chars().count() >= letters {
            all.push(core::mem::take(&mut now));
        } else if n > 0 {
            now.push(' ');
        }
        now += word;
    }
    all.push(now);
    all
}

impl Asking {
    fn own<'w>(&self, word: &'w str) -> &'w str {
        self.look.own(word, TURKISH)
    }
    fn say(&mut self, says: &'static str, lines: Vec<String>) {
        (self.says, self.lines, self.stale) = (says, lines, true);
    }
    fn draw(&mut self) -> Result<(), u64> {
        let mut drawn = DRAWN.get();
        let (list, access) = &mut *drawn;
        let colours = self.look.colours();
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let plain = if self.look.theme == Theme::Strong { (colours.text, colours.ground) } else { (colours.button, colours.text) };
        let title = self.own("Install a Linux package");
        list.reset().clear(colours.ground);
        access.reset();
        list.text(8, 8, colours.text, 2, title);
        list.text(8, 34, colours.accent, 1, self.own(self.says));
        let told = format!("{}. {}", self.own(self.says), self.lines.join(". "));
        if let Some(part) = access.add(Role::Label, title, &told, (8, 8, w - 16, h - FOOT - 8)) {
            access.state(part, LIVE);
        }
        if let Some(far) = self.far {
            list.rect(8, BAR as i16, (w - 16).max(0) as u16, 6, colours.field);
            list.rect(8, BAR as i16, ((w - 16).max(0) as u32 * far / 1000) as u16, 6, colours.accent);
        }
        let mut y = TEXT;
        'all: for line in &self.lines {
            for part in broken(line, ((w - 16) / LETTER).max(8) as usize) {
                if y + ROW > h - FOOT {
                    break 'all;
                }
                if list.left() < 1024 {
                    self.window.draw(list)?;
                    list.reset();
                }
                list.text(8, y as i16, colours.text, 1, &part);
                y += ROW;
            }
        }
        let buttons: &[&str] = match (self.asks, self.far) {
            (true, _) => &["Install", "Cancel"],
            (false, Some(_)) => &[],
            (false, None) => &["Close"],
        };
        let mut x = 8;
        for (n, button) in buttons.iter().enumerate() {
            let label = self.look.own(button, TURKISH);
            let wide = label.chars().count() as i32 * LETTER + 24;
            let (ground, ink) = if n == 0 { (colours.accent, colours.on_accent) } else { plain };
            let y = h - FOOT + 6;
            list.rect(x as i16, y as i16, wide as u16, 22, ground);
            list.text(x as i16 + 12, y as i16 + 7, ink, 1, label);
            if access.add(Role::Button, label, "", (x, y, wide, 22)) == Some(self.focus.on) {
                let (x0, y0, x1, y1) = (x as i16 - 2, y as i16 - 2, (x + wide + 1) as i16, y as i16 + 23);
                list.line(x0, y0, x1, y0, colours.text).line(x1, y0, x1, y1, colours.text).line(x1, y1, x0, y1, colours.text).line(x0, y1, x0, y0, colours.text);
            }
            x += wide + 10;
        }
        self.stale = false;
        let _ = self.window.describe(access, Some(self.focus.on));
        self.window.draw(list).map(|_| ())
    }
    /// Draw what is new, wait up to `ticks`, and what the person said, if anything.
    fn turn(&mut self, ticks: u64) -> Option<Said> {
        if self.stale && self.draw().is_err() {
            return Some(Said::No);
        }
        let event = match self.window.event(ticks) {
            Ok(event) => event?,
            Err(_) => return Some(Said::No),
        };
        let drawn = DRAWN.get();
        let part = match event.kind {
            EV_CLOSE => return Some(Said::No),
            EV_LOOK => {
                self.look = event.look().unwrap_or(self.look);
                self.stale = true;
                None
            }
            EV_RESIZE => {
                (self.size, self.stale) = ((event.x as u32, event.y as u32), true);
                None
            }
            EV_BUTTON if event.down && event.code == 0 => drawn.1.at(event.x.into(), event.y.into()).filter(|&part| drawn.1.takes_focus(part)),
            EV_KEY => match self.focus.key(event.code, event.down, &drawn.1) {
                Did::Pressed(part) => Some(part),
                Did::Moved => {
                    self.stale = true;
                    None
                }
                Did::Nothing if event.down && event.code == 0x29 => return Some(Said::No),
                Did::Nothing => None,
            },
            _ => None,
        }?;
        // The first button is yes, if there is anything to say yes to.
        Some(if self.asks && part == 1 { Said::Yes } else { Said::No })
    }
    fn wait(&mut self) -> Said {
        loop {
            if let Some(said) = self.turn(1000) {
                return said;
            }
        }
    }
    fn refuse(&mut self, says: &'static str, no: &No) -> i32 {
        complain(no);
        let (what, of) = why(no);
        (self.far, self.asks, self.focus.on) = (None, false, 1);
        self.say(says, [vec![self.own(what).into()], of].concat());
        self.wait();
        1
    }
}

/// Ask whether to install these, and do it.
pub fn install(paths: &[String]) -> i32 {
    let Ok(window) = Window::new(SIZE.0, SIZE.1, "WolfLinux") else {
        println!("linux: no window is free");
        return 3;
    };
    let mut asking = Asking { window, size: SIZE, look: Look::default(), focus: Focus::new(), says: "Reading", lines: Vec::new(), far: Some(0), asks: false, stale: true };
    let mut root = Files::default();
    let mut installed = Installed::read(&mut root);
    let (mut packages, mut sources) = (Vec::new(), Vec::new());
    for path in paths {
        asking.say("Reading", vec![path.clone()]);
        asking.turn(0);
        let source = body(path);
        let opened = source.as_ref().ok_or(No::Damaged).and_then(|body| Package::open(&mut |at, to| body.read(at, to) == Ok(to.len()), body.size()));
        match opened {
            Ok(package) => packages.push(package),
            Err(no) => return asking.refuse("Not installed", &no),
        }
        sources.extend(source);
    }
    if let Err(no) = install::check(&mut root, &packages, &installed) {
        return asking.refuse("Not installed", &no);
    }
    let mut lines = Vec::new();
    for package in &packages {
        let now = installed.version(package.name()).map_or(String::new(), |version| format!(", {} {version}", asking.own("installed now:")));
        lines.push(format!("{} {} ({} KiB{now})", package.name(), package.version(), package.size().div_ceil(1024)));
        if let Some(text) = package.words.get("Description").and_then(|text| text.lines().next()) {
            lines.push(format!("  {text}"));
        }
    }
    lines.push(String::new());
    lines.push(asking.own("Anybody may have made it. Its programs can use only WolfLinux' own files.").into());
    if packages.iter().any(|package| package.scripts) {
        lines.push(asking.own("Its own scripts for installing are not run.").into());
    }
    (asking.far, asking.asks, asking.focus.on) = (None, true, 1);
    asking.say("Install this?", lines);
    println!("linux: asks whether to install {}", packages.iter().map(|package| format!("{} {}", package.name(), package.version())).collect::<Vec<_>>().join(", "));
    if asking.wait() == Said::No {
        println!("linux: nothing is installed");
        return 1;
    }

    asking.asks = false;
    let whole: u64 = packages.iter().map(Package::size).sum::<u64>().max(1);
    let (mut before, mut lines) = (0, Vec::new());
    for (package, source) in packages.iter().zip(&sources) {
        asking.far = Some((before * 1000 / whole) as u32);
        asking.say("Installing", vec![format!("{} {}", package.name(), package.version())]);
        asking.turn(0);
        let mut last = wolfos::ticks();
        let mut told = |done: u64, _: u64| {
            let now = wolfos::ticks();
            if now - last > 20 {
                last = now;
                (asking.far, asking.stale) = (Some(((before + done) * 1000 / whole) as u32), true);
                // It is not left halfway, whatever is pressed.
                asking.turn(0);
            }
        };
        match install::install(&mut root, &mut installed, package, &mut |at, to| source.read(at, to) == Ok(to.len()), &mut told) {
            Ok(notes) => {
                println!("linux: {} {} is installed", package.name(), package.version());
                for path in notes.kept {
                    lines.push(format!("{} {path}.dpkg-dist", asking.own("You changed this file; the new one is beside it:")));
                }
            }
            Err(no) => {
                let is_begun = installed.all().any(|(name, _, is_whole)| name == package.name() && !is_whole);
                return asking.refuse(if is_begun { "Not all of it is installed" } else { "Not installed" }, &no);
            }
        }
        before += package.size();
    }
    renew(&mut root);
    let _ = files::sync();
    (asking.far, asking.focus.on) = (None, 1);
    lines.splice(0..0, packages.iter().map(|package| format!("{} {}", package.name(), package.version())));
    asking.say("Installed", lines);
    asking.wait();
    0
}
