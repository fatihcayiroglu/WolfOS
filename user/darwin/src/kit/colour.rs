//! Colours, pictures, and drawing as AppKit has it: `NSColor`, `NSImage`,
//! `NSBezierPath`, `NSGraphicsContext`.

use alloc::{rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use wolfos_cocoa::{
    look::{How, Told},
    paint::{Canvas, Colour, Colours, Way},
    path::{Cap, Join, Path, Stroke},
    shape::{Matrix, Point, Rect, Size},
};

use wolfos_winpe::format::Arguments;

use crate::{
    lock::Shared,
    draw::{self, context},
    found::{Held, constant, list, one_for_all, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{get, maybe},
};

#[derive(Default)]
struct Ink {
    colour: Cell<Colour>,
    /// A picture all over, instead.
    picture: Held,
}
keeps!(Ink);
#[derive(Default)]
struct Picture {
    canvas: RefCell<Option<Rc<Canvas>>>,
    size: Cell<Size>,
    bits: Cell<(usize, usize)>,
    parts: RefCell<Vec<Id>>,
    is_mask: Cell<bool>,
    name: Held,
}
impl Drop for Picture {
    fn drop(&mut self) {
        for one in self.parts.take() {
            objc::release(one);
        }
        if self.bits.get().0 != 0 {
            crate::memory::free(self.bits.get().0 as *mut u8);
        }
    }
}
keeps!(Picture);
#[derive(Default)]
struct Shape {
    path: RefCell<Path>,
    line: Cell<Stroke>,
    dash: RefCell<(f64, Vec<f64>)>,
    odd: Cell<bool>,
}
keeps!(Shape);
#[derive(Default)]
struct Graphics {
    context: Held,
    flipped: Cell<bool>,
}
keeps!(Graphics);
#[derive(Default)]
struct Run(RefCell<Colours>);
keeps!(Run);
#[derive(Default)]
struct Shade {
    by: Cell<Size>,
    far: Cell<f64>,
    colour: Held,
}
keeps!(Shade);

pub const CLASSES: &[Own] = &[
    Own { name: "NSColor", parent: "NSObject", keeps: keeping::<Ink>(), does: does! {
        "CGColor" cg; "redComponent" red; "greenComponent" green; "blueComponent" blue; "alphaComponent" alpha; "whiteComponent" white; "getRed:green:blue:alpha:" get_rgb; "getWhite:alpha:" get_white;
        "hueComponent" hue; "saturationComponent" saturation; "brightnessComponent" brightness; "getHue:saturation:brightness:alpha:" get_hsb;
        "colorUsingColorSpace:" as_plain; "colorUsingColorSpaceName:" as_plain; "colorUsingColorSpaceName:device:" as_plain; "colorWithAlphaComponent:" with_alpha; "blendedColorWithFraction:ofColor:" blended;
        "set" set; "setFill" set_fill; "setStroke" set_stroke; "isEqual:" same; "hash" hash; "copyWithZone:" crate::found::copy_is_itself; "numberOfComponents" four; "getComponents:" components;
        "colorSpace" its_space; "drawSwatchInRect:" swatch; "patternImage" its_picture;
    }, class_does: does! {
        "colorWithSRGBRed:green:blue:alpha:" rgb; "colorWithRed:green:blue:alpha:" rgb; "colorWithCalibratedRed:green:blue:alpha:" rgb; "colorWithDeviceRed:green:blue:alpha:" rgb; "colorWithDisplayP3Red:green:blue:alpha:" rgb;
        "colorWithWhite:alpha:" grey; "colorWithCalibratedWhite:alpha:" grey; "colorWithDeviceWhite:alpha:" grey; "colorWithGenericGamma22White:alpha:" grey;
        "colorWithHue:saturation:brightness:alpha:" hsb; "colorWithCalibratedHue:saturation:brightness:alpha:" hsb; "colorWithDeviceHue:saturation:brightness:alpha:" hsb;
        "colorWithCGColor:" from_cg; "colorWithPatternImage:" pattern;
        "blackColor" fixed::<0x000000>; "whiteColor" fixed::<0xffffff>; "redColor" fixed::<0xff0000>; "greenColor" fixed::<0x00ff00>; "blueColor" fixed::<0x0000ff>; "yellowColor" fixed::<0xffff00>;
        "cyanColor" fixed::<0x00ffff>; "magentaColor" fixed::<0xff00ff>; "orangeColor" fixed::<0xff8000>; "purpleColor" fixed::<0x800080>; "brownColor" fixed::<0x996633>;
        "grayColor" fixed::<0x808080>; "lightGrayColor" fixed::<0xaaaaaa>; "darkGrayColor" fixed::<0x555555>; "clearColor" clear;
        "systemRedColor" fixed::<0xff3b30>; "systemGreenColor" fixed::<0x28cd41>; "systemBlueColor" fixed::<0x007aff>; "systemOrangeColor" fixed::<0xff9500>; "systemYellowColor" fixed::<0xffcc00>;
        "systemPurpleColor" fixed::<0xaf52de>; "systemPinkColor" fixed::<0xff2d55>; "systemBrownColor" fixed::<0xa2845e>; "systemGrayColor" fixed::<0x8e8e93>; "systemTealColor" fixed::<0x59adc4>; "systemIndigoColor" fixed::<0x5856d6>;
        "textColor" fixed::<{ look::TEXT }>; "labelColor" fixed::<{ look::TEXT }>; "controlTextColor" fixed::<{ look::TEXT }>; "windowFrameTextColor" fixed::<{ look::TEXT }>; "headerTextColor" fixed::<{ look::TEXT }>;
        "secondaryLabelColor" fixed::<{ look::QUIET }>; "tertiaryLabelColor" fixed::<{ look::FAINT }>; "quaternaryLabelColor" fixed::<{ look::FAINT }>; "disabledControlTextColor" fixed::<{ look::FAINT }>;
        "placeholderTextColor" fixed::<{ look::FAINT }>; "textBackgroundColor" fixed::<{ look::FIELD }>; "controlBackgroundColor" fixed::<{ look::FIELD }>; "controlColor" fixed::<{ look::BUTTON }>;
        "windowBackgroundColor" fixed::<{ look::WINDOW }>; "underPageBackgroundColor" fixed::<{ look::WINDOW }>; "controlLightHighlightColor" fixed::<0xffffff>; "controlHighlightColor" fixed::<0xf4f4f4>;
        "controlShadowColor" fixed::<{ look::EDGE }>; "controlDarkShadowColor" fixed::<{ look::EDGE }>; "gridColor" fixed::<{ look::GRID }>; "separatorColor" fixed::<{ look::GRID }>; "headerColor" fixed::<{ look::WINDOW }>;
        "controlAccentColor" fixed::<{ look::ACCENT }>; "keyboardFocusIndicatorColor" fixed::<{ look::ACCENT }>; "alternateSelectedControlColor" fixed::<{ look::ACCENT }>; "selectedMenuItemColor" fixed::<{ look::ACCENT }>;
        "selectedContentBackgroundColor" fixed::<{ look::ACCENT }>; "unemphasizedSelectedContentBackgroundColor" fixed::<{ look::RESTING }>; "secondarySelectedControlColor" fixed::<{ look::RESTING }>; "linkColor" fixed::<{ look::ACCENT }>;
        "selectedTextBackgroundColor" fixed::<{ look::CHOSEN }>; "selectedControlColor" fixed::<{ look::CHOSEN }>; "selectedTextColor" fixed::<{ look::TEXT }>; "selectedControlTextColor" fixed::<{ look::TEXT }>;
        "alternateSelectedControlTextColor" fixed::<{ look::ON }>; "selectedMenuItemTextColor" fixed::<{ look::ON }>; "controlAlternatingRowBackgroundColors" stripes; "alternatingContentBackgroundColors" stripes;
    } },
    Own { name: "NSAppearance", parent: "NSObject", keeps: keeping::<Appearance>(), does: does! { "name" appearance_name; "bestMatchFromAppearancesWithNames:" appearance_best; }, class_does: does! {
        "appearanceNamed:" appearance_named; "currentAppearance" appearance_now; "currentDrawingAppearance" appearance_now;
    } },
    Own { name: "NSColorSpace", parent: "NSObject", keeps: None, does: does! { "numberOfColorComponents" three; "colorSpaceModel" one; }, class_does: does! {
        "sRGBColorSpace" space; "genericRGBColorSpace" space; "deviceRGBColorSpace" space; "displayP3ColorSpace" space; "genericGrayColorSpace" space; "deviceGrayColorSpace" space;
        "genericGamma22GrayColorSpace" space;
    } },
    Own { name: "NSImage", parent: "NSObject", keeps: keeping::<Picture>(), does: does! {
        "setCacheMode:" image_no_cache; "initWithSize:" image_sized; "initWithData:" image_data; "initWithContentsOfFile:" image_file; "initByReferencingFile:" image_file; "initWithCGImage:size:" image_cg; "size" image_size; "setSize:" image_set_size;
        "addRepresentation:" image_add; "representations" image_parts; "lockFocus" image_lock; "lockFocusFlipped:" image_lock_flipped; "unlockFocus" image_unlock; "isValid" image_is_valid; "setTemplate:" image_set_mask; "isTemplate" image_is_mask;
        "drawInRect:" image_draw; "drawInRect:fromRect:operation:fraction:" image_draw_part; "drawInRect:fromRect:operation:fraction:respectFlipped:hints:" image_draw_part_too;
        "drawAtPoint:fromRect:operation:fraction:" image_draw_at; "setName:" image_set_name; "name" image_name; "CGImageForProposedRect:context:hints:" image_as_cg; "copyWithZone:" image_copy;
        "setFlipped:" crate::block::nothing;
    }, class_does: does! { "imageNamed:" image_named; "imageWithSize:flipped:drawingHandler:" image_drawn; } },
    Own { name: "NSImageRep", parent: "NSObject", keeps: keeping::<Picture>(), does: does! { "size" image_size; "setSize:" image_set_size; "pixelsWide" part_wide; "pixelsHigh" part_high; }, class_does: &[] },
    Own { name: "NSBitmapImageRep", parent: "NSImageRep", keeps: None, does: does! {
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bitmapFormat:bytesPerRow:bitsPerPixel:" part_formed;
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:" part_plain;
        "bitmapData" part_bits; "bytesPerRow" part_row; "bitmapImageRepByRetaggingWithColorSpace:" crate::block::same_with; "bitmapImageRepByConvertingToColorSpace:renderingIntent:" crate::block::same_with;
        "initWithCGImage:" part_cg; "CGImage" part_as_cg; "colorAtX:y:" part_colour;
    }, class_does: &[] },
    Own { name: "NSGraphicsContext", parent: "NSObject", keeps: keeping::<Graphics>(), does: does! {
        "CGContext" graphics_cg; "graphicsPort" graphics_cg; "isFlipped" graphics_flipped; "saveGraphicsState" graphics_save; "restoreGraphicsState" graphics_restore; "flushGraphics" crate::block::nothing;
        "setShouldAntialias:" crate::block::nothing; "setImageInterpolation:" crate::block::nothing; "setCompositingOperation:" crate::block::nothing;
    }, class_does: does! {
        "currentContext" graphics_now; "setCurrentContext:" graphics_set; "saveGraphicsState" graphics_save_now; "restoreGraphicsState" graphics_restore_now; "graphicsContextWithCGContext:flipped:" graphics_with;
        "graphicsContextWithGraphicsPort:flipped:" graphics_with; "currentContextDrawingToScreen" yes;
    } },
    Own { name: "NSBezierPath", parent: "NSObject", keeps: keeping::<Shape>(), does: does! {
        "moveToPoint:" path_go; "lineToPoint:" path_line; "curveToPoint:controlPoint1:controlPoint2:" path_curve; "relativeLineToPoint:" path_line_by; "relativeMoveToPoint:" path_go_by; "closePath" path_close;
        "appendBezierPathWithRect:" path_rect; "appendBezierPathWithOvalInRect:" path_oval; "appendBezierPathWithRoundedRect:xRadius:yRadius:" path_round; "appendBezierPath:" path_add;
        "appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:clockwise:" path_arc_way; "appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:" path_arc; "removeAllPoints" path_empty;
        "fill" path_fill; "stroke" path_stroke; "addClip" path_clip; "setClip" path_clip; "setLineWidth:" path_set_width; "lineWidth" path_width; "setLineCapStyle:" path_set_cap; "setLineJoinStyle:" path_set_join;
        "setMiterLimit:" path_set_miter; "setLineDash:count:phase:" path_set_dash; "setWindingRule:" path_set_rule; "bounds" path_bounds; "controlPointBounds" path_bounds; "isEmpty" path_is_empty;
        "containsPoint:" path_has; "currentPoint" path_here; "transformUsingAffineTransform:" path_by; "copyWithZone:" path_copy; "elementCount" path_count;
    }, class_does: does! {
        "bezierPath" path_new; "bezierPathWithRect:" path_of_rect; "bezierPathWithOvalInRect:" path_of_oval; "bezierPathWithRoundedRect:xRadius:yRadius:" path_of_round; "fillRect:" fill_rect;
        "strokeRect:" stroke_rect; "strokeLineFromPoint:toPoint:" stroke_line; "clipRect:" clip_rect; "defaultLineWidth" usual_width; "setDefaultLineWidth:" set_usual_width;
    } },
    Own { name: "NSAffineTransform", parent: "NSObject", keeps: keeping::<Moves>(), does: does! {
        "translateXBy:yBy:" moves_by; "scaleBy:" moves_scale; "scaleXBy:yBy:" moves_scales; "rotateByDegrees:" moves_turn; "rotateByRadians:" moves_turn_round; "invert" moves_back; "concat" moves_concat; "set" moves_concat;
        "transformPoint:" moves_point; "transformSize:" moves_size; "appendTransform:" moves_append; "prependTransform:" moves_prepend; "transformStruct" moves_get; "setTransformStruct:" moves_set;
        "transformBezierPath:" moves_path;
    }, class_does: does! { "transform" moves_new; } },
    Own { name: "NSGradient", parent: "NSObject", keeps: keeping::<Run>(), does: does! {
        "initWithStartingColor:endingColor:" run_two; "initWithColors:" run_many; "initWithColorsAndLocations:" run_with_places; "initWithColors:atLocations:colorSpace:" run_at; "drawInRect:angle:" run_rect; "drawInBezierPath:angle:" run_path; "drawFromPoint:toPoint:options:" run_line;
    }, class_does: &[] },
    Own { name: "NSShadow", parent: "NSObject", keeps: keeping::<Shade>(), does: does! {
        "shadowOffset" shade_by; "setShadowOffset:" shade_set_by; "shadowBlurRadius" shade_far; "setShadowBlurRadius:" shade_set_far; "shadowColor" shade_colour; "setShadowColor:" shade_set_colour; "set" shade_set;
        "copyWithZone:" shade_copy;
    }, class_does: &[] },
    Own { name: "NSCursor", parent: "NSObject", keeps: None, does: does! { "set" crate::block::nothing; "push" crate::block::nothing; "pop" crate::block::nothing; "initWithImage:hotSpot:" cursor_with; }, class_does: does! {
        "arrowCursor" cursor; "IBeamCursor" cursor; "pointingHandCursor" cursor; "crosshairCursor" cursor; "resizeLeftRightCursor" cursor; "resizeUpDownCursor" cursor; "openHandCursor" cursor; "closedHandCursor" cursor;
        "currentCursor" cursor; "operationNotAllowedCursor" cursor; "hide" crate::block::nothing; "unhide" crate::block::nothing; "pop" crate::block::nothing; "setHiddenUntilMouseMoves:" crate::block::nothing;
    } },
];

/// How things of AppKit's look here.
pub use wolfos_cocoa::look;

/// What the desktop said, and how the program is drawn, asked once; neither where a
/// person wants programs as they are elsewhere.
static HOW: Shared<Option<(Option<Told>, How)>> = Shared::new(None);
fn how() -> (Option<Told>, How) {
    if let Some(how) = *HOW.take() {
        return how;
    }
    let told = crate::found::list::read_file("/etc/wolfos/look").and_then(|bytes| Told::read(core::str::from_utf8(&bytes).ok()?));
    // The first macOS with a dark look is 10.14.
    let follows = crate::parts::program().image.made_for >= 10 << 16 | 14 << 8 && !crate::found::bundle::says_yes("NSRequiresAquaSystemAppearance");
    let how = (told, told.map_or(How::Own, |told| told.how(follows)));
    *HOW.take() = Some(how);
    how
}
fn is_dark() -> bool {
    matches!(how(), (Some(Told { dark: true, .. }), How::Desk(_)))
}
/// A colour of `look`, or the one it is.
pub fn ink(what: u32) -> Colour {
    Colour::of(how().1.colour(what))
}

// NSAppearance: there are two, and what they are called.

const LIGHT: &str = "NSAppearanceNameAqua";
const DARK: &str = "NSAppearanceNameDarkAqua";
#[derive(Default)]
struct Appearance(Cell<bool>);
keeps!(Appearance);
fn appearance(dark: bool) -> Id {
    let new = objc::create(objc::class("NSAppearance"), 0);
    kept::<Appearance>(new).0.set(dark);
    objc::autorelease(new)
}
pub extern "C" fn appearance_now(_: Id, _: Sel) -> Id {
    appearance(is_dark())
}
extern "C" fn appearance_named(_: Id, _: Sel, name: Id) -> Id {
    match &*text::shown(name) {
        LIGHT => appearance(false),
        DARK => appearance(true),
        _ => null_mut(),
    }
}
extern "C" fn appearance_name(object: Id, _: Sel) -> Id {
    text::make(if kept::<Appearance>(object).0.get() { DARK } else { LIGHT })
}
/// The one of these that is most like it: with none of its own, the light one.
extern "C" fn appearance_best(object: Id, name: Sel, names: Id) -> Id {
    let own = text::shown(appearance_name(object, name));
    let names = list::items(names);
    let find = |wanted: &str| names.iter().copied().find(|&one| *text::shown(one) == *wanted);
    find(&own).or_else(|| find(LIGHT)).unwrap_or(null_mut())
}
/// A program that wants to be light is, all of it; it is not made dark: what it draws
/// itself would not follow.
pub extern "C" fn set_appearance(_: Id, _: Sel, wanted: Id) {
    if !wanted.is_null() && !kept::<Appearance>(wanted).0.get() && is_dark()
        && let (Some(told), _) = how()
        && !told.strong
    {
        *HOW.take() = Some((Some(told), told.how(false)));
    }
}

// Colours.

pub fn make(colour: Colour) -> Id {
    let new = objc::create(objc::class("NSColor"), 0);
    kept::<Ink>(new).colour.set(colour);
    objc::autorelease(new)
}
pub fn of(rgb: u32) -> Id {
    make(ink(rgb))
}
/// What an `NSColor` is; nothing for none.
pub fn colour(object: Id) -> Colour {
    if object.is_null() { Colour::default() } else { kept::<Ink>(object).colour.get() }
}
extern "C" fn rgb(_: Id, _: Sel, r: f64, g: f64, b: f64, a: f64) -> Id {
    make(Colour::new(r.clamp(0., 1.), g.clamp(0., 1.), b.clamp(0., 1.), a.clamp(0., 1.)))
}
extern "C" fn grey(class: Id, name: Sel, w: f64, a: f64) -> Id {
    rgb(class, name, w, w, w, a)
}
extern "C" fn clear(_: Id, _: Sel) -> Id {
    make(Colour::default())
}
extern "C" fn fixed<const RGB: u32>(_: Id, _: Sel) -> Id {
    of(RGB)
}
extern "C" fn stripes(_: Id, _: Sel) -> Id {
    list::make(&[of(look::FIELD), of(look::STRIPE)])
}
extern "C" fn from_cg(_: Id, _: Sel, other: Id) -> Id {
    if other.is_null() { other } else { make(draw::colour_of(other)) }
}
extern "C" fn pattern(_: Id, _: Sel, image: Id) -> Id {
    // Where only one colour can be, it is that of the whole picture.
    let all = if image.is_null() { None } else { pixels(image) };
    let sum = all.map_or([0; 4], |all| all.pixels.iter().fold([0u64; 4], |sum, &one| [0, 1, 2, 3].map(|n| sum[n] + u64::from(one >> (24 - 8 * n) & 255))));
    let part = |n: usize| if sum[0] == 0 { 1. } else { sum[n] as f64 / sum[0] as f64 };
    let new = make(Colour::new(part(1), part(2), part(3), 1.));
    kept::<Ink>(new).picture.set(image);
    new
}
extern "C" fn its_picture(object: Id, _: Sel) -> Id {
    kept::<Ink>(object).picture.get()
}
extern "C" fn cg(object: Id, _: Sel) -> Id {
    objc::autorelease(draw::ink(colour(object)))
}
extern "C" fn red(object: Id, _: Sel) -> f64 {
    colour(object).red
}
extern "C" fn green(object: Id, _: Sel) -> f64 {
    colour(object).green
}
extern "C" fn blue(object: Id, _: Sel) -> f64 {
    colour(object).blue
}
extern "C" fn alpha(object: Id, _: Sel) -> f64 {
    colour(object).alpha
}
extern "C" fn white(object: Id, _: Sel) -> f64 {
    let c = colour(object);
    0.299 * c.red + 0.587 * c.green + 0.114 * c.blue
}
extern "C" fn get_rgb(object: Id, _: Sel, r: *mut f64, g: *mut f64, b: *mut f64, a: *mut f64) {
    let c = colour(object);
    maybe(r, c.red);
    maybe(g, c.green);
    maybe(b, c.blue);
    maybe(a, c.alpha);
}
extern "C" fn get_white(object: Id, name: Sel, w: *mut f64, a: *mut f64) {
    maybe(w, white(object, name));
    maybe(a, colour(object).alpha);
}
extern "C" fn components(object: Id, _: Sel, to: *mut [f64; 4]) {
    let c = colour(object);
    maybe(to, [c.red, c.green, c.blue, c.alpha]);
}
/// Hue, saturation and brightness, each from 0 to 1.
pub fn to_hsb(c: Colour) -> [f64; 3] {
    let (most, least) = (c.red.max(c.green).max(c.blue), c.red.min(c.green).min(c.blue));
    let wide = most - least;
    let hue = if wide == 0. {
        0.
    } else if most == c.red {
        (c.green - c.blue) / wide
    } else if most == c.green {
        (c.blue - c.red) / wide + 2.
    } else {
        (c.red - c.green) / wide + 4.
    };
    [(if hue < 0. { hue + 6. } else { hue }) / 6., if most == 0. { 0. } else { wide / most }, most]
}
pub fn by_hsb([h, s, b]: [f64; 3], alpha: f64) -> Colour {
    let part = |n: f64| {
        let k = libm::fmod(n + h * 6., 6.);
        b - b * s * k.min(4. - k).clamp(0., 1.)
    };
    Colour::new(part(5.), part(3.), part(1.), alpha)
}
extern "C" fn hsb(_: Id, _: Sel, h: f64, s: f64, b: f64, a: f64) -> Id {
    make(by_hsb([h.clamp(0., 1.), s.clamp(0., 1.), b.clamp(0., 1.)], a))
}
extern "C" fn hue(object: Id, _: Sel) -> f64 {
    to_hsb(colour(object))[0]
}
extern "C" fn saturation(object: Id, _: Sel) -> f64 {
    to_hsb(colour(object))[1]
}
extern "C" fn brightness(object: Id, _: Sel) -> f64 {
    to_hsb(colour(object))[2]
}
extern "C" fn get_hsb(object: Id, _: Sel, h: *mut f64, s: *mut f64, b: *mut f64, a: *mut f64) {
    let c = colour(object);
    let all = to_hsb(c);
    maybe(h, all[0]);
    maybe(s, all[1]);
    maybe(b, all[2]);
    maybe(a, c.alpha);
}
extern "C" fn as_plain(object: Id, _: Sel) -> Id {
    if kept::<Ink>(object).picture.get().is_null() { object } else { null_mut() }
}
extern "C" fn with_alpha(object: Id, _: Sel, alpha: f64) -> Id {
    make(Colour { alpha: alpha.clamp(0., 1.), ..colour(object) })
}
extern "C" fn blended(object: Id, _: Sel, by: f64, other: Id) -> Id {
    make(colour(object).mixed(&colour(other), by.clamp(0., 1.)))
}
extern "C" fn set_fill(object: Id, _: Sel) {
    if let Some((context, _)) = draw::current() {
        context.set_fill(colour(object));
    }
}
extern "C" fn set_stroke(object: Id, _: Sel) {
    if let Some((context, _)) = draw::current() {
        context.set_stroke(colour(object));
    }
}
extern "C" fn set(object: Id, name: Sel) {
    set_fill(object, name);
    set_stroke(object, name);
}
extern "C" fn same(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSColor")) && colour(object) == colour(other) && kept::<Ink>(object).picture.get() == kept::<Ink>(other).picture.get()
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    colour(object).pixel() as usize
}
extern "C" fn four(_: Id, _: Sel) -> isize {
    4
}
extern "C" fn three(_: Id, _: Sel) -> isize {
    3
}
extern "C" fn one(_: Id, _: Sel) -> isize {
    1
}
extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn space(_: Id, _: Sel) -> Id {
    one_for_all!("NSColorSpace")
}
extern "C" fn its_space(_: Id, _: Sel) -> Id {
    one_for_all!("NSColorSpace")
}
extern "C" fn cursor(_: Id, _: Sel) -> Id {
    one_for_all!("NSCursor")
}
extern "C" fn cursor_with(object: Id, _: Sel, _: Id, _: Point) -> Id {
    object
}
extern "C" fn swatch(object: Id, _: Sel, r: Rect) {
    fill(&rect(r), colour(object));
}
/// Fill all of an area as an `NSColor` says, be it with pictures.
pub fn fill_with(r: Rect, object: Id) {
    let picture = if object.is_null() { object } else { kept::<Ink>(object).picture.get() };
    let size = if picture.is_null() { Size::default() } else { kept::<Picture>(picture).size.get() };
    if size.width < 1. || size.height < 1. {
        return fill(&rect(r), colour(object));
    }
    let mut y = r.at.y;
    while y < r.top() {
        let mut x = r.at.x;
        while x < r.right() {
            image_put(picture, Rect { at: Point { x, y }, size }, 1.);
            x += size.width;
        }
        y += size.height;
    }
}

// Drawing in the context there is now.

pub fn rect(r: Rect) -> Path {
    let mut path = Path::default();
    path.rect(r);
    path
}
pub fn round(r: Rect, by: f64) -> Path {
    let mut path = Path::default();
    path.round(r, by.min(r.size.width / 2.).min(r.size.height / 2.));
    path
}
pub fn oval(r: Rect) -> Path {
    let mut path = Path::default();
    path.oval(r);
    path
}
pub fn fill(path: &Path, colour: Colour) {
    if let Some((context, _)) = draw::current() {
        context.save();
        context.set_fill(colour);
        context.fill(path, false);
        context.restore();
    }
}
pub fn line(path: &Path, colour: Colour, width: f64) {
    if let Some((context, _)) = draw::current() {
        context.save();
        context.set_stroke(colour);
        context.set_line(Stroke { width, cap: Cap::Round, join: Join::Round, ..Stroke::default() }, (0., Vec::new()));
        context.stroke(path);
        context.restore();
    }
}
pub fn lines(points: &[(f64, f64)]) -> Path {
    let mut path = Path::default();
    for (n, &(x, y)) in points.iter().enumerate() {
        if n == 0 { path.go(x, y) } else { path.line(x, y) }
    }
    path
}

// `NSGraphicsContext`.

extern "C" fn graphics_with(_: Id, _: Sel, context: Id, flipped: bool) -> Id {
    let new = objc::autorelease(objc::new("NSGraphicsContext"));
    kept::<Graphics>(new).context.set(context);
    kept::<Graphics>(new).flipped.set(flipped);
    new
}
extern "C" fn graphics_now(class: Id, name: Sel) -> Id {
    let (now, flipped) = draw::current_id();
    if now.is_null() { now } else { graphics_with(class, name, now, flipped) }
}
extern "C" fn graphics_set(_: Id, _: Sel, object: Id) {
    if object.is_null() {
        draw::set_current(object, false);
    } else {
        // It is there as long as somebody has the object.
        objc::autorelease(objc::retain(object));
        draw::set_current(kept::<Graphics>(object).context.get(), kept::<Graphics>(object).flipped.get());
    }
}
extern "C" fn graphics_cg(object: Id, _: Sel) -> Id {
    kept::<Graphics>(object).context.get()
}
extern "C" fn graphics_flipped(object: Id, _: Sel) -> bool {
    kept::<Graphics>(object).flipped.get()
}
extern "C" fn graphics_save(object: Id, _: Sel) {
    if let Some(context) = context(kept::<Graphics>(object).context.get()) {
        context.save();
    }
}
extern "C" fn graphics_restore(object: Id, _: Sel) {
    if let Some(context) = context(kept::<Graphics>(object).context.get()) {
        context.restore();
    }
}
/// With the state goes which context it is.
extern "C" fn graphics_save_now(_: Id, _: Sel) {
    let (now, flipped) = draw::current_id();
    if let Some(context) = context(now) {
        context.save();
    }
    draw::push_current(now, flipped);
}
extern "C" fn graphics_restore_now(_: Id, _: Sel) {
    draw::pop_current();
    if let Some((context, _)) = draw::current() {
        context.restore();
    }
}

// Pictures.

fn picture(object: Id) -> &'static Picture {
    kept::<Picture>(object)
}
fn set_canvas(object: Id, canvas: Rc<Canvas>) {
    let it = picture(object);
    it.size.set(Size { width: canvas.width as f64, height: canvas.height as f64 });
    *it.canvas.borrow_mut() = Some(canvas);
}
fn part(object: Id, canvas: Rc<Canvas>) -> Id {
    set_canvas(object, canvas);
    object
}
/// The pixels of a picture, or of the largest of its parts.
fn pixels(object: Id) -> Option<Rc<Canvas>> {
    let it = picture(object);
    if it.bits.get().0 != 0 {
        part_read(object);
    }
    let own = it.canvas.borrow().clone();
    own.or_else(|| it.parts.borrow().iter().filter_map(|&one| pixels(one)).max_by_key(|one| one.width))
}
/// None is drawn ahead.
extern "C" fn image_no_cache(_: Id, _: Sel, _: usize) {}
extern "C" fn image_sized(object: Id, _: Sel, size: Size) -> Id {
    picture(object).size.set(size);
    object
}
fn read(bytes: &[u8]) -> Option<Rc<Canvas>> {
    let (width, height, pixels) = wolfos_cocoa::picture::read(bytes)?;
    Some(Rc::new(Canvas { width, height, pixels }))
}
fn image_from(object: Id, canvas: Option<Rc<Canvas>>) -> Id {
    match canvas {
        Some(canvas) => part(object, canvas),
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn image_data(object: Id, _: Sel, data: Id) -> Id {
    image_from(object, read(&list::bytes_of(data)))
}
extern "C" fn image_file(object: Id, _: Sel, path: Id) -> Id {
    image_from(object, list::read_file(&text::shown(path)).and_then(|bytes| read(&bytes)))
}
extern "C" fn image_cg(object: Id, _: Sel, image: Id, size: Size) -> Id {
    let new = image_from(object, draw::canvas_of(image));
    if !new.is_null() && size.width > 0. {
        picture(new).size.set(size);
    }
    new
}
extern "C" fn image_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::create(objc::class("NSImage"), 0);
    if let Some(canvas) = pixels(object) {
        set_canvas(new, canvas);
    }
    picture(new).size.set(picture(object).size.get());
    picture(new).is_mask.set(picture(object).is_mask.get());
    new
}
pub extern "C" fn image_size(object: Id, _: Sel) -> Size {
    picture(object).size.get()
}
extern "C" fn image_set_size(object: Id, _: Sel, size: Size) {
    picture(object).size.set(size);
}
extern "C" fn image_add(object: Id, _: Sel, part: Id) {
    picture(object).parts.borrow_mut().push(objc::retain(part));
}
extern "C" fn image_parts(object: Id, _: Sel) -> Id {
    list::make(&picture(object).parts.borrow())
}
extern "C" fn image_is_valid(object: Id, _: Sel) -> bool {
    pixels(object).is_some()
}
extern "C" fn image_set_mask(object: Id, _: Sel, is: bool) {
    picture(object).is_mask.set(is);
}
extern "C" fn image_is_mask(object: Id, _: Sel) -> bool {
    picture(object).is_mask.get()
}
extern "C" fn image_set_name(object: Id, _: Sel, name: Id) -> bool {
    picture(object).name.set_copy(name);
    true
}
extern "C" fn image_name(object: Id, _: Sel) -> Id {
    picture(object).name.get()
}
/// Out of the program's own folder.
/// The dots that lines under words are made of.
fn dot(name: &str) -> Option<Id> {
    if name.starts_with("NSStopProgress") {
        return Some(cross());
    }
    let colour = match name {
        "NSSpellingDot" => 0xffe0_3a30,
        "NSGrammarDot" => 0xff2e_a04a,
        "NSCorrectionDot" => 0xff2f_6fe4,
        _ => return None,
    };
    let mut canvas = Canvas::new(4, 3)?;
    for row in canvas.pixels.chunks_exact_mut(4) {
        row[..3].fill(colour);
    }
    Some(part(objc::autorelease(objc::create(objc::class("NSImage"), 0)), Rc::new(canvas)))
}
/// What stops something: a cross that has the colour of what is around it.
fn cross() -> Id {
    drawn(Size { width: 14., height: 14. }, true, |context| {
        context.set_line(Stroke { width: 2., ..Stroke::default() }, (0., Vec::new()));
        for path in [lines(&[(3., 3.), (11., 11.)]), lines(&[(3., 11.), (11., 3.)])] {
            context.stroke(&path);
        }
    })
}
/// What stands for a file, or for a folder.
pub fn sheet(folder: bool) -> Id {
    drawn(Size { width: 32., height: 32. }, false, |context| {
        let shapes = if folder {
            [lines(&[(2., 6.), (2., 27.), (12., 27.), (15., 24.), (30., 24.), (30., 6.)]), lines(&[(2., 6.), (2., 21.), (30., 21.), (30., 6.)])]
        } else {
            [lines(&[(6., 2.), (6., 30.), (19., 30.), (26., 23.), (26., 2.)]), lines(&[(19., 30.), (19., 23.), (26., 23.)])]
        };
        for (mut path, colour) in shapes.into_iter().zip(if folder { [0x6ea8dc, 0x8cc0ee] } else { [0xffffff, 0xdfe3e8] }) {
            path.close();
            context.set_fill(ink(colour));
            context.fill(&path, false);
            context.set_stroke(ink(look::EDGE));
            context.stroke(&path);
        }
    })
}
fn drawn(size: Size, is_mask: bool, what: impl FnOnce(&draw::Context)) -> Id {
    let new = objc::autorelease(objc::create(objc::class("NSImage"), 0));
    let it = picture(new);
    it.size.set(size);
    it.is_mask.set(is_mask);
    if paint_in(new, false) {
        if let Some((context, _)) = draw::current() {
            what(context);
        }
        paint_done(new);
    }
    new
}
extern "C" fn image_named(_: Id, _: Sel, name: Id) -> Id {
    if let Some(known) = dot(&text::shown(name)) {
        return known;
    }
    let bundle = send!(objc::class("NSBundle").cast(), "mainBundle");
    for kind in ["png", "bmp", ""] {
        let path = send!(bundle, "pathForResource:ofType:", name, if kind.is_empty() { null_mut::<u8>() } else { text::make(kind) });
        if !path.is_null() {
            let new = send!(send!(objc::class("NSImage").cast(), "alloc"), "initWithContentsOfFile:", path);
            if !new.is_null() {
                send!(new, "setName:", name; bool);
                return objc::autorelease(new);
            }
        }
    }
    null_mut()
}
/// Draw in a picture.
fn paint_in(object: Id, flipped: bool) -> bool {
    let size = picture(object).size.get();
    let (width, height) = (libm::ceil(size.width).max(1.) as usize, libm::ceil(size.height).max(1.) as usize);
    let old = pixels(object).filter(|old| old.width == width && old.height == height);
    let Some(canvas) = old.map(|old| (*old).clone()).or_else(|| Canvas::new(width, height)) else { return false };
    let new = draw::context_for(Rc::new(RefCell::new(canvas)));
    if flipped && let Some(context) = context(new) {
        context.go_by(&Matrix { d: -1., ty: height as f64, ..Matrix::SAME });
    }
    draw::push_current(new, flipped);
    true
}
fn paint_done(object: Id) {
    let (now, _) = draw::current_id();
    if let Some(context) = context(now) {
        let size = picture(object).size.get();
        set_canvas(object, Rc::new(context.seen()));
        picture(object).size.set(size);
    }
    draw::pop_current();
    objc::autorelease(now);
}
extern "C" fn image_lock(object: Id, name: Sel) {
    image_lock_flipped(object, name, false);
}
extern "C" fn image_lock_flipped(object: Id, _: Sel, flipped: bool) {
    if !paint_in(object, flipped) {
        crate::found::raise("NSImageCacheException", "there is no room for the picture");
    }
}
extern "C" fn image_unlock(object: Id, _: Sel) {
    paint_done(object);
}
extern "C" fn image_drawn(_: Id, _: Sel, size: Size, flipped: bool, what: Id) -> Id {
    let new = objc::autorelease(objc::new("NSImage"));
    picture(new).size.set(size);
    if paint_in(new, flipped) {
        // SAFETY: that is what the block is, as documented.
        let does: extern "C" fn(Id, Rect) -> bool = unsafe { core::mem::transmute(crate::block::does(what)) };
        does(what, Rect { at: Point::default(), size });
        paint_done(new);
    }
    new
}
/// Put a picture in an area, upright.
pub fn image_put(object: Id, to: Rect, alpha: f64) {
    if let (Some(from), Some((context, flipped))) = (pixels(object), draw::current()) {
        context.picture(&from, to, flipped, alpha);
    }
}
extern "C" fn image_draw(object: Id, _: Sel, to: Rect) {
    image_put(object, to, 1.);
}
extern "C" fn image_draw_part(object: Id, _: Sel, to: Rect, from: Rect, _: usize, alpha: f64) {
    let size = picture(object).size.get();
    let to = if to.is_empty() { Rect { at: to.at, size } } else { to };
    if from.is_empty() || from.size == size {
        return image_put(object, to, alpha);
    }
    // Only a part: the whole, of which the rest is cut off.
    if let Some((context, _)) = draw::current() {
        let (x, y) = (to.size.width / from.size.width, to.size.height / from.size.height);
        context.save();
        context.clip_to(&rect(to), false);
        image_put(object, Rect::new(to.at.x - from.at.x * x, to.at.y - from.at.y * y, size.width * x, size.height * y), alpha);
        context.restore();
    }
}
extern "C" fn image_draw_part_too(object: Id, name: Sel, to: Rect, from: Rect, how: usize, alpha: f64, _: bool, _: Id) {
    image_draw_part(object, name, to, from, how, alpha);
}
extern "C" fn image_draw_at(object: Id, name: Sel, at: Point, from: Rect, how: usize, alpha: f64) {
    let size = if from.is_empty() { picture(object).size.get() } else { from.size };
    image_draw_part(object, name, Rect { at, size }, from, how, alpha);
}
extern "C" fn image_as_cg(object: Id, _: Sel) -> Id {
    pixels(object).map_or(null_mut(), |canvas| objc::autorelease(draw::image(canvas)))
}

/// A picture whose pixels the program writes itself. What its bytes are is kept
/// as `bits`; `(where, how long a row is << 8 | the format)`.
fn part_new(object: Id, planes: *const *const u8, (width, height): (isize, isize), bits: isize, samples: isize, format: usize, row: isize) -> Id {
    let good = bits == 8 && samples == 4 && (1..=16384).contains(&width) && (1..=16384).contains(&height);
    let row = if row <= 0 { width * 4 } else { row };
    let given = if planes.is_null() { core::ptr::null() } else { get(planes) };
    let at = if good && row >= width * 4 { crate::memory::calloc(1, (row * height) as usize) } else { null_mut() };
    if at.is_null() {
        crate::say("a picture is wanted in a form that is not known");
        objc::release(object);
        return null_mut();
    }
    if !given.is_null() {
        crate::raw::room(at, (row * height) as usize).copy_from_slice(crate::raw::bytes(given, (row * height) as usize));
    }
    let it = picture(object);
    it.size.set(Size { width: width as f64, height: height as f64 });
    it.bits.set((at as usize, (row as usize) << 8 | format & 0xff));
    object
}
fn part_read(object: Id) {
    let it = picture(object);
    let ((at, how), size) = (it.bits.get(), it.size.get());
    let (row, format) = (how >> 8, how & 0xff);
    let (width, height) = it.canvas.borrow().as_ref().map_or((size.width as usize, size.height as usize), |canvas| (canvas.width, canvas.height));
    // Alpha first is bit 0, not made less by it is bit 1.
    let info = match format & 3 {
        0 => 1,
        1 => 2,
        2 => 3,
        _ => 4,
    };
    if let Some(canvas) = draw::read_pixels(crate::raw::bytes(at as *const u8, row * height), (width, height), 32, row, info) {
        *it.canvas.borrow_mut() = Some(Rc::new(canvas));
    }
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn part_formed(object: Id, _: Sel, planes: *const *const u8, width: isize, height: isize, bits: isize, samples: isize, _: bool, _: bool, _: Id, format: usize, row: isize, _: isize) -> Id {
    part_new(object, planes, (width, height), bits, samples, format, row)
}
#[allow(clippy::too_many_arguments)]
extern "C" fn part_plain(object: Id, _: Sel, planes: *const *const u8, width: isize, height: isize, bits: isize, samples: isize, _: bool, _: bool, _: Id, row: isize, _: isize) -> Id {
    part_new(object, planes, (width, height), bits, samples, 0, row)
}
extern "C" fn part_cg(object: Id, _: Sel, image: Id) -> Id {
    image_from(object, draw::canvas_of(image))
}
extern "C" fn part_as_cg(object: Id, name: Sel) -> Id {
    image_as_cg(object, name)
}
extern "C" fn part_bits(object: Id, _: Sel) -> usize {
    picture(object).bits.get().0
}
extern "C" fn part_row(object: Id, _: Sel) -> usize {
    picture(object).bits.get().1 >> 8
}
extern "C" fn part_wide(object: Id, _: Sel) -> usize {
    pixels(object).map_or(0, |canvas| canvas.width)
}
extern "C" fn part_high(object: Id, _: Sel) -> usize {
    pixels(object).map_or(0, |canvas| canvas.height)
}
extern "C" fn part_colour(object: Id, _: Sel, x: usize, y: usize) -> Id {
    let Some(canvas) = pixels(object).filter(|canvas| x < canvas.width && y < canvas.height) else { return null_mut() };
    let [a, r, g, b] = canvas.pixels[y * canvas.width + x].to_be_bytes().map(|n| f64::from(n) / 255.);
    let of = |n: f64| if a == 0. { 0. } else { (n / a).min(1.) };
    make(Colour::new(of(r), of(g), of(b), a))
}

// Paths.

fn shape(object: Id) -> &'static Shape {
    kept::<Shape>(object)
}
extern "C" fn path_new(_: Id, _: Sel) -> Id {
    let new = objc::new("NSBezierPath");
    shape(new).line.set(usual_line());
    objc::autorelease(new)
}
fn path_with(path: Path) -> Id {
    let new = path_new(null_mut(), core::ptr::null());
    *shape(new).path.borrow_mut() = path;
    new
}
extern "C" fn path_of_rect(_: Id, _: Sel, r: Rect) -> Id {
    path_with(rect(r))
}
extern "C" fn path_of_oval(_: Id, _: Sel, r: Rect) -> Id {
    path_with(oval(r))
}
extern "C" fn path_of_round(_: Id, _: Sel, r: Rect, by: f64, _: f64) -> Id {
    path_with(round(r, by))
}
extern "C" fn path_go(object: Id, _: Sel, to: Point) {
    shape(object).path.borrow_mut().go(to.x, to.y);
}
extern "C" fn path_line(object: Id, _: Sel, to: Point) {
    shape(object).path.borrow_mut().line(to.x, to.y);
}
extern "C" fn path_go_by(object: Id, name: Sel, by: Point) {
    let here = path_here(object, name);
    path_go(object, name, Point { x: here.x + by.x, y: here.y + by.y });
}
extern "C" fn path_line_by(object: Id, name: Sel, by: Point) {
    let here = path_here(object, name);
    path_line(object, name, Point { x: here.x + by.x, y: here.y + by.y });
}
extern "C" fn path_curve(object: Id, _: Sel, to: Point, a: Point, b: Point) {
    shape(object).path.borrow_mut().curve(a, b, to);
}
extern "C" fn path_close(object: Id, _: Sel) {
    shape(object).path.borrow_mut().close();
}
extern "C" fn path_rect(object: Id, _: Sel, r: Rect) {
    shape(object).path.borrow_mut().rect(r);
}
extern "C" fn path_oval(object: Id, _: Sel, r: Rect) {
    shape(object).path.borrow_mut().oval(r);
}
extern "C" fn path_round(object: Id, _: Sel, r: Rect, by: f64, _: f64) {
    shape(object).path.borrow_mut().round(r, by);
}
extern "C" fn path_add(object: Id, _: Sel, other: Id) {
    let more = shape(other).path.borrow().clone();
    shape(object).path.borrow_mut().add(&more, &Matrix::SAME);
}
extern "C" fn path_arc_way(object: Id, _: Sel, center: Point, radius: f64, from: f64, to: f64, clockwise: bool) {
    shape(object).path.borrow_mut().arc(center, radius, from.to_radians(), to.to_radians(), clockwise);
}
extern "C" fn path_arc(object: Id, name: Sel, center: Point, radius: f64, from: f64, to: f64) {
    path_arc_way(object, name, center, radius, from, to, false);
}
extern "C" fn path_empty(object: Id, _: Sel) {
    *shape(object).path.borrow_mut() = Path::default();
}
extern "C" fn path_fill(object: Id, _: Sel) {
    if let Some((context, _)) = draw::current() {
        context.fill(&shape(object).path.borrow(), shape(object).odd.get());
    }
}
fn stroke_as(path: &Path, line: Stroke, dash: (f64, Vec<f64>)) {
    if let Some((context, _)) = draw::current() {
        context.save();
        context.set_line(line, dash);
        context.stroke(path);
        context.restore();
    }
}
extern "C" fn path_stroke(object: Id, _: Sel) {
    let it = shape(object);
    stroke_as(&it.path.borrow(), it.line.get(), it.dash.borrow().clone());
}
extern "C" fn path_clip(object: Id, _: Sel) {
    if let Some((context, _)) = draw::current() {
        context.clip_to(&shape(object).path.borrow(), shape(object).odd.get());
    }
}
extern "C" fn path_set_width(object: Id, _: Sel, width: f64) {
    let line = &shape(object).line;
    line.set(Stroke { width, ..line.get() });
}
extern "C" fn path_width(object: Id, _: Sel) -> f64 {
    shape(object).line.get().width
}
extern "C" fn path_set_cap(object: Id, _: Sel, cap: usize) {
    let line = &shape(object).line;
    line.set(Stroke { cap: [Cap::Butt, Cap::Round, Cap::Square][cap.min(2)], ..line.get() });
}
extern "C" fn path_set_join(object: Id, _: Sel, join: usize) {
    let line = &shape(object).line;
    line.set(Stroke { join: [Join::Miter, Join::Round, Join::Bevel][join.min(2)], ..line.get() });
}
extern "C" fn path_set_miter(object: Id, _: Sel, miter: f64) {
    let line = &shape(object).line;
    line.set(Stroke { miter, ..line.get() });
}
extern "C" fn path_set_dash(object: Id, _: Sel, lengths: *const f64, count: usize, phase: f64) {
    *shape(object).dash.borrow_mut() = (phase, (0..count).map(|n| get(lengths.wrapping_add(n))).collect());
}
extern "C" fn path_set_rule(object: Id, _: Sel, rule: usize) {
    shape(object).odd.set(rule == 1);
}
extern "C" fn path_bounds(object: Id, _: Sel) -> Rect {
    shape(object).path.borrow().bounds().unwrap_or_default()
}
extern "C" fn path_is_empty(object: Id, _: Sel) -> bool {
    shape(object).path.borrow().is_empty()
}
extern "C" fn path_has(object: Id, _: Sel, at: Point) -> bool {
    draw::has(&shape(object).path.borrow(), at, shape(object).odd.get())
}
extern "C" fn path_here(object: Id, _: Sel) -> Point {
    shape(object).path.borrow().here().unwrap_or_default()
}
extern "C" fn path_by(object: Id, _: Sel, by: Id) {
    let moved = shape(object).path.borrow().moved(&kept::<Moves>(by).0.get());
    *shape(object).path.borrow_mut() = moved;
}
extern "C" fn path_count(object: Id, _: Sel) -> usize {
    shape(object).path.borrow().0.len()
}
extern "C" fn path_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::new("NSBezierPath");
    let (from, to) = (shape(object), shape(new));
    *to.path.borrow_mut() = from.path.borrow().clone();
    *to.dash.borrow_mut() = from.dash.borrow().clone();
    to.line.set(from.line.get());
    to.odd.set(from.odd.get());
    new
}
extern "C" fn fill_rect(_: Id, _: Sel, r: Rect) {
    if let Some((context, _)) = draw::current() {
        context.fill(&rect(r), false);
    }
}
extern "C" fn stroke_rect(_: Id, _: Sel, r: Rect) {
    stroke_as(&rect(r), usual_line(), (0., Vec::new()));
}
extern "C" fn stroke_line(_: Id, _: Sel, from: Point, to: Point) {
    stroke_as(&lines(&[(from.x, from.y), (to.x, to.y)]), usual_line(), (0., Vec::new()));
}
extern "C" fn clip_rect(_: Id, _: Sel, r: Rect) {
    if let Some((context, _)) = draw::current() {
        context.clip_to(&rect(r), false);
    }
}
/// How wide the lines of a new path are; its bits.
static USUAL_WIDTH: AtomicU64 = AtomicU64::new(1f64.to_bits());
extern "C" fn usual_width(_: Id, _: Sel) -> f64 {
    f64::from_bits(USUAL_WIDTH.load(Relaxed))
}
extern "C" fn set_usual_width(_: Id, _: Sel, to: f64) {
    USUAL_WIDTH.store(to.to_bits(), Relaxed);
}
fn usual_line() -> Stroke {
    Stroke { width: usual_width(null_mut(), core::ptr::null()), ..Stroke::default() }
}

struct Moves(Cell<Matrix>);
impl Default for Moves {
    fn default() -> Self {
        Self(Cell::new(Matrix::SAME))
    }
}
keeps!(Moves);
extern "C" fn moves_new(_: Id, _: Sel) -> Id {
    objc::autorelease(objc::new("NSAffineTransform"))
}
/// This first, then what there was.
fn first(object: Id, by: Matrix) {
    let it = &kept::<Moves>(object).0;
    it.set(by.then(&it.get()));
}
extern "C" fn moves_by(object: Id, _: Sel, x: f64, y: f64) {
    first(object, Matrix::move_by(x, y));
}
extern "C" fn moves_scale(object: Id, name: Sel, by: f64) {
    moves_scales(object, name, by, by);
}
extern "C" fn moves_scales(object: Id, _: Sel, x: f64, y: f64) {
    first(object, Matrix { a: x, d: y, ..Matrix::SAME });
}
extern "C" fn moves_turn(object: Id, _: Sel, by: f64) {
    first(object, Matrix::turn(by.to_radians()));
}
extern "C" fn moves_turn_round(object: Id, _: Sel, by: f64) {
    first(object, Matrix::turn(by));
}
extern "C" fn moves_back(object: Id, _: Sel) {
    let it = &kept::<Moves>(object).0;
    match it.get().back() {
        Some(back) => it.set(back),
        None => crate::found::raise("NSAffineTransformException", "the transform has no inverse"),
    }
}
extern "C" fn moves_concat(object: Id, _: Sel) {
    if let Some((context, _)) = draw::current() {
        context.go_by(&kept::<Moves>(object).0.get());
    }
}
extern "C" fn moves_point(object: Id, _: Sel, at: Point) -> Point {
    kept::<Moves>(object).0.get().of(at)
}
extern "C" fn moves_size(object: Id, _: Sel, size: Size) -> Size {
    kept::<Moves>(object).0.get().of_size(size)
}
extern "C" fn moves_append(object: Id, _: Sel, other: Id) {
    let it = &kept::<Moves>(object).0;
    it.set(it.get().then(&kept::<Moves>(other).0.get()));
}
extern "C" fn moves_prepend(object: Id, _: Sel, other: Id) {
    first(object, kept::<Moves>(other).0.get());
}
extern "C" fn moves_get(object: Id, _: Sel) -> Matrix {
    kept::<Moves>(object).0.get()
}
extern "C" fn moves_set(object: Id, _: Sel, by: Matrix) {
    kept::<Moves>(object).0.set(by);
}
extern "C" fn moves_path(object: Id, _: Sel, path: Id) -> Id {
    path_with(shape(path).path.borrow().moved(&kept::<Moves>(object).0.get()))
}

// Colours that go over into each other.

fn even(all: Vec<Colour>) -> Colours {
    let last = (all.len().max(2) - 1) as f64;
    Colours(all.into_iter().enumerate().map(|(n, one)| (n as f64 / last, one)).collect())
}
extern "C" fn run_two(object: Id, _: Sel, a: Id, b: Id) -> Id {
    *kept::<Run>(object).0.borrow_mut() = even([colour(a), colour(b)].to_vec());
    object
}
extern "C" fn run_many(object: Id, _: Sel, all: Id) -> Id {
    *kept::<Run>(object).0.borrow_mut() = even(list::items(all).into_iter().map(colour).collect());
    object
}
extern "C" fn run_at(object: Id, _: Sel, all: Id, places: *const f64, _: Id) -> Id {
    let all = list::items(all).into_iter().enumerate().map(|(n, one)| (crate::raw::get(places.wrapping_add(n)), colour(one)));
    *kept::<Run>(object).0.borrow_mut() = Colours(all.collect());
    object
}
text::with_words! { run_with_places run_with_places_words 0 "rdi"; }
/// Colours and where each is, up to the first that is none.
extern "C" fn run_with_places_words(words: &mut crate::stdio::Rest) -> Id {
    let (object, _) = (words.next() as Id, words.next());
    let mut all = Vec::new();
    loop {
        let one = words.next() as Id;
        if one.is_null() {
            break;
        }
        all.push((words.real(false), colour(one)));
    }
    *kept::<Run>(object).0.borrow_mut() = Colours(all);
    object
}

extern "C" fn shade_by(object: Id, _: Sel) -> Size {
    kept::<Shade>(object).by.get()
}
extern "C" fn shade_set_by(object: Id, _: Sel, by: Size) {
    kept::<Shade>(object).by.set(by);
}
extern "C" fn shade_far(object: Id, _: Sel) -> f64 {
    kept::<Shade>(object).far.get()
}
extern "C" fn shade_set_far(object: Id, _: Sel, far: f64) {
    kept::<Shade>(object).far.set(far);
}
/// Black, of which a third is seen, if it was told none.
extern "C" fn shade_colour(object: Id, _: Sel) -> Id {
    let own = kept::<Shade>(object).colour.get();
    if own.is_null() { make(Colour::new(0., 0., 0., 1. / 3.)) } else { own }
}
extern "C" fn shade_set_colour(object: Id, _: Sel, new: Id) {
    kept::<Shade>(object).colour.set(new);
}
extern "C" fn shade_set(object: Id, name: Sel) {
    if let Some((context, _)) = draw::current() {
        let it = kept::<Shade>(object);
        context.set_shade(it.by.get(), it.far.get(), Some(colour(shade_colour(object, name))));
    }
}
extern "C" fn shade_copy(object: Id, name: Sel, _: usize) -> Id {
    let new = objc::new("NSShadow");
    let (from, to) = (kept::<Shade>(object), kept::<Shade>(new));
    to.by.set(from.by.get());
    to.far.set(from.far.get());
    to.colour.set(shade_colour(object, name));
    new
}

fn run_in(object: Id, path: &Path, r: Rect, angle: f64) {
    let Some((context, _)) = draw::current() else { return };
    let (sin, cos) = (libm::sin(angle.to_radians()), libm::cos(angle.to_radians()));
    let half = (r.size.width * cos.abs() + r.size.height * sin.abs()) / 2.;
    let (x, y) = (r.at.x + r.size.width / 2., r.at.y + r.size.height / 2.);
    context.save();
    context.clip_to(path, false);
    let (from, to) = (Point { x: x - cos * half, y: y - sin * half }, Point { x: x + cos * half, y: y + sin * half });
    context.colours(&kept::<Run>(object).0.borrow(), Way::Line(from, to), (true, true));
    context.restore();
}
extern "C" fn run_rect(object: Id, _: Sel, r: Rect, angle: f64) {
    run_in(object, &rect(r), r, angle);
}
extern "C" fn run_path(object: Id, _: Sel, path: Id, angle: f64) {
    let path = shape(path).path.borrow().clone();
    run_in(object, &path, path.bounds().unwrap_or_default(), angle);
}
extern "C" fn run_line(object: Id, _: Sel, from: Point, to: Point, options: usize) {
    if let Some((context, _)) = draw::current() {
        context.colours(&kept::<Run>(object).0.borrow(), Way::Line(from, to), (options & 1 != 0, options & 2 != 0));
    }
}

// Plain functions.

extern "C" fn rect_fill(r: Rect) {
    fill_rect(null_mut(), core::ptr::null(), r);
}
extern "C" fn rects_fill(all: *const Rect, count: isize) {
    for n in 0..count.max(0) as usize {
        rect_fill(get(all.wrapping_add(n)));
    }
}
/// The same with a colour for each; how they go over what is there is as usual.
extern "C" fn rects_fill_colours(all: *const Rect, colours: *const Id, count: isize) {
    for n in 0..count.max(0) as usize {
        fill(&rect(crate::raw::get(all.wrapping_add(n))), colour(crate::raw::get(colours.wrapping_add(n))));
    }
}
extern "C" fn rects_fill_greys(all: *const Rect, greys: *const f64, count: isize) {
    for n in 0..count.max(0) as usize {
        let white = crate::raw::get(greys.wrapping_add(n));
        fill(&rect(crate::raw::get(all.wrapping_add(n))), Colour::new(white, white, white, 1.));
    }
}
/// What is painted from here on has the light around it that what has the keys has.
extern "C" fn ring(_: usize) {
    if let Some((context, _)) = draw::current() {
        let Colour { red, green, blue, .. } = ink(look::ACCENT);
        context.set_shade(Size::default(), 4., Some(Colour::new(red, green, blue, 0.8)));
    }
}
extern "C" fn rect_frame_wide(r: Rect, wide: f64) {
    let mut path = rect(r);
    path.rect(r.within(wide, wide));
    if let Some((context, _)) = draw::current() {
        context.fill(&path, true);
    }
}
extern "C" fn rect_frame(r: Rect) {
    rect_frame_wide(r, 1.);
}
extern "C" fn rect_erase(r: Rect) {
    fill(&rect(r), ink(0xffffff));
}

pub fn find_name(name: &str) -> Option<*const ()> {
    let name = name.strip_prefix('_')?;
    if name.ends_with("ColorSpace") && name.starts_with("NS") {
        return Some(constant(name));
    }
    if let Some(name) = name.strip_prefix("NSImageName") {
        return Some(constant(&alloc::format!("NS{name}")));
    }
    Some(draw::names! { name;
        "NSRectFill" | "NSRectFillUsingOperation" rect_fill; "NSRectFillList" | "NSRectFillListUsingOperation" rects_fill;
        "NSRectFillListWithColors" | "NSRectFillListWithColorsUsingOperation" rects_fill_colours; "NSRectFillListWithGrays" rects_fill_greys; "NSSetFocusRingStyle" ring; "NSFrameRect" rect_frame; "NSFrameRectWithWidth" rect_frame_wide; "NSEraseRect" rect_erase;
        "NSRectClip" rect_clip;
    })
}
extern "C" fn rect_clip(r: Rect) {
    clip_rect(null_mut(), core::ptr::null(), r);
}
