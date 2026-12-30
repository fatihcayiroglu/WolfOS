//! What programs carry with them (ADR-0518): resources, and the icons,
//! cursors, bitmaps and texts made from them.

use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, vec, vec::Vec};
use core::mem;

use crate::{Long, WORD, Word};
use crate::files::error::INVALID_PARAMETER;
use crate::gdi;
use crate::global::Global;
use crate::message::give_text;
use crate::raw::{bytes, get, maybe, put};
use crate::thread::set_error;
use crate::{files, load, text};
use wolfos_model::{deflate, png};
use wolfos_winpe::dib::{self, Layout};
use wolfos_winpe::draw::{Picture, Place};
use wolfos_winpe::resource::{self, Name};

const NOT_FOUND: u32 = 1814;

// Resources.

/// Those a program was told of: where they are, and their sizes.
static FOUND: Global<BTreeMap<Word, u32>> = Global::new(BTreeMap::new());

fn find(module: Word, kind: &Name, name: &Name, language: u16) -> Option<&'static [u8]> {
    let module = if module == 0 { load::program() } else { module & !3 };
    let (image, tree) = load::resources(module)?;
    let (at, size) = resource::find(tree, kind, name, language)?;
    image.get(at..at.checked_add(size)?)
}
pub fn resource(module: Word, kind: &Name, name: &Name) -> Option<&'static [u8]> {
    find(module, kind, name, 0x409)
}
/// A name that may be a number, or a text with one: `#12`.
pub fn name(at: Word, wide: bool) -> Name {
    if at >> 16 == 0 {
        return Name::Number(at as u16);
    }
    let name = if wide { text::wide(at as *const u16) } else { text::narrow(at as *const u8) };
    name.strip_prefix('#').and_then(|n| n.parse().ok()).map_or(Name::Text(name), Name::Number)
}
fn find_as(module: Word, name: &Name, kind: &Name, language: u16) -> Word {
    match find(module, kind, name, language) {
        Some(found) => {
            let at = found.as_ptr() as Word;
            FOUND.get().insert(at, found.len() as u32);
            at
        }
        None => {
            set_error(NOT_FOUND);
            0
        }
    }
}
pub extern "win64" fn find_a(module: Word, wanted: Word, kind: Word) -> Word {
    find_as(module, &name(wanted, false), &name(kind, false), 0x409)
}
pub extern "win64" fn find_w(module: Word, wanted: Word, kind: Word) -> Word {
    find_as(module, &name(wanted, true), &name(kind, true), 0x409)
}
pub extern "win64" fn find_ex_a(module: Word, kind: Word, wanted: Word, language: u16) -> Word {
    find_as(module, &name(wanted, false), &name(kind, false), language)
}
pub extern "win64" fn find_ex_w(module: Word, kind: Word, wanted: Word, language: u16) -> Word {
    find_as(module, &name(wanted, true), &name(kind, true), language)
}
/// It is there already, mapped with the module.
pub extern "win64" fn load(_module: Word, found: Word) -> Word {
    if FOUND.get().contains_key(&found) {
        return found;
    }
    set_error(NOT_FOUND);
    0
}
pub extern "win64" fn lock(loaded: Word) -> Word {
    loaded
}
pub extern "win64" fn free(_loaded: Word) -> u32 {
    0
}
pub extern "win64" fn size(_module: Word, found: Word) -> u32 {
    FOUND.get().get(&found).copied().unwrap_or(0)
}
fn enum_names(module: Word, kind: Word, call: Word, with: Long, wide: bool) -> u32 {
    let handle = if module == 0 { load::program() } else { module };
    let names = load::resources(handle).map(|(_, tree)| resource::names(tree, &name(kind, wide))).unwrap_or_default();
    if names.is_empty() {
        set_error(NOT_FOUND);
        return 0;
    }
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Word, Word, Word, Long) -> u32 = unsafe { mem::transmute(call) };
    for name in names {
        let answer = match name {
            Name::Text(text) if wide => {
                let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
                call(module, kind, units.as_ptr() as Word, with)
            }
            Name::Text(text) => {
                let units: Vec<u8> = text.bytes().chain([0]).collect();
                call(module, kind, units.as_ptr() as Word, with)
            }
            Name::Number(n) => call(module, kind, n.into(), with),
            Name::None => 1,
        };
        if answer == 0 {
            return 0;
        }
    }
    1
}
pub extern "win64" fn enum_names_a(module: Word, kind: Word, call: Word, with: Long) -> u32 {
    enum_names(module, kind, call, with, false)
}
pub extern "win64" fn enum_names_w(module: Word, kind: Word, call: Word, with: Long) -> u32 {
    enum_names(module, kind, call, with, true)
}

