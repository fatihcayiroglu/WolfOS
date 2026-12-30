//! Colours, fonts, pictures, Bézier paths, and where all is drawn into.

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{Main, bitmap, look};
use crate::{
    fonts::{self, Look},
    found::{Held, list, one_for_all, table, text},
    graph::{self, colour_of, new_colour},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};
use wolfos_cocoa::{
    paint::Colour,
    path::{Cap, Join, Path, Stroke},
    shape::{Matrix, Point, Rect, Size},
    text::{after, letter, lines},
};

#[derive(Default)]
pub struct Font {
    pub size: Cell<f64>,
    pub bold: Cell<bool>,
    pub slanted: Cell<bool>,
    pub fixed: Cell<bool>,
}
keeps!(Font);
#[derive(Default)]
struct Image {
    size: Cell<Size>,
    picture: Held,
    /// The same picture in several sizes.
    forms: Held,
}
keeps!(Image);
#[derive(Default)]
struct Drawn {
    context: Held,
    flipped: Cell<bool>,
}
keeps!(Drawn);
struct Bezier {
    path: RefCell<Path>,
    how: Cell<Stroke>,
    odd: Cell<bool>,
}
impl Default for Bezier {
    fn default() -> Self {
        Self { path: RefCell::default(), how: Cell::new(Stroke::default()), odd: Cell::new(false) }
    }
}
keeps!(Bezier);

