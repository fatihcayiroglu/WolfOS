//! Pictures: read, saved, held still for a program, and how their colours are
//! changed.

use alloc::{vec, vec::Vec};

use super::drawing::Graphics;
use super::*;
use crate::brush::{Wrap, plain, strong};
use crate::effect::{Effect, Table};
use crate::files::{self, Frame, Kind};
use crate::path::{Field, field};
use crate::pixel::{self, ARGB, FOUR, PARGB, RGB24, RGB32, RGB555, RGB565};
use crate::region::common;
use crate::scale::{self, How};

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Guid(u32, [u16; 2], [u8; 8]);
/// The kinds of files, by the last bits of the first number.
const fn format_id(n: u32) -> Guid {
    Guid(0xb96b_3c00 | n, [0x0728, 0x11d3], [0x9d, 0x7b, 0, 0, 0xf8, 0x1e, 0xf3, 0x2e])
}
const fn codec_id(n: u32) -> Guid {
    Guid(0x557c_f400 | n, [0x1a04, 0x11d3], [0x9a, 0x73, 0, 0, 0xf8, 0x1e, 0xf3, 0x2e])
}
const TIME: Guid = Guid(0x6aed_bd6d, [0x3fb5, 0x418a], [0x83, 0xa6, 0x7f, 0x45, 0x22, 0x9d, 0xc8, 0x72]);
const PAGE: Guid = Guid(0x7462_dc86, [0x6180, 0x4c7e], [0x8e, 0x3f, 0xee, 0x73, 0x33, 0xa7, 0xa4, 0x83]);
const QUALITY: Guid = Guid(0x1d5b_e4b5, [0xfa4a, 0x452d], [0x9c, 0xdd, 0x5d, 0xb3, 0x51, 0x05, 0xe7, 0xeb]);

/// Where the pixels are: here, or in a program's memory.
enum Bits {
    Own(Vec<u8>),
    /// The first row, and so many bytes to the next one.
    Theirs(*mut u8),
}
#[derive(Clone)]
struct Property {
    id: u32,
    kind: u16,
    value: Vec<u8>,
}
/// BitmapData
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Data {
    width: u32,
    height: u32,
    stride: i32,
    format: u32,
    scan: *mut u8,
    kept: Word,
}
/// What a program holds: which part, and room of ours if it needed some.
struct Held {
    part: [usize; 4],
    format: u32,
    writes: bool,
    room: Option<Vec<u8>>,
}
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub format: u32,
    stride: isize,
    bits: Bits,
    palette: Vec<u32>,
    pub dots: (f32, f32),
    kind: Kind,
    frames: Vec<Frame>,
    now: usize,
    properties: Vec<Property>,
    held: Option<Held>,
    flags: u32,
}
impl Known for Image { const KIND: u32 = 0x496d_6167; }
/// As many dots as a screen has an inch.
pub const DOTS: f32 = 96.;
impl Image {
    pub fn new(width: usize, height: usize, format: u32) -> Result<Self, u32> {
        if width == 0 || height == 0 || !pixel::known(format) {
            return Err(INVALID);
        }
        let stride = pixel::stride(width, format);
        let bytes = stride.checked_mul(height).filter(|n| *n < 1 << 30).ok_or(NO_MEMORY)?;
        let mut bits = Vec::new();
        bits.try_reserve_exact(bytes).map_err(|_| NO_MEMORY)?;
        bits.resize(bytes, 0);
        Ok(Self::with(width, height, format, stride as isize, Bits::Own(bits)))
    }
    fn with(width: usize, height: usize, format: u32, stride: isize, bits: Bits) -> Self {
        let flags = 0x10 | if pixel::has_alpha(format) { 2 } else { 0 };
        Self { width, height, format, stride, bits, palette: pixel::palette(format), dots: (DOTS, DOTS), kind: Kind::Memory, frames: Vec::new(), now: 0, properties: Vec::new(), held: None, flags }
    }
    fn first(&mut self) -> *mut u8 {
        match &mut self.bits { Bits::Own(all) => all.as_mut_ptr(), Bits::Theirs(at) => *at }
    }
    fn length(&self) -> usize {
        (self.width * pixel::bits(self.format)).div_ceil(8)
    }
    fn row(&self, y: usize) -> &[u8] {
        match &self.bits {
            Bits::Own(all) => &all[y * self.stride as usize..][..self.length()],
            // SAFETY: the program said that so many rows are there.
            Bits::Theirs(at) => unsafe { core::slice::from_raw_parts(at.offset(y as isize * self.stride), self.length()) },
        }
    }
    fn row_mut(&mut self, y: usize) -> &mut [u8] {
        let length = self.length();
        match &mut self.bits {
            Bits::Own(all) => &mut all[y * self.stride as usize..][..length],
            // SAFETY: as above.
            Bits::Theirs(at) => unsafe { core::slice::from_raw_parts_mut(at.offset(y as isize * self.stride), length) },
        }
    }
    pub fn pixel(&self, x: usize, y: usize) -> u32 {
        pixel::read(self.row(y), x, self.format, &self.palette)
    }
    pub fn set(&mut self, x: usize, y: usize, colour: u32) {
        let (format, palette) = (self.format, core::mem::take(&mut self.palette));
        pixel::write(self.row_mut(y), x, format, &palette, colour);
        self.palette = palette;
    }
    /// A row's pixels as strong as they are opaque.
    pub fn strong_row(&self, y: usize, from: usize, count: usize, to: &mut Vec<u32>) {
        let row = self.row(y);
        match self.format {
            PARGB => to.extend(row[4 * from..].as_chunks::<4>().0[..count].iter().map(|p| u32::from_le_bytes(*p))),
            RGB32 => to.extend(row[4 * from..].as_chunks::<4>().0[..count].iter().map(|p| u32::from_le_bytes(*p) | 0xff00_0000)),
            ARGB => to.extend(row[4 * from..].as_chunks::<4>().0[..count].iter().map(|p| strong(u32::from_le_bytes(*p)))),
            _ => to.extend((from..from + count).map(|x| strong(pixel::read(row, x, self.format, &self.palette)))),
        }
    }
    pub fn set_strong_row(&mut self, y: usize, from: usize, all: &[u32]) {
        let (format, palette) = (self.format, core::mem::take(&mut self.palette));
        let row = self.row_mut(y);
        if format == PARGB {
            row[4 * from..].as_chunks_mut::<4>().0.iter_mut().zip(all).for_each(|(to, p)| *to = p.to_le_bytes());
        } else {
            all.iter().enumerate().for_each(|(n, p)| pixel::write(row, from + n, format, &palette, plain(*p)));
        }
        self.palette = palette;
    }
    /// Another one that looks the same.
    pub fn copy(&self) -> Self {
        let mut all = Vec::with_capacity(self.length().next_multiple_of(4) * self.height);
        for y in 0..self.height {
            all.extend(self.row(y));
            all.resize(all.len().next_multiple_of(4), 0);
        }
        let mut new = Self::with(self.width, self.height, self.format, self.length().next_multiple_of(4) as isize, Bits::Own(all));
        (new.palette, new.dots, new.kind, new.frames, new.now, new.properties, new.flags) = (self.palette.clone(), self.dots, self.kind, self.frames.clone(), self.now, self.properties.clone(), self.flags);
        new
    }
    pub fn part(&self, [left, top, width, height]: [usize; 4], format: u32) -> Result<Self, u32> {
        if left + width > self.width || top + height > self.height {
            return Err(NO_MEMORY);
        }
        let mut new = Self::new(width, height, format)?;
        (new.dots, new.kind) = (self.dots, self.kind);
        if format == self.format {
            new.palette = self.palette.clone();
        }
        for y in 0..height {
            for x in 0..width {
                new.set(x, y, self.pixel(left + x, top + y));
            }
        }
        Ok(new)
    }
    fn show(&mut self, n: usize) {
        if let Some(frame) = self.frames.get(n).cloned() {
            for (y, row) in frame.pixels.chunks(self.width).enumerate() {
                row.iter().enumerate().for_each(|(x, c)| self.set(x, y, *c));
            }
            self.now = n;
        }
    }
    fn property(&mut self, id: u32, kind: u16, value: Vec<u8>) {
        self.properties.retain(|p| p.id != id);
        self.properties.push(Property { id, kind, value });
    }
    pub fn of_file(bytes: &[u8]) -> Result<Self, u32> {
        let mut read = files::read(bytes).ok_or(UNKNOWN_IMAGE)?;
        let format = if read.alpha || read.kind == Kind::Gif { ARGB } else { RGB24 };
        let mut new = Self::new(read.width, read.height, format)?;
        new.kind = read.kind;
        new.dots = read.dots.unwrap_or((DOTS, DOTS));
        // Read only, with a size and perhaps a resolution of its own.
        new.flags |= 0x1_2000 | if read.dots.is_some() { 0x1000 } else { 0 };
        if read.turned != 1 {
            new.property(0x112, 3, read.turned.to_le_bytes().to_vec());
        }
        if read.frames.len() > 1 {
            new.property(0x5100, 4, read.frames.iter().flat_map(|f| f.time.to_le_bytes()).collect());
            new.property(0x5101, 3, read.again.to_le_bytes().to_vec());
            new.frames = read.frames;
        } else {
            new.frames = vec![read.frames.swap_remove(0)];
        }
        new.show(0);
        if new.frames.len() == 1 {
            new.frames.clear();
        }
        Ok(new)
    }
    /// All of its pixels, as strong as they are opaque.
    pub fn all(&self) -> Vec<u32> {
        let mut all = Vec::with_capacity(self.width * self.height);
        (0..self.height).for_each(|y| self.strong_row(y, 0, self.width, &mut all));
        all
    }
}

