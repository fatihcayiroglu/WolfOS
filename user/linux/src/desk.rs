//! Windows for Linux programs (ADR-0558): who calls `wayland-0` reaches a
//! server in this same process, whose windows are WolfOS's.

use alloc::{rc::Rc, string::String, vec, vec::Vec};

use crate::{
    files, kind,
    linux::Linux,
    open::{Kind, Open, flag},
    pipe::{Pipe, Reader, WHOLE, Writer},
    time,
};
use wolfos::{Dragged, Gfx, Window};
use wolfos_linuxabi::{
    family::Moved,
    names,
    wayland::{Desk, Event, Server, picture::Place},
};

/// The name programs call, by the two words of `lib.rs`'s SURROUNDINGS.
pub const SOCKET: &[u8] = b"/tmp/wayland-0";
/// How many connections one process has at most.
const MOST: usize = 4;

/// What is drawn next, for one window at a time.
struct Screen {
    list: Gfx,
    count: usize,
    /// Something went into a pipe or came out of one.
    stirred: bool,
}

/// The most commands of a list, some kept for the kernel's own.
const COMMANDS: usize = 250;

impl Screen {
    fn need(&mut self, window: &Window, bytes: usize) {
        if self.count == COMMANDS || self.list.left() < bytes {
            self.send(window);
        }
        self.count += 1;
    }
    fn send(&mut self, window: &Window) {
        if self.count != 0 {
            // What can't be shown now is shown with the next picture.
            let _ = window.draw(&self.list);
            self.list.reset();
            self.count = 0;
        }
    }
}

impl Desk for Screen {
    type File = Rc<Open>;
    type Window = Window;
    type Reader = Reader;

    fn screen(&self) -> (i32, i32) {
        let (width, height) = Window::most();
        (width as i32, height as i32)
    }
    fn size_of(&self, file: &Rc<Open>) -> u64 {
        if let Kind::File(body) = &file.kind { body.size() } else { 0 }
    }
    fn read(&self, file: &Rc<Open>, at: u64, to: &mut [u8]) -> bool {
        matches!(&file.kind, Kind::File(body) if body.read(at, to) == Ok(to.len()))
    }
    fn file(&mut self, bytes: Vec<u8>) -> Rc<Open> {
        Open::new(Kind::File(files::nameless(bytes)), "", 0)
    }
    fn pipe(&mut self) -> (Reader, Rc<Open>) {
        let pipe = Rc::new(Pipe::default());
        (Reader::new(pipe.clone()), Open::new(Kind::Writes(Writer::new(pipe)), "", flag::WRONLY))
    }
    fn pull(&mut self, from: &mut Reader, to: &mut Vec<u8>) -> bool {
        let mut part = [0; 1024];
        loop {
            match from.read(&mut part) {
                Moved::Bytes(count) => {
                    to.extend_from_slice(&part[..count]);
                    self.stirred = true;
                }
                Moved::Alone => return true,
                Moved::Later => return false,
            }
        }
    }
    fn push(&mut self, to: &Rc<Open>, bytes: &[u8]) -> Option<usize> {
        self.stirred = true;
        let Kind::Writes(pipe) = &to.kind else { return None };
        match pipe.write(bytes) {
            Moved::Bytes(count) => Some(count),
            Moved::Later => Some(0),
            Moved::Alone => None,
        }
    }

