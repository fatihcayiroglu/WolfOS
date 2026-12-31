//! The window calls desktop programs make (ADR-0349): open a window,
//! draw into it with a WolfGFX command list (ADR-0348), wait for its
//! input and close it.
//!
//! - Every call names the window by the handle `WIN_CREATE` gave; a
//!   handle of another process, or one already closed, is `EBADF`.
//! - Titles and command lists are copied in from the program's memory
//!   before anything is drawn; an event is written out only once the
//!   whole record fits where the program asked.
//! - `WIN_EVENT` with a timeout leaves the program waiting until an
//!   event comes or the timeout passes, with no slice used meanwhile.
//!
//! Pure: the desktop answers through [`Windows`], the program's memory
//! through [`UserMemory`].

#[cfg(test)]
#[path = "app_files.rs"]
mod app_files;

#[cfg(not(test))]
use crate::app_files;
use wolfos_model::{carried, clipboard};
pub use wolfos_model::carried::{SYS_DRAG, SYS_DROPPED};
pub use wolfos_model::clipboard::{SYS_CLIP_GET, SYS_CLIP_SET};
use app_files::{EACCES, EAGAIN, EBADF, EFAULT, EINVAL, EIO, EMFILE, UserMemory};

/// `WIN_CREATE(width << 16 | height, title, title_len)`: a handle.
pub const SYS_WIN_CREATE: u64 = 30;
/// `WIN_DRAW(handle, list, len)`: the number of commands drawn.
pub const SYS_WIN_DRAW: u64 = 31;
/// `WIN_EVENT(handle, record, timeout)`: 1 with a record written, 0 if
/// none came within `timeout` ticks (0 polls).
pub const SYS_WIN_EVENT: u64 = 32;
/// `WIN_DESTROY(handle)`.
pub const SYS_WIN_DESTROY: u64 = 33;
/// `IMAGE_CREATE(width << 16 | height)`: a handle for a clear image
/// (ADR-0382) that the program's command lists draw with IMAGE.
pub const SYS_IMAGE_CREATE: u64 = 34;
/// `IMAGE_WRITE(handle, pixels, y << 16 | count)`: `count` 0xAARRGGBB
/// pixels, whole rows, from row `y`. 0.
pub const SYS_IMAGE_WRITE: u64 = 35;
/// `IMAGE_DESTROY(handle)`.
pub const SYS_IMAGE_DESTROY: u64 = 36;
/// `WIN_NOTICE(handle, text, len)`: tell the person something, under the
/// window's title (ADR-0505). 0; EAGAIN if the last one is too recent.
pub const SYS_WIN_NOTICE: u64 = 37;
/// `WIN_ACCESS(handle, list, len)`: what the window is made of, for those
/// who hear it (ADR-0460), in place of what it said before. 0.
pub const SYS_WIN_ACCESS: u64 = 81;

/// `WIN_TITLE(handle, title, len)`: another title (ADR-0517). 0.
pub const SYS_WIN_TITLE: u64 = 93;
/// `WIN_SIZE(handle, width << 16 | height)`: another size, as when the person
/// drags the window's corner: it becomes as large as there is room for, shows
/// what it did until it is drawn again, and a RESIZE event says how large
/// (ADR-0517, ADR-0563). 0.
pub const SYS_WIN_SIZE: u64 = 94;
/// `WIN_MOST(0, 0, 0)`: the largest a window can be now, `width << 16 | height`
/// (ADR-0563): as the screen and the memory for windows have room.
pub const SYS_WIN_MOST: u64 = 104;

/// Whether `number` is one of these calls.
pub const fn is_window_call(number: u64) -> bool {
    matches!(number, SYS_WIN_CREATE..=SYS_WIN_NOTICE | SYS_WIN_ACCESS | SYS_WIN_TITLE | SYS_WIN_SIZE | SYS_WIN_MOST | SYS_CLIP_SET | SYS_CLIP_GET | SYS_DRAG | SYS_DROPPED)
}

/// The longest wait one `WIN_EVENT` may ask for, in ticks.
pub const MAX_WAIT: u64 = 1000;
/// The longest title, in bytes.
pub const TITLE_BYTES: usize = 32;
/// The longest command list, in bytes; also the most one IMAGE_WRITE moves.
pub const LIST_BYTES: usize = 4096;
/// The longest notice, in bytes.
pub const NOTICE_BYTES: usize = 96;
/// One event record.
pub const EVENT_BYTES: usize = 16;
/// The most one copy from a program's memory moves (`user_copy`).
const COPY: usize = 256;

/// Why the desktop refused a window call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a window of this process.
    Handle,
    /// A size, title or command list it can't take.
    Invalid,
    /// Every window slot is taken.
    Full,
    /// The desktop could not make the change.
    Desk,
    /// Not so soon again.
    Later,
    /// The person did not ask for it there.
    Denied,
}