/// An IStream of a program's: its functions in order.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Stream {
    table: *const [Word; 14],
}
type Read = extern "system" fn(*mut Stream, *mut u8, u32, *mut u32) -> i32;
fn all_of(stream: *mut Stream) -> Result<Vec<u8>, u32> {
    let table = get(get(stream.cast_const())?.table)?;
    // SAFETY: the fourth function of an IStream.
    let read = unsafe { core::mem::transmute::<Word, Read>(table[3]) };
    let mut all = Vec::new();
    loop {
        let (from, mut done) = (all.len(), 0);
        all.resize(from + 0x1_0000, 0);
        let answer = read(stream, all[from..].as_mut_ptr(), 0x1_0000, &raw mut done);
        all.truncate(from + done.min(0x1_0000) as usize);
        if answer < 0 {
            return Err(WIN32);
        }
        if done == 0 {
            return Ok(all);
        }
    }
}
fn write_all(stream: *mut Stream, bytes: &[u8]) -> Done {
    let table = get(get(stream.cast_const())?.table)?;
    // SAFETY: the fifth, which only reads what it is given.
    let write = unsafe { core::mem::transmute::<Word, Read>(table[4]) };
    for part in bytes.chunks(0x1_0000) {
        let mut done = 0;
        if write(stream, part.as_ptr().cast_mut(), part.len() as u32, &raw mut done) < 0 || done as usize != part.len() {
            return Err(WIN32);
        }
    }
    Ok(())
}
const NO_HANDLE: Word = Word::MAX;
fn file(name: *const u16) -> Result<Vec<u8>, u32> {
    if name.is_null() {
        return Err(INVALID);
    }
    // SAFETY: the program's name; what is written here has room.
    unsafe {
        let file = CreateFileW(name, 0x8000_0000, 7, 0, 3, 0x80, 0);
        if file == NO_HANDLE {
            // .NET knows a missing picture by this answer.
            return Err(NO_FILE);
        }
        let mut all = vec![0; GetFileSize(file, ptr::null_mut()).min(1 << 29) as usize];
        let mut done = 0;
        let good = ReadFile(file, all.as_mut_ptr(), all.len() as u32, &raw mut done, 0) != 0;
        CloseHandle(file);
        all.truncate(done as usize);
        if good { Ok(all) } else { Err(WIN32) }
    }
}
/// EncoderParameters, where a program gave some: its quality.
fn quality(parameters: *const u32) -> Result<u8, u32> {
    if parameters.is_null() {
        return Ok(75);
    }
    let first = parameters.wrapping_byte_add(size_of::<Word>()).cast::<Guid>();
    let step = 24 + size_of::<Word>();
    for n in 0..get(parameters)?.min(16) as usize {
        let one = first.wrapping_byte_add(n * step);
        if get(one)? == QUALITY {
            let value = get(one.wrapping_byte_add(24).cast::<*const u32>())?;
            return Ok(get(value)?.min(100) as u8);
        }
    }
    Ok(75)
}
fn saved(image: &Image, codec: *const Guid, parameters: *const u32) -> Result<Vec<u8>, u32> {
    let alpha = pixel::has_alpha(image.format);
    let mut all = Vec::with_capacity(image.width * image.height);
    (0..image.height).for_each(|y| all.extend((0..image.width).map(|x| image.pixel(x, y))));
    match get(codec)? {
        c if c == codec_id(0) => Ok(files::write_bmp(image.width, image.height, &all, alpha, image.dots)),
        c if c == codec_id(6) => files::write_png(image.width, image.height, &all, alpha, image.dots).ok_or(NO_MEMORY),
        c if c == codec_id(1) => {
            // There is nothing behind it but black.
            all.iter_mut().for_each(|c| *c = strong(*c) | 0xff00_0000);
            files::write_jpeg(image.width, image.height, &all, quality(parameters)?).ok_or(NO_MEMORY)
        }
        _ => Err(UNKNOWN_IMAGE),
    }
}
fn save(name: *const u16, bytes: &[u8]) -> Done {
    // SAFETY: as in `file`.
    unsafe {
        let file = CreateFileW(name, 0x4000_0000, 0, 0, 2, 0x80, 0);
        if file == NO_HANDLE {
            return Err(WIN32);
        }
        let mut done = 0;
        let good = WriteFile(file, bytes.as_ptr(), bytes.len() as u32, &raw mut done, 0) != 0 && done as usize == bytes.len();
        CloseHandle(file);
        if good { Ok(()) } else { Err(WIN32) }
    }
}
fn load(to: *mut Its<Image>, bytes: Result<Vec<u8>, u32>) -> Done {
    make(to, Image::of_file(&bytes?)?)
}

