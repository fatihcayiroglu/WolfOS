//! A program on the other side of the connection.

use alloc::{rc::Rc, string::ToString, vec};
use core::cell::RefCell;

use super::*;
use picture::Picture;

type Bytes = Rc<RefCell<Vec<u8>>>;

#[derive(Default)]
struct Shown {
    title: String,
    picture: Picture,
    events: VecDeque<Event>,
}
/// What the desktop has: windows by their number.
#[derive(Default)]
struct Screen {
    windows: BTreeMap<u32, Shown>,
    opened: u32,
    clipboard: String,
    /// What was dragged out of a window, and what was let go over one.
    dragged: Vec<(u32, bool, String)>,
    dropped: Option<(u32, bool, String)>,
    /// No size but this.
    only: Option<(i32, i32)>,
}
#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Screen>>);
struct Window(u32, Rc<RefCell<Screen>>);
impl Drop for Window {
    fn drop(&mut self) {
        self.1.borrow_mut().windows.remove(&self.0);
    }
}

impl Desk for Fake {
    type File = Bytes;
    type Window = Window;
    type Reader = Bytes;

    fn screen(&self) -> (i32, i32) {
        (1024, 768)
    }
    fn size_of(&self, file: &Bytes) -> u64 {
        file.borrow().len() as u64
    }
    fn read(&self, file: &Bytes, at: u64, to: &mut [u8]) -> bool {
        let bytes = file.borrow();
        let Some(from) = bytes.get(at as usize..at as usize + to.len()) else { return false };
        to.copy_from_slice(from);
        true
    }
    fn file(&mut self, bytes: Vec<u8>) -> Bytes {
        Rc::new(RefCell::new(bytes))
    }
    fn pipe(&mut self) -> (Bytes, Bytes) {
        let pipe = Bytes::default();
        (pipe.clone(), pipe)
    }
    fn pull(&mut self, from: &mut Bytes, to: &mut Vec<u8>) -> bool {
        let whole = Rc::strong_count(from) == 1;
        to.append(&mut from.borrow_mut());
        whole
    }
    fn push(&mut self, to: &Bytes, bytes: &[u8]) -> Option<usize> {
        // A little at a time.
        let count = bytes.len().min(3);
        to.borrow_mut().extend(&bytes[..count]);
        Some(count)
    }
    fn open(&mut self, title: &str, size: (i32, i32)) -> Option<Window> {
        let mut screen = self.0.borrow_mut();
        if screen.windows.len() == 4 {
            return None;
        }
        screen.opened += 1;
        let id = screen.opened;
        screen.windows.insert(id, Shown { title: title.into(), picture: Picture::new(size.0, size.1).unwrap(), events: VecDeque::new() });
        Some(Window(id, self.0.clone()))
    }
    fn title(&mut self, window: &Window, title: &str) {
        self.0.borrow_mut().windows.get_mut(&window.0).unwrap().title = title.into();
    }
    fn resize(&mut self, window: &Window, size: (i32, i32)) {
        let mut screen = self.0.borrow_mut();
        let size = screen.only.unwrap_or(size);
        let window = screen.windows.get_mut(&window.0).unwrap();
        window.picture = Picture::new(size.0, size.1).unwrap();
        window.events.push_back(Event::Size(size.0, size.1));
    }
    fn plain(&mut self, window: &Window, place: &Place, colour: u32) {
        self.0.borrow_mut().windows.get_mut(&window.0).unwrap().picture.fill(place, colour);
    }
    fn pixels(&mut self, window: &Window, place: &Place, pixels: &[u32]) {
        let mut screen = self.0.borrow_mut();
        let picture = &mut screen.windows.get_mut(&window.0).unwrap().picture;
        // It may have become smaller since; what is outside is not seen.
        if place.common(&picture.whole()) != *place {
            return;
        }
        for (y, row) in (place.top..place.bottom).zip(pixels.chunks(place.width() as usize)) {
            picture.row_mut(y, place.left, place.right).copy_from_slice(row);
        }
    }
    fn show(&mut self, _: &Window) {}
    fn event(&mut self, window: &Window) -> Option<Event> {
        self.0.borrow_mut().windows.get_mut(&window.0).unwrap().events.pop_front()
    }
    fn copy(&mut self, _: &Window, text: &str) {
        self.0.borrow_mut().clipboard = text.into();
    }
    fn paste(&mut self, _: &Window) -> Option<String> {
        Some(self.0.borrow().clipboard.clone())
    }
    fn drag(&mut self, window: &Window, files: bool, text: &str) {
        self.0.borrow_mut().dragged.push((window.0, files, text.into()));
    }
    fn dropped(&mut self, window: &Window, files: bool) -> Option<String> {
        self.0.borrow().dropped.as_ref().filter(|dropped| (dropped.0, dropped.1) == (window.0, files)).map(|dropped| dropped.2.clone())
    }
}

/// What came: object, number, words.
type Told = (u32, u16, Vec<u8>);

struct Program {
    server: Server<Fake>,
    screen: Rc<RefCell<Screen>>,
    now: u32,
    files: Vec<Bytes>,
}