impl Refused {
    pub const fn errno(self) -> u64 {
        match self {
            Self::Handle => EBADF,
            Self::Invalid => EINVAL,
            Self::Full => EMFILE,
            Self::Desk => EIO,
            Self::Later => EAGAIN,
            Self::Denied => EACCES,
        }
    }
}

/// The desktop's side of the calls.
pub trait Windows {
    fn create(&mut self, pid: u64, width: u32, height: u32, title: &[u8]) -> Result<u64, Refused>;
    /// Run a checked command list; the number of commands drawn.
    fn draw(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<u64, Refused>;
    /// What the window is made of, not yet checked.
    fn access(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<(), Refused>;
    /// Tell the person `text`, one line that can be shown.
    fn notice(&mut self, pid: u64, handle: u64, text: &str) -> Result<(), Refused>;
    /// Another title for the window.
    fn title(&mut self, pid: u64, handle: u64, title: &[u8]) -> Result<(), Refused>;
    /// Another size.
    fn size(&mut self, pid: u64, handle: u64, width: u32, height: u32) -> Result<(), Refused>;
    /// The largest a window can be.
    fn most(&self) -> (u32, u32);
    /// The next waiting event, if any.
    fn event(&mut self, pid: u64, handle: u64) -> Result<Option<[u8; EVENT_BYTES]>, Refused>;
    fn destroy(&mut self, pid: u64, handle: u64) -> Result<(), Refused>;
    fn image_create(&mut self, pid: u64, width: u32, height: u32) -> Result<u64, Refused>;
    /// Whole rows of an image from row `y`.
    fn image_write(&mut self, pid: u64, handle: u64, y: u32, rows: &[u32]) -> Result<(), Refused>;
    fn image_destroy(&mut self, pid: u64, handle: u64) -> Result<(), Refused>;
    /// Put a part of a text on the clipboard; how much is there by now.
    fn clip_set(&mut self, pid: u64, handle: u64, at: usize, part: &[u8]) -> Result<u64, Refused>;
    /// The clipboard's text from `at` on, as much as there is room for.
    fn clip_get(&mut self, pid: u64, handle: u64, at: usize, to: &mut [u8]) -> Result<usize, Refused>;
    /// Whether there is any.
    fn clip_any(&mut self, pid: u64, handle: u64) -> Result<bool, Refused>;
    /// The person drags this out of the window; nothing: not any more.
    fn drag(&mut self, pid: u64, handle: u64, kind: carried::Kind, bytes: &[u8]) -> Result<(), Refused>;
    /// What was let go over the window from `at` on, as much as there is room for.
    fn dropped(&mut self, pid: u64, handle: u64, at: usize, to: &mut [u8]) -> Result<usize, Refused>;
}

/// What to do with a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Return this in RAX now.
    Now(u64),
    /// Leave the program waiting; ask again later.
    Wait,
}

/// Serve call `number` of process `pid`, made at tick `since`, now at
/// tick `now`. `list` holds a command list while it is drawn: at least
/// `LIST_BYTES`.
pub fn call(
    pid: u64,
    number: u64,
    args: [u64; 3],
    (since, now): (u64, u64),
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Answer {
    let result = match number {
        SYS_WIN_CREATE => create(pid, args, memory, windows),
        SYS_WIN_DRAW => draw(pid, args, memory, windows, list),
        SYS_WIN_ACCESS => access(pid, args, memory, windows, list),
        SYS_WIN_NOTICE => notice(pid, args, memory, windows, list),
        SYS_WIN_TITLE => title(pid, args, memory, windows),
        SYS_WIN_SIZE if args[1] >> 32 == 0 && args[2] == 0 => {
            windows.size(pid, args[0], (args[1] >> 16) as u32, (args[1] & 0xffff) as u32).map(|()| 0)
        }
        SYS_WIN_MOST if args == [0; 3] => {
            let (width, height) = windows.most();
            Ok(u64::from(width) << 16 | u64::from(height))
        }
        SYS_WIN_EVENT => return event(pid, args, since, now, memory, windows),
        SYS_WIN_DESTROY if args[1] == 0 && args[2] == 0 => windows.destroy(pid, args[0]).map(|()| 0),
        SYS_IMAGE_CREATE if args[0] >> 32 == 0 && args[1] == 0 && args[2] == 0 => {
            windows.image_create(pid, (args[0] >> 16) as u32, (args[0] & 0xffff) as u32)
        }
        SYS_CLIP_SET => clip_set(pid, args, memory, windows, list),
        SYS_CLIP_GET => clip_get(pid, args, memory, windows, list),
        SYS_DRAG => drag(pid, args, memory, windows, list),
        SYS_DROPPED => dropped(pid, args, memory, windows, list),
        SYS_IMAGE_WRITE => image_write(pid, args, memory, windows, list),
        SYS_IMAGE_DESTROY if args[1] == 0 && args[2] == 0 => windows.image_destroy(pid, args[0]).map(|()| 0),
        _ => Err(Refused::Invalid),
    };
    Answer::Now(result.unwrap_or_else(Refused::errno))
}

fn create(pid: u64, args: [u64; 3], memory: &mut dyn UserMemory, windows: &mut dyn Windows) -> Result<u64, Refused> {
    let [size, title, len] = args;
    let (width, height) = ((size >> 16) as u32, (size & 0xffff) as u32);
    if size >> 32 != 0 || len == 0 || len > TITLE_BYTES as u64 {
        return Err(Refused::Invalid);
    }
    let mut text = [0u8; TITLE_BYTES];
    let text = &mut text[..len as usize];
    if !memory.read(title, text) {
        return Ok(EFAULT);
    }
    windows.create(pid, width, height, text)
}

fn title(pid: u64, [handle, at, len]: [u64; 3], memory: &mut dyn UserMemory, windows: &mut dyn Windows) -> Result<u64, Refused> {
    let mut text = [0u8; TITLE_BYTES];
    let Some(text) = text.get_mut(..len as usize).filter(|text| !text.is_empty()) else { return Err(Refused::Invalid) };
    if !memory.read(at, text) {
        return Ok(EFAULT);
    }
    windows.title(pid, handle, text).map(|()| 0)
}

fn draw(
    pid: u64,
    args: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    match copied(args, LIST_BYTES, memory, list)? {
        Some(list) => windows.draw(pid, args[0], list),
        None => Ok(EFAULT),
    }
}

fn access(
    pid: u64,
    args: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    match copied(args, wolfos_model::access_tree::BYTES, memory, list)? {
        Some(list) => windows.access(pid, args[0], list).map(|()| 0),
        None => Ok(EFAULT),
    }
}

fn notice(
    pid: u64,
    args: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    let Some(text) = copied(args, NOTICE_BYTES, memory, list)? else { return Ok(EFAULT) };
    let text = core::str::from_utf8(text).map_err(|_| Refused::Invalid)?;
    // Nothing that ends the line or turns the text around.
    if text.trim().is_empty() || text.chars().any(wolfos_model::unicode_text::acts) {
        return Err(Refused::Invalid);
    }
    windows.notice(pid, args[0], text).map(|()| 0)
}

/// The list `args` name, of at most `most` bytes, copied from the program;
/// None if it can't be read.
fn copied<'l>(
    [_, at, len]: [u64; 3],
    most: usize,
    memory: &mut dyn UserMemory,
    list: &'l mut [u8],
) -> Result<Option<&'l [u8]>, Refused> {
    if len > most as u64 || list.len() < len as usize {
        return Err(Refused::Invalid);
    }
    let list = &mut list[..len as usize];
    // A copy from a program moves at most `COPY` bytes at a time.
    for (n, part) in list.chunks_mut(COPY).enumerate() {
        let Some(from) = at.checked_add((n * COPY) as u64) else { return Ok(None) };
        if !memory.read(from, part) {
            return Ok(None);
        }
    }
    Ok(Some(list))
}