pub const CLASSES: &[Own] = &[
    Own { name: "NSColor", parent: "NSObject", keeps: keeping::<graph::Shade>(), does: does! {
        "CGColor" crate::block::same; "redComponent" part::<0>; "greenComponent" part::<1>; "blueComponent" part::<2>; "alphaComponent" part::<3>; "whiteComponent" white_part;
        "getRed:green:blue:alpha:" all_parts; "colorUsingColorSpace:" in_space; "colorUsingColorSpaceName:" in_space; "colorWithAlphaComponent:" with_alpha; "set" set_both; "setFill" set_fill;
        "setStroke" set_stroke; "copyWithZone:" crate::found::copy_is_itself; "colorSpace" space; "isEqual:" same_colour; "blendedColorWithFraction:ofColor:" blended;
    }, class_does: does! {
        "colorWithSRGBRed:green:blue:alpha:" rgb; "colorWithRed:green:blue:alpha:" rgb; "colorWithCalibratedRed:green:blue:alpha:" rgb; "colorWithDeviceRed:green:blue:alpha:" rgb;
        "colorWithGenericGamma22White:alpha:" gray; "colorWithCalibratedWhite:alpha:" gray; "colorWithDeviceWhite:alpha:" gray; "colorWithWhite:alpha:" gray; "colorWithCGColor:" from_cg;
        "colorWithHue:saturation:brightness:alpha:" hue; "colorWithCalibratedHue:saturation:brightness:alpha:" hue;
        "blackColor" plain::<0>; "whiteColor" plain::<0xffffff>; "redColor" plain::<0xff0000>; "greenColor" plain::<0x00ff00>; "blueColor" plain::<0x0000ff>; "cyanColor" plain::<0x00ffff>;
        "yellowColor" plain::<0xffff00>; "magentaColor" plain::<0xff00ff>; "orangeColor" plain::<0xff8000>; "purpleColor" plain::<0x800080>; "brownColor" plain::<0x996633>;
        "grayColor" plain::<0x808080>; "lightGrayColor" plain::<0xaaaaaa>; "darkGrayColor" plain::<0x555555>; "clearColor" clear;
        "controlColor" plain::<{ look::FACE }>; "windowBackgroundColor" plain::<{ look::GROUND }>; "controlBackgroundColor" plain::<{ look::PAPER }>; "textBackgroundColor" plain::<{ look::PAPER }>;
        "controlTextColor" plain::<{ look::INK }>; "textColor" plain::<{ look::INK }>; "labelColor" plain::<{ look::INK }>; "secondaryLabelColor" plain::<{ look::FAINT }>;
        "controlAlternatingRowBackgroundColors" stripes; "alternatingContentBackgroundColors" stripes; "disabledControlTextColor" plain::<{ look::OFF }>; "selectedControlColor" plain::<{ look::CHOSEN }>; "selectedTextBackgroundColor" plain::<{ look::CHOSEN }>;
        "selectedTextColor" plain::<{ look::INK }>; "gridColor" plain::<{ look::EDGE }>; "separatorColor" plain::<{ look::EDGE }>; "controlAccentColor" plain::<{ look::ACCENT }>;
        "alternateSelectedControlColor" plain::<{ look::ACCENT }>; "alternateSelectedControlTextColor" plain::<{ look::PAPER }>; "keyboardFocusIndicatorColor" plain::<{ look::ACCENT }>;
        "selectedMenuItemColor" plain::<{ look::ACCENT }>; "selectedMenuItemTextColor" plain::<{ look::PAPER }>; "placeholderTextColor" plain::<{ look::OFF }>;
    } },
    Own { name: "NSColorSpace", parent: "NSObject", keeps: None, does: does! { "CGColorSpace" crate::block::same; }, class_does: does! {
        "sRGBColorSpace" space_new; "genericRGBColorSpace" space_new; "deviceRGBColorSpace" space_new; "extendedSRGBColorSpace" space_new;
    } },
    Own { name: "NSFont", parent: "NSObject", keeps: keeping::<Font>(), does: does! {
        "pointSize" font_size; "fontName" font_name; "familyName" font_family; "displayName" font_shown; "ascender" font_up; "descender" font_down; "leading" font_leading; "capHeight" font_capital;
        "xHeight" font_small; "isFixedPitch" font_is_fixed; "copyWithZone:" crate::found::copy_is_itself; "isEqual:" same_font; "hash" font_hash; "set" crate::block::nothing;
        "maximumAdvancement" font_widest; "boundingRectForFont" font_bounds; "defaultLineHeightForFont" font_line;
    }, class_does: does! {
        "systemFontOfSize:" font_system; "systemFontOfSize:weight:" font_weight; "boldSystemFontOfSize:" font_bold; "labelFontOfSize:" font_system; "menuFontOfSize:" font_system;
        "menuBarFontOfSize:" font_system; "messageFontOfSize:" font_system; "userFontOfSize:" font_system; "titleBarFontOfSize:" font_system; "toolTipsFontOfSize:" font_system;
        "controlContentFontOfSize:" font_system; "userFixedPitchFontOfSize:" font_fixed; "monospacedSystemFontOfSize:weight:" font_fixed; "monospacedDigitSystemFontOfSize:weight:" font_weight;
        "fontWithName:size:" font_named; "systemFontSize" size_normal; "smallSystemFontSize" size_small; "labelFontSize" size_label; "systemFontSizeForControlSize:" size_for;
    } },
    Own { name: "NSImage", parent: "NSObject", keeps: keeping::<Image>(), does: does! {
        "initWithSize:" image_init; "init" image_init_plain; "initWithCGImage:size:" image_from; "addRepresentation:" image_add; "addRepresentations:" image_add_all; "removeRepresentation:" image_remove; "representations" image_forms; "size" image_size; "setSize:" image_set_size; "setTemplate:" super::ignored; "drawInRect:" image_draw;
        "drawInRect:fromRect:operation:fraction:" image_draw; "isValid" image_is_valid;
    }, class_does: does! { "imageNamed:" crate::found::none; } },
    Own { name: "NSGraphicsContext", parent: "NSObject", keeps: keeping::<Drawn>(), does: does! {
        "CGContext" context; "graphicsPort" context; "saveGraphicsState" save; "restoreGraphicsState" restore; "isFlipped" is_flipped; "setShouldAntialias:" super::ignored;
        "setImageInterpolation:" super::ignored; "flushGraphics" crate::block::nothing; "isDrawingToScreen" super::yes;
    }, class_does: does! { "currentContext" current; "setCurrentContext:" set_current; "saveGraphicsState" save_current; "restoreGraphicsState" restore_current; } },
    Own { name: "NSBezierPath", parent: "NSObject", keeps: keeping::<Bezier>(), does: does! {
        "moveToPoint:" go; "lineToPoint:" line; "curveToPoint:controlPoint1:controlPoint2:" curve; "closePath" close; "fill" fill; "stroke" stroke; "addClip" clip; "setLineWidth:" set_width;
        "lineWidth" width; "setLineCapStyle:" set_cap; "setLineJoinStyle:" set_join; "setWindingRule:" set_rule; "appendBezierPathWithRect:" add_rect; "appendBezierPathWithOvalInRect:" add_oval;
        "appendBezierPathWithRoundedRect:xRadius:yRadius:" add_round; "appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:" add_arc;
        "appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:clockwise:" add_arc; "removeAllPoints" clear_path; "isEmpty" path_is_empty; "bounds" path_bounds;
    }, class_does: does! {
        "bezierPath" path_new; "bezierPathWithRect:" path_rect; "bezierPathWithOvalInRect:" path_oval; "bezierPathWithRoundedRect:xRadius:yRadius:" path_round; "fillRect:" fill_rect;
        "strokeRect:" stroke_rect; "strokeLineFromPoint:toPoint:" stroke_line;
    } },
];