// The numbers the program gives its objects.
const REGISTRY: u32 = 2;
const COMPOSITOR: u32 = 3;
const SUBCOMPOSITOR: u32 = 4;
const SHM: u32 = 5;
const SEAT: u32 = 6;
const BASE: u32 = 8;
const DATA: u32 = 10;
const FRAMES: u32 = 11;
const POINTER: u32 = 12;
const KEYBOARD: u32 = 13;
const DEVICE: u32 = 14;

impl Program {
    fn new() -> Self {
        let screen = Rc::new(RefCell::new(Screen::default()));
        let mut this = Self { server: Server::new(Fake(screen.clone())), screen, now: 1000, files: Vec::new() };
        this.say(1, 1, |m| m.number(REGISTRY));
        let told = this.hear();
        assert_eq!(told.len(), GLOBALS.len());
        for (n, (name, version)) in GLOBALS.into_iter().enumerate() {
            let n = n as u32;
            this.say(REGISTRY, 0, |m| m.number(n + 1).text(name).number(version).number(n + 3));
        }
        this.say(SEAT, 0, |m| m.number(POINTER));
        this.say(SEAT, 1, |m| m.number(KEYBOARD));
        this.say(DATA, 1, |m| m.number(DEVICE).number(SEAT));
        this.hear();
        this
    }
    fn say(&mut self, object: u32, code: u16, with: impl FnOnce(Message) -> Message) {
        self.say_with(object, code, with, None);
    }
    fn say_with(&mut self, object: u32, code: u16, with: impl FnOnce(Message) -> Message, file: Option<Bytes>) {
        let mut out = Output::<()>::default();
        out.put(with(Message::new(object, code)));
        self.server.receive(&out.first().unwrap().0, file);
    }
    fn turn(&mut self) {
        self.now += 20;
        self.server.turn(self.now);
    }
    /// All it was told since.
    fn hear(&mut self) -> Vec<Told> {
        let mut input = Input::default();
        while let Some((bytes, files)) = self.server.output.first() {
            input.put(bytes);
            self.files.extend(files.iter().cloned());
            let count = bytes.len();
            self.server.output.sent(count);
        }
        core::iter::from_fn(|| input.next().unwrap()).collect()
    }
    fn is_fine(&mut self) {
        let told = self.hear();
        assert!(!self.server.is_over(), "{:?}", told.iter().find(|t| t.0 == 1).map(|t| String::from_utf8_lossy(&t.2).to_string()));
    }
    /// A pool with one picture of one colour: the pool's number and one more.
    fn picture(&mut self, id: u32, (width, height): (i32, i32), colour: u32) -> Bytes {
        let bytes: Vec<u8> = (0..width * height).flat_map(|_| colour.to_le_bytes()).collect();
        let file = Rc::new(RefCell::new(bytes));
        self.say_with(SHM, 0, |m| m.number(id).signed(width * height * 4), Some(file.clone()));
        self.say(id, 0, |m| m.number(id + 1).signed(0).signed(width).signed(height).signed(width * 4).number(0));
        file
    }
    /// A surface with a window: its number, then its xdg_surface and toplevel.
    fn window(&mut self, id: u32, size: (i32, i32), colour: u32) {
        self.say(COMPOSITOR, 0, |m| m.number(id));
        self.say(BASE, 2, |m| m.number(id + 1).number(id));
        self.say(id + 1, 1, |m| m.number(id + 2));
        self.say(id + 2, 2, |m| m.text("Wolf"));
        self.say(id, 6, |m| m);
        let told = self.hear();
        assert!(told.iter().any(|t| (t.0, t.1) == (id + 2, 0)) && told.last().is_some_and(|t| (t.0, t.1) == (id + 1, 0)), "{told:?}");
        self.say(id + 1, 4, |m| m.number(1));
        self.picture(id + 3, size, colour);
        self.show(id, id + 4, size);
    }
    fn show(&mut self, surface: u32, picture: u32, size: (i32, i32)) {
        self.say(surface, 1, |m| m.number(picture).signed(0).signed(0));
        self.say(surface, 2, |m| m.signed(0).signed(0).signed(size.0).signed(size.1));
        self.say(surface, 6, |m| m);
    }
    fn person(&mut self, window: u32, event: Event) {
        self.screen.borrow_mut().windows.get_mut(&window).unwrap().events.push_back(event);
    }
    fn pixel(&self, window: u32, x: i32, y: i32) -> u32 {
        let screen = self.screen.borrow();
        let picture = &screen.windows[&window].picture;
        picture.pixels[(y * picture.width + x) as usize]
    }
    fn numbers(told: &[Told], object: u32, code: u16) -> Vec<Vec<u32>> {
        told.iter().filter(|t| (t.0, t.1) == (object, code)).map(|t| t.2.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()).collect()
    }
}

const RED: u32 = 0xffff_0000;
const BLUE: u32 = 0xff00_00ff;