pub fn string(module: Word, number: u32) -> Option<Vec<u16>> {
    let block = resource(module, &Name::Number(resource::STRING), &Name::Number((number as u16 >> 4) + 1))?;
    resource::string(block, number as u16).filter(|s| !s.is_empty())
}
pub extern "win64" fn string_w(module: Word, number: u32, to: *mut u16, room: i32) -> i32 {
    // Without room the text itself is wanted, where it is.
    if room == 0 {
        let Some(block) = resource(module, &Name::Number(resource::STRING), &Name::Number((number as u16 >> 4) + 1)) else { return 0 };
        let mut at = block.as_ptr().cast::<u16>();
        for _ in 0..number % 16 {
            at = at.wrapping_add(1 + usize::from(get(at)));
        }
        put(to.cast::<Word>(), at.wrapping_add(1) as Word);
        return get(at).into();
    }
    match string(module, number) {
        Some(text) => give_text(&text, to, room.max(0) as usize) as i32,
        None => {
            maybe(to, 0);
            set_error(NOT_FOUND);
            0
        }
    }
}
pub extern "win64" fn string_a(module: Word, number: u32, to: *mut u8, room: i32) -> i32 {
    match string(module, number) {
        Some(text) => give_text(alloc::string::String::from_utf16_lossy(&text).as_bytes(), to, room.max(0) as usize) as i32,
        None => {
            maybe(to, 0);
            set_error(NOT_FOUND);
            0
        }
    }
}

// Icons and cursors.

#[derive(Clone)]
pub struct Sign {
    pub picture: Rc<Picture>,
    inverts: Rc<Vec<bool>>,
    hot: (i32, i32),
    icon: bool,
    /// The system's or a resource's: it stays when the program destroys it.
    shared: Option<(Word, Name, i32, bool)>,
}
struct Signs {
    all: BTreeMap<Word, Sign>,
    next: Word,
    cursor: Word,
    shown: i32,
}
static SIGNS: Global<Signs> = Global::new(Signs { all: BTreeMap::new(), next: 0x5_0000, cursor: 0, shown: 0 });
/// The system's cursors have the numbers they are asked for by, from here on.
const SYSTEM: Word = 0x4_0000;
pub const ARROW: Word = SYSTEM + 32512;
pub const BEAM: Word = SYSTEM + 32513;
/// Its icons are after them.
const ICONS: Word = 0x1000;