#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetObjectW(object: Word, bytes: i32, to: *mut c_void) -> i32;
    fn GetDIBits(dc: Word, bitmap: Word, from: u32, count: u32, to: *mut u32, info: *mut Info, usage: u32) -> i32;
    pub fn CreateDIBSection(dc: Word, info: *const Info, usage: u32, to: *mut *mut u32, section: Word, from: u32) -> Word;
    pub fn CreateCompatibleDC(dc: Word) -> Word;
    pub fn DeleteDC(dc: Word) -> i32;
    pub fn DeleteObject(object: Word) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetIconInfo(icon: Word, to: *mut IconInfo) -> i32;
    fn CreateIconIndirect(from: *const IconInfo) -> Word;
    fn LoadBitmapW(module: Word, name: *const u16) -> Word;
}
/// BITMAP
#[repr(C)]
#[derive(Default)]
struct Object {
    kind: i32,
    width: i32,
    height: i32,
    row: i32,
    planes: u16,
    bits: u16,
    at: Word,
}
/// ICONINFO
#[repr(C)]
#[derive(Default)]
struct IconInfo {
    icon: i32,
    x: u32,
    y: u32,
    mask: Word,
    colour: Word,
}
/// BITMAPINFOHEADER and room for colours or masks
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Info {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    packed: u32,
    rest: [u32; 5],
    colours: [u32; 4],
}
pub const fn info(width: usize, height: usize) -> Info {
    // Rows from the top down.
    Info { size: 40, width: width as i32, height: -(height as i32), planes: 1, bits: 32, packed: 0, rest: [0; 5], colours: [0; 4] }
}
fn from_gdi(bitmap: Word) -> Result<Image, u32> {
    let mut object = Object::default();
    // SAFETY: a bitmap of the program's, and room for its rows.
    unsafe {
        if GetObjectW(bitmap, size_of::<Object>() as i32, (&raw mut object).cast()) == 0 || object.width <= 0 || object.height == 0 {
            return Err(INVALID);
        }
        let (width, height) = (object.width as usize, object.height.unsigned_abs() as usize);
        let mut all = vec![0u32; width * height];
        let dc = CreateCompatibleDC(0);
        let got = GetDIBits(dc, bitmap, 0, height as u32, all.as_mut_ptr(), &mut info(width, height), 0);
        DeleteDC(dc);
        if got == 0 {
            return Err(INVALID);
        }
        let mut image = Image::new(width, height, RGB32)?;
        all.chunks(width).enumerate().for_each(|(y, row)| row.iter().enumerate().for_each(|(x, c)| image.set(x, y, *c)));
        Ok(image)
    }
}
/// Pixels as a bitmap of GDI's.
fn to_gdi(width: usize, height: usize, pixels: &[u32]) -> Result<Word, u32> {
    let mut bits = ptr::null_mut();
    // SAFETY: the new bitmap has as many pixels.
    unsafe {
        let bitmap = CreateDIBSection(0, &info(width, height), 0, &raw mut bits, 0, 0);
        if bitmap == 0 || bits.is_null() {
            return Err(NO_MEMORY);
        }
        ptr::copy_nonoverlapping(pixels.as_ptr(), bits, width * height);
        Ok(bitmap)
    }
}
/// Pixels as in a file, that stay where the program has them.
fn from_dib(from: *const Info, bits: *mut u8) -> Result<Image, u32> {
    let head = get(from)?;
    let (width, height) = (usize::try_from(head.width).map_err(|_| INVALID)?, head.height.unsigned_abs() as usize);
    let masks = head.packed == 3;
    if head.size < 40 || width == 0 || height == 0 || bits.is_null() || !matches!(head.packed, 0 | 3) {
        return Err(INVALID);
    }
    let format = match head.bits {
        1 => pixel::ONE,
        4 => FOUR,
        8 => pixel::EIGHT,
        16 if masks && head.colours[1] == 0x7e0 => RGB565,
        16 => RGB555,
        24 => RGB24,
        32 => RGB32,
        _ => return Err(INVALID),
    };
    let stride = pixel::stride(width, format) as isize;
    let (first, step) = if head.height > 0 { (bits.wrapping_offset(stride * (height as isize - 1)), -stride) } else { (bits, stride) };
    let mut image = Image::with(width, height, format, step, Bits::Theirs(first));
    if pixel::indexed(format) {
        let most = 1 << head.bits;
        let count = if head.rest[3] == 0 { most } else { head.rest[3].min(most) };
        let colours = from.wrapping_byte_add(head.size as usize).cast::<u32>();
        image.palette = (0..count as usize).map(|n| get(colours.wrapping_add(n)).map(|c| c | 0xff00_0000)).collect::<Result<_, _>>()?;
    }
    // The program may free it afterwards.
    Ok(image.copy())
}
fn icon(from: Word) -> Result<Image, u32> {
    let mut info = IconInfo::default();
    // SAFETY: an icon of the program's.
    if unsafe { GetIconInfo(from, &raw mut info) } == 0 {
        return Err(INVALID);
    }
    let made = (|| {
        let mask = from_gdi(info.mask)?;
        // Without colours the mask has both, one above the other.
        let colour = if info.colour == 0 { None } else { Some(from_gdi(info.colour)?) };
        let (width, height) = colour.as_ref().map_or((mask.width, mask.height / 2), |c| (c.width, c.height));
        let mut image = Image::new(width, height, ARGB)?;
        let clear = colour.as_ref().is_none_or(|c| (0..height).all(|y| c.row(y).as_chunks::<4>().0.iter().all(|p| p[3] == 0)));
        for y in 0..height {
            for x in 0..width {
                let c = match &colour {
                    Some(c) if !clear => pixel::read(c.row(y), x, ARGB, &[]),
                    from => {
                        let c = from.as_ref().map_or_else(|| mask.pixel(x, y + height), |c| c.pixel(x, y));
                        if x < mask.width && mask.pixel(x, y) & 0xff_ffff != 0 { 0 } else { c }
                    }
                };
                image.set(x, y, c);
            }
        }
        Ok(image)
    })();
    // SAFETY: both were made for this call.
    unsafe {
        DeleteObject(info.mask);
        DeleteObject(info.colour);
    }
    made
}