#[test]
fn a_window_shows_the_programs_picture() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.say(100, 3, |m| m.number(150));
    program.say(100, 6, |m| m);
    program.turn();
    let told = program.hear();
    // The picture is given back, the callback is told and gone.
    assert_eq!(Program::numbers(&told, 104, 0).len(), 1);
    assert_eq!(Program::numbers(&told, 150, 0), [[program.now]]);
    assert_eq!(Program::numbers(&told, 1, 1), [[150]]);
    {
        let screen = program.screen.borrow();
        let shown = &screen.windows[&1];
        assert_eq!((shown.title.as_str(), shown.picture.width, shown.picture.height), ("Wolf", 200, 100));
        assert!(shown.picture.pixels.iter().all(|&p| p == RED));
    }
    // Only what it says is new is looked at.
    let file = program.picture(110, (200, 100), BLUE);
    program.say(100, 1, |m| m.number(111).signed(0).signed(0));
    program.say(100, 9, |m| m.signed(50).signed(0).signed(10).signed(10));
    program.say(100, 6, |m| m);
    file.borrow_mut().fill(0);
    program.turn();
    assert_eq!([program.pixel(1, 49, 0), program.pixel(1, 50, 9), program.pixel(1, 60, 9), program.pixel(1, 50, 10)], [RED, BLUE, RED, RED]);
    // Without a picture there is no window.
    program.say(100, 1, |m| m.number(0).signed(0).signed(0));
    program.say(100, 6, |m| m);
    assert!(program.screen.borrow().windows.is_empty());
    program.is_fine();
}

#[test]
fn the_shadow_a_program_draws_is_not_part_of_its_window() {
    let mut program = Program::new();
    program.say(COMPOSITOR, 0, |m| m.number(100));
    program.say(BASE, 2, |m| m.number(101).number(100));
    program.say(101, 1, |m| m.number(102));
    program.say(101, 3, |m| m.signed(10).signed(20).signed(100).signed(60));
    program.say(100, 6, |m| m);
    program.picture(103, (120, 100), RED);
    program.show(100, 104, (120, 100));
    program.turn();
    program.hear();
    assert_eq!(program.screen.borrow().windows[&1].picture.whole(), Place::new(0, 0, 100, 60));
    program.person(1, Event::Pointer(5, 6));
    program.turn();
    let told = program.hear();
    let entered = Program::numbers(&told, POINTER, 0);
    assert_eq!(entered[0][1..], [100, 15 * 256, 26 * 256]);
}

#[test]
fn a_window_of_another_size_is_told_and_drawn_again() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.turn();
    program.hear();
    // The person draws its corner.
    program.screen.borrow_mut().windows.get_mut(&1).unwrap().picture = Picture::new(300, 150).unwrap();
    program.person(1, Event::Size(300, 150));
    program.turn();
    let told = program.hear();
    assert_eq!(Program::numbers(&told, 102, 0)[0][..2], [300, 150]);
    let serial = Program::numbers(&told, 101, 0)[0][0];
    // Until the program knows, what it shows is not its answer.
    program.show(100, 104, (200, 100));
    program.turn();
    assert_eq!(program.screen.borrow().windows[&1].picture.width, 300);
    assert_eq!([program.pixel(1, 199, 99), program.pixel(1, 200, 99)], [RED, 0xff00_0000]);
    program.say(101, 4, |m| m.number(serial));
    // It stays as it was, which is its right.
    program.show(100, 104, (200, 100));
    program.turn();
    assert_eq!(program.screen.borrow().windows[&1].picture.width, 200);
    program.turn();
    assert_eq!(program.pixel(1, 199, 99), RED);
    // A desktop that has no such size does not end in asking for ever.
    program.screen.borrow_mut().only = Some((250, 120));
    program.picture(110, (210, 100), BLUE);
    for _ in 0..10 {
        program.show(100, 111, (210, 100));
        program.turn();
        for serial in Program::numbers(&program.hear(), 101, 0) {
            program.say(101, 4, |m| m.number(serial[0]));
        }
    }
    assert_eq!(program.hear().len(), 0);
    program.show(100, 111, (210, 100));
    program.turn();
    assert_eq!(program.pixel(1, 209, 99), BLUE);
    assert_eq!(Program::numbers(&program.hear(), 102, 0).len(), 0);
    program.is_fine();
}

#[test]
fn a_surface_in_another_changes_with_it() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.say(COMPOSITOR, 0, |m| m.number(120));
    program.say(SUBCOMPOSITOR, 1, |m| m.number(121).number(120).number(100));
    program.say(121, 1, |m| m.signed(190).signed(90));
    program.picture(122, (50, 50), BLUE);
    program.show(120, 123, (50, 50));
    program.turn();
    assert_eq!(program.pixel(1, 195, 95), RED);
    assert_eq!(Program::numbers(&program.hear(), 123, 0).len(), 0, "it is still needed");
    program.say(100, 6, |m| m);
    program.turn();
    assert_eq!(Program::numbers(&program.hear(), 123, 0).len(), 1);
    // The window grew with it.
    assert_eq!(program.screen.borrow().windows[&1].picture.whole(), Place::new(0, 0, 240, 140));
    assert_eq!([program.pixel(1, 195, 95), program.pixel(1, 189, 95), program.pixel(1, 239, 139)], [BLUE, RED, BLUE]);
    // Below its parent; then on its own.
    program.say(121, 3, |m| m.number(100));
    program.say(100, 6, |m| m);
    program.turn();
    assert_eq!([program.pixel(1, 195, 95), program.pixel(1, 205, 95)], [RED, BLUE]);
    program.say(121, 5, |m| m);
    program.picture(130, (50, 50), RED);
    program.show(120, 131, (50, 50));
    program.turn();
    assert_eq!(program.pixel(1, 205, 95), RED);
    program.say(120, 0, |m| m);
    program.turn();
    assert_eq!(program.pixel(1, 205, 95), 0xff00_0000);
    program.is_fine();
}