fn add(sign: Sign) -> Word {
    let mut signs = SIGNS.get();
    signs.next += 0x10;
    let handle = signs.next;
    signs.all.insert(handle, sign);
    handle
}
fn sign(handle: Word) -> Option<Sign> {
    if let Some(sign) = SIGNS.get().all.get(&handle) {
        return Some(sign.clone());
    }
    let number = handle.checked_sub(SYSTEM)?;
    let made = if number >= 0x8f00 { standard(number.checked_sub(ICONS)?)? } else { pointer(number)? };
    SIGNS.get().all.insert(handle, made.clone());
    Some(made)
}
pub fn sign_size(handle: Word) -> (i32, i32) {
    sign(handle).map_or((32, 32), |s| (s.picture.width, s.picture.height))
}
/// The system's icons: a filled shape with a mark in it.
fn standard(number: Word) -> Option<Sign> {
    const SIDE: i32 = 32;
    let (colour, mark, triangle): (u32, &[(f32, f32, f32, f32)], bool) = match number {
        // Application, and the shield: a window.
        32512 | 32517 | 32518 => (0x3b78c2, &[], false),
        // Error: a cross; question; warning; information.
        32513 => (0xc42b1c, &[(10.5, 10.5, 21.5, 21.5), (21.5, 10.5, 10.5, 21.5)], false),
        32514 => (0x0067c0, &[(11.5, 12.0, 13.0, 9.5), (13.0, 9.5, 16.5, 8.5), (16.5, 8.5, 20.0, 10.5), (20.0, 10.5, 20.0, 13.5), (20.0, 13.5, 16.0, 16.5), (16.0, 16.5, 16.0, 19.0), (16.0, 23.4, 16.0, 23.6)], false),
        32515 => (0xf7b500, &[(16.0, 12.0, 16.0, 19.5), (16.0, 24.4, 16.0, 24.6)], true),
        32516 => (0x0067c0, &[(16.0, 8.4, 16.0, 8.6), (16.0, 14.0, 16.0, 23.5)], false),
        _ => return None,
    };
    let distance = |x: f32, y: f32, (ax, ay, bx, by): (f32, f32, f32, f32)| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let (x, y) = (x - ax - t * dx, y - ay - t * dy);
        x * x + y * y
    };
    let window = mark.is_empty();
    // Sixteen looks into each pixel, for its edges.
    let mut pixels = Vec::with_capacity(32 * 32);
    for n in 0..SIDE * SIDE {
        let (mut inside, mut marked) = (0, 0);
        for k in 0..16 {
            let (x, y) = ((n % SIDE) as f32 + (k % 4) as f32 / 4.0 + 0.125, (n / SIDE) as f32 + (k / 4) as f32 / 4.0 + 0.125);
            let within = if window {
                (3.0..29.0).contains(&x) && (5.0..27.0).contains(&y)
            } else if triangle {
                y < 29.5 && y > 2.5 && (if x > 16.0 { x - 16.0 } else { 16.0 - x }) < (y - 2.0) * 0.55
            } else {
                (x - 16.0) * (x - 16.0) + (y - 16.0) * (y - 16.0) < 14.5 * 14.5
            };
            inside += u32::from(within);
            marked += u32::from(within && if window { (5.0..27.0).contains(&x) && (11.0..25.0).contains(&y) } else { mark.iter().any(|&m| distance(x, y, m) < 2.6) });
        }
        let ink = if triangle { 0x202020 } else { 0xff_ffff };
        let colour = if inside == 0 { 0 } else { wolfos_winpe::draw::mixed(ink, colour, marked * 255 / inside) };
        pixels.push(colour & 0xff_ffff | (inside * 255 / 16) << 24);
    }
    Some(Sign { picture: Rc::new(Picture { width: SIDE, height: SIDE, pixels }), inverts: Rc::default(), hot: (16, 16), icon: true, shared: Some((0, Name::Number(number as u16), 32, true)) })
}
/// The desktop draws the pointer itself; these are for programs that draw or
/// look into theirs.
fn pointer(number: Word) -> Option<Sign> {
    if !matches!(number, 32512..=32516 | 32631 | 32642..=32651) {
        return None;
    }
    let mut pixels = vec![0; 32 * 32];
    if number == 32513 {
        for (n, pixel) in pixels.iter_mut().enumerate() {
            let (x, y) = (n % 32, n / 32);
            if (8..24).contains(&y) && x == 16 || (y == 7 || y == 24) && matches!(x, 14 | 15 | 17 | 18) {
                *pixel = 0xff00_0000;
            }
        }
    } else if number != 32512 && number != 32650 && number != 32651 && number != 32649 {
        for (n, pixel) in pixels.iter_mut().enumerate() {
            let (x, y) = (n % 32, n / 32);
            if (x == 16 || y == 16) && x > 5 && y > 5 && x < 27 && y < 27 {
                *pixel = 0xff00_0000;
            }
        }
    } else {
        for (n, pixel) in pixels.iter_mut().enumerate() {
            let (x, y) = (n % 32, n / 32);
            if y < 17 && x <= y.min(16usize.saturating_sub(y) + 7) {
                let edge = x == 0 || x == y || x + 1 > y.min(16usize.saturating_sub(y) + 7) || y == 16;
                *pixel = if edge { 0xff00_0000 } else { 0xffff_ffff };
            }
        }
    }
    let hot = if matches!(number, 32512 | 32649..=32651) { (0, 0) } else { (16, 16) };
    Some(Sign { picture: Rc::new(Picture { width: 32, height: 32, pixels }), inverts: Rc::default(), hot, icon: false, shared: Some((0, Name::Number(number as u16), 32, false)) })
}
pub fn standard_icon(number: Word) -> Word {
    SYSTEM + ICONS + number
}

