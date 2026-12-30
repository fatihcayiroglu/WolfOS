//! CoreText: a text with looks laid out in lines and drawn. Its fonts are
//! AppKit's, and there is one family of them (`fonts`).

use alloc::vec::Vec;
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use crate::{
    found::{Held, Range, constant, list, number, styled, table, text},
    graph,
    kit::things::{self, Side},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept},
    raw::{get, put},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Matrix, Point, Rect, Size},
    text::{after, letter, lines},
};

/// What a font shall be, as a table.
#[derive(Default)]
struct Wanted(Held);
keeps!(Wanted);
#[derive(Default)]
struct Setter(Held);
keeps!(Setter);
#[derive(Default)]
struct Frame {
    lines: RefCell<Vec<(Point, Id)>>,
    seen: Cell<Range>,
}
keeps!(Frame);
#[derive(Default)]
struct Line {
    text: Held,
    /// What of the text is in it.
    at: Cell<Range>,
    width: Cell<f64>,
    up: Cell<f64>,
    down: Cell<f64>,
}
keeps!(Line);
#[derive(Default)]
struct Paragraph {
    side: Cell<usize>,
    space: Cell<f64>,
    after: Cell<f64>,
    before: Cell<f64>,
    first: Cell<f64>,
    head: Cell<f64>,
    tail: Cell<f64>,
    cut: Cell<usize>,
}
keeps!(Paragraph);

pub const CLASSES: &[Own] = &[
    Own { name: "CTFontDescriptor", parent: "NSObject", keeps: keeping::<Wanted>(), does: does! { "copyWithZone:" crate::found::copy_is_itself; }, class_does: &[] },
    Own { name: "CTFramesetter", parent: "NSObject", keeps: keeping::<Setter>(), does: &[], class_does: &[] },
    Own { name: "CTFrame", parent: "NSObject", keeps: keeping::<Frame>(), does: does! { "dealloc" frame_end; }, class_does: &[] },
    Own { name: "CTLine", parent: "NSObject", keeps: keeping::<Line>(), does: &[], class_does: &[] },
    Own { name: "NSParagraphStyle", parent: "NSObject", keeps: keeping::<Paragraph>(), does: does! {
        "alignment" side; "lineSpacing" space; "paragraphSpacing" space_after; "paragraphSpacingBefore" space_before; "firstLineHeadIndent" first; "headIndent" head; "tailIndent" tail;
        "lineBreakMode" cut; "copyWithZone:" copy; "mutableCopyWithZone:" copy_open;
    }, class_does: does! { "defaultParagraphStyle" plain; } },
    Own { name: "NSMutableParagraphStyle", parent: "NSParagraphStyle", keeps: None, does: does! {
        "setAlignment:" set_side; "setLineSpacing:" set_space; "setParagraphSpacing:" set_space_after; "setParagraphSpacingBefore:" set_space_before; "setFirstLineHeadIndent:" set_first;
        "setHeadIndent:" set_head; "setTailIndent:" set_tail; "setLineBreakMode:" set_cut; "setParagraphStyle:" set_all;
    }, class_does: &[] },
];

// Paragraphs. Their side is kept to; what they say of spaces is kept, and used
// between lines.

