//! Fonts and lines of text: Core Text, `NSFont`, and what draws a text whose
//! parts have looks (ADR-0560). One object is both a `CTFont` and an `NSFont`.

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    sync::atomic::{AtomicPtr, Ordering::*},
};

use wolfos_cocoa::{
    letters::{self, Glyph, Look},
    lines::{self, Block, Wrap},
    paint::{Area, Colour, Mask, Paint},
    path::{Path, Stroke},
    shape::{Matrix, Point, Rect, Size},
};

use super::{Context, FONTS, colour_of, context, path_id, path_of};
use crate::{
    found::{self, Range, list, number, styled, table, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{get, maybe, put},
};

/// How a font looks, and what the program calls it.
#[derive(Default)]
struct Face(Cell<Look>);
keeps!(Face);
#[derive(Default)]
struct Told(RefCell<Vec<(String, found::Held)>>);
keeps!(Told);
#[derive(Clone, Copy, Default)]
struct Shape {
    /// 0 left, 1 right, 2 middle, 3 both, 4 as the text goes; AppKit's numbers.
    align: usize,
    /// 0 words, 1 letters, 2 cut off, 3 to 5 with dots.
    ends: usize,
    space: f64,
    before: f64,
    after: f64,
    first: f64,
    head: f64,
    /// How high its lines are at least, and at most if that is not 0.
    least: f64,
    most: f64,
}
#[derive(Default)]
struct Paragraph(Cell<Shape>);
keeps!(Paragraph);
/// A text in lines, and where it is.
#[derive(Default)]
struct Frame {
    text: found::Held,
    laid: RefCell<Laid>,
    place: Cell<Rect>,
    /// For one line of a frame: which.
    line: Cell<usize>,
    of: found::Held,
}
keeps!(Frame);

pub const CLASSES: &[Own] = &[
    Own { name: "NSFont", parent: "NSObject", keeps: keeping::<Face>(), does: does! {
        "pointSize" size; "fontName" name; "familyName" family; "displayName" name; "ascender" ascent; "descender" below; "leading" none; "capHeight" capital; "xHeight" small;
        "boundingRectForFont" box_of; "maximumAdvancement" widest; "isFixedPitch" is_fixed; "fontDescriptor" telling; "isEqual:" same; "hash" hash; "copyWithZone:" found::copy_is_itself; "set" set;
        "description" name; "underlinePosition" under_place; "underlineThickness" line_width; "italicAngle" none; "screenFont" crate::block::same;
        "advancementForGlyph:" glyph_step; "getAdvancements:forGlyphs:count:" glyph_steps; "coveredCharacterSet" covered; "mostCompatibleStringEncoding" utf8;
    }, class_does: does! {
        "systemFontOfSize:" plain; "boldSystemFontOfSize:" bold; "userFontOfSize:" plain; "userFixedPitchFontOfSize:" fixed; "labelFontOfSize:" plain; "menuFontOfSize:" plain; "menuBarFontOfSize:" plain;
        "messageFontOfSize:" plain; "toolTipsFontOfSize:" plain; "controlContentFontOfSize:" plain; "titleBarFontOfSize:" plain; "paletteFontOfSize:" plain; "systemFontOfSize:weight:" weighted;
        "monospacedDigitSystemFontOfSize:weight:" weighted; "monospacedSystemFontOfSize:weight:" fixed; "fontWithName:size:" named; "fontWithDescriptor:size:" told; "systemFontSize" usual; "smallSystemFontSize" smaller;
        "labelFontSize" label_size; "systemFontSizeForControlSize:" size_for;
    } },
    Own { name: "NSFontDescriptor", parent: "NSObject", keeps: keeping::<Told>(), does: does! {
        "objectForKey:" ask; "fontAttributes" all_told; "symbolicTraits" traits; "pointSize" told_size; "postscriptName" told_name; "fontDescriptorWithSymbolicTraits:" with_traits;
        "fontDescriptorByAddingAttributes:" with_more; "copyWithZone:" found::copy_is_itself;
    }, class_does: does! { "fontDescriptorWithName:size:" new_told; "fontDescriptorWithFontAttributes:" told_by; } },
    Own { name: "NSParagraphStyle", parent: "NSObject", keeps: keeping::<Paragraph>(), does: does! {
        "alignment" get_align; "lineBreakMode" get_ends; "lineSpacing" get_space; "paragraphSpacing" get_after; "headIndent" get_head; "firstLineHeadIndent" get_first; "minimumLineHeight" get_least; "maximumLineHeight" get_most; "copyWithZone:" copy_shape;
        "mutableCopyWithZone:" change_shape; "isEqual:" same_shape;
    }, class_does: does! { "defaultParagraphStyle" usual_shape; } },
    Own { name: "NSMutableParagraphStyle", parent: "NSParagraphStyle", keeps: None, does: does! {
        "setAlignment:" set_align; "setLineBreakMode:" set_ends; "setLineSpacing:" set_space; "setParagraphSpacing:" set_after; "setHeadIndent:" set_head; "setFirstLineHeadIndent:" set_first;
        "setMinimumLineHeight:" set_least; "setMaximumLineHeight:" set_most;
        "setParagraphStyle:" set_shape;
    }, class_does: &[] },
    Own { name: "CTFrame", parent: "NSObject", keeps: keeping::<Frame>(), does: &[], class_does: &[] },
];
/// What texts can do once there is something to draw in.
pub const ADDED: &[(&str, &[objc::Does])] = &[
    ("NSString", does! { "sizeWithAttributes:" text_size; "drawAtPoint:withAttributes:" text_draw; "drawInRect:withAttributes:" text_draw_in; "boundingRectWithSize:options:attributes:" text_box; }),
    ("NSAttributedString", does! { "size" styled_size; "drawAtPoint:" styled_draw; "drawInRect:" styled_draw_in; "boundingRectWithSize:options:" styled_box; }),
];

const USUAL: f64 = 13.;

// Fonts.

pub fn font(look: Look) -> Id {
    let new = objc::create(objc::class("NSFont"), 0);
    kept::<Face>(new).0.set(look);
    objc::autorelease(new)
}
pub fn system(em: f64) -> Id {
    font(Look { em, ..Look::default() })
}
/// How a font looks; as the usual one, if there is none.
pub fn look_of(font: Id) -> Look {
    if font.is_null() || !objc::is_kind(font, objc::class("NSFont")) { Look { em: 12., ..Look::default() } } else { kept::<Face>(font).0.get() }
}
fn or_usual(em: f64) -> f64 {
    if em > 0. { em.min(4096.) } else { USUAL }
}
extern "C" fn plain(_: Id, _: Sel, em: f64) -> Id {
    system(or_usual(em))
}
extern "C" fn bold(_: Id, _: Sel, em: f64) -> Id {
    font(Look { em: or_usual(em), bold: true, ..Look::default() })
}
extern "C" fn weighted(_: Id, _: Sel, em: f64, weight: f64) -> Id {
    font(Look { em: or_usual(em), bold: weight > 0.25, ..Look::default() })
}
extern "C" fn fixed(_: Id, _: Sel, em: f64, weight: f64) -> Id {
    // `userFixedPitchFontOfSize:` says no weight.
    font(Look { em: or_usual(em), fixed: true, bold: weight > 0.25 && weight <= 1., ..Look::default() })
}
/// The one family there is, whatever is asked for, and how it is to look by the
/// words in the name.
fn by_name(name: &str, em: f64) -> Look {
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    Look { em: or_usual(em), bold: has(&["Bold", "Heavy", "Black", "Semibold"]), slanted: has(&["Italic", "Oblique"]), fixed: has(&["Mono", "Courier", "Menlo", "Consolas", "Fixed"]) }
}
extern "C" fn named(_: Id, _: Sel, name: Id, em: f64) -> Id {
    if name.is_null() { name } else { font(by_name(&text::shown(name), em)) }
}
extern "C" fn told(_: Id, _: Sel, telling: Id, em: f64) -> Id {
    font(look_told(telling, em))
}
extern "C" fn usual(_: Id, _: Sel) -> f64 {
    USUAL
}
extern "C" fn smaller(_: Id, _: Sel) -> f64 {
    11.
}
extern "C" fn label_size(_: Id, _: Sel) -> f64 {
    10.
}
extern "C" fn size_for(_: Id, _: Sel, control: usize) -> f64 {
    match control {
        1 => 11.,
        2 => 9.,
        _ => USUAL,
    }
}
fn style_name(look: Look) -> &'static str {
    match (look.bold, look.slanted) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "Bold Italic",
    }
}
fn family_name(look: Look) -> &'static str {
    if look.fixed { "Wolf Sans Mono" } else { "Wolf Sans" }
}
extern "C" fn size(object: Id, _: Sel) -> f64 {
    look_of(object).em
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    let look = look_of(object);
    text::make(&format!("{}-{}", family_name(look), style_name(look)).replace(' ', ""))
}
extern "C" fn family(object: Id, _: Sel) -> Id {
    text::make(family_name(look_of(object)))
}
extern "C" fn ascent(object: Id, _: Sel) -> f64 {
    libm::ceil(look_of(object).em * letters::ASCENT)
}
fn descent(object: Id) -> f64 {
    libm::ceil(look_of(object).em * letters::DESCENT)
}
extern "C" fn below(object: Id, _: Sel) -> f64 {
    -descent(object)
}
extern "C" fn none(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn capital(object: Id, _: Sel) -> f64 {
    look_of(object).em * letters::CAPITAL
}
extern "C" fn small(object: Id, _: Sel) -> f64 {
    look_of(object).em * letters::SMALL
}
extern "C" fn under_place(object: Id, _: Sel) -> f64 {
    look_of(object).em * -0.1
}
extern "C" fn line_width(object: Id, _: Sel) -> f64 {
    look_of(object).em * 0.05
}
extern "C" fn box_of(object: Id, _: Sel) -> Rect {
    Rect::new(-0.2, -letters::DESCENT, 1.5, letters::ASCENT + letters::DESCENT).scaled(look_of(object).em)
}
trait Scaled {
    fn scaled(self, by: f64) -> Self;
}
impl Scaled for Rect {
    fn scaled(self, by: f64) -> Self {
        Self::new(self.at.x * by, self.at.y * by, self.size.width * by, self.size.height * by)
    }
}
extern "C" fn widest(object: Id, _: Sel) -> Size {
    let look = look_of(object);
    Size { width: if look.fixed { 0.6 * look.em } else { 1.3 * look.em }, height: 0. }
}
extern "C" fn is_fixed(object: Id, _: Sel) -> bool {
    look_of(object).fixed
}
extern "C" fn same(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSFont")) && look_of(object) == look_of(other)
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    look_of(object).em as usize
}
extern "C" fn set(object: Id, _: Sel) {
    if let Some((context, flipped)) = super::current() {
        context.now.borrow_mut().font = Some((look_of(object), 0));
        // Its letters stand upright where the first line is on top too.
        context.text.set(Matrix { d: if flipped { -1. } else { 1. }, ..Matrix::SAME });
    }
}

// What fonts are told by.

const NAME: &str = "NSFontNameAttribute";
const FAMILY: &str = "NSFontFamilyAttribute";
const SIZE: &str = "NSFontSizeAttribute";
const STYLE: &str = "NSFontFaceAttribute";
const TRAITS: &str = "NSCTFontTraitsAttribute";
const SYMBOLIC: &str = "NSCTFontSymbolicTrait";
const WEIGHT: &str = "NSCTFontWeightTrait";
const WIDTH: &str = "NSCTFontProportionTrait";
const SLANT: &str = "NSCTFontSlantTrait";
const FORMAT: &str = "NSCTFontFormatAttribute";
/// What Core Text calls a file with TrueType outlines, the only kind here.
const TRUE_TYPE: i64 = 3;

fn look_traits(look: Look) -> i64 {
    i64::from(look.slanted) | i64::from(look.bold) << 1 | i64::from(look.fixed) << 10
}
fn telling_of(look: Look) -> Id {
    let traits = table::make(&[
        (text::make(SYMBOLIC), number::whole(look_traits(look))),
        (text::make(WEIGHT), number::real(if look.bold { 0.4 } else { 0. })),
        (text::make(WIDTH), number::real(0.)),
        (text::make(SLANT), number::real(if look.slanted { 0.07 } else { 0. })),
    ]);
    let full = format!("{} {}", family_name(look), style_name(look));
    make_told(table::make(&[
        (text::make(NAME), text::make(&full.replacen(style_name(look), &format!("-{}", style_name(look)), 1).replace(' ', ""))),
        (text::make(FAMILY), text::make(family_name(look))),
        (text::make(STYLE), text::make(style_name(look))),
        (text::make(SIZE), number::real(look.em)),
        (text::make(TRAITS), traits),
        (text::make(FORMAT), number::whole(TRUE_TYPE)),
    ]))
}
fn make_told(all: Id) -> Id {
    let new = objc::create(objc::class("NSFontDescriptor"), 0);
    *kept::<Told>(new).0.borrow_mut() = table::pairs(all).into_iter().map(|(key, value)| (text::shown(key), found::Held::with(value))).collect();
    objc::autorelease(new)
}
fn told_value(telling: Id, key: &str) -> Id {
    if telling.is_null() {
        return telling;
    }
    kept::<Told>(telling).0.borrow().iter().find(|one| one.0 == key).map_or(null_mut(), |one| one.1.get())
}
fn look_told(telling: Id, em: f64) -> Look {
    let value = told_value(telling, SIZE);
    let own = if value.is_null() { 0. } else { send!(value, "doubleValue"; f64) };
    let em = if em > 0. { em } else { own };
    let names: String = [NAME, FAMILY, STYLE].map(|key| text::shown(told_value(telling, key))).join(" ");
    let mut look = by_name(&names, em);
    let traits = told_value(telling, TRAITS);
    if !traits.is_null() {
        let of = |key| table::get_value(traits, key);
        if !of(SYMBOLIC).is_null() {
            let bits = send!(of(SYMBOLIC), "longLongValue"; i64);
            look = Look { slanted: look.slanted || bits & 1 != 0, bold: look.bold || bits & 2 != 0, fixed: look.fixed || bits & 0x400 != 0, ..look };
        }
        if !of(WEIGHT).is_null() {
            look.bold |= send!(of(WEIGHT), "doubleValue"; f64) > 0.25;
        }
        if !of(SLANT).is_null() {
            look.slanted |= send!(of(SLANT), "doubleValue"; f64) > 0.;
        }
    }
    look
}
extern "C" fn telling(object: Id, _: Sel) -> Id {
    telling_of(look_of(object))
}
extern "C" fn ask(object: Id, _: Sel, key: Id) -> Id {
    told_value(object, &text::shown(key))
}
extern "C" fn all_told(object: Id, _: Sel) -> Id {
    let all: Vec<(Id, Id)> = kept::<Told>(object).0.borrow().iter().map(|(key, value)| (text::make(key), value.get())).collect();
    table::make(&all)
}
extern "C" fn traits(object: Id, _: Sel) -> u32 {
    look_traits(look_told(object, 0.)) as u32
}
extern "C" fn told_size(object: Id, _: Sel) -> f64 {
    look_told(object, 0.).em
}
extern "C" fn told_name(object: Id, _: Sel) -> Id {
    told_value(object, NAME)
}
extern "C" fn with_traits(object: Id, _: Sel, bits: u32) -> Id {
    telling_of(Look { slanted: bits & 1 != 0, bold: bits & 2 != 0, fixed: bits & 0x400 != 0, em: look_told(object, 0.).em })
}
extern "C" fn with_more(object: Id, name: Sel, more: Id) -> Id {
    let mut all = table::pairs(more);
    for (key, value) in table::pairs(all_told(object, name)) {
        if !all.iter().any(|one| found::alike(one.0, key)) {
            all.push((key, value));
        }
    }
    make_told(table::make(&all))
}
extern "C" fn new_told(_: Id, _: Sel, name: Id, em: f64) -> Id {
    make_told(table::make(&[(text::make(NAME), name), (text::make(SIZE), number::real(em))]))
}
extern "C" fn told_by(_: Id, _: Sel, all: Id) -> Id {
    make_told(all)
}

// Paragraphs.

macro_rules! shapes {
    ($($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            kept::<Paragraph>(object).0.get().$field
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            let it = &kept::<Paragraph>(object).0;
            it.set(Shape { $field: value, ..it.get() });
        }
    )*};
}
shapes! {
    get_align set_align align usize;
    get_ends set_ends ends usize;
    get_space set_space space f64;
    get_after set_after after f64;
    get_head set_head head f64;
    get_first set_first first f64;
    get_least set_least least f64;
    get_most set_most most f64;
}
fn shape_of(object: Id) -> Shape {
    if object.is_null() || !objc::is_kind(object, objc::class("NSParagraphStyle")) { Shape { align: 4, ..Shape::default() } } else { kept::<Paragraph>(object).0.get() }
}
fn new_shape(class: &str, shape: Shape) -> Id {
    let new = objc::create(objc::class(class), 0);
    kept::<Paragraph>(new).0.set(shape);
    new
}
extern "C" fn copy_shape(object: Id, _: Sel, _: usize) -> Id {
    new_shape("NSParagraphStyle", shape_of(object))
}
extern "C" fn change_shape(object: Id, _: Sel, _: usize) -> Id {
    new_shape("NSMutableParagraphStyle", shape_of(object))
}
extern "C" fn set_shape(object: Id, _: Sel, other: Id) {
    kept::<Paragraph>(object).0.set(shape_of(other));
}
extern "C" fn same_shape(object: Id, _: Sel, other: Id) -> bool {
    if !objc::is_kind(other, objc::class("NSParagraphStyle")) {
        return false;
    }
    let (a, b) = (shape_of(object), shape_of(other));
    (a.align, a.ends) == (b.align, b.ends) && [a.space, a.before, a.after, a.first, a.head, a.least, a.most] == [b.space, b.before, b.after, b.first, b.head, b.least, b.most]
}
extern "C" fn usual_shape(_: Id, _: Sel) -> Id {
    objc::autorelease(new_shape("NSParagraphStyle", Shape { align: 4, ..Shape::default() }))
}
/// A paragraph's style for one that is only put to a side and cut off.
pub fn paragraph(align: usize, ends: usize) -> Id {
    objc::autorelease(new_shape("NSParagraphStyle", Shape { align, ends, ..Shape::default() }))
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Setting {
    what: u32,
    size: usize,
    value: *const u8,
}
/// Core Text's numbers for the sides are others than AppKit's.
extern "C" fn paragraph_new(all: *const Setting, count: usize) -> Id {
    let mut shape = Shape { align: 4, ..Shape::default() };
    for n in 0..count {
        let one = get(all.wrapping_add(n));
        let real = || if one.size == 8 { get(one.value.cast::<f64>()) } else { 0. };
        match one.what {
            0 => shape.align = usize::from(get(one.value)),
            1 => shape.first = real(),
            2 => shape.head = real(),
            6 => shape.ends = usize::from(get(one.value)),
            8 => shape.most = real(),
            9 => shape.least = real(),
            10 | 15 | 16 => shape.space = real(),
            11 => shape.after = real(),
            12 => shape.before = real(),
            _ => {}
        }
    }
    new_shape("NSParagraphStyle", shape)
}

// Text in lines.

/// A line under a text.
#[derive(Clone, Copy)]
struct Under {
    /// The text's own, if there is none.
    colour: Option<Colour>,
    thick: bool,
    twice: bool,
    /// How long its pieces are and how far apart, as many times as it is thick.
    pieces: Option<(f64, f64)>,
}
fn under(looks: Id) -> Option<Under> {
    let of = |key| table::get_value(looks, key);
    let how = Some(of("NSUnderline")).filter(|how| !how.is_null()).map(|how| send!(how, "longLongValue"; i64))?;
    let pieces = match how >> 8 & 7 {
        0 => None,
        1 => Some((1., 1.)),
        _ => Some((3., 2.)),
    };
    (how & 15 != 0).then(|| Under {
        colour: any_colour(of("NSUnderlineColor")).or_else(|| any_colour(of("CTUnderlineColor"))),
        thick: how & 15 == 2,
        twice: how & 15 == 9,
        pieces,
    })
}
/// How a part of a text looks.
#[derive(Clone, Copy)]
struct Inked {
    look: Look,
    colour: Option<Colour>,
    behind: Option<Colour>,
    under: Option<Under>,
    through: bool,
    raised: f64,
}
/// A text that was put into lines.
#[derive(Default)]
pub struct Laid {
    pub block: Block,
    looks: Vec<Inked>,
    shape: Shape,
    width: f64,
    /// How many of its units there are.
    pub count: usize,
}

fn any_colour(object: Id) -> Option<Colour> {
    if object.is_null() {
        None
    } else if objc::class_of(object) == objc::class("__NSCFColor") {
        Some(colour_of(object))
    } else {
        Some(colour_of(send!(object, "CGColor")))
    }
}
fn inked(looks: Id) -> Inked {
    let of = |key| table::get_value(looks, key);
    let is = |key| !of(key).is_null() && send!(of(key), "longLongValue"; i64) != 0;
    let raised = of("NSBaselineOffset");
    Inked {
        look: look_of(of("NSFont")),
        colour: any_colour(of("NSColor")).or_else(|| any_colour(of("CTForegroundColor"))),
        behind: any_colour(of("NSBackgroundColor")).or_else(|| any_colour(of("CTBackgroundColor"))),
        under: under(looks),
        through: is("NSStrikethrough"),
        raised: if raised.is_null() { 0. } else { send!(raised, "doubleValue"; f64) },
    }
}

/// Put a text into lines of at most `width`. Without looks it is as `usual`.
pub fn lay(units: &[u16], parts: &[(usize, Id)], width: f64) -> Laid {
    let looks: Vec<Inked> = parts.iter().map(|part| inked(part.1)).collect();
    let shape = shape_of(parts.first().map_or(null_mut(), |part| table::get_value(part.1, "NSParagraphStyle")));
    let wrap = match shape.ends {
        0 => Wrap::Words,
        1 => Wrap::Letters,
        _ => Wrap::Never,
    };
    let sizes: Vec<(usize, Look)> = parts.iter().zip(&looks).map(|(part, look)| (part.0, look.look)).collect();
    let mut fonts = FONTS.take();
    let mut block = lines::set(&mut fonts, units, &sizes, width - shape.head, wrap);
    if shape.ends >= 3 {
        shorten(&mut fonts, &mut block, &sizes, width);
    }
    drop(fonts);
    if shape.least > 0. || shape.most > 0. {
        // What a line has more, or less, is above its letters.
        let mut more = 0.;
        for line in &mut block.lines {
            line.top += more;
            let high = line.height();
            let new = high.max(shape.least).min(if shape.most > 0. { shape.most } else { f64::MAX });
            line.ascent += new - high;
            more += new - high;
        }
    }
    if shape.space != 0. || shape.after != 0. {
        let mut more = 0.;
        for line in &mut block.lines {
            line.top += more;
            more += shape.space + if line.end != 0 { shape.after } else { 0. };
        }
    }
    Laid { block, looks, shape, width, count: units.len() }
}
/// Lines that are too long end with dots in the place of what does not fit.
fn shorten(fonts: &mut letters::Fonts, block: &mut Block, looks: &[(usize, Look)], width: f64) {
    for n in 0..block.lines.len() {
        let line = &block.lines[n];
        if line.width <= width + 0.01 || line.first == line.last {
            continue;
        }
        let look = block.letters[line.first].look;
        let dots = fonts.find('…');
        let wide = fonts.advance(dots, looks.get(look).map_or(Look::default(), |look| look.1));
        let keep = block.letters[line.first..line.last].iter().take_while(|one| one.x + one.wide + wide <= width).count();
        let (first, last) = (line.first, line.last);
        let mut x = 0.;
        for (n, one) in block.letters[first..last].iter_mut().enumerate() {
            if n < keep {
                x = one.x + one.wide;
            } else if n == keep {
                (one.glyph, one.x, one.wide) = (dots, x, wide);
            } else {
                (one.x, one.wide) = (x + wide, 0.);
                one.glyph = fonts.find('\u{200b}');
            }
        }
        block.lines[n].width = x + wide;
    }
}
pub fn lay_styled(object: Id, width: f64) -> Laid {
    let (units, parts) = styled::parts(object);
    lay(&units, &parts, width)
}
pub fn looks(font: Id, colour: Id, paragraph: Id) -> Id {
    let mut all = alloc::vec![(text::make("NSFont"), font)];
    for (key, value) in [("NSColor", colour), ("NSParagraphStyle", paragraph)] {
        if !value.is_null() {
            all.push((text::make(key), value));
        }
    }
    table::make(&all)
}

impl Laid {
    pub fn size(&self) -> Size {
        Size { width: libm::ceil(self.block.width() + self.shape.head), height: self.block.height() }
    }
    /// How far right a line begins.
    pub fn indent(&self, line: usize) -> f64 {
        let Some(line) = self.block.lines.get(line) else { return 0. };
        let room = (self.width - line.width).max(0.);
        match self.shape.align {
            1 if self.width < 1e6 => room,
            2 if self.width < 1e6 => room / 2.,
            _ => self.shape.head,
        }
    }
    /// The place between two units next to one, from the upper left corner.
    pub fn near(&self, x: f64, y: f64) -> usize {
        let line = self.block.lines.partition_point(|line| line.top + line.height() <= y).min(self.block.lines.len().saturating_sub(1));
        self.block.near_in(line, x - self.indent(line))
    }
    /// Where a place between two units is: its line's upper edge, how far right,
    /// and how high it is.
    pub fn place(&self, at: usize) -> Rect {
        let n = self.block.line_of(at);
        let Some(line) = self.block.lines.get(n) else { return Rect::default() };
        Rect::new(self.block.x_of(at) + self.indent(n), line.top, 0., line.height())
    }
    /// The areas of a part of the text, line by line.
    pub fn areas(&self, range: Range) -> Vec<Rect> {
        let mut all = Vec::new();
        for (n, line) in self.block.lines.iter().enumerate() {
            let (from, to) = (range.at.max(line.at), range.end().min(line.at + line.count));
            if from >= to {
                continue;
            }
            let indent = self.indent(n);
            let letters = &self.block.letters[line.first..line.last];
            let edge = |at: usize| letters.iter().find(|one| one.at >= at).map_or_else(|| letters.last().map_or(0., |one| one.x + one.wide), |one| one.x);
            let right = if to == line.at + line.count { edge(usize::MAX) + if line.end != 0 { 4. } else { 0. } } else { edge(to) };
            all.push(Rect::new(indent + edge(from), line.top, right - edge(from), line.height()));
        }
        all
    }
    /// Draw it from its upper left corner on. In a flipped view places go down.
    pub fn draw(&self, context: &Context, at: Point, flipped: bool, usual: Colour) {
        self.draw_lines(context, at, flipped, usual, 0..self.block.lines.len());
    }
    pub fn draw_lines(&self, context: &Context, at: Point, flipped: bool, usual: Colour, which: core::ops::Range<usize>) {
        let down = if flipped { 1. } else { -1. };
        let clip = context.clip_bounds();
        for n in which {
            let line = &self.block.lines[n];
            let (top, height) = (at.y + down * line.top, line.height());
            let area = Rect::new(clip.at.x, if flipped { top } else { top - height }, clip.size.width, height);
            if area.common(&clip).is_empty() {
                continue;
            }
            let x = at.x + self.indent(n);
            for letter in &self.block.letters[line.first..line.last] {
                let Some(ink) = self.looks.get(letter.look) else { continue };
                if let Some(behind) = ink.behind {
                    let mut path = Path::default();
                    path.rect(Rect { at: Point { x: x + letter.x, y: area.at.y }, size: Size { width: letter.wide, height } });
                    fill(context, &path, behind);
                }
                let colour = ink.colour.unwrap_or(usual);
                let base = at.y + down * (line.base() - ink.raised);
                context.letter(letter.glyph, ink.look, Point { x: x + letter.x, y: base }, flipped, &Paint::Plain(colour.pixel()));
                let thin = (ink.look.em * 0.06).max(1.);
                let line = |high: f64, thick: f64, pieces: Option<(f64, f64)>, colour| {
                    let mut path = Path::default();
                    let y = base - down * high * ink.look.em - if flipped { 0. } else { thick };
                    let (from, to) = (x + letter.x, x + letter.x + letter.wide);
                    match pieces {
                        None => path.rect(Rect::new(from, y, to - from, thick)),
                        // They go on from one letter to the next.
                        Some((long, apart)) => {
                            let step = (long + apart) * thick;
                            let mut at = libm::floor(from / step) * step;
                            while at < to {
                                let (a, b) = (at.max(from), (at + long * thick).min(to));
                                if a < b {
                                    path.rect(Rect::new(a, y, b - a, thick));
                                }
                                at += step;
                            }
                        }
                    }
                    fill(context, &path, colour);
                };
                if let Some(under) = ink.under {
                    let (thick, own) = (if under.thick { thin * 2. } else { thin }, under.colour.unwrap_or(colour));
                    line(-0.12, thick, under.pieces, own);
                    if under.twice {
                        line(-0.12 - 2. * thick / ink.look.em, thick, under.pieces, own);
                    }
                }
                if ink.through {
                    line(0.27, thin, None, colour);
                }
            }
        }
    }
}
pub fn fill(context: &Context, path: &Path, colour: Colour) {
    context.save();
    context.set_fill(colour);
    context.fill(path, false);
    context.restore();
}

impl Context {
    /// One letter, standing at a place. In a flipped view it is turned, so that
    /// it stands upright.
    pub fn letter(&self, glyph: Glyph, look: Look, at: Point, flipped: bool, paint: &Paint) {
        let own = Matrix { d: if flipped { -1. } else { 1. }, tx: at.x, ty: at.y, ..Matrix::SAME };
        self.glyph(glyph, look, &own, paint);
    }
    /// The same, however it lies.
    fn glyph(&self, glyph: Glyph, look: Look, own: &Matrix, paint: &Paint) {
        let now = self.now.borrow();
        let by = own.then(&now.by);
        let mode = now.mode & 3;
        if mode == 3 {
            return;
        }
        if by.b == 0. && by.c == 0. && by.a > 0. && by.a == -by.d && mode == 0 && by.a * look.em <= 200. && by.tx.abs() < 1e6 && by.ty.abs() < 1e6 {
            let quarters = libm::floor(by.tx * 4. + 0.5) as i64;
            let (x, y) = ((quarters >> 2) as i32, libm::floor(by.ty + 0.5) as i32);
            let mask = FONTS.take().mask(glyph, Look { em: look.em * by.a, ..look }, (quarters & 3) as u8);
            let area = Area::new(mask.area.left + x, mask.area.top + y, mask.area.right + x, mask.area.bottom + y);
            if !area.common(&self.reach(&now)).is_empty() {
                self.put(&now, &Mask { area, covers: mask.covers.clone() }, paint, now.alpha);
            }
            return;
        }
        let path = FONTS.take().shape(glyph, look);
        let path = if mode == 0 { path } else { path.stroked(&Stroke { width: now.line.width, ..Stroke::default() }, 0.05) };
        let mask = wolfos_cocoa::paint::cover(&path.moved(&by), false, self.reach(&now));
        self.put(&now, &mask, paint, now.alpha);
    }
}

// Texts that draw themselves.

/// As wide as nothing has to be.
const FAR: f64 = 1e7;
fn lay_text(object: Id, looks: Id, width: f64) -> Laid {
    let units = text::units(object);
    let count = units.len();
    lay(&units, &[(count, looks)], width)
}
fn draw_at(laid: &Laid, at: Point, height: Option<f64>) {
    if let Some((context, flipped)) = super::current() {
        // From above the text goes down; a place says its lower corner else.
        let y = if flipped { at.y } else { at.y + height.unwrap_or(laid.block.height()) };
        laid.draw(context, Point { x: at.x, y }, flipped, Colour::new(0., 0., 0., 1.));
    }
}
fn draw_in(laid: &Laid, r: Rect) {
    if let Some((context, _)) = super::current() {
        context.save();
        let mut path = Path::default();
        path.rect(r);
        context.clip_to(&path, false);
        draw_at(laid, r.at, Some(r.size.height));
        context.restore();
    }
}
fn width_of(size: Size) -> f64 {
    if size.width > 0. { size.width.min(FAR) } else { FAR }
}
extern "C" fn text_size(object: Id, _: Sel, looks: Id) -> Size {
    lay_text(object, looks, FAR).size()
}
extern "C" fn text_draw(object: Id, _: Sel, at: Point, looks: Id) {
    draw_at(&lay_text(object, looks, FAR), at, None);
}
extern "C" fn text_draw_in(object: Id, _: Sel, r: Rect, looks: Id) {
    draw_in(&lay_text(object, looks, r.size.width), r);
}
extern "C" fn text_box(object: Id, _: Sel, size: Size, _: usize, looks: Id) -> Rect {
    Rect { at: Point::default(), size: lay_text(object, looks, width_of(size)).size() }
}
extern "C" fn styled_size(object: Id, _: Sel) -> Size {
    lay_styled(object, FAR).size()
}
extern "C" fn styled_draw(object: Id, _: Sel, at: Point) {
    draw_at(&lay_styled(object, FAR), at, None);
}
extern "C" fn styled_draw_in(object: Id, _: Sel, r: Rect) {
    draw_in(&lay_styled(object, r.size.width), r);
}
extern "C" fn styled_box(object: Id, _: Sel, size: Size, _: usize) -> Rect {
    Rect { at: Point::default(), size: lay_styled(object, width_of(size)).size() }
}

// Core Text.

extern "C" fn ct_font(name: Id, em: f64, _: *const Matrix) -> Id {
    objc::retain(font(by_name(&text::shown(name), if em > 0. { em } else { 12. })))
}
extern "C" fn ct_font_told(telling: Id, em: f64, _: *const Matrix) -> Id {
    objc::retain(font(look_told(telling, em)))
}
extern "C" fn ct_font_ui(kind: u32, em: f64, _: Id) -> Id {
    objc::retain(font(Look { em: or_usual(em), bold: kind == 3, fixed: kind == 1, ..Look::default() }))
}
extern "C" fn ct_font_copy(object: Id, em: f64, _: *const Matrix, telling: Id) -> Id {
    let old = look_of(object);
    let em = if em > 0. { em } else { old.em };
    let look = if telling.is_null() { old } else { look_told(telling, em) };
    objc::retain(font(Look { em, ..look }))
}
extern "C" fn ct_font_traits(object: Id, em: f64, _: *const Matrix, value: u32, mask: u32) -> Id {
    let old = look_of(object);
    let bits = look_traits(old) as u32 & !mask | value & mask;
    objc::retain(font(Look { em: if em > 0. { em } else { old.em }, slanted: bits & 1 != 0, bold: bits & 2 != 0, fixed: bits & 0x400 != 0 }))
}
extern "C" fn ct_size(object: Id) -> f64 {
    look_of(object).em
}
extern "C" fn ct_ascent(object: Id) -> f64 {
    look_of(object).em * letters::ASCENT
}
extern "C" fn ct_descent(object: Id) -> f64 {
    look_of(object).em * letters::DESCENT
}
extern "C" fn ct_leading(_: Id) -> f64 {
    0.
}
extern "C" fn ct_capital(object: Id) -> f64 {
    look_of(object).em * letters::CAPITAL
}
extern "C" fn ct_small(object: Id) -> f64 {
    look_of(object).em * letters::SMALL
}
extern "C" fn ct_units(_: Id) -> u32 {
    256
}
extern "C" fn ct_matrix(_: Id) -> Matrix {
    Matrix::SAME
}
extern "C" fn ct_traits(object: Id) -> u32 {
    look_traits(look_of(object)) as u32
}
extern "C" fn ct_telling(object: Id) -> Id {
    objc::retain(telling_of(look_of(object)))
}
/// A font's names, by what Core Text calls them.
extern "C" fn ct_name(object: Id, key: Id) -> Id {
    let look = look_of(object);
    let name = match text::shown(key).as_str() {
        "CTFontFamilyName" | "CTFontPreferredFamilyName" => family_name(look).into(),
        "CTFontSubFamilyName" | "CTFontPreferredSubFamilyName" | "CTFontStyleName" => style_name(look).into(),
        "CTFontFullName" => format!("{} {}", family_name(look), style_name(look)),
        "CTFontPostScriptName" => format!("{}-{}", family_name(look), style_name(look)).replace(' ', ""),
        _ => return null_mut(),
    };
    objc::retain(text::make(&name))
}
extern "C" fn ct_family(object: Id) -> Id {
    objc::retain(text::make(family_name(look_of(object))))
}
extern "C" fn ct_postscript(object: Id) -> Id {
    objc::retain(name(object, core::ptr::null()))
}
extern "C" fn ct_table(object: Id, tag: u32, _: u32) -> Id {
    let bytes = FONTS.take().table_as(look_of(object), tag.to_be_bytes());
    bytes.map_or(null_mut(), |bytes| objc::retain(list::data(bytes)))
}
/// Its outlines do not vary.
extern "C" fn ct_nothing(_: Id) -> Id {
    null_mut()
}
extern "C" fn ct_glyphs(object: Id, units: *const u16, to: *mut u16, count: isize) -> bool {
    let _ = object;
    let units: Vec<u16> = (0..count.max(0) as usize).map(|n| get(units.wrapping_add(n))).collect();
    let mut all = true;
    let mut fonts = FONTS.take();
    for (at, wide, ch) in letters::characters(&units) {
        let glyph = fonts.find(ch);
        let number = fonts.number(glyph);
        all &= number != 0;
        put(to.wrapping_add(at), number);
        if wide == 2 {
            put(to.wrapping_add(at + 1), 0);
        }
    }
    all
}
fn numbered(glyph: u16) -> Glyph {
    FONTS.take().numbered(glyph)
}
extern "C" fn ct_advances(object: Id, _: u32, glyphs: *const u16, to: *mut Size, count: isize) -> f64 {
    let look = look_of(object);
    let mut sum = 0.;
    for n in 0..count.max(0) as usize {
        let glyph = numbered(get(glyphs.wrapping_add(n)));
        let wide = FONTS.take().advance(glyph, look);
        sum += wide;
        maybe(if to.is_null() { to } else { to.wrapping_add(n) }, Size { width: wide, height: 0. });
    }
    sum
}
extern "C" fn ct_bounds(object: Id, _: u32, glyphs: *const u16, to: *mut Rect, count: isize) -> Rect {
    let look = look_of(object);
    let mut all = Rect::default();
    for n in 0..count.max(0) as usize {
        let glyph = numbered(get(glyphs.wrapping_add(n)));
        let bounds = FONTS.take().shape(glyph, look).bounds().unwrap_or_default();
        all = all.both(&bounds);
        maybe(if to.is_null() { to } else { to.wrapping_add(n) }, bounds);
    }
    all
}
extern "C" fn ct_path(object: Id, glyph: u16, by: *const Matrix) -> Id {
    let glyph = numbered(glyph);
    let path = FONTS.take().shape(glyph, look_of(object));
    path_id(path.moved(&super::matrix(by)))
}
extern "C" fn ct_draw_glyphs(object: Id, glyphs: *const u16, places: *const Point, count: usize, to: Id) {
    let look = look_of(object);
    let Some(it) = context(to) else { return };
    let paint = Paint::Plain(it.now.borrow().fill.pixel());
    for n in 0..count {
        let at = get(places.wrapping_add(n));
        it.glyph(numbered(get(glyphs.wrapping_add(n))), look, &Matrix::move_by(at.x, at.y).then(&it.text.get()), &paint);
    }
}
/// With the font the context has; each letter's place is from the text's own.
fn show(to: Id, glyphs: *const u16, count: usize, mut at: impl FnMut(usize, f64) -> Point) {
    let Some(it) = context(to) else { return };
    let Some((look, _)) = it.now.borrow().font else { return };
    let paint = Paint::Plain(it.now.borrow().fill.pixel());
    for n in 0..count {
        let glyph = numbered(get(glyphs.wrapping_add(n)));
        let at = at(n, FONTS.take().advance(glyph, look));
        it.glyph(glyph, look, &Matrix::move_by(at.x, at.y).then(&it.text.get()), &paint);
    }
}
pub extern "C" fn show_at(to: Id, glyphs: *const u16, places: *const Point, count: usize) {
    show(to, glyphs, count, |n, _| get(places.wrapping_add(n)));
}
/// One after the other: the text's place is after the last then.
fn show_on(to: Id, glyphs: *const u16, count: usize, step: impl Fn(usize, f64) -> Size) {
    let mut next = Point::default();
    show(to, glyphs, count, |n, wide| {
        let (at, step) = (next, step(n, wide));
        next = Point { x: at.x + step.width, y: at.y + step.height };
        at
    });
    if let Some(it) = context(to) {
        it.text.set(Matrix::move_by(next.x, next.y).then(&it.text.get()));
    }
}
pub extern "C" fn show_along(to: Id, glyphs: *const u16, steps: *const Size, count: usize) {
    show_on(to, glyphs, count, |n, _| get(steps.wrapping_add(n)));
}
pub extern "C" fn show_glyphs(to: Id, glyphs: *const u16, count: usize) {
    show_on(to, glyphs, count, |_, wide| Size { width: wide, height: 0. });
}
extern "C" fn utf8(_: Id, _: Sel) -> usize {
    4
}
/// There is one family, which has what any other would be asked for.
extern "C" fn ct_for_text(object: Id, _: Id, _: Range) -> Id {
    objc::retain(object)
}
// The same by AppKit's fonts, whose glyphs are of 32 bits.
fn numbered_long(glyph: u32) -> Glyph {
    numbered(u16::try_from(glyph).unwrap_or(0))
}
extern "C" fn glyph_step(object: Id, _: Sel, glyph: u32) -> Size {
    let glyph = numbered_long(glyph);
    Size { width: FONTS.take().advance(glyph, look_of(object)), height: 0. }
}
extern "C" fn glyph_steps(object: Id, name: Sel, to: *mut Size, glyphs: *const u32, count: usize) {
    for n in 0..count {
        put(to.wrapping_add(n), glyph_step(object, name, get(glyphs.wrapping_add(n))));
    }
}
/// The characters it has a letter for, of those with 16 bits. All have the same, as
/// what one lacks comes from another; so it is found out once.
extern "C" fn covered(_: Id, _: Sel) -> Id {
    static KNOWN: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    let known = KNOWN.load(Acquire);
    if !known.is_null() {
        return known;
    }
    let mut ranges: Vec<Range> = Vec::new();
    for some in (0x20..0x10000u32).step_by(256) {
        // Others may draw in between.
        let mut fonts = FONTS.take();
        for code in some..(some + 256).min(0x10000) {
            if char::from_u32(code).is_none_or(|ch| !fonts.has(ch)) {
                continue;
            }
            match ranges.last_mut() {
                Some(last) if last.at + last.count == code as usize => last.count += 1,
                _ => ranges.push(Range { at: code as usize, count: 1 }),
            }
        }
    }
    let set = objc::retain(crate::found::text::set_of_ranges(&ranges));
    match KNOWN.compare_exchange(null_mut(), set, AcqRel, Acquire) {
        Ok(_) => set,
        Err(first) => {
            objc::release(set);
            first
        }
    }
}

// Descriptors.

extern "C" fn cd_new(all: Id) -> Id {
    objc::retain(make_told(all))
}
extern "C" fn cd_named(name: Id, em: f64) -> Id {
    objc::retain(new_told(null_mut(), core::ptr::null(), name, em))
}
extern "C" fn cd_with(object: Id, more: Id) -> Id {
    objc::retain(with_more(object, core::ptr::null(), more))
}
/// All it is told by, with what the font it means has.
fn whole_told(object: Id) -> Id {
    with_more(telling_of(look_told(object, 0.)), core::ptr::null(), all_told(object, core::ptr::null()))
}
extern "C" fn cd_ask(object: Id, key: Id) -> Id {
    let key = text::shown(key);
    let own = told_value(object, &key);
    objc::retain(if own.is_null() { told_value(whole_told(object), &key) } else { own })
}
extern "C" fn cd_all(object: Id) -> Id {
    objc::retain(all_told(object, core::ptr::null()))
}
/// The four that there are of a family.
fn fonts_there() -> Vec<Id> {
    let mut all = Vec::new();
    for fixed in [false, true] {
        for (bold, slanted) in [(false, false), (true, false), (false, true), (true, true)] {
            all.push(telling_of(Look { em: 12., bold, slanted, fixed }));
        }
    }
    all
}
extern "C" fn cd_matching(object: Id, _: Id) -> Id {
    let wanted = look_told(object, 0.);
    let family = told_value(object, FAMILY);
    let all: Vec<Id> = fonts_there()
        .into_iter()
        .filter(|&one| {
            let look = look_told(one, 0.);
            // A family that is not there is this one.
            look.fixed == wanted.fixed && (!family.is_null() || (look.bold, look.slanted) == (wanted.bold, wanted.slanted))
        })
        .collect();
    objc::retain(list::make(&all))
}
extern "C" fn families() -> Id {
    objc::retain(list::make(&[text::make("Wolf Sans"), text::make("Wolf Sans Mono")]))
}
pub fn family_list() -> Id {
    objc::autorelease(families())
}

// Lines and frames.

fn frame(object: Id) -> &'static Frame {
    kept::<Frame>(object)
}
fn new_frame(string: Id, laid: Laid, place: Rect) -> Id {
    let new = objc::create(objc::class("CTFrame"), 0);
    let it = frame(new);
    it.text.set(string);
    *it.laid.borrow_mut() = laid;
    it.place.set(place);
    new
}
extern "C" fn setter(string: Id) -> Id {
    let copy = objc::autorelease(send!(string, "copy"));
    new_frame(copy, Laid::default(), Rect::default())
}
fn piece(object: Id, range: Range) -> Id {
    let whole = frame(object).text.get();
    if range.count == 0 && range.at == 0 {
        return whole;
    }
    let count = send!(whole, "length"; usize);
    let at = range.at.min(count);
    let count = if range.count == 0 { count - at } else { range.count.min(count - at) };
    send!(whole, "attributedSubstringFromRange:", Range { at, count })
}
extern "C" fn setter_frame(object: Id, range: Range, path: Id, _: Id) -> Id {
    let place = path_of(path).bounds().unwrap_or_default();
    let string = piece(object, range);
    let mut laid = lay_styled(string, place.size.width);
    // What does not fit is not there.
    let fits = laid.block.lines.iter().take_while(|line| line.top + line.height() <= place.size.height + 0.5).count();
    laid.block.lines.truncate(fits);
    new_frame(string, laid, place)
}
extern "C" fn setter_size(object: Id, range: Range, _: Id, most: Size, fits: *mut Range) -> Size {
    let laid = lay_styled(piece(object, range), width_of(most));
    maybe(fits, Range { at: range.at, count: laid.count });
    laid.size()
}
extern "C" fn frame_draw(object: Id, to: Id) {
    if let Some(it) = context(to) {
        let (own, fill) = (frame(object), it.now.borrow().fill);
        let place = own.place.get();
        own.laid.borrow().draw(it, Point { x: place.at.x, y: place.top() }, false, fill);
    }
}
extern "C" fn frame_lines(object: Id) -> Id {
    let count = frame(object).laid.borrow().block.lines.len();
    let all: Vec<Id> = (0..count)
        .map(|n| {
            let new = objc::create(objc::class("CTFrame"), 0);
            frame(new).of.set(object);
            frame(new).line.set(n);
            objc::autorelease(new)
        })
        .collect();
    list::make(&all)
}
/// The left end of each line's letters, from the frame's lower left corner.
extern "C" fn frame_origins(object: Id, range: Range, to: *mut Point) {
    let it = frame(object);
    let laid = it.laid.borrow();
    let count = laid.block.lines.len();
    let last = if range.count == 0 { count } else { range.end().min(count) };
    for n in range.at..last {
        put(to.wrapping_add(n - range.at), Point { x: laid.indent(n), y: it.place.get().size.height - laid.block.lines[n].base() });
    }
}
extern "C" fn frame_range(object: Id) -> Range {
    let laid = frame(object).laid.borrow();
    Range { at: 0, count: laid.block.lines.last().map_or(0, |line| line.at + line.count) }
}
extern "C" fn line_new(string: Id) -> Id {
    // Whatever its paragraphs say, it is one line.
    let (units, parts) = styled::parts(string);
    let mut laid = lay(&units, &parts, FAR);
    laid.shape = Shape::default();
    new_frame(string, laid, Rect::default())
}
/// The lines a line is one of, and which.
fn line_of(object: Id) -> (&'static Frame, usize) {
    let it = frame(object);
    if it.of.get().is_null() { (it, 0) } else { (frame(it.of.get()), it.line.get()) }
}
extern "C" fn line_bounds(object: Id, up: *mut f64, down: *mut f64, more: *mut f64) -> f64 {
    let (it, n) = line_of(object);
    let laid = it.laid.borrow();
    let Some(line) = laid.block.lines.get(n) else { return 0. };
    maybe(up, line.ascent);
    maybe(down, line.descent);
    maybe(more, 0.);
    laid.block.letters[line.first..line.last].last().map_or(0., |one| one.x + one.wide)
}
extern "C" fn line_box(object: Id, _: usize) -> Rect {
    let (mut up, mut down) = (0., 0.);
    let wide = line_bounds(object, &mut up, &mut down, null_mut());
    Rect::new(0., -down, wide, up + down)
}
extern "C" fn line_image_box(object: Id, _: Id) -> Rect {
    line_box(object, 0)
}
extern "C" fn line_draw(object: Id, to: Id) {
    let Some(it) = context(to) else { return };
    let (own, n) = line_of(object);
    let laid = own.laid.borrow();
    let Some(line) = laid.block.lines.get(n) else { return };
    let fill = it.now.borrow().fill;
    let by = it.text.get();
    it.save();
    it.go_by(&by);
    // It stands where text goes on, whatever side its frame puts it to.
    laid.draw_lines(it, Point { x: -laid.indent(n), y: line.base() }, false, fill, n..n + 1);
    it.restore();
}
extern "C" fn line_range(object: Id) -> Range {
    let (it, n) = line_of(object);
    it.laid.borrow().block.lines.get(n).map_or(Range::default(), |line| Range { at: line.at, count: line.count })
}
extern "C" fn line_glyphs(object: Id) -> isize {
    let (it, n) = line_of(object);
    it.laid.borrow().block.lines.get(n).map_or(0, |line| (line.last - line.first) as isize)
}
extern "C" fn line_offset(object: Id, at: isize, second: *mut f64) -> f64 {
    let (it, _) = line_of(object);
    let x = it.laid.borrow().block.x_of(at.max(0) as usize);
    maybe(second, x);
    x
}
extern "C" fn line_place(object: Id, at: Point) -> isize {
    let (it, n) = line_of(object);
    it.laid.borrow().block.near_in(n, at.x) as isize
}