fn png(from: &[u8]) -> Option<Picture> {
    let file = png::Picture::parse(from).ok()?;
    if file.width > 1024 || file.height > 1024 {
        return None;
    }
    let mut picture = Picture::new(file.width as i32, file.height as i32)?;
    let mut window: Box<[u8; deflate::WINDOW]> = vec![0; deflate::WINDOW].into_boxed_slice().try_into().ok()?;
    let (mut work, mut kept) = (vec![0; file.work()], vec![0; file.kept()]);
    let wide = file.width as usize;
    file.rows(&mut window, &mut work, &mut kept, |y, row| {
        picture.pixels[y as usize * wide..][..wide].copy_from_slice(row);
        true
    }).ok()?;
    Some(picture)
}
/// RT_ICON's or RT_CURSOR's bytes.
fn read_sign(from: &[u8], icon: bool) -> Option<Sign> {
    let (hot, from) = if icon { (None, from) } else {
        let word = |n: usize| Some(i32::from(u16::from_le_bytes(from.get(n..n + 2)?.try_into().ok()?)));
        (Some((word(0)?, word(2)?)), from.get(4..)?)
    };
    let (picture, inverts) = if from.starts_with(&png::SIGNATURE) { (png(from)?, Vec::new()) } else {
        let sign = dib::sign(from)?;
        (sign.picture, sign.inverts)
    };
    let hot = hot.unwrap_or((picture.width / 2, picture.height / 2));
    Some(Sign { picture: Rc::new(picture), inverts: Rc::new(inverts), hot, icon, shared: None })
}
/// In the size that is asked for; the nearest pixel, or a mean of several.
fn sized(sign: Sign, width: i32, height: i32) -> Sign {
    let from = &sign.picture;
    if (from.width, from.height) == (width, height) || width <= 0 || height <= 0 || width > 1024 || height > 1024 {
        return sign;
    }
    let mut pixels = Vec::with_capacity((width * height) as usize);
    let mut inverts = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let range = |n: i32, of: i32, to: i32| (n * of / to, ((n + 1) * of / to).max(n * of / to + 1));
            let ((x0, x1), (y0, y1)) = (range(x, from.width, width), range(y, from.height, height));
            let (mut sum, mut count) = ([0u64; 4], 0);
            for at in (y0..y1).flat_map(|y| (x0..x1).map(move |x| (y * from.width + x) as usize)) {
                let pixel = from.pixels[at];
                let cover = u64::from(pixel >> 24);
                sum[3] += cover;
                (0..3).for_each(|n| sum[n] += u64::from(pixel >> (8 * n) & 0xff) * cover);
                count += 1;
            }
            let [b, g, r] = [0, 1, 2].map(|n| (sum[n] / sum[3].max(1)) as u32);
            pixels.push(b | g << 8 | r << 16 | ((sum[3] / count) as u32) << 24);
            inverts.push(sign.inverts.get((y0 * from.width + x0) as usize) == Some(&true));
        }
    }
    let hot = (sign.hot.0 * width / from.width, sign.hot.1 * height / from.height);
    Sign { picture: Rc::new(Picture { width, height, pixels }), inverts: Rc::new(inverts), hot, ..sign }
}
/// Out of a module; the same one again when it is asked for again.
fn load_sign(module: Word, name: &Name, size: (i32, i32), icon: bool, shared: bool) -> Word {
    if module == 0 {
        let Name::Number(number) = name else { return 0 };
        // OIC_* and OCR_* are asked for by these numbers too.
        let handle = if icon { standard_icon((*number).into()) } else { SYSTEM + Word::from(*number) };
        return if sign(handle).is_some() { handle } else {
            set_error(NOT_FOUND);
            0
        };
    }
    let key = (module, name.clone(), size.0, icon);
    if shared && let Some((&handle, _)) = SIGNS.get().all.iter().find(|(_, s)| s.shared.as_ref() == Some(&key)) {
        return handle;
    }
    let (group, one) = if icon { (resource::GROUP_ICON, resource::ICON) } else { (resource::GROUP_CURSOR, resource::CURSOR) };
    let made = resource(module, &Name::Number(group), name)
        .and_then(|group| resource::best_sign(group, if size.0 > 0 { size.0 } else { 32 }, !icon))
        .and_then(|number| resource(module, &Name::Number(one), &Name::Number(number)))
        .and_then(|from| read_sign(from, icon));
    match made {
        Some(sign) => add(Sign { shared: shared.then_some(key), ..sized(sign, size.0, size.1) }),
        None => {
            set_error(NOT_FOUND);
            0
        }
    }
}
/// The icons a module has, by their names.
pub fn icons(module: Word) -> Vec<Name> {
    crate::load::resources(module).map_or(Vec::new(), |(tree, _)| resource::names(tree, &Name::Number(resource::GROUP_ICON)))
}
pub fn own_icon(module: Word, name: &Name, side: i32) -> Word {
    load_sign(module, name, (side, side), true, false)
}
pub fn picture(handle: Word) -> Option<Rc<Picture>> {
    sign(handle).map(|s| s.picture)
}
/// The highest byte of each pixel says how much of it is seen.
pub fn from_picture(picture: Picture) -> Word {
    let hot = (picture.width / 2, picture.height / 2);
    add(Sign { picture: Rc::new(picture), inverts: Rc::default(), hot, icon: true, shared: None })
}
pub fn picture_sized(picture: &Rc<Picture>, width: i32, height: i32) -> Picture {
    let whole = Sign { picture: picture.clone(), inverts: Rc::default(), hot: (0, 0), icon: true, shared: None };
    (*sized(whole, width, height).picture).clone()
}
pub fn load_icon(module: Word, name: &Name) -> Word {
    load_sign(module, name, (32, 32), true, true)
}
pub extern "win64" fn icon_a(module: Word, wanted: Word) -> Word {
    load_icon(module, &name(wanted, false))
}
pub extern "win64" fn icon_w(module: Word, wanted: Word) -> Word {
    load_icon(module, &name(wanted, true))
}
pub extern "win64" fn cursor_a(module: Word, wanted: Word) -> Word {
    load_sign(module, &name(wanted, false), (32, 32), false, true)
}
pub extern "win64" fn cursor_w(module: Word, wanted: Word) -> Word {
    load_sign(module, &name(wanted, true), (32, 32), false, true)
}