#[test]
fn surfaces_do_not_lie_in_themselves() {
    let mut program = Program::new();
    for id in 100..100 + DEEP as u32 + 4 {
        program.say(COMPOSITOR, 0, |m| m.number(id));
    }
    program.say(SUBCOMPOSITOR, 1, |m| m.number(200).number(101).number(100));
    program.say(SUBCOMPOSITOR, 1, |m| m.number(201).number(102).number(101));
    program.is_fine();
    program.say(SUBCOMPOSITOR, 1, |m| m.number(202).number(100).number(102));
    assert!(program.server.is_over());
}

#[test]
fn a_menu_lies_over_its_window_and_goes_with_the_keyboard() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.person(1, Event::Focus(true, 0));
    program.turn();
    program.hear();
    program.say(COMPOSITOR, 0, |m| m.number(120));
    program.say(BASE, 2, |m| m.number(121).number(120));
    program.say(BASE, 1, |m| m.number(122));
    program.say(122, 1, |m| m.signed(80).signed(60));
    program.say(122, 2, |m| m.signed(150).signed(10).signed(20).signed(20));
    // Below on the left, growing right and down; it slides.
    program.say(122, 3, |m| m.number(6));
    program.say(122, 4, |m| m.number(8));
    program.say(122, 5, |m| m.number(3));
    program.say(121, 2, |m| m.number(123).number(101).number(122));
    program.say(123, 1, |m| m.number(SEAT).number(1));
    program.say(120, 6, |m| m);
    let told = program.hear();
    assert_eq!(Program::numbers(&told, 123, 0), [[120, 30, 80, 60]]);
    program.picture(130, (80, 60), BLUE);
    program.show(120, 131, (80, 60));
    program.turn();
    assert_eq!([program.pixel(1, 119, 40), program.pixel(1, 120, 30), program.pixel(1, 199, 89), program.pixel(1, 199, 90)], [RED, BLUE, BLUE, RED]);
    let told = program.hear();
    assert_eq!(Program::numbers(&told, KEYBOARD, 1)[0][1], 120);
    program.person(1, Event::Pointer(130, 35));
    program.turn();
    assert_eq!(Program::numbers(&program.hear(), POINTER, 0)[0][1..], [120, 10 * 256, 5 * 256]);
    // Another window has the person's attention.
    program.person(1, Event::Focus(false, 0));
    program.turn();
    let told = program.hear();
    assert_eq!(Program::numbers(&told, 123, 1).len(), 1);
    program.person(1, Event::Focus(true, 0));
    program.person(1, Event::Pointer(130, 35));
    program.turn();
    program.hear();
    program.say(123, 0, |m| m);
    program.say(121, 0, |m| m);
    program.say(120, 0, |m| m);
    program.turn();
    assert_eq!(program.pixel(1, 130, 40), RED);
    // What was below it has the pointer now, without its being moved.
    assert_eq!(Program::numbers(&program.hear(), POINTER, 0)[0][1..], [100, 130 * 256, 35 * 256]);
    program.is_fine();
}

fn key(key: u16, down: bool, text: &str) -> Event {
    key_with(key, down, 0, text)
}
fn key_with(key: u16, down: bool, held: u8, text: &str) -> Event {
    let mut bytes = [0; 4];
    bytes[..text.len()].copy_from_slice(text.as_bytes());
    Event::Key { key, down, text: bytes, length: text.len() as u8, held }
}