fn hold(image: &mut Image, part: [i32; 4], flags: u32, format: u32, to: *mut Data) -> Done {
    if image.held.is_some() {
        return Err(WRONG_STATE);
    }
    let format = if format == 0 { image.format } else { format };
    let [left, top, width, height] = part;
    if left < 0 || top < 0 || width <= 0 || height <= 0 || left as usize + width as usize > image.width || top as usize + height as usize > image.height || !pixel::known(format) || flags & 7 == 0 {
        return Err(INVALID);
    }
    let part = part.map(|n| n as usize);
    let [left, top, width, height] = part;
    let mut data = Data { width: width as u32, height: height as u32, stride: image.stride as i32, format, scan: ptr::null_mut(), kept: 0 };
    let mut room = None;
    if format == image.format && flags & 4 == 0 && (left * pixel::bits(format)).is_multiple_of(8) {
        data.scan = image.first().wrapping_offset(top as isize * image.stride).wrapping_add(left * pixel::bits(format) / 8);
    } else {
        if flags & 4 != 0 {
            let theirs = get(to)?;
            if theirs.scan.is_null() {
                return Err(INVALID);
            }
            (data.stride, data.scan) = (theirs.stride, theirs.scan);
        } else {
            data.stride = pixel::stride(width, format) as i32;
            let all = room.insert(vec![0u8; data.stride as usize * height]);
            data.scan = all.as_mut_ptr();
        }
        if flags & 1 != 0 {
            let palette = if format == image.format { image.palette.clone() } else { pixel::palette(format) };
            for y in 0..height {
                let row = line(&data, y, width);
                for x in 0..width {
                    pixel::write(row, x, format, &palette, image.pixel(left + x, top + y));
                }
            }
        }
    }
    let copied = room.is_some() || flags & 4 != 0;
    data.kept = copied.into();
    image.held = Some(Held { part, format, writes: flags & 2 != 0 && copied, room });
    put(to, data)
}
/// A row of what a program holds.
fn line(data: &Data, y: usize, width: usize) -> &'static mut [u8] {
    // SAFETY: the program or `hold` said that so many rows are there.
    unsafe { core::slice::from_raw_parts_mut(data.scan.wrapping_offset(y as isize * data.stride as isize), (width * pixel::bits(data.format)).div_ceil(8)) }
}
fn free(image: &mut Image, data: *const Data) -> Done {
    let held = image.held.take().ok_or(WRONG_STATE)?;
    if held.writes {
        let mut data = get(data)?;
        data.format = held.format;
        let [left, top, width, height] = held.part;
        let palette = if held.format == image.format { image.palette.clone() } else { pixel::palette(held.format) };
        for y in 0..height {
            let row = line(&data, y, width);
            for x in 0..width {
                image.set(left + x, top + y, pixel::read(row, x, held.format, &palette));
            }
        }
    }
    drop(held.room);
    Ok(())
}
fn turned(image: &mut Image, how: u32) -> Done {
    if how > 7 {
        return Err(INVALID);
    }
    // Quarters around, and then left to right.
    let (quarters, flips) = (how & 3, how & 4 != 0);
    let (w, h) = (image.width, image.height);
    let (width, height) = if quarters & 1 == 1 { (h, w) } else { (w, h) };
    let mut new = Image::new(width, height, image.format)?;
    new.palette = image.palette.clone();
    for y in 0..h {
        for x in 0..w {
            let (a, b) = match quarters { 0 => (x, y), 1 => (h - 1 - y, x), 2 => (w - 1 - x, h - 1 - y), _ => (y, w - 1 - x) };
            new.set(if flips { width - 1 - a } else { a }, b, image.pixel(x, y));
        }
    }
    (new.dots, new.kind, new.properties, new.flags) = (if quarters & 1 == 1 { (image.dots.1, image.dots.0) } else { image.dots }, image.kind, core::mem::take(&mut image.properties), image.flags);
    *image = new;
    Ok(())
}
fn small(image: &Image, width: u32, height: u32) -> Result<Image, u32> {
    let (width, height) = if width == 0 || height == 0 { (120, 120) } else { (width as usize, height as usize) };
    let mut new = Image::new(width, height, PARGB)?;
    let by = wolfos_cocoa::shape::Point { x: image.width as f64 / width as f64, y: image.height as f64 / height as f64 };
    let all = image.all();
    let from = scale::Picture { pixels: &all, width: image.width, part: [0, 0, image.width, image.height] };
    let at = wolfos_cocoa::shape::Point { x: by.x / 2., y: by.y / 2. };
    let pixels = scale::upright(from, (width, height), at, by, How::Linear);
    pixels.chunks(width).enumerate().for_each(|(y, row)| new.set_strong_row(y, 0, row));
    Ok(new)
}