fn clip_set(
    pid: u64,
    [handle, from, part]: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    let len = part & 0xffff_ffff;
    let set = match copied([handle, from, len], clipboard::PART, memory, list)? {
        Some(text) => windows.clip_set(pid, handle, (part >> 32) as usize, text),
        None => Ok(EFAULT),
    };
    // The buffer is used for other programs' calls, too.
    list[..len as usize].fill(0);
    set
}

fn clip_get(
    pid: u64,
    [handle, to, part]: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    if (to, part) == (0, 0) {
        return windows.clip_any(pid, handle).map(u64::from);
    }
    let room = (part & 0xffff_ffff) as usize;
    let Some(list) = list.get_mut(..room).filter(|_| (1..=clipboard::PART).contains(&room)) else {
        return Err(Refused::Invalid);
    };
    let len = windows.clip_get(pid, handle, (part >> 32) as usize, list)?;
    Ok(hand_over(&mut list[..len], to, memory))
}

fn drag(
    pid: u64,
    [handle, from, what]: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    let kind = carried::Kind::of(what >> 32).ok_or(Refused::Invalid)?;
    let len = what & 0xffff_ffff;
    let done = match copied([handle, from, len], carried::MOST, memory, list)? {
        Some(bytes) => windows.drag(pid, handle, kind, bytes).map(|()| 0),
        None => Ok(EFAULT),
    };
    // As for the clipboard.
    list[..len as usize].fill(0);
    done
}

fn dropped(
    pid: u64,
    [handle, to, part]: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    list: &mut [u8],
) -> Result<u64, Refused> {
    let room = (part & 0xffff_ffff) as usize;
    let list = list.get_mut(..room).filter(|_| (1..=carried::MOST).contains(&room)).ok_or(Refused::Invalid)?;
    let len = windows.dropped(pid, handle, (part >> 32) as usize, list)?;
    Ok(hand_over(&mut list[..len], to, memory))
}

/// Write `list` into the program's memory; nothing of it stays here.
fn hand_over(list: &mut [u8], to: u64, memory: &mut dyn UserMemory) -> u64 {
    let mut parts = list.chunks(COPY).enumerate();
    let written = parts.all(|(n, part)| to.checked_add((n * COPY) as u64).is_some_and(|to| memory.write(to, part)));
    list.fill(0);
    if written { list.len() as u64 } else { EFAULT }
}