macro_rules! parts {
    ($($get:ident $set:ident $part:ident $kind:ty;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            kept::<Paragraph>(object).$part.get()
        }
        extern "C" fn $set(object: Id, _: Sel, new: $kind) {
            kept::<Paragraph>(object).$part.set(new);
        }
    )* };
}
parts! {
    side set_side side usize;
    space set_space space f64;
    space_after set_space_after after f64;
    space_before set_space_before before f64;
    first set_first first f64;
    head set_head head f64;
    tail set_tail tail f64;
    cut set_cut cut usize;
}
extern "C" fn set_all(object: Id, _: Sel, from: Id) {
    let (to, from) = (kept::<Paragraph>(object), kept::<Paragraph>(from));
    to.side.set(from.side.get());
    to.cut.set(from.cut.get());
    for (to, from) in [(&to.space, &from.space), (&to.after, &from.after), (&to.before, &from.before), (&to.first, &from.first), (&to.head, &from.head), (&to.tail, &from.tail)] {
        to.set(from.get());
    }
}
extern "C" fn copy(object: Id, name: Sel, _: usize) -> Id {
    let new = objc::new("NSParagraphStyle");
    set_all(new, name, object);
    new
}
extern "C" fn copy_open(object: Id, name: Sel, _: usize) -> Id {
    let new = objc::new("NSMutableParagraphStyle");
    set_all(new, name, object);
    new
}
extern "C" fn plain(_: Id, _: Sel) -> Id {
    objc::autorelease(objc::new("NSParagraphStyle"))
}
/// What it is about, how long the value is, and where.
#[repr(C)]
#[derive(Clone, Copy)]
struct Setting {
    what: u32,
    size: usize,
    value: *const u8,
}
extern "C" fn paragraph_create(settings: *const Setting, count: usize) -> Id {
    let new = objc::new("NSParagraphStyle");
    let kept = kept::<Paragraph>(new);
    kept.side.set(4);
    for n in 0..count {
        let one = get(settings.wrapping_add(n));
        let real = || if one.size == 8 { get(one.value.cast::<f64>()) } else { 0. };
        match one.what {
            0 => kept.side.set(get(one.value).into()),
            1 => kept.first.set(real()),
            2 => kept.head.set(real()),
            3 => kept.tail.set(real()),
            6 => kept.cut.set(get(one.value).into()),
            10 | 16 => kept.space.set(real()),
            11 => kept.after.set(real()),
            12 => kept.before.set(real()),
            _ => {}
        }
    }
    new
}

// Fonts.