/// ImageCodecInfo
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Codec {
    id: Guid,
    format: Guid,
    names: [*const u16; 5],
    flags: u32,
    version: u32,
    signatures: u32,
    length: u32,
    pattern: *const u8,
    mask: *const u8,
}
struct One {
    id: u32,
    format: u32,
    names: [&'static str; 5],
    start: &'static [u8],
}
const ENCODERS: usize = 3;
static CODECS: [One; 4] = [
    One { id: 0, format: 0xab, names: ["Built-in BMP Codec", "", "BMP", "*.BMP;*.DIB;*.RLE", "image/bmp"], start: b"BM" },
    One { id: 1, format: 0xae, names: ["Built-in JPEG Codec", "", "JPEG", "*.JPG;*.JPEG;*.JPE;*.JFIF", "image/jpeg"], start: b"\xff\xd8" },
    One { id: 6, format: 0xaf, names: ["Built-in PNG Codec", "", "PNG", "*.PNG", "image/png"], start: b"\x89PNG\r\n\x1a\n" },
    One { id: 2, format: 0xb0, names: ["Built-in GIF Codec", "", "GIF", "*.GIF", "image/gif"], start: b"GIF8" },
];
fn codecs_size(count: usize) -> usize {
    CODECS[..count].iter().map(|c| size_of::<Codec>() + 2 * c.names.iter().map(|n| n.len() + 1).sum::<usize>() + 2 * c.start.len()).sum()
}
fn codecs(count: usize, given: u32, size: u32, to: *mut Codec) -> Done {
    if given as usize != count || (size as usize) < codecs_size(count) || to.is_null() {
        return Err(INVALID);
    }
    // Texts first, which must lie at even places, then the other bytes.
    let mut at = to.wrapping_add(count).cast::<u16>();
    let mut last = at.wrapping_add(CODECS[..count].iter().flat_map(|c| c.names).map(|n| n.len() + 1).sum()).cast::<u8>();
    for (n, one) in CODECS[..count].iter().enumerate() {
        let names = one.names.map(|name| {
            let start = at;
            for unit in name.encode_utf16().chain([0]) {
                // SAFETY: there is room, as was checked.
                unsafe { at.write(unit) };
                at = at.wrapping_add(1);
            }
            start.cast_const()
        });
        let pattern = last;
        give(one.start, pattern)?;
        let mask = pattern.wrapping_add(one.start.len());
        give(&[0xff; 8][..one.start.len()], mask)?;
        last = mask.wrapping_add(one.start.len());
        // Reads, and writes; bitmaps; built in.
        let flags = 0x1_0006 | u32::from(n < ENCODERS);
        put(to.wrapping_add(n), Codec { id: codec_id(one.id), format: format_id(one.format), names, flags, version: 1, signatures: 1, length: one.start.len() as u32, pattern, mask })?;
    }
    Ok(())
}
fn property(image: Its<Image>, id: u32) -> Result<&'static mut Property, u32> {
    on(image)?.properties.iter_mut().find(|p| p.id == id).ok_or(NO_PROPERTY)
}
/// PropertyItem
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Item {
    id: u32,
    length: u32,
    kind: u16,
    value: *const u8,
}

