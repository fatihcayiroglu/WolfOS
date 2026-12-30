//! Pictures whose bytes a program writes itself.

use alloc::{rc::Rc, vec, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::things;
use crate::{
    found::constant,
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept},
    raw::{self, get},
};
use wolfos_cocoa::{
    paint::{Canvas, Colour, Samples},
    shape::{Rect, Size},
};

#[derive(Default)]
struct Rep {
    size: Cell<Size>,
    form: Cell<Samples>,
    /// Another one with the same bytes may have another colour space.
    bytes: RefCell<Rc<Bytes>>,
}
keeps!(Rep);
/// The program has a pointer to them: they stay where they are.
#[derive(Default)]
struct Bytes {
    /// Where the program has them, if it gave some.
    given: usize,
    count: usize,
    own: RefCell<Vec<u8>>,
}
impl Bytes {
    fn place(&self) -> *mut u8 {
        if self.given == 0 { self.own.borrow_mut().as_mut_ptr() } else { self.given as *mut u8 }
    }
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSImageRep", parent: "NSObject", keeps: keeping::<Rep>(), does: does! {
        "size" size; "setSize:" set_size; "pixelsWide" wide; "pixelsHigh" high; "hasAlpha" alpha; "bitsPerSample" bits; "colorSpaceName" space; "drawInRect:" draw; "draw" draw_whole;
    }, class_does: &[] },
    Own { name: "NSBitmapImageRep", parent: "NSImageRep", keeps: None, does: does! {
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:" init;
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bitmapFormat:bytesPerRow:bitsPerPixel:" init_format;
        "initWithCGImage:" init_picture; "bitmapData" data; "bytesPerRow" row; "samplesPerPixel" samples; "bitsPerPixel" pixel; "bytesPerPlane" plane; "isPlanar" super::no;
        "numberOfPlanes" planes; "bitmapFormat" format; "bitmapImageRepByRetaggingWithColorSpace:" same_bytes; "bitmapImageRepByConvertingToColorSpace:renderingIntent:" same_bytes;
        "CGImage" picture; "colorAtX:y:" colour; "setColor:atX:y:" set_colour; "copyWithZone:" copy;
    }, class_does: &[] },
];