const FAMILY: &str = "NSFontFamilyAttribute";
const SIZE: &str = "NSFontSizeAttribute";
const TRAITS: &str = "NSCTFontTraitsAttribute";
/// `kCTFontFormatTrueType`: what all of them are.
const TRUE_TYPE: i64 = 3;
fn record(wanted: Id) -> Id {
    kept::<Wanted>(wanted).0.get()
}
fn want(record: Id) -> Id {
    let new = objc::create(objc::class("CTFontDescriptor"), 0);
    kept::<Wanted>(new).0.set(record);
    new
}
extern "C" fn descriptor_create(record: Id) -> Id {
    want(record)
}
extern "C" fn descriptor_and(from: Id, more: Id) -> Id {
    let mut all = table::pairs(record(from));
    for (key, value) in table::pairs(more) {
        match all.iter_mut().find(|known| crate::found::alike(known.0, key)) {
            Some(known) => known.1 = value,
            None => all.push((key, value)),
        }
    }
    want(table::make(&all))
}
extern "C" fn descriptor_get(wanted: Id, key: Id) -> Id {
    let value = table::get_value(record(wanted), &text::shown(key));
    if value.is_null() { value } else { objc::retain(value) }
}
fn described(font: Id) -> Id {
    let (look, size) = things::look_of(font);
    let (family, style) = things::font_words(font);
    let bits = i64::from(look.slanted) | if look.bold { 2 } else { 0 } | if look.fixed { 0x400 } else { 0 };
    let word = |name: &str| text::make(name);
    let traits = table::make(&[
        (word("NSCTFontSymbolicTrait"), number::whole(bits)), (word("NSCTFontWeightTrait"), number::real(if look.bold { 0.4 } else { 0. })),
        (word("NSCTFontProportionTrait"), number::real(0.)), (word("NSCTFontSlantTrait"), number::real(if look.slanted { 0.07 } else { 0. })),
    ]);
    want(table::make(&[
        (word(FAMILY), word(family)), (word("NSFontNameAttribute"), objc::send!(font, "fontName")), (word("NSFontFaceAttribute"), word(&style)), (word(SIZE), number::real(size)),
        (word(TRAITS), traits), (word("FontFormatAttribute"), number::whole(TRUE_TYPE)),
    ]))
}
extern "C" fn font_descriptor(font: Id) -> Id {
    described(font)
}
/// All fonts there are for one: its family has four, whatever it is called.
extern "C" fn descriptor_matches(wanted: Id, _: Id) -> Id {
    let near = font_of(wanted, 0.);
    let (look, size) = things::look_of(near);
    let all = [(false, false), (true, false), (false, true), (true, true)].map(|(bold, slanted)| objc::autorelease(described(things::new_font(size, bold, slanted, look.fixed))));
    objc::retain(list::make(&all))
}
extern "C" fn descriptor_match(wanted: Id, _: Id) -> Id {
    described(font_of(wanted, 0.))
}
fn font_of(wanted: Id, size: f64) -> Id {
    let record = record(wanted);
    let said = |key: &str| table::get_value(record, key);
    let name = [FAMILY, "NSFontNameAttribute"].map(|key| text::shown(said(key))).join(" ").to_lowercase();
    let has = |all: &[&str]| all.iter().any(|part| name.contains(part));
    let traits = said(TRAITS);
    let real = |key: &str| {
        let value = if traits.is_null() { traits } else { table::get_value(traits, key) };
        if value.is_null() { 0. } else { objc::send!(value, "doubleValue"; f64) }
    };
    let bits = real("NSCTFontSymbolicTrait") as i64;
    let own = said(SIZE);
    let size = if size > 0. { size } else if own.is_null() { 12. } else { objc::send!(own, "doubleValue"; f64) };
    things::new_font(
        size,
        bits & 2 != 0 || real("NSCTFontWeightTrait") > 0.25 || has(&["bold"]),
        bits & 1 != 0 || real("NSCTFontSlantTrait") > 0.03 || has(&["italic", "oblique"]),
        bits & 0x400 != 0 || has(&["mono", "courier", "menlo", "monaco"]),
    )
}
extern "C" fn font_create(wanted: Id, size: f64, _: *const Matrix) -> Id {
    objc::retain(font_of(wanted, size))
}
extern "C" fn font_named(name: Id, size: f64, _: *const Matrix) -> Id {
    objc::retain(objc::send!(objc::class("NSFont").cast::<u8>(), "fontWithName:size:", name, size))
}
extern "C" fn font_size(font: Id) -> f64 {
    things::look_of(font).1
}
extern "C" fn font_up(font: Id) -> f64 {
    things::height_of(font).0
}
extern "C" fn font_down(font: Id) -> f64 {
    things::height_of(font).1
}
extern "C" fn font_leading(_: Id) -> f64 {
    0.
}
extern "C" fn font_name(font: Id) -> Id {
    objc::retain(objc::send!(font, "fontName"))
}
extern "C" fn font_family(font: Id) -> Id {
    objc::retain(text::make(things::font_words(font).0))
}
extern "C" fn font_word(font: Id, key: Id) -> Id {
    let (family, style) = things::font_words(font);
    match &*text::shown(key) {
        "CTFontFamilyName" => font_family(font),
        "CTFontSubFamilyName" => objc::retain(text::make(&style)),
        "CTFontFullName" => objc::retain(text::make(&alloc::format!("{family} {style}"))),
        "CTFontPostScriptName" => font_name(font),
        _ => null_mut(),
    }
}
/// Its tables are not Apple's, and it has nothing one could vary.
extern "C" fn font_table(_: Id, _: u32, _: u32) -> Id {
    null_mut()
}
extern "C" fn font_ways(_: Id) -> Id {
    null_mut()
}

// Lines.