flat! {
    fn GdipLoadImageFromFile(name: *const u16, to: *mut Its<Image>) { load(to, file(name))?; }
    fn GdipLoadImageFromFileICM(name: *const u16, to: *mut Its<Image>) { load(to, file(name))?; }
    fn GdipCreateBitmapFromFile(name: *const u16, to: *mut Its<Image>) { load(to, file(name))?; }
    fn GdipCreateBitmapFromFileICM(name: *const u16, to: *mut Its<Image>) { load(to, file(name))?; }
    fn GdipLoadImageFromStream(from: *mut Stream, to: *mut Its<Image>) { load(to, all_of(from))?; }
    fn GdipLoadImageFromStreamICM(from: *mut Stream, to: *mut Its<Image>) { load(to, all_of(from))?; }
    fn GdipCreateBitmapFromStream(from: *mut Stream, to: *mut Its<Image>) { load(to, all_of(from))?; }
    fn GdipCreateBitmapFromStreamICM(from: *mut Stream, to: *mut Its<Image>) { load(to, all_of(from))?; }
    fn GdipCreateBitmapFromScan0(width: i32, height: i32, stride: i32, format: u32, scan: *mut u8, to: *mut Its<Image>) {
        let (w, h) = (usize::try_from(width).map_err(|_| INVALID)?, usize::try_from(height).map_err(|_| INVALID)?);
        if scan.is_null() { make(to, Image::new(w, h, format)?)?; return Ok(()) }
        if w == 0 || h == 0 || !pixel::known(format) || (stride.unsigned_abs() as usize) < (w * pixel::bits(format)).div_ceil(8) { return Err(INVALID) }
        make(to, Image::with(w, h, format, stride as isize, Bits::Theirs(scan)))?;
    }
    fn GdipCreateBitmapFromGraphics(width: i32, height: i32, like: Its<Graphics>, to: *mut Its<Image>) {
        let dots = on(like)?.dots;
        let mut image = Image::new(usize::try_from(width).map_err(|_| INVALID)?, usize::try_from(height).map_err(|_| INVALID)?, PARGB)?;
        image.dots = dots;
        make(to, image)?;
    }
    fn GdipCreateBitmapFromHBITMAP(bitmap: Word, _palette: Word, to: *mut Its<Image>) { make(to, from_gdi(bitmap)?)?; }
    fn GdipCreateBitmapFromGdiDib(info: *const Info, bits: *mut u8, to: *mut Its<Image>) { make(to, from_dib(info, bits)?)?; }
    fn GdipCreateBitmapFromHICON(from: Word, to: *mut Its<Image>) { make(to, icon(from)?)?; }
    fn GdipCreateBitmapFromResource(module: Word, name: *const u16, to: *mut Its<Image>) {
        // SAFETY: the program's module; the bitmap is only used here.
        unsafe {
            let bitmap = LoadBitmapW(module, name);
            if bitmap == 0 { return Err(INVALID) }
            let image = from_gdi(bitmap);
            DeleteObject(bitmap);
            make(to, image?)?;
        }
    }
    fn GdipCreateHBITMAPFromBitmap(image: Its<Image>, to: *mut Word, behind: u32) {
        let image = on(image)?;
        let mut all = image.all();
        if pixel::has_alpha(image.format) { all.iter_mut().for_each(|c| *c = drawing::over(*c, strong(behind), 255)); }
        put(to, to_gdi(image.width, image.height, &all)?)?;
    }
    fn GdipCreateHICONFromBitmap(image: Its<Image>, to: *mut Word) {
        let image = on(image)?;
        let all: Vec<u32> = (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))).map(|(x, y)| image.pixel(x, y)).collect();
        let mask: Vec<u32> = all.iter().map(|c| if c >> 24 == 0 { 0xff_ffff } else { 0 }).collect();
        let info = IconInfo { icon: 1, x: 0, y: 0, mask: to_gdi(image.width, image.height, &mask)?, colour: to_gdi(image.width, image.height, &all)? };
        // SAFETY: both bitmaps are this call's own.
        unsafe {
            let icon = CreateIconIndirect(&raw const info);
            DeleteObject(info.mask);
            DeleteObject(info.colour);
            if icon == 0 { return Err(WIN32) }
            put(to, icon)?;
        }
    }
    fn GdipCloneImage(from: Its<Image>, to: *mut Its<Image>) { make(to, on(from)?.copy())?; }
    fn GdipCloneBitmapArea(x: f32, y: f32, w: f32, h: f32, format: u32, from: Its<Image>, to: *mut Its<Image>) { cut([x, y, w, h].map(|n| n as i32), format, from, to)?; }
    fn GdipCloneBitmapAreaI(x: i32, y: i32, w: i32, h: i32, format: u32, from: Its<Image>, to: *mut Its<Image>) { cut([x, y, w, h], format, from, to)?; }
    fn GdipDisposeImage(at: Its<Image>) { end(at)?; }
    fn GdipSaveImageToFile(at: Its<Image>, name: *const u16, codec: *const Guid, how: *const u32) { let image = on(at)?; if name.is_null() { return Err(INVALID) } save(name, &saved(image, codec, how)?)?; }
    fn GdipSaveImageToStream(at: Its<Image>, to: *mut Stream, codec: *const Guid, how: *const u32) { write_all(to, &saved(on(at)?, codec, how)?)?; }
    // Files of several pictures are not written.
    fn GdipSaveAdd(at: Its<Image>, _how: *const u32) { on(at)?; return Err(NOT_MADE) }
    fn GdipSaveAddImage(at: Its<Image>, _more: Its<Image>, _how: *const u32) { on(at)?; return Err(NOT_MADE) }
    fn GdipGetEncoderParameterListSize(at: Its<Image>, _codec: *const Guid, _to: *mut u32) { on(at)?; return Err(NOT_MADE) }
    fn GdipGetEncoderParameterList(at: Its<Image>, _codec: *const Guid, _size: u32, _to: *mut u32) { on(at)?; return Err(NOT_MADE) }

    fn GdipGetImageType(at: Its<Image>, to: *mut u32) { on(at)?; put(to, 1)?; }
    fn GdipGetImageWidth(at: Its<Image>, to: *mut u32) { put(to, on(at)?.width as u32)?; }
    fn GdipGetImageHeight(at: Its<Image>, to: *mut u32) { put(to, on(at)?.height as u32)?; }
    fn GdipGetImageDimension(at: Its<Image>, width: *mut f32, height: *mut f32) { let i = on(at)?; put(width, i.width as f32)?; put(height, i.height as f32)?; }
    fn GdipGetImageBounds(at: Its<Image>, to: *mut Field, unit: *mut u32) { let i = on(at)?; put(to, field(0., 0., i.width as f32, i.height as f32))?; put(unit, 2)?; }
    fn GdipGetImageHorizontalResolution(at: Its<Image>, to: *mut f32) { put(to, on(at)?.dots.0)?; }
    fn GdipGetImageVerticalResolution(at: Its<Image>, to: *mut f32) { put(to, on(at)?.dots.1)?; }
    fn GdipBitmapSetResolution(at: Its<Image>, x: f32, y: f32) { if !(x > 0. && y > 0.) { return Err(INVALID) } on(at)?.dots = (x, y); }
    fn GdipGetImagePixelFormat(at: Its<Image>, to: *mut u32) { put(to, on(at)?.format)?; }
    fn GdipGetImageFlags(at: Its<Image>, to: *mut u32) { put(to, on(at)?.flags)?; }
    fn GdipGetImageRawFormat(at: Its<Image>, to: *mut Guid) {
        put(to, format_id(match on(at)?.kind { Kind::Memory => 0xaa, Kind::Bmp => 0xab, Kind::Jpeg => 0xae, Kind::Gif => 0xb0, Kind::Png => 0xaf }))?;
    }
    fn GdipImageForceValidation(at: Its<Image>) { on(at)?; }
    fn GdipGetImageThumbnail(at: Its<Image>, width: u32, height: u32, to: *mut Its<Image>, _ask: Word, _with: Word) { make(to, small(on(at)?, width, height)?)?; }
    fn GdipImageRotateFlip(at: Its<Image>, how: u32) { turned(on(at)?, how)?; }
    fn GdipBitmapGetPixel(at: Its<Image>, x: i32, y: i32, to: *mut u32) { let i = on(at)?; if x < 0 || y < 0 || x as usize >= i.width || y as usize >= i.height { return Err(INVALID) } put(to, i.pixel(x as usize, y as usize))?; }
    fn GdipBitmapSetPixel(at: Its<Image>, x: i32, y: i32, colour: u32) { let i = on(at)?; if x < 0 || y < 0 || x as usize >= i.width || y as usize >= i.height || pixel::indexed(i.format) { return Err(INVALID) } i.set(x as usize, y as usize, colour); }
    fn GdipBitmapLockBits(at: Its<Image>, part: *const [i32; 4], flags: u32, format: u32, to: *mut Data) {
        let image = on(at)?;
        let part = if part.is_null() { [0, 0, image.width as i32, image.height as i32] } else { get(part)? };
        hold(image, part, flags, format, to)?;
    }
    fn GdipBitmapUnlockBits(at: Its<Image>, data: *const Data) { free(on(at)?, data)?; }
    fn GdipBitmapConvertFormat(at: Its<Image>, format: u32, _how: u32, _palette_kind: u32, palette: *const u32, _edge: f32) {
        let image = on(at)?;
        if !pixel::known(format) { return Err(INVALID) }
        let mut new = Image::new(image.width, image.height, format)?;
        if !palette.is_null() && pixel::indexed(format) { new.palette = read_palette(palette)?; }
        for y in 0..image.height { for x in 0..image.width { new.set(x, y, image.pixel(x, y)); } }
        (new.dots, new.kind, new.properties) = (image.dots, image.kind, core::mem::take(&mut image.properties));
        *image = new;
    }

    fn GdipGetImagePaletteSize(at: Its<Image>, to: *mut i32) { put(to, 8 + 4 * on(at)?.palette.len() as i32)?; }
    fn GdipGetImagePalette(at: Its<Image>, to: *mut u32, size: i32) {
        let palette = &on(at)?.palette;
        if (size.max(0) as usize) < 8 + 4 * palette.len() { return Err(INVALID) }
        put(to, palette.iter().any(|c| c >> 24 != 255).into())?;
        put(to.wrapping_add(1), palette.len() as u32)?;
        give(palette, to.wrapping_add(2))?;
    }
    fn GdipSetImagePalette(at: Its<Image>, from: *const u32) { on(at)?.palette = read_palette(from)?; }

    fn GdipImageGetFrameDimensionsCount(at: Its<Image>, to: *mut u32) { on(at)?; put(to, 1)?; }
    fn GdipImageGetFrameDimensionsList(at: Its<Image>, to: *mut Guid, count: u32) { let i = on(at)?; if count != 1 { return Err(INVALID) } put(to, if i.kind == Kind::Gif { TIME } else { PAGE })?; }
    fn GdipImageGetFrameCount(at: Its<Image>, way: *const Guid, to: *mut u32) { let i = on(at)?; if !way.is_null() && ![TIME, PAGE].contains(&get(way)?) { return Err(WIN32) } put(to, i.frames.len().max(1) as u32)?; }
    fn GdipImageSelectActiveFrame(at: Its<Image>, _way: *const Guid, n: u32) {
        let i = on(at)?;
        if n as usize >= i.frames.len().max(1) { return Err(WIN32) }
        i.show(n as usize);
    }

    fn GdipGetPropertyCount(at: Its<Image>, to: *mut u32) { put(to, on(at)?.properties.len() as u32)?; }
    fn GdipGetPropertyIdList(at: Its<Image>, count: u32, to: *mut u32) { let all = &on(at)?.properties; if count as usize != all.len() { return Err(INVALID) } give(&all.iter().map(|p| p.id).collect::<Vec<_>>(), to)?; }
    fn GdipGetPropertyItemSize(at: Its<Image>, id: u32, to: *mut u32) { put(to, (size_of::<Item>() + property(at, id)?.value.len()) as u32)?; }
    fn GdipGetPropertyItem(at: Its<Image>, id: u32, size: u32, to: *mut Item) {
        let p = property(at, id)?;
        if (size as usize) < size_of::<Item>() + p.value.len() { return Err(INVALID) }
        let value = to.wrapping_add(1).cast::<u8>();
        put(to, Item { id, length: p.value.len() as u32, kind: p.kind, value })?;
        give(&p.value, value)?;
    }
    fn GdipGetPropertySize(at: Its<Image>, bytes: *mut u32, count: *mut u32) { let all = &on(at)?.properties; put(bytes, all.iter().map(|p| size_of::<Item>() + p.value.len()).sum::<usize>() as u32)?; put(count, all.len() as u32)?; }
    fn GdipGetAllPropertyItems(at: Its<Image>, bytes: u32, count: u32, to: *mut Item) {
        let all = &on(at)?.properties;
        if count as usize != all.len() || bytes as usize != all.iter().map(|p| size_of::<Item>() + p.value.len()).sum::<usize>() { return Err(INVALID) }
        let mut value = to.wrapping_add(all.len()).cast::<u8>();
        for (n, p) in all.iter().enumerate() {
            put(to.wrapping_add(n), Item { id: p.id, length: p.value.len() as u32, kind: p.kind, value })?;
            give(&p.value, value)?;
            value = value.wrapping_add(p.value.len());
        }
    }
    fn GdipSetPropertyItem(at: Its<Image>, from: *const Item) { let item = get(from)?; let value = list(item.value, item.length.min(1 << 24) as i32)?.to_vec(); on(at)?.property(item.id, item.kind, value); }
    fn GdipRemovePropertyItem(at: Its<Image>, id: u32) { property(at, id)?; on(at)?.properties.retain(|p| p.id != id); }

    fn GdipGetImageEncodersSize(count: *mut u32, size: *mut u32) { put(count, ENCODERS as u32)?; put(size, codecs_size(ENCODERS) as u32)?; }
    fn GdipGetImageEncoders(count: u32, size: u32, to: *mut Codec) { codecs(ENCODERS, count, size, to)?; }
    fn GdipGetImageDecodersSize(count: *mut u32, size: *mut u32) { put(count, CODECS.len() as u32)?; put(size, codecs_size(CODECS.len()) as u32)?; }
    fn GdipGetImageDecoders(count: u32, size: u32, to: *mut Codec) { codecs(CODECS.len(), count, size, to)?; }
}
fn cut(part: [i32; 4], format: u32, from: Its<Image>, to: *mut Its<Image>) -> Done {
    let image = on(from)?;
    let format = if format == 0 { image.format } else { format };
    if part.iter().any(|n| *n < 0) || part[2] == 0 || part[3] == 0 {
        return Err(NO_MEMORY);
    }
    make(to, image.part(part.map(|n| n as usize), format)?)
}
fn read_palette(from: *const u32) -> Result<Vec<u32>, u32> {
    let count = get(from.wrapping_add(1))?;
    if !(1..=256).contains(&count) {
        return Err(INVALID);
    }
    Ok(list(from.wrapping_add(2), count as i32)?.to_vec())
}
/// The part of a picture that is there, and what remains of where it goes.
pub fn there(image: &Image, part: Field) -> Option<Field> {
    common(field(0., 0., image.width as f32, image.height as f32), part)
}