// Colours.

extern "C" fn plain<const RGB: u32>(_: Id, _: Sel) -> Id {
    new_colour(Colour::of(RGB))
}
extern "C" fn clear(_: Id, _: Sel) -> Id {
    new_colour(Colour::default())
}
extern "C" fn rgb(_: Id, _: Sel, red: f64, green: f64, blue: f64, alpha: f64) -> Id {
    new_colour(Colour { red, green, blue, alpha })
}
extern "C" fn gray(_: Id, _: Sel, white: f64, alpha: f64) -> Id {
    new_colour(Colour { red: white, green: white, blue: white, alpha })
}
extern "C" fn hue(_: Id, _: Sel, hue: f64, much: f64, bright: f64, alpha: f64) -> Id {
    let part = |n: f64| {
        let k = libm::fmod(n + hue * 6., 6.);
        bright - bright * much * k.min(4. - k).clamp(0., 1.)
    };
    new_colour(Colour { red: part(5.), green: part(3.), blue: part(1.), alpha })
}
extern "C" fn from_cg(_: Id, _: Sel, colour: Id) -> Id {
    colour
}
extern "C" fn part<const N: usize>(object: Id, _: Sel) -> f64 {
    let colour = colour_of(object);
    [colour.red, colour.green, colour.blue, colour.alpha][N]
}
extern "C" fn white_part(object: Id, _: Sel) -> f64 {
    let colour = colour_of(object);
    0.3 * colour.red + 0.59 * colour.green + 0.11 * colour.blue
}
extern "C" fn all_parts(object: Id, _: Sel, red: *mut f64, green: *mut f64, blue: *mut f64, alpha: *mut f64) {
    let colour = colour_of(object);
    for (to, part) in [(red, colour.red), (green, colour.green), (blue, colour.blue), (alpha, colour.alpha)] {
        crate::raw::maybe(to, part);
    }
}
extern "C" fn in_space(object: Id, _: Sel, _: Id) -> Id {
    object
}
extern "C" fn with_alpha(object: Id, _: Sel, alpha: f64) -> Id {
    new_colour(Colour { alpha, ..colour_of(object) })
}
extern "C" fn blended(object: Id, _: Sel, by: f64, other: Id) -> Id {
    new_colour(colour_of(object).mixed(&colour_of(other), by))
}
extern "C" fn same_colour(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSColor")) && colour_of(object) == colour_of(other)
}
extern "C" fn stripes(_: Id, _: Sel) -> Id {
    list::make(&[look::PAPER, look::STRIPE].map(|one| graph::new_colour(Colour::of(one))))
}
extern "C" fn space(_: Id, _: Sel) -> Id {
    one_for_all!("NSColorSpace")
}
extern "C" fn space_new(_: Id, _: Sel) -> Id {
    one_for_all!("NSColorSpace")
}
extern "C" fn set_fill(object: Id, _: Sel) {
    with_context(|context| graph::fill_with(context, object));
}
extern "C" fn set_stroke(object: Id, _: Sel) {
    with_context(|context| graph::stroke_with(context, object));
}
extern "C" fn set_both(object: Id, name: Sel) {
    set_fill(object, name);
    set_stroke(object, name);
}