// Bitmaps, and LoadImage for all of them.

pub fn load_bitmap(module: Word, name: &Name) -> Word {
    let made = resource(module, &Name::Number(resource::BITMAP), name).and_then(|from| new_bitmap(from, 0, (0, 0), false));
    made.unwrap_or_else(|| {
        set_error(NOT_FOUND);
        0
    })
}
/// From a header with its pixels after it.
fn new_bitmap(from: &[u8], pixels: usize, size: (i32, i32), section: bool) -> Option<Word> {
    let layout = Layout::read(from, None)?;
    let at = if pixels != 0 { pixels } else { layout.pixels };
    if section && !layout.packed && (size.0 <= 0 || size.1 <= 0 || size == (layout.width, layout.height)) {
        return gdi::section_of(layout, from.get(at..)?);
    }
    let picture = layout.picture(from.get(at..)?)?;
    let picture = if size.0 > 0 && size.1 > 0 && size != (picture.width, picture.height) {
        // All of it counts here: there is no mask.
        let opaque = picture.pixels.iter().map(|p| p | 0xff00_0000).collect();
        let whole = Sign { picture: Rc::new(Picture { pixels: opaque, ..picture }), inverts: Rc::default(), hot: (0, 0), icon: true, shared: None };
        let mut picture = (*sized(whole, size.0, size.1).picture).clone();
        picture.pixels.iter_mut().for_each(|p| *p &= 0xff_ffff);
        picture
    } else { picture };
    if section { gdi::section_from(&picture) } else { Some(gdi::new_bitmap(picture, false)) }
}
pub extern "win64" fn bitmap_a(module: Word, wanted: Word) -> Word {
    load_bitmap(module, &name(wanted, false))
}
pub extern "win64" fn bitmap_w(module: Word, wanted: Word) -> Word {
    load_bitmap(module, &name(wanted, true))
}
/// LR_*: from a file 0x10, the usual size 0x40, shared 0x8000.
fn image(module: Word, wanted: Word, wide: bool, kind: u32, width: i32, height: i32, flags: u32) -> Word {
    if kind > 2 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    // LR_CREATEDIBSECTION
    let section = flags & 0x2000 != 0;
    let usual = |v: i32| if v == 0 && flags & 0x40 != 0 { 32 } else { v };
    let size = if kind == 0 { (width, height) } else { (usual(width), usual(height)) };
    if flags & 0x10 != 0 {
        let path = if wide { text::wide(wanted as *const u16) } else { text::narrow(wanted as *const u8) };
        let Some(file) = files::whole(&files::full(&path)) else {
            set_error(files::error::FILE_NOT_FOUND);
            return 0;
        };
        let made = if kind == 0 {
            // BITMAPFILEHEADER
            let at = file.get(10..14).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap_or([0; 4])) as usize);
            file.strip_prefix(b"BM").and(file.get(14..)).and_then(|from| new_bitmap(from, at.saturating_sub(14), size, section))
        } else {
            icon_file(&file, size, kind == 1).map(|s| add(sized(s, size.0, size.1)))
        };
        return made.unwrap_or_else(|| {
            set_error(INVALID_PARAMETER);
            0
        });
    }
    let name = name(wanted, wide);
    if kind != 0 {
        return load_sign(module, &name, size, kind == 1, flags & 0x8000 != 0);
    }
    let made = resource(module, &Name::Number(resource::BITMAP), &name).and_then(|from| new_bitmap(from, 0, size, section));
    made.unwrap_or_else(|| {
        set_error(NOT_FOUND);
        0
    })
}
/// An .ico or .cur: like a group, with places in the file for numbers.
fn icon_file(file: &[u8], size: (i32, i32), icon: bool) -> Option<Sign> {
    let half = |at: usize| Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?));
    let word = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize);
    let wanted = if size.0 > 0 { size.0 } else { 32 };
    let best = (0..usize::from(half(4)?)).filter_map(|n| {
        let at = 6 + n * 16;
        let width = match *file.get(at)? { 0 => 256, w => i32::from(w) };
        Some((if width >= wanted { width - wanted } else { 1000 + wanted - width }, at))
    }).min()?.1;
    let bytes = file.get(word(best + 12)?..)?.get(..word(best + 8)?)?;
    let sign = read_sign(bytes, true)?;
    let hot = if icon { sign.hot } else { (half(best + 4)?.into(), half(best + 6)?.into()) };
    Some(Sign { hot, icon, ..sign })
}
pub extern "win64" fn image_a(module: Word, wanted: Word, kind: u32, width: i32, height: i32, flags: u32) -> Word {
    image(module, wanted, false, kind, width, height, flags)
}
pub extern "win64" fn image_w(module: Word, wanted: Word, kind: u32, width: i32, height: i32, flags: u32) -> Word {
    image(module, wanted, true, kind, width, height, flags)
}
/// LR_COPYDELETEORG 8
pub extern "win64" fn copy_image(from: Word, kind: u32, width: i32, height: i32, flags: u32) -> Word {
    let made = if kind == 0 {
        let new = |picture: Picture, mono| if flags & 0x2000 != 0 { gdi::section_from(&picture).unwrap_or(0) } else { gdi::new_bitmap(picture, mono) };
        gdi::bitmap_copy(from).map(|(picture, mono)| {
            let size = (if width == 0 { picture.width } else { width }, if height == 0 { picture.height } else { height });
            if size == (picture.width, picture.height) {
                return new(picture, mono);
            }
            let pixels = picture.pixels.iter().map(|p| p | 0xff00_0000).collect();
            let whole = Sign { picture: Rc::new(Picture { pixels, ..picture }), inverts: Rc::default(), hot: (0, 0), icon: true, shared: None };
            let mut picture = (*sized(whole, size.0, size.1).picture).clone();
            picture.pixels.iter_mut().for_each(|p| *p &= 0xff_ffff);
            new(picture, mono)
        })
    } else {
        sign(from).map(|s| add(Sign { shared: None, ..sized(s, width, height) }))
    };
    let Some(made) = made else {
        set_error(files::error::INVALID_HANDLE);
        return 0;
    };
    if flags & 8 != 0 {
        if kind == 0 { gdi::delete_object(from) } else { destroy(from) };
    }
    made
}
pub extern "win64" fn copy_icon(from: Word) -> Word {
    copy_image(from, 1, 0, 0, 0)
}
/// CreateIconFromResource(Ex)
pub extern "win64" fn from_resource_ex(from: *const u8, size: u32, icon: u32, _version: u32, width: i32, height: i32, _flags: u32) -> Word {
    match read_sign(bytes(from, size as usize), icon != 0) {
        Some(sign) => add(sized(sign, width, height)),
        None => {
            set_error(INVALID_PARAMETER);
            0
        }
    }
}
pub extern "win64" fn from_resource(from: *const u8, size: u32, icon: u32, version: u32) -> Word {
    from_resource_ex(from, size, icon, version, 0, 0, 0)
}
pub extern "win64" fn best_in_group(group: *const u8, icon: u32, width: i32, _height: i32, _flags: u32) -> i32 {
    let count = usize::from(get(group.wrapping_add(4).cast::<u16>()));
    resource::best_sign(bytes(group, 6 + 14 * count), if width > 0 { width } else { 32 }, icon == 0).map_or(0, i32::from)
}
/// ICONINFO: whether it is an icon, its point, its mask and its colours.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IconInfo {
    icon: u32,
    x: u32,
    y: u32,
    mask: Word,
    colours: Word,
}
as_large!(IconInfo: 20, 32);
pub extern "win64" fn icon_indirect(from: *const IconInfo) -> Word {
    let info = get(from);
    let Some((mask, _)) = gdi::bitmap_copy(info.mask) else {
        set_error(INVALID_PARAMETER);
        return 0;
    };
    let (mut picture, inverts) = match gdi::bitmap_copy(info.colours) {
        Some((mut colours, _)) => {
            let own = colours.pixels.iter().any(|p| p >> 24 != 0);
            let seen = |n: usize| mask.pixels.get(n).is_none_or(|m| m & 0xff_ffff == 0);
            let inverts = colours.pixels.iter().enumerate().map(|(n, p)| !own && !seen(n) && p & 0xff_ffff != 0).collect();
            if !own {
                colours.pixels.iter_mut().enumerate().for_each(|(n, p)| *p = *p & 0xff_ffff | if seen(n) { 0xff00_0000 } else { 0 });
            }
            (colours, inverts)
        }
        None => {
            // Both in one, the mask above.
            let half = mask.pixels.len() / 2;
            let (upper, lower) = mask.pixels.split_at(half);
            let pixels = upper.iter().zip(lower).map(|(m, c)| c & 0xff_ffff | if m & 0xff_ffff == 0 { 0xff00_0000 } else { 0 }).collect();
            let inverts = upper.iter().zip(lower).map(|(m, c)| m & c & 0xff_ffff != 0).collect();
            (Picture { width: mask.width, height: mask.height / 2, pixels }, inverts)
        }
    };
    picture.pixels.truncate((picture.width * picture.height) as usize);
    let hot = if info.icon != 0 { (picture.width / 2, picture.height / 2) } else { (info.x as i32, info.y as i32) };
    add(Sign { picture: Rc::new(picture), inverts: Rc::new(inverts), hot, icon: info.icon != 0, shared: None })
}
pub extern "win64" fn icon_info(handle: Word, to: *mut IconInfo) -> u32 {
    let Some(s) = sign(handle) else {
        set_error(1402);
        return 0;
    };
    let mask = s.picture.pixels.iter().map(|p| if p >> 24 == 0 { 0xff_ffff } else { 0 }).collect();
    let mask = gdi::new_bitmap(Picture { pixels: mask, ..(*s.picture).clone() }, true);
    let colours = gdi::new_bitmap((*s.picture).clone(), false);
    put(to, IconInfo { icon: s.icon.into(), x: s.hot.0 as u32, y: s.hot.1 as u32, mask, colours });
    1
}
pub extern "win64" fn destroy(handle: Word) -> u32 {
    let mut signs = SIGNS.get();
    if signs.all.get(&handle).is_some_and(|s| s.shared.is_none()) {
        signs.all.remove(&handle);
    }
    1
}
/// DI_*: the mask 1, the picture 2, the usual size 8.
pub extern "win64" fn draw_ex(dc: Word, x: i32, y: i32, handle: Word, width: i32, height: i32, _step: u32, brush: Word, flags: u32) -> u32 {
    let Some(s) = sign(handle) else {
        set_error(1402);
        return 0;
    };
    let usual = |v: i32, own: i32| if v != 0 { v } else if flags & 8 != 0 { 32 } else { own };
    let place = Place::sized(x, y, usual(width, s.picture.width), usual(height, s.picture.height));
    if brush != 0 {
        gdi::fill(dc, place, brush);
    }
    gdi::draw_sign(dc, place, &s.picture, &s.inverts).into()
}
pub extern "win64" fn draw(dc: Word, x: i32, y: i32, handle: Word) -> u32 {
    draw_ex(dc, x, y, handle, 32, 32, 0, 0, 3)
}