/// How colours are changed: for all, pictures, brushes, pens and texts.
#[derive(Clone, Default)]
pub struct Attributes {
    effects: [Option<Effect>; 5],
    pub wrap: Wrap,
}
impl Known for Attributes { const KIND: u32 = 0x4174_7472; }
static NONE: Effect = Effect { off: false, table: None, greys: None, gamma: None, threshold: None, keys: None, instead: Vec::new() };
impl Attributes {
    pub fn of(&self, kind: usize) -> &Effect {
        self.effects[kind].as_ref().or(self.effects[0].as_ref()).unwrap_or(&NONE)
    }
    fn change(&mut self, kind: u32) -> Result<&mut Effect, u32> {
        Ok(self.effects.get_mut(kind as usize).ok_or(INVALID)?.get_or_insert_default())
    }
}
flat! {
    fn GdipCreateImageAttributes(to: *mut Its<Attributes>) { make(to, Attributes { wrap: Wrap::Clamp, ..Attributes::default() })?; }
    fn GdipCloneImageAttributes(from: Its<Attributes>, to: *mut Its<Attributes>) { make(to, on(from)?.clone())?; }
    fn GdipDisposeImageAttributes(at: Its<Attributes>) { end(at)?; }
    fn GdipSetImageAttributesToIdentity(at: Its<Attributes>, kind: u32) { *on(at)?.change(kind)? = Effect::default(); }
    fn GdipResetImageAttributes(at: Its<Attributes>, kind: u32) { on(at)?.change(kind)?; on(at)?.effects[kind as usize] = None; }
    fn GdipSetImageAttributesColorMatrix(at: Its<Attributes>, kind: u32, enable: i32, table: *const Table, greys: *const Table, flags: u32) {
        let e = on(at)?.change(kind)?;
        if enable == 0 { (e.table, e.greys) = (None, None); return Ok(()) }
        let table = get(table)?;
        let greys = match flags { 0 => None, 1 => Some(None), 2 => Some(Some(get(greys)?)), _ => return Err(INVALID) };
        (e.table, e.greys) = (Some(table), greys);
    }
    fn GdipSetImageAttributesThreshold(at: Its<Attributes>, kind: u32, enable: i32, edge: f32) { on(at)?.change(kind)?.threshold = (enable != 0).then_some(edge); }
    fn GdipSetImageAttributesGamma(at: Its<Attributes>, kind: u32, enable: i32, gamma: f32) { if enable != 0 && !(gamma > 0.) { return Err(INVALID) } on(at)?.change(kind)?.gamma = (enable != 0).then_some(gamma); }
    fn GdipSetImageAttributesNoOp(at: Its<Attributes>, kind: u32, enable: i32) { on(at)?.change(kind)?.off = enable != 0; }
    fn GdipSetImageAttributesColorKeys(at: Its<Attributes>, kind: u32, enable: i32, low: u32, high: u32) { on(at)?.change(kind)?.keys = (enable != 0).then_some((low, high)); }
    fn GdipSetImageAttributesRemapTable(at: Its<Attributes>, kind: u32, enable: i32, count: u32, from: *const [u32; 2]) {
        let all = if enable == 0 { Vec::new() } else { list(from, count.min(1 << 16) as i32)?.iter().map(|p| (p[0], p[1])).collect() };
        on(at)?.change(kind)?.instead = all;
    }
    fn GdipSetImageAttributesWrapMode(at: Its<Attributes>, how: u32, _colour: u32, _clamp: i32) { on(at)?.wrap = Wrap::of(how).ok_or(INVALID)?; }
    // Colours of printers are not known here.
    fn GdipSetImageAttributesOutputChannel(at: Its<Attributes>, _kind: u32, enable: i32, _channel: u32) { on(at)?; if enable != 0 { return Err(NOT_MADE) } }
    fn GdipSetImageAttributesOutputChannelColorProfile(at: Its<Attributes>, _kind: u32, enable: i32, _name: *const u16) { on(at)?; if enable != 0 { return Err(NOT_MADE) } }
    fn GdipSetImageAttributesICMMode(at: Its<Attributes>, _on: i32) { on(at)?; }
    fn GdipGetImageAttributesAdjustedPalette(at: Its<Attributes>, palette: *mut u32, kind: u32) {
        let new: Vec<u32> = read_palette(palette)?.into_iter().map(|c| on(at).map_or(c, |a| a.of(kind.min(4) as usize).of(c))).collect();
        give(&new, palette.wrapping_add(2))?;
    }
}