#[test]
fn keys_and_buttons_are_told() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.person(1, Event::Focus(true, 0));
    program.person(1, key(4, true, "a"));
    // Held: the program repeats it itself.
    program.person(1, key(4, true, "a"));
    program.person(1, key(4, false, ""));
    program.turn();
    let told = program.hear();
    assert_eq!(Program::numbers(&told, KEYBOARD, 1)[0][1..], [100, 0]);
    let keys: Vec<_> = Program::numbers(&told, KEYBOARD, 3).into_iter().map(|k| (k[2], k[3])).collect();
    assert_eq!(keys, [(30, 1), (30, 0)]);
    // One that writes something else brings a map, before it is told.
    program.files.clear();
    program.person(1, key(0x0c, true, "ı"));
    program.turn();
    let told = program.hear();
    let codes: Vec<u16> = told.iter().filter(|t| t.0 == KEYBOARD).map(|t| t.1).collect();
    assert_eq!(codes, [0, 3, 4]);
    let map = String::from_utf8(program.files[0].borrow().clone()).unwrap();
    assert_eq!(Program::numbers(&told, KEYBOARD, 0), [[1, map.len() as u32]]);
    assert!(map.contains("U0131"));

    program.person(1, Event::Button { button: 0, down: true, at: (10, 20) });
    // Held, it stays with the window.
    program.person(1, Event::Pointer(-5, 300));
    program.person(1, Event::Button { button: 0, down: false, at: (-5, 300) });
    program.person(1, Event::Wheel { steps: 2, at: (10, 20) });
    program.turn();
    let told = program.hear();
    let codes: Vec<u16> = told.iter().filter(|t| t.0 == POINTER).map(|t| t.1).collect();
    // enter, button, motion, button, leave, enter, wheel; each with its frame.
    assert_eq!(codes, [0, 5, 3, 5, 2, 5, 3, 5, 1, 5, 0, 5, 6, 8, 4, 5]);
    assert_eq!(Program::numbers(&told, POINTER, 3)[0][2..], [0x110, 1]);
    assert_eq!(Program::numbers(&told, POINTER, 2)[0][1..], [-5 * 256, 300 * 256].map(|n: i32| n as u32));
    assert_eq!(Program::numbers(&told, POINTER, 4)[0][1..], [0, 20 * 256]);
    program.person(1, Event::Close);
    program.turn();
    assert_eq!(Program::numbers(&program.hear(), 102, 1).len(), 1);
    program.is_fine();
}

/// A key is pressed while the window that had the keyboard goes: Ctrl was told
/// to that one, and is held all the same.
#[test]
fn what_is_held_goes_with_the_keyboard() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.person(1, Event::Focus(true, 0));
    program.person(1, key_with(0xe0, true, 1, ""));
    program.turn();
    program.person(1, Event::Focus(false, 1));
    program.turn();
    program.hear();
    program.files.clear();
    program.person(1, key_with(0x10, true, 1, ""));
    program.turn();
    let told = program.hear();
    // It has the keyboard again, with Ctrl; M still writes an M.
    assert_eq!(told.iter().filter(|t| t.0 == KEYBOARD).map(|t| t.1).collect::<Vec<u16>>(), [1, 4, 3]);
    assert_eq!(Program::numbers(&told, KEYBOARD, 4)[0][1], keys::held::CONTROL);
    program.hear();
    program.person(1, key_with(0xe0, false, 0, ""));
    program.turn();
    // It went down elsewhere, so its end is no key's here; but it is held no more.
    let told = program.hear();
    assert_eq!(told.iter().filter(|t| t.0 == KEYBOARD).map(|t| t.1).collect::<Vec<u16>>(), [4]);
    assert_eq!(Program::numbers(&told, KEYBOARD, 4)[0][1], 0);
    program.is_fine();
}

#[test]
fn a_text_goes_to_the_clipboard_and_comes_from_it() {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.person(1, Event::Focus(true, 0));
    program.turn();
    program.hear();
    program.files.clear();
    program.say(DATA, 0, |m| m.number(140));
    program.say(140, 0, |m| m.text("text/html"));
    program.say(140, 0, |m| m.text("text/plain;charset=utf-8"));
    program.say(DEVICE, 1, |m| m.number(140).number(1));
    let told = program.hear();
    assert_eq!(told.iter().filter(|t| (t.0, t.1) == (140, 1)).count(), 1);
    program.files[0].borrow_mut().extend("Kurt ".bytes());
    program.turn();
    assert_eq!(program.screen.borrow().clipboard, "");
    program.files[0].borrow_mut().extend("ulur".bytes());
    program.files.clear();
    program.turn();
    assert_eq!(program.screen.borrow().clipboard, "Kurt ulur");

    program.screen.borrow_mut().clipboard = "from elsewhere".into();
    program.person(1, key_with(0xe0, true, 1, ""));
    program.person(1, key_with(0x19, true, 1, ""));
    program.turn();
    let told = program.hear();
    let offer = Program::numbers(&told, DEVICE, 5)[0][0];
    assert_eq!(told.iter().filter(|t| (t.0, t.1) == (offer, 0)).count(), TEXTS.len());
    let file = Bytes::default();
    program.say_with(offer, 1, |m| m.text("text/plain"), Some(file.clone()));
    for _ in 0..10 {
        program.turn();
    }
    assert_eq!(file.borrow()[..], *b"from elsewhere");
    assert_eq!(Rc::strong_count(&file), 1);
    program.is_fine();
}