    fn open(&mut self, title: &str, (width, height): (i32, i32)) -> Option<Window> {
        Window::new(width as u32, height as u32, short(title)).ok()
    }
    fn title(&mut self, window: &Window, title: &str) {
        if !short(title).is_empty() {
            let _ = window.title(short(title));
        }
    }
    fn resize(&mut self, window: &Window, (width, height): (i32, i32)) {
        let _ = window.size(width as u32, height as u32);
    }
    fn plain(&mut self, window: &Window, place: &Place, colour: u32) {
        self.need(window, 13);
        self.list.rect(place.left as i16, place.top as i16, place.width() as u16, place.height() as u16, colour);
    }
    fn pixels(&mut self, window: &Window, place: &Place, pixels: &[u32]) {
        self.need(window, 8 + 4 * pixels.len());
        self.list.bitmap(place.left as i16, place.top as i16, place.width() as u8, pixels.iter().copied());
    }
    fn show(&mut self, window: &Window) {
        self.send(window);
    }
    fn event(&mut self, window: &Window) -> Option<Event> {
        loop {
            let event = window.event(0).ok()??;
            let at = (event.x.into(), event.y.into());
            return Some(match event.kind {
                wolfos::EV_KEY => Event::Key { key: event.code, down: event.down, text: event.text, length: event.text_len, held: event.buttons },
                wolfos::EV_POINTER => Event::Pointer(at.0, at.1),
                wolfos::EV_BUTTON => Event::Button { button: event.code, down: event.down, at },
                wolfos::EV_WHEEL => Event::Wheel { steps: event.wheel().into(), at },
                wolfos::EV_DRAG => match event.dragged()? {
                    Dragged::Over { files } => Event::Over { files, at },
                    Dragged::Given { files } => Event::Given { files, at },
                    Dragged::Left => Event::Left,
                    Dragged::Ended { given } => Event::Ended { given },
                },
                wolfos::EV_CLOSE => Event::Close,
                wolfos::EV_RESIZE => Event::Size(at.0, at.1),
                wolfos::EV_FOCUS => Event::Focus(event.down, event.buttons),
                // How the desktop looks is not told yet.
                _ => continue,
            });
        }
    }
    fn copy(&mut self, window: &Window, text: &str) {
        // The person may not have allowed it: then nothing is copied.
        let _ = window.copy(text);
    }
    fn paste(&mut self, window: &Window) -> Option<String> {
        let mut bytes = Vec::new();
        window.paste(|part| bytes.extend_from_slice(part)).ok()?;
        String::from_utf8(bytes).ok()
    }
    fn drag(&mut self, window: &Window, files: bool, text: &str) {
        // The person may have let go by now.
        let _ = if files { window.drag(true, &names::as_paths(text, kind::own())) } else { window.drag(false, text) };
    }
    fn dropped(&mut self, window: &Window, files: bool) -> Option<String> {
        let mut bytes = Vec::new();
        window.dropped(|part| bytes.extend_from_slice(part)).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        Some(if files { names::as_addresses(&text, kind::own()) } else { text })
    }
}

/// As much of a title as WolfOS's have.
fn short(title: &str) -> &str {
    let mut end = title.len().min(32);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    &title[..end]
}

/// One program that called, and the server for it.
pub struct Called {
    server: Server<Screen>,
    reads: Reader,
    writes: Writer,
}

impl Called {
    /// Take what the program sent, do what is due, and send what it is to know.
    /// Whether there was anything.
    fn turn(&mut self, now: u32) -> bool {
        let mut any = false;
        let mut part = vec![0; WHOLE];
        // Not all that a busy program sends: others have their turn.
        for _ in 0..16 {
            let Moved::Bytes(count) = self.reads.read(&mut part) else { break };
            self.server.receive(&part[..count], self.reads.rights());
            any = true;
        }
        self.server.turn(now);
        while let Some((bytes, files)) = self.server.output.first() {
            let Moved::Bytes(count) = self.writes.write_with(bytes, files.clone()) else { break };
            self.server.output.sent(count);
            any = true;
        }
        core::mem::take(&mut self.server.desk.stirred) || any
    }
    /// It has something to do at the next tick, though nothing happens.
    pub fn is_busy(&self) -> bool {
        self.server.is_busy() || !self.server.output.is_empty()
    }
    fn is_over(&self) -> bool {
        // Whoever is told what it did wrong can still read that.
        self.server.is_over() && self.server.output.is_empty() || matches!(self.reads.state(), (0, _, false))
    }
}

impl Linux {
    /// A program calls; false if there are too many.
    pub fn called(&mut self, reads: Reader, writes: Writer) -> bool {
        let room = self.desks.len() < MOST;
        if room {
            let screen = Screen { list: Gfx::new(), count: 0, stirred: false };
            self.desks.push(Called { server: Server::new(screen), reads, writes });
        }
        room
    }
    /// Serve the programs' windows: once a tick, and when one sent something.
    pub fn serve_desks(&mut self) {
        if self.desks.is_empty() {
            return;
        }
        let now = wolfos::ticks();
        if now == self.served && self.desks.iter().all(|desk| desk.reads.state().0 == 0) {
            return;
        }
        self.served = now;
        let milliseconds = (time::running() / 1_000_000) as u32;
        let mut any = false;
        for desk in &mut self.desks {
            any |= desk.turn(milliseconds);
        }
        let before = self.desks.len();
        self.desks.retain(|desk| !desk.is_over());
        if any || before != self.desks.len() {
            self.wake_all();
        }
    }
}