fn image_write(
    pid: u64,
    args: [u64; 3],
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
    buffer: &mut [u8],
) -> Result<u64, Refused> {
    let [handle, at, place] = args;
    let (y, count) = ((place >> 16) as u32, (place & 0xffff) as usize);
    if place >> 32 != 0 || count == 0 || count * 4 > LIST_BYTES || buffer.len() < count * 4 {
        return Err(Refused::Invalid);
    }
    let bytes = &mut buffer[..count * 4];
    for (n, part) in bytes.chunks_mut(COPY).enumerate() {
        let Some(from) = at.checked_add((n * COPY) as u64) else { return Ok(EFAULT) };
        if !memory.read(from, part) {
            return Ok(EFAULT);
        }
    }
    let mut rows = [0u32; LIST_BYTES / 4];
    for (pixel, word) in rows.iter_mut().zip(bytes.chunks_exact(4)) {
        *pixel = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
    }
    windows.image_write(pid, handle, y, &rows[..count]).map(|()| 0)
}

fn event(
    pid: u64,
    args: [u64; 3],
    since: u64,
    now: u64,
    memory: &mut dyn UserMemory,
    windows: &mut dyn Windows,
) -> Answer {
    let [handle, at, timeout] = args;
    if timeout > MAX_WAIT {
        return Answer::Now(EINVAL);
    }
    // The record must fit before an event is taken from the queue, so
    // none is lost to a bad address.
    if !memory.write(at, &[0; EVENT_BYTES]) {
        return Answer::Now(EFAULT);
    }
    match windows.event(pid, handle) {
        Err(refused) => Answer::Now(refused.errno()),
        Ok(Some(record)) => {
            if memory.write(at, &record) { Answer::Now(1) } else { Answer::Now(EFAULT) }
        }
        Ok(None) if timeout == 0 || now >= since.saturating_add(timeout) => Answer::Now(0),
        Ok(None) => Answer::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One page of program memory at 0x1000, the second half read-only.
    struct Page([u8; 4096]);

    impl UserMemory for Page {
        fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool {
            // As the kernel's copies: at most 256 bytes at a time.
            if dst.len() > COPY {
                return false;
            }
            let Some(at) = addr.checked_sub(0x1000).map(|a| a as usize) else { return false };
            match self.0.get(at..at + dst.len()) {
                Some(src) => {
                    dst.copy_from_slice(src);
                    true
                }
                None => false,
            }
        }
        fn write(&mut self, addr: u64, src: &[u8]) -> bool {
            let Some(at) = addr.checked_sub(0x1000).map(|a| a as usize) else { return false };
            if at + src.len() > 2048 {
                return false;
            }
            self.0[at..at + src.len()].copy_from_slice(src);
            true
        }
    }

    #[derive(Default)]
    struct Desk {
        open: Vec<(u64, u64, Vec<u8>)>,
        drawn: Vec<Vec<u8>>,
        queue: Vec<[u8; EVENT_BYTES]>,
        /// pid, handle, width, and each write: its first row and pixels.
        images: Vec<(u64, u64, u32, Vec<(u32, Vec<u32>)>)>,
    }

    impl Windows for Desk {
        fn create(&mut self, pid: u64, width: u32, height: u32, title: &[u8]) -> Result<u64, Refused> {
            if width < 64 || height < 48 {
                return Err(Refused::Invalid);
            }
            let handle = 0x100 + self.open.len() as u64 + 1;
            self.open.push((pid, handle, title.to_vec()));
            Ok(handle)
        }
        fn draw(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<u64, Refused> {
            self.mine(pid, handle)?;
            self.drawn.push(list.to_vec());
            Ok(1)
        }
        fn access(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            if !list.is_empty() {
                wolfos_model::access_tree::Tree::check(list).map_err(|_| Refused::Invalid)?;
            }
            self.drawn.push(list.to_vec());
            Ok(())
        }
        fn notice(&mut self, pid: u64, handle: u64, text: &str) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            if self.drawn.last().is_some_and(|last| last == text.as_bytes()) {
                return Err(Refused::Later);
            }
            self.drawn.push(text.as_bytes().to_vec());
            Ok(())
        }
        fn title(&mut self, pid: u64, handle: u64, title: &[u8]) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            self.drawn.push(title.to_vec());
            Ok(())
        }
        fn size(&mut self, pid: u64, handle: u64, width: u32, height: u32) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            if width < 64 || height < 48 { return Err(Refused::Invalid); }
            self.drawn.push(vec![width as u8, height as u8]);
            Ok(())
        }
        fn most(&self) -> (u32, u32) {
            (1920, 1080)
        }
        fn clip_set(&mut self, pid: u64, handle: u64, at: usize, part: &[u8]) -> Result<u64, Refused> {
            self.mine(pid, handle)?;
            if self.drawn.is_empty() { return Err(Refused::Denied); }
            self.drawn.push(part.to_vec());
            Ok((at + part.len()) as u64)
        }
        fn clip_get(&mut self, pid: u64, handle: u64, at: usize, to: &mut [u8]) -> Result<usize, Refused> {
            self.mine(pid, handle)?;
            let text = self.drawn.last().ok_or(Refused::Denied)?.get(at..).ok_or(Refused::Invalid)?;
            let len = text.len().min(to.len());
            to[..len].copy_from_slice(&text[..len]);
            Ok(len)
        }
        fn clip_any(&mut self, pid: u64, handle: u64) -> Result<bool, Refused> {
            self.mine(pid, handle)?;
            Ok(!self.drawn.is_empty())
        }
        fn drag(&mut self, pid: u64, handle: u64, kind: carried::Kind, bytes: &[u8]) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            self.drawn.push([&[kind as u8], bytes].concat());
            Ok(())
        }
        fn dropped(&mut self, pid: u64, handle: u64, at: usize, to: &mut [u8]) -> Result<usize, Refused> {
            self.clip_get(pid, handle, at, to)
        }
        fn event(&mut self, pid: u64, handle: u64) -> Result<Option<[u8; EVENT_BYTES]>, Refused> {
            self.mine(pid, handle)?;
            Ok((!self.queue.is_empty()).then(|| self.queue.remove(0)))
        }
        fn destroy(&mut self, pid: u64, handle: u64) -> Result<(), Refused> {
            self.mine(pid, handle)?;
            self.open.retain(|w| w.1 != handle);
            Ok(())
        }
        fn image_create(&mut self, pid: u64, width: u32, height: u32) -> Result<u64, Refused> {
            if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
                return Err(Refused::Invalid);
            }
            self.images.push((pid, 0x200 + self.images.len() as u64, width, Vec::new()));
            Ok(self.images.last().unwrap().1)
        }
        fn image_write(&mut self, pid: u64, handle: u64, y: u32, rows: &[u32]) -> Result<(), Refused> {
            let image = self.images.iter_mut().find(|i| i.0 == pid && i.1 == handle).ok_or(Refused::Handle)?;
            if rows.len() as u32 % image.2 != 0 {
                return Err(Refused::Invalid);
            }
            image.3.push((y, rows.to_vec()));
            Ok(())
        }
        fn image_destroy(&mut self, pid: u64, handle: u64) -> Result<(), Refused> {
            let before = self.images.len();
            self.images.retain(|i| !(i.0 == pid && i.1 == handle));
            if self.images.len() == before { Err(Refused::Handle) } else { Ok(()) }
        }
    }

    impl Desk {
        fn mine(&self, pid: u64, handle: u64) -> Result<(), Refused> {
            self.open.iter().any(|w| w.0 == pid && w.1 == handle).then_some(()).ok_or(Refused::Handle)
        }
    }

    fn run(desk: &mut Desk, page: &mut Page, pid: u64, number: u64, args: [u64; 3], ticks: (u64, u64)) -> Answer {
        let mut list = [0u8; LIST_BYTES];
        call(pid, number, args, ticks, page, desk, &mut list)
    }

    #[test]
    fn a_window_is_made_from_a_title_in_program_memory_and_drawn_into() {
        let (mut desk, mut page) = (Desk::default(), Page([0; 4096]));
        page.0[..4].copy_from_slice(b"Demo");
        let size = (200 << 16) | 120;
        let Answer::Now(handle) = run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [size, 0x1000, 4], (0, 0)) else {
            panic!("answered now")
        };
        assert_eq!(desk.open, [(5, handle, b"Demo".to_vec())]);
        page.0[100..105].copy_from_slice(&[1, 0, 0, 0, 0xff]);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DRAW, [handle, 0x1000 + 100, 5], (0, 0)), Answer::Now(1));
        assert_eq!(desk.drawn, [vec![1, 0, 0, 0, 0xff]]);
        // A long list comes in by parts, whole.
        let long: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        page.0[1024..2024].copy_from_slice(&long);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DRAW, [handle, 0x1000 + 1024, 1000], (0, 0)), Answer::Now(1));
        assert_eq!(desk.drawn[1], long);
        // Another process, a bad address, an oversized list or title.
        assert_eq!(run(&mut desk, &mut page, 6, SYS_WIN_DRAW, [handle, 0x1000, 5], (0, 0)), Answer::Now(EBADF));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DRAW, [handle, 0x9000, 5], (0, 0)), Answer::Now(EFAULT));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DRAW, [handle, 0x1000, 4097], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [size, 0x1000, 33], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [1 << 40, 0x1000, 4], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [(10 << 16) | 10, 0x1000, 4], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DESTROY, [handle, 0, 0], (0, 0)), Answer::Now(0));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_DESTROY, [handle, 0, 0], (0, 0)), Answer::Now(EBADF));
    }

    #[test]
    fn images_are_made_written_by_whole_rows_and_given_back() {
        let (mut desk, mut page) = (Desk::default(), Page([0; 4096]));
        let Answer::Now(image) = run(&mut desk, &mut page, 5, SYS_IMAGE_CREATE, [(4 << 16) | 3, 0, 0], (0, 0)) else {
            panic!("answered now")
        };
        for (i, word) in page.0[..400 * 4].chunks_exact_mut(4).enumerate() {
            word.copy_from_slice(&(0xff00_0000 | i as u32).to_le_bytes());
        }
        // Two rows from row 1; a long write comes in by parts, whole.
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x1000 + 4, (1 << 16) | 8], (0, 0)), Answer::Now(0));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x1000, 400], (0, 0)), Answer::Now(0));
        let writes = &desk.images[0].3;
        assert_eq!(writes[0], (1, (1..9).map(|i| 0xff00_0000 | i).collect()));
        assert_eq!(writes[1].1.len(), 400);
        assert_eq!(writes[1].1[399], 0xff00_0000 | 399);
        // Another process, part of a row, too much, a bad address, bad sizes.
        assert_eq!(run(&mut desk, &mut page, 6, SYS_IMAGE_WRITE, [image, 0x1000, 4], (0, 0)), Answer::Now(EBADF));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x1000, 3], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x1000, 1025], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x1000, 0], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_WRITE, [image, 0x9000, 4], (0, 0)), Answer::Now(EFAULT));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_CREATE, [(0 << 16) | 3, 0, 0], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_CREATE, [1 << 32, 0, 0], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 6, SYS_IMAGE_DESTROY, [image, 0, 0], (0, 0)), Answer::Now(EBADF));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_DESTROY, [image, 0, 0], (0, 0)), Answer::Now(0));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_IMAGE_DESTROY, [image, 0, 0], (0, 0)), Answer::Now(EBADF));
        assert!(is_window_call(SYS_IMAGE_CREATE) && is_window_call(SYS_IMAGE_DESTROY) && !is_window_call(38));
    }

    #[test]
    fn a_window_says_what_it_is_made_of() {
        let (mut desk, mut page) = (Desk::default(), Page([0; 4096]));
        page.0[..1].copy_from_slice(b"W");
        let Answer::Now(handle) = run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [(64 << 16) | 48, 0x1000, 1], (0, 0)) else {
            panic!("answered now")
        };
        // One button, "OK".
        let list = [1, 0, 0, 0, 3, 0, 0xff, 2, 0, 0, 0, 0, 0, 0, 9, 0, 9, 0, 0, 0, b'O', b'K'];
        page.0[..list.len()].copy_from_slice(&list);
        let len = list.len() as u64;
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_ACCESS, [handle, 0x1000, len], (0, 0)), Answer::Now(0));
        assert_eq!(desk.drawn, [list.to_vec()]);
        // Another's window, a list cut short, one too long and one that is
        // not there.
        assert_eq!(run(&mut desk, &mut page, 6, SYS_WIN_ACCESS, [handle, 0x1000, len], (0, 0)), Answer::Now(EBADF));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_ACCESS, [handle, 0x1000, len - 1], (0, 0)), Answer::Now(EINVAL));
        let most = wolfos_model::access_tree::BYTES as u64;
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_ACCESS, [handle, 0x1000, most + 1], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_ACCESS, [handle, 0x9000, len], (0, 0)), Answer::Now(EFAULT));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_ACCESS, [handle, u64::MAX - 8, 300], (0, 0)), Answer::Now(EFAULT));
        assert_eq!(desk.drawn.len(), 1);
        assert!(is_window_call(SYS_WIN_NOTICE) && !is_window_call(SYS_WIN_NOTICE + 1));
        assert!(is_window_call(SYS_WIN_TITLE) && is_window_call(SYS_WIN_SIZE) && !is_window_call(SYS_WIN_SIZE + 1));
        assert!(is_window_call(SYS_WIN_ACCESS) && !is_window_call(SYS_WIN_ACCESS + 1));
    }

    #[test]
    fn an_event_wait_ends_with_an_event_or_its_timeout() {
        let (mut desk, mut page) = (Desk::default(), Page([0; 4096]));
        page.0[..1].copy_from_slice(b"W");
        let Answer::Now(handle) = run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [(64 << 16) | 48, 0x1000, 1], (0, 0)) else {
            panic!("answered now")
        };
        let record = 0x1000 + 64;
        // A poll with nothing waiting.
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, record, 0], (10, 10)), Answer::Now(0));
        // A wait goes on until its timeout.
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, record, 50], (10, 59)), Answer::Wait);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, record, 50], (10, 60)), Answer::Now(0));
        // An event ends it, written whole.
        desk.queue.push([7; EVENT_BYTES]);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, record, 50], (10, 20)), Answer::Now(1));
        assert_eq!(page.0[64..80], [7; EVENT_BYTES]);
        // A record that doesn't fit takes nothing from the queue.
        desk.queue.push([8; EVENT_BYTES]);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, 0x1000 + 2040, 0], (0, 0)), Answer::Now(EFAULT));
        assert_eq!(desk.queue.len(), 1);
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_EVENT, [handle, record, MAX_WAIT + 1], (0, 0)), Answer::Now(EINVAL));
        assert_eq!(run(&mut desk, &mut page, 6, SYS_WIN_EVENT, [handle, record, 0], (0, 0)), Answer::Now(EBADF));
        assert_eq!(run(&mut desk, &mut page, 5, 34, [0; 3], (0, 0)), Answer::Now(EINVAL));
    }

    #[test]
    fn a_notice_is_one_line_of_text_from_the_windows_owner() {
        let (mut desk, mut page) = (Desk::default(), Page([0; 4096]));
        let Answer::Now(handle) = run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [100 << 16 | 100, 0x1000, 1], (0, 0)) else { panic!() };
        let mut say = |pid: u64, text: &[u8]| {
            page.0[..text.len()].copy_from_slice(text);
            run(&mut desk, &mut page, pid, SYS_WIN_NOTICE, [handle, 0x1000, text.len() as u64], (0, 0))
        };
        assert_eq!(say(5, "Çay hazır: 3/4".as_bytes()), Answer::Now(0));
        assert_eq!(say(5, "Çay hazır: 3/4".as_bytes()), Answer::Now(EAGAIN));
        assert_eq!(say(6, b"mine"), Answer::Now(EBADF));
        // Empty, a second line, an escape, text that turns around, no text.
        for bad in [&b""[..], b"  ", b"one\ntwo", b"\x1b[2J", "a\u{202e}b".as_bytes(), b"\xff\xfe", &[b'x'; NOTICE_BYTES + 1]] {
            assert_eq!(say(5, bad), Answer::Now(EINVAL), "{bad:?}");
        }
        assert_eq!(say(5, &[b'x'; NOTICE_BYTES]), Answer::Now(0));
        assert_eq!(run(&mut desk, &mut page, 5, SYS_WIN_NOTICE, [handle, u64::MAX - 8, 9], (0, 0)), Answer::Now(EFAULT));
    }

    #[test]
    fn the_clipboards_text_goes_both_ways_in_parts() {
        let (mut desk, mut page) = (Desk::default(), Page([b'x'; 4096]));
        page.0[1024..1624].fill(b'y');
        let mut list = std::vec![0u8; LIST_BYTES];
        let mut now = |desk: &mut Desk, pid, number, args| match call(pid, number, args, (0, 0), &mut page, desk, &mut list) {
            Answer::Now(value) => value,
            Answer::Wait => panic!("neither waits"),
        };
        let handle = now(&mut desk, 5, SYS_WIN_CREATE, [(64 << 16) | 48, 0x1000, 1]);
        assert_eq!(now(&mut desk, 5, SYS_CLIP_SET, [handle, 0x1000, 4]), EACCES);
        assert_eq!(now(&mut desk, 5, SYS_CLIP_GET, [handle, 0x1000, 4]), EACCES);
        assert_eq!(now(&mut desk, 5, SYS_CLIP_GET, [handle, 0, 0]), 0);
        desk.drawn.push(vec![]);
        // From 7 on, 600 bytes of it.
        assert_eq!(now(&mut desk, 5, SYS_CLIP_SET, [handle, 0x1400, 7 << 32 | 600]), 607);
        assert_eq!(desk.drawn.last(), Some(&vec![b'y'; 600]));
        assert_eq!(now(&mut desk, 5, SYS_CLIP_GET, [handle, 0, 0]), 1);
        assert_eq!(now(&mut desk, 5, SYS_CLIP_GET, [handle, 0x1000, 5 << 32 | 4096]), 595);
        assert_eq!(now(&mut desk, 5, SYS_CLIP_GET, [handle, 0x1000, 600 << 32 | 9]), 0);
        for (number, args, answer) in [
            (SYS_CLIP_SET, [handle, 0x1000, 4097], EINVAL),
            (SYS_CLIP_SET, [handle, 0, 4], EFAULT),
            (SYS_CLIP_GET, [handle, 0x1000, 0], EINVAL),
            (SYS_CLIP_GET, [handle, 0x1000, 4097], EINVAL),
            (SYS_CLIP_GET, [handle, 0x1000, 601 << 32 | 9], EINVAL),
            // Only the first half of the page can be written.
            (SYS_CLIP_GET, [handle, 0x1700, 600], EFAULT),
            (SYS_CLIP_GET, [handle, u64::MAX - 8, 600], EFAULT),
            (SYS_CLIP_GET, [handle + 1, 0x1000, 9], EBADF),
            (SYS_CLIP_SET, [handle + 1, 0x1000, 9], EBADF),
        ] {
            assert_eq!(now(&mut desk, 5, number, args), answer, "{number} {args:x?}");
        }
        assert_eq!(now(&mut desk, 6, SYS_CLIP_GET, [handle, 0, 0]), EBADF);
        assert_eq!((page.0[594], page.0[595], list.iter().all(|&b| b == 0)), (b'y', b'x', true));
    }

    #[test]
    fn what_is_dragged_comes_from_a_window_and_goes_to_one() {
        let (mut desk, mut page) = (Desk::default(), Page([b'x'; 4096]));
        page.0[1024..1624].fill(b'y');
        let mut list = std::vec![7u8; LIST_BYTES];
        let mut now = |desk: &mut Desk, pid, number, args| match call(pid, number, args, (0, 0), &mut page, desk, &mut list) {
            Answer::Now(value) => value,
            Answer::Wait => panic!("neither waits"),
        };
        let handle = now(&mut desk, 5, SYS_WIN_CREATE, [(64 << 16) | 48, 0x1000, 1]);
        const FILES: u64 = 1 << 32;
        // Text, files, and no more of it.
        assert_eq!(now(&mut desk, 5, SYS_DRAG, [handle, 0x1400, 600]), 0);
        assert_eq!(desk.drawn.last(), Some(&[&[0][..], &[b'y'; 600]].concat()));
        assert_eq!(now(&mut desk, 5, SYS_DROPPED, [handle, 0x1000, 1 << 32 | 4096]), 600);
        assert_eq!(now(&mut desk, 5, SYS_DRAG, [handle, 0x1400, FILES | 3]), 0);
        assert_eq!(desk.drawn.last(), Some(&vec![1, b'y', b'y', b'y']));
        assert_eq!(now(&mut desk, 5, SYS_DRAG, [handle, 0, 0]), 0);
        assert_eq!(desk.drawn.last(), Some(&vec![0]));
        let before = desk.drawn.len();
        for (number, args, answer) in [
            (SYS_DRAG, [handle, 0x1000, 4097], EINVAL),
            (SYS_DRAG, [handle, 0x1000, 2 << 32 | 1], EINVAL),
            (SYS_DRAG, [handle, 0x1000, u64::MAX], EINVAL),
            (SYS_DRAG, [handle, 0, 4], EFAULT),
            (SYS_DRAG, [handle + 1, 0x1000, 9], EBADF),
            (SYS_DROPPED, [handle, 0x1000, 0], EINVAL),
            (SYS_DROPPED, [handle, 0x1000, 4097], EINVAL),
            (SYS_DROPPED, [handle, u64::MAX, 1], EFAULT),
            (SYS_DROPPED, [handle + 1, 0x1000, 9], EBADF),
        ] {
            assert_eq!(now(&mut desk, 5, number, args), answer, "{number} {args:x?}");
        }
        assert_eq!(now(&mut desk, 6, SYS_DROPPED, [handle, 0x1000, 9]), EBADF);
        assert_eq!(desk.drawn.len(), before);
        assert_eq!((page.0[599], page.0[600], list.iter().all(|&b| b == 0)), (b'y', b'x', false));
        assert!(list[..600].iter().all(|&b| b == 0), "none of it stays in the kernel");
    }

    #[test]
    fn a_window_takes_another_title_and_size() {
        let (mut desk, mut page) = (Desk::default(), Page([b'x'; 4096]));
        let Answer::Now(handle) = run(&mut desk, &mut page, 5, SYS_WIN_CREATE, [(64 << 16) | 48, 0x1000, 1], (0, 0)) else { panic!() };
        let mut now = |pid, number, args| match run(&mut desk, &mut page, pid, number, args, (0, 0)) {
            Answer::Now(value) => value,
            Answer::Wait => panic!("neither waits"),
        };
        assert_eq!(now(5, SYS_WIN_TITLE, [handle, 0x1000, 32]), 0);
        assert_eq!(now(5, SYS_WIN_SIZE, [handle, 100 << 16 | 70, 0]), 0);
        for len in [0, 33, u64::MAX] {
            assert_eq!(now(5, SYS_WIN_TITLE, [handle, 0x1000, len]), EINVAL);
        }
        assert_eq!(now(5, SYS_WIN_TITLE, [handle, 0, 4]), EFAULT);
        for args in [[handle, 1 << 32 | 100 << 16 | 70, 0], [handle, 100 << 16 | 70, 1], [handle, 9 << 16 | 70, 0]] {
            assert_eq!(now(5, SYS_WIN_SIZE, args), EINVAL);
        }
        assert_eq!((now(5, SYS_WIN_MOST, [0; 3]), now(5, SYS_WIN_MOST, [handle, 0, 0])), (1920 << 16 | 1080, EINVAL));
        assert!(is_window_call(SYS_WIN_MOST) && !is_window_call(SYS_WIN_MOST - 1) && !is_window_call(SYS_WIN_MOST + 1));
        assert_eq!(now(6, SYS_WIN_TITLE, [handle, 0x1000, 4]), EBADF);
        assert_eq!(now(6, SYS_WIN_SIZE, [handle, 100 << 16 | 70, 0]), EBADF);
        assert_eq!(desk.drawn, [vec![b'x'; 32], vec![100, 70]]);
    }
}