#[test]
fn what_is_wrong_is_told_and_ends_it() {
    type Say = fn(&mut Program);
    let wrong: [Say; 10] = [
        |p| p.say(77, 0, |m| m),
        |p| p.say(SHM, 0, |m| m.number(100).signed(4096)),
        |p| p.say_with(SHM, 0, |m| m.number(100).signed(4096), Some(Bytes::default())),
        |p| p.say(COMPOSITOR, 0, |m| m.number(OWN)),
        |p| p.say(COMPOSITOR, 0, |m| m),
        |p| p.say(COMPOSITOR, 0, |m| m.number(SHM)),
        |p| p.say(REGISTRY, 0, |m| m.number(1).text("wl_shm").number(1).number(100)),
        |p| {
            p.picture(100, (10, 10), 0);
            p.say(100, 0, |m| m.number(105).signed(4).signed(10).signed(10).signed(40).number(0));
        },
        |p| {
            p.picture(100, (10, 10), 0);
            p.say(100, 0, |m| m.number(105).signed(0).signed(1 << 30).signed(1 << 30).signed(4).number(0));
        },
        // A picture before it was asked how large.
        |p| {
            p.say(COMPOSITOR, 0, |m| m.number(100));
            p.say(BASE, 2, |m| m.number(101).number(100));
            p.say(101, 1, |m| m.number(102));
            p.picture(103, (10, 10), 0);
            p.show(100, 104, (10, 10));
        },
    ];
    for (n, say) in wrong.into_iter().enumerate() {
        let mut program = Program::new();
        say(&mut program);
        assert!(program.server.is_over(), "{n}");
        assert_eq!(program.hear().iter().filter(|t| (t.0, t.1) == (1, 0)).count(), 1, "{n}");
        program.turn();
        assert_eq!(program.hear().len(), 0);
    }
    // A pool that was cut off afterwards.
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    let file = program.picture(110, (200, 100), BLUE);
    file.borrow_mut().truncate(100);
    program.show(100, 111, (200, 100));
    assert!(program.server.is_over());
}

#[test]
fn there_are_only_so_many_windows() {
    let mut program = Program::new();
    for n in 0..5 {
        program.window(100 + n * 10, (100, 100), RED);
    }
    program.turn();
    assert_eq!(program.screen.borrow().windows.len(), 4);
    assert_eq!(Program::numbers(&program.hear(), 142, 1).len(), 1);
    program.is_fine();
}

/// A window in which a button is held, and what is dragged from there: a text, with a picture.
fn dragging() -> Program {
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.person(1, Event::Focus(true, 0));
    program.person(1, Event::Button { button: 0, down: true, at: (20, 30) });
    program.say(DATA, 0, |m| m.number(140));
    program.say(140, 0, |m| m.text("text/plain"));
    program.say(140, 2, |m| m.number(3));
    program.say(COMPOSITOR, 0, |m| m.number(120));
    program.turn();
    program.hear();
    program.say(DEVICE, 0, |m| m.number(140).number(100).number(120).number(1));
    program.picture(121, (10, 10), BLUE);
    program.say(120, 1, |m| m.number(122).signed(-2).signed(-3));
    program.say(120, 2, |m| m.signed(0).signed(0).signed(10).signed(10));
    program.say(120, 6, |m| m);
    program
}
fn codes(told: &[Told], object: u32) -> Vec<u16> {
    told.iter().filter(|t| t.0 == object).map(|t| t.1).collect()
}

#[test]
fn what_is_dragged_is_asked_for_where_it_is_dropped() {
    let mut program = dragging();
    program.turn();
    let told = program.hear();
    // The pointer leaves, and what is dragged enters where it began.
    assert_eq!(codes(&told, POINTER), [1, 5]);
    assert_eq!(codes(&told, DEVICE), [0, 1]);
    let entered = Program::numbers(&told, DEVICE, 1)[0].clone();
    let offer = entered[4];
    assert_eq!(entered[1..4], [100, 20 * 256, 30 * 256]);
    assert_eq!(codes(&told, offer), [0, 1]);
    assert_eq!(Program::numbers(&told, offer, 1), [[3]]);
    // Its picture is beside the pointer and goes with it.
    assert_eq!([program.pixel(1, 18, 27), program.pixel(1, 27, 36), program.pixel(1, 28, 30)], [BLUE, BLUE, RED]);
    program.person(1, Event::Pointer(120, 50));
    program.turn();
    assert_eq!([program.pixel(1, 18, 27), program.pixel(1, 118, 47)], [RED, BLUE]);
    let told = program.hear();
    assert_eq!(Program::numbers(&told, DEVICE, 3)[0][1..], [120 * 256, 50 * 256]);
    assert!(codes(&told, POINTER).is_empty());

    // It can be had, moved best; with Ctrl it is copied.
    program.say(offer, 4, |m| m.number(3).number(2));
    program.say(offer, 0, |m| m.number(1).text("text/plain"));
    let told = program.hear();
    assert_eq!((Program::numbers(&told, 140, 5), Program::numbers(&told, offer, 2)), (vec![vec![2]], vec![vec![2]]));
    assert_eq!(codes(&told, 140), [5, 0]);
    program.person(1, key_with(0xe0, true, 1, ""));
    program.turn();
    assert_eq!(Program::numbers(&program.hear(), 140, 5), [[1]]);
    program.person(1, key_with(0xe0, false, 0, ""));
    program.person(1, Event::Button { button: 0, down: false, at: (121, 50) });
    program.turn();
    let told = program.hear();
    assert_eq!((codes(&told, DEVICE), codes(&told, 140)), (vec![3, 4], vec![5, 3]));
    // The pointer is back, without its picture.
    assert_eq!(codes(&told, POINTER), [0, 5]);
    assert_eq!(program.pixel(1, 122, 50), RED);

    // The program gives it to itself.
    let file = Bytes::default();
    program.files.clear();
    program.say_with(offer, 1, |m| m.text("text/plain"), Some(file.clone()));
    assert_eq!(codes(&program.hear(), 140), [1]);
    assert!(Rc::ptr_eq(&program.files[0], &file));
    program.say(offer, 3, |m| m);
    program.say(offer, 2, |m| m);
    assert_eq!(codes(&program.hear(), 140), [4]);
    program.is_fine();
}