/// Texts whose value is another than their name.
const NAMES: &[(&str, &str)] = &[
    ("NSFontAttributeName", "NSFont"), ("kCTFontAttributeName", "NSFont"), ("NSForegroundColorAttributeName", "NSColor"), ("kCTForegroundColorAttributeName", "CTForegroundColor"),
    ("NSBackgroundColorAttributeName", "NSBackgroundColor"), ("NSUnderlineStyleAttributeName", "NSUnderline"), ("kCTUnderlineStyleAttributeName", "NSUnderline"),
    ("kCTUnderlineColorAttributeName", "CTUnderlineColor"), ("kCTBackgroundColorAttributeName", "CTBackgroundColor"), ("NSUnderlineColorAttributeName", "NSUnderlineColor"), ("NSStrikethroughStyleAttributeName", "NSStrikethrough"),
    ("NSParagraphStyleAttributeName", "NSParagraphStyle"), ("kCTParagraphStyleAttributeName", "NSParagraphStyle"), ("NSBaselineOffsetAttributeName", "NSBaselineOffset"),
    ("NSKernAttributeName", "NSKern"), ("kCTKernAttributeName", "NSKern"), ("NSLigatureAttributeName", "NSLigature"), ("NSLinkAttributeName", "NSLink"), ("NSAttachmentAttributeName", "NSAttachment"),
    ("NSShadowAttributeName", "NSShadow"), ("NSToolTipAttributeName", "NSToolTip"), ("NSCursorAttributeName", "NSCursor"),
    ("NSFontNameAttribute", NAME), ("kCTFontNameAttribute", NAME), ("NSFontFamilyAttribute", FAMILY), ("kCTFontFamilyNameAttribute", FAMILY), ("NSFontSizeAttribute", SIZE), ("kCTFontSizeAttribute", SIZE),
    ("NSFontFaceAttribute", STYLE), ("kCTFontStyleNameAttribute", STYLE), ("kCTFontFormatAttribute", FORMAT), ("NSFontTraitsAttribute", TRAITS), ("kCTFontTraitsAttribute", TRAITS), ("NSFontSymbolicTrait", SYMBOLIC),
    ("kCTFontSymbolicTrait", SYMBOLIC), ("NSFontWeightTrait", WEIGHT), ("kCTFontWeightTrait", WEIGHT), ("NSFontWidthTrait", WIDTH), ("kCTFontWidthTrait", WIDTH), ("NSFontSlantTrait", SLANT),
    ("kCTFontSlantTrait", SLANT), ("kCTFontFamilyNameKey", "CTFontFamilyName"), ("kCTFontSubFamilyNameKey", "CTFontSubFamilyName"), ("kCTFontFullNameKey", "CTFontFullName"),
    ("kCTFontPostScriptNameKey", "CTFontPostScriptName"), ("kCTFontStyleNameKey", "CTFontStyleName"), ("kCTFontPreferredFamilyNameKey", "CTFontPreferredFamilyName"),
    ("kCTFontPreferredSubFamilyNameKey", "CTFontPreferredSubFamilyName"),
];