// Fonts.

const NORMAL: f64 = 13.;
pub fn new_font(size: f64, bold: bool, slanted: bool, fixed: bool) -> Id {
    let new = objc::create(objc::class("NSFont"), 0);
    let font = kept::<Font>(new);
    font.size.set(if size > 0. { size } else { NORMAL });
    font.bold.set(bold);
    font.slanted.set(slanted);
    font.fixed.set(fixed);
    objc::autorelease(new)
}
pub fn look_of(font: Id) -> (Look, f64) {
    if font.is_null() {
        return (Look { em: NORMAL as u16, ..Look::default() }, NORMAL);
    }
    let font = kept::<Font>(font);
    let size = font.size.get().clamp(1., 2000.);
    (Look { em: libm::round(size) as u16, bold: font.bold.get(), slanted: font.slanted.get(), fixed: font.fixed.get() }, size)
}
extern "C" fn font_system(_: Id, _: Sel, size: f64) -> Id {
    new_font(size, false, false, false)
}
extern "C" fn font_bold(_: Id, _: Sel, size: f64) -> Id {
    new_font(size, true, false, false)
}
extern "C" fn font_weight(_: Id, _: Sel, size: f64, weight: f64) -> Id {
    new_font(size, weight > 0.25, false, false)
}
extern "C" fn font_fixed(_: Id, _: Sel, size: f64) -> Id {
    new_font(size, false, false, true)
}
/// There is one family: what the name says about its looks is kept to.
extern "C" fn font_named(_: Id, _: Sel, name: Id, size: f64) -> Id {
    let name = text::shown(name).to_lowercase();
    let has = |all: &[&str]| all.iter().any(|part| name.contains(part));
    new_font(size, has(&["bold", "heavy", "black"]), has(&["italic", "oblique"]), has(&["mono", "courier", "menlo", "monaco", "consolas", "fixed"]))
}
pub fn font_words(font: Id) -> (&'static str, String) {
    let (look, _) = look_of(font);
    let style = match (look.bold, look.slanted) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "Bold Italic",
    };
    (if look.fixed { fonts::FIXED } else { fonts::FAMILY }, style.into())
}
extern "C" fn font_size(object: Id, _: Sel) -> f64 {
    look_of(object).1
}
extern "C" fn font_name(object: Id, _: Sel) -> Id {
    let (family, style) = font_words(object);
    text::make(&alloc::format!("{}-{}", family.replace(' ', ""), style.replace(' ', "")))
}
extern "C" fn font_family(object: Id, _: Sel) -> Id {
    text::make(font_words(object).0)
}
extern "C" fn font_shown(object: Id, _: Sel) -> Id {
    let (family, style) = font_words(object);
    text::make(&if style == "Regular" { family.into() } else { alloc::format!("{family} {style}") })
}
pub fn height_of(font: Id) -> (f64, f64) {
    let (look, size) = look_of(font);
    let (up, down) = fonts::height(look);
    if size == f64::from(look.em) { (up, down) } else { (size * 0.93, size * 0.24) }
}
extern "C" fn font_up(object: Id, _: Sel) -> f64 {
    height_of(object).0
}
extern "C" fn font_down(object: Id, _: Sel) -> f64 {
    -height_of(object).1
}
extern "C" fn font_leading(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn font_capital(object: Id, _: Sel) -> f64 {
    look_of(object).1 * 0.71
}
extern "C" fn font_small(object: Id, _: Sel) -> f64 {
    look_of(object).1 * 0.53
}
extern "C" fn font_line(object: Id, _: Sel) -> f64 {
    let (up, down) = height_of(object);
    up + down
}
extern "C" fn font_is_fixed(object: Id, _: Sel) -> bool {
    look_of(object).0.fixed
}
extern "C" fn font_widest(object: Id, _: Sel) -> Size {
    Size { width: advance(object, 'W'), height: 0. }
}
extern "C" fn font_bounds(object: Id, _: Sel) -> Rect {
    let (up, down) = height_of(object);
    Rect::new(0., -down, advance(object, 'W'), up + down)
}
extern "C" fn same_font(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSFont")) && look_of(object) == look_of(other)
}
extern "C" fn font_hash(object: Id, _: Sel) -> usize {
    look_of(object).1 as usize
}
extern "C" fn size_normal(_: Id, _: Sel) -> f64 {
    NORMAL
}
extern "C" fn size_small(_: Id, _: Sel) -> f64 {
    11.
}
extern "C" fn size_label(_: Id, _: Sel) -> f64 {
    10.
}
extern "C" fn size_for(_: Id, _: Sel, control: usize) -> f64 {
    [NORMAL, 11., 9.].get(control).copied().unwrap_or(NORMAL)
}

// Texts, measured and drawn.

pub fn advance(font: Id, ch: char) -> f64 {
    let (look, size) = look_of(font);
    fonts::advance(look, ch) * size / f64::from(look.em)
}
pub fn width_of(units: &[u16], font: Id) -> f64 {
    char::decode_utf16(units.iter().copied()).map(|ch| advance(font, ch.unwrap_or(char::REPLACEMENT_CHARACTER))).sum()
}
/// On the line at `at`, up as the view has it: how far it went.
pub fn draw_units(units: &[u16], font: Id, at: Point, flipped: bool, colour: Colour) -> f64 {
    let (look, size) = look_of(font);
    let way = if flipped { Matrix::scale(1., -1.) } else { Matrix::SAME };
    let mut x = at.x;
    with_context(|context| {
        for ch in char::decode_utf16(units.iter().copied()) {
            let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
            if !ch.is_whitespace() {
                graph::of(context).letter(ch, look, size, Point { x, y: at.y }, &way, colour);
            }
            x += advance(font, ch);
        }
    });
    x - at.x
}
/// Cut short with `…` if it is wider.
pub fn shortened(units: &[u16], font: Id, most: f64) -> Vec<u16> {
    if width_of(units, font) <= most {
        return units.to_vec();
    }
    let left = most - advance(font, '…');
    let (mut at, mut wide) = (0, 0.);
    while at < units.len() {
        let next = after(units, at);
        wide += width_of(&units[at..next], font);
        if wide > left {
            break;
        }
        at = next;
    }
    let mut out = units[..at].to_vec();
    out.push(0x2026);
    out
}
/// A text of one line in the middle of a height, from the left (0), in the
/// middle (2 or 1) or to the right.
pub fn draw_in(units: &[u16], font: Id, room: Rect, side: Side, flipped: bool, colour: Colour) {
    let units = shortened(units, font, room.size.width);
    let wide = width_of(&units, font);
    let x = match side {
        Side::Left => room.at.x,
        Side::Middle => room.at.x + libm::floor((room.size.width - wide) / 2.),
        Side::Right => room.right() - wide,
    };
    draw_units(&units, font, Point { x, y: line_in(font, room, flipped) }, flipped, colour);
}
/// Where the letters of one line stand in the middle of a height.
pub fn line_in(font: Id, room: Rect, flipped: bool) -> f64 {
    let (up, down) = height_of(font);
    let above = libm::floor((room.size.height - up - down) / 2.) + up;
    if flipped { room.at.y + above } else { room.top() - above }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Side {
    #[default]
    Left,
    Middle,
    Right,
}
impl Side {
    /// `NSTextAlignment`, as it was numbered for Intel Macs.
    pub fn of(n: usize) -> Self {
        match n {
            1 => Self::Right,
            2 => Self::Middle,
            _ => Self::Left,
        }
    }
    pub fn number(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Middle => 2,
        }
    }
}
fn looks(record: Id) -> (Id, Colour) {
    if record.is_null() {
        return (new_font(12., false, false, false), Colour::of(0));
    }
    let (font, colour) = (table::get_value(record, "NSFont"), table::get_value(record, "NSColor"));
    (if font.is_null() { new_font(12., false, false, false) } else { font }, if colour.is_null() { Colour::of(0) } else { colour_of(colour) })
}
pub extern "C" fn text_draw_at(object: Id, _: Sel, at: Point, record: Id) {
    let (font, colour) = looks(record);
    let (up, down) = height_of(font);
    let flipped = is_flipped(current(null_mut(), core::ptr::null()), core::ptr::null());
    for (n, line) in text::units(object).split(|&unit| unit == 10).enumerate() {
        let y = if flipped { at.y + up + n as f64 * (up + down) } else { at.y + down - n as f64 * (up + down) };
        draw_units(line, font, Point { x: at.x, y }, flipped, colour);
    }
}
pub extern "C" fn text_draw_in(object: Id, _: Sel, room: Rect, record: Id) {
    let (font, colour) = looks(record);
    let (up, down) = height_of(font);
    let units = text::units(object);
    let flipped = is_flipped(current(null_mut(), core::ptr::null()), core::ptr::null());
    for (n, line) in lines(&units, room.size.width, |at| advance(font, letter(&units, at).0)).iter().enumerate() {
        let far = up + n as f64 * (up + down);
        if far > room.size.height + up {
            break;
        }
        let y = if flipped { room.at.y + far } else { room.top() - far };
        draw_units(&units[line.at.clone()], font, Point { x: room.at.x, y }, flipped, colour);
    }
}
pub extern "C" fn text_size(object: Id, _: Sel, record: Id) -> Size {
    let (font, _) = looks(record);
    let (up, down) = height_of(font);
    let units = text::units(object);
    let all: Vec<&[u16]> = units.split(|&unit| unit == 10).collect();
    Size { width: all.iter().map(|line| width_of(line, font)).fold(0., f64::max), height: (up + down) * all.len() as f64 }
}
// Pictures.

extern "C" fn image_init(object: Id, _: Sel, size: Size) -> Id {
    kept::<Image>(object).size.set(size);
    object
}
extern "C" fn image_from(object: Id, _: Sel, picture: Id, size: Size) -> Id {
    let kept = kept::<Image>(object);
    kept.picture.set(picture);
    let from = graph::picture_of(picture);
    kept.size.set(if size == Size::default() { Size { width: from.width as f64, height: from.height as f64 } } else { size });
    object
}
extern "C" fn image_init_plain(object: Id, _: Sel) -> Id {
    object
}
extern "C" fn image_size(object: Id, name: Sel) -> Size {
    let kept = kept::<Image>(object);
    let size = kept.size.get();
    if size == Size::default() { list::items(kept.forms.get()).first().map_or(size, |&one| bitmap::size(one, name)) } else { size }
}
extern "C" fn image_forms(object: Id, _: Sel) -> Id {
    let forms = kept::<Image>(object).forms.get();
    if forms.is_null() { list::make(&[]) } else { forms }
}
fn set_forms(object: Id, all: &[Id]) {
    kept::<Image>(object).forms.set(list::make(all));
}
extern "C" fn image_add(object: Id, name: Sel, new: Id) {
    let mut all = list::items(image_forms(object, name));
    all.push(new);
    set_forms(object, &all);
}
extern "C" fn image_add_all(object: Id, name: Sel, new: Id) {
    let mut all = list::items(image_forms(object, name));
    all.extend(list::items(new));
    set_forms(object, &all);
}
extern "C" fn image_remove(object: Id, name: Sel, old: Id) {
    let all: Vec<Id> = list::items(image_forms(object, name)).into_iter().filter(|&one| one != old).collect();
    set_forms(object, &all);
}
extern "C" fn image_set_size(object: Id, _: Sel, size: Size) {
    kept::<Image>(object).size.set(size);
}
extern "C" fn image_is_valid(object: Id, _: Sel) -> bool {
    let kept = kept::<Image>(object);
    !kept.picture.get().is_null() || !list::items(kept.forms.get()).is_empty()
}
pub extern "C" fn image_draw(object: Id, _: Sel, into: Rect) {
    let picture = kept::<Image>(object).picture.get();
    if !picture.is_null() {
        with_context(|context| graph::of(context).picture(&graph::picture_of(picture), into, false));
        return;
    }
    // The smallest one that has as much to show, or else the largest.
    let mut forms = list::items(kept::<Image>(object).forms.get());
    forms.sort_by_key(|&one| send!(one, "pixelsWide"; i64));
    let best = forms.iter().find(|&&one| send!(one, "pixelsWide"; i64) as f64 >= into.size.width).or(forms.last());
    if let Some(&best) = best {
        send!(best, "drawInRect:", into; bool);
    }
}

// Where it is drawn.

static CURRENT: Main<Id> = Main::new(null_mut());
/// The context that is drawn into now, if any is.
pub fn with_context(what: impl FnOnce(Id)) {
    let current = *CURRENT.get();
    if !current.is_null() {
        what(kept::<Drawn>(current).context.get());
    }
}
/// Draw something into a context, whose views count from above if `flipped`.
pub fn drawing(context: Id, flipped: bool, what: impl FnOnce()) {
    let new = objc::create(objc::class("NSGraphicsContext"), 0);
    let kept = kept::<Drawn>(new);
    kept.context.set(context);
    kept.flipped.set(flipped);
    let before = core::mem::replace(&mut *CURRENT.get(), new);
    what();
    *CURRENT.get() = before;
    objc::autorelease(new);
}
extern "C" fn current(_: Id, _: Sel) -> Id {
    *CURRENT.get()
}
extern "C" fn set_current(_: Id, _: Sel, new: Id) {
    *CURRENT.get() = new;
}
extern "C" fn context(object: Id, _: Sel) -> Id {
    kept::<Drawn>(object).context.get()
}
extern "C" fn is_flipped(object: Id, _: Sel) -> bool {
    !object.is_null() && kept::<Drawn>(object).flipped.get()
}
extern "C" fn save(object: Id, _: Sel) {
    graph::of(kept::<Drawn>(object).context.get()).save();
}
extern "C" fn restore(object: Id, _: Sel) {
    graph::of(kept::<Drawn>(object).context.get()).restore();
}
extern "C" fn save_current(_: Id, _: Sel) {
    with_context(|context| graph::of(context).save());
}
extern "C" fn restore_current(_: Id, _: Sel) {
    with_context(|context| graph::of(context).restore());
}

// Bézier paths.

fn steps(object: Id, what: impl FnOnce(&mut Path)) {
    what(&mut kept::<Bezier>(object).path.borrow_mut());
}
extern "C" fn path_new(_: Id, _: Sel) -> Id {
    objc::autorelease(objc::new("NSBezierPath"))
}
extern "C" fn path_rect(class: Id, name: Sel, r: Rect) -> Id {
    let new = path_new(class, name);
    add_rect(new, name, r);
    new
}
extern "C" fn path_oval(class: Id, name: Sel, r: Rect) -> Id {
    let new = path_new(class, name);
    add_oval(new, name, r);
    new
}
extern "C" fn path_round(class: Id, name: Sel, r: Rect, by: f64, up: f64) -> Id {
    let new = path_new(class, name);
    add_round(new, name, r, by, up);
    new
}
extern "C" fn go(object: Id, _: Sel, p: Point) {
    steps(object, |path| path.go(p.x, p.y));
}
extern "C" fn line(object: Id, _: Sel, p: Point) {
    steps(object, |path| path.line(p.x, p.y));
}
extern "C" fn curve(object: Id, _: Sel, to: Point, a: Point, b: Point) {
    steps(object, |path| path.curve(a, b, to));
}
extern "C" fn close(object: Id, _: Sel) {
    steps(object, Path::close);
}
extern "C" fn clear_path(object: Id, _: Sel) {
    steps(object, |path| path.0.clear());
}
extern "C" fn path_is_empty(object: Id, _: Sel) -> bool {
    kept::<Bezier>(object).path.borrow().is_empty()
}
extern "C" fn path_bounds(object: Id, _: Sel) -> Rect {
    kept::<Bezier>(object).path.borrow().bounds().unwrap_or_default()
}
extern "C" fn add_rect(object: Id, _: Sel, r: Rect) {
    steps(object, |path| path.rect(r));
}
extern "C" fn add_oval(object: Id, _: Sel, r: Rect) {
    steps(object, |path| path.oval(r));
}
extern "C" fn add_round(object: Id, _: Sel, r: Rect, by: f64, _: f64) {
    steps(object, |path| path.round(r, by));
}
/// Here angles are in degrees.
extern "C" fn add_arc(object: Id, name: Sel, middle: Point, radius: f64, from: f64, to: f64, clockwise: bool) {
    let clockwise = clockwise && objc::shown(name).ends_with("clockwise:");
    steps(object, |path| path.arc(middle, radius, from.to_radians(), to.to_radians(), clockwise));
}
fn set_how(object: Id, what: impl FnOnce(&mut Stroke)) {
    let how = &kept::<Bezier>(object).how;
    let mut new = how.get();
    what(&mut new);
    how.set(new);
}
extern "C" fn set_width(object: Id, _: Sel, width: f64) {
    set_how(object, |how| how.width = width);
}
extern "C" fn width(object: Id, _: Sel) -> f64 {
    kept::<Bezier>(object).how.get().width
}
extern "C" fn set_cap(object: Id, _: Sel, n: usize) {
    set_how(object, |how| how.cap = [Cap::Butt, Cap::Round, Cap::Square].get(n).copied().unwrap_or_default());
}
extern "C" fn set_join(object: Id, _: Sel, n: usize) {
    set_how(object, |how| how.join = [Join::Miter, Join::Round, Join::Bevel].get(n).copied().unwrap_or_default());
}
extern "C" fn set_rule(object: Id, _: Sel, n: usize) {
    kept::<Bezier>(object).odd.set(n == 1);
}
extern "C" fn fill(object: Id, _: Sel) {
    let kept = kept::<Bezier>(object);
    with_context(|context| graph::of(context).fill(&kept.path.borrow(), kept.odd.get(), graph::colours(context).0));
}
extern "C" fn stroke(object: Id, _: Sel) {
    let kept = kept::<Bezier>(object);
    with_context(|context| graph::of(context).stroke(&kept.path.borrow(), graph::colours(context).1, &kept.how.get()));
}
extern "C" fn clip(object: Id, _: Sel) {
    let kept = kept::<Bezier>(object);
    with_context(|context| graph::of(context).clip(&kept.path.borrow(), kept.odd.get()));
}
extern "C" fn fill_rect(_: Id, _: Sel, r: Rect) {
    with_context(|context| graph::fill_one(context, r));
}
extern "C" fn stroke_rect(_: Id, _: Sel, r: Rect) {
    with_context(|context| graph::stroke_one(context, r));
}
extern "C" fn stroke_line(_: Id, _: Sel, from: Point, to: Point) {
    with_context(|context| graph::of(context).line((from.x, from.y), (to.x, to.y), 1., graph::colours(context).1));
}
extern "C" fn rect_fill(r: Rect) {
    with_context(|context| graph::fill_one(context, r));
}
extern "C" fn rect_frame(r: Rect) {
    with_context(|context| graph::of(context).frame(r, 0., 1., graph::colours(context).0));
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSRectFill" => rect_fill as *const (),
        "_NSFrameRect" => rect_frame as *const (),
        _ => return None,
    })
}