// The pointer. WolfOS draws its own over every window; which one the program
// chose is kept, as it may ask.

pub extern "win64" fn set_cursor(cursor: Word) -> Word {
    mem::replace(&mut SIGNS.get().cursor, cursor)
}
pub extern "win64" fn get_cursor() -> Word {
    SIGNS.get().cursor
}
pub extern "win64" fn show_cursor(on: u32) -> i32 {
    let mut signs = SIGNS.get();
    signs.shown += if on != 0 { 1 } else { -1 };
    signs.shown
}
/// CURSORINFO: size, whether it is shown, which, where.
pub extern "win64" fn cursor_info(to: *mut u8) -> u32 {
    let (shown, cursor) = {
        let signs = SIGNS.get();
        (signs.shown >= 0, signs.cursor)
    };
    put(to.wrapping_add(4).cast(), u32::from(shown));
    put(to.wrapping_add(8).cast(), cursor);
    crate::message::cursor_pos(to.wrapping_add(8 + WORD).cast())
}

pub extern "win64" fn new_cursor(_instance: Word, x: i32, y: i32, width: i32, height: i32, mask: *const u8, colours: *const u8) -> Word {
    if width <= 0 || height <= 0 || width > 256 || height > 256 {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    // Rows of whole words, the mask above the colours.
    let count = (width as usize).div_ceil(16) * 2 * height as usize;
    let both: Vec<u8> = bytes(mask, count).iter().chain(bytes(colours, count)).copied().collect();
    let bitmap = gdi::create_bitmap(width, 2 * height, 1, 1, both.as_ptr());
    let made = icon_indirect(&IconInfo { icon: 0, x: x as u32, y: y as u32, mask: bitmap, colours: 0 });
    gdi::delete_object(bitmap);
    made
}