#[test]
fn what_nobody_wants_is_not_dropped() {
    // Not wanted; thought better of; outside; the window left; and its surface gone.
    let ends: [fn(&mut Program); 5] = [
        |p| p.person(1, Event::Button { button: 0, down: false, at: (50, 50) }),
        |p| p.person(1, key(0x29, true, "")),
        |p| p.person(1, Event::Button { button: 0, down: false, at: (-50, 50) }),
        |p| p.person(1, Event::Focus(false, 0)),
        |p| p.say(102, 0, |m| m),
    ];
    for (n, end) in ends.into_iter().enumerate() {
        let mut program = dragging();
        program.turn();
        program.hear();
        end(&mut program);
        program.turn();
        let told = program.hear();
        let told: Vec<Told> = told.into_iter().filter(|t| (t.0, t.1) != (DEVICE, 3)).collect();
        assert_eq!((codes(&told, DEVICE), codes(&told, 140)), (vec![2], vec![2]), "{n}");
        assert!(!program.server.is_dragging());
        program.is_fine();
    }
    // Nothing is held: there is nothing to drag.
    let mut program = Program::new();
    program.window(100, (200, 100), RED);
    program.say(DATA, 0, |m| m.number(140));
    program.say(DEVICE, 0, |m| m.number(140).number(100).number(0).number(1));
    assert_eq!(codes(&program.hear(), 140), [2]);
    program.is_fine();
}

/// What is written into the pipe of a `wl_data_source.send`.
fn give(program: &mut Program, text: &str) {
    let pipe = program.files.pop().unwrap();
    program.files.clear();
    pipe.borrow_mut().extend(text.as_bytes());
}

#[test]
fn a_text_can_be_dragged_out_to_another_window() {
    let mut program = dragging();
    program.turn();
    assert_eq!(codes(&program.hear(), 140), [1]);
    give(&mut program, "söz");
    program.turn();
    assert_eq!(program.screen.borrow().dragged, [(1, false, "söz".into())]);
    program.person(1, Event::Pointer(500, 30));
    program.turn();
    assert_eq!(codes(&program.hear(), DEVICE), [2]);
    // Let go over nothing: the program learns it in its own window.
    program.person(1, Event::Ended { given: false });
    program.turn();
    assert!(program.server.is_dragging());
    program.person(1, Event::Ended { given: true });
    program.person(1, Event::Button { button: 0, down: false, at: (500, 30) });
    program.turn();
    let told = program.hear();
    assert_eq!((codes(&told, 140), Program::numbers(&told, 140, 5)), (vec![5, 3, 4], vec![vec![1]]));
    assert!(!program.server.is_dragging() && program.server.buttons == 0);
    program.is_fine();

    // Files are files, what can only be moved is not given out, and what was let go
    // before the program said what it is.
    let mut program = dragging();
    program.say(140, 0, |m| m.text("text/uri-list"));
    program.person(1, Event::Button { button: 0, down: false, at: (20, 30) });
    program.turn();
    program.person(1, Event::Button { button: 0, down: true, at: (20, 30) });
    program.turn();
    program.hear();
    give(&mut program, "late");
    program.say(DEVICE, 0, |m| m.number(140).number(100).number(0).number(2));
    program.hear();
    give(&mut program, "file:///a");
    program.turn();
    assert_eq!(program.screen.borrow().dragged, [(1, true, "file:///a".into())]);
    for down in [false, true] {
        program.person(1, Event::Button { button: 0, down, at: (20, 30) });
        program.turn();
    }
    program.hear();
    program.say(140, 2, |m| m.number(2));
    program.say(DEVICE, 0, |m| m.number(140).number(100).number(0).number(3));
    assert!(codes(&program.hear(), 140).is_empty() && program.server.is_dragging());
    program.is_fine();
}