fn of(object: Id) -> &'static Rep {
    kept::<Rep>(object)
}
fn bytes(object: Id) -> &'static mut [u8] {
    let all = of(object).bytes.borrow().clone();
    raw::room(all.place(), all.count)
}
#[allow(clippy::too_many_arguments)] // The method has them.
fn begin(object: Id, planes: *const usize, width: i64, height: i64, bits: i64, count: i64, alpha: bool, apart: bool, format: usize, row: i64, pixel: i64) -> Id {
    let form = Samples {
        width: width.max(0) as usize,
        height: height.max(0) as usize,
        count: count.max(0) as usize,
        row: if row > 0 { row as usize } else { width.max(0) as usize * count.max(0) as usize },
        pixel: if pixel > 0 { pixel as usize / 8 } else { count.max(0) as usize },
        alpha,
        first: format & 1 != 0,
        plain: format & 2 != 0,
    };
    let size = form.bytes().filter(|_| bits == 8 && !apart && format & !3 == 0);
    let Some(size) = size else {
        crate::say(&alloc::format!("a picture of {width}x{height} with {count} samples of {bits} bits, format {format}, can not be made"));
        objc::release(object);
        return null_mut();
    };
    let given = if planes.is_null() { 0 } else { get(planes) };
    let own = if given == 0 { vec![0u8; size] } else { Vec::new() };
    let kept = of(object);
    kept.form.set(form);
    kept.size.set(Size { width: form.width as f64, height: form.height as f64 });
    kept.bytes.replace(Rc::new(Bytes { given, count: size, own: RefCell::new(own) }));
    object
}
#[allow(clippy::too_many_arguments)] // The method has them.
extern "C" fn init(object: Id, _: Sel, planes: *const usize, width: i64, height: i64, bits: i64, count: i64, alpha: bool, apart: bool, _: Id, row: i64, pixel: i64) -> Id {
    begin(object, planes, width, height, bits, count, alpha, apart, 0, row, pixel)
}
#[allow(clippy::too_many_arguments)] // The method has them.
extern "C" fn init_format(object: Id, _: Sel, planes: *const usize, width: i64, height: i64, bits: i64, count: i64, alpha: bool, apart: bool, _: Id, format: usize, row: i64, pixel: i64) -> Id {
    begin(object, planes, width, height, bits, count, alpha, apart, format, row, pixel)
}
extern "C" fn init_picture(object: Id, _: Sel, picture: Id) -> Id {
    let from = graph::picture_of(picture);
    begin(object, core::ptr::null(), from.width as i64, from.height as i64, 8, 4, true, false, 0, 0, 0);
    let bytes = bytes(object);
    for (to, pixel) in bytes.chunks_exact_mut(4).zip(&from.pixels) {
        let [alpha, red, green, blue] = pixel.to_be_bytes();
        to.copy_from_slice(&[red, green, blue, alpha]);
    }
    object
}
extern "C" fn copy(object: Id, name: Sel, _: usize) -> Id {
    let new = objc::retain(same_bytes(object, name, null_mut()));
    let own = bytes(object).to_vec();
    of(new).bytes.replace(Rc::new(Bytes { given: 0, count: own.len(), own: RefCell::new(own) }));
    new
}
/// There is one colour space here, so that no byte is another in the new one.
extern "C" fn same_bytes(object: Id, _: Sel, _: Id) -> Id {
    let new = objc::create(objc::class("NSBitmapImageRep"), 0);
    let kept = of(object);
    of(new).size.set(kept.size.get());
    of(new).form.set(kept.form.get());
    of(new).bytes.replace(kept.bytes.borrow().clone());
    objc::autorelease(new)
}
pub extern "C" fn size(object: Id, _: Sel) -> Size {
    of(object).size.get()
}
extern "C" fn set_size(object: Id, _: Sel, new: Size) {
    of(object).size.set(new);
}
extern "C" fn wide(object: Id, _: Sel) -> i64 {
    of(object).form.get().width as i64
}
extern "C" fn high(object: Id, _: Sel) -> i64 {
    of(object).form.get().height as i64
}
extern "C" fn alpha(object: Id, _: Sel) -> bool {
    of(object).form.get().alpha
}
extern "C" fn bits(_: Id, _: Sel) -> i64 {
    8
}
extern "C" fn planes(_: Id, _: Sel) -> i64 {
    1
}
extern "C" fn space(_: Id, _: Sel) -> Id {
    get(constant("NSCalibratedRGBColorSpace").cast::<Id>())
}
extern "C" fn data(object: Id, _: Sel) -> *mut u8 {
    of(object).bytes.borrow().place()
}
extern "C" fn row(object: Id, _: Sel) -> i64 {
    of(object).form.get().row as i64
}
extern "C" fn samples(object: Id, _: Sel) -> i64 {
    of(object).form.get().count as i64
}
extern "C" fn pixel(object: Id, _: Sel) -> i64 {
    of(object).form.get().pixel as i64 * 8
}
extern "C" fn plane(object: Id, _: Sel) -> i64 {
    of(object).bytes.borrow().count as i64
}
extern "C" fn format(object: Id, _: Sel) -> usize {
    let form = of(object).form.get();
    usize::from(form.first) | usize::from(form.plain) << 1
}
/// As it is now: the program may write into it at any time.
pub fn canvas(object: Id) -> Option<Canvas> {
    of(object).form.get().canvas(bytes(object))
}
extern "C" fn picture(object: Id, _: Sel) -> Id {
    canvas(object).map_or(null_mut(), graph::new_picture)
}
extern "C" fn colour(object: Id, _: Sel, x: i64, y: i64) -> Id {
    let form = of(object).form.get();
    if x < 0 || y < 0 || x as usize >= form.width || y as usize >= form.height {
        return null_mut();
    }
    let [red, green, blue, alpha] = form.pixel_at(bytes(object), x as usize, y as usize).map(|part| f64::from(part) / 255.);
    graph::new_colour(Colour { red, green, blue, alpha })
}
extern "C" fn set_colour(object: Id, _: Sel, colour: Id, x: i64, y: i64) {
    let form = of(object).form.get();
    if x >= 0 && y >= 0 && (x as usize) < form.width && (y as usize) < form.height {
        let Colour { red, green, blue, alpha } = graph::colour_of(colour);
        form.set_pixel(bytes(object), x as usize, y as usize, [red, green, blue, alpha].map(|part| libm::round(part.clamp(0., 1.) * 255.) as u8));
    }
}
extern "C" fn draw(object: Id, _: Sel, into: Rect) -> bool {
    let Some(canvas) = canvas(object) else { return false };
    things::with_context(|context| graph::of(context).picture(&canvas, into, false));
    true
}
extern "C" fn draw_whole(object: Id, name: Sel) -> bool {
    let size = of(object).size.get();
    draw(object, name, Rect::new(0., 0., size.width, size.height))
}