pub fn find_name(name: &str) -> Option<*const ()> {
    let name = name.strip_prefix('_')?;
    if let Some(known) = NAMES.iter().find(|one| one.0 == name) {
        return Some(found::constant(known.1));
    }
    if let Some(weight) = name.strip_prefix("NSFontWeight") {
        let at = ["UltraLight", "Thin", "Light", "Regular", "Medium", "Semibold", "Bold", "Heavy", "Black"].iter().position(|one| *one == weight)?;
        return Some(found::value([-0.8f64, -0.6, -0.4, 0., 0.23, 0.3, 0.4, 0.56, 0.62][at]));
    }
    // Names of what a font may be told by, and is not here.
    if name.starts_with("kCTFont") && ["Attribute", "Key", "Trait"].iter().any(|end| name.ends_with(end)) {
        return Some(found::constant(name));
    }
    Some(super::names! { name;
        "CTFontCreateWithName" ct_font; "CTFontCreateWithFontDescriptor" ct_font_told; "CTFontCreateUIFontForLanguage" ct_font_ui; "CTFontCreateCopyWithAttributes" ct_font_copy;
        "CTFontCreateCopyWithSymbolicTraits" ct_font_traits; "CTFontGetSize" ct_size; "CTFontGetAscent" ct_ascent; "CTFontGetDescent" ct_descent; "CTFontGetLeading" ct_leading;
        "CTFontGetCapHeight" ct_capital; "CTFontGetXHeight" ct_small; "CTFontGetUnitsPerEm" ct_units; "CTFontGetMatrix" ct_matrix; "CTFontGetSymbolicTraits" ct_traits;
        "CTFontCopyFontDescriptor" ct_telling; "CTFontCopyName" ct_name; "CTFontCopyFamilyName" ct_family; "CTFontCopyPostScriptName" ct_postscript; "CTFontCopyTable" ct_table;
        "CTFontCopyVariationAxes" | "CTFontCopyVariation" | "CTFontCopyFeatures" ct_nothing; "CTFontGetGlyphsForCharacters" ct_glyphs; "CTFontGetAdvancesForGlyphs" ct_advances;
        "CTFontGetBoundingRectsForGlyphs" ct_bounds; "CTFontCreatePathForGlyph" ct_path; "CTFontDrawGlyphs" ct_draw_glyphs; "CTFontCreateForString" ct_for_text;
        "CTFontDescriptorCreateWithAttributes" cd_new; "CTFontDescriptorCreateWithNameAndSize" cd_named; "CTFontDescriptorCreateCopyWithAttributes" cd_with; "CTFontDescriptorCopyAttribute" cd_ask;
        "CTFontDescriptorCopyAttributes" cd_all; "CTFontDescriptorCreateMatchingFontDescriptors" cd_matching; "CTFontManagerCopyAvailableFontFamilyNames" families;
        "CTParagraphStyleCreate" paragraph_new;
        "CTFramesetterCreateWithAttributedString" setter; "CTFramesetterCreateFrame" setter_frame; "CTFramesetterSuggestFrameSizeWithConstraints" setter_size; "CTFrameDraw" frame_draw;
        "CTFrameGetLines" frame_lines; "CTFrameGetLineOrigins" frame_origins; "CTFrameGetVisibleStringRange" | "CTFrameGetStringRange" frame_range;
        "CTLineCreateWithAttributedString" line_new; "CTLineGetTypographicBounds" line_bounds; "CTLineGetBoundsWithOptions" line_box; "CTLineGetImageBounds" line_image_box; "CTLineDraw" line_draw;
        "CTLineGetStringRange" line_range; "CTLineGetGlyphCount" line_glyphs; "CTLineGetOffsetForStringIndex" line_offset; "CTLineGetStringIndexForPosition" line_place;
    })
}