/// The looks at each part of a text: from where, the font, the rest.
fn font_in(looks: Id) -> Id {
    let font = if looks.is_null() { looks } else { table::get_value(looks, "NSFont") };
    if font.is_null() { things::new_font(12., false, false, false) } else { font }
}
/// Ends of parts, and what each looks like.
struct Looks(Vec<(usize, Id, Id)>);
impl Looks {
    fn of(text: Id) -> (Vec<u16>, Self) {
        let (units, parts) = styled::parts(text);
        let mut end = 0;
        let all = parts.into_iter().map(|(count, looks)| {
            end += count;
            (end, font_in(looks), looks)
        }).collect();
        (units, Self(all))
    }
    fn at(&self, at: usize) -> (usize, Id, Id) {
        self.0.get(self.0.partition_point(|one| one.0 <= at)).copied().unwrap_or_else(|| (usize::MAX, things::new_font(12., false, false, false), null_mut()))
    }
}
fn new_line(text: Id, looks: &Looks, at: core::ops::Range<usize>, width: f64) -> Id {
    let new = objc::create(objc::class("CTLine"), 0);
    let kept = kept::<Line>(new);
    kept.text.set(text);
    kept.at.set(Range { at: at.start, count: at.len() });
    kept.width.set(width);
    let (mut up, mut down) = things::height_of(looks.at(at.start).1);
    let mut from = at.start;
    while from < at.end {
        let (end, font, _) = looks.at(from);
        let (above, below) = things::height_of(font);
        (up, down) = (up.max(above), down.max(below));
        from = end;
    }
    kept.up.set(up);
    kept.down.set(down);
    new
}
extern "C" fn line_create(text: Id) -> Id {
    let (units, looks) = Looks::of(text);
    let width = wide(&units, &looks, 0..units.len());
    new_line(text, &looks, 0..units.len(), width)
}
fn wide(units: &[u16], looks: &Looks, at: core::ops::Range<usize>) -> f64 {
    let (mut x, mut from) = (0., at.start);
    while from < at.end {
        x += things::advance(looks.at(from).1, letter(units, from).0);
        from += letter(units, from).1;
    }
    x
}
extern "C" fn line_draw(line: Id, context: Id) {
    let at = graph::of(context).text_at();
    draw_line(line, context, at);
}
fn draw_line(line: Id, context: Id, at: Point) {
    let kept = kept::<Line>(line);
    let (units, looks) = Looks::of(kept.text.get());
    let range = kept.at.get().all();
    let place = graph::of(context);
    let (mut x, mut from) = (at.x, range.start);
    while from < range.end {
        let (end, font, record) = looks.at(from);
        let end = end.min(range.end);
        let said = |key: &str| if record.is_null() { record } else { table::get_value(record, key) };
        let ink = [said("CTForegroundColor"), said("NSColor")].into_iter().find(|one| !one.is_null()).map_or(Colour::of(0), graph::colour_of);
        let (look, size) = things::look_of(font);
        let start = x;
        for ch in char::decode_utf16(units[from..end].iter().copied()) {
            let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
            if !ch.is_whitespace() {
                place.letter(ch, look, size, Point { x, y: at.y }, &Matrix::SAME, ink);
            }
            x += things::advance(font, ch);
        }
        let under = said("NSUnderline");
        let style = if under.is_null() { 0 } else { objc::send!(under, "integerValue"; i64) & 0xf };
        if style != 0 {
            let own = [said("NSUnderlineColor"), said("CTUnderlineColor")].into_iter().find(|one| !one.is_null()).map_or(ink, graph::colour_of);
            let thick = (size / 14.).max(1.) * if style == 2 { 2. } else { 1. };
            place.fill_rect(Rect::new(start, at.y - size / 9. - thick, x - start, thick), own);
            if style == 9 {
                place.fill_rect(Rect::new(start, at.y - size / 9. - thick * 3., x - start, thick), own);
            }
        }
        from = end;
    }
}
extern "C" fn line_size(line: Id, up: *mut f64, down: *mut f64, leading: *mut f64) -> f64 {
    let kept = kept::<Line>(line);
    for (to, value) in [(up, kept.up.get()), (down, kept.down.get()), (leading, 0.)] {
        if !to.is_null() {
            put(to, value);
        }
    }
    kept.width.get()
}
extern "C" fn line_range(line: Id) -> Range {
    kept::<Line>(line).at.get()
}
extern "C" fn line_offset(line: Id, at: usize, second: *mut f64) -> f64 {
    let range = line_range(line).all();
    let (units, looks) = Looks::of(kept::<Line>(line).text.get());
    let x = wide(&units, &looks, range.start..at.clamp(range.start, range.end));
    if !second.is_null() {
        put(second, x);
    }
    x
}
extern "C" fn line_place(line: Id, at: Point) -> usize {
    let range = line_range(line).all();
    let (units, looks) = Looks::of(kept::<Line>(line).text.get());
    let (mut x, mut from) = (0., range.start);
    while from < range.end {
        let next = after(&units, from).max(from + 1).min(range.end);
        let more = wide(&units, &looks, from..next);
        if at.x < x + more / 2. {
            break;
        }
        x += more;
        from = next;
    }
    from
}