#[test]
fn what_another_window_has_can_be_dropped_and_read() {
    for asks_early in [false, true] {
        let mut program = Program::new();
        program.window(100, (200, 100), RED);
        program.person(1, Event::Pointer(10, 10));
        program.turn();
        program.hear();
        program.person(1, Event::Over { files: true, at: (20, 30) });
        program.person(1, Event::Over { files: true, at: (25, 30) });
        program.turn();
        let told = program.hear();
        assert_eq!((codes(&told, POINTER), codes(&told, DEVICE)), (vec![1, 5], vec![0, 1, 3]));
        let offer = Program::numbers(&told, DEVICE, 1)[0][4];
        assert_eq!((codes(&told, offer), Program::numbers(&told, offer, 1)), (vec![0, 1], vec![vec![1]]));
        assert!(told.iter().any(|t| t.0 == offer && t.2.windows(13).any(|part| part == b"text/uri-list")));
        program.say(offer, 4, |m| m.number(3).number(2));
        program.say(offer, 0, |m| m.number(1).text("text/uri-list"));
        assert_eq!(Program::numbers(&program.hear(), offer, 2), [[1]], "it is copied");
        let file = Bytes::default();
        if asks_early {
            program.say_with(offer, 1, |m| m.text("text/uri-list"), Some(file.clone()));
            program.turn();
            assert!(file.borrow().is_empty() && Rc::strong_count(&file) > 1, "nobody knows yet");
        }
        program.screen.borrow_mut().dropped = Some((1, true, "file:///wolfos/a\r\n".into()));
        program.person(1, Event::Given { files: true, at: (25, 30) });
        program.turn();
        assert_eq!(codes(&program.hear(), DEVICE), [4]);
        if !asks_early {
            program.say_with(offer, 1, |m| m.text("text/uri-list"), Some(file.clone()));
        }
        (0..9).for_each(|_| program.turn());
        assert_eq!((&file.borrow()[..], Rc::strong_count(&file)), (&b"file:///wolfos/a\r\n"[..], 1));
        program.say(offer, 3, |m| m);
        program.say(offer, 2, |m| m);
        assert!(program.server.drag.is_none());
        program.is_fine();
    }
    // Not wanted, gone again, and nothing there to read.
    for end in [Event::Given { files: false, at: (20, 30) }, Event::Left, Event::Given { files: true, at: (20, 30) }] {
        let mut program = Program::new();
        program.window(100, (200, 100), RED);
        program.person(1, Event::Over { files: matches!(end, Event::Given { files: true, .. }), at: (20, 30) });
        program.turn();
        program.hear();
        program.person(1, end);
        program.turn();
        assert_eq!(codes(&program.hear(), DEVICE), [2]);
        assert!(program.server.drag.is_none());
        program.is_fine();
    }
}

/// Whatever a program says, nothing breaks.
#[test]
fn any_requests_are_survived() {
    let mut seed = 7u64;
    let mut any = move |most: u32| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as u32 % most
    };
    let mut went = 0;
    for _ in 0..150 {
        let mut program = dragging();
        program.window(110, (90, 60), BLUE);
        for _ in 0..300 {
            let known: Vec<u32> = program.server.objects.keys().copied().collect();
            let object = known[any(known.len() as u32) as usize];
            let words: Vec<u32> = (0..any(8))
                .map(|_| match any(6) {
                    0 => 0,
                    1 => any(20),
                    2 => 200 + any(60),
                    3 => known[any(known.len() as u32) as usize],
                    4 => any(300).wrapping_neg(),
                    _ => [i32::MAX as u32, i32::MIN as u32, 1 << 20][any(3) as usize],
                })
                .collect();
            let file = (any(4) == 0).then(|| Rc::new(RefCell::new(vec![9; any(5000) as usize])));
            program.say_with(object, any(14) as u16, |m| words.into_iter().fold(m, Message::number), file);
            let windows: Vec<u32> = program.screen.borrow().windows.keys().copied().collect();
            if !windows.is_empty() {
                let window = windows[any(windows.len() as u32) as usize];
                let at = (any(400) as i32 - 100, any(400) as i32 - 100);
                program.person(window, match any(10) {
                    7 => Event::Over { files: any(2) == 0, at },
                    8 => Event::Given { files: any(2) == 0, at },
                    9 => [Event::Left, Event::Ended { given: any(2) == 0 }][any(2) as usize],
                    0 => key(any(0x100) as u16, any(2) == 0, ["", "a", "Ğ", "1"][any(4) as usize]),
                    1 => Event::Pointer(at.0, at.1),
                    2 => Event::Button { button: any(9) as u16, down: any(2) == 0, at },
                    3 => Event::Wheel { steps: at.0, at },
                    4 => Event::Size(at.0, at.1),
                    5 => Event::Focus(any(2) == 0, any(256) as u8),
                    _ => Event::Close,
                });
            }
            program.turn();
            program.hear();
            // It would be closed; there is more to try.
            if !core::mem::take(&mut program.server.over) {
                went += 1;
            }
        }
    }
    assert!(went > 5000, "{went}");
}

#[test]
fn the_desktop_has_the_frames_unless_a_program_wants_its_own() {
    let mut program = Program::new();
    program.say(COMPOSITOR, 0, |m| m.number(100));
    // Asked in KDE's way; one that would rather draw its own hears that it may.
    program.say(FRAMES, 0, |m| m.number(101).number(100));
    program.say(101, 1, |m| m.number(1));
    let told = program.hear();
    assert_eq!(told, [2u32, 1].map(|mode| (101, 0, mode.to_le_bytes().to_vec())));
    program.say(101, 0, |m| m);
    assert_eq!(program.hear(), [(1, 1, 101u32.to_le_bytes().to_vec())]);
    program.is_fine();
}