// Frames: lines in a rectangle.

/// The lines of a part of a text in a room that wide: where each stands from
/// above, what the whole needs, and where it stopped.
fn fill(text: Id, range: Range, room: Size) -> (Vec<(Point, Id)>, Size, usize) {
    let (units, looks) = Looks::of(text);
    let start = range.at.min(units.len());
    let end = if range.count == 0 { units.len() } else { range.end().min(units.len()) };
    let part = &units[start..end];
    let width = if room.width > 0. { room.width } else { f64::INFINITY };
    let mut all = Vec::new();
    let (mut top, mut most, mut stop) = (0., 0f64, start);
    for one in lines(part, width, |at| things::advance(looks.at(start + at).1, letter(part, at).0)) {
        let at = start + one.at.start..start + one.at.end;
        let record = looks.at(at.start.min(units.len().saturating_sub(1))).2;
        let style = if record.is_null() { record } else { table::get_value(record, "NSParagraphStyle") };
        let line = objc::autorelease(new_line(text, &looks, at, one.width));
        let kept = kept::<Line>(line);
        let (up, down) = (kept.up.get(), kept.down.get());
        if room.height > 0. && top + up + down > room.height + 0.5 {
            break;
        }
        let (side, more) = if style.is_null() { (Side::Left, 0.) } else { (Side::of(side(style, core::ptr::null())), space(style, core::ptr::null())) };
        let spare = if width.is_finite() { (width - one.width).max(0.) } else { 0. };
        let x = match side { Side::Left => 0., Side::Middle => spare / 2., Side::Right => spare };
        all.push((Point { x, y: top + up }, line));
        top += up + down + more;
        most = most.max(one.width);
        stop = start + one.next;
    }
    (all, Size { width: libm::ceil(most), height: libm::ceil(top) }, stop)
}
extern "C" fn setter_create(text: Id) -> Id {
    let new = objc::create(objc::class("CTFramesetter"), 0);
    kept::<Setter>(new).0.set_copy(text);
    new
}
extern "C" fn setter_size(setter: Id, range: Range, _: Id, room: Size, fits: *mut Range) -> Size {
    // As good as no limit at all.
    let near = |n: f64| if n >= 1e30 { 0. } else { n };
    let (_, size, stop) = fill(kept::<Setter>(setter).0.get(), range, Size { width: near(room.width), height: near(room.height) });
    if !fits.is_null() {
        put(fits, Range { at: range.at, count: stop - range.at.min(stop) });
    }
    size
}
extern "C" fn setter_frame(setter: Id, range: Range, path: Id, _: Id) -> Id {
    let room = graph::path_of(path).bounds().unwrap_or_default();
    let (all, _, stop) = fill(kept::<Setter>(setter).0.get(), range, room.size);
    let new = objc::create(objc::class("CTFrame"), 0);
    let kept = kept::<Frame>(new);
    kept.seen.set(Range { at: range.at, count: stop - range.at.min(stop) });
    // Upwards from the lower left, as all here.
    kept.lines.replace(all.into_iter().map(|(at, line)| (Point { x: room.at.x + at.x, y: room.top() - at.y }, objc::retain(line))).collect());
    new
}
extern "C" fn frame_end(object: Id, name: Sel) {
    for (_, line) in kept::<Frame>(object).lines.take() {
        objc::release(line);
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn frame_draw(frame: Id, context: Id) {
    for &(at, line) in kept::<Frame>(frame).lines.borrow().iter() {
        draw_line(line, context, at);
    }
}
extern "C" fn frame_lines(frame: Id) -> Id {
    let all: Vec<Id> = kept::<Frame>(frame).lines.borrow().iter().map(|one| one.1).collect();
    list::make(&all)
}
extern "C" fn frame_places(frame: Id, range: Range, to: *mut Point) {
    let all = kept::<Frame>(frame).lines.borrow();
    let count = if range.count == 0 { all.len() } else { range.count };
    for (n, one) in all.iter().skip(range.at).take(count).enumerate() {
        put(to.wrapping_add(n), one.0);
    }
}
extern "C" fn frame_range(frame: Id) -> Range {
    kept::<Frame>(frame).seen.get()
}

pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(own) = name.strip_prefix("_kCT") {
        return Some(constant(match own {
            "FontAttributeName" => "NSFont",
            "ForegroundColorAttributeName" => "CTForegroundColor",
            "ParagraphStyleAttributeName" => "NSParagraphStyle",
            "UnderlineStyleAttributeName" => "NSUnderline",
            "UnderlineColorAttributeName" => "CTUnderlineColor",
            "BackgroundColorAttributeName" => "CTBackgroundColor",
            "FontFamilyNameAttribute" => FAMILY,
            "FontNameAttribute" => "NSFontNameAttribute",
            "FontStyleNameAttribute" => "NSFontFaceAttribute",
            "FontSizeAttribute" => SIZE,
            "FontTraitsAttribute" => TRAITS,
            "FontSymbolicTrait" => "NSCTFontSymbolicTrait",
            "FontWeightTrait" => "NSCTFontWeightTrait",
            "FontWidthTrait" => "NSCTFontProportionTrait",
            "FontSlantTrait" => "NSCTFontSlantTrait",
            "FontFamilyNameKey" => "CTFontFamilyName",
            "FontSubFamilyNameKey" => "CTFontSubFamilyName",
            "FontFullNameKey" => "CTFontFullName",
            "FontPostScriptNameKey" => "CTFontPostScriptName",
            "FontVariationAttribute" | "FontVariationAxisIdentifierKey" | "FontVariationAxisDefaultValueKey" | "FontVariationAxisMinimumValueKey" | "FontVariationAxisMaximumValueKey"
            | "FontFeatureSettingsAttribute" | "FontFeatureTypeIdentifierKey" | "FontFeatureSelectorIdentifierKey" | "FontRegistrationScopeAttribute" | "FontFormatAttribute" => own,
            _ => return None,
        }));
    }
    Some(match name.strip_prefix("_CT")? {
        "FontDescriptorCreateWithAttributes" => descriptor_create as *const (),
        "FontDescriptorCreateCopyWithAttributes" => descriptor_and as *const (),
        "FontDescriptorCopyAttribute" => descriptor_get as *const (),
        "FontDescriptorCreateMatchingFontDescriptors" => descriptor_matches as *const (),
        "FontDescriptorCreateMatchingFontDescriptor" => descriptor_match as *const (),
        "FontCopyFontDescriptor" => font_descriptor as *const (),
        "FontCreateWithFontDescriptor" => font_create as *const (),
        "FontCreateWithName" => font_named as *const (),
        "FontGetSize" => font_size as *const (),
        "FontGetAscent" => font_up as *const (),
        "FontGetDescent" => font_down as *const (),
        "FontGetLeading" => font_leading as *const (),
        "FontCopyPostScriptName" => font_name as *const (),
        "FontCopyFamilyName" => font_family as *const (),
        "FontCopyName" => font_word as *const (),
        "FontCopyTable" => font_table as *const (),
        "FontCopyVariationAxes" => font_ways as *const (),
        "ParagraphStyleCreate" => paragraph_create as *const (),
        "LineCreateWithAttributedString" => line_create as *const (),
        "LineDraw" => line_draw as *const (),
        "LineGetTypographicBounds" => line_size as *const (),
        "LineGetStringRange" => line_range as *const (),
        "LineGetOffsetForStringIndex" => line_offset as *const (),
        "LineGetStringIndexForPosition" => line_place as *const (),
        "FramesetterCreateWithAttributedString" => setter_create as *const (),
        "FramesetterSuggestFrameSizeWithConstraints" => setter_size as *const (),
        "FramesetterCreateFrame" => setter_frame as *const (),
        "FrameDraw" => frame_draw as *const (),
        "FrameGetLines" => frame_lines as *const (),
        "FrameGetLineOrigins" => frame_places as *const (),
        "FrameGetVisibleStringRange" => frame_range as *const (),
        _ => return None,
    })
}
